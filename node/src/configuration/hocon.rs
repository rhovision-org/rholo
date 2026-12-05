//! HOCON → config conversion (port of the pureconfig readers in `Configuration.scala`).
//!
//! The `hocon` crate parses HOCON text into a `Hocon` tree (including `${...}` substitution), but
//! keeps sizes/durations as strings, so those are parsed here — mirroring the Scala custom
//! `myIntReader` (size-in-bytes `Long`) and the duration/`PeerNode` readers.

use std::path::PathBuf;
use std::time::Duration;

use hocon::Hocon;
use rchain_casper::{
    CasperConf, GenesisBlockData, SelfReplayInjection, ShardMemberships, ShardSpec,
};
use rchain_comm::peer_node::PeerNode;
use rchain_comm::transport::tls_conf::TlsConf;

use super::model::{
    ApiServer, DevConf, Metrics, NodeConf, PeersDiscovery, ProtocolClient, ProtocolServer,
    ResourceGuardConf, Storage,
};

/// Parse a size-in-bytes string (`256K`, `16M`, `256M`) into a byte count (port of
/// typesafe-config `getBytes`). Accepts bare integers and `K`/`M`/`G`/`T`/`P` units (binary,
/// powers of 1024) with optional `B`/`i` suffixes.
pub fn parse_size(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(n) = s.parse::<i64>() {
        return Some(n);
    }
    let mut split = 0;
    for (i, c) in s.char_indices() {
        if c.is_ascii_digit() || c == '.' || c == '-' || c == '+' || c == 'e' || c == 'E' {
            split = i + c.len_utf8();
        } else {
            break;
        }
    }
    let (num_s, unit) = s.split_at(split);
    let n: f64 = num_s.trim().parse().ok()?;
    let unit = unit.trim();
    let mult: f64 = match unit {
        "" | "B" | "b" => 1.0,
        "k" | "K" | "KiB" | "Ki" => 1024.0,
        "kB" => 1000.0,
        "m" | "M" | "MiB" | "Mi" => 1024.0_f64.powi(2),
        "MB" => 1000.0_f64.powi(2),
        "g" | "G" | "GiB" | "Gi" => 1024.0_f64.powi(3),
        "GB" => 1000.0_f64.powi(3),
        "t" | "T" | "TiB" | "Ti" => 1024.0_f64.powi(4),
        "TB" => 1000.0_f64.powi(4),
        "p" | "P" | "PiB" | "Pi" => 1024.0_f64.powi(5),
        "PB" => 1000.0_f64.powi(5),
        _ => return None,
    };
    Some((n * mult) as i64)
}

/// Parse a duration string (`20 seconds`, `5 minutes`, `111111seconds`) into a `Duration` (port of
/// `scala.concurrent.duration.Duration`).
pub fn parse_duration(s: &str) -> Option<Duration> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let mut split = 0;
    for (i, c) in s.char_indices() {
        if c.is_ascii_digit() || c == '.' || c == '-' || c == '+' || c == 'e' || c == 'E' {
            split = i + c.len_utf8();
        } else {
            break;
        }
    }
    let (num_s, unit) = s.split_at(split);
    let n: f64 = num_s.trim().parse().ok()?;
    let unit = unit.trim().to_lowercase();
    let nanos: f64 = match unit.as_str() {
        "ns" | "nano" | "nanos" | "nanosecond" | "nanoseconds" => 1.0,
        "us" | "µs" | "micro" | "micros" | "microsecond" | "microseconds" => 1_000.0,
        "ms" | "milli" | "millis" | "millisecond" | "milliseconds" => 1_000_000.0,
        "s" | "sec" | "secs" | "second" | "seconds" => 1_000_000_000.0,
        "m" | "min" | "mins" | "minute" | "minutes" => 60_000_000_000.0,
        "h" | "hour" | "hours" => 3_600_000_000_000.0,
        "d" | "day" | "days" => 86_400_000_000_000.0,
        _ => return None,
    };
    Some(Duration::from_nanos((n * nanos) as u64))
}

// --- primitive getters -------------------------------------------------------

fn err<T>(expected: &str, got: &Hocon) -> Result<T, String> {
    Err(format!("expected {expected}, got {got:?}"))
}

fn get<'a>(h: &'a Hocon, key: &str) -> Result<&'a Hocon, String> {
    match h {
        Hocon::Hash(map) => map
            .get(key)
            .ok_or_else(|| format!("missing config key `{key}`")),
        _ => err("object", h),
    }
}

fn get_opt<'a>(h: &'a Hocon, key: &str) -> Option<&'a Hocon> {
    match h {
        Hocon::Hash(map) => map.get(key),
        _ => None,
    }
}

fn to_string(h: &Hocon) -> Result<String, String> {
    match h {
        Hocon::String(s) => Ok(s.clone()),
        _ => err("string", h),
    }
}

fn to_bool(h: &Hocon) -> Result<bool, String> {
    match h {
        Hocon::Boolean(b) => Ok(*b),
        _ => err("boolean", h),
    }
}

fn to_i32(h: &Hocon) -> Result<i32, String> {
    match h {
        Hocon::Integer(n) => i32::try_from(*n).map_err(|_| format!("integer out of range: {n}")),
        _ => err("integer", h),
    }
}

/// `Long` reader — accepts a plain number or a size-in-bytes string (Scala `myIntReader`).
fn to_i64(h: &Hocon) -> Result<i64, String> {
    match h {
        Hocon::Integer(n) => Ok(*n),
        Hocon::Real(x) => Ok(*x as i64),
        Hocon::String(s) => parse_size(s).ok_or_else(|| format!("invalid size value `{s}`")),
        _ => err("integer or size string", h),
    }
}

fn to_f64(h: &Hocon) -> Result<f64, String> {
    match h {
        Hocon::Real(x) => Ok(*x),
        Hocon::Integer(n) => Ok(*n as f64),
        _ => err("number", h),
    }
}

fn to_duration(h: &Hocon) -> Result<Duration, String> {
    match h {
        Hocon::Integer(nanos) => {
            let nanos = u64::try_from(*nanos).map_err(|_| format!("negative duration: {nanos}"))?;
            Ok(Duration::from_nanos(nanos))
        }
        Hocon::String(s) => parse_duration(s).ok_or_else(|| format!("invalid duration `{s}`")),
        _ => err("duration", h),
    }
}

fn to_path(h: &Hocon) -> Result<PathBuf, String> {
    to_string(h).map(PathBuf::from)
}

fn to_peer_node(h: &Hocon) -> Result<PeerNode, String> {
    let s = to_string(h)?;
    PeerNode::from_address(&s).map_err(|e| format!("invalid peer node address `{s}`: {e:?}"))
}

/// **An ordered seed list, with the single-seed form preserved.** The defaults file carries one
/// `rnode://` string; an operator who wants failover writes an array. An empty array is refused
/// because a list with no seed is not a different configuration, it is an unjoinable one.
fn to_peer_nodes(h: &Hocon) -> Result<Vec<PeerNode>, String> {
    match h {
        Hocon::String(_) => Ok(vec![to_peer_node(h)?]),
        Hocon::Array(items) => {
            if items.is_empty() {
                return Err(
                    "invalid peer node list `[]`: at least one seed is required".to_string()
                );
            }
            items.iter().map(to_peer_node).collect()
        }
        _ => err("peer node address or array of addresses", h),
    }
}

fn to_string_list(h: &Hocon) -> Result<Vec<String>, String> {
    match h {
        Hocon::Array(items) => items.iter().map(to_string).collect(),
        Hocon::String(s) => Ok(s.split(' ').map(|p| p.to_string()).collect()),
        _ => err("array or space-separated string", h),
    }
}

