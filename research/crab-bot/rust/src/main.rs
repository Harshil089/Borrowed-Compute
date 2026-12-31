use ort::{session::Session, value::Tensor};
use std::time::Instant;
use tokenizers::Tokenizer;
fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let dir = std::env::args().nth(1).unwrap();
    let t0 = Instant::now();
    let tok = Tokenizer::from_file(format!("{dir}/ft_ft_bge/tokenizer.json"))?;
    let mut s = Session::builder()?.with_intra_threads(2).map_err(|e| e.to_string())?.commit_from_file(format!("{dir}/bot_int8.onnx"))?;
    println!("load_ms {:.0}", t0.elapsed().as_secs_f64() * 1000.0);
    let mut ms = Vec::new();
    for i in 0..200 {
        let t = Instant::now();
        let e = tok.encode(("Which computers may I use?", "not the laptop, the fan is already screaming, use whatever else"), true)?;
        let n = e.get_ids().len();
        let f = |v: &[u32]| Tensor::from_array(([1, n], v.iter().map(|&x| x as i64).collect::<Vec<_>>()));
        let out = s.run(ort::inputs!["input_ids" => f(e.get_ids())?, "attention_mask" => f(e.get_attention_mask())?, "token_type_ids" => f(e.get_type_ids())?])?;
        let (_, l) = out["logits"].try_extract_tensor::<f32>()?;
        if i == 0 { println!("labels {} tokens {n}", l.len()); }
        ms.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    ms.sort_by(f64::total_cmp);
    println!("p50_ms {:.1} p95_ms {:.1}", ms[100], ms[190]);
    for l in std::fs::read_to_string("/proc/self/status")?.lines().filter(|l| l.starts_with("VmHWM") || l.starts_with("VmRSS")) { println!("{l}"); }
    Ok(())
}
