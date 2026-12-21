// FH041 · Tabla manual de decisión para el borde ACP, sin optimización:
// lectura sin path / path=software -> memoria histórica del dominio;
// lectura con rama -> solo su memoria; propuesta -> id ligado a esa rama;
// campo desconocido / permiso revocado -> rechazo sin escribir propuestas.
fn fh041_restricciones(
    permitido: bool,
    esperado: Option<&str>,
    salida: &Value,
) -> Vec<&'static str> {
    let mut errores = vec![];
    if salida["ok"] != permitido {
        errores.push("Cada herramienta respeta los campos y permisos de memoria");
    }
    if let Some(texto) = esperado {
        if salida["data"]["content"] != texto {
            errores.push("El cliente recibe solo la memoria del destino elegido");
        }
    }
    errores
}

#[test]
fn fh041_modelo_manual_del_borde_acp() {
    if fh041_restricciones(
        true,
        Some("rama"),
        &json!({"ok":true,"data":{"content":"rama"}}),
    ) != Vec::<&str>::new()
    {
        panic!("Preparación inválida: lectura manual");
    }
    if fh041_restricciones(false, None, &json!({"ok":false})) != Vec::<&str>::new() {
        panic!("Preparación inválida: rechazo manual");
    }
    if fh041_restricciones(
        true,
        Some("rama"),
        &json!({"ok":true,"data":{"content":"hermana"}}),
    ) != vec!["El cliente recibe solo la memoria del destino elegido"]
    {
        panic!("El modelo debe detectar una rama hermana");
    }
    if fh041_restricciones(false, None, &json!({"ok":true}))
        != vec!["Cada herramienta respeta los campos y permisos de memoria"]
    {
        panic!("El modelo debe detectar permiso o campos inválidos");
    }
}

fn fh041_policy(acp: &Acp, lectores: &[&str], proponentes: &[&str]) {
    archivo(&acp.casa.path().join("data/domains/software/policy.json"),
        &json!({"memory":{"readers":lectores,"proposers":proponentes,"writers":["cli"]},"tools":[]}).to_string(), 0o600);
}

fn fh041_fixture_nativo(cliente: &str) -> (Acp, String) {
    fh041_fixture_nativo_con_proyecto(cliente, false)
}

