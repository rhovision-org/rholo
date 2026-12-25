import Rchain.Typed.State

/-!
# Law 132b/c — admitted wire envelopes and stream state

This is the messaging slice of Law 132. A raw `Protocol` wire value has two optional fields (`header`
and `message`). The old domain handler read them with `Option` matches and could return "handled"
without either being present. The model splits the value at the boundary:

* `RawWire` is the untrusted shape; `admitEnvelope` either builds an `Envelope` with both fields present, or
  returns a `Rejected` carrying a non-empty reason;
* the stream state is indexed by phase, so a data chunk before the header, a second header, or a
  completed stream with the wrong length cannot inhabit the receiving/complete state;
* `to_result` exists only on the complete phase.

The admitted envelope carries its sender as data; the transport's certificate binding is the
existing receiver guard (`comm/src/transport/grpc_transport_receiver.rs`) and remains the trusted
boundary. What this model removes is the domain handler's ability to manufacture a half-envelope.
-/

set_option autoImplicit false

namespace Rchain
namespace Typed
namespace Messaging

open Rchain.Typed

/-- The untrusted wire shape: both header and payload are optional, as in the generated proto. -/
structure RawWire where
  header : Option String
  payload : Option String

/-- An admitted envelope has both a header and a payload, each non-empty. -/
structure Envelope where
  header : String
  headerNonempty : header ≠ ""
  payload : String
  payloadNonempty : payload ≠ ""

/-- The boundary result. A rejected wire value names why it did not enter. -/
inductive Admission where
  | admitted (e : Envelope)
  | rejected (reason : Reason)

/-- The validated constructor. An empty or missing field is a named reject, never an `Envelope`. -/
def admitEnvelope (raw : RawWire) : Admission :=
  match raw.header, raw.payload with
  | none, _ => .rejected ⟨"missing-header", by decide⟩
  | _, none => .rejected ⟨"missing-payload", by decide⟩
  | some h, some p =>
      if hh : h = "" then
        .rejected ⟨"empty-header", by decide⟩
      else if hp : p = "" then
        .rejected ⟨"empty-payload", by decide⟩
      else
        .admitted ⟨h, hh, p, hp⟩

/-- A missing header is refused, not turned into an envelope. -/
theorem a_headerless_wire_is_refused :
    admitEnvelope ⟨none, some "x"⟩ = Admission.rejected ⟨"missing-header", by decide⟩ := rfl

/-- A missing payload is refused, not turned into an envelope. -/
theorem a_payloadless_wire_is_refused :
    admitEnvelope ⟨some "h", none⟩ = Admission.rejected ⟨"missing-payload", by decide⟩ := rfl

/-- Every rejection names a non-empty reason. -/
theorem a_rejected_envelope_names_its_reason (raw : RawWire) :
    ∀ r, admitEnvelope raw = Admission.rejected r → r.text ≠ "" := by
  intro r h
  rcases raw with ⟨header, payload⟩
  cases header with
  | none =>
      simp [admitEnvelope] at h
      subst r; decide
  | some hd =>
      cases payload with
      | none =>
          simp [admitEnvelope] at h
          subst r; decide
      | some pl =>
          by_cases hh : hd = ""
          · simp [admitEnvelope, hh] at h
            subst r; decide
          · by_cases hp : pl = ""
            · simp [admitEnvelope, hh, hp] at h
              subst r; decide
            · simp [admitEnvelope, hh, hp] at h

/-- The stream header carried by the first chunk. -/
structure StreamHeader where
  typeId : String
  sender : String
  contentLength : Nat
  compressed : Bool

/-- The stream phases. -/
inductive Phase where
  | awaitingHeader
  | receiving
  | complete
  | failed
deriving DecidableEq, Repr

/-- A receiving stream has a header and a byte count within its declared length. -/
structure ReceivingState where
  header : StreamHeader
  received : Nat
  within : header.compressed = true ∨ received ≤ header.contentLength

/-- A complete stream has received exactly its declared length. -/
structure CompleteState where
  header : StreamHeader
  received : Nat
  exact : header.compressed = true ∨ received = header.contentLength

/-- A failed stream names why it failed. -/
structure FailedState where
  reason : Reason

/-- The state family indexed by stream phase. -/
abbrev State : Phase → Type
  | .awaitingHeader => Unit
  | .receiving => ReceivingState
  | .complete => CompleteState
  | .failed => FailedState

/-- Events accepted by each phase. There is no `data` event at `awaitingHeader` and no event at
    `complete`; those calls exist only as named rejections below. -/
inductive Event : Phase → Type where
  | header (h : StreamHeader) : Event .awaitingHeader
  | data (n : Nat) : Event .awaitingHeader
  | finish : Event .awaitingHeader
  | dataReceiving (n : Nat) : Event .receiving
  | headerReceiving (h : StreamHeader) : Event .receiving
  | finishReceiving : Event .receiving
  | fail (reason : Reason) : Event .receiving

