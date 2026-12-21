use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    os::{
        fd::FromRawFd,
        unix::{
            fs::{symlink, PermissionsExt},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

// Modelo manual de decisión, sin optimización:
// read/propose = trabajo activo × dominio asignado × permiso × rama navegable.
// software/proyectos además requiere proyecto de job.root y política project-note.
// approve = condiciones revalidadas × propuesta vinculada × writer; nunca redirige.
// Sin path y path=dominio conservan brain/MEMORY.md y sus respuestas originales.
// Rama: falta MEMORY => lectura vacía; sólo aprobar lo crea privado (0600).
// Proponer y leer conservan todo; aprobar añade una vez sólo al destino.
fn restricciones_decision(allowed: bool, output: &Output) -> Vec<&'static str> {
    let mut errors = vec![];
    if output.status.success() != allowed {
        errors.push("Decisión contraria al contrato");
    }
    if !allowed {
        let value: Value = serde_json::from_slice(&output.stderr).unwrap_or(Value::Null);
        if !value["error"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && !s.contains("Comando desconocido"))
        {
            errors.push("Falta rechazo de validación");
        }
    }
    errors
}
fn restricciones_destino(
    before: &BTreeMap<String, Vec<u8>>,
    after: &BTreeMap<String, Vec<u8>>,
    target: &str,
    note: &str,
    approved: bool,
) -> Vec<&'static str> {
    let mut errors = vec![];
    let mut a = before.clone();
    let mut b = after.clone();
    let old = a.remove(target);
    let new = b.remove(target);
    if a != b {
        errors.push("Se modificó memoria o guía ajena al destino");
    }
    if approved {
        let content = new
            .as_deref()
            .and_then(|v| std::str::from_utf8(v).ok())
            .unwrap_or("");
        if !content.starts_with(std::str::from_utf8(old.as_deref().unwrap_or_default()).unwrap())
            || content.matches(note).count() != 1
        {
            errors.push("La nota debe conservar el contenido y aparecer una vez");
        }
    } else if old != new {
        errors.push("Se escribió antes de aprobar");
    }
    errors
}
#[test]
fn modelo_manual_de_decision_y_destino_exclusivo() {
    use std::os::unix::process::ExitStatusExt;
    let ok = Output {
        status: std::process::ExitStatus::from_raw(0),
        stdout: vec![],
        stderr: vec![],
    };
    let denied = Output {
        status: std::process::ExitStatus::from_raw(256),
        stdout: vec![],
        stderr: br#"{"error":"No autorizado"}"#.to_vec(),
    };
    if !restricciones_decision(true, &ok).is_empty() {
        panic!("Modelo inválido: permitido");
    }
    if !restricciones_decision(false, &denied).is_empty() {
        panic!("Modelo inválido: denegado");
    }
    if restricciones_decision(false, &ok)
        != [
            "Decisión contraria al contrato",
            "Falta rechazo de validación",
        ]
    {
        panic!("Modelo inválido: bypass");
    }
    let before = BTreeMap::from([
        ("destino".into(), b"Antes\n".to_vec()),
        ("general".into(), b"General".to_vec()),
    ]);
    let valid = BTreeMap::from([
        ("destino".into(), b"Antes\nNota".to_vec()),
        ("general".into(), b"General".to_vec()),
    ]);
    if !restricciones_destino(&before, &valid, "destino", "Nota", true).is_empty() {
        panic!("Modelo inválido: aprobación");
    }
    if !restricciones_destino(&before, &before, "destino", "Nota", false).is_empty() {
        panic!("Modelo inválido: propuesta");
    }
    let invalid = BTreeMap::from([
        ("destino".into(), b"Nota Nota".to_vec()),
        ("general".into(), b"Alterada".to_vec()),
    ]);
    if restricciones_destino(&before, &invalid, "destino", "Nota", true)
        != [
            "Se modificó memoria o guía ajena al destino",
            "La nota debe conservar el contenido y aparecer una vez",
        ]
    {
        panic!("Modelo inválido: escritura ajena y duplicación");
    }
    if restricciones_destino(&before, &valid, "destino", "Nota", false)
        != ["Se escribió antes de aprobar"]
    {
        panic!("Modelo inválido: escritura anticipada");
    }
}

