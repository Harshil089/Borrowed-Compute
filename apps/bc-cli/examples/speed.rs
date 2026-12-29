//! Prefill and decode speed of a catalog model on this computer, through the same path the
//! agent uses (`sidle agent eval --mesh`): `cargo run --release -p bc-cli --example speed -- qwen3-0.6b`.

use std::time::Instant;

use anyhow::Result;
use bc_infer::Sampling;
use bc_mesh::llm::Cached;

#[tokio::main]
async fn main() -> Result<()> {
    let name = std::env::args().nth(1).unwrap_or_else(|| "qwen3-0.6b".into());
    let rounds: usize = std::env::args().nth(2).and_then(|r| r.parse().ok()).unwrap_or(3);
    let endpoint = bc_net::bind(iroh::SecretKey::generate(), bc_net::NetConfig::default()).await?;
    // `mesh`: a second device in this process, over the network stack, given part of the model.
    let mut targets = Vec::new();
    let mut include = Vec::new();
    if std::env::args().nth(4).as_deref() == Some("mesh") {
        let ep = bc_net::bind(iroh::SecretKey::generate(), bc_net::NetConfig::default()).await?;
        let cid = endpoint.id();
        let host = bc_mesh::stage::Host::new(ep.clone(), std::sync::Arc::new(move |id: &iroh::EndpointId| *id == cid), Some(bc_mesh::engine::factory()));
        let accept = ep.clone();
        tokio::spawn(async move {
            while let Some(incoming) = accept.accept().await {
                let host = host.clone();
                tokio::spawn(async move {
                    if let Ok(conn) = incoming.await {
                        let _ = host.serve(conn).await;
                    }
                });
            }
        });
        targets.push(("lender".to_string(), ep.addr()));
        include.push("lender".to_string());
    }
    let loaded = Instant::now();
    let s = bc_cli::mesh::Session::start(endpoint, targets, &name, bc_mesh::plan::Goal::Latency, Some("none"), include, |_| {}).await?;
    for (i, p) in s.layout().await.iter().enumerate() {
        eprintln!("pipeline {i}: {:?}", p);
    }
    eprintln!("{name}: loaded in {:.1} s", loaded.elapsed().as_secs_f64());
    let llm = s.llm.clone();
    let lines: usize = std::env::args().nth(3).and_then(|r| r.parse().ok()).unwrap_or(90);
    let notes: String = (0..lines).map(|i| format!("Note {i}: device {} in room {} ran job {} for {} minutes and used {} GB.\n", i * 7 % 13, i % 9, i * 31 % 101, i % 17 + 3, i % 5 + 1)).collect();
    // Each request starts differently, so none reuses another's prompt.
    let prompt = |tag: &str| llm.tokenizer.encode(&llm.tokenizer.chat_prompt(&[("user".into(), format!("Request {tag}.\n{notes}\nWrite a long, detailed report on these notes, room by room."))]));
    let sampled = Sampling { temperature: 0.7, top_p: 0.8, seed: 1, allow: None };
    let greedy = Sampling::default();
    let max = 160;
    for round in 0..=rounds {
        for (label, sampling) in [("sampled", sampled), ("greedy", greedy)] {
            let mut cache = Cached::default();
            let p = prompt(&format!("{round} {label}"));
            let (_, st) = llm.generate_cached(&mut cache, &p, max, sampling, |_| {}).await?;
            let prefill = st.prompt_tokens as f64 / (st.first_token_ms / 1000.0);
            let decode = (st.generated.saturating_sub(1)) as f64 / ((st.total_ms - st.first_token_ms) / 1000.0);
            // An agent's next step: the history held, a short tool result added.
            let mut next = cache.held().to_vec();
            next.extend(llm.tokenizer.encode("\nTool result: 42 rows changed.\n"));
            let (_, st2) = llm.generate_cached(&mut cache, &next, 32, sampling, |_| {}).await?;
            // A new conversation that starts the same way (the agent's system prompt).
            let (_, st3) = llm.generate_cached(&mut Cached::default(), &p, 1, sampling, |_| {}).await?;
            let tag = if round == 0 { "warmup" } else { "" };
            println!(
                "{name} {label:7} prefill {:4} tok {prefill:7.1} tok/s | decode {:3} tok {decode:6.1} tok/s | next step {} new tok, first token {:.0} ms | same prompt, new chat: first token {:.0} ms {tag}",
                st.prompt_tokens, st.generated, st2.prompt_tokens - st2.cached_tokens, st2.first_token_ms, st3.first_token_ms
            );
        }
    }
    Ok(())
}
