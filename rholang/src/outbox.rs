//! The native outbox for **asynchronous foreign calls** (#688 A6/D6).
//!
//! A foreign call is an effect, never a native transaction participant (#688 §9). A deploy records
//! an immutable intent here, in the same deploy as the native effect it belongs to, so the intent
//! is finalized if and only if that effect is. A node-local worker (off by default) later reads the
//! committed intent at the finalized tip and makes the CapTP call; delivery state is node-local and
//! never enters consensus. Native finality is therefore never reversed by a foreign outcome.
//!
//! Two leaves share [`PREFIX_OUTBOX`](rchain_rspace::native_store::PREFIX_OUTBOX):
//!
//! * an **entry** leaf, keyed by the operation key, holding the immutable intent;
//! * a **block index** leaf, keyed by `(block_number, sender, seq_num)`, listing the operation keys
//!   enqueued in that block. The worker needs the index because the native history reader is
//!   keyed-read only (there is no prefix iteration, the same limitation ERTP's total reports).
//!
//! The index is **per block**, never per height: in a DAG two sibling blocks at one height that
//! both wrote a height-keyed leaf would be an artificial native-state conflict, while blocks in
//! one chain that share a block's index leaf are ordered dependencies.
//!
//! The operation key is `B2("rchain:outbox:op:v1" ‖ deployer ‖ nonce)`: the caller supplies a
//! 32-byte nonce and the deployer id is the capability that owns the intent, so one deployer cannot
//! occupy another's nonce. Re-submitting the same nonce with the same intent is idempotent;
//! re-submitting it with a different intent is refused.

use std::collections::BTreeSet;

use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;
use rchain_models::ast::{Expr, Par};
use rchain_models::sorter::sort_par_term;
use rchain_shared::serialize::Serialize;

/// The largest locator (sturdyref URI) accepted into consensus state.
pub const MAX_OUTBOX_LOCATOR_BYTES: usize = 2048;
/// The largest method name accepted into consensus state.
pub const MAX_OUTBOX_METHOD_BYTES: usize = 128;
/// The largest canonical `Par` payload accepted into consensus state.
pub const MAX_OUTBOX_ARGS_BYTES: usize = 16 * 1024;
/// The largest block-sender key accepted into a block index leaf.
pub const MAX_OUTBOX_SENDER_BYTES: usize = 128;
/// The most intents one block may record. Charged by gas, bounded so a block cannot grow the leaf
/// without limit. The 65th intent in a block is refused before any mutation.
pub const MAX_OUTBOX_ENTRIES_PER_BLOCK: usize = 64;
/// The largest encoded entry leaf.
pub const MAX_OUTBOX_ENTRY_BYTES: usize = 32 * 1024;
/// The largest encoded index leaf (`64` keys plus the block identity).
pub const MAX_OUTBOX_INDEX_BYTES: usize = 4096;

/// Entry-leaf tag (`0x01 ‖ version ‖ …`).
const ENTRY_TAG: u8 = 0x01;
/// Index-leaf tag (`0x02 ‖ version ‖ …`).
const INDEX_TAG: u8 = 0x02;
/// Leaf format version; a decoder refuses any other.
const FORMAT_VERSION: u8 = 0x01;

const OP_KEY_TAG: &[u8] = b"rchain:outbox:op:v1";
const ENTRY_KEY_TAG: &[u8] = b"rchain:outbox:entry:v1";
const INDEX_KEY_TAG: &[u8] = b"rchain:outbox:index:v1";

/// The immutable foreign-call intent, as committed in consensus state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxEntry {
    /// The operation key (`rchain:outbox:op:v1` domain). The retry identity.
    pub op_key: [u8; 32],
    /// The block height the intent was committed at.
    pub enqueued_height: i64,
    /// The peer's sturdyref URI. Only shape-checked here; the worker parses it fully.
    pub locator: String,
    /// The method name on the peer's sink.
    pub method: String,
    /// The canonical `Par` payload, already validated crossable.
    pub args: Vec<u8>,
}

impl OutboxEntry {
    /// `B2(canonical args bytes)`: the payload digest stored beside a delivery receipt.
    pub fn payload_digest(&self) -> [u8; 32] {
        *Blake2b256Hash::create(&self.args).as_bytes()
    }
}

