//! Seed inputs for `sandbox_paths`, written in the byte format `arbitrary`
//! reads them back from, so a seed decodes to exactly the case it names
//!
//! a `Vec` is a 1 byte before each element and a 0 after the last, an enum a
//! little-endian `u32` scaled onto its variants, and integers their
//! little-endian bytes.
//!
//! The replay test checks every seed decodes to what it was built from, so a
//! change to the input types shows up there.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

use terobit_v1_abi::ecs::components::body::BODY_KIND_DYNAMIC;

use super::{Comp, F, FuzzInput, Op, Seed, Stage};

/// Writes `arbitrary`'s format.
#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    /// The `u32` the derive reads to pick variant `k` of `n`:
    /// `(u32 * n) >> 32 == k`.
    fn variant(&mut self, k: u64, n: u64) {
        let x = (k << 32).div_ceil(n);
        self.0.extend((x as u32).to_le_bytes());
    }

    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }

    fn u16(&mut self, v: u16) {
        self.0.extend(v.to_le_bytes());
    }

    fn f(&mut self, f: F) {
        match f {
            F::Small(n) => {
                self.variant(0, 3);
                self.u8(n as u8);
            }
            F::Bits(bits) => {
                self.variant(1, 3);
                self.0.extend(bits.to_le_bytes());
            }
            F::Special(s) => {
                self.variant(2, 3);
                self.u8(s);
            }
        }
    }

    fn list<T>(&mut self, items: &[T], mut each: impl FnMut(&mut Self, &T)) {
        for item in items {
            self.u8(1);
            each(self, item);
        }
        self.u8(0);
    }

    fn comp(&mut self, c: &Comp) {
        self.u8(c.kind);
        for f in c.f {
            self.f(f);
        }
        self.u8(c.tag);
        self.u8(c.torn);
    }

    /// Only the ops the seeds use.
    fn op(&mut self, op: &Op) {
        const OPS: u64 = 17;
        match op {
            Op::Write { target, comp } => {
                self.variant(7, OPS);
                self.u8(*target);
                self.comp(comp);
            }
            Op::Query {
                kind,
                f,
                tag,
                flags,
                exclude,
                capacity,
            } => {
                self.variant(13, OPS);
                self.u8(*kind);
                for f in f {
                    self.f(*f);
                }
                self.0.extend([*tag, *flags, *exclude, *capacity]);
            }
            Op::Flush => self.variant(6, OPS),
            other => unreachable!("seeds don't use {other:?}"),
        }
    }

    fn stage(&mut self, s: &Stage) {
        self.list(&s.host, |_, _| unreachable!("seeds have no host ops"));
        self.list(&s.ops, Self::op);
        self.u16(s.notices_ptr);
        self.u16(s.status_ptr);
        self.u16(s.contacts_ptr);
        self.u8(s.ticks);
    }
}

/// The bytes `arbitrary` decodes into `input`.
pub fn encode(input: &FuzzInput) -> Vec<u8> {
    let mut w = Writer::default();
    w.list(&input.seeds, |w, seed| {
        w.u8(seed.owner);
        w.list(&seed.comps, Writer::comp);
    });
    w.list(&input.terms, |w, (a, b)| {
        w.u8(*a);
        w.u8(*b);
    });
    w.list(&input.stages, Writer::stage);
    w.0
}

fn small(v: f32) -> F {
    F::Small((v * 4.0).round() as i8)
}

/// A known component: `kind` is its `kind_of` index.
fn comp(kind: u8, values: &[f32], tag: u8) -> Comp {
    let mut f = [F::Small(0); 10];
    for (slot, v) in f.iter_mut().zip(values) {
        *slot = small(*v);
    }
    Comp {
        kind,
        f,
        tag,
        torn: 0,
    }
}

fn at(translation: [f32; 3]) -> Comp {
    let [x, y, z] = translation;
    comp(0, &[x, y, z, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0], 0)
}

