//! A running session: one host, any number of members.
//!
//! The host is the hub. Every member keeps one connection to the host, and
//! the host passes each clip on to everyone else. The session lives as long
//! as the host process does.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow, bail};
use iroh::{
    Endpoint, EndpointId, SecretKey,
    endpoint::{Connection, ConnectionError, Incoming, RecvStream, presets},
};
use iroh_mdns_address_lookup::MdnsAddressLookup;
use serde::Serialize;
use tokio::{
    sync::{Semaphore, mpsc, oneshot},
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;

use crate::{
    blob::{
        BlobSource, ReceivedClip, ensure_room, plan_files, prune_inbox, read_blob_body,
        read_blob_header, send_blob, source_from_inbox,
    },
    code::{SessionCode, check_proof, derive_keys, join_proof},
    proto::{
        ALPN, ClipMsg, DeviceInfo, ImageMeta, MAX_INLINE_TEXT, Msg, RejectReason, image_size_ok,
        read_frame, write_frame,
    },
};

/// Most computers in one session, host included.
const MAX_DEVICES: usize = 16;
/// How long a joiner has to say hello after connecting.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a join request waits for the person at the host.
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(300);
/// How long one dial attempt may take.
const DIAL_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a brand new join keeps trying before it gives up.
const FIRST_JOIN_WINDOW: Duration = Duration::from_secs(45);
/// How long to wait for the internet helper before starting anyway.
const ONLINE_WAIT: Duration = Duration::from_secs(8);
/// How many received image and file clips stay on disk.
const INBOX_KEEP: usize = 10;
/// How many pictures or file clips one computer may send us at the same time.
const INCOMING_AT_ONCE: usize = 4;

// Why a link was closed. The number travels inside the close itself, so the
// other side still learns the reason when the last message before it was lost
// (a close can overtake a message that was sent just before it).
/// No special reason.
const CLOSE_PLAIN: u32 = 0;
/// A member chose to leave the session.
const CLOSE_LEFT: u32 = 10;
/// The host ended the session.
const CLOSE_ENDED: u32 = 11;
/// The person at the host said no, or did not answer.
const CLOSE_DENIED: u32 = 12;
/// The code was wrong.
const CLOSE_BAD_CODE: u32 = 13;
/// The session has no room left.
const CLOSE_FULL: u32 = 14;

/// Settings for this computer.
#[derive(Debug, Clone)]
pub struct Config {
    /// Name shown to the other computers.
    pub device_name: String,
    /// `macos`, `windows` or `linux`.
    pub os: String,
    /// Folder that keeps this computer's identity between runs.
    pub data_dir: PathBuf,
    /// Folder where received images and files are saved.
    pub inbox_dir: PathBuf,
}

/// Where the session is in its life.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum Phase {
    /// Host: the session is up and can be joined.
    Hosting,
    /// Member: looking for the host.
    Connecting,
    /// Member: waiting for the person at the host to click Allow.
    Pending,
    /// Member: in the session.
    Joined,
    /// Member: the link dropped and is being rebuilt.
    Reconnecting,
    /// Over. Nothing more will happen.
    Ended { reason: EndReason },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    /// This computer ended or left the session.
    Left,
    /// The host ended the session.
    HostEnded,
    /// No session answered for this code.
    NotFound,
    /// The person at the host clicked Don't Allow (or did not answer).
    Denied,
    /// The host did not accept the code.
    BadCode,
    /// The session has no room left.
    Full,
}

/// Things the app needs to react to.
#[derive(Debug, Clone)]
pub enum Event {
    Phase(Phase),
    Roster(Vec<DeviceInfo>),
    /// Host only: a new computer is asking to join.
    JoinRequest {
        id: String,
        name: String,
        os: String,
    },
    /// Host only: that request went away before it was answered.
    JoinRequestGone {
        id: String,
    },
    /// An image or file clip has started to arrive.
    ClipIncoming {
        clip: ClipMsg,
    },
    /// Bytes moved for a clip. `sending` tells the direction.
    ClipProgress {
        id: String,
        done: u64,
        total: u64,
        sending: bool,
    },
    /// A clip is fully here and ready to go on the clipboard.
    ClipReady(ReceivedClip),
    /// A clip that was arriving did not make it.
    ClipFailed {
        id: String,
        error: String,
    },
    /// A clip copied here reached the other computers.
    ClipSent {
        id: String,
    },
    /// A clip copied here could not be sent.
    ClipSendFailed {
        id: String,
        error: String,
    },
}

