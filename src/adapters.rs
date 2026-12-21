//! Diagnóstico estático: nunca ejecuta comandos ni devuelve configuraciones.
use crate::inference::Client;
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::{
    fs::OpenOptions,
    io::Read,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
};

pub fn check(home: &Path) -> Result<Value> {
    let profile = crate::private::load_profile(home)
        .map_err(|_| anyhow::anyhow!("No se pudo leer el perfil para diagnosticar adaptaciones"))?;
    let user_home = std::env::var_os("HOME").context("Falta HOME")?;
    let native = crate::orchestrator::native::enabled(home);
    let manifest = home.join("shared-hooks.json");
    // Un error del manifiesto debe quedar registrado sin impedir el resto
    // de comprobaciones ni la renovación del informe semanal.
    let rules = match crate::safe::file_exists(&manifest) {
        Ok(false) => Some(json!({})),
        Ok(true) => config(&manifest),
        Err(_) => None,
    };
    let rules = rules
        .as_ref()
        .and_then(Value::as_object)
        .filter(|map| map.keys().all(|id| crate::model_route::valid_id(id)));
    let mut rows = Vec::new();
    for client in profile["clients"]
        .as_array()
        .context("Perfil sin clientes")?
    {
        let client = client.as_str().context("Cliente inválido")?;
        let kind = Client::from_name(client)?;
        let (var, dir, file) = match kind {
            Client::Codex => ("CODEX_HOME", ".codex", "hooks.json"),
            Client::Claude => ("CLAUDE_CONFIG_DIR", ".claude", "settings.json"),
        };
        let path = std::env::var_os(var)
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| Path::new(&user_home).join(dir))
            .join(file);
        let settings = config(&path)
            .filter(|v| v["disableAllHooks"] != true)
            .unwrap_or_default();
        let mut missing = Vec::new();
        if !commands(&settings, "UserPromptSubmit").any(|s| hook(s, kind, Path::new(&user_home))) {
            missing.push("hook".to_owned());
        }
        if rules.is_none() {
            missing.push("shared-hooks.json".to_owned());
        }
        for (name, rule) in rules.into_iter().flatten() {
            let spec = &rule[client];
            let registered = spec["event"]
                .as_str()
                .zip(spec["command"].as_str())
                .is_some_and(|(event, cmd)| {
                    !event.is_empty()
                        && !cmd.trim().is_empty()
                        && commands(&settings, event).any(|c| c == cmd)
                });
            if !registered {
                missing.push(format!("hook:{name}"));
            }
        }
        if native && crate::native_runtime::checked_adapter(home, kind).is_err() {
            missing.push("adapter".to_owned());
        }
        rows.push(json!({"client":client,"missing":missing}));
    }
    Ok(
        json!({"ok":rows.iter().all(|r| r["missing"].as_array().unwrap().is_empty()),"adapters":rows}),
    )
}

fn commands<'a>(config: &'a Value, event: &str) -> impl Iterator<Item = &'a str> {
    config["hooks"][event]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
        .filter(|hook| hook["type"] == "command")
        .filter_map(|hook| hook["command"].as_str())
}

fn hook(command: &str, client: Client, home: &Path) -> bool {
    let Some(words) = words(command, home) else {
        return false;
    };
    let mut args = words.as_slice();
    if args.first().is_some_and(|s| s == "FLUJO_HARNESS=codex") {
        if !matches!(client, Client::Codex) {
            return false;
        }
        args = &args[1..];
    }
    if args
        .first()
        .is_some_and(|s| executable(s, "flujo-log", home))
    {
        if args.len() < 4 || args[1..4] != ["hook", "foreman", "--"] {
            return false;
        }
        args = &args[4..];
    }
    let expected = if matches!(client, Client::Codex) {
        3
    } else {
        2
    };
    args.len() == expected
        && executable(&args[0], "fh", home)
        && args[1] == "hook"
        && (!matches!(client, Client::Codex) || args[2] == "--codex")
}

fn config(path: &Path) -> Option<Value> {
    const LIMIT: u64 = 1024 * 1024;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > LIMIT {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

fn executable(word: &str, name: &str, _home: &Path) -> bool {
    let valid = |path: &Path| {
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if word == name {
        return std::env::var_os("PATH")
            .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| valid(&dir.join(name))));
    }
    let path = Path::new(word);
    path.is_absolute() && path.file_name().is_some_and(|f| f == name) && valid(path)
}

// Tokenización limitada a invocaciones simples; rechaza sintaxis de shell
// compuesta en vez de confundir texto citado con un hook ejecutable.
fn words(command: &str, home: &Path) -> Option<Vec<String>> {
    let mut result = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut started = false;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        if matches!(
            c,
            ';' | '|' | '&' | '`' | '(' | ')' | '<' | '>' | '\n' | '\r' | '\\'
        ) {
            return None;
        }
        if c == '$' && quote != Some('\'') {
            if chars.peek() == Some(&'{') {
                for expected in "{HOME}".chars() {
                    if chars.next() != Some(expected) {
                        return None;
                    }
                }
            } else {
                for expected in "HOME".chars() {
                    if chars.next() != Some(expected) {
                        return None;
                    }
                }
                if chars
                    .peek()
                    .is_some_and(|c| c.is_alphanumeric() || *c == '_')
                {
                    return None;
                }
            }
            word.push_str(home.to_str()?);
            started = true;
        } else if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                word.push(c);
            }
        } else if c == '\'' || c == '"' {
            quote = Some(c);
            started = true;
        } else if c.is_whitespace() {
            if started {
                result.push(std::mem::take(&mut word));
                started = false;
            }
        } else {
            word.push(c);
            started = true;
        }
    }
    if quote.is_some() {
        return None;
    }
    if started {
        result.push(word);
    }
    Some(result)
}
