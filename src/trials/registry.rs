//! Un archivo privado por prueba. El informe semanal público para el usuario
//! solo contiene los recuentos. Nunca se usa para conceder una activación.
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    path::PathBuf,
};

#[derive(Default, Serialize, Deserialize)]
struct Record {
    plan: Value,
    #[serde(default)]
    approved_cases: Vec<Value>,
    fingerprint: String,
    targets: Vec<Target>,
    result: Value,
    #[serde(default)]
    active: Vec<String>,
    #[serde(default)]
    linked: bool,
    #[serde(default)]
    instruction: String,
}

fn folder(home: &Path, domain: Option<&str>) -> Result<PathBuf> {
    let root = match domain {
        None => home.to_owned(),
        Some(id) => domains::memory_folder(home, id)?,
    };
    let dir = root.join("evals");
    if dir.try_exists()? || dir.is_symlink() {
        safe::dir(&dir, false)?;
    }
    Ok(dir)
}

fn path_for(home: &Path, plan: &Value) -> Result<PathBuf> {
    let kind = plan["kind"].as_str().context("Falta el tipo")?;
    let name = plan["name"].as_str().context("Falta el nombre")?;
    ensure!(
        matches!(kind, "hook" | "tool" | "skill") && model_route::valid_id(name),
        "Prueba inválida"
    );
    let domain = plan["domain"].as_str();
    ensure!(
        plan.get("domain").is_none() || domain.is_some(),
        "Dominio inválido"
    );
    Ok(folder(home, domain)?.join(format!("{kind}-{name}.json")))
}

fn read(path: &Path) -> Result<Record> {
    ensure!(
        safe::file_exists(path)? && path.metadata()?.len() <= 512 * 1024,
        "Registro de eval inválido"
    );
    Ok(serde_json::from_str(&safe::read(path)?)?)
}

fn save(path: &Path, record: &Record) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    serde_json::to_writer_pretty(&mut tmp, record)?;
    tmp.as_file().sync_all()?;
    safe::file_exists(path)?;
    tmp.persist(path)?;
    Ok(())
}

