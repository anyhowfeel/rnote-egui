use crate::clock::PeerId;
use crate::crdt::{ApplyOutcome, CollabDocState, CollabOp};
use crate::guard::{
    MAX_OPS_PER_FRAME, MAX_PEERS, RateLimiter, admit_ops, check_snapshot, clean_peer_info,
    clean_presence, op_byte_size,
};
use crate::protocol::{
    CollabError, GUEST_MAX_FRAME_SIZE, HANDSHAKE_MAX_FRAME_SIZE, PROTOCOL_VERSION, PeerInfo,
    PeerPresence, Result, ShareCode, WireMessage, read_frame, read_frame_limited, write_frame,
};
use crate::secure::{
    Accepted, HANDSHAKE_DEADLINE, HostHandshakeError, HostKeys, Identity, accept_handshake,
    connect_handshake, constant_time_eq,
};
use rand::RngExt;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::ErrorKind;
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// Maximum simultaneously open connections (authenticated plus handshaking).
pub const MAX_CONNECTIONS: usize = 16;
/// Maximum connections that have not finished authenticating.
pub const MAX_PREAUTH_CONNECTIONS: usize = 4;
/// Maximum simultaneous connections from one IP address.
pub const MAX_CONNECTIONS_PER_IP: usize = 8;
/// Minimum length accepted for a caller-supplied room token.
pub const MIN_ROOM_TOKEN_LEN: usize = 16;
/// Minimum number of distinct characters in a caller-supplied room token.
pub const MIN_ROOM_TOKEN_DISTINCT: usize = 10;

/// Rejects tokens too short or repetitive to resist guessing, such as `aaaaaaaaaaaaaaaa`.
pub fn is_strong_room_token(token: &str) -> bool {
    let distinct: std::collections::HashSet<char> = token.chars().collect();
    token.chars().count() >= MIN_ROOM_TOKEN_LEN && distinct.len() >= MIN_ROOM_TOKEN_DISTINCT
}
const BAN_BASE: Duration = Duration::from_millis(250);
const BAN_MAX: Duration = Duration::from_secs(300);
const FAILURE_MEMORY: Duration = Duration::from_secs(600);

#[derive(Default)]
struct IpRecord {
    open: usize,
    failures: u32,
    banned_until: Option<Instant>,
    last_failure: Option<Instant>,
}

#[derive(Default)]
struct LimiterState {
    total: usize,
    preauth: usize,
    ips: HashMap<IpAddr, IpRecord>,
}

/// Caps concurrent and pre-auth connections and bans IPs with exponential delay after failures.
#[derive(Clone)]
struct Limiter {
    state: Arc<Mutex<LimiterState>>,
    max_total: usize,
    max_preauth: usize,
    max_per_ip: usize,
}

/// Holds one connection slot; releases it on drop.
struct ConnSlot {
    limiter: Limiter,
    ip: IpAddr,
    preauth: bool,
}

impl Limiter {
    fn new(max_total: usize, max_preauth: usize, max_per_ip: usize) -> Self {
        Self {
            state: Arc::default(),
            max_total,
            max_preauth,
            max_per_ip,
        }
    }

    fn admit(&self, ip: IpAddr) -> Option<ConnSlot> {
        let mut s = self.state.lock().ok()?;
        let now = Instant::now();
        if s.ips.len() > 256 {
            s.ips.retain(|_, r| {
                r.open > 0 || r.last_failure.is_some_and(|t| t.elapsed() < FAILURE_MEMORY)
            });
        }
        if s.total >= self.max_total || s.preauth >= self.max_preauth {
            return None;
        }
        let rec = s.ips.entry(ip).or_default();
        if rec.open >= self.max_per_ip || rec.banned_until.is_some_and(|t| now < t) {
            return None;
        }
        rec.open += 1;
        s.total += 1;
        s.preauth += 1;
        Some(ConnSlot {
            limiter: self.clone(),
            ip,
            preauth: true,
        })
    }
}

impl ConnSlot {
    fn authenticated(&mut self) {
        if let Ok(mut s) = self.limiter.state.lock() {
            if self.preauth {
                s.preauth -= 1;
                self.preauth = false;
            }
            if let Some(r) = s.ips.get_mut(&self.ip) {
                r.failures = 0;
                r.banned_until = None;
            }
        }
    }

    fn failed(&self) {
        if let Ok(mut s) = self.limiter.state.lock() {
            if let Some(r) = s.ips.get_mut(&self.ip) {
                r.failures = r.failures.saturating_add(1);
                let delay = BAN_BASE
                    .saturating_mul(1u32 << (r.failures - 1).min(16))
                    .min(BAN_MAX);
                let now = Instant::now();
                r.banned_until = Some(now + delay);
                r.last_failure = Some(now);
            }
        }
    }
}

impl Drop for ConnSlot {
    fn drop(&mut self) {
        if let Ok(mut s) = self.limiter.state.lock() {
            s.total -= 1;
            if self.preauth {
                s.preauth -= 1;
            }
            if let Some(r) = s.ips.get_mut(&self.ip) {
                r.open -= 1;
            }
        }
    }
}

/// Default UDP port for optional LAN session discovery.
pub const DEFAULT_LAN_DISCOVERY_PORT: u16 = 47_821;

/// Role of the local peer in a P2P session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionRole {
    Host,
    Client,
}

/// Configuration for hosting a new collaborative P2P session.
#[derive(Debug, Clone)]
pub struct HostConfig {
    /// TCP bind address, e.g. `"0.0.0.0:0"` or `"127.0.0.1:0"`.
    pub bind_addr: String,
    /// Optional explicit hostname/IP advertised in the generated `ShareCode`.
    /// When `None`, auto-detects the local LAN IP (or uses the bound address).
    pub advertise_host: Option<String>,
    /// Display name of the host user.
    pub peer_name: String,
    /// RGBA color representing the host's cursor/badge.
    pub peer_color: [u8; 4],
    /// Optional custom room token. When `None`, a random token is generated.
    pub room_token: Option<String>,
    /// Optional human-readable session title embedded in the `ShareCode`.
    pub session_name: Option<String>,
    /// Whether joining guests are allowed to edit (if `false`, guests are read-only).
    pub allow_guests_edit: bool,
    /// Optional UDP LAN discovery broadcaster.
    pub enable_lan_discovery: bool,
    /// UDP port used if `enable_lan_discovery` is `true`.
    pub lan_discovery_port: u16,
    /// Lifetime and reuse rules of the first invite.
    pub invite: InvitePolicy,
    /// When `true`, a joiner gets no document data until the host resolves its `JoinRequest`.
    pub require_approval: bool,
    /// How long a join request may wait for the host before it is dropped.
    pub approval_timeout: Duration,
}

