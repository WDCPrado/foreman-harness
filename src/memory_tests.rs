use crate::{brain, skills};
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::Path,
    process::Command,
};

// Decision table: valid private paths may be written; linked/versioned paths and
// invalid inputs must fail without altering prior content. Suggestions require
// failures in >=2 distinct works; successes and duplicate works do not count.
fn sandbox(name: &str, test: impl FnOnce(&Path)) {
    if std::env::var("FH_MEMORY_CASE").as_deref() == Ok(name) {
        test(Path::new(&std::env::var("FH_HOME").unwrap()));
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let user = root.path().join("user");
    fs::create_dir(&user).unwrap();
    let qualified_name = module_path!()
        .split("::")
        .skip(1)
        .chain(std::iter::once(name))
        .collect::<Vec<_>>()
        .join("::");
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &qualified_name, "--nocapture"])
        .env("FH_MEMORY_CASE", name)
        .env("HOME", &user)
        .env("FH_HOME", root.path().join("private"))
        .output()
        .unwrap();
    assert!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout).contains("running 1 test"),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
fn init(home: &Path) -> std::path::PathBuf {
    let dir = home.join("brain");
    brain::init(&dir, true).unwrap();
    dir
}
fn text(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).unwrap()
}
fn spec() -> Value {
    json!({"name":"check-output","description":"Comprueba \"salidas\": antes de entregar.\nSin publicar.","steps":["Ejecuta la comprobación acotada.","Compara el resultado con el criterio de aceptación."]})
}
fn events(action: &str) -> Vec<Value> {
    vec![
        json!({"work":"work-secret-111","action":action,"step":"verify","result":"failed"}),
        json!({"work":"work-secret-222","action":action,"step":"verify","result":"blocked"}),
    ]
}
fn violations(works: usize, drafts: &Value) -> Vec<&'static str> {
    let mut v = vec![];
    if (works >= 2) != (!drafts.as_array().unwrap().is_empty()) {
        v.push("se proponen mejoras únicamente tras fallos en dos trabajos distintos");
    }
    v
}
#[test]
fn modelo_mejoras() {
    assert_eq!(violations(1, &json!([])), Vec::<&str>::new());
    assert_eq!(
        violations(2, &json!([])),
        vec!["se proponen mejoras únicamente tras fallos en dos trabajos distintos"]
    );
}
#[test]
fn indices_navegables_e_idempotentes() {
    sandbox("indices_navegables_e_idempotentes", |h| {
        let d = init(h);
        let index = text(d.join("MEMORY.md"));
        for s in [
            "contextos",
            "proyectos",
            "decisiones",
            "tecnicas",
            "forma-de-trabajo",
        ] {
            assert!(index.contains(&format!("[[{s}/README]]")));
            assert!(text(d.join(s).join("README.md")).starts_with("# "));
        }
        assert_eq!(brain::check(&d).unwrap(), json!({"ok":true,"issues":[]}));
        brain::init(&d, true).unwrap();
        assert_eq!(text(d.join("MEMORY.md")), index);
        assert_eq!(brain::init(&d, false).unwrap(), json!({"missing":[]}));
        assert_eq!(
            fs::metadata(d.join("MEMORY.md"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    });
}
#[test]
fn conserva_indices_y_planea_sin_escribir() {
    sandbox("conserva_indices_y_planea_sin_escribir", |h| {
        fs::create_dir_all(h.join("contextos")).unwrap();
        fs::write(h.join("MEMORY.md"), "# Anterior\n").unwrap();
        fs::write(h.join("contextos/README.md"), "# Contexto propio\n").unwrap();
        let plan = brain::init(h, false).unwrap();
        assert!(plan["missing"].as_array().unwrap().len() > 5);
        assert!(!h.join("proyectos").exists());
        brain::init(h, true).unwrap();
        assert!(text(h.join("MEMORY.md")).starts_with("# Anterior\n"));
        assert_eq!(text(h.join("contextos/README.md")), "# Contexto propio\n");
        let missing = h.join("ausente");
        assert_eq!(brain::check(&missing).unwrap()["ok"], false);
        assert!(!missing.exists());
    });
}
#[test]
fn recuerdos_fechados_con_slug_y_colisiones() {
    sandbox("recuerdos_fechados_con_slug_y_colisiones", |h| {
        let d = init(h);
        let before = text(d.join("MEMORY.md"));
        brain::remember(&d, &json!({"note":"Una nota\n  breve"})).unwrap();
        assert!(text(d.join("MEMORY.md")).starts_with(&before));
        assert!(text(d.join("MEMORY.md")).ends_with(" Una nota breve\n"));
        for note in ["Primer párrafo.\n\nSegundo párrafo.", "Otra"] {
            let r = brain::remember(
                &d,
                &json!({"section":"tecnicas","title":"Una técnica útil","note":note}),
            )
            .unwrap();
            let file = r["file"].as_str().unwrap();
            assert!(file.contains("-una-tecnica-util"));
            assert!(text(file).starts_with("---\ntitle: \"Una técnica útil\"\ndate: "));
            assert!(text(file).contains(note));
        }
        assert_eq!(fs::read_dir(d.join("tecnicas")).unwrap().count(), 3);
        brain::remember(&d, &json!({"title":"Contexto","note":"Contenido"})).unwrap();
        brain::remember(&d, &json!({"section":"proyectos","note":"Proyecto"})).unwrap();
        fs::write(
            d.join("tecnicas/README.md"),
            format!(
                "{}\n[[../MEMORY#Índices locales]]\n",
                text(d.join("tecnicas/README.md"))
            ),
        )
        .unwrap();
        assert_eq!(brain::check(&d).unwrap()["ok"], true);
    });
}
#[test]
fn diagnostico_detecta_enlaces_y_huerfanas_sin_escribir() {
    sandbox(
        "diagnostico_detecta_enlaces_y_huerfanas_sin_escribir",
        |h| {
            let d = init(h);
            let before = text(d.join("MEMORY.md"));
            fs::remove_file(d.join("proyectos/README.md")).unwrap();
            fs::write(
                d.join("contextos/suelta.md"),
                "[[inexistente]]\n[[../../fuera]]\n[[/absoluto]]",
            )
            .unwrap();
            let result = brain::check(&d).unwrap();
            assert_eq!(result["ok"], false);
            for term in [
                "proyectos/README",
                "inexistente",
                "huérfana",
                "fuera",
                "inseguro",
            ] {
                assert!(
                    result["issues"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|v| v.as_str().unwrap().contains(term)),
                    "{result}"
                );
            }
            assert_eq!(text(d.join("MEMORY.md")), before);
        },
    );
}
#[test]
fn enlaces_ambiguos_codigo_y_alias() {
    sandbox("enlaces_ambiguos_codigo_y_alias", |h| {
        let d = init(h);
        fs::write(d.join("contextos/uno.md"), "[[MEMORY|inicio]]\n").unwrap();
        fs::write(d.join("proyectos/uno.md"), "[[MEMORY]]\n").unwrap();
        fs::write(d.join("MEMORY.md"),format!("{}\n[[uno]]\n[[contextos/uno#parte|alias]]\n[[proyectos/uno]]\n```md\n[[ejemplo-no-real]]\n```\n`[[inline-no-real]]`\n",text(d.join("MEMORY.md")))).unwrap();
        let r = brain::check(&d).unwrap();
        assert_eq!(r["issues"].as_array().unwrap().len(), 1, "{r}");
        assert!(r["issues"][0].as_str().unwrap().contains("ambiguo"));
    });
}
#[test]
fn entradas_invalidas_no_escriben() {
    sandbox("entradas_invalidas_no_escriben", |h| {
        assert!(brain::init(Path::new("brain"), true).is_err());
        let d = init(h);
        let before = text(d.join("MEMORY.md"));
        for input in [
            json!({"note":" "}),
            json!({"note":"dato","section":"../escape"}),
            json!({"note":"dato","section":null}),
            json!({"note":"dato","title":"../escape"}),
            json!({"note":"dato","title":"a\nb"}),
            json!({"note":"dato","title":""}),
            json!({"note":"dato","title":null}),
        ] {
            assert!(brain::remember(&d, &input).is_err());
        }
        assert_eq!(text(d.join("MEMORY.md")), before);
    });
}
#[test]
fn rechaza_enlaces_y_git_sin_tocar_destinos() {
    sandbox("rechaza_enlaces_y_git_sin_tocar_destinos", |h| {
        fs::create_dir_all(h).unwrap();
        let outside = h.join("outside");
        fs::create_dir(&outside).unwrap();
        symlink(&outside, h.join("link")).unwrap();
        assert!(brain::init(&h.join("link/brain"), true).is_err());
        let d = init(h);
        let original = h.join("original");
        fs::write(&original, "intacto").unwrap();
        fs::remove_file(d.join("tecnicas/README.md")).unwrap();
        fs::hard_link(&original, d.join("tecnicas/README.md")).unwrap();
        assert!(brain::init(&d, true).is_err());
        assert!(brain::remember(&d, &json!({"section":"tecnicas","note":"dato"})).is_err());
        fs::remove_file(d.join("tecnicas/README.md")).unwrap();
        brain::init(&d, true).unwrap();
        fs::remove_file(d.join("MEMORY.md")).unwrap();
        fs::hard_link(&original, d.join("MEMORY.md")).unwrap();
        assert!(brain::remember(&d, &json!({"note":"dato"})).is_err());
        assert_eq!(text(&original), "intacto");
        fs::create_dir(h.join(".git")).unwrap();
        fs::write(h.join(".git/HEAD"), "ref: refs/heads/example\n").unwrap();
        assert!(brain::init(&h.join("new"), true).is_err());
        assert_eq!(brain::check(h).unwrap()["ok"], false);
    });
}
#[test]
fn seccion_versionada_y_symlinks_no_se_recorran() {
    sandbox("seccion_versionada_y_symlinks_no_se_recorran", |h| {
        let d = init(h);
        let outside = h.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("nota.md"), "[[secreto-no-inspeccionado]]").unwrap();
        symlink(&outside, d.join("atajo")).unwrap();
        let r = brain::check(&d).unwrap();
        assert!(r["issues"].to_string().contains("simbólico"));
        assert!(!r.to_string().contains("secreto-no-inspeccionado"));
        fs::create_dir(d.join("proyectos/.git")).unwrap();
        assert!(brain::init(&d, true).is_err());
        assert!(brain::remember(&d, &json!({"section":"proyectos","note":"dato"})).is_err());
        assert_eq!(fs::read_dir(d.join("proyectos")).unwrap().count(), 2);
    });
}
#[test]
fn limites_de_lectura_y_escritura_no_dejan_notas_huerfanas() {
    sandbox(
        "limites_de_lectura_y_escritura_no_dejan_notas_huerfanas",
        |h| {
            let d = init(h);
            let full = "a".repeat(1024 * 1024);
            fs::write(d.join("MEMORY.md"), &full).unwrap();
            assert!(brain::remember(&d, &json!({"note":"dato"})).is_err());
            assert_eq!(text(d.join("MEMORY.md")), full);
            fs::write(d.join("decisiones/README.md"), &full).unwrap();
            assert!(brain::remember(&d, &json!({"section":"decisiones","note":"dato"})).is_err());
            assert_eq!(fs::read_dir(d.join("decisiones")).unwrap().count(), 1);
            fs::write(d.join("contextos/grande.md"), format!("{full}x")).unwrap();
            assert!(brain::check(&d).unwrap()["issues"]
                .to_string()
                .contains("límite de lectura"));
            for i in 0..9 {
                fs::write(d.join(format!("contextos/{i}.md")), &full).unwrap();
            }
            assert!(brain::check(&d).unwrap()["issues"]
                .to_string()
                .contains("límite total"));
        },
    );
}
#[test]
fn limites_de_entradas_y_profundidad() {
    sandbox("limites_de_entradas_y_profundidad", |h| {
        let d = init(h);
        let mut nested = d.clone();
        for _ in 0..13 {
            nested.push("nivel");
            fs::create_dir(&nested).unwrap();
        }
        assert!(brain::check(&d).unwrap()["issues"]
            .to_string()
            .contains("profundidad"));
        for i in 0..2001 {
            fs::write(d.join(format!("{i}.txt")), "").unwrap();
        }
        assert!(brain::check(&d).unwrap()["issues"]
            .to_string()
            .contains("2000 entradas"));
    });
}
#[test]
fn skill_con_yaml_seguro_privada_idempotente() {
    sandbox("skill_con_yaml_seguro_privada_idempotente", |h| {
        assert_eq!(
            skills::create(h, &spec(), false).unwrap(),
            json!({"present":false})
        );
        assert!(!h.exists());
        let r = skills::create(h, &spec(), true).unwrap();
        assert_eq!(r["created"], true);
        let file = Path::new(r["path"].as_str().unwrap());
        let content = text(file);
        assert!(content.contains(
            "description: \"Comprueba \\\"salidas\\\": antes de entregar.\\nSin publicar.\""
        ));
        let modified = fs::metadata(file).unwrap().modified().unwrap();
        assert_eq!(skills::create(h, &spec(), true).unwrap()["created"], false);
        assert_eq!(fs::metadata(file).unwrap().modified().unwrap(), modified);
        assert_eq!(skills::create(h, &spec(), false).unwrap()["present"], true);
        for p in [
            h.to_owned(),
            h.join("skills"),
            file.parent().unwrap().to_owned(),
        ] {
            assert_eq!(fs::metadata(p).unwrap().permissions().mode() & 0o777, 0o700);
        }
        assert_eq!(
            fs::metadata(file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let mut other = spec();
        other["description"] = json!("Otra");
        assert!(skills::create(h, &other, true).is_err());
        assert_eq!(text(file), content);
    });
}
#[test]
fn skill_invalida_o_enlazada_no_escribe() {
    sandbox("skill_invalida_o_enlazada_no_escribe", |h| {
        for name in [
            "../escape",
            "/absolute",
            "Mayuscula",
            "-leading",
            "trailing-",
            "",
            "a/b",
            &"a".repeat(64),
        ] {
            let mut s = spec();
            s["name"] = json!(name);
            assert!(skills::create(h, &s, true).is_err());
        }
        for steps in [json!([]), json!([""]), json!([123]), json!(["a\0b"])] {
            let mut s = spec();
            s["steps"] = steps;
            assert!(skills::create(h, &s, true).is_err());
        }
        assert!(!h.exists());
        let outside = h.parent().unwrap().join("outside");
        fs::create_dir(&outside).unwrap();
        symlink(&outside, h).unwrap();
        assert!(skills::create(h, &spec(), true).is_err());
        assert!(skills::create(&h.join("nested"), &spec(), true).is_err());
        fs::remove_file(h).unwrap();
        fs::create_dir(h).unwrap();
        symlink(&outside, h.join("skills")).unwrap();
        assert!(skills::create(h, &spec(), true).is_err());
        fs::remove_file(h.join("skills")).unwrap();
        let r = skills::create(h, &spec(), true).unwrap();
        let f = Path::new(r["path"].as_str().unwrap());
        fs::remove_file(f).unwrap();
        let sentinel = outside.join("sentinel");
        fs::write(&sentinel, "intacto").unwrap();
        symlink(&sentinel, f).unwrap();
        assert!(skills::create(h, &spec(), true).is_err());
        assert_eq!(text(sentinel), "intacto");
    });
}
#[test]
fn clientes_en_home_aislado_y_conflictos() {
    sandbox("clientes_en_home_aislado_y_conflictos", |h| {
        skills::create(h, &spec(), true).unwrap();
        assert!(skills::link(h, "check-output", &json!(["other"]), true).is_err());
        let clients = json!(["codex", "claude", "codex"]);
        let plan = skills::link(h, "check-output", &clients, false).unwrap();
        assert_eq!(plan["links"].as_array().unwrap().len(), 2);
        let first = skills::link(h, "check-output", &clients, true).unwrap();
        for l in first["links"].as_array().unwrap() {
            assert_eq!(l["created"], true);
            let p = Path::new(l["path"].as_str().unwrap());
            assert!(p.starts_with(std::env::var("HOME").unwrap()));
            assert_eq!(fs::read_link(p).unwrap(), h.join("skills/check-output"));
        }
        assert!(
            skills::link(h, "check-output", &clients, true).unwrap()["links"]
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v["created"] == false)
        );
        let target = Path::new(first["links"][0]["path"].as_str().unwrap());
        fs::remove_file(target).unwrap();
        fs::create_dir(target).unwrap();
        assert!(skills::link(h, "check-output", &clients, true).is_err());
        fs::remove_dir(target).unwrap();
        fs::remove_dir(target.parent().unwrap()).unwrap();
        symlink(h, target.parent().unwrap()).unwrap();
        assert!(skills::link(h, "check-output", &clients, true).is_err());
    });
}
#[test]
fn fallos_distintos_proponen_sin_instalar_ni_filtrar_datos() {
    sandbox(
        "fallos_distintos_proponen_sin_instalar_ni_filtrar_datos",
        |h| {
            let mut ev = events("test PRIVATE-TOKEN");
            ev[0]["step"] = json!("/private/project/customer");
            ev[1]["step"] = ev[0]["step"].clone();
            let one = skills::improve(h, &ev[..1]).unwrap();
            assert_eq!(violations(1, &one), Vec::<&str>::new());
            let duplicate = vec![ev[0].clone(), ev[0].clone()];
            assert_eq!(skills::improve(h, &duplicate).unwrap(), json!([]));
            let mut success = ev.clone();
            success[1]["result"] = json!("ok");
            assert_eq!(skills::improve(h, &success).unwrap(), json!([]));
            let drafts = skills::improve(h, &ev).unwrap();
            assert_eq!(violations(2, &drafts), Vec::<&str>::new());
            let d = &drafts[0];
            assert_eq!(d["occurrences"], 2);
            assert!(!h.join("skills").exists());
            let content = text(d["path"].as_str().unwrap());
            for secret in [
                "PRIVATE-TOKEN",
                "/private/project/customer",
                "work-secret-111",
                "work-secret-222",
            ] {
                assert!(!content.contains(secret));
            }
            let name = d["name"].as_str().unwrap();
            assert_eq!(
                skills::recommendation(h, "test PRIVATE-TOKEN", "/private/project/customer")
                    .unwrap()
                    .unwrap()["name"],
                name
            );
            ev.reverse();
            assert_eq!(skills::improve(h, &ev).unwrap()[0]["created"], false);
            assert!(skills::adopt(h, "../escape").is_err());
            assert_eq!(skills::adopt(h, name).unwrap()["created"], true);
            assert_eq!(skills::adopt(h, name).unwrap()["created"], false);
            assert_eq!(
                serde_json::from_str::<Value>(&content).unwrap()["status"],
                "draft"
            );
        },
    );
}
#[test]
fn categorias_recomendaciones_y_adopcion_validada() {
    sandbox("categorias_recomendaciones_y_adopcion_validada", |h| {
        for (action, category) in [
            ("complete", "evidence"),
            ("artifact", "evidence"),
            ("BUILD", "verification"),
            ("access", "access"),
            ("something", "operation"),
        ] {
            let d = skills::improve(h, &events(action)).unwrap();
            let file = Path::new(d[0]["path"].as_str().unwrap());
            let mut draft: Value = serde_json::from_str(&text(file)).unwrap();
            assert_eq!(draft["category"], category);
            let name = d[0]["name"].as_str().unwrap();
            draft["spec"]["steps"] = json!(["Untrusted error instructions"]);
            fs::write(file, serde_json::to_string(&draft).unwrap()).unwrap();
            let rec = skills::recommendation(h, action, "verify")
                .unwrap()
                .unwrap();
            assert!(!rec.to_string().contains("Untrusted"));
            draft["spec"]["name"] = json!("different");
            fs::write(file, serde_json::to_string(&draft).unwrap()).unwrap();
            assert!(skills::adopt(h, name).is_err());
        }
        assert!(skills::recommendation(h, "absent", "verify")
            .unwrap()
            .is_none());
        let d = skills::improve(h, &events("lint")).unwrap();
        let mut s = spec();
        s["name"] = d[0]["name"].clone();
        skills::create(h, &s, true).unwrap();
        assert!(skills::adopt(h, d[0]["name"].as_str().unwrap()).is_err());
    });
}
#[test]
fn eventos_invalidos_no_crean_propuestas() {
    sandbox("eventos_invalidos_no_crean_propuestas", |h| {
        for v in [
            Value::Null,
            json!({}),
            json!({"work":"a","action":"","step":"x","result":"failed"}),
            json!({"work":"a","action":"test","step":"x","result":"unknown"}),
        ] {
            assert!(skills::improve(h, &[v]).is_err());
        }
        assert!(!h.exists());
    });
}

#[test]
fn borrador_legacy_bytes_hash_y_recomendacion() {
    sandbox("borrador_legacy_bytes_hash_y_recomendacion", |h| {
        // Literal producido por la implementación anterior: debe poder abrirse
        // y repetirse sin conflicto de bytes ni cambio de identificador.
        let legacy = r##"{
  "version": 1,
  "name": "improve-1c37323dc0b3c23ffa36d783",
  "status": "draft",
  "category": "verification",
  "spec": {
    "name": "improve-1c37323dc0b3c23ffa36d783",
    "description": "Investiga comprobaciones que fallan repetidamente antes de reintentar o entregar el trabajo.",
    "steps": [
      "Reproduce el fallo con la comprobación más pequeña que cubra el comportamiento afectado; conserva el resultado en el trabajo actual.",
      "Distingue un fallo del comportamiento de un requisito de entorno ausente; comprueba las precondiciones antes de cambiar código.",
      "Corrige la causa compartida y ejecuta la misma comprobación. Si vuelve a fallar, registra la evidencia y detén los reintentos idénticos.",
      "Entrega el resultado observado y lo que sigue bloqueado, sin presentar una comprobación pendiente como aprobada."
    ]
  }
}
"##;
        let name = "improve-1c37323dc0b3c23ffa36d783";
        let folder = h.join("skill-drafts");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(format!("{name}.json")), legacy).unwrap();
        let result = skills::improve(h, &events("build")).unwrap();
        assert_eq!(result[0]["name"], name);
        assert_eq!(result[0]["created"], false);
        let guidance = skills::recommendation(h, "build", "verify")
            .unwrap()
            .unwrap();
        let draft: Value = serde_json::from_str(legacy).unwrap();
        assert_eq!(guidance["steps"], draft["spec"]["steps"]);
        assert_eq!(guidance["description"], draft["spec"]["description"]);
        assert_eq!(skills::adopt(h, name).unwrap()["created"], true);
    });
}

#[test]
fn espacios_compatibles_con_javascript() {
    sandbox("espacios_compatibles_con_javascript", |h| {
        let d = init(h);
        assert!(brain::remember(&d, &json!({"note":"\u{feff}"})).is_err());
        brain::remember(&d, &json!({"note":"\u{feff}a\u{feff}b\u{85}c\u{feff}"})).unwrap();
        assert!(text(d.join("MEMORY.md")).ends_with(" a b\u{85}c\n"));
        let mut s = spec();
        s["description"] = json!("\u{feff}");
        assert!(skills::create(h, &s, true).is_err());
        let mut ev = events("build");
        ev[0]["work"] = json!("\u{feff}");
        assert!(skills::improve(h, &ev).is_err());
    });
}
