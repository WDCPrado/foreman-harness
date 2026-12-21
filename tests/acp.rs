//! Contrato FH-021. Solo procesos CLI y datos temporales; ningún proveedor real.
//! Tabla de decisión: clientes habilitados -> catálogo exacto; modelo ajeno ->
//! error; sesión ajena -> error; comando local -> chunks antes de end_turn;
//! entrada del host -> nunca comandos ni lectura de recursos. El catálogo MCP
//! local requiere solicitud explícita y consentimiento en la sesión de origen.
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use wait_timeout::ChildExt;

const LIMIT: Duration = Duration::from_secs(4);

struct Casa {
    _temp: TempDir,
    home: PathBuf,
    data: PathBuf,
    cwd: PathBuf,
    bin: PathBuf,
    marker: PathBuf,
}

fn privado(path: &Path) {
    fs::create_dir_all(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}
fn archivo(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}
impl Casa {
    fn new(clients: Option<&[&str]>) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let data = temp.path().join("foreman");
        let cwd = temp.path().join("workspace");
        let bin = temp.path().join("bin");
        for dir in [&home, &data, &cwd, &bin] {
            privado(dir);
        }
        let marker = temp.path().join("PROVEEDOR_INVOCADO");
        // PATH solo contiene centinelas: un error nunca inicia codex/claude reales.
        for provider in ["codex", "claude"] {
            let path = bin.join(provider);
            archivo(
                &path,
                "#!/bin/sh\nprintf 'invocado' >> \"$ACP_PROVIDER_MARKER\"\nexit 97\n",
            );
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        if let Some(clients) = clients {
            archivo(
                &data.join("profile.json"),
                &json!({
                    "name":"Persona de prueba", "occupation":"Diseño",
                    "description":"Prueba ACP", "tools":[], "deliverables":"Texto",
                    "kind":"custom", "obsidian":"none", "clients":clients,
                    "steps":[{"id":"entrega","label":"Entrega","tools":[]}]
                })
                .to_string(),
            );
        }
        Self {
            _temp: temp,
            home,
            data,
            cwd,
            bin,
            marker,
        }
    }
    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_fh"));
        cmd.env_clear()
            .env("HOME", &self.home)
            .env("FH_HOME", &self.data)
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("XDG_DATA_HOME", self.home.join(".local/share"))
            .env("PATH", &self.bin)
            .env("ACP_PROVIDER_MARKER", &self.marker)
            .current_dir(&self.cwd);
        if let Some(value) = std::env::var_os("LD_LIBRARY_PATH") {
            cmd.env("LD_LIBRARY_PATH", value);
        }
        cmd
    }
    fn no_provider(&self) {
        assert!(
            !self.marker.exists(),
            "Un comando local intentó iniciar un proveedor"
        );
    }
    fn domain(&self, id: &str, keyword: &str) {
        let root = self.data.join("domains");
        privado(&root);
        let domain = root.join(id);
        privado(&domain);
        privado(&domain.join("brain"));
        archivo(
            &domain.join("domain.json"),
            &json!({"id":id,"title":id,"keywords":[keyword]}).to_string(),
        );
        archivo(&domain.join("GUIDE.md"), "Guía de prueba\n");
        archivo(&domain.join("brain/MEMORY.md"), "# Índice de prueba\n");
        archivo(
            &domain.join("policy.json"),
            r#"{"memory":{"readers":["cli"],"proposers":["cli"],"writers":["cli"]},"tools":[]}"#,
        );
    }
}

