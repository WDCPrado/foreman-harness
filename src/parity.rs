//! Paridad de configuración: lo que cambia en un CLI se lleva al otro o se
//! declara propio. Solo compara. Nunca copia permisos ni ejecuta comandos.
use crate::{orchestrator::native::hide_secrets, safe};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{ErrorKind, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
};

// (cliente, nombre) → huella. El nombre coincide entre clientes cuando la pieza es la misma.
type Items = BTreeMap<(String, String), String>;

pub fn command(home: &Path, profile: &Value, args: &[String], input: &Value) -> Result<Value> {
    let file = home.join("parity.json");
    let clients: Vec<&str> = profile["clients"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    // Una sesión que consulta también escribe. El bloqueo evita pisar lo aceptado en otra.
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(home.join("parity.lock"))?;
    // SAFETY: el descriptor sigue abierto hasta el final de la función.
    ensure!(
        unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } == 0,
        "No se pudo bloquear parity.json"
    );
    let now = inventory(home, &clients)?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if args == ["--init"] {
        ensure!(
            !safe::file_exists(&file)?,
            "La paridad ya está activa. Usa fh parity"
        );
        save(&file, &now, &[])?;
        return Ok(json!({"ok":true,"items":now.len(),"pending":[]}));
    }
    ensure!(
        args.is_empty() || args == ["--accept"],
        "Usa fh parity, fh parity --init o fh parity --accept"
    );
    if !safe::file_exists(&file)? {
        ensure!(args.is_empty(), "Actívala primero con fh parity --init");
        return Ok(json!({"ok":true,"active":false,"pending":[]}));
    }
    let state: Value =
        serde_json::from_str(&safe::read(&file)?).context("parity.json está dañado")?;
    let mut base = Items::new();
    for (id, hash) in state["items"]
        .as_object()
        .context("parity.json está dañado")?
    {
        let (client, name) = id.split_once(':').context("parity.json está dañado")?;
        let hash = hash.as_str().context("parity.json está dañado")?;
        base.insert((client.into(), name.into()), hash.into());
    }
    let mut reviewed = state["reviewed"].as_array().cloned().unwrap_or_default();
    let mut open = pending(&base, &now, &clients);
    if args == ["--accept"] {
        let reasons = input["reviewed"]
            .as_object()
            .filter(|map| !map.is_empty())
            .context("Envía {\"reviewed\":{\"<id>\":\"<motivo>\"}}")?;
        for (id, reason) in reasons {
            let mut reason = reason.as_str().unwrap_or("").trim().to_owned();
            ensure!(
                !reason.is_empty() && reason.chars().count() <= 300,
                "Cada id necesita un motivo de hasta 300 caracteres"
            );
            let key = id
                .split_once(':')
                .map(|(client, name)| (client.to_owned(), name.to_owned()))
                .filter(|key| open.contains(key));
            let Some(key) = key else {
                bail!("No está pendiente: {id}");
            };
            open.remove(&key);
            hide_secrets(&mut reason);
            reviewed.push(json!({"id":id,"reason":reason,"date":safe::now()}));
        }
    }
    // Lo pendiente conserva su referencia anterior. El resto pasa a ser la nueva.
    let mut next = now.clone();
    for key in &open {
        match base.get(key) {
            Some(hash) => next.insert(key.clone(), hash.clone()),
            None => next.remove(key),
        };
    }
    if next != base || args == ["--accept"] {
        save(&file, &next, &reviewed)?;
    }
    let rows: Vec<Value> = open
        .iter()
        .map(|key| {
            let change = match (base.contains_key(key), now.contains_key(key)) {
                (false, _) => "added",
                (_, false) => "removed",
                _ => "changed",
            };
            json!({"id":format!("{}:{}", key.0, key.1),"change":change})
        })
        .collect();
    Ok(json!({"ok":rows.is_empty(),"pending":rows}))
}

fn pending(base: &Items, now: &Items, clients: &[&str]) -> BTreeSet<(String, String)> {
    let changed = |key: &(String, String)| base.get(key) != now.get(key);
    base.keys()
        .chain(now.keys())
        .filter(|key| clients.contains(&key.0.as_str()) && changed(key))
        .filter(|key| {
            let kind = key.1.split(':').next().unwrap_or_default();
            // Cada CLI escribe los permisos a su manera. Siempre se revisan.
            if kind == "permission" {
                return clients.len() > 1;
            }
            clients.iter().filter(|c| **c != key.0).any(|client| {
                let other = ((*client).to_owned(), key.1.clone());
                let (mine, theirs) = (now.get(*key), now.get(&other));
                // El formato de estas piezas difiere: basta con haber cambiado las dos
                // o con agregar la que faltaba en este CLI.
                let both = ["agent", "mcp", "hook"].contains(&kind)
                    && mine.is_some()
                    && theirs.is_some()
                    && (changed(&other) || !base.contains_key(*key));
                // Lo que ya era propio de un CLI puede cambiar sin otra revisión.
                let own = base.contains_key(*key) && theirs.is_none() && !base.contains_key(&other);
                mine != theirs && !both && !own
            })
        })
        .cloned()
        .collect()
}

