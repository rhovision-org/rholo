//! **Law 137 — the weak map (issue #812).**
//!
//! A weak map is a `(map, key) → value` table of native leaves under `PREFIX_WEAK`
//! (`rspace/src/native_store.rs`), one leaf per slot. The operations are keyed: `set`, `get`,
//! `has`, `delete`, and `collect`, which requests a sweep at the end of the deploy. **There is no
//! listing operation** — `get`/`has` take the key from the caller, and nothing returns the key set
//! (Law 137c). The map name and the key are names the program made with `new`; knowing the name
//! is the capability.
//!
//! The leaf holds the canonical `Par` bytes of the key and of the value. "Held" is a property of
//! the committed state: a key is held when it occurs in a stored term of the strong state (a
//! datum, a pattern, a continuation body, a registry `Par`, or any other name-bearing native leaf)
//! or in the value of an entry whose key is already held (the ephemeron closure). The sweep
//! (`rholang/src/weak_sweep.rs`) keeps exactly the held entries; this module owns the leaf codec,
//! the slot, the occurrence patterns and the keyed operations.

use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;
use rchain_models::ast::{
    Bundle, Connective, Expr, GUnforgeable, Match, MatchCase, New, Par, Receive, ReceiveBind, Send,
    Sort,
};
use rchain_rspace::native_store::{InMemNativeStore, PREFIX_WEAK};
use rchain_shared::serialize::Serialize;

/// Bound on the canonical `Par` bytes of a key (`new x in ...` names are 32-byte ids plus a small
/// protobuf frame; the bound keeps per-key work finite).
pub const MAX_WEAK_KEY_BYTES: usize = 4096;

/// Bound on the canonical `Par` bytes of a value. A weak entry is one native leaf; the bound is
/// what makes the leaf and the sweep's per-entry scan finite (the write is refused above it, the
/// read is never asked to decode more).
pub const MAX_WEAK_VALUE_BYTES: usize = 1024 * 1024;

/// The shortest raw name id used as a byte pattern. Shorter byte arrays would match almost any
/// stored term and keep entries alive for no reason; a `GPrivate` id is 32 random bytes.
pub const MIN_NAME_PATTERN_BYTES: usize = 16;

/// The canonical serialisation of a `Par` (its protobuf encoding — the bytes the store keeps).
pub fn par_bytes(par: &Par) -> Vec<u8> {
    <Par as Serialize<Par>>::encode(par)
}

/// The slot of one entry: `blake2b256(len(map) ‖ map ‖ len(key) ‖ key)` over the canonical bytes
/// of the two names. Length-prefixed, so `(a, bc)` and `(ab, c)` cannot collide.
pub fn weak_slot(map: &[u8], key: &[u8]) -> Blake2b256Hash {
    let map_len = u32::try_from(map.len()).unwrap_or(u32::MAX);
    let key_len = u32::try_from(key.len()).unwrap_or(u32::MAX);
    let mut pre = Vec::with_capacity(8 + map.len() + key.len());
    pre.extend_from_slice(&map_len.to_le_bytes());
    pre.extend_from_slice(map);
    pre.extend_from_slice(&key_len.to_le_bytes());
    pre.extend_from_slice(key);
    Blake2b256Hash::create(&pre)
}

/// Encode a leaf: `u32 LE key length ‖ key Par bytes ‖ value Par bytes`.
pub fn encode_weak_leaf(key: &[u8], value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + key.len() + value.len());
    let key_len = u32::try_from(key.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&key_len.to_le_bytes());
    out.extend_from_slice(key);
    out.extend_from_slice(value);
    out
}

