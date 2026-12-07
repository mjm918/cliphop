//! Ties the session, the clipboard and the windows together.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow, bail};
use cliphop_core::{
    Config, EndReason, Event, LocalClip, Phase, ReceivedClip, Session, SessionCode,
    blob::plan_files,
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::{
    clipboard,
    state::{ClipKind, ClipStatus, ClipView, DeviceView, RequestView, UiPhase, UiState},
    windows,
};

/// Files bigger than this are not sent until the person says so.
const BIG_FILE_BYTES: u64 = 100 * 1024 * 1024;
/// How many clips the Recent list keeps.
const RECENT_MAX: usize = 20;
/// After we write to the clipboard, a change of the same kind this soon is
/// our own write coming back, even if its fingerprint differs a little.
const ECHO_WINDOW: Duration = Duration::from_millis(900);

pub struct Engine {
    app: AppHandle,
    shared: Mutex<Shared>,
    /// Keeps "read the clipboard" and "write the clipboard" from overlapping.
    clip_lock: tokio::sync::Mutex<()>,
    data_dir: PathBuf,
    cache_dir: PathBuf,
    /// Everything ClipHop saves from other computers lives under here.
    cache_root: PathBuf,
}

struct Shared {
    ui: UiState,
    session: Option<Session>,
    /// Goes up with every new session, so late events from an old one are dropped.
    generation: u64,
    /// Big file copies waiting for "send".
    waiting: HashMap<String, LocalClip>,
    /// Fingerprint of the newest clipboard content we know about.
    last_sig: Option<u64>,
    /// When we last wrote to the clipboard, and what kind.
    applied: Option<(Instant, ClipKind)>,
}

impl Engine {
    pub fn new(app: AppHandle, dirs: Dirs) -> Arc<Self> {
        let ui = UiState {
            name: device_name(),
            os: std::env::consts::OS.to_string(),
            sharing: true,
            ..Default::default()
        };
        Arc::new(Self {
            app,
            shared: Mutex::new(Shared {
                ui,
                session: None,
                generation: 0,
                waiting: HashMap::new(),
                last_sig: None,
                applied: None,
            }),
            clip_lock: tokio::sync::Mutex::new(()),
            data_dir: dirs.data,
            cache_dir: dirs.cache,
            cache_root: dirs.cache_root,
        })
    }

    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn snapshot(&self) -> UiState {
        self.lock().ui.clone()
    }

    /// Sends the current state to every window.
    fn push(&self) {
        let ui = self.snapshot();
        let _ = self.app.emit("state", &ui);
    }

    fn config(&self) -> Config {
        let ui = self.snapshot();
        Config {
            device_name: ui.name,
            os: ui.os,
            data_dir: self.data_dir.clone(),
            inbox_dir: self.cache_dir.join("inbox"),
        }
    }

    fn outbox(&self) -> PathBuf {
        self.cache_dir.join("outbox")
    }

    /// Clears everything about a session and goes back to the start screen.
    fn reset(&self, notice: Option<String>) {
        let mut sh = self.lock();
        sh.session = None;
        sh.generation += 1;
        sh.waiting.clear();
        let ui = &mut sh.ui;
        ui.phase = UiPhase::Idle;
        ui.hosting = false;
        ui.code = None;
        ui.devices.clear();
        ui.requests.clear();
        ui.clips.clear();
        ui.notice = notice;
    }

    // ------------------------------------------------------- commands ----

    pub async fn start(self: &Arc<Self>) -> Result<()> {
        let generation = {
            let mut sh = self.lock();
            if sh.ui.phase != UiPhase::Idle {
                bail!("A session is already running.");
            }
            sh.ui.phase = UiPhase::Starting;
            sh.ui.notice = None;
            sh.generation += 1;
            sh.generation
        };
        self.push();

        match Session::host(self.config()).await {
            Ok((session, events)) => {
                let kept = {
                    let mut sh = self.lock();
                    let current = sh.generation == generation;
                    if current {
                        sh.ui.hosting = true;
                        sh.ui.code = Some(session.code().grouped());
                        sh.session = Some(session.clone());
                    }
                    current
                };
                if !kept {
                    // The person backed out while it was starting.
                    session.shutdown().await;
                    return Ok(());
                }
                self.spawn_pump(events, generation);
                self.push();
                Ok(())
            }
            Err(e) => {
                self.reset(Some(format!("Could not start a session. {e:#}")));
                self.push();
                Err(e)
            }
        }
    }

    pub async fn join(self: &Arc<Self>, code: &str) -> Result<()> {
        let code = SessionCode::parse(code)?;
        let generation = {
            let mut sh = self.lock();
            if sh.ui.phase != UiPhase::Idle {
                bail!("A session is already running.");
            }
            sh.ui.phase = UiPhase::Connecting;
            sh.ui.notice = None;
            sh.ui.code = Some(code.grouped());
            sh.generation += 1;
            sh.generation
        };
        self.push();

        match Session::join(self.config(), code).await {
            Ok((session, events)) => {
                let kept = {
                    let mut sh = self.lock();
                    let current = sh.generation == generation;
                    if current {
                        sh.session = Some(session.clone());
                    }
                    current
                };
                if !kept {
                    session.shutdown().await;
                    return Ok(());
                }
                self.spawn_pump(events, generation);
                Ok(())
            }
            Err(e) => {
                self.reset(Some(format!("Could not join. {e:#}")));
                self.push();
                Err(e)
            }
        }
    }

    /// Ends the session (host) or leaves it (member). Also backs out of a
    /// start or join that is still in progress.
    pub async fn end(self: &Arc<Self>) {
        let session = self.lock().session.clone();
        self.reset(None);
        self.push();
        if let Some(session) = session {
            session.shutdown().await;
        }
    }

    pub fn answer_join(&self, id: &str, allow: bool) {
        let session = {
            let mut sh = self.lock();
            sh.ui.requests.retain(|r| r.id != id);
            sh.session.clone()
        };
        if let Some(session) = session {
            session.respond_join(id, allow);
        }
        self.push();
        windows::question_done(&self.app);
    }

    /// True while a computer is waiting to be let in.
    pub fn has_requests(&self) -> bool {
        !self.lock().ui.requests.is_empty()
    }

    pub fn set_sharing(&self, on: bool) {
        self.lock().ui.sharing = on;
        self.push();
    }

    pub fn clear_notice(&self) {
        self.lock().ui.notice = None;
        self.push();
    }

    /// Puts the session code on the clipboard without sharing it as a clip.
    pub async fn copy_code(self: &Arc<Self>) -> Result<()> {
        let code = self
            .lock()
            .ui
            .code
            .clone()
            .ok_or_else(|| anyhow!("There is no session."))?;
        let _guard = self.clip_lock.lock().await;
        let sig = tokio::task::spawn_blocking(move || clipboard::write_text(&code)).await??;
        let mut sh = self.lock();
        sh.last_sig = Some(sig);
        sh.applied = Some((Instant::now(), ClipKind::Text));
        Ok(())
    }

    /// Sends a big file copy the person has now confirmed.
    pub async fn send_waiting(self: &Arc<Self>, id: &str) -> Result<()> {
        let local = {
            let mut sh = self.lock();
            sh.ui.clips.retain(|c| c.id != id);
            sh.waiting.remove(id)
        };
        self.push();
        match local {
            Some(local) => self.publish(local).await,
            None => Ok(()),
        }
    }

    // ------------------------------------------------- local clipboard ----

    /// Called when the system clipboard changed.
    pub async fn on_clipboard_change(self: &Arc<Self>) {
        // When the change was noticed, before any waiting or reading.
        let noticed = Instant::now();
        let _guard = self.clip_lock.lock().await;
        let in_session = {
            let sh = self.lock();
            sh.session.is_some() && matches!(sh.ui.phase, UiPhase::Hosting | UiPhase::Joined)
        };
        if !in_session {
            return;
        }
        tracing::debug!("the clipboard changed");

        let outbox = self.outbox();
        let snapshot = match tokio::task::spawn_blocking(move || clipboard::read(&outbox)).await {
            Ok(Ok(Some(snapshot))) => snapshot,
            Ok(Ok(None)) => {
                tracing::debug!("nothing in this copy to share");
                return;
            }
            Ok(Err(e)) => {
                tracing::warn!("could not read the clipboard: {e:#}");
                return;
            }
            Err(_) => return,
        };

        let sharing = {
            let mut sh = self.lock();
            if sh.last_sig == Some(snapshot.sig) {
                return;
            }
            sh.last_sig = Some(snapshot.sig);
            // Our own write coming back, read a little differently by the system.
            if let Some((when, kind)) = sh.applied {
                if noticed.saturating_duration_since(when) < ECHO_WINDOW && kind == snapshot.kind {
                    return;
                }
            }
            // Files we saved from another computer are never a new copy. Without
            // this, two computers could send the same files back and forth.
            let ours = !snapshot.local.files.is_empty()
                && snapshot
                    .local
                    .files
                    .iter()
                    .all(|path| path.starts_with(&self.cache_root));
            if ours {
                return;
            }
            // A real copy on this computer: nothing from the list is on the
            // clipboard any more.
            for clip in &mut sh.ui.clips {
                clip.on_clipboard = false;
            }
            sh.ui.sharing
        };
        // Sharing is paused, or nobody else is here to send it to.
        let alone = !self.lock().ui.devices.iter().any(|d| !d.me && d.online);
        if !sharing || alone {
            self.push();
            return;
        }

        let local = snapshot.local;
        if !local.files.is_empty() {
            let paths = local.files.clone();
            let plan = tokio::task::spawn_blocking(move || plan_files(&paths)).await;
            match plan {
                Ok(Ok((files, _))) if files.total > BIG_FILE_BYTES => {
                    self.hold_for_confirm(local, files);
                    self.push();
                    return;
                }
                Ok(Ok(_)) => {}
                Ok(Err(e)) => {
                    tracing::warn!("cannot send the copied files: {e:#}");
                    self.push();
                    return;
                }
                Err(_) => return,
            }
        }
        if let Err(e) = self.publish(local).await {
            tracing::warn!("could not send the clip: {e:#}");
        }
        self.push();
    }

    /// Lists a big file copy as "waiting" until the person clicks Send.
    fn hold_for_confirm(&self, local: LocalClip, files: cliphop_core::FilesMeta) {
        let mut sh = self.lock();
        let clip = cliphop_core::ClipMsg {
            id: format!("waiting-{}", now_ms()),
            origin_name: sh.ui.name.clone(),
            ts: now_ms(),
            files: Some(files),
            ..Default::default()
        };
        let view = ClipView::from_clip(&clip, true, ClipStatus::Confirm);
        // Only one copy can be waiting: a newer one replaces it.
        let old: Vec<String> = sh.waiting.keys().cloned().collect();
        sh.ui.clips.retain(|c| !old.contains(&c.id));
        sh.waiting.clear();
        sh.waiting.insert(clip.id.clone(), local);
        add_clip(&mut sh.ui, view);
    }

    async fn publish(self: &Arc<Self>, local: LocalClip) -> Result<()> {
        let Some(session) = self.lock().session.clone() else {
            return Ok(());
        };
        let published = session.publish(local).await?;
        if published.targets == 0 {
            // Nobody else is in the session yet.
            return Ok(());
        }
        let status = if published.clip.has_blob() {
            ClipStatus::Sending
        } else {
            ClipStatus::Sent
        };
        let view = ClipView::from_clip(&published.clip, true, status);
        add_clip(&mut self.lock().ui, view);
        self.push();
        Ok(())
    }

    // ---------------------------------------------------- session events ----

    fn spawn_pump(self: &Arc<Self>, mut events: UnboundedReceiver<Event>, generation: u64) {
        let engine = self.clone();
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                if engine.lock().generation != generation {
                    break;
                }
                engine.on_event(event).await;
            }
        });
    }

    async fn on_event(self: &Arc<Self>, event: Event) {
        match event {
            Event::Phase(phase) => {
                match phase {
                    Phase::Hosting => self.lock().ui.phase = UiPhase::Hosting,
                    Phase::Connecting => self.lock().ui.phase = UiPhase::Connecting,
                    Phase::Pending => self.lock().ui.phase = UiPhase::Pending,
                    Phase::Joined => self.lock().ui.phase = UiPhase::Joined,
                    Phase::Reconnecting => self.lock().ui.phase = UiPhase::Reconnecting,
                    Phase::Ended { reason } => self.reset(end_notice(reason)),
                }
                self.push();
            }
            Event::Roster(devices) => {
                {
                    let mut sh = self.lock();
                    let self_id = sh
                        .session
                        .as_ref()
                        .map(|s| s.self_id().to_string())
                        .unwrap_or_default();
                    sh.ui.devices = devices
                        .into_iter()
                        .map(|d| DeviceView::new(d, &self_id))
                        .collect();
                }
                self.push();
            }
            Event::JoinRequest { id, name, os } => {
                {
                    let mut sh = self.lock();
                    sh.ui.requests.retain(|r| r.id != id);
                    sh.ui.requests.push(RequestView { id, name, os });
                }
                self.push();
                // Bring the screen up so the person sees the question, but
                // leave the keyboard with whatever they are typing in.
                windows::show_main_quietly(&self.app);
                windows::ask_attention(&self.app);
            }
            Event::JoinRequestGone { id } => {
                self.lock().ui.requests.retain(|r| r.id != id);
                self.push();
                windows::question_done(&self.app);
            }
            Event::ClipIncoming { clip } => {
                let view = ClipView::from_clip(&clip, false, ClipStatus::Receiving);
                add_clip(&mut self.lock().ui, view);
                self.push();
            }
            Event::ClipProgress {
                id, done, total, ..
            } => {
                {
                    let mut sh = self.lock();
                    if let Some(clip) = sh.ui.clips.iter_mut().find(|c| c.id == id) {
                        clip.done = done;
                        clip.total = total;
                    }
                }
                self.push();
            }
            Event::ClipReady(received) => self.on_clip_ready(received).await,
            Event::ClipFailed { id, error } => {
                tracing::warn!("clip {id} failed: {error}");
                self.set_status(&id, ClipStatus::Failed);
            }
            Event::ClipSent { id } => self.set_status(&id, ClipStatus::Sent),
            Event::ClipSendFailed { id, error } => {
                tracing::warn!("sending clip {id} failed: {error}");
                self.set_status(&id, ClipStatus::Failed);
            }
        }
    }

    fn set_status(&self, id: &str, status: ClipStatus) {
        {
            let mut sh = self.lock();
            if let Some(clip) = sh.ui.clips.iter_mut().find(|c| c.id == id) {
                clip.status = status;
                if status == ClipStatus::Sent {
                    clip.done = clip.total;
                }
            }
        }
        self.push();
    }

    /// A clip from another computer is fully here: list it and put it on the
    /// clipboard.
    async fn on_clip_ready(self: &Arc<Self>, received: ReceivedClip) {
        let id = received.clip.id.clone();
        let origin = received.clip.origin_name.clone();
        {
            let mut sh = self.lock();
            let mut view = ClipView::from_clip(&received.clip, false, ClipStatus::Ready);
            view.done = view.total;
            add_clip(&mut sh.ui, view);
        }

        let guard = self.clip_lock.lock().await;
        let applied = tokio::task::spawn_blocking(move || clipboard::apply(&received)).await;
        match applied {
            Ok(Ok((sig, kind))) => {
                let mut sh = self.lock();
                sh.last_sig = Some(sig);
                sh.applied = Some((Instant::now(), kind));
                for clip in &mut sh.ui.clips {
                    clip.on_clipboard = clip.id == id;
                }
            }
            Ok(Err(e)) => tracing::warn!("could not put clip {id} on the clipboard: {e:#}"),
            Err(_) => {}
        }
        drop(guard);
        self.push();

        let on_clipboard = self
            .lock()
            .ui
            .clips
            .iter()
            .any(|c| c.id == id && c.on_clipboard);
        if on_clipboard {
            windows::show_hud(&self.app, format!("Copied from {origin}"));
        }
    }
}