fn save(file: &Path, items: &Items, reviewed: &[Value]) -> Result<()> {
    let items: BTreeMap<String, &String> = items
        .iter()
        .map(|((client, name), hash)| (format!("{client}:{name}"), hash))
        .collect();
    let mut tmp = tempfile::NamedTempFile::new_in(file.parent().context("Ruta inválida")?)?;
    serde_json::to_writer_pretty(&mut tmp, &json!({"items":items,"reviewed":reviewed}))?;
    writeln!(tmp)?;
    tmp.as_file().sync_all()?;
    tmp.persist(file)?;
    Ok(())
}

fn hash(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

// Un archivo ausente está vacío. Uno ilegible detiene la comparación: tratarlo
// como vacío haría pasar toda su configuración por retirada.
fn text(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(None),
        Err(_) => bail!("No se pudo leer {}", path.display()),
    }
}

fn data(path: &Path) -> Result<Value> {
    text(path)?.map_or(Ok(Value::Null), |raw| {
        // Sin el detalle de serde: podría citar contenido privado.
        serde_json::from_str(&raw)
            .map_err(|_| anyhow::anyhow!("JSON inválido en {}", path.display()))
    })
}

fn entries(dir: &Path) -> Result<Vec<PathBuf>> {
    match fs::read_dir(dir) {
        Ok(list) => list.map(|entry| Ok(entry?.path())).collect(),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(Vec::new())
        }
        Err(_) => bail!("No se pudo leer {}", dir.display()),
    }
}

fn files(dir: &Path, extension: &str, depth: usize) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for path in entries(dir)? {
        if path.is_dir() {
            // El límite también corta los enlaces circulares.
            if depth > 0 {
                found.extend(files(&path, extension, depth - 1)?);
            }
        } else if path.extension().is_some_and(|e| e == extension) {
            found.push(path);
        }
    }
    Ok(found)
}

// Un permiso puede llevar una credencial en cualquier argumento. Solo se
// muestra el programa y la huella distingue las reglas.
fn permission(prefix: &str, command: &str, content: &str) -> String {
    let program = command
        .split(|c: char| c.is_whitespace() || c == ':')
        .next()
        .filter(|word| {
            word.len() <= 60
                && word
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._/-*".contains(c))
        })
        .unwrap_or("…");
    format!("permission:{prefix}{program}#{}", &hash(content)[..8])
}

fn inventory(home: &Path, clients: &[&str]) -> Result<Items> {
    let user = safe::home()?;
    let shared = data(&home.join("shared-hooks.json"))?;
    let mut items = Items::new();
    for client in clients {
        // Una pieza puede repetirse en varias carpetas: cuentan todos sus contenidos.
        let mut found: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut add = |name: String, content: &str| {
            found.entry(name).or_default().insert(hash(content));
        };
        if *client == "codex" {
            codex(&user, &shared, &mut add)?;
        } else {
            claude(&user, &shared, &mut add)?;
        }
        for (name, hashes) in found {
            let hashes: Vec<_> = hashes.into_iter().collect();
            items.insert(((*client).to_owned(), name), hashes.join("+"));
        }
    }
    Ok(items)
}

fn folder(user: &Path, var: &str, default: &str) -> PathBuf {
    std::env::var_os(var).map_or_else(|| user.join(default), PathBuf::from)
}

