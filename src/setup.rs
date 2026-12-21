use crate::{brain, domains, obsidian, private, profile, safe, skills};
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};
fn check(id: &str, task: impl FnOnce() -> Result<Value>) -> Value {
    match task() {
        Ok(mut v) => {
            if !v.is_object() {
                v = json!({});
            }
            if v.get("status").is_none() {
                v["status"] = json!("ok");
            }
            v["id"] = json!(id);
            v
        }
        Err(e) => json!({"id":id,"status":"failed","message":e.to_string()}),
    }
}
fn runtime() -> Result<Value> {
    if !cfg!(target_os = "linux") {
        bail!("Foreman requiere Linux");
    }
    Ok(json!({"platform":"linux"}))
}
fn command(plan: bool) -> Result<Value> {
    let install = private::install(false)?;
    let target = PathBuf::from(install["target"].as_str().unwrap_or(""));
    if install["linked"] != true {
        return Ok(
            json!({"status":if plan {"pending"}else{"failed"},"target":target,"message":"Falta instalar fh"}),
        );
    }
    if fs::metadata(&target)?.permissions().mode() & 0o111 == 0 {
        bail!("El comando fh no es ejecutable");
    }
    let found = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|p| !p.as_os_str().is_empty())
        .map(|dir| dir.join("fh"))
        .find(|p| {
            fs::metadata(p)
                .map(|s| s.is_file() && s.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
        });
    if found.and_then(|p| fs::canonicalize(p).ok())
        != Some(fs::canonicalize(std::env::current_exe()?)?)
    {
        return Ok(
            json!({"status":"warning","target":target,"message":format!("Añade ~/.local/bin al inicio de PATH. Puedes usar {}",target.display())}),
        );
    }
    Ok(json!({"target":target}))
}
fn clients(home: &Path, p: &Value, plan: bool) -> Result<Value> {
    let entry = private::entry();
    let present = skills::create(home, &entry, false)?["present"] == true;
    let selected = p["clients"].as_array().unwrap();
    if selected.is_empty() && present {
        return Ok(json!({"status":"skipped"}));
    }
    let links = if selected.is_empty() {
        json!([])
    } else {
        skills::link(home, entry["name"].as_str().unwrap(), &p["clients"], false)?["links"].clone()
    };
    let missing = links
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| v["created"] == true)
        .map(|v| v["client"].clone())
        .collect::<Vec<_>>();
    if !missing.is_empty() || !present {
        return Ok(
            json!({"status":if plan {"pending"}else{"failed"},"missing":missing,"message":"Falta la skill de Foreman o alguno de sus enlaces"}),
        );
    }
    Ok(json!({"linked":p["clients"]}))
}
fn memory(home: &Path, p: &Value, plan: bool) -> Result<Value> {
    if p.get("brainPath").is_some() {
        return private::memory(home, p);
    }
    let dir = home.join("brain");
    if plan && !dir.exists() {
        return Ok(json!({"status":"pending","dir":dir}));
    }
    let init = brain::init(&dir, false)?;
    if init["missing"]
        .as_array()
        .map(|a| !a.is_empty())
        .unwrap_or(false)
    {
        return Ok(
            json!({"status":if plan {"pending"}else{"failed"},"missing":init["missing"],"message":"Faltan índices o enlaces de la memoria local"}),
        );
    }
    let result = brain::check(&dir)?;
    if result["ok"] != true {
        return Ok(json!({"status":"warning","issues":result["issues"]}));
    }
    private::memory(home, p)
}
fn inspect(home: &Path, p: &Value, current: &Value, plan: bool) -> Vec<Value> {
    vec![
        check("runtime", runtime),
        check("command", || command(plan)),
        check("brain", || memory(home, p, plan)),
        check("clients", || clients(home, p, plan)),
        json!({"id":"profile","status":if p==current {"ok"}else{"pending"}}),
        check("obsidian", || {
            if plan {
                Ok(
                    json!({"mode":p["obsidian"],"status":if p["obsidian"]=="none" {"skipped"}else{"pending"}}),
                )
            } else {
                obsidian::run(
                    p["obsidian"].as_str().unwrap(),
                    &private::vault(home, p)?,
                    false,
                )
            }
        }),
    ]
}
fn incomplete(status: &str, message: &str) -> Vec<Value> {
    vec![
        check("runtime", runtime),
        check("command", || command(status == "pending")),
        json!({"id":"profile","status":status,"message":message}),
        json!({"id":"brain","status":"skipped"}),
        json!({"id":"clients","status":"skipped"}),
        json!({"id":"obsidian","status":"skipped"}),
    ]
}
fn report(home: &Path, p: &Value, checks: Vec<Value>) -> Value {
    json!({"home":home,"configured":checks.iter().all(|s|s["status"]!="failed"),"checks":checks,"steps":p["steps"].as_array().unwrap().len(),"kind":p["kind"],"clients":p["clients"],"brain":{"index":private::vault(home,p).ok().map(|v|v.join("MEMORY.md")),"external":p.get("brainPath").is_some()}})
}
pub fn doctor(home: &Path) -> Result<Value> {
    let p = match private::load_profile(home) {
        Ok(p) => p,
        Err(e) => {
            return Ok(
                json!({"home":home,"configured":false,"checks":incomplete("failed",&e.to_string())}),
            )
        }
    };
    let mut checks = inspect(home, &p, &p, false);
    checks.push(check("domains", || domains::check(home)));
    let mut result = report(home, &p, checks);
    result["adapters"] = crate::adapters::check(home)?["adapters"].take();
    Ok(result)
}
fn record(home: &Path, id: &str, status: &Value) -> Result<()> {
    let path = home.join("setup.jsonl");
    if fs::symlink_metadata(&path).is_ok() {
        safe::read(&path)?;
    }
    let mut f = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let m = f.metadata()?;
    if !m.is_file() || m.nlink() != 1 {
        bail!("Ruta privada insegura");
    }
    writeln!(f, "{}", json!({"date":safe::now(),"id":id,"status":status}))?;
    Ok(())
}
fn apply(
    home: &Path,
    checks: &mut Vec<Value>,
    id: &str,
    task: impl FnOnce() -> Result<Value>,
) -> Result<()> {
    let r = check(id, task);
    record(home, id, &r["status"])?;
    let failed = r["status"] == "failed";
    let message = r["message"]
        .as_str()
        .unwrap_or("Revisa el paso")
        .to_string();
    checks.push(r);
    if failed {
        bail!("{}", json!({"error":message,"checks":checks}));
    }
    Ok(())
}
pub fn run(home: &Path, args: &[String], input: &Value) -> Result<Value> {
    if args == ["--next"] {
        return profile::next_question(input.get("answers").unwrap_or(&json!([])));
    }
    let (mut plan, mut edit, mut json_input, mut mode) = (false, false, false, None);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--plan" => plan = true,
            "--edit" => edit = true,
            "--json" => json_input = true,
            "--obsidian" => {
                i += 1;
                let m = args
                    .get(i)
                    .filter(|v| ["none", "existing", "install"].contains(&v.as_str()))
                    .ok_or_else(|| anyhow::anyhow!("Obsidian: elige none, existing o install."))?;
                mode = Some(m.clone());
            }
            a => bail!("Opción de setup inválida: {a}"),
        }
        i += 1;
    }
    private::storage(false)?;
    let current = if fs::symlink_metadata(home.join("profile.json")).is_ok() {
        private::load_profile(home)?
    } else {
        Value::Null
    };
    if mode.is_some() && (current.is_null() || edit || json_input) {
        bail!("Usa --obsidian solo para cambiar la opción de un perfil ya guardado");
    }
    let requested = if json_input {
        profile::normalize(input)?
    } else if current.is_null() || edit {
        if plan {
            return Ok(
                json!({"interview":true,"plan":incomplete("pending","Falta completar la entrevista")}),
            );
        }
        runtime()?;
        private::storage(true)?;
        profile::interview(home)?
    } else {
        current.clone()
    };
    if !current.is_null() && !edit && current != requested {
        bail!("Ya existe otro perfil. Usa setup --edit para cambiarlo");
    }
    let mut p = requested;
    if let Some(mode) = mode {
        p["obsidian"] = json!(mode);
        p = profile::normalize(&p)?;
    }
    let before = inspect(home, &p, &current, true);
    if plan {
        return Ok(json!({"plan":before}));
    }
    if let Some(f) = before.iter().find(|s| s["status"] == "failed") {
        bail!(
            "{}: {}",
            f["id"].as_str().unwrap_or(""),
            f["message"].as_str().unwrap_or("")
        );
    }
    private::storage(true)?;
    let mut checks = Vec::new();
    apply(home, &mut checks, "runtime", runtime)?;
    apply(home, &mut checks, "command", || {
        private::install(true)?;
        command(false)
    })?;
    apply(home, &mut checks, "brain", || {
        if p.get("brainPath").is_none() {
            brain::init(&home.join("brain"), true)?;
        }
        memory(home, &p, false)
    })?;
    apply(home, &mut checks, "clients", || {
        let e = private::entry();
        skills::create(home, &e, true)?;
        if !p["clients"].as_array().unwrap().is_empty() {
            skills::link(home, e["name"].as_str().unwrap(), &p["clients"], true)?;
        }
        clients(home, &p, false)
    })?;
    apply(home, &mut checks, "profile", || {
        if p != current {
            private::save_profile(home, &p, !current.is_null())?;
        }
        if p != private::load_profile(home)? {
            bail!("El perfil guardado no coincide");
        }
        Ok(json!({}))
    })?;
    apply(home, &mut checks, "obsidian", || {
        obsidian::run(
            p["obsidian"].as_str().unwrap(),
            &private::vault(home, &p)?,
            true,
        )
    })?;
    Ok(report(home, &p, checks))
}
