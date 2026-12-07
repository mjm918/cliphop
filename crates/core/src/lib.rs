//! ClipHop core: sessions, the join check, and moving clips between computers.
//!
//! This crate knows nothing about windows or the system clipboard. The app
//! feeds it what was copied here ([`Session::publish`]) and listens for what
//! arrives from the others ([`Event`]).

pub mod blob;
pub mod code;
pub mod proto;
pub mod session;

pub use blob::ReceivedClip;
pub use code::SessionCode;
pub use proto::{ClipMsg, DeviceInfo, FileEntry, FilesMeta, ImageMeta};
pub use session::{
    Config, EndReason, Event, LocalClip, LocalImage, Phase, Published, Role, Session,
};
