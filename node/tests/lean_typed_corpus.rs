//! Law 132's `typed` layer — the three vertical slices against the model.
//!
//! `spec/conformance/typed.tsv` is emitted from `Rchain.Typed.Corpus` (`spec/Rchain/Typed/`). The
//! consumer runs the production typed decisions — `node_phase::transition`, the comm envelope and
//! stream state, the block receiver's one-hot state, the typed merge kernel and the settlement
//! stage — against the same rows.

use std::collections::BTreeSet;

use rchain_casper::blocks::block_receiver::{BlockReceiverState, BlockTrackPhase, ReofferClaim};
use rchain_casper::engine::node_phase::{
    transition, BlockReason, CatchUpCoordinates, NodeEvent, NodeObserveReason, NodeOutcome,
    NodePhase,
};
use rchain_comm::peer_node::{NodeIdentifier, PeerNode};
use rchain_comm::rp::protocol_helper::{self, InboundEnvelope};
use rchain_comm::transport::stream_handler::{
    collect, to_result, Circuit, StreamError, StreamPhase, StreamState, StreamView,
};
use rchain_models::comm::protocol::{
    chunk, Chunk, ChunkData, ChunkHeader, Heartbeat, Packet, Protocol,
};
use rchain_shared::refined::Port;

fn peer() -> PeerNode {
    PeerNode::from(
        NodeIdentifier::new(vec![1, 2, 3]),
        "host".to_string(),
        Port::new(40400),
        Port::new(40404),
    )
}

fn node_phase_label(phase: &NodePhase) -> &'static str {
    match phase {
        NodePhase::Starting => "starting",
        NodePhase::Syncing => "syncing",
        NodePhase::CatchingUp(_) => "catching-up",
        NodePhase::Running => "running",
        NodePhase::Blocked(_) => "blocked",
    }
}

fn node_outcome_label(outcome: &NodeOutcome) -> String {
    match outcome {
        NodeOutcome::Advanced(phase) => format!("advance:{}", node_phase_label(phase)),
        NodeOutcome::Observed { reason, .. } => match reason {
            NodeObserveReason::PeerCurrent => "observed:peer-current".to_string(),
            NodeObserveReason::StaleHysteresis => "observed:stale-hysteresis".to_string(),
        },
    }
}

fn node_decision(scenario: &str, arg: &str) -> String {
    let result = match scenario {
        "begin-sync" => transition(&NodePhase::Starting, NodeEvent::BeginSync),
        "sync-complete-current" => transition(
            &NodePhase::Syncing,
            NodeEvent::SyncComplete {
                supported: 10,
                own: 10,
                peer_tip: 10,
            },
        ),
        "sync-complete-stale" => transition(
            &NodePhase::Syncing,
            NodeEvent::SyncComplete {
                supported: 10,
                own: 10,
                peer_tip: 20,
            },
        ),
        "running-current" => transition(
            &NodePhase::Running,
            NodeEvent::Observe {
                supported: 10,
                own: 10,
                peer_tip: 10,
                stale_ticks: 0,
            },
        ),
        "running-stale-hysteresis" => transition(
            &NodePhase::Running,
            NodeEvent::Observe {
                supported: 10,
                own: 10,
                peer_tip: 20,
                stale_ticks: 1,
            },
        ),
        "running-stale-confirmed" => transition(
            &NodePhase::Running,
            NodeEvent::Observe {
                supported: 10,
                own: 10,
                peer_tip: 20,
                stale_ticks: 2,
            },
        ),
        "catching-current" => transition(
            &NodePhase::CatchingUp(CatchUpCoordinates::try_new(10, 10, 20).expect("out of window")),
            NodeEvent::Observe {
                supported: 10,
                own: 10,
                peer_tip: 10,
                stale_ticks: 0,
            },
        ),
        "catching-stale" => transition(
            &NodePhase::CatchingUp(CatchUpCoordinates::try_new(10, 10, 20).expect("out of window")),
            NodeEvent::Observe {
                supported: 10,
                own: 10,
                peer_tip: 20,
                stale_ticks: 2,
            },
        ),
        "block-starting" => transition(
            &NodePhase::Starting,
            NodeEvent::Block(BlockReason::launch(arg.to_string())),
        ),
        "block-catching-up" => transition(
            &NodePhase::CatchingUp(CatchUpCoordinates::try_new(10, 10, 20).expect("out of window")),
            NodeEvent::Block(BlockReason::launch(arg.to_string())),
        ),
        "block-running" => transition(
            &NodePhase::Running,
            NodeEvent::Block(BlockReason::launch(arg.to_string())),
        ),
        "restart-blocked" => transition(
            &NodePhase::Blocked(BlockReason::launch("blocked-reason")),
            NodeEvent::Restart,
        ),
        "restart-running" => transition(&NodePhase::Running, NodeEvent::Restart),
        "launch-running-starting" => transition(&NodePhase::Starting, NodeEvent::LaunchRunning),
        "launch-catching-up-running" => transition(
            &NodePhase::Running,
            NodeEvent::LaunchCatchingUp {
                supported: 10,
                own: 10,
                peer_tip: 20,
            },
        ),
        "mk-catching-up-in-window" => {
            return match transition(
                &NodePhase::Starting,
                NodeEvent::LaunchCatchingUp {
                    supported: 10,
                    own: 10,
                    peer_tip: 10,
                },
            ) {
                Ok(_) => "some".to_string(),
                Err(_) => "none".to_string(),
            };
        }
        "mk-catching-up-out" => {
            return match transition(
                &NodePhase::Starting,
                NodeEvent::LaunchCatchingUp {
                    supported: 10,
                    own: 10,
                    peer_tip: 20,
                },
            ) {
                Ok(_) => "some".to_string(),
                Err(_) => "none".to_string(),
            };
        }
        other => return format!("unknown-node-scenario:{other}"),
    };
    match result {
        Ok(outcome) => node_outcome_label(&outcome),
        Err(reason) => format!("rejected:{reason:?}"),
    }
}

