//! Adaptadores ACP locales. El llamador conserva el socket y controla el proceso.
use anyhow::Result;
use std::{path::Path, process::Command};

#[cfg(target_os = "linux")]
use {
    crate::inference::{linux, Client},
    anyhow::{ensure, Context},
    std::os::unix::fs::{FileTypeExt, MetadataExt},
};

pub(crate) fn command(home: &Path, client: &str, model: &str, socket: &Path) -> Result<Command> {
    #[cfg(target_os = "linux")]
    {
        let client = Client::validated(client, model)?;
        let auth = linux::checked_auth(client)?;
        isolated(home, client, model, socket, &auth)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (home, client, model, socket);
        anyhow::bail!("Los adaptadores ACP aislados requieren Linux")
    }
}

#[cfg(target_os = "linux")]
fn codex_config(model: &str) -> String {
    // Con "never", Codex rechaza incluso MCP sin una autorización por servidor.
    // session/new solo admite command, args y env para un servidor stdio.
    serde_json::json!({
        "model": model,
        "sandbox_mode": "read-only",
        "approval_policy": "never",
        "mcp_servers": {
            "foreman": {
                "command": "/usr/bin/socat",
                "args": ["STDIO", "UNIX-CONNECT:/run/foreman.sock"],
                "default_tools_approval_mode": "approve"
            }
        },
        "web_search": "disabled",
        "features": {
            "shell_tool": false,
            "shell_snapshot": false,
            "unified_exec": false,
            "unified_exec_tty": false,
            "code_mode": false,
            "code_mode_host": false,
            "incremental_tools": false,
            "view_image": false,
            "image_generation": false,
            "browser_use": false,
            "browser_use_external": false,
            "browser_use_full_cdp_access": false,
            "browser_annotation_api": false,
            "in_app_browser": false,
            "computer_use": false,
            "standalone_web_search": false,
            "apps": false,
            "plugins": false,
            "remote_plugin": false,
            "hooks": true,
            "multi_agent": true
        }
    })
    .to_string()
}

