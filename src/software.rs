use anyhow::{bail, ensure, Context, Result};
use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    env, fs,
    io::{self, Read, Seek},
    os::unix::fs::MetadataExt,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
use wait_timeout::ChildExt;

pub fn stages(code: &str) -> Result<Value> {
    ensure!(
        code.len() == 1 && "ABCDEFG".contains(code),
        "Elige un caso entre A y G"
    );
    let definitions = [
        ("G", "research", "Investigación", ""),
        ("ABCDEF", "workspace", "Rama y entorno local", "Git"),
        ("CF", "contract", "Contrato", ""),
        ("BCF", "red", "Pruebas que reproducen el caso", "Node"),
        ("ABCDEF", "implement", "Implementación", ""),
        ("BCF", "tests", "Pruebas de lo cambiado", "Node"),
        ("ABCDEF", "review", "Revisión independiente", ""),
        ("ABCDEF", "pr", "Seguimiento del PR", "GitHub"),
    ];
    Ok(Value::Array(definitions.iter().filter(|s|s.0.contains(code)).map(|(_,id,label,tool)|{
        json!({"id":id,"label":label,"tools":if tool.is_empty(){vec![]}else{vec![tool]}})
    }).collect()))
}

fn filled(v: &Value) -> bool {
    v.as_str().is_some_and(|s| !s.trim().is_empty())
}

pub fn verify_receipt(project: &Value, work: &str, state: &str, card: &Value) -> Result<()> {
    ensure!(
        filled(&project["team"])
            && filled(&project["project"])
            && card["id"] == work
            && card["status"] == state
            && card["team"] == project["team"]
            && card["project"] == project["project"],
        "La lectura de Linear no coincide con la tarjeta, proyecto, equipo o estado esperado"
    );
    Ok(())
}

pub fn linear_plan(project: &Value, input: &Value) -> Result<Value> {
    ensure!(
        filled(&project["team"]) && filled(&project["project"]),
        "Faltan equipo y proyecto en linear.json"
    );
    if input["action"] == "start" {
        let work = input["work"].as_str().unwrap_or("");
        let state = input["card"]["status"].as_str().unwrap_or("");
        ensure!(
            Regex::new(r"^[A-Z][A-Z0-9]*-\d+$")?.is_match(work)
                && matches!(state, "Todo" | "Backlog"),
            "Relee la tarjeta pendiente antes de iniciar"
        );
        verify_receipt(project, work, state, &input["card"])?;
        return Ok(json!({"id":work,"state":"In Progress"}));
    }
    let criteria = input["criteria"].as_array().context("Faltan criterios")?;
    ensure!(
        input["action"] == "create"
            && (2..=5).contains(&criteria.len())
            && ["title", "description", "type"]
                .iter()
                .all(|&k| filled(&input[k]))
            && criteria.iter().all(filled),
        "Se requiere título, descripción, tipo y entre 2 y 5 criterios"
    );
    let mut description = format!(
        "{}\n\n## Listo cuando\n",
        input["description"].as_str().unwrap()
    );
    for c in criteria {
        description.push_str(&format!("\n- [ ] {}", c.as_str().unwrap()));
    }
    Ok(
        json!({"team":project["team"],"project":project["project"],"title":input["title"],"assignee":"me","state":"Todo","labels":["Claude Code",input["type"]],"description":description}),
    )
}

// Sin intérprete de comandos. La salida no entra en la bitácora.
fn run(cwd: &Path, program: &str, args: &[&str]) -> Result<(i32, String)> {
    let mut out = tempfile::tempfile()?;
    let mut child = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .env_remove("NODE_TEST_CONTEXT")
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("No se pudo ejecutar {program}"))?;
    let Some(status) = child.wait_timeout(Duration::from_secs(120))? else {
        let _ = child.kill();
        child.wait()?;
        bail!("{program} superó el tiempo máximo")
    };
    ensure!(
        out.metadata()?.len() <= 16 * 1024 * 1024,
        "Salida demasiado larga de {program}"
    );
    out.rewind()?;
    let mut text = String::new();
    out.read_to_string(&mut text)?;
    Ok((status.code().context("Proceso interrumpido")?, text))
}

