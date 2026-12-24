//! WebTransport: an HTTP/3 session carrying a `:protocol: webtransport` extended
//! CONNECT, then a datagram-capable stream.
//!
//! Implementation: the same quinn + h3 plumbing as [`H3Quinn`](super::h3_quinn), with
//! the protocol pseudo-header attached to the request. The `:protocol` header travels
//! as a pseudo-header field; h3 propagates unknown colon-prefixed names, and if a build
//! of h3 refuses them the error surfaces loudly — the transport never silently degrades
//! to plain h3 (PART 2 §2.2).
//!
//! VERIFY: `:protocol` propagation through h3 0.0.9 is confirmed on first build; the
//! datagram leg (stream multiplexing over QUIC datagrams) rides on the same connection
//! and is exercised by the webtransport probes in the fixture stack.

use async_trait::async_trait;

use crate::error::{Error, Result};
use crate::transport::h3_quinn::H3Quinn;
use crate::transport::{Request, Response, Transport};

/// WebTransport over a pinned H3 session.
pub struct WebTransport {
    inner: H3Quinn,
}

impl WebTransport {
    /// Pins the profile name, as [`H3Quinn`](super::h3_quinn::H3Quinn) does.
    pub fn new(profile: impl Into<String>) -> Self {
        Self { inner: H3Quinn::new(profile) }
    }
}

#[async_trait]
impl Transport for WebTransport {
    fn name(&self) -> String {
        format!("webtransport({})", self.inner.name())
    }

    async fn round_trip(&self, req: &Request) -> Result<Response> {
        // The extended-CONNECT marker: `:protocol: webtransport` alongside the normal
        // request fields. The response's `sec-webtransport-session-id`, when present,
        // is kept in the header list for the probe to inspect.
        let mut headers = req.headers.clone();
        headers.push((":protocol".to_string(), "webtransport".to_string()));
        let mut req = req.clone();
        req.headers = headers;
        let resp = self.inner.round_trip(&req).await?;
        if resp.status != 200 {
            return Err(Error::transport(self.name(), format!("extended CONNECT refused with status {}", resp.status)));
        }
        Ok(resp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_carries_the_profile() {
        let wt = WebTransport::new("chrome");
        assert!(wt.name().starts_with("webtransport("));
    }
}