/// Lifetime and reuse rules for an invite code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvitePolicy {
    /// Invite validity; `None` lasts for the whole session.
    pub ttl: Option<Duration>,
    /// Burn the invite on the first successful authenticated join.
    pub single_use: bool,
}

/// Host's answer to a [`JoinRequest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinDecision {
    Allow,
    AllowReadOnly,
    Deny,
}

/// A guest that holds a valid invite and waits for the host's decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinRequest {
    pub device: String,
    pub id: u64,
    pub name: String,
    /// Short authentication string; must equal the one on the guest's screen.
    pub sas: String,
}

/// State of the invite currently accepted by a host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InviteStatus {
    pub remaining: Option<Duration>,
    pub single_use: bool,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            bind_addr: "0.0.0.0:0".to_string(),
            advertise_host: None,
            peer_name: "Host".to_string(),
            peer_color: [0x25, 0x63, 0xeb, 0xff],
            room_token: None,
            session_name: None,
            allow_guests_edit: true,
            enable_lan_discovery: false,
            lan_discovery_port: DEFAULT_LAN_DISCOVERY_PORT,
            invite: InvitePolicy {
                ttl: None,
                single_use: false,
            },
            require_approval: false,
            approval_timeout: Duration::from_secs(120),
        }
    }
}

/// Configuration for joining an existing collaborative P2P session.
#[derive(Debug, Clone)]
pub struct JoinConfig {
    /// Display name of the joining user.
    pub peer_name: String,
    /// RGBA color representing this user's cursor/badge.
    pub peer_color: [u8; 4],
    /// Optional explicit peer ID (defaults to `PeerId::random()`).
    pub peer_id: Option<PeerId>,
    /// Connection & handshake timeout.
    pub connect_timeout: Duration,
    /// Static key for this session; reuse the previous session's key to resume without a new
    /// approval. A fresh key is generated when `None`.
    pub identity: Option<Identity>,
    /// Receives the short authentication string as soon as the channel is up, while the host
    /// still has to approve.
    pub sas_tx: Option<mpsc::Sender<String>>,
    /// How long to wait for the host's decision after the handshake.
    pub approval_timeout: Duration,
}

impl Default for JoinConfig {
    fn default() -> Self {
        Self {
            peer_name: "Guest".to_string(),
            peer_color: [0x16, 0xa3, 0x4a, 0xff],
            peer_id: None,
            connect_timeout: Duration::from_secs(5),
            identity: None,
            sas_tx: None,
            approval_timeout: Duration::from_secs(150),
        }
    }
}

/// Non-blocking events polled every frame by the UI / application layer.
#[derive(Debug, Clone)]
pub enum SessionEvent {
    /// Remote operations were applied to the CRDT state.
    RemoteOpsApplied(Vec<(CollabOp, ApplyOutcome)>),
    /// A full snapshot was merged into the CRDT state (e.g. after anti-entropy sync).
    SnapshotMerged(Vec<CollabOp>),
    /// A new peer joined the session.
    PeerJoined(PeerInfo),
    /// A peer left or disconnected from the session.
    PeerLeft(PeerId),
    /// A peer updated its cursor/tool presence.
    PresenceUpdated(PeerPresence),
    /// This client was kicked by the host.
    Kicked(String),
    /// Connection to the host was lost.
    Disconnected(String),
    /// Non-fatal protocol error message.
    Error(String),
    /// A guest with a valid invite waits for [`P2pSession::resolve_join`] (host only).
    JoinRequested(JoinRequest),
    /// The guest behind this request id left or timed out (host only).
    JoinCancelled(u64),
}

enum TransportHandle {
    Host {
        client_senders: Arc<Mutex<BTreeMap<PeerId, mpsc::Sender<WireMessage>>>>,
        gate: Arc<Mutex<Gate>>,
    },
    Client {
        outbound_tx: mpsc::Sender<WireMessage>,
        stream: TcpStream,
        identity: Identity,
    },
}

/// Active Peer-to-Peer collaborative session (either Host or Client).
///
/// Designed for non-blocking per-frame polling from a UI thread (`try_recv_events`)
/// while all network I/O runs on dedicated background threads.
pub struct P2pSession {
    role: SessionRole,
    local_peer: PeerInfo,
    local_addr: SocketAddr,
    share_code: ShareCode,
    state: Arc<Mutex<CollabDocState>>,
    peers: Arc<Mutex<BTreeMap<PeerId, PeerInfo>>>,
    presences: Arc<Mutex<BTreeMap<PeerId, PeerPresence>>>,
    event_rx: mpsc::Receiver<SessionEvent>,
    running: Arc<AtomicBool>,
    handle: TransportHandle,
}

impl P2pSession {
    /// Starts hosting a new P2P session with the given initial document state.
    ///
    /// Returns the running `P2pSession` and its `ShareCode` to share with collaborators.
    pub fn host(config: HostConfig, initial_state: CollabDocState) -> Result<(Self, ShareCode)> {
        Self::host_with_identity(config, initial_state, HostKeys::generate()?)
    }

