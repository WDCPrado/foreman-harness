//! ACP v1. Un lector sigue atendiendo cancelaciones y permisos mientras trabaja el modelo.
use crate::orchestrator::{role, Activity, Session};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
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

fn invalid_params(id: &Value) -> Result<()> {
    error(
        id,
        -32602,
        "Revisa la sesión, el perfil local y los parámetros",
    )
}

pub fn token() -> Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}

pub fn work_id() -> Result<String> {
    Ok(format!("ACP-{}", token()?))
}

// Un equipo externo puede usar la clave ACP. Solo el token distingue un chat automático.
pub fn automatic(work: &str) -> bool {
    work.strip_prefix("ACP-")
        .is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

const IDLE: Duration = Duration::from_millis(100);

type Pending = Mutex<Option<(String, mpsc::Sender<Option<String>>)>>;

#[derive(Default)]
struct Turn {
    cancel: AtomicBool,
    pending: Pending,
    question: Mutex<Option<(String, mpsc::Sender<Option<Value>>)>>,
    activity: Mutex<Option<Progress>>,
    coordinator: AtomicBool,
}

fn tool_kind(tool: &str) -> &'static str {
    match tool {
        "read-file" | "memory-read" | "general-read" | "project-note" => "read",
        "list-files" | "search-papers" => "search",
        "write-file" | "memory-propose" => "edit",
        "run-command" | "project-shell" => "execute",
        _ => "other",
    }
}

struct Progress {
    id: String,
    title: String,
    model_context: Option<(&'static str, String)>,
}

// IDs de configuración, nunca texto libre ni campos del trabajo.
fn safe_label(value: &str) -> String {
    if value.is_empty()
        || value.len() > 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return String::new();
    }
    match value {
        "entry" => "Inicio".into(),
        "workspace" => "Entorno local".into(),
        "contract" => "Contrato".into(),
        "red" => "Prueba inicial".into(),
        "implement" => "Implementación".into(),
        "tests" => "Pruebas".into(),
        "review" => "Revisión".into(),
        "research" => "Investigación".into(),
        "pr" => "Seguimiento".into(),
        _ => {
            let mut label = value.replace(['-', '_'], " ");
            label[..1].make_ascii_uppercase();
            label
        }
    }
}

fn model_title(role: &str, model: &str, step: &str) -> String {
    let model = if model.len() <= 96
        && !model.is_empty()
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b))
    {
        model
    } else {
        "Modelo"
    };
    let title = if role == "Coordinación" {
        format!("{role} · {model}")
    } else {
        format!("Subagente · {role} · {model}")
    };
    if step.is_empty() {
        title
    } else {
        format!("{title} · {step}")
    }
}

impl Turn {
    // Una llamada a la vez; el permiso siempre lleva su propio ID JSON-RPC.
    fn progress(&self, event: Activity<'_>) -> Result<Option<Value>> {
        let mut active = self.activity.lock().unwrap();
        let (title, kind, context, status) = match event {
            Activity::Model { job, kind, model } => {
                if kind == "coordinator" && self.coordinator.swap(true, Ordering::AcqRel) {
                    return Ok(None);
                }
                let step = safe_label(job["step"].as_str().unwrap_or_default());
                (
                    model_title(role(kind), model, &step),
                    "other",
                    Some((role(kind), step)),
                    "in_progress",
                )
            }
            Activity::Tool {
                name,
                domain,
                label,
            } => {
                let domain = safe_label(domain);
                let title = if domain.is_empty() {
                    label.to_owned()
                } else {
                    format!("{label} · {domain}")
                };
                (title, tool_kind(name), None, "pending")
            }
            Activity::Compacted(count) => {
                return Ok(Some(
                    json!({"sessionUpdate":"tool_call","toolCallId":token()?,
                    "title":format!("Contexto compactado · {count} resultados"),"kind":"other","status":"completed"}),
                ));
            }
            Activity::Finished {
                status,
                elapsed,
                detail,
            } => {
                return Ok(active.take().map(|call| {
                    let duration = if elapsed.as_secs() == 0 {
                        format!("{} ms", elapsed.as_millis())
                    } else {
                        format!("{:.1} s", elapsed.as_secs_f32())
                    };
                    let summary = detail.as_deref().unwrap_or(match status {
                        "ok" => "Listo",
                        "blocked" => "Bloqueado",
                        "cancelled" => "Cancelado",
                        "applied_unverified" => "Aplicado sin verificar",
                        _ => "Falló",
                    });
                    let title = format!("{} · {summary} · {duration}", call.title);
                    json!({"sessionUpdate":"tool_call_update","toolCallId":call.id,"title":title,
                        "status":if status=="ok" {"completed"}else{"failed"}})
                }));
            }
            Activity::Executing => {
                return Ok(active.as_ref().map(|call| {
                    json!({"sessionUpdate":"tool_call_update",
                    "toolCallId":call.id,"status":"in_progress"})
                }));
            }
            Activity::ModelInfo(model) => {
                return Ok(active.as_mut().and_then(|call| {
                    let (role, step) = call.model_context.as_ref()?;
                    call.title = model_title(role, model, step);
                    Some(json!({"sessionUpdate":"tool_call_update","toolCallId":call.id,"title":call.title}))
                }));
            }
            Activity::AnswerDelta(_) => return Ok(None),
        };
        let id = token()?;
        let update = json!({"sessionUpdate":"tool_call","toolCallId":id,"title":title,"kind":kind,"status":status});
        *active = Some(Progress {
            id,
            title,
            model_context: context,
        });
        Ok(Some(update))
    }

