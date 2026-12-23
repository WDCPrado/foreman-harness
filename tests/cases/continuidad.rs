//! El chat de Linear sigue funcionando si el proceso se reinicia, llega una imagen
//! o falla el proveedor, y muestra cada acción del CLI una sola vez.
use super::*;

const ENLACE: &str = "https://uploads.linear.app/a/b/c?signature=PRIVADO.FICTICIO.X";
const PIXEL: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

// Tabla de decisión al volver a un chat:
// mismo chat, carpeta y permisos → continúa el historial del CLI, sin aviso;
// CLI sin esa conversación o permisos distintos → historial nuevo y aviso.
fn restricciones_regreso(
    continua: bool,
    anteriores: usize,
    turno: usize,
    aviso: bool,
) -> Vec<&'static str> {
    let mut fallos = vec![];
    if turno != if continua { anteriores + 1 } else { 1 } {
        fallos.push("El turno corresponde al historial que tiene el CLI");
    }
    if aviso == continua {
        fallos.push("Se avisa solo cuando se perdió el historial");
    }
    fallos
}

#[test]
fn modelo_del_regreso_distingue_continuar_de_empezar() {
    assert_eq!(restricciones_regreso(true, 2, 3, false), Vec::<&str>::new());
    assert_eq!(restricciones_regreso(false, 2, 1, true), Vec::<&str>::new());
    assert_eq!(
        restricciones_regreso(true, 2, 1, true),
        [
            "El turno corresponde al historial que tiene el CLI",
            "Se avisa solo cuando se perdió el historial"
        ]
    );
}

fn guardar_conversaciones(acp: &Acp) {
    archivo(&acp.casa.path().join(".conversaciones"), "{}", 0o600);
}

fn retomar(acp: &mut Acp, sid: &str) -> Value {
    let cwd = acp.casa.path().join("repo");
    let (res, _) = acp.pedir(
        "session/resume",
        json!({"sessionId":sid,"cwd":cwd,"mcpServers":[]}),
    );
    if res["result"].is_object() {
        let aviso = acp.siguiente(Instant::now() + Duration::from_secs(5));
        assert_eq!(
            aviso["params"]["update"]["sessionUpdate"],
            "available_commands_update"
        );
    }
    res
}

fn mensaje(acp: &mut Acp, sid: &str, contenido: &str) -> (usize, bool) {
    let (res, avisos) = acp.prompt(sid, texto(contenido));
    assert_eq!(res["result"]["stopReason"], "end_turn", "{res} {avisos:?}");
    let respuesta = avisos
        .iter()
        .filter_map(|v| v["params"]["update"]["content"]["text"].as_str())
        .collect::<String>();
    let turno = respuesta
        .split_once(" · ")
        .and_then(|(_, s)| s.split('.').next()?.parse().ok())
        .expect("Falta el número de turno");
    (turno, respuesta.contains("No pude retomar"))
}

#[test]
fn linear_retoma_el_chat_y_su_historial_despues_de_reiniciar_el_proceso() {
    for cliente in ["codex", "claude"] {
        let mut acp = Acp::iniciar(&[], &[CODEX, CLAUDE]);
        guardar_conversaciones(&acp);
        assert!(
            acp.inicializacion["result"]["agentCapabilities"]["sessionCapabilities"]["resume"]
                .is_object()
        );
        let sid = acp.sesion("codex");
        if cliente == "claude" {
            acp.pedir(
                "session/set_config_option",
                json!({"sessionId":sid,"configId":"model","value":"claude:opus"}),
            );
        }
        mensaje(&mut acp, &sid, "Primero");
        mensaje(&mut acp, &sid, "Segundo");
        acp.reiniciar();
        let res = retomar(&mut acp, &sid);
        assert_eq!(modelo_actual(&res["result"]), id_actual(cliente), "{res}");
        let (turno, aviso) = mensaje(&mut acp, &sid, "Tercero");
        assert_eq!(
            restricciones_regreso(true, 2, turno, aviso),
            Vec::<&str>::new()
        );
        // El registro contiene identificadores, no la conversación.
        let guardado = fs::read_to_string(
            acp.casa
                .path()
                .join("data/chats")
                .join(format!("{sid}.json")),
        )
        .unwrap();
        assert!(!guardado.contains("Primero") && !guardado.contains("Respuesta libre"));
    }
}

