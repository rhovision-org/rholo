//! Consumer for `spec/conformance/join_cleanup.jsonl`.
//!
//! The Rust finite model emits the corpus; this test checks the committed bytes are exactly that
//! emission, that each line is valid JSON with the expected abstract-state shape, and that every
//! committed trace re-checks against the model. The Lean side is
//! `spec/Rchain/JoinCleanupCheck.lean`.

use rchain_rspace::join_cleanup_model::{builtin_traces, render_corpus};

const CORPUS: &str = include_str!("../../spec/conformance/join_cleanup.jsonl");

#[test]
fn join_cleanup_corpus_matches_the_model_and_has_the_expected_shape() {
    assert_eq!(
        render_corpus().expect("render finite-model corpus"),
        CORPUS,
        "spec/conformance/join_cleanup.jsonl is stale; re-run the emit_join_cleanup_corpus example"
    );

    let traces = builtin_traces().expect("builtin traces");
    assert_eq!(traces.len(), CORPUS.lines().count());

    for line in CORPUS.lines() {
        let value: serde_json::Value = serde_json::from_str(line).expect("valid JSONL line");
        assert!(value.get("name").and_then(|v| v.as_str()).is_some());
        assert!(matches!(
            value.get("mode").and_then(|v| v.as_str()),
            Some("preserve") | Some("legacy")
        ));
        assert!(value.get("initial").is_some());
        assert!(value
            .get("steps")
            .and_then(|v| v.as_array())
            .is_some_and(|s| !s.is_empty()));
        for step in value["steps"].as_array().unwrap() {
            assert!(step.get("command").is_some());
            assert!(step.get("selection").is_some());
            assert!(step.get("events").is_some());
            assert!(step.get("successor").is_some());
        }
    }

    for trace in &traces {
        trace
            .check()
            .expect("committed trace must re-check against the model");
    }
}
