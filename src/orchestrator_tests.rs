use super::*;
use rusqlite::{params, Connection};
use std::{fs, path::Path};
use tempfile::TempDir;

fn fixture() -> (TempDir, Session) {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("private");
    let root = tmp.path().join("project");
    fs::create_dir_all(root.join(".git")).unwrap();
    crate::safe::dir(&home, true).unwrap();
    let profile = json!({"name":"Test","occupation":"Dev","description":"Fixtura","deliverables":"Texto",
        "kind":"software","clients":["codex","claude"],"tools":[],"steps":[{"id":"implement","label":"Implementar","tools":[]}]});
    crate::safe::write_once(&home.join("profile.json"), &profile.to_string()).unwrap();
    for id in ["software", "finance"] {
        domains::command(&home, &["init".into()], &json!({"id":id})).unwrap();
    }
    fs::write(root.join("demo.txt"), "reservado").unwrap();
    let session = Session {
        root,
        home,
        model: "codex".into(),
        channel: "terminal",
        work: None,
        selected: None,
        reads: HashMap::new(),
        previous: None,
    };
    (tmp, session)
}
fn set_tools(home: &Path, tools: Value) {
    let mut policy = domains::policy(home, "software").unwrap();
    policy["projectTools"] = tools;
    fs::write(
        home.join("domains/software/policy.json"),
        policy.to_string(),
    )
    .unwrap();
}
fn events(session: &Session) -> Value {
    flow::command(
        &session.home,
        &json!({}),
        "query",
        &[],
        &json!({"work":session.work}),
    )
    .unwrap()["history"]
        .clone()
}
fn request(tool: &str, input: Value) -> String {
    json!({"action":"tool","domain":"software","tool":tool,"input":input}).to_string()
}
fn no_consent(_: &str, _: &str, _: &str) -> Result<bool> {
    panic!("No debe solicitar permisos")
}
fn no_model(_: &str, _: &str, _: &AtomicBool) -> Result<String> {
    panic!("No debe invocar al modelo")
}

#[test]
fn una_lectura_autorizada_alimenta_solo_al_cliente_actual_y_no_aparece_en_el_historial() {
    let (_tmp, mut s) = fixture();
    set_tools(&s.home, json!(["read-file"]));
    let mut calls = 0;
    let ok = AtomicBool::new(false);
    let answer = s
        .prompt(
            "software CONFIDENCIAL",
            &ok,
            |tool, title, preview| {
                assert_eq!(tool, "read-file");
                assert!(
                    title.contains("codex")
                        && preview.contains("demo.txt")
                        && !preview.contains("reservado")
                );
                Ok(true)
            },
            |client, prompt, _| {
                calls += 1;
                assert_eq!(client, "codex");
                if calls == 1 {
                    assert!(!prompt.contains("reservado"));
                    return Ok(request("read-file", json!({"path":"demo.txt"})));
                }
                assert!(prompt.contains("reservado"));
                Ok(json!({"action":"answer","text":"reservado"}).to_string())
            },
        )
        .unwrap();
    assert_eq!((answer.as_str(), calls), ("reservado", 2));
    assert!(!s.reads.is_empty());
    s.select("claude").unwrap();
    assert!(s.reads.is_empty());
    s.prompt("Seguir", &ok, no_consent, |client, prompt, _| {
        assert_eq!(client, "claude");
        assert!(!prompt.contains("reservado") && !prompt.contains("CONFIDENCIAL"));
        Ok("fin".into())
    })
    .unwrap();
    let history = events(&s);
    assert!(history
        .as_array()
        .unwrap()
        .iter()
        .all(|v| v["source"] == "terminal"));
    for private in ["reservado", "CONFIDENCIAL", "demo.txt"] {
        assert!(!history.to_string().contains(private));
    }
}