#[test]
fn la_terminal_retoma_el_chat_con_su_modelo_y_no_con_el_inicial() {
    let mut acp = Acp::iniciar(&["--terminal", "codex", "--models-only"], &[CODEX, CLAUDE]);
    guardar_conversaciones(&acp);
    let cwd = acp.casa.path().join("repo");
    let (res, _) = acp.pedir("session/new", json!({"cwd":cwd,"mcpServers":[]}));
    let sid = res["result"]["sessionId"].as_str().unwrap().to_owned();
    acp.pedir(
        "session/set_config_option",
        json!({"sessionId":sid,"configId":"model","value":"claude:opus"}),
    );
    acp.prompt(&sid, texto("Primero"));
    acp.reiniciar();
    let res = retomar(&mut acp, &sid);
    assert_eq!(modelo_actual(&res["result"]), id_actual("claude"), "{res}");
    let (turno, aviso) = mensaje(&mut acp, &sid, "Segundo");
    assert_eq!(
        restricciones_regreso(true, 1, turno, aviso),
        Vec::<&str>::new()
    );
}

#[test]
fn si_el_cli_se_cierra_a_mitad_del_turno_el_siguiente_mensaje_continua() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    guardar_conversaciones(&acp);
    let sid = acp.sesion("codex");
    mensaje(&mut acp, &sid, "Primero");
    let (res, _) = acp.prompt(&sid, texto("Cerrar el proceso"));
    assert!(res["error"].is_object(), "{res}");
    let (turno, aviso) = mensaje(&mut acp, &sid, "Tercero");
    assert_eq!(
        restricciones_regreso(true, 2, turno, aviso),
        Vec::<&str>::new()
    );
}

#[test]
fn sin_conversacion_en_el_cli_o_con_otros_permisos_empieza_otra_y_avisa() {
    for caso in ["perdida", "permisos"] {
        let mut acp = Acp::iniciar(&[], &[CODEX]);
        guardar_conversaciones(&acp);
        let sid = acp.sesion("codex");
        mensaje(&mut acp, &sid, "Primero");
        acp.reiniciar();
        if caso == "perdida" {
            guardar_conversaciones(&acp);
        } else {
            archivo(
                &acp.casa.path().join("data/permissions.json"),
                r#"{"mode":"full"}"#,
                0o600,
            );
        }
        assert!(retomar(&mut acp, &sid)["result"].is_object());
        let (turno, aviso) = mensaje(&mut acp, &sid, "Segundo");
        assert_eq!(
            restricciones_regreso(false, 1, turno, aviso),
            Vec::<&str>::new(),
            "{caso}"
        );
    }
}

#[test]
fn un_permiso_retirado_sigue_retirado_al_retomar_el_chat() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    guardar_conversaciones(&acp);
    let sid = acp.sesion("codex");
    acp.local(&sid, "/permisos quitar todo", "");
    let (_, antes) = acp.prompt(&sid, texto("/permisos"));
    acp.reiniciar();
    retomar(&mut acp, &sid);
    let (_, despues) = acp.prompt(&sid, texto("/permisos"));
    assert_eq!(antes, despues);
    acp.id += 1;
    let bloques = texto(&format!("Lee [bug.csv]({ENLACE})"));
    let (res, _) = acp.prompt(&sid, bloques);
    assert!(
        res["error"].is_object(),
        "No debe volver a pedir la descarga: {res}"
    );
}

#[test]
fn un_chat_ajeno_inventado_o_de_otra_carpeta_no_se_retoma() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    let sid = acp.sesion("codex");
    mensaje(&mut acp, &sid, "Primero");
    acp.reiniciar();
    for id in ["0".repeat(32), "../profile".into(), String::new()] {
        assert_eq!(retomar(&mut acp, &id)["error"]["code"], -32002, "{id}");
    }
    let otra = acp.casa.path().join("data");
    let (res, _) = acp.pedir(
        "session/resume",
        json!({"sessionId":sid,"cwd":otra,"mcpServers":[]}),
    );
    assert_eq!(res["error"]["code"], -32002, "{res}");
}

