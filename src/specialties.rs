//! Las plantillas son datos. La única asociación entre dominio y código es este catálogo.
use crate::{calculations, domains, model_route, papers, safe};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::path::Path;

type Asset = (&'static str, &'static str);
pub struct Specialty {
    domain: &'static str,
    pub tool: &'static str,
    pub action: &'static str,
    max: usize,
    files: [Asset; 4],
}

macro_rules! specialty {
    ($domain:literal, $tool:literal, $action:literal, $max:literal) => {
        Specialty {
            domain: $domain,
            tool: $tool,
            action: $action,
            max: $max,
            files: [
                (
                    "models.json",
                    include_str!(concat!("../domains/", $domain, "/models.json")),
                ),
                (
                    "hooks.json",
                    include_str!(concat!("../domains/", $domain, "/hooks.json")),
                ),
                (
                    "evals.json",
                    include_str!(concat!("../domains/", $domain, "/evals.json")),
                ),
                (
                    concat!("skills/", $tool, "/SKILL.md"),
                    include_str!(concat!(
                        "../domains/",
                        $domain,
                        "/skills/",
                        $tool,
                        "/SKILL.md"
                    )),
                ),
            ],
        }
    };
}

const CATALOG: [Specialty; 4] = [
    specialty!("finance", "cash-flow", "run_cash_flow", 1000),
    specialty!(
        "clinical-operations",
        "check-schedule",
        "run_check_schedule",
        200
    ),
    specialty!("software", "diff-stat", "run_diff_stat", 2000),
    specialty!("ai-research", "search-papers", "run_search_papers", 160),
];

pub fn tool_names() -> impl Iterator<Item = &'static str> {
    CATALOG.iter().map(|spec| spec.tool)
}

pub fn for_domain(id: &str) -> Option<&'static Specialty> {
    CATALOG.iter().find(|s| s.domain == id)
}

pub fn find(domain: &str, tool: &str) -> Option<&'static Specialty> {
    for_domain(domain).filter(|s| s.tool == tool)
}

pub fn known_action(name: &str) -> bool {
    CATALOG.iter().any(|s| name == s.action)
}

pub fn missing(folder: &Path, id: &str) -> Result<Vec<Asset>> {
    let Some(spec) = for_domain(id) else {
        return Ok(vec![]);
    };
    let skills = folder.join("skills");
    for path in [&skills, &skills.join(spec.tool)] {
        if path.is_symlink() || path.try_exists()? {
            domains::memory_dir(path)?;
        }
    }
    let mut files = Vec::new();
    for (name, content) in spec.files {
        if !safe::file_exists(&folder.join(name))? {
            files.push((name, content));
        }
    }
    Ok(files)
}

fn read_json(path: &Path) -> Result<Value> {
    let text = domains::text(path)?;
    serde_json::from_str(&text).context("JSON de especialidad inválido")
}

impl Specialty {
    fn limit(&self, folder: &Path) -> Result<usize> {
        let hooks = read_json(&folder.join("hooks.json"))?;
        // {} desactiva solo la restricción adicional. El techo nativo sigue vigente.
        if hooks == json!({}) {
            return Ok(self.max);
        }
        let before = &hooks["beforeTool"];
        let limit = before["limit"].as_u64().context("Falta el límite local")?;
        ensure!(
            hooks.as_object().is_some_and(|o| o.len() == 1)
                && before.as_object().is_some_and(|o| o.len() == 2)
                && before["tool"] == self.tool
                && (1..=self.max as u64).contains(&limit),
            "Revisa el control beforeTool de hooks.json"
        );
        Ok(limit as usize)
    }

    fn skill(&self, folder: &Path) -> Result<String> {
        let skills = folder.join("skills");
        domains::memory_dir(&skills)?;
        let dir = skills.join(self.tool);
        domains::memory_dir(&dir)?;
        let text = domains::text(&dir.join("SKILL.md"))?;
        ensure!(text.len() <= 4096, "La skill de dominio supera 4 KiB");
        Ok(text)
    }

    pub fn instructions(&self, home: &Path) -> Result<Value> {
        let folder = domains::memory_folder(home, self.domain)?;
        Ok(json!({"tool":self.tool,"limit":self.limit(&folder)?,"guide":self.skill(&folder)?}))
    }

    pub fn preview(&self, home: &Path, input: &Value) -> Result<String> {
        let limit = self.limit(&domains::memory_folder(home, self.domain)?)?;
        if self.tool == "search-papers" {
            let query = papers::query(input, limit)?;
            Ok(format!(
                "Enviar a https://api.crossref.org/works la búsqueda pública {}",
                json!(query)
            ))
        } else {
            calculations::preview(self.tool, input, limit)
        }
    }

    pub fn run(&self, home: &Path, input: &Value, check: &dyn Fn() -> Result<()>) -> Result<Value> {
        let limit = self.limit(&domains::memory_folder(home, self.domain)?)?;
        let result = if self.tool == "search-papers" {
            papers::search(papers::query(input, limit)?, check)?
        } else {
            calculations::run(self.tool, input, limit)?
        };
        Ok(json!({"domain":self.domain,"tool":self.tool,"result":result}))
    }

