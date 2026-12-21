pub(crate) mod folders;
use crate::{profile, safe};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::os::unix::fs::MetadataExt;
use std::{collections::BTreeSet, fs, path::Path};
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

const FILES: [&str; 4] = ["GUIDE.md", "brain/MEMORY.md", "domain.json", "policy.json"];
const DEFAULT_POLICY: &str = "{\"memory\":{\"readers\":[\"cli\",\"codex\",\"claude\"],\"proposers\":[\"cli\",\"codex\",\"claude\"],\"writers\":[\"cli\"]},\"tools\":[]}\n";
const LIMIT: u64 = 64 * 1024;
macro_rules! template {
    ($id:literal) => {
        (
            $id,
            include_str!(concat!("../domains/", $id, "/domain.json")),
            include_str!(concat!("../domains/", $id, "/GUIDE.md")),
        )
    };
}
const TEMPLATES: &[(&str, &str, &str)] = &[
    template!("ai-research"),
    template!("clinical-operations"),
    template!("finance"),
    template!("software"),
];

pub fn valid_note_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 100
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}
fn identifier(id: &str) -> Result<&str> {
    ensure!(
        id.len() <= 63
            && id.split('-').all(|p| !p.is_empty()
                && p.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())),
        "Identificador de dominio inválido"
    );
    Ok(id)
}
fn words(text: &str) -> Vec<String> {
    text.nfd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .collect::<String>()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}
fn matches(prompt: &[String], keyword: &str) -> bool {
    let phrase = words(keyword);
    !phrase.is_empty() && prompt.windows(phrase.len()).any(|window| window == phrase)
}
fn manifest(id: &str, data: &Value) -> Result<Value> {
    let title = data["title"].as_str().unwrap_or("").trim();
    let keywords = data["keywords"]
        .as_array()
        .context("Faltan palabras clave")?;
    ensure!(
        data["id"] == id
            && !title.is_empty()
            && !keywords.is_empty()
            && keywords.iter().all(|k| k
                .as_str()
                .is_some_and(|s| s.chars().any(char::is_alphanumeric))),
        "Revisa id, title y keywords del dominio {id}"
    );
    let mut result = json!({"id":id,"title":title,"keywords":keywords});
    if let Some(steps) = data.get("steps") {
        result["steps"] = profile::normalize_steps(steps)?;
    }
    Ok(result)
}

pub(crate) fn text(path: &Path) -> Result<String> {
    ensure!(
        safe::file_exists(path)? && path.symlink_metadata()?.len() <= LIMIT,
        "Archivo de dominio ausente o demasiado grande"
    );
    let content = safe::read(path)?;
    ensure!(!content.trim().is_empty(), "Archivo de dominio vacío");
    Ok(content)
}

fn private_folder(path: &Path) -> Result<()> {
    safe::dir(path, false)?;
    let git = path.join(".git");
    ensure!(
        !git.is_symlink() && !git.try_exists()?,
        "Los datos del dominio deben quedar fuera de Git"
    );
    Ok(())
}

// Compartido con memoria: ninguna ruta privada atraviesa enlaces ni Git.
pub(crate) fn memory_folder(home: &Path, id: &str) -> Result<std::path::PathBuf> {
    identifier(id)?;
    safe::dir(home, false)?;
    for ancestor in home.ancestors() {
        let git = ancestor.join(".git");
        ensure!(
            !git.is_symlink() && !git.is_file() && !git.join("HEAD").try_exists()?,
            "La memoria del dominio debe quedar fuera de Git"
        );
    }
    let root = home.join("domains");
    private_folder(&root)?;
    let folder = root.join(id);
    for path in [home, root.as_path(), folder.as_path()] {
        memory_dir(path)?;
    }
    ensure!(
        home.metadata()?.mode() & 0o077 == 0,
        "La raíz de datos requiere permisos privados"
    );
    Ok(folder)
}

pub(crate) fn memory_dir(path: &Path) -> Result<()> {
    private_folder(path)?;
    let meta = path.metadata()?;
    ensure!(
        meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o022 == 0,
        "La carpeta de memoria requiere propietario actual y escritura privada"
    );
    Ok(())
}