#[test]
fn una_imagen_que_linear_ya_entrego_no_pide_permiso_ni_se_descarga_otra_vez() {
    for nombre in ["![captura]", "![image.png]", "[foto.JPG]"] {
        let mut acp = Acp::iniciar(&[], &[CODEX]);
        let sid = acp.sesion("codex");
        let bloques = json!([
            {"type":"text","text":format!("Mira {nombre}({ENLACE}) y dime")},
            {"type":"image","mimeType":"image/png","data":PIXEL}
        ]);
        let (res, avisos) = acp.prompt(&sid, bloques);
        assert_eq!(res["result"]["stopReason"], "end_turn", "{res}");
        let texto = json!(avisos).to_string();
        assert!(texto.contains(PIXEL) && texto.contains("foreman://image"));
        assert!(!texto.contains("PRIVADO"), "{texto}");
    }
}

#[test]
fn una_imagen_que_linear_no_pudo_entregar_pide_permiso() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    let sid = acp.sesion("codex");
    acp.id += 1;
    let otra = ENLACE.replace("/c?", "/d?");
    let bloques = json!([
        {"type":"text","text":format!("![a]({ENLACE}) ![b]({otra})")},
        {"type":"image","mimeType":"image/png","data":PIXEL}
    ]);
    acp.enviar(json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt","params":{"sessionId":sid,"prompt":bloques}}));
    let permiso = acp.siguiente(Instant::now() + Duration::from_secs(5));
    assert_eq!(permiso["method"], "session/request_permission", "{permiso}");
}

#[test]
fn un_comando_anunciado_en_dos_pasos_aparece_una_vez_con_su_detalle() {
    let mut acp = Acp::iniciar(&[], &[CLAUDE, CODEX]);
    let sid = acp.sesion("codex");
    let (_, avisos) = acp.prompt(&sid, texto("Comando en dos pasos"));
    let esperados = [
        json!({"sessionUpdate":"tool_call","toolCallId":"c1","name":"Bash","kind":"execute","title":"ls -la","status":"pending","rawInput":{"command":"ls -la"}}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"c1","status":"completed"}),
        json!({"sessionUpdate":"tool_call","toolCallId":"c2","name":"SinArgumentos","kind":"other","title":"Tareas","status":"completed","rawInput":{}}),
    ];
    assert_eq!(
        restricciones_turno(&sid, &esperados, &avisos),
        Vec::<&str>::new(),
        "{avisos:?}"
    );
}

#[test]
fn linear_recibe_la_causa_del_fallo_salvo_que_incluya_una_credencial() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    let sid = acp.sesion("codex");
    for (falla, codigo, visible, oculto) in [
        (
            json!({"code":-32603,"message":"Internal error","data":{"details":"usage limit reached"}}),
            -32603,
            "usage limit reached",
            "PRIVADO",
        ),
        (
            json!({"code":-32000,"message":"Authentication required"}),
            -32000,
            "Authentication required",
            "PRIVADO",
        ),
        (
            json!({"code":-32603,"message":"Rejected Bearer PRIVADO"}),
            -32603,
            "codex",
            "PRIVADO",
        ),
    ] {
        let (res, avisos) = acp.prompt(&sid, texto(&format!("Fallar con {falla}")));
        assert_eq!(res["error"]["code"], codigo, "{res}");
        assert!(
            res["error"]["message"].as_str().unwrap().contains(visible),
            "{res}"
        );
        assert!(!json!([res, avisos])
            .to_string()
            .contains(&format!("Bearer {oculto}")));
    }
}

#[test]
fn linear_ofrece_los_comandos_del_cli_junto_a_los_de_foreman_sin_repetirlos() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    let sid = acp.sesion("codex");
    let (_, avisos) = acp.prompt(&sid, texto("Publicar comandos"));
    let nombres: Vec<_> = avisos[0]["params"]["update"]["availableCommands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert!(nombres.contains(&"compact") && nombres.contains(&"permisos"));
    assert_eq!(nombres.iter().filter(|n| **n == "status").count(), 1);
}

