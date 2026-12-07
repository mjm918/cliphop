//! The bridge to the system clipboard: notice a copy, read it, and put
//! something that came from another computer onto it.
//!
//! Everything here blocks, so callers run it off the async runtime.

use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use anyhow::{Result, anyhow};
use clipboard_rs::{
    Clipboard, ClipboardContent, ClipboardContext, ContentFormat, RustImageData, common::RustImage,
};
#[cfg(not(target_os = "macos"))]
use clipboard_rs::{ClipboardHandler, ClipboardWatcher, ClipboardWatcherContext};
use cliphop_core::{LocalClip, LocalImage, ReceivedClip};
use tokio::sync::mpsc::UnboundedSender;

use crate::state::ClipKind;

/// What is on the clipboard right now, ready to send.
pub struct Snapshot {
    pub local: LocalClip,
    pub kind: ClipKind,
    /// Fingerprint of the content. Two reads of the same content match, which
    /// is how we tell our own writes apart from a real copy.
    pub sig: u64,
}

/// The one clipboard handle, kept for the life of the app. On Linux the
/// program that put something on the clipboard has to stay around to hand it
/// out, so this must not be opened and dropped per call.
static CONTEXT: OnceLock<Mutex<ClipboardContext>> = OnceLock::new();

fn with_clipboard<T>(run: impl FnOnce(&ClipboardContext) -> Result<T>) -> Result<T> {
    if CONTEXT.get().is_none() {
        let ctx = ClipboardContext::new().map_err(|e| anyhow!("cannot open the clipboard: {e}"))?;
        let _ = CONTEXT.set(Mutex::new(ctx));
    }
    let ctx = CONTEXT
        .get()
        .ok_or_else(|| anyhow!("cannot open the clipboard"))?
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    run(&ctx)
}

#[cfg(not(target_os = "macos"))]
struct Notifier(UnboundedSender<()>);

#[cfg(not(target_os = "macos"))]
impl ClipboardHandler for Notifier {
    fn on_clipboard_change(&mut self) {
        let _ = self.0.send(());
    }
}

/// Starts a thread that pings `tx` every time the clipboard changes.
pub fn start_watcher(tx: UnboundedSender<()>) {
    std::thread::Builder::new()
        .name("clipboard-watcher".into())
        .spawn(move || watch(tx))
        .ok();
}

/// Mac: the system keeps a counter that goes up with every copy, and there
/// is no way to be told about it, so we look at the counter a few times a
/// second.
///
/// The clipboard library has a watcher like this too, but it skips the very
/// first copy on a Mac where nothing was copied since login (the counter
/// starts at zero there, and it reads zero as "not started yet").
#[cfg(target_os = "macos")]
fn watch(tx: UnboundedSender<()>) {
    use objc2_app_kit::NSPasteboard;

    let pasteboard = NSPasteboard::generalPasteboard();
    let mut last = pasteboard.changeCount();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(250));
        let now = pasteboard.changeCount();
        if now != last {
            last = now;
            if tx.send(()).is_err() {
                return;
            }
        }
    }
}

/// Windows and Linux tell us when the clipboard changes.
#[cfg(not(target_os = "macos"))]
fn watch(tx: UnboundedSender<()>) {
    match ClipboardWatcherContext::new() {
        Ok(mut watcher) => {
            watcher.add_handler(Notifier(tx));
            watcher.start_watch();
        }
        Err(e) => tracing::error!("cannot watch the clipboard: {e}"),
    }
}

/// Reads the clipboard. Returns `None` when there is nothing to share, or
/// when the content is marked private (password managers do this).
pub fn read(outbox: &Path) -> Result<Option<Snapshot>> {
    with_clipboard(|ctx| read_from(ctx, outbox))
}

