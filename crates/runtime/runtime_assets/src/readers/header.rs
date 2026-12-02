use std::ops::RangeInclusive;

use runtime_consts::pack::{HEADER_LEN, KNOWN_HEADER_FLAGS};
use snafu::{ensure, OptionExt, Snafu};

use crate::pack::{CommonHeader, MagicValue};

/// a common header that breaks one of the "reading" rules in HEADER.md. each
/// rule has its own variant, checked in the order the doc lists them
#[derive(Debug, Snafu)]
#[snafu(visibility(pub(crate)))]
pub enum HeaderReadError {
    /// file is `file_len` bytes, too short to hold the `HEADER_LEN` byte common
    /// header
    #[snafu(display(
        "file is {file_len} bytes, too short to hold the {HEADER_LEN} byte common header"
    ))]
    TooShort {
        /// the file's length in bytes
        file_len: u64,
    },

    /// magic is `String::from_utf8_lossy(found)`, but a `expected` file starts
    /// with `expected.as_str()`
    #[snafu(display(
        "magic is {:?}, but a {expected} file starts with {:?}",
        String::from_utf8_lossy(found),
        expected.as_str()
    ))]
    WrongMagic {
        /// what was expected
        expected: MagicValue,
        /// what was found
        found: [u8; 4],
    },

    /// magic `String::from_utf8_lossy(found)` isn't a terobit format
    #[snafu(display("magic {:?} isn't a terobit format", String::from_utf8_lossy(found)))]
    UnknownMagic {
        /// what was found
        found: [u8; 4],
    },

    /// `magic` file is version `version`, but this build reads at most version
    /// `newest`, update terobit to open this
    #[snafu(display(
        "{magic} file is version {version}, but this build reads at most version {newest}, update terobit to open this"
    ))]
    VersionTooNew {
        /// the magic bytes found
        magic: MagicValue,
        /// the version found
        version: u16,
        /// the newest entry
        newest: u16,
    },

    /// `magic` file is version `version`, but the oldest version this build
    /// reads is `oldest`, this is too old
    #[snafu(display(
        "{magic} file is version {version}, but the oldest version this build reads is {oldest}, this is too old"
    ))]
    VersionTooOld {
        /// the magic bytes found
        magic: MagicValue,
        /// the version found
        version: u16,
        /// the oldest entry
        oldest: u16,
    },

    /// `magic` file has flags `flags`, but the only flag bits this build knows
    /// are `KNOWN_HEADER_FLAGS`
    #[snafu(display(
        "{magic} file has flags {flags:#06x}, but the only flag bits this build knows are {KNOWN_HEADER_FLAGS:#06x}"
    ))]
    UnknownFlags {
        /// the magic bytes found
        magic: MagicValue,
        /// the flag bits found
        flags: u16,
    },

    /// `magic` file has `header_len`, but the common header alone is
    /// `HEADER_LEN` bytes
    #[snafu(display(
        "{magic} file has header_len {header_len}, but the common header alone is {HEADER_LEN} bytes"
    ))]
    HeaderLenTooSmall {
        /// the magic bytes found
        magic: MagicValue,
        /// the header's length in bytes
        header_len: u32,
    },

    /// `magic` file has `header_len` and `body_len`, which
    /// overflow a u64 when added
    #[snafu(display(
        "{magic} file has header_len {header_len} and body_len {body_len}, which overflow a u64 when added"
    ))]
    LengthOverflow {
        /// the magic bytes found
        magic: MagicValue,
        /// the header's length in bytes
        header_len: u32,
        /// the body's length in bytes
        body_len: u64,
    },

    /// `magic` file is `file_len` bytes, but `header_len` + `body_len`
    /// `body_len` says it should be `expected`
    #[snafu(display(
        "{magic} file is {file_len} bytes, but header_len {header_len} + body_len {body_len} says it should be {expected}"
    ))]
    LengthMismatch {
        /// the magic bytes found
        magic: MagicValue,
        /// the header's length in bytes
        header_len: u32,
        /// the body's length in bytes
        body_len: u64,
        /// what was expected
        expected: u64,
        /// the file's length in bytes
        file_len: u64,
    },
}

impl CommonHeader {
    /// the reverse of `to_bytes`. only fails on a magic that isn't a terobit
    /// format; nothing else is checked, use `read_checked` on untrusted bytes
    ///
    /// # Errors
    ///
    /// Returns a [`HeaderReadError`] saying what failed.
    pub fn from_bytes(bytes: &[u8; HEADER_LEN as usize]) -> Result<Self, HeaderReadError> {
        let found = [bytes[0], bytes[1], bytes[2], bytes[3]];
        let magic = MagicValue::from_bytes(found).context(UnknownMagicSnafu { found })?;
        Ok(Self {
            magic,
            version: u16::from_le_bytes([bytes[4], bytes[5]]),
            flags: u16::from_le_bytes([bytes[6], bytes[7]]),
            header_length: u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
            reserved: u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
            body_length: u64::from_le_bytes([
                bytes[16], bytes[17], bytes[18], bytes[19], bytes[20], bytes[21], bytes[22],
                bytes[23],
            ]),
        })
    }