fn claude(user: &Path, shared: &Value, add: &mut impl FnMut(String, &str)) -> Result<()> {
    let dir = folder(user, "CLAUDE_CONFIG_DIR", ".claude");
    if let Some(content) = text(&dir.join("CLAUDE.md"))? {
        add("instructions".into(), &content);
    }
    skills(&dir.join("skills"), add)?;
    for (kind, folder) in [
        ("agent", "agents"),
        ("rule", "rules"),
        ("command", "commands"),
    ] {
        documents(kind, &dir.join(folder), "md", add)?;
    }
    let settings = data(&dir.join("settings.json"))?;
    hooks("claude", &settings, shared, add);
    let permissions = &settings["permissions"];
    for kind in ["allow", "ask", "deny"] {
        for rule in permissions[kind].as_array().into_iter().flatten() {
            let rule = rule.as_str().unwrap_or_default();
            let (tool, command) = rule.split_once('(').unwrap_or((rule, "*"));
            add(
                permission(
                    &format!("{kind}:{tool}:"),
                    command.trim_end_matches(')'),
                    rule,
                ),
                rule,
            );
        }
    }
    for (name, value) in [
        ("permission:defaultMode", &permissions["defaultMode"]),
        (
            "permission:additionalDirectories",
            &permissions["additionalDirectories"],
        ),
        ("permission:autoMode", &settings["autoMode"]),
        ("permission:sandbox", &settings["sandbox"]),
        ("hook:disableAllHooks", &settings["disableAllHooks"]),
    ] {
        if !value.is_null() {
            add(name.into(), &value.to_string());
        }
    }
    for (name, enabled) in settings["enabledPlugins"].as_object().into_iter().flatten() {
        if enabled != false {
            add(format!("plugin:{name}"), "plugin");
        }
    }
    let global = std::env::var_os("CLAUDE_CONFIG_DIR").map_or(user.to_owned(), PathBuf::from);
    let global = data(&global.join(".claude.json"))?;
    for (name, server) in global["mcpServers"].as_object().into_iter().flatten() {
        // Sin env ni cabeceras: ahí van las credenciales y rotan.
        let target = json!([server["url"], server["command"], server["args"]]);
        add(format!("mcp:{name}"), &target.to_string());
    }
    Ok(())
}

fn codex(user: &Path, shared: &Value, add: &mut impl FnMut(String, &str)) -> Result<()> {
    let dir = folder(user, "CODEX_HOME", ".codex");
    let own = text(&dir.join("AGENTS.override.md"))?.filter(|t| !t.trim().is_empty());
    if let Some(content) = own.map_or_else(|| text(&dir.join("AGENTS.md")), |t| Ok(Some(t)))? {
        add("instructions".into(), &content);
    }
    skills(&dir.join("skills"), add)?;
    skills(&user.join(".agents/skills"), add)?;
    documents("agent", &dir.join("agents"), "toml", add)?;
    documents("command", &dir.join("prompts"), "md", add)?;
    hooks("codex", &data(&dir.join("hooks.json"))?, shared, add);
    for path in files(&dir.join("rules"), "rules", 0)? {
        for block in blocks(&text(&path)?.unwrap_or_default()) {
            let command = block
                .split_once("pattern")
                .and_then(|(_, rest)| rest.split('"').nth(1))
                .unwrap_or("…");
            add(permission("rule:", command, &block), &block);
        }
    }
    for (name, content) in config_toml(&text(&dir.join("config.toml"))?.unwrap_or_default()) {
        add(name, &content);
    }
    Ok(())
}

fn skills(dir: &Path, add: &mut impl FnMut(String, &str)) -> Result<()> {
    for path in entries(dir)? {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if !name.starts_with('.') {
            if let Some(content) = text(&path.join("SKILL.md"))? {
                add(format!("skill:{name}"), &content);
            }
        }
    }
    Ok(())
}

fn documents(
    kind: &str,
    dir: &Path,
    extension: &str,
    add: &mut impl FnMut(String, &str),
) -> Result<()> {
    for path in files(dir, extension, 4)? {
        let name = path.strip_prefix(dir)?.with_extension("");
        if let Some(content) = text(&path)? {
            add(format!("{kind}:{}", name.display()), &content);
        }
    }
    Ok(())
}

fn hooks(client: &str, settings: &Value, shared: &Value, add: &mut impl FnMut(String, &str)) {
    for (event, groups) in settings["hooks"].as_object().into_iter().flatten() {
        for group in groups.as_array().into_iter().flatten() {
            for hook in group["hooks"].as_array().into_iter().flatten() {
                let declared = shared.as_object().into_iter().flatten().find(|(_, rule)| {
                    rule[client]["event"] == event.as_str()
                        && hook["command"].is_string()
                        && rule[client]["command"] == hook["command"]
                });
                // El evento y el comando declarados ya los compara doctor. El filtro no.
                match declared {
                    Some((name, _)) => add(format!("hook:{name}"), &group["matcher"].to_string()),
                    None => {
                        let content = json!([event, group["matcher"], hook]).to_string();
                        add(format!("hook:{event}:{}", &hash(&content)[..8]), &content);
                    }
                }
            }
        }
    }
}