    fn resolve(&self, id: Option<&str>, choice: Option<&str>) {
        let mut pending = self.pending.lock().unwrap();
        if pending
            .as_ref()
            .is_some_and(|(key, _)| id.is_none_or(|id| key == id))
        {
            let _ = pending.take().unwrap().1.send(choice.map(str::to_owned));
        }
    }
    fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
        self.resolve(None, None);
        self.resolve_question(None, None);
    }

    fn resolve_question(&self, id: Option<&str>, result: Option<&Value>) {
        let mut pending = self.question.lock().unwrap();
        if pending
            .as_ref()
            .is_some_and(|(key, _)| id.is_none_or(|id| key == id))
        {
            let _ = pending.take().unwrap().1.send(result.cloned());
        }
    }

    fn permission(&self, session: &str, tool: &str, title: &str, detail: &str) -> Result<bool> {
        let id = token()?;
        let kind = tool_kind(tool);
        let call_id = self
            .activity
            .lock()
            .unwrap()
            .as_ref()
            .map(|call| call.id.clone())
            .unwrap_or_else(|| id.clone());
        let allow = if tool == "permission-restore" {
            "Restaurar en este chat"
        } else {
            "Permitir una vez"
        };
        let call = json!({"toolCallId":call_id,"title":title,"kind":kind,"status":"pending",
            "content":[{"type":"content","content":{"type":"text","text":detail}}]});
        let options = json!([
            {"optionId":"allow-once","kind":"allow_once","name":allow},
            {"optionId":"reject","kind":"reject_once","name":"Rechazar"}
        ]);
        Ok(self
            .ask(session, id, call, &options, &mut || false)?
            .as_deref()
            == Some("allow-once"))
    }

    fn ask(
        &self,
        session: &str,
        id: String,
        call: Value,
        options: &Value,
        withdrawn: &mut dyn FnMut() -> bool,
    ) -> Result<Option<String>> {
        let (tx, rx) = mpsc::channel();
        *self.pending.lock().unwrap() = Some((id.clone(), tx));
        if self.cancel.load(Ordering::Acquire) {
            self.resolve(None, None);
            return Ok(None);
        }
        send(
            json!({"jsonrpc":"2.0","id":&id,"method":"session/request_permission",
            "params":{"sessionId":session,"toolCall":call,"options":options}}),
        )?;
        // Cancelar el turno o cerrar la conexión libera la espera.
        let choice = wait(&rx, &id, withdrawn);
        self.resolve(None, None);
        Ok(choice.filter(|_| !self.cancel.load(Ordering::Acquire)))
    }
}

// La espera dura hasta que respondan, cancelen el turno, cierren la conexión o
// el CLI retire la solicitud.
fn wait<T>(
    rx: &mpsc::Receiver<Option<T>>,
    id: &str,
    withdrawn: &mut dyn FnMut() -> bool,
) -> Option<T> {
    loop {
        match rx.recv_timeout(IDLE) {
            Ok(choice) => return choice,
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(mpsc::RecvTimeoutError::Timeout) if withdrawn() => {
                let _ = send(json!({"jsonrpc":"2.0","method":"$/cancel_request",
                    "params":{"requestId":id}}));
                return None;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => (),
        }
    }
}

// No sustituir el valor de una opción: el adaptador necesita la misma
// respuesta que ofreció. Los enlaces con credenciales no son formularios.
fn public_form(value: &mut Value) -> bool {
    match value {
        Value::Object(fields) => {
            if fields
                .get("_meta")
                .is_some_and(|v| v["codex"]["isSecret"] == true)
            {
                return false;
            }
            fields.remove("_meta");
            // No confundir una propiedad llamada «default» con el valor
            // inicial de una pregunta.
            if fields.get("type").is_some_and(Value::is_string) {
                fields.remove("default");
            }
            fields.values_mut().all(public_form)
        }
        Value::Array(values) => values.iter_mut().all(public_form),
        Value::String(text) => {
            let text = text.to_ascii_lowercase();
            !(text.contains("https://") || text.contains("http://"))
                || !text
                    .split_whitespace()
                    .any(|word| word.contains("://") && word.contains(['?', '#', '@']))
        }
        _ => true,
    }
}

// En una pregunta del propio CLI conservamos las opciones que ofreció.
// Solo se intercambian identificadores locales con la interfaz.
pub(crate) struct ClientUi<'a> {
    pub servers: &'a crate::mcp_http::Servers,
    turn: &'a Turn,
    sid: &'a str,
    form: bool,
    pub subagents: bool,
}
impl ClientUi<'_> {
    pub fn supports_form(ui: Option<&Self>) -> bool {
        ui.is_some_and(|ui| ui.form)
    }

    pub fn question(
        ui: Option<&Self>,
        params: &Value,
        withdrawn: &mut dyn FnMut() -> bool,
    ) -> Result<Value> {
        let cancelled = || json!({"action":"cancel"});
        let Some(ui) = ui.filter(|ui| ui.form) else {
            return Ok(cancelled());
        };
        if params["mode"] != "form"
            || params.get("url").is_some()
            || !params["message"].is_string()
            || !params["requestedSchema"].is_object()
            || ui.turn.cancel.load(Ordering::Acquire)
        {
            return Ok(cancelled());
        }
        let tool_call_id = params
            .get("toolCallId")
            .filter(|id| id.is_string())
            .cloned();
        let mut params = json!({"mode":"form","sessionId":ui.sid,
            "message":params["message"],"requestedSchema":params["requestedSchema"]});
        if let Some(id) = tool_call_id {
            params["toolCallId"] = id;
        }
        if !public_form(&mut params) {
            return Ok(cancelled());
        }
        let id = token()?;
        let (tx, rx) = mpsc::channel();
        *ui.turn.question.lock().unwrap() = Some((id.clone(), tx));
        if ui.turn.cancel.load(Ordering::Acquire) {
            ui.turn.resolve_question(None, None);
            return Ok(cancelled());
        }
        if let Err(error) = send(json!({"jsonrpc":"2.0","id":&id,
            "method":"elicitation/create","params":params}))
        {
            ui.turn.resolve_question(None, None);
            return Err(error);
        }
        let result = wait(&rx, &id, withdrawn);
        ui.turn.resolve_question(None, None);
        if ui.turn.cancel.load(Ordering::Acquire) {
            return Ok(cancelled());
        }
        Ok(match result.as_ref() {
            Some(result) if result["action"] == "accept" && result["content"].is_object() => {
                json!({"action":"accept","content":result["content"]})
            }
            Some(result) if result["action"] == "decline" => json!({"action":"decline"}),
            _ => cancelled(),
        })
    }

    pub fn choose(
        ui: Option<&Self>,
        params: &Value,
        detail: &str,
        withdrawn: &mut dyn FnMut() -> bool,
    ) -> Result<Option<String>> {
        let mut options = Vec::new();
        let mut ids = Vec::new();
        for option in params["options"].as_array().into_iter().flatten() {
            let Some(id) = option["optionId"].as_str() else {
                continue;
            };
            let kind = &option["kind"];
            let fallback = match kind.as_str() {
                Some("allow_once") => "Permitir una vez",
                Some("allow_always") => "Permitir siempre",
                Some("reject_once") => "Rechazar",
                Some("reject_always") => "Rechazar siempre",
                _ => continue,
            };
            if id.is_empty() || ids.contains(&id) {
                return Ok(None);
            }
            // No publicar texto libre del adaptador (puede incluir secretos).
            options.push(
                json!({"kind":kind,"name":fallback,"optionId":format!("client-{}",ids.len())}),
            );
            ids.push(id);
        }
        if options.is_empty() {
            return Ok(None);
        }
        let index = if let Some(ui) = ui {
            let id = token()?;
            let title = detail.lines().next().unwrap_or("Permiso del cliente");
            let call = json!({"toolCallId":id,"title":title,"kind":"other","status":"pending",
                "content":[{"type":"content","content":{"type":"text","text":detail}}]});
            let options = Value::Array(options);
            let Some(choice) = ui.turn.ask(ui.sid, id, call, &options, withdrawn)? else {
                return Ok(None);
            };
            options
                .as_array()
                .unwrap()
                .iter()
                .position(|o| o["optionId"] == choice)
        } else {
            crate::orchestrator::terminal_choice(detail, &options)?
        };
        Ok(index.map(|i| ids[i].to_owned()))
    }
}

