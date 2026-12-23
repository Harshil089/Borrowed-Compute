//! The web beyond plain requests: search services that need no account, and the proxy that
//! keeps pages opened in a browser engine on the public internet.

use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::mcp::McpServer;
use super::tools::{best_passage, is_public};

const RESULTS: usize = 5;
const SEARCH_TIMEOUT: Duration = Duration::from_secs(15);

struct Found {
    title: String,
    url: String,
    date: String,
    text: String,
}

/// The best results for `query` as `- title (date)`, address and the passage about it.
/// Parallel answers first; Exa when Parallel is down or its free limit is reached. Both
/// are open to agents without a key and get only the query.
pub async fn search(query: &str) -> Result<Vec<String>> {
    let found = match ask("https://mcp.parallel.ai/mcp", "web_search", json!({ "objective": query, "search_queries": [query] })).await.and_then(|t| parallel(&t)) {
        Ok(found) if !found.is_empty() => found,
        _ => exa(&ask("https://mcp.exa.ai/mcp", "web_search_exa", json!({ "query": query, "objective": query, "numResults": RESULTS })).await?),
    };
    Ok(found.iter().take(RESULTS).map(|f| shown(f, query)).collect())
}

async fn ask(url: &str, tool: &str, arguments: Value) -> Result<String> {
    tokio::time::timeout(SEARCH_TIMEOUT, McpServer::hosted("search", url).call(tool, &arguments)).await.context("the search service took too long")?
}

fn shown(f: &Found, query: &str) -> String {
    let date = if f.date.is_empty() { String::new() } else { format!(" ({})", f.date) };
    let line = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("- {}{date}\n  {}\n  {}", line(&f.title), f.url, line(&best_passage(&plain(&f.text), query)))
}

fn parallel(answer: &str) -> Result<Vec<Found>> {
    let v: Value = serde_json::from_str(answer).context("the search answer is not readable")?;
    let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let results = v["results"].as_array().context("the search answer has no results")?;
    Ok(results
        .iter()
        .map(|r| Found {
            title: s(&r["title"]),
            url: s(&r["url"]),
            date: s(&r["publish_date"]),
            text: r["excerpts"].as_array().into_iter().flatten().map(s).collect::<Vec<_>>().join("\n"),
        })
        .collect())
}

/// Exa answers in text: `Title:`, `URL:`, `Published:`, `Author:` and `Highlights:`, then
/// the page's passages up to the next title.
fn exa(answer: &str) -> Vec<Found> {
    let mut found: Vec<Found> = Vec::new();
    let mut lines = answer.lines().peekable();
    while let Some(line) = lines.next() {
        match (line.strip_prefix("Title: "), lines.peek().and_then(|l| l.strip_prefix("URL: "))) {
            (Some(title), Some(url)) => found.push(Found { title: title.into(), url: url.trim().into(), date: String::new(), text: String::new() }),
            _ => {
                let Some(f) = found.last_mut() else { continue };
                if let Some(date) = line.strip_prefix("Published: ").filter(|_| f.text.is_empty()) {
                    f.date = date.get(..10).unwrap_or_default().into();
                } else if !(f.text.is_empty() && ["URL: ", "Author: ", "Highlights:"].iter().any(|p| line.starts_with(p))) {
                    f.text.push_str(line);
                    f.text.push('\n');
                }
            }
        }
    }
    found
}

/// Markdown as plain text: links keep their words and lose their addresses, which would
/// otherwise fill a snippet.
fn plain(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len());
    let mut rest = markdown;
    while let Some(i) = rest.find("](") {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 2..];
        rest = tail.find([')', '\n']).map_or("", |e| tail[e..].strip_prefix(')').unwrap_or(&tail[e..]));
    }
    out.push_str(rest);
    out.replace(['[', ']', '#', '*', '\\'], "")
}

/// Starts a proxy on this computer that connects only to the public internet, and gives
/// its address. A page open in a browser engine asks for what it likes, so the engine is
/// given this as its only way out: names resolve here and are dialed as resolved, as
/// `fetch_url`'s own do, so nothing the page names leads to this computer or the home
/// network. It only passes on encrypted connections (`CONNECT`).
pub async fn public_proxy() -> Result<SocketAddr> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let addr = listener.local_addr()?;
    tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((client, _)) => {
                    tokio::spawn(async move {
                        let _ = tunnel(client).await;
                    });
                }
                // Out of file handles, most likely: let some close.
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    });
    Ok(addr)
}

