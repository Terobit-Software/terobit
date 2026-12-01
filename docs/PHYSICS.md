# Physics

How physics works in terobit, what's built, and what's still to come. Open work is
tracked as [F12](../TODO.md) in the TODO.

**State:** step 0 (groundwork). The realm's settings are read from its manifest, the
fixed clock follows them, and `PhysicsPlugin` runs an empty step. No module can make a
body yet.

## Engine

Physics uses the [`rapier3d`](https://rapier.rs) crate directly. The `runtime_physics`
crate owns everything between Bevy and rapier: which entity is which rigid body and
collider, copying Transforms in and out, and running the step.

Why not a Bevy plugin (`bevy_rapier`, Avian):

- modules are untrusted. Every value a module gives the engine is checked first, and
  every limit is the host's. A plugin built for trusted game code doesn't check that a
  shape size is finite or that a module owns the entity it names
- a plugin decides its own schedule and owns its own components. Ours are wasm ABI
  components with fixed ids and layouts, and the module stages have to run at exact
  points inside the tick
- a direct dependency upgrades on its own schedule, not on a plugin's lag behind Bevy

`runtime_physics` uses only the Bevy crates it needs (`bevy_app`, `bevy_ecs`,
`bevy_time`, later `bevy_transform` and `bevy_math`), never the renderer, so the server
can run it.

### rapier features

Only the default features (`dim3`, `f32`, `std`) are on. Candidates for later:

| feature                | turn on? | why                                                                    |
|------------------------|----------|------------------------------------------------------------------------|
| `parallel`             | maybe    | multithreads the step with rayon. Worth it once a realm has thousands of awake bodies; measure it, and check it keeps same-build determinism |
| `enhanced-determinism` | no, for now | the same results across platforms and compilers, for a possible rollback mode. It costs little per awake body but changes the simulation (see the spike) |
| `serde-serialize`      | later    | snapshots of the world for rollback, saves or late-joining clients     |
| `simd8`                | maybe    | wider SIMD in parry's queries, needs AVX2 so it can't be a default     |
| `debug-render`         | editor   | collider wireframes for the editor, never the client or server         |

## The fixed tick

Physics steps at a fixed rate in Bevy's `FixedUpdate`, set per realm (60 Hz unless the
manifest says otherwise). A frame runs between 0 and `MAX_PHYSICS_TICKS_PER_FRAME` (4)
ticks: after a stall the rest are dropped and the game slows down instead of spiralling.

```
frame
 ├─ First        sync Time<Fixed> to PhysicsSettings, module post-render stage
 ├─ PreUpdate    input
 ├─ FixedUpdate  0 to 4 times:
 │    ├─ module pre-physics stage            (moves here in step 2)
 │    ├─ copy module changes into rapier     (bodies, colliders, velocities, forces)
 │    ├─ rapier step, 1 / tick_rate seconds
 │    ├─ copy body poses and velocities back to Transform and Velocity
 │    ├─ queue contact notices
 │    └─ module post-physics stage           (moves here in step 2)
 ├─ Update       module pre-render stage
 ├─ PostUpdate   client only: interpolate rendered Transforms between the last two ticks,
 │               then transform propagation
 └─ render
```

Today the pre-physics and post-physics stages run once per frame in `Update`. Step 2
moves them into the tick, so a module sees exactly one stage pair per physics step.

The client interpolates the Transforms it draws, so motion is smooth at any frame rate.
The server doesn't: it only needs the ticked state.

## Transform ownership

- physics owns the `Transform` of a dynamic body. A module writing it, through a command,
  DIRECT `set` or a MIRROR writeback, teleports the body; the normal way to move one is
  `Velocity`, `ExternalForce` or `ExternalImpulse`
- kinematic bodies are moved by their `Transform`, and physics follows it
- fixed bodies and colliders without a body never move on their own
- physics ignores `Transform` scale. The `Collider` component sets the size, so a scaled
  mesh and its collider never silently disagree

## Components

Next free ids after the five render components:

| id | component         | what it is                                                   |
|----|-------------------|--------------------------------------------------------------|
| 6  | `RigidBody`       | dynamic, kinematic or fixed, plus mass and damping           |
| 7  | `Collider`        | a shape (box, sphere, capsule, ...) and its sizes, friction, restitution, sensor flag |
| 8  | `Velocity`        | linear and angular velocity. Physics writes it every tick, a module may set it |
| 9  | `ExternalForce`   | a force and torque applied every tick until changed          |
| 10 | `ExternalImpulse` | a one-off impulse, applied on the next tick and then cleared |

Like the others, each is a `#[repr(C)]` `Pod` struct, decoded and checked by the host:
non-finite values, sizes outside `MIN_SHAPE_SIZE..=MAX_SHAPE_SIZE` and unknown shapes
reject the buffer.

