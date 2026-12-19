//! External-IP discovery (port of `comm/WhoAmI.scala`).
//!
//! The cats-effect `F[_]` and `Log[F]` are simplified to synchronous calls: logging is a
//! `FnMut(String)` callback and the HTTP fetch is a minimal HTTP/1.0 GET over `TcpStream` (the two
//! services are plain `http://`). `retrieveExternalAddress` delegates to `UPnP.assurePortForwarding`.

use std::io::{Read, Write};
use std::net::{IpAddr, TcpStream};

use rchain_shared::refined::Port;

use crate::peer_node::{NodeIdentifier, PeerNode};

const AMAZON: &str = "http://checkip.amazonaws.com";
const WHAT_IS_MY_IP: &str = "http://bot.whatismyipaddress.com";
/// Cap on the external-IP response body. A malicious or broken endpoint must not force an unbounded
/// allocation while the first body line is parsed.
const MAX_IP_BODY: u64 = 8 * 1024;

/// The result of one external-address probe.
///
/// The startup path keeps its historical fallback to `"localhost"` so an operator sees the same
/// advertised host as before when every source fails. The periodic re-check must not: a transient
/// outage is not an address change, and treating the fallback as one would restart a node in a
/// loop. `Unavailable` is therefore a distinct outcome here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExternalAddressProbe {
    Found { source: String, host: String },
    Unavailable,
}

/// What a fresh probe means relative to the address the node is advertising.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddressCheck {
    Unchanged,
    Changed {
        from: String,
        to: String,
        source: String,
    },
    Unavailable,
}

impl ExternalAddressProbe {
    /// Compare a probe with the current advertised host. IP literals are canonicalized before
    /// comparison (`0:0:0:0:0:0:0:1` and `::1` are the same address); hostnames are compared as
    /// strings.
    pub fn check(&self, current_host: &str) -> AddressCheck {
        match self {
            ExternalAddressProbe::Unavailable => AddressCheck::Unavailable,
            ExternalAddressProbe::Found { source, host } => {
                let to = canonical_ip(host);
                if canonical_ip(current_host) == to {
                    AddressCheck::Unchanged
                } else {
                    AddressCheck::Changed {
                        from: current_host.to_string(),
                        to,
                        source: source.clone(),
                    }
                }
            }
        }
    }
}

/// Probe the external address for the periodic dynamic-IP check.
///
/// Uses the same source order as startup — the two HTTP services, then the gateway's external
/// address when UPnP is enabled — but returns [`ExternalAddressProbe::Unavailable`] when no source
/// answers instead of falling back to `"localhost"`. UPnP is queried read-only here: re-running
/// `assure_port_forwarding` every interval would delete and re-add the mappings and briefly drop
/// inbound traffic.
pub fn probe_external_address(no_upnp: bool) -> ExternalAddressProbe {
    let upnp = if no_upnp {
        None
    } else {
        upnp_external_address()
    };
    probe_from_external(upnp.as_deref(), &check_from_real)
}

/// Fetch a local peer node, guessing the external IP when `host` is absent (port of
/// `fetchLocalPeerNode`).
pub fn fetch_local_peer_node(
    host: Option<String>,
    protocol_port: Port,
    discovery_port: Port,
    no_upnp: bool,
    id: NodeIdentifier,
    log: &mut dyn FnMut(String),
) -> PeerNode {
    let external = retrieve_external_address(
        no_upnp,
        &[
            i32::from(u16::from(protocol_port)),
            i32::from(u16::from(discovery_port)),
        ],
        log,
    );
    let host = fetch_host(host, external.as_deref(), log);
    PeerNode::from(id, host, protocol_port, discovery_port)
}

/// Re-check the local peer node, returning a new one if the external IP changed (port of
/// `checkLocalPeerNode`). A probe that answered nothing returns `None`, like an unchanged address.
pub fn check_local_peer_node(
    protocol_port: Port,
    discovery_port: Port,
    peer_node: PeerNode,
    no_upnp: bool,
    log: &mut dyn FnMut(String),
) -> Option<PeerNode> {
    match probe_external_address(no_upnp).check(&peer_node.endpoint.host) {
        AddressCheck::Changed { to, .. } => {
            log(format!("external IP address has changed to {to}"));
            Some(PeerNode::from(
                peer_node.id,
                to,
                protocol_port,
                discovery_port,
            ))
        }
        AddressCheck::Unchanged | AddressCheck::Unavailable => None,
    }
}

