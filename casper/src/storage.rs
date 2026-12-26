//! RNode key-value store layout (port of `storage/RNodeKeyValueStoreManager.scala`).

use std::path::{Path, PathBuf};

use rchain_shared::lmdb::LmdbDirStoreManager;
use rchain_shared::refined::ShardId;
use rchain_shared::store_manager::{Db, LmdbEnvConfig, GB, TB};

/// The file recording which shard owns a data directory, written on first boot and checked on every
/// later one. Because the primary membership keeps the data directory root while every additional
/// shard nests under `shard/…` (see [`shard_data_dir`]), reordering memberships would otherwise
/// silently re-point a shard at another shard's chain. See `node`'s `check_shard_data_dir`.
pub const SHARD_ID_MARKER: &str = "shard-id";

/// **The file recording the format of the store beside it** (W-N11-03), written on first boot by a
/// build that knows about it and checked on every later one.
///
/// The row: `rnode_db_mapping`'s own rule is that an upgraded node "leaves any existing rows on disk
/// and ignores them", and the only data-directory marker was the shard id — so an *older* binary, or
/// an image at a base pinned only by tag, running over a *newer* store was accepted silently, which is
/// the reverse of the advance the upgrade is supposed to be. A store this build opens is stamped with
/// [`STORE_FORMAT_VERSION`]; a store stamped with a **higher** one refuses to open. A lower one is an
/// advance and is accepted, which is the intended direction.
///
/// **What it cannot do, said rather than implied:** a store written by a build that predates this
/// marker carries none, so it is stamped with this build's version and read — an absent stamp is not
/// evidence of anything. Bump `STORE_FORMAT_VERSION` whenever the layout below changes; the number is
/// a promise about the rows, and nothing derives it.
pub const STORE_FORMAT_MARKER: &str = "store-format";

/// The store format this build writes. See [`STORE_FORMAT_MARKER`].
// Version 2 adds the recovery-pending key: a v1 binary would ignore it and
// could enter Running over an interrupted publication. Downgrade must refuse.
// Version 3 adds the block-disposition ledger: a v2 binary would ignore the
// rows and could leave a stored body with no disposition for ever (U19).
// Version 4 moves that ledger into the block-storage environment so the row
// and its body are one transaction (C350). A v3 binary would look for the
// ledger in `dagstorage`, find nothing, and treat every in-flight body as
// unowned — the same orphan one directory over — so downgrade must refuse.
// C355 copies the v3 ledger, including fault history, before the body re-scan.
// The re-scan then adopts only bodies that still have no disposition.
// Version 5 adds the divergence halt (F-U26-02, #658). A v4 binary would ignore the record and
// could resume proposing on a divergent view, which is the state the halt exists to prevent — so
// downgrade must refuse.
pub const STORE_FORMAT_VERSION: u32 = 5;

/// **The store-format decision, typed.** The marker on disk and this build's version determine one
/// of five outcomes. `RefuseNewer` and `RefuseUnreadable` are the only refusals; `Stamp`, `Accept`
/// and `Advance` open the store (the first two are written back only when the stamp is missing or
/// older). This is the `StoreSafe` phase space's input type, and the Rust trace records it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreFormatDecision {
    /// No marker: this build stamps its own version.
    Stamp { from: Option<u32> },
    /// The marker equals this build's version; the store is opened unchanged.
    Accept,
    /// The marker is older; the store is opened and re-stamped.
    Advance { from: u32 },
    /// The marker is newer than this build can read: a downgrade must refuse.
    RefuseNewer { on_disk: u32 },
    /// The marker is not a number this build can read: refuse rather than guess.
    RefuseUnreadable { marker: String },
}

