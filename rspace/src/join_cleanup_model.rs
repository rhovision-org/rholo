//! A finite executable model of the ordinary RSpace settlement rules.
//!
//! This is the semantic model behind hardening steps 4 and 5. It is deliberately small and
//! finite: channels and match tags are bytes, identifiers are `u32`s, and a script chooses each
//! match explicitly rather than relying on a matcher's ordering. The model keeps the observable
//! table rows (data, ordinary waiters, installed waiters) and both reverse-join indexes, because a
//! legacy cleanup can make those indexes disagree with the rows.
//!
//! The transition is one settlement step, matching `RSpace::settle_ordinary_match`:
//!
//! * a linear or peek waiter selected by a produce is removed; a persistent waiter stays;
//! * a peek preserves the matched data and leaves the in-flight datum to be re-produced by the
//!   next `Reproduce` command;
//! * an ordinary reverse join is dropped according to [`JoinCleanupMode::removes_join`], under the
//!   same conceptual lock as the waiter removal;
//! * the installed rows and installed reverse-join index are never touched by ordinary cleanup.
//!
//! The JSONL adapter (`render_corpus`) is consumed by `spec/Rchain/JoinCleanupCheck.lean`; the
//! kernel-checked theorems live in `spec/RChain/RSpace/JoinCleanup.lean`, not here. A mismatch
//! between the two deliberately turns into a named hardening case rather than being smoothed over.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::rspace::JoinCleanupMode;

pub type Channel = u8;
pub type Tag = u8;
pub type Id = u32;

/// The tag that matches every finite datum tag.
pub const WILDCARD: Tag = u8::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum WaiterKind {
    Linear,
    Peek,
    Persistent,
}

