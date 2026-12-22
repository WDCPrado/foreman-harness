// FH045 reemplaza el acceso genérico FH038. Tabla de decisión sin optimización:
// válido -> socket propio + MCP directo; ajeno/protegido/desactivado -> ninguna entrega;
// revocado durante initialize -> handshake sin operación; denegado por CLI -> sin red.
// En todos los casos Foreman no añade consentimiento para el MCP nativo.
fn fh038_restricciones(caso: &str, permisos: usize, metodos: &[&str]) -> Vec<&'static str> {
    let esperados: &[&str] = match caso {
        "lista" => &["initialize", "notifications/initialized", "tools/list"],
        "llamada" => &["initialize", "notifications/initialized", "tools/call"],
        "revocada" => &["initialize", "notifications/initialized"],
        "ajena" | "desactivada" | "rechazada" => &[],
        _ => panic!("Caso manual desconocido"),
    };
    let mut fallos = vec![];
    if permisos != 0 {
        fallos.push("Foreman no añade consentimiento al MCP nativo");
    }
    if metodos != esperados {
        fallos.push("Solo el servidor vigente de esta sesión recibe la operación");
    }
    fallos
}

#[test]
fn fh045_modelo_manual_de_entrega_nativa_y_revocacion() {
    for (caso, metodos) in [
        (
            "lista",
            vec!["initialize", "notifications/initialized", "tools/list"],
        ),
        (
            "llamada",
            vec!["initialize", "notifications/initialized", "tools/call"],
        ),
        ("revocada", vec!["initialize", "notifications/initialized"]),
        ("ajena", vec![]),
        ("desactivada", vec![]),
        ("rechazada", vec![]),
    ] {
        if fh038_restricciones(caso, 0, &metodos) != Vec::<&str>::new() {
            panic!("Preparación inválida: {caso}");
        }
    }
    if fh038_restricciones(
        "lista",
        1,
        &["initialize", "notifications/initialized", "tools/list"],
    ) != vec!["Foreman no añade consentimiento al MCP nativo"]
    {
        panic!("Modelo inválido: consentimiento extra");
    }
    if fh038_restricciones(
        "revocada",
        0,
        &["initialize", "notifications/initialized", "tools/call"],
    ) != vec!["Solo el servidor vigente de esta sesión recibe la operación"]
    {
        panic!("Modelo inválido: revocación");
    }
}

fn fh038_servidor(listener: &TcpListener, nombre: &str) -> Value {
    let mut servidor = servidor_preview(listener);
    servidor["name"] = json!(nombre);
    servidor
}
fn fh038_permisos(avisos: &[Value]) -> usize {
    avisos
        .iter()
        .filter(|v| v["method"] == "session/request_permission")
        .count()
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
    let method = if lista { "tools/list" } else { "tools/call" };
    fh045_http(
        listener,
        &["initialize", "notifications/initialized", method],
        resultado,
        revocar,
    )
}