impl StoreFormatDecision {
    /// The stable name the trace and the evaluator share.
    pub fn as_str(&self) -> &'static str {
        match self {
            StoreFormatDecision::Stamp { .. } => "stamp",
            StoreFormatDecision::Accept => "accept",
            StoreFormatDecision::Advance { .. } => "advance",
            StoreFormatDecision::RefuseNewer { .. } => "refuse_newer",
            StoreFormatDecision::RefuseUnreadable { .. } => "refuse_unreadable",
        }
    }

    /// The format the marker named, when it named one.
    pub fn on_disk(&self) -> Option<u32> {
        match self {
            StoreFormatDecision::Stamp { from } => *from,
            StoreFormatDecision::Accept => Some(STORE_FORMAT_VERSION),
            StoreFormatDecision::Advance { from } => Some(*from),
            StoreFormatDecision::RefuseNewer { on_disk } => Some(*on_disk),
            StoreFormatDecision::RefuseUnreadable { .. } => None,
        }
    }

    pub fn refused(&self) -> bool {
        matches!(
            self,
            StoreFormatDecision::RefuseNewer { .. } | StoreFormatDecision::RefuseUnreadable { .. }
        )
    }

    /// Whether the marker must be (re)written: absent or older.
    pub fn needs_stamp(&self) -> bool {
        matches!(
            self,
            StoreFormatDecision::Stamp { .. } | StoreFormatDecision::Advance { .. }
        )
    }
}

/// The pure decision. `present` is the marker's contents (trimmed by this function); `build` is
/// [`STORE_FORMAT_VERSION`]. Every input maps to exactly one [`StoreFormatDecision`].
pub fn decide_store_format(present: Option<&str>, build: u32) -> StoreFormatDecision {
    let Some(marker) = present else {
        return StoreFormatDecision::Stamp { from: None };
    };
    let Ok(on_disk) = marker.trim().parse::<u32>() else {
        return StoreFormatDecision::RefuseUnreadable {
            marker: marker.to_string(),
        };
    };
    if on_disk > build {
        StoreFormatDecision::RefuseNewer { on_disk }
    } else if on_disk == build {
        StoreFormatDecision::Accept
    } else {
        StoreFormatDecision::Advance { from: on_disk }
    }
}

#[cfg(test)]
mod store_format_tests {
    use super::*;

    #[test]
    fn an_absent_marker_is_a_stamp() {
        assert_eq!(
            decide_store_format(None, 5),
            StoreFormatDecision::Stamp { from: None }
        );
    }

    #[test]
    fn the_builds_own_format_is_accepted() {
        assert_eq!(
            decide_store_format(Some("5"), 5),
            StoreFormatDecision::Accept
        );
    }

    #[test]
    fn an_older_format_is_an_advance() {
        assert_eq!(
            decide_store_format(Some("4\n"), 5),
            StoreFormatDecision::Advance { from: 4 }
        );
    }

    #[test]
    fn a_newer_format_is_refused() {
        assert_eq!(
            decide_store_format(Some("6"), 5),
            StoreFormatDecision::RefuseNewer { on_disk: 6 }
        );
        assert!(decide_store_format(Some("6"), 5).refused());
    }

    #[test]
    fn an_unreadable_marker_is_refused() {
        assert_eq!(
            decide_store_format(Some("four"), 5),
            StoreFormatDecision::RefuseUnreadable {
                marker: "four".to_string()
            }
        );
    }
}

/// **Where a shard records the blocks it still owes an outcome** (U19, `block_disposition`). Holds
/// only `Pending`/`Faulted` rows — accepted and refused blocks are the DAG metadata — so it is
/// bounded by in-flight work, not by chain height. Shares the body's environment so ingestion
/// commits the body and its first disposition together.
pub const BLOCK_DISPOSITION_DB: &str = "block-disposition";

/// Historical source of the v3 ledger, retained during migration. Its alias opens the physical name
/// through the same manager as every other dagstorage DB (never a second LMDB environment handle).
pub const LEGACY_BLOCK_DISPOSITION_DB: &str = "legacy-block-disposition-v3";

