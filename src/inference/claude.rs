use super::{check_stream_text, claude_result, json_event};
use anyhow::{bail, ensure, Result};
use serde_json::Value;

#[derive(Clone, Copy)]
enum Block {
    Text,
    Thinking,
    RedactedThinking,
}

#[derive(Default)]
pub(super) struct Stream {
    session_id: Option<String>,
    started: bool,
    ending: bool,
    stopped: bool,
    next_index: u64,
    active: Option<(u64, Block)>,
    text: String,
    summary_text: Option<String>,
    answer: Option<String>,
}

impl Stream {
    pub(super) fn event(
        &mut self,
        bytes: &[u8],
        emit: &mut dyn FnMut(&str),
        model_info: &mut dyn FnMut(&str),
    ) -> Result<()> {
        let value = json_event(bytes)?;
        ensure!(self.answer.is_none(), "Salida de inferencia inválida");
        ensure!(
            value["parent_tool_use_id"].is_null(),
            "Evento de inferencia no permitido"
        );
        let kind = value["type"].as_str();
        if matches!(kind, Some("stream_event" | "assistant" | "result"))
            || (self.session_id.is_some() && value.get("session_id").is_some())
        {
            ensure!(
                self.session_id.is_some()
                    && value["session_id"].as_str() == self.session_id.as_deref(),
                "Sesión de inferencia inválida"
            );
        }
        match kind {
            Some("system") => match value["subtype"].as_str() {
                Some("init") if self.session_id.is_none() => {
                    let id = value["session_id"]
                        .as_str()
                        .filter(|id| !id.trim().is_empty())
                        .ok_or_else(|| anyhow::anyhow!("Sesión de inferencia inválida"))?;
                    self.session_id = Some(id.to_owned());
                }
                Some("ui_invalidate" | "status" | "thinking_tokens") => (),
                _ => bail!("Evento de inferencia no permitido"),
            },
            Some("rate_limit_event") => (),
            Some("stream_event") => self.partial(&value["event"], emit, model_info)?,
            Some("assistant") if self.started => self.summary(&value)?,
            Some("result") if self.stopped => {
                let answer = claude_result(&value)?;
                ensure!(
                    self.text == answer
                        && self
                            .summary_text
                            .as_ref()
                            .is_none_or(|text| *text == answer),
                    "Salida de inferencia incoherente"
                );
                self.answer = Some(answer);
            }
            _ => bail!("Evento de inferencia no permitido"),
        }
        Ok(())
    }

    fn partial(
        &mut self,
        event: &Value,
        emit: &mut dyn FnMut(&str),
        model_info: &mut dyn FnMut(&str),
    ) -> Result<()> {
        ensure!(!self.stopped, "Salida de inferencia inválida");
        let index = event["index"].as_u64();
        match event["type"].as_str() {
            Some("message_start") if !self.started => {
                let message = &event["message"];
                ensure!(
                    message["role"] == "assistant"
                        && message["content"].as_array().is_some_and(Vec::is_empty),
                    "Evento de inferencia no permitido"
                );
                let model = message["model"]
                    .as_str()
                    .filter(|model| {
                        !model.is_empty()
                            && model.len() <= 96
                            && model.bytes().all(|b| {
                                b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')
                            })
                    })
                    .ok_or_else(|| anyhow::anyhow!("Modelo de inferencia inválido"))?;
                self.started = true;
                model_info(model);
            }
            Some("content_block_start")
                if self.started && !self.ending && self.active.is_none() =>
            {
                ensure!(
                    index == Some(self.next_index),
                    "Salida de inferencia inválida"
                );
                let block = &event["content_block"];
                let kind = match block["type"].as_str() {
                    Some("text") => {
                        self.text_delta(&block["text"], emit)?;
                        Block::Text
                    }
                    Some("thinking") => Block::Thinking,
                    Some("redacted_thinking") => Block::RedactedThinking,
                    _ => bail!("Evento de inferencia no permitido"),
                };
                self.active = Some((self.next_index, kind));
                self.next_index += 1;
            }
            Some("content_block_delta") => {
                let (_, kind) = self
                    .active
                    .filter(|(active, _)| index == Some(*active))
                    .ok_or_else(|| anyhow::anyhow!("Salida de inferencia inválida"))?;
                let delta = &event["delta"];
                match (kind, delta["type"].as_str()) {
                    (Block::Text, Some("text_delta")) => self.text_delta(&delta["text"], emit)?,
                    (Block::Thinking, Some("thinking_delta" | "signature_delta")) => (),
                    _ => bail!("Evento de inferencia no permitido"),
                }
            }
            Some("content_block_stop")
                if self.active.is_some_and(|(active, _)| index == Some(active)) =>
            {
                self.active = None;
            }
            Some("message_delta") if self.started && self.active.is_none() && !self.ending => {
                ensure!(
                    matches!(
                        event["delta"]["stop_reason"].as_str(),
                        Some("end_turn" | "stop_sequence")
                    ),
                    "Evento de inferencia no permitido"
                );
                self.ending = true;
            }
            Some("message_stop") if self.ending => self.stopped = true,
            _ => bail!("Evento de inferencia no permitido"),
        }
        Ok(())
    }

