//! Connecting a Hugging Face account, in the browser: the authorization code flow with
//! PKCE for an app that can keep no secret (RFC 8252). The browser comes back to a port on
//! this computer that listens for that one answer.
//!
//! The account's token reads who signed in, once, and is then revoked: as with GitHub and
//! Google, no provider token is ever stored. Only the name is kept. Search needs no token,
//! and lenders fetch open models without one.

use std::path::Path;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use reqwest::Url;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const SITE: &str = "https://huggingface.co";
/// The app's identity to Hugging Face is the address of a public file that describes it
/// (a Client ID Metadata Document), `website/.well-known/oauth-cimd`.
const CLIENT_ID: &str = "https://borrowed-compute.vercel.app/.well-known/oauth-cimd";
/// How long the browser page may stay open.
const WAIT: Duration = Duration::from_secs(300);
const NAME_FILE: &str = "huggingface-account";

/// The connected account's name, if there is one.
pub fn account(home: &Path) -> Option<String> {
    std::fs::read_to_string(home.join(NAME_FILE)).ok().map(|n| n.trim().to_string()).filter(|n| !n.is_empty())
}

pub fn disconnect(home: &Path) -> Result<()> {
    match std::fs::remove_file(home.join(NAME_FILE)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).context("forgetting the Hugging Face account"),
        _ => Ok(()),
    }
}

/// Signs in through the browser, which `open` is given the address for, and keeps the
/// account's name.
pub async fn connect(home: &Path, open: impl FnOnce(&str)) -> Result<String> {
    let name = sign_in(SITE, open).await?;
    std::fs::create_dir_all(home)?;
    std::fs::write(home.join(NAME_FILE), &name).context("keeping the Hugging Face account's name")?;
    Ok(name)
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
}

#[derive(Deserialize)]
struct Who {
    preferred_username: String,
}

async fn sign_in(site: &str, open: impl FnOnce(&str)) -> Result<String> {
    let listener = TcpListener::bind("127.0.0.1:0").await.context("listening for the browser's answer")?;
    let back = format!("http://127.0.0.1:{}/callback", listener.local_addr()?.port());
    let state = secret();
    let verifier = secret();
    let page = Url::parse_with_params(
        &format!("{site}/oauth/authorize"),
        [
            ("client_id", CLIENT_ID),
            ("redirect_uri", &back),
            ("response_type", "code"),
            ("scope", "openid profile"),
            ("state", &state),
            ("code_challenge", &base64url(&Sha256::digest(&verifier))),
            ("code_challenge_method", "S256"),
        ],
    )?;
    open(page.as_str());
    let code = tokio::time::timeout(WAIT, answer(&listener, &state)).await.context("nobody finished signing in within 5 minutes; try again")??;

    let http = reqwest::Client::builder().user_agent("borrowed-compute").timeout(Duration::from_secs(20)).build()?;
    let form = [("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", &back), ("client_id", CLIENT_ID), ("code_verifier", &verifier)];
    let resp = http.post(format!("{site}/oauth/token")).form(&form).send().await.context("asking Hugging Face to finish the sign-in")?;
    if !resp.status().is_success() {
        bail!("Hugging Face did not finish the sign-in ({}); try again", resp.status());
    }
    let token: Token = resp.json().await.context("reading Hugging Face's sign-in answer")?;
    let who = async { http.get(format!("{site}/oauth/userinfo")).bearer_auth(&token.access_token).send().await?.error_for_status()?.json::<Who>().await }.await;
    // Its one use is over, whether or not that worked.
    let _ = http.post(format!("{site}/oauth/revoke")).form(&[("token", token.access_token.as_str()), ("client_id", CLIENT_ID)]).send().await;
    Ok(who.context("asking Hugging Face who signed in")?.preferred_username)
}

/// The code the browser brings back. Anything else that connects (another tab asking for
/// an icon, a page guessing at the port) is turned away and the wait goes on.
async fn answer(listener: &TcpListener, state: &str) -> Result<String> {
    loop {
        let (mut sock, _) = listener.accept().await?;
        let Ok(Some(url)) = tokio::time::timeout(Duration::from_secs(5), request(&mut sock)).await else { continue };
        let get = |k: &str| url.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned());
        if url.path() != "/callback" || get("state").as_deref() != Some(state) {
            reply(&mut sock, "404 Not Found", "Nothing here.").await;
            continue;
        }
        if let Some(code) = get("code") {
            reply(&mut sock, "200 OK", "Connected to Borrowed Compute. You can close this tab and go back to the app.").await;
            return Ok(code);
        }
        reply(&mut sock, "200 OK", "Not connected. You can close this tab.").await;
        match get("error").as_deref() {
            Some("access_denied") | None => bail!("the sign-in was declined on Hugging Face"),
            Some(e) => bail!("Hugging Face refused the sign-in: {}", e.chars().take(80).collect::<String>()),
        }
    }
}

/// The address a browser's request asks for.
async fn request(sock: &mut TcpStream) -> Option<Url> {
    let mut head = Vec::new();
    let mut buf = [0u8; 2048];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = sock.read(&mut buf).await.ok()?;
        if n == 0 || head.len() > 16 << 10 {
            return None;
        }
        head.extend_from_slice(&buf[..n]);
    }
    let head = String::from_utf8_lossy(&head);
    let path = head.strip_prefix("GET ")?.split(' ').next()?;
    Url::parse("http://127.0.0.1").ok()?.join(path).ok()
}

