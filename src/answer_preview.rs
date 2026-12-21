//! Vista provisional de la cadena "text" de answer. La única respuesta
//! definitiva sigue siendo la que valida y devuelve el motor al cerrar el turno.
use regex::Regex;
use serde::Deserialize;
use std::sync::LazyLock;

#[derive(Default)]
pub(super) struct Preview {
    pending: String,
    in_text: bool,
    closed: bool,
}

impl Preview {
    pub fn push(&mut self, part: &str) -> Option<String> {
        if self.closed {
            return None;
        }
        self.pending.push_str(part);
        if !self.in_text {
            // Si la forma o el orden son distintos, esperar la decisión completa.
            static START: LazyLock<Regex> = LazyLock::new(|| {
                Regex::new(
                    r#"^\s*(?:```json\s*)?\{\s*"action"\s*:\s*"answer"\s*,\s*"text"\s*:\s*""#,
                )
                .unwrap()
            });
            let Some(open) = START.find(&self.pending) else {
                if self.pending.len() > 256 {
                    self.closed = true;
                    self.pending.clear();
                }
                return None;
            };
            self.pending.drain(..open.end());
            self.in_text = true;
        }
        // Decodificar solo una cadena, nunca los campos que puedan seguirla.
        // Se conserva el fragmento si termina dentro de un escape (incluido UTF-16).
        let mut literal = String::from("\"");
        literal.push_str(&self.pending);
        let text = if let Ok(text) =
            String::deserialize(&mut serde_json::Deserializer::from_str(&literal))
        {
            self.closed = true;
            text
        } else {
            literal.push('"');
            let Ok(text) = serde_json::from_str::<String>(&literal) else {
                // Evitar acumular y volver a analizar una cadena inválida sin límite.
                if self.pending.len() > 4096 {
                    self.closed = true;
                    self.pending.clear();
                }
                return None;
            };
            text
        };
        self.pending.clear();
        (!text.is_empty()).then_some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_se_revela_texto_de_answer_en_cualquier_corte() {
        for (raw, expected) in [
            (
                r#"{"action":"answer","text":"Hola\n\"sí\" \ud83d\ude00"}"#,
                "Hola\n\"sí\" 😀",
            ),
            (r#"{"action":"tool","input":{"text":"oculto"}}"#, ""),
            (r#"{"action":"delegate","task":"oculto"}"#, ""),
            (
                r#"{"action":"answer","text":"fin","extra":"oculto"}"#,
                "fin",
            ),
            (r#"{"text":"oculto","action":"tool"}"#, ""),
            ("texto sin validar", ""),
        ] {
            let mut p = Preview::default();
            let emitted: String = raw.chars().filter_map(|c| p.push(&c.to_string())).collect();
            assert_eq!(emitted, expected);
        }
    }
}
