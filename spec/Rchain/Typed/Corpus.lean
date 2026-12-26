import Rchain.Typed.State
import Rchain.Typed.Node
import Rchain.Typed.Messaging
import Rchain.Typed.Consensus
import Rchain.Typed.Merge

/-!
# The Law 132 `typed` conformance corpus

Rows are tagged by machine and scenario. The expected column is the model's own outcome label,
checked by the `decide` theorem below; the Rust consumer runs the production typed decisions against
the same rows. The four machines are the kernel's three vertical slices: node lifecycle, admitted
envelope/stream state, and consensus block ingress.
-/

set_option autoImplicit false

namespace Rchain
namespace TypedCorpus

open Rchain.Typed

/-- The label of an outcome: advancing outcomes name the target phase, non-advancing ones name the
    reason they carry. -/
def outcomeLabel {P : Type} {S : P → Type} (phaseName : P → String) :
    Outcome P S → String
  | .advance p _ => s!"advance:{phaseName p}"
  | .deferred _ _ r => s!"deferred:{r.text}"
  | .refused _ _ r => s!"refused:{r.text}"
  | .observed _ _ r => s!"observed:{r.text}"
  | .halted r => s!"halted:{r.text}"

def nodePhaseName : Node.Phase → String
  | .starting => "starting"
  | .syncing => "syncing"
  | .catchingUp => "catching-up"
  | .running => "running"
  | .blocked => "blocked"

def messagingPhaseName : Messaging.Phase → String
  | .awaitingHeader => "awaiting-header"
  | .receiving => "receiving"
  | .complete => "complete"
  | .failed => "failed"

def consensusPhaseName : Consensus.Phase → String
  | .requested => "requested"
  | .storing => "storing"
  | .waiting => "waiting"
  | .ready => "ready"
  | .pendingValidation => "pending-validation"

def optionLabel {α : Type} : Option α → String
  | none => "none"
  | some _ => "some"

def mergePhaseName : Merge.Phase → String
  | .open => "open"
  | .resolved => "resolved"
  | .published => "published"

/-- The merged-decision typed scenarios: the issue #803 race resolves and publishes, the old
    same-layer floor refuses it, and a machine-local fault halts with a named reason. -/
def mergeDecision (scenario arg : String) : String :=
  let label := outcomeLabel mergePhaseName
  match scenario with
  | "race-resolve" =>
      label (Merge.reduce .open Rchain.MergeProgress.raceView trivial .resolve)
  | "race-publish" =>
      label (Merge.reduce .resolved (Rchain.MergeProgress.resolve Rchain.MergeProgress.raceView)
        trivial .publish)
  | "race-local-fault" =>
      if h : arg ≠ "" then
        label (Merge.reduce .open Rchain.MergeProgress.raceView trivial (.localFault ⟨arg, h⟩))
      else "invalid-reason"
  | "race-old-floor" =>
      if Rchain.MergeProgress.oldFloorAllows (Rchain.MergeProgress.resolve Rchain.MergeProgress.raceView)
      then "allowed" else "refused"
  | "race-next-block" =>
      if Rchain.MergeProgress.consensusSystem.enabled Rchain.MergeProgress.validRaceView
      then "enabled" else "stuck"
  | _ => "unknown-scenario"

/-- The settlement typed scenarios: only a finalized, kept, successful deploy confirms. -/
def settlementDecision (scenario _arg : String) : String :=
  let stage := Rchain.DeploySettlement.stage
  let confirmed := Rchain.DeploySettlement.confirmed
  match scenario with
  | "success-final-kept" =>
      if confirmed .success (some true) .none then "confirmed" else "not-confirmed"
  | "success-final-rejected" =>
      if confirmed .success (some true) .finalized then "confirmed" else "not-confirmed"
  | "success-unfinalized" =>
      if confirmed .success (some false) .none then "confirmed" else "not-confirmed"
  | "error-final" =>
      if confirmed .error (some true) .none then "confirmed" else "not-confirmed"
  | "stage-final-rejected" =>
      match stage .success true (some true) .finalized with
      | .finalizedRejected => "finalizedRejected"
      | _ => "other"
  | _ => "unknown-scenario"

