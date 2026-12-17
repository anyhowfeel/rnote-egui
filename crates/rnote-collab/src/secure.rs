//! Encrypted, mutually authenticated channel for P2P sessions.
//!
//! Design choice: `Noise_XX_25519_ChaChaPoly_BLAKE2s` via the `snow` crate. Noise gives
//! forward-secret AEAD records with implicit counter nonces (tamper, reorder, drop and replay all
//! fail decryption) and needs no certificates, ASN.1 or X.509 parsing, so it pulls far fewer
//! dependencies than rustls and fits a LAN with no CA. The host generates a fresh static X25519 key
//! per session and puts its public key in the [`ShareCode`](crate::ShareCode); the guest aborts
//! unless the key revealed in the handshake equals it, so a MITM cannot impersonate the host. Every
//! guest also has a static key that the host sees authenticated, so the host can recognise,
//! resume and ban a guest by key. The invite token rides in the encrypted third handshake message,
//! only after the guest verified the host key; the host decides what the token is worth.
//!
//! Both ends derive the same short authentication string from the handshake hash; people compare
//! it out of band. Each direction is rekeyed every [`REKEY_RECORDS`] records or 8 MiB.
//!
//! Records on the wire are `[u32 BE length][ciphertext]`; [`SecureReader`] and [`SecureWriter`]
//! expose the decrypted stream as `Read`/`Write` so the existing frame codec runs on top unchanged.

use crate::protocol::{CollabError, PROTOCOL_VERSION, Result};
use blake2::{Blake2s256, Digest};
use snow::{Builder, HandshakeState, TransportState};
use std::io::{self, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

const NOISE_PARAMS: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
const MAGIC: &[u8; 6] = b"RNOTE\x03";
/// Records after which each direction's cipher key is rotated.
pub const REKEY_RECORDS: u64 = 1024;
const REKEY_BYTES: u64 = 8 * 1024 * 1024;
const MAX_RECORD: usize = 65_535;
const MAX_PLAINTEXT: usize = MAX_RECORD - 16;
/// Largest record accepted while the peer is still unauthenticated.
pub const HANDSHAKE_MAX_RECORD: usize = 1024;
/// Total time allowed for the Noise handshake and the first encrypted frame.
pub const HANDSHAKE_DEADLINE: Duration = Duration::from_secs(5);
const STALL: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(100);

/// Static X25519 identity for one session; the private half is wiped on drop.
#[derive(Clone)]
pub struct Identity {
    private: Zeroizing<Vec<u8>>,
    pub public: [u8; 32],
}

/// The host's identity; pinned by guests through the share code.
pub type HostKeys = Identity;

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("public", &self.public)
            .finish_non_exhaustive()
    }
}

impl Identity {
    /// Keep a saved device's peer ID stable across restarts for the same host.
    /// Authorization always uses the complete authenticated key.
    pub fn peer_id_for(&self, host: &[u8; 32]) -> crate::PeerId {
        let hash = Blake2s256::new_with_prefix(b"rnote-collab peer id v1")
            .chain_update(self.public)
            .chain_update(host)
            .finalize();
        crate::PeerId(u64::from_be_bytes(hash[..8].try_into().unwrap()).max(1))
    }

    /// Restore a device identity from a protected credential store.
    pub fn restore(private: Zeroizing<Vec<u8>>) -> Result<Self> {
        let bytes: &[u8; 32] = private
            .as_slice()
            .try_into()
            .map_err(|_| CollabError::HandshakeFailed("invalid device key".into()))?;
        if bytes.iter().all(|b| *b == 0) {
            return Err(CollabError::HandshakeFailed("empty device key".into()));
        }
        let public =
            curve25519_dalek::montgomery::MontgomeryPoint::mul_base_clamped(*bytes).to_bytes();
        Ok(Self { private, public })
    }

    pub fn secret_for_storage(&self) -> &[u8] {
        &self.private
    }

