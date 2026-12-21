//! Preferencia privada del motor, compartida por los canales que usan FH_HOME.
//! Una preferencia decide la confirmación de una capacidad ya habilitada.
//! Ni el modelo ni los comandos del chat tienen una ruta para escribirla.
use crate::safe;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{io::Write, os::unix::fs::MetadataExt, path::Path};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Politica,
    Preguntar,
    Auto,
    Full,
    Cliente,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    mode: Mode,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Politica => "Política del dominio",
            Self::Preguntar => "Solicitar aprobación",
            Self::Auto => "Aprobar por mí",
            Self::Full => "Acceso completo al proyecto",
            Self::Cliente => "Herramientas nativas y permisos del cliente",
        }
    }

    pub fn load(home: &Path) -> Result<Self> {
        let path = home.join("permissions.json");
        if !safe::file_exists(&path)? {
            return Ok(Self::Politica);
        }
        let meta = path.symlink_metadata()?;
        ensure!(
            meta.len() <= 1024
                && meta.mode() & 0o077 == 0
                && meta.uid() == unsafe { libc::geteuid() },
            "Se requieren permisos privados para permissions.json"
        );
        let settings: Settings =
            serde_json::from_str(&safe::read(&path)?).context("Modo de permisos inválido")?;
        Ok(settings.mode)
    }

    // Los permisos del modelo, el proyecto y el dominio se verifican antes.
    // Una herramienta nueva requiere aprobación hasta que se clasifique.
    pub fn automatic(self, name: &str, policy: &Value, project: bool) -> bool {
        match name {
            "list-files" | "read-file" | "write-file" | "run-command" | "project-shell" => project,
            "cash-flow" | "check-schedule" | "diff-stat" | "count-bytes" => {
                self != Self::Politica || policy["autonomousTools"] == true
            }
            "project-note" | "memory-read" => self != Self::Politica,
            "memory-propose" | "general-read" => {
                matches!(self, Self::Auto | Self::Full | Self::Cliente)
            }
            _ => false,
        }
    }
}

pub fn command(home: &Path, args: &[String]) -> Result<Value> {
    let mut mode = Mode::load(home)?;
    if !args.is_empty() {
        ensure!(
            args.len() == 1,
            "Usa fh permisos [preguntar|auto|full|cliente|politica]"
        );
        mode = serde_json::from_value(json!(args[0]))
            .context("Usa fh permisos [preguntar|auto|full|cliente|politica]")?;
        let mut tmp = tempfile::NamedTempFile::new_in(home)?;
        serde_json::to_writer(&mut tmp, &Settings { mode })?;
        writeln!(tmp)?;
        tmp.as_file().sync_all()?;
        tmp.persist(home.join("permissions.json"))?;
    }
    Ok(
        json!({"mode":mode,"nombre":mode.label(),"alcance":"Foreman en OpenCode, Toad, chat y Linear con este perfil. Solo el proyecto activo y las herramientas habilitadas. Cerebro general de solo lectura.",
        "opciones":{"preguntar":"Confirma el índice general, propuestas y consultas externas.",
        "auto":"Aprueba las lecturas autorizadas y propuestas locales. Confirma consultas externas.",
        "full":"Acceso al proyecto sin red. Las consultas externas piden confirmación.",
        "cliente":"En ACP nativo cada CLI habilita sus herramientas en el sandbox y controla sus salidas. Pueden usar red sin pedir permiso a Foreman. Las operaciones externas de Foreman siguen pidiendo confirmación.",
        "politica":"Usa los valores del dominio."}}),
    )
}
