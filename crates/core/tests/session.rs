//! End-to-end test: a host and two members in one process, talking over the
//! real network stack (so it needs a working network).

use std::{path::PathBuf, time::Duration};

use cliphop_core::{
    Config, EndReason, Event, LocalClip, LocalImage, Phase, ReceivedClip, Session, SessionCode,
};
use tokio::{sync::mpsc::UnboundedReceiver, time::timeout};

const WAIT: Duration = Duration::from_secs(60);

fn temp_root(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cliphop-it-{tag}-{}-{}",
        std::process::id(),
        rand::random::<u32>()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The first bytes of a PNG of this size, filled up to `len` bytes.
fn fake_png(width: u32, height: u32, len: usize) -> Vec<u8> {
    let mut png = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    png.extend(13u32.to_be_bytes());
    png.extend(b"IHDR");
    png.extend(width.to_be_bytes());
    png.extend(height.to_be_bytes());
    png.resize(len, 8);
    png
}

fn config(root: &PathBuf, name: &str) -> Config {
    Config {
        device_name: name.to_string(),
        os: "test".to_string(),
        data_dir: root.join(name).join("data"),
        inbox_dir: root.join(name).join("inbox"),
    }
}

/// Waits for the first event that `pick` accepts, skipping the rest.
async fn wait_for<T>(
    rx: &mut UnboundedReceiver<Event>,
    what: &str,
    mut pick: impl FnMut(Event) -> Option<T>,
) -> T {
    let found = timeout(WAIT, async {
        loop {
            let event = rx.recv().await.expect("event stream closed");
            if let Some(value) = pick(event) {
                return value;
            }
        }
    })
    .await;
    found.unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

async fn wait_ready(rx: &mut UnboundedReceiver<Event>, what: &str) -> ReceivedClip {
    wait_for(rx, what, |e| match e {
        Event::ClipReady(clip) => Some(clip),
        Event::ClipFailed { error, .. } => panic!("clip failed: {error}"),
        _ => None,
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn host_and_two_members_share_clips() {
    let root = temp_root("share");

    // Host starts.
    let (host, mut host_rx) = Session::host(config(&root, "Host")).await.unwrap();
    let code = host.code().clone();
    wait_for(&mut host_rx, "hosting", |e| {
        matches!(e, Event::Phase(Phase::Hosting)).then_some(())
    })
    .await;

    // First member joins and is allowed.
    let (alice, mut alice_rx) = Session::join(config(&root, "Alice"), code.clone())
        .await
        .unwrap();
    let alice_id = wait_for(&mut host_rx, "alice's join request", |e| match e {
        Event::JoinRequest { id, name, .. } => {
            assert_eq!(name, "Alice");
            Some(id)
        }
        _ => None,
    })
    .await;
    assert_eq!(alice_id, alice.self_id());
    wait_for(&mut alice_rx, "alice pending", |e| {
        matches!(e, Event::Phase(Phase::Pending)).then_some(())
    })
    .await;
    host.respond_join(&alice_id, true);
    wait_for(&mut alice_rx, "alice joined", |e| {
        matches!(e, Event::Phase(Phase::Joined)).then_some(())
    })
    .await;
    let roster = wait_for(&mut alice_rx, "alice roster", |e| match e {
        Event::Roster(r) => Some(r),
        _ => None,
    })
    .await;
    assert_eq!(roster.len(), 2);
    assert!(roster[0].host && roster[0].name == "Host");

    // Second member joins and is allowed.
    let (bob, mut bob_rx) = Session::join(config(&root, "Bob"), code.clone())
        .await
        .unwrap();
    let bob_id = wait_for(&mut host_rx, "bob's join request", |e| match e {
        Event::JoinRequest { id, .. } => Some(id),
        _ => None,
    })
    .await;
    host.respond_join(&bob_id, true);
    wait_for(&mut bob_rx, "bob joined", |e| {
        matches!(e, Event::Phase(Phase::Joined)).then_some(())
    })
    .await;

    // Text copied on a member reaches the host and the other member.
    let sent = alice
        .publish(LocalClip {
            text: Some("hello from alice".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(sent.targets, 1);
    let got = wait_ready(&mut host_rx, "text on host").await;
    assert_eq!(got.clip.text.as_deref(), Some("hello from alice"));
    assert_eq!(got.clip.origin, alice_id);
    assert_eq!(got.clip.origin_name, "Alice");
    let got = wait_ready(&mut bob_rx, "text on bob").await;
    assert_eq!(got.clip.text.as_deref(), Some("hello from alice"));
    assert_eq!(got.clip.origin_name, "Alice");

    // Files copied on the host reach both members.
    let src = root.join("src");
    std::fs::create_dir_all(src.join("Folder/empty")).unwrap();
    std::fs::write(src.join("note.txt"), b"a note").unwrap();
    std::fs::write(src.join("Folder/big.bin"), vec![5u8; 3_000_000]).unwrap();
    let sent = host
        .publish(LocalClip {
            files: vec![src.join("note.txt"), src.join("Folder")],
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(sent.targets, 2);
    for (rx, who) in [(&mut alice_rx, "alice"), (&mut bob_rx, "bob")] {
        let got = wait_ready(rx, &format!("files on {who}")).await;
        assert_eq!(got.clip.origin_name, "Host");
        assert_eq!(got.file_paths.len(), 2);
        assert_eq!(std::fs::read(&got.file_paths[0]).unwrap(), b"a note");
        assert!(got.file_paths[1].join("empty").is_dir());
        assert_eq!(
            std::fs::read(got.file_paths[1].join("big.bin"))
                .unwrap()
                .len(),
            3_000_000
        );
    }
    wait_for(&mut host_rx, "host told the files were sent", |e| match e {
        Event::ClipSent { id } => (id == sent.clip.id).then_some(()),
        Event::ClipSendFailed { error, .. } => panic!("send failed: {error}"),
        _ => None,
    })
    .await;

    // An image copied on a member goes through the host to the other member.
    let png = src.join("shot.png");
    std::fs::write(&png, fake_png(640, 480, 200_000)).unwrap();
    let from_bob = bob
        .publish(LocalClip {
            text: Some("a caption".into()),
            image: Some(LocalImage {
                png_path: png,
                width: 640,
                height: 480,
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    let got = wait_ready(&mut host_rx, "image on host").await;
    assert_eq!(got.clip.origin, bob_id);
    // The host gives what a member sends a new id of its own.
    assert_ne!(got.clip.id, from_bob.clip.id);
    assert_eq!(got.clip.text.as_deref(), Some("a caption"));
    assert_eq!(
        std::fs::read(got.image_path.unwrap()).unwrap().len(),
        200_000
    );
    let got = wait_ready(&mut alice_rx, "image on alice").await;
    assert_eq!(got.clip.origin_name, "Bob");
    assert_eq!(got.clip.image.as_ref().unwrap().width, 640);
    assert_eq!(
        std::fs::read(got.image_path.unwrap()).unwrap().len(),
        200_000
    );

    // A member leaves: the others see it go.
    bob.shutdown().await;
    wait_for(&mut host_rx, "roster without bob", |e| match e {
        Event::Roster(r) => (r.len() == 2).then_some(()),
        _ => None,
    })
    .await;

    // The host ends the session: the member is told.
    host.shutdown().await;
    wait_for(&mut alice_rx, "alice told the session ended", |e| match e {
        Event::Phase(Phase::Ended { reason }) => {
            assert_eq!(reason, EndReason::HostEnded);
            Some(())
        }
        _ => None,
    })
    .await;

    std::fs::remove_dir_all(root).ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn denied_member_is_turned_away() {
    let root = temp_root("deny");
    let (host, mut host_rx) = Session::host(config(&root, "Host")).await.unwrap();
    let (_eve, mut eve_rx) = Session::join(config(&root, "Eve"), host.code().clone())
        .await
        .unwrap();
    let id = wait_for(&mut host_rx, "join request", |e| match e {
        Event::JoinRequest { id, .. } => Some(id),
        _ => None,
    })
    .await;
    host.respond_join(&id, false);
    wait_for(&mut eve_rx, "eve denied", |e| match e {
        Event::Phase(Phase::Ended { reason }) => {
            assert_eq!(reason, EndReason::Denied);
            Some(())
        }
        _ => None,
    })
    .await;
    host.shutdown().await;
    std::fs::remove_dir_all(root).ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_code_finds_no_session() {
    let root = temp_root("wrong");
    // Nobody is hosting this code.
    let code = SessionCode::parse("000000000001").unwrap();
    let (_lost, mut rx) = Session::join(config(&root, "Lost"), code).await.unwrap();
    let found = timeout(Duration::from_secs(120), async {
        loop {
            if let Some(Event::Phase(Phase::Ended { reason })) = rx.recv().await {
                return reason;
            }
        }
    })
    .await
    .expect("should give up within two minutes");
    assert_eq!(found, EndReason::NotFound);
    std::fs::remove_dir_all(root).ok();
}
