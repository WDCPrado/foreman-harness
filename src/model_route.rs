//! Selección determinista de modelos dentro del cliente elegido.
use anyhow::{bail, ensure, Result};

// Cada fila es (kind, modelo Codex, modelo Claude). Esta es la única tabla
// tanto para seleccionar como para validar y mostrar /models.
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

pub fn table(client: &str) -> Result<String> {
    let column = column(client)?;
    Ok(ROUTES
        .iter()
        .map(|(kind, models)| format!("{kind}: {}", models[column]))
        .collect::<Vec<_>>()
        .join("\n"))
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
            assert_eq!(table(client).unwrap(), lines.join("\n"));
        }
    }

    #[test]
    fn rechaza_clientes_tipos_y_modelos_fuera_de_la_lista() {
        for client in ["", "Codex", "claude ", "otro"] {
            assert!(model(client, "coordinator").is_err());
            assert!(table(client).is_err());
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