    fn text_delta(&mut self, value: &Value, emit: &mut dyn FnMut(&str)) -> Result<()> {
        let text = value
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("Salida de inferencia inválida"))?;
        if !text.is_empty() {
            check_stream_text(self.text.len(), text.len())?;
            self.text.push_str(text);
            emit(text);
        }
        Ok(())
    }

    fn summary(&mut self, value: &Value) -> Result<()> {
        let message = &value["message"];
        ensure!(
            value["error"].is_null() && message["role"] == "assistant",
            "Evento de inferencia no permitido"
        );
        let content = message["content"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("Salida de inferencia inválida"))?;
        for block in content {
            match block["type"].as_str() {
                Some("text") => {
                    let text = block["text"]
                        .as_str()
                        .ok_or_else(|| anyhow::anyhow!("Salida de inferencia inválida"))?;
                    let summary = self.summary_text.get_or_insert_with(String::new);
                    check_stream_text(summary.len(), text.len())?;
                    summary.push_str(text);
                }
                Some("thinking" | "redacted_thinking") => (),
                _ => bail!("Evento de inferencia no permitido"),
            }
        }
        Ok(())
    }

    pub(super) fn finish(self) -> Result<String> {
        self.answer
            .ok_or_else(|| anyhow::anyhow!("Salida de inferencia incompleta"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inference::MAX_OUTPUT;
    use serde_json::json;

    fn init() -> Value {
        json!({"type":"system","subtype":"init","session_id":"fixture"})
    }

    fn partial(event: Value) -> Value {
        json!({"type":"stream_event","session_id":"fixture","parent_tool_use_id":null,"event":event})
    }

    fn start(model: Value) -> Value {
        partial(
            json!({"type":"message_start","message":{"role":"assistant","content":[],"model":model}}),
        )
    }

    fn text_block(text: &str) -> Value {
        partial(
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":text}}),
        )
    }

    fn event(stream: &mut Stream, event: &Value) -> Result<()> {
        stream.event(&serde_json::to_vec(event)?, &mut |_| {}, &mut |_| {})
    }

    #[test]
    fn bloquea_eventos_ajenos_y_anidados_antes_de_emitir() {
        for (key, value) in [
            ("session_id", json!("otra")),
            ("session_id", Value::Null),
            ("parent_tool_use_id", json!("tool-ficticia")),
            ("parent_tool_use_id", json!(false)),
        ] {
            let mut stream = Stream::default();
            event(&mut stream, &init()).unwrap();
            event(&mut stream, &start(json!("claude-fixture"))).unwrap();
            event(&mut stream, &text_block("")).unwrap();
            let mut delta = partial(
                json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"ficticio"}}),
            );
            delta[key] = value;
            let mut emitted = Vec::new();
            let rejected = stream.event(
                &serde_json::to_vec(&delta).unwrap(),
                &mut |text| emitted.push(text.to_owned()),
                &mut |_| {},
            );
            assert!(rejected.is_err());
            assert!(emitted.is_empty());
        }
        let mut stream = Stream::default();
        assert!(event(&mut stream, &start(json!("claude-fixture"))).is_err());
        assert!(event(&mut stream, &json!({"type":"system","subtype":"init"})).is_err());
    }

    #[test]
    fn anuncia_una_vez_el_modelo_validado_de_la_sesion() {
        let boundary = "x".repeat(96);
        for (model, valid) in [
            (json!("Claude_2.1-fixture"), true),
            (json!(boundary), true),
            (json!("x".repeat(97)), false),
            (json!(""), false),
            (json!("claude\nfixture"), false),
            (json!("claudé"), false),
            (json!("claude/fixture"), false),
            (Value::Null, false),
        ] {
            let mut stream = Stream::default();
            event(&mut stream, &init()).unwrap();
            let mut models = Vec::new();
            let mut run = |value: &Value| {
                stream.event(
                    &serde_json::to_vec(value).unwrap(),
                    &mut |_| {},
                    &mut |name| models.push(name.to_owned()),
                )
            };
            let mut foreign = start(json!("claude-fixture"));
            foreign["session_id"] = json!("otra");
            assert!(run(&foreign).is_err());
            assert_eq!(run(&start(model.clone())).is_ok(), valid);
            assert!(run(&start(model.clone())).is_err());
            assert_eq!(
                models,
                if valid {
                    vec![model.as_str().unwrap()]
                } else {
                    vec![]
                }
            );
        }
    }

    #[test]
    fn limita_el_texto_por_bytes_antes_de_emitir_el_exceso() {
        let mut stream = Stream::default();
        event(&mut stream, &init()).unwrap();
        event(&mut stream, &start(json!("claude-fixture"))).unwrap();
        let mut emitted = 0;
        stream
            .event(
                &serde_json::to_vec(&text_block(&"é".repeat(MAX_OUTPUT / 2))).unwrap(),
                &mut |text| emitted += text.len(),
                &mut |_| {},
            )
            .unwrap();
        let delta = partial(
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"x"}}),
        );
        assert!(stream
            .event(
                &serde_json::to_vec(&delta).unwrap(),
                &mut |text| emitted += text.len(),
                &mut |_| {}
            )
            .is_err());
        assert_eq!(emitted, MAX_OUTPUT);
    }

    #[test]
    fn el_resultado_debe_cerrar_la_misma_sesion_y_coincidir_con_el_texto() {
        for (session, answer, valid) in [
            ("fixture", "  texto ficticio\n", true),
            ("otra", "  texto ficticio\n", false),
            ("fixture", "texto diferente", false),
        ] {
            let mut stream = Stream::default();
            let mut emitted = String::new();
            for value in [
                init(),
                start(json!("claude-fixture")),
                text_block("  texto"),
                partial(
                    json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":" ficticio\n"}}),
                ),
                json!({"type":"assistant","session_id":"fixture","message":{"role":"assistant","content":[{"type":"text","text":"  texto ficticio\n"}]}}),
                partial(json!({"type":"content_block_stop","index":0})),
                partial(json!({"type":"message_delta","delta":{"stop_reason":"end_turn"}})),
                partial(json!({"type":"message_stop"})),
            ] {
                stream
                    .event(
                        &serde_json::to_vec(&value).unwrap(),
                        &mut |text| emitted.push_str(text),
                        &mut |_| {},
                    )
                    .unwrap();
            }
            assert_eq!(emitted, "  texto ficticio\n");
            let result = json!({"type":"result","session_id":session,"subtype":"success",
                "is_error":false,"num_turns":1,"permission_denials":[],
                "usage":{"server_tool_use":{"web_search_requests":0}},"result":answer});
            assert_eq!(event(&mut stream, &result).is_ok(), valid);
            assert_eq!(
                stream.finish().ok().as_deref(),
                valid.then_some(emitted.as_str())
            );
        }
    }
}
