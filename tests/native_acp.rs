//! FH-031. Comando → respuesta local. Primer mensaje → cliente elegido, turno 1.
//! Mismo chat y cliente → siguiente turno. Otro chat, /new o cambio de cliente
//! → conversación independiente. Adaptador ausente → fallo visible sin sustitución.
#![cfg(target_os = "linux")]

use serde_json::{json, Value};
use std::{
    ffi::CString,
    fs,
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    os::{fd::FromRawFd, unix::fs::PermissionsExt},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

fn restricciones_turno(sid: &str, esperados: &[Value], avisos: &[Value]) -> Vec<&'static str> {
    let mut fallos = vec![];
    if avisos.iter().any(|v| {
        v["jsonrpc"] != "2.0"
            || v["method"] != "session/update"
            || v["params"]["sessionId"] != sid
            || v.get("id").is_some()
    }) {
        fallos.push("Cada aviso pertenece a la sesión de Foreman");
    }
    if avisos.iter().map(|v| &v["params"]["update"]).ne(esperados) {
        fallos.push("Cada evento llega intacto, una sola vez y en orden");
    }
    fallos
}

#[test]
fn modelo_del_turno_nativo_conserva_la_sesion_y_la_secuencia_publica() {
    let a = json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hola"}});
    let b = json!({"sessionUpdate":"usage_update","used":17,"size":128});
    let primero =
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fh","update":a}});
    let ultimo =
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fh","update":b}});
    let eventos = [a, b];
    let avisos = [primero.clone(), ultimo.clone()];
    assert!(restricciones_turno("fh", &eventos, &avisos).is_empty());
    assert_eq!(
        restricciones_turno("otra", &eventos, &avisos),
        ["Cada aviso pertenece a la sesión de Foreman"]
    );
    for incorrectos in [
        vec![ultimo.clone(), primero.clone()],
        vec![primero.clone(), primero, ultimo],
    ] {
        assert_eq!(
            restricciones_turno("fh", &eventos, &incorrectos),
            ["Cada evento llega intacto, una sola vez y en orden"]
        );
    }
}

const CODEX: (&str, &str) = ("codex-acp", "codex");
const CLAUDE: (&str, &str) = ("claude-agent-acp", "claude");

// El eco vuelve únicamente por ACP. No se abre un canal de escritura hacia el host.
const ADAPTADOR: &str = r#"#!/usr/bin/python3
import os, json, sys
assert not os.path.exists("/proc/self/fd/91")
from pathlib import Path
cliente = CLIENTE
host = Path(CASA)
assert not (host / 'data/profile.json').exists()
assert not (host / 'repo/privado').exists() and not Path('privado').exists()
otra = '.claude/.credentials.json' if cliente == 'codex' else '.codex/auth.json'
assert not (Path.home() / otra).exists()

def enviar(**datos):
    print(json.dumps(dict(jsonrpc='2.0', **datos)), flush=True)

def aviso(sid, tipo, **datos):
    enviar(method='session/update', params=dict(sessionId=sid, update=dict(sessionUpdate=tipo, **datos)))

