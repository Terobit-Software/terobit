//! The two sides and the stage loop. See the parent module for what is
//! checked.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]
#![allow(
    clippy::many_single_char_names,
    reason = "short names for coordinates and fixtures"
)]
#![allow(
    clippy::too_many_lines,
    reason = "a table-driven test reads best as one function"
)]

use std::{
    collections::{HashMap, HashSet},
    sync::OnceLock,
};

use bevy::ecs::{entity::Entity, world::World};
use terobit_v1_abi::{
    commands::{CommandStatus, DESPAWN, INSERT, REMOVE, SPAWN},
    ecs::{
        direct::{
            QueryTerm, ACCESS_READ, ACCESS_WITH, ACCESS_WRITE, DIRECT_BAD_COMPONENT, DIRECT_OK,
            MAX_RANGE_ROWS,
        },
        physics::{QueryHit, QueryRequest, HIT_FOREIGN, HIT_HANDLE_REFUSED, QUERY_HIT_LEN},
    },
    handles::{Handle, HANDLE_POOL_LEN, NULL_HANDLE},
    notices::{
        ContactNotices, CONTACT_FLAG_ALL, CONTACT_NOTICE_CAPACITY, CONTACT_OTHER_FOREIGN,
        CONTACT_STOPPED,
    },
};

use super::{
    kind_of,
    model::{abi_bytes, cells_of, index, snapshot, Cells, Model, Rec},
    Comp, FuzzInput, HostOp, Op, Stage, F, KNOWN_IDS, MAX_BYTES, MAX_COMPS, MAX_HOST_OPS, MAX_OPS,
    MAX_SEEDS, MAX_STAGES, MAX_TERMS,
};
use crate::{
    commands::{apply_buffer, parse_prefix, util::decode_components::ComponentKind, write_status},
    contacts::{route_tick, write_contacts},
    direct::{self, Access},
    handles::SlotState,
    host::state::with_world,
    mirror::{sync_mirror, sync_mirrors, vec_guest::VecGuest, writeback_mirrors, ModuleView},
    owned::{drain_despawns, write_notices, ModuleId, ModuleOwned},
    physics_query::{self, QueryKind},
    HostState,
};

/// Bytes of the guest buffer that holds the handle pool (at 0) and takes
/// despawn notices and command statuses.
const POOL_MEMORY: usize = 16 * 1024;
/// Bytes of scratch memory DIRECT calls read and write.
const SCRATCH: usize = 64 * 1024;
/// The module entities of other modules are marked with this.
const OTHER_MODULE: ModuleId = ModuleId(u32::MAX - 7);

fn engine() -> &'static wasmtime::Engine {
    static ENGINE: OnceLock<wasmtime::Engine> = OnceLock::new();
    ENGINE.get_or_init(wasmtime::Engine::default)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Direct,
    Mirror,
}

/// Guest memory of one side.
struct Mem {
    pool: Vec<u8>,
    guest: VecGuest,
    scratch: Vec<u8>,
}

struct Side {
    mode: Mode,
    store: wasmtime::Store<HostState>,
    world: World,
    mem: Mem,
}

impl Side {
    fn new(mode: Mode) -> Self {
        let mut store = wasmtime::Store::new(engine(), HostState::new());
        let mut pool = vec![0; POOL_MEMORY];
        let state = store.data_mut();
        state.handles.set_pool_ptr(Some(0));
        state.handles.service_pool(&mut pool);
        Self {
            mode,
            store,
            world: {
                let mut world = crate::bench_support::world();
                runtime_physics::test_support::add_physics(&mut world, false);
                world
            },
            mem: Mem {
                pool,
                guest: VecGuest::new(64),
                scratch: vec![0; SCRATCH],
            },
        }
    }

    fn ctx(&mut self) -> Ctx<'_> {
        Ctx {
            mode: self.mode,
            state: self.store.data_mut(),
            world: &mut self.world,
            mem: &mut self.mem,
        }
    }
}

/// One side, split, with the world reachable.
struct Ctx<'a> {
    mode: Mode,
    state: &'a mut HostState,
    world: &'a mut World,
    mem: &'a mut Mem,
}