    /// decodes the first 24 bytes of a file and applies the HEADER.md
    /// "reading" rules in order: file length, magic, too new, too old, flags,
    /// `header_len`, then the file is exactly `header_len + body_len` bytes.
    /// `file_len` is the length of the whole file (or section, for a file
    /// nested in a pack). the body starts at `header_length`, which may be
    /// past these 24 bytes
    ///
    /// # Errors
    ///
    /// Returns a [`HeaderReadError`] saying what failed.
    pub fn read_checked(
        bytes: &[u8; HEADER_LEN as usize],
        expected: MagicValue,
        versions: RangeInclusive<u16>,
        file_len: u64,
    ) -> Result<Self, HeaderReadError> {
        ensure!(
            file_len >= u64::from(HEADER_LEN),
            TooShortSnafu { file_len }
        );

        let found = [bytes[0], bytes[1], bytes[2], bytes[3]];
        ensure!(
            found == expected.bytes(),
            WrongMagicSnafu { expected, found }
        );
        let header = Self::from_bytes(bytes)?;
        let magic = header.magic;
        let version = header.version;

        ensure!(
            version <= *versions.end(),
            VersionTooNewSnafu {
                magic,
                version,
                newest: *versions.end()
            }
        );
        ensure!(
            version >= *versions.start(),
            VersionTooOldSnafu {
                magic,
                version,
                oldest: *versions.start()
            }
        );
        ensure!(
            header.flags & !KNOWN_HEADER_FLAGS == 0,
            UnknownFlagsSnafu {
                magic,
                flags: header.flags
            }
        );

        let header_len = header.header_length;
        let body_len = header.body_length;
        ensure!(
            header_len >= HEADER_LEN,
            HeaderLenTooSmallSnafu { magic, header_len }
        );
        let expected_len =
            u64::from(header_len)
                .checked_add(body_len)
                .context(LengthOverflowSnafu {
                    magic,
                    header_len,
                    body_len,
                })?;
        ensure!(
            expected_len == file_len,
            LengthMismatchSnafu {
                magic,
                header_len,
                body_len,
                expected: expected_len,
                file_len
            }
        );

        Ok(header)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const V1: RangeInclusive<u16> = 1..=1;

    /// a valid v1 TBMN header for a `body_len` byte body
    fn header(body_len: u64) -> CommonHeader {
        CommonHeader::new(MagicValue::TBMN, 1, body_len)
    }

    fn read(header: &CommonHeader, file_len: u64) -> Result<CommonHeader, HeaderReadError> {
        CommonHeader::read_checked(&header.to_bytes(), MagicValue::TBMN, V1, file_len)
    }

    #[test]
    fn round_trips_through_bytes() {
        let mut original = header(1234);
        original.flags = 0xbeef;
        original.reserved = 7;
        original.header_length = 99;
        match CommonHeader::from_bytes(&original.to_bytes()) {
            Ok(decoded) => assert_eq!(decoded, original),
            Err(e) => panic!("{}", snafu::Report::from_error(&e)),
        }
    }

    #[test]
    fn pins_the_byte_layout() {
        let bytes = CommonHeader::new(MagicValue::TBPK, 0x0102, 0x0a0b_0c0d_0e0f_1011).to_bytes();
        assert_eq!(
            bytes,
            [
                b'T', b'B', b'P', b'K', 0x02, 0x01, 0, 0, 24, 0, 0, 0, 0, 0, 0, 0, 0x11, 0x10,
                0x0f, 0x0e, 0x0d, 0x0c, 0x0b, 0x0a,
            ]
        );
    }

    #[test]
    fn every_magic_round_trips() {
        for magic in [
            MagicValue::TBPK,
            MagicValue::TBMN,
            MagicValue::TBSG,
            MagicValue::TBLC,
            MagicValue::TBRS,
        ] {
            assert_eq!(MagicValue::from_bytes(magic.bytes()), Some(magic));
        }
        assert_eq!(MagicValue::from_bytes(*b"tbpk"), None);
    }

    #[test]
    fn accepts_a_valid_header() {
        match read(&header(10), 34) {
            Ok(decoded) => assert_eq!(decoded, header(10)),
            Err(e) => panic!("{}", snafu::Report::from_error(&e)),
        }
    }

    #[test]
    fn accepts_a_longer_header_len() {
        let mut long = header(10);
        long.header_length = 40;
        assert!(read(&long, 50).is_ok());
    }

    #[test]
    fn accepts_any_version_in_range() {
        let mut h = header(0);
        for version in 2..=4 {
            h.version = version;
            let result = CommonHeader::read_checked(&h.to_bytes(), MagicValue::TBMN, 2..=4, 24);
            assert!(result.is_ok(), "version {version}");
        }
    }

    #[test]
    fn rejects_a_file_shorter_than_the_header() {
        let err = read(&header(0), 23).err();
        assert!(
            matches!(err, Some(HeaderReadError::TooShort { file_len: 23 })),
            "{err:?}"
        );
    }

    #[test]
    fn rejects_the_wrong_magic() {
        let h = CommonHeader::new(MagicValue::TBSG, 1, 0);
        let err = read(&h, 24).err();
        assert!(
            matches!(
                err,
                Some(HeaderReadError::WrongMagic {
                    expected: MagicValue::TBMN,
                    found,
                }) if &found == b"TBSG"
            ),
            "{err:?}"
        );
    }

    #[test]
    fn rejects_a_magic_that_isnt_terobit() {
        let mut bytes = header(0).to_bytes();
        bytes[0..4].copy_from_slice(b"\x7fELF");
        let err = CommonHeader::read_checked(&bytes, MagicValue::TBMN, V1, 24).err();
        assert!(
            matches!(err, Some(HeaderReadError::WrongMagic { .. })),
            "{err:?}"
        );
        let err = CommonHeader::from_bytes(&bytes).err();
        assert!(
            matches!(err, Some(HeaderReadError::UnknownMagic { found }) if &found == b"\x7fELF"),
            "{err:?}"
        );
    }

    #[test]
    fn rejects_a_newer_version() {
        let mut h = header(0);
        h.version = 2;
        let err = read(&h, 24).err();
        assert!(
            matches!(
                err,
                Some(HeaderReadError::VersionTooNew {
                    version: 2,
                    newest: 1,
                    ..
                })
            ),
            "{err:?}"
        );
        let message = err.map_or_default(|e| e.to_string());
        assert!(
            message.ends_with("update terobit to open this"),
            "{message}"
        );
    }

    #[test]
    fn rejects_an_older_version() {
        let mut h = header(0);
        h.version = 0;
        let err = read(&h, 24).err();
        assert!(
            matches!(
                err,
                Some(HeaderReadError::VersionTooOld {
                    version: 0,
                    oldest: 1,
                    ..
                })
            ),
            "{err:?}"
        );
        let message = err.map_or_default(|e| e.to_string());
        assert!(message.ends_with("this is too old"), "{message}");
    }

    #[test]
    fn rejects_unknown_flags() {
        for flags in [1, 0x8000, 0xffff] {
            let mut h = header(0);
            h.flags = flags;
            let err = read(&h, 24).err();
            assert!(
                matches!(err, Some(HeaderReadError::UnknownFlags { flags: f, .. }) if f == flags),
                "{err:?}"
            );
        }
    }

    #[test]
    fn rejects_a_header_len_under_24() {
        for header_len in [0, 23] {
            let mut h = header(0);
            h.header_length = header_len;
            let err = read(&h, 24).err();
            assert!(
                matches!(
                    err,
                    Some(HeaderReadError::HeaderLenTooSmall { header_len: l, .. }) if l == header_len
                ),
                "{err:?}"
            );
        }
    }

    #[test]
    fn rejects_lengths_that_overflow() {
        let err = read(&header(u64::MAX), u64::MAX).err();
        assert!(
            matches!(
                err,
                Some(HeaderReadError::LengthOverflow {
                    header_len: 24,
                    body_len: u64::MAX,
                    ..
                })
            ),
            "{err:?}"
        );
    }

    #[test]
    fn rejects_a_file_of_the_wrong_length() {
        for file_len in [33, 35] {
            let err = read(&header(10), file_len).err();
            assert!(
                matches!(
                    err,
                    Some(HeaderReadError::LengthMismatch { expected: 34, file_len: l, .. }) if l == file_len
                ),
                "{err:?}"
            );
        }
    }

    #[test]
    fn checks_rules_in_order() {
        // wrong magic, too new, unknown flags, bad header_len and wrong length
        // at once: the magic is reported
        let mut h = CommonHeader::new(MagicValue::TBSG, 9, 5);
        h.flags = 1;
        h.header_length = 0;
        let err = read(&h, 24).err();
        assert!(
            matches!(err, Some(HeaderReadError::WrongMagic { .. })),
            "{err:?}"
        );

        // right magic: too new comes before flags
        h.magic = MagicValue::TBMN;
        let err = read(&h, 24).err();
        assert!(
            matches!(err, Some(HeaderReadError::VersionTooNew { .. })),
            "{err:?}"
        );

        // right version: flags come before header_len
        h.version = 1;
        let err = read(&h, 24).err();
        assert!(
            matches!(err, Some(HeaderReadError::UnknownFlags { .. })),
            "{err:?}"
        );

        // no flags: header_len comes before the file length
        h.flags = 0;
        let err = read(&h, 24).err();
        assert!(
            matches!(err, Some(HeaderReadError::HeaderLenTooSmall { .. })),
            "{err:?}"
        );
    }
}
