# Pinned cryptographic dependencies

These are the original crates.io releases with a dependency version change in each
normalized manifest for RUSTSEC-2026-0620. The Rust source and upstream tests match the
release archives. The included `Cargo.toml.orig` and `.cargo_vcs_info.json` identify the
original manifest and source revision.

| Release | crates.io archive SHA-256 | Manifest change |
| --- | --- | --- |
| `crypto_box 0.9.1` | `16182b4f39a82ec8a6851155cc4c0cda3065bb1db33651726a29e1951de0f009` | `curve25519-dalek` from 4 to 5.1 |
| `noise-rust-crypto 0.6.2` | `b4c6159f60beb3bbbcdc266bc789bfc6c37fdad7d7ca7152d3e049ef5af633f0` | `x25519-dalek` from 2.0.0 to 3.0.0 |

The Noise license file comes from the crate's recorded upstream revision
`36bc85bd05db04b0d469843275ccafd848cddb99`. Remove each path dependency when an upstream
release supports the corrected Dalek version and passes the wire compatibility tests.