#[test]
fn la_escritura_exige_dominio_politica_permiso_y_trabajo_vigentes_en_ambos_canales() {
    for channel in ["acp", "terminal"] {
        for case in [
            "ajeno",
            "sin herramienta",
            "denegado",
            "revocado",
            "cancelado",
            "cambio de etapa",
            "permitido",
        ] {
            let (_tmp, mut s) = fixture();
            s.channel = channel;
            let home = s.home.clone();
            if case != "sin herramienta" {
                set_tools(&home, json!(["write-file"]));
            }
            let cancel = AtomicBool::new(false);
            let mut asked = 0;
            let mut calls = 0;
            let prompt = if case == "ajeno" {
                "presupuesto"
            } else {
                "software"
            };
            let out=s.prompt(prompt,&cancel,|_,_,preview|{
                asked+=1;
                assert!(preview.contains("nuevo.txt") && preview.contains("Contenido de prueba"));
                match case{
                    "revocado"=>set_tools(&home,json!([])),
                    "cancelado"=>cancel.store(true,Ordering::Release),
                    "cambio de etapa"=>{
                        let db=Connection::open(home.join("flow.sqlite"))?;
                        db.execute("UPDATE jobs SET data=json_set(data,'$.revision',99,'$.status','Done')",[])?;
                    },
                    _=>{}
                }
                Ok(case!="denegado")
            },|_,_,_|{
                calls+=1;
                if calls==1 {Ok(request("write-file",json!({"path":"nuevo.txt","text":"Contenido de prueba","sha256":null})))}
                else{Ok("ok".into())}
            }).unwrap();
            let permitted = case == "permitido";
            assert_eq!(out == "ok", permitted, "{case}");
            assert_eq!(s.root.join("nuevo.txt").exists(), permitted, "{case}");
            assert_eq!(
                asked,
                usize::from(!matches!(case, "ajeno" | "sin herramienta"))
            );
            let history = events(&s);
            let last = history.as_array().unwrap().last().unwrap();
            assert_eq!(last["source"], channel);
            assert_eq!(last["result"], if permitted { "ok" } else { "blocked" });
        }
    }
}

#[test]
fn ni_el_prefijo_ni_la_carpeta_original_dan_acceso_al_worktree_del_trabajo() {
    let (tmp, mut s) = fixture();
    let cancel = AtomicBool::new(false);
    let other = tmp.path().join("worktree");
    fs::create_dir(&other).unwrap();
    for action in ["create", "start"] {
        flow::command(
            &s.home,
            &private::load_profile(&s.home).unwrap(),
            "execute",
            &[],
            &json!({"work":"ACP-123","title":"software","action":action}),
        )
        .unwrap();
    }
    let db = Connection::open(s.home.join("flow.sqlite")).unwrap();
    db.execute(
        "UPDATE jobs SET data=json_set(data,'$.root',?,'$.repo',json_object('cwd',?))",
        params![s.root.to_str(), other.to_str()],
    )
    .unwrap();
    assert!(s.local("/work ACP-123", &cancel).is_err());
    s.root = other;
    s.local("/work ACP-123", &cancel).unwrap();
    assert!(s.local("/complete Simulada", &cancel).is_err());
    assert_eq!(s.active().unwrap()["step"], "implement");
}

#[test]
fn cancelar_no_crea_ni_avanza_y_un_error_del_cliente_no_cuenta_como_exito() {
    let (_tmp, mut s) = fixture();
    let cancel = AtomicBool::new(true);
    assert!(s.prompt("software", &cancel, no_consent, no_model).is_err());
    assert!(s.work.is_none());
    cancel.store(false, Ordering::Release);
    s.prompt("software", &cancel, no_consent, |_, _, _| {
        bail!("sin sesión")
    })
    .unwrap();
    let history = events(&s);
    assert_eq!(
        history.as_array().unwrap().last().unwrap()["result"],
        "failed"
    );
    cancel.store(true, Ordering::Release);
    assert!(s
        .prompt("/complete Sin confirmar", &cancel, no_consent, no_model)
        .is_err());
    assert_eq!(s.active().unwrap()["step"], "implement");
    cancel.store(false, Ordering::Release);
    assert!(s
        .prompt("/complete Verificado", &cancel, no_consent, no_model)
        .unwrap()
        .contains("Done"));
}

#[test]
fn una_propuesta_no_se_aprueba_ni_se_escribe_con_bloqueo_ajeno() {
    let (_tmp, mut s) = fixture();
    let folder = s.home.join("domains/software");
    let lock = fs::File::create(folder.join(".memory.lock")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    lock.set_permissions(fs::Permissions::from_mode(0o600))
        .unwrap();
    lock.lock().unwrap();
    let cancel = AtomicBool::new(false);
    let blocked = s
        .prompt(
            "software",
            &cancel,
            |_, _, _| Ok(true),
            |_, _, _| Ok(request("memory-propose", json!({"note":"Prueba"}))),
        )
        .unwrap();
    assert!(blocked.contains("bloqueó"));
    assert!(!folder.join("proposals").exists());
    drop(lock);
    let mut count = 0;
    s.prompt(
        "software",
        &cancel,
        |_, _, _| Ok(true),
        |_, _, _| {
            count += 1;
            if count == 1 {
                Ok(request("memory-propose", json!({"note":"Prueba"})))
            } else {
                Ok("ok".into())
            }
        },
    )
    .unwrap();
    assert_eq!(fs::read_dir(folder.join("proposals")).unwrap().count(), 1);
    assert!(!fs::read_to_string(folder.join("brain/MEMORY.md"))
        .unwrap()
        .contains("Prueba"));
    assert!(s
        .prompt("software", &cancel, no_consent, |_, _, _| Ok(request(
            "memory-approve",
            json!({})
        )))
        .unwrap()
        .contains("bloqueó"));
}
