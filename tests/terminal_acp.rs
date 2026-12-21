//! Solo terminal admite FIFO (16 pendientes o completados) y difiere hasta 16 rechazos
//! de prompt por lote. Cancelar termina pendientes y permiso. Linear rechaza de inmediato.
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::PermissionsExt,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};
use wait_timeout::ChildExt;

struct Acp {
    child: Child,
    input: ChildStdin,
    output: mpsc::Receiver<Value>,
    home: tempfile::TempDir,
}
impl Acp {
    fn start(args: &[&str]) -> Self {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join("data");
        fs::create_dir(&data).unwrap();
        fs::set_permissions(&data, fs::Permissions::from_mode(0o700)).unwrap();
        let profile = data.join("profile.json");
        fs::write(&profile, json!({"name":"Prueba", "occupation":"Diseño", "description":"ACP", "tools":[],
            "deliverables":"Texto", "kind":"custom", "obsidian":"none", "clients":["codex","claude"],
            "steps":[{"id":"entrega","label":"Entrega","tools":[]}]}).to_string()).unwrap();
        fs::set_permissions(profile, fs::Permissions::from_mode(0o600)).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_fh"))
            .arg("acp")
            .args(args)
            .env_clear()
            .env("HOME", home.path())
            .env("FH_HOME", data)
            .env("PATH", home.path())
            .env(
                "LD_LIBRARY_PATH",
                std::env::var("LD_LIBRARY_PATH").unwrap_or_default(),
            )
            .current_dir(home.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, output) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(out).lines() {
                let value = serde_json::from_str(&line.unwrap()).unwrap();
                if tx.send(value).is_err() {
                    break;
                }
            }
        });
        let mut acp = Self {
            child,
            input,
            output,
            home,
        };
        acp.send(
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}),
        );
        assert_eq!(acp.next()["result"]["protocolVersion"], 1);
        acp
    }
    fn send(&mut self, value: Value) {
        writeln!(self.input, "{value}").unwrap();
        self.input.flush().unwrap();
    }
    fn next(&self) -> Value {
        self.output
            .recv_timeout(Duration::from_secs(5))
            .expect("respuesta ACP")
    }
    fn response(&self, id: u64) -> (Value, Vec<Value>) {
        let mut notices = vec![];
        loop {
            let value = self.next();
            if value["id"] == id {
                return (value, notices);
            }
            notices.push(value);
        }
    }
    fn session(&mut self, terminal: bool) -> String {
        self.send(
            json!({"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":self.home.path(),
            "mcpServers":[{"type":"http","name":"linear_workbench","url":"http://127.0.0.1:9/mcp",
                "headers":[{"name":"Authorization","value":"Bearer fixture"}]}]}}),
        );
        let (value, _) = self.response(2);
        assert!(value.get("error").is_none(), "{value}");
        assert_eq!(
            value["result"]["modes"]["availableModes"]
                .as_array()
                .unwrap()
                .len(),
            7
        );
        let sid = value["result"]["sessionId"].as_str().unwrap().to_owned();
        if terminal {
            let commands = self.next();
            assert_eq!(
                commands["params"]["update"]["sessionUpdate"],
                "available_commands_update"
            );
            let names = commands["params"]["update"]["availableCommands"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v["name"].as_str().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(
                names,
                vec!["status", "new", "work", "route", "permisos", "complete", "help"]
            );
            let welcome = self.next();
            assert!(welcome["params"]["update"]["content"]["text"]
                .as_str()
                .is_some_and(|s| !s.is_empty()));
        }
        sid
    }
    fn prompt(&mut self, id: u64, sid: &str, text: &str) {
        self.send(json!({"jsonrpc":"2.0","id":id,"method":"session/prompt",
            "params":{"sessionId":sid,"prompt":[{"type":"text","text":text}]}}));
    }
    fn block(&mut self, sid: &str) -> Value {
        self.prompt(10, sid, "/mcp linear_workbench");
        let ask = self.next();
        assert_eq!(ask["method"], "session/request_permission");
        ask
    }
    // El lector procesa el cambio de modo después de los prompts. Su respuesta
    // delimita qué recibió Toad mientras el permiso seguía pendiente.
    fn busy_barrier(&mut self, id: u64, sid: &str) -> Vec<Value> {
        self.send(json!({"jsonrpc":"2.0","id":id,"method":"session/set_mode",
            "params":{"sessionId":sid,"modeId":"claude"}}));
        let (busy, notices) = self.response(id);
        assert!(busy.get("error").is_some());
        notices
    }
}
impl Drop for Acp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn terminal_anuncia_modos_y_sincroniza_seleccion_por_ambos_caminos() {
    let mut acp = Acp::start(&["--terminal", "claude"]);
    let sid = acp.session(true);
    acp.send(json!({"jsonrpc":"2.0","id":3,"method":"session/set_mode","params":{"sessionId":sid,"modeId":"codex"}}));
    let (reply, notices) = acp.response(3);
    assert_eq!(reply["result"], json!({}));
    assert_eq!(
        notices[0]["params"]["update"],
        json!({"sessionUpdate":"current_mode_update","currentModeId":"codex:gpt-6.3-astra"})
    );
    assert!(notices.iter().any(|v| {
        let update = &v["params"]["update"];
        update["sessionUpdate"] == "config_option_update"
            && update["configOptions"][0]["currentValue"] == "codex:gpt-6.3-astra"
    }));
    acp.prompt(4, &sid, "/model claude");
    let (reply, notices) = acp.response(4);
    assert_eq!(reply["result"]["stopReason"], "end_turn");
    assert!(notices
        .iter()
        .any(|v| v["params"]["update"]["currentModeId"] == "claude:opus"));
    acp.send(json!({"jsonrpc":"2.0","id":5,"method":"session/set_mode","params":{"sessionId":sid,"modeId":"ajeno"}}));
    assert!(acp.response(5).0.get("error").is_some());
}

