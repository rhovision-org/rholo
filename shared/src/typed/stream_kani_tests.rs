//! Kani proof harnesses for the production typed state. Named `*_tests.rs` so the
//! production partiality audit treats this cfg(kani)-only module as test code.

use super::*;

use super::*;

#[kani::proof]
fn stream_window_advance_preserves_the_bound() {
    let window = StreamWindow::start(kani::any::<u32>(), kani::any::<bool>());
    let added: u64 = kani::any();
    if let Ok(next) = window.advance(added) {
        assert!(next.is_within());
    }
}

#[kani::proof]
fn stream_window_start_is_valid() {
    let window = StreamWindow::start(kani::any::<u32>(), kani::any::<bool>());
    assert!(window.is_within());
    assert_eq!(window.received(), 0);
}
