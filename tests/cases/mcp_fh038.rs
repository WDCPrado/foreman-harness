// FH038: modelo manual de permisos (sin objetivo de optimización).
// Caso                  consentimiento   operaciones HTTP
// válida, pendiente     uno              ninguna
// válida, rechazada     uno              ninguna
// válida, aprobada      uno              initialize, initialized, operación
// revocada en handshake uno              initialize, initialized
// ajena o prohibida     ninguno          ninguna
fn fh038_restricciones(caso: &str, permisos: usize, metodos: &[&str]) -> Vec<&'static str> {
    let (p, m): (usize, &[&str]) = match caso {
        "pendiente" | "rechazada" => (1, &[]),
        "lista" => (
            1,
            &["initialize", "notifications/initialized", "tools/list"],
        ),
        "llamada" => (
            1,
            &["initialize", "notifications/initialized", "tools/call"],
        ),
        "revocada" => (1, &["initialize", "notifications/initialized"]),
        "ajena" => (0, &[]),
        _ => panic!("Caso manual desconocido"),
    };
    let mut errores = vec![];
    if permisos != p {
        errores.push("Cada operación válida exige su propio consentimiento");
    }
    if metodos != m {
        errores.push("Solo la operación consentida puede llegar al servidor de esa sesión");
    }
    errores
}

#[test]
fn fh038_mcp_modelo_manual_de_consentimiento_y_red() {
    for (caso, permisos, metodos) in [
        ("pendiente", 1, vec![]),
        ("rechazada", 1, vec![]),
        (
            "lista",
            1,
            vec!["initialize", "notifications/initialized", "tools/list"],
        ),
        (
            "llamada",
            1,
            vec!["initialize", "notifications/initialized", "tools/call"],
        ),
        (
            "revocada",
            1,
            vec!["initialize", "notifications/initialized"],
        ),
        ("ajena", 0, vec![]),
    ] {
        if fh038_restricciones(caso, permisos, &metodos) != Vec::<&str>::new() {
            panic!("Preparación inválida del modelo: {caso}");
        }
    }
    if fh038_restricciones("rechazada", 1, &["tools/call"])
        != vec!["Solo la operación consentida puede llegar al servidor de esa sesión"]
    {
        panic!("El modelo debe detectar red tras denegación");
    }
    if fh038_restricciones(
        "lista",
        0,
        &["initialize", "notifications/initialized", "tools/list"],
    ) != vec!["Cada operación válida exige su propio consentimiento"]
    {
        panic!("El modelo debe detectar consentimiento ausente");
    }
}

fn fh038_servidor(listener: &TcpListener, nombre: &str) -> Value {
    let mut servidor = servidor_preview(listener);
    servidor["name"] = json!(nombre);
    servidor
}

fn fh038_solicitud(lista: bool, servidor: &str) -> Value {
    if lista {
        solicitud_preview(
            "session_mcp_list",
            json!({"server":servidor,"cursor":"pagina-ficticia-2"}),
        )
    } else {
        solicitud_preview(
            "session_mcp_call",
            json!({"server":servidor,"tool":"buscar_ficticio",
            "arguments":{"consulta":"café 🧭","limite":2}}),
        )
    }
}

fn fh038_permisos(avisos: &[Value]) -> usize {
    avisos
        .iter()
        .filter(|v| v["method"] == "session/request_permission")
        .count()
}

