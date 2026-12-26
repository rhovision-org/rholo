#!/usr/bin/env bash
# Audit the Rust port for type-system violations — the authoritative gate.
#
# Supersedes `audit-partiality.sh` (a candidate finder). This script *strips* `#[cfg(test)]` test
# blocks (brace-depth aware) so it classifies production vs test correctly, applies an explicit
# whitelist of justified sites, and exits non-zero when a hard violation is found.
#
# Hard violations (exit 1):
#   panic   — `.unwrap()`, `.expect(`, `panic!`, `unreachable!`, `todo!`, `unimplemented!` in
#             production code. Every site is reviewed **one by one** in `WHITELIST_PANIC`, each entry
#             keyed on the site's own text with the guard or invariant it rests on; an entry that
#             matches no site, or whose evidence has gone, is a hard failure. The rholang parser's
#             `expect(Tok::…)` method is excluded (a method, not `Result::expect`; the receiver may be
#             `self` or the parser parameter `p` inside `with_depth`).
#   unsafe  — `unsafe {` (must be zero: the crate graph is entirely safe Rust).
#   silent  — silent defaulting of a fallible numeric conversion: `try_into().unwrap()`,
#             `try_into().expect(`, `try_into().unwrap_or(`, `try_from(..).unwrap_or(`,
#             `..parse(..).unwrap_or(`. A fallible conversion must not be flattened to 0/Default.
#             **And, since 2026-10-09, an awaited fallible call whose error is erased into an
#             absence**: `.await.ok()` and `.await.unwrap_or_default()`. That shape is what the
#             failure-mode worksheet's F-U8-01 found at one store read — a `None` a caller reads as
#             "there is nothing here" when the truth is "the store could not answer" — and it was at
#             four more sites when the rule was written. It is narrow on purpose: `.ok()` and
#             `unwrap_or_default()` are common and mostly legitimate, so the *rule* is "an I/O call's
#             error erased into an absence", not "the method exists".
#   escape  — a refinement newtype surrendering its invariant. Four forms, all scoped to the files
#             that hold the refinements (`REFINEMENT_FILES`): an `impl … Deref … for`, a public tuple
#             field, a public `.get()`, and — since 2026-09-24 — a **construction** of a narrow
#             refinement that does not run its validator (`ShardId(format!(…))` in `ShardId::child`
#             before C78, `KeySegment::new` before C61). `spec/TYPE-SYSTEM.md` §1.7 is the rule; the
#             construction sites are reviewed one by one in `ESCAPE_CTOR_ALLOW`, whose entries are
#             keyed by text and each carry the guard their soundness rests on.
#   poison  — a poisoned lock recovered **without being counted**: the raw
#             `unwrap_or_else(|p| p.into_inner())` tail, `unwrap_or_else(PoisonError::into_inner)`,
#             or a same-line `Err(p) => p.into_inner()`. No allow-list, because its steady state is
#             zero sites: `shared/src/lock.rs` is the one door, and every recovery through it moves
#             `poison_recoveries()`, which `/api/status` publishes as `poisonRecoveries`. The class
#             exists because the two states are indistinguishable to a reader — a node that has
#             recovered from a panic inside a store lock and one that has never panicked both print
#             a number, and until 2026-10-09 the first printed 0 (C253 E2). A raw recovery is
#             *deliberate* here (the guard is still handed back; see the module's docs) — what the
#             class forbids is a deliberate recovery that says nothing.
#
#   discard — a value handed to a channel with the outcome thrown away: `let _ = tx.send(v)`.
#             The decision is often right (a shutdown path, where the receiver left first) and the shape
#             is indistinguishable from a dropped error, so the sites go through `rchain_shared::chan`,
#             which keeps the decision and counts the event. Like `poison`: no allow-list, a probe, and
#             zero sites is the steady state.
#
# Soft reports (exit 0, informational — refined by `cargo clippy` + manual review):
#   cast     — narrowing / signedness-changing numeric casts (`as i8/i32/i64/u8/u32/..`).
#   lax      — silent parse/hex escapes: `from_str_radix(..).unwrap_or(..)` and `base16::unsafe_decode`
#              (a hex decode that skips non-hex and never length-checks).
#   get      — `.get(..).unwrap()`-style accessor lookups.
#
# Counted classes (**measured and reported, not enforced** — see `ratchet` below):
#   index    — variable indexing and slice ranges (`arr[i]`, `chunk[..n]`), the class the
#              2026-09-26 audit found the gate could not see at all. This is what `get` used to
#              partly count: measured then, `get`'s literal-index half was all 95 of its sites and its
#              accessor half was 0.
#   div      — division and remainder.
#   overflow — arithmetic not guarded by a `checked_`/`saturating_`/`wrapping_`/`overflowing_` call,
#              **scoped to the refinement files**: an unchecked `a - b` elsewhere is a design choice,
#              and one in `shared/src/refined.rs` is a refinement leaving its own domain.
#
# Usage: tools/audit-type-system.sh [panic|unsafe|silent|escape|poison|discard|cast|lax|get|index|div|overflow]
#        tools/audit-type-system.sh --sites   # with a counted class, list its sites (checked against the count)
#        tools/audit-type-system.sh --files   # print the production-file roster every class scans, then exit
#        (default: all)

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CRATES=(sdk shared crypto graphz models block-storage comm rspace rholang casper qucalc node ocapn)

# Workspace members that are deliberately not scanned, with the reason. `rspace-bench` is benchmarks
# only — it has no `src/` at all — so there is no production code for this gate to read.
NOT_SCANNED=(rspace-bench)

# The roster is checked, not trusted. `regex` stood in this array until 2026-09-26 and does not exist
# — it was skipped silently by the `[ -d "$c/src" ] || continue` guard, so the array claimed a crate
# and the scan never read it. `qucalc` is a real workspace member and was *missing*, so its source was
# never scanned at all. An earlier revision recorded the `regex` discrepancy in this file's prose
# rather than fixing it; prose is not a check, so the roster now fails on an entry with no `src/`.
for _c in "${CRATES[@]}"; do
  if [ ! -d "$ROOT/$_c/src" ]; then
    echo "FAIL: the crate roster names '$_c', which has no src/ directory — the scan would skip it silently." >&2
    exit 1
  fi
done
unset _c

# **And every workspace member is either scanned or named above as not-scanned.** The check just above
# catches an *entry* with no source; this one catches a **source with no entry**, which is the same
# defect from the other side and is how `qucalc` was missed — and then `ocapn`, which joined the
# workspace on 2026-10-05 and whose twelve source files were read by nothing for two days. Derived from
# `Cargo.toml` rather than restated, so the next crate cannot repeat it.
for _m in $(sed -n 's/^members = \[\(.*\)\]/\1/p' "$ROOT/Cargo.toml" | tr -d '"' | tr ',' ' '); do
  _listed=0
  for _c in "${CRATES[@]}" "${NOT_SCANNED[@]}"; do
    if [ "$_c" = "$_m" ]; then _listed=1; break; fi
  done
  if [ "$_listed" = 0 ]; then
    echo "FAIL: workspace member '$_m' is in no roster — its source would never be scanned. Add it to CRATES, or to NOT_SCANNED with a reason." >&2
    exit 1
  fi
done
unset _m _c _listed