fn fh041_fixture_nativo_con_proyecto(cliente: &str, proyecto: bool) -> (Acp, String) {
    let mut acp = Acp::iniciar(&[], &[CODEX, CLAUDE]);
    let home = acp.casa.path();
    // Software/desarrollo es contexto normal, sin repo ni projectNotes.
    for path in [
        "data/domains",
        "data/domains/software",
        "data/domains/software/brain",
        "data/domains/software/desarrollo",
        "data/domains/software/hermana",
    ] {
        let dir = home.join(path);
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    archivo(
        &home.join("data/domains/software/domain.json"),
        r#"{"id":"software","title":"Software","keywords":["bug"]}"#,
        0o600,
    );
    for path in ["software", "software/desarrollo", "software/hermana"] {
        let dir = home.join("data/domains").join(path);
        archivo(&dir.join("GUIDE.md"), "GUIA_NO_ES_MEMORIA", 0o600);
        archivo(&dir.join("INDEX.md"), "INDICE_NO_ES_MEMORIA", 0o600);
    }
    for (path, text) in [
        ("brain", "DOMINIO_FH041"),
        ("desarrollo", "DESARROLLO_FH041"),
        ("hermana", "HERMANA_PRIVADA_FH041"),
    ] {
        archivo(
            &home
                .join("data/domains/software")
                .join(path)
                .join("MEMORY.md"),
            text,
            0o600,
        );
    }
    let profile_path = home.join("data/profile.json");
    let mut profile: Value =
        serde_json::from_str(&fs::read_to_string(&profile_path).unwrap()).unwrap();
    profile["kind"] = json!("software");
    archivo(&profile_path, &profile.to_string(), 0o600);
    archivo(
        &home.join("data/permissions.json"),
        r#"{"mode":"full"}"#,
        0o600,
    );
    fh041_policy(
        &acp,
        &["cli", "codex", "claude"],
        &["cli", "codex", "claude"],
    );
    if proyecto {
        fh041_preparar_proyecto(&acp);
    }
    let sid = acp.sesion("codex");
    if cliente == "claude" {
        seleccionar(&mut acp, &sid, "session/set_model", "claude:opus");
    }
    let (res, _) = acp.prompt(&sid, texto("/new software"));
    assert_eq!(res["result"]["stopReason"], "end_turn", "{res}");
    (acp, sid)
}

fn fh041_nativo(acp: &mut Acp, sid: &str, tool: &str, input: Value) -> Value {
    let (res, avisos) = acp.prompt(sid, bloques_preview(solicitud_preview(tool, input)));
    assert_eq!(res["result"]["stopReason"], "end_turn", "{res} {avisos:?}");
    let respuesta = resultado_preview(&avisos);
    if respuesta.get("error").is_some() || respuesta["result"]["isError"] == true {
        return json!({"ok":false,"data":respuesta});
    }
    let text = respuesta["result"]["content"][0]["text"]
        .as_str()
        .expect("JSON de herramienta");
    json!({"ok":true,"data":serde_json::from_str::<Value>(text).unwrap()})
}

fn fh041_catalogo(acp: &mut Acp, sid: &str) -> Vec<Value> {
    let (res, avisos) = acp.prompt(
        sid,
        bloques_preview(json!({"method":"tools/list","params":{}})),
    );
    assert_eq!(res["result"]["stopReason"], "end_turn", "{res} {avisos:?}");
    resultado_preview(&avisos)["result"]["tools"]
        .as_array()
        .unwrap()
        .clone()
}

fn fh041_intactos(acp: &Acp) {
    for (path, text) in [
        ("brain/MEMORY.md", "DOMINIO_FH041"),
        ("desarrollo/MEMORY.md", "DESARROLLO_FH041"),
        ("hermana/MEMORY.md", "HERMANA_PRIVADA_FH041"),
        ("desarrollo/INDEX.md", "INDICE_NO_ES_MEMORIA"),
        ("desarrollo/GUIDE.md", "GUIA_NO_ES_MEMORIA"),
    ] {
        assert_eq!(
            fs::read_to_string(acp.casa.path().join("data/domains/software").join(path)).unwrap(),
            text,
            "{path}"
        );
    }
}

fn fh041_ambos_clientes_exponen_path_opcional_en_las_dos_herramientas(cliente: &str) {
    let (mut acp, sid) = fh041_fixture_nativo(cliente);
    let tools = fh041_catalogo(&mut acp, &sid);
    for tool in ["software_memory-read", "software_memory-propose"] {
        let schema = &tools
            .iter()
            .find(|t| t["name"] == tool)
            .expect("Memoria del dominio en catálogo")["inputSchema"];
        assert_eq!(
            schema["properties"]["path"]["type"], "string",
            "{cliente}: {schema}"
        );
        assert!(!schema["required"]
            .as_array()
            .unwrap()
            .contains(&json!("path")));
        assert_eq!(
            schema["required"],
            if tool.ends_with("read") {
                json!([])
            } else {
                json!(["note"])
            }
        );
        assert_eq!(schema["additionalProperties"], false);
    }
}

fn fh041_ambos_clientes_leen_rama_y_conservan_lectura_sin_path(cliente: &str) {
    let (mut acp, sid) = fh041_fixture_nativo(cliente);
    for (input, esperado) in [
        (json!({"path":"software/desarrollo"}), "DESARROLLO_FH041"),
        (json!({}), "DOMINIO_FH041"),
        (json!({"path":"software"}), "DOMINIO_FH041"),
    ] {
        let out = fh041_nativo(&mut acp, &sid, "software_memory-read", input);
        assert_eq!(
            fh041_restricciones(true, Some(esperado), &out),
            Vec::<&str>::new(),
            "{cliente}: {out}"
        );
    }
    fh041_intactos(&acp);
}

fn fh041_ambos_clientes_proponen_rama_distinta_y_conservan_propuesta_sin_path(cliente: &str) {
    let (mut acp, sid) = fh041_fixture_nativo(cliente);
    let mut ids = vec![];
    for input in [
        json!({"path":"software/desarrollo","note":"Nota ACP FH041"}),
        json!({"path":"software/hermana","note":"Nota ACP FH041"}),
        json!({"note":"Nota ACP FH041"}),
        json!({"path":"software","note":"Nota ACP FH041"}),
    ] {
        let out = fh041_nativo(&mut acp, &sid, "software_memory-propose", input);
        assert_eq!(
            fh041_restricciones(true, None, &out),
            Vec::<&str>::new(),
            "{cliente}: {out}"
        );
        assert_eq!(out["data"]["status"], "pending");
        assert!(out["data"]["id"].as_str().is_some_and(|id| id.len() == 64));
        ids.push(out["data"]["id"].clone());
    }
    assert_ne!(ids[0], ids[1], "Mismo texto en otra rama tiene otro id");
    assert_ne!(ids[0], ids[2], "El adaptador debe transmitir path");
    assert_eq!(ids[2], ids[3], "Path igual al dominio equivale a ausencia");
    fh041_intactos(&acp);
}

fn fh041_ambos_clientes_rechazan_campos_desconocidos_y_path_de_tipo_incorrecto(cliente: &str) {
    let (mut acp, sid) = fh041_fixture_nativo(cliente);
    for tool in ["software_memory-read", "software_memory-propose"] {
        for mut input in [
            json!({"path":"software/desarrollo","desconocido":true}),
            json!({"path":7}),
            json!({"path":null}),
        ] {
            if tool.ends_with("propose") {
                input["note"] = json!("Nota ACP FH041");
            }
            let out = fh041_nativo(&mut acp, &sid, tool, input);
            assert_eq!(
                fh041_restricciones(false, None, &out),
                Vec::<&str>::new(),
                "{cliente}: {out}"
            );
        }
    }
    assert!(!acp
        .casa
        .path()
        .join("data/domains/software/proposals")
        .exists());
    fh041_intactos(&acp);
}

fn fh041_ambos_clientes_respetan_revocacion_de_lectura_y_propuesta(cliente: &str) {
    let (mut acp, sid) = fh041_fixture_nativo(cliente);
    let tools = fh041_catalogo(&mut acp, &sid);
    assert!(tools.iter().any(|t| t["name"] == "software_memory-read"));
    assert!(tools.iter().any(|t| t["name"] == "software_memory-propose"));
    fh041_policy(&acp, &["cli"], &["cli"]);
    for (tool, input) in [
        (
            "software_memory-read",
            json!({"path":"software/desarrollo"}),
        ),
        (
            "software_memory-propose",
            json!({"path":"software/desarrollo","note":"Nota ACP FH041"}),
        ),
    ] {
        let out = fh041_nativo(&mut acp, &sid, tool, input);
        assert_eq!(
            fh041_restricciones(false, None, &out),
            Vec::<&str>::new(),
            "{cliente}: {out}"
        );
    }
    assert!(!acp
        .casa
        .path()
        .join("data/domains/software/proposals")
        .exists());
    fh041_intactos(&acp);
}

macro_rules! fh041_clientes {
    ($nombre:ident, $codex:ident, $claude:ident) => {
        #[test]
        fn $codex() {
            $nombre("codex");
        }
        #[test]
        fn $claude() {
            $nombre("claude");
        }
    };
}
fh041_clientes!(
    fh041_ambos_clientes_exponen_path_opcional_en_las_dos_herramientas,
    fh041_codex_exponen_path_opcional_en_las_dos_herramientas,
    fh041_claude_exponen_path_opcional_en_las_dos_herramientas
);
fh041_clientes!(
    fh041_ambos_clientes_leen_rama_y_conservan_lectura_sin_path,
    fh041_codex_leen_rama_y_conservan_lectura_sin_path,
    fh041_claude_leen_rama_y_conservan_lectura_sin_path
);
fh041_clientes!(
    fh041_ambos_clientes_proponen_rama_distinta_y_conservan_propuesta_sin_path,
    fh041_codex_proponen_rama_distinta_y_conservan_propuesta_sin_path,
    fh041_claude_proponen_rama_distinta_y_conservan_propuesta_sin_path
);
fh041_clientes!(
    fh041_ambos_clientes_rechazan_campos_desconocidos_y_path_de_tipo_incorrecto,
    fh041_codex_rechazan_campos_desconocidos_y_path_de_tipo_incorrecto,
    fh041_claude_rechazan_campos_desconocidos_y_path_de_tipo_incorrecto
);
fh041_clientes!(
    fh041_ambos_clientes_respetan_revocacion_de_lectura_y_propuesta,
    fh041_codex_respetan_revocacion_de_lectura_y_propuesta,
    fh041_claude_respetan_revocacion_de_lectura_y_propuesta
);

fn fh041_preparar_proyecto(acp: &Acp) {
    let home = acp.casa.path();
    for path in [
        "repo/.git",
        "data/domains/software/proyectos",
        "data/domains/software/proyectos/actual",
        "data/domains/software/proyectos/actual/api",
    ] {
        let dir = home.join(path);
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    archivo(
        &home.join("repo/.git/HEAD"),
        "ref: refs/heads/main\n",
        0o600,
    );
    for path in ["proyectos", "proyectos/actual", "proyectos/actual/api"] {
        archivo(
            &home
                .join("data/domains/software")
                .join(path)
                .join("GUIDE.md"),
            "Guía del proyecto",
            0o600,
        );
    }
    archivo(
        &home.join("data/domains/software/proyectos/actual/api/MEMORY.md"),
        "API_FH041",
        0o600,
    );
    archivo(&home.join("data/domains/software/policy.json"), &json!({
        "memory":{"readers":["cli","codex","claude"],"proposers":["cli","codex","claude"],"writers":["cli"]},
        "tools":[],"projectTools":["project-note"],
        "projectNotes":{(home.join("repo").to_str().unwrap()):"actual"}
    }).to_string(), 0o600);
}

fn fh041_project_note_retirado_bloquea_ambas_herramientas(cliente: &str) {
    let (mut acp, sid) = fh041_fixture_nativo_con_proyecto(cliente, true);
    let tools = fh041_catalogo(&mut acp, &sid);
    assert!(
        tools.iter().any(|t| t["name"] == "software_project-note"),
        "Montaje de proyecto inválido: {tools:?}"
    );
    let out = fh041_nativo(
        &mut acp,
        &sid,
        "software_memory-read",
        json!({"path":"software/proyectos/actual/api"}),
    );
    assert_eq!(
        fh041_restricciones(true, Some("API_FH041"), &out),
        Vec::<&str>::new(),
        "{cliente}: {out}"
    );
    let primera = fh041_nativo(
        &mut acp,
        &sid,
        "software_memory-propose",
        json!({"path":"software/proyectos/actual/api","note":"Primera propuesta autorizada"}),
    );
    assert_eq!(
        fh041_restricciones(true, None, &primera),
        Vec::<&str>::new(),
        "{cliente}: {primera}"
    );
    let proposals = acp.casa.path().join("data/domains/software/proposals");
    let snapshot = || {
        let mut files: Vec<_> = fs::read_dir(&proposals)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (entry.file_name(), fs::read(entry.path()).unwrap())
            })
            .collect();
        files.sort();
        files
    };
    let antes = snapshot();
    assert_eq!(antes.len(), 1);
    // Se mantiene la política de memoria y su mapa de proyecto; solo se retira
    // esta capacidad de la conversación por el mismo protocolo ACP.
    let (res, _) = acp.prompt(&sid, texto("/permisos quitar project-note"));
    assert_eq!(res["result"]["stopReason"], "end_turn", "{res}");
    for (tool, input) in [
        (
            "software_memory-read",
            json!({"path":"software/proyectos/actual/api"}),
        ),
        (
            "software_memory-propose",
            json!({"path":"software/proyectos/actual/api","note":"Segunda propuesta prohibida"}),
        ),
    ] {
        let out = fh041_nativo(&mut acp, &sid, tool, input);
        assert_eq!(
            fh041_restricciones(false, None, &out),
            Vec::<&str>::new(),
            "{cliente}: {out}"
        );
    }
    assert_eq!(
        snapshot(),
        antes,
        "Retirar project-note impide crear otra propuesta"
    );
    assert_eq!(
        fs::read_to_string(
            acp.casa
                .path()
                .join("data/domains/software/proyectos/actual/api/MEMORY.md")
        )
        .unwrap(),
        "API_FH041"
    );
    fh041_intactos(&acp);
}

