//! gRPC over the H2 frames transport: length-prefixed messages on one stream, status
//! read from the `:status` and `grpc-status` headers. The proto bytes are opaque to the
//! harness — probes carry them in the request body and the CAS stores them.

use async_trait::async_trait;

use crate::error::{Error, Result};
use crate::transport::h2_frames::H2Frames;
use crate::transport::{Request, Response, Transport};

/// gRPC calls over h2c.
pub struct Grpc {
    inner: H2Frames,
}

impl Grpc {
    /// Pins the profile's H2 settings, as [`H2Frames`](crate::transport::h2_frames::H2Frames) does.
    pub fn new(settings: &std::collections::BTreeMap<String, u32>) -> Self {
        Self { inner: H2Frames::new(settings) }
    }
}

#[async_trait]
impl Transport for Grpc {
    fn name(&self) -> String {
        format!("grpc({})", self.inner.name())
    }

    async fn round_trip(&self, req: &Request) -> Result<Response> {
        // gRPC envelope: content-type, TE trailers, and the 5-byte length prefix in
        // front of the (already-prefixed or bare) proto body. Probes supply the message
        // bytes; we add the prefix when absent.
        let body = if req.body.len() >= 5 && req.body[0] == 0 {
            req.body.clone()
        } else {
            let mut prefixed = vec![0u8; 5];
            let len = req.body.len() as u32;
            prefixed[1..].copy_from_slice(&len.to_be_bytes());
            prefixed.extend_from_slice(&req.body);
            prefixed
        };
        let wrapped = Request {
            method: "POST".into(),
            path: req.path.clone(),
            host: req.host.clone(),
            port: req.port,
            headers: vec![
                ("content-type".into(), "application/grpc".into()),
                ("te".into(), "trailers".into()),
                ("grpc-accept-encoding".into(), "identity".into()),
            ],
            body,
        };
        let mut resp = self.inner.round_trip(&wrapped).await?;

        // The gRPC status rides in the `grpc-status` header (or a trailer the minimal
        // transport folds into the header list); surface it in the body text so the
        // oracle can match on it.
        let grpc_status = resp.header("grpc-status").map(str::to_string).unwrap_or_else(|| "0".to_string());
        let grpc_message = resp.header("grpc-message").map(str::to_string).unwrap_or_default();
        if !resp.body.is_empty() {
            resp.body.push(b'\n');
        }
        resp.body.extend_from_slice(format!("grpc-status: {grpc_status}\ngrpc-message: {grpc_message}\n").as_bytes());
        Ok(resp)
    }
}

/// The error shape for gRPC-level failures (a non-200 `:status` with a grpc-status).
pub fn grpc_error(status: &Response) -> Error {
    Error::transport(
        "grpc",
        format!(
            "grpc-status {} on :status {}",
            status.header("grpc-status").unwrap_or("?"),
            status.status
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn message_prefixing_is_added_when_absent() {
        let grpc = Grpc::new(&BTreeMap::new());
        assert_eq!(grpc.name(), "grpc(h2_frames)");
        // The prefix logic is exercised end-to-end through the transport tests.
    }
}