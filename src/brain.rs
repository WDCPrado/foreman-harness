use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, Metadata, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
};
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};
const SECTIONS: [(&str, &str, &str); 5] = [
    (
        "contextos",
        "Contextos",
        "Situaciones y ámbitos que ayudan a entender el trabajo.",
    ),
    (
        "proyectos",
        "Proyectos",
        "Objetivos, estado y referencias de cada proyecto.",
    ),
    (
        "decisiones",
        "Decisiones",
        "Decisiones tomadas y motivos que las sostienen.",
    ),
    (
        "tecnicas",
        "Técnicas",
        "Procedimientos y aprendizajes que conviene reutilizar.",
    ),
    (
        "forma-de-trabajo",
        "Forma de trabajo",
        "Acuerdos y preferencias para colaborar.",
    ),
];
const MAX_BYTES: u64 = 1024 * 1024;
const MAX_ENTRIES: usize = 2000;
// ECMAScript trim/\s includes BOM and excludes NEXT LINE (U+0085).
use crate::safe::trim;

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            _ => out.push(part.as_os_str()),
        }
    }
    out
}
fn stat(path: &Path, directory: bool) -> Result<Option<Metadata>> {
    let m = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if m.file_type().is_symlink() {
        bail!("Enlace simbólico inseguro: {}", path.display());
    }
    if m.uid() != unsafe { libc::getuid() } {
        bail!("Ruta de otro usuario: {}", path.display());
    }
    if if directory {
        !m.is_dir()
    } else {
        !m.is_file() || m.nlink() != 1
    } {
        bail!("Ruta insegura o enlace duro: {}", path.display());
    }
    if directory && fs::symlink_metadata(path.join(".git")).is_ok() {
        bail!("El brain local debe estar fuera de Git");
    }
    Ok(Some(m))
}
fn root_path(dir: &Path, create: bool) -> Result<PathBuf> {
    if !dir.is_absolute() {
        bail!("El brain requiere una ruta absoluta");
    }
    let root = normalize(dir);
    if root == Path::new("/") || root.components().any(|p| p.as_os_str() == ".git") {
        bail!("El brain requiere una carpeta local dedicada fuera de Git");
    }
    let mut ancestors = root.ancestors().collect::<Vec<_>>();
    ancestors.reverse();
    for current in ancestors {
        match fs::symlink_metadata(current) {
            Ok(m) => {
                if m.file_type().is_symlink() {
                    bail!("Enlace simbólico inseguro: {}", current.display());
                }
                if !m.is_dir() {
                    bail!("La ruta no es una carpeta: {}", current.display());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let git = current.join(".git");
        if let Ok(m) = fs::symlink_metadata(&git) {
            if current == root || !m.is_dir() || fs::symlink_metadata(git.join("HEAD")).is_ok() {
                bail!("El brain local debe estar fuera de Git");
            }
        }
    }
    if create {
        stat(&root, true)?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&root)?;
    }
    if stat(&root, true)?.is_none() {
        bail!("No existe la carpeta del brain");
    }
    Ok(root)
}
fn same_file(a: &Metadata, b: &Metadata) -> bool {
    b.is_file() && b.nlink() == 1 && a.ino() == b.ino() && a.dev() == b.dev()
}
fn read_note(path: &Path) -> Result<Option<String>> {
    let Some(before) = stat(path, false)? else {
        return Ok(None);
    };
    if before.len() > MAX_BYTES {
        bail!("La nota supera el límite de lectura: {}", path.display());
    }
    let mut fd = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let actual = fd.metadata()?;
    if !same_file(&before, &actual) || actual.len() > MAX_BYTES {
        bail!("La nota cambió o es insegura: {}", path.display());
    }
    let mut bytes = Vec::new();
    fd.read_to_end(&mut bytes)?;
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}
fn create_file(path: &Path, content: &str) -> Result<Metadata> {
    let mut fd = OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600)
        .open(path)?;
    fd.write_all(content.as_bytes())?;
    Ok(fd.metadata()?)
}
fn append(path: &Path, text: &str) -> Result<()> {
    let before =
        stat(path, false)?.ok_or_else(|| anyhow::anyhow!("Falta el índice: {}", path.display()))?;
    let mut fd = OpenOptions::new()
        .append(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let actual = fd.metadata()?;
    if !same_file(&before, &actual) {
        bail!("El índice cambió o es inseguro: {}", path.display());
    }
    if actual.len() + text.len() as u64 > MAX_BYTES {
        bail!("El índice supera el límite de escritura");
    }
    fd.write_all(text.as_bytes())?;
    Ok(())
}
fn wiki_targets(content: &str) -> Vec<String> {
    // Fence matching mirrors the original: exact opener, at column zero, closed by the same prefix.
    let lines: Vec<&str> = content.split_inclusive('\n').collect();
    let mut prose = String::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let marker = line.chars().next().filter(|c| *c == '`' || *c == '~');
        let count = marker.map_or(0, |c| line.chars().take_while(|x| *x == c).count());
        if count >= 3 && line.ends_with('\n') {
            let fence = marker.unwrap().to_string().repeat(count);
            if let Some(end) = ((i + 1)..lines.len()).find(|j| lines[*j].starts_with(&fence)) {
                i = end + 1;
                continue;
            }
        }
        prose.push_str(line);
        i += 1;
    }
    let inline = regex::Regex::new(r"`[^`\n]*`").unwrap();
    let prose = inline.replace_all(&prose, "");
    regex::Regex::new(r"\[\[([^\]\n]+)\]\]")
        .unwrap()
        .captures_iter(&prose)
        .filter_map(|c| {
            let s = c[1]
                .split('|')
                .next()
                .unwrap()
                .split('#')
                .next()
                .unwrap()
                .trim_matches(crate::safe::space)
                .to_string();
            if s.is_empty() {
                None
            } else {
                Some(s)
            }
        })
        .collect()
}
pub fn init(dir: &Path, apply: bool) -> Result<Value> {
    let root = root_path(dir, apply)?;
    let index = root.join("MEMORY.md");
    let previous = read_note(&index)?;
    let links = wiki_targets(previous.as_deref().unwrap_or(""));
    let mut missing = Vec::new();
    for (section, _, _) in SECTIONS {
        stat(&root.join(section), true)?;
        let subindex = read_note(&root.join(section).join("README.md"))?;
        let target = format!("{section}/README");
        if !links.contains(&target) && !links.contains(&format!("{target}.md")) {
            missing.push(format!("- [[{target}]]"));
        }
        if !apply && subindex.is_none() {
            missing.push(format!("{section}/README.md"));
        }
    }
    if !apply {
        return Ok(json!({"missing":missing}));
    }
    if previous.is_none() {
        create_file(&index,"# Memoria local\n\nÍndice de notas locales. Guarda información útil para retomar el trabajo.\n")?;
    }
    for (section, title, description) in SECTIONS {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root.join(section))?;
        let subindex = root.join(section).join("README.md");
        if read_note(&subindex)?.is_none() {
            create_file(
                &subindex,
                &format!("# {title}\n\n{description}\n\n## Notas\n"),
            )?;
        }
    }
    if !missing.is_empty() {
        append(
            &index,
            &format!("\n## Índices locales\n\n{}\n", missing.join("\n")),
        )?;
    }
    Ok(json!({"index":index}))
}
struct Walker<'a> {
    root: &'a Path,
    issues: Vec<String>,
    notes: Vec<(String, String)>,
    entries: usize,
    exceeded: bool,
    total: u64,
}
impl Walker<'_> {
    fn walk(&mut self, folder: &Path, depth: usize) -> Result<()> {
        if depth > 12 {
            self.issues.push(format!(
                "Se alcanzó el límite de profundidad: {}",
                folder.strip_prefix(self.root)?.display()
            ));
            return Ok(());
        }
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            self.entries += 1;
            if self.entries > MAX_ENTRIES {
                if !self.exceeded {
                    self.issues
                        .push(format!("Se alcanzó el límite de {MAX_ENTRIES} entradas"));
                }
                self.exceeded = true;
                return Ok(());
            }
            let path = entry.path();
            let name = path.strip_prefix(self.root)?.to_string_lossy().into_owned();
            if entry.file_name() == ".git" {
                self.issues
                    .push(format!("Carpeta Git no permitida: {name}"));
                continue;
            }
            let result = (|| -> Result<()> {
                let kind = entry.file_type()?;
                if kind.is_dir() {
                    stat(&path, true)?;
                    self.walk(&path, depth + 1)?;
                } else if kind.is_symlink() {
                    self.issues
                        .push(format!("Enlace simbólico inseguro: {name}"));
                } else if entry.file_name().to_string_lossy().ends_with(".md") {
                    let size = stat(&path, false)?
                        .ok_or_else(|| anyhow::anyhow!("La nota desapareció: {name}"))?
                        .len();
                    if self.total + size > 8 * MAX_BYTES {
                        self.issues
                            .push("Se alcanzó el límite total de lectura de 8 MiB".into());
                        self.exceeded = true;
                        return Ok(());
                    }
                    self.total += size;
                    let content = read_note(&path)?
                        .ok_or_else(|| anyhow::anyhow!("La nota desapareció: {name}"))?;
                    self.notes.push((name.clone(), content));
                }
                Ok(())
            })();
            if let Err(e) = result {
                self.issues.push(e.to_string());
            }
            if self.exceeded {
                return Ok(());
            }
        }
        Ok(())
    }
}
pub fn check(dir: &Path) -> Result<Value> {
    let root = match root_path(dir, false) {
        Ok(root) => root,
        Err(e) => return Ok(json!({"ok":false,"issues":[e.to_string()]})),
    };
    let mut walker = Walker {
        root: &root,
        issues: vec![],
        notes: vec![],
        entries: 0,
        exceeded: false,
        total: 0,
    };
    if let Err(e) = walker.walk(&root, 0) {
        walker.issues.push(e.to_string());
    }
    let notes = &walker.notes;
    let mut issues = walker.issues;
    let names: HashSet<&str> = notes.iter().map(|(n, _)| n.as_str()).collect();
    for index in std::iter::once("MEMORY.md".to_string())
        .chain(SECTIONS.iter().map(|(s, _, _)| format!("{s}/README.md")))
    {
        if !names.contains(index.as_str()) {
            issues.push(format!("Falta el índice: {index}"));
        }
    }
    let mut edges: HashMap<&str, Vec<String>> = HashMap::new();
    for (name, content) in notes {
        let mut targets = Vec::new();
        for link in wiki_targets(content) {
            if link.contains(['\\', '\0'])
                || Path::new(&link).is_absolute()
                || link.split('/').any(|s| s == ".git")
            {
                issues.push(format!("Enlace inseguro en {name}: {link}"));
                continue;
            }
            let file = if link.ends_with(".md") {
                link.clone()
            } else {
                format!("{link}.md")
            };
            let root_candidate = normalize(&root.join(&file));
            let local_candidate =
                normalize(&root.join(Path::new(name).parent().unwrap()).join(&file));
            let inside = |p: &Path| p != root && p.starts_with(&root);
            if !inside(&root_candidate) && !inside(&local_candidate) {
                issues.push(format!("Enlace fuera del brain en {name}: {link}"));
                continue;
            }
            let relative = |p: &Path| {
                p.strip_prefix(&root)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default()
            };
            let root_name = relative(&root_candidate);
            let local_name = relative(&local_candidate);
            let matches = if names.contains(root_name.as_str()) {
                vec![root_name]
            } else if names.contains(local_name.as_str()) {
                vec![local_name]
            } else if !link.contains('/') {
                notes
                    .iter()
                    .filter(|(n, _)| Path::new(n).file_name() == Some(std::ffi::OsStr::new(&file)))
                    .map(|(n, _)| n.clone())
                    .collect()
            } else {
                vec![]
            };
            if matches.len() == 1 {
                targets.push(matches[0].clone());
            } else {
                issues.push(format!(
                    "Enlace {} en {name}: {link}",
                    if matches.is_empty() {
                        "faltante"
                    } else {
                        "ambiguo"
                    }
                ));
            }
        }
        edges.insert(name, targets);
    }
    let mut reachable = HashSet::new();
    let mut pending = vec!["MEMORY.md".to_string()];
    while let Some(name) = pending.pop() {
        if !reachable.insert(name.clone()) {
            continue;
        }
        if let Some(targets) = edges.get(name.as_str()) {
            pending.extend(targets.iter().cloned());
        }
    }
    for (name, _) in notes {
        if !reachable.contains(name) {
            issues.push(format!("Nota huérfana: {name}"));
        }
    }
    Ok(json!({"ok":issues.is_empty(),"issues":issues}))
}
pub fn remember(dir: &Path, input: &Value) -> Result<Value> {
    let note = input["note"]
        .as_str()
        .filter(|s| !trim(s).is_empty())
        .ok_or_else(|| anyhow::anyhow!("La nota debe ser texto no vacío"))?;
    if note.len() as u64 > MAX_BYTES / 2 {
        bail!("La nota supera el límite de escritura");
    }
    let section = input.get("section");
    if section.is_some_and(|s| !SECTIONS.iter().any(|(name, _, _)| s == name)) {
        bail!("Sección de memoria desconocida");
    }
    let title = input.get("title");
    if let Some(title) = title {
        if title.as_str().is_none_or(|s| {
            trim(s).is_empty()
                || s.encode_utf16().count() > 160
                || s.chars()
                    .any(|c| c <= '\x1f' || c == '\x7f' || "/\\[]{}<>:|?*".contains(c))
                || s.starts_with('.')
                || s.ends_with('.')
        }) {
            bail!("El título no es seguro");
        }
    }
    let root = root_path(dir, false)?;
    let index = root.join("MEMORY.md");
    read_note(&index)?;
    let date = crate::safe::now();
    if section.is_none() && title.is_none() {
        let text = regex::Regex::new(r"[\t\n\x0b\x0c\r \u{00a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]+")?
            .replace_all(trim(note), " ")
            .into_owned();
        append(&index, &format!("\n- {date} {text}\n"))?;
        return Ok(json!({"saved":true,"index":index}));
    }
    let destination = section.and_then(Value::as_str).unwrap_or("contextos");
    stat(&root.join(destination), true)?;
    let subindex = root.join(destination).join("README.md");
    if read_note(&subindex)?.is_none() {
        bail!("Inicializa los índices locales antes de guardar una nota con sección");
    }
    let heading = title.and_then(Value::as_str).map(trim).unwrap_or("Nota");
    let decomposed = heading
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .collect::<String>()
        .to_lowercase();
    let slug = regex::Regex::new("[^a-z0-9]+")?
        .replace_all(&decomposed, "-")
        .trim_matches('-')
        .chars()
        .take(80)
        .collect::<String>();
    let slug = if slug.is_empty() { "nota" } else { &slug };
    let prefix = format!("{}-{slug}", &date[..10]);
    for suffix in 1..=MAX_ENTRIES {
        let filename = format!(
            "{prefix}{}.md",
            if suffix == 1 {
                String::new()
            } else {
                format!("-{suffix}")
            }
        );
        let file = root.join(destination).join(&filename);
        let link = format!(
            "\n- [[{destination}/{}]]\n",
            filename.trim_end_matches(".md")
        );
        if stat(&subindex, false)?.unwrap().len() + link.len() as u64 > MAX_BYTES {
            bail!("El índice supera el límite de escritura");
        }
        let content = format!(
            "---\ntitle: {}\ndate: {date}\nsection: {destination}\n---\n\n# {heading}\n\n{}\n",
            serde_json::to_string(heading)?,
            trim(note)
        );
        let created = match create_file(&file, &content) {
            Ok(m) => m,
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::AlreadyExists)
                    && suffix < MAX_ENTRIES =>
            {
                continue
            }
            Err(e) => return Err(e),
        };
        if let Err(e) = append(&subindex, &link) {
            if let Ok(current) = fs::symlink_metadata(&file) {
                if current.ino() == created.ino()
                    && current.dev() == created.dev()
                    && current.ctime() == created.ctime()
                    && current.ctime_nsec() == created.ctime_nsec()
                {
                    let _ = fs::remove_file(&file);
                }
            }
            return Err(e);
        }
        return Ok(json!({"saved":true,"index":index,"file":file}));
    }
    unreachable!()
}