    pub fn host_with_identity(
        config: HostConfig,
        initial_state: CollabDocState,
        identity: Identity,
    ) -> Result<(Self, ShareCode)> {
        let listener = TcpListener::bind(&config.bind_addr)?;
        listener.set_nonblocking(true)?;
        let local_addr = listener.local_addr()?;

        let room_token = match config.room_token.filter(|t| !t.trim().is_empty()) {
            Some(t) if !is_strong_room_token(&t) => {
                return Err(CollabError::HandshakeFailed(format!(
                    "room token must be at least {MIN_ROOM_TOKEN_LEN} characters with at least \
                     {MIN_ROOM_TOKEN_DISTINCT} different ones"
                )));
            }
            Some(t) => t,
            None => generate_room_token(),
        };
        let keys = Arc::new(identity);
        let limiter = Limiter::new(
            MAX_CONNECTIONS,
            MAX_PREAUTH_CONNECTIONS,
            MAX_CONNECTIONS_PER_IP,
        );

        let advertise_host = config
            .advertise_host
            .filter(|h| !h.trim().is_empty())
            .unwrap_or_else(|| detect_advertise_host(local_addr));

        let share_code = ShareCode::new(
            advertise_host,
            local_addr.port(),
            room_token.clone(),
            keys.public,
            config.session_name.clone(),
        );
        let gate = Arc::new(Mutex::new(Gate::default()));
        lock(&gate).invite = Some(Invite::new(room_token, config.invite));

        let local_peer = PeerInfo {
            peer_id: initial_state.local_peer(),
            name: config.peer_name.clone(),
            color: config.peer_color,
            read_only: false,
        };

        let state = Arc::new(Mutex::new(initial_state));
        let peers = Arc::new(Mutex::new(BTreeMap::new()));
        let presences = Arc::new(Mutex::new(BTreeMap::new()));
        let client_senders: Arc<Mutex<BTreeMap<PeerId, mpsc::Sender<WireMessage>>>> =
            Arc::new(Mutex::new(BTreeMap::new()));
        let running = Arc::new(AtomicBool::new(true));
        let (event_tx, event_rx) = mpsc::channel();

        // Spawn TCP acceptor thread.
        {
            let gate = Arc::clone(&gate);
            let state = Arc::clone(&state);
            let peers = Arc::clone(&peers);
            let presences = Arc::clone(&presences);
            let client_senders = Arc::clone(&client_senders);
            let running = Arc::clone(&running);
            let host_peer = local_peer.clone();
            let event_tx = event_tx.clone();
            let allow_guests_edit = config.allow_guests_edit;
            let approval = Approval {
                required: config.require_approval,
                timeout: config.approval_timeout,
            };
            let keys = Arc::clone(&keys);

            thread::Builder::new()
                .name("rnote-collab-host-accept".to_string())
                .spawn(move || {
                    while running.load(Ordering::Relaxed) {
                        match listener.accept() {
                            Ok((stream, addr)) => {
                                let Some(slot) = limiter.admit(addr.ip()) else {
                                    continue;
                                };
                                let gate = Arc::clone(&gate);
                                let state = Arc::clone(&state);
                                let peers = Arc::clone(&peers);
                                let presences = Arc::clone(&presences);
                                let client_senders = Arc::clone(&client_senders);
                                let running = Arc::clone(&running);
                                let host_peer = host_peer.clone();
                                let keys = Arc::clone(&keys);
                                let event_tx = event_tx.clone();

                                let _ = thread::Builder::new()
                                    .name("rnote-collab-host-peer".to_string())
                                    .spawn(move || {
                                        handle_host_client(
                                            stream,
                                            slot,
                                            host_peer,
                                            &keys,
                                            allow_guests_edit,
                                            approval,
                                            state,
                                            peers,
                                            presences,
                                            client_senders,
                                            gate,
                                            running,
                                            event_tx,
                                        );
                                    });
                            }
                            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                                thread::sleep(Duration::from_millis(10));
                            }
                            Err(e) => {
                                if running.load(Ordering::Relaxed) {
                                    tracing::warn!("host accept error: {e}");
                                    thread::sleep(Duration::from_millis(25));
                                }
                            }
                        }
                    }
                })?;
        }

        // Optional LAN UDP discovery broadcaster.
        if config.enable_lan_discovery {
            let running = Arc::clone(&running);
            let peers = Arc::clone(&peers);
            let session_id = generate_session_id();
            let session_name = config
                .session_name
                .unwrap_or_else(|| format!("{}'s Document", config.peer_name));
            let host_name = config.peer_name;
            let port = config.lan_discovery_port;

            let _ = thread::Builder::new()
                .name("rnote-collab-lan-beacon".to_string())
                .spawn(move || {
                    while running.load(Ordering::Relaxed) {
                        let peer_count = peers.lock().map(|p| p.len() + 1).unwrap_or(1);
                        let announcement = LanAnnouncement {
                            session_id: session_id.clone(),
                            session_name: session_name.clone(),
                            host_name: host_name.clone(),
                            peer_count,
                            port: local_addr.port(),
                            host: String::new(),
                        };
                        let _ = LanDiscovery::broadcast_once(port, &announcement);
                        for _ in 0..20 {
                            if !running.load(Ordering::Relaxed) {
                                break;
                            }
                            thread::sleep(Duration::from_millis(100));
                        }
                    }
                });
        }

        let session = Self {
            role: SessionRole::Host,
            local_peer,
            local_addr,
            share_code: share_code.clone(),
            state,
            peers,
            presences,
            event_rx,
            running,
            handle: TransportHandle::Host {
                client_senders,
                gate,
            },
        };