/// The per-block index of enqueued operation keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxIndex {
    pub block_number: i64,
    pub sender: Vec<u8>,
    pub seq_num: i64,
    /// Sorted and deduplicated.
    pub ops: BTreeSet<[u8; 32]>,
}

impl OutboxIndex {
    pub fn new(block_number: i64, sender: &[u8], seq_num: i64) -> Self {
        OutboxIndex {
            block_number,
            sender: sender.to_vec(),
            seq_num,
            ops: BTreeSet::new(),
        }
    }

    /// Add an operation key. Returns `false` when the key is already present (idempotent) and an
    /// error when the leaf would exceed [`MAX_OUTBOX_ENTRIES_PER_BLOCK`].
    pub fn insert(&mut self, op_key: [u8; 32]) -> Result<bool, String> {
        if self.ops.contains(&op_key) {
            return Ok(false);
        }
        if self.ops.len() >= MAX_OUTBOX_ENTRIES_PER_BLOCK {
            return Err(format!(
                "outbox: a block may record at most {MAX_OUTBOX_ENTRIES_PER_BLOCK} intents"
            ));
        }
        self.ops.insert(op_key);
        Ok(true)
    }
}

/// The operation key for `(deployer, nonce)`.
pub fn op_key(deployer: &[u8], nonce: &[u8; 32]) -> [u8; 32] {
    let deployer_len = (deployer.len() as u16).to_le_bytes();
    *Blake2b256Hash::create_many(&[OP_KEY_TAG, &deployer_len, deployer, nonce]).as_bytes()
}

/// The entry-leaf key for an operation key.
pub fn entry_key(op_key: &[u8; 32]) -> Blake2b256Hash {
    Blake2b256Hash::create_many(&[ENTRY_KEY_TAG, op_key])
}

/// The block-index-leaf key for `(block_number, sender, seq_num)`.
pub fn index_key(block_number: i64, sender: &[u8], seq_num: i64) -> Blake2b256Hash {
    let sender_len = (sender.len() as u16).to_le_bytes();
    Blake2b256Hash::create_many(&[
        INDEX_KEY_TAG,
        &block_number.to_le_bytes(),
        &sender_len,
        sender,
        &seq_num.to_le_bytes(),
    ])
}

/// Validate and canonicalise an outbox payload.
///
/// The rule mirrors `rchain_ocapn::par_value::par_to_value` **exactly**: a value that cannot cross
/// CapTP must be refused here, in consensus, rather than fail later in a worker with no state to
/// report it against. `rholang` cannot depend on `ocapn` (it is compiled for
/// `wasm32-unknown-unknown` and `ocapn` is host-only), so the rule is mirrored and a node-level
/// drift test pins the two together over a corpus and a proptest.
pub fn canonical_args(par: &Par) -> Result<Vec<u8>, String> {
    outbox_args_are_crossable(par)?;
    let canonical = canonical_payload(par);
    let bytes = <Par as Serialize<Par>>::encode(&canonical);
    if bytes.len() > MAX_OUTBOX_ARGS_BYTES {
        return Err(format!(
            "outbox: the payload is {} bytes; the limit is {MAX_OUTBOX_ARGS_BYTES}",
            bytes.len()
        ));
    }
    Ok(bytes)
}

/// Canonicalise a crossable payload: `sort_par_term` everywhere it canonicalises, plus a sorted,
/// last-wins map, because `sort_expr` preserves a map's entry order while `par_to_value` folds it
/// into a `BTreeMap`. Without this two wire spellings of one map would be two stored intents.
fn canonical_payload(par: &Par) -> Par {
    let mut out = sort_par_term(par);
    for expr in &mut out.exprs {
        canonicalise_expr(expr);
    }
    out
}

