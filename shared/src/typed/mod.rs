//! Pure, dependency-light state machines shared by the production cells.
//!
//! Law 132 puts the state shapes and total transition functions here so the effectful cells in
//! `casper`, `comm` and `node` are thin owners around one implementation. The modules in this
//! directory use only `std` and [`crate::typed_state`], which lets Kani prove the production
//! reducers directly without the node's TLS/storage/tokio dependency graph.

pub mod merge;
pub mod node;
pub mod settlement;
pub mod stream;