## Queries and notices

Planned host calls, all bounded by the limits below:

- `raycast`, `shapecast` and `overlap`, returning at most `MAX_QUERY_HITS` hits. A hit on
  the module's own entity returns its handle. A hit on another module's entity, or on the
  host's, returns a read-only handle: the module can read where it is, but commands and
  `set`s on it are rejected
- contact notices: started and stopped touching, queued per module per tick and written
  before the post-physics stage like despawn notices, at most
  `MAX_CONTACT_EVENTS_PER_TICK` per tick with an overflow flag

## Limits

In `runtime_consts::physics`, each with its reason in its doc comment:

| constant                      | value          |
|-------------------------------|----------------|
| `DEFAULT_TICK_RATE`           | 60 Hz          |
| `MIN_TICK_RATE`               | 10 Hz          |
| `MAX_TICK_RATE`               | 240 Hz         |
| `MAX_PHYSICS_TICKS_PER_FRAME` | 4              |
| `DEFAULT_GRAVITY`             | (0, -9.81, 0) m/s² |
| `MAX_GRAVITY`                 | 100 m/s², as a magnitude |
| `MAX_MODULE_BODIES`           | 4,096 per module |
| `MAX_MODULE_COLLIDERS`        | 8,192 per module |
| `MIN_SHAPE_SIZE`              | 0.01 m (radius, half extent or half height) |
| `MAX_SHAPE_SIZE`              | 1,000 m        |
| `MAX_RAY_LENGTH`              | 10,000 m       |
| `MAX_QUERY_HITS`              | 256 per query  |
| `MAX_CONTACT_EVENTS_PER_TICK` | 1,024 per module |

## Realm settings

The tick rate and gravity are per realm, in an optional `[physics]` table of
`manifest.toml` ([source](formats/tbman/source.md#physics)). Both packs get the same
values ([tbman v1](formats/tbman/v1.md)), checked when the manifest is loaded and again
when a pack's manifest is decoded, since pack bytes are untrusted.

`PhysicsPlugin` puts them in the `PhysicsSettings` resource: the defaults until a pack is
read, then the pack's on every `PackReadEvent`. A change to the resource retimes
`Time<Fixed>` in `First`, with the rate clamped into range so a bad value can't stop the
clock or panic.

## Server authority and determinism

The server is the authority: it runs the real simulation and clients show it (with
prediction for the local player later). Clients never tell the server where bodies are.

Cross-platform determinism isn't required, but two runs of the same build with the same
inputs must reach the same state. Rapier is deterministic in that sense as long as bodies,
colliders and joints are added in the same order with the same handles, so the sync must:

- create and remove rapier objects in a fixed order (module load order, then handle slot
  order), never in hash map or query iteration order
- step with the fixed `1 / tick_rate`, never the frame's delta
- not use the `parallel` feature without checking it keeps this property

## Spike

`crates/runtime/runtime_physics/examples/spike.rs`: 1,000 dynamic bodies, half boxes and
half spheres of random size, in 10 x 10 columns 10 layers high, dropped onto a fixed
200 m slab and stepped 10,000 times at 1/60 s. The hash is blake3 over every body's
position, rotation, linear and angular velocity bits, in handle order.

```
cargo run --profile release-dev -p runtime_physics --example spike
cargo run --profile release-dev -p runtime_physics --example spike --features rapier3d/enhanced-determinism
```

Measured 2026-11-30 on an Apple M5, rustc 1.100.1, rapier3d 0.36.1, `release-dev`
profile, single threaded, three runs each:

| build                  | mean per step | first 600 steps (all awake) | median | p99   | asleep at the end | state hash |
|------------------------|---------------|-----------------------------|--------|-------|-------------------|------------|
| default features       | 0.20 ms       | 0.74 to 0.78 ms             | 0.10 ms | 0.84 ms | 771 of 1,000 | `0bed387a…6d34`, all runs |
| `enhanced-determinism` | 0.71 ms       | 0.76 to 0.80 ms             | 0.69 ms | 0.89 ms | 47 of 1,000  | `efcc224a…35b2`, all runs |

- **Same-build determinism holds.** Every run of a build gave the same hash.
- **Cost:** with every body awake, 1,000 bodies take about 0.75 ms a tick, so the 60 Hz
  budget of 16.7 ms is far off. Once the pile settles most bodies sleep and a tick costs
  about 0.1 ms.
- **`enhanced-determinism`** costs only a few percent per awake body (the first 600
  steps), but it changes the simulation: its software math gives different results, and
  only 47 bodies fell asleep instead of 771, so over the whole run it was 3.5 times slower.
  That's a property of this scene settling, not the feature's raw cost, but it means
  sleep thresholds would need tuning before using it. Kept off.