// Cada prefix_rule(...) completo, sin contar los paréntesis que van entre comillas.
fn blocks(content: &str) -> Vec<String> {
    let mut rules = Vec::new();
    let source: Vec<&str> = content
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect();
    let source = source.join("\n");
    for part in source.split("prefix_rule").skip(1) {
        let Some(part) = part.trim_start().strip_prefix('(') else {
            continue;
        };
        let (mut depth, mut quote, mut escaped, mut end) = (1, None, false, part.len());
        for (i, c) in part.char_indices() {
            match quote {
                _ if escaped => escaped = false,
                Some(_) if c == '\\' => escaped = true,
                Some(q) if c == q => quote = None,
                Some(_) => {}
                None => match c {
                    '"' | '\'' => quote = Some(c),
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                },
            }
            if depth == 0 {
                end = i;
                break;
            }
        }
        rules.push(part[..end].split_whitespace().collect::<Vec<_>>().join(" "));
    }
    rules
}

// Corchetes y llaves que quedan abiertos, sin contar textos ni comentarios.
fn balance(text: &str) -> i64 {
    let (mut open, mut quote, mut escaped) = (0, None, false);
    for c in text.chars() {
        match quote {
            _ if escaped => escaped = false,
            Some('"') if c == '\\' => escaped = true,
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None => match c {
                '#' => break,
                '"' | '\'' => quote = Some(c),
                '[' | '{' => open += 1,
                ']' | '}' => open -= 1,
                _ => {}
            },
        }
    }
    open
}

// Separa a.b."c.d" en sus partes.
fn segments(key: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut quote = None;
    for c in key.trim().chars() {
        match quote {
            Some(q) if c == q => quote = None,
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '.' => parts.push(String::new()),
            None if c.is_whitespace() => {}
            _ => parts.last_mut().unwrap().push(c),
        }
    }
    parts
}

// ponytail: recorre líneas porque solo necesita huellas de unas pocas claves. No
// interpreta cadenas de varias líneas. Si hace falta, usar un analizador TOML.
fn config_toml(content: &str) -> BTreeMap<String, String> {
    let mut found: BTreeMap<String, String> = BTreeMap::new();
    let mut section = Vec::new();
    let mut last: Option<String> = None;
    let mut open = 0;
    for line in content.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Continuación de una lista que empezó en una línea anterior.
        if open > 0 {
            open += balance(line);
            if let Some(name) = &last {
                found.entry(name.clone()).or_default().push_str(line);
            }
            continue;
        }
        let (path, value) = if line.starts_with('[') {
            let header = line.split(" #").next().unwrap_or(line);
            section = segments(header.trim_matches(['[', ']', ' ']));
            (section.clone(), "")
        } else if let Some((key, value)) = line.split_once('=') {
            open = balance(value);
            let mut path = section.clone();
            path.extend(segments(key));
            (path, value.trim())
        } else {
            continue;
        };
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        let leaf = path.last().copied().unwrap_or_default();
        last = match path.as_slice() {
            // Codex guarda aquí la confianza de cada hook, no su configuración.
            ["hooks", "state", ..] => None,
            ["hooks", ..] => Some("hook:config.toml".into()),
            // La sección completa en una sola línea.
            [root @ ("features" | "mcp_servers")] if !value.is_empty() => {
                Some(format!("permission:{root}"))
            }
            ["features", "hooks"] => Some("hook:features".into()),
            [name @ ("approval_policy"
            | "approvals_reviewer"
            | "sandbox_mode"
            | "sandbox_workspace_write"
            | "permissions"
            | "default_permissions"), ..] => Some(format!("permission:{name}")),
            [root @ ("apps" | "mcp_servers"), name, ..] if leaf.ends_with("approval_mode") => {
                Some(format!("permission:{root}:{name}"))
            }
            ["mcp_servers", name, ..] if line.starts_with('[') => Some(format!("mcp:{name}")),
            ["mcp_servers", name] | ["mcp_servers", name, "url" | "command" | "args"] => {
                Some(format!("mcp:{name}"))
            }
            ["plugins", name] if value.replace(' ', "").contains("enabled=true") => {
                Some(format!("plugin:{name}"))
            }
            ["plugins", name, "enabled"] if value.starts_with("true") => {
                Some(format!("plugin:{name}"))
            }
            _ => None,
        };
        if let Some(name) = &last {
            let entry = found.entry(name.clone()).or_default();
            // Claude solo guarda si el plugin está activo. La huella debe coincidir.
            if name.starts_with("plugin:") {
                *entry = "plugin".into();
                continue;
            }
            // El encabezado suelto solo registra que el servidor existe.
            if !value.is_empty() || !name.starts_with("mcp:") {
                entry.push_str(&format!("{}={value};", path.join("/")));
            }
        }
    }
    found
}
