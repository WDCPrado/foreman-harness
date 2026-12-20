#![allow(dead_code)]
#[path = "../src/obsidian.rs"]
mod obsidian;
#[path = "../src/profile.rs"]
mod profile;
#[path = "../src/safe.rs"]
mod safe;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
fn example() -> Value {
    json!({"name":" Ana ","occupation":"Diseñadora","description":"Identidad visual","tools":["Figma"," Figma ","Papel"],"deliverables":"PDF y originales","steps":[{"label":"Explorar","tools":["Papel"]},{"label":"Diseñar","tools":["Figma"]}]})
}
// Modelo de restricciones: la normalización conserva etiquetas, reserva IDs
// explícitos y da un identificador único y seguro a cada etapa. No optimiza.
fn violations(input: &Value, out: &Value) -> Vec<&'static str> {
    let mut errors = vec![];
    let steps = out["steps"].as_array().unwrap();
    let ids = steps
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect::<Vec<_>>();
    if ids.iter().collect::<std::collections::HashSet<_>>().len() != ids.len() {
        errors.push("identificadores repetidos");
    }
    for (before, after) in input["steps"].as_array().unwrap().iter().zip(steps) {
        if before["label"].as_str().unwrap().trim() != after["label"] {
            errors.push("etiqueta alterada");
        }
        if before.get("id").is_some() && before["id"] != after["id"] {
            errors.push("identificador explícito alterado");
        }
    }
    errors
}
#[test]
fn modelo_perfil() {
    let input = json!({"steps":[{"label":" Revisar ","id":"final"}]});
    assert_eq!(
        violations(&input, &json!({"steps":[{"label":"Revisar","id":"final"}]})),
        Vec::<&str>::new()
    );
    assert_eq!(
        violations(&input, &json!({"steps":[{"label":"Revisar","id":"otro"}]})),
        vec!["identificador explícito alterado"]
    );
}
#[test]
fn normaliza_sin_mutar_ni_imponer_git() {
    let input = example();
    let before = input.clone();
    let p = profile::normalize(&input).unwrap();
    assert_eq!(violations(&input, &p), Vec::<&str>::new());
    assert_eq!(input, before);
    assert_eq!(p["name"], "Ana");
    assert_eq!(p["tools"], json!(["Figma", "Papel"]));
    assert_eq!(p["clients"], json!([]));
    assert_eq!(p["kind"], "custom");
    assert_eq!(p["obsidian"], "none");
    assert_eq!(p["steps"][1]["id"], "disenar");
}
#[test]
fn colisiones_y_ids_reservados() {
    for count in 1..100 {
        let mut p = example();
        p["steps"] = json!((0..count)
            .map(|_| json!({"label":"Revisión"}))
            .chain([json!({"label":"Entrega","id":"revision"})])
            .collect::<Vec<_>>());
        let out = profile::normalize(&p).unwrap();
        assert!(violations(&p, &out).is_empty());
        assert_eq!(out["steps"][0]["id"], "revision-2");
    }
}
#[test]
fn rechaza_tipos_rutas_controles_y_extensiones() {
    let mut invalid = vec![Value::Null, json!({}), json!([])];
    for (key, v) in [
        ("name", json!("")),
        ("name", json!("a\u{7f}")),
        ("occupation", json!(1)),
        ("tools", json!("Figma")),
        ("steps", json!([])),
        ("steps", json!([{"id":"../escape","label":"A"}])),
        (
            "steps",
            json!([{"id":"same","label":"A"},{"id":"same","label":"B"}]),
        ),
        ("steps", json!([{"label":"A","extensions":[]}])),
        ("steps", json!([{"label":"A","extensions":["rs/"]}])),
        ("brainPath", json!("relativo")),
        ("clients", json!(["otro"])),
        ("kind", json!("otro")),
        ("review", json!({})),
        ("obsidian", json!(true)),
        ("obsidian", json!("auto")),
    ] {
        let mut p = example();
        p[key] = v;
        invalid.push(p);
    }
    for p in invalid {
        assert!(profile::normalize(&p).is_err(), "{p}");
    }
}
#[test]
fn conserva_opciones_descarta_desconocidos() {
    let mut p = example();
    p["review"] = json!("Revisar con cliente");
    p["preferences"] = json!("Español");
    p["brainPath"] = json!("/tmp/memoria");
    p["clients"] = json!(["codex", "claude", "codex"]);
    p["secret"] = json!("no copiar");
    let out = profile::normalize(&p).unwrap();
    assert_eq!(out["clients"], json!(["codex", "claude"]));
    assert_eq!(out["brainPath"], "/tmp/memoria");
    assert!(out.get("secret").is_none());
}
fn answers() -> Vec<&'static str> {
    vec![
        "Luz",
        "Diseñadora",
        "Identidad",
        "Figma",
        "SVG",
        "diseño",
        "Ilustrar",
        "Figma",
        "Prueba",
        "Español",
        "",
        "none",
        "codex",
    ]
}
#[test]
fn next_y_terminal_comparten_perfil() {
    let home = tempfile::tempdir().unwrap();
    let a = answers();
    let next = profile::next_question(&json!(a)).unwrap();
    assert_eq!(next["ready"], true);
    let mut output = vec![];
    let terminal = profile::interview_io(
        home.path(),
        &mut format!("{}\nsí\n", a.join("\n")).as_bytes(),
        &mut output,
    )
    .unwrap();
    assert_eq!(terminal, next["profile"]);
    assert!(String::from_utf8(output).unwrap().contains("Resumen"));
    assert_eq!(
        fs::metadata(home.path().join("profile.draft.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 1);
}
#[test]
fn next_valida_y_pregunta_obsidian() {
    assert_eq!(profile::next_question(&json!([])).unwrap()["field"], "name");
    let a = answers();
    let next = profile::next_question(&json!(&a[..11])).unwrap();
    assert_eq!(next["field"], "obsidian");
    assert_eq!(next["default"], "none");
    assert!(profile::next_question(&json!([3])).is_err());
    assert!(profile::next_question(&Value::Null).is_err());
    let mut a = a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    a[11] = "desconocido".into();
    assert!(profile::next_question(&json!(a)).is_err());
    a[11] = "none".into();
    a.push("de más".into());
    assert!(profile::next_question(&json!(a)).is_err());
}
#[test]
fn entrevista_reanuda_cancelacion_edicion_y_borrador_inseguro() {
    let home = tempfile::tempdir().unwrap();
    let mut out = vec![];
    assert!(
        profile::interview_io(home.path(), &mut b"Ana\nArtesana\n".as_slice(), &mut out).is_err()
    );
    assert!(safe::read(&home.path().join("profile.draft.json"))
        .unwrap()
        .contains("Ana"));
    let tail = "Cerámica\nArcilla\nPiezas\notro\nModelar\nArcilla\nRevisar\n\n\nnone\n\nno\n";
    assert!(
        profile::interview_io(home.path(), &mut tail.as_bytes(), &mut out)
            .unwrap_err()
            .to_string()
            .contains("sin confirmar")
    );
    let p = profile::interview_io(home.path(), &mut "sí\n".as_bytes(), &mut vec![]).unwrap();
    assert_eq!(p["name"], "Ana");
    let edits = format!("editar\nEva\n{}sí\n", "\n".repeat(12));
    let edited = profile::interview_io(home.path(), &mut edits.as_bytes(), &mut vec![]).unwrap();
    assert_eq!(edited["name"], "Eva");
    let draft = home.path().join("profile.draft.json");
    fs::remove_file(&draft).unwrap();
    let target = home.path().join("ajeno");
    fs::write(&target, "{}").unwrap();
    symlink(&target, &draft).unwrap();
    assert!(profile::interview_io(home.path(), &mut b"".as_slice(), &mut vec![]).is_err());
    assert_eq!(fs::read_to_string(target).unwrap(), "{}");
}
struct Vault {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    dir: PathBuf,
    bin: PathBuf,
    file: PathBuf,
}
impl Vault {
    fn new(native: bool) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().to_path_buf();
        let dir = home.join("brain");
        let bin = home.join("bin");
        fs::create_dir(&dir).unwrap();
        fs::create_dir(&bin).unwrap();
        if native {
            write(&bin.join("obsidian"), "");
            fs::set_permissions(bin.join("obsidian"), fs::Permissions::from_mode(0o700)).unwrap();
        }
        let file = home.join(".config/obsidian/obsidian.json");
        Self {
            _tmp: tmp,
            home,
            dir,
            bin,
            file,
        }
    }
    fn run(&self, apply: bool, runner: impl FnMut(&str, &[String]) -> obsidian::Output) -> Value {
        obsidian::run_with(
            &self.home,
            self.bin.to_str().unwrap(),
            None,
            "existing",
            &self.dir,
            apply,
            runner,
        )
        .unwrap()
    }
}
fn write(path: &Path, s: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, s).unwrap();
}
fn quiet(_: &str, _: &[String]) -> obsidian::Output {
    obsidian::Output {
        ok: true,
        ..Default::default()
    }
}
#[test]
fn obsidian_none_no_inspecciona() {
    assert_eq!(
        obsidian::run_with(
            Path::new("/ausente"),
            "",
            None,
            "none",
            Path::new("relativo"),
            true,
            |_, _| panic!("no ejecutar")
        )
        .unwrap()["status"],
        "skipped"
    );
}
#[test]
fn obsidian_doctor_no_escribe_y_registro_idempotente() {
    let f = Vault::new(true);
    assert_eq!(
        f.run(false, |_, _| panic!("no ejecutar"))["registered"],
        false
    );
    assert!(!f.file.exists());
    let original = "{\"vaults\":{\"anterior\":{\"path\":\"/otra\",\"ts\":7}},\"theme\":\"dark\"}\n";
    write(&f.file, original);
    fs::set_permissions(&f.file, fs::Permissions::from_mode(0o640)).unwrap();
    let r = f.run(true, quiet);
    assert_eq!(r["changed"], true);
    assert_eq!(
        fs::read_to_string(r["backup"].as_str().unwrap()).unwrap(),
        original
    );
    let data: Value = serde_json::from_str(&fs::read_to_string(&f.file).unwrap()).unwrap();
    assert_eq!(data["theme"], "dark");
    assert_eq!(data["vaults"]["anterior"]["ts"], 7);
    assert!(regex::Regex::new("^[a-f0-9]{16}$")
        .unwrap()
        .is_match(r["vaultId"].as_str().unwrap()));
    assert_eq!(
        fs::metadata(&f.file).unwrap().permissions().mode() & 0o777,
        0o640
    );
    let bytes = fs::read(&f.file).unwrap();
    assert_eq!(f.run(true, |_, _| panic!("no ejecutar"))["changed"], false);
    assert_eq!(fs::read(&f.file).unwrap(), bytes);
}
#[test]
fn obsidian_abierto_electron_y_editor() {
    for process in [
        "obsidian /opt/Obsidian/obsidian",
        "electron43 /usr/bin/electron43 /usr/lib/obsidian/app.asar --flag",
    ] {
        let f = Vault::new(true);
        let r = f.run(true, |_, _| obsidian::Output {
            ok: true,
            stdout: process.into(),
            missing: false,
        });
        assert_eq!(r["status"], "warning");
        assert!(!f.file.exists());
    }
    let f = Vault::new(true);
    assert_eq!(
        f.run(true, |_, _| obsidian::Output {
            ok: true,
            stdout: format!("nvim nvim {}", f.file.display()),
            missing: false
        })["changed"],
        true
    );
}
#[test]
fn obsidian_json_enlaces_y_lock_se_conservan() {
    let f = Vault::new(true);
    for bad in ["{", "[]", "null", "{\"vaults\":[]}"] {
        write(&f.file, bad);
        assert_eq!(f.run(true, quiet)["status"], "failed");
        assert_eq!(fs::read_to_string(&f.file).unwrap(), bad);
    }
    fs::remove_file(&f.file).unwrap();
    let target = f.home.join("target");
    write(&target, "{}");
    symlink(&target, &f.file).unwrap();
    assert!(obsidian::run_with(
        &f.home,
        f.bin.to_str().unwrap(),
        None,
        "existing",
        &f.dir,
        true,
        quiet
    )
    .is_err());
    fs::remove_file(&f.file).unwrap();
    write(
        &PathBuf::from(format!("{}.foreman.lock", f.file.display())),
        "otro",
    );
    assert_eq!(f.run(true, quiet)["status"], "warning");
    assert!(!f.file.exists());
    assert_eq!(fs::read_to_string(target).unwrap(), "{}");
}
#[test]
fn obsidian_concurrencia_limpia_temporal_y_preserva_ajeno() {
    let f = Vault::new(true);
    write(&f.file, "{}");
    let mut probes = 0;
    let r = f.run(true, |_, _| {
        probes += 1;
        if probes == 2 {
            write(&f.file, "{\"foreign\":true}");
        }
        quiet("", &[])
    });
    assert_eq!(r["status"], "warning");
    assert_eq!(fs::read_to_string(&f.file).unwrap(), "{\"foreign\":true}");
    assert!(!PathBuf::from(format!("{}.foreman.lock", f.file.display())).exists());
    assert!(!fs::read_dir(f.file.parent().unwrap()).unwrap().any(|e| e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .contains(".tmp-")));
}
#[test]
fn obsidian_separa_configuracion_y_respeta_xdg() {
    let f = Vault::new(true);
    let config = f.file.parent().unwrap();
    fs::create_dir_all(config).unwrap();
    for dir in [config.to_path_buf(), config.join("brain")] {
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(
            obsidian::run_with(
                &f.home,
                f.bin.to_str().unwrap(),
                None,
                "existing",
                &dir,
                true,
                quiet
            )
            .unwrap()["status"],
            "failed"
        );
    }
    let xdg = f.home.join("xdg");
    write(
        &xdg.join("obsidian/obsidian.json"),
        &json!({"vaults":{"anterior":{"path":format!("{}/",f.dir.display())}}}).to_string(),
    );
    assert_eq!(
        obsidian::run_with(
            &f.home,
            f.bin.to_str().unwrap(),
            Some(&xdg),
            "existing",
            &f.dir,
            false,
            |_, _| panic!("no ejecutar")
        )
        .unwrap()["vaultId"],
        "anterior"
    );
}
#[test]
fn flatpak_exige_permiso_efectivo() {
    for permission in ["", "read-only", "hidden", "read-write"] {
        let f = Vault::new(false);
        let r = f.run(true, |command, args| obsidian::Output {
            ok: true,
            stdout: if command == "flatpak" && args.iter().any(|s| s.starts_with("--file-access="))
            {
                permission.into()
            } else {
                String::new()
            },
            missing: false,
        });
        assert_eq!(
            r["status"],
            if permission == "read-write" {
                "ok"
            } else {
                "warning"
            }
        );
        if permission != "read-write" {
            assert_eq!(r["retry"][3], format!("--filesystem={}", f.dir.display()));
            assert!(!f.home.join(".var").exists());
        } else {
            assert!(r["config"]
                .as_str()
                .unwrap()
                .contains(".var/app/md.obsidian.Obsidian/"));
        }
    }
}
#[test]
fn flatpak_instala_solo_por_pedido_y_confirma() {
    for (mode, apply, remote, confirm) in [
        ("existing", true, true, true),
        ("install", false, true, true),
        ("install", true, false, true),
        ("install", true, true, false),
        ("install", true, true, true),
    ] {
        let f = Vault::new(false);
        let mut installed = false;
        let mut installs = 0;
        let r = obsidian::run_with(&f.home, "", None, mode, &f.dir, apply, |command, args| {
            if command == "ps" {
                return quiet(command, args);
            }
            match args[0].as_str() {
                "info" if args.iter().any(|s| s.starts_with("--file-access=")) => {
                    obsidian::Output {
                        ok: true,
                        stdout: "read-write".into(),
                        missing: false,
                    }
                }
                "info" => obsidian::Output {
                    ok: installed && confirm,
                    ..Default::default()
                },
                "remotes" => obsidian::Output {
                    ok: true,
                    stdout: if remote {
                        "flathub\n".into()
                    } else {
                        String::new()
                    },
                    missing: false,
                },
                "install" => {
                    installs += 1;
                    installed = true;
                    quiet(command, args)
                }
                _ => Default::default(),
            }
        })
        .unwrap();
        assert_eq!(installs, usize::from(mode == "install" && apply && remote));
        if mode == "install" && apply && remote && confirm {
            assert_eq!(r["installed"], true);
            assert_eq!(r["changed"], true);
        }
    }
}
struct Cli {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    private: PathBuf,
}
impl Cli {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("user");
        let private = tmp.path().join("private");
        fs::create_dir(&home).unwrap();
        Self {
            _tmp: tmp,
            home,
            private,
        }
    }
    fn run(&self, args: &[&str], input: Option<&Value>) -> (bool, Value) {
        let mut c = Command::new(env!("CARGO_BIN_EXE_fh"));
        c.args(args)
            .env("HOME", &self.home)
            .env("FH_HOME", &self.private)
            .env("PATH", self.home.join(".local/bin"))
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("XDG_DATA_HOME", self.home.join(".local/share"))
            .env("XDG_CACHE_HOME", self.home.join(".cache"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        if let Some(input) = input {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(input.to_string().as_bytes())
                .unwrap();
        } else {
            drop(child.stdin.take());
        }
        let out = child.wait_with_output().unwrap();
        let raw = if out.stdout.is_empty() {
            &out.stderr
        } else {
            &out.stdout
        };
        (
            out.status.success(),
            serde_json::from_slice(raw)
                .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(raw))),
        )
    }
    fn success(&self, args: &[&str], input: Option<&Value>) -> Value {
        let (ok, v) = self.run(args, input);
        assert!(ok, "{v}");
        v
    }
}
fn status<'a>(v: &'a Value, id: &str) -> &'a Value {
    &v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == id)
        .unwrap()["status"]
}
#[test]
fn setup_plan_next_e_invalidos_no_escriben() {
    let c = Cli::new();
    assert_eq!(
        c.success(&["setup", "--next"], Some(&json!({"answers":[]})))["field"],
        "name"
    );
    for mode in ["none", "existing", "install"] {
        let mut p = example();
        p["obsidian"] = json!(mode);
        assert!(c.success(&["setup", "--json", "--plan"], Some(&p))["plan"].is_array());
        assert!(!c.private.exists());
    }
    for args in [
        vec!["setup", "--pla", "--json"],
        vec!["setup", "--json", "--obsidian", "install"],
    ] {
        assert!(!c.run(&args, Some(&example())).0);
        assert!(!c.private.exists());
    }
    let mut p = example();
    p["name"] = json!("");
    assert!(!c.run(&["setup", "--json"], Some(&p)).0);
    assert!(!c.private.exists());
}
#[test]
fn setup_instala_repara_y_preserva_notas_perfil_y_log() {
    let c = Cli::new();
    let mut p = example();
    p["clients"] = json!(["codex", "claude"]);
    let setup = c.success(&["setup", "--json"], Some(&p));
    assert_eq!(status(&setup, "clients"), "ok");
    let saved = fs::read(c.private.join("profile.json")).unwrap();
    let memory = c.private.join("brain/MEMORY.md");
    let content = fs::read_to_string(&memory).unwrap() + "\n- [[nota-personal]]\n";
    write(&memory, &content);
    write(&c.private.join("brain/nota-personal.md"), "Irremplazable");
    fs::remove_file(c.home.join(".local/bin/fh")).unwrap();
    fs::remove_file(c.home.join(".codex/skills/foreman")).unwrap();
    assert!(!c.run(&["doctor"], None).0);
    let repaired = c.success(&["setup"], None);
    assert_eq!(status(&repaired, "clients"), "ok");
    assert_eq!(fs::read(c.private.join("profile.json")).unwrap(), saved);
    assert_eq!(fs::read_to_string(memory).unwrap(), content);
    assert_eq!(c.success(&["doctor"], None)["configured"], true);
    assert!(!c.home.join(".config/obsidian").exists());
    let log = c.private.join("setup.jsonl");
    assert_eq!(
        fs::metadata(&log).unwrap().permissions().mode() & 0o777,
        0o600
    );
    for line in fs::read_to_string(log).unwrap().lines() {
        let event: Value = serde_json::from_str(line).unwrap();
        assert_eq!(event.as_object().unwrap().len(), 3);
        assert!(event["date"].as_str().unwrap().ends_with('Z'));
    }
}
#[test]
fn setup_conserva_comando_y_perfil_ajenos() {
    for link in [false, true] {
        let c = Cli::new();
        let command = c.home.join(".local/bin/fh");
        let target = c.home.join("ajeno");
        write(&target, "irremplazable");
        fs::create_dir_all(command.parent().unwrap()).unwrap();
        if link {
            symlink(&target, &command).unwrap();
        } else {
            write(&command, "ajeno");
        }
        assert!(!c.run(&["setup", "--json"], Some(&example())).0);
        assert_eq!(fs::read_to_string(target).unwrap(), "irremplazable");
        assert!(!c.private.exists());
    }
    let c = Cli::new();
    fs::create_dir(&c.private).unwrap();
    fs::set_permissions(&c.private, fs::Permissions::from_mode(0o700)).unwrap();
    let target = c.home.join("perfil-ajeno");
    write(&target, "{}");
    symlink(&target, c.private.join("profile.json")).unwrap();
    assert!(!c.run(&["setup", "--json"], Some(&example())).0);
    assert_eq!(fs::read_to_string(target).unwrap(), "{}");
}
#[test]
fn setup_edicion_explicita_y_obsidian_ya_registrado() {
    let c = Cli::new();
    let p = example();
    c.success(&["setup", "--json"], Some(&p));
    let mut changed = p.clone();
    changed["name"] = json!("Eva");
    assert!(!c.run(&["setup", "--json"], Some(&changed)).0);
    c.success(&["setup", "--json", "--edit"], Some(&changed));
    assert_eq!(c.success(&["profile"], None)["name"], "Eva");
    let exe = c.home.join(".local/bin/obsidian");
    write(&exe, "");
    fs::set_permissions(exe, fs::Permissions::from_mode(0o700)).unwrap();
    let config = c.home.join(".config/obsidian/obsidian.json");
    let bytes = json!({"vaults":{"inicial":{"path":c.private.join("brain")}}}).to_string();
    write(&config, &bytes);
    assert_eq!(
        status(
            &c.success(&["setup", "--obsidian", "existing"], None),
            "obsidian"
        ),
        "ok"
    );
    assert_eq!(
        status(
            &c.success(&["setup", "--obsidian", "none"], None),
            "obsidian"
        ),
        "skipped"
    );
    assert_eq!(fs::read_to_string(config).unwrap(), bytes);
}
#[test]
fn setup_skill_modificada_bloquea_y_brain_perdido_se_repara() {
    let c = Cli::new();
    c.success(&["setup", "--json"], Some(&example()));
    fs::remove_dir_all(c.private.join("brain")).unwrap();
    assert!(!c.run(&["doctor"], None).0);
    c.success(&["setup"], None);
    let skill = c.private.join("skills/foreman/SKILL.md");
    write(&skill, "contenido local");
    assert!(!c.run(&["setup", "--plan"], None).0);
    assert!(!c.run(&["doctor"], None).0);
    assert!(!c.run(&["setup"], None).0);
    assert_eq!(fs::read_to_string(skill).unwrap(), "contenido local");
}

