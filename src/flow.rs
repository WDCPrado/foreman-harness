use anyhow::{bail, Result};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

#[derive(Debug)]
struct Blocked(String);
impl std::fmt::Display for Blocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Blocked {}
fn require(condition: bool, message: &str) -> Result<()> {
    if !condition {
        return Err(Blocked(message.into()).into());
    }
    Ok(())
}
fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}
fn truthy(v: &Value) -> bool {
    !v.is_null() && v != false && v != "" && v != 0
}
fn current(job: &Value) -> Option<&Value> {
    job["index"]
        .as_u64()
        .and_then(|n| job["steps"].as_array()?.get(n as usize))
}
fn advance(job: &mut Value) {
    job["index"] = json!(job["index"].as_i64().unwrap_or(-1) + 1);
}
fn remove(job: &mut Value, key: &str) {
    if let Some(obj) = job.as_object_mut() {
        obj.remove(key);
    }
}
fn state(job: &Value) -> Value {
    let step = current(job);
    let actions = if job["status"] == "Todo" {
        vec!["start"]
    } else if let Some(step) = step {
        let action = if step.get("extensions").is_some() {
            "artifact"
        } else if truthy(&job["code"]) {
            match text(step, "id") {
                "red" | "tests" => "test",
                "workspace" => "workspace",
                "pr" => "sync",
                _ => "complete",
            }
        } else {
            "complete"
        };
        let mut actions = vec![action, "decision", "block", "domains"];
        if job["index"].as_i64().unwrap_or(0) > 0 {
            actions.push("reopen");
        }
        actions
    } else {
        vec![]
    };
    let mut view = json!({"work":job["work"],"title":job["title"],"status":job["status"],"step":step.map(|s| &s["id"]),"tools":step.map(|s| s["tools"].clone()).unwrap_or(json!([])),"actions":actions,"domains":job.get("domains").cloned().unwrap_or(json!([])),"steps":job["steps"]});
    if let Some(step) = step {
        if let Some(label) = step.get("label") {
            view["label"] = label.clone();
        }
    }
    for key in ["workflow", "code", "linear"] {
        if let Some(v) = job.get(key) {
            view[key] = v.clone();
        }
    }
    view
}
fn open(home: &Path) -> Result<Connection> {
    crate::safe::dir(home, true)?;
    let path = home.join("flow.sqlite");
    use std::os::unix::fs::MetadataExt;
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let candidate = home.join(format!("flow.sqlite{suffix}"));
        match std::fs::symlink_metadata(candidate) {
            Ok(meta) if !meta.is_file() || meta.nlink() != 1 => bail!("Archivo SQLite inseguro"),
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    // Pre-create privately without changing the process-wide umask.
    if !path.exists() {
        use std::os::unix::fs::OpenOptionsExt;
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.into()),
        }
    }
    let db = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS jobs(work TEXT PRIMARY KEY, data TEXT NOT NULL); CREATE TABLE IF NOT EXISTS events(id INTEGER PRIMARY KEY, work TEXT NOT NULL, data TEXT NOT NULL); CREATE INDEX IF NOT EXISTS by_work ON events(work,id)")?;
    crate::workflows::init(&db)?;
    Ok(db)
}
fn get(db: &Connection, work: &str) -> Result<Option<Value>> {
    let raw: Option<String> = db
        .query_row("SELECT data FROM jobs WHERE work=?", [work], |r| r.get(0))
        .optional()?;
    raw.map(|s| serde_json::from_str(&s).map_err(Into::into))
        .transpose()
}
fn rows(db: &Connection, sql: &str, work: Option<&str>) -> Result<Vec<Value>> {
    let mut stmt = db.prepare(sql)?;
    let mapped = stmt.query_map(rusqlite::params_from_iter(work), |r| r.get::<_, String>(0))?;
    mapped.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
}
fn history(db: &Connection, work: Option<&str>) -> Result<Vec<Value>> {
    rows(
        db,
        if work.is_some() {
            "SELECT data FROM events WHERE work=? ORDER BY id"
        } else {
            "SELECT data FROM events ORDER BY id"
        },
        work,
    )
}
fn all_jobs(db: &Connection) -> Result<Vec<Value>> {
    rows(db, "SELECT data FROM jobs ORDER BY work", None)
}