struct App {
    root: tempfile::TempDir,
}
impl App {
    fn new() -> Self {
        let app = Self {
            root: tempfile::Builder::new()
                .prefix("fh-folder-memory-")
                .tempdir()
                .unwrap(),
        };
        for dir in ["user", "project/.git", "other/.git", "bin"] {
            fs::create_dir_all(app.path(dir)).unwrap();
        }
        // Repos ficticios: no ejecutan git ni leen configuración personal.
        for dir in ["project", "other"] {
            fs::write(
                app.path(&format!("{dir}/.git/HEAD")),
                "ref: refs/heads/main\n",
            )
            .unwrap();
        }
        app.ok(&["setup", "--json"], json!({"name":"Ana","occupation":"Diseñadora","description":"Prueba aislada","deliverables":"Informe","kind":"design","tools":[],"clients":[],"obsidian":"none","steps":[{"id":"brief","label":"Brief","tools":[]}]}));
        for id in ["finance", "software", "ai-research"] {
            app.ok(&["domain", "init"], json!({"id":id}));
        }
        for branch in [
            "finance/cierre",
            "finance/cierre/ventas",
            "finance/cierre/compras",
            "software/proyectos",
            "software/proyectos/actual",
            "software/proyectos/actual/api",
            "software/proyectos/otro",
            "ai-research/experimentos",
        ] {
            app.branch(branch);
        }
        app.create("MEM", &["finance", "software"], true);
        app
    }
    fn path(&self, p: &str) -> PathBuf {
        self.root.path().join(p)
    }
    fn branch(&self, branch: &str) {
        let p = self.path(&format!("data/domains/{branch}"));
        fs::create_dir_all(&p).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(p.join("GUIDE.md"), format!("GUIA {branch}\n")).unwrap();
    }
    fn private(&self, p: &str, content: &str) {
        let p = self.path(p);
        fs::write(&p, content).unwrap();
        fs::set_permissions(p, fs::Permissions::from_mode(0o600)).unwrap();
    }
    fn command(&self, args: &[&str], actor: &str, cwd: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_fh"));
        cmd.args(args)
            .current_dir(self.path(cwd))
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
        if actor == "codex" {
            cmd.env("CODEX_THREAD_ID", "folder-test");
        }
        if actor == "claude" {
            cmd.env("CLAUDE_CODE_SESSION_ID", "folder-test");
        }
        cmd
    }
    fn raw(&self, args: &[&str], input: Value, actor: &str, cwd: &str) -> Output {
        let mut child = self.command(args, actor, cwd).spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }
    fn ok(&self, args: &[&str], input: Value) -> Value {
        self.as_actor(args, input, "cli", "project")
    }
    fn as_actor(&self, args: &[&str], input: Value, actor: &str, cwd: &str) -> Value {
        let o = self.raw(args, input, actor, cwd);
        assert_eq!(
            restricciones_decision(true, &o),
            Vec::<&str>::new(),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        serde_json::from_slice(&o.stdout).expect("Respuesta JSON")
    }
    fn deny(&self, args: &[&str], input: Value, actor: &str) {
        let before = self.snapshot();
        let o = self.raw(args, input, actor, "project");
        assert_eq!(
            restricciones_decision(false, &o),
            Vec::<&str>::new(),
            "{args:?}: {o:?}"
        );
        assert_eq!(
            before,
            self.snapshot(),
            "Un rechazo modificó memoria o guías"
        );
    }
    fn create(&self, work: &str, domains: &[&str], active: bool) {
        self.ok(
            &["execute"],
            json!({"action":"create","work":work,"title":"Prueba de carpeta","domains":domains}),
        );
        if active {
            self.ok(&["execute"], json!({"action":"start","work":work}));
        }
    }
    fn input(&self, path: Option<&str>) -> Value {
        let mut v = json!({"work":"MEM","domain":"finance"});
        if let Some(p) = path {
            v["path"] = json!(p);
        }
        v
    }
    fn propose(&self, path: &str, note: &str) -> Value {
        let mut v = self.input(Some(path));
        v["domain"] = json!(path.split('/').next().unwrap());
        v["note"] = json!(note);
        self.ok(&["memory", "propose"], v)
    }
    fn approval(&self, domain: &str, proposal: &Value) -> Value {
        json!({"work":"MEM","domain":domain,"id":proposal["id"]})
    }
    fn policy(&self, domain: &str) -> Value {
        serde_json::from_slice(
            &fs::read(self.path(&format!("data/domains/{domain}/policy.json"))).unwrap(),
        )
        .unwrap()
    }
    fn set_policy(&self, domain: &str, policy: Value) {
        fs::write(
            self.path(&format!("data/domains/{domain}/policy.json")),
            policy.to_string(),
        )
        .unwrap();
    }
    fn project_policy(&self) {
        let mut p = self.policy("software");
        p["projectTools"] = json!(["project-note"]);
        p["projectNotes"] = json!({(self.path("project").to_str().unwrap()):"actual",(self.path("other").to_str().unwrap()):"otro"});
        self.set_policy("software", p);
    }
    fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
        fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
            for e in fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                let meta = fs::symlink_metadata(&p).unwrap();
                if meta.is_dir() {
                    walk(root, &p, out);
                } else if ["MEMORY.md", "GUIDE.md", "INDEX.md"]
                    .iter()
                    .any(|s| p.file_name().unwrap() == *s)
                {
                    let bytes = if meta.file_type().is_symlink() {
                        fs::read_link(&p)
                            .unwrap()
                            .as_os_str()
                            .as_encoded_bytes()
                            .to_vec()
                    } else {
                        fs::read(&p).unwrap()
                    };
                    out.insert(
                        p.strip_prefix(root).unwrap().to_str().unwrap().to_owned(),
                        bytes,
                    );
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.path("data"), &self.path("data"), &mut out);
        out
    }
    fn read_branch(&self, path: &str) -> Value {
        let mut v = self.input(Some(path));
        v["domain"] = json!(path.split('/').next().unwrap());
        self.ok(&["memory", "read"], v)
    }
    fn terminal(&self, input: Value, answer: &str) -> (Output, String) {
        let (mut master, mut slave) = (-1, -1);
        assert_eq!(
            unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    std::ptr::null(),
                )
            },
            0
        );
        let mut tty = unsafe { fs::File::from_raw_fd(master) };
        unsafe {
            libc::fcntl(master, libc::F_SETFL, libc::O_NONBLOCK);
        }
        let mut cmd = self.command(&["memory", "approve"], "cli", "project");
        unsafe {
            cmd.pre_exec(move || {
                if libc::setsid() < 0 || libc::ioctl(slave, libc::TIOCSCTTY, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                libc::close(master);
                libc::close(slave);
                Ok(())
            });
        }
        let mut child = cmd.spawn().unwrap();
        unsafe {
            libc::close(slave);
        }
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
        let mut transcript = String::new();
        let mut sent = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let mut buf = [0; 4096];
            if let Ok(n) = tty.read(&mut buf) {
                transcript.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            if !sent && transcript.contains("guardarla") {
                tty.write_all(format!("{answer}\n").as_bytes()).unwrap();
                sent = true;
            }
            if child.try_wait().unwrap().is_some() {
                break;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        (child.wait_with_output().unwrap(), transcript)
    }
}

#[test]
fn leer_rama_lee_solo_su_memoria_sin_guias_indices_ancestros_ni_hermanas() {
    let a = App::new();
    for (p, text) in [
        ("finance/brain/MEMORY.md", "DOMINIO_PRIVADO"),
        ("finance/cierre/MEMORY.md", "ANCESTRO_PRIVADO"),
        ("finance/cierre/ventas/MEMORY.md", "VENTAS_PRIVADO"),
        ("finance/cierre/compras/MEMORY.md", "HERMANA_PRIVADA"),
    ] {
        a.private(&format!("data/domains/{p}"), text);
    }
    let before = a.snapshot();
    let v = a.read_branch("finance/cierre/ventas");
    assert_eq!(v["content"], "VENTAS_PRIVADO");
    assert_eq!(
        restricciones_destino(
            &before,
            &a.snapshot(),
            "domains/finance/cierre/ventas/MEMORY.md",
            "",
            false
        ),
        Vec::<&str>::new()
    );
}
#[test]
fn memoria_ausente_se_lee_vacia_y_solo_aprobar_la_crea_privada_una_vez() {
    let a = App::new();
    let target = "domains/finance/cierre/ventas/MEMORY.md";
    let before = a.snapshot();
    assert_eq!(a.read_branch("finance/cierre/ventas")["content"], "");
    let p = a.propose("finance/cierre/ventas", "NOTA_VENTAS_041");
    assert_eq!(
        restricciones_destino(&before, &a.snapshot(), target, "NOTA_VENTAS_041", false),
        Vec::<&str>::new()
    );
    for _ in 0..2 {
        assert_eq!(
            a.ok(&["memory", "approve"], a.approval("finance", &p))["status"],
            "approved"
        );
        assert_eq!(
            restricciones_destino(&before, &a.snapshot(), target, "NOTA_VENTAS_041", true),
            Vec::<&str>::new()
        );
        assert_eq!(
            fs::metadata(a.path(&format!("data/{target}")))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}
#[test]
fn aprobar_conserva_memoria_existente_y_no_toca_indices_guias_ni_memoria_general() {
    let a = App::new();
    a.private("data/domains/finance/cierre/ventas/MEMORY.md", "ANTERIOR\n");
    a.private("data/domains/finance/cierre/ventas/INDEX.md", "INDICE\n");
    let before = a.snapshot();
    let p = a.propose("finance/cierre/ventas", "APRENDIZAJE_041");
    a.ok(&["memory", "approve"], a.approval("finance", &p));
    assert_eq!(
        restricciones_destino(
            &before,
            &a.snapshot(),
            "domains/finance/cierre/ventas/MEMORY.md",
            "APRENDIZAJE_041",
            true
        ),
        Vec::<&str>::new()
    );
}
#[test]
fn sin_path_y_path_dominio_conservan_respuestas_destino_e_identificador_originales() {
    let a = App::new();
    let before = a.snapshot();
    let original = a.ok(&["memory", "read"], a.input(None));
    assert_eq!(
        a.ok(&["memory", "read"], a.input(Some("finance"))),
        original
    );
    let mut input = a.input(None);
    input["note"] = json!("NOTA_DOMINIO_041");
    let p = a.ok(&["memory", "propose"], input);
    assert_eq!(a.propose("finance", "NOTA_DOMINIO_041"), p);
    assert_eq!(p, json!({"id":p["id"],"status":"pending"}));
    a.ok(&["memory", "approve"], a.approval("finance", &p));
    assert_eq!(
        restricciones_destino(
            &before,
            &a.snapshot(),
            "domains/finance/brain/MEMORY.md",
            "NOTA_DOMINIO_041",
            true
        ),
        Vec::<&str>::new()
    );
}
#[test]
fn mismo_texto_en_dos_ramas_tiene_ids_distintos_y_approve_no_necesita_path() {
    let a = App::new();
    let before = a.snapshot();
    let p = a.propose("finance/cierre/ventas", "NOTA_COMPARTIDA_041");
    let q = a.propose("finance/cierre/compras", "NOTA_COMPARTIDA_041");
    assert_ne!(p["id"], q["id"]);
    assert_eq!(a.propose("finance/cierre/ventas", "NOTA_COMPARTIDA_041"), p);
    a.ok(&["memory", "approve"], a.approval("finance", &p));
    assert_eq!(
        restricciones_destino(
            &before,
            &a.snapshot(),
            "domains/finance/cierre/ventas/MEMORY.md",
            "NOTA_COMPARTIDA_041",
            true
        ),
        Vec::<&str>::new()
    );
    a.ok(&["memory", "approve"], a.approval("finance", &q));
    assert_eq!(
        a.read_branch("finance/cierre/compras")["content"]
            .as_str()
            .unwrap()
            .matches("NOTA_COMPARTIDA_041")
            .count(),
        1
    );
}
#[test]
fn rutas_ajenas_internas_inexistentes_y_no_navegables_se_rechazan() {
    let a = App::new();
    for p in [
        "finance/brain",
        "finance/skills",
        "finance/evals",
        "finance/cierre/brain",
        "finance/cierre/skills",
        "finance/cierre/evals",
        "finance/sin-guia/oculta",
    ] {
        a.branch(p);
    }
    fs::remove_file(a.path("data/domains/finance/sin-guia/GUIDE.md")).ok();
    let paths = [
        "",
        "..",
        "../finance",
        "finance/../software",
        "finance/cierre/../cierre/ventas",
        "/finance/cierre",
        "finance//cierre",
        "finance/./cierre",
        "finance/inexistente",
        "finance/sin-guia/oculta",
        "finance/brain",
        "finance/skills",
        "finance/evals",
        "finance/cierre/brain",
        "finance/cierre/skills",
        "finance/cierre/evals",
        "finance/GUIDE.md",
        "finance/cierre/ventas/MEMORY.md",
        "ai-research/experimentos",
        "software/proyectos/actual",
    ];
    for path in paths {
        for sub in ["read", "propose"] {
            let mut input = a.input(Some(path));
            if sub == "propose" {
                input["note"] = json!("NO_GUARDAR");
            }
            a.deny(&["memory", sub], input, "cli");
        }
    }
}
#[test]
fn rama_y_memoria_enlazadas_o_publicas_se_rechazan() {
    for kind in ["rama", "ancestro", "guia", "memoria", "publica"] {
        let a = App::new();
        let leaf = a.path("data/domains/finance/cierre/ventas");
        a.private("outside", "SECRETO_EXTERIOR");
        match kind {
            "rama" | "ancestro" => {
                let p = if kind == "rama" {
                    leaf.clone()
                } else {
                    a.path("data/domains/finance/cierre")
                };
                fs::rename(&p, a.path("outside-dir")).unwrap();
                symlink(a.path("outside-dir"), p).unwrap();
            }
            "guia" => {
                fs::remove_file(leaf.join("GUIDE.md")).unwrap();
                symlink(a.path("outside"), leaf.join("GUIDE.md")).unwrap();
            }
            "memoria" => {
                symlink(a.path("outside"), leaf.join("MEMORY.md")).unwrap();
            }
            _ => {
                fs::write(leaf.join("MEMORY.md"), "PUBLICA").unwrap();
                fs::set_permissions(leaf.join("MEMORY.md"), fs::Permissions::from_mode(0o644))
                    .unwrap();
            }
        }
        a.deny(
            &["memory", "read"],
            a.input(Some("finance/cierre/ventas")),
            "cli",
        );
        let mut v = a.input(Some("finance/cierre/ventas"));
        v["note"] = json!("NO_GUARDAR");
        a.deny(&["memory", "propose"], v, "cli");
        assert_eq!(
            fs::read_to_string(a.path("outside")).unwrap(),
            "SECRETO_EXTERIOR"
        );
    }
}
#[test]
fn memoria_de_rama_exige_0600_exacto_al_leer_proponer_y_aprobar() {
    for mode in [0o400, 0o700, 0o640, 0o644, 0o1600, 0o2600, 0o4600] {
        let a = App::new();
        let p = a.propose("finance/cierre/ventas", "NO_CAMBIAR_PERMISOS_041");
        let memory = a.path("data/domains/finance/cierre/ventas/MEMORY.md");
        a.private("data/domains/finance/cierre/ventas/MEMORY.md", "ANTERIOR");
        fs::set_permissions(&memory, fs::Permissions::from_mode(mode)).unwrap();
        a.deny(
            &["memory", "read"],
            a.input(Some("finance/cierre/ventas")),
            "cli",
        );
        let mut v = a.input(Some("finance/cierre/ventas"));
        v["note"] = json!("NO_GUARDAR");
        a.deny(&["memory", "propose"], v, "cli");
        a.deny(&["memory", "approve"], a.approval("finance", &p), "cli");
        assert_eq!(
            fs::metadata(&memory).unwrap().permissions().mode() & 0o7777,
            mode
        );
    }
}

#[test]
fn memoria_historica_conserva_modos_privados_anteriores_sin_path() {
    for mode in [0o400, 0o700] {
        let a = App::new();
        let memory = a.path("data/domains/finance/brain/MEMORY.md");
        a.private("data/domains/finance/brain/MEMORY.md", "LEGADO");
        fs::set_permissions(&memory, fs::Permissions::from_mode(mode)).unwrap();
        assert_eq!(
            a.ok(&["memory", "read"], a.input(None))["content"],
            "LEGADO"
        );
        let p = a.propose("finance", "NOTA_LEGADO_041");
        a.ok(&["memory", "approve"], a.approval("finance", &p));
        assert!(fs::read_to_string(memory)
            .unwrap()
            .contains("NOTA_LEGADO_041"));
    }
}

#[test]
fn ruta_no_elude_asignacion_estado_ni_permisos_de_lectura_propuesta_y_escritura() {
    let a = App::new();
    a.create("TODO", &["finance"], false);
    a.create("AJENO", &["software"], true);
    for work in ["TODO", "AJENO", "INEXISTENTE"] {
        for sub in ["read", "propose"] {
            let mut v = a.input(Some("finance/cierre/ventas"));
            v["work"] = json!(work);
            if sub == "propose" {
                v["note"] = json!("NO_GUARDAR");
            }
            a.deny(&["memory", sub], v, "cli");
        }
    }
    let p = a.propose("finance/cierre/ventas", "SOLO_WRITER_041");
    for actor in ["codex", "claude"] {
        a.as_actor(
            &["memory", "read"],
            a.input(Some("finance/cierre/ventas")),
            actor,
            "project",
        );
        a.deny(&["memory", "approve"], a.approval("finance", &p), actor);
    }
    for (sub, role) in [
        ("read", "readers"),
        ("propose", "proposers"),
        ("approve", "writers"),
    ] {
        let original = a.policy("finance");
        let mut policy = original.clone();
        policy["memory"][role] = json!([]);
        a.set_policy("finance", policy);
        let mut v = if sub == "approve" {
            a.approval("finance", &p)
        } else {
            a.input(Some("finance/cierre/ventas"))
        };
        if sub == "propose" {
            v["note"] = json!("NO_GUARDAR");
        }
        a.deny(&["memory", sub], v, "cli");
        a.set_policy("finance", original);
    }
}
#[test]
fn aprobar_revalida_rama_y_guia_despues_de_proponer() {
    for kind in ["eliminada", "enlace", "sin-guia", "memoria-enlace"] {
        let a = App::new();
        let p = a.propose("finance/cierre/ventas", "NO_GUARDAR");
        let leaf = a.path("data/domains/finance/cierre/ventas");
        match kind {
            "eliminada" => fs::remove_dir_all(&leaf).unwrap(),
            "enlace" => {
                fs::rename(&leaf, a.path("outside-dir")).unwrap();
                symlink(a.path("outside-dir"), &leaf).unwrap();
            }
            "sin-guia" => fs::remove_file(leaf.join("GUIDE.md")).unwrap(),
            _ => {
                a.private("outside", "EXTERIOR");
                symlink(a.path("outside"), leaf.join("MEMORY.md")).unwrap();
            }
        }
        a.deny(&["memory", "approve"], a.approval("finance", &p), "cli");
    }
}
#[test]
fn propuesta_no_puede_redirigirse_al_cambiar_su_ruta_guardada() {
    let a = App::new();
    let p = a.propose("finance/cierre/ventas", "NO_REDIRIGIR_041");
    let file = a.path(&format!(
        "data/domains/finance/proposals/{}.json",
        p["id"].as_str().unwrap()
    ));
    let mut record: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    record["path"] = json!("finance/cierre/compras");
    fs::write(&file, record.to_string()).unwrap();
    a.deny(&["memory", "approve"], a.approval("finance", &p), "cli");
}
#[test]
fn software_solo_acepta_el_proyecto_del_job_root_aunque_el_cli_cambie_de_repo() {
    let a = App::new();
    a.project_policy();
    for path in ["software/proyectos/actual", "software/proyectos/actual/api"] {
        let p = a.propose(path, "PROYECTO_041");
        a.as_actor(
            &["memory", "approve"],
            a.approval("software", &p),
            "cli",
            "other",
        );
        assert!(a.read_branch(path)["content"]
            .as_str()
            .unwrap()
            .contains("PROYECTO_041"));
    }
    for path in ["software/proyectos", "software/proyectos/otro"] {
        for sub in ["read", "propose"] {
            let mut v = json!({"work":"MEM","domain":"software","path":path});
            if sub == "propose" {
                v["note"] = json!("NO_GUARDAR");
            }
            a.deny(&["memory", sub], v, "cli");
        }
    }
}
#[test]
fn software_revalida_proyecto_y_politica_al_aprobar_si_revocan_el_acceso() {
    for change in ["sin-mapa", "otro-proyecto", "sin-herramienta", "sin-reader"] {
        let a = App::new();
        a.project_policy();
        let p = a.propose("software/proyectos/actual/api", "REVOCABLE_041");
        let mut policy = a.policy("software");
        match change {
            "sin-mapa" => policy["projectNotes"] = json!({}),
            "otro-proyecto" => {
                policy["projectNotes"][a.path("project").to_str().unwrap()] = json!("otro")
            }
            "sin-herramienta" => policy["projectTools"] = json!([]),
            _ => policy["memory"]["readers"] = json!([]),
        }
        a.set_policy("software", policy);
        a.deny(&["memory", "approve"], a.approval("software", &p), "cli");
        a.deny(
            &["memory", "read"],
            json!({"work":"MEM","domain":"software","path":"software/proyectos/actual/api"}),
            "cli",
        );
    }
}
#[test]
fn confirmacion_en_terminal_muestra_destino_y_cancelar_conserva_memorias() {
    let a = App::new();
    let mut policy = a.policy("finance");
    policy["memory"]["confirmCli"] = json!(true);
    a.set_policy("finance", policy);
    // Valida el arnés PTY con el flujo actual antes de verificar el destino nuevo.
    let mut baseline = a.input(None);
    baseline["note"] = json!("CONTROL_TERMINAL_041");
    let baseline = a.ok(&["memory", "propose"], baseline);
    let (control, _) = a.terminal(
        a.approval("finance", &baseline),
        &baseline["id"].as_str().unwrap()[..8],
    );
    assert_eq!(
        restricciones_decision(true, &control),
        Vec::<&str>::new(),
        "Arnés PTY: {control:?}"
    );
    let p = a.propose("finance/cierre/ventas", "CONFIRMAR_041");
    let before = a.snapshot();
    let (cancelled, prompt) = a.terminal(a.approval("finance", &p), "cancelar");
    assert_eq!(
        restricciones_decision(false, &cancelled),
        Vec::<&str>::new()
    );
    assert!(
        prompt.contains("finance/cierre/ventas"),
        "La terminal no identifica el destino: {prompt}"
    );
    assert_eq!(before, a.snapshot());
    let (approved, prompt) = a.terminal(a.approval("finance", &p), &p["id"].as_str().unwrap()[..8]);
    assert_eq!(
        restricciones_decision(true, &approved),
        Vec::<&str>::new(),
        "{approved:?}"
    );
    assert!(prompt.contains("finance/cierre/ventas"));
    assert_eq!(
        restricciones_destino(
            &before,
            &a.snapshot(),
            "domains/finance/cierre/ventas/MEMORY.md",
            "CONFIRMAR_041",
            true
        ),
        Vec::<&str>::new()
    );
}

#[test]
fn software_sin_proyecto_autorizado_no_puede_leer_ni_proponer_en_proyectos() {
    for change in [
        "sin-mapa",
        "sin-herramienta",
        "sin-reader-del-actor",
        "repo-sin-git",
    ] {
        let a = App::new();
        a.project_policy();
        let mut policy = a.policy("software");
        match change {
            "sin-mapa" => policy["projectNotes"] = json!({}),
            "sin-herramienta" => policy["projectTools"] = json!([]),
            "sin-reader-del-actor" => policy["memory"]["readers"] = json!(["codex"]),
            _ => fs::remove_dir_all(a.path("project/.git")).unwrap(),
        }
        a.set_policy("software", policy);
        for sub in ["read", "propose"] {
            let mut input =
                json!({"work":"MEM","domain":"software","path":"software/proyectos/actual/api"});
            if sub == "propose" {
                input["note"] = json!("NO_GUARDAR");
            }
            a.deny(&["memory", sub], input, "cli");
        }
    }
}