fn to_optional_string(h: &Hocon, key: &str) -> Result<Option<String>, String> {
    get_opt(h, key).map(to_string).transpose()
}

fn to_optional_path(h: &Hocon, key: &str) -> Result<Option<PathBuf>, String> {
    get_opt(h, key).map(to_path).transpose()
}

// --- struct converters -------------------------------------------------------

fn protocol_server_from_hocon(h: &Hocon) -> Result<ProtocolServer, String> {
    Ok(ProtocolServer {
        network_id: to_string(get(h, "network-id")?)?,
        host: to_optional_string(h, "host")?,
        use_random_ports: to_bool(get(h, "use-random-ports")?)?,
        dynamic_ip: to_bool(get(h, "dynamic-ip")?)?,
        no_upnp: to_bool(get(h, "no-upnp")?)?,
        port: to_i32(get(h, "port")?)?,
        grpc_max_recv_message_size: to_i64(get(h, "grpc-max-recv-message-size")?)?,
        grpc_max_recv_stream_message_size: to_i64(get(h, "grpc-max-recv-stream-message-size")?)?,
        max_message_consumers: to_i32(get(h, "max-message-consumers")?)?,
        disable_state_exporter: to_bool(get(h, "disable-state-exporter")?)?,
    })
}

fn protocol_client_from_hocon(h: &Hocon) -> Result<ProtocolClient, String> {
    Ok(ProtocolClient {
        network_id: to_string(get(h, "network-id")?)?,
        bootstrap: to_peer_nodes(get(h, "bootstrap")?)?,
        disable_lfs: to_bool(get(h, "disable-lfs")?)?,
        batch_max_connections: to_i32(get(h, "batch-max-connections")?)?,
        network_timeout: to_duration(get(h, "network-timeout")?)?,
        grpc_max_recv_message_size: to_i64(get(h, "grpc-max-recv-message-size")?)?,
        grpc_stream_chunk_size: to_i64(get(h, "grpc-stream-chunk-size")?)?,
    })
}

fn peers_discovery_from_hocon(h: &Hocon) -> Result<PeersDiscovery, String> {
    Ok(PeersDiscovery {
        port: to_i32(get(h, "port")?)?,
        lookup_interval: to_duration(get(h, "lookup-interval")?)?,
        cleanup_interval: to_duration(get(h, "cleanup-interval")?)?,
        heartbeat_batch_size: to_i32(get(h, "heartbeat-batch-size")?)?,
        init_wait_loop_interval: to_duration(get(h, "init-wait-loop-interval")?)?,
    })
}

fn api_server_from_hocon(h: &Hocon) -> Result<ApiServer, String> {
    Ok(ApiServer {
        host: to_string(get(h, "host")?)?,
        port_grpc_external: to_i32(get(h, "port-grpc-external")?)?,
        port_grpc_internal: to_i32(get(h, "port-grpc-internal")?)?,
        grpc_max_recv_message_size: to_i64(get(h, "grpc-max-recv-message-size")?)?,
        port_http: to_i32(get(h, "port-http")?)?,
        port_admin_http: to_i32(get(h, "port-admin-http")?)?,
        max_blocks_limit: to_i32(get(h, "max-blocks-limit")?)?,
        enable_reporting: to_bool(get(h, "enable-reporting")?)?,
        publish_node_list: to_bool(get(h, "publish-node-list")?)?,
        node_list_probe_interval: to_duration(get(h, "node-list-probe-interval")?)?,
        node_list_probe_timeout: to_duration(get(h, "node-list-probe-timeout")?)?,
        node_list_max_entries: usize::try_from(to_i64(get(h, "node-list-max-entries")?)?).map_err(
            |_| "api-server.node-list-max-entries must be a non-negative integer".to_string(),
        )?,
        enable_txn_api: to_bool(get(h, "enable-txn-api")?)?,
        enable_devnet_cors: to_bool(get(h, "enable-devnet-cors")?)?,
        enable_devnet_admin_public: to_bool(get(h, "enable-devnet-admin-public")?)?,
        keep_alive_time: to_duration(get(h, "keep-alive-time")?)?,
        keep_alive_timeout: to_duration(get(h, "keep-alive-timeout")?)?,
        permit_keep_alive_time: to_duration(get(h, "permit-keep-alive-time")?)?,
        max_connection_idle: to_duration(get(h, "max-connection-idle")?)?,
        max_connection_age: to_duration(get(h, "max-connection-age")?)?,
        max_connection_age_grace: to_duration(get(h, "max-connection-age-grace")?)?,
        // Absent (or empty) means no OCapN listener — see `ApiServer::ocapn_listen`.
        // **The history tier** (sync/verification separation): an archive is a service
        // commitment, so it is opt-in.
        archive: match get_opt(h, "archive") {
            Some(v) => to_bool(v)?,
            None => false,
        },
        history_retention: match get_opt(h, "history-retention") {
            Some(v) => to_i64(v)?,
            None => 0,
        },
        archive_peers: to_optional_string(h, "archive-peers")?
            .map(|s| {
                s.split(',')
                    .map(|p| p.trim().to_string())
                    .filter(|p| !p.is_empty())
                    .collect()
            })
            .unwrap_or_default(),
        archive_credit_policy: to_optional_string(h, "archive-credit-policy")?
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "receipt".to_string()),
        archive_settlement_key: to_optional_string(h, "archive-settlement-key")?
            .filter(|s| !s.is_empty()),
        archive_allow: to_optional_string(h, "archive-allow")?
            .map(|s| {
                s.split(',')
                    .map(|p| p.trim().to_string())
                    .filter(|p| !p.is_empty())
                    .collect()
            })
            .unwrap_or_default(),
        archive_period_seconds: match get_opt(h, "archive-period-seconds") {
            Some(v) => u64::try_from(to_i64(v)?).map_err(|_| {
                "api-server.archive-period-seconds must be a non-negative integer".to_string()
            })?,
            None => 3_600,
        },
        archive_rate_bytes_per_sec: match get_opt(h, "archive-rate-bytes-per-sec") {
            Some(v) => u64::try_from(to_i64(v)?).map_err(|_| {
                "api-server.archive-rate-bytes-per-sec must be a non-negative integer".to_string()
            })?,
            None => 1 << 20,
        },
        archive_max_bytes_per_period: match get_opt(h, "archive-max-bytes-per-period") {
            Some(v) => u64::try_from(to_i64(v)?).map_err(|_| {
                "api-server.archive-max-bytes-per-period must be a non-negative integer".to_string()
            })?,
            None => 1 << 30,
        },
        archive_open: match get_opt(h, "archive-open") {
            Some(v) => to_bool(v)?,
            None => false,
        },
        audit_attest: match get_opt(h, "audit-attest") {
            Some(v) => to_bool(v)?,
            None => false,
        },
        audit_key_path: to_optional_path(h, "audit-key-path")?,
        audit_bootstrap: to_optional_string(h, "audit-bootstrap")?.filter(|s| !s.is_empty()),
        audit_requests_per_hour: match get_opt(h, "audit-requests-per-hour") {
            Some(v) => u64::try_from(to_i64(v)?).map_err(|_| {
                "api-server.audit-requests-per-hour must be a non-negative integer".to_string()
            })?,
            None => 12,
        },
        ocapn_listen: to_optional_string(h, "ocapn-listen")?.filter(|s| !s.is_empty()),
        // The `unix` transport, same shape: absent or empty means the node does not listen on UDS.
        ocapn_listen_unix: to_optional_string(h, "ocapn-listen-unix")?.filter(|s| !s.is_empty()),
        // The `noise` transport, same shape again.
        ocapn_listen_noise: to_optional_string(h, "ocapn-listen-noise")?.filter(|s| !s.is_empty()),
        // And the `websocket` one.
        ocapn_listen_websocket: to_optional_string(h, "ocapn-listen-websocket")?
            .filter(|s| !s.is_empty()),
        // Absent means `false`: the unqualified transports (`tcp-testing-only`, `websocket`) are
        // interop/test surfaces, refused outside dev mode unless the operator names this switch.
        ocapn_allow_unqualified_transports: to_bool(get(h, "ocapn-allow-unqualified-transports")?)?,
        // The host peers are told to dial. Needed only by a listener bound to `0.0.0.0`/`::`, which
        // the startup check refuses without it (HAZOP row C237).
        ocapn_advertised_host: to_optional_string(h, "ocapn-advertised-host")?
            .filter(|s| !s.is_empty()),
        // Where the node's Noise identity lives; absent means "generate one in memory", which is only
        // usable with no `noise` listener.
        ocapn_identity_key: to_optional_string(h, "ocapn-identity-key")?.filter(|s| !s.is_empty()),
        // Absent means `false`: a node that has not thought about it keeps today's behaviour, where a
        // loopback peer works. Link-local and the metadata range are refused whatever this says.
        ocapn_deny_local_dial: to_bool(get(h, "ocapn-deny-local-dial")?)?,
        // Absent means `false`: a node-started dial is an egress primitive, so it is opt-in.
        enable_ocapn_dial: to_bool(get(h, "enable-ocapn-dial")?)?,
        // The outbox worker (#688 A6/D6), also an egress primitive and also opt-in.
        outbox_worker_enabled: to_bool(get(h, "outbox-worker-enabled")?)?,
        outbox_worker_peer: to_optional_string(h, "outbox-worker-peer")?.filter(|s| !s.is_empty()),
        outbox_worker_poll_interval: to_duration(get(h, "outbox-worker-poll-interval")?)?,
        outbox_worker_delivery_timeout: to_duration(get(h, "outbox-worker-delivery-timeout")?)?,
    })
}

