//! Presentación pura: no abre terminales, sesiones, archivos ni clientes.
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const ORANGE: Color = Color::Rgb(255, 91, 48);
const MINT: Color = Color::Rgb(105, 202, 173);

pub(super) struct View<'a> {
    pub client: &'a str,
    pub folder: &'a str,
    pub model: &'a str,
    pub active: Option<(&'a str, &'a str)>,
    pub partial: &'a str,
    pub delegates: usize,
    pub work: Option<&'a str>,
    pub step: Option<&'a str>,
    pub domains: &'a [String],
    pub log: &'a [(String, String)],
    pub input: &'a str,
    pub cursor: usize,
    pub scroll: usize,
    pub max_scroll: usize,
    pub busy: bool,
    pub elapsed: u64,
    pub calls: usize,
    pub menu: Option<(&'a str, &'a [String], usize)>,
    pub permission: Option<(&'a str, &'a str, &'a str)>,
    pub cancelling: bool,
}

/// Máximo desplazamiento: desde abajo en conversación; desde arriba en permiso.
/// El propietario conserva el scroll y configura el alternate screen.
pub(super) fn draw(frame: &mut Frame<'_>, v: &View<'_>) -> usize {
    let area = frame.area();
    if area.width == 0 || area.height == 0 {
        return 0;
    }
    let margin = if area.width >= 48 { 2 } else { 0 };
    let width = area.width.saturating_sub(margin * 2);
    let pane = Rect::new(
        area.x + (area.width - width) / 2,
        area.y,
        width,
        area.height,
    );
    // Incluso en 1×1, la entrada y su cursor siguen siendo utilizables.
    let header_h = if pane.height >= 12 {
        4
    } else if pane.height >= 5 {
        1
    } else {
        0
    };
    let help_h = if pane.height >= 14 {
        2
    } else {
        u16::from(pane.height >= 4)
    };
    let status_h = u16::from(pane.height >= 7);
    let separator_h = u16::from(pane.height >= 9);
    let available = pane
        .height
        .saturating_sub(header_h + help_h + status_h + separator_h);
    let gutter = if width >= 24 { 2 } else { 0 };
    let (input_lines, caret) = text_rows(v.input, (width - gutter).max(1) as usize, Some(v.cursor));
    let input_h = (input_lines.len().min(6) as u16).min((available / 3).max(1));
    let body_h = available.saturating_sub(input_h);
    let body = Rect::new(pane.x, pane.y + header_h, width, body_h);
    let status = Rect::new(pane.x, body.bottom(), width, status_h);
    let separator = Rect::new(pane.x, status.bottom(), width, separator_h);
    let input = Rect::new(pane.x + gutter, separator.bottom(), width - gutter, input_h);
    let help = Rect::new(pane.x, input.bottom(), width, help_h);
    if gutter > 0 && (!v.busy || v.permission.is_some()) && v.menu.is_none() {
        frame.render_widget(
            Paragraph::new("❯").style(accent()),
            Rect::new(pane.x, input.y, gutter, 1),
        );
    }
    header(frame, Rect::new(pane.x, pane.y, width, header_h), v);

    let max_scroll = if let Some((title, detail, code)) = v.permission {
        let mut lines = vec![styled("Permiso requerido", accent()), Line::default()];
        append(&mut lines, title, width, strong());
        lines.push(Line::default());
        append(&mut lines, detail, width, Style::default());
        lines.push(Line::default());
        append(
            &mut lines,
            &format!("Para autorizar, escribe {}", clean(code)),
            width,
            strong(),
        );

        let max = lines.len().saturating_sub(body.height as usize);
        render_lines(frame, body, lines, v.scroll.min(max));
        max
    } else if let Some((title, clients, selected)) = v.menu {
        let mut lines = vec![styled(title, strong()), Line::default()];
        let mut selected_row = 2;
        for (index, client) in clients.iter().enumerate() {
            if index == selected {
                selected_row = lines.len();
            }
            let prefix = if index == selected { "> " } else { "  " };
            append(
                &mut lines,
                &format!("{prefix}{}", clean(client)),
                width,
                if index == selected {
                    accent()
                } else {
                    Style::default()
                },
            );
        }
        if clients.is_empty() {
            append(&mut lines, "No hay opciones disponibles.", width, muted());
        }

        let start = selected_row
            .saturating_sub(body.height.saturating_sub(2) as usize)
            .min(lines.len().saturating_sub(body.height as usize));
        render_lines(frame, body, lines, start);
        0
    } else if v.log.is_empty() && !v.busy {
        let mut lines = vec![
            Line::default(),
            styled("¿En qué trabajamos?", strong()),
            Line::default(),
        ];
        for (command, description) in [
            ("/models", "Ver modelos por tarea"),
            ("/permisos", "Consultar y ajustar accesos"),
            ("/work", "Retomar un encargo"),
            ("/new", "Empezar otra conversación"),
            ("/eval", "Último diagnóstico"),
        ] {
            if width >= 44 {
                lines.push(Line::from(vec![
                    Span::styled(format!("  {command:<12}"), strong()),
                    Span::styled(description, muted()),
                ]));
            } else {
                append(
                    &mut lines,
                    &format!("{command}  {description}"),
                    width,
                    muted(),
                );
            }
        }
        render_lines(frame, body, lines, 0);
        0
    } else {
        let mut lines = Vec::new();
        let mut activity = false;
        for (label, text) in v.log {
            let event = matches!(label.as_str(), "Subagente" | "Herramienta" | "Coordinación");
            if !lines.is_empty() && !(event && activity) {
                lines.push(Line::default());
            }
            activity = event;
            if event {
                activity_line(&mut lines, label, text, width, false);
            } else {
                message(&mut lines, label, text, width);
            }
        }
        if !v.partial.is_empty() && !v.cancelling {
            lines.push(Line::default());
            message(&mut lines, "Foreman", v.partial, width);
        } else if let Some((kind, detail)) = v.active {
            if !activity {
                lines.push(Line::default());
            }
            if kind != "Coordinación" {
                activity_line(&mut lines, kind, detail, width, true);
            }
        }
        let max = lines.len().saturating_sub(body.height as usize);
        // PgUp fija la primera fila visible aunque llegue más texto.
        let top = if v.scroll == 0 {
            max
        } else {
            v.max_scroll.saturating_sub(v.scroll).min(max)
        };
        render_lines(frame, body, lines, top);
        max
    };

    let state = if v.permission.is_some() {
        "Esperando autorización"
    } else if v.cancelling {
        "Cancelando…"
    } else if !v.partial.is_empty() {
        "Escribiendo…"
    } else if let Some((kind, _)) = v.active {
        match kind {
            "Herramienta" => "Ejecutando…",
            "Subagente" => "Delegando…",
            _ => "Pensando…",
        }
    } else if v.busy {
        "En curso"
    } else {
        "Listo"
    };
    let call_word = if v.calls == 1 { "llamada" } else { "llamadas" };
    let mut metrics = String::new();
    if v.busy || v.calls > 0 {
        metrics = format!("  ·  {} s  ·  {} {call_word}", v.elapsed, v.calls);
        if v.delegates > 0 {
            metrics.push_str(&format!(
                "  ·  {} subagente{}",
                v.delegates,
                if v.delegates == 1 { "" } else { "s" }
            ));
        }
    }
    let mut spans = vec![
        Span::styled(
            if v.busy { "✳ " } else { "● " },
            if v.busy { accent() } else { strong().fg(MINT) },
        ),
        Span::styled(state, if v.busy { accent() } else { strong() }),
    ];
    if let Some((_, detail)) = v.active {
        if v.permission.is_none()
            && !v.cancelling
            && width as usize > UnicodeWidthStr::width(detail) + 20
        {
            spans.push(Span::raw(format!("  {detail}")));
        }
    }
    let mut line = Line::from(spans);
    if line.width() + UnicodeWidthStr::width(metrics.as_str()) <= width as usize {
        line.push_span(Span::styled(metrics, muted()));
    }
    frame.render_widget(Paragraph::new(line), status);
    rule(frame, separator);
    let first_input = caret
        .0
        .saturating_sub(input.height.saturating_sub(1) as usize);
    if !v.busy && v.input.is_empty() && v.permission.is_none() && v.menu.is_none() {
        frame.render_widget(Paragraph::new("Escribe un mensaje…").style(muted()), input);
    } else {
        let lines = input_lines.into_iter().map(Line::from).collect();
        render_lines(frame, input, lines, first_input);
    }
    if (!v.busy || v.permission.is_some())
        && v.menu.is_none()
        && input.height > 0
        && input.width > 0
    {
        frame.set_cursor_position((
            input.x + (caret.1 as u16).min(input.width - 1),
            input.y + (caret.0.saturating_sub(first_input) as u16).min(input.height - 1),
        ));
    }
    let help_text = if v.permission.is_some() {
        "Enter confirmar · Esc rechazar · PgUp/PgDn leer"
    } else if v.menu.is_some() {
        "↑/↓ elegir · Enter confirmar · Esc cerrar"
    } else if v.busy || v.cancelling {
        "Esc cancelar · Ctrl+C cancelar · Ctrl+D salir · PgUp/PgDn historial"
    } else if width >= 112 {
        "Enter enviar · Alt+Enter salto · Ctrl+K cliente · Ctrl+R encargos · PgUp/PgDn historial · /help · Ctrl+D salir"
    } else if width >= 76 {
        "Enter enviar · Alt+Enter salto · Ctrl+K cliente · Ctrl+R encargos\nPgUp/PgDn historial · /help · Ctrl+D salir"
    } else if width >= 55 {
        "Enter enviar · Alt+Enter salto · Ctrl+K cliente · /help"
    } else {
        "Enter enviar · /help"
    };
    frame.render_widget(Paragraph::new(help_text).style(muted()), help);
    max_scroll
}

