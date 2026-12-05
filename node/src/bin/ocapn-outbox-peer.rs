//! A standalone `tcp-testing-only` **outbox peer** (#688 A6/D6).
//!
//! Serves one object: an idempotent, persistent sink ([`rchain_ocapn::outbox_fixture`]). It prints
//! the listening address and the sturdyref the node's worker must be configured with, then answers
//! sessions until killed.
//!
//! Usage: `ocapn-outbox-peer [--mode normal|refuse|drop-reply-once|die-after-apply-once|delay:<ms>]
//! [--state-dir DIR] [host:port]`.
//!
//! This is a test harness, not a node feature: the transport is the conformance suite's own
//! explicitly-insecure one, and the failure modes exist so the D6 evidence can inject a lost reply
//! and a foreign refusal deterministically.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use rchain_ocapn::bootstrap::Bootstrap;
use rchain_ocapn::conn::Identity;
use rchain_ocapn::locator::{PeerLocator, Sturdyref};
use rchain_ocapn::netlayer::Netlayer;
use rchain_ocapn::outbox_fixture::{OutboxFixture, OutboxPeerMode};
use rchain_ocapn::owner::{accept_and_book, SessionRegistry};
use rchain_ocapn::tcp_testing_only::TcpTestingOnly;

/// The swiss number the node's configured peer must name.
const SWISS: &[u8] = b"rnode-outbox-sink";

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let mut mode = OutboxPeerMode::Normal;
    let mut state_dir: Option<String> = None;
    let mut addr = "127.0.0.1:0".to_string();

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--mode" => {
                let value = args.next().unwrap_or_default();
                mode = OutboxPeerMode::parse(&value).unwrap_or_else(|| {
                    eprintln!("ocapn-outbox-peer: unknown mode {value}");
                    std::process::exit(2);
                });
            }
            "--state-dir" => state_dir = args.next(),
            other => addr = other.to_string(),
        }
    }

    let bound = TcpTestingOnly::bind(&addr).await?;
    let local = bound.local_addr()?;
    let listener: Arc<dyn Netlayer> = Arc::new(bound);
    let host = local.ip().to_string();

    let fixture = Arc::new(OutboxFixture::new(
        mode,
        state_dir.as_deref().map(Path::new),
    )?);
    let mut bootstrap = Bootstrap::default();
    bootstrap.publish(SWISS.to_vec(), fixture);
    let bootstrap: Arc<dyn rchain_ocapn::conn::Export> = Arc::new(bootstrap);
    let registry = Arc::new(SessionRegistry::default());

    let location = PeerLocator {
        designator: "rnode-outbox".to_string(),
        transport: "tcp-testing-only".to_string(),
        hints: BTreeMap::from([
            ("host".to_string(), host),
            ("port".to_string(), local.port().to_string()),
        ]),
    };
    let sturdyref = Sturdyref {
        peer: location.clone(),
        swiss_num: SWISS.to_vec(),
    };
    println!("OUTBOX_PEER_LISTENING {local}");
    println!("OUTBOX_PEER_STURDYREF {}", sturdyref.to_uri());
    let _ = std::io::stdout().flush();

    loop {
        let conn = listener.accept_incoming_connection().await?;
        let identity = match Identity::fresh(location.clone()) {
            Ok(identity) => identity,
            Err(e) => {
                eprintln!("outbox-peer: session key: {e}");
                continue;
            }
        };
        let bootstrap = bootstrap.clone();
        let registry = registry.clone();
        tokio::spawn(async move {
            let (handle, loop_, _context, booked) =
                match accept_and_book(conn, &identity, bootstrap, &registry).await {
                    Ok(parts) => parts,
                    Err(reason) => {
                        eprintln!("outbox-peer: session not served: {reason}");
                        return;
                    }
                };
            if let Err(e) = loop_.run().await {
                eprintln!("outbox-peer: session ended: {e}");
            }
            registry.forget(&booked, &handle.own_pi, handle.dialed);
        });
    }
}
