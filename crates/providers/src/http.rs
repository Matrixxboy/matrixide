//! Shared HTTP client configuration, retry/backoff on 429/5xx, and secret redaction.

use std::time::Duration;

use reqwest::{Client, RequestBuilder, Response};
use secrecy::SecretString;

use crate::credentials::redact_secret;
use crate::types::ProviderError;

/// Shared reliability policy for provider HTTP requests.
#[derive(Debug, Clone, Copy)]
pub struct HttpPolicy {
    /// Request timeout for metadata or initial response headers.
    pub timeout: Duration,
    /// Maximum retry attempts on transient 429 / 5xx / transport errors.
    pub max_retries: u32,
    /// Initial backoff delay before retry #1 (doubles each retry).
    pub base_backoff: Duration,
}

impl Default for HttpPolicy {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(60),
            max_retries: 2,
            base_backoff: Duration::from_millis(250),
        }
    }
}

/// Builds a shared `reqwest::Client` configured with `policy.timeout`.
pub fn build_http_client(policy: HttpPolicy) -> Result<Client, ProviderError> {
    Client::builder()
        .timeout(policy.timeout)
        .build()
        .map_err(|err| ProviderError::Transport(err.to_string()))
}

/// Builds a `reqwest::Client` for `base_url`, disabling proxies for loopback targets
/// (`localhost`, `127.0.0.1`, `[::1]`) so local runtimes like Ollama work directly.
pub fn build_http_client_for_url(
    policy: HttpPolicy,
    base_url: &str,
) -> Result<Client, ProviderError> {
    let mut builder = Client::builder().timeout(policy.timeout);
    if is_loopback_base_url(base_url) {
        builder = builder.no_proxy();
    }
    builder
        .build()
        .map_err(|err| ProviderError::Transport(err.to_string()))
}

fn is_loopback_base_url(base_url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(base_url) else {
        return false;
    };
    matches!(
        parsed.host_str(),
        Some("127.0.0.1" | "localhost" | "::1" | "[::1]")
    )
}

/// Sends a request built by `make_request`, retrying on 429 and 5xx with exponential backoff.
pub async fn send_with_retry<F>(
    policy: HttpPolicy,
    secret: Option<&SecretString>,
    mut make_request: F,
) -> Result<Response, ProviderError>
where
    F: FnMut() -> RequestBuilder,
{
    let mut attempt = 0u32;
    let mut backoff = policy.base_backoff;

    loop {
        let result = make_request().send().await;
        match result {
            Ok(resp) if resp.status().is_success() => return Ok(resp),
            Ok(resp) => {
                let status = resp.status().as_u16();
                let retryable = status == 429 || status >= 500;
                let body = resp.text().await.unwrap_or_default();
                let redacted = redact_secret(&body, secret);

                if retryable && attempt < policy.max_retries {
                    attempt += 1;
                    tokio::time::sleep(backoff).await;
                    backoff = backoff.saturating_mul(2);
                    continue;
                }
                return Err(ProviderError::Api {
                    status,
                    message: redacted,
                });
            }
            Err(err) => {
                let redacted = redact_secret(&err.to_string(), secret);
                if (err.is_timeout() || err.is_connect()) && attempt < policy.max_retries {
                    attempt += 1;
                    tokio::time::sleep(backoff).await;
                    backoff = backoff.saturating_mul(2);
                    continue;
                }
                return Err(ProviderError::Transport(redacted));
            }
        }
    }
}