        Ok((session, share_code))
    }

    /// Connects to an existing P2P session described by `share_code`.
    ///
    /// Performs the `Hello` -> `Welcome` handshake synchronously (bounded by
    /// `config.connect_timeout`), populates the initial `CollabDocState` from the
    /// host's snapshot, and spawns background reader/writer threads.
    pub fn join(share_code: &ShareCode, config: JoinConfig) -> Result<Self> {
        let addr_str = share_code.socket_addr_string();
        let sock_addr = addr_str
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| CollabError::HandshakeFailed(format!("cannot resolve '{addr_str}'")))?;

        let deadline = Instant::now() + config.connect_timeout;
        let stream = TcpStream::connect_timeout(&sock_addr, config.connect_timeout)?;
        let _ = stream.set_nodelay(true);
        stream.set_write_timeout(Some(config.connect_timeout))?;
        let local_addr = stream.local_addr()?;
        let identity = match config.identity {
            Some(identity) => identity,
            None => Identity::generate()?,
        };
        let transport = connect_handshake(
            &stream,
            &identity,
            &share_code.token,
            &share_code.host_key_bytes()?,
            deadline,
        )?;
        if let Some(tx) = &config.sas_tx {
            let _ = tx.send(transport.sas().to_string());
        }
        let mut hs_writer = transport.writer(stream.try_clone()?);
        let mut hs_reader = transport.reader(stream.try_clone()?);

        let peer_id = config.peer_id.unwrap_or_else(PeerId::random);
        let mut local_peer = PeerInfo {
            peer_id,
            name: config.peer_name,
            color: config.peer_color,
            read_only: false,
        };

        write_frame(
            &mut hs_writer,
            &WireMessage::Hello {
                protocol_version: PROTOCOL_VERSION,
                peer: local_peer.clone(),
            },
        )?;

        let approval_deadline = Instant::now() + config.approval_timeout;
        let first = read_frame_until(&mut hs_reader, approval_deadline).map_err(|e| match e {
            CollabError::Timeout => e,
            _ => CollabError::HandshakeFailed(
                "host refused the connection (invite invalid, expired or used, too many attempts, or session full)"
                    .to_string(),
            ),
        })?;
        let (host_peer, snapshot, initial_peers, read_only) = match first {
            WireMessage::Welcome {
                host_peer,
                snapshot,
                peers,
                read_only,
            } => (host_peer, snapshot, peers, read_only),
            WireMessage::Error { message } => {
                return Err(CollabError::HandshakeFailed(message));
            }
            other => {
                return Err(CollabError::HandshakeFailed(format!(
                    "unexpected handshake response: {other:?}"
                )));
            }
        };

        local_peer.read_only = read_only;

        check_snapshot(&snapshot)
            .map_err(|reason| CollabError::HandshakeFailed(format!("bad snapshot: {reason}")))?;
        let mut doc_state = CollabDocState::new(peer_id);
        doc_state.merge_snapshot(&snapshot);

        let mut peer_map = BTreeMap::new();
        peer_map.insert(host_peer.peer_id, host_peer);
        for p in initial_peers.into_iter().take(MAX_PEERS) {
            if p.peer_id != peer_id {
                peer_map.insert(p.peer_id, p);
            }
        }

        let state = Arc::new(Mutex::new(doc_state));
        let peers = Arc::new(Mutex::new(peer_map));
        let presences = Arc::new(Mutex::new(BTreeMap::new()));
        let running = Arc::new(AtomicBool::new(true));
        let (event_tx, event_rx) = mpsc::channel();
        let (outbound_tx, outbound_rx) = mpsc::channel::<WireMessage>();

        let mut read_stream = hs_reader;
        let mut write_stream = hs_writer;
        let read_shutdown = stream.try_clone()?;
        let write_shutdown = stream.try_clone()?;

        // Client writer thread. Coalesces back-to-back presence frames so stale cursor updates drop.
        {
            let running = Arc::clone(&running);
            thread::Builder::new()
                .name("rnote-collab-client-write".to_string())
                .spawn(move || {
                    while let Ok(mut msg) = outbound_rx.recv() {
                        if !running.load(Ordering::Relaxed) {
                            break;
                        }
                        if matches!(msg, WireMessage::Presence(_)) {
                            let mut pending_other = None;
                            while let Ok(next) = outbound_rx.try_recv() {
                                if matches!(next, WireMessage::Presence(_)) {
                                    msg = next;
                                } else {
                                    pending_other = Some(next);
                                    break;
                                }
                            }
                            if write_frame(&mut write_stream, &msg).is_err() {
                                break;
                            }
                            if let Some(other) = pending_other
                                && write_frame(&mut write_stream, &other).is_err()
                            {
                                break;
                            }
                            continue;
                        }
                        if write_frame(&mut write_stream, &msg).is_err() {
                            break;
                        }
                    }
                    let _ = write_shutdown.shutdown(Shutdown::Both);
                })?;
        }

        // Client reader thread.
        {
            let state = Arc::clone(&state);
            let peers = Arc::clone(&peers);
            let presences = Arc::clone(&presences);
            let running = Arc::clone(&running);
            let outbound_tx = outbound_tx.clone();
            let event_tx = event_tx.clone();

            thread::Builder::new()
                .name("rnote-collab-client-read".to_string())
                .spawn(move || {
                    while running.load(Ordering::Relaxed) {
                        match read_frame(&mut read_stream) {
                            Ok(WireMessage::Ops(ops)) => {
                                let admitted = admit_ops(&mut lock(&state), ops, None);
                                let _ = event_tx.send(SessionEvent::RemoteOpsApplied(admitted.ops));
                                if let Some(violation) = admitted.violation {
                                    if running.swap(false, Ordering::SeqCst) {
                                        let _ = event_tx.send(SessionEvent::Disconnected(format!(
                                            "host sent invalid data: {violation}"
                                        )));
                                    }
                                    break;
                                }
                            }
                            Ok(WireMessage::SyncResponse(snapshot)) => {
                                if let Err(reason) = check_snapshot(&snapshot) {
                                    if running.swap(false, Ordering::SeqCst) {
                                        let _ = event_tx.send(SessionEvent::Disconnected(format!(
                                            "host sent invalid snapshot: {reason}"
                                        )));
                                    }
                                    break;
                                }
                                let delta = lock(&state).merge_snapshot(&snapshot);
                                let _ = event_tx.send(SessionEvent::SnapshotMerged(delta));
                            }
                            Ok(WireMessage::PeerJoined(mut info)) => {
                                clean_peer_info(&mut info);
                                let mut guard = lock(&peers);
                                if guard.len() <= MAX_PEERS || guard.contains_key(&info.peer_id) {
                                    guard.insert(info.peer_id, info.clone());
                                    drop(guard);
                                    let _ = event_tx.send(SessionEvent::PeerJoined(info));
                                }
                            }
                            Ok(WireMessage::PeerLeft { peer_id }) => {
                                lock(&peers).remove(&peer_id);
                                lock(&presences).remove(&peer_id);
                                let _ = event_tx.send(SessionEvent::PeerLeft(peer_id));
                            }
                            Ok(WireMessage::Presence(mut presence)) => {
                                clean_presence(&mut presence);
                                let mut guard = lock(&presences);
                                if guard.len() <= MAX_PEERS || guard.contains_key(&presence.peer_id)
                                {
                                    guard.insert(presence.peer_id, presence.clone());
                                    drop(guard);
                                    let _ = event_tx.send(SessionEvent::PresenceUpdated(presence));
                                }
                            }
                            Ok(WireMessage::Ping { timestamp_ms }) => {
                                let _ = outbound_tx.send(WireMessage::Pong { timestamp_ms });
                            }
                            Ok(WireMessage::Kick { reason }) => {
                                running.store(false, Ordering::SeqCst);
                                let _ = event_tx.send(SessionEvent::Kicked(reason));
                                break;
                            }
                            Ok(WireMessage::Error { message }) => {
                                let _ = event_tx.send(SessionEvent::Error(message));
                            }
                            Ok(_) => {}
                            Err(CollabError::Timeout) => continue,
                            Err(e) => {
                                if running.swap(false, Ordering::SeqCst) {
                                    let _ =
                                        event_tx.send(SessionEvent::Disconnected(e.to_string()));
                                }
                                break;
                            }
                        }
                    }
                    let _ = read_shutdown.shutdown(Shutdown::Both);
                })?;
        }

        Ok(Self {
            role: SessionRole::Client,
            local_peer,
            local_addr,
            share_code: share_code.clone(),
            state,
            peers,
            presences,
            event_rx,
            running,
            handle: TransportHandle::Client {
                outbound_tx,
                stream,
                identity,
            },
        })
    }

    /// This guest's session key; pass it back in `JoinConfig::identity` to resume after a drop.
    pub fn identity(&self) -> Option<&Identity> {
        match &self.handle {
            TransportHandle::Client { identity, .. } => Some(identity),
            TransportHandle::Host { .. } => None,
        }
    }

    pub fn role(&self) -> SessionRole {
        self.role
    }

    pub fn local_peer(&self) -> &PeerInfo {
        &self.local_peer
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn share_code(&self) -> &ShareCode {
        &self.share_code
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    /// Drains all pending `SessionEvent`s without blocking.
    pub fn try_recv_events(&self) -> Vec<SessionEvent> {
        let mut events = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            events.push(ev);
        }
        events
    }

    /// Applies `ops` locally (idempotently) and broadcasts them to peers.
    pub fn send_local_ops(&self, ops: Vec<CollabOp>) -> Result<()> {
        if !self.is_running() {
            return Err(CollabError::SessionStopped);
        }
        if ops.is_empty() {
            return Ok(());
        }

        {
            let mut guard = lock(&self.state);
            for op in &ops {
                guard.apply_op(op);
            }
        }

        for chunk in ops.chunks(MAX_OPS_PER_FRAME) {
            self.send_wire_message(WireMessage::Ops(chunk.to_vec()))?;
        }
        Ok(())
    }

    /// Broadcasts this peer's ephemeral cursor/tool presence.
    pub fn send_presence(&self, presence: PeerPresence) -> Result<()> {
        if !self.is_running() {
            return Err(CollabError::SessionStopped);
        }
        self.send_wire_message(WireMessage::Presence(presence))
    }

    /// Requests an anti-entropy full snapshot sync from the host (client-side).
    pub fn request_sync(&self) -> Result<()> {
        if !self.is_running() {
            return Err(CollabError::SessionStopped);
        }
        let vc = lock(&self.state).vector_clock().clone();
        self.send_wire_message(WireMessage::SyncRequest(vc))
    }

    /// Includes disconnected guests that still have permission to reconnect.
    pub fn approved_devices(&self) -> Result<Vec<(PeerId, String)>> {
        let (_, gate) = self.host_parts()?;
        Ok(lock(gate)
            .approved
            .iter()
            .map(|(key, a)| (a.peer_id, crate::secure::device_code(key)))
            .collect())
    }

    /// Removes active or offline approval and bans this key and peer id for the session.
    /// The address is not banned, so others behind the same NAT are unaffected.
    pub fn kick_peer(&self, peer_id: PeerId, reason: impl Into<String>) -> Result<()> {
        let (client_senders, gate) = self.host_parts()?;
        {
            let mut gate = lock(gate);
            gate.banned_ids.insert(peer_id);
            let keys: Vec<_> = gate
                .approved
                .iter()
                .filter(|(_, a)| a.peer_id == peer_id)
                .map(|(k, _)| *k)
                .collect();
            for key in keys {
                gate.approved.remove(&key);
                gate.banned_keys.insert(key);
            }
            if let Some(tx) = lock(client_senders).remove(&peer_id) {
                let _ = tx.send(WireMessage::Kick {
                    reason: reason.into(),
                });
            }
        }
        Ok(())
    }

    /// Answers a pending [`JoinRequest`] (host-only). `Deny` also bans the guest's key.
    pub fn resolve_join(&self, request_id: u64, decision: JoinDecision) -> Result<()> {
        let (_, gate) = self.host_parts()?;
        if let Some(tx) = lock(gate).pending.remove(&request_id) {
            let _ = tx.send(decision);
        }
        Ok(())
    }

    /// Replaces the active invite with a fresh one under `policy` (host-only).
    pub fn new_invite(&self, policy: InvitePolicy) -> Result<ShareCode> {
        let (_, gate) = self.host_parts()?;
        let token = generate_room_token();
        lock(gate).invite = Some(Invite::new(token.clone(), policy));
        Ok(ShareCode {
            token,
            ..self.share_code.clone()
        })
    }

    /// Invalidates the active invite and denies every waiting joiner (host-only).
    pub fn revoke_invites(&self) -> Result<()> {
        let (_, gate) = self.host_parts()?;
        let mut gate = lock(gate);
        gate.invite = None;
        gate.revocation_epoch = gate.revocation_epoch.wrapping_add(1);
        for (_, tx) in std::mem::take(&mut gate.pending) {
            let _ = tx.send(JoinDecision::Deny);
        }
        Ok(())
    }

    /// The invite a new guest could use right now, if any (host-only).
    pub fn invite_status(&self) -> Option<InviteStatus> {
        let (_, gate) = self.host_parts().ok()?;
        let status = lock(gate).invite.as_ref().and_then(Invite::status);
        status
    }

    fn host_parts(
        &self,
    ) -> Result<(
        &Arc<Mutex<BTreeMap<PeerId, mpsc::Sender<WireMessage>>>>,
        &Arc<Mutex<Gate>>,
    )> {
        match &self.handle {
            TransportHandle::Host {
                client_senders,
                gate,
            } => Ok((client_senders, gate)),
            TransportHandle::Client { .. } => Err(CollabError::HostOnly),
        }
    }

    /// Returns a snapshot list of all currently connected remote peers.
    pub fn connected_peers(&self) -> Vec<PeerInfo> {
        lock(&self.peers).values().cloned().collect()
    }

    /// Returns the latest known presence information for remote peers.
    pub fn peer_presences(&self) -> Vec<PeerPresence> {
        lock(&self.presences).values().cloned().collect()
    }

    /// Returns a cloned snapshot of the current `CollabDocState`.
    pub fn doc_state(&self) -> CollabDocState {
        lock(&self.state).clone()
    }

    /// Executes a closure with exclusive mutable access to the session's `CollabDocState`.
    pub fn with_doc_state<F, R>(&self, f: F) -> R
    where
        F: FnOnce(&mut CollabDocState) -> R,
    {
        f(&mut lock(&self.state))
    }

    /// Gracefully stops the session and closes all network connections.
    pub fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
        match &self.handle {
            TransportHandle::Host { client_senders, .. } => {
                lock(client_senders).clear();
            }
            TransportHandle::Client { stream, .. } => {
                let _ = stream.shutdown(Shutdown::Both);
            }
        }
    }

    fn send_wire_message(&self, msg: WireMessage) -> Result<()> {
        match &self.handle {
            TransportHandle::Host { client_senders, .. } => {
                broadcast_to_clients(client_senders, None, &msg);
                Ok(())
            }
            TransportHandle::Client { outbound_tx, .. } => outbound_tx
                .send(msg)
                .map_err(|_| CollabError::SessionStopped),
        }
    }
}

