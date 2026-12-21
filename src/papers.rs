//! Metadatos públicos de Crossref. El parseo y la validación no usan red.
use anyhow::{anyhow, ensure, Result};
use serde_json::{json, Value};
use std::{collections::HashSet, time::Duration};

const QUERY_LIMIT: usize = 160;
const RESPONSE_LIMIT: u64 = 256 * 1024;

/// Solo acepta una consulta explícita; `response` pertenece al evaluador offline.
pub fn query(input: &Value, limit: usize) -> Result<&str> {
    ensure!(
        limit > 0 && limit <= QUERY_LIMIT,
        "Límite de consulta inválido"
    );
    let object = input
        .as_object()
        .ok_or_else(|| anyhow!("Entrada inválida"))?;
    ensure!(
        object.len() == 1 && object.contains_key("query"),
        "Campos de consulta inválidos"
    );
    let text = object["query"]
        .as_str()
        .ok_or_else(|| anyhow!("Consulta inválida"))?;
    ensure!(
        !text.trim().is_empty()
            && text.chars().count() <= limit
            && !text.chars().any(char::is_control),
        "Consulta vacía, demasiado larga o con caracteres de control"
    );
    Ok(text)
}

/// No hereda proxy, credenciales, certificados del sistema ni URLs del cliente.
pub fn search(text: &str) -> Result<Value> {
    // Revalidación para quienes llamen esta función sin pasar por `query`.
    query(&json!({"query": text}), QUERY_LIMIT)?;
    let agent = ureq::Agent::config_builder()
        .proxy(None)
        .https_only(true)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(15)))
        .max_response_header_size(16 * 1024)
        .user_agent("Foreman/0.3 (public metadata)")
        .build()
        .new_agent();
    // `query` codifica los parámetros; nunca se concatena texto a la URL.
    let mut response = agent
        .get("https://api.crossref.org/works")
        .query("query.title", text)
        .query("rows", "5")
        .query("select", "DOI,title,published")
        .header("Accept", "application/json")
        .call()
        .map_err(|_| anyhow!("No se pudo consultar Crossref"))?;
    ensure!(
        response.status().is_success(),
        "Crossref no entregó una respuesta válida"
    );
    let bytes = response
        .body_mut()
        .with_config()
        .limit(RESPONSE_LIMIT)
        .read_to_vec()
        .map_err(|_| anyhow!("No se pudo leer la respuesta acotada de Crossref"))?;
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|_| anyhow!("Crossref entregó JSON inválido"))?;
    parse(&value)
}

/// Conserva hasta cinco publicaciones distintas; ignora registros incompletos.
pub fn parse(response: &Value) -> Result<Value> {
    let items = response
        .pointer("/message/items")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("Respuesta de Crossref inválida"))?;
    let mut papers = Vec::new();
    let mut seen = HashSet::new();
    for item in items {
        let Some(doi) = item
            .get("DOI")
            .and_then(Value::as_str)
            .filter(|doi| valid_doi(doi))
        else {
            continue;
        };
        let Some(title) = item
            .pointer("/title/0")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| {
                !t.is_empty() && t.chars().count() <= 2000 && !t.chars().any(char::is_control)
            })
        else {
            continue;
        };
        let Some(year) = item
            .pointer("/published/date-parts/0/0")
            .and_then(Value::as_u64)
            .filter(|y| (1..=9999).contains(y))
        else {
            continue;
        };
        if !seen.insert(doi.to_ascii_lowercase()) {
            continue;
        }
        papers.push(json!({"title": title, "doi": doi, "year": year, "url": doi_url(doi)}));
        if papers.len() == 5 {
            break;
        }
    }
    Ok(json!({"papers": papers}))
}

fn valid_doi(doi: &str) -> bool {
    let Some((prefix, suffix)) = doi.split_once('/') else {
        return false;
    };
    let Some(registrant) = prefix.strip_prefix("10.") else {
        return false;
    };
    (4..=9).contains(&registrant.len())
        && registrant.bytes().all(|b| b.is_ascii_digit())
        && !suffix.is_empty()
        && suffix != "."
        && suffix != ".."
        && doi.len() <= 2048
        && doi
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'<' | b'>' | b'"' | b'\'' | b'\\'))
}