fn header(frame: &mut Frame<'_>, area: Rect, v: &View<'_>) {
    if area.height == 0 {
        return;
    }
    let mark = area.height >= 4 && area.width >= 44;
    let pad = if mark { 5 } else { 0 };
    if mark {
        for (row, glyph) in ["█▀▀▀", "█▀▀ ", "▀   "].iter().enumerate() {
            frame.render_widget(
                Paragraph::new(*glyph).style(accent()),
                Rect::new(area.x, area.y + row as u16, 4, 1),
            );
        }
    }
    let width = area.width - pad;
    let x = area.x + pad;
    let mut title = Line::from(Span::styled(clean(v.client), strong()));
    let model = if v.model.is_empty() {
        "Sin modelo"
    } else {
        v.model
    };
    let side = title.width() + 3 + UnicodeWidthStr::width(model) <= width as usize;
    if side {
        title.push_span(Span::styled(" · ", muted()));
        title.push_span(Span::styled(model, accent()));
    } else if area.height == 1 {
        title = Line::styled(model, accent());
    }
    frame.render_widget(Paragraph::new(title), Rect::new(x, area.y, width, 1));
    if area.height == 1 {
        return;
    }
    let mut parts = Vec::new();
    if !v.folder.is_empty() {
        parts.push(clean(v.folder).replace('\n', " "));
    }
    if !v.domains.is_empty() {
        parts.push(v.domains.join(", "));
    }
    if let Some(step) = v.step {
        parts.push(clean(step));
    }
    if parts.is_empty() {
        parts.push("Sin encargo activo".into());
    }
    let mut row = area.y + 1;
    if !side {
        frame.render_widget(
            Paragraph::new(model).style(accent()),
            Rect::new(x, row, width, 1),
        );
        row += 1;
    }
    let context = parts.join(" · ");
    frame.render_widget(
        Paragraph::new(context).style(muted()),
        Rect::new(x, row, width, 1),
    );
    if let Some(work) = v.work {
        let id = clean(work);
        let id = if id.starts_with("ACP-") && id.len() > 14 {
            format!("{}…", id.chars().take(12).collect::<String>())
        } else {
            id
        };
        let len = UnicodeWidthStr::width(id.as_str());
        if width as usize
            >= len + UnicodeWidthStr::width(v.client) + UnicodeWidthStr::width(model) + 6
        {
            frame.render_widget(
                Paragraph::new(id).style(muted()),
                Rect::new(area.right() - len as u16, area.y, len as u16, 1),
            );
        }
    }
    rule(frame, Rect::new(area.x, area.y + 3, area.width, 1));
}