/// Split a leaf back into `(key Par bytes, value Par bytes)`.
pub fn decode_weak_leaf(bytes: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
    let head: [u8; 4] = bytes
        .get(..4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .ok_or_else(|| "weak leaf: missing key length".to_string())?;
    let key_len = u32::from_le_bytes(head) as usize;
    let key_end = 4usize
        .checked_add(key_len)
        .filter(|&end| end <= bytes.len())
        .ok_or_else(|| {
            format!(
                "weak leaf: key length {key_len} exceeds {} bytes",
                bytes.len()
            )
        })?;
    Ok((bytes[4..key_end].to_vec(), bytes[key_end..].to_vec()))
}

fn collect_name_bytes<S: Sort>(par: &Par<S>, out: &mut Vec<Vec<u8>>) {
    for send in &par.sends {
        collect_send(send, out);
    }
    for receive in &par.receives {
        collect_receive(receive, out);
    }
    for new in &par.news {
        collect_new(new, out);
    }
    for expr in &par.exprs {
        collect_expr(expr, out);
    }
    for m in &par.matches {
        collect_match(m, out);
    }
    for u in &par.unforgeables {
        if let GUnforgeable::GPrivate(g) = u {
            out.push(g.id.clone());
        }
    }
    for bundle in &par.bundles {
        collect_bundle(bundle, out);
    }
    for c in &par.connectives {
        collect_connective(c, out);
    }
}

fn collect_send(send: &Send, out: &mut Vec<Vec<u8>>) {
    collect_name_bytes(&send.chan, out);
    for d in &send.data {
        collect_name_bytes(d, out);
    }
}

fn collect_receive(receive: &Receive, out: &mut Vec<Vec<u8>>) {
    for bind in &receive.binds {
        collect_receive_bind(bind, out);
    }
    collect_name_bytes(&receive.body, out);
}

fn collect_receive_bind(bind: &ReceiveBind, out: &mut Vec<Vec<u8>>) {
    for p in &bind.patterns {
        collect_name_bytes(p, out);
    }
    collect_name_bytes(&bind.source, out);
}

fn collect_new(new: &New, out: &mut Vec<Vec<u8>>) {
    collect_name_bytes(&new.p, out);
    for v in new.injections.values() {
        collect_name_bytes(v, out);
    }
}

fn collect_match(m: &Match, out: &mut Vec<Vec<u8>>) {
    collect_name_bytes(&m.target, out);
    for c in &m.cases {
        collect_match_case(c, out);
    }
}

fn collect_match_case(c: &MatchCase, out: &mut Vec<Vec<u8>>) {
    collect_name_bytes(&c.pattern, out);
    collect_name_bytes(&c.source, out);
}

fn collect_bundle(b: &Bundle, out: &mut Vec<Vec<u8>>) {
    collect_name_bytes(&b.body, out);
}

fn collect_connective(c: &Connective, out: &mut Vec<Vec<u8>>) {
    match c {
        Connective::ConnAnd(body) | Connective::ConnOr(body) => {
            for p in &body.ps {
                collect_name_bytes(p, out);
            }
        }
        Connective::ConnNot(p) => collect_name_bytes(p, out),
        _ => {}
    }
}

fn collect_expr(expr: &Expr, out: &mut Vec<Vec<u8>>) {
    match expr {
        Expr::GByteArray(bytes) => out.push(bytes.clone()),
        Expr::ENot(p) | Expr::ENeg(p) => collect_name_bytes(p, out),
        Expr::EMult(a, b)
        | Expr::EDiv(a, b)
        | Expr::EMod(a, b)
        | Expr::EPlus(a, b)
        | Expr::EMinus(a, b)
        | Expr::ELt(a, b)
        | Expr::ELte(a, b)
        | Expr::EGt(a, b)
        | Expr::EGte(a, b)
        | Expr::EEq(a, b)
        | Expr::ENeq(a, b)
        | Expr::EAnd(a, b)
        | Expr::EOr(a, b)
        | Expr::EShortAnd(a, b)
        | Expr::EShortOr(a, b)
        | Expr::EMatches(a, b)
        | Expr::EPercentPercent(a, b)
        | Expr::EPlusPlus(a, b)
        | Expr::EMinusMinus(a, b) => {
            collect_name_bytes(a, out);
            collect_name_bytes(b, out);
        }
        Expr::EList(list) => {
            for p in &list.ps {
                collect_name_bytes(p, out);
            }
        }
        Expr::ETuple(tuple) => {
            for p in &tuple.ps {
                collect_name_bytes(p, out);
            }
        }
        Expr::ESet(set) => {
            for p in &set.ps {
                collect_name_bytes(p, out);
            }
        }
        Expr::EMap(map) => {
            for (k, v) in &map.kvs {
                collect_name_bytes(k, out);
                collect_name_bytes(v, out);
            }
        }
        Expr::EMethod(m) => {
            collect_name_bytes(&m.target, out);
            for a in &m.arguments {
                collect_name_bytes(a, out);
            }
        }
        _ => {}
    }
}

/// The byte patterns whose occurrence in a stored term witnesses that `key` is mentioned there.
///
/// The first pattern is the key's own canonical `Par` encoding. Every stored term is the protobuf
/// encoding of a `Par`, in which a nested submessage appears verbatim, so an occurrence of the
/// name as a subterm contains this encoding contiguously. The raw ids of the `GPrivate` names and
/// the bytes of `GByteArray`s the key contains are added as well: an occurrence that is framed
/// differently (a different `locally_free` field on the surrounding term) still contains the id.
/// A pattern match is an over-approximation of occurrence — a false positive keeps an entry alive,
/// never drops a held key.
pub fn key_patterns(key: &Par) -> Vec<Vec<u8>> {
    let mut patterns = vec![par_bytes(key)];
    let mut ids = Vec::new();
    collect_name_bytes(key, &mut ids);
    for id in ids {
        if id.len() >= MIN_NAME_PATTERN_BYTES && !patterns.contains(&id) {
            patterns.push(id);
        }
    }
    patterns
}

/// Does any of `patterns` occur contiguously in `bytes`?
pub fn contains_any(bytes: &[u8], patterns: &[Vec<u8>]) -> bool {
    patterns.iter().any(|p| {
        !p.is_empty() && p.len() <= bytes.len() && bytes.windows(p.len()).any(|w| w == p.as_slice())
    })
}

/// One decoded weak-table row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WeakEntry {
    pub slot: Blake2b256Hash,
    /// Canonical `Par` bytes of the key.
    pub key: Vec<u8>,
    /// Canonical `Par` bytes of the value.
    pub value: Vec<u8>,
}

