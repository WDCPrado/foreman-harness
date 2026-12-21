use super::compare;
use serde_json::{json, Value};

const ADDITION: &str = "AYUDA_PRIVADA_FH040";
const PROMPT_NORMAL: &str = "PROMPT_NORMAL_PRIVADO_FH040";
const PROMPT_RARE: &str = "PROMPT_RARO_PRIVADO_FH040";

fn targets() -> Vec<(String, String)> {
    vec![
        ("codex".into(), "modelo-c".into()),
        ("claude".into(), "modelo-a".into()),
    ]
}
fn cases() -> Vec<Value> {
    vec![
        json!({"prompt": PROMPT_NORMAL, "expect": {"secreto_normal": [7, true]}}),
        json!({"prompt": PROMPT_RARE, "expect": "RESPUESTA_RARA_PRIVADA_FH040", "rare": true}),
    ]
}
fn answers(score: usize) -> String {
    let c = cases();
    serde_json::to_string(&vec![
        if score >= 1 {
            c[0]["expect"].clone()
        } else {
            json!("incorrecto")
        },
        if score >= 2 {
            c[1]["expect"].clone()
        } else {
            json!(null)
        },
    ])
    .unwrap()
}

// Modelo por tabla de decisión, sin objetivo de optimización.
// Las filas y columnas son (con, sin): 00,01,02,10,11,12,20,21,22.
// Cada celda es una decisión calculada a mano para dos clientes y dos casos.
const SCORES: [(usize, usize); 9] = [
    (0, 0),
    (0, 1),
    (0, 2),
    (1, 0),
    (1, 1),
    (1, 2),
    (2, 0),
    (2, 1),
    (2, 2),
];
const DECISIONS: [[&str; 9]; 9] = [
    [
        "revise", "revise", "revise", "revise", "revise", "revise", "revise", "revise", "revise",
    ],
    [
        "revise", "revise", "revise", "revise", "revise", "revise", "revise", "revise", "revise",
    ],
    [
        "revise", "revise", "retire", "revise", "revise", "retire", "revise", "revise", "retire",
    ],
    [
        "revise", "revise", "revise", "revise", "revise", "revise", "revise", "revise", "revise",
    ],
    [
        "revise", "revise", "revise", "revise", "revise", "revise", "revise", "revise", "revise",
    ],
    [
        "revise", "revise", "retire", "revise", "revise", "retire", "revise", "revise", "retire",
    ],
    [
        "revise", "revise", "revise", "revise", "revise", "revise", "keep", "keep", "keep",
    ],
    [
        "revise", "revise", "revise", "revise", "revise", "revise", "keep", "keep", "keep",
    ],
    [
        "revise", "revise", "retire", "revise", "revise", "retire", "keep", "keep", "retire",
    ],
];
fn restricciones(decision: &str, active: &Value, report: &Value) -> Vec<&'static str> {
    let mut errors = vec![];
    if report["decision"] != decision {
        errors.push("la decisión debe corresponder a la evidencia de ambos clientes");
    }
    if report["active"] != *active {
        errors.push("solo una mejora conservada puede activar clientes");
    }
    errors
}
fn run(scores: &[(usize, usize)]) -> Value {
    let ts = targets();
    compare(&ts, &cases(), ADDITION, &mut |client, model, prompt| {
        let index = ts
            .iter()
            .position(|(c, m)| c == client && m == model)
            .unwrap();
        let (with, without) = scores[index];
        Ok(answers(if prompt.contains(ADDITION) {
            with
        } else {
            without
        }))
    })
}
fn assert_observe(report: &Value) {
    assert_eq!(
        restricciones("observe", &json!([]), report),
        Vec::<&str>::new()
    );
}

