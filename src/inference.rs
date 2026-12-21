//! Clientes de inferencia sin acceso al proyecto ni a la configuración personal.
//! El protocolo de salida es una lista permitida: una herramienta o un evento
//! desconocido invalida la respuesta. Nunca se incluyen stderr ni errores del
//! proveedor en los errores públicos.
use anyhow::{bail, ensure, Result};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};

mod claude;
mod codex;

pub(crate) const MAX_PROMPT: usize = 256 * 1024;
const MAX_OUTPUT: usize = 1024 * 1024;
const MAX_STREAM_TRAFFIC: usize = 32 * 1024 * 1024;

fn check_stream_text(current: usize, incoming: usize) -> Result<()> {
    ensure!(
        current.saturating_add(incoming) <= MAX_OUTPUT,
        "Texto de inferencia demasiado grande"
    );
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) enum Client {
    Codex,
    Claude,
}

impl Client {
    pub(crate) fn validated(name: &str, model: &str) -> Result<Self> {
        crate::model_route::validate_runtime(name, model)?;
        Self::from_name(name)
    }

    pub(crate) fn from_name(name: &str) -> Result<Self> {
        match name {
            "codex" => Ok(Self::Codex),
            "claude" => Ok(Self::Claude),
            _ => bail!("Cliente de inferencia no permitido"),
        }
    }

    pub(crate) fn adapter(self) -> &'static str {
        match self {
            Self::Codex => "codex-acp",
            Self::Claude => "claude-agent-acp",
        }
    }

    pub(crate) fn executable(self) -> &'static str {
        match self {
            Self::Codex => "/usr/lib/openai-codex/bin/codex",
            Self::Claude => "/usr/lib/claude-code/claude",
        }
    }

    pub(crate) fn credentials(self) -> &'static str {
        match self {
            Self::Codex => ".codex/auth.json",
            Self::Claude => ".claude/.credentials.json",
        }
    }

    fn args(self, model: &str) -> Vec<&str> {
        self.options(model, false)
    }

    fn options(self, model: &str, streaming: bool) -> Vec<&str> {
        match self {
            Self::Codex => {
                let mut args = if streaming {
                    vec!["app-server", "--stdio", "-c", "sandbox_mode=\"read-only\""]
                } else {
                    vec![
                        "exec",
                        "--model",
                        model,
                        "--ephemeral",
                        "--ignore-user-config",
                        "--ignore-rules",
                        "--skip-git-repo-check",
                        "--sandbox",
                        "read-only",
                        "--json",
                        "--color",
                        "never",
                    ]
                };
                args.extend([
                    "-c",
                    "web_search=\"disabled\"",
                    "-c",
                    "approval_policy=\"never\"",
                    "-c",
                    "mcp_servers={}",
                ]);
                // Nombres comprobados con `codex features list` (CLI instalado).
                // Si una versión deja de reconocerlos, la invocación falla cerrada.
                for feature in [
                    "shell_tool",
                    "unified_exec",
                    "unified_exec_tty",
                    "shell_snapshot",
                    "apps",
                    "apps_early_resource_discovery",
                    "plugins",
                    "remote_plugin",
                    "plugin_sharing",
                    "recommended_plugins",
                    "hooks",
                    "multi_agent",
                    "multi_agent_v2",
                    "multi_agent_v2_dynamic_tools",
                    "agent_message_board",
                    "agent_message_board_mcp",
                    "browser_use",
                    "browser_use_external",
                    "browser_use_full_cdp_access",
                    "browser_annotation_api",
                    "computer_use",
                    "in_app_browser",
                    "image_generation",
                    "image_generation_animation",
                    "view_image",
                    "code_mode",
                    "incremental_tools",
                    "config_tools",
                    "goals",
                    "tool_suggest",
                    "sleep_tool",
                    "standalone_web_search",
                    "external_agent_memory_import",
                    "daemon_auto_start",
                    "daemon_updates",
                ] {
                    args.extend(["--disable", feature]);
                }
                // skills no es un feature en esta versión; el home limpio y
                // cwd vacío impiden descubrir skills. Tampoco se monta /etc/codex.
                if !streaming {
                    args.push("-");
                }
                args
            }
            Self::Claude => {
                let mut args = vec![
                    "-p",
                    "--model",
                    model,
                    "--tools",
                    "",
                    "--strict-mcp-config",
                    "--mcp-config",
                    "{\"mcpServers\":{}}",
                    "--setting-sources",
                    "",
                    "--settings",
                    "{\"disableAllHooks\":true}",
                    "--disable-slash-commands",
                    "--no-chrome",
                    "--permission-mode",
                    "dontAsk",
                    "--permission-prompts",
                    "none",
                    "--no-session-persistence",
                    "--output-format",
                ];
                if streaming {
                    args.extend(["stream-json", "--verbose", "--include-partial-messages"]);
                } else {
                    args.push("json");
                }
                args
            }
        }
    }
}

/// Solo acepta pares cliente/modelo de la tabla; el prompt viaja exclusivamente por stdin.
/// Requiere Linux, Bubblewrap y credenciales ya instaladas por el usuario.
/// No realiza login, renueva archivos de credenciales ni utiliza claves del entorno.
pub fn generate(client: &str, model: &str, prompt: &str, cancel: &AtomicBool) -> Result<String> {
    let client = validate_request(client, model, prompt, cancel)?;
    #[cfg(target_os = "linux")]
    {
        linux::generate(client, model, prompt, cancel, linux::TIMEOUT)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = client;
        bail!("La inferencia aislada requiere Linux")
    }
}

