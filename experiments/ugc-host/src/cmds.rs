//! Parser for the command stream a script leaves at `ugc_out`. Pure and
//! bounded: it runs on hostile bytes (see the fuzz test).

use crate::meta::{Kind, MAX_COMPONENT_SIZE, valid_name};

pub mod op {
    pub const SPAWN: u8 = 1;
    pub const DESPAWN: u8 = 2;
    pub const INSERT: u8 = 3;
    pub const REMOVE: u8 = 4;
    pub const MESSAGE: u8 = 5;
}

pub const MAX_BUNDLE: usize = 16;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Value {
    pub kind: Kind,
    pub name: String,
    pub bytes: Vec<u8>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Cmd {
    Spawn(Vec<Value>),
    Despawn(u64),
    Insert(u64, Value),
    Remove(u64, Kind, String),
    Message(String, Vec<u8>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum CmdError {
    /// The stream is malformed at this byte offset; everything before it
    /// was parsed.
    Malformed(usize),
    /// More than `max` commands; the first `max` were parsed.
    TooMany,
}

struct R<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> R<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let s = self.b.get(self.at..end)?;
        self.at = end;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn name(&mut self) -> Option<String> {
        let n = self.u8()? as usize;
        let s = std::str::from_utf8(self.take(n)?).ok()?;
        valid_name(s).then(|| s.to_owned())
    }
    fn kind(&mut self) -> Option<Kind> {
        match self.u8()? {
            b'e' => Some(Kind::Engine),
            b's' => Some(Kind::Script),
            _ => None,
        }
    }
    fn bytes(&mut self) -> Option<Vec<u8>> {
        let n = self.u32()? as usize;
        if n > MAX_COMPONENT_SIZE {
            return None;
        }
        Some(self.take(n)?.to_vec())
    }
    fn value(&mut self) -> Option<Value> {
        let kind = self.kind()?;
        let name = self.name()?;
        Some(Value { kind, name, bytes: self.bytes()? })
    }
    fn cmd(&mut self) -> Option<Cmd> {
        Some(match self.u8()? {
            op::SPAWN => {
                let n = self.u16()? as usize;
                if n > MAX_BUNDLE {
                    return None;
                }
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    v.push(self.value()?);
                }
                Cmd::Spawn(v)
            }
            op::DESPAWN => Cmd::Despawn(self.u64()?),
            op::INSERT => Cmd::Insert(self.u64()?, self.value()?),
            op::REMOVE => {
                let e = self.u64()?;
                let k = self.kind()?;
                Cmd::Remove(e, k, self.name()?)
            }
            op::MESSAGE => {
                let n = self.name()?;
                Cmd::Message(n, self.bytes()?)
            }
            _ => return None,
        })
    }
}

/// Parse up to `max` commands. On error, returns what parsed cleanly so
/// far alongside the error; the host decides whether to apply a prefix.
pub fn parse(bytes: &[u8], max: usize) -> (Vec<Cmd>, Option<CmdError>) {
    let mut r = R { b: bytes, at: 0 };
    let mut out = Vec::new();
    while r.at < bytes.len() {
        if out.len() >= max {
            return (out, Some(CmdError::TooMany));
        }
        let start = r.at;
        match r.cmd() {
            Some(c) => out.push(c),
            None => return (out, Some(CmdError::Malformed(start))),
        }
    }
    (out, None)
}