fn files(home: &Path, domain: Option<&str>, prefix: &str) -> Result<Vec<PathBuf>> {
    let dir = folder(home, domain)?;
    if !dir.try_exists()? {
        return Ok(vec![]);
    }
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path
            .file_name()
            .and_then(|f| f.to_str())
            .is_some_and(|f| f.starts_with(prefix) && f.ends_with(".json"))
        {
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}

fn fingerprint(plan: &Value, text: &str) -> String {
    format!("{:x}", Sha256::digest(json!([plan, text]).to_string()))
}

fn lock(home: &Path) -> Result<File> {
    let guard = File::open(home)?;
    guard.try_lock().context("Ya hay una evaluación en curso")?;
    Ok(guard)
}

#[cfg(test)]
pub(super) fn apply(
    home: &Path,
    plan: &Value,
    targets: &[Target],
    generate: &mut Generate<'_>,
) -> Result<Value> {
    let controls = Controls::default();
    evaluate(home, plan, targets, prepare(home, plan)?, |q| {
        targets
            .iter()
            .map(|t| q.pair(t, generate, Some(&controls)))
            .collect()
    })
}

fn evaluate(
    home: &Path,
    plan: &Value,
    targets: &[Target],
    text: String,
    measure: impl FnOnce(&Questions<'_>) -> Vec<Value>,
) -> Result<Value> {
    let path = path_for(home, plan)?;
    let mut state = if safe::file_exists(&path)? {
        read(&path)?
    } else {
        Record::default()
    };
    let cases = plan["cases"].as_array().unwrap();
    // Una revisión no puede perder el caso excepcional que justificó su alta.
    if !state.active.is_empty() {
        ensure!(
            state.approved_cases.iter().all(|c| cases.contains(c)),
            "Conserva los casos aprobados al actualizar una prueba"
        );
    }
    let started = Instant::now();
    let mut result = assess(targets, cases, &text, measure);
    result["durationMs"] = json!(started.elapsed().as_millis());
    let name = plan["name"].as_str().unwrap();
    let kind = &plan["kind"];
    result["kind"] = kind.clone();
    result["name"] = json!(name);
    if let Some(id) = plan.get("domain") {
        result["domain"] = id.clone();
    }
    result["total"] = json!(cases.len());
    result["date"] = json!(safe::now());
    if result["decision"] == "keep" || result["decision"] == "retire" {
        ensure!(
            prepare(home, plan)? == text,
            "El candidato cambió durante la prueba"
        );
        if state.linked && kind == "skill" {
            skills::publish(home, name, &text, &result["active"], &json!(state.active))?;
        }
        state.approved_cases = cases.clone();
        state.active = serde_json::from_value(result["active"].clone())?;
        if kind == "hook" || kind == "skill" && plan.get("domain").is_some() {
            state.instruction = if state.active.is_empty() {
                String::new()
            } else {
                text.clone()
            };
        }
    }
    state.targets = targets.to_vec();
    state.fingerprint = fingerprint(plan, &text);
    state.plan = plan.clone();
    result["retained"] = json!(state.active);
    state.result = result.clone();
    safe::dir(path.parent().unwrap(), true)?;
    save(&path, &state)?;
    Ok(result)
}

pub(crate) fn trial(home: &Path, profile: &Value, events: &[Value], plan: &Value) -> Result<Value> {
    let _guard = lock(home)?;
    let path = path_for(home, plan)?;
    let prior = if safe::file_exists(&path)? {
        read(&path)?.targets
    } else {
        vec![]
    };
    let selected = targets(home, profile, events, &prior, plan["domain"].as_str())?;
    benchmark(
        home,
        plan,
        &selected,
        prepare(home, plan)?,
        &Controls::default(),
    )
}

fn benchmark(
    home: &Path,
    plan: &Value,
    selected: &[Target],
    text: String,
    controls: &Controls,
) -> Result<Value> {
    evaluate(home, plan, selected, text, |q| {
        by_client(selected, |t| q.pair(t, &mut generate, Some(controls)))
    })
}

fn refresh(
    home: &Path,
    profile: &Value,
    events: &[Value],
    path: &Path,
    weekly: bool,
    controls: &Controls,
) -> Result<Value> {
    let state = read(path)?;
    let plan = &state.plan;
    ensure!(
        path_for(home, plan)? == path,
        "Registro de evaluación en otra carpeta"
    );
    let selected = targets(
        home,
        profile,
        events,
        &state.targets,
        plan["domain"].as_str(),
    )?;
    // Una edición de la skill necesita un nuevo --trial explícito antes de
    // poder enviar la nueva versión a los modelos en segundo plano.
    let content = prepare(home, plan)
        .ok()
        .filter(|text| fingerprint(plan, text) == state.fingerprint);
    let current = content.is_some();
    if let (true, Some(text)) = (weekly, content) {
        return benchmark(home, plan, &selected, text, controls);
    }
    if !current || selected != state.targets {
        return Ok(
            json!({"kind":plan["kind"],"name":plan["name"],"domain":plan["domain"],
            "decision":"observe","reason":if current {"targets_changed"}else{"candidate_changed"},
            "active":[],"retained":state.active}),
        );
    }
    Ok(state.result)
}

pub(crate) fn report(
    home: &Path,
    profile: &Value,
    events: &[Value],
    weekly: bool,
) -> Result<Vec<Value>> {
    let _guard = weekly.then(|| lock(home)).transpose()?;
    let mut results = Vec::new();
    let controls = Controls::default();
    let domains = domains::installed(home)?;
    for domain in std::iter::once(None).chain(domains.iter().map(|s| Some(s.as_str()))) {
        for path in files(home, domain, "")? {
            results.push(
                refresh(home, profile, events, &path, weekly, &controls).unwrap_or_else(|_| {
                    json!({
                "domain":domain,"decision":"observe","reason":"invalid_trial","active":[]})
                }),
            );
        }
    }
    Ok(results)
}

pub(crate) fn activate_skill(
    home: &Path,
    profile: &Value,
    events: &[Value],
    name: &str,
    adopt: bool,
) -> Result<Value> {
    let _guard = lock(home)?;
    let path = path_for(home, &json!({"kind":"skill","name":name}))?;
    let mut state = read(&path).context("Primero prueba la skill con fh eval --trial")?;
    let text = skills::candidate(home, name)?;
    ensure!(
        path_for(home, &state.plan)? == path
            && state.plan.get("domain").is_none()
            && state.result["decision"] == "keep"
            && !state.active.is_empty()
            && state.fingerprint == fingerprint(&state.plan, &text)
            && targets(home, profile, events, &state.targets, None)? == state.targets,
        "Esta versión necesita una prueba favorable en todos los clientes. Usa fh eval --trial"
    );
    if adopt {
        return skills::adopt(home, name);
    }
    ensure!(
        safe::file_exists(&home.join("skills").join(name).join("SKILL.md"))?,
        "Primero adopta el borrador"
    );
    let result = skills::publish(home, name, &text, &json!(state.active), &json!([]))?;
    state.linked = true;
    save(&path, &state)?;
    Ok(result)
}

pub(crate) fn advised(home: &Path, name: &str, client: &str) -> bool {
    let Ok(path) = path_for(home, &json!({"kind":"skill","name":name})) else {
        return false;
    };
    read(&path).is_ok_and(|s| s.linked && s.active.iter().any(|c| c == client))
}

pub(crate) fn instructions(home: &Path, client: &str, domain: Option<&str>) -> Result<String> {
    let mut messages = vec![];
    for path in files(home, domain, "hook-")?
        .into_iter()
        .chain(if domain.is_some() {
            files(home, domain, "skill-")?
        } else {
            vec![]
        })
    {
        // Un registro dañado se señala en el informe. No bloquear otros temas.
        let Ok(state) = read(&path) else { continue };
        if state.active.iter().any(|c| c == client)
            && path_for(home, &state.plan).is_ok_and(|p| p == path)
        {
            messages.push(state.instruction);
        }
    }
    Ok(messages.join("\n\n"))
}

pub(crate) fn allows_tool(home: &Path, domain: &str, name: &str, client: &str) -> Result<bool> {
    let path = path_for(home, &json!({"kind":"tool","domain":domain,"name":name}))?;
    // La primera comparación incompleta conserva la oferta instalada. Una
    // retirada aprobada, en cambio, conserva casos con la lista activa vacía.
    let bundled = matches!(
        name,
        "diff-stat" | "cash-flow" | "check-schedule" | "search-papers" | "count-bytes"
    );
    if !safe::file_exists(&path)? {
        return Ok(bundled);
    }
    let s = read(&path)?;
    Ok(path_for(home, &s.plan)? == path
        && if s.approved_cases.is_empty() {
            bundled
        } else {
            s.active.iter().any(|c| c == client)
        })
}