/// Something copied on this computer.
#[derive(Debug, Clone, Default)]
pub struct LocalClip {
    pub text: Option<String>,
    pub html: Option<String>,
    pub image: Option<LocalImage>,
    /// Copied files and folders.
    pub files: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct LocalImage {
    pub png_path: PathBuf,
    pub width: u32,
    pub height: u32,
}

/// What [`Session::publish`] did.
#[derive(Debug, Clone)]
pub struct Published {
    pub clip: ClipMsg,
    /// How many computers it is going to.
    pub targets: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    Host,
    Member,
}

/// Handle to a running session. Cheap to clone.
#[derive(Clone)]
pub struct Session {
    inner: Arc<Inner>,
}

struct Inner {
    role: Role,
    code: SessionCode,
    cfg: Config,
    endpoint: Endpoint,
    self_id: String,
    host_id: EndpointId,
    auth_key: [u8; 32],
    events: mpsc::UnboundedSender<Event>,
    cancel: CancellationToken,
    state: Mutex<State>,
    next_no: AtomicU64,
    /// Bytes promised to transfers that are still coming in.
    incoming: AtomicU64,
}

/// Counts a transfer's bytes as "on their way" for as long as it lives.
struct Promised<'a> {
    counter: &'a AtomicU64,
    bytes: u64,
}

impl<'a> Promised<'a> {
    /// Adds the bytes and also returns what the other running transfers
    /// were already promised.
    fn new(counter: &'a AtomicU64, bytes: u64) -> (Self, u64) {
        let others = counter.fetch_add(bytes, Ordering::SeqCst);
        (Self { counter, bytes }, others)
    }
}

impl Drop for Promised<'_> {
    fn drop(&mut self) {
        self.counter.fetch_sub(self.bytes, Ordering::SeqCst);
    }
}

#[derive(Default)]
struct State {
    // Host side.
    members: HashMap<String, Member>,
    approved: HashSet<String>,
    pending: HashMap<String, (u64, oneshot::Sender<bool>)>,
    // Member side.
    link: Option<Link>,
    ended: bool,
}

struct Member {
    info: DeviceInfo,
    link: Option<Link>,
}

/// A live connection to another computer plus the queue for its control stream.
#[derive(Clone)]
struct Link {
    conn: Connection,
    tx: mpsc::UnboundedSender<Msg>,
    no: u64,
}

impl Session {
    /// Starts a new session on this computer and returns once it can be joined.
    pub async fn host(cfg: Config) -> Result<(Session, mpsc::UnboundedReceiver<Event>)> {
        let code = SessionCode::generate();
        let keys = {
            let code = code.clone();
            tokio::task::spawn_blocking(move || derive_keys(&code)).await??
        };
        let secret = SecretKey::from_bytes(&keys.endpoint_secret);
        let host_id = secret.public();
        let endpoint = bind_endpoint(secret, true).await?;
        // Wait for the internet helper so far-away computers can find us. If
        // there is no internet, carry on: the local network still works.
        let _ = timeout(ONLINE_WAIT, endpoint.online()).await;

        reset_dir(&cfg.inbox_dir).await?;
        let (events, rx) = mpsc::unbounded_channel();
        let inner = Arc::new(Inner {
            role: Role::Host,
            code,
            cfg,
            self_id: host_id.to_string(),
            host_id,
            endpoint,
            auth_key: keys.auth_key,
            events,
            cancel: CancellationToken::new(),
            state: Mutex::new(State::default()),
            next_no: AtomicU64::new(1),
            incoming: AtomicU64::new(0),
        });
        inner.emit(Event::Phase(Phase::Hosting));
        inner.emit(Event::Roster(inner.roster()));
        tokio::spawn(accept_loop(inner.clone()));
        Ok((Session { inner }, rx))
    }

    /// Joins a session by its code. Returns at once; progress comes as
    /// [`Event::Phase`] events (connecting, pending, joined or ended).
    pub async fn join(
        cfg: Config,
        code: SessionCode,
    ) -> Result<(Session, mpsc::UnboundedReceiver<Event>)> {
        let keys = {
            let code = code.clone();
            tokio::task::spawn_blocking(move || derive_keys(&code)).await??
        };
        let host_id = SecretKey::from_bytes(&keys.endpoint_secret).public();
        let secret = load_or_create_device_key(&cfg.data_dir).await?;
        let self_id = secret.public().to_string();
        let endpoint = bind_endpoint(secret, false).await?;

        reset_dir(&cfg.inbox_dir).await?;
        let (events, rx) = mpsc::unbounded_channel();
        let inner = Arc::new(Inner {
            role: Role::Member,
            code,
            cfg,
            self_id,
            host_id,
            endpoint,
            auth_key: keys.auth_key,
            events,
            cancel: CancellationToken::new(),
            state: Mutex::new(State::default()),
            next_no: AtomicU64::new(1),
            incoming: AtomicU64::new(0),
        });
        inner.emit(Event::Phase(Phase::Connecting));
        tokio::spawn(member_loop(inner.clone()));
        Ok((Session { inner }, rx))
    }

