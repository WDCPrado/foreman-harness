mod acp;
mod adapters;
mod agent_panel;
mod attachments;
mod brain;
mod calculations;
mod client_commands;
mod domain_memory;
mod domains;
mod evaluation;
mod flow;
mod inference;
mod mcp_http;
#[cfg(test)]
mod memory_tests;
mod model_route;
mod native_runtime;
mod obsidian;
mod orchestrator;
mod papers;
mod parity;
mod permission_mode;
mod private;
mod profile;
mod project_command;
mod project_files;
mod safe;
mod sandbox;
mod setup;
mod skills;
mod software;
mod specialties;
mod trials;
mod workflows;

use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    env,
    io::{self, IsTerminal, Read},
    path::Path,
    process::ExitCode,
};

fn input(args: &mut Vec<String>) -> Result<Value> {
    let mut raw = String::new();
    if let Some(i) = args.iter().position(|a| a.trim_start().starts_with('{')) {
        raw = args.remove(i);
    } else if !io::stdin().is_terminal() {
        io::stdin().read_to_string(&mut raw)?;
    }
    if raw.trim().is_empty() {
        return Ok(json!({}));
    }
    let data: Value = serde_json::from_str(&raw).context("Se esperaba un objeto JSON")?;
    ensure!(data.is_object(), "Se esperaba un objeto JSON");
    Ok(data)
}