// Las rutas inválidas se rechazan antes del consentimiento. Si el producto
// pide permiso por error, se rechaza y se cuenta, sin bloquear la fixture.
fn fh041_llamada_contando_permisos(
    acp: &mut Acp,
    sid: &str,
    tool: &str,
    input: Value,
) -> (Value, usize) {
    acp.id += 1;
    acp.enviar(
        json!({"jsonrpc":"2.0","id":acp.id,"method":"session/prompt",
        "params":{"sessionId":sid,"prompt":bloques_preview(solicitud_preview(tool,input))}}),
    );
    let limite = Instant::now() + Duration::from_secs(8);
    let mut avisos = vec![];
    let mut permisos = 0;
    loop {
        let frame = acp.siguiente(limite);
        if frame["method"] == "session/request_permission" {
            permisos += 1;
            fh038_decidir(acp, &frame, false);
        } else if frame.get("id").is_some() {
            assert_eq!(frame["id"], acp.id, "{frame}");
            assert_eq!(
                frame["result"]["stopReason"], "end_turn",
                "{frame} {avisos:?}"
            );
            let respuesta = resultado_preview(&avisos);
            let ok = respuesta.get("error").is_none() && respuesta["result"]["isError"] != true;
            return (json!({"ok":ok,"data":respuesta}), permisos);
        }
        avisos.push(frame);
    }
}

