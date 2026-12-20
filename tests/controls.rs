use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Output, Stdio},
};

// Modelo CSP (sin objetivo): evento -> dependencias -> decisión.
// propose/read: trabajo In Progress + dominio asignado + actor en su lista.
// approve: lo anterior + propuesta del mismo trabajo/dominio + writer autorizado.
// run: trabajo en curso + dominio asignado + herramienta registrada. tools=[] deniega.
// La identidad procede del entorno; cualquier identidad o argv del cliente deniega.
// Una propuesta conserva índices; aprobar cambia solo el índice del dominio una vez.
// eval: agrupa dominio/acción/paso en 7 días; cuenta trabajos distintos para review.
// firstPassRate = trabajos cuyo primer intento fue ok / trabajos con intentos.
// Ejemplo manual: A blocked,blocked,ok; B failed; C ok => 5 intentos,
// 3 fallos, 3 trabajos, 2 fallidos, rate=1/3, review. A solo => observe.
fn restricciones_permiso(allowed: bool, output: &Output) -> Vec<&'static str> {
    let mut errors = vec![];
    if output.status.success() != allowed {
        errors.push("La decisión viola el permiso");
    }
    if !allowed {
        let error: Value = serde_json::from_slice(&output.stderr).unwrap_or(Value::Null);
        if !error["error"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && !s.contains("Comando desconocido"))
        {
            errors.push("Falta un rechazo propio del control");
        }
    }
    errors
}
fn restricciones_memoria(
    before: &[String; 3],
    after: &[String; 3],
    note: &str,
    approved: bool,
) -> Vec<&'static str> {
    let mut errors = vec![];
    if before[1..] != after[1..] {
        errors.push("Se escribió fuera del dominio");
    }
    if approved {
        if !after[0].contains(&before[0]) || after[0].matches(note).count() != 1 {
            errors.push("La nota debe añadirse exactamente una vez");
        }
    } else if before[0] != after[0] {
        errors.push("La propuesta cambió el índice");
    }
    errors
}
fn restricciones_eval(expected: &Value, actual: &Value) -> Vec<String> {
    let mut errors = vec![];
    for key in [
        "domain",
        "action",
        "step",
        "attempts",
        "failures",
        "works",
        "failedWorks",
        "recommendation",
    ] {
        if actual[key] != expected[key] {
            errors.push(format!("Agregado incorrecto: {key}"));
        }
    }
    if !actual["firstPassRate"].as_f64().is_some_and(|r| {
        (0.0..=1.0).contains(&r) && (r - expected["firstPassRate"].as_f64().unwrap()).abs() < 1e-10
    }) {
        errors.push("Tasa de primer intento incorrecta".into());
    }
    errors
}
#[test]
fn modelo_memoria_acepta_un_dominio_y_detecta_escritura_general_y_duplicados() {
    let before = ["Dominio\n".into(), "General".into(), "Otro".into()];
    let valid = ["Dominio\nNota".into(), "General".into(), "Otro".into()];
    if !restricciones_memoria(&before, &valid, "Nota", true).is_empty() {
        panic!("Modelo inválido: ejemplo factible");
    }
    let invalid = ["Nota Nota".into(), "General Nota".into(), "Otro".into()];
    if restricciones_memoria(&before, &invalid, "Nota", true)
        != [
            "Se escribió fuera del dominio",
            "La nota debe añadirse exactamente una vez",
        ]
    {
        panic!("Modelo inválido: ejemplo infactible");
    }
    if !restricciones_memoria(&before, &before, "Nota", false).is_empty() {
        panic!("Modelo inválido: propuesta");
    }
    if restricciones_memoria(&before, &valid, "Nota", false) != ["La propuesta cambió el índice"]
    {
        panic!("Modelo inválido: propuesta escribe");
    }
}
#[test]
fn modelo_eval_verifica_ejemplos_manuales_validos_e_invalidos() {
    let expected = agregado(5, 3, 3, 2, 1.0 / 3.0, "review");
    if !restricciones_eval(&expected, &expected).is_empty() {
        panic!("Modelo inválido: ejemplo factible");
    }
    let mut invalid = expected.clone();
    invalid["works"] = json!(5);
    invalid["firstPassRate"] = json!(1.2);
    if restricciones_eval(&expected, &invalid)
        != [
            "Agregado incorrecto: works",
            "Tasa de primer intento incorrecta",
        ]
    {
        panic!("Modelo inválido: ejemplo infactible");
    }
}

