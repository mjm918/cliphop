//! Moving images and files between computers.
//!
//! A blob stream is: one [`ClipMsg`] frame that says what is coming, then the
//! raw bytes in a fixed order (the image first if there is one, then every
//! file in the order it is listed). Sizes come from the description, so the
//! receiver always knows where one file ends and the next begins.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use tokio::{
    fs,
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
};

use crate::proto::{
    ClipMsg, FileEntry, FilesMeta, ImageMeta, MAX_CLIP_BYTES, MAX_ENTRIES, bad_name_char,
    image_size_ok, read_frame, safe_name, safe_rel_path, write_frame,
};

const CHUNK: usize = 256 * 1024;
/// Largest clipboard image we accept (as PNG bytes).
const MAX_IMAGE_BYTES: u64 = 512 * 1024 * 1024;
/// Disk space that is always left free when something comes in.
const DISK_RESERVE: u64 = 512 * 1024 * 1024;
/// Longest name we send, in bytes. A little under the limit, to leave room.
const SEND_NAME_BYTES: usize = 240;

/// Where the bytes of a blob clip live on this computer.
#[derive(Debug, Clone, Default)]
pub struct BlobSource {
    /// The PNG file, when the clip has an image.
    pub image: Option<PathBuf>,
    /// One path for every entry that is a file (folders skipped), in the same
    /// order as the clip's entry list.
    pub files: Vec<PathBuf>,
}

/// A clip that has fully arrived and is saved on this computer.
#[derive(Debug, Clone)]
pub struct ReceivedClip {
    pub clip: ClipMsg,
    /// Saved PNG, when the clip has an image.
    pub image_path: Option<PathBuf>,
    /// Saved top-level files and folders, ready to put on the clipboard.
    pub file_paths: Vec<PathBuf>,
}

/// Looks at the files and folders a person copied and lists everything that
/// has to travel: every file with its size, and every folder so that empty
/// ones survive too.
pub fn plan_files(paths: &[PathBuf]) -> Result<(FilesMeta, Vec<PathBuf>)> {
    let mut entries = Vec::new();
    let mut sources = Vec::new();
    let mut top = Vec::new();
    let mut total: u64 = 0;

    for path in paths {
        let meta =
            std::fs::metadata(path).with_context(|| format!("cannot read {}", path.display()))?;
        let raw_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| anyhow!("{} has no name", path.display()))?;
        let name = unique_name(&clean_part(&raw_name), &top);
        top.push(name.clone());

        if meta.is_file() {
            total = total.saturating_add(meta.len());
            entries.push(FileEntry {
                path: name,
                size: meta.len(),
                dir: false,
            });
            sources.push(path.clone());
        } else if meta.is_dir() {
            entries.push(FileEntry {
                path: name.clone(),
                size: 0,
                dir: true,
            });
            let walker = walkdir::WalkDir::new(path)
                .min_depth(1)
                .follow_links(false)
                .sort_by_file_name();
            for item in walker {
                let item = item.with_context(|| format!("cannot read {}", path.display()))?;
                let rel = item
                    .path()
                    .strip_prefix(path)
                    .expect("walkdir stays under its root");
                let mut rel_path = name.clone();
                for part in rel.components() {
                    rel_path.push('/');
                    rel_path.push_str(&clean_part(&part.as_os_str().to_string_lossy()));
                }
                let kind = item.file_type();
                if kind.is_dir() {
                    entries.push(FileEntry {
                        path: rel_path,
                        size: 0,
                        dir: true,
                    });
                } else if kind.is_file() {
                    let len = item
                        .metadata()
                        .with_context(|| format!("cannot read {}", item.path().display()))?
                        .len();
                    total = total.saturating_add(len);
                    entries.push(FileEntry {
                        path: rel_path,
                        size: len,
                        dir: false,
                    });
                    sources.push(item.path().to_path_buf());
                }
                // Links and other special files are left out.
                if entries.len() > MAX_ENTRIES {
                    bail!("Too many files to send at once (more than {MAX_ENTRIES}).");
                }
            }
        }
        if entries.len() > MAX_ENTRIES {
            bail!("Too many files to send at once (more than {MAX_ENTRIES}).");
        }
    }

    if entries.is_empty() {
        bail!("nothing to send");
    }
    if total > MAX_CLIP_BYTES {
        bail!("Too much to send at once.");
    }
    Ok((
        FilesMeta {
            entries,
            total,
            top,
        },
        sources,
    ))
}

