//! Cálculos puros: sin red, archivos, ejecución ni contenido en los errores.
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Map, Value};

pub fn run(tool: &str, input: &Value, limit: usize) -> Result<Value> {
    ensure!(limit > 0, "El límite debe ser positivo");
    match tool {
        "cash-flow" => cash_flow(input, limit.min(1000)),
        "check-schedule" => check_schedule(input, limit.min(200)),
        "diff-stat" => diff_stat(input, limit.min(2000)),
        _ => bail!("Herramienta local desconocida"),
    }
}

fn fields<'a>(input: &'a Value, names: &[&str]) -> Result<&'a Map<String, Value>> {
    let object = input.as_object().context("Se requiere un objeto")?;
    ensure!(
        object.len() == names.len() && names.iter().all(|key| object.contains_key(*key)),
        "Campos ausentes o adicionales"
    );
    Ok(object)
}

pub fn preview(tool: &str, input: &Value, limit: usize) -> Result<String> {
    Ok(match tool {
        "cash-flow" => {
            let (currency, _, entries) = cash_input(input, limit)?;
            format!(
                "Calcular el flujo local de {} movimientos en {currency}",
                entries.len()
            )
        }
        "check-schedule" => format!(
            "Comprobar solapamientos en {} citas locales",
            schedule_input(input, limit)?.len()
        ),
        "diff-stat" => format!(
            "Contar cambios de un parche local de {} líneas",
            patch_input(input, limit)?.len()
        ),
        _ => bail!("Herramienta local desconocida"),
    })
}

fn cash_input(input: &Value, limit: usize) -> Result<(&str, i64, &[Value])> {
    let object = fields(input, &["currency", "opening", "entries"])?;
    let currency = object["currency"].as_str().context("Moneda inválida")?;
    ensure!(
        currency.len() == 3 && currency.bytes().all(|b| b.is_ascii_uppercase()),
        "La moneda debe tener tres mayúsculas ASCII"
    );
    let opening = object["opening"]
        .as_i64()
        .context("Apertura debe ser i64")?;
    let entries = object["entries"]
        .as_array()
        .context("Se requiere entries")?;
    ensure!(
        !entries.is_empty() && entries.len() <= limit,
        "Cantidad de entradas inválida"
    );
    ensure!(
        entries.iter().all(Value::is_i64),
        "Cada entrada debe ser i64"
    );
    Ok((currency, opening, entries))
}

fn cash_flow(input: &Value, limit: usize) -> Result<Value> {
    let (currency, opening, entries) = cash_input(input, limit)?;
    let (mut income, mut expenses) = (0_i64, 0_i64);
    for entry in entries {
        let value = entry.as_i64().context("Cada entrada debe ser i64")?;
        if value >= 0 {
            income = income
                .checked_add(value)
                .context("Desbordamiento de ingresos")?;
        } else {
            expenses = expenses
                .checked_add(value.checked_neg().context("Gasto fuera de i64")?)
                .context("Desbordamiento de gastos")?;
        }
    }
    let net = income
        .checked_sub(expenses)
        .context("Desbordamiento del neto")?;
    let closing = opening
        .checked_add(net)
        .context("Desbordamiento del cierre")?;
    Ok(json!({"currency":currency,"income":income,"expenses":expenses,"net":net,"closing":closing}))
}

fn minute(value: &Value) -> Result<u16> {
    let text = value.as_str().context("Hora inválida")?;
    let b = text.as_bytes();
    ensure!(
        b.len() == 5 && b[2] == b':' && [0, 1, 3, 4].iter().all(|&i| b[i].is_ascii_digit()),
        "Hora debe ser HH:MM"
    );
    let hour = u16::from(b[0] - b'0') * 10 + u16::from(b[1] - b'0');
    let minute = u16::from(b[3] - b'0') * 10 + u16::from(b[4] - b'0');
    ensure!(hour < 24 && minute < 60, "Hora fuera del día");
    Ok(hour * 60 + minute)
}

fn schedule_input(input: &Value, limit: usize) -> Result<Vec<(u16, u16)>> {
    let object = fields(input, &["slots"])?;
    let slots = object["slots"].as_array().context("Se requiere slots")?;
    ensure!(
        !slots.is_empty() && slots.len() <= limit,
        "Cantidad de citas inválida"
    );
    let mut intervals = Vec::with_capacity(slots.len());
    for slot in slots {
        let object = fields(slot, &["start", "end"])?;
        let (start, end) = (minute(&object["start"])?, minute(&object["end"])?);
        ensure!(
            end > start,
            "El fin debe ser posterior al inicio, el mismo día"
        );
        intervals.push((start, end));
    }
    Ok(intervals)
}
fn check_schedule(input: &Value, limit: usize) -> Result<Value> {
    let intervals = schedule_input(input, limit)?;
    let mut conflicts = 0;
    for (index, &(start, end)) in intervals.iter().enumerate() {
        for &(other_start, other_end) in &intervals[index + 1..] {
            if start < other_end && other_start < end {
                conflicts += 1;
            }
        }
    }
    Ok(json!({"count":intervals.len(),"conflicts":conflicts}))
}