fn storage_from_hocon(h: &Hocon) -> Result<Storage, String> {
    Ok(Storage {
        data_dir: to_path(get(h, "data-dir")?)?,
    })
}

fn metrics_from_hocon(h: &Hocon) -> Result<Metrics, String> {
    Ok(Metrics {
        prometheus: to_bool(get(h, "prometheus")?)?,
        influxdb: to_bool(get(h, "influxdb")?)?,
        influxdb_udp: to_bool(get(h, "influxdb-udp")?)?,
        zipkin: to_bool(get(h, "zipkin")?)?,
        sigar: to_bool(get(h, "sigar")?)?,
    })
}

fn dev_conf_from_hocon(h: &Hocon) -> Result<DevConf, String> {
    Ok(DevConf {
        deployer_private_key: to_optional_string(h, "deployer-private-key")?,
    })
}

fn tls_conf_from_hocon(h: &Hocon) -> Result<TlsConf, String> {
    Ok(TlsConf {
        certificate_path: to_path(get(h, "certificate-path")?)?,
        key_path: to_path(get(h, "key-path")?)?,
        secure_random_non_blocking: to_bool(get(h, "secure-random-non-blocking")?)?,
        custom_certificate_location: to_bool(get(h, "custom-certificate-location")?)?,
        custom_key_location: to_bool(get(h, "custom-key-location")?)?,
    })
}

/// The shipped `executor-share`, in basis points — the fallback for a config file that predates the
/// key, and the value `defaults.conf` carries (B2, #150).
const DEFAULT_EXECUTOR_SHARE: i32 = 2500;

fn genesis_block_data_from_hocon(h: &Hocon) -> Result<GenesisBlockData, String> {
    // Hoisted out of the literal because the second one's fallback is the first: **the participation
    // grace is the one field whose absence is not zero** (B4, #150). A config that predates the weight
    // describes a chain running the *binary* rule, which is `grace == slack`; defaulting to zero would
    // silently ramp every armed chain on upgrade — a rule change wearing a missing-key's clothes, and
    // the opposite of what "the file does not state it" is supposed to mean.
    let absence_slack = match get_opt(h, "absence-slack") {
        Some(v) => to_i32(v)?,
        None => 0,
    };
    let participation_grace = match get_opt(h, "participation-grace") {
        Some(v) => to_i32(v)?,
        None => absence_slack,
    };
    Ok(GenesisBlockData {
        genesis_data_dir: to_path(get(h, "genesis-data-dir")?)?,
        bonds_file: to_string(get(h, "bonds-file")?)?,
        wallets_file: to_string(get(h, "wallets-file")?)?,
        bond_minimum: to_i64(get(h, "bond-minimum")?)?,
        bond_maximum: to_i64(get(h, "bond-maximum")?)?,
        epoch_length: to_i32(get(h, "epoch-length")?)?,
        quarantine_length: to_i32(get(h, "quarantine-length")?)?,
        genesis_block_number: to_i64(get(h, "genesis-block-number")?)?,
        number_of_active_validators: to_i32(get(h, "number-of-active-validators")?)?,
        // **Optional, unlike its neighbours**, and the difference is deliberate: this key is newer
        // than the other twelve, so a config file written before it must not stop a node from
        // starting — the shipped `defaults.conf` carries 2500 and is merged under every config, so
        // the fallback here is the same value a default install resolves to. A network that wants a
        // different share sets it, and a node that disagrees with its peers about it is disagreeing
        // about genesis identity, which is the same class as a differing `epoch-length`.
        executor_share: match get_opt(h, "executor-share") {
            Some(v) => to_i32(v)?,
            None => DEFAULT_EXECUTOR_SHARE,
        },
        // Optional for the same reason as `executor-share` and with a fallback that is *off*: this
        // keys a rule the contract does not have, so a config written before it must resolve to the
        // contract's behaviour rather than to a rule nobody chose.
        absence_slack,
        participation_grace,
        // Filled from `casper.min-phlo-price` / `casper.max-number-of-parents` by
        // `casper_conf_from_hocon`: they are the same settings the node validates with, committed, and
        // not keys a `genesis-block-data` block can set on its own.
        min_phlo_price: 0,
        max_number_of_parents: 0,
        pos_multi_sig_public_keys: to_string_list(get(h, "pos-multi-sig-public-keys")?)?,
        pos_multi_sig_quorum: to_i32(get(h, "pos-multi-sig-quorum")?)?,
        pos_vault_pub_key: to_string(get(h, "pos-vault-pub-key")?)?,
        system_contract_pub_key: to_string(get(h, "system-contract-pub-key")?)?,
        // Optional for the same reason as `executor-share`, and mandatory in the same *place*: the
        // key is newer than its neighbours, so a config written before it must not stop a node from
        // starting. The fallback is the empty string — no allocation — which is the devnet and
        // testnet path; the genesis-creation branch then refuses an empty value outside `--dev-mode`,
        // which leaves a node that creates no genesis (and every devnet) unaffected.
        dev_tax_address: match get_opt(h, "dev-tax-address") {
            Some(v) => to_string(v)?,
            None => String::new(),
        },
        // Optional like its neighbours, and its absence is a *rule* rather than a fallback: `0` is no
        // vesting schedule, which is what a chain with no allocation runs and the only behaviour a
        // config written before the key could describe.
        dev_tax_vesting_blocks: match get_opt(h, "dev-tax-vesting-blocks") {
            Some(v) => to_i64(v)?,
            None => 0,
        },
        // The developer fee reserve (#655): optional, and its absence is the rule a config written before
        // the keys could describe — no reserve.
        developer_share: match get_opt(h, "developer-share") {
            Some(v) => to_i32(v)?,
            None => 0,
        },
        developer_reserve_public_keys: match get_opt(h, "developer-reserve-public-keys") {
            Some(v) => to_string_list(v)?,
            None => Vec::new(),
        },
        developer_reserve_quorum: match get_opt(h, "developer-reserve-quorum") {
            Some(v) => to_i32(v)?,
            None => 0,
        },
        require_developer_reserve: match get_opt(h, "require-developer-reserve") {
            Some(v) => to_bool(v)?,
            None => false,
        },

        // Liveness enforcement (RCHIP #55, Law 89): optional and off by default. A config written
        // before these keys resolves to the shipped rule — no jail, no vote.
        liveness_absence_threshold: match get_opt(h, "liveness-absence-threshold") {
            Some(v) => to_i64(v)?,
            None => 0,
        },
        liveness_jail_after_boundaries: match get_opt(h, "liveness-jail-after-boundaries") {
            Some(v) => to_i32(v)?,
            None => 0,
        },
        liveness_jail_epochs: match get_opt(h, "liveness-jail-epochs") {
            Some(v) => to_i32(v)?,
            None => 0,
        },
        liveness_vote_window: match get_opt(h, "liveness-vote-window") {
            Some(v) => to_i32(v)?,
            None => 0,
        },
        liveness_slash_severity: match get_opt(h, "liveness-slash-severity") {
            Some(v) => liveness_severity(to_string(v)?)?,
            None => 0,
        },
    })
}

