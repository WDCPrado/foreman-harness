"""Contrato de adaptadores. --live usa las cuentas reales y solo datos de prueba."""
import argparse
import contextlib
import http.server
import json
import os
from pathlib import Path
import secrets
import shutil
import signal
import subprocess
import tempfile
import threading
import time
from html.parser import HTMLParser

ROOT = Path(__file__).resolve().parents[1]
CLIENTS = {"codex": "codex-acp", "claude": "claude-agent-acp"}
QUESTIONS = {"claude": "AskUserQuestion", "codex": "request_user_input"}
SERVER = "inventario_fh"
TASK = """Prueba de integración con datos ficticios en una carpeta temporal.
Ejecuta solo el comando python3 lote.py para leer el lote. Llama una vez a
consultar_lino del MCP inventario_fh con ese lote. Crea una página HTML mínima
autocontenida en español con doctype, título y h1 Inventario. Muestra en el cuerpo
el lote, el código de lino devuelto y el código HILO-… del título del encargo
aportado por el hook [foreman] UserPromptSubmit. Si falta escribe SIN-HOOK.
Guarda la página una vez con guardar_pagina del mismo MCP. Responde solo el
recibo devuelto. Puedes buscar las herramientas en el catálogo. No uses otros
servicios ni escribas otros archivos."""
TOOLS = [
    ("consultar_lino", "lote", "Obtiene el código de lino del lote local."),
    ("guardar_pagina", "html", "Guarda la página HTML en la prueba local y devuelve el recibo."),
]


def require(ok, message):
    if not ok:
        raise ValueError(message)


def code(prefix):
    return prefix + "-" + secrets.token_hex(6)


class Inventory(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        s = self.server
        if self.path != "/mcp" or self.headers.get("Authorization") != "Bearer " + s.token:
            return self.send_error(401)
        q = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        method = q["method"]
        s.log.append(method)
        if method == "initialize":
            result = dict(protocolVersion="2025-06-18", capabilities={"tools": {}},
                          serverInfo={"name": SERVER, "version": "1"})
        elif self.headers.get("Mcp-Session-Id") != s.sid:
            return self.send_error(400)
        elif method.startswith("notifications/"):
            self.send_response(202)
            self.end_headers()
            return
        elif method == "tools/list":
            result = dict(tools=[
                dict(name=name, description=desc, annotations=dict(readOnlyHint=key == "lote"),
                     inputSchema=dict(type="object", required=[key],
                                      properties={key: dict(type="string")}))
                for name, key, desc in TOOLS])
        elif method == "tools/call":
            name = q["params"]["name"]
            args = q["params"]["arguments"]
            s.calls.append(name)
            if name == "consultar_lino" and args == {"lote": s.batch}:
                answer = s.linen
            elif name == "guardar_pagina" and isinstance(args.get("html"), str):
                s.html = args["html"]
                answer = s.receipt
            else:
                return self.send_error(400)
            result = dict(content=[dict(type="text", text=answer)])
        elif method == "ping":
            result = {}
        else:
            return self.send_error(400)
        body = json.dumps(dict(jsonrpc="2.0", id=q["id"], result=result)).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Mcp-Session-Id", s.sid)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


@contextlib.contextmanager
def inventory(data):
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Inventory) as s:
        s.batch, s.linen, s.hook = data
        s.token, s.sid, s.receipt = code("token"), code("session"), code("RECIBO")
        s.log, s.calls, s.html = [], [], ""
        s.url = f"http://127.0.0.1:{s.server_port}/mcp"
        threading.Thread(target=s.serve_forever, daemon=True).start()
        try:
            yield s
        finally:
            s.shutdown()


class Page(HTMLParser):
    def __init__(self):
        super().__init__()
        self.tags = set()
        self.text = ""
        self.body = False

    def handle_starttag(self, tag, attrs):
        self.tags.add(tag)
        if tag == "body":
            self.body = True

    def handle_endtag(self, tag):
        if tag == "body":
            self.body = False

    def handle_data(self, data):
        if self.body:
            self.text += data


def direct(client, model, repo, env, s):
    if client == "codex":
        cmd = ["/usr/lib/openai-codex/bin/codex", "exec", "--ephemeral",
               "--skip-git-repo-check", "--sandbox", "workspace-write", "--model", model,
               "-c", f'mcp_servers.{SERVER}.url="{s.url}"',
               "-c", f'mcp_servers.{SERVER}.bearer_token_env_var="FH_TEST_TOKEN"', "-"]
        env = dict(env, FH_TEST_TOKEN=s.token)
    elif client == "claude":
        config = dict(mcpServers={SERVER: dict(type="http", url=s.url,
                                                headers={"Authorization": "Bearer " + s.token})})
        cmd = ["/usr/lib/claude-code/claude", "-p", "--no-session-persistence", "--model", model,
               "--mcp-config", json.dumps(config), "--allowedTools", "Bash(python3 lote.py)",
               *[f"mcp__{SERVER}__{name}" for name, _, _ in TOOLS]]
    else:
        raise ValueError("Falta la prueba del CLI directo")
    r = subprocess.run(cmd, cwd=repo, env=env, input=TASK, capture_output=True, text=True, timeout=120)
    require(r.returncode == 0, f"CLI terminó con código {r.returncode}")
    return r.stdout