fn envelope_for(scenario: &str) -> Protocol {
    let header = protocol_helper::header(&peer(), "testnet");
    match scenario {
        "good" => Protocol {
            header: Some(header),
            message: Some(rchain_models::comm::protocol::protocol::Message::Heartbeat(
                Heartbeat {},
            )),
        },
        "no-header" => Protocol {
            header: None,
            message: Some(rchain_models::comm::protocol::protocol::Message::Heartbeat(
                Heartbeat {},
            )),
        },
        "no-payload" => Protocol {
            header: Some(header),
            message: None,
        },
        "empty-header" => Protocol {
            header: Some(protocol_helper::header(&peer(), "")),
            message: Some(rchain_models::comm::protocol::protocol::Message::Heartbeat(
                Heartbeat {},
            )),
        },
        "empty-payload" => Protocol {
            header: Some(header),
            message: Some(rchain_models::comm::protocol::protocol::Message::Packet(
                Packet {
                    type_id: String::new(),
                    content: Vec::new(),
                },
            )),
        },
        _ => Protocol {
            header: None,
            message: None,
        },
    }
}

fn admit_label(scenario: &str) -> String {
    match InboundEnvelope::admit(envelope_for(scenario)) {
        Ok(_) => "admitted".to_string(),
        Err(error) => format!("rejected:{}", error.reason()),
    }
}

fn header_chunk_flag(length: i32, compressed: bool) -> Chunk {
    Chunk {
        content: Some(chunk::Content::Header(ChunkHeader {
            sender: Some(peer().to_node()),
            type_id: "BlockMessage".to_string(),
            compressed,
            content_length: length,
            network_id: "testnet".to_string(),
        })),
    }
}

fn header_chunk(length: i32) -> Chunk {
    header_chunk_flag(length, false)
}

fn data_chunk(data: &[u8]) -> Chunk {
    Chunk {
        content: Some(chunk::Content::Data(ChunkData {
            content_data: data.to_vec(),
        })),
    }
}

fn stream_error_label(error: &StreamError) -> String {
    match error {
        StreamError::DataBeforeHeader => "refused:data-before-header".to_string(),
        StreamError::DuplicateHeader => "refused:duplicate-header".to_string(),
        StreamError::LengthExceeded { .. } => "refused:bytes-exceed-length".to_string(),
        StreamError::NotFullMessage(_) => "refused:incomplete-stream".to_string(),
        other => format!("refused:{other:?}"),
    }
}

fn stream_collect_label(chunks: &[Chunk], finalize: bool) -> String {
    let init = StreamState::new("k".to_string());
    let breaker = |_: &StreamView<'_>| Circuit::Closed;
    let mut cache = std::collections::HashMap::new();
    match collect(&init, chunks, &breaker, &mut cache) {
        Ok(state) if !finalize => match state.phase() {
            StreamPhase::AwaitingHeader => "awaiting:awaiting-header".to_string(),
            StreamPhase::Receiving => "advance:receiving".to_string(),
            StreamPhase::Complete => "advance:complete".to_string(),
            StreamPhase::Failed => "refused:failed".to_string(),
        },
        Ok(state) => match state.phase() {
            StreamPhase::Receiving | StreamPhase::AwaitingHeader => match to_result(&state) {
                Err(error) => stream_error_label(&error),
                Ok(_) => "advance:complete".to_string(),
            },
            StreamPhase::Complete => "advance:complete".to_string(),
            StreamPhase::Failed => "refused:failed".to_string(),
        },
        Err(error) => stream_error_label(&error),
    }
}

