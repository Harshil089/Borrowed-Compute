//! Rust reads a reply as the Python the model was trained and tested with did. The linker
//! cases always run; the model cases need its files, in the folder `BC_CRAB_MODEL` names.

use bc_crab::link::{ambiguous, link, mark, norm, Computer};
use bc_crab::read::Reader;
use serde_json::Value;

fn cases(part: &str) -> Vec<Value> {
    let all: Value = serde_json::from_str(include_str!("parity.json")).unwrap();
    all[part].as_array().unwrap().clone()
}

fn computers(case: &Value) -> Vec<Computer> {
    serde_json::from_value(case["computers"].clone()).unwrap()
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap()
}

#[test]
fn links_as_python_does() {
    let mut wrong = Vec::new();
    for case in cases("linker") {
        let (reply, pcs) = (text(&case["reply"]), computers(&case));
        let spans = link(reply, &pcs);
        let got = serde_json::json!({
            "normalized": norm(reply),
            "spans": spans.iter().map(|s| serde_json::json!({ "start_char": s.start, "end_char": s.end, "computers": s.computers, "plural": s.plural })).collect::<Vec<_>>(),
            "ambiguous": ambiguous(&spans),
            "intent_text": mark(reply, &spans, None),
            "pc_texts": (0..pcs.len()).map(|i| mark(reply, &spans, Some(i))).collect::<Vec<_>>(),
        });
        for (key, value) in got.as_object().unwrap() {
            if &case[key] != value {
                wrong.push(format!("{reply:?} {key}: {value} not {}", case[key]));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
#[ignore = "needs the model's files: BC_CRAB_MODEL=<folder> cargo test -p bc-crab -- --ignored"]
fn answers_as_python_does() {
    let dir = std::env::var("BC_CRAB_MODEL").expect("BC_CRAB_MODEL names the model's folder");
    let mut reader = Reader::load(dir.as_ref()).unwrap();
    let (mut wrong, mut drift) = (Vec::new(), 0f32);
    for case in cases("understood") {
        let got = serde_json::to_value(reader.understand(text(&case["asked"]), text(&case["text"])).unwrap()).unwrap();
        for head in ["topic", "use", "priority", "confirm", "size"] {
            drift = drift.max((got[head]["confidence"].as_f64().unwrap() - case[head]["confidence"].as_f64().unwrap()).abs() as f32);
            if got[head]["label"] != case[head]["label"] {
                wrong.push(format!("{} {head}: {} not {}", case["text"], got[head]["label"], case[head]["label"]));
            }
        }
    }
    let full = cases("computers");
    for case in &full {
        let pcs = computers(case);
        let got = reader.computers(text(&case["reply"]), &pcs).unwrap();
        let outcome = &case["outcome"];
        let (intent, names) = (text(&outcome["intent"]), outcome.get("use").cloned().unwrap_or_else(|| serde_json::json!([])));
        let mut used: Vec<&str> = got.used.iter().map(|&i| pcs[i].name.as_str()).collect();
        used.sort_unstable();
        if got.intent != intent || serde_json::json!(used) != names {
            wrong.push(format!("{}: {} {used:?} not {outcome}", case["reply"], got.intent));
        }
        drift = drift.max((got.confidence - case["confidence"].as_f64().unwrap() as f32).abs());
    }
    println!("largest confidence difference from Python: {drift:.3}");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