/// The liveness slash tier's config spelling. `none` is the disabled value; a number would make the
/// genesis file depend on `SlashSeverity::to_code`'s wire codes, which is an internal detail.
fn liveness_severity(name: String) -> Result<i32, String> {
    match name.to_ascii_lowercase().as_str() {
        "none" => Ok(0),
        "malicious" => Ok(1),
        "misdemeanour" => Ok(2),
        "honest-mistake" | "honestmistake" => Ok(3),
        other => Err(format!(
            "liveness-slash-severity `{other}` is not none, malicious, misdemeanour or honest-mistake"
        )),
    }
}

/// Overlay a `genesis-block-data` block's *present* keys onto `default`, field by field — the same
/// field-level fallback HOCON applies across config layers. A shard entry that sets only
/// `bonds-file` must not have to restate the other twelve fields.
fn genesis_block_data_over(
    h: &Hocon,
    default: &GenesisBlockData,
) -> Result<GenesisBlockData, String> {
    let mut out = default.clone();
    if let Some(v) = get_opt(h, "genesis-data-dir") {
        out.genesis_data_dir = to_path(v)?;
    }
    if let Some(v) = get_opt(h, "bonds-file") {
        out.bonds_file = to_string(v)?;
    }
    if let Some(v) = get_opt(h, "wallets-file") {
        out.wallets_file = to_string(v)?;
    }
    if let Some(v) = get_opt(h, "bond-minimum") {
        out.bond_minimum = to_i64(v)?;
    }
    if let Some(v) = get_opt(h, "bond-maximum") {
        out.bond_maximum = to_i64(v)?;
    }
    if let Some(v) = get_opt(h, "epoch-length") {
        out.epoch_length = to_i32(v)?;
    }
    if let Some(v) = get_opt(h, "quarantine-length") {
        out.quarantine_length = to_i32(v)?;
    }
    if let Some(v) = get_opt(h, "genesis-block-number") {
        out.genesis_block_number = to_i64(v)?;
    }
    if let Some(v) = get_opt(h, "number-of-active-validators") {
        out.number_of_active_validators = to_i32(v)?;
    }
    if let Some(v) = get_opt(h, "executor-share") {
        out.executor_share = to_i32(v)?;
    }
    if let Some(v) = get_opt(h, "absence-slack") {
        out.absence_slack = to_i32(v)?;
    }
    if let Some(v) = get_opt(h, "participation-grace") {
        out.participation_grace = to_i32(v)?;
    }
    if let Some(v) = get_opt(h, "pos-multi-sig-public-keys") {
        out.pos_multi_sig_public_keys = to_string_list(v)?;
    }
    if let Some(v) = get_opt(h, "pos-multi-sig-quorum") {
        out.pos_multi_sig_quorum = to_i32(v)?;
    }
    if let Some(v) = get_opt(h, "pos-vault-pub-key") {
        out.pos_vault_pub_key = to_string(v)?;
    }
    if let Some(v) = get_opt(h, "system-contract-pub-key") {
        out.system_contract_pub_key = to_string(v)?;
    }
    if let Some(v) = get_opt(h, "dev-tax-address") {
        out.dev_tax_address = to_string(v)?;
    }
    if let Some(v) = get_opt(h, "dev-tax-vesting-blocks") {
        out.dev_tax_vesting_blocks = to_i64(v)?;
    }
    if let Some(v) = get_opt(h, "developer-share") {
        out.developer_share = to_i32(v)?;
    }
    if let Some(v) = get_opt(h, "developer-reserve-public-keys") {
        out.developer_reserve_public_keys = to_string_list(v)?;
    }
    if let Some(v) = get_opt(h, "developer-reserve-quorum") {
        out.developer_reserve_quorum = to_i32(v)?;
    }
    if let Some(v) = get_opt(h, "require-developer-reserve") {
        out.require_developer_reserve = to_bool(v)?;
    }
    if let Some(v) = get_opt(h, "liveness-absence-threshold") {
        out.liveness_absence_threshold = to_i64(v)?;
    }
    if let Some(v) = get_opt(h, "liveness-jail-after-boundaries") {
        out.liveness_jail_after_boundaries = to_i32(v)?;
    }
    if let Some(v) = get_opt(h, "liveness-jail-epochs") {
        out.liveness_jail_epochs = to_i32(v)?;
    }
    if let Some(v) = get_opt(h, "liveness-vote-window") {
        out.liveness_vote_window = to_i32(v)?;
    }
    if let Some(v) = get_opt(h, "liveness-slash-severity") {
        out.liveness_slash_severity = liveness_severity(to_string(v)?)?;
    }
    Ok(out)
}