fn fh045_http(
    listener: TcpListener,
    methods: &[&str],
    resultado: Value,
    revocar: Option<std::path::PathBuf>,
) -> Vec<Value> {
    listener.set_nonblocking(true).unwrap();
    let mut solicitudes = vec![];
    for &metodo in methods {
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

fn fh045_config(acp: &mut Acp, sid: &str) -> Value {
    let (res, avisos) = acp.prompt(sid, texto("FH039 configuración"));
    assert_eq!(res["result"]["stopReason"], "end_turn");
    avisos
        .iter()
        .find_map(|v| v["params"]["update"].get("fh039").cloned())
        .unwrap()
}
fn fh045_sockets(config: &Value, nombres: &[&str]) {
    let servers = config["session"]["mcpServers"].as_array().unwrap();
    let mut reales: Vec<_> = servers
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    reales.sort();
    let mut esperados = nombres.to_vec();
    esperados.sort();
    assert_eq!(
        reales, esperados,
        "El cliente recibe cada MCP permitido por su nombre propio"
    );
    let mut sockets = std::collections::BTreeSet::new();
    for server in servers {
        assert_eq!(server["command"], "/usr/bin/socat");
        assert_eq!(server["env"], json!([]));
        let args = server["args"].as_array().unwrap();
        assert_eq!(args.len(), 2);
        assert_eq!(args[0], "STDIO");
        let socket = args[1].as_str().unwrap();
        assert!(socket.starts_with("UNIX-CONNECT:/tmp/"));
        assert!(
            sockets.insert(socket),
            "Cada servidor tiene socket distinto"
        );
        for campo in ["url", "headers", "bearer"] {
            assert!(server.get(campo).is_none());
        }
    }
}
fn fh045_peticion(lista: bool) -> Value {
    if lista {
        json!({"method":"tools/list","params":{"cursor":"pagina-ficticia-2"}})
    } else {
        json!({"method":"tools/call","params":{"name":"buscar_ficticio","arguments":{"consulta":"café 🧭","limite":2}}})
    }
}
fn fh045_bloques(nombre: &str, lista: bool) -> Value {
    texto(&format!(
        "FH045 {}",
        json!({"server":nombre,"request":fh045_peticion(lista)})
    ))
}
fn fh045_respuestas(avisos: &[Value]) -> &Value {
    &avisos
        .iter()
        .find(|v| v["params"]["update"]["fh045"].is_object())
        .unwrap()["params"]["update"]["fh045"]["respuestas"]
}

#[test]
fn fh045_entrega_ambos_clientes_excluye_reservados_alias_y_ajenos() {
    for cliente in [CODEX, CLAUDE] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let wb_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let servidor = fh038_servidor(&listener, "inventario_ficticio");
        let wb = servidor_preview(&wb_listener);
        let mut alias = wb.clone();
        alias["name"] = json!("alias_protegido");
        let mut acp = Acp::iniciar_fixture(&["--terminal", cliente.1], &[CODEX, CLAUDE], true);
        let a = acp.sesion_con_servidores(
            cliente.1,
            json!([
                servidor,
                fh038_servidor(&listener, "linear"),
                wb,
                alias,
                fh038_servidor(&listener, "foreman")
            ]),
        );
        let b = acp.sesion(cliente.1);
        let config_a = fh045_config(&mut acp, &a);
        let config_b = fh045_config(&mut acp, &b);
        sin_privados_preview(&json!([config_a, config_b]), &servidor);
        fh045_sockets(&config_a, &["foreman", "linear", "inventario_ficticio"]);
        fh045_sockets(&config_b, &["foreman"]);
        for sa in config_a["session"]["mcpServers"].as_array().unwrap() {
            for sb in config_b["session"]["mcpServers"].as_array().unwrap() {
                assert_ne!(sa["args"], sb["args"]);
            }
        }
        let (_, avisos) = acp.prompt(&b, fh045_bloques("inventario_ficticio", false));
        assert_eq!(
            fh038_restricciones("ajena", fh038_permisos(&avisos), &[]),
            Vec::<&str>::new()
        );
        assert!(fh045_respuestas(&avisos)[0]["error"].is_object());
        sin_conexion_preview(&listener);
        sin_conexion_preview(&wb_listener);
    }
}

fn fh045_operacion(cliente: (&str, &str), lista: bool, revocada: bool) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let servidor = fh038_servidor(&listener, "inventario_ficticio");
    let mut acp = Acp::iniciar_fixture(&["--terminal", cliente.1], &[CODEX, CLAUDE], true);
    let path = acp.casa.path().join("data/permissions.json");
    archivo(&path, r#"{"mode":"full"}"#, 0o600);
    let sid = acp.sesion_con_servidores(cliente.1, json!([servidor]));
    let config = fh045_config(&mut acp, &sid);
    fh045_sockets(&config, &["foreman", "inventario_ficticio"]);
    sin_privados_preview(&config, &servidor);
    let limpio = if lista {
        json!({"tools":[{"name":"buscar_ficticio","description":"Catálogo íntegro café 🧭","inputSchema":{"type":"object"}}],"nextCursor":"siguiente-ficticio"})
    } else {
        json!({"content":[{"type":"text","text":"Resultado íntegro café 🧭"}],"isError":false,"structuredContent":{"cantidad":2}})
    };
    let mut resultado = limpio.clone();
    resultado["_meta"] = json!({"secreto":"PRIVADO_FH035"});
    if lista {
        resultado["tools"][0]["_meta"] = json!({"secreto":"PRIVADO_FH035"});
    } else {
        resultado["content"][0]["_meta"] = json!({"secreto":"PRIVADO_FH035"});
    }
    let server = listener.try_clone().unwrap();
    let worker = thread::spawn(move || {
        fh038_http(
            server,
            lista,
            resultado,
            if revocada { Some(path) } else { None },
        )
    });
    let (res, avisos) = acp.prompt(&sid, fh045_bloques("inventario_ficticio", lista));
    let solicitudes = worker.join().unwrap();
    let metodos: Vec<_> = solicitudes
        .iter()
        .map(|r| r["method"].as_str().unwrap())
        .collect();
    assert_eq!(
        fh038_restricciones(
            if revocada {
                "revocada"
            } else if lista {
                "lista"
            } else {
                "llamada"
            },
            fh038_permisos(&avisos),
            &metodos
        ),
        Vec::<&str>::new()
    );
    if revocada {
        // Cambió la política del chat. El turno no puede continuar con el acceso anterior.
        assert!(res["error"].is_object(), "{res}");
        sin_privados_preview(&json!([res, avisos]), &servidor);
        sin_conexion_preview(&listener);
        return;
    }
    assert_eq!(res["result"]["stopReason"], "end_turn");
    let respuestas = fh045_respuestas(&avisos);
    assert!(
        respuestas[0]["result"]["capabilities"]["tools"].is_object(),
        "initialize MCP válido: {respuestas}"
    );
    assert_eq!(solicitudes[2]["params"], fh045_peticion(lista)["params"]);
    assert_eq!(
        respuestas[1]["result"], limpio,
        "Resultado MCP directo, sin envoltorio ni _meta"
    );
    sin_privados_preview(&json!([res, avisos]), &servidor);
    sin_conexion_preview(&listener);
}
#[test]
fn fh045_lista_y_llamada_nativas_en_codex_y_claude() {
    for cliente in [CODEX, CLAUDE] {
        for lista in [true, false] {
            fh045_operacion(cliente, lista, false);
        }
    }
}
#[test]
fn fh045_revocar_en_handshake_bloquea_lista_y_llamada_en_ambos_cli() {
    for cliente in [CODEX, CLAUDE] {
        for lista in [true, false] {
            fh045_operacion(cliente, lista, true);
        }
    }
}

#[test]
fn fh045_foreman_no_publica_ni_acepta_el_acceso_generico_anterior() {
    for cliente in [CODEX, CLAUDE] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let servidor = fh038_servidor(&listener, "linear");
        let mut acp = Acp::iniciar_fixture(&["--terminal", cliente.1], &[CODEX, CLAUDE], true);
        let sid = acp.sesion_con_servidores(cliente.1, json!([servidor]));
        let tools = catalogo_preview(&mut acp, &sid, &servidor);
        assert!(tools
            .iter()
            .all(|t| t["name"] != "session_mcp_list" && t["name"] != "session_mcp_call"));
        for name in ["session_mcp_list", "session_mcp_call"] {
            let (res, avisos) = acp.prompt(
                &sid,
                bloques_preview(solicitud_preview(
                    name,
                    json!({"server":"linear","tool":"buscar_ficticio","arguments":{}}),
                )),
            );
            assert_eq!(fh038_permisos(&avisos), 0);
            assert!(
                resultado_preview(&avisos)["error"].is_object()
                    || resultado_preview(&avisos)["result"]["isError"] == true
            );
            sin_privados_preview(&json!([res, avisos]), &servidor);
            sin_conexion_preview(&listener);
        }
    }
}