impl Ctx<'_> {
    /// Pops the top handle of the pool, as the SDK does.
    fn take(&mut self) -> Option<Handle> {
        let pool = &mut self.mem.pool;
        let count = u32::from_le_bytes(pool.get(0..4)?.try_into().ok()?);
        if count == 0 || count as usize > terobit_v1_abi::handles::HANDLE_POOL_CAPACITY {
            return None;
        }
        let count = count - 1;
        pool[0..4].copy_from_slice(&count.to_le_bytes());
        let at = 4 + count as usize * 8;
        Some(Handle::from_le_bytes(
            pool.get(at..at + 8)?.try_into().ok()?,
        ))
    }

    fn apply(&mut self, buffer: &[u8]) -> CommandStatus {
        apply_buffer(
            self.world,
            &mut self.mem.pool,
            self.state,
            &parse_prefix(buffer),
        )
    }

    fn sync(&mut self, flush: bool) {
        if self.mode != Mode::Mirror {
            return;
        }
        let world = &mut *self.world;
        let guest = &mut self.mem.guest;
        let HostState {
            id,
            handles,
            queries,
            mirrors,
            ..
        } = &mut *self.state;
        let view = ModuleView {
            module: *id,
            table: handles,
            queries,
        };
        if let Err(e) = sync_mirrors(world, &view, mirrors, guest, flush) {
            panic!("vector guest reserve can't trap: {e}");
        }
    }

    fn writeback(&mut self, flush: bool) {
        if self.mode != Mode::Mirror {
            return;
        }
        let world = &mut *self.world;
        let memory = &mut self.mem.guest.memory;
        let HostState {
            id,
            handles,
            queries,
            mirrors,
            ..
        } = &mut *self.state;
        let view = ModuleView {
            module: *id,
            table: handles,
            queries,
        };
        writeback_mirrors(world, &view, mirrors, memory, flush);
    }

    /// What happens before a stage: despawns drained, despawn and contact
    /// notices written, the pool topped up, mirrors synced. Returns the
    /// contact batch the guest got, if it fit.
    fn begin_stage(&mut self, notices_ptr: u32, contacts_ptr: u32) -> Option<ContactNotices> {
        let HostState {
            id,
            handles,
            notices,
            contacts,
            ..
        } = &mut *self.state;
        drain_despawns(self.world, *id, handles, notices);
        let batch = notices.take_batch();
        if write_notices(&mut self.mem.pool, notices_ptr, &batch).is_err() {
            notices.restore(&batch);
        }
        let batch = contacts.take_batch();
        let written = write_contacts(&mut self.mem.scratch, contacts_ptr, &batch);
        if written.is_err() {
            contacts.restore(&batch);
        }
        self.state.handles.service_pool(&mut self.mem.pool);
        self.sync(false);
        written.ok().map(|()| batch)
    }

    /// Binds `query` and returns its rows' handles, in row order.
    fn direct_rows(&mut self, query: u32) -> Vec<Handle> {
        let rows = {
            let HostState {
                id,
                handles,
                queries,
                ..
            } = &mut *self.state;
            direct::bind(queries, &mut *self.world, *id, handles, query as i32)
        };
        let Ok(rows) = rows else {
            panic!("binding a registered query failed: {rows:?}");
        };
        (0..rows)
            .map(|row| {
                let code = direct::code(
                    "row_handle",
                    direct::row_handle(
                        &self.state.queries,
                        &mut self.mem.scratch,
                        query as i32,
                        row,
                        0,
                    ),
                );
                assert_eq!(code, DIRECT_OK, "row_handle of a bound row");
                let mut bytes = [0u8; 8];
                bytes.copy_from_slice(&self.mem.scratch[0..8]);
                Handle::from_le_bytes(bytes)
            })
            .collect()
    }

    fn direct_set(&mut self, query: u32, row: usize, id: u32, data: &[u8]) -> i32 {
        self.mem.scratch[..data.len()].copy_from_slice(data);
        direct::code(
            "set",
            direct::set(
                &self.state.queries,
                self.world,
                &self.state.handles,
                &self.mem.scratch,
                query as i32,
                row as i32,
                id as i32,
                0,
                data.len() as i32,
            ),
        )
    }

    fn direct_set_range(
        &mut self,
        query: u32,
        first: usize,
        id: u32,
        data: &[u8],
        count: usize,
    ) -> i32 {
        self.mem.scratch[..data.len()].copy_from_slice(data);
        direct::code(
            "set_range",
            direct::set_range(
                &self.state.queries,
                self.world,
                &self.state.handles,
                &self.mem.scratch,
                query as i32,
                id as i32,
                first as i32,
                count as i32,
                0,
                data.len() as i32,
            ),
        )
    }

    /// Asserts nothing is left bound after a stage.
    fn assert_unbound(&self, when: &str) {
        assert!(
            self.state.world.is_none(),
            "{when}: world pointer still set"
        );
        assert!(
            !self.state.queries.has_views(),
            "{when}: DIRECT views still bound"
        );
        assert!(
            !self.state.in_reserve,
            "{when}: still marked inside reserve"
        );
    }
}

/// What the harness tracks across both sides.
struct Shared {
    /// What each side's module entities should hold.
    model: [Model; 2],
    /// Every handle the module has named, stale ones included.
    known: Vec<Handle>,
    /// Entities the module doesn't own, and what they held at the start.
    foreign: Vec<(Entity, Cells)>,
    /// Read-only handles query hits gave the module, released or stale
    /// ones included.
    held: Vec<Handle>,
    query: Option<u32>,
    terms: Vec<(Access, ComponentKind)>,
    /// The guest scribbled on its mirror: its values can't be predicted.
    scribbled: bool,
    /// Mirror cells holding the guest's own bytes, not the host's encoding.
    exempt: HashSet<(Handle, usize)>,
    members: HashSet<Handle>,
    seg: Segment,
    notices_ptr: u32,
    status_ptr: u32,
}

/// What happened since the last flush or stage end.
#[derive(Default)]
struct Segment {
    buffer: Vec<u8>,
    recs: Vec<Rec>,
    written: HashSet<(Handle, usize)>,
    /// Dirty rows the MIRROR writeback should apply and reject.
    m_written: u32,
    m_rejected: u32,
    /// The MIRROR side wrote something.
    m_wrote: bool,
}

pub struct Pair {
    d: Side,
    m: Side,
    sh: Shared,
}

fn push_record(buffer: &mut Vec<u8>, opcode: u32, payload: &[u8]) {
    buffer.extend_from_slice(&opcode.to_le_bytes());
    buffer.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    buffer.extend_from_slice(payload);
}

fn comp_records(comps: &[Comp]) -> (Vec<u8>, Vec<(u32, Vec<u8>)>) {
    let mut bytes = Vec::new();
    let mut parsed = Vec::new();
    for comp in comps.iter().take(MAX_COMPS) {
        bytes.extend_from_slice(&comp.record());
        parsed.push((comp.id(), comp.data_as(None)));
    }
    (bytes, parsed)
}

fn known_id(raw: u8) -> u32 {
    KNOWN_IDS
        .get(raw as usize)
        .map_or_else(|| 11 + u32::from(raw), |id| *id)
}

/// `(handle, cells)` of one side's world, for comparing.
fn side_snapshot(c: &Ctx) -> HashMap<Handle, Cells> {
    snapshot(c.world, &c.state.handles)
}