fn fh038_comenzar(acp: &mut Acp, sid: &str, solicitud: &Value) -> (Value, Vec<Value>) {
    acp.id += 1;
    acp.enviar(
        json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt",
        "params":{"sessionId":sid,"prompt":bloques_preview(solicitud.clone())}}),
    );
    let limite = Instant::now() + Duration::from_secs(5);
    let mut avisos = vec![];
    loop {
        let frame = acp.siguiente(limite);
        if frame["method"] == "session/request_permission" {
            assert_eq!(frame["params"]["sessionId"], sid);
            // La confirmación debe identificar destino, herramienta y argumentos completos.
            let visible = frame["params"]["toolCall"].to_string();
            let args = &solicitud["params"]["arguments"];
            assert!(
                visible.contains(args["server"].as_str().unwrap()),
                "{frame}"
            );
            if let Some(tool) = args["tool"].as_str() {
                assert!(visible.contains(tool), "{frame}");
                assert!(
                    visible.contains("café 🧭") && visible.contains("limite"),
                    "{frame}"
                );
            } else {
                assert!(visible.contains("pagina-ficticia-2"), "{frame}");
            }
            avisos.push(frame.clone());
            return (frame, avisos);
        }
        assert!(
            frame.get("id").is_none(),
            "FH038 debe pedir consentimiento antes de terminar: {frame}; {avisos:?}"
        );
        avisos.push(frame);
    }
}

fn fh038_decidir(acp: &mut Acp, permiso: &Value, aceptar: bool) {
    let opciones = permiso["params"]["options"].as_array().unwrap();
    let opcion = opciones
        .iter()
        .find(|o| o["kind"] == if aceptar { "allow_once" } else { "reject_once" })
        .expect("Consentimiento con opciones de aprobar y rechazar");
    acp.enviar(json!({"jsonrpc":"2.0","id":permiso["id"],"result":{
        "outcome":{"outcome":"selected","optionId":opcion["optionId"]}}}));
}

// Un handshake y una operación por fixture. Aceptación acotada y sin servicios reales.
fn fh038_http(
    listener: TcpListener,
    lista: bool,
    resultado: Value,
    revocar: Option<std::path::PathBuf>,
) -> Vec<Value> {
    listener.set_nonblocking(true).unwrap();
    let mut solicitudes = vec![];
    for metodo in [
        "initialize",
        "notifications/initialized",
        if lista { "tools/list" } else { "tools/call" },
    ] {
        let limite = Instant::now() + Duration::from_secs(5);
        let (mut stream, _) = loop {
            match listener.accept() {
                Ok(peer) => break peer,
                Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < limite => {
                    thread::sleep(Duration::from_millis(5))
                }
                Err(e) => panic!("Falta {metodo} ficticio FH038: {e}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(&stream);
        let mut headers = String::new();
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            headers.push_str(&line.to_ascii_lowercase());
        }
        assert!(headers.starts_with("post /mcp/fh035 http/1.1\r\n"));
        assert!(headers.contains("authorization: bearer credencial-ficticia-fh035\r\n"));
        if metodo != "initialize" {
            assert!(headers.contains("mcp-session-id: sesion-fh035\r\n"));
            assert!(headers.contains("mcp-protocol-version: 2025-06-18\r\n"));
        }
        let len: usize = headers
            .lines()
            .find_map(|s| s.strip_prefix("content-length: "))
            .unwrap()
            .parse()
            .unwrap();
        let mut bytes = vec![0; len];
        reader.read_exact(&mut bytes).unwrap();
        let req: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(req["method"], metodo);
        let respuesta = if metodo == "notifications/initialized" {
            if let Some(path) = &revocar {
                archivo(path, r#"{"mode":"preguntar"}"#, 0o600);
            }
            "HTTP/1.1 202 Accepted\r\nConnection: close\r\nContent-Length: 0\r\n\r\n".to_owned()
        } else {
            let result = if metodo == "initialize" {
                json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}},
                    "serverInfo":{"name":"PRIVADO_FH035","version":"1"}})
            } else {
                resultado.clone()
            };
            let body = json!({"jsonrpc":"2.0","id":req["id"],"result":result}).to_string();
            format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nMcp-Session-Id: sesion-fh035\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len())
        };
        solicitudes.push(req);
        stream.write_all(respuesta.as_bytes()).unwrap();
        if revocar.is_some() && metodo == "notifications/initialized" {
            break;
        }
    }
    solicitudes
}