pub fn project() -> Result<Value> {
    let value: Value = serde_json::from_str(&crate::safe::read(Path::new("linear.json"))?)?;
    require(
        !text(&value, "team").is_empty() && !text(&value, "project").is_empty(),
        "Revisa linear.json",
    )?;
    Ok(json!({"team":value["team"],"project":value["project"]}))
}
fn receipt(job: &Value, status: &str, input: &Value) -> Result<()> {
    if truthy(&job["linear"]) {
        if let Err(e) = crate::software::verify_receipt(
            &job["linear"],
            text(job, "work"),
            status,
            &input["card"],
        ) {
            return Err(Blocked(e.to_string()).into());
        }
    }
    Ok(())
}
fn transition(
    home: &Path,
    db: &Connection,
    profile: &Value,
    previous: Option<&Value>,
    input: &Value,
    proof: &mut Value,
) -> Result<Value> {
    let action = text(input, "action");
    if action == "create" {
        require(previous.is_none(), "El trabajo ya está registrado")?;
        require(
            !crate::safe::trim(text(input, "title")).is_empty(),
            "Falta el título",
        )?;
        require(
            input.get("code").is_none() || profile["kind"] == "software",
            "El perfil no usa casos de software",
        )?;
        require(
            !truthy(&input["workflow"]) || input.get("code").is_none(),
            "Elige plantilla o caso",
        )?;
        let requested = if truthy(&input["workflow"]) {
            "workflow"
        } else if input.get("code").is_none() {
            "profile"
        } else {
            "case"
        };
        // Validate even when a domain plan might otherwise choose profile steps.
        let stages = if input.get("code").is_some() {
            Some(crate::software::stages(text(input, "code")).map_err(|e| Blocked(e.to_string()))?)
        } else {
            None
        };
        let plan =
            crate::domains::plan(home, text(input, "title"), input.get("domains"), requested)?;
        let steps = if plan["flow"] == "workflow" {
            crate::workflows::get(db, text(input, "workflow"))?
        } else if plan["flow"] != "case" {
            plan.get("steps").unwrap_or(&profile["steps"]).clone()
        } else {
            let mut steps = stages.ok_or_else(|| anyhow::anyhow!("Falta el caso"))?;
            if let Some(steps) = steps.as_array_mut() {
                for step in steps {
                    if let Some(config) = profile["steps"]
                        .as_array()
                        .and_then(|v| v.iter().find(|s| s["id"] == step["id"]))
                    {
                        step["tools"] = config["tools"].clone();
                    }
                }
            }
            steps
        };
        let mut job = json!({"work":input["work"],"title":input["title"],"steps":steps,"domains":plan["domains"],"root":std::env::current_dir()?,"index":-1,"status":"Todo"});
        for key in ["code", "workflow"] {
            if let Some(v) = input.get(key) {
                job[key] = v.clone();
            }
        }
        if truthy(&input["code"])
            && input["code"] != "G"
            && !Path::new("linear.json")
                .symlink_metadata()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            job["linear"] = project()?;
        }
        receipt(&job, "Todo", input)?;
        return Ok(job);
    }
    let available = previous.map(state).unwrap_or(Value::Null);
    require(
        available["actions"]
            .as_array()
            .is_some_and(|v| v.iter().any(|a| a == action)),
        "Acción no disponible. Consulta el trabajo con query",
    )?;
    let mut job = previous.unwrap().clone();
    if action == "start" {
        receipt(&job, "In Progress", input)?;
        job["index"] = json!(0);
        job["status"] = json!("In Progress");
        return Ok(job);
    }
    let step = text(current(&job).unwrap(), "id").to_owned();
    require(input["step"] == step, &format!("El paso actual es {step}"))?;
    if action == "domains" {
        require(
            input["domains"].is_array(),
            "Indica los dominios del trabajo",
        )?;
        job["domains"] = crate::domains::plan(
            home,
            "",
            Some(&input["domains"]),
            if truthy(&job["code"]) {
                "case"
            } else {
                "profile"
            },
        )?["domains"]
            .clone();
        return Ok(job);
    }
    if ["complete", "block", "decision", "reopen", "workspace"].contains(&action) {
        let evidence = text(input, "evidence");
        require(
            !crate::safe::trim(evidence).is_empty() && evidence.encode_utf16().count() <= 2000,
            "Falta evidencia breve del paso",
        )?;
        proof["note"] = json!(evidence);
        proof["source"] = json!("declared");
    }
    if action == "decision" || action == "block" {
        return Ok(job);
    }
    if action == "reopen" {
        let index = job["steps"]
            .as_array()
            .and_then(|v| v.iter().position(|s| s["id"] == input["to"]));
        require(
            index.is_some_and(|i| (i as i64) < job["index"].as_i64().unwrap_or(0)),
            "Elige una etapa anterior",
        )?;
        let index = index.unwrap();
        job["index"] = json!(index);
        job["status"] = json!("In Progress");
        remove(&mut job, "review");
        remove(&mut job, "commit");
        if job["steps"]
            .as_array()
            .and_then(|v| v.iter().position(|s| s["id"] == "tests"))
            .is_some_and(|green| index <= green)
        {
            remove(&mut job, "green");
        }
        return Ok(job);
    }
    if action == "artifact" {
        let artifact = crate::workflows::artifact(
            Path::new(text(&job, "root")),
            Path::new(text(input, "file")),
            &current(&job).unwrap()["extensions"],
        )?;
        proof
            .as_object_mut()
            .unwrap()
            .extend(artifact.as_object().unwrap().clone());
    }
    if action == "workspace" {
        job["repo"] = crate::software::workspace(
            text(input, "work"),
            input["base"].as_str().unwrap_or("development"),
        )?;
        proof["branch"] = job["repo"]["branch"].clone();
        proof["base"] = job["repo"]["origin"].clone();
    }
    if action == "test" {
        let cwd = std::env::current_dir()?;
        require(
            inside(&cwd, &job["repo"]["cwd"]),
            "Ejecuta desde el worktree",
        )?;
        let fingerprint = crate::software::snapshot(&job)?;
        let mut counts = crate::software::test_run(&cwd, &input["files"])?;
        let paths = counts
            .as_object_mut()
            .unwrap()
            .remove("paths")
            .unwrap_or(Value::Null);
        proof
            .as_object_mut()
            .unwrap()
            .extend(counts.as_object().unwrap().clone());
        proof["fingerprint"] = json!(fingerprint);
        proof["files"] = input["files"].clone();
        if crate::software::snapshot(&job)? != fingerprint {
            bail!("El código cambió durante la prueba");
        }
        if step == "red" {
            job["red"] = paths;
            if counts["failed"].as_u64().unwrap_or(0) == 0 {
                bail!("Falta reproducir el fallo");
            }
        } else {
            require(
                job["red"].as_array().is_some_and(|red| {
                    red.iter()
                        .all(|p| paths.as_array().is_some_and(|v| v.contains(p)))
                }),
                "Incluye las pruebas que fallaron en rojo",
            )?;
            if counts["failed"].as_u64().unwrap_or(0) != 0 {
                bail!("Hay pruebas pendientes");
            }
            job["green"] = json!(fingerprint);
        }
    }
    if truthy(&job["code"]) && step == "review" {
        let fingerprint = crate::software::snapshot(&job)?;
        require(
            !truthy(&job["green"]) || job["green"] == fingerprint,
            "El código cambió. Reabre tests",
        )?;
        proof["fingerprint"] = json!(fingerprint);
        job["review"] = json!(fingerprint);
    }
    if action == "sync" {
        require(
            job["review"] == crate::software::snapshot(&job)?,
            "El código cambió. Reabre la etapa que corresponda",
        )?;
        let pr = crate::software::pull_request(&job)?;
        proof["pr"] = pr.clone();
        job["commit"] = pr["commit"].clone();
        if pr["state"] == "OPEN" {
            job["status"] = json!(if truthy(&pr["draft"]) {
                "In Progress"
            } else {
                "In Review"
            });
            return Ok(job);
        }
        require(
            pr["state"] == "CLOSED" || pr["state"] == "MERGED",
            "PR sin estado confirmado",
        )?;
        job["status"] = json!(if pr["state"] == "MERGED" {
            "Done"
        } else {
            "Canceled"
        });
        advance(&mut job);
        return Ok(job);
    }
    advance(&mut job);
    if current(&job).is_none() {
        job["status"] = json!("Done");
    }
    Ok(job)
}
fn inside(cwd: &Path, root: &Value) -> bool {
    root.as_str().is_some_and(|s| cwd.starts_with(Path::new(s)))
}

