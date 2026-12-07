//! What the computers say to each other.
//!
//! Every connection has one control stream that carries small JSON messages
//! ([`Msg`]). Anything big (images, files) travels on its own one-way stream:
//! first the clip's description, then the raw bytes.

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Protocol name both sides must agree on.
pub const ALPN: &[u8] = b"cliphop/1";

/// Largest control message we accept.
pub const MAX_FRAME: usize = 8 * 1024 * 1024;

/// Largest text clip we send inside a control message.
pub const MAX_INLINE_TEXT: usize = 4 * 1024 * 1024;

/// Most files or folders allowed in one clip.
pub const MAX_ENTRIES: usize = 50_000;

/// Most bytes in one clip. Far more than anyone copies, and small enough
/// that adding a few of these together can never overflow.
pub const MAX_CLIP_BYTES: u64 = 1 << 40;

/// Longest single file or folder name, in bytes. Every system we run on can
/// store a name this long.
pub const MAX_NAME_BYTES: usize = 255;

/// Largest picture we take, counted as the memory it needs once it is opened
/// (4 bytes for every dot). A tiny file can claim to be a huge picture, so
/// this is checked before anything opens it.
pub const MAX_IMAGE_MEMORY: u64 = 256 * 1024 * 1024;

/// True when a picture this big can be opened safely.
pub fn image_size_ok(width: u32, height: u32) -> bool {
    // Worked out in a number type too big to overflow, whatever the sizes.
    let memory = u128::from(width) * u128::from(height) * 4;
    width > 0 && height > 0 && memory <= u128::from(MAX_IMAGE_MEMORY)
}

/// Names Windows keeps for itself, with or without an ending like `.txt`.
const RESERVED_NAMES: [&str; 30] = [
    "CON",
    "PRN",
    "AUX",
    "NUL",
    "CONIN$",
    "CONOUT$",
    "COM1",
    "COM2",
    "COM3",
    "COM4",
    "COM5",
    "COM6",
    "COM7",
    "COM8",
    "COM9",
    "COM\u{b9}",
    "COM\u{b2}",
    "COM\u{b3}",
    "LPT1",
    "LPT2",
    "LPT3",
    "LPT4",
    "LPT5",
    "LPT6",
    "LPT7",
    "LPT8",
    "LPT9",
    "LPT\u{b9}",
    "LPT\u{b2}",
    "LPT\u{b3}",
];

/// True for a character that may not be in a file name on some system.
pub fn bad_name_char(c: char) -> bool {
    c.is_control() || matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
}

/// True when one file or folder name can be made as it is on Mac, Windows
/// and Linux alike. The same rule is used on every system, so a name that is
/// fine here cannot turn into something else on another computer.
pub fn safe_name(name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." || name.len() > MAX_NAME_BYTES {
        return false;
    }
    // Windows quietly drops a dot or space at the end of a name.
    if name.ends_with('.') || name.ends_with(' ') {
        return false;
    }
    if name.chars().any(bad_name_char) {
        return false;
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    !RESERVED_NAMES
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
}

/// One computer in the session.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub os: String,
    pub online: bool,
    pub host: bool,
}

/// One file or folder inside a files clip.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    /// Path inside the clip, with `/` between parts, e.g. `Photos/a.jpg`.
    pub path: String,
    pub size: u64,
    pub dir: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ImageMeta {
    /// Size of the PNG in bytes.
    pub size: u64,
    pub width: u32,
    pub height: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct FilesMeta {
    pub entries: Vec<FileEntry>,
    /// Total bytes of all files.
    pub total: u64,
    /// The things the person copied (top-level names), in order.
    pub top: Vec<String>,
}

/// One copy. It can carry several forms of the same thing at once (for
/// example text plus a picture of it), the way a real clipboard does.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipMsg {
    pub id: String,
    /// Device id of the computer where it was copied.
    pub origin: String,
    pub origin_name: String,
    /// When it was copied, in milliseconds since 1970.
    pub ts: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<ImageMeta>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<FilesMeta>,
}

impl ClipMsg {
    /// True when the clip has bytes that travel on their own stream.
    pub fn has_blob(&self) -> bool {
        self.image.is_some() || self.files.is_some()
    }

    /// Total bytes that travel on the blob stream.
    pub fn blob_size(&self) -> u64 {
        let image = self.image.as_ref().map_or(0, |i| i.size);
        let files = self.files.as_ref().map_or(0, |f| f.total);
        image.saturating_add(files)
    }
}