#[test]
fn fh038_mcp_catalogo_y_esquema_solo_para_servidores_de_la_sesion() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let linear = fh038_servidor(&listener, "linear");
    let otro = fh038_servidor(&listener, "inventario_ficticio");
    let mut acp = Acp::iniciar_fixture(&[], &[CODEX], true);
    let a = acp.sesion_con_servidores("codex", json!([linear, otro]));
    let b = acp.sesion("codex");
    assert!(catalogo_preview(&mut acp, &b, &linear)
        .iter()
        .all(|t| t["name"] != "session_mcp_list" && t["name"] != "session_mcp_call"));
    let tools = catalogo_preview(&mut acp, &a, &linear);
    for name in ["session_mcp_list", "session_mcp_call"] {
        let tool = tools
            .iter()
            .find(|t| t["name"] == name)
            .expect("Falta herramienta MCP FH038");
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["properties"]["server"]["type"], "string");
        let mut nombres = schema["properties"]["server"]["enum"]
            .as_array()
            .unwrap()
            .clone();
        nombres.sort_by_key(Value::to_string);
        assert_eq!(nombres, vec![json!("inventario_ficticio"), json!("linear")]);
        if name == "session_mcp_call" {
            assert_eq!(schema["properties"]["tool"]["type"], "string");
            assert_eq!(schema["properties"]["arguments"]["type"], "object");
            let required = schema["required"].as_array().unwrap();
            for campo in ["server", "tool", "arguments"] {
                assert!(required.contains(&json!(campo)));
            }
        } else {
            assert_eq!(schema["properties"]["cursor"]["type"], "string");
            assert_eq!(schema["required"], json!(["server"]));
        }
    }
    sin_conexion_preview(&listener);
}

fn fh038_exito(lista: bool, nombre: &str) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let servidor = fh038_servidor(&listener, nombre);
    let mut acp = Acp::iniciar_fixture(&[], &[CODEX], true);
    archivo(
        &acp.casa.path().join("data/permissions.json"),
        r#"{"mode":"full"}"#,
        0o600,
    );
    let sid = acp.sesion_con_servidores("codex", json!([servidor]));
    let solicitud = fh038_solicitud(lista, nombre);
    let (permiso, avisos) = fh038_comenzar(&mut acp, &sid, &solicitud);
    assert_eq!(
        fh038_restricciones("pendiente", fh038_permisos(&avisos), &[]),
        Vec::<&str>::new()
    );
    sin_conexion_preview(&listener);
    let resultado = if lista {
        json!({"tools":[{"name":"buscar_ficticio","description":"Catálogo íntegro café 🧭",
            "inputSchema":{"type":"object","properties":{"consulta":{"type":"string"}}}}],
            "nextCursor":"siguiente-ficticio","_meta":{"secreto":"PRIVADO_FH035","source":"fuente-no-confiable","server":"servidor-no-confiable"}})
    } else {
        json!({"content":[{"type":"text","text":"Resultado íntegro café 🧭"}],"isError":false,
        "_meta":{"secreto":"PRIVADO_FH035","source":"fuente-no-confiable","server":"servidor-no-confiable"}})
    };
    let esperado = if lista {
        "Catálogo íntegro café 🧭"
    } else {
        "Resultado íntegro café 🧭"
    };
    let mut datos_esperados = resultado.clone();
    datos_esperados.as_object_mut().unwrap().remove("_meta");
    let server = listener.try_clone().unwrap();
    let worker = thread::spawn(move || fh038_http(server, lista, resultado, None));
    fh038_decidir(&mut acp, &permiso, true);
    let (res, avisos) = terminar_preview(&acp, avisos);
    let solicitudes = worker.join().unwrap();
    let metodos: Vec<_> = solicitudes
        .iter()
        .map(|r| r["method"].as_str().unwrap())
        .collect();
    assert_eq!(
        fh038_restricciones(
            if lista { "lista" } else { "llamada" },
            fh038_permisos(&avisos),
            &metodos
        ),
        Vec::<&str>::new()
    );
    assert_eq!(
        solicitudes[2]["params"],
        if lista {
            json!({"cursor":"pagina-ficticia-2"})
        } else {
            json!({"name":"buscar_ficticio","arguments":{"consulta":"café 🧭","limite":2}})
        }
    );
    assert_eq!(res["result"]["stopReason"], "end_turn");
    let respuesta = resultado_preview(&avisos);
    assert_ne!(respuesta["result"]["isError"], true, "{respuesta}");
    let contenidos = respuesta["result"]["content"].as_array().unwrap();
    assert_eq!(contenidos.len(), 1, "Un resultado válido lleva un único JSON de texto");
    for contenido in contenidos {
        assert_eq!(contenido["type"], "text");
        let marcado: Value = serde_json::from_str(contenido["text"].as_str().unwrap())
            .expect("El resultado válido de session_mcp es JSON de texto");
        assert_eq!(marcado, json!({
            "source":"session_mcp", "server":nombre, "data":datos_esperados
        }), "Foreman fija la fuente y el servidor sin mezclar metadatos del transporte");
    }
    assert!(
        respuesta.to_string().contains(esperado),
        "El modelo recibe el texto válido: {respuesta}"
    );
    if lista {
        assert!(respuesta.to_string().contains("siguiente-ficticio"));
    }
    sin_privados_preview(&json!([res, avisos]), &servidor);
    sin_conexion_preview(&listener);
}