/// Makes a file or folder name safe to recreate on any system. What comes
/// out always passes [`safe_name`], which is what the other side checks.
fn clean_part(name: &str) -> String {
    let swapped: String = name
        .chars()
        .map(|c| if bad_name_char(c) { '_' } else { c })
        .collect();
    let mut cleaned = shorten(&swapped, SEND_NAME_BYTES);
    // Windows drops a dot or space at the end, so it must not be there.
    if cleaned.ends_with('.') || cleaned.ends_with(' ') {
        cleaned.pop();
        cleaned.push('_');
    }
    if cleaned.is_empty() {
        cleaned.push('_');
    }
    // What is left can only be a name Windows keeps for itself, like `CON`.
    if !safe_name(&cleaned) {
        cleaned.insert(0, '_');
    }
    cleaned
}

/// Cuts a name down to `max` bytes without splitting a letter, and keeps a
/// short ending like `.jpg` so the file still opens.
fn shorten(name: &str, max: usize) -> String {
    if name.len() <= max {
        return name.to_string();
    }
    let ending = match name.rfind('.') {
        Some(dot) if dot > 0 && name.len() - dot <= 16 => &name[dot..],
        _ => "",
    };
    let mut cut = max - ending.len();
    while !name.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}{ending}", &name[..cut])
}

/// Keeps top-level names different when two copied things share a name.
fn unique_name(name: &str, taken: &[String]) -> String {
    if !taken.iter().any(|t| t == name) {
        return name.to_string();
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    for n in 2.. {
        let candidate = format!("{stem} {n}{ext}");
        if !taken.iter().any(|t| *t == candidate) {
            return candidate;
        }
    }
    unreachable!()
}

/// Checks a clip description that came from another computer.
pub fn validate_clip(clip: &ClipMsg) -> Result<()> {
    if clip.id.is_empty() || clip.id.len() > 64 || !clip.id.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("bad clip id");
    }
    if let Some(image) = &clip.image {
        if image.size == 0 || image.size > MAX_IMAGE_BYTES {
            bail!("bad image size");
        }
        if !image_size_ok(image.width, image.height) {
            bail!("The picture is too large.");
        }
    }
    if let Some(files) = &clip.files {
        if files.entries.is_empty() || files.entries.len() > MAX_ENTRIES {
            bail!("bad file count");
        }
        let mut sum: u64 = 0;
        for entry in &files.entries {
            if safe_rel_path(&entry.path).is_none() {
                bail!("unsafe file path");
            }
            if entry.dir && entry.size != 0 {
                bail!("folder with a size");
            }
            sum = sum
                .checked_add(entry.size)
                .ok_or_else(|| anyhow!("file sizes overflow"))?;
        }
        if sum != files.total {
            bail!("file sizes do not add up");
        }
        if files.total > MAX_CLIP_BYTES {
            bail!("too much in one clip");
        }
        if files.top.is_empty() {
            bail!("no top-level names");
        }
        for name in &files.top {
            let is_single = safe_rel_path(name).is_some_and(|parts| parts.len() == 1);
            if !is_single || !files.entries.iter().any(|e| e.path == *name) {
                bail!("bad top-level name");
            }
        }
    }
    Ok(())
}

/// Sends a blob clip: the description, then every byte. `progress` is called
/// with the running total of bytes sent.
pub async fn send_blob<W>(
    w: &mut W,
    clip: &ClipMsg,
    source: &BlobSource,
    mut progress: impl FnMut(u64),
) -> Result<()>
where
    W: AsyncWrite + Unpin,
{
    write_frame(w, clip).await?;
    let mut done: u64 = 0;

    if let Some(image) = &clip.image {
        let path = source
            .image
            .as_ref()
            .ok_or_else(|| anyhow!("clip has an image but no image file"))?;
        copy_file_exact(path, w, image.size, &mut done, &mut progress).await?;
    }
    if let Some(files) = &clip.files {
        let mut sources = source.files.iter();
        for entry in files.entries.iter().filter(|e| !e.dir) {
            let path = sources
                .next()
                .ok_or_else(|| anyhow!("fewer files on disk than in the clip"))?;
            copy_file_exact(path, w, entry.size, &mut done, &mut progress).await?;
        }
    }
    w.flush().await?;
    Ok(())
}

