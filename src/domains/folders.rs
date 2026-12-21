//! Índices de un nivel. Solo una rama elegida se convierte en contexto.
use super::*;
use std::io::Write;

pub(crate) const RULE:&str="Empieza por el índice del dominio relevante. Sigue únicamente las carpetas de la tarea y abre sus recursos según los necesites. Al cambiar de tema vuelve al índice. Consulta el proyecto activo solo si corresponde al pedido. Lee antes de proponer. Guarda cada hecho estable una sola vez en la carpeta más específica que lo comparte (general, dominio, proyecto o tarea). Para la memoria de un dominio usa la misma ruta al leer y al proponer. Evita secretos y datos pasajeros.";
const START: &str = "<!-- fh:index -->";
const END: &str = "<!-- /fh:index -->";
const MAX_DEPTH: usize = 12;

fn topic(name: &str) -> bool {
    identifier(name).is_ok()
        && !matches!(
            name,
            "brain" | "proposals" | "evals" | "skills" | "assets" | "hooks" | "models" | "tools"
        )
}

fn children(dir: &Path) -> Result<Vec<String>> {
    let mut folders = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !topic(&name) || !entry.file_type()?.is_dir() {
            continue;
        }
        let sub = entry.path();
        if ["GUIDE.md", "INDEX.md"]
            .iter()
            .any(|file| sub.join(file).symlink_metadata().is_ok_and(|m| m.is_file()))
        {
            folders.push(name);
        }
    }
    folders.sort();
    Ok(folders)
}

fn editable(dir: &Path) -> Result<(String, String)> {
    let path = dir.join("INDEX.md");
    if !safe::file_exists(&path)? {
        return Ok((String::new(), String::new()));
    }
    ensure!(path.metadata()?.len() <= LIMIT, "Índice demasiado grande");
    let raw = safe::read(&path)?;
    let Some((before, rest)) = raw.split_once(START) else {
        ensure!(!raw.contains(END), "Índice incompleto");
        return Ok((raw, String::new()));
    };
    let (_, after) = rest.split_once(END).context("Falta el cierre del índice")?;
    ensure!(
        !rest.contains(START) && !before.contains(END) && !after.contains(END),
        "Índice duplicado"
    );
    Ok((before.into(), after.into()))
}

fn index(dir: &Path, links: &[String]) -> Result<String> {
    let (mut before, after) = editable(dir)?;
    if !before.is_empty() && !before.ends_with('\n') {
        before.push('\n')
    }
    let body = links.join("\n");
    let output = format!("{before}{START}\n{body}\n{END}{after}");
    ensure!(output.len() <= LIMIT as usize, "Índice demasiado grande");
    Ok(output)
}

fn local_links(dir: &Path, children: &[String]) -> Result<Vec<String>> {
    let mut rows = Vec::new();
    if safe::file_exists(&dir.join("GUIDE.md"))? {
        rows.push("- [Guía](GUIDE.md)".into());
    }
    for id in children {
        let child = dir.join(id);
        if memory_dir(&child).is_err() {
            continue;
        }
        let file = if safe::file_exists(&child.join("INDEX.md")).unwrap_or(false) {
            "INDEX.md"
        } else if safe::file_exists(&child.join("GUIDE.md")).unwrap_or(false) {
            "GUIDE.md"
        } else {
            continue;
        };
        rows.push(format!("- [{id}]({id}/{file})"));
    }
    let assets = dir.join("assets");
    if assets.is_symlink() || !assets.try_exists()? {
        return Ok(rows);
    }
    memory_dir(&assets)?;
    let mut files = Vec::new();
    for entry in fs::read_dir(assets)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        if let Some(name) = name.to_str().filter(|s| {
            !s.starts_with('.') && s.chars().all(|c| c.is_alphanumeric() || " .-_".contains(c))
        }) {
            files.push(format!("- [{name}](assets/{})", name.replace(' ', "%20")));
        }
    }
    files.sort();
    rows.extend(files);
    Ok(rows)
}

