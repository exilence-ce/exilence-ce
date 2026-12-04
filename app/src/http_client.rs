//! GPUI `HttpClient` backed by `reqwest` and Tokio, restricted to PoE CDN images.

use futures::FutureExt as _;
use futures::future::BoxFuture;
use gpui_kit::http_client::{AsyncBody, HttpClient, Request, Response, Url, http};
use tokio::runtime::Handle;

const ALLOWED_PREFIX: &str = "https://web.poecdn.com/";

/// Returns whether `uri` is an allowlisted PoE CDN image URL.
pub fn is_allowed_image_url(uri: &str) -> bool {
    uri.starts_with(ALLOWED_PREFIX)
}

/// Minimal `HttpClient` for GPUI `img(url)` loading PoE item icons from `web.poecdn.com`.
pub struct ReqwestHttpClient {
    client: reqwest::Client,
    runtime: Handle,
}

impl ReqwestHttpClient {
    /// Creates an image HTTP client running requests on `runtime`.
    pub fn new(runtime: Handle) -> Result<Self, Box<dyn std::error::Error>> {
        let user_agent = format!("exilence-ce-ng/{}", env!("CARGO_PKG_VERSION"));
        let client = ninja::http::client(user_agent)?;
        Ok(Self { client, runtime })
    }
}

impl HttpClient for ReqwestHttpClient {
    fn send(
        &self,
        req: Request<AsyncBody>,
    ) -> BoxFuture<'static, anyhow::Result<Response<AsyncBody>>> {
        let url = req.uri().to_string();
        if !is_allowed_image_url(&url) {
            return async move {
                anyhow::bail!("blocked non-CDN image URL: {url}");
            }
            .boxed();
        }
        let client = self.client.clone();
        let handle = self.runtime.clone();
        async move {
            let result = handle
                .spawn(async move {
                    let resp = client.get(&url).send().await?;
                    let status = resp.status();
                    let bytes = resp.bytes().await?;
                    Ok::<_, reqwest::Error>((status, bytes))
                })
                .await??;
            let (status, bytes) = result;
            let code = http::StatusCode::from_u16(status.as_u16())?;
            Ok(Response::builder()
                .status(code)
                .body(AsyncBody::from_bytes(bytes))?)
        }
        .boxed()
    }

    fn user_agent(&self) -> Option<&http::HeaderValue> {
        None
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_only_poecdn_https_urls() {
        assert!(is_allowed_image_url(
            "https://web.poecdn.com/gen/image/WzI1LDE0LHsiZiI6IjJESXRlbXMvQ3VycmVuY3kvQ3VycmVuY3lNb2RWYWx1ZXMiLCJ3IjoxLCJoIjoxLCJzY2FsZSI6MX1d/e1a54ff97d/CurrencyModValues.png"
        ));
        assert!(!is_allowed_image_url("http://web.poecdn.com/foo.png"));
        assert!(!is_allowed_image_url("https://example.com/foo.png"));
    }
}
