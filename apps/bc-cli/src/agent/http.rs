//! A model on an OpenAI-compatible server (Ollama, LM Studio, llama.cpp's server, vLLM),
//! for when no model runs on the Mesh page. The agent lays out its prompt in the model's
//! chat format with a byte-level vocabulary ([`Tokenizer::byte_level`]) and sends it as
//! text to `/v1/completions`, which every one of those servers takes; the server keeps
//! its own prompt cache, so the agent's append-only prompts reuse it the same way.
//! Ollama gets the same prompt at `/api/generate`, which its `/v1/completions` is a wrapper
//! of, because only there can the context size be set and a prompt that does not fit be
//! refused. How much each server holds is in [`super::window`].
//! No wait on the server is open-ended: Stop ends it, and so does a server silent too long.
//! A brief failure (a lost connection or a 5xx answer) is tried again after a wait.

use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use bc_infer::tokenizer::Template;
use bc_infer::Tokenizer;
use bc_mesh::llm::{Cached, Stats};
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::window::{self, Overflow};

/// Where the model is, as the person set it on the Agent page.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelServer {
    /// Such as `http://127.0.0.1:11434/v1` (Ollama) or `http://127.0.0.1:1234/v1`.
    pub url: String,
    /// The server's name for the model, such as `qwen3:8b`.
    pub model: String,
    /// The model's context in its own tokens; 0 takes what the server says, else 8,192.
    #[serde(default)]
    pub context: usize,
}

impl ModelServer {
    pub fn is_set(&self) -> bool {
        !self.url.trim().is_empty() && !self.model.trim().is_empty()
    }

    fn completions(&self) -> String {
        let base = self.url.trim().trim_end_matches('/');
        let base = if base.ends_with("/v1") { base.to_string() } else { format!("{base}/v1") };
        format!("{base}/completions")
    }

    fn ollama_generate(&self) -> String {
        let base = self.url.trim().trim_end_matches('/');
        format!("{}/api/generate", base.strip_suffix("/v1").unwrap_or(base))
    }
}

/// A byte token is about this share of a real one, so a context counted in real tokens
/// holds this many times as many byte tokens; kept low so the count errs on the safe side.
/// Dense text (numbers, code) has fewer, and [`HttpBrain`] lowers its count once it sees.
const BYTES_PER_TOKEN: usize = 3;
/// What plain prose comes to, and the most it does. A server that refuses what does not fit
/// is sent as much as this before anything is cut, until its own counts say otherwise.
const LIKELY_BYTES_PER_TOKEN: usize = 4;
const PROSE_BYTES_PER_TOKEN: usize = 5;
/// How long a lookup of what the server holds may take, and one asked again after it failed.
const LOOKUP: Duration = Duration::from_secs(5);
const SLOW_LOOKUP: Duration = Duration::from_secs(30);
/// A prompt of at least this many tokens shows how many bytes its tokens hold; in a
/// shorter one, what the server's template adds counts for too much.
const TELLING_TOKENS: usize = 1000;

/// A token is at least a byte, so a prompt has no more tokens than bytes, but for what the
/// server's template adds to it.
const TEMPLATE_TOKENS: usize = 512;

/// How long a server may take to send its first text: it may load the model first, and then
/// reads the whole prompt, which on a computer without a big GPU takes minutes.
const FIRST_TOKEN_WAIT: Duration = Duration::from_secs(10 * 60);
/// How long it may then send nothing before its answer is given up.
const NEXT_TOKEN_WAIT: Duration = Duration::from_secs(2 * 60);
/// How often a wait on the server looks for Stop.
const STOP_CHECK: Duration = Duration::from_millis(100);

/// The wait before the first retry; each one after is twice as long, up to 16 times.
const RETRY_WAIT: Duration = Duration::from_millis(500);
/// How often a failed request is sent again.
const RETRIES: u32 = 4;
/// A server that answers 503 is usually still loading its model, so it is asked for longer,
/// and no request is sent again once this long has passed.
const LOADING_WAIT: Duration = Duration::from_secs(2 * 60);

/// A failure that may pass by itself, before any of the answer arrived.
#[derive(Debug)]
struct Brief {
    why: String,
    loading: bool,
}

/// A connection lost with part of the answer already passed on: only a caller that can take
/// that part back may ask again.
#[derive(Debug)]
struct Cut(String);

