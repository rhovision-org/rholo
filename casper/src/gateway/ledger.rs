//! The gateway's durable coordinator record (Law 29).
//!
//! A coordinator's state and votes are **node-local, not consensus state**: no other validator runs
//! a coordinator, so writing them into the content-addressed RSpace trie would make a shard's state
//! hash depend on one node's off-chain coordination and diverge consensus. They therefore live in
//! their own node-local store ([`crate::storage`]'s `gateway-txn` database), while keeping the
//! `PREFIX_TXN_COORD` namespace byte and the canonical-encoding discipline of the consensus-side
//! `rholang::native_state` ledger — Law 29 asks for the record to be *durable*, not *consensus*.
//!
//! The record mirrors the Lean `CoordRecord` (`spec/Rchain/CrossShard.lean`): the legs as an ordered
//! list and one vote per leg, so `commit_record_deterministic`'s biconditional
//! (`state = committed ↔ every vote is ready`) holds verbatim for a stored record.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rchain_block_storage::dag::codecs::Blake2b256HashCodec;
use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;
use rchain_crypto::public_key::PublicKey;
use rchain_shared::refined::{NonNegI64, ShardId};
use rchain_shared::store_manager::KeyValueStoreManager;
use rchain_shared::typed_store::{BytesCodec, KeyValueTypedStore};

use crate::storage::GATEWAY_TXN_DB;

/// The namespace byte prefixed to the original coordinator record (version 1: no completion state).
pub const PREFIX_TXN_COORD: u8 = 0x01;

/// **The version-2 coordinator record.** It adds the legs a prepare was *attempted* on and the
/// phase-two outcome per leg. A version-1 record decodes with both maps empty, which is the correct
/// reading: it was written before completion was tracked, and its terminal decision is treated as
/// complete only once recovery confirms it.
pub const PREFIX_TXN_COORD_V2: u8 = 0x02;

/// **The version-3 coordinator record.** It adds the generalized invoke leg: a per-leg kind byte,
/// then either the escrow `(amount, to)` fields or the invoke `(target, resource, expectedVersion,
/// delta, caller, callerSig)` fields. Version-1 and version-2 records decode every leg as escrow,
/// the only kind those formats can express. The node-local record is not consensus state.
pub const PREFIX_TXN_COORD_V3: u8 = 0x03;

/// A coordinator A public key is 65 uncompressed secp256k1 bytes.
const PUBLIC_KEY_LEN: usize = 65;

/// The coordinator's transaction state (the Lean `TxnState`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoordState {
    /// The legs are recorded; no vote has been counted yet.
    Proposed,
    /// At least one vote is recorded, but not one per leg (phase one in flight).
    Prepared,
    /// The commit point: every leg has a vote and every vote is `Ready`.
    Committed,
    /// A leg voted `Abort` (an explicit abort, an error, or a timeout recorded as an abort).
    Aborted,
}

impl CoordState {
    fn discriminant(self) -> u8 {
        match self {
            CoordState::Proposed => 0,
            CoordState::Prepared => 1,
            CoordState::Committed => 2,
            CoordState::Aborted => 3,
        }
    }

    fn from_discriminant(b: u8) -> Option<Self> {
        match b {
            0 => Some(CoordState::Proposed),
            1 => Some(CoordState::Prepared),
            2 => Some(CoordState::Committed),
            3 => Some(CoordState::Aborted),
            _ => None,
        }
    }

    /// The `camelCase` name used by the HTTP surface.
    pub fn as_str(self) -> &'static str {
        match self {
            CoordState::Proposed => "proposed",
            CoordState::Prepared => "prepared",
            CoordState::Committed => "committed",
            CoordState::Aborted => "aborted",
        }
    }

    /// Whether the transaction has reached a terminal state — the recovery loop leaves these alone.
    pub fn is_terminal(self) -> bool {
        matches!(self, CoordState::Committed | CoordState::Aborted)
    }
}

/// A participant's phase-one vote (the Lean `Vote`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vote {
    Ready,
    Abort,
}

impl Vote {
    fn discriminant(self) -> u8 {
        match self {
            Vote::Ready => 0,
            Vote::Abort => 1,
        }
    }

    fn from_discriminant(b: u8) -> Option<Self> {
        match b {
            0 => Some(Vote::Ready),
            1 => Some(Vote::Abort),
            _ => None,
        }
    }

    /// The `camelCase` name used by the HTTP surface.
    pub fn as_str(self) -> &'static str {
        match self {
            Vote::Ready => "ready",
            Vote::Abort => "abort",
        }
    }
}

/// One leg of a transaction, as recorded by the coordinator.
///
/// Two kinds share the record: the original REV escrow leg and the generalized **invoke** leg,
/// which calls a participant contract's `prepare`/`commit`/`abort` arms. The invoke leg carries an
/// immutable intent (`target`, `resource`, `expectedVersion`, `delta`), the caller's public key and
/// the caller's signature over the intent digest. The coordinator's ledger is node-local; this is
/// not consensus state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LegRecord {
    Escrow {
        shard_id: ShardId,
        amount: NonNegI64,
        to: String,
    },
    Invoke {
        shard_id: ShardId,
        /// Registry URI of the participant contract.
        target: String,
        /// The participant's resource label; one gate is one resource.
        resource: String,
        /// The version the caller's intent read.
        expected_version: i64,
        /// The write the intent prepares.
        delta: i64,
        /// The caller's SEC1 public key (33 or 65 bytes).
        caller: Vec<u8>,
        /// The caller's DER signature over `intent_digest`.
        caller_sig: Vec<u8>,
    },
}

impl LegRecord {
    /// The shard this leg executes on. It is the key for votes, attempts and phase-two state.
    pub fn shard_id(&self) -> &ShardId {
        match self {
            LegRecord::Escrow { shard_id, .. } | LegRecord::Invoke { shard_id, .. } => shard_id,
        }
    }

    /// Whether this is a generalized invoke leg (selects the v3 record encoding).
    pub fn is_invoke(&self) -> bool {
        matches!(self, LegRecord::Invoke { .. })
    }
}

/// **Whether a leg has confirmed its phase-two effect.** A failed or timed-out phase two is
/// `Pending` and is retried; only `Confirmed` counts toward a complete record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhaseTwoState {
    Confirmed,
    Pending { reason: String },
}