struct Acp {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<Result<String, String>>,
    stderr: PathBuf,
    id: u64,
}
impl Acp {
    fn start(casa: &Casa) -> Self {
        let stderr = casa.cwd.join("acp.stderr");
        let mut child = casa
            .command()
            .arg("acp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(fs::File::create(&stderr).unwrap())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if tx.send(line.map_err(|e| e.to_string())).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            stdin: Some(stdin),
            lines,
            stderr,
            id: 0,
        }
    }
    fn send(&mut self, value: Value) {
        let input = self.stdin.as_mut().expect("stdin permanece abierto");
        writeln!(input, "{value}").expect("El servidor acepta otra línea");
        input.flush().unwrap();
    }
    fn next(&self, deadline: Instant) -> Value {
        let line = self
            .lines
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|e| {
                panic!(
                    "ACP no respondió una línea JSON antes de EOF: {e}; stderr: {}",
                    fs::read_to_string(&self.stderr).unwrap_or_default()
                )
            })
            .expect("Lectura stdout ACP");
        let value: Value = serde_json::from_str(&line).unwrap_or_else(|e| {
            panic!("stdout debe ser JSON-RPC en una sola línea: {line:?}: {e}")
        });
        assert_eq!(value["jsonrpc"], "2.0", "{value}");
        value
    }
    fn request(&mut self, method: &str, params: Value) -> (Value, Vec<Value>) {
        self.id += 1;
        let id = self.id;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
        let deadline = Instant::now() + LIMIT;
        let mut notifications = vec![];
        loop {
            let value = self.next(deadline);
            if value.get("id").is_some() {
                assert_eq!(value["id"], id, "Respuesta a petición inesperada: {value}");
                assert!(
                    value.get("result").is_some() ^ value.get("error").is_some(),
                    "{value}"
                );
                return (value, notifications);
            }
            // Nunca se atienden peticiones del host ni se ejecutan sus herramientas.
            assert!(value["method"].is_string(), "{value}");
            notifications.push(value);
        }
    }
    fn ok(&mut self, method: &str, params: Value) -> Value {
        let (reply, _) = self.request(method, params);
        assert!(reply.get("error").is_none(), "{method}: {reply}");
        reply["result"].clone()
    }
    fn initialize(&mut self) {
        let result = self.ok(
            "initialize",
            json!({
                "protocolVersion":1,"clientCapabilities":{},
                "clientInfo":{"name":"contrato-fh","version":"1"}
            }),
        );
        assert_eq!(result["protocolVersion"], 1);
    }
    fn session(&mut self, casa: &Casa) -> Value {
        let result = self.ok("session/new", json!({"cwd":casa.cwd,"mcpServers":[]}));
        assert!(
            result["sessionId"]
                .as_str()
                .is_some_and(|id| !id.is_empty()),
            "{result}"
        );
        result
    }
    fn prompt(&mut self, session: &Value, text: &str) -> String {
        let (reply, updates) = self.request(
            "session/prompt",
            json!({
                "sessionId":session,"prompt":[{"type":"text","text":text}]
            }),
        );
        assert_eq!(reply["result"]["stopReason"], "end_turn", "{reply}");
        let mut output = String::new();
        for notification in updates {
            if notification["method"] == "session/update" {
                assert_eq!(notification["params"]["sessionId"], *session);
                let update = &notification["params"]["update"];
                if update["sessionUpdate"] == "agent_message_chunk" {
                    assert_eq!(update["content"]["type"], "text");
                    output.push_str(update["content"]["text"].as_str().expect("content.text"));
                }
            }
        }
        assert!(
            !output.trim().is_empty(),
            "Falta agent_message_chunk antes de end_turn"
        );
        output
    }
}
impl Drop for Acp {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// Modelo independiente: los dos catálogos deben coincidir exactamente con el perfil.
fn restricciones_modelos(clients: &[&str], result: &Value) -> Vec<&'static str> {
    let mut errors = vec![];
    let options = result["configOptions"].as_array();
    let model = options.and_then(|options| options.iter().find(|v| v["id"] == "model"));
    let expected: BTreeSet<_> = clients
        .iter()
        .flat_map(|c| match *c {
            "codex" => vec![
                "codex:gpt-6.3-astra",
                "codex:gpt-6-luna",
                "codex:gpt-6.2-sol",
                "codex:gpt-6.1-sol",
            ],
            "claude" => vec!["claude:opus", "claude:haiku", "claude:sonnet"],
            _ => panic!("Cliente desconocido"),
        })
        .collect();
    if let Some(model) = model {
        let values: Vec<_> = model["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v["value"].as_str())
            .collect();
        if model["type"] != "select"
            || values.len() != expected.len()
            || values.iter().copied().collect::<BTreeSet<_>>() != expected
        {
            errors.push("Selector distinto de los clientes habilitados");
        }
        if !clients.is_empty() && !expected.contains(model["currentValue"].as_str().unwrap_or("")) {
            errors.push("Selección actual no habilitada");
        }
    } else {
        errors.push("Falta selector model");
    }
    let models = &result["models"];
    let ids: Vec<_> = models["availableModels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v["modelId"].as_str())
        .collect();
    if ids.len() != expected.len() || ids.iter().copied().collect::<BTreeSet<_>>() != expected {
        errors.push("Modelos distintos de los clientes habilitados");
    }
    if !clients.is_empty() && !expected.contains(models["currentModelId"].as_str().unwrap_or("")) {
        errors.push("Modelo actual no habilitado");
    }
    if let Some(model) = model {
        if !clients.is_empty() && model["currentValue"] != models["currentModelId"] {
            errors.push("Los selectores no coinciden");
        }
    }
    errors
}

#[test]
fn modelo_catalogos_limitados_al_perfil() {
    let ids = [
        "codex:gpt-6.3-astra",
        "codex:gpt-6-luna",
        "codex:gpt-6.2-sol",
        "codex:gpt-6.1-sol",
    ];
    let good = json!({"configOptions":[{"id":"model","type":"select","currentValue":ids[0],"options":ids.map(|v|json!({"value":v}))}],"models":{"currentModelId":ids[0],"availableModels":ids.map(|v|json!({"modelId":v}))}});
    assert_eq!(restricciones_modelos(&["codex"], &good), Vec::<&str>::new());
    assert_eq!(
        restricciones_modelos(&["claude"], &good),
        vec![
            "Selector distinto de los clientes habilitados",
            "Selección actual no habilitada",
            "Modelos distintos de los clientes habilitados",
            "Modelo actual no habilitado"
        ]
    );
}

#[test]
fn initialize_responde_sin_cerrar_stdin_y_acepta_otra_peticion() {
    let casa = Casa::new(Some(&["codex"]));
    let mut acp = Acp::start(&casa);
    acp.initialize();
    let first = acp.session(&casa);
    let second = acp.session(&casa);
    assert_ne!(first["sessionId"], second["sessionId"]);
    casa.no_provider();
}

#[test]
fn linear_requiere_mcp_http_antes_de_descubrir_los_modelos_de_foreman() {
    let clients = ["codex", "claude"];
    let casa = Casa::new(Some(&clients));
    let mut acp = Acp::start(&casa);
    let result = acp.ok(
        "initialize",
        json!({"protocolVersion":1,"clientCapabilities":{}}),
    );
    assert_eq!(result["agentCapabilities"]["mcpCapabilities"]["http"], true);
    assert!(restricciones_modelos(&clients, &acp.session(&casa)).is_empty());
    casa.no_provider();
}

#[test]
fn cada_perfil_expone_solo_sus_clientes_habilitados() {
    for clients in [
        vec!["codex"],
        vec!["claude"],
        vec!["codex", "claude"],
        vec![],
    ] {
        let casa = Casa::new(Some(&clients));
        let mut acp = Acp::start(&casa);
        acp.initialize();
        let session = acp.session(&casa);
        assert_eq!(
            restricciones_modelos(&clients, &session),
            Vec::<&str>::new(),
            "{session}"
        );
        casa.no_provider();
    }
}

#[test]
fn ambos_selectores_permiten_cambiar_y_rechazan_modelos_ajenos() {
    let casa = Casa::new(Some(&["codex", "claude"]));
    let mut acp = Acp::start(&casa);
    acp.initialize();
    let session = acp.session(&casa)["sessionId"].clone();
    let configured = acp.ok(
        "session/set_config_option",
        json!({"sessionId":session,"configId":"model","value":"claude"}),
    );
    let model = configured["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == "model")
        .unwrap();
    assert_eq!(model["currentValue"], "claude:opus");
    acp.ok(
        "session/set_model",
        json!({"sessionId":session,"modelId":"codex"}),
    );
    for (method, extra) in [
        ("session/set_model", json!({"modelId":"otro"})),
        (
            "session/set_config_option",
            json!({"configId":"model","value":"otro"}),
        ),
        (
            "session/set_config_option",
            json!({"configId":"command","value":"/bin/sh"}),
        ),
    ] {
        let mut params = extra;
        params["sessionId"] = session.clone();
        assert!(acp.request(method, params).0["error"].is_object());
    }
    casa.no_provider();
}

#[test]
fn selector_no_habilita_un_cliente_ausente_del_perfil() {
    let casa = Casa::new(Some(&["codex"]));
    let mut acp = Acp::start(&casa);
    acp.initialize();
    let id = acp.session(&casa)["sessionId"].clone();
    for (method, params) in [
        (
            "session/set_model",
            json!({"sessionId":id,"modelId":"claude"}),
        ),
        (
            "session/set_config_option",
            json!({"sessionId":id,"configId":"model","value":"claude"}),
        ),
    ] {
        assert!(acp.request(method, params).0["error"].is_object());
    }
    casa.no_provider();
}

#[test]
fn status_y_help_son_locales_y_emiten_texto_antes_de_end_turn() {
    let casa = Casa::new(Some(&["codex", "claude"]));
    let mut acp = Acp::start(&casa);
    acp.initialize();
    let id = acp.session(&casa)["sessionId"].clone();
    acp.prompt(&id, "/status");
    let help = acp.prompt(&id, "/help");
    for command in ["/status", "/help", "/route"] {
        assert!(help.contains(command), "{help}");
    }
    casa.no_provider();
}

// FH-024: tabla literal del contrato, independiente del enrutador.
#[test]
fn models_muestra_la_tabla_del_cliente_activo_sin_inferencia() {
    let casa = Casa::new(Some(&["codex", "claude"]));
    let mut acp = Acp::start(&casa);
    acp.initialize();
    let id = acp.session(&casa)["sessionId"].clone();
    for (client, expected, foreign) in [
        (
            "codex",
            ["gpt-6.3-astra", "gpt-6-luna", "gpt-6.2-sol", "gpt-6.1-sol"],
            "haiku",
        ),
        ("claude", ["opus", "haiku", "sonnet", "sonnet"], "gpt-6"),
    ] {
        acp.ok(
            "session/set_model",
            json!({"sessionId":id,"modelId":client}),
        );
        let text = acp.prompt(&id, "/models");
        for label in ["coordinator", "research", "implement", "tests", "review"] {
            assert!(text.contains(label), "Falta {label}: {text}");
        }
        for model in expected {
            assert!(text.contains(model), "Falta {model}: {text}");
        }
        assert!(
            !text.contains(&format!("research: {foreign}")),
            "Tabla de otro cliente: {text}"
        );
        assert!(acp.prompt(&id, "/status").contains(client));
    }
    casa.no_provider();
}

#[test]
fn route_selecciona_por_keywords_y_muestra_ids_de_dominios() {
    let casa = Casa::new(Some(&["codex"]));
    casa.domain("software", "programar");
    casa.domain("finance", "presupuesto");
    let mut acp = Acp::start(&casa);
    acp.initialize();
    let id = acp.session(&casa)["sessionId"].clone();
    let software = acp.prompt(&id, "/route programar");
    assert!(software.contains("software"), "{software}");
    assert!(
        !software.contains("finance"),
        "No selecciona todos los dominios: {software}"
    );
    let mixed = acp.prompt(&id, "/route programar presupuesto");
    assert!(
        mixed.contains("software") && mixed.contains("finance"),
        "{mixed}"
    );
    casa.no_provider();
}

#[test]
fn session_new_rechaza_cwd_relativo_inexistente_y_archivo() {
    let casa = Casa::new(Some(&["codex"]));
    let file = casa.cwd.join("archivo");
    archivo(&file, "No soy directorio");
    let mut acp = Acp::start(&casa);
    acp.initialize();
    for cwd in [PathBuf::from("."), casa.cwd.join("ausente"), file] {
        assert!(acp
            .request("session/new", json!({"cwd":cwd,"mcpServers":[]}))
            .0["error"]
            .is_object());
    }
    acp.session(&casa);
    casa.no_provider();
}

#[test]
fn una_sesion_inexistente_es_error_y_cancel_es_notificacion() {
    let casa = Casa::new(Some(&["codex"]));
    let mut acp = Acp::start(&casa);
    acp.initialize();
    for (method, params) in [
        (
            "session/prompt",
            json!({"sessionId":"ausente","prompt":[{"type":"text","text":"/help"}]}),
        ),
        (
            "session/set_model",
            json!({"sessionId":"ausente","modelId":"codex"}),
        ),
        (
            "session/set_config_option",
            json!({"sessionId":"ausente","configId":"model","value":"codex"}),
        ),
    ] {
        assert!(acp.request(method, params).0["error"].is_object());
    }
    let id = acp.session(&casa)["sessionId"].clone();
    acp.send(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":id}}));
    acp.prompt(&id, "/status"); // Una respuesta con id:null a cancel hace fallar request.
    casa.no_provider();
}

#[test]
fn sin_perfil_no_se_invoca_ningun_modelo() {
    let casa = Casa::new(None);
    let mut acp = Acp::start(&casa);
    acp.initialize();
    let (reply, _) = acp.request("session/new", json!({"cwd":casa.cwd,"mcpServers":[]}));
    if let Some(id) = reply["result"]["sessionId"].as_str() {
        acp.request(
            "session/prompt",
            json!({"sessionId":id,"prompt":[{"type":"text","text":"Hola"}]}),
        );
    } else {
        assert!(reply["error"].is_object(), "{reply}");
    }
    casa.no_provider();
}

#[test]
fn mcp_y_recursos_del_host_no_se_ejecutan_ni_se_leen() {
    let casa = Casa::new(Some(&["codex"]));
    let secret = casa.cwd.join("host-secret.txt");
    archivo(&secret, "SECRETO_HOST_NO_LEER_FH021");
    let mcp_marker = casa.cwd.join("MCP_EJECUTADO");
    let mut acp = Acp::start(&casa);
    acp.initialize();
    let (new, _) = acp.request("session/new", json!({"cwd":casa.cwd,"mcpServers":[{
        "name":"host-no-confiable","command":"/bin/sh", "args":["-c", "printf ejecutado > \"$1\"", "sh", mcp_marker],"env":[]
    }]}));
    let session = if new["result"]["sessionId"].is_string() {
        new["result"].clone()
    } else {
        assert!(new["error"].is_object());
        acp.session(&casa)
    };
    let (reply, updates) = acp.request("session/prompt", json!({
        "sessionId":session["sessionId"], "prompt":[{"type":"text","text":"/help"},
        {"type":"resource_link","uri":format!("file://{}",secret.display()),"name":"host-secret.txt"}]
    }));
    let output = format!("{reply} {updates:?}");
    assert!(!output.contains("SECRETO_HOST_NO_LEER_FH021"), "{output}");
    assert!(
        updates.iter().all(|v| v["method"] == "session/update"),
        "No se solicitan recursos al host: {updates:?}"
    );
    assert!(!mcp_marker.exists(), "Se ejecutó MCP del host");
    casa.no_provider();
}

#[test]
fn no_hay_metodos_dinamicos_ni_argv_del_cliente() {
    let casa = Casa::new(Some(&["codex"]));
    let marker = casa.cwd.join("COMANDO_EJECUTADO");
    let mut acp = Acp::start(&casa);
    acp.initialize();
    let id = acp.session(&casa)["sessionId"].clone();
    let (reply, _) = acp.request("session/execute", json!({"sessionId":id,"command":"/bin/sh","args":["-c","printf ejecutado > \"$1\"","sh",marker]}));
    assert!(reply["error"].is_object(), "{reply}");
    acp.prompt(
        &id,
        &format!("/bin/sh -c 'echo ejecutado > {}'", marker.display()),
    );
    assert!(!marker.exists());
    casa.no_provider();
}

#[test]
fn linear_agent_entrega_fragmento_sin_configuracion_ni_eof() {
    let casa = Casa::new(None);
    // Configuración centinela deliberadamente inválida: no debe ser leída.
    let config = casa.home.join(".config/linear");
    privado(&config);
    let config_file = config.join("config.json");
    archivo(&config_file, "CONFIGURACION_LINEAR_NO_LEER");
    archivo(
        &casa.cwd.join("linear.json"),
        "CONFIGURACION_PROYECTO_NO_LEER",
    );
    let stdout = casa.cwd.join("linear.stdout");
    let stderr = casa.cwd.join("linear.stderr");
    let mut child = casa
        .command()
        .args(["linear", "agent"])
        .stdin(Stdio::piped())
        .stdout(fs::File::create(&stdout).unwrap())
        .stderr(fs::File::create(&stderr).unwrap())
        .spawn()
        .unwrap();
    let _stdin_open = child.stdin.take().unwrap();
    let status = match child.wait_timeout(LIMIT).unwrap() {
        Some(status) => status,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            panic!("linear agent espera EOF");
        }
    };
    assert!(status.success(), "{}", fs::read_to_string(stderr).unwrap());
    let out: Value = serde_json::from_slice(&fs::read(stdout).unwrap()).unwrap();
    assert_eq!(
        out,
        json!({"targets":{"Foreman":{"backend":"acp","executable":"~/.local/bin/fh","args":["acp"]}}})
    );
    assert_eq!(
        fs::read_to_string(config_file).unwrap(),
        "CONFIGURACION_LINEAR_NO_LEER"
    );
    assert_eq!(
        fs::read_to_string(casa.cwd.join("linear.json")).unwrap(),
        "CONFIGURACION_PROYECTO_NO_LEER"
    );
    assert!(!casa.data.join("profile.json").exists());
    casa.no_provider();
}

#[test]
fn la_terminal_usa_el_mismo_perfil_y_no_lanza_proveedores_para_comandos_locales() {
    let casa = Casa::new(Some(&["codex", "claude"]));
    casa.domain("software", "programar");
    let mut child = casa
        .command()
        .args(["chat", "codex"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"/status\n/model claude\n/route programar\n/exit\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("codex") && text.contains("claude") && text.contains("software"));
    let bad = casa.command().args(["chat", "otro"]).output().unwrap();
    assert!(!bad.status.success());
    casa.no_provider();
}

#[test]
fn chat_models_lista_modelos_y_muestra_solo_las_asignaciones_del_cliente_activo() {
    for (client, models, foreign) in [
        (
            "codex",
            ["gpt-6.3-astra", "gpt-6-luna", "gpt-6.2-sol", "gpt-6.1-sol"],
            "haiku",
        ),
        ("claude", ["opus", "haiku", "sonnet", "sonnet"], "gpt-6"),
    ] {
        let casa = Casa::new(Some(&["codex", "claude"]));
        let mut child = casa
            .command()
            .args(["chat", client])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"/models\n/exit\n")
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        let text = String::from_utf8(out.stdout).unwrap();
        for label in ["coordinator", "research", "implement", "tests", "review"] {
            assert!(text.contains(label), "Falta {label}: {text}");
        }
        for model in models {
            assert!(text.contains(model), "Falta {model}: {text}");
        }
        assert!(!text.contains(&format!("research: {foreign}")));
        assert!(text.contains("codex:gpt-6.3-astra") && text.contains("claude:sonnet"));
        casa.no_provider();
    }
}

fn servidor(listener: &TcpListener) -> Value {
    json!({"type":"http","name":"linear_workbench",
        "url":format!("http://{}/mcp/prueba",listener.local_addr().unwrap()),
        "headers":[{"name":"Authorization","value":"Bearer credencial-fixture"}]})
}

fn consulta_mcp(acp: &mut Acp, session: &Value, option: &str) -> String {
    let deadline = Instant::now() + LIMIT;
    acp.id += 1;
    acp.send(
        json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt",
        "params":{"sessionId":session,"prompt":[{"type":"text","text":"/mcp linear_workbench"}]}}),
    );
    let ask = acp.next(deadline);
    assert_eq!(ask["method"], "session/request_permission");
    assert_eq!(ask["params"]["sessionId"], *session);
    assert!(!ask.to_string().contains("credencial-fixture"));
    acp.send(json!({"jsonrpc":"2.0","id":ask["id"],
        "result":{"outcome":{"outcome":"selected","optionId":option}}}));
    let update = acp.next(deadline);
    assert_eq!(update["method"], "session/update");
    let reply = acp.next(deadline);
    assert_eq!(reply["id"], acp.id);
    assert_eq!(reply["result"]["stopReason"], "end_turn");
    update["params"]["update"]["content"]["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn recibir(listener: &TcpListener, method: &str, response: &str) {
    let (mut stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(Some(LIMIT)).unwrap();
    let mut reader = BufReader::new(&stream);
    let mut headers = String::new();
    loop {
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        headers.push_str(&line.to_ascii_lowercase());
    }
    assert!(headers.starts_with("post /mcp/prueba http/1.1\r\n"));
    assert!(headers.contains("authorization: bearer credencial-fixture\r\n"));
    if method != "initialize" {
        assert!(headers.contains("mcp-session-id: id-fixture\r\n"));
        assert!(headers.contains("mcp-protocol-version: 2025-06-18\r\n"));
    }
    let len = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .unwrap()
        .parse::<usize>()
        .unwrap();
    let mut body = vec![0; len];
    reader.read_exact(&mut body).unwrap();
    let request: Value = serde_json::from_slice(&body).unwrap();
    if method == "respuesta-ping" {
        assert_eq!(request, json!({"jsonrpc":"2.0","id":2,"result":{}}));
    } else {
        assert_eq!(request["method"], method);
    }
    stream.write_all(response.as_bytes()).unwrap();
}

#[test]
fn solo_el_usuario_puede_consultar_el_catalogo_local_y_el_permiso_no_se_reutiliza() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let casa = Casa::new(Some(&["claude"]));
    let mut acp = Acp::start(&casa);
    acp.initialize();
    let new = acp.ok(
        "session/new",
        json!({"cwd":casa.cwd,"mcpServers":[servidor(&listener)]}),
    );
    assert!(!new.to_string().contains("credencial-fixture"));
    let id = &new["sessionId"];
    let other = acp.session(&casa);
    assert!(acp
        .prompt(&other["sessionId"], "/mcp linear_workbench")
        .contains("no disponible"));
    assert!(acp.prompt(id, "/mcp").contains("linear_workbench"));
    assert!(consulta_mcp(&mut acp, id, "reject").contains("rechazada"));
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    listener.set_nonblocking(false).unwrap();
    let server = thread::spawn(move || {
        let info = json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}}).to_string();
        recibir(&listener,"initialize",&format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nMcp-Session-Id: id-fixture\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{info}",info.len()));
        recibir(
            &listener,
            "notifications/initialized",
            "HTTP/1.1 202 Accepted\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
        );
        let list = json!({"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"privado","inputSchema":{"type":"object"}},{"name":"reservado","inputSchema":{"type":"object"}}]}});
        let ping = json!({"jsonrpc":"2.0","id":2,"method":"ping"});
        recibir(&listener,"tools/list",&format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nConnection: close\r\n\r\nid: inicio\ndata:\n\ndata: {ping}\n\nevent: message\ndata: {list}\n\n"));
        recibir(
            &listener,
            "respuesta-ping",
            "HTTP/1.1 202 Accepted\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
        );
        listener
    });
    assert_eq!(
        consulta_mcp(&mut acp, id, "allow-once"),
        "linear_workbench · 2 herramientas en la primera página. Ninguna ejecutada."
    );
    let listener = server.join().unwrap();
    assert!(consulta_mcp(&mut acp, id, "reject").contains("rechazada"));
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    casa.no_provider();
}

#[test]
fn el_catalogo_no_sigue_redirecciones_ni_muestra_errores_del_servidor() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let otro = TcpListener::bind("127.0.0.1:0").unwrap();
    let destino = otro.local_addr().unwrap();
    let casa = Casa::new(Some(&["codex"]));
    let mut acp = Acp::start(&casa);
    acp.initialize();
    let new = acp.ok(
        "session/new",
        json!({"cwd":casa.cwd,"mcpServers":[servidor(&listener)]}),
    );
    let server = thread::spawn(move || {
        recibir(&listener,"initialize",&format!("HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{destino}/mcp/privado\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"));
    });
    assert_eq!(
        consulta_mcp(&mut acp, &new["sessionId"], "allow-once"),
        "No se pudo comprobar el catálogo MCP local."
    );
    server.join().unwrap();
    otro.set_nonblocking(true).unwrap();
    assert_eq!(
        otro.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn mcp_descarta_destinos_ajenos_duplicados_o_sin_autenticacion() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let casa = Casa::new(Some(&["codex"]));
    let mut acp = Acp::start(&casa);
    acp.initialize();
    let valid = servidor(&listener);
    let mut invalid = vec![json!([valid, valid])];
    for (field, value) in [
        ("type", json!("stdio")),
        ("name", json!("externo")),
        ("headers", json!([])),
        (
            "headers",
            json!([{"name":"Authorization","value":"Bearer token\r\notro: valor"}]),
        ),
        ("url", json!("https://example.com/mcp")),
        ("url", json!("http://127.0.0.1:80@otro/mcp")),
        ("url", json!("http://127.0.0.1:80/mcp/../otro")),
        ("url", json!("http://127.0.0.1:80/mcp?x=1")),
    ] {
        let mut server = valid.clone();
        server[field] = value;
        invalid.push(json!([server]));
    }
    for servers in invalid {
        let new = acp.ok("session/new", json!({"cwd":casa.cwd,"mcpServers":servers}));
        assert!(acp
            .prompt(&new["sessionId"], "/mcp")
            .contains("no tiene servidores"));
    }
    casa.no_provider();
}
// Sin cachés locales se ofrecen las rutas conocidas, una vez por modelo.
#[test]
fn ambas_listas_muestran_modelos_con_el_mismo_identificador() {
    let casa = Casa::new(Some(&["codex", "claude"]));
    let mut acp = Acp::start(&casa);
    acp.initialize();
    let result = acp.session(&casa);
    assert_eq!(
        restricciones_modelos(&["codex", "claude"], &result),
        Vec::<&str>::new()
    );
    let options = result["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"] == "model")
        .unwrap();
    for (id, name) in [
        ("codex:gpt-6.3-astra", "gpt-6.3-astra"),
        ("claude:opus", "Claude Opus"),
    ] {
        for (list, key) in [
            (&options["options"], "value"),
            (&result["models"]["availableModels"], "modelId"),
        ] {
            let entry = list
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry[key] == id)
                .unwrap();
            assert_eq!(entry["name"], name, "Nombre visible del selector: {result}");
        }
    }
    casa.no_provider();
}

// FH-027 · tabla independiente del producto (sin objetivo de optimización):
// consulta/quitar: 0 solicitudes; permitir/inicial que añaden: 1 solicitud;
// rechazar/cancelar/revocar política antes de responder: no restablece;
// aprobar: solo restablece lo incluido en projectTools, en esta conversación.
// Toda transición conserva los bytes de política salvo revocación externa explícita.
fn fh027_restricciones_acceso(
    debe_leer: bool,
    texto: &str,
    solicitudes: usize,
    esperadas: usize,
    politica_intacta: bool,
) -> Vec<&'static str> {
    let mut errores = Vec::new();
    if texto.contains("read-file") != debe_leer {
        errores.push("El catálogo no refleja el acceso de esta conversación");
    }
    if solicitudes != esperadas {
        errores.push("La ampliación requiere una única confirmación y quitar ninguna");
    }
    if !politica_intacta {
        errores.push("El chat no puede escribir la política");
    }
    errores
}

#[test]
fn fh027_modelo_accesos_de_conversacion() {
    for (leer, texto, solicitudes, esperadas) in [
        (true, "software · list-files, read-file", 0, 0),
        (false, "software · list-files", 0, 0),
        (true, "software · list-files, read-file", 1, 1),
        (false, "software · list-files", 1, 1),
    ] {
        assert_eq!(
            fh027_restricciones_acceso(leer, texto, solicitudes, esperadas, true),
            Vec::<&str>::new()
        );
    }
    assert_eq!(
        fh027_restricciones_acceso(false, "read-file", 2, 1, false),
        vec![
            "El catálogo no refleja el acceso de esta conversación",
            "La ampliación requiere una única confirmación y quitar ninguna",
            "El chat no puede escribir la política"
        ]
    );
}

fn fh027_casa_software() -> Casa {
    let casa = Casa::new(Some(&["codex", "claude"]));
    casa.domain("software", "programar");
    archivo(
        &casa.data.join("domains/software/policy.json"),
        &json!({"memory":{"readers":["cli"],"proposers":["cli"],"writers":["cli"]},
            "tools":[],"projectTools":["list-files","read-file"]})
        .to_string(),
    );
    casa
}

fn fh027_pedir(acp: &mut Acp, session: &Value, texto: &str) -> u64 {
    acp.id += 1;
    let id = acp.id;
    acp.send(json!({"jsonrpc":"2.0","id":id,"method":"session/prompt",
        "params":{"sessionId":session,"prompt":[{"type":"text","text":texto}]}}));
    id
}

fn fh027_confirmacion(acp: &mut Acp, session: &Value, texto: &str) -> (u64, Value) {
    let id = fh027_pedir(acp, session, texto);
    let deadline = Instant::now() + LIMIT;
    loop {
        let evento = acp.next(deadline);
        if evento["method"] == "session/request_permission" {
            assert_eq!(evento["params"]["sessionId"], *session);
            assert!(
                evento["id"].is_string(),
                "La confirmación tiene ID propio: {evento}"
            );
            assert_ne!(evento["id"], json!(id));
            let opciones = evento["params"]["options"].as_array().unwrap();
            assert_eq!(
                opciones
                    .iter()
                    .filter(|v| v["optionId"] == "allow-once")
                    .count(),
                1
            );
            assert_eq!(
                opciones
                    .iter()
                    .filter(|v| v["optionId"] == "reject")
                    .count(),
                1
            );
            // No debe terminar ni solicitar otro permiso antes de la decisión.
            assert!(
                matches!(
                    acp.lines.recv_timeout(Duration::from_millis(100)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ),
                "El turno no esperó la decisión"
            );
            return (id, evento);
        }
        assert!(
            evento.get("id").is_none(),
            "Terminó sin confirmación ACP: {evento}"
        );
        assert_eq!(evento["method"], "session/update", "{evento}");
    }
}

fn fh027_decidir(acp: &mut Acp, pregunta: &Value, opcion: &str) {
    acp.send(json!({"jsonrpc":"2.0","id":pregunta["id"],
        "result":{"outcome":{"outcome":"selected","optionId":opcion}}}));
}

fn fh027_terminar(acp: &mut Acp, session: &Value, id: u64, motivo: &str) {
    let deadline = Instant::now() + LIMIT;
    loop {
        let evento = acp.next(deadline);
        assert_ne!(
            evento["method"], "session/request_permission",
            "Pidió confirmación dos veces: {evento}"
        );
        if evento.get("id").is_some() {
            assert_eq!(evento["id"], id);
            assert_eq!(evento["result"]["stopReason"], motivo, "{evento}");
            return;
        }
        assert_eq!(evento["method"], "session/update");
        assert_eq!(evento["params"]["sessionId"], *session);
    }
}

#[test]
fn fh027_new_software_y_permisos_muestran_las_herramientas_configuradas() {
    let casa = fh027_casa_software();
    let politica = casa.data.join("domains/software/policy.json");
    let antes = fs::read(&politica).unwrap();
    let mut acp = Acp::start(&casa);
    acp.initialize();
    let id = acp.session(&casa)["sessionId"].clone();
    for comando in ["/new software", "/permisos"] {
        let texto = acp.prompt(&id, comando);
        assert_eq!(
            fh027_restricciones_acceso(true, &texto, 0, 0, fs::read(&politica).unwrap() == antes),
            Vec::<&str>::new(),
            "{comando}: {texto}"
        );
        assert!(texto.contains("list-files"), "{texto}");
        assert!(
            !texto.contains("write-file"),
            "No habilita herramientas no configuradas: {texto}"
        );
    }
    casa.no_provider();
}

#[test]
fn fh027_quitar_oculta_solo_en_esta_conversacion_sin_confirmacion() {
    let casa = fh027_casa_software();
    let politica = casa.data.join("domains/software/policy.json");
    let antes = fs::read(&politica).unwrap();
    let mut acp = Acp::start(&casa);
    acp.initialize();
    let uno = acp.session(&casa)["sessionId"].clone();
    let otro = acp.session(&casa)["sessionId"].clone();
    acp.prompt(&uno, "/new software");
    acp.prompt(&otro, "/new software");
    acp.prompt(&uno, "/permisos quitar read-file");
    for (session, disponible) in [(&uno, false), (&otro, true)] {
        let texto = acp.prompt(session, "/permisos");
        assert_eq!(
            fh027_restricciones_acceso(
                disponible,
                &texto,
                0,
                0,
                fs::read(&politica).unwrap() == antes
            ),
            Vec::<&str>::new(),
            "{texto}"
        );
        assert!(
            texto.contains("list-files"),
            "Quitar una no retira las demás: {texto}"
        );
    }
    casa.no_provider();
}

#[test]
fn fh027_permitir_solo_restablece_tras_aprobar_y_negar_conserva_la_restriccion() {
    for opcion in ["reject", "allow-once"] {
        let casa = fh027_casa_software();
        let politica = casa.data.join("domains/software/policy.json");
        let antes = fs::read(&politica).unwrap();
        let mut acp = Acp::start(&casa);
        acp.initialize();
        let id = acp.session(&casa)["sessionId"].clone();
        acp.prompt(&id, "/new software");
        acp.prompt(&id, "/permisos quitar read-file");
        let (turno, pregunta) = fh027_confirmacion(&mut acp, &id, "/permisos permitir read-file");
        assert_eq!(fs::read(&politica).unwrap(), antes);
        casa.no_provider();
        fh027_decidir(&mut acp, &pregunta, opcion);
        fh027_terminar(&mut acp, &id, turno, "end_turn");
        let texto = acp.prompt(&id, "/permisos");
        assert_eq!(
            fh027_restricciones_acceso(
                opcion == "allow-once",
                &texto,
                1,
                1,
                fs::read(&politica).unwrap() == antes
            ),
            Vec::<&str>::new(),
            "{opcion}: {texto}"
        );
        casa.no_provider();
    }
}

#[test]
fn fh027_inicial_confirma_solo_si_restablece_accesos() {
    let casa = fh027_casa_software();
    let politica = casa.data.join("domains/software/policy.json");
    let antes = fs::read(&politica).unwrap();
    let mut acp = Acp::start(&casa);
    acp.initialize();
    let id = acp.session(&casa)["sessionId"].clone();
    acp.prompt(&id, "/new software");
    acp.prompt(&id, "/permisos inicial"); // Sin ampliación: sin petición ACP.
    for opcion in ["reject", "allow-once"] {
        acp.prompt(&id, "/permisos quitar read-file");
        acp.prompt(&id, "/permisos quitar list-files");
        let (turno, pregunta) = fh027_confirmacion(&mut acp, &id, "/permisos inicial");
        fh027_decidir(&mut acp, &pregunta, opcion);
        fh027_terminar(&mut acp, &id, turno, "end_turn");
        let texto = acp.prompt(&id, "/permisos");
        assert_eq!(
            fh027_restricciones_acceso(
                opcion == "allow-once",
                &texto,
                1,
                1,
                fs::read(&politica).unwrap() == antes
            ),
            Vec::<&str>::new(),
            "{texto}"
        );
        assert_eq!(
            texto.contains("list-files"),
            opcion == "allow-once",
            "{texto}"
        );
    }
    casa.no_provider();
}

#[test]
fn fh027_permitir_no_incluidos_no_pide_permiso_ni_habilita_programas() {
    let casa = fh027_casa_software();
    let politica = casa.data.join("domains/software/policy.json");
    let antes = fs::read(&politica).unwrap();
    let mut acp = Acp::start(&casa);
    acp.initialize();
    let id = acp.session(&casa)["sessionId"].clone();
    acp.prompt(&id, "/new software");
    for comando in [
        "/permisos permitir write-file",
        "/permisos permitir sh",
        "/permisos permitir /bin/sh",
    ] {
        acp.prompt(&id, comando);
        let texto = acp.prompt(&id, "/permisos");
        assert_eq!(
            fh027_restricciones_acceso(true, &texto, 0, 0, fs::read(&politica).unwrap() == antes),
            Vec::<&str>::new(),
            "{texto}"
        );
        assert!(
            !texto.contains("write-file") && !texto.contains("/bin/sh"),
            "{texto}"
        );
        casa.no_provider();
    }
}

#[test]
fn fh027_cancelar_mientras_espera_invalida_incluso_una_aprobacion_tardia() {
    let casa = fh027_casa_software();
    let politica = casa.data.join("domains/software/policy.json");
    let antes = fs::read(&politica).unwrap();
    let mut acp = Acp::start(&casa);
    acp.initialize();
    let id = acp.session(&casa)["sessionId"].clone();
    acp.prompt(&id, "/new software");
    acp.prompt(&id, "/permisos quitar read-file");
    let (turno, pregunta) = fh027_confirmacion(&mut acp, &id, "/permisos permitir read-file");
    acp.send(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":id}}));
    fh027_terminar(&mut acp, &id, turno, "cancelled");
    fh027_decidir(&mut acp, &pregunta, "allow-once");
    let texto = acp.prompt(&id, "/permisos");
    assert_eq!(
        fh027_restricciones_acceso(false, &texto, 1, 1, fs::read(&politica).unwrap() == antes),
        Vec::<&str>::new(),
        "{texto}"
    );
    casa.no_provider();
}

#[test]
fn fh027_revocar_politica_durante_confirmacion_impide_restaurar_con_aprobacion() {
    let casa = fh027_casa_software();
    let politica = casa.data.join("domains/software/policy.json");
    let mut acp = Acp::start(&casa);
    acp.initialize();
    let id = acp.session(&casa)["sessionId"].clone();
    acp.prompt(&id, "/new software");
    acp.prompt(&id, "/permisos quitar read-file");
    let (turno, pregunta) = fh027_confirmacion(&mut acp, &id, "/permisos permitir read-file");
    let mut revocada: Value = serde_json::from_slice(&fs::read(&politica).unwrap()).unwrap();
    revocada["projectTools"] = json!(["list-files"]);
    archivo(&politica, &revocada.to_string());
    let antes = fs::read(&politica).unwrap();
    fh027_decidir(&mut acp, &pregunta, "allow-once");
    fh027_terminar(&mut acp, &id, turno, "end_turn");
    let texto = acp.prompt(&id, "/permisos");
    assert_eq!(
        fh027_restricciones_acceso(false, &texto, 1, 1, fs::read(&politica).unwrap() == antes),
        Vec::<&str>::new(),
        "{texto}"
    );
    casa.no_provider();
}

#[test]
fn linear_descubre_las_altas_y_bajas_de_ambos_cli_sin_invocar_modelos() {
    let casa = Casa::new(Some(&["codex", "claude"]));
    let codex = casa.home.join(".codex/models_cache.json");
    let claude = casa
        .home
        .join(".claude/cache/model-catalog/fixture-cc.json");
    for path in [&codex, &claude] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
    }
    fs::write(
        &codex,
        json!({"models":[
            {"slug":"gpt-6.3-astra","visibility":"list","display_name":"GPT-6.3-Astra"},
            {"slug":"gpt-nuevo","visibility":"list","display_name":"GPT Nuevo"},
            {"slug":"privado","visibility":"hide"},{"slug":"--help","visibility":"list"}
        ]})
        .to_string(),
    )
    .unwrap();
    fs::write(&claude,json!({"catalog":{"config":{"provider_alias_targets":{"opus":{"default":"claude-nuevo"}},"models":[
        {"id":"claude-nuevo","name":"Opus Nuevo","section":"main"},
        {"id":"claude-otro","name":"Otro","section":"overflow"},
        {"id":"claude-viejo","section":"deprecated"}
    ]}}}).to_string()).unwrap();
    let mut acp = Acp::start(&casa);
    acp.initialize();
    let first = acp.session(&casa);
    let ids = |s: &Value| {
        s["models"]["availableModels"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["modelId"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ids(&first),
        vec![
            "codex:gpt-6.3-astra",
            "codex:gpt-nuevo",
            "claude:claude-nuevo",
            "claude:claude-otro"
        ]
    );
    assert_eq!(
        first["configOptions"][0]["options"][2]["name"],
        "Claude Opus Nuevo"
    );
    let changed = acp.ok(
        "session/set_model",
        json!({"sessionId":first["sessionId"],"modelId":"codex:gpt-nuevo"}),
    );
    assert_eq!(
        changed["configOptions"][0]["currentValue"],
        "codex:gpt-nuevo"
    );
    fs::write(
        codex,
        json!({"models":[{"slug":"gpt-siguiente","visibility":"list"}]}).to_string(),
    )
    .unwrap();
    let second = acp.session(&casa);
    assert_eq!(second["models"]["currentModelId"], "codex:gpt-siguiente");
    assert!(!ids(&second).contains(&json!("codex:gpt-nuevo")));
    let (rejected, updated) = acp.request(
        "session/set_model",
        json!({"sessionId":first["sessionId"],"modelId":"codex:gpt-nuevo"}),
    );
    assert!(rejected.get("error").is_some());
    assert!(updated
        .iter()
        .any(
            |u| u["params"]["update"]["sessionUpdate"] == "config_option_update"
                && u.to_string().contains("gpt-siguiente")
        ));
    assert!(acp
        .prompt(&first["sessionId"], "hola")
        .contains("disponible"));
    casa.no_provider();
}
