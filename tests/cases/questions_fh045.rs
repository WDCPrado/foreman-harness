// Modelo manual FH045, tabla sin objetivo numérico:
// host form + CLI form -> reenviar, correlacionar y devolver la decisión exacta;
// host ausente -> no anunciar ni consultar, incluso si el CLI insiste;
// URL -> no convertir el login en formulario; cancelar turno -> nunca accept.
// Observables: initialize del CLI, solicitudes públicas y respuesta privada al CLI.
fn pregunta_fh045_restricciones(
    capacidad: bool,
    caso: &str,
    sid: &str,
    solicitudes: &[Value],
    observado: &Value,
) -> Vec<&'static str> {
    let mut errores = vec![];
    let anunciada = observado["capabilities"].get("elicitation");
    if if capacidad {
        anunciada.and_then(|v| v.get("form")) != Some(&json!({}))
    } else {
        anunciada.is_some()
    } {
        errores.push("Solo el host con formularios habilita elicitation.form en el CLI");
    }
    let formulario =
        capacidad && !matches!(caso, "url" | "sin-capacidad" | "sin-capacidad-forzada");
    if !formulario {
        if !solicitudes.is_empty() {
            errores.push("Sin capacidad o ante login URL no se consulta un formulario al host");
        }
    } else if solicitudes.len() != 1 {
        errores.push("La pregunta del CLI llega una sola vez al host");
    } else {
        let solicitud = &solicitudes[0];
        let p = &solicitud["params"];
        if solicitud["jsonrpc"] != "2.0"
            || solicitud["method"] != "elicitation/create"
            || solicitud.get("id").is_none_or(Value::is_null)
            || solicitud["id"] == "privada-pregunta-fh045"
            || p["sessionId"] != sid
            || p["sessionId"] == observado["privateSession"]
        {
            errores.push("La pregunta usa sesión e identificador externos");
        }
        if p["mode"] != "form"
            || p["message"] != "¿Qué sucursal usamos?"
            || p["toolCallId"] != "herramienta-fh045"
            || p["requestedSchema"]
                != json!({"type":"object","properties":{"sucursal":{"type":"string","enum":["norte","sur"]}},"required":["sucursal"]})
        {
            errores.push("El formulario conserva mensaje, esquema y herramienta");
        }
        if solicitud.to_string().contains("_meta")
            || solicitud.to_string().contains("PRIVADO_PREGUNTA_FH045")
        {
            errores.push("Los metadatos privados del CLI no llegan al host");
        }
    }
    if caso != "sin-capacidad" {
        let respuesta = &observado["reply"];
        if respuesta["id"] != "privada-pregunta-fh045" || respuesta["jsonrpc"] != "2.0" {
            errores.push("La respuesta vuelve al identificador privado de la pregunta");
        }
        if formulario && caso != "cancelar" {
            let esperada = match caso {
                "accept" => json!({"action":"accept","content":{"sucursal":"sur"}}),
                "decline" => json!({"action":"decline"}),
                "cancel" => json!({"action":"cancel"}),
                _ => panic!("Caso FH045 desconocido"),
            };
            if respuesta["result"] != esperada || respuesta.get("error").is_some() {
                errores.push("La decisión del host vuelve intacta al CLI");
            }
        } else if respuesta["result"]["action"] == "accept" {
            errores.push("Cancelar o carecer de formulario nunca autoriza al CLI");
        }
    }
    errores
}

#[test]
fn fh045_pregunta_modelo_manual_de_formularios_y_cancelacion() {
    let observado = json!({"capabilities":{"elicitation":{"form":{}}},"privateSession":"privada-0",
        "reply":{"jsonrpc":"2.0","id":"privada-pregunta-fh045","result":{"action":"accept","content":{"sucursal":"sur"}}}});
    let solicitud = json!({"jsonrpc":"2.0","id":"externa-31","method":"elicitation/create","params":{
        "sessionId":"chat-externo","mode":"form","message":"¿Qué sucursal usamos?","toolCallId":"herramienta-fh045",
        "requestedSchema":{"type":"object","properties":{"sucursal":{"type":"string","enum":["norte","sur"]}},"required":["sucursal"]}}});
    if pregunta_fh045_restricciones(
        true,
        "accept",
        "chat-externo",
        std::slice::from_ref(&solicitud),
        &observado,
    ) != Vec::<&str>::new()
    {
        panic!("Preparación inválida: formulario resuelto a mano");
    }
    let mut privada = solicitud.clone();
    privada["params"]["_meta"] = json!({"token":"PRIVADO_PREGUNTA_FH045"});
    if pregunta_fh045_restricciones(true, "accept", "chat-externo", &[privada], &observado)
        != vec!["Los metadatos privados del CLI no llegan al host"]
    {
        panic!("Preparación inválida: no se detectan metadatos privados");
    }
    for accion in ["decline", "cancel"] {
        let mut decision = observado.clone();
        decision["reply"]["result"] = json!({"action":accion});
        if pregunta_fh045_restricciones(
            true,
            accion,
            "chat-externo",
            std::slice::from_ref(&solicitud),
            &decision,
        ) != Vec::<&str>::new()
        {
            panic!("Preparación inválida: decisión manual {accion}");
        }
    }
    if pregunta_fh045_restricciones(true, "cancelar", "chat-externo", &[solicitud], &observado)
        != vec!["Cancelar o carecer de formulario nunca autoriza al CLI"]
    {
        panic!("Preparación inválida: cancelar no puede aceptar");
    }
    let sin_capacidad = json!({"capabilities":{}});
    if pregunta_fh045_restricciones(false, "sin-capacidad", "chat-externo", &[], &sin_capacidad)
        != Vec::<&str>::new()
    {
        panic!("Preparación inválida: host sin formularios");
    }
    let url = json!({"capabilities":{"elicitation":{"form":{}}},"reply":{
        "jsonrpc":"2.0","id":"privada-pregunta-fh045","error":{"code":-32601}}});
    if pregunta_fh045_restricciones(true, "url", "chat-externo", &[], &url) != Vec::<&str>::new() {
        panic!("Preparación inválida: URL rechazada como formulario");
    }
}