/// The coordinator's durable record of one cross-shard transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoordRecord {
    pub txn_id: Vec<u8>,
    pub state: CoordState,
    pub coordinator: PublicKey,
    /// The legs, in the caller's order (canonical — the Lean `List Leg`).
    pub legs: Vec<LegRecord>,
    /// One vote per leg, in leg order (the Lean `List (ShardId × Vote)`).
    pub votes: Vec<(ShardId, Vote)>,
    /// Why an abort happened (a timeout, a participant error), when one did.
    pub reason: Option<String>,
    /// **The legs a prepare deploy was sent to** (or was about to be sent to). Written durably
    /// before the send, so a crash between the write and the send still leaves a leg to compensate.
    /// A timed-out prepare is attempted but has no vote; abort must still reach it.
    pub attempted: BTreeSet<ShardId>,
    /// The phase-two outcome per leg. A terminal record with a `Pending` leg is **not complete**
    /// and is retried on recovery.
    pub phase_two: BTreeMap<ShardId, PhaseTwoState>,
}

impl CoordRecord {
    /// The vote recorded for `shard_id`, if any.
    pub fn vote_for(&self, shard_id: &ShardId) -> Option<Vote> {
        self.votes
            .iter()
            .find(|(id, _)| id == shard_id)
            .map(|(_, vote)| *vote)
    }

    /// Record a leg's vote, keeping leg order and the phase-one state mapping.
    ///
    /// `Committed` is written only once every leg has voted `Ready`; any `Abort` makes the record
    /// `Aborted` immediately. A record can therefore never be `Prepared` with a complete all-ready
    /// vote list, which is what makes `commit_record_deterministic`'s biconditional exact.
    ///
    /// **A decided record is absorbing.** Once a record is terminal the decision is durable (Law 29)
    /// — the escrow has been applied or compensated — so a later vote is ignored rather than allowed
    /// to move it. That is not a theoretical concern: overwriting a leg's `Abort` with a later
    /// `Ready` used to re-derive `Committed` once every leg was ready, resurrecting a transaction
    /// whose compensation had already run. The path was unreachable through `GatewayTxn::drive` (an
    /// abort breaks the collection loop and a terminal record is never re-prepared), which is why it
    /// was latent rather than live; ignoring votes once terminal closes it and keeps the votes
    /// consistent with the state the record already committed to.
    pub fn record_vote(&mut self, shard_id: ShardId, vote: Vote, reason: Option<String>) {
        if self.state.is_terminal() {
            return;
        }
        match self.votes.iter_mut().find(|(id, _)| *id == shard_id) {
            Some(entry) => entry.1 = vote,
            None => self.votes.push((shard_id, vote)),
        }
        if vote == Vote::Abort {
            self.state = CoordState::Aborted;
            if reason.is_some() {
                self.reason = reason;
            }
        } else if self.votes.len() == self.legs.len()
            && self.votes.iter().all(|(_, v)| *v == Vote::Ready)
        {
            self.state = CoordState::Committed;
        } else {
            self.state = CoordState::Prepared;
        }
    }

    /// Whether this record satisfies Law 29's biconditional, as the Lean statement has it.
    pub fn decision_is_deterministic(&self) -> bool {
        let all_ready = self.votes.len() == self.legs.len()
            && !self.legs.is_empty()
            && self.votes.iter().all(|(_, v)| *v == Vote::Ready);
        (self.state == CoordState::Committed) == all_ready
    }

    /// **Record that a prepare is about to be sent to `shard_id`.** Called before the deploy, so the
    /// obligation survives a crash between this write and the network call.
    pub fn mark_attempted(&mut self, shard_id: ShardId) {
        self.attempted.insert(shard_id);
    }

    /// Record a leg's phase-two outcome.
    pub fn record_phase_two(&mut self, shard_id: ShardId, outcome: PhaseTwoState) {
        self.phase_two.insert(shard_id, outcome);
    }

    /// The legs phase two must still confirm. A commit applies to every leg that voted `Ready`; an
    /// abort applies to every **attempted** leg, including a prepare whose reply timed out.
    pub fn phase_two_legs(&self) -> Vec<ShardId> {
        match self.state {
            CoordState::Proposed | CoordState::Prepared => Vec::new(),
            CoordState::Committed => self.legs.iter().map(|leg| leg.shard_id().clone()).collect(),
            // A version-1 record has no attempted set; send abort to every leg (abort is
            // idempotent, and a prepare that timed out has no vote to distinguish it).
            CoordState::Aborted if self.attempted.is_empty() => {
                self.legs.iter().map(|leg| leg.shard_id().clone()).collect()
            }
            CoordState::Aborted => self.attempted.iter().cloned().collect(),
        }
    }

    /// **A terminal record whose every applicable leg has confirmed its phase two.** A
    /// terminal-incomplete record is *decided* but its effects are not all delivered; recovery
    /// must retry it rather than report it complete.
    pub fn is_complete(&self) -> bool {
        if !self.state.is_terminal() {
            return false;
        }
        self.phase_two_legs()
            .iter()
            .all(|shard_id| matches!(self.phase_two.get(shard_id), Some(PhaseTwoState::Confirmed)))
    }
}

/// Canonically encode the **decision** — the state, the coordinator, the txn id, the legs, the votes
/// and the reason. This is the part the record's content address covers; the delivery state
/// (`attempted`/`phase_two`) is appended only to the stored form, because it changes while the
/// decision does not.
fn encode_decision_into(out: &mut Vec<u8>, rec: &CoordRecord) {
    out.push(rec.state.discriminant());
    out.extend_from_slice(rec.coordinator.bytes());
    push_bytes(out, &rec.txn_id);
    push_len(out, rec.legs.len());
    for leg in &rec.legs {
        match leg {
            LegRecord::Escrow {
                shard_id,
                amount,
                to,
            } => {
                push_bytes(out, shard_id.to_string().as_bytes());
                out.extend_from_slice(&i64::from(*amount).to_le_bytes());
                push_bytes(out, to.as_bytes());
            }
            // The v1/v2 bodies carry only escrow legs; `encode_coord`/`encode_decision` select v3
            // whenever the record has an invoke leg, so this arm is unreachable for a well-formed
            // record. Refuse rather than silently dropping a leg if that invariant is ever broken.
            LegRecord::Invoke { .. } => {
                unreachable!("a v1/v2 decision cannot encode an invoke leg")
            }
        }
    }
    encode_tail(out, rec);
}

