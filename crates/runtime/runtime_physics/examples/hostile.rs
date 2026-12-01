//! worst-case scenes one hostile module could build within its caps, stepped
//! through `PhysicsPlugin`: how long a tick takes, how many contact pairs
//! rapier keeps, and how much memory the world holds. numbers are in
//! docs/PHYSICS.md.
//!
//! ```text
//! cargo run --profile release-dev -p runtime_physics --example hostile [scene] [bodies]
//! ```
//!
//! with no scene, runs every scene at the module body cap. `queries` runs
//! one stage's worth of the worst queries instead. the removals the crowd
//! check makes are logged at warn: `RUST_LOG=off` keeps them out of the
//! table

#![allow(
    clippy::print_stdout,
    reason = "an example reports its results on stdout"
)]
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bevy_app::{App, FixedUpdate};
use bevy_time::TimePlugin;
use bevy_transform::components::Transform;
use runtime_consts::physics::MAX_MODULE_BODIES;
use runtime_physics::{
    PhysicsBody, PhysicsCollider, PhysicsPlugin, PhysicsValueError, PhysicsVelocity, PhysicsWorld,
};

/// counts the bytes allocated now, and the most ever at once
struct Counting;

static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: forwards every call to the system allocator unchanged
#[allow(unsafe_code, reason = "a GlobalAlloc impl is unsafe by definition")]
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's layout, passed on
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            let now = NOW.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller's pointer and layout, passed on
        unsafe { System.dealloc(ptr, layout) };
        NOW.fetch_sub(layout.size(), Ordering::Relaxed);
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const MIB: f64 = 1024.0 * 1024.0;

#[derive(Clone, Copy)]
enum Scene {
    /// every body spawned at one point, all overlapping
    Pile,
    /// the same, every collider reporting events
    PileEvents,
    /// one tall stack of boxes
    Stack,
    /// fast CCD spheres fired through a wall of boxes
    Ccd,
    /// small cubes in a grid, touching their neighbours, never sleeping
    Grid,
}

impl Scene {
    const ALL: [Self; 5] = [
        Self::Pile,
        Self::PileEvents,
        Self::Stack,
        Self::Ccd,
        Self::Grid,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::Pile => "pile",
            Self::PileEvents => "pile-events",
            Self::Stack => "stack",
            Self::Ccd => "ccd",
            Self::Grid => "grid",
        }
    }

    fn build(self, app: &mut App, bodies: u32) -> Result<(), PhysicsValueError> {
        let world = app.world_mut();
        world.spawn((
            PhysicsBody::fixed(),
            PhysicsCollider::cuboid(100.0, 0.5, 100.0)?,
            Transform::from_xyz(0.0, -0.5, 0.0),
        ));
        match self {
            Self::Pile | Self::PileEvents => {
                let events = matches!(self, Self::PileEvents);
                for _ in 0..bodies {
                    world.spawn((
                        PhysicsBody::dynamic(),
                        PhysicsCollider::cuboid(0.5, 0.5, 0.5)?.with_report_events(events),
                        Transform::from_xyz(0.0, 5.0, 0.0),
                    ));
                }
            }
            Self::Stack => {
                for i in 0..bodies {
                    world.spawn((
                        PhysicsBody::dynamic(),
                        PhysicsCollider::cuboid(0.5, 0.5, 0.5)?,
                        Transform::from_xyz(0.0, 0.5 + i as f32, 0.0),
                    ));
                }
            }
            Self::Ccd => {
                // a wall of thin fixed boxes, and spheres fired at it at the
                // speed limit
                for i in 0..64 {
                    world.spawn((
                        PhysicsCollider::cuboid(50.0, 50.0, 0.05)?,
                        Transform::from_xyz(0.0, 50.0, (i as f32).mul_add(0.5, 10.0)),
                    ));
                }
                for i in 0..bodies {
                    let (x, y) = (
                        ((i % 64) as f32).mul_add(1.2, -38.0),
                        ((i / 64) as f32).mul_add(1.2, 1.0),
                    );
                    world.spawn((
                        PhysicsBody::dynamic().with_ccd(true),
                        PhysicsCollider::sphere(0.1)?,
                        PhysicsVelocity::new([0.0, 0.0, 999.0], [0.0; 3])?,
                        Transform::from_xyz(x, y, 0.0),
                    ));
                }
            }
            Self::Grid => {
                let side = (bodies as f32).cbrt().ceil() as u32;
                for i in 0..bodies {
                    let (x, y, z) = (i % side, (i / side) % side, i / (side * side));
                    world.spawn((
                        PhysicsBody::dynamic().with_can_sleep(false),
                        PhysicsCollider::cuboid(0.5, 0.5, 0.5)?,
                        Transform::from_xyz(x as f32, 0.5 + y as f32, z as f32),
                    ));
                }
            }
        }
        Ok(())
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1_000.0
}

