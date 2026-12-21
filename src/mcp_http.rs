//! MCP HTTP de Linear. La sesión ACP conserva los destinos en memoria.
//! El catálogo requiere consentimiento. El puente nativo solo permite abrir previews.
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

const VERSION: &str = "2025-03-26";
const MAX_BODY: u64 = 1024 * 1024;

pub struct Servers(BTreeMap<&'static str, Endpoint>);

impl Servers {
    pub fn from_acp(value: &Value) -> Self {
        let mut servers = BTreeMap::new();
        for name in ["linear", "linear_workbench"] {
            let mut matches = value
                .as_array()
                .into_iter()
                .flatten()
                .filter(|v| v["name"] == name);
            if let Some(server) = matches.next().and_then(Endpoint::parse) {
                if matches.next().is_none() {
                    servers.insert(name, server);
                }
            }
        }
        Self(servers)
    }

    pub fn has_preview(&self) -> bool {
        self.0.contains_key("linear_workbench")
    }

    pub fn preview(
        &self,
        url: &str,
        cancel: &AtomicBool,
        revalidate: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        ensure!(valid_preview_url(url), "URL inválida");
        let server = self.0.get("linear_workbench").context("Sin Workbench")?;
        let reply = server.request(cancel, json!({"jsonrpc":"2.0","method":"tools/call","id":2,
            "params":{"name":"add_artifact","arguments":{"artifact":{"type":"preview","url":url}}}}), revalidate)?;
        ensure!(
            matches!(reply.get("isError"), None | Some(Value::Bool(false)))
                && reply["content"].as_array().is_some_and(|items| items
                    .iter()
                    .all(|item| item["type"] == "text" && item["text"].is_string())),
            "Workbench no confirmó la apertura"
        );
        Ok(())
    }

    pub fn inspect(
        &self,
        name: &str,
        cancel: &AtomicBool,
        consent: impl FnOnce(&str) -> Result<bool>,
    ) -> Result<String> {
        if name.is_empty() {
            let names = self.0.keys().copied().collect::<Vec<_>>().join(", ");
            return Ok(if names.is_empty() {
                "Esta sesión no tiene servidores MCP locales compatibles.".into()
            } else {
                format!("Servidores locales de Linear · {names}. Usa /mcp <nombre> para comprobar el catálogo.")
            });
        }
        let Some(server) = self.0.get(name) else {
            return Ok("Servidor no disponible en esta sesión. Usa /mcp.".into());
        };
        if cancel.load(Ordering::Acquire) || !consent(name)? {
            return Ok("Consulta MCP rechazada.".into());
        }
        // Las respuestas, errores y credenciales de transporte no salen por ACP.
        Ok(match server.count(cancel) {
            Ok(n) => format!("{name} · {n} herramientas en la primera página. Ninguna ejecutada."),
            Err(_) => "No se pudo comprobar el catálogo MCP local.".into(),
        })
    }
}

// El parser HTTP existente valida la estructura; la política solo permite HTTP local.
pub(crate) fn valid_preview_url(url: &str) -> bool {
    if url.is_empty()
        || url.len() > 8192
        || url.chars().any(|c| c.is_control())
        || url.contains('\\')
    {
        return false;
    }
    let Ok(uri) = url.parse::<ureq::http::Uri>() else {
        return false;
    };
    let Some(authority) = uri.authority() else {
        return false;
    };
    if authority.as_str().contains('@') || uri.host().is_none_or(str::is_empty) {
        return false;
    }
    // Un puerto explícito también debe ser válido para el transporte.
    if authority
        .as_str()
        .rsplit_once(':')
        .is_some_and(|(_, port)| !port.ends_with(']'))
        && uri.port_u16().is_none()
    {
        return false;
    }
    match uri.scheme_str() {
        Some("https") => true,
        Some("http") => {
            let host = uri.host().unwrap();
            host.eq_ignore_ascii_case("localhost")
                || host
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        }
        _ => false,
    }
}

struct Endpoint {
    url: String,
    authorization: String,
}

impl Endpoint {
    fn parse(value: &Value) -> Option<Self> {
        if value["type"] != "http" {
            return None;
        }
        let url = value["url"].as_str()?;
        let (port, path) = url.strip_prefix("http://127.0.0.1:")?.split_once('/')?;
        let port = port.parse::<std::num::NonZeroU16>().ok()?;
        if path != "mcp" {
            let id = path.strip_prefix("mcp/")?;
            if id.is_empty()
                || id.len() > 256
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                return None;
            }
        }
        let [header] = value["headers"].as_array()?.as_slice() else {
            return None;
        };
        if !header["name"]
            .as_str()?
            .eq_ignore_ascii_case("authorization")
        {
            return None;
        }
        let authorization = header["value"].as_str()?;
        let token = authorization.strip_prefix("Bearer ")?;
        if token.is_empty() || token.len() > 8192 || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return None;
        }
        Some(Self {
            url: format!("http://127.0.0.1:{port}/{path}"),
            authorization: authorization.into(),
        })
    }

    fn count(&self, cancel: &AtomicBool) -> Result<usize> {
        let page = self.request(
            cancel,
            json!({"jsonrpc":"2.0","method":"tools/list","id":2,"params":{}}),
            || Ok(()),
        )?;
        Ok(page["tools"].as_array().context("Catálogo inválido")?.len())
    }

    fn request(
        &self,
        cancel: &AtomicBool,
        operation: Value,
        revalidate: impl FnOnce() -> Result<()>,
    ) -> Result<Value> {
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .max_response_header_size(16384)
            .timeout_global(Some(Duration::from_secs(3)))
            .build()
            .new_agent();
        let post = |body: Value, session: Option<&str>, protocol: Option<&str>| {
            ensure!(!cancel.load(Ordering::Acquire), "Cancelado");
            let mut request = agent
                .post(&self.url)
                .header("Content-Type", "application/json")
                .header("Accept", "application/json, text/event-stream")
                .header("Authorization", &self.authorization);
            if let Some(session) = session {
                request = request.header("Mcp-Session-Id", session);
            }
            if let Some(version) = protocol {
                request = request.header("MCP-Protocol-Version", version);
            }
            Ok::<_, anyhow::Error>(request.send(body.to_string())?)
        };
        let init = post(
            json!({"jsonrpc":"2.0","method":"initialize","id":1,"params":{
                "protocolVersion":VERSION,"capabilities":{},"clientInfo":{"name":"foreman","version":env!("CARGO_PKG_VERSION")}
            }}),
            None,
            None,
        )?;
        let session = init
            .headers()
            .get("Mcp-Session-Id")
            .map(|v| v.to_str())
            .transpose()?
            .map(str::to_owned);
        let pong = |id: &Value, version: Option<&str>| {
            let ack = post(
                json!({"jsonrpc":"2.0","id":id,"result":{}}),
                session.as_deref(),
                version,
            )?;
            ensure!(ack.status().as_u16() == 202, "Ping rechazado");
            Ok(())
        };
        let info = result(init, 1, |id| pong(id, None))?;
        let protocol = info["protocolVersion"].as_str().context("Sin versión")?;
        ensure!(
            matches!(protocol, VERSION | "2025-06-18" | "2025-11-25")
                && info["capabilities"]["tools"].is_object(),
            "Falta catálogo"
        );
        let send = |body| post(body, session.as_deref(), Some(protocol));
        let ack = send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
        ensure!(ack.status().as_u16() == 202, "Inicio rechazado");
        // La negociación pudo esperar aunque el consentimiento ya esté resuelto.
        revalidate()?;
        result(send(operation)?, 2, |id| pong(id, Some(protocol)))
    }
}

