// FH043 · Tabla de decisión (sin objetivo numérico):
// high/medium/default antes del turno -> selección aceptada sin CLI;
// default tras high -> restaura medium en el mismo proceso;
// nivel incompatible -> error y selección intacta;
// otro chat -> estado propio; cambio de nivel -> mismo proceso y contexto;
// rechazo del adaptador -> el prompt pendiente no se envía a un nivel distinto.
fn fh043_restricciones(aceptado: bool, nivel: Option<&str>, salida: &Value) -> Vec<&'static str> {
    let mut errores = vec![];
    if salida.get("result").is_some() != aceptado || salida.get("error").is_some() == aceptado {
        errores.push("La selección respeta los niveles admitidos");
    }
    if let Some(nivel) = nivel {
        let opcion = salida["result"]["configOptions"]
            .as_array()
            .and_then(|opciones| opciones.iter().find(|o| o["id"] == "reasoning_effort"));
        if opcion.is_none_or(|o| o["currentValue"] != nivel) {
            errores.push("La respuesta confirma el esfuerzo elegido");
        }
    }
    errores
}

#[test]
fn fh043_modelo_manual_de_seleccion_de_esfuerzo() {
    let valido =
        json!({"result":{"configOptions":[{"id":"reasoning_effort","currentValue":"high"}]}});
    if fh043_restricciones(true, Some("high"), &valido) != Vec::<&str>::new() {
        panic!("Preparación inválida: selección manual high");
    }
    if fh043_restricciones(false, None, &json!({"error":{"code":-32602}})) != Vec::<&str>::new() {
        panic!("Preparación inválida: rechazo manual");
    }
    if fh043_restricciones(true, Some("medium"), &valido)
        != vec!["La respuesta confirma el esfuerzo elegido"]
    {
        panic!("El modelo debe detectar un esfuerzo diferente");
    }
    if fh043_restricciones(false, None, &valido)
        != vec!["La selección respeta los niveles admitidos"]
    {
        panic!("El modelo debe detectar una aceptación indebida");
    }
}