fn canonicalise_expr(expr: &mut Expr) {
    match expr {
        Expr::EList(list) => {
            for p in &mut list.ps {
                *p = canonical_payload(p);
            }
        }
        Expr::ETuple(tuple) => {
            for p in &mut tuple.ps {
                *p = canonical_payload(p);
            }
        }
        Expr::ESet(set) => {
            for p in &mut set.ps {
                *p = canonical_payload(p);
            }
        }
        Expr::EMap(map) => {
            for (k, v) in &mut map.kvs {
                *k = canonical_payload(k);
                *v = canonical_payload(v);
            }
            let key_bytes = |p: &Par| <Par as Serialize<Par>>::encode(p);
            map.kvs
                .sort_by(|a, b| key_bytes(&a.0).cmp(&key_bytes(&b.0)));
            let mut deduped: Vec<(Par, Par)> = Vec::with_capacity(map.kvs.len());
            for kv in map.kvs.drain(..) {
                if let Some(last) = deduped.last_mut() {
                    if key_bytes(&last.0) == key_bytes(&kv.0) {
                        *last = kv;
                        continue;
                    }
                }
                deduped.push(kv);
            }
            map.kvs = deduped;
        }
        _ => {}
    }
}

/// Whether `par` is a value the CapTP bridge can send. Every refusal names its reason.
pub fn outbox_args_are_crossable(par: &Par) -> Result<(), String> {
    if !par.unforgeables.is_empty() {
        return Err("outbox: an unforgeable name is a capability, not data".to_string());
    }
    if !par.bundles.is_empty() {
        return Err("outbox: a bundle is a capability, not data".to_string());
    }
    if !par.sends.is_empty()
        || !par.receives.is_empty()
        || !par.news.is_empty()
        || !par.matches.is_empty()
        || !par.connectives.is_empty()
    {
        return Err("outbox: a process has no CapTP counterpart".to_string());
    }
    match par.exprs.as_slice() {
        [] => Err("outbox: Nil has no CapTP counterpart".to_string()),
        [expr] => expr_is_crossable(expr),
        _ => Err("outbox: a parallel composition has no CapTP counterpart".to_string()),
    }
}

fn expr_is_crossable(expr: &Expr) -> Result<(), String> {
    match expr {
        Expr::GBool(_)
        | Expr::GInt(_)
        | Expr::GBigInt(_)
        | Expr::GString(_)
        | Expr::GUri(_)
        | Expr::GByteArray(_) => Ok(()),
        Expr::EList(list) => {
            if list.remainder.is_some() {
                return Err("outbox: a list with a remainder pattern cannot cross".to_string());
            }
            for p in &list.ps {
                outbox_args_are_crossable(p)?;
            }
            Ok(())
        }
        Expr::ETuple(tuple) => {
            for p in &tuple.ps {
                outbox_args_are_crossable(p)?;
            }
            Ok(())
        }
        Expr::ESet(_) => Err(
            "outbox: a set cannot cross CapTP (Syrup has no set, and a list would lose \
             order-insensitivity)"
                .to_string(),
        ),
        Expr::EMap(map) => {
            if map.remainder.is_some() {
                return Err("outbox: a map with a remainder pattern cannot cross".to_string());
            }
            for (k, v) in &map.kvs {
                match k.exprs.as_slice() {
                    [Expr::GString(_)]
                        if k.unforgeables.is_empty()
                            && k.bundles.is_empty()
                            && k.sends.is_empty()
                            && k.receives.is_empty()
                            && k.news.is_empty()
                            && k.matches.is_empty()
                            && k.connectives.is_empty() => {}
                    _ => return Err("outbox: a map with a non-string key cannot cross".to_string()),
                }
                outbox_args_are_crossable(v)?;
            }
            Ok(())
        }
        _ => Err("outbox: an operator or method call is a process, not a value".to_string()),
    }
}

/// Validate a locator's shape. The worker parses it fully; consensus only refuses obvious junk and
/// bounds it so an entry leaf cannot be grown without limit.
pub fn validate_locator(locator: &str) -> Result<(), String> {
    if locator.is_empty() || locator.len() > MAX_OUTBOX_LOCATOR_BYTES {
        return Err(format!(
            "outbox: a locator must be 1..={MAX_OUTBOX_LOCATOR_BYTES} bytes"
        ));
    }
    if locator.contains('\0') {
        return Err("outbox: a locator may not contain NUL".to_string());
    }
    if !locator.starts_with("ocapn://") || !locator.contains("/s/") {
        return Err(
            "outbox: a locator must be an ocapn:// sturdyref URI with a /s/ swiss num".to_string(),
        );
    }
    Ok(())
}

