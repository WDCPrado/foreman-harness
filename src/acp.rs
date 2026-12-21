//! ACP v1. Un lector sigue atendiendo cancelaciones y permisos mientras trabaja el modelo.
use crate::orchestrator::{role, Activity, Session};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, BufRead, Read, Write},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::Duration,
};

fn send(message: Value) -> Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{message}")?;
    out.flush()?;
    Ok(())
}

fn reply(id: &Value, result: Value) -> Result<()> {
    send(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

fn error(id: &Value, code: i32, message: &str) -> Result<()> {
    send(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}))
}

pub fn token() -> Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}

type Pending = Mutex<Option<(String, mpsc::Sender<bool>)>>;

#[derive(Default)]
struct Turn {
    cancel: AtomicBool,
    pending: Pending,
    activity: Mutex<Option<String>>,
}

fn tool_kind(tool: &str) -> &'static str {
    match tool {
        "read-file" | "memory-read" | "project-note" => "read",
        "list-files" | "search-papers" => "search",
        "write-file" | "memory-propose" => "edit",
        "run-command" | "project-shell" => "execute",
        _ => "other",
    }
}

impl Turn {
    // Una llamada a la vez en esta sesión. El identificador de la actividad
    // nunca sirve como respuesta al permiso JSON-RPC, que lleva su propio ID.
    fn progress(&self, event: Activity<'_>) -> Result<Option<Value>> {
        let mut active = self.activity.lock().unwrap();
        let (title, kind) = match event {
            Activity::Model {
                kind: "coordinator",
                model,
                ..
            } => (format!("Coordinación · {model}"), "other"),
            Activity::Model { kind, model, .. } => {
                (format!("Subagente · {} · {model}", role(kind)), "other")
            }
            Activity::Tool { name, domain } => (
                if domain.is_empty() {
                    name.to_owned()
                } else {
                    format!("{name} · {domain}")
                },
                tool_kind(name),
            ),
            Activity::Finished { status, .. } => {
                return Ok(active.take().map(|id| {
                    json!({"sessionUpdate":"tool_call_update","toolCallId":id,
                    "status":if status=="ok" {"completed"}else{"failed"}})
                }));
            }
            Activity::Executing => {
                return Ok(active.as_ref().map(|id| {
                    json!({"sessionUpdate":"tool_call_update","toolCallId":id,"status":"in_progress"})
                }));
            }
            Activity::ModelInfo(_) | Activity::AnswerDelta(_) => return Ok(None),
        };
        let id = token()?;
        let status = if matches!(event, Activity::Tool { .. }) {
            "pending"
        } else {
            "in_progress"
        };
        let update = json!({"sessionUpdate":"tool_call","toolCallId":id,"title":title,"kind":kind,"status":status});
        *active = Some(id);
        Ok(Some(update))
    }

    fn resolve(&self, id: Option<&str>, allow: bool) {
        let mut pending = self.pending.lock().unwrap();
        if pending
            .as_ref()
            .is_some_and(|(key, _)| id.is_none_or(|id| key == id))
        {
            let _ = pending.take().unwrap().1.send(allow);
        }
    }
    fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
        self.resolve(None, false);
    }

    fn permission(&self, session: &str, tool: &str, title: &str, detail: &str) -> Result<bool> {
        let id = token()?;
        let kind = tool_kind(tool);
        let call_id = self
            .activity
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| id.clone());
        let allow = if tool == "permission-restore" {
            "Restaurar en este chat"
        } else {
            "Permitir una vez"
        };
        let call = json!({"toolCallId":call_id,"title":title,"kind":kind,"status":"pending",
            "content":[{"type":"content","content":{"type":"text","text":detail}}]});
        let (tx, rx) = mpsc::channel();
        *self.pending.lock().unwrap() = Some((id.clone(), tx));
        if self.cancel.load(Ordering::Acquire) {
            self.resolve(None, false);
            return Ok(false);
        }
        send(
            json!({"jsonrpc":"2.0","id":id,"method":"session/request_permission",
            "params":{"sessionId":session,"toolCall":call,"options":[
                {"optionId":"allow-once","kind":"allow_once","name":allow},
                {"optionId":"reject","kind":"reject_once","name":"Rechazar"}
            ]}}),
        )?;
        let permitted = rx.recv_timeout(Duration::from_secs(120)).unwrap_or(false);
        self.resolve(None, false);
        Ok(permitted && !self.cancel.load(Ordering::Acquire))
    }
}

fn message(session: &str, text: &str) -> Result<()> {
    send(
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,
        "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}}}),
    )
}