#[test]
fn modelo_permiso_verifica_autorizacion_y_rechazo_real() {
    use std::os::unix::process::ExitStatusExt;
    let valid = Output {
        status: std::process::ExitStatus::from_raw(0),
        stdout: b"{}".to_vec(),
        stderr: vec![],
    };
    if !restricciones_permiso(true, &valid).is_empty() {
        panic!("Modelo inválido: autorizado");
    }
    let denied = Output {
        status: std::process::ExitStatus::from_raw(256),
        stdout: vec![],
        stderr: br#"{"error":"Actor sin permiso"}"#.to_vec(),
    };
    if !restricciones_permiso(false, &denied).is_empty() {
        panic!("Modelo inválido: rechazo");
    }
    if restricciones_permiso(false, &valid)
        != [
            "La decisión viola el permiso",
            "Falta un rechazo propio del control",
        ]
    {
        panic!("Modelo inválido: bypass");
    }
}

struct App {
    root: tempfile::TempDir,
}
impl App {
    fn new() -> Self {
        let app = Self {
            root: tempfile::Builder::new()
                .prefix("fh-controls-")
                .tempdir()
                .unwrap(),
        };
        fs::create_dir(app.path("user")).unwrap();
        fs::create_dir(app.path("project")).unwrap();
        fs::create_dir(app.path("bin")).unwrap();
        app.ok(&["setup", "--json"], json!({"name":"Ana","occupation":"Diseñadora","description":"Controles","deliverables":"Informe","kind":"design","tools":[],"clients":[],"obsidian":"none","steps":[{"id":"brief","label":"Brief","tools":[]}]}));
        for id in ["finance", "ai-research"] {
            app.ok(&["domain", "init"], json!({"id":id}));
        }
        app
    }
    fn path(&self, path: &str) -> PathBuf {
        self.root.path().join(path)
    }
    fn raw(&self, args: &[&str], input: Value, actor: &[(&str, &str)]) -> Output {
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
        for (key, value) in actor {
            cmd.env(key, value);
        }
        let mut child = cmd.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }
    fn ok(&self, args: &[&str], input: Value) -> Value {
        self.as_actor(args, input, &[])
    }
    fn as_actor(&self, args: &[&str], input: Value, actor: &[(&str, &str)]) -> Value {
        let output = self.raw(args, input, actor);
        assert_eq!(
            restricciones_permiso(true, &output),
            Vec::<&str>::new(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).expect("Respuesta JSON")
    }
    fn deny(&self, args: &[&str], input: Value, actor: &[(&str, &str)]) {
        let output = self.raw(args, input, actor);
        assert_eq!(
            restricciones_permiso(false, &output),
            Vec::<&str>::new(),
            "{args:?}: {output:?}"
        );
    }
    fn create(&self, work: &str, start: bool) {
        self.ok(
            &["execute"],
            json!({"action":"create","work":work,"title":"Encargo privado","domains":["finance"]}),
        );
        if start {
            self.ok(&["execute"], json!({"action":"start","work":work}));
        }
    }
    fn indices(&self) -> [String; 3] {
        [
            "data/domains/finance/brain/MEMORY.md",
            "data/brain/MEMORY.md",
            "data/domains/ai-research/brain/MEMORY.md",
        ]
        .map(|p| fs::read_to_string(self.path(p)).unwrap())
    }
    fn policy(&self, policy: Value) {
        fs::write(
            self.path("data/domains/finance/policy.json"),
            policy.to_string(),
        )
        .unwrap();
    }
    fn propose(&self, work: &str, note: &str) -> Value {
        self.ok(
            &["memory", "propose"],
            json!({"work":work,"domain":"finance","note":note}),
        )
    }
    fn events(&self) -> String {
        let db = rusqlite::Connection::open(self.path("data/flow.sqlite")).unwrap();
        let mut stmt = db.prepare("SELECT data FROM events ORDER BY id").unwrap();
        stmt.query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(Result::unwrap)
            .collect::<Vec<_>>()
            .join("\n")
    }
}
fn policy() -> Value {
    json!({"memory":{"readers":["cli","codex","claude"],"proposers":["cli","codex","claude"],"writers":["cli"]},"tools":[]})
}

#[test]
fn init_crea_politica_base_y_reinit_conserva_cambios_locales() {
    let app = App::new();
    for domain in ["finance", "ai-research"] {
        let path = app.path(&format!("data/domains/{domain}/policy.json"));
        assert_eq!(
            serde_json::from_str::<Value>(
                &fs::read_to_string(path).expect("init debe crear policy.json")
            )
            .unwrap(),
            policy()
        );
    }
    let mut restricted = policy();
    restricted["memory"]["writers"] = json!([]);
    app.policy(restricted.clone());
    app.ok(&["domain", "init"], json!({"id":"finance"}));
    assert_eq!(
        serde_json::from_str::<Value>(
            &fs::read_to_string(app.path("data/domains/finance/policy.json")).unwrap()
        )
        .unwrap(),
        restricted
    );
}
#[test]
fn proponer_no_escribe_aprobar_es_idempotente_y_leer_es_explicito_del_dominio() {
    let app = App::new();
    app.create("MEM-PRIVATE", true);
    let note = "NOTA_CONFIDENCIAL_829";
    let before = app.indices();
    let proposal = app.propose("MEM-PRIVATE", note);
    assert_eq!(
        restricciones_memoria(&before, &app.indices(), note, false),
        Vec::<&str>::new()
    );
    assert_eq!(proposal["status"], "pending");
    assert!(proposal["id"].as_str().is_some_and(|s| !s.is_empty()));
    assert_eq!(proposal, json!({"id":proposal["id"],"status":"pending"}));
    for _ in 0..2 {
        let approved = app.ok(
            &["memory", "approve"],
            json!({"work":"MEM-PRIVATE","domain":"finance","id":proposal["id"]}),
        );
        assert_eq!(
            restricciones_memoria(&before, &app.indices(), note, true),
            Vec::<&str>::new()
        );
        assert_eq!(approved, json!({"id":proposal["id"],"status":"approved"}));
    }
    let content = app.indices()[0].clone();
    assert_eq!(
        app.ok(
            &["memory", "read"],
            json!({"work":"MEM-PRIVATE","domain":"finance"})
        ),
        json!({"domain":"finance","content":content})
    );
    assert!(!app.events().contains(note), "La auditoría filtró una nota");
    let context = app.ok(&["context"], json!({"work":"MEM-PRIVATE"}));
    assert!(!context.to_string().contains(note));
    assert!(context["guides"].is_array());
    app.deny(
        &["context"],
        json!({"work":"MEM-PRIVATE","resource":"memory"}),
        &[],
    );
}
#[test]
fn memoria_exige_trabajo_en_curso_y_dominio_asignado() {
    let app = App::new();
    app.create("TODO", false);
    app.create("ACTIVE", true);
    app.create("DONE", true);
    loop {
        let job = app.ok(&["query"], json!({"work":"DONE"}));
        if job["status"] == "Done" {
            break;
        }
        app.ok(
            &["execute"],
            json!({"work":"DONE","action":"complete","step":job["step"],"evidence":"Validado"}),
        );
    }
    for (work, domain) in [
        ("MISSING", "finance"),
        ("TODO", "finance"),
        ("DONE", "finance"),
        ("ACTIVE", "ai-research"),
    ] {
        let before = app.indices();
        for sub in ["propose", "read", "approve"] {
            let mut input = json!({"work":work,"domain":domain});
            if sub == "propose" {
                input["note"] = json!("No guardar");
            }
            if sub == "approve" {
                input["id"] = json!("inexistente");
            }
            app.deny(&["memory", sub], input, &[]);
        }
        assert_eq!(before, app.indices());
    }
}
#[test]
fn propuesta_se_aprueba_solo_en_su_trabajo_y_dominio() {
    let app = App::new();
    app.create("ONE", true);
    app.create("TWO", true);
    let proposal = app.propose("ONE", "Nota aislada");
    let before = app.indices();
    for (work, domain, id) in [
        ("TWO", "finance", proposal["id"].clone()),
        ("ONE", "ai-research", proposal["id"].clone()),
        ("ONE", "finance", json!("inexistente")),
    ] {
        app.deny(
            &["memory", "approve"],
            json!({"work":work,"domain":domain,"id":id}),
            &[],
        );
        assert_eq!(before, app.indices());
    }
}
#[test]
fn actores_de_entorno_pueden_proponer_y_leer_pero_solo_cli_escribe() {
    let app = App::new();
    app.create("ACTOR", true);
    for actor in [
        vec![("CODEX_THREAD_ID", "codex-test")],
        vec![("CLAUDE_CODE_SESSION_ID", "claude-test")],
        vec![("CLAUDECODE", "1")],
    ] {
        let proposal = app.as_actor(
            &["memory", "propose"],
            json!({"work":"ACTOR","domain":"finance","note":"Nota de agente"}),
            &actor,
        );
        app.as_actor(
            &["memory", "read"],
            json!({"work":"ACTOR","domain":"finance"}),
            &actor,
        );
        let before = app.indices();
        app.deny(
            &["memory", "approve"],
            json!({"work":"ACTOR","domain":"finance","id":proposal["id"]}),
            &actor,
        );
        assert_eq!(before, app.indices());
        app.ok(
            &["memory", "approve"],
            json!({"work":"ACTOR","domain":"finance","id":proposal["id"]}),
        );
    }
}
#[test]
fn politica_ausente_o_lista_malformada_deniega_sin_modificar_indices() {
    let app = App::new();
    app.create("POLICY", true);
    let proposal = app.propose("POLICY", "Secreto");
    let path = app.path("data/domains/finance/policy.json");
    for invalid in [
        None,
        Some("{".into()),
        Some("{}".into()),
        Some(
            json!({"memory":{"readers":"cli","proposers":null,"writers":{"cli":true}},"tools":[]})
                .to_string(),
        ),
    ] {
        if let Some(raw) = invalid {
            fs::write(&path, raw).unwrap();
        } else {
            fs::remove_file(&path).ok();
        }
        let before = app.indices();
        for sub in ["read", "propose", "approve"] {
            let mut input = json!({"work":"POLICY","domain":"finance"});
            if sub == "propose" {
                input["note"] = json!("Secreto");
            }
            if sub == "approve" {
                input["id"] = proposal["id"].clone();
            }
            app.deny(&["memory", sub], input, &[]);
        }
        assert_eq!(before, app.indices());
    }
}
#[test]
fn listas_vacias_deniegan_y_politica_puede_autorizar_writer_codex() {
    let app = App::new();
    app.create("LIST", true);
    let proposal = app.propose("LIST", "Autorizada");
    app.policy(json!({"memory":{"readers":[],"proposers":[],"writers":[]},"tools":[]}));
    for sub in ["read", "propose", "approve"] {
        let mut input = json!({"work":"LIST","domain":"finance"});
        if sub == "propose" {
            input["note"] = json!("No");
        }
        if sub == "approve" {
            input["id"] = proposal["id"].clone();
        }
        app.deny(&["memory", sub], input, &[]);
    }
    let mut custom = policy();
    custom["memory"]["writers"] = json!(["codex"]);
    app.policy(custom);
    app.as_actor(
        &["memory", "approve"],
        json!({"work":"LIST","domain":"finance","id":proposal["id"]}),
        &[("CODEX_THREAD_ID", "allowed")],
    );
}
#[test]
fn cliente_no_puede_suplantar_actor_por_json_ni_argv() {
    let app = App::new();
    app.create("SPOOF", true);
    let p = app.propose("SPOOF", "Privada");
    for sub in ["propose", "read", "approve"] {
        for key in ["actor", "client", "identity"] {
            let mut input = json!({"work":"SPOOF","domain":"finance"});
            if sub == "propose" {
                input["note"] = json!("No suplantar");
            }
            if sub == "approve" {
                input["id"] = p["id"].clone();
            }
            input[key] = json!("cli");
            app.deny(&["memory", sub], input, &[("CODEX_THREAD_ID", "actual")]);
        }
    }
    app.deny(
        &["memory", "approve", "--actor", "cli"],
        json!({"work":"SPOOF","domain":"finance","id":p["id"]}),
        &[("CLAUDECODE", "1")],
    );
}
#[test]
fn run_deniega_tools_vacio_dominio_ajeno_y_bypass_sin_ejecutar_openshell() {
    let app = App::new();
    app.create("RUN", true);
    for domain in ["finance", "ai-research"] {
        for tool in ["OpenShell", "/bin/sh", "desconocida"] {
            app.deny(
                &["run"],
                json!({"work":"RUN","domain":domain,"tool":tool,"input":{}}),
                &[],
            );
        }
    }
    for extra in [
        json!({"actor":"cli"}),
        json!({"argv":["/bin/sh","-c","exit 0"]}),
    ] {
        let mut input = json!({"work":"RUN","domain":"finance","tool":"OpenShell","input":{}});
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        app.deny(&["run"], input, &[("CODEX_THREAD_ID", "real")]);
    }
    app.deny(
        &["run", "--actor", "cli", "--argv", "/bin/sh"],
        json!({"work":"RUN","domain":"finance","tool":"OpenShell","input":{}}),
        &[],
    );
}
fn agregado(
    attempts: u32,
    failures: u32,
    works: u32,
    failed: u32,
    rate: f64,
    recommendation: &str,
) -> Value {
    json!({"domain":"finance","action":"complete","step":"gather","attempts":attempts,"failures":failures,"works":works,"failedWorks":failed,"firstPassRate":rate,"recommendation":recommendation})
}
// Fixtures de auditoría, sin llamar a módulos internos del producto ni al reloj real de fh.
fn event(app: &App, work: &str, domain: &str, action: &str, step: &str, result: &str, days: i64) {
    let db = rusqlite::Connection::open(app.path("data/flow.sqlite")).unwrap();
    let date = (chrono::Utc::now() - chrono::Duration::days(days)).to_rfc3339();
    let data = json!({"work":work,"domains":[domain],"action":action,"step":step,"result":result,"date":date,"client":"cli","proof":{},"note":"EVAL_SECRET_NOTE","prompt":"EVAL_SECRET_PROMPT"});
    db.execute(
        "INSERT INTO events(work,data) VALUES (?1,?2)",
        rusqlite::params![work, data.to_string()],
    )
    .unwrap();
}
#[test]
fn eval_sin_argumentos_vacio_expone_colecciones() {
    let app = App::new();
    let output = app.ok(&["eval"], json!({}));
    assert_eq!(output["skills"].as_array().unwrap().len(), 1);
    assert_eq!(output["skills"][0]["name"], "foreman");
    assert_eq!(output["skills"][0]["structure"], "valid");
    for key in ["workflows", "tools"] {
        assert_eq!(output[key], json!([]));
    }
}
#[test]
fn eval_deduplica_trabajos_usa_primer_intento_y_excluye_fuera_de_siete_dias() {
    let app = App::new();
    app.create("SEED", false);
    for (work, result) in [
        ("EVAL_PRIVATE_A", "blocked"),
        ("EVAL_PRIVATE_A", "failed"),
        ("EVAL_PRIVATE_A", "ok"),
        ("EVAL_PRIVATE_B", "failed"),
        ("EVAL_PRIVATE_C", "ok"),
    ] {
        event(&app, work, "finance", "complete", "gather", result, 1);
    }
    event(
        &app,
        "EVAL_OLD_PRIVATE",
        "finance",
        "complete",
        "gather",
        "failed",
        8,
    );
    event(
        &app,
        "EVAL_OTHER_PRIVATE",
        "ai-research",
        "complete",
        "gather",
        "failed",
        1,
    );
    event(
        &app,
        "EVAL_OTHER_ACTION",
        "finance",
        "decision",
        "gather",
        "failed",
        1,
    );
    event(
        &app,
        "EVAL_OTHER_STEP",
        "finance",
        "complete",
        "analyze",
        "failed",
        1,
    );
    let output = app.ok(&["eval"], json!({}));
    let workflows = output["workflows"].as_array().expect("workflows");
    let row = workflows
        .iter()
        .find(|r| r["domain"] == "finance" && r["action"] == "complete" && r["step"] == "gather")
        .expect("Grupo financiero");
    assert_eq!(
        restricciones_eval(&agregado(5, 3, 3, 2, 1.0 / 3.0, "review"), row),
        Vec::<String>::new()
    );
    for other in workflows.iter().filter(|r| *r != row) {
        assert_eq!(other["recommendation"], "observe");
    }
    let text = output.to_string();
    for secret in [
        "EVAL_PRIVATE",
        "EVAL_OLD_PRIVATE",
        "EVAL_OTHER",
        "EVAL_SECRET_NOTE",
        "EVAL_SECRET_PROMPT",
        "SEED",
    ] {
        assert!(!text.contains(secret), "Filtración: {secret}");
    }
    assert!(output["tools"].is_array());
    assert!(output["skills"].is_array());
}
#[test]
fn eval_reintentos_de_un_solo_trabajo_no_recomiendan_review() {
    let app = App::new();
    app.create("RETRY", false);
    for result in ["blocked", "failed", "blocked", "ok"] {
        event(&app, "RETRY", "finance", "complete", "gather", result, 0);
    }
    let output = app.ok(&["eval"], json!({}));
    let row = output["workflows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["action"] == "complete")
        .unwrap();
    assert_eq!(
        restricciones_eval(&agregado(4, 3, 1, 1, 0.0, "observe"), row),
        Vec::<String>::new()
    );
}

#[test]
fn cada_lista_ausente_o_malformada_deniega_su_operacion() {
    let app = App::new();
    app.create("LISTS", true);
    let proposal = app.propose("LISTS", "Privada");
    for (list, sub) in [
        ("readers", "read"),
        ("proposers", "propose"),
        ("writers", "approve"),
    ] {
        for malformed in [
            None,
            Some(json!("cli")),
            Some(json!(["cli", 42])),
            Some(Value::Null),
        ] {
            let mut p = policy();
            if let Some(value) = malformed {
                p["memory"][list] = value;
            } else {
                p["memory"].as_object_mut().unwrap().remove(list);
            }
            app.policy(p);
            let before = app.indices();
            let mut input = json!({"work":"LISTS","domain":"finance"});
            if sub == "propose" {
                input["note"] = json!("Privada");
            }
            if sub == "approve" {
                input["id"] = proposal["id"].clone();
            }
            app.deny(&["memory", sub], input, &[]);
            assert_eq!(before, app.indices());
        }
    }
}

#[test]
fn run_rechaza_un_cliente_falso_y_eval_semanal_no_expone_entradas() {
    use std::os::unix::fs::PermissionsExt;
    let app = App::new();
    app.create("ASYNC_JOB", true);
    let mut p = policy();
    p["tools"] = json!(["count-bytes"]);
    app.policy(p);
    let input = json!({"work":"ASYNC_JOB","domain":"finance","tool":"count-bytes","input":{"text":"PRIVATE_ARG"}});
    app.deny(&["run"], input.clone(), &[]);
    let dir = app.path("user/.config/openshell/gateways/foreman");
    fs::create_dir_all(&dir).unwrap();
    let metadata = dir.join("metadata.json");
    fs::write(
        &metadata,
        r#"{"gateway_endpoint":"https://127.0.0.1:17670","auth_mode":"mtls","is_remote":false}"#,
    )
    .unwrap();
    let cli = app.path("user/.local/bin/openshell");
    fs::create_dir_all(cli.parent().unwrap()).unwrap();
    fs::write(
        &cli,
        r#"#!/bin/sh
set -eu
test -z "${API_TOKEN:-}" || exit 77
test "$1 $2 $5" = "--gateway foreman sandbox"
echo "$6" >> "$HOME/calls"
case "$6" in
  create) case " $* " in *" --no-auto-providers "*) exit 0;; *) exit 1;; esac;;
  exec) test ! -e "$HOME/fail" && /usr/bin/wc -c;;
  delete) exit 0;;
  *) exit 1;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&cli, fs::Permissions::from_mode(0o700)).unwrap();
    app.deny(&["run"], input.clone(), &[]);
    app.policy(policy());
    let rejected = app.raw(&["run"], input.clone(), &[]);
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("Herramienta no autorizada"));
    let mut other = input.clone();
    other["domain"] = json!("ai-research");
    let rejected = app.raw(&["run"], other, &[]);
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("dominio asignado"));
    let mut p = policy();
    p["tools"] = json!(["count-bytes"]);
    app.policy(p);
    assert!(!app.path("user/calls").exists());
    assert!(!app.events().contains("PRIVATE_ARG"));
    let report = app.ok(&["eval", "--weekly"], json!({}));
    assert_eq!(report["tools"][0]["status"], "failed");
    assert_eq!(report["recommendation"], "review");
    assert_eq!(report["hooks"].as_array().unwrap().len(), 2);
    let file = app.path("data/evaluation.json");
    let saved = fs::read_to_string(&file).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&saved).unwrap(), report);
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    assert!(!saved.contains("PRIVATE_ARG") && !saved.contains("ASYNC_JOB"));
    fs::write(
        &metadata,
        r#"{"gateway_endpoint":"https://remote.invalid","auth_mode":"mtls","is_remote":false}"#,
    )
    .unwrap();
    app.deny(&["run"], input, &[]);
}

