//! HTTP / API failures mapped to short, human-readable CLI messages.
//!
//! Documented status codes (https://javinfo.dev/llms.txt):
//! - `401` missing or invalid API key
//! - `402` insufficient balance
//! - `404` no provider returned a valid result (miss or all upstreams timed out)
//! - `429` rate limit; honor `Retry-After`

use std::fmt;

use thiserror::Error;

use super::types::ApiErrorBody;

#[derive(Debug, Error)]
pub enum ApiError {
    #[error(
        "missing or invalid API key — run `javinfo login` (keys from https://app.javinfo.dev)"
    )]
    Unauthorized,

    #[error(
        "insufficient balance — top up at https://app.javinfo.dev (failed lookups are not charged)"
    )]
    PaymentRequired,

    /// 404: no match or every upstream timed out.
    #[error("{0}")]
    NotFound(String),

    /// Rare / defensive — not listed in public llms.txt but may appear from the edge.
    #[error("{0}")]
    Unprocessable(String),

    #[error("{message}")]
    RateLimited {
        message: String,
        retry_after: Option<u64>,
    },

    #[error("{message}")]
    Status {
        status: u16,
        message: String,
    },

    #[error("{message}")]
    Http {
        message: String,
        #[source]
        source: reqwest::Error,
    },

    #[error("{0}")]
    Decode(String),
}

impl ApiError {
    pub fn from_status(status: u16, body: Option<ApiErrorBody>, retry_after: Option<u64>) -> Self {
        let raw = body
            .as_ref()
            .and_then(|b| b.message.as_deref().or(b.error.as_deref()))
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .unwrap_or("");

        match status {
            401 => Self::Unauthorized,
            402 => Self::PaymentRequired,
            404 => Self::NotFound(humanize_not_found(raw)),
            422 => Self::Unprocessable(humanize_unprocessable(raw)),
            429 => Self::RateLimited {
                message: humanize_rate_limited(raw, retry_after),
                retry_after,
            },
            _ => Self::Status {
                status,
                message: humanize_status(status, raw),
            },
        }
    }

    pub fn from_reqwest(err: reqwest::Error) -> Self {
        Self::Http {
            message: humanize_reqwest(&err),
            source: err,
        }
    }

    pub fn retry_after(&self) -> Option<u64> {
        match self {
            Self::RateLimited { retry_after, .. } => *retry_after,
            _ => None,
        }
    }

    pub fn from_decode(err: impl fmt::Display) -> Self {
        Self::Decode(format!(
            "got a response we could not read ({err}) — try again or check api.javinfo.dev status"
        ))
    }
}

impl From<reqwest::Error> for ApiError {
    fn from(err: reqwest::Error) -> Self {
        Self::from_reqwest(err)
    }
}

fn humanize_not_found(api_message: &str) -> String {
    // Public contract: 404 = no valid result (miss or all upstreams timed out).
    // Prefer a clear next-step line; keep a short API hint when it adds signal.
    let base = "nothing found — wrong code, every provider timed out, or the title is not indexed";
    let hint = "try another code, drop `--providers`, or see docs.javinfo.dev";

    if api_message.is_empty() {
        return format!("{base}. {hint}");
    }

    // Avoid "not found: not found…" noise if the body already says that.
    let lower = api_message.to_ascii_lowercase();
    if lower.contains("no video") || lower.contains("not found") || lower.contains("no result") {
        return format!("{base}. {hint}");
    }

    format!("{base} ({api_message}). {hint}")
}

fn humanize_unprocessable(api_message: &str) -> String {
    if api_message.is_empty() {
        "the API could not process that request — check the code and provider list".into()
    } else {
        format!("the API could not process that request — {api_message}")
    }
}

fn humanize_rate_limited(api_message: &str, retry_after: Option<u64>) -> String {
    let wait = match retry_after {
        Some(0) | None => "wait a moment".to_string(),
        Some(1) => "wait about 1 second".to_string(),
        Some(s) => format!("wait about {s} seconds"),
    };
    if api_message.is_empty() {
        format!("rate limited — {wait} and try again")
    } else {
        format!("rate limited — {wait} and try again ({api_message})")
    }
}

fn humanize_status(status: u16, api_message: &str) -> String {
    let kind = match status {
        400 => "bad request",
        403 => "forbidden",
        408 => "request timed out upstream",
        413 => "payload too large — file exceeds the upload limit",
        414 => "URI too long — use a POST body where supported",
        499 => "request aborted",
        503 => "service unavailable — provider paused or visual search unavailable",
        504 => "gateway timeout — upstream timed out",
        500..=599 => "API server error",
        _ => "API error",
    };
    if api_message.is_empty() {
        format!("{kind} (HTTP {status})")
    } else {
        format!("{kind} (HTTP {status}): {api_message}")
    }
}

fn humanize_reqwest(err: &reqwest::Error) -> String {
    if err.is_timeout() {
        return "request timed out talking to the API — check your network and try again".into();
    }
    if err.is_connect() {
        return "could not reach the API — check your network or base_url in config".into();
    }
    if err.is_request() {
        return format!("could not build the API request ({err})");
    }
    if err.is_body() || err.is_decode() {
        return format!("could not read the API response ({err})");
    }
    format!("network error talking to the API ({err})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_documented_status_codes() {
        assert!(matches!(
            ApiError::from_status(401, None, None),
            ApiError::Unauthorized
        ));
        assert!(matches!(
            ApiError::from_status(402, None, None),
            ApiError::PaymentRequired
        ));

        let n = ApiError::from_status(
            404,
            Some(ApiErrorBody {
                code: None,
                message: Some("no video found — try removing pinned providers".into()),
                error: None,
            }),
            None,
        );
        let s = n.to_string();
        assert!(s.contains("nothing found"), "{s}");
        assert!(!s.to_ascii_lowercase().contains("not found: not found"));

        let r = ApiError::from_status(429, None, Some(12));
        let s = r.to_string();
        assert!(s.contains("rate limited"), "{s}");
        assert!(s.contains("12"), "{s}");
    }

    #[test]
    fn unauthorized_points_at_login() {
        let s = ApiError::Unauthorized.to_string();
        assert!(s.contains("javinfo login"), "{s}");
        assert!(s.contains("app.javinfo.dev"), "{s}");
    }

    #[test]
    fn payment_mentions_top_up() {
        let s = ApiError::PaymentRequired.to_string();
        assert!(s.contains("top up"), "{s}");
        assert!(s.contains("app.javinfo.dev"), "{s}");
    }

    #[test]
    fn hono_error_payload_and_extended_statuses() {
        let body: ApiErrorBody =
            serde_json::from_str(r#"{"error":"payload too large","code":"PAYLOAD_TOO_LARGE"}"#)
                .unwrap();
        let e = ApiError::from_status(413, Some(body), None);
        let s = e.to_string();
        assert!(s.contains("payload too large"), "{s}");
        assert!(s.contains("upload limit"), "{s}");

        let cases = [
            (414, "URI too long"),
            (499, "request aborted"),
            (503, "service unavailable"),
            (504, "gateway timeout"),
        ];
        for (status, needle) in cases {
            let err = ApiError::from_status(
                status,
                Some(ApiErrorBody {
                    code: None,
                    message: None,
                    error: Some("detail".into()),
                }),
                None,
            );
            let msg = err.to_string();
            assert!(msg.contains(needle), "status {status}: {msg}");
            assert!(msg.contains("detail"), "status {status}: {msg}");
        }
    }
}
