use runtime_consts::pack::{MAX_PATH_LEN, MAX_PATH_SEGMENTS, MAX_SEGMENT_LEN, RESERVED_NAMES};
use snafu::{ensure, Snafu};

/// why a path inside a pack broke the path rules in the conventions doc
#[derive(Debug, Snafu)]
#[snafu(visibility(pub(crate)))]
pub enum PathError {
    /// pack path `path` is `len` bytes long, but must be 1 to `MAX_PATH_LEN`
    /// bytes
    #[snafu(display(
        "pack path `{path}` is {len} bytes long, but must be 1 to {MAX_PATH_LEN} bytes"
    ))]
    Length {
        /// the path involved
        path: String,
        /// length in bytes
        len: usize,
    },

    /// pack path `path` has `segments` `/` separated segments, but at most
    /// `MAX_PATH_SEGMENTS` are allowed
    #[snafu(display(
        "pack path `{path}` has {segments} `/` separated segments, but at most {MAX_PATH_SEGMENTS} are allowed"
    ))]
    TooManySegments {
        /// the path involved
        path: String,
        /// how many segments the path has
        segments: usize,
    },

    /// pack path `path` has segment #`index` (`segment`) that is `len` bytes
    /// long, but each segment must be 1 to `MAX_SEGMENT_LEN` bytes (empty
    /// segments come from a leading, trailing or doubled `/`)
    #[snafu(display(
        "pack path `{path}` has segment #{index} (`{segment}`) that is {len} bytes long, but each segment must be 1 to {MAX_SEGMENT_LEN} bytes (empty segments come from a leading, trailing or doubled `/`)"
    ))]
    SegmentLength {
        /// the path involved
        path: String,
        /// the index involved
        index: usize,
        /// the path segment involved
        segment: String,
        /// length in bytes
        len: usize,
    },

    /// pack path `path` segment `segment` contains `bad`, but only lowercase
    /// `a-z`, `0-9`, `.`, `_` and `-` are allowed
    #[snafu(display(
        "pack path `{path}` segment `{segment}` contains {bad:?}, but only lowercase `a-z`, `0-9`, `.`, `_` and `-` are allowed"
    ))]
    InvalidChar {
        /// the path involved
        path: String,
        /// the path segment involved
        segment: String,
        /// the bad value
        bad: char,
    },

    /// pack path `path` segment `segment` starts or ends with `.`, which would
    /// make it hidden, relative (`.`/`..`) or ambiguous on windows
    #[snafu(display(
        "pack path `{path}` segment `{segment}` starts or ends with `.`, which would make it hidden, relative (`.`/`..`) or ambiguous on windows"
    ))]
    DotEdge {
        /// the path involved
        path: String,
        /// the path segment involved
        segment: String,
    },

    /// pack path `path` segment `segment` uses the windows reserved name
    /// `stem`, which can't be extracted on windows
    #[snafu(display(
        "pack path `{path}` segment `{segment}` uses the windows reserved name `{stem}`, which can't be extracted on windows"
    ))]
    ReservedName {
        /// the path involved
        path: String,
        /// the path segment involved
        segment: String,
        /// the file stem
        stem: String,
    },
}