/-- The node scenarios. `arg` is used only for a named block reason. -/
def nodeDecision (scenario arg : String) : String :=
  let label := outcomeLabel nodePhaseName
  match scenario with
  | "begin-sync" =>
      label (Node.reduce .starting () trivial .beginSync)
  | "sync-complete-current" =>
      label (Node.reduce .syncing () trivial (.syncComplete 10 10 10))
  | "sync-complete-stale" =>
      label (Node.reduce .syncing () trivial (.syncComplete 10 10 20))
  | "running-current" =>
      label (Node.reduce .running () trivial (.observe 10 10 10 0))
  | "running-stale-hysteresis" =>
      label (Node.reduce .running () trivial (.observe 10 10 20 1))
  | "running-stale-confirmed" =>
      label (Node.reduce .running () trivial (.observe 10 10 20 2))
  | "catching-current" =>
      label (Node.reduce .catchingUp ⟨10, 10, 20, by decide⟩ trivial
        (.observeCatchingUp 10 10 10))
  | "catching-stale" =>
      label (Node.reduce .catchingUp ⟨10, 10, 20, by decide⟩ trivial
        (.observeCatchingUp 10 10 20))
  | "block-starting" =>
      if h : arg ≠ "" then
        label (Node.reduce .starting () trivial (.blockStarting ⟨arg, h⟩))
      else "invalid-reason"
  | "block-catching-up" =>
      if h : arg ≠ "" then
        label (Node.reduce .catchingUp ⟨10, 10, 20, by decide⟩ trivial
          (.blockCatchingUp ⟨arg, h⟩))
      else "invalid-reason"
  | "block-running" =>
      if h : arg ≠ "" then
        label (Node.reduce .running () trivial (.blockRunning ⟨arg, h⟩))
      else "invalid-reason"
  | "restart-blocked" =>
      label (Node.reduce .blocked ⟨⟨"blocked-reason", by decide⟩⟩ trivial
        (.restart .blocked))
  | "restart-running" =>
      label (Node.reduce .running () trivial (.restart .running))
  | "launch-running-starting" =>
      label (Node.reduce .starting () trivial .launchRunningStarting)
  | "launch-catching-up-running" =>
      if h : ¬ Node.withinWindow 10 20 then
        label (Node.reduce .running () trivial
          (.launchCatchingUpRunning 10 10 20 h))
      else "invalid-catch-up"
  | "mk-catching-up-in-window" =>
      optionLabel (Node.mkCatchUp 10 10 10)
  | "mk-catching-up-out" =>
      optionLabel (Node.mkCatchUp 10 10 20)
  | _ => "unknown-scenario"

/-- The raw wire shapes the admission scenarios construct. -/
def rawFor (scenario : String) : Messaging.RawWire :=
  match scenario with
  | "good" => ⟨some "header", some "payload"⟩
  | "no-header" => ⟨none, some "payload"⟩
  | "no-payload" => ⟨some "header", none⟩
  | "empty-header" => ⟨some "", some "payload"⟩
  | "empty-payload" => ⟨some "header", some ""⟩
  | _ => ⟨none, none⟩

def admitLabel (scenario : String) : String :=
  match Messaging.admitEnvelope (rawFor scenario) with
  | .admitted _ => "admitted"
  | .rejected r => s!"rejected:{r.text}"

def streamHeaderSix : Messaging.StreamHeader :=
  ⟨"BlockMessage", "peer", 6, false⟩

def streamHeaderCompressed : Messaging.StreamHeader :=
  ⟨"BlockMessage", "peer", 6, true⟩

