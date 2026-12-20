use anyhow::{ensure, Result};
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
const APP: &str = "md.obsidian.Obsidian";
#[derive(Default)]
pub struct Output {
    pub ok: bool,
    pub stdout: String,
    pub missing: bool,
}
fn execute(command: &str, args: &[String]) -> Output {
    let Ok(mut capture) = tempfile::tempfile() else {
        return Output::default();
    };
    let Ok(stdout) = capture.try_clone() else {
        return Output::default();
    };
    let mut child = match Command::new(command)
        .args(args)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            return Output {
                missing: e.kind() == std::io::ErrorKind::NotFound,
                ..Output::default()
            }
        }
    };
    let deadline = Instant::now() + Duration::from_secs(120);
    let ok = loop {
        if capture
            .metadata()
            .map(|m| m.len() > 1024 * 1024)
            .unwrap_or(true)
        {
            let _ = child.kill();
            let _ = child.wait();
            break false;
        }
        match child.try_wait() {
            Ok(Some(s)) => break s.success(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    use std::io::{Seek, SeekFrom};
    let _ = capture.seek(SeekFrom::Start(0));
    let mut bytes = Vec::new();
    let _ = capture.take(1024 * 1024).read_to_end(&mut bytes);
    Output {
        ok,
        stdout: String::from_utf8_lossy(&bytes).into(),
        missing: false,
    }
}
fn warning(message: &str) -> Value {
    json!({"status":"warning","message":message,"changed":false})
}
fn failed(message: &str) -> Value {
    json!({"status":"failed","message":message})
}
fn merge(mut detail: Value, extra: Value) -> Value {
    detail
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    detail
}
fn resolve(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => (),
            Component::ParentDir => {
                out.pop();
            }
            _ => out.push(c.as_os_str()),
        }
    }
    out
}
fn directory(p: &Path, create: bool) -> Result<bool> {
    let mut current = PathBuf::new();
    for part in p.components() {
        current.push(part.as_os_str());
        match fs::symlink_metadata(&current) {
            Ok(m) => {
                ensure!(
                    !m.file_type().is_symlink(),
                    "Ruta de Obsidian con enlace simbólico."
                );
                ensure!(m.is_dir(), "Se esperaba un directorio de Obsidian.");
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if create {
                    crate::safe::dir(&current, true)?;
                } else {
                    return Ok(false);
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(true)
}
struct Snapshot {
    bytes: Option<Vec<u8>>,
    meta: Option<fs::Metadata>,
}
fn read(file: &Path) -> Result<Snapshot> {
    if !directory(file.parent().unwrap(), false)? {
        return Ok(Snapshot {
            bytes: None,
            meta: None,
        });
    }
    let m = match fs::symlink_metadata(file) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Snapshot {
                bytes: None,
                meta: None,
            })
        }
        Err(e) => return Err(e.into()),
    };
    ensure!(
        !m.file_type().is_symlink(),
        "Registro de Obsidian simbólico no permitido."
    );
    ensure!(
        m.is_file() && m.nlink() == 1 && m.uid() == unsafe { libc::getuid() },
        "Registro de Obsidian inseguro o de otro usuario."
    );
    let mut f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(file)?;
    let opened = f.metadata()?;
    ensure!(
        opened.ino() == m.ino() && opened.dev() == m.dev(),
        "El registro de Obsidian cambió durante la lectura."
    );
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes)?;
    Ok(Snapshot {
        bytes: Some(bytes),
        meta: Some(opened),
    })
}
fn parse(s: &Snapshot) -> Option<Value> {
    let d = if let Some(b) = &s.bytes {
        serde_json::from_slice(b).ok()?
    } else {
        json!({})
    };
    if !d.is_object() || d.get("vaults").map(|v| !v.is_object()).unwrap_or(false) {
        None
    } else {
        Some(d)
    }
}
fn find(data: &Value, dir: &Path) -> Option<String> {
    data["vaults"]
        .as_object()?
        .iter()
        .find(|(_, v)| {
            v["path"]
                .as_str()
                .map(|s| Path::new(s).is_absolute() && resolve(Path::new(s)) == dir)
                .unwrap_or(false)
        })
        .map(|(k, _)| k.clone())
}
fn same(a: &Snapshot, b: &Snapshot) -> bool {
    if a.bytes != b.bytes {
        return false;
    }
    match (&a.meta, &b.meta) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.ino() == b.ino()
                && a.dev() == b.dev()
                && a.mode() == b.mode()
                && a.mtime() == b.mtime()
                && a.mtime_nsec() == b.mtime_nsec()
        }
        _ => false,
    }
}
fn token(n: usize) -> Result<String> {
    let mut b = vec![0; n];
    File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b.iter().map(|b| format!("{b:02x}")).collect())
}
fn write_exclusive(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let r = (|| -> Result<()> {
        f.set_permissions(fs::Permissions::from_mode(mode))?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if r.is_err() {
        let _ = fs::remove_file(path);
    }
    r
}
struct Cleanup {
    lock: PathBuf,
    temp: Option<PathBuf>,
}
impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some(p) = &self.temp {
            let _ = fs::remove_file(p);
        }
        let _ = fs::remove_file(&self.lock);
    }
}
fn active(run: &mut impl FnMut(&str, &[String]) -> Output) -> Result<Option<Value>> {
    let r = run(
        "ps",
        &[
            "-u".into(),
            unsafe { libc::getuid() }.to_string(),
            "-o".into(),
            "comm=,args=".into(),
        ],
    );
    if !r.ok {
        return Ok(Some(warning("No se pudo comprobar si Obsidian está abierto. Reintenta cuando puedas consultar los procesos.")));
    }
    let obs = regex::Regex::new(r"(?i)^obsidian(?:[.-][\d.]+)?(?:\.AppImage)?$")?;
    let electron = regex::Regex::new(r"(?i)^electron\d*$")?;
    let asar = regex::Regex::new(r"(?i)/obsidian/(?:resources/)?app\.asar$")?;
    let running = r.stdout.lines().any(|line| {
        let parts = line.split_whitespace().collect::<Vec<_>>();
        let bins = parts
            .iter()
            .take(2)
            .filter_map(|s| Path::new(s).file_name())
            .map(|s| s.to_string_lossy())
            .collect::<Vec<_>>();
        bins.iter().any(|s| obs.is_match(s))
            || (bins.iter().any(|s| electron.is_match(s))
                && parts.iter().skip(2).any(|s| asar.is_match(s)))
    });
    Ok(if running {
        Some(warning(
            "Cierra Obsidian y vuelve a ejecutar setup para registrar la bóveda.",
        ))
    } else {
        None
    })
}
pub fn run(mode: &str, dir: &Path, apply: bool) -> Result<Value> {
    run_with(
        &crate::safe::home()?,
        &std::env::var("PATH").unwrap_or_default(),
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .as_deref(),
        mode,
        dir,
        apply,
        execute,
    )
}
// Límites externos inyectables: las pruebas nunca lanzan Obsidian ni instaladores.
pub fn run_with(
    home: &Path,
    path: &str,
    xdg: Option<&Path>,
    mode: &str,
    dir: &Path,
    apply: bool,
    mut run: impl FnMut(&str, &[String]) -> Output,
) -> Result<Value> {
    if mode == "none" {
        return Ok(json!({"status":"skipped","changed":false}));
    }
    if !["existing", "install"].contains(&mode) {
        return Ok(failed("Modo de Obsidian inválido."));
    }
    if !dir.is_absolute()
        || dir
            .to_string_lossy()
            .chars()
            .any(|c| matches!(c, '\0' | '\r' | '\n'))
    {
        return Ok(failed("La bóveda requiere una ruta absoluta válida."));
    }
    let dir = resolve(dir);
    if !directory(&dir, false)? {
        return Ok(failed("La carpeta de la bóveda no existe."));
    }
    let executable = std::env::split_paths(path)
        .filter(|p| p.is_absolute())
        .flat_map(|p| [p.join("obsidian"), p.join("Obsidian")])
        .find(|p| {
            use std::os::unix::ffi::OsStrExt;
            fs::metadata(p).map(|m| m.is_file()).unwrap_or(false)
                && std::ffi::CString::new(p.as_os_str().as_bytes())
                    .map(|s| unsafe { libc::access(s.as_ptr(), libc::X_OK) } == 0)
                    .unwrap_or(false)
        });
    let mut kind = if executable.is_some() {
        Some("native")
    } else if run("flatpak", &["info".into(), APP.into()]).ok {
        Some("flatpak")
    } else {
        None
    };
    let mut installed = false;
    if kind.is_none() && mode == "install" && apply {
        let remotes = run(
            "flatpak",
            &["remotes".into(), "--user".into(), "--columns=name".into()],
        );
        if remotes.missing {
            return Ok(failed("Falta Flatpak. Instálalo y configura Flathub para tu usuario o elige Markdown con fh setup --obsidian none."));
        }
        if !remotes.ok || !remotes.stdout.lines().any(|s| s == "flathub") {
            return Ok(failed(
                "Falta flathub entre los remotos de usuario. Configúralo y reintenta.",
            ));
        }
        if !run(
            "flatpak",
            &[
                "install",
                "--user",
                "--noninteractive",
                "--assumeyes",
                "flathub",
                APP,
            ]
            .map(String::from),
        )
        .ok || !run("flatpak", &["info".into(), APP.into()]).ok
        {
            return Ok(failed(
                "No se pudo instalar o confirmar Obsidian mediante Flatpak.",
            ));
        }
        kind = Some("flatpak");
        installed = true;
    }
    let Some(kind) = kind else {
        return Ok(warning(
            "Obsidian no está disponible. Instálalo o elige install al ejecutar setup.",
        ));
    };
    let config = if kind == "native" {
        xdg.filter(|p| p.is_absolute())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("obsidian/obsidian.json")
    } else {
        home.join(".var/app")
            .join(APP)
            .join("config/obsidian/obsidian.json")
    };
    let config = resolve(&config);
    let config_dir = config.parent().unwrap();
    if dir.starts_with(config_dir) || config_dir.starts_with(&dir) {
        return Ok(failed(
            "La bóveda y la configuración global de Obsidian deben estar separadas.",
        ));
    }
    let mut detail = json!({"kind":kind,"config":config,"dir":dir,"installed":installed});
    if let Some(e) = executable {
        detail["executable"] = json!(e);
    }
    let before = read(&config)?;
    let Some(data) = parse(&before) else {
        return Ok(merge(detail,failed("El registro de Obsidian no tiene un objeto JSON con vaults válido; no se modificó.")));
    };
    let found = find(&data, &dir);
    if kind == "flatpak" {
        let access = run(
            "flatpak",
            &[
                "info".into(),
                format!("--file-access={}", dir.display()),
                APP.into(),
            ],
        );
        if !access.ok || access.stdout.trim() != "read-write" {
            let mut w =
                warning("Concede a Obsidian acceso solo a esta bóveda y vuelve a ejecutar setup.");
            w["retry"] = json!([
                "flatpak",
                "override",
                "--user",
                format!("--filesystem={}", dir.display()),
                APP
            ]);
            w["registered"] = json!(found.is_some());
            return Ok(merge(detail, w));
        }
    }
    if !apply && found.is_none() {
        return Ok(merge(
            detail,
            merge(
                warning("La bóveda todavía no está registrada. Ejecuta setup para registrarla."),
                json!({"registered":false}),
            ),
        ));
    }
    if let Some(id) = found {
        return Ok(merge(
            detail,
            json!({"status":"ok","registered":true,"changed":false,"vaultId":id}),
        ));
    }
    if let Some(busy) = active(&mut run)? {
        return Ok(merge(detail, busy));
    }
    directory(config_dir, true)?;
    let lock = PathBuf::from(format!("{}.foreman.lock", config.display()));
    let _lock=match OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&lock){Ok(f)=>f,Err(e)if e.kind()==std::io::ErrorKind::AlreadyExists=>return Ok(merge(detail,warning("Otra ejecución está registrando Obsidian. Reintenta al terminar; si fue interrumpida, revisa y retira el archivo .foreman.lock."))),Err(e)=>return Err(e.into())};
    let mut cleanup = Cleanup { lock, temp: None };
    let current = read(&config)?;
    let Some(mut latest) = parse(&current) else {
        return Ok(merge(
            detail,
            failed("El registro cambió a un JSON inválido; no se modificó."),
        ));
    };
    if let Some(id) = find(&latest, &dir) {
        return Ok(merge(
            detail,
            json!({"status":"ok","registered":true,"changed":false,"vaultId":id}),
        ));
    }
    if let Some(busy) = active(&mut run)? {
        return Ok(merge(detail, busy));
    }
    let mut id = token(8)?;
    while latest["vaults"].get(&id).is_some() {
        id = token(8)?;
    }
    if latest.get("vaults").is_none() {
        latest["vaults"] = json!({});
    }
    latest["vaults"][&id] = json!({"path":dir,"ts":chrono::Utc::now().timestamp_millis()});
    let token = token(12)?;
    let mode = current
        .meta
        .as_ref()
        .map(|m| m.mode() & 0o777)
        .unwrap_or(0o600);
    let backup = if let Some(bytes) = &current.bytes {
        let p = PathBuf::from(format!("{}.backup-{token}", config.display()));
        write_exclusive(&p, bytes, mode)?;
        Some(p)
    } else {
        None
    };
    let candidate = PathBuf::from(format!("{}.tmp-{token}", config.display()));
    write_exclusive(
        &candidate,
        format!("{}\n", serde_json::to_string_pretty(&latest)?).as_bytes(),
        mode,
    )?;
    cleanup.temp = Some(candidate.clone());
    if let Some(busy) = active(&mut run)? {
        return Ok(merge(detail, merge(busy, json!({"backup":backup}))));
    }
    if !same(&current, &read(&config)?) {
        return Ok(merge(
            detail,
            merge(
                warning("El registro cambió durante la escritura. Reintenta con Obsidian cerrado."),
                json!({"backup":backup}),
            ),
        ));
    }
    fs::rename(&candidate, &config)?;
    cleanup.temp = None;
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(config_dir)?
        .sync_all()?;
    Ok(merge(
        detail,
        json!({"status":"ok","registered":true,"changed":true,"vaultId":id,"backup":backup}),
    ))
}
