//! FH-028, tabla de decisión (sin objetivo de optimización):
//! arranque/cambio de cliente -> coordinador base o preferencia del dominio;
//! 140 columnas -> 105 caracteres en una fila; 70 -> ajuste sin perder texto;
//! delegación + herramienta -> metadatos persistentes, nunca contenido interno.
use super::super::tests::fixture;
use super::*;
use ratatui::{backend::TestBackend, Terminal};
use serde_json::json;
use std::fs;

fn render(app: &App, width: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, 48)).unwrap();
    terminal
        .draw(|frame| {
            view::draw(frame, &app.view());
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    (0..48)
        .map(|y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn visible(screen: &str, required: &[&str], forbidden: &[&str]) -> Vec<String> {
    required
        .iter()
        .filter(|s| !screen.contains(**s))
        .map(|s| format!("Falta {s}"))
        .chain(
            forbidden
                .iter()
                .filter(|s| screen.contains(**s))
                .map(|s| format!("Filtra {s}")),
        )
        .collect()
}

#[test]
fn modelo_visibilidad_fh028_ejemplos_a_mano() {
    assert_eq!(
        visible(
            "Subagente Pruebas sonnet Listo",
            &["Subagente", "Pruebas", "sonnet", "Listo"],
            &["SECRETO"]
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        visible("Pruebas SECRETO", &["Listo"], &["SECRETO"]),
        vec!["Falta Listo", "Filtra SECRETO"]
    );
}

fn finish(app: &mut App) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while app.turn.is_some() {
        app.update().unwrap();
        assert!(
            app.permission.is_none(),
            "La fixture autónoma solicitó permiso"
        );
        assert!(Instant::now() < deadline, "El turno no terminó");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn fh028_coordinador_visible_desde_inicio_respeta_dominio_y_cambio_de_cliente() {
    for preference in [false, true] {
        for client in ["codex", "claude"] {
            let (_tmp, mut session) = fixture();
            session.select(client).unwrap();
            session.selected = Some(json!(["software"]));
            if preference {
                fs::write(
                    session.home.join("domains/software/models.json"),
                    json!({
                        "codex":{"coordinator":"gpt-6-luna"},
                        "claude":{"coordinator":"haiku"}
                    })
                    .to_string(),
                )
                .unwrap();
            }
            let models = if preference {
                ["gpt-6-luna", "haiku"]
            } else {
                ["gpt-6.3-astra", "opus"]
            };
            let index = usize::from(client == "claude");
            let mut app = App::new(session);
            assert_eq!(
                visible(&render(&app, 140), &[models[index]], &[models[1 - index]]),
                Vec::<String>::new()
            );
            app.command(if client == "codex" {
                "/model claude"
            } else {
                "/model codex"
            });
            assert_eq!(
                visible(&render(&app, 140), &[models[1 - index]], &[models[index]]),
                Vec::<String>::new()
            );
        }
    }
}

#[test]
fn fh028_editor_usa_ancho_disponible_y_se_ajusta_al_reducir() {
    let (_tmp, session) = fixture();
    let mut app = App::new(session);
    let text = "X".repeat(105);
    app.handle(Event::Paste(text.clone()), 5);
    let wide = render(&app, 140);
    assert_eq!(visible(&wide, &[&text], &[]), Vec::<String>::new());
    assert_eq!(wide.lines().filter(|row| row.contains('X')).count(), 1);
    let narrow = render(&app, 70);
    assert_eq!(
        narrow.matches('X').count(),
        105,
        "El ajuste perdió texto: {narrow}"
    );
    assert!(narrow.lines().filter(|row| row.contains('X')).count() > 1);
    assert_eq!(
        visible(&render(&app, 140), &[&text], &[]),
        Vec::<String>::new()
    );
}

#[test]
fn fh028_historial_usa_ancho_disponible_y_se_ajusta_al_reducir() {
    let (_tmp, session) = fixture();
    let mut app = App::new(session);
    let text = "Z".repeat(105);
    let response = text.clone();
    app.turn = Some(Turn::start(
        app.session.take().unwrap(),
        "software".into(),
        move |_, _, _, _| Ok(json!({"action":"answer","text":response}).to_string()),
    ));
    finish(&mut app);
    let wide = render(&app, 140);
    assert_eq!(visible(&wide, &[&text], &[]), Vec::<String>::new());
    assert_eq!(wide.lines().filter(|row| row.contains('Z')).count(), 1);
    let narrow = render(&app, 70);
    assert_eq!(
        narrow.matches('Z').count(),
        105,
        "El ajuste perdió texto: {narrow}"
    );
    assert!(narrow.lines().filter(|row| row.contains('Z')).count() > 1);
    assert_eq!(
        visible(&render(&app, 140), &[&text], &[]),
        Vec::<String>::new()
    );
}

#[test]
fn fh028_subagente_y_herramienta_reales_quedan_en_historial_sin_contenido_privado() {
    for (client, delegated_model) in [("codex", "gpt-6.1-sol"), ("claude", "sonnet")] {
        let (_tmp, mut session) = fixture();
        session.select(client).unwrap();
        session.selected = Some(json!(["software"]));
        let mut policy = crate::domains::policy(&session.home, "software").unwrap();
        policy["projectTools"] = json!(["read-file"]);
        policy["autonomousProject"] = json!(true);
        fs::write(
            session.home.join("domains/software/policy.json"),
            policy.to_string(),
        )
        .unwrap();
        fs::write(
            session.root.join("ARGUMENTO_INTERNO_FH028.txt"),
            "RESULTADO_HERRAMIENTA_FH028",
        )
        .unwrap();
        let mut app = App::new(session);
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = calls.clone();
        app.turn = Some(Turn::start(
            app.session.take().unwrap(),
            "software comprobar ejemplo".into(),
            move |actual, model, prompt, _| {
                assert_eq!(actual, client);
                Ok(match count.fetch_add(1, Ordering::SeqCst) {
                0 => json!({"action":"delegate","kind":"tests","task":"TAREA_DELEGADA_FH028"}),
                1 => {
                    assert_eq!(model, delegated_model);
                    assert!(prompt.contains("TAREA_DELEGADA_FH028"));
                    json!({"action":"answer","text":"RESULTADO_DELEGADO_FH028"})
                }
                2 => {
                    assert!(prompt.contains("RESULTADO_DELEGADO_FH028"));
                    json!({"action":"tool","domain":"software","tool":"read-file","input":{"path":"ARGUMENTO_INTERNO_FH028.txt"}})
                }
                3 => {
                    assert!(prompt.contains("RESULTADO_HERRAMIENTA_FH028"), "La herramienta debe ejecutarse realmente");
                    json!({"action":"answer","text":"SINTESIS_PUBLICA_FH028"})
                }
                _ => panic!("Inferencia extra inesperada"),
            }.to_string())
            },
        ));
        finish(&mut app);
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        let forbidden = [
            "TAREA_DELEGADA_FH028",
            "RESULTADO_DELEGADO_FH028",
            "ARGUMENTO_INTERNO_FH028",
            "RESULTADO_HERRAMIENTA_FH028",
        ];
        // Solo texto renderizado, sin inspeccionar estructuras internas del historial.
        for after_command in [false, true] {
            if after_command {
                app.command("/status");
            }
            let screen = render(&app, 140);
            assert_eq!(
                visible(
                    &screen,
                    &[
                        "Subagente",
                        "Pruebas",
                        delegated_model,
                        "read-file",
                        "SINTESIS_PUBLICA_FH028"
                    ],
                    &forbidden
                ),
                Vec::<String>::new(),
                "{screen}"
            );
            // El Listo del pie no demuestra éxito de las actividades del historial.
            let history = screen.split("SINTESIS_PUBLICA_FH028").next().unwrap();
            assert!(
                history.matches("Listo").count() >= 2,
                "Faltan los estados de éxito del subagente y la herramienta: {screen}"
            );
        }
    }
}

// Cada pausa confirma que los eventos ya están en cola y mantiene vivo el turno.
fn checkpoint(ready: &mpsc::Sender<usize>, resume: &mpsc::Receiver<()>, stage: usize) {
    ready.send(stage).unwrap();
    resume
        .recv_timeout(Duration::from_secs(2))
        .expect("La prueba no liberó el proveedor ficticio");
}

fn intermediate(app: &mut App, ready: &mpsc::Receiver<usize>, stage: usize) -> String {
    assert_eq!(ready.recv_timeout(Duration::from_secs(2)).unwrap(), stage);
    app.update().unwrap();
    render(app, 140)
}

#[test]
fn fh028_stream_muestra_pensando_y_answer_parcial_sin_json_antes_del_final() {
    let (_tmp, session) = fixture();
    let mut app = App::new(session);
    let (ready, stages) = mpsc::channel();
    let (resume, gate) = mpsc::channel();
    app.turn = Some(Turn::stream(
        app.session.take().unwrap(),
        "software ejemplo".into(),
        move |_, model, _, _, emit, model_info| {
            model_info(model);
            checkpoint(&ready, &gate, 0);
            emit("{\"action\":\"ans");
            checkpoint(&ready, &gate, 1);
            emit("wer\",\"text\":\"Vista parcial");
            checkpoint(&ready, &gate, 2);
            emit(" completa\"}");
            Ok(json!({"action":"answer","text":"Vista parcial completa"}).to_string())
        },
    ));
    let screen = intermediate(&mut app, &stages, 0);
    assert_eq!(
        visible(
            &screen,
            &["Pensando…"],
            &["Vista parcial", "\"action\"", "\"text\""]
        ),
        Vec::<String>::new()
    );
    resume.send(()).unwrap();
    let screen = intermediate(&mut app, &stages, 1);
    assert_eq!(
        visible(
            &screen,
            &["Pensando…"],
            &["\"action\"", "\"ans", "\"text\""]
        ),
        Vec::<String>::new()
    );
    resume.send(()).unwrap();
    let screen = intermediate(&mut app, &stages, 2);
    assert_eq!(
        visible(
            &screen,
            &["Vista parcial"],
            &["\"action\"", "\"text\"", "completa"]
        ),
        Vec::<String>::new()
    );
    resume.send(()).unwrap();
    finish(&mut app);
    let screen = render(&app, 140);
    assert_eq!(
        visible(
            &screen,
            &["Vista parcial completa"],
            &["Pensando…", "\"action\"", "\"text\""]
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        screen.matches("Vista parcial").count(),
        1,
        "El final duplicó el preview"
    );
}

fn autonomous_stream_app() -> (tempfile::TempDir, App) {
    let (tmp, mut session) = fixture();
    session.selected = Some(json!(["software"]));
    let mut policy = crate::domains::policy(&session.home, "software").unwrap();
    policy["projectTools"] = json!(["read-file"]);
    policy["autonomousProject"] = json!(true);
    fs::write(
        session.home.join("domains/software/policy.json"),
        policy.to_string(),
    )
    .unwrap();
    fs::write(
        session.root.join("ARG_STREAM_FH028.txt"),
        "RESULTADO_LOCAL_STREAM_FH028",
    )
    .unwrap();
    (tmp, App::new(session))
}

#[test]
fn fh028_stream_filtra_delegacion_herramienta_y_respuesta_del_subagente() {
    let (_tmp, mut app) = autonomous_stream_app();
    let (ready, stages) = mpsc::channel();
    let (resume, gate) = mpsc::channel();
    let mut call = 0;
    app.turn = Some(Turn::stream(
        app.session.take().unwrap(),
        "software ejemplo".into(),
        move |_, model, prompt, _, emit, model_info| {
            model_info(model);
            let stage = call;
            call += 1;
            let value = match stage {
                0 => json!({"action":"delegate","kind":"tests","task":"TAREA_STREAM_FH028"}),
                1 => json!({"action":"answer","text":"SECRETO_SUBAGENTE_STREAM_FH028"}),
                2 => {
                    assert!(prompt.contains("SECRETO_SUBAGENTE_STREAM_FH028"));
                    json!({"action":"tool","domain":"software","tool":"read-file","input":{"path":"ARG_STREAM_FH028.txt"}})
                }
                3 => {
                    assert!(prompt.contains("RESULTADO_LOCAL_STREAM_FH028"));
                    json!({"action":"answer","text":"Sintesis publica streaming"})
                }
                _ => panic!("Inferencia extra"),
            };
            let raw = value.to_string();
            // Fragmentos de protocolo reales, incluyendo la respuesta privada del delegado.
            let boundary = raw.len() / 2;
            emit(&raw[..boundary]);
            emit(&raw[boundary..]);
            checkpoint(&ready, &gate, stage);
            Ok(raw)
        },
    ));
    for stage in 0..4 {
        let screen = intermediate(&mut app, &stages, stage);
        assert_eq!(
            visible(
                &screen,
                &[],
                &[
                    "\"action\"",
                    "\"input\"",
                    "\"task\"",
                    "\"text\"",
                    "\"tool\"",
                    "TAREA_STREAM_FH028",
                    "SECRETO_SUBAGENTE_STREAM_FH028",
                    "ARG_STREAM_FH028",
                    "RESULTADO_LOCAL_STREAM_FH028",
                ]
            ),
            Vec::<String>::new(),
            "Etapa {stage}: {screen}"
        );
        if stage == 1 {
            assert_eq!(
                visible(&screen, &["Subagente", "Pruebas", "gpt-6.1-sol"], &[]),
                Vec::<String>::new()
            );
        }
        if stage == 3 {
            assert_eq!(
                visible(
                    &screen,
                    &["Sintesis publica streaming", "read-file", "Listo"],
                    &[]
                ),
                Vec::<String>::new()
            );
        }
        resume.send(()).unwrap();
    }
    finish(&mut app);
    assert_eq!(
        render(&app, 140)
            .matches("Sintesis publica streaming")
            .count(),
        1
    );
}

#[test]
fn fh028_cancelar_con_exitos_en_cola_conserva_listo_y_descarta_preview_pendiente() {
    let (_tmp, mut app) = autonomous_stream_app();
    let (ready, stages) = mpsc::channel();
    let (resume, gate) = mpsc::channel();
    let mut call = 0;
    app.turn = Some(Turn::stream(
        app.session.take().unwrap(),
        "software ejemplo".into(),
        move |_, _, prompt, _, emit, _| {
            call += 1;
            Ok(match call {
                1 => json!({"action":"delegate","kind":"tests","task":"TAREA_CANCELADA_FH028"}),
                2 => json!({"action":"answer","text":"DATO_DELEGADO_CANCELADO_FH028"}),
                3 => json!({"action":"tool","domain":"software","tool":"read-file","input":{"path":"ARG_STREAM_FH028.txt"}}),
                4 => {
                    assert!(prompt.contains("RESULTADO_LOCAL_STREAM_FH028"));
                    emit("{\"action\":\"answer\",\"text\":\"PREVIEW_CANCELADO_FH028");
                    // Los Finished de subagente y herramienta preceden esta pausa.
                    checkpoint(&ready, &gate, 4);
                    json!({"action":"answer","text":"FINAL_CANCELADO_FH028"})
                }
                _ => panic!("Inferencia extra"),
            }.to_string())
        },
    ));
    // No se drena ninguna actualización antes de cancelar.
    assert_eq!(stages.recv_timeout(Duration::from_secs(2)).unwrap(), 4);
    app.handle(
        Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        5,
    );
    resume.send(()).unwrap();
    finish(&mut app);
    let screen = render(&app, 140);
    assert_eq!(
        visible(
            &screen,
            &["Subagente", "Pruebas", "read-file", "Turno cancelado"],
            &[
                "PREVIEW_CANCELADO_FH028",
                "FINAL_CANCELADO_FH028",
                "DATO_DELEGADO_CANCELADO_FH028",
                "ARG_STREAM_FH028",
            ]
        ),
        Vec::<String>::new(),
        "{screen}"
    );
    let history = screen.split("Turno cancelado").next().unwrap();
    assert!(
        history.matches("Listo").count() >= 2,
        "La cancelación cambió éxitos previos en cola: {screen}"
    );
}
