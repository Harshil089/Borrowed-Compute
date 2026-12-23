//! Reading a web page as a person's browser shows it, for the agent's `fetch_url`: pages
//! that are empty until their scripts run, or that answer only browsers. The page opens in
//! a hidden window of the web engine the app already uses (WebKit on a Mac, WebView2 on
//! Windows), and its text is taken once it stops changing.
//!
//! The page is untrusted. It gets a private session with no cookies or history kept, no
//! way to the app's commands (Tauri refuses them to pages from the web), no camera, sound,
//! downloads or windows of its own, and one way out, `public_proxy`, which reaches only
//! the public internet.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use bc_cli::agent::tools::{check_url, Renderer};
use tauri::webview::PermissionResponse;
use tauri::{AppHandle, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tokio::sync::{oneshot, OnceCell, Semaphore};

const LOOK_EVERY: Duration = Duration::from_millis(400);
const LONGEST: Duration = Duration::from_secs(12);
/// Pages open at once; each is a web process of its own.
static OPEN: Semaphore = Semaphore::const_new(2);

/// Runs before the page's own scripts, in every frame. A hidden page must not play sound
/// or show a dialog, and WebRTC and WebTransport would go around the proxy.
const QUIET: &str = r#"
for (const k of ['RTCPeerConnection', 'webkitRTCPeerConnection', 'WebTransport', 'AudioContext', 'webkitAudioContext', 'speechSynthesis', 'Notification'])
  try { Object.defineProperty(window, k, { value: undefined }); } catch {}
for (const k of ['alert', 'confirm', 'prompt', 'print', 'open']) window[k] = () => null;
HTMLMediaElement.prototype.play = () => Promise.reject(new DOMException('', 'NotAllowedError'));
document.addEventListener('play', e => { e.target.muted = true; e.target.pause(); }, true);
"#;

/// Whether the page has finished loading, and its title and text: its main part alone,
/// unless that is only a card in a bigger page (as `page_text` in `bc_cli::agent::tools`).
const TEXT: &str = r#"(() => {
  if (document.readyState === 'loading' || !document.body) return [false, ''];
  const all = document.body.innerText;
  const main = (document.querySelector('main') || document.querySelector('article'))?.innerText || '';
  return [document.readyState === 'complete', all.trim() && document.title + '\n' + (main.length * 4 < all.length ? all : main)];
})()"#;

/// Looks in a row that find the same length before a page counts as settled: more while it
/// is still loading something, which some pages never finish.
const LOOKS_LOADED: u32 = 3;
const LOOKS_LOADING: u32 = 6;

/// WebKit connects to this computer (127.0.0.1, localhost) directly whatever its proxy, so
/// on a Mac a rule refuses, before any request, every address given as a number and the
/// names that stay on this computer or network. It covers all a page loads but not where a
/// window goes, which `may_visit` checks. Other names go to the proxy, which checks
/// where they lead. Pictures, video and fonts are left out too: only the text is read.
#[cfg(target_os = "macos")]
const RULES: &str = r#"[
  {"trigger": {"url-filter": "^[^:]+:/+([^/]*@)?\\["}, "action": {"type": "block"}},
  {"trigger": {"url-filter": "^[^:]+:/+([^/]*@)?[0-9.]+[:/]"}, "action": {"type": "block"}},
  {"trigger": {"url-filter": "^[^:]+:/+([^/]*@)?([^/:]*\\.)?localhost\\.?[:/]"}, "action": {"type": "block"}},
  {"trigger": {"url-filter": "^[^:]+:/+([^/]*@)?([^/:]*\\.)?local\\.?[:/]"}, "action": {"type": "block"}},
  {"trigger": {"url-filter": ".*", "resource-type": ["image", "media", "font"]}, "action": {"type": "block"}}
]"#;

/// The reader for `fetch_url`, or `None` where the web engine cannot be held to the proxy
/// (macOS before 14): pages are then read without a browser.
pub fn renderer(app: AppHandle) -> Option<Renderer> {
    #[cfg(target_os = "macos")]
    if sysinfo::System::os_version()?.split('.').next()?.parse::<u32>().ok()? < 14 {
        return None;
    }
    Some(Arc::new(move |url| {
        let app = app.clone();
        Box::pin(async move { read(&app, url).await })
    }))
}

async fn read(app: &AppHandle, url: Url) -> Result<String> {
    if !may_visit(&url) {
        bail!("{url} is not a page on the public internet");
    }
    static PROXY: OnceCell<SocketAddr> = OnceCell::const_new();
    let proxy = *PROXY.get_or_try_init(bc_cli::agent::web::public_proxy).await?;
    let _turn = OPEN.acquire().await?;
    let window = open(app, proxy)?;
    let text = visit(&window, url).await;
    // `close` would only hide it on a Mac (see `on_window_event`).
    let _ = window.destroy();
    text
}

async fn visit(window: &WebviewWindow, url: Url) -> Result<String> {
    #[cfg(target_os = "macos")]
    keep_off_this_computer(window).await?;
    window.navigate(url)?;
    settled(window).await
}