/// A collider: `shape` and sizes, density 1, friction 0.5, every group;
/// `tag` adds the sensor (5) and reports events (15) parts.
fn collider(size: [f32; 3], extra: u8) -> Comp {
    let mut c = comp(6, &[size[0], size[1], size[2], 1.0, 0.5, 0.0], extra);
    // memberships and filter: every group
    c.f[6] = F::Bits(u32::MAX);
    c.f[7] = F::Bits(u32::MAX);
    c
}

/// A dynamic body. The fuzz `Comp` packs the kind, CCD, sleeping and the
/// locked axes into one tag, and only tag 0 is a plain dynamic body, so
/// the seed's bodies never sleep.
fn dynamic() -> Comp {
    const _: () = assert!(BODY_KIND_DYNAMIC == 0);
    comp(5, &[1.0, 0.0, 0.0], 0)
}

fn velocity() -> Comp {
    comp(7, &[], 0)
}

/// A ray straight down from `from`, every hit, as the module's looks.
fn look(from: [f32; 3]) -> Op {
    let mut f = [F::Small(0); 10];
    for (slot, v) in f
        .iter_mut()
        .zip([from[0], from[1], from[2], 0.0, -1.0, 0.0, 30.0])
    {
        *slot = small(v);
    }
    Op::Query {
        kind: 1,
        f,
        tag: 0,
        flags: 0,
        exclude: 0,
        capacity: 5,
    }
}

/// The `physics_cubes1` scene in the module's hands, as far as the fuzz input
/// can hold it (24 entities, bodies that never sleep)
///
/// its fixed ground, a 3 x 3 x 2 stack, the hopper (reporting contacts) and the
/// sensor zone, and two of the neighbor's cubes, owned by the other module.
///
/// Then stages of ticks with the hopper's hops and the module's looks.
#[must_use]
pub fn physics_cubes1() -> FuzzInput {
    let mut seeds = vec![Seed {
        owner: 0,
        comps: vec![at([0.0, -0.5, 0.0]), collider([15.0, 0.5, 15.0], 0)],
    }];
    for layer in 0..2 {
        for row in 0..3 {
            for column in 0..3 {
                seeds.push(Seed {
                    owner: 0,
                    comps: vec![
                        at([column as f32 - 1.0, 0.5 + layer as f32, row as f32 - 1.0]),
                        dynamic(),
                        collider([0.5; 3], 0),
                        velocity(),
                    ],
                });
            }
        }
    }
    // the hopper, reporting events (tag 15)
    seeds.push(Seed {
        owner: 1,
        comps: vec![
            at([-6.0, 0.5, 0.0]),
            dynamic(),
            collider([0.5; 3], 15),
            velocity(),
        ],
    });
    // the sensor zone (tag 5), reporting events (tag 15)
    seeds.push(Seed {
        owner: 1,
        comps: vec![at([-3.0, 1.0, 0.0]), collider([1.0, 1.0, 1.5], 20)],
    });
    // the neighbor's row
    for x in [-2.0, 0.0] {
        seeds.push(Seed {
            owner: 3,
            comps: vec![at([x, 0.5, -4.0]), dynamic(), collider([0.5; 3], 0)],
        });
    }
    let hop = |toward: [f32; 3]| Op::Write {
        // the hopper is the module's 20th entity
        target: 19,
        comp: comp(9, &toward, 0),
    };
    let stage = |ops: Vec<Op>| Stage {
        host: Vec::new(),
        ops,
        notices_ptr: 0,
        status_ptr: 0,
        contacts_ptr: 0,
        ticks: 2,
    };
    let stages = vec![
        stage(vec![look([0.0, 20.0, 0.0]), look([0.0, 20.0, -4.0])]),
        stage(vec![hop([4.0, 5.0, 0.0]), Op::Flush]),
        stage(vec![look([0.0, 20.0, 0.0])]),
        stage(vec![hop([0.0, 5.0, -4.0])]),
        stage(vec![look([0.0, 20.0, -4.0])]),
        stage(vec![]),
    ];
    FuzzInput {
        seeds,
        // the query reads transforms and colliders
        terms: vec![(0, 0), (0, 6)],
        stages,
    }
}