    pub fn role(&self) -> Role {
        self.inner.role
    }

    pub fn code(&self) -> &SessionCode {
        &self.inner.code
    }

    /// This computer's id inside the session.
    pub fn self_id(&self) -> &str {
        &self.inner.self_id
    }

    /// Host only: answers a join request.
    pub fn respond_join(&self, id: &str, allow: bool) {
        let waiting = self.inner.lock().pending.remove(id);
        if let Some((_, tx)) = waiting {
            let _ = tx.send(allow);
        }
    }

    /// Sends something copied on this computer to the others.
    pub async fn publish(&self, local: LocalClip) -> Result<Published> {
        let inner = &self.inner;
        let targets = inner.targets(None);

        let mut clip = ClipMsg {
            id: new_clip_id(),
            origin: inner.self_id.clone(),
            origin_name: inner.cfg.device_name.clone(),
            ts: now_ms(),
            ..Default::default()
        };
        let mut source = BlobSource::default();

        if !local.files.is_empty() {
            // Files win: a file copy also carries file names as text, which
            // would only confuse the other side.
            let paths = local.files.clone();
            let (files, sources) =
                tokio::task::spawn_blocking(move || plan_files(&paths)).await??;
            clip.files = Some(files);
            source.files = sources;
        } else {
            clip.text = local
                .text
                .filter(|t| !t.is_empty() && t.len() <= MAX_INLINE_TEXT);
            clip.html = local
                .html
                .filter(|h| !h.is_empty() && h.len() <= MAX_INLINE_TEXT / 2);
            if let Some(image) = local.image {
                // The other computers would refuse it, so say so here.
                if !image_size_ok(image.width, image.height) {
                    bail!("This picture is too large to share.");
                }
                let size = tokio::fs::metadata(&image.png_path)
                    .await
                    .context("cannot read the copied image")?
                    .len();
                clip.image = Some(ImageMeta {
                    size,
                    width: image.width,
                    height: image.height,
                });
                source.image = Some(image.png_path);
            }
        }
        if clip.text.is_none() && clip.html.is_none() && !clip.has_blob() {
            bail!("nothing to send");
        }

        let count = targets.len();
        if count == 0 {
            return Ok(Published { clip, targets: 0 });
        }

        if clip.has_blob() {
            let inner = inner.clone();
            let clip2 = clip.clone();
            tokio::spawn(async move {
                let id = clip2.id.clone();
                match send_blob_to_all(&inner, targets, &clip2, &source, true).await {
                    Ok(()) => inner.emit(Event::ClipSent { id }),
                    Err(e) => inner.emit(Event::ClipSendFailed {
                        id,
                        error: format!("{e:#}"),
                    }),
                }
            });
        } else {
            for link in &targets {
                let _ = link.tx.send(Msg::Clip { clip: clip.clone() });
            }
            inner.emit(Event::ClipSent {
                id: clip.id.clone(),
            });
        }
        Ok(Published {
            clip,
            targets: count,
        })
    }

