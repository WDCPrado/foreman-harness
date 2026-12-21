//! Extracción local: el documento nunca se interpreta como instrucciones.
use anyhow::{anyhow, ensure, Result};
use std::{
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::process::CommandExt},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const MAX_INPUT: usize = 10 * 1024 * 1024;
const MAX_OUTPUT: usize = 256 * 1024;
const MARK: &str = "\n[contenido recortado]\n";
const FAILED: &str = "No se pudo extraer el documento";

pub(super) fn text(bytes: &[u8], mime: &str, name: &str, cancel: &AtomicBool) -> Result<String> {
    ensure!(!cancel.load(Ordering::Acquire), "Extracción cancelada");
    ensure!(bytes.len() <= MAX_INPUT, "Documento demasiado grande");
    let mime = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let mode = if mime == "application/pdf" || ext == "pdf" {
        "pdf"
    } else if mime == "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        || ext == "xlsx"
    {
        "xlsx"
    } else if mime == "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        || ext == "docx"
    {
        "docx"
    } else if mime.starts_with("text/")
        || matches!(
            mime.as_str(),
            "application/json"
                | "application/xml"
                | "application/csv"
                | "application/javascript"
                | "application/x-ndjson"
                | "application/yaml"
                | "application/toml"
        )
        || mime.ends_with("+json")
        || mime.ends_with("+xml")
        || matches!(
            ext.as_str(),
            "txt"
                | "csv"
                | "tsv"
                | "json"
                | "jsonl"
                | "ndjson"
                | "xml"
                | "md"
                | "yaml"
                | "yml"
                | "toml"
                | "log"
                | "html"
                | "css"
                | "js"
                | "rs"
                | "py"
        )
    {
        let value = std::str::from_utf8(bytes).map_err(|_| anyhow!(FAILED))?;
        ensure!(!value.contains('\0'), FAILED);
        return Ok(bounded(value.to_owned(), false));
    } else {
        return Err(anyhow!("Formato de documento no admitido"));
    };
    isolated(bytes, mode, cancel).map_err(|e| {
        // Todos los errores operativos se construyen sin rutas ni datos del parser.
        if cancel.load(Ordering::Acquire) {
            anyhow!("Extracción cancelada")
        } else {
            e
        }
    })
}

fn bounded(mut value: String, truncated: bool) -> String {
    if truncated || value.len() > MAX_OUTPUT {
        let mut end = value.len().min(MAX_OUTPUT - MARK.len());
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        value.truncate(end);
        value.push_str(MARK);
    }
    value
}

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        // Matar también descendientes; bwrap destruye el namespace PID.
        unsafe {
            libc::kill(-(self.0.id() as i32), libc::SIGKILL);
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn nonblocking(fd: &impl AsRawFd) -> Result<()> {
    let fd = fd.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    ensure!(
        flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0,
        FAILED
    );
    Ok(())
}

fn isolated(bytes: &[u8], mode: &str, cancel: &AtomicBool) -> Result<String> {
    let mut command = Command::new("/usr/bin/bwrap");
    command
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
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
            "/usr",
            "/usr",
            "--symlink",
            "usr/bin",
            "/bin",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib",
            "/lib64",
            "--dev",
            "/dev",
            "--remount-ro",
            "/dev",
            "--remount-ro",
            "/",
            "--chdir",
            "/",
            "--clearenv",
            "--setenv",
            "PATH",
            "/usr/bin",
            "--setenv",
            "LANG",
            "C.UTF-8",
            "--",
            "/usr/bin/prlimit",
            "--nproc=16:16",
            "--",
        ]);
    if mode == "pdf" {
        command.args(["/usr/bin/pdftotext", "-nopgbrk", "-enc", "UTF-8", "-", "-"]);
    } else {
        command.args([
            "/usr/bin/python3",
            "-I",
            "-S",
            "-c",
            include_str!("read_document.py"),
            mode,
        ]);
    }
    // Solo syscalls async-signal-safe después del fork. CLOEXEC preserva el
    // canal interno de exec de std y cierra todos los demás al ejecutar bwrap.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::syscall(
                libc::SYS_close_range,
                3u32,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) != 0
            {
                return Err(io::Error::last_os_error());
            }
            for (resource, value) in [
                (libc::RLIMIT_CORE, 0),
                (libc::RLIMIT_CPU, 10),
                (libc::RLIMIT_AS, 512 * 1024 * 1024),
                (libc::RLIMIT_FSIZE, 1024 * 1024),
                (libc::RLIMIT_NOFILE, 64),
            ] {
                let limit = libc::rlimit {
                    rlim_cur: value,
                    rlim_max: value,
                };
                if libc::setrlimit(resource, &limit) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let mut child = Running(command.spawn().map_err(|_| anyhow!(FAILED))?);
    let mut input = child.0.stdin.take();
    let mut output = child.0.stdout.take().ok_or_else(|| anyhow!(FAILED))?;
    nonblocking(input.as_ref().ok_or_else(|| anyhow!(FAILED))?)?;
    nonblocking(&output)?;
    let start = Instant::now();
    let mut offset = 0;
    let mut result = Vec::new();
    let mut eof = false;
    let mut status = None;
    loop {
        ensure!(!cancel.load(Ordering::Acquire), "Extracción cancelada");
        ensure!(
            start.elapsed() < Duration::from_secs(15),
            "Tiempo de extracción agotado"
        );
        if let Some(writer) = input.as_mut() {
            match writer.write(&bytes[offset..bytes.len().min(offset + 16384)]) {
                Ok(n) => offset += n,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                Err(_) => return Err(anyhow!(FAILED)),
            }
            if offset == bytes.len() {
                input = None;
            }
        }
        if !eof {
            let mut buffer = [0; 8192];
            match output.read(&mut buffer) {
                Ok(0) => eof = true,
                Ok(n) => {
                    let remaining = MAX_OUTPUT - result.len();
                    result.extend_from_slice(&buffer[..n.min(remaining)]);
                    if n > remaining {
                        return Ok(bounded(String::from_utf8_lossy(&result).into_owned(), true));
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                Err(_) => return Err(anyhow!(FAILED)),
            }
        }
        if status.is_none() {
            status = child.0.try_wait().map_err(|_| anyhow!(FAILED))?;
        }
        if let Some(status) = status {
            if eof {
                ensure!(status.success(), FAILED);
                return String::from_utf8(result).map_err(|_| anyhow!(FAILED));
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}