impl Pair {
    pub fn new(input: &FuzzInput) -> Self {
        let mut pair = Self {
            d: Side::new(Mode::Direct),
            m: Side::new(Mode::Mirror),
            sh: Shared {
                model: [Model::default(), Model::default()],
                known: Vec::new(),
                foreign: Vec::new(),
                held: Vec::new(),
                query: None,
                terms: Vec::new(),
                scribbled: false,
                exempt: HashSet::new(),
                members: HashSet::new(),
                seg: Segment::default(),
                notices_ptr: 0,
                status_ptr: 0,
            },
        };

        // host and other modules' entities first, the same on both sides
        for seed in input.seeds.iter().take(MAX_SEEDS) {
            match seed.owner % 4 {
                2 | 3 => {
                    let mut entities = Vec::new();
                    for side in [&mut pair.d, &mut pair.m] {
                        let mut e = side.world.spawn_empty();
                        if seed.owner % 4 == 3 {
                            e.insert(ModuleOwned {
                                module: OTHER_MODULE,
                                handle: Handle {
                                    slot: 0,
                                    generation: 0,
                                },
                            });
                        }
                        for comp in seed.comps.iter().take(MAX_COMPS) {
                            if let Some(kind) = kind_of(comp.kind)
                                && let Ok(value) =
                                    crate::commands::util::decode_components::decode_component(
                                        kind.id(),
                                        &comp.data_as(Some(kind)),
                                    )
                            {
                                value.insert(&mut e);
                            }
                        }
                        entities.push(e.id());
                    }
                    assert_eq!(entities[0], entities[1], "sides allocate entities alike");
                    let cells = pair
                        .d
                        .world
                        .get_entity(entities[0])
                        .map_or_default(cells_of);
                    pair.sh.foreign.push((entities[0], cells));
                }
                _ => {}
            }
        }
        // the module's seeds, spawned through one command buffer
        let spawns: Vec<Op> = input
            .seeds
            .iter()
            .take(MAX_SEEDS)
            .filter(|s| s.owner % 4 < 2)
            .map(|s| Op::Spawn(s.comps.clone()))
            .collect();
        {
            let Self { d, m, sh } = &mut pair;
            let (mut dc, mut mc) = (d.ctx(), m.ctx());
            for op in &spawns {
                sh.op(&mut dc, &mut mc, op);
            }
            sh.end_segment(&mut dc, &mut mc, false, "seed spawns");
        }

        // the query, then its mirror
        let terms: Vec<QueryTerm> = input
            .terms
            .iter()
            .take(MAX_TERMS)
            .map(|&(access, kind)| QueryTerm {
                access: [ACCESS_WITH, ACCESS_READ, ACCESS_WRITE, 3][access as usize % 4],
                component: known_id(kind),
            })
            .collect();
        let bytes: &[u8] = bytemuck::cast_slice(&terms);
        let codes: Vec<i32> = [&mut pair.d, &mut pair.m]
            .into_iter()
            .map(|side| {
                direct::code(
                    "query_register",
                    side.store
                        .data_mut()
                        .queries
                        .register(bytes)
                        .map(|q| q as i32),
                )
            })
            .collect();
        assert_eq!(codes[0], codes[1], "query registration differs");
        if codes[0] >= 0 {
            let q = codes[0] as u32;
            pair.sh.query = Some(q);
            pair.sh.terms = pair
                .d
                .store
                .data()
                .queries
                .terms(q)
                .map_or_default(<[_]>::to_vec);
            let c = pair.m.ctx();
            let header = c.mem.guest.add_mirror(q, &pair.sh.terms);
            c.state.mirrors.register(q, header);
            let world = &mut *c.world;
            let guest = &mut c.mem.guest;
            let HostState {
                id,
                handles,
                queries,
                mirrors,
                ..
            } = &mut *c.state;
            let view = ModuleView {
                module: *id,
                table: handles,
                queries,
            };
            match sync_mirror(world, &view, mirrors, q, guest) {
                Ok(Ok(())) => {}
                other => panic!("first mirror sync failed: {other:?}"),
            }
        }
        pair.sh.refresh_members();
        pair.check("start", true);
        pair
    }

    pub fn run(mut self, input: &FuzzInput) {
        for (n, stage) in input.stages.iter().take(MAX_STAGES).enumerate() {
            self.stage(n, stage);
        }
    }

    fn stage(&mut self, n: usize, stage: &Stage) {
        let Self { d, m, sh } = self;
        sh.notices_ptr = u32::from(stage.notices_ptr) % 20_000;
        sh.status_ptr = u32::from(stage.status_ptr) % 20_000;

        for op in stage.host.iter().take(MAX_HOST_OPS) {
            sh.host_op(&mut d.ctx(), &mut m.ctx(), op);
        }
        // physics ticks, so queries in this stage see what the last one
        // left; nothing is written back. each routes its contact events
        for _ in 0..=(stage.ticks % 3) {
            for side in [&mut *d, &mut *m] {
                runtime_physics::test_support::step(&mut side.world);
                route_tick(&mut side.world, &mut [side.store.data_mut()]);
            }
        }
        let contacts_ptr = u32::from(stage.contacts_ptr) * 2 % 70_000;
        let batches: Vec<Option<ContactNotices>> = [&mut *d, &mut *m]
            .into_iter()
            .map(|side| side.ctx().begin_stage(sh.notices_ptr, contacts_ptr))
            .collect();
        sh.check_contacts(batches[0].as_ref(), batches[1].as_ref());
        sh.refresh_members();
        self.check(&format!("stage {n} start"), true);

        let Self { d, m, sh } = self;
        let Side {
            store: ds,
            world: dw,
            mem: dm,
            mode: dmode,
        } = d;
        let Side {
            store: ms,
            world: mw,
            mem: mm,
            mode: mmode,
        } = m;
        with_world(ds, dw, |ds| {
            with_world(ms, mw, |ms| {
                let (Some(mut dworld), Some(mut mworld)) = (ds.data().world, ms.data().world)
                else {
                    panic!("with_world didn't set the world");
                };
                // SAFETY: `with_world` set these to the sides' worlds for
                // the length of this call, as it does for a guest call, and
                // nothing else touches them meanwhile
                #[allow(unsafe_code, reason = "see SAFETY above")]
                let (dworld, mworld) = unsafe { (dworld.as_mut(), mworld.as_mut()) };
                let mut dc = Ctx {
                    mode: *dmode,
                    state: ds.data_mut(),
                    world: dworld,
                    mem: dm,
                };
                let mut mc = Ctx {
                    mode: *mmode,
                    state: ms.data_mut(),
                    world: mworld,
                    mem: mm,
                };
                for op in stage.ops.iter().take(MAX_OPS) {
                    sh.op(&mut dc, &mut mc, op);
                }
            });
        });

        let (mut dc, mut mc) = (d.ctx(), m.ctx());
        for c in [&dc, &mc] {
            c.assert_unbound(&format!("stage {n} end"));
        }
        sh.end_segment(&mut dc, &mut mc, false, &format!("stage {n} end"));
        self.check(&format!("stage {n} end"), false);
    }