/// Política independiente del manifiesto; conserva extensiones futuras.
pub fn policy(home: &Path, id: &str) -> Result<Value> {
    let folder = memory_folder(home, id)?;
    let path = folder.join("policy.json");
    ensure!(safe::file_exists(&path)?, "Falta policy.json del dominio");
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0,
        "La política requiere propietario actual y permisos privados"
    );
    let raw = text(&path)?;
    let policy: Value = serde_json::from_str(&raw).context("Política de dominio inválida")?;
    ensure!(policy.is_object(), "Política de dominio inválida");
    // Una configuración parcialmente malformada tampoco concede permisos.
    let memory = policy["memory"]
        .as_object()
        .context("Falta la política de memoria")?;
    for key in ["readers", "proposers", "writers"] {
        let list = memory
            .get(key)
            .and_then(Value::as_array)
            .context("Falta una lista de permisos de memoria")?;
        let mut seen = BTreeSet::new();
        ensure!(
            list.iter().all(|v| v
                .as_str()
                .is_some_and(|s| matches!(s, "cli" | "codex" | "claude") && seen.insert(s))),
            "Lista de permisos de memoria inválida"
        );
    }
    for key in ["confirmCli", "readGeneral"] {
        if let Some(flag) = memory.get(key) {
            ensure!(flag.is_boolean(), "{key} debe ser booleano");
        }
    }
    let tools = policy["tools"].as_array().context("Falta la lista tools")?;
    let mut seen = BTreeSet::new();
    ensure!(
        tools
            .iter()
            .all(|tool| tool.as_str().is_some_and(|s| !s.trim().is_empty()
                && s.len() <= 128
                && !s.chars().any(char::is_control)
                && seen.insert(s))),
        "Lista tools inválida o repetida"
    );
    if let Some(flag) = policy.get("autonomousTools") {
        ensure!(flag.is_boolean(), "autonomousTools debe ser booleano");
    }
    if let Some(flag) = policy.get("autonomousProject") {
        ensure!(
            id == "software" && flag.is_boolean(),
            "autonomousProject debe ser booleano y de Software"
        );
    }
    if let Some(project) = policy.get("projectTools") {
        let mut distinct = BTreeSet::new();
        ensure!(
            project
                .as_array()
                .is_some_and(|items| items.iter().all(|item| item.as_str().is_some_and(
                    |s| matches!(
                        s,
                        "list-files"
                            | "read-file"
                            | "write-file"
                            | "project-note"
                            | "run-command"
                            | "project-shell"
                    ) && distinct.insert(s)
                ))),
            "Lista projectTools inválida"
        );
    }
    if let Some(notes) = policy.get("projectNotes") {
        ensure!(
            id == "software"
                && notes
                    .as_object()
                    .is_some_and(|map| map.iter().all(|(root, slug)| {
                        let path = Path::new(root);
                        path.is_absolute()
                            && path.parent().is_some()
                            && !path
                                .components()
                                .any(|c| c == std::path::Component::ParentDir)
                            && slug.as_str().is_some_and(valid_note_id)
                    })),
            "Mapa projectNotes inválido"
        );
    }
    Ok(policy)
}

fn spec(folder: &Path, id: &str) -> Result<Value> {
    private_folder(folder.parent().context("Carpeta de dominios inválida")?)?;
    private_folder(folder)?;
    let raw =
        text(&folder.join("domain.json")).with_context(|| format!("Revisa domain.json de {id}"))?;
    manifest(
        id,
        &serde_json::from_str(&raw).with_context(|| format!("JSON inválido en el dominio {id}"))?,
    )
}

pub(crate) fn installed(home: &Path) -> Result<Vec<String>> {
    let root = home.join("domains");
    if !root.is_symlink() && !root.try_exists()? {
        return Ok(Vec::new());
    }
    private_folder(&root)?;
    let mut ids = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        let id = name.to_str().context("Nombre de dominio inválido")?;
        if id.starts_with('.') || entry.file_type()?.is_file() {
            continue;
        }
        ensure!(
            entry.file_type()?.is_dir(),
            "Dominio con enlace o tipo inválido"
        );
        ids.push(identifier(id)?.to_owned());
    }
    ids.sort();
    Ok(ids)
}

