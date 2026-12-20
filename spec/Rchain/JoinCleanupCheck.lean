import Lean.Data.Json

/-!
# Executable JSONL checker for the finite join-cleanup model

`spec/conformance/join_cleanup.jsonl` is emitted by the Rust finite model
(`rspace/src/join_cleanup_model.rs`). This executable is the Lean side of the differential: it parses
each trace, re-runs every recorded transition from its initial abstract state and requires the same
service events and successor state (compared after canonical sorting, not by internal map order).
It also explores bounded choices from each trace's initial state and checks the table invariants and
the conditional peek-service condition. This is an executable check, not a refinement proof; the
kernel-checked statements are in `Rchain.RSpace.JoinCleanup`.
-/

open Lean

namespace RChainJoinCleanupCheck

inductive WKind where
  | linear | peek | persistent
deriving BEq, Repr

inductive DKind where
  | linear | persistent
deriving BEq, Repr

inductive Mode where
  | legacy | preserve
deriving BEq, Repr

structure FData where
  channel : Nat
  id : Nat
  tag : Nat
  kind : DKind
deriving BEq, Repr

structure FWaiter where
  id : Nat
  kind : WKind
  tag : Nat
  channels : List Nat
deriving BEq, Repr

structure FInstalled where
  id : Nat
  tag : Nat
  channels : List Nat
deriving BEq, Repr

structure FState where
  pending : Option FData := none
  data : List FData := []
  waiters : List FWaiter := []
  installed : List FInstalled := []
  joins : List (Nat × List Nat) := []
  installedJoins : List (Nat × List Nat) := []
deriving BEq, Repr, Inhabited

inductive Command where
  | produce (channel : Nat) (datum : FData)
  | reproduce
  | consume (waiter : FWaiter)
  | install (installed : FInstalled)
deriving BEq, Repr

inductive Selection where
  | store
  | storeWaiter
  | install
  | matchWaiter (waiter : Nat) (data : List (Nat × Nat))
  | matchInstalled (installed : List Nat) (data : List (Nat × Nat))
  | matchData (data : List (Nat × Nat))
deriving BEq, Repr

inductive Event where
  | service (installed : Bool) (id : Nat) (kind : WKind) (data : List (Nat × Nat))
      (datumPreserved : Bool)
  | waiting (id : Nat) (channels : List Nat) (kind : WKind) (tag : Nat)
  | installed (id : Nat) (channels : List Nat) (tag : Nat)
  | stored (channel : Nat) (id : Nat) (tag : Nat) (kind : DKind)
  | reproduce (channel : Nat) (id : Nat) (tag : Nat) (kind : DKind)
  | joinCleanup (key : List Nat) (removedOn : List Nat)
deriving BEq, Repr

def parseKind? : String → Except String WKind
  | "linear" => .ok .linear
  | "peek" => .ok .peek
  | "persistent" => .ok .persistent
  | s => .error s!"unknown waiter kind {s}"

def parseDKind? : String → Except String DKind
  | "linear" => .ok .linear
  | "persistent" => .ok .persistent
  | s => .error s!"unknown data kind {s}"

def kindStr : WKind → String
  | .linear => "linear"
  | .peek => "peek"
  | .persistent => "persistent"

def jNat (j : Json) : Except String Nat := j.getNat?

def jArr (j : Json) : Except String (Array Json) := j.getArr?

def jStr (j : Json) : Except String String := j.getStr?

def jBool (j : Json) : Except String Bool := j.getBool?

def jFieldNat (j : Json) (k : String) : Except String Nat := do
  jNat (← j.getObjVal? k)

def jFieldStr (j : Json) (k : String) : Except String String := do
  jStr (← j.getObjVal? k)

def jFieldArr (j : Json) (k : String) : Except String (Array Json) := do
  jArr (← j.getObjVal? k)

def arrJson (a : Array Json) (i : Nat) : Except String Json :=
  match a[i]? with
  | some v => pure v
  | none => throw s!"missing array index {i}"

def arrNat (a : Array Json) (i : Nat) : Except String Nat := do
  jNat (← arrJson a i)