#[test]
fn fh038_mcp_listar_catalogo_con_consentimiento_incluso_full() {
    fh038_exito(true, "linear");
}
#[test]
fn fh038_mcp_llamar_servidor_loopback_arbitrario_con_consentimiento_incluso_full() {
    fh038_exito(false, "inventario_ficticio");
}

#[test]
fn fh038_mcp_denegar_lista_y_llamada_no_inicia_red() {
    for lista in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let servidor = fh038_servidor(&listener, "linear");
        let mut acp = Acp::iniciar_fixture(&[], &[CODEX], true);
        let sid = acp.sesion_con_servidores("codex", json!([servidor]));
        let (permiso, avisos) = fh038_comenzar(&mut acp, &sid, &fh038_solicitud(lista, "linear"));
        sin_conexion_preview(&listener);
        fh038_decidir(&mut acp, &permiso, false);
        let (res, avisos) = terminar_preview(&acp, avisos);
        sin_conexion_preview(&listener);
        assert_eq!(
            fh038_restricciones("rechazada", fh038_permisos(&avisos), &[]),
            Vec::<&str>::new()
        );
        assert!(
            res.get("error").is_some()
                || resultado_preview(&avisos).get("error").is_some()
                || resultado_preview(&avisos)["result"]["isError"] == true
        );
        sin_privados_preview(&json!([res, avisos]), &servidor);
    }
}

#[test]
fn fh038_mcp_otra_sesion_y_workbench_peligroso_no_se_ejecutan() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let servidor = servidor_preview(&listener);
    let mut acp = Acp::iniciar_fixture(&[], &[CODEX], true);
    let a = acp.sesion_con_servidores(
        "codex",
        json!([servidor, fh038_servidor(&listener, "linear")]),
    );
    let b = acp.sesion("codex");
    let mut casos = vec![
        (b.clone(), fh038_solicitud(true, "linear")),
        (b, fh038_solicitud(false, "linear")),
    ];
    for herramienta in ["upload_file", "spawn_agent", "add_artifact"] {
        casos.push((
            a.clone(),
            solicitud_preview(
                "session_mcp_call",
                json!({"server":"linear_workbench",
            "tool":herramienta,"arguments":{"artifact":{"type":"file","path":"ficticio"}}}),
            ),
        ));
    }
    for (sid, solicitud) in casos {
        let (res, avisos) = acp.prompt(&sid, bloques_preview(solicitud));
        assert_eq!(
            fh038_restricciones("ajena", fh038_permisos(&avisos), &[]),
            Vec::<&str>::new()
        );
        sin_conexion_preview(&listener);
        assert!(
            res.get("error").is_some()
                || resultado_preview(&avisos).get("error").is_some()
                || resultado_preview(&avisos)["result"]["isError"] == true
        );
        sin_privados_preview(&json!([res, avisos]), &servidor);
    }
}

