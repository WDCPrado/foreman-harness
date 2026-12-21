//! Dos montajes distintos. run-command recibe una copia explícita de lectura.
//! project-shell requiere autonomía, todas las capacidades de archivos y la raíz fijada.
use crate::{project_files, safe::Publication};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs,
    io::{self, Read},
    os::{fd::AsRawFd, unix::process::CommandExt},
    path::{Component, Path},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const MAX_COMMAND: usize = 4096;
const MAX_FILES: usize = 64;
const MAX_OUTPUT: usize = 32 * 1024;
const TIMEOUT: Duration = Duration::from_secs(15);
const DENIED: &str = "Comando de proyecto rechazado";

struct Request<'a> {
    command: &'a str,
    files: Vec<&'a str>,
}

impl<'a> Request<'a> {
    fn parse(input: &'a Value) -> Result<Self> {
        let object = input.as_object().context(DENIED)?;
        ensure!(object.len() == 2, DENIED);
        let command = input["command"].as_str().context(DENIED)?;
        ensure!(
            !command.trim().is_empty() && command.len() <= MAX_COMMAND && !command.contains('\0'),
            DENIED
        );
        let entries = input["files"].as_array().context(DENIED)?;
        ensure!(entries.len() <= MAX_FILES, DENIED);
        let mut seen = HashSet::new();
        let mut files = Vec::new();
        for entry in entries {
            let file = entry.as_str().context(DENIED)?;
            // La política de nombres y archivos sensibles vive en project_files.
            ensure!(
                !file.is_empty()
                    && file.len() <= 4096
                    && Path::new(file)
                        .components()
                        .all(|p| matches!(p, Component::Normal(_)))
                    && !file
                        .split('/')
                        .any(|s| s.is_empty() || s == "." || s == "..")
                    && seen.insert(file),
                DENIED
            );
            files.push(file);
        }
        Ok(Self { command, files })
    }

    fn validate(&self, root: &Path) -> Result<()> {
        for file in &self.files {
            project_files::preview(root, "read-file", &json!({"path":file}))?;
        }
        Ok(())
    }
}

/// Valida sintaxis y metadatos sin abrir el contenido del proyecto.
pub fn preview(root: &Path, input: &Value) -> Result<String> {
    let request = Request::parse(input)?;
    request.validate(root)?;
    Ok(format!(
        "Comando efímero (JSON): {}\nArchivos explícitos (JSON): {}",
        json!(request.command),
        json!(request.files)
    ))
}

/// Solo después del consentimiento del llamador. No hay ejecución sin bwrap.
/// `status`: success, failed, cancelled, timeout u output_limit. Los únicos
/// campos restantes son stdout y stderr; el presupuesto de ambos suma 32 KiB.
pub fn run(root: &Path, home: &Path, input: &Value, cancel: &AtomicBool) -> Result<Value> {
    run_with_timeout(root, home, input, cancel, TIMEOUT)
}

fn run_with_timeout(
    root: &Path,
    home: &Path,
    input: &Value,
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<Value> {
    let request = Request::parse(input)?;
    request.validate(root)?;
    if cancel.load(Ordering::Acquire) {
        return Ok(answer("cancelled", &[], &[]));
    }
    ensure!(home.is_absolute() && home.canonicalize()? == home, DENIED);
    ensure!(!home.starts_with(root) && !root.starts_with(home), DENIED);
    // No TMPDIR heredado: jamás crear una copia dentro del repo ni FH_HOME.
    let copy = tempfile::Builder::new()
        .prefix("fh-command-")
        .tempdir_in("/tmp")?;
    ensure!(
        !copy.path().starts_with(root) && !copy.path().starts_with(home),
        DENIED
    );
    let mut publication = Publication::new(cancel);
    for file in &request.files {
        if cancel.load(Ordering::Acquire) {
            return Ok(answer("cancelled", &[], &[]));
        }
        let content = project_files::execute_checked(
            root,
            "read-file",
            &json!({"path":file}),
            home,
            &mut publication,
        )?;
        let destination = copy.path().join(file);
        fs::create_dir_all(destination.parent().context(DENIED)?)?;
        fs::write(destination, content["text"].as_str().context(DENIED)?)?;
    }
    if cancel.load(Ordering::Acquire) {
        return Ok(answer("cancelled", &[], &[]));
    }
    let mut command = sandbox();
    command.args(["--ro-bind"]).arg(copy.path()).arg("/work");
    launch(command, request.command, false, cancel, timeout)
}

#[derive(Debug)]
pub enum ScriptIssue {
    Invalid,
    TooLarge,
}
impl ScriptIssue {
    pub fn reason(&self) -> &'static str {
        match self {
            Self::Invalid => "invalid_command",
            Self::TooLarge => "command_too_large",
        }
    }
}
impl std::fmt::Display for ScriptIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Invalid => "El comando tiene un formato inválido",
            Self::TooLarge => "El comando supera 64 KiB",
        })
    }
}
impl std::error::Error for ScriptIssue {}
pub fn script(input: &Value) -> Result<&str> {
    let script = input["command"].as_str().context(ScriptIssue::Invalid)?;
    ensure!(
        input.as_object().is_some_and(|o| o.len() == 1)
            && !script.trim().is_empty()
            && !script.contains('\0'),
        ScriptIssue::Invalid
    );
    ensure!(script.len() <= 64 * 1024, ScriptIssue::TooLarge);
    Ok(script)
}

