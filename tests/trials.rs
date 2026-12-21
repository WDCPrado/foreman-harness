use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

// Modelo de decisión FH040, sin función objetivo:
// candidato local + ningún trial fiable => link/adopt rechazan, sin enlaces.
// trial con candidato, nombre seguro y casos normal+raro, sin credenciales
// => éxito, observe, active=[]; nunca se publican prompts ni respuestas.
// entrada incompleta/insegura => rechazo antes de invocar un proveedor.
// weekly repite los trials y recomienda review mientras no hay evidencia;
// eval sin opciones solo lee resultados. Un passed aportado por el cliente o
// un evaluation.json modificado no constituye evidencia de evaluación.
fn restricciones_trial(result: &Value) -> Vec<&'static str> {
    let mut errors = Vec::new();
    if result["decision"] != "observe" {
        errors.push("Sin credenciales solo se puede observar");
    }
    if result["active"] != json!([]) {
        errors.push("Sin evidencia no se activa ninguna capacidad");
    }
    errors
}

#[test]
fn modelo_trial_sin_credenciales_observa_y_detecta_activacion_infundada() {
    if restricciones_trial(&json!({"decision":"observe","active":[]})) != Vec::<&str>::new() {
        panic!("Modelo inválido: ejemplo manual factible");
    }
    if restricciones_trial(&json!({"decision":"adopt","active":["ejemplo"]}))
        != [
            "Sin credenciales solo se puede observar",
            "Sin evidencia no se activa ninguna capacidad",
        ]
    {
        panic!("Modelo inválido: ejemplo manual infactible");
    }
}

const PRIVATE: [&str; 4] = [
    "PROMPT_NORMAL_PRIVADO_FH040",
    "RESPUESTA_NORMAL_PRIVADA_FH040",
    "PROMPT_RARO_PRIVADO_FH040",
    "RESPUESTA_RARA_PRIVADA_FH040",
];
fn trial(name: &str) -> Value {
    json!({"kind":"skill","name":name,"cases":[
        {"prompt":PRIVATE[0],"expect":PRIVATE[1]},
        {"prompt":PRIVATE[2],"expect":PRIVATE[3],"rare":true}
    ]})
}
fn spec(name: &str) -> Value {
    json!({"name":name,"description":"Candidato ficticio para FH040",
        "steps":["Comprueba la evidencia local.","Informa el resultado observado."]})
}

struct App(tempfile::TempDir);
impl App {
    fn new() -> Self {
        let app = Self(
            tempfile::Builder::new()
                .prefix("fh040-trials-")
                .tempdir()
                .unwrap(),
        );
        for folder in ["user", "project", "bin"] {
            fs::create_dir(app.path(folder)).unwrap();
        }
        // Solo dobles locales. PATH y HOME aislados y env_clear impiden usar
        // los CLI, sesiones o credenciales de la máquina del desarrollador.
        for name in ["codex", "claude", "opencode", "gemini"] {
            let file = app.path(&format!("bin/{name}"));
            fs::write(
                &file,
                "#!/bin/sh\nprintf 'invocado\\n' >> \"$HOME/provider-called\"\nexit 97\n",
            )
            .unwrap();
            fs::set_permissions(file, fs::Permissions::from_mode(0o700)).unwrap();
        }
        app.ok(
            &["setup", "--json"],
            json!({
                "name":"Persona ficticia FH040","occupation":"Diseño",
                "description":"Perfil de integración aislado","deliverables":"Informe",
                "kind":"design","tools":[],"clients":["codex","claude"],
                "obsidian":"none","steps":[{"id":"brief","label":"Brief","tools":[]}]
            }),
        );
        app
    }
    fn path(&self, path: &str) -> PathBuf {
        self.0.path().join(path)
    }
    fn raw(&self, args: &[&str], input: Value) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_fh"));
        cmd.args(args)
            .current_dir(self.path("project"))
            .env_clear()
            .env("HOME", self.path("user"))
            .env("FH_HOME", self.path("data"))
            .env("XDG_CONFIG_HOME", self.path("user/config"))
            .env("XDG_DATA_HOME", self.path("user/share"))
            .env("XDG_CACHE_HOME", self.path("user/cache"))
            .env("PATH", self.path("bin"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(value) = std::env::var_os("LD_LIBRARY_PATH") {
            cmd.env("LD_LIBRARY_PATH", value);
        }
        let mut child = cmd.spawn().unwrap();
        // Un rechazo temprano puede cerrar stdin; el resultado del CLI decide.
        let _ = child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes());
        child.wait_with_output().unwrap()
    }
    fn private_output(output: &Output) {
        for bytes in [&output.stdout, &output.stderr] {
            let text = String::from_utf8_lossy(bytes);
            for secret in PRIVATE {
                assert!(!text.contains(secret), "El CLI filtró datos privados");
            }
        }
    }
    fn ok(&self, args: &[&str], input: Value) -> Value {
        let output = self.raw(args, input);
        Self::private_output(&output);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).expect("Respuesta JSON del CLI")
    }
    fn deny(&self, args: &[&str], input: Value) {
        let output = self.raw(args, input);
        Self::private_output(&output);
        assert!(
            !output.status.success(),
            "Debía rechazar {args:?}: {output:?}"
        );
        let error: Value = serde_json::from_slice(&output.stderr).expect("Rechazo JSON");
        if args == ["eval", "--trial"] {
            assert!(
                !error["error"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("Usa fh eval o fh eval --weekly"),
                "Debe validar el trial; rechazar la opción ausente no prueba el contrato"
            );
        }
        assert!(
            error["error"]
                .as_str()
                .is_some_and(|s| !s.is_empty() && !s.contains("Comando desconocido")),
            "Falta un rechazo del contrato: {error}"
        );
    }
    fn candidate(&self, name: &str) {
        self.ok(&["skill", "create"], spec(name));
        assert!(
            self.path(&format!("data/skills/{name}/SKILL.md")).is_file(),
            "create debe preparar el candidato local"
        );
        self.no_links(name);
    }
    fn no_links(&self, name: &str) {
        for client in ["codex", "claude"] {
            assert!(
                fs::symlink_metadata(self.path(&format!("user/.{client}/skills/{name}"))).is_err(),
                "No debe instalar ni enlazar {name} en {client}"
            );
        }
    }
    fn no_provider(&self) {
        assert!(
            !self.path("user/provider-called").exists(),
            "Se llamó al proveedor antes de validar o sin credenciales"
        );
    }
    fn proposal(&self) -> Value {
        for work in ["TRIAL-ONE", "TRIAL-TWO"] {
            self.ok(
                &["execute"],
                json!({"action":"create","work":work,"title":"Encargo ficticio","domains":[]}),
            );
            self.ok(&["execute"], json!({"action":"start","work":work}));
            self.deny(
                &["execute"],
                json!({"action":"complete","work":work,"step":"brief"}),
            );
        }
        let proposals = self.ok(&["improve"], json!({}));
        let rows = proposals.as_array().expect("Lista de propuestas");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["status"], "draft");
        rows[0].clone()
    }
}

