//! Pure observed-endpoint evidence and decision policy (issue #769 follow-up).
//!
//! Peers observe the source address of the authenticated connection a node opened to them and
//! report it through the read-only `ObserveEndpoint` RPC. That is **evidence of the outbound source
//! address, not proof of inbound reachability**, and distinct self-signed peer ids are cheap, so
//! this module deliberately treats it as an availability heuristic rather than a Byzantine quorum:
//!
//! - an observation is eligible only as an IP literal in the same family and locality class
//!   (`is_local_address`) as the current host, with no unspecified/multicast/broadcast/link-local
//!   address;
//! - a candidate needs at least [`MIN_AGREEING_OBSERVERS`] distinct agreeing ids and a strict
//!   majority of the fixed sample, with strictly more agreeing than dissenting valid responses;
//! - confirmation takes [`CONFIRMATION_ROUNDS`] consecutive fresh rounds with the same candidate
//!   and the same local epoch;
//! - adoption in place still requires the node's own external probe to corroborate the candidate.
//!   When the probe is unavailable the controller holds and logs; peer-only adoption is not allowed;
//! - a probe-only change falls back to the #769 restart path only after two consecutive probe
//!   readings and with no peer disagreement.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::rp::handle_messages::is_local_address;

/// Minimum distinct proven peer ids that must agree before a candidate can be considered.
pub const MIN_AGREEING_OBSERVERS: usize = 3;
/// Largest fixed peer sample one observation round may query.
pub const MAX_OBSERVATION_SAMPLE: usize = 8;
/// Consecutive fresh rounds with the same candidate required before adoption.
pub const CONFIRMATION_ROUNDS: u32 = 2;
/// Observation rounds to wait after an adoption before another adoption is allowed.
pub const DEFAULT_COOLDOWN_ROUNDS: u64 = 10;
/// How many observation rounds an external-probe reading stays fresh enough to corroborate.
pub const PROBE_FRESH_ROUNDS: u64 = 5;

/// One peer's answer to the observation request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObservationOutcome {
    /// The peer reported a source IP.
    Valid(IpAddr),
    /// The peer is an older build without the RPC or returned no usable address.
    Unsupported,
    /// Timeout, transport error or no address available.
    Unavailable,
    /// The reply was malformed, had both/neither address family, or wrong lengths.
    Malformed,
}

/// The observations gathered in one round.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObservationRound {
    /// Number of distinct peers selected before any answer arrived. This is the fixed denominator;
    /// timeouts/unsupported/malformed replies stay in it and cannot shrink it.
    pub sample_size: usize,
    /// `(proven peer id, outcome)` pairs. Duplicate ids are counted once.
    pub outcomes: Vec<(String, ObservationOutcome)>,
}

/// Result of removing IPv4-mapped IPv6 and scope ambiguity.
pub fn canonical_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(v4) => IpAddr::V4(v4),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
    }
}

/// Decode the wire `ObservedEndpoint.observed` oneof, enforcing exact lengths.
pub fn decode_wire_ip(ipv4: Option<&[u8]>, ipv6: Option<&[u8]>) -> Option<IpAddr> {
    match (ipv4, ipv6) {
        (Some(bytes), None) => {
            let octets: [u8; 4] = bytes.try_into().ok()?;
            Some(IpAddr::V4(Ipv4Addr::from(octets)))
        }
        (None, Some(bytes)) => {
            let octets: [u8; 16] = bytes.try_into().ok()?;
            Some(canonical_ip(IpAddr::V6(Ipv6Addr::from(octets))))
        }
        _ => None,
    }
}

/// Whether an observed address is a usable unicast literal (before family/class checks).
pub fn is_usable_unicast(ip: IpAddr) -> bool {
    match canonical_ip(ip) {
        IpAddr::V4(v4) => {
            !(v4.is_unspecified() || v4.is_multicast() || v4.is_broadcast() || v4.is_link_local())
        }
        IpAddr::V6(v6) => !(v6.is_unspecified() || v6.is_multicast() || v6.is_unicast_link_local()),
    }
}

