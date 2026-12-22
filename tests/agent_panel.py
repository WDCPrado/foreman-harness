"""Contrato local del panel; ejecutar: python3 tests/agent_panel.py -v.

Modelo manual (tabla de decisión, sin optimización):
- rol y cliente conocidos, revisión vigente y valores del catálogo/inherit: guardar.
- modelo ajeno, esfuerzo ajeno, revisión vieja o destino inventado: rechazar.
- enlace de archivo o directorio: omitir o rechazar, nunca escribir su destino.
- inherit de modelo y esfuerzo son independientes; preservar el resto del archivo.
Todas las entradas y los destinos externos son ficticios y temporales.
"""
import copy
import http.client
import json
import subprocess
import importlib.util
import os
from pathlib import Path
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import patch


ROLES = {"implementador": {"claude": "constructor", "codex": "builder"}}
MODELS = {
    "claude": [{"id": "claude-opus-5-6", "name": "Opus", "efforts": ["high", "medium"]}],
    "codex": [{"id": "gpt-6.1", "name": "GPT", "efforts": ["high", "medium"]}],
}
CLAUDE = '''---
name: Nombre distinto al archivo
description: Un constructor de prueba
model: claude-opus-5-6
effort: high
tools: Read, Edit
---
# Instrucciones privadas ficticias
Conserva este prompt y sus acentos: acción.\n'''
CODEX = '''name = "Otro nombre interno"
model = "gpt-6.1"
model_reasoning_effort = "high"
developer_instructions = """\nConserva el prompt TOML.\nSegunda línea.\n"""
[metadata]
color = "azul"
'''


def restricciones_snapshot(salida, esperados, modelos):
    """Restricciones del contrato; no consulta el módulo ni calcula revisiones."""
    fallos = []
    if salida.get("models") != modelos:
        fallos.append("El catálogo debe conservarse")
    agentes = salida.get("agents", [])
    claves = [(a.get("role"), a.get("client")) for a in agentes]
    if len(claves) != len(set(claves)):
        fallos.append("Cada rol y cliente aparece una sola vez")
    if set(claves) != set(esperados):
        fallos.append("Solo aparecen los agentes autorizados")
    for a in agentes:
        esperado = esperados.get((a.get("role"), a.get("client")))
        if esperado is None:
            continue
        if any(a.get(k) != v for k, v in esperado.items()):
            fallos.append("Los valores del agente deben coincidir con su archivo")
        revision = a.get("revision")
        if not isinstance(revision, str) or not revision:
            fallos.append("Cada agente necesita una revisión no vacía")
    return fallos


class ModeloManual(unittest.TestCase):
    def test_modelo_snapshot_acepta_ejemplo_manual_y_detecta_infactible(self):
        esperado = {("implementador", "claude"): {
            "label": "Implementador", "name": "constructor", "model": "inherit", "effort": "high"}}
        manual = {"agents": [{"role": "implementador", "client": "claude",
                    **esperado[("implementador", "claude")], "revision": "abc123"}], "models": MODELS}
        for salida, errores in [(manual, []), ({**manual, "models": {}}, ["El catálogo debe conservarse"]),
                                 ({**manual, "agents": []}, ["Solo aparecen los agentes autorizados"])]:
            real = restricciones_snapshot(salida, esperado, MODELS)
            if real != errores:
                raise RuntimeError(f"Preparación inválida del modelo: {real!r} != {errores!r}")


