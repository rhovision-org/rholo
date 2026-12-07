## What this changes

<!-- One concern. The surface, the before/after behaviour, and the consumer it serves. -->

## Policy check

<!-- The four-question test in docs/src/contributor/contribution-policy.md. -->

- [ ] It corrects a defect or ambiguity in a surface the node already publishes (not a hypothetical extension).
- [ ] It changes only that surface's semantics — no new asset kind, state field, wire form, accessor family or authority domain.
- [ ] The consumer and the concrete gain over what already exists are named below.
- [ ] Existing shapes plus a documented translation cannot carry the gain (or this PR is that translation).
- [ ] If this is a design memo or decision proposal, it is an issue/decision record, not this PR.

## Type impact

<!-- Does this add a type, kind, wire form, state field or accessor? If yes: why can no existing
shape carry the gain, and which accepted decision record authorises it? "None" is the normal answer. -->

## Non-claims

<!-- What this deliberately does not promise. A PR with no non-claims is a warranty. -->

## Law / register impact

<!-- Name the row. In-place amendment, or a second home? If this changes how a law is stated, link
the accepted decision. If none, say so. -->

## Evidence

- [ ] Targeted tests
- [ ] Required gates green (`make check-docs`, `make check-register`, the formal gate as applicable)
- [ ] No red-by-design test used as an argument
- [ ] Stacked PR retargeted before its base merges (if applicable)