/// Why an observed host was rejected before voting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObservationReject {
    CurrentNotIpLiteral(String),
    UnusableAddress,
    FamilyMismatch,
    LocalityMismatch,
}

/// Validate an observed IP against the current advertised host.
///
/// The current host must be an IP literal: the `localhost` fallback cannot be peer-adopted. The
/// observed address must stay in the same family and the same locality class as the current host,
/// so no peer round can flip `check_peer_on_same_network` or downgrade a public node private.
pub fn validate_observed_ip(
    current_host: &str,
    observed: IpAddr,
) -> Result<IpAddr, ObservationReject> {
    let current: IpAddr = current_host
        .parse()
        .map_err(|_| ObservationReject::CurrentNotIpLiteral(current_host.to_string()))?;
    let current = canonical_ip(current);
    let observed = canonical_ip(observed);
    if !is_usable_unicast(observed) {
        return Err(ObservationReject::UnusableAddress);
    }
    if current.is_ipv4() != observed.is_ipv4() {
        return Err(ObservationReject::FamilyMismatch);
    }
    if is_local_address(&current.to_string()) != is_local_address(&observed.to_string()) {
        return Err(ObservationReject::LocalityMismatch);
    }
    Ok(observed)
}

/// Outcome of evaluating one observation round.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConsensusOutcome {
    Candidate {
        host: IpAddr,
        agreeing: usize,
        sample_size: usize,
    },
    Unchanged {
        host: IpAddr,
        agreeing: usize,
        sample_size: usize,
    },
    Held(ConsensusHold),
}

/// Why a round did not produce a usable candidate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConsensusHold {
    CurrentNotIpLiteral(String),
    SampleTooSmall { sample_size: usize },
    SampleTooLarge { sample_size: usize },
    NoValidObservations,
    InvalidObserved { rejected: usize },
    InsufficientQuorum { agreeing: usize, sample_size: usize },
    NotStrictMajority { agreeing: usize, sample_size: usize },
    Dissent { agreeing: usize, dissent: usize },
}

/// Validate and tally one round. Duplicate peer ids count once; malformed/rejected answers never
/// count as agreement and the fixed `sample_size` stays the denominator.
pub fn evaluate_observations(current_host: &str, round: &ObservationRound) -> ConsensusOutcome {
    if round.sample_size > MAX_OBSERVATION_SAMPLE {
        return ConsensusOutcome::Held(ConsensusHold::SampleTooLarge {
            sample_size: round.sample_size,
        });
    }
    if round.sample_size < MIN_AGREEING_OBSERVERS {
        return ConsensusOutcome::Held(ConsensusHold::SampleTooSmall {
            sample_size: round.sample_size,
        });
    }
    let current: IpAddr = match current_host.parse() {
        Ok(ip) => canonical_ip(ip),
        Err(_) => {
            return ConsensusOutcome::Held(ConsensusHold::CurrentNotIpLiteral(
                current_host.to_string(),
            ))
        }
    };

    let mut by_id: BTreeMap<&str, &ObservationOutcome> = BTreeMap::new();
    for (id, outcome) in &round.outcomes {
        by_id.entry(id.as_str()).or_insert(outcome);
    }
    let mut counts: BTreeMap<IpAddr, usize> = BTreeMap::new();
    let mut valid = 0usize;
    let mut rejected = 0usize;
    for outcome in by_id.values() {
        if let ObservationOutcome::Valid(ip) = outcome {
            match validate_observed_ip(current_host, *ip) {
                Ok(host) => {
                    *counts.entry(host).or_default() += 1;
                    valid += 1;
                }
                Err(_) => rejected += 1,
            }
        }
    }
    if valid == 0 {
        return ConsensusOutcome::Held(if rejected > 0 {
            ConsensusHold::InvalidObserved { rejected }
        } else {
            ConsensusHold::NoValidObservations
        });
    }

    let (top_host, agreeing) = counts
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
        .map(|(host, count)| (*host, *count))
        .unwrap_or((current, 0));
    let dissent = valid - agreeing;
    if agreeing < MIN_AGREEING_OBSERVERS {
        return ConsensusOutcome::Held(ConsensusHold::InsufficientQuorum {
            agreeing,
            sample_size: round.sample_size,
        });
    }
    if agreeing * 2 <= round.sample_size {
        return ConsensusOutcome::Held(ConsensusHold::NotStrictMajority {
            agreeing,
            sample_size: round.sample_size,
        });
    }
    if agreeing <= dissent {
        return ConsensusOutcome::Held(ConsensusHold::Dissent { agreeing, dissent });
    }
    if top_host == current {
        ConsensusOutcome::Unchanged {
            host: top_host,
            agreeing,
            sample_size: round.sample_size,
        }
    } else {
        ConsensusOutcome::Candidate {
            host: top_host,
            agreeing,
            sample_size: round.sample_size,
        }
    }
}