#[test]
fn linear_ve_al_subagente_tambien_cuando_termina_despues_del_turno() {
    let mut acp = Acp::iniciar_capacidades_fh045(&[], &[CODEX], false, json!({"subagents":{}}));
    let sid = acp.sesion("codex");
    let (res, mut avisos) = acp.prompt(&sid, texto("Subagente en segundo plano"));
    assert_eq!(res["result"]["stopReason"], "end_turn", "{res}");
    let limite = Instant::now() + Duration::from_secs(5);
    avisos.push(acp.siguiente(limite));
    avisos.push(acp.siguiente(limite));
    let recibido: Vec<_> = avisos
        .iter()
        .map(|v| json!([v["params"]["sessionId"], v["params"]["update"]]))
        .collect();
    assert_eq!(
        recibido,
        [
            json!([sid, {"sessionUpdate":"subagent_update","sessionId":"hija","title":"Revisar","state":{"state":"running"}}]),
            json!([sid, {"sessionUpdate":"session_message","messageId":"m1","senderSessionId":sid,"recipientSessionId":"hija"}]),
            json!([sid, {"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Sigue en curso"}}]),
            json!(["hija", {"sessionUpdate":"tool_call","toolCallId":"h1","kind":"execute","title":"ls","status":"in_progress","rawInput":{"command":"ls"}}]),
            json!([sid, {"sessionUpdate":"subagent_update","sessionId":"hija","state":{"state":"idle"}}]),
        ]
    );
    acp.turno(&sid, "codex", 2, texto("Continuar"));
}

#[test]
fn una_interfaz_sin_subagentes_no_los_anuncia_al_cli() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    let sid = acp.sesion("codex");
    let (_, avisos) = acp.prompt(&sid, texto("Subagente en segundo plano"));
    assert_eq!(avisos.len(), 1, "{avisos:?}");
}

#[test]
fn un_permiso_que_el_cli_retira_deja_de_esperar_y_se_cierra_en_la_interfaz() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    let sid = acp.sesion("codex");
    acp.id += 1;
    acp.enviar(json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt","params":{"sessionId":sid,"prompt":texto("Permiso retirado")}}));
    let limite = Instant::now() + Duration::from_secs(5);
    let avisos: Vec<_> = (0..4).map(|_| acp.siguiente(limite)).collect();
    assert_eq!(avisos[3]["result"]["stopReason"], "end_turn", "{avisos:?}");
    assert_eq!(avisos[0]["method"], "session/request_permission");
    assert_eq!(avisos[1]["method"], "$/cancel_request");
    assert_eq!(avisos[1]["params"]["requestId"], avisos[0]["id"]);
    // Lo que llegó durante la espera se conserva.
    assert_eq!(
        avisos[2]["params"]["update"]["content"]["text"],
        "Sin permiso"
    );
}

#[test]
fn una_tarea_en_segundo_plano_pide_permiso_con_el_siguiente_mensaje() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    let sid = acp.sesion("codex");
    let limite = Instant::now() + Duration::from_secs(5);
    acp.prompt(&sid, texto("Permiso tardío"));
    let aviso = acp.siguiente(limite).to_string();
    assert!(aviso.contains("necesita tu respuesta"), "{aviso}");
    thread::sleep(Duration::from_millis(300));
    acp.id += 1;
    acp.enviar(json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt","params":{"sessionId":sid,"prompt":texto("Continuar")}}));
    let permiso = acp.siguiente(limite);
    assert_eq!(permiso["method"], "session/request_permission");
    // El primero ya fue retirado.
    assert!(permiso.to_string().contains("echo r3"), "{permiso}");
    acp.enviar(json!({"jsonrpc":"2.0","id":permiso["id"],"result":{"outcome":{"outcome":"selected","optionId":"client-0"}}}));
    let respuesta: Value = serde_json::from_str(&acp.registro(".respuesta", "}")).unwrap();
    assert_eq!(respuesta["id"], "r3");
    assert_eq!(respuesta["result"]["outcome"]["optionId"], "si");
}