fn fh041_proyectos_sin_id_no_solicita_permiso(cliente: &str) {
    let (mut acp, sid) = fh041_fixture_nativo_con_proyecto(cliente, true);
    archivo(
        &acp.casa.path().join("data/permissions.json"),
        r#"{"mode":"preguntar"}"#,
        0o600,
    );
    let mut solicitudes = vec![];
    for (tool, input) in [
        ("software_memory-read", json!({"path":"software/proyectos"})),
        (
            "software_memory-propose",
            json!({"path":"software/proyectos","note":"Propuesta sin proyecto"}),
        ),
    ] {
        let (out, permisos) = fh041_llamada_contando_permisos(&mut acp, &sid, tool, input);
        assert_eq!(
            fh041_restricciones(false, None, &out),
            Vec::<&str>::new(),
            "{cliente} {tool}: {out}"
        );
        solicitudes.push((tool, permisos));
    }
    assert_eq!(
        solicitudes,
        vec![("software_memory-read", 0), ("software_memory-propose", 0)],
        "{cliente}: rechazar antes de pedir consentimiento"
    );
    assert!(!acp
        .casa
        .path()
        .join("data/domains/software/proyectos/MEMORY.md")
        .exists());
    assert!(!acp
        .casa
        .path()
        .join("data/domains/software/proposals")
        .exists());
    fh041_intactos(&acp);
}

