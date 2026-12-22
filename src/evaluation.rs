//! Evaluación de solo lectura. Las ventanas UTC son [inicio, fin); nunca se
//! copian evidencias, errores, entradas ni identificadores de trabajo al informe.
use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

type Key = (String, String, String); // dominio, acción, paso

// Solo identificadores de catálogo, nunca texto libre ni rutas.
fn label(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[derive(Clone)]
struct Attempt {
    date: DateTime<Utc>,
    ok: bool,
    advice: Option<String>,
}

#[derive(Default)]
struct Group {
    attempts: usize,
    failures: usize,
    failed_works: BTreeSet<String>,
    first: BTreeMap<String, Attempt>,
    advice: BTreeSet<String>,
}

impl Group {
    fn add(&mut self, work: &str, attempt: Attempt) {
        self.attempts += 1;
        if let Some(name) = &attempt.advice {
            self.advice.insert(name.clone());
        }
        if !attempt.ok {
            self.failures += 1;
            self.failed_works.insert(work.to_owned());
        }
        // La fecha decide el primer intento. Ante empates se prefiere el fallo;
        // el desempate de advice hace el resultado independiente del orden de entrada.
        let rank = |a: &Attempt| (a.date, a.ok, a.advice.clone());
        match self.first.get(work) {
            Some(first) if rank(first) <= rank(&attempt) => {}
            _ => {
                self.first.insert(work.to_owned(), attempt);
            }
        }
    }
    fn rate(&self) -> Option<f64> {
        rate(
            self.first.values().filter(|a| a.ok).count(),
            self.first.len(),
        )
    }
    fn row(&self, key: &Key) -> Value {
        json!({"domain":key.0,"action":key.1,"step":key.2,
            "attempts":self.attempts,"failures":self.failures,
            "works":self.first.len(),"failedWorks":self.failed_works.len(),
            "firstPassRate":self.rate(),
            "recommendation":if self.failed_works.len() >= 2 {"review"} else {"observe"}})
    }
}

fn rate(successes: usize, total: usize) -> Option<f64> {
    (total > 0).then(|| successes as f64 / total as f64)
}

// Dominios como conjunto: un evento multidominio aporta tiempo una sola vez.
type TimingKey = (String, String, String, Vec<String>);
#[derive(Default)]
struct Timing {
    samples: u64,
    total: u64,
    max: u64,
    repetitions: u64,
    repeated: u64,
}

type FirstTiming = (DateTime<Utc>, bool, Option<String>, u64);
#[derive(Default)]
struct Timings {
    // Cada fila pública agrupa también los identificadores desconocidos,
    // pero las repeticiones se calculan con los identificadores originales.
    rows: BTreeMap<TimingKey, Timing>,
    first: BTreeMap<(String, TimingKey), FirstTiming>,
}
impl Timings {
    fn rows(self) -> Vec<Value> {
        let mut rows: Vec<_> = self.rows.into_iter().collect();
        rows.sort_by_key(|(_, row)| std::cmp::Reverse(row.total));
        rows.into_iter()
            .map(|(key, row)| {
                json!({
                    "client":key.0,"action":key.1,"step":key.2,"domains":key.3,
                    "samples":row.samples,"totalMs":row.total,"maxMs":row.max,
                    "repetitions":row.repetitions,"repeatedMs":row.repeated
                })
            })
            .collect()
    }
}

fn groups(
    events: &[Value],
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    mut timings: Option<&mut Timings>,
) -> (BTreeMap<Key, Group>, usize) {
    let mut result: BTreeMap<Key, Group> = BTreeMap::new();
    let mut ignored = 0;
    for event in events {
        let date = event["date"]
            .as_str()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&Utc));
        let Some(date) = date else {
            ignored += 1;
            continue;
        };
        if date < start || date >= end {
            continue;
        }
        let work = event["work"].as_str().filter(|s| !s.is_empty());
        let action = event["action"]
            .as_str()
            .filter(|s| label(s))
            .map(|s| match s {
                "create" | "start" | "complete" | "artifact" | "decision" | "reopen" | "test"
                | "workspace" | "sync" | "block" | "domains" | "run" | "run_count_bytes"
                | "session_mcp" | "attachment_read" | "acp_prompt" | "acp_model" | "acp_tool"
                | "acp_permission" | "list_files" | "general_read" | "project_note"
                | "read_file" | "write_file" | "run_command" | "project_shell"
                | "permission_restore" | "permission_remove" | "memory" | "memory_read"
                | "memory_propose" | "memory_approve" => s,
                name if crate::specialties::known_action(name) => name,
                _ => "unknown",
            });
        let step = event["step"].as_str().filter(|s| label(s));
        let ok = match event["result"].as_str() {
            Some("ok") => true,
            Some("failed" | "blocked") => false,
            _ => {
                ignored += 1;
                continue;
            }
        };
        let (Some(work), Some(action), Some(step)) = (work, action, step) else {
            ignored += 1;
            continue;
        };
        let mut domains = BTreeSet::new();
        if let Some(domain) = event["domain"].as_str().filter(|s| label(s)) {
            domains.insert(domain);
        }
        if let Some(values) = event["domains"].as_array() {
            domains.extend(values.iter().filter_map(Value::as_str).filter(|s| label(s)));
        }
        if domains.is_empty()
            && event["domain"].is_null()
            && (event["domains"].is_null() || event["domains"] == json!([]))
        {
            domains.insert("_general");
        }
        if domains.is_empty() {
            ignored += 1;
            continue;
        }
        // Una recomendación ilegible no pertenece al grupo sin recomendación.
        let advice = if event["advice"].is_null() {
            None
        } else {
            Some(
                event["advice"]
                    .as_str()
                    .filter(|s| label(s))
                    .unwrap_or("unavailable")
                    .to_owned(),
            )
        };
        let client = match event["client"].as_str() {
            Some("codex") => "codex",
            Some("claude") => "claude",
            Some("foreman") => "foreman",
            _ => "other",
        };
        if let (Some(timing), Some(ms)) = (timings.as_deref_mut(), event["durationMs"].as_u64()) {
            let raw = (
                event["client"].as_str().unwrap_or_default().to_owned(),
                event["action"].as_str().unwrap_or_default().to_owned(),
                step.to_owned(),
                domains.iter().map(|d| (*d).to_owned()).collect(),
            );
            let public = |id: &str| {
                if id == work {
                    "unknown".to_owned()
                } else {
                    id.to_owned()
                }
            };
            let key = (
                client.to_owned(),
                action.to_owned(),
                public(step),
                domains.iter().map(|d| public(d)).collect(),
            );
            let row = timing.rows.entry(key).or_default();
            row.samples += 1;
            row.total = row.total.saturating_add(ms);
            row.max = row.max.max(ms);
            // Mismo desempate que en calidad. Si llega antes el segundo
            // intento, sumar su duración solo cuando se conoce el primero.
            let mut current = (date, ok, advice.clone(), ms);
            timing
                .first
                .entry((work.to_owned(), raw))
                .and_modify(|first| {
                    if current < *first {
                        std::mem::swap(first, &mut current);
                    }
                    row.repetitions += 1;
                    row.repeated = row.repeated.saturating_add(current.3);
                })
                .or_insert(current);
        }
        for domain in domains {
            result
                .entry((domain.to_owned(), action.to_owned(), step.to_owned()))
                .or_default()
                .add(
                    work,
                    Attempt {
                        date,
                        ok,
                        advice: advice.clone(),
                    },
                );
        }
    }
    (result, ignored)
}