inicializado = False
turnos = {}
pendientes = {}
for linea in sys.stdin:
    req = json.loads(linea)
    assert req['jsonrpc'] == '2.0'
    metodo, p = req['method'], req['params']
    if metodo == 'initialize':
        assert p['protocolVersion'] == 1 and not inicializado
        inicializado = True
        enviar(id=req['id'], result=dict(protocolVersion=1, authMethods=[],
            agentCapabilities=dict(promptCapabilities=dict(image=True))))
    elif metodo == 'session/new':
        assert inicializado
        sid = f'privada-{len(turnos)}'
        turnos[sid] = 0
        enviar(id=req['id'], result=dict(sessionId=sid))
    elif metodo == 'session/prompt':
        sid = p['sessionId']
        turnos[sid] += 1
        if p['prompt'][0].get('text') in ('Confirmar','Confirmar y cancelar'):
            enviar(id='permiso',method='session/request_permission',params=dict(sessionId=sid,
                toolCall=dict(title='mcp__foreman__arbitraria',toolCallId='x'),options=[dict(kind='allow_once',optionId='si')]))
            res=json.loads(sys.stdin.readline())
            assert res['result']['outcome']['outcome']=='cancelled'
            if p['prompt'][0]['text']=='Confirmar y cancelar':
                pendientes[sid]=req['id']
                continue
        aviso(sid, 'agent_message_chunk', content=dict(type='text',
            text=f'Respuesta libre de {cliente} · {turnos[sid]}.\n'))
        if p['prompt'] == [dict(type='text', text='Esperar cancelación')]:
            pendientes[sid] = req['id']
            continue
        aviso('ajena', 'agent_message_chunk', content=dict(type='text', text='ajeno'))
        aviso(sid, 'agent_thought_chunk', content=dict(type='text', text='interno'))
        aviso(sid, 'tool_call', toolCallId='t17', kind='read', title='Lectura', status='in_progress',rawInput=dict(note='privado'),_meta=dict(secret='privado'))
        aviso(sid, 'tool_call_update', toolCallId='t17', status='completed',rawOutput='privado',content=[dict(type='content',content=dict(type='text',text='privado'))])
        eco = json.dumps(p['prompt'], ensure_ascii=False, sort_keys=True, separators=(',', ':'))
        aviso(sid, 'agent_message_chunk', content=dict(type='text', text='Recibí ' + eco))
        aviso(sid, 'usage_update', used=17, size=128)
        enviar(id=req['id'], result=dict(stopReason='end_turn'))
        if p['prompt']==[dict(type='text',text='Petición tardía')]:
            import socket, time
            time.sleep(.05)
            peer=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM)
            peer.connect('/run/foreman.sock')
            peer.sendall(b'{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"software_guide"}}\n')
    elif metodo == 'session/cancel':
        enviar(id=pendientes.pop(p['sessionId']), result=dict(stopReason='cancelled'))
    else:
        enviar(id=req['id'], error=dict(code=-32601, message='Método desconocido'))
"#;

fn archivo(path: &Path, texto: &str, modo: u32) {
    fs::write(path, texto).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(modo)).unwrap();
}

// Detecta incluso un intento de usar el otro cliente que no llegue al chat.
fn instalar(casa: &Path, adaptadores: &[(&str, &str)]) -> fs::File {
    // SAFETY: el descriptor nuevo queda exclusivamente en manos de File.
    let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    assert!(fd >= 0);
    let lecturas = unsafe { fs::File::from_raw_fd(fd) };
    for &(nombre, cliente) in adaptadores {
        let programa = ADAPTADOR
            .replace("CLIENTE", &json!(cliente).to_string())
            .replace("CASA", &json!(casa).to_string());
        let path = casa.join("data/native/bin").join(nombre);
        archivo(&path, &programa, 0o755);
        let ruta = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: el descriptor y la ruta terminada en NUL siguen vivos.
        assert!(unsafe { libc::inotify_add_watch(fd, ruta.as_ptr(), libc::IN_ACCESS) } >= 0);
    }
    lecturas
}

struct Acp {
    casa: tempfile::TempDir,
    child: Child,
    entrada: ChildStdin,
    salida: mpsc::Receiver<Value>,
    lecturas: fs::File,
    id: u64,
    terminal: bool,
}

fn texto(mensaje: &str) -> Value {
    json!([{"type":"text","text":mensaje}])
}