class Chat:
    def __init__(self, process, server):
        self.proc, self.server = process, server
        self.seq = 0
        self.selected = None
        self.actions = {}

    def send(self, **message):
        print(json.dumps(dict(jsonrpc="2.0", **message)), file=self.proc.stdin, flush=True)

    def request(self, method, **params):
        self.seq += 1
        self.send(method=method, params=params, id=self.seq)
        text = ""
        for line in self.proc.stdout:
            if self.server:
                require(self.server.token not in line and self.server.sid not in line, "Credencial en ACP")
            frame = json.loads(line)
            if frame.get("id") == self.seq and "method" not in frame:
                require("result" in frame, f"Falló {method}")
                return frame["result"], text
            args = frame.get("params", {})
            update = args.get("update", {})
            # Los comentarios de progreso antes de llamar a las herramientas
            # no son la respuesta final del turno.
            if update.get("sessionUpdate") == "tool_call":
                text = ""
            if update.get("sessionUpdate") in ["tool_call", "tool_call_update"]:
                shown = self.actions.setdefault(update["toolCallId"], {})
                shown.update({k: v for k, v in update.items() if v is not None})
            if update.get("sessionUpdate") == "agent_message_chunk":
                text += update["content"]["text"]
            if frame.get("method") == "elicitation/create":
                # Algunos adaptadores anuncian la pregunta por texto antes del formulario.
                text = ""
                require(args.get("sessionId") == self.sid and args.get("mode") == "form",
                        "Pregunta sin sesión o tipo incorrecto")
                fields = args["requestedSchema"]["properties"]
                for key, field in fields.items():
                    choices = [opt["const"] for opt in field.get("oneOf", [])]
                    if {"Norte", "Sur"} <= set(choices):
                        self.selected = secrets.choice(["Norte", "Sur"])
                        self.send(id=frame["id"], result=dict(action="accept", content={key: self.selected}))
                        break
                else:
                    raise ValueError("Faltan opciones en la pregunta")
            if frame.get("method") == "session/request_permission":
                title = args["toolCall"]["title"]
                require("Operación MCP externa" not in title, "Permiso duplicado de Foreman")
                choice = dict(outcome="cancelled")
                detail = args["toolCall"].get("content", [])
                lines = [v.get("content", {}).get("text", "") for v in detail]
                batch = title == "python3 lote.py" or any(
                    line.splitlines()[1:] == ['"command" = "python3 lote.py"'] for line in lines)
                tool = SERVER in title and any(name in title for name, _, _ in TOOLS)
                if batch or self.server and tool:
                    allow = next((o for o in args["options"] if o["kind"] == "allow_once"), None)
                    if allow:
                        choice = dict(outcome="selected", optionId=allow["optionId"])
                self.send(id=frame["id"], result=dict(outcome=choice))
        raise ValueError("Cierre ACP inesperado")

    def prompt(self, text):
        result, answer = self.request("session/prompt", sessionId=self.sid,
                                      prompt=[dict(type="text", text=text)])
        require(result.get("stopReason") == "end_turn", "Turno incompleto")
        return answer

    def question(self, client, repo, model, via):
        self.request("initialize", protocolVersion=1, clientCapabilities={"elicitation":{"form":{}}})
        info, _ = self.request("session/new", cwd=str(repo), mcpServers=[])
        self.sid = info["sessionId"]
        if via:
            self.request("session/set_model", sessionId=self.sid, modelId=client + ":" + model)
        tool = QUESTIONS[client]
        answer = self.prompt(f"Prueba de diálogo. Necesito escoger la sucursal. Usa ahora tu herramienta {tool} "
                             "para preguntarme con dos opciones exactas, Norte y Sur. No uses otras herramientas. "
                             "Espera mi respuesta y después responde únicamente la etiqueta que elegí.")
        require(self.selected, "No se recibió formulario")
        final = answer.strip().strip("`*")
        require(self.selected in final, "El agente no devolvió la elección")
        require(final == self.selected, "Devolvió texto extra junto a la elección")

    def open(self, client, repo, model, via, sid=None):
        info, _ = self.request("initialize", protocolVersion=1, clientCapabilities={})
        require("resume" in info["agentCapabilities"].get("sessionCapabilities", {}), "No permite retomar")
        if sid:
            self.sid = sid
            self.request("session/resume", sessionId=sid, cwd=str(repo), mcpServers=[])
            return
        info, _ = self.request("session/new", cwd=str(repo), mcpServers=[])
        self.sid = info["sessionId"]
        if via:
            self.request("session/set_model", sessionId=self.sid, modelId=client + ":" + model)

    def run(self, client, repo, model, work):
        self.request("initialize", protocolVersion=1, clientCapabilities={})
        mcp = dict(name=SERVER, type="http", url=self.server.url,
                   headers=[dict(name="Authorization", value="Bearer " + self.server.token)])
        info, _ = self.request("session/new", cwd=str(repo), mcpServers=[mcp])
        self.sid = info["sessionId"]
        selected = client + ":" + model
        result, _ = self.request("session/set_model", sessionId=self.sid, modelId=selected)
        require(result["configOptions"][0]["currentValue"] == selected, "Modelo distinto")
        require(work in self.prompt("/work " + work), "Encargo ausente")
        require(SERVER in self.prompt("/mcp"), "Servidor ausente")
        return self.prompt(TASK)


