//! Títulos de un vocabulario fijo. Nunca reproducir scripts, rutas ni stdout.
use anyhow::Result;
use serde_json::Value;
use std::fmt;

#[derive(Debug)]
pub(super) enum Stage {
    Copy,
    Start,
    Check,
    Apply,
}
impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Copy => "No se pudo preparar la copia aislada. Comprueba si otro proceso está modificando el proyecto.",
            Self::Start => "No se pudo ejecutar el comando en el sandbox. Revisa Bubblewrap y prlimit.",
            Self::Check => "El comando terminó, pero la copia contiene cambios incompatibles o excluidos. No se aplicó este lote.",
            Self::Apply => "No se pudo aplicar el lote completo. Revisa los cambios del proyecto antes de continuar.",
        })
    }
}
impl std::error::Error for Stage {}

pub(super) fn label(tool: &str, input: &Value) -> &'static str {
    match tool {
        "list-files" => "Listar archivos del proyecto",
        "read-file" => "Leer archivo del proyecto",
        "write-file" if input["sha256"].is_null() => "Crear archivo",
        "write-file" => "Editar archivo",
        "project-shell" | "run-command" => {
            let command = input["command"].as_str().unwrap_or_default().trim_start();
            let mut parts = command.split_whitespace();
            match (parts.next(), parts.next(), parts.next()) {
                (Some("rg" | "grep" | "find" | "fd"), _, _) => "Buscar en el proyecto",
                (Some("cat" | "head" | "tail" | "ls" | "wc" | "nl"), _, _)
                | (Some("sed"), Some("-n"), _) => "Inspeccionar archivos",
                (Some("pytest" | "vitest" | "jest"), _, _)
                | (Some("cargo" | "go" | "npm" | "bun" | "pnpm" | "yarn"), Some("test" | "t"), _)
                | (Some("npm" | "bun" | "pnpm" | "yarn"), Some("run"), Some("test"))
                | (Some("node"), Some("--test"), _)
                | (Some("python" | "python3"), Some("-m"), Some("pytest" | "unittest")) => {
                    "Ejecutar pruebas"
                }
                (Some("cargo" | "go"), Some("build" | "check"), _)
                | (Some("npm" | "bun" | "pnpm" | "yarn"), Some("run"), Some("build")) => {
                    "Compilar proyecto"
                }
                (Some("sed"), Some("-i"), _)
                | (Some("patch" | "apply_patch" | "mv" | "cp" | "rm" | "mkdir"), _, _) => {
                    "Modificar archivos"
                }
                (Some("python" | "python3"), _, _) => "Ejecutar Python en el proyecto",
                _ => "Ejecutar comando en el proyecto",
            }
        }
        "project-note" => "Consultar notas del proyecto",
        "memory-read" => "Consultar memoria del dominio",
        "general-read" => "Consultar memoria general",
        "memory-propose" => "Proponer una nota del dominio",
        "count-bytes" => "Contar bytes",
        "cash-flow" => "Calcular flujo de caja",
        "check-schedule" => "Comprobar horarios",
        "diff-stat" => "Contar cambios",
        "search-papers" => "Buscar publicaciones",
        _ => "Comprobar acceso",
    }
}

pub(super) fn detail(name: &str, result: &Result<Value>) -> Option<String> {
    let data = match result {
        Err(error) => {
            return error
                .downcast_ref::<Stage>()
                .map(ToString::to_string)
                .or_else(|| {
                    error
                        .downcast_ref::<crate::project_command::ScriptIssue>()
                        .map(ToString::to_string)
                })
                .or_else(|| {
                    error
                        .downcast_ref::<crate::project_files::ReadIssue>()
                        .map(|e| match e {
                            crate::project_files::ReadIssue::Missing => {
                                "No se encontró la ruta".to_owned()
                            }
                            crate::project_files::ReadIssue::TooLarge => {
                                "Archivo mayor de 64 KiB".to_owned()
                            }
                        })
                })
        }
        Ok(data) => data,
    };
    if !matches!(name, "project-shell" | "run-command") {
        return None;
    }
    Some(match data["status"].as_str()? {
        "success" => match data["changes"].as_u64().unwrap_or_default() {
            0 => "Sin cambios".into(),
            1 => "1 cambio aplicado".into(),
            n => format!("{n} cambios aplicados"),
        },
        "timeout" => "Tiempo agotado".into(),
        "output_limit" => "Salida mayor de 32 KiB".into(),
        "cancelled" => "Cancelado".into(),
        _ => "Falló el comando. Copia descartada".into(),
    })
}