fn activity_line(
    lines: &mut Vec<Line<'static>>,
    label: &str,
    text: &str,
    width: u16,
    running: bool,
) {
    let marker = if running { "  ├ " } else { "  └ " };
    let style = if running || !text.contains(" · Listo · ") {
        accent()
    } else {
        strong().fg(MINT)
    };
    let prefix = format!("{marker}{label}  ");
    let pad = UnicodeWidthStr::width(prefix.as_str());
    if width as usize <= pad + 14 {
        append(lines, &format!("{label}  {text}"), width, style);
        return;
    }
    for (i, row) in text_rows(text, width as usize - pad, None)
        .0
        .into_iter()
        .enumerate()
    {
        let tag = if i == 0 {
            prefix.clone()
        } else {
            " ".repeat(pad)
        };
        lines.push(Line::from(vec![
            Span::styled(tag, style),
            Span::styled(row, if running { Style::default() } else { muted() }),
        ]));
    }
}

fn message(lines: &mut Vec<Line<'static>>, label: &str, text: &str, width: u16) {
    let (prefix, style) = match label {
        "Tú" => ("❯ ", accent()),
        "Foreman" => ("● ", strong().fg(MINT)),
        "Motor" => ("· ", muted()),
        _ => ("! ", accent()),
    };
    let tag = format!("{prefix}{label}  ");
    let pad = if width >= 32 {
        UnicodeWidthStr::width(tag.as_str()) as u16
    } else {
        append(lines, label, width, style);
        0
    };
    let indent = " ".repeat(pad as usize);
    for (i, row) in text_rows(text, (width - pad) as usize, None)
        .0
        .into_iter()
        .enumerate()
    {
        let mark = if pad == 0 {
            ""
        } else if i == 0 {
            &tag
        } else {
            &indent
        };
        let body = if label == "Tú" {
            strong()
        } else {
            Style::default()
        };
        lines.push(Line::from(vec![
            Span::styled(mark.to_owned(), style),
            Span::styled(row, body),
        ]));
    }
}