#[test]
fn fh045_quitar_todo_impide_entrega_y_uso_de_sockets_existentes() {
    for cliente in [CODEX, CLAUDE] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let servidor = fh038_servidor(&listener, "inventario_ficticio");
        let mut acp = Acp::iniciar_fixture(&["--terminal", cliente.1], &[CODEX, CLAUDE], true);
        let sid = acp.sesion_con_servidores(cliente.1, json!([servidor]));
        let config = fh045_config(&mut acp, &sid);
        fh045_sockets(&config, &["foreman", "inventario_ficticio"]);
        acp.local(&sid, "/permisos quitar todo", "desactivadas");
        let (res, avisos) = acp.prompt(&sid, fh045_bloques("inventario_ficticio", false));
        assert_eq!(
            fh038_restricciones("desactivada", fh038_permisos(&avisos), &[]),
            Vec::<&str>::new()
        );
        assert_eq!(res["result"]["stopReason"], "end_turn");
        assert_eq!(
            fh045_respuestas(&avisos)[0]["error"]["message"],
            "Servidor no entregado al CLI"
        );
        sin_conexion_preview(&listener);
        fh045_sockets(&fh045_config(&mut acp, &sid), &["foreman"]);
        let nueva = acp.sesion_con_servidores(cliente.1, json!([servidor]));
        fh045_sockets(
            &fh045_config(&mut acp, &nueva),
            &["foreman", "inventario_ficticio"],
        );
    }
}