    /// Ends the session (host) or leaves it (member).
    pub async fn shutdown(&self) {
        let inner = &self.inner;
        {
            let mut st = inner.lock();
            if st.ended {
                return;
            }
            st.ended = true;
        }
        if inner.role == Role::Host {
            let links = inner.targets(None);
            for link in &links {
                let _ = link.tx.send(Msg::Bye);
            }
            // Give the goodbyes a moment to leave.
            sleep(Duration::from_millis(300)).await;
            // A goodbye can still get lost, so the close says it again.
            for link in &links {
                link.conn.close(CLOSE_ENDED.into(), b"ended");
            }
        }
        inner.cancel.cancel();
        if inner.role == Role::Member {
            // The member loop says goodbye on its way out.
            sleep(Duration::from_millis(300)).await;
            let link = inner.lock().link.clone();
            if let Some(link) = link {
                link.conn.close(CLOSE_LEFT.into(), b"left");
            }
        }
        inner.endpoint.close().await;
        inner.emit(Event::Phase(Phase::Ended {
            reason: EndReason::Left,
        }));
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    fn next_no(&self) -> u64 {
        self.next_no.fetch_add(1, Ordering::Relaxed)
    }

    /// Host: everyone in the session, host first.
    fn roster(&self) -> Vec<DeviceInfo> {
        let mut list = vec![DeviceInfo {
            id: self.self_id.clone(),
            name: self.cfg.device_name.clone(),
            os: self.cfg.os.clone(),
            online: true,
            host: true,
        }];
        let mut members: Vec<DeviceInfo> = self
            .lock()
            .members
            .values()
            .map(|m| m.info.clone())
            .collect();
        members.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        list.extend(members);
        list
    }

    /// Host: tells this app and every member who is in the session.
    fn broadcast_roster(&self) {
        let roster = self.roster();
        for link in self.targets(None) {
            let _ = link.tx.send(Msg::Roster {
                devices: roster.clone(),
            });
        }
        self.emit(Event::Roster(roster));
    }

    /// The live links a clip should go to. For the host that is every online
    /// member except `skip`; for a member it is the host.
    fn targets(&self, skip: Option<&str>) -> Vec<Link> {
        let st = self.lock();
        match self.role {
            Role::Host => st
                .members
                .iter()
                .filter(|(id, _)| Some(id.as_str()) != skip)
                .filter_map(|(_, m)| m.link.clone())
                .collect(),
            Role::Member => st.link.clone().into_iter().collect(),
        }
    }
}

async fn bind_endpoint(secret: SecretKey, accept: bool) -> Result<Endpoint> {
    let mut builder = Endpoint::builder(presets::N0)
        .secret_key(secret)
        // Lets computers on the same network find each other with no internet.
        .address_lookup(MdnsAddressLookup::builder());
    if accept {
        builder = builder.alpns(vec![ALPN.to_vec()]);
    }
    builder
        .bind()
        .await
        .map_err(|e| anyhow!("could not start networking: {e}"))
}

async fn load_or_create_device_key(data_dir: &Path) -> Result<SecretKey> {
    let path = data_dir.join("device.key");
    if let Ok(bytes) = tokio::fs::read(&path).await {
        if let Ok(bytes) = <[u8; 32]>::try_from(bytes.as_slice()) {
            return Ok(SecretKey::from_bytes(&bytes));
        }
    }
    let secret = SecretKey::generate();
    tokio::fs::create_dir_all(data_dir).await?;
    tokio::fs::write(&path, secret.to_bytes()).await?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = tokio::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).await;
    }
    Ok(secret)
}

async fn reset_dir(dir: &Path) -> Result<()> {
    tokio::fs::remove_dir_all(dir).await.ok();
    tokio::fs::create_dir_all(dir)
        .await
        .with_context(|| format!("cannot create {}", dir.display()))
}

// ---------------------------------------------------------------- host ----

async fn accept_loop(inner: Arc<Inner>) {
    loop {
        tokio::select! {
            _ = inner.cancel.cancelled() => break,
            incoming = inner.endpoint.accept() => {
                let Some(incoming) = incoming else { break };
                let inner = inner.clone();
                tokio::spawn(async move {
                    if let Err(e) = serve_member(inner, incoming).await {
                        tracing::debug!("member connection ended: {e:#}");
                    }
                });
            }
        }
    }
}

