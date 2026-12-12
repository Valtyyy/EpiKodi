//! `MpvEngine`: libmpv driven by one dedicated thread (ARCHITECTURE §3, §5.1).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use libmpv2::events::{Event, PropertyData};
use libmpv2::{Format, Mpv, mpv_end_file_reason, mpv_error};
use om_core::{EndReason, PlayTarget, PlayerCommand, PlayerEngine, PlayerError, PlayerEvent};
use tokio::sync::{broadcast, oneshot, watch};

use crate::StartError;
use crate::locale::check_c_numeric;
use crate::options::{BUILTIN_SCRIPTS_OFF, CLOSED_OPTIONS, MpvOptions};
use crate::render::{RenderClient, VideoOutput};

/// `time-pos` changes on every frame; this keeps subscribers from lagging.
const POSITION_INTERVAL: Duration = Duration::from_millis(250);
const EVENT_CAPACITY: usize = 256;

const OBS_TIME_POS: u64 = 1;
const OBS_DURATION: u64 = 2;
const OBS_PAUSE: u64 = 3;

pub(crate) enum Msg {
    Command(PlayerCommand, oneshot::Sender<Result<(), PlayerError>>),
    Property(String, oneshot::Sender<Result<String, PlayerError>>),
    /// Sent by mpv's wakeup callback: events are waiting.
    Wakeup,
    /// Sent by `VideoOutput` and `VideoRenderer` (`render.rs`).
    Video(VideoSignal),
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoSignal {
    OutputTaken,
    OutputDropped,
    RendererReady,
    RendererDropped,
}

/// libmpv behind `PlayerEngine`. Only the `mpv` thread calls the client API:
/// callers talk to it through a channel and never block on mpv.
pub struct MpvEngine {
    tx: mpsc::Sender<Msg>,
    events: broadcast::Sender<PlayerEvent>,
    /// Until `video_output` takes it.
    render_client: Mutex<Option<Arc<RenderClient>>>,
    video_drawn: watch::Receiver<bool>,
    thread: Option<JoinHandle<()>>,
}

impl MpvEngine {
    /// Checks `LC_NUMERIC=C` (set by `init_process_locale` at the start of
    /// `main`), then creates and initialises mpv on the `mpv` thread.
    pub fn start(options: MpvOptions) -> Result<Self, StartError> {
        options.check()?;
        check_c_numeric()?;

        let (tx, rx) = mpsc::channel();
        let (events, _) = broadcast::channel(EVENT_CAPACITY);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (drawn_tx, video_drawn) = watch::channel(false);
        let wake = tx.clone();
        let thread_events = events.clone();
        let thread = std::thread::Builder::new()
            .name("mpv".into())
            .spawn(move || {
                let _stopped = StoppedOnExit(thread_events.clone());
                let pending = Arc::new(AtomicBool::new(false));
                match create(&options, wake, pending.clone()) {
                    Ok((mpv, render_client)) => {
                        let _ = ready_tx.send(Ok(render_client));
                        Worker::new(mpv, thread_events, pending, drawn_tx).run(rx);
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| StartError::Thread(e.to_string()))?;

        match ready_rx.recv() {
            Ok(Ok(render_client)) => Ok(Self {
                tx,
                events,
                render_client: Mutex::new(Some(Arc::new(render_client))),
                video_drawn,
                thread: Some(thread),
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                let _ = thread.join();
                Err(StartError::Thread(
                    "le fil mpv s'est arrêté au démarrage".into(),
                ))
            }
        }
    }

    /// Reads any mpv property as a string, through the `mpv` thread.
    /// For diagnostics and tests; services use the `PlayerEngine` port.
    pub async fn property(&self, name: &str) -> Result<String, PlayerError> {
        let (reply, answer) = oneshot::channel();
        self.tx
            .send(Msg::Property(name.into(), reply))
            .map_err(|_| PlayerError::EngineStopped)?;
        answer.await.map_err(|_| PlayerError::EngineStopped)?
    }

    /// The right to draw the video, for the video surface; `None` once taken.
    /// From then on, a `Load` waits for the surface's renderer (see `VideoOutput`).
    pub fn video_output(&self) -> Option<VideoOutput> {
        let client = self
            .render_client
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()?;
        Some(VideoOutput::new(client, self.tx.clone()))
    }

    /// `true` while a renderer of the `VideoOutput` exists, i.e. while the
    /// video is actually drawn. Stays `false` when the surface never got one
    /// (no output taken, GL failure): a file then plays without video.
    pub fn video_drawn(&self) -> watch::Receiver<bool> {
        self.video_drawn.clone()
    }
}

#[async_trait]
impl PlayerEngine for MpvEngine {
    async fn send(&self, command: PlayerCommand) -> Result<(), PlayerError> {
        let (reply, answer) = oneshot::channel();
        self.tx
            .send(Msg::Command(command, reply))
            .map_err(|_| PlayerError::EngineStopped)?;
        answer.await.map_err(|_| PlayerError::EngineStopped)?
    }

    fn subscribe(&self) -> broadcast::Receiver<PlayerEvent> {
        self.events.subscribe()
    }
}

impl Drop for MpvEngine {
    fn drop(&mut self) {
        // Detach an untaken render client first, so that the `mpv` thread
        // releases the last handle and the core goes down with it.
        drop(
            self.render_client
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take(),
        );
        let _ = self.tx.send(Msg::Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Publishes `Stopped` when the `mpv` thread ends, panic included.
struct StoppedOnExit(broadcast::Sender<PlayerEvent>);

impl Drop for StoppedOnExit {
    fn drop(&mut self) {
        let _ = self.0.send(PlayerEvent::Stopped);
    }
}

/// Runs on the `mpv` thread.
fn create(
    options: &MpvOptions,
    wake: mpsc::Sender<Msg>,
    pending: Arc<AtomicBool>,
) -> Result<(Mpv, RenderClient), StartError> {
    let mut rejected = None;
    let result = Mpv::with_initializer(|init| {
        let mut set = |key: &str, value: &str, optional: bool| match init.set_property(key, value) {
            Ok(()) => Ok(()),
            Err(libmpv2::Error::Raw(code))
                if optional
                    && (code == mpv_error::OptionNotFound
                        || code == mpv_error::PropertyNotFound) =>
            {
                Ok(())
            }
            Err(e) => {
                rejected = Some((key.to_owned(), value.to_owned(), e.to_string()));
                Err(e)
            }
        };
        // Extra first: the closed options always have the last word.
        for (key, value) in &options.extra {
            set(key, value, false)?;
        }
        for (key, value) in CLOSED_OPTIONS {
            set(key, value, false)?;
        }
        for (key, value) in BUILTIN_SCRIPTS_OFF {
            set(key, value, true)?;
        }
        Ok(())
    });
    let mut mpv = match (result, rejected) {
        (Ok(mpv), _) => mpv,
        (Err(_), Some((key, value, reason))) => {
            return Err(StartError::Option { key, value, reason });
        }
        (Err(e), None) => return Err(StartError::Init(e.to_string())),
    };

    for (name, format, id) in [
        ("time-pos", Format::Double, OBS_TIME_POS),
        ("duration", Format::Double, OBS_DURATION),
        ("pause", Format::Flag, OBS_PAUSE),
    ] {
        mpv.observe_property(name, format, id)
            .map_err(|e| StartError::Init(format!("{name} : {e}")))?;
    }
    // Before the wakeup callback: returning an error once it is registered
    // would drop `Mpv` with it still set (see `Worker::drop`).
    let render_client = RenderClient::create(&mpv)?;
    // Called on an mpv thread: no client API call here, only wake ours up.
    // The flag coalesces bursts into a single message.
    mpv.set_wakeup_callback(move || {
        if !pending.swap(true, Ordering::AcqRel) {
            let _ = wake.send(Msg::Wakeup);
        }
    });
    Ok((mpv, render_client))
}

impl Drop for Worker {
    fn drop(&mut self) {
        // libmpv2 7 frees the wakeup closure *before* `mpv_destroy`, while mpv's
        // threads may still call it (a `time-pos` change during playback).
        // Unregister it first: mpv sets the callback under the same lock it
        // holds while calling it, so no call is in flight once this returns.
        // SAFETY: `ctx` is the live handle owned by `self.mpv`, used from the
        // `mpv` thread like every other client API call.
        unsafe {
            libmpv2_sys::mpv_set_wakeup_callback(self.mpv.ctx.as_ptr(), None, std::ptr::null_mut());
        }
        // `Mpv`'s drop only detaches this handle (`mpv_destroy`): while the
        // renderer still holds its own, the core keeps running, so stop the
        // file now. Without a renderer this is the last handle and the core
        // shuts down.
        let _ = self.mpv.command("stop", &[]);
    }
}

/// An mpv event copied out of mpv's buffer, which the next `wait_event` reuses.
enum Incoming {
    Shutdown,
    FileLoaded,
    EndFile(EndReason),
    PlaybackRestart,
    Position(f64),
    Duration(f64),
    Paused(bool),
    Failed(String),
    Ignored,
}

struct Worker {
    mpv: Mpv,
    events: broadcast::Sender<PlayerEvent>,
    pending: Arc<AtomicBool>,
    last_position: Option<f64>,
    last_sent: Option<(Instant, f64)>,
    video: VideoGate,
    /// Mirrors `video.renderer` for `MpvEngine::video_drawn`.
    drawn: watch::Sender<bool>,
    /// The latest `Load` received while the gate was closed.
    deferred: Option<(PlayTarget, Option<f64>)>,
}

/// A `Load` waits while a video surface was promised (`VideoOutput` taken)
/// and its render context does not exist yet: `loadfile` before the render
/// context would leave the file without video (ADR-0002 rule 3).
#[derive(Debug, Default)]
struct VideoGate {
    output: bool,
    renderer: bool,
}

impl VideoGate {
    fn closed(&self) -> bool {
        self.output && !self.renderer
    }
}

impl Worker {
    fn new(
        mpv: Mpv,
        events: broadcast::Sender<PlayerEvent>,
        pending: Arc<AtomicBool>,
        drawn: watch::Sender<bool>,
    ) -> Self {
        Self {
            mpv,
            events,
            pending,
            last_position: None,
            last_sent: None,
            video: VideoGate::default(),
            drawn,
            deferred: None,
        }
    }

    /// The only blocking point of the thread: no polling interval.
    fn run(mut self, rx: mpsc::Receiver<Msg>) {
        while let Ok(msg) = rx.recv() {
            match msg {
                Msg::Command(command, reply) => {
                    let _ = reply.send(self.apply(command));
                }
                Msg::Property(name, reply) => {
                    let value = self
                        .mpv
                        .get_property::<String>(&name)
                        .map_err(|e| PlayerError::Command(format!("{name} : {e}")));
                    let _ = reply.send(value);
                }
                Msg::Wakeup => {
                    if !self.drain() {
                        return;
                    }
                }
                Msg::Video(signal) => self.video(signal),
                Msg::Quit => return,
            }
        }
    }

    fn apply(&mut self, command: PlayerCommand) -> Result<(), PlayerError> {
        let mpv = &self.mpv;
        let result = match command {
            // Applied once the renderer exists (`video`).
            PlayerCommand::Load { target, start_s } if self.video.closed() => {
                self.deferred = Some((target, start_s));
                Ok(())
            }
            PlayerCommand::Load { target, start_s } => self.load(&target, start_s),
            PlayerCommand::SetPaused(paused) => mpv.set_property("pause", paused),
            PlayerCommand::Seek { position_s } => {
                let position = finite(position_s)?.max(0.0);
                mpv.command("seek", &[&position.to_string(), "absolute"])
            }
            PlayerCommand::Stop => {
                self.deferred = None;
                mpv.command("stop", &[])
            }
            PlayerCommand::SetVolume(volume) => {
                mpv.set_property("volume", finite(volume)?.clamp(0.0, 100.0))
            }
        };
        result.map_err(|e| PlayerError::Command(e.to_string()))
    }

    fn load(&self, target: &PlayTarget, start_s: Option<f64>) -> libmpv2::Result<()> {
        // A property rather than `loadfile`'s per-file options: their position
        // in the arguments changed in mpv 0.38 (new `index`), and Ubuntu 24.04
        // ships 0.37. Set on every load so a resume position never leaks to the
        // next file.
        let start = match start_s {
            Some(s) if s.is_finite() && s > 0.0 => s.to_string(),
            _ => "none".to_owned(),
        };
        self.mpv
            .set_property("start", start.as_str())
            .and_then(|()| {
                self.mpv
                    .command("loadfile", &[&target.to_mpv_arg(), "replace"])
            })
    }

    fn video(&mut self, signal: VideoSignal) {
        let was_closed = self.video.closed();
        match signal {
            VideoSignal::OutputTaken => self.video.output = true,
            VideoSignal::OutputDropped => self.video.output = false,
            VideoSignal::RendererReady => self.video.renderer = true,
            VideoSignal::RendererDropped => self.video.renderer = false,
        }
        // Before the deferred load below: whoever sees its `FileLoaded` already
        // knows whether the video is drawn.
        let renderer = self.video.renderer;
        self.drawn
            .send_if_modified(|drawn| std::mem::replace(drawn, renderer) != renderer);
        if !was_closed || self.video.closed() {
            return;
        }
        let Some((target, start_s)) = self.deferred.take() else {
            return;
        };
        if signal == VideoSignal::OutputDropped {
            // The surface is gone without ever drawing: play without video
            // rather than never.
            self.publish(PlayerEvent::Error(
                "surface vidéo indisponible : lecture sans image".into(),
            ));
        }
        if let Err(e) = self.load(&target, start_s) {
            self.publish(PlayerEvent::Error(format!("{target} : {e}")));
        }
    }

    /// Empties mpv's event queue. Returns `false` once mpv shuts down.
    fn drain(&mut self) -> bool {
        // Cleared before reading, so an event queued meanwhile wakes us again.
        self.pending.store(false, Ordering::Release);
        loop {
            let incoming = match self.mpv.wait_event(0.0) {
                None => return true,
                Some(event) => incoming(event),
            };
            match incoming {
                Incoming::Shutdown => return false,
                Incoming::FileLoaded => self.publish(PlayerEvent::FileLoaded),
                Incoming::EndFile(reason) => {
                    self.flush_position();
                    self.publish(PlayerEvent::EndFile(reason));
                }
                Incoming::PlaybackRestart => self.flush_position(),
                Incoming::Position(position) => self.position(position),
                Incoming::Duration(duration) => self.publish(PlayerEvent::Duration(duration)),
                Incoming::Paused(paused) => {
                    // Resume points are saved on pause (§5.1): send the exact position.
                    self.flush_position();
                    self.publish(PlayerEvent::Paused(paused));
                }
                Incoming::Failed(message) => {
                    // Only synchronous commands are used, so the only event that
                    // carries an error is `end-file`: report it as one too.
                    self.publish(PlayerEvent::Error(message));
                    self.publish(PlayerEvent::EndFile(EndReason::Error));
                }
                Incoming::Ignored => {}
            }
        }
    }

    fn position(&mut self, position: f64) {
        self.last_position = Some(position);
        let due = self
            .last_sent
            .is_none_or(|(at, _)| at.elapsed() >= POSITION_INTERVAL);
        if due {
            self.send_position(position);
        }
    }

    /// Sends the latest position if the throttle held it back.
    fn flush_position(&mut self) {
        if let Some(position) = self.last_position
            && self.last_sent.is_none_or(|(_, sent)| sent != position)
        {
            self.send_position(position);
        }
    }

    fn send_position(&mut self, position: f64) {
        self.last_sent = Some((Instant::now(), position));
        self.publish(PlayerEvent::Position(position));
    }

    fn publish(&self, event: PlayerEvent) {
        // No subscriber yet is not an error.
        let _ = self.events.send(event);
    }
}

fn incoming(event: libmpv2::Result<Event<'_>>) -> Incoming {
    match event {
        Ok(Event::Shutdown) => Incoming::Shutdown,
        Ok(Event::FileLoaded) => Incoming::FileLoaded,
        Ok(Event::EndFile(reason)) => Incoming::EndFile(end_reason(reason)),
        Ok(Event::PlaybackRestart) => Incoming::PlaybackRestart,
        Ok(Event::PropertyChange {
            change,
            reply_userdata,
            ..
        }) => match (reply_userdata, change) {
            (OBS_TIME_POS, PropertyData::Double(v)) => Incoming::Position(v),
            (OBS_DURATION, PropertyData::Double(v)) => Incoming::Duration(v),
            (OBS_PAUSE, PropertyData::Flag(v)) => Incoming::Paused(v),
            // `None` while no file is loaded.
            _ => Incoming::Ignored,
        },
        Ok(_) => Incoming::Ignored,
        Err(e) => Incoming::Failed(describe(&e)),
    }
}

fn end_reason(reason: libmpv2::EndFileReason) -> EndReason {
    match reason {
        mpv_end_file_reason::Eof => EndReason::Eof,
        mpv_end_file_reason::Stop => EndReason::Stop,
        mpv_end_file_reason::Quit => EndReason::Quit,
        mpv_end_file_reason::Redirect => EndReason::Redirect,
        _ => EndReason::Error,
    }
}

fn describe(error: &libmpv2::Error) -> String {
    match error {
        libmpv2::Error::Raw(code) if *code == mpv_error::LoadingFailed => {
            "fichier illisible".into()
        }
        libmpv2::Error::Raw(code) if *code == mpv_error::UnknownFormat => {
            "format non reconnu".into()
        }
        libmpv2::Error::Raw(code) if *code == mpv_error::NothingToPlay => {
            "aucune piste lisible".into()
        }
        other => format!("erreur mpv : {other}"),
    }
}

fn finite(value: f64) -> Result<f64, PlayerError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(PlayerError::Command(format!("valeur invalide : {value}")))
    }
}