async fn copy_file_exact<W>(
    path: &Path,
    w: &mut W,
    size: u64,
    done: &mut u64,
    progress: &mut impl FnMut(u64),
) -> Result<()>
where
    W: AsyncWrite + Unpin,
{
    let mut file = fs::File::open(path)
        .await
        .with_context(|| format!("cannot open {}", path.display()))?;
    let mut left = size;
    let mut buf = vec![0u8; CHUNK];
    while left > 0 {
        let want = left.min(CHUNK as u64) as usize;
        let n = file.read(&mut buf[..want]).await?;
        if n == 0 {
            bail!("{} got shorter while it was being sent", path.display());
        }
        w.write_all(&buf[..n]).await?;
        left -= n as u64;
        *done += n as u64;
        progress(*done);
    }
    Ok(())
}

/// Reads and checks the description at the start of a blob stream.
pub async fn read_blob_header<R>(r: &mut R) -> Result<ClipMsg>
where
    R: AsyncRead + Unpin,
{
    let clip: ClipMsg = read_frame(r)
        .await?
        .ok_or_else(|| anyhow!("blob stream was empty"))?;
    if !clip.has_blob() {
        bail!("blob stream without a blob");
    }
    validate_clip(&clip)?;
    Ok(clip)
}

/// Refuses a clip when saving it would leave the disk nearly full.
pub async fn ensure_room(inbox: &Path, bytes: u64) -> Result<()> {
    fs::create_dir_all(inbox).await?;
    let dir = inbox.to_path_buf();
    let free = tokio::task::spawn_blocking(move || fs4::available_space(&dir)).await;
    // If the system cannot tell us, go on: a full disk still stops the
    // transfer later, it just does so less politely.
    let Ok(Ok(free)) = free else {
        return Ok(());
    };
    if bytes.saturating_add(DISK_RESERVE) > free {
        bail!("Not enough free space on this computer.");
    }
    Ok(())
}

/// Reads the bytes of a blob clip and saves them under `inbox/<clip id>/`.
/// `progress` is called with the running total of bytes received.
///
/// A clip id that is already in the inbox is refused: nothing that arrives
/// may replace something that arrived before.
pub async fn read_blob_body<R>(
    r: &mut R,
    clip: &ClipMsg,
    inbox: &Path,
    mut progress: impl FnMut(u64),
) -> Result<ReceivedClip>
where
    R: AsyncRead + Unpin,
{
    fs::create_dir_all(inbox).await?;
    let dir = clip_dir(inbox, &clip.id);
    // `create_dir` fails when the folder is already there, in one step.
    fs::create_dir(&dir)
        .await
        .context("a clip with this id is already here")?;

    let result = read_into(r, clip, &dir, &mut progress).await;
    if result.is_err() {
        fs::remove_dir_all(&dir).await.ok();
    }
    result
}

async fn read_into<R>(
    r: &mut R,
    clip: &ClipMsg,
    dir: &Path,
    progress: &mut impl FnMut(u64),
) -> Result<ReceivedClip>
where
    R: AsyncRead + Unpin,
{
    let mut done: u64 = 0;
    let mut image_path = None;
    let mut file_paths = Vec::new();

    if let Some(image) = &clip.image {
        let path = dir.join("image.png");
        read_file_exact(r, &path, image.size, &mut done, progress).await?;
        check_png(&path, image).await?;
        image_path = Some(path);
    }
    if let Some(files) = &clip.files {
        let base = dir.join("files");
        fs::create_dir_all(&base).await?;
        for entry in &files.entries {
            let parts = safe_rel_path(&entry.path).ok_or_else(|| anyhow!("unsafe file path"))?;
            let mut path = base.clone();
            for part in parts {
                path.push(part);
            }
            if !path.starts_with(&base) {
                bail!("unsafe file path");
            }
            if entry.dir {
                fs::create_dir_all(&path).await?;
            } else {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent).await?;
                }
                read_file_exact(r, &path, entry.size, &mut done, progress).await?;
            }
        }
        file_paths = files.top.iter().map(|name| base.join(name)).collect();
    }

    Ok(ReceivedClip {
        clip: clip.clone(),
        image_path,
        file_paths,
    })
}

async fn read_file_exact<R>(
    r: &mut R,
    path: &Path,
    size: u64,
    done: &mut u64,
    progress: &mut impl FnMut(u64),
) -> Result<()>
where
    R: AsyncRead + Unpin,
{
    let mut file = fs::File::create(path)
        .await
        .with_context(|| format!("cannot create {}", path.display()))?;
    let mut left = size;
    let mut buf = vec![0u8; CHUNK];
    while left > 0 {
        let want = left.min(CHUNK as u64) as usize;
        let n = r.read(&mut buf[..want]).await?;
        if n == 0 {
            bail!("the transfer stopped early");
        }
        file.write_all(&buf[..n]).await?;
        left -= n as u64;
        *done += n as u64;
        progress(*done);
    }
    file.flush().await?;
    Ok(())
}

