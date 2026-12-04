import Mathlib.Logic.Function.Basic

/-!
# Law 101 — a verified sync answer is peer-independent

**The change this law covers.** The 2026-11-14 sync redesign asks more than one peer for the same
block or state page (`casper/src/protocol/comm_util.rs::request_lfs_block_from`,
`casper/src/engine/lfs_tuple_space_requester.rs::request_next`). A page or a block is
content-addressed: the walk's acceptance rule is that the body hashes to the key it was requested
under (`validate_received_block`, `validate_state_items`). The law says that rule makes the answer
**interchangeable across peers**, that the announcing peer is not an input to acceptance, that a
hedge is a stutter on the give-up measure (`Rchain.Sync.Walk`'s `finished`), and that the redundant
fetch is bounded by a per-key fan-out. It also says **a member answers only for a root it holds**:
an empty state page is a valid end-of-walk answer only when the consumer already holds the requested
root, so a multi-shard member that does not own a root cannot end another shard's walk with a 0-item
page (D-3, live join 2026-12-03).

**What it does not claim.** It does not claim answers arrive, that any peer is honest, or that the
hash is collision-free. Injectivity of the hash is a **hypothesis** (`hcf`), the same assumption Law
19 makes about `blake2b256`; the register's axiom accounting records that it is assumed here rather
than proved. `hedging_is_a_stutter` is about the measure, not about liveness: whether a second peer
answers is a question for Law 69's fairness hypotheses. The page model does not prove the
traversal's first-page invariant (an ordinary export starts at the root node); that is the
exporter's own check, exercised by `validate_state_items`.

**Why it is not vacuous.** Delete injectivity and `any_verified_answer_is_the_answer` is false;
make acceptance depend on the peer and `peer_is_not_an_input` is false; make the hedge advance
`finished` and `hedging_is_a_stutter` is false. Make `servePage` answer `some []` for an unheld root
and `a_member_without_the_root_answers_nothing` fails; drop the `isEmpty` guard and
`an_empty_page_without_the_root_is_not_an_answer` fails. Each has a Rust witness named in the
register row.
-/

namespace Rchain

namespace Sync
namespace Redundancy

/-- One answer to a sync request: the body, the key it was requested under, and the peer that sent
    it. The Rust's `BlockMessage` and `StoreItemsMessage` carry the first two; the third is transport
    metadata the walk may log but never compares. -/
structure Answer (Body Key Peer : Type) where
  body : Body
  key : Key
  peer : Peer

/-- **The walk's only acceptance rule.** A body is accepted for a key when the content hash of the
    body is that key — `validate_received_block` re-hashes a block, and `validate_state_items`
    checks every page node against its hash (Law 70). -/
def Verified {Body Key Peer : Type} (hash : Body → Key) (a : Answer Body Key Peer) : Prop :=
  hash a.body = a.key

/-- **Law 101a.** Two verified answers for one key carry the same body, so which peer answered
    cannot change the value the walk imports. Injectivity of the hash is the hypothesis; the
    register records it as assumed, not proved. -/
theorem any_verified_answer_is_the_answer
    {Body Key Peer : Type} (hash : Body → Key) (hcf : Function.Injective hash)
    (a b : Answer Body Key Peer) (ha : Verified hash a) (hb : Verified hash b)
    (hk : a.key = b.key) : a.body = b.body := by
  apply hcf
  rw [ha, hb, hk]

/-- **Law 101b.** The announcing peer is not an input to acceptance: rewriting the peer field
    leaves `Verified` untouched. -/
theorem peer_is_not_an_input
    {Body Key Peer : Type} (hash : Body → Key) (a : Answer Body Key Peer) (q : Peer) :
    Verified hash a ↔ Verified hash { a with peer := q } :=
  Iff.rfl

/-- A hedge: one extra request for an outstanding key. It completes no key of its own, so it leaves
    the walk's completed measure exactly where it was. -/
def hedge {Peer : Type} (finished : Nat) (_peer : Peer) : Nat := finished

/-- **Law 101c.** A hedge is a **stutter** on `Rchain.Sync.Walk`'s completed measure, which is why
    adding redundancy cannot break Law 69's give-up rule: pacing is counted in completed keys, not
    in requests. -/
theorem hedging_is_a_stutter {Peer : Type} (finished : Nat) (peer : Peer) :
    hedge finished peer = finished :=
  rfl

/-- **A state-page request names a root, and a member can only answer for a root it holds.** The
    multi-shard node fans this message out to every member; an exporter asked for a root it does not
    hold has no nodes to return, and `sequential_export` reads that as the absence of a state — an
    **empty page**. To the consumer an empty page is indistinguishable from the end of the walk, so
    a member that answers for a foreign root would end another shard's walk with nothing imported.
    The member's answer is therefore `none`, not an empty page (D-3, live join 2026-12-03). -/
def servePage {Key Body : Type} (holds : Key → Bool) (page : Key → List (Key × Body))
    (root : Key) : Option (List (Key × Body)) :=
  if holds root then some (page root) else none

/-- **Law 101e — a member that does not hold the requested root answers nothing.** The refusal is
    the point: replacing it with `some []` is the defect that made a cold joiner mark the chunk done
    over an unimported state. -/
theorem a_member_without_the_root_answers_nothing {Key Body : Type}
    (holds : Key → Bool) (page : Key → List (Key × Body)) (root : Key)
    (h : holds root = false) : servePage holds page root = none := by
  simp [servePage, h]

/-- **The walk's page-acceptance rule.** A non-empty page is checked item by item (`itemOk` is the
    content-hash check); the first page of a real walk carries the root node, so the check binds it
    to the requested root. An **empty** page completes the walk only when the requested root is
    already held locally — the consumer's own guard (`lfs_tuple_space_requester.rs`). -/
def pageAccept {Key Body : Type} (itemOk : Key → Body → Bool) (rootHeld : Bool)
    (items : List (Key × Body)) : Bool :=
  if items.isEmpty then rootHeld else items.all (fun p => itemOk p.1 p.2)

/-- **Law 101f — an empty page with no held root is not an answer.** A non-owning member's empty
    page cannot end the walk: the chunk stays outstanding until the owning member's page lands. -/
theorem an_empty_page_without_the_root_is_not_an_answer {Body Key : Type}
    (itemOk : Key → Body → Bool) : pageAccept itemOk false [] = false := by
  simp [pageAccept]

/-- **Law 101g — an empty page with the held root is the end of the walk**, so the guard does not
    prevent completion. Together with 101f this pins both directions. -/
theorem an_empty_page_with_the_root_ends_the_walk {Body Key : Type}
    (itemOk : Key → Body → Bool) : pageAccept itemOk true [] = true := by
  simp [pageAccept]

/-- The per-key in-flight set, bounded by the configured fan-out. -/
def inFlight (fanout asked : Nat) : Nat := min fanout asked

/-- **Law 101d.** The redundant fetch is bounded: no key has more requests in flight than the
    fan-out. The Rust's `LFS_BLOCK_FANOUT` / `LFS_PAGE_FANOUT` are the constant, and the per-key
    request log excludes peers already asked. -/
theorem hedging_is_bounded (fanout asked : Nat) :
    inFlight fanout asked ≤ fanout :=
  Nat.min_le_left _ _

end Redundancy
end Sync

end Rchain
