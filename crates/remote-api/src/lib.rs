//! Axum control API and remote web page, wired to the same services, and the
//! loopback stream gateway mpv reads shares through (a listener of its own).

mod artwork;
mod stream_gateway;

pub use artwork::artwork_router;
pub use stream_gateway::{CHUNK_SIZE, LoopbackStreamGateway, STREAMS_PER_SESSION};
