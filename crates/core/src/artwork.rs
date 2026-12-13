//! Artwork store port (ARCHITECTURE §4, "Enrichissement et cache").
//!
//! Images are kept on disk, resized, and named by content hash, in the data
//! directory rather than the XDG cache so the library stays browsable offline.
//! The port takes bytes or a source URL (the providers only hand out URLs) and
//! hands back a stable id; the TV (`artwork://`) and the phone
//! (`GET /api/v1/artwork/{id}`) read the image back by that id.
//!
//! Downloading, decoding and writing are the adapter's job: this module has no
//! I/O. Failures are `ArtworkError`, with `is_retryable` so the persistent
//! enrichment queue treats them like `MetadataError`.

use std::fmt;

use async_trait::async_trait;

/// What an image is for. It decides the size it is stored at, and matches the
/// `artwork.kind` column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArtworkKind {
    Poster,
    Backdrop,
    /// Episode still.
    Thumb,
    /// Album cover.
    Cover,
    /// Person photo.
    Photo,
}

impl ArtworkKind {
    /// Bounding box the image is shrunk into, in pixels. The aspect ratio is kept
    /// and a smaller image is never enlarged. Sized for a 1080p TV at the largest
    /// place each kind is drawn, with no 4K headroom: the files stay small.
    pub fn max_dimensions(self) -> (u32, u32) {
        match self {
            Self::Poster => (500, 750),
            Self::Backdrop => (1280, 720),
            Self::Thumb => (400, 400),
            Self::Cover => (600, 600),
            Self::Photo => (300, 450),
        }
    }

    /// Value of the `artwork.kind` column.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Poster => "poster",
            Self::Backdrop => "backdrop",
            Self::Thumb => "thumb",
            Self::Cover => "cover",
            Self::Photo => "photo",
        }
    }
}

/// Identifier of a stored image: the SHA-256 of the stored bytes, as 64 lowercase
/// hex digits. The only way to build one from outside is `parse`, so an id that
/// reaches an adapter can be used as a file name without further checks (no `/`,
/// no `..`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ArtworkId(String);

pub const ARTWORK_ID_LEN: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("identifiant d'image invalide")]
pub struct InvalidArtworkId;

impl ArtworkId {
    pub fn parse(raw: &str) -> Result<Self, InvalidArtworkId> {
        let valid = raw.len() == ARTWORK_ID_LEN
            && raw
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if valid {
            Ok(Self(raw.to_owned()))
        } else {
            Err(InvalidArtworkId)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ArtworkId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Outcome of a `store_*` call, with what the `artwork` row needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredArtwork {
    pub id: ArtworkId,
    /// Pixel size of the image as stored, after resizing.
    pub width: u32,
    pub height: u32,
}

/// An image read back from the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtworkImage {
    pub content_type: &'static str,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ArtworkError {
    /// Offline, DNS failure, timeout, connection reset.
    #[error("Image injoignable : {0}")]
    Unreachable(String),
    #[error("Le serveur d'images est en panne (HTTP {0})")]
    Server(u16),
    #[error("Le serveur d'images limite le nombre de requêtes, nouvel essai plus tard")]
    RateLimited { retry_after_secs: Option<u64> },
    /// The source answered 404 (or another 4xx): the image does not exist there.
    #[error("Image introuvable à cette adresse (HTTP {0})")]
    Missing(u16),
    #[error("Adresse d'image invalide : {0}")]
    InvalidUrl(String),
    /// Not decodable as an image of a supported format.
    #[error("Le contenu n'est pas une image exploitable")]
    NotAnImage,
    /// Over the download or decoded-size cap.
    #[error("Image trop volumineuse")]
    TooLarge,
    /// The local file system refused (disk full, permissions).
    #[error("Stockage des images indisponible : {0}")]
    Storage(String),
}

impl ArtworkError {
    /// Whether the same request may succeed later without user action.
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::Unreachable(_) | Self::Server(_) | Self::RateLimited { .. } | Self::Storage(_)
        )
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::Unreachable(_) => "artwork_unreachable",
            Self::Server(_) => "artwork_server_error",
            Self::RateLimited { .. } => "artwork_rate_limited",
            Self::Missing(_) => "artwork_missing",
            Self::InvalidUrl(_) => "artwork_invalid_url",
            Self::NotAnImage => "artwork_not_an_image",
            Self::TooLarge => "artwork_too_large",
            Self::Storage(_) => "artwork_storage",
        }
    }
}

#[async_trait]
pub trait ArtworkStore: Send + Sync {
    /// Decodes `bytes`, shrinks them to the size of `kind` and stores the result.
    /// The same image always gets the same id, and storing it twice is harmless.
    async fn store_bytes(
        &self,
        kind: ArtworkKind,
        bytes: Vec<u8>,
    ) -> Result<StoredArtwork, ArtworkError>;

    /// Downloads `url`, then `store_bytes`. Network failures are retryable.
    async fn store_url(&self, kind: ArtworkKind, url: &str) -> Result<StoredArtwork, ArtworkError>;

    /// `Ok(None)` for an unknown id.
    async fn get(&self, id: &ArtworkId) -> Result<Option<ArtworkImage>, ArtworkError>;

    async fn exists(&self, id: &ArtworkId) -> Result<bool, ArtworkError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_64_lowercase_hex_digits() {
        let ok = "a".repeat(64);
        assert_eq!(ArtworkId::parse(&ok).unwrap().as_str(), ok);
        for bad in [
            "",
            "abc",
            &"A".repeat(64),
            &"g".repeat(64),
            &"a".repeat(63),
            &"a".repeat(65),
            "../../etc/passwd",
            &format!("{}/", "a".repeat(63)),
            &format!("{}é", "a".repeat(62)),
        ] {
            assert!(ArtworkId::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn only_infrastructure_failures_are_retryable() {
        assert!(ArtworkError::Unreachable("x".into()).is_retryable());
        assert!(ArtworkError::Server(503).is_retryable());
        assert!(!ArtworkError::Missing(404).is_retryable());
        assert!(!ArtworkError::NotAnImage.is_retryable());
        assert!(!ArtworkError::TooLarge.is_retryable());
    }
}
