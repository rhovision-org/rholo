//! The generalized invoke leg: a canonical intent, its digest, and the participant calls.
//!
//! An invoke leg calls an ordinary Rholang contract's `prepare`/`commit`/`abort` arms. The
//! coordinator builds and signs the phase deploys; the participant contract verifies the caller's
//! signature at prepare and the coordinator's at commit. Nothing here is consensus-critical: the
//! terms are ordinary deploys and the digest is a coordinator-side canonical encoding.

use rchain_crypto::hash::blake2b256;
use rchain_models::rholang::RhoType::{RhoByteArray, RhoString};
use rchain_rholang::pretty_printer::{check_renderable, PrettyPrinter};
use rchain_shared::base16;

use super::ledger::LegRecord;

/// The domain-separation tag of a generalized intent preimage. Changing it is a protocol change,
/// not a consensus change (the preimage never enters a block; it is an argument of an ordinary
/// deploy).
pub const INTENT_TAG: &[u8] = b"rholo-general-txn-intent-v1";

/// The canonical preimage the caller signs and the coordinator signs at commit.
///
/// Length-prefixed fields keep the encoding unambiguous: `(txnId, target, resource, version, delta,
/// caller)` cannot be re-split into a different tuple. The participant contract treats the bytes as
/// opaque and hashes them; it never parses them, so the encoding lives in one place.
pub fn intent_preimage(txn_id: &[u8], leg: &LegRecord) -> Vec<u8> {
    let LegRecord::Invoke {
        shard_id,
        target,
        resource,
        expected_version,
        delta,
        caller,
        ..
    } = leg
    else {
        // The caller only asks for the preimage of an invoke leg; an escrow leg has no generalized
        // intent. An empty preimage would be a silent mismatch, so return the tag alone and let the
        // digest differ from every real intent.
        return INTENT_TAG.to_vec();
    };

    let mut out = Vec::with_capacity(INTENT_TAG.len() + 64 + target.len() + resource.len());
    out.extend_from_slice(INTENT_TAG);
    push_bytes(&mut out, txn_id);
    // The shard is part of the intent: two legs on different shards with the same target, resource
    // and delta must not share a digest (and therefore a caller signature).
    push_bytes(&mut out, shard_id.to_string().as_bytes());
    push_bytes(&mut out, target.as_bytes());
    push_bytes(&mut out, resource.as_bytes());
    out.extend_from_slice(&expected_version.to_le_bytes());
    out.extend_from_slice(&delta.to_le_bytes());
    push_bytes(&mut out, caller);
    out
}

/// `blake2b256(intent_preimage)` — the 32-byte message both signatures cover.
///
/// `blake2b256::hash` returns exactly 32 bytes by its algorithm and signature. The copy is total
/// rather than a `try_into().expect`: a fixed-size output, copied slot by slot, needs no fallible
/// conversion and has no panic path.
pub fn intent_digest(txn_id: &[u8], leg: &LegRecord) -> [u8; 32] {
    let digest = blake2b256::hash(&intent_preimage(txn_id, leg));
    let mut out = [0u8; 32];
    for (slot, byte) in out.iter_mut().zip(digest.iter()) {
        *slot = *byte;
    }
    out
}

fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(bytes);
}

fn render_string(value: &str) -> Result<String, String> {
    let par = RhoString::apply(value.to_string());
    check_renderable(&par).map_err(|e| format!("the value cannot be rendered into a term: {e}"))?;
    Ok(PrettyPrinter::new().build_string(&par))
}

fn render_bytes(value: &[u8]) -> Result<String, String> {
    let par = RhoByteArray::apply(value.to_vec());
    check_renderable(&par).map_err(|e| format!("the bytes cannot be rendered into a term: {e}"))?;
    Ok(PrettyPrinter::new().build_string(&par))
}

/// Build the phase-one call. The gate receives
/// `(arm, *deployerId, *deployId, txn, resource, expectedVersion, delta, preimage, callerPk,
/// callerSig)`. The deploy id is the reply channel; the deployer id is the coordinator's
/// authenticated identity, which the participant stores as the only key allowed to commit.
pub fn invoke_prepare_term(
    target: &str,
    txn_id: &[u8],
    resource: &str,
    expected_version: i64,
    delta: i64,
    preimage: &[u8],
    caller: &[u8],
    caller_sig: &[u8],
) -> Result<String, String> {
    let args = vec![
        render_string(&base16::encode(txn_id))?,
        render_string(resource)?,
        expected_version.to_string(),
        delta.to_string(),
        render_bytes(preimage)?,
        render_bytes(caller)?,
        render_bytes(caller_sig)?,
    ];
    gate_call(target, "prepare", &args)
}

