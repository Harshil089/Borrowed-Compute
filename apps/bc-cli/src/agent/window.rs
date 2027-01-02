//! How much a model server holds: what it says about itself before a turn, and what it
//! says when a prompt did not fit. Assuming a size is not safe: Ollama runs 4,096 tokens on
//! a computer without a big GPU and cuts a longer prompt without saying so.
//!
//! Everything read here comes from the server and is not trusted: sizes are held to a
//! sane range and decide only how much of the conversation is sent.

use std::time::Duration;

use serde_json::{json, Value};

/// The context assumed when neither the person nor the server names one.
pub const DEFAULT_TOKENS: usize = 8192;

/// What a server said it holds, in its own tokens.
#[derive(Debug, Default, PartialEq)]
pub struct Window {
    pub tokens: usize,
    /// An Ollama server: it is told the size with each prompt (`num_ctx`).
    pub ollama: bool,
    /// It refuses a prompt that does not fit, so it can be left to say when one does not.
    /// A gateway that only names a size may cut the prompt without saying so.
    pub refuses: bool,
}

/// A size a server can be believed about.
fn sane(v: &Value) -> Option<usize> {
    v.as_u64().filter(|n| (256..=1 << 24).contains(n)).map(|n| n as usize)
}

/// The JSON a lookup is answered with, if any; `Err` when the server does not answer at
/// all, and asking it more is no use.
async fn json_of(req: reqwest::RequestBuilder, wait: Duration) -> reqwest::Result<Option<Value>> {
    let resp = req.timeout(wait).send().await?;
    if !resp.status().is_success() {
        return Ok(None);
    }
    Ok(resp.json().await.ok())
}

/// Asks the server at `url` what `model` holds there. `asked` is the person's setting
/// (0 for none): an Ollama server is given it, others only hold it to less than theirs.
/// `None` when the server says nothing, or cannot be reached. `wait` is the most each
/// lookup may take; they are answered from memory, so it is short.
pub async fn probe(client: &reqwest::Client, url: &str, model: &str, asked: usize, wait: Duration) -> Option<Window> {
    let base = url.trim().trim_end_matches('/');
    let root = base.strip_suffix("/v1").unwrap_or(base);
    let less = |server: usize| if asked == 0 { server } else { asked.min(server) };

    // Ollama.
    if let Some(show) = json_of(client.post(format!("{root}/api/show")).json(&json!({ "model": model })), wait).await.ok()?.filter(|v| v["model_info"].is_object()) {
        let most = show["model_info"].as_object().and_then(|m| m.iter().find(|(k, _)| k.ends_with(".context_length"))).and_then(|(_, v)| sane(v));
        let tokens = if asked > 0 {
            asked
        } else if let Some(n) = show["parameters"].as_str().and_then(num_ctx) {
            n
        } else {
            // What it is loaded with now, so another program's larger setting stays.
            let ps = json_of(client.get(format!("{root}/api/ps")), wait).await.ok().flatten().unwrap_or_default();
            let tagged = format!("{model}:latest");
            let loaded = ps["models"].as_array().into_iter().flatten().find(|m| m["name"] == model || m["name"] == tagged.as_str()).and_then(|m| sane(&m["context_length"]));
            loaded.unwrap_or(0).max(DEFAULT_TOKENS)
        };
        return Some(Window { tokens: tokens.min(most.unwrap_or(usize::MAX)), ollama: true, refuses: true });
    }
    // llama.cpp's server: the context of one of its slots. The model is named for its
    // router mode, which serves several.
    if let Some(props) = json_of(client.get(format!("{root}/props")).query(&[("model", model)]), wait).await.ok()? {
        if let Some(n) = sane(&props["default_generation_settings"]["n_ctx"]) {
            return Some(Window { tokens: less(n), ollama: false, refuses: true });
        }
    }
    // vLLM names it in its model list, as do some gateways under other keys.
    let list = json_of(client.get(format!("{root}/v1/models")), wait).await.ok()??;
    let m = list["data"].as_array()?.iter().find(|m| m["id"] == model)?;
    let n = ["max_model_len", "context_length", "max_context_length"].iter().find_map(|k| sane(&m[*k]))?;
    Some(Window { tokens: less(n), ollama: false, refuses: m["max_model_len"].is_number() })
}

/// `num_ctx` of an Ollama model's parameters (`/api/show`: one `name value` a line).
fn num_ctx(parameters: &str) -> Option<usize> {
    parameters.lines().find_map(|l| l.trim().strip_prefix("num_ctx")?.trim().parse::<u64>().ok()).and_then(|n| sane(&json!(n)))
}

/// A prompt the server would not take because it is longer than the model's context. The
/// agent cuts the conversation down and asks again.
#[derive(Debug, Default)]
pub struct Overflow {
    /// The prompt's size and the context's, in the server's tokens, where it says.
    pub prompt: Option<usize>,
    pub context: Option<usize>,
    pub message: String,
}

impl std::fmt::Display for Overflow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "this message and what it needs are longer than the model's context; shorten it or start a new conversation. The server said: {}", self.message)
    }
}

impl std::error::Error for Overflow {}

