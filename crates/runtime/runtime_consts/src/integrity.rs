//! blake3 derive-key contexts, see docs/formats/common/INTEGRITY.md

/// context for a chunk's stored bytes
pub const CHUNK: &str = "terobit 2026-10-01 chunk";
/// context for a pack index's bytes
pub const INDEX: &str = "terobit 2026-10-01 pack index";
/// context for a public key, to make a key id
pub const KEY_ID: &str = "terobit 2026-10-01 key id";
/// context for what a root key signs
pub const CERT: &str = "terobit 2026-10-01 certificate";
/// context for what a pack signing key signs
pub const PACK: &str = "terobit 2026-10-01 pack signature";
/// context for what a license signing key signs
pub const LICENSE: &str = "terobit 2026-10-01 license signature";

/// the root public keys every build trusts to certify signing keys, see
/// docs/formats/common/INTEGRITY.md#keys. a pack or license is only accepted
/// if its certificate was signed by one of these
///
/// EMPTY until the real root key exists, so until then only dev builds in
/// `--dev` mode (which also trust the insecure dev root) can load a signed
/// pack, and every other build refuses every pack
///
/// adding a root key:
/// 1. generate the keypair offline, on a machine that never touches a network,
///    with `cargo x root new --out <file>`. the private half never leaves it
///    (see INTEGRITY.md)
/// 2. paste the 32 byte ed25519 public key here as an array literal (`cargo x
///    root pubkey --root <file>` logs it in this form), with a
///    comment naming the key and the date it was made. keep the old keys while
///    rotating, so packs certified under either still load
/// 3. run the tests: `runtime_assets` checks every key here is a valid,
///    non weak ed25519 point and isn't the dev root
///
/// never put the dev root (`runtime_assets::pack::insecure_dev_root`) here
pub const ROOT_PUBLIC_KEYS: &[[u8; 32]] = &[];