pub(crate) fn evaluate(client: &str, model: &str, prompt: &str) -> Result<String> {
    let cancel = AtomicBool::new(false);
    let client = validate_request(client, model, prompt, &cancel)?;
    #[cfg(target_os = "linux")]
    {
        linux::generate(
            client,
            model,
            prompt,
            &cancel,
            std::time::Duration::from_secs(60),
        )
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = client;
        anyhow::bail!("La inferencia aislada requiere Linux")
    }
}

/// Entrega texto crudo de asistente al callback conforme llega. El llamador debe
/// filtrar la presentación y descartar la respuesta si falla la validación final.
/// En Claude, `model_info` recibe el identificador validado al iniciar el mensaje.
pub fn generate_stream(
    client: &str,
    model: &str,
    prompt: &str,
    cancel: &AtomicBool,
    emit: &mut dyn FnMut(&str),
    model_info: &mut dyn FnMut(&str),
) -> Result<String> {
    let client = validate_request(client, model, prompt, cancel)?;
    #[cfg(target_os = "linux")]
    {
        linux::generate_stream(client, model, prompt, cancel, emit, model_info)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (client, emit, model_info);
        bail!("La inferencia aislada requiere Linux")
    }
}

fn validate_request(
    client: &str,
    model: &str,
    prompt: &str,
    cancel: &AtomicBool,
) -> Result<Client> {
    let client = Client::validated(client, model)?;
    ensure!(
        prompt.len() <= MAX_PROMPT,
        "Prompt de inferencia demasiado grande"
    );
    ensure!(!cancel.load(Ordering::Acquire), "Inferencia cancelada");
    Ok(client)
}

fn json_event(bytes: &[u8]) -> Result<Value> {
    serde_json::from_slice(bytes).map_err(|_| anyhow::anyhow!("Salida de inferencia inválida"))
}

// Codex JSONL: solo texto y razonamiento, nunca eventos de herramientas.
#[derive(Default)]
struct CodexOutput {
    thread: bool,
    started: bool,
    completed: bool,
    answer: Option<String>,
}

impl CodexOutput {
    fn event(&mut self, bytes: &[u8]) -> Result<()> {
        let v = json_event(bytes)?;
        ensure!(!self.completed, "Salida de inferencia inválida");
        match v["type"].as_str() {
            Some("thread.started") if !self.thread && !self.started => self.thread = true,
            Some("turn.started") if self.thread && !self.started => self.started = true,
            Some("item.started" | "item.updated" | "item.completed") if self.started => {
                let item = &v["item"];
                match item["type"].as_str() {
                    Some("reasoning") => (),
                    Some("agent_message") => {
                        if v["type"] == "item.completed" {
                            let text = item["text"]
                                .as_str()
                                .ok_or_else(|| anyhow::anyhow!("Salida de inferencia inválida"))?;
                            ensure!(self.answer.is_none(), "Salida de inferencia inválida");
                            self.answer = Some(text.to_owned());
                        }
                    }
                    _ => bail!("Evento de inferencia no permitido"),
                }
            }
            Some("turn.completed") if self.started => self.completed = true,
            _ => bail!("Evento de inferencia no permitido"),
        }
        Ok(())
    }

    fn finish(self) -> Result<String> {
        ensure!(self.completed, "Salida de inferencia incompleta");
        let answer = self
            .answer
            .ok_or_else(|| anyhow::anyhow!("Inferencia sin respuesta"))?;
        ensure!(!answer.trim().is_empty(), "Inferencia sin respuesta");
        Ok(answer)
    }
}

fn claude_output(bytes: &[u8]) -> Result<String> {
    claude_result(&json_event(bytes)?)
}

fn claude_result(v: &Value) -> Result<String> {
    ensure!(
        v["type"] == "result"
            && v["subtype"] == "success"
            && v["is_error"] == false
            && v["num_turns"] == 1,
        "Salida de inferencia no permitida"
    );
    // JSON result incluye denegaciones y métricas de herramientas de servidor.
    // Sin estos campos no podemos asegurar que el turno fue solo inferencia.
    ensure!(
        v["permission_denials"]
            .as_array()
            .is_some_and(|a| a.is_empty()),
        "Evento de inferencia no permitido"
    );
    let tools = v["usage"]["server_tool_use"]
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("Salida de inferencia inválida"))?;
    ensure!(
        tools.values().all(|n| n.as_u64() == Some(0)),
        "Evento de inferencia no permitido"
    );
    let answer = v["result"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("Salida de inferencia inválida"))?;
    ensure!(!answer.trim().is_empty(), "Inferencia sin respuesta");
    Ok(answer.to_owned())
}

#[cfg(target_os = "linux")]
pub(crate) mod linux {
    use super::*;
    use std::{
        fs,
        io::{Read, Write},
        os::{
            fd::AsRawFd,
            unix::{fs::MetadataExt, process::CommandExt},
        },
        path::{Path, PathBuf},
        process::{Child, Command, Stdio},
        thread,
        time::{Duration, Instant},
    };

