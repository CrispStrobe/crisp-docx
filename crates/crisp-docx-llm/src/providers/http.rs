//! What all HTTP providers share: sending, retrying and reading the answer.

use std::time::Duration;

use reqwest::{Client, RequestBuilder, StatusCode};

use crate::Error;

/// Retries if there was no answer at all. The server may just not be running.
pub(super) const FEW_RETRIES: u32 = 2;

pub(super) fn client(provider: &'static str) -> Result<Client, Error> {
    Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|source| Error::Http { provider, source })
}

/// Send a request and return the body of the answer. Rate limits, overload and
/// lost connections are retried; other errors would only happen again. Nor is
/// there a retry if the server asks for a much longer wait than the retries
/// would take: then a quota is used up.
pub(super) async fn send(
    provider: &'static str,
    request: RequestBuilder,
    retries: u32,
) -> Result<Vec<u8>, Error> {
    let longest_wait = Duration::from_secs(2 << retries.min(6));
    let mut attempt = 0;
    loop {
        let this = request
            .try_clone()
            .ok_or_else(|| Error::Config(format!("{provider}: request cannot be repeated")))?;
        let (error, allowed, wait) = match once(this).await {
            Ok((status, _, body)) if status.is_success() => return Ok(body),
            Ok((status, wait, body)) => {
                let error = Error::Api {
                    provider,
                    status: status.as_u16(),
                    body: truncate(&String::from_utf8_lossy(&body), 400),
                };
                let allowed = if is_temporary(status) { retries } else { 0 };
                (error, allowed, wait)
            }
            Err(source) => {
                let error = Error::Http { provider, source };
                (error, retries.min(FEW_RETRIES), None)
            }
        };
        let wait = wait.unwrap_or_else(|| backoff(attempt));
        if attempt >= allowed || wait > longest_wait {
            return Err(error);
        }
        attempt += 1;
        tracing::warn!(%error, attempt, ?wait, "trying again");
        tokio::time::sleep(wait).await;
    }
}

async fn once(
    request: RequestBuilder,
) -> Result<(StatusCode, Option<Duration>, Vec<u8>), reqwest::Error> {
    let response = request.send().await?;
    let header = response.headers().get("retry-after");
    // The header may also hold a date, which none of the providers sends.
    let wait = header
        .and_then(|value| value.to_str().ok()?.trim().parse::<f64>().ok())
        .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok());
    Ok((response.status(), wait, response.bytes().await?.to_vec()))
}

fn is_temporary(status: StatusCode) -> bool {
    matches!(status.as_u16(), 408 | 429 | 500 | 502 | 503 | 504 | 529)
}

/// 1, 2, 4 … seconds, and up to half of that more, so that requests which
/// failed together do not come back together.
fn backoff(attempt: u32) -> Duration {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let part = f64::from(now.map_or(0, |t| t.subsec_nanos()) % 1000) / 1000.0;
    Duration::from_secs(1 << attempt.min(6)).mul_f64(1.0 + part / 2.0)
}

/// The first `n` characters of `s`.
fn truncate(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((end, _)) => format!("{}…", &s[..end]),
        None => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_counts_characters() {
        assert_eq!(truncate("äöü", 2), "äö…");
        assert_eq!(truncate("äöü", 3), "äöü");
    }

    #[test]
    fn waits_grow() {
        for attempt in 0..6 {
            let (wait, base) = (backoff(attempt).as_secs_f64(), f64::from(1 << attempt));
            assert!((base..=1.5 * base).contains(&wait), "{attempt}: {wait}");
        }
    }
}