pub fn test_run(cwd: &Path, files: &Value) -> Result<Value> {
    let files = files
        .as_array()
        .filter(|v| !v.is_empty())
        .context("Indica los archivos de prueba")?;
    let root = cwd.canonicalize()?;
    let suffix = Regex::new(r"\.test\.[cm]?[jt]s$")?;
    let mut paths = Vec::new();
    for f in files {
        let path = root
            .join(f.as_str().context("Ruta de prueba inválida")?)
            .canonicalize()?;
        ensure!(
            path.starts_with(&root)
                && path.is_file()
                && suffix.is_match(path.to_str().unwrap_or("")),
            "Prueba fuera del proyecto o sin sufijo .test"
        );
        paths.push(path.to_str().unwrap().to_owned());
    }
    // El código del proyecto puede imprimir cualquier texto en stdout.
    // El informe del ejecutor se escribe por un canal independiente.
    let report = tempfile::NamedTempFile::new()?;
    let dest = format!("--test-reporter-destination={}", report.path().display());
    let mut args = vec![
        "--test",
        "--test-isolation=none",
        "--test-reporter=tap",
        &dest,
    ];
    args.extend(paths.iter().map(String::as_str));
    let (status, _) = run(cwd, "node", &args)?;
    ensure!(
        report.as_file().metadata()?.len() <= 16 * 1024 * 1024,
        "Informe de pruebas demasiado extenso"
    );
    let tap = crate::safe::read(report.path())?;
    parse_test_report(status, &tap, &paths)
}

fn parse_test_report(status: i32, tap: &str, paths: &[String]) -> Result<Value> {
    let error="Resultado no concluyente. Comprueba el arranque, las omisiones y los errores de las pruebas";
    let count = |field: &str| -> Result<usize> {
        let prefix = format!("# {field} ");
        tap.lines()
            .rev()
            .find_map(|line| line.strip_prefix(&prefix))
            .and_then(|s| s.parse().ok())
            .context(error)
    };
    let passed = count("pass")?;
    let failed = count("fail")?;
    // Dentro de un bloque TAP, los valores multilínea de error tienen una
    // sangría mayor que las claves. Solo cuenta el código del diagnóstico.
    let mut assertions = 0;
    let mut failed_test = None;
    let mut level = None;
    for line in tap.lines() {
        let content = line.trim_start_matches(' ');
        let indent = line.len() - content.len();
        if let Some(depth) = level {
            if indent == depth && content == "..." {
                level = None;
            }
            if indent == depth && content == "code: 'ERR_ASSERTION'" {
                assertions += 1;
            }
        } else if content.starts_with("not ok ") {
            failed_test = Some(indent + 2);
        } else if failed_test.take() == Some(indent) && content == "---" {
            level = Some(indent);
        }
    }
    let empty = tap
        .lines()
        .filter_map(|l| l.strip_prefix("# Subtest: "))
        .any(|name| paths.iter().any(|p| p == name));
    ensure!(
        !empty
            && passed + failed > 0
            && count("cancelled")? + count("skipped")? + count("todo")? == 0
            && ((failed == 0 && status == 0)
                || (failed > 0 && status == 1 && assertions == failed)),
        "{error}"
    );
    Ok(json!({"passed":passed,"failed":failed,"exitCode":status,"paths":paths}))
}

fn git(cwd: &Path, args: &[&str]) -> Result<String> {
    let (status, stdout) = run(cwd, "git", args)?;
    ensure!(status == 0, "Falló git {}", args[0]);
    Ok(stdout.trim_end().to_owned())
}

