//! THE INSECURE DEV ROOT KEY. ITS PRIVATE SEED IS PUBLIC ON PURPOSE.
//!
//! anyone can read this file, so anyone can certify a signing key with it and
//! sign any pack they like. that's the point: tests and `--dev` runs can make
//! real signed packs without the real root key, which never leaves its offline
//! machine.
//!
//! it is NEVER trusted by a release build:
//! - this module only exists with the `dev` or `writer` feature, or in tests. a
//!   client built without them (`cargo xtask run client --final`) doesn't
//!   contain it at all
//! - even then, a pack is only checked against it when
//!   `RuntimePackConfig::set_trust_dev_root` turned that on, which only exists
//!   with the `dev` feature (or in tests) and which only the client's `--dev`
//!   mode calls
//! - it must never be added to `runtime_consts::integrity::ROOT_PUBLIC_KEYS`, a
//!   test checks it isn't

/// the dev root's ed25519 public key
pub const DEV_ROOT_PUBLIC_KEY: [u8; 32] = [
    69, 60, 45, 0, 242, 87, 112, 104, 26, 33, 233, 111, 154, 93, 175, 106, 208, 146, 227, 243, 180,
    230, 82, 122, 174, 42, 56, 151, 232, 199, 8, 2,
];

/// the dev root's ed25519 private seed. PUBLIC ON PURPOSE, see the module
/// docs. only tools (the `writer` feature) and tests have it
#[cfg(any(test, feature = "writer"))]
pub const DEV_ROOT_SEED: [u8; 32] = [
    0x18, 0x8d, 0xdc, 0x19, 0x5e, 0x04, 0x25, 0xcb, 0x06, 0x16, 0x20, 0xd5, 0xa7, 0xa6, 0x46, 0x3d,
    0x07, 0x5a, 0x4b, 0xde, 0xfd, 0xcf, 0x1b, 0x47, 0x35, 0x90, 0x0a, 0x91, 0x02, 0x86, 0x51, 0x00,
];

#[cfg(test)]
mod tests {
    use ed25519_dalek::SigningKey;
    use runtime_consts::integrity::ROOT_PUBLIC_KEYS;

    use super::*;

    #[test]
    fn seed_matches_the_public_key() {
        let key = SigningKey::from_bytes(&DEV_ROOT_SEED);
        assert_eq!(key.verifying_key().to_bytes(), DEV_ROOT_PUBLIC_KEY);
    }

    #[test]
    fn dev_root_is_never_a_built_in_root() {
        assert!(!ROOT_PUBLIC_KEYS.contains(&DEV_ROOT_PUBLIC_KEY));
    }
}