/// Checks that a received picture really is a PNG of the size the sender
/// said. The size is read from the first bytes of the file, so a file that
/// claims to be enormous is turned away before anything tries to open it.
async fn check_png(path: &Path, meta: &ImageMeta) -> Result<()> {
    const START: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    let mut head = [0u8; 24];
    let mut file = fs::File::open(path).await?;
    file.read_exact(&mut head)
        .await
        .context("the picture is not a PNG")?;
    if head[..8] != START || &head[12..16] != b"IHDR" {
        bail!("the picture is not a PNG");
    }
    let width = u32::from_be_bytes([head[16], head[17], head[18], head[19]]);
    let height = u32::from_be_bytes([head[20], head[21], head[22], head[23]]);
    if !image_size_ok(width, height) {
        bail!("The picture is too large.");
    }
    if width != meta.width || height != meta.height {
        bail!("the picture is not the size the sender said");
    }
    Ok(())
}

/// Folder where one received clip is saved.
pub fn clip_dir(inbox: &Path, clip_id: &str) -> PathBuf {
    inbox.join(clip_id)
}

/// Where the pieces of an already-received clip live, for passing it on.
pub fn source_from_inbox(inbox: &Path, clip: &ClipMsg) -> BlobSource {
    let dir = clip_dir(inbox, &clip.id);
    let image = clip.image.as_ref().map(|_| dir.join("image.png"));
    let base = dir.join("files");
    let files = clip
        .files
        .iter()
        .flat_map(|f| f.entries.iter())
        .filter(|e| !e.dir)
        .map(|e| {
            let mut path = base.clone();
            for part in e.path.split('/') {
                path.push(part);
            }
            path
        })
        .collect();
    BlobSource { image, files }
}

