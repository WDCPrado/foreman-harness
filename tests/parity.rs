//! Un cambio de configuración en un CLI queda pendiente hasta llevarlo al otro o declararlo propio.
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Stdio},
};

struct Casa(tempfile::TempDir);
impl Casa {
    fn nueva() -> Self {
        let casa = Self(tempfile::tempdir().unwrap());
        casa.escribir(
            "data/profile.json",
            &json!({
                "name":"Persona ficticia", "occupation":"Diseño", "description":"Prueba local",
                "tools":[], "deliverables":"Texto", "kind":"custom", "obsidian":"none",
                "clients":["codex","claude"], "steps":[{"id":"entrega","label":"Entrega","tools":[]}]
            })
            .to_string(),
        );
        casa.escribir(".claude/settings.json", "{}");
        casa.escribir(".codex/config.toml", "sandbox_mode = \"workspace-write\"\n");
        casa
    }
    fn escribir(&self, ruta: &str, texto: &str) {
        let ruta = self.0.path().join(ruta);
        fs::create_dir_all(ruta.parent().unwrap()).unwrap();
        fs::set_permissions(ruta.parent().unwrap(), fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(&ruta, texto).unwrap();
        fs::set_permissions(ruta, fs::Permissions::from_mode(0o600)).unwrap();
    }
    fn fh(&self, args: &[&str]) -> (bool, Value, String) {
        let casa: &Path = self.0.path();
        let out = Command::new(env!("CARGO_BIN_EXE_fh"))
            .arg("parity")
            .args(args)
            .env_clear()
            .env("HOME", casa)
            .env("FH_HOME", casa.join("data"))
            .env("PATH", "/usr/bin")
            .env(
                "LD_LIBRARY_PATH",
                std::env::var_os("LD_LIBRARY_PATH").unwrap_or_default(),
            )
            .current_dir(casa)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        (
            out.status.success(),
            serde_json::from_slice(&out.stdout).unwrap_or_default(),
            String::from_utf8_lossy(&out.stderr).into(),
        )
    }
    fn pendientes(&self) -> Vec<String> {
        let (ok, salida, error) = self.fh(&[]);
        let ids: Vec<String> = salida["pending"]
            .as_array()
            .unwrap_or_else(|| panic!("{error}"))
            .iter()
            .map(|p| {
                format!(
                    "{} {}",
                    p["change"].as_str().unwrap(),
                    p["id"].as_str().unwrap()
                )
            })
            .collect();
        assert_eq!(ok, ids.is_empty());
        ids
    }
    fn aceptar(&self, id: &str, motivo: &str) -> bool {
        self.fh(&["--accept", &json!({"reviewed":{id:motivo}}).to_string()])
            .0
    }
}

#[test]
fn sin_activar_no_exige_nada_y_al_activar_acepta_lo_existente() {
    let casa = Casa::nueva();
    casa.escribir(".claude/skills/solo-claude/SKILL.md", "a");
    assert!(casa.pendientes().is_empty());
    assert!(casa.fh(&["--init"]).0);
    assert!(casa.pendientes().is_empty());
    assert!(!casa.fh(&["--init"]).0, "Repetirlo ocultaría lo pendiente");
}

#[test]
fn una_pieza_nueva_queda_pendiente_hasta_estar_en_ambos() {
    let casa = Casa::nueva();
    casa.fh(&["--init"]);
    casa.escribir(".claude/skills/informe/SKILL.md", "Pasos");
    casa.escribir(
        ".claude.json",
        r#"{"mcpServers":{"mi mapa":{"env":{"K":"PRIVADO"}}}}"#,
    );
    let esperado = ["added claude:mcp:mi mapa", "added claude:skill:informe"];
    assert_eq!(casa.pendientes(), esperado);
    assert_eq!(
        casa.pendientes(),
        esperado,
        "Consultar no la da por resuelta"
    );
    casa.escribir(".agents/skills/informe/SKILL.md", "Pasos");
    casa.escribir(
        ".codex/config.toml",
        "sandbox_mode = \"workspace-write\"\n[mcp_servers.\"mi mapa\".env]\nK = \"PRIVADO\"\n",
    );
    assert!(casa.pendientes().is_empty());
    casa.escribir(".agents/skills/informe/SKILL.md", "Pasos nuevos");
    assert_eq!(casa.pendientes(), ["changed codex:skill:informe"]);
    let estado = fs::read_to_string(casa.0.path().join("data/parity.json")).unwrap();
    assert!(!estado.contains("PRIVADO"));
}

#[test]
fn agregar_el_mcp_que_el_otro_cli_ya_tenia_no_queda_pendiente() {
    let casa = Casa::nueva();
    casa.escribir(
        ".claude.json",
        r#"{"mcpServers":{"mapa":{"url":"https://a.test"}}}"#,
    );
    casa.fh(&["--init"]);
    let config =
        "sandbox_mode = \"workspace-write\"\n[mcp_servers.mapa]\nurl = \"https://a.test\"\n";
    casa.escribir(".codex/config.toml", config);
    assert!(casa.pendientes().is_empty());
    casa.escribir(".codex/config.toml", &config.replace("a.test", "b.test"));
    assert_eq!(casa.pendientes(), ["changed codex:mcp:mapa"]);
}

#[test]
fn agentes_equivalentes_se_resuelven_al_editar_los_dos() {
    let casa = Casa::nueva();
    casa.escribir(".claude/agents/revisor.md", "v1");
    casa.escribir(".codex/agents/revisor.toml", "v1 toml");
    casa.fh(&["--init"]);
    casa.escribir(".codex/agents/revisor.toml", "v2 toml");
    assert_eq!(casa.pendientes(), ["changed codex:agent:revisor"]);
    casa.escribir(".claude/agents/revisor.md", "v2");
    assert!(casa.pendientes().is_empty());
    fs::remove_file(casa.0.path().join(".claude/agents/revisor.md")).unwrap();
    assert_eq!(casa.pendientes(), ["removed claude:agent:revisor"]);
}

#[test]
fn un_hook_se_resuelve_al_declarar_sus_dos_adaptaciones() {
    let casa = Casa::nueva();
    casa.fh(&["--init"]);
    let hook = |cmd: &str| {
        json!({"hooks":{"Stop":[{"hooks":[{"type":"command","command":cmd}]}]}}).to_string()
    };
    casa.escribir(".claude/settings.json", &hook("revisa"));
    assert!(casa.pendientes()[0].starts_with("added claude:hook:Stop:"));
    casa.escribir(
        "data/shared-hooks.json",
        &json!({"revision":{"claude":{"event":"Stop","command":"revisa"},"codex":{"event":"Stop","command":"revisa --codex"}}}).to_string(),
    );
    assert_eq!(casa.pendientes(), ["added claude:hook:revision"]);
    casa.escribir(".codex/hooks.json", &hook("revisa --codex"));
    assert!(casa.pendientes().is_empty());
}

#[test]
fn un_permiso_exige_un_motivo_y_oculta_credenciales() {
    let casa = Casa::nueva();
    casa.fh(&["--init"]);
    casa.escribir(
        ".claude/settings.json",
        r#"{"permissions":{"allow":["Bash(git push:*)","Bash(PGPASS=abc123 psql)","Bash(X=\"a abc123\" run)","Bash(mysql -pabc123)"]}}"#,
    );
    let ids = casa.pendientes();
    assert_eq!(ids.len(), 4);
    let id = ids.iter().find(|id| id.contains(":Bash:git#")).unwrap();
    let id = id.strip_prefix("added ").unwrap();
    assert!(!casa.aceptar(id, " "));
    assert!(!casa.aceptar("claude:permission:allow:otro", "motivo"));
    assert_eq!(casa.pendientes().len(), 4);
    casa.aceptar(id, "Equivale a la regla git push de Codex");
    assert_eq!(casa.pendientes().len(), 3);
    let estado = fs::read_to_string(casa.0.path().join("data/parity.json")).unwrap();
    assert!(!(ids.concat() + &estado).contains("abc123"));
    casa.escribir(".claude/settings.json", "{}");
    assert_eq!(casa.pendientes(), [format!("removed {id}")]);
}

#[test]
fn ampliar_un_permiso_de_codex_en_cualquier_formato_queda_pendiente() {
    let casa = Casa::nueva();
    let regla = |patron: &str, decision: &str| {
        format!("prefix_rule(\n  pattern = [\n    {patron},\n  ],\n  decision = \"{decision}\",\n  justification = \"a ) b\",\n)\n")
    };
    let git = regla("\"git\", \"status\"", "allow");
    casa.escribir(".codex/rules/default.rules", &git);
    let base =
        "sandbox_mode = \"workspace-write\"\n[mcp_servers.m]\nurl = \"u\"\n[hooks.state]\nx = 1\n";
    casa.escribir(".codex/config.toml", base);
    casa.fh(&["--init"]);

    casa.escribir(
        ".codex/rules/default.rules",
        &format!("{git}\n# Otra regla\n{}", regla("\"rm\"", "allow")),
    );
    let ids = casa.pendientes();
    assert_eq!(ids.len(), 1, "La regla anterior no cambió: {ids:?}");
    assert!(ids[0].starts_with("added codex:permission:rule:rm#"));
    casa.escribir(
        ".codex/rules/default.rules",
        &regla("\"git\", \"push\"", "allow"),
    );
    assert_eq!(casa.pendientes().len(), 2, "Sale una regla y entra otra");
    casa.escribir(".codex/rules/default.rules", &git);

    for (extra, id) in [
        (
            "[sandbox_workspace_write]\nnetwork_access = true\n",
            "added codex:permission:sandbox_workspace_write",
        ),
        (
            "[permissions.todo.filesystem]\n\"/\" = \"write\"\n",
            "added codex:permission:permissions",
        ),
        (
            "[mcp_servers.m.tools.borrar]\napproval_mode = \"approve\"\n",
            "added codex:permission:mcp_servers:m",
        ),
        (
            "[[hooks.Stop]]\nmatcher = \"x\"\n",
            "added codex:hook:config.toml",
        ),
        ("[features]\nhooks = false\n", "added codex:hook:features"),
        (
            "[otra]\nx = \"[a\" # ver [nota\n[sandbox_workspace_write]\nnetwork_access = true\n",
            "added codex:permission:sandbox_workspace_write",
        ),
    ] {
        casa.escribir(".codex/config.toml", &format!("{base}{extra}"));
        assert_eq!(casa.pendientes(), [id]);
    }
    casa.escribir(".codex/config.toml", &base.replace("x = 1", "x = 2"));
    assert!(
        casa.pendientes().is_empty(),
        "La confianza de un hook no es configuración"
    );
    casa.escribir(".codex/config.toml", &base.replace("\"u\"", "\"otra\""));
    assert_eq!(
        casa.pendientes(),
        Vec::<String>::new(),
        "El MCP propio puede cambiar"
    );
}

#[test]
fn lo_propio_no_vuelve_a_pedirse_y_lo_compartido_debe_quedar_igual() {
    let casa = Casa::nueva();
    casa.escribir(".claude/skills/comun/SKILL.md", "v1");
    casa.escribir(".codex/skills/comun/SKILL.md", "v1");
    casa.fh(&["--init"]);
    casa.escribir(".claude/skills/propia/SKILL.md", "v1");
    casa.aceptar("claude:skill:propia", "Usa una función exclusiva de Claude");
    casa.escribir(".claude/skills/propia/SKILL.md", "v2");
    assert!(casa.pendientes().is_empty());
    casa.escribir(".claude/skills/comun/SKILL.md", "A");
    casa.escribir(".codex/skills/comun/SKILL.md", "B");
    assert_eq!(
        casa.pendientes().len(),
        2,
        "Editar ambas no basta si difieren"
    );
    casa.escribir(".codex/skills/comun/SKILL.md", "A");
    assert!(casa.pendientes().is_empty());
    casa.escribir(
        ".claude/settings.json",
        r#"{"enabledPlugins":{"p@m":true}}"#,
    );
    assert_eq!(casa.pendientes(), ["added claude:plugin:p@m"]);
    casa.escribir(".codex/config.toml", "[plugins.\"p@m\"]\nenabled = true\n");
    assert_eq!(casa.pendientes(), ["removed codex:permission:sandbox_mode"]);
}

#[test]
fn cambiar_el_filtro_de_un_hook_declarado_queda_pendiente() {
    let casa = Casa::nueva();
    let hook = |filtro: &str| {
        json!({"hooks":{"PreToolUse":[{"matcher":filtro,"hooks":[{"type":"command","command":"guarda"}]}]}}).to_string()
    };
    casa.escribir(
        "data/shared-hooks.json",
        r#"{"guarda":{"claude":{"event":"PreToolUse","command":"guarda"},"codex":{"event":"PreToolUse","command":"guarda"}}}"#,
    );
    casa.escribir(".claude/settings.json", &hook("Bash"));
    casa.escribir(".codex/hooks.json", &hook("Bash"));
    casa.fh(&["--init"]);
    casa.escribir(".claude/settings.json", &hook("Nada"));
    assert_eq!(casa.pendientes(), ["changed claude:hook:guarda"]);
}

#[test]
fn dos_sesiones_que_aceptan_a_la_vez_conservan_ambas_respuestas() {
    let casa = Casa::nueva();
    casa.fh(&["--init"]);
    for i in 0..8 {
        casa.escribir(&format!(".claude/skills/s{i}/SKILL.md"), "x");
    }
    std::thread::scope(|hilos| {
        for i in 0..8 {
            let casa = &casa;
            hilos.spawn(move || casa.aceptar(&format!("claude:skill:s{i}"), "Propia"));
        }
    });
    assert!(casa.pendientes().is_empty());
}

#[test]
fn una_configuracion_ilegible_falla_sin_cambiar_la_referencia() {
    let casa = Casa::nueva();
    casa.escribir(
        ".claude/settings.json",
        r#"{"permissions":{"allow":["Read"]}}"#,
    );
    casa.fh(&["--init"]);
    let estado = || fs::read_to_string(casa.0.path().join("data/parity.json")).unwrap();
    let antes = estado();
    casa.escribir(".claude/settings.json", r#"{"token":"PRIVADO"#);
    let (ok, _, error) = casa.fh(&[]);
    assert!(
        !ok && error.contains("settings.json") && !error.contains("PRIVADO"),
        "{error}"
    );
    assert_eq!(estado(), antes);
}