#[test]
fn modelo_comparacion_con_evidencia_completa_y_activacion_restringida() {
    let valid = json!({"decision":"keep","active":["claude"]});
    if restricciones("keep", &json!(["claude"]), &valid) != Vec::<&str>::new() {
        panic!("modelo inválido: el ejemplo factible fue rechazado");
    }
    let invalid = json!({"decision":"retire","active":["codex"]});
    if restricciones("keep", &json!(["claude"]), &invalid)
        != vec![
            "la decisión debe corresponder a la evidencia de ambos clientes",
            "solo una mejora conservada puede activar clientes",
        ]
    {
        panic!("modelo inválido: no detecta las dos restricciones violadas");
    }
}

#[test]
fn las_81_combinaciones_respetan_la_tabla_incluidas_regresiones_y_empates() {
    for (i, a) in SCORES.iter().enumerate() {
        for (j, b) in SCORES.iter().enumerate() {
            let decision = DECISIONS[i][j];
            let active = if decision == "keep" {
                targets()
                    .iter()
                    .zip([a, b])
                    .filter(|(_, (w, n))| w > n)
                    .map(|((client, _), _)| client.clone())
                    .collect::<Vec<_>>()
            } else {
                vec![]
            };
            let report = run(&[*a, *b]);
            assert_eq!(
                restricciones(decision, &json!(active), &report),
                Vec::<&str>::new(),
                "puntajes {a:?} / {b:?}: {report}"
            );
            assert_eq!(
                report,
                json!({"decision":decision,"active":active,"results":[
                    {"client":"codex","model":"modelo-c","with":a.0,"without":a.1},
                    {"client":"claude","model":"modelo-a","with":b.0,"without":b.1},
                ]})
            );
        }
    }
}

#[test]
fn conserva_solo_el_cliente_que_mejora_incluso_si_el_otro_ya_resolvia_todo() {
    assert_eq!(
        run(&[(2, 2), (2, 1)]),
        json!({"decision":"keep","active":["claude"],"results":[
            {"client":"codex","model":"modelo-c","with":2,"without":2},
            {"client":"claude","model":"modelo-a","with":2,"without":1},
        ]})
    );
}

#[test]
fn agrupa_prompts_en_orden_una_vez_por_variante_sin_enviar_expect() {
    let ts = targets();
    let mut calls = vec![];
    let report = compare(&ts, &cases(), ADDITION, &mut |client, model, prompt| {
        calls.push((client.to_owned(), model.to_owned(), prompt.to_owned()));
        Ok(answers(if prompt.contains(ADDITION) { 2 } else { 1 }))
    });
    assert_eq!(report["decision"], "keep");
    assert_eq!(calls.len(), 4);
    for (client, model) in ts {
        let variants: Vec<_> = calls
            .iter()
            .filter(|(c, m, _)| *c == client && *m == model)
            .collect();
        assert_eq!(variants.len(), 2);
        assert_eq!(
            variants
                .iter()
                .filter(|(_, _, p)| p.contains(ADDITION))
                .count(),
            1
        );
        for (_, _, prompt) in variants {
            assert!(prompt.find(PROMPT_NORMAL).unwrap() < prompt.find(PROMPT_RARE).unwrap());
            assert_eq!(prompt.matches(PROMPT_NORMAL).count(), 1);
            assert_eq!(prompt.matches(PROMPT_RARE).count(), 1);
            for secret in [
                "secreto_normal",
                "RESPUESTA_RARA_PRIVADA_FH040",
                "\"expect\"",
            ] {
                assert!(
                    !prompt.contains(secret),
                    "se envió una respuesta esperada al generador"
                );
            }
        }
    }
}

#[test]
fn fallar_solo_el_caso_raro_impide_conservar_la_ayuda() {
    assert_eq!(run(&[(1, 0), (2, 1)])["decision"], "revise");
}

#[test]
fn compara_valores_json_exactos_sin_confundir_texto_con_numero_ni_orden_del_array() {
    let cs = vec![
        json!({"prompt":"normal","expect":7}),
        json!({"prompt":"raro","expect":[1,2],"rare":true}),
    ];
    let report = compare(&targets(), &cs, ADDITION, &mut |_, _, _| {
        Ok("[\"7\",[2,1]]".into())
    });
    assert_eq!(
        report,
        json!({"decision":"revise","active":[],"results":[
            {"client":"codex","model":"modelo-c","with":0,"without":0},
            {"client":"claude","model":"modelo-a","with":0,"without":0},
        ]})
    );
}