impl Drop for P2pSession {
    fn drop(&mut self) {
        self.stop();
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_host_client(
    stream: TcpStream,
    mut slot: ConnSlot,
    host_peer: PeerInfo,
    keys: &HostKeys,
    allow_guests_edit: bool,
    approval: Approval,
    state: Arc<Mutex<CollabDocState>>,
    peers: Arc<Mutex<BTreeMap<PeerId, PeerInfo>>>,
    presences: Arc<Mutex<BTreeMap<PeerId, PeerPresence>>>,
    client_senders: Arc<Mutex<BTreeMap<PeerId, mpsc::Sender<WireMessage>>>>,
    gate: Arc<Mutex<Gate>>,
    running: Arc<AtomicBool>,
    event_tx: mpsc::Sender<SessionEvent>,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let deadline = Instant::now() + HANDSHAKE_DEADLINE;
    let Accepted { transport, token } = match accept_handshake(&stream, keys, deadline) {
        Ok(a) => a,
        Err(e) => {
            slot.failed();
            if matches!(e, HostHandshakeError::VersionMismatch) {
                let _ = write_frame(
                    &mut &stream,
                    &WireMessage::Error {
                        message: format!(
                            "protocol version mismatch (host speaks v{PROTOCOL_VERSION}); update Rnote"
                        ),
                    },
                );
            }
            return;
        }
    };
    let (Ok(read_half), Ok(write_half)) = (stream.try_clone(), stream.try_clone()) else {
        return;
    };
    let mut reader = transport.reader(read_half);
    let mut writer = transport.writer(write_half);

    let mut peer_info = match read_frame_until(&mut reader, deadline) {
        Ok(WireMessage::Hello {
            protocol_version,
            peer,
        }) if protocol_version == PROTOCOL_VERSION => peer,
        _ => {
            slot.failed();
            return;
        }
    };
    clean_peer_info(&mut peer_info);
    let peer_id = peer_info.peer_id;
    let key = transport.remote_static();

    // A key approved earlier resumes without an invite or a new approval; anything else needs
    // an invite (burned here) and, if required, the host's decision.
    let epoch;
    let resumed = {
        let mut gate = lock(&gate);
        epoch = gate.revocation_epoch;
        if gate.banned_keys.contains(&key) {
            drop(gate);
            refuse(&mut writer, "banned from this session");
            return;
        }
        match gate.approved.get(&key).map(|a| (a.peer_id, a.read_only)) {
            Some((bound_id, _)) if bound_id != peer_id => {
                drop(gate);
                slot.failed();
                refuse(&mut writer, "peer id not allowed");
                return;
            }
            Some((_, read_only)) => {
                peer_info.read_only |= read_only;
                true
            }
            None if gate.redeem(&token) => false,
            None => {
                drop(gate);
                slot.failed();
                refuse(&mut writer, "invite is invalid, expired or already used");
                return;
            }
        }
    };
    if !allow_guests_edit {
        peer_info.read_only = true;
    }
    if !resumed && approval.required {
        let request = JoinRequest {
            device: crate::secure::device_code(&key),
            id: 0,
            name: peer_info.name.clone(),
            sas: transport.sas().to_string(),
        };
        match await_decision(
            &mut reader,
            &gate,
            &event_tx,
            &running,
            request,
            approval.timeout,
            epoch,
        ) {
            Ok(JoinDecision::Allow) => {}
            Ok(JoinDecision::AllowReadOnly) => peer_info.read_only = true,
            Ok(JoinDecision::Deny) => {
                lock(&gate).banned_keys.insert(key);
                refuse(&mut writer, "the host declined your request");
                return;
            }
            Err(reason) => {
                refuse(&mut writer, reason);
                return;
            }
        }
    }
    slot.authenticated();

    // Admission and registration under one lock so concurrent Hellos cannot share a peer id.
    let (tx, rx) = mpsc::channel::<WireMessage>();
    let generation;
    let admission = {
        let mut gate = lock(&gate);
        let mut p_guard = lock(&peers);
        generation = gate.next();
        if !running.load(Ordering::Acquire) || (!resumed && epoch != gate.revocation_epoch) {
            Err("invitation revoked")
        } else if gate.banned_keys.contains(&key) || gate.banned_ids.contains(&peer_id) {
            Err("banned from this session")
        } else if peer_id == host_peer.peer_id
            || peer_id.as_u64() == 0
            || (!resumed
                && (gate.approved.contains_key(&key)
                    || gate.approved.values().any(|a| a.peer_id == peer_id)))
        {
            Err("peer id not allowed")
        } else if p_guard.len() >= MAX_PEERS && !p_guard.contains_key(&peer_id) {
            Err("session is full")
        } else {
            let list: Vec<PeerInfo> = p_guard
                .values()
                .filter(|p| p.peer_id != peer_id)
                .cloned()
                .collect();
            p_guard.insert(peer_id, peer_info.clone());
            gate.live.insert(peer_id, generation);
            gate.approved.insert(
                key,
                Approved {
                    peer_id,
                    read_only: peer_info.read_only,
                },
            );
            // The old connection of a resuming guest may not have noticed the drop yet.
            if let Some(old) = lock(&client_senders).insert(peer_id, tx.clone()) {
                let _ = old.send(WireMessage::Kick {
                    reason: "replaced by a newer connection".to_string(),
                });
            }
            Ok(list)
        }
    };
    let existing_peers = match admission {
        Ok(list) => list,
        Err(message) => {
            refuse(&mut writer, message);
            return;
        }
    };
    // Subscribe before snapshotting, then send Welcome ahead of queued updates.
    // Do not hold the admission lock while accessing document state.
    let welcome = WireMessage::Welcome {
        host_peer,
        snapshot: lock(&state).export_snapshot(),
        peers: existing_peers,
        read_only: peer_info.read_only,
    };

    let writer_shutdown = stream.try_clone();

    // Spawn per-client writer thread.
    let writer_running = Arc::clone(&running);
    let writer_gate = Arc::clone(&gate);
    let _ = thread::Builder::new()
        .name(format!("rnote-collab-host-writer-{peer_id}"))
        .spawn(move || {
            for msg in std::iter::once(welcome).chain(rx) {
                let is_kick = matches!(msg, WireMessage::Kick { .. });
                if !is_kick {
                    let gate = lock(&writer_gate);
                    if !writer_running.load(Ordering::Acquire)
                        || gate.live.get(&peer_id) != Some(&generation)
                        || gate.banned_keys.contains(&key)
                    {
                        break;
                    }
                }
                if write_frame(&mut writer, &msg).is_err() {
                    break;
                }
                if is_kick || !writer_running.load(Ordering::Relaxed) {
                    break;
                }
            }
            if let Ok(s) = writer_shutdown {
                let _ = s.shutdown(Shutdown::Both);
            }
        });

    broadcast_to_clients(
        &client_senders,
        Some(peer_id),
        &WireMessage::PeerJoined(peer_info.clone()),
    );
    let _ = event_tx.send(SessionEvent::PeerJoined(peer_info.clone()));

    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));