    pub(super) const TIMEOUT: Duration = Duration::from_secs(180);
    pub(crate) const HOME: &str = "/home/inference";
    pub(crate) const NETWORK_FILES: [&str; 3] = [
        "/etc/resolv.conf",
        "/etc/hosts",
        "/etc/ssl/certs/ca-certificates.crt",
    ];

    // El resolvedor de systemd escribe estos dos archivos con su propia cuenta.
    // Los ejecutables, certificados y el resto de la ruta siguen exigiendo el dueño del sistema.
    fn resolver_owner() -> Option<u32> {
        let mut buf = [0_u8; 16384];
        let mut record = std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut out = std::ptr::null_mut();
        // SAFETY: getpwnam_r rellena record y usa buf solo durante esta llamada.
        // Se lee el UID únicamente tras éxito y una entrada encontrada.
        unsafe {
            if libc::getpwnam_r(
                c"systemd-resolve".as_ptr(),
                record.as_mut_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                &mut out,
            ) != 0
                || out.is_null()
            {
                return None;
            }
            let uid = record.assume_init().pw_uid;
            (uid != libc::geteuid()).then_some(uid)
        }
    }

    fn resolver_path(path: &Path, resolved: &Path, ancestor: &Path) -> bool {
        path == Path::new("/etc/resolv.conf")
            && matches!(
                resolved.to_str(),
                Some("/run/systemd/resolve/stub-resolv.conf" | "/run/systemd/resolve/resolv.conf")
            )
            && (ancestor == resolved || ancestor == Path::new("/run/systemd/resolve"))
    }

    fn owner_allowed(uid: u32, mode: u32, system: u32, service: Option<u32>, dns: bool) -> bool {
        (uid == system || (dns && service == Some(uid))) && mode & 0o022 == 0
    }

    pub(crate) fn trusted_system(path: &Path) -> Result<()> {
        let resolved = fs::canonicalize(path)
            .map_err(|_| anyhow::anyhow!("Runtime de inferencia no disponible"))?;
        ensure!(
            resolved.starts_with("/usr")
                || resolved.starts_with("/etc")
                || resolved.starts_with("/run/systemd/resolve"),
            "Runtime de inferencia no permitido"
        );
        // En un namespace de usuario, el root del host puede aparecer como
        // overflowuid; la propiedad de / es la referencia, no un UID literal.
        let system_owner = fs::metadata("/")
            .map_err(|_| anyhow::anyhow!("Runtime de inferencia no disponible"))?
            .uid();
        let resolver = if resolver_path(path, &resolved, &resolved) {
            ensure!(resolved.is_file(), "Configuración DNS inválida");
            resolver_owner()
        } else {
            None
        };
        for ancestor in resolved.ancestors() {
            let m = fs::metadata(ancestor)
                .map_err(|_| anyhow::anyhow!("Runtime de inferencia no disponible"))?;
            ensure!(
                owner_allowed(
                    m.uid(),
                    m.mode(),
                    system_owner,
                    resolver,
                    resolver_path(path, &resolved, ancestor)
                ),
                "Runtime de inferencia no confiable"
            );
        }
        Ok(())
    }