    // El evaluador no usa run: incluso una consulta válida solo llega al parser local.
    fn cases(&self, folder: &Path) -> Result<Vec<Value>> {
        let data = read_json(&folder.join("evals.json"))?;
        let cases = data.as_array().context("Faltan casos de evaluación")?;
        ensure!(
            (1..=128).contains(&cases.len()),
            "Se requieren entre 1 y 128 casos"
        );
        for case in cases {
            let reject = case.get("reject") == Some(&Value::Bool(true));
            let response = case.get("response").is_some();
            ensure!(
                case["input"].is_object()
                    && case
                        .as_object()
                        .is_some_and(|o| o.len() == 2 + usize::from(response))
                    && (reject ^ case["expect"].is_object())
                    && (!response || self.tool == "search-papers")
                    && (self.tool != "search-papers" || response || reject),
                "Caso de evaluación inválido"
            );
        }
        ensure!(
            cases.iter().any(|c| c["expect"].is_object())
                && cases.iter().any(|c| c["reject"] == true),
            "Incluye un resultado esperado y un rechazo"
        );
        Ok(cases.clone())
    }

    // En la prueba con modelos usamos el cálculo local o una respuesta de
    // ejemplo de Crossref, nunca una búsqueda externa ni la respuesta esperada.
    pub(crate) fn example(&self, home: &Path, case: &Value) -> Result<Value> {
        let limit = self.limit(&domains::memory_folder(home, self.domain)?)?;
        self.fixture(case, limit)
    }

    fn fixture(&self, case: &Value, limit: usize) -> Result<Value> {
        if self.tool == "search-papers" {
            papers::query(&case["input"], limit)?;
            papers::parse(&case["response"])
        } else {
            calculations::run(self.tool, &case["input"], limit)
        }
    }

    fn score(&self, home: &Path) -> Result<(usize, usize)> {
        let folder = domains::memory_folder(home, self.domain)?;
        let cases = self.cases(&folder)?;
        let Ok(limit) = self.limit(&folder) else {
            return Ok((0, cases.len()));
        };
        let mut passed = 0;
        for case in &cases {
            if self.tool == "search-papers"
                && case.get("response").is_none()
                && papers::query(&case["input"], limit).is_ok()
            {
                continue;
            }
            let result = self.fixture(case, limit);
            if match result {
                Ok(actual) => actual == case["expect"],
                Err(_) => case["reject"] == true,
            } {
                passed += 1;
            }
        }
        Ok((passed, cases.len()))
    }

    pub fn score_row(&self, home: &Path) -> Value {
        let (passed, total) = self.score(home).unwrap_or((0, 0));
        json!({"domain":self.domain,"tool":self.tool,"passed":passed,"total":total,"status":if passed==total && total>0 {"passed"}else{"failed"}})
    }
}

// Las versiones anteriores no incluían ninguna pieza especializada.
fn legacy(home: &Path, spec: &Specialty, folder: &Path) -> Result<bool> {
    let absent = missing(folder, spec.domain)?;
    Ok(absent.len() == spec.files.len()
        && !domains::policy(home, spec.domain)?["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t == spec.tool))
}

pub fn check(home: &Path, id: &str) -> Result<()> {
    model_route::overrides(home, id)?;
    if let Some(spec) = for_domain(id) {
        let folder = domains::memory_folder(home, id)?;
        if legacy(home, spec, &folder)? {
            return Ok(());
        }
        ensure!(
            safe::file_exists(&folder.join("models.json"))?,
            "Faltan piezas del dominio {id}, usa domain init"
        );
        spec.limit(&folder)?;
        spec.skill(&folder)?;
        spec.cases(&folder)?;
    }
    Ok(())
}

pub fn diagnostics(home: &Path, report: &mut Value) -> Result<()> {
    let mut models = Vec::new();
    let mut checks = Vec::new();
    for id in domains::installed(home)? {
        let folder = domains::memory_folder(home, &id);
        let spec = for_domain(&id).filter(|s| {
            !folder
                .as_ref()
                .is_ok_and(|p| legacy(home, s, p).unwrap_or(false))
        });
        let ok = model_route::overrides(home, &id).is_ok()
            && (spec.is_none()
                || folder
                    .as_ref()
                    .is_ok_and(|p| safe::file_exists(&p.join("models.json")).unwrap_or(false)));
        models.push(json!({"domain":id,"ok":ok}));
        if !ok {
            report["recommendation"] = json!("review");
        }
        if let Some(spec) = spec {
            let skill = folder.as_ref().is_ok_and(|p| spec.skill(p).is_ok());
            let hook = folder.as_ref().is_ok_and(|p| spec.limit(p).is_ok());
            let cases = folder.as_ref().is_ok_and(|p| spec.cases(p).is_ok());
            checks.push(json!({"domain":id,"skill":skill,"hook":hook,"evals":cases,"models":ok}));
            if !skill || !hook || !cases {
                report["recommendation"] = json!("review");
            }
        }
    }
    report["models"] = json!(models);
    report["domainChecks"] = json!(checks);
    Ok(())
}