#[test]
fn fh045_denegacion_del_cli_conserva_su_decision_sin_red() {
    for cliente in [CODEX, CLAUDE] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let servidor = fh038_servidor(&listener, "inventario_ficticio");
        let mut acp = Acp::iniciar_fixture(&["--terminal", cliente.1], &[CODEX, CLAUDE], true);
        let sid = acp.sesion_con_servidores(cliente.1, json!([servidor]));
        fh045_sockets(
            &fh045_config(&mut acp, &sid),
            &["foreman", "inventario_ficticio"],
        );
        acp.id += 1;
        acp.enviar(json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt","params":{"sessionId":sid,"prompt":texto(r#"FH045 {"denegar":true}"#)}}));
        let permiso = acp.siguiente(Instant::now() + Duration::from_secs(5));
        assert_eq!(permiso["method"], "session/request_permission");
        assert_eq!(
            permiso["params"]["toolCall"]["title"],
            "mcp__inventario_ficticio__buscar_ficticio"
        );
        fh038_decidir(&mut acp, &permiso, false);
        let (res, avisos) = terminar_preview(&acp, vec![]);
        assert_eq!(
            fh038_restricciones("rechazada", fh038_permisos(&avisos), &[]),
            Vec::<&str>::new()
        );
        assert_eq!(res["result"]["stopReason"], "end_turn");
        assert!(avisos
            .iter()
            .any(|v| v["params"]["update"]["fh045"]["denegada"] == true));
        sin_privados_preview(&json!([res, avisos]), &servidor);
        sin_conexion_preview(&listener);
    }
}

#[test]
fn fh038_rechazar_descarga_de_linear_no_manda_enlace_ni_abre_el_adaptador() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    let sid = acp.sesion("codex");
    acp.id += 1;
    let bloques = json!([{"type":"text","text":"Lee [bug.csv](https://uploads.linear.app/a/b/c?"},{"type":"text","text":"signature=PRIVADO_FICTICIO)"}]);
    acp.enviar(json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt","params":{"sessionId":sid,"prompt":bloques}}));
    let permiso = acp.siguiente(Instant::now() + Duration::from_secs(3));
    assert_eq!(permiso["method"], "session/request_permission");
    assert!(!permiso.to_string().contains("PRIVADO_FICTICIO"));
    assert!(permiso.to_string().contains("bug.csv"));
    fh038_decidir(&mut acp, &permiso, false);
    let (res, avisos) = terminar_preview(&acp, vec![permiso]);
    assert!(res["error"].is_object());
    assert!(!json!(avisos).to_string().contains("PRIVADO_FICTICIO"));
    assert!(!acp.leyo_adaptador());
    acp.local(&sid, "/status", "sin encargo activo");
}

#[test]
fn fh045_un_servidor_conserva_su_sesion_entre_catalogo_y_operacion() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = fh038_servidor(&listener, "inventario");
    let mut acp = Acp::iniciar_fixture(&[], &[CODEX], true);
    let sid = acp.sesion_con_servidores("codex", json!([server]));
    let first = listener.try_clone().unwrap();
    let list = thread::spawn(move || fh038_http(first, true, json!({"tools":[]}), None));
    let (_, replies) = acp.prompt(&sid, fh045_bloques("inventario", true));
    assert_eq!(fh045_respuestas(&replies)[1]["result"]["tools"], json!([]));
    let initial = list.join().unwrap();
    let call =
        thread::spawn(move || fh045_http(listener, &["tools/call"], json!({"content":[]}), None));
    let (_, replies) = acp.prompt(&sid, fh045_bloques("inventario", false));
    let reqs = call.join().unwrap();
    assert_ne!(initial[2]["id"], reqs[0]["id"]);
    assert_eq!(
        fh045_respuestas(&replies)[1]["result"]["content"],
        json!([])
    );
}