fh041_clientes!(
    fh041_project_note_retirado_bloquea_ambas_herramientas,
    fh041_codex_project_note_retirado_bloquea_ambas_herramientas,
    fh041_claude_project_note_retirado_bloquea_ambas_herramientas
);
fh041_clientes!(
    fh041_proyectos_sin_id_no_solicita_permiso,
    fh041_codex_proyectos_sin_id_no_solicita_permiso,
    fh041_claude_proyectos_sin_id_no_solicita_permiso
);

// Un trabajo creado en un clon y retomado en un worktree debe satisfacer
// tanto la asignación original como la autorización de la sesión.
#[test]
fn fh041_un_worktree_no_puede_cambiar_el_proyecto_del_encargo() {
    for cliente in ["codex","claude"] {
        let (mut acp,sid)=fh041_fixture_nativo_con_proyecto(cliente,true);
        fh041_catalogo(&mut acp,&sid);
        let home=acp.casa.path();
        let original=home.join("original");
        fs::create_dir_all(original.join(".git")).unwrap();
        archivo(&original.join(".git/HEAD"),"ref: refs/heads/main\n",0o600);
        let path=home.join("data/domains/software/policy.json");
        let mut policy:Value=serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        policy["projectNotes"][original.to_str().unwrap()]=json!("otro");
        archivo(&path,&policy.to_string(),0o600);
        let db = rusqlite::Connection::open(home.join("data/flow.sqlite")).unwrap();
        let raw:String=db.query_row("SELECT data FROM jobs",[],|r|r.get(0)).unwrap();
        let mut job:Value=serde_json::from_str(&raw).unwrap();
        job["repo"]=json!({"cwd":job["root"]});
        job["root"]=json!(original);
        assert_eq!(db.execute("UPDATE jobs SET data=?1",[job.to_string()]).unwrap(),1);
        drop(db);
        for (tool,input) in [
            ("software_memory-read",json!({"path":"software/proyectos/actual/api"})),
            ("software_memory-propose",json!({"path":"software/proyectos/actual/api","note":"Fuga al proyecto actual"})),
        ] {
            let out=fh041_nativo(&mut acp,&sid,tool,input);
            assert_eq!(out["ok"],false,"{cliente} {tool}");
            assert!(!out.to_string().contains("API_FH041"));
        }
        assert!(!acp.casa.path().join("data/domains/software/proposals").exists());
    }
}
