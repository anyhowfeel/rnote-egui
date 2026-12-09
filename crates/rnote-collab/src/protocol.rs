use crate::clock::{PeerId, VectorClock};
use crate::crdt::{CollabOp, CollabStrokeId, DocSnapshot};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use serde::{Deserialize, Serialize};
use std::io::{self, ErrorKind, Read, Write};
use thiserror::Error;

/// Current wire protocol version.
pub const PROTOCOL_VERSION: u32 = 3;

/// Maximum permitted compressed or decompressed frame size (32 MiB).
pub const MAX_FRAME_SIZE: usize = 32 * 1024 * 1024;

/// Largest frame the host accepts from an authenticated guest. Guests only send ops, presence,
/// previews and clock requests; the multi-megabyte snapshots flow host to guest only.
pub const GUEST_MAX_FRAME_SIZE: usize = 4 * 1024 * 1024;

/// Largest frame accepted before a peer has proved it knows the room token (inside the encrypted
/// channel; raw handshake records are bounded far tighter by the secure layer).
pub const HANDSHAKE_MAX_FRAME_SIZE: usize = 64 * 1024;

/// How long a frame may stall half way before the connection is given up.
const FRAME_STALL: std::time::Duration = std::time::Duration::from_secs(15);

/// Human-readable prefix for encoded share codes.
pub const SHARE_CODE_PREFIX: &str = "RNOTE-";

/// Errors produced by `rnote-collab` protocol, framing, and transport layers.
#[derive(Debug, Error)]
pub enum CollabError {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),

    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("frame exceeds maximum allowed size ({size} > {max} bytes)")]
    FrameTooLarge { size: usize, max: usize },

    #[error("invalid share code: {0}")]
    InvalidShareCode(String),

    #[error("protocol handshake failed: {0}")]
    HandshakeFailed(String),

    #[error("secure channel error: {0}")]
    Crypto(#[from] snow::Error),

    #[error("read timeout waiting for frame")]
    Timeout,

    #[error("connection closed")]
    ConnectionClosed,

    #[error("session is not running")]
    SessionStopped,

    #[error("operation only permitted on host")]
    HostOnly,
}

pub type Result<T> = std::result::Result<T, CollabError>;

/// Static identity metadata for a connected peer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerInfo {
    pub peer_id: PeerId,
    pub name: String,
    pub color: [u8; 4],
    pub read_only: bool,
}

/// Real-time ephemeral presence state for a peer (cursor, viewport, selection, active tool).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PeerPresence {
    pub peer_id: PeerId,
    pub name: String,
    pub color: [u8; 4],
    pub cursor_x: f64,
    pub cursor_y: f64,
    pub active_tool: String,
    pub is_drawing: bool,
    /// The peer's camera is mirroring another peer, so its cursor is not shown.
    #[serde(default)]
    pub following: bool,
    pub last_seen_ms: u64,
    /// Optional document-space viewport bounds `[min_x, min_y, max_x, max_y]`
    /// so collaborators can see where this peer is looking and jump to them.
    #[serde(default)]
    pub viewport_bounds: Option<[f64; 4]>,
    /// Strokes currently selected by this peer for collaborative selection awareness.
    #[serde(default)]
    pub selected_strokes: Vec<CollabStrokeId>,
}

/// All messages exchanged over the P2P TCP wire protocol.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum WireMessage {
    Hello {
        protocol_version: u32,
        peer: PeerInfo,
    },
    Welcome {
        host_peer: PeerInfo,
        snapshot: DocSnapshot,
        peers: Vec<PeerInfo>,
        read_only: bool,
    },
    Ops(Vec<CollabOp>),
    SyncRequest(VectorClock),
    SyncResponse(DocSnapshot),
    Presence(PeerPresence),
    Ping {
        timestamp_ms: u64,
    },
    Pong {
        timestamp_ms: u64,
    },
    PeerJoined(PeerInfo),
    PeerLeft {
        peer_id: PeerId,
    },
    Kick {
        reason: String,
    },
    Error {
        message: String,
    },
}

/// Writes a length-prefixed, zlib-compressed JSON frame to `writer`.
pub fn write_frame<W: Write>(writer: &mut W, msg: &WireMessage) -> Result<()> {
    let json = serde_json::to_vec(msg)?;
    if json.len() > MAX_FRAME_SIZE {
        return Err(CollabError::FrameTooLarge {
            size: json.len(),
            max: MAX_FRAME_SIZE,
        });
    }

    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&json)?;
    let compressed = encoder.finish()?;

    if compressed.len() > MAX_FRAME_SIZE {
        return Err(CollabError::FrameTooLarge {
            size: compressed.len(),
            max: MAX_FRAME_SIZE,
        });
    }

    let len = compressed.len() as u32;
    writer.write_all(&len.to_be_bytes())?;
    writer.write_all(&compressed)?;
    writer.flush()?;
    Ok(())
}

/// Reads a length-prefixed, zlib-compressed JSON frame from `reader`.
///
/// Guards both compressed and decompressed payload sizes against `MAX_FRAME_SIZE`.
/// If the underlying reader returns `WouldBlock` or `TimedOut` before any header
/// bytes are received, returns `Err(CollabError::Timeout)`.
pub fn read_frame<R: Read>(reader: &mut R) -> Result<WireMessage> {
    read_frame_limited(reader, MAX_FRAME_SIZE)
}

