// FH045 · Tabla de decisión, sin objetivo numérico, para ambos clientes:
// /mcp sin servidores -> cliente activo y ayuda login/local;
// /hooks -> nombres de ambos CLI y estado estático de hooks ausentes;
// login con --flag o nombre;cmd -> uso, sin consentimiento ni ejecución;
// quitar todo + login demo -> bloqueo, sin consentimiento ni ejecución.
// Solo las entradas inválidas o revocadas llegan a login. HOME ficticio,
// red aislada y CLI reales enmascarados por Acp::iniciar.
fn comandos_fh045_restricciones(
    caso: &str,
    cliente: &str,
    respuesta: &Value,
    avisos: &[Value],
    adaptador: bool,
    proceso: bool,
) -> Vec<&'static str> {
    let mensaje = avisos
        .iter()
        .filter_map(|a| a["params"]["update"]["content"]["text"].as_str())
        .collect::<String>()
        .to_lowercase();
    let mut errores = vec![];
    if respuesta["result"]["stopReason"] != "end_turn" {
        errores.push("El comando termina localmente");
    }
    if avisos
        .iter()
        .any(|a| a["method"] == "session/request_permission")
    {
        errores.push("El comando no pide permisos");
    }
    if adaptador
        || proceso
        || avisos.iter().any(|a| {
            a["method"]
                .as_str()
                .is_some_and(|m| m.starts_with("terminal/"))
        })
    {
        errores.push("El comando no ejecuta adaptadores, CLI, hooks ni terminales");
    }
    match caso {
        "mcp" => {
            if !mensaje.contains(cliente) {
                errores.push("MCP identifica el cliente activo");
            }
            if !mensaje.contains("/mcp login") || !mensaje.contains("/mcp local") {
                errores.push("MCP ofrece login y local aunque no haya servidores de sesión");
            }
        }
        "hooks" => {
            if !mensaje.contains("codex") || !mensaje.contains("claude") {
                errores.push("Hooks identifica ambos CLI");
            }
            if !mensaje.contains("hook")
                || !["pendiente", "ausente", "sin configurar", "missing", "falta"]
                    .iter()
                    .any(|estado| mensaje.contains(estado))
            {
                errores.push("Hooks informa el estado estático de la configuración ausente");
            }
        }
        "invalido" => {
            if !mensaje.contains("/mcp login") {
                errores.push("El login inválido muestra su ayuda de uso");
            }
        }
        "revocado" => {
            if ![
                "desactivad",
                "denegad",
                "no permit",
                "sin permiso",
                "bloquead",
            ]
            .iter()
            .any(|estado| mensaje.contains(estado))
            {
                errores.push("Revocar todo impide iniciar sesión MCP");
            }
        }
        _ => panic!("Clase de decisión desconocida"),
    }
    errores
}

#[test]
fn comandos_fh045_modelo_manual_de_comandos_locales() {
    let fin = json!({"result":{"stopReason":"end_turn"}});
    for (caso, mensaje) in [
        ("mcp", "Cliente codex · /mcp login <nombre> · /mcp local"),
        (
            "hooks",
            "Codex CLI: hook pendiente. Claude Code CLI: hook pendiente.",
        ),
        ("invalido", "Uso: /mcp login <nombre>"),
        ("revocado", "Conexiones MCP desactivadas en este chat."),
    ] {
        let avisos = [json!({"params":{"update":{"content":{"text":mensaje}}}})];
        if comandos_fh045_restricciones(caso, "codex", &fin, &avisos, false, false)
            != Vec::<&str>::new()
        {
            panic!("Preparación inválida: ejemplo manual {caso}");
        }
    }
    let avisos = [json!({"params":{"update":{"content":{"text":"Uso: /mcp login"}}}})];
    if comandos_fh045_restricciones("invalido", "claude", &fin, &avisos, true, false)
        != vec!["El comando no ejecuta adaptadores, CLI, hooks ni terminales"]
    {
        panic!("Preparación inválida: el modelo debe detectar una ejecución");
    }
    if comandos_fh045_restricciones("invalido", "codex", &fin, &[], false, false)
        != vec!["El login inválido muestra su ayuda de uso"]
    {
        panic!("Preparación inválida: falta la ayuda de uso");
    }
    let mut permiso = avisos.to_vec();
    permiso.push(json!({"method":"session/request_permission"}));
    if comandos_fh045_restricciones("invalido", "codex", &fin, &permiso, false, false)
        != vec!["El comando no pide permisos"]
    {
        panic!("Preparación inválida: el modelo debe detectar consentimiento");
    }
}

