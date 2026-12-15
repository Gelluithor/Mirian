# Pinned signing keys

mirian-helper embeds these public keys and installs nothing that they did
not sign.

- `bitcoin-builders.asc`: Bitcoin Core builder keys from
  [bitcoin-core/guix.sigs](https://github.com/bitcoin-core/guix.sigs/tree/main/builder-keys).
  Refresh with `scripts/update-builder-keys.sh <commit>` and review the diff.
  Keys that use algorithms the OpenPGP library cannot parse are skipped (today
  one key on secp256k1).
- `rust.asc`: the Rust release signing key from
  <https://static.rust-lang.org/rust-key.gpg.ascii>, fingerprint
  `108F 6620 5EAE B0AA A8DD 5E1C 85AB 96E6 FA1B E5FE`. It verifies the
  toolchain used to build electrs from source; the helper refuses a key with
  any other fingerprint.