/// Validate a method name.
pub fn validate_method(method: &str) -> Result<(), String> {
    if method.is_empty() || method.len() > MAX_OUTBOX_METHOD_BYTES || method.contains('\0') {
        return Err(format!(
            "outbox: a method must be 1..={MAX_OUTBOX_METHOD_BYTES} bytes and contain no NUL"
        ));
    }
    Ok(())
}

/// Validate a block sender key for an index leaf.
pub fn validate_sender(sender: &[u8]) -> Result<(), String> {
    if sender.is_empty() || sender.len() > MAX_OUTBOX_SENDER_BYTES {
        return Err(format!(
            "outbox: a block sender must be 1..={MAX_OUTBOX_SENDER_BYTES} bytes"
        ));
    }
    Ok(())
}

/// Canonically encode an entry leaf.
pub fn encode_entry(entry: &OutboxEntry) -> Vec<u8> {
    let mut out = Vec::with_capacity(
        2 + 32 + 8 + 2 + entry.locator.len() + 2 + entry.method.len() + 4 + entry.args.len(),
    );
    out.push(ENTRY_TAG);
    out.push(FORMAT_VERSION);
    out.extend_from_slice(&entry.op_key);
    out.extend_from_slice(&entry.enqueued_height.to_le_bytes());
    out.extend_from_slice(&(entry.locator.len() as u16).to_le_bytes());
    out.extend_from_slice(entry.locator.as_bytes());
    out.extend_from_slice(&(entry.method.len() as u16).to_le_bytes());
    out.extend_from_slice(entry.method.as_bytes());
    out.extend_from_slice(&(entry.args.len() as u32).to_le_bytes());
    out.extend_from_slice(&entry.args);
    out
}

/// Decode an entry leaf, refusing one whose identity is not `expected_op_key`.
pub fn decode_entry(bytes: &[u8], expected_op_key: &[u8; 32]) -> Result<OutboxEntry, String> {
    if bytes.len() > MAX_OUTBOX_ENTRY_BYTES {
        return Err(format!(
            "outbox: an entry leaf is {} bytes; the limit is {MAX_OUTBOX_ENTRY_BYTES}",
            bytes.len()
        ));
    }
    let mut r = Reader::new(bytes);
    if r.u8()? != ENTRY_TAG {
        return Err("outbox: not an entry leaf".to_string());
    }
    if r.u8()? != FORMAT_VERSION {
        return Err("outbox: unsupported entry-leaf version".to_string());
    }
    let op_key = r.array32()?;
    if &op_key != expected_op_key {
        return Err("outbox: the entry leaf's operation key does not match its key".to_string());
    }
    let enqueued_height = r.i64()?;
    let locator = r.string(MAX_OUTBOX_LOCATOR_BYTES)?;
    let method = r.string(MAX_OUTBOX_METHOD_BYTES)?;
    let args = r.bytes(MAX_OUTBOX_ARGS_BYTES)?;
    if !r.done() {
        return Err("outbox: the entry leaf has trailing bytes".to_string());
    }
    let entry = OutboxEntry {
        op_key,
        enqueued_height,
        locator,
        method,
        args,
    };
    // Reject a non-canonical payload: the stored bytes must be the canonical encoding of the value
    // that decodes from them, so two encodings of one intent cannot both exist.
    let par = <Par as Serialize<Par>>::decode(&entry.args)
        .map_err(|e| format!("outbox: the payload does not decode: {e}"))?;
    if canonical_args(&par)? != entry.args {
        return Err("outbox: the payload is not canonically encoded".to_string());
    }
    Ok(entry)
}

/// Canonically encode an index leaf.
pub fn encode_index(index: &OutboxIndex) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + 8 + 2 + index.sender.len() + 8 + 2 + 32 * index.ops.len());
    out.push(INDEX_TAG);
    out.push(FORMAT_VERSION);
    out.extend_from_slice(&index.block_number.to_le_bytes());
    out.extend_from_slice(&(index.sender.len() as u16).to_le_bytes());
    out.extend_from_slice(&index.sender);
    out.extend_from_slice(&index.seq_num.to_le_bytes());
    out.extend_from_slice(&(index.ops.len() as u16).to_le_bytes());
    for op in &index.ops {
        out.extend_from_slice(op);
    }
    out
}