// Tabla Toad: con permiso pendiente, solo avisos; al cerrar el lote,
// un resultado por mensaje admitido y un error por cada rechazo.
fn restricciones_toad(antes: &[Value], despues: &[Value], rechazados: &[u64]) -> Vec<&'static str> {
    let mut fallos = vec![];
    if antes.iter().any(|v| v.get("id").is_some()) {
        fallos.push("Toad perdió Esc durante el turno");
    }
    let respuestas = despues
        .iter()
        .filter(|v| v.get("id").is_some())
        .collect::<Vec<_>>();
    if respuestas.len() != rechazados.len()
        || rechazados.iter().any(|id| {
            respuestas
                .iter()
                .filter(|v| v["id"] == *id && v["error"]["code"] == -32602)
                .count()
                != 1
        })
    {
        fallos.push("Falta un rechazo o se respondió dos veces");
    }
    fallos
}

#[test]
fn modelo_toad_conserva_esc_hasta_el_cierre_y_recibe_cada_error_una_vez() {
    let rechazo = json!({"id":11,"error":{"code":-32602}});
    let uno = std::slice::from_ref(&rechazo);
    assert!(restricciones_toad(&[], uno, &[11]).is_empty());
    assert_eq!(
        restricciones_toad(uno, &[], &[11]),
        [
            "Toad perdió Esc durante el turno",
            "Falta un rechazo o se respondió dos veces"
        ]
    );
    assert_eq!(
        restricciones_toad(&[], &[rechazo.clone(), rechazo], &[11]),
        ["Falta un rechazo o se respondió dos veces"]
    );
}

#[test]
fn status_durante_un_permiso_conserva_esc_hasta_terminar_el_lote() {
    let mut acp = Acp::start(&["--terminal"]);
    let sid = acp.session(true);
    let ask = acp.block(&sid);
    acp.prompt(11, &sid, "/status");
    let antes = acp.busy_barrier(12, &sid);
    assert_eq!(restricciones_toad(&antes, &[], &[]), Vec::<&str>::new());
    acp.send(json!({"jsonrpc":"2.0","id":ask["id"],"result":{"outcome":{"outcome":"selected","optionId":"reject"}}}));
    let (reply, notices) = acp.response(10);
    assert!(notices.iter().all(|v| v.get("id").is_none()));
    assert_eq!(reply["result"]["stopReason"], "end_turn");
    acp.prompt(13, &sid, "/status");
    let (status, despues) = acp.response(13);
    assert_eq!(
        restricciones_toad(&antes, &despues, &[11]),
        Vec::<&str>::new()
    );
    assert_eq!(status["result"]["stopReason"], "end_turn");
}