def parseNatList (j : Json) : Except String (List Nat) := do
  let a ← j.getArr?
  let mut out : List Nat := []
  for v in a do
    out := out ++ [← jNat v]
  pure out

def parsePairList (j : Json) : Except String (List (Nat × Nat)) := do
  let a ← j.getArr?
  let mut out : List (Nat × Nat) := []
  for v in a do
    let p ← v.getArr?
    let c ← arrNat p 0
    let i ← arrNat p 1
    out := out ++ [(c, i)]
  pure out

def parseDatumArray (j : Json) : Except String FData := do
  let a ← j.getArr?
  let channel ← arrNat a 0
  let id ← arrNat a 1
  let tag ← arrNat a 2
  let kind ← parseDKind? (← jStr (← arrJson a 3))
  pure { channel, id, tag, kind }

def parseWaiterArray (j : Json) : Except String FWaiter := do
  let a ← j.getArr?
  let id ← arrNat a 0
  let kind ← parseKind? (← jStr (← arrJson a 1))
  let tag ← arrNat a 2
  let channels ← parseNatList (← arrJson a 3)
  pure { id, kind, tag, channels }

def parseInstalledArray (j : Json) : Except String FInstalled := do
  let a ← j.getArr?
  let id ← arrNat a 0
  let tag ← arrNat a 1
  let channels ← parseNatList (← arrJson a 2)
  pure { id, tag, channels }

def parseState (j : Json) : Except String FState := do
  let pendingJson ← j.getObjVal? "pending"
  let pending ← match pendingJson with
    | .null => pure none
    | v => pure (some (← parseDatumArray v))
  let data : List FData ← (← jFieldArr j "data").toList.mapM parseDatumArray
  let waiters : List FWaiter ← (← jFieldArr j "waiters").toList.mapM parseWaiterArray
  let installed : List FInstalled ← (← jFieldArr j "installed").toList.mapM parseInstalledArray
  let joins : List (Nat × List Nat) ← (← jFieldArr j "joins").toList.mapM fun v => do
    let a ← v.getArr?
    let c ← arrNat a 0
    let key ← parseNatList (← arrJson a 1)
    pure (c, key)
  let installedJoins : List (Nat × List Nat) ←
    (← jFieldArr j "installed_joins").toList.mapM fun v => do
      let a ← v.getArr?
      let c ← arrNat a 0
      let key ← parseNatList (← arrJson a 1)
      pure (c, key)
  pure { pending, data, waiters, installed, joins, installedJoins }

def parseCommand (j : Json) : Except String Command := do
  let op ← jFieldStr j "op"
  match op with
  | "produce" =>
      let channel ← jFieldNat j "channel"
      let datum ← parseDatumArray (← j.getObjVal? "datum")
      pure (.produce channel datum)
  | "reproduce" => pure .reproduce
  | "consume" => pure (.consume (← parseWaiterArray (← j.getObjVal? "waiter")))
  | "install" => pure (.install (← parseInstalledArray (← j.getObjVal? "installed")))
  | other => throw s!"unknown command {other}"

def parseSelection (j : Json) : Except String Selection := do
  let kind ← jFieldStr j "kind"
  match kind with
  | "store" => pure .store
  | "store_waiter" => pure .storeWaiter
  | "install" => pure .install
  | "match_waiter" =>
      let waiter ← jFieldNat j "waiter"
      let data ← parsePairList (← j.getObjVal? "data")
      pure (.matchWaiter waiter data)
  | "match_installed" =>
      let installed ← parseNatList (← j.getObjVal? "installed")
      let data ← parsePairList (← j.getObjVal? "data")
      pure (.matchInstalled installed data)
  | "match_data" =>
      let data ← parsePairList (← j.getObjVal? "data")
      pure (.matchData data)
  | other => throw s!"unknown selection {other}"

