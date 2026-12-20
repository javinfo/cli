//! javinfo REST API client (`https://api.javinfo.dev`).

mod client;
mod error;
mod types;
mod types_analytics;
mod types_catalog;
mod types_discover;
mod types_public;
mod types_resolve;
mod types_vision;

pub use client::{JavinfoClient, DEFAULT_BASE_URL};
pub use error::ApiError;
#[allow(unused_imports)] // re-export surface (some types used only by tests/future callers)
pub use types::{
    ActressRich, ApiErrorBody, DownloadLink, MovieExtra, MovieResponse, MovieResult,
    ProfileResponse, Streams, TorrentLink, ALL_PROVIDERS,
};
#[allow(unused_imports)]
pub use types_analytics::{
    AnalyticsIdolDoc, CostarEntry, GenreCountPair, GenreMover, IdolCostarsResponse,
    IdolOhlcResponse, IdolStatsResponse, IdolTimelineResponse, LeaderboardEntry,
    LeaderboardResponse, MarketGenres, MarketResponse, MarketVolumeWeek, OhlcCandle,
    StudioCountPair, TimelineMonth,
};
#[allow(unused_imports)]
pub use types_catalog::{
    Idol, IdolFilter, IdolIds, IdolResponse, IdolTeaser, IdolsRequest, IdolsResponse,
    QueryFilter, QueryHit, QueryHitExtra, QueryRequest, QueryResponse,
};
#[allow(unused_imports)]
pub use types_discover::{
    CalendarDay, CalendarResponse, DiscoverRandomResponse, DiscoverStatsResponse, DiscoveryList,
    DiscoveryMeta, DuelResponse, ForYouBasis, ForYouResponse, GenreCount, GenresResponse,
    MovieCard, SeriesResponse, SimilarResponse, SimilarScore, StudioCount, StudiosResponse,
    SuggestItem, SuggestResponse, TagCount, TagsResponse,
};
#[allow(unused_imports)]
pub use types_public::{HealthResponse, PublicStatusResponse, SourceHealth, StatsResponse};
#[allow(unused_imports)]
pub use types_resolve::{
    ProvenanceCandidate, ProvenanceField, ResolveAvailability, ResolveBatchItem,
    ResolveBatchRequest, ResolveBatchResponse, ResolveCard, ResolveCompareResponse, ResolveCore,
    ResolveProvenanceResponse, ResolveResponse, ResolveShared, ResolveStreamsResponse,
};
#[allow(unused_imports)]
pub use types_vision::{
    VisionCallMeta, VisionClipCandidate, VisionClipResponse, VisionFeedbackRequest,
    VisionFeedbackResponse, VisionImageCandidate, VisionImageResponse, VisionMatchedFrame,
    VisionMovie,
};