pub fn workspace(work: &str, base: &str) -> Result<Value> {
    let root = git(&env::current_dir()?, &["rev-parse", "--show-toplevel"])?;
    let cwd = Path::new(&root);
    let branch = git(cwd, &["branch", "--show-current"])?;
    ensure!(
        branch.ends_with(&format!("/{}", work.to_lowercase())),
        "La rama debe llevar el ID del trabajo"
    );
    ensure!(
        Regex::new(r"^[a-zA-Z0-9][a-zA-Z0-9._/-]*$")?.is_match(base),
        "Base inválida"
    );
    let origin = git(cwd, &["merge-base", "HEAD", &format!("origin/{base}")])?;
    let mut repo = json!({"cwd":cwd,"branch":branch,"base":base,"origin":origin});
    let remote = git(cwd, &["remote", "get-url", "origin"]).unwrap_or_default();
    if let Some(c) =
        Regex::new(r"github\.com[:/]([\w.-]+/[\w.-]+?)(?:\.git)?/?$")?.captures(&remote)
    {
        repo["slug"] = json!(&c[1]);
    }
    Ok(repo)
}

fn field<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .with_context(|| format!("Falta {key} en el trabajo"))
}

pub fn snapshot(job: &Value) -> Result<String> {
    let repo = &job["repo"];
    let cwd = Path::new(field(repo, "cwd")?);
    let origin = field(repo, "origin")?;
    ensure!(
        git(cwd, &["branch", "--show-current"])? == field(repo, "branch")?,
        "Cambió la rama del trabajo"
    );
    let mut hash = Sha256::new();
    hash.update(origin);
    let changed = git(
        cwd,
        &[
            "diff",
            "--no-ext-diff",
            "--no-renames",
            "--name-only",
            "-z",
            origin,
            "--",
        ],
    )?;
    let untracked = git(cwd, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    let files: BTreeSet<_> = changed
        .split('\0')
        .chain(untracked.split('\0'))
        .filter(|name| !name.is_empty())
        .collect();
    for name in files {
        let path = cwd.join(name);
        let meta = match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                hash.update(json!([name, null]).to_string());
                continue;
            }
            other => other?,
        };
        hash.update(json!([name, meta.mode()]).to_string());
        let mut file_hash = Sha256::new();
        if meta.is_file() {
            io::copy(&mut fs::File::open(path)?, &mut file_hash)?;
        } else if meta.is_symlink() {
            file_hash.update(fs::read_link(path)?.as_os_str().as_encoded_bytes());
        } else {
            bail!("Revisa los archivos del trabajo");
        }
        hash.update(file_hash.finalize());
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn pr(job: &Value, follow: bool) -> Result<Value> {
    let repo = &job["repo"];
    let root = env::current_dir()?;
    let mut cwd = Path::new(field(repo, "cwd")?);
    let branch = field(repo, "branch")?;
    let mut args = vec!["pr", "view", branch];
    if follow {
        if let Some(slug) = repo["slug"].as_str() {
            cwd = &root;
            args.extend(["-R", slug]);
        } else {
            ensure!(
                cwd.exists(),
                "Sin repositorio conocido ni carpeta del trabajo"
            );
        }
    } else {
        ensure!(
            git(cwd, &["status", "--porcelain"])?.is_empty(),
            "Hay cambios locales pendientes"
        );
    }
    args.extend(["--json","number,state,body,baseRefName,headRefName,headRefOid,isDraft,isCrossRepository,statusCheckRollup"]);
    let (status, stdout) = run(cwd, "gh", &args)?;
    ensure!(status == 0, "No se pudo consultar el PR con gh");
    let data: Value = serde_json::from_str(&stdout)?;
    let closes = Regex::new(&format!(
        r"(?i)\bCloses\s+{}\b",
        regex::escape(field(job, "work")?)
    ))?;
    ensure!(
        data["baseRefName"] == repo["base"]
            && data["headRefName"] == branch
            && data["isCrossRepository"] == false
            && closes.is_match(data["body"].as_str().unwrap_or("")),
        "Revisa la base, rama, fork y Closes del PR"
    );
    let mut result =
        json!({"number":data["number"],"state":data["state"],"commit":field(&data,"headRefOid")?});
    if !follow {
        ensure!(
            data["headRefOid"] == git(cwd, &["rev-parse", "HEAD"])?,
            "Revisa el commit del PR"
        );
        result["draft"] = data["isDraft"].clone();
        result["checks"] = json!(data["statusCheckRollup"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| c["conclusion"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| c["state"].as_str())
                .unwrap_or("PENDING"))
            .collect::<Vec<_>>());
    }
    Ok(result)
}
pub fn pull_request(job: &Value) -> Result<Value> {
    pr(job, false)
}
pub fn pr_state(job: &Value) -> Result<Value> {
    pr(job, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consulta_sin_pr_y_reglas_con_contrato_rojo_verde_y_revision() {
        let cases = [
            ("G", vec!["research"]),
            (
                "C",
                vec![
                    "workspace",
                    "contract",
                    "red",
                    "implement",
                    "tests",
                    "review",
                    "pr",
                ],
            ),
            ("D", vec!["workspace", "implement", "review", "pr"]),
        ];
        for (code, expected) in cases {
            let actual = stages(code).unwrap();
            let ids = actual
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s["id"].as_str().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(ids, expected);
        }
        assert!(stages("H").is_err());
    }

    #[test]
    fn linear_solo_prepara_creacion_e_inicio_con_lectura_coincidente() {
        let project = json!({"team":"Studio","project":"Print"});
        let mut input = json!({"action":"create","title":"Cartel","description":"Diseño","criteria":["Vista aprobada","PDF exportado"],"type":"Feature"});
        let args = linear_plan(&project, &input).unwrap();
        assert_eq!(args["state"], "Todo");
        assert_eq!(args["assignee"], "me");
        input["criteria"] = json!([]);
        assert!(linear_plan(&project, &input).is_err());
        let mut start = json!({"action":"start","work":"ST-1","card":{"id":"ST-1","status":"Todo","project":"Print","team":"Studio"}});
        assert_eq!(
            linear_plan(&project, &start).unwrap(),
            json!({"id":"ST-1","state":"In Progress"})
        );
        for key in ["id", "team", "project", "status"] {
            let mut bad = start.clone();
            bad["card"][key] = json!("Otro");
            assert!(linear_plan(&project, &bad).is_err());
        }
        start["action"] = json!("finish");
        assert!(linear_plan(&project, &start).is_err());
    }

    #[test]
    fn exige_pruebas_ejecutadas_y_solo_acepta_rojo_por_asercion() {
        let paths = ["/repo/saldo.test.ts".to_owned()];
        for (status, passed, failed, skipped, detail, valid) in [
            (0, 1, 0, 0, "", true),
            (1, 0, 1, 0, "not ok 1 - rojo\n  ---\n  code: 'ERR_ASSERTION'\n  ...", true),
            (1, 0, 1, 0, "not ok 1 - error\n  ---\n  error: |-\n    Preparación fallida\n    code: 'ERR_ASSERTION'\n  code: 'ERR_TEST_FAILURE'\n  ...", false),
            (1, 0, 1, 0, "---\ncode: 'ERR_ASSERTION'\n...\nnot ok 1 - inicio\n  ---\n  code: 'ERR_TEST_FAILURE'\n  ...", false),
            (1, 0, 1, 0, "  code: 'MODULE_NOT_FOUND'", false),
            (0, 0, 0, 0, "", false),
            (0, 1, 0, 1, "", false),
            (0, 1, 0, 0, "# Subtest: /repo/saldo.test.ts", false),
        ] {
            let tap=format!("{detail}\n# pass {passed}\n# fail {failed}\n# skipped {skipped}\n# todo 0\n# cancelled 0\n");
            assert_eq!(
                parse_test_report(status, &tap, &paths).is_ok(),
                valid,
                "{tap}"
            );
        }
    }
}