def parseEvent (j : Json) : Except String Event := do
  let ev ← jFieldStr j "event"
  match ev with
  | "service" =>
      let installed ← jBool (← j.getObjVal? "installed")
      let id ← jFieldNat j "id"
      let kind ← parseKind? (← jFieldStr j "kind")
      let data ← parsePairList (← j.getObjVal? "data")
      let preserved ← jBool (← j.getObjVal? "datum_preserved")
      pure (.service installed id kind data preserved)
  | "waiting" =>
      let id ← jFieldNat j "id"
      let kind ← parseKind? (← jFieldStr j "kind")
      let tag ← jFieldNat j "tag"
      let channels ← parseNatList (← j.getObjVal? "channels")
      pure (.waiting id channels kind tag)
  | "installed" =>
      let id ← jFieldNat j "id"
      let tag ← jFieldNat j "tag"
      let channels ← parseNatList (← j.getObjVal? "channels")
      pure (.installed id channels tag)
  | "stored" =>
      let channel ← jFieldNat j "channel"
      let id ← jFieldNat j "id"
      let tag ← jFieldNat j "tag"
      let kind ← parseDKind? (← jFieldStr j "kind")
      pure (.stored channel id tag kind)
  | "reproduce" =>
      let channel ← jFieldNat j "channel"
      let id ← jFieldNat j "id"
      let tag ← jFieldNat j "tag"
      let kind ← parseDKind? (← jFieldStr j "kind")
      pure (.reproduce channel id tag kind)
  | "join_cleanup" =>
      let key ← parseNatList (← j.getObjVal? "key")
      let removedOn ← parseNatList (← j.getObjVal? "removed_on")
      pure (.joinCleanup key removedOn)
  | other => throw s!"unknown event {other}"

-- Sorting helpers (no Mathlib dependency in this executable root).
def insertBy {α : Type} (le : α → α → Bool) (x : α) : List α → List α
  | [] => [x]
  | y :: ys => if le x y then x :: y :: ys else y :: insertBy le x ys

def sortBy {α : Type} (le : α → α → Bool) (xs : List α) : List α :=
  xs.foldl (fun acc x => insertBy le x acc) []

def listNatLe : List Nat → List Nat → Bool
  | [], [] => true
  | [], _ => true
  | _ :: _, [] => false
  | x :: xs, y :: ys =>
      if x < y then true else if y < x then false else listNatLe xs ys

def dataLe (a b : FData) : Bool :=
  if a.channel < b.channel then true
  else if b.channel < a.channel then false
  else a.id <= b.id

def waiterLe (a b : FWaiter) : Bool :=
  if listNatLe a.channels b.channels then
    if listNatLe b.channels a.channels then a.id <= b.id else true
  else false

def installedLe (a b : FInstalled) : Bool :=
  listNatLe a.channels b.channels

def pairKeyLe (a b : Nat × List Nat) : Bool :=
  if a.1 < b.1 then true
  else if b.1 < a.1 then false
  else listNatLe a.2 b.2

def canonState (s : FState) : FState :=
  { s with
    data := sortBy dataLe s.data
    waiters := sortBy waiterLe s.waiters
    installed := sortBy installedLe s.installed
    joins := sortBy pairKeyLe s.joins
    installedJoins := sortBy pairKeyLe s.installedJoins }

def tagMatches (pattern datum : Nat) : Bool := pattern == 255 || pattern == datum

def hasJoin (s : FState) (channel : Nat) (key : List Nat) (installed : Bool) : Bool :=
  let index := if installed then s.installedJoins else s.joins
  index.any fun p => p.1 == channel && p.2 == key

def addJoin (index : List (Nat × List Nat)) (channel : Nat) (key : List Nat) :
    List (Nat × List Nat) :=
  if index.any (fun p => p.1 == channel && p.2 == key) then index
  else index ++ [(channel, key)]

def removeJoin (index : List (Nat × List Nat)) (channel : Nat) (key : List Nat) :
    List (Nat × List Nat) :=
  index.filter fun p => !(p.1 == channel && p.2 == key)

def addDatum (s : FState) (d : FData) : Except String FState := do
  if s.data.any (fun x => x.id == d.id) || s.pending.any (fun x => x.id == d.id) then
    throw s!"duplicate datum id {d.id}"
  pure { s with data := s.data ++ [d] }

