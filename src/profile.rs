use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::{BufRead, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

use crate::safe::trim;
fn text(v: &Value, label: &str, optional: bool) -> Result<String> {
    let s = v
        .as_str()
        .filter(|s| optional || !trim(s).is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Perfil: {label} debe ser texto{}.",
                if optional { "" } else { " no vacío" }
            )
        })?;
    if s.chars().any(|c| matches!(c as u32, 0..=8 | 11..=31 | 127)) {
        bail!("Perfil: {label} contiene caracteres de control.");
    }
    Ok(trim(s).into())
}
fn strings(v: &Value, label: &str) -> Result<Value> {
    let a = v
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Perfil: {label} debe ser una lista."))?;
    let mut result = Vec::new();
    for v in a {
        let s = Value::String(text(v, label, false)?);
        if !result.contains(&s) {
            result.push(s);
        }
    }
    Ok(Value::Array(result))
}
fn default<'a>(v: &'a Value, key: &str, fallback: &'a Value) -> &'a Value {
    v.get(key).filter(|v| !v.is_null()).unwrap_or(fallback)
}
pub fn normalize(input: &Value) -> Result<Value> {
    if !input.is_object() {
        bail!("Perfil: se esperaba un objeto JSON.");
    }
    let mut r = json!({"name":text(&input["name"],"nombre",false)?,"occupation":text(&input["occupation"],"profesión",false)?,"description":text(&input["description"],"descripción",false)?,"tools":strings(&input["tools"],"herramientas")?,"deliverables":text(&input["deliverables"],"entregables",false)?,"kind":default(input,"kind",&json!("custom")),"obsidian":default(input,"obsidian",&json!("none")),"clients":strings(default(input,"clients",&json!([])),"clientes")?});
    if ![json!("none"), json!("existing"), json!("install")].contains(&r["obsidian"]) {
        bail!("Obsidian: elige none, existing o install.");
    }
    if ![json!("software"), json!("design"), json!("custom")].contains(&r["kind"]) {
        bail!("Perfil: tipo de trabajo inválido.");
    }
    if r["clients"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v != "codex" && v != "claude")
    {
        bail!("Perfil: clientes permitidos: codex, claude.");
    }
    r["steps"] = normalize_steps(&input["steps"])?;
    for (key, label) in [("review", "revisión"), ("preferences", "preferencias")] {
        if let Some(v) = input.get(key) {
            r[key] = json!(text(v, label, true)?);
        }
    }
    if let Some(v) = input.get("brainPath") {
        if v != "" {
            let s = text(v, "ruta del brain", false)?;
            if !Path::new(&s).is_absolute() {
                bail!("Perfil: la ruta del brain debe ser absoluta.");
            }
            r["brainPath"] = json!(s);
        }
    }
    Ok(r)
}
pub fn normalize_steps(steps: &Value) -> Result<Value> {
    let a = steps
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or_else(|| anyhow::anyhow!("Perfil: indica al menos una de tus etapas."))?;
    let mut ids = HashSet::new();
    let valid = regex::Regex::new(r"^[a-z0-9][a-z0-9_-]{0,79}$")?;
    for step in a {
        if !step.is_object() {
            bail!("Perfil: etapa inválida.");
        }
        if let Some(id) = step.get("id") {
            let id = id.as_str().filter(|id| valid.is_match(id)).ok_or_else(|| {
                anyhow::anyhow!("Perfil: identificador de etapa inseguro o repetido.")
            })?;
            if !ids.insert(id.to_string()) {
                bail!("Perfil: identificador de etapa inseguro o repetido.");
            }
        }
    }
    let mut result = Vec::new();
    let separators = regex::Regex::new("[^a-z0-9]+")?;
    for step in a {
        let label = text(&step["label"], "etiqueta de etapa", false)?;
        let id = if let Some(id) = step.get("id") {
            id.as_str().unwrap().to_string()
        } else {
            let folded = label
                .nfd()
                .filter(|c| !is_combining_mark(*c))
                .collect::<String>()
                .to_lowercase();
            let slug = separators.replace_all(&folded, "-");
            let slug = slug.trim_matches('-');
            let base = if slug.is_empty() { "paso" } else { slug };
            let base = &base[..base.len().min(70)];
            let mut id = base.to_string();
            let mut suffix = 2;
            while ids.contains(&id) {
                id = format!("{base}-{suffix}");
                suffix += 1;
            }
            ids.insert(id.clone());
            id
        };
        let mut r = json!({"id":id,"label":label,"tools":strings(default(step,"tools",&json!([])),"herramientas de la etapa")?});
        if let Some(ext) = step.get("extensions") {
            let ext = strings(ext, "extensiones")?;
            if ext.as_array().unwrap().is_empty()
                || ext.as_array().unwrap().iter().any(|v| {
                    !v.as_str()
                        .unwrap()
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                })
            {
                bail!("Extensiones inválidas");
            }
            r["extensions"] = ext;
        }
        result.push(r);
    }
    Ok(json!(result))
}
#[derive(Clone)]
struct Question {
    field: String,
    question: String,
    fallback: String,
}
fn list(s: &str) -> Value {
    json!(s
        .split(',')
        .map(trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>())
}
fn question(draft: &Value, defaults: &Value) -> Option<Question> {
    let simple = [
        ("name", "¿Cómo quieres que te llame?"),
        ("occupation", "¿Cuál es tu profesión o trabajo?"),
        ("description", "¿Qué haces y para quién?"),
        (
            "tools",
            "¿Qué herramientas usas? Separa con comas (vacío: ninguna)",
        ),
        ("deliverables", "¿Qué entregables produces?"),
        ("kind", "¿Tu trabajo es diseño, desarrollo u otro?"),
        (
            "steps",
            "Etapas propuestas: edítalas libremente, separadas con comas",
        ),
    ];
    let joined = |v: &Value| {
        v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default()
    };
    for (field, q) in simple {
        if draft.get(field).is_some() {
            continue;
        }
        let fallback = match field {
            "tools" => joined(&defaults[field]),
            "kind" => defaults[field].as_str().unwrap_or("otro").into(),
            "steps" => {
                if let Some(steps) = defaults["steps"].as_array() {
                    steps
                        .iter()
                        .filter_map(|s| s["label"].as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                } else {
                    match draft["kind"].as_str() {
                        Some("design") => "Explorar, Diseñar, Revisar, Entregar",
                        Some("software") => "Definir, Implementar, Probar, Revisar, Entregar",
                        _ => "Preparar, Realizar, Revisar, Entregar",
                    }
                    .into()
                }
            }
            _ => defaults[field].as_str().unwrap_or("").into(),
        };
        return Some(Question {
            field: field.into(),
            question: q.into(),
            fallback,
        });
    }
    if let Some(steps) = draft["steps"].as_array() {
        for (i, step) in steps.iter().enumerate() {
            if step.get("tools").is_none() {
                return Some(Question {
                    field: format!("steps.{i}.tools"),
                    question: format!(
                        "Herramientas para «{}» (vacío: ninguna)",
                        step["label"].as_str().unwrap_or("")
                    ),
                    fallback: joined(&defaults["steps"][i]["tools"]),
                });
            }
        }
    }
    for (field,q) in [("review","¿Cómo revisas el trabajo y cómo lo entregas?"),("preferences","¿Qué preferencias debemos respetar? (opcional)"),("brainPath","Memoria existente: ruta absoluta para conectar solo lectura (vacío: memoria aparte)"),("obsidian","¿Cómo quieres ver tu memoria? none = solo Markdown, existing = usar Obsidian instalado, install = instalar Obsidian si falta con Flatpak de Flathub y registrar la bóveda"),("clients","¿En qué clientes publicar skills locales? codex, claude (vacío: ninguno)")] { if draft.get(field).is_none() { return Some(Question {field:field.into(),question:q.into(),fallback:if field=="clients" {joined(&defaults[field])} else {defaults[field].as_str().unwrap_or(if field=="obsidian" {"none"} else {""}).into()} }); } }
    None
}
fn answer(draft: &mut Value, q: &Question, raw: &str) -> Result<()> {
    let s = if trim(raw).is_empty() {
        q.fallback.as_str()
    } else {
        trim(raw)
    };
    let value = match q.field.as_str() {
        "tools" => list(s),
        "kind" => json!(match s.to_lowercase().as_str() {
            "diseño" | "diseno" | "design" => "design",
            "desarrollo" | "software" => "software",
            "otro" | "custom" => "custom",
            _ => bail!("Elige diseño, desarrollo u otro."),
        }),
        "steps" => {
            let a = list(s);
            if a.as_array().unwrap().is_empty() {
                bail!("Indica al menos una etapa.");
            }
            json!(a
                .as_array()
                .unwrap()
                .iter()
                .map(|v| json!({"label":v}))
                .collect::<Vec<_>>())
        }
        "review" | "preferences" => json!(text(
            &json!(s),
            if q.field == "review" {
                "revisión"
            } else {
                "preferencias"
            },
            true
        )?),
        "brainPath" => {
            if !s.is_empty() && !Path::new(s).is_absolute() {
                bail!("La ruta del brain debe ser absoluta.");
            }
            json!(s)
        }
        "obsidian" => {
            let s = s.to_lowercase();
            if !["none", "existing", "install"].contains(&s.as_str()) {
                bail!("Obsidian: elige none, existing o install.");
            }
            json!(s)
        }
        "clients" => {
            let a = list(&s.to_lowercase());
            if a.as_array()
                .unwrap()
                .iter()
                .any(|v| v != "codex" && v != "claude")
            {
                bail!("Clientes permitidos: codex, claude.");
            }
            a
        }
        f if f.starts_with("steps.") => list(s),
        _ => json!(text(&json!(s), &q.question, false)?),
    };
    if q.field.starts_with("steps.") {
        let i = q.field.split('.').nth(1).unwrap().parse::<usize>()?;
        draft["steps"][i]["tools"] = value;
    } else {
        draft[&q.field] = value;
    }
    Ok(())
}
pub fn next_question(answers: &Value) -> Result<Value> {
    let a = answers
        .as_array()
        .filter(|a| a.iter().all(Value::is_string))
        .ok_or_else(|| anyhow::anyhow!("answers debe ser una lista de respuestas de texto."))?;
    let mut draft = json!({});
    let mut i = 0;
    while let Some(q) = question(&draft, &json!({})) {
        if i == a.len() {
            return Ok(
                json!({"ready":false,"field":q.field,"question":q.question,"default":q.fallback}),
            );
        }
        answer(&mut draft, &q, a[i].as_str().unwrap())?;
        i += 1;
    }
    if i != a.len() {
        bail!("Hay respuestas de más.");
    }
    Ok(json!({"ready":true,"profile":normalize(&draft)?}))
}
fn save_draft(path: &Path, draft: &Value) -> Result<()> {
    if fs::symlink_metadata(path).is_ok() {
        crate::safe::read(path)?;
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .mode(0o600)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        bail!("Ruta privada insegura");
    }
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    file.set_len(0)?;
    writeln!(file, "{}", serde_json::to_string_pretty(draft)?)?;
    Ok(())
}
pub fn interview(home: &Path) -> Result<Value> {
    interview_io(
        home,
        &mut std::io::stdin().lock(),
        &mut std::io::stdout().lock(),
    )
}
pub fn interview_io(home: &Path, input: &mut impl BufRead, out: &mut impl Write) -> Result<Value> {
    let path = home.join("profile.draft.json");
    let mut draft = if fs::symlink_metadata(&path).is_ok() {
        let d: Value = serde_json::from_str(&crate::safe::read(&path)?)
            .map_err(|e| anyhow::anyhow!("No se pudo leer el borrador del perfil: {e}"))?;
        if !d.is_object() {
            bail!("No se pudo leer el borrador del perfil: Formato de borrador inválido.");
        }
        d
    } else {
        json!({})
    };
    let mut defaults = json!({});
    writeln!(out,"Tu perfil queda en esta máquina. No incluyas claves ni credenciales. Puedes interrumpir y retomar.")?;
    fn ask(
        input: &mut impl BufRead,
        out: &mut impl Write,
        q: &str,
        fallback: &str,
    ) -> Result<String> {
        write!(
            out,
            "{}{}: ",
            q,
            if fallback.is_empty() {
                String::new()
            } else {
                format!(" [{fallback}]")
            }
        )?;
        out.flush()?;
        let mut s = String::new();
        if input.read_line(&mut s)? == 0 {
            bail!("Entrevista interrumpida. Ejecuta setup otra vez para retomarla.");
        }
        Ok(if trim(&s).is_empty() {
            fallback.into()
        } else {
            trim(&s).into()
        })
    }
    loop {
        while let Some(q) = question(&draft, &defaults) {
            loop {
                let s = ask(input, out, &q.question, &q.fallback)?;
                match answer(&mut draft, &q, &s) {
                    Ok(()) => break,
                    Err(e) => writeln!(out, "{e}")?,
                }
            }
            save_draft(&path, &draft)?;
        }
        let profile = normalize(&draft)?;
        writeln!(
            out,
            "\nResumen del perfil:\n{}",
            serde_json::to_string_pretty(&profile)?
        )?;
        loop {
            match ask(
                input,
                out,
                "Confirmar perfil: sí / editar / cancelar",
                "cancelar",
            )?
            .to_lowercase()
            .as_str()
            {
                "sí" | "si" | "s" => return Ok(profile),
                "editar" => {
                    defaults = profile;
                    draft = json!({});
                    save_draft(&path, &draft)?;
                    break;
                }
                "cancelar" | "no" | "n" => {
                    bail!("Perfil sin confirmar. El borrador se conserva para retomarlo.")
                }
                _ => writeln!(out, "Responde sí, editar o cancelar.")?,
            }
        }
    }
}