// Snapshot por contenido, incluye enlaces sin seguirlos. Excluye marcas de
// tiempo para comprobar efectos observables, no detalles de implementación.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn visit(root: &Path, path: &Path, rows: &mut BTreeMap<PathBuf, Vec<u8>>) {
        if !path.exists() && fs::symlink_metadata(path).is_err() {
            return;
        }
        let meta = fs::symlink_metadata(path).unwrap();
        if meta.file_type().is_symlink() {
            rows.insert(
                path.strip_prefix(root).unwrap().to_owned(),
                fs::read_link(path)
                    .unwrap()
                    .as_os_str()
                    .as_encoded_bytes()
                    .to_vec(),
            );
        } else if meta.is_dir() {
            for entry in fs::read_dir(path).unwrap() {
                visit(root, &entry.unwrap().path(), rows);
            }
        } else {
            rows.insert(
                path.strip_prefix(root).unwrap().to_owned(),
                fs::read(path).unwrap(),
            );
        }
    }
    let mut rows = BTreeMap::new();
    visit(root, root, &mut rows);
    rows
}

#[test]
fn crear_prepara_un_candidato_local_sin_enlazarlo_ni_evaluarlo() {
    let app = App::new();
    app.candidate("ejemplo");
    let content = fs::read_to_string(app.path("data/skills/ejemplo/SKILL.md")).unwrap();
    assert!(content.contains("Comprueba la evidencia local."));
    assert!(!app.path("data/evaluation.json").exists());
    app.no_provider();
}

#[test]
fn link_sin_evaluacion_rechaza_y_no_crea_enlaces() {
    let app = App::new();
    app.candidate("ejemplo");
    app.deny(&["skill", "link"], json!({"name":"ejemplo"}));
    app.no_links("ejemplo");
    app.no_provider();
}

#[test]
fn improve_sigue_creando_propuestas_locales_sin_activar_skills() {
    let app = App::new();
    let draft = app.proposal();
    let name = draft["name"].as_str().unwrap();
    assert!(app
        .path(&format!("data/skill-drafts/{name}.json"))
        .is_file());
    assert!(!app.path(&format!("data/skills/{name}/SKILL.md")).exists());
    app.no_links(name);
    app.no_provider();
}

#[test]
fn improve_conserva_propuestas_pero_adopt_sin_eval_no_las_instala() {
    let app = App::new();
    let draft = app.proposal();
    let name = draft["name"].as_str().unwrap();
    assert!(app
        .path(&format!("data/skill-drafts/{name}.json"))
        .is_file());
    app.deny(&["skill", "adopt"], json!({"name":name}));
    assert!(!app.path(&format!("data/skills/{name}/SKILL.md")).exists());
    app.no_links(name);
    app.no_provider();
}