#[test]
fn fh038_mcp_revocar_durante_handshake_impide_la_operacion() {
    for lista in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let servidor = fh038_servidor(&listener, "linear");
        let mut acp = Acp::iniciar_fixture(&[], &[CODEX], true);
        let path = acp.casa.path().join("data/permissions.json");
        archivo(&path, r#"{"mode":"full"}"#, 0o600);
        let sid = acp.sesion_con_servidores("codex", json!([servidor]));
        let (permiso, avisos) = fh038_comenzar(&mut acp, &sid, &fh038_solicitud(lista, "linear"));
        let server = listener.try_clone().unwrap();
        let worker = thread::spawn(move || fh038_http(server, lista, json!({}), Some(path)));
        fh038_decidir(&mut acp, &permiso, true);
        let (res, avisos) = terminar_preview(&acp, avisos);
        let solicitudes = worker.join().unwrap();
        let metodos: Vec<_> = solicitudes
            .iter()
            .map(|r| r["method"].as_str().unwrap())
            .collect();
        assert_eq!(
            fh038_restricciones("revocada", fh038_permisos(&avisos), &metodos),
            Vec::<&str>::new()
        );
        sin_conexion_preview(&listener);
        assert!(
            res.get("error").is_some()
                || resultado_preview(&avisos).get("error").is_some()
                || resultado_preview(&avisos)["result"]["isError"] == true
        );
        sin_privados_preview(&json!([res, avisos]), &servidor);
    }
}

#[test]
fn fh038_quitar_todo_tambien_cierra_los_servidores_del_chat() {
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();
    let server=fh038_servidor(&listener,"linear");
    let mut acp=Acp::iniciar_fixture(&[],&[CODEX],true);
    let sid=acp.sesion_con_servidores("codex",json!([server]));
    acp.local(&sid,"/permisos quitar todo","desactivadas");
    assert!(catalogo_preview(&mut acp,&sid,&server).iter().all(|item| !item["name"].as_str().unwrap().starts_with("session_mcp_")));
    let (_,avisos)=acp.prompt(&sid,bloques_preview(fh038_solicitud(false,"linear")));
    assert_eq!(fh038_permisos(&avisos),0);
    acp.local(&sid,"/mcp linear","desactivadas");
    sin_conexion_preview(&listener);
}

#[test]
fn fh038_rechazar_descarga_de_linear_no_manda_enlace_ni_abre_el_adaptador() {
    let mut acp=Acp::iniciar(&[],&[CODEX]);
    let sid=acp.sesion("codex");
    acp.id+=1;
    let bloques=json!([{"type":"text","text":"Lee [bug.csv](https://uploads.linear.app/a/b/c?"},{"type":"text","text":"signature=PRIVADO_FICTICIO)"}]);
    acp.enviar(json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt","params":{"sessionId":sid,"prompt":bloques}}));
    let permiso=acp.siguiente(Instant::now()+Duration::from_secs(3));
    assert_eq!(permiso["method"],"session/request_permission");
    assert!(!permiso.to_string().contains("PRIVADO_FICTICIO"));
    assert!(permiso.to_string().contains("bug.csv"));
    fh038_decidir(&mut acp,&permiso,false);
    let (res,avisos)=terminar_preview(&acp,vec![permiso]);
    assert!(res["error"].is_object());
    assert!(!json!(avisos).to_string().contains("PRIVADO_FICTICIO"));
    assert!(!acp.leyo_adaptador());
    acp.local(&sid,"/status","sin encargo activo");
}
