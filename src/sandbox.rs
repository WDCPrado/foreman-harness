//! Catálogo cerrado. Ni el texto del usuario ni la política eligen ejecutables.
use crate::{domains, safe, specialties};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::os::fd::AsRawFd;
use std::{
    fs::File,
    io::{Read, Seek, Write},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
use wait_timeout::ChildExt;

const IMAGE: &str =
    "busybox@sha256:a46257e06c82ad85242d0d38077d0a52d9896389ca60a1a59d3463db586e5fa4";
const ENDPOINT: &str = "https://127.0.0.1:17670";
const TOOL: &str = "count-bytes";

pub fn action(input: &Value) -> &'static str {
    if input["tool"] == TOOL {
        "run_count_bytes"
    } else if let Some(spec) = specialties::find(
        input["domain"].as_str().unwrap_or(""),
        input["tool"].as_str().unwrap_or(""),
    ) {
        spec.action
    } else {
        "run"
    }
}

pub fn run(
    home: &Path,
    job: &Value,
    input: &Value,
    check: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    let domain = input["domain"].as_str().context("Indica el dominio")?;
    ensure!(
        job["work"] == input["work"]
            && job["status"] == "In Progress"
            && job["domains"]
                .as_array()
                .is_some_and(|ids| ids.iter().any(|v| v == domain)),
        "La herramienta requiere un dominio asignado a un trabajo en curso"
    );
    let tool = input["tool"].as_str().context("Falta herramienta")?;
    ensure!(
        input.as_object().is_some_and(|o| o.len() == 4) && input["input"].is_object(),
        "Herramienta o argumentos no registrados"
    );
    ensure!(
        domains::policy(home, domain)?["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t == tool),
        "Herramienta no autorizada"
    );
    if tool != TOOL {
        return specialties::find(domain, tool)
            .context("Herramienta no registrada")?
            .run(home, &input["input"], check);
    }
    ensure!(
        input["input"].as_object().unwrap().len() == 1,
        "Argumentos no registrados"
    );
    let data = input["input"]["text"]
        .as_str()
        .context("Indica input.text")?;
    ensure!(data.len() <= 65536, "Máximo 64 KiB");
    let bytes = count(data)?;
    Ok(json!({"tool":TOOL,"domain":domain,"bytes":bytes,"sandbox":"openshell"}))
}

// Binario Linux x86_64 de la distribución oficial 0.1.12. Se ejecuta el
// descriptor comprobado para que sustituir la ruta no cambie el proceso.
fn trusted_cli() -> Result<File> {
    let user = safe::home()?;
    let mut file =
        File::open(user.join(".local/bin/openshell")).context("Falta instalar OpenShell")?;
    ensure!(
        file.metadata()?.is_file() && file.metadata()?.len() == 29116344,
        "Ejecutable OpenShell no verificado"
    );
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash)?;
    ensure!(
        format!("{:x}", hash.finalize())
            == "1aa2587337def92d9616a82ca385432aa477e79e410efca74abbb615686f5d98",
        "Ejecutable OpenShell no verificado"
    );
    Ok(file)
}

fn invoke(cli: &File, args: &[&str], stdin: Option<File>, seconds: u64) -> Result<String> {
    let user = safe::home()?;
    let config = user.join(".config/openshell/gateways/foreman/metadata.json");
    let metadata: Value = serde_json::from_str(
        &safe::read(&config).context("Falta registrar el gateway local foreman")?,
    )?;
    ensure!(
        metadata["gateway_endpoint"] == ENDPOINT
            && metadata["is_remote"] == false
            && metadata["auth_mode"] == "mtls",
        "OpenShell requiere el gateway local foreman con mTLS"
    );
    let mut output = tempfile::tempfile()?;
    let mut child = Command::new(format!("/proc/self/fd/{}", cli.as_raw_fd()))
        .env_clear()
        .env("HOME", &user)
        .env("PATH", "/usr/bin:/bin")
        .current_dir(&user)
        .args(["--gateway", "foreman", "--color", "never", "sandbox"])
        .args(args)
        .stdin(stdin.map(Stdio::from).unwrap_or_else(Stdio::null))
        .stdout(output.try_clone()?)
        .stderr(Stdio::null())
        .spawn()
        .context("No se pudo iniciar OpenShell local")?;
    match child.wait_timeout(Duration::from_secs(seconds))? {
        Some(status) => ensure!(status.success(), "OpenShell falló en {}", args[0]),
        None => {
            let _ = child.kill();
            child.wait()?;
            bail!("Tiempo agotado en OpenShell")
        }
    }
    output.rewind()?;
    let mut text = String::new();
    output.take(8192).read_to_string(&mut text)?;
    Ok(text)
}

