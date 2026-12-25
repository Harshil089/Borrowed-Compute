//! The browser seam (PART 9): the slot a headless browser would occupy so the
//! `browser_state` family and the headless-chrome raw repro cite one stable shape.
//! The crate ships no real browser; the seam records what a browser pass must answer:
//! rendered state, not the raw socket bytes.

use crate::error::{Error, Result};

/// What to render: a page, how long to wait for scripts to settle, and whether
/// scripts run at all.
#[derive(Debug, Clone)]
pub struct BrowserRequest {
    /// Absolute URL.
    pub url: String,
    /// How long to wait for the page to settle, in milliseconds.
    pub wait_ms: u64,
    /// Whether JavaScript runs; a false pass is the no-script control.
    pub js: bool,
}

impl BrowserRequest {
    /// A request that waits nothing and lets scripts run.
    pub fn new(url: impl Into<String>) -> Self {
        Self { url: url.into(), wait_ms: 0, js: true }
    }

    /// The no-script control pass: the same page with scripts off.
    pub fn without_js(mut self) -> Self {
        self.js = false;
        self
    }

    /// Waits `ms` longer for scripts to settle.
    pub fn settling(mut self, ms: u64) -> Self {
        self.wait_ms = ms;
        self
    }
}

/// What the browser observed after rendering.
#[derive(Debug, Clone)]
pub struct BrowserResponse {
    /// The rendered title.
    pub title: String,
    /// The rendered body text.
    pub body: String,
    /// Notes the browser pass wants on the record (errors, blocked popups, ...).
    pub notes: Vec<String>,
}

impl BrowserResponse {
    /// An empty observation: nothing rendered, nothing noted.
    pub fn empty() -> Self {
        Self { title: String::new(), body: String::new(), notes: vec![] }
    }
}

/// The seam itself: one page at a time.
pub trait Browser {
    /// The engine's name, for the record.
    fn name(&self) -> &str;
    /// Renders one request.
    fn render(&self, req: &BrowserRequest) -> Result<BrowserResponse>;
}

/// A scripted browser for tests and determinism runs: serves prepared responses in
/// order, then errors loudly — an exhausted script is a gap, not a quiet.
#[derive(Debug, Default)]
pub struct ScriptedBrowser {
    entries: Vec<BrowserResponse>,
    index: std::cell::Cell<usize>,
}

impl ScriptedBrowser {
    /// A browser scripted from prepared responses.
    pub fn new(entries: Vec<BrowserResponse>) -> Self {
        Self { entries, index: std::cell::Cell::new(0) }
    }

    /// How many pages the script has served.
    pub fn served(&self) -> usize {
        self.index.get()
    }
}

impl Browser for ScriptedBrowser {
    fn name(&self) -> &str {
        "scripted"
    }

    fn render(&self, req: &BrowserRequest) -> Result<BrowserResponse> {
        let entry = self.entries.get(self.index.get()).cloned().ok_or_else(|| {
            Error::data("browser", format!("no scripted response left for {}", req.url))
        })?;
        self.index.set(self.index.get() + 1);
        Ok(entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_defaults_and_controls() {
        let req = BrowserRequest::new("http://127.0.0.1/app");
        assert_eq!(req.url, "http://127.0.0.1/app");
        assert_eq!(req.wait_ms, 0);
        assert!(req.js);
        let quiet = BrowserRequest::new("http://127.0.0.1/app").without_js().settling(250);
        assert!(!quiet.js);
        assert_eq!(quiet.wait_ms, 250);
    }

    #[test]
    fn empty_observations_are_honest() {
        let resp = BrowserResponse::empty();
        assert!(resp.title.is_empty());
        assert!(resp.body.is_empty());
        assert!(resp.notes.is_empty());
    }

    #[test]
    fn the_script_serves_in_order_then_errors() {
        let browser = ScriptedBrowser::new(vec![
            BrowserResponse { title: "one".into(), body: "1".into(), notes: vec![] },
            BrowserResponse { title: "two".into(), body: "2".into(), notes: vec![] },
        ]);
        let req = BrowserRequest::new("http://127.0.0.1/a");
        assert_eq!(browser.render(&req).unwrap().title, "one");
        assert_eq!(browser.render(&req).unwrap().title, "two");
        assert_eq!(browser.served(), 2);
        // An exhausted script is a gap, not a quiet.
        let err = browser.render(&req).unwrap_err();
        assert!(err.to_string().contains("no scripted response left"));
    }
}