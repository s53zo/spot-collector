use super::*;
use serde_json::{json, Value};
use std::io::BufRead;
fn fields(d: Decision) -> Value {
    json!({"reason":d.reason,"basis":d.basis,"held":d.held,"output":d.output,"call":d.call,
 "frequency":d.hz,"candidate":d.candidate,"call_support":d.call_support,"support":d.support,
 "required":d.required,"occupant":d.occupant,"occupant_support":d.occupant_support})
}
#[test]
#[ignore = "run with python3 compare_reference.py"]
fn python_decisions() {
    let f = std::fs::File::open(std::env::var("SPOT_TRACE").unwrap()).unwrap();
    let mut engines = HashMap::<u64, Engine>::new();
    let mut cases = HashSet::new();
    let mut errors = 0;
    let mut total = 0;
    for line in std::io::BufReader::new(f).lines() {
        let v: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = v["id"].as_u64().unwrap();
        let t = v["now"].as_f64().unwrap();
        cases.insert(v["test"].clone());
        total += 1;
        if !v["cfg"].is_null() {
            let config: Config = serde_json::from_value(v["cfg"].clone()).unwrap();
            engines
                .entry(id)
                .or_insert_with(|| Engine::new(config.clone()).unwrap())
                .cfg = config.clone();
        }
        let e = engines.get_mut(&id).unwrap();
        if v["clear"] == true {
            e.repeats.discard(|_, _| true)
        }
        let got = if let Some(source) = v["reset"].as_str() {
            e.reset(source, t);
            continue;
        } else if let Some(force) = v["drain"].as_bool() {
            Value::Array(
                e.drain(t, force)
                    .into_iter()
                    .map(|(o, d)| json!([o.source, o.raw, fields(d)]))
                    .collect(),
            )
        } else {
            let bytes: Vec<u8> = serde_json::from_value(v["line"].clone()).unwrap();
            fields(e.process(
                v["source"].as_str().unwrap(),
                serde_json::from_value(v["role"].clone()).unwrap(),
                &bytes,
                t,
                v["history"] == true,
            ))
        };
        if !equivalent(&got, &v["expected"]) {
            errors += 1;
            if errors <= 12 {
                eprintln!(
                    "event {total}, {} expected {} got {got}",
                    v["test"], v["expected"]
                )
            }
        }
    }
    eprintln!(
        "{total} events across {} engines and {} test cases",
        engines.len(),
        cases.len()
    );
    assert!(total > 0);
    assert_eq!(errors, 0)
}
fn equivalent(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| equivalent(a, b))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, a)| y.get(k).is_some_and(|b| equivalent(a, b)))
        }
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        _ => a == b,
    }
}