impl Acp {
    fn iniciar(args: &[&str], adaptadores: &[(&str, &str)]) -> Self {
        let casa = tempfile::tempdir().unwrap();
        let home = casa.path();
        for ruta in [
            "",
            "repo",
            ".codex",
            ".claude",
            "data",
            "data/native",
            "data/native/bin",
        ] {
            let dir = home.join(ruta);
            fs::create_dir_all(&dir).unwrap();
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        }
        archivo(&home.join("repo/privado"), "privado", 0o600);
        for ruta in [".codex/auth.json", ".claude/.credentials.json"] {
            archivo(&home.join(ruta), r#"{"token":"ficticio"}"#, 0o600);
        }
        let perfil = json!({"name":"Prueba","occupation":"Diseño","description":"ACP","tools":[],
            "deliverables":"Texto","kind":"custom","obsidian":"none","clients":["codex","claude"],
            "steps":[{"id":"entrega","label":"Entrega","tools":[]}]});
        archivo(&home.join("data/profile.json"), &perfil.to_string(), 0o600);
        let lecturas = instalar(home, adaptadores);

        // El motor anterior llama a los CLI por ruta absoluta. Incluso en rojo
        // quedan fuera de alcance, y tampoco hay red ni credenciales heredadas.
        let mut cmd = Command::new("/usr/bin/bwrap");
        cmd.args([
            "--die-with-parent",
            "--unshare-user",
            "--unshare-net",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--bind",
        ])
        .arg(home)
        .arg(home);
        for cliente in [
            "/usr/lib/openai-codex/bin/codex",
            "/usr/lib/claude-code/claude",
        ] {
            if Path::new(cliente).exists() {
                cmd.args(["--ro-bind", "/usr/bin/false", cliente]);
            }
        }
        // El proceso ACP puede haber heredado archivos de su lanzador.
        // SAFETY: dup2 no asigna memoria y se ejecuta únicamente en el hijo.
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                if libc::dup2(2, 91) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd
            .args(["--", env!("CARGO_BIN_EXE_fh"), "acp"])
            .args(args)
            .env_clear()
            .env("HOME", home)
            .env("FH_HOME", home.join("data"))
            .env("PATH", home)
            .env("TMPDIR", home)
            .env(
                "LD_LIBRARY_PATH",
                std::env::var_os("LD_LIBRARY_PATH").unwrap_or_default(),
            )
            .current_dir(home.join("repo"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let entrada = child.stdin.take().unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, salida) = mpsc::channel();
        thread::spawn(move || {
            for linea in BufReader::new(out).lines() {
                if tx
                    .send(serde_json::from_str(&linea.unwrap()).unwrap())
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut acp = Self {
            casa,
            child,
            entrada,
            salida,
            lecturas,
            id: 0,
            terminal: !args.is_empty(),
        };
        let (res, _) = acp.pedir(
            "initialize",
            json!({"protocolVersion":1,"clientCapabilities":{}}),
        );
        assert_eq!(res["result"]["protocolVersion"], 1, "{res}");
        acp
    }

    fn leyo_adaptador(&self) -> bool {
        match (&self.lecturas).read(&mut [0; 1024]) {
            Ok(n) => n > 0,
            Err(e) if e.kind() == ErrorKind::WouldBlock => false,
            Err(e) => panic!("No se pudo observar el adaptador: {e}"),
        }
    }

    fn enviar(&mut self, mensaje: Value) {
        writeln!(self.entrada, "{mensaje}").unwrap();
        self.entrada.flush().unwrap();
    }

    fn siguiente(&self, limite: Instant) -> Value {
        self.salida
            .recv_timeout(limite.saturating_duration_since(Instant::now()))
            .expect("Falta respuesta ACP")
    }

    fn pedir(&mut self, metodo: &str, params: Value) -> (Value, Vec<Value>) {
        self.id += 1;
        self.enviar(json!({"jsonrpc":"2.0","id":self.id,"method":metodo,"params":params}));
        let limite = Instant::now() + Duration::from_secs(8);
        let mut avisos = vec![];
        loop {
            let v = self.siguiente(limite);
            if v.get("id").is_some() {
                assert_eq!(v["id"], self.id, "{v}");
                return (v, avisos);
            }
            avisos.push(v);
        }
    }

    fn sesion(&mut self, cliente: &str) -> String {
        let (res, _) = self.pedir(
            "session/new",
            json!({"cwd":self.casa.path().join("repo"),"mcpServers":[]}),
        );
        assert_eq!(res["result"]["modes"]["currentModeId"], cliente, "{res}");
        let sid = res["result"]["sessionId"].as_str().unwrap().to_owned();
        if self.terminal {
            let limite = Instant::now() + Duration::from_secs(5);
            for tipo in ["available_commands_update", "agent_message_chunk"] {
                assert_eq!(
                    self.siguiente(limite)["params"]["update"]["sessionUpdate"],
                    tipo
                );
            }
        }
        sid
    }

    fn prompt(&mut self, sid: &str, bloques: Value) -> (Value, Vec<Value>) {
        self.pedir("session/prompt", json!({"sessionId":sid,"prompt":bloques}))
    }

    fn local(&mut self, sid: &str, comando: &str, esperado: &str) {
        let (res, avisos) = self.prompt(sid, texto(comando));
        assert_eq!(res["result"]["stopReason"], "end_turn", "{res}");
        let mensaje = avisos
            .iter()
            .filter_map(|v| v["params"]["update"]["content"]["text"].as_str())
            .collect::<String>();
        assert!(
            mensaje.contains(esperado) && !mensaje.contains("Respuesta libre"),
            "{comando}: {avisos:?}"
        );
    }

    fn turno(&mut self, sid: &str, cliente: &str, numero: usize, bloques: Value) {
        let esperados = [
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":format!("Respuesta libre de {cliente} · {numero}.\n")}}),
            json!({"sessionUpdate":"tool_call","toolCallId":"t17","kind":"read","title":"Lectura","status":"in_progress"}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"t17","status":"completed"}),
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":format!("Recibí {bloques}")}}),
            json!({"sessionUpdate":"usage_update","used":17,"size":128}),
        ];
        let (res, avisos) = self.prompt(sid, bloques);
        assert_eq!(
            restricciones_turno(sid, &esperados, &avisos),
            Vec::<&str>::new(),
            "{cliente} turno {numero}: {res}, {avisos:?}"
        );
        assert_eq!(res["result"]["stopReason"], "end_turn", "{res}");
    }
}

impl Drop for Acp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn linear_entrega_texto_e_imagen_sin_reescribir_y_conserva_el_segundo_turno() {
    let mut acp = Acp::iniciar(&[], &[CODEX, CLAUDE]);
    let sid = acp.sesion("codex");
    let bloques = json!([
        {"type":"text","text":"  ¿Dónde\tva el cafe\u{301}?\n"},
        {"type":"image","mimeType":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="},
        {"type":"text","text":"\u{a0} 私 🐦  \n"}
    ]);
    acp.turno(&sid, "codex", 1, bloques);
    acp.turno(&sid, "codex", 2, texto("  ¿Y después?  "));
}

#[test]
fn terminal_abre_el_cliente_elegido_solo_al_conversar_y_new_reinicia_su_historial() {
    for cliente in [CODEX, CLAUDE] {
        let mut acp = Acp::iniciar(&["--terminal", cliente.1], &[cliente]);
        let sid = acp.sesion(cliente.1);
        acp.local(&sid, "/status", cliente.1);
        acp.local(&sid, "/permisos", "Permisos");
        acp.local(&sid, "/new", "sin encargo");
        assert!(!acp.leyo_adaptador(), "Los comandos son locales");
        acp.turno(&sid, cliente.1, 1, texto("  primer turno\t"));
        assert!(
            acp.leyo_adaptador(),
            "El observador debe detectar la lectura real"
        );
        acp.local(&sid, "/status", cliente.1);
        acp.turno(
            &sid,
            cliente.1,
            2,
            json!([
                {"type":"text","text":"otra "},{"type":"text","text":" pregunta\n"}
            ]),
        );
        acp.local(&sid, "/new", "sin encargo");
        acp.turno(&sid, cliente.1, 1, texto("otra conversación"));
    }
}

#[test]
fn cambiar_de_cliente_en_linear_no_transfiere_el_historial_ni_cambia_otro_chat() {
    let mut acp = Acp::iniciar(&[], &[CODEX, CLAUDE]);
    let a = acp.sesion("codex");
    let b = acp.sesion("codex");
    acp.turno(&a, "codex", 1, texto("Privado de A"));
    acp.turno(&b, "codex", 1, texto("Privado de B"));
    let (res, _) = acp.pedir(
        "session/set_model",
        json!({"sessionId":a,"modelId":"claude"}),
    );
    assert!(res.get("result").is_some(), "{res}");
    acp.turno(&a, "claude", 1, texto("Primer mensaje para Claude"));
    acp.turno(&b, "codex", 2, texto("Sigo con Codex"));
}

#[test]
fn se_puede_cancelar_al_recibir_el_primer_fragmento_sin_esperar_el_fin_del_turno() {
    let mut acp = Acp::iniciar(&["--terminal", "claude"], &[CODEX, CLAUDE]);
    let sid = acp.sesion("claude");
    acp.id += 1;
    acp.enviar(
        json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt",
        "params":{"sessionId":sid,"prompt":texto("Esperar cancelación")}}),
    );
    let limite = Instant::now() + Duration::from_secs(8);
    let aviso = acp.siguiente(limite);
    let inicio = json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Respuesta libre de claude · 1.\n"}});
    assert_eq!(
        restricciones_turno(&sid, &[inicio], std::slice::from_ref(&aviso)),
        Vec::<&str>::new(),
        "{aviso}"
    );
    acp.enviar(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":sid}}));
    let res = acp.siguiente(limite);
    assert_eq!(res["id"], acp.id, "{res}");
    assert_eq!(res["result"]["stopReason"], "cancelled", "{res}");
    acp.local(&sid, "/status", "claude");
    acp.turno(&sid, "claude", 2, texto("Continuar"));
}

#[test]
fn si_falta_el_cliente_elegido_se_informa_el_fallo_sin_invocar_al_otro() {
    for (elegido, otro) in [(CLAUDE, CODEX), (CODEX, CLAUDE)] {
        let mut acp = Acp::iniciar(&["--terminal", elegido.1], &[otro]);
        let sid = acp.sesion(elegido.1);
        let (res, avisos) = acp.prompt(&sid, texto("Solo para el cliente elegido"));
        assert!(res.get("error").is_some(), "{res}");
        assert!(!acp.leyo_adaptador(), "Se invocó a {}", otro.1);
        let error = res["error"]["message"].as_str().unwrap_or_default();
        let mut mensaje = error.to_owned();
        for aviso in &avisos {
            let evento = &aviso["params"]["update"];
            assert_eq!(evento["sessionUpdate"], "agent_message_chunk", "{avisos:?}");
            mensaje.push_str(evento["content"]["text"].as_str().unwrap());
        }
        assert!(!mensaje.trim().is_empty(), "{res} {avisos:?}");
        acp.local(&sid, "/status", elegido.1);
    }
}

#[test]
fn un_comando_dividido_en_bloques_se_procesa_siempre_en_foreman() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    let sid = acp.sesion("codex");
    let (result, _) = acp.prompt(
        &sid,
        json!([{"type":"text","text":"/permisos "},{"type":"text","text":"quitar todo"}]),
    );
    assert_eq!(result["result"]["stopReason"], "end_turn");
    assert!(!acp.leyo_adaptador());
}

#[test]
fn un_titulo_aparente_de_foreman_no_autoriza_una_operacion_del_adaptador() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    let sid = acp.sesion("codex");
    acp.id += 1;
    acp.enviar(json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt","params":{"sessionId":sid,"prompt":texto("Confirmar")}}));
    let limit = Instant::now() + Duration::from_secs(5);
    let permission = acp.siguiente(limit);
    assert_eq!(permission["method"], "session/request_permission");
    acp.enviar(json!({"jsonrpc":"2.0","id":permission["id"],"result":{"outcome":{"outcome":"selected","optionId":"reject"}}}));
    loop {
        let frame = acp.siguiente(limit);
        if frame.get("id").is_some() {
            assert_eq!(frame["result"]["stopReason"], "end_turn");
            break;
        }
    }
}

#[test]
fn una_llamada_mcp_entre_turnos_no_se_ejecuta_con_el_siguiente_mensaje() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    let sid = acp.sesion("codex");
    acp.turno(&sid, "codex", 1, texto("Petición tardía"));
    thread::sleep(Duration::from_millis(220));
    let (res, avisos) = acp.prompt(&sid, texto("Otra pregunta"));
    assert!(res.get("error").is_some());
    assert!(!json!(avisos).to_string().contains("Respuesta libre"));
}

#[test]
fn cancelar_durante_una_confirmacion_conserva_el_historial_si_el_cliente_responde() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    let sid = acp.sesion("codex");
    acp.turno(&sid, "codex", 1, texto("Primero"));
    acp.id += 1;
    acp.enviar(json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt","params":{"sessionId":sid,"prompt":texto("Confirmar y cancelar")}}));
    let limit = Instant::now() + Duration::from_secs(5);
    let permission = acp.siguiente(limit);
    assert_eq!(permission["method"], "session/request_permission");
    acp.enviar(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":sid}}));
    let res = acp.siguiente(limit);
    assert_eq!(res["result"]["stopReason"], "cancelled");
    acp.turno(&sid, "codex", 3, texto("Continuar"));
}