/// The gateway's durable coordinator-record database ([`crate::gateway::ledger`]). Node-local: it
/// is deliberately **not** part of a shard's content-addressed state, because a coordinator's votes
/// and decision belong to one node and must not enter another shard's state hash.
pub const GATEWAY_TXN_DB: &str = "gateway-txn";

/// The asynchronous foreign-outbox delivery ledger (#688 A6/D6). Node-local, like the gateway
/// ledger: consensus holds only the immutable intent, and attempts, terminal results and refusals
/// belong to one node. Keeping them out of a shard's content-addressed state is what makes a foreign
/// outcome unable to reverse native finality.
pub const OUTBOX_DB: &str = "outbox";

/// Node-local control records: reset progress (F-U5-01, C274), health/audit markers and
/// disposition-copy completion (C355). On restart the reset record repairs an interrupted rewind
/// and resumes catch-up at its anchor. Separate literal keys distinguish the records; they are
/// not block hashes or consensus state.
pub const RESET_MARKER_DB: &str = "reset-marker";

/// **The durable home of the H-1 equivocation evidence** (C301's D2): the header of a block this
/// node refused, keyed by the validator that equivocated. Node-local evidence, not consensus state
/// — it is what lets a proposer attach a proof after a restart, not a value any block commits to.
pub const EQUIVOCATION_EVIDENCE_DB: &str = "equivocation-evidence";

/// The data directory of the shard at `index` in the node's membership list.
///
/// The primary membership (index 0) keeps `root` itself, so every existing single-shard deployment
/// finds its data exactly where it left it; additional memberships nest under `shard/` with one path
/// segment per shard-id segment. [`ShardId::segments`] is reused for the path so the layout cannot
/// collide the way a `/`-to-`_` slug would.
pub fn shard_data_dir(root: &Path, index: usize, shard_id: &ShardId) -> PathBuf {
    if index == 0 {
        return root.to_path_buf();
    }
    shard_id
        .segments()
        .into_iter()
        .fold(root.join("shard"), |path, segment| path.join(segment))
}