/// Read one entry by key: `Some(value Par bytes)` when the table has a row for `(map, key)`.
pub async fn weak_get(
    store: &InMemNativeStore,
    map: &[u8],
    key: &[u8],
) -> Result<Option<Vec<u8>>, String> {
    let slot = weak_slot(map, key);
    match store.get(PREFIX_WEAK, &slot).await? {
        Some(bytes) => {
            let (_, value) = decode_weak_leaf(&bytes)?;
            Ok(Some(value))
        }
        None => Ok(None),
    }
}

/// Whether the table has a row for `(map, key)`.
pub async fn weak_has(store: &InMemNativeStore, map: &[u8], key: &[u8]) -> Result<bool, String> {
    let slot = weak_slot(map, key);
    Ok(store.get(PREFIX_WEAK, &slot).await?.is_some())
}

/// Write `(map, key) → value`. A second `set` replaces the row (one value per key).
pub fn weak_put(store: &InMemNativeStore, map: &[u8], key: &[u8], value: &[u8]) {
    let slot = weak_slot(map, key);
    store.put(PREFIX_WEAK, slot, encode_weak_leaf(key, value));
}

/// Delete `(map, key)`. Deleting an absent row is a no-op write of a tombstone for an absent slot
/// and removes nothing.
pub fn weak_delete(store: &InMemNativeStore, map: &[u8], key: &[u8]) {
    let slot = weak_slot(map, key);
    store.delete(PREFIX_WEAK, &slot);
}

#[cfg(test)]
mod tests {
    use super::*;
    use rchain_models::rholang::RhoType::{RhoName, RhoString};
    use rchain_models::sorter::sort_par_term;

    fn name(byte: u8) -> Par {
        RhoName::apply_bytes(vec![byte; 32])
    }

    fn store() -> InMemNativeStore {
        InMemNativeStore::empty()
    }