impl std::fmt::Display for Brief {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

impl std::fmt::Display for Cut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Brief {}
impl std::error::Error for Cut {}

fn brief(why: String) -> anyhow::Error {
    Brief { why, loading: false }.into()
}

/// `fut`'s output, or `None` once `stopped`, or an error saying `silent` at `deadline`.
/// Dropping `fut` then ends its request.
async fn within<T>(fut: impl Future<Output = T>, deadline: Instant, stopped: &(dyn Fn() -> bool + Send + Sync), silent: &str) -> Result<Option<T>> {
    tokio::pin!(fut);
    loop {
        if stopped() {
            return Ok(None);
        }
        tokio::select! {
            out = &mut fut => return Ok(Some(out)),
            _ = tokio::time::sleep(STOP_CHECK) => if Instant::now() >= deadline {
                bail!("{silent}");
            }
        }
    }
}

/// A length of time as a person would say it.
fn spoken(d: Duration) -> String {
    match d.as_secs() {
        s if s >= 120 && s % 60 == 0 => format!("{} minutes", s / 60),
        s if s >= 1 => format!("{s} seconds"),
        _ => format!("{} ms", d.as_millis()),
    }
}

pub struct HttpBrain {
    server: ModelServer,
    tk: Tokenizer,
    client: reqwest::Client,
    first_wait: Duration,
    next_wait: Duration,
    retry_wait: Duration,
    loading_wait: Duration,
    /// The context in the server's tokens.
    window: AtomicUsize,
    /// Bytes a token as the server counted them, in thousandths; 0 until it has.
    ratio: AtomicUsize,
    /// `num_ctx` for an Ollama server; 0 for any other.
    num_ctx: AtomicUsize,
    /// The server refuses a prompt that does not fit, never cuts it.
    refuses: AtomicBool,
    /// The server said nothing about itself when last asked: it is asked again before the
    /// next request, so an Ollama that was busy is not left to cut prompts.
    unknown: AtomicBool,
}

impl HttpBrain {
    pub fn new(server: ModelServer) -> Result<Self> {
        if !server.is_set() {
            bail!("set the model server's address and model name first");
        }
        let name = server.model.to_lowercase();
        // Llama 3 models use their own format; Hermes builds on Llama but speaks ChatML,
        // as Qwen and most others do.
        let template = if name.contains("llama") && !name.contains("hermes") { Template::Llama3 } else { Template::ChatMl };
        let client = reqwest::Client::builder().connect_timeout(std::time::Duration::from_secs(10)).build()?;
        let window = AtomicUsize::new(if server.context == 0 { window::DEFAULT_TOKENS } else { server.context });
        Ok(HttpBrain { server, tk: Tokenizer::byte_level(template), client, first_wait: FIRST_TOKEN_WAIT, next_wait: NEXT_TOKEN_WAIT, retry_wait: RETRY_WAIT, loading_wait: LOADING_WAIT, window, ratio: AtomicUsize::new(0), num_ctx: AtomicUsize::new(0), refuses: AtomicBool::new(false), unknown: AtomicBool::new(false) })
    }

    fn stops(&self) -> Vec<&'static str> {
        match self.tk.template {
            Template::Llama3 => vec!["<|eot_id|>"],
            _ => vec!["<|im_end|>", "<|endoftext|>"],
        }
    }

    /// Notes that a prompt of `bytes` was `tokens` to the server: the next ones are
    /// counted by that, as the latest of a conversation says most about it.
    fn measured(&self, bytes: usize, tokens: usize) {
        if tokens >= TELLING_TOKENS {
            self.ratio.store((bytes.saturating_mul(1000) / tokens).clamp(1000, PROSE_BYTES_PER_TOKEN * 1000), Ordering::Relaxed);
        }
    }

    /// Bytes a token to count on, in thousandths: never more than [`BYTES_PER_TOKEN`].
    fn safe_ratio(&self) -> usize {
        match self.ratio.load(Ordering::Relaxed) {
            0 => BYTES_PER_TOKEN * 1000,
            r => r.min(BYTES_PER_TOKEN * 1000),
        }
    }

    /// Asks the server what it holds, and keeps what it says.
    async fn ask(&self, wait: Duration) {
        let s = &self.server;
        let found = window::probe(&self.client, &s.url, &s.model, s.context, wait).await;
        self.unknown.store(found.is_none(), Ordering::Relaxed);
        if let Some(w) = found {
            self.window.store(w.tokens, Ordering::Relaxed);
            self.num_ctx.store(if w.ollama { w.tokens } else { 0 }, Ordering::Relaxed);
            self.refuses.store(w.refuses, Ordering::Relaxed);
        }
    }

    /// Takes in what a refused prompt of `bytes` tells, so [`context`](super::Brain::context)
    /// comes out smaller than that prompt and the agent cuts the conversation down.
    fn overflowed(&self, bytes: usize, over: &Overflow) {
        if let Some(n) = over.context {
            self.window.store(n, Ordering::Relaxed);
        }
        if let Some(n) = over.prompt {
            self.measured(bytes, n);
        }
        // The server gave no numbers, or they do not explain it: a quarter less than was sent.
        if super::Brain::context(self) >= bytes {
            self.window.store((bytes * 750 / self.safe_ratio()).max(1), Ordering::Relaxed);
        }
    }