async fn serve_member(inner: Arc<Inner>, incoming: Incoming) -> Result<()> {
    let conn = incoming.await?;
    let remote = conn.remote_id();
    let id = remote.to_string();

    let (mut send, mut recv) = timeout(HANDSHAKE_TIMEOUT, conn.accept_bi()).await??;
    let hello: Option<Msg> = timeout(HANDSHAKE_TIMEOUT, read_frame(&mut recv)).await??;
    let Some(Msg::Hello { proof, name, os }) = hello else {
        conn.close(1u32.into(), b"expected hello");
        bail!("no hello");
    };

    let proof = hex::decode(proof).unwrap_or_default();
    if !check_proof(
        &inner.auth_key,
        inner.host_id.as_bytes(),
        remote.as_bytes(),
        &proof,
    ) {
        reject(&mut send, &conn, RejectReason::BadCode).await;
        bail!("wrong proof from {id}");
    }
    let name = clean_label(&name, "Computer");
    let os = clean_label(&os, "unknown");

    let (already_in, room_left) = {
        let st = inner.lock();
        (
            st.approved.contains(&id),
            st.approved.len() + 1 < MAX_DEVICES,
        )
    };
    if !already_in {
        if !room_left {
            reject(&mut send, &conn, RejectReason::Full).await;
            return Ok(());
        }
        write_frame(&mut send, &Msg::Pending).await?;

        let ticket = inner.next_no();
        let (tx, rx) = oneshot::channel();
        // A newer request from the same computer replaces an older one.
        inner.lock().pending.insert(id.clone(), (ticket, tx));
        inner.emit(Event::JoinRequest {
            id: id.clone(),
            name: name.clone(),
            os: os.clone(),
        });

        let answer = tokio::select! {
            answer = rx => answer.ok(),
            _ = conn.closed() => None,
            _ = inner.cancel.cancelled() => None,
            _ = sleep(APPROVAL_TIMEOUT) => None,
        };
        match answer {
            Some(true) => {
                inner.lock().approved.insert(id.clone());
            }
            Some(false) => {
                reject(&mut send, &conn, RejectReason::Denied).await;
                return Ok(());
            }
            None => {
                let still_ours = {
                    let mut st = inner.lock();
                    match st.pending.get(&id) {
                        Some((t, _)) if *t == ticket => {
                            st.pending.remove(&id);
                            true
                        }
                        _ => false,
                    }
                };
                if still_ours {
                    inner.emit(Event::JoinRequestGone { id: id.clone() });
                }
                reject(&mut send, &conn, RejectReason::Denied).await;
                return Ok(());
            }
        }
    }

    // In. Register the link, replacing an older one from the same computer.
    let (tx, mut rx) = mpsc::unbounded_channel::<Msg>();
    let no = inner.next_no();
    let old = {
        let mut st = inner.lock();
        let link = Link {
            conn: conn.clone(),
            tx,
            no,
        };
        st.members.insert(
            id.clone(),
            Member {
                info: DeviceInfo {
                    id: id.clone(),
                    name: name.clone(),
                    os,
                    online: true,
                    host: false,
                },
                link: Some(link),
            },
        )
    };
    if let Some(Member {
        link: Some(old), ..
    }) = old
    {
        old.conn.close(0u32.into(), b"replaced");
    }

    write_frame(
        &mut send,
        &Msg::Welcome {
            your_id: id.clone(),
            roster: inner.roster(),
        },
    )
    .await?;
    inner.broadcast_roster();

    let blobs = tokio::spawn(blob_accept_loop(
        inner.clone(),
        conn.clone(),
        Some((id.clone(), name.clone())),
    ));

    // `Some(true)`: the member said goodbye. `Some(false)`: we are stopping.
    // `None`: the link broke; the reason for the close tells which it was.
    let mut inbox = whole_frames(recv);
    let said = loop {
        tokio::select! {
            msg = inbox.recv() => match msg {
                Some(Ok(Some(Msg::Clip { clip }))) => host_on_text_clip(&inner, &id, &name, clip),
                Some(Ok(Some(Msg::Bye))) => break Some(true),
                Some(Ok(Some(_))) => {}
                Some(Ok(None)) | Some(Err(_)) | None => break None,
            },
            out = rx.recv() => {
                let Some(out) = out else { break Some(false) };
                if write_frame(&mut send, &out).await.is_err() {
                    break None;
                }
            }
            _ = conn.closed() => break None,
            _ = inner.cancel.cancelled() => break Some(false),
        }
    };
    let left = match said {
        Some(left) => left,
        None => close_code(&conn).await == Some(CLOSE_LEFT),
    };
    blobs.abort();

    {
        let mut st = inner.lock();
        let is_current = st
            .members
            .get(&id)
            .and_then(|m| m.link.as_ref())
            .is_some_and(|l| l.no == no);
        if is_current {
            if left {
                st.members.remove(&id);
                st.approved.remove(&id);
            } else if let Some(m) = st.members.get_mut(&id) {
                m.link = None;
                m.info.online = false;
            }
        }
    }
    if inner.cancel.is_cancelled() {
        conn.close(CLOSE_ENDED.into(), b"ended");
    } else {
        conn.close(CLOSE_PLAIN.into(), b"bye");
    }
    inner.broadcast_roster();
    Ok(())
}

async fn reject(send: &mut iroh::endpoint::SendStream, conn: &Connection, reason: RejectReason) {
    let _ = write_frame(send, &Msg::Rejected { reason }).await;
    let _ = send.finish();
    // Let the answer arrive before the connection goes away.
    let _ = timeout(Duration::from_secs(2), send.stopped()).await;
    let code = match reason {
        RejectReason::Denied => CLOSE_DENIED,
        RejectReason::BadCode => CLOSE_BAD_CODE,
        RejectReason::Full => CLOSE_FULL,
    };
    conn.close(code.into(), b"rejected");
}

/// Reads the control stream on a task of its own and hands over whole
/// messages. A loop that also waits for other things can then turn away at
/// any moment without throwing away a message that is half read, which
/// would leave the rest of the stream unreadable.
fn whole_frames(mut recv: RecvStream) -> mpsc::Receiver<Result<Option<Msg>>> {
    let (tx, rx) = mpsc::channel(16);
    tokio::spawn(async move {
        loop {
            let frame = read_frame::<_, Msg>(&mut recv).await;
            let last = !matches!(frame, Ok(Some(_)));
            if tx.send(frame).await.is_err() || last {
                break;
            }
        }
    });
    rx
}

