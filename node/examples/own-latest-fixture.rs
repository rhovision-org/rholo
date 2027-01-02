//! Disposable drill helper: read or write the durable own-latest record (#788 qualification).
//!
//! Usage: own-latest-fixture <data-dir> read
//!        own-latest-fixture <data-dir> write <height> <seq> <block-hash-hex>

use std::path::PathBuf;
use std::sync::Arc;

use rchain_casper::storage::{rnode_key_value_store_manager, RESET_MARKER_DB};
use rchain_shared::store_manager::database;
use rchain_shared::typed_store::{BytesCodec, KeyValueTypedStore};

const OWN_LATEST_KEY: &[u8] = b"own-latest";

#[tokio::main]
async fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let dir: PathBuf = args
        .next()
        .ok_or_else(|| "usage: own-latest-fixture <data-dir> read|write ...".to_string())?
        .into();
    let command = args.next().unwrap_or_else(|| "read".to_string());
    let store_manager = rnode_key_value_store_manager(&dir);
    let db: Arc<dyn KeyValueTypedStore<Vec<u8>, Vec<u8>>> = Arc::new(
        database(
            &store_manager,
            RESET_MARKER_DB,
            Arc::new(BytesCodec),
            Arc::new(BytesCodec),
        )
        .await
        .map_err(|e| e.to_string())?,
    );
    match command.as_str() {
        "read" => {
            let found = db
                .get(&[OWN_LATEST_KEY.to_vec()])
                .await
                .map_err(|e| e.to_string())?;
            match found.into_iter().next().flatten() {
                Some(bytes) => println!("{}", String::from_utf8_lossy(&bytes)),
                None => println!("(absent)"),
            }
        }
        "write" => {
            let height = args
                .next()
                .ok_or_else(|| "write needs height".to_string())?;
            let seq = args.next().ok_or_else(|| "write needs seq".to_string())?;
            let hash = args.next().ok_or_else(|| "write needs hash".to_string())?;
            let record = format!("{height}:{seq}:{hash}").into_bytes();
            db.put(&[(OWN_LATEST_KEY.to_vec(), record)])
                .await
                .map_err(|e| e.to_string())?;
            println!("wrote");
        }
        other => return Err(format!("unknown command: {other}")),
    }
    Ok(())
}