    fn credentials(client: Client) -> Result<PathBuf> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| anyhow::anyhow!("Falta el home de autenticación"))?;
        ensure!(home.is_absolute(), "Home de autenticación inválido");
        let path = home.join(client.credentials());
        // Solo metadatos: nunca abrir, leer ni copiar el archivo de autenticación.
        let m = fs::symlink_metadata(&path)
            .map_err(|_| anyhow::anyhow!("Falta la autenticación del cliente seleccionado"))?;
        ensure!(
            m.is_file() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o077 == 0,
            "Autenticación del cliente no segura"
        );
        for directory in [&home, path.parent().unwrap()] {
            let m = fs::symlink_metadata(directory)
                .map_err(|_| anyhow::anyhow!("Autenticación del cliente no segura"))?;
            ensure!(
                m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o022 == 0,
                "Autenticación del cliente no segura"
            );
        }
        for parent in path.parent().unwrap().ancestors() {
            let m = fs::symlink_metadata(parent)
                .map_err(|_| anyhow::anyhow!("Autenticación del cliente no segura"))?;
            ensure!(
                !m.file_type().is_symlink(),
                "Autenticación del cliente no segura"
            );
        }
        Ok(path)
    }

    // Construcción independiente para comprobar el aislamiento sin cuentas reales.
    fn command(client: Client, model: &str, auth: &Path, streaming: bool) -> Command {
        let mut cmd = Command::new("/usr/bin/bwrap");
        cmd.env_clear().current_dir("/").args([
            "--unshare-all",
            "--share-net",
            "--die-with-parent",
            "--new-session",
            "--cap-drop",
            "ALL",
            "--clearenv",
            "--ro-bind",
            "/usr/lib",
            "/usr/lib",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib",
            "/lib64",
            "--symlink",
            "lib",
            "/usr/lib64",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--size",
            "67108864",
            "--tmpfs",
            "/tmp",
            "--size",
            "67108864",
            "--tmpfs",
            "/home",
            "--dir",
            HOME,
            "--dir",
            "/work",
            "--chdir",
            "/work",
            "--dir",
            "/home/inference/.codex",
            "--dir",
            "/home/inference/.claude",
            "--setenv",
            "HOME",
            HOME,
            "--setenv",
            "PATH",
            "/nonexistent",
            "--setenv",
            "TMPDIR",
            "/tmp",
            "--setenv",
            "LANG",
            "C.UTF-8",
            "--setenv",
            "CODEX_HOME",
            "/home/inference/.codex",
            "--setenv",
            "CLAUDE_CONFIG_DIR",
            "/home/inference/.claude",
            "--setenv",
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
            "1",
            "--setenv",
            "DISABLE_AUTOUPDATER",
            "1",
        ]);
        // Solo estos datos del sistema: sin /etc completo ni configuración gestionada.
        for path in NETWORK_FILES {
            cmd.args(["--ro-bind", path, path]);
        }
        cmd.arg("--ro-bind")
            .arg(auth)
            .arg(Path::new(HOME).join(client.credentials()));
        let args = if streaming {
            client.options(model, true)
        } else {
            client.args(model)
        };
        cmd.arg("--").arg(client.executable()).args(args);
        cmd
    }

    pub(crate) fn checked_auth(client: Client) -> Result<PathBuf> {
        trusted_system(Path::new("/usr/bin/bwrap"))?;
        trusted_system(Path::new("/usr/lib"))?;
        trusted_system(Path::new(client.executable()))?;
        for p in NETWORK_FILES {
            trusted_system(Path::new(p))?;
        }
        credentials(client)
    }

    fn checked_command(client: Client, model: &str, streaming: bool) -> Result<Command> {
        let auth = checked_auth(client)?;
        Ok(command(client, model, &auth, streaming))
    }

    pub(super) fn generate(
        client: Client,
        model: &str,
        prompt: &str,
        cancel: &AtomicBool,
        timeout: Duration,
    ) -> Result<String> {
        let mut cmd = checked_command(client, model, false)?;
        let output = run(&mut cmd, prompt, cancel, timeout, client)?;
        match client {
            Client::Codex => {
                let mut parser = CodexOutput::default();
                for line in output.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
                    parser.event(line)?;
                }
                parser.finish()
            }
            Client::Claude => claude_output(&output),
        }
    }

    pub(super) fn generate_stream(
        client: Client,
        model: &str,
        prompt: &str,
        cancel: &AtomicBool,
        emit: &mut dyn FnMut(&str),
        model_info: &mut dyn FnMut(&str),
    ) -> Result<String> {
        let mut cmd = checked_command(client, model, true)?;
        match client {
            Client::Codex => {
                let mut parser = codex::Stream::new(model, prompt);
                run_process(
                    &mut cmd,
                    Input {
                        bytes: codex::initialize(),
                        close: false,
                    },
                    cancel,
                    TIMEOUT,
                    MAX_STREAM_TRAFFIC,
                    |output, eof, input| {
                        read_stream_lines(output, eof, |line| {
                            ensure!(!cancel.load(Ordering::Acquire), "Inferencia cancelada");
                            input.close = parser.event(line, &mut input.bytes, emit)?;
                            Ok(())
                        })
                    },
                )?;
                parser.finish()
            }
            Client::Claude => {
                let mut parser = claude::Stream::default();
                run_stream(&mut cmd, prompt, cancel, TIMEOUT, |line| {
                    parser.event(line, emit, model_info)
                })?;
                parser.finish()
            }
        }
    }

    struct Process(Child);
    impl Drop for Process {
        fn drop(&mut self) {
            // Grupo externo + namespace PID de bwrap: aun setsid dentro del
            // sandbox muere al terminar su init. Nunca abandonar descendientes.
            unsafe {
                libc::kill(-(self.0.id() as i32), libc::SIGKILL);
            }
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn nonblocking(fd: &impl AsRawFd) -> Result<()> {
        let raw = fd.as_raw_fd();
        let flags = unsafe { libc::fcntl(raw, libc::F_GETFL) };
        ensure!(
            flags >= 0 && unsafe { libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0,
            "No se pudo preparar la inferencia"
        );
        Ok(())
    }

    fn drain(
        reader: &mut impl Read,
        bytes: &mut Vec<u8>,
        total: &mut usize,
        max_traffic: usize,
    ) -> Result<bool> {
        let mut buffer = [0u8; 8192];
        // Trabajo acotado por vuelta: una inundación no impide cancelar.
        for _ in 0..8 {
            match reader.read(&mut buffer) {
                Ok(0) => return Ok(true),
                Ok(n) => {
                    *total += n;
                    ensure!(
                        *total <= max_traffic,
                        "Salida de inferencia demasiado grande"
                    );
                    bytes.extend_from_slice(&buffer[..n]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => bail!("No se pudo leer la inferencia"),
            }
        }
        Ok(false)
    }

    fn run(
        cmd: &mut Command,
        prompt: &str,
        cancel: &AtomicBool,
        timeout: Duration,
        client: Client,
    ) -> Result<Vec<u8>> {
        let mut parsed = 0;
        let mut parser = CodexOutput::default();
        run_process(
            cmd,
            Input::once(prompt),
            cancel,
            timeout,
            MAX_OUTPUT,
            |output, _, _| {
                if matches!(client, Client::Codex) {
                    read_lines(output, &mut parsed, false, |line| parser.event(line))?;
                }
                Ok(())
            },
        )
    }

    fn read_lines(
        output: &[u8],
        parsed: &mut usize,
        eof: bool,
        mut event: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        while let Some(end) = output[*parsed..].iter().position(|b| *b == b'\n') {
            let end = *parsed + end;
            event(&output[*parsed..end])?;
            *parsed = end + 1;
        }
        if eof && *parsed < output.len() {
            event(&output[*parsed..])?;
            *parsed = output.len();
        }
        Ok(())
    }

    fn run_stream(
        cmd: &mut Command,
        prompt: &str,
        cancel: &AtomicBool,
        timeout: Duration,
        mut event: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        run_process(
            cmd,
            Input::once(prompt),
            cancel,
            timeout,
            MAX_STREAM_TRAFFIC,
            |output, eof, _| {
                read_stream_lines(output, eof, |line| {
                    ensure!(!cancel.load(Ordering::Acquire), "Inferencia cancelada");
                    event(line)
                })?;
                ensure!(!cancel.load(Ordering::Acquire), "Inferencia cancelada");
                Ok(())
            },
        )?;
        Ok(())
    }

    fn read_stream_lines(
        output: &mut Vec<u8>,
        eof: bool,
        event: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        let mut parsed = 0;
        read_lines(output, &mut parsed, eof, event)?;
        output.drain(..parsed);
        Ok(())
    }

    // Codex intercambia tres mensajes por stdio antes de cerrar la entrada.
    // Los demás clientes envían un único bloque. Todo usa el mismo supervisor.
    struct Input {
        bytes: Vec<u8>,
        close: bool,
    }
    impl Input {
        fn once(prompt: &str) -> Self {
            Self {
                bytes: prompt.as_bytes().to_vec(),
                close: true,
            }
        }
    }

    pub(crate) fn close_descriptors(cmd: &mut Command) {
        // Heredar únicamente stdin/out/err. No exponer sockets o ficheros del
        // proceso ACP aunque su creador haya olvidado FD_CLOEXEC.
        unsafe {
            cmd.pre_exec(|| {
                if libc::syscall(
                    libc::SYS_close_range,
                    3u32,
                    u32::MAX,
                    libc::CLOSE_RANGE_CLOEXEC,
                ) != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    fn restrict_child(cmd: &mut Command) {
        close_descriptors(cmd);
        unsafe {
            cmd.pre_exec(|| {
                let limit = libc::rlimit {
                    rlim_cur: 64 * 1024 * 1024,
                    rlim_max: 64 * 1024 * 1024,
                };
                if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    fn run_process(
        cmd: &mut Command,
        mut request: Input,
        cancel: &AtomicBool,
        timeout: Duration,
        max_traffic: usize,
        mut on_output: impl FnMut(&mut Vec<u8>, bool, &mut Input) -> Result<()>,
    ) -> Result<Vec<u8>> {
        ensure!(!cancel.load(Ordering::Acquire), "Inferencia cancelada");
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        restrict_child(cmd);
        let mut child = Process(
            cmd.spawn()
                .map_err(|_| anyhow::anyhow!("No se pudo iniciar la inferencia aislada"))?,
        );
        let mut input = child.0.stdin.take();
        let mut stdout = child.0.stdout.take().unwrap();
        let mut stderr = child.0.stderr.take().unwrap();
        nonblocking(input.as_ref().unwrap())?;
        nonblocking(&stdout)?;
        nonblocking(&stderr)?;
        let (mut output, mut errors) = (Vec::new(), Vec::new());
        let (mut offset, mut total) = (0, 0);
        let (mut out_eof, mut err_eof) = (false, false);
        let start = Instant::now();
        loop {
            ensure!(!cancel.load(Ordering::Acquire), "Inferencia cancelada");
            ensure!(
                start.elapsed() < timeout,
                std::io::Error::new(std::io::ErrorKind::TimedOut, "Tiempo de inferencia agotado")
            );
            if let Some(writer) = input.as_mut() {
                match writer.write(&request.bytes[offset..]) {
                    Ok(n) => offset += n,
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                        ) => {}
                    Err(_) => bail!("No se pudo enviar el prompt"),
                }
                if request.close && offset == request.bytes.len() {
                    input = None;
                }
            }
            if !out_eof {
                out_eof = drain(&mut stdout, &mut output, &mut total, max_traffic)?;
            }
            if !err_eof {
                err_eof = drain(&mut stderr, &mut errors, &mut total, max_traffic)?;
            }
            // No almacenar diagnósticos sensibles más tiempo del necesario.
            errors.clear();
            on_output(&mut output, out_eof, &mut request)?;
            if let Some(status) = child
                .0
                .try_wait()
                .map_err(|_| anyhow::anyhow!("Falló la inferencia"))?
            {
                ensure!(status.success(), "El cliente de inferencia falló");
                if out_eof && err_eof {
                    ensure!(
                        request.close && offset == request.bytes.len(),
                        "Prompt incompleto"
                    );
                    return Ok(output);
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        #[test]
        fn dns_del_sistema_real_es_apto_para_ambos_clientes() {
            trusted_system(Path::new("/etc/resolv.conf")).unwrap();
        }

        #[test]
        fn la_excepcion_dns_no_se_extiende_a_otros_archivos_ni_ancestros() {
            let dns = Path::new("/etc/resolv.conf");
            for name in ["stub-resolv.conf", "resolv.conf"] {
                let file = Path::new("/run/systemd/resolve").join(name);
                assert!(resolver_path(dns, &file, &file));
                assert!(resolver_path(dns, &file, file.parent().unwrap()));
                assert!(!resolver_path(dns, &file, Path::new("/run/systemd")));
                assert!(!resolver_path(Path::new("/etc/hosts"), &file, &file));
                assert!(!resolver_path(Path::new("/usr/bin/bwrap"), &file, &file));
            }
            for name in [
                "/run/systemd/resolve/otro",
                "/tmp/resolv.conf",
                "/etc/hosts",
            ] {
                let file = Path::new(name);
                assert!(!resolver_path(dns, file, file));
            }
        }
        #[test]
        fn el_uid_del_resolvedor_solo_autoriza_dns_sin_escritura_ajena() {
            for (uid, mode, dns, valid) in [
                (0, 0o755, false, true),
                (974, 0o644, true, true),
                (974, 0o755, true, true),
                (974, 0o644, false, false),
                (1000, 0o644, true, false),
                (974, 0o664, true, false),
                (974, 0o646, true, false),
                (0, 0o777, true, false),
            ] {
                assert_eq!(owner_allowed(uid, mode, 0, Some(974), dns), valid);
            }
            assert!(!owner_allowed(974, 0o644, 0, None, true));
        }

        fn fake(script: &str) -> (tempfile::TempDir, Command) {
            let temp = tempfile::tempdir().unwrap();
            let file = temp.path().join("client");
            fs::write(&file, format!("#!/bin/sh\n{script}")).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
            let mut cmd = Command::new(file);
            cmd.env_clear()
                .env("HOME", temp.path())
                .env("FH_HOME", temp.path())
                .current_dir(temp.path());
            (temp, cmd)
        }

        fn model_for(client: Client) -> &'static str {
            match client {
                Client::Codex => "gpt-6.3-astra",
                Client::Claude => "opus",
            }
        }

        #[test]
        fn prompt_solo_por_stdin_y_errores_sin_datos() {
            let (_temp, mut cmd) = fake("cat >/dev/null; printf 'SECRETO' >&2; exit 7");
            let err = run(
                &mut cmd,
                "$(touch peligro) --foo",
                &AtomicBool::new(false),
                Duration::from_secs(2),
                Client::Claude,
            )
            .unwrap_err();
            assert_eq!(err.to_string(), "El cliente de inferencia falló");
        }

        #[test]
        fn limite_de_salida_no_depende_de_fin_del_proceso() {
            let (_temp, mut cmd) = fake("yes x");
            assert_eq!(
                run(
                    &mut cmd,
                    "",
                    &AtomicBool::new(false),
                    Duration::from_secs(3),
                    Client::Claude
                )
                .unwrap_err()
                .to_string(),
                "Salida de inferencia demasiado grande"
            );
        }

        #[test]
        fn streaming_admite_mas_de_un_mib_de_eventos_y_conserva_el_limite_clasico() {
            let fixture = "awk 'BEGIN { for (i = 0; i < 12000; i++) printf \"%0120d\\n\", i }'";
            let (_temp, mut cmd) = fake(fixture);
            let mut lines = 0;
            run_stream(
                &mut cmd,
                "",
                &AtomicBool::new(false),
                Duration::from_secs(3),
                |line| {
                    assert_eq!(line.len(), 120);
                    lines += 1;
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(lines, 12000);

            let (_temp, mut cmd) = fake(fixture);
            let error = run(
                &mut cmd,
                "",
                &AtomicBool::new(false),
                Duration::from_secs(3),
                Client::Claude,
            )
            .unwrap_err();
            assert_eq!(error.to_string(), "Salida de inferencia demasiado grande");
        }

        #[test]
        fn el_limite_de_trafico_stream_sigue_acotado_e_incluye_stderr() {
            let mut total = MAX_STREAM_TRAFFIC - 1;
            let mut buffer = Vec::new();
            assert!(drain(&mut &b"a"[..], &mut buffer, &mut total, MAX_STREAM_TRAFFIC).unwrap());
            let error = drain(
                &mut &b"b"[..],
                &mut Vec::new(),
                &mut total,
                MAX_STREAM_TRAFFIC,
            )
            .unwrap_err();
            assert_eq!(error.to_string(), "Salida de inferencia demasiado grande");
        }

        #[test]
        fn timeout_incluye_stdin_bloqueado_y_descendientes() {
            let (temp, mut cmd) = fake("sleep 30 & echo $! > child; wait");
            let start = Instant::now();
            let err = run(
                &mut cmd,
                &"x".repeat(MAX_PROMPT),
                &AtomicBool::new(false),
                Duration::from_millis(150),
                Client::Claude,
            )
            .unwrap_err();
            assert_eq!(err.to_string(), "Tiempo de inferencia agotado");
            assert!(start.elapsed() < Duration::from_secs(2));
            let pid: i32 = fs::read_to_string(temp.path().join("child"))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            // Un zombie ya no ejecuta; init lo recoge tras el padre.
            if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) {
                assert_eq!(stat.split_whitespace().nth(2), Some("Z"));
            }
        }

        #[test]
        fn cancelacion_durante_el_turno() {
            let (_temp, mut cmd) = fake("sleep 30");
            let cancel = AtomicBool::new(false);
            thread::scope(|s| {
                s.spawn(|| {
                    thread::sleep(Duration::from_millis(80));
                    cancel.store(true, Ordering::Release);
                });
                assert_eq!(
                    run(
                        &mut cmd,
                        "",
                        &cancel,
                        Duration::from_secs(2),
                        Client::Claude
                    )
                    .unwrap_err()
                    .to_string(),
                    "Inferencia cancelada"
                );
            });
        }

        #[test]
        fn evento_de_herramienta_aborta_sin_esperar_el_timeout() {
            let (_temp, mut cmd) = fake("printf '%s\\n' '{\"type\":\"thread.started\"}' '{\"type\":\"turn.started\"}' '{\"type\":\"item.started\",\"item\":{\"type\":\"command_execution\"}}'; sleep 30");
            let start = Instant::now();
            assert_eq!(
                run(
                    &mut cmd,
                    "",
                    &AtomicBool::new(false),
                    Duration::from_secs(2),
                    Client::Codex
                )
                .unwrap_err()
                .to_string(),
                "Evento de inferencia no permitido"
            );
            assert!(start.elapsed() < Duration::from_secs(1));
        }

        #[test]
        fn ayuda_de_clientes_oficiales_dentro_del_sandbox_sin_cuentas() {
            for client in [Client::Codex, Client::Claude] {
                trusted_system(Path::new("/usr/bin/bwrap")).unwrap();
                trusted_system(Path::new(client.executable())).unwrap();
                let temp = tempfile::tempdir().unwrap();
                let auth = temp.path().join("dummy-auth");
                fs::write(&auth, "{}").unwrap();
                let mut cmd = command(client, model_for(client), &auth, false);
                cmd.arg("--help");
                let output = run(
                    &mut cmd,
                    "",
                    &AtomicBool::new(false),
                    Duration::from_secs(5),
                    Client::Claude,
                )
                .unwrap();
                assert!(std::str::from_utf8(&output).unwrap().contains("--"));
            }
        }

        #[test]
        fn bubblewrap_real_oculta_home_proyecto_y_otra_autenticacion() {
            for client in [Client::Codex, Client::Claude] {
                let temp = tempfile::tempdir().unwrap();
                let auth = temp.path().join("dummy-auth");
                fs::write(&auth, "credencial-ficticia").unwrap();
                fs::set_permissions(&auth, fs::Permissions::from_mode(0o600)).unwrap();
                let original = command(client, model_for(client), &auth, false);
                let args: Vec<_> = original.get_args().take_while(|a| *a != "--").collect();
                let mut cmd = Command::new("/usr/bin/bwrap");
                cmd.env_clear()
                    .current_dir(temp.path())
                    .args(args)
                    .args([
                        "--ro-bind",
                        "/usr/bin/python3",
                        "/probe",
                        "--",
                        "/probe",
                        "-c",
                    ])
                    .arg(
                        r#"import os, pathlib
h = pathlib.Path('/home/inference')
assert os.getcwd() == '/work'
assert not list(pathlib.Path('/work').iterdir())
assert os.environ['HOME'] == str(h)
assert 'FH_HOME' not in os.environ
assert not pathlib.Path('/usr/bin/sh').exists()
assert not pathlib.Path('/bin/sh').exists()
auth = list(h.glob('.*/*'))
assert len(auth) == 1
assert auth[0].name in ('auth.json', '.credentials.json')
assert auth[0].read_text() == 'credencial-ficticia'
try:
    auth[0].write_text('no')
    raise AssertionError('autenticacion modificable')
except OSError:
    pass
assert sorted(os.listdir('/home')) == ['inference']
print('aislamiento-verificado')
"#,
                    );
                let output = run(
                    &mut cmd,
                    "",
                    &AtomicBool::new(false),
                    Duration::from_secs(3),
                    Client::Claude,
                )
                .unwrap();
                assert_eq!(output, b"aislamiento-verificado\n");
            }
        }

        #[test]
        fn montaje_solo_autenticacion_seleccionada_y_entorno_limpio() {
            for client in [Client::Codex, Client::Claude] {
                let cmd = command(
                    client,
                    model_for(client),
                    Path::new("/tmp/fake-auth"),
                    false,
                );
                let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
                assert!(args.windows(2).any(|w| w == ["--chdir", "/work"]));
                assert!(args.windows(2).any(|w| w == ["--model", model_for(client)]));
                assert!(args.contains(&"--unshare-all"));
                assert!(args.contains(&"--die-with-parent"));
                assert!(args.contains(&"--share-net"));
                assert!(cmd.get_envs().next().is_none());
                let mounts: Vec<_> = args
                    .windows(3)
                    .filter(|w| w[0] == "--ro-bind")
                    .map(|w| w[1])
                    .collect();
                assert_eq!(
                    mounts,
                    vec![
                        "/usr/lib",
                        "/etc/resolv.conf",
                        "/etc/hosts",
                        "/etc/ssl/certs/ca-certificates.crt",
                        "/tmp/fake-auth"
                    ]
                );
                assert_eq!(args.iter().filter(|s| **s == "/tmp/fake-auth").count(), 1);
                assert!(!args.iter().any(|a| a.contains("FH_HOME")));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn modelos_invalidos_se_rechazan_antes_de_autenticar() {
        for (client, model) in [
            ("codex", "opus"),
            ("claude", "gpt-6.3-astra"),
            ("codex", "--help"),
            ("claude", "sonnet --tools Bash"),
            ("codex", "gpt-6-luna\0"),
            ("claude", ""),
        ] {
            assert_eq!(
                generate(client, model, "", &AtomicBool::new(false))
                    .unwrap_err()
                    .to_string(),
                "Modelo de inferencia no permitido para el cliente"
            );
        }
    }

    #[test]
    fn modelo_es_un_argumento_real_sin_habilitar_herramientas() {
        for (client, models) in [
            (
                Client::Codex,
                vec!["gpt-6.3-astra", "gpt-6-luna", "gpt-6.2-sol", "gpt-6.1-sol"],
            ),
            (Client::Claude, vec!["opus", "haiku", "sonnet"]),
        ] {
            for model in models {
                let args = client.args(model);
                assert_eq!(args.iter().filter(|arg| **arg == "--model").count(), 1);
                assert!(args.windows(2).any(|w| w == ["--model", model]));
                match client {
                    Client::Codex => {
                        assert_eq!(args.first(), Some(&"exec"));
                        assert_eq!(args.last(), Some(&"-"));
                        for flag in [
                            "--ephemeral",
                            "--ignore-user-config",
                            "--ignore-rules",
                            "--skip-git-repo-check",
                            "--json",
                        ] {
                            assert!(args.contains(&flag));
                        }
                        for pair in [
                            ["--sandbox", "read-only"],
                            ["-c", "web_search=\"disabled\""],
                            ["-c", "approval_policy=\"never\""],
                            ["-c", "mcp_servers={}"],
                            ["--disable", "shell_tool"],
                            ["--disable", "multi_agent"],
                            ["--disable", "hooks"],
                        ] {
                            assert!(args.windows(2).any(|w| w == pair));
                        }
                    }
                    Client::Claude => {
                        assert_eq!(args.first(), Some(&"-p"));
                        for flag in [
                            "--strict-mcp-config",
                            "--disable-slash-commands",
                            "--no-chrome",
                            "--no-session-persistence",
                        ] {
                            assert!(args.contains(&flag));
                        }
                        for pair in [
                            ["--tools", ""],
                            ["--mcp-config", "{\"mcpServers\":{}}"],
                            ["--setting-sources", ""],
                            ["--settings", "{\"disableAllHooks\":true}"],
                            ["--permission-mode", "dontAsk"],
                            ["--permission-prompts", "none"],
                            ["--output-format", "json"],
                        ] {
                            assert!(args.windows(2).any(|w| w == pair));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn rechaza_cliente_prompt_grande_y_cancelacion_antes_de_autenticar() {
        assert!(generate("/bin/sh", "opus", "", &AtomicBool::new(false)).is_err());
        assert!(generate(
            "codex",
            "gpt-6.3-astra",
            &"x".repeat(MAX_PROMPT + 1),
            &AtomicBool::new(false)
        )
        .is_err());
        assert_eq!(
            generate("claude", "opus", "", &AtomicBool::new(true))
                .unwrap_err()
                .to_string(),
            "Inferencia cancelada"
        );
    }

    #[test]
    fn codex_solo_devuelve_texto_de_turno_completo() {
        let mut p = CodexOutput::default();
        for v in [
            json!({"type":"thread.started"}),
            json!({"type":"turn.started"}),
            json!({"type":"item.completed","item":{"type":"reasoning","text":"privado"}}),
            json!({"type":"item.completed","item":{"type":"agent_message","text":"respuesta"}}),
            json!({"type":"turn.completed"}),
        ] {
            p.event(&serde_json::to_vec(&v).unwrap()).unwrap();
        }
        assert_eq!(p.finish().unwrap(), "respuesta");
    }

    #[test]
    fn codex_rechaza_todas_las_clases_de_herramientas_y_eventos_desconocidos() {
        for kind in [
            "command_execution",
            "mcp_tool_call",
            "web_search",
            "file_change",
            "collab_tool_call",
            "future_tool",
        ] {
            let mut p = CodexOutput::default();
            p.event(br#"{"type":"thread.started"}"#).unwrap();
            p.event(br#"{"type":"turn.started"}"#).unwrap();
            assert!(p
                .event(
                    &serde_json::to_vec(&json!({"type":"item.completed","item":{"type":kind}}))
                        .unwrap()
                )
                .is_err());
        }
        assert!(CodexOutput::default()
            .event(br#"{"type":"future_event"}"#)
            .is_err());
        assert!(CodexOutput::default().finish().is_err());
    }

    fn claude() -> Value {
        json!({"type":"result","subtype":"success","is_error":false,"num_turns":1,"permission_denials":[],"usage":{"server_tool_use":{"web_search_requests":0,"web_fetch_requests":0}},"result":"respuesta"})
    }

    #[test]
    fn claude_exige_resultado_sin_herramientas_ni_denegaciones() {
        assert_eq!(
            claude_output(&serde_json::to_vec(&claude()).unwrap()).unwrap(),
            "respuesta"
        );
        for value in [
            json!(null),
            json!({}),
            json!({"type":"tool_use"}),
            json!([claude()]),
        ] {
            assert!(claude_output(&serde_json::to_vec(&value).unwrap()).is_err());
        }
        for (field, value) in [
            ("is_error", json!(true)),
            ("num_turns", json!(2)),
            ("permission_denials", json!([{"tool_name":"Bash"}])),
            ("result", json!("")),
            (
                "usage",
                json!({"server_tool_use":{"web_search_requests":1}}),
            ),
        ] {
            let mut v = claude();
            v[field] = value;
            assert!(claude_output(&serde_json::to_vec(&v).unwrap()).is_err());
        }
    }
}