fn casper_conf_from_hocon(h: &Hocon) -> Result<CasperConf, String> {
    // The node-level `genesis-block-data` / `autogen-shard-size` are the defaults for every
    // membership; a `casper.shards` entry may override them wholesale.
    let mut default_genesis = genesis_block_data_from_hocon(get(h, "genesis-block-data")?)?;
    let default_autogen_shard_size = to_i32(get(h, "autogen-shard-size")?)?;
    // **The two block-validity settings are committed at genesis** (`PosParams::min_phlo_price` and
    // `max_number_of_parents`). They are copied from the very values `CasperConf` validates with, and
    // only into the default every membership overlays, so a shard entry cannot commit a bound its node
    // does not enforce.
    let min_phlo_price = to_i64(get(h, "min-phlo-price")?)?;
    let max_number_of_parents = to_i32(get(h, "max-number-of-parents")?)?;
    default_genesis.min_phlo_price = min_phlo_price;
    default_genesis.max_number_of_parents = max_number_of_parents;
    // **The genesis pin is per shard on a multi-shard node.** One global hash passed to every
    // membership would tell a child lane to verify in the primary's domain. Refuse the mixed
    // configuration rather than silently applying the scalar to every shard.
    let shards = shard_memberships_from_hocon(h, default_genesis, default_autogen_shard_size)?;
    let expected_genesis_hash = to_optional_string(h, "expected-genesis-hash")?;
    if shards.len() > 1 && expected_genesis_hash.is_some() {
        return Err(
            "casper.expected-genesis-hash is a single-shard key; put expected-genesis-hash in each \
             casper.shards entry"
                .to_string(),
        );
    }
    Ok(CasperConf {
        validator_public_key: to_optional_string(h, "validator-public-key")?,
        validator_private_key: to_optional_string(h, "validator-private-key")?,
        validator_private_key_path: to_optional_path(h, "validator-private-key-path")?,
        shards,
        casper_loop_interval: to_duration(get(h, "casper-loop-interval")?)?,
        requested_blocks_timeout: to_duration(get(h, "requested-blocks-timeout")?)?,
        max_number_of_parents,
        fork_choice_stale_threshold: to_duration(get(h, "fork-choice-stale-threshold")?)?,
        fork_choice_check_if_stale_interval: to_duration(get(
            h,
            "fork-choice-check-if-stale-interval",
        )?)?,
        synchrony_constraint_threshold: to_f64(get(h, "synchrony-constraint-threshold")?)?,
        height_constraint_threshold: to_i64(get(h, "height-constraint-threshold")?)?,
        min_phlo_price,
        // Defaults to *off* when absent, unlike its neighbours: a config written before the key
        // existed must resolve to the behaviour of a node that does not inject anything.
        equivocation_injection: match get_opt(h, "equivocation-injection") {
            Some(v) => to_bool(v)?,
            None => false,
        },
        // The same rule as its neighbour above: absent means 0, i.e. a node that injects nothing.
        merge_divergence_injection: match get_opt(h, "merge-divergence-injection") {
            Some(v) => u8::try_from(to_i64(v)?)
                .map_err(|_| "merge-divergence-injection must be 0..=255 (0 = off)".to_string())?,
            None => 0,
        },
        sync_anchor: to_optional_string(h, "sync-anchor")?,
        expected_genesis_hash,
        // Absent means off: a node that does not opt into resetting itself keeps refusing, which is
        // exactly the behaviour every build before this one had.
        self_reset: match get_opt(h, "self-reset") {
            Some(v) => to_bool(v)?,
            None => false,
        },
        // **On by default** (#564): the self-replay fault has broadcast nothing, so the rewind to
        // the last finalised anchor is safe by construction. A deployment that wants the halt
        // instead sets `casper.self-replay-reset = false`.
        self_replay_reset: match get_opt(h, "self-replay-reset") {
            Some(v) => to_bool(v)?,
            None => true,
        },
        // Absent means off: a node that does not ask to inject a fault must behave as before.
        self_replay_injection: match get_opt(h, "self-replay-injection") {
            Some(v) => SelfReplayInjection::parse(&to_string(v)?)?,
            None => SelfReplayInjection::Off,
        },
        // **On by default**: a joiner that accepted a checkpoint holds headers only, and the
        // backfill is what makes its history answerable. `--no-backfill-bodies` is the light-node
        // opt-out.
        backfill_bodies: match get_opt(h, "backfill-bodies") {
            Some(v) => to_bool(v)?,
            None => true,
        },
        checkpoint_source: to_optional_string(h, "checkpoint-source")?.filter(|s| !s.is_empty()),
        effect_mode: to_optional_string(h, "effect-scheduler")?
            .unwrap_or_else(|| "dfs".to_string()),
    })
}

/// The node's shard memberships (Law 26).
///
/// `casper.shards` — an array of `{ shard-name, parent-shard-id, genesis-block-data?,
/// autogen-shard-size? }` objects — is the multi-shard form, and its first entry is the primary
/// shard. When it is absent, the legacy top-level `shard-name`/`parent-shard-id` (with the
/// node-level genesis data) define a one-element list, so a single-shard node's configuration —
/// including every command-line flag, which keeps mapping into those scalar keys — is unchanged.
///
/// An *array* rather than a name-keyed object: order carries meaning (the first entry is the
/// primary), and it does not depend on the `LinkedHashMap` iteration order of `Hocon::Hash`.
fn shard_memberships_from_hocon(
    h: &Hocon,
    default_genesis: GenesisBlockData,
    default_autogen_shard_size: i32,
) -> Result<ShardMemberships, String> {
    match get_opt(h, "shards") {
        None => {
            let spec = ShardSpec::new(
                to_string(get(h, "shard-name")?)?,
                to_string(get(h, "parent-shard-id")?)?,
                default_genesis,
                default_autogen_shard_size,
            )?;
            ShardMemberships::new(vec![spec])
        }
        Some(Hocon::Array(entries)) => {
            let specs = entries
                .iter()
                .enumerate()
                .map(|(i, entry)| {
                    shard_spec_from_hocon(entry, &default_genesis, default_autogen_shard_size)
                        .map_err(|e| format!("casper.shards[{i}]: {e}"))
                })
                .collect::<Result<Vec<ShardSpec>, String>>()?;
            ShardMemberships::new(specs)
        }
        Some(other) => err("an array of shard objects", other),
    }
}

/// One `casper.shards` entry. An entry-level `genesis-block-data` overlays the node-level one field
/// by field; `autogen-shard-size` likewise falls back to the node-level value.
fn shard_spec_from_hocon(
    h: &Hocon,
    default_genesis: &GenesisBlockData,
    default_autogen_shard_size: i32,
) -> Result<ShardSpec, String> {
    let genesis_block_data = match get_opt(h, "genesis-block-data") {
        Some(entry) => genesis_block_data_over(entry, default_genesis)?,
        None => default_genesis.clone(),
    };
    let autogen_shard_size = match get_opt(h, "autogen-shard-size") {
        Some(entry) => to_i32(entry)?,
        None => default_autogen_shard_size,
    };
    let expected_genesis_hash = to_optional_string(h, "expected-genesis-hash")?;
    Ok(ShardSpec::new(
        to_string(get(h, "shard-name")?)?,
        to_string(get(h, "parent-shard-id")?)?,
        genesis_block_data,
        autogen_shard_size,
    )?
    .with_expected_genesis_hash(expected_genesis_hash))
}

/// Reject an operator configuration that sets both the multi-shard list and the legacy scalar shard
/// keys — silently letting one win would run a different set of shards than the operator wrote.
///
/// Checked per operator-supplied layer, before merging: `defaults.conf` always sets
/// `casper.shard-name`, so its presence in the merged tree is not a conflict. `source` names the
/// layer for the error message.
pub fn check_shard_config_exclusivity(config: &Hocon, source: &str) -> Result<(), String> {
    let Some(casper) = get_opt(config, "casper") else {
        return Ok(());
    };
    let has_shards = get_opt(casper, "shards").is_some();
    let has_scalar =
        get_opt(casper, "shard-name").is_some() || get_opt(casper, "parent-shard-id").is_some();
    if has_shards && has_scalar {
        return Err(format!(
            "{source}: `casper.shards` and `casper.shard-name`/`casper.parent-shard-id` are \
             mutually exclusive; use `casper.shards` (an array) for a multi-shard node and leave \
             the scalar keys unset"
        ));
    }
    Ok(())
}

/// Build a `NodeConf` from a merged `Hocon` tree (port of `mergedConf.load[NodeConf]`).
fn resource_guard_from_hocon(h: &Hocon) -> Result<ResourceGuardConf, String> {
    Ok(ResourceGuardConf {
        enforce_startup: to_string(get(h, "enforce-startup")?)?,
        allow_under_minimum: to_bool(get(h, "allow-under-minimum")?)?,
        accept_under_minimum_risk: to_bool(get(h, "accept-under-minimum-risk")?)?,
        min_available_mb: to_i64(get(h, "min-available-mb")?)?,
        min_data_dir_free_mb: to_i64(get(h, "min-data-dir-free-mb")?)?,
    })
}