fn patch_input(input: &Value, limit: usize) -> Result<Vec<&str>> {
    let object = fields(input, &["patch"])?;
    let patch = object["patch"]
        .as_str()
        .context("Se requiere patch de texto")?;
    ensure!(!patch.contains('\0'), "Parche binario no permitido");
    let mut lines = Vec::new();
    for line in patch.lines() {
        ensure!(lines.len() < limit, "Parche excede el límite de líneas");
        lines.push(line);
    }
    ensure!(!lines.is_empty(), "Falta el parche");
    Ok(lines)
}
fn diff_stat(input: &Value, limit: usize) -> Result<Value> {
    let lines = patch_input(input, limit)?;
    let mut pos = 0;
    if lines
        .first()
        .is_some_and(|line| line.starts_with("diff --git "))
    {
        ensure!(
            lines[0].split_whitespace().count() == 4,
            "Encabezado ambiguo"
        );
        pos += 1;
        if let Some(mode) = lines.get(pos).and_then(|s| {
            s.strip_prefix("new file mode ")
                .or_else(|| s.strip_prefix("deleted file mode "))
        }) {
            ensure!(
                mode.len() == 6 && mode.bytes().all(|b| matches!(b, b'0'..=b'7')),
                "Modo de archivo inválido"
            );
            pos += 1;
        }
        if lines
            .get(pos)
            .is_some_and(|line| line.starts_with("index "))
        {
            pos += 1;
        }
        ensure!(
            lines.get(pos).is_some_and(|line| line.starts_with("--- ")),
            "Falta encabezado unificado"
        );
    }
    if lines.get(pos).is_some_and(|line| line.starts_with("--- ")) {
        ensure!(
            lines[pos].len() > 4
                && lines
                    .get(pos + 1)
                    .is_some_and(|line| line.starts_with("+++ ") && line.len() > 4),
            "Encabezado unificado incompleto"
        );
        pos += 2;
    }
    let header = regex::Regex::new(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(?: .*)?$")?;
    let (mut added, mut removed, mut hunks) = (0_usize, 0_usize, 0);
    while pos < lines.len() {
        let captures = header
            .captures(lines[pos])
            .context("Se requiere un hunk unificado")?;
        let mut ranges = [0_usize; 2];
        for (index, start_group) in [1, 3].into_iter().enumerate() {
            let start: usize = captures[start_group]
                .parse()
                .context("Inicio de hunk inválido")?;
            let count = captures
                .get(start_group + 1)
                .map_or(Ok(1), |m| m.as_str().parse::<usize>())
                .context("Conteo de hunk inválido")?;
            ensure!(start > 0 || count == 0, "Inicio de hunk inválido");
            ensure!(
                count <= limit && start.checked_add(count).is_some(),
                "Rango de hunk inválido"
            );
            ranges[index] = count;
        }
        pos += 1;
        let mut marker_allowed = false;
        while pos < lines.len() {
            let line = lines[pos];
            if line == "\\ No newline at end of file" {
                ensure!(marker_allowed, "Marcador de fin ambiguo");
                marker_allowed = false;
                pos += 1;
                continue;
            }
            if ranges == [0, 0] {
                break;
            }
            let (old, new) = match line.as_bytes().first() {
                Some(b' ') => (1, 1),
                Some(b'-') => {
                    removed += 1;
                    (1, 0)
                }
                Some(b'+') => {
                    added += 1;
                    (0, 1)
                }
                _ => bail!("Contenido de hunk inválido"),
            };
            ranges[0] = ranges[0]
                .checked_sub(old)
                .context("Conteo anterior inexacto")?;
            ranges[1] = ranges[1]
                .checked_sub(new)
                .context("Conteo nuevo inexacto")?;
            marker_allowed = true;
            pos += 1;
        }
        ensure!(ranges == [0, 0], "Hunk incompleto");
        hunks += 1;
    }
    ensure!(hunks > 0, "Se requiere al menos un hunk");
    Ok(json!({"added":added,"removed":removed}))
}

#[cfg(test)]
mod tests {
    use super::*;
    // Fórmula cerrada: ingreso - gasto = neto; apertura + neto = cierre.
    #[test]
    fn formula_caja_conserva_unidades_no_redondas() {
        let result = run(
            "cash-flow",
            &json!({"currency":"CLP","opening":-17,"entries":[403,-101,0]}),
            3,
        )
        .unwrap();
        assert_eq!(
            result,
            json!({"currency":"CLP","income":403,"expenses":101,"net":302,"closing":285})
        );
    }
    #[test]
    fn caja_rechaza_overflow_y_cualquier_dato_adicional() {
        for input in [
            json!({"currency":"CLP","opening":i64::MAX,"entries":[1]}),
            json!({"currency":"CLP","opening":0,"entries":[i64::MIN]}),
            json!({"currency":"CLP","opening":0,"entries":[i64::MAX,1,-1]}),
            json!({"currency":"CLP","opening":0,"entries":[-i64::MAX,-1]}),
            json!({"currency":"CLP","opening":i64::MIN,"entries":[-1]}),
            json!({"currency":"CLP","opening":0,"entries":[1],"private":"dato"}),
            json!({"currency":"CLP","opening":0,"entries":[1.0]}),
        ] {
            assert!(run("cash-flow", &input, 1000).is_err());
        }
    }
    // Tabla de umbrales: cero rechaza; igual al tope admite; tope + 1 rechaza.
    #[test]
    fn limites_locales_nunca_amplian_los_maximos_basicos() {
        for (tool, key, item, maximum) in [
            ("cash-flow", "entries", json!(0), 1000),
            (
                "check-schedule",
                "slots",
                json!({"start":"00:00","end":"00:01"}),
                200,
            ),
        ] {
            for (count, limit, valid) in [
                (0, maximum, false),
                (2, 0, false),
                (2, 1, false),
                (2, 2, true),
                (maximum, usize::MAX, true),
                (maximum + 1, usize::MAX, false),
            ] {
                let mut input = if tool == "cash-flow" {
                    json!({"currency":"CLP","opening":0})
                } else {
                    json!({})
                };
                input[key] = json!(vec![item.clone(); count]);
                assert_eq!(run(tool, &input, limit).is_ok(), valid);
            }
        }
        let input = json!({"patch":"@@ -1 +1 @@\n-a\n+b\n"});
        assert!(run("diff-stat", &input, 2).is_err());
        assert_eq!(
            run("diff-stat", &input, 3).unwrap(),
            json!({"added":1,"removed":1})
        );
        for (count, valid) in [(1999, true), (2000, false)] {
            let patch = format!("@@ -0,0 +1,{count} @@\n{}", "+x\n".repeat(count));
            assert_eq!(
                run("diff-stat", &json!({"patch":patch}), usize::MAX).is_ok(),
                valid
            );
        }
    }
    #[test]
    fn agenda_cuenta_pares_y_es_invariante_al_orden() {
        let mut slots = vec![
            json!({"start":"09:00","end":"10:00"}),
            json!({"start":"09:15","end":"09:45"}),
            json!({"start":"09:30","end":"11:00"}),
        ];
        let expected = json!({"count":3,"conflicts":3});
        assert_eq!(
            run("check-schedule", &json!({"slots":slots}), 200).unwrap(),
            expected
        );
        slots.reverse();
        assert_eq!(
            run("check-schedule", &json!({"slots":slots}), 200).unwrap(),
            expected
        );
        for (start, end) in [
            ("9:00", "10:00"),
            ("24:00", "24:01"),
            ("09:60", "10:00"),
            ("23:00", "01:00"),
            ("10:00", "10:00"),
        ] {
            assert!(run(
                "check-schedule",
                &json!({"slots":[{"start":start,"end":end}]}),
                200
            )
            .is_err());
        }
    }
    #[test]
    fn diff_rechaza_ambiguedad_y_cuenta_solo_contenido() {
        for patch in [
            "",
            "+inventado\n",
            "Binary files a/x and b/x differ\n",
            "@@ -1 +1 @@\n-a\n",
            "@@ -1 +1 @@\n-a\n+b\n+c\n",
            "--- a\n+++ b\n@@ -1 +1 @@\n-a\n+b\n--- c\n+++ d\n@@ -1 +1 @@\n-c\n+d\n",
            "@@ -1 +1 @@\n-a\0\n+b\n",
        ] {
            assert!(run("diff-stat", &json!({"patch":patch}), 2000).is_err());
        }
        let patch = "diff --git a/x b/x\nindex abc..def 100644\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n contexto\n-viejo\n+nuevo\n\\ No newline at end of file\n@@ -5 +5,2 @@ función\n-fin\n+uno\n+dos\n";
        assert_eq!(
            run("diff-stat", &json!({"patch":patch}), 2000).unwrap(),
            json!({"added":3,"removed":2})
        );
    }
}