#[cfg(target_os = "linux")]
fn isolated(
    home: &Path,
    client: Client,
    model: &str,
    socket: &Path,
    auth: &Path,
) -> Result<Command> {
    use std::io::ErrorKind;
    let (adapter, guide_name) = match client {
        Client::Codex => ("codex-acp", "/work/AGENTS.md"),
        Client::Claude => ("claude-agent-acp", "/work/CLAUDE.md"),
    };
    for path in ["/usr", "/usr/bin/node", "/usr/bin/socat"] {
        linux::trusted_system(Path::new(path))?;
    }
    let runtime = home.join("native");
    let bin = runtime.join("bin");
    let modules = runtime.join("node_modules");
    let ipc = socket.parent().context("Ruta MCP inválida")?;
    crate::safe::dir(&bin, false).context("Falta la instalación nativa de ACP o es insegura")?;
    crate::safe::dir(ipc, false)?;
    // SAFETY: geteuid no recibe punteros ni modifica memoria.
    let uid = unsafe { libc::geteuid() };
    for dir in [home, &runtime, &bin, &modules, ipc] {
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
        .join(adapter)
        .symlink_metadata()
        .context("Falta el adaptador ACP")?;
    ensure!(
        entry.is_file()
            && entry.uid() == uid
            && entry.nlink() == 1
            && entry.mode() & 0o7777 == 0o755,
        "Adaptador ACP no confiable"
    );
    let endpoint = socket.symlink_metadata()?;
    ensure!(
        endpoint.file_type().is_socket() && endpoint.uid() == uid,
        "Socket MCP inválido"
    );

    let mut cmd = Command::new("/usr/bin/bwrap");
    linux::restrict_child(&mut cmd);
    cmd.env_clear()
        .current_dir("/")
        .args([
            "--unshare-all",
            "--share-net",
            "--die-with-parent",
            "--new-session",
        ])
        .args(["--cap-drop", "ALL", "--clearenv"])
        .args(["--ro-bind", "/usr", "/usr"])
        .args(["--symlink", "usr/lib", "/lib"])
        .args(["--symlink", "usr/lib", "/lib64"])
        .args(["--symlink", "usr/bin", "/bin"])
        .args(["--proc", "/proc", "--dev", "/dev"])
        .args(["--size", "67108864", "--tmpfs", "/tmp"])
        .args(["--size", "67108864", "--tmpfs", "/home"])
        .args(["--dir", linux::HOME, "--dir", "/work", "--chdir", "/work"])
        .args(["--setenv", "HOME", linux::HOME])
        .args(["--setenv", "PATH", "/usr/bin"])
        .args(["--setenv", "TMPDIR", "/tmp"])
        .args(["--setenv", "LANG", "C.UTF-8"]);
    for path in linux::NETWORK_FILES {
        cmd.args(["--ro-bind", path, path]);
    }
    cmd.arg("--ro-bind")
        .arg(runtime)
        .arg("/opt/foreman")
        .arg("--ro-bind")
        .arg(socket)
        .arg("/run/foreman.sock")
        .arg("--ro-bind")
        .arg(auth)
        .arg(Path::new(linux::HOME).join(client.credentials()));
    let guide = socket.with_file_name("guide.md");
    match guide.symlink_metadata() {
        Ok(meta) => {
            ensure!(
                meta.is_file()
                    && meta.uid() == uid
                    && meta.nlink() == 1
                    && meta.mode() & 0o7777 == 0o600,
                "Guía de dominio insegura"
            );
            cmd.arg("--ro-bind").arg(guide).arg(guide_name);
        }
        Err(e) if e.kind() == ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    match client {
        Client::Codex => {
            cmd.args(["--setenv", "CODEX_HOME", "/home/inference/.codex"])
                .args(["--setenv", "CODEX_PATH", client.executable()])
                .args(["--setenv", "CODEX_CONFIG"])
                .arg(codex_config(model));
        }
        Client::Claude => {
            cmd.args(["--setenv", "CLAUDE_CONFIG_DIR", "/home/inference/.claude"])
                .args(["--setenv", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"])
                .args(["--setenv", "DISABLE_AUTOUPDATER", "1"])
                .args(["--setenv", "CLAUDE_CODE_EXECUTABLE", client.executable()])
                .args(["--setenv", "ANTHROPIC_MODEL", model]);
        }
    }
    cmd.arg("--")
        .arg(Path::new("/opt/foreman/bin").join(adapter));
    Ok(cmd)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{
        fs,
        io::Read,
        os::unix::{
            fs::{symlink, PermissionsExt},
            net::UnixListener,
        },
    };

    fn mode(path: &Path, bits: u32) -> Result<()> {
        Ok(fs::set_permissions(path, fs::Permissions::from_mode(bits))?)
    }

    #[test]
    fn solo_prepara_adaptadores_confiables_y_un_socket_real() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let runtime = home.join("native");
        let bin = runtime.join("bin");
        let launcher = bin.join("codex-acp");
        fs::create_dir_all(&bin)?;
        fs::write(&launcher, "")?;
        let socket = home.join("mcp.sock");
        let _listener = UnixListener::bind(&socket)?;
        let auth = home.join("auth");
        fs::write(&auth, "{}")?;
        mode(&auth, 0o600)?;
        let prepare = || isolated(home, Client::Codex, "gpt-6-luna", &socket, &auth);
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
        assert!(isolated(home, Client::Codex, "gpt-6-luna", &auth, &auth).is_err());
        let modules = runtime.join("node_modules");
        symlink(&bin, &modules)?;
        assert!(prepare().is_err());
        fs::remove_file(modules)?;
        let guide = home.join("guide.md");
        symlink(&auth, &guide)?;
        assert!(prepare().is_err());
        fs::remove_file(guide)?;
        fs::rename(&launcher, bin.join("real"))?;
        symlink("real", launcher)?;
        assert!(prepare().is_err());
        Ok(())
    }

    #[test]
    fn cada_cliente_solo_ve_su_credencial_y_su_guia_y_alcanza_mcp_por_socat() -> Result<()> {
        for (client, model, name) in [
            (Client::Codex, "gpt-6-luna", "codex-acp"),
            (Client::Claude, "sonnet", "claude-agent-acp"),
        ] {
            let temp = tempfile::tempdir()?;
            let home = temp.path();
            let runtime = home.join("native");
            let bin = runtime.join("bin");
            fs::create_dir_all(&bin)?;
            mode(&runtime, 0o700)?;
            let launcher = bin.join(name);
            fs::write(&launcher, PROBE)?;
            mode(&launcher, 0o755)?;
            let socket = home.join("mcp.sock");
            let listener = UnixListener::bind(&socket)?;
            listener.set_nonblocking(true)?;
            let auth = home.join("auth");
            fs::write(&auth, "ficticia")?;
            mode(&auth, 0o600)?;
            for guide in [false, true] {
                if guide {
                    let path = home.join("guide.md");
                    fs::write(&path, "dominio")?;
                    mode(&path, 0o600)?;
                }
                let mut cmd = isolated(home, client, model, &socket, &auth)?;
                let out = cmd.output()?;
                assert!(
                    out.status.success(),
                    "{}",
                    String::from_utf8_lossy(&out.stderr)
                );
                assert_eq!(out.stdout, if guide { b"1\n" } else { b"0\n" });
                let mut data = String::new();
                listener.accept()?.0.read_to_string(&mut data)?;
                assert_eq!(data, name);
            }
        }
        Ok(())
    }

    const PROBE: &str = r#"#!/usr/bin/python3
import json, os, shutil, subprocess
from pathlib import Path
env, home, entry = os.environ, Path.home(), Path(__file__)
assert Path.cwd() == Path('/work') and sorted(Path('/home').iterdir()) == [home]
assert not {'FH_HOME', 'OPENAI_API_KEY', 'ANTHROPIC_API_KEY', 'LD_LIBRARY_PATH'} & env.keys()
assert entry.parent == Path('/opt/foreman/bin')
if entry.name == 'codex-acp':
    auth, guide = home/'.codex/auth.json', Path('AGENTS.md')
    assert env['CODEX_PATH'] == '/usr/lib/openai-codex/bin/codex'
    cfg = json.loads(env['CODEX_CONFIG'])
    assert cfg['model'] == 'gpt-6-luna' and cfg['approval_policy'] == 'never'
    assert cfg['web_search'] == 'disabled' and cfg['sandbox_mode'] == 'read-only'
    assert list(cfg['mcp_servers']) == ['foreman']
    server = cfg['mcp_servers']['foreman']
    assert server['default_tools_approval_mode'] == 'approve'
    assert server['command'] == '/usr/bin/socat'
    assert server['args'] == ['STDIO', 'UNIX-CONNECT:/run/foreman.sock']
    for key in ['shell_tool', 'unified_exec', 'code_mode', 'view_image', 'apps', 'browser_use']:
        assert cfg['features'][key] is False
    for key in ['multi_agent', 'hooks']:
        assert cfg['features'].get(key, True) is True
else:
    auth, guide = home/'.claude/.credentials.json', Path('CLAUDE.md')
    assert env['CLAUDE_CODE_EXECUTABLE'] == '/usr/lib/claude-code/claude'
    assert env['ANTHROPIC_MODEL'] == 'sonnet'
assert list(home.glob('.*/*')) == [auth] and auth.read_text() == 'ficticia'
assert sorted(Path('.').iterdir()) == ([guide] if guide.exists() else [])
if guide.exists():
    assert guide.read_text() == 'dominio'
for path in [auth, entry] + ([guide] if guide.exists() else []):
    assert os.statvfs(path).f_flag & os.ST_RDONLY
assert shutil.which('socat') == '/usr/bin/socat'
subprocess.run(['node', '--version'], stdout=subprocess.DEVNULL, check=True)
subprocess.run(['socat', 'STDIO', 'UNIX-CONNECT:/run/foreman.sock'],
               input=entry.name.encode(), check=True, timeout=3)
print(int(guide.exists()))
"#;
}
