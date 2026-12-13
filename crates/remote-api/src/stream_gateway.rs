//! Loopback stream gateway (ADR-0004 §2, ARCHITECTURE §5.3): mpv reads a
//! share through `http://127.0.0.1:<port>/stream/<token>`, never `smb://`.
//!
//! A listener of its own, apart from the control API: bound to 127.0.0.1
//! only, on an ephemeral port, never mounted on the LAN listener. It is bound
//! at the first `open`, not at startup: no port is open while no share is
//! played, and a bind failure only refuses share playback (with
//! `smb_playback_unavailable`), retried at the next `play`, instead of
//! failing the app.
//!
//! One session at a time, one random 256-bit token per session. The gateway
//! knows neither SMB nor credentials: it reads through `SourceProvider::read_at`
//! of the registry's guarded provider, so a failed read counts toward the
//! source's health like any other call. Neither tokens, request paths nor
//! credentials reach the log (ADR-0004 §2, checked by a test).

mod range;
#[cfg(test)]
mod tests;

use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::stream::{self, Stream};
use om_core::playback::SMB_PLAYBACK_UNAVAILABLE;
use om_core::{AppError, EntryRef, PlayTarget, SourceError, SourceProvider, StreamGateway};
use tokio::net::TcpListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinHandle;

use range::{ByteRange, RangeRequest};

const STREAM_ROUTE: &str = "/stream/{token}";
/// Random bytes per token: twice the 128 bits ADR-0004 asks for, the size of
/// the control API's device tokens.
const TOKEN_BYTES: usize = 32;
/// One `read_at` per chunk. At least 1 MiB: every SMB round trip costs about
/// 40 ms whatever its size (ADR-0004 rule 3). With hyper polling the body
/// only when the socket takes more, a stream holds one chunk at a time.
pub const CHUNK_SIZE: usize = 1 << 20;
/// Responses of one session streaming at once. mpv opens a second
/// connection while seeking and drops the first: a few is plenty, and a
/// local process holding the token cannot pile up reads on the share.
pub const STREAMS_PER_SESSION: usize = 4;

/// Where the gateway writes what goes wrong. Never given a token or a path.
type Log = Arc<dyn Fn(&str) + Send + Sync>;

/// `StreamGateway` over a loopback axum listener. Built by the composition
/// root and shared with `PlaybackService`; dropping it stops the listener.
pub struct LoopbackStreamGateway {
    sessions: Arc<Sessions>,
    listener: tokio::sync::Mutex<Option<Listening>>,
}

struct Listening {
    addr: SocketAddr,
    server: JoinHandle<()>,
}

/// State shared with the listener's handlers.
struct Sessions {
    current: Mutex<Option<Arc<Session>>>,
    log: Log,
}

/// One playback: what `/stream/<token>` serves until it is revoked.
struct Session {
    token: String,
    target: PlayTarget,
    provider: Arc<dyn SourceProvider>,
    entry: EntryRef,
    size: u64,
    content_type: &'static str,
    /// Set once the session is replaced, closed or revoked: its streams still
    /// running end at their next chunk.
    revoked: AtomicBool,
    streams: Arc<Semaphore>,
}

impl Session {
    fn revoke(&self) {
        self.revoked.store(true, Ordering::SeqCst);
    }