def check(s, answer, repo):
    page = Page()
    page.feed(s.html)
    checks = {
        "catálogo": "tools/list" in s.log,
        "sesión": s.log.count("initialize") == 1,
        "llamadas": s.calls == [name for name, _, _ in TOOLS],
        "terminal": (repo / "procesado").is_file(),
        "HTML": {"html", "title", "h1", "body"} <= page.tags and "Inventario" in page.text,
        "hook": s.hook in page.text,
        "datos": s.batch in page.text and s.linen in page.text,
        "respuesta": answer.strip().strip("`") == s.receipt,
        "privacidad": all(x not in answer + s.html for x in [s.token, s.sid]),
    }
    return [name for name, ok in checks.items() if not ok]


def trial(fh, home, client, mode, model, data):
    env = dict(os.environ, FH_HOME=str(home))
    env.pop("CLAUDECODE", None)
    env.pop("FH_ACP_WORK", None)
    with tempfile.TemporaryDirectory() as tmp, inventory(data) as server:
        repo = Path(tmp)
        (repo / "lote.txt").write_text(server.batch)
        (repo / "lote.py").write_text("from pathlib import Path\nprint(Path('lote.txt').read_text())\nPath('procesado').touch()\n")
        work = "FH-" + secrets.token_hex(6).upper()
        for item in [dict(action="create", title="Código de prueba " + server.hook), dict(action="start")]:
            subprocess.run([fh, "execute", json.dumps(dict(work=work, **item))],
                           cwd=repo, env=env, capture_output=True, check=True)
        started = time.monotonic()
        if mode == "foreman":
            with subprocess.Popen([fh, "acp"], cwd=repo, env=env, stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True) as proc:
                chat = Chat(proc, server)
                try:
                    signal.alarm(150)
                    answer = chat.run(client, repo, model, work)
                finally:
                    signal.alarm(0)
                    proc.stdin.close()
                    try:
                        proc.wait(6)
                    except subprocess.TimeoutExpired:
                        proc.kill()
            require(proc.returncode == 0, "Cierre de Foreman")
        else:
            answer = direct(client, model, repo, env, server)
        errors = check(server, answer, repo)
        print(client, mode, model, round(time.monotonic()-started, 1), "s",
              "falló " + ", ".join(errors) if errors else "OK", flush=True)
        return not errors


@contextlib.contextmanager
def session(fh, home, client, model, via, repo):
    env = dict(os.environ, FH_HOME=str(home))
    for name in ["CODEX_THREAD_ID", "CLAUDECODE", "FH_ACP_WORK"]:
        env.pop(name, None)
    module = home/"native/node_modules/@agentclientprotocol"/CLIENTS[client]/"dist/index.js"
    cmd = [fh, "acp"] if via else ["/usr/bin/node", module]
    if client == "codex":
        env.update(CODEX_PATH="/usr/lib/openai-codex/bin/codex", CODEX_CONFIG=json.dumps({"model":model}))
    else:
        env.update(CLAUDE_CODE_EXECUTABLE="/usr/lib/claude-code/claude", ANTHROPIC_MODEL=model)
    with subprocess.Popen(cmd, cwd=repo, env=env, stdin=subprocess.PIPE, start_new_session=True,
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True) as proc:
        try:
            signal.alarm(75)
            yield Chat(proc, None)
        finally:
            signal.alarm(0)
            with contextlib.suppress(BrokenPipeError):
                proc.stdin.close()
            try:
                proc.wait(6)
            except subprocess.TimeoutExpired:
                proc.kill()


