//! Emit the committed finite-model JSONL corpus.
//!
//! Usage: `cargo run -p rchain-rspace --example emit_join_cleanup_corpus > spec/conformance/join_cleanup.jsonl`

fn main() {
    match rchain_rspace::join_cleanup_model::render_corpus() {
        Ok(text) => print!("{text}"),
        Err(error) => {
            eprintln!("join-cleanup corpus: {error}");
            std::process::exit(1);
        }
    }
}