fn read_from(ctx: &ClipboardContext, outbox: &Path) -> Result<Option<Snapshot>> {
    let formats = ctx.available_formats().unwrap_or_default();
    // Only the names of the kinds of thing on the clipboard, never the content.
    tracing::debug!(?formats, "reading the clipboard");
    if formats.iter().any(|f| is_private_format(f)) {
        return Ok(None);
    }

    // Files first: a file copy also carries the names as text and sometimes
    // an icon, and those are not what the person means.
    if let Ok(files) = ctx.get_files() {
        let paths: Vec<PathBuf> = files
            .iter()
            .map(|f| to_path(f))
            .filter(|p| p.exists())
            .collect();
        if !paths.is_empty() {
            return Ok(Some(Snapshot {
                sig: sig_files(&paths),
                kind: ClipKind::Files,
                local: LocalClip {
                    files: paths,
                    ..Default::default()
                },
            }));
        }
    }

    let text = ctx.get_text().ok().filter(|t| !t.is_empty());
    let html = ctx.get_html().ok().filter(|h| !h.is_empty());
    // A picture counts only when there is no text. Office apps put a picture
    // of the text next to the text itself, and nobody wants that sent.
    let image = if text.is_none() && ctx.has(ContentFormat::Image) {
        ctx.get_image().ok().filter(|i| !i.is_empty())
    } else {
        None
    };
    if text.is_none() && html.is_none() && image.is_none() {
        return Ok(None);
    }

    let sig = match (&text, &image, &html) {
        (Some(text), _, _) => sig_text(text),
        (None, Some(image), _) => sig_image(image)?,
        (None, None, Some(html)) => sig_html(html),
        (None, None, None) => unreachable!(),
    };
    let kind = if text.is_none() && image.is_some() {
        ClipKind::Image
    } else {
        ClipKind::Text
    };

    let image = match image {
        Some(image) => {
            std::fs::create_dir_all(outbox)?;
            let (width, height) = image.get_size();
            let png = image
                .to_png()
                .map_err(|e| anyhow!("cannot encode the copied image: {e}"))?;
            let path = outbox.join(format!("{sig:016x}.png"));
            std::fs::write(&path, png.get_bytes())?;
            prune_outbox(outbox, &path);
            Some(LocalImage {
                png_path: path,
                width,
                height,
            })
        }
        None => None,
    };

    Ok(Some(Snapshot {
        sig,
        kind,
        local: LocalClip {
            text,
            html,
            image,
            files: Vec::new(),
        },
    }))
}

/// Puts a clip from another computer on the clipboard. Returns the
/// fingerprint the watcher will see, and the kind that was written.
pub fn apply(clip: &ReceivedClip) -> Result<(u64, ClipKind)> {
    with_clipboard(|ctx| apply_to(ctx, clip))
}

fn apply_to(ctx: &ClipboardContext, clip: &ReceivedClip) -> Result<(u64, ClipKind)> {
    if !clip.file_paths.is_empty() {
        let files: Vec<String> = clip
            .file_paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        ctx.set_files(files)
            .map_err(|e| anyhow!("cannot put the files on the clipboard: {e}"))?;
        return Ok((sig_files(&clip.file_paths), ClipKind::Files));
    }

    let text = clip.clip.text.as_ref().filter(|t| !t.is_empty());
    let image = match &clip.image_path {
        Some(path) if text.is_none() => Some(
            RustImageData::from_path(&path.to_string_lossy())
                .map_err(|e| anyhow!("cannot read the received image: {e}"))?,
        ),
        _ => None,
    };
    let html = clip.clip.html.as_ref().filter(|h| !h.is_empty());

    let sig = match (text, &image, html) {
        (Some(text), _, _) => sig_text(text),
        (None, Some(image), _) => sig_image(image)?,
        (None, None, Some(html)) => sig_html(html),
        (None, None, None) => return Err(anyhow!("the clip is empty")),
    };
    let kind = if text.is_none() && image.is_some() {
        ClipKind::Image
    } else {
        ClipKind::Text
    };

    let mut contents = Vec::new();
    if let Some(text) = text {
        contents.push(ClipboardContent::Text(text.clone()));
    }
    if let Some(html) = html {
        contents.push(ClipboardContent::Html(html.clone()));
    }
    if let Some(image) = image {
        contents.push(ClipboardContent::Image(image));
    }
    ctx.set(contents)
        .map_err(|e| anyhow!("cannot write to the clipboard: {e}"))?;
    Ok((sig, kind))
}