async fn reply(sock: &mut TcpStream, status: &str, text: &str) {
    let body = format!("<!doctype html><meta charset=utf-8><title>Borrowed Compute</title><body style=\"font:16px system-ui;margin:20vh auto;max-width:28em;text-align:center\">{text}");
    let head = format!("HTTP/1.1 {status}\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\ncache-control: no-store\r\nreferrer-policy: no-referrer\r\nconnection: close\r\n\r\n", body.len());
    let _ = sock.write_all(format!("{head}{body}").as_bytes()).await;
    let _ = sock.shutdown().await;
}

/// 256 random bits, in letters an address may hold.
fn secret() -> String {
    base64url(&rand::random::<[u8; 32]>())
}

fn base64url(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    bytes
        .chunks(3)
        .flat_map(|c| {
            let n = (c[0] as usize) << 16 | (c.get(1).copied().unwrap_or(0) as usize) << 8 | c.get(2).copied().unwrap_or(0) as usize;
            (0..=c.len()).map(move |i| LETTERS[n >> (18 - 6 * i) & 63] as char)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::{Form, State};
    use axum::http::HeaderMap;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    type Seen = Arc<Mutex<Vec<(String, HashMap<String, String>)>>>;

    /// A stand-in Hugging Face that checks nothing itself and records what it was sent.
    async fn site() -> (String, Seen) {
        let seen: Seen = Arc::default();
        let app = Router::new()
            .route("/oauth/token", post(|State(s): State<Seen>, Form(f): Form<HashMap<String, String>>| async move {
                s.lock().unwrap().push(("token".into(), f));
                Json(serde_json::json!({ "access_token": "hf_oauth_x", "token_type": "bearer" }))
            }))
            .route("/oauth/userinfo", get(|h: HeaderMap| async move {
                assert_eq!(h["authorization"], "Bearer hf_oauth_x");
                Json(serde_json::json!({ "sub": "1", "preferred_username": "asha" }))
            }))
            .route("/oauth/revoke", post(|State(s): State<Seen>, Form(f): Form<HashMap<String, String>>| async move {
                s.lock().unwrap().push(("revoke".into(), f));
            }))
            .with_state(seen.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, seen)
    }

    fn params(page: &str) -> HashMap<String, String> {
        Url::parse(page).unwrap().query_pairs().into_owned().collect()
    }

    #[test]
    fn the_challenge_is_the_one_the_standard_gives() {
        // RFC 7636, appendix B.
        assert_eq!(base64url(&Sha256::digest("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk")), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_eq!((base64url(b"f"), base64url(b"fo"), secret().len()), ("Zg".into(), "Zm8".into(), 43));
    }

    #[tokio::test]
    async fn signing_in_gives_the_name_and_gives_the_token_back() {
        let (url, seen) = site().await;
        let name = sign_in(&url, |page| {
            let p = params(page);
            assert_eq!((p["scope"].as_str(), p["code_challenge_method"].as_str(), p["client_id"].as_str()), ("openid profile", "S256", CLIENT_ID));
            tokio::spawn(async move {
                let get = |path: String| async move { reqwest::get(path).await.unwrap().status().as_u16() };
                let back = &p["redirect_uri"];
                // Neither an icon request nor a page that guesses the port ends the wait.
                assert_eq!(get(back.replace("/callback", "/favicon.ico")).await, 404);
                assert_eq!(get(format!("{back}?code=evil&state=guess")).await, 404);
                assert_eq!(get(format!("{back}?code=good&state={}", p["state"])).await, 200);
            });
        })
        .await
        .unwrap();
        assert_eq!(name, "asha");
        let seen = seen.lock().unwrap();
        assert_eq!((seen[0].0.as_str(), seen[0].1["code"].as_str(), seen[1].0.as_str(), seen[1].1["token"].as_str()), ("token", "good", "revoke", "hf_oauth_x"));
        assert_eq!(seen[0].1["code_verifier"].len(), 43);
    }

    #[tokio::test]
    async fn a_refusal_is_said_and_the_account_is_only_a_name() {
        let e = sign_in("http://127.0.0.1:9", |page| {
            let p = params(page);
            tokio::spawn(async move { reqwest::get(format!("{}?error=access_denied&state={}", p["redirect_uri"], p["state"])).await });
        })
        .await
        .unwrap_err();
        assert!(e.to_string().contains("declined"), "{e:#}");
        let home = tempfile::tempdir().unwrap();
        assert_eq!(account(home.path()), None);
        std::fs::write(home.path().join(NAME_FILE), "asha\n").unwrap();
        assert_eq!(account(home.path()).as_deref(), Some("asha"));
        disconnect(home.path()).unwrap();
        disconnect(home.path()).unwrap();
        assert_eq!(account(home.path()), None);
    }

    /// A sign-in with a person at the browser, on a Mac: `cargo test -p bc-cli --lib
    /// a_real_account -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn a_real_account_connects() {
        let name = sign_in(SITE, |page| {
            std::process::Command::new("open").arg(page).status().unwrap();
        })
        .await
        .unwrap();
        println!("connected, a name of {} letters", name.len());
        assert!(!name.is_empty());
    }
}