struct Chat {
    // Conexiones del canal. Ni la sesión de inferencia ni sus procesos las reciben.
    mcp: Arc<crate::mcp_http::Servers>,
    idle: Arc<Mutex<Option<Session>>>,
    turn: Arc<Turn>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Chat {
    fn request(&mut self, id: &Value, method: &str, params: &Value) -> Result<()> {
        let mut slot = self.idle.lock().unwrap();
        let session = slot.as_mut().context("Turno en curso")?;
        let sid = params["sessionId"].as_str().unwrap().to_owned();
        if method != "session/prompt" {
            let value = if method == "session/set_model" {
                &params["modelId"]
            } else {
                ensure!(params["configId"] == "model", "Configuración desconocida");
                &params["value"]
            };
            session.select(value.as_str().context("Modelo ausente")?)?;
            let options = session.options()?;
            return reply(id, json!({"configOptions":options["configOptions"]}));
        }
        let mut prompt = String::new();
        for block in params["prompt"].as_array().context("Falta el mensaje")? {
            ensure!(block["type"] == "text", "Solo se admite texto");
            prompt.push_str(block["text"].as_str().context("Se requiere texto")?);
        }
        ensure!(
            !prompt.trim().is_empty() && prompt.len() <= 65536,
            "Mensaje vacío o demasiado largo"
        );
        let mut session = slot.take().unwrap();
        let idle = self.idle.clone();
        let id = id.clone();
        self.turn = Arc::default();
        let turn = self.turn.clone();
        let mcp = self.mcp.clone();
        self.thread = Some(thread::spawn(move || {
            let text = prompt.trim();
            let (answer, changes) = if text == "/mcp" || text.starts_with("/mcp ") {
                let answer = mcp.inspect(text[4..].trim(), &turn.cancel, |name| {
                    turn.permission(
                        &sid,
                        "mcp-list",
                        &format!("Consultar catálogo local de {name}"),
                        "Contar las herramientas de la primera página. No se ejecutará ninguna.",
                    )
                });
                (answer, None)
            } else {
                let observer = turn.clone();
                let session_id = sid.clone();
                session.on_call = Some(Box::new(move |event| {
                    if let Ok(Some(update)) = observer.progress(event) {
                        if send(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session_id,"update":update}})).is_err() {
                            observer.cancel();
                        }
                    }
                }));
                let answer = session.prompt(
                    text,
                    &turn.cancel,
                    |tool, title, detail| turn.permission(&sid, tool, title, detail),
                    crate::inference::generate,
                );
                session.on_call = None;
                (answer, session.change_notice())
            };
            let mut ready = idle.lock().unwrap();
            *ready = Some(session);
            let (text, reason) =
                turn_response(answer, changes, turn.cancel.load(Ordering::Acquire));
            if let Some(text) = text {
                let _ = message(&sid, &text);
            }
            let _ = reply(&id, json!({"stopReason":reason}));
        }));
        Ok(())
    }
}

// Una cancelación puede interrumpir el siguiente paso sin deshacer el anterior.
pub(crate) fn turn_response(
    answer: Result<String>,
    changes: Option<String>,
    cancelled: bool,
) -> (Option<String>, &'static str) {
    if cancelled {
        return (changes, "cancelled");
    }
    let text=answer.unwrap_or_else(|_|{
        let notice=changes.map_or(String::new(),|note|format!("{note} "));
        format!("{notice}Foreman detuvo el turno. Revisa /status, los permisos y la configuración local.")
    });
    (Some(text), "end_turn")
}

#[derive(Default)]
struct Server {
    initialized: bool,
    chats: HashMap<String, Chat>,
}

impl Server {
    fn handle(&mut self, request: &Value) -> Result<()> {
        let method = request["method"].as_str();
        let id = &request["id"];
        let params = &request["params"];
        if request["jsonrpc"] != "2.0" {
            return error(&Value::Null, -32600, "Solicitud inválida");
        }
        if method.is_none() && request.get("method").is_none() && id.is_string() {
            let outcome = &request["result"]["outcome"];
            let allow = request.get("error").is_none()
                && outcome["outcome"] == "selected"
                && outcome["optionId"] == "allow-once";
            for chat in self.chats.values() {
                chat.turn.resolve(id.as_str(), allow);
            }
            return Ok(());
        }
        let sid = params["sessionId"].as_str().unwrap_or("");
        if request.get("id").is_none() {
            if method == Some("session/cancel") {
                if let Some(chat) = self.chats.get(sid) {
                    chat.turn.cancel();
                }
            }
            return Ok(());
        }
        ensure!(id.is_number() || id.is_string(), "ID inválido");
        match method {
            Some("initialize") => {
                ensure!(
                    params["protocolVersion"].as_u64().is_some_and(|n| n >= 1),
                    "Protocolo inválido"
                );
                self.initialized = true;
                reply(
                    id,
                    json!({"protocolVersion":1,"agentInfo":{"name":"foreman","title":"Foreman","version":env!("CARGO_PKG_VERSION")},
                    "agentCapabilities":{"loadSession":false,"promptCapabilities":{},"mcpCapabilities":{"http":true}},"authMethods":[]}),
                )
            }
            _ if !self.initialized => error(id, -32002, "Inicializa ACP primero"),
            Some("session/new") => {
                ensure!(self.chats.len() < 32, "Límite de sesiones");
                let cwd = Path::new(params["cwd"].as_str().context("Carpeta ausente")?);
                ensure!(cwd.is_absolute() && cwd.is_dir(), "Carpeta inválida");
                let session = Session::new(cwd.canonicalize()?)?;
                let mut options = session.options()?;
                let sid = token()?;
                options["sessionId"] = json!(sid);
                self.chats.insert(
                    sid,
                    Chat {
                        mcp: Arc::new(crate::mcp_http::Servers::from_acp(&params["mcpServers"])),
                        idle: Arc::new(Mutex::new(Some(session))),
                        turn: Arc::default(),
                        thread: None,
                    },
                );
                reply(id, options)
            }
            Some(
                method @ ("session/prompt" | "session/set_model" | "session/set_config_option"),
            ) => self
                .chats
                .get_mut(sid)
                .context("Sesión desconocida")?
                .request(id, method, params),
            _ => error(id, -32601, "Método no disponible"),
        }
    }
}