def removeDatum (s : FState) (channel id : Nat) : FState :=
  let rec go : List FData → List FData
    | [] => []
    | x :: xs => if x.channel == channel && x.id == id then xs else x :: go xs
  { s with data := go s.data }

def datumById (s : FState) (channel id : Nat) : Option FData :=
  s.data.find? fun d => d.channel == channel && d.id == id

def storeWaiter (s : FState) (w : FWaiter) : FState :=
  let waiters := if s.waiters.any (fun x => x.id == w.id) then s.waiters else s.waiters ++ [w]
  let joins := w.channels.foldl (fun acc c => addJoin acc c w.channels) s.joins
  { s with waiters := waiters, joins := joins }

def cartesian {α : Type} : List (List α) → List (List α)
  | [] => [[]]
  | choices :: rest =>
      let tails := cartesian rest
      choices.bind fun c => tails.map fun t => c :: t

def combosForJoin (s : FState) (key : List Nat) (pattern : Nat)
    (inFlight : Option (Nat × FData)) : List (List (Nat × Nat)) :=
  let perChannel := key.map fun c =>
    match inFlight with
    | some (ic, d) =>
        if c == ic then
          if tagMatches pattern d.tag then [(c, d.id)] else []
        else
          s.data.filter (fun x => x.channel == c && tagMatches pattern x.tag)
            |>.map (fun x => (c, x.id))
    | none =>
        s.data.filter (fun x => x.channel == c && tagMatches pattern x.tag)
          |>.map (fun x => (c, x.id))
  cartesian perChannel

def idsInState (s : FState) : List Nat :=
  s.data.map (·.id) ++ s.waiters.map (·.id) ++ s.installed.map (·.id) ++
    (match s.pending with | some d => [d.id] | none => [])

def produceSelections (s : FState) (channel : Nat) (datum : FData) :
    List Selection :=
  let ordinary :=
    (s.joins.filter (fun p => p.1 == channel)).bind fun p =>
      let key := p.2
      (s.waiters.filter (fun w => w.channels == key)).bind fun w =>
        if tagMatches w.tag datum.tag then
          (combosForJoin s key w.tag (some (channel, datum))).map fun data =>
            Selection.matchWaiter w.id data
        else []
  let installed :=
    (s.installedJoins.filter (fun p => p.1 == channel)).bind fun p =>
      let key := p.2
      (s.installed.filter (fun i => i.channels == key)).bind fun i =>
        if tagMatches i.tag datum.tag then
          (combosForJoin s key i.tag (some (channel, datum))).map fun data =>
            Selection.matchInstalled key data
        else []
  let out := ordinary ++ installed
  if out.isEmpty then [Selection.store] else out

def enabledSelections (s : FState) (cmd : Command) : Except String (List Selection) := do
  match cmd with
  | .produce channel datum =>
      if s.pending.isSome then throw "a pending re-produced datum already exists"
      if datum.channel != channel then throw "produce channel disagrees with datum channel"
      if s.data.any (fun x => x.id == datum.id) then throw "datum id already present"
      pure (produceSelections s channel datum)
  | .reproduce =>
      match s.pending with
      | none => throw "no pending re-produced datum"
      | some datum => pure (produceSelections s datum.channel datum)
  | .consume w =>
      let sorted := w.channels.length > 0 && (List.zip w.channels w.channels.tail).all
        (fun (a, b) => a < b)
      if !sorted then throw "consume waiter channels must be a non-empty sorted set"
      if (idsInState s).contains w.id then throw "waiter id already present"
      let combos := combosForJoin s w.channels w.tag none
      if combos.isEmpty then pure [.storeWaiter]
      else pure (combos.map fun d => .matchData d)
  | .install i =>
      let sorted := i.channels.length > 0 && (List.zip i.channels i.channels.tail).all
        (fun (a, b) => a < b)
      if !sorted then throw "installed waiter channels must be a non-empty sorted set"
      if s.installed.any (fun x => x.channels == i.channels) then
        throw "a continuation is already installed on that channel set"
      pure [.install]

def modeRemovesJoin (mode : Mode) (rowEmpty : Bool) : Bool :=
  match mode with
  | .legacy => true
  | .preserve => rowEmpty