    let mut limiter = RateLimiter::new();
    let mut evicted = false;

    while running.load(Ordering::Relaxed) {
        let msg = match read_frame_limited(&mut reader, GUEST_MAX_FRAME_SIZE) {
            Ok(msg) => msg,
            Err(CollabError::Timeout) => continue,
            Err(_) => break,
        };
        {
            let gate = lock(&gate);
            if gate.live.get(&peer_id) != Some(&generation) || gate.banned_keys.contains(&key) {
                break;
            }
        }
        if evicted {
            continue;
        }
        let (op_count, op_bytes) = match &msg {
            WireMessage::Ops(ops) => (ops.len(), ops.iter().map(op_byte_size).sum()),
            _ => (0, 0),
        };
        if !limiter.allow(op_count, op_bytes) {
            evicted = true;
            let _ = tx.send(WireMessage::Kick {
                reason: "rate limit exceeded".to_string(),
            });
            continue;
        }

        match msg {
            WireMessage::Ops(ops) => {
                if peer_info.read_only {
                    let _ = tx.send(WireMessage::Error {
                        message: "session is read-only".to_string(),
                    });
                    continue;
                }

                let admitted = admit_ops(&mut lock(&state), ops, Some(peer_id));
                if !admitted.ops.is_empty() {
                    let relayed = admitted.ops.iter().map(|(op, _)| op.clone()).collect();
                    broadcast_to_clients(
                        &client_senders,
                        Some(peer_id),
                        &WireMessage::Ops(relayed),
                    );
                    let _ = event_tx.send(SessionEvent::RemoteOpsApplied(admitted.ops));
                }
                if let Some(violation) = admitted.violation {
                    evicted = true;
                    let _ = tx.send(WireMessage::Kick {
                        reason: violation.to_string(),
                    });
                }
            }
            WireMessage::SyncRequest(_remote_clock) => {
                let snap = lock(&state).export_snapshot();
                let _ = tx.send(WireMessage::SyncResponse(snap));
            }
            WireMessage::Presence(mut presence) => {
                presence.peer_id = peer_id;
                clean_presence(&mut presence);
                lock(&presences).insert(peer_id, presence.clone());
                broadcast_to_clients(
                    &client_senders,
                    Some(peer_id),
                    &WireMessage::Presence(presence.clone()),
                );
                let _ = event_tx.send(SessionEvent::PresenceUpdated(presence));
            }
            WireMessage::Ping { timestamp_ms } => {
                let _ = tx.send(WireMessage::Pong { timestamp_ms });
            }
            _ => {}
        }
    }