fn comandos_fh045_ejecutar(cliente: &str, caso: &str, comando: &str) {
    let mut acp = Acp::iniciar(&[], &[CODEX, CLAUDE]);
    // Cualquier intento de lanzar CLI/terminal/hook por PATH solo deja una marca.
    // No se invoca ningún login válido con conexiones habilitadas.
    let marca = acp.casa.path().join("ejecucion-fh045");
    for nombre in [
        "codex",
        "claude",
        "x-terminal-emulator",
        "xdg-terminal-exec",
        "sh",
        "bash",
    ] {
        archivo(
            &acp.casa.path().join(nombre),
            &format!("#!/usr/bin/python3\nfrom pathlib import Path\nPath({}).touch()\nraise SystemExit(1)\n", json!(marca)),
            0o700,
        );
    }
    let sid = acp.sesion("codex");
    if cliente == "claude" {
        seleccionar(&mut acp, &sid, "session/set_model", "claude");
    }
    assert!(
        !acp.leyo_adaptador(),
        "Seleccionar cliente no lanza adaptadores"
    );
    if caso == "revocado" {
        acp.local(&sid, "/permisos quitar todo", "desactivadas");
    }
    acp.id += 1;
    acp.enviar(
        json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt",
        "params":{"sessionId":sid,"prompt":texto(comando)}}),
    );
    let limite = Instant::now() + Duration::from_secs(8);
    let mut avisos = vec![];
    let respuesta = loop {
        let evento = acp.siguiente(limite);
        if evento.get("method").is_some() {
            let solicitud = evento.get("id").is_some();
            avisos.push(evento);
            // Nunca se concede consentimiento ni se atiende una terminal.
            if solicitud {
                break Value::Null;
            }
        } else if evento["id"] == acp.id {
            break evento;
        }
    };
    assert_eq!(
        comandos_fh045_restricciones(
            caso,
            cliente,
            &respuesta,
            &avisos,
            acp.leyo_adaptador(),
            marca.exists()
        ),
        Vec::<&str>::new(),
        "{cliente} {comando}: {respuesta} {avisos:?}"
    );
}

macro_rules! comandos_fh045_clientes {
    ($codex:ident, $claude:ident, $caso:literal, $comando:literal) => {
        #[test]
        fn $codex() {
            comandos_fh045_ejecutar("codex", $caso, $comando);
        }
        #[test]
        fn $claude() {
            comandos_fh045_ejecutar("claude", $caso, $comando);
        }
    };
}
comandos_fh045_clientes!(
    comandos_fh045_codex_mcp_sin_servidores_muestra_cliente_login_y_local,
    comandos_fh045_claude_mcp_sin_servidores_muestra_cliente_login_y_local,
    "mcp",
    "/mcp"
);
comandos_fh045_clientes!(
    comandos_fh045_codex_hooks_muestra_ambos_cli_y_estado_sin_ejecutar,
    comandos_fh045_claude_hooks_muestra_ambos_cli_y_estado_sin_ejecutar,
    "hooks",
    "/hooks"
);
comandos_fh045_clientes!(
    comandos_fh045_codex_login_flag_muestra_uso_sin_permisos_ni_procesos,
    comandos_fh045_claude_login_flag_muestra_uso_sin_permisos_ni_procesos,
    "invalido",
    "/mcp login --flag"
);
comandos_fh045_clientes!(
    comandos_fh045_codex_login_separador_muestra_uso_sin_permisos_ni_procesos,
    comandos_fh045_claude_login_separador_muestra_uso_sin_permisos_ni_procesos,
    "invalido",
    "/mcp login nombre;cmd"
);
comandos_fh045_clientes!(
    comandos_fh045_codex_revocar_todo_impide_login_demo,
    comandos_fh045_claude_revocar_todo_impide_login_demo,
    "revocado",
    "/mcp login demo"
);

#[test]
fn comandos_fh045_mcp_solo_acepta_un_bloque_publico() {
    let mut acp = Acp::iniciar(&[], &[CODEX]);
    let sid = acp.sesion("codex");
    for blocks in [
        json!([{"type":"text","text":"/mcp","annotations":{"audience":"assistant"}}]),
        json!([{"type":"text","text":"/mcp","annotations":{"audience":["assistant"]}}]),
        json!([{"type":"text","text":"/m"},{"type":"text","text":"cp"}]),
    ] {
        let (_, updates) = acp.prompt(&sid, blocks);
        assert!(json!(updates).to_string().contains("independiente"));
        assert!(!acp.leyo_adaptador());
    }
}