pub fn run_in_project(
    work: &project_files::Workspace,
    input: &Value,
    cancel: &AtomicBool,
) -> Result<Value> {
    let script = script(input)?;
    let mut command = sandbox();
    command.arg("--bind").arg(work.path()).arg("/work");
    launch(command, script, true, cancel, Duration::from_secs(90))
}

fn launch(
    mut command: Command,
    script: &str,
    live: bool,
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<Value> {
    finish(&mut command, script);
    // SAFETY: el hijo solo llama syscalls async-signal-safe antes de exec.
    // CLOSE_RANGE_CLOEXEC evita heredar descriptores del host.
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            for (resource, value) in [
                (libc::RLIMIT_CORE, 0),
                (libc::RLIMIT_CPU, if live { 75 } else { 10 }),
                (
                    libc::RLIMIT_AS,
                    if live {
                        4 * 1024 * 1024 * 1024
                    } else {
                        512 * 1024 * 1024
                    },
                ),
                (
                    libc::RLIMIT_FSIZE,
                    if live {
                        128 * 1024 * 1024
                    } else {
                        8 * 1024 * 1024
                    },
                ),
                (libc::RLIMIT_NOFILE, if live { 1024 } else { 64 }),
            ] {
                let limit = libc::rlimit {
                    rlim_cur: value,
                    rlim_max: value,
                };
                if libc::setrlimit(resource, &limit) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            if libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 4u32) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    ensure!(!cancel.load(Ordering::Acquire), DENIED);
    let child = command
        .spawn()
        .context("No se pudo iniciar el aislamiento obligatorio")?;
    supervise(child, cancel, timeout)
}

fn sandbox() -> Command {
    let mut command = Command::new("/usr/bin/bwrap");
    command
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args([
            "--unshare-all",
            "--unshare-user",
            "--unshare-pid",
            "--unshare-net",
            "--die-with-parent",
            "--new-session",
            "--cap-drop",
            "ALL",
            "--disable-userns",
            "--assert-userns-disabled",
            "--size",
            "8388608",
            "--tmpfs",
            "/",
            "--ro-bind",
            "/usr/bin",
            "/usr/bin",
            "--ro-bind",
            "/usr/lib",
            "/usr/lib",
        ]);
    // Los alias varían entre distribuciones; no montar otros árboles de /usr.
    for path in ["/bin", "/lib", "/lib64"] {
        command.args(["--ro-bind", path, path]);
    }
    command
}
fn finish(command: &mut Command, script: &str) {
    command
        .args([
            "--size",
            "67108864",
            "--tmpfs",
            "/tmp",
            "--dev",
            "/dev",
            "--remount-ro",
            "/dev",
            "--remount-ro",
            "/",
            "--chdir",
            "/work",
            "--clearenv",
            "--setenv",
            "HOME",
            "/tmp",
            "--setenv",
            "PYTHONDONTWRITEBYTECODE",
            "1",
            "--setenv",
            "PATH",
            "/usr/bin",
            "--",
            // Aplicar RLIMIT_NPROC después de crear el namespace de usuario
            // acota su contador local sin bajar el tope del UID anfitrión.
            "/usr/bin/prlimit",
            "--nproc=64:64",
            "--",
            "/usr/bin/bash",
            "--noprofile",
            "--norc",
            "-c",
        ])
        .arg(script);
}

// También se limpia ante errores de lectura/wait; matar el supervisor bwrap
// destruye su PID namespace y sus descendientes, incluidos los desasociados.
struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(Some(_))) {
            return;
        }
        unsafe {
            libc::kill(-(self.0.id() as i32), libc::SIGKILL);
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn nonblocking(stream: &impl AsRawFd) -> Result<()> {
    let fd = stream.as_raw_fd();
    // SAFETY: descriptor vivo; F_GETFL/F_SETFL no toman punteros.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    ensure!(
        flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0,
        DENIED
    );
    Ok(())
}