fn fetch_host(host: Option<String>, external: Option<&str>, log: &mut dyn FnMut(String)) -> String {
    match host {
        Some(h) => h,
        None => who_am_i(external, log),
    }
}

/// Open ports via UPnP and return the gateway external IP (port of `retrieveExternalAddress`).
fn retrieve_external_address(
    no_upnp: bool,
    ports: &[i32],
    log: &mut dyn FnMut(String),
) -> Option<String> {
    if no_upnp {
        None
    } else {
        let devices = crate::upnp::discover();
        crate::upnp::assure_port_forwarding(ports, devices, log)
    }
}

fn who_am_i(external: Option<&str>, log: &mut dyn FnMut(String)) -> String {
    log("flag --host was not provided, guessing your external IP address".to_string());
    let (s, a) = check_all(external, &check_from_real);
    log(format!("guessed {a} from source: {s}"));
    a
}

fn check_all(external: Option<&str>, fetch: &dyn Fn(&str) -> Option<String>) -> (String, String) {
    find_external_address(external, fetch)
        .unwrap_or_else(|| ("failed to guess".to_string(), "localhost".to_string()))
}

/// The shared source order for startup and periodic checks: the two HTTP services, then the
/// gateway's external address (if UPnP was consulted). `None` means no source answered.
fn find_external_address(
    external: Option<&str>,
    fetch: &dyn Fn(&str) -> Option<String>,
) -> Option<(String, String)> {
    let r1 = check("AmazonAWS service", AMAZON, fetch);
    let r2 = check_next(r1, || check("WhatIsMyIP service", WHAT_IS_MY_IP, fetch));
    let r3 = check_next(r2, || upnp_ip_check(external));
    r3.1.map(|host| (r3.0, host))
}

fn probe_from_external(
    external: Option<&str>,
    fetch: &dyn Fn(&str) -> Option<String>,
) -> ExternalAddressProbe {
    match find_external_address(external, fetch) {
        Some((source, host)) => ExternalAddressProbe::Found {
            source,
            host: canonical_ip(&host),
        },
        None => ExternalAddressProbe::Unavailable,
    }
}

/// Read the gateway's external address without touching its port mappings.
fn upnp_external_address() -> Option<String> {
    let devices = crate::upnp::discover();
    let gateway = devices
        .valid_gateway
        .or_else(|| devices.gateways.first().cloned())?;
    let external = gateway.external_ip_address();
    if external.trim().is_empty() {
        None
    } else {
        Some(external)
    }
}

fn check(
    source: &str,
    from: &str,
    fetch: &dyn Fn(&str) -> Option<String>,
) -> (String, Option<String>) {
    (source.to_string(), fetch(from))
}

fn check_next(
    prev: (String, Option<String>),
    next: impl FnOnce() -> (String, Option<String>),
) -> (String, Option<String>) {
    if prev.1.is_some() {
        prev
    } else {
        next()
    }
}

fn upnp_ip_check(external: Option<&str>) -> (String, Option<String>) {
    ("UPnP".to_string(), external.map(canonical_ip))
}

/// `InetAddress.getByName(_).getHostAddress` for a literal IP (identity, canonicalized).
fn canonical_ip(ip: &str) -> String {
    ip.parse::<IpAddr>()
        .map(|a| a.to_string())
        .unwrap_or_else(|_| ip.to_string())
}