/// The RNode DB → LMDB environment mapping (port of `rnodeDbMapping`).
///
/// Keys with the same environment name share one LMDB file.
pub fn rnode_db_mapping() -> Vec<(Db, LmdbEnvConfig)> {
    vec![
        // Block storage
        (
            Db::new("blocks"),
            LmdbEnvConfig::new("blockstorage", 1 * TB),
        ),
        // Block metadata storage
        (
            Db::new("block-metadata"),
            LmdbEnvConfig::new("dagstorage", 100 * GB),
        ),
        // `fringe-data` retired with the store itself (Law 66/68; C250's residue, C270): the claim
        // it keyed is per-block metadata now, so there is no DB to open. An upgraded node leaves any
        // existing rows on disk and ignores them.
        (
            Db::new("finalized-store"),
            LmdbEnvConfig::new("dagstorage", 100 * GB),
        ),
        // **The checkpoint certificates this node accepted** (sync/verification separation): the
        // digest-keyed records, the served head, and the history floor the backfill advances. Small
        // rows, the same DAG environment.
        (
            Db::new("checkpoint-certificates"),
            LmdbEnvConfig::new("dagstorage", 100 * GB),
        ),
        (
            Db::new("checkpoint-head"),
            LmdbEnvConfig::new("dagstorage", 100 * GB),
        ),
        (
            Db::new("checkpoint-history"),
            LmdbEnvConfig::new("dagstorage", 100 * GB),
        ),
        (
            Db::new("checkpoint-anchors"),
            LmdbEnvConfig::new("dagstorage", 100 * GB),
        ),
        // **When this node first saw each piece of unfinalised work** (#583). A local, non-consensus
        // row per work block (hash → first-seen tip height), pruned below finality, so the small DAG
        // environment is its natural home.
        (
            Db::new("work-seen-store"),
            LmdbEnvConfig::new("dagstorage", 100 * GB),
        ),
        // **The archive's durable history meter** (Laws 110/111): one account per paying peer. Small
        // rows, the same DAG environment; absent on a node that does not archive.
        (
            Db::new("history-meter"),
            LmdbEnvConfig::new("dagstorage", 100 * GB),
        ),
        // **The accepted audit claims, their chains and their answers** (Law 112). One store, so
        // the claim, its signer's head, the spent nonce and the answer commit in one transaction:
        // `attestation:<digest>`, `head:<signer>`, `nonce:<signer>:<nonce>`,
        // `response:<signer>:<nonce>`.
        (
            Db::new("audit-claims"),
            LmdbEnvConfig::new("dagstorage", 100 * GB),
        ),
        (
            Db::new("audit-conflicts"),
            LmdbEnvConfig::new("dagstorage", 100 * GB),
        ),
        // Deploys from blocks
        (
            Db::new("deploy-index"),
            LmdbEnvConfig::new("dagstorage", 100 * GB),
        ),
        // Deployer key (hashed) → a block it signed in (`GET /api/v1/deployer`)
        (
            Db::new("deployer-index"),
            LmdbEnvConfig::new("dagstorage", 100 * GB),
        ),
        // Rejected deploy id → the block whose rejected_deploys ledger names it (issue #803)
        (
            Db::new("rejected-deploy-index"),
            LmdbEnvConfig::new("dagstorage", 100 * GB),
        ),
        // The node's own record of a reset it performed (one literal key, usually absent)
        (
            Db::new(RESET_MARKER_DB),
            LmdbEnvConfig::new("dagstorage", 100 * GB),
        ),
        // Equivocating block headers this node refused (C301's D2) — durable, so a restart does not
        // destroy the only copy of the offence. DAG-local; shares the DAG's environment.
        (
            Db::new(EQUIVOCATION_EVIDENCE_DB),
            LmdbEnvConfig::new("dagstorage", 100 * GB),
        ),
        // Blocks this shard has stored and still owes an outcome (U19). One row per unsettled body.
        // **The body's environment, not the DAG's** (C350): the row is written in the same LMDB
        // transaction as the body, and a transaction cannot span environments — so co-locating them is
        // what makes "the body is stored and owed, or neither" structural rather than a promise.
        (
            Db::new(BLOCK_DISPOSITION_DB),
            LmdbEnvConfig::new("blockstorage", 1 * TB),
        ),
        (
            Db {
                id: LEGACY_BLOCK_DISPOSITION_DB.to_string(),
                name_override: Some(BLOCK_DISPOSITION_DB.to_string()),
            },
            LmdbEnvConfig::new("dagstorage", 100 * GB),
        ),
        // Runtime mergeable store (cache of mergeable channels for block-merge)
        (
            Db::new("mergeable-channel-cache"),
            LmdbEnvConfig::new("dagstorage", 100 * GB),
        ),
        // Runtime native-changes store (cache of each block's native system-contract writes, so a
        // multi-parent merge can re-apply them instead of reverting them; issue #74)
        (
            Db::new("native-changes-cache"),
            LmdbEnvConfig::new("dagstorage", 100 * GB),
        ),
        // Deploys waiting to be added
        (
            Db::new("deploy-pool"),
            LmdbEnvConfig::new("deploypoolstorage", 1 * GB),
        ),
        // Reporting (trace) cache
        (
            Db::new("reporting-cache"),
            LmdbEnvConfig::new("reporting", 10 * TB),
        ),
        // On-chain RSpace (Rholang state); history and roots share one environment.
        (
            Db::new("rspace-history"),
            LmdbEnvConfig::new("rspace/history", 1 * TB),
        ),
        (
            Db::new("rspace-roots"),
            LmdbEnvConfig::new("rspace/history", 1 * TB),
        ),
        (
            Db::new("rspace-cold"),
            LmdbEnvConfig::new("rspace/cold", 1 * TB),
        ),
        // Transaction store
        (
            Db::new("transaction"),
            LmdbEnvConfig::new("transaction", 1 * GB),
        ),
        // Evaluator RSpace (Rholang state)
        (
            Db::new("eval-history"),
            LmdbEnvConfig::new("eval/history", 1 * TB),
        ),
        (
            Db::new("eval-roots"),
            LmdbEnvConfig::new("eval/history", 1 * TB),
        ),
        (
            Db::new("eval-cold"),
            LmdbEnvConfig::new("eval/cold", 1 * TB),
        ),
        // The gateway's durable coordinator records (node-local, never consensus state). Its own
        // environment, so opening it over the primary shard's manager writes one extra directory
        // (`<data-dir>/gateway/`) rather than sharing a shard's.
        (
            Db::new(GATEWAY_TXN_DB),
            LmdbEnvConfig::new("gateway", 1 * GB),
        ),
        // The outbox worker's delivery records (node-local, never consensus state). Its own
        // environment, like the gateway's, so one shard's records are one directory.
        (Db::new(OUTBOX_DB), LmdbEnvConfig::new("outbox", 1 * GB)),
    ]
}

