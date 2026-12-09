//! Peer-to-Peer Real-Time Collaborative Synchronization Engine for Rnote.
//!
//! Provides:
//! - [`clock`]: Hybrid Logical Clocks (`Hlc`, `HlcClock`) and `VectorClock`
//! - [`crdt`]: Deterministic LWW-Element-Set CRDT document state (`CollabDocState`),
//!   operations (`CollabOp`), snapshots (`DocSnapshot`), and per-peer undo/redo (`LocalUndoTracker`)
//! - [`protocol`]: Compressed length-prefixed wire framing (`WireMessage`), presence/preview types,
//!   and compact `ShareCode` encoding
//! - [`transport`]: Real TCP P2P hosting/joining (`P2pSession`) with non-blocking UI event polling
//!   and optional UDP LAN discovery (`LanDiscovery`)

pub mod clock;
pub mod crdt;
pub mod guard;
pub mod merge;
pub mod protocol;
pub mod secure;
pub mod transport;

pub use clock::{Hlc, HlcClock, PeerId, VectorClock, current_time_ms};
pub use crdt::{
    ApplyOutcome, CollabDocState, CollabOp, CollabStrokeId, DocMetaRecord, DocSnapshot,
    LocalUndoTracker, StrokeRecord, UndoEntry, WireElement, WireSegment,
};
pub use protocol::{
    CollabError, GUEST_MAX_FRAME_SIZE, MAX_FRAME_SIZE, PROTOCOL_VERSION, PeerInfo, PeerPresence,
    Result, SHARE_CODE_PREFIX, ShareCode, WireMessage, read_frame, read_frame_limited, write_frame,
};
pub use transport::{
    DEFAULT_LAN_DISCOVERY_PORT, HostConfig, InvitePolicy, InviteStatus, JoinConfig, JoinDecision,
    JoinRequest, LanAnnouncement, LanDiscovery, P2pSession, SessionEvent, SessionRole,
};