/// Puts plain text on the clipboard and returns its fingerprint.
pub fn write_text(text: &str) -> Result<u64> {
    with_clipboard(|ctx| {
        ctx.set_text(text.to_string())
            .map_err(|e| anyhow!("cannot write to the clipboard: {e}"))?;
        Ok(sig_text(text))
    })
}

/// Formats that mean "do not keep or share this", set by password managers.
fn is_private_format(format: &str) -> bool {
    matches!(
        format,
        "org.nspasteboard.ConcealedType"
            | "org.nspasteboard.TransientType"
            | "org.nspasteboard.AutoGeneratedType"
            | "ExcludeClipboardContentFromMonitorProcessing"
            | "x-kde-passwordManagerHint"
    )
}

/// Turns what the clipboard gives for a file (a path, or a `file://` link)
/// into a path.
fn to_path(raw: &str) -> PathBuf {
    match raw.strip_prefix("file://") {
        Some(rest) => PathBuf::from(percent_decode(rest)),
        None => PathBuf::from(raw),
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn sig_text(text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    "text".hash(&mut h);
    text.hash(&mut h);
    h.finish()
}

fn sig_html(html: &str) -> u64 {
    let mut h = DefaultHasher::new();
    "html".hash(&mut h);
    html.hash(&mut h);
    h.finish()
}

fn sig_files(paths: &[PathBuf]) -> u64 {
    let mut h = DefaultHasher::new();
    "files".hash(&mut h);
    for path in paths {
        path.to_string_lossy().hash(&mut h);
    }
    h.finish()
}

/// Fingerprint of the pixels, not the file, so it stays the same when the
/// system re-encodes the picture.
fn sig_image(image: &RustImageData) -> Result<u64> {
    let (width, height) = image.get_size();
    let pixels = image
        .to_rgba8()
        .map_err(|e| anyhow!("cannot read the image pixels: {e}"))?;
    let mut h = DefaultHasher::new();
    "image".hash(&mut h);
    width.hash(&mut h);
    height.hash(&mut h);
    pixels.as_raw().hash(&mut h);
    Ok(h.finish())
}

/// Keeps the few newest copied images on disk and drops the rest.
fn prune_outbox(outbox: &Path, keep: &Path) {
    const KEEP: usize = 4;
    let Ok(reader) = std::fs::read_dir(outbox) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = reader
        .flatten()
        .filter(|e| e.path() != keep)
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if files.len() < KEEP {
        return;
    }
    files.sort_by_key(|(modified, _)| *modified);
    let extra = files.len() + 1 - KEEP;
    for (_, path) in files.into_iter().take(extra) {
        std::fs::remove_file(path).ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_links_become_paths() {
        assert_eq!(to_path("/a/b c.txt"), PathBuf::from("/a/b c.txt"));
        assert_eq!(
            to_path("file:///home/me/My%20File.txt"),
            PathBuf::from("/home/me/My File.txt")
        );
        assert_eq!(to_path("file:///a/100%"), PathBuf::from("/a/100%"));
    }

    #[test]
    fn fingerprints_differ_by_kind_and_content() {
        assert_eq!(sig_text("a"), sig_text("a"));
        assert_ne!(sig_text("a"), sig_text("b"));
        assert_ne!(sig_text("a"), sig_html("a"));
        assert_ne!(
            sig_files(&[PathBuf::from("/a")]),
            sig_files(&[PathBuf::from("/b")])
        );
    }

    #[test]
    fn private_formats_are_spotted() {
        assert!(is_private_format("org.nspasteboard.ConcealedType"));
        assert!(!is_private_format("public.utf8-plain-text"));
    }
}