#[test]
fn perfil_conserva_whitespace_compatible_con_json_anterior() {
    let mut p = example();
    p["name"] = json!("\u{feff}Ana\u{feff}");
    assert_eq!(profile::normalize(&p).unwrap()["name"], "Ana");
    p["name"] = json!("\u{0085}Ana\u{0085}");
    assert_eq!(profile::normalize(&p).unwrap()["name"], p["name"]);
}
#[test]
fn obsidian_hardlinks_symlinks_y_procesos_inaccesibles() {
    let f = Vault::new(true);
    let target = f.home.join("ajeno");
    write(&target, "{}");
    fs::create_dir_all(f.file.parent().unwrap()).unwrap();
    fs::hard_link(&target, &f.file).unwrap();
    assert!(obsidian::run_with(
        &f.home,
        f.bin.to_str().unwrap(),
        None,
        "existing",
        &f.dir,
        true,
        quiet
    )
    .is_err());
    fs::remove_file(&f.file).unwrap();
    assert_eq!(f.run(true, |_, _| Default::default())["status"], "warning");
    assert!(!f.file.exists());
    let link = f.home.join("boveda");
    symlink(&f.dir, &link).unwrap();
    assert!(obsidian::run_with(
        &f.home,
        f.bin.to_str().unwrap(),
        None,
        "existing",
        &link,
        true,
        quiet
    )
    .is_err());
    assert_eq!(fs::read_to_string(target).unwrap(), "{}");
}
#[test]
fn obsidian_falta_flatpak_y_install_en_diagnostico_no_instala() {
    let f = Vault::new(false);
    for apply in [false, true] {
        let r = obsidian::run_with(&f.home, "", None, "install", &f.dir, apply, |_, args| {
            assert_ne!(args[0], "install");
            obsidian::Output {
                missing: true,
                ..Default::default()
            }
        })
        .unwrap();
        assert_eq!(r["status"], if apply { "failed" } else { "warning" });
        assert!(!f.file.exists());
    }
}

