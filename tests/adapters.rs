//! Diagnóstico de adaptaciones Foreman, con HOME ficticio y sin ejecutar hooks.
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Stdio},
};

// Modelo manual: por cada cliente del perfil hay una fila; missing no vacío
// implica ok=false y salida no cero. El test de cada caso verifica además el
// faltante concreto, sin imponer qué otras adaptaciones necesita ese cliente.
fn restricciones_diagnostico(clientes: &[&str], salida: &Value, exito: bool) -> Vec<&'static str> {
    let mut fallos = vec![];
    let Some(filas) = salida["adapters"].as_array() else {
        return vec!["El diagnóstico devuelve la lista de adaptaciones"];
    };
    if filas.len() != clientes.len()
        || clientes
            .iter()
            .any(|c| filas.iter().filter(|f| f["client"] == *c).count() != 1)
    {
        fallos.push("Solo se diagnostican los clientes del perfil");
    }
    if filas.iter().any(|f| {
        !f["missing"]
            .as_array()
            .is_some_and(|m| m.iter().all(Value::is_string))
    }) {
        fallos.push("Los faltantes son identificadores textuales");
    }
    let completo = filas
        .iter()
        .all(|f| f["missing"].as_array().is_some_and(Vec::is_empty));
    if salida["ok"] != completo || exito != completo {
        fallos.push("Los faltantes determinan ok y el código de salida");
    }
    fallos
}

#[test]
fn modelo_manual_del_diagnostico_de_adaptaciones() {
    assert_eq!(
        restricciones_diagnostico(
            &["codex"],
            &json!({"ok":false,"adapters":[{"client":"codex","missing":["hook"]}]}),
            false
        ),
        Vec::<&str>::new()
    );
    assert_eq!(
        restricciones_diagnostico(
            &["claude"],
            &json!({"ok":true,"adapters":[{"client":"claude","missing":[]}]}),
            true
        ),
        Vec::<&str>::new()
    );
    assert_eq!(
        restricciones_diagnostico(
            &["codex"],
            &json!({"ok":true,"adapters":[{"client":"codex","missing":["hook"]}]}),
            true
        ),
        ["Los faltantes determinan ok y el código de salida"]
    );
}

fn escribir(ruta: &Path, contenido: &str, modo: u32) {
    fs::write(ruta, contenido).unwrap();
    fs::set_permissions(ruta, fs::Permissions::from_mode(modo)).unwrap();
}

