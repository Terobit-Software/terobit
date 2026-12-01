//! checks a module only imports from host modules terobit provides.
//!
//! tbman v1 says a module may only import from versioned host modules
//! (`terobit_v1`, ...), no wasi and nothing else. the pack writer runs this
//! before packing a module and the sandbox runs it again before compiling one,
//! so a bad import is caught with a clear error instead of a link failure

use runtime_consts::sandbox::HOST_MODULES;
use snafu::{ensure, ResultExt, Snafu};

/// a module's imports couldn't be read, or it imports something the host
/// doesn't provide
#[derive(Debug, Snafu)]
pub enum ModuleImportError {
    /// not a valid wasm module
    #[snafu(display("not a valid wasm module"))]
    Parse {
        /// the error underneath
        source: wasmparser::BinaryReaderError,
    },

    /// is a wasm component, but modules must be core wasm modules
    #[snafu(display("is a wasm component, but modules must be core wasm modules"))]
    Component,

    /// imports `module`::`name`, but modules may only import from
    /// `allowed_modules()`
    #[snafu(display(
        "imports `{module}::{name}`, but modules may only import from {}",
        allowed_modules()
    ))]
    ForeignImport {
        /// the module involved
        module: String,
        /// the name involved
        name: String,
    },
}

fn allowed_modules() -> String {
    HOST_MODULES
        .iter()
        .map(|m| format!("`{m}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// fails on the first import whose module isn't in [`HOST_MODULES`]
///
/// # Errors
///
/// Returns a [`ModuleImportError`] saying what failed.
pub fn check_module_imports(wasm: &[u8]) -> Result<(), ModuleImportError> {
    for payload in wasmparser::Parser::new(0).parse_all(wasm) {
        match payload.context(ParseSnafu)? {
            wasmparser::Payload::Version {
                encoding: wasmparser::Encoding::Component,
                ..
            } => return ComponentSnafu.fail(),
            wasmparser::Payload::ImportSection(reader) => {
                for import in reader.into_imports() {
                    let import = import.context(ParseSnafu)?;
                    ensure!(
                        HOST_MODULES.contains(&import.module),
                        ForeignImportSnafu {
                            module: import.module,
                            name: import.name,
                        }
                    );
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    reason = "test values are small, fixed fixtures"
)]
mod tests {
    use std::fmt::Write as _;

    use super::*;

    /// a module importing one `fn()` from each `(module, name)`
    fn module_importing(imports: &[(&str, &str)]) -> Vec<u8> {
        let mut out = b"\0asm\x01\0\0\0".to_vec();
        // type section: one `fn() -> ()`
        out.extend_from_slice(&[0x01, 0x04, 0x01, 0x60, 0x00, 0x00]);
        let mut body = vec![imports.len() as u8];
        for (module, name) in imports {
            body.push(module.len() as u8);
            body.extend_from_slice(module.as_bytes());
            body.push(name.len() as u8);
            body.extend_from_slice(name.as_bytes());
            body.extend_from_slice(&[0x00, 0x00]); // func, type 0
        }
        out.push(0x02);
        out.push(body.len() as u8);
        out.extend(body);
        out
    }

    #[test]
    fn accepts_terobit_v1() {
        let wasm = module_importing(&[("terobit_v1", "log"), ("terobit_v1", "set_title")]);
        check_module_imports(&wasm).unwrap();
    }

    #[test]
    fn accepts_no_imports() {
        check_module_imports(&module_importing(&[])).unwrap();
    }

    #[test]
    fn refuses_other_modules() {
        for module in [
            "host",
            "env",
            "wasi_snapshot_preview1",
            "terobit_v2",
            "terobit_v1x",
        ] {
            let wasm = module_importing(&[("terobit_v1", "log"), (module, "f")]);
            match check_module_imports(&wasm) {
                Err(ModuleImportError::ForeignImport { module: m, name }) => {
                    assert_eq!((m.as_str(), name.as_str()), (module, "f"));
                }
                other => panic!("`{module}` should be refused, got {other:?}"),
            }
        }
    }

    #[test]
    fn refuses_garbage() {
        assert!(matches!(
            check_module_imports(b"not wasm"),
            Err(ModuleImportError::Parse { .. })
        ));
    }

    fn wat(text: &str) -> Vec<u8> {
        match wat::parse_str(text) {
            Ok(bytes) => bytes,
            Err(e) => panic!("bad test module: {e}"),
        }
    }

    #[test]
    fn every_import_kind_from_a_host_module_is_accepted() {
        let wasm = wat(r#"(module
            (import "terobit_v1" "f" (func))
            (import "terobit_v1" "m" (memory 1))
            (import "terobit_v1" "t" (table 1 funcref))
            (import "terobit_v1" "g" (global i32)))"#);
        check_module_imports(&wasm).unwrap();
    }

    #[test]
    fn every_import_kind_from_another_module_is_refused() {
        for import in [
            r#"(import "env" "memory" (memory 1))"#,
            r#"(import "env" "table" (table 1 funcref))"#,
            r#"(import "env" "g" (global i32))"#,
            r#"(import "wasi_snapshot_preview1" "fd_write" (func (param i32 i32 i32 i32) (result i32)))"#,
        ] {
            let wasm = wat(&format!("(module {import})"));
            assert!(
                matches!(
                    check_module_imports(&wasm),
                    Err(ModuleImportError::ForeignImport { .. })
                ),
                "{import}"
            );
        }
    }

    #[test]
    fn module_names_must_match_exactly() {
        for module in [
            "",
            "Terobit_v1",
            "TEROBIT_V1",
            "terobit_v1 ",
            " terobit_v1",
            "terobit_v1\0",
            "terobit_v\u{0031}\u{0301}",
            "terobit-v1",
            "terobit_v01",
            "terobit",
        ] {
            let wasm = module_importing(&[(module, "f")]);
            assert!(
                matches!(
                    check_module_imports(&wasm),
                    Err(ModuleImportError::ForeignImport { .. })
                ),
                "{module:?}"
            );
        }
    }

    #[test]
    fn the_first_foreign_import_is_reported_after_good_ones() {
        let wasm = module_importing(&[("terobit_v1", "a"), ("env", "b"), ("wasi", "c")]);
        match check_module_imports(&wasm) {
            Err(ModuleImportError::ForeignImport { module, name }) => {
                assert_eq!((module.as_str(), name.as_str()), ("env", "b"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_component_is_refused() {
        let component = wat("(component)");
        assert!(matches!(
            check_module_imports(&component),
            Err(ModuleImportError::Component)
        ));
    }

    #[test]
    fn empty_and_header_only_input() {
        assert!(matches!(
            check_module_imports(b""),
            Err(ModuleImportError::Parse { .. })
        ));
        // the header alone is a valid empty module
        check_module_imports(b"\0asm\x01\0\0\0").unwrap();
        for bad in [
            &b"\0asm"[..],
            b"\0asm\x02\0\0\0",
            b"\0ASM\x01\0\0\0",
            b"\0asm\x01\0\0",
        ] {
            assert!(check_module_imports(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn every_truncation_of_a_module_is_handled() {
        let wasm = wat(r#"(module
            (import "terobit_v1" "log" (func (param i32 i32)))
            (import "env" "x" (func))
            (memory (export "memory") 1)
            (func (export "_terobit_v1_main") i32.const 0 i32.const 0 call 0))"#);
        // the whole module has a foreign import, so it fails. its prefixes
        // fail or pass depending on where they're cut, but none may panic
        for len in 0..=wasm.len() {
            let _ = check_module_imports(&wasm[..len]);
        }
        assert!(check_module_imports(&wasm).is_err());
    }

    #[test]
    fn every_single_byte_flip_is_handled() {
        let wasm = module_importing(&[("terobit_v1", "log"), ("terobit_v1", "set_title")]);
        for at in 0..wasm.len() {
            for value in [0x00, 0x7f, 0x80, 0xff] {
                let mut bad = wasm.clone();
                bad[at] = value;
                if matches!(check_module_imports(&bad), Ok(())) {
                    // whatever still parses may only import host modules
                    for payload in wasmparser::Parser::new(0).parse_all(&bad).flatten() {
                        if let wasmparser::Payload::ImportSection(reader) = payload {
                            for import in reader.into_imports().flatten() {
                                assert!(HOST_MODULES.contains(&import.module));
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn many_imports_are_checked_one_by_one() {
        let mut text = String::from("(module");
        for i in 0..5_000 {
            let _ = write!(text, r#" (import "terobit_v1" "f{i}" (func))"#);
        }
        text.push_str(r#" (import "env" "last" (func)))"#);
        match check_module_imports(&wat(&text)) {
            Err(ModuleImportError::ForeignImport { name, .. }) => assert_eq!(name, "last"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_huge_declared_import_count_is_an_error_not_an_allocation() {
        // an import section claiming 2^32 - 1 imports in a few bytes
        let mut wasm = b"\0asm\x01\0\0\0".to_vec();
        wasm.extend_from_slice(&[0x02, 0x05, 0xff, 0xff, 0xff, 0xff, 0x0f]);
        assert!(matches!(
            check_module_imports(&wasm),
            Err(ModuleImportError::Parse { .. })
        ));
    }

    #[test]
    fn imports_are_checked_not_whole_module_validity() {
        // the checker reads structure only, so code that wouldn't validate
        // passes here and is refused when wasmtime compiles it
        let wasm = wat(r"(module (func (result i32) i32.const 0))");
        check_module_imports(&wasm).unwrap();
    }
}
