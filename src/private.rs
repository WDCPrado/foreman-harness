use crate::{profile, safe};
use anyhow::{bail, ensure, Result};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{ErrorKind, Write},
    os::unix::fs::{symlink, MetadataExt},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub fn storage(create: bool) -> Result<PathBuf> {
    let user = safe::home()?;
    let data = env::var_os("XDG_DATA_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| user.join(".local/share"));
    let root = env::var_os("FH_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| data.join("foreman-harness"));
    ensure!(
        root.is_absolute() && root.parent().is_some() && root != user && root != env::temp_dir(),
        "FH_HOME debe ser una carpeta privada dedicada"
    );
    for parent in root.ancestors() {
        ensure!(!parent.is_symlink(), "Ruta de datos con enlace simbólico");
        let git = parent.join(".git");
        ensure!(
            !git.join("HEAD").exists() && !git.is_file(),
            "La carpeta de datos debe estar fuera de Git"
        );
    }
    if !create && !root.try_exists()? {
        return Ok(root);
    }
    safe::dir(&root, create)?;
    let m = root.metadata()?;
    // SAFETY: geteuid no recibe punteros ni modifica memoria.
    ensure!(
        m.mode() & 0o077 == 0 && m.uid() == unsafe { libc::geteuid() },
        "FH_HOME requiere permisos 0700 y debe pertenecer al usuario"
    );
    let brain = root.join("brain");
    if brain.try_exists()? || brain.is_symlink() {
        safe::dir(&brain, false)?;
    }
    for name in [
        "profile.json",
        "profile.draft.json",
        "setup.jsonl",
        "brain/MEMORY.md",
        "flow.sqlite",
        "flow.sqlite-journal",
        "flow.sqlite-wal",
        "flow.sqlite-shm",
    ] {
        safe::file_exists(&root.join(name))?;
    }
    ensure!(
        !brain.join(".git").try_exists()? && !brain.join(".git").is_symlink(),
        "Usa una carpeta independiente para la memoria local"
    );
    Ok(root)
}

pub fn load_profile(home: &Path) -> Result<Value> {
    let file = home.join("profile.json");
    ensure!(file.exists(), "Falta configurar el perfil con fh setup");
    profile::normalize(&serde_json::from_str(&safe::read(&file)?)?)
}

pub fn vault(home: &Path, profile: &Value) -> Result<PathBuf> {
    let external = profile["brainPath"].as_str();
    let dir = if let Some(path) = external {
        let dir = Path::new(path).canonicalize()?;
        ensure!(
            !home.starts_with(&dir) && !dir.starts_with(home),
            "La memoria externa y el perfil necesitan carpetas independientes"
        );
        for ancestor in dir.ancestors() {
            let marker = ancestor.join(".git");
            ensure!(
                !marker.is_symlink()
                    && !marker.is_file()
                    && !marker.join("HEAD").try_exists()?
                    && (ancestor != dir || !marker.try_exists()?),
                "La memoria necesita una carpeta local fuera de repositorios"
            );
        }
        dir
    } else {
        home.join("brain")
    };
    Ok(dir)
}
pub fn memory(home: &Path, profile: &Value) -> Result<Value> {
    let index = vault(home, profile)?.join("MEMORY.md");
    ensure!(
        safe::file_exists(&index)?,
        "Falta MEMORY.md en la memoria elegida"
    );
    Ok(json!({"index":index,"external":profile["brainPath"].is_string()}))
}

// La primera versión nativa conserva el texto de la skill ya enlazada por ambos clientes.
pub fn entry() -> Value {
    serde_json::from_str(include_str!("entry.json")).expect("skill de entrada interna")
}

pub fn save_profile(home: &Path, profile: &Value, edit: bool) -> Result<()> {
    let file = home.join("profile.json");
    let mut tmp = NamedTempFile::new_in(home)?;
    serde_json::to_writer_pretty(&mut tmp, profile)?;
    writeln!(tmp)?;
    if edit {
        tmp.persist(file)?;
    } else {
        tmp.persist_noclobber(file)?;
    }
    let draft = home.join("profile.draft.json");
    if safe::file_exists(&draft)? {
        fs::remove_file(draft)?;
    }
    Ok(())
}

pub fn install(apply: bool) -> Result<Value> {
    let bin = safe::home()?.join(".local/bin");
    if let Err(e) = safe::dir(&bin, apply) {
        if e.downcast_ref::<std::io::Error>()
            .is_none_or(|io| io.kind() != ErrorKind::NotFound)
        {
            return Err(e);
        }
    }
    let target = bin.join("fh");
    let cli = env::current_exe()?;
    let mut linked = false;
    match fs::read_link(&target) {
        Ok(dest) => {
            let old = bin.join(dest);
            if old == cli {
                linked = true;
            } else {
                // Solo se migra el enlace antiguo del mismo clon. Nunca se pisa otro fh.
                let root = cli.ancestors().nth(3);
                ensure!(
                    root.is_some_and(
                        |dir| old == dir.join("bin/fh.mjs") && cli.starts_with(dir.join("target"))
                    ),
                    "Ya existe otro fh en ~/.local/bin"
                );
                if apply {
                    let stage = tempfile::tempdir_in(&bin)?;
                    let link = stage.path().join("fh");
                    symlink(&cli, &link)?;
                    fs::rename(link, &target)?;
                    linked = true;
                }
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            if apply {
                symlink(&cli, &target)?;
                linked = true;
            }
        }
        Err(_) => bail!("Ya existe otro fh en ~/.local/bin"),
    }
    Ok(json!({"target":target,"cli":cli,"linked":linked}))
}