/// Reads an error answer as an [`Overflow`], if it is one: llama.cpp, Ollama, vLLM and
/// LM Studio all name the context and say it was passed, each in its own words.
pub fn overflow(status: u16, body: &str) -> Option<Overflow> {
    let low = body.to_lowercase();
    let passed = ["exceed", "longer than", "maximum context length", "overflow", "too long"].iter().any(|w| low.contains(w));
    if !(matches!(status, 400 | 413 | 422 | 500) && low.contains("context") && passed) {
        return None;
    }
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    // "request (2111 tokens) exceeds the available context size (2048 tokens)" (Ollama).
    let said: Vec<usize> = low.split('(').skip(1).filter_map(|p| p.split_once(" tokens)")?.0.parse().ok()).collect();
    let sized = |n: usize| sane(&json!(n));
    let pair = (said.len() == 2).then(|| (sized(said[0]), sized(said[1])));
    Some(Overflow {
        prompt: sane(&v["error"]["n_prompt_tokens"]).or(pair.and_then(|p| p.0)),
        context: sane(&v["error"]["n_ctx"]).or(pair.and_then(|p| p.1)),
        message: super::format::clip(body.trim(), 300),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A stand-in server that answers each path with `routes`' JSON, and 404 otherwise.
    pub(crate) async fn server(routes: &'static [(&'static str, &'static str)]) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap();
                let path = String::from_utf8_lossy(&buf[..n]).split_whitespace().nth(1).unwrap_or_default().split('?').next().unwrap_or_default().to_string();
                let (status, body) = routes.iter().find(|r| r.0 == path).map_or(("404 Not Found", "{}"), |r| ("200 OK", r.1));
                let _ = sock.write_all(format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
            }
        });
        url
    }

    async fn asked(routes: &'static [(&'static str, &'static str)], asked: usize) -> Option<Window> {
        let url = server(routes).await;
        probe(&reqwest::Client::new(), &format!("{url}/v1"), "m", asked, Duration::from_secs(5)).await
    }

    const SHOW: (&str, &str) = ("/api/show", r#"{"model_info":{"qwen3.context_length":40960},"parameters":"stop \"<|im_end|>\""}"#);

    #[tokio::test]
    async fn each_server_says_its_context_its_own_way() {
        let ollama = |tokens| Some(Window { tokens, ollama: true, refuses: true });
        let other = |tokens| Some(Window { tokens, ollama: false, refuses: true });
        assert_eq!(asked(&[SHOW], 0).await, ollama(DEFAULT_TOKENS));
        assert_eq!(asked(&[SHOW], 20_000).await, ollama(20_000));
        assert_eq!(asked(&[SHOW], 100_000).await, ollama(40_960));
        const LOADED: (&str, &str) = ("/api/ps", r#"{"models":[{"name":"m:latest","context_length":32768}]}"#);
        assert_eq!(asked(&[SHOW, LOADED], 0).await, ollama(32_768));
        const SET: &[(&str, &str)] = &[("/api/show", r#"{"model_info":{},"parameters":"num_ctx                        4096\ntop_k 20"}"#)];
        assert_eq!(asked(SET, 0).await, ollama(4096));
        const LLAMACPP: &[(&str, &str)] = &[("/props", r#"{"default_generation_settings":{"n_ctx":4096}}"#)];
        assert_eq!(asked(LLAMACPP, 0).await, other(4096));
        assert_eq!(asked(LLAMACPP, 16_000).await, other(4096));
        assert_eq!(asked(LLAMACPP, 2048).await, other(2048));
        const VLLM: &[(&str, &str)] = &[("/v1/models", r#"{"data":[{"id":"other","max_model_len":512},{"id":"m","max_model_len":32768}]}"#)];
        assert_eq!(asked(VLLM, 0).await, other(32_768));
        const GATEWAY: &[(&str, &str)] = &[("/v1/models", r#"{"data":[{"id":"m","context_length":32768}]}"#)];
        assert_eq!(asked(GATEWAY, 0).await, Some(Window { tokens: 32_768, ollama: false, refuses: false }));
        // Servers that say nothing, or nothing believable.
        assert_eq!(asked(&[("/v1/models", r#"{"data":[{"id":"m"}]}"#)], 0).await, None);
        assert_eq!(asked(&[("/props", r#"{"default_generation_settings":{"n_ctx":0}}"#)], 0).await, None);
        assert_eq!(probe(&reqwest::Client::new(), "http://127.0.0.1:1", "m", 0, Duration::from_secs(5)).await, None);
    }

    #[test]
    fn overflow_is_told_from_other_errors() {
        let llama = overflow(400, r#"{"error":{"code":400,"message":"request (9001 tokens) exceeds the available context size (8192 tokens), try increasing it","type":"exceed_context_size_error","n_prompt_tokens":9001,"n_ctx":8192}}"#).unwrap();
        assert_eq!((llama.prompt, llama.context), (Some(9001), Some(8192)));
        let ollama = overflow(400, r#"{"error":"request (2111 tokens) exceeds the available context size (2048 tokens), try increasing it"}"#).unwrap();
        assert_eq!((ollama.prompt, ollama.context), (Some(2111), Some(2048)));
        let long = overflow(400, r#"{"error":"the prompt is longer than the context length currently available to the model; shorten the prompt"}"#).unwrap();
        assert_eq!((long.prompt, long.context), (None, None));
        assert!(overflow(400, "This model's maximum context length is 8192 tokens. However, you requested 9000 tokens.").is_some());
        let absurd = overflow(400, "request (99999999999 tokens) exceeds the available context size (0 tokens)").unwrap();
        assert_eq!((absurd.prompt, absurd.context), (None, None));
        assert!(overflow(400, r#"{"error":"model not found"}"#).is_none());
        assert!(overflow(503, "context canceled: timeout exceeded").is_none());
    }
}
