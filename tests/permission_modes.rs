//! FH-029, tabla de decisión independiente del motor:
//! sin selección -> politica; CLI preguntar/auto/full -> selección persistente;
//! otro FH_HOME -> politica; valor inválido -> error sin cambio;
//! chat/ACP -> nombre de la selección actual, sin poder ampliarla con /permisos full.
//! Solo perfil temporal y comandos locales: sin credenciales ni proveedores.
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Output, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use wait_timeout::ChildExt;

const LIMIT: Duration = Duration::from_secs(5);
const MODES: [(&str, &str); 3] = [
    ("preguntar", "Solicitar aprobación"),
    ("auto", "Aprobar por mí"),
    ("full", "Acceso completo"),
];

fn private_dir(path: &Path) {
    fs::create_dir_all(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

struct Casa {
    _temp: TempDir,
    home: PathBuf,
    data: PathBuf,
    cwd: PathBuf,
    bin: PathBuf,
    marker: PathBuf,
}
impl Casa {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let data = temp.path().join("data");
        let cwd = temp.path().join("workspace");
        let bin = temp.path().join("bin");
        for dir in [&home, &data, &cwd, &bin] {
            private_dir(dir);
        }
        let marker = temp.path().join("PROVEEDOR_INVOCADO");
        for provider in ["codex", "claude"] {
            let path = bin.join(provider);
            fs::write(
                &path,
                "#!/bin/sh\nprintf invocado >> \"$PROVIDER_MARKER\"\nexit 97\n",
            )
            .unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let casa = Self {
            _temp: temp,
            home,
            data,
            cwd,
            bin,
            marker,
        };
        casa.profile(&casa.data);
        casa
    }
    fn profile(&self, data: &Path) {
        private_dir(data);
        let path = data.join("profile.json");
        fs::write(
            &path,
            json!({
                "name":"Prueba", "occupation":"Diseño", "description":"Permisos locales",
                "tools":[], "deliverables":"Texto", "kind":"custom", "obsidian":"none",
                "clients":["codex","claude"],
                "steps":[{"id":"entrega","label":"Entrega","tools":[]}]
            })
            .to_string(),
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_fh"));
        command
            .env_clear()
            .env("HOME", &self.home)
            .env("FH_HOME", &self.data)
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("XDG_DATA_HOME", self.home.join(".local/share"))
            .env("PATH", &self.bin)
            .env("PROVIDER_MARKER", &self.marker)
            .current_dir(&self.cwd)
            .stdin(Stdio::null());
        if let Some(value) = std::env::var_os("LD_LIBRARY_PATH") {
            command.env("LD_LIBRARY_PATH", value);
        }
        command
    }
    fn output(&self, args: &[&str]) -> Output {
        let mut child = self
            .command()
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if child.wait_timeout(LIMIT).unwrap().is_none() {
            let _ = child.kill();
            let _ = child.wait();
            panic!("fh {args:?} no terminó");
        }
        let output = child.wait_with_output().unwrap();
        self.no_provider();
        output
    }
    fn permissions(&self, mode: Option<&str>) -> Value {
        let args = mode.map_or_else(|| vec!["permisos"], |mode| vec!["permisos", mode]);
        let output = self.output(&args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).expect("fh permisos responde JSON")
    }
    fn no_provider(&self) {
        assert!(
            !self.marker.exists(),
            "Un comando local inició un proveedor"
        );
    }
}

// No impone el nombre ni el formato del archivo de selección.
fn private_tree(root: &Path) {
    let metadata = fs::symlink_metadata(root).unwrap();
    assert!(
        !metadata.file_type().is_symlink(),
        "Estado privado enlazado: {root:?}"
    );
    assert_eq!(
        metadata.permissions().mode() & 0o077,
        0,
        "Estado expuesto: {root:?}"
    );
    if metadata.is_dir() {
        for entry in fs::read_dir(root).unwrap() {
            private_tree(&entry.unwrap().path());
        }
    }
}

#[test]
fn sin_modo_declarado_conserva_la_politica_original_por_dominio() {
    let casa = Casa::new();
    assert_eq!(casa.permissions(None)["mode"], "politica");
}

#[test]
fn cada_modo_persiste_en_procesos_nuevos_es_privado_y_solo_afecta_su_fh_home() {
    let casa = Casa::new();
    // Misma HOME, mismo perfil, distinta raíz Foreman: la selección debe ser local a FH_HOME.
    let other = casa.home.join("otra-instalacion");
    casa.profile(&other);
    for (mode, _) in MODES {
        assert_eq!(casa.permissions(Some(mode))["mode"], mode);
        assert_eq!(casa.permissions(None)["mode"], mode);
        private_tree(&casa.data);
        let output = casa
            .command()
            .env("FH_HOME", &other)
            .arg("permisos")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(result["mode"], "politica");
        assert_eq!(casa.permissions(None)["mode"], mode);
    }
    casa.no_provider();
}

#[test]
fn un_valor_invalido_da_error_y_conserva_la_seleccion_persistida() {
    let casa = Casa::new();
    casa.permissions(Some("auto"));
    let output = casa.output(&["permisos", "valor-invalido"]);
    assert!(!output.status.success(), "Aceptó un modo desconocido");
    assert!(!output.stderr.is_empty(), "El error debe explicarse");
    assert_eq!(casa.permissions(None)["mode"], "auto");
}

struct Canal {
    child: Child,
    input: ChildStdin,
    lines: Receiver<String>,
    stderr: PathBuf,
    id: u64,
}
impl Canal {
    fn start(casa: &Casa, args: &[&str]) -> Self {
        let stderr = casa.cwd.join("canal.stderr");
        let mut child = casa
            .command()
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(fs::File::create(&stderr).unwrap())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                if tx.send(line.unwrap()).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            input,
            lines,
            stderr,
            id: 0,
        }
    }
    fn send(&mut self, text: &str) {
        writeln!(self.input, "{text}").unwrap();
        self.input.flush().unwrap();
    }
    fn next(&self, deadline: Instant) -> String {
        self.lines
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|error| {
                panic!(
                    "El canal no respondió: {error}; stderr: {}",
                    fs::read_to_string(&self.stderr).unwrap_or_default()
                )
            })
    }
    fn chat(&mut self, text: &str) -> String {
        self.send(text);
        // /help es una barrera local: permite recoger todas las líneas de la respuesta
        // sin sleeps ni asumir cuántas líneas imprime /permisos.
        self.send("/help");
        let deadline = Instant::now() + LIMIT;
        let mut output = String::new();
        loop {
            let line = self.next(deadline);
            if line.starts_with("Foreman · /status") {
                return output;
            }
            output.push_str(&line);
            output.push('\n');
        }
    }
    fn request(&mut self, method: &str, params: Value) -> (Value, String) {
        self.id += 1;
        let id = self.id;
        self.send(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string());
        let deadline = Instant::now() + LIMIT;
        let mut text = String::new();
        loop {
            let value: Value = serde_json::from_str(&self.next(deadline)).unwrap();
            assert_eq!(value["jsonrpc"], "2.0");
            if value.get("id").is_some() {
                assert_eq!(
                    value["id"], id,
                    "El comando local no debe pedir permiso al host: {value}"
                );
                assert!(value.get("error").is_none(), "{value}");
                return (value["result"].clone(), text);
            }
            if value["params"]["update"]["sessionUpdate"] == "agent_message_chunk" {
                text.push_str(
                    value["params"]["update"]["content"]["text"]
                        .as_str()
                        .unwrap(),
                );
            }
        }
    }
    fn prompt(&mut self, session: &Value, text: &str) -> String {
        let (result, output) = self.request(
            "session/prompt",
            json!({
                "sessionId":session, "prompt":[{"type":"text","text":text}]
            }),
        );
        assert_eq!(result["stopReason"], "end_turn");
        output
    }
}
impl Drop for Canal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn chat_abierto_refleja_cambios_externos_y_no_puede_ampliar_el_modo() {
    let casa = Casa::new();
    casa.permissions(Some("preguntar"));
    let mut chat = Canal::start(&casa, &["chat"]);
    assert!(chat.chat("/permisos").contains("Solicitar aprobación"));
    chat.chat("/permisos full");
    assert_eq!(casa.permissions(None)["mode"], "preguntar");
    assert!(chat.chat("/permisos").contains("Solicitar aprobación"));
    for (mode, label) in MODES {
        casa.permissions(Some(mode));
        let output = chat.chat("/permisos");
        assert!(output.contains(label), "{mode}: {output}");
    }
    casa.no_provider();
}

#[test]
fn acp_abierto_refleja_cambios_externos_y_no_puede_ampliar_el_modo() {
    for args in [&["acp"][..], &["acp", "--terminal"][..]] {
        let casa = Casa::new();
        casa.permissions(Some("preguntar"));
        let mut acp = Canal::start(&casa, args);
        let (init, _) = acp.request("initialize", json!({"protocolVersion":1}));
        assert_eq!(init["protocolVersion"], 1);
        let (session, _) = acp.request("session/new", json!({"cwd":casa.cwd,"mcpServers":[]}));
        let sid = &session["sessionId"];
        assert!(sid.as_str().is_some_and(|id| !id.is_empty()));
        assert!(acp
            .prompt(sid, "/permisos")
            .contains("Solicitar aprobación"));
        acp.prompt(sid, "/permisos full");
        assert_eq!(casa.permissions(None)["mode"], "preguntar");
        assert!(acp
            .prompt(sid, "/permisos")
            .contains("Solicitar aprobación"));
        for (mode, label) in MODES {
            casa.permissions(Some(mode));
            let output = acp.prompt(sid, "/permisos");
            assert!(output.contains(label), "{args:?} {mode}: {output}");
        }
        casa.no_provider();
    }
}