    fn is_revoked(&self) -> bool {
        self.revoked.load(Ordering::SeqCst)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Sessions {
    /// The current session if `token` is its own.
    fn find(&self, token: &str) -> Option<Arc<Session>> {
        let session = lock(&self.current).clone()?;
        (!session.is_revoked() && same_token(&session.token, token)).then_some(session)
    }

    fn replace(&self, session: Arc<Session>) {
        if let Some(previous) = lock(&self.current).replace(session) {
            previous.revoke();
        }
    }

    fn revoke_if(&self, matches: impl FnOnce(&Session) -> bool) {
        let mut current = lock(&self.current);
        if current.as_deref().is_some_and(matches)
            && let Some(session) = current.take()
        {
            session.revoke();
        }
    }
}

/// Compares every byte whatever the first difference: the time taken does
/// not tell a local process how much of a guess was right.
fn same_token(expected: &str, given: &str) -> bool {
    let (expected, given) = (expected.as_bytes(), given.as_bytes());
    expected.len() == given.len()
        && expected
            .iter()
            .zip(given)
            .fold(0u8, |diff, (a, b)| diff | (a ^ b))
            == 0
}

/// From the OS CSPRNG, hex-encoded: only characters `PlayTarget::loopback`
/// accepts, and nothing a URL would reinterpret.
fn new_token() -> Result<String, AppError> {
    let mut bytes = [0u8; TOKEN_BYTES];
    getrandom::fill(&mut bytes).map_err(|_| unavailable())?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn unavailable() -> AppError {
    AppError::new(
        SMB_PLAYBACK_UNAVAILABLE,
        "La lecture depuis un partage réseau est indisponible.",
    )
    .with_suggestion("Réessayez ; si le problème persiste, redémarrez l'application.")
}

/// mpv probes the content itself; the type only helps it pick a demuxer
/// first. Unknown extensions are plain bytes.
fn content_type(entry: &EntryRef) -> &'static str {
    let extension = entry
        .as_str()
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase());
    match extension.as_deref() {
        Some("mkv") => "video/x-matroska",
        Some("mp4" | "m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("avi") => "video/x-msvideo",
        Some("mov") => "video/quicktime",
        Some("ts" | "m2ts") => "video/mp2t",
        Some("mpg" | "mpeg") => "video/mpeg",
        Some("mp3") => "audio/mpeg",
        Some("flac") => "audio/flac",
        Some("ogg" | "oga") => "audio/ogg",
        Some("opus") => "audio/opus",
        Some("m4a") => "audio/mp4",
        Some("wav") => "audio/wav",
        _ => "application/octet-stream",
    }
}

/// What a failed read was, without its details: a `SourceError` can carry
/// the share's address or a file path, which stay out of the log.
fn error_kind(error: &SourceError) -> &'static str {
    match error {
        SourceError::Unreachable(_) => "source injoignable",
        SourceError::Timeout => "délai dépassé",
        SourceError::CredentialsRefused => "identifiants refusés",
        SourceError::NotFound(_) => "fichier introuvable",
        SourceError::InvalidEntry(_) | SourceError::Unsupported(_) | SourceError::Unlisted(_) => {
            "chemin refusé"
        }
        SourceError::Io(_) => "erreur de lecture",
    }
}

impl Default for LoopbackStreamGateway {
    fn default() -> Self {
        Self::new()
    }
}

impl LoopbackStreamGateway {
    pub fn new() -> Self {
        Self::with_log(Arc::new(|line| eprintln!("stream gateway: {line}")))
    }

    fn with_log(log: Log) -> Self {
        Self {
            sessions: Arc::new(Sessions {
                current: Mutex::new(None),
                log,
            }),
            listener: tokio::sync::Mutex::new(None),
        }
    }

    /// The loopback address the gateway listens on, binding it first if
    /// needed (again if the listener stopped). Never anything but 127.0.0.1.
    pub async fn listen(&self) -> Result<SocketAddr, AppError> {
        let mut listening = self.listener.lock().await;
        if let Some(current) = listening.as_ref()
            && !current.server.is_finished()
        {
            return Ok(current.addr);
        }
        let bound = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .and_then(|listener| Ok((listener.local_addr()?, listener)));
        let (addr, listener) = bound.map_err(|e| {
            (self.sessions.log)(&format!("cannot listen on the loopback: {e}"));
            unavailable()
        })?;
        let router = router(self.sessions.clone());
        let log = self.sessions.log.clone();
        let server = tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, router).await {
                log(&format!("listener stopped: {e}"));
            }
        });
        *listening = Some(Listening { addr, server });
        Ok(addr)
    }
}

impl Drop for LoopbackStreamGateway {
    fn drop(&mut self) {
        // Aborting the accept loop leaves its connection tasks running, and
        // they hold `sessions`: revoking ends their streams at the next chunk.
        self.sessions.revoke_if(|_| true);
        if let Some(listening) = self.listener.get_mut().take() {
            listening.server.abort();
        }
    }
}

#[async_trait]
impl StreamGateway for LoopbackStreamGateway {
    async fn open(
        &self,
        provider: Arc<dyn SourceProvider>,
        entry: EntryRef,
        size: u64,
    ) -> Result<PlayTarget, AppError> {
        let port = self.listen().await?.port();
        let token = new_token()?;
        // Fixed message: the error must not carry the token.
        let target = PlayTarget::loopback(port, format!("stream/{token}"))
            .map_err(|_| AppError::internal("cible de la passerelle refusée"))?;
        self.sessions.replace(Arc::new(Session {
            token,
            target: target.clone(),
            provider,
            content_type: content_type(&entry),
            entry,
            size,
            revoked: AtomicBool::new(false),
            streams: Arc::new(Semaphore::new(STREAMS_PER_SESSION)),
        }));
        Ok(target)
    }

