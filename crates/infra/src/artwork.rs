//! `ArtworkStore` on the local file system, fed by HTTP downloads.
//!
//! Layout: `<root>/<id>.jpg`, where `<id>` is the SHA-256 of the file. The root
//! is under the data directory, never the XDG cache, which may be purged while
//! the library must stay browsable offline (ARCHITECTURE §4).
//!
//! Format: every image is re-encoded as JPEG (quality 85). The `image` crate can
//! only write WebP losslessly, which makes photographic posters several times
//! larger, whereas lossy JPEG is small, decodable by WebKitGTK and by any phone,
//! and its encoder is deterministic, so the same input always gets the same id.
//! Transparency is flattened onto black, the colour of the TV theme.
//!
//! Untrusted input: the download is capped, the decoder runs with dimension and
//! allocation limits (decompression bombs), and the server's `Content-Type` is
//! ignored in favour of sniffing the bytes. Writes go through a temporary file
//! in the same directory and a rename, so a reader never sees a partial image.
//! Decoding and file I/O run on the blocking pool.

use std::io::{Cursor, Write};
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{
    DynamicImage, ExtendedColorType, ImageDecoder, ImageError, ImageReader, Limits, RgbImage,
};
use om_core::{
    ArtworkError, ArtworkId, ArtworkImage, ArtworkKind, ArtworkStore, SettingsView, StoredArtwork,
};
use reqwest::StatusCode;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

const USER_AGENT: &str = concat!("open-mosaik/", env!("CARGO_PKG_VERSION"));
const CONTENT_TYPE: &str = "image/jpeg";
const EXTENSION: &str = "jpg";
const JPEG_QUALITY: u8 = 85;
/// Provider originals are a few MB; anything beyond this is not artwork.
const DEFAULT_MAX_DOWNLOAD: u64 = 20 * 1024 * 1024;
/// Decoder limits: a small file can declare an enormous canvas.
const MAX_SOURCE_SIDE: u32 = 12_000;
const MAX_DECODE_ALLOC: u64 = 256 * 1024 * 1024;
/// Same bound as reqwest's default policy.
const MAX_REDIRECTS: usize = 10;
/// A decode can hold up to `MAX_DECODE_ALLOC` plus the resize buffers: running
/// a few at a time keeps a burst of enrichment jobs from exhausting memory and
/// the blocking pool.
const MAX_CONCURRENT_DECODES: usize = 2;

#[derive(Debug, thiserror::Error)]
#[error("client HTTP des images impossible à créer : {0}")]
pub struct ArtworkInitError(String);

pub struct FileArtworkStore {
    /// `None` in an offline store: stored images are served, downloads fail.
    client: Option<reqwest::Client>,
    root: PathBuf,
    settings: SettingsView,
    max_download: u64,
    decode_permits: Semaphore,
}

impl FileArtworkStore {
    /// `root` is created on the first write, so an unwritable data directory does
    /// not stop the app from starting: reads then answer "unknown id".
    pub fn new(root: PathBuf, settings: SettingsView) -> Result<Self, ArtworkInitError> {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .redirect(redirect_policy())
            .build()
            .map_err(|e| ArtworkInitError(e.without_url().to_string()))?;
        Ok(Self {
            client: Some(client),
            ..Self::offline(root, settings)
        })
    }

    /// A store without HTTP client, for when `new` fails (no TLS roots, for
    /// instance): images already on disk are still served, `store_bytes` still
    /// works, and `store_url` answers a retryable `Unreachable`. The app must
    /// start without artwork downloads rather than not at all (§9).
    pub fn offline(root: PathBuf, settings: SettingsView) -> Self {
        Self {
            client: None,
            root,
            settings,
            max_download: DEFAULT_MAX_DOWNLOAD,
            decode_permits: Semaphore::new(MAX_CONCURRENT_DECODES),
        }
    }

    /// Lowers the size cap of a download and of `store_bytes`; for tests.
    #[must_use]
    pub fn with_max_download(mut self, bytes: u64) -> Self {
        self.max_download = bytes;
        self
    }

    fn path_of(&self, id: &ArtworkId) -> PathBuf {
        // `ArtworkId` is 64 hex digits: no separator, no `..`.
        self.root.join(format!("{id}.{EXTENSION}"))
    }