/// Adds [`RULES`] to an empty window. An error means the page must not be opened.
#[cfg(target_os = "macos")]
async fn keep_off_this_computer(window: &WebviewWindow) -> Result<()> {
    use objc2::MainThreadMarker;
    use objc2_foundation::{ns_string, NSError, NSString};
    use objc2_web_kit::{WKContentRuleList, WKContentRuleListStore, WKUserContentController};

    let (tx, rx) = oneshot::channel();
    window.with_webview(move |view| {
        let mtm = MainThreadMarker::new().expect("web views are used on the main thread");
        // SAFETY: Tauri gives the web view's own content controller, alive during this call;
        // retaining it keeps it alive until the rules are ready.
        let Some(controller) = (unsafe { objc2::rc::Retained::retain(view.controller().cast::<WKUserContentController>()) }) else { return };
        let tx = std::cell::Cell::new(Some(tx));
        let ready = block2::RcBlock::new(move |rules: *mut WKContentRuleList, _: *mut NSError| {
            // SAFETY: WebKit passes the compiled rules, or null and an error.
            if let (Some(rules), Some(tx)) = (unsafe { rules.as_ref() }, tx.take()) {
                unsafe { controller.addContentRuleList(rules) };
                let _ = tx.send(());
            }
        });
        // SAFETY: called on the main thread with every argument given.
        unsafe {
            if let Some(store) = WKContentRuleListStore::defaultStore(mtm) {
                store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(Some(ns_string!("page-reader")), Some(&NSString::from_str(RULES)), Some(&ready));
            }
        }
    })?;
    tokio::time::timeout(Duration::from_secs(5), rx).await.ok().and_then(Result::ok).context("the page reader's rules did not load")
}

/// Where a window may go, by its own doing (`on_navigation`) or the app's.
fn may_visit(url: &Url) -> bool {
    matches!(url.scheme(), "about" | "data" | "blob") || check_url(url).is_ok()
}

fn open(app: &AppHandle, proxy: SocketAddr) -> Result<WebviewWindow> {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let label = format!("page-{}", COUNT.fetch_add(1, Ordering::Relaxed));
    let page = WebviewWindowBuilder::new(app, label, WebviewUrl::External(Url::parse("about:blank")?))
        .visible(false)
        .focused(false)
        .skip_taskbar(true)
        .inner_size(1200.0, 1600.0)
        .incognito(true)
        .proxy_url(Url::parse(&format!("http://{proxy}"))?)
        .initialization_script_for_all_frames(QUIET)
        .on_navigation(may_visit)
        .on_download(|_, _| false)
        .on_permission_request(|_, _| PermissionResponse::Deny);
    // WebView2 opens new windows unless told not to. WebKit opens none without a handler,
    // and with one, wry reads the screen of the asking window, which a hidden one lacks.
    // These arguments replace the usual ones, the proxy's included; Chromium otherwise
    // skips the proxy for this computer's own addresses. Different arguments need a data
    // folder apart from the app window's.
    #[cfg(windows)]
    let page = page
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        .data_directory(crate::device_home().join("page-reader"))
        .additional_browser_args(&format!(
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --proxy-server=http://{proxy} --proxy-bypass-list=<-loopback> --mute-audio --blink-settings=imagesEnabled=false --force-webrtc-ip-handling-policy=disable_non_proxied_udp"
        ));
    page.build().context("could not open the page")
}

/// The page's text once it stops changing, or what is there when time is up.
async fn settled(window: &WebviewWindow) -> Result<String> {
    let started = Instant::now();
    let (mut text, mut same) = (String::new(), 0);
    while started.elapsed() < LONGEST {
        tokio::time::sleep(LOOK_EVERY).await;
        let (tx, rx) = oneshot::channel();
        let tx = std::sync::Mutex::new(Some(tx));
        window.eval_with_callback(TEXT, move |json| {
            if let Some(tx) = tx.lock().unwrap().take() {
                let _ = tx.send(json);
            }
        })?;
        let Ok(Ok(json)) = tokio::time::timeout(Duration::from_secs(2), rx).await else { continue };
        let (loaded, now): (bool, String) = serde_json::from_str(&json).unwrap_or_default();
        same = if !now.is_empty() && now.len() == text.len() { same + 1 } else { 0 };
        text = now;
        if same >= if loaded { LOOKS_LOADED } else { LOOKS_LOADING } {
            break;
        }
    }
    Ok(text)
}

/// `--bc-read <address>…`: reads pages with no window or account and prints what the agent
/// would get, to check the reader on a system. A `data:` address opens a page given whole,
/// which can try what a hostile one would.
pub fn read_and_print(urls: Vec<String>) {
    let mut context = crate::context();
    context.config_mut().app.windows.clear();
    tauri::Builder::default()
        .setup(|app| {
            let app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let Some(render) = renderer(app.clone()) else {
                    println!("no page reader on this system");
                    return app.exit(1);
                };
                let render = &render;
                let pages = urls.iter().map(|u| async move {
                    let started = Instant::now();
                    let text = match Url::parse(u) {
                        Ok(url) => render(url).await,
                        Err(e) => Err(e.into()),
                    };
                    (u, text, started.elapsed())
                });
                for (url, text, took) in futures_util::future::join_all(pages).await {
                    match text {
                        Ok(t) => println!("=== {url} ({} characters, {:.1} s)\n{t}", t.chars().count(), took.as_secs_f32()),
                        Err(e) => println!("=== {url} failed: {e:#}"),
                    }
                }
                app.exit(0);
            });
            Ok(())
        })
        .build(context)
        .expect("error while building the page reader")
        .run(|_, event| {
            // Closing the last page is not the end; `exit` (with a code) is.
            if let tauri::RunEvent::ExitRequested { api, code: None, .. } = event {
                api.prevent_exit();
            }
        });
}
