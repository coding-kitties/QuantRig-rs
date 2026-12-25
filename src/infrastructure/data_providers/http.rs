use std::{io::Read, time::Duration};

use super::data_error;
use crate::domain::Result;

/// Retrieves response bytes for a market-data request.
pub trait HttpTransport {
    /// Fetches `url` with the given `headers`. Implementations should not
    /// expose credentials in errors or follow redirects with credentials.
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Vec<u8>>;
}

/// HTTP transport with a request timeout and a bounded response body.
pub struct UreqTransport(ureq::Agent);

impl Default for UreqTransport {
    fn default() -> Self {
        Self(
            ureq::AgentBuilder::new()
                .timeout(Duration::from_secs(30))
                .redirects(0)
                .user_agent("quantrig-rs/0.1")
                .build(),
        )
    }
}

impl HttpTransport for UreqTransport {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Vec<u8>> {
        const MAX_BYTES: u64 = 64 * 1024 * 1024;
        let mut request = self.0.get(url);
        for &(name, value) in headers {
            request = request.set(name, value);
        }
        let response = request.call().map_err(|error| match error {
            ureq::Error::Status(status, _) => {
                data_error(format!("HTTP request returned status {status}"))
            }
            ureq::Error::Transport(error) => {
                data_error(format!("HTTP transport failed: {:?}", error.kind()))
            }
        })?;
        if !(200..300).contains(&response.status()) {
            return Err(data_error(format!(
                "HTTP request returned status {}",
                response.status()
            )));
        }
        let mut body = Vec::new();
        response
            .into_reader()
            .take(MAX_BYTES + 1)
            .read_to_end(&mut body)
            .map_err(|error| data_error(format!("reading HTTP response: {:?}", error.kind())))?;
        if body.len() as u64 > MAX_BYTES {
            return Err(data_error("HTTP response exceeds 64 MiB"));
        }
        Ok(body)
    }
}
