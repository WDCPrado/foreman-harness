//! Una conversación efímera de app-server por llamada. Sin puertos ni daemon.
//! El CLI exec entrega solo mensajes completos. Aquí se aceptan únicamente
//! fragmentos de un mensaje final, ligados al hilo, turno y elemento esperados.
use super::json_event;
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};

const INVALID: &str = "Evento de inferencia no permitido";

fn send(out: &mut Vec<u8>, value: Value) {
    out.extend(value.to_string().as_bytes());
    out.push(b'\n');
}

pub(super) fn initialize() -> Vec<u8> {
    let mut input = Vec::new();
    send(
        &mut input,
        json!({"id":1,"method":"initialize","params":{
            "clientInfo":{"name":"foreman","version":env!("CARGO_PKG_VERSION")},
            "capabilities":{"experimentalApi":false}
        }}),
    );
    input
}

pub(super) struct Stream<'a> {
    model: &'a str,
    prompt: &'a str,
    next: u64,
    thread: String,
    turn: String,
    item: Option<String>,
    answer: String,
    closed: bool,
    done: bool,
}

impl<'a> Stream<'a> {
    pub fn new(model: &'a str, prompt: &'a str) -> Self {
        Self {
            model,
            prompt,
            next: 1,
            thread: String::new(),
            turn: String::new(),
            item: None,
            answer: String::new(),
            closed: false,
            done: false,
        }
    }

    fn response(&mut self, v: &Value, out: &mut Vec<u8>) -> Result<()> {
        ensure!(
            v["id"] == self.next && v.get("method").is_none() && v["result"].is_object(),
            INVALID
        );
        let r = &v["result"];
        match self.next {
            1 => {
                send(out, json!({"method":"initialized","params":{}}));
                send(
                    out,
                    json!({"id":2,"method":"thread/start","params":{
                        "model":self.model,"ephemeral":true,"sandbox":"read-only","approvalPolicy":"never","cwd":"/work"
                    }}),
                );
            }
            2 => {
                ensure!(
                    r["model"] == self.model
                        && r["thread"]["ephemeral"] == true
                        && r["cwd"] == "/work"
                        && r["sandbox"]["type"] == "readOnly"
                        && r["sandbox"]["networkAccess"] == false
                        && r["approvalPolicy"] == "never"
                        && r["instructionSources"] == json!([]),
                    INVALID
                );
                self.thread = id(&r["thread"])?;
                send(
                    out,
                    json!({"id":3,"method":"turn/start","params":{
                        "threadId":self.thread,"input":[{"type":"text","text":self.prompt}]
                    }}),
                );
            }
            3 => {
                self.validate_items(&r["turn"])?;
                self.turn = id(&r["turn"])?;
            }
            _ => bail!(INVALID),
        }
        self.next += 1;
        Ok(())
    }

    // Algunas versiones reiteran los elementos con el estado del turno.
    // Aceptar solo los mismos tipos que en los eventos individuales.
    fn validate_items(&self, turn: &Value) -> Result<()> {
        if let Some(items) = turn.get("items") {
            for item in items.as_array().context(INVALID)? {
                match item["type"].as_str() {
                    Some("userMessage" | "reasoning") => (),
                    Some("agentMessage") => ensure!(
                        self.closed
                            && item["phase"] == "final_answer"
                            && self.item.as_ref() == Some(&id(item)?)
                            && item["text"] == self.answer,
                        INVALID
                    ),
                    _ => bail!(INVALID),
                }
            }
        }
        Ok(())
    }

    pub fn event(
        &mut self,
        line: &[u8],
        out: &mut Vec<u8>,
        emit: &mut dyn FnMut(&str),
    ) -> Result<bool> {
        let v = json_event(line)?;
        ensure!(v.get("error").is_none(), INVALID);
        if v.get("id").is_some() {
            self.response(&v, out)?;
            return Ok(false);
        }
        let method = v["method"].as_str().context(INVALID)?;
        let p = &v["params"];
        match method {
            "configWarning"
            | "remoteControl/status/changed"
            | "thread/started"
            | "thread/status/changed"
            | "thread/tokenUsage/updated"
            | "account/updated"
            | "account/rateLimits/updated" => return Ok(self.done),
            _ => (),
        }
        ensure!(
            !self.done && self.next == 4 && p["threadId"] == self.thread,
            INVALID
        );
        match method {
            "turn/started" | "turn/completed" => {
                ensure!(p["turn"]["id"] == self.turn, INVALID);
                self.validate_items(&p["turn"])?;
                if method == "turn/completed" {
                    ensure!(
                        self.closed
                            && p["turn"]["status"] == "completed"
                            && p["turn"]["error"].is_null(),
                        INVALID
                    );
                    self.done = true;
                }
            }
            "item/started" | "item/completed" => {
                let item = &p["item"];
                ensure!(p["turnId"] == self.turn, INVALID);
                match item["type"].as_str() {
                    Some("reasoning" | "userMessage") => (),
                    Some("agentMessage") if item["phase"] == "final_answer" && !self.closed => {
                        if method == "item/started" {
                            ensure!(self.item.is_none(), INVALID);
                            self.item = Some(id(item)?);
                        } else {
                            ensure!(
                                self.item.as_ref() == Some(&id(item)?)
                                    && item["text"] == self.answer,
                                INVALID
                            );
                            self.closed = true;
                        }
                    }
                    _ => bail!(INVALID),
                }
            }
            "item/agentMessage/delta" => {
                ensure!(
                    !self.closed
                        && p["turnId"] == self.turn
                        && self.item.is_some()
                        && self.item.as_deref() == p["itemId"].as_str(),
                    INVALID
                );
                let delta = p["delta"].as_str().context(INVALID)?;
                super::check_stream_text(self.answer.len(), delta.len())?;
                self.answer.push_str(delta);
                emit(delta);
            }
            "item/reasoning/summaryTextDelta"
            | "item/reasoning/summaryPartAdded"
            | "item/reasoning/textDelta" => (),
            _ => bail!(INVALID),
        }
        Ok(self.done)
    }

    pub fn finish(self) -> Result<String> {
        ensure!(
            self.done && !self.answer.trim().is_empty(),
            "Salida de inferencia incompleta"
        );
        Ok(self.answer)
    }
}

fn id(value: &Value) -> Result<String> {
    Ok(value["id"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .context(INVALID)?
        .to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accept(stream: &mut Stream<'_>, packet: Value, text: &mut String) -> Result<bool> {
        stream.event(
            &serde_json::to_vec(&packet)?,
            &mut Vec::new(),
            &mut |delta| text.push_str(delta),
        )
    }
    fn start() -> Stream<'static> {
        let mut s = Stream::new("modelo", "prueba");
        let mut text = String::new();
        for packet in [
            json!({"id":1,"result":{}}),
            json!({"id":2,"result":{"thread":{"id":"h","ephemeral":true},"cwd":"/work","model":"modelo","sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"never","instructionSources":[]}}),
            json!({"id":3,"result":{"turn":{"id":"t","items":[]}}}),
            json!({"method":"item/started","params":{"threadId":"h","turnId":"t","item":{"id":"i","phase":"final_answer","type":"agentMessage"}}}),
        ] {
            assert!(!accept(&mut s, packet, &mut text).unwrap());
        }
        assert!(text.is_empty());
        s
    }
    #[test]
    fn solo_muestra_el_mensaje_final_del_hilo_turno_y_elemento_activos() {
        let mut s = start();
        let mut text = String::new();
        let delta = json!({"method":"item/agentMessage/delta","params":{"threadId":"h","turnId":"t","itemId":"i","delta":"listo"}});
        for id in ["threadId", "turnId", "itemId"] {
            let mut other = delta.clone();
            other["params"][id] = json!("ajeno");
            assert!(accept(&mut start(), other, &mut text).is_err());
        }
        accept(&mut s,json!({"method":"item/reasoning/textDelta","params":{"threadId":"h","turnId":"t","delta":"oculto"}}),&mut text).unwrap();
        assert!(text.is_empty());
        assert!(!accept(&mut s, delta, &mut text).unwrap());
        assert_eq!(text, "listo");
        let item = json!({"id":"i","type":"agentMessage","phase":"final_answer","text":"listo"});
        accept(
            &mut s,
            json!({"method":"item/completed","params":{"threadId":"h","turnId":"t","item":item}}),
            &mut text,
        )
        .unwrap();
        assert!(accept(&mut s,json!({"method":"turn/completed","params":{"threadId":"h","turn":{"id":"t","status":"completed","items":[item]}}}),&mut text).unwrap());
        assert_eq!(s.finish().unwrap(), "listo");
    }
    #[test]
    fn ni_herramientas_ni_cierre_incoherente_validan_una_respuesta() {
        for packet in [
            json!({"method":"item/started","params":{"threadId":"h","turnId":"t","item":{"type":"commandExecution"}}}),
            json!({"method":"item/completed","params":{"threadId":"h","turnId":"t","item":{"id":"i","type":"agentMessage","phase":"final_answer","text":"otro"}}}),
            json!({"method":"turn/started","params":{"threadId":"h","turn":{"id":"t","items":[{"type":"commandExecution"}]}}}),
        ] {
            let mut s = start();
            let mut text = String::new();
            assert!(accept(&mut s, packet, &mut text).is_err());
            assert!(s.finish().is_err() && text.is_empty());
        }
    }
}