/// Decode an index leaf, refusing one whose identity is not `(height, sender, seq)`.
pub fn decode_index(
    bytes: &[u8],
    block_number: i64,
    sender: &[u8],
    seq_num: i64,
) -> Result<OutboxIndex, String> {
    if bytes.len() > MAX_OUTBOX_INDEX_BYTES {
        return Err(format!(
            "outbox: an index leaf is {} bytes; the limit is {MAX_OUTBOX_INDEX_BYTES}",
            bytes.len()
        ));
    }
    let mut r = Reader::new(bytes);
    if r.u8()? != INDEX_TAG {
        return Err("outbox: not an index leaf".to_string());
    }
    if r.u8()? != FORMAT_VERSION {
        return Err("outbox: unsupported index-leaf version".to_string());
    }
    let height = r.i64()?;
    let leaf_sender = r.u16_bytes(MAX_OUTBOX_SENDER_BYTES)?;
    let seq = r.i64()?;
    if height != block_number || leaf_sender != sender || seq != seq_num {
        return Err("outbox: the index leaf's block identity does not match its key".to_string());
    }
    let count = r.u16()? as usize;
    if count > MAX_OUTBOX_ENTRIES_PER_BLOCK {
        return Err(format!(
            "outbox: an index leaf lists {count} intents; the limit is {MAX_OUTBOX_ENTRIES_PER_BLOCK}"
        ));
    }
    let mut ops = BTreeSet::new();
    for _ in 0..count {
        ops.insert(r.array32()?);
    }
    if !r.done() {
        return Err("outbox: the index leaf has trailing bytes".to_string());
    }
    if ops.len() != count {
        return Err("outbox: the index leaf repeats an operation key".to_string());
    }
    let index = OutboxIndex {
        block_number,
        sender: sender.to_vec(),
        seq_num,
        ops,
    };
    if encode_index(&index) != bytes {
        return Err("outbox: the index leaf is not canonically encoded".to_string());
    }
    Ok(index)
}

/// A request to record one intent, resolved against the block it executes in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxEnqueueRequest {
    /// The deployer id binding; scopes the nonce.
    pub deployer: Vec<u8>,
    /// The caller-supplied 32-byte operation nonce.
    pub nonce: [u8; 32],
    pub locator: String,
    pub method: String,
    /// Canonical `Par` payload, already validated by [`canonical_args`].
    pub args: Vec<u8>,
    pub block_number: i64,
    pub sender: Vec<u8>,
    pub seq_num: i64,
}

/// What [`OutboxPlan`] decided, before anything is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutboxDecision {
    /// A new intent: write the entry leaf and the rewritten block index leaf.
    Commit {
        entry: OutboxEntry,
        index: OutboxIndex,
    },
    /// The operation key already names exactly this intent. No write.
    Duplicate { enqueued_height: i64 },
    /// The request is refused; the reason is safe to reply to the caller. No write.
    Refused(String),
}

/// The result of planning one enqueue: the decision plus the exact byte length of the reads and
/// writes it would cost. The caller charges `cost_len` **before** applying.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxPlan {
    pub op_key: [u8; 32],
    pub cost_len: usize,
    pub decision: OutboxDecision,
}