fn strong() -> Style {
    Style::default().add_modifier(Modifier::BOLD)
}
fn accent() -> Style {
    strong().fg(ORANGE)
}
fn muted() -> Style {
    Style::default().add_modifier(Modifier::DIM)
}
fn styled(text: &str, style: Style) -> Line<'static> {
    Line::styled(clean(text), style)
}
fn rule(frame: &mut Frame<'_>, area: Rect) {
    if area.height > 0 {
        frame.render_widget(
            Paragraph::new("─".repeat(area.width as usize)).style(muted()),
            area,
        );
    }
}
fn append(lines: &mut Vec<Line<'static>>, text: &str, width: u16, style: Style) {
    lines.extend(
        text_rows(text, width.max(1) as usize, None)
            .0
            .into_iter()
            .map(|s| Line::styled(s, style)),
    );
}
fn render_lines(frame: &mut Frame<'_>, area: Rect, lines: Vec<Line<'static>>, start: usize) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    frame.render_widget(
        Paragraph::new(
            lines
                .into_iter()
                .skip(start)
                .take(area.height as usize)
                .collect::<Vec<_>>(),
        ),
        area,
    );
}

/// Se conservan saltos de línea y grafemas; nunca se interpretan controles ANSI.
pub(super) fn clean(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\n' => Some(c),
            '\t' => Some(' '),
            c if c.is_control()
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') =>
            {
                None
            }
            c => Some(c),
        })
        .collect()
}