fn write(dir: &Path, rows: &[String]) -> Result<()> {
    let file = dir.join("INDEX.md");
    let content = index(dir, rows)?;
    if safe::file_exists(&file)? && safe::read(&file)? == content {
        return Ok(());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(content.as_bytes())?;
    tmp.persist(file)?;
    Ok(())
}

fn walk(dir: &Path, depth: usize) -> Result<usize> {
    ensure!(depth <= MAX_DEPTH, "Demasiados niveles de contexto");
    memory_dir(dir)?;
    let kids = children(dir)?;
    let mut count = 1;
    for id in &kids {
        count += walk(&dir.join(id), depth + 1)?;
    }
    write(dir, &local_links(dir, &kids)?)?;
    Ok(count)
}

pub(crate) fn rebuild(home: &Path) -> Result<Value> {
    let mut count = 0;
    let mut rows = vec![];
    let mut domains = vec![];
    for id in installed(home)? {
        count += walk(&memory_folder(home, &id)?, 1)?;
        domains.push(format!("- [{id}]({id}/INDEX.md)"));
        rows.push(format!("- [{id}](domains/{id}/INDEX.md)"));
    }
    if !domains.is_empty() {
        write(&home.join("domains"), &domains)?;
        rows.insert(0, "- [Dominios](domains/INDEX.md)".into());
        count += 1;
    }
    // La sección general es optativa. Nunca recorrer la memoria privada.
    let general = home.join("general");
    if general.try_exists()? {
        memory_dir(home)?;
        count += walk(&general, 1)?;
        rows.insert(0, "- [General](general/INDEX.md)".into());
    }
    if count > 0 {
        write(home, &rows)?;
        count += 1;
    }
    Ok(json!({"indexes":count}))
}

// En lectura, se reconstruye el bloque automático en memoria. Un archivo
// recién movido no requiere esperar al siguiente repaso semanal.
pub(super) fn branch(root: &Path, parts: &[&str]) -> Result<String> {
    ensure!(parts.len() < MAX_DEPTH, "Ruta demasiado larga");
    let mut current = root.to_owned();
    let mut blocks = vec![];
    for depth in 0..=parts.len() {
        memory_dir(&current)?;
        let guide = current.join("GUIDE.md");
        let has_guide = safe::file_exists(&guide)?;
        let has_index = safe::file_exists(&current.join("INDEX.md"))?;
        ensure!(
            has_guide || depth > 0 && has_index,
            "Falta guía o índice en la ruta"
        );
        let kids = children(&current)?;
        let (start, end) = editable(&current)?;
        if !start.trim().is_empty() {
            blocks.push(start);
        }
        if has_guide {
            blocks.push(text(&guide)?);
        }
        if !end.trim().is_empty() {
            blocks.push(end);
        }
        if let Some(part) = parts.get(depth) {
            ensure!(kids.iter().any(|s| s == part), "Carpeta fuera del índice");
            current.push(part);
        } else {
            let mut links = local_links(&current, &kids)?;
            links.retain(|s| s != "- [Guía](GUIDE.md)");
            if !links.is_empty() {
                blocks.push(links.join("\n"));
            }
        }
    }
    let guide = blocks.join("\n\n");
    ensure!(guide.len() <= LIMIT as usize, "Reduce la ruta de contexto");
    Ok(guide)
}

// Un nombre mencionado en una pregunta no es una selección. El agente
// puede pedir otra rama más tarde mediante su herramienta de guía.
pub(crate) fn focus(home: &Path, scope: &mut Value, prompt: &str) -> Result<()> {
    let token = prompt
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_end_matches(':');
    let Some((domain, _)) = token.split_once('/') else {
        return Ok(());
    };
    if !scope["domains"]
        .as_array()
        .is_some_and(|ds| ds.iter().any(|id| id == domain))
    {
        return Ok(());
    }
    let selected = context(home, scope, &json!({"path":token}))?;
    *scope = selected;
    Ok(())
}
