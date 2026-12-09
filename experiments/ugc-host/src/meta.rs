//! Parser for the metadata text a script returns from `ugc_meta_<sys>`.
//! Pure and allocation-bounded: it runs on hostile input (see the fuzz test).

use std::fmt;

pub const MAX_META_BYTES: usize = 16 * 1024;
pub const MAX_QUERIES: usize = 16;
pub const MAX_TERMS: usize = 16;
pub const MAX_READERS: usize = 8;
pub const MAX_WRITERS: usize = 8;
pub const MAX_NAME: usize = 64;
pub const MAX_COMPONENT_SIZE: usize = 4096;
pub const MAX_GUEST_ID: u32 = 1 << 16;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    Engine,
    Script,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verb {
    Read,
    Write,
    With,
    Without,
    Changed,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CompRef {
    pub kind: Kind,
    pub name: String,
    pub size: usize,
    pub align: usize,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Term {
    pub verb: Verb,
    pub comp: CompRef,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct QueryMeta {
    /// The id the guest wants back in `ugc_prepare`.
    pub guest_id: u32,
    pub terms: Vec<Term>,
}

impl QueryMeta {
    /// Read/write terms, in the order the guest lays out columns.
    pub fn columns(&self) -> impl Iterator<Item = &Term> {
        self.terms.iter().filter(|t| matches!(t.verb, Verb::Read | Verb::Write))
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MsgMeta {
    pub guest_id: u32,
    pub name: String,
    pub size: usize,
    pub align: usize,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct SystemMeta {
    pub name: String,
    pub queries: Vec<QueryMeta>,
    pub time: bool,
    pub commands: bool,
    pub writers: Vec<MsgMeta>,
    pub readers: Vec<MsgMeta>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct MetaError {
    pub line: usize,
    pub msg: String,
}

impl fmt::Display for MetaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "script metadata line {}: {}", self.line, self.msg)
    }
}
impl std::error::Error for MetaError {}

pub fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_NAME
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !s.as_bytes()[0].is_ascii_digit()
}

fn num(s: Option<&str>, max: usize) -> Result<usize, String> {
    let s = s.ok_or("missing number")?;
    if s.is_empty() || s.len() > 10 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("bad number {s:?}"));
    }
    let v: usize = s.parse().map_err(|_| format!("bad number {s:?}"))?;
    if v > max {
        return Err(format!("{v} is over the limit of {max}"));
    }
    Ok(v)
}

fn layout(size: Option<&str>, align: Option<&str>) -> Result<(usize, usize), String> {
    let size = num(size, MAX_COMPONENT_SIZE)?;
    let align = num(align, 8)?;
    if !align.is_power_of_two() || size % align != 0 {
        return Err(format!("bad layout: size {size}, align {align}"));
    }
    Ok((size, align))
}

fn name(s: Option<&str>) -> Result<String, String> {
    let s = s.ok_or("missing name")?;
    if !valid_name(s) {
        return Err(format!("bad name {:?}", s.chars().take(80).collect::<String>()));
    }
    Ok(s.to_owned())
}

/// Parse one system's metadata. `expected` is the name from the export.
pub fn parse(text: &str, expected: &str) -> Result<SystemMeta, MetaError> {
    let err = |line: usize, msg: String| MetaError { line, msg };
    if text.len() > MAX_META_BYTES {
        return Err(err(0, format!("{} bytes is over the limit of {MAX_META_BYTES}", text.len())));
    }
    let mut lines = text.lines().enumerate().map(|(i, l)| (i + 1, l.trim()));
    let mut next = || lines.next().ok_or_else(|| err(0, "unexpected end".into()));

    let (n, l) = next()?;
    if l != "ugc 1" {
        return Err(err(n, format!("unsupported ABI header {:?}", l.chars().take(32).collect::<String>())));
    }
    let (n, l) = next()?;
    let mut w = l.split(' ');
    if w.next() != Some("system") {
        return Err(err(n, "expected `system <name>`".into()));
    }
    let sys = name(w.next()).map_err(|m| err(n, m))?;
    if sys != expected || w.next().is_some() {
        return Err(err(n, format!("system name {sys:?} doesn't match export {expected:?}")));
    }
    let mut m = SystemMeta { name: sys, ..Default::default() };
    let mut in_query: Option<QueryMeta> = None;
    loop {
        let (n, l) = next()?;
        let mut w = l.split(' ');
        let head = w.next().unwrap_or("");
        let r: Result<(), String> = (|| {
            if let Some(q) = in_query.as_mut() {
                match head {
                    "entity" => {}
                    "endquery" => {
                        let q = in_query.take().unwrap();
                        if m.queries.len() >= MAX_QUERIES {
                            return Err(format!("more than {MAX_QUERIES} queries"));
                        }
                        m.queries.push(q);
                    }
                    "read" | "write" | "with" | "without" | "changed" => {
                        let verb = match head {
                            "read" => Verb::Read,
                            "write" => Verb::Write,
                            "with" => Verb::With,
                            "without" => Verb::Without,
                            _ => Verb::Changed,
                        };
                        let kind = match w.next() {
                            Some("e") => Kind::Engine,
                            Some("s") => Kind::Script,
                            k => return Err(format!("bad kind {k:?}")),
                        };
                        let name = name(w.next())?;
                        let (size, align) = layout(w.next(), w.next())?;
                        if q.terms.len() >= MAX_TERMS {
                            return Err(format!("more than {MAX_TERMS} terms in a query"));
                        }
                        let cols = matches!(verb, Verb::Read | Verb::Write);
                        let dup = q.terms.iter().any(|t| {
                            t.comp.name == name
                                && t.comp.kind == kind
                                && (t.verb == verb || (cols && matches!(t.verb, Verb::Read | Verb::Write)))
                        });
                        if dup {
                            return Err(format!("{name} appears twice in one query"));
                        }
                        q.terms.push(Term { verb, comp: CompRef { kind, name, size, align } });
                    }
                    _ => return Err("unknown query directive".into()),
                }
                return if w.next().is_some() { Err("trailing words".into()) } else { Ok(()) };
            }
            match head {
                "query" => {
                    let id = num(w.next(), MAX_GUEST_ID as usize)? as u32;
                    if m.queries.iter().any(|q| q.guest_id == id) {
                        return Err(format!("duplicate query id {id}"));
                    }
                    in_query = Some(QueryMeta { guest_id: id, terms: vec![] });
                }
                "res" => match w.next() {
                    Some("time") if !m.time => m.time = true,
                    r => return Err(format!("unknown or repeated resource {r:?}")),
                },
                "commands" => m.commands = true,
                "msgw" | "msgr" => {
                    let guest_id = if head == "msgr" { num(w.next(), MAX_GUEST_ID as usize)? as u32 } else { 0 };
                    let name = name(w.next())?;
                    let (size, align) = layout(w.next(), w.next())?;
                    let mm = MsgMeta { guest_id, name, size, align };
                    if head == "msgr" {
                        if m.readers.len() >= MAX_READERS || m.readers.iter().any(|r| r.guest_id == guest_id) {
                            return Err("too many or duplicate message readers".into());
                        }
                        m.readers.push(mm);
                    } else {
                        if m.writers.len() >= MAX_WRITERS {
                            return Err("too many message writers".into());
                        }
                        m.writers.push(mm);
                    }
                }
                "end" => return Err(String::new()),
                _ => return Err(format!("unknown directive {:?}", head.chars().take(32).collect::<String>())),
            }
            if w.next().is_some() { Err("trailing words".into()) } else { Ok(()) }
        })();
        match r {
            Ok(()) => {}
            Err(e) if e.is_empty() => break,
            Err(e) => return Err(err(n, e)),
        }
    }
    if in_query.is_some() {
        return Err(err(0, "unterminated query".into()));
    }
    Ok(m)
}
