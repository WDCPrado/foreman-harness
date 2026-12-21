//! Memoria distribuible por dominio. No consulta el brain general ni perfiles personales.
use crate::{domains, project_files, safe};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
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
    read_private(path, limit, false)
}

fn read_private(path: &Path, limit: usize, exact_mode: bool) -> Result<String> {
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
            && (!exact_mode || meta.mode() & 0o7777 == 0o600)
            && meta.len() <= limit as u64,
        "Archivo de memoria inseguro o demasiado grande"
    );
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "Archivo de memoria demasiado grande");
    String::from_utf8(bytes).context("Memoria con texto inválido")
}

fn atomic(
    path: &Path,
    content: &str,
    publication: &mut safe::Publication<'_>,
    revalidate: impl FnOnce() -> Result<()>,
) -> Result<()> {
    safe::file_exists(path)?;
    let parent = path.parent().context("Ruta de memoria inválida")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(content.as_bytes())?;
    temp.as_file().sync_all()?;
    #[cfg(test)]
    crate::project_files::commit_hook("before-proposal");
    publication.publish(|| {
        revalidate()?;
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

// El destino histórico conserva su identidad; las ramas agregan la ruta al id.
fn scoped_id(work: &str, domain: &str, path: Option<&str>, note: &str) -> String {
    match path {
        None => proposal_id(work, domain, note),
        Some(path) => format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&json!([work, domain, path, note])).unwrap())
        ),
    }
}

fn branch_path<'a>(input: &'a Value, domain: &str) -> Result<Option<&'a str>> {
    input
        .get("path")
        .map(|_| field(input, "path", 4096))
        .transpose()
        .map(|path| path.filter(|p| *p != domain))
}

// El diálogo y la operación comprueban la misma ruta. El primero usa
// el acceso efectivo del chat y la segunda vuelve a consultar la política.
pub(crate) fn validate_branch(
    home: &Path,
    job: &Value,
    domain: &str,
    path: &str,
    project: impl FnOnce() -> Option<String>,
) -> Result<()> {
    let mut parts = path.split('/');
    ensure!(parts.next() == Some(domain), "Ruta ajena al dominio");
    if domain == "software" && parts.next() == Some("proyectos") {
        let id = parts.next().context("Falta seleccionar el proyecto")?;
        ensure!(
            project().as_deref() == Some(id),
            "Proyecto ajeno o sin permiso"
        );
    }
    domains::context(home, job, &json!({"path":path}))?;
    Ok(())
}

fn destination(
    home: &Path,
    job: &Value,
    domain: &str,
    branch: Option<&str>,
    policy: &Value,
    actor: &str,
) -> Result<PathBuf> {
    let folder = domains::memory_folder(home, domain)?;
    let Some(branch) = branch else {
        let brain = folder.join("brain");
        domains::memory_dir(&brain)?;
        return Ok(brain.join("MEMORY.md"));
    };
    validate_branch(home, job, domain, branch, || {
        let root = Path::new(job["root"].as_str()?);
        project_files::project_index(root, policy, actor)
    })?;
    let mut target = folder;
    for part in branch.split('/').skip(1) {
        target.push(part);
        domains::memory_dir(&target)?;
    }
    Ok(target.join("MEMORY.md"))
}

fn memory_snapshot(path: &Path, branch: Option<&str>) -> Result<Option<String>> {
    if branch.is_some() && !safe::file_exists(path)? {
        Ok(None)
    } else {
        Ok(Some(read_private(path, INDEX_LIMIT, branch.is_some())?))
    }
}

fn memory_content(path: &Path, branch: Option<&str>) -> Result<String> {
    Ok(memory_snapshot(path, branch)?.unwrap_or_default())
}

