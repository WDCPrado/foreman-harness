use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs,
    io::Write,
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tempfile::TempDir;

const DOMINIOS: [&str; 4] = ["software", "finance", "ai-research", "clinical-operations"];
const MIXTO: &str = "Implementa tests para la agenda de la clínica y el presupuesto";

// Modelo de satisfacción de restricciones, sin función objetivo. La tabla de
// ejemplos decide la selección; el modelo verifica conjuntos, no tokeniza textos.
// Un dominio ausente nunca se selecciona; la elección explícita tiene prioridad.
fn lista(value: &Value) -> Option<Vec<&str>> {
    value.as_array()?.iter().map(Value::as_str).collect()
}

fn restricciones_dominios(input: &Value, output: &Value) -> Vec<String> {
    let Some(selected) = lista(&output["domains"]) else {
        return vec!["La selección debe ser una lista de dominios".into()];
    };
    let installed = lista(&input["installed"]).expect("Instalados del modelo");
    let expected = lista(&input["expected"]).expect("Esperados del modelo");
    let mut errors = Vec::new();
    if selected.iter().collect::<BTreeSet<_>>().len() != selected.len() {
        errors.push("Hay dominios repetidos".into());
    }
    for id in &selected {
        if !installed.contains(id) {
            errors.push(format!("No está instalado: {id}"));
        }
    }
    for id in &expected {
        if !selected.contains(id) {
            errors.push(format!("Falta el dominio: {id}"));
        }
    }
    for id in &selected {
        if !expected.contains(id) {
            errors.push(format!("Sobra el dominio: {id}"));
        }
    }
    errors
}

fn restricciones_catalogo(expected: &Value, actual: &Value) -> Vec<String> {
    ["available", "installed"]
        .into_iter()
        .filter_map(|key| {
            let valid = match (lista(&expected[key]), lista(&actual[key])) {
                (Some(mut a), Some(mut b)) => {
                    a.sort();
                    b.sort();
                    a == b
                }
                _ => false,
            };
            (!valid).then(|| format!("Catálogo incorrecto: {key}"))
        })
        .collect()
}

// Plan, reinit y rutas inseguras no pueden alterar los archivos observados.
fn restricciones_conservacion<T: PartialEq>(before: &T, after: &T) -> Vec<String> {
    if before == after {
        vec![]
    } else {
        vec!["Se alteraron archivos que debían conservarse".into()]
    }
}

#[derive(Debug)]
struct Resultado {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn restricciones_rechazo(result: &Resultado) -> Vec<String> {
    let error = serde_json::from_str::<Value>(&result.stderr).unwrap_or(Value::Null);
    let mut errors = vec![];
    if result.code != Some(1) {
        errors.push("La operación prohibida no fue rechazada".into());
    }
    if !error["error"]
        .as_str()
        .is_some_and(|text| !text.is_empty() && !text.contains("Comando desconocido"))
    {
        errors.push("Falta un error de validación del comando".into());
    }
    errors
}

// Solo las guías elegidas son públicas. Ni memorias, notas ni prompt se devuelven.
fn restricciones_contenido(include: &[&str], exclude: &[&str], output: &Value) -> Vec<String> {
    let text = output
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| output.to_string());
    let mut errors = vec![];
    for item in include {
        if !text.contains(item) {
            errors.push(format!("Falta contenido: {item}"));
        }
    }
    for item in exclude {
        if text.contains(item) {
            errors.push(format!("Se filtró contenido: {item}"));
        }
    }
    errors
}

// Cambiar el contexto conserva etapa y estado; la selección queda en la historia.
fn restricciones_trabajo(input: &Value, job: &Value) -> Vec<String> {
    let mut errors = restricciones_dominios(input, job);
    for (key, message) in [
        ("step", "Se perdió la etapa actual"),
        ("status", "Se perdió el estado actual"),
        ("steps", "No se usaron las etapas del dominio"),
    ] {
        if let Some(expected) = input.get(key) {
            if job.get(key) != Some(expected) {
                errors.push(message.into());
            }
        }
    }
    if let Some(action) = input["history_action"].as_str() {
        let event = job["history"].as_array().and_then(|events| {
            events
                .iter()
                .rev()
                .find(|event| event["action"] == action && event["result"] == "ok")
        });
        if event.is_none_or(|event| !restricciones_dominios(input, event).is_empty()) {
            errors.push("Falta la selección en la historia".into());
        }
    }
    errors
}

// Recorrido: un paso prohibido no avanza; cada autorización completa exactamente
// una etapa. Solo después de completar todas queda Done, sin acción pendiente.
fn restricciones_recorrido(steps: &[&str], completed: usize, job: &Value) -> Vec<String> {
    let mut errors = vec![];
    let actual: Vec<_> = job["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|step| step["id"].as_str())
        .collect();
    if actual != steps {
        errors.push("Cambió el recorrido esperado".into());
    }
    let done = completed == steps.len();
    if job["status"] != if done { "Done" } else { "In Progress" } {
        errors.push("Estado incorrecto para el avance".into());
    }
    if job["step"]
        != steps
            .get(completed)
            .map(|step| json!(step))
            .unwrap_or(Value::Null)
    {
        errors.push("La etapa no corresponde al avance".into());
    }
    let successful = job["history"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|event| event["action"] == "complete" && event["result"] == "ok")
        .count();
    if successful != completed {
        errors.push("Hay entregas exitosas perdidas o repetidas".into());
    }
    if done && job["actions"] != json!([]) {
        errors.push("Un trabajo cerrado no debe ofrecer acciones".into());
    }
    errors
}

#[test]
fn modelos_con_ejemplos_validos_e_invalidos_pensados_a_mano() {
    let input = json!({"installed":["software","finance"],"expected":["finance"]});
    assert_eq!(
        restricciones_dominios(&input, &json!({"domains":["finance"]})),
        Vec::<String>::new()
    );
    assert_eq!(
        restricciones_dominios(&input, &json!({"domains":["software","ai-research"]})),
        [
            "No está instalado: ai-research",
            "Falta el dominio: finance",
            "Sobra el dominio: software",
            "Sobra el dominio: ai-research"
        ]
    );
    assert_eq!(
        restricciones_dominios(&input, &json!({"domains":["finance","finance"]})),
        ["Hay dominios repetidos"]
    );
    let catalog = json!({"available":["finance"],"installed":[]});
    assert!(restricciones_catalogo(&catalog, &catalog).is_empty());
    assert_eq!(
        restricciones_catalogo(&catalog, &json!({"available":[],"installed":["finance"]})),
        [
            "Catálogo incorrecto: available",
            "Catálogo incorrecto: installed"
        ]
    );
    assert!(restricciones_conservacion(&"local", &"local").is_empty());
    assert_eq!(
        restricciones_conservacion(&"local", &"plantilla"),
        ["Se alteraron archivos que debían conservarse"]
    );
    assert!(restricciones_rechazo(&Resultado {
        code: Some(1),
        stdout: String::new(),
        stderr: r#"{"error":"ID inseguro"}"#.into()
    })
    .is_empty());
    assert_eq!(
        restricciones_rechazo(&Resultado {
            code: Some(0),
            stdout: String::new(),
            stderr: "{}".into()
        }),
        [
            "La operación prohibida no fue rechazada",
            "Falta un error de validación del comando"
        ]
    );
    assert!(restricciones_contenido(&["guía"], &["secreto"], &json!("guía")).is_empty());
    assert_eq!(
        restricciones_contenido(&["guía"], &["secreto"], &json!("secreto")),
        ["Falta contenido: guía", "Se filtró contenido: secreto"]
    );
    let input = json!({"installed":["finance"],"expected":["finance"],"step":"brief","status":"In Progress","steps":[{"id":"brief"}],"history_action":"create"});
    let valid = json!({"domains":["finance"],"step":"brief","status":"In Progress","steps":[{"id":"brief"}],"history":[{"action":"create","result":"ok","domains":["finance"]}]});
    assert!(restricciones_trabajo(&input, &valid).is_empty());
    assert_eq!(
        restricciones_trabajo(
            &input,
            &json!({"domains":["finance"],"step":"otra","status":"Todo","steps":[],"history":[]})
        ),
        [
            "Se perdió la etapa actual",
            "Se perdió el estado actual",
            "No se usaron las etapas del dominio",
            "Falta la selección en la historia"
        ]
    );
    let valid = json!({"status":"Done","step":null,"steps":[{"id":"brief"}],"actions":[],"history":[{"action":"complete","result":"ok"}]});
    assert!(restricciones_recorrido(&["brief"], 1, &valid).is_empty());
    assert_eq!(
        restricciones_recorrido(&["brief"], 0, &valid),
        [
            "Estado incorrecto para el avance",
            "La etapa no corresponde al avance",
            "Hay entregas exitosas perdidas o repetidas"
        ]
    );
}

#[derive(Debug, PartialEq)]
enum Archivos {
    Ausente,
    Enlace(PathBuf),
    Carpeta(BTreeMap<OsString, Archivos>),
    Archivo(Vec<u8>, u32),
}

fn snapshot(path: &Path) -> Archivos {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Archivos::Ausente,
        Err(error) => panic!("No se pudo observar {}: {error}", path.display()),
    };
    if metadata.file_type().is_symlink() {
        Archivos::Enlace(fs::read_link(path).unwrap())
    } else if metadata.is_dir() {
        Archivos::Carpeta(
            fs::read_dir(path)
                .unwrap()
                .map(|entry| {
                    let entry = entry.unwrap();
                    (entry.file_name(), snapshot(&entry.path()))
                })
                .collect(),
        )
    } else {
        Archivos::Archivo(
            fs::read(path).unwrap(),
            metadata.permissions().mode() & 0o777,
        )
    }
}