    pub fn generate() -> Result<Self> {
        let kp = Builder::new(NOISE_PARAMS.parse()?).generate_keypair()?;
        let public = <[u8; 32]>::try_from(kp.public.as_slice())
            .map_err(|_| CollabError::HandshakeFailed("bad public key length".to_string()))?;
        Ok(Self {
            private: Zeroizing::new(kp.private),
            public,
        })
    }
}

/// Full public key in the same canonical representation used by invites.
pub fn device_code(public: &[u8; 32]) -> String {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    URL_SAFE_NO_PAD.encode(public)
}

fn builder<'a>(private: &'a [u8], prologue: &'a [u8]) -> Result<Builder<'a>> {
    Ok(Builder::new(NOISE_PARAMS.parse()?)
        .prologue(prologue)?
        .local_private_key(private)?)
}

/// Six digits both ends derive from the handshake hash, e.g. `482 913`.
fn sas_from_hash(hash: &[u8]) -> String {
    let d = Blake2s256::new_with_prefix(b"rnote-collab sas v1")
        .chain_update(hash)
        .finalize();
    let n = u32::from_be_bytes([d[0], d[1], d[2], d[3]]) % 1_000_000;
    format!("{:03} {:03}", n / 1000, n % 1000)
}

fn prologue() -> Vec<u8> {
    format!("rnote-collab/{PROTOCOL_VERSION}").into_bytes()
}

fn hello_payload() -> Vec<u8> {
    let mut p = MAGIC.to_vec();
    p.extend_from_slice(&PROTOCOL_VERSION.to_be_bytes());
    p
}

fn io_err(msg: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, msg)
}

fn is_idle(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
}

/// Resumable record parser: survives read timeouts at any byte without losing framing.
struct RecordReader<R> {
    inner: R,
    buf: Vec<u8>,
    last_progress: Instant,
}

impl<R: Read> RecordReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            buf: Vec::new(),
            last_progress: Instant::now(),
        }
    }

    fn next_record(&mut self, max: usize) -> io::Result<Vec<u8>> {
        loop {
            let need = if self.buf.len() < 4 {
                4
            } else {
                let len = u32::from_be_bytes(self.buf[..4].try_into().unwrap()) as usize;
                if len == 0 || len > max {
                    return Err(io_err("record length out of range"));
                }
                if self.buf.len() >= 4 + len {
                    let rec = self.buf[4..4 + len].to_vec();
                    self.buf.drain(..4 + len);
                    return Ok(rec);
                }
                4 + len
            };
            let mut chunk = [0u8; 4096];
            let want = (need - self.buf.len()).min(chunk.len());
            match self.inner.read(&mut chunk[..want]) {
                Ok(0) => return Err(io::Error::from(ErrorKind::UnexpectedEof)),
                Ok(n) => {
                    self.buf.extend_from_slice(&chunk[..n]);
                    self.last_progress = Instant::now();
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if is_idle(&e) => {
                    if !self.buf.is_empty() && self.last_progress.elapsed() > STALL {
                        return Err(io::Error::new(
                            ErrorKind::ConnectionAborted,
                            "record stalled",
                        ));
                    }
                    return Err(e);
                }
                Err(e) => return Err(e),
            }
        }
    }
}

fn write_record(w: &mut impl Write, data: &[u8]) -> io::Result<()> {
    w.write_all(&(data.len() as u32).to_be_bytes())?;
    w.write_all(data)?;
    w.flush()
}

fn read_handshake_record(
    reader: &mut RecordReader<&TcpStream>,
    deadline: Instant,
) -> Result<Vec<u8>> {
    loop {
        match reader.next_record(HANDSHAKE_MAX_RECORD) {
            Ok(r) => return Ok(r),
            Err(e) if is_idle(&e) => {
                if Instant::now() >= deadline {
                    return Err(CollabError::Timeout);
                }
            }
            Err(e) => return Err(CollabError::Io(e)),
        }
    }
}

fn handshake_step(
    hs: &mut HandshakeState,
    reader: &mut RecordReader<&TcpStream>,
    deadline: Instant,
) -> Result<Vec<u8>> {
    let rec = read_handshake_record(reader, deadline)?;
    let mut payload = vec![0u8; rec.len()];
    let n = hs.read_message(&rec, &mut payload)?;
    payload.truncate(n);
    Ok(payload)
}

