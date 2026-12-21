//! Memoria distribuible por dominio. No consulta el brain general ni perfiles personales.
use crate::{domains, safe};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

const NOTE_LIMIT: usize = 16 * 1024;
const INDEX_LIMIT: usize = 1024 * 1024;
const RECORD_LIMIT: usize = 128 * 1024;

fn field<'a>(value: &'a Value, key: &str, limit: usize) -> Result<&'a str> {
    let text = value[key].as_str().context("Falta un campo de texto")?;
    ensure!(
        !text.trim().is_empty()
            && text.len() <= limit
            && !text
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t'),
        "Campo de texto vacío, inválido o demasiado grande"
    );
    Ok(text)
}

fn permitted(policy: &Value, permission: &str, actor: &str) -> Result<()> {
    ensure!(
        matches!(actor, "cli" | "codex" | "claude"),
        "Actor desconocido"
    );
    ensure!(
        policy["memory"][permission]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == actor),
        "Actor sin permiso de memoria"
    );
    Ok(())
}

fn read(path: &Path, limit: usize) -> Result<String> {
    ensure!(safe::file_exists(path)?, "Falta un archivo de memoria");
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && meta.uid() == unsafe { libc::geteuid() }
            && meta.mode() & 0o077 == 0
            && meta.len() <= limit as u64,
        "Archivo de memoria inseguro o demasiado grande"
    );
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "Archivo de memoria demasiado grande");
    String::from_utf8(bytes).context("Memoria con texto inválido")
}

fn atomic(path: &Path, content: &str, publication: &mut safe::Publication<'_>) -> Result<()> {
    safe::file_exists(path)?;
    let parent = path.parent().context("Ruta de memoria inválida")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(content.as_bytes())?;
    temp.as_file().sync_all()?;
    #[cfg(test)]
    crate::project_files::commit_hook("before-proposal");
    publication.publish(|| {
        temp.persist(path)?;
        Ok(())
    })?;
    #[cfg(test)]
    crate::project_files::commit_hook("after-proposal");
    File::open(parent)?.sync_all()?;
    Ok(())
}

fn proposal_id(work: &str, domain: &str, note: &str) -> String {
    // JSON delimita sin ambigüedad los tres componentes; el id nunca contiene texto.
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&json!([work, domain, note])).unwrap())
    )
}

// Solo existe en memoria y nunca se serializa en el historial del trabajo.
#[derive(Debug)]
pub struct Confirmation {
    work: String,
    domain: String,
    note: String,
    id: String,
}

impl std::fmt::Display for Confirmation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Pendiente de confirmación local")
    }
}
impl std::error::Error for Confirmation {}
impl Confirmation {
    pub fn ask(&self) -> Result<()> {
        let Self {
            work,
            domain,
            note,
            id,
        } = self;
        use std::io::BufRead;
        let mut tty = OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .context("Esta política requiere confirmación en una terminal local")?;
        writeln!(
            tty,
            "Memoria de {domain}, trabajo {work}. Propuesta {note:?}"
        )?;
        write!(tty, "Escribe el código {} para guardarla: ", &id[..8])?;
        tty.flush()?;
        let mut answer = String::new();
        std::io::BufReader::new(tty)
            .take(32)
            .read_line(&mut answer)?;
        ensure!(answer.trim() == &id[..8], "La propuesta sigue pendiente");

        Ok(())
    }
}

#[cfg(test)]
fn command(home: &Path, job: &Value, sub: &str, input: &Value, actor: &str) -> Result<Value> {
    apply(home, job, sub, input, actor, None)
}

pub fn apply(
    home: &Path,
    job: &Value,
    sub: &str,
    input: &Value,
    actor: &str,
    approval: Option<bool>,
) -> Result<Value> {
    apply_checked(
        home,
        job,
        sub,
        input,
        actor,
        approval,
        &mut safe::Publication::new(&std::sync::atomic::AtomicBool::new(false)),
    )
}