    /// [`attempt`](Self::attempt), again after a wait while it fails briefly. Stop ends the
    /// waits too.
    async fn send(&self, prompt: &str, max_tokens: usize, stream: bool, calls: bool, stopped: &(dyn Fn() -> bool + Send + Sync), on_text: &mut (dyn FnMut(&str) + Send)) -> Result<(String, Value)> {
        let started = Instant::now();
        let mut tries = 0;
        loop {
            let error = match self.attempt(prompt, max_tokens, stream, calls, stopped, on_text).await {
                Err(e) => e,
                done => return done,
            };
            let Some(failed) = error.downcast_ref::<Brief>() else { return Err(error) };
            let wait = self.retry_wait * (1 << tries.min(4));
            if (tries >= RETRIES && !failed.loading) || started.elapsed() + wait > self.loading_wait {
                let after = spoken(Duration::from_secs(started.elapsed().as_secs()));
                bail!("{failed} (tried {} times over {after}). Check the server, then send your message again.", tries + 1);
            }
            tries += 1;
            if within(tokio::time::sleep(wait), Instant::now() + wait + self.next_wait, stopped, "").await?.is_none() {
                return Ok(Default::default());
            }
        }
    }

    /// Sends `prompt`, streams the text to `on_text`, and gives it with the usage. Once
    /// `stopped`, gives what had arrived.
    async fn attempt(&self, prompt: &str, max_tokens: usize, stream: bool, calls: bool, stopped: &(dyn Fn() -> bool + Send + Sync), on_text: &mut (dyn FnMut(&str) + Send)) -> Result<(String, Value)> {
        let mut stops = self.stops();
        if !calls {
            stops.push("<tool_call>");
        }
        if self.unknown.load(Ordering::Relaxed) && within(self.ask(SLOW_LOOKUP), Instant::now() + SLOW_LOOKUP * 4, stopped, "the model server did not say what it holds").await?.is_none() {
            return Ok(Default::default());
        }
        let num_ctx = self.num_ctx.load(Ordering::Relaxed);
        let mut body = json!({
            "model": self.server.model,
            "prompt": prompt,
            "max_tokens": max_tokens,
            "temperature": 0.7,
            "top_p": 0.8,
            "stream": stream,
            "stop": stops,
            // llama.cpp's server keeps the prompt's cache only when asked.
            "cache_prompt": true,
        });
        let mut url = self.server.completions();
        if num_ctx > 0 {
            body = json!({
                "model": self.server.model,
                "prompt": prompt,
                "stream": stream,
                "options": { "num_ctx": num_ctx, "num_predict": max_tokens, "temperature": 0.7, "top_p": 0.8, "stop": stops },
                // Refused instead of cut from the start, where the instructions are.
                "truncate": false,
            });
            url = self.server.ollama_generate();
        }
        let unanswered = format!("the model server at {url} did not start answering within {}. Check that it is running and that the model has loaded, then send your message again.", spoken(self.first_wait));
        let first_by = Instant::now() + self.first_wait;
        let Some(resp) = within(self.client.post(&url).json(&body).send(), first_by, stopped, &unanswered).await? else { return Ok(Default::default()) };
        let mut resp = match resp {
            Ok(r) => r,
            Err(e) => {
                let again = !e.is_builder() && !e.is_redirect();
                let e = anyhow::Error::new(e).context(format!("cannot reach the model server at {url}"));
                return Err(if again { brief(format!("{e:#}")) } else { e });
            }
        };
        if !resp.status().is_success() {
            let status = resp.status();
            let Some(text) = within(resp.text(), Instant::now() + self.next_wait, stopped, &format!("the model server answered {status}")).await? else { return Ok(Default::default()) };
            let text = text.unwrap_or_default();
            // Ollama can answer a prompt with the refusal of the one before it: numbers that
            // cannot be this prompt's make it a server failure like any other.
            let about_this = |o: &Overflow| o.prompt.is_none_or(|n| n <= prompt.len() + TEMPLATE_TOKENS);
            let stale = match window::overflow(status.as_u16(), &text) {
                Some(over) if about_this(&over) => {
                    self.overflowed(prompt.len(), &over);
                    return Err(over.into());
                }
                over => over.is_some(),
            };
            let why = format!("the model server answered {status}: {}", super::format::clip(&text, 300));
            if stale || status.is_server_error() {
                return Err(Brief { why, loading: status == reqwest::StatusCode::SERVICE_UNAVAILABLE }.into());
            }
            bail!("{why}");
        }
        if !stream {
            let Some(body) = within(resp.bytes(), first_by, stopped, &unanswered).await? else { return Ok(Default::default()) };
            let body = body.map_err(|e| brief(format!("the connection to the model server at {url} was lost: {e}")))?;
            let v: Value = serde_json::from_slice(&body)?;
            if num_ctx > 0 {
                return Ok((v["response"].as_str().unwrap_or_default().to_string(), ollama_usage(&v)));
            }
            let text = v["choices"][0]["text"].as_str().unwrap_or_default().to_string();
            return Ok((text, v["usage"].clone()));
        }
        let (mut text, mut usage, mut pending) = (String::new(), Value::Null, String::new());
        let silent = format!("the model server at {url} stopped in the middle of its answer: nothing for {}. The part it sent was not kept. Check the server, then send your message again.", spoken(self.next_wait));
        // The first text has one deadline; after it, each piece starts the shorter one again.
        let mut started = false;
        let mut next_by = first_by;
        loop {
            let why = if started { &silent } else { &unanswered };
            let Some(chunk) = within(resp.chunk(), next_by, stopped, why).await? else { break };
            let chunk = chunk.map_err(|e| {
                let why = format!("the connection to the model server at {url} was lost in the middle of its answer: {:#}. Check the server, then send your message again", anyhow::Error::new(e));
                if text.is_empty() { brief(why) } else { Cut(why).into() }
            })?;
            let Some(chunk) = chunk else { break };
            if started {
                next_by = Instant::now() + self.next_wait;
            }
            pending.push_str(&String::from_utf8_lossy(&chunk));
            while let Some(end) = pending.find('\n') {
                let line = pending[..end].trim().to_string();
                pending.drain(..=end);
                // Server-sent events, or a JSON object a line from Ollama.
                let data = if num_ctx > 0 { Some(line.as_str()) } else { line.strip_prefix("data:").map(str::trim) };
                let Some(data) = data else { continue };
                if data == "[DONE]" {
                    return Ok((text, usage));
                }
                let Ok(v) = serde_json::from_str::<Value>(data) else { continue };
                if let Some(t) = v["choices"][0]["text"].as_str().or_else(|| v["response"].as_str().filter(|t| !t.is_empty())) {
                    on_text(t);
                    text.push_str(t);
                    if !t.is_empty() {
                        started = true;
                        next_by = Instant::now() + self.next_wait;
                    }
                    // Dropping the response ends the request, and the server's work with it.
                    if stopped() {
                        return Ok((text, usage));
                    }
                }
                if !v["usage"].is_null() {
                    usage = v["usage"].clone();
                }
                if v["done"] == true {
                    return Ok((text, ollama_usage(&v)));
                }
            }
        }
        Ok((text, usage))
    }
}