/// The reason number the other side gave when it closed the link. `None` when
/// the link is still up after a short wait, or went down some other way.
async fn close_code(conn: &Connection) -> Option<u32> {
    match timeout(Duration::from_secs(1), conn.closed()).await {
        Ok(ConnectionError::ApplicationClosed(close)) => {
            u32::try_from(close.error_code.into_inner()).ok()
        }
        _ => None,
    }
}

/// Host: a member copied some text. Use it here and pass it on.
fn host_on_text_clip(inner: &Arc<Inner>, from_id: &str, from_name: &str, mut clip: ClipMsg) {
    if clip.has_blob() || crate::blob::validate_clip(&clip).is_err() {
        return;
    }
    if clip.text.as_ref().is_none_or(|t| t.is_empty()) && clip.html.is_none() {
        return;
    }
    // The host knows who sent it; do not trust what the message claims.
    clip.origin = from_id.to_string();
    clip.origin_name = from_name.to_string();
    // A fresh id from the host, so no member can reuse another clip's id.
    clip.id = new_clip_id();

    for link in inner.targets(Some(from_id)) {
        let _ = link.tx.send(Msg::Clip { clip: clip.clone() });
    }
    inner.emit(Event::ClipReady(ReceivedClip {
        clip,
        image_path: None,
        file_paths: Vec::new(),
    }));
}

// -------------------------------------------------------------- member ----

enum Exit {
    /// The host said the session is over.
    HostEnded,
    /// This computer chose to leave.
    Left,
    /// The host turned us away.
    Rejected(RejectReason),
}

async fn member_loop(inner: Arc<Inner>) {
    let started = Instant::now();
    let mut ever_joined = false;
    let mut wait = Duration::from_secs(1);

    let reason = loop {
        let mut joined_now = false;
        // `member_once` watches for "leave" itself at every step. It must not
        // be cut short from here: leaving has a goodbye to finish.
        let result = member_once(&inner, &mut joined_now).await;
        inner.lock().link = None;
        if joined_now {
            ever_joined = true;
            wait = Duration::from_secs(1);
        }
        match result {
            Ok(Exit::Left) => break EndReason::Left,
            Ok(Exit::HostEnded) => break EndReason::HostEnded,
            Ok(Exit::Rejected(RejectReason::Denied)) => break EndReason::Denied,
            Ok(Exit::Rejected(RejectReason::BadCode)) => break EndReason::BadCode,
            Ok(Exit::Rejected(RejectReason::Full)) => break EndReason::Full,
            Err(e) => {
                tracing::debug!("link to host failed: {e:#}");
                if !ever_joined && started.elapsed() > FIRST_JOIN_WINDOW {
                    break EndReason::NotFound;
                }
            }
        }
        if inner.cancel.is_cancelled() {
            break EndReason::Left;
        }
        if ever_joined {
            inner.emit(Event::Phase(Phase::Reconnecting));
        }
        tokio::select! {
            _ = inner.cancel.cancelled() => break EndReason::Left,
            _ = sleep(wait) => {}
        }
        wait = (wait * 2).min(Duration::from_secs(15));
    };

    let already = {
        let mut st = inner.lock();
        std::mem::replace(&mut st.ended, true)
    };
    if !already {
        inner.emit(Event::Phase(Phase::Ended { reason }));
        inner.endpoint.close().await;
    }
}

/// One attempt: dial the host, get let in, then pass messages until the link
/// drops or the session ends.
async fn member_once(inner: &Arc<Inner>, joined: &mut bool) -> Result<Exit> {
    let conn = tokio::select! {
        _ = inner.cancel.cancelled() => return Ok(Exit::Left),
        dialed = timeout(DIAL_TIMEOUT, inner.endpoint.connect(inner.host_id, ALPN)) => {
            dialed.map_err(|_| anyhow!("dial timed out"))??
        }
    };
    let mut exit = member_link(inner, &conn, joined).await;

    // The link broke before we were told why. If the host closed it on
    // purpose, the close itself carries the reason.
    if exit.is_err() {
        let told = match close_code(&conn).await {
            Some(CLOSE_ENDED) => Some(Exit::HostEnded),
            Some(CLOSE_DENIED) => Some(Exit::Rejected(RejectReason::Denied)),
            Some(CLOSE_BAD_CODE) => Some(Exit::Rejected(RejectReason::BadCode)),
            Some(CLOSE_FULL) => Some(Exit::Rejected(RejectReason::Full)),
            _ => None,
        };
        if let Some(told) = told {
            exit = Ok(told);
        }
    }
    if matches!(exit, Ok(Exit::Left)) {
        conn.close(CLOSE_LEFT.into(), b"left");
    } else {
        conn.close(CLOSE_PLAIN.into(), b"bye");
    }
    exit
}