fn main() -> ExitCode {
    // SAFETY: se establece una sola vez al iniciar el proceso, antes de crear archivos.
    unsafe {
        libc::umask(0o077);
    }
    let mut args = env::args().skip(1).collect::<Vec<_>>();
    let cmd = if args.is_empty() {
        String::new()
    } else {
        args.remove(0)
    };
    let interactive = io::stdin().is_terminal() && io::stdout().is_terminal();
    let graphical = cmd == "tui"
        || (cmd.is_empty()
            && interactive
            && private::storage(false).is_ok_and(|h| h.join("profile.json").is_file()));
    if cmd == "chat" || graphical || cmd == "pair" {
        let result = if cmd == "pair" {
            orchestrator::pair(&args)
        } else if graphical {
            orchestrator::tui(&args)
        } else {
            orchestrator::chat(&args)
        };
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    if cmd == "acp" {
        return if acp::serve(&args).is_ok() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    if cmd == "hook" {
        // Un fallo del recordatorio nunca bloquea al cliente.
        if let Ok(text) = hook(&args) {
            println!("{text}");
        }
        return ExitCode::SUCCESS;
    }
    match run(&cmd, args) {
        Ok(data) => {
            println!("{data:#}");
            let failed = data["configured"] == false
                || data["ok"] == false
                || data["plan"]
                    .as_array()
                    .is_some_and(|steps| steps.iter().any(|s| s["status"] == "failed"));
            if failed {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(e) => {
            let message = e.to_string();
            let error = serde_json::from_str::<Value>(&message)
                .ok()
                .filter(|v| v["error"].is_string())
                .unwrap_or_else(|| json!({"error":message}));
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run(cmd: &str, mut args: Vec<String>) -> Result<Value> {
    match cmd {
        "agents" if args == ["--open"] => {
            let message = agent_panel::show(
                &private::storage(false)?,
                None,
                &std::sync::atomic::AtomicBool::new(false),
                || Ok(()),
            )?;
            return Ok(json!({"message":message}));
        }
        "agents" if args.is_empty() => {
            return Ok(json!({"url":agent_panel::open(&private::storage(false)?)?,"minutes":30}));
        }
        "linear" if args == ["agent"] => {
            return Ok(json!({"targets":{"Foreman":{
                "backend":"acp","executable":"~/.local/bin/fh","args":["acp"]
            }}}))
        }
        "help" | "--help" => return Ok(serde_json::from_str(include_str!("help.json"))?),
        "install" => return private::install(true),
        "--version" => return Ok(json!({"version":env!("CARGO_PKG_VERSION"),"engine":"rust"})),
        _ => {}
    }
    let home = private::storage(false)?;
    if cmd == "setup" || (cmd.is_empty() && !home.join("profile.json").exists()) {
        let data = if args.iter().any(|arg| arg == "--json" || arg == "--next") {
            input(&mut args)?
        } else {
            Value::Null
        };
        return setup::run(&home, &args, &data);
    }
    if cmd == "doctor" && args.iter().any(|a| a == "--adapters") {
        ensure!(args == ["--adapters"], "Usa fh doctor --adapters");
        return adapters::check(&home);
    }
    if cmd == "doctor" {
        return setup::doctor(&home);
    }
    let profile = private::load_profile(&home)?;
    if cmd == "parity" {
        let data = if args.first().is_some_and(|a| a == "--accept") {
            input(&mut args)?
        } else {
            Value::Null
        };
        return parity::command(&home, &profile, &args, &data);
    }
    if cmd == "permisos" {
        return permission_mode::command(&home, &args);
    }
    if cmd == "run" || (cmd == "memory" && args.iter().any(|s| s == "propose")) {
        ensure!(
            !args.iter().any(|s| s.trim_start().starts_with('{')),
            "Envía el contenido privado por la entrada estándar"
        );
    }
    let data = match cmd {
        "profile" => return Ok(profile),
        "eval" if args == ["--trial"] => input(&mut args)?,
        "eval" | "sync" | "improve" | "brain" | "" => json!({}),
        "domain" | "workflow" if args.first().is_some_and(|a| a == "list" || a == "index") => {
            json!({})
        }
        _ => input(&mut args)?,
    };
    let sub = args.first().map(String::as_str).unwrap_or("");
    match cmd {
        "domain" => domains::command(&home, &args, &data),
        "route" => {
            let prompt = data
                .get("prompt")
                .map_or(Some(""), Value::as_str)
                .context("El pedido debe ser texto")?;
            let plan = domains::plan(&home, prompt, data.get("domains"), "profile")?;
            Ok(json!({"domains":plan["domains"]}))
        }
        "remember" | "brain" => {
            ensure!(cmd == "remember" || sub == "check", "Usa brain check");
            let mut info = private::memory(&home, &profile)?;
            if info["external"] == true {
                ensure!(
                    cmd == "brain",
                    "La memoria conectada se escribe con su propia herramienta"
                );
                info["ok"] = json!(true);
                info["scope"] = json!("index");
                return Ok(info);
            }
            let dir = home.join("brain");
            if cmd == "brain" {
                return brain::check(&dir);
            }
            ensure!(
                data.as_object()
                    .unwrap()
                    .keys()
                    .all(|k| matches!(k.as_str(), "section" | "title" | "note")),
                "remember solo admite notas de la memoria general"
            );
            brain::remember(&dir, &data)
        }
        "skill" => {
            let name = data["name"].as_str().unwrap_or("");
            match sub {
                "create" => skills::create(&home, &data, true),
                "link" | "adopt" => flow::activate_skill(&home, &profile, name, sub == "adopt"),
                _ => bail!("Usa skill create, link o adopt"),
            }
        }
        "linear" => software::linear_plan(&flow::project()?, &data),
        "memory" | "run" | "eval" | "query" | "execute" | "workflow" | "improve" | "sync"
        | "context" | "" => flow::command(
            &home,
            &profile,
            if cmd.is_empty() { "query" } else { cmd },
            &args,
            &data,
        ),
        _ => bail!("Comando desconocido. Consulta fh help"),
    }
}

fn joined(values: &Value) -> String {
    values
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

fn hook(args: &[String]) -> Result<String> {
    let data: Value = serde_json::from_reader(io::stdin().lock())?;
    let home = private::storage(false)?;
    private::load_profile(&home)?;
    let here = env::current_dir()?;
    let cwd = data["cwd"].as_str().map_or(here.as_path(), Path::new);
    let mut jobs = flow::open_jobs(&home, cwd)?;
    if let Ok(work) = env::var("FH_ACP_WORK") {
        jobs.retain(|job| job["work"] == work);
    } else {
        // El registro automático de otro chat no es un encargo para esta sesión.
        jobs.retain(|job| !job["work"].as_str().is_some_and(acp::automatic));
    }
    render_hook(args, &home, &data, &jobs)
}

// Al chat por ACP lo muestra una interfaz: el avance va en su plan, no en el texto.
const PLAN: &str = "\nSi tu sesión ofrece update_plan de Foreman, muestra ahí los pasos de un trabajo de varios pasos y actualízalos al avanzar. No repitas ese estado en una tabla.";

fn render_hook(args: &[String], home: &Path, data: &Value, jobs: &[Value]) -> Result<String> {
    let mut text = format!("[foreman] {}\n", domains::folders::RULE);
    if jobs.is_empty() {
        text.push_str("Sin encargo registrado en esta carpeta. Foreman es opcional. Si el usuario lo solicita, usa la skill foreman y fh execute create.");
        if let Some(prompt) = data["prompt"].as_str() {
            match domains::plan(home,prompt,None,"profile"){
                Ok(plan) if plan["domains"].as_array().is_some_and(|d|!d.is_empty())=>text.push_str(&format!(
                    " Dominios sugeridos para create: \"domains\":{}. Consulta fh context con el ID al empezar.",plan["domains"])),
                Err(_)=>text.push_str(" Revisa los dominios con fh doctor."),
                _=>{}
            }
        }
    } else {
        text.push_str("Encargos abiertos en esta carpeta. Solo si el usuario elige Foreman, registra los avances con fh execute (skill foreman).");
        for job in jobs {
            let work = job["work"].as_str().context("Trabajo inválido")?;
            let title = job["title"].as_str().unwrap_or("");
            let status = job["status"].as_str().unwrap_or("");
            text.push_str(&format!("\n- {work} · {title}: {status}"));
            if let Some(step) = job["step"].as_str() {
                text.push_str(&format!(", etapa {step}"));
            }
            text.push_str(&format!(". Acciones: {}", joined(&job["actions"])));
            let ids = joined(&job["domains"]);
            if !ids.is_empty() {
                text.push_str(&format!(
                    ". Dominios: {ids}. Al retomar lee las guías con fh context '{}'",
                    json!({"work":work})
                ));
            }
        }
    }
    if env::var_os("FH_ACP_WORK").is_some() {
        text.push_str(PLAN);
    }
    let codex = args.iter().any(|a| a == "--codex");
    let client = if codex { "codex" } else { "claude" };
    if let Ok(instruction) = trials::instructions(home, client, None) {
        if !instruction.is_empty() {
            text.push('\n');
            text.push_str(&instruction);
        }
    }
    if orchestrator::native::enabled(home) {
        if let Ok(guide) = hook_guide(home, if codex { "codex" } else { "claude" }, data, jobs) {
            if !guide.is_empty() {
                text.push_str("\n\n");
                text.push_str(&guide);
            }
        }
    }
    if codex {
        return Ok(json!({"hookSpecificOutput":{"hookEventName":"UserPromptSubmit","additionalContext":text}}).to_string());
    }
    Ok(text)
}

// Un hook directo solo comparte guías. No incluye notas ni el mensaje original.
fn hook_guide(home: &Path, client: &str, data: &Value, jobs: &[Value]) -> Result<String> {
    let profile = private::load_profile(home)?;
    ensure!(
        profile["clients"]
            .as_array()
            .is_some_and(|list| list.iter().any(|v| v == client)),
        "Cliente deshabilitado"
    );
    let mut assigned = jobs
        .iter()
        .map(|job| &job["domains"])
        .filter(|ids| ids.as_array().is_some_and(|d| !d.is_empty()));
    let selected = if let Some(ids) = assigned.next() {
        ensure!(
            assigned.all(|other| other == ids),
            "Hay varios dominios activos"
        );
        ids.clone()
    } else {
        let cwd = data["cwd"]
            .as_str()
            .map(Path::new)
            .unwrap_or(Path::new("."));
        let repo = cwd
            .ancestors()
            .any(|dir| project_files::repository_id(dir).is_some());
        domains::route(home, data["prompt"].as_str().unwrap_or(""), None, repo)?
    };
    let mut scope = json!({"domains":selected});
    domains::folders::focus(home, &mut scope, data["prompt"].as_str().unwrap_or(""))?;
    ensure!(
        scope["domains"]
            .as_array()
            .is_some_and(|ids| ids.len() == 1),
        "Se necesita un solo dominio"
    );
    if scope.get("guides").is_none() {
        scope = domains::context(home, &scope, &json!({}))?;
    }
    trials::add_guidance(home, client, &mut scope)?;
    Ok(domains::guide_text(&scope))
}