fn doi_url(doi: &str) -> String {
    let (prefix, suffix) = doi.split_once('/').expect("DOI validado");
    let mut url = format!("https://doi.org/{prefix}/");
    for byte in suffix.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            url.push(char::from(byte));
        } else {
            use std::fmt::Write;
            write!(&mut url, "%{byte:02X}").expect("Escribir en String");
        }
    }
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    // Tabla: consulta única, pública, no vacía, sin controles, máximo básico
    // y local (incluidos los bordes). Respuesta: DOI único y URL del host fijo.
    fn restricciones_salida(result: &Value) -> Vec<&'static str> {
        let mut errors = Vec::new();
        let papers = result["papers"].as_array().unwrap();
        if papers.len() > 5 {
            errors.push("Máximo cinco publicaciones");
        }
        let mut dois = HashSet::new();
        for paper in papers {
            if !dois.insert(paper["doi"].as_str().unwrap().to_ascii_lowercase()) {
                errors.push("DOI repetido");
            }
            if !paper["url"]
                .as_str()
                .unwrap()
                .starts_with("https://doi.org/10.")
            {
                errors.push("Host DOI fijo");
            }
        }
        errors
    }

    #[test]
    fn modelo_metadatos_detecta_duplicados_y_host_ajeno() {
        let valid = json!({"papers":[{"doi":"10.1234/a","url":"https://doi.org/10.1234/a"}]});
        assert_eq!(restricciones_salida(&valid), Vec::<&str>::new());
        let invalid = json!({"papers":[{"doi":"10.1234/a","url":"https://evil.test/a"},{"doi":"10.1234/A","url":"https://doi.org/10.1234/A"}]});
        assert_eq!(
            restricciones_salida(&invalid),
            ["Host DOI fijo", "DOI repetido"]
        );
    }

    #[test]
    fn consulta_respeta_ambos_limites_y_rechaza_extras_sin_filtrar_texto() {
        for (input, limit, accepted) in [
            (json!({"query":"machine learning"}), 160, true),
            (json!({"query":"á".repeat(160)}), 160, true),
            (json!({"query":"a".repeat(161)}), 160, false),
            (json!({"query":"abcd"}), 4, true),
            (json!({"query":"abcde"}), 4, false),
            (json!({"query":"a"}), 161, false),
            (json!({"query":"a"}), 0, false),
            (json!({"query":"  "}), 160, false),
            (json!({"query":"privado\n"}), 160, false),
            (json!({"query":42}), 160, false),
            (json!({"query":"x","response":{}}), 160, false),
            (json!({"query":"x","url":"https://evil.test"}), 160, false),
        ] {
            assert_eq!(query(&input, limit).is_ok(), accepted);
        }
        let error = query(&json!({"query":"secreto\n"}), 160)
            .unwrap_err()
            .to_string();
        assert!(!error.contains("secreto"));
    }

    #[test]
    fn parsea_fecha_deduplica_doi_y_descarta_registros_incompletos() {
        let response = json!({"message":{"items":[
            {"DOI":"10.1234/AbC","title":["Estudio público"],"published":{"date-parts":[[2024,3,2]]},"URL":"https://evil.test"},
            {"DOI":"10.1234/abc","title":["Duplicado"],"published":{"date-parts":[[2025]]}},
            {"DOI":"10.1234/b","title":["Sin año"]},
            {"DOI":"10.1234/c","title":[],"published":{"date-parts":[[2020]]}},
            {"DOI":"https://evil.test","title":["Ajeno"],"published":{"date-parts":[[2020]]}}
        ]}});
        let result = parse(&response).unwrap();
        assert_eq!(restricciones_salida(&result), Vec::<&str>::new());
        assert_eq!(
            result,
            json!({"papers":[{"title":"Estudio público","doi":"10.1234/AbC","year":2024,"url":"https://doi.org/10.1234/AbC"}]})
        );
        assert!(parse(&json!({"message":{"items":null}})).is_err());
        assert_eq!(
            parse(&json!({"message":{"items":[]}})).unwrap(),
            json!({"papers":[]})
        );
    }

    #[test]
    fn limita_cinco_resultados_y_codifica_componentes_del_enlace() {
        let items: Vec<_> = (0..20).map(|n| json!({"DOI":format!("10.1234/{n}?x#y/z%"),"title":[format!("Título {n}")],"published":{"date-parts":[[2026]]}})).collect();
        let result = parse(&json!({"message":{"items":items}})).unwrap();
        assert_eq!(restricciones_salida(&result), Vec::<&str>::new());
        assert_eq!(result["papers"].as_array().unwrap().len(), 5);
        assert_eq!(
            result["papers"][0]["url"],
            "https://doi.org/10.1234/0%3Fx%23y%2Fz%25"
        );
        for doi in [
            "10.1234/..",
            "10.1234/a\nb",
            "10.1234/<script>",
            "10.1234/",
            "10.x/a",
            "10.123/a",
        ] {
            assert!(!valid_doi(doi));
        }
    }
}