#[test]
fn memoria_externa_rechaza_repositorios_y_el_informe_no_sigue_enlaces() {
    use std::os::unix::fs::symlink;
    let app = App::new();
    let target = app.path("user/boveda");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("MEMORY.md"), "inicial").unwrap();
    let config = app.path("data/profile.json");
    let mut profile: Value = serde_json::from_str(&fs::read_to_string(&config).unwrap()).unwrap();
    profile["brainPath"] = json!(target);
    fs::write(config, profile.to_string()).unwrap();
    app.ok(&["brain", "check"], json!({}));
    fs::create_dir(target.join(".git")).unwrap();
    app.deny(&["brain", "check"], json!({}), &[]);
    symlink(target.join("MEMORY.md"), app.path("data/evaluation.json")).unwrap();
    app.deny(&["eval", "--weekly"], json!({}), &[]);
    assert_eq!(
        fs::read_to_string(target.join("MEMORY.md")).unwrap(),
        "inicial"
    );
}

#[test]
fn dominio_personalizado_sin_politica_permite_diagnostico_y_reparacion() {
    let app = App::new();
    app.ok(
        &["domain", "create"],
        json!({"id":"sonido","title":"Sonido","guide":"Guía propia","keywords":["audio"]}),
    );
    let path = app.path("data/domains/sonido");
    fs::remove_file(path.join("policy.json")).unwrap();
    let report = app.ok(&["eval"], json!({}));
    assert_eq!(report["tools"][0]["status"], "invalid");
    let guide = fs::read(path.join("GUIDE.md")).unwrap();
    app.ok(&["domain", "init"], json!({"id":"sonido"}));
    assert_eq!(fs::read(path.join("GUIDE.md")).unwrap(), guide);
    assert_eq!(app.ok(&["eval"], json!({}))["tools"], json!([]));
}

