//! Command line flags, read once at startup into [`RuntimeFlags`].

use std::collections::HashMap;
use std::ffi::OsString;

use bevy::prelude::*;

/// the command line flags the runtime was started with
#[derive(Resource, Default)]
pub struct RuntimeFlags {
    flags: HashMap<String, Vec<String>>,
}

impl RuntimeFlags {
    /// the process's own arguments. `std::env::args` panics on an argument
    /// that isn't valid unicode, and the command line is whatever the user
    /// typed, so arguments are read as `OsString`s and converted lossily
    #[must_use]
    pub fn read() -> Self {
        Self::from_os_args(std::env::args_os().skip(1))
    }

    /// `from_args` for raw arguments. one that isn't valid unicode is kept
    /// with `U+FFFD` in place of the bad bytes, and a warning names it, so a
    /// mangled `--pack-file` path fails to open instead of crashing the game
    pub fn from_os_args(args: impl IntoIterator<Item = OsString>) -> Self {
        Self::from_args(args.into_iter().map(|arg| match arg.into_string() {
            Ok(arg) => arg,
            Err(raw) => {
                let lossy = raw.to_string_lossy().into_owned();
                tracing::warn!(
                    "Command line argument `{lossy}` isn't valid unicode, its invalid bytes were replaced with U+FFFD"
                );
                lossy
            }
        }))
    }

    /// each `--flag` and the values after it
    #[must_use]
    pub const fn get_flags(&self) -> &HashMap<String, Vec<String>> {
        &self.flags
    }

    /// groups `args` into flags: each `--flag` takes the values up to the next
    /// flag, and values before the first flag are dropped. a repeated flag
    /// keeps its last values
    pub fn from_args(args: impl IntoIterator<Item = String>) -> Self {
        let mut flags = Self::default();

        let mut stack: Vec<String> = Vec::new();

        for arg in args {
            if arg.starts_with("--") {
                if let Some((flag, values)) = stack.split_first() {
                    flags.flags.insert(flag.clone(), values.to_vec());
                }
                stack.clear();
                stack.push(arg);
                continue;
            }

            // values before the first flag don't belong to anything
            if !stack.is_empty() {
                stack.push(arg);
            }
        }

        if let Some((flag, values)) = stack.split_first() {
            flags.flags.insert(flag.clone(), values.to_vec());
        }

        flags
    }
}

/// inserts [`RuntimeFlags`] read from the process's arguments
pub struct RuntimeRunFlagsPlugin;

impl Plugin for RuntimeRunFlagsPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(RuntimeFlags::read());
    }
}

#[cfg(test)]
mod struct_tests {
    use super::*;

    fn args(args: &[&str]) -> Vec<String> {
        args.iter().map(std::string::ToString::to_string).collect()
    }

    #[test]
    fn runtime_args_read_correctly() {
        let flags = RuntimeFlags::from_args(args(&[
            "--pack",
            "game.pack",
            "--mods",
            "a",
            "b",
            "--verbose",
        ]));

        assert_eq!(flags.flags.get("--pack"), Some(&args(&["game.pack"])));
        assert_eq!(flags.flags.get("--mods"), Some(&args(&["a", "b"])));
        assert_eq!(flags.flags.get("--verbose"), Some(&args(&[])));
        assert_eq!(flags.flags.len(), 3);
    }

    #[test]
    fn runtime_args_ignore_values_before_first_flag() {
        let flags = RuntimeFlags::from_args(args(&["test", "test", "--value", "number"]));

        assert_eq!(flags.flags.get("--value"), Some(&args(&["number"])));
        assert_eq!(flags.flags.len(), 1);
    }

    #[test]
    fn runtime_args_empty() {
        let flags = RuntimeFlags::from_args(args(&[]));

        assert!(flags.flags.is_empty());
    }

    #[test]
    fn runtime_args_only_values() {
        let flags = RuntimeFlags::from_args(args(&["a", "b"]));

        assert!(flags.flags.is_empty());
    }

    #[test]
    fn runtime_args_repeated_flag_keeps_last() {
        let flags = RuntimeFlags::from_args(args(&["--mod", "a", "--mod", "b"]));

        assert_eq!(flags.flags.get("--mod"), Some(&args(&["b"])));
        assert_eq!(flags.flags.len(), 1);
    }

    #[test]
    fn runtime_args_single_dash_is_value() {
        let flags = RuntimeFlags::from_args(args(&["--level", "-1", "-v"]));

        assert_eq!(flags.flags.get("--level"), Some(&args(&["-1", "-v"])));
        assert_eq!(flags.flags.len(), 1);
    }

    #[test]
    fn get_flags_matches_parsed() {
        let flags = RuntimeFlags::from_args(args(&["--dev", "--pack-file", "game.tbpk"]));

        assert_eq!(flags.get_flags(), &flags.flags);
        assert!(flags.get_flags().contains_key("--dev"));
    }