/// The life of one link to the host, from hello to the end.
async fn member_link(inner: &Arc<Inner>, conn: &Connection, joined: &mut bool) -> Result<Exit> {
    let (mut send, mut recv) = conn.open_bi().await?;

    let proof = join_proof(
        &inner.auth_key,
        inner.host_id.as_bytes(),
        inner.endpoint.id().as_bytes(),
    );
    write_frame(
        &mut send,
        &Msg::Hello {
            proof: hex::encode(proof),
            name: inner.cfg.device_name.clone(),
            os: inner.cfg.os.clone(),
        },
    )
    .await?;

    let roster = loop {
        // Leaving while still waiting to be let in: nothing is half done, so
        // the read can simply be dropped.
        let msg: Option<Msg> = tokio::select! {
            _ = inner.cancel.cancelled() => return Ok(Exit::Left),
            msg = read_frame(&mut recv) => msg?,
        };
        match msg {
            Some(Msg::Pending) => inner.emit(Event::Phase(Phase::Pending)),
            Some(Msg::Welcome { roster, .. }) => break roster,
            Some(Msg::Rejected { reason }) => return Ok(Exit::Rejected(reason)),
            Some(Msg::Bye) => return Ok(Exit::HostEnded),
            Some(_) => {}
            None => bail!("host closed the link during hello"),
        }
    };

    let (tx, mut rx) = mpsc::unbounded_channel::<Msg>();
    inner.lock().link = Some(Link {
        conn: conn.clone(),
        tx,
        no: inner.next_no(),
    });
    *joined = true;
    inner.emit(Event::Phase(Phase::Joined));
    inner.emit(Event::Roster(roster));

    let blobs = tokio::spawn(blob_accept_loop(inner.clone(), conn.clone(), None));
    let mut inbox = whole_frames(recv);
    let exit = loop {
        tokio::select! {
            msg = inbox.recv() => match msg {
                Some(Ok(Some(Msg::Roster { devices }))) => inner.emit(Event::Roster(devices)),
                Some(Ok(Some(Msg::Clip { clip }))) => {
                    if !clip.has_blob() && crate::blob::validate_clip(&clip).is_ok() {
                        inner.emit(Event::ClipReady(ReceivedClip {
                            clip,
                            image_path: None,
                            file_paths: Vec::new(),
                        }));
                    }
                }
                Some(Ok(Some(Msg::Bye))) => break Ok(Exit::HostEnded),
                Some(Ok(Some(_))) => {}
                Some(Ok(None)) | None => break Err(anyhow!("host closed the link")),
                Some(Err(e)) => break Err(e),
            },
            out = rx.recv() => {
                let Some(out) = out else { break Err(anyhow!("send queue closed")) };
                if let Err(e) = write_frame(&mut send, &out).await {
                    break Err(e);
                }
            }
            _ = inner.cancel.cancelled() => {
                let _ = write_frame(&mut send, &Msg::Bye).await;
                let _ = send.finish();
                let _ = timeout(Duration::from_millis(250), send.stopped()).await;
                break Ok(Exit::Left);
            }
        }
    };
    blobs.abort();
    exit
}

// --------------------------------------------------------------- blobs ----

/// Takes in every image or file clip the other side sends on this connection.
/// `from` is set on the host: the member this connection belongs to.
async fn blob_accept_loop(inner: Arc<Inner>, conn: Connection, from: Option<(String, String)>) {
    // Only a few at a time: the next one is not even looked at until one of
    // the running ones is done.
    let slots = Arc::new(Semaphore::new(INCOMING_AT_ONCE));
    loop {
        let Ok(slot) = slots.clone().acquire_owned().await else {
            return;
        };
        let Ok(recv) = conn.accept_uni().await else {
            return;
        };
        let inner = inner.clone();
        let from = from.clone();
        tokio::spawn(async move {
            receive_blob(inner, recv, from).await;
            drop(slot);
        });
    }
}