#[test]
fn configuracion_sin_dominio_cuenta_sin_imprimir_acciones_inventadas() {
    let app = App::new();
    app.create("EJEMPLO", false);
    let db = rusqlite::Connection::open(app.path("data/flow.sqlite")).unwrap();
    let data = json!({"work":"EJEMPLO","date":chrono::Utc::now().to_rfc3339(),"action":"mensajeprivado","step":"configuracion","domains":[],"result":"blocked"});
    db.execute(
        "INSERT INTO events(work,data) VALUES('EJEMPLO',?)",
        [data.to_string()],
    )
    .unwrap();
    let report = app.ok(&["eval"], json!({}));
    assert!(!report.to_string().contains("mensajeprivado"));
    assert!(report["workflows"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["domain"] == "_general"
            && r["step"] == "configuracion"
            && r["action"] == "unknown"));
}

#[test]
fn las_notas_no_viajan_en_argv_en_ningun_orden() {
    let app = App::new();
    app.create("SECRET", true);
    let note = r#"{"work":"SECRET","domain":"finance","note":"NO-ARGUMENTOS"}"#;
    for args in [
        &["memory", note, "propose"][..],
        &["memory", "propose", note][..],
        &["run", note][..],
    ] {
        let out = app.raw(args, json!({}), &[]);
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("entrada estándar"));
    }
    assert!(!app.path("data/domains/finance/proposals").exists());
}