/// Open the RNode LMDB store manager over `dir_path` (port of `RNodeKeyValueStoreManager.apply`).
///
/// Databases are distributed across LMDB environments (files) per [`rnode_db_mapping`]; the
/// environments are opened lazily on first access.
pub fn rnode_key_value_store_manager(dir_path: &Path) -> LmdbDirStoreManager {
    LmdbDirStoreManager::new(dir_path, rnode_db_mapping())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rchain_shared::store_manager::KeyValueStoreManager;

    /// The primary membership keeps the data-directory root (so existing deployments are
    /// unchanged); each additional shard nests by shard-id segment.
    #[test]
    fn shard_data_dirs_are_the_root_for_the_primary_and_nested_afterwards() {
        let root = Path::new("/var/lib/rnode");
        let primary = ShardId::try_from("/root".to_string()).unwrap();
        let child = ShardId::try_from("/root/child".to_string()).unwrap();
        let grandchild = ShardId::try_from("/root/child/leaf".to_string()).unwrap();

        assert_eq!(shard_data_dir(root, 0, &primary), PathBuf::from(root));
        assert_eq!(
            shard_data_dir(root, 1, &child),
            Path::new("/var/lib/rnode/shard/root/child")
        );
        assert_eq!(
            shard_data_dir(root, 2, &grandchild),
            Path::new("/var/lib/rnode/shard/root/child/leaf")
        );
        // Distinct shard ids never share a directory — even one whose segments could collide under a
        // naive `/`-to-`_` slug.
        assert_ne!(
            shard_data_dir(root, 1, &ShardId::try_from("/a/b".to_string()).unwrap()),
            shard_data_dir(root, 1, &ShardId::try_from("/a_b".to_string()).unwrap())
        );
    }

    /// **The deploy pool is bounded in bytes, not in slots times a wire size** (W-N12-05).
    ///
    /// The row's arithmetic: the pool's bound is `MAX_POOLED_DEPLOYS` deploys and a deploy may be 16 MiB
    /// on the wire, so a count bound is not a byte bound — a caller filling the pool would decide how much
    /// disk the node spends. What bounds it is the environment's own map size, and the test above checks
    /// ids and shared environments and would not notice that map growing by three orders of magnitude.
    ///
    /// Falsified by deriving the cap from the slots (the row's own number, 160 GB, is the arithmetic of a
    /// slot-derived bound) or by dropping it to something the pool cannot hold: the assertion is exact.
    #[test]
    fn the_deploy_pool_is_bounded_in_bytes_not_in_slots() {
        let pool = rnode_db_mapping()
            .iter()
            .find(|(_, cfg)| cfg.name == "deploypoolstorage")
            .map(|(_, cfg)| cfg.max_env_size)
            .expect("the deploy pool has an environment of its own");
        assert_eq!(
            pool,
            1 * GB,
            "the deploy pool is a 1 GB LMDB map — its bound is bytes"
        );
        // The row's slot-derived number: MAX_POOLED_DEPLOYS (10 000) x a 16 MiB wire term, which is
        // ~160 GB. A cap at or above this would be a bound on entries wearing a byte cap's name.
        assert!(
            pool < 10_000 * 16 * 1024 * 1024,
            "the cap must be far below the slot arithmetic the row names, or the pool is bounded by \
             its entry count after all: {pool} bytes"
        );
    }

    #[test]
    fn mapping_has_expected_databases() {
        let mapping = rnode_db_mapping();
        let ids: Vec<&str> = mapping.iter().map(|(db, _)| db.id.as_str()).collect();
        assert!(ids.contains(&"blocks"));
        assert!(ids.contains(&"rspace-history"));
        assert!(ids.contains(&"mergeable-channel-cache"));
        assert!(ids.contains(&"deployer-index"));
        assert!(ids.contains(&"rejected-deploy-index"));
        // The gateway's coordinator ledger is node-local and in its own environment, so opening it
        // writes one extra directory rather than sharing a shard's.
        assert!(ids.contains(&GATEWAY_TXN_DB));
        // The reset marker shares the DAG's environment (F-U5-01, C274): it is a fact about this
        // shard's chain, and one literal key does not warrant a file of its own.
        assert!(ids.contains(&RESET_MARKER_DB));
        assert!(ids.contains(&EQUIVOCATION_EVIDENCE_DB));
        assert!(ids.contains(&BLOCK_DISPOSITION_DB));
        // **The disposition ledger shares the bodies' environment** (C350): the body and its row are
        // one transaction, and an LMDB transaction cannot span environments. A mapping that moves
        // either one is the crash window coming back, so it is a test rather than a comment.
        let env_of = |id: &str| {
            mapping
                .iter()
                .find(|(db, _)| db.id == id)
                .map(|(_, c)| c.name.clone())
        };
        assert_eq!(env_of(BLOCK_DISPOSITION_DB), env_of("blocks"));
        assert_eq!(
            env_of(LEGACY_BLOCK_DISPOSITION_DB).as_deref(),
            Some("dagstorage")
        );
        let legacy = mapping
            .iter()
            .find(|(db, _)| db.id == LEGACY_BLOCK_DISPOSITION_DB)
            .expect("the historical ledger remains addressable");
        assert_eq!(
            legacy.0.name_override.as_deref(),
            Some(BLOCK_DISPOSITION_DB)
        );

        let marker = mapping
            .iter()
            .find(|(db, _)| db.id == RESET_MARKER_DB)
            .map(|(_, c)| c.name.clone());
        assert_eq!(marker.as_deref(), Some("dagstorage"));
        let gateway = mapping
            .iter()
            .find(|(db, _)| db.id == GATEWAY_TXN_DB)
            .map(|(_, c)| c.name.clone());
        assert_eq!(gateway.as_deref(), Some("gateway"));
        // History and roots share an environment name.
        let history = mapping
            .iter()
            .find(|(db, _)| db.id == "rspace-history")
            .map(|(_, c)| c.name.clone());
        let roots = mapping
            .iter()
            .find(|(db, _)| db.id == "rspace-roots")
            .map(|(_, c)| c.name.clone());
        assert_eq!(history, roots);
    }

    #[tokio::test]
    async fn store_manager_round_trips() {
        let dir = std::env::temp_dir().join(format!(
            "rchain-rnode-kvm-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let manager = rnode_key_value_store_manager(&dir);
        let store = manager.store("deploy-pool").await.unwrap();
        {
            let mut kv = store.lock().await;
            kv.put(vec![(b"k".to_vec(), b"v".to_vec())]).unwrap();
        }
        {
            let kv = store.lock().await;
            assert_eq!(kv.get(&[b"k".to_vec()]).unwrap(), vec![Some(b"v".to_vec())]);
        }
        manager.shutdown().await;
        drop(manager);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
