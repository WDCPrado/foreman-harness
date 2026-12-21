use anyhow::{ensure, Result};
use std::{
    env,
    fs::{self, DirBuilder, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Component, Path, PathBuf},
};
use tempfile::NamedTempFile;

// Último punto de cancelación antes de publicar un archivo. Si falla un
// sync o una verificación posterior, el cambio ya fue visible en disco.
pub struct Publication<'a> {
    cancel: &'a std::sync::atomic::AtomicBool,
    applied: bool,
    before_first: Option<&'a dyn Fn() -> Result<()>>,
}

impl<'a> Publication<'a> {
    pub fn new(cancel: &'a std::sync::atomic::AtomicBool) -> Self {
        Self {
            cancel,
            applied: false,
            before_first: None,
        }
    }
    pub fn revalidate(mut self, check: &'a dyn Fn() -> Result<()>) -> Self {
        self.before_first = Some(check);
        self
    }
    pub fn publish<T>(&mut self, commit: impl FnOnce() -> Result<T>) -> Result<T> {
        // La preparación puede esperar un bloqueo. Verifica el permiso antes
        // del primer cambio visible, sin interrumpir una publicación por lotes.
        if !self.applied {
            if let Some(check) = self.before_first {
                check()?;
            }
        }
        ensure!(
            !self.cancel.load(std::sync::atomic::Ordering::Acquire),
            "Turno cancelado"
        );
        let result = commit()?;
        self.applied = true;
        Ok(result)
    }
    pub fn applied(&self) -> bool {
        self.applied
    }
}

pub fn home() -> Result<PathBuf> {
    let root = PathBuf::from(env::var("HOME")?);
    ensure!(root.is_absolute(), "HOME debe ser absoluto");
    Ok(root)
}

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

// Se recorre incluso la parte de la ruta que ya existe. Nunca se acepta que un
// enlace de directorio redirija la instalación a una carpeta ajena.
pub fn dir(path: &Path, create: bool) -> Result<()> {
    ensure!(path.is_absolute(), "Usa una carpeta absoluta");
    let mut current = PathBuf::new();
    for part in path.components() {
        ensure!(part != Component::ParentDir, "Ruta insegura");
        current.push(part);
        let meta = match current.symlink_metadata() {
            Ok(meta) => meta,
            Err(e) if create && e.kind() == ErrorKind::NotFound => {
                match DirBuilder::new().mode(0o700).create(&current) {
                    Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e.into()),
                    _ => current.symlink_metadata()?,
                }
            }
            Err(e) => return Err(e.into()),
        };
        ensure!(meta.is_dir(), "Directorio simbólico o inválido");
    }
    Ok(())
}

pub fn file_exists(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(m) => {
            ensure!(m.is_file() && m.nlink() == 1, "Archivo privado inseguro");
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub fn read(path: &Path) -> Result<String> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.nlink() == 1,
        "Archivo privado inseguro"
    );
    let mut value = String::new();
    file.read_to_string(&mut value)?;
    Ok(value)
}

pub fn write_once(path: &Path, content: &str) -> Result<bool> {
    let mut tmp = NamedTempFile::new_in(path.parent().unwrap())?;
    tmp.write_all(content.as_bytes())?;
    match tmp.persist_noclobber(path) {
        Ok(_) => Ok(true),
        Err(e) if e.error.kind() == ErrorKind::AlreadyExists => {
            ensure!(
                read(path)? == content,
                "Ya existe un archivo con contenido diferente"
            );
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
            Ok(false)
        }
        Err(e) => Err(e.error.into()),
    }
}

// Compatibilidad con los textos y perfiles guardados por el CLI anterior.
pub fn space(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{0085}')
}

pub fn trim(text: &str) -> &str {
    text.trim_matches(space)
}

#[cfg(test)]
#[test]
fn cancelar_mientras_se_revalida_impide_el_primer_cambio_visible() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let cancel = AtomicBool::new(false);
    let check = || {
        cancel.store(true, Ordering::Release);
        Ok(())
    };
    let mut write = Publication::new(&cancel).revalidate(&check);
    assert!(write
        .publish(|| -> Result<()> { panic!("se publicó después de cancelar") })
        .is_err());
    assert!(!write.applied());
}