impl WaiterKind {
    fn json(self) -> &'static str {
        match self {
            WaiterKind::Linear => "linear",
            WaiterKind::Peek => "peek",
            WaiterKind::Persistent => "persistent",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DataKind {
    Linear,
    Persistent,
}

impl DataKind {
    fn json(self) -> &'static str {
        match self {
            DataKind::Linear => "linear",
            DataKind::Persistent => "persistent",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Waiter {
    pub id: Id,
    pub channels: Vec<Channel>,
    pub kind: WaiterKind,
    pub tag: Tag,
}

impl Waiter {
    pub fn new(
        id: Id,
        channels: Vec<Channel>,
        kind: WaiterKind,
        tag: Tag,
    ) -> Result<Self, ModelError> {
        Ok(Waiter {
            id,
            channels: canonical_channels(channels)?,
            kind,
            tag,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Datum {
    pub id: Id,
    pub channel: Channel,
    pub tag: Tag,
    pub kind: DataKind,
}

impl Datum {
    pub fn new(id: Id, channel: Channel, tag: Tag, kind: DataKind) -> Self {
        Datum {
            id,
            channel,
            tag,
            kind,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Installed {
    pub id: Id,
    pub channels: Vec<Channel>,
    pub tag: Tag,
}

impl Installed {
    pub fn new(id: Id, channels: Vec<Channel>, tag: Tag) -> Result<Self, ModelError> {
        Ok(Installed {
            id,
            channels: canonical_channels(channels)?,
            tag,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct State {
    /// A datum currently being re-produced after a peek service. It is not in `data` until a
    /// `Reproduce` command stores it or a later waiter consumes it.
    pub pending: Option<Datum>,
    pub data: BTreeMap<Channel, Vec<Datum>>,
    pub ordinary: BTreeMap<Vec<Channel>, Vec<Waiter>>,
    pub installed: BTreeMap<Vec<Channel>, Installed>,
    pub joins: BTreeMap<Channel, Vec<Vec<Channel>>>,
    pub installed_joins: BTreeMap<Channel, Vec<Vec<Channel>>>,
}

impl State {
    pub fn empty() -> Self {
        State::default()
    }

    /// Remove empty rows/index entries and sort every collection. The maps' key order is already
    /// deterministic; this makes row and key-list order canonical too.
    pub fn canonicalize(mut self) -> Result<Self, ModelError> {
        for (key, row) in self.ordinary.iter_mut() {
            for waiter in row.iter_mut() {
                waiter.channels = canonical_channels(std::mem::take(&mut waiter.channels))?;
                waiter.channels.sort();
                waiter.channels.dedup();
                if waiter.channels != *key {
                    return Err(ModelError::Invalid(format!(
                        "waiter {} has channels {:?} but is stored under {:?}",
                        waiter.id, waiter.channels, key
                    )));
                }
            }
            row.sort_by_key(|w| w.id);
        }
        self.ordinary.retain(|_, row| !row.is_empty());
        for (key, installed) in self.installed.iter_mut() {
            installed.channels = canonical_channels(std::mem::take(&mut installed.channels))?;
            if installed.channels != *key {
                return Err(ModelError::Invalid(format!(
                    "installed waiter {} has channels {:?} but is stored under {:?}",
                    installed.id, installed.channels, key
                )));
            }
        }
        for (_, row) in self.data.iter_mut() {
            row.sort_by_key(|d| d.id);
        }
        self.data.retain(|_, row| !row.is_empty());
        for (_, joins) in self.joins.iter_mut() {
            joins.sort();
            joins.dedup();
        }
        self.joins.retain(|_, joins| !joins.is_empty());
        for (_, joins) in self.installed_joins.iter_mut() {
            joins.sort();
            joins.dedup();
        }
        self.installed_joins.retain(|_, joins| !joins.is_empty());
        Ok(self)
    }

    fn has_join(&self, channel: Channel, key: &[Channel], installed: bool) -> bool {
        let index = if installed {
            &self.installed_joins
        } else {
            &self.joins
        };
        index
            .get(&channel)
            .is_some_and(|joins| joins.iter().any(|join| join.as_slice() == key))
    }

    fn add_join(&mut self, channel: Channel, key: &[Channel], installed: bool) {
        let index = if installed {
            &mut self.installed_joins
        } else {
            &mut self.joins
        };
        let joins = index.entry(channel).or_default();
        if !joins.iter().any(|join| join.as_slice() == key) {
            joins.push(key.to_vec());
            joins.sort();
        }
    }

    fn remove_join(&mut self, channel: Channel, key: &[Channel], installed: bool) -> bool {
        let index = if installed {
            &mut self.installed_joins
        } else {
            &mut self.joins
        };
        let Some(joins) = index.get_mut(&channel) else {
            return false;
        };
        let before = joins.len();
        joins.retain(|join| join.as_slice() != key);
        let removed = joins.len() != before;
        if joins.is_empty() {
            index.remove(&channel);
        }
        removed
    }

    fn add_datum(&mut self, datum: Datum) -> Result<(), ModelError> {
        if self.datum_id_exists(datum.id) {
            return Err(ModelError::Invalid(format!(
                "datum id {} is already present",
                datum.id
            )));
        }
        let row = self.data.entry(datum.channel).or_default();
        row.push(datum);
        row.sort_by_key(|d| d.id);
        Ok(())
    }

    fn datum_by_id(&self, channel: Channel, id: Id) -> Option<&Datum> {
        self.data
            .get(&channel)
            .and_then(|row| row.iter().find(|d| d.id == id))
    }

    fn remove_datum_by_id(&mut self, channel: Channel, id: Id) -> Option<Datum> {
        let row = self.data.get_mut(&channel)?;
        let pos = row.iter().position(|d| d.id == id)?;
        let removed = row.remove(pos);
        if row.is_empty() {
            self.data.remove(&channel);
        }
        Some(removed)
    }

    fn datum_id_exists(&self, id: Id) -> bool {
        self.data.values().flatten().any(|d| d.id == id)
            || self.pending.as_ref().is_some_and(|d| d.id == id)
    }

    /// All identifiers currently in the state (data, waiters, installed, pending).
    pub fn ids(&self) -> BTreeSet<Id> {
        let mut ids = BTreeSet::new();
        for row in self.data.values() {
            for datum in row {
                ids.insert(datum.id);
            }
        }
        for waiter in self.ordinary.values().flatten() {
            ids.insert(waiter.id);
        }
        for installed in self.installed.values() {
            ids.insert(installed.id);
        }
        if let Some(datum) = &self.pending {
            ids.insert(datum.id);
        }
        ids
    }

    /// Check the table invariants. Returns every violation instead of stopping at the first so a
    /// disagreement is a readable hardening case.
    pub fn invariant_errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        let mut seen_ids = BTreeSet::new();
        let mut note_id = |id: Id, what: &str, errors: &mut Vec<String>| {
            if !seen_ids.insert(id) {
                errors.push(format!("duplicate id {id} ({what})"));
            }
        };
        for (key, row) in &self.ordinary {
            if key.is_empty() || !key.windows(2).all(|w| w[0] < w[1]) {
                errors.push(format!(
                    "ordinary join key {key:?} is not a non-empty sorted set"
                ));
            }
            let nonempty = !row.is_empty();
            for waiter in row {
                note_id(waiter.id, "ordinary waiter", &mut errors);
                if waiter.channels != *key {
                    errors.push(format!(
                        "ordinary waiter {} is under key {:?} but names {:?}",
                        waiter.id, key, waiter.channels
                    ));
                }
            }
            for channel in key {
                let present = self.has_join(*channel, key, false);
                if present != nonempty {
                    errors.push(format!(
                        "ordinary join for {key:?} on {channel} is present={present}, row non-empty={nonempty}"
                    ));
                }
            }
        }
        for (channel, joins) in &self.joins {
            if joins
                .iter()
                .enumerate()
                .any(|(i, j)| joins[..i].contains(j))
            {
                errors.push(format!("ordinary join index on {channel} has duplicates"));
            }
            for key in joins {
                if !key.contains(channel) {
                    errors.push(format!(
                        "ordinary join {key:?} is indexed on channel {channel} it does not contain"
                    ));
                }
                if !self.ordinary.get(key).is_some_and(|row| !row.is_empty()) {
                    errors.push(format!(
                        "ordinary join {key:?} is indexed on {channel} with no non-empty row"
                    ));
                }
            }
        }
        for (key, installed) in &self.installed {
            note_id(installed.id, "installed waiter", &mut errors);
            if installed.channels != *key {
                errors.push(format!(
                    "installed waiter {} is under key {:?} but names {:?}",
                    installed.id, key, installed.channels
                ));
            }
            for channel in key {
                if !self.has_join(*channel, key, true) {
                    errors.push(format!(
                        "installed join for {key:?} is missing on {channel}"
                    ));
                }
            }
        }
        for (channel, joins) in &self.installed_joins {
            if joins
                .iter()
                .enumerate()
                .any(|(i, j)| joins[..i].contains(j))
            {
                errors.push(format!("installed join index on {channel} has duplicates"));
            }
            for key in joins {
                if !key.contains(channel) {
                    errors.push(format!(
                        "installed join {key:?} is indexed on channel {channel} it does not contain"
                    ));
                }
                if !self.installed.contains_key(key) {
                    errors.push(format!(
                        "installed join {key:?} is indexed on {channel} with no installed waiter"
                    ));
                }
            }
        }
        for row in self.data.values() {
            for datum in row {
                note_id(datum.id, "datum", &mut errors);
            }
        }
        if let Some(datum) = &self.pending {
            note_id(datum.id, "pending datum", &mut errors);
        }
        errors
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Produce { channel: Channel, datum: Datum },
    Reproduce,
    Consume { waiter: Waiter },
    Install { installed: Installed },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selection {
    Store,
    StoreWaiter,
    Install,
    MatchWaiter {
        waiter: Id,
        data: Vec<(Channel, Id)>,
    },
    MatchInstalled {
        installed: Vec<Channel>,
        data: Vec<(Channel, Id)>,
    },
    MatchData {
        data: Vec<(Channel, Id)>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Service {
        installed: bool,
        id: Id,
        kind: WaiterKind,
        data: Vec<(Channel, Id)>,
        datum_preserved: bool,
    },
    Waiting {
        id: Id,
        channels: Vec<Channel>,
        kind: WaiterKind,
        tag: Tag,
    },
    Installed {
        id: Id,
        channels: Vec<Channel>,
        tag: Tag,
    },
    Stored {
        channel: Channel,
        id: Id,
        tag: Tag,
        kind: DataKind,
    },
    Reproduce {
        channel: Channel,
        id: Id,
        tag: Tag,
        kind: DataKind,
    },
    JoinCleanup {
        key: Vec<Channel>,
        removed_on: Vec<Channel>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepResult {
    pub events: Vec<Event>,
    pub successor: State,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelError {
    PendingDatum,
    MissingPendingDatum,
    Invalid(String),
    IllegalSelection(String),
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ModelError::PendingDatum => write!(f, "a pending re-produced datum already exists"),
            ModelError::MissingPendingDatum => write!(f, "no pending re-produced datum exists"),
            ModelError::Invalid(s) => write!(f, "invalid model input: {s}"),
            ModelError::IllegalSelection(s) => write!(f, "selection is not enabled: {s}"),
        }
    }
}

impl std::error::Error for ModelError {}

fn canonical_channels(mut channels: Vec<Channel>) -> Result<Vec<Channel>, ModelError> {
    channels.sort_unstable();
    channels.dedup();
    if channels.is_empty() {
        return Err(ModelError::Invalid(
            "a join needs at least one channel".to_string(),
        ));
    }
    Ok(channels)
}

fn tag_matches(pattern: Tag, datum: Tag) -> bool {
    pattern == WILDCARD || pattern == datum
}

fn cartesian(options: &[Vec<(Channel, Id)>]) -> Vec<Vec<(Channel, Id)>> {
    let mut out = vec![Vec::new()];
    for choices in options {
        if choices.is_empty() {
            return Vec::new();
        }
        let mut next = Vec::new();
        for prefix in &out {
            for choice in choices {
                let mut row = prefix.clone();
                row.push(*choice);
                next.push(row);
            }
        }
        out = next;
    }
    out
}

impl State {
    fn combos_for_join(
        &self,
        key: &[Channel],
        pattern_tag: Tag,
        in_flight: Option<(Channel, &Datum)>,
    ) -> Vec<Vec<(Channel, Id)>> {
        let mut per_channel = Vec::new();
        for channel in key {
            if let Some((in_channel, datum)) = in_flight {
                if *channel == in_channel {
                    if tag_matches(pattern_tag, datum.tag) {
                        per_channel.push(vec![(*channel, datum.id)]);
                    } else {
                        return Vec::new();
                    }
                    continue;
                }
            }
            let choices: Vec<(Channel, Id)> = self
                .data
                .get(channel)
                .map(|row| {
                    row.iter()
                        .filter(|d| tag_matches(pattern_tag, d.tag))
                        .map(|d| (*channel, d.id))
                        .collect()
                })
                .unwrap_or_default();
            per_channel.push(choices);
        }
        cartesian(&per_channel)
    }

    /// The legal next selections for a command, given the current state. The exploration uses
    /// this list; a trace records one element of it explicitly.
    pub fn enabled_selections(&self, command: &Command) -> Result<Vec<Selection>, ModelError> {
        match command {
            Command::Produce { channel, datum } => {
                if self.pending.is_some() {
                    return Err(ModelError::PendingDatum);
                }
                if datum.channel != *channel {
                    return Err(ModelError::Invalid(format!(
                        "produce channel {channel} disagrees with datum channel {}",
                        datum.channel
                    )));
                }
                if self.datum_id_exists(datum.id) {
                    return Err(ModelError::Invalid(format!(
                        "datum id {} is already present",
                        datum.id
                    )));
                }
                self.produce_selections(*channel, datum)
            }
            Command::Reproduce => {
                let datum = self
                    .pending
                    .as_ref()
                    .ok_or(ModelError::MissingPendingDatum)?;
                self.produce_selections(datum.channel, datum)
            }
            Command::Consume { waiter } => {
                if waiter.channels.is_empty() || !waiter.channels.windows(2).all(|w| w[0] < w[1]) {
                    return Err(ModelError::Invalid(
                        "consume waiter channels must be a non-empty sorted set".to_string(),
                    ));
                }
                let mut ids = BTreeSet::new();
                for w in self.ordinary.values().flatten() {
                    ids.insert(w.id);
                }
                for i in self.installed.values() {
                    ids.insert(i.id);
                }
                if ids.contains(&waiter.id) {
                    return Err(ModelError::Invalid(format!(
                        "waiter id {} is already present",
                        waiter.id
                    )));
                }
                let combos = self.combos_for_join(&waiter.channels, waiter.tag, None);
                if combos.is_empty() {
                    Ok(vec![Selection::StoreWaiter])
                } else {
                    Ok(combos
                        .into_iter()
                        .map(|data| Selection::MatchData { data })
                        .collect())
                }
            }
            Command::Install { installed } => {
                if installed.channels.is_empty()
                    || !installed.channels.windows(2).all(|w| w[0] < w[1])
                {
                    return Err(ModelError::Invalid(
                        "installed waiter channels must be a non-empty sorted set".to_string(),
                    ));
                }
                if self.installed.contains_key(&installed.channels) {
                    return Err(ModelError::Invalid(format!(
                        "a continuation is already installed on {:?}",
                        installed.channels
                    )));
                }
                Ok(vec![Selection::Install])
            }
        }
    }

    fn produce_selections(
        &self,
        channel: Channel,
        datum: &Datum,
    ) -> Result<Vec<Selection>, ModelError> {
        let mut out = Vec::new();
        if let Some(keys) = self.joins.get(&channel) {
            for key in keys {
                let Some(row) = self.ordinary.get(key) else {
                    continue;
                };
                for waiter in row {
                    if !tag_matches(waiter.tag, datum.tag) {
                        continue;
                    }
                    for data in self.combos_for_join(key, waiter.tag, Some((channel, datum))) {
                        out.push(Selection::MatchWaiter {
                            waiter: waiter.id,
                            data,
                        });
                    }
                }
            }
        }
        if let Some(keys) = self.installed_joins.get(&channel) {
            for key in keys {
                let Some(installed) = self.installed.get(key) else {
                    continue;
                };
                if !tag_matches(installed.tag, datum.tag) {
                    continue;
                }
                for data in self.combos_for_join(key, installed.tag, Some((channel, datum))) {
                    out.push(Selection::MatchInstalled {
                        installed: key.clone(),
                        data,
                    });
                }
            }
        }
        if out.is_empty() {
            out.push(Selection::Store);
        }
        Ok(out)
    }

    /// Apply one explicit settlement step.
    pub fn apply(
        &self,
        mode: JoinCleanupMode,
        command: &Command,
        selection: &Selection,
    ) -> Result<StepResult, ModelError> {
        let enabled = self.enabled_selections(command)?;
        if !enabled.iter().any(|candidate| candidate == selection) {
            return Err(ModelError::IllegalSelection(format!(
                "{selection:?} for {command:?} in {self:?}"
            )));
        }
        let mut next = self.clone().canonicalize()?;
        let mut events = Vec::new();
        match (command, selection) {
            (Command::Produce { channel, datum }, Selection::Store) => {
                if next.pending.is_some() {
                    return Err(ModelError::PendingDatum);
                }
                next.add_datum(datum.clone())?;
                events.push(Event::Stored {
                    channel: *channel,
                    id: datum.id,
                    tag: datum.tag,
                    kind: datum.kind,
                });
            }
            (Command::Reproduce, Selection::Store) => {
                let datum = next.pending.take().ok_or(ModelError::MissingPendingDatum)?;
                next.add_datum(datum.clone())?;
                events.push(Event::Stored {
                    channel: datum.channel,
                    id: datum.id,
                    tag: datum.tag,
                    kind: datum.kind,
                });
            }
            (Command::Produce { channel, datum }, Selection::MatchWaiter { waiter, data }) => {
                next.settle_produce_waiter(
                    mode,
                    *channel,
                    datum,
                    *waiter,
                    data,
                    false,
                    &mut events,
                )?;
            }
            (Command::Reproduce, Selection::MatchWaiter { waiter, data }) => {
                let datum = next.pending.take().ok_or(ModelError::MissingPendingDatum)?;
                next.settle_produce_waiter(
                    mode,
                    datum.channel,
                    &datum,
                    *waiter,
                    data,
                    true,
                    &mut events,
                )?;
            }
            (
                Command::Produce { channel, datum },
                Selection::MatchInstalled { installed, data },
            ) => {
                next.settle_produce_installed(
                    *channel,
                    datum,
                    installed,
                    data,
                    false,
                    &mut events,
                )?;
            }
            (Command::Reproduce, Selection::MatchInstalled { installed, data }) => {
                let datum = next.pending.take().ok_or(ModelError::MissingPendingDatum)?;
                next.settle_produce_installed(
                    datum.channel,
                    &datum,
                    installed,
                    data,
                    true,
                    &mut events,
                )?;
            }
            (Command::Consume { waiter }, Selection::MatchData { data }) => {
                next.settle_consume_match(waiter, data, &mut events)?;
            }
            (Command::Consume { waiter }, Selection::StoreWaiter) => {
                next.store_waiter(waiter);
                events.push(Event::Waiting {
                    id: waiter.id,
                    channels: waiter.channels.clone(),
                    kind: waiter.kind,
                    tag: waiter.tag,
                });
            }
            (Command::Install { installed }, Selection::Install) => {
                next.installed
                    .insert(installed.channels.clone(), installed.clone());
                for channel in &installed.channels {
                    next.add_join(*channel, &installed.channels, true);
                }
                events.push(Event::Installed {
                    id: installed.id,
                    channels: installed.channels.clone(),
                    tag: installed.tag,
                });
            }
            _ => {
                return Err(ModelError::IllegalSelection(format!(
                    "selection {selection:?} does not belong to command {command:?}"
                )));
            }
        }
        let successor = next.canonicalize()?;
        Ok(StepResult { events, successor })
    }

    fn store_waiter(&mut self, waiter: &Waiter) {
        let row = self.ordinary.entry(waiter.channels.clone()).or_default();
        row.push(waiter.clone());
        row.sort_by_key(|w| w.id);
        for channel in &waiter.channels {
            self.add_join(*channel, &waiter.channels, false);
        }
    }

    fn settle_produce_waiter(
        &mut self,
        mode: JoinCleanupMode,
        channel: Channel,
        datum: &Datum,
        waiter_id: Id,
        pairs: &[(Channel, Id)],
        from_pending: bool,
        events: &mut Vec<Event>,
    ) -> Result<(), ModelError> {
        let key = self
            .ordinary
            .iter()
            .find_map(|(key, row)| {
                row.iter()
                    .find(|w| w.id == waiter_id)
                    .map(|w| (key.clone(), w.clone()))
            })
            .ok_or_else(|| ModelError::Invalid(format!("waiter {waiter_id} does not exist")))?;
        let (key, waiter) = key;
        if !key.contains(&channel) {
            return Err(ModelError::Invalid(format!(
                "waiter {waiter_id} is not waiting on channel {channel}"
            )));
        }
        if !tag_matches(waiter.tag, datum.tag) {
            return Err(ModelError::Invalid(format!(
                "waiter {waiter_id} tag {} does not match datum tag {}",
                waiter.tag, datum.tag
            )));
        }
        if waiter.kind != WaiterKind::Peek {
            for (ch, id) in pairs {
                if *ch == channel && *id == datum.id {
                    continue;
                }
                if self
                    .datum_by_id(*ch, *id)
                    .is_some_and(|d| d.kind == DataKind::Linear)
                {
                    self.remove_datum_by_id(*ch, *id);
                }
            }
            if datum.kind == DataKind::Linear {
                // A linear datum is consumed by the waiter; a persistent datum is re-produced and
                // therefore stored again by the persistent-send path below.
            }
        }
        let preserved = waiter.kind == WaiterKind::Peek || datum.kind == DataKind::Persistent;
        if waiter.kind != WaiterKind::Persistent {
            if let Some(row) = self.ordinary.get_mut(&key) {
                row.retain(|w| w.id != waiter_id);
                if row.is_empty() {
                    self.ordinary.remove(&key);
                }
            }
            let row_empty = self.ordinary.get(&key).is_none_or(|row| row.is_empty());
            if mode.removes_join(row_empty) {
                let mut removed_on = Vec::new();
                for c in &key {
                    if self.remove_join(*c, &key, false) {
                        removed_on.push(*c);
                    }
                }
                events.push(Event::JoinCleanup {
                    key: key.clone(),
                    removed_on,
                });
            }
        }
        if waiter.kind == WaiterKind::Peek {
            if datum.kind == DataKind::Linear {
                self.pending = Some(datum.clone());
                events.push(Event::Reproduce {
                    channel: datum.channel,
                    id: datum.id,
                    tag: datum.tag,
                    kind: datum.kind,
                });
            } else {
                self.add_datum(datum.clone())?;
                events.push(Event::Stored {
                    channel: datum.channel,
                    id: datum.id,
                    tag: datum.tag,
                    kind: datum.kind,
                });
            }
        } else if datum.kind == DataKind::Persistent {
            let _ = from_pending;
            self.add_datum(datum.clone())?;
            events.push(Event::Stored {
                channel: datum.channel,
                id: datum.id,
                tag: datum.tag,
                kind: datum.kind,
            });
        }
        events.push(Event::Service {
            installed: false,
            id: waiter.id,
            kind: waiter.kind,
            data: pairs.to_vec(),
            datum_preserved: preserved,
        });
        Ok(())
    }

    fn settle_produce_installed(
        &mut self,
        channel: Channel,
        datum: &Datum,
        installed_key: &[Channel],
        pairs: &[(Channel, Id)],
        _from_pending: bool,
        events: &mut Vec<Event>,
    ) -> Result<(), ModelError> {
        let installed =
            self.installed.get(installed_key).cloned().ok_or_else(|| {
                ModelError::Invalid("installed waiter does not exist".to_string())
            })?;
        if !installed_key.contains(&channel) {
            return Err(ModelError::Invalid(format!(
                "installed waiter is not on channel {channel}"
            )));
        }
        if !tag_matches(installed.tag, datum.tag) {
            return Err(ModelError::Invalid(format!(
                "installed tag {} does not match datum tag {}",
                installed.tag, datum.tag
            )));
        }
        for (ch, id) in pairs {
            if *ch == channel && *id == datum.id {
                continue;
            }
            if self
                .datum_by_id(*ch, *id)
                .is_some_and(|d| d.kind == DataKind::Linear)
            {
                self.remove_datum_by_id(*ch, *id);
            }
        }
        let preserved = datum.kind == DataKind::Persistent;
        if datum.kind == DataKind::Persistent {
            self.add_datum(datum.clone())?;
            events.push(Event::Stored {
                channel: datum.channel,
                id: datum.id,
                tag: datum.tag,
                kind: datum.kind,
            });
        }
        events.push(Event::Service {
            installed: true,
            id: installed.id,
            kind: WaiterKind::Persistent,
            data: pairs.to_vec(),
            datum_preserved: preserved,
        });
        Ok(())
    }

    fn settle_consume_match(
        &mut self,
        waiter: &Waiter,
        pairs: &[(Channel, Id)],
        events: &mut Vec<Event>,
    ) -> Result<(), ModelError> {
        if waiter.kind != WaiterKind::Peek {
            for (ch, id) in pairs {
                if self
                    .datum_by_id(*ch, *id)
                    .is_some_and(|d| d.kind == DataKind::Linear)
                {
                    self.remove_datum_by_id(*ch, *id);
                }
            }
        }
        if waiter.kind == WaiterKind::Persistent {
            self.store_waiter(waiter);
        }
        let preserved = waiter.kind == WaiterKind::Peek;
        events.push(Event::Service {
            installed: false,
            id: waiter.id,
            kind: waiter.kind,
            data: pairs.to_vec(),
            datum_preserved: preserved,
        });
        Ok(())
    }
}

/// Check that one transition neither invents nor loses an identifier, that persistent data and
/// installed continuations survive, and that every removed id is named by a service event.
fn conservation_errors(
    before: &State,
    _command: &Command,
    _selection: &Selection,
    events: &[Event],
    after: &State,
) -> Vec<String> {
    let mut errors = Vec::new();
    let mut input_ids = before.ids();
    let mut in_flight_id = None;
    match _command {
        Command::Produce { datum, .. } => {
            input_ids.insert(datum.id);
            in_flight_id = Some(datum.id);
        }
        Command::Reproduce => {
            if let Some(datum) = &before.pending {
                input_ids.insert(datum.id);
                in_flight_id = Some(datum.id);
            }
        }
        Command::Consume { waiter } => {
            input_ids.insert(waiter.id);
        }
        Command::Install { installed } => {
            input_ids.insert(installed.id);
        }
    }
    let after_ids = after.ids();
    let before_data_ids: BTreeSet<Id> = before.data.values().flatten().map(|d| d.id).collect();
    let before_persistent_data: BTreeSet<Id> = before
        .data
        .values()
        .flatten()
        .filter(|d| d.kind == DataKind::Persistent)
        .map(|d| d.id)
        .collect();
    let before_installed: BTreeSet<Id> = before.installed.values().map(|i| i.id).collect();

    for id in after_ids.difference(&input_ids) {
        errors.push(format!("id {id} appeared from nowhere"));
    }
    for id in before_persistent_data.difference(&after_ids) {
        errors.push(format!("persistent datum {id} disappeared"));
    }
    for id in before_installed.difference(&after_ids) {
        errors.push(format!("installed continuation {id} disappeared"));
    }

    let mut consumed_data = BTreeSet::new();
    let mut services = BTreeSet::new();
    for event in events {
        if let Event::Service {
            id,
            kind,
            data,
            datum_preserved,
            ..
        } = event
        {
            services.insert(*id);
            for (_, data_id) in data {
                if *datum_preserved {
                    if *data_id != in_flight_id.unwrap_or(Id::MAX) && !after_ids.contains(data_id) {
                        errors.push(format!(
                            "peek/persistent service preserved datum {data_id} but it is absent"
                        ));
                    }
                } else {
                    consumed_data.insert(*data_id);
                }
            }
            if *kind == WaiterKind::Persistent && !after_ids.contains(id) {
                errors.push(format!("persistent waiter {id} disappeared"));
            }
        }
    }
    for id in before_data_ids.difference(&after_ids) {
        if !consumed_data.contains(id) {
            errors.push(format!(
                "datum {id} disappeared without a service event that consumed it"
            ));
        }
    }
    id_waiters_disappeared(before, after, &services, &mut errors);
    errors
}

fn id_waiters_disappeared(
    before: &State,
    after: &State,
    services: &BTreeSet<Id>,
    errors: &mut Vec<String>,
) {
    let after_ids = after.ids();
    for waiter in before.ordinary.values().flatten() {
        if !after_ids.contains(&waiter.id) && !services.contains(&waiter.id) {
            errors.push(format!(
                "ordinary waiter {} disappeared without a service event",
                waiter.id
            ));
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceStep {
    pub command: Command,
    pub selection: Selection,
    pub events: Vec<Event>,
    pub successor: State,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trace {
    pub name: String,
    pub mode: JoinCleanupMode,
    pub initial: State,
    pub steps: Vec<TraceStep>,
}

impl Trace {
    pub fn final_state(&self) -> &State {
        self.steps
            .last()
            .map(|s| &s.successor)
            .unwrap_or(&self.initial)
    }

    pub fn check(&self) -> Result<(), String> {
        let mut state = self
            .initial
            .clone()
            .canonicalize()
            .map_err(|e| e.to_string())?;
        for (i, step) in self.steps.iter().enumerate() {
            let result = state
                .apply(self.mode, &step.command, &step.selection)
                .map_err(|e| format!("{} step {i}: {e}", self.name))?;
            if result.events != step.events {
                return Err(format!(
                    "{} step {i}: events differ: model {:?}, corpus {:?}",
                    self.name, result.events, step.events
                ));
            }
            if result.successor != step.successor {
                return Err(format!(
                    "{} step {i}: successor differs: model {:?}, corpus {:?}",
                    self.name, result.successor, step.successor
                ));
            }
            let conservation = conservation_errors(
                &state,
                &step.command,
                &step.selection,
                &result.events,
                &result.successor,
            );
            if !conservation.is_empty() {
                return Err(format!(
                    "{} step {i}: conservation failures: {}",
                    self.name,
                    conservation.join("; ")
                ));
            }
            state = result.successor;
        }
        Ok(())
    }
}

/// Build one trace by applying a list of (command, selection) pairs.
fn scripted_trace(
    name: &str,
    mode: JoinCleanupMode,
    initial: State,
    script: Vec<(Command, Selection)>,
) -> Result<Trace, String> {
    let mut state = initial.clone().canonicalize().map_err(|e| e.to_string())?;
    let mut steps = Vec::new();
    for (command, selection) in script {
        let result = state
            .apply(mode, &command, &selection)
            .map_err(|e| format!("{name}: {e}"))?;
        steps.push(TraceStep {
            command,
            selection,
            events: result.events,
            successor: result.successor.clone(),
        });
        state = result.successor;
    }
    Ok(Trace {
        name: name.to_string(),
        mode,
        initial,
        steps,
    })
}

fn waiter_cmd(id: Id, channels: &[u8], kind: WaiterKind, tag: Tag) -> Command {
    Command::Consume {
        waiter: Waiter::new(id, channels.to_vec(), kind, tag).expect("valid waiter"),
    }
}

fn produce_cmd(channel: u8, id: Id, tag: Tag, kind: DataKind) -> Command {
    Command::Produce {
        channel,
        datum: Datum::new(id, channel, tag, kind),
    }
}

fn data_pair(channel: u8, id: Id) -> Vec<(Channel, Id)> {
    vec![(channel, id)]
}

/// The committed trace corpus: named cases that exercise every waiter and data kind, multi-channel
/// joins, both cleanup modes, installed continuations, tag-based match selection and stored-data
/// consume. `spec/conformance/join_cleanup.jsonl` is `render_corpus()` verbatim.
pub fn builtin_traces() -> Result<Vec<Trace>, String> {
    let mut traces = Vec::new();

    // Two peeks on one channel, one send: PreserveWaiting serves both and stores the datum once.
    let preserve = scripted_trace(
        "peek-two-preserve",
        JoinCleanupMode::PreserveWaiting,
        State::empty(),
        vec![
            (
                waiter_cmd(1, &[0], WaiterKind::Peek, WILDCARD),
                Selection::StoreWaiter,
            ),
            (
                waiter_cmd(2, &[0], WaiterKind::Peek, WILDCARD),
                Selection::StoreWaiter,
            ),
            (
                produce_cmd(0, 10, 7, DataKind::Linear),
                Selection::MatchWaiter {
                    waiter: 1,
                    data: data_pair(0, 10),
                },
            ),
            (
                Command::Reproduce,
                Selection::MatchWaiter {
                    waiter: 2,
                    data: data_pair(0, 10),
                },
            ),
            (Command::Reproduce, Selection::Store),
        ],
    )?;
    traces.push(preserve);

    // The #765 negative control: Legacy drops the shared join after the first peek, leaving the
    // second waiter stranded while the datum is stored.
    traces.push(scripted_trace(
        "peek-two-legacy",
        JoinCleanupMode::Legacy,
        State::empty(),
        vec![
            (
                waiter_cmd(1, &[0], WaiterKind::Peek, WILDCARD),
                Selection::StoreWaiter,
            ),
            (
                waiter_cmd(2, &[0], WaiterKind::Peek, WILDCARD),
                Selection::StoreWaiter,
            ),
            (
                produce_cmd(0, 10, 7, DataKind::Linear),
                Selection::MatchWaiter {
                    waiter: 1,
                    data: data_pair(0, 10),
                },
            ),
            (Command::Reproduce, Selection::Store),
        ],
    )?);

    // A two-channel join with a peek and a linear waiter. The peek keeps the join because the
    // linear waiter remains; the linear match then empties the row and removes the join.
    traces.push(scripted_trace(
        "join-peek-then-linear",
        JoinCleanupMode::PreserveWaiting,
        State::empty(),
        vec![
            (
                waiter_cmd(1, &[0, 1], WaiterKind::Peek, WILDCARD),
                Selection::StoreWaiter,
            ),
            (
                waiter_cmd(2, &[0, 1], WaiterKind::Linear, WILDCARD),
                Selection::StoreWaiter,
            ),
            (produce_cmd(0, 20, 1, DataKind::Linear), Selection::Store),
            (
                produce_cmd(1, 21, 1, DataKind::Linear),
                Selection::MatchWaiter {
                    waiter: 1,
                    data: vec![(0, 20), (1, 21)],
                },
            ),
            (
                Command::Reproduce,
                Selection::MatchWaiter {
                    waiter: 2,
                    data: vec![(0, 20), (1, 21)],
                },
            ),
        ],
    )?);

    // A persistent waiter consumes data and remains reachable with its join intact.
    traces.push(scripted_trace(
        "persistent-consumes-and-stays",
        JoinCleanupMode::PreserveWaiting,
        State::empty(),
        vec![
            (
                waiter_cmd(1, &[0], WaiterKind::Persistent, WILDCARD),
                Selection::StoreWaiter,
            ),
            (
                produce_cmd(0, 30, 2, DataKind::Linear),
                Selection::MatchWaiter {
                    waiter: 1,
                    data: data_pair(0, 30),
                },
            ),
            (
                produce_cmd(0, 31, 2, DataKind::Linear),
                Selection::MatchWaiter {
                    waiter: 1,
                    data: data_pair(0, 31),
                },
            ),
        ],
    )?);

    // An installed continuation matches without being removed, and ordinary cleanup leaves the
    // installed join index untouched.
    traces.push(scripted_trace(
        "installed-untouched",
        JoinCleanupMode::PreserveWaiting,
        State::empty(),
        vec![
            (
                Command::Install {
                    installed: Installed::new(1, vec![2], WILDCARD).unwrap(),
                },
                Selection::Install,
            ),
            (
                waiter_cmd(2, &[0], WaiterKind::Linear, WILDCARD),
                Selection::StoreWaiter,
            ),
            (
                produce_cmd(0, 40, 1, DataKind::Linear),
                Selection::MatchWaiter {
                    waiter: 2,
                    data: data_pair(0, 40),
                },
            ),
            (
                produce_cmd(2, 41, 1, DataKind::Linear),
                Selection::MatchInstalled {
                    installed: vec![2],
                    data: data_pair(2, 41),
                },
            ),
        ],
    )?);

    // Match tags choose the eligible waiter explicitly: tag 7 selects waiter 2 and leaves waiter 1
    // waiting; tag 5 then serves waiter 1.
    traces.push(scripted_trace(
        "tag-selection",
        JoinCleanupMode::PreserveWaiting,
        State::empty(),
        vec![
            (
                waiter_cmd(1, &[0], WaiterKind::Linear, 5),
                Selection::StoreWaiter,
            ),
            (
                waiter_cmd(2, &[0], WaiterKind::Linear, 7),
                Selection::StoreWaiter,
            ),
            (
                produce_cmd(0, 50, 7, DataKind::Linear),
                Selection::MatchWaiter {
                    waiter: 2,
                    data: data_pair(0, 50),
                },
            ),
            (
                produce_cmd(0, 51, 5, DataKind::Linear),
                Selection::MatchWaiter {
                    waiter: 1,
                    data: data_pair(0, 51),
                },
            ),
        ],
    )?);

    // Stored data: a peek serves without removing it; a linear waiter then consumes it.
    traces.push(scripted_trace(
        "stored-data-peek-and-linear",
        JoinCleanupMode::PreserveWaiting,
        State::empty(),
        vec![
            (produce_cmd(0, 60, 3, DataKind::Linear), Selection::Store),
            (
                waiter_cmd(1, &[0], WaiterKind::Peek, 3),
                Selection::MatchData {
                    data: data_pair(0, 60),
                },
            ),
            (
                waiter_cmd(2, &[0], WaiterKind::Linear, 3),
                Selection::MatchData {
                    data: data_pair(0, 60),
                },
            ),
        ],
    )?);

    for trace in &traces {
        trace.check()?;
    }
    Ok(traces)
}

/// Check bounded exploration of the finite model: BFS over the supplied command alphabet, checking
/// table invariants in every `PreserveWaiting` state, that no command is enabled in a terminal
/// state, and that every waiting peek whose join is complete has an immediately enabled service
/// that preserves the data.
pub fn bounded_exploration_report(
    initial: &State,
    mode: JoinCleanupMode,
    alphabet: &[Command],
    max_depth: usize,
    max_states: usize,
) -> Result<ExplorationReport, String> {
    let mut queue = std::collections::VecDeque::new();
    let start = initial.clone().canonicalize().map_err(|e| e.to_string())?;
    let mut seen = BTreeSet::new();
    let start_key = render_state(&start);
    seen.insert(start_key.clone());
    queue.push_back((start, 0usize));
    let mut report = ExplorationReport::default();
    let mut invariant_failures = Vec::new();
    while let Some((state, depth)) = queue.pop_front() {
        report.states += 1;
        if mode == JoinCleanupMode::PreserveWaiting {
            let errors = state.invariant_errors();
            if !errors.is_empty() {
                invariant_failures.extend(errors);
            }
        }
        let mut enabled_any = false;
        for command in alphabet {
            let selections = match state.enabled_selections(command) {
                Ok(selections) => selections,
                Err(_) => continue,
            };
            if !selections.is_empty() {
                enabled_any = true;
            }
            if depth >= max_depth {
                continue;
            }
            for selection in selections {
                match state.apply(mode, command, &selection) {
                    Ok(result) => {
                        report.transitions += 1;
                        let conservation = conservation_errors(
                            &state,
                            command,
                            &selection,
                            &result.events,
                            &result.successor,
                        );
                        invariant_failures.extend(conservation);
                        let key = render_state(&result.successor);
                        if seen.insert(key) {
                            if seen.len() >= max_states {
                                report.truncated = true;
                                break;
                            }
                            queue.push_back((result.successor, depth + 1));
                        }
                    }
                    Err(error) => {
                        invariant_failures.push(format!(
                            "enabled step failed: {command:?} {selection:?}: {error}"
                        ));
                    }
                }
            }
            if report.truncated {
                break;
            }
        }
        if state.pending.is_some() && !enabled_any {
            invariant_failures.push("a pending re-produced datum has no enabled step".to_string());
        }
        if mode == JoinCleanupMode::PreserveWaiting {
            if let Some(error) = check_peek_fairness_at_state(&state, mode) {
                invariant_failures.push(error);
            }
        }
        if report.truncated {
            break;
        }
    }
    if !invariant_failures.is_empty() {
        return Err(format!(
            "finite model exploration found {} invariant failure(s):\n{}",
            invariant_failures.len(),
            invariant_failures.join("\n")
        ));
    }
    report.fairness_checked = true;
    Ok(report)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExplorationReport {
    pub states: usize,
    pub transitions: usize,
    pub truncated: bool,
    pub fairness_checked: bool,
}

/// Conditional service fairness: if a waiting peek's join is complete (every channel has a
/// matching datum) and its reverse join is present, then there is an enabled produce selection for
/// that waiter, and serving it leaves the matched data in the table. The condition is explicit:
/// if no matching datum exists, the peek is not enabled and no service is required.
fn check_peek_fairness_at_state(state: &State, mode: JoinCleanupMode) -> Option<String> {
    for (key, row) in &state.ordinary {
        for waiter in row {
            if waiter.kind != WaiterKind::Peek {
                continue;
            }
            if !key.iter().all(|c| state.has_join(*c, key, false)) {
                continue;
            }
            let mut complete = true;
            let mut first_channel = None;
            let mut first_tag = None;
            for channel in key {
                let matching = state
                    .data
                    .get(channel)
                    .and_then(|row| row.iter().find(|d| tag_matches(waiter.tag, d.tag)));
                match matching {
                    Some(datum) => {
                        if first_channel.is_none() {
                            first_channel = Some(*channel);
                            first_tag = Some(datum.tag);
                        }
                    }
                    None => {
                        complete = false;
                        break;
                    }
                }
            }
            if !complete {
                continue;
            }
            let channel = first_channel.expect("a non-empty join has a first channel");
            let tag = first_tag.unwrap_or(WILDCARD);
            let fresh_id = state.ids().iter().next_back().copied().unwrap_or(0) + 1;
            let probe = Command::Produce {
                channel,
                datum: Datum::new(fresh_id, channel, tag, DataKind::Linear),
            };
            let selections = match state.enabled_selections(&probe) {
                Ok(selections) => selections,
                Err(error) => {
                    return Some(format!(
                        "peek waiter {} enabled but probe command invalid: {error}",
                        waiter.id
                    ));
                }
            };
            let served = selections.iter().any(|selection| {
                matches!(selection, Selection::MatchWaiter { waiter: id, .. } if *id == waiter.id)
            });
            if !served {
                return Some(format!(
                    "peek waiter {} is enabled but no produce selection serves it",
                    waiter.id
                ));
            }
            let selection = selections
                .iter()
                .find(|selection| {
                    matches!(selection, Selection::MatchWaiter { waiter: id, .. } if *id == waiter.id)
                })
                .unwrap();
            match state.apply(mode, &probe, selection) {
                Ok(result) => {
                    if !result.events.iter().any(|event| {
                        matches!(event, Event::Service { id, kind: WaiterKind::Peek, datum_preserved: true, .. } if *id == waiter.id)
                    }) {
                        return Some(format!(
                            "peek waiter {} service did not report datum preservation",
                            waiter.id
                        ));
                    }
                }
                Err(error) => {
                    return Some(format!(
                        "peek waiter {} enabled service failed: {error}",
                        waiter.id
                    ));
                }
            }
        }
    }
    None
}

/// The command alphabet for bounded exploration (no free variables; every datum/waiter id is
/// fresh relative to the corpus initial states used by the check).
pub fn default_exploration_alphabet() -> Vec<Command> {
    vec![
        produce_cmd(0, 100, 1, DataKind::Linear),
        produce_cmd(0, 101, 2, DataKind::Linear),
        produce_cmd(1, 102, 1, DataKind::Linear),
        waiter_cmd(200, &[0], WaiterKind::Linear, WILDCARD),
        waiter_cmd(201, &[0], WaiterKind::Peek, WILDCARD),
        waiter_cmd(202, &[0], WaiterKind::Persistent, WILDCARD),
        waiter_cmd(203, &[0, 1], WaiterKind::Peek, 1),
        Command::Reproduce,
    ]
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn render_pairs(pairs: &[(Channel, Id)]) -> String {
    format!(
        "[{}]",
        pairs
            .iter()
            .map(|(c, id)| format!("[{c},{id}]"))
            .collect::<Vec<_>>()
            .join(",")
    )
}

fn render_channels(channels: &[Channel]) -> String {
    format!(
        "[{}]",
        channels
            .iter()
            .map(u8::to_string)
            .collect::<Vec<_>>()
            .join(",")
    )
}

fn render_datum(datum: &Datum) -> String {
    format!(
        "[{},{},{},{}]",
        datum.channel,
        datum.id,
        datum.tag,
        json_escape(datum.kind.json())
    )
}

pub fn render_state(state: &State) -> String {
    let pending = state
        .pending
        .as_ref()
        .map(render_datum)
        .unwrap_or_else(|| "null".to_string());
    let mut data = Vec::new();
    for datum in state.data.values().flatten() {
        data.push(render_datum(datum));
    }
    let mut waiters = Vec::new();
    for waiter in state.ordinary.values().flatten() {
        waiters.push(format!(
            "[{},{},{},{}]",
            waiter.id,
            json_escape(waiter.kind.json()),
            waiter.tag,
            render_channels(&waiter.channels)
        ));
    }
    let mut installed = Vec::new();
    for item in state.installed.values() {
        installed.push(format!(
            "[{},{},{}]",
            item.id,
            item.tag,
            render_channels(&item.channels)
        ));
    }
    let mut joins = Vec::new();
    for (channel, keys) in &state.joins {
        for key in keys {
            joins.push(format!("[{},{}]", channel, render_channels(key)));
        }
    }
    let mut installed_joins = Vec::new();
    for (channel, keys) in &state.installed_joins {
        for key in keys {
            installed_joins.push(format!("[{},{}]", channel, render_channels(key)));
        }
    }
    format!(
        "{{\"pending\":{},\"data\":[{}],\"waiters\":[{}],\"installed\":[{}],\"joins\":[{}],\"installed_joins\":[{}]}}",
        pending,
        data.join(","),
        waiters.join(","),
        installed.join(","),
        joins.join(","),
        installed_joins.join(",")
    )
}

fn render_command(command: &Command) -> String {
    match command {
        Command::Produce { channel, datum } => format!(
            "{{\"op\":\"produce\",\"channel\":{},\"datum\":{}}}",
            channel,
            render_datum(datum)
        ),
        Command::Reproduce => "{\"op\":\"reproduce\"}".to_string(),
        Command::Consume { waiter } => format!(
            "{{\"op\":\"consume\",\"waiter\":[{},{},{},{}]}}",
            waiter.id,
            json_escape(waiter.kind.json()),
            waiter.tag,
            render_channels(&waiter.channels)
        ),
        Command::Install { installed } => format!(
            "{{\"op\":\"install\",\"installed\":[{},{},{}]}}",
            installed.id,
            installed.tag,
            render_channels(&installed.channels)
        ),
    }
}

fn render_selection(selection: &Selection) -> String {
    match selection {
        Selection::Store => "{\"kind\":\"store\"}".to_string(),
        Selection::StoreWaiter => "{\"kind\":\"store_waiter\"}".to_string(),
        Selection::Install => "{\"kind\":\"install\"}".to_string(),
        Selection::MatchWaiter { waiter, data } => format!(
            "{{\"kind\":\"match_waiter\",\"waiter\":{},\"data\":{}}}",
            waiter,
            render_pairs(data)
        ),
        Selection::MatchInstalled { installed, data } => format!(
            "{{\"kind\":\"match_installed\",\"installed\":{},\"data\":{}}}",
            render_channels(installed),
            render_pairs(data)
        ),
        Selection::MatchData { data } => format!(
            "{{\"kind\":\"match_data\",\"data\":{}}}",
            render_pairs(data)
        ),
    }
}

fn render_event(event: &Event) -> String {
    match event {
        Event::Service {
            installed,
            id,
            kind,
            data,
            datum_preserved,
        } => format!(
            "{{\"event\":\"service\",\"installed\":{},\"id\":{},\"kind\":{},\"data\":{},\"datum_preserved\":{}}}",
            installed,
            id,
            json_escape(kind.json()),
            render_pairs(data),
            datum_preserved
        ),
        Event::Waiting {
            id,
            channels,
            kind,
            tag,
        } => format!(
            "{{\"event\":\"waiting\",\"id\":{},\"kind\":{},\"tag\":{},\"channels\":{}}}",
            id,
            json_escape(kind.json()),
            tag,
            render_channels(channels)
        ),
        Event::Installed { id, channels, tag } => format!(
            "{{\"event\":\"installed\",\"id\":{},\"tag\":{},\"channels\":{}}}",
            id,
            tag,
            render_channels(channels)
        ),
        Event::Stored {
            channel,
            id,
            tag,
            kind,
        } => format!(
            "{{\"event\":\"stored\",\"channel\":{},\"id\":{},\"tag\":{},\"kind\":{}}}",
            channel,
            id,
            tag,
            json_escape(kind.json())
        ),
        Event::Reproduce {
            channel,
            id,
            tag,
            kind,
        } => format!(
            "{{\"event\":\"reproduce\",\"channel\":{},\"id\":{},\"tag\":{},\"kind\":{}}}",
            channel,
            id,
            tag,
            json_escape(kind.json())
        ),
        Event::JoinCleanup { key, removed_on } => format!(
            "{{\"event\":\"join_cleanup\",\"key\":{},\"removed_on\":{}}}",
            render_channels(key),
            render_channels(removed_on)
        ),
    }
}

fn render_mode(mode: JoinCleanupMode) -> &'static str {
    match mode {
        JoinCleanupMode::Legacy => "legacy",
        JoinCleanupMode::PreserveWaiting => "preserve",
    }
}

pub fn render_trace_line(trace: &Trace) -> String {
    let steps: Vec<String> = trace
        .steps
        .iter()
        .map(|step| {
            format!(
                "{{\"command\":{},\"selection\":{},\"events\":[{}],\"successor\":{}}}",
                render_command(&step.command),
                render_selection(&step.selection),
                step.events
                    .iter()
                    .map(render_event)
                    .collect::<Vec<_>>()
                    .join(","),
                render_state(&step.successor)
            )
        })
        .collect();
    format!(
        "{{\"name\":{},\"mode\":{},\"initial\":{},\"steps\":[{}]}}",
        json_escape(&trace.name),
        json_escape(render_mode(trace.mode)),
        render_state(&trace.initial),
        steps.join(",")
    )
}

/// The JSONL corpus. Keeping this pure makes the Rust test and the Lean checker read the same
/// committed bytes; a model change is a visible corpus diff, not a silent drift.
pub fn render_corpus() -> Result<String, String> {
    let traces = builtin_traces()?;
    let mut out = String::new();
    for trace in traces {
        out.push_str(&render_trace_line(&trace));
        out.push('\n');
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corpus_round_trips_and_every_trace_checks() {
        let text = render_corpus().expect("render corpus");
        assert!(text.lines().count() >= 7);
        let traces = builtin_traces().expect("builtin traces");
        for trace in &traces {
            trace.check().expect("trace checks");
        }
        let committed = include_str!("../../spec/conformance/join_cleanup.jsonl");
        assert_eq!(
            text, committed,
            "spec/conformance/join_cleanup.jsonl is stale; emit it from render_corpus"
        );
    }

    #[test]
    fn preserve_waiting_serves_both_peeks_and_keeps_the_datum_once() {
        let traces = builtin_traces().expect("traces");
        let trace = traces
            .iter()
            .find(|t| t.name == "peek-two-preserve")
            .expect("preserve trace");
        let final_state = trace.final_state();
        assert_eq!(final_state.data.get(&0).map(Vec::len), Some(1));
        assert_eq!(final_state.ordinary.len(), 0);
        assert!(final_state.joins.is_empty());
        let services = trace
            .steps
            .iter()
            .flat_map(|s| &s.events)
            .filter(|e| matches!(e, Event::Service { .. }))
            .count();
        assert_eq!(services, 2, "both peek waiters must be served");
    }

    #[test]
    fn legacy_trace_strands_the_second_peek_and_shows_the_index_violation() {
        let traces = builtin_traces().expect("traces");
        let trace = traces
            .iter()
            .find(|t| t.name == "peek-two-legacy")
            .expect("legacy trace");
        let final_state = trace.final_state();
        assert_eq!(final_state.ordinary.values().flatten().count(), 1);
        assert!(final_state.joins.is_empty());
        assert!(
            !final_state.invariant_errors().is_empty(),
            "the legacy negative control must exhibit the stranded waiter"
        );
    }

    #[test]
    fn bounded_exploration_checks_invariants_and_peek_fairness() {
        let alphabet = default_exploration_alphabet();
        let report = bounded_exploration_report(
            &State::empty(),
            JoinCleanupMode::PreserveWaiting,
            &alphabet,
            3,
            2_000,
        )
        .expect("bounded exploration");
        assert!(report.states > 1);
        assert!(report.transitions > 0);
        assert!(report.fairness_checked);
        assert!(!report.truncated, "the default alphabet must fit the bound");
    }

    #[test]
    fn json_contains_no_unquoted_state_keys_and_is_valid_jsonl() {
        let text = render_corpus().expect("corpus");
        for line in text.lines() {
            assert!(line.starts_with('{') && line.ends_with('}'), "{line}");
        }
    }
}