fn count(data: &str) -> Result<usize> {
    let cli = trusted_cli()?;
    isolated(data, |args, stdin, seconds| {
        invoke(&cli, args, stdin, seconds)
    })
}

fn isolated(
    data: &str,
    mut invoke: impl FnMut(&[&str], Option<File>, u64) -> Result<String>,
) -> Result<usize> {
    let mut policy = tempfile::NamedTempFile::new()?;
    policy.write_all(include_bytes!("openshell.yaml"))?;
    let mut id = [0_u8; 8];
    File::open("/dev/urandom")?.read_exact(&mut id)?;
    let name = format!("fh-{:016x}", u64::from_ne_bytes(id));
    let mut stdin = tempfile::tempfile()?;
    stdin.write_all(data.as_bytes())?;
    stdin.rewind()?;
    let path = policy.path().to_str().context("Ruta temporal inválida")?;
    let result = invoke(
        &[
            "create",
            "--detach",
            "--no-create-retry",
            "--name",
            &name,
            "--from",
            IMAGE,
            "--no-auto-providers",
            "--timeout",
            "45",
            "--policy",
            path,
        ],
        None,
        55,
    )
    .and_then(|_| {
        invoke(
            &[
                "exec",
                &name,
                "--timeout",
                "10",
                "--no-login-shell",
                "--no-tty",
                "--",
                "/bin/wc",
                "-c",
            ],
            Some(stdin),
            15,
        )
    });
    let cleanup = invoke(&["delete", &name], None, 15);
    if cleanup.is_err() {
        if let Err(error) = result {
            bail!("{error}. No se pudo confirmar la limpieza del sandbox {name}");
        }
        bail!("No se pudo confirmar la limpieza del sandbox {name}");
    }
    let output = result?;
    let bytes = output.trim().parse::<usize>()?;
    ensure!(
        bytes == data.len(),
        "El conteo no coincide con los bytes enviados"
    );
    Ok(bytes)
}

pub fn checks(home: &Path) -> Result<Vec<Value>> {
    let mut rows = vec![];
    // La misma herramienta tiene el mismo ejecutable y política de aislamiento
    // en cada dominio. No hay que lanzar una VM por cada permiso.
    let mut passed = None;
    for id in domains::installed(home)? {
        let Ok(policy) = domains::policy(home, &id) else {
            rows.push(
                json!({"domain":id,"tool":"permissions","status":"invalid","passed":0,"total":1}),
            );
            continue;
        };
        for tool in policy["tools"].as_array().unwrap() {
            if let Some(spec) = specialties::find(&id, tool.as_str().unwrap_or("")) {
                rows.push(spec.score_row(home));
                continue;
            }
            if tool != TOOL {
                rows.push(json!({"domain":id,"tool":"unknown","status":"unregistered","passed":0,"total":1}));
                continue;
            }
            let n = *passed
                .get_or_insert_with(|| ["", "á\n東京"].iter().filter(|s| count(s).is_ok()).count());
            rows.push(json!({"domain":id,"tool":TOOL,"status":if n==2{"passed"}else{"failed"},"passed":n,"total":2}));
        }
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aislado_usa_la_politica_y_solo_el_texto_por_stdin_incluso_si_falla() {
        for failure in ["", "exec", "delete", "both"] {
            let mut calls = Vec::new();
            let answer = isolated("PRIVATE_ARG", |args, stdin, _| {
                calls.push(args[0].to_string());
                assert!(!args.join(" ").contains("PRIVATE_ARG"));
                match args[0] {
                    "create" => {
                        assert!(args.contains(&"--no-auto-providers"));
                        let i = args.iter().position(|s| *s == "--policy").unwrap();
                        assert_eq!(
                            std::fs::read_to_string(args[i + 1])?,
                            include_str!("openshell.yaml")
                        );
                    }
                    "exec" => {
                        let mut raw = String::new();
                        stdin.unwrap().read_to_string(&mut raw)?;
                        assert_eq!(raw, "PRIVATE_ARG");
                        assert!(args.ends_with(&["--", "/bin/wc", "-c"]));
                    }
                    "delete" => {}
                    _ => panic!("acción inesperada"),
                }
                if args[0] == failure || (failure == "both" && args[0] != "create") {
                    bail!("falló {}", args[0])
                }
                Ok("11".into())
            });
            assert_eq!(calls, ["create", "exec", "delete"]);
            if failure.is_empty() {
                assert_eq!(answer.unwrap(), 11)
            } else {
                let reason = answer.unwrap_err().to_string();
                if failure == "both" {
                    assert!(reason.contains("exec") && reason.contains("fh-"))
                }
            }
        }
    }
}
