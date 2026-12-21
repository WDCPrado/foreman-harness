//! Pruebas de utilidad de las adaptaciones de Foreman.
use anyhow::Result;
use serde_json::{json, Value};

#[cfg(test)]
fn compare(
    _targets: &[(String, String)],
    _cases: &[Value],
    _addition: &str,
    _generate: &mut dyn FnMut(&str, &str, &str) -> Result<String>,
) -> Value {
    json!({})
}

#[cfg(test)]
#[path = "trials_tests.rs"]
mod tests;

#[cfg(test)]
fn apply(
    _home: &std::path::Path,
    _plan: &Value,
    _targets: &[(String, String)],
    _generate: &mut dyn FnMut(&str, &str, &str) -> Result<String>,
) -> Result<Value> {
    Ok(json!({}))
}

#[cfg(test)]
fn instructions(_home: &std::path::Path, _client: &str) -> Result<String> {
    Ok(String::new())
}

#[cfg(test)]
mod lifecycle {
    use super::*;
    use tempfile::tempdir;

    fn hook(text: &str) -> Value {
        json!({"kind":"hook","name":"comprobar","instruction":text,
            "cases":[{"prompt":"documentado","expect":"sí"},{"prompt":"faltan datos","expect":"esperar","rare":true}]})
    }

    #[test]
    fn la_regla_sigue_donde_resuelve_el_caso_raro_y_sale_solo_cuando_sobra_en_ambos() -> Result<()>
    {
        let home = tempdir()?;
        let targets = [
            ("codex".to_owned(), "gpt-6.3-astra".to_owned()),
            ("claude".to_owned(), "opus".to_owned()),
        ];
        let run = |text: &str, claude: &str| {
            apply(
                home.path(),
                &hook(text),
                &targets,
                &mut |client, _, prompt| {
                    if client == "codex" || prompt.contains("revisar evidencia") {
                        return Ok(r#"["sí","esperar"]"#.into());
                    }
                    Ok(claude.to_owned())
                },
            )
        };
        let benefit = r#"["sí","sí"]"#;
        assert_eq!(
            run("revisar evidencia", benefit)?["active"],
            json!(["claude"])
        );
        assert!(instructions(home.path(), "codex")?.is_empty());
        assert!(instructions(home.path(), "claude")?.contains("revisar evidencia"));
        assert_eq!(run("otra versión", benefit)?["decision"], "revise");
        assert!(!instructions(home.path(), "claude")?.contains("otra versión"));
        assert_eq!(
            run("revisar evidencia", "incompleto")?["decision"],
            "observe"
        );
        assert!(instructions(home.path(), "claude")?.contains("revisar evidencia"));
        assert_eq!(
            run("revisar evidencia", r#"["sí","esperar"]"#)?["decision"],
            "retire"
        );
        assert!(instructions(home.path(), "claude")?.is_empty());
        Ok(())
    }
}