    /// Everything both sides and the models must agree on. The mirror's
    /// columns are only checked right after a sync (`synced`).
    fn check(&mut self, when: &str, synced: bool) {
        let Self { d, m, sh } = self;
        let (dc, mc) = (d.ctx(), m.ctx());
        let (ds, ms) = (side_snapshot(&dc), side_snapshot(&mc));
        assert_eq!(
            ds, sh.model[0].entities,
            "{when}: DIRECT side differs from the model"
        );
        let keys = |s: &HashMap<Handle, Cells>| {
            let mut k: Vec<Handle> = s.keys().copied().collect();
            k.sort_by_key(|h| (h.slot, h.generation));
            k
        };
        assert_eq!(keys(&ds), keys(&ms), "{when}: sides own different entities");
        if !sh.scribbled {
            assert_eq!(
                ms, sh.model[1].entities,
                "{when}: MIRROR side differs from its model"
            );
        }
        assert_eq!(
            dc.state.handles.slots(),
            mc.state.handles.slots(),
            "{when}: handle tables differ"
        );
        assert_eq!(
            dc.mem.pool[..HANDLE_POOL_LEN],
            mc.mem.pool[..HANDLE_POOL_LEN],
            "{when}: pools differ"
        );
        let notices = |c: &Ctx| c.state.notices.iter().copied().collect::<Vec<_>>();
        assert_eq!(notices(&dc), notices(&mc), "{when}: notice queues differ");

        for c in [&dc, &mc] {
            for (entity, cells) in &sh.foreign {
                let now = c.world.get_entity(*entity).map(cells_of).ok();
                assert_eq!(
                    now.as_ref(),
                    Some(cells),
                    "{when}: a foreign entity changed"
                );
            }
            // every entity marked as the module's is bound to its handle
            let module = c.state.id;
            let mut owned = 0;
            let mut q = c.world.try_query::<(Entity, &ModuleOwned)>();
            if let Some(q) = q.as_mut() {
                for (entity, marker) in q.iter(c.world) {
                    if marker.module == module {
                        owned += 1;
                        assert_eq!(
                            c.state.handles.resolve(marker.handle, c.world),
                            Some(entity),
                            "{when}: an owned entity isn't bound to its handle"
                        );
                    }
                }
            }
            assert_eq!(
                owned,
                c.state.handles.bound_slots().count(),
                "{when}: bound handles and owned entities differ"
            );
        }

        if synced {
            sh.check_mirror(&mc, when);
        }
    }
}

impl Shared {
    /// The mirror's rows are the query's members and its columns hold the
    /// model's values, except cells the guest wrote itself. Only valid right
    /// after a sync.
    fn check_mirror(&self, mc: &Ctx, when: &str) {
        let Some(q) = self.query else {
            return;
        };
        if self.scribbled {
            return;
        }
        let header = mc.mem.guest.header(q);
        if header.sync_code != 0 {
            return;
        }
        let handles = mc.mem.guest.handles(q);
        let mut members: Vec<Handle> = self.members.iter().copied().collect();
        let mut rows = handles.clone();
        members.sort_by_key(|h| (h.slot, h.generation));
        rows.sort_by_key(|h| (h.slot, h.generation));
        assert_eq!(
            rows, members,
            "{when}: mirror rows aren't the query's members"
        );
        for (row, handle) in handles.iter().enumerate() {
            let Some(cells) = self.model[1].entities.get(handle) else {
                continue;
            };
            for (term, (_, kind)) in self.terms.iter().enumerate() {
                let i = index(*kind);
                if self.exempt.contains(&(*handle, i)) {
                    continue;
                }
                let Some(value) = &cells[i] else {
                    panic!("{when}: a mirror row lacks a term's component");
                };
                let expected = abi_bytes(value);
                let column = mc.mem.guest.column(q, term).data_ptr as usize;
                let at = column + row * expected.len();
                assert_eq!(
                    mc.mem.guest.memory.get(at..at + expected.len()),
                    Some(&expected[..]),
                    "{when}: mirror row {row} term {term} differs from the model"
                );
            }
        }
    }

    fn handle(&self, target: u8) -> Option<Handle> {
        if self.known.is_empty() {
            return None;
        }
        self.known.get(target as usize % self.known.len()).copied()
    }

    /// Recomputes the query's members from the MIRROR model; entities that
    /// just joined lose their exemptions, since a sync copies them whole.
    fn refresh_members(&mut self) {
        if self.query.is_none() {
            return;
        }
        let now: HashSet<Handle> = self.model[1]
            .entities
            .iter()
            .filter(|(_, cells)| self.terms.iter().all(|(_, k)| cells[index(*k)].is_some()))
            .map(|(h, _)| *h)
            .collect();
        self.exempt
            .retain(|(h, _)| now.contains(h) && self.members.contains(h));
        self.members = now;
    }

