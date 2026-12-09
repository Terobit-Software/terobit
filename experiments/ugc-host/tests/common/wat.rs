//! Hand-rolled raw-ABI guests (no SDK) for attacking the host directly.

pub const DEFAULT_META: &str = "ugc 1\nsystem s\nquery 0\n  entity\n  write e Transform 40 4\nendquery\ncommands\nend";

/// A raw guest. Every field is a WAT fragment; defaults form a well-behaved
/// script with one system `s` writing Transform.
pub struct Guest {
    pub imports: String,
    pub start: String,
    pub meta: String,
    /// Body of `ugc_meta_s` (must leave an i64).
    pub meta_body: Option<String>,
    /// Body of `ugc_prepare` (params: query, rows; must leave an i32).
    pub prepare: String,
    pub globals: String,
    pub out: String,
    pub run: String,
    pub extra: String,
    pub pages: u32,
}

impl Default for Guest {
    fn default() -> Self {
        Guest {
            imports: String::new(),
            start: String::new(),
            meta: DEFAULT_META.into(),
            meta_body: None,
            // Table at 4096: [rows, ents=8192, ncols=1, data=16384, dirty=49152]
            prepare: "(i32.store (i32.const 4096) (local.get 1)) (i32.const 4096)".into(),
            globals: "(i32.const 64)".into(),
            out: "(i32.const 128)".into(),
            run: String::new(),
            extra: String::new(),
            pages: 2,
        }
    }
}

fn esc(s: &str) -> String {
    s.bytes().map(|b| format!("\\{b:02x}")).collect()
}

impl Guest {
    pub fn wat(&self) -> String {
        let meta_body = self
            .meta_body
            .clone()
            .unwrap_or_else(|| format!("(i64.const {})", (1024u64 << 32) | self.meta.len() as u64));
        format!(
            r#"(module
  {imports}
  (memory (export "memory") {pages})
  (func (export "ugc_abi") (result i32) (i32.const 1))
  (func (export "ugc_meta_s") (result i64) {meta_body})
  (func (export "ugc_run_s") {run})
  (func (export "ugc_prepare") (param i32 i32) (result i32) {prepare})
  (func (export "ugc_prepare_msgs") (param i32 i32) (result i32) (i32.const 512))
  (func (export "ugc_globals") (result i32) {globals})
  (func (export "ugc_out") (result i32) {out})
  {start}
  {extra}
  (data (i32.const 1024) "{meta}")
  (data (i32.const 4096) "\00\00\00\00\00\20\00\00\01\00\00\00\00\40\00\00\00\c0\00\00")
)"#,
            imports = self.imports,
            pages = self.pages,
            run = self.run,
            prepare = self.prepare,
            globals = self.globals,
            out = self.out,
            start = self.start,
            extra = self.extra,
            meta = esc(&self.meta),
        )
    }
    pub fn bytes(&self) -> Vec<u8> {
        ::wat::parse_str(self.wat()).unwrap_or_else(|e| panic!("{e}\n{}", self.wat()))
    }
}
