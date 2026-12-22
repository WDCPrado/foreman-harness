mod fh039_capabilities {
    use super::*;

    // Tabla de decisión, sin optimización:
    // CLI × (predeterminado | cliente | full | quitar todo) → mismas capacidades nativas.
    // HOME y cwd elegidos → iguales en proceso y ACP; modelo → canal propio de cada CLI.
    // quitar todo → restringe servicios Foreman; nunca herramientas, sandbox ni aprobación del CLI.
    // Permiso nativo conocido o futuro → se conserva cada opción y el ID elegido se devuelve al cliente.
    fn restricciones(cliente: &str, home: &Path, cwd: &Path, config: &Value) -> Vec<&'static str> {
        let mut fallos = vec![];
        if config["home"] != json!(home) {
            fallos.push("El cliente usa el HOME de la fixture");
        }
        let session = &config["session"];
        if config["cwd"] != json!(cwd) || session["cwd"] != json!(cwd) {
            fallos.push("Proceso y session/new usan el cwd real elegido");
        }
        let servidores = session["mcpServers"].as_array();
        if !servidores.is_some_and(|ss| {
            let foreman = ss
                .iter()
                .filter(|s| s["name"] == "foreman")
                .collect::<Vec<_>>();
            foreman.len() == 1
                && foreman[0]["command"] == "/usr/bin/socat"
                && foreman[0]["args"].as_array().is_some_and(|args| {
                    args.len() == 2
                        && args[0] == "STDIO"
                        && args[1].as_str().is_some_and(|s| {
                            s.starts_with("UNIX-CONNECT:/tmp/")
                                && s.len() > "UNIX-CONNECT:/tmp/".len()
                        })
                })
        }) {
            fallos.push("Ambos CLI reciben MCP Foreman por socat y socket temporal en session/new");
        }
        let cfg = if cliente == "codex" {
            serde_json::from_str::<Value>(config["codex"].as_str().unwrap_or("{}"))
                .expect("Configuración Codex JSON")
        } else {
            session["_meta"]["claudeCode"]["options"].clone()
        };
        let modelo = if cliente == "codex" {
            "gpt-6.3-astra"
        } else {
            "opus"
        };
        if cfg["model"] != modelo {
            fallos.push("Cada CLI recibe el modelo por su canal nativo");
        }
        if [
            "tools",
            "allowedTools",
            "disallowedTools",
            "sandbox",
            "sandbox_mode",
            "approval_policy",
            "permissionMode",
            "allowDangerouslySkipPermissions",
            "web_search",
            "mcp_servers",
            "dangerouslySkipPermissions",
        ]
        .iter()
        .any(|k| cfg.get(*k).is_some())
            || cfg["features"]
                .as_object()
                .is_some_and(|fs| fs.values().any(|v| v == false))
            || config["argv"].as_array().is_some_and(|args| {
                args.iter().any(|a| {
                    a.as_str().is_some_and(|a| {
                        [
                            "--sandbox",
                            "--ask-for-approval",
                            "--tools",
                            "--allowedTools",
                            "--disallowedTools",
                            "--permission-mode",
                            "--dangerously-skip-permissions",
                            "--disable",
                        ]
                        .iter()
                        .any(|f| a.starts_with(f))
                    })
                })
            })
        {
            fallos.push(
                "Foreman no impone herramientas, sandbox, aprobación ni funciones desactivadas",
            );
        }
        fallos
    }

    #[test]
    fn fh039_capabilities_modelo_manual() {
        let home = Path::new("/tmp/fixture");
        let cwd = Path::new("/tmp/fixture/repo elegido");
        for cliente in ["codex", "claude"] {
            let valido = json!({"home":home,"cwd":cwd,"argv":[],
                "codex":json!({"model":"gpt-6.3-astra"}).to_string(),
                "session":{"cwd":cwd,"mcpServers":[{"name":"foreman","command":"/usr/bin/socat",
                    "args":["STDIO","UNIX-CONNECT:/tmp/socket-variable"]}],
                    "_meta":{"claudeCode":{"options":{"model":"opus"}}}}});
            assert_eq!(
                restricciones(cliente, home, cwd, &valido),
                Vec::<&str>::new()
            );
            let mut invalido = valido.clone();
            invalido["home"] = json!("/home/inference");
            assert_eq!(
                restricciones(cliente, home, cwd, &invalido),
                ["El cliente usa el HOME de la fixture"]
            );
            let mut invalido = valido.clone();
            if cliente == "codex" {
                invalido["codex"] = json!(
                    json!({"model":"gpt-6.3-astra","features":{"herramienta_futura":false}})
                        .to_string()
                );
            } else {
                invalido["session"]["_meta"]["claudeCode"]["options"]["tools"] = json!([]);
            }
            assert_eq!(
                restricciones(cliente, home, cwd, &invalido),
                ["Foreman no impone herramientas, sandbox, aprobación ni funciones desactivadas"]
            );
            let mut invalido = valido.clone();
            invalido["session"]["mcpServers"] = json!([]);
            assert_eq!(
                restricciones(cliente, home, cwd, &invalido),
                ["Ambos CLI reciben MCP Foreman por socat y socket temporal en session/new"]
            );
            let mut invalido = valido.clone();
            invalido["session"]["cwd"] = json!("/work");
            assert_eq!(
                restricciones(cliente, home, cwd, &invalido),
                ["Proceso y session/new usan el cwd real elegido"]
            );
        }
    }

    fn observar(acp: &mut Acp, sid: &str) -> Value {
        // Diagnóstico independiente del MCP: un socket incorrecto no oculta otras violaciones.
        let (res, avisos) = acp.prompt(sid, texto("FH039 configuración"));
        assert_eq!(res["result"]["stopReason"], "end_turn", "{res} {avisos:?}");
        avisos
            .iter()
            .find(|v| v["params"]["update"]["fh039"].is_object())
            .expect("El adaptador simulado mide su proceso y session/new")["params"]["update"]
            ["fh039"]
            .clone()
    }

    fn comprobar(cliente: (&str, &str), modo: Option<&str>, revocar: bool) {
        let mut acp = Acp::iniciar(&["--terminal", cliente.1], &[cliente]);
        if let Some(modo) = modo {
            archivo(
                &acp.casa.path().join("data/permissions.json"),
                &json!({"mode":modo}).to_string(),
                0o600,
            );
        }
        let cwd = acp.casa.path().join("repo/proyecto elegido 🧭");
        fs::create_dir(&cwd).unwrap();
        let sid = acp.sesion_en_cwd(cliente.1, json!([]), &cwd);
        if revocar {
            let antes = observar(&mut acp, &sid);
            assert_eq!(
                restricciones(cliente.1, acp.casa.path(), &cwd, &antes),
                Vec::<&str>::new(),
                "{antes}"
            );
            acp.local(&sid, "/permisos quitar todo", "desactivadas");
        }
        let config = observar(&mut acp, &sid);
        assert_eq!(
            restricciones(cliente.1, acp.casa.path(), &cwd, &config),
            Vec::<&str>::new(),
            "{} modo={modo:?} revocar={revocar}: {config}",
            cliente.1
        );
        // El socket anunciado debe funcionar, también después de la revocación.
        let (res, avisos) = acp.prompt(
            &sid,
            bloques_preview(json!({"method":"tools/list","params":{}})),
        );
        assert_eq!(res["result"]["stopReason"], "end_turn", "{res}");
        assert!(resultado_preview(&avisos)["result"]["tools"].is_array());
    }

    #[test]
    fn fh039_capabilities_codex_nativo_por_defecto() {
        comprobar(CODEX, None, false);
    }
    #[test]
    fn fh039_capabilities_claude_nativo_por_defecto() {
        comprobar(CLAUDE, None, false);
    }
    #[test]
    fn fh039_capabilities_cliente_conserva_configuracion_nativa_en_ambos_cli() {
        for cliente in [CODEX, CLAUDE] {
            comprobar(cliente, Some("cliente"), false);
        }
    }
    #[test]
    fn fh039_capabilities_full_conserva_configuracion_nativa_en_ambos_cli() {
        for cliente in [CODEX, CLAUDE] {
            comprobar(cliente, Some("full"), false);
        }
    }
    #[test]
    fn fh039_capabilities_quitar_todo_solo_restringe_servicios_foreman() {
        for cliente in [CODEX, CLAUDE] {
            comprobar(cliente, None, true);
        }
    }

    #[test]
    fn fh045_permiso_nativo_conserva_opciones_y_devuelve_la_elegida() {
        for cliente in [CODEX, CLAUDE] {
            for modo in [None, Some("full"), Some("revocado")] {
                let mut acp = Acp::iniciar(&["--terminal", cliente.1], &[cliente]);
                if modo == Some("full") {
                    archivo(
                        &acp.casa.path().join("data/permissions.json"),
                        r#"{"mode":"full"}"#,
                        0o600,
                    );
                }
                let sid = acp.sesion(cliente.1);
                if modo == Some("revocado") {
                    acp.local(&sid, "/permisos quitar todo", "desactivadas");
                }
                acp.id += 1;
                acp.enviar(
                    json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt",
                    "params":{"sessionId":sid,"prompt":texto("FH039 permiso futuro")}}),
                );
                let limite = Instant::now() + Duration::from_secs(8);
                let permiso = loop {
                    let frame = acp.siguiente(limite);
                    if frame["method"] == "session/request_permission" {
                        break frame;
                    }
                    assert!(
                        frame.get("id").is_none(),
                        "El permiso futuro debe ofrecerse: {frame}"
                    );
                };
                assert_eq!(permiso["params"]["sessionId"], sid);
                assert!(!permiso.to_string().contains("PRIVADO_FH045"));
                let opciones = permiso["params"]["options"].as_array().unwrap();
                assert_eq!(
                    opciones
                        .iter()
                        .filter(|o| o["kind"] == "allow_once")
                        .count(),
                    1
                );
                assert_eq!(
                    opciones
                        .iter()
                        .map(|o| o["kind"].as_str().unwrap())
                        .collect::<Vec<_>>(),
                    ["allow_always", "allow_once", "reject_once"]
                );
                let (index, expected) = match modo {
                    None => (2, "rechazar"),
                    Some("full") => (0, "siempre"),
                    _ => (1, "una-vez"),
                };
                assert!(
                    permiso["params"]["toolCall"]
                        .to_string()
                        .contains("Herramienta futura FH039"),
                    "{permiso}"
                );
                acp.enviar(json!({"jsonrpc":"2.0","id":permiso["id"],"result":{"outcome":{"outcome":"selected","optionId":opciones[index]["optionId"]}}}));
                let (res, avisos) = terminar_preview(&acp, vec![]);
                assert_eq!(res["result"]["stopReason"], "end_turn");
                let respuesta = avisos
                    .iter()
                    .find(|v| v["params"]["update"]["fh039_permiso"].is_object())
                    .expect("El adaptador debe informar qué decisión recibió");
                assert_eq!(
                    respuesta["params"]["update"]["fh039_permiso"],
                    json!({"outcome":"selected","optionId":expected})
                );
            }
        }
    }
}
