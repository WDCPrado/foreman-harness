//! Comandos locales del cliente; el despacho conserva permisos y proyecto.
use crate::inference::Client;
use anyhow::Result;
use std::{
    path::Path,
    process::{Command, Stdio},
};

pub(crate) fn hooks(home: &Path) -> Result<String> {
    let report = crate::adapters::check(home)
        .map_err(|_| anyhow::anyhow!("No se pudo completar el diagnóstico estático de hooks"))?;
    let mut lines = vec!["Hooks · Configuración detectada sin ejecutar comandos.".to_owned()];
    for row in report["adapters"].as_array().into_iter().flatten() {
        let client = row["client"].as_str().unwrap_or("");
        if Client::from_name(client).is_err() {
            continue;
        }
        let missing: Vec<_> = row["missing"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str())
            .map(|name| {
                if name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || ":._-".contains(c))
                {
                    name
                } else {
                    "hook pendiente"
                }
            })
            .collect();
        lines.push(if missing.is_empty() {
            format!("{client} · Hooks configurados.")
        } else {
            format!("{client} · Falta configurar {}.", missing.join(", "))
        });
    }
    Ok(lines.join("\n"))
}

pub(crate) fn help(client: &str) -> String {
    format!("Cliente activo · {client}\n\n`/mcp local` muestra los servidores del cliente en tu PC. Usa `/mcp login <nombre>` para iniciar sesión. Los servidores que aporta la interfaz usan la cuenta de esa interfaz.")
}

fn arguments(arg: &str) -> Option<Vec<&str>> {
    if arg == "local" {
        return Some(vec!["mcp", "list"]);
    }
    let name = arg.strip_prefix("login ")?;
    // Un solo argumento, incluso con espacios: nunca opciones ni sintaxis de shell.
    if name.is_empty()
        || name.len() > 256
        || name.trim() != name
        || !name.as_bytes()[0].is_ascii_alphanumeric()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || " .:_-".contains(c))
        || name.split(' ').any(|word| word.starts_with('-'))
    {
        return None;
    }
    Some(vec!["mcp", "login", name])
}

fn plan(client: Client, root: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new("/usr/bin/foot");
    cmd.args(["--hold", "--", client.executable()])
        .args(args)
        .current_dir(root)
        .env("PWD", root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for key in [
        "OPENCODE_PASSWORD",
        "OPENCODE_SERVER_PASSWORD",
        "OPENCODE_SERVER_USERNAME",
        "CLAUDECODE",
        "CODEX_THREAD_ID",
    ] {
        cmd.env_remove(key);
    }
    #[cfg(target_os = "linux")]
    crate::inference::linux::close_descriptors(&mut cmd);
    cmd
}

#[cfg(target_os = "linux")]
fn local_gui() -> bool {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    if ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
        .iter()
        .any(|k| std::env::var_os(k).is_some())
    {
        return false;
    }
    let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") else {
        return false;
    };
    let Some(display) = std::env::var_os("WAYLAND_DISPLAY") else {
        return false;
    };
    let runtime = Path::new(&runtime);
    let display = Path::new(&display);
    if !runtime.is_absolute()
        || display.components().count() != 1
        || !matches!(
            display.components().next(),
            Some(std::path::Component::Normal(_))
        )
    {
        return false;
    }
    // SAFETY: geteuid no recibe punteros.
    let uid = unsafe { libc::geteuid() };
    runtime
        .symlink_metadata()
        .is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o077 == 0)
        && runtime
            .join(display)
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_socket() && m.uid() == uid)
}

#[cfg(not(target_os = "linux"))]
fn local_gui() -> bool {
    false
}

pub(crate) fn launch(client: &str, root: &Path, arg: &str) -> Result<String> {
    let (Ok(kind), Some(args)) = (Client::from_name(client), arguments(arg)) else {
        return Ok(help(client));
    };
    let manual_args: Vec<_> = args
        .iter()
        .map(|s| {
            if s.contains(' ') {
                format!("'{s}'")
            } else {
                s.to_string()
            }
        })
        .collect();
    let manual = format!(
        "En una terminal del proyecto ejecuta `{client} {}`.",
        manual_args.join(" ")
    );
    if !local_gui() {
        return Ok(format!("No se detectó el escritorio del PC. {manual}"));
    }
    // El hilo existe antes de crear el hijo: siempre habrá quien lo recoja.
    let mut cmd = plan(kind, root, &args);
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("mcp-local".into())
        .spawn(move || match cmd.spawn() {
            Ok(mut child) => {
                let _ = sender.send(true);
                let _ = child.wait();
            }
            Err(_) => {
                let _ = sender.send(false);
            }
        })
        .map_err(|_| anyhow::anyhow!("No se pudo preparar el lanzamiento MCP"))?;
    if receiver.recv().unwrap_or(false) {
        Ok(format!("Pedí abrir {client} en una terminal del PC. Comprueba el resultado allí. {manual} Usa esa alternativa solo si no se abrió."))
    } else {
        Ok(format!("No se pudo abrir la terminal local. {manual}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn argumentos_seguros_conservan_un_solo_nombre() {
        // Tabla del contrato: local y nombres simples/compuestos son válidos.
        assert_eq!(arguments("local").unwrap(), ["mcp", "list"]);
        for name in ["demo", "plugin:linear:linear", "claude.ai Nombre"] {
            assert_eq!(
                arguments(&format!("login {name}")).unwrap(),
                ["mcp", "login", name]
            );
        }
        for arg in [
            "",
            "login",
            "login ",
            "login --help",
            "login demo;id",
            "login a\nb",
            "login $(id)",
            "login a --help",
            "login a\tb",
            "login ../x",
            "local x",
        ] {
            assert!(arguments(arg).is_none(), "{arg:?}");
        }
    }
    #[test]
    fn plan_terminal_conserva_proyecto_y_no_usa_shell() {
        for client in [Client::Codex, Client::Claude] {
            let cmd = plan(
                client,
                Path::new("/tmp"),
                &["mcp", "login", "claude.ai Nombre"],
            );
            assert_eq!(cmd.get_program(), "/usr/bin/foot");
            assert_eq!(
                cmd.get_args().collect::<Vec<_>>(),
                [
                    "--hold",
                    "--",
                    client.executable(),
                    "mcp",
                    "login",
                    "claude.ai Nombre"
                ]
            );
            assert_eq!(cmd.get_current_dir(), Some(Path::new("/tmp")));
            assert!(cmd
                .get_envs()
                .any(|(k, v)| k == "OPENCODE_PASSWORD" && v.is_none()));
        }
    }
}
