//! positional reads: each read names its own offset, so readers sharing one
//! `File` never race on a cursor

use std::fs::File;
use std::io;

/// fills `buf` from `offset`, or fails. a file shorter than `offset +
/// buf.len()` is `UnexpectedEof`
#[cfg(unix)]
pub(crate) fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buf, offset)
}

/// fills `buf` from `offset`, or fails. a file shorter than `offset +
/// buf.len()` is `UnexpectedEof`. `seek_read` moves the handle's cursor as a
/// side effect, but every call passes its own offset, so concurrent calls
/// still read the right bytes
#[cfg(windows)]
pub(crate) fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;

    let mut done = 0;
    while done < buf.len() {
        let Some(rest) = buf.get_mut(done..) else {
            break;
        };
        let at = offset
            .checked_add(done as u64)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        match file.seek_read(rest, at) {
            Ok(0) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
            Ok(n) => done += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// packs are only read on unix and windows hosts
#[cfg(not(any(unix, windows)))]
pub(crate) fn read_exact_at(_file: &File, _buf: &mut [u8], _offset: u64) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "positional reads are only implemented on unix and windows",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str, bytes: &[u8]) -> (std::path::PathBuf, File) {
        let path =
            std::env::temp_dir().join(format!("terobit_pread_{}_{name}", std::process::id()));
        if let Err(e) = std::fs::write(&path, bytes) {
            panic!("failed to write `{}`: {e}", path.display());
        }
        match File::open(&path) {
            Ok(file) => (path, file),
            Err(e) => panic!("failed to open `{}`: {e}", path.display()),
        }
    }

    #[test]
    fn reads_at_any_offset_in_any_order() {
        let (path, file) = temp_file("offsets", b"0123456789");
        let mut buf = [0u8; 3];
        for (offset, expected) in [(7, b"789"), (0, b"012"), (4, b"456")] {
            assert!(read_exact_at(&file, &mut buf, offset).is_ok());
            assert_eq!(&buf, expected);
        }
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn reading_past_the_end_is_unexpected_eof() {
        let (path, file) = temp_file("eof", b"0123");
        let mut buf = [0u8; 3];
        let err = read_exact_at(&file, &mut buf, 2).err();
        assert_eq!(err.map(|e| e.kind()), Some(io::ErrorKind::UnexpectedEof));
        let _ = std::fs::remove_file(path);
    }
}
