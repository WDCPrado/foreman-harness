//! Interfaz de terminal. Cada mensaje usa la misma sesión que el chat y ACP.
mod view;

use super::{client_label, clients, terminal_session, Activity, Session};
use crate::{acp, flow, safe};
use anyhow::{ensure, Context, Result};
use crossterm::{
    cursor::Show,
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers,
    },
    execute,
};
use serde_json::Value;
use std::{
    io::{self, IsTerminal},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};
use unicode_segmentation::UnicodeSegmentation;

const MAX_INPUT: usize = 65536;

#[derive(Default)]
struct Editor {
    text: String,
    cursor: usize,
}
impl Editor {
    fn insert(&mut self, text: &str) -> bool {
        if self.text.len() + text.len() > MAX_INPUT {
            return false;
        }
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
        true
    }

    fn edit(&mut self, key: KeyEvent) {
        let left = || {
            self.text[..self.cursor]
                .grapheme_indices(true)
                .next_back()
                .map_or(0, |(i, _)| i)
        };
        let right = || {
            self.cursor
                + self.text[self.cursor..]
                    .graphemes(true)
                    .next()
                    .map_or(0, str::len)
        };
        match key.code {
            KeyCode::Left => self.cursor = left(),
            KeyCode::Right => self.cursor = right(),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.text.len(),
            KeyCode::Backspace => {
                let start = left();
                self.text.drain(start..self.cursor);
                self.cursor = start;
            }
            KeyCode::Delete => {
                self.text.drain(self.cursor..right());
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                *self = Self::default()
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL)
                    && !c.is_control() =>
            {
                self.insert(&c.to_string());
            }
            _ => (),
        }
    }
}

#[derive(Default)]
struct ContextBar {
    work: Option<String>,
    step: Option<String>,
    domains: Vec<String>,
    coordinator: String,
}
impl ContextBar {
    fn from_job(job: &Value) -> Self {
        Self {
            work: job["work"].as_str().map(String::from),
            step: job["step"].as_str().map(String::from),
            domains: serde_json::from_value(job["domains"].clone()).unwrap_or_default(),
            coordinator: String::new(),
        }
    }
    fn refresh(session: &Session) -> Self {
        let job = session.work.as_ref().and_then(|_| session.active().ok());
        let mut context = job.as_ref().map(Self::from_job).unwrap_or_else(|| Self {
            work: session.work.clone(),
            step: session.work.as_ref().map(|_| "fuera de curso".to_owned()),
            domains: session
                .selected
                .clone()
                .and_then(|d| serde_json::from_value(d).ok())
                .unwrap_or_default(),
            coordinator: String::new(),
        });
        if session.work.is_none() || job.is_some() {
            if let Ok(models) = crate::model_route::assignments(
                &session.home,
                &session.model,
                &serde_json::json!(context.domains),
            ) {
                context.coordinator = models["coordinator"].as_str().unwrap_or_default().into();
            }
        }
        context
    }
}

struct Menu {
    title: &'static str,
    options: Vec<String>,
    commands: Vec<String>,
    selected: usize,
}

struct Permission {
    title: String,
    detail: String,
    code: String,
    reply: mpsc::Sender<bool>,
}