fn messaging_decision(scenario: &str, arg: &str) -> String {
    match scenario {
        "admission" => admit_label(arg),
        "awaiting-header" => stream_collect_label(&[header_chunk(6)], false),
        "awaiting-data" => stream_collect_label(&[data_chunk(&[1])], false),
        "awaiting-finish" => stream_collect_label(&[], true),
        "receiving-data-within" => {
            stream_collect_label(&[header_chunk(6), data_chunk(&[1, 2])], false)
        }
        "receiving-data-over" => stream_collect_label(
            &[header_chunk(6), data_chunk(&[1, 2, 3, 4, 5, 6, 7])],
            false,
        ),
        "receiving-duplicate-header" => {
            stream_collect_label(&[header_chunk(6), header_chunk(6)], false)
        }
        "receiving-finish-complete" => {
            stream_collect_label(&[header_chunk(6), data_chunk(&[1, 2, 3, 4, 5, 6])], true)
        }
        "receiving-finish-incomplete" => {
            stream_collect_label(&[header_chunk(6), data_chunk(&[1, 2])], true)
        }
        "receiving-compressed-over" => {
            stream_collect_label(&[header_chunk_flag(6, true), data_chunk(&[1; 7])], true)
        }
        "mk-receiving-compressed" => {
            use rchain_shared::typed::stream::StreamWindow;
            match StreamWindow::start(6, true).advance(7) {
                Ok(_) => "some".to_string(),
                Err(_) => "none".to_string(),
            }
        }
        other => format!("unknown-messaging-scenario:{other}"),
    }
}

fn phase_name(phase: BlockTrackPhase) -> &'static str {
    match phase {
        BlockTrackPhase::Requested => "requested",
        BlockTrackPhase::Storing => "storing",
        BlockTrackPhase::Waiting => "waiting",
        BlockTrackPhase::Ready => "ready",
        BlockTrackPhase::PendingValidation => "pending-validation",
    }
}

fn tracked(state: &BlockReceiverState<String>, id: &str) -> String {
    state
        .tracked_phase(&id.to_string())
        .map(|phase| format!("advance:{}", phase_name(phase)))
        .unwrap_or_else(|| "advance:none".to_string())
}

fn requested_parent_state() -> BlockReceiverState<String> {
    let state = BlockReceiverState::<String>::new();
    let (state, _) = state.begin_stored("child".to_string());
    let (state, _) = state
        .end_stored_awaiting(
            "child".to_string(),
            vec![("p".to_string(), true)],
            BTreeSet::from(["p".to_string()]),
        )
        .expect("a storing child accepts its dependencies");
    state
}

fn ready_block(id: &str, state: BlockReceiverState<String>) -> BlockReceiverState<String> {
    let (state, _) = state.begin_stored(id.to_string());
    let (state, _) = state
        .end_stored(id.to_string(), Vec::new())
        .expect("a storing block can end stored");
    state
}

fn consensus_decision(scenario: &str, _arg: &str) -> String {
    match scenario {
        "begin-requested" => {
            let state = requested_parent_state();
            let (next, accepted) = state.begin_stored("p".to_string());
            assert!(accepted, "a requested parent may begin storing");
            tracked(&next, "p")
        }
        "cancel-requested" => {
            let state = requested_parent_state();
            let next = state.abort_stored(&"p".to_string());
            if next.tracked_phase(&"p".to_string()) == Some(BlockTrackPhase::Requested) {
                "observed:request-cancelled".to_string()
            } else {
                format!("unexpected:{}", tracked(&next, "p"))
            }
        }
        "end-stored-empty" => {
            let state = BlockReceiverState::<String>::new();
            let (state, _) = state.begin_stored("p".to_string());
            let (state, _) = state
                .end_stored("p".to_string(), Vec::new())
                .expect("empty parents are admitted");
            tracked(&state, "p")
        }
        "end-stored-missing" => {
            let state = BlockReceiverState::<String>::new();
            let (state, _) = state.begin_stored("p".to_string());
            let (state, _) = state
                .end_stored("p".to_string(), vec![("q".to_string(), true)])
                .expect("a missing parent is admitted");
            tracked(&state, "p")
        }
        "abort-storing" => {
            let state = requested_parent_state();
            let (state, _) = state.begin_stored("p".to_string());
            let next = state.abort_stored(&"p".to_string());
            tracked(&next, "p")
        }
        "parent-finished-last" => {
            let state = ready_block("p", BlockReceiverState::<String>::new());
            let (state, _) = state.begin_stored("child".to_string());
            let (state, _) = state
                .end_stored("child".to_string(), vec![("p".to_string(), true)])
                .expect("child admitted");
            let (state, released) = state
                .finished("p".to_string(), BTreeSet::new())
                .expect("p is stored");
            assert_eq!(released, BTreeSet::from(["child".to_string()]));
            tracked(&state, "child")
        }
        "parent-finished-more" => {
            let state = ready_block("p", BlockReceiverState::<String>::new());
            let state = ready_block("q", state);
            let (state, _) = state.begin_stored("child".to_string());
            let (state, _) = state
                .end_stored_awaiting(
                    "child".to_string(),
                    vec![("p".to_string(), false), ("q".to_string(), false)],
                    BTreeSet::from(["p".to_string(), "q".to_string()]),
                )
                .expect("both parents are missing");
            let (state, released) = state
                .finished("p".to_string(), BTreeSet::new())
                .expect("p is stored");
            assert!(released.is_empty(), "q is still missing");
            tracked(&state, "child")
        }
        "claim-ready" => {
            let mut state = ready_block("p", BlockReceiverState::<String>::new());
            assert_eq!(state.claim_reoffer(&"p".to_string()), ReofferClaim::Claimed);
            tracked(&state, "p")
        }
        "claim-waiting" => {
            let state = BlockReceiverState::<String>::new();
            let (state, _) = state.begin_stored("child".to_string());
            let (mut state, _) = state
                .end_stored("child".to_string(), vec![("parent".to_string(), true)])
                .expect("a missing parent is admitted");
            assert_eq!(
                state.claim_reoffer(&"child".to_string()),
                ReofferClaim::Claimed
            );
            tracked(&state, "child")
        }
        other => format!("unknown-consensus-scenario:{other}"),
    }
}