// Only this short transaction holds a write lock; verification may run concurrently.
fn save(
    db: &Connection,
    work: &str,
    job: Option<&Value>,
    event: &mut Value,
    revision: u64,
    mut error: Option<anyhow::Error>,
    cancel: Option<&AtomicBool>,
) -> Result<Option<anyhow::Error>> {
    let tx = if db.is_autocommit() {
        Some(rusqlite::Transaction::new_unchecked(
            db,
            TransactionBehavior::Immediate,
        )?)
    } else {
        None
    };
    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        bail!("Turno cancelado");
    }
    if error.is_none()
        && get(db, work)?
            .as_ref()
            .and_then(|j| j["revision"].as_u64())
            .unwrap_or(0)
            != revision
    {
        error = Some(Blocked("Otra sesión cambió el trabajo. Consulta su estado".into()).into());
    }
    if let Some(domains) = job.and_then(|j| j.get("domains")) {
        event["domains"] = domains.clone();
    }
    if let Some(e) = &error {
        event["result"] = json!(if e.downcast_ref::<Blocked>().is_some() {
            "blocked"
        } else {
            "failed"
        });
        event["reason"] = json!(e.to_string());
    } else {
        let job = job.unwrap();
        event["result"] = json!("ok");
        event["status"] = job["status"].clone();
        db.execute(
            "INSERT OR REPLACE INTO jobs VALUES (?,?)",
            params![work, serde_json::to_string(job)?],
        )?;
    }
    db.execute(
        "INSERT INTO events(work,data) VALUES (?,?)",
        params![work, serde_json::to_string(event)?],
    )?;
    if let Some(tx) = tx {
        tx.commit()?;
    }
    Ok(error)
}
fn execute(home: &Path, db: &mut Connection, profile: &Value, input: &Value) -> Result<Value> {
    execute_in(home, db, profile, input, None)
}
fn execute_in(
    home: &Path,
    db: &Connection,
    profile: &Value,
    input: &Value,
    chat: Option<&ChatScope<'_>>,
) -> Result<Value> {
    let work = text(input, "work");
    let action = text(input, "action");
    require(
        regex::Regex::new(r"^[a-zA-Z0-9][a-zA-Z0-9_-]{0,79}$")?.is_match(work),
        "ID inválido",
    )?;
    require(
        regex::Regex::new(r"^[a-z]{1,32}$")?.is_match(action),
        "Acción inválida",
    )?;
    let started = Instant::now();
    let previous = get(db, work)?;
    let revision = previous
        .as_ref()
        .and_then(|j| j["revision"].as_u64())
        .unwrap_or(0);
    let step = previous
        .as_ref()
        .map(|j| {
            current(j)
                .map(|s| s["id"].clone())
                .unwrap_or(j["status"].clone())
        })
        .unwrap_or(json!("entry"));
    let codex = std::env::var("CODEX_THREAD_ID").ok();
    let claude = std::env::var("CLAUDE_CODE_SESSION_ID").ok();
    let mut event = json!({"work":work,"action":action,"date":crate::safe::now(),"client":actor(),"proof":{},"step":step});
    if let Some(scope) = chat {
        event["source"] = json!(scope.channel);
        event["client"] = json!("foreman");
    } else if let Some(session) = codex.or(claude) {
        event["session"] = json!(session);
    }
    if let Some(advice) =
        crate::skills::recommendation(home, action, step.as_str().unwrap_or("entry"))?
    {
        if crate::trials::advised(home, text(&advice, "name"), actor()) {
            event["advice"] = advice["name"].clone();
        }
    }
    let result = transition(
        home,
        db,
        profile,
        previous.as_ref(),
        input,
        &mut event["proof"],
    );
    let (job, error) = match result {
        Ok(mut job) => {
            if let Some(scope) = chat.filter(|_| action == "create") {
                job["root"] = json!(scope.root);
                job["chat"] = json!(true);
            }
            job["revision"] = json!(revision + 1);
            (Some(job), None)
        }
        Err(e) => (previous, Some(e)),
    };
    event["durationMs"] = json!(started.elapsed().as_millis() as u64);
    if let Some(error) = save(
        db,
        work,
        job.as_ref(),
        &mut event,
        revision,
        error,
        chat.map(|c| c.cancel),
    )? {
        let message = error.to_string();
        let mut output = serde_json::from_str::<Value>(&message)
            .ok()
            .filter(|v| v.is_object())
            .unwrap_or(json!({"error":message}));
        match crate::skills::improve(home, &history(db, None)?) {
            Ok(drafts) => {
                output["drafts"] = json!(drafts
                    .as_array()
                    .map(|v| v
                        .iter()
                        .filter(|d| truthy(&d["created"]))
                        .cloned()
                        .collect::<Vec<_>>())
                    .unwrap_or_default());
            }
            Err(e) => output["improvementError"] = json!(e.to_string()),
        }
        bail!("{}", output);
    }
    let mut view = state(job.as_ref().unwrap());
    view["event"] = event;
    Ok(view)
}
// Solo la entrada local o session/new determinan la raíz de un trabajo de chat.
pub struct ChatScope<'a> {
    pub root: &'a Path,
    pub channel: &'static str,
    pub cancel: &'a AtomicBool,
}