impl super::Brain for HttpBrain {
    fn tokenizer(&self) -> &Tokenizer {
        &self.tk
    }

    fn context(&self) -> usize {
        self.window.load(Ordering::Relaxed).saturating_mul(self.safe_ratio()) / 1000
    }

    /// A server that refuses is sent what would likely fit: plain text has more bytes a
    /// token than is safe to count on, and cutting by that loses what there was room for.
    fn likely_context(&self) -> usize {
        if !self.refuses.load(Ordering::Relaxed) {
            return self.context();
        }
        let ratio = match self.ratio.load(Ordering::Relaxed) {
            0 => LIKELY_BYTES_PER_TOKEN * 1000,
            r => r,
        };
        self.window.load(Ordering::Relaxed).saturating_mul(ratio) / 1000
    }

    /// The count of one dense message says little about the rest of a prompt, so a server
    /// that refuses is left to judge anything prose could fit.
    fn hard_context(&self) -> usize {
        if !self.refuses.load(Ordering::Relaxed) {
            return self.context();
        }
        self.window.load(Ordering::Relaxed).saturating_mul(PROSE_BYTES_PER_TOKEN)
    }

    /// Asked again each turn: the server may have been restarted with another size.
    fn prepare<'a>(&'a self) -> BoxFuture<'a, ()> {
        Box::pin(self.ask(LOOKUP))
    }

    fn complete<'a>(&'a self, cache: &'a mut Cached, ids: &'a [u32], max: usize, calls: bool, on_text: &'a mut (dyn FnMut(&str) + Send)) -> BoxFuture<'a, Result<(Vec<u32>, Stats)>> {
        Box::pin(async move {
            let started = Instant::now();
            let prompt = self.tk.decode(ids);
            let (text, usage) = self.send(&prompt, (max / BYTES_PER_TOKEN).max(16), true, calls, &|| cache.stopped(), on_text).await?;
            let count = |k: &str| usage[k].as_u64().map(|n| n as usize);
            if let Some(n) = count("prompt_tokens") {
                self.measured(prompt.len(), n);
            }
            let out = self.tk.encode_segment(&text);
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            let stats = Stats {
                prompt_tokens: count("prompt_tokens").unwrap_or(ids.len() / BYTES_PER_TOKEN),
                cached_tokens: usage["prompt_tokens_details"]["cached_tokens"].as_u64().unwrap_or(0) as usize,
                generated: count("completion_tokens").unwrap_or(out.len() / BYTES_PER_TOKEN),
                total_ms: ms,
                ..Default::default()
            };
            Ok((out, stats))
        })
    }

    /// A lost connection is worth asking again once the caller has taken the part back; the
    /// other brief failures were retried where they happened.
    fn recover<'a>(&'a self, error: &'a anyhow::Error) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async move { Ok(error.is::<Cut>()) })
    }

    /// A server's tokens are not this vocabulary's, so it cannot be held to a range: the
    /// first digit it writes is read instead, and anything else counts as no choice.
    fn choose<'a>(&'a self, cache: &'a mut Cached, ids: &'a [u32], range: [u32; 2]) -> BoxFuture<'a, Result<u32>> {
        Box::pin(async move {
            let (text, _) = self.send(&self.tk.decode(ids), 3, false, true, &|| cache.stopped(), &mut |_| {}).await?;
            let digit = text.trim().chars().next().filter(char::is_ascii_digit).context("no number in the answer")?;
            let id = self.tk.token_id(&digit.to_string()).context("no such token")?;
            if !(range[0]..range[1]).contains(&id) {
                bail!("{digit} is not one of the choices");
            }
            Ok(id)
        })
    }
}