/// Validated hosts observed in a round, for the controller's disagreement checks. Rejected,
/// malformed, unsupported and unavailable answers are omitted.
pub fn validated_observed_hosts(
    current_host: &str,
    round: &ObservationRound,
) -> Vec<(String, IpAddr)> {
    let mut by_id: BTreeMap<&str, &ObservationOutcome> = BTreeMap::new();
    for (id, outcome) in &round.outcomes {
        by_id.entry(id.as_str()).or_insert(outcome);
    }
    by_id
        .into_iter()
        .filter_map(|(id, outcome)| match outcome {
            ObservationOutcome::Valid(ip) => validate_observed_ip(current_host, *ip)
                .ok()
                .map(|host| (id.to_string(), host)),
            _ => None,
        })
        .collect()
}

/// The node's own external-address probe reading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExternalProbe {
    Unavailable,
    Found { host: String, source: String },
}

/// A policy decision for one maintenance round.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PolicyDecision {
    Idle,
    AdoptInPlace {
        old_host: String,
        new_host: IpAddr,
        epoch: u64,
        agreeing: usize,
        probe_source: String,
    },
    RequestRestart {
        host: String,
    },
    Hold(PolicyHold),
}

/// Why a round was held without changing anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PolicyHold {
    Observation(ConsensusHold),
    ProbeUnavailable {
        observed: Option<IpAddr>,
    },
    ProbeDisagreement {
        observed: Option<IpAddr>,
        probe_host: String,
    },
    AwaitingConfirmation {
        candidate: IpAddr,
        rounds: u32,
        required: u32,
    },
    AwaitingProbeConfirmation {
        host: String,
        rounds: u32,
        required: u32,
    },
    Cooldown {
        remaining_rounds: u64,
    },
}

#[derive(Clone, Debug)]
struct PendingObservation {
    host: IpAddr,
    rounds: u32,
    epoch: u64,
}

#[derive(Clone, Debug)]
struct PendingProbe {
    host: String,
    rounds: u32,
}

/// Stateful but clock-free policy, driven by explicit round numbers and injected intervals.
#[derive(Clone, Debug)]
pub struct EndpointPolicy {
    confirmation_rounds: u32,
    cooldown_rounds: u64,
    probe_fresh_rounds: u64,
    pending_observation: Option<PendingObservation>,
    pending_probe: Option<PendingProbe>,
    last_adoption_round: Option<u64>,
    last_probe: Option<(ExternalProbe, u64)>,
}

impl Default for EndpointPolicy {
    fn default() -> Self {
        EndpointPolicy {
            confirmation_rounds: CONFIRMATION_ROUNDS,
            cooldown_rounds: DEFAULT_COOLDOWN_ROUNDS,
            probe_fresh_rounds: PROBE_FRESH_ROUNDS,
            pending_observation: None,
            pending_probe: None,
            last_adoption_round: None,
            last_probe: None,
        }
    }
}

impl EndpointPolicy {
    pub fn new() -> Self {
        Self::default()
    }

    /// Test/configuration hook: shrink or change the confirmation/cooldown windows.
    pub fn with_windows(
        confirmation_rounds: u32,
        cooldown_rounds: u64,
        probe_fresh_rounds: u64,
    ) -> Self {
        EndpointPolicy {
            confirmation_rounds: confirmation_rounds.max(1),
            cooldown_rounds,
            probe_fresh_rounds,
            ..Self::default()
        }
    }