/// The version-3 decision body: a per-leg kind byte, then the kind's fields.
fn encode_decision_into_v3(out: &mut Vec<u8>, rec: &CoordRecord) {
    out.push(rec.state.discriminant());
    out.extend_from_slice(rec.coordinator.bytes());
    push_bytes(out, &rec.txn_id);
    push_len(out, rec.legs.len());
    for leg in &rec.legs {
        push_bytes(out, leg.shard_id().to_string().as_bytes());
        match leg {
            LegRecord::Escrow { amount, to, .. } => {
                out.push(0);
                out.extend_from_slice(&i64::from(*amount).to_le_bytes());
                push_bytes(out, to.as_bytes());
            }
            LegRecord::Invoke {
                target,
                resource,
                expected_version,
                delta,
                caller,
                caller_sig,
                ..
            } => {
                out.push(1);
                push_bytes(out, target.as_bytes());
                push_bytes(out, resource.as_bytes());
                out.extend_from_slice(&expected_version.to_le_bytes());
                out.extend_from_slice(&delta.to_le_bytes());
                push_bytes(out, caller);
                push_bytes(out, caller_sig);
            }
        }
    }
    encode_tail(out, rec);
}

fn encode_tail(out: &mut Vec<u8>, rec: &CoordRecord) {
    push_len(out, rec.votes.len());
    for (shard_id, vote) in &rec.votes {
        push_bytes(out, shard_id.to_string().as_bytes());
        out.push(vote.discriminant());
    }
    match &rec.reason {
        Some(reason) => {
            out.push(1);
            push_bytes(out, reason.as_bytes());
        }
        None => out.push(0),
    }
}

fn has_invoke(rec: &CoordRecord) -> bool {
    rec.legs.iter().any(LegRecord::is_invoke)
}

/// Canonically encode a coordinator record for **storage**: the version byte, the decision, then the
/// completion extension. Escrow-only records keep the v2 bytes they have always had.
fn encode_coord(rec: &CoordRecord) -> Vec<u8> {
    let mut out = Vec::new();
    if has_invoke(rec) {
        out.push(PREFIX_TXN_COORD_V3);
        encode_decision_into_v3(&mut out, rec);
    } else {
        out.push(PREFIX_TXN_COORD_V2);
        encode_decision_into(&mut out, rec);
    }
    push_len(&mut out, rec.attempted.len());
    for shard_id in &rec.attempted {
        push_bytes(&mut out, shard_id.to_string().as_bytes());
    }
    push_len(&mut out, rec.phase_two.len());
    for (shard_id, outcome) in &rec.phase_two {
        push_bytes(&mut out, shard_id.to_string().as_bytes());
        match outcome {
            PhaseTwoState::Confirmed => out.push(0),
            PhaseTwoState::Pending { reason } => {
                out.push(1);
                push_bytes(&mut out, reason.as_bytes());
            }
        }
    }
    out
}

/// The encoding of the **decision** alone — what `record_hash` covers. Escrow-only records keep
/// the version-1 bytes; a record with an invoke leg gets its own versioned encoding.
fn encode_decision(rec: &CoordRecord) -> Vec<u8> {
    let mut out = Vec::new();
    if has_invoke(rec) {
        out.push(PREFIX_TXN_COORD_V3);
        encode_decision_into_v3(&mut out, rec);
    } else {
        out.push(PREFIX_TXN_COORD);
        encode_decision_into(&mut out, rec);
    }
    out
}

fn push_len(out: &mut Vec<u8>, len: usize) {
    // A record's lists are small; a length that does not fit `u32` is a programming error that shows
    // up as a truncated decode, not as a silent wrap.
    out.extend_from_slice(&u32::try_from(len).unwrap_or(u32::MAX).to_le_bytes());
}

fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    push_len(out, bytes.len());
    out.extend_from_slice(bytes);
}

/// A bounds-checked reader over an encoded record.
struct Reader<'a> {
    bytes: &'a [u8],
    off: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .off
            .checked_add(n)
            .ok_or_else(|| "coord record: offset overflow".to_string())?;
        if end > self.bytes.len() {
            return Err("coord record truncated".to_string());
        }
        let slice = &self.bytes[self.off..end];
        self.off = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, String> {
        let bytes: [u8; 4] = self
            .take(4)?
            .try_into()
            .map_err(|_| "coord record: invalid u32".to_string())?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn len(&mut self) -> Result<usize, String> {
        let n = usize::try_from(self.u32()?)
            .map_err(|_| "coord record: length overflow".to_string())?;
        // A length longer than the remaining bytes can never be satisfied; rejecting it here keeps
        // every subsequent `take` in-bounds and the decode total.
        if n > self.bytes.len().saturating_sub(self.off) {
            return Err("coord record: length exceeds the record".to_string());
        }
        Ok(n)
    }

    fn byte_string(&mut self) -> Result<Vec<u8>, String> {
        let n = self.len()?;
        Ok(self.take(n)?.to_vec())
    }

    fn string(&mut self) -> Result<String, String> {
        let bytes = self.byte_string()?;
        String::from_utf8(bytes).map_err(|_| "coord record: non-UTF8 string".to_string())
    }

    fn shard_id(&mut self) -> Result<ShardId, String> {
        let s = self.string()?;
        ShardId::try_from(s).map_err(|e| format!("coord record: invalid shard id: {e}"))
    }

    /// Whether the record is fully consumed — trailing bytes are a decode error.
    fn is_done(&self) -> bool {
        self.off == self.bytes.len()
    }
}

