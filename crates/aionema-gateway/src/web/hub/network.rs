//! Anonymous HTTPS requests to pinned Hub paths and a small set of download hosts.
use super::{Checked, Failure, Fetch};
use reqwest::{
    StatusCode, Url,
    blocking::Client,
    header::{ACCEPT_ENCODING, CONTENT_ENCODING, LOCATION},
    redirect, retry,
};
use std::io::Read;
use std::time::{Duration, Instant};

const INSTALL_LIMIT: Duration = Duration::from_secs(60 * 60);
const REDIRECTS: usize = 6;

fn trusted(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && matches!(
            url.host_str(),
            Some(
                "huggingface.co"
                    | "cdn-lfs.huggingface.co"
                    | "cdn-lfs.hf.co"
                    | "cdn-lfs-us-1.hf.co"
                    | "cdn-lfs-eu-1.hf.co"
                    | "cas-bridge.xethub.hf.co"
                    | "us.aws.cdn.hf.co"
                    | "eu.aws.cdn.hf.co"
            )
        )
}

fn next_url(current: &Url, location: &str) -> Checked<Url> {
    let url = current.join(location).map_err(|_| Failure::Redirect)?;
    trusted(&url).then_some(url).ok_or(Failure::Redirect)
}

struct TimedResponse {
    response: reqwest::blocking::Response,
    started: Instant,
}

impl Read for TimedResponse {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.started.elapsed() >= INSTALL_LIMIT {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.response.read(buf)
    }
}

#[derive(Default)]
pub(super) struct Hub {
    client: Option<Client>,
    started: Option<Instant>,
}

impl Fetch for Hub {
    fn get(&mut self, url: &Url, bytes: u64) -> Checked<Box<dyn Read>> {
        if !trusted(url) || url.host_str() != Some("huggingface.co") {
            return Err(Failure::Redirect);
        }
        let started = *self.started.get_or_insert_with(Instant::now);
        if self.client.is_none() {
            self.client = Some(
                Client::builder()
                    .https_only(true)
                    .no_proxy()
                    .referer(false)
                    .redirect(redirect::Policy::none())
                    .retry(retry::never())
                    .user_agent(concat!("Aionema/", env!("CARGO_PKG_VERSION")))
                    .connect_timeout(Duration::from_secs(15))
                    .timeout(Duration::from_secs(120))
                    .build()
                    .map_err(|_| Failure::Network)?,
            );
        }
        let client = self.client.as_ref().ok_or(Failure::Network)?;
        let mut current = url.clone();
        for hop in 0..=REDIRECTS {
            if started.elapsed() >= INSTALL_LIMIT {
                return Err(Failure::Network);
            }
            let response = client
                .get(current.clone())
                .header(ACCEPT_ENCODING, "identity")
                .send()
                .map_err(|_| Failure::Network)?;
            match response.status() {
                StatusCode::OK => {
                    if response.content_length().is_some_and(|size| size != bytes)
                        || response
                            .headers()
                            .get(CONTENT_ENCODING)
                            .is_some_and(|v| v != "identity")
                    {
                        return Err(Failure::Integrity);
                    }
                    return Ok(Box::new(TimedResponse { response, started }));
                }
                StatusCode::MOVED_PERMANENTLY
                | StatusCode::FOUND
                | StatusCode::SEE_OTHER
                | StatusCode::TEMPORARY_REDIRECT
                | StatusCode::PERMANENT_REDIRECT
                    if hop < REDIRECTS =>
                {
                    let location = response
                        .headers()
                        .get(LOCATION)
                        .and_then(|value| value.to_str().ok())
                        .ok_or(Failure::Redirect)?;
                    current = next_url(&current, location)?;
                }
                status if status.is_redirection() => return Err(Failure::Redirect),
                status => return Err(Failure::Status(status.as_u16())),
            }
        }
        Err(Failure::Redirect)
    }

    fn backoff(&self, attempt: u32) {
        std::thread::sleep(Duration::from_secs(1 << attempt));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_small_set_of_anonymous_https_redirects_is_valid() {
        let start = Url::parse("https://huggingface.co/org/repo/resolve/pin/file").unwrap();
        assert!(next_url(&start, "/api/resolve-cache/models/file").is_ok());
        assert!(next_url(&start, "https://cas-bridge.xethub.hf.co/file?sig=private").is_ok());
        for location in [
            "http://huggingface.co/file",
            "//unrelated.invalid/file",
            "https://127.0.0.1/",
            "https://user:pass@huggingface.co/file",
            "https://huggingface.co:5000/file",
            "https://huggingface.co.example.org/",
            "https://fake.hf.co/file",
            "https://cas-bridge.xethub.hf.co.evil.invalid/file?signature=secret",
            "https://huggingface.co/file#fragment",
        ] {
            let failure = next_url(&start, location).unwrap_err();
            assert_eq!(failure, Failure::Redirect);
            assert!(!failure.message().contains("secret"));
        }
    }
}
