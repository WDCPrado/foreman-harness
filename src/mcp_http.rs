//! MCP HTTP local. La sesión ACP conserva los destinos en memoria.
//! El cliente autoriza sus herramientas. Las credenciales de transporte quedan aquí.
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, BufReader, Read},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

const VERSION: &str = "2025-03-26";
const MAX_BODY: u64 = 1024 * 1024;

// La negociación y los IDs pertenecen a un solo servidor de un solo adaptador.
pub(crate) struct HttpSession {
    session: Option<String>,
    protocol: String,
    next_id: u64,
}

pub struct Servers(BTreeMap<String, Endpoint>, bool);

impl Servers {
    pub fn from_acp(value: &Value, native: bool) -> Self {
        let mut servers = BTreeMap::new();
        let entries = value.as_array().map(Vec::as_slice).unwrap_or(&[]);
        let mut counts = BTreeMap::new();
        let mut workbench_urls = BTreeSet::new();
        for entry in entries {
            if let Some(name) = entry["name"]
                .as_str()
                .filter(|name| valid_server_name(name))
            {
                *counts.entry(name).or_insert(0usize) += 1;
                if name == "linear_workbench" {
                    if let Some(url) = Endpoint::url(entry) {
                        workbench_urls.insert(url);
                    }
                }
            }
        }
        for entry in entries {
            let Some(name) = entry["name"].as_str() else {
                continue;
            };
            if name == "foreman"
                || (!native && !matches!(name, "linear" | "linear_workbench"))
                || counts.get(name) != Some(&1)
            {
                continue;
            }
            if let Some(endpoint) = Endpoint::parse(entry) {
                // El destino reservado sigue siendo Workbench aunque cambie el alias o bearer.
                if name != "linear_workbench" && workbench_urls.contains(&endpoint.url) {
                    continue;
                }
                servers.insert(name.to_owned(), endpoint);
            }
        }
        Self(servers, native)
    }

    pub fn session_names(&self) -> Vec<String> {
        self.0
            .keys()
            .filter(|name| self.1 && name.as_str() != "linear_workbench")
            .cloned()
            .collect()
    }