class PanelLocal(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.home = Path(self.tmp.name) / "home"
        self.home.mkdir()
        self.env = patch.dict(os.environ, {"HOME": str(self.home)})
        self.env.start()
        self.addCleanup(self.env.stop)
        self.roles = copy.deepcopy(ROLES)
        self.models = copy.deepcopy(MODELS)
        self.paths = {"claude": self.home / ".claude/agents/constructor.md",
                      "codex": self.home / ".codex/agents/builder.toml"}
        for client, contenido in [("claude", CLAUDE), ("codex", CODEX)]:
            self.paths[client].parent.mkdir(parents=True)
            self.paths[client].write_text(contenido, encoding="utf-8")
        ruta = Path(__file__).resolve().parents[1] / "src/agent_panel.py"
        spec = importlib.util.spec_from_file_location("agent_panel_contrato", ruta)
        self.api = importlib.util.module_from_spec(spec)
        sys.modules[spec.name] = self.api
        self.addCleanup(sys.modules.pop, spec.name, None)
        spec.loader.exec_module(self.api)

    def snapshot(self):
        return self.api.snapshot(self.home, self.roles, self.models)

    def agent(self, client):
        return next(a for a in self.snapshot()["agents"] if a["client"] == client)

    def change(self, selected_client, **valores):
        return {"role": "implementador", "client": selected_client,
                "model": self.models[selected_client][0]["id"], "effort": "medium",
                "revision": self.agent(selected_client)["revision"], **valores}

    def update(self, cambio):
        return self.api.update(self.home, self.roles, self.models, cambio)

    def contenido(self):
        return {c: p.read_bytes() for c, p in self.paths.items()}

    def test_servidor_local_solo_guarda_con_credencial_y_origen_del_panel(self):
        src = Path(__file__).resolve().parents[1] / "src"
        code = "\n".join((src / f).read_text() for f in ["agent_panel.py", "agents_server.py"])
        with subprocess.Popen([sys.executable, "-I", "-c", code], text=True,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
            try:
                json.dump(dict(roles=self.roles, models=self.models, html="Agentes"), child.stdin)
                child.stdin.close()
                origin, token = child.stdout.readline().strip().split("/#")
                self.assertTrue(origin.startswith("http://127.0.0.1:"))
                def send(method, path, **headers):
                    conn = http.client.HTTPConnection(origin.split("//")[1], timeout=4)
                    try:
                        data = json.dumps(self.change("claude")) if method == "POST" else None
                        conn.request(method, path, data, {"Content-Type":"application/json", **headers})
                        reply = conn.getresponse()
                        body = reply.read().decode()
                        self.assertNotIn(token, body)
                        self.assertNotIn("Instrucciones privadas", body)
                        return reply.status
                    finally:
                        conn.close()

                auth = {"Authorization":"Bearer " + token}
                before = self.contenido()
                self.assertEqual(send("GET", "/"), 200)
                self.assertEqual(send("GET", "/api/agents"), 401)
                self.assertEqual(send("GET", "/api/agents", Host="otro.test", **auth), 403)
                self.assertEqual(send("GET", "/api/agents", **auth), 200)
                self.assertEqual(send("POST", "/api/agents", **auth), 403)
                self.assertEqual(send("POST", "/api/agents", Origin="https://otro.test", **auth), 403)
                self.assertEqual(before, self.contenido())
                self.assertEqual(send("POST", "/api/agents", Origin=origin, **auth), 200)
                self.assertEqual(self.agent("claude")["effort"], "medium")
                self.assertEqual(self.contenido()["codex"], before["codex"])
            finally:
                child.terminate()

    def test_snapshot_asigna_por_stem_y_conserva_catalogo(self):
        esperado = {("implementador", c): {"label": "Implementador", "name": ROLES["implementador"][c],
                     "model": MODELS[c][0]["id"], "effort": "high"} for c in self.paths}
        antes = self.contenido()
        self.assertEqual(restricciones_snapshot(self.snapshot(), esperado, self.models), [])
        self.assertEqual(self.contenido(), antes)
        self.assertEqual(self.snapshot(), self.snapshot())
        self.assertEqual(self.roles, ROLES)
        self.assertEqual(self.models, MODELS)

    def test_actualizar_esfuerzo_conserva_prompt_campos_y_otro_cliente(self):
        for client in self.paths:
            with self.subTest(client=client):
                antes = self.contenido()
                revision = self.agent(client)["revision"]
                self.update(self.change(client))
                agente = self.agent(client)
                self.assertEqual(agente["effort"], "medium")
                self.assertEqual(agente["model"], self.models[client][0]["id"])
                self.assertNotEqual(agente["revision"], revision)
                otro = "codex" if client == "claude" else "claude"
                self.assertEqual(self.paths[otro].read_bytes(), antes[otro])
                texto = self.paths[client].read_text()
                if client == "claude":
                    self.assertEqual(texto.split("---", 2)[2], CLAUDE.split("---", 2)[2])
                    for campo in ["name: Nombre distinto al archivo", "description: Un constructor de prueba", "tools: Read, Edit"]:
                        self.assertIn(campo, texto)
                else:
                    inicial, final = tomllib.loads(CODEX), tomllib.loads(texto)
                    for campo in ["name", "developer_instructions", "metadata"]:
                        self.assertEqual(final[campo], inicial[campo])

    def test_modelo_y_esfuerzo_se_heredan_por_separado_y_juntos(self):
        for client in self.paths:
            for modelo, esfuerzo in [("inherit", "medium"), (self.models[client][0]["id"], "inherit"), ("inherit", "inherit")]:
                with self.subTest(client=client, model=modelo, effort=esfuerzo):
                    self.update(self.change(client, model=modelo, effort=esfuerzo))
                    agente = self.agent(client)
                    self.assertEqual((agente["model"], agente["effort"]), (modelo, esfuerzo))
                    texto = self.paths[client].read_text()
                    if client == "codex":
                        config = tomllib.loads(texto)
                        self.assertEqual("model" in config, modelo != "inherit")
                        self.assertEqual("model_reasoning_effort" in config, esfuerzo != "inherit")
                    else:
                        cabecera = texto.split("---", 2)[1]
                        self.assertIn(f"model: {modelo}", cabecera)
                        if esfuerzo == "inherit":
                            self.assertFalse(any(line.strip().startswith("effort:") for line in cabecera.splitlines()))

    def test_rechaza_valores_ajenos_sin_escribir(self):
        for client in self.paths:
            for invalido in [{"model": "modelo-inventado"}, {"model": self.models["codex" if client == "claude" else "claude"][0]["id"]},
                             {"effort": "ultra"}, {"role": "fantasma"}, {"role": "../../externo"}, {"client": "otro"},
                             {"revision": "revision-vieja"}, {"path": "/tmp/no-autorizado"}]:
                with self.subTest(client=client, invalido=invalido):
                    antes = self.contenido()
                    with self.assertRaises((ValueError, PermissionError)):
                        self.update(self.change(client, **invalido))
                    self.assertEqual(self.contenido(), antes)

    def test_revision_obsoleta_tras_editar_prompt_rechaza_sin_perder_edicion(self):
        for client, path in self.paths.items():
            with self.subTest(client=client):
                cambio = self.change(client)
                path.write_text(path.read_text() + "\n# Edición concurrente\n")
                antes = self.contenido()
                self.assertNotEqual(self.agent(client)["revision"], cambio["revision"])
                with self.assertRaises((ValueError, PermissionError)):
                    self.update(cambio)
                self.assertEqual(self.contenido(), antes)

    def test_claves_ausentes_se_muestran_como_heredadas(self):
        self.paths["claude"].write_text(CLAUDE.replace("model: claude-opus-5-6\n", "model: inherit\n").replace("effort: high\n", ""))
        self.paths["codex"].write_text(CODEX.replace('model = "gpt-6.1"\n', "").replace('model_reasoning_effort = "high"\n', ""))
        for client in self.paths:
            with self.subTest(client=client):
                agente = self.agent(client)
                self.assertEqual((agente["model"], agente["effort"]), ("inherit", "inherit"))

    def test_alias_con_ruta_inventada_no_modifica_archivo_externo(self):
        with tempfile.TemporaryDirectory() as raiz:
            externo = Path(raiz) / "externo.md"
            externo.write_text(CLAUDE)
            cambio = self.change("claude")
            self.roles["implementador"]["claude"] = str(externo.with_suffix(""))
            antes = externo.read_bytes()
            try:
                vista = self.snapshot()
            except (ValueError, PermissionError):
                pass
            else:
                self.assertFalse(any(a["client"] == "claude" for a in vista["agents"]))
            with self.assertRaises((ValueError, PermissionError)):
                self.update(cambio)
            self.assertEqual(externo.read_bytes(), antes)

    def test_archivo_o_directorio_enlazado_no_se_escribe(self):
        for client in self.paths:
            for tipo in ["archivo", "directorio"]:
                with self.subTest(client=client, tipo=tipo), tempfile.TemporaryDirectory() as raiz:
                    externo = Path(raiz)
                    path = self.paths[client]
                    cambio = self.change(client)
                    original = path.read_bytes()
                    destino = externo / path.name
                    destino.write_bytes(original)
                    path.unlink()
                    if tipo == "archivo":
                        path.symlink_to(destino)
                    else:
                        path.parent.rmdir()
                        path.parent.symlink_to(externo, target_is_directory=True)
                    try:
                        try:
                            vista = self.snapshot()
                        except (ValueError, PermissionError):
                            pass
                        else:
                            self.assertFalse(any(a["client"] == client for a in vista["agents"]))
                        with self.assertRaises((ValueError, PermissionError)):
                            self.update(cambio)
                        self.assertEqual(destino.read_bytes(), original)
                        self.assertEqual(list(externo.iterdir()), [destino])
                        self.assertTrue((path if tipo == "archivo" else path.parent).is_symlink())
                    finally:
                        if tipo == "archivo":
                            path.unlink()
                        else:
                            path.parent.unlink()
                            path.parent.mkdir()
                        path.write_bytes(original)


    def test_separador_indentado_pertenece_a_descripcion_no_cierra_cabecera(self):
        descripcion = "description: |\n  Primera línea\n  ---\n  Última línea\n"
        texto = CLAUDE.replace("description: Un constructor de prueba\n", descripcion)
        self.paths["claude"].write_text(texto)
        self.assertEqual(self.agent("claude")["model"], "claude-opus-5-6")
        self.assertEqual(self.agent("claude")["effort"], "high")
        self.update(self.change("claude"))
        self.assertEqual(self.paths["claude"].read_text(), texto.replace("effort: high", "effort: medium"))

    def test_cambiar_solo_esfuerzo_preserva_linea_modelo_con_comentario(self):
        for client, texto, linea in [
            ("claude", CLAUDE, "model: claude-opus-5-6"),
            ("codex", CODEX, 'model = "gpt-6.1"'),
        ]:
            with self.subTest(client=client):
                texto = texto.replace(linea, linea + "  # Conserva este comentario")
                self.paths[client].write_text(texto)
                self.update(self.change(client))
                esperado = texto.replace("effort: high", "effort: medium") if client == "claude" else texto.replace('model_reasoning_effort = "high"', 'model_reasoning_effort = "medium"')
                self.assertEqual(self.paths[client].read_text(), esperado)

    def test_espejo_divergente_rechaza_sin_modificar_ningun_archivo(self):
        for client, setup in [("claude", "local-claude-setup"), ("codex", "codex-local-setup")]:
            with self.subTest(client=client):
                espejo = self.home / "Projects/harness" / setup / "agents" / self.paths[client].name
                espejo.parent.mkdir(parents=True)
                espejo.write_bytes(self.paths[client].read_bytes() + b"\n# Cambio personal\n")
                antes, antes_espejo = self.contenido(), espejo.read_bytes()
                with self.assertRaises((ValueError, PermissionError)):
                    self.update(self.change(client))
                self.assertEqual(self.contenido(), antes)
                self.assertEqual(espejo.read_bytes(), antes_espejo)
                self.assertEqual(list(espejo.parent.iterdir()), [espejo])
                self.assertEqual(list(self.paths[client].parent.iterdir()), [self.paths[client]])

if __name__ == "__main__":
    unittest.main()