/// Build the phase-two commit call: the txn id, the intent digest the caller authorized, and the
/// coordinator's DER signature over that digest. The remaining four data arguments are `Nil`.
pub fn invoke_commit_term(
    target: &str,
    txn_id: &[u8],
    digest: &[u8; 32],
    signature: &[u8],
) -> Result<String, String> {
    let args = vec![
        render_string(&base16::encode(txn_id))?,
        render_bytes(digest)?,
        render_bytes(signature)?,
        "Nil".to_string(),
        "Nil".to_string(),
        "Nil".to_string(),
        "Nil".to_string(),
    ];
    gate_call(target, "commit", &args)
}

/// Build the phase-two abort call. The participant clears only its matching reservation.
pub fn invoke_abort_term(target: &str, txn_id: &[u8]) -> Result<String, String> {
    let args = vec![
        render_string(&base16::encode(txn_id))?,
        "Nil".to_string(),
        "Nil".to_string(),
        "Nil".to_string(),
        "Nil".to_string(),
        "Nil".to_string(),
        "Nil".to_string(),
    ];
    gate_call(target, "abort", &args)
}

/// Build a read call (used by tests and operators, not by the transaction coordinator).
pub fn invoke_read_term(target: &str, resource: &str) -> Result<String, String> {
    let args = vec![
        render_string(resource)?,
        "Nil".to_string(),
        "Nil".to_string(),
        "Nil".to_string(),
        "Nil".to_string(),
        "Nil".to_string(),
        "Nil".to_string(),
    ];
    gate_call(target, "read", &args)
}

fn gate_call(target: &str, arm: &str, args: &[String]) -> Result<String, String> {
    let uri = render_string(target)?;
    let arm = render_string(arm)?;
    Ok(format!(
        "new lookup(`rho:registry:lookup`), deployId(`rho:rchain:deployId`), \
             deployerId(`rho:rchain:deployerId`), cap in {{ \
           lookup!({uri}, *cap) | \
           for (@(_, gate) <- cap) {{ @gate!({arm}, *deployerId, *deployId, {}) }} \
         }}",
        args.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rchain_shared::refined::ShardId;

    fn invoke_leg() -> LegRecord {
        LegRecord::Invoke {
            shard_id: ShardId::try_from("/root".to_string()).unwrap(),
            target: "rho:id:thegate".to_string(),
            resource: "counter".to_string(),
            expected_version: 3,
            delta: -2,
            caller: vec![2u8; 33],
            caller_sig: vec![3u8; 70],
        }
    }

    #[test]
    fn the_intent_digest_is_stable_and_distinct() {
        let leg = invoke_leg();
        let digest = intent_digest(b"txn", &leg);
        assert_eq!(digest, intent_digest(b"txn", &leg));
        assert_ne!(digest, intent_digest(b"other", &leg));
        let mut changed = leg.clone();
        if let LegRecord::Invoke { delta, .. } = &mut changed {
            *delta = 2;
        }
        assert_ne!(digest, intent_digest(b"txn", &changed));
    }

    #[test]
    fn the_phase_terms_parse_and_name_the_arm() {
        let preimage = intent_preimage(b"txn", &invoke_leg());
        let prepare = invoke_prepare_term(
            "rho:id:thegate",
            b"txn",
            "counter",
            3,
            -2,
            &preimage,
            &[2u8; 33],
            &[3u8; 70],
        )
        .expect("renderable");
        rchain_rholang::normalizer::source_to_adt(&prepare).expect("prepare term must parse");
        assert!(prepare.contains("prepare"), "{prepare}");
        assert!(prepare.contains("rho:id:thegate"), "{prepare}");

        let digest = intent_digest(b"txn", &invoke_leg());
        let commit =
            invoke_commit_term("rho:id:thegate", b"txn", &digest, &[4u8; 70]).expect("renderable");
        rchain_rholang::normalizer::source_to_adt(&commit).expect("commit term must parse");
        assert!(commit.contains("commit"), "{commit}");

        let abort = invoke_abort_term("rho:id:thegate", b"txn").expect("renderable");
        rchain_rholang::normalizer::source_to_adt(&abort).expect("abort term must parse");
        assert!(abort.contains("abort"), "{abort}");
    }

    #[test]
    fn a_target_that_cannot_be_written_as_a_literal_is_refused() {
        let error = invoke_abort_term("rho:id:a\"b", b"txn").expect_err("quote is not renderable");
        assert!(error.contains("cannot be rendered"), "{error}");
    }
}