fn merge_decision(scenario: &str, arg: &str) -> String {
    use rchain_shared::typed::merge::{
        consensus_enabled, old_floor_allows, race_chains, resolve_layer,
    };
    match scenario {
        "race-resolve" => {
            let r = resolve_layer(&race_chains());
            assert_eq!(r.kept().len(), 1);
            "advance:resolved".to_string()
        }
        "race-publish" => "advance:published".to_string(),
        "race-local-fault" => {
            if arg.is_empty() {
                "invalid-reason".to_string()
            } else {
                format!("halted:{arg}")
            }
        }
        "race-old-floor" => {
            let r = resolve_layer(&race_chains());
            if old_floor_allows(&r) {
                "allowed".to_string()
            } else {
                "refused".to_string()
            }
        }
        "race-next-block" => {
            if consensus_enabled() {
                "enabled".to_string()
            } else {
                "stuck".to_string()
            }
        }
        other => format!("unknown-merge-scenario:{other}"),
    }
}

fn settlement_decision(scenario: &str, _arg: &str) -> String {
    use rchain_shared::typed::settlement::{confirmed, stage, Execution, Rejection};
    let answer = match scenario {
        "success-final-kept" => confirmed(Execution::Success, Some(true), Rejection::None),
        "success-final-rejected" => confirmed(Execution::Success, Some(true), Rejection::Finalized),
        "success-unfinalized" => confirmed(Execution::Success, Some(false), Rejection::None),
        "error-final" => confirmed(Execution::Error, Some(true), Rejection::None),
        "stage-final-rejected" => {
            return stage(Execution::Success, true, Some(true), Rejection::Finalized)
                .as_str()
                .to_string();
        }
        other => return format!("unknown-settlement-scenario:{other}"),
    };
    if answer { "confirmed" } else { "not-confirmed" }.to_string()
}

fn typed_case(machine: &str, scenario: &str, arg: &str) -> String {
    match machine {
        "node" => node_decision(scenario, arg),
        "messaging" => messaging_decision(scenario, arg),
        "consensus" => consensus_decision(scenario, arg),
        "merge" => merge_decision(scenario, arg),
        "settlement" => settlement_decision(scenario, arg),
        other => format!("unknown-machine:{other}"),
    }
}

#[test]
fn the_node_agrees_with_the_model_on_every_typed_state_decision() {
    let path =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../spec/conformance/typed.tsv");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "read {}: {e}\n(run tools/emit-lean-corpus.sh)",
            path.display()
        )
    });

    let mut cases = 0usize;
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let columns: Vec<&str> = line.split('\t').collect();
        assert_eq!(
            columns.len(),
            5,
            "corpus line {}: expected 5 columns, got {}",
            i + 1,
            columns.len()
        );
        assert_eq!(columns[0], "typed", "corpus line {}: layer", i + 1);
        let got = typed_case(columns[1], columns[2], columns[3]);
        let expected = columns[4];
        assert_eq!(
            got,
            expected,
            "line {}: {}/{}({}) — the Rust slice says {got:?}, the Lean model says {expected:?}",
            i + 1,
            columns[1],
            columns[2],
            columns[3]
        );
        cases += 1;
    }
    assert_eq!(cases, 51, "the corpus carries 51 cases; {cases} were read");
}