def removeWaiter (s : FState) (id : Nat) : FState :=
  { s with waiters := s.waiters.filter (fun w => w.id != id) }

def applySelection (mode : Mode) (s : FState) (cmd : Command) (sel : Selection) :
    Except String (List Event × FState) := do
  let enabled ← enabledSelections s cmd
  if !enabled.contains sel then throw "selection is not enabled"
  match cmd, sel with
  | .produce channel datum, .store =>
      if s.pending.isSome then throw "pending datum"
      let s ← addDatum s datum
      pure ([Event.stored channel datum.id datum.tag datum.kind], s)
  | .reproduce, .store =>
      match s.pending with
      | none => throw "missing pending datum"
      | some datum =>
          let s := { s with pending := none }
          let s ← addDatum s datum
          pure ([Event.stored datum.channel datum.id datum.tag datum.kind], s)
  | .produce channel datum, .matchWaiter wid data =>
      let (events, s) ← settleProduceWaiter mode s channel datum wid data
      pure (events, s)
  | .reproduce, .matchWaiter wid data =>
      match s.pending with
      | none => throw "missing pending datum"
      | some datum =>
          let s := { s with pending := none }
          let (events, s) ← settleProduceWaiter mode s datum.channel datum wid data
          pure (events, s)
  | .produce channel datum, .matchInstalled key data =>
      let (events, s) ← settleProduceInstalled s channel datum key data
      pure (events, s)
  | .reproduce, .matchInstalled key data =>
      match s.pending with
      | none => throw "missing pending datum"
      | some datum =>
          let s := { s with pending := none }
          let (events, s) ← settleProduceInstalled s datum.channel datum key data
          pure (events, s)
  | .consume w, .matchData data =>
      let (events, s) ← settleConsumeMatch s w data
      pure (events, s)
  | .consume w, .storeWaiter =>
      let s := storeWaiter s w
      pure ([Event.waiting w.id w.channels w.kind w.tag], s)
  | .install i, .install =>
      let installed := s.installed ++ [i]
      let joins := i.channels.foldl (fun acc c => addJoin acc c i.channels) s.installedJoins
      pure ([Event.installed i.id i.channels i.tag],
        { s with installed := installed, installedJoins := joins })
  | _, _ => throw "selection does not belong to command"
  where
    settleProduceWaiter (mode : Mode) (s : FState) (channel : Nat) (datum : FData)
        (wid : Nat) (pairs : List (Nat × Nat)) : Except String (List Event × FState) := do
      let some waiter := s.waiters.find? (fun w => w.id == wid)
        | throw s!"waiter {wid} does not exist"
      let key := waiter.channels
      if !key.contains channel then throw "waiter is not on that channel"
      if !tagMatches waiter.tag datum.tag then throw "waiter tag does not match datum tag"
      let mut s := s
      if waiter.kind != .peek then
        for (ch, id) in pairs do
          if !(ch == channel && id == datum.id) then
            match datumById s ch id with
            | some d => if d.kind == .linear then s := removeDatum s ch id
            | none => pure ()
      let preserved := waiter.kind == .peek || datum.kind == .persistent
      let mut events : List Event := []
      if waiter.kind != .persistent then
        s := removeWaiter s wid
        let rowEmpty := !(s.waiters.any (fun w => w.channels == key))
        if modeRemovesJoin mode rowEmpty then
          let mut removedOn : List Nat := []
          for c in key do
            if hasJoin s c key false then
              s := { s with joins := removeJoin s.joins c key }
              removedOn := removedOn ++ [c]
          events := events ++ [Event.joinCleanup key removedOn]
      if waiter.kind == .peek then
        if datum.kind == .linear then
          s := { s with pending := some datum }
          events := events ++ [Event.reproduce datum.channel datum.id datum.tag datum.kind]
        else
          s ← addDatum s datum
          events := events ++ [Event.stored datum.channel datum.id datum.tag datum.kind]
      else if datum.kind == .persistent then
        s ← addDatum s datum
        events := events ++ [Event.stored datum.channel datum.id datum.tag datum.kind]
      events := events ++ [Event.service false waiter.id waiter.kind pairs preserved]
      pure (events, s)

    settleProduceInstalled (s : FState) (channel : Nat) (datum : FData)
        (key : List Nat) (pairs : List (Nat × Nat)) : Except String (List Event × FState) := do
      let some installed := s.installed.find? (fun i => i.channels == key)
        | throw "installed waiter does not exist"
      if !key.contains channel then throw "installed waiter is not on that channel"
      if !tagMatches installed.tag datum.tag then throw "installed tag does not match datum tag"
      let mut s := s
      for (ch, id) in pairs do
        if !(ch == channel && id == datum.id) then
          match datumById s ch id with
          | some d => if d.kind == .linear then s := removeDatum s ch id
          | none => pure ()
      let mut events : List Event := []
      let preserved := datum.kind == .persistent
      if datum.kind == .persistent then
        s ← addDatum s datum
        events := events ++ [Event.stored datum.channel datum.id datum.tag datum.kind]
      events := events ++
        [Event.service true installed.id .persistent pairs preserved]
      pure (events, s)

    settleConsumeMatch (s : FState) (w : FWaiter) (pairs : List (Nat × Nat)) :
        Except String (List Event × FState) := do
      let mut s := s
      if w.kind != .peek then
        for (ch, id) in pairs do
          match datumById s ch id with
          | some d => if d.kind == .linear then s := removeDatum s ch id
          | none => pure ()
      if w.kind == .persistent then
        s := storeWaiter s w
      let preserved := w.kind == .peek
      pure ([Event.service false w.id w.kind pairs preserved], s)

