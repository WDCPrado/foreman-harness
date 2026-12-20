use anyhow::{bail, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs::OpenOptions, io::Read, os::unix::fs::OpenOptionsExt, path::Path};

pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS templates(name TEXT PRIMARY KEY, steps TEXT NOT NULL)",
    )?;
    Ok(())
}
pub fn list(db: &Connection) -> Result<Value> {
    let mut statement = db.prepare("SELECT name FROM templates ORDER BY name")?;
    let names = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(json!(names))
}
pub fn get(db: &Connection, name: &str) -> Result<Value> {
    let data: Option<String> = db
        .query_row("SELECT steps FROM templates WHERE name=?", [name], |row| {
            row.get(0)
        })
        .optional()?;
    match data {
        Some(data) => Ok(serde_json::from_str(&data)?),
        None => bail!("No existe esa plantilla"),
    }
}
pub fn add(db: &mut Connection, profile: &Value, input: &Value) -> Result<Value> {
    let name = input["name"].as_str().unwrap_or("");
    if !regex::Regex::new(r"^[a-z0-9]+(-[a-z0-9]+)*$")?.is_match(name) || !input["steps"].is_array()
    {
        bail!("Indica nombre y etapas");
    }
    let mut source = Vec::new();
    for item in input["steps"].as_array().unwrap() {
        source.push(if let Some(id) = item.as_str() {
            profile["steps"]
                .as_array()
                .and_then(|steps| steps.iter().find(|s| s["id"] == id))
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("Etapa ausente del perfil"))?
        } else {
            item.clone()
        });
    }
    let steps = crate::profile::normalize_steps(&json!(source))?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let existing: Option<String> = tx
        .query_row("SELECT steps FROM templates WHERE name=?", [name], |row| {
            row.get(0)
        })
        .optional()?;
    if let Some(data) = existing {
        // JSON object ordering is not meaningful across the Node/Rust migration.
        if serde_json::from_str::<Value>(&data)? != steps {
            bail!("Ya existe otra plantilla con ese nombre");
        }
    } else {
        tx.execute(
            "INSERT INTO templates VALUES (?,?)",
            params![name, serde_json::to_string(&steps)?],
        )?;
    }
    tx.commit()?;
    Ok(json!({"name":name,"steps":steps}))
}

pub fn artifact(root: &Path, file: &Path, extensions: &Value) -> Result<Value> {
    let path = std::fs::canonicalize(file)?;
    let extension = path
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or("")
        .to_lowercase();
    if path == root
        || !path.starts_with(root)
        || !extensions
            .as_array()
            .is_some_and(|v| v.iter().any(|x| x == &extension))
    {
        bail!("Formato o ubicación del entregable incorrectos");
    }
    let mut fd = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)?;
    let before = fd.metadata()?;
    if before.len() == 0 || !before.is_file() {
        bail!("El entregable debe ser un archivo no vacío");
    }
    let mut hash = Sha256::new();
    let mut remaining = before.len();
    let mut buffer = [0u8; 65536];
    while remaining > 0 {
        let limit = remaining.min(buffer.len() as u64) as usize;
        let n = fd.read(&mut buffer[..limit])?;
        if n == 0 {
            bail!("Lectura incompleta");
        }
        hash.update(&buffer[..n]);
        remaining -= n as u64;
    }
    let after = fd.metadata()?;
    if before.len() != after.len() || before.modified()? != after.modified()? {
        bail!("El entregable cambió durante la lectura");
    }
    Ok(json!({"extension":extension,"size":before.len(),"sha256":format!("{:x}",hash.finalize())}))
}