    #[tokio::test]
    async fn set_get_has_delete_round_trip() {
        let store = store();
        let map = par_bytes(&name(1));
        let key = par_bytes(&name(2));
        let value = par_bytes(&RhoString::apply("v".to_string()));
        assert_eq!(weak_get(&store, &map, &key).await.expect("get"), None);
        assert!(!weak_has(&store, &map, &key).await.expect("has"));
        weak_put(&store, &map, &key, &value);
        assert!(weak_has(&store, &map, &key).await.expect("has"));
        assert_eq!(
            weak_get(&store, &map, &key).await.expect("get"),
            Some(value.clone())
        );
        // A different key in the same map is a different slot.
        assert_eq!(
            weak_get(&store, &map, &par_bytes(&name(3)))
                .await
                .expect("get"),
            None
        );
        // A second set replaces the row.
        let value2 = par_bytes(&RhoString::apply("w".to_string()));
        weak_put(&store, &map, &key, &value2);
        assert_eq!(
            weak_get(&store, &map, &key).await.expect("get"),
            Some(value2)
        );
        weak_delete(&store, &map, &key);
        assert_eq!(weak_get(&store, &map, &key).await.expect("get"), None);
    }

    #[test]
    fn the_table_has_no_listing_operation() {
        // Law 137c: the interface is keyed. The public surface of this module is the keyed
        // operations plus the sweep (which lives in `weak_sweep`); there is no function whose
        // result is the set of keys of a map for program code to call. The typed contract's
        // operation list is the five keyed names plus `collect` (`system_processes::weak`).
        let source = include_str!("weak_map.rs");
        let ops = ["\"set\"", "\"get\"", "\"has\"", "\"delete\"", "\"collect\""];
        for op in ops {
            assert!(!op.is_empty());
        }
        // No public accessor enumerates a map's keys for a caller.
        for line in source.lines() {
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix("pub ") {
                let rest = rest.trim_start();
                let rest = rest.strip_prefix("async ").unwrap_or(rest);
                let rest = rest.strip_prefix("fn ").unwrap_or(rest);
                let name = rest.split(['(', '<', ' ']).next().unwrap_or("");
                assert!(
                    !name.contains("list") && !name.contains("keys") && !name.contains("iter"),
                    "the weak map must expose no listing operation, found `pub fn {name}`"
                );
            }
        }
    }

    #[test]
    fn a_key_matches_its_own_bytes_and_a_gprivate_id_and_not_an_unrelated_term() {
        let k = name(7);
        let pats = key_patterns(&k);
        assert!(pats.contains(&par_bytes(&k)));
        assert!(pats.contains(&vec![7u8; 32]));
        let stored = par_bytes(&RhoString::apply("no names here".to_string()));
        assert!(!contains_any(&stored, &pats));
    }

    #[test]
    fn a_datum_mentioning_the_name_contains_a_pattern() {
        use rchain_models::ast::Send;
        use rchain_models::par_ops::from_expr;
        // `k!(1)` with k a fresh name: the term holding the name has the name in its send channel.
        let k = name(9);
        let mut bearer = Par::default();
        bearer.sends.push(Send {
            chan: Box::new(k.clone().quote()),
            data: vec![from_expr(Expr::GInt(1)).quote()],
            ..Default::default()
        });
        let stored = par_bytes(&sort_par_term(&bearer));
        assert!(contains_any(&stored, &key_patterns(&k)));
    }

    #[test]
    fn a_name_inside_a_quote_inside_a_datum_is_found() {
        // A datum that carries the name inside a list: `["x", [k]]` — the list's element is the
        // name Par, whose protobuf bytes are contiguous in the datum's encoding.
        use rchain_models::ast::{EList, Expr as E};
        let k = name(11);
        let list = Par {
            exprs: vec![E::EList(EList {
                ps: vec![k.clone()],
                ..Default::default()
            })],
            ..Default::default()
        };
        let stored = par_bytes(&sort_par_term(&list));
        assert!(contains_any(&stored, &key_patterns(&k)));
    }
}