/// Decode a coordinator record (inverse of [`encode_coord`]). Total and strict: every length is
/// bounds-checked, unknown discriminants and trailing bytes are rejected, and nothing panics.
pub fn decode_coord(bytes: &[u8]) -> Result<CoordRecord, String> {
    let mut r = Reader { bytes, off: 0 };
    let version = r.u8()?;
    if version != PREFIX_TXN_COORD
        && version != PREFIX_TXN_COORD_V2
        && version != PREFIX_TXN_COORD_V3
    {
        return Err("coord record: bad namespace byte".to_string());
    }
    let state = CoordState::from_discriminant(r.u8()?)
        .ok_or_else(|| "coord record: unknown state".to_string())?;
    let coordinator = PublicKey::new(r.take(PUBLIC_KEY_LEN)?.to_vec());
    let txn_id = r.byte_string()?;

    let leg_count = r.len()?;
    let mut legs = Vec::with_capacity(leg_count);
    for _ in 0..leg_count {
        let shard_id = r.shard_id()?;
        let kind = if version == PREFIX_TXN_COORD_V3 {
            Some(r.u8()?)
        } else {
            None
        };
        match kind {
            // v1/v2 legs are escrow; v3 kind 0 is escrow.
            None | Some(0) => {
                let amount_bytes: [u8; 8] = r
                    .take(8)?
                    .try_into()
                    .map_err(|_| "coord record: invalid amount".to_string())?;
                let amount = NonNegI64::try_from(i64::from_le_bytes(amount_bytes))
                    .map_err(|_| "coord record: negative amount".to_string())?;
                let to = r.string()?;
                legs.push(LegRecord::Escrow {
                    shard_id,
                    amount,
                    to,
                });
            }
            Some(1) => {
                let target = r.string()?;
                let resource = r.string()?;
                let expected_bytes: [u8; 8] = r
                    .take(8)?
                    .try_into()
                    .map_err(|_| "coord record: invalid expected version".to_string())?;
                let expected_version = i64::from_le_bytes(expected_bytes);
                let delta_bytes: [u8; 8] = r
                    .take(8)?
                    .try_into()
                    .map_err(|_| "coord record: invalid delta".to_string())?;
                let delta = i64::from_le_bytes(delta_bytes);
                let caller = r.byte_string()?;
                let caller_sig = r.byte_string()?;
                if target.is_empty() || target.len() > MAX_INVOKE_TARGET {
                    return Err("coord record: invalid invoke target".to_string());
                }
                if resource.is_empty() || resource.len() > MAX_INVOKE_RESOURCE {
                    return Err("coord record: invalid invoke resource".to_string());
                }
                if expected_version < 0 {
                    return Err("coord record: negative expected version".to_string());
                }
                if caller.len() != 33 && caller.len() != PUBLIC_KEY_LEN {
                    return Err("coord record: invalid caller key length".to_string());
                }
                if caller_sig.is_empty() || caller_sig.len() > MAX_DER_SIGNATURE {
                    return Err("coord record: invalid caller signature length".to_string());
                }
                legs.push(LegRecord::Invoke {
                    shard_id,
                    target,
                    resource,
                    expected_version,
                    delta,
                    caller,
                    caller_sig,
                });
            }
            Some(other) => {
                return Err(format!("coord record: unknown leg kind {other}"));
            }
        }
    }

    let vote_count = r.len()?;
    let mut votes = Vec::with_capacity(vote_count);
    for _ in 0..vote_count {
        let shard_id = r.shard_id()?;
        let vote = Vote::from_discriminant(r.u8()?)
            .ok_or_else(|| "coord record: unknown vote".to_string())?;
        votes.push((shard_id, vote));
    }

    let reason = match r.u8()? {
        0 => None,
        1 => Some(r.string()?),
        _ => return Err("coord record: invalid reason flag".to_string()),
    };
    // Version 1 predates completion tracking: both maps are empty, and recovery treats a terminal
    // v1 record as decided-but-unconfirmed (it will send phase two again, which is idempotent).
    let (attempted, phase_two) = if version == PREFIX_TXN_COORD_V2 || version == PREFIX_TXN_COORD_V3
    {
        let attempted_count = r.len()?;
        let mut attempted = BTreeSet::new();
        for _ in 0..attempted_count {
            attempted.insert(r.shard_id()?);
        }
        let phase_two_count = r.len()?;
        let mut phase_two = BTreeMap::new();
        for _ in 0..phase_two_count {
            let shard_id = r.shard_id()?;
            let outcome = match r.u8()? {
                0 => PhaseTwoState::Confirmed,
                1 => PhaseTwoState::Pending {
                    reason: r.string()?,
                },
                _ => return Err("coord record: invalid phase-two state".to_string()),
            };
            phase_two.insert(shard_id, outcome);
        }
        (attempted, phase_two)
    } else {
        (BTreeSet::new(), BTreeMap::new())
    };
    if !r.is_done() {
        return Err("coord record: trailing bytes".to_string());
    }

    Ok(CoordRecord {
        txn_id,
        state,
        coordinator,
        legs,
        votes,
        reason,
        attempted,
        phase_two,
    })
}

/// **The content address of a record's decision**, not of its delivery progress. Two nodes that hold
/// the same decision agree on this hash while a leg is still pending, and nothing about it enters
/// consensus.
pub fn record_hash(rec: &CoordRecord) -> Blake2b256Hash {
    Blake2b256Hash::create(&encode_decision(rec))
}

/// How many transaction records this node's coordinator ledger will hold (AUDIT C121).
///
/// **Why a cap at all.** The ledger is node-local LMDB keyed by `txn_id` and it had no bound and no
/// expiry, so every transaction the node ever opened stayed forever — and `GET /api/txn` walks the
/// whole of it. The write path was reachable by an unauthenticated caller until the same finding moved
/// the routes to the admin listener, which is why the cap is here as well: the bind is the
/// authorization boundary, and this is the resource bound that does not depend on it being configured
/// correctly.
///
/// **Why a count and not an expiry.** Eviction needs a policy for records that are *in flight* — the
/// startup recovery path (`recover_in_flight`) exists to finish exactly those, and dropping one makes a
/// crashed transaction unresumable — so an age-based rule would have to exempt the state the
/// coordinator most needs. The shape chosen is the one `MAX_POOLED_DEPLOYS` already uses (R2): a count
/// on the store, refusing *new* work once it is reached, with every existing record still writable so
/// an open transaction can always reach a terminal state.
const MAX_TXN_RECORDS: usize = 10_000;

/// The largest registry URI an invoke leg may name. The value is bounded at the admin boundary and
/// again in the ledger decoder: a leg is embedded in a node-signed deploy and persisted, so the
/// record-count cap alone does not bound the bytes.
pub const MAX_INVOKE_TARGET: usize = 2048;

/// The largest resource label an invoke leg may carry.
pub const MAX_INVOKE_RESOURCE: usize = 256;

/// The largest DER-encoded secp256k1 signature this protocol accepts (DER ECDSA is at most 72
/// bytes for a 32-byte prehash).
pub const MAX_DER_SIGNATURE: usize = 72;

/// The durable coordinator ledger: node-local, keyed by `txn_id`.
pub struct TxnLedger {
    store: Arc<dyn KeyValueTypedStore<Blake2b256Hash, Vec<u8>>>,
}

impl TxnLedger {
    /// Open the ledger over a key-value store manager.
    pub async fn open(manager: &dyn KeyValueStoreManager) -> Result<Self, String> {
        let store = Arc::new(
            rchain_shared::store_manager::database(
                manager,
                GATEWAY_TXN_DB,
                Arc::new(Blake2b256HashCodec),
                Arc::new(BytesCodec),
            )
            .await?,
        );
        Ok(TxnLedger { store })
    }

    /// The record for `txn_id`, if the node has one.
    pub async fn get(&self, txn_id: &[u8]) -> Result<Option<CoordRecord>, String> {
        let key = txn_key(txn_id);
        let stored = self.store.get(&[key]).await?.into_iter().next().flatten();
        stored.map(|bytes| decode_coord(&bytes)).transpose()
    }