async fn tunnel(mut client: TcpStream) -> Result<()> {
    let head = tokio::time::timeout(Duration::from_secs(10), request_head(&mut client)).await??;
    match tokio::time::timeout(Duration::from_secs(15), dial(&head)).await.unwrap_or_else(|e| Err(e.into())) {
        Ok(mut site) => {
            client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await?;
            tokio::io::copy_bidirectional(&mut client, &mut site).await?;
        }
        Err(_) => client.write_all(b"HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\n\r\n").await?,
    }
    Ok(())
}

/// The request up to its blank line, a byte at a time so nothing after it is taken.
async fn request_head(client: &mut TcpStream) -> Result<String> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 8192 {
            bail!("the request is too long");
        }
        head.push(client.read_u8().await?);
    }
    Ok(String::from_utf8(head)?)
}

async fn dial(head: &str) -> Result<TcpStream> {
    let target = head.strip_prefix("CONNECT ").and_then(|r| r.split(' ').next()).context("only CONNECT")?;
    let (host, port) = target.rsplit_once(':').context("no port")?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port.parse::<u16>()?)).await?.filter(|a| is_public(a.ip())).collect();
    if addrs.is_empty() {
        bail!("{host} is not on the public internet");
    }
    Ok(TcpStream::connect(&addrs[..]).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_become_results() {
        let p = parallel(r##"{"results":[{"url":"https://a.com/x","title":"\n  Tall\n buildings ","publish_date":"2026-12-01","excerpts":["* [Menu](https://a.com/menu)\n# Height\nThe tower is 829\\.8 m high."]},{"url":"https://b.com","title":null,"publish_date":null,"excerpts":[]}]}"##).unwrap();
        assert_eq!(shown(&p[0], "tower height"), "- Tall buildings (2026-12-01)\n  https://a.com/x\n  Menu Height The tower is 829.8 m high.");
        assert_eq!(shown(&p[1], "x"), "- \n  https://b.com\n  ");
        assert!(parallel("Too many requests").is_err());

        let e = exa("Title: One\nURL: https://a.com\nPublished: 2026-11-23T10:00:00.000Z\nAuthor: N/A\nHighlights:\nFirst line\nTitle: a line of the page\n\nTitle: Two\nURL: https://b.com\nPublished: N/A\nHighlights:\nSecond");
        assert_eq!(e.iter().map(|f| (f.url.as_str(), f.date.as_str(), f.text.trim())).collect::<Vec<_>>(), [("https://a.com", "2026-11-23", "First line\nTitle: a line of the page"), ("https://b.com", "", "Second")]);
        assert!(exa("").is_empty());
        assert_eq!(plain("see [the docs](https://x.y/z) and [a](broken\nnext"), "see the docs and a\nnext");
    }

    #[tokio::test]
    async fn the_proxy_refuses_this_computer_and_the_home_network() {
        // Something that would answer, were it reached.
        let home = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = home.local_addr().unwrap().port();
        let proxy = public_proxy().await.unwrap();
        for request in [
            format!("CONNECT 127.0.0.1:{port} HTTP/1.1"),
            format!("CONNECT localhost:{port} HTTP/1.1"),
            format!("CONNECT [::1]:{port} HTTP/1.1"),
            format!("CONNECT [::ffff:127.0.0.1]:{port} HTTP/1.1"),
            "CONNECT 192.168.1.1:443 HTTP/1.1".into(),
            "CONNECT 169.254.169.254:80 HTTP/1.1".into(),
            format!("GET http://127.0.0.1:{port}/ HTTP/1.1"),
        ] {
            let mut c = TcpStream::connect(proxy).await.unwrap();
            c.write_all(format!("{request}\r\nHost: x\r\n\r\n").as_bytes()).await.unwrap();
            let mut answer = String::new();
            c.read_to_string(&mut answer).await.unwrap();
            assert!(answer.starts_with("HTTP/1.1 403"), "{request}: {answer}");
        }
        assert!(tokio::time::timeout(Duration::from_millis(100), home.accept()).await.is_err(), "nothing reached this computer");
    }
}
