//! Adaptadores ACP locales. El llamador conserva el socket y controla el proceso.
use crate::inference::Client;
use anyhow::Result;
use std::{path::Path, process::Command};

#[cfg(target_os = "linux")]
use {
    anyhow::{ensure, Context},
    std::{io::ErrorKind, os::unix::fs::MetadataExt},
};

#[cfg(not(target_os = "linux"))]
pub(crate) fn command(_: &Path, _: &str, _: &str, _: &Path, _: &str) -> Result<Command> {
    anyhow::bail!("Los adaptadores ACP requieren Linux")
}

#[cfg(target_os = "linux")]
/// El cliente carga su perfil, sus herramientas y sus permisos en el proyecto
/// elegido. Foreman solo proporciona el modelo y el identificador para su hook.
pub(crate) fn command(
    home: &Path,
    client: &str,
    model: &str,
    cwd: &Path,
    work: &str,
) -> Result<Command> {
    let client = Client::validated(client, model)?;
    let entry = checked_adapter(home, client)?;
    // Agrupar el árbol de procesos para que su cierre incluya auxiliares
    // que crean una sesión propia. Se conserva el sistema de archivos y la
    // red del usuario. Las restricciones de herramientas las fija cada CLI.
    let mut cmd = Command::new("/usr/bin/bwrap");
    cmd.args([
        "--die-with-parent",
        "--unshare-pid",
        "--dev-bind",
        "/",
        "/",
        "--proc",
        "/proc",
        "--chdir",
    ])
    .arg(cwd)
    .arg("--");
    if entry.extension().is_some_and(|s| s == "js") {
        // También funciona con las instalaciones cuyo lanzador usaba /opt/foreman.
        cmd.arg("/usr/bin/node");
    }
    cmd.arg(entry)
        .current_dir(cwd)
        .env("PWD", cwd)
        .env("FH_HOME", home)
        .env("FH_ACP_WORK", work);
    // No heredar secretos de transporte ni el modo anidado del cliente padre.
    for key in [
        "OPENCODE_PASSWORD",
        "OPENCODE_SERVER_PASSWORD",
        "OPENCODE_SERVER_USERNAME",
        "CLAUDECODE",
        "CODEX_THREAD_ID",
        "FH_ACP_CLIENT",
    ] {
        cmd.env_remove(key);
    }
    match client {
        Client::Codex => {
            let mut config = match std::env::var("CODEX_CONFIG") {
                Ok(value) => serde_json::from_str(&value).context("CODEX_CONFIG inválido")?,
                Err(_) => serde_json::json!({}),
            };
            ensure!(config.is_object(), "CODEX_CONFIG inválido");
            config["model"] = model.into();
            cmd.env("CODEX_CONFIG", config.to_string());
            if std::env::var_os("CODEX_PATH").is_none() {
                cmd.env("CODEX_PATH", client.executable());
            }
        }
        Client::Claude => {
            // El adaptador consulta la preferencia antes de aplicar session/new.
            cmd.env("ANTHROPIC_MODEL", model);
            if std::env::var_os("CLAUDE_CODE_EXECUTABLE").is_none() {
                cmd.env("CLAUDE_CODE_EXECUTABLE", client.executable());
            }
        }
    }
    crate::inference::linux::close_descriptors(&mut cmd);
    Ok(cmd)
}

/// Inspecciona solo la instalación ACP; no accede a credenciales ni IPC.
pub(crate) fn checked_adapter(home: &Path, client: Client) -> Result<std::path::PathBuf> {
    #[cfg(target_os = "linux")]
    {
        let runtime = home.join("native");
        let bin = runtime.join("bin");
        let modules = runtime.join("node_modules");
        crate::safe::dir(&bin, false)
            .context("Falta la instalación nativa de ACP o es insegura")?;
        // SAFETY: geteuid no recibe punteros ni modifica memoria.
        let uid = unsafe { libc::geteuid() };
        for dir in [home, &runtime, &bin, &modules] {
            let meta = match dir.symlink_metadata() {
                Err(e) if dir == modules && e.kind() == ErrorKind::NotFound => continue,
                result => result?,
            };
            ensure!(
                meta.is_dir()
                    && meta.uid() == uid
                    && meta.mode() & 0o022 == 0
                    && (dir != runtime || meta.mode() & 0o7777 == 0o700),
                "Directorio de ACP no confiable"
            );
        }
        let entry = bin
            .join(client.adapter())
            .symlink_metadata()
            .context("Falta el adaptador ACP")?;
        ensure!(
            entry.is_file()
                && entry.uid() == uid
                && entry.nlink() == 1
                && entry.mode() & 0o7777 == 0o755,
            "Adaptador ACP no confiable"
        );
        if runtime.join(".foreman").symlink_metadata().is_ok() {
            let script = modules
                .join("@agentclientprotocol")
                .join(client.adapter())
                .join("dist/index.js");
            crate::safe::dir(script.parent().context("Entrada ACP inválida")?, false)?;
            let meta = script
                .symlink_metadata()
                .context("Falta la entrada del adaptador ACP")?;
            ensure!(
                meta.is_file() && meta.uid() == uid && meta.mode() & 0o022 == 0,
                "Entrada del adaptador ACP no confiable"
            );
            return Ok(script);
        }
        Ok(bin.join(client.adapter()))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (home, client);
        anyhow::bail!("Los adaptadores ACP requieren Linux")
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{symlink, PermissionsExt},
    };

    fn mode(path: &Path, bits: u32) -> Result<()> {
        Ok(fs::set_permissions(path, fs::Permissions::from_mode(bits))?)
    }

    #[test]
    fn solo_prepara_adaptadores_confiables() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let runtime = home.join("native");
        let bin = runtime.join("bin");
        let launcher = bin.join("codex-acp");
        fs::create_dir_all(&bin)?;
        fs::write(&launcher, "")?;
        let prepare = || checked_adapter(home, Client::Codex);
        // Modelo · permisos de native, bin y ejecutable → se permite preparar.
        for (root, dir, file, allowed) in [
            (0o700, 0o755, 0o755, true),
            (0o755, 0o755, 0o755, false),
            (0o700, 0o775, 0o755, false),
            (0o700, 0o755, 0o775, false),
            (0o700, 0o755, 0o644, false),
        ] {
            mode(&runtime, root)?;
            mode(&bin, dir)?;
            mode(&launcher, file)?;
            assert_eq!(prepare().is_ok(), allowed, "{root:o}/{dir:o}/{file:o}");
        }
        mode(&launcher, 0o755)?;
        let modules = runtime.join("node_modules");
        symlink(&bin, &modules)?;
        assert!(prepare().is_err());
        fs::remove_file(modules)?;
        fs::rename(&launcher, bin.join("real"))?;
        symlink("real", launcher)?;
        assert!(prepare().is_err());
        Ok(())
    }
}
