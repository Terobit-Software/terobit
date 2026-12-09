//! Randomized tests of everything the host parses from guests: metadata
//! text, command streams, and the whole staging ABI (random guests whose
//! pointers and buffers are garbage, run against a live world).
//!
//! Iterations: `UGC_FUZZ_ITERS` (default 20000 for the parsers, /100 for
//! whole guests).

mod common;

use bevy_ecs::prelude::*;
use bevy_transform::components::Transform;
use common::wat::{DEFAULT_META, Guest};
use common::*;
use ugc_host::{UgcConfig, UgcScripts, cmds, load_script, meta};

fn iters() -> usize {
    std::env::var("UGC_FUZZ_ITERS").ok().and_then(|v| v.parse().ok()).unwrap_or(20_000)
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T {
        &v[self.below(v.len())]
    }
}

const SEEDS: &[&str] = &[
    DEFAULT_META,
    "ugc 1\nsystem s\nquery 0\n  entity\n  read e Transform 40 4\n  write s Vel 12 4\n  with s Tag 0 1\n  without s Dead 4 4\n  changed e Transform 40 4\nendquery\nquery 7\n  entity\n  read s Target 8 8\nendquery\nres time\ncommands\nmsgw Hit 16 8\nmsgr 0 Hit 16 8\nend",
];
const TOKENS: &[&str] = &[
    "ugc", "1", "system", "s", "query", "endquery", "entity", "read", "write", "with", "without", "changed", "e", "s",
    "Transform", "40", "4", "0", "8", "4096", "4097", "99999999999", "-1", "res", "time", "commands", "msgw", "msgr",
    "end", "\n", " ", "  ", "\t", "é", "\0", "../x", "",
];

fn mutate_text(rng: &mut Rng) -> String {
    let base = *rng.pick(SEEDS);
    let mut words: Vec<String> = base.split_inclusive([' ', '\n']).map(str::to_owned).collect();
    for _ in 0..1 + rng.below(6) {
        let i = rng.below(words.len() + 1);
        match rng.below(4) {
            0 if !words.is_empty() => {
                words.remove(i.min(words.len() - 1));
            }
            1 => words.insert(i, rng.pick(TOKENS).to_string()),
            2 if !words.is_empty() => {
                let j = i.min(words.len() - 1);
                words[j] = rng.pick(TOKENS).to_string();
            }
            _ => {
                let j = rng.below(words.len());
                let w = words[j].clone();
                words.insert(i, w);
            }
        }
    }
    let mut s = words.concat();
    if rng.below(20) == 0 {
        // Raw byte noise, kept valid UTF-8.
        let mut b = s.into_bytes();
        for _ in 0..rng.below(8) {
            let i = rng.below(b.len().max(1));
            if i < b.len() {
                b[i] = (rng.next() % 128) as u8;
            }
        }
        s = String::from_utf8_lossy(&b).into_owned();
    }
    s
}

#[test]
fn metadata_parser_survives_mutation() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut accepted = 0;
    for _ in 0..iters() {
        let t = mutate_text(&mut rng);
        if let Ok(m) = meta::parse(&t, "s") {
            accepted += 1;
            // Anything accepted respects the limits.
            assert!(m.queries.len() <= meta::MAX_QUERIES);
            for q in &m.queries {
                assert!(q.terms.len() <= meta::MAX_TERMS);
                for t in &q.terms {
                    assert!(meta::valid_name(&t.comp.name));
                    assert!(t.comp.size <= meta::MAX_COMPONENT_SIZE && t.comp.align.is_power_of_two());
                }
            }
        }
    }
    eprintln!("metadata: {accepted}/{} mutants accepted", iters());
    assert!(accepted > 0);
}

fn rand_cmd(rng: &mut Rng, out: &mut Vec<u8>, ents: &[u64]) {
    let name = |rng: &mut Rng, out: &mut Vec<u8>| {
        let n = *rng.pick(&["Transform", "Vel", "Junk", "Seen", "", "bad name", "x"]);
        out.push(*rng.pick(&[b'e', b's', b'q']));
        out.push(n.len() as u8);
        out.extend_from_slice(n.as_bytes());
    };
    let value = |rng: &mut Rng, out: &mut Vec<u8>| {
        name(rng, out);
        let n = *rng.pick(&[0usize, 4, 12, 40, 64, 5000]);
        out.extend_from_slice(&(n as u32).to_le_bytes());
        for _ in 0..n.min(64) {
            out.push(*rng.pick(&[0u8, 0x3f, 0x80, 0xff]));
        }
    };
    let ent = |rng: &mut Rng| if rng.below(2) == 0 { *rng.pick(ents) } else { rng.next() };
    match rng.below(6) {
        0 => {
            out.push(cmds::op::SPAWN);
            let n = rng.below(4);
            out.extend_from_slice(&(n as u16).to_le_bytes());
            for _ in 0..n {
                value(rng, out);
            }
        }
        1 => {
            out.push(cmds::op::DESPAWN);
            out.extend_from_slice(&ent(rng).to_le_bytes());
        }
        2 => {
            out.push(cmds::op::INSERT);
            out.extend_from_slice(&ent(rng).to_le_bytes());
            value(rng, out);
        }
        3 => {
            out.push(cmds::op::REMOVE);
            out.extend_from_slice(&ent(rng).to_le_bytes());
            name(rng, out);
        }
        4 => {
            out.push(cmds::op::MESSAGE);
            out.push(3);
            out.extend_from_slice(b"Hit");
            out.extend_from_slice(&16u32.to_le_bytes());
            out.extend_from_slice(&[0; 16]);
        }
        _ => {
            for _ in 0..rng.below(16) {
                out.push(rng.next() as u8);
            }
        }
    }
}

