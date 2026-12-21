mod fh038_capabilities {
    use super::*;

    // Modelo manual (tabla, sin optimización): cliente conserva herramientas
    // nativas y pide aprobación; full y cliente revocado conservan las restricciones
    // actuales. En todos los casos Foreman sigue conectado por socat, sin skip.
    fn restricciones(cliente: &str, libre: bool, configuracion: &Value) -> Vec<&'static str> {
        let mut fallos = vec![];
        if cliente == "claude" {
            let session = &configuracion["session"];
            let options = &session["_meta"]["claudeCode"]["options"];
            if options["allowDangerouslySkipPermissions"] == true
                || options["permissionMode"] == "bypassPermissions"
            {
                fallos.push("Claude no omite la aprobación");
            }
            if libre {
                if options.get("tools").is_some() || options["permissionMode"] != "default" {
                    fallos.push("Cliente conserva las herramientas predeterminadas de Claude");
                }
            } else {
                let tools = options["tools"].as_array();
                if !tools.is_some_and(|ts| {
                    !ts.iter().any(|t| {
                        ["Bash", "Read", "Write", "Edit", "WebFetch", "WebSearch"]
                            .iter()
                            .any(|r| t == r)
                    })
                }) {
                    fallos.push("Claude restringe las herramientas de riesgo");
                }
            }
            if !options["allowedTools"]
                .as_array()
                .is_some_and(|ts| ts.contains(&json!("mcp__foreman__*")))
                || !session["mcpServers"].as_array().is_some_and(|ss| {
                    ss.iter().any(|s| {
                        s["name"] == "foreman"
                            && s["command"] == "/usr/bin/socat"
                            && s["args"] == json!(["STDIO", "UNIX-CONNECT:/run/foreman.sock"])
                    })
                })
            {
                fallos.push("Claude conserva MCP Foreman autorizado por socat");
            }
        } else {
            let cfg: Value = serde_json::from_str(configuracion["codex"].as_str().unwrap_or("{}"))
                .expect("Configuración Codex JSON");
            if libre {
                if cfg["approval_policy"] != "on-request"
                    || cfg.get("web_search").is_some()
                    || cfg["features"]
                        .as_object()
                        .is_some_and(|fs| fs.values().any(|v| v == false))
                {
                    fallos.push("Cliente conserva las capacidades de Codex y solicita aprobación");
                }
            } else if cfg["approval_policy"] != "never"
                || cfg["web_search"] != "disabled"
                || [
                    "shell_tool",
                    "unified_exec",
                    "view_image",
                    "apps",
                    "browser_use",
                ]
                .iter()
                .any(|f| cfg["features"][*f] != false)
            {
                fallos.push("Codex restringe las herramientas de riesgo");
            }
            if cfg["sandbox_mode"] != "read-only"
                || cfg["mcp_servers"]["foreman"]["command"] != "/usr/bin/socat"
                || cfg["mcp_servers"]["foreman"]["args"]
                    != json!(["STDIO", "UNIX-CONNECT:/run/foreman.sock"])
            {
                fallos.push("Codex conserva sandbox de lectura y MCP Foreman");
            }
        }
        fallos
    }

    #[test]
    fn fh038_capabilities_modelo_manual() {
        let valido = json!({"codex":json!({"approval_policy":"on-request", "sandbox_mode":"read-only",
            "mcp_servers":{"foreman":{"command":"/usr/bin/socat","args":["STDIO","UNIX-CONNECT:/run/foreman.sock"]}}}).to_string()});
        assert_eq!(restricciones("codex", true, &valido), Vec::<&str>::new());
        let mut cfg: Value = serde_json::from_str(valido["codex"].as_str().unwrap()).unwrap();
        cfg["features"] = json!({"shell_tool":false});
        assert_eq!(
            restricciones("codex", true, &json!({"codex":cfg.to_string()})),
            ["Cliente conserva las capacidades de Codex y solicita aprobación"]
        );
    }

    fn observar(acp: &mut Acp, sid: &str) -> Value {
        // Solo MCP Foreman sobre socket local: la fixture mantiene --unshare-net.
        let servidor_ficticio = json!({"url":"http://127.0.0.1:1/no-conectar"});
        let _catalogo = catalogo_preview(acp, sid, &servidor_ficticio);
        let (res, avisos) = acp.prompt(
            sid,
            bloques_preview(json!({"method":"tools/list","params":{}})),
        );
        assert_eq!(res["result"]["stopReason"], "end_turn", "{res}");
        assert!(resultado_preview(&avisos)["result"]["tools"].is_array());
        avisos
            .iter()
            .find(|v| v["params"]["update"]["fh035"].is_object())
            .unwrap()["params"]["update"]["fh035"]["configuracion"]
            .clone()
    }

    fn comprobar(cliente: (&str, &str), modo: &str, revocar: bool) {
        let mut acp = Acp::iniciar(&["--terminal", cliente.1], &[cliente]);
        archivo(
            &acp.casa.path().join("data/permissions.json"),
            &json!({"mode":modo}).to_string(),
            0o600,
        );
        let sid = acp.sesion(cliente.1);
        if revocar {
            // Arranca primero en cliente; la revocación debe afectar al siguiente proceso.
            let _ = observar(&mut acp, &sid);
            acp.local(&sid, "/permisos quitar todo", "desactivadas");
        }
        let configuracion = observar(&mut acp, &sid);
        assert_eq!(
            restricciones(cliente.1, modo == "cliente" && !revocar, &configuracion),
            Vec::<&str>::new(),
            "{} {modo} revocar={revocar}: {configuracion}",
            cliente.1
        );
    }

    #[test]
    fn fh038_capabilities_cliente_codex_conserva_herramientas_nativas() {
        comprobar(CODEX, "cliente", false);
    }
    #[test]
    fn fh038_capabilities_cliente_claude_conserva_herramientas_nativas() {
        comprobar(CLAUDE, "cliente", false);
    }
    #[test]
    fn fh038_capabilities_full_conserva_restricciones_actuales_en_ambos_cli() {
        for cliente in [CODEX, CLAUDE] {
            comprobar(cliente, "full", false);
        }
    }
    #[test]
    fn fh038_capabilities_quitar_todo_restringe_riesgo_en_ambos_cli() {
        for cliente in [CODEX, CLAUDE] {
            comprobar(cliente, "cliente", true);
        }
    }
}