/-- `to_result` is defined only at the complete phase: a stream state cannot claim completion
    without the exact-length proof. -/
def completedHeader : (p : Phase) → State p → Option StreamHeader
  | .complete, s => some s.header
  | _, _ => none

/-- The reducer. Every chunk that is not accepted returns a named refusal; the phase never silently
    drops it. -/
def reduce : (p : Phase) → (s : State p) → True → Event p → Outcome Phase State
  | .awaitingHeader, (), _, .header h =>
      .advance .receiving ⟨h, 0, Or.inr (Nat.zero_le _)⟩
  | .awaitingHeader, (), _, .data _ =>
      .refused .awaitingHeader () ⟨"data-before-header", by decide⟩
  | .awaitingHeader, (), _, .finish =>
      .refused .awaitingHeader () ⟨"incomplete-stream", by decide⟩
  | .receiving, s, _, .dataReceiving n =>
      if h : s.header.compressed = true ∨ s.received + n ≤ s.header.contentLength then
        .advance .receiving ⟨s.header, s.received + n, h⟩
      else
        .refused .receiving s ⟨"bytes-exceed-length", by decide⟩
  | .receiving, s, _, .headerReceiving _ =>
      .refused .receiving s ⟨"duplicate-header", by decide⟩
  | .receiving, s, _, .finishReceiving =>
      if h : s.header.compressed = true ∨ s.received = s.header.contentLength then
        .advance .complete ⟨s.header, s.received, h⟩
      else
        .refused .receiving s ⟨"incomplete-stream", by decide⟩
  | .receiving, _, _, .fail r =>
      .advance .failed ⟨r⟩
  | .complete, _, _, e => nomatch e
  | .failed, _, _, e => nomatch e

/-- The stream machine is a Law-132 machine. -/
def machine : Machine where
  Phase := Phase
  State := State
  Inv := fun _ _ => True
  Event := Event
  reduce := reduce
  sound := by
    intro p s hs e
    cases reduce p s hs e <;> trivial

/-- A receiving state can be constructed only when the byte count is within the declared length. -/
def mkReceiving (h : StreamHeader) (received : Nat) : Option ReceivingState :=
  if hle : h.compressed = true ∨ received ≤ h.contentLength then
    some ⟨h, received, hle⟩
  else
    none

theorem bytes_beyond_the_length_cannot_be_receiving (h : StreamHeader) (received : Nat)
    (notCompressed : h.compressed = false) (over : h.contentLength < received) :
    mkReceiving h received = none := by
  have hnot : ¬ (h.compressed = true ∨ received ≤ h.contentLength) := by
    intro hle
    rcases hle with hc | hn
    · rw [notCompressed] at hc
      exact Bool.noConfusion hc
    · exact Nat.not_le.mpr over hn
  simp [mkReceiving, hnot]

/-- A compressed stream may carry more wire bytes than the declared decompressed length. -/
theorem a_compressed_stream_is_not_refused_by_wire_length (h : StreamHeader)
    (compressed : h.compressed = true) (received : Nat) :
    mkReceiving h received ≠ none := by
  simp [mkReceiving, compressed]

/-- Only a complete stream produces a result; an awaiting stream has none. -/
theorem only_a_complete_stream_has_a_result (s : CompleteState) :
    completedHeader .complete s = some s.header := rfl

theorem an_awaiting_stream_has_no_result :
    completedHeader .awaitingHeader () = none := rfl

/-- A data chunk before a header is a named refusal at the awaiting phase. -/
theorem data_before_header_is_refused (n : Nat) :
    (reduce .awaitingHeader () trivial (.data n)).advancing = false := by
  simp [reduce, Outcome.advancing]

/-- A second header while receiving is refused by name. -/
theorem a_duplicate_header_is_refused (s : ReceivingState) (h : StreamHeader) :
    (reduce .receiving s trivial (.headerReceiving h)).advancing = false := by
  simp [reduce, Outcome.advancing]

/-- An incomplete stream cannot complete: the reducer refuses it. -/
theorem an_incomplete_stream_does_not_complete (s : ReceivingState)
    (notCompressed : s.header.compressed = false)
    (h : s.received ≠ s.header.contentLength) :
    (reduce .receiving s trivial .finishReceiving).advancing = false := by
  have hnot : ¬ (s.header.compressed = true ∨ s.received = s.header.contentLength) := by
    intro hle
    rcases hle with hc | he
    · rw [notCompressed] at hc
      exact Bool.noConfusion hc
    · exact h he
  simp [reduce, hnot, Outcome.advancing]

end Messaging
end Typed
end Rchain
