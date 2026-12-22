//! Solo metadatos públicos del selector. No arranca clientes ni abre credenciales.
use super::{column, ROUTES};
use crate::safe;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs::{self, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

pub(crate) struct Choice {
    pub client: String,
    pub id: String,
    pub name: String,
    pub alias: Option<String>,
    pub efforts: Vec<String>,
}

impl Choice {
    pub fn key(&self) -> String {
        format!("{}:{}", self.client, self.id)
    }

    pub fn matches(&self, model: &str) -> bool {
        self.id == model || self.alias.as_deref() == Some(model)
    }
}

fn catalog_file(home: &Path, client: &str) -> Option<PathBuf> {
    match client {
        "codex" => Some(home.join(".codex/models_cache.json")),
        "claude" => {
            let dir = home.join(".claude/cache/model-catalog");
            safe::dir(&dir, false).ok()?;
            // Claude conserva catálogos antiguos y ficheros de insignias aparte.
            fs::read_dir(dir)
                .ok()?
                .flatten()
                .filter_map(|entry| {
                    let path = entry.path();
                    if !entry.file_name().to_str()?.ends_with("-cc.json") {
                        return None;
                    }
                    let meta = path.symlink_metadata().ok()?;
                    meta.is_file().then_some((meta.modified().ok()?, path))
                })
                .max()
                .map(|(_, path)| path)
        }
        _ => None,
    }
}

fn read_catalog(home: &Path, client: &str) -> Option<Value> {
    const LIMIT: u64 = 8 * 1024 * 1024;
    let path = catalog_file(home, client)?;
    safe::dir(path.parent()?, false).ok()?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let m = file.metadata().ok()?;
    if !m.is_file()
        || m.nlink() != 1
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o022 != 0
        || m.len() > LIMIT
    {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > LIMIT {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

pub(crate) fn valid_id(id: &str) -> bool {
    id.len() <= 96
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

// El catálogo del proveedor también puede contener opciones que su adaptador
// ACP todavía no reconoce. La sesión abierta tiene la última palabra.
pub(crate) fn effort_levels(items: &Value, key: &str) -> Vec<String> {
    let mut levels = Vec::new();
    for id in items
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item[key].as_str())
    {
        if matches!(
            id,
            "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra"
        ) && !levels.iter().any(|v| v == id)
        {
            levels.push(id.to_owned());
        }
    }
    levels
}

fn parse(client: &str, data: &Value) -> Option<Vec<Choice>> {
    let config = &data["catalog"]["config"];
    let rows = match client {
        "codex" => data["models"].as_array()?,
        "claude" => config["models"].as_array()?,
        _ => return None,
    };
    let mut seen = BTreeSet::new();
    let mut choices = Vec::new();
    for row in rows {
        let (id, label) = match client {
            "codex" if row["visibility"] == "list" => (&row["slug"], &row["display_name"]),
            "claude" if matches!(row["section"].as_str(), Some("main" | "overflow")) => {
                (&row["id"], &row["name"])
            }
            _ => continue,
        };
        let Some(id) = id.as_str().filter(|id| valid_id(id)) else {
            continue;
        };
        if !seen.insert(id) {
            continue;
        }
        let label = label
            .as_str()
            .map(str::trim)
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 96
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b" ._-()".contains(&b))
            })
            .unwrap_or(id);
        let mut name = label.to_owned();
        let mut alias = None;
        if client == "claude" {
            if !label.to_ascii_lowercase().starts_with("claude") {
                name = format!("Claude {label}");
            }
            alias = config["provider_alias_targets"]
                .as_object()
                .and_then(|aliases| {
                    aliases
                        .iter()
                        .find(|(a, t)| valid_id(a) && t["default"] == id)
                        .map(|(a, _)| a.clone())
                });
        }
        let (levels, key) = if client == "codex" {
            (&row["supported_reasoning_levels"], "effort")
        } else {
            (&row["thinking"]["effort_options"], "id")
        };
        let efforts = if row["supports_reasoning_effort_updates"] == false {
            vec![]
        } else {
            effort_levels(levels, key)
        };
        choices.push(Choice {
            client: client.into(),
            id: id.into(),
            name,
            alias,
            efforts,
        });
    }
    Some(choices)
}

pub(crate) fn choices(client: &str) -> Vec<Choice> {
    if let Some(list) = safe::home()
        .ok()
        .and_then(|home| read_catalog(&home, client))
        .and_then(|data| parse(client, &data))
    {
        return list;
    }
    // Primera ejecución sin caché: las rutas de Foreman ya conocidas, sin duplicados.
    let Ok(col) = column(client) else {
        return Vec::new();
    };
    let mut seen = BTreeSet::new();
    ROUTES
        .iter()
        .map(|(_, row)| row[col])
        .filter(|id| seen.insert(*id))
        .map(|id| {
            let name = if client == "claude" {
                format!("Claude {}{}", id[..1].to_uppercase(), &id[1..])
            } else {
                id.to_owned()
            };
            Choice {
                client: client.into(),
                id: id.into(),
                name,
                alias: None,
                efforts: vec![],
            }
        })
        .collect()
}