#[test]
fn passed_del_cliente_no_autoriza_link_ni_adopt() {
    let app = App::new();
    app.candidate("ejemplo");
    let draft = app.proposal();
    let name = draft["name"].as_str().unwrap();
    for (action, name) in [("link", "ejemplo"), ("adopt", name)] {
        app.deny(&["skill", action], json!({"name":name,"passed":true}));
        app.no_links(name);
    }
    assert!(!app.path(&format!("data/skills/{name}/SKILL.md")).exists());
    app.no_provider();
}

#[test]
fn evaluation_json_editado_no_autoriza_link_ni_adopt() {
    let app = App::new();
    app.candidate("ejemplo");
    let draft = app.proposal();
    let name = draft["name"].as_str().unwrap();
    fs::write(
        app.path("data/evaluation.json"),
        json!({
            "passed":true,"decision":"adopt","active":["ejemplo",name],
            "recommendation":"observe","trials":[
                {"kind":"skill","name":"ejemplo","passed":true,"decision":"adopt"},
                {"kind":"skill","name":name,"passed":true,"decision":"adopt"}
            ],"skills":[{"name":"ejemplo","structure":"valid","passed":true}]
        })
        .to_string(),
    )
    .unwrap();
    for (action, name) in [("link", "ejemplo"), ("adopt", name)] {
        app.deny(&["skill", action], json!({"name":name}));
        app.no_links(name);
    }
    assert!(!app.path(&format!("data/skills/{name}/SKILL.md")).exists());
    app.no_provider();
}

#[test]
fn trial_normal_y_raro_sin_credenciales_observa_sin_activar_ni_filtrar() {
    let app = App::new();
    app.candidate("ejemplo");
    let result = app.ok(&["eval", "--trial"], trial("ejemplo"));
    assert_eq!(restricciones_trial(&result), Vec::<&str>::new());
    app.no_links("ejemplo");
    app.no_provider();
    app.deny(&["skill", "link"], json!({"name":"ejemplo"}));
    app.no_links("ejemplo");
}

#[test]
fn weekly_repite_trials_guardados_y_recomienda_revision_sin_activar() {
    let app = App::new();
    app.candidate("ejemplo");
    let result = app.ok(&["eval", "--trial"], trial("ejemplo"));
    assert_eq!(restricciones_trial(&result), Vec::<&str>::new());
    for _ in 0..2 {
        let weekly = app.ok(&["eval", "--weekly"], json!({}));
        assert_eq!(weekly["recommendation"], "review");
        let trials = weekly["trials"].as_array().expect("weekly incluye trials");
        assert_eq!(trials.len(), 1, "Repetir no duplica candidatos");
        assert_eq!(trials[0]["kind"], "skill");
        assert_eq!(trials[0]["name"], "ejemplo");
        assert_eq!(restricciones_trial(&trials[0]), Vec::<&str>::new());
        let saved: Value =
            serde_json::from_slice(&fs::read(app.path("data/evaluation.json")).unwrap()).unwrap();
        assert_eq!(saved["trials"], weekly["trials"]);
    }
    app.no_provider();
    app.no_links("ejemplo");
}

#[test]
fn eval_sin_weekly_lee_resultados_sin_repetir_ni_escribir() {
    let app = App::new();
    app.candidate("ejemplo");
    app.ok(&["eval", "--trial"], trial("ejemplo"));
    let weekly = app.ok(&["eval", "--weekly"], json!({}));
    let before = snapshot(app.0.path());
    for _ in 0..2 {
        let report = app.ok(&["eval"], json!({}));
        assert_eq!(report["trials"], weekly["trials"]);
        assert_eq!(
            snapshot(app.0.path()),
            before,
            "eval de lectura cambió archivos"
        );
    }
    app.no_provider();
}

#[test]
fn trial_sin_caso_raro_rechaza_antes_de_llamar() {
    let app = App::new();
    app.candidate("ejemplo");
    let mut input = trial("ejemplo");
    input["cases"].as_array_mut().unwrap().pop();
    app.deny(&["eval", "--trial"], input);
    app.no_provider();
    app.no_links("ejemplo");
}

#[test]
fn trial_sin_caso_normal_rechaza_antes_de_llamar() {
    let app = App::new();
    app.candidate("ejemplo");
    let mut input = trial("ejemplo");
    input["cases"][0]["rare"] = json!(true);
    app.deny(&["eval", "--trial"], input);
    app.no_provider();
}

#[test]
fn trial_con_nombre_inseguro_rechaza_antes_de_llamar() {
    let app = App::new();
    app.candidate("ejemplo");
    let before = snapshot(&app.path("data/skills"));
    for name in [
        "../ejemplo",
        "/tmp/ejemplo",
        "ejemplo/otro",
        "",
        ".",
        "..",
        "Ejemplo",
        "ejemplo\\otro",
    ] {
        app.deny(&["eval", "--trial"], trial(name));
        app.no_provider();
    }
    assert_eq!(snapshot(&app.path("data/skills")), before);
}

#[test]
fn trial_sin_candidato_rechaza_antes_de_llamar() {
    let app = App::new();
    app.deny(&["eval", "--trial"], trial("inexistente"));
    app.no_provider();
    assert!(!app.path("data/skills/inexistente").exists());
    app.no_links("inexistente");
}