fn missing(folder: &Path) -> Result<Vec<&'static str>> {
    for dir in [folder.to_path_buf(), folder.join("brain")] {
        if dir.is_symlink() || dir.try_exists()? {
            private_folder(&dir)?;
        }
    }
    let mut names = Vec::new();
    for name in FILES {
        if !safe::file_exists(&folder.join(name))? {
            names.push(name);
        }
    }
    Ok(names)
}

pub fn check(home: &Path) -> Result<Value> {
    let ids = installed(home)?;
    for id in &ids {
        let folder = home.join("domains").join(id);
        let missing = missing(&folder)?;
        ensure!(
            missing.is_empty(),
            "Faltan archivos en {id}: {}",
            missing.join(", ")
        );
        spec(&folder, id)?;
        policy(home, id)?;
        crate::specialties::check(home, id)?;
        text(&folder.join("GUIDE.md"))?;
    }
    Ok(json!({"installed":ids}))
}

pub fn command(home: &Path, args: &[String], input: &Value) -> Result<Value> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    if args == ["index"] {
        return folders::rebuild(home);
    }
    if sub == "list" && args.len() == 1 {
        return Ok(
            json!({"available":TEMPLATES.iter().map(|t|t.0).collect::<Vec<_>>(),"installed":installed(home)?}),
        );
    }
    ensure!(
        matches!(sub, "init" | "create") && args[1..].iter().all(|a| a == "--plan"),
        "Usa domain list, init o create. Para simular, añade --plan"
    );
    let dry_run = args.len() > 1;
    let id = identifier(input["id"].as_str().unwrap_or(""))?;
    let root = home.join("domains");
    if root.is_symlink() || root.try_exists()? {
        private_folder(&root)?;
    }
    let folder = root.join(id);
    let local_guide;
    let (data, guide) = match (sub, TEMPLATES.iter().find(|t| t.0 == id)) {
        ("init", Some((_, raw, guide))) => (serde_json::from_str(raw)?, *guide),
        ("create", None) => {
            ensure!(
                !folder.try_exists()? && !folder.is_symlink(),
                "Ya existe esa carpeta de dominio"
            );
            (input.clone(), input["guide"].as_str().unwrap_or(""))
        }
        ("init", None) if folder.try_exists()? => {
            let data = spec(&folder, id)?;
            local_guide = text(&folder.join("GUIDE.md"))?;
            (data, local_guide.as_str())
        }
        ("init", None) => bail!("No existe esa plantilla de dominio"),
        _ => bail!("Ya existe una plantilla. Usa fh domain init"),
    };
    let spec_data = manifest(id, &data)?;
    let descriptor = serde_json::to_string_pretty(&spec_data)? + "\n";
    ensure!(
        !guide.trim().is_empty()
            && guide.len() <= LIMIT as usize
            && descriptor.len() <= LIMIT as usize,
        "Guía o manifiesto vacío o de más de 64 KiB"
    );
    let mut files = missing(&folder)?;
    let extras = crate::specialties::missing(&folder, id)?;
    files.extend(extras.iter().map(|(name, _)| *name));
    if !files.contains(&"domain.json") {
        spec(&folder, id)?;
    }
    if !files.contains(&"GUIDE.md") {
        text(&folder.join("GUIDE.md"))?;
    }
    if !dry_run && !files.is_empty() {
        safe::dir(&root, true)?;
        // Una alta solo aparece en el catálogo al tener todos sus archivos.
        let stage = if !folder.try_exists()? {
            Some(tempfile::tempdir_in(&root)?)
        } else {
            None
        };
        let dest = stage.as_ref().map_or(folder.as_path(), |tmp| tmp.path());
        safe::dir(&dest.join("brain"), true)?;
        let memory = format!(
            "# {}\n\n## Conocimiento confirmado\n\n## Fuentes\n",
            spec_data["title"].as_str().unwrap()
        );
        for (name, content) in FILES
            .into_iter()
            .zip([guide, &memory, &descriptor, DEFAULT_POLICY])
        {
            if files.contains(&name) {
                safe::write_once(&dest.join(name), content)?;
            }
        }
        for (name, content) in extras {
            let path = dest.join(name);
            safe::dir(path.parent().unwrap(), true)?;
            safe::write_once(&path, content)?;
        }
        if let Some(tmp) = stage {
            fs::rename(tmp.path(), &folder)?;
        }
    }
    let mut result = json!({"id":id,"folder":folder,"dryRun":dry_run,"files":files});
    if !dry_run && folders::rebuild(home).is_err() {
        result["indexPending"] = json!(true);
    }
    Ok(result)
}