/// Deletes the oldest received clips so only the newest `keep` stay on disk.
pub async fn prune_inbox(inbox: &Path, keep: usize) {
    let Ok(mut reader) = fs::read_dir(inbox).await else {
        return;
    };
    let mut dirs = Vec::new();
    while let Ok(Some(item)) = reader.next_entry().await {
        if let Ok(meta) = item.metadata().await {
            if meta.is_dir() {
                let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
                dirs.push((modified, item.path()));
            }
        }
    }
    if dirs.len() <= keep {
        return;
    }
    dirs.sort_by_key(|(modified, _)| *modified);
    let extra = dirs.len() - keep;
    for (_, path) in dirs.into_iter().take(extra) {
        fs::remove_dir_all(path).await.ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::MAX_NAME_BYTES;

    /// The first bytes of a PNG of this size, filled up to `len` bytes.
    fn fake_png(width: u32, height: u32, len: usize) -> Vec<u8> {
        let mut png = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
        png.extend(13u32.to_be_bytes());
        png.extend(b"IHDR");
        png.extend(width.to_be_bytes());
        png.extend(height.to_be_bytes());
        png.resize(len, 9);
        png
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cliphop-test-{tag}-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn plan_lists_files_folders_and_sizes() {
        let root = temp_dir("plan");
        std::fs::write(root.join("a.txt"), b"hello").unwrap();
        std::fs::create_dir_all(root.join("Folder/sub")).unwrap();
        std::fs::create_dir_all(root.join("Folder/empty")).unwrap();
        std::fs::write(root.join("Folder/b.bin"), vec![1u8; 10]).unwrap();
        std::fs::write(root.join("Folder/sub/c.bin"), vec![2u8; 20]).unwrap();

        let (meta, sources) = plan_files(&[root.join("a.txt"), root.join("Folder")]).unwrap();
        assert_eq!(meta.top, vec!["a.txt", "Folder"]);
        assert_eq!(meta.total, 35);
        assert_eq!(sources.len(), 3);
        let paths: Vec<&str> = meta.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "a.txt",
                "Folder",
                "Folder/b.bin",
                "Folder/empty",
                "Folder/sub",
                "Folder/sub/c.bin"
            ]
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn same_names_are_kept_apart() {
        let root = temp_dir("dupe");
        std::fs::create_dir_all(root.join("one")).unwrap();
        std::fs::create_dir_all(root.join("two")).unwrap();
        std::fs::write(root.join("one/x.txt"), b"1").unwrap();
        std::fs::write(root.join("two/x.txt"), b"2").unwrap();
        let (meta, _) = plan_files(&[root.join("one/x.txt"), root.join("two/x.txt")]).unwrap();
        assert_eq!(meta.top, vec!["x.txt", "x 2.txt"]);
        std::fs::remove_dir_all(root).ok();
    }

    #[tokio::test]
    async fn blob_round_trip_with_image_and_files() {
        let src_root = temp_dir("src");
        let inbox = temp_dir("inbox");
        std::fs::write(src_root.join("pic.png"), fake_png(10, 10, 1000)).unwrap();
        std::fs::write(src_root.join("a.txt"), b"hello").unwrap();
        std::fs::create_dir_all(src_root.join("Folder/empty")).unwrap();
        std::fs::write(src_root.join("Folder/big.bin"), vec![7u8; 700_000]).unwrap();

        let (files, sources) =
            plan_files(&[src_root.join("a.txt"), src_root.join("Folder")]).unwrap();
        let clip = ClipMsg {
            id: "abc123".into(),
            origin: "dev".into(),
            origin_name: "Dev".into(),
            ts: 1,
            image: Some(ImageMeta {
                size: 1000,
                width: 10,
                height: 10,
            }),
            files: Some(files),
            ..Default::default()
        };
        let source = BlobSource {
            image: Some(src_root.join("pic.png")),
            files: sources,
        };

        let (mut a, mut b) = tokio::io::duplex(64 * 1024);
        let send_clip = clip.clone();
        let sender = tokio::spawn(async move {
            let mut last = 0;
            send_blob(&mut a, &send_clip, &source, |n| last = n)
                .await
                .unwrap();
            last
        });

        let header = read_blob_header(&mut b).await.unwrap();
        assert_eq!(header, clip);
        let mut seen = 0;
        let got = read_blob_body(&mut b, &header, &inbox, |n| seen = n)
            .await
            .unwrap();
        assert_eq!(sender.await.unwrap(), 700_000 + 5 + 1000);
        assert_eq!(seen, 700_000 + 5 + 1000);

        assert_eq!(std::fs::read(got.image_path.unwrap()).unwrap().len(), 1000);
        assert_eq!(got.file_paths.len(), 2);
        assert_eq!(std::fs::read(&got.file_paths[0]).unwrap(), b"hello");
        assert!(got.file_paths[1].join("empty").is_dir());
        assert_eq!(
            std::fs::read(got.file_paths[1].join("big.bin")).unwrap(),
            vec![7u8; 700_000]
        );

        // The saved copy can be passed on from the inbox.
        let again = source_from_inbox(&inbox, &clip);
        assert_eq!(again.files.len(), 2);
        assert!(again.files.iter().all(|p| p.is_file()));
        assert!(again.image.unwrap().is_file());

        std::fs::remove_dir_all(src_root).ok();
        std::fs::remove_dir_all(inbox).ok();
    }

    #[test]
    fn unsafe_clips_are_refused() {
        let base = ClipMsg {
            id: "ab12".into(),
            ..Default::default()
        };
        let with = |path: &str, top: &str| ClipMsg {
            files: Some(FilesMeta {
                entries: vec![FileEntry {
                    path: path.into(),
                    size: 1,
                    dir: false,
                }],
                total: 1,
                top: vec![top.into()],
            }),
            ..base.clone()
        };
        assert!(validate_clip(&with("a.txt", "a.txt")).is_ok());
        assert!(validate_clip(&with("../a.txt", "../a.txt")).is_err());
        assert!(validate_clip(&with("/etc/passwd", "/etc/passwd")).is_err());
        assert!(validate_clip(&with("a/b.txt", "a/b.txt")).is_err());
        assert!(validate_clip(&with("a.txt", "other.txt")).is_err());

        let mut wrong_total = with("a.txt", "a.txt");
        wrong_total.files.as_mut().unwrap().total = 99;
        assert!(validate_clip(&wrong_total).is_err());

        // Sizes that are honest sums but absurdly large.
        let mut huge = with("a.txt", "a.txt");
        huge.files.as_mut().unwrap().entries[0].size = u64::MAX;
        huge.files.as_mut().unwrap().total = u64::MAX;
        assert!(validate_clip(&huge).is_err());
        huge.image = Some(ImageMeta {
            size: 100,
            width: 10,
            height: 10,
        });
        assert_eq!(huge.blob_size(), u64::MAX);

        let bad_id = ClipMsg {
            id: "../x".into(),
            ..with("a.txt", "a.txt")
        };
        assert!(validate_clip(&bad_id).is_err());

        // Names that Windows would turn into something else.
        assert!(validate_clip(&with("CON", "CON")).is_err());
        assert!(validate_clip(&with("a.txt.", "a.txt.")).is_err());
        assert!(validate_clip(&with("what?.txt", "what?.txt")).is_err());

        let picture = |width, height| ClipMsg {
            image: Some(ImageMeta {
                size: 100,
                width,
                height,
            }),
            ..base.clone()
        };
        assert!(validate_clip(&picture(1920, 1080)).is_ok());
        assert!(validate_clip(&picture(0, 1080)).is_err());
        assert!(validate_clip(&picture(100_000, 100_000)).is_err());
    }

    #[test]
    fn cleaned_names_always_pass_the_check() {
        let long_ascii = format!("{}.jpeg", "a".repeat(400));
        let long_wide = format!("{}.png", "写".repeat(200));
        for name in [
            "a.txt",
            "",
            ".",
            "..",
            "...",
            "a.",
            "a ",
            "CON",
            "nul.txt",
            "COM1",
            "what?.txt",
            "a/b\\c:d",
            "say \"hi\"",
            "a\tb\0c",
            " ",
            "<>|*",
            &long_ascii,
            &long_wide,
        ] {
            let cleaned = clean_part(name);
            assert!(safe_name(&cleaned), "{name:?} became {cleaned:?}");
            assert!(cleaned.len() <= MAX_NAME_BYTES);
        }
        assert_eq!(clean_part("a.txt"), "a.txt");
        assert_eq!(clean_part("what?.txt"), "what_.txt");
        assert_eq!(clean_part("CON"), "_CON");
        assert!(clean_part(&long_ascii).ends_with(".jpeg"));
        assert!(clean_part(&long_wide).ends_with(".png"));
    }

    async fn receive(clip: &ClipMsg, bytes: Vec<u8>, inbox: &Path) -> Result<ReceivedClip> {
        let mut stream = std::io::Cursor::new(bytes);
        read_blob_body(&mut stream, clip, inbox, |_| {}).await
    }

    #[tokio::test]
    async fn a_second_clip_cannot_replace_the_first() {
        let inbox = temp_dir("twice");
        let clip = |text: &[u8]| ClipMsg {
            id: "abc123".into(),
            files: Some(FilesMeta {
                entries: vec![FileEntry {
                    path: "a.txt".into(),
                    size: text.len() as u64,
                    dir: false,
                }],
                total: text.len() as u64,
                top: vec!["a.txt".into()],
            }),
            ..Default::default()
        };
        let first = receive(&clip(b"first"), b"first".to_vec(), &inbox)
            .await
            .unwrap();
        assert!(
            receive(&clip(b"second!"), b"second!".to_vec(), &inbox)
                .await
                .is_err()
        );
        assert_eq!(std::fs::read(&first.file_paths[0]).unwrap(), b"first");
        std::fs::remove_dir_all(inbox).ok();
    }

    #[tokio::test]
    async fn a_picture_that_lies_about_its_size_is_refused() {
        let inbox = temp_dir("liar");
        let clip = |id: &str, width, height| ClipMsg {
            id: id.into(),
            image: Some(ImageMeta {
                size: 64,
                width,
                height,
            }),
            ..Default::default()
        };
        // Says 10 x 10, but the file itself says 60000 x 60000.
        let lie = receive(&clip("a1", 10, 10), fake_png(60_000, 60_000, 64), &inbox).await;
        assert!(lie.is_err());
        // Not a PNG at all.
        let junk = receive(&clip("a2", 10, 10), vec![7u8; 64], &inbox).await;
        assert!(junk.is_err());
        // Nothing is left behind from a refused picture.
        assert!(!clip_dir(&inbox, "a1").exists());
        assert!(!clip_dir(&inbox, "a2").exists());
        // An honest one is fine.
        let good = receive(&clip("a3", 10, 10), fake_png(10, 10, 64), &inbox).await;
        assert!(good.unwrap().image_path.unwrap().is_file());
        std::fs::remove_dir_all(inbox).ok();
    }

    #[tokio::test]
    async fn there_is_room_for_small_things_but_not_for_everything() {
        let inbox = temp_dir("room");
        assert!(ensure_room(&inbox, 1).await.is_ok());
        assert!(ensure_room(&inbox, u64::MAX).await.is_err());
        std::fs::remove_dir_all(inbox).ok();
    }
}