/// checks a path inside a pack against the path rules in the conventions doc
///
/// # Errors
///
/// Returns a [`PathError`] saying what failed.
pub fn validate_path(path: &str) -> Result<(), PathError> {
    ensure!(
        !path.is_empty() && path.len() <= MAX_PATH_LEN,
        LengthSnafu {
            path,
            len: path.len()
        }
    );

    let segments = path.split('/').collect::<Vec<_>>();
    ensure!(
        segments.len() <= MAX_PATH_SEGMENTS,
        TooManySegmentsSnafu {
            path,
            segments: segments.len()
        }
    );

    for (index, segment) in segments.into_iter().enumerate() {
        ensure!(
            !segment.is_empty() && segment.len() <= MAX_SEGMENT_LEN,
            SegmentLengthSnafu {
                path,
                index,
                segment,
                len: segment.len()
            }
        );
        let allowed = |c: char| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '_' || c == '-'
        };
        if let Some(bad) = segment.chars().find(|&c| !allowed(c)) {
            return InvalidCharSnafu { path, segment, bad }.fail();
        }
        ensure!(
            !segment.starts_with('.') && !segment.ends_with('.'),
            DotEdgeSnafu { path, segment }
        );
        let stem = segment.split('.').next().unwrap_or(segment);
        ensure!(
            !RESERVED_NAMES.contains(&stem),
            ReservedNameSnafu {
                path,
                segment,
                stem
            }
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_paths() {
        for path in [
            "a",
            "meshes/mesh.obj",
            "textures/grass.png",
            "a-b_c/d.e.f",
            "console.png",
            "com10.txt",
        ] {
            assert!(validate_path(path).is_ok(), "{path}");
        }
    }

    #[test]
    fn rejects_invalid_paths() {
        for path in [
            "",
            "/a",
            "a/",
            "a//b",
            "A.png",
            "a b",
            "a\\b",
            "é",
            ".",
            "..",
            "../a",
            ".hidden",
            "trailing.",
            "con",
            "con.png",
            "dir/lpt1.txt",
            "nul.tar.gz",
        ] {
            assert!(validate_path(path).is_err(), "{path}");
        }
    }

    #[test]
    fn enforces_length_limits() {
        assert!(validate_path(&"a".repeat(MAX_SEGMENT_LEN)).is_ok());
        assert!(validate_path(&"a".repeat(MAX_SEGMENT_LEN + 1)).is_err());

        assert!(validate_path(&["a"; MAX_PATH_SEGMENTS].join("/")).is_ok());
        assert!(validate_path(&["a"; MAX_PATH_SEGMENTS + 1].join("/")).is_err());

        // 4 full segments plus separators is 259 bytes
        assert!(validate_path(&vec!["a".repeat(MAX_SEGMENT_LEN); 4].join("/")).is_err());
    }

    #[test]
    fn every_ascii_byte_is_judged_by_the_character_rule() {
        for byte in 0u8..=127 {
            let c = byte as char;
            let allowed =
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-');
            // `x?x` keeps `.` off the segment's edges
            let path = format!("x{c}x");
            let ok = validate_path(&path).is_ok();
            if c == '/' {
                assert!(ok, "`/` is the separator");
            } else {
                assert_eq!(ok, allowed, "{byte:#04x} ({c:?})");
            }
        }
    }

    #[test]
    fn control_and_nul_characters_are_rejected() {
        for path in ["a\0", "a\nb", "a\rb", "a\tb", "\x7f", "a\u{1b}[31m"] {
            assert!(
                matches!(validate_path(path), Err(PathError::InvalidChar { .. })),
                "{path:?}"
            );
        }
    }

    #[test]
    fn unicode_lookalikes_are_rejected() {
        for path in [
            "a\u{2215}b",       // division slash
            "a\u{ff0f}b",       // fullwidth solidus
            "\u{2024}\u{2024}", // one dot leader, twice
            "a\u{200b}b",       // zero width space
            "\u{0430}",         // cyrillic a
            "e\u{301}",         // combining accent
            "\u{fb01}le",       // fi ligature
            "a\u{feff}",        // byte order mark
        ] {
            assert!(
                matches!(validate_path(path), Err(PathError::InvalidChar { .. })),
                "{path:?}"
            );
        }
    }

    #[test]
    fn every_windows_reserved_name_is_rejected_bare_and_with_extensions() {
        for name in RESERVED_NAMES {
            for path in [
                name.to_owned(),
                format!("{name}.png"),
                format!("{name}.tar.gz"),
                format!("dir/{name}"),
                format!("{name}/inner.txt"),
            ] {
                assert!(
                    matches!(validate_path(&path), Err(PathError::ReservedName { .. })),
                    "{path}"
                );
            }
        }
        for name in ["com0", "lpt0"] {
            assert!(validate_path(name).is_err(), "{name}");
        }
    }

    #[test]
    fn names_that_only_start_or_end_like_reserved_ones_are_fine() {
        for path in [
            "cons",
            "xcon",
            "com10",
            "lpt",
            "auxiliary.txt",
            "nul_",
            "con-1.png",
            "prnt",
        ] {
            assert!(validate_path(path).is_ok(), "{path}");
        }
    }

    #[test]
    fn dots_inside_a_segment_are_fine_on_its_edges_they_arent() {
        assert!(validate_path("a..b").is_ok());
        assert!(validate_path("a.b.c").is_ok());
        for path in [".a", "a.", "...", "a/.b", "a/b.", "./a", "a/./b"] {
            assert!(validate_path(path).is_err(), "{path}");
        }
    }

    #[test]
    fn whole_path_length_is_measured_in_bytes_up_to_the_limit() {
        // 3 segments of 64 plus one of 60 and 3 slashes is exactly 255
        let exact = format!(
            "{}/{}/{}/{}",
            "a".repeat(64),
            "b".repeat(64),
            "c".repeat(64),
            "d".repeat(60)
        );
        assert_eq!(exact.len(), MAX_PATH_LEN);
        assert!(validate_path(&exact).is_ok());
        let over = format!("{exact}e");
        assert!(matches!(
            validate_path(&over),
            Err(PathError::Length { len: 256, .. })
        ));
    }

    #[test]
    fn errors_name_where_the_problem_is() {
        match validate_path("ok/also-ok/Bad/ok") {
            Err(PathError::InvalidChar { segment, bad, .. }) => {
                assert_eq!(segment, "Bad");
                assert_eq!(bad, 'B');
            }
            other => panic!("{other:?}"),
        }
        match validate_path("a//b") {
            Err(PathError::SegmentLength { index, len, .. }) => assert_eq!((index, len), (1, 0)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn never_panics_on_odd_input() {
        let long = "a/".repeat(10_000);
        for path in [
            long.as_str(),
            "/",
            "//",
            "\u{10ffff}",
            "\u{fffd}",
            "a/\u{0}/b",
        ] {
            let _ = validate_path(path);
        }
    }
}
