use super::super::tests::fixture;
use super::*;
use serde_json::json;

fn wait_for(app: &mut App, done: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !done(app) {
        assert!(Instant::now() < deadline, "La terminal dejó de responder");
        app.update().unwrap();
        thread::sleep(Duration::from_millis(5));
    }
}
fn key(app: &mut App, code: KeyCode) {
    assert!(!app.handle(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)), 5));
}

#[test]
fn la_lectura_exige_un_codigo_por_uso_y_el_pegado_no_puede_aprobar() {
    for answer in ["correcto", "esc", "pegado", "equivocado"] {
        let (_tmp, mut session) = fixture();
        session.selected = Some(json!(["software"]));
        let mut app = App::new(session);
        let mut first = true;
        app.turn = Some(Turn::start(
            app.session.take().unwrap(),
            "software".into(),
            move |_, _, _, _| {
                if std::mem::take(&mut first) {
                    Ok(json!({"action":"tool","tool":"memory-read","domain":"software","input":{}}).to_string())
                } else {
                    Ok(json!({"action":"answer","text":"lectura comprobada"}).to_string())
                }
            },
        ));
        wait_for(&mut app, |a| a.permission.is_some());
        assert_eq!(app.calls, 1);
        let code = app.permission.as_ref().unwrap().code.clone();
        match answer {
            "esc" => key(&mut app, KeyCode::Esc),
            _ => {
                match answer {
                    "correcto" => {
                        for c in code.chars() {
                            key(&mut app, KeyCode::Char(c))
                        }
                    }
                    "pegado" => {
                        app.handle(Event::Paste(code.clone()), 5);
                    }
                    _ => key(&mut app, KeyCode::Char('0')),
                }
                key(&mut app, KeyCode::Enter);
            }
        }
        wait_for(&mut app, |a| a.turn.is_none());
        assert_eq!(app.calls, if answer == "correcto" { 2 } else { 1 });
        assert!(app.log.last().unwrap().1.contains(if answer == "correcto" {
            "lectura comprobada"
        } else {
            "bloqueó"
        }));
        assert!(app.input.text.is_empty() && app.log.iter().all(|(_, s)| !s.contains(&code)));
        app.command("/work");
        assert_eq!(app.menu.as_ref().unwrap().options.len(), 1);
        key(&mut app, KeyCode::Enter);
        assert!(app.context.work.is_some());
    }
}

#[test]
fn escape_cancela_la_inferencia_y_recupera_la_sesion() {
    let (_tmp, session) = fixture();
    let mut app = App::new(session);
    app.turn = Some(Turn::start(
        app.session.take().unwrap(),
        "software".into(),
        |_, _, _, cancel| {
            let deadline = Instant::now() + Duration::from_secs(3);
            while !cancel.load(Ordering::Acquire) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            anyhow::bail!("cliente")
        },
    ));
    wait_for(&mut app, |a| a.calls == 1);
    key(&mut app, KeyCode::Esc);
    wait_for(&mut app, |a| a.turn.is_none());
    assert!(app.session.is_some() && app.log.last().unwrap().1.contains("cancelado"));
}

#[test]
fn pegar_multilinea_nunca_envia_y_el_editor_borra_grafemas_completos() {
    let (_tmp, session) = fixture();
    let mut app = App::new(session);
    assert!(!app.handle(Event::Paste("hola\r\n/exit\n👨‍👦".into()), 5));
    key(&mut app, KeyCode::Backspace);
    assert_eq!(app.input.text, "hola\n/exit\n");
    assert!(!app.handle(Event::Paste("a".repeat(MAX_INPUT)), 5));
    assert_eq!(app.input.text, "hola\n/exit\n");
    assert!(app.turn.is_none());
}

#[test]
fn confirmar_el_mismo_cliente_conserva_el_borrador() {
    let (_tmp, session) = fixture();
    let mut app = App::new(session);
    app.input.insert("borrador");
    app.menu(false).unwrap();
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.input.text, "borrador");
    assert!(app.turn.is_none());
}

#[test]
fn eval_solo_lee_el_ultimo_informe_y_no_abre_un_turno() {
    let (_tmp, session) = fixture();
    let path = session.home.join("evaluation.json");
    let mut app = App::new(session);
    app.local("/eval").unwrap();
    assert!(app.log.last().unwrap().1.contains("Aún no hay"));
    let sample = json!({"period":{"end":"2026-12-20"},"tools":[{"domain":"finance","tool":"cash-flow","passed":2,"total":3,"status":"review"}],"proposals":[{}]});
    safe::write_once(&path, &sample.to_string()).unwrap();
    app.local("/eval").unwrap();
    let report = &app.log.last().unwrap().1;
    assert!(
        report.contains("2/3") && report.contains("cash-flow") && report.contains("2026-12-20")
    );
    assert!(app.turn.is_none() && app.context.work.is_none());
}