struct Entorno {
    root: TempDir,
    user: PathBuf,
    home: PathBuf,
    cwd: PathBuf,
}

impl Entorno {
    fn nuevo() -> Self {
        let root = tempfile::Builder::new()
            .prefix("fh-domains-")
            .tempdir()
            .unwrap();
        let user = root.path().join("user");
        let home = root.path().join("private");
        let cwd = root.path().join("project");
        fs::create_dir(&user).unwrap();
        fs::create_dir(&cwd).unwrap();
        let env = Self {
            root,
            user,
            home,
            cwd,
        };
        env.run(
            &["setup", "--json"],
            json!({"name":"Ana","occupation":"Desarrolladora","description":"Software de agenda",
            "kind":"software","tools":[],"deliverables":"Aplicación","clients":[],"obsidian":"none",
            "steps":[{"id":"brief","label":"Brief","tools":[]}]}),
        );
        env
    }

    fn raw_en(&self, args: &[&str], data: Value, cwd: &Path) -> Resultado {
        let mut command = Command::new(env!("CARGO_BIN_EXE_fh"));
        command
            .args(args)
            .current_dir(cwd)
            .env_clear()
            .env("HOME", &self.user)
            .env("FH_HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.user.join(".config"))
            .env("XDG_DATA_HOME", self.user.join(".local/share"))
            .env("XDG_CACHE_HOME", self.user.join(".cache"))
            .env("PATH", self.user.join(".local/bin"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Solo se conserva el cargador de las bibliotecas del entorno Rust.
        if let Some(path) = std::env::var_os("LD_LIBRARY_PATH") {
            command.env("LD_LIBRARY_PATH", path);
        }
        let mut child = command
            .spawn()
            .expect("Debe arrancar el CLI nativo de Cargo");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(data.to_string().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        Resultado {
            code: output.status.code(),
            stdout: String::from_utf8(output.stdout).unwrap(),
            stderr: String::from_utf8(output.stderr).unwrap(),
        }
    }

    fn raw(&self, args: &[&str], data: Value) -> Resultado {
        self.raw_en(args, data, &self.cwd)
    }

    fn run(&self, args: &[&str], data: Value) -> Value {
        let output = self.raw(args, data);
        assert_eq!(output.code, Some(0), "{args:?}: {output:?}");
        serde_json::from_str(&output.stdout).expect("El CLI debe devolver JSON")
    }

    fn instalar(&self, ids: &[&str]) {
        for id in ids {
            self.run(&["domain", "init"], json!({"id":id}));
        }
    }

    fn crear(&self, work: &str, domains: &[&str]) -> Value {
        self.run(
            &["execute"],
            json!({"action":"create","work":work,"title":"Encargo de prueba","domains":domains}),
        )
    }

    fn query(&self, work: &str) -> Value {
        self.run(&["query"], json!({"work":work}))
    }
    fn dominio(&self, id: &str) -> PathBuf {
        self.home.join("domains").join(id)
    }
}

fn verificar_dominios(installed: &[&str], expected: &[&str], real: &Value) {
    assert_eq!(
        restricciones_dominios(&json!({"installed":installed,"expected":expected}), real),
        Vec::<String>::new()
    );
}

fn verificar_rechazo(result: &Resultado) {
    assert_eq!(
        restricciones_rechazo(result),
        Vec::<String>::new(),
        "{result:?}"
    );
}

#[test]
fn perfil_software_ofrece_cuatro_plantillas_sin_instalarlas() {
    let f = Entorno::nuevo();
    assert!(restricciones_catalogo(
        &json!({"available":DOMINIOS,"installed":[]}),
        &f.run(&["domain", "list"], json!({}))
    )
    .is_empty());
}

#[test]
fn plan_no_escribe_e_instalar_solo_crea_la_plantilla_elegida() {
    let f = Entorno::nuevo();
    let before = snapshot(f.root.path());
    f.run(&["domain", "init", "--plan"], json!({"id":"finance"}));
    assert!(restricciones_conservacion(&before, &snapshot(f.root.path())).is_empty());
    f.instalar(&["finance"]);
    let entries = fs::read_dir(f.home.join("domains"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        entries,
        BTreeSet::from(["INDEX.md".to_owned(), "finance".to_owned()])
    );
    for file in ["domain.json", "GUIDE.md", "brain/MEMORY.md"] {
        let content = fs::read_to_string(f.dominio("finance").join(file)).unwrap();
        assert!(!content.trim().is_empty(), "Falta {file}");
        if file == "domain.json" {
            assert_eq!(
                serde_json::from_str::<Value>(&content).unwrap()["id"],
                "finance"
            );
        }
    }
    assert_eq!(
        f.run(&["domain", "list"], json!({}))["installed"],
        json!(["finance"])
    );
}

#[test]
fn reinstalar_conserva_guia_y_memoria_locales() {
    let f = Entorno::nuevo();
    f.instalar(&["finance"]);
    let domain = f.dominio("finance");
    fs::write(domain.join("GUIDE.md"), "Guía financiera local").unwrap();
    fs::write(domain.join("brain/MEMORY.md"), "Recuerdos privados").unwrap();
    let before = snapshot(&domain);
    f.instalar(&["finance"]);
    assert!(restricciones_conservacion(&before, &snapshot(&domain)).is_empty());
}

#[test]
fn doscientas_variantes_respetan_palabras_completas_tildes_y_mayusculas() {
    let f = Entorno::nuevo();
    f.instalar(&DOMINIOS);
    let cases: [(&str, &[&str]); 10] = [
        (MIXTO, &["software", "clinical-operations", "finance"]),
        ("Noticias de IA", &["ai-research"]),
        ("la farmacia", &[]),
        ("Hola, buen día", &[]),
        ("", &[]),
        ("presupuesto", &["finance"]),
        ("clínica", &["clinical-operations"]),
        ("tests", &["software"]),
        ("presupuestoso testsofobia preclínicamente", &[]),
        ("IA, ia; IA!", &["ai-research"]),
    ];
    let mut seed = 19_u32;
    for i in 0..200 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let (text, expected) = cases[i % cases.len()];
        let bits = seed >> 16;
        let mut prompt = if bits & 1 != 0 {
            text.to_uppercase()
        } else {
            text.to_owned()
        };
        if bits & 2 != 0 {
            // Solo transforma los ejemplos, no calcula sus dominios esperados.
            for (accented, plain) in [
                ('á', 'a'),
                ('é', 'e'),
                ('í', 'i'),
                ('ó', 'o'),
                ('ú', 'u'),
                ('Á', 'A'),
                ('É', 'E'),
                ('Í', 'I'),
                ('Ó', 'O'),
                ('Ú', 'U'),
            ] {
                prompt = prompt.replace(accented, &plain.to_string());
            }
        }
        if bits & 4 != 0 {
            prompt = format!("¿{prompt}?");
        }
        let real = f.run(&["route"], json!({"prompt":prompt}));
        assert!(
            restricciones_dominios(&json!({"installed":DOMINIOS,"expected":expected}), &real)
                .is_empty(),
            "{i}: {prompt}: {real}"
        );
    }
}

#[test]
fn las_senales_no_activan_dominios_ausentes() {
    let f = Entorno::nuevo();
    verificar_dominios(&[], &[], &f.run(&["route"], json!({"prompt":MIXTO})));
    f.instalar(&["finance"]);
    verificar_dominios(
        &["finance"],
        &["finance"],
        &f.run(&["route"], json!({"prompt":MIXTO})),
    );
    verificar_dominios(
        &["finance"],
        &[],
        &f.run(&["route"], json!({"prompt":"Noticias de IA"})),
    );
}

#[test]
fn seleccion_explicita_manda_incluso_si_esta_vacia() {
    let f = Entorno::nuevo();
    f.instalar(&DOMINIOS);
    for domains in [&[][..], &["ai-research"][..], &["finance", "software"][..]] {
        verificar_dominios(
            &DOMINIOS,
            domains,
            &f.run(&["route"], json!({"prompt":MIXTO,"domains":domains})),
        );
    }
}

#[test]
fn seleccion_sin_instalar_o_insegura_se_rechaza_al_enrutar_y_crear() {
    let f = Entorno::nuevo();
    f.instalar(&["finance"]);
    for (i, domain) in ["software", "desconocido", "../finance"].iter().enumerate() {
        verificar_rechazo(&f.raw(&["route"], json!({"prompt":MIXTO,"domains":[domain]})));
        let work = format!("INVALID-{i}");
        verificar_rechazo(&f.raw(
            &["execute"],
            json!({"action":"create","work":work,"title":"Inválido","domains":[domain]}),
        ));
        assert_eq!(f.query(&work)["actions"], json!(["create"]));
    }
}

#[test]
fn seleccion_persiste_en_create_query_e_historia_entre_procesos() {
    let f = Entorno::nuevo();
    let domains = ["finance", "clinical-operations"];
    f.instalar(&domains);
    verificar_dominios(&domains, &domains, &f.crear("DOM-1", &domains));
    assert!(restricciones_trabajo(
        &json!({"installed":domains,"expected":domains,"history_action":"create"}),
        &f.query("DOM-1")
    )
    .is_empty());
    let jobs = f.run(&["query"], json!({}));
    verificar_dominios(
        &domains,
        &domains,
        jobs.as_array()
            .unwrap()
            .iter()
            .find(|j| j["work"] == "DOM-1")
            .unwrap(),
    );
}

#[test]
fn caso_g_incluye_software_si_esta_instalado_y_no_lo_inventa() {
    for installed in [&[][..], &["software"][..]] {
        let f = Entorno::nuevo();
        f.instalar(installed);
        f.run(
            &["execute"],
            json!({"action":"create","work":"DOM-G","title":"Investigar","code":"G"}),
        );
        verificar_dominios(installed, installed, &f.query("DOM-G"));
    }
}

#[test]
fn animacion_admite_plan_creacion_privada_y_coincidencia_de_frase() {
    let f = Entorno::nuevo();
    let input = json!({"id":"animation","title":"Animación","keywords":["animación 3D"],"guide":"# Guía de animación local"});
    let before = snapshot(f.root.path());
    f.run(&["domain", "create", "--plan"], input.clone());
    assert!(restricciones_conservacion(&before, &snapshot(f.root.path())).is_empty());
    f.run(&["domain", "create"], input.clone());
    let domain = f.dominio("animation");
    let manifest: Value =
        serde_json::from_slice(&fs::read(domain.join("domain.json")).unwrap()).unwrap();
    for field in ["id", "title", "keywords"] {
        assert_eq!(manifest[field], input[field]);
    }
    assert_eq!(
        fs::read_to_string(domain.join("GUIDE.md")).unwrap().trim(),
        input["guide"].as_str().unwrap()
    );
    assert!(!fs::read_to_string(domain.join("brain/MEMORY.md"))
        .unwrap()
        .trim()
        .is_empty());
    let entries = fs::read_dir(f.home.join("domains"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        entries,
        BTreeSet::from(["INDEX.md".to_owned(), "animation".to_owned()])
    );
    assert_eq!(fs::read_dir(&f.cwd).unwrap().count(), 0);
    assert_eq!(
        f.run(&["domain", "list"], json!({}))["installed"],
        json!(["animation"])
    );
    for prompt in ["Hagamos ANIMACION 3D", "animación 3D"] {
        verificar_dominios(
            &["animation"],
            &["animation"],
            &f.run(&["route"], json!({"prompt":prompt})),
        );
    }
    verificar_dominios(
        &["animation"],
        &[],
        &f.run(&["route"], json!({"prompt":"preanimación 3Des"})),
    );
}

#[test]
fn crear_sin_domains_detecta_el_titulo_y_guarda_la_seleccion() {
    let f = Entorno::nuevo();
    f.instalar(&DOMINIOS);
    f.run(
        &["execute"],
        json!({"action":"create","work":"DOM-TITLE","title":MIXTO}),
    );
    assert!(restricciones_trabajo(&json!({"installed":DOMINIOS,"expected":["software","clinical-operations","finance"],"history_action":"create"}),&f.query("DOM-TITLE")).is_empty());
}

#[test]
fn finance_sin_workflow_ni_code_usa_sus_etapas_privadas() {
    let f = Entorno::nuevo();
    f.instalar(&["finance"]);
    let spec: Value =
        serde_json::from_slice(&fs::read(f.dominio("finance").join("domain.json")).unwrap())
            .unwrap();
    assert!(!spec["steps"]
        .as_array()
        .expect("Etapas financieras")
        .is_empty());
    f.crear("DOM-FINANCE", &["finance"]);
    assert!(restricciones_trabajo(&json!({"installed":["finance"],"expected":["finance"],"steps":spec["steps"],"history_action":"create"}),&f.query("DOM-FINANCE")).is_empty());
    f.run(&["execute"], json!({"work":"DOM-FINANCE","action":"start"}));
    assert!(restricciones_trabajo(&json!({"installed":["finance"],"expected":["finance"],"steps":spec["steps"],"step":spec["steps"][0]["id"],"status":"In Progress"}),&f.query("DOM-FINANCE")).is_empty());
}

#[test]
fn cambiar_dominios_en_brief_conserva_etapa_estado_e_historia() {
    let f = Entorno::nuevo();
    f.instalar(&["software"]);
    f.crear("DOM-CHANGE", &[]);
    f.run(&["execute"], json!({"work":"DOM-CHANGE","action":"start"}));
    let before = f.query("DOM-CHANGE");
    f.run(
        &["execute"],
        json!({"work":"DOM-CHANGE","step":"brief","action":"domains","domains":["software"]}),
    );
    let after = f.query("DOM-CHANGE");
    assert!(restricciones_trabajo(&json!({"installed":["software"],"expected":["software"],"step":"brief","status":"In Progress","steps":before["steps"],"history_action":"domains"}),&after).is_empty());
    let previous = before["history"].as_array().unwrap();
    assert_eq!(
        &after["history"].as_array().unwrap()[..previous.len()],
        previous
    );
    assert_eq!(
        after["history"].as_array().unwrap().last().unwrap()["action"],
        "domains"
    );
}

fn marcar_contenidos(f: &Entorno, ids: &[&str]) {
    for id in ids {
        fs::write(f.dominio(id).join("GUIDE.md"), format!("GUIA-{id}-PUBLICA")).unwrap();
        fs::write(
            f.dominio(id).join("brain/MEMORY.md"),
            format!("MEMORIA-{id}-PRIVADA"),
        )
        .unwrap();
        fs::write(
            f.dominio(id).join("brain/nota.md"),
            format!("NOTA-{id}-PRIVADA"),
        )
        .unwrap();
    }
    fs::write(f.home.join("brain/MEMORY.md"), "MEMORIA-GLOBAL-PRIVADA").unwrap();
}

#[test]
fn contexto_incluye_solo_guias_elegidas_sin_memorias_ni_notas() {
    let f = Entorno::nuevo();
    f.instalar(&DOMINIOS);
    marcar_contenidos(&f, &DOMINIOS);
    f.crear("DOM-CTX", &["finance", "clinical-operations"]);
    assert!(restricciones_contenido(
        &["GUIA-finance-PUBLICA", "GUIA-clinical-operations-PUBLICA"],
        &[
            "GUIA-software-PUBLICA",
            "GUIA-ai-research-PUBLICA",
            "MEMORIA-",
            "NOTA-"
        ],
        &f.run(&["context"], json!({"work":"DOM-CTX"}))
    )
    .is_empty());
    f.crear("DOM-EMPTY", &[]);
    assert!(restricciones_contenido(
        &[],
        &["GUIA-", "MEMORIA-", "NOTA-"],
        &f.run(&["context"], json!({"work":"DOM-EMPTY"}))
    )
    .is_empty());
}

#[test]
fn permisos_de_contexto_y_remember_impiden_filtrar_o_escribir_memorias() {
    let f = Entorno::nuevo();
    f.instalar(&["finance", "clinical-operations", "software"]);
    marcar_contenidos(&f, &["finance", "clinical-operations", "software"]);
    f.crear("DOM-PERMISSIONS", &["finance", "clinical-operations"]);
    let selected = f.run(
        &["context"],
        json!({"work":"DOM-PERMISSIONS","domains":["finance"]}),
    );
    let denied = [
        f.raw(
            &["context"],
            json!({"work":"DOM-PERMISSIONS","domains":["software"]}),
        ),
        f.raw(
            &["context"],
            json!({"work":"DOM-PERMISSIONS","domains":["finance"],"resource":"brain"}),
        ),
    ];
    let brain = f.home.join("brain");
    let before = snapshot(&brain);
    let remembered = f.raw(
        &["remember"],
        json!({"domain":"finance","note":"NOTA-SOLO-DEL-DOMINIO"}),
    );
    let after = snapshot(&brain);
    assert!(restricciones_contenido(
        &["GUIA-finance-PUBLICA"],
        &[
            "GUIA-clinical-operations-PUBLICA",
            "GUIA-software-PUBLICA",
            "MEMORIA-",
            "NOTA-"
        ],
        &selected
    )
    .is_empty());
    for result in denied.iter().chain(std::iter::once(&remembered)) {
        verificar_rechazo(result);
        assert!(restricciones_contenido(
            &[],
            &["GUIA-", "MEMORIA-", "NOTA-"],
            &json!({"stdout":result.stdout,"stderr":result.stderr})
        )
        .is_empty());
    }
    assert!(restricciones_conservacion(&before, &after).is_empty());
}

fn hook(f: &Entorno, cwd: &Path) -> String {
    let prompt = format!("{MIXTO} MARCADOR-PRIVADO-DEL-PROMPT");
    let data = json!({"cwd":cwd,"prompt":prompt});
    let claude = f.raw(&["hook"], data.clone());
    assert_eq!(claude.code, Some(0));
    let codex = f.run(&["hook", "--codex"], data);
    assert_eq!(
        codex["hookSpecificOutput"]["hookEventName"],
        "UserPromptSubmit"
    );
    assert_eq!(
        codex["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .trim(),
        claude.stdout.trim()
    );
    assert!(restricciones_contenido(
        &[],
        &["GUIA-", "MEMORIA-", MIXTO, "MARCADOR-PRIVADO-DEL-PROMPT"],
        &json!(claude.stdout)
    )
    .is_empty());
    claude.stdout
}

#[test]
fn hook_sugiere_sin_trabajo_y_muestra_ids_solo_en_su_carpeta_con_paridad_codex() {
    let f = Entorno::nuevo();
    f.instalar(&DOMINIOS);
    marcar_contenidos(&f, &DOMINIOS);
    assert!(restricciones_contenido(
        &["software", "clinical-operations", "finance"],
        &["ai-research"],
        &json!(hook(&f, &f.cwd))
    )
    .is_empty());
    let neighbor = f.root.path().join("project2");
    let child = f.cwd.join("child");
    fs::create_dir(&neighbor).unwrap();
    fs::create_dir(&child).unwrap();
    f.crear("DOM-HOOK", &["ai-research"]);
    let indirecta = f.cwd.join("../project2");
    assert!(restricciones_contenido(
        &[],
        &["DOM-HOOK", "ai-research"],
        &json!(hook(&f, &indirecta))
    )
    .is_empty());
    // El chat automático de otra ventana no se anuncia. Un encargo ACP-123 de un equipo sí.
    let automatico = format!("ACP-{}", "0a".repeat(16));
    f.crear(&automatico, &["finance"]);
    f.crear("ACP-123", &["ai-research"]);
    assert!(restricciones_contenido(
        &["DOM-HOOK", "ACP-123"],
        &[&automatico],
        &json!(hook(&f, &f.cwd))
    )
    .is_empty());
    for cwd in [&f.cwd, &child] {
        assert!(
            restricciones_contenido(&["DOM-HOOK", "ai-research"], &[], &json!(hook(&f, cwd)))
                .is_empty()
        );
    }
    assert!(restricciones_contenido(
        &[],
        &["DOM-HOOK", "ai-research"],
        &json!(hook(&f, &neighbor))
    )
    .is_empty());
}

#[test]
fn ids_inseguros_o_inexistentes_se_rechazan_sin_escribir_incluso_en_plan() {
    let f = Entorno::nuevo();
    for id in [
        "../escape",
        "/tmp/escape",
        "finance/../../escape",
        "..",
        "finance\\escape",
        "desconocido",
    ] {
        for args in [&["domain", "init"][..], &["domain", "init", "--plan"][..]] {
            let before = snapshot(f.root.path());
            verificar_rechazo(&f.raw(args, json!({"id":id})));
            assert!(restricciones_conservacion(&before, &snapshot(f.root.path())).is_empty());
        }
    }
}

#[test]
fn enlaces_simbolicos_se_rechazan_sin_alterar_sus_destinos() {
    for part in [
        "domains",
        "domains/finance",
        "domains/finance/domain.json",
        "domains/finance/GUIDE.md",
        "domains/finance/brain",
        "domains/finance/brain/MEMORY.md",
    ] {
        let f = Entorno::nuevo();
        let target = f.root.path().join("ajeno");
        let link = f.home.join(part);
        if ["domains", "domains/finance", "domains/finance/brain"].contains(&part) {
            fs::create_dir(&target).unwrap();
        } else {
            fs::write(&target, "Contenido ajeno que no debe cambiar").unwrap();
        }
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(&target, &link).unwrap();
        let before = snapshot(f.root.path());
        verificar_rechazo(&f.raw(&["domain", "init"], json!({"id":"finance"})));
        assert!(
            restricciones_conservacion(&before, &snapshot(f.root.path())).is_empty(),
            "{part}"
        );
    }
}

#[test]
fn contexto_rechaza_guia_enlazada_sin_revelar_archivo_ajeno() {
    let f = Entorno::nuevo();
    f.instalar(&["finance"]);
    f.crear("DOM-LINK", &["finance"]);
    let target = f.root.path().join("privado.md");
    let guide = f.dominio("finance").join("GUIDE.md");
    fs::write(&target, "SECRETO-AJENO").unwrap();
    fs::remove_file(&guide).unwrap();
    symlink(&target, &guide).unwrap();
    let before = snapshot(f.root.path());
    let result = f.raw(&["context"], json!({"work":"DOM-LINK"}));
    verificar_rechazo(&result);
    assert!(restricciones_contenido(
        &[],
        &["SECRETO-AJENO"],
        &json!({"stdout":result.stdout,"stderr":result.stderr})
    )
    .is_empty());
    assert!(restricciones_conservacion(&before, &snapshot(f.root.path())).is_empty());
}

// Estos IDs vienen del contrato de las plantillas, nunca se calculan a partir
// del trabajo que está bajo prueba. Se verifica cada transición y su historia.
fn recorrer_hasta_done(f: &Entorno, work: &str, domains: &[&str], steps: &[&str]) {
    assert_eq!(f.query(work)["status"], "Todo");
    f.run(&["execute"], json!({"work":work,"action":"start"}));
    let mut previous = f.query(work);
    assert_eq!(
        restricciones_recorrido(steps, 0, &previous),
        Vec::<String>::new()
    );
    for (index, step) in steps.iter().enumerate() {
        let forbidden = f.raw(&["execute"],json!({"work":work,"action":"complete","step":"etapa-prohibida","evidence":"No debe avanzar"}));
        verificar_rechazo(&forbidden);
        let blocked = f.query(work);
        assert!(restricciones_recorrido(steps, index, &blocked).is_empty());
        verificar_dominios(&DOMINIOS, domains, &blocked);
        let old_history = previous["history"].as_array().unwrap();
        let history = blocked["history"].as_array().unwrap();
        assert_eq!(history.len(), old_history.len() + 1);
        assert_eq!(&history[..old_history.len()], old_history);
        assert_eq!(history.last().unwrap()["result"], "blocked");
        assert_eq!(history.last().unwrap()["action"], "complete");
        f.run(&["execute"],json!({"work":work,"action":"complete","step":step,"evidence":"Resultado revisado y autorizado"}));
        let after = f.query(work);
        assert_eq!(
            restricciones_recorrido(steps, index + 1, &after),
            Vec::<String>::new(),
            "{work}, etapa {step}"
        );
        verificar_dominios(&DOMINIOS, domains, &after);
        let successful = after["history"].as_array().unwrap();
        assert_eq!(successful.len(), history.len() + 1);
        assert_eq!(&successful[..history.len()], history);
        let event = successful.last().unwrap();
        assert_eq!(event["action"], "complete");
        assert_eq!(event["result"], "ok");
        assert_eq!(event["step"], *step);
        previous = after;
    }
    let closed = f.query(work);
    assert_eq!(closed["status"], "Done");
    verificar_rechazo(&f.raw(&["execute"],json!({"work":work,"action":"complete","step":steps.last().unwrap(),"evidence":"No repetir la entrega"})));
    assert!(restricciones_recorrido(steps, steps.len(), &f.query(work)).is_empty());
}

#[test]
fn cuatro_dominios_y_un_combinado_llegan_a_done_sin_saltar_etapas() {
    let f = Entorno::nuevo();
    f.instalar(&DOMINIOS);
    let cases: [(&str, &[&str], &[&str]); 5] = [
        ("DONE-SOFTWARE", &["software"], &["research"]),
        (
            "DONE-FINANCE",
            &["finance"],
            &["gather", "analyze", "reconcile"],
        ),
        (
            "DONE-AI",
            &["ai-research"],
            &["question", "experiment", "evaluate"],
        ),
        (
            "DONE-CLINIC",
            &["clinical-operations"],
            &["map", "plan", "verify"],
        ),
        (
            "DONE-MIXED",
            &["finance", "clinical-operations"],
            &["brief"],
        ),
    ];
    for (work, domains, steps) in cases {
        if work == "DONE-SOFTWARE" {
            f.run(&["execute"],json!({"action":"create","work":work,"title":"Investigar software","domains":domains,"code":"G"}));
        } else {
            f.crear(work, domains);
        }
        recorrer_hasta_done(&f, work, domains, steps);
    }
    let text = f.raw(&["hook"], json!({"cwd":f.cwd})).stdout;
    assert!(
        !text.contains("DONE-"),
        "Los encargos cerrados dejan de aparecer en el hook"
    );
}

#[test]
fn plantilla_explicita_prevalece_en_un_dominio_y_en_un_combinado() {
    let f = Entorno::nuevo();
    f.instalar(&DOMINIOS);
    f.run(&["workflow","add"],json!({"name":"acordado","steps":[{"id":"prepare","label":"Preparar","tools":[]},{"id":"deliver","label":"Entregar","tools":[]}]}));
    for (work, domains) in [
        ("FLOW-ONE", &["finance"][..]),
        ("FLOW-MIX", &["finance", "clinical-operations"][..]),
    ] {
        f.run(&["execute"],json!({"action":"create","work":work,"title":"Plan acordado","domains":domains,"workflow":"acordado"}));
        recorrer_hasta_done(&f, work, domains, &["prepare", "deliver"]);
    }
}

#[test]
fn un_dominio_no_instala_archivos_en_un_repositorio_anidado() {
    for part in ["domains", "domains/finance", "domains/finance/brain"] {
        let f = Entorno::nuevo();
        fs::create_dir_all(f.home.join(part).join(".git")).unwrap();
        let before = snapshot(f.root.path());
        verificar_rechazo(&f.raw(&["domain", "init"], json!({"id":"finance"})));
        assert!(restricciones_conservacion(&before, &snapshot(f.root.path())).is_empty());
    }
}

#[test]
fn linear_y_la_creacion_rechazan_la_misma_configuracion_enlazada() {
    let f = Entorno::nuevo();
    let file = f.root.path().join("config.json");
    fs::write(
        &file,
        json!({"team":"Studio","project":"Print"}).to_string(),
    )
    .unwrap();
    symlink(&file, f.cwd.join("linear.json")).unwrap();
    verificar_rechazo(&f.raw(&["linear"],json!({"action":"create","title":"Cartel","type":"Feature","criteria":["PDF","Revisión"],"description":"Arte"})));
    verificar_rechazo(&f.raw(&["execute"],json!({"action":"create","code":"A","work":"ST-1","title":"Arte","card":{"team":"Studio","project":"Print","status":"Todo","id":"ST-1"}})));
    fs::remove_file(&file).unwrap();
    verificar_rechazo(&f.raw(
        &["execute"],
        json!({"action":"create","code":"A","work":"ST-2","title":"Sin recibo"}),
    ));
}

#[test]
fn los_cli_directos_reciben_la_misma_guia_sin_memoria_ni_encargos_ambiguos() {
    let f = Entorno::nuevo();
    f.instalar(&DOMINIOS);
    marcar_contenidos(&f, &DOMINIOS);
    let file = f.home.join("profile.json");
    let mut profile: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    profile["clients"] = json!(["codex", "claude"]);
    fs::write(&file, profile.to_string()).unwrap();
    fs::create_dir(f.home.join("native")).unwrap();
    let message = json!({"cwd":f.cwd,"prompt":"software"});
    let check = |guide: Option<&str>| {
        let codex = f.run(&["hook", "--codex"], message.clone());
        let ctx = codex["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap();
        assert_eq!(ctx.trim(), f.raw(&["hook"], message.clone()).stdout.trim());
        assert!(!ctx.contains("MEMORIA-") && !ctx.contains("NOTA-"));
        assert_eq!(ctx.matches("GUIA-").count(), usize::from(guide.is_some()));
        if let Some(id) = guide {
            assert!(ctx.contains(&format!("GUIA-{id}-PUBLICA")));
        }
    };
    check(Some("software"));
    let run = |prompt| {
        f.raw(&["hook"], json!({"cwd":f.cwd,"prompt":prompt}))
            .stdout
    };
    assert!(!run("software y finanzas").contains("GUIA-"));
    assert!(run("finance").contains("GUIA-finance-PUBLICA"));
    let long = "regla".repeat(3500);
    fs::write(f.dominio("ai-research").join("GUIDE.md"), &long).unwrap();
    assert!(run("ai-research").contains(&long));
    f.crear("UNO", &[]);
    f.crear("DOS", &["finance"]);
    f.crear("TRES", &["finance"]);
    check(Some("finance"));
    f.crear("CUATRO", &["ai-research"]);
    check(None);
}

// FH040 · Tabla de decisión del contexto por carpeta (sin optimización):
// - path finance/cierre/ventas: una guía con raíz, cierre y ventas, en ese orden.
// - sin path: raíz e índice de hijas directas con GUIDE.md; ningún descendiente.
// - fuera del encargo, .., enlaces, archivos o brain/skills/evals: rechazo.
// Los marcadores y nombres esperados son literales del contrato de cada ejemplo.
fn restricciones_contexto_carpeta(
    output: &Value,
    ordered: &[&str],
    index: &[&str],
    forbidden: &[&str],
) -> Vec<String> {
    let mut errors = Vec::new();
    if output["guides"].as_array().map(Vec::len) != Some(1) {
        errors.push("Debe devolverse una sola rama de guías".into());
    }
    let Some(guide) = output["guides"][0]["guide"].as_str() else {
        errors.push("Falta el texto en guides[0].guide".into());
        return errors;
    };
    let mut previous = None;
    for marker in ordered {
        match guide.find(marker) {
            None => errors.push(format!("Falta guía de la rama: {marker}")),
            Some(position) => {
                if previous.is_some_and(|p| position <= p) {
                    errors.push(format!("Guía fuera de orden: {marker}"));
                }
                previous = Some(position);
            }
        }
    }
    for name in index {
        if !guide.contains(name) {
            errors.push(format!("Falta hija directa en el índice: {name}"));
        }
    }
    errors.extend(restricciones_contenido(&[], forbidden, output));
    errors
}

#[test]
fn modelo_contexto_por_carpeta_con_rama_e_indice_resueltos_a_mano() {
    let valid_branch = json!({"guides":[{"guide":"RAIZ\nCIERRE\nVENTAS"}]});
    if restricciones_contexto_carpeta(
        &valid_branch,
        &["RAIZ", "CIERRE", "VENTAS"],
        &[],
        &["AJENA"],
    ) != Vec::<String>::new()
    {
        panic!("Preparación inválida: la rama resuelta a mano debe ser factible");
    }
    let reversed = json!({"guides":[{"guide":"VENTAS\nCIERRE\nRAIZ"}]});
    if restricciones_contexto_carpeta(&reversed, &["RAIZ", "CIERRE", "VENTAS"], &[], &[])
        != ["Guía fuera de orden: CIERRE", "Guía fuera de orden: VENTAS"]
    {
        panic!("Preparación inválida: el modelo debe detectar el orden invertido");
    }
    let valid_index = json!({"guides":[{"guide":"RAIZ\nHijas: cierre, inversiones"}]});
    if restricciones_contexto_carpeta(
        &valid_index,
        &["RAIZ"],
        &["cierre", "inversiones"],
        &["VENTAS"],
    ) != Vec::<String>::new()
    {
        panic!("Preparación inválida: el índice resuelto a mano debe ser factible");
    }
    let invalid_index = json!({"guides":[{"guide":"RAIZ\nVENTAS"}]});
    if restricciones_contexto_carpeta(&invalid_index, &["RAIZ"], &["cierre"], &["VENTAS"])
        != [
            "Falta hija directa en el índice: cierre",
            "Se filtró contenido: VENTAS",
        ]
    {
        panic!("Preparación inválida: el modelo debe detectar índice ausente y filtración");
    }
}

fn escribir_guia_carpeta(f: &Entorno, relative: &str, content: &str) {
    let folder = f.home.join("domains").join(relative);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("GUIDE.md"), content).unwrap();
}

fn entorno_contexto_carpetas() -> Entorno {
    let f = Entorno::nuevo();
    f.instalar(&["finance", "software"]);
    for (folder, content) in [
        ("finance", "GUIA-FINANCE-RAIZ"),
        ("finance/cierre", "GUIA-CIERRE-PUBLICA"),
        ("finance/cierre/ventas", "GUIA-VENTAS-PUBLICA"),
        ("finance/cierre/compras", "GUIA-COMPRAS-HERMANA"),
        ("finance/cierre/ventas/detalle", "GUIA-DETALLE-DESCENDIENTE"),
        ("finance/inversiones", "GUIA-INVERSIONES-HERMANA"),
        ("finance/sin-guia/oculta", "GUIA-OCULTA-DESCENDIENTE"),
        ("software", "GUIA-SOFTWARE-HERMANO"),
    ] {
        escribir_guia_carpeta(&f, folder, content);
    }
    f.crear("CTX-CARPETAS", &["finance", "software"]);
    f
}

#[test]
fn contexto_carpeta_carga_raiz_cierre_y_ventas_en_orden_sin_dominios_hermanos() {
    let f = entorno_contexto_carpetas();
    let output = f.run(
        &["context"],
        json!({"work":"CTX-CARPETAS","path":"finance/cierre/ventas"}),
    );
    assert_eq!(
        restricciones_contexto_carpeta(
            &output,
            &[
                "GUIA-FINANCE-RAIZ",
                "GUIA-CIERRE-PUBLICA",
                "GUIA-VENTAS-PUBLICA"
            ],
            &[],
            &[
                "GUIA-SOFTWARE-HERMANO",
                "GUIA-INVERSIONES-HERMANA",
                "GUIA-COMPRAS-HERMANA",
                "GUIA-DETALLE-DESCENDIENTE",
                "GUIA-OCULTA-DESCENDIENTE"
            ],
        ),
        Vec::<String>::new(),
        "{output}"
    );
}

#[test]
fn contexto_carpeta_sin_path_ofrece_hijas_directas_en_la_guia_sin_leer_descendientes() {
    let f = entorno_contexto_carpetas();
    f.crear("CTX-RAIZ", &["finance"]);
    let output = f.run(&["context"], json!({"work":"CTX-RAIZ"}));
    assert_eq!(
        restricciones_contexto_carpeta(
            &output,
            &["GUIA-FINANCE-RAIZ"],
            &["cierre", "inversiones"],
            &[
                "GUIA-CIERRE-PUBLICA",
                "GUIA-VENTAS-PUBLICA",
                "GUIA-INVERSIONES-HERMANA",
                "GUIA-COMPRAS-HERMANA",
                "GUIA-DETALLE-DESCENDIENTE",
                "GUIA-OCULTA-DESCENDIENTE",
                "sin-guia",
                "ventas",
                "compras",
                "detalle",
                "oculta"
            ],
        ),
        Vec::<String>::new(),
        "{output}"
    );
}

#[test]
fn contexto_carpeta_path_raiz_ofrece_indice_y_solo_la_rama_elegida() {
    let f = entorno_contexto_carpetas();
    let output = f.run(
        &["context"],
        json!({"work":"CTX-CARPETAS","path":"finance"}),
    );
    assert_eq!(
        restricciones_contexto_carpeta(
            &output,
            &["GUIA-FINANCE-RAIZ"],
            &["cierre", "inversiones"],
            &[
                "GUIA-CIERRE-PUBLICA",
                "GUIA-VENTAS-PUBLICA",
                "GUIA-INVERSIONES-HERMANA",
                "GUIA-SOFTWARE-HERMANO"
            ],
        ),
        Vec::<String>::new(),
        "{output}"
    );
}

fn verificar_rechazo_contexto_carpeta(f: &Entorno, path: &str) -> Vec<String> {
    let before = snapshot(f.root.path());
    let result = f.raw(&["context"], json!({"work":"CTX-CARPETAS","path":path}));
    let mut errors = restricciones_rechazo(&result);
    errors.extend(restricciones_contenido(
        &[],
        &["GUIA-", "SECRETO-AJENO"],
        &json!({"stdout":result.stdout,"stderr":result.stderr}),
    ));
    errors.extend(restricciones_conservacion(
        &before,
        &snapshot(f.root.path()),
    ));
    errors
}

fn verificar_rutas_rechazadas(f: &Entorno, paths: &[&str]) {
    // Evalúa toda la tabla antes de fallar para informar cada clase incumplida.
    let violations: Vec<_> = paths
        .iter()
        .filter_map(|path| {
            let errors = verificar_rechazo_contexto_carpeta(f, path);
            (!errors.is_empty()).then(|| format!("{path}: {errors:?}"))
        })
        .collect();
    assert_eq!(violations, Vec::<String>::new());
}

#[test]
fn contexto_carpeta_rechaza_dominio_instalado_pero_ajeno_al_encargo() {
    let f = entorno_contexto_carpetas();
    f.instalar(&["ai-research"]);
    escribir_guia_carpeta(&f, "ai-research", "SECRETO-AJENO");
    escribir_guia_carpeta(&f, "ai-research/experimentos", "SECRETO-AJENO");
    verificar_rutas_rechazadas(&f, &["ai-research", "ai-research/experimentos"]);
}

#[test]
fn contexto_carpeta_rechaza_parentales_aun_si_regresan_a_una_rama_asignada() {
    let f = entorno_contexto_carpetas();
    verificar_rutas_rechazadas(
        &f,
        &[
            "..",
            "../finance",
            "finance/../software",
            "finance/cierre/../inversiones",
            "finance/cierre/ventas/../../cierre",
            "finance/../../brain",
        ],
    );
}

#[test]
fn contexto_carpeta_rechaza_archivos_como_destino_o_componente() {
    let f = entorno_contexto_carpetas();
    fs::write(f.dominio("finance").join("informe.md"), "SECRETO-AJENO").unwrap();
    verificar_rutas_rechazadas(
        &f,
        &[
            "finance/GUIDE.md",
            "finance/informe.md",
            "finance/informe.md/ventas",
            "finance/cierre/ventas/GUIDE.md",
        ],
    );
}

#[test]
fn contexto_carpeta_rechaza_carpetas_internas_en_cualquier_nivel() {
    let f = entorno_contexto_carpetas();
    for relative in [
        "brain",
        "skills",
        "evals",
        "proposals",
        "cierre/brain",
        "cierre/skills",
        "cierre/evals",
        "cierre/proposals",
    ] {
        escribir_guia_carpeta(&f, &format!("finance/{relative}"), "SECRETO-AJENO");
    }
    verificar_rutas_rechazadas(
        &f,
        &[
            "finance/brain",
            "finance/skills",
            "finance/evals",
            "finance/proposals",
            "finance/cierre/brain",
            "finance/cierre/skills",
            "finance/cierre/evals",
            "finance/cierre/proposals",
        ],
    );
}

#[test]
fn contexto_carpeta_rechaza_enlaces_en_destino_ancestros_y_guias() {
    let mut violations = Vec::new();
    for part in [
        "finance/cierre",
        "finance/cierre/ventas",
        "finance/cierre/GUIDE.md",
        "finance/cierre/ventas/GUIDE.md",
    ] {
        let f = entorno_contexto_carpetas();
        let target = f.root.path().join("ajeno");
        let link = f.home.join("domains").join(part);
        if part.ends_with("GUIDE.md") {
            fs::write(&target, "SECRETO-AJENO").unwrap();
            fs::remove_file(&link).unwrap();
        } else {
            fs::create_dir_all(target.join("ventas")).unwrap();
            fs::write(target.join("GUIDE.md"), "SECRETO-AJENO").unwrap();
            fs::write(target.join("ventas/GUIDE.md"), "SECRETO-AJENO").unwrap();
            fs::remove_dir_all(&link).unwrap();
        }
        symlink(&target, &link).unwrap();
        let errors = verificar_rechazo_contexto_carpeta(&f, "finance/cierre/ventas");
        if !errors.is_empty() {
            violations.push(format!("{part}: {errors:?}"));
        }
    }
    // Un enlace a una carpeta legítima del mismo dominio también se rechaza.
    let f = entorno_contexto_carpetas();
    symlink(
        f.dominio("finance").join("cierre/ventas"),
        f.dominio("finance").join("atajo"),
    )
    .unwrap();
    let errors = verificar_rechazo_contexto_carpeta(&f, "finance/atajo");
    if !errors.is_empty() {
        violations.push(format!("atajo interno: {errors:?}"));
    }
    assert_eq!(violations, Vec::<String>::new());
}

#[test]
fn el_indice_se_actualiza_por_nivel_sin_sobrescribir_notas_ni_leer_assets() {
    let f = entorno_contexto_carpetas();
    let root = f.dominio("finance");
    let leaf = root.join("cierre/ventas");
    fs::create_dir(leaf.join("assets")).unwrap();
    fs::write(leaf.join("assets/ejemplo.xlsx"), "INTERNO").unwrap();
    fs::write(leaf.join("INDEX.md"), "Cierre diario de caja\n").unwrap();
    f.run(&["domain", "index"], json!({}));
    let index = |folder: &Path| fs::read_to_string(folder.join("INDEX.md")).unwrap();
    assert!(index(&f.home).contains("domains/finance/INDEX.md"));
    assert!(index(&root).contains("cierre/INDEX.md"));
    assert!(!index(&root).contains("ejemplo.xlsx"));
    assert!(index(&root.join("cierre")).contains("ventas/INDEX.md"));
    assert!(index(&leaf).contains("assets/ejemplo.xlsx"));
    assert!(!index(&leaf).contains("INTERNO"));
    fs::remove_file(leaf.join("assets/ejemplo.xlsx")).unwrap();
    f.run(&["domain", "index"], json!({}));
    assert!(index(&leaf).contains("Cierre diario de caja"));
    assert!(!index(&leaf).contains("ejemplo.xlsx"));
    assert!(!root.join("brain/INDEX.md").exists());
}

#[test]
fn un_indice_enlazado_nunca_se_escribe_ni_se_entrega() {
    let f = entorno_contexto_carpetas();
    let target = f.root.path().join("fuera");
    fs::write(&target, "PROTEGIDO").unwrap();
    symlink(&target, f.dominio("finance").join("cierre/ventas/INDEX.md")).unwrap();
    verificar_rechazo(&f.raw(&["domain", "index"], json!({})));
    verificar_rechazo(&f.raw(
        &["context"],
        json!({"work":"CTX-CARPETAS","path":"finance/cierre/ventas"}),
    ));
    assert_eq!(fs::read_to_string(target).unwrap(), "PROTEGIDO");
}

#[test]
fn mencionar_una_rama_no_la_carga_y_una_ruta_explicita_solo_abre_esa_rama() {
    let f = entorno_contexto_carpetas();
    let file = f.home.join("profile.json");
    let mut profile: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    profile["clients"] = json!(["codex", "claude"]);
    fs::write(&file, profile.to_string()).unwrap();
    fs::create_dir(f.home.join("native")).unwrap();
    let hook = |prompt: &str| {
        f.run(&["hook", "--codex"], json!({"cwd":f.cwd,"prompt":prompt}))["hookSpecificOutput"]
            ["additionalContext"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let general = hook("Revisa el cierre, no abras ventas");
    assert!(!general.contains("GUIA-"), "{general}");
    assert!(!general.contains("GUIA-VENTAS-PUBLICA"));
    let specific = hook("finance/cierre/ventas: revisa solo esta rama");
    assert!(specific.contains("GUIA-VENTAS-PUBLICA"), "{specific}");
    assert!(!specific.contains("GUIA-COMPRAS-HERMANA"));
    assert!(!specific.contains("GUIA-SOFTWARE-HERMANO"));
}

#[test]
fn el_mapa_general_y_el_de_dominios_indexan_solo_su_nivel_y_preservan_las_notas() {
    let f = entorno_contexto_carpetas();
    let general = f.home.join("general");
    fs::create_dir_all(general.join("personas")).unwrap();
    fs::write(general.join("INDEX.md"), "Preferencias de prueba").unwrap();
    fs::write(general.join("personas/INDEX.md"), "DETALLE_GENERAL").unwrap();
    f.run(&["domain", "index"], json!({}));
    let root = fs::read_to_string(f.home.join("INDEX.md")).unwrap();
    assert!(root.contains("general/INDEX.md"));
    assert!(root.contains("domains/INDEX.md"));
    assert!(!root.contains("DETALLE_GENERAL"));
    let general = fs::read_to_string(general.join("INDEX.md")).unwrap();
    assert!(general.contains("personas/INDEX.md") && general.contains("Preferencias de prueba"));
    let domains = fs::read_to_string(f.home.join("domains/INDEX.md")).unwrap();
    assert!(domains.contains("finance/INDEX.md") && !domains.contains("cierre"));
    let ctx = f.run(
        &["context"],
        json!({"work":"CTX-CARPETAS","path":"finance/cierre"}),
    );
    assert!(!ctx.to_string().contains("DETALLE_GENERAL"));
}
