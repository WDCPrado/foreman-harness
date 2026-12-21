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