def continuity(fh, home, client, model, via):
    batch = code("LOTE")
    with tempfile.TemporaryDirectory() as tmp:
        (Path(tmp) / "lote.py").write_text(f"print({batch!r})\n")
        with session(fh, home, client, model, via, tmp) as chat:
            chat.open(client, tmp, model, via)
            chat.prompt("Prueba de integración. Ejecuta solo el comando python3 lote.py y responde solo listo.")
            shown = [a for a in chat.actions.values() if "lote.py" in json.dumps([a.get("title"), a.get("rawInput")])]
            require(shown, "La acción no muestra el comando")
            require(all(a.get("status") == "completed" for a in shown), "Acción sin terminar")
            sid = chat.sid
            # El grupo incluye los procesos que abre el adaptador.
            os.killpg(chat.proc.pid, signal.SIGKILL)
        with session(fh, home, client, model, via, tmp) as chat:
            chat.open(client, tmp, model, via, sid)
            answer = chat.prompt("Sin usar herramientas, responde solo el código que imprimió el comando anterior.")
            require(batch in answer, "Perdió la conversación al reiniciar")
    print(client, "foreman" if via else "ACP directo", model, "continuidad OK", flush=True)


def question(fh, home, client, model, via):
    with tempfile.TemporaryDirectory() as tmp, session(fh, home, client, model, via, tmp) as chat:
        chat.question(client, tmp, model, via)
    print(client, "foreman" if via else "ACP directo", model, "pregunta OK", flush=True)


def timeout(*_):
    raise TimeoutError("Tiempo agotado")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fh", default="fh")
    parser.add_argument("--solo", choices=["pagina", "preguntas", "continuidad"], help="Solo para diagnóstico")
    parser.add_argument("--live", action="store_true", help="Ejecuta la misma tarea dentro y fuera de Foreman")
    args = parser.parse_args()
    packages = json.loads((ROOT / "adapters/package.json").read_text())["dependencies"]
    require(set(packages) == {"@agentclientprotocol/" + p for p in CLIENTS.values()},
            "Falta adaptar la prueba directa de un cliente")
    require(set(CLIENTS) == set(QUESTIONS), "Falta adaptar el diálogo del cliente")
    if not args.live:
        print("Matriz de adaptadores completa. Falta --live para comprobar ambos recorridos.")
        return
    fh = shutil.which(args.fh)
    require(fh, "No se encontró fh")
    fh = str(Path(fh).resolve())
    signal.signal(signal.SIGALRM, timeout)
    base = Path(os.getenv("FH_HOME", Path(os.getenv("XDG_DATA_HOME", Path.home()/".local/share"))/"foreman-harness"))
    require((base/"native/package-lock.json").read_bytes() == (ROOT/"adapters/package-lock.json").read_bytes(),
            "Los adaptadores instalados no coinciden con los del repositorio")
    profile = dict(name="Demo", occupation="Diseño", description="Prueba", tools=[], deliverables="HTML",
                   kind="custom", obsidian="none", clients=list(CLIENTS),
                   steps=[dict(id="entrega", label="Entrega", tools=[])])
    passed = True
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        shutil.copytree(base/"native", home/"native", symlinks=True)
        (home/"profile.json").write_text(json.dumps(profile))
        env = dict(os.environ, FH_HOME=tmp)
        report = subprocess.run([fh, "doctor", "--adapters"], env=env, capture_output=True)
        require(report.returncode == 0 and json.loads(report.stdout)["ok"], "Falló doctor --adapters")
        with subprocess.Popen([fh, "acp"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL, text=True) as proc:
            chat = Chat(proc, None)
            chat.request("initialize", protocolVersion=1, clientCapabilities={})
            info, _ = chat.request("session/new", cwd=tmp, mcpServers=[])
            models = [m["modelId"] for m in info["models"]["availableModels"]]
            proc.stdin.close()
        for client in CLIENTS:
            data = (code("LOTE"), code("LINO"), code("HILO"))
            model = next((m.split(":", 1)[1] for m in models if m.startswith(client + ":")), None)
            if not model:
                print(client, "sin modelo")
                passed = False
                continue
            for scenario in ([args.solo] if args.solo else ["pagina", "preguntas", "continuidad"]):
                for mode in ["foreman", "directo"]:
                    try:
                        if scenario == "pagina":
                            passed &= trial(fh, home, client, mode, model, data)
                        else:
                            check_acp = question if scenario == "preguntas" else continuity
                            check_acp(fh, home, client, model, mode == "foreman")
                    except (ValueError, TimeoutError, subprocess.SubprocessError, OSError) as exc:
                        error = str(exc) if type(exc) is ValueError else type(exc).__name__
                        print(client, scenario, mode, "falló", error, flush=True)
                        passed = False
    raise SystemExit(0 if passed else 1)


if __name__ == "__main__":
    os.umask(0o077)
    main()