# ---------------------------------------------------------------------------
# Brace-depth-aware test-block stripper.
#
# A `#[cfg(test)]` attribute in this codebase is *always* followed by a
# `mod <name> { .. }` or a file-based `mod <name>;`. We skip from the attribute until the brace
# depth (tracked from the attribute line) returns to zero; a brace-less item (`mod property_tests;`)
# is exactly the one following line. Standalone `#[test]` / `#[tokio::test]` fns are skipped the
# same way.
# ---------------------------------------------------------------------------
STRIP_AWK='
function braces(s,   o,c,i,ch){ o=0; c=0; for(i=1;i<=length(s);i++){ ch=substr(s,i,1); if(ch=="{")o++; else if(ch=="}")c++ } return o-c }
BEGIN { skip=0; depth=0 }
{
  if (skip == 0) {
    if ($0 ~ /^[[:space:]]*#\[cfg\(test\)\]/) { skip=1; depth=0; next }
    if ($0 ~ /^[[:space:]]*#\[(tokio::)?test\]/) { skip=1; depth=braces($0); if (depth<=0) skip=0; next }
    print
    next
  }
  depth += braces($0)
  if (depth <= 0) skip=0
  next
}
'

# The same stripper with the source line number in front. **This is a fix, not a convenience.** `scan`
# used to run `grep -n` over this program's output, and `grep -n` numbers the *stripped stream*, not
# the file: every skipped line (a test block, a `#[test]`) shortens the stream, so the reported number
# drifts below the truth by the number of skipped lines above it. Measured, not theorised:
# `qucalc/src/lib.rs` is 840 lines and this stripper emits 619, so a cast at source line 626 was
# printed as `519` — and `casper/src/protocol/client.rs` and `rspace/src/replay_rspace.rs` drifted by
# 2 and 4. The `cast` listing was 337 lines against a ratchet of 336, and the two sets differed in
# both directions (9 lines the ratchet does not count, 8 it does that the listing missed) purely
# because the numbers were off: they were the same sites at different line numbers.
#
# A reviewer sent to the wrong line is served worse than one sent nowhere, because the wrong line looks
# like an answer. Derived from `STRIP_AWK` and asserted below, so the two cannot drift — the same
# arrangement as `SITE_AWK`/`COUNT_AWK`.
STRIP_AWK_N="${STRIP_AWK/    print/    printf \"%d\\t%s\\n\", FNR, \$0}"
if [ "$STRIP_AWK_N" = "$STRIP_AWK" ]; then
  echo "FAIL: STRIP_AWK_N was not derived from STRIP_AWK — the scan line numbers would be missing." >&2
  echo "      Fix the substitution above; do not duplicate the stripper." >&2
  exit 1
fi

# Files that are entirely test-only (not gated by an inline `mod` in another file).
TEST_ONLY_FILE_RE='(_tests?|test_)\.rs$|/property_tests\.rs$'

# Panic-class whitelist (suffix-matched against the file path). These are the deliberate escapes:
# get_unsafe (Scala `getUnsafe`) and the Scala-oracle `TODO`/`NotImplementedError` stubs.
#
# The following are `assert!`/`assert_eq!`/`debug_assert!` **internal invariants** on
# internally-produced data (fixed-size-array constructor length checks, radix-tree corrupt-node
# detection, empty-channels / channels==patterns, DAG-state contiguity, config buffer-size). The
# `from_slice` length asserts in block_hash/state_hash/validator (and
# `Blake2b256Hash::from_byte_array`) are reachable only from internally-produced data: untrusted
# wire/API bytes use the checked `TryFrom<&[u8]>`/`try_from_hex` constructors (validate-on-ingress,
# see spec/audit/passes.md §11 R12).
#
# **That paragraph asserted the same thing in 2026-09 and was false for four paths** (AUDIT C97):
# HasBlockRequest/HasBlock/BlockRequest fed `Vec<u8>` from a peer's packet to `BlockHash::from_slice`,
# and `Event::from_proto` fed its hashes to `Blake2b256Hash::from_byte_array` during block replay —
# all four missed by R12's enumeration and green in this gate, because an allowlist entry keyed on the
# *site* cannot see whether a caller supplies wire bytes. The four are fixed; the residue is the
# structural point: **a green `OK` here is evidence about the sites this file lists, never about the
# ingress discipline**, which is why the per-class census below exists and why the wire boundary is
# also gated by the refusals' own tests. Any future entry added here owes the same question the four
# answered wrongly.
#
# `block-storage/src/dag/message_state.rs` is the one entry added by the `debug_assert!` half of this
# class becoming visible (2026-09-24, U2 of Programme F): `latest_msgs` is a subset of `msg_map`,
# maintained by `insert_msg_mut` over two fields of one struct. That is the category above — a
# development-time self-consistency check on internally-produced data, with no value constructed from
# untrusted input and nothing invalid produced in release. Reviewed rather than restructured because
# the site is another writer's file and the check reports a *bug* rather than carrying a value; a
# reader who wants it enforced in release should give `insert_msg_mut`'s callers an error channel,
# which is a change to that state's API, not to this class. `casper/src/block_random_seed.rs`'s
# `debug_assert!(shard_id.is_ascii())` is the same shape and was already listed.
#
# Note the asymmetry this class now states plainly: an *assert* that a value is in its domain
# (`FreeCount::from_nonneg`'s `debug_assert!(n >= 0)`, deleted 2026-09-24) is **not** whitelisted —
# it silently accepted an invalid value in release. A `debug_assert!` on a *relation between two
# internally-produced structures* is whitelisted. Neither is invisible any more.
# The two entries added 2026-09-24 with R2a's C61 fix (`64ea1350f`) are **invariant assertions on
# already-proven values** — the same category as the fixed-size-array length checks above, and the
# category this list exists for ("a deliberate decision where the expression is the right one"):
#
#   `rspace/src/history/key_segment.rs:38` — `from_slice_of_valid` calls
#   `KeySegment::try_from(value).expect("a slice of a valid segment is at most 127 bytes")`. The
#   function is private and its name is its precondition: the argument is only ever a *slice of a
#   valid segment*, and a slice is never longer than its source, so `len <= 127` holds by
#   monotonicity and the `Err` arm is unreachable. The proof is the function's own doc comment; what
#   the `expect` buys is that a future caller who breaks the precondition gets a panic at the
#   construction rather than a segment past the wire invariant.
#
#   `rspace/src/history/history_repository.rs:48` — `key_segment(prefix, hash)` builds
#   `vec![prefix] ++ hash.as_bytes()` and converts it. 1 + 32 = 33 <= 127 arithmetically, and
#   `Blake2b256Hash::as_bytes` returns `&[u8; 32]` *by type*, so the length is fixed at the call site
#   rather than measured. The comment above the call states the same measurement.
#
# Neither assertion is removed to satisfy this class: an invariant check that cannot fire is worth
# keeping, and deleting it would trade a check for a quieter log.
#
# **This list was file-suffix-matched until 2026-09-25, and that was a hole in the instrument.** A
# file-level entry suppresses the class over the *whole* file: a new `unwrap` in
# `rspace/src/history/key_segment.rs` or `history_repository.rs` was invisible to the gate, and
# `history_repository.rs` is where C61's repair put a fresh `expect` (R2a) — the worst place for a
# blind spot, since a file under active repair is the one whose next line most needs watching. Two
# other defects came out of the same survey: `block-storage/src/dag/metadata_store.rs` was listed with
# **no production panic site at all** (its `unwrap`s are inside `mod tests`), an entry that suppresses
# nothing while reading as "this file was reviewed"; and the header above named
# `regex/src/regex_pattern.rs`, which is not in the array and not in the tree (`regex/` does not
# exist). The **comment** was corrected rather than the array, because an entry for a directory that
# is not there is exactly what the staleness check below now fails on.
#
# The shape is the escape class's: `<file-suffix>|<site-regex>|<evidence-regex>|<reason>`, keyed on
# **text, never line numbers** (a line-keyed entry fails *open* — insert a line above and it points at
# its neighbour). The site key is the site's *whole* expression with a multi-line assertion joined
# into one string, which is what makes it unique: `assert!(` occurs three times in `radix_tree.rs` and
# `assert_eq!(channels.len(), patterns.len(), …)` three times across two files. For an `assert!` the
# guard *is* the assertion, so its evidence names the condition checked; for an `expect` whose
# unreachability rests on a proof written nearby (a comment, a type fact, a caller-side measurement),
# the evidence names that proof — and deleting it stales the entry and fails the gate, which is the
# property that makes the entry a judgement rather than a silencer.
#
# The panic class **scans one awk pass itself** now (`PANIC_SITES_AWK`) instead of `grep -n` over a
# stripped stream: the joined site needs both, and the reported line is the file's own rather than the
# stripped stream's (the two differ once a `#[cfg(test)]` block precedes a site).
WHITELIST_PANIC=(
  'sdk/src/primitive.rs;;\.unwrap_or_else\(\|\| panic!\("No key \{key:\?\} in a map\."\)\);;fn get_unsafe;;port of the Scala `getUnsafe` escape hatch: the panic *is* the API (the Scala throws), which is why the whole file is a declared escape'
  'sdk/src/primitive.rs;;self\.unwrap\(\);;fn get_unsafe;;`TryOps::get_unsafe`, the same declared escape hatch on the Result side'
  'crypto/src/hash/blake2b256_hash.rs;;assert_eq!\( bytes\.len\(\), LENGTH, "Expected \{\} but got \{\}", LENGTH, bytes\.len\(\) \);;;requiring it to be exactly 32 bytes;;`from_byte_array`: a length assert on a fixed-size-array construction, and the doc says so'
  'crypto/src/hash/blake2b512_random.rs;;assert!\( children\.len\(\) >= 2, "Blake2b512Random should have at least 2 inputs to merge, received \{\}\.", children\.len\(\) \);;;Merge two or more states;;`merge`: the state merge is defined for two or more inputs; the doc states it and the assert is the boundary'
  'models/src/validator.rs;;assert_eq!\(bytes\.len\(\), LENGTH, "expected \{LENGTH\} bytes"\);;;pub fn from_slice\(bytes;;`Validator::from_slice` asserts the 32-byte length; every caller passes a fixed-width `PublicKey::bytes()`/`as_bytes()`, which the C97 ingress sweep re-walked, and untrusted bytes use the checked `TryFrom<&[u8]>` (validate-on-ingress, AUDIT R12)'
  'models/src/block_hash.rs;;assert_eq!\(bytes\.len\(\), LENGTH, "expected \{LENGTH\} bytes"\);;;panics if not exactly;;`BlockHash::from_slice`: a length assert on internally-produced data only. This entry'\''s justification said "an internal length assert" while three peer-facing handlers called it on wire bytes — AUDIT C97 is that correction, and the wire paths now use the checked `TryFrom<&[u8]>`, which the doc comment states.'
  'models/src/block/state_hash.rs;;assert_eq!\(bytes\.len\(\), LENGTH, "expected \{LENGTH\} bytes"\);;;pub fn from_slice\(bytes;;`StateHash::from_slice`: the same internal length assert as `BlockHash`/`Validator`, re-walked by C97 (its callers pass `as_bytes()` of fixed-width values)'
  'block-storage/src/dag/message_state.rs;;debug_assert!\( self\.latest_msgs \.values\(\) \.all\(\|m\| self\.msg_map\.contains_key\(&m\.id\)\), "latest_msgs must be a subset of msg_map" \);;;latest_msgs must be a subset of msg_map;;a development-time self-consistency check between two fields of one struct, maintained together by `insert_msg_mut`; the invariant is the message'
  'comm/src/transport/buffer/limited_buffer.rs;;assert!\( buffer_size > 0, "bufferSize must be a strictly positive number" \);;;bufferSize must be a strictly positive number;;a buffer of size 0 cannot exist; the Scala `require` this ports is in the message'
  'rspace/src/replay_rspace.rs;;assert!\(!channels\.is_empty\(\), "channels can'\''t be empty"\);;;channels can'\''t be empty;;a consume with no channels is unconstructible at every call site; the assert is the boundary, ported from the Scala `require`'
  'rspace/src/replay_rspace.rs;;assert_eq!\( channels\.len\(\), patterns\.len\(\), "channels\.length must equal patterns\.length" \);;;channels.length must equal patterns.length;;channels and patterns are zipped, so their lengths must agree; the assert states the pairing invariant'
  'rspace/src/rspace.rs;;assert!\(!channels\.is_empty\(\), "channels can'\''t be empty"\);;;channels can'\''t be empty;;the same consume boundary as `replay_rspace.rs`'\''s `consume_result`'
  'rspace/src/rspace.rs;;assert_eq!\( channels\.len\(\), patterns\.len\(\), "channels\.length must equal patterns\.length" \);;;channels.length must equal patterns.length;;**this key deliberately covers a shape, not one site: it claims 2 sites in this file** (`consume` and `install`, the same text twice), which the run prints as `(+1 more site(s) of the same text)`. The reason is one reason for both — channels and patterns are zipped at each, so their lengths must agree — and splitting them into two keys would be two entries saying the same thing (C255)'
  'rspace/src/history/key_segment.rs;;KeySegment::try_from\(value\)\.expect\("a slice of a valid segment is at most 127 bytes"\);;provably a .slice of a valid segment;;`from_slice_of_valid`: private, and its name is its precondition — the argument is only ever a slice of a valid segment, so `len <= 127` holds by monotonicity and the `Err` arm is unreachable (C61'\''s fix; the proof is the doc above)'
  'rspace/src/history/key_segment.rs;;\.expect\("a segment'\''s head is read only where the segment is known non-empty"\);;;;head reads through head_option and refuses by name; every caller argues its segment is non-empty, and the doc above names each enforcer (H2e, 7ec9e16d5)'
  'rspace/src/history/export.rs;;assert!\( ptr_prefix_rest\.is_empty\(\), "Export error: node with prefix \{expected_prefix\} not found\." \);;;ptr_prefix_rest\.is_empty\(\);;`export`: a node whose prefix is not a prefix of the searched one is a corrupt tree, and the diagnostic is rendered fallibly just above so the panic cannot fire while formatting'
  'rspace/src/history/history_repository.rs;;KeySegment::try_from\(bytes\)\.expect\("1 \+ 32 = 33 bytes is at most 127 bytes"\);;well inside the 127-byte invariant;;`key_segment`: one prefix byte plus a 32-byte hash is 33 bytes by type (`as_bytes()` is `&[u8; 32]`), so the constructor cannot refuse — the comment above states the measurement'
  'rspace/src/history/radix_tree.rs;;\.expect\("a 7-bit size field is at most 127"\);;;a 7-bit size field is at most 127;;C61'\''s decode site: the length prefix is 7 bits, so the slice re-wrapped here is at most 127 bytes; the comment above names the measurement'
  'rspace/src/history/radix_tree.rs;;assert!\( no_assert, "Missing node in database\. ptr=\{\}", node_ptr\.to_hex\(\) \);;;Missing node in database;;a node referenced by a node ptr must be in the store: a corrupt tree, not a reachable statespace condition'
  'rspace/src/history/radix_tree.rs;;assert!\( existing == node, "Collision in cache: record with key = \{\} has already existed\.", hash\.to_hex\(\) \);;;Collision in cache;;a hash collision between a cached record and a new one: a corrupt-cache check, not a data condition'
  'rspace/src/history/radix_tree.rs;;assert!\(!prefix\.is_empty\(\), "LeafPrefix should be non empty\."\);;;LeafPrefix should be non empty;;`create_node_from_item` is defined on a non-empty prefix (the Scala `require`); the leaf is stored under its head byte, so an empty prefix has no place to go'
  'rspace/src/history/radix_tree.rs;;assert!\(!prefix\.is_empty\(\), "NodePtrPrefix should be non empty\."\);;;NodePtrPrefix should be non empty;;the NodePtr arm of the same constructor, same invariant'
  'rspace/src/history/radix_tree.rs;;\.expect\("a single byte is at most 127 bytes"\);;;a single byte is at most 127 bytes;;a re-wrap of a one-byte segment: 1 <= 127 arithmetically, stated in the message'
  'rspace/src/history/radix_tree.rs;;assert_eq!\( leaf_prefix\.len\(\), ins_prefix\.len\(\), "The length of all prefixes in the subtree must be the same\." \);;;The length of all prefixes in the subtree must be the same;;the subtree prefix invariant of the radix tree, stated in the message'
  'rspace/src/history/radix_tree.rs;;assert!\( ptr_prefix\.len\(\) < ins_prefix\.len\(\), "Radix key should be longer than NodePtr key\." \);;;Radix key should be longer than NodePtr key;;an insert key must be strictly longer than a node ptr key — the tree'\''s structural invariant, stated in the message'
  'rspace/src/history/instances/radix_history.rs;;assert!\( has_no_duplicates\(actions\), "Cannot process duplicate actions on one key\." \);;;Cannot process duplicate actions on one key;;one action per key per commit; duplicates are rejected upstream, and the assert is the boundary'
  'casper/src/block_random_seed.rs;;assert!\( shard_id\.is_ascii\(\), "Shard name should contain only ASCII characters" \);;;Shard name should contain only ASCII characters;;`ShardId` is ASCII by invariant (the refinement), and H2d changed this from a `debug_assert!` to a plain `assert!` so the port'\''s check is live in every profile, as the Scala'\''s `Predef.assert` is — the rename is what staled the previous key, which is this staleness check earning its keep on a real commit rather than on a planted probe'
  'ocapn/src/owner.rs;;receiver is taken exactly once;;let deferred = session;;`owner::split` takes the receiving half of the deferred-answer channel, and it is called exactly once per session — by `accept_and_book`, and by nothing else. The field is an `Option` only because a field cannot be moved out of a `&mut` borrow, so the alternative to this panic is not a total function but `Option::take` returning a *closed* receiver on a second call: the loop would then own a dead channel and answers would be dropped with no error at all. A panic that cannot fire is the better of the two, and this entry is the review that says so (the unit is the deferred-answer one, whose register row is AUDIT C223)'
  'casper/src/engine/catchup.rs;;MAX_BLOCK_RANGE, "WINDOW_HEIGHTS must not exceed;;the responder clamps to the range, so a wider;;the one entry here whose site is a `const` rather than a running assertion: it is `const _: () = assert!(...)`, evaluated while the crate compiles, so it cannot fire at run time at all — the panic class is the *mechanism* (a failed const evaluation is a compile error), not a behaviour. It exists because `WINDOW_HEIGHTS` and `MAX_BLOCK_RANGE` are two constants of this crate coupled by convention: the responder clamps a `BlockRangeRequest` to `MAX_BLOCK_RANGE`, so a window wider than the range leaves the catch-up walk waiting in `wait_for_frontier` for heights nobody was ever asked for — C267'"'"'s stall by another route, one constant edit away. The doc comment above it is the argument; the assertion is where it is enforced'
  'models/src/block_version.rs;;assert!\(!rows\.is_empty\(;;Invalid release tables fail const evaluation;;the static schedule constructor is evaluated by COMPILED; malformed release tables fail compilation. Test fixtures exercise every refusal; network input never constructs this type'
  'models/src/block_version.rs;;assert!\(rows\[0\]\.from_height == 0;;Invalid release tables fail const evaluation;;the static schedule constructor is evaluated by COMPILED; malformed release tables fail compilation. Test fixtures exercise every refusal; network input never constructs this type'
  'models/src/block_version.rs;;assert!\(rows\[0\]\.version == 1;;Invalid release tables fail const evaluation;;the static schedule constructor is evaluated by COMPILED; malformed release tables fail compilation. Test fixtures exercise every refusal; network input never constructs this type'
  'models/src/block_version.rs;;assert!\(rows\[i - 1\]\.version < rows\[i\]\.version;;Invalid release tables fail const evaluation;;the static schedule constructor is evaluated by COMPILED; malformed release tables fail compilation. Test fixtures exercise every refusal; network input never constructs this type'
  'models/src/block_version.rs;;assert!\( rows\[i - 1\]\.from_height < rows\[i\]\.from_height;;Invalid release tables fail const evaluation;;the static schedule constructor is evaluated by COMPILED; malformed release tables fail compilation. Test fixtures exercise every refusal; network input never constructs this type'
  'models/src/block_version.rs;;assert!\(SCHEDULE\[SCHEDULE\.len\(\) - 1\]\.version == CURRENT;;supported set and CURRENT;;const-only consistency gate: a release cannot silently forget a supported version or advertise one outside its checked schedule'
  'models/src/block_version.rs;;assert!\(SCHEDULE\.len\(\) == SUPPORTED\.len\(\);;supported set and CURRENT;;const-only consistency gate: a release cannot silently forget a supported version or advertise one outside its checked schedule'
  'models/src/block_version.rs;;assert!\(SCHEDULE\[i\]\.version == SUPPORTED\[i\];;supported set and CURRENT;;const-only consistency gate: a release cannot silently forget a supported version or advertise one outside its checked schedule'
  'casper/src/gateway/ledger.rs;;unreachable!\("a v1/v2 decision cannot encode an invoke leg"\);;v1/v2;;`encode_decision_into` is selected only when `has_invoke` is false; `encode_coord` and `encode_decision` choose the v3 body whenever an invoke leg exists. The arm is unreachable by construction; it is kept so a future selector change refuses a silent leg drop instead of encoding a lost leg.'
)

hard_failures=0
# `--sites` lists a counted class's sites. The listing is checked against the count it explains, and
# this counts the disagreements — a listing that has drifted from its own number is a defect in the
# audit trail, not a cosmetic one (see `counted_scan_sites`).
site_mismatches=0
site_totals=()
# Every class appends its own name as its last act, and the summary refuses to print OK unless the set
# of finished classes equals the set that was asked for. Without this the gate's OK is a claim about
# the classes that *finished*, not about the classes that were *asked for* — and a class that exits
# early takes its findings with it while the summary line still prints (AUDIT C91: a malformed entry
# made this script print OK in 0.035 s while scanning nothing).
CLASSES_DONE=()

note() {
  local kind="$1" file="$2" line="$3" text="$4"
  printf '  %s\n' "$file:$line: $text"
  case "$kind" in
    panic|unsafe|silent|escape|poison|discard) hard_failures=$((hard_failures + 1)) ;;
  esac
}