    fn fresh_probe(&self, round: u64) -> Option<&ExternalProbe> {
        self.last_probe
            .as_ref()
            .filter(|(_, at)| round.saturating_sub(*at) <= self.probe_fresh_rounds)
            .map(|(probe, _)| probe)
    }

    /// Evaluate one maintenance round.
    ///
    /// `probe_update` is `Some` only on rounds where a fresh external probe completed; observation
    /// rounds between probes pass `None`. `epoch` must be the local epoch captured before the
    /// round's queries; an epoch change resets pending confirmation.
    pub fn decide(
        &mut self,
        round: u64,
        current_host: &str,
        epoch: u64,
        observations: &ObservationRound,
        probe_update: Option<ExternalProbe>,
    ) -> PolicyDecision {
        if let Some(probe) = probe_update.clone() {
            self.last_probe = Some((probe, round));
        }
        if self
            .pending_observation
            .as_ref()
            .is_some_and(|pending| pending.epoch != epoch)
        {
            self.pending_observation = None;
        }

        let consensus = evaluate_observations(current_host, observations);
        let valid_hosts = validated_observed_hosts(current_host, observations);
        let fresh_probe = self.fresh_probe(round).cloned();

        match consensus {
            ConsensusOutcome::Candidate {
                host: candidate,
                agreeing,
                ..
            } => {
                // A candidate is only actionable with fresh external-probe corroboration.
                match fresh_probe {
                    Some(ExternalProbe::Found {
                        host: probe_host,
                        source,
                    }) => {
                        if canonical_host_str(&probe_host) != Some(candidate) {
                            self.pending_observation = None;
                            self.pending_probe = None;
                            return PolicyDecision::Hold(PolicyHold::ProbeDisagreement {
                                observed: Some(candidate),
                                probe_host,
                            });
                        }
                        let rounds = match &mut self.pending_observation {
                            Some(pending) if pending.host == candidate => {
                                pending.rounds += 1;
                                pending.rounds
                            }
                            _ => {
                                self.pending_observation = Some(PendingObservation {
                                    host: candidate,
                                    rounds: 1,
                                    epoch,
                                });
                                1
                            }
                        };
                        self.pending_probe = None;
                        if rounds < self.confirmation_rounds {
                            return PolicyDecision::Hold(PolicyHold::AwaitingConfirmation {
                                candidate,
                                rounds,
                                required: self.confirmation_rounds,
                            });
                        }
                        if let Some(last) = self.last_adoption_round {
                            if round < last.saturating_add(self.cooldown_rounds) {
                                let remaining = last
                                    .saturating_add(self.cooldown_rounds)
                                    .saturating_sub(round);
                                self.pending_observation = None;
                                return PolicyDecision::Hold(PolicyHold::Cooldown {
                                    remaining_rounds: remaining,
                                });
                            }
                        }
                        self.pending_observation = None;
                        self.last_adoption_round = Some(round);
                        PolicyDecision::AdoptInPlace {
                            old_host: current_host.to_string(),
                            new_host: candidate,
                            epoch,
                            agreeing,
                            probe_source: source,
                        }
                    }
                    Some(ExternalProbe::Unavailable) | None => {
                        self.pending_observation = None;
                        self.pending_probe = None;
                        PolicyDecision::Hold(PolicyHold::ProbeUnavailable {
                            observed: Some(candidate),
                        })
                    }
                }
            }
            ConsensusOutcome::Unchanged { host, .. } => match fresh_probe {
                Some(ExternalProbe::Found {
                    host: probe_host, ..
                }) if canonical_host_str(&probe_host) != Some(host) => {
                    self.pending_observation = None;
                    self.pending_probe = None;
                    PolicyDecision::Hold(PolicyHold::ProbeDisagreement {
                        observed: Some(host),
                        probe_host,
                    })
                }
                _ => {
                    self.pending_observation = None;
                    self.pending_probe = None;
                    PolicyDecision::Idle
                }
            },
            ConsensusOutcome::Held(reason) => {
                self.pending_observation = None;
                let probe_found = match &fresh_probe {
                    Some(ExternalProbe::Found { host, source }) => {
                        Some((host.clone(), source.clone(), canonical_host_str(host)))
                    }
                    _ => None,
                };
                if let Some((probe_host, _, probe_ip)) = probe_found {
                    if let Some(probe_ip) = probe_ip {
                        if valid_hosts
                            .iter()
                            .any(|(_, observed)| *observed != probe_ip)
                        {
                            let observed = valid_hosts
                                .first()
                                .map(|(_, host)| *host)
                                .filter(|host| *host != probe_ip);
                            self.pending_probe = None;
                            return PolicyDecision::Hold(PolicyHold::ProbeDisagreement {
                                observed,
                                probe_host,
                            });
                        }
                        if current_host
                            .parse::<IpAddr>()
                            .ok()
                            .map(canonical_ip)
                            .is_some_and(|current| current == probe_ip)
                        {
                            self.pending_probe = None;
                            return PolicyDecision::Hold(PolicyHold::Observation(reason));
                        }
                    }
                    // Only a fresh probe round advances the probe-confirmation streak; observation
                    // rounds in between keep it without resetting it.
                    if let Some(ExternalProbe::Found {
                        host: update_host, ..
                    }) = probe_update.as_ref()
                    {
                        let update_host = update_host.clone();
                        let rounds = match &mut self.pending_probe {
                            Some(pending) if same_host(&pending.host, &update_host) => {
                                pending.rounds += 1;
                                pending.rounds
                            }
                            _ => {
                                self.pending_probe = Some(PendingProbe {
                                    host: update_host.clone(),
                                    rounds: 1,
                                });
                                1
                            }
                        };
                        if rounds < self.confirmation_rounds {
                            return PolicyDecision::Hold(PolicyHold::AwaitingProbeConfirmation {
                                host: update_host,
                                rounds,
                                required: self.confirmation_rounds,
                            });
                        }
                        self.pending_probe = None;
                        return PolicyDecision::RequestRestart { host: update_host };
                    }
                    return PolicyDecision::Hold(PolicyHold::Observation(reason));
                }
                if matches!(probe_update.as_ref(), Some(ExternalProbe::Unavailable)) {
                    self.pending_probe = None;
                    return PolicyDecision::Hold(PolicyHold::ProbeUnavailable {
                        observed: valid_hosts.first().map(|(_, host)| *host),
                    });
                }
                if !matches!(fresh_probe, Some(ExternalProbe::Unavailable)) {
                    self.pending_probe = None;
                }
                PolicyDecision::Hold(PolicyHold::Observation(reason))
            }
        }
    }
}