// Streamable HTTP puede entregar un JSON directo o una secuencia SSE sin cerrar
// la conexión. Se detiene al recibir la respuesta de la petición concreta.
fn result(
    response: ureq::http::Response<ureq::Body>,
    id: u64,
    pong: impl FnOnce(&Value) -> Result<()>,
) -> Result<Value> {
    ensure!(response.status().as_u16() == 200, "Respuesta MCP inválida");
    let (parts, mut body) = response.into_parts();
    let mime = parts
        .headers
        .get("Content-Type")
        .context("Sin tipo")?
        .to_str()?
        .split(';')
        .next()
        .unwrap()
        .trim();
    let input = body.as_reader().take(MAX_BODY + 1);
    let mut value: Value = match mime {
        "application/json" => {
            let mut bytes = Vec::new();
            let mut input = input;
            input.read_to_end(&mut bytes)?;
            ensure!(bytes.len() as u64 <= MAX_BODY, "Respuesta demasiado grande");
            serde_json::from_slice(&bytes)?
        }
        "text/event-stream" => {
            // Como máximo un ping por petición para acotar las llamadas salientes.
            let mut pong = Some(pong);
            let mut data = String::new();
            let mut lines = BufReader::new(input).lines();
            loop {
                let line = lines.next().context("SSE incompleto")??;
                if let Some(chunk) = line.strip_prefix("data:") {
                    data.push_str(chunk);
                    data.push('\n');
                } else if line.is_empty() && !data.is_empty() {
                    if data.trim().is_empty() {
                        data.clear();
                        continue;
                    }
                    let event: Value = serde_json::from_str(&data)?;
                    if event["jsonrpc"] == "2.0"
                        && event["method"] == "ping"
                        && (event["id"].is_number()
                            || event["id"].as_str().is_some_and(|v| v.len() <= 256))
                    {
                        pong.take().context("Demasiados ping")?(&event["id"])?;
                    } else if event.get("method").is_none() && event["id"] == id {
                        break event;
                    }
                    data.clear();
                }
            }
        }
        _ => bail!("Tipo de respuesta desconocido"),
    };
    ensure!(
        value["jsonrpc"] == "2.0"
            && value.get("method").is_none()
            && value["id"] == id
            && value.get("error").is_none()
            && value["result"].is_object(),
        "Respuesta inválida"
    );
    Ok(value["result"].take())
}