fn cohort(works: &BTreeMap<String, bool>) -> Value {
    let successes = works.values().filter(|ok| **ok).count();
    json!({"works":works.len(),"successes":successes,"firstPassRate":rate(successes, works.len())})
}

fn impact(groups: &BTreeMap<Key, Group>, name: &str) -> Value {
    let mut with = BTreeMap::new();
    let mut without = BTreeMap::new();
    for group in groups.values() {
        if !group.advice.contains(name) {
            continue;
        }
        for (work, attempt) in &group.first {
            let target = match attempt.advice.as_deref() {
                Some(advice) if advice == name => &mut with,
                None => &mut without,
                _ => continue,
            };
            // Un trabajo cuenta una vez; todos sus primeros intentos relevantes
            // deben aprobar. Cohortes mixtas se excluyen de ambas muestras.
            target
                .entry(work.clone())
                .and_modify(|ok| *ok &= attempt.ok)
                .or_insert(attempt.ok);
        }
    }
    let mixed: Vec<_> = with
        .keys()
        .filter(|w| without.contains_key(*w))
        .cloned()
        .collect();
    for work in mixed {
        with.remove(&work);
        without.remove(&work);
    }
    let with = cohort(&with);
    let without = cohort(&without);
    let difference = with["firstPassRate"]
        .as_f64()
        .zip(without["firstPassRate"].as_f64())
        .map(|(a, b)| a - b);
    json!({"withAdvice":with,"withoutAdvice":without,"difference":difference,
        "basis":"first-attempt-per-work","causal":false})
}

