use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

/// Globally unique 64-bit identifier for a collaborating peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PeerId(pub u64);

impl PeerId {
    /// Generates a random non-zero 64-bit peer identifier.
    pub fn random() -> Self {
        loop {
            let id: u64 = rand::random();
            if id != 0 {
                return Self(id);
            }
        }
    }

    /// Returns the raw numeric identifier.
    pub fn as_u64(self) -> u64 {
        self.0
    }
}

impl fmt::Display for PeerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:016x}", self.0)
    }
}

/// Returns the current wall-clock time in milliseconds since UNIX_EPOCH.
pub fn current_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Hybrid Logical Clock timestamp with strict total ordering across all peers.
///
/// Field order `(time_ms, counter, peer_id)` guarantees a deterministic total order:
/// physical time takes precedence, logical counter breaks same-millisecond ties,
/// and `peer_id` breaks concurrent ties identically on every peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Hlc {
    pub time_ms: u64,
    pub counter: u32,
    pub peer_id: PeerId,
}

impl Hlc {
    /// Creates a new HLC timestamp.
    pub const fn new(time_ms: u64, counter: u32, peer_id: PeerId) -> Self {
        Self {
            time_ms,
            counter,
            peer_id,
        }
    }

    /// Returns a compact, strictly monotonic per-peer 64-bit stamp packing
    /// 48 bits of millisecond timestamp and 16 bits of logical counter.
    ///
    /// Used by `VectorClock` to track the latest observed causal stamp per peer.
    pub const fn compact_stamp(&self) -> u64 {
        let time_part = self.time_ms & 0x0000_FFFF_FFFF_FFFF;
        let counter_part = (self.counter as u64) & 0xFFFF;
        (time_part << 16) | counter_part
    }
}

impl fmt::Display for Hlc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}@{}", self.time_ms, self.counter, self.peer_id)
    }
}

/// Per-peer Hybrid Logical Clock generator guaranteeing monotonicity and
/// causal consistency across local and remote events.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HlcClock {
    peer_id: PeerId,
    last_time_ms: u64,
    last_counter: u32,
}

impl HlcClock {
    /// Creates a new clock for the given peer.
    pub fn new(peer_id: PeerId) -> Self {
        Self {
            peer_id,
            last_time_ms: 0,
            last_counter: 0,
        }
    }

    /// Returns this clock's peer ID.
    pub fn peer_id(&self) -> PeerId {
        self.peer_id
    }

    /// Returns the last generated or observed HLC state.
    pub fn last(&self) -> Hlc {
        Hlc {
            time_ms: self.last_time_ms,
            counter: self.last_counter,
            peer_id: self.peer_id,
        }
    }

    /// Advances the clock for a local event using the system wall clock.
    pub fn tick_local(&mut self) -> Hlc {
        self.tick_local_at(current_time_ms())
    }

    /// Advances the clock for a local event using an explicit physical timestamp.
    ///
    /// Guarantees the returned `Hlc` is strictly greater than any previously
    /// generated or observed `Hlc` on this clock.
    pub fn tick_local_at(&mut self, now_ms: u64) -> Hlc {
        if now_ms > self.last_time_ms {
            self.last_time_ms = now_ms;
            self.last_counter = 0;
        } else {
            self.last_counter = self.last_counter.saturating_add(1);
            if self.last_counter == u32::MAX {
                self.last_time_ms = self.last_time_ms.saturating_add(1);
                self.last_counter = 0;
            }
        }
        Hlc {
            time_ms: self.last_time_ms,
            counter: self.last_counter,
            peer_id: self.peer_id,
        }
    }

    /// Observes a remote `Hlc` using the system wall clock, advancing local
    /// clock state so subsequent local ticks causally follow `remote`.
    pub fn observe_remote(&mut self, remote: &Hlc) -> Hlc {
        self.observe_remote_at(remote, current_time_ms())
    }

    /// Observes a remote `Hlc` using an explicit physical timestamp.
    pub fn observe_remote_at(&mut self, remote: &Hlc, now_ms: u64) -> Hlc {
        let max_time = now_ms.max(self.last_time_ms).max(remote.time_ms);

        if max_time == self.last_time_ms && max_time == remote.time_ms {
            self.last_counter = self.last_counter.max(remote.counter).saturating_add(1);
        } else if max_time == self.last_time_ms {
            self.last_counter = self.last_counter.saturating_add(1);
        } else if max_time == remote.time_ms {
            self.last_time_ms = max_time;
            self.last_counter = remote.counter.saturating_add(1);
        } else {
            self.last_time_ms = max_time;
            self.last_counter = 0;
        }

        if self.last_counter == u32::MAX {
            self.last_time_ms = self.last_time_ms.saturating_add(1);
            self.last_counter = 0;
        }

        Hlc {
            time_ms: self.last_time_ms,
            counter: self.last_counter,
            peer_id: self.peer_id,
        }
    }
}

/// Vector clock tracking the highest observed sequence / stamp per peer.
///
/// Used for anti-entropy synchronization and detecting missing ranges.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VectorClock(pub BTreeMap<PeerId, u64>);

impl VectorClock {
    /// Creates an empty vector clock.
    pub fn new() -> Self {
        Self(BTreeMap::new())
    }

    /// Returns the recorded value for `peer`, or `0` if unseen.
    pub fn get(&self, peer: PeerId) -> u64 {
        self.0.get(&peer).copied().unwrap_or(0)
    }

    /// Increments the entry for `peer` by 1 and returns the new value.
    pub fn increment(&mut self, peer: PeerId) -> u64 {
        let entry = self.0.entry(peer).or_insert(0);
        *entry = entry.saturating_add(1);
        *entry
    }

    /// Records an observed value for `peer`, keeping the maximum.
    pub fn observe(&mut self, peer: PeerId, seq: u64) {
        let entry = self.0.entry(peer).or_insert(0);
        if seq > *entry {
            *entry = seq;
        }
    }

    /// Pointwise-maximum merge with another vector clock (commutative, associative, idempotent).
    pub fn merge(&mut self, other: &VectorClock) {
        for (&peer, &seq) in &other.0 {
            self.observe(peer, seq);
        }
    }

    /// Returns `true` if every entry in `other` is `<=` the corresponding entry in `self`.
    pub fn dominates(&self, other: &VectorClock) -> bool {
        other
            .0
            .iter()
            .all(|(&peer, &other_seq)| self.get(peer) >= other_seq)
    }

    /// Computes `(peer, missing_start, local_end)` ranges for every peer where
    /// `self` has entries strictly ahead of `remote`.
    pub fn missing_from(&self, remote: &VectorClock) -> Vec<(PeerId, u64, u64)> {
        let mut ranges = Vec::new();
        for (&peer, &local_seq) in &self.0 {
            let remote_seq = remote.get(peer);
            if local_seq > remote_seq {
                ranges.push((peer, remote_seq.saturating_add(1), local_seq));
            }
        }
        ranges
    }

    /// Returns an iterator over `(PeerId, u64)` entries.
    pub fn iter(&self) -> impl Iterator<Item = (PeerId, u64)> + '_ {
        self.0.iter().map(|(&k, &v)| (k, v))
    }

    /// Returns `true` if no peers have been recorded.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