/// A strict, bounds-checked reader for the leaf encodings. Every length is checked against a
/// caller-supplied maximum **before** it is used to slice or allocate.
struct Reader<'a> {
    bytes: &'a [u8],
    off: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Reader { bytes, off: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .off
            .checked_add(n)
            .ok_or_else(|| "outbox: offset overflow".to_string())?;
        if end > self.bytes.len() {
            return Err("outbox: leaf truncated".to_string());
        }
        let slice = &self.bytes[self.off..end];
        self.off = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, String> {
        let s = self.take(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }

    fn i64(&mut self) -> Result<i64, String> {
        let s = self.take(8)?;
        let mut b = [0u8; 8];
        b.copy_from_slice(s);
        Ok(i64::from_le_bytes(b))
    }

    fn array32(&mut self) -> Result<[u8; 32], String> {
        let mut out = [0u8; 32];
        out.copy_from_slice(self.take(32)?);
        Ok(out)
    }

    fn bytes(&mut self, max: usize) -> Result<Vec<u8>, String> {
        let l = self.take(4)?;
        let len = usize::try_from(u32::from_le_bytes([l[0], l[1], l[2], l[3]]))
            .map_err(|_| "outbox: length does not fit usize".to_string())?;
        if len > max {
            return Err(format!(
                "outbox: a field is {len} bytes; the limit is {max}"
            ));
        }
        Ok(self.take(len)?.to_vec())
    }

    fn string(&mut self, max: usize) -> Result<String, String> {
        let len = self.u16()? as usize;
        if len > max {
            return Err(format!(
                "outbox: a field is {len} bytes; the limit is {max}"
            ));
        }
        String::from_utf8(self.take(len)?.to_vec())
            .map_err(|_| "outbox: a field is not UTF-8".to_string())
    }

    fn u16_bytes(&mut self, max: usize) -> Result<Vec<u8>, String> {
        let len = self.u16()? as usize;
        if len > max {
            return Err(format!(
                "outbox: a field is {len} bytes; the limit is {max}"
            ));
        }
        Ok(self.take(len)?.to_vec())
    }

    fn done(&self) -> bool {
        self.off == self.bytes.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rchain_models::ast::{Bundle, EList, ETuple, ParMap, ParSet, Send};

    fn ground(expr: Expr) -> Par {
        Par {
            exprs: vec![expr],
            ..Default::default()
        }
    }

    fn args_of(expr: Expr) -> Vec<u8> {
        canonical_args(&ground(expr)).expect("a ground value crosses")
    }

    fn entry() -> OutboxEntry {
        OutboxEntry {
            op_key: [7u8; 32],
            enqueued_height: 42,
            locator: "ocapn://peer.tcp-testing-only?host=127.0.0.1&port=22046/s/AAAA".to_string(),
            method: "apply".to_string(),
            args: args_of(Expr::GInt(5)),
        }
    }

    #[test]
    fn an_entry_round_trips_and_refuses_a_foreign_key() {
        let e = entry();
        let bytes = encode_entry(&e);
        assert_eq!(decode_entry(&bytes, &e.op_key).unwrap(), e);
        assert!(decode_entry(&bytes, &[8u8; 32]).is_err());
    }

    #[test]
    fn an_entry_refuses_trailing_bytes_and_a_foreign_tag() {
        let e = entry();
        let mut bytes = encode_entry(&e);
        bytes.push(0);
        assert!(decode_entry(&bytes, &e.op_key).is_err());

        bytes = encode_entry(&e);
        bytes[0] = INDEX_TAG;
        assert!(decode_entry(&bytes, &e.op_key).is_err());
    }

    #[test]
    fn an_entry_refuses_an_over_bound_field_without_allocating_it() {
        let mut e = entry();
        e.locator = "x".repeat(MAX_OUTBOX_LOCATOR_BYTES + 1);
        let bytes = encode_entry(&e);
        assert!(decode_entry(&bytes, &e.op_key).is_err());

        let mut e = entry();
        e.args = vec![0u8; MAX_OUTBOX_ARGS_BYTES + 1];
        let bytes = encode_entry(&e);
        assert!(decode_entry(&bytes, &e.op_key).is_err());
    }

    #[test]
    fn the_index_is_sorted_deduplicated_and_caps_a_block() {
        let mut index = OutboxIndex::new(1, b"validator", 9);
        let mut last = None;
        for i in 0..MAX_OUTBOX_ENTRIES_PER_BLOCK {
            let key = [i as u8; 32];
            assert!(index.insert(key).unwrap());
            assert!(!index.insert(key).unwrap(), "duplicate insert");
            if let Some(previous) = last {
                assert!(previous < key || key == previous);
            }
            last = Some(key);
        }
        assert!(index.insert([200u8; 32]).is_err());
        let bytes = encode_index(&index);
        assert_eq!(decode_index(&bytes, 1, b"validator", 9).unwrap(), index);
        assert!(decode_index(&bytes, 2, b"validator", 9).is_err());
    }

    #[test]
    fn keys_are_domain_separated_and_block_identified() {
        let nonce = [3u8; 32];
        assert_ne!(op_key(b"alice", &nonce), op_key(b"bob", &nonce));
        assert_ne!(op_key(b"alice", &nonce), op_key(b"alice", &[4u8; 32]));
        assert_ne!(
            entry_key(&op_key(b"alice", &nonce)),
            index_key(1, b"alice", 2)
        );
        assert_ne!(index_key(1, b"alice", 2), index_key(2, b"alice", 2));
        assert_ne!(index_key(1, b"alice", 2), index_key(1, b"bob", 2));
        assert_ne!(index_key(1, b"alice", 2), index_key(1, b"alice", 3));
    }

    #[test]
    fn the_crossable_rule_names_each_refusal() {
        // Accepted shapes.
        assert!(canonical_args(&ground(Expr::GBool(true))).is_ok());
        assert!(canonical_args(&ground(Expr::GString("x".into()))).is_ok());
        assert!(canonical_args(&ground(Expr::GUri("rho:x".into()))).is_ok());
        assert!(canonical_args(&ground(Expr::GByteArray(vec![1, 2]))).is_ok());
        assert!(canonical_args(&ground(Expr::EList(EList {
            ps: vec![ground(Expr::GInt(1))],
            ..Default::default()
        })))
        .is_ok());
        assert!(canonical_args(&ground(Expr::ETuple(ETuple {
            ps: vec![ground(Expr::GInt(1)), ground(Expr::GString("y".into()))],
            ..Default::default()
        })))
        .is_ok());
        assert!(canonical_args(&ground(Expr::EMap(ParMap {
            kvs: vec![(ground(Expr::GString("k".into())), ground(Expr::GInt(1)))],
            ..Default::default()
        })))
        .is_ok());

        // Refused shapes, each with its own reason.
        assert!(canonical_args(&Par::default()).unwrap_err().contains("Nil"));
        assert!(canonical_args(&Par {
            exprs: vec![Expr::GInt(1), Expr::GInt(2)],
            ..Default::default()
        })
        .unwrap_err()
        .contains("parallel composition"));
        assert!(canonical_args(&Par {
            unforgeables: vec![rchain_models::ast::GUnforgeable::GSysAuthToken],
            ..Default::default()
        })
        .unwrap_err()
        .contains("unforgeable name"));
        assert!(canonical_args(&Par {
            bundles: vec![Bundle {
                body: Box::new(Par::default()),
                write_flag: false,
                read_flag: false,
            }],
            ..Default::default()
        })
        .unwrap_err()
        .contains("bundle"));
        assert!(canonical_args(&Par {
            sends: vec![Send {
                chan: Box::new(Par::default()),
                data: Vec::new(),
                persistent: false,
                ..Default::default()
            }],
            ..Default::default()
        })
        .unwrap_err()
        .contains("process"));
        assert!(canonical_args(&ground(Expr::ESet(ParSet {
            ps: vec![ground(Expr::GInt(1))],
            ..Default::default()
        })))
        .unwrap_err()
        .contains("set"));
        assert!(canonical_args(&ground(Expr::EList(EList {
            ps: Vec::new(),
            remainder: Some(Box::new(rchain_models::ast::Var::Wildcard)),
            ..Default::default()
        })))
        .unwrap_err()
        .contains("remainder"));
        assert!(canonical_args(&ground(Expr::EMap(ParMap {
            kvs: vec![(ground(Expr::GInt(1)), ground(Expr::GInt(2)))],
            ..Default::default()
        })))
        .unwrap_err()
        .contains("non-string key"));
        assert!(
            canonical_args(&ground(Expr::ENot(Box::new(ground(Expr::GBool(true))))))
                .unwrap_err()
                .contains("operator")
        );
    }

    #[test]
    fn canonical_args_sorts_a_map_and_is_stable() {
        let pair = |k: &str, v: i64| (ground(Expr::GString(k.into())), ground(Expr::GInt(v)));
        let forward = ground(Expr::EMap(ParMap {
            kvs: vec![pair("a", 1), pair("b", 2)],
            ..Default::default()
        }));
        let backward = ground(Expr::EMap(ParMap {
            kvs: vec![pair("b", 2), pair("a", 1)],
            ..Default::default()
        }));
        assert_eq!(
            canonical_args(&forward).unwrap(),
            canonical_args(&backward).unwrap()
        );
        assert_eq!(
            canonical_args(&forward).unwrap(),
            canonical_args(&forward).unwrap()
        );
    }
}