/// Mismo ajuste para pintar y localizar el cursor, incluyendo CJK y combinantes.
fn text_rows(text: &str, width: usize, cursor: Option<usize>) -> (Vec<String>, (usize, usize)) {
    let width = width.max(1);
    let mut boundary = cursor.unwrap_or(text.len()).min(text.len());
    while !text.is_char_boundary(boundary) {
        boundary -= 1;
    }
    let target = cursor.map_or(0, |_| clean(&text[..boundary]).len());
    let text = clean(text);
    let mut rows = vec![String::new()];
    let mut col = 0;
    let mut caret = None;
    let mut word_start = true;
    for (index, grapheme) in text.grapheme_indices(true) {
        let whitespace = grapheme.trim().is_empty();
        if word_start && !whitespace && col > 0 {
            let word = text[index..].split_whitespace().next().unwrap_or_default();
            let len = UnicodeWidthStr::width(word);
            if len <= width && col + len > width {
                rows.push(String::new());
                col = 0;
            }
        }
        word_start = whitespace;
        let newline = grapheme == "\n" || grapheme == "\r\n";
        let cells = if newline {
            0
        } else {
            UnicodeWidthStr::width(grapheme)
        };
        if !newline && col + cells > width {
            rows.push(String::new());
            col = 0;
        }
        if cursor.is_some() && caret.is_none() && target < index + grapheme.len() {
            // Un byte en medio de un grafema se muestra al comienzo del grafema.
            if col == width {
                rows.push(String::new());
                col = 0;
            }
            caret = Some((rows.len() - 1, col));
        }
        if newline {
            rows.push(String::new());
            col = 0;
        } else if cells > width {
            // Un grafema ancho no cabe en un terminal de una columna.
            rows.last_mut().unwrap().push('�');
            col = 1;
        } else {
            rows.last_mut().unwrap().push_str(grapheme);
            col += cells;
        }
    }
    if cursor.is_some() && caret.is_none() {
        if col == width {
            rows.push(String::new());
            col = 0;
        }
        caret = Some((rows.len() - 1, col));
    }
    (rows, caret.unwrap_or((0, 0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    fn view<'a>() -> View<'a> {
        View {
            client: "Foreman Codex",
            folder: "demo",
            model: "gpt-6.3-astra",
            active: None,
            partial: "",
            delegates: 0,
            work: Some("FH-026"),
            step: Some("implement"),
            domains: &[],
            log: &[],
            input: "",
            cursor: 0,
            scroll: 0,
            max_scroll: 0,
            busy: false,
            elapsed: 0,
            calls: 0,
            menu: None,
            permission: None,
            cancelling: false,
        }
    }
    fn render(v: &View<'_>, width: u16, height: u16) -> (String, usize, Terminal<TestBackend>) {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut max = 0;
        terminal.draw(|frame| max = draw(frame, v)).unwrap();
        let b = terminal.backend().buffer();
        let text = (0..height)
            .map(|y| (0..width).map(|x| b[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        (text, max, terminal)
    }
    #[test]
    fn portada_muestra_marca_contexto_y_acciones() {
        let (text, _, terminal) = render(&view(), 100, 30);
        for expected in [
            "Foreman",
            "FH-026",
            "Foreman Codex",
            "¿En qué trabajamos?",
            "/models",
            "/new",
            "/work",
            "/eval",
            "Ctrl+R",
            "Alt+Enter",
        ] {
            assert!(text.contains(expected), "Falta {expected}: {text}");
        }
        assert!(terminal
            .backend()
            .buffer()
            .content
            .iter()
            .all(|c| c.bg == Color::Reset));
        assert!(terminal
            .backend()
            .buffer()
            .content
            .iter()
            .any(|c| c.fg == ORANGE));
    }
    #[test]
    fn historial_se_desplaza_desde_abajo() {
        let log = (0..40)
            .map(|n| ("Foreman".into(), format!("Respuesta {n:02}")))
            .collect::<Vec<_>>();
        let mut v = view();
        v.log = &log;
        let (bottom, max, _) = render(&v, 80, 20);
        assert!(bottom.contains("Respuesta 39"));
        assert!(!bottom.contains("Respuesta 00"));
        v.max_scroll = max;
        v.scroll = 6;
        let (paused, _, _) = render(&v, 80, 20);
        v.partial = "más texto\nmás texto\nmás texto";
        let (growing, _, _) = render(&v, 80, 20);
        assert_eq!(
            paused.lines().skip(4).take(11).collect::<Vec<_>>(),
            growing.lines().skip(4).take(11).collect::<Vec<_>>()
        );
        v.partial = "";
        v.scroll = usize::MAX;
        let (top, same_max, _) = render(&v, 80, 20);
        assert_eq!(max, same_max);
        assert!(top.contains("Respuesta 00"));
    }
    #[test]
    fn permiso_largo_es_legible_hasta_el_codigo() {
        let detail = format!(
            "INICIO\n{}\nFIN DEL DETALLE",
            "datos completos\n".repeat(90)
        );
        let mut v = view();
        v.permission = Some(("Escribir archivo", &detail, "AB-42"));
        let (top, max, _) = render(&v, 64, 20);
        assert!(top.contains("INICIO"));
        assert!(max > 80);
        v.scroll = max;
        let (bottom, _, _) = render(&v, 64, 20);
        assert!(bottom.contains("FIN DEL DETALLE"));
        assert!(bottom.contains("AB-42"));
        assert!(bottom.contains("Esc rechazar"));
    }
    #[test]
    fn selector_muestra_el_cliente_seleccionado_del_perfil() {
        let clients = (0..30)
            .map(|i| format!("cliente-{i:02}"))
            .collect::<Vec<_>>();
        let mut v = view();
        v.menu = Some(("Elegir cliente", &clients, 29));
        let (text, _, _) = render(&v, 60, 16);
        assert!(text.contains("> cliente-29"));
        assert!(text.contains("Esc cerrar"));
    }
    #[test]
    fn cursor_unicode_y_entrada_multilinea_tienen_posicion_real() {
        let mut v = view();
        v.input = "界e\u{301}\nsegunda";
        v.cursor = "界e\u{301}".len();
        let (_, _, mut terminal) = render(&v, 40, 20);
        let position = terminal.get_cursor_position().unwrap();
        assert_eq!(position.x, 5);
        v.input = "línea\n";
        v.cursor = v.input.len();
        let (text, _, mut terminal) = render(&v, 40, 20);
        let p = terminal.get_cursor_position().unwrap();
        assert!(text.contains("línea"));
        assert_eq!(p.x, 2);
        assert_eq!(p.y, 17);
    }
    #[test]
    fn entrada_pegada_se_recorta_alrededor_del_cursor() {
        let input = (0..100)
            .map(|n| format!("línea {n:02}\n"))
            .collect::<String>();
        let mut v = view();
        v.input = &input;
        v.cursor = input.len();
        let (text, _, mut terminal) = render(&v, 80, 24);
        assert!(text.contains("línea 99"));
        assert!(!text.contains("línea 00"));
        let p = terminal.get_cursor_position().unwrap();
        assert!(p.y < 24);
        assert!(p.x < 80);
        v.cursor = 0;
        let (text, _, _) = render(&v, 80, 24);
        assert!(text.contains("línea 00"));
    }
    #[test]
    fn terminal_estrecho_y_controles_no_rompen_el_render() {
        let log = vec![(
            "Error".into(),
            "界界 e\u{301}\u{1b}[31m\u{7}\u{202e}".into(),
        )];
        let mut v = view();
        v.log = &log;
        v.input = "界e\u{301}\nfin";
        v.cursor = v.input.len();
        for width in [1, 2, 12, 32, 80] {
            for height in [1, 2, 4, 8, 24] {
                let (text, _, mut terminal) = render(&v, width, height);
                assert!(!text.contains('\u{1b}'));
                assert!(!text.contains('\u{7}'));
                assert!(!text.contains('\u{202e}'));
                let p = terminal.get_cursor_position().unwrap();
                assert!(p.x < width && p.y < height);
            }
        }
    }
    #[test]
    fn ejecucion_y_cancelacion_conservan_metricas() {
        let mut v = view();
        v.busy = true;
        v.elapsed = 17;
        v.calls = 3;
        let (text, _, _) = render(&v, 100, 24);
        assert!(text.contains("En curso"));
        assert!(text.contains("17 s"));
        assert!(text.contains("3 llamadas"));
        v.cancelling = true;
        assert!(render(&v, 100, 24).0.contains("Cancelando…"));
    }
}