enum Update {
    Call(ContextBar, &'static str, String),
    ModelInfo(String),
    Tool(String),
    Finished(&'static str, Duration),
    Text(String),
    Ask(Permission),
}

struct Turn {
    cancel: Arc<AtomicBool>,
    updates: mpsc::Receiver<Update>,
    worker: thread::JoinHandle<(Session, Result<String>)>,
    started: Instant,
}

impl Turn {
    #[cfg(test)]
    fn start(
        session: Session,
        text: String,
        mut generate: impl FnMut(&str, &str, &str, &AtomicBool) -> Result<String> + Send + 'static,
    ) -> Self {
        Self::stream(session, text, move |c, m, p, f, _, _| generate(c, m, p, f))
    }
    fn stream(
        mut session: Session,
        text: String,
        mut generate: impl FnMut(
                &str,
                &str,
                &str,
                &AtomicBool,
                &mut dyn FnMut(&str),
                &mut dyn FnMut(&str),
            ) -> Result<String>
            + Send
            + 'static,
    ) -> Self {
        let (tx, updates) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let started = Instant::now();
        let worker = thread::spawn(move || {
            let events = tx.clone();
            session.on_call = Some(Box::new(move |event| {
                let update = match event {
                    Activity::Model { job, kind, model } => Update::Call(
                        ContextBar::from_job(job),
                        super::role(kind),
                        model.to_owned(),
                    ),
                    Activity::ModelInfo(model) => Update::ModelInfo(model.into()),
                    Activity::Executing => return,
                    Activity::AnswerDelta(text) => Update::Text(text.into()),
                    Activity::Tool { name, domain } => Update::Tool(if domain.is_empty() {
                        name.into()
                    } else {
                        format!("{name} · {domain}")
                    }),
                    Activity::Finished { status, elapsed } => Update::Finished(status, elapsed),
                };
                let _ = events.send(update);
            }));
            let result = session.prompt_stream(
                &text,
                &flag,
                |_, title, detail| {
                    let (reply, answer) = mpsc::channel();
                    let permission = Permission {
                        title: title.to_owned(),
                        detail: detail.to_owned(),
                        code: acp::token()?[..6].to_owned(),
                        reply,
                    };
                    if tx.send(Update::Ask(permission)).is_err() {
                        return Ok(false);
                    }
                    let deadline = Instant::now() + Duration::from_secs(120);
                    while !flag.load(Ordering::Acquire) && Instant::now() < deadline {
                        match answer.recv_timeout(Duration::from_millis(80)) {
                            Ok(authorized) => return Ok(authorized && Instant::now() < deadline),
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(mpsc::RecvTimeoutError::Timeout) => (),
                        }
                    }
                    Ok(false)
                },
                &mut generate,
            );
            session.on_call = None;
            (session, result)
        });
        Self {
            cancel,
            updates,
            worker,
            started,
        }
    }
}

struct App {
    // Solo el hilo que ejecuta el turno tiene acceso a la sesión mientras está ocupada.
    session: Option<Session>,
    turn: Option<Turn>,
    client: String,
    folder: String,
    active: Option<(&'static str, String)>,
    partial: String,
    delegates: usize,
    context: ContextBar,
    log: Vec<(String, String)>,
    input: Editor,
    permission: Option<Permission>,
    menu: Option<Menu>,
    scroll: usize,
    max_scroll: usize,
    calls: usize,
    elapsed: u64,
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some(turn) = self.turn.take() {
            turn.cancel.store(true, Ordering::Release);
            self.permission = None;
            let _ = turn.worker.join();
        }
    }
}

impl App {
    fn new(session: Session) -> Self {
        Self {
            client: session.model.clone(),
            folder: session
                .root
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            active: None,
            partial: String::new(),
            delegates: 0,
            context: ContextBar::refresh(&session),
            session: Some(session),
            turn: None,
            log: vec![],
            input: Editor::default(),
            permission: None,
            menu: None,
            scroll: 0,
            max_scroll: 0,
            calls: 0,
            elapsed: 0,
        }
    }

    fn push(&mut self, label: &str, text: impl Into<String>) {
        self.log.push((label.into(), text.into()));
        let mut bytes = 0;
        let keep = self
            .log
            .iter()
            .rev()
            .take_while(|(_, s)| {
                bytes += s.len();
                bytes <= 1_048_576
            })
            .count()
            .clamp(1, 200);
        self.log.drain(..self.log.len() - keep);
    }

    fn view(&self) -> view::View<'_> {
        view::View {
            client: if self.client.is_empty() {
                "Foreman · sin cliente"
            } else {
                client_label(&self.client)
            },
            folder: &self.folder,
            model: &self.context.coordinator,
            active: self
                .active
                .as_ref()
                .map(|(kind, detail)| (*kind, detail.as_str())),
            partial: &self.partial,
            delegates: self.delegates,
            work: self.context.work.as_deref(),
            step: self.context.step.as_deref(),
            domains: &self.context.domains,
            log: &self.log,
            input: &self.input.text,
            cursor: self.input.cursor,
            scroll: self.scroll,
            max_scroll: self.max_scroll,
            busy: self.turn.is_some(),
            calls: self.calls,
            elapsed: self.elapsed,
            menu: self
                .menu
                .as_ref()
                .map(|m| (m.title, m.options.as_slice(), m.selected)),
            permission: self
                .permission
                .as_ref()
                .map(|p| (p.title.as_str(), p.detail.as_str(), p.code.as_str())),
            cancelling: self
                .turn
                .as_ref()
                .is_some_and(|t| t.cancel.load(Ordering::Acquire)),
        }
    }

    fn update(&mut self) -> Result<bool> {
        let Some(turn) = self.turn.as_ref() else {
            return Ok(false);
        };
        let finished = turn.worker.is_finished();
        let seconds = turn.started.elapsed().as_secs();
        let mut dirty = self.elapsed != seconds;
        self.elapsed = seconds;
        let cancelled = turn.cancel.load(Ordering::Acquire);
        for update in turn.updates.try_iter().collect::<Vec<_>>() {
            dirty = true;
            match update {
                Update::Call(mut context, role, model) => {
                    self.calls += 1;
                    self.partial.clear();
                    self.active = Some(if role == "Coordinación" {
                        context.coordinator = model.clone();
                        ("Coordinación", model)
                    } else {
                        self.delegates += 1;
                        context.coordinator = std::mem::take(&mut self.context.coordinator);
                        ("Subagente", format!("{role} · {model}"))
                    });
                    self.context = context;
                }
                Update::ModelInfo(model) => {
                    if let Some((kind, detail)) = &mut self.active {
                        if *kind == "Coordinación" {
                            self.context.coordinator.clone_from(&model);
                            *detail = model;
                        } else if *kind == "Subagente" {
                            if let Some((role, _)) = detail.split_once(" · ") {
                                *detail = format!("{role} · {model}");
                            }
                        }
                    }
                }
                Update::Tool(detail) => self.active = Some(("Herramienta", detail)),
                Update::Text(text) if !cancelled => self.partial.push_str(&text),
                Update::Text(_) => (),
                Update::Finished(status, elapsed) => {
                    if let Some((label, detail)) = self.active.take() {
                        let state = match status {
                            "ok" => "Listo",
                            "blocked" => "Bloqueado",
                            "applied_unverified" => "Aplicado sin verificar",
                            "cancelled" => "Cancelado",
                            _ => "Falló",
                        };
                        let duration = if elapsed.as_secs() == 0 {
                            format!("{} ms", elapsed.as_millis())
                        } else {
                            format!("{:.1} s", elapsed.as_secs_f32())
                        };
                        if label != "Coordinación" || state != "Listo" {
                            self.push(label, format!("{detail} · {state} · {duration}"));
                        }
                    }
                }
                Update::Ask(p) if !cancelled => {
                    self.permission = Some(p);
                    self.input = Editor::default();
                    self.scroll = 0;
                }
                Update::Ask(_) => (),
            }
        }
        if !finished {
            return Ok(dirty);
        }
        self.partial.clear();
        self.active = None;
        let turn = self.turn.take().unwrap();
        let (session, result) = turn
            .worker
            .join()
            .map_err(|_| anyhow::anyhow!("Se interrumpió la sesión"))?;
        let mut context = ContextBar::refresh(&session);
        if self.calls > 0
            && self.context.work == context.work
            && !self.context.coordinator.is_empty()
        {
            context.coordinator = std::mem::take(&mut self.context.coordinator);
        }
        self.context = context;
        if self.permission.take().is_some() {
            self.scroll = 0;
            self.input = Editor::default();
        }
        if cancelled || result.is_err() {
            if let Some(note) = session.change_notice() {
                self.push("Motor", note);
            }
        }
        if cancelled {
            self.push("Motor", "Turno cancelado.");
        } else {
            match result {
                Ok(text) => self.push("Foreman", text),
                Err(_) => self.push(
                    "Error",
                    "Turno detenido. Revisa /status y los permisos del dominio.",
                ),
            }
        }
        self.session = Some(session);
        Ok(true)
    }

    fn menu(&mut self, jobs: bool) -> Result<()> {
        let session = self.session.as_ref().context("Hay un turno en curso")?;
        if jobs {
            let mut options = Vec::new();
            let mut commands = Vec::new();
            for job in flow::open_jobs(&session.home, &session.root)? {
                let Some(id) = job["work"].as_str() else {
                    continue;
                };
                if job["status"] != "In Progress"
                    || flow::active(&session.home, &session.root, id).is_err()
                {
                    continue;
                }
                let title = job["title"].as_str().unwrap_or("");
                let step = job["step"].as_str().unwrap_or("");
                options.push(format!(
                    "{} · {step}",
                    if title.contains(id) {
                        title.to_owned()
                    } else {
                        format!("{id} · {title}")
                    }
                ));
                commands.push(format!("/work {id}"));
            }
            if options.is_empty() {
                self.push("Motor", "No hay encargos en curso en esta carpeta.");
                return Ok(());
            }
            self.menu = Some(Menu {
                title: "Retomar encargo de esta carpeta",
                options,
                commands,
                selected: 0,
            });
        } else {
            let options = clients(&session.home)?;
            let selected = options
                .iter()
                .position(|id| id == &self.client)
                .unwrap_or(0);
            let commands = options.iter().map(|id| format!("/model {id}")).collect();
            let options = options
                .iter()
                .map(|id| client_label(id).to_owned())
                .collect();
            self.menu = Some(Menu {
                title: "Elegir cliente",
                options,
                commands,
                selected,
            });
        }
        Ok(())
    }

    fn local(&mut self, text: &str) -> Result<()> {
        if matches!(text, "/work" | "/jobs") {
            return self.menu(true);
        }
        if text == "/model" {
            return self.menu(false);
        }
        let session = self.session.as_mut().context("Turno activo")?;
        if text == "/eval" {
            let path = session.home.join("evaluation.json");
            if !safe::file_exists(&path)? {
                self.push(
                    "Motor",
                    "Aún no hay diagnóstico. Ejecuta fh eval --weekly desde la terminal.",
                );
            } else {
                ensure!(
                    path.symlink_metadata()?.len() <= 8 * 1024 * 1024,
                    "Informe demasiado grande"
                );
                let data: Value = serde_json::from_str(&safe::read(&path)?)?;
                let mut rows = vec![format!(
                    "Último diagnóstico · {}",
                    data["period"]["end"].as_str().unwrap_or("")
                )];
                for row in data["tools"].as_array().context("Informe inválido")? {
                    rows.push(format!(
                        "{} · {}  {}/{}  {}",
                        row["domain"].as_str().unwrap_or("-"),
                        row["tool"].as_str().unwrap_or("-"),
                        row["passed"],
                        row["total"],
                        row["status"].as_str().unwrap_or("-")
                    ));
                }
                rows.push(format!(
                    "Propuestas de revisión · {}",
                    data["proposals"].as_array().map_or(0, Vec::len)
                ));
                self.push("Motor", rows.join("\n"));
            }
            return Ok(());
        }
        let mut reply = session.prompt(
            text,
            &AtomicBool::new(false),
            |_, _, _| Ok(false),
            |_, _, _, _| anyhow::bail!("Comando local"),
        )?;
        self.context = ContextBar::refresh(session);
        if text == "/help" {
            reply.push_str("\nCtrl+K elige cliente · Ctrl+R retoma un encargo · /eval muestra el último diagnóstico local · /exit sale.");
        }
        if matches!(text.split_whitespace().next(), Some("/new" | "/work"))
            || session.model != self.client
        {
            self.log.clear();
            self.delegates = 0;
            self.calls = 0;
            self.elapsed = 0;
        }
        self.client = session.model.clone();
        if text.split_whitespace().next() == Some("/new") {
            reply = format!("Nueva conversación\n{reply}");
        }
        self.push("Motor", reply);
        Ok(())
    }

    fn start_turn(&mut self, text: &str) {
        self.scroll = 0;
        self.push("Tú", text);
        self.calls = 0;
        self.elapsed = 0;
        self.delegates = 0;
        self.turn = Some(Turn::stream(
            self.session.take().unwrap(),
            text.to_owned(),
            crate::inference::generate_stream,
        ));
    }

    fn cancel_turn(&mut self) {
        if let Some(turn) = &self.turn {
            turn.cancel.store(true, Ordering::Release);
            self.permission = None;
            self.input = Editor::default();
            self.scroll = 0;
        }
    }

    fn command(&mut self, command: &str) {
        self.scroll = 0;
        let mut words = command.split_whitespace();
        if words.next() == Some("/permisos") && words.next().is_some() {
            self.start_turn(command);
        } else if self.local(command).is_err() {
            self.push(
                "Error",
                "Foreman no pudo completar el comando. Revisa /help y /status.",
            );
        }
    }

    fn key(&mut self, key: KeyEvent, page: usize) -> bool {
        if key.kind == KeyEventKind::Release {
            return false;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let quit = ctrl && matches!(key.code, KeyCode::Char('c' | 'd'));
        if quit || (key.code == KeyCode::Esc && self.permission.is_none() && self.turn.is_some()) {
            if self.turn.is_some() {
                self.cancel_turn();
                return ctrl && key.code == KeyCode::Char('d');
            }
            return quit;
        }
        if let Some(menu) = &mut self.menu {
            let n = menu.options.len();
            match key.code {
                KeyCode::Esc => self.menu = None,
                KeyCode::Up if n > 0 => menu.selected = (menu.selected + n - 1) % n,
                KeyCode::Down if n > 0 => menu.selected = (menu.selected + 1) % n,
                KeyCode::Enter if n > 0 => {
                    let cmd = menu.commands[menu.selected].clone();
                    self.menu = None;
                    self.command(&cmd);
                }
                _ => (),
            }
            return false;
        }
        if matches!(key.code, KeyCode::PageUp | KeyCode::PageDown) {
            self.scroll = if (key.code == KeyCode::PageUp) != self.permission.is_some() {
                self.scroll.saturating_add(page)
            } else {
                self.scroll.saturating_sub(page)
            };
            return false;
        }
        if let Some(p) = &self.permission {
            match key.code {
                KeyCode::Esc | KeyCode::Enter => {
                    let accepted = key.code == KeyCode::Enter && self.input.text == p.code;
                    let sent = p.reply.send(accepted).is_ok();
                    self.permission = None;
                    self.scroll = 0;
                    self.input = Editor::default();
                    self.push(
                        "Permiso",
                        if !sent {
                            "Solicitud vencida."
                        } else if accepted {
                            "Confirmación enviada para el alcance indicado."
                        } else {
                            "Solicitud rechazada."
                        },
                    );
                }
                KeyCode::Backspace => self.input.edit(key),
                KeyCode::Char(c)
                    if c.is_ascii_hexdigit() && self.input.text.len() < p.code.len() =>
                {
                    self.input.edit(key)
                }
                _ => (),
            }
            return false;
        }
        if self.turn.is_some() {
            return false;
        }
        match key.code {
            KeyCode::Char('k') if ctrl => self.command("/model"),
            KeyCode::Char('r') if ctrl => self.command("/jobs"),
            KeyCode::Enter
                if key
                    .modifiers
                    .intersects(KeyModifiers::ALT | KeyModifiers::SHIFT) =>
            {
                self.input.insert("\n");
            }
            KeyCode::Enter => {
                let draft = std::mem::take(&mut self.input);
                let text = draft.text.trim();
                if text == "/exit" {
                    return true;
                }
                if text.starts_with('/') {
                    self.command(text)
                } else if !text.is_empty() {
                    if self.client.is_empty() {
                        self.push("Motor", "Configura un cliente en fh setup --edit.");
                        self.input = draft;
                    } else {
                        self.start_turn(text);
                    }
                }
            }
            _ => self.input.edit(key),
        }
        false
    }

    fn handle(&mut self, event: Event, page: usize) -> bool {
        match event {
            Event::Key(key) => return self.key(key, page),
            Event::Paste(text)
                if self.turn.is_none() && self.menu.is_none() && self.permission.is_none() =>
            {
                let cleaned = text
                    .replace("\r\n", "\n")
                    .replace('\r', "\n")
                    .replace('\t', "    ");
                if !self.input.insert(&view::clean(&cleaned)) {
                    self.push("Motor", "El bloque no cabe. Máximo 64 KiB por mensaje.");
                }
            }
            _ => (),
        }
        false
    }
}

struct Shutdown {
    requested: Arc<AtomicBool>,
    handlers: Vec<signal_hook::SigId>,
}

impl Shutdown {
    fn register() -> Result<Self> {
        let mut shutdown = Self {
            requested: Arc::new(AtomicBool::new(false)),
            handlers: Vec::new(),
        };
        for signal in [
            signal_hook::consts::SIGTERM,
            signal_hook::consts::SIGHUP,
            signal_hook::consts::SIGINT,
        ] {
            shutdown.handlers.push(signal_hook::flag::register(
                signal,
                shutdown.requested.clone(),
            )?);
        }
        Ok(shutdown)
    }
}

impl Drop for Shutdown {
    fn drop(&mut self) {
        for handler in self.handlers.drain(..) {
            signal_hook::low_level::unregister(handler);
        }
    }
}

struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), DisableBracketedPaste, Show);
        ratatui::restore();
    }
}

pub fn run(args: &[String]) -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "fh tui requiere una terminal interactiva (TTY)"
    );
    let shutdown = Shutdown::register()?;
    let mut app = App::new(terminal_session(args)?);
    // Restaurar antes de que App::drop espere al trabajador cancelado.
    let _restore = Restore;
    let mut terminal = ratatui::try_init()?;
    execute!(io::stdout(), EnableBracketedPaste)?;
    loop {
        let mut max = 0;
        let frame = terminal.draw(|frame| max = view::draw(frame, &app.view()))?;
        if app.permission.is_none() && app.scroll > 0 {
            app.scroll = max.saturating_sub(app.max_scroll.saturating_sub(app.scroll));
        } else {
            app.scroll = app.scroll.min(max);
        }
        app.max_scroll = max;
        let page = (frame.area.height as usize).saturating_sub(15).max(1);
        loop {
            if shutdown.requested.load(Ordering::Acquire) {
                app.cancel_turn();
                return Ok(());
            }
            if app.update()? {
                break;
            }
            let timeout = if app.turn.is_some() { 50 } else { 100 };
            if event::poll(Duration::from_millis(timeout))? {
                if app.handle(event::read()?, page) {
                    return Ok(());
                }
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod activity_tests;