    /// Write a record (durably — every write precedes the I/O it authorizes).
    ///
    /// **A record for a `txn_id` the ledger does not already hold is refused at [`MAX_TXN_RECORDS`]**
    /// (AUDIT C121). The check is here, on the single write path, rather than at the RPC handler: a
    /// bound enforced by the one caller that happens to exist today is the shape this register keeps
    /// recording (a rule on the producing side only), and `GatewayTxn::run`'s resume path, the
    /// startup recovery task and any future caller all reach the store through this function.
    ///
    /// An *update* to a record already here is always allowed, cap or no cap: it is the same
    /// transaction moving through its phases, and the recovery path depends on being able to finish
    /// one. Only opening a new one is bounded — which is why the cheap `count()` gate comes first and
    /// the existence probe only runs once the ledger is actually full.
    pub async fn put(&self, record: &CoordRecord) -> Result<(), String> {
        let key = txn_key(&record.txn_id);
        if self.count().await? >= MAX_TXN_RECORDS {
            let known = self.store.get(&[key]).await?.into_iter().next().flatten();
            if known.is_none() {
                return Err(format!(
                    "the coordinator ledger holds {MAX_TXN_RECORDS} records, which is its cap, so \
                     this node cannot open another transaction until it is drained"
                ));
            }
        }
        self.store.put(&[(key, encode_coord(record))]).await
    }

    /// How many records the ledger holds. `count()` is O(1) on the byte store (`num_records`), so
    /// this is cheap enough for the write path.
    pub async fn count(&self) -> Result<usize, String> {
        self.store.count().await
    }

    /// **Every record that still needs work** — non-terminal, or terminal with an unconfirmed
    /// phase-two leg. A restart must finish both; the second kind is the one that used to be lost.
    pub async fn in_flight(&self) -> Result<Vec<CoordRecord>, String> {
        let mut out = Vec::new();
        for (_, bytes) in self.store.to_map().await? {
            let record = decode_coord(&bytes)?;
            if !record.is_complete() {
                out.push(record);
            }
        }
        // A `BTreeMap` iteration is already canonical by key; sort by `txn_id` so the report is too.
        out.sort_by(|a, b| a.txn_id.cmp(&b.txn_id));
        Ok(out)
    }
}