def invariantErrors (s : FState) : List String := Id.run do
  let ids := idsInState s
  let mut errors : List String := []
  let seen := ids.foldl (fun (acc : List Nat × List String) id =>
      if acc.1.contains id then (acc.1, acc.2 ++ [s!"duplicate id {id}"])
      else (id :: acc.1, acc.2)) ([], [])
  errors := errors ++ seen.2
  for w in s.waiters do
    if w.channels.isEmpty || !(List.zip w.channels w.channels.tail).all (fun (a, b) => a < b) then
      errors := errors ++ [s!"waiter {w.id} has non-canonical channels"]
    for c in w.channels do
      if !hasJoin s c w.channels false then
        errors := errors ++ [s!"waiter {w.id} has no ordinary join on {c}"]
  for (c, key) in s.joins do
    if !key.contains c then errors := errors ++ [s!"join {key} indexed on {c}"]
    if !(s.waiters.any (fun w => w.channels == key)) then
      errors := errors ++ [s!"join {key} on {c} has no waiter row"]
  for i in s.installed do
    for c in i.channels do
      if !hasJoin s c i.channels true then
        errors := errors ++ [s!"installed waiter {i.id} has no installed join on {c}"]
  for (c, key) in s.installedJoins do
    if !key.contains c then errors := errors ++ [s!"installed join {key} indexed on {c}"]
    if !(s.installed.any (fun i => i.channels == key)) then
      errors := errors ++ [s!"installed join {key} on {c} has no installed waiter"]
  return errors

def peekFairnessOk (s : FState) : Bool :=
  s.waiters.all fun w =>
    if w.kind != .peek then true
    else
      let complete := w.channels.all fun c =>
        s.data.any (fun d => d.channel == c && tagMatches w.tag d.tag)
      if !complete then true
      else
        let ch := (w.channels.head?).getD 0
        let datum : FData :=
          { channel := ch, id := (idsInState s).foldl Nat.max 0 + 1, tag := w.tag, kind := .linear }
        (produceSelections s ch datum).any fun sel =>
          match sel with
          | .matchWaiter id _ => id == w.id
          | _ => false

structure TraceStep where
  command : Command
  selection : Selection
  events : List Event
  successor : FState
deriving Repr

structure Trace where
  name : String
  mode : Mode
  initial : FState
  steps : List TraceStep
deriving Repr