    let _ = stream.shutdown(Shutdown::Both);
    // A resumed connection replaced this one: its registration is not ours to remove.
    {
        let mut gate = lock(&gate);
        let current = gate.live.get(&peer_id) == Some(&generation);
        if current {
            gate.live.remove(&peer_id);
            cleanup_host_client(peer_id, &peers, &presences, &client_senders, &event_tx);
        }
    }
}

fn refuse(writer: &mut impl std::io::Write, message: &str) {
    let _ = write_frame(
        writer,
        &WireMessage::Error {
            message: message.to_string(),
        },
    );
}

/// Parks an authenticated guest until the host decides; it receives no document data meanwhile.
fn await_decision(
    reader: &mut impl std::io::Read,
    gate: &Mutex<Gate>,
    event_tx: &mpsc::Sender<SessionEvent>,
    running: &AtomicBool,
    mut request: JoinRequest,
    timeout: Duration,
    epoch: u64,
) -> std::result::Result<JoinDecision, &'static str> {
    let (tx, rx) = mpsc::channel();
    request.id = {
        let mut gate = lock(gate);
        if gate.revocation_epoch != epoch {
            return Err("invitation revoked");
        }
        let id = gate.next();
        gate.pending.insert(id, tx);
        id
    };
    let id = request.id;
    let _ = event_tx.send(SessionEvent::JoinRequested(request));

    let give_up = Instant::now() + timeout;
    let outcome = loop {
        if let Ok(decision) = rx.try_recv() {
            break Ok(decision);
        }
        if !running.load(Ordering::Relaxed) || Instant::now() >= give_up {
            break Err("the host did not respond");
        }
        match read_frame_limited(reader, HANDSHAKE_MAX_FRAME_SIZE) {
            Err(CollabError::Timeout) => {}
            _ => break Err("connection closed while waiting for the host"),
        }
    };
    lock(gate).pending.remove(&id);
    if outcome.is_err() {
        let _ = event_tx.send(SessionEvent::JoinCancelled(id));
    }
    outcome
}

fn cleanup_host_client(
    peer_id: PeerId,
    peers: &Arc<Mutex<BTreeMap<PeerId, PeerInfo>>>,
    presences: &Arc<Mutex<BTreeMap<PeerId, PeerPresence>>>,
    client_senders: &Arc<Mutex<BTreeMap<PeerId, mpsc::Sender<WireMessage>>>>,
    event_tx: &mpsc::Sender<SessionEvent>,
) {
    lock(client_senders).remove(&peer_id);
    let was_present = lock(peers).remove(&peer_id).is_some();
    lock(presences).remove(&peer_id);

    if was_present {
        broadcast_to_clients(
            client_senders,
            Some(peer_id),
            &WireMessage::PeerLeft { peer_id },
        );
        let _ = event_tx.send(SessionEvent::PeerLeft(peer_id));
    }
}

fn broadcast_to_clients(
    client_senders: &Arc<Mutex<BTreeMap<PeerId, mpsc::Sender<WireMessage>>>>,
    exclude: Option<PeerId>,
    msg: &WireMessage,
) {
    let senders: Vec<mpsc::Sender<WireMessage>> = lock(client_senders)
        .iter()
        .filter(|&(&id, _)| Some(id) != exclude)
        .map(|(_, tx)| tx.clone())
        .collect();

    for tx in senders {
        let _ = tx.send(msg.clone());
    }
}

/// Locks `m`, recovering the data if another thread panicked while holding it.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Copy)]
struct Approval {
    required: bool,
    timeout: Duration,
}

struct Invite {
    token: Zeroizing<String>,
    expires: Option<Instant>,
    single_use: bool,
    used: bool,
}

impl Invite {
    fn new(token: String, policy: InvitePolicy) -> Self {
        Self {
            token: Zeroizing::new(token),
            expires: policy.ttl.map(|ttl| Instant::now() + ttl),
            single_use: policy.single_use,
            used: false,
        }
    }

    fn status(&self) -> Option<InviteStatus> {
        let now = Instant::now();
        if self.used || self.expires.is_some_and(|t| now >= t) {
            return None;
        }
        Some(InviteStatus {
            remaining: self.expires.map(|t| t - now),
            single_use: self.single_use,
        })
    }
}