fn fh043_fixture() -> Acp {
    let acp = Acp::iniciar(&[], &[CODEX, CLAUDE]);
    let home = acp.casa.path();
    archivo(&home.join(".fh043"), "fixture", 0o600);
    archivo(
        &home.join(".codex/models_cache.json"),
        &json!({"models":[{"slug":"gpt-6.3-astra","visibility":"list",
            "supported_reasoning_levels":[{"effort":"medium"},{"effort":"high"}]}]})
        .to_string(),
        0o600,
    );
    let cache = home.join(".claude/cache/model-catalog");
    fs::create_dir_all(&cache).unwrap();
    fs::set_permissions(
        home.join(".claude/cache"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
    archivo(
        &cache.join("fixture-cc.json"),
        &json!({"catalog":{"config":{"models":[{"id":"claude-opus-5-6","section":"main",
            "thinking":{"type":"effort","effort_options":[{"id":"medium"},{"id":"high"}]}}],
            "provider_alias_targets":{"opus":{"default":"claude-opus-5-6"}}}}})
        .to_string(),
        0o600,
    );
    acp
}

fn fh043_sesion(acp: &mut Acp, cliente: &str) -> (String, Value) {
    let (respuesta, _) = acp.pedir(
        "session/new",
        json!({"cwd":acp.casa.path().join("repo"),"mcpServers":[]}),
    );
    let sid = respuesta["result"]["sessionId"]
        .as_str()
        .expect("Sesión creada")
        .to_owned();
    if cliente == "codex" {
        (sid, respuesta)
    } else {
        let (respuesta, _) = pedir_seleccion(
            acp,
            &sid,
            "session/set_config_option",
            "claude:claude-opus-5-6",
        );
        assert!(respuesta.get("result").is_some(), "{respuesta}");
        (sid, respuesta)
    }
}

fn fh043_elegir(acp: &mut Acp, sid: &str, nivel: &str) -> Value {
    acp.pedir(
        "session/set_config_option",
        json!({"sessionId":sid,
        "configId":"reasoning_effort","value":nivel}),
    )
    .0
}

fn fh043_aceptar(acp: &mut Acp, sid: &str, nivel: &str) -> Value {
    let res = fh043_elegir(acp, sid, nivel);
    assert_eq!(
        fh043_restricciones(true, Some(nivel), &res),
        Vec::<&str>::new(),
        "{res}"
    );
    res
}

fn fh043_observar(acp: &mut Acp, sid: &str, mensaje: &str) -> Value {
    let (res, avisos) = acp.prompt(sid, texto(mensaje));
    assert_eq!(res["result"]["stopReason"], "end_turn", "{res} {avisos:?}");
    avisos
        .iter()
        .find_map(|a| {
            let update = &a["params"]["update"];
            (a["params"]["sessionId"] == sid && update.get("fh043").is_some())
                .then(|| update["fh043"].clone())
        })
        .expect("El adaptador debe informar el esfuerzo que recibió antes del prompt")
}

fn fh043_anuncia_y_selecciona_antes_del_primer_turno(cliente: &str) {
    let mut acp = fh043_fixture();
    let (sid, nueva) = fh043_sesion(&mut acp, cliente);
    let opciones = nueva["result"]["configOptions"]
        .as_array()
        .expect("configOptions");
    let modelo = opciones
        .iter()
        .position(|o| o["id"] == "model")
        .expect("Modelo");
    let posicion = opciones
        .iter()
        .position(|o| o["id"] == "reasoning_effort")
        .expect("Debe anunciar reasoning_effort desde las cachés antes de lanzar el CLI");
    assert!(posicion > modelo, "Esfuerzo después de modelo: {nueva}");
    let esfuerzo = &opciones[posicion];
    assert_eq!(esfuerzo["category"], "thought_level");
    assert_eq!(esfuerzo["type"], "select");
    let valores: Vec<_> = esfuerzo["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["value"].clone())
        .collect();
    assert_eq!(valores.len(), 3);
    assert!(valores.contains(&json!("medium")) && valores.contains(&json!("high")));
    assert!(valores.contains(&json!("default")));
    // No se exige un currentValue inicial: solo el seleccionado explícitamente.
    assert!(
        !acp.leyo_adaptador(),
        "Anunciar opciones no ejecuta adaptadores"
    );
    fh043_aceptar(&mut acp, &sid, "high");
    assert!(
        !acp.leyo_adaptador(),
        "Elegir antes del primer turno no ejecuta CLI"
    );
    let uso = fh043_observar(&mut acp, &sid, "Primer turno FH043");
    assert_eq!(uso["effort"], "high", "{uso}");
    assert_eq!(
        uso["cambios"].as_array().unwrap().last(),
        Some(&json!("high"))
    );
    assert_eq!(uso["turno"], 1);
}

fn fh043_incompatible_no_cambia_seleccion(cliente: &str) {
    let mut acp = fh043_fixture();
    let (sid, _) = fh043_sesion(&mut acp, cliente);
    let antes = fh043_aceptar(&mut acp, &sid, "high");
    for nivel in ["incompatible", ""] {
        let res = fh043_elegir(&mut acp, &sid, nivel);
        assert_eq!(
            fh043_restricciones(false, None, &res),
            Vec::<&str>::new(),
            "{res}"
        );
    }
    let despues = fh043_aceptar(&mut acp, &sid, "high");
    assert_eq!(
        despues["result"]["configOptions"],
        antes["result"]["configOptions"]
    );
    assert!(!acp.leyo_adaptador());
    let uso = fh043_observar(&mut acp, &sid, "Tras rechazo FH043");
    assert_eq!(uso["effort"], "high");
}

fn fh043_cambiar_a_medium_conserva_proceso_y_contexto(cliente: &str) {
    let mut acp = fh043_fixture();
    let (sid, _) = fh043_sesion(&mut acp, cliente);
    fh043_aceptar(&mut acp, &sid, "high");
    let primero = fh043_observar(&mut acp, &sid, "CONTEXTO_FH043");
    assert_eq!(primero["effort"], "high");
    fh043_aceptar(&mut acp, &sid, "medium");
    let segundo = fh043_observar(&mut acp, &sid, "Continuar FH043");
    assert_eq!(segundo["effort"], "medium");
    assert_eq!(
        segundo["pid"], primero["pid"],
        "Cambiar esfuerzo conserva el proceso"
    );
    assert_eq!(segundo["session"], primero["session"]);
    assert_eq!(segundo["turno"], 2);
    assert_eq!(
        segundo["prompts"],
        json!([texto("CONTEXTO_FH043"), texto("Continuar FH043")])
    );
}

fn fh043_chats_conservan_esfuerzos_independientes(cliente: &str) {
    let mut acp = fh043_fixture();
    let (a, _) = fh043_sesion(&mut acp, cliente);
    let (b, _) = fh043_sesion(&mut acp, cliente);
    fh043_aceptar(&mut acp, &a, "high");
    fh043_aceptar(&mut acp, &b, "medium");
    let primero_a = fh043_observar(&mut acp, &a, "PRIVADO_A_FH043");
    let primero_b = fh043_observar(&mut acp, &b, "PRIVADO_B_FH043");
    assert_eq!(primero_a["effort"], "high");
    assert_eq!(primero_b["effort"], "medium");
    assert_eq!(primero_a["prompts"], json!([texto("PRIVADO_A_FH043")]));
    assert_eq!(primero_b["prompts"], json!([texto("PRIVADO_B_FH043")]));
    fh043_aceptar(&mut acp, &a, "medium");
    let segundo_b = fh043_observar(&mut acp, &b, "Continuar B FH043");
    assert_eq!(segundo_b["effort"], "medium");
    assert_eq!(segundo_b["pid"], primero_b["pid"]);
    assert_eq!(segundo_b["turno"], 2);
    fh043_aceptar(&mut acp, &b, "high");
    let segundo_a = fh043_observar(&mut acp, &a, "Continuar A FH043");
    assert_eq!(segundo_a["effort"], "medium");
    assert_eq!(segundo_a["pid"], primero_a["pid"]);
    assert_eq!(
        segundo_a["prompts"],
        json!([texto("PRIVADO_A_FH043"), texto("Continuar A FH043")])
    );
}

fn fh043_rechazo_del_adaptador_no_envia_prompt_con_otro_nivel(cliente: &str) {
    let mut acp = fh043_fixture();
    let (sid, _) = fh043_sesion(&mut acp, cliente);
    fh043_aceptar(&mut acp, &sid, "high");
    let rechazo = acp.casa.path().join(".fh043-rechazar");
    archivo(&rechazo, "rechazar", 0o600);
    let (res, avisos) = acp.prompt(&sid, texto("NO_ENVIAR_FH043"));
    assert!(
        res.get("error").is_some(),
        "No confirmar turno con esfuerzo equivocado: {res}"
    );
    assert!(
        avisos
            .iter()
            .all(|a| a["params"]["update"].get("fh043").is_none()),
        "{avisos:?}"
    );
    fs::remove_file(rechazo).unwrap();
    fh043_aceptar(&mut acp, &sid, "high");
    let uso = fh043_observar(&mut acp, &sid, "Recuperar FH043");
    assert_eq!(uso["effort"], "high");
    assert_eq!(
        uso["turno"], 1,
        "El turno rechazado nunca llegó al adaptador"
    );
    assert_eq!(uso["prompts"], json!([texto("Recuperar FH043")]));
}

macro_rules! fh043_clientes {
    ($caso:ident, $codex:ident, $claude:ident) => {
        #[test]
        fn $codex() {
            $caso("codex");
        }
        #[test]
        fn $claude() {
            $caso("claude");
        }
    };
}
fh043_clientes!(
    fh043_anuncia_y_selecciona_antes_del_primer_turno,
    fh043_codex_anuncia_y_selecciona_antes_del_primer_turno,
    fh043_claude_anuncia_y_selecciona_antes_del_primer_turno
);
fh043_clientes!(
    fh043_incompatible_no_cambia_seleccion,
    fh043_codex_incompatible_no_cambia_seleccion,
    fh043_claude_incompatible_no_cambia_seleccion
);
fh043_clientes!(
    fh043_cambiar_a_medium_conserva_proceso_y_contexto,
    fh043_codex_cambiar_a_medium_conserva_proceso_y_contexto,
    fh043_claude_cambiar_a_medium_conserva_proceso_y_contexto
);
fh043_clientes!(
    fh043_chats_conservan_esfuerzos_independientes,
    fh043_codex_chats_conservan_esfuerzos_independientes,
    fh043_claude_chats_conservan_esfuerzos_independientes
);
fh043_clientes!(
    fh043_rechazo_del_adaptador_no_envia_prompt_con_otro_nivel,
    fh043_codex_rechazo_del_adaptador_no_envia_prompt_con_otro_nivel,
    fh043_claude_rechazo_del_adaptador_no_envia_prompt_con_otro_nivel
);

fn fh043_volver_al_default_restaura_medium_sin_perder_contexto(cliente: &str) {
    let mut acp = fh043_fixture();
    let (sid, _) = fh043_sesion(&mut acp, cliente);
    fh043_aceptar(&mut acp, &sid, "high");
    let primero = fh043_observar(&mut acp, &sid, "CONTEXTO_DEFAULT_FH043");
    assert_eq!(primero["effort"], "high");
    fh043_aceptar(&mut acp, &sid, "default");
    let segundo = fh043_observar(&mut acp, &sid, "Continuar con default FH043");
    assert_eq!(
        segundo["effort"], "medium",
        "Default restaura el valor del CLI"
    );
    assert_eq!(segundo["pid"], primero["pid"]);
    assert_eq!(segundo["session"], primero["session"]);
    assert_eq!(segundo["turno"], 2);
    assert_eq!(
        segundo["prompts"],
        json!([
            texto("CONTEXTO_DEFAULT_FH043"),
            texto("Continuar con default FH043")
        ])
    );
}
fh043_clientes!(
    fh043_volver_al_default_restaura_medium_sin_perder_contexto,
    fh043_codex_volver_al_default_restaura_medium_sin_perder_contexto,
    fh043_claude_volver_al_default_restaura_medium_sin_perder_contexto
);

#[test]
fn fh043_rechazar_un_cambio_no_reinicia_la_conversacion_en_curso() {
    for cli in ["claude", "codex"] {
        let mut acp = fh043_fixture();
        let (sid, _) = fh043_sesion(&mut acp, cli);
        let first = fh043_observar(&mut acp, &sid, "Uno");
        let flag = acp.casa.path().join(".fh043-rechazar");
        archivo(&flag, "rechazar", 0o600);
        fh043_aceptar(&mut acp, &sid, "high");
        assert!(acp.prompt(&sid, texto("No enviar")).0["error"].is_object());
        fs::remove_file(flag).unwrap();
        let next = fh043_observar(&mut acp, &sid, "Dos");
        assert_eq!(first["pid"], next["pid"]);
        assert_eq!(next["prompts"], json!([texto("Uno"), texto("Dos")]));
    }
}

#[test]
fn fh043_el_esfuerzo_solicitado_se_revalida_si_el_cliente_anuncia_un_cambio() {
    for cli in ["claude", "codex"] {
        let mut acp = fh043_fixture();
        let (sid, _) = fh043_sesion(&mut acp, cli);
        acp.local(&sid, "/esfuerzo high", "pendiente");
        let first = fh043_observar(&mut acp, &sid, "Bajar al terminar");
        assert_eq!(first["effort"], "high");
        acp.local(&sid, "/status", "pendiente");
        let next = fh043_observar(&mut acp, &sid, "Siguiente");
        assert_eq!(next["effort"], "high");
        assert_eq!(next["pid"], first["pid"]);
        acp.local(&sid, "/esfuerzo", "Esfuerzo · high");
    }
}

#[test]
fn fh043_status_muestra_uso_del_cliente_activo_y_lo_limpia_al_cambiar() {
    for (origen, destino) in [("codex", "claude"), ("claude", "codex")] {
        let mut acp = Acp::iniciar(&[], &[CODEX, CLAUDE]);
        let sid = acp.sesion("codex");
        if origen != "codex" {
            seleccionar(&mut acp, &sid, "session/set_model", origen);
        }
        let (_, inicial) = acp.prompt(&sid, texto("/status"));
        assert!(!json!(inicial).to_string().contains("tokens"));
        acp.prompt(&sid, texto("Hola"));
        acp.local(&sid, "/status", "17 de 128 tokens (13.3 %)");
        seleccionar(&mut acp, &sid, "session/set_model", destino);
        let (_, nuevo) = acp.prompt(&sid, texto("/status"));
        assert!(!json!(nuevo).to_string().contains("17 de 128 tokens"));
    }
}

#[test]
fn fh043_panel_disponible_en_ambos_clientes_y_rechazar_no_envia_credenciales() {
    for client in ["codex", "claude"] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = servidor_preview(&listener);
        let mut acp = Acp::iniciar_fixture(&[], &[CODEX, CLAUDE], true);
        fs::create_dir_all(acp.casa.path().join(".claude/agents")).unwrap();
        let sid = acp.sesion_con_servidores("codex", json!([server]));
        if client == "claude" {
            seleccionar(&mut acp, &sid, "session/set_model", client);
        }
        assert!(catalogo_preview(&mut acp, &sid, &server)
            .iter()
            .any(|t| t["name"] == "agents_open"));
        acp.id += 1;
        let request = solicitud_preview("agents_open", json!({}));
        acp.enviar(
            json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt",
            "params":{"sessionId":sid,"prompt":bloques_preview(request)}}),
        );
        let permiso = acp.siguiente(Instant::now() + Duration::from_secs(6));
        assert_eq!(permiso["method"], "session/request_permission", "{permiso}");
        assert!(permiso.to_string().contains("Agentes de Foreman"));
        fh038_decidir(&mut acp, &permiso, false);
        let (res, avisos) = terminar_preview(&acp, vec![permiso]);
        sin_conexion_preview(&listener);
        sin_privados_preview(&json!([res, avisos]), &server);
        assert!(!json!(avisos).to_string().contains("127.0.0.1"));
        acp.local(&sid, "/permisos quitar todo", "desactivadas");
        assert!(!catalogo_preview(&mut acp, &sid, &server)
            .iter()
            .any(|t| t["name"] == "agents_open"));
    }
}