pub fn chat_start(home: &Path, scope: &ChatScope<'_>, work: &str, domains: &Value) -> Result<()> {
    let mut db = open(home)?;
    let profile = crate::private::load_profile(home)?;
    // Crear e iniciar forman una sola operación, también al cancelar.
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for input in [
        json!({"action":"create","work":work,"title":format!("Foreman · {work}"),"domains":domains}),
        json!({"action":"start","work":work}),
    ] {
        execute_in(home, &tx, &profile, &input, Some(scope))?;
    }
    require(!scope.cancel.load(Ordering::Acquire), "Turno cancelado")?;
    tx.commit()?;
    Ok(())
}

pub fn chat_complete(
    home: &Path,
    scope: &ChatScope<'_>,
    job: &Value,
    evidence: &str,
) -> Result<Value> {
    require(
        job["chat"] == true && job.get("code").is_none(),
        "Usa el flujo original del encargo",
    )?;
    execute_in(
        home,
        &open(home)?,
        &crate::private::load_profile(home)?,
        &json!({"work":job["work"],"action":"complete","step":job["step"],"evidence":evidence}),
        Some(scope),
    )
}

pub fn active(home: &Path, root: &Path, work: &str) -> Result<Value> {
    let job = get(&open(home)?, work)?.ok_or_else(|| anyhow::anyhow!("Trabajo ausente"))?;
    let expected = job["repo"].get("cwd").unwrap_or(&job["root"]);
    require(
        job["status"] == "In Progress" && *expected == json!(root) && root.canonicalize()? == root,
        "Trabajo fuera de alcance",
    )?;
    let mut view = state(&job);
    view["revision"] = job["revision"].clone();
    view["chat"] = job["chat"].clone();
    Ok(view)
}

// Se toma después del consentimiento y se libera antes de volver al modelo.
pub fn while_current<T>(
    home: &Path,
    job: &Value,
    cancel: &AtomicBool,
    apply: impl FnOnce(&Value) -> Result<T>,
) -> Result<T> {
    let mut db = open(home)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current = get(&tx, text(job, "work"))?.ok_or_else(|| anyhow::anyhow!("Trabajo ausente"))?;
    require(
        current["revision"] == job["revision"] && !cancel.load(Ordering::Acquire),
        "Turno desactualizado",
    )?;
    // La vista del chat omite la raíz original. Exponerla solo dentro de
    // la transacción que ya comprobó la revisión del encargo.
    let output = apply(&current["root"])?;
    tx.commit()?;
    Ok(output)
}

pub fn audit(
    home: &Path,
    job: &Value,
    client: &str,
    action: &str,
    domain: Option<&str>,
    started: Instant,
    result: &str,
) -> Result<()> {
    save_event(
        home,
        chat_event(job, client, action, domain, started, result),
    )
}

pub fn audit_native_prompt(
    home: &Path,
    job: &Value,
    client: &str,
    configured_model: &str,
    started: Instant,
    result: &str,
) -> Result<()> {
    // El adaptador puede omitir su modelo. Registrar la selección de Foreman,
    // sin atribuirle al proveedor una confirmación que quizás no emitió.
    anyhow::ensure!(
        crate::model_route::valid_id(configured_model),
        "Identificador de modelo inválido"
    );
    let mut event = chat_event(job, client, "acp_prompt", None, started, result);
    event["configuredModel"] = json!(configured_model);
    save_event(home, event)
}