fn message(session: &str, text: &str) -> Result<()> {
    send(
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,
        "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}}}),
    )
}

const QUEUE_LIMIT: usize = 16;

struct QueuedPrompt {
    // Se pidió detener el trabajo en segundo plano justo antes del mensaje.
    interrupted: bool,
    blocks: Value,
    id: Value,
    text: String,
}

struct ChatState {
    published: Value,
    idle: Option<Session>,
    turn: Arc<Turn>,
    queue: VecDeque<QueuedPrompt>,
    completed: VecDeque<(Value, &'static str)>,
    rejected: Vec<Value>,
}

impl ChatState {
    fn publish(&mut self, sid: &str, options: &Value, models_only: bool) -> Result<()> {
        let config = &options["configOptions"];
        if &self.published != config {
            let same = self.published[0]["currentValue"] == config[0]["currentValue"];
            selection_changed(sid, options, models_only || same)?;
            self.published = config.clone();
        }
        Ok(())
    }

    fn finish(&mut self, id: Value, reason: &'static str) -> Option<QueuedPrompt> {
        self.completed.push_back((id, reason));
        if matches!(reason, "cancelled" | "failed") {
            while let Some(pending) = self.queue.pop_front() {
                self.completed.push_back((pending.id, "cancelled"));
            }
        }
        let next = self.queue.pop_front()?;
        self.turn = Arc::new(Turn::default());
        Some(next)
    }
}

struct Chat {
    form: bool,
    subagents: bool,
    models_only: bool,
    native: bool,
    mcp: Arc<crate::mcp_http::Servers>,
    state: Arc<Mutex<ChatState>>,
    terminal: bool,
    thread: Option<thread::JoinHandle<()>>,
    sender: Option<mpsc::Sender<(Session, Arc<Turn>, QueuedPrompt)>>,
}

fn update(sid: &str, update: Value) -> Result<()> {
    send(
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":sid,"update":update}}),
    )
}

// Marca interna de un evento que pertenece a un subagente.
pub(crate) const CHILD: &str = "foremanChildSession";

fn relay(sid: &str, event: Value) -> Result<()> {
    let mut event = with_foreman_commands(event);
    let child = event.as_object_mut().and_then(|e| e.remove(CHILD));
    update(child.as_ref().and_then(Value::as_str).unwrap_or(sid), event)
}

fn modes(options: &mut Value) {
    options["modes"] = json!({
        "currentModeId":options["models"]["currentModelId"],
        "availableModes":options["models"]["availableModels"].as_array().into_iter().flatten()
            .map(|m| json!({"id":m["modelId"],"name":m["name"]})).collect::<Vec<_>>()
    });
}

fn selection_changed(sid: &str, options: &Value, models_only: bool) -> Result<()> {
    if !models_only {
        update(
            sid,
            json!({"sessionUpdate":"current_mode_update","currentModeId":options["models"]["currentModelId"]}),
        )?;
    }
    update(
        sid,
        json!({"sessionUpdate":"config_option_update","configOptions":options["configOptions"]}),
    )
}

// Los comandos del CLI siguen disponibles. Los de Foreman tienen prioridad
// porque los intercepta antes de enviar el mensaje.
fn with_foreman_commands(mut event: Value) -> Value {
    if event["sessionUpdate"] != "available_commands_update" {
        return event;
    }
    let mut all = commands(true);
    if let (Some(all), Some(own)) = (
        all["availableCommands"].as_array_mut(),
        event["availableCommands"].as_array_mut(),
    ) {
        all.extend(own.drain(..).filter(|command| {
            command["name"]
                .as_str()
                .is_some_and(|name| !Session::local_command(&format!("/{name}")))
        }));
    }
    all
}

fn commands(native: bool) -> Value {
    let mut commands = vec![
        ("status", "Estado de la sesión"),
        ("new", "Iniciar otro trabajo"),
        ("work", "Elegir trabajo"),
        ("route", "Ver dominios del mensaje"),
        ("permisos", "Revisar permisos del chat"),
        ("complete", "Completar el trabajo"),
        ("help", "Ayuda de Foreman"),
    ];
    if native {
        commands.extend([
            ("mcp", "Ver conexiones o iniciar sesión en el cliente"),
            ("hooks", "Comprobar los hooks de los clientes"),
            ("agentes", "Configurar subagentes de Foreman"),
            ("esfuerzo", "Ver o cambiar el esfuerzo del chat"),
        ]);
    }
    json!({"sessionUpdate":"available_commands_update","availableCommands":commands.into_iter()
        .map(|(name, description)|json!({"name":name,"description":description})).collect::<Vec<_>>()})
}

#[derive(Default)]
struct StreamedAnswer(String);
impl StreamedAnswer {
    fn push(&mut self, text: &str) {
        self.0.push_str(text);
    }
    fn remainder<'a>(&self, final_text: &'a str) -> &'a str {
        final_text.strip_prefix(&self.0).unwrap_or(final_text)
    }
}