pub fn node_conf_from_hocon(h: &Hocon) -> Result<NodeConf, String> {
    Ok(NodeConf {
        standalone: to_bool(get(h, "standalone")?)?,
        autopropose: to_bool(get(h, "autopropose")?)?,
        propose_on_deploy: to_bool(get(h, "propose-on-deploy")?)?,
        attest_on_new_blocks: to_bool(get(h, "attest-on-new-blocks")?)?,
        no_attest_on_new_blocks: to_bool(get(h, "no-attest-on-new-blocks")?)?,
        protocol_server: protocol_server_from_hocon(get(h, "protocol-server")?)?,
        protocol_client: protocol_client_from_hocon(get(h, "protocol-client")?)?,
        peers_discovery: peers_discovery_from_hocon(get(h, "peers-discovery")?)?,
        api_server: api_server_from_hocon(get(h, "api-server")?)?,
        tls: tls_conf_from_hocon(get(h, "tls")?)?,
        storage: storage_from_hocon(get(h, "storage")?)?,
        casper: casper_conf_from_hocon(get(h, "casper")?)?,
        metrics: metrics_from_hocon(get(h, "metrics")?)?,
        dev_mode: to_bool(get(h, "dev-mode")?)?,
        dev: dev_conf_from_hocon(get(h, "dev")?)?,
        resource_guard: resource_guard_from_hocon(get(h, "resource-guard")?)?,
        default_data_dir: to_string(get(h, "default-data-dir")?)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use linked_hash_map::LinkedHashMap;

    fn h(pairs: Vec<(&str, Hocon)>) -> Hocon {
        Hocon::Hash(
            pairs
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect::<LinkedHashMap<String, Hocon>>(),
        )
    }

    fn s(v: &str) -> Hocon {
        Hocon::String(v.to_string())
    }

    fn i(v: i64) -> Hocon {
        Hocon::Integer(v)
    }

    // --- bootstrap seeds -----------------------------------------------------

    fn seed(port: u16) -> String {
        format!(
            "rnode://de6eed5d00cf080fc587eeb412cb31a75fd10358@52.119.8.{port}\
             ?protocol=40400&discovery=40404"
        )
    }

    /// **The single-seed form is preserved.** Every existing config file carries one address; the
    /// ordered form is an array, and both parse to the same first seed.
    #[test]
    fn a_bootstrap_may_be_one_address_or_an_ordered_list() {
        let one = to_peer_nodes(&s(&seed(9))).expect("one address");
        assert_eq!(one.len(), 1);
        let many =
            to_peer_nodes(&Hocon::Array(vec![s(&seed(9)), s(&seed(10))])).expect("an ordered list");
        assert_eq!(many.len(), 2);
        assert_eq!(many[0].to_address(), one[0].to_address());
        assert_ne!(many[0].to_address(), many[1].to_address());
    }

    /// An empty list is not a configuration choice; it is a node with nobody to join.
    #[test]
    fn an_empty_or_non_string_bootstrap_list_is_refused() {
        assert!(to_peer_nodes(&Hocon::Array(vec![])).is_err());
        assert!(to_peer_nodes(&Hocon::Boolean(true)).is_err());
        assert!(to_peer_nodes(&Hocon::Array(vec![i(1)])).is_err());
    }

    // --- parse_size ----------------------------------------------------------

    /// The unit table mixes binary and decimal: `K`/`M`/`G` are powers of 1024, but `kB`/`MB`/`GB`
    /// are powers of 1000. That asymmetry is typesafe-config's, and it is the reason
    /// `grpc-max-recv-message-size = 256M` is not equal to `256MB`.
    #[test]
    fn parse_size_mixes_binary_and_decimal_units() {
        assert_eq!(parse_size("1"), Some(1));
        assert_eq!(parse_size("1024"), Some(1024));
        assert_eq!(parse_size("1K"), Some(1024));
        assert_eq!(parse_size("1k"), Some(1024));
        assert_eq!(parse_size("1KiB"), Some(1024));
        assert_eq!(parse_size("1kB"), Some(1000));
        assert_eq!(parse_size("256M"), Some(256 * 1024 * 1024));
        assert_eq!(parse_size("256MB"), Some(256_000_000));
        assert_eq!(parse_size("1G"), Some(1024 * 1024 * 1024));
        assert_eq!(parse_size("1T"), Some(1024i64.pow(4)));
        assert_eq!(parse_size("1P"), Some(1024i64.pow(5)));
        // Whitespace and a trailing bare `B` are tolerated.
        assert_eq!(parse_size("  16 M "), Some(16 * 1024 * 1024));
        assert_eq!(parse_size("512B"), Some(512));
    }

    /// A fractional mantissa is integer-truncated, not rounded — a value the config parser will
    /// happily accept, so the truncation is pinned rather than assumed.
    #[test]
    fn parse_size_truncates_a_fractional_mantissa() {
        assert_eq!(parse_size("1.5K"), Some(1536));
        assert_eq!(parse_size("1.9"), Some(1));
        assert_eq!(parse_size("0.5"), Some(0));
    }

    #[test]
    fn parse_size_rejects_what_it_cannot_parse() {
        for bad in [
            "", "   ", "abc", "12QB", "K", "1 K B", "1,000", "--5", "1x2",
        ] {
            assert_eq!(parse_size(bad), None, "{bad:?} must not parse");
        }
    }

    // --- parse_duration ------------------------------------------------------

    /// Unlike a size, a duration **requires** a unit: the bare `"5"` case is `None`, which is why
    /// `casper-loop-interval = 5` is a config error rather than five of something.
    #[test]
    fn parse_duration_accepts_every_unit_spelling_and_requires_a_unit() {
        assert_eq!(parse_duration("20 seconds"), Some(Duration::from_secs(20)));
        assert_eq!(
            parse_duration("111111seconds"),
            Some(Duration::from_secs(111111))
        );
        assert_eq!(parse_duration("5 minutes"), Some(Duration::from_secs(300)));
        assert_eq!(parse_duration("1 m"), Some(Duration::from_secs(60)));
        assert_eq!(parse_duration("1h"), Some(Duration::from_secs(3600)));
        assert_eq!(parse_duration("1d"), Some(Duration::from_secs(86400)));
        assert_eq!(parse_duration("500ms"), Some(Duration::from_millis(500)));
        assert_eq!(parse_duration("100uS"), Some(Duration::from_micros(100)));
        assert_eq!(parse_duration("7ns"), Some(Duration::from_nanos(7)));
        assert_eq!(parse_duration("1.5s"), Some(Duration::from_millis(1500)));

        assert_eq!(
            parse_duration("5"),
            None,
            "a nonzero bare number has no unit"
        );
        assert_eq!(parse_duration(""), None);
        assert_eq!(parse_duration("1 fortnight"), None);
        assert_eq!(parse_duration("seconds"), None);
        assert_eq!(parse_duration("s"), None);
    }

    // --- the primitive getters ----------------------------------------------

    /// `get` is the total-access path: a missing key must name the key, and a non-object must say
    /// what it expected. Both arms are reachable from a hand-written config file.
    #[test]
    fn get_names_a_missing_key_and_rejects_a_non_object() {
        let root = h(vec![("present", i(1))]);
        assert_eq!(get(&root, "present").unwrap(), &i(1));
        let missing = get(&root, "absent").expect_err("let it error");
        assert!(missing.contains("absent"), "{missing}");
        let wrong = get(&i(1), "any").expect_err("let it error");
        assert!(wrong.contains("expected object"), "{wrong}");
        assert_eq!(get_opt(&i(1), "any"), None, "get_opt is total");
    }

    #[test]
    fn to_i32_rejects_an_integer_that_does_not_fit() {
        assert_eq!(to_i32(&i(7)), Ok(7));
        let big = to_i32(&i(i64::from(i32::MAX) + 1)).expect_err("let it error");
        assert!(big.contains("out of range"), "{big}");
        let wrong = to_i32(&s("7")).expect_err("let it error");
        assert!(wrong.contains("expected integer"), "{wrong}");
    }

    /// `to_i64` is the size-aware `Long` reader: a number, a real, or a size string — three arms
    /// that a single `as i64` would collapse into one.
    #[test]
    fn to_i64_reads_a_number_a_real_and_a_size_string() {
        assert_eq!(to_i64(&i(42)), Ok(42));
        assert_eq!(to_i64(&Hocon::Real(2.9)), Ok(2), "a real truncates");
        assert_eq!(to_i64(&s("256M")), Ok(256 * 1024 * 1024));
        let bad = to_i64(&s("256Q")).expect_err("let it error");
        assert!(bad.contains("invalid size value"), "{bad}");
        let wrong = to_i64(&Hocon::Boolean(true)).expect_err("let it error");
        assert!(wrong.contains("expected integer or size string"), "{wrong}");
    }

    /// A negative duration is rejected rather than wrapping (`u64::try_from`), so a config file
    /// saying `-1` cannot become ~584 years.
    #[test]
    fn to_duration_rejects_a_negative_number_and_an_unparseable_string() {
        assert_eq!(to_duration(&i(1000)), Ok(Duration::from_nanos(1000)));
        let negative = to_duration(&i(-1)).expect_err("let it error");
        assert!(negative.contains("negative duration"), "{negative}");
        assert_eq!(
            to_duration(&s("2 minutes")),
            Ok(Duration::from_secs(120)),
            "the string arm goes through parse_duration"
        );
        let bad = to_duration(&s("2 fortnights")).expect_err("let it error");
        assert!(bad.contains("invalid duration"), "{bad}");
        let wrong = to_duration(&Hocon::Boolean(false)).expect_err("let it error");
        assert!(wrong.contains("expected duration"), "{wrong}");
    }

    /// A string list is either an array or a space-separated string (the form the Scala reader
    /// accepts for `pos-multi-sig-public-keys`), and nothing else.
    #[test]
    fn to_string_list_accepts_an_array_or_a_space_separated_string() {
        let array = Hocon::Array(vec![s("a"), s("b")]);
        assert_eq!(to_string_list(&array), Ok(vec!["a".into(), "b".into()]));
        assert_eq!(
            to_string_list(&s("a b c")),
            Ok(vec!["a".into(), "b".into(), "c".into()])
        );
        assert_eq!(
            to_string_list(&Hocon::Array(vec![i(1)])),
            Err("expected string, got Integer(1)".to_string())
        );
        let wrong = to_string_list(&i(1)).expect_err("let it error");
        assert!(
            wrong.contains("expected array or space-separated string"),
            "{wrong}"
        );
    }

    /// A malformed peer address reports the offending string, not just "parse error" — the message
    /// is the only thing telling an operator which of several bootstrap settings is wrong.
    #[test]
    fn to_peer_node_quotes_the_address_it_could_not_parse() {
        let good = to_peer_node(&s("rnode://de6eed5d00cf080fc587eeb412cb31a75fd10358@127.0.0.1?protocol=40400&discovery=40404"));
        assert!(good.is_ok(), "{good:?}");
        let bad = to_peer_node(&s("not-an-address")).expect_err("let it error");
        assert!(bad.contains("not-an-address"), "{bad}");
        let wrong = to_peer_node(&i(1)).expect_err("let it error");
        assert!(wrong.contains("expected string"), "{wrong}");
    }

    // --- the field-level fallback -------------------------------------------

    fn genesis() -> GenesisBlockData {
        GenesisBlockData {
            executor_share: 2500,
            absence_slack: 0,
            participation_grace: 0,
            min_phlo_price: 0,
            max_number_of_parents: 0,
            genesis_data_dir: PathBuf::from("/genesis"),
            bonds_file: "/genesis/bonds.txt".to_string(),
            wallets_file: "/genesis/wallets.txt".to_string(),
            bond_minimum: 1,
            bond_maximum: 100,
            epoch_length: 10,
            quarantine_length: 10,
            genesis_block_number: 0,
            number_of_active_validators: 10,
            pos_multi_sig_public_keys: vec!["k".to_string()],
            pos_multi_sig_quorum: 0,
            pos_vault_pub_key: "vault".to_string(),
            system_contract_pub_key: "system".to_string(),
            dev_tax_address: String::new(),
            dev_tax_vesting_blocks: 0,
            developer_share: 0,
            developer_reserve_public_keys: Vec::new(),
            developer_reserve_quorum: 0,
            require_developer_reserve: false,

            liveness_absence_threshold: 0,
            liveness_jail_after_boundaries: 0,
            liveness_jail_epochs: 0,
            liveness_vote_window: 0,
            liveness_slash_severity: 0,
        }
    }

    /// A shard entry that sets one field must not have to restate the other twelve: the overlay
    /// copies the default and replaces only the keys the entry actually has. This is what makes a
    /// short `casper.shards` entry legal, and it is the behaviour a "parse a fresh struct" rewrite
    /// would break.
    #[test]
    fn a_shard_entry_overrides_only_the_fields_it_sets() {
        let default = genesis();
        let entry = h(vec![
            ("bonds-file", s("/child/bonds.txt")),
            ("epoch-length", i(20)),
        ]);
        let over = genesis_block_data_over(&entry, &default).expect("overlay");
        assert_eq!(over.bonds_file, "/child/bonds.txt");
        assert_eq!(over.epoch_length, 20);
        // Everything else is the node-level default, unchanged.
        assert_eq!(over.wallets_file, default.wallets_file);
        assert_eq!(over.bond_maximum, default.bond_maximum);
        assert_eq!(over.quarantine_length, default.quarantine_length);
        assert_eq!(
            over.pos_multi_sig_public_keys,
            default.pos_multi_sig_public_keys
        );
        assert_eq!(over.genesis_data_dir, default.genesis_data_dir);

        // An entry that sets nothing is the default exactly.
        assert_eq!(
            genesis_block_data_over(&h(Vec::new()), &default).unwrap(),
            default
        );
    }

    /// A present-but-wrongly-typed override is an error naming the field path, rather than being
    /// quietly ignored in favour of the default.
    #[test]
    fn an_override_of_the_wrong_type_is_an_error() {
        let default = genesis();
        let entry = h(vec![("epoch-length", s("twenty"))]);
        let err = genesis_block_data_over(&entry, &default).expect_err("let it error");
        assert!(err.contains("expected integer"), "{err}");

        let entry = h(vec![("bonds-file", i(3))]);
        let err = genesis_block_data_over(&entry, &default).expect_err("let it error");
        assert!(err.contains("expected string"), "{err}");
    }

    /// `to_optional_string`/`to_optional_path` distinguish "absent" from "present but wrong", the
    /// same way the overlay does: a missing key is `None`, a malformed one is an error.
    #[test]
    fn an_optional_key_is_absent_or_an_error_but_never_silently_null() {
        let root = h(vec![("present", s("v")), ("bad", i(1))]);
        assert_eq!(
            to_optional_string(&root, "present"),
            Ok(Some("v".to_string()))
        );
        assert_eq!(to_optional_string(&root, "absent"), Ok(None));
        let err = to_optional_string(&root, "bad").expect_err("let it error");
        assert!(err.contains("expected string"), "{err}");

        assert_eq!(
            to_optional_path(&root, "present"),
            Ok(Some(PathBuf::from("v")))
        );
        assert_eq!(to_optional_path(&root, "absent"), Ok(None));
        assert!(to_optional_path(&root, "bad").is_err());
    }

    /// A whole scalar section, read end to end: the single-shard form has no `shards` array, and
    /// its `effect-scheduler` is optional with a documented default of `dfs`.
    #[test]
    fn a_scalar_casper_section_reads_as_a_one_shard_membership() {
        let casper = h(vec![
            ("shard-name", s("root")),
            ("parent-shard-id", s("/")),
            ("casper-loop-interval", s("100 milliseconds")),
            ("requested-blocks-timeout", s("5 seconds")),
            ("max-number-of-parents", i(10)),
            ("fork-choice-stale-threshold", s("5 minutes")),
            ("fork-choice-check-if-stale-interval", s("10 seconds")),
            ("synchrony-constraint-threshold", Hocon::Real(0.67)),
            ("height-constraint-threshold", i(100)),
            ("min-phlo-price", i(1)),
            ("autogen-shard-size", i(5)),
            (
                "genesis-block-data",
                h(vec![
                    ("genesis-data-dir", s("/genesis")),
                    ("bonds-file", s("bonds.txt")),
                    ("wallets-file", s("wallets.txt")),
                    ("bond-minimum", i(1)),
                    ("bond-maximum", i(100)),
                    ("epoch-length", i(10)),
                    ("quarantine-length", i(10)),
                    ("genesis-block-number", i(0)),
                    ("number-of-active-validators", i(10)),
                    ("pos-multi-sig-public-keys", s("k1 k2")),
                    ("pos-multi-sig-quorum", i(1)),
                    ("pos-vault-pub-key", s("vault")),
                    ("system-contract-pub-key", s("system")),
                ]),
            ),
        ]);
        let conf = casper_conf_from_hocon(&casper).expect("casper conf");
        assert_eq!(conf.effect_mode, "dfs", "the documented default");
        assert_eq!(conf.synchrony_constraint_threshold, 0.67);
        assert_eq!(conf.casper_loop_interval, Duration::from_millis(100));
        assert_eq!(conf.shards.len(), 1);
        assert_eq!(conf.shards.primary().shard_name, "root");
        assert_eq!(
            conf.shards
                .primary()
                .genesis_block_data
                .pos_multi_sig_public_keys,
            vec!["k1".to_string(), "k2".to_string()]
        );
    }

    /// `casper.shards` is the multi-shard form, and its *first* entry is the primary — the ordering
    /// contract `ShardMemberships` carries. An entry-level `genesis-block-data` overlays the
    /// node-level block field by field.
    #[test]
    fn an_explicit_shards_array_orders_the_primary_first() {
        let genesis_block = h(vec![
            ("genesis-data-dir", s("/genesis")),
            ("bonds-file", s("bonds.txt")),
            ("wallets-file", s("wallets.txt")),
            ("bond-minimum", i(1)),
            ("bond-maximum", i(100)),
            ("epoch-length", i(10)),
            ("quarantine-length", i(10)),
            ("genesis-block-number", i(0)),
            ("number-of-active-validators", i(10)),
            ("pos-multi-sig-public-keys", Hocon::Array(vec![])),
            ("pos-multi-sig-quorum", i(0)),
            ("pos-vault-pub-key", s("vault")),
            ("system-contract-pub-key", s("system")),
        ]);
        let casper = h(vec![
            ("casper-loop-interval", s("100 ms")),
            ("requested-blocks-timeout", s("5 s")),
            ("max-number-of-parents", i(10)),
            ("fork-choice-stale-threshold", s("5 min")),
            ("fork-choice-check-if-stale-interval", s("10 s")),
            ("synchrony-constraint-threshold", Hocon::Real(0.67)),
            ("height-constraint-threshold", i(100)),
            ("min-phlo-price", i(1)),
            ("autogen-shard-size", i(5)),
            ("genesis-block-data", genesis_block.clone()),
            (
                "shards",
                Hocon::Array(vec![
                    h(vec![("shard-name", s("root")), ("parent-shard-id", s("/"))]),
                    h(vec![
                        ("shard-name", s("child")),
                        ("parent-shard-id", s("root")),
                        (
                            "genesis-block-data",
                            h(vec![("bonds-file", s("child.txt"))]),
                        ),
                        ("autogen-shard-size", i(7)),
                        ("expected-genesis-hash", s(&"77".repeat(32))),
                    ]),
                ]),
            ),
        ]);
        let conf = casper_conf_from_hocon(&casper).expect("casper conf");
        assert_eq!(conf.shards.len(), 2);
        // The block-validity settings reach every membership's genesis data, so what a shard commits
        // is what its node enforces.
        for spec in conf.shards.iter() {
            assert_eq!(spec.genesis_block_data.min_phlo_price, conf.min_phlo_price);
            assert_eq!(
                spec.genesis_block_data.max_number_of_parents,
                conf.max_number_of_parents
            );
        }
        assert_eq!(
            conf.shards.primary().shard_name,
            "root",
            "entry 0 is the primary"
        );
        let child = conf.shards.iter().nth(1).expect("the child");
        assert_eq!(child.shard_name, "child");
        assert_eq!(child.autogen_shard_size, 7, "the entry overrides it");
        assert_eq!(child.genesis_block_data.bonds_file, "child.txt");
        assert_eq!(
            child.expected_genesis_hash,
            Some("77".repeat(32)),
            "a shard entry carries its own genesis identity"
        );
        assert_eq!(
            child.genesis_block_data.wallets_file, "wallets.txt",
            "unset fields fall back to the node-level block"
        );
        assert_eq!(
            conf.shards.primary().autogen_shard_size,
            5,
            "an entry without the key keeps the node-level value"
        );

        // **One global pin must not be applied to every membership.** The scalar is the single-shard
        // form; a multi-shard node names the pin on each entry.
        let mut mixed = casper.clone();
        if let Hocon::Hash(map) = &mut mixed {
            map.insert("expected-genesis-hash".to_string(), s(&"88".repeat(32)));
        }
        let error = casper_conf_from_hocon(&mixed)
            .expect_err("a global pin with multiple memberships is refused");
        assert!(error.contains("single-shard key"), "{error}");

        // The wrong shape for `shards` is an error, not a silent single-shard fallback.
        let mut bad = casper.clone();
        if let Hocon::Hash(map) = &mut bad {
            map.insert("shards".to_string(), s("root"));
        }
        let err = casper_conf_from_hocon(&bad).expect_err("let it error");
        assert!(err.contains("an array of shard objects"), "{err}");
    }

    /// The mutual-exclusion guard (Law 26) is reachable from a merged config file *and* from the
    /// command line, so the error names the source it came from.
    #[test]
    fn the_shard_forms_are_mutually_exclusive() {
        let casper = h(vec![("shard-name", s("root")), ("parent-shard-id", s("/"))]);
        // A scalar-only section is fine.
        let scalar_only = h(vec![("casper", casper.clone())]);
        assert!(check_shard_config_exclusivity(&scalar_only, "test").is_ok());

        let both = h(vec![(
            "casper",
            h(vec![
                ("shard-name", s("root")),
                ("parent-shard-id", s("/")),
                ("shards", Hocon::Array(vec![])),
            ]),
        )]);
        let err = check_shard_config_exclusivity(&both, "rnode.conf").expect_err("let it error");
        assert!(err.contains("rnode.conf"), "{err}");
        assert!(err.contains("mutually exclusive"), "{err}");
    }
}