#[test]
fn objetos_json_equivalentes_no_dependen_del_orden_de_las_claves() {
    let cs = vec![
        json!({"prompt":"normal","expect":{"a":1,"b":2}}),
        json!({"prompt":"raro","expect":null,"rare":true}),
    ];
    let report = compare(&targets(), &cs, ADDITION, &mut |_, _, _| {
        Ok(r#"[{"b":2,"a":1},null]"#.into())
    });
    assert_eq!(report["decision"], "retire");
    for row in report["results"].as_array().unwrap() {
        assert_eq!(row["with"], 2);
        assert_eq!(row["without"], 2);
    }
}

#[test]
fn cada_modelo_conserva_sus_puntajes_y_active_no_duplica_clientes() {
    let ts = vec![
        ("codex".into(), "c1".into()),
        ("codex".into(), "c2".into()),
        ("claude".into(), "a1".into()),
    ];
    let report = compare(&ts, &cases(), ADDITION, &mut |_, model, prompt| {
        Ok(answers(if prompt.contains(ADDITION) || model == "a1" {
            2
        } else if model == "c1" {
            0
        } else {
            1
        }))
    });
    assert_eq!(
        report,
        json!({"decision":"keep","active":["codex"],"results":[
            {"client":"codex","model":"c1","with":2,"without":0},
            {"client":"codex","model":"c2","with":2,"without":1},
            {"client":"claude","model":"a1","with":2,"without":2},
        ]})
    );
}

#[test]
fn una_regresion_en_otro_modelo_impide_activar_un_cliente_que_mejora() {
    let ts = vec![
        ("codex".into(), "c1".into()),
        ("codex".into(), "c2".into()),
        ("claude".into(), "a1".into()),
    ];
    let report = compare(&ts, &cases(), ADDITION, &mut |_, model, prompt| {
        Ok(answers(if model == "c2" && prompt.contains(ADDITION) {
            1
        } else if model == "c1" && !prompt.contains(ADDITION) {
            0
        } else {
            2
        }))
    });
    assert_eq!(
        restricciones("revise", &json!([]), &report),
        Vec::<&str>::new()
    );
}

#[test]
fn falta_de_un_cli_o_de_targets_no_permite_concluir() {
    for ts in [
        vec![],
        vec![
            ("codex".into(), "c1".into()),
            ("claude".into(), String::new()),
        ],
        vec![
            ("claude".into(), "a1".into()),
            ("codex".into(), String::new()),
        ],
    ] {
        assert_observe(&compare(&ts, &cases(), ADDITION, &mut |_, _, _| {
            Ok(answers(2))
        }));
    }
}

#[test]
fn sin_casos_o_sin_evidencia_normal_y_rara_se_observa() {
    for cs in [vec![], vec![cases()[0].clone()], vec![cases()[1].clone()]] {
        let response = serde_json::to_string(
            &cs.iter()
                .map(|case| case["expect"].clone())
                .collect::<Vec<_>>(),
        )
        .unwrap();
        assert_observe(&compare(&targets(), &cs, ADDITION, &mut |_, _, _| {
            Ok(response.clone())
        }));
    }
}

#[test]
fn respuestas_invalidas_incluso_en_una_sola_variante_obligan_a_observar() {
    for invalid in [
        "no-json",
        "{}",
        "null",
        "[]",
        "[1]",
        "[1,2,3]",
        "```json\n[1,2]\n```",
        "[1,2] texto",
    ] {
        for broken_call in 0..4 {
            let mut count = 0;
            let report = compare(&targets(), &cases(), ADDITION, &mut |_, _, prompt| {
                let bad = count == broken_call;
                count += 1;
                Ok(if bad {
                    invalid.into()
                } else {
                    answers(if prompt.contains(ADDITION) { 2 } else { 1 })
                })
            });
            assert_observe(&report);
        }
    }
}

#[test]
fn un_error_parcial_nunca_se_convierte_en_keep_retire_o_revise() {
    for broken_call in 0..4 {
        let mut count = 0;
        let report = compare(&targets(), &cases(), ADDITION, &mut |_, _, prompt| {
            let bad = count == broken_call;
            count += 1;
            if bad {
                anyhow::bail!("ERROR_PRIVADO_FH040 /home/willy/token=PRIVADO");
            }
            Ok(answers(if prompt.contains(ADDITION) { 2 } else { 1 }))
        });
        assert_observe(&report);
        assert!(!report.to_string().contains("ERROR_PRIVADO_FH040"));
        assert!(!report.to_string().contains("/home/willy"));
        assert!(!report.to_string().contains("token=PRIVADO"));
    }
}

#[test]
fn reporte_no_revela_prompts_ayuda_respuestas_ni_texto_invalido() {
    for (response, decision) in [
        (answers(2), "retire"),
        ("SALIDA_PRIVADA_FH040".into(), "observe"),
    ] {
        let report = compare(&targets(), &cases(), ADDITION, &mut |_, _, _| {
            Ok(response.clone())
        });
        assert_eq!(
            restricciones(decision, &json!([]), &report),
            Vec::<&str>::new()
        );
        let serialized = report.to_string();
        for secret in [
            ADDITION,
            PROMPT_NORMAL,
            PROMPT_RARE,
            "secreto_normal",
            "RESPUESTA_RARA_PRIVADA_FH040",
            "SALIDA_PRIVADA_FH040",
        ] {
            assert!(
                !serialized.contains(secret),
                "el reporte revela datos de la evaluación"
            );
        }
    }
}

#[test]
fn un_perfil_de_un_solo_cliente_se_evalua_en_ese_cliente() {
    let report = compare(
        &[("codex".into(), "c1".into())],
        &cases(),
        ADDITION,
        &mut |_, _, p| Ok(answers(if p.contains(ADDITION) { 2 } else { 1 })),
    );
    assert_eq!(report["active"], json!(["codex"]));
}

#[test]
fn la_comparacion_entrega_los_mismos_datos_y_distingue_errores_sin_revelar_respuestas() {
    let mut inputs = cases();
    inputs[0]["input"] = json!({"valor":"DATO_DE_PRUEBA"});
    inputs[0]["response"] = json!({"simulada":"SOLO_CALCULO_LOCAL"});
    let r = compare(&targets(), &inputs, ADDITION, &mut |_, _, prompt| {
        assert!(prompt.contains("DATO_DE_PRUEBA"));
        assert!(!prompt.contains("SOLO_CALCULO_LOCAL"));
        if prompt.contains(ADDITION) {
            return Ok("sin formato".into());
        }
        anyhow::bail!("mensaje reservado")
    });
    assert_eq!(r["results"][0]["withoutError"], "client_error");
    assert_eq!(r["results"][0]["withError"], "invalid_response");
    assert_observe(&r);
}

#[test]
fn una_primera_prueba_incompleta_conserva_la_herramienta_instalada() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    std::fs::set_permissions(home, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    let dir = home.join("domains/finance/evals");
    std::fs::create_dir_all(&dir)?;
    let mut record = json!({"plan":{"kind":"tool","domain":"finance","name":"cash-flow"},"targets":[],"result":{"decision":"observe"},"fingerprint":"demo","active":[]});
    let path = dir.join("tool-cash-flow.json");
    std::fs::write(&path, record.to_string())?;
    assert!(super::allows_tool(home, "finance", "cash-flow", "claude")?);
    record["approved_cases"] = json!(cases());
    std::fs::write(&path, record.to_string())?;
    assert!(!super::allows_tool(home, "finance", "cash-flow", "claude")?);
    Ok(())
}