fn run(scene: Scene, bodies: u32, ticks: u32) -> Result<(), PhysicsValueError> {
    let base = NOW.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let mut app = App::new();
    app.add_plugins((TimePlugin, PhysicsPlugin::default()));
    scene.build(&mut app, bodies)?;
    let mut steps = Vec::with_capacity(ticks as usize);
    let mut pairs_max = 0;
    let mut events = 0;
    for _ in 0..ticks {
        let at = Instant::now();
        app.world_mut().run_schedule(FixedUpdate);
        steps.push(at.elapsed());
        let world = app.world().resource::<PhysicsWorld>();
        let pairs = world
            .rapier()
            .narrow_phase
            .contact_pairs()
            .filter(|p| p.has_any_active_contact())
            .count();
        pairs_max = pairs_max.max(pairs);
        events += world.contact_events().len() + world.contact_events_dropped() as usize;
    }
    let first = steps.first().copied().unwrap_or_default();
    let mut sorted = steps.clone();
    sorted.sort();
    let at = |q: usize| sorted.get(q).copied().unwrap_or_default();
    let n = sorted.len().max(1);
    let now = NOW.load(Ordering::Relaxed).saturating_sub(base) as f64 / MIB;
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base) as f64 / MIB;
    let world = app.world().resource::<PhysicsWorld>().rapier();
    let tracked = world.narrow_phase.contact_pairs().count();
    println!(
        "{:<12} {:>6} bodies: first {:>8.2} ms, median {:>8.2}, max {:>8.2} | active pairs max {:>9} (tracked at end {:>9}) | events {:>8} | memory {:>7.1} MiB, peak {:>7.1}",
        scene.name(),
        bodies,
        ms(first),
        ms(at(n / 2)),
        ms(at(n - 1)),
        pairs_max,
        tracked,
        events,
        now,
        peak,
    );
    Ok(())
}

/// one stage's worth of the worst queries a module can make: a line of
/// `bodies` boxes and twice as many fixed colliders along x, then
/// `MAX_PHYSICS_QUERIES_PER_STAGE` of each query kind straight through all
/// of them
fn queries(bodies: u32) -> Result<(), Box<dyn std::error::Error>> {
    use runtime_consts::physics::{MAX_PHYSICS_QUERIES_PER_STAGE, MAX_RAY_LENGTH};
    use runtime_physics::{
        ColliderShape, OverlapRequest, QueryFilterSpec, QueryShape, RayRequest, ShapeCastRequest,
    };
    let mut app = App::new();
    app.add_plugins((TimePlugin, PhysicsPlugin::default()));
    let world = app.world_mut();
    for i in 0..bodies {
        world.spawn((
            PhysicsBody::dynamic().with_gravity_scale(0.0)?,
            PhysicsCollider::cuboid(0.4, 0.4, 0.4)?,
            Transform::from_xyz(i as f32, 1.0, 0.0),
        ));
    }
    for i in 0..bodies * 2 {
        world.spawn((
            PhysicsCollider::cuboid(0.2, 0.2, 0.2)?,
            Transform::from_xyz((i as f32).mul_add(0.5, 0.25), 1.0, 0.0),
        ));
    }
    app.world_mut().run_schedule(FixedUpdate);
    let physics = app.world().resource::<PhysicsWorld>();
    let n = MAX_PHYSICS_QUERIES_PER_STAGE;
    let filter = QueryFilterSpec::default();
    let ray = RayRequest::new(
        [-1.0, 1.0, 0.0],
        [1.0, 0.0, 0.0],
        MAX_RAY_LENGTH,
        true,
        filter,
    )?;
    let big = QueryShape::new(
        ColliderShape::Cuboid {
            half_extents: [1_000.0; 3],
        },
        [0.0; 3],
        [0.0, 0.0, 0.0, 1.0],
    )?;
    let ball = QueryShape::new(
        ColliderShape::Sphere { radius: 0.1 },
        [-1.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    )?;
    let cast = ShapeCastRequest::new(ball, [1.0, 0.0, 0.0], MAX_RAY_LENGTH, filter)?;
    let overlap = OverlapRequest::new(big, filter);
    let time = |name: &str, f: &dyn Fn() -> usize| {
        let at = Instant::now();
        let mut hits = 0;
        for _ in 0..n {
            hits += f();
        }
        println!(
            "{name:<12} x{n}: {:>8.2} ms, {} hits each",
            ms(at.elapsed()),
            hits / n as usize
        );
    };
    time("raycast", &|| physics.raycast(&ray).into_iter().count());
    time("raycast_all", &|| physics.raycast_all(&ray).len());
    time("shapecast", &|| {
        physics.shapecast(&cast).into_iter().count()
    });
    time("overlap", &|| physics.overlap(&overlap).len());
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let scene = args.next();
    if scene.as_deref() == Some("queries") {
        let bodies = args
            .next()
            .and_then(|b| b.parse().ok())
            .unwrap_or(MAX_MODULE_BODIES);
        return queries(bodies);
    }
    let bodies = args
        .next()
        .and_then(|b| b.parse().ok())
        .unwrap_or(MAX_MODULE_BODIES);
    let ticks = args.next().and_then(|t| t.parse().ok()).unwrap_or(120);
    for candidate in Scene::ALL {
        if scene.as_deref().is_none_or(|name| name == candidate.name()) {
            run(candidate, bodies, ticks)?;
        }
    }
    Ok(())
}
