//! The outbox fixture over a real socket, driven the way the node's worker drives it:
//! `accept_and_book` on the peer, `Enlivener::dial_and_fetch` + `Forward` on the caller.
//!
//! This is the seam the node integration test depends on. It lives here, beside the fixture, so a
//! failure names the CapTP step rather than a node boot.

use std::collections::BTreeMap;
use std::sync::Arc;

use rchain_ocapn::bootstrap::Bootstrap;
use rchain_ocapn::conn::{Export, Identity};
use rchain_ocapn::enliven::Enlivener;
use rchain_ocapn::locator::PeerLocator;
use rchain_ocapn::netlayer::Netlayer;
use rchain_ocapn::outbox_fixture::{OutboxFixture, OutboxPeerMode};
use rchain_ocapn::owner::{accept_and_book, session_slot, SessionRegistry};
use rchain_ocapn::proxy::Forward;
use rchain_ocapn::syrup::Value;
use rchain_ocapn::tcp_testing_only::TcpTestingOnly;

const SWISS: &[u8] = b"rnode-outbox-sink";

fn locator(designator: &str, port: u16) -> PeerLocator {
    PeerLocator {
        designator: designator.to_string(),
        transport: "tcp-testing-only".to_string(),
        hints: BTreeMap::from([
            ("host".to_string(), "127.0.0.1".to_string()),
            ("port".to_string(), port.to_string()),
        ]),
    }
}

#[tokio::test]
async fn the_worker_shape_fetches_the_fixture_and_delivers_to_it() {
    let listener = TcpTestingOnly::bind("127.0.0.1:0").await.unwrap();
    let server_port = listener.local_addr().unwrap().port();
    let fixture = Arc::new(OutboxFixture::new(OutboxPeerMode::Normal, None).unwrap());
    let mut bootstrap = Bootstrap::default();
    bootstrap.publish(SWISS.to_vec(), fixture);
    let bootstrap: Arc<dyn Export> = Arc::new(bootstrap);
    let server_registry = Arc::new(SessionRegistry::default());

    let server = tokio::spawn(async move {
        let conn = listener.accept_incoming_connection().await.unwrap();
        let identity =
            Identity::from_seed([1u8; 32], locator("rnode-outbox", server_port)).unwrap();
        let (handle, loop_, _context, booked) =
            accept_and_book(conn, &identity, bootstrap, &server_registry)
                .await
                .unwrap();
        let _ = loop_.run().await;
        server_registry.forget(&booked, &handle.own_pi, handle.dialed);
    });

    let dialer = TcpTestingOnly::bind("127.0.0.1:0").await.unwrap();
    let client_port = dialer.local_addr().unwrap().port();
    let enlivener = Enlivener::new(
        Arc::new(dialer) as Arc<dyn Netlayer>,
        locator("outbox-node", client_port),
        Arc::new(SessionRegistry::default()),
        session_slot(),
    );
    let (handle, desc, _raw) = enlivener
        .dial_and_fetch(&locator("rnode-outbox", server_port), SWISS)
        .await
        .expect("the fetch answers with the sink");
    let forward = Forward::new(handle, desc);
    let act = forward
        .deliver(&[
            Value::Symbol("rchain-outbox-v1".to_string()),
            Value::Bytes(b"op-1".to_vec()),
            Value::Symbol("apply".to_string()),
            Value::String("payload".to_string()),
        ])
        .await
        .expect("the sink receives the delivery");
    match act.reply {
        rchain_ocapn::conn::Reply::Value(Value::List(items)) => {
            assert_eq!(items[0], Value::Symbol("applied".to_string()));
        }
        _ => panic!("the sink did not answer with a receipt"),
    }

    // The server's session loop lives while any handle to the session does; the test has proved
    // what it needs, and aborting is the harness's teardown, not a claim about the loop.
    drop(forward);
    server.abort();
    let _ = server.await;
}
