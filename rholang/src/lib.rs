#![forbid(unsafe_code)]
//! Faithful Rust port of the RChain rholang interpreter core.
//!
//! Mirrors `rholang/src/main/scala/coop/rchain/rholang/interpreter/`. This crate ports the
//! interpreter core: de Bruijn `Env`, capture-avoiding `Substitute`, the spatial matcher, gas
//! accounting, the parser + normalizer, the reducer, and the `RhoRuntime`/`ReplayRhoRuntime`
//! (`ReportingRuntime`) over the in-memory + LMDB tuple spaces.

pub mod accounting;
pub mod compiler;
pub mod contract_call;
pub mod dispatch;
pub mod env;
pub mod errors;
pub mod evaluate_result;
pub mod matcher;
pub mod merging;
#[cfg(feature = "namespace-protocol")]
pub mod namespace_protocol;
pub mod native_state;
pub mod normalizer;
pub mod outbox;
pub mod parser;
pub mod pos_liveness;
pub mod pretty_printer;
pub mod proc_ast;
pub mod read_path_census;
pub mod reduce;
pub mod registry;
pub mod reporting_runtime;
pub mod runtime;
pub mod scheduler;
pub mod storage;
pub mod storage_printer;
pub mod substitute;
pub mod system_processes;
pub mod util;
pub mod weak_map;
pub mod weak_sweep;

#[cfg(test)]
mod property_tests;