# --- the panic class: one awk pass, then the per-site allowlist -------------------------------
#
# The awk emits each site's *whole* expression — a multi-line assertion joined into one string — with
# the file's own line number, which is what lets an entry key on it (`assert!(` alone occurs three
# times in `radix_tree.rs`). Doing test-stripping, matching and joining in one pass also keeps the
# reported line the file's own; the older `grep -n` over a stripped stream renumbered once a
# `#[cfg(test)]` block preceded a site.
PANIC_SITES_AWK='
function braces(s,   o, c, i, ch) { o = 0; c = 0; for (i = 1; i <= length(s); i++) { ch = substr(s, i, 1); if (ch == "{") o++; else if (ch == "}") c++ } return o - c }
function balance(s,   o, c, i, ch) { o = 0; c = 0; for (i = 1; i <= length(s); i++) { ch = substr(s, i, 1); if (ch == "(" || ch == "[") o++; else if (ch == ")" || ch == "]") c++ } return o - c }
function norm(s) { gsub(/[[:space:]]+/, " ", s); sub(/^ /, "", s); sub(/ $/, "", s); return s }
BEGIN { skip = 0; depth = 0 }
{
  if (skip == 0) {
    if ($0 ~ /^[[:space:]]*#\[cfg\(test\)\]/) { skip = 1; depth = 0; next }
    if ($0 ~ /^[[:space:]]*#\[(tokio::)?test\]/) { skip = 1; depth = braces($0); if (depth <= 0) skip = 0; next }
  } else {
    depth += braces($0)
    if (depth <= 0) skip = 0
    next
  }
  # A comment line is not a site — `///` and `//!` included, which is why the test is `//` and not
  # `// `: the doc comments in this tree quote `assert!`/`expect`/`panic!` constantly (the file-level
  # whitelist hid that surface until the per-site conversion exposed `key_segment.rs:59`, a doc line
  # naming a caller'\''s `assert!`), and a class that fires on prose is one people learn to work around.
  # The earlier `sorry`/`opaque` ratchet strips comments for the same reason.
  if ($0 ~ /^[[:space:]]*\/\//) next
  if ($0 !~ ENVIRON["RE"]) next
  if ($0 ~ /self\.expect\(|\.expect\(Tok::/) next
  start = FNR
  text = norm($0)
  bal = balance($0)
  while (bal > 0) { if ((getline nxt) <= 0) break; text = text " " norm(nxt); bal += balance(nxt) }
  print start "\t" text
}
'

# How far the evidence may sit from the site: a doc comment, a signature or a guard *above* it, and
# the assertion's own argument list *below* it (a joined site's text is on the site's line for the
# first fragment only).
PANIC_EVIDENCE_ABOVE=25
PANIC_EVIDENCE_BELOW=8

PANIC_CLAIMS=()
PANIC_EVIDENCE_OK=()

scan_panic() {
  local pattern="$1" c dir f line text sites=0 i n=${#WHITELIST_PANIC[@]}
  PANIC_CLAIMS=(); PANIC_EVIDENCE_OK=()
  for ((i = 0; i < n; i++)); do PANIC_CLAIMS[i]=0; PANIC_EVIDENCE_OK[i]=0; done
  for c in "${CRATES[@]}"; do
    dir="$ROOT/$c/src"
    [ -d "$dir" ] || continue
    while IFS= read -r f; do
      while IFS=$'\t' read -r line text; do
        [ -n "$line" ] || continue
        sites=$((sites + 1))
        panic_site "$f" "$line" "$text"
      done < <(RE="$pattern" awk "$PANIC_SITES_AWK" "$f")
    done < <(find "$dir" -name '*.rs' | grep -vE "$TEST_ONLY_FILE_RE")
  done
  panic_guard "$sites"
}

# The fields are separated by `;;` and parsed **from both ends**: `file;;<site>;;<evidence>;;<reason>`.
# Left-anchored parsing is wrong here twice over — a site is a Rust *statement*, so it can contain the
# separator itself (`assert_eq!(bytes.len(), LENGTH, "expected {LENGTH} bytes");` ends in `;`, and the
# site text `...");` followed by `;;` is three semicolons), and the sdk's escape hatch contains `|`
# (`unwrap_or_else(\|\| panic!`), which is why `|` cannot be the separator either. So: the file is the
# first field, the reason and then the evidence are taken from the right, and the site is what is
# left. Measured 2026-09-25: both left-anchored spellings reported three sites unclaimed while their
# entries were reported stale — the entries were never wrong, the parser was.

parse_entry() {
  # $1 = entry, $2..$5 = names to assign file, site, evidence, reason to.
  #
  # Right-anchored, and every field but the first is **cut by length, never by a pattern**: a
  # `%pattern` removal treats the pattern as a glob, and an evidence regex like `TryFrom<&[u8]>`
  # contains `[u8]` — a character class — so `"${rest%";;"$reason}"` matched a *shorter* suffix and
  # left half the reason inside the site (measured 2026-09-25: four entries parsed into nonsense
  # while their text was correct). The only patterns used here are `*;;`, which carry no user data.
  local e="$1" rest reason front ev site
  local f="${e%%;;*}"
  rest="${e#*;;}"
  reason="${rest##*;;}"
  front="${rest:0:$(( ${#rest} - ${#reason} - 2 ))}"
  ev="${front##*;;}"
  site="${front:0:$(( ${#front} - ${#ev} - 2 ))}"
  printf -v "$2" '%s' "$f"
  printf -v "$3" '%s' "$site"
  printf -v "$4" '%s' "$ev"
  printf -v "$5" '%s' "$reason"
}

panic_site() {
  # $1 = file, $2 = line, $3 = the site's whole (joined) text.
  local f="$1" line="$2" text="$3"
  local i entry wfile wsite wevid wreason rest mid claims=0 claim=-1
  for ((i = 0; i < ${#WHITELIST_PANIC[@]}; i++)); do
    entry="${WHITELIST_PANIC[i]}"
    parse_entry "$entry" wfile wsite wevid wreason
    case "$f" in *"$wfile") ;; *) continue ;; esac
    [[ "$text" =~ $wsite ]] || continue
    claims=$((claims + 1)); claim=$i
  done
  if (( claims == 0 )); then
    note panic "$f" "$line" "$text"
    return
  fi
  if (( claims > 1 )); then
    note panic "$f" "$line" "$text — claimed by $claims allowlist entries; a site must be named by one"
    return
  fi
  # The loop above ends on the last entry, not the claiming one: re-read the winner's fields.
  parse_entry "${WHITELIST_PANIC[claim]}" wfile wsite wevid wreason
  # The evidence must be *at the site*: the guard the entry names, not a guard that still exists
  # somewhere else in the file.
  local from=$(( line > PANIC_EVIDENCE_ABOVE ? line - PANIC_EVIDENCE_ABOVE : 1 ))
  local win
  win="$(sed -n "${from},$((line + PANIC_EVIDENCE_BELOW))p" "$f")"
  if [[ "$win" =~ $wevid ]]; then
    PANIC_CLAIMS[claim]=$(( ${PANIC_CLAIMS[claim]:-0} + 1 ))
    PANIC_EVIDENCE_OK[claim]=1
    printf '  (allowed) %s:%s%s — %s\n' "${f#"$ROOT/"}" "$line" \
      "$( (( ${PANIC_CLAIMS[claim]} > 1 )) && printf ' (+%s more site(s) of the same text)' "$(( ${PANIC_CLAIMS[claim]} - 1 ))" )" \
      "$(wreason_of "$claim")"
  else
    note panic "$f" "$line" "$text — allowlist evidence ($wevid) is not at the site"
  fi
}

wreason_of() {
  local e="${WHITELIST_PANIC[$1]}"
  printf '%s' "${e##*;;}"
}

panic_guard() {
  # The clause that keeps this table honest about itself: every entry must name a site the scan
  # found, and the scan must have found something. A whitelist that has stopped matching suppresses
  # nothing while reading as a review, and a scan that found nothing is not evidence either way.
  local sites="$1" i entry allowed=0 named=0
  for ((i = 0; i < ${#WHITELIST_PANIC[@]}; i++)); do
    if (( ${PANIC_CLAIMS[i]:-0} > 0 )); then
      allowed=$((allowed + 1)); named=$((named + ${PANIC_CLAIMS[i]}))
    else
      local ef es ee er
      parse_entry "${WHITELIST_PANIC[i]}" ef es ee er
      note panic "$ROOT/tools/audit-type-system.sh" "-" \
        "allowlist entry claims no site (stale): $ef — $(printf '%s' "$es" | cut -c1-70)"
    fi
  done
  printf '  (reviewed) %s panic-class site(s) in production code; %s allowlisted by %s entr(y|ies)\n' "$sites" "$named" "$allowed"
  if (( sites == 0 )); then
    note panic "$ROOT/tools/audit-type-system.sh" "-" \
      "the panic class found no site at all — an allowlist that suppresses nothing is not evidence, and neither is a scan that found nothing"
  fi
}

# **A pattern that must match across line breaks** (AUDIT C126). `scan` feeds the stripped file through
# `grep -E` one line at a time, so a chain rustfmt wrapped — `try_from(..)` ending a line, `.unwrap_or(0)`
# starting the next — could not match, and the `silent` class went green over a live violation while
# catching its single-line twin three lines away in the same file. The same stripped text is read whole
# here, the pattern may span whitespace *including newlines*, and the note keeps the line the match
# *starts* on, so the reported site is still the site a reader would open.
#
# `PAT=` in the environment rather than an interpolated argument: the patterns carry `(`, `)` and `|`,
# and the environment is what keeps the shell from re-interpreting them. The `grep -vE` filter is the
# same one `scan` applies, so the two scans cannot disagree about what they skip.
#
# **A comment line is not a site** — the same rule `scan_panic` has always applied, and the reason is
# the one stated there: the docs in this tree quote the very shapes these classes exist to forbid
# (the `poison` class's own module explains the banned tail by writing it out; `silent`'s rule is
# quoted in several `//!` headers), and "a class that fires on prose is one people learn to work
# around". Dropping the comment lines *before* the span match is safe in both directions: a comment
# could not have been part of a genuine multi-line match anyway, because a real chain interrupted by
# a comment is not a chain a reader could follow either.
scan_spanning() {
  local kind="$1" pattern="$2"
  local c f
  for c in "${CRATES[@]}"; do
    local dir="$ROOT/$c/src"
    [ -d "$dir" ] || continue
    while IFS= read -r f; do
      # **Process substitution, not a pipeline** (AUDIT C159). `cmd | while …; do note …; done` runs
      # the loop in a *subshell*, so `note`'s `hard_failures=$((hard_failures + 1))` was incremented in
      # a copy that died with the loop — the class listed every site it found and the gate exited 0
      # over all of them. `scan` has always used `< <(…)` and is unaffected; this function did not.
      #
      # **And the line comes from `STRIP_AWK_N`'s own prefix, not from counting newlines.** The
      # stripped stream is shorter than the file — every `#[test]` block is dropped — so
      # `1 + ($pre =~ tr/\n//)` reports the position in the *stripped* stream. That is the same defect
      # the `STRIP_AWK_N` comment above records for `grep -n`, reintroduced one layer up: a listing that
      # is not the measured set is not an audit trail, and this one could not even be acted on.
      while IFS=$'\t' read -r line text; do
        [ -n "$line" ] || continue
        note "$kind" "$f" "$line" "$text"
      done < <(awk "$STRIP_AWK_N" "$f" \
                 | awk -F'\t' '$2 !~ /^[[:space:]]*\/\//' \
                 | PAT="$pattern" perl -0777 -ne '
        my $pat = $ENV{PAT};
        while (/$pat/g) {
          # **Capture the match before matching anything else.** `$&` and `$-[0]` are reset by every
          # subsequent match, and the line-number expression below is a match — so reading `$&` after it
          # reported the *line prefix* as the site text (`:839: 839`) while the number was right. Both
          # are captured first now.
          my $text = $&;
          my $start = $-[0];
          my $pre = substr($_, 0, $start);
          # The line the match *starts* on is the last "N\t" prefix before it; `tr` copies so the
          # fallback cannot mutate `$pre`.
          my @before = split /\n/, $pre, -1;
          my ($line) = ($before[-1] // "") =~ /^(\d+)\t/;
          unless (defined $line) { my $copy = $pre; $line = 1 + ($copy =~ tr/\n//); }
          $text =~ s/\s+/ /g;
          print "$line\t$text\n";
        }' \
        | grep -vE 'self\.expect\(|\.expect\(Tok::')
    done < <(find "$dir" -name '*.rs' | grep -vE "$TEST_ONLY_FILE_RE")
  done
}

# **The `poison` class's probe** (C253 E2). Every other hard class is kept honest by something it can
# lose: `panic` by an allow-list whose stale entries fail, `unsafe`/`silent`/`escape` by sites the
# tree is not allowed to have. This class has **no allow-list and zero correct sites**, so nothing
# would notice if its pattern quietly stopped matching — it would print the same green as a tree with
# nothing to find, for ever. The fixture holds one of each spelling the pattern claims, and a
# different number of matches is a failure of the *class*, reported as one.
#
# The count is exact in both directions: a pattern narrowed until it misses a shape, and one widened
# until it catches prose in the fixture, are both defects.
POISON_PROBE="$ROOT/tools/audit-poison-probe.txt"
POISON_PROBE_SHAPES=3
DISCARD_PROBE="$ROOT/tools/audit-discard-probe.txt"
DISCARD_PROBE_SHAPES=2

# `verify_probe <kind> <file> <shapes> <pattern>` — the check both zero-site classes rest on. It is one
# function rather than two because the argument for it does not vary by class: a hard class with no sites
# has nothing that can fail, so a pattern that quietly stopped matching would print the same green as a
# tree with nothing to find, for ever.
verify_probe() {
  local kind="$1" probe="$2" shapes="$3" pattern="$4" found
  if [ ! -f "$probe" ]; then
    note "$kind" "$probe" "-" "the $kind probe is missing — the class cannot show it is still looking"
    return
  fi
  found=$(PAT="$pattern" perl -0777 -ne 'my $pat = $ENV{PAT}; my $n = 0; $n++ while /$pat/g; print $n' "$probe")
  if [ "${found:-0}" -ne "$shapes" ]; then
    note "$kind" "$probe" "-" \
      "the pattern matched $found of the $shapes probe shape(s) — a class that stopped matching reports the same green as a class with nothing to find"
  fi
}

scan() {
  # $1 = kind; $2 = grep -E pattern.
  local kind="$1" pattern="$2"
  local c f line text
  for c in "${CRATES[@]}"; do
    local dir="$ROOT/$c/src"
    [ -d "$dir" ] || continue
    while IFS= read -r f; do
      while IFS=$'\t' read -r line text; do
        [ -n "$line" ] || continue
        note "$kind" "$f" "$line" "$text"
      done < <(awk "$STRIP_AWK_N" "$f" \
                 | grep -E "$pattern" \
                 | grep -vE 'self\.expect\(|\.expect\(Tok::')
    done < <(find "$dir" -name '*.rs' | grep -vE "$TEST_ONLY_FILE_RE")
  done
}

# ---------------------------------------------------------------------------------------------
# The counted classes, and the ratchet.
#
# `cast`/`lax`/`get` were soft reports for as long as they existed: printed, never compared to
# anything, so what a reader learned was how many sites a grep found that day and the number could
# rise without a commit saying so. The audit pass of 2026-09-26 named the classes the gate cannot see
# at all — **variable indexing and slice ranges**, and **division/remainder** — and why it matters:
# `spec/TYPE-SYSTEM.md` §1.6's "no silent partiality" is the claim this gate is cited as enforcing,
# and a green run of a scan whose scope is four hard classes says nothing about any other class.
#
# A counted class is not a hard failure. The tree has 313 indexing sites and 174 division sites and
# they are legal Rust; what is not legal is one *arriving unremarked*. So the count is compared in
# both directions against the committed number in `tools/type-system-baseline.tsv`: a commit that
# adds a site fails until the baseline is raised deliberately, and a commit that removes one fails
# until the baseline is lowered — the same discipline as the coverage floor
# that this file's counted classes used to follow. The doctrine is sound and the *enforcement* was
# not: a number that fails the build whenever it moves is a build step somebody maintains.
#
# **The patterns are written in the conservative ERE subset** (`[a-zA-Z0-9_]`, not `[[:alnum:]]`),
# because the count is compared to a committed number and a pattern that means different things to
# different regex engines would make the ratchet fail on one machine and pass on another. Measured
# 2026-09-26 on this tree: `[[:alpha:]]\[[^;]+\]` matched 3 of 3 hits under awk and **0** under this
# machine's `ugrep`, while `[a-zA-Z]\[[^;]+\]` matched 3 under both. `cast`'s pattern keeps its `\b`
# (it is the one the class has always used, and the count is taken with the same grep the scan uses,
# so the two agree by construction) — a new class should prefer the portable spelling.
#
# The count is over *production* code: `#[cfg(test)]` blocks are stripped, comments removed, and
# string literals emptied. The last of those is not cosmetic: measured on this tree, `"must be
# non-negative, got {v}"` matched the arithmetic pattern three times in `shared/src/refined.rs` alone
# — a class a third of whose hits are hyphens in messages is not an instrument. `gsub(/"[^"]*"/, "")`
# is an approximation (a `\"` inside a literal ends the match early), and it can only *lower* a count;
# the baseline is measured with the same stripper, so the number and the convention agree.
# ---------------------------------------------------------------------------------------------
COUNT_AWK='
function braces(s,   o,c,i,ch){ o=0; c=0; for(i=1;i<=length(s);i++){ ch=substr(s,i,1); if(ch=="{")o++; else if(ch=="}")c++ } return o-c }
BEGIN { skip=0; depth=0 }
{
  if (skip == 0) {
    if ($0 ~ /^[[:space:]]*#\[cfg\(test\)\]/) { skip=1; depth=0; next }
    if ($0 ~ /^[[:space:]]*#\[(tokio::)?test\]/) { skip=1; depth=braces($0); if (depth<=0) skip=0; next }
    if ($0 ~ /^[[:space:]]*\/\//) next
    sub(/\/\/.*$/, "")
    gsub(/"[^"]*"/, "")
    print
    next
  }
  depth += braces($0)
  if (depth <= 0) skip=0
  next
}'

# The same stripper with the source line number in front, so a reviewer can act on a site rather than
# on a count. **Derived from `COUNT_AWK`, not written beside it**: two hand-kept copies of a stripper
# drift, and a site list that disagrees with the count it explains is worse than no list — the reader
# would be auditing a set the ratchet does not measure.
#
# The substitution is asserted below rather than assumed. A `bash` pattern that stopped matching
# (because the line above was ever reformatted) would leave `SITE_AWK` identical to `COUNT_AWK`, and
# the `--sites` listing would print the *text* without a line number — which reads as a working
# feature producing unusable output, the failure mode this file's header calls a scan gone quiet.
SITE_AWK="${COUNT_AWK/    print/    printf \"%d\\t%s\\n\", FNR, \$0}"
if [ "$SITE_AWK" = "$COUNT_AWK" ]; then
  echo "FAIL: SITE_AWK was not derived from COUNT_AWK — the --sites line numbers would be missing." >&2
  echo "      Fix the substitution above; do not duplicate the stripper." >&2
  exit 1
fi

# The pattern table. One place, so the scan and the count cannot disagree about what a class is.
PAT_CAST='\bas (i8|i16|i32|i64|u8|u16|u32|u64|usize|isize|f32|f64)\b'
PAT_LAX='from_str_radix\([^)]*\)\.(unwrap_or|unwrap|expect)\(|unsafe_decode\('
# **A value handed to a channel with the outcome discarded** (C254's E6b). `let _ = tx.send(v)` is the
# shape of a *decision* — "the receiver may already be gone, and that is fine" — and it reads exactly like
# a dropped error. The decision is kept; what the door (`rchain_shared::chan`) adds is that the event is
# counted, so a shutdown that dropped work can be told from one that did not.
PAT_DISCARD='let _ =(?:\s|\d+\t)*[^;]*\.(send|try_send)\('
# **A poisoned lock recovered without being counted** (C253 E2). The tail recovers the guard — that
# is deliberate, and `shared/src/lock.rs` says why — but it does not move `poison_recoveries()`, so
# `poisonRecoveries` on `/api/status` reads 0 on a node that has taken a panic inside a store lock.
# Read whole, like `silent`: a chain rustfmt wrapped is the same recovery. **The receiver in front of
# the tail is deliberately not part of the pattern** — the banned thing is the tail, and rewriting
# the receiver instead is what produced 31 compile errors across 30 files when this unit was first
# attempted, because at most sites the receiver is an expression whose guard would dangle.
PAT_POISON='\.unwrap_or_else\([^()]*into_inner\(\)\)|PoisonError::into_inner|Err\([A-Za-z_][A-Za-z0-9_]*\)[[:space:]]*=>[[:space:]]*\{?[^;]*\.into_inner\(\)'
# Accessor lookups only. Until 2026-09-26 this class also carried `\b[a-zA-Z_]+\[[0-9]+\]`, and that
# alternative was **all of it**: measured on this tree, the accessor half is 0 sites and the literal
# index half is 95 of the class's 95. The class was named for what it barely contained and counted
# what the `index` class now counts properly (95 of its 313 — the literal-index subset).
PAT_GET='\.get\([^)]*\)\.(unwrap|expect)\(|\.(next|last|first|pop)\(\)\.(unwrap|expect)\('
# Variable indexing and slice ranges: `arr[i]`, `chunk[..n]`, `remaining[1..]`. The leader cannot be
# `[` or `#` or `<` or `&`, which is what keeps type positions (`[u8; 32]`, `#[cfg(test)]`, `&[u8]`)
# out; the `[^;]` keeps `[u8; 32]`-shaped content out of the tail.
PAT_INDEX='[a-zA-Z0-9_)]\[[^;]+\]'
PAT_DIV='[a-zA-Z0-9_)]+[[:space:]]*[/%][[:space:]]*[a-zA-Z0-9_(]'
# Arithmetic that is not guarded by a `checked_`/`saturating_`/`wrapping_`/`overflowing_` call.
#
# **Scoped to the refinement files, deliberately**, and for the reason the escape class gives for its
# own scope: an unchecked `a - b` in an ordinary module is a design choice, and one in
# `shared/src/refined.rs` is a *refinement* that can silently leave its own domain — which is the
# shape `spec/TYPE-SYSTEM.md` §1.6/§1.7 is about, and the shape that made law 17's `NonNegI64`
# arithmetic a law in the first place. Scoping keeps the count at 41 sites across the eleven files
# rather than the thousands an unscoped arithmetic grep finds, so the number can be reviewed.
#
# `clippy::arithmetic_side_effects` is the precise instrument for the unscoped question, and it is
# **not** what this class is: measured 2026-09-26, enabling it reports >= 33 sites in `shared/` and
# `qucalc/` alone before the lint aborts the build, while the greppable half above fits on one screen.
# Both numbers are recorded in AUDIT C98; the clippy half is the named follow-up, because a lint is a
# judgement and a grep is a census.
PAT_OVERFLOW='[a-zA-Z0-9_)]+[[:space:]]*[+*-][[:space:]]*[a-zA-Z0-9_(]'
PAT_OVERFLOW_GUARDED='checked_|saturating_|wrapping_|overflowing_'

counted_scan() {
  # $1 = grep -E pattern. Prints the production-site count.
  local pattern="$1" total=0 c f n
  for c in "${CRATES[@]}"; do
    local dir="$ROOT/$c/src"
    [ -d "$dir" ] || continue
    while IFS= read -r f; do
      n=$(awk "$COUNT_AWK" "$f" | grep -cE "$pattern")
      total=$((total + n))
    done < <(find "$dir" -name '*.rs' | grep -vE "$TEST_ONLY_FILE_RE")
  done
  printf '%s' "$total"
}

counted_scan_refinements() {
  # The `overflow` class is scoped to `REFINEMENT_FILES` (see `PAT_OVERFLOW`), so it cannot use
  # `counted_scan`'s crate walk. Prints the number of *unguarded* arithmetic sites — the guarded ones
  # are the point of the class, not a hit of it.
  local total=0 f n
  for f in "${REFINEMENT_FILES[@]}"; do
    n=$(awk "$COUNT_AWK" "$ROOT/$f" \
          | grep -E "$PAT_OVERFLOW" \
          | grep -cvE "$PAT_OVERFLOW_GUARDED")
    total=$((total + n))
  done
  printf '%s' "$total"
}

# `--sites`: list a counted class's production sites, one `path:line:text` per line.
#
# Why this exists. `cast`/`lax`/`get` have always printed their sites, but `index`, `div` and
# `overflow` are counted-only — and the comment above says why (printing 313 indexing sites each run
# would bury the sites that matter). That is right for a CI gate and wrong for an audit: a reviewer
# handed the number 313 cannot say *which* 313, so "I reviewed the class" is a claim no one can check.
# The count is the ratchet's; the listing is the reviewer's, and they must agree.
#
# **The agreement is checked, not assumed.** `counted_scan_sites` recounts with `counted_scan` and
# reports a mismatch as a hard failure. That is the whole point of putting the listing in this file
# rather than in a script beside it: one definition of each class, two renderings of it.
counted_match() {
  # $1 = file; $2 = grep -E pattern. Prints `line<TAB>text` for every matching production line.
  #
  # **`grep -E`, not awk's `~`, and the reason is measured rather than stylistic.** `PAT_CAST` is
  # anchored on `\b`, and `\b` is a *gawk* extension that `mawk` does not implement — the same class of
  # hazard the header records for `\s`. The first version of this function matched with `t ~ p` and
  # listed **0** cast sites against a ratchet of 336, while `index`/`div`/`overflow` (no `\b` in their
  # patterns) corroborated exactly. The corroboration check below is what reported it; without that
  # check the flag would have printed an empty list and a reviewer would have concluded the class was
  # empty. One engine, the one the patterns were written for, the one `counted_scan` counts with.
  #
  # The line number rides in front as `FNR<TAB>`. No pattern in the `PAT_*` table can match that
  # prefix — it is digits followed by a tab, and every pattern needs a code character after its first
  # token — so the match set is exactly `counted_scan`'s. The corroboration check in
  # `counted_scan_sites` is what enforces that rather than trusting it.
  awk "$SITE_AWK" "$1" | grep -E "$2"
}

counted_scan_sites() {
  # $1 = class; $2 = pattern. Prints `path:line:text`, then checks its own total against the ratchet's.
  local cls="$1" pattern="$2" c f ln txt n=0 counted
  for c in "${CRATES[@]}"; do
    local dir="$ROOT/$c/src"
    [ -d "$dir" ] || continue
    while IFS= read -r f; do
      while IFS=$'\t' read -r ln txt; do
        [ -n "$ln" ] || continue
        printf '%s:%s:%s\n' "${f#"$ROOT/"}" "$ln" "$txt"
        n=$((n + 1))
      done < <(counted_match "$f" "$pattern")
    done < <(find "$dir" -name '*.rs' | grep -vE "$TEST_ONLY_FILE_RE")
  done
  counted="$(counted_scan "$pattern")"
  site_totals+=("$cls listed=$n ratchet=$counted")
  if [ "$n" != "$counted" ]; then
    echo "  SITES MISMATCH $cls: the listing has $n site(s) and the ratchet counts $counted — they are measuring different sets, so the listing a reviewer works from is not the number the gate moves."
    site_mismatches=$((site_mismatches + 1))
  fi
}

counted_scan_sites_refinements() {
  # `overflow` is scoped to `REFINEMENT_FILES` and excludes the guarded forms, so it cannot use the
  # crate walk. Mirrors `counted_scan_refinements` and checks against it the same way.
  local f ln txt n=0 counted
  for f in "${REFINEMENT_FILES[@]}"; do
    while IFS=$'\t' read -r ln txt; do
      [ -n "$ln" ] || continue
      printf '%s:%s:%s\n' "$f" "$ln" "$txt"
      n=$((n + 1))
    # The same two greps `counted_scan_refinements` runs, in the same order: a line is a site iff it
    # matches `PAT_OVERFLOW` and does *not* match `PAT_OVERFLOW_GUARDED`. Using the same engine and the
    # same order here is what makes the listing and the count provably one set (see `counted_match`).
    done < <(awk "$SITE_AWK" "$ROOT/$f" | grep -E "$PAT_OVERFLOW" | grep -vE "$PAT_OVERFLOW_GUARDED")
  done
  counted="$(counted_scan_refinements)"
  site_totals+=("overflow listed=$n ratchet=$counted")
  if [ "$n" != "$counted" ]; then
    echo "  SITES MISMATCH overflow: the listing has $n site(s) and the ratchet counts $counted."
    site_mismatches=$((site_mismatches + 1))
  fi
}

# The counted classes are **measured and reported, not enforced** (2026-09-27).
#
# They were a ratchet for two days: the number lived in `tools/type-system-baseline.tsv` and the gate
# failed in *both* directions, so any commit that added or removed an indexing or division site — most
# commits that touch arithmetic at all — had to edit that file to say so. That is a build step someone
# maintains, not a check that catches anything: `cast`/`index`/`div`/`overflow` are legal Rust, and the
# failure message said as much ("a number that fails the build whenever it moves is a build step that
# has to be edited"). So the measurement stays -- it is useful for a review, and `--sites` still lists
# the sites -- and the verdict does not.
#
# **The baseline file is gone (C255, B1).** It was not enforcing anything and had drifted 128 sites
# below the measurement (its own header records AUDIT F-16 and the reason), so its only remaining
# effect was to print a comparison against a number that was wrong. A record that cannot be right and
# is not checked is worse than no record: it reads as a ratchet to anyone who does not read the code.
# If a dated snapshot is ever wanted, it belongs in the pass record where it was taken, not in a file
# the gate half-reads.
#
# The four **hard** classes above (panic/unsafe/silent/escape) are untouched and still fail the build.
# Those are the ones that mean partiality in production code, and they are what this gate is for.
ratchet() {
  # $1 = class; $2 = measured count.
  printf '  (counted) %-6s %s site(s) — reported, not enforced; `--sites %s` prints them\n' \
    "$1" "$2" "$1"
}

# The refinement newtypes must not surrender the invariant they exist to carry.
#
# `spec/TYPE-SYSTEM.md` §1.7 states the rule — no `Deref` (which drops `P` mid-domain), no public
# accessor returning the raw inner (`.get()`), and no public tuple field (which is the same escape by
# construction) — and until this class existed nothing checked it: it was a promise in prose, unlike
# the panic/unsafe/silent classes. The tree satisfies it today (no `impl … Deref` on any refinement,
# no `.get()`, every refinement field private), so this is a ratchet that can only stay green.
#
# **All three forms are scanned.** The first two were, from the start; the public `.get()` — the
# third form `spec/TYPE-SYSTEM.md:112-115` names — was not until 2026-09-24, so the count below was
# green partly because the form was unscanned. That is the same class of defect as a tripwire whose
# bound passes on the defect it names: an instrument that cannot see what it claims to check is not
# evidence (see the header's note on `debug_assert!`).
#
# Scoped to the files that hold the refinements rather than to the workspace: a `Deref` on some
# other wrapper type is a design choice, not a type escape, and a check that fired on those would be
# switched off within a week.
REFINEMENT_FILES=(
  "shared/src/refined.rs"                      # BlockHeight, SeqNum, Port, Hash32, ShardId, NonNegI64, WireLen
  "crypto/src/hash/blake2b512_random.rs"       # SerializedRandom
  "crypto/src/hash/blake2b256_hash.rs"         # Blake2b256Hash
  "models/src/block_hash.rs"                   # BlockHash
  "models/src/block_version.rs"                # VersionSchedule
  "models/src/block/state_hash.rs"             # StateHash
  "models/src/validator.rs"                    # Validator
  "models/src/sorted.rs"                       # Sorted
  "models/src/types.rs"                        # Closed, WellScoped, FreeCount
  "rspace/src/history/radix_tree.rs"           # SerializedNode
  "rspace/src/history/key_segment.rs"          # KeySegment
  "rholang/src/util/rev_address.rs"            # Address, RevAddress
  "casper/src/protocol/channel_proxy.rs"       # OperationId
  "shared/src/typed_state.rs"                  # NonEmptyReason
)

# The types the rule is about, **named** rather than pattern-matched: the same files hold error
# types with public fields (`RefineError(pub String)`) and service structs (`AddressTools`,
# `RadixTreeImpl`), which are not refinements and would be false positives. Adding a refinement means
# adding it here, which is the point — a new invariant should touch its audit.
#
# 2026-09-24: the roster was 3 files and 7 names, and it was **stale** — eight refinement homes were
# outside it, so all three forms below were green partly because they could not see the types they
# exist for. The measure that matters: every one of these names is a struct with a private field
# whose invariant is established by a constructor, and each home is the module that defines it
# (`spec/TYPE-SYSTEM.md` §1.7; the roster is what makes "the rule is complete over its scope" true,
# since a private field can only be written in the defining module). Two of the names — `NonNegI64`,
# `WireLen` — are macro-generated in `shared/src/refined.rs` (`non_neg_signed!`, `len_newtype!`) and
# therefore have no literal `pub struct` line of their own; the completeness guard in step G1 knows
# them by their macro invocation.
REFINEMENT_TYPES=(BlockHeight SeqNum Port Hash32 ShardId NonNegI64 WireLen SerializedRandom \
  SerializedNode Blake2b256Hash BlockHash StateHash Validator Sorted Closed WellScoped FreeCount \
  KeySegment Address RevAddress VersionSchedule OperationId NonEmptyReason)

# A public `.get()` on a refinement: matched *inside* an `impl` block that names one of
# `REFINEMENT_TYPES`, not file-wide — these files also hold error types with public fields
# (`RefineError(pub String)`) whose accessors are not escapes and would be false positives.
ESCAPE_GET_AWK='
BEGIN { n = split(TYPES, t, ","); in_impl = 0; depth = 0 }
{
  # `match()` rather than `$0 ~ /…/`: only `match` is required to set `RSTART`/`RLENGTH` (mawk
  # leaves them untouched for `~`, which silently produced an empty header and a check that never
  # fired — measured 2026-09-24 with a probe).
  #
  # `[^{]*` and not `([^;{]*)`: the header ends at the body brace, and it may contain a `;` inside a
  # generic argument. `impl From<[u8; HASH32_LENGTH]> for Hash32` is exactly that shape — the old
  # class stopped at the `;`, so the header was the string `impl From<[u8;`, `Hash32` was never seen,
  # and a `pub fn get` inside that impl was invisible to the form that exists for it. (Measured
  # 2026-09-24; the file is in the roster, so this was a live blind spot, not a hypothetical one.)
  if (!in_impl && match($0, /^[[:space:]]*impl[^{]*/)) {
    header = substr($0, RSTART, RLENGTH)
    for (i = 1; i <= n; i++) {
      if (header ~ ("(^|[^[:alnum:]_])" t[i] "([^[:alnum:]_]|$)")) { in_impl = 1 }
    }
  }
  if (in_impl && $0 ~ /pub (const )?fn get[[:space:]]*(<[^>]*>)?\(/) { print NR ": " $0 }
  depth += gsub(/\{/, "{") - gsub(/\}/, "}")
  if (depth <= 0) { depth = 0; in_impl = 0 }
}
'

# --- the fourth form: a refinement rebuilt without its validator --------------------------------
#
# The three forms above are *accesses* (a `Deref`, a `.get()`, a public field). The fourth is a
# **construction**: `ShardId(format!(…))` inside `ShardId::child` before C78, `KeySegment::new`
# before C61 — a public method or constructor that mints a value of a refinement type without
# running the validator, so the invariant holds only if the author of that method got the argument
# right. The class could not see it at all until 2026-09-24: it printed green for C78 and for C61.
#
# **The rule is complete over its scope, and that is why the scope is a roster.** A refinement's
# invariant is carried by its **private field**, so a direct construction can only be written in the
# defining module — the 12 files in `REFINEMENT_FILES` (plus their child modules, which do not exist
# today: see the blind spots). Over those files, every construction of a narrow type is found, not
# sampled.
#
# **Narrow vs total is what keeps it quiet.** The inner type of a *total* refinement *is* its domain
# (`Port(u16)`, `Hash32([u8;32])`, `Validator([u8;65])`), so any inner-typed argument satisfies
# `spec/TYPE-SYSTEM.md`'s "total constructor on already-valid input" and a construction is not a
# claim. For a *narrow* refinement (`ShardId(String)`, `FreeCount(i32)`, `KeySegment(Vec<u8>)`) the
# inner type is strictly wider than the domain, so every construction is a judgement that needs a
# written reason. Measured with the split: 23 sites in 5 files; without it, the total-inner homes add
# `Self(Hash32::new(…))`-shaped false positives.
REFINEMENT_NARROW=(ShardId BlockHeight SeqNum NonNegI64 FreeCount KeySegment Sorted Closed WellScoped \
  SerializedRandom SerializedNode Address VersionSchedule NonEmptyReason)
REFINEMENT_TOTAL=(Port Hash32 WireLen BlockHash StateHash Blake2b256Hash Validator RevAddress OperationId)

# The forms: `T(…)` (C78's), `Self(…)` (the same thing one token later — a legal rewrite that must
# not evade), `T { … }` on one line (KeySegment's), `T {` with the first field on the next line
# (every construction in `rholang/src/util/rev_address.rs`), and `.map(T)` (construction by
# fn-item reference). The exclusions are each a verified false positive: a `TryFrom` impl — whose
# *body* is the validator, where the invariant is established by definition, and which is also where
# the macro-generated `NonNegI64`/`WireLen` construct — a line containing `struct|enum|trait` (a
# definition), a line containing `->` (a return type: `fn tail(&self) -> KeySegment {`), and `//`
# lines (these files' doc comments quote constructors). `Self(…)` is scoped to the impl of a narrow
# type, so a `Self(…)` inside a service struct's impl is not this class's business.
#
# Evidence is checked **at the site**, not in the file: `CTOR_EVIDENCE_WINDOW` lines above the
# construction through the construction itself. An entry's evidence regex must match there — so
# deleting the guard the entry's reason names makes the entry fail, rather than passing on a guard
# that still exists elsewhere in the file (`is_closed` is called at more than one site).
#
# **What this rule cannot see, measured rather than imagined.** Each shape below is real; the ones
# marked *absent* were searched for in the roster and are listed so that a reader knows the boundary
# of the claim instead of assuming it:
#
#  1. **A caller of a growth path.** The rule reads constructions, not call sites. `KeySegment::concat`
#     and `append` *can* exceed 127 bytes (`a.len() + b.len()`), but measured 2026-09-25 they are
#     fallible and route through `KeySegment::try_from`, and every production call site propagates
#     with `?` (`radix_tree.rs:396`, `export.rs:119-125,187,219`) — so nothing mints an out-of-domain
#     segment silently. C61 was this shape with a *total* `new`; that constructor is gone.
#  2. **A construction inside a macro.** The macro body is scanned only if it is written in one of
#     these files (`non_neg_signed!` is, so its `Ok(Self(v))` is inside a `TryFrom` and suppressed as
#     the validator). A macro defined elsewhere that expands to a construction is invisible here.
#  3. **A derive-generated construction.** `#[derive(Default)]` on `ShardId` would mint `""` without
#     one line of construction text. Nothing checks derives; `KeySegment` derives `Default`, which is
#     why its `Default` is hand-written (the allowlist entry at `key_segment.rs:44`).
#  4. **A `TryFrom` that does not actually validate.** The validator's body is suppressed by
#     definition, so a `TryFrom` that returns `Ok` unconditionally is invisible — the class trusts the
#     name the way the type system does.
#  5. **`Name::from(x)` as a fn item, or a builder delegating to a validating `TryFrom`.** The `.map(T)`
#     form catches fn-item construction; a `From` impl that wraps an unchecked `Self(..)` would be
#     caught as that construction *if* the impl is in a roster file. A builder's chain is not followed.
#  6. **A brace-form refinement in a new file nobody added to the roster.** This is why the
#     completeness guard (a follow-up unit: G1/G2/G3 per the design) exists; until it lands, a new
#     refinement home is outside every form of this class.
#  7. **A non-`pub` newtype.** The roster is public refinements; a crate-private one is not named.
#  8. **Child modules of a defining file.** A private field is visible to descendants, so a
#     `mod inner` inside a roster file could construct without being seen. Measured: none exist today
#     (`mod tests` only, and test blocks are stripped).
#  9. **A construction sharing a line with `->`.** The `->` exclusion drops the whole line, so
#     `fn tail(&self) -> KeySegment { KeySegment { value: v } }` written on one line is invisible.
#     Measured: every `->`-carrying match in the roster is a *signature* today (rustfmt's rule puts
#     bodies on their own lines), so the exclusion costs nothing now — but it is a real hole, not a
#     hypothetical one, and narrowing it means parsing the item rather than the line.
# 10. **Evidence further than the window.** A guard more than `CTOR_EVIDENCE_WINDOW` lines above its
#     construction cannot satisfy its entry; spell the guard locally or raise the window.
CTOR_EVIDENCE_WINDOW=25

ESCAPE_CTOR_AWK='
BEGIN {
  # A blank element must not become a name: the empty regex matches any line carrying a `(`, and an
  # empty *last* name silently swallowed the site it had just found (measured 2026-09-25 while
  # falsifying this class — the empty string was the last element, so `hit` was reset to "" and the
  # construction was dropped). Roster entries are names; anything else is a defect in the roster.
  k = split(TYPES, raw, ","); n = 0
  for (i = 1; i <= k; i++) if (raw[i] != "") { n++; t[n] = raw[i] }
  ne = 0
  while ((getline e < ENTRIES) > 0) {
    if (e == "" || e ~ /^#/) continue
    ne++
    efile[ne] = e; sub(/\|.*/,       "", efile[ne])
    ector[ne] = e; sub(/^[^|]*\|/,   "", ector[ne]); sub(/\|.*/, "", ector[ne])
    eev[ne]   = e; sub(/^[^|]*\|[^|]*\|/, "", eev[ne]);  sub(/\|.*/, "", eev[ne])
  }
  close(ENTRIES)
  sites = 0; in_test = 0; tdepth = 0; cur = ""; mode = ""; idepth = 0
}
function is_narrow(name,   i) { for (i = 1; i <= n; i++) if (t[i] == name) return 1; return 0 }
function braces(s,   o, c, i, ch) { o = 0; c = 0; for (i = 1; i <= length(s); i++) { ch = substr(s, i, 1); if (ch == "{") o++; else if (ch == "}") c++ } return o - c }
function strip_generics(s) { sub(/<.*/, "", s); return s }
function last_token(s,   a, k) { gsub(/[[:space:]]+$/, "", s); k = split(s, a, /[.:[:space:]]+/); return a[k] }
function report(kind, file, line, text, extra) {
  gsub(/\t/, " ", text)
  printf "%s\t%s\t%s\t%s\t%s\n", kind, file, line, text, extra
}
FNR == 1 { in_test = 0; tdepth = 0; cur = ""; mode = ""; idepth = 0 }
{
  line = $0
  # Every line is kept, including the ones the rules below skip: the evidence window reads them.
  held[FNR] = line
  if (in_test == 0 && line ~ /^[[:space:]]*#\[cfg\(test\)\]/) { in_test = 1; tdepth = 0; next }
  if (in_test) { tdepth += braces(line); if (tdepth <= 0) in_test = 0; next }

  if (match(line, /^[[:space:]]*impl[^{]*/)) {
    hdr = substr(line, RSTART, RLENGTH)
    mode = (hdr ~ /TryFrom/) ? "validator" : "impl"
    if (hdr ~ / for /) { sub(/.* for /, "", hdr); cur = strip_generics(last_token(hdr)) }
    else { sub(/^[[:space:]]*impl([[:space:]]*<[^>]*>)?[[:space:]]*/, "", hdr); cur = strip_generics(last_token(hdr)) }
    idepth = braces(line)
    next
  }
  if (idepth > 0) idepth += braces(line)
  if (idepth <= 0) { cur = ""; mode = "" }

  if (line ~ /^[[:space:]]*\/\//) next
  if (line ~ /(struct|enum|trait)/) next
  if (line ~ /->/) next
  if (mode == "validator") next

  hit = ""
  for (i = 1; i <= n; i++) if (line ~ ("(^|[^[:alnum:]_])" t[i] "[[:space:]]*[({]")) hit = t[i]
  if (hit == "" && is_narrow(cur) && line ~ /(^|[^[:alnum:]_])Self[[:space:]]*[({]/) hit = "Self:" cur
  if (hit == "") for (i = 1; i <= n; i++) if (line ~ ("\\.map[[:space:]]*\\([[:space:]]*" t[i] "[[:space:]]*\\)")) hit = "map:" t[i]
  if (hit == "") next

  sites++
  # Which allowlist entry claims this site? File suffix and construction regex, both text.
  claims = 0; who = ""
  for (j = 1; j <= ne; j++) {
    if (FILENAME !~ (efile[j] "$")) continue
    if (line ~ ector[j]) { claims++; who = j; eclaims[j]++ }
  }
  if (claims == 0) { report("UNCLAIMED", FILENAME, FNR, line); next }
  if (claims > 1)  { report("MULTI", FILENAME, FNR, line, claims); next }
  # The evidence must be present at the site (see CTOR_EVIDENCE_WINDOW).
  ev = 0
  for (k = (FNR - WINDOW > 0 ? FNR - WINDOW : 1); k <= FNR; k++) if (held[k] ~ eev[who]) ev = 1
  if (!ev) { report("NOEVIDENCE", FILENAME, FNR, line, eev[who]); next }
  report("ALLOWED", FILENAME, FNR, line, who)
}
END {
  for (j = 1; j <= ne; j++) {
    if (eclaims[j] == 0) report("STALE", "-", "-", efile[j] "|" ector[j])
  }
  printf "SITES\t%d\n", sites
}
'

# Every site above is a judgement, and its *reason* is the artefact — so the reasons live here, one
# entry per site, keyed by **text, never by line number**: the files move under this pass (every line
# in `models/src/types.rs` moved while the design was being measured), and a line-keyed entry fails
# *open* — insert a line above it and it silently points at its neighbour. The four fields are
#   <file-suffix>|<construction-regex>|<evidence-regex>|<reason>
# and an entry matching no site, or whose evidence has gone, is a hard failure — as is a site named
# by two entries. An entry *may* name several sites of the same text (the key is a text, and
# `assert_eq!(…, …)` is written twice in one file); "one entry, one site" there would be a rule about
# line numbers dressed up as a rule about text. Note the field separator is `|` and a *construction*
# pattern must therefore not contain one: today none does (measured), but that is a latent trap this
# class shares with the panic list's history — see the panic entries' note on separators.
ESCAPE_CTOR_ALLOW=(
  # --- shared/src/refined.rs -------------------------------------------------------------------
  'shared/src/refined.rs|NonNegI64\(1\)|total: .1. is non-negative|the literal 1 is in the domain; the doc states the totality argument'
  'shared/src/refined.rs|NonNegI64\(0\)|total: .0. is non-negative|the literal 0 is in the domain'
  'shared/src/typed_state.rs|then_some\(Self\(text\)\)|!text\.is_empty\(\)|`NonEmptyReason::new`: the construction is the then_some arm whose condition is that the text is non-empty'
  'shared/src/typed_state.rs|^[[:space:]]*Self\(text\)$|if text\.is_empty\(\)|`NonEmptyReason::or_fallback`: the empty branch replaces the text with a named non-empty reason before construction'
  # `saturating` is a *validated* constructor in the same sense `TryFrom` is, and it is here rather
  # than unchecked because the alternative at its call site was `try_from(..).expect(..)` — a panic in
  # production code, which this gate refuses (AUDIT C109). The guard is the branch that selects the
  # construction, not a comment about it: the `NonNegI64(v)` arm is only reached when `v < 0` is false,
  # so `v` is in the domain by the test that chose it.
  'shared/src/refined.rs|NonNegI64\(v\)|v < 0|the clamp. `NonNegI64(v)` is the else arm of `if v < 0`, so v is non-negative by the branch that selected it'
  'shared/src/refined.rs|BlockHeight\(0\)|total: .0. is non-negative|genesis height: the literal 0 is in the domain'
  'shared/src/refined.rs|BlockHeight\(self\.0\.saturating_add\(i64::from\(rhs\)\)\)|Add<NonNegI64> for BlockHeight|sum of a non-negative height and a NonNegI64; saturating, so a hypothetical overflow stays in the domain rather than wrapping negative'
  'shared/src/refined.rs|SeqNum\(0\)|total: .0. is non-negative|the literal 0 is in the domain'
  'shared/src/refined.rs|SeqNum\(self\.0\.saturating_add\(i64::from\(rhs\)\)\)|Add<NonNegI64> for SeqNum|sum of a non-negative sequence number and a NonNegI64; saturating, same argument as BlockHeight'
  'shared/src/refined.rs|ShardId\("/"\.to_string\(\)\)|non-empty ASCII|the root id: "/" is the literal its own doc calls non-empty ASCII'
  'shared/src/refined.rs|ShardId\(format!\("/\{name\}"\)\)|name\.is_ascii\(\)|C78: the appended name is validated by the same predicates TryFrom applies, so the join is ASCII and non-empty'
  'shared/src/refined.rs|ShardId\(format!\("\{\}/\{name\}", self\.0\)\)|name\.is_ascii\(\)|C78: same, on the non-root arm'
  'shared/src/refined.rs|Some\(ShardId\(self\.0\[\.\.cut\]\.to_string\(\)\)\)|rfind\(.\/.\)|a strict prefix of a valid id, cut at a `/` byte: ASCII by the invariant, non-empty because the `Some(0)` arm took the root case'
  # --- models/src/sorted.rs --------------------------------------------------------------------
  'models/src/sorted.rs|Sorted\(sort_par_term\(&par\)\)|Invariant: .self\.0 == sort_par_term|the canonicalizer runs on the way in — the construction *is* the sort'
  'models/src/sorted.rs|Sorted\(Par::default\(\)\)|The empty process is already canonical|the empty `Par` is a fixed point of the canonicalizer'
  'models/src/block_version.rs|Self\(rows\)|assert!\(!rows.is_empty\(\)|the const constructor checks the genesis row and strictly increasing heights and versions before construction'
  # --- models/src/types.rs ---------------------------------------------------------------------
  'models/src/types.rs|Some\(Closed\(par\)\)|is_closed\(&par\)|the `Closed::new` guard: the construction is inside the branch that proved closure'
  'models/src/types.rs|Some\(WellScoped \{ ctx, par \}\)|well_scoped\(&ctx, &par\)|the `WellScoped::new` guard, same shape as `Closed`'
  'models/src/types.rs|FreeCount\(0\)|The empty-pattern count|zero binds, so the free-variable count is 0 — in the domain'
  'models/src/types.rs|FreeCount\(1\)|The single-binding count|one binding, so the count is 1 — in the domain'
  'models/src/types.rs|Some\(FreeCount\(n\)\)|if n >= 0|the `FreeCount::new` guard: the construction is inside the `n >= 0` branch'
  'models/src/types.rs|FreeCount\(i32::try_from\(n\)\.unwrap_or\(i32::MAX\)\)|cannot be negative|`from_len`: the argument is a collection length, so the sign is impossible rather than checked, and saturation keeps width out of the domain'
  'models/src/types.rs|FreeCount\(self\.0\.saturating_add\(rhs\.0\)\)|impl std::ops::Add for FreeCount|sum of two non-negative counts; saturating, like the `BlockHeight`/`SeqNum` additions'
  # --- rspace/src/history/key_segment.rs -------------------------------------------------------
  'rspace/src/history/key_segment.rs|KeySegment \{ value: Vec::new\(\) \}|Total: .0. bytes|the empty segment: 0 <= 127, and the doc states it'
  # --- rholang/src/util/rev_address.rs ---------------------------------------------------------
  'rholang/src/util/rev_address.rs|Some\(Address \{|stripped\.len\(\) == ETH_ADDRESS_LENGTH|`from_eth_address`: the length guard on the branch the construction is in'
  'rholang/src/util/rev_address.rs|^[[:space:]]*Address \{|pub fn from_unforgeable|`from_unforgeable`: every field is derived from `gprivate.id` and `self.prefix` by a hash of fixed width, so the record is total on its input'
  'rholang/src/util/rev_address.rs|Ok\(Address \{|decoded\.len\(\) != address_length|`parse`: length, checksum and prefix are checked on the lines above the construction'
)

scan_ctor_escapes() {
  local narrow out kind a b c d
  narrow="$(IFS=,; echo "${REFINEMENT_NARROW[*]}")"
  # The roster must be non-empty *and* every file in it must exist, before awk is invoked: awk reads
  # **stdin** when it is given no file argument, so an empty roster would block on the terminal (or
  # consume whatever is on stdin) instead of reporting its own emptiness — measured 2026-09-25, the
  # falsifier hung here. The `[ -f ] || continue` the older loops use is the other half of the same
  # hazard: a renamed file would drop silently out of the scan and the class would stay green over a
  # home it never read.
  local roster=() rel
  for rel in "${REFINEMENT_FILES[@]}"; do
    if [ -f "$ROOT/$rel" ]; then
      roster+=("$ROOT/$rel")
    else
      note escape "$ROOT/tools/audit-type-system.sh" "-" "REFINEMENT_FILES names $rel and no such file exists — the scan would be green over a home it never read"
    fi
  done
  if (( ${#REFINEMENT_NARROW[@]} == 0 )); then
    note escape "$ROOT/tools/audit-type-system.sh" "-" "REFINEMENT_NARROW names no type — the construction scan would match nothing and report silence as safety"
    return
  fi
  if (( ${#roster[@]} == 0 )); then
    note escape "$ROOT/tools/audit-type-system.sh" "-" "the roster names no file that exists — the construction scan has nothing to read (a scan that reviewed nothing is not evidence)"
    return
  fi
  local entries_file
  entries_file="$(mktemp)"
  printf '%s\n' "${ESCAPE_CTOR_ALLOW[@]}" > "$entries_file"
  # `held[]` is the file's lines, needed for the evidence window; `window` in awk needs the value.
  out="$(awk -v TYPES="$narrow" -v ENTRIES="$entries_file" -v WINDOW="$CTOR_EVIDENCE_WINDOW" "$ESCAPE_CTOR_AWK" \
           "${roster[@]}" 2>&1)"
  rm -f "$entries_file"
  while IFS=$'\t' read -r kind a b c d; do
    case "$kind" in
      UNCLAIMED)  note escape "$a" "$b" "construction of a narrow refinement with no allowlist entry: $c" ;;
      MULTI)      note escape "$a" "$b" "construction claimed by $d allowlist entries (an entry must name one site): $c" ;;
      NOEVIDENCE) note escape "$a" "$b" "allowlist entry's evidence ($d) is not at the site: $c" ;;
      STALE)      note escape "$ROOT/tools/audit-type-system.sh" "-" "allowlist entry claims no site (stale): $c" ;;
      ALLOWED)    printf '  (allowed) %s:%s — %s\n' "${a#"$ROOT/"}" "$b" "${ESCAPE_CTOR_ALLOW[$((d - 1))]##*|}" ;;
      SITES)      ctor_sites="$a" ;;
      *)          [ -n "$kind" ] && printf '  (ctor scan) %s\n' "$kind" ;;
    esac
  done <<<"$out"
  # The clause that keeps this class honest about itself: a scan that reviewed nothing is not
  # evidence, and neither is one that reviewed nothing *because* it failed to run.
  printf '  (reviewed) %s narrow-refinement construction(s) in %s file(s)\n' "${ctor_sites:-0}" "${#REFINEMENT_FILES[@]}"
  if (( ${ctor_sites:-0} == 0 )); then
    note escape "$ROOT/tools/audit-type-system.sh" "-" "the construction scan reviewed no sites at all — the awk found nothing to look at (bad roster, bad extraction, or a regex that cannot match)"
  fi
}

# --- the completeness guard: the two rosters check themselves ------------------------------------
#
# Everything above is complete *over its scope*, and the scope is two hand-maintained lists — so their
# completeness is the one thing they cannot check about themselves. A new refinement in a file nobody
# added to `REFINEMENT_FILES` is outside every form of this class, silently. This guard derives the
# refinement-shaped newtypes of the workspace and fails when one appears in neither
# `REFINEMENT_TYPES` nor the exemptions table below.
#
# What "refinement-shaped" means here, and what it cannot mean:
#   G1   `pub struct Name(<generics>)?(` with no `pub` inside the parens — a tuple newtype whose field
#        is private, which is the shape every refinement in the roster has. A public field is excluded
#        because the class flags that form directly (it is an escape, not a refinement).
#   G1b  an invocation of a macro **defined in the same file** whose first argument is CamelCase:
#        this is how `non_neg_signed!(NonNegI64, i64)` and `len_newtype!(WireLen, u32)` are found. The
#        same-file clause is what keeps `assert_eq!(LENGTH, 32)` out, and it is deliberately coarse —
#        a same-file macro that expands to a *unit* struct is a false positive, and the net only sees
#        an argument written on the invocation'\''s first line. Both limits are measured in the
#        exemptions below rather than hidden.
#   G2   `pub struct Name { … }` whose fields are all private, **restricted to the roster'\''s files**:
#        workspace-wide that shape is ~125 structs, nearly all service types with private fields for
#        encapsulation, and a check that fired on all of them would be switched off within a week. In
#        the 12 homes it is 6 names, and this is the half that would catch a brace-form refinement in
#        a file already in the roster.
#
# A non-`pub` newtype is *not* derived (the roster is public refinements), and neither is a refinement
# behind a macro defined in another file: both remain blind spots, recorded in the construction rule'\''s
# list above.
#
# The exemptions are the same kind of artefact as the entries above — one line per name, with the
# reason it is not a refinement — and an exemption that matches nothing derived is a hard failure.
REFINEMENT_EXEMPT=(
  'rspace/src/native_store.rs;;BlockNativeEffects;;G1;;a capability-shaped wrapper, not a narrow refinement: every `BTreeMap<u32, Vec<NativeStoreAction>>` is a valid value because the key type itself is the deploy ordinal. `from_drain` refuses unattributed writes at the drain boundary, but `from_map` is total over the wrapper inner domain'
  'crypto/src/public_key.rs;;PublicKey;;G1;;a wrapper, not a refinement: `PublicKey::new(bytes: Vec<u8>)` accepts any bytes, so there is no domain a validator could establish. Recorded as a finding rather than fixed — `crypto/` is another writer'"'"'s lane, and a 65-byte key would make this a refinement with a validator'
  'crypto/src/encryption/x25519.rs;;StaticKey;;G1;;a wrapper, not a refinement, for the same reason `PrivateKey` is one: `StaticKey::from_bytes([u8; 32])` accepts any 32 bytes, so there is no domain for a validator to reject anything from. What the newtype buys is a redacting `Debug` and zeroing on drop — the `PrivateKey` pair and its stated limits — not an invariant'
  'rspace/src/scheduled_space.rs;;ReleaseToken;;G1;;a marker: the field is `()`, so there is no wider domain for a validator to reject anything from'
  'casper/src/protocol/casper_message_protocol.rs;;BlockMessageSerde;;G1b:impl_serde;;`impl_serde!` expands to `pub struct $serde;` — a unit struct, not a newtype; a false positive of the macro net'
  'casper/src/protocol/casper_message_protocol.rs;;BlockRequestSerde;;G1b:impl_serde;;as `BlockMessageSerde`: a unit struct from the same macro'
  'casper/src/protocol/casper_message_protocol.rs;;HasBlockSerde;;G1b:impl_serde;;as `BlockMessageSerde`: a unit struct from the same macro'
  'casper/src/protocol/casper_message_protocol.rs;;BlockRangeSerde;;G1b:impl_serde;;as `BlockMessageSerde`: a unit struct from the same macro'
  'crypto/src/hash/blake2b512_random.rs;;Blake2b512Random;;G2;;an RNG state machine: every field is private and internally maintained, and there is no wider input type a validator could reject. Its *serialized* form does carry that invariant, and that one is `SerializedRandom`, in the roster'
  'rspace/src/history/radix_tree.rs;;RadixTreeImpl;;G2;;a service struct: a store handle and its locks, private because the fields are the implementation, not because an invariant is carried'
  'rholang/src/util/rev_address.rs;;AddressTools;;G2;;a parser/tool holding `prefix`/`key_length`/`checksum_length`: private for encapsulation, with no invariant beyond "these are the parameters it was built with"'
  'rspace/src/read_path_census.rs;;Clock;;G1;;a timing wrapper, not a refinement: the field holds the instant a measurement started, and every value it can hold is in the domain. It exists so that one `cfg` lives in one place — `Instant::now()` **panics** on `wasm32-unknown-unknown` and this crate is built for it — and `elapsed()` is total on both targets, returning `Duration::ZERO` where there is no clock. There is no invariant for a validator to reject anything from (#364)'
  'rholang/src/read_path_census.rs;;Clock;;G1;;as the `rspace` census `Clock`: the same timing wrapper for the same wasm32 reason, total on both targets and carrying no invariant a validator could establish (#364)'
  'models/src/casper/protocol/casper_message.rs;;ChainDomain;;G1;;a wrapper, not a refinement: every 32-byte value is a valid genesis identity, so there is no wider input a validator could reject. `from_hex` validates the hex encoding, not a narrower domain; the separation from `GenesisBuild` is the `DeployDomain` enum, not this field'
  'comm/src/transport/stream_handler.rs;;StreamState;;G1;;an opaque phase-state enum wrapper, not a value newtype: its variants hold the phase-specific data and only the transition functions construct them; the derived-newtype form is a false positive'
)

# **The public-field newtype, derived semantically (AUDIT C131).** The tuple form used to be derived
# only when its inner text held no `pub`, on the premise that "a public field is excluded because the
# class flags that form directly" — G1's old justification. But the class's public-field alternative
# is built by iterating `REFINEMENT_TYPES`, so it fires only on the twenty already-rostered names; for
# a *new* name the form was flagged by nothing at all. Measured: appending
# `pub struct ZzProbe2(pub u16);` to a roster file left the derived count at 28 and the class silent.
#
# A public field is an escape only on a type whose invariant a private field would carry, and this
# workspace has 27 public-field newtypes that are not refinements (`ParsingError`, `PeerId`, `Base16`,
# `AlwaysEqual`, the nine `proc_ast` wrappers, …), so widening this to every `pub` field would flag 27
# legitimate types to catch an unknown number of real ones — and this class is *hard*, so every one of
# those would have to be resolved before the gate could run. The rule is therefore the **semantic**
# one: a tuple newtype with a public field **whose file also implements `TryFrom` for it** is derived,
# because that is exactly the shape of the defect — a validating constructor beside a field that walks
# around it. `TryFrom` rather than "any validating function": it is the validation entry point this
# workspace's refinements are built on, and it is decidable from one line.
#
# The promotion is per **file**: a `pub struct X(pub T)` is buffered, and an `impl TryFrom<…> for X`
# anywhere in the same file promotes it at the file's end (either order, since the flush is at the
# boundary). A same-named type in another file could promote it too; names are unique across this
# workspace, and the answer to a false positive is the completeness guard, which asks a human to look
# rather than deciding silently.
ESCAPE_ROSTER_AWK='
function braces(s,   o, c, i, ch) { o = 0; c = 0; for (i = 1; i <= length(s); i++) { ch = substr(s, i, 1); if (ch == "{") o++; else if (ch == "}") c++ } return o - c }
function flush_public_fields(   k) {
  for (k in pf_pending) if (k in pf_tryfrom) print pf_file[k] "\t" k "\tG1v"
  delete pf_pending; delete pf_file; delete pf_tryfrom
}
FNR == 1 { delete macros; flush_public_fields() }
/^[[:space:]]*macro_rules![[:space:]]*[a-z_][A-Za-z0-9_]*/ {
  m = $0; sub(/^[[:space:]]*macro_rules![[:space:]]*/, "", m); sub(/[^A-Za-z0-9_].*$/, "", m); macros[m] = 1
}
match($0, /^[[:space:]]*pub struct[[:space:]]+[A-Z][A-Za-z0-9_]*/) {
  name = $0; sub(/^[[:space:]]*pub struct[[:space:]]+/, "", name); sub(/[^A-Za-z0-9_].*$/, "", name)
  if ($0 ~ /^[[:space:]]*pub struct[[:space:]]+[A-Z][A-Za-z0-9_]*([[:space:]]*<[^>]*>)?[[:space:]]*\(/) {
    inner = $0; sub(/^[^()]*\(/, "", inner)
    if (inner !~ /(^|[^A-Za-z0-9_])pub([^A-Za-z0-9_]|$)/) print FILENAME "\t" name "\tG1"
    else { pf_pending[name] = 1; pf_file[name] = FILENAME }
  }
}
/^[[:space:]]*impl[^;]*TryFrom/ {
  if (match($0, /for[[:space:]]+[A-Z][A-Za-z0-9_]*/)) {
    v = substr($0, RSTART, RLENGTH); sub(/for[[:space:]]+/, "", v); pf_tryfrom[v] = 1
  }
}
match($0, /^[[:space:]]*[a-z_][A-Za-z0-9_]*!/) {
  mac = $0; sub(/^[[:space:]]*/, "", mac); sub(/!.*$/, "", mac)
  if (mac in macros) {
    rest = $0; sub(/^[^(]*\(/, "", rest)
    if (rest ~ /^[[:space:]]*[A-Z][A-Za-z0-9_]*[[:space:]]*,/) {
      nm = rest; sub(/^[[:space:]]*/, "", nm); sub(/[^A-Za-z0-9_].*$/, "", nm)
      print FILENAME "\t" nm "\tG1b:" mac
    }
  }
}
match($0, /^[[:space:]]*pub struct[[:space:]]+[A-Z][A-Za-z0-9_]*[[:space:]]*\{/) {
  name = $0; sub(/^[[:space:]]*pub struct[[:space:]]+/, "", name); sub(/[^A-Za-z0-9_].*$/, "", name)
  body = $0; sub(/^[^{]*\{/, "", body); depth = braces($0)
  while (depth > 0 && body !~ /pub/) { if ((getline nxt) <= 0) break; body = body " " nxt; depth += braces(nxt) }
  if (body !~ /(^|[^A-Za-z0-9_])pub([^A-Za-z0-9_]|$)/) print FILENAME "\t" name "\tG2"
}
END { flush_public_fields() }
'

REFINEMENT_EXEMPT_CLAIMS=()

is_rostered_type() {
  local n="$1" t
  for t in "${REFINEMENT_TYPES[@]}"; do
    [[ "$t" == "$n" ]] && return 0
  done
  return 1
}

scan_ctor_guard() {
  local c dir f line name form i exempt_claims=() rostered=0 derived=0
  local n_exempt=${#REFINEMENT_EXEMPT[@]}
  for ((i = 0; i < n_exempt; i++)); do exempt_claims[i]=0; done
  # The brace form is derived only for the roster'\''s files (see G2 above); the other two forms are
  # workspace-wide.
  local roster_files=() rel
  for rel in "${REFINEMENT_FILES[@]}"; do roster_files+=("$ROOT/$rel"); done
  local all_files=()
  for c in "${CRATES[@]}"; do
    dir="$ROOT/$c/src"
    [ -d "$dir" ] || continue
    while IFS= read -r f; do all_files+=("$f"); done < <(find "$dir" -name '*.rs' | grep -vE "$TEST_ONLY_FILE_RE")
  done
  # ONE awk pass over every non-test `.rs` in the workspace (the design'\''s measure: 0.14 s), not one
  # per file — a fork per file cost 1.4 s, measured, for the same answer.
  # **And the pass must be given files.** `awk` with no file argument reads **stdin**, so an empty
  # workspace does not make this check fail — it makes it *block forever*: measured 2026-09-25 on a
  # scratch copy with `CRATES=(nosuchcrate)`, which sat at 0 % CPU for an hour and a half before it was
  # killed. A completeness check that cannot terminate is a defect in the check, so the empty case is
  # named here and never reaches awk.
  if (( ${#all_files[@]} == 0 )); then
    note escape "$ROOT/tools/audit-type-system.sh" "-" \
      "the completeness guard found no source file to derive from — a derivation that has nothing to read is not evidence (and must not be handed to awk, which would read stdin)"
    return
  fi
  while IFS=$'\t' read -r f name form; do
      [ -n "$name" ] || continue
      if [[ "$form" == "G2" ]]; then
        local in_roster=0 rf
        for rf in ${roster_files[@]+"${roster_files[@]}"}; do [[ "$rf" == "$f" ]] && in_roster=1; done
        (( in_roster )) || continue
      fi
      derived=$((derived + 1))
      if is_rostered_type "$name"; then
        rostered=$((rostered + 1))
        continue
      fi
      local claimed=0
      for ((i = 0; i < n_exempt; i++)); do
        local ef en efo er
        parse_entry "${REFINEMENT_EXEMPT[i]}" ef en efo er
        [[ "$ef" == "$name" || -z "$ef" ]] && { :; }
        # the entry names the file and the type; the form is recorded so a changed shape is visible
        case "$f" in *"$ef") ;; *) continue ;; esac
        [[ "$en" == "$name" ]] || continue
        [[ "$efo" == "$form" ]] || continue
        claimed=1; exempt_claims[i]=$(( ${exempt_claims[i]} + 1 ))
      done
      if (( claimed == 0 )); then
        note escape "$f" "-" "a refinement-shaped newtype is in neither REFINEMENT_TYPES nor REFINEMENT_EXEMPT ($form: $name) — add it to the roster (and to the construction allowlist) or exempt it with a reason"
      fi
  done < <(awk "$ESCAPE_ROSTER_AWK" ${all_files[@]+"${all_files[@]}"})
  for ((i = 0; i < n_exempt; i++)); do
    if (( ${exempt_claims[i]:-0} == 0 )); then
      local ef2 en2 efo2 er2
      parse_entry "${REFINEMENT_EXEMPT[i]}" ef2 en2 efo2 er2
      note escape "$ROOT/tools/audit-type-system.sh" "-" "exemption matches nothing derived (stale): $ef2 / $en2 ($efo2)"
    fi
  done
  # The counts must be honest about themselves: `exempt` is the number of entries that actually
  # claimed a derived name, not `derived - rostered` (which would swallow the names this guard is
  # about to fail on).
  local exempt_named=0
  for ((i = 0; i < n_exempt; i++)); do exempt_named=$(( exempt_named + ${exempt_claims[i]:-0} )); done
  printf '  (reviewed) %s refinement-shaped newtype(s) derived; %s in REFINEMENT_TYPES, %s exempt, %s named above\n' \
    "$derived" "$rostered" "$exempt_named" "$(( derived - rostered - exempt_named ))"
  if (( derived == 0 )); then
    note escape "$ROOT/tools/audit-type-system.sh" "-" "the completeness guard derived no newtype at all — a derivation that silently finds nothing passes silently, which is the failure this guard exists to prevent"
  fi
}

scan_escapes() {
  local f name pattern line text c dir
  # **Every crate, not the eleven refinement homes** (AUDIT C127). Rust's coherence rule requires a
  # `Deref` impl's type to be local to the *crate*, not to the module that defines it — so
  # `impl Deref for Hash32` in a sibling file surrenders exactly the invariant this class exists to
  # protect, and iterating `REFINEMENT_FILES` could not see it. Measured with a control pair: the
  # byte-identical impl in a sibling file printed `OK … rc=0`, while the copy appended to
  # `shared/src/refined.rs` printed `FAIL: 1 hard violation(s)`. The `.get()` form moves with it for the
  # same reason: `ESCAPE_GET_AWK` scopes by the *type name* in scope, and a file boundary changes
  # nothing about which names are in scope.
  #
  # The public-field alternative stays name-scoped, and that is deliberate rather than an oversight:
  # a `pub` field is an escape only on a type whose invariant the private field carries, and this
  # workspace has **27** public-field newtypes that are not refinements (`ParsingError(pub String)`,
  # `PeerId(pub Option<String>)`, `Base16(pub Vec<u8>)`, `AlwaysEqual<T>(pub T)`, …) — a syntactic
  # rule cannot tell them from a refinement, which is AUDIT C131's open question rather than its fix.
  pattern='impl[^;{]*Deref[^;{]*for'
  for name in "${REFINEMENT_TYPES[@]}"; do
    pattern="$pattern|pub struct ${name}\(pub "
  done
  local types
  types="$(IFS=,; echo "${REFINEMENT_TYPES[*]}")"
  for c in "${CRATES[@]}"; do
    dir="$ROOT/$c/src"
    [ -d "$dir" ] || continue
    while IFS= read -r f; do
      # `grep -n` on the stripped file, so the reported line is the file's own: filtering through more
      # pipes first (as the `scan` classes do with their comment stripper) renumbers the stream.
      while IFS=: read -r line text; do
        [ -n "$line" ] || continue
        note escape "$f" "$line" "$text"
      done < <(awk "$STRIP_AWK" "$f" | grep -nE "$pattern")
      # The public `.get()` form, scope-tracked (see `ESCAPE_GET_AWK`).
      while IFS=: read -r line text; do
        [ -n "$line" ] || continue
        note escape "$f" "$line" "$text"
      done < <(awk -v TYPES="$types" "$ESCAPE_GET_AWK" "$f")
    done < <(find "$dir" -name '*.rs' | grep -vE "$TEST_ONLY_FILE_RE")
  done
  scan_ctor_escapes
  scan_ctor_guard
}

run_class() {
  local cls="$1"
  echo "===== class: $cls ====="
  case "$cls" in
    # `(debug_)?assert` rather than `\bassert`: a word boundary is a boundary between a word and a
    # non-word character, and `_` *is* a word character, so `\bassert` never matched `debug_assert!` —
    # the four production `debug_assert!`s were invisible to the class that exists for them until
    # 2026-09-24 (see the header). The preceding-character class keeps `xassert!` out.
    # `[[:space:]]` and not `\s`: the pattern is a *dynamic* regex to awk, and `\s` is a GNU
    # extension to it (grep accepts it, mawk does not) — a site matched by grep and missed by awk
    # would be a check that went quiet on one implementation.
    panic)   scan_panic '\.unwrap\(\)|\.expect\(|panic!|unreachable!|todo!|unimplemented!|(^|[^[:alnum:]_])(debug_)?assert(_eq|_ne)?!\(|unwrap_or_else\([[:space:]]*\|\|[[:space:]]*panic!' ;;
    # **Every `unsafe` form, not only the block** (AUDIT C130): `unsafe[[:space:]]*\{` matched
    # `unsafe { … }` and nothing else, so an `unsafe fn`/`unsafe impl`/`unsafe trait`/`unsafe extern`
    # was green — and in edition 2021 `unsafe_op_in_unsafe_fn` is allow-by-default, so an `unsafe fn`
    # body may dereference raw pointers with no block at all. `unsafe_code` (the lint name, in an
    # attribute) does not match: the alternation requires the keyword to be followed by whitespace and
    # a block or a declaration keyword. The classes' other half is the compiler: `#![forbid(unsafe_code)]`
    # sits at the root of every crate in this workspace, so the pattern is now the *belt* and the lint
    # is the structural check.
    unsafe)  scan unsafe 'unsafe[[:space:]]*(\{|fn|impl|trait|extern)' ;;
    # **Read whole, not line by line** (AUDIT C126): `grep -E` sees one line at a time, so a chain
    # rustfmt wrapped — `try_from(..)` ending a line, `.unwrap_or(0)` starting the next — could not
    # match, and the class went green over a live violation while catching its single-line twin three
    # lines away in the same file. Reachable by ordinary formatting, not by an attacker. `\s*` between
    # the call and its method is what closes it; `from\(([^()]|\([^()]*\))*\)` allows the one level of
    # nesting `try_from(DeployDataProto::decode(bytes))` needs, and perl's `.` does not cross newlines
    # without `/s`, so nothing here can match further than it should.
    silent)  scan_spanning silent 'try_into\(\)(?:\s|\d+\t)*\.(?:\s|\d+\t)*(unwrap|expect)\(|try_(into\(\)|from\(([^()]|\([^()]*\))*\))(?:\s|\d+\t)*\.(?:\s|\d+\t)*unwrap_or\((?:\s|\d+\t)*(0|_default\(\))|\.parse(::<[^>]+>)?\(\)(?:\s|\d+\t)*\.(?:\s|\d+\t)*unwrap_or\((?:\s|\d+\t)*(0|_default\(\))|\.await(?:\s|\d+\t)*\.ok\(\)|\.await(?:\s|\d+\t)*\.unwrap_or_default\(\)' ;;
    # **The un-counted poison recovery** (C253 E2). Read whole, like `silent`, and for the same
    # reason: a chain rustfmt wrapped is still the same recovery. **The receiver is deliberately not
    # part of the pattern** — the banned thing is the tail, and every attempt to rewrite the receiver
    # instead (`X.lock().unwrap_or_else(..)` -> `mlock(&X)`) produced a broken borrow at 30 files,
    # because at most sites the receiver is an expression whose guard would dangle. There is no
    # allow-list: the tree holds zero of these, `shared/src/lock.rs` is the one door, and
    # `verify_poison_probe` is what keeps a zero-site class from going quietly blind.
    #
    # The third alternative is the same recovery spelled as a match arm. It cannot match the door
    # itself: `lock.rs`'s arm calls `note_poison();` first, and `[^;]*` stops at that semicolon.
    poison)  scan_spanning poison "$PAT_POISON"
             verify_probe poison "$POISON_PROBE" "$POISON_PROBE_SHAPES" "$PAT_POISON" ;;
    # **The discarded send** (C254's E6b). Same shape as `poison` — read whole, no allow-list, a probe
    # because zero sites cannot fail — for the same reason: the decision ("this receiver may be gone") is
    # legitimate, and what was missing is any way to tell a node that took it from a node that did not.
    discard) scan_spanning discard "$PAT_DISCARD"
             verify_probe discard "$DISCARD_PROBE" "$DISCARD_PROBE_SHAPES" "$PAT_DISCARD" ;;

    # The counted classes list through `counted_scan_sites`, so **the listing is exactly the set the
    # ratchet measures** — always, not only under `--sites`. They used to list through `scan`, which
    # keeps comments (the count strips them) and reported stripped-stream line numbers (see
    # `STRIP_AWK_N`): a reviewer auditing "the 336 cast sites" was handed 337 lines, at wrong numbers,
    # of which 9 were not counted and 8 counted ones were missing. A listing that is not the measured
    # set is not an audit trail. `unsafe` keeps `scan` — and `note` is what increments
    # `hard_failures` for it — while `silent` reads whole files through `scan_spanning` since
    # AUDIT C126, whose listings are numbered by `STRIP_AWK_N`. This comment said both keep `scan`
    # for a day after that stopped being true, which is how a stale sentence outlives the code it
    # describes. See `scan_spanning` for the count that regression cost (AUDIT C159).
    cast)    counted_scan_sites cast "$PAT_CAST"
             ratchet cast "$(counted_scan "$PAT_CAST")" ;;
    lax)     counted_scan_sites lax "$PAT_LAX"
             ratchet lax "$(counted_scan "$PAT_LAX")" ;;
    get)     counted_scan_sites get "$PAT_GET"
             ratchet get "$(counted_scan "$PAT_GET")" ;;
    # The two classes the 2026-09-26 audit found the gate could not see at all. They are counted
    # rather than listed: printing 313 indexing sites each run would bury the sites that matter, and
    # what makes a class actionable is knowing that the number moved.
    index)
      if (( SITES_MODE )); then counted_scan_sites index "$PAT_INDEX"; fi
      ratchet index "$(counted_scan "$PAT_INDEX")" ;;
    div)
      if (( SITES_MODE )); then counted_scan_sites div "$PAT_DIV"; fi
      ratchet div "$(counted_scan "$PAT_DIV")" ;;
    overflow)
      if (( SITES_MODE )); then counted_scan_sites_refinements; fi
      ratchet overflow "$(counted_scan_refinements)" ;;
    escape)  scan_escapes ;;
    *)
      echo "unknown class: $cls (expected panic|unsafe|silent|escape|cast|lax|get|index|div|overflow)" >&2
      exit 2
      ;;
  esac
  # The marker, and it is the last statement so that only a class which ran to the end records it.
  CLASSES_DONE+=("$cls")
}

# `--sites` is a flag, not a class: it changes what a counted class prints, never what it measures.
# Filtering it out here (rather than teaching `run_class` about it) keeps the class list — and so the
# completeness guard below — exactly what it was.
SITES_MODE=0
FILES_MODE=0
_cls_args=()
for _a in "$@"; do
  case "$_a" in
    --sites) SITES_MODE=1 ;;
    --files) FILES_MODE=1 ;;
    *) _cls_args+=("$_a") ;;
  esac
done

# `--files` prints the **roster every class in this file scans** — the non-test `.rs` of `CRATES`'s
# `src/` — one relative path per line, and exits. It is the `--sites` idiom one level out: `--sites`
# answers "which sites does the ratchet count", this answers "which files does any of it read".
#
# Why it exists. `spec/REVIEW-LEDGER.md` is an audit instrument whose `file` kind is a denominator —
# "N of the M production files have been reviewed" — and the plan that built it carried **358** for M.
# That number had no derivation: measured 2026-09-26, *no* definition of "production file" in this tree
# yields 358 (the walk below gives 350; every `.rs` outside `legacy/` and `target/` gives 402). A
# denominator that nothing recomputes is the defect this ledger exists to close, so the ledger must not
# carry a second definition of the set this file already walks — two definitions can disagree, and the
# one a reviewer works from would then not be the one the gate moves. That is the argument
# `counted_scan_sites` makes for `--sites`, applied to the file roster.
print_file_roster() {
  local c dir f n=0
  for c in "${CRATES[@]}"; do
    dir="$ROOT/$c/src"
    [ -d "$dir" ] || continue
    while IFS= read -r f; do
      printf '%s\n' "${f#"$ROOT/"}"
      n=$((n + 1))
    done < <(find "$dir" -name '*.rs' | grep -vE "$TEST_ONLY_FILE_RE" | sort)
  done
  # A roster walk that finds nothing is not evidence, and it is the failure that would look like a
  # clean ledger: every class above would report 0 sites and the summary would print OK.
  if (( n == 0 )); then
    echo "FAIL: the file roster is empty — CRATES/TEST_ONLY_FILE_RE no longer describe this tree, and a denominator of zero is not a measurement." >&2
    exit 1
  fi
}

if (( FILES_MODE )); then
  print_file_roster
  exit 0
fi

if [ "${#_cls_args[@]}" -eq 0 ]; then
  classes=(panic unsafe silent escape poison discard cast lax get index div overflow)
else
  classes=("${_cls_args[@]}")
fi
for cls in "${classes[@]}"; do
  run_class "$cls"
done

# The framework holds itself to the rule the completeness guard applies to its own derivations (a
# derivation that finds nothing is a hard failure): a class that did not finish is a failure here,
# whether or not it managed to increment the counter on its way out.
missing=()
for cls in "${classes[@]}"; do
  [[ " ${CLASSES_DONE[*]-} " == *" $cls "* ]] || missing+=("$cls")
done
if (( ${#missing[@]} > 0 )); then
  echo "FAIL: class(es) did not finish: ${missing[*]} — their findings are missing from the summary below, which would otherwise report OK."
  exit 1
fi

echo
echo "===== summary ====="
# The listing and the number must agree. Checked before the other two so that a drifted listing is
# reported as what it is — an audit trail that does not describe what the gate measures — rather than
# being masked by an unrelated failure above it.
if [ "$site_mismatches" -gt 0 ]; then
  echo "FAIL: $site_mismatches counted class(es) list a different set of sites than they ratchet."
  exit 1
fi
if [ "$hard_failures" -gt 0 ]; then
  echo "FAIL: $hard_failures hard violation(s) (panic/unsafe/silent/escape/poison/discard) in production code."
  exit 1
fi
if (( SITES_MODE )) && [ "${#site_totals[@]}" -gt 0 ]; then
  echo
  echo "  site listings corroborated against the counts above:"
  for _t in "${site_totals[@]}"; do echo "    $_t"; done
fi
echo "OK: no hard production violations (panic/unsafe/silent/escape/poison/discard) in production code."
echo "    The counted classes (cast/lax/get/index/div/overflow) are reported above and not enforced."
# **What a green panic class is a statement about** (C255, B2). The panic class is satisfied by an
# allow-list, and an allow-list is a statement about the sites it *lists* — never about the ingress
# discipline those sites depend on. The audit's L1 found that limit by re-walking all 29 entries with
# C97's question ("what makes this unreachable, and what would make it reachable again?"); nothing
# about a run on a *different* day could have found it. This line prints that limit on every green run,
# because the caveat lived in the file's header where a reader who is looking at a green build does not
# go.
echo "    The panic class is an allow-list: a green result here is evidence about the sites this file"
echo "    lists, and never about the ingress discipline that keeps each one unreachable. A site that is"
echo "    reachable because a *caller* changed cannot fail this gate — only a re-walk can find it."
# **And a site key can be coarser than a site** (C255, B3). An entry is keyed on its `file;;site-regex`
# pair — on *text*, never on a line number, because a line-keyed entry fails **open** (insert a line
# above and it silently claims its neighbour while the staleness check stays green). The cost of that
# choice is that two occurrences of the same text in one file share an entry, so one review can be
# standing behind several sites. The number is printed because it was previously invisible: a reader of
# this list could not tell a one-site entry from a twenty-site one.
echo "    ${#WHITELIST_PANIC[@]} entries are keyed on \`file;;regex\`, never on a line number — a"
echo "    line-keyed entry fails *open*, which the header states. One entry can therefore cover several"
echo "    sites of identical text in one file, and this run does not count them: the staleness check only"
echo "    proves each key claimed at least one site, not exactly one."