    fn host_op<'a>(&mut self, d: &mut Ctx<'a>, m: &mut Ctx<'a>, op: &HostOp) {
        let target = match op {
            HostOp::Insert { target, .. }
            | HostOp::Remove { target, .. }
            | HostOp::Despawn(target) => *target,
            HostOp::DespawnForeign(target) => {
                if self.foreign.is_empty() {
                    return;
                }
                let (entity, _) = self.foreign.remove(*target as usize % self.foreign.len());
                for c in [d, m] {
                    c.world.despawn(entity);
                }
                return;
            }
        };
        let Some(handle) = self.handle(target) else {
            return;
        };
        for (i, c) in [d, m].into_iter().enumerate() {
            let Some(entity) = c.state.handles.resolve(handle, c.world) else {
                continue;
            };
            match op {
                HostOp::Insert { comp, .. } => {
                    let Some(kind) = kind_of(comp.kind) else {
                        continue;
                    };
                    let Ok(value) = crate::commands::util::decode_components::decode_component(
                        kind.id(),
                        &comp.data_as(Some(kind)),
                    ) else {
                        continue;
                    };
                    value.insert(&mut c.world.entity_mut(entity));
                    if let Some(cells) = self.model[i].entities.get_mut(&handle) {
                        super::model::put(cells, kind, value);
                    }
                    self.exempt.remove(&(handle, index(kind)));
                }
                HostOp::Remove { kind, .. } => {
                    let Some(kind) = kind_of(*kind) else { continue };
                    kind.remove(&mut c.world.entity_mut(entity));
                    if let Some(cells) = self.model[i].entities.get_mut(&handle) {
                        cells[index(kind)] = None;
                    }
                }
                HostOp::Despawn(_) => {
                    c.world.despawn(entity);
                    self.model[i].entities.remove(&handle);
                }
                // handled before the handle lookup
                HostOp::DespawnForeign(_) => {}
            }
        }
    }

    fn op<'a>(&mut self, d: &mut Ctx<'a>, m: &mut Ctx<'a>, op: &Op) {
        match op {
            Op::Spawn(comps) => {
                let taken = (d.take(), m.take());
                assert_eq!(taken.0, taken.1, "sides took different handles");
                let handle = taken
                    .0
                    .or_else(|| self.known.first().copied())
                    .unwrap_or(Handle {
                        slot: 40_000,
                        generation: 0,
                    });
                if taken.0.is_some() {
                    self.known.push(handle);
                }
                let (bytes, parsed) = comp_records(comps);
                let mut payload = handle.to_le_bytes().to_vec();
                payload.extend_from_slice(&bytes);
                push_record(&mut self.seg.buffer, SPAWN, &payload);
                self.seg.recs.push(Rec::Spawn(handle, parsed));
            }
            Op::Despawn(target) => {
                let Some(handle) = self.handle(*target) else {
                    return;
                };
                push_record(&mut self.seg.buffer, DESPAWN, &handle.to_le_bytes());
                self.seg.recs.push(Rec::Despawn(handle));
            }
            Op::Insert(target, comps) => {
                let Some(handle) = self.handle(*target) else {
                    return;
                };
                let (bytes, parsed) = comp_records(comps);
                let mut payload = handle.to_le_bytes().to_vec();
                payload.extend_from_slice(&bytes);
                push_record(&mut self.seg.buffer, INSERT, &payload);
                self.seg.recs.push(Rec::Insert(handle, parsed));
            }
            Op::Remove(target, ids) => {
                let Some(handle) = self.handle(*target) else {
                    return;
                };
                let ids: Vec<u32> = ids.iter().take(MAX_COMPS).map(|i| known_id(*i)).collect();
                let mut payload = handle.to_le_bytes().to_vec();
                for id in &ids {
                    payload.extend_from_slice(&id.to_le_bytes());
                }
                push_record(&mut self.seg.buffer, REMOVE, &payload);
                self.seg.recs.push(Rec::Remove(handle, ids));
            }
            Op::Raw { opcode, payload } => {
                let opcode = [SPAWN, DESPAWN, INSERT, REMOVE, 99, u32::MAX][*opcode as usize % 6];
                let payload: Vec<u8> = payload.iter().take(MAX_BYTES).copied().collect();
                push_record(&mut self.seg.buffer, opcode, &payload);
                self.seg.recs.push(Rec::Unknown);
            }
            Op::Torn(bytes) => {
                self.seg.buffer.extend(bytes.iter().take(MAX_BYTES));
                self.seg.recs.push(Rec::Unknown);
            }
            Op::Flush => self.end_segment(d, m, true, "flush"),
            Op::Write { target, comp } => self.write(d, m, *target, comp),
            Op::WriteRange { first, comps } => self.write_range(d, m, *first, comps),
            Op::Read => self.read(d),
            Op::DirectRaw { call, args } => {
                let [a, b, c, e, f, g] = *args;
                let s = &mut *d.state;
                let scratch = &mut d.mem.scratch;
                let _ = match call % 5 {
                    0 => direct::register(&mut s.queries, scratch, a, b),
                    1 => direct::bind(&mut s.queries, &mut *d.world, s.id, &s.handles, a % 8),
                    2 => direct::row_handle(&s.queries, scratch, a % 8, b, c),
                    3 => direct::get(&s.queries, d.world, &s.handles, scratch, a % 8, b, c, e, f),
                    _ => direct::get_range(
                        &s.queries,
                        d.world,
                        &s.handles,
                        scratch,
                        a % 8,
                        b,
                        c,
                        e,
                        f,
                        g,
                    ),
                };
                // a raw bind may have rebound the main query's view: fine,
                // its rows are the same
            }
            Op::ScribbleMirror { at, bytes } => {
                let memory = &mut m.mem.guest.memory;
                if memory.is_empty() {
                    return;
                }
                let at = *at as usize % memory.len();
                for (i, b) in bytes.iter().take(MAX_BYTES).enumerate() {
                    if let Some(dst) = memory.get_mut(at + i) {
                        *dst = *b;
                    }
                }
                self.scribbled = true;
            }
            Op::Query {
                kind,
                f,
                tag,
                flags,
                exclude,
                capacity,
            } => self.query(d, m, *kind, f, *tag, *flags, *exclude, *capacity),
            Op::HandleGet { target, kind } => {
                let Some(handle) = self.any_handle(*target) else {
                    return;
                };
                let id = known_id(*kind);
                let len = terobit_v1_abi::ecs::mirror::component_size(id).unwrap_or(8);
                let results: Vec<(i32, Vec<u8>)> = [&mut *d, &mut *m]
                    .into_iter()
                    .map(|c| {
                        let out = &mut c.mem.scratch;
                        out[..len].fill(0);
                        let code = physics_query::handle_code(
                            "handle_get",
                            physics_query::get(
                                c.world,
                                &c.state.handles,
                                out,
                                handle,
                                id as i32,
                                0,
                                len as i32,
                            ),
                        );
                        (code, out[..len].to_vec())
                    })
                    .collect();
                // a cell written this segment differs until MIRROR's
                // writeback lands it at the flush or stage end, where the
                // sides are compared; DIRECT's write landed already
                let pending =
                    kind_of(*kind).is_some_and(|k| self.seg.written.contains(&(handle, index(k))));
                if pending {
                    assert_eq!(
                        results[0].0, results[1].0,
                        "handle_get codes differ between sides"
                    );
                } else {
                    assert_eq!(results[0], results[1], "handle_get differs between sides");
                }
            }
            Op::Release(target) => {
                let Some(handle) = self.any_handle(*target) else {
                    return;
                };
                let codes: Vec<i32> = [&mut *d, &mut *m]
                    .into_iter()
                    .map(|c| {
                        let module = c.state.id;
                        physics_query::handle_code(
                            "handle_release",
                            physics_query::release(c.world, module, &mut c.state.handles, handle),
                        )
                    })
                    .collect();
                assert_eq!(codes[0], codes[1], "handle_release differs between sides");
            }
            Op::ForeignCommand { target, which } => {
                if self.held.is_empty() {
                    return;
                }
                let handle = self.held[*target as usize % self.held.len()];
                let mut payload = handle.to_le_bytes().to_vec();
                let opcode = match which % 4 {
                    0 => {
                        payload.extend(
                            Comp {
                                kind: 0,
                                f: [F::Small(4); 10],
                                tag: 0,
                                torn: 0,
                            }
                            .record(),
                        );
                        INSERT
                    }
                    1 => {
                        payload.extend_from_slice(&KNOWN_IDS[0].to_le_bytes());
                        REMOVE
                    }
                    2 => DESPAWN,
                    _ => SPAWN,
                };
                push_record(&mut self.seg.buffer, opcode, &payload);
                self.seg.recs.push(Rec::Unknown);
            }
            Op::ScribblePool { at, bytes } => {
                for c in [d, m] {
                    let at = *at as usize % HANDLE_POOL_LEN;
                    for (i, b) in bytes.iter().take(MAX_BYTES).enumerate() {
                        if let Some(dst) = c.mem.pool.get_mut(at + i) {
                            *dst = *b;
                        }
                    }
                }
            }
        }
    }

    /// A handle the module has named or been given by a hit.
    fn any_handle(&self, target: u8) -> Option<Handle> {
        let n = self.known.len() + self.held.len();
        if n == 0 {
            return None;
        }
        let i = target as usize % n;
        self.known
            .get(i)
            .or_else(|| self.held.get(i - self.known.len()))
            .copied()
    }

    /// One physics query, the same on both sides. Every hit's handle must be
    /// the module's own for its own entity, and read-only otherwise.
    #[allow(clippy::too_many_arguments)]
    fn query<'a>(
        &mut self,
        d: &mut Ctx<'a>,
        m: &mut Ctx<'a>,
        kind: u8,
        f: &[F; 10],
        tag: u8,
        flags: u8,
        exclude: u8,
        capacity: u8,
    ) {
        let kind = [
            QueryKind::Raycast,
            QueryKind::RaycastAll,
            QueryKind::Shapecast,
            QueryKind::Overlap,
        ][kind as usize % 4];
        let f = f.map(F::get);
        let rotation = if tag & 0x40 != 0 {
            [f[3], f[4], f[5], f[6]]
        } else {
            [0.0, 0.0, 0.0, 1.0]
        };
        let shape = u32::from(tag % 5);
        let mut size = [f[7], f[8], f[9]];
        // mostly the zeros the shape needs in the sizes it doesn't use
        if tag & 0x80 == 0 {
            let used = match shape {
                0 => 3,
                1 => 1,
                _ => 2,
            };
            for part in size.iter_mut().skip(used) {
                *part = 0.0;
            }
        }
        let request = QueryRequest {
            position: [f[0], f[1], f[2]],
            rotation,
            direction: [f[3], f[4], f[5]],
            max_distance: f[6],
            shape,
            size,
            memberships: u32::MAX,
            filter: u32::MAX,
            // bit 3 and up are unknown flags
            flags: u32::from(flags % 16),
            exclude: self.any_handle(exclude).unwrap_or(NULL_HANDLE),
        };
        let capacity = (capacity % 6) as usize;
        let hits_at = 1024;
        let hits_len = capacity * QUERY_HIT_LEN;
        let mut results = Vec::with_capacity(2);
        for c in [&mut *d, &mut *m] {
            let memory = &mut c.mem.scratch;
            memory[..hits_at + hits_len].fill(0);
            memory[..size_of::<QueryRequest>()].copy_from_slice(bytemuck::bytes_of(&request));
            let module = c.state.id;
            let HostState {
                handles,
                physics_queries,
                physics_query_budget,
                ..
            } = &mut *c.state;
            let code = physics_query::query_code(
                kind,
                physics_query::run(
                    kind,
                    c.world,
                    physics_query::Caller {
                        module,
                        table: handles,
                        queries: physics_queries,
                        budget: physics_query_budget,
                    },
                    memory,
                    0,
                    hits_at as i32,
                    hits_len as i32,
                ),
            );
            let n = usize::try_from(code).unwrap_or(0);
            let hits: Vec<QueryHit> =
                bytemuck::pod_collect_to_vec(&memory[hits_at..hits_at + n * QUERY_HIT_LEN]);
            for hit in &hits {
                let state = c.state.handles.state(hit.handle);
                if hit.flags & HIT_FOREIGN == 0 {
                    let entity = match state {
                        Some(SlotState::Bound(entity)) => entity,
                        other => panic!("an own hit's handle is {other:?}"),
                    };
                    let owner = c.world.get::<ModuleOwned>(entity).map(|o| o.module);
                    assert_eq!(
                        owner,
                        Some(module),
                        "an own hit on an entity it doesn't own"
                    );
                } else if hit.flags & HIT_HANDLE_REFUSED != 0 {
                    assert_eq!(hit.handle, NULL_HANDLE, "a refused hit has a handle");
                } else {
                    let entity = match state {
                        Some(SlotState::Foreign(entity)) => entity,
                        other => panic!("a foreign hit's handle is {other:?}"),
                    };
                    let owner = c.world.get::<ModuleOwned>(entity).map(|o| o.module);
                    assert_ne!(owner, Some(module), "a foreign hit on its own entity");
                }
            }
            results.push((code, hits));
        }
        assert_eq!(
            bytemuck::cast_slice::<QueryHit, u8>(&results[0].1),
            bytemuck::cast_slice::<QueryHit, u8>(&results[1].1),
            "query hits differ between sides"
        );
        assert_eq!(
            results[0].0, results[1].0,
            "query codes differ between sides"
        );
        for hit in &results[0].1 {
            if hit.flags == HIT_FOREIGN && !self.held.contains(&hit.handle) {
                self.held.push(hit.handle);
            }
        }
    }

    /// Both sides wrote the same contact batch (or neither fit), and every
    /// event is one the module can make sense of: a known kind and flags,
    /// `this` a handle it named, `other` its own, a read-only handle, or
    /// null. Read-only handles join `held` for later ops.
    fn check_contacts(&mut self, d: Option<&ContactNotices>, m: Option<&ContactNotices>) {
        assert_eq!(d, m, "contact notices differ between sides");
        let Some(batch) = d else {
            return;
        };
        assert!(batch.count as usize <= CONTACT_NOTICE_CAPACITY);
        assert!(batch.overflow <= 1);
        for event in &batch.events[..batch.count as usize] {
            assert!(event.kind <= CONTACT_STOPPED, "contact kind {}", event.kind);
            assert_eq!(event.flags & !CONTACT_FLAG_ALL, 0, "contact flags");
            assert!(
                self.known.contains(&event.this),
                "contact `this` {:?} is no handle the module named",
                event.this
            );
            if event.other == NULL_HANDLE {
                continue;
            }
            if event.flags & CONTACT_OTHER_FOREIGN != 0 {
                if !self.held.contains(&event.other) {
                    self.held.push(event.other);
                }
            } else {
                assert!(
                    self.known.contains(&event.other),
                    "contact `other` {:?} is no handle the module named",
                    event.other
                );
            }
        }
        for unused in &batch.events[batch.count as usize..] {
            assert_eq!(*unused, ContactNotices::EMPTY.events[0]);
        }
    }

    /// The access the query declares for `kind`, if it names it.
    fn access(&self, kind: ComponentKind) -> Option<Access> {
        self.terms.iter().find(|(_, k)| *k == kind).map(|(a, _)| *a)
    }

    fn write<'a>(&mut self, d: &mut Ctx<'a>, m: &mut Ctx<'a>, target: u8, comp: &Comp) {
        let (Some(q), Some(handle)) = (self.query, self.handle(target)) else {
            return;
        };
        let id = comp.id();
        let kind = kind_of(comp.kind);
        let data = comp.data_as(kind);
        let data = if comp.torn > 250 {
            comp_untorn(comp, kind)
        } else {
            data
        };
        let cell = kind.map(|k| (handle, index(k)));
        if let Some(cell) = cell
            && !self.seg.written.insert(cell)
        {
            // one write per cell per segment, so DIRECT's last write and
            // MIRROR's single value mean the same thing
            return;
        }
        let member = self.members.contains(&handle);
        let value = crate::commands::util::decode_components::decode_component(id, &data).ok();

        // DIRECT
        let rows = d.direct_rows(q);
        let row = rows.iter().position(|h| *h == handle);
        assert_eq!(
            row.is_some(),
            member,
            "DIRECT rows aren't the query's members"
        );
        if let Some(row) = row {
            let code = d.direct_set(q, row, id, &data);
            let writable = kind.is_some_and(|k| self.access(k) == Some(Access::Write));
            match (writable, &value) {
                (true, Some(v)) => {
                    assert_eq!(code, DIRECT_OK, "a valid DIRECT set was rejected");
                    if let (Some(k), Some(cells)) = (kind, self.model[0].entities.get_mut(&handle))
                    {
                        cells[index(k)] = Some(*v);
                    }
                }
                (true, None) => assert_eq!(
                    code, DIRECT_BAD_COMPONENT,
                    "a bad DIRECT set wasn't rejected as bad"
                ),
                (false, _) => assert!(
                    code < 0,
                    "a DIRECT set of a non Write component was accepted"
                ),
            }
        }

        // MIRROR: only Write columns can be written through the SDK
        let Some(kind) = kind else { return };
        if self.access(kind) != Some(Access::Write) {
            return;
        }
        self.mirror_write(m, q, handle, kind, &data, value);
    }

    /// Writes `data` into `handle`'s row of the mirror and marks it dirty.
    fn mirror_write(
        &mut self,
        m: &mut Ctx,
        q: u32,
        handle: Handle,
        kind: ComponentKind,
        data: &[u8],
        value: Option<crate::commands::util::decode_components::Decoded>,
    ) {
        let Some(term) = self.terms.iter().position(|(_, k)| *k == kind) else {
            return;
        };
        let guest = &mut m.mem.guest;
        let Some(row) = guest.handles(q).iter().position(|h| *h == handle) else {
            if !self.scribbled {
                assert!(
                    !self.members.contains(&handle),
                    "a member has no mirror row"
                );
            }
            return;
        };
        let column = guest.column(q, term).data_ptr;
        guest.write(column.saturating_add((row * data.len()) as u32), data);
        guest.mark(q, term, row as u32);
        self.seg.m_wrote = true;
        self.exempt.insert((handle, index(kind)));
        match value {
            Some(v) => {
                self.seg.m_written += 1;
                if let Some(cells) = self.model[1].entities.get_mut(&handle) {
                    cells[index(kind)] = Some(v);
                }
            }
            None => self.seg.m_rejected += 1,
        }
    }

    fn write_range<'a>(&mut self, d: &mut Ctx<'a>, m: &mut Ctx<'a>, first: u8, comps: &[Comp]) {
        let Some(q) = self.query else { return };
        let Some(kind) = self
            .terms
            .iter()
            .find(|(a, _)| *a == Access::Write)
            .map(|(_, k)| *k)
        else {
            return;
        };
        let rows = d.direct_rows(q);
        let first = first as usize % (rows.len() + 2);
        let comps: Vec<&Comp> = comps.iter().take(MAX_COMPS).collect();
        let in_range = first + comps.len() <= rows.len();
        let targets: Vec<Handle> = rows.iter().skip(first).take(comps.len()).copied().collect();
        if targets
            .iter()
            .any(|h| self.seg.written.contains(&(*h, index(kind))))
        {
            return;
        }
        let data: Vec<Vec<u8>> = comps.iter().map(|c| comp_untorn(c, Some(kind))).collect();
        let values: Vec<_> = data
            .iter()
            .map(|b| crate::commands::util::decode_components::decode_component(kind.id(), b).ok())
            .collect();
        let flat: Vec<u8> = data.concat();
        let code = d.direct_set_range(q, first, kind.id(), &flat, comps.len());
        let all_valid = values.iter().all(Option::is_some);
        if !in_range {
            assert!(code < 0, "an out of range DIRECT set_range was accepted");
            return;
        }
        if all_valid {
            assert_eq!(code, DIRECT_OK, "a valid DIRECT set_range was rejected");
        } else {
            assert_eq!(
                code, DIRECT_BAD_COMPONENT,
                "a bad DIRECT set_range wasn't rejected"
            );
        }
        assert!(comps.len() <= MAX_RANGE_ROWS);
        for ((handle, bytes), value) in targets.iter().zip(&data).zip(&values) {
            self.seg.written.insert((*handle, index(kind)));
            // DIRECT: all or nothing
            if all_valid
                && let (Some(v), Some(cells)) = (value, self.model[0].entities.get_mut(handle))
            {
                cells[index(kind)] = Some(*v);
            }
            // MIRROR: the module writes each row; each is checked alone
            self.mirror_write(m, q, *handle, kind, bytes, *value);
        }
    }

    /// Reads every readable column through DIRECT and checks it against the
    /// model.
    fn read(&self, d: &mut Ctx) {
        let Some(q) = self.query else { return };
        let rows = d.direct_rows(q);
        for (_, kind) in self.terms.iter().filter(|(a, _)| *a != Access::With) {
            let size = kind.size();
            let len = rows.len() * size;
            if len > d.mem.scratch.len() {
                return;
            }
            let code = direct::code(
                "get_range",
                direct::get_range(
                    &d.state.queries,
                    d.world,
                    &d.state.handles,
                    &mut d.mem.scratch,
                    q as i32,
                    kind.id() as i32,
                    0,
                    rows.len() as i32,
                    0,
                    len as i32,
                ),
            );
            assert_eq!(code, DIRECT_OK, "DIRECT get_range of every row failed");
            for (row, handle) in rows.iter().enumerate() {
                let Some(Some(value)) =
                    self.model[0].entities.get(handle).map(|c| &c[index(*kind)])
                else {
                    panic!("a DIRECT row lacks a term's component in the model");
                };
                assert_eq!(
                    &d.mem.scratch[row * size..(row + 1) * size],
                    &abi_bytes(value)[..],
                    "DIRECT get differs from the model"
                );
            }
        }
    }

    /// A flush or the end of a stage: MIRROR writes back, both apply the
    /// buffer, statuses and counts are compared, and a flush resyncs.
    fn end_segment<'a>(&mut self, d: &mut Ctx<'a>, m: &mut Ctx<'a>, flush: bool, when: &str) {
        m.writeback(flush);
        if let Some(q) = self.query
            && !self.scribbled
            && self.seg.m_wrote
        {
            let h = m.mem.guest.header(q);
            assert_eq!(
                (h.written, h.rejected),
                (self.seg.m_written, self.seg.m_rejected),
                "{when}: MIRROR writeback counts differ from the writes"
            );
        }

        let buffer = std::mem::take(&mut self.seg.buffer);
        let statuses = [d.apply(&buffer), m.apply(&buffer)];
        assert_eq!(statuses[0], statuses[1], "{when}: command statuses differ");
        for c in [&mut *d, &mut *m] {
            let _ = write_status(&mut c.mem.pool, self.status_ptr, &statuses[0]);
        }
        if statuses[0] == CommandStatus::OK {
            for (i, c) in [&*d, &*m].into_iter().enumerate() {
                if !self.model[i].apply(&self.seg.recs) {
                    self.model[i].reset_from(c.world, &c.state.handles);
                }
            }
        }
        self.seg = Segment::default();

        if flush {
            m.sync(true);
            self.refresh_members();
            self.check_mirror(m, when);
        }
    }
}

/// `comp`'s data as `kind`, never torn.
fn comp_untorn(comp: &Comp, kind: Option<ComponentKind>) -> Vec<u8> {
    let mut whole = comp.clone();
    whole.torn = 0;
    whole.data_as(kind)
}