def parseStep (j : Json) : Except String TraceStep := do
  let command ← parseCommand (← j.getObjVal? "command")
  let selection ← parseSelection (← j.getObjVal? "selection")
  let events : List Event ← (← jFieldArr j "events").toList.mapM parseEvent
  let successor ← parseState (← j.getObjVal? "successor")
  pure { command, selection, events, successor }

def parseTrace (j : Json) : Except String Trace := do
  let name ← jFieldStr j "name"
  let modeStr ← jFieldStr j "mode"
  let mode ← match modeStr with
    | "legacy" => pure .legacy
    | "preserve" => pure .preserve
    | other => throw s!"unknown mode {other}"
  let initial ← parseState (← j.getObjVal? "initial")
  let steps : List TraceStep ← (← jFieldArr j "steps").toList.mapM parseStep
  pure { name, mode, initial, steps }

def checkTrace (tr : Trace) : Except String Unit := do
  let mut s := canonState tr.initial
  for step in tr.steps do
    let (events, next) ← applySelection tr.mode s step.command step.selection
    if events != step.events then
      throw s!"{tr.name}: events differ from model: {repr events} vs {repr step.events}"
    if canonState next != canonState step.successor then
      throw s!"{tr.name}: successor differs from model"
    s := canonState next
  pure ()

-- Bounded exploration: every enabled command from a small alphabet, up to depth 2.
def explorationAlphabet : List Command :=
  [ .produce 0 { channel := 0, id := 100, tag := 1, kind := .linear }
  , .produce 0 { channel := 0, id := 101, tag := 2, kind := .linear }
  , .produce 1 { channel := 1, id := 102, tag := 1, kind := .linear }
  , .consume { id := 200, kind := .linear, tag := 255, channels := [0] }
  , .consume { id := 201, kind := .peek, tag := 255, channels := [0] }
  , .consume { id := 202, kind := .persistent, tag := 255, channels := [0] }
  , .consume { id := 203, kind := .peek, tag := 1, channels := [0, 1] }
  , .reproduce
  ]

partial def exploreState (mode : Mode) (depth : Nat) (s : FState) (visited : List FState) :
    Except String (List FState) := do
  let s := canonState s
  let mut visited := visited
  let mut stack := [s]
  while !stack.isEmpty do
    let cur := stack.head!
    stack := stack.tail!
    if !visited.contains cur then
      visited := cur :: visited
      if mode == .preserve && !(invariantErrors cur).isEmpty then
        throw s!"exploration invariant failure at {repr cur}: {(invariantErrors cur).head!}"
      if mode == .preserve && !peekFairnessOk cur then
        throw s!"exploration peek fairness failure at {repr cur}"
      if depth > 0 then
        for cmd in explorationAlphabet do
          match enabledSelections cur cmd with
          | .error _ => pure ()
          | .ok selections =>
              if selections.length <= 32 then
                for sel in selections do
                  match applySelection mode cur cmd sel with
                  | .ok (_, next) => stack := canonState next :: stack
                  | .error _ => pure ()
  pure visited

def checkLines (lines : List String) : Except String Nat := do
  let mut count := 0
  for line in lines do
    if line.trim.isEmpty then continue
    let j ← match Json.parse line with
      | .ok j => pure j
      | .error e => throw s!"JSON parse error: {e}"
    let trace ← parseTrace j
    checkTrace trace
    let _ ← exploreState trace.mode 2 trace.initial ([] : List FState)
    count := count + 1
  pure count

def isFlag (a : String) := a.startsWith "--"

def runCheck (args : List String) : IO UInt32 := do
  let path? := args.find? fun a => !isFlag a
  let some path := path?
    | IO.eprintln "usage: rchain-join-cleanup-check <spec/conformance/join_cleanup.jsonl>"
      return 2
  let text ← IO.FS.readFile path
  match checkLines (text.splitOn "\n") with
  | .ok n =>
      IO.println s!"ok    join_cleanup.jsonl: {n} trace(s) checked against the Lean finite model"
      return 0
  | .error e =>
      IO.eprintln s!"FAIL  join_cleanup.jsonl: {e}"
      return 1

end RChainJoinCleanupCheck

def main (args : List String) : IO UInt32 := RChainJoinCleanupCheck.runCheck args