pub fn serve() -> Result<()> {
    let mut server = Server::default();
    let mut reader = io::stdin().lock();
    const LIMIT: u64 = 1024 * 1024;
    loop {
        let mut buffer = Vec::new();
        if reader
            .by_ref()
            .take(LIMIT + 1)
            .read_until(b'\n', &mut buffer)?
            == 0
        {
            break;
        }
        if buffer.len() as u64 > LIMIT {
            if buffer.last() != Some(&b'\n') {
                reader.skip_until(b'\n')?;
            }
            error(&Value::Null, -32600, "Solicitud demasiado grande")?;
            continue;
        }
        match serde_json::from_slice::<Value>(&buffer) {
            Ok(req) => {
                if server.handle(&req).is_err() {
                    error(
                        &req["id"],
                        -32602,
                        "Revisa la sesión, el perfil local y los parámetros",
                    )?;
                }
            }
            Err(_) => error(&Value::Null, -32700, "JSON inválido")?,
        }
    }
    for chat in server.chats.values() {
        chat.turn.cancel();
    }
    for chat in server.chats.into_values() {
        if let Some(handle) = chat.thread {
            let _ = handle.join();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acp_distingue_solicitar_e_iniciar_y_mantiene_el_identificador() {
        let turn = Turn::default();
        let update = |event| turn.progress(event).unwrap().unwrap();
        let finished = |status| Activity::Finished {
            status,
            elapsed: Duration::ZERO,
        };
        let ask = update(Activity::Tool {
            name: "memory-read",
            domain: "software",
        });
        assert_eq!(ask["status"], "pending");
        let denied = update(finished("blocked"));
        assert_eq!(denied["status"], "failed");
        assert_eq!(denied["toolCallId"], ask["toolCallId"]);
        let tool = update(Activity::Tool {
            name: "project-shell",
            domain: "software",
        });
        let start = update(Activity::Executing);
        assert_eq!(start["status"], "in_progress");
        assert_eq!(start["toolCallId"], tool["toolCallId"]);
        assert_eq!(update(finished("ok"))["status"], "completed");
        let agent = update(Activity::Model {
            job: &Value::Null,
            kind: "tests",
            model: "sonnet",
        });
        assert_eq!(agent["title"], "Subagente · Pruebas · sonnet");
        assert_ne!(agent["toolCallId"], tool["toolCallId"]);
        assert!(turn
            .progress(Activity::AnswerDelta("privado"))
            .unwrap()
            .is_none());
        assert_eq!(agent["toolCallId"], update(finished("ok"))["toolCallId"]);
    }

    #[test]
    fn solo_resuelve_el_permiso_pendiente_con_su_id_y_una_vez() {
        let turn = Turn::default();
        let (tx, rx) = mpsc::channel();
        *turn.pending.lock().unwrap() = Some(("correcto".into(), tx));
        turn.resolve(Some("ajeno"), true);
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        turn.resolve(Some("correcto"), false);
        turn.resolve(Some("correcto"), true);
        assert!(!rx.recv().unwrap());
        assert!(rx.recv().is_err());
    }

    #[test]
    fn cancelar_desbloquea_el_permiso_y_un_si_tardio_no_lo_reabre() {
        let turn = Turn::default();
        let (tx, rx) = mpsc::channel();
        *turn.pending.lock().unwrap() = Some(("turno".into(), tx));
        turn.cancel();
        turn.resolve(Some("turno"), true);
        assert_eq!(rx.try_recv(), Ok(false));
        assert!(turn.cancel.load(Ordering::Acquire));
    }
}