#[test]
fn command_parser_survives_random_streams() {
    let mut rng = Rng(0x0123_4567_89ab_cdef);
    let ents: Vec<u64> = (0..16).map(|i| i | (1 << 32)).collect();
    let mut parsed = 0;
    for _ in 0..iters() {
        let mut b = Vec::new();
        for _ in 0..rng.below(10) {
            rand_cmd(&mut rng, &mut b, &ents);
        }
        if rng.below(4) == 0 && !b.is_empty() {
            let cut = rng.below(b.len());
            b.truncate(cut);
        }
        let (c, _) = cmds::parse(&b, 8);
        assert!(c.len() <= 8);
        parsed += c.len();
    }
    eprintln!("commands: {parsed} parsed");
    assert!(parsed > 0);
}

/// Whole-ABI fuzz: random raw guests (random tables, pointers, memory
/// contents and command streams aimed at real entities) against a live
/// world. The host must never panic, engine data must stay valid, and
/// entities the scripts don't own must survive.
#[test]
fn random_guests_cannot_hurt_the_world() {
    let n_guests = (iters() / 100).clamp(20, 500);
    let mut rng = Rng(0xfeed_face_cafe_beef);
    let mut app = script_app(UgcConfig::default());
    let ents: Vec<Entity> = (0..64).map(|i| app.world_mut().spawn(transform(i)).id()).collect();
    let bits: Vec<u64> = ents.iter().map(|e| e.to_bits()).collect();
    let (mut loaded, mut disabled) = (0, 0);
    let mut ids = Vec::new();
    for g in 0..n_guests {
        // Random command stream aimed at real entities, stored at 20000.
        let mut stream = Vec::new();
        for _ in 0..rng.below(12) {
            rand_cmd(&mut rng, &mut stream, &bits);
        }
        let stream_hex: String = stream.iter().map(|b| format!("\\{b:02x}")).collect();
        let rnd_ptr = |rng: &mut Rng| -> u32 {
            match rng.below(6) {
                0 => rng.next() as u32,
                1 => 0x1ffff - rng.below(64) as u32,
                2 => 16384 + 4 * rng.below(64) as u32,
                _ => 16384,
            }
        };
        let (ents_p, data_p, dirty_p) = (rnd_ptr(&mut rng), rnd_ptr(&mut rng), 49152 + rng.below(64) as u32);
        let rows_expr = match rng.below(6) {
            0 => format!("(i32.const {})", rng.next() as u32),
            _ => "(local.get 1)".to_owned(),
        };
        let fill = *rng.pick(&["0x00", "0x3f", "0x40", "0x7f", "0x80", "0xff", "0x41"]);
        let meta = if rng.below(3) == 0 {
            "ugc 1\nsystem s\nquery 0\n  entity\n  write e Transform 40 4\nendquery\nquery 1\n  entity\n  write s Junk 64 1\nendquery\ncommands\nmsgw Hit 16 8\nend"
        } else {
            DEFAULT_META
        };
        let guest = Guest {
            meta: meta.into(),
            prepare: format!(
                "(i32.store (i32.const 4096) {rows_expr}) (i32.store (i32.const 4100) (i32.const {ents_p})) \
                 (i32.store (i32.const 4108) (i32.const {data_p})) (i32.store (i32.const 4112) (i32.const {dirty_p})) \
                 (if (i32.eq (local.get 0) (i32.const 1)) (then (i32.store (i32.const 4104) (i32.const 1)))) (i32.const 4096)"
            ),
            run: format!(
                "(memory.fill (i32.const {data_p}) (i32.const {fill}) (i32.const {})) \
                 (memory.fill (i32.const 49152) (i32.const {}) (i32.const 64))",
                rng.below(3000),
                rng.below(2)
            )
            .replace(&format!("(i32.const {data_p}) (i32.const {fill}) (i32.const"), &format!("(i32.const {}) (i32.const {fill}) (i32.const", data_p.min(0x1f000))),
            out: format!(
                "(i32.store (i32.const 128) (i32.const 20000)) (i32.store (i32.const 132) (i32.const {})) (i32.const 128)",
                if rng.below(8) == 0 { rng.next() as u32 } else { stream.len() as u32 }
            ),
            extra: format!(r#"(data (i32.const 20000) "{stream_hex}")"#),
            ..Default::default()
        };
        match load_script(app.world_mut(), &format!("g{g}"), &guest.bytes()) {
            Ok(id) => {
                loaded += 1;
                ids.push(id);
            }
            Err(e) => panic!("valid metadata should load: {e:#}"),
        }
        step(&mut app);
        step(&mut app);
        // Every original entity still exists with a valid Transform.
        for &e in &ents {
            let t = app.world().get::<Transform>(e).expect("host entity survived");
            assert!(t.translation.is_finite() && t.scale.is_finite() && (t.rotation.length() - 1.0).abs() < 1e-3);
        }
    }
    for id in ids {
        disabled += app.world().resource::<UgcScripts>().status(id).disabled.is_some() as usize;
    }
    let w = app.world_mut();
    let owned = w.query::<&ugc_host::ScriptOwned>().iter(w).count();
    eprintln!("ABI fuzz: {loaded} guests, {disabled} disabled, {owned} script-owned entities spawned");
}