/// Minimal HTTP/1.0 GET returning the first body line parsed as an IP (port of `checkFrom`).
fn check_from_real(from: &str) -> Option<String> {
    let rest = from
        .strip_prefix("http://")
        .or_else(|| from.strip_prefix("https://"))?;
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().ok()?),
        None => (authority, 80),
    };
    let mut stream = TcpStream::connect((host, port)).ok()?;
    let request = format!("GET /{path} HTTP/1.0\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).ok()?;
    let mut response = Vec::new();
    stream.take(MAX_IP_BODY).read_to_end(&mut response).ok()?;
    let response = String::from_utf8_lossy(&response);
    let body = response.split("\r\n\r\n").nth(1)?;
    let ip = body.lines().next()?.trim();
    ip.parse::<IpAddr>().ok().map(|a| a.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_next_uses_prev_when_present() {
        let prev = ("a".to_string(), Some("1".to_string()));
        let next = check_next(prev.clone(), || ("b".to_string(), Some("2".to_string())));
        assert_eq!(next, prev);
    }

    #[test]
    fn check_next_uses_next_when_absent() {
        let next = check_next(("a".to_string(), None), || {
            ("b".to_string(), Some("2".to_string()))
        });
        assert_eq!(next, ("b".to_string(), Some("2".to_string())));
    }

    #[test]
    fn upnp_ip_check_canonicalizes() {
        assert_eq!(
            upnp_ip_check(Some("8.8.8.8")),
            ("UPnP".to_string(), Some("8.8.8.8".to_string()))
        );
        assert_eq!(upnp_ip_check(None), ("UPnP".to_string(), None));
    }

    #[test]
    fn check_all_uses_first_successful_source() {
        let fetch = |from: &str| {
            if from.contains("whatismyipaddress") {
                Some("1.2.3.4".to_string())
            } else {
                None
            }
        };
        let (source, ip) = check_all(None, &fetch);
        assert_eq!(source, "WhatIsMyIP service");
        assert_eq!(ip, "1.2.3.4");
    }

    #[test]
    fn check_all_falls_back_to_localhost() {
        let fetch = |_from: &str| None;
        let (source, ip) = check_all(None, &fetch);
        assert_eq!(source, "failed to guess");
        assert_eq!(ip, "localhost");
    }

    /// The periodic checker must not mistake an outage for a change to `localhost`. The startup
    /// `check_all` keeps its historical fallback (the previous test pins it); the probe outcome is
    /// `Unavailable`, and checking it against any advertised host reports `Unavailable`.
    #[test]
    fn probe_reports_unavailable_instead_of_falling_back_to_localhost() {
        let fetch = |_from: &str| None;
        let probe = probe_from_external(None, &fetch);
        assert_eq!(probe, ExternalAddressProbe::Unavailable);
        assert_eq!(
            probe.check("203.0.113.10"),
            AddressCheck::Unavailable,
            "a failed probe must not look like an address change"
        );
    }

    #[test]
    fn probe_uses_upnp_after_the_http_sources_fail() {
        let fetch = |_from: &str| None;
        let probe = probe_from_external(Some("203.0.113.7"), &fetch);
        assert_eq!(
            probe,
            ExternalAddressProbe::Found {
                source: "UPnP".to_string(),
                host: "203.0.113.7".to_string(),
            }
        );
        assert_eq!(
            probe.check("203.0.113.7"),
            AddressCheck::Unchanged,
            "the UPnP-sourced address is stable"
        );
        assert_eq!(
            probe.check("203.0.113.8"),
            AddressCheck::Changed {
                from: "203.0.113.8".to_string(),
                to: "203.0.113.7".to_string(),
                source: "UPnP".to_string(),
            }
        );
    }

    #[test]
    fn address_check_reports_unchanged_changed_and_unavailable() {
        let found = ExternalAddressProbe::Found {
            source: "AmazonAWS service".to_string(),
            host: "203.0.113.10".to_string(),
        };
        assert_eq!(found.check("203.0.113.10"), AddressCheck::Unchanged);
        assert_eq!(
            found.check("203.0.113.11"),
            AddressCheck::Changed {
                from: "203.0.113.11".to_string(),
                to: "203.0.113.10".to_string(),
                source: "AmazonAWS service".to_string(),
            }
        );
    }

    #[test]
    fn address_check_canonicalizes_ipv6_before_comparing() {
        let found = ExternalAddressProbe::Found {
            source: "WhatIsMyIP service".to_string(),
            host: "::1".to_string(),
        };
        assert_eq!(found.check("0:0:0:0:0:0:0:1"), AddressCheck::Unchanged);
    }

    #[test]
    fn fetch_local_peer_node_uses_provided_host() {
        let mut logs = Vec::new();
        let peer = fetch_local_peer_node(
            Some("example.com".to_string()),
            Port::new(40400),
            Port::new(40404),
            true,
            NodeIdentifier::new(vec![1, 2, 3]),
            &mut |msg| logs.push(msg),
        );
        assert_eq!(peer.endpoint.host, "example.com");
        assert_eq!(peer.endpoint.tcp_port, Port::new(40400));
        assert_eq!(peer.endpoint.udp_port, Port::new(40404));
        assert!(logs.is_empty());
    }
}