/// The counts of Ollama's last line, under the names the other servers use. Its count of
/// written tokens is left out: it has the thought that is thrown away, which its
/// `/v1/completions` never reported in a stream, and a turn's budget is for the answer.
fn ollama_usage(v: &Value) -> Value {
    json!({
        "prompt_tokens": v["prompt_eval_count"],
        "prompt_tokens_details": { "cached_tokens": v["prompt_eval_cached_count"] },
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::agent::Brain;
    use std::sync::Arc;

    /// A stand-in OpenAI-compatible server: one request, answered as `reply` says.
    async fn server(reply: &'static str, stream: bool) -> (String, tokio::task::JoinHandle<String>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 65536];
            loop {
                let n = sock.read(&mut buf).await.unwrap();
                req.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&req).to_string();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let len: usize = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap())).unwrap_or(0);
                    if body.len() >= len {
                        break;
                    }
                }
            }
            let body = if stream {
                format!("data: {{\"choices\":[{{\"text\":\"{reply}\"}}]}}\n\ndata: {{\"choices\":[{{\"text\":\"!\"}}],\"usage\":{{\"prompt_tokens\":12,\"completion_tokens\":3,\"prompt_tokens_details\":{{\"cached_tokens\":10}}}}}}\n\ndata: [DONE]\n\n")
            } else {
                format!("{{\"choices\":[{{\"text\":\"{reply}\"}}]}}")
            };
            let ctype = if stream { "text/event-stream" } else { "application/json" };
            sock.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: {ctype}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            String::from_utf8_lossy(&req).to_string()
        });
        (url, task)
    }

    #[tokio::test]
    async fn a_server_model_answers_in_the_agents_format() {
        let (url, req) = server("Hello", true).await;
        let brain = HttpBrain::new(ModelServer { url, model: "qwen3:8b".into(), context: 0 }).unwrap();
        let tk = brain.tokenizer();
        let ids = tk.encode("<|im_start|>user\nhi<|im_end|>\n<|im_start|>assistant\n");
        let mut shown = String::new();
        let (out, stats) = brain.complete(&mut Cached::default(), &ids, 600, true, &mut |t| shown.push_str(t)).await.unwrap();
        assert_eq!((tk.decode(&out).as_str(), shown.as_str()), ("Hello!", "Hello!"));
        assert_eq!((stats.prompt_tokens, stats.cached_tokens, stats.generated), (12, 10, 3));
        let req = req.await.unwrap();
        assert!(req.starts_with("POST /v1/completions"), "{req}");
        assert!(req.contains(r#""prompt":"<|im_start|>user\nhi<|im_end|>\n<|im_start|>assistant\n""#), "{req}");
        assert!(req.contains(r#""stop":["<|im_end|>","<|endoftext|>"]"#) && req.contains(r#""max_tokens":200"#), "{req}");
        assert_eq!(brain.context(), 8192 * BYTES_PER_TOKEN);
    }

    #[tokio::test]
    async fn an_ollama_server_is_told_its_context_and_not_to_cut() {
        const SHOW: (&str, &str) = ("/api/show", r#"{"model_info":{"qwen3.context_length":40960}}"#);
        const ANSWER: (&str, &str) = ("/api/generate", "{\"response\":\"Hel\",\"done\":false}\n{\"response\":\"lo\",\"done\":false}\n{\"response\":\"\",\"done\":true,\"prompt_eval_count\":12,\"eval_count\":3,\"prompt_eval_cached_count\":10}\n");
        let url = crate::agent::window::tests::server(&[SHOW, ANSWER]).await;
        let brain = HttpBrain::new(ModelServer { url: format!("{url}/v1"), model: "qwen3:8b".into(), context: 16_000 }).unwrap();
        brain.prepare().await;
        assert_eq!((brain.context(), brain.num_ctx.load(Ordering::Relaxed)), (16_000 * BYTES_PER_TOKEN, 16_000));
        let mut shown = String::new();
        let ids = brain.tokenizer().encode("hi");
        let (out, stats) = brain.complete(&mut Cached::default(), &ids, 600, true, &mut |t| shown.push_str(t)).await.unwrap();
        assert_eq!((brain.tokenizer().decode(&out).as_str(), shown.as_str()), ("Hello", "Hello"));
        assert_eq!((stats.prompt_tokens, stats.cached_tokens, stats.generated), (12, 10, 1));
    }

    #[tokio::test]
    async fn a_refused_prompt_leaves_a_context_smaller_than_it() {
        let brain = |context| HttpBrain::new(ModelServer { url: "http://x".into(), model: "m".into(), context }).unwrap();
        // The server's numbers: 12,000 bytes were 6,000 tokens of 4,096.
        let told = brain(0);
        told.overflowed(12_000, &Overflow { prompt: Some(6000), context: Some(4096), ..Default::default() });
        assert_eq!(told.context(), 4096 * 2);
        // No numbers: a quarter less than was sent.
        let silent = brain(0);
        silent.overflowed(12_000, &Overflow::default());
        assert_eq!(silent.context(), 9000);
        // A long prompt that fit shows dense text too; a short one does not count.
        let dense = brain(0);
        dense.measured(900, 600);
        assert_eq!(dense.context(), 8192 * 3);
        dense.measured(9000, 6000);
        assert_eq!((dense.context(), dense.likely_context()), (8192 * 3 / 2, 8192 * 3 / 2));
        // A server that refuses is sent what its own counts say fits, and prose's until then.
        dense.refuses.store(true, Ordering::Relaxed);
        assert_eq!(dense.likely_context(), 8192 * 3 / 2);
        dense.measured(24_000, 6000);
        assert_eq!((dense.context(), dense.likely_context()), (8192 * 3, 8192 * 4));
        // One dense message does not lower what the server is left to judge.
        dense.measured(9000, 6000);
        assert_eq!(dense.hard_context(), 8192 * PROSE_BYTES_PER_TOKEN);
        let fresh = brain(0);
        fresh.refuses.store(true, Ordering::Relaxed);
        assert_eq!((fresh.context(), fresh.likely_context()), (8192 * 3, 8192 * LIKELY_BYTES_PER_TOKEN));
        // Plain text after it counts as such again.
        dense.measured(24_000, 6000);
        assert_eq!(dense.context(), 8192 * 3);
    }

    #[tokio::test]
    async fn a_server_model_picks_by_the_digit_it_writes() {
        let (url, _) = server("3", false).await;
        let brain = HttpBrain::new(ModelServer { url: format!("{url}/v1/"), model: "llama3.1:8b".into(), context: 0 }).unwrap();
        assert_eq!(brain.tokenizer().template, Template::Llama3);
        let one = brain.tokenizer().token_id("1").unwrap();
        assert_eq!(brain.choose(&mut Cached::default(), &[], [one, one + 4]).await.unwrap(), one + 2);
        let (url, _) = server("sure", false).await;
        let brain = HttpBrain::new(ModelServer { url, model: "m".into(), context: 0 }).unwrap();
        assert!(brain.choose(&mut Cached::default(), &[], [one, one + 4]).await.is_err());
        assert!(HttpBrain::new(ModelServer::default()).is_err());
    }

    /// A faulty server: reads each request, writes each part after its delay, then says
    /// nothing more and keeps the connection open.
    pub(crate) async fn faulty(parts: Vec<(u64, String)>) -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            let mut open = Vec::new();
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let _ = sock.read(&mut [0u8; 65536]).await;
                for (ms, part) in &parts {
                    tokio::time::sleep(Duration::from_millis(*ms)).await;
                    let _ = sock.write_all(part.as_bytes()).await;
                }
                open.push(sock);
            }
        });
        (url, task)
    }

    /// A server that gives each request the next of `replies` and hangs up, the last one
    /// again once they run out. Counts the requests.
    async fn flaky(replies: Vec<String>) -> (String, Arc<AtomicUsize>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let _ = sock.read(&mut [0u8; 65536]).await;
                let n = count.fetch_add(1, Ordering::Relaxed);
                let _ = sock.write_all(replies[n.min(replies.len() - 1)].as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });
        (url, asked)
    }

    fn status(code: u16) -> String {
        format!("HTTP/1.1 {code} x\r\ncontent-length: 4\r\nconnection: close\r\n\r\nboom")
    }

    /// A whole streamed answer, and one whose connection ends before it should.
    fn answers(text: &str) -> String {
        format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{}data: [DONE]\n\n", said(text))
    }

    fn cut(body: &str) -> String {
        format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: 9999\r\nconnection: close\r\n\r\n{body}")
    }

    fn retrying(url: String, retry_ms: u64, loading_ms: u64) -> HttpBrain {
        let mut brain = waiting(url, 10_000, 10_000);
        brain.retry_wait = Duration::from_millis(retry_ms);
        brain.loading_wait = Duration::from_millis(loading_ms);
        brain
    }

    #[tokio::test]
    async fn a_brief_failure_is_tried_again() {
        // A 5xx, a hang-up before any answer, and one after the headers but before any text.
        for first in [status(500), String::new(), cut("")] {
            let (url, asked) = flaky(vec![first, answers("Hi")]).await;
            let said = ask(&retrying(url, 1, 60_000), &mut Cached::default()).await.unwrap();
            assert_eq!((said.as_str(), asked.load(Ordering::Relaxed)), ("Hi", 2));
        }
        // A model still loading is asked more often than other failures are.
        let mut replies = vec![status(503); 7];
        replies.push(answers("Loaded"));
        let (url, asked) = flaky(replies).await;
        assert_eq!(ask(&retrying(url, 1, 60_000), &mut Cached::default()).await.unwrap(), "Loaded");
        assert_eq!(asked.load(Ordering::Relaxed), 8);
    }

    #[tokio::test]
    async fn a_failure_that_stays_ends_with_the_reason() {
        let (url, asked) = flaky(vec![status(500)]).await;
        let e = ask(&retrying(url, 1, 60_000), &mut Cached::default()).await.unwrap_err().to_string();
        assert!(e.contains("500") && e.contains("tried 5 times") && e.contains("send your message again"), "{e}");
        assert_eq!(asked.load(Ordering::Relaxed), 5);
        // Still loading when the time for it is up.
        let (url, _) = flaky(vec![status(503)]).await;
        let e = ask(&retrying(url, 20, 100), &mut Cached::default()).await.unwrap_err().to_string();
        assert!(e.contains("503") && e.contains("tried 3 times"), "{e}");
        // A request the server refuses is not a brief failure.
        let (url, asked) = flaky(vec![status(400)]).await;
        assert!(ask(&retrying(url, 1, 60_000), &mut Cached::default()).await.is_err());
        assert_eq!(asked.load(Ordering::Relaxed), 1);
    }

    /// Some servers answer 500 to a prompt that is too long: sending it again cannot help,
    /// so the agent gets it back to cut down.
    #[tokio::test]
    async fn a_refused_prompt_is_not_sent_again_as_it_is() {
        let body = "the prompt exceeds the context size";
        let (url, asked) = flaky(vec![format!("HTTP/1.1 500 x\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len())]).await;
        let e = ask(&retrying(url, 1, 60_000), &mut Cached::default()).await.unwrap_err();
        assert!(e.is::<Overflow>(), "{e:#}");
        assert_eq!(asked.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn the_refusal_of_an_earlier_prompt_is_sent_again() {
        let body = "request (8198 tokens) exceeds the available context size (8192 tokens)";
        for code in [500, 400] {
            let stale = format!("HTTP/1.1 {code} x\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            let (url, asked) = flaky(vec![stale, answers("Hi")]).await;
            let brain = retrying(url, 1, 60_000);
            assert_eq!((ask(&brain, &mut Cached::default()).await.unwrap().as_str(), asked.load(Ordering::Relaxed)), ("Hi", 2));
            assert_eq!(brain.context(), 8192 * BYTES_PER_TOKEN);
        }
    }

    #[tokio::test]
    async fn an_ollama_that_did_not_answer_the_first_lookup_is_asked_again() {
        let whole = |body: &str| format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close\r\n\r\n{body}");
        let show = whole(r#"{"model_info":{},"parameters":"num_ctx 4096"}"#);
        let said = whole("{\"response\":\"Hi\",\"done\":false}\n{\"response\":\"\",\"done\":true}\n");
        // The three lookups fail while it is busy.
        let (url, asked) = flaky(vec![status(503), status(503), status(503), show, said]).await;
        let brain = retrying(url, 1, 60_000);
        brain.prepare().await;
        assert_eq!(ask(&brain, &mut Cached::default()).await.unwrap(), "Hi");
        assert_eq!((brain.num_ctx.load(Ordering::Relaxed), asked.load(Ordering::Relaxed)), (4096, 5));
    }

    #[tokio::test]
    async fn stop_ends_the_wait_before_a_retry() {
        let (url, asked) = flaky(vec![status(500)]).await;
        let brain = retrying(url, 60_000, 600_000);
        let stop = Arc::new(AtomicBool::new(false));
        let mut cache = Cached::default();
        cache.stop_with(stop.clone());
        let press = async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            stop.store(true, Ordering::Relaxed);
        };
        let (said, ()) = tokio::join!(ask(&brain, &mut cache), press);
        assert_eq!((said.unwrap().as_str(), asked.load(Ordering::Relaxed)), ("", 1));
    }

    /// Part of an answer cannot be taken back here, so the caller is left to ask again.
    #[tokio::test]
    async fn a_connection_lost_mid_answer_is_for_the_caller_to_retry() {
        let (url, asked) = flaky(vec![cut(&said("Half"))]).await;
        let brain = retrying(url, 1, 60_000);
        let mut shown = String::new();
        let e = brain.complete(&mut Cached::default(), &[], 60, true, &mut |t| shown.push_str(t)).await.unwrap_err();
        assert_eq!((shown.as_str(), asked.load(Ordering::Relaxed)), ("Half", 1));
        assert!(brain.recover(&e).await.unwrap(), "{e:#}");
        assert!(!brain.recover(&anyhow::anyhow!("other")).await.unwrap());
    }

    const STREAM: &str = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n";

    fn said(text: &str) -> String {
        format!("data: {{\"choices\":[{{\"text\":\"{text}\"}}]}}\n\n")
    }

    fn waiting(url: String, first_ms: u64, next_ms: u64) -> HttpBrain {
        let mut brain = HttpBrain::new(ModelServer { url, model: "m".into(), context: 0 }).unwrap();
        brain.first_wait = Duration::from_millis(first_ms);
        brain.next_wait = Duration::from_millis(next_ms);
        brain
    }

    async fn ask(brain: &HttpBrain, cache: &mut Cached) -> Result<String> {
        let mut shown = String::new();
        let mut on_text = |t: &str| shown.push_str(t);
        let done = brain.complete(cache, &[], 60, true, &mut on_text);
        let (out, _) = tokio::time::timeout(Duration::from_secs(20), done).await.expect("the wait never ended")?;
        assert_eq!(brain.tokenizer().decode(&out), shown);
        Ok(shown)
    }

    #[tokio::test]
    async fn a_server_that_goes_silent_is_given_up_on_with_the_reason() {
        // Never answers; answers with headers only; sends an empty piece only.
        for parts in [vec![], vec![(0, STREAM.to_string())], vec![(0, format!("{STREAM}{}", said("")))]] {
            let (url, _server) = faulty(parts).await;
            let e = ask(&waiting(url, 400, 100), &mut Cached::default()).await.unwrap_err().to_string();
            assert!(e.contains("did not start answering within 400 ms"), "{e}");
        }
        let (url, _server) = faulty(vec![(0, format!("{STREAM}{}", said("Hel")))]).await;
        let e = ask(&waiting(url, 5000, 200), &mut Cached::default()).await.unwrap_err().to_string();
        assert!(e.contains("stopped in the middle of its answer: nothing for 200 ms"), "{e}");
        // An error whose body never ends.
        let (url, _server) = faulty(vec![(0, "HTTP/1.1 500 Oops\r\ncontent-length: 9\r\n\r\n".into())]).await;
        let e = ask(&waiting(url, 5000, 200), &mut Cached::default()).await.unwrap_err().to_string();
        assert!(e.contains("answered 500"), "{e}");
    }

    #[tokio::test]
    async fn a_slow_server_is_waited_for() {
        // The first piece takes longer than the wait between pieces, and the whole answer
        // longer than the wait for the first.
        let mut parts = vec![(0, STREAM.to_string()), (500, said("a"))];
        parts.extend((0..8).map(|_| (100, said("b"))));
        parts.push((0, "data: [DONE]\n\n".into()));
        let (url, _server) = faulty(parts).await;
        assert_eq!(ask(&waiting(url, 900, 400), &mut Cached::default()).await.unwrap(), "abbbbbbbb");
    }

    #[tokio::test]
    async fn stop_ends_a_wait_on_the_server() {
        for (parts, kept) in [(vec![], ""), (vec![(0, STREAM.to_string())], ""), (vec![(0, format!("{STREAM}{}", said("Hel")))], "Hel")] {
            let (url, _server) = faulty(parts).await;
            let brain = waiting(url, 60_000, 60_000);
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let mut cache = Cached::default();
            cache.stop_with(stop.clone());
            let press = tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(300)).await;
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
            });
            let started = Instant::now();
            assert_eq!(ask(&brain, &mut cache).await.unwrap(), kept);
            assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
            press.await.unwrap();
            // The decision step's one token too.
            let one = brain.tokenizer().token_id("1").unwrap();
            assert!(tokio::time::timeout(Duration::from_secs(2), brain.choose(&mut cache, &[], [one, one + 4])).await.unwrap().is_err());
        }
    }
}