#[test]
fn obsidian_registra_la_misma_memoria_que_valida_foreman() {
    let c = Cli::new();
    let mut p = example();
    let vault = c.home.join("externa");
    fs::create_dir_all(vault.join("sub")).unwrap();
    write(&vault.join("memoria/MEMORY.md"), "Índice externo");
    symlink(vault.join("sub"), c.home.join("enlace")).unwrap();
    fs::create_dir(c.home.join("memoria")).unwrap();
    p["brainPath"] = json!(c.home.join("enlace/../memoria"));
    c.success(&["setup", "--json"], Some(&p));
    let exe = c.home.join(".local/bin/obsidian");
    write(&exe, "");
    fs::set_permissions(exe, fs::Permissions::from_mode(0o700)).unwrap();
    let config = c.home.join(".config/obsidian/obsidian.json");
    let bytes = json!({"vaults":{"real":{"path":vault.join("memoria")}}}).to_string();
    write(&config, &bytes);
    let result = c.success(&["setup", "--obsidian", "existing"], None);
    assert_eq!(
        result["brain"]["index"],
        json!(vault.join("memoria/MEMORY.md"))
    );
    assert_eq!(fs::read_to_string(config).unwrap(), bytes);
}

#[test]
fn migrar_el_enlace_del_clon_es_idempotente_y_mantiene_otros_comandos() {
    let c = Cli::new();
    let root = c.home.join("proyecto");
    let cli = root.join("target/release/fh");
    fs::create_dir_all(cli.parent().unwrap()).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_fh"), &cli).unwrap();
    let link = c.home.join(".local/bin/fh");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    let install = || {
        Command::new(&cli)
            .env_clear()
            .env("HOME", &c.home)
            .arg("install")
            .output()
            .unwrap()
            .status
            .success()
    };
    let foreign = c.home.join("ajeno/bin/fh.mjs");
    symlink(&foreign, &link).unwrap();
    assert!(!install());
    assert_eq!(fs::read_link(&link).unwrap(), foreign);
    fs::remove_file(&link).unwrap();
    symlink(root.join("bin/fh.mjs"), &link).unwrap();
    assert!(install() && install());
    assert_eq!(fs::read_link(&link).unwrap(), cli);
}