struct Approved {
    peer_id: PeerId,
    read_only: bool,
}

/// Everything the host decides about who may be in the session. Keys, not addresses, identify
/// guests: an approved key resumes, a banned key (kicked or denied) is refused for the session.
#[derive(Default)]
struct Gate {
    revocation_epoch: u64,
    invite: Option<Invite>,
    approved: BTreeMap<[u8; 32], Approved>,
    banned_keys: BTreeSet<[u8; 32]>,
    banned_ids: BTreeSet<PeerId>,
    pending: BTreeMap<u64, mpsc::Sender<JoinDecision>>,
    live: BTreeMap<PeerId, u64>,
    counter: u64,
}

impl Gate {
    fn next(&mut self) -> u64 {
        self.counter += 1;
        self.counter
    }

    /// Checks `token` against the active invite and burns a single-use one.
    fn redeem(&mut self, token: &[u8]) -> bool {
        let Some(invite) = self.invite.as_mut() else {
            return false;
        };
        let valid = invite.status().is_some() && constant_time_eq(invite.token.as_bytes(), token);
        if valid && invite.single_use {
            invite.used = true;
        }
        valid
    }
}

/// Reads one frame, riding out idle polls until `deadline`.
fn read_frame_until(reader: &mut impl std::io::Read, deadline: Instant) -> Result<WireMessage> {
    loop {
        match read_frame_limited(reader, HANDSHAKE_MAX_FRAME_SIZE) {
            Err(CollabError::Timeout) if Instant::now() < deadline => {}
            other => return other,
        }
    }
}

const TOKEN_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// Sample uniformly from the 32-symbol alphabet (five bits per character).
fn random_symbols(len: usize) -> String {
    let mut rng = rand::rng();
    (0..len)
        .map(|_| TOKEN_ALPHABET[rng.random_range(0..TOKEN_ALPHABET.len())] as char)
        .collect()
}

fn generate_room_token() -> String {
    random_symbols(26)
}

fn generate_session_id() -> String {
    random_symbols(8)
}

fn detect_advertise_host(bound: SocketAddr) -> String {
    if !bound.ip().is_unspecified() {
        return bound.ip().to_string();
    }
    // Attempt to discover preferred outbound LAN IPv4 address without sending packets.
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                if !addr.ip().is_unspecified() {
                    return addr.ip().to_string();
                }
            }
        }
    }
    "127.0.0.1".to_string()
}

/// Announcement broadcast over UDP for optional local-network session discovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
///
/// Carries no secret: joining still requires the share code. `host` is not on the wire; the
/// listener fills it from the packet's source address.
pub struct LanAnnouncement {
    pub session_id: String,
    pub session_name: String,
    pub host_name: String,
    pub peer_count: usize,
    pub port: u16,
    #[serde(skip)]
    pub host: String,
}

/// Simple UDP broadcast discovery helper for finding active Rnote sessions on a LAN.
pub struct LanDiscovery;

impl LanDiscovery {
    /// Sends a single UDP broadcast announcement packet to `255.255.255.255:<port>`.
    pub fn broadcast_once(port: u16, announcement: &LanAnnouncement) -> Result<()> {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        socket.set_broadcast(true)?;
        let payload = serde_json::to_vec(announcement)?;
        let _ = socket.send_to(&payload, format!("255.255.255.255:{port}"));
        Ok(())
    }

    /// Listens on `0.0.0.0:<port>` for up to `timeout` and returns all unique
    /// `LanAnnouncement`s received.
    pub fn listen(port: u16, timeout: Duration) -> Result<Vec<LanAnnouncement>> {
        let socket = UdpSocket::bind(format!("0.0.0.0:{port}"))?;
        socket.set_read_timeout(Some(Duration::from_millis(50)))?;

        let deadline = std::time::Instant::now() + timeout;
        let mut buf = [0u8; 4096];
        let mut found: BTreeMap<String, LanAnnouncement> = BTreeMap::new();

        while std::time::Instant::now() < deadline {
            match socket.recv_from(&mut buf) {
                Ok((n, src)) => {
                    if let Ok(mut ann) = serde_json::from_slice::<LanAnnouncement>(&buf[..n]) {
                        ann.host = src.ip().to_string();
                        ann.session_id = ann.session_id.chars().take(32).collect();
                        ann.session_name = ann.session_name.chars().take(64).collect();
                        ann.host_name = ann.host_name.chars().take(64).collect();
                        if found.len() < 64 {
                            found.insert(format!("{}/{}", ann.host, ann.session_id), ann);
                        }
                    }
                }
                Err(e)
                    if e.kind() == ErrorKind::WouldBlock
                        || e.kind() == ErrorKind::TimedOut
                        || e.kind() == ErrorKind::Interrupted =>
                {
                    continue;
                }
                Err(e) => return Err(CollabError::Io(e)),
            }
        }

        Ok(found.into_values().collect())
    }
}

#[cfg(test)]
mod limiter_tests {
    use super::*;

    const IP: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

    #[test]
    fn total_and_preauth_caps_are_enforced_and_released() {
        let limiter = Limiter::new(3, 2, 8);
        let a = limiter.admit(IP).unwrap();
        let mut b = limiter.admit(IP).unwrap();
        assert!(limiter.admit(IP).is_none(), "pre-auth cap");
        b.authenticated();
        let c = limiter.admit(IP).unwrap();
        assert!(limiter.admit(IP).is_none(), "total cap");
        drop((a, b, c));
        assert!(limiter.admit(IP).is_some());
    }

    #[test]
    fn per_ip_cap_is_independent_of_other_ips() {
        let limiter = Limiter::new(16, 16, 1);
        let _held = limiter.admit(IP).unwrap();
        assert!(limiter.admit(IP).is_none());
        assert!(limiter.admit("10.0.0.2".parse().unwrap()).is_some());
    }

    #[test]
    fn failures_ban_the_ip_with_growing_delay() {
        let limiter = Limiter::new(16, 16, 16);
        limiter.admit(IP).unwrap().failed();
        assert!(limiter.admit(IP).is_none(), "banned right after a failure");
        let first = limiter.state.lock().unwrap().ips[&IP].banned_until.unwrap();
        limiter
            .state
            .lock()
            .unwrap()
            .ips
            .get_mut(&IP)
            .unwrap()
            .banned_until = None;
        limiter.admit(IP).unwrap().failed();
        let second = limiter.state.lock().unwrap().ips[&IP].banned_until.unwrap();
        assert!(second > first + BAN_BASE / 2);
    }
}