/// The ledger key of a transaction: the `txn_id` hashed, mirroring the participant's `txn_key`.
fn txn_key(txn_id: &[u8]) -> Blake2b256Hash {
    Blake2b256Hash::create(txn_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shard(id: &str) -> ShardId {
        ShardId::try_from(id.to_string()).unwrap()
    }

    fn sample() -> CoordRecord {
        CoordRecord {
            txn_id: b"txn-1".to_vec(),
            state: CoordState::Proposed,
            coordinator: PublicKey::new(vec![7u8; 65]),
            legs: vec![
                LegRecord::Escrow {
                    shard_id: shard("/root"),
                    amount: NonNegI64::try_from(30).unwrap(),
                    to: "dest".to_string(),
                },
                LegRecord::Escrow {
                    shard_id: shard("/root/child"),
                    amount: NonNegI64::try_from(40).unwrap(),
                    to: "dest".to_string(),
                },
            ],
            votes: Vec::new(),
            reason: None,
            attempted: BTreeSet::new(),
            phase_two: BTreeMap::new(),
        }
    }

    #[test]
    fn encode_decode_round_trips() {
        let mut record = sample();
        record.record_vote(shard("/root"), Vote::Ready, None);
        let decoded = decode_coord(&encode_coord(&record)).expect("round trip");
        assert_eq!(decoded, record);
        assert_eq!(record_hash(&decoded), record_hash(&record));
    }

    /// The encoding is canonical: rebuilding the same record produces the same bytes and address.
    #[test]
    fn encoding_and_record_hash_are_stable() {
        let a = sample();
        let b = sample();
        assert_eq!(encode_coord(&a), encode_coord(&b));
        assert_eq!(record_hash(&a), record_hash(&b));
        // A different decision is a different address.
        let mut committed = sample();
        committed.record_vote(shard("/root"), Vote::Ready, None);
        committed.record_vote(shard("/root/child"), Vote::Ready, None);
        assert_ne!(record_hash(&committed), record_hash(&a));
    }

    fn invoke_sample() -> CoordRecord {
        let mut record = sample();
        record.legs = vec![
            LegRecord::Invoke {
                shard_id: shard("/root"),
                target: "rho:id:thegate".to_string(),
                resource: "counter".to_string(),
                expected_version: 3,
                delta: -2,
                caller: vec![2u8; 33],
                caller_sig: vec![3u8; 70],
            },
            LegRecord::Escrow {
                shard_id: shard("/root/child"),
                amount: NonNegI64::try_from(40).unwrap(),
                to: "dest".to_string(),
            },
        ];
        record
    }

    /// **A version-3 record with an invoke leg round-trips**, and its address covers the invoke
    /// intent (two records that differ only in the invoke delta have different addresses).
    #[test]
    fn a_version_three_invoke_record_round_trips() {
        let mut record = invoke_sample();
        record.record_vote(shard("/root"), Vote::Ready, None);
        record.record_vote(shard("/root/child"), Vote::Ready, None);
        let bytes = encode_coord(&record);
        assert_eq!(bytes[0], PREFIX_TXN_COORD_V3);
        let decoded = decode_coord(&bytes).expect("v3 round trip");
        assert_eq!(decoded, record);
        assert_eq!(record_hash(&decoded), record_hash(&record));

        let mut changed = invoke_sample();
        if let LegRecord::Invoke { delta, .. } = &mut changed.legs[0] {
            *delta = 2;
        }
        assert_ne!(record_hash(&changed), record_hash(&record));
    }

    /// An escrow-only record keeps the v2 storage bytes and the v1 decision bytes it has always had;
    /// the v3 encoding is selected only by an invoke leg.
    #[test]
    fn an_escrow_record_keeps_the_legacy_encoding() {
        let record = sample();
        assert_eq!(encode_coord(&record)[0], PREFIX_TXN_COORD_V2);
        assert_eq!(encode_decision(&record)[0], PREFIX_TXN_COORD);
        assert_eq!(encode_coord(&invoke_sample())[0], PREFIX_TXN_COORD_V3);
        assert_eq!(encode_decision(&invoke_sample())[0], PREFIX_TXN_COORD_V3);
    }

    /// An unknown invoke kind is a decode error, not a leg the coordinator guesses at.
    #[test]
    fn a_version_three_record_with_an_unknown_leg_kind_is_refused() {
        let mut bytes = vec![PREFIX_TXN_COORD_V3, CoordState::Proposed.discriminant()];
        bytes.extend_from_slice(&[7u8; PUBLIC_KEY_LEN]);
        push_bytes(&mut bytes, b"txn-1");
        push_len(&mut bytes, 1); // one leg
        push_bytes(&mut bytes, b"/root");
        bytes.push(9); // unknown kind
        push_len(&mut bytes, 0); // no votes
        bytes.push(0); // no reason
        push_len(&mut bytes, 0); // no attempted
        push_len(&mut bytes, 0); // no phase two
        let err = decode_coord(&bytes).expect_err("unknown kind is refused");
        assert!(err.contains("unknown leg kind"), "{err}");
    }

    /// **A version-1 record still decodes.** Its completion maps are empty; recovery treats its
    /// terminal decision as decided-but-unconfirmed and re-sends phase two, which is idempotent.
    #[test]
    fn a_version_one_record_decodes_with_empty_completion_state() {
        let mut bytes = vec![PREFIX_TXN_COORD, CoordState::Proposed.discriminant()];
        bytes.extend_from_slice(&[7u8; PUBLIC_KEY_LEN]);
        push_bytes(&mut bytes, b"txn-1");
        push_len(&mut bytes, 0); // no legs
        push_len(&mut bytes, 0); // no votes
        bytes.push(0); // no reason

        let record = decode_coord(&bytes).expect("a v1 record");
        assert!(record.attempted.is_empty());
        assert!(record.phase_two.is_empty());
        assert!(!record.is_complete(), "a proposed record is never complete");
    }

    /// **A terminal record is not complete until every applicable leg confirms phase two.** The
    /// commit case requires every leg; the abort case requires every *attempted* leg, including one
    /// whose prepare reply timed out.
    #[test]
    fn a_terminal_record_is_complete_only_when_every_required_leg_confirmed() {
        let mut committed = sample();
        committed.mark_attempted(shard("/root"));
        committed.mark_attempted(shard("/root/child"));
        committed.record_vote(shard("/root"), Vote::Ready, None);
        committed.record_vote(shard("/root/child"), Vote::Ready, None);
        assert_eq!(committed.state, CoordState::Committed);
        assert!(!committed.is_complete(), "no phase two has been confirmed");
        committed.record_phase_two(shard("/root"), PhaseTwoState::Confirmed);
        assert!(!committed.is_complete());
        committed.record_phase_two(shard("/root/child"), PhaseTwoState::Confirmed);
        assert!(committed.is_complete());

        let mut aborted = sample();
        aborted.mark_attempted(shard("/root"));
        aborted.mark_attempted(shard("/root/child"));
        aborted.record_vote(shard("/root"), Vote::Ready, None);
        aborted.record_vote(
            shard("/root/child"),
            Vote::Abort,
            Some("timeout".to_string()),
        );
        assert_eq!(aborted.state, CoordState::Aborted);
        assert!(!aborted.is_complete());
        aborted.record_phase_two(shard("/root"), PhaseTwoState::Confirmed);
        assert!(
            !aborted.is_complete(),
            "the timed-out attempt still needs abort"
        );
        aborted.record_phase_two(
            shard("/root/child"),
            PhaseTwoState::Pending {
                reason: "unreachable".to_string(),
            },
        );
        assert!(!aborted.is_complete());
        aborted.record_phase_two(shard("/root/child"), PhaseTwoState::Confirmed);
        assert!(aborted.is_complete());
    }

    #[test]
    fn decode_rejects_malformed_records() {
        let good = encode_coord(&sample());

        // Truncated anywhere.
        for cut in 0..good.len() {
            assert!(
                decode_coord(&good[..cut]).is_err(),
                "a {cut}-byte prefix must not decode"
            );
        }
        // A trailing byte.
        let mut trailing = good.clone();
        trailing.push(0);
        assert!(decode_coord(&trailing).is_err());
        // A bad namespace byte.
        let mut bad_ns = good.clone();
        bad_ns[0] = 0xEE;
        assert!(decode_coord(&bad_ns).is_err());
        // An unknown state discriminant.
        let mut bad_state = good.clone();
        bad_state[1] = 0xEE;
        assert!(decode_coord(&bad_state).is_err());
        // A length prefix that overruns the record must not panic or allocate wildly.
        let mut overlong = good.clone();
        overlong[1 + 1 + PUBLIC_KEY_LEN..1 + 1 + PUBLIC_KEY_LEN + 4]
            .copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_coord(&overlong).is_err());
    }

    /// The state mapping is what makes Law 29's biconditional hold: `Committed` exactly when every
    /// leg has voted `Ready`, and never a complete all-ready list in a non-committed state.
    #[test]
    fn committed_state_iff_every_vote_is_ready() {
        let mut record = sample();
        assert!(
            record.decision_is_deterministic(),
            "no votes: not committed"
        );

        record.record_vote(shard("/root"), Vote::Ready, None);
        assert_eq!(record.state, CoordState::Prepared);
        assert!(record.decision_is_deterministic());

        record.record_vote(shard("/root/child"), Vote::Ready, None);
        assert_eq!(record.state, CoordState::Committed);
        assert!(record.decision_is_deterministic());

        // Any abort, on any leg, aborts the whole record — including after a ready vote.
        let mut aborted = sample();
        aborted.record_vote(shard("/root"), Vote::Ready, None);
        aborted.record_vote(
            shard("/root/child"),
            Vote::Abort,
            Some("timeout".to_string()),
        );
        assert_eq!(aborted.state, CoordState::Aborted);
        assert_eq!(aborted.reason.as_deref(), Some("timeout"));
        assert!(aborted.decision_is_deterministic());
    }

    #[tokio::test]
    async fn ledger_round_trips_and_reports_only_in_flight_records() {
        let manager = rchain_shared::store_manager::InMemoryStoreManager::default();
        let ledger = TxnLedger::open(&manager).await.expect("open ledger");

        let mut in_flight = sample();
        in_flight.record_vote(shard("/root"), Vote::Ready, None);
        ledger.put(&in_flight).await.expect("put");

        let mut done = sample();
        done.txn_id = b"txn-2".to_vec();
        done.mark_attempted(shard("/root"));
        done.mark_attempted(shard("/root/child"));
        done.record_vote(shard("/root"), Vote::Ready, None);
        done.record_vote(shard("/root/child"), Vote::Ready, None);
        done.record_phase_two(shard("/root"), PhaseTwoState::Confirmed);
        done.record_phase_two(shard("/root/child"), PhaseTwoState::Confirmed);
        ledger.put(&done).await.expect("put");

        assert_eq!(
            ledger.get(b"txn-1").await.unwrap().unwrap().state,
            CoordState::Prepared
        );
        assert_eq!(
            ledger.get(b"txn-2").await.unwrap().unwrap().state,
            CoordState::Committed
        );
        assert!(ledger.get(b"absent").await.unwrap().is_none());

        let pending = ledger.in_flight().await.expect("in flight");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].txn_id, b"txn-1".to_vec());
    }

    // --- encoding arms the round-trip test does not reach ---------------------

    /// An aborted record carries both an `Abort` vote and a reason; neither survives a round trip
    /// unless the encoder's reason arm and the vote discriminant are both exercised.
    #[test]
    fn encode_decode_round_trips_an_aborted_record_with_a_reason() {
        let mut record = sample();
        record.record_vote(shard("/root"), Vote::Ready, None);
        record.record_vote(
            shard("/root/child"),
            Vote::Abort,
            Some("timeout".to_string()),
        );
        assert_eq!(record.state, CoordState::Aborted);

        let decoded = decode_coord(&encode_coord(&record)).expect("round trip");
        assert_eq!(decoded, record);
        assert_eq!(decoded.votes[1].1, Vote::Abort);
        assert_eq!(decoded.reason.as_deref(), Some("timeout"));
    }

    /// A record with no votes is still encodable (it is what a first write stores).
    #[test]
    fn encode_decode_round_trips_a_proposed_record_with_no_votes() {
        let record = sample();
        assert_eq!(record.state, CoordState::Proposed);
        let decoded = decode_coord(&encode_coord(&record)).expect("round trip");
        assert_eq!(decoded, record);
        assert!(decoded.votes.is_empty());
        assert!(decoded.reason.is_none());
    }

    /// A byte offset of the encoded form, so the malformed-input tests can target a field without
    /// hardcoding the whole layout.
    fn offset_of(bytes: &[u8], needle: &[u8]) -> usize {
        bytes
            .windows(needle.len())
            .position(|w| w == needle)
            .unwrap_or_else(|| panic!("{needle:?} not found in the encoding"))
    }

    /// A non-UTF8 string and an empty (invalid) shard id are distinct decode arms.
    #[test]
    fn decode_rejects_a_non_utf8_shard_id() {
        let mut bytes = encode_coord(&sample());
        let at = offset_of(&bytes, b"/root/child");
        bytes[at] = 0xFF;
        let err = decode_coord(&bytes).expect_err("non-UTF8 must not decode");
        assert!(err.contains("non-UTF8"), "{err}");
    }

    #[test]
    fn decode_rejects_an_empty_shard_id() {
        let mut bytes = encode_coord(&sample());
        let at = offset_of(&bytes, b"/root/child");
        // Zero the 4-byte length prefix that precedes the id: the decoder then reads an empty
        // string, which `ShardId::try_from` rejects (Law 26: a shard id is non-empty).
        bytes[at - 4..at].copy_from_slice(&0u32.to_le_bytes());
        let err = decode_coord(&bytes).expect_err("an empty shard id must not decode");
        assert!(err.contains("shard id"), "{err}");
    }

    #[test]
    fn decode_rejects_a_negative_amount() {
        let mut bytes = encode_coord(&sample());
        let at = offset_of(&bytes, &30_i64.to_le_bytes());
        bytes[at..at + 8].copy_from_slice(&(-30_i64).to_le_bytes());
        let err = decode_coord(&bytes).expect_err("a negative amount must not decode");
        assert!(err.contains("negative amount"), "{err}");
    }

    /// The last two bytes of a one-vote record are the vote discriminant and the reason flag.
    #[test]
    fn decode_rejects_an_unknown_vote_discriminant() {
        let mut record = sample();
        record.record_vote(shard("/root"), Vote::Ready, None);
        let mut bytes = encode_coord(&record);
        // These arms exercise the version-1 layout, whose tail is the vote discriminant. Strip
        // the empty v2 extension and set the version byte first.
        bytes[0] = PREFIX_TXN_COORD;
        bytes.truncate(bytes.len() - 8);
        let last = bytes.len();
        bytes[last - 2] = 0xEE;
        let err = decode_coord(&bytes).expect_err("an unknown vote must not decode");
        assert!(err.contains("unknown vote"), "{err}");
    }

    #[test]
    fn decode_rejects_an_invalid_reason_flag() {
        let mut record = sample();
        record.record_vote(shard("/root"), Vote::Abort, Some("x".to_string()));
        let mut bytes = encode_coord(&record);
        // Exercise the version-1 layout: strip the empty v2 extension.
        bytes[0] = PREFIX_TXN_COORD;
        bytes.truncate(bytes.len() - 8);
        // The tail of a one-vote record with a reason is
        //   `… vote-discriminant | reason-flag | reason-len(4) | reason-bytes`,
        // so the flag sits five bytes before the end. (Searching for the byte `b"x"` instead would
        // find the `x` inside the txn id `txn-1` — the encoder is a flat byte string.)
        let flag = bytes.len() - 5 - 1;
        bytes[flag] = 0x02;
        let err = decode_coord(&bytes).expect_err("an invalid reason flag must not decode");
        assert!(err.contains("reason flag"), "{err}");
    }

    /// `push_len` cannot represent a length beyond `u32`; the fallback is a saturated length, which
    /// decodes as "longer than the record" rather than as a silent wrap to a small number.
    #[test]
    fn push_len_falls_back_to_u32_max() {
        let mut out = Vec::new();
        push_len(&mut out, usize::MAX);
        assert_eq!(out, u32::MAX.to_le_bytes());
    }

    /// The decoder's offset arithmetic is `checked_add`. The guard that makes it unreachable is
    /// `Reader::len`, which rejects a length longer than the bytes that remain — so a hostile record
    /// cannot walk `off` past the end. Constructing a reader with a maximal `off` shows the
    /// `checked_add` arm itself does not panic.
    #[test]
    fn a_reader_at_the_end_of_its_buffer_errors_rather_than_overflowing() {
        let bytes = encode_coord(&sample());
        let mut reader = Reader {
            bytes: &bytes,
            off: bytes.len(),
        };
        assert!(reader.u8().is_err(), "reading past the end must error");
        let mut extreme = Reader {
            bytes: &bytes,
            off: usize::MAX,
        };
        assert!(
            extreme.take(1).is_err(),
            "an offset at usize::MAX must error, not overflow"
        );
    }

    // --- vote bookkeeping ----------------------------------------------------

    /// The vote list is one entry per leg: re-voting a shard replaces its entry rather than
    /// appending a second one, which would break the "one vote per leg" shape the Lean record has.
    #[test]
    fn record_vote_overwrites_a_repeated_shard_vote() {
        let mut record = sample();
        record.record_vote(shard("/root"), Vote::Ready, None);
        record.record_vote(shard("/root"), Vote::Ready, None);
        assert_eq!(record.votes.len(), 1);
        assert_eq!(record.vote_for(&shard("/root")), Some(Vote::Ready));
    }

    /// Only an abort carries a reason: a `Ready` vote must not clear or set one.
    #[test]
    fn record_vote_does_not_set_a_reason_for_a_ready_vote() {
        let mut record = sample();
        record.record_vote(shard("/root"), Vote::Ready, Some("ignored".to_string()));
        assert_eq!(record.reason, None);
        assert_eq!(record.state, CoordState::Prepared);
    }

    /// **The absorbing-decision fix.** Abort-then-Ready used to re-derive `Committed` once every leg
    /// was ready, resurrecting a transaction whose compensation had already run. A decided record now
    /// ignores later votes, so its votes stay consistent with its state (which is also what keeps
    /// `decision_is_deterministic` true for it).
    #[test]
    fn an_abort_is_absorbing() {
        let mut record = sample();
        record.record_vote(shard("/root"), Vote::Abort, Some("underfunded".to_string()));
        assert_eq!(record.state, CoordState::Aborted);

        // The same leg, and the other leg, both try to flip it back.
        record.record_vote(shard("/root"), Vote::Ready, None);
        record.record_vote(shard("/root/child"), Vote::Ready, None);

        assert_eq!(
            record.state,
            CoordState::Aborted,
            "a compensated transaction must not be resurrected"
        );
        assert_eq!(record.reason.as_deref(), Some("underfunded"));
        assert_eq!(record.vote_for(&shard("/root")), Some(Vote::Abort));
        assert_eq!(record.vote_for(&shard("/root/child")), None);
        assert!(record.decision_is_deterministic());
    }

    /// A committed record is likewise final: a late abort cannot un-commit an applied transaction.
    #[test]
    fn a_commit_is_absorbing() {
        let mut record = sample();
        record.record_vote(shard("/root"), Vote::Ready, None);
        record.record_vote(shard("/root/child"), Vote::Ready, None);
        assert_eq!(record.state, CoordState::Committed);

        record.record_vote(shard("/root"), Vote::Abort, Some("late".to_string()));
        assert_eq!(record.state, CoordState::Committed);
        assert_eq!(record.reason, None);
        assert!(record.decision_is_deterministic());
    }

    /// A record with no legs can never be "committed" by votes, so the biconditional's `!is_empty`
    /// guard is load-bearing rather than defensive noise.
    #[test]
    fn decision_is_deterministic_holds_for_a_legless_record() {
        let mut record = sample();
        record.legs.clear();
        assert_eq!(record.state, CoordState::Proposed);
        assert!(record.decision_is_deterministic());
        // A vote with no leg to belong to must not produce a bogus "committed".
        record.record_vote(shard("/root"), Vote::Ready, None);
        assert_eq!(record.state, CoordState::Prepared);
        assert!(record.decision_is_deterministic());
    }

    /// `in_flight` reports every non-terminal record in `txn_id` order, not insertion or map order.
    #[test]
    fn in_flight_orders_records_by_txn_id() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            let manager = rchain_shared::store_manager::InMemoryStoreManager::default();
            let ledger = TxnLedger::open(&manager).await.expect("open ledger");

            for id in [b"txn-c".as_slice(), b"txn-a", b"txn-b"] {
                let mut record = sample();
                record.txn_id = id.to_vec();
                record.record_vote(shard("/root"), Vote::Ready, None); // stays Prepared
                ledger.put(&record).await.expect("put");
            }
            let pending = ledger.in_flight().await.expect("in flight");
            let ids: Vec<&[u8]> = pending.iter().map(|r| r.txn_id.as_slice()).collect();
            assert_eq!(ids, vec![b"txn-a".as_slice(), b"txn-b", b"txn-c"]);
        });
    }

    /// A stored record that cannot be decoded surfaces as an error, not a panic — the ledger is a
    /// durable store that a corrupt disk or a future format change can violate.
    #[test]
    fn get_on_corrupt_bytes_is_an_error_not_a_panic() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            let manager = rchain_shared::store_manager::InMemoryStoreManager::default();
            let ledger = TxnLedger::open(&manager).await.expect("open ledger");
            // Write a well-formed record, then corrupt it in place through the same store the ledger
            // reads, which is what a truncated write or a future format change would look like.
            let record = sample();
            ledger.put(&record).await.expect("put");
            ledger
                .store
                .put(&[(txn_key(&record.txn_id), vec![0xFF, 0xFF])])
                .await
                .expect("corrupt");

            let err = ledger
                .get(&record.txn_id)
                .await
                .expect_err("corrupt bytes must not decode");
            assert!(!err.is_empty());
        });
    }

    /// **The regression test for AUDIT C121's ledger half.** The record store had no cap and no expiry,
    /// so every transaction the node ever opened stayed in it — and `GET /api/txn` walks the whole of it,
    /// from a route that until the same finding was unauthenticated.
    ///
    /// Two assertions, because the bound is not "no more writes": it is "no more *new transactions*".
    /// An in-flight record must stay writable at the cap, or `recover_in_flight` could not drive a
    /// crashed transaction to a terminal state — which is the whole reason the record is durable.
    #[tokio::test]
    async fn the_ledger_refuses_a_new_transaction_at_its_cap_but_still_finishes_the_ones_it_holds()
    {
        let manager = rchain_shared::store_manager::InMemoryStoreManager::default();
        let ledger = TxnLedger::open(&manager).await.expect("open ledger");

        // Filled through the same `put` every caller uses, so the test exercises the real path.
        for i in 0..MAX_TXN_RECORDS {
            let mut record = sample();
            record.txn_id = format!("txn-{i}").into_bytes();
            ledger.put(&record).await.expect("fill to the cap");
        }
        assert_eq!(ledger.count().await.unwrap(), MAX_TXN_RECORDS);

        let mut new_one = sample();
        new_one.txn_id = b"txn-new".to_vec();
        let err = ledger
            .put(&new_one)
            .await
            .expect_err("at the cap, opening a transaction must be refused");
        assert!(
            err.contains(&MAX_TXN_RECORDS.to_string()),
            "the refusal must name the bound it met: {err}"
        );

        // The differential: an update to a record already held is never refused, and adds no record.
        let mut existing = sample();
        existing.txn_id = b"txn-0".to_vec();
        existing.state = CoordState::Committed;
        ledger
            .put(&existing)
            .await
            .expect("an update is not bounded by the cap");
        assert_eq!(
            ledger.get(b"txn-0").await.unwrap().unwrap().state,
            CoordState::Committed
        );
        assert_eq!(
            ledger.count().await.unwrap(),
            MAX_TXN_RECORDS,
            "an update must not add a record"
        );
    }
}
