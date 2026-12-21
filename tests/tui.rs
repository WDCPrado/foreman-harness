#![cfg(target_os = "linux")]
//! FH-026: tabla de decisión independiente del enrutador.
//! Sin argumentos + TTY + perfil => TUI; sin TTY => JSON.
//! tui => solo TTY, cliente habilitado; chat => texto; acp => JSON-RPC;
//! hook => contexto del cliente. Los comandos locales nunca llaman proveedores.
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::{Read, Write},
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{fs::PermissionsExt, process::CommandExt},
    },
    path::PathBuf,
    process::{Child, Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};
use tempfile::TempDir;
use wait_timeout::ChildExt;

const LIMIT: Duration = Duration::from_secs(5);

struct Casa {
    root: TempDir,
    marker: PathBuf,
}
impl Casa {
    fn new(clients: &[&str]) -> Self {
        let root = tempfile::tempdir().unwrap();
        for name in ["home", "data", "cwd", "bin"] {
            let dir = root.path().join(name);
            fs::create_dir(&dir).unwrap();
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        }
        fs::write(
            root.path().join("data/profile.json"),
            json!({
                "name":"Prueba TUI", "occupation":"Diseño", "description":"Fixture aislada",
                "kind":"custom", "obsidian":"none", "tools":[], "deliverables":"Texto",
                "clients":clients, "steps":[{"id":"entrega","label":"Entrega","tools":[]}]
            })
            .to_string(),
        )
        .unwrap();
        let marker = root.path().join("PROVEEDOR_INVOCADO");
        // Ni PATH heredado, ni credenciales, ni ejecutables de proveedores reales.
        for client in ["codex", "claude"] {
            let path = root.path().join("bin").join(client);
            fs::write(
                &path,
                "#!/bin/sh\nprintf invocado >> \"$TUI_PROVIDER_MARKER\"\nexit 97\n",
            )
            .unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self { root, marker }
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_fh"));
        cmd.args(args)
            .env_clear()
            .env("HOME", self.root.path().join("home"))
            .env("FH_HOME", self.root.path().join("data"))
            .env("XDG_CONFIG_HOME", self.root.path().join("home/.config"))
            .env("OPENCODE_CONFIG", "personal.json")
            .env("OPENCODE_CONFIG_CONTENT", "{}")
            .env("OPENCODE_CONFIG_DIR", "/personal")
            .env("OPENCODE_ACP_CLIENT_HELPER_CONFIG", "/personal")
            .env("XDG_DATA_HOME", self.root.path().join("home/.local/share"))
            .env("PATH", self.root.path().join("bin"))
            .env("TERM", "xterm-256color")
            .env("LANG", "C.UTF-8")
            .env("TUI_PROVIDER_MARKER", &self.marker)
            .current_dir(self.root.path().join("cwd"));
        if let Some(value) = std::env::var_os("LD_LIBRARY_PATH") {
            cmd.env("LD_LIBRARY_PATH", value);
        }
        cmd
    }
    fn no_provider(&self) {
        assert!(
            !self.marker.exists(),
            "Un comando local invocó un proveedor"
        );
    }
    fn pipe(&self, args: &[&str], input: &[u8]) -> (ExitStatus, String, String) {
        // Archivos separados: el timeout no depende de que se vacíen los pipes.
        let stdout = tempfile::tempfile().unwrap();
        let stderr = tempfile::tempfile().unwrap();
        let mut child = self
            .command(args)
            .stdin(Stdio::piped())
            .stdout(stdout.try_clone().unwrap())
            .stderr(stderr.try_clone().unwrap())
            .spawn()
            .unwrap();
        let _ = child.stdin.take().unwrap().write_all(input);
        let status = match child.wait_timeout(LIMIT).unwrap() {
            Some(status) => status,
            None => {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("Timeout CLI: {args:?}");
            }
        };
        use std::io::{Seek, SeekFrom};
        let read = |mut file: File| {
            file.seek(SeekFrom::Start(0)).unwrap();
            let mut text = String::new();
            file.read_to_string(&mut text).unwrap();
            text
        };
        self.no_provider();
        (status, read(stdout), read(stderr))
    }
}

struct Terminal {
    child: Child,
    master: File,
    slave: File,
    before: libc::termios,
    bytes: Vec<u8>,
    history: Vec<u8>,
}
impl Terminal {
    fn start(casa: &Casa, args: &[&str]) -> Self {
        let mut master = -1;
        let mut slave = -1;
        let size = libc::winsize {
            ws_row: 48,
            ws_col: 140,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: openpty inicializa dos descriptores nuevos y usa un winsize válido.
        assert_eq!(
            unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    &size,
                )
            },
            0
        );
        // SAFETY: cada descriptor se transfiere exactamente una vez a File.
        let (master, slave) = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
        let before = attributes(&slave);
        let fd = slave.as_raw_fd();
        let mut command = casa.command(args);
        command
            .stdin(slave.try_clone().unwrap())
            .stdout(slave.try_clone().unwrap())
            .stderr(slave.try_clone().unwrap());
        // SAFETY: solo syscalls async-signal-safe entre fork y exec. La PTY
        // pertenece al hijo y recibe teclas de control y cambios de tamaño.
        unsafe {
            command.pre_exec(move || {
                if libc::setsid() == -1 || libc::ioctl(fd, libc::TIOCSCTTY, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = command.spawn().unwrap();
        Self {
            child,
            master,
            slave,
            before,
            bytes: Vec::new(),
            history: Vec::new(),
        }
    }
    fn pump(&mut self) {
        let mut poll = libc::pollfd {
            fd: self.master.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: poll recibe una estructura válida; read solo ocurre con datos disponibles.
        let ready = unsafe { libc::poll(&mut poll, 1, 25) };
        if ready > 0 && poll.revents & libc::POLLIN != 0 {
            let mut buf = [0; 65536];
            match self.master.read(&mut buf) {
                Ok(n) => {
                    self.bytes.extend_from_slice(&buf[..n]);
                    self.history.extend_from_slice(&buf[..n]);
                }
                Err(e) if e.raw_os_error() == Some(libc::EIO) => (),
                Err(e) => panic!("Lectura PTY: {e}"),
            }
        }
    }
    fn text(&self) -> String {
        // Solo elimina controles ANSI; ninguna aserción depende de bordes o colores.
        let ansi = regex::Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").unwrap();
        ansi.replace_all(&String::from_utf8_lossy(&self.bytes), "")
            .into_owned()
    }
    fn expect(&mut self, expected: &str) {
        let deadline = Instant::now() + LIMIT;
        loop {
            self.pump();
            if self.text().contains(expected) {
                return;
            }
            if let Some(status) = self.child.try_wait().unwrap() {
                // Drena lo que quedó antes de diagnosticar un arranque fallido.
                for _ in 0..4 {
                    self.pump();
                }
                assert!(
                    self.text().contains(expected),
                    "Falta {expected:?}; proceso terminó {status}: {}",
                    self.text()
                );
                return;
            }
            assert!(
                Instant::now() < deadline,
                "Timeout esperando {expected:?}: {}",
                self.text()
            );
        }
    }
    fn send(&mut self, keys: &[u8]) {
        self.master.write_all(keys).unwrap();
    }
    fn command(&mut self, line: &str, expected: &str) {
        self.bytes.clear();
        self.send(line.as_bytes());
        self.send(b"\r");
        self.expect(expected);
    }
    fn finish(&mut self, keys: &[u8]) {
        self.send(keys);
        let deadline = Instant::now() + LIMIT;
        let status = loop {
            self.pump();
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(
                Instant::now() < deadline,
                "La TUI no salió: {}",
                self.text()
            );
        };
        for _ in 0..4 {
            self.pump();
        }
        assert!(
            status.success(),
            "Salida no limpia: {status}: {}",
            self.text()
        );
        let after = attributes(&self.slave);
        assert_eq!(
            (
                after.c_iflag,
                after.c_oflag,
                after.c_cflag,
                after.c_lflag,
                after.c_cc
            ),
            (
                self.before.c_iflag,
                self.before.c_oflag,
                self.before.c_cflag,
                self.before.c_lflag,
                self.before.c_cc
            ),
            "La TUI no restauró termios"
        );
        let raw = String::from_utf8_lossy(&self.history);
        if raw.contains("\x1b[?1049h") {
            assert!(
                raw.contains("\x1b[?1049l"),
                "No salió de la pantalla alternativa"
            );
        }
        if raw.contains("\x1b[?25l") {
            assert!(raw.contains("\x1b[?25h"), "No restauró el cursor");
        }
    }
}
impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
fn attributes(file: &File) -> libc::termios {
    let mut value = MaybeUninit::uninit();
    // SAFETY: tcgetattr inicializa termios al devolver cero.
    assert_eq!(
        unsafe { libc::tcgetattr(file.as_raw_fd(), value.as_mut_ptr()) },
        0
    );
    unsafe { value.assume_init() }
}

#[test]
fn sin_tty_sin_argumentos_conserva_json_de_query() {
    let casa = Casa::new(&["codex", "claude"]);
    let (status, out, err) = casa.pipe(&[], b"");
    assert!(status.success(), "{err}");
    let actual: Value = serde_json::from_str(&out).unwrap();
    let (status, reference, err) = casa.pipe(&["query"], b"{}");
    assert!(status.success(), "{err}");
    assert_eq!(actual, serde_json::from_str::<Value>(&reference).unwrap());
    assert!(!out.contains('\x1b'));
}

#[test]
fn tui_explicita_sin_tty_falla_para_cada_cliente() {
    for args in [vec!["tui"], vec!["tui", "codex"], vec!["tui", "claude"]] {
        let casa = Casa::new(&["codex", "claude"]);
        let (status, out, err) = casa.pipe(&args, b"");
        assert!(!status.success(), "{args:?}: {out}");
        assert!(
            err.to_lowercase().contains("tty") || err.to_lowercase().contains("terminal"),
            "Debe explicar que requiere TTY: {err}"
        );
        assert!(!out.contains('\x1b'));
    }
}

#[test]
fn chat_conserva_texto_simple_y_modelos_locales_para_ambos_clientes() {
    for (args, client, model) in [
        (vec!["chat"], "codex", "gpt-6.3-astra"),
        (vec!["chat", "codex"], "codex", "gpt-6.3-astra"),
        (vec!["chat", "claude"], "claude", "opus"),
        (vec!["chat", "claude:sonnet"], "claude", "sonnet"),
    ] {
        let casa = Casa::new(&["codex", "claude"]);
        let (status, out, err) = casa.pipe(&args, b"/status\n/models\n/new\n/status\n/exit\n");
        assert!(status.success(), "{err}");
        for text in ["Foreman", client, model, "sin encargo activo"] {
            assert!(out.contains(text), "Falta {text}: {out}");
        }
        assert!(!out.contains('\x1b'), "chat adquirió controles de pantalla");
    }
}

#[test]
fn acp_y_hooks_conservan_sus_protocolos_sin_tui() {
    let casa = Casa::new(&["codex", "claude"]);
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{}}});
    let (status, out, err) = casa.pipe(&["acp"], format!("{init}\n").as_bytes());
    assert!(status.success(), "{err}");
    let reply: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(reply["id"], 1);
    assert_eq!(reply["result"]["protocolVersion"], 1);
    assert!(!out.contains('\x1b'));
    for args in [vec!["hook"], vec!["hook", "--codex"]] {
        let (status, out, err) = casa.pipe(&args, b"{}");
        assert!(status.success(), "{err}");
        let context = if args.len() == 2 {
            let data: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(
                data["hookSpecificOutput"]["hookEventName"],
                "UserPromptSubmit"
            );
            data["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .unwrap()
                .to_owned()
        } else {
            out.clone()
        };
        assert!(context.contains("[foreman]"), "{out}");
        assert!(!out.contains('\x1b'));
    }
}

#[test]
fn con_perfil_y_tty_el_arranque_por_defecto_y_explicito_es_tui() {
    for (args, client) in [
        (vec![], "codex"),
        (vec!["tui"], "codex"),
        (vec!["tui", "codex"], "codex"),
        (vec!["tui", "claude"], "claude"),
        (vec!["tui", "claude:sonnet"], "claude:sonnet"),
    ] {
        let casa = Casa::new(&["codex", "claude"]);
        let toad = casa.root.path().join("bin/toad");
        fs::write(
            &toad,
            r#"#!/bin/sh
test "$1" = acp && test "$2" = --title && test "$3" = Foreman || exit 1
test "$4" = --project-dir && test "$5" = "$PWD" && test -x "$FOREMAN_EXECUTABLE" || exit 2
printf "%s\n" "$6"
read -r _"#,
        )
        .unwrap();
        fs::set_permissions(&toad, fs::Permissions::from_mode(0o700)).unwrap();
        let mut tui = Terminal::start(&casa, &args);
        tui.expect(&format!("acp --terminal {client}"));
        tui.finish(b"\r");
        casa.no_provider();
    }
}

#[test]
fn chat_explicito_en_tty_conserva_terminal_canonico() {
    let casa = Casa::new(&["claude"]);
    let mut terminal = Terminal::start(&casa, &["chat", "claude"]);
    terminal.expect("Foreman");
    terminal.expect("claude");
    assert_ne!(attributes(&terminal.slave).c_lflag & libc::ICANON, 0);
    assert!(!String::from_utf8_lossy(&terminal.bytes).contains("\x1b[?1049h"));
    terminal.command("/models", "opus");
    terminal.finish(b"/exit\r");
    casa.no_provider();
}

#[test]
fn tui_rechaza_cliente_ajeno_al_perfil_y_restaura_terminal() {
    let casa = Casa::new(&["codex"]);
    let mut tui = Terminal::start(&casa, &["tui", "claude"]);
    let status = tui
        .child
        .wait_timeout(LIMIT)
        .unwrap()
        .expect("Cliente inválido dejó la TUI abierta");
    assert!(!status.success());
    for _ in 0..4 {
        tui.pump();
    }
    let diagnostic = tui.text().to_lowercase();
    assert!(
        diagnostic.contains("cliente") || diagnostic.contains("perfil"),
        "Debe rechazar el cliente: {diagnostic}"
    );
    let after = attributes(&tui.slave);
    assert_eq!(after.c_lflag, tui.before.c_lflag);
    assert_eq!(after.c_iflag, tui.before.c_iflag);
    casa.no_provider();
}

#[test]
fn opencode_abre_el_mismo_agente_aislado_sin_aprobacion_automatica() {
    let casa = Casa::new(&["codex", "claude"]);
    let command = casa.root.path().join("bin/oc-acp-client");
    fs::write(
        &command,
        r#"#!/bin/sh
test "$#" = 7 && test "$7" = --models-only && test "$1" = --standalone && test "$2" = -- && test -x "$3" || exit 1
printf "%s %s %s\n" "$4" "$5" "$6"
read -r _"#,
    )
    .unwrap();
    fs::set_permissions(&command, fs::Permissions::from_mode(0o700)).unwrap();
    let mut tui = Terminal::start(&casa, &["tui", "--opencode", "claude:sonnet"]);
    tui.expect("acp --terminal claude:sonnet");
    tui.finish(b"\r");
    casa.no_provider();
}

#[test]
fn opencode_privado_usa_la_interfaz_instalada_del_usuario() {
    let casa = Casa::new(&["codex"]);
    let modules = casa
        .root
        .path()
        .join("home/.local/share/foreman-opencode/node_modules");
    fs::create_dir_all(modules.join(".bin")).unwrap();
    let command = modules.join(".bin/oc-acp-client");
    fs::write(
        &command,
        r#"#!/bin/sh
test "$OPENCODE_BIN" = "$HOME/.local/share/foreman-opencode/node_modules/@opencode/cli-linux-x64/bin/opencode" || exit 1
test "$XDG_CONFIG_HOME" = "$HOME/.local/share/foreman-opencode/config" || exit 1
test -z "$OPENCODE_CONFIG$OPENCODE_CONFIG_CONTENT$OPENCODE_CONFIG_DIR$OPENCODE_ACP_CLIENT_HELPER_CONFIG" || exit 1
test "$1" = --standalone && test "$2" = -- && test -x "$3" || exit 1
printf "%s %s %s\n" "$4" "$5" "$6"
read -r _"#,
    )
    .unwrap();
    fs::set_permissions(&command, fs::Permissions::from_mode(0o700)).unwrap();
    let mut tui = Terminal::start(&casa, &["tui", "--opencode"]);
    tui.expect("acp --terminal codex");
    tui.finish(b"\r");
    casa.no_provider();
}

#[test]
fn opencode_sin_modelo_consulta_el_servidor_de_la_carpeta_y_con_modelo_abre_privado() {
    let casa = Casa::new(&["codex"]);
    let dir = casa.root.path().join("home/.local/share/foreman-opencode");
    fs::create_dir_all(dir.join("node_modules/.bin")).unwrap();
    fs::write(dir.join("shared.mjs"), "").unwrap();
    let node = casa.root.path().join("bin/node");
    let standalone = dir.join("node_modules/.bin/oc-acp-client");
    fs::write(&node, r#"#!/bin/sh
test "$1" = "$HOME/.local/share/foreman-opencode/shared.mjs" && test "$2" = open && test -x "$3" && test "$4" = codex || exit 1
echo "consulta compartida"
read -r _"#).unwrap();
    fs::write(
        &standalone,
        "#!/bin/sh\ntest \"$1\" = --standalone || exit 1\necho ventana privada\nread -r _",
    )
    .unwrap();
    for path in [node, standalone] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut shared = Terminal::start(&casa, &["tui", "--opencode"]);
    shared.expect("consulta compartida");
    shared.finish(b"\r");
    let mut private = Terminal::start(&casa, &["tui", "--opencode", "codex"]);
    private.expect("ventana privada");
    private.finish(b"\r");
    casa.no_provider();
}