// No se interpreta YAML ni se ejecuta contenido. Solo se comprueba el sobre
// mínimo generado por skills::create, con lecturas acotadas y sin seguir enlaces.
fn structure(path: &Path, name: &str) -> &'static str {
    if crate::safe::dir(path, false).is_err() {
        return "unsafe";
    }
    let file = path.join("SKILL.md");
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&file)
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return "missing",
        Err(_) => return "unsafe",
    };
    match file.metadata() {
        Ok(meta) if meta.is_file() && meta.nlink() == 1 && meta.len() <= 262_144 => {}
        _ => return "unsafe",
    }
    let mut content = String::new();
    if (&mut file)
        .take(262_145)
        .read_to_string(&mut content)
        .is_err()
    {
        return "invalid";
    }
    if content.len() > 262_144 {
        return "invalid";
    }
    let mut lines = content.lines();
    if lines.next() != Some("---") {
        return "invalid";
    }
    let mut found_name = false;
    let mut description = false;
    let mut closed = false;
    for line in lines.by_ref() {
        if line == "---" {
            closed = true;
            break;
        }
        if let Some(value) = line.strip_prefix("name:") {
            if found_name || value.trim().trim_matches(['\'', '"']) != name {
                return "invalid";
            }
            found_name = true;
        }
        if let Some(value) = line.strip_prefix("description:") {
            if description {
                return "invalid";
            }
            description = !value.trim().trim_matches(['\'', '"']).is_empty();
        }
    }
    if found_name && description && closed && lines.any(|line| !line.trim().is_empty()) {
        "valid"
    } else {
        "invalid"
    }
}

fn local_skills(home: &Path) -> (BTreeMap<String, &'static str>, bool) {
    let mut result = BTreeMap::new();
    if crate::safe::dir(home, false).is_err() {
        return (result, true);
    }
    let root = home.join("skills");
    match fs::symlink_metadata(&root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (result, false),
        _ => {}
    }
    if crate::safe::dir(&root, false).is_err() {
        return (result, true);
    }
    let entries = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(_) => return (result, true),
    };
    let mut incomplete = false;
    for entry in entries {
        let Ok(entry) = entry else {
            incomplete = true;
            continue;
        };
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|s| label(s)) else {
            incomplete = true;
            continue;
        };
        result.insert(name.to_owned(), structure(&entry.path(), name));
    }
    (result, incomplete)
}

/// Informe observacional de los últimos siete días y los siete anteriores.
/// No autoriza herramientas, no escribe propuestas ni modifica skills.
pub fn report(home: &Path, events: &[Value], tools: &[Value]) -> Result<Value> {
    report_at(home, events, tools, Utc::now())
}