struct Fixture {
    casa: tempfile::TempDir,
}
impl Fixture {
    fn nueva(clientes: &[&str], nativo: bool) -> Self {
        let casa = tempfile::tempdir().unwrap();
        for dir in ["data", "bin", "repo", ".codex", ".claude"] {
            let ruta = casa.path().join(dir);
            fs::create_dir_all(&ruta).unwrap();
            fs::set_permissions(ruta, fs::Permissions::from_mode(0o700)).unwrap();
        }
        escribir(
            &casa.path().join("data/profile.json"),
            &json!({
                "name":"Persona ficticia", "occupation":"Diseño", "description":"Prueba local",
                "tools":[], "deliverables":"Texto", "kind":"custom", "obsidian":"none",
                "clients":clientes, "steps":[{"id":"entrega","label":"Entrega","tools":[]}]
            })
            .to_string(),
            0o600,
        );
        if nativo {
            fs::create_dir_all(casa.path().join("data/native/bin")).unwrap();
            for dir in ["data/native", "data/native/bin"] {
                fs::set_permissions(casa.path().join(dir), fs::Permissions::from_mode(0o700))
                    .unwrap();
            }
        }
        // Si el diagnóstico ejecutase un hook, este fh ficticio dejaría evidencia.
        escribir(
            &casa.path().join("bin/fh"),
            "#!/bin/sh\nprintf ejecutado > \"$HOME/hook-ejecutado\"\n",
            0o700,
        );
        for ruta in [
            ".codex/auth.json",
            ".claude/.credentials.json",
            "data/nota-privada.txt",
        ] {
            escribir(
                &casa.path().join(ruta),
                "PRIVADO_FICTICIO_NO_PUBLICAR",
                0o600,
            );
        }
        Self { casa }
    }
    fn hook(&self, cliente: &str, comando: &str) {
        let ruta = if cliente == "codex" {
            ".codex/hooks.json"
        } else {
            ".claude/settings.json"
        };
        escribir(
            &self.casa.path().join(ruta),
            &json!({"hooks":{
                "UserPromptSubmit":[{"hooks":[{"type":"command","command":comando}]}]
            }})
            .to_string(),
            0o600,
        );
    }
    fn diagnostico(&self, clientes: &[&str]) -> Value {
        let casa = self.casa.path();
        let out = Command::new(env!("CARGO_BIN_EXE_fh"))
            .args(["doctor", "--adapters"])
            .env_clear()
            .env("HOME", casa)
            .env("FH_HOME", casa.join("data"))
            .env("PATH", casa.join("bin"))
            .env("XDG_CONFIG_HOME", casa.join("config"))
            .env("XDG_DATA_HOME", casa.join("share"))
            .env("XDG_CACHE_HOME", casa.join("cache"))
            .env(
                "LD_LIBRARY_PATH",
                std::env::var_os("LD_LIBRARY_PATH").unwrap_or_default(),
            )
            .current_dir(casa.join("repo"))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            !casa.join("hook-ejecutado").exists(),
            "Doctor no ejecuta hooks"
        );
        for bytes in [&out.stdout, &out.stderr] {
            assert!(!String::from_utf8_lossy(bytes).contains("PRIVADO_FICTICIO_NO_PUBLICAR"));
        }
        let salida: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|_| {
            panic!(
                "Doctor debe devolver JSON: stdout={} stderr={}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
        });
        assert_eq!(
            restricciones_diagnostico(clientes, &salida, out.status.success()),
            Vec::<&str>::new(),
            "{salida}"
        );
        salida
    }
}
fn falta(salida: &Value, cliente: &str, identificador: &str) -> bool {
    salida["adapters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["client"] == cliente)
        .unwrap()["missing"]
        .as_array()
        .unwrap()
        .contains(&json!(identificador))
}

#[test]
fn cada_cliente_reporta_hook_ausente_rechaza_el_del_otro_y_reconoce_el_correcto() {
    for (cliente, incorrecto, correcto) in [
        ("codex", "fh hook", "fh hook --codex"),
        ("claude", "fh hook --codex", "fh hook"),
    ] {
        let fixture = Fixture::nueva(&[cliente], false);
        assert!(falta(&fixture.diagnostico(&[cliente]), cliente, "hook"));
        fixture.hook(cliente, incorrecto);
        assert!(
            falta(&fixture.diagnostico(&[cliente]), cliente, "hook"),
            "Un hook del otro cliente no adapta {cliente}"
        );
        fixture.hook(cliente, correcto);
        assert_eq!(fixture.diagnostico(&[cliente])["ok"], true);
        assert!(
            !falta(&fixture.diagnostico(&[cliente]), cliente, "hook"),
            "Corregir el hook quita ese faltante"
        );
    }
}

#[test]
fn modo_nativo_reporta_lanzador_ausente_para_ambos_clientes_del_perfil() {
    let fixture = Fixture::nueva(&["codex", "claude"], true);
    fixture.hook("codex", "fh hook --codex");
    fixture.hook("claude", "fh hook");
    let salida = fixture.diagnostico(&["codex", "claude"]);
    for cliente in ["codex", "claude"] {
        assert!(
            falta(&salida, cliente, "adapter"),
            "Falta el lanzador nativo de {cliente}: {salida}"
        );
        assert!(
            !falta(&salida, cliente, "hook"),
            "El hook correcto no figura como faltante"
        );
    }
}

#[test]
fn hooks_respetan_comillas_path_y_wrapper_sin_ejecutarlos() {
    let f = Fixture::nueva(&["claude"], false);
    for (command, installed) in [
        ("\"$HOME/bin/fh\" hook", true),
        ("'${HOME}/bin/fh' hook", false),
        ("'' fh hook", false),
        ("/inexistente/fh hook", false),
        ("flujo-log hook foreman -- fh hook", false),
    ] {
        f.hook("claude", command);
        assert_eq!(
            !falta(&f.diagnostico(&["claude"]), "claude", "hook"),
            installed,
            "{command}"
        );
    }
    escribir(
        &f.casa.path().join("bin/flujo-log"),
        "#!/bin/sh\nexit 99\n",
        0o700,
    );
    f.hook("claude", "flujo-log hook foreman -- fh hook");
    assert_eq!(f.diagnostico(&["claude"])["ok"], true);
    fs::remove_file(f.casa.path().join("bin/fh")).unwrap();
    f.hook("claude", "fh hook");
    assert!(falta(&f.diagnostico(&["claude"]), "claude", "hook"));
}

#[test]
fn configuraciones_desactivadas_enlaces_fifo_y_archivos_grandes_no_instalan_hook() {
    let f = Fixture::nueva(&["claude"], false);
    let path = f.casa.path().join(".claude/settings.json");
    f.hook("claude", "fh hook");
    let mut v: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    v["disableAllHooks"] = json!(true);
    escribir(&path, &v.to_string(), 0o600);
    assert!(falta(&f.diagnostico(&["claude"]), "claude", "hook"));
    fs::remove_file(&path).unwrap();
    let name = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: name conserva una cadena C válida durante mkfifo.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    assert!(falta(&f.diagnostico(&["claude"]), "claude", "hook"));
    fs::remove_file(&path).unwrap();
    f.hook("claude", "fh hook");
    let target = f.casa.path().join("saved.json");
    fs::rename(&path, &target).unwrap();
    std::os::unix::fs::symlink(target, &path).unwrap();
    assert!(falta(&f.diagnostico(&["claude"]), "claude", "hook"));
    fs::remove_file(&path).unwrap();
    escribir(&path, &" ".repeat(1024 * 1024 + 1), 0o600);
    assert!(falta(&f.diagnostico(&["claude"]), "claude", "hook"));
}

#[test]
fn adaptadores_ficticios_y_oficiales_distinguen_instalacion_completa_y_parcial() {
    let f = Fixture::nueva(&["codex", "claude"], true);
    f.hook("codex", "fh hook --codex");
    f.hook("claude", "fh hook");
    let native = f.casa.path().join("data/native");
    escribir(&native.join("bin/codex-acp"), "#!/bin/sh\nexit 99\n", 0o755);
    let partial = f.diagnostico(&["codex", "claude"]);
    assert!(!falta(&partial, "codex", "adapter"));
    assert!(falta(&partial, "claude", "adapter"));
    escribir(
        &native.join("bin/claude-agent-acp"),
        "#!/bin/sh\nexit 99\n",
        0o755,
    );
    assert_eq!(f.diagnostico(&["codex", "claude"])["ok"], true);
    fs::set_permissions(
        native.join("bin/codex-acp"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(falta(
        &f.diagnostico(&["codex", "claude"]),
        "codex",
        "adapter"
    ));
    fs::set_permissions(
        native.join("bin/codex-acp"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    escribir(&native.join(".foreman"), "", 0o600);
    for adapter in ["codex-acp", "claude-agent-acp"] {
        let dir = native
            .join("node_modules/@agentclientprotocol")
            .join(adapter)
            .join("dist");
        fs::create_dir_all(&dir).unwrap();
        escribir(&dir.join("index.js"), "// ficticio", 0o600);
    }
    assert_eq!(f.diagnostico(&["codex", "claude"])["ok"], true);
    for (client, adapter) in [("codex", "codex-acp"), ("claude", "claude-agent-acp")] {
        let entry = native
            .join("node_modules/@agentclientprotocol")
            .join(adapter)
            .join("dist/index.js");
        fs::remove_file(&entry).unwrap();
        assert!(falta(
            &f.diagnostico(&["codex", "claude"]),
            client,
            "adapter"
        ));
        escribir(&entry, "// ficticio", 0o600);
    }
}