#[test]
fn detener_el_chat_en_reposo_detiene_tambien_al_subagente() {
    for escribe_enseguida in [false, true] {
        let mut acp = Acp::iniciar_capacidades_fh045(&[], &[CODEX], false, json!({"subagents":{}}));
        let sid = acp.sesion("codex");
        acp.prompt(&sid, texto("Subagente sin terminar"));
        acp.enviar(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":sid}}));
        if escribe_enseguida {
            mensaje(&mut acp, &sid, "Continuar");
        }
        assert_eq!(
            acp.registro(".cancelados", "chat "),
            "hija chat ",
            "{escribe_enseguida}"
        );
    }
}

#[test]
fn el_permiso_que_queda_al_terminar_el_turno_se_avisa_y_detener_conserva_el_chat() {
    for detener in [false, true] {
        let mut acp = Acp::iniciar(&[], &[CODEX]);
        let sid = acp.sesion("codex");
        let limite = Instant::now() + Duration::from_secs(5);
        acp.id += 1;
        acp.enviar(json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt","params":{"sessionId":sid,"prompt":texto("Dos permisos y fin")}}));
        let permiso = acp.siguiente(limite);
        assert!(permiso.to_string().contains("echo r4"), "{permiso}");
        // Dar tiempo a que llegue el resto mientras se espera la respuesta.
        thread::sleep(Duration::from_millis(400));
        if detener {
            acp.enviar(
                json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":sid}}),
            );
            let res = acp.siguiente(limite);
            assert_eq!(res["result"]["stopReason"], "cancelled", "{res}");
            assert_eq!(mensaje(&mut acp, &sid, "Continuar"), (2, false));
        } else {
            acp.enviar(json!({"jsonrpc":"2.0","id":permiso["id"],"result":{"outcome":{"outcome":"selected","optionId":"client-0"}}}));
            let res = acp.siguiente(limite);
            assert_eq!(res["result"]["stopReason"], "end_turn", "{res}");
            let aviso = acp.siguiente(limite).to_string();
            assert!(aviso.contains("necesita tu respuesta"), "{aviso}");
        }
    }
}

#[test]
fn el_cli_que_abre_en_manual_pasa_a_automatico_y_se_respetan_los_demas_modos() {
    for (cliente, inicial, esperado) in [
        ("claude", "default", "auto "),
        ("codex", "workspace-write", "agent "),
        ("claude", "auto", ""),
        ("claude", "plan", ""),
        ("codex", "agent", ""),
        ("codex", "read-only", ""),
        ("codex", "agent-full-access", ""),
    ] {
        let mut acp = Acp::iniciar(&[], &[CODEX, CLAUDE]);
        guardar_conversaciones(&acp);
        archivo(&acp.casa.path().join(".modo"), inicial, 0o600);
        let sid = acp.sesion("codex");
        if cliente == "claude" {
            seleccionar(&mut acp, &sid, "session/set_model", "claude");
        }
        mensaje(&mut acp, &sid, "Primero");
        let modos =
            |acp: &Acp| fs::read_to_string(acp.casa.path().join(".modos")).unwrap_or_default();
        assert_eq!(modos(&acp), esperado, "{cliente} {inicial}");
        // También al retomar el chat en otro proceso.
        acp.reiniciar();
        retomar(&mut acp, &sid);
        assert_eq!(mensaje(&mut acp, &sid, "Segundo"), (2, false));
        assert_eq!(modos(&acp), esperado.repeat(2), "{cliente} {inicial}");
    }
}

#[test]
fn un_modelo_sin_modo_automatico_se_queda_en_manual() {
    let mut acp = Acp::iniciar(&[], &[CODEX, CLAUDE]);
    archivo(&acp.casa.path().join(".modo"), "default", 0o600);
    archivo(&acp.casa.path().join(".sin-auto"), "", 0o600);
    let sid = acp.sesion("codex");
    seleccionar(&mut acp, &sid, "session/set_model", "claude");
    mensaje(&mut acp, &sid, "Primero");
    assert_eq!(acp.registro(".modos", " "), "auto default ");
}
