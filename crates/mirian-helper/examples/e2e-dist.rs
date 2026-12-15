//! Builds a fake release server tree for the end-to-end tests.
//!
//!   cargo run -p mirian-helper --features test-support --example e2e-dist -- \
//!       <out-dir> <bitcoind> <electrs>
//!
//! Writes `<out-dir>/dist/bin/bitcoin-core-32.1/` (the given regtest `bitcoind`
//! packed like a Bitcoin Core release and signed by three throwaway builder
//! keys), `<out-dir>/dist/dist/` (a stand-in Rust toolchain whose `cargo`
//! "builds" electrs by copying the given binary) and `<out-dir>/keys.asc`
//! with the public keys for the helper. The keys exist only for this run.
//! `<out-dir>/later/bitcoin-core-32.2/` is a newer release that the update test
//! publishes once the node runs.

#![allow(
    clippy::expect_used,
    clippy::print_stderr,
    reason = "a test fixture generator"
)]

use std::path::PathBuf;

use mirian_helper::testing::{TestSigner, bitcoin_release, rust_release, write_keyring};

fn main() {
    let mut args = std::env::args().skip(1).map(PathBuf::from);
    let (Some(out), Some(bitcoind), Some(electrs)) = (args.next(), args.next(), args.next()) else {
        eprintln!("usage: e2e-dist <out-dir> <bitcoind> <electrs>");
        std::process::exit(2);
    };
    let signers = [
        TestSigner::new("alice"),
        TestSigner::new("bob"),
        TestSigner::new("carol"),
    ];
    let refs: Vec<&TestSigner> = signers.iter().collect();
    let dist = out.join("dist");
    let daemon = std::fs::read(&bitcoind).expect("read bitcoind");
    bitcoin_release(&dist.join("bin"), "32.1", &daemon, &refs);
    bitcoin_release(&out.join("later"), "32.2", &daemon, &refs);

    let electrs = electrs.canonicalize().expect("electrs path");
    let cargo = format!(
        "#!/bin/sh\n\
         # Stand-in for cargo: \"builds\" electrs by copying a prebuilt binary.\n\
         while [ $# -gt 0 ]; do [ \"$1\" = --root ] && out=$2; shift; done\n\
         for crate in serde tokio rocksdb electrs; do echo \"   Compiling $crate v1.0.0\" >&2; sleep 1; done\n\
         mkdir -p \"$out/bin\" && cp '{}' \"$out/bin/electrs\"\n",
        electrs.display()
    );
    rust_release(&dist, "1.99.1", cargo.as_bytes(), &signers[0]);
    let rust_dir = dist.join("rust-1.99.1");
    let flat = dist.join("dist");
    let _ = std::fs::remove_dir_all(&flat);
    std::fs::rename(&rust_dir, &flat).expect("move rust release");

    write_keyring(&out.join("keys.asc"), &refs);
}
