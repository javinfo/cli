use thiserror::Error;

use super::types::ApiErrorBody;

#[derive(Debug, Error)]
pub enum ApiError {
    #[error("missing or invalid API key (401) — run `javinfo login`")]
    Unauthorized,

    #[error("insufficient balance (402) — top up at https://app.javinfo.dev")]
    PaymentRequired,

    #[error("not found: {0}")]
    NotFound(String),

    #[error("provider cannot satisfy request (422): {0}")]
    Unprocessable(String),

    #[error("rate limited (429) — retry after {retry_after_secs:?}s: {message}")]
    RateLimited {
        message: String,
        retry_after_secs: Option<u64>,
    },

    #[error("API error ({status}): {message}")]
    Status { status: u16, message: String },

    #[error(transparent)]
    Http(#[from] reqwest::Error),

    #[error("decode response: {0}")]
    Decode(String),
}

impl ApiError {
    pub fn from_status(status: u16, body: Option<ApiErrorBody>, retry_after: Option<u64>) -> Self {
        let message = body
            .as_ref()
            .and_then(|b| b.message.clone())
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| format!("HTTP {status}"));

        match status {
            401 => Self::Unauthorized,
            402 => Self::PaymentRequired,
            404 => Self::NotFound(message),
            422 => Self::Unprocessable(message),
            429 => Self::RateLimited {
                message,
                retry_after_secs: retry_after,
            },
            _ => Self::Status { status, message },
        }
    }
}