fn pregunta_fh045_ejecutar(cliente: (&str, &str), caso: &str, capacidad: bool) {
    let capacidades = if capacidad {
        json!({"elicitation":{"form":{}}})
    } else {
        json!({})
    };
    let mut acp = Acp::iniciar_capacidades_fh045(&[], &[CODEX, CLAUDE], false, capacidades);
    let sid = acp.sesion("codex");
    if cliente == CLAUDE {
        seleccionar(&mut acp, &sid, "session/set_model", "claude");
    }
    acp.id += 1;
    let turno = acp.id;
    acp.enviar(json!({"jsonrpc":"2.0","id":turno,"method":"session/prompt",
            "params":{"sessionId":sid,"prompt":texto(&format!("FH045-PREGUNTA {caso}"))}}));
    let limite = Instant::now() + Duration::from_secs(8);
    let mut solicitudes = vec![];
    let resultado = loop {
        let evento = acp.siguiente(limite);
        if evento.get("method").is_some() && evento.get("id").is_some() {
            solicitudes.push(evento.clone());
            if caso == "cancelar" {
                acp.enviar(
                    json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":sid}}),
                );
            }
            // La respuesta tardía accept tras cancelar tampoco concede autorización.
            let decision = match caso {
                "decline" => json!({"action":"decline"}),
                "cancel" => json!({"action":"cancel"}),
                _ => json!({"action":"accept","content":{"sucursal":"sur"}}),
            };
            acp.enviar(json!({"jsonrpc":"2.0","id":evento["id"],"result":decision}));
        } else if evento["id"] == turno {
            break evento;
        }
    };
    let observado: Value = serde_json::from_str(
        &fs::read_to_string(acp.casa.path().join("pregunta-fh045.json"))
            .expect("La fixture debe observar el intercambio del CLI"),
    )
    .unwrap();
    assert_eq!(
        pregunta_fh045_restricciones(capacidad, caso, &sid, &solicitudes, &observado),
        Vec::<&str>::new(),
        "{} {caso}: {resultado}, host={solicitudes:?}, CLI={observado}",
        cliente.1
    );
    assert_eq!(
        resultado["result"]["stopReason"],
        if caso == "cancelar" {
            "cancelled"
        } else {
            "end_turn"
        }
    );
}

macro_rules! pregunta_fh045_clientes {
    ($codex:ident, $claude:ident, $caso:literal, $capacidad:literal) => {
        #[test]
        fn $codex() {
            pregunta_fh045_ejecutar(CODEX, $caso, $capacidad);
        }
        #[test]
        fn $claude() {
            pregunta_fh045_ejecutar(CLAUDE, $caso, $capacidad);
        }
    };
}
pregunta_fh045_clientes!(
    fh045_pregunta_codex_aceptar_reenvia_formulario_publico_y_contenido,
    fh045_pregunta_claude_aceptar_reenvia_formulario_publico_y_contenido,
    "accept",
    true
);
pregunta_fh045_clientes!(
    fh045_pregunta_codex_declinar_devuelve_la_decision,
    fh045_pregunta_claude_declinar_devuelve_la_decision,
    "decline",
    true
);
pregunta_fh045_clientes!(
    fh045_pregunta_codex_cancelar_formulario_devuelve_cancel,
    fh045_pregunta_claude_cancelar_formulario_devuelve_cancel,
    "cancel",
    true
);
pregunta_fh045_clientes!(
    fh045_pregunta_codex_cancelar_turno_no_acepta_respuesta_tardia,
    fh045_pregunta_claude_cancelar_turno_no_acepta_respuesta_tardia,
    "cancelar",
    true
);
pregunta_fh045_clientes!(
    fh045_pregunta_codex_sin_capacidad_no_se_anuncia,
    fh045_pregunta_claude_sin_capacidad_no_se_anuncia,
    "sin-capacidad",
    false
);
pregunta_fh045_clientes!(
    fh045_pregunta_codex_sin_capacidad_no_consulta_aunque_cli_insista,
    fh045_pregunta_claude_sin_capacidad_no_consulta_aunque_cli_insista,
    "sin-capacidad-forzada",
    false
);
pregunta_fh045_clientes!(
    fh045_pregunta_codex_url_de_login_no_pasa_como_formulario,
    fh045_pregunta_claude_url_de_login_no_pasa_como_formulario,
    "url",
    true
);
