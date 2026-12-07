//! What the windows are shown. One plain snapshot, sent whole on every change.

use cliphop_core::{ClipMsg, DeviceInfo, FilesMeta};
use serde::Serialize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UiPhase {
    /// No session.
    #[default]
    Idle,
    /// Starting a session on this computer.
    Starting,
    /// Hosting a session.
    Hosting,
    /// Looking for the host.
    Connecting,
    /// Waiting for the person at the host to click Allow.
    Pending,
    /// In someone else's session.
    Joined,
    /// The link to the host dropped and is being rebuilt.
    Reconnecting,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipKind {
    Text,
    Image,
    Files,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipStatus {
    /// Copied here, on its way out.
    Sending,
    /// Copied here, delivered.
    Sent,
    /// Coming in from another computer.
    Receiving,
    /// Arrived.
    Ready,
    /// Did not make it.
    Failed,
    /// A big file copied here, waiting for the person to say "send".
    Confirm,
}

#[derive(Clone, Debug, Serialize)]
pub struct DeviceView {
    pub id: String,
    pub name: String,
    pub os: String,
    pub online: bool,
    pub host: bool,
    pub me: bool,
}

impl DeviceView {
    pub fn new(info: DeviceInfo, self_id: &str) -> Self {
        Self {
            me: info.id == self_id,
            id: info.id,
            name: info.name,
            os: info.os,
            online: info.online,
            host: info.host,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct RequestView {
    pub id: String,
    pub name: String,
    pub os: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct ClipView {
    pub id: String,
    pub kind: ClipKind,
    /// First line of the text, the file name, or "3 items".
    pub title: String,
    /// Bytes, for images and files.
    pub size: u64,
    pub width: u32,
    pub height: u32,
    /// How many things were copied, for files.
    pub count: usize,
    /// True when the one thing copied is a folder.
    pub folder: bool,
    /// Name of the computer it was copied on.
    pub origin: String,
    pub mine: bool,
    /// When it was copied, in milliseconds since 1970.
    pub ts: u64,
    pub status: ClipStatus,
    pub done: u64,
    pub total: u64,
    /// True while this is what Paste would give.
    pub on_clipboard: bool,
}

impl ClipView {
    pub fn from_clip(clip: &ClipMsg, mine: bool, status: ClipStatus) -> Self {
        let (kind, title, count) = if let Some(files) = &clip.files {
            (ClipKind::Files, files_title(files), files.top.len())
        } else if clip.text.is_none() && clip.image.is_some() {
            (ClipKind::Image, "Image".to_string(), 0)
        } else {
            let text = clip.text.as_deref().unwrap_or("Formatted text");
            (ClipKind::Text, first_line(text), 0)
        };
        let (width, height) = match (&clip.image, kind) {
            (Some(image), ClipKind::Image) => (image.width, image.height),
            _ => (0, 0),
        };
        let size = match kind {
            ClipKind::Text => 0,
            _ => clip.blob_size(),
        };
        let folder = clip
            .files
            .as_ref()
            .is_some_and(|files| match files.top.as_slice() {
                [one] => {
                    let inside = format!("{one}/");
                    files
                        .entries
                        .iter()
                        .any(|e| (e.dir && e.path == *one) || e.path.starts_with(&inside))
                }
                _ => false,
            });
        Self {
            id: clip.id.clone(),
            kind,
            title,
            size,
            width,
            height,
            count,
            folder,
            origin: clip.origin_name.clone(),
            mine,
            ts: clip.ts,
            status,
            done: 0,
            total: clip.blob_size(),
            on_clipboard: false,
        }
    }
}

fn files_title(files: &FilesMeta) -> String {
    match files.top.as_slice() {
        [one] => one.clone(),
        many => format!("{} items", many.len()),
    }
}

fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let short: String = line.chars().take(120).collect();
    if short.is_empty() {
        "Text".to_string()
    } else {
        short
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct UiState {
    pub phase: UiPhase,
    /// True when this computer started the session.
    pub hosting: bool,
    /// The session code in groups of four.
    pub code: Option<String>,
    /// This computer's name.
    pub name: String,
    /// `macos`, `windows` or `linux`.
    pub os: String,
    pub devices: Vec<DeviceView>,
    /// Host only: computers waiting for Allow.
    pub requests: Vec<RequestView>,
    /// Newest first.
    pub clips: Vec<ClipView>,
    /// False while "Share My Clipboard" is paused.
    pub sharing: bool,
    /// A message to show once, e.g. why the session ended.
    pub notice: Option<String>,
}

/// What the small paste hint shows.
#[derive(Clone, Debug, Serialize)]
pub struct HudPayload {
    pub text: String,
}
