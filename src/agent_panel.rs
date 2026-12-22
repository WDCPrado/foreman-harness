//! El chat puede abrir los ajustes. Solo el usuario del panel los guarda.
use crate::{model_route, safe};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
};

const ROLES: [&str; 4] = ["implementador", "revisor", "test-creator", "asistente"];

pub fn installed() -> bool {
    safe::home().is_ok_and(|root| {
        [".codex/agents", ".claude/agents"]
            .iter()
            .any(|dir| root.join(dir).is_dir())
    })
}

fn config(home: &Path) -> Result<Value> {
    let file = home.join("agent-roles.json");
    let names: Value = if safe::file_exists(&file)? {
        serde_json::from_str(&safe::read(&file)?)?
    } else {
        json!({})
    };
    ensure!(
        names
            .as_object()
            .is_some_and(|m| m.keys().all(|key| ROLES.contains(&key.as_str()))),
        "Revisa agent-roles.json"
    );
    let mut models = json!({"claude":[],"codex":[]});
    let mut roles = json!({});
    for client in crate::orchestrator::clients(home)? {
        let mut used = std::collections::BTreeSet::new();
        for role in ROLES {
            let mapping = &names[role];
            if !mapping.is_null() {
                ensure!(
                    mapping.as_object().is_some_and(|m| m
                        .keys()
                        .all(|key| matches!(key.as_str(), "claude" | "codex"))),
                    "Revisa agent-roles.json"
                );
            }
            let name = match mapping.get(&client) {
                Some(id) => id.as_str().context("Nombre de agente inválido")?,
                None => role,
            };
            ensure!(
                model_route::valid_id(name) && used.insert(name),
                "Nombre de agente no válido o repetido"
            );
            roles[role][&client] = json!(name);
        }
        let mut entries = vec![];
        for choice in model_route::choices(&client) {
            // El valor literal de un alias de Claude sigue al CLI.
            let levels = choice
                .efforts
                .iter()
                .filter(|l| {
                    matches!(
                        l.as_str(),
                        "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
                    )
                })
                .collect::<Vec<_>>();
            if let Some(alias) = &choice.alias {
                entries.push(
                    json!({"id":alias,"name":format!("{alias} · automático"),"efforts":levels}),
                );
            }
            entries.push(json!({"id":choice.id,"name":choice.name,"efforts":levels}));
        }
        models[&client] = Value::Array(entries);
    }
    Ok(json!({"roles":roles,"models":models,"html":include_str!("agents.html")}))
}

pub fn open(home: &Path) -> Result<String> {
    let settings = config(home)?;
    let mut cmd = Command::new("/usr/bin/python3");
    cmd.args([
        "-I",
        "-c",
        concat!(
            include_str!("agent_panel.py"),
            "\n",
            include_str!("agents_server.py")
        ),
    ])
    .env_clear()
    .env("HOME", safe::home()?)
    .current_dir("/")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    #[cfg(target_os = "linux")]
    crate::inference::linux::close_descriptors(&mut cmd);
    let mut child = cmd.spawn()?;
    let result = (|| {
        serde_json::to_writer(child.stdin.take().unwrap(), &settings)?;
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line)?;
        ensure!(
            line.starts_with("http://127.0.0.1:") && line.contains("/#"),
            "No se pudo abrir el panel de agentes"
        );
        Ok(line.trim().to_owned())
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    result
}

pub fn show(
    home: &Path,
    mcp: Option<&crate::mcp_http::Servers>,
    cancel: &AtomicBool,
    check: impl Fn() -> Result<()>,
) -> Result<String> {
    check()?;
    ensure!(!cancel.load(Ordering::Acquire), "Cancelado");
    let url = open(home)?;
    if let Some(server) = mcp.filter(|s| s.has_preview()) {
        if server.preview(&url, cancel, &check).is_ok() {
            return Ok(
                "Abrí Agentes en el panel de Linear. Disponible durante 30 minutos.".to_owned(),
            );
        }
        check()?;
    }
    ensure!(!cancel.load(Ordering::Acquire), "Cancelado");
    // Nunca incluir la clave temporal en mensajes, traspasos ni respuestas MCP.
    let opened = Command::new("/usr/bin/xdg-open")
        .arg(&url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Ok(mut process) = opened {
        std::thread::spawn(move || {
            let _ = process.wait();
        });
        return Ok(
            "Solicité abrir Agentes en el navegador del PC. El panel dura 30 minutos.".into(),
        );
    }
    Ok(
        "No pude abrir el navegador. En el PC ejecuta fh agents para obtener el enlace privado."
            .into(),
    )
}