fn selection(list: &Value, allowed: &[String]) -> Result<Vec<String>> {
    let mut seen = BTreeSet::new();
    let mut ids = Vec::new();
    for entry in list.as_array().context("Indica una lista de dominios")? {
        let id = identifier(entry.as_str().unwrap_or(""))?;
        ensure!(
            allowed.iter().any(|s| s == id),
            "Dominio fuera del alcance permitido"
        );
        if seen.insert(id) {
            ids.push(id.to_owned());
        }
    }
    Ok(ids)
}

// Solo los manifiestos participan en la clasificación. Nunca se usa el texto
// del pedido como ruta, instrucción de sistema ni nombre de un nuevo dominio.
pub fn plan(home: &Path, prompt: &str, domains: Option<&Value>, flow: &str) -> Result<Value> {
    let available = installed(home)?;
    let mut candidates = match domains {
        Some(list) => selection(list, &available)?,
        None => available.clone(),
    };
    if flow == "case"
        && available.iter().any(|s| s == "software")
        && !candidates.iter().any(|s| s == "software")
    {
        candidates.push("software".into());
    }
    let tokens = words(prompt);
    let mut selected = Vec::new();
    let mut steps = None;
    for id in candidates {
        let data = spec(&home.join("domains").join(&id), &id)?;
        if domains.is_some()
            || (flow == "case" && id == "software")
            || matches(&tokens, &id)
            || data["keywords"]
                .as_array()
                .unwrap()
                .iter()
                .any(|k| matches(&tokens, k.as_str().unwrap()))
        {
            steps = data.get("steps").cloned();
            selected.push(id);
        }
    }
    if flow == "profile" && selected.len() == 1 {
        if let Some(steps) = steps {
            return Ok(json!({"domains":selected,"flow":"domain","steps":steps}));
        }
    }
    Ok(json!({"domains":selected,"flow":flow}))
}

pub(crate) fn route(
    home: &Path,
    text: &str,
    selection: Option<&Value>,
    is_repo: bool,
) -> Result<Value> {
    let mut scope = plan(home, text, selection, "profile")?;
    if selection.is_none()
        && scope["domains"] == json!([])
        && is_repo
        && policy(home, "software").is_ok_and(|p| p["autonomousProject"] == true)
    {
        scope["domains"] = json!(["software"]);
    }
    Ok(scope["domains"].take())
}

pub(crate) fn guide_text(scope: &Value) -> String {
    scope["guides"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| g["guide"].as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub fn context(home: &Path, job: &Value, input: &Value) -> Result<Value> {
    ensure!(
        input.as_object().is_some_and(|o| o
            .keys()
            .all(|k| matches!(k.as_str(), "work" | "domains" | "resource" | "path")))
            && input.get("resource").is_none_or(|v| v == "guide"),
        "El contexto solo permite guías"
    );
    let assigned: Vec<String> = job
        .get("domains")
        .map(|d| serde_json::from_value(d.clone()))
        .transpose()?
        .unwrap_or_default();
    let ids = match input.get("domains") {
        Some(list) => selection(list, &assigned)?,
        None => assigned,
    };
    let mut parts = vec![];
    let ids = if let Some(path) = input.get("path") {
        let mut path = path.as_str().context("Ruta inválida")?.split('/');
        let domain = path.next().context("Falta dominio")?;
        parts.extend(path);
        selection(&json!([domain]), &ids)?
    } else {
        ids
    };
    let mut guides = Vec::new();
    for id in &ids {
        let folder = home.join("domains").join(identifier(id)?);
        let data = spec(&folder, id)?;
        guides
            .push(json!({"id":id,"title":data["title"],"guide":folders::branch(&folder,&parts)?}));
    }
    Ok(json!({"work":job["work"],"domains":ids,"guides":guides}))
}
