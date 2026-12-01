//! run flags read through `RuntimeFlags`

/// turns on developer mode, needs `dev` feat
pub const DEV: &str = "--dev";
/// flag for the pack file or dev dir
pub const PACK_FILE: &str = "--pack-file";
/// draws every collider as a wireframe, needs `dev` feat. F9 toggles it
pub const PHYSICS_DEBUG: &str = "--physics-debug";

#[cfg(test)]
mod tests {
    use super::*;

    /// players and scripts type these, so they never change
    #[test]
    fn flag_names_never_change() {
        assert_eq!(DEV, "--dev");
        assert_eq!(PACK_FILE, "--pack-file");
        assert_eq!(PHYSICS_DEBUG, "--physics-debug");
    }

    #[test]
    fn flags_start_with_two_dashes_so_runtime_flags_sees_them() {
        for flag in [DEV, PACK_FILE, PHYSICS_DEBUG] {
            assert!(flag.starts_with("--") && flag.len() > 2, "{flag}");
            assert!(!flag.contains('='), "{flag}");
        }
    }
}