pub fn apply_checked(
    home: &Path,
    job: &Value,
    sub: &str,
    input: &Value,
    actor: &str,
    approval: Option<bool>,
    publication: &mut safe::Publication<'_>,
) -> Result<Value> {
    let keys: &[&str] = match sub {
        "propose" => &["work", "domain", "note"],
        "approve" => &["work", "domain", "id"],
        "read" => &["work", "domain"],
        _ => anyhow::bail!("Usa memory propose, approve o read"),
    };
    let object = input.as_object().context("La entrada debe ser un objeto")?;
    ensure!(
        object.len() == keys.len() && object.keys().all(|k| keys.contains(&k.as_str())),
        "Campos de memoria inesperados o ausentes"
    );
    let work = field(input, "work", 128)?;
    let domain = field(input, "domain", 63)?;
    ensure!(
        job["work"] == work && job["status"] == "In Progress",
        "La memoria requiere el mismo trabajo en curso"
    );
    ensure!(
        job["domains"]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|v| v == domain)),
        "Dominio no asignado al trabajo"
    );
    let permission = match sub {
        "read" => "readers",
        "propose" => "proposers",
        _ => "writers",
    };
    permitted(&domains::policy(home, domain)?, permission, actor)?;
    let folder = domains::memory_folder(home, domain)?;
    let brain = folder.join("brain");
    domains::memory_dir(&brain)?;
    ensure!(
        !brain.join(".git").is_symlink() && !brain.join(".git").try_exists()?,
        "La memoria del dominio debe quedar fuera de Git"
    );
    let index = brain.join("MEMORY.md");
    if sub == "read" {
        return Ok(json!({"domain":domain,"content":read(&index, INDEX_LIMIT)?}));
    }
    let note = if sub == "propose" {
        Some(field(input, "note", NOTE_LIMIT)?)
    } else {
        None
    };
    let id = if let Some(note) = note {
        proposal_id(work, domain, note)
    } else {
        let id = field(input, "id", 64)?;
        ensure!(
            id.len() == 64
                && id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "Identificador de propuesta inválido"
        );
        id.to_owned()
    };
    let lock_path = folder.join(".memory.lock");
    safe::file_exists(&lock_path)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&lock_path)?;
    let meta = lock.metadata()?;
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && meta.uid() == unsafe { libc::geteuid() }
            && meta.mode() & 0o077 == 0,
        "Lock de memoria inseguro"
    );
    // En chat una contención devuelve el control sin bloquear la cancelación.
    if job.get("channel").is_some() {
        lock.try_lock()
            .map_err(|_| anyhow::anyhow!("Memoria en uso"))?;
    } else {
        lock.lock()?;
    }
    // Revalida bajo lock: una revocación anterior a esta escritura debe respetarse.
    let policy = domains::policy(home, domain)?;
    permitted(&policy, permission, actor)?;
    let pending = folder.join("proposals");
    safe::dir(&pending, sub == "propose")?;
    domains::memory_dir(&pending)?;
    ensure!(
        !pending.join(".git").is_symlink() && !pending.join(".git").try_exists()?,
        "Las propuestas deben quedar fuera de Git"
    );
    let path = pending.join(format!("{id}.json"));
    if let Some(note) = note {
        let record = json!({"work":work,"domain":domain,"note":note});
        if safe::file_exists(&path)? {
            let previous: Value =
                serde_json::from_str(&read(&path, RECORD_LIMIT)?).context("Propuesta inválida")?;
            ensure!(previous == record, "La propuesta no coincide");
        } else {
            atomic(
                &path,
                &(serde_json::to_string(&record)? + "\n"),
                publication,
            )?;
        }
        return Ok(json!({"id":id,"status":"pending"}));
    }
    let record: Value =
        serde_json::from_str(&read(&path, RECORD_LIMIT)?).context("Propuesta inválida")?;
    ensure!(
        record.as_object().is_some_and(|o| o.len() == 3)
            && record["work"] == work
            && record["domain"] == domain,
        "La propuesta no pertenece al trabajo y dominio"
    );
    let note = field(&record, "note", NOTE_LIMIT)?;
    ensure!(
        proposal_id(work, domain, note) == id,
        "La propuesta no coincide con su identificador"
    );
    let mut content = read(&index, INDEX_LIMIT)?;
    let marker = format!("<!-- fh-memory:{id} -->");
    if !content.lines().any(|line| line == marker) {
        if actor == "cli" && policy["memory"]["confirmCli"] == true {
            match approval {
                None => {
                    return Err(Confirmation {
                        work: work.into(),
                        domain: domain.into(),
                        note: note.into(),
                        id: id.clone(),
                    }
                    .into())
                }
                Some(false) => anyhow::bail!("La propuesta sigue pendiente"),
                Some(true) => {}
            }
        }
        // Citar cada línea impide que una nota suplante el marcador de otra.
        content.push_str(&format!("\n{marker}\n"));
        for line in note.lines() {
            content.push_str("> ");
            content.push_str(line);
            content.push('\n');
        }
        ensure!(
            content.len() <= INDEX_LIMIT,
            "El índice de memoria supera el límite"
        );
        atomic(&index, &content, publication)?;
    }
    Ok(json!({"id":id,"status":"approved"}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink, process::Command};

    // Tabla de decisión: en curso × dominio asignado × rol autorizado.
    fn violations(
        active: bool,
        assigned: bool,
        allowed: bool,
        accepted: bool,
    ) -> Vec<&'static str> {
        if accepted == (active && assigned && allowed) {
            vec![]
        } else {
            vec!["Solo un trabajo en curso con dominio y permiso accede a su memoria"]
        }
    }

    #[test]
    fn modelo_memoria_del_dominio() {
        assert!(violations(true, true, true, true).is_empty());
        assert_eq!(
            violations(true, false, true, true),
            vec!["Solo un trabajo en curso con dominio y permiso accede a su memoria"]
        );
    }

    fn sandbox(name: &str, test: impl FnOnce(&Path)) {
        if std::env::var("FH_DOMAIN_MEMORY_CASE").as_deref() == Ok(name) {
            test(Path::new(&std::env::var("FH_HOME").unwrap()));
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let user = root.path().join("user");
        safe::dir(&user, true).unwrap();
        let qualified = format!(
            "{}::{name}",
            module_path!()
                .split("::")
                .skip(1)
                .collect::<Vec<_>>()
                .join("::")
        );
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &qualified, "--nocapture"])
            .env("FH_DOMAIN_MEMORY_CASE", name)
            .env("HOME", user)
            .env("FH_HOME", root.path().join("data"))
            .env_remove("CODEX_THREAD_ID")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CLAUDECODE")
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
    fn init(home: &Path) -> Value {
        safe::dir(home, true).unwrap();
        domains::command(home, &["init".into()], &json!({"id":"software"})).unwrap();
        json!({"work":"FH-TEST","status":"In Progress","domains":["software"]})
    }
    fn input() -> Value {
        json!({"work":"FH-TEST","domain":"software"})
    }
    fn propose(home: &Path, job: &Value, note: &str) -> Value {
        let mut data = input();
        data["note"] = json!(note);
        command(home, job, "propose", &data, "codex").unwrap()
    }

    #[test]
    fn permisos_estados_y_alcance_del_trabajo() {
        sandbox("permisos_estados_y_alcance_del_trabajo", |h| {
            let mut job = init(h);
            let proposal = propose(h, &job, "Aprendizaje");
            for status in ["Todo", "In Progress", "In Review", "Done", "Canceled"] {
                for assigned in [false, true] {
                    for actor in ["cli", "codex", "claude", "inventado"] {
                        for sub in ["read", "propose", "approve"] {
                            job["status"] = json!(status);
                            job["domains"] = if assigned {
                                json!(["software"])
                            } else {
                                json!([])
                            };
                            let mut data = input();
                            if sub == "propose" {
                                data["note"] = json!("Aprendizaje");
                            }
                            if sub == "approve" {
                                data["id"] = proposal["id"].clone();
                            }
                            let result = command(h, &job, sub, &data, actor);
                            assert!(
                                violations(
                                    status == "In Progress",
                                    assigned,
                                    if sub == "approve" {
                                        actor == "cli"
                                    } else {
                                        actor != "inventado"
                                    },
                                    result.is_ok()
                                )
                                .is_empty(),
                                "{status} {assigned} {actor} {sub}"
                            );
                        }
                    }
                }
            }
        });
    }

    #[test]
    fn aprobar_es_idempotente_y_no_toca_el_indice_general() {
        sandbox("aprobar_es_idempotente_y_no_toca_el_indice_general", |h| {
            let job = init(h);
            safe::dir(&h.join("brain"), true).unwrap();
            safe::write_once(&h.join("brain/MEMORY.md"), "GENERAL").unwrap();
            let index = h.join("domains/software/brain/MEMORY.md");
            let before = fs::read_to_string(&index).unwrap();
            let proposal = propose(h, &job, "Conocimiento confirmado\nSegunda línea");
            assert_eq!(proposal["status"], "pending");
            assert_eq!(fs::read_to_string(&index).unwrap(), before);
            let mut approval = input();
            approval["id"] = proposal["id"].clone();
            for actor in ["codex", "claude"] {
                assert!(command(h, &job, "approve", &approval, actor).is_err());
            }
            assert_eq!(fs::read_to_string(&index).unwrap(), before);
            std::thread::scope(|scope| {
                for _ in 0..8 {
                    scope.spawn(|| {
                        assert_eq!(
                            command(h, &job, "approve", &approval, "cli").unwrap()["status"],
                            "approved"
                        )
                    });
                }
            });
            let after = fs::read_to_string(&index).unwrap();
            assert_eq!(after.matches("> Conocimiento confirmado\n").count(), 1);
            assert_eq!(
                propose(h, &job, "Conocimiento confirmado\nSegunda línea"),
                proposal
            );
            assert_eq!(
                command(h, &job, "read", &input(), "claude").unwrap(),
                json!({"domain":"software","content":after})
            );
            assert_eq!(
                fs::read_to_string(h.join("brain/MEMORY.md")).unwrap(),
                "GENERAL"
            );
            let mut other = job.clone();
            other["work"] = json!("OTRO");
            approval["work"] = json!("OTRO");
            assert!(command(h, &other, "approve", &approval, "cli").is_err());
        });
    }

    #[test]
    fn politica_ausente_o_malformada_y_entradas_ajenas_no_conceden_acceso() {
        sandbox(
            "politica_ausente_o_malformada_y_entradas_ajenas_no_conceden_acceso",
            |h| {
                let job = init(h);
                for key in ["actor", "identity", "path", "resource"] {
                    let mut data = input();
                    data[key] = json!("cli");
                    assert!(command(h, &job, "read", &data, "cli").is_err());
                }
                let policy = h.join("domains/software/policy.json");
                for malformed in [
                    json!({"tools":[]}),
                    json!({"tools":[],"memory":{"readers":["cli"],"proposers":null,"writers":["cli"]}}),
                    json!({"tools":["x","x"],"memory":{"readers":["cli"],"proposers":["cli"],"writers":["cli"]}}),
                ] {
                    fs::write(&policy, malformed.to_string()).unwrap();
                    assert!(command(h, &job, "read", &input(), "cli").is_err());
                }
                fs::remove_file(policy).unwrap();
                assert!(command(h, &job, "read", &input(), "cli").is_err());
            },
        );
    }

    #[test]
    fn init_migra_sin_pisar_politicas_y_rechaza_enlaces() {
        sandbox("init_migra_sin_pisar_politicas_y_rechaza_enlaces", |h| {
            let job = init(h);
            let policy = h.join("domains/software/policy.json");
            fs::remove_file(&policy).unwrap();
            domains::command(h, &["init".into()], &json!({"id":"software"})).unwrap();
            let mut custom = domains::policy(h, "software").unwrap();
            custom["future"] = json!({"keep":true});
            custom["memory"]["readers"] = json!([]);
            fs::write(&policy, custom.to_string()).unwrap();
            domains::command(h, &["init".into()], &json!({"id":"software"})).unwrap();
            assert_eq!(domains::policy(h, "software").unwrap(), custom);
            assert!(command(h, &job, "read", &input(), "cli").is_err());
            fs::remove_file(&policy).unwrap();
            let outside = h.join("outside");
            safe::write_once(&outside, &custom.to_string()).unwrap();
            symlink(&outside, &policy).unwrap();
            assert!(domains::policy(h, "software").is_err());
            assert!(domains::policy(h, "../software").is_err());
        });
    }

    #[test]
    fn limites_propuestas_alteradas_y_rutas_enlazadas_se_rechazan() {
        sandbox(
            "limites_propuestas_alteradas_y_rutas_enlazadas_se_rechazan",
            |h| {
                let job = init(h);
                let mut data = input();
                for note in [
                    String::new(),
                    "x".repeat(NOTE_LIMIT + 1),
                    "texto\0oculto".into(),
                ] {
                    data["note"] = json!(note);
                    assert!(command(h, &job, "propose", &data, "cli").is_err());
                }
                let proposal = propose(h, &job, "Nota intacta");
                let mut approval = input();
                approval["id"] = proposal["id"].clone();
                let record = h
                    .join("domains/software/proposals")
                    .join(format!("{}.json", proposal["id"].as_str().unwrap()));
                let original = fs::read_to_string(&record).unwrap();
                let mut tampered: Value = serde_json::from_str(&original).unwrap();
                tampered["note"] = json!("Nota alterada");
                fs::write(&record, tampered.to_string()).unwrap();
                assert!(command(h, &job, "approve", &approval, "cli").is_err());
                fs::write(&record, original).unwrap();
                let index = h.join("domains/software/brain/MEMORY.md");
                let outside = h.join("outside");
                fs::rename(&index, &outside).unwrap();
                let original = fs::read_to_string(&outside).unwrap();
                symlink(&outside, &index).unwrap();
                assert!(command(h, &job, "read", &input(), "cli").is_err());
                assert!(command(h, &job, "approve", &approval, "cli").is_err());
                assert_eq!(fs::read_to_string(&outside).unwrap(), original);
                fs::remove_file(&index).unwrap();
                fs::hard_link(&outside, &index).unwrap();
                assert!(command(h, &job, "approve", &approval, "cli").is_err());
            },
        );
    }
}
