//! javinfo REST API client (`https://api.javinfo.dev`).

mod client;
mod error;
mod types;

pub use client::{JavinfoClient, DEFAULT_BASE_URL};
#[allow(unused_imports)] // public surface for future commands
pub use error::ApiError;
#[allow(unused_imports)]
pub use types::{
    DownloadLink, MovieExtra, MovieResponse, MovieResult, ProfileResponse, Streams, TorrentLink,
};