// Solo existe en memoria y nunca se serializa en el historial del trabajo.
#[derive(Debug)]
pub struct Confirmation {
    work: String,
    domain: String,
    destination: PathBuf,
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
            destination,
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
            "Memoria de {domain}, destino {}, trabajo {work}. Propuesta {note:?}",
            destination.display()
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
        "propose" => &["work", "domain", "note", "path"],
        "approve" => &["work", "domain", "id"],
        "read" => &["work", "domain", "path"],
        _ => anyhow::bail!("Usa memory propose, approve o read"),
    };
    let object = input.as_object().context("La entrada debe ser un objeto")?;
    ensure!(
        keys.iter()
            .filter(|k| **k != "path")
            .all(|k| object.contains_key(*k))
            && object.keys().all(|k| keys.contains(&k.as_str())),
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
    let policy = domains::policy(home, domain)?;
    permitted(&policy, permission, actor)?;
    let branch = branch_path(input, domain)?;
    let folder = domains::memory_folder(home, domain)?;
    if sub != "approve" {
        let index = destination(home, job, domain, branch, &policy, actor)?;
        if sub == "read" {
            return Ok(json!({"domain":domain,"content":memory_content(&index, branch)?}));
        }
        // Una propuesta tampoco acepta una memoria existente insegura.
        if branch.is_some() {
            memory_content(&index, branch)?;
        }
    }
    let note = if sub == "propose" {
        Some(field(input, "note", NOTE_LIMIT)?)
    } else {
        None
    };
    let id = if let Some(note) = note {
        scoped_id(work, domain, branch, note)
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
        let index = destination(home, job, domain, branch, &policy, actor)?;
        if branch.is_some() {
            memory_content(&index, branch)?;
        }
        let mut record = json!({"work":work,"domain":domain,"note":note});
        if let Some(branch) = branch {
            record["path"] = json!(branch);
        }
        if safe::file_exists(&path)? {
            let previous: Value =
                serde_json::from_str(&read(&path, RECORD_LIMIT)?).context("Propuesta inválida")?;
            ensure!(previous == record, "La propuesta no coincide");
        } else {
            atomic(
                &path,
                &(serde_json::to_string(&record)? + "\n"),
                publication,
                || {
                    let policy = domains::policy(home, domain)?;
                    permitted(&policy, permission, actor)?;
                    let target = destination(home, job, domain, branch, &policy, actor)?;
                    if branch.is_some() {
                        memory_content(&target, branch)?;
                    }
                    Ok(())
                },
            )?;
        }
        return Ok(json!({"id":id,"status":"pending"}));
    }
    let record: Value =
        serde_json::from_str(&read(&path, RECORD_LIMIT)?).context("Propuesta inválida")?;
    ensure!(
        record
            .as_object()
            .is_some_and(|o| o.len() == if o.contains_key("path") { 4 } else { 3 }
                && o.keys()
                    .all(|k| matches!(k.as_str(), "work" | "domain" | "note" | "path")))
            && record["work"] == work
            && record["domain"] == domain,
        "La propuesta no pertenece al trabajo y dominio"
    );
    let branch = branch_path(&record, domain)?;
    let note = field(&record, "note", NOTE_LIMIT)?;
    ensure!(
        scoped_id(work, domain, branch, note) == id,
        "La propuesta no coincide con su identificador"
    );
    let index = destination(home, job, domain, branch, &policy, actor)?;
    let previous = memory_snapshot(&index, branch)?;
    let mut content = previous.clone().unwrap_or_default();
    // El registro pertenece al trabajo, pero la nota aprobada pertenece a la
    // rama: reproponer desde otro trabajo no la publica por segunda vez.
    let marker_id = if branch.is_some() {
        scoped_id("", domain, branch, note)
    } else {
        id.clone()
    };
    let marker = format!("<!-- fh-memory:{marker_id} -->");
    if !content.lines().any(|line| line == marker) {
        if actor == "cli" && policy["memory"]["confirmCli"] == true {
            match approval {
                None => {
                    return Err(Confirmation {
                        work: work.into(),
                        domain: domain.into(),
                        destination: index.clone(),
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
        atomic(&index, &content, publication, || {
            let current = domains::policy(home, domain)?;
            permitted(&current, permission, actor)?;
            ensure!(
                !(actor == "cli" && current["memory"]["confirmCli"] == true)
                    || approval == Some(true),
                "La política requiere confirmación local"
            );
            let target = destination(home, job, domain, branch, &current, actor)?;
            ensure!(
                memory_snapshot(&target, branch)? == previous,
                "La memoria cambió antes de publicar; vuelve a aprobar la propuesta"
            );
            Ok(())
        })?;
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
    fn reproponer_la_misma_nota_desde_otro_trabajo_no_duplica_la_rama() {
        sandbox(
            "reproponer_la_misma_nota_desde_otro_trabajo_no_duplica_la_rama",
            |h| {
                let mut job = init(h);
                let branch = h.join("domains/software/decisiones");
                safe::dir(&branch, true).unwrap();
                safe::write_once(&branch.join("GUIDE.md"), "Decisiones").unwrap();
                let mut data = input();
                data["path"] = json!("software/decisiones");
                data["note"] = json!("Una decisión para esta rama");
                let mut ids = Vec::new();
                for work in ["FH-TEST", "OTRO"] {
                    job["work"] = json!(work);
                    data["work"] = json!(work);
                    let proposal = command(h, &job, "propose", &data, "codex").unwrap();
                    let approval = json!({"work":work,"domain":"software","id":proposal["id"]});
                    assert_eq!(
                        command(h, &job, "approve", &approval, "cli").unwrap()["status"],
                        "approved"
                    );
                    ids.push(proposal["id"].clone());
                }
                assert_ne!(ids[0], ids[1]);
                let content = read(&branch.join("MEMORY.md"), INDEX_LIMIT).unwrap();
                assert_eq!(
                    content.matches("> Una decisión para esta rama\n").count(),
                    1
                );
            },
        );
    }

    #[test]
    fn revocar_al_publicar_impide_crear_la_memoria_de_rama() {
        sandbox("revocar_al_publicar_impide_crear_la_memoria_de_rama", |h| {
            let job = init(h);
            let branch = h.join("domains/software/decisiones");
            safe::dir(&branch, true).unwrap();
            safe::write_once(&branch.join("GUIDE.md"), "Decisiones").unwrap();
            let proposal = command(h, &job, "propose", &json!({
                "work":"FH-TEST", "domain":"software", "path":"software/decisiones", "note":"Revocable"
            }), "codex").unwrap();
            let mut policy = domains::policy(h, "software").unwrap();
            policy["memory"]["writers"] = json!([]);
            let revoke = || {
                fs::write(h.join("domains/software/policy.json"), policy.to_string())?;
                Ok(())
            };
            let cancel = std::sync::atomic::AtomicBool::new(false);
            let mut publication = safe::Publication::new(&cancel).revalidate(&revoke);
            assert!(apply_checked(
                h,
                &job,
                "approve",
                &json!({
                    "work":"FH-TEST", "domain":"software", "id":proposal["id"]
                }),
                "cli",
                None,
                &mut publication
            )
            .is_err());
            assert!(!publication.applied());
            assert!(!branch.join("MEMORY.md").exists());
        });
    }

    #[test]
    fn una_edicion_externa_antes_de_publicar_aborta_y_conserva_la_edicion() {
        sandbox(
            "una_edicion_externa_antes_de_publicar_aborta_y_conserva_la_edicion",
            |h| {
                let job = init(h);
                let branch = h.join("domains/software/decisiones");
                safe::dir(&branch, true).unwrap();
                safe::write_once(&branch.join("GUIDE.md"), "Decisiones").unwrap();
                // Ausente → vacío y vacío → ausente también son cambios de estado.
                for (before, after) in [
                    (None, Some("")),
                    (Some(""), None),
                    (Some("Anterior"), Some("Edición externa")),
                ] {
                    let target = branch.join("MEMORY.md");
                    if target.exists() {
                        fs::remove_file(&target).unwrap();
                    }
                    if let Some(before) = before {
                        safe::write_once(&target, before).unwrap();
                    }
                    let proposal = command(h, &job, "propose", &json!({
                    "work":"FH-TEST", "domain":"software", "path":"software/decisiones", "note":"No sobrescribir"
                }), "codex").unwrap();
                    let edit = || {
                        if let Some(after) = after {
                            if target.exists() {
                                fs::write(&target, after)?;
                            } else {
                                safe::write_once(&target, after)?;
                            }
                        } else {
                            fs::remove_file(&target)?;
                        }
                        Ok(())
                    };
                    let cancel = std::sync::atomic::AtomicBool::new(false);
                    let mut publication = safe::Publication::new(&cancel).revalidate(&edit);
                    let result = apply_checked(
                        h,
                        &job,
                        "approve",
                        &json!({
                            "work":"FH-TEST", "domain":"software", "id":proposal["id"]
                        }),
                        "cli",
                        None,
                        &mut publication,
                    );
                    assert!(
                        result.is_err(),
                        "Se sobrescribió un cambio externo: {before:?} → {after:?}"
                    );
                    assert!(!publication.applied());
                    assert_eq!(target.exists(), after.is_some());
                    if let Some(after) = after {
                        assert_eq!(read(&target, INDEX_LIMIT).unwrap(), after);
                    }
                    // El rechazo deja la propuesta pendiente: reintentar la aprueba
                    // a partir de la edición nueva, conservándola.
                    assert_eq!(
                        command(
                            h,
                            &job,
                            "approve",
                            &json!({
                                "work":"FH-TEST", "domain":"software", "id":proposal["id"]
                            }),
                            "cli"
                        )
                        .unwrap()["status"],
                        "approved"
                    );
                    let content = read(&target, INDEX_LIMIT).unwrap();
                    assert!(content.starts_with(after.unwrap_or_default()));
                    assert_eq!(content.matches("> No sobrescribir\n").count(), 1);
                }
            },
        );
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