/// Adds a clip at the top of the Recent list, replacing one with the same id.
fn add_clip(ui: &mut UiState, view: ClipView) {
    ui.clips.retain(|c| c.id != view.id);
    ui.clips.insert(0, view);
    ui.clips.truncate(RECENT_MAX);
}

fn end_notice(reason: EndReason) -> Option<String> {
    let text = match reason {
        EndReason::Left => return None,
        EndReason::HostEnded => "The session was ended on the other computer.",
        EndReason::NotFound => {
            "No session found for that code. Check the code, and that the other computer is on."
        }
        EndReason::Denied => "The other computer did not allow this one to join.",
        EndReason::BadCode => "That code was not accepted.",
        EndReason::Full => "That session is full.",
    };
    Some(text.to_string())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// A friendly name for this computer.
fn device_name() -> String {
    #[cfg(target_os = "macos")]
    {
        // The name set in System Settings, e.g. "Sam's MacBook Pro".
        if let Ok(out) = std::process::Command::new("scutil")
            .args(["--get", "ComputerName"])
            .output()
        {
            let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if out.status.success() && !name.is_empty() {
                return name;
            }
        }
    }
    let host = gethostname::gethostname().to_string_lossy().into_owned();
    let host = host.trim_end_matches(".local").trim().to_string();
    if host.is_empty() {
        "Computer".to_string()
    } else {
        host
    }
}

/// Where the app keeps its files.
pub struct Dirs {
    /// Small things that must last: this computer's key.
    pub data: PathBuf,
    /// Things that can be thrown away: files on their way in or out.
    pub cache: PathBuf,
    /// The top of the throw-away folder, shared by every test profile.
    pub cache_root: PathBuf,
}

pub fn dirs(app: &AppHandle) -> Result<Dirs> {
    let mut data = app.path().app_data_dir()?;
    let cache_root = app.path().app_cache_dir()?;
    let mut cache = cache_root.clone();
    if let Some(profile) = crate::profile() {
        data = data.join("profiles").join(&profile);
        cache = cache.join("profiles").join(&profile);
    }
    std::fs::create_dir_all(&data)?;
    std::fs::create_dir_all(&cache)?;
    Ok(Dirs {
        data,
        cache,
        cache_root,
    })
}