    pub fn session_operation(
        &self,
        name: &str,
        method: &str,
        input: &Value,
        state: &mut Option<HttpSession>,
        cancel: &AtomicBool,
        revalidate: impl Fn() -> Result<()>,
    ) -> Result<Value> {
        // El socket determina el destino, nunca un argumento de la herramienta.
        ensure!(
            self.1 && name != "linear_workbench",
            "Servidor no disponible"
        );
        let server = self.0.get(name).context("Servidor no disponible")?;
        let params = match method {
            "tools/list" => match input.get("cursor") {
                Some(Value::String(cursor)) => json!({"cursor":cursor}),
                None => json!({}),
                _ => bail!("Cursor inválido"),
            },
            "tools/call" => {
                let tool = input["name"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .context("Falta herramienta")?;
                ensure!(
                    input.get("arguments").is_none_or(Value::is_object),
                    "Argumentos inválidos"
                );
                json!({"name":tool,"arguments":input.get("arguments").cloned().unwrap_or_else(|| json!({}))})
            }
            _ => bail!("Operación inválida"),
        };
        let mut reply = server.request(
            state,
            cancel,
            json!({"jsonrpc":"2.0","method":method,"id":2,"params":params}),
            revalidate,
        )?;
        // Solo los campos públicos del resultado MCP; nunca metadatos de transporte.
        let fields: &[&str] = if method == "tools/list" {
            &["tools", "nextCursor"]
        } else {
            &["content", "isError", "structuredContent"]
        };
        reply
            .as_object_mut()
            .context("Resultado inválido")?
            .retain(|key, _| fields.contains(&key.as_str()));
        Ok(reply)
    }

    pub fn has_preview(&self) -> bool {
        self.0.contains_key("linear_workbench")
    }

    pub fn preview(
        &self,
        url: &str,
        cancel: &AtomicBool,
        revalidate: impl Fn() -> Result<()>,
    ) -> Result<()> {
        ensure!(valid_preview_url(url), "URL inválida");
        let server = self.0.get("linear_workbench").context("Sin Workbench")?;
        let reply = server.request(&mut None,cancel, json!({"jsonrpc":"2.0","method":"tools/call","id":2,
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
            let names = self
                .0
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            return Ok(if names.is_empty() {
                "Esta sesión no tiene servidores MCP locales compatibles.".into()
            } else {
                format!("Servidores MCP de la sesión · {names}. Usa /mcp <nombre> para comprobar el catálogo.")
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
    fn url(value: &Value) -> Option<String> {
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
        Some(format!("http://127.0.0.1:{port}/{path}"))
    }

    fn parse(value: &Value) -> Option<Self> {
        if value["type"] != "http" {
            return None;
        }
        let url = Self::url(value)?;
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
            url,
            authorization: authorization.into(),
        })
    }

    fn count(&self, cancel: &AtomicBool) -> Result<usize> {
        let page = self.request(
            &mut None,
            cancel,
            json!({"jsonrpc":"2.0","method":"tools/list","id":2,"params":{}}),
            || Ok(()),
        )?;
        Ok(page["tools"].as_array().context("Catálogo inválido")?.len())
    }

    fn request(
        &self,
        state: &mut Option<HttpSession>,
        cancel: &AtomicBool,
        mut operation: Value,
        revalidate: impl Fn() -> Result<()>,
    ) -> Result<Value> {
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .max_response_header_size(16384)
            .timeout_global(Some(Duration::from_secs(3)))
            .build()
            .new_agent();
        let prepare = |session: Option<&str>, protocol: Option<&str>| {
            revalidate()?;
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
            Ok::<_, anyhow::Error>(request)
        };
        let post = |body: Value, session: Option<&str>, protocol: Option<&str>| {
            Ok::<_, anyhow::Error>(prepare(session, protocol)?.send(body.to_string())?)
        };
        let pong = |id: &Value, session: Option<&str>, version: Option<&str>| {
            let ack = post(
                json!({"jsonrpc":"2.0","id":id,"result":{}}),
                session,
                version,
            )?;
            ensure!(ack.status().as_u16() == 202, "Ping rechazado");
            Ok(())
        };
        // Ante un error se renegocia en la próxima petición. Nunca repetir
        // automáticamente una operación que el servidor pudo haber aplicado.
        let mut current = if let Some(current) = state.take() {
            current
        } else {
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
            let info = result(init, 1, |id| pong(id, session.as_deref(), None))?;
            let protocol = info["protocolVersion"].as_str().context("Sin versión")?;
            ensure!(
                matches!(protocol, VERSION | "2025-06-18" | "2025-11-25")
                    && info["capabilities"]["tools"].is_object(),
                "Falta catálogo"
            );
            let send = |body| post(body, session.as_deref(), Some(protocol));
            let ack = send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
            ensure!(ack.status().as_u16() == 202, "Inicio rechazado");
            HttpSession {
                session,
                protocol: protocol.to_owned(),
                next_id: 2,
            }
        };
        let session = current.session.as_deref();
        let protocol = Some(current.protocol.as_str());
        let id = current.next_id;
        operation["id"] = json!(id);
        // La negociación pudo esperar aunque el consentimiento ya esté resuelto.
        revalidate()?;
        let method = operation["method"]
            .as_str()
            .context("Operación inválida")?
            .to_owned();
        let mut reply = if method == "tools/call" {
            let request = prepare(session, protocol)?
                .config()
                .timeout_global(Some(Duration::from_secs(60)))
                .build();
            wait_for_tool(
                cancel,
                move || Ok(request.send(operation.to_string())?),
                id,
                |id| pong(id, session, protocol),
            )?
        } else {
            result(post(operation, session, protocol)?, id, |id| {
                pong(id, session, protocol)
            })?
        };
        validate_reply(&method, &reply)?;
        strip_metadata(&mut reply);
        for private in [
            Some(self.url.as_str()),
            Some(self.authorization.as_str()),
            self.authorization.strip_prefix("Bearer "),
            session,
        ]
        .into_iter()
        .flatten()
        {
            ensure!(!contains_private(&reply, private), "Respuesta privada");
        }
        current.next_id += 1;
        *state = Some(current);
        Ok(reply)
    }
}

// Una operación ya enviada puede completarse aunque el usuario cancele.
// El lector termina con el plazo HTTP y jamás reenvía la operación. El hilo
// del chat conserva el control de los pings y de cualquier envío posterior.
fn wait_for_tool(
    cancel: &AtomicBool,
    send: impl FnOnce() -> Result<ureq::http::Response<ureq::Body>> + Send + 'static,
    id: u64,
    pong: impl FnOnce(&Value) -> Result<()>,
) -> Result<Value> {
    use std::sync::mpsc::{channel, RecvTimeoutError};
    enum Event {
        Ping(Value),
        Done(Result<Value>),
    }
    let (tx, rx) = channel();
    std::thread::Builder::new()
        .name("fh-mcp".into())
        .spawn(move || {
            let reply = send().and_then(|response| {
                result(response, id, |id| {
                    tx.send(Event::Ping(id.clone()))
                        .map_err(|_| anyhow::anyhow!("Cancelado"))
                })
            });
            let _ = tx.send(Event::Done(reply));
        })?;
    let mut pong = Some(pong);
    loop {
        ensure!(!cancel.load(Ordering::Acquire), "Cancelado");
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Event::Done(value)) => return value,
            Ok(Event::Ping(id)) => pong.take().context("Ping duplicado")?(&id)?,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => bail!("Error de transporte"),
        }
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

fn strip_metadata(value: &mut Value) {
    match value {
        Value::Object(object) => {
            object.remove("_meta");
            for child in object.values_mut() {
                strip_metadata(child);
            }
        }
        Value::Array(items) => {
            for child in items {
                strip_metadata(child);
            }
        }
        _ => {}
    }
}

fn valid_server_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn contains_private(value: &Value, private: &str) -> bool {
    match value {
        Value::String(text) => text.contains(private),
        Value::Number(n) => n.to_string().contains(private),
        Value::Object(object) => object
            .iter()
            .any(|(key, child)| key.contains(private) || contains_private(child, private)),
        Value::Array(items) => items.iter().any(|child| contains_private(child, private)),
        _ => false,
    }
}

fn validate_reply(method: &str, reply: &Value) -> Result<()> {
    let valid = match method {
        "tools/list" => {
            reply["tools"].as_array().is_some_and(|tools| {
                tools.iter().all(|tool| {
                    tool["name"].as_str().is_some_and(|name| !name.is_empty())
                        && tool["inputSchema"].is_object()
                        && tool["inputSchema"]["type"] == "object"
                        && tool.get("description").is_none_or(Value::is_string)
                })
            }) && reply.get("nextCursor").is_none_or(Value::is_string)
        }
        "tools/call" => {
            reply["content"].as_array().is_some_and(|items| {
                items.iter().all(|item| match item["type"].as_str() {
                    Some("text") => item["text"].is_string(),
                    Some("image" | "audio") => {
                        item["data"].is_string() && item["mimeType"].is_string()
                    }
                    Some("resource_link") => item["uri"].is_string() && item["name"].is_string(),
                    Some("resource") => {
                        item["resource"]["uri"].is_string()
                            && (item["resource"]["text"].is_string()
                                || item["resource"]["blob"].is_string())
                    }
                    _ => false,
                })
            }) && reply.get("isError").is_none_or(Value::is_boolean)
                && reply.get("structuredContent").is_none_or(Value::is_object)
        }
        _ => false,
    };
    ensure!(valid, "Resultado MCP inválido");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(name: &str, port: &str) -> Value {
        json!({"name":name,"type":"http","url":format!("http://127.0.0.1:{port}/mcp/demo"),
            "headers":[{"name":"Authorization","value":"Bearer ficticio"}]})
    }

    // Tabla manual: un alias del destino Workbench nunca pertenece al catálogo genérico.
    #[test]
    fn fh045_cancelar_no_espera_a_que_termine_la_escritura() {
        use std::sync::{mpsc, Arc};
        let (finish, wait) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let started = std::time::Instant::now();
        let signal = cancel.clone();
        let result = wait_for_tool(
            &cancel,
            move || {
                signal.store(true, Ordering::Release);
                let _ = wait.recv_timeout(Duration::from_secs(3));
                bail!("Sin respuesta")
            },
            2,
            |_| unreachable!(),
        );
        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_secs(2));
        let _ = finish.send(());
    }

    #[test]
    fn alias_del_destino_workbench_se_excluyen_incluso_con_otro_bearer() {
        let mut alias = endpoint("alias", "01234");
        alias["headers"][0]["value"] = json!("Bearer otro-ficticio");
        let servers = Servers::from_acp(
            &json!([
                endpoint("linear_workbench", "1234"),
                alias,
                endpoint("linear", "1235")
            ]),
            true,
        );
        assert_eq!(servers.session_names(), vec!["linear"]);
        assert!(servers.has_preview());
        let cancel = AtomicBool::new(false);
        assert!(servers
            .session_operation(
                "alias",
                "tools/call",
                &json!({"name":"foo"}),
                &mut None,
                &cancel,
                || panic!("Un alias no puede iniciar HTTP")
            )
            .is_err());
    }

    #[test]
    fn cabeceras_incompatibles_no_habilitan_un_alias_de_workbench() {
        let mut wb = endpoint("linear_workbench", "1234");
        wb["headers"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"extra","value":"1"}));
        let servers = Servers::from_acp(&json!([wb, endpoint("alias", "1234")]), true);
        assert!(servers.session_names().is_empty());
        assert!(!servers.has_preview());
        assert!(contains_private(
            &json!({"structuredContent":{"id":739152846.0}}),
            "739152846"
        ));
        assert!(contains_private(
            &json!({"structuredContent":{"id":739152846}}),
            "739152846"
        ));
    }

    #[test]
    fn duplicados_y_entradas_largas_no_habilitan_destinos_ambiguos() {
        let mut entries = vec![
            endpoint("linear_workbench", "1234"),
            endpoint("linear_workbench", "1235"),
            endpoint("alias", "1235"),
            endpoint("repetido", "1236"),
            endpoint("repetido", "1237"),
        ];
        entries.extend((0..10000).map(|_| endpoint("repetido", "1236")));
        entries.push(endpoint("independiente", "1238"));
        let servers = Servers::from_acp(&json!(entries), true);
        assert_eq!(servers.session_names(), vec!["independiente"]);
        assert!(!servers.has_preview());
        assert!(
            Servers::from_acp(&json!([endpoint("independiente", "1238")]), false)
                .session_names()
                .is_empty()
        );
    }

    #[test]
    fn secretos_con_escapes_se_detectan_en_textos_y_claves_decodificados() {
        for secret in [r"ses\demo", "ses\"demo", r"Bearer cred\demo", "ses\tdemo"] {
            let encoded =
                json!({"content":[{"type":"text","text":format!("prefijo {secret}")}]}).to_string();
            let decoded: Value = serde_json::from_str(&encoded).unwrap();
            assert!(contains_private(&decoded, secret));
            let mut keyed = json!({});
            keyed[secret] = json!([1]);
            assert!(contains_private(&keyed, secret));
            assert!(!contains_private(
                &json!({"content":[{"type":"text","text":"café 🧭"}]}),
                secret
            ));
        }
    }

    #[test]
    fn respuestas_ausentes_o_mal_tipadas_no_confirman_una_operacion() {
        for (method, reply) in [
            ("tools/list", json!({})),
            ("tools/call", json!({})),
            ("tools/list", json!({"tools":[{"name":"demo"}]})),
            ("tools/list", json!({"tools":[],"nextCursor":3})),
            ("tools/call", json!({"content":[{"type":"text","text":42}]})),
            ("tools/call", json!({"content":[],"isError":"false"})),
            ("tools/call", json!({"content":[],"structuredContent":[]})),
        ] {
            assert!(validate_reply(method, &reply).is_err(), "{method}: {reply}");
        }
        for (method, reply) in [
            (
                "tools/list",
                json!({"tools":[{"name":"demo","inputSchema":{"type":"object"}}],"nextCursor":"siguiente"}),
            ),
            (
                "tools/call",
                json!({"content":[{"type":"text","text":"café 🧭"}],"isError":false}),
            ),
            ("tools/call", json!({"content":[],"isError":true})),
            (
                "tools/call",
                json!({"content":[],"structuredContent":{"demo":1}}),
            ),
        ] {
            assert!(validate_reply(method, &reply).is_ok(), "{method}: {reply}");
        }
    }
}