/-- The stream scenarios. Receiving states are built through the checked constructor. -/
def messagingDecision (scenario arg : String) : String :=
  let label := outcomeLabel messagingPhaseName
  match scenario with
  | "admission" => admitLabel arg
  | "awaiting-header" =>
      label (Messaging.reduce .awaitingHeader () trivial (.header streamHeaderSix))
  | "awaiting-data" =>
      label (Messaging.reduce .awaitingHeader () trivial (.data 1))
  | "awaiting-finish" =>
      label (Messaging.reduce .awaitingHeader () trivial .finish)
  | "awaiting-bad-header" =>
      label (Messaging.reduce .awaitingHeader () trivial
        (.header ⟨"", "peer", 6, false⟩))
  | "receiving-data-within" =>
      match Messaging.mkReceiving streamHeaderSix 2 with
      | none => "invalid-receiving-state"
      | some s => label (Messaging.reduce .receiving s trivial (.dataReceiving 2))
  | "receiving-data-over" =>
      match Messaging.mkReceiving streamHeaderSix 6 with
      | none => "invalid-receiving-state"
      | some s => label (Messaging.reduce .receiving s trivial (.dataReceiving 1))
  | "receiving-duplicate-header" =>
      match Messaging.mkReceiving streamHeaderSix 2 with
      | none => "invalid-receiving-state"
      | some s =>
          label (Messaging.reduce .receiving s trivial
            (.headerReceiving streamHeaderSix))
  | "receiving-finish-complete" =>
      match Messaging.mkReceiving streamHeaderSix 6 with
      | none => "invalid-receiving-state"
      | some s => label (Messaging.reduce .receiving s trivial .finishReceiving)
  | "receiving-finish-incomplete" =>
      match Messaging.mkReceiving streamHeaderSix 2 with
      | none => "invalid-receiving-state"
      | some s => label (Messaging.reduce .receiving s trivial .finishReceiving)
  | "mk-receiving-over" =>
      optionLabel (Messaging.mkReceiving streamHeaderSix 7)
  | "receiving-compressed-over" =>
      match Messaging.mkReceiving streamHeaderCompressed 7 with
      | none => "invalid-receiving-state"
      | some s => label (Messaging.reduce .receiving s trivial .finishReceiving)
  | "mk-receiving-compressed" =>
      optionLabel (Messaging.mkReceiving streamHeaderCompressed 7)
  | _ => "unknown-scenario"

/-- The consensus block-ingress scenarios. -/
def consensusDecision (scenario _arg : String) : String :=
  let label := outcomeLabel consensusPhaseName
  match scenario with
  | "begin-requested" =>
      label (Consensus.reduce .requested () trivial .begin)
  | "cancel-requested" =>
      label (Consensus.reduce .requested () trivial .cancel)
  | "end-stored-empty" =>
      label (Consensus.reduce .storing () trivial
        (.endStored ["p"] []))
  | "end-stored-missing" =>
      label (Consensus.reduce .storing () trivial
        (.endStored ["p"] ["p"]))
  | "abort-storing" =>
      label (Consensus.reduce .storing () trivial .abort)
  | "parent-finished-last" =>
      label (Consensus.reduce .waiting ⟨["p"], ["p"], by simp⟩ trivial
        (.parentFinished "p"))
  | "parent-finished-more" =>
      label (Consensus.reduce .waiting ⟨["p", "q"], ["p", "q"], by simp⟩ trivial
        (.parentFinished "p"))
  | "claim-ready" =>
      label (Consensus.reduce .ready () trivial .claimReoffer)
  | "claim-waiting" =>
      label (Consensus.reduce .waiting ⟨["p"], ["p"], by simp⟩ trivial .claimReofferWaiting)
  | "mk-waiting-empty" =>
      optionLabel (Consensus.mkWaiting ["p"] [])
  | "mk-waiting-missing" =>
      optionLabel (Consensus.mkWaiting ["p"] ["p"])
  | _ => "unknown-scenario"

def typedDecision (machine scenario arg : String) : String :=
  match machine with
  | "node" => nodeDecision scenario arg
  | "messaging" => messagingDecision scenario arg
  | "consensus" => consensusDecision scenario arg
  | "merge" => mergeDecision scenario arg
  | "settlement" => settlementDecision scenario arg
  | _ => "unknown-machine"

structure TypedCase where
  machine : String
  scenario : String
  arg : String
  expect : String