// Una lectura acotada por turno impide que stdout continuo bloquee cancel/stderr.
fn drain(stream: &mut impl Read, output: &mut Vec<u8>, remaining: usize) -> Result<(bool, bool)> {
    let mut buffer = [0u8; 4096];
    match stream.read(&mut buffer[..remaining.min(4095) + 1]) {
        Ok(0) => Ok((true, false)),
        Ok(n) => {
            output.extend_from_slice(&buffer[..n.min(remaining)]);
            Ok((false, n > remaining))
        }
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            Ok((false, false))
        }
        Err(e) => Err(e.into()),
    }
}

fn supervise(child: Child, cancel: &AtomicBool, timeout: Duration) -> Result<Value> {
    let mut child = Running(child);
    let mut stdout = child.0.stdout.take().context(DENIED)?;
    let mut stderr = child.0.stderr.take().context(DENIED)?;
    nonblocking(&stdout)?;
    nonblocking(&stderr)?;
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let start = Instant::now();
    let mut exit = None;
    let status = loop {
        if cancel.load(Ordering::Acquire) {
            break "cancelled";
        }
        if start.elapsed() >= timeout {
            break "timeout";
        }
        let remaining = MAX_OUTPUT - out.len() - err.len();
        let (out_done, out_limit) = drain(&mut stdout, &mut out, remaining)?;
        let remaining = MAX_OUTPUT - out.len() - err.len();
        let (err_done, err_limit) = drain(&mut stderr, &mut err, remaining)?;
        if out_limit || err_limit {
            break "output_limit";
        }
        if exit.is_none() {
            exit = child.0.try_wait()?;
        }
        if let Some(code) = exit {
            if out_done && err_done {
                break if code.success() { "success" } else { "failed" };
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    Ok(answer(status, &out, &err))
}

fn answer(status: &str, out: &[u8], err: &[u8]) -> Value {
    // UTF-8 inválido se descarta: la sustitución por U+FFFD puede triplicar bytes.
    let clean = |bytes: &[u8]| {
        String::from_utf8_lossy(bytes)
            .chars()
            .filter(|c| *c != '\u{fffd}')
            .collect::<String>()
    };
    json!({"status":status,"stdout":clean(out),"stderr":clean(err)})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::CString, fs::File, os::fd::FromRawFd, os::unix::fs::symlink};

    fn fixture() -> (tempfile::TempDir, tempfile::TempDir) {
        let root = tempfile::tempdir_in("/tmp").unwrap();
        let home = tempfile::tempdir_in("/tmp").unwrap();
        fs::create_dir(root.path().join(".git")).unwrap();
        fs::write(root.path().join("a.py"), "print('hello')\n").unwrap();
        (root, home)
    }

    // Modelo de restricciones: la tabla del contrato decide por clases; no
    // optimiza. Aceptar input inválido o rechazar uno en el borde es infactible.
    fn restricciones(allowed: bool, accepted: bool) -> Vec<&'static str> {
        match (allowed, accepted) {
            (true, false) => vec!["Se rechazó una solicitud válida"],
            (false, true) => vec!["Se aceptó una solicitud prohibida"],
            _ => vec![],
        }
    }

    #[test]
    fn modelo_solicitudes_consentibles() {
        if restricciones(true, true) != Vec::<&str>::new()
            || restricciones(false, true) != vec!["Se aceptó una solicitud prohibida"]
            || restricciones(true, false) != vec!["Se rechazó una solicitud válida"]
        {
            panic!("Modelo inválido: ejemplos manuales de consentimiento");
        }
    }

    #[test]
    fn solo_admite_el_contrato_y_sus_bordes() {
        let (root, _) = fixture();
        for i in 0..65 {
            fs::write(root.path().join(format!("f{i}.py")), "pass\n").unwrap();
        }
        let files = |count| (0..count).map(|n| format!("f{n}.py")).collect::<Vec<_>>();
        let table = vec![
            (json!({"command":"true","files":["a.py"]}), true),
            (json!({"command":"x".repeat(4096),"files":[]}), true),
            (json!({"command":"x".repeat(4097),"files":[]}), false),
            (json!({"command":"true","files":files(64)}), true),
            (json!({"command":"true","files":files(65)}), false),
            (json!({"command":"true","files":[],"extra":false}), false),
            (json!({"command":"","files":[]}), false),
            (json!({"command":" \n","files":[]}), false),
            (json!({"command":"a\u{0000}b","files":[]}), false),
            (json!({"command":1,"files":[]}), false),
            (json!({"command":"true"}), false),
            (json!({"command":"true","files":[1]}), false),
            (json!({"command":"true","files":["a.py","a.py"]}), false),
            (json!({"command":"true","files":["../a.py"]}), false),
            (json!({"command":"true","files":["/a.py"]}), false),
            (json!({"command":"true","files":["./a.py"]}), false),
            (json!({"command":"true","files":["missing.py"]}), false),
        ];
        for (input, allowed) in table {
            let actual = preview(root.path(), &input).is_ok();
            assert_eq!(
                restricciones(allowed, actual),
                Vec::<&str>::new(),
                "{input}"
            );
        }
    }

    #[test]
    fn preview_no_lee_contenido_y_rechaza_enlaces_y_escapes() {
        let (root, _) = fixture();
        fs::write(root.path().join("a.py"), "password=synthetic").unwrap();
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
        assert!(fd >= 0);
        let notify = unsafe { File::from_raw_fd(fd) };
        let name = CString::new(root.path().join("a.py").to_str().unwrap()).unwrap();
        assert!(unsafe { libc::inotify_add_watch(fd, name.as_ptr(), libc::IN_ACCESS) } >= 0);
        assert!(preview(root.path(), &json!({"command":"true","files":["a.py"]})).is_ok());
        let mut events = [0u8; 1024];
        assert_eq!(
            (&notify).read(&mut events).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        fs::read(root.path().join("a.py")).unwrap();
        assert!((&notify).read(&mut events).unwrap() > 0); // comprobar observador
        symlink("a.py", root.path().join("link.py")).unwrap();
        assert!(preview(root.path(), &json!({"command":"true","files":["link.py"]})).is_err());
    }

    fn execute(root: &Path, home: &Path, command: &str) -> Value {
        run(
            root,
            home,
            &json!({"command":command,"files":["a.py"]}),
            &AtomicBool::new(false),
        )
        .unwrap()
    }

    #[test]
    fn copia_explicita_aisla_host_red_entorno_y_escrituras() {
        let (root, home) = fixture();
        fs::write(root.path().join("omitted.txt"), "synthetic").unwrap();
        fs::write(home.path().join("sentinel.txt"), "synthetic").unwrap();
        // Todos los datos son fixtures temporales. No se lee el HOME real.
        let script = format!(
            r#"python3 - <<'PY'
import os, socket
from pathlib import Path
assert Path('a.py').read_text() == "print('hello')\n"
assert not Path('omitted.txt').exists()
assert not Path({root:?}).exists()
assert not Path({home:?}).exists()
assert os.environ['HOME'] == '/tmp'
assert os.environ['PATH'] == '/usr/bin'
assert not Path('/home').exists()
assert not Path('/etc').exists()
assert not Path('/proc').exists()
try:
    Path('a.py').write_text('changed')
    raise AssertionError('work must be readonly')
except OSError:
    pass
Path('/tmp/result.txt').write_text('ephemeral')
try:
    socket.create_connection(('192.0.2.1', 9), timeout=0.1)
    raise AssertionError('network reachable')
except OSError:
    pass
print('isolated')
PY"#,
            root = root.path().to_str().unwrap(),
            home = home.path().to_str().unwrap()
        );
        let result = execute(root.path(), home.path(), &script);
        assert_eq!(result["status"], "success", "{result}");
        assert_eq!(result["stdout"], "isolated\n");
        assert_eq!(
            fs::read_to_string(root.path().join("a.py")).unwrap(),
            "print('hello')\n"
        );
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 3);
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 1);
    }

    #[test]
    fn contenido_no_autorizado_no_se_materializa_ni_ejecuta() {
        let (root, home) = fixture();
        fs::write(root.path().join("a.py"), "password=synthetic").unwrap();
        assert!(run(
            root.path(),
            home.path(),
            &json!({"command":"echo should-not-run","files":["a.py"]}),
            &AtomicBool::new(false)
        )
        .is_err());
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
    }

    #[test]
    fn cancelacion_previa_no_inicia_proceso() {
        let (root, home) = fixture();
        let result = run(
            root.path(),
            home.path(),
            &json!({"command":"exit 99","files":["a.py"]}),
            &AtomicBool::new(true),
        )
        .unwrap();
        assert_eq!(
            result,
            json!({"status":"cancelled","stdout":"","stderr":""})
        );
    }

    #[test]
    fn cancelacion_y_timeout_terminan_comandos_en_curso() {
        let (root, home) = fixture();
        // Primero comprobar que bwrap funciona: un fallo de infraestructura
        // nunca cuenta como una prueba exitosa de cancelación o timeout.
        assert_eq!(
            execute(root.path(), home.path(), "true")["status"],
            "success"
        );
        let input = json!({"command":"sleep 30 & wait","files":["a.py"]});
        let cancel = AtomicBool::new(false);
        let start = Instant::now();
        let result = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(150));
                cancel.store(true, Ordering::Release);
            });
            run(root.path(), home.path(), &input, &cancel).unwrap()
        });
        assert_eq!(result["status"], "cancelled");
        assert!(start.elapsed() < Duration::from_secs(3));
        let result = run_with_timeout(
            root.path(),
            home.path(),
            &input,
            &AtomicBool::new(false),
            Duration::from_millis(100),
        )
        .unwrap();
        assert_eq!(result["status"], "timeout");
    }

    #[test]
    fn el_cupo_del_sandbox_no_depende_de_las_tareas_del_uid_anfitrion() {
        let (root, home) = fixture();
        // Los 64 hilos externos ocupan todo el cupo anterior antes del arranque.
        let hold = std::sync::Mutex::new(());
        let result = std::thread::scope(|scope| {
            let guard = hold.lock().unwrap();
            for _ in 0..64 {
                std::thread::Builder::new()
                    .stack_size(64 * 1024)
                    .spawn_scoped(scope, || drop(hold.lock()))
                    .unwrap();
            }
            let result = execute(
                root.path(),
                home.path(),
                r#"exec python3 - <<'PY'
import errno, os, resource

# Un comando y sus hijos comparten el cupo. Los hilos de Foreman quedan fuera.
assert resource.getrlimit(resource.RLIMIT_NPROC) == (64, 64)
try:
    resource.setrlimit(resource.RLIMIT_NPROC, (65, 65))
except ValueError:
    pass
else:
    raise AssertionError('el comando pudo subir su tope')

read_end, write_end = os.pipe()
children = []
try:
    for _ in range(64):
        try:
            pid = os.fork()
        except OSError as error:
            assert error.errno == errno.EAGAIN, error
            break
        if pid == 0:
            os.close(write_end)
            os.read(read_end, 1)
            os._exit(0)
        children.append(pid)
    assert 62 <= len(children) <= 63, len(children)
finally:
    os.close(write_end)
    os.close(read_end)
    for pid in children:
        os.waitpid(pid, 0)
print('cupo aislado')
PY"#,
            );
            drop(guard);
            result
        });
        assert_eq!(result["status"], "success", "{result}");
        assert_eq!(result["stdout"], "cupo aislado\n");
    }

    #[test]
    fn salidas_compartidas_acotadas_y_fallo_visible() {
        let (root, home) = fixture();
        let result = execute(
            root.path(),
            home.path(),
            "printf out; printf err >&2; exit 7",
        );
        assert_eq!(
            result,
            json!({"status":"failed","stdout":"out","stderr":"err"})
        );
        let result = execute(
            root.path(),
            home.path(),
            "python3 -c 'import os; os.write(1,b\"a\"*40000); os.write(2,b\"b\"*40000)'",
        );
        assert_eq!(result["status"], "output_limit", "{result}");
        let size =
            result["stdout"].as_str().unwrap().len() + result["stderr"].as_str().unwrap().len();
        assert_eq!(size, 32768);
        let result = answer("success", &[255; 32768], &[]);
        assert!(result["stdout"].as_str().unwrap().len() <= 32768);
    }
}
