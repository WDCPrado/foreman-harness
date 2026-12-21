use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Output, Stdio},
};

const TOOLS: [(&str, &str); 4] = [
    ("finance", "cash-flow"),
    ("clinical-operations", "check-schedule"),
    ("software", "diff-stat"),
    ("ai-research", "search-papers"),
];
// Tabla de restricciones: activo + dominio asignado + nombre exacto habilita;
// campos extra, overflow, formato incorrecto y límites excedidos rechazan.
// Fórmula: net = income - expenses; closing = opening + net, enteros i64.
fn restricciones_caja(opening: i64, result: &Value) -> Vec<&'static str> {
    let mut errors = vec![];
    if result["income"].as_i64().is_none_or(|v| v < 0)
        || result["expenses"].as_i64().is_none_or(|v| v < 0)
    {
        errors.push("Ingresos y gastos deben ser no negativos");
    }
    let n = result["net"].as_i64().map(i128::from);
    if n != result["income"]
        .as_i64()
        .zip(result["expenses"].as_i64())
        .map(|(i, e)| i128::from(i) - i128::from(e))
    {
        errors.push("El neto debe conservar ingresos menos gastos");
    }
    if result["closing"].as_i64().map(i128::from) != n.map(|v| i128::from(opening) + v) {
        errors.push("El cierre debe conservar apertura y neto");
    }
    errors
}
#[test]
fn modelo_caja_valida_un_saldo_manual_y_detecta_un_peso_perdido() {
    let valid = json!({"income":400,"expenses":100,"net":300,"closing":1300});
    if restricciones_caja(1000, &valid) != Vec::<&str>::new() {
        panic!("Modelo inválido: saldo manual");
    }
    let mut invalid = valid;
    invalid["closing"] = json!(1299);
    if restricciones_caja(1000, &invalid) != ["El cierre debe conservar apertura y neto"] {
        panic!("Modelo inválido: peso perdido");
    }
}
struct App(tempfile::TempDir);
impl App {
    fn new() -> Self {
        let app = Self(tempfile::tempdir().unwrap());
        for p in ["user", "project", "bin"] {
            fs::create_dir(app.path(p)).unwrap();
        }
        app.ok(&["setup", "--json"], json!({"name":"Ana","occupation":"Diseño","description":"Pruebas locales","deliverables":"Informe","kind":"design","tools":[],"clients":["codex","claude"],"obsidian":"none","steps":[{"id":"brief","label":"Brief","tools":[]}]}));
        app
    }
    fn path(&self, p: &str) -> PathBuf {
        self.0.path().join(p)
    }
    fn file(&self, domain: &str, p: &str) -> PathBuf {
        self.path(&format!("data/domains/{domain}/{p}"))
    }
    fn write(&self, domain: &str, p: &str, value: Value) {
        fs::write(self.file(domain, p), value.to_string()).unwrap();
    }
    fn raw(&self, args: &[&str], text: &str) -> Output {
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
        if let Some(v) = std::env::var_os("LD_LIBRARY_PATH") {
            cmd.env("LD_LIBRARY_PATH", v);
        }
        let mut child = cmd.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }
    fn ok(&self, args: &[&str], input: Value) -> Value {
        let out = self.raw(args, &input.to_string());
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).expect("Respuesta JSON")
    }
    fn deny(&self, args: &[&str], input: Value) {
        let out = self.raw(args, &input.to_string());
        assert!(!out.status.success(), "Debía rechazar {args:?}: {out:?}");
        let err: Value = serde_json::from_slice(&out.stderr).expect("Error JSON");
        assert!(
            err["error"]
                .as_str()
                .is_some_and(|s| !s.is_empty() && !s.contains("Comando desconocido")),
            "{err}"
        );
    }
    fn init(&self, d: &str) {
        self.ok(&["domain", "init"], json!({"id":d}));
    }
    fn enable(&self, d: &str, tool: &str) {
        let mut p: Value =
            serde_json::from_slice(&fs::read(self.file(d, "policy.json")).unwrap()).unwrap();
        p["tools"] = json!([tool]);
        self.write(d, "policy.json", p);
    }
    fn work(&self, domains: &[&str], start: bool) {
        self.ok(
            &["execute"],
            json!({"action":"create","work":"TEST","title":"Encargo local","domains":domains}),
        );
        if start {
            self.ok(&["execute"], json!({"action":"start","work":"TEST"}));
        }
    }
    fn input(d: &str, t: &str, input: Value) -> Value {
        json!({"work":"TEST","domain":d,"tool":t,"input":input})
    }
    fn run(&self, d: &str, t: &str, input: Value) -> Value {
        let out = self.ok(&["run"], Self::input(d, t, input));
        assert_eq!(out.as_object().unwrap().len(), 3);
        assert_eq!(out["domain"], d);
        assert_eq!(out["tool"], t);
        out["result"].clone()
    }
    fn ready(d: &str, t: &str) -> Self {
        let a = Self::new();
        a.init(d);
        a.enable(d, t);
        a.work(&[d], true);
        a
    }
    fn models(&self, client: &str, scope: &str) -> String {
        let out = self.raw(&["chat", client], &format!("{scope}\n/models\n/exit\n"));
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }
}
#[test]
fn init_embebe_las_cuatro_especialidades_sin_conceder_herramientas() {
    let a = App::new();
    for (d, t) in TOOLS {
        a.ok(&["domain", "init", "--plan"], json!({"id":d}));
        assert!(!a.file(d, "domain.json").exists());
        a.init(d);
        for p in [
            "domain.json",
            "GUIDE.md",
            "policy.json",
            "brain/MEMORY.md",
            "models.json",
            "hooks.json",
            "evals.json",
            &format!("skills/{t}/SKILL.md"),
        ] {
            assert!(!fs::read_to_string(a.file(d, p))
                .unwrap_or_else(|e| panic!("Falta {d}/{p}: {e}"))
                .trim()
                .is_empty());
        }
        let p: Value =
            serde_json::from_slice(&fs::read(a.file(d, "policy.json")).unwrap()).unwrap();
        assert_eq!(p["tools"], json!([]));
    }
}
#[test]
fn reparar_instala_solo_ausentes_y_conserva_contenido_y_permisos() {
    use std::os::unix::fs::PermissionsExt;
    let a = App::new();
    a.init("finance");
    for (p, text) in [
        ("GUIDE.md", "Guía propia"),
        ("brain/MEMORY.md", "Índice privado"),
        ("models.json", "{}"),
        ("hooks.json", "{}"),
        (
            "policy.json",
            r#"{"memory":{"readers":[],"proposers":[],"writers":[]},"tools":[]}"#,
        ),
    ] {
        fs::write(a.file("finance", p), text).unwrap();
        fs::set_permissions(a.file("finance", p), fs::Permissions::from_mode(0o400)).unwrap();
    }
    let skill = a.file("finance", "skills/cash-flow/SKILL.md");
    fs::remove_file(&skill).expect("Skill instalada");
    a.ok(&["domain", "init", "--plan"], json!({"id":"finance"}));
    assert!(!skill.exists());
    a.init("finance");
    assert!(skill.exists());
    for (p, text) in [
        ("GUIDE.md", "Guía propia"),
        ("brain/MEMORY.md", "Índice privado"),
        ("models.json", "{}"),
        ("hooks.json", "{}"),
    ] {
        assert_eq!(fs::read_to_string(a.file("finance", p)).unwrap(), text);
        assert_eq!(
            fs::metadata(a.file("finance", p))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o400
        );
    }
    let p: Value =
        serde_json::from_slice(&fs::read(a.file("finance", "policy.json")).unwrap()).unwrap();
    assert_eq!(p["tools"], json!([]));
    assert_eq!(p["memory"]["readers"], json!([]));
}
#[test]
fn modelos_del_alcance_respetan_cliente_y_desacuerdo_por_rol() {
    let a = App::new();
    for d in ["finance", "software"] {
        a.init(d);
    }
    a.write(
        "finance",
        "models.json",
        json!({"codex":{"research":"gpt-6.2-sol"},"claude":{"research":"sonnet"}}),
    );
    assert!(a
        .models("codex", "/new finance")
        .contains("research: gpt-6.2-sol"));
    let claude = a.models("claude", "/new finance");
    assert!(claude.contains("research: sonnet"));
    assert!(!claude.contains("research: gpt-6"));
    assert!(claude.contains("codex:gpt-6.3-astra"));
    a.write(
        "software",
        "models.json",
        json!({"codex":{"research":"gpt-6-luna"}}),
    );
    let mixed = a.models("codex", "/new finance software");
    assert!(mixed.contains("research: gpt-6-luna"));
    a.write(
        "software",
        "models.json",
        json!({"codex":{"research":"gpt-6.2-sol"}}),
    );
    assert!(a
        .models("codex", "/new finance software")
        .contains("research: gpt-6.2-sol"));
    a.work(&["finance"], true);
    assert!(a
        .models("codex", "/work TEST")
        .contains("research: gpt-6.2-sol"));
}
#[test]
fn caja_conserva_saldo_incluso_con_movimientos_negativos_y_no_redondos() {
    let a = App::ready("finance", "cash-flow");
    let result = a.run(
        "finance",
        "cash-flow",
        json!({"currency":"CLP","opening":1000,"entries":[400,-100]}),
    );
    assert_eq!(restricciones_caja(1000, &result), Vec::<&str>::new());
    assert_eq!(
        result,
        json!({"currency":"CLP","income":400,"expenses":100,"net":300,"closing":1300})
    );
    for n in 1..=100_i64 {
        let r = a.run(
            "finance",
            "cash-flow",
            json!({"currency":"USD","opening":-17,"entries":[n,-n,0]}),
        );
        assert_eq!(restricciones_caja(-17, &r), Vec::<&str>::new());
        assert_eq!(r["closing"], -17);
        assert_eq!(r["income"], n);
        assert_eq!(r["expenses"], n);
    }
    for input in [
        json!({"currency":"clp","opening":0,"entries":[1]}),
        json!({"currency":"ÑLP","opening":0,"entries":[1]}),
        json!({"currency":"CLP","opening":0,"entries":[]}),
        json!({"currency":"CLP","opening":0,"entries":[1.5]}),
        json!({"currency":"CLP","opening":i64::MAX,"entries":[1]}),
        json!({"currency":"CLP","opening":0,"entries":[i64::MIN]}),
        json!({"currency":"CLP","opening":0,"entries":[i64::MAX,1]}),
        json!({"currency":"CLP","opening":0,"entries":vec![0;1001]}),
    ] {
        a.deny(&["run"], App::input("finance", "cash-flow", input));
    }
}
#[test]
fn agenda_cuenta_pares_solapados_y_no_citas_contiguas() {
    let a = App::ready("clinical-operations", "check-schedule");
    for (slots, expected) in [
        (
            json!([{"start":"09:00","end":"09:30"},{"start":"09:30","end":"10:00"}]),
            0,
        ),
        (
            json!([{"start":"09:00","end":"10:00"},{"start":"09:15","end":"09:45"},{"start":"09:30","end":"11:00"}]),
            3,
        ),
    ] {
        assert_eq!(
            a.run(
                "clinical-operations",
                "check-schedule",
                json!({"slots":slots})
            ),
            json!({"count":slots.as_array().unwrap().len(),"conflicts":expected})
        );
    }
    for slots in [
        json!([]),
        json!([{"start":"9:00","end":"10:00"}]),
        json!([{"start":"24:00","end":"24:30"}]),
        json!([{"start":"09:60","end":"10:30"}]),
        json!([{"start":"10:00","end":"10:00"}]),
        json!([{"start":"23:00","end":"01:00"}]),
        json!([{"start":"09:00","end":"10:00","patient":"Privado"}]),
        json!(vec![json!({"start":"09:00","end":"10:00"}); 201]),
    ] {
        a.deny(
            &["run"],
            App::input(
                "clinical-operations",
                "check-schedule",
                json!({"slots":slots}),
            ),
        );
    }
}
#[test]
fn diff_cuenta_solo_hunks_y_nunca_devuelve_su_contenido() {
    let a = App::ready("software", "diff-stat");
    for patch in [
        "@@ -1 +1 @@\n-viejo\n+nuevo\n",
        "--- a/privado\n+++ b/privado\n@@ -1 +1 @@\n-viejo\n+nuevo\n\\ No newline at end of file\n",
    ] {
        assert_eq!(
            a.run("software", "diff-stat", json!({"patch":patch})),
            json!({"added":1,"removed":1})
        );
    }
    for input in [
        json!({"patch":4}),
        json!({"patch":"+sin hunk\n"}),
        json!({"patch":format!("@@ -0,0 +1,2001 @@\n{}","+x\n".repeat(2001))}),
    ] {
        a.deny(&["run"], App::input("software", "diff-stat", input));
    }
}
#[test]
fn permiso_exige_trabajo_activo_dominio_asignado_y_nombre_exacto() {
    let a = App::new();
    a.init("finance");
    a.init("software");
    let input = App::input(
        "finance",
        "cash-flow",
        json!({"currency":"CLP","opening":0,"entries":[1]}),
    );
    a.deny(&["run"], input.clone());
    a.work(&["finance"], false);
    a.enable("finance", "cash-flow");
    a.deny(&["run"], input.clone());
    a.ok(&["execute"], json!({"action":"start","work":"TEST"}));
    for tool in ["Cash-flow", "finance/cash-flow", "*"] {
        a.enable("finance", tool);
        a.deny(&["run"], input.clone());
    }
    a.enable("finance", "cash-flow");
    a.run("finance", "cash-flow", input["input"].clone());
    a.enable("software", "diff-stat");
    a.deny(
        &["run"],
        App::input(
            "software",
            "diff-stat",
            json!({"patch":"@@ -1 +1 @@\n-a\n+b\n"}),
        ),
    );
    for key in ["actor", "argv", "model"] {
        let mut invalid = input.clone();
        invalid[key] = json!("cli");
        a.deny(&["run"], invalid);
    }
    loop {
        let w = a.ok(&["query"], json!({"work":"TEST"}));
        if w["status"] == "Done" {
            break;
        }
        a.ok(
            &["execute"],
            json!({"action":"complete","work":"TEST","step":w["step"],"evidence":"Validado"}),
        );
    }
    a.deny(&["run"], input);
}
#[test]
fn campos_extra_nunca_ejecutan_codigo_ni_suplantan_respuesta_publica() {
    for (d, t, input) in [
        (
            "finance",
            "cash-flow",
            json!({"currency":"CLP","opening":0,"entries":[1]}),
        ),
        (
            "clinical-operations",
            "check-schedule",
            json!({"slots":[{"start":"09:00","end":"10:00"}]}),
        ),
        (
            "software",
            "diff-stat",
            json!({"patch":"@@ -1 +1 @@\n-a\n+b\n"}),
        ),
        (
            "ai-research",
            "search-papers",
            json!({"query":"machine learning"}),
        ),
    ] {
        let a = App::ready(d, t);
        for key in ["command", "argv", "response", "url", "extra"] {
            let mut i = input.clone();
            i[key] = json!("/bin/sh");
            a.deny(&["run"], App::input(d, t, i));
        }
    }
}
#[test]
fn hook_local_restringe_cada_unidad_sin_ampliar_el_maximo_del_motor() {
    for (d, t, small, large, max) in [
        (
            "finance",
            "cash-flow",
            json!({"currency":"CLP","opening":0,"entries":[1]}),
            json!({"currency":"CLP","opening":0,"entries":[1,2]}),
            1000,
        ),
        (
            "clinical-operations",
            "check-schedule",
            json!({"slots":[{"start":"09:00","end":"10:00"}]}),
            json!({"slots":[{"start":"09:00","end":"10:00"},{"start":"10:00","end":"11:00"}]}),
            200,
        ),
        (
            "software",
            "diff-stat",
            json!({"patch":"@@ -0,0 +1 @@\n+a\n"}),
            json!({"patch":"@@ -1 +1 @@\n-a\n+b\n"}),
            2000,
        ),
    ] {
        let a = App::ready(d, t);
        let limit = if t == "diff-stat" { 2 } else { 1 };
        a.write(d, "hooks.json", json!({}));
        a.run(d, t, large.clone());
        a.write(
            d,
            "hooks.json",
            json!({"beforeTool":{"tool":t,"limit":limit}}),
        );
        a.run(d, t, small.clone());
        a.deny(&["run"], App::input(d, t, large));
        for limit in [0, -1, max + 1] {
            a.write(
                d,
                "hooks.json",
                json!({"beforeTool":{"tool":t,"limit":limit}}),
            );
            a.deny(&["run"], App::input(d, t, small.clone()));
        }
    }
    let a = App::ready("ai-research", "search-papers");
    a.write(
        "ai-research",
        "hooks.json",
        json!({"beforeTool":{"tool":"search-papers","limit":3}}),
    );
    for query in ["abcd", "", &"a".repeat(161)] {
        a.deny(
            &["run"],
            App::input("ai-research", "search-papers", json!({"query":query})),
        );
    }
}
#[test]
fn extras_enlazados_no_se_leen_ni_se_reparan_sobre_archivos_ajenos() {
    use std::os::unix::fs::symlink;
    for p in [
        "models.json",
        "hooks.json",
        "evals.json",
        "skills/cash-flow/SKILL.md",
    ] {
        let a = App::ready("finance", "cash-flow");
        let target = a.path("privado");
        fs::write(&target, "SECRETO_AJENO").unwrap();
        let link = a.file("finance", p);
        if link.exists() {
            fs::remove_file(&link).unwrap();
        }
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(&target, &link).unwrap();
        a.deny(&["domain", "init"], json!({"id":"finance"}));
        let out = a.raw(&["eval"], "{}");
        assert!(!String::from_utf8_lossy(&out.stdout).contains("SECRETO_AJENO"));
        assert!(!String::from_utf8_lossy(&out.stderr).contains("SECRETO_AJENO"));
        assert_eq!(fs::read_to_string(&target).unwrap(), "SECRETO_AJENO");
        assert!(fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
    }
}
#[test]
fn modelos_invalidos_no_cruzan_proveedor_y_dominios_antiguos_siguen_funcionando() {
    let a = App::new();
    a.init("finance");
    for model in [
        json!({"codex":{"research":"sonnet"}}),
        json!({"otro":{"research":"gpt-6.2-sol"}}),
        json!({"codex":{"inventado":"gpt-6.2-sol"}}),
    ] {
        a.write("finance", "models.json", model);
        let text = a.models("codex", "/new finance");
        assert!(!text.contains("research: sonnet"));
        assert!(!text.contains("inventado:"));
    }
    for p in ["models.json", "hooks.json", "evals.json"] {
        fs::remove_file(a.file("finance", p)).unwrap();
    }
    a.ok(
        &["route"],
        json!({"prompt":"presupuesto","domains":["finance"]}),
    );
    assert!(a
        .models("codex", "/new finance")
        .contains("research: gpt-6-luna"));
    a.ok(
        &["domain", "create"],
        json!({"id":"sonido","title":"Sonido","guide":"Guía propia","keywords":["audio"]}),
    );
    a.ok(&["route"], json!({"prompt":"audio","domains":["sonido"]}));
    a.ok(&["eval"], json!({}));
}
#[test]
fn eval_y_semanal_prueban_solo_fixtures_y_separan_skills_modelos_y_hooks() {
    let a = App::new();
    for (d, t) in TOOLS {
        a.init(d);
        a.enable(d, t);
    }
    a.write("finance","evals.json",json!([{"input":{"currency":"CLP","opening":1000,"entries":[400,-100]},"expect":{"currency":"CLP","income":400,"expenses":100,"net":300,"closing":1300}},{"input":{"currency":"clp","opening":0,"entries":[1]},"reject":true}]));
    let response = json!({"message":{"items":[{"title":["Artículo público"],"DOI":"10.1234/example","published":{"date-parts":[[2024]]},"URL":"https://doi.org/10.1234/example"}]}});
    a.write("ai-research","evals.json",json!([{"input":{"query":"machine learning"},"response":response,"expect":{"papers":[{"title":"Artículo público","doi":"10.1234/example","year":2024,"url":"https://doi.org/10.1234/example"}]}},{"input":{"query":""},"reject":true}]));
    for args in [&["eval"][..], &["eval", "--weekly"][..]] {
        let report = a.ok(args, json!({}));
        let rows = report["tools"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        for (d, t) in TOOLS {
            let row = rows
                .iter()
                .find(|r| r["domain"] == d && r["tool"] == t)
                .expect("Herramienta habilitada");
            assert_eq!(row["status"], "passed", "{row}");
            assert!(row["total"].as_u64().unwrap() > 0);
            assert_eq!(row["passed"], row["total"]);
            assert_eq!(row.as_object().unwrap().len(), 5);
        }
        for key in ["skills", "models", "hooks"] {
            assert!(report[key].is_array(), "Falta check separado {key}");
        }
        assert!(!report.to_string().contains("machine learning"));
        assert!(!report.to_string().contains("Artículo público"));
    }
    a.write(
        "finance",
        "evals.json",
        json!([{"input":{"currency":"CLP","opening":0,"entries":[1]},"expect":{"closing":999}},{"input":{"entries":[]},"reject":true}]),
    );
    let report = a.ok(&["eval"], json!({}));
    let row = report["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["domain"] == "finance")
        .unwrap();
    assert_eq!(row["status"], "failed");
    assert_eq!(row["passed"], 1);
    assert_eq!(row["total"], 2);
}
#[test]
fn auditoria_de_calculos_no_conserva_patch_ni_parametros() {
    let a = App::ready("software", "diff-stat");
    a.run(
        "software",
        "diff-stat",
        json!({"patch":"@@ -1 +1 @@\n-SECRETO_ANTERIOR\n+SECRETO_NUEVO\n"}),
    );
    let db = rusqlite::Connection::open(a.path("data/flow.sqlite")).unwrap();
    let mut stmt = db.prepare("SELECT data FROM events").unwrap();
    for text in stmt.query_map([], |row| row.get::<_, String>(0)).unwrap() {
        let text = text.unwrap();
        assert!(!text.contains("SECRETO_"));
        assert!(!text.contains("@@"));
    }
}

#[test]
fn topes_basicos_aceptan_exactamente_el_maximo_y_caja_admite_cero() {
    let a = App::ready("finance", "cash-flow");
    a.write("finance", "hooks.json", json!({}));
    assert_eq!(
        a.run(
            "finance",
            "cash-flow",
            json!({"currency":"CLP","opening":i64::MAX,"entries":vec![0;1000]})
        ),
        json!({"currency":"CLP","income":0,"expenses":0,"net":0,"closing":i64::MAX})
    );
    a.deny(
        &["run"],
        App::input(
            "finance",
            "cash-flow",
            json!({"currency":"CLP","opening":i64::MIN,"entries":[-1]}),
        ),
    );
    let a = App::ready("clinical-operations", "check-schedule");
    a.write("clinical-operations", "hooks.json", json!({}));
    assert_eq!(
        a.run(
            "clinical-operations",
            "check-schedule",
            json!({"slots":vec![json!({"start":"00:00","end":"23:59"});200]})
        ),
        json!({"count":200,"conflicts":19900})
    );
    let a = App::ready("software", "diff-stat");
    a.write("software", "hooks.json", json!({}));
    assert_eq!(
        a.run(
            "software",
            "diff-stat",
            json!({"patch":format!("@@ -0,0 +1,1999 @@\n{}","+x\n".repeat(1999))})
        ),
        json!({"added":1999,"removed":0})
    );
}

#[test]
fn una_configuracion_incompleta_no_puede_dar_verde_a_la_evaluacion() {
    let a = App::ready("finance", "cash-flow");
    a.write(
        "finance",
        "evals.json",
        json!([{"input":{"entries":[]},"reject":true}]),
    );
    let report = a.ok(&["eval"], json!({}));
    assert_eq!(report["tools"][0]["status"], "failed");
    assert_eq!(report["domainChecks"][0]["evals"], false);
    assert_eq!(report["recommendation"], "review");
    a.write("finance", "models.json", json!({"codex":{"tests":"opus"}}));
    let report = a.ok(&["eval"], json!({}));
    assert_eq!(report["models"][0]["ok"], false);
    assert_eq!(report["domainChecks"][0]["models"], false);
}

#[test]
fn autorizar_un_nombre_en_otro_dominio_no_le_presta_la_herramienta() {
    let a = App::ready("software", "cash-flow");
    a.deny(
        &["run"],
        App::input(
            "software",
            "cash-flow",
            json!({"currency":"CLP","opening":100,"entries":[1]}),
        ),
    );
    let report = a.ok(&["eval"], json!({}));
    assert_eq!(report["tools"][0]["tool"], "unknown");
}

#[test]
fn un_dominio_sin_instalar_las_piezas_opcionales_no_genera_una_alarma() {
    let a = App::new();
    a.init("finance");
    for file in [
        "models.json",
        "hooks.json",
        "evals.json",
        "skills/cash-flow/SKILL.md",
    ] {
        fs::remove_file(a.file("finance", file)).unwrap();
    }
    let report = a.ok(&["eval"], json!({}));
    assert_eq!(report["recommendation"], "observe");
    assert_eq!(report["domainChecks"], json!([]));
    assert_eq!(report["models"][0]["ok"], true);
}

#[test]
fn el_control_invalido_mantiene_el_total_de_casos_sin_inventar_ejecuciones() {
    let a = App::ready("finance", "cash-flow");
    a.write(
        "finance",
        "hooks.json",
        json!({"beforeTool":{"tool":"cash-flow","limit":0}}),
    );
    let report = a.ok(&["eval"], json!({}));
    assert_eq!(report["domainChecks"][0]["hook"], false);
    let row = &report["tools"][0];
    assert_eq!(row["status"], "failed");
    assert_eq!(row["passed"], 0);
    assert_eq!(row["total"], 4);
}

#[test]
fn diff_cuenta_archivos_creados_o_eliminados_por_git() {
    let a = App::ready("software", "diff-stat");
    for (patch,expected) in [
        ("diff --git a/x b/x\nnew file mode 100644\nindex 0000000..abc1234\n--- /dev/null\n+++ b/x\n@@ -0,0 +1 @@\n+hola\n",json!({"added":1,"removed":0})),
        ("diff --git a/x b/x\ndeleted file mode 100755\nindex abc1234..0000000\n--- a/x\n+++ /dev/null\n@@ -1 +0,0 @@\n-hola\n",json!({"added":0,"removed":1}))
    ] {
        assert_eq!(a.run("software","diff-stat",json!({"patch":patch})),expected);
    }
}