fn report_at(home: &Path, events: &[Value], tools: &[Value], end: DateTime<Utc>) -> Result<Value> {
    let start = end - Duration::days(7);
    let previous_start = start - Duration::days(7);
    let mut timing = Timings::default();
    let (current, ignored) = groups(events, start, end, Some(&mut timing));
    let (previous, _) = groups(events, previous_start, start, None);
    let workflows: Vec<_> = current.iter().map(|(key, group)| group.row(key)).collect();
    let previous_rows: Vec<_> = previous.iter().map(|(key, group)| group.row(key)).collect();
    let keys: BTreeSet<_> = current.keys().chain(previous.keys()).collect();
    let comparison: Vec<_> = keys
        .into_iter()
        .map(|key| {
            let now = current.get(key).and_then(Group::rate);
            let before = previous.get(key).and_then(Group::rate);
            let delta = now.zip(before).map(|(a, b)| a - b);
            json!({"domain":key.0,"action":key.1,"step":key.2,
            "currentFirstPassRate":now,"previousFirstPassRate":before,"difference":delta,
            "regression":delta.map(|d| d < 0.0)})
        })
        .collect();
    let (mut local, incomplete) = local_skills(home);
    for group in current.values().chain(previous.values()) {
        for name in &group.advice {
            local.entry(name.clone()).or_insert("missing");
        }
    }
    let skills: Vec<_> = local.into_iter().map(|(name, status)| {
        let effect = impact(&current, &name);
        let review = status != "valid" || effect["difference"].as_f64().is_some_and(|d| d < 0.0);
        json!({"name":name,"structure":status,"impact":effect,
            "previousImpact":impact(&previous,&name),"recommendation":if review {"review"} else {"observe"}})
    }).collect();
    let mut tool_rows = Vec::new();
    let mut invalid_tools = 0;
    for tool in tools {
        let domain = tool["domain"].as_str().filter(|s| label(s));
        let name = tool["tool"].as_str().filter(|s| label(s));
        let passed = tool["passed"].as_u64();
        let total = tool["total"].as_u64();
        let status = tool["status"].as_str().filter(|s| label(s));
        match (domain, name, passed, total, status) {
            (Some(domain), Some(name), Some(passed), Some(total), Some(status))
                if passed <= total =>
            {
                tool_rows.push(json!({"domain":domain,"tool":name,"passed":passed,"total":total,"status":status}));
            }
            _ => invalid_tools += 1,
        }
    }
    tool_rows.sort_by_key(Value::to_string);
    let proposals: Vec<_> = workflows
        .iter()
        .filter(|row| row["recommendation"] == "review")
        .map(|row| {
            json!({"domain":row["domain"],"action":row["action"],"step":row["step"],
            "failedWorks":row["failedWorks"],"recommendation":"review"})
        })
        .collect();
    let review = incomplete
        || invalid_tools > 0
        || ignored > 0
        || !proposals.is_empty()
        || skills.iter().any(|s| s["recommendation"] == "review")
        || tool_rows.iter().any(|t| {
            t["passed"].as_u64() < t["total"].as_u64()
                || !matches!(t["status"].as_str(), Some("passed" | "ok" | "skipped"))
        });
    Ok(
        json!({"period":{"start":start.to_rfc3339(),"end":end.to_rfc3339()},
        "timing":timing.rows(),"workflows":workflows,"tools":tool_rows,"skills":skills,"proposals":proposals,
        "previous":{"period":{"start":previous_start.to_rfc3339(),"end":start.to_rfc3339()},"workflows":previous_rows},
        "comparison":comparison,
        "diagnostics":{"ignoredEvents":ignored,"invalidTools":invalid_tools,"skillsIncomplete":incomplete},
        "recommendation":if review {"review"} else {"observe"}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-20T20:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }
    fn event(work: &str, result: &str, days: i64) -> Value {
        json!({"date":(now()-Duration::days(days)).to_rfc3339(),"work":work,
            "domain":"software","action":"test","step":"verify","result":result})
    }
    fn evaluate(events: &[Value]) -> Value {
        let root = tempfile::tempdir().unwrap();
        report_at(root.path(), events, &[], now()).unwrap()
    }
    fn skill(home: &Path, name: &str) {
        let folder = home.join("skills").join(name);
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("SKILL.md"),
            format!(
                "---\nname: {name}\ndescription: Guía local\n---\n\n1. Verifica la evidencia.\n"
            ),
        )
        .unwrap();
    }

    // Modelo de restricciones: observaciones = trabajos distintos, revisión
    // exactamente desde dos trabajos con fallo; tasa acotada y denominador por
    // trabajo. No hay función objetivo. Tabla: 0/1 fallos -> observar, >=2 -> revisar.
    fn restricciones(
        row: &Value,
        works: usize,
        failures: usize,
        first_successes: usize,
    ) -> Vec<&'static str> {
        let mut errors = vec![];
        if row["works"] != works {
            errors.push("Cada trabajo cuenta una vez");
        }
        if row["failedWorks"] != failures {
            errors.push("Los reintentos no multiplican trabajos fallidos");
        }
        if row["recommendation"] != if failures >= 2 { "review" } else { "observe" } {
            errors.push("Revisar exige dos trabajos fallidos");
        }
        if !row["firstPassRate"].as_f64().is_some_and(|r| {
            (0.0..=1.0).contains(&r) && (r * works as f64 - first_successes as f64).abs() < 1e-10
        }) {
            errors.push("La tasa mide el primer intento por trabajo");
        }
        errors
    }

    #[test]
    fn modelo_revisar_exige_dos_trabajos_y_tasa_por_primer_intento() {
        let manual =
            json!({"works":3,"failedWorks":2,"firstPassRate":1.0/3.0,"recommendation":"review"});
        if restricciones(&manual, 3, 2, 1) != Vec::<&str>::new() {
            panic!("Modelo inválido: solución factible rechazada");
        }
        let mut invalid = manual.clone();
        invalid["recommendation"] = json!("observe");
        if restricciones(&invalid, 3, 2, 1) != vec!["Revisar exige dos trabajos fallidos"] {
            panic!("Modelo inválido: no detecta revisión omitida");
        }
    }

    #[test]
    fn fallos_repetidos_en_un_trabajo_no_proponen_revision() {
        let report = evaluate(&[
            event("A", "blocked", 3),
            event("A", "failed", 2),
            event("A", "ok", 1),
        ]);
        assert_eq!(
            restricciones(&report["workflows"][0], 1, 1, 0),
            Vec::<&str>::new()
        );
        assert_eq!(report["workflows"][0]["attempts"], 3);
        assert_eq!(report["workflows"][0]["failures"], 2);
        assert_eq!(report["proposals"], json!([]));
    }

    #[test]
    fn dos_trabajos_fallidos_proponen_revision_y_el_exito_posterior_no_reescribe_el_primero() {
        let events = vec![
            event("A", "failed", 3),
            event("A", "ok", 1),
            event("B", "blocked", 2),
            event("C", "ok", 1),
        ];
        let report = evaluate(&events);
        assert_eq!(
            restricciones(&report["workflows"][0], 3, 2, 1),
            Vec::<&str>::new()
        );
        assert_eq!(report["proposals"][0]["recommendation"], "review");
        let mut reversed = events;
        reversed.reverse();
        assert_eq!(report, evaluate(&reversed));
    }

    #[test]
    fn los_fallos_no_se_mezclan_entre_dominios_acciones_o_pasos() {
        let mut events = vec![];
        for field in ["domain", "action", "step"] {
            let mut a = event("A", "failed", 1);
            a[field] = json!("other");
            events.push(a);
        }
        events.push(event("B", "failed", 1));
        let report = evaluate(&events);
        assert_eq!(report["workflows"].as_array().unwrap().len(), 4);
        assert!(report["workflows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["recommendation"] == "observe"));
    }

    #[test]
    fn periodos_separados_incluyen_inicio_excluyen_fin_y_muestran_regresion() {
        let mut prior_start = event("old", "ok", 14);
        prior_start["date"] =
            json!((now() - Duration::days(14) - Duration::milliseconds(1)).to_rfc3339());
        let report = evaluate(&[
            prior_start,
            event("A", "ok", 14),
            event("B", "ok", 8),
            event("A", "failed", 7),
            event("B", "ok", 1),
            event("future", "failed", -1),
            event("at-end", "failed", 0),
        ]);
        assert_eq!(report["previous"]["workflows"][0]["works"], 2);
        assert_eq!(report["previous"]["workflows"][0]["firstPassRate"], 1.0);
        assert_eq!(report["workflows"][0]["works"], 2);
        assert_eq!(report["workflows"][0]["firstPassRate"], 0.5);
        assert_eq!(report["comparison"][0]["difference"], -0.5);
        assert_eq!(report["comparison"][0]["regression"], true);
        let empty = evaluate(&[]);
        assert_eq!(empty["workflows"], json!([]));
        assert_eq!(empty["comparison"], json!([]));
    }

    #[test]
    fn advice_compara_cohortes_del_mismo_paso_sin_afirmar_causalidad() {
        let root = tempfile::tempdir().unwrap();
        skill(root.path(), "check-evidence");
        let mut with = event("A", "ok", 1);
        with["advice"] = json!("check-evidence");
        let without = event("B", "failed", 2);
        let mut retry = event("B", "ok", 1);
        retry["advice"] = json!("check-evidence");
        let report = report_at(root.path(), &[with.clone(), without, retry], &[], now()).unwrap();
        let impact = &report["skills"][0]["impact"];
        assert_eq!(
            impact["withAdvice"],
            json!({"works":1,"successes":1,"firstPassRate":1.0})
        );
        assert_eq!(
            impact["withoutAdvice"],
            json!({"works":1,"successes":0,"firstPassRate":0.0})
        );
        assert_eq!(impact["difference"], 1.0);
        assert_eq!(impact["causal"], false);
        let no_sample = report_at(root.path(), &[with], &[], now()).unwrap();
        assert!(no_sample["skills"][0]["impact"]["withoutAdvice"]["firstPassRate"].is_null());
        assert!(no_sample["skills"][0]["impact"]["difference"].is_null());
    }

    #[test]
    fn skills_se_inspeccionan_sin_seguir_enlaces_ejecutar_o_borrar() {
        let root = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        skill(root.path(), "valid");
        skill(root.path(), "broken");
        let dangerous = "---\nname: broken\ndescription: Guía\n---\n$(touch SHOULD_NOT_EXIST)\n";
        fs::write(root.path().join("skills/broken/SKILL.md"), dangerous).unwrap();
        symlink(external.path(), root.path().join("skills/linked")).unwrap();
        fs::create_dir(root.path().join("skills/file-link")).unwrap();
        symlink(
            external.path().join("absent"),
            root.path().join("skills/file-link/SKILL.md"),
        )
        .unwrap();
        fs::create_dir(root.path().join("skills/missing")).unwrap();
        let report = report_at(root.path(), &[], &[], now()).unwrap();
        let skills = report["skills"].as_array().unwrap();
        assert_eq!(
            skills.iter().find(|s| s["name"] == "linked").unwrap()["structure"],
            "unsafe"
        );
        assert_eq!(
            skills.iter().find(|s| s["name"] == "file-link").unwrap()["structure"],
            "unsafe"
        );
        assert_eq!(
            skills.iter().find(|s| s["name"] == "missing").unwrap()["structure"],
            "missing"
        );
        assert_eq!(
            skills.iter().find(|s| s["name"] == "valid").unwrap()["structure"],
            "valid"
        );
        assert_eq!(
            fs::read_to_string(root.path().join("skills/broken/SKILL.md")).unwrap(),
            dangerous
        );
        assert!(!root.path().join("SHOULD_NOT_EXIST").exists());
        assert!(external.path().read_dir().unwrap().next().is_none());
        let alias = root.path().join("alias");
        symlink(root.path().join("skills"), &alias).unwrap();
        assert_eq!(
            report_at(&alias, &[], &[], now()).unwrap()["diagnostics"]["skillsIncomplete"],
            true
        );
    }

    #[test]
    fn errores_y_resultados_de_herramientas_no_filtran_datos_privados() {
        let root = tempfile::tempdir().unwrap();
        let mut failure = event("PRIVATE-WORK-99", "failed", 1);
        failure["reason"] = json!("credentials.json policy.json PRIVATE-NOTE");
        failure["prompt"] = json!("PRIVATE-PROMPT");
        let tools = vec![
            json!({"domain":"software","tool":"checker","passed":0,"total":1,"status":"failed","stderr":"PRIVATE-ERROR","input":"PRIVATE-INPUT"}),
        ];
        let report = report_at(
            root.path(),
            &[failure, json!({"reason":"PRIVATE-NOTE"})],
            &tools,
            now(),
        )
        .unwrap();
        assert_eq!(
            report["tools"],
            json!([{"domain":"software","tool":"checker","passed":0,"total":1,"status":"failed"}])
        );
        assert_eq!(report["recommendation"], "review");
        let text = report.to_string();
        for private in [
            "PRIVATE",
            "credentials.json",
            "policy.json",
            &root.path().to_string_lossy(),
        ] {
            assert!(!text.contains(private));
        }
    }

    #[test]
    fn fixtures_con_semilla_fija_respetan_reintentos_orden_y_aislamiento() {
        let mut seed = 0x20_f020_u64;
        for _ in 0..256 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let works = (seed % 13 + 1) as usize;
            let failed = ((seed >> 8) as usize) % (works + 1);
            let mut events = Vec::new();
            for i in 0..works {
                let work = format!("W-{i}");
                let result = if i < failed { "blocked" } else { "ok" };
                events.push(event(&work, result, 3));
                for _ in 0..(seed % 7) {
                    events.push(event(&work, result, 2));
                }
                events.push(event(&work, "ok", 1));
            }
            let report = evaluate(&events);
            assert_eq!(
                restricciones(&report["workflows"][0], works, failed, works - failed),
                Vec::<&str>::new()
            );
            events.rotate_left(works);
            assert_eq!(report, evaluate(&events));
        }
    }
    // Modelo: muestras válidas conservadas, suma saturada, máximo y repeticiones
    // posteriores al primer evento por cliente/encargo/acción/paso. Sin objetivo.
    fn restricciones_timing(rows: &Value, samples: u64, total: u64) -> Vec<&'static str> {
        let Some(rows) = rows.as_array() else {
            return vec!["Faltan tiempos"];
        };
        let mut errors = vec![];
        if rows
            .iter()
            .map(|r| r["samples"].as_u64().unwrap())
            .sum::<u64>()
            != samples
        {
            errors.push("Cada muestra cuenta una vez");
        }
        if rows.iter().fold(0u64, |s, r| {
            s.saturating_add(r["totalMs"].as_u64().unwrap())
        }) != total
        {
            errors.push("Se conserva el tiempo total");
        }
        if rows
            .windows(2)
            .any(|r| r[0]["totalMs"].as_u64() < r[1]["totalMs"].as_u64())
        {
            errors.push("Los cuellos se ordenan por tiempo");
        }
        errors
    }

    #[test]
    fn modelo_timing_conserva_muestras_y_tiempo() {
        let manual = json!([{"samples":2,"totalMs":17},{"samples":1,"totalMs":3}]);
        if restricciones_timing(&manual, 3, 20) != Vec::<&str>::new() {
            panic!("Modelo inválido: rechaza suma manual");
        }
        if restricciones_timing(&manual, 4, 20) != vec!["Cada muestra cuenta una vez"] {
            panic!("Modelo inválido: acepta muestra duplicada");
        }
    }

    #[test]
    fn timing_semanal_separa_cli_y_no_duplica_multidominio() {
        let mut events = vec![];
        for (client, days, ms) in [("codex", 3, 7), ("codex", 1, 11), ("claude", 2, 5)] {
            let mut e = event("PRIVATE-WORK", "ok", days);
            e["client"] = json!(client);
            e["durationMs"] = json!(ms);
            e["domains"] = json!(["software", "operations", "software"]);
            events.push(e);
        }
        let result = evaluate(&events);
        let rows = &result["timing"];
        assert_eq!(restricciones_timing(rows, 3, 23), Vec::<&str>::new());
        assert_eq!(rows[0]["client"], "codex");
        assert_eq!(rows[0]["maxMs"], 11);
        assert_eq!(rows[0]["repetitions"], 1);
        assert_eq!(rows[0]["repeatedMs"], 11);
        assert_eq!(rows[1]["repetitions"], 0);
        assert!(!rows.to_string().contains("PRIVATE"));
        events.reverse();
        assert_eq!(rows, &evaluate(&events)["timing"]);
    }

    #[test]
    fn timing_solo_repite_el_mismo_flujo_medido_y_desempata_como_calidad() {
        let mut first = event("A", "failed", 2);
        first["durationMs"] = json!(900);
        let mut last = event("A", "ok", 2);
        last["durationMs"] = json!(100);
        let mut other = last.clone();
        other["domain"] = json!("finance");
        let rows = evaluate(&[last, first, other, event("A", "ok", 3)])["timing"].clone();
        assert_eq!(rows[0]["repeatedMs"], 100);
        assert_eq!(rows[1]["repeatedMs"], 0);
    }

    #[test]
    fn timing_anonimiza_sin_mezclar_acciones_clientes_ni_divulgar_el_encargo() {
        let mut events = vec![];
        for (client, action) in [
            ("privado-uno", "externo-uno"),
            ("privado-dos", "externo-uno"),
            ("privado-dos", "externo-dos"),
        ] {
            let mut e = event("PRIVATE-WORK-99", "ok", 1);
            e["client"] = json!(client);
            e["action"] = json!(action);
            e["step"] = e["work"].clone();
            e["domains"] = json!(["PRIVATE-WORK-99"]);
            e["durationMs"] = json!(10);
            events.push(e);
        }
        let rows = evaluate(&events)["timing"].clone();
        assert_eq!(rows[0]["repeatedMs"], 0);
        assert_eq!(rows[0]["totalMs"], 30);
        for private in ["PRIVATE", "privado", "externo"] {
            assert!(!rows.to_string().contains(private));
        }
    }

    #[test]
    fn timing_filtra_periodo_datos_invalidos_y_satura_sin_fugas() {
        let mut events = vec![];
        for (days, duration) in [
            (7, json!(u64::MAX)),
            (1, json!(1)),
            (0, json!(999)),
            (8, json!(999)),
            (2, Value::Null),
            (2, json!(-1)),
            (2, json!(1.5)),
            (2, json!("secret")),
        ] {
            let mut e = event("PRIVATE-ID", "ok", days);
            e["client"] = json!("PRIVATE-CLIENT");
            e["durationMs"] = duration;
            events.push(e);
        }
        let mut invalid = event("PRIVATE-ID", "ok", 1);
        invalid["durationMs"] = json!(999);
        invalid["action"] = json!("/secret/path");
        events.push(invalid);
        let rows = evaluate(&events)["timing"].clone();
        assert_eq!(restricciones_timing(&rows, 2, u64::MAX), Vec::<&str>::new());
        assert_eq!(rows[0]["client"], "other");
        assert_eq!(rows[0]["maxMs"], u64::MAX);
        assert_eq!(rows[0]["repetitions"], 1);
        assert_eq!(rows[0]["repeatedMs"], 1);
        assert!(!rows.to_string().contains("PRIVATE"));
        assert_eq!(evaluate(&[event("A", "ok", 1)])["timing"], json!([]));
    }
}