/// Cipher state plus the per-direction counters that schedule rekeying. Both ends count the same
/// plaintext lengths in the same order, so they rotate keys at the same record.
struct Channel {
    state: TransportState,
    sent: (u64, u64),
    received: (u64, u64),
}

fn due(counter: &mut (u64, u64), len: usize) -> bool {
    counter.0 += 1;
    counter.1 += len as u64;
    let due = counter.0 >= REKEY_RECORDS || counter.1 >= REKEY_BYTES;
    if due {
        *counter = (0, 0);
    }
    due
}

impl Channel {
    fn seal(&mut self, plain: &[u8], out: &mut [u8]) -> std::result::Result<usize, snow::Error> {
        let n = self.state.write_message(plain, out)?;
        if due(&mut self.sent, plain.len()) {
            self.state.rekey_outgoing();
        }
        Ok(n)
    }

    fn open(&mut self, record: &[u8], out: &mut [u8]) -> std::result::Result<usize, snow::Error> {
        let n = self.state.read_message(record, out)?;
        if due(&mut self.received, n) {
            self.state.rekey_incoming();
        }
        Ok(n)
    }
}

/// Established encrypted session keys shared by one reader and one writer.
#[derive(Clone)]
pub struct Transport {
    channel: Arc<Mutex<Channel>>,
    sas: String,
    remote_static: [u8; 32],
}

impl Transport {
    fn establish(hs: HandshakeState) -> Result<Self> {
        let sas = sas_from_hash(hs.get_handshake_hash());
        let remote_static = hs
            .get_remote_static()
            .and_then(|k| <[u8; 32]>::try_from(k).ok())
            .ok_or_else(|| CollabError::HandshakeFailed("peer sent no static key".to_string()))?;
        Ok(Self {
            channel: Arc::new(Mutex::new(Channel {
                state: hs.into_transport_mode()?,
                sent: (0, 0),
                received: (0, 0),
            })),
            sas,
            remote_static,
        })
    }

    /// Short authentication string: equal on both ends unless someone sits in between.
    pub fn sas(&self) -> &str {
        &self.sas
    }

    /// The peer's authenticated static public key.
    pub fn remote_static(&self) -> [u8; 32] {
        self.remote_static
    }

    pub fn reader<R: Read>(&self, stream: R) -> SecureReader<R> {
        SecureReader {
            records: RecordReader::new(stream),
            transport: self.clone(),
            plain: Vec::new(),
            pos: 0,
        }
    }

    pub fn writer<W: Write>(&self, stream: W) -> SecureWriter<W> {
        SecureWriter {
            inner: stream,
            transport: self.clone(),
            buf: Vec::new(),
        }
    }
}

/// Why a host handshake failed; `VersionMismatch` is answered with a readable legacy error frame.
pub enum HostHandshakeError {
    VersionMismatch,
    Failed(CollabError),
}

impl From<CollabError> for HostHandshakeError {
    fn from(e: CollabError) -> Self {
        Self::Failed(e)
    }
}

impl From<snow::Error> for HostHandshakeError {
    fn from(e: snow::Error) -> Self {
        Self::Failed(e.into())
    }
}

/// A completed responder handshake: the channel, the guest's authenticated key and the invite
/// token it presented (empty when it presented none).
pub struct Accepted {
    pub transport: Transport,
    pub token: Zeroizing<Vec<u8>>,
}