/// Messages on the control stream.
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Msg {
    /// Joiner → host, first message.
    Hello {
        /// Hex of the join proof.
        proof: String,
        name: String,
        os: String,
    },
    /// Host → joiner: waiting for the person at the host to click Allow.
    Pending,
    /// Host → joiner: not coming in.
    Rejected { reason: RejectReason },
    /// Host → joiner: you are in.
    Welcome {
        your_id: String,
        roster: Vec<DeviceInfo>,
    },
    /// Host → members: who is in the session now.
    Roster { devices: Vec<DeviceInfo> },
    /// A clip with no blob (text only).
    Clip { clip: ClipMsg },
    /// The session is over (from host) or this computer is leaving (from member).
    Bye,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RejectReason {
    BadCode,
    Denied,
    Full,
}

/// Writes one length-prefixed JSON message.
pub async fn write_frame<W, T>(w: &mut W, msg: &T) -> Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let body = serde_json::to_vec(msg)?;
    if body.len() > MAX_FRAME {
        bail!("message too big ({} bytes)", body.len());
    }
    w.write_all(&(body.len() as u32).to_be_bytes()).await?;
    w.write_all(&body).await?;
    w.flush().await?;
    Ok(())
}

/// Reads one length-prefixed JSON message. `None` means the stream ended
/// cleanly before a new message began.
pub async fn read_frame<R, T>(r: &mut R) -> Result<Option<T>>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut len = [0u8; 4];
    let mut got = 0;
    while got < len.len() {
        let n = r.read(&mut len[got..]).await?;
        if n == 0 {
            if got == 0 {
                return Ok(None);
            }
            bail!("stream ended in the middle of a message");
        }
        got += n;
    }
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_FRAME {
        bail!("message too big ({len} bytes)");
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await?;
    Ok(Some(serde_json::from_slice(&body)?))
}

/// Checks a path that came from another computer before we write to it.
/// Returns its parts if it is safe: plain names only, nothing that could
/// climb out of the folder we save into.
pub fn safe_rel_path(path: &str) -> Option<Vec<&str>> {
    if path.is_empty() || path.len() > 4096 {
        return None;
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() > 64 {
        return None;
    }
    if parts.iter().any(|part| !safe_name(part)) {
        return None;
    }
    Some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn frames_round_trip() {
        let (mut a, mut b) = tokio::io::duplex(1024);
        let msg = Msg::Hello {
            proof: "ab".into(),
            name: "Mac".into(),
            os: "macos".into(),
        };
        write_frame(&mut a, &msg).await.unwrap();
        write_frame(&mut a, &Msg::Bye).await.unwrap();
        drop(a);
        let first: Msg = read_frame(&mut b).await.unwrap().unwrap();
        assert!(matches!(first, Msg::Hello { ref name, .. } if name == "Mac"));
        let second: Msg = read_frame(&mut b).await.unwrap().unwrap();
        assert!(matches!(second, Msg::Bye));
        let end: Option<Msg> = read_frame(&mut b).await.unwrap();
        assert!(end.is_none());
    }

    #[tokio::test]
    async fn oversized_frame_is_refused() {
        let (mut a, mut b) = tokio::io::duplex(64);
        a.write_all(&(MAX_FRAME as u32 + 1).to_be_bytes())
            .await
            .unwrap();
        let res: Result<Option<Msg>> = read_frame(&mut b).await;
        assert!(res.is_err());
    }

    #[test]
    fn safe_paths() {
        assert!(safe_rel_path("a.txt").is_some());
        assert!(safe_rel_path("Folder/sub/a b.txt").is_some());
        assert!(safe_rel_path("").is_none());
        assert!(safe_rel_path("/etc/passwd").is_none());
        assert!(safe_rel_path("../x").is_none());
        assert!(safe_rel_path("a/../../x").is_none());
        assert!(safe_rel_path("a//b").is_none());
        assert!(safe_rel_path("C:\\x").is_none());
        assert!(safe_rel_path("a\\b").is_none());
        assert!(safe_rel_path("a/./b").is_none());
    }

    #[test]
    fn names_that_change_on_windows_are_refused() {
        for name in [
            "CON",
            "con",
            "nul.txt",
            "NUL .txt",
            "COM1",
            "lpt9.log",
            "CONIN$",
            "a.",
            "a ",
            "...",
            "what?.txt",
            "a*b",
            "a<b",
            "a>b",
            "a|b",
            "say \"hi\"",
            "a\tb",
        ] {
            assert!(!safe_name(name), "{name:?} should be refused");
            assert!(safe_rel_path(&format!("Folder/{name}")).is_none());
        }
        for name in [
            "console.txt",
            "COM10",
            "nullable",
            ".gitignore",
            "a.b.c",
            "Résumé (final).pdf",
            "写真.png",
        ] {
            assert!(safe_name(name), "{name:?} should be fine");
        }
        assert!(!safe_name(&"a".repeat(MAX_NAME_BYTES + 1)));
    }

    #[test]
    fn huge_pictures_are_refused() {
        assert!(image_size_ok(3840, 2160));
        assert!(image_size_ok(7680, 4320));
        assert!(!image_size_ok(0, 100));
        assert!(!image_size_ok(100, 0));
        assert!(!image_size_ok(60_000, 60_000));
        assert!(!image_size_ok(u32::MAX, u32::MAX));
    }
}