    #[test]
    fn os_args_that_are_valid_unicode_parse_like_strings() {
        let os = ["--pack-file", "game.tbpk", "--dev"].map(OsString::from);
        let flags = RuntimeFlags::from_os_args(os);
        assert_eq!(flags.flags.get("--pack-file"), Some(&args(&["game.tbpk"])));
        assert_eq!(flags.flags.get("--dev"), Some(&args(&[])));
    }

    #[cfg(unix)]
    #[test]
    fn invalid_unicode_argument_doesnt_panic() {
        use std::os::unix::ffi::OsStringExt;
        let bad = OsString::from_vec(vec![b'g', 0xff, 0xfe, b'.', b't', b'b', b'p', b'k']);
        let flagged = OsString::from_vec(vec![b'-', b'-', 0xc3, b'x']);
        let flags = RuntimeFlags::from_os_args([
            OsString::from("--pack-file"),
            bad,
            flagged,
            OsString::from("v"),
        ]);
        assert_eq!(
            flags.flags.get("--pack-file"),
            Some(&args(&["g\u{fffd}\u{fffd}.tbpk"]))
        );
        assert_eq!(flags.flags.get("--\u{fffd}x"), Some(&args(&["v"])));
    }

    #[test]
    fn double_dash_alone_is_a_flag_named_double_dash() {
        let flags = RuntimeFlags::from_args(args(&["--dev", "--", "--pack-file", "x"]));
        assert_eq!(flags.flags.get("--"), Some(&args(&[])));
        assert_eq!(flags.flags.get("--pack-file"), Some(&args(&["x"])));
        assert_eq!(flags.flags.len(), 3);
    }

    #[test]
    fn equals_form_is_one_flag_not_a_flag_and_value() {
        // `--pack-file=x` isn't split, so it never matches `--pack-file`
        let flags = RuntimeFlags::from_args(args(&["--pack-file=game.tbpk"]));
        assert_eq!(flags.flags.get("--pack-file"), None);
        assert_eq!(flags.flags.get("--pack-file=game.tbpk"), Some(&args(&[])));
    }

    #[test]
    fn empty_and_whitespace_values_are_kept_as_given() {
        let flags = RuntimeFlags::from_args(args(&["--pack-file", "", " ", "a b"]));
        assert_eq!(
            flags.flags.get("--pack-file"),
            Some(&args(&["", " ", "a b"]))
        );
    }

    #[test]
    fn flag_names_are_case_sensitive_and_exact() {
        let flags = RuntimeFlags::from_args(args(&["--DEV", "--dev ", " --dev"]));
        assert!(!flags.flags.contains_key("--dev"));
        assert!(flags.flags.contains_key("--DEV"));
        assert!(flags.flags.contains_key("--dev "));
        // starts with a space, so it's a value of `--dev `
        assert_eq!(flags.flags.get("--dev "), Some(&args(&[" --dev"])));
    }

    #[test]
    fn triple_dash_and_unicode_flags_are_flags() {
        let flags = RuntimeFlags::from_args(args(&["---x", "1", "--ünï", "ç", "--\0", "\0"]));
        assert_eq!(flags.flags.get("---x"), Some(&args(&["1"])));
        assert_eq!(flags.flags.get("--ünï"), Some(&args(&["ç"])));
        assert_eq!(flags.flags.get("--\0"), Some(&args(&["\0"])));
    }

    #[test]
    fn many_arguments_parse_without_trouble() {
        let mut list = vec!["--many".to_owned()];
        list.extend((0..100_000).map(|i| i.to_string()));
        list.push("--last".into());
        let flags = RuntimeFlags::from_args(list);
        assert_eq!(flags.flags.get("--many").map(Vec::len), Some(100_000));
        assert_eq!(flags.flags.get("--last"), Some(&args(&[])));
    }

    #[test]
    fn very_long_argument_is_kept_whole() {
        let long = "a".repeat(1 << 20);
        let flags = RuntimeFlags::from_args(vec!["--pack-file".into(), long.clone()]);
        assert_eq!(flags.flags.get("--pack-file"), Some(&vec![long]));
    }

    #[test]
    fn default_is_empty() {
        assert!(RuntimeFlags::default().get_flags().is_empty());
    }
}

#[cfg(test)]
mod plugin_tests {
    use super::*;

    #[test]
    fn adds_resource() {
        let mut app = App::new();
        app.add_plugins(RuntimeRunFlagsPlugin);

        assert!(app.world().get_resource::<RuntimeFlags>().is_some());
    }

    #[test]
    fn resource_matches_process_args() {
        let mut app = App::new();
        app.add_plugins(RuntimeRunFlagsPlugin);

        let flags = app.world().resource::<RuntimeFlags>();
        assert_eq!(flags.flags, RuntimeFlags::read().flags);
    }
}
