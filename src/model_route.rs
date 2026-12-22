//! Selección determinista de modelos dentro del cliente elegido.
mod catalog;
use anyhow::{bail, ensure, Context, Result};
pub(crate) use catalog::{choices, effort_levels, valid_id, Choice};
use serde_json::{json, Value};
use std::path::Path;

// Asignaciones base por tarea. También sirven para arrancar sin caché del CLI.
const ROUTES: [(&str, [&str; 2]); 5] = [
    ("coordinator", ["gpt-6.3-astra", "opus"]),
    ("research", ["gpt-6-luna", "haiku"]),
    ("implement", ["gpt-6.2-sol", "sonnet"]),
    ("tests", ["gpt-6.1-sol", "sonnet"]),
    ("review", ["gpt-6.3-astra", "opus"]),
];

fn column(client: &str) -> Result<usize> {
    match client {
        "codex" => Ok(0),
        "claude" => Ok(1),
        _ => bail!("Cliente de inferencia no permitido"),
    }
}

pub fn is_delegate(kind: &str) -> bool {
    kind != "coordinator" && ROUTES.iter().any(|(name, _)| *name == kind)
}

pub fn model(client: &str, kind: &str) -> Result<&'static str> {
    let column = column(client)?;
    ROUTES
        .iter()
        .find(|(name, _)| *name == kind)
        .map(|(_, models)| models[column])
        .ok_or_else(|| anyhow::anyhow!("Tipo de inferencia no permitido"))
}

// Los nombres locales solo seleccionan identificadores que el adaptador ya conoce.
pub fn overrides(home: &Path, domain: &str) -> Result<Value> {
    let folder = crate::domains::memory_folder(home, domain)?;
    let path = folder.join("models.json");
    if !crate::safe::file_exists(&path)? {
        return Ok(json!({}));
    }
    let data: Value = serde_json::from_str(&crate::domains::text(&path)?)?;
    for (client, rows) in data.as_object().context("Revisa models.json")? {
        column(client)?;
        for (kind, value) in rows.as_object().context("Faltan las asignaciones")? {
            model(client, kind)?;
            validate(client, value.as_str().context("Modelo inválido")?)?;
        }
    }
    Ok(data)
}

pub fn assignments(home: &Path, client: &str, domains: &Value) -> Result<Value> {
    let rules = domains
        .as_array()
        .context("Dominios inválidos")?
        .iter()
        .map(|id| overrides(home, id.as_str().context("Dominio inválido")?))
        .collect::<Result<Vec<_>>>()?;
    let mut map = json!({});
    for (kind, _) in ROUTES {
        let fallback = model(client, kind)?;
        // Cada dominio sin preferencia hereda la base. Un empate no depende del orden.
        let mut options = rules
            .iter()
            .map(|r| r[client][kind].as_str().unwrap_or(fallback));
        let first = options.next().unwrap_or(fallback);
        map[kind] = json!(if options.all(|v| v == first) {
            first
        } else {
            fallback
        });
    }
    Ok(map)
}

pub fn scoped_table(choices: &Value) -> String {
    ROUTES
        .iter()
        .map(|(kind, _)| format!("{kind}: {}", choices[*kind].as_str().unwrap()))
        .collect::<Vec<_>>()
        .join("\n")
}

// La configuración de delegados sigue restringida a ROUTES. Solo la elección
// interactiva puede añadir un modelo procedente del catálogo público del CLI.
pub(crate) fn validate_runtime(client: &str, model: &str) -> Result<()> {
    ensure!(
        choices(client).iter().any(|c| c.matches(model)),
        "Modelo de inferencia no permitido para el cliente"
    );
    Ok(())
}

pub(crate) fn validate(client: &str, model: &str) -> Result<()> {
    let column = column(client)?;
    ensure!(
        ROUTES.iter().any(|(_, models)| models[column] == model),
        "Modelo de inferencia no permitido para el cliente"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Tabla de decisión literal del contrato, independiente de ROUTES.
    #[test]
    fn seleccion_y_tabla_del_cliente_son_exactas() {
        for (client, expected) in [
            (
                "codex",
                [
                    "gpt-6.3-astra",
                    "gpt-6-luna",
                    "gpt-6.2-sol",
                    "gpt-6.1-sol",
                    "gpt-6.3-astra",
                ],
            ),
            ("claude", ["opus", "haiku", "sonnet", "sonnet", "opus"]),
        ] {
            let kinds = ["coordinator", "research", "implement", "tests", "review"];
            for (kind, expected) in kinds.iter().zip(expected) {
                assert_eq!(model(client, kind).unwrap(), expected);
                validate(client, expected).unwrap();
            }
            let lines: Vec<_> = kinds
                .iter()
                .zip(expected)
                .map(|(kind, model)| format!("{kind}: {model}"))
                .collect();
            let rows = assignments(Path::new("/"), client, &json!([])).unwrap();
            assert_eq!(scoped_table(&rows), lines.join("\n"));
        }
    }

    #[test]
    fn rechaza_clientes_tipos_y_modelos_fuera_de_la_lista() {
        for client in ["", "Codex", "claude ", "otro"] {
            assert!(model(client, "coordinator").is_err());
            assert!(validate(client, "opus").is_err());
        }
        for client in ["codex", "claude"] {
            for kind in ["", "research ", "Research", "software", "delegate"] {
                assert!(model(client, kind).is_err());
            }
            for model in ["", "--help", "--model=opus", "opus\0", "gpt-6.3-astra "] {
                assert!(validate(client, model).is_err());
            }
        }
        for model in ["opus", "haiku", "sonnet"] {
            assert!(validate("codex", model).is_err());
        }
        for model in ["gpt-6.3-astra", "gpt-6-luna", "gpt-6.2-sol", "gpt-6.1-sol"] {
            assert!(validate("claude", model).is_err());
        }
    }
}