/// Fills `buf`, riding out the short read timeouts the session sockets use to poll for shutdown.
fn read_full<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<()> {
    let mut filled = 0;
    let mut last_progress = std::time::Instant::now();
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => return Err(CollabError::ConnectionClosed),
            Ok(n) => {
                filled += n;
                last_progress = std::time::Instant::now();
            }
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::Interrupted | ErrorKind::WouldBlock | ErrorKind::TimedOut
                ) =>
            {
                if last_progress.elapsed() > FRAME_STALL {
                    return Err(CollabError::Io(io::Error::new(
                        ErrorKind::TimedOut,
                        "frame stalled",
                    )));
                }
            }
            Err(e) => return Err(CollabError::Io(e)),
        }
    }
    Ok(())
}

/// Like [`read_frame`], but refuses frames larger than `max` bytes.
pub fn read_frame_limited<R: Read>(reader: &mut R, max: usize) -> Result<WireMessage> {
    let mut len_buf = [0u8; 4];

    // Only an idle timeout before the first byte is a clean "nothing yet": once a frame has
    // started, a timeout must not abandon it or the stream would lose its framing.
    loop {
        match reader.read(&mut len_buf[..1]) {
            Ok(0) => return Err(CollabError::ConnectionClosed),
            Ok(_) => break,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                return Err(CollabError::Timeout);
            }
            Err(e) => return Err(CollabError::Io(e)),
        }
    }
    read_full(reader, &mut len_buf[1..])?;

    let compressed_len = u32::from_be_bytes(len_buf) as usize;
    if compressed_len == 0 {
        return Err(CollabError::HandshakeFailed(
            "empty zero-length frame".to_string(),
        ));
    }
    if compressed_len > max {
        return Err(CollabError::FrameTooLarge {
            size: compressed_len,
            max,
        });
    }

    let mut compressed = vec![0u8; compressed_len];
    read_full(reader, &mut compressed)?;

    let decoder = ZlibDecoder::new(compressed.as_slice());
    let mut limited = decoder.take((max as u64) + 1);
    let mut decompressed = Vec::new();
    limited.read_to_end(&mut decompressed)?;

    if decompressed.len() > max {
        return Err(CollabError::FrameTooLarge {
            size: decompressed.len(),
            max,
        });
    }

    let msg: WireMessage = serde_json::from_slice(&decompressed)?;
    Ok(msg)
}

/// Compact invite code encoding host endpoint, the secret room token, the host's pinned
/// public key and an optional session display hint.
///
/// The code is a secret: the token authenticates the guest and `host_key` authenticates the
/// host. Neither is ever sent over the network; share the code over a trusted channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareCode {
    pub host: String,
    pub port: u16,
    pub token: String,
    /// Host static X25519 public key, base64url without padding.
    pub host_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

impl ShareCode {
    /// Creates a new `ShareCode`.
    pub fn new(
        host: impl Into<String>,
        port: u16,
        token: impl Into<String>,
        host_key: [u8; 32],
        display_name: Option<String>,
    ) -> Self {
        Self {
            host: host.into(),
            port,
            token: token.into(),
            host_key: URL_SAFE_NO_PAD.encode(host_key),
            display_name,
        }
    }

    /// Returns the pinned host public key.
    pub fn host_key_bytes(&self) -> Result<[u8; 32]> {
        URL_SAFE_NO_PAD
            .decode(&self.host_key)
            .ok()
            .and_then(|b| <[u8; 32]>::try_from(b).ok())
            .ok_or_else(|| CollabError::InvalidShareCode("invalid host key".to_string()))
    }

    /// Encodes the share code into a compact `RNOTE-<base64url>` string.
    pub fn encode(&self) -> String {
        let json = serde_json::to_vec(self).expect("ShareCode serialization cannot fail");
        let b64 = URL_SAFE_NO_PAD.encode(&json);
        format!("{SHARE_CODE_PREFIX}{b64}")
    }

    /// Decodes a `RNOTE-<base64url>` string into a validated `ShareCode`.
    pub fn decode(input: &str) -> Result<Self> {
        let trimmed = input.trim();
        let payload = trimmed.strip_prefix(SHARE_CODE_PREFIX).ok_or_else(|| {
            CollabError::InvalidShareCode(format!("missing '{SHARE_CODE_PREFIX}' prefix"))
        })?;

        if payload.is_empty() {
            return Err(CollabError::InvalidShareCode("empty payload".to_string()));
        }

        let bytes = URL_SAFE_NO_PAD
            .decode(payload)
            .map_err(|e| CollabError::InvalidShareCode(format!("invalid base64url: {e}")))?;

        let code: ShareCode = serde_json::from_slice(&bytes)
            .map_err(|e| CollabError::InvalidShareCode(format!("invalid json payload: {e}")))?;

        if code.host.trim().is_empty() {
            return Err(CollabError::InvalidShareCode(
                "host cannot be empty".to_string(),
            ));
        }
        if code.port == 0 {
            return Err(CollabError::InvalidShareCode(
                "port must be non-zero".to_string(),
            ));
        }
        if code.token.trim().is_empty() {
            return Err(CollabError::InvalidShareCode(
                "room token cannot be empty".to_string(),
            ));
        }
        code.host_key_bytes()?;

        Ok(code)
    }

    /// Returns a `host:port` string suitable for `TcpStream::connect`,
    /// properly bracketing IPv6 literals.
    pub fn socket_addr_string(&self) -> String {
        if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}