fn canonical_host_str(host: &str) -> Option<IpAddr> {
    host.parse::<IpAddr>().ok().map(canonical_ip)
}

fn same_host(a: &str, b: &str) -> bool {
    match (canonical_host_str(a), canonical_host_str(b)) {
        (Some(a), Some(b)) => a == b,
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn round(sample_size: usize, outcomes: Vec<(&str, ObservationOutcome)>) -> ObservationRound {
        ObservationRound {
            sample_size,
            outcomes: outcomes
                .into_iter()
                .map(|(id, outcome)| (id.to_string(), outcome))
                .collect(),
        }
    }

    fn same3(host: &str) -> ObservationRound {
        round(
            3,
            vec![
                ("a", ObservationOutcome::Valid(ip(host))),
                ("b", ObservationOutcome::Valid(ip(host))),
                ("c", ObservationOutcome::Valid(ip(host))),
            ],
        )
    }

    #[test]
    fn wire_ip_decode_enforces_family_lengths_and_canonicalizes_mapped_ipv4() {
        assert_eq!(
            decode_wire_ip(Some(&[203, 0, 113, 7]), None),
            Some(ip("203.0.113.7"))
        );
        let mapped = IpAddr::V6("::ffff:203.0.113.7".parse().unwrap());
        let bytes = match mapped {
            IpAddr::V6(v6) => v6.octets(),
            _ => unreachable!(),
        };
        assert_eq!(
            decode_wire_ip(None, Some(&bytes)),
            Some(ip("203.0.113.7")),
            "IPv4-mapped IPv6 is canonicalized to IPv4"
        );
        assert_eq!(decode_wire_ip(Some(&[1, 2, 3]), None), None);
        assert_eq!(decode_wire_ip(None, Some(&[0u8; 15])), None);
        assert_eq!(
            decode_wire_ip(Some(&[1, 2, 3, 4]), Some(&[0u8; 16])),
            None,
            "both oneof arms is malformed"
        );
        assert_eq!(decode_wire_ip(None, None), None);
    }

    #[test]
    fn unusable_unicast_addresses_are_rejected() {
        for bad in [
            "0.0.0.0",
            "224.0.0.1",
            "255.255.255.255",
            "169.254.1.2",
            "::",
            "ff02::1",
            "fe80::1",
        ] {
            assert!(!is_usable_unicast(ip(bad)), "{bad} must not be observed");
        }
        assert!(is_usable_unicast(ip("203.0.113.7")));
        assert!(is_usable_unicast(ip("10.0.0.2")));
    }

    #[test]
    fn validation_keeps_family_and_locality_class() {
        assert_eq!(
            validate_observed_ip("203.0.113.10", ip("203.0.113.20")),
            Ok(ip("203.0.113.20"))
        );
        assert_eq!(
            validate_observed_ip("203.0.113.10", ip("10.0.0.2")),
            Err(ObservationReject::LocalityMismatch),
            "a public node may not be steered to a private address"
        );
        assert_eq!(
            validate_observed_ip("10.0.0.2", ip("203.0.113.10")),
            Err(ObservationReject::LocalityMismatch)
        );
        assert_eq!(
            validate_observed_ip("203.0.113.10", ip("2001:db8::1")),
            Err(ObservationReject::FamilyMismatch)
        );
        assert_eq!(
            validate_observed_ip("localhost", ip("203.0.113.10")),
            Err(ObservationReject::CurrentNotIpLiteral(
                "localhost".to_string()
            ))
        );
        assert_eq!(
            validate_observed_ip("203.0.113.10", ip("0.0.0.0")),
            Err(ObservationReject::UnusableAddress)
        );
    }

    #[test]
    fn candidate_needs_three_distinct_agreeing_peers_and_a_strict_majority() {
        assert_eq!(
            evaluate_observations("203.0.113.10", &same3("203.0.113.20")),
            ConsensusOutcome::Candidate {
                host: ip("203.0.113.20"),
                agreeing: 3,
                sample_size: 3
            }
        );

        let only_two = round(
            3,
            vec![
                ("a", ObservationOutcome::Valid(ip("203.0.113.20"))),
                ("b", ObservationOutcome::Valid(ip("203.0.113.20"))),
                ("c", ObservationOutcome::Unsupported),
            ],
        );
        assert!(matches!(
            evaluate_observations("203.0.113.10", &only_two),
            ConsensusOutcome::Held(ConsensusHold::InsufficientQuorum {
                agreeing: 2,
                sample_size: 3
            })
        ));

        // Duplicate ids do not multiply a vote: only two distinct ids agree here.
        let duplicate = round(
            3,
            vec![
                ("a", ObservationOutcome::Valid(ip("203.0.113.20"))),
                ("a", ObservationOutcome::Valid(ip("203.0.113.20"))),
                ("b", ObservationOutcome::Valid(ip("203.0.113.20"))),
            ],
        );
        assert!(matches!(
            evaluate_observations("203.0.113.10", &duplicate),
            ConsensusOutcome::Held(ConsensusHold::InsufficientQuorum { agreeing: 2, .. })
        ));

        // Fixed denominator: unsupported/timeouts stay in the sample and can deny a majority.
        let three_of_six = round(
            6,
            vec![
                ("a", ObservationOutcome::Valid(ip("203.0.113.20"))),
                ("b", ObservationOutcome::Valid(ip("203.0.113.20"))),
                ("c", ObservationOutcome::Valid(ip("203.0.113.20"))),
                ("d", ObservationOutcome::Unsupported),
                ("e", ObservationOutcome::Unavailable),
                ("f", ObservationOutcome::Malformed),
            ],
        );
        assert!(matches!(
            evaluate_observations("203.0.113.10", &three_of_six),
            ConsensusOutcome::Held(ConsensusHold::NotStrictMajority {
                agreeing: 3,
                sample_size: 6
            })
        ));

        // Three agreeing of four is a strict majority and survives one unusable answer.
        let three_of_four = round(
            4,
            vec![
                ("a", ObservationOutcome::Valid(ip("203.0.113.20"))),
                ("b", ObservationOutcome::Valid(ip("203.0.113.20"))),
                ("c", ObservationOutcome::Valid(ip("203.0.113.20"))),
                ("d", ObservationOutcome::Valid(ip("10.0.0.2"))),
            ],
        );
        assert!(matches!(
            evaluate_observations("203.0.113.10", &three_of_four),
            ConsensusOutcome::Candidate { agreeing: 3, .. }
        ));
    }

    #[test]
    fn small_samples_unusable_answers_and_unchanged_are_distinct() {
        assert_eq!(
            evaluate_observations(
                "203.0.113.10",
                &round(
                    2,
                    vec![("a", ObservationOutcome::Valid(ip("203.0.113.20")))]
                ),
            ),
            ConsensusOutcome::Held(ConsensusHold::SampleTooSmall { sample_size: 2 })
        );
        assert_eq!(
            evaluate_observations(
                "203.0.113.10",
                &round(
                    3,
                    vec![
                        ("a", ObservationOutcome::Unsupported),
                        ("b", ObservationOutcome::Unavailable),
                        ("c", ObservationOutcome::Malformed),
                    ],
                ),
            ),
            ConsensusOutcome::Held(ConsensusHold::NoValidObservations)
        );
        assert_eq!(
            evaluate_observations(
                "203.0.113.10",
                &round(
                    3,
                    vec![
                        ("a", ObservationOutcome::Valid(ip("0.0.0.0"))),
                        ("b", ObservationOutcome::Valid(ip("0.0.0.0"))),
                        ("c", ObservationOutcome::Valid(ip("0.0.0.0"))),
                    ],
                ),
            ),
            ConsensusOutcome::Held(ConsensusHold::InvalidObserved { rejected: 3 })
        );
        assert_eq!(
            evaluate_observations("203.0.113.10", &same3("203.0.113.10")),
            ConsensusOutcome::Unchanged {
                host: ip("203.0.113.10"),
                agreeing: 3,
                sample_size: 3
            }
        );
    }

    #[test]
    fn policy_adopts_in_place_only_after_two_rounds_with_probe_corroboration() {
        let mut policy = EndpointPolicy::with_windows(2, 10, 5);
        let obs = same3("203.0.113.20");
        let probe = ExternalProbe::Found {
            source: "AmazonAWS service".to_string(),
            host: "203.0.113.20".to_string(),
        };
        assert!(matches!(
            policy.decide(1, "203.0.113.10", 0, &obs, Some(probe.clone())),
            PolicyDecision::Hold(PolicyHold::AwaitingConfirmation {
                candidate,
                rounds: 1,
                required: 2
            }) if candidate == ip("203.0.113.20")
        ));
        let decision = policy.decide(2, "203.0.113.10", 0, &obs, None);
        assert!(matches!(
            decision,
            PolicyDecision::AdoptInPlace {
                new_host,
                epoch: 0,
                agreeing: 3,
                ..
            } if new_host == ip("203.0.113.20")
        ));
    }

    #[test]
    fn policy_holds_on_unavailable_or_disagreeing_probe() {
        let mut policy = EndpointPolicy::with_windows(2, 10, 5);
        let obs = same3("203.0.113.20");
        assert!(matches!(
            policy.decide(1, "203.0.113.10", 0, &obs, Some(ExternalProbe::Unavailable)),
            PolicyDecision::Hold(PolicyHold::ProbeUnavailable {
                observed: Some(host)
            }) if host == ip("203.0.113.20")
        ));
        assert!(matches!(
            policy.decide(
                2,
                "203.0.113.10",
                0,
                &obs,
                Some(ExternalProbe::Found {
                    source: "AmazonAWS service".to_string(),
                    host: "203.0.113.10".to_string(),
                }),
            ),
            PolicyDecision::Hold(PolicyHold::ProbeDisagreement {
                observed: Some(_),
                ..
            })
        ));
    }

    #[test]
    fn policy_probe_only_fallback_requires_two_probe_rounds_and_no_peer_disagreement() {
        let mut policy = EndpointPolicy::with_windows(2, 10, 5);
        let no_obs = round(
            3,
            vec![
                ("a", ObservationOutcome::Unsupported),
                ("b", ObservationOutcome::Unsupported),
                ("c", ObservationOutcome::Unsupported),
            ],
        );
        let probe = ExternalProbe::Found {
            source: "AmazonAWS service".to_string(),
            host: "203.0.113.20".to_string(),
        };
        assert!(matches!(
            policy.decide(1, "203.0.113.10", 0, &no_obs, Some(probe.clone())),
            PolicyDecision::Hold(PolicyHold::AwaitingProbeConfirmation { rounds: 1, .. })
        ));
        assert_eq!(
            policy.decide(2, "203.0.113.10", 0, &no_obs, Some(probe.clone())),
            PolicyDecision::RequestRestart {
                host: "203.0.113.20".to_string()
            }
        );

        // A valid peer still seeing the current host suppresses the fallback restart.
        let mut policy = EndpointPolicy::with_windows(2, 10, 5);
        let sees_current = round(
            3,
            vec![
                ("a", ObservationOutcome::Valid(ip("203.0.113.10"))),
                ("b", ObservationOutcome::Unsupported),
                ("c", ObservationOutcome::Unsupported),
            ],
        );
        assert!(matches!(
            policy.decide(1, "203.0.113.10", 0, &sees_current, Some(probe.clone())),
            PolicyDecision::Hold(PolicyHold::ProbeDisagreement { .. })
        ));
        assert!(matches!(
            policy.decide(2, "203.0.113.10", 0, &sees_current, Some(probe)),
            PolicyDecision::Hold(PolicyHold::ProbeDisagreement { .. })
        ));
    }

    #[test]
    fn policy_epoch_change_and_cooldown_prevent_late_or_rapid_adoption() {
        let mut policy = EndpointPolicy::with_windows(2, 3, 5);
        let obs = same3("203.0.113.20");
        let probe = ExternalProbe::Found {
            source: "AmazonAWS service".to_string(),
            host: "203.0.113.20".to_string(),
        };
        assert!(matches!(
            policy.decide(1, "203.0.113.10", 0, &obs, Some(probe.clone())),
            PolicyDecision::Hold(PolicyHold::AwaitingConfirmation { .. })
        ));
        // An epoch change resets pending confirmation.
        assert!(matches!(
            policy.decide(2, "203.0.113.10", 1, &obs, None),
            PolicyDecision::Hold(PolicyHold::AwaitingConfirmation { rounds: 1, .. })
        ));
        assert!(matches!(
            policy.decide(3, "203.0.113.10", 1, &obs, None),
            PolicyDecision::AdoptInPlace { epoch: 1, .. }
        ));

        // Adopted at round 3 with a 3-round cooldown: round 4 is held.
        let next = same3("203.0.113.30");
        let next_probe = ExternalProbe::Found {
            source: "AmazonAWS service".to_string(),
            host: "203.0.113.30".to_string(),
        };
        assert!(matches!(
            policy.decide(4, "203.0.113.20", 2, &next, Some(next_probe.clone())),
            PolicyDecision::Hold(PolicyHold::AwaitingConfirmation { .. })
        ));
        assert!(matches!(
            policy.decide(5, "203.0.113.20", 2, &next, None),
            PolicyDecision::Hold(PolicyHold::Cooldown {
                remaining_rounds: 1
            })
        ));
        assert!(matches!(
            policy.decide(6, "203.0.113.20", 2, &next, Some(next_probe.clone())),
            PolicyDecision::Hold(PolicyHold::AwaitingConfirmation { .. })
        ));
        assert!(matches!(
            policy.decide(7, "203.0.113.20", 2, &next, None),
            PolicyDecision::AdoptInPlace { new_host, .. } if new_host == ip("203.0.113.30")
        ));
    }
}