pub fn audit_model(
    home: &Path,
    job: &Value,
    client: &str,
    model: &str,
    kind: &str,
    started: Instant,
    result: &str,
) -> Result<()> {
    // Solo identificadores elegidos por el motor, nunca la petición del coordinador.
    // Conservar la elección ya ejecutada incluso si la política cambió durante la llamada.
    crate::model_route::model(client, kind)?;
    anyhow::ensure!(
        crate::model_route::valid_id(model),
        "Identificador de modelo inválido"
    );
    let mut event = chat_event(job, client, "acp_model", None, started, result);
    event["model"] = json!(model);
    event["kind"] = json!(kind);
    save_event(home, event)
}

fn chat_event(
    job: &Value,
    client: &str,
    action: &str,
    domain: Option<&str>,
    started: Instant,
    result: &str,
) -> Value {
    let mut event = json!({"work":job["work"],"action":action,"date":crate::safe::now(),"step":job["step"],
        "client":client,"source":job["channel"],"durationMs":started.elapsed().as_millis(),"result":result});
    if result == "applied_unverified" {
        event["result"] = json!("failed");
        event["effect"] = json!("applied_unverified");
    }
    if let Some(id) = domain.filter(|id| {
        job["domains"]
            .as_array()
            .is_some_and(|ds| ds.iter().any(|d| d == *id))
    }) {
        event["domain"] = json!(id);
    } else {
        event["domains"] = job["domains"].clone();
    }
    event
}

fn save_event(home: &Path, event: Value) -> Result<()> {
    open(home)?.execute(
        "INSERT INTO events(work,data) VALUES (?,?)",
        params![text(&event, "work"), event.to_string()],
    )?;
    Ok(())
}

fn follow(db: &mut Connection) -> Result<Value> {
    let mut results = Vec::new();
    for mut job in all_jobs(db)? {
        if !truthy(&job["code"])
            || !truthy(&job["repo"])
            || !["In Progress", "In Review"].contains(&text(&job, "status"))
            || current(&job).map(|s| text(s, "id")) != Some("pr")
        {
            continue;
        }
        let pr = match crate::software::pr_state(&job) {
            Ok(pr) => pr,
            Err(e) => {
                results.push(json!({"work":job["work"],"skipped":e.to_string()}));
                continue;
            }
        };
        if pr["state"] != "MERGED" && pr["state"] != "CLOSED" {
            continue;
        }
        if pr["state"] == "MERGED" && (!truthy(&job["commit"]) || pr["commit"] != job["commit"]) {
            results.push(json!({"work":job["work"],"skipped":"El commit mergeado no es el revisado. Consulta el PR con sync desde el trabajo"}));
            continue;
        }
        let revision = job["revision"].as_u64().unwrap_or(0);
        let work = text(&job, "work").to_owned();
        let mut event = json!({"work":work,"action":"sync","step":"pr","date":crate::safe::now(),"client":"cli","source":"follow","proof":{"pr":pr}});
        job["status"] = json!(if pr["state"] == "MERGED" {
            "Done"
        } else {
            "Canceled"
        });
        advance(&mut job);
        job["revision"] = json!(revision + 1);
        let error = save(db, &work, Some(&job), &mut event, revision, None, None)?;
        results.push(json!({"work":work,"status":if error.is_some() { json!("blocked") } else { job["status"].clone() },"pr":pr["number"]}));
    }
    Ok(json!(results))
}
pub fn open_jobs(home: &Path, cwd: &Path) -> Result<Vec<Value>> {
    // El cliente puede enviar rutas con enlaces o con componentes "..".
    let Ok(cwd) = cwd.canonicalize() else {
        return Ok(Vec::new());
    };
    Ok(all_jobs(&open(home)?)?
        .iter()
        .filter(|j| {
            j["status"] != "Done"
                && j["status"] != "Canceled"
                && (inside(&cwd, &j["root"]) || inside(&cwd, &j["repo"]["cwd"]))
        })
        .map(state)
        .collect())
}
fn actor() -> &'static str {
    if std::env::var_os("CODEX_THREAD_ID").is_some() {
        "codex"
    } else if std::env::var_os("CLAUDE_CODE_SESSION_ID").is_some()
        || std::env::var_os("CLAUDECODE").is_some()
    {
        "claude"
    } else {
        "cli"
    }
}

