use serde_json::{json, Value};
use std::{
    io::Write,
    process::{Command, Stdio},
};
struct App {
    root: tempfile::TempDir,
}
impl App {
    fn new() -> Self {
        let app = Self {
            root: tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir(app.root.path().join("project")).unwrap();
        app.run("setup", &["--json"],json!({"name":"Ana","occupation":"Diseñadora","description":"Identidades","kind":"design","tools":["Figma"],"deliverables":"Marca","steps":[{"id":"brief","label":"Brief","tools":["Figma"]},{"id":"export","label":"Exportar","tools":[]}]}),true);
        app
    }
    fn run(&self, cmd: &str, args: &[&str], input: Value, ok: bool) -> Value {
        let mut child = Command::new(env!("CARGO_BIN_EXE_fh"))
            .arg(cmd)
            .args(args)
            .current_dir(self.root.path().join("project"))
            .env("HOME", self.root.path())
            .env("FH_HOME", self.root.path().join("private"))
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.root.path().join("bin").display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .env_remove("CODEX_THREAD_ID")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(
            out.status.success(),
            ok,
            "{}: {}",
            cmd,
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(if ok { &out.stdout } else { &out.stderr }).unwrap()
    }
    fn act(&self, mut data: Value, ok: bool) -> Value {
        data["work"] = json!("W-1");
        self.run("execute", &[], data, ok)
    }
    fn query(&self) -> Value {
        self.run("query", &[], json!({"work":"W-1"}), true)
    }
}
// Decision table: before start, wrong step, missing evidence, duplicate creation
// and duplicate delivery reject while preserving the previous persisted advance.
fn preserved(before: &Value, after: &Value) -> Vec<&'static str> {
    let mut violations = vec![];
    if before["status"] != after["status"] || before["step"] != after["step"] {
        violations.push("El rechazo cambió el avance");
    }
    if !after["history"]
        .as_array()
        .unwrap()
        .starts_with(before["history"].as_array().unwrap())
    {
        violations.push("El rechazo perdió historia");
    }
    violations
}
#[test]
fn modelo_rechazo_conserva_estado() {
    let before = json!({"status":"Todo","step":null,"history":[]});
    assert_eq!(preserved(&before, &before), Vec::<&str>::new());
    assert_eq!(
        preserved(&before, &json!({"status":"Done","step":null,"history":[]})),
        vec!["El rechazo cambió el avance"]
    );
}
#[test]
fn cli_sin_git_persiste_cada_paso_y_audita_rechazos_entre_procesos() {
    let app = App::new();
    app.act(
        json!({"action":"create","title":"Marca","domains":[]}),
        true,
    );
    let before = app.query();
    app.act(
        json!({"action":"complete","step":"brief","evidence":"Prematuro"}),
        false,
    );
    assert!(preserved(&before, &app.query()).is_empty());
    app.act(json!({"action":"start"}), true);
    for data in [
        json!({"action":"complete","step":"export","evidence":"Salto"}),
        json!({"action":"complete","step":"brief"}),
        json!({"action":"complete","step":"brief","evidence":""}),
        json!({"action":"create","title":"Duplicado"}),
    ] {
        let before = app.query();
        app.act(data, false);
        let after = app.query();
        assert!(preserved(&before, &after).is_empty());
        assert_eq!(
            after["history"].as_array().unwrap().last().unwrap()["result"],
            "blocked"
        );
        assert_eq!(
            after["history"].as_array().unwrap().last().unwrap()["domains"],
            json!([])
        );
    }
    assert_eq!(
        app.act(
            json!({"action":"complete","step":"brief","evidence":"Acuerdo"}),
            true
        )["step"],
        "export"
    );
    let before = app.query();
    app.act(
        json!({"action":"complete","step":"brief","evidence":"Reintento"}),
        false,
    );
    assert!(preserved(&before, &app.query()).is_empty());
    assert_eq!(
        app.act(
            json!({"action":"complete","step":"export","evidence":"Entregado"}),
            true
        )["status"],
        "Done"
    );
    assert_eq!(app.query()["actions"], json!([]));
    assert_eq!(
        std::fs::read_dir(app.root.path().join("project"))
            .unwrap()
            .count(),
        0
    );
}
#[test]
fn cli_workflow_exige_archivo_local_no_vacio_y_extension_correcta() {
    let app = App::new();
    let spec = json!({"name":"impresion","steps":["brief",{"id":"pdf","label":"Exportar","extensions":["pdf"]}]});
    app.run("workflow", &["add"], spec.clone(), true);
    app.run("workflow", &["add"], spec, true);
    assert_eq!(
        app.run("workflow", &["list"], json!({}), true),
        json!(["impresion"])
    );
    app.run(
        "workflow",
        &["add"],
        json!({"name":"impresion","steps":["brief"]}),
        false,
    );
    app.act(
        json!({"action":"create","title":"Cartel","workflow":"impresion","domains":[]}),
        true,
    );
    app.act(json!({"action":"start"}), true);
    app.act(
        json!({"action":"complete","step":"brief","evidence":"Boceto"}),
        true,
    );
    app.act(
        json!({"action":"complete","step":"pdf","evidence":"No sirve"}),
        false,
    );
    let file = app.root.path().join("project/demo.pdf");
    std::fs::write(&file, "").unwrap();
    app.act(
        json!({"action":"artifact","step":"pdf","file":"demo.pdf"}),
        false,
    );
    std::fs::write(&file, "abc").unwrap();
    let done = app.act(
        json!({"action":"artifact","step":"pdf","file":"demo.pdf"}),
        true,
    );
    assert_eq!(done["status"], "Done");
    assert_eq!(done["event"]["proof"]["size"], 3);
    assert_eq!(
        done["event"]["proof"]["sha256"],
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn cli_dominios_persisten_en_errores_y_cambian_sin_reemplazar_etapas() {
    let app = App::new();
    app.run("domain", &["init"], json!({"id":"finance"}), true);
    app.act(
        json!({"action":"create","title":"Cuenta","domains":["finance"]}),
        true,
    );
    let created = app.query();
    assert_eq!(created["domains"], json!(["finance"]));
    assert_ne!(created["steps"][0]["id"], "brief");
    app.act(
        json!({"action":"complete","step":created["steps"][0]["id"],"evidence":"Prematuro"}),
        false,
    );
    let failed = app.query();
    assert!(preserved(&created, &failed).is_empty());
    assert_eq!(
        failed["history"].as_array().unwrap().last().unwrap()["domains"],
        json!(["finance"])
    );
    app.act(json!({"action":"start"}), true);
    let before = app.query();
    app.act(
        json!({"action":"domains","step":before["step"],"domains":[]}),
        true,
    );
    let after = app.query();
    assert!(preserved(&before, &after).is_empty());
    assert_eq!(before["steps"], after["steps"]);
    assert_eq!(after["domains"], json!([]));
    assert_eq!(
        app.run("context", &[], json!({"work":"W-1"}), true),
        json!({"work":"W-1","domains":[],"guides":[]})
    );
}
#[test]
fn cli_sync_sin_worktree_cierra_solo_el_commit_revisado_y_es_idempotente() {
    use std::os::unix::fs::PermissionsExt;
    let app = App::new();
    app.run("query", &[], json!({}), true);
    let bin = app.root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let gh = bin.join("gh");
    // A local gh fixture supplies PR responses; neither Git nor a network is used.
    std::fs::write(&gh,r##"#!/bin/sh
case "$3" in
feature/W-2) state=CLOSED; commit=otro ;;
feature/W-3) state=MERGED; commit=otro ;;
feature/W-4) state=OPEN; commit=revisado ;;
*) state=MERGED; commit=revisado ;;
esac
work=${3#feature/}
printf '{"number":7,"state":"%s","headRefOid":"%s","body":"Closes %s","baseRefName":"development","headRefName":"%s","isCrossRepository":false}' "$state" "$commit" "$work" "$3"
"##).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o700)).unwrap();
    let db = rusqlite::Connection::open(app.root.path().join("private/flow.sqlite")).unwrap();
    for work in ["W-1", "W-2", "W-3", "W-4", "W-5"] {
        let mut job = json!({"work":work,"title":"Caso","code":"A","status":"In Review","index":0,"steps":[{"id":"pr","label":"PR","tools":[]}],"domains":["software"],"root":app.root.path().join("deleted"),"repo":{"cwd":app.root.path().join("deleted"),"slug":"test/local","branch":format!("feature/{work}"),"base":"development"},"commit":"revisado"});
        if work == "W-5" {
            job.as_object_mut().unwrap().remove("commit");
        }
        db.execute(
            "INSERT INTO jobs VALUES (?,?)",
            rusqlite::params![work, job.to_string()],
        )
        .unwrap();
    }
    let result = app.run("sync", &[], json!({}), true);
    assert_eq!(result[0], json!({"work":"W-1","status":"Done","pr":7}));
    assert_eq!(result[1], json!({"work":"W-2","status":"Canceled","pr":7}));
    assert!(result[2]["skipped"].is_string());
    assert!(result[3]["skipped"].is_string());
    assert_eq!(result.as_array().unwrap().len(), 4);
    let query = app.query();
    let event = query["history"].as_array().unwrap().last().unwrap();
    assert_eq!(event["source"], "follow");
    assert_eq!(event["result"], "ok");
    assert_eq!(event["domains"], json!(["software"]));
    let again = app.run("sync", &[], json!({}), true);
    assert_eq!(again.as_array().unwrap().len(), 2);
    assert!(again
        .as_array()
        .unwrap()
        .iter()
        .all(|v| v["skipped"].is_string()));
}

#[test]
fn cli_linear_exige_recibo_actual_y_caso_g_no_abre_workspace() {
    let app = App::new();
    let mut profile = app.run("profile", &[], json!({}), true);
    profile["kind"] = json!("software");
    app.run("setup", &["--json", "--edit"], profile, true);
    std::fs::write(
        app.root.path().join("project/linear.json"),
        r#"{"team":"Studio","project":"App"}"#,
    )
    .unwrap();
    app.act(
        json!({"action":"create","title":"Caso","code":"Z","domains":[]}),
        false,
    );
    assert_eq!(app.query()["actions"], json!(["create"]));
    let card = json!({"id":"W-1","team":"Studio","project":"App","status":"Todo"});
    app.act(
        json!({"action":"create","title":"Caso","code":"A","domains":[]}),
        false,
    );
    app.act(
        json!({"action":"create","title":"Caso","code":"A","domains":[],"card":card}),
        true,
    );
    let before = app.query();
    app.act(json!({"action":"start","card":card}), false);
    assert!(preserved(&before, &app.query()).is_empty());
    let mut active = card;
    active["status"] = json!("In Progress");
    let started = app.act(json!({"action":"start","card":active}), true);
    assert_eq!(started["step"], "workspace");
    assert_eq!(started["actions"][0], "workspace");
    app.run(
        "execute",
        &[],
        json!({"work":"G-1","action":"create","title":"Pregunta","code":"G","domains":[]}),
        true,
    );
    let research = app.run("execute", &[], json!({"work":"G-1","action":"start"}), true);
    assert_eq!(research["step"], "research");
    assert_eq!(
        app.run(
            "execute",
            &[],
            json!({"work":"G-1","action":"complete","step":"research","evidence":"Respuesta"}),
            true
        )["status"],
        "Done"
    );
}