/// Responder side: proves host identity and learns the guest's static key and presented token.
pub fn accept_handshake(
    stream: &TcpStream,
    keys: &HostKeys,
    deadline: Instant,
) -> std::result::Result<Accepted, HostHandshakeError> {
    stream
        .set_read_timeout(Some(POLL))
        .map_err(CollabError::Io)?;
    let pro = prologue();
    let mut hs = builder(&keys.private, &pro)?.build_responder()?;
    let mut reader = RecordReader::new(stream);

    // An undecryptable first record is an old or foreign client: answer it with a readable error.
    match handshake_step(&mut hs, &mut reader, deadline) {
        Ok(p) if p == hello_payload() => {}
        Ok(_) | Err(CollabError::Crypto(_)) => return Err(HostHandshakeError::VersionMismatch),
        Err(e) => return Err(e.into()),
    }
    let mut out = [0u8; HANDSHAKE_MAX_RECORD];
    let n = hs.write_message(&[], &mut out)?;
    write_record(&mut &*stream, &out[..n]).map_err(CollabError::Io)?;
    let token = Zeroizing::new(handshake_step(&mut hs, &mut reader, deadline)?);
    Ok(Accepted {
        transport: Transport::establish(hs)?,
        token,
    })
}

/// Initiator side: aborts before sending `token` unless the host key matches
/// `expected_host_key`.
pub fn connect_handshake(
    stream: &TcpStream,
    identity: &Identity,
    token: &str,
    expected_host_key: &[u8; 32],
    deadline: Instant,
) -> Result<Transport> {
    stream.set_read_timeout(Some(POLL))?;
    let pro = prologue();
    let mut hs = builder(&identity.private, &pro)?.build_initiator()?;
    let mut reader = RecordReader::new(stream);

    let mut out = [0u8; HANDSHAKE_MAX_RECORD];
    let n = hs.write_message(&hello_payload(), &mut out)?;
    write_record(&mut &*stream, &out[..n])?;

    handshake_step(&mut hs, &mut reader, deadline).map_err(|e| match e {
        CollabError::Io(_) | CollabError::Crypto(_) => CollabError::HandshakeFailed(
            "host closed or garbled the handshake (incompatible protocol version, or not an Rnote host)"
                .to_string(),
        ),
        other => other,
    })?;
    let remote = hs.get_remote_static().unwrap_or_default();
    if !constant_time_eq(remote, expected_host_key) {
        return Err(CollabError::HandshakeFailed(
            "host identity does not match the share code (possible man-in-the-middle)".to_string(),
        ));
    }
    let n = hs.write_message(token.as_bytes(), &mut out)?;
    write_record(&mut &*stream, &out[..n])?;
    Transport::establish(hs)
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

/// Decrypting `Read` adapter. Idle timeouts surface as `WouldBlock`/`TimedOut` only between
/// records or mid-record with state retained, so the frame codec's timeout handling keeps working.
pub struct SecureReader<R> {
    records: RecordReader<R>,
    transport: Transport,
    plain: Vec<u8>,
    pos: usize,
}

impl<R: Read> Read for SecureReader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos == self.plain.len() {
            let rec = self.records.next_record(MAX_RECORD)?;
            let mut plain = vec![0u8; rec.len()];
            let n = self
                .transport
                .channel
                .lock()
                .map_err(|_| io_err("transport poisoned"))?
                .open(&rec, &mut plain)
                .map_err(|_| io_err("record authentication failed"))?;
            plain.truncate(n);
            self.plain = plain;
            self.pos = 0;
        }
        let n = out.len().min(self.plain.len() - self.pos);
        out[..n].copy_from_slice(&self.plain[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// Encrypting `Write` adapter: buffers until `flush`, then emits one record per 64 KiB chunk.
pub struct SecureWriter<W> {
    inner: W,
    transport: Transport,
    buf: Vec<u8>,
}

impl<W: Write> Write for SecureWriter<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut wire = Vec::with_capacity(self.buf.len() + 64);
        {
            let mut t = self
                .transport
                .channel
                .lock()
                .map_err(|_| io_err("transport poisoned"))?;
            let mut out = vec![0u8; MAX_RECORD];
            for chunk in self.buf.chunks(MAX_PLAINTEXT) {
                let n = t
                    .seal(chunk, &mut out)
                    .map_err(|_| io_err("encryption failed"))?;
                wire.extend_from_slice(&(n as u32).to_be_bytes());
                wire.extend_from_slice(&out[..n]);
            }
        }
        self.buf.clear();
        self.inner.write_all(&wire)?;
        self.inner.flush()
    }
}