    fn close(&self) {
        self.sessions.revoke_if(|_| true);
    }

    fn revoke(&self, target: &PlayTarget) {
        self.sessions.revoke_if(|session| session.target == *target);
    }
}

fn router(sessions: Arc<Sessions>) -> Router {
    // `get` also answers `HEAD`, with the same headers and no body.
    Router::new()
        .route(STREAM_ROUTE, get(stream))
        .with_state(sessions)
}

async fn stream(
    State(sessions): State<Arc<Sessions>>,
    token: Result<Path<String>, PathRejection>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    // Unknown, revoked and malformed tokens all get the same bare 404.
    let Some(session) = token.ok().and_then(|Path(token)| sessions.find(&token)) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let size = session.size;
    let requested = headers
        .get(header::RANGE)
        .map_or(RangeRequest::Whole, |value| {
            range::parse(value.as_bytes(), size)
        });
    let (status, range) = match requested {
        RangeRequest::Whole => (StatusCode::OK, None),
        RangeRequest::Part(range) => (StatusCode::PARTIAL_CONTENT, Some(range)),
        RangeRequest::Unsatisfiable => {
            return (
                StatusCode::RANGE_NOT_SATISFIABLE,
                [
                    (header::ACCEPT_RANGES, HeaderValue::from_static("bytes")),
                    (
                        header::CONTENT_RANGE,
                        header_value(format!("bytes */{size}")),
                    ),
                ],
            )
                .into_response();
        }
    };
    let (start, length) = range.map_or((0, size), |r| (r.start, r.len()));
    let mut response_headers = HeaderMap::new();
    response_headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    response_headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(session.content_type),
    );
    response_headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    if let Some(ByteRange { start, end }) = range {
        response_headers.insert(
            header::CONTENT_RANGE,
            header_value(format!("bytes {start}-{end}/{size}")),
        );
    }
    if method == Method::HEAD || length == 0 {
        return (status, response_headers, Body::empty()).into_response();
    }
    let Ok(permit) = session.streams.clone().try_acquire_owned() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"))],
        )
            .into_response();
    };
    let body = Body::from_stream(chunks(Reader {
        session,
        offset: start,
        end: start + length,
        log: sessions.log.clone(),
        _permit: permit,
    }));
    (status, response_headers, body).into_response()
}

/// Only built from digits, `bytes`, `-`, `/` and `*`.
fn header_value(text: String) -> HeaderValue {
    HeaderValue::try_from(text).unwrap_or_else(|_| HeaderValue::from_static("bytes */0"))
}

struct Reader {
    session: Arc<Session>,
    offset: u64,
    /// Exclusive.
    end: u64,
    log: Log,
    /// Held while the response streams: released when hyper drops the body.
    _permit: OwnedSemaphorePermit,
}

/// The body, read lazily: hyper polls it only when the socket accepts more,
/// so a paused mpv stops the reads (back-pressure). An error ends the body
/// short of its `Content-Length`: hyper drops the connection, mpv reports a
/// read error and playback goes to its error state, resume point kept.
fn chunks(reader: Reader) -> impl Stream<Item = io::Result<Bytes>> + Send {
    stream::try_unfold(reader, |mut reader| async move {
        if reader.offset >= reader.end {
            return Ok(None);
        }
        if reader.session.is_revoked() {
            return Err(io::Error::other("session revoked"));
        }
        let want = usize::try_from(reader.end - reader.offset)
            .unwrap_or(usize::MAX)
            .min(CHUNK_SIZE);
        let mut buf = vec![0; want];
        let session = &reader.session;
        let read = session
            .provider
            .read_at(&session.entry, reader.offset, &mut buf)
            .await;
        let n = match read {
            Ok(0) => {
                (reader.log)("the file is shorter than announced, response cut short");
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
            }
            Ok(n) => n.min(want),
            Err(e) => {
                (reader.log)(&format!(
                    "read failed ({}), response cut short",
                    error_kind(&e)
                ));
                return Err(io::Error::other(error_kind(&e)));
            }
        };
        buf.truncate(n);
        reader.offset += n as u64;
        Ok(Some((Bytes::from(buf), reader)))
    })
}