    async fn download(&self, url: &str) -> Result<Vec<u8>, ArtworkError> {
        let url = reqwest::Url::parse(url).map_err(|e| ArtworkError::InvalidUrl(e.to_string()))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(ArtworkError::InvalidUrl(format!(
                "schéma {} non pris en charge",
                url.scheme()
            )));
        }
        let Some(client) = &self.client else {
            return Err(ArtworkError::Unreachable(
                "client HTTP indisponible".to_owned(),
            ));
        };
        // An idle timeout, not a total one: a 20 MB original on a slow link may
        // take longer than `network.timeout_ms` while data keeps arriving.
        let timeout = Duration::from_millis(u64::from(self.settings.current().network_timeout_ms));
        let mut response = tokio::time::timeout(timeout, client.get(url).send())
            .await
            .map_err(|_| timed_out())?
            .map_err(transport_error)?;
        let status = response.status();
        if !status.is_success() {
            return Err(status_error(status, &response));
        }
        if response
            .content_length()
            .is_some_and(|len| len > self.max_download)
        {
            return Err(ArtworkError::TooLarge);
        }
        // `Content-Length` can be absent or false: count what actually arrives.
        let mut body = Vec::new();
        while let Some(chunk) = tokio::time::timeout(timeout, response.chunk())
            .await
            .map_err(|_| timed_out())?
            .map_err(transport_error)?
        {
            if (body.len() + chunk.len()) as u64 > self.max_download {
                return Err(ArtworkError::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
}

fn timed_out() -> ArtworkError {
    ArtworkError::Unreachable("délai dépassé".to_owned())
}

/// Redirects stay on http(s) and never lead to this machine or the LAN: a
/// provider URL must not turn the TV into a proxy towards local services.
fn redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error("trop de redirections");
        }
        let url = attempt.url();
        if !matches!(url.scheme(), "http" | "https") || is_local_host(url) {
            return attempt.stop();
        }
        attempt.follow()
    })
}

fn is_local_host(url: &reqwest::Url) -> bool {
    let Some(host) = url.host_str() else {
        return true;
    };
    // `host_str` keeps the brackets of an IPv6 literal.
    let host = host.trim_start_matches('[').trim_end_matches(']');
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => is_local_v4(ip),
        Ok(IpAddr::V6(ip)) => {
            let first = ip.segments()[0];
            ip.is_loopback()
                || ip.is_unspecified()
                // Unique local (fc00::/7) and link-local (fe80::/10).
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80
                || ip.to_ipv4_mapped().is_some_and(is_local_v4)
        }
        Err(_) => {
            let domain = host.trim_end_matches('.').to_ascii_lowercase();
            domain == "localhost" || domain.ends_with(".localhost")
        }
    }
}

fn is_local_v4(ip: Ipv4Addr) -> bool {
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
}

fn transport_error(error: reqwest::Error) -> ArtworkError {
    // Without the URL, which may carry a provider key.
    let error = error.without_url();
    let reason = if error.is_timeout() {
        "délai dépassé"
    } else if error.is_connect() {
        "connexion impossible"
    } else {
        "erreur réseau"
    };
    ArtworkError::Unreachable(reason.to_owned())
}

fn status_error(status: StatusCode, response: &reqwest::Response) -> ArtworkError {
    match status {
        StatusCode::TOO_MANY_REQUESTS => ArtworkError::RateLimited {
            retry_after_secs: response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse().ok()),
        },
        s if s.is_server_error() => ArtworkError::Server(s.as_u16()),
        s => ArtworkError::Missing(s.as_u16()),
    }
}

/// Decodes, shrinks and re-encodes. Returns the JPEG and its pixel size.
fn process(kind: ArtworkKind, bytes: Vec<u8>) -> Result<(Vec<u8>, u32, u32), ArtworkError> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| ArtworkError::NotAnImage)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SOURCE_SIDE);
    limits.max_image_height = Some(MAX_SOURCE_SIDE);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    reader.limits(limits);
    let decode_error = |e: ImageError| match e {
        ImageError::Limits(_) => ArtworkError::TooLarge,
        _ => ArtworkError::NotAnImage,
    };
    let mut decoder = reader.into_decoder().map_err(decode_error)?;
    // `into_decoder` does not reserve the output buffer like `decode` does.
    if decoder.total_bytes() > MAX_DECODE_ALLOC {
        return Err(ArtworkError::TooLarge);
    }
    // The re-encoded JPEG drops EXIF, so a rotated scan or photo must be turned
    // upright here or it would be shown sideways for good.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut decoded = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    decoded.apply_orientation(orientation);

    let (max_w, max_h) = kind.max_dimensions();
    // `resize` keeps the aspect ratio but would also enlarge a small image.
    let fitted = if decoded.width() > max_w || decoded.height() > max_h {
        decoded.resize(max_w, max_h, FilterType::Lanczos3)
    } else {
        decoded
    };
    let rgb = flatten(&fitted);

    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, JPEG_QUALITY)
        .encode(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            ExtendedColorType::Rgb8,
        )
        // Deterministic for a given image: retrying would fail the same way.
        .map_err(|_| ArtworkError::NotAnImage)?;
    Ok((jpeg, rgb.width(), rgb.height()))
}