impl Chat {
    // En Toad 0.6.20 incluso un error de session/prompt desactiva Esc.
    // Los rechazos solo guardan el ID y no quitan cupos a los mensajes válidos.
    fn defer_rejection(&mut self, id: &Value) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.idle.is_some() {
            return false;
        }
        if state.rejected.len() < QUEUE_LIMIT {
            state.rejected.push(id.clone());
            return true;
        }
        // Con el registro lleno, cancelar antes de esperar: el trabajador
        // podría estar esperando un permiso que solo este lector puede resolver.
        state.turn.cancel();
        drop(state);
        self.sender.take();
        if let Some(worker) = self.thread.take() {
            let _ = worker.join();
        }
        false
    }

    fn cancel(&self) {
        let state = self.state.lock().unwrap();
        state.turn.cancel();
        // El trabajador resuelve todo al cerrar el turno activo. Responder aquí
        // haría que Toad deshabilitase Esc antes de terminar la cancelación.
    }

    fn request(&mut self, id: &Value, method: &str, params: &Value) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        let sid = params["sessionId"]
            .as_str()
            .context("Sesión ausente")?
            .to_owned();
        if method != "session/prompt" {
            let session = state.idle.as_mut().context("Turno en curso")?;
            let change = if method == "session/set_config_option"
                && params["configId"] == "reasoning_effort"
            {
                session
                    .set_effort(params["value"].as_str().context("Falta el esfuerzo")?)
                    .map(|_| None)
            } else {
                let value = match method {
                    "session/set_model" => &params["modelId"],
                    "session/set_mode" => {
                        ensure!(!self.models_only, "Esta sesión usa el selector de modelos");
                        &params["modeId"]
                    }
                    _ => {
                        ensure!(params["configId"] == "model", "Configuración desconocida");
                        &params["value"]
                    }
                };
                session.select(value.as_str().context("Modelo ausente")?)
            };
            session.save();
            let options = session.options()?;
            state.publish(&sid, &options, self.models_only)?;
            if let Some(notice) = change? {
                message(&sid, &format!("\n\n{notice}\n\n"))?;
            }
            return reply(
                id,
                if method == "session/set_mode" {
                    json!({})
                } else {
                    json!({"configOptions":options["configOptions"]})
                },
            );
        }
        let mut prompt = String::new();
        let mut attachment = false;
        for block in params["prompt"].as_array().context("Falta el mensaje")? {
            if self.native && block["type"] == "image" {
                ensure!(
                    block["mimeType"]
                        .as_str()
                        .is_some_and(|t| t.starts_with("image/"))
                        && block["data"].is_string(),
                    "Imagen no válida"
                );
                attachment = true;
                continue;
            }
            if self.native && matches!(block["type"].as_str(), Some("resource" | "resource_link")) {
                attachment = true;
                continue;
            }
            if self.terminal && block["type"] == "resource" {
                continue; // @ruta adjunta datos/URI del host: solo usar herramientas del repo.
            }
            ensure!(block["type"] == "text", "Solo se admite texto");
            prompt.push_str(block["text"].as_str().context("Se requiere texto")?);
        }
        ensure!(
            (attachment || !prompt.trim().is_empty()) && prompt.len() <= 65536,
            "Mensaje vacío o demasiado largo"
        );
        let queued = QueuedPrompt {
            interrupted: state.turn.cancel.load(Ordering::Acquire),
            blocks: if self.native {
                params["prompt"].clone()
            } else {
                Value::Null
            },
            id: id.clone(),
            text: prompt,
        };
        if state.idle.is_none() {
            ensure!(
                self.terminal && !queued.text.trim_start().starts_with('/'),
                "Turno en curso"
            );
            ensure!(
                state.queue.len() + state.completed.len() < QUEUE_LIMIT,
                "Cola llena"
            );
            state.queue.push_back(queued);
            return Ok(());
        }
        let session = state.idle.take().unwrap();
        state.turn = Arc::new(Turn::default());
        let task = (session, state.turn.clone(), queued);
        if let Some(tx) = &self.sender {
            return tx
                .send(task)
                .map_err(|_| anyhow::anyhow!("Sesión interrumpida"));
        }
        // Bubblewrap vincula el proceso a su hilo padre. El hilo vive lo mismo
        // que el chat, incluso entre dos turnos sin mensajes en cola.
        let (tx, rx) = mpsc::channel();
        tx.send(task).unwrap();
        self.sender = Some(tx);
        let shared = self.state.clone();
        let terminal = self.terminal;
        let models_only = self.models_only;
        let form = self.form;
        let subagents = self.subagents;
        let mcp = self.mcp.clone();
        self.thread = Some(thread::spawn(move || {
            loop {
                let task = if terminal {
                    rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
                } else {
                    rx.recv_timeout(IDLE)
                };
                let (mut session, mut turn, mut queued) = match task {
                    Ok(task) => task,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let mut state = shared.lock().unwrap();
                        let turn = state.turn.clone();
                        if let Some(session) = state.idle.as_mut() {
                            let ui = ClientUi {
                                servers: &mcp,
                                turn: &turn,
                                sid: &sid,
                                form,
                                subagents,
                            };
                            let stop = turn.cancel.swap(false, Ordering::AcqRel);
                            session.background(stop, ui, |event| relay(&sid, event));
                        }
                        continue;
                    }
                };
                let mut failures: Vec<(Value, i32, String)> = Vec::new();
                loop {
                    let text = queued.text.trim();
                    let streamed = Arc::new(Mutex::new(StreamedAnswer::default()));
                    let mut stop = None;
                    let native = queued.blocks.is_array();
                    if native && queued.interrupted {
                        let ui = ClientUi {
                            servers: &mcp,
                            turn: &turn,
                            sid: &sid,
                            form,
                            subagents,
                        };
                        session.background(true, ui, |event| relay(&sid, event));
                    }
                    let local = !native || Session::local_command(text);
                    let (answer, changes) = if !local {
                        let result = session.native_prompt(
                            &queued.blocks,
                            &queued.text,
                            &turn.cancel,
                            Some(ClientUi {
                                servers: &mcp,
                                turn: &turn,
                                sid: &sid,
                                form,
                                subagents,
                            }),
                            |tool, title, detail| turn.permission(&sid, tool, title, detail),
                            |event| relay(&sid, event),
                        );
                        let changes = session.change_notice();
                        let answer = match result {
                            Ok(reason) => {
                                stop = Some(reason);
                                String::new()
                            }
                            Err(err)
                                if err.is::<crate::orchestrator::ModelUnavailable>()
                                    || err
                                        .is::<crate::orchestrator::native::EffortUnavailable>()
                                    || err.is::<crate::attachments::Failure>() =>
                            {
                                stop = Some("failed");
                                failures.push((queued.id.clone(), -32603, err.to_string()));
                                err.to_string()
                            }
                            Err(err) => {
                                stop = Some("failed");
                                let notice = changes
                                    .as_ref()
                                    .map_or_else(String::new, |s| format!("{s} "));
                                let (code, cause) =
                                    crate::orchestrator::native::public_failure(&err);
                                let text = format!("{notice}Se interrumpió la sesión nativa de {}.{cause} Revisa el adaptador, la cuenta y /permisos. No se reintentó el mensaje.",session.model);
                                failures.push((queued.id.clone(), code, text.clone()));
                                format!("\n\n{text}")
                            }
                        };
                        (Ok(answer), changes)
                    } else if text == "/agentes" {
                        (session.agent_panel(Some(&mcp), &turn.cancel), None)
                    } else if text.split_whitespace().next() == Some("/mcp") {
                        let arg = text[4..].trim();
                        let answer = if native {
                            // Nunca abrir un proceso por texto armado con adjuntos o bloques privados.
                            let standalone = matches!(queued.blocks.as_array().map(Vec::as_slice),Some([part])
                                if crate::orchestrator::native::visible_text(part).is_some_and(|s|s.trim()==text));
                            if standalone {
                                session.client_mcp(arg, Some(&mcp), &turn.cancel)
                            } else {
                                Ok("Escribe /mcp como un mensaje independiente, sin adjuntos."
                                    .into())
                            }
                        } else if !session.session_connections() {
                            Ok("Conexiones MCP desactivadas en este chat.".to_owned())
                        } else {
                            mcp.inspect(arg, &turn.cancel, |name| {
                                turn.permission(&sid, "mcp-list", &format!("Consultar catálogo local de {name}"),
                                    "Contar las herramientas de la primera página. No se ejecutará ninguna.")
                            })
                        };
                        (answer, None)
                    } else {
                        let observer = turn.clone();
                        let session_id = sid.clone();
                        let partial = streamed.clone();
                        session.on_call = Some(Box::new(move |event| {
                            if terminal {
                                if let Activity::AnswerDelta(text) = event {
                                    if !observer.cancel.load(Ordering::Acquire) {
                                        if message(&session_id, text).is_err() {
                                            observer.cancel();
                                        } else {
                                            partial.lock().unwrap().push(text);
                                        }
                                    }
                                    return;
                                }
                            }
                            if let Ok(Some(value)) = observer.progress(event) {
                                if update(&session_id, value).is_err() {
                                    observer.cancel();
                                }
                            }
                        }));
                        let answer = if terminal {
                            session.prompt_stream(
                                text,
                                &turn.cancel,
                                |tool, title, detail| turn.permission(&sid, tool, title, detail),
                                &mut crate::inference::generate_stream,
                            )
                        } else {
                            session.prompt(
                                text,
                                &turn.cancel,
                                |tool, title, detail| turn.permission(&sid, tool, title, detail),
                                crate::inference::generate,
                            )
                        };
                        session.on_call = None;
                        (answer, session.change_notice())
                    };
                    let options = session.options();
                    // Antes de responder: un permiso retirado no puede volver
                    // aunque el proceso termine enseguida.
                    session.save();
                    let mut state = shared.lock().unwrap();
                    if let Ok(options) = options {
                        let _ = state.publish(&sid, &options, models_only);
                    }
                    let (text, reason) =
                        turn_response(answer, changes, turn.cancel.load(Ordering::Acquire));
                    let reason = if reason == "cancelled" {
                        reason
                    } else {
                        stop.unwrap_or(reason)
                    };
                    if let Some(text) = text {
                        let stream = streamed.lock().unwrap();
                        let suffix = stream.remainder(&text);
                        if !suffix.is_empty() {
                            if !stream.0.is_empty() && !text.starts_with(&stream.0) {
                                let _ = message(&sid, "\n\n");
                            }
                            let _ = message(&sid, suffix);
                        }
                    }
                    // Toad termina visualmente TODO el turno ante cualquier respuesta.
                    // Retener solo IDs y motivos (también cuentan contra QUEUE_LIMIT).
                    if let Some(next) = state.finish(queued.id, reason) {
                        if terminal {
                            let _ = message(&sid, "\n\n");
                        }
                        queued = next;
                        turn = state.turn.clone();
                    } else {
                        for (id, reason) in state.completed.drain(..) {
                            if reason == "failed" {
                                // Linear muestra este texto, no los fragmentos previos.
                                let (code, text) = failures.iter().find(|f| f.0 == id).map_or(
                                    (-32603, "Falló la sesión nativa del cliente seleccionado"),
                                    |f| (f.1, f.2.as_str()),
                                );
                                let _ = error(&id, code, text);
                            } else {
                                let _ = reply(&id, json!({"stopReason":reason}));
                            }
                        }
                        for id in state.rejected.drain(..) {
                            let _ = invalid_params(&id);
                        }
                        // Una cancelación posterior se dirige al trabajo en segundo plano.
                        state.turn = Arc::new(Turn::default());
                        state.idle = Some(session);
                        break;
                    }
                }
            }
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
    let text=answer.unwrap_or_else(|error|{
        if error.is::<crate::orchestrator::ModelUnavailable>() {return error.to_string();}
        let notice=changes.map_or(String::new(),|note|format!("{note} "));
        format!("{notice}Foreman detuvo el turno. Revisa /status, los permisos y la configuración local.")
    });
    (Some(text), "end_turn")
}

#[derive(Default)]
struct Server {
    form: bool,
    subagents: bool,
    models_only: bool,
    native: bool,
    initialized: bool,
    terminal: bool,
    initial_client: Option<String>,
    chats: HashMap<String, Chat>,
}

impl Server {
    // El historial queda en el CLI. El modo clásico no tiene con qué retomarlo.
    fn resumable(&self) -> bool {
        self.native
    }

    fn handle(&mut self, request: &Value) -> Result<()> {
        let method = request["method"].as_str();
        let id = &request["id"];
        let params = &request["params"];
        if request["jsonrpc"] != "2.0" {
            return error(&Value::Null, -32600, "Solicitud inválida");
        }
        if method.is_none() && request.get("method").is_none() && id.is_string() {
            let outcome = &request["result"]["outcome"];
            let choice = if request.get("error").is_none() && outcome["outcome"] == "selected" {
                outcome["optionId"].as_str()
            } else {
                None
            };
            for chat in self.chats.values() {
                let state = chat.state.lock().unwrap();
                state.turn.resolve(id.as_str(), choice);
                state.turn.resolve_question(
                    id.as_str(),
                    if request.get("error").is_none() {
                        request.get("result")
                    } else {
                        None
                    },
                );
            }
            return Ok(());
        }
        let sid = params["sessionId"].as_str().unwrap_or("");
        if request.get("id").is_none() {
            if method == Some("session/cancel") {
                if let Some(chat) = self.chats.get(sid) {
                    chat.cancel();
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
                self.form = params["clientCapabilities"]["elicitation"]["form"].is_object();
                self.subagents = params["clientCapabilities"]["subagents"].is_object();
                self.initialized = true;
                let mut sessions = json!({});
                if self.resumable() {
                    sessions["resume"] = json!({});
                }
                reply(
                    id,
                    json!({"protocolVersion":1,"agentInfo":{"name":"foreman","title":"Foreman","version":env!("CARGO_PKG_VERSION")},
                    "agentCapabilities":{"loadSession":false,"sessionCapabilities":sessions,"promptCapabilities":if self.native {json!({"image":true,"embeddedContext":true})}else{json!({})},"mcpCapabilities":{"http":true}},"authMethods":[]}),
                )
            }
            _ if !self.initialized => error(id, -32002, "Inicializa ACP primero"),
            Some(method @ ("session/new" | "session/resume")) => {
                let resume = method == "session/resume";
                if resume && !self.resumable() {
                    return error(id, -32601, "Método no disponible");
                }
                ensure!(self.chats.len() < 32, "Límite de sesiones");
                let cwd = Path::new(params["cwd"].as_str().context("Carpeta ausente")?);
                ensure!(cwd.is_absolute() && cwd.is_dir(), "Carpeta inválida");
                let cwd = cwd.canonicalize()?;
                let mut session = if resume {
                    ensure!(!self.chats.contains_key(sid), "La sesión ya está abierta");
                    match Session::restore(cwd, sid) {
                        Ok(session) => session,
                        // Código con el que ACP distingue una sesión inexistente.
                        Err(_) => return error(id, -32002, "Session not found"),
                    }
                } else {
                    Session::new(cwd)?
                };
                if self.terminal {
                    session.channel = "terminal";
                    // Un chat retomado conserva el modelo que tenía.
                    if let Some(client) = self.initial_client.as_ref().filter(|_| !resume) {
                        session.select(client)?;
                    }
                }
                let mut options = session.options()?;
                if !self.models_only {
                    modes(&mut options);
                }
                let welcome = if self.terminal && !resume {
                    Some(session.welcome(!self.models_only))
                } else {
                    None
                };
                let sid = if resume {
                    sid.to_owned()
                } else {
                    let sid = token()?;
                    options["sessionId"] = json!(sid);
                    sid
                };
                if self.resumable() {
                    session.chat = Some(sid.clone());
                }
                self.chats.insert(
                    sid.clone(),
                    Chat {
                        form: self.form,
                        subagents: self.subagents,
                        models_only: self.models_only,
                        native: session.native_enabled(),
                        mcp: Arc::new(crate::mcp_http::Servers::from_acp(
                            &params["mcpServers"],
                            session.native_enabled(),
                        )),
                        state: Arc::new(Mutex::new(ChatState {
                            published: options["configOptions"].clone(),
                            idle: Some(session),
                            turn: Arc::new(Turn::default()),
                            queue: VecDeque::new(),
                            completed: VecDeque::new(),
                            rejected: Vec::new(),
                        })),
                        terminal: self.terminal,
                        thread: None,
                        sender: None,
                    },
                );
                reply(id, options)?;
                if self.terminal || self.native {
                    update(&sid, commands(self.native))?;
                }
                if let Some(welcome) = welcome {
                    message(&sid, &welcome)?;
                }
                Ok(())
            }
            Some(
                method @ ("session/prompt"
                | "session/set_model"
                | "session/set_config_option"
                | "session/set_mode"),
            ) => {
                let chat = self.chats.get_mut(sid).context("Sesión desconocida")?;
                let result = chat.request(id, method, params);
                if result.is_err()
                    && self.terminal
                    && method == "session/prompt"
                    && chat.defer_rejection(id)
                {
                    return Ok(());
                }
                result
            }
            _ => error(id, -32601, "Método no disponible"),
        }
    }
}

pub fn serve(args: &[String]) -> Result<()> {
    // Un selector por cliente. Las interfaces que solo admiten modos (Toad)
    // siguen recibiendo la lista compatible.
    let models_only = args.last().is_some_and(|arg| arg == "--models-only");
    let mut args = args[..args.len() - usize::from(models_only)].to_vec();
    // La interfaz identifica al agente por su orden. Con el cliente en el entorno,
    // sus chats siguen siendo del mismo agente al cambiar el modelo inicial.
    if args == ["--terminal"] {
        args.extend(std::env::var("FH_ACP_CLIENT"));
    }
    ensure!(
        args.is_empty()
            || (args[0] == "--terminal"
                && args.len() <= 2
                && args.get(1).is_none_or(|s| {
                    let (client, model) = s
                        .split_once(':')
                        .map_or((s.as_str(), None), |(c, m)| (c, Some(m)));
                    matches!(client, "codex" | "claude")
                        && model.is_none_or(crate::model_route::valid_id)
                })),
        "Uso: fh acp [--terminal [cliente[:modelo]]] [--models-only]"
    );
    let mut server = Server {
        models_only,
        native: crate::private::storage(false)
            .is_ok_and(|home| crate::orchestrator::native::enabled(&home)),
        terminal: !args.is_empty(),
        initial_client: args.get(1).cloned(),
        ..Server::default()
    };
    let mut reader = io::stdin().lock();
    let limit: u64 = if server.native {
        16 * 1024 * 1024
    } else {
        1024 * 1024
    };
    loop {
        let mut buffer = Vec::new();
        if reader
            .by_ref()
            .take(limit + 1)
            .read_until(b'\n', &mut buffer)?
            == 0
        {
            break;
        }
        if buffer.len() as u64 > limit {
            if server.terminal {
                // Ya no podemos recuperar un ID de manera fiable. No esperar el
                // resto de una línea abierta ni dejar una petición de Toad huérfana.
                break;
            }
            if buffer.last() != Some(&b'\n') {
                reader.skip_until(b'\n')?;
            }
            error(&Value::Null, -32600, "Solicitud demasiado grande")?;
            continue;
        }
        match serde_json::from_slice::<Value>(&buffer) {
            Ok(req) => {
                if server.handle(&req).is_err() {
                    invalid_params(&req["id"])?;
                }
            }
            Err(_) => error(&Value::Null, -32700, "JSON inválido")?,
        }
    }
    for chat in server.chats.values() {
        chat.cancel();
    }
    for chat in server.chats.into_values() {
        drop(chat.sender);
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
    fn fh045_pregunta_conserva_opciones_publicas_y_descarta_datos_privados() {
        let choices = json!(["https://example.org/norte", "https://example.org/sur"]);
        let mut field = json!({"type":"string","enum":choices,"default":"CREDENCIAL_FICTICIA","_meta":{"alias":"PRIVADO"}});
        assert!(public_form(&mut field));
        assert_eq!(field, json!({"type":"string","enum":choices}));
        for mut private in [
            json!({"enum":["https://example.org/?token=FICTICIO"]}),
            json!({"_meta":{"codex":{"isSecret":true}}}),
        ] {
            assert!(!public_form(&mut private));
        }
    }

    #[test]
    fn acp_distingue_solicitar_e_iniciar_y_mantiene_el_identificador() {
        let turn = Turn::default();
        let update = |event| turn.progress(event).unwrap().unwrap();
        let finished = |status| Activity::Finished {
            status,
            elapsed: Duration::ZERO,
            detail: None,
        };
        let ask = update(Activity::Tool {
            name: "memory-read",
            domain: "software",
            label: "Consultar memoria",
        });
        assert_eq!(ask["status"], "pending");
        let denied = update(finished("blocked"));
        assert_eq!(denied["status"], "failed");
        assert_eq!(denied["toolCallId"], ask["toolCallId"]);
        let tool = update(Activity::Tool {
            name: "project-shell",
            domain: "software",
            label: "Consultar memoria",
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
        turn.resolve(Some("ajeno"), Some("allow-once"));
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        turn.resolve(Some("correcto"), None);
        turn.resolve(Some("correcto"), Some("allow-once"));
        assert!(rx.recv().unwrap().is_none());
        assert!(rx.recv().is_err());
    }

    #[test]
    fn cancelar_desbloquea_el_permiso_y_un_si_tardio_no_lo_reabre() {
        let turn = Turn::default();
        let (tx, rx) = mpsc::channel();
        *turn.pending.lock().unwrap() = Some(("turno".into(), tx));
        turn.cancel();
        turn.resolve(Some("turno"), Some("allow-once"));
        assert_eq!(rx.try_recv(), Ok(None));
        assert!(turn.cancel.load(Ordering::Acquire));
    }
    #[test]
    fn titulos_seguros_resultados_y_compactacion_son_hitos_independientes() {
        let turn = Turn::default();
        let tool = turn
            .progress(Activity::Tool {
                name: "project-shell",
                domain: "argumento privado",
                label: "Ejecutar pruebas",
            })
            .unwrap()
            .unwrap();
        assert_eq!(tool["title"], "Ejecutar pruebas");
        assert!(!tool.to_string().contains("project-shell"));
        assert!(!tool.to_string().contains("privado"));
        let compacted = turn.progress(Activity::Compacted(12)).unwrap().unwrap();
        assert_eq!(compacted["title"], "Contexto compactado · 12 resultados");
        assert_eq!(compacted["status"], "completed");
        assert_ne!(compacted["toolCallId"], tool["toolCallId"]);
        let done = turn
            .progress(Activity::Finished {
                status: "ok",
                elapsed: Duration::ZERO,
                detail: Some("Pruebas completadas".into()),
            })
            .unwrap()
            .unwrap();
        assert_eq!(done["toolCallId"], tool["toolCallId"]);
        assert_eq!(
            done["title"],
            "Ejecutar pruebas · Pruebas completadas · 0 ms"
        );
    }

    #[test]
    fn coordinacion_se_anuncia_una_vez_y_los_delegados_conservan_modelo_y_rol() {
        let turn = Turn::default();
        let coordinator = || Activity::Model {
            job: &Value::Null,
            kind: "coordinator",
            model: "gpt-5",
        };
        assert_eq!(
            turn.progress(coordinator()).unwrap().unwrap()["title"],
            "Coordinación · gpt-5"
        );
        turn.progress(Activity::Finished {
            status: "ok",
            elapsed: Duration::ZERO,
            detail: None,
        })
        .unwrap();
        assert!(turn.progress(coordinator()).unwrap().is_none());
        let delegate = turn
            .progress(Activity::Model {
                job: &Value::Null,
                kind: "review",
                model: "sonnet",
            })
            .unwrap()
            .unwrap();
        assert_eq!(delegate["title"], "Subagente · Revisión · sonnet");
        let actual = turn
            .progress(Activity::ModelInfo("sonnet-4.6"))
            .unwrap()
            .unwrap();
        assert_eq!(actual["toolCallId"], delegate["toolCallId"]);
        assert_eq!(actual["title"], "Subagente · Revisión · sonnet-4.6");
        let final_update = turn
            .progress(Activity::Finished {
                status: "ok",
                elapsed: Duration::from_millis(1200),
                detail: None,
            })
            .unwrap()
            .unwrap();
        assert_eq!(
            final_update["title"],
            "Subagente · Revisión · sonnet-4.6 · Listo · 1.2 s"
        );
        let step = Turn::default()
            .progress(Activity::Model {
                job: &json!({"step":"implement"}),
                kind: "coordinator",
                model: "gpt-5",
            })
            .unwrap()
            .unwrap();
        assert_eq!(step["title"], "Coordinación · gpt-5 · Implementación");
        assert!(safe_label("script privado; rm -rf").is_empty());
    }

    #[test]
    fn respuesta_final_completa_el_prefijo_sin_duplicar_deltas_incluso_unicode() {
        let mut stream = StreamedAnswer::default();
        assert_eq!(stream.remainder("Respuesta"), "Respuesta");
        stream.push("Sí, ");
        stream.push("está ");
        assert_eq!(stream.remainder("Sí, está listo"), "listo");
        stream.push("listo");
        assert_eq!(stream.remainder("Sí, está listo"), "");
        assert_eq!(
            stream.remainder("Foreman detuvo el turno."),
            "Foreman detuvo el turno."
        );
    }
    #[test]
    fn a_espera_a_b_y_cancelar_b_resuelve_el_lote_sin_afectar_otra_sesion() {
        let state = || ChatState {
            published: Value::Null,
            idle: None,
            turn: Arc::new(Turn::default()),
            queue: VecDeque::new(),
            completed: VecDeque::new(),
            rejected: Vec::new(),
        };
        let mut first = state();
        let second = state();
        first.queue.push_back(QueuedPrompt {
            interrupted: false,
            blocks: Value::Null,
            id: json!(2),
            text: "B".into(),
        });
        first.queue.push_back(QueuedPrompt {
            interrupted: false,
            blocks: Value::Null,
            id: json!(3),
            text: "C".into(),
        });
        let old = first.turn.clone();
        let b = first.finish(json!(1), "end_turn").unwrap();
        assert_eq!(b.text, "B");
        assert_eq!(
            first.completed.iter().cloned().collect::<Vec<_>>(),
            vec![(json!(1), "end_turn")]
        );
        assert!(!Arc::ptr_eq(&old, &first.turn));
        assert!(first.queue.len() + first.completed.len() <= QUEUE_LIMIT);
        first.turn.cancel();
        assert!(!old.cancel.load(Ordering::Acquire));
        assert!(!second.turn.cancel.load(Ordering::Acquire));
        assert!(first.finish(b.id, "cancelled").is_none());
        assert_eq!(
            first.completed.into_iter().collect::<Vec<_>>(),
            vec![
                (json!(1), "end_turn"),
                (json!(2), "cancelled"),
                (json!(3), "cancelled")
            ]
        );
        assert!(first.queue.is_empty());
        assert!(second.completed.is_empty());
    }
    #[test]
    fn respuestas_diferidas_cuentan_contra_el_limite_de_admision() {
        let mut chat = Chat {
            subagents: false,
            form: false,
            models_only: false,
            native: false,
            mcp: Arc::new(crate::mcp_http::Servers::from_acp(&json!([]), false)),
            terminal: true,
            thread: None,
            sender: None,
            state: Arc::new(Mutex::new(ChatState {
                published: Value::Null,
                idle: None,
                turn: Arc::new(Turn::default()),
                queue: VecDeque::new(),
                completed: (0..QUEUE_LIMIT - 1)
                    .map(|id| (json!(id), "end_turn"))
                    .collect(),
                rejected: Vec::new(),
            })),
        };
        let params = json!({"sessionId":"prueba","prompt":[{"type":"text","text":"B"}]});
        assert!(chat.request(&json!(100), "session/prompt", &params).is_ok());
        assert!(chat
            .request(&json!(101), "session/prompt", &params)
            .is_err());
        let state = chat.state.lock().unwrap();
        assert_eq!(state.queue.len(), 1);
        assert_eq!(state.queue.len() + state.completed.len(), QUEUE_LIMIT);
    }
}