#[test]
fn al_superar_dieciseis_rechazos_toad_cancela_el_lote_y_recupera_la_sesion() {
    let mut acp = Acp::start(&["--terminal"]);
    let sid = acp.session(true);
    acp.block(&sid);
    acp.prompt(11, &sid, "pendiente");
    for id in 20..36 {
        acp.prompt(id, &sid, "/status");
    }
    let antes = acp.busy_barrier(12, &sid);
    assert_eq!(restricciones_toad(&antes, &[], &[]), Vec::<&str>::new());
    acp.prompt(36, &sid, "/status");
    for id in [10, 11] {
        let (reply, notices) = acp.response(id);
        assert!(notices.iter().all(|v| v.get("id").is_none()));
        assert_eq!(reply["result"]["stopReason"], "cancelled");
    }
    acp.prompt(40, &sid, "/status");
    let (status, despues) = acp.response(40);
    assert_eq!(
        restricciones_toad(&antes, &despues, &(20..=36).collect::<Vec<_>>()),
        Vec::<&str>::new()
    );
    assert_eq!(status["result"]["stopReason"], "end_turn");
}

#[test]
fn cola_terminal_es_acotada_y_cancelar_descarta_pendientes_y_permiso() {
    let mut acp = Acp::start(&["--terminal"]);
    let sid = acp.session(true);
    let ask = acp.block(&sid);
    for id in 20..36 {
        acp.prompt(id, &sid, "mensaje pendiente");
    }
    acp.prompt(36, &sid, "desborde");
    acp.prompt(37, &sid, "/model claude");
    let antes = acp.busy_barrier(38, &sid);
    assert_eq!(restricciones_toad(&antes, &[], &[]), Vec::<&str>::new());
    acp.send(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":sid}}));
    let mut ids = vec![];
    while ids.len() < 17 {
        let v = acp.next();
        if let Some(id) = v["id"].as_u64() {
            assert_eq!(v["result"]["stopReason"], "cancelled", "{v}");
            ids.push(id);
        }
    }
    assert_eq!(ids[0], 10);
    assert_eq!(&ids[1..], &(20..36).collect::<Vec<_>>());
    acp.send(json!({"jsonrpc":"2.0","id":ask["id"],"result":{"outcome":{"outcome":"selected","optionId":"allow-once"}}}));
    acp.prompt(40, &sid, "/status");
    let (status, despues) = acp.response(40);
    assert_eq!(
        restricciones_toad(&antes, &despues, &[36, 37]),
        Vec::<&str>::new()
    );
    assert_eq!(status["result"]["stopReason"], "end_turn");
    let next = acp.block(&sid);
    assert_ne!(ask["id"], next["id"]);
    assert_ne!(
        ask["params"]["toolCall"]["toolCallId"],
        next["params"]["toolCall"]["toolCallId"]
    );
    acp.send(json!({"jsonrpc":"2.0","id":ask["id"],"result":{"outcome":{"outcome":"selected","optionId":"allow-once"}}}));
    // Barrera del lector: el sí viejo no resuelve el nuevo permiso.
    acp.send(json!({"jsonrpc":"2.0","id":50,"method":"session/set_mode","params":{"sessionId":sid,"modeId":"claude"}}));
    let (busy, notices) = acp.response(50);
    assert!(busy.get("error").is_some());
    assert!(
        notices.is_empty(),
        "El permiso anterior reabrió una operación: {notices:?}"
    );
    acp.send(json!({"jsonrpc":"2.0","id":next["id"],"result":{"outcome":{"outcome":"selected","optionId":"reject"}}}));
    assert_eq!(acp.response(10).0["result"]["stopReason"], "end_turn");
}

#[test]
fn terminal_procesa_pendientes_en_fifo_y_linear_rechaza_solapamiento() {
    for terminal in [true, false] {
        let mut acp = Acp::start(if terminal { &["--terminal"] } else { &[] });
        let sid = acp.session(terminal);
        let ask = acp.block(&sid);
        for id in 20..23 {
            acp.prompt(id, &sid, "mensaje sin dominio configurado");
        }
        if !terminal {
            for id in 20..23 {
                assert!(acp.response(id).0.get("error").is_some());
            }
        }
        acp.send(json!({"jsonrpc":"2.0","id":ask["id"],"result":{"outcome":{"outcome":"selected","optionId":"reject"}}}));
        assert_eq!(acp.response(10).0["result"]["stopReason"], "end_turn");
        if terminal {
            for id in 20..23 {
                let (reply, notices) = acp.response(id);
                assert!(
                    notices.iter().all(|v| v.get("id").is_none()),
                    "orden FIFO: {notices:?}"
                );
                assert_eq!(reply["result"]["stopReason"], "end_turn");
            }
        }
    }
}

#[test]
fn recursos_adjuntos_no_se_usan_y_texto_largo_responde_con_su_id() {
    for terminal in [true, false] {
        let mut acp = Acp::start(if terminal { &["--terminal"] } else { &[] });
        let sid = acp.session(terminal);
        acp.send(json!({"jsonrpc":"2.0","id":3,"method":"session/prompt","params":{"sessionId":sid,
            "prompt":[{"type":"text","text":"/status"},{"type":"resource","resource":{
                "uri":"file:///SECRETO_ADJUNTO", "mimeType":"text/plain","text":"/model claude DATOS_PRIVADOS"}}]}}));
        let (reply, notices) = acp.response(3);
        assert_eq!(reply.get("error").is_none(), terminal);
        for notice in notices {
            assert!(!notice.to_string().contains("SECRETO_ADJUNTO"));
            assert!(!notice.to_string().contains("DATOS_PRIVADOS"));
        }
        acp.prompt(4, &sid, &"á".repeat(32769));
        assert!(acp.response(4).0.get("error").is_some());
        acp.prompt(5, &sid, "/status");
        assert_eq!(acp.response(5).0["result"]["stopReason"], "end_turn");
    }
}

#[test]
fn dos_sesiones_con_colas_y_permisos_no_comparten_cancelacion_ni_respuestas() {
    let mut acp = Acp::start(&["--terminal"]);
    let first = acp.session(true);
    let second = acp.session(true);
    acp.prompt(10, &first, "/mcp linear_workbench");
    let ask_first = acp.next();
    acp.prompt(11, &second, "/mcp linear_workbench");
    let ask_second = acp.next();
    assert_eq!(ask_first["params"]["sessionId"], first);
    assert_eq!(ask_second["params"]["sessionId"], second);
    acp.prompt(20, &first, "B primero");
    acp.prompt(21, &second, "B segundo");
    acp.send(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":first}}));
    assert_eq!(acp.response(10).0["result"]["stopReason"], "cancelled");
    assert_eq!(acp.response(20).0["result"]["stopReason"], "cancelled");
    // Barrera: la otra sesión sigue en permiso, sin devolver aún ninguno de sus prompts.
    acp.send(json!({"jsonrpc":"2.0","id":30,"method":"session/set_mode","params":{"sessionId":second,"modeId":"claude"}}));
    let (busy, notices) = acp.response(30);
    assert!(busy.get("error").is_some());
    assert!(notices.is_empty());
    acp.send(json!({"jsonrpc":"2.0","id":ask_first["id"],"result":{"outcome":{"outcome":"selected","optionId":"allow-once"}}}));
    acp.send(json!({"jsonrpc":"2.0","id":ask_second["id"],"result":{"outcome":{"outcome":"selected","optionId":"reject"}}}));
    let (a, notices) = acp.response(11);
    assert_eq!(a["result"]["stopReason"], "end_turn");
    assert!(notices.iter().all(|v| v.get("id").is_none()));
    assert!(
        notices
            .iter()
            .filter(|v| v["params"]["update"]["sessionUpdate"] == "agent_message_chunk")
            .count()
            >= 3,
        "Ambas respuestas y separador deben preceder la primera respuesta RPC"
    );
    assert_eq!(acp.response(21).0["result"]["stopReason"], "end_turn");
}

#[test]
fn linea_terminal_mayor_de_un_mib_sin_salto_cierra_y_cancela_el_lote() {
    let mut acp = Acp::start(&["--terminal"]);
    let sid = acp.session(true);
    let _ask = acp.block(&sid);
    acp.prompt(20, &sid, "pendiente");
    acp.input.write_all(&vec![b' '; 1024 * 1024 + 1]).unwrap();
    acp.input.flush().unwrap();
    assert!(
        acp.child
            .wait_timeout(Duration::from_secs(5))
            .unwrap()
            .is_some(),
        "No debe esperar el salto de línea"
    );
    assert_eq!(acp.response(10).0["result"]["stopReason"], "cancelled");
    assert_eq!(acp.response(20).0["result"]["stopReason"], "cancelled");
    assert!(matches!(
        acp.output.recv_timeout(Duration::from_secs(1)),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
}

#[test]
fn a_no_responde_mientras_b_esta_activo_y_cancelar_b_resuelve_todo() {
    let mut acp = Acp::start(&["--terminal"]);
    let sid = acp.session(true);
    // Dominio mínimo y cerrojo externo: B se detiene al persistir su trabajo,
    // sin proveedores reales ni sleeps que dependan de la velocidad del equipo.
    let data = acp.home.path().join("data");
    let domain = data.join("domains/prueba");
    for dir in [data.join("domains"), domain.clone(), domain.join("brain")] {
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    for (name, text) in [
        (
            "domain.json",
            r#"{"id":"prueba","title":"Prueba","keywords":["bloqueado"]}"#,
        ),
        ("GUIDE.md", "Guía de prueba\n"),
        ("brain/MEMORY.md", "# Memoria\n"),
        (
            "policy.json",
            r#"{"memory":{"readers":[],"proposers":[],"writers":["cli"]},"tools":[]}"#,
        ),
    ] {
        let path = domain.join(name);
        fs::write(&path, text).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let ask = acp.block(&sid);
    let db_path = data.join("flow.sqlite");
    let db = rusqlite::Connection::open(&db_path).unwrap();
    fs::set_permissions(db_path, fs::Permissions::from_mode(0o600)).unwrap();
    db.execute_batch("BEGIN EXCLUSIVE").unwrap();
    acp.prompt(20, &sid, "bloqueado");
    acp.send(json!({"jsonrpc":"2.0","id":ask["id"],"result":{"outcome":{"outcome":"selected","optionId":"reject"}}}));
    loop {
        let value = acp.next();
        assert!(
            value.get("id").is_none(),
            "A terminó en Toad antes de B: {value}"
        );
        if value["params"]["update"]["content"]["text"] == "\n\n" {
            break;
        }
    }
    acp.prompt(21, &sid, "C pendiente");
    acp.send(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":sid}}));
    acp.send(json!({"jsonrpc":"2.0","id":30,"method":"session/set_mode","params":{"sessionId":sid,"modeId":"claude"}}));
    let (busy, notices) = acp.response(30);
    assert!(busy.get("error").is_some());
    assert!(
        notices.iter().all(|v| v.get("id").is_none()),
        "A fue respondido con B en curso"
    );
    db.execute_batch("ROLLBACK").unwrap();
    assert_eq!(acp.response(10).0["result"]["stopReason"], "end_turn");
    assert_eq!(acp.response(20).0["result"]["stopReason"], "cancelled");
    assert_eq!(acp.response(21).0["result"]["stopReason"], "cancelled");
}

#[test]
fn el_selector_de_modelos_refleja_el_cliente_sin_ofrecer_otro_selector_de_agente() {
    let mut acp = Acp::start(&["--terminal", "claude", "--models-only"]);
    acp.send(json!({"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":acp.home.path(),"mcpServers":[]}}));
    let (value, _) = acp.response(2);
    let options = &value["result"];
    assert!(options.get("modes").is_none());
    assert_eq!(options["configOptions"][0]["currentValue"], "claude:opus");
    assert_eq!(
        options["configOptions"][0]["options"][0]["value"],
        "claude:opus"
    );
    acp.send(
        json!({"jsonrpc":"2.0","id":3,"method":"session/set_config_option",
        "params":{"sessionId":options["sessionId"],"configId":"model","value":"codex"}}),
    );
    let (changed, notices) = acp.response(3);
    assert_eq!(
        changed["result"]["configOptions"][0]["currentValue"],
        "codex:gpt-6.3-astra"
    );
    assert!(!notices
        .iter()
        .any(|n| n["params"]["update"]["sessionUpdate"] == "current_mode_update"));
    acp.send(json!({"jsonrpc":"2.0","id":4,"method":"session/set_mode",
        "params":{"sessionId":options["sessionId"],"modeId":"claude"}}));
    let (rejected, notices) = acp.response(4);
    assert!(rejected.get("error").is_some() && notices.is_empty());
    acp.prompt(5, options["sessionId"].as_str().unwrap(), "/status");
    let (_, notices) = acp.response(5);
    assert!(notices[0]["params"]["update"]["content"]["text"]
        .as_str()
        .unwrap()
        .contains("codex"));
}