/// JPEG has no alpha: blend onto black rather than keep whatever colour the
/// transparent pixels happen to hold.
fn flatten(image: &DynamicImage) -> RgbImage {
    if !image.color().has_alpha() {
        return image.to_rgb8();
    }
    let rgba = image.to_rgba8();
    let mut rgb = RgbImage::new(rgba.width(), rgba.height());
    for (src, dst) in rgba.pixels().zip(rgb.pixels_mut()) {
        let alpha = u16::from(src[3]);
        for c in 0..3 {
            dst[c] = ((u16::from(src[c]) * alpha + 127) / 255) as u8;
        }
    }
    rgb
}

fn hash_of(bytes: &[u8]) -> ArtworkId {
    let digest = Sha256::digest(bytes);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    ArtworkId::parse(&hex).expect("SHA-256 hex is a valid id")
}

/// Atomic: a reader sees the whole file or none. Content addressing makes an
/// existing file identical, so it is left alone.
fn write_atomically(root: &Path, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if path.is_file() {
        return Ok(());
    }
    std::fs::create_dir_all(root)?;
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

fn storage_error(e: impl std::fmt::Display) -> ArtworkError {
    ArtworkError::Storage(e.to_string())
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ArtworkError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(storage_error)
}

#[async_trait]
impl ArtworkStore for FileArtworkStore {
    async fn store_bytes(
        &self,
        kind: ArtworkKind,
        bytes: Vec<u8>,
    ) -> Result<StoredArtwork, ArtworkError> {
        if bytes.len() as u64 > self.max_download {
            return Err(ArtworkError::TooLarge);
        }
        let root = self.root.clone();
        let _permit = self.decode_permits.acquire().await.map_err(storage_error)?;
        let (jpeg, width, height) = tokio::task::spawn_blocking(move || process(kind, bytes))
            .await
            // A decoder panic comes from the input itself: retrying the same
            // bytes would panic again, so it is not a retryable storage error.
            .map_err(|e| {
                if e.is_panic() {
                    ArtworkError::NotAnImage
                } else {
                    storage_error(e)
                }
            })??;
        blocking(move || {
            let id = hash_of(&jpeg);
            let path = root.join(format!("{id}.{EXTENSION}"));
            write_atomically(&root, &path, &jpeg).map_err(storage_error)?;
            Ok(StoredArtwork { id, width, height })
        })
        .await?
    }

    async fn store_url(&self, kind: ArtworkKind, url: &str) -> Result<StoredArtwork, ArtworkError> {
        let bytes = self.download(url).await?;
        self.store_bytes(kind, bytes).await
    }

    async fn get(&self, id: &ArtworkId) -> Result<Option<ArtworkImage>, ArtworkError> {
        let path = self.path_of(id);
        match blocking(move || std::fs::read(path)).await? {
            Ok(bytes) => Ok(Some(ArtworkImage {
                content_type: CONTENT_TYPE,
                bytes,
            })),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(storage_error(e)),
        }
    }

    async fn exists(&self, id: &ArtworkId) -> Result<bool, ArtworkError> {
        let path = self.path_of(id);
        blocking(move || path.is_file()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirects_to_this_machine_or_the_lan_are_refused() {
        for local in [
            "http://localhost/a.jpg",
            "http://img.localhost./a.jpg",
            "http://127.0.0.1:8420/api",
            "http://10.0.0.1/",
            "http://192.168.1.1/",
            "http://169.254.169.254/",
            "http://0.0.0.0/",
            "http://[::1]/",
            "http://[fd00::1]/",
            "http://[fe80::1]/",
            "http://[::ffff:192.168.1.1]/",
        ] {
            assert!(
                is_local_host(&reqwest::Url::parse(local).unwrap()),
                "{local}"
            );
        }
        for public in [
            "https://image.tmdb.org/t/p/original/a.jpg",
            "http://93.184.216.34/",
        ] {
            assert!(
                !is_local_host(&reqwest::Url::parse(public).unwrap()),
                "{public}"
            );
        }
    }
}
