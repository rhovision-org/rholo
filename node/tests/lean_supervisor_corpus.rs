//! Law 131's `supervisor` layer — the fallback decisions the model and the node share.
//!
//! `spec/conformance/supervisor.tsv` is emitted by `lake exe rchain-corpus --layer supervisor` from
//! `Rchain/Corpus.lean`'s `supervisorCases` (`Rchain/Supervisor.lean`, Law 131). Each row is one
//! decision: below the fallback bound the next action is `tick`; at or above it the action is the
//! fallback (`retry`, `retire`, `reset`, or the loud `halt`); and a refusal after the episode's one
//! automatic reset is chosen as the loud halt (`chosenFallback`).
//!
//! The Rust side is `rchain_casper::engine::supervisor`: the same bounds, escalation rule and
//! action. A disagreement here means the node and the law disagree about when a stalled validator
//! falls back or escalates, which is exactly the silent-stoppage boundary Law 131 exists to fix.

use rchain_casper::engine::supervisor::{
    action, refusal_fallback_name, Fallback, RETIRE_BOUND_TICKS,
};

const SUPERVISOR_CASES: usize = 12;

#[test]
fn the_node_agrees_with_the_model_on_every_supervisor_decision() {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../spec/conformance/supervisor.tsv");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "read {}: {e}\n(run tools/emit-lean-corpus.sh)",
            path.display()
        )
    });

    assert_eq!(
        RETIRE_BOUND_TICKS, 30,
        "the retire bound is the own-record reconciler's OWN_RECORD_ATTEMPTS"
    );

    let mut cases = 0usize;
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let columns: Vec<&str> = line.split('\t').collect();
        assert_eq!(
            columns.len(),
            6,
            "corpus line {}: expected 6 columns, got {}",
            i + 1,
            columns.len()
        );
        assert_eq!(
            columns[0],
            "supervisor",
            "corpus line {}: unexpected layer {:?}",
            i + 1,
            columns[0]
        );
        let reset_used = match columns[2] {
            "true" => true,
            "false" => false,
            other => panic!("corpus line {}: resetUsed {other:?}", i + 1),
        };
        let fallback = Fallback::parse(columns[4])
            .unwrap_or_else(|| panic!("corpus line {}: fallback {:?}", i + 1, columns[4]));
        let expected = columns[5];

        let got = match columns[1] {
            "step" => {
                let stall: u64 = columns[3].parse().expect("the stall ticks");
                action(reset_used, stall, fallback)
            }
            "refuse" => refusal_fallback_name(reset_used, fallback),
            other => panic!("corpus line {}: kind {other:?}", i + 1),
        };
        assert_eq!(
            got,
            expected,
            "line {}: {} resetUsed={} stall={} fallback={} — the node says {:?}, the Lean model \
             says {:?} (spec/conformance/supervisor.tsv, law 131). A disagreement here is the \
             fallback bound or the one-reset escalation boundary.",
            i + 1,
            columns[1],
            reset_used,
            columns[3],
            columns[4],
            got,
            expected
        );
        cases += 1;
    }

    assert_eq!(
        cases, SUPERVISOR_CASES,
        "the corpus carries {SUPERVISOR_CASES} cases (Rchain/Corpus.lean's supervisorCaseCount); \
         {cases} were read"
    );
}