def typedCases : List TypedCase :=
  [ ⟨"node", "begin-sync", "-", "advance:syncing"⟩
  , ⟨"node", "sync-complete-current", "-", "advance:running"⟩
  , ⟨"node", "sync-complete-stale", "-", "advance:catching-up"⟩
  , ⟨"node", "running-current", "-", "observed:peer-current"⟩
  , ⟨"node", "running-stale-hysteresis", "-", "observed:stale-hysteresis"⟩
  , ⟨"node", "running-stale-confirmed", "-", "advance:catching-up"⟩
  , ⟨"node", "catching-current", "-", "advance:running"⟩
  , ⟨"node", "catching-stale", "-", "advance:catching-up"⟩
  , ⟨"node", "block-starting", "terminal-sync", "advance:blocked"⟩
  , ⟨"node", "block-catching-up", "catch-up-stalled", "advance:blocked"⟩
  , ⟨"node", "block-running", "terminal-sync", "advance:blocked"⟩
  , ⟨"node", "restart-blocked", "-", "advance:starting"⟩
  , ⟨"node", "restart-running", "-", "advance:starting"⟩
  , ⟨"node", "launch-running-starting", "-", "advance:running"⟩
  , ⟨"node", "launch-catching-up-running", "-", "advance:catching-up"⟩
  , ⟨"node", "mk-catching-up-in-window", "-", "none"⟩
  , ⟨"node", "mk-catching-up-out", "-", "some"⟩
  , ⟨"messaging", "admission", "good", "admitted"⟩
  , ⟨"messaging", "admission", "no-header", "rejected:missing-header"⟩
  , ⟨"messaging", "admission", "no-payload", "rejected:missing-payload"⟩
  , ⟨"messaging", "admission", "empty-header", "rejected:empty-header"⟩
  , ⟨"messaging", "admission", "empty-payload", "rejected:empty-payload"⟩
  , ⟨"messaging", "awaiting-header", "-", "advance:receiving"⟩
  , ⟨"messaging", "awaiting-data", "-", "refused:data-before-header"⟩
  , ⟨"messaging", "awaiting-finish", "-", "refused:incomplete-stream"⟩
  , ⟨"messaging", "receiving-data-within", "-", "advance:receiving"⟩
  , ⟨"messaging", "receiving-data-over", "-", "refused:bytes-exceed-length"⟩
  , ⟨"messaging", "receiving-duplicate-header", "-", "refused:duplicate-header"⟩
  , ⟨"messaging", "receiving-finish-complete", "-", "advance:complete"⟩
  , ⟨"messaging", "receiving-finish-incomplete", "-", "refused:incomplete-stream"⟩
  , ⟨"messaging", "receiving-compressed-over", "-", "advance:complete"⟩
  , ⟨"messaging", "mk-receiving-compressed", "-", "some"⟩
  , ⟨"consensus", "begin-requested", "-", "advance:storing"⟩
  , ⟨"consensus", "cancel-requested", "-", "observed:request-cancelled"⟩
  , ⟨"consensus", "end-stored-empty", "-", "advance:ready"⟩
  , ⟨"consensus", "end-stored-missing", "-", "advance:waiting"⟩
  , ⟨"consensus", "abort-storing", "-", "advance:requested"⟩
  , ⟨"consensus", "parent-finished-last", "-", "advance:pending-validation"⟩
  , ⟨"consensus", "parent-finished-more", "-", "advance:waiting"⟩
  , ⟨"consensus", "claim-ready", "-", "advance:pending-validation"⟩
  , ⟨"consensus", "claim-waiting", "-", "advance:pending-validation"⟩
  , ⟨"merge", "race-resolve", "-", "advance:resolved"⟩
  , ⟨"merge", "race-publish", "-", "advance:published"⟩
  , ⟨"merge", "race-local-fault", "store-unavailable", "halted:store-unavailable"⟩
  , ⟨"merge", "race-old-floor", "-", "refused"⟩
  , ⟨"merge", "race-next-block", "-", "enabled"⟩
  , ⟨"settlement", "success-final-kept", "-", "confirmed"⟩
  , ⟨"settlement", "success-final-rejected", "-", "not-confirmed"⟩
  , ⟨"settlement", "success-unfinalized", "-", "not-confirmed"⟩
  , ⟨"settlement", "error-final", "-", "not-confirmed"⟩
  , ⟨"settlement", "stage-final-rejected", "-", "finalizedRejected"⟩
  ]

def typedHolds (c : TypedCase) : Bool :=
  decide (typedDecision c.machine c.scenario c.arg = c.expect)

/-- **Every listed row holds of the model.** -/
theorem typedCases_decide : typedCases.all typedHolds = true := by decide

def typedCaseCount : Nat := typedCases.length

theorem typedCases_length : typedCases.length = typedCaseCount := by decide

def typedLine (c : TypedCase) : String :=
  String.intercalate "\t" ["typed", c.machine, c.scenario, c.arg, c.expect]

def typedLines : List String := typedCases.map typedLine

end TypedCorpus
end Rchain