// Tabla de decisión durante un turno: Ctrl+D cancela y sale; Esc/Ctrl+C
// cancelan y conservan la TUI. Una confirmación pendiente nunca se aprueba al salir.
fn restricciones_cancelacion(
    debe_salir: bool,
    sale: bool,
    cancelado: bool,
    permiso_pendiente: bool,
) -> Vec<&'static str> {
    let mut violaciones = Vec::new();
    if debe_salir != sale {
        violaciones.push("La tecla debe respetar la decisión de salir o continuar");
    }
    if !cancelado {
        violaciones.push("El turno debe quedar cancelado");
    }
    if permiso_pendiente {
        violaciones.push("No debe quedar una confirmación pendiente");
    }
    violaciones
}

#[test]
fn modelo_cancelar_un_turno_y_decidir_si_la_terminal_sale() {
    if restricciones_cancelacion(true, true, true, false) != Vec::<&str>::new()
        || restricciones_cancelacion(false, false, true, false) != Vec::<&str>::new()
        || restricciones_cancelacion(true, false, false, true)
            != vec![
                "La tecla debe respetar la decisión de salir o continuar",
                "El turno debe quedar cancelado",
                "No debe quedar una confirmación pendiente",
            ]
    {
        panic!("Modelo de cancelación inválido");
    }
}

#[test]
fn ctrl_d_cancela_el_turno_y_sale_mientras_escape_y_ctrl_c_permiten_seguir() {
    for (code, modifiers, debe_salir) in [
        (KeyCode::Char('d'), KeyModifiers::CONTROL, true),
        (KeyCode::Char('c'), KeyModifiers::CONTROL, false),
        (KeyCode::Esc, KeyModifiers::NONE, false),
    ] {
        let (_tmp, session) = fixture();
        let mut app = App::new(session);
        app.turn = Some(Turn::start(
            app.session.take().unwrap(),
            "software".into(),
            |_, _, _, cancel| {
                let deadline = Instant::now() + Duration::from_secs(3);
                while !cancel.load(Ordering::Acquire) && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(5));
                }
                anyhow::bail!("Turno cancelado")
            },
        ));
        wait_for(&mut app, |a| a.calls == 1);
        let sale = app.handle(Event::Key(KeyEvent::new(code, modifiers)), 5);
        assert_eq!(
            restricciones_cancelacion(
                debe_salir,
                sale,
                app.turn.as_ref().unwrap().cancel.load(Ordering::Acquire),
                app.permission.is_some(),
            ),
            Vec::<&str>::new(),
        );
        wait_for(&mut app, |a| a.turn.is_none());
        assert!(app.session.is_some());
        assert!(app.log.last().unwrap().1.contains("cancelado"));
    }
}

#[test]
fn ctrl_d_sale_y_rechaza_la_confirmacion_pendiente_durante_el_turno() {
    let (_tmp, mut session) = fixture();
    session.selected = Some(json!(["software"]));
    let mut app = App::new(session);
    app.turn = Some(Turn::start(
        app.session.take().unwrap(),
        "software".into(),
        |_, _, _, _| {
            Ok(
                json!({"action":"tool","tool":"memory-read","domain":"software","input":{}})
                    .to_string(),
            )
        },
    ));
    wait_for(&mut app, |a| a.permission.is_some());
    let cancel = app.turn.as_ref().unwrap().cancel.clone();
    let sale = app.handle(
        Event::Key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL)),
        5,
    );
    assert_eq!(
        restricciones_cancelacion(
            true,
            sale,
            cancel.load(Ordering::Acquire),
            app.permission.is_some(),
        ),
        Vec::<&str>::new(),
    );
    assert!(app.input.text.is_empty());
    wait_for(&mut app, |a| a.turn.is_none());
    assert_eq!(app.calls, 1);
    assert!(app.session.is_some());
}

#[test]
fn permisos_con_argumentos_abre_un_turno_y_la_consulta_sigue_local() {
    let (_tmp, session) = fixture();
    let mut app = App::new(session);
    app.command("/permisos");
    assert!(app.turn.is_none() && app.session.is_some());
    app.command("/permisos write-file");
    assert!(app.turn.is_some() && app.session.is_none());
    wait_for(&mut app, |a| a.turn.is_none());
    assert_eq!(app.calls, 0);
}

#[test]
fn permisos_con_argumentos_no_llama_inferencia() {
    let (_tmp, session) = fixture();
    let mut app = App::new(session);
    app.turn = Some(Turn::start(
        app.session.take().unwrap(),
        "/permisos write-file".into(),
        |_, _, _, _| panic!("Un comando de permisos nunca debe llamar inferencia"),
    ));
    wait_for(&mut app, |a| a.turn.is_none());
    assert_eq!(app.calls, 0);
}

#[test]
fn el_menu_muestra_labels_y_conserva_los_ids_en_los_comandos() {
    let (_tmp, session) = fixture();
    let mut app = App::new(session);
    app.menu(false).unwrap();
    let menu = app.menu.as_ref().unwrap();
    for (label, command) in menu.options.iter().zip(&menu.commands) {
        let id = command.strip_prefix("/model ").unwrap();
        assert_eq!(label, client_label(id));
    }
    assert_eq!(app.view().client, "Foreman Codex");
}