fn managed(
    home: &Path,
    db: &Connection,
    cmd: &str,
    args: &[String],
    input: &Value,
) -> Result<Value> {
    let started = Instant::now();
    // Si la política pide confirmación, se liberan ambos bloqueos antes de
    // esperar. La segunda pasada relee el trabajo y valida de nuevo el id.
    let mut approval = None;
    loop {
        let work = text(input, "work");
        // El recuento solo recibe texto y no escribe en el trabajo. La decisión usa
        // el estado al invocarlo y no retiene SQLite mientras responde el gateway.
        let tx = if cmd == "memory" {
            Some(rusqlite::Transaction::new_unchecked(
                db,
                TransactionBehavior::Immediate,
            )?)
        } else {
            None
        };
        let connection = tx.as_deref().unwrap_or(db);
        let job = get(connection, work)?.ok_or_else(|| anyhow::anyhow!("No existe ese trabajo"))?;
        let (action, result) = match (cmd, args) {
            ("memory", [sub]) if matches!(sub.as_str(), "propose" | "read" | "approve") => (
                format!("memory_{sub}"),
                crate::domain_memory::apply(home, &job, sub, input, actor(), approval),
            ),
            ("run", []) => (
                crate::sandbox::action(input).to_string(),
                (|| {
                    let client = actor();
                    let domain = text(input, "domain");
                    let tool = text(input, "tool");
                    if client != "cli" && crate::specialties::find(domain, tool).is_some() {
                        require(
                            crate::trials::allows_tool(home, domain, tool, client)?,
                            "Herramienta inactiva para este cliente",
                        )?;
                    }
                    crate::sandbox::run(home, &job, input, &|| Ok(()))
                })(),
            ),
            _ => (
                cmd.to_string(),
                Err(anyhow::anyhow!("Argumentos inválidos para {cmd}")),
            ),
        };
        if let Err(e) = &result {
            if let Some(request) = e.downcast_ref::<crate::domain_memory::Confirmation>() {
                drop(tx);
                approval = Some(request.ask().is_ok());
                continue;
            }
        }
        // La auditoría solo acepta nombres del catálogo y del trabajo. Nunca se
        // guarda texto de propuestas, parámetros, resultados ni errores del ejecutor.
        let domain = job["domains"]
            .as_array()
            .and_then(|ds| ds.iter().find(|d| **d == input["domain"]));
        let event = json!({"work":work,"action":action,"domain":domain,"date":crate::safe::now(),
        "step":current(&job).map(|v|text(v,"id")).unwrap_or("inactive"),
        "client":actor(),"durationMs":started.elapsed().as_millis(),
        "result":if result.is_ok() {"ok"} else {"blocked"}});
        connection.execute(
            "INSERT INTO events(work,data) VALUES (?,?)",
            params![work, event.to_string()],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        return result;
    }
}

pub(crate) fn activate_skill(
    home: &Path,
    profile: &Value,
    name: &str,
    adopt: bool,
) -> Result<Value> {
    crate::trials::activate_skill(home, profile, &history(&open(home)?, None)?, name, adopt)
}

fn evaluate(
    home: &Path,
    profile: &Value,
    db: &Connection,
    args: &[String],
    input: &Value,
) -> Result<Value> {
    let events = history(db, None)?;
    if args == ["--trial"] {
        return crate::trials::trial(home, profile, &events, input);
    }
    require(
        args.is_empty() || args == ["--weekly"],
        "Usa fh eval, fh eval --trial o fh eval --weekly",
    )?;
    let tools = crate::sandbox::checks(home)?;
    let mut report = crate::evaluation::report(home, &events, &tools)?;
    let example = json!({"work":"FH-CHECK","title":"Prueba","status":"In Progress","step":"check","actions":["complete"]});
    let mut hooks = Vec::new();
    for (client, args) in [("codex", vec!["--codex".into()]), ("claude", vec![])] {
        let rendered = crate::render_hook(&args, home, &json!({}), std::slice::from_ref(&example))?;
        let message = if client == "codex" {
            serde_json::from_str::<Value>(&rendered)?["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        } else {
            rendered
        };
        let ok = message.contains("FH-CHECK") && message.contains("complete");
        hooks.push(json!({"client":client,"ok":ok}));
        if !ok {
            report["recommendation"] = json!("review");
        }
    }
    report["hooks"] = json!(hooks);
    report["adapters"] = crate::adapters::check(home)?["adapters"].take();
    if report["adapters"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|row| {
            row["missing"].as_array().into_iter().flatten().any(|item| {
                item == "shared-hooks.json" || item.as_str().is_some_and(|s| s.starts_with("hook:"))
            })
        })
    {
        report["recommendation"] = json!("review");
    }
    crate::specialties::diagnostics(home, &mut report)?;
    if !args.is_empty() && crate::domains::folders::rebuild(home).is_err() {
        report["recommendation"] = json!("review");
        report["diagnostics"]["indexesIncomplete"] = json!(true);
    }
    let trials = crate::trials::report(home, profile, &events, !args.is_empty())
        .unwrap_or_else(|_| vec![json!({"decision":"observe","reason":"invalid_registry"})]);
    if trials
        .iter()
        .any(|t| t["decision"] == "observe" || t["decision"] == "revise")
    {
        report["recommendation"] = json!("review");
    }
    report["trials"] = json!(trials);
    if !args.is_empty() {
        use std::io::Write;
        let file = home.join("evaluation.json");
        crate::safe::file_exists(&file)?;
        let mut tmp = tempfile::NamedTempFile::new_in(home)?;
        serde_json::to_writer_pretty(&mut tmp, &report)?;
        writeln!(tmp)?;
        tmp.as_file().sync_all()?;
        tmp.persist(file)?;
    }
    Ok(report)
}

pub fn command(
    home: &Path,
    profile: &Value,
    cmd: &str,
    args: &[String],
    input: &Value,
) -> Result<Value> {
    let mut db = open(home)?;
    match cmd {
        "" | "query" => {
            if !truthy(&input["work"]) {
                return Ok(json!(all_jobs(&db)?.iter().map(state).collect::<Vec<_>>()));
            }
            let work = text(input, "work");
            let job = get(&db, work)?;
            let mut view = job
                .as_ref()
                .map(state)
                .unwrap_or(json!({"work":work,"actions":["create"]}));
            let mut advice = Vec::new();
            let step = view["step"]
                .as_str()
                .or(view["status"].as_str())
                .unwrap_or("entry");
            for action in view["actions"].as_array().unwrap() {
                if let Some(item) =
                    crate::skills::recommendation(home, action.as_str().unwrap_or(""), step)?
                {
                    if crate::trials::advised(home, text(&item, "name"), actor()) {
                        advice.push(item);
                    }
                }
            }
            view["history"] = json!(history(&db, Some(work))?);
            view["advice"] = json!(advice);
            Ok(view)
        }
        "memory" | "run" => managed(home, &db, cmd, args, input),
        "eval" => evaluate(home, profile, &db, args, input),
        "execute" => execute(home, &mut db, profile, input),
        "context" => {
            require(!text(input, "work").is_empty(), "Indica el ID del trabajo")?;
            let job = get(&db, text(input, "work"))?
                .ok_or_else(|| anyhow::anyhow!("No existe ese trabajo"))?;
            crate::domains::context(home, &job, input)
        }
        "workflow" if args.first().map(String::as_str) == Some("list") => {
            crate::workflows::list(&db)
        }
        "workflow" if args.first().map(String::as_str) == Some("add") => {
            crate::workflows::add(&mut db, profile, input)
        }
        "improve" => crate::skills::improve(home, &history(&db, None)?),
        "sync" => follow(&mut db),
        _ => bail!("Comando desconocido. Consulta fh help"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn profile() -> Value {
        json!({"kind":"design","steps":[{"id":"brief","label":"Brief","tools":["Figma"]},{"id":"export","label":"Exportar","tools":[]}]})
    }
    fn act(home: &Path, input: Value) -> Result<Value> {
        command(home, &profile(), "execute", &[], &input)
    }
    fn query(home: &Path) -> Value {
        command(home, &profile(), "query", &[], &json!({"work":"W-1"})).unwrap()
    }
    fn create(home: &Path) {
        act(
            home,
            json!({"work":"W-1","action":"create","title":"Marca","domains":[]}),
        )
        .unwrap();
    }
    // Decision table: Todo accepts start only; active accepts current step + evidence;
    // rejected transitions preserve status, index, revision and prior audit records.
    fn violations(before: &Value, after: &Value) -> Vec<&'static str> {
        let mut errors = vec![];
        if before["status"] != after["status"] || before["step"] != after["step"] {
            errors.push("El rechazo cambió el avance");
        }
        if before["history"]
            .as_array()
            .unwrap()
            .iter()
            .zip(after["history"].as_array().unwrap())
            .any(|(a, b)| a != b)
        {
            errors.push("Se perdió la historia anterior");
        }
        errors
    }
    #[test]
    fn modelo_rechazar_conserva_avance_e_historia() {
        let before = json!({"status":"Todo","step":null,"history":[{"action":"create"}]});
        assert_eq!(violations(&before, &before), Vec::<&str>::new());
        let mut bad = before.clone();
        bad["status"] = json!("Done");
        assert_eq!(
            violations(&before, &bad),
            vec!["El rechazo cambió el avance"]
        );
    }
    #[test]
    fn flujo_persiste_y_rechaza_saltos_duplicados_y_evidencia_invalida() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        create(home);
        let before = query(home);
        for input in [
            json!({"action":"complete","step":"brief","evidence":"Prematuro"}),
            json!({"action":"create","title":"Otra"}),
        ] {
            let mut input = input;
            input["work"] = json!("W-1");
            assert!(act(home, input).is_err());
            assert!(violations(&before, &query(home)).is_empty());
        }
        let started = act(home, json!({"work":"W-1","action":"start"})).unwrap();
        assert_eq!(started["step"], "brief");
        for evidence in [
            Value::Null,
            json!(""),
            json!("   "),
            json!(" \u{feff} "),
            json!("a".repeat(2001)),
        ] {
            let before = query(home);
            assert!(act(
                home,
                json!({"work":"W-1","action":"complete","step":"brief","evidence":evidence})
            )
            .is_err());
            let after = query(home);
            assert!(violations(&before, &after).is_empty());
            assert_eq!(
                after["history"].as_array().unwrap().last().unwrap()["result"],
                "blocked"
            );
            assert_eq!(
                after["history"].as_array().unwrap().last().unwrap()["domains"],
                json!([])
            );
        }
        assert!(act(
            home,
            json!({"work":"W-1","action":"complete","step":"export","evidence":"Salto"})
        )
        .is_err());
        act(
            home,
            json!({"work":"W-1","action":"complete","step":"brief","evidence":"Acuerdo"}),
        )
        .unwrap();
        let before = query(home);
        assert!(act(
            home,
            json!({"work":"W-1","action":"complete","step":"brief","evidence":"Repetido"})
        )
        .is_err());
        assert!(violations(&before, &query(home)).is_empty());
        assert_eq!(
            act(
                home,
                json!({"work":"W-1","action":"complete","step":"export","evidence":"Entrega"})
            )
            .unwrap()["status"],
            "Done"
        );
        assert_eq!(query(home)["actions"], json!([]));
        let jobs = open_jobs(home, &std::env::current_dir().unwrap()).unwrap();
        assert!(jobs.is_empty());
    }
    #[test]
    fn decisiones_y_bloqueos_no_avanzan_reabrir_invalida_revision_verde() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        create(home);
        act(home, json!({"work":"W-1","action":"start"})).unwrap();
        for action in ["decision", "block"] {
            assert_eq!(
                act(
                    home,
                    json!({"work":"W-1","action":action,"step":"brief","evidence":"Motivo"})
                )
                .unwrap()["step"],
                "brief"
            );
        }
        act(
            home,
            json!({"work":"W-1","action":"complete","step":"brief","evidence":"Hecho"}),
        )
        .unwrap();
        assert!(act(home,json!({"work":"W-1","action":"reopen","step":"export","to":"export","evidence":"Motivo"})).is_err());
        assert_eq!(act(home,json!({"work":"W-1","action":"reopen","step":"export","to":"brief","evidence":"Corregir"})).unwrap()["step"],"brief");
        let mut db = open(home).unwrap();
        let mut job = get(&db, "W-1").unwrap().unwrap();
        job["steps"] = json!([{"id":"tests","label":"Tests","tools":[]},{"id":"review","label":"Review","tools":[]}]);
        job["index"] = json!(1);
        job["green"] = json!("verde");
        job["review"] = json!("revision");
        job["commit"] = json!("revisado-antes-de-reabrir");
        db.execute("UPDATE jobs SET data=? WHERE work='W-1'", [job.to_string()])
            .unwrap();
        execute(home,&mut db,&profile(),&json!({"work":"W-1","action":"reopen","step":"review","to":"tests","evidence":"Cambió"})).unwrap();
        let updated = get(&db, "W-1").unwrap().unwrap();
        assert!(updated.get("green").is_none());
        assert!(updated.get("review").is_none());
        assert!(updated.get("commit").is_none());
    }
    #[test]
    fn revision_concurrente_solo_agrega_evento_bloqueado_y_sqlite_anterior_es_compatible() {
        let root = tempfile::tempdir().unwrap();
        let db = open(root.path()).unwrap();
        let original = json!({"work":"W-1","status":"Todo","revision":2,"domains":["finance"]});
        db.execute(
            "INSERT INTO jobs VALUES (?,?)",
            params!["W-1", original.to_string()],
        )
        .unwrap();
        let stale = json!({"work":"W-1","status":"Done","revision":2,"domains":["finance"]});
        let mut event = json!({"work":"W-1","action":"complete"});
        let error = save(&db, "W-1", Some(&stale), &mut event, 1, None, None).unwrap();
        assert!(error.is_some());
        assert_eq!(get(&db, "W-1").unwrap().unwrap(), original);
        assert_eq!(event["result"], "blocked");
        assert_eq!(event["domains"], json!(["finance"]));
        assert_eq!(history(&db, None).unwrap(), vec![event]);
    }
    #[test]
    fn plantilla_inmutable_y_entregable_verificable() {
        let root = tempfile::tempdir().unwrap();
        let mut db = open(root.path()).unwrap();
        let input =
            json!({"name":"impresion","steps":["brief",{"label":"Entregar","extensions":["pdf"]}]});
        let first = crate::workflows::add(&mut db, &profile(), &input).unwrap();
        assert_eq!(
            first,
            crate::workflows::add(&mut db, &profile(), &input).unwrap()
        );
        for bad in [
            json!({"name":"../escape","steps":["brief"]}),
            json!({"name":"otro","steps":["ausente"]}),
            json!({"name":"impresion","steps":["brief"]}),
        ] {
            assert!(crate::workflows::add(&mut db, &profile(), &bad).is_err());
        }
        assert_eq!(crate::workflows::list(&db).unwrap(), json!(["impresion"]));
        let file = root.path().join("demo.pdf");
        std::fs::write(&file, "").unwrap();
        assert!(crate::workflows::artifact(root.path(), &file, &json!(["pdf"])).is_err());
        std::fs::write(&file, "abc").unwrap();
        let proof = crate::workflows::artifact(root.path(), &file, &json!(["pdf"])).unwrap();
        assert_eq!(
            proof,
            json!({"extension":"pdf","size":3,"sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"})
        );
        assert!(crate::workflows::artifact(root.path(), &file, &json!(["svg"])).is_err());
        let outside = tempfile::tempdir().unwrap();
        let link = root.path().join("outside.pdf");
        std::fs::write(outside.path().join("x.pdf"), "fuera").unwrap();
        std::os::unix::fs::symlink(outside.path().join("x.pdf"), &link).unwrap();
        assert!(crate::workflows::artifact(root.path(), &link, &json!(["pdf"])).is_err());
    }
    #[test]
    fn hook_no_incluye_carpetas_vecinas_y_base_rechaza_enlaces() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("private");
        create(&home);
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(open_jobs(&home, &cwd).unwrap().len(), 1);
        assert!(open_jobs(
            &home,
            &cwd.with_file_name(format!(
                "{}-vecina",
                cwd.file_name().unwrap().to_string_lossy()
            ))
        )
        .unwrap()
        .is_empty());
        let unsafe_home = root.path().join("unsafe");
        std::fs::create_dir(&unsafe_home).unwrap();
        std::fs::hard_link(home.join("flow.sqlite"), unsafe_home.join("flow.sqlite")).unwrap();
        assert!(open(&unsafe_home).is_err());
    }
    #[test]
    fn caso_invalido_no_crea_trabajo_y_registra_rechazo() {
        let root = tempfile::tempdir().unwrap();
        let software = json!({"kind":"software","steps":profile()["steps"]});
        assert!(command(
            root.path(),
            &software,
            "execute",
            &[],
            &json!({"work":"W-1","action":"create","title":"Inválido","code":"Z","domains":[]})
        )
        .is_err());
        let query = query(root.path());
        assert_eq!(query["actions"], json!(["create"]));
        assert_eq!(query["history"][0]["result"], "blocked");
    }
}