async fn receive_blob(inner: Arc<Inner>, mut recv: RecvStream, from: Option<(String, String)>) {
    let mut clip = match timeout(Duration::from_secs(30), read_blob_header(&mut recv)).await {
        Ok(Ok(clip)) => clip,
        _ => return,
    };
    if let Some((id, name)) = &from {
        // The host knows who sent it; do not trust what the message claims.
        clip.origin = id.clone();
        clip.origin_name = name.clone();
        // A fresh id from the host, so no member can reuse another clip's id.
        clip.id = new_clip_id();
    }
    inner.emit(Event::ClipIncoming { clip: clip.clone() });

    let size = clip.blob_size();
    let mut meter = Meter::new(&inner, &clip.id, size, false);
    // Space that other running transfers will still fill counts as taken, so
    // several at once cannot each be told there is room. One clip is at most
    // `MAX_CLIP_BYTES`, so these sums cannot overflow.
    let (_promised, others) = Promised::new(&inner.incoming, size);
    let result = match ensure_room(&inner.cfg.inbox_dir, size.saturating_add(others)).await {
        Ok(()) => read_blob_body(&mut recv, &clip, &inner.cfg.inbox_dir, |n| meter.tick(n)).await,
        Err(e) => Err(e),
    };
    if result.is_err() {
        // Tell the sender to stop; there is no use in sending the rest.
        let _ = recv.stop(0u32.into());
    }
    match result {
        Ok(received) => {
            prune_inbox(&inner.cfg.inbox_dir, INBOX_KEEP).await;
            inner.emit(Event::ClipReady(received));
            // Every byte is here, but the sender's "that was all" may still be
            // on its way. Wait for it: hanging up first would look to the
            // sender like we stopped the transfer, and it would call a good
            // send a failed one.
            let mut end = [0u8; 1];
            let _ = timeout(Duration::from_secs(5), recv.read(&mut end)).await;
            if inner.role == Role::Host {
                let skip = from.as_ref().map(|(id, _)| id.as_str());
                let targets = inner.targets(skip);
                if !targets.is_empty() {
                    let source = source_from_inbox(&inner.cfg.inbox_dir, &clip);
                    if let Err(e) = send_blob_to_all(&inner, targets, &clip, &source, false).await {
                        tracing::warn!("could not pass clip on: {e:#}");
                    }
                }
            }
        }
        Err(e) => inner.emit(Event::ClipFailed {
            id: clip.id.clone(),
            error: format!("{e:#}"),
        }),
    }
}

/// Sends one blob clip to several computers at the same time.
async fn send_blob_to_all(
    inner: &Arc<Inner>,
    targets: Vec<Link>,
    clip: &ClipMsg,
    source: &BlobSource,
    report: bool,
) -> Result<()> {
    let total = clip.blob_size();
    let last = targets.len().saturating_sub(1);
    let mut jobs = Vec::new();
    for (i, link) in targets.into_iter().enumerate() {
        let inner = inner.clone();
        let clip = clip.clone();
        let source = source.clone();
        // Show progress for one of the transfers; they run side by side.
        let show = report && i == last;
        jobs.push(tokio::spawn(async move {
            let mut send = link.conn.open_uni().await?;
            let mut meter = Meter::new(&inner, &clip.id, total, true);
            send_blob(&mut send, &clip, &source, |n| {
                if show {
                    meter.tick(n)
                }
            })
            .await?;
            send.finish()?;
            match send.stopped().await {
                Ok(None) => Ok(()),
                Ok(Some(_)) => Err(anyhow!("the other computer stopped the transfer")),
                Err(e) => Err(anyhow!("the link dropped during the transfer: {e}")),
            }
        }));
    }
    let mut delivered = 0;
    let mut first_error = None;
    for job in jobs {
        match job.await {
            Ok(Ok(())) => delivered += 1,
            Ok(Err(e)) => first_error = first_error.or(Some(e)),
            Err(e) => first_error = first_error.or(Some(anyhow!(e))),
        }
    }
    match first_error {
        Some(e) if delivered == 0 => Err(e),
        _ => Ok(()),
    }
}

/// Sends progress events, but not more often than is useful to draw.
struct Meter {
    events: mpsc::UnboundedSender<Event>,
    id: String,
    total: u64,
    sending: bool,
    last: Instant,
}

impl Meter {
    fn new(inner: &Arc<Inner>, id: &str, total: u64, sending: bool) -> Self {
        Self {
            events: inner.events.clone(),
            id: id.to_string(),
            total,
            sending,
            last: Instant::now() - Duration::from_secs(1),
        }
    }

    fn tick(&mut self, done: u64) {
        if done >= self.total || self.last.elapsed() >= Duration::from_millis(120) {
            self.last = Instant::now();
            let _ = self.events.send(Event::ClipProgress {
                id: self.id.clone(),
                done,
                total: self.total,
                sending: self.sending,
            });
        }
    }
}

// ------------------------------------------------------------- helpers ----

fn new_clip_id() -> String {
    hex::encode(rand::random::<[u8; 8]>())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Tidies a name that came from another computer before it is shown.
fn clean_label(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(40)
        .collect::<String>()
        .trim()
        .to_string();
    if cleaned.is_empty() {
        fallback.to_string()
    } else {
        cleaned
    }
}
