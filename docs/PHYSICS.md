# Physics

How physics works in terobit, what's built, and what's still to come. Open work is
tracked as [F12](../TODO.md) in the TODO.

**State:** step 4 (queries). Modules make and drive bodies with the `RigidBody`,
`Collider`, `Velocity`, `ExternalForce` and `ExternalImpulse` components, decoded into the
host components `PhysicsBody`, `PhysicsCollider`, `PhysicsVelocity`,
`PhysicsExternalForce` and `PhysicsExternalImpulse`. They are synced into rapier, stepped
at the realm's tick rate and written back to `Transform`s and velocities, at most four
ticks a frame, with the client drawing between ticks. Modules' pre-physics and
post-physics stages run once per tick around the step. Modules can raycast, shape cast
and overlap against every collider, and get read-only handles to entities they don't
own. Contact notices come next.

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
`bevy_time`, `bevy_transform` and `bevy_math`), never the renderer, so the server can run
it.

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
 ├─ First        when PhysicsSettings changed: Time<Fixed>'s timestep and
 │               Time<Virtual>'s max delta (before the clocks advance);
 │               module post-render stage, for the frame before
 ├─ PreUpdate    input
 ├─ RunFixedMainLoop, before the loop
 │               write FrameInfo's frame fields, with the ticks the loop will run
 ├─ FixedUpdate  0 to 4 times:
 │    ├─ SandboxSystems::PrePhysics           module pre-physics stage: tick fields,
 │    │                                       mirror sync, the call, writeback,
 │    │                                       command apply
 │    ├─ PhysicsSystems::SyncIn
 │    │    ├─ settings: step length from Time<Fixed>, gravity if it changed
 │    │    ├─ new and changed PhysicsBody     (spawn order)
 │    │    ├─ new and changed PhysicsCollider (spawn order)
 │    │    ├─ Transform writes: teleports, fixed and kinematic moves (spawn order)
 │    │    └─ written velocities, changed forces, new impulses (spawn order)
 │    ├─ PhysicsSystems::Step                 one rapier step, 1 / tick_rate seconds
 │    ├─ PhysicsSystems::SyncOut              speed limit, body poses back to Transform,
 │    │                                       velocities to Velocity, impulses to zero
 │    ├─ queue contact notices               (step 5)
 │    └─ SandboxSystems::PostPhysics          module post-physics stage
 ├─ Update       module pre-render stage
 ├─ PostUpdate   client only: interpolate drawn Transforms between the last two ticks,
 │               then transform propagation
 └─ render
```

A module sees exactly one pre-physics and post-physics pair per physics step, and none in
a frame that runs no tick. Pre-physics commands are applied before `SyncIn`, so a module
moving something in pre-physics moves it in that same tick's step.

The sandbox and physics don't know about each other. Each orders only its own sets:
`SandboxSystems::PrePhysics` before `PostPhysics`, and `SyncIn`, `Step`, `SyncOut` in a
chain. `RuntimeStageOrderPlugin` in `runtime_core`, where both are added, puts
`PrePhysics` before `SyncIn` and `PostPhysics` after `SyncOut`. The sandbox alone (its
tests, a tool with no physics) runs the physics stages on `Time<Fixed>` all the same.

Simulation code in the physics stages must advance by `FrameInfo::fixed_delta_secs`, the
tick's length, not `delta_secs`, the frame's.

### The tick cap

The cap is `Time<Virtual>`'s max delta, set to `MAX_PHYSICS_TICKS_PER_FRAME` timesteps
(66.7 ms at 60 Hz) and kept in step with the tick rate. Bevy's fixed loop runs one tick
for each timestep of virtual time that passed, so a frame can't owe more than four ticks
plus the part of one it already owed, which is under one. After a stall the rest of the
real time is never added to virtual time: the game slows down, and nothing is carried
into the next frame.

This was chosen over replacing Bevy's fixed loop with one that counts ticks: it is one
value on a clock Bevy already keeps, and everything driven by virtual time (animation,
module stages) slows down with physics instead of running ahead of it. The cost is that a
client below 15 frames a second at 60 Hz runs slower than real time, which is the point.

## Interpolation

`PhysicsPlugin { interpolate: true }`, which only the client sets. In `PostUpdate`, before
transform propagation, each body physics owns has its `Transform` set to its last two
tick poses mixed by `Time<Fixed>`'s overstep fraction, so motion is smooth at any frame
rate. It shows the world up to one tick in the past. The server leaves it off: its
`Transform`s are always the ticked state.

Interpolation never feeds back into the simulation:

- the simulated pose is rapier's. `SyncOut` keeps a body's last two tick poses next to its
  handle, and interpolation mixes those, never a `Transform`
- every write physics makes to a `Transform`, by `SyncOut` or interpolation, is recorded
  as the body's last written pose. `SyncIn` only compares a `Transform` against that
  record to find writes from elsewhere; it reads a pose from the `Transform` only when
  the two differ, which is a teleport
- a `Transform` written by something else since physics last wrote it is left alone by
  interpolation, so the write survives to the next tick and teleports the body
- a teleport sets both tick poses to the new pose, so nothing is drawn sliding from the
  old place

## Transform ownership

- physics owns the `Transform` of a dynamic body and of a kinematic body moved by
  velocity. A write from anything else (a module through a command, DIRECT `set` or a
  MIRROR writeback, or host code) teleports the body on the next tick: rapier sets its
  pose and wakes it, keeping its velocity. The normal way to move one is `Velocity`,
  `ExternalForce` or `ExternalImpulse`
- a kinematic body moved by position follows its `Transform`: rapier moves it there over
  the next tick and gives it the velocity of that move, so it pushes dynamic bodies
  properly. Physics never writes its `Transform`
- fixed bodies and colliders without a body never move on their own. A `Transform` write
  moves them
- physics ignores `Transform` scale, and keeps it when it writes. The collider sets the
  size, so a scaled mesh and its collider never silently disagree. A scale-only write
  isn't a teleport
- physics takes a `Transform` as the world pose, so a physics entity shouldn't have a
  parent
- a `Transform` that isn't finite, or whose rotation can't be normalized, never reaches
  rapier: it is ignored with a warning (a new body starts at the origin)

## Components

### Host components

Ordinary Bevy components that host code inserts, and that the sandbox's ABI decode
inserts from the module components below. Their fields are private and every value is
checked when one is built, returning a `PhysicsValueError`, so an invalid one can't exist
and the sync never checks again. `PhysicsBody` and `PhysicsCollider` require a
`Transform`.

| component         | what it holds                                                    |
|-------------------|------------------------------------------------------------------|
| `PhysicsBody`     | kind: dynamic, fixed, kinematic by position or kinematic by velocity. Gravity scale (±`MAX_GRAVITY_SCALE`), linear and angular damping (0 to `MAX_DAMPING`), locked axes, CCD, can sleep |
| `PhysicsCollider` | a cuboid, sphere, capsule or cylinder (capsules and cylinders along y), every size from `MIN_SHAPE_SIZE` to `MAX_SHAPE_SIZE`. Density (`MIN_DENSITY` to `MAX_DENSITY`, default 1 kg/m³ like rapier), friction (0 to `MAX_FRICTION`, default 0.5), restitution (0 to 1), sensor, collision groups |
| `PhysicsVelocity` | linear (m/s) and angular (rad/s) velocity, each finite and at most `MAX_LINEAR_SPEED` or `MAX_ANGULAR_SPEED` long |
| `PhysicsExternalForce` | a force (N) and torque (N·m), each at most `MAX_FORCE` long |
| `PhysicsExternalImpulse` | a linear (N·s) and angular (N·m·s) impulse, each at most `MAX_IMPULSE` long |

- a collider and its body are on the same entity in v1. A collider on an entity without a
  body is a fixed collider at the entity's `Transform`. Child colliders come later
- a body without a collider has no mass, and rapier's gravity is a force proportional to
  mass, so nothing moves it
- removing the body leaves its collider as a fixed one where the body was; adding a body
  back takes the collider over
- changing either component updates the rapier object in place, keeping its handle
- `PhysicsVelocity` is opt in: physics writes it after every tick only on bodies that
  have it. A value written by anything else (or inserted) is the body's velocity from the
  next tick and wakes it; `SyncIn` compares against the value physics last wrote, so its
  own write back isn't a new velocity. Only dynamic and velocity-kinematic bodies take
  one; fixed and position-kinematic bodies only report theirs
- `PhysicsExternalForce` is handed to rapier when it changes (or the body is added or
  changed), and rapier keeps applying it every step. Removing it clears it at once
- `PhysicsExternalImpulse` is applied on the next tick, then `SyncOut` sets every impulse
  back to zero, on any entity. Two writes before a tick push once, with the last
- forces and impulses only act on dynamic bodies, through the center of mass
- rapier has no speed limit. `SyncOut` slows a body past `MAX_LINEAR_SPEED` or
  `MAX_ANGULAR_SPEED` to just under it (a non-finite velocity becomes zero) with a
  warning, so every velocity a module reads is one it may write back

### ABI components (step 3)

In `terobit_v1_abi::ecs::components::{body, collider, velocity, force}`. Each is a
`#[repr(C)]` `Pod` struct of 4 byte fields with no padding, its size asserted at compile
time and its offsets pinned in the ABI tests. Enums are `u32` tags, bools are `u32` 0 or
1. The sandbox decodes each through the host component's constructor, so there is one set
of rules, and rejects the whole buffer with `BAD_COMPONENT` on a wrong length, an unknown
tag, a bool that isn't 0 or 1, a lock bit that isn't one, a non-zero unused size, or any
value the constructor refuses (NaN, infinity, out of range).

**`RigidBody`, id 6, 28 bytes**

| offset | type  | field             | rule                                         |
|--------|-------|-------------------|----------------------------------------------|
| 0      | `u32` | `kind`            | `BODY_KIND_DYNAMIC` 0, `FIXED` 1, `KINEMATIC_POSITION` 2, `KINEMATIC_VELOCITY` 3 |
| 4      | `f32` | `gravity_scale`   | ±`MAX_GRAVITY_SCALE`                         |
| 8      | `f32` | `linear_damping`  | 0 to `MAX_DAMPING`                           |
| 12     | `f32` | `angular_damping` | 0 to `MAX_DAMPING`                           |
| 16     | `u32` | `locked_axes`     | `LOCK_TRANSLATION_X/Y/Z` bits 0 to 2, `LOCK_ROTATION_X/Y/Z` bits 3 to 5, nothing else |
| 20     | `u32` | `ccd`             | 0 or 1                                       |
| 24     | `u32` | `can_sleep`       | 0 or 1                                       |

**`Collider`, id 7, 40 bytes**

| offset | type       | field         | rule                                        |
|--------|------------|---------------|---------------------------------------------|
| 0      | `u32`      | `shape`       | `COLLIDER_SHAPE_CUBOID` 0, `SPHERE` 1, `CAPSULE` 2, `CYLINDER` 3 |
| 4      | `[f32; 3]` | `size`        | cuboid: half extents; sphere: radius, 0, 0; capsule and cylinder: half height, radius, 0. Used parts `MIN_SHAPE_SIZE` to `MAX_SHAPE_SIZE`, unused ones exactly 0 (not -0) |
| 16     | `f32`      | `density`     | `MIN_DENSITY` to `MAX_DENSITY`              |
| 20     | `f32`      | `friction`    | 0 to `MAX_FRICTION`                         |
| 24     | `f32`      | `restitution` | 0 to `MAX_RESTITUTION`                      |
| 28     | `u32`      | `sensor`      | 0 or 1                                      |
| 32     | `u32`      | `memberships` | any                                         |
| 36     | `u32`      | `filter`      | any                                         |

**`Velocity` (8), `ExternalForce` (9), `ExternalImpulse` (10), 24 bytes each**

| offset | type       | `Velocity`       | `ExternalForce` | `ExternalImpulse` |
|--------|------------|------------------|-----------------|-------------------|
| 0      | `[f32; 3]` | `linear`, m/s    | `force`, N      | `linear`, N·s     |
| 12     | `[f32; 3]` | `angular`, rad/s | `torque`, N·m   | `angular`, N·m·s  |

Each vector is finite and at most `MAX_LINEAR_SPEED` / `MAX_ANGULAR_SPEED`, `MAX_FORCE` or
`MAX_IMPULSE` long.

- insert, remove, DIRECT `get` and `set` and MIRROR work on every one. A commands buffer
  applied in pre-physics lands before that tick's `SyncIn`
- `get` and a mirror sync read what the host holds now: after a tick, the `Transform`
  and `Velocity` physics wrote, and an impulse already reset to zero. Physics' writes
  stamp Bevy change ticks like any other, so a mirror copies them on its next sync
- a `set` or writeback of a physics component only writes a value that differs, so a
  module handing every row out mutably doesn't wake bodies or reapply forces. A
  `Transform` rotation that is already unit length is decoded bit for bit, so writing an
  unchanged `Transform` back isn't a teleport
- the body and collider require a `Transform`: adding one to an entity without a
  `Transform` gives it an identity one
- the limits are copied into the ABI, for the SDK to clamp to, and asserted equal to
  `runtime_consts::physics` at compile time in the sandbox
- the SDK (`terobit_v1`) builds them with `RigidBody::dynamic()`, `Collider::cuboid(..)`,
  `Velocity::new(..)`, `ExternalImpulse::linear(..)` and so on. Every setter clamps into
  range (NaN becomes the default, a non-finite vector zero), so a built value is never
  rejected

#### The caps

The planner counts `PhysicsBody` and `PhysicsCollider` components on the module's
entities. The first time a buffer adds one, it counts what the module owns now (one pass
over the entities with that component), then follows the buffer record by record: a
`SPAWN` or `INSERT` adds one for each body or collider the entity didn't have yet
(replacing one adds none), and a `REMOVE` or `DESPAWN` takes one away for each it had. The
record that takes the count past `MAX_MODULE_BODIES` or `MAX_MODULE_COLLIDERS` rejects the
whole buffer with `LIMIT_REACHED` (status 10). The count is a running one, so at the cap a
buffer must despawn before it spawns. Host entities and other modules' don't count.

## The sync

`PhysicsWorld` is a resource holding rapier's own `PhysicsWorld` (body and collider sets,
pipeline, broad and narrow phase, islands, joints, CCD solver, integration parameters)
plus a map from entity to body handle and from entity to collider handle. Each rapier
body and collider holds its entity's bits in `user_data`, the way back. Read access is
public for host code; changes only go through the components.

- `SyncIn` finds new and changed components with change detection, and `Transform`
  writes by comparing against the pose physics last wrote. Each list is sorted by spawn
  order (entity index, then generation) before rapier sees it. Not `Entity`'s own `Ord`:
  its bits are opaque and, in Bevy 0.20, run against spawn order
- `SyncOut` writes poses only for bodies physics owns, and skips the write when the pose
  didn't change, so a sleeping body doesn't trigger transform propagation
- removal doesn't wait for a tick: observers on `Remove<PhysicsBody>` and
  `Remove<PhysicsCollider>` (which fire on despawn too, like `ModuleOwned`'s in
  `runtime_sandbox`) take the object out of rapier and the map at once. An entity already
  gone, or removed twice, does nothing
- a settings change takes effect on the next tick. The step length is read from
  `Time<Fixed>` every tick, so a new tick rate never steps with the old length. A new
  gravity wakes every body, or sleeping ones would ignore it. A gravity that isn't
  allowed is kept out of rapier with a warning, since the resource can be changed by
  anything

## Queries

`PhysicsWorld` answers four queries, returning entities and nothing sandbox specific:
`raycast` (the nearest hit), `raycast_all`, `shapecast` (the first hit of a shape swept
along a direction, without turning) and `overlap` (every collider touching a shape at a
pose). Each hit has the entity, the point, the outward normal and the distance along the
ray or cast. An overlap's point is the hit collider's center, its normal zero and its
distance 0; a hit at distance 0 (a solid ray or a cast starting inside) has a zero
normal.

- every request is checked when built (`RayRequest`, `ShapeCastRequest`, `QueryShape`,
  `OverlapRequest`, failing with a `QueryRequestError`): finite values, a direction that
  isn't zero (normalized here), a max distance from 0 to `MAX_RAY_LENGTH`, a rotation
  that isn't zero (normalized), and shape sizes through the collider constructors
- filters (`QueryFilterSpec`): collision groups (a collider is hit when its memberships
  share a bit with the query's filter and its filter shares a bit with the query's
  memberships, the test colliders use with each other), whether sensors count, one
  entity to exclude, and solid or hollow for rays starting inside a shape
- results are sorted nearest first, ties by spawn order (entity index, then generation),
  and capped at `MAX_QUERY_HITS`. Not `Entity`'s own `Ord`, whose bits run against spawn
  order
- a query reads rapier as the last step left it. Removals are seen at once (their rapier
  objects go with the component), but adds and moves only reach the broad phase in the
  step

What a module's query sees in each stage:

| stage        | sees                                                                  |
|--------------|-----------------------------------------------------------------------|
| pre-physics  | the end of the last tick: this tick's spawns, moves and teleports, from this stage or earlier this frame, aren't in it yet |
| post-physics | this tick's result                                                    |
| pre-render, post-render | the last tick of the frame                                 |

### From modules

Host calls `raycast`, `raycast_all`, `shapecast` and `overlap` in the `terobit_v1` import
module, each taking a `QueryRequest` pointer and a `QueryHit` buffer and returning the
hits written or a negative `QUERY_*` code (`terobit_v1_abi::ecs::physics`). Only the hits
that fit in the buffer are written, nearest first, and only those get handles. Each
module call (a stage, or `main`) may make `MAX_PHYSICS_QUERIES_PER_STAGE` queries; past
that every query returns `QUERY_LIMIT_REACHED` until the next call. Errors never trap or
poison: a bad pointer or negative length is `OUT_OF_BOUNDS`, any value the request
checks refuse, an unknown flag or shape, a non-zero unused size, or an exclude handle
that names nothing is `BAD_REQUEST`, and a buffer under one hit is `BUFFER_TOO_SMALL`.
Rays ignore the request's rotation and shape fields; overlaps ignore its direction and
distance.

**`QueryRequest`, 80 bytes**

| offset | type       | field          |
|--------|------------|----------------|
| 0      | `[f32; 3]` | `position`     |
| 12     | `[f32; 4]` | `rotation`     |
| 28     | `[f32; 3]` | `direction`    |
| 40     | `f32`      | `max_distance` |
| 44     | `u32`      | `shape`, a `COLLIDER_SHAPE_*` |
| 48     | `[f32; 3]` | `size`, as in `Collider` |
| 60     | `u32`      | `memberships`  |
| 64     | `u32`      | `filter`       |
| 68     | `u32`      | `flags`: `SENSORS` 1, `HOLLOW` 2, `EXCLUDE` 4 |
| 72     | `Handle`   | `exclude`, read with `EXCLUDE` |

**`QueryHit`, 40 bytes**

| offset | type       | field      |
|--------|------------|------------|
| 0      | `Handle`   | `handle`   |
| 8      | `u32`      | `flags`: `HIT_FOREIGN` 1, `HIT_HANDLE_REFUSED` 2 |
| 12     | `[f32; 3]` | `point`    |
| 24     | `[f32; 3]` | `normal`   |
| 36     | `f32`      | `distance` |

| code | name                    |
|------|-------------------------|
| -1   | `QUERY_OUT_OF_BOUNDS`   |
| -2   | `QUERY_BAD_REQUEST`     |
| -3   | `QUERY_BUFFER_TOO_SMALL`|
| -4   | `QUERY_LIMIT_REACHED`   |
| -5   | `QUERY_UNAVAILABLE` (no physics, or outside a module call) |

The SDK's `terobit_v1::physics` has `raycast(origin, direction, max) -> Option<Hit>`,
`try_raycast`, `raycast_all`, `shapecast` and `overlap` (taking a `Collider` for the
shape) and a `QueryFilter` builder. A `Hit`'s `target` is `Target::Own(Entity)`,
`Target::Foreign(ForeignEntity)` or `None` for a refused handle.

### Read-only handles

A query reports hits on every collider, the module's own and every other module's and
the host's. A hit on the module's own entity carries its normal handle. Any other hit
carries a read-only handle in the module's own table (`SlotState::Foreign`), with
`HIT_FOREIGN` set:

- reads work: `handle_get(slot, generation, component, out, len)` copies one component
  of any entity the module has a handle to, owned or read-only, in the `SPAWN` layout,
  returning its size, or 0 if the entity doesn't have it. Entity bits never reach the
  module
- writes don't: `SPAWN`, `DESPAWN`, `INSERT` and `REMOVE` naming one reject the buffer
  with `STATUS_READ_ONLY_HANDLE` (11). DIRECT and MIRROR rows are only ever the module's
  own entities, so a read-only handle is never a row to `set` or write back
- one handle per entity per module: a map from entity to slot in each `HandleTable`, so
  the same entity always comes back with the same handle, from any query
- lifetime: handing one out adds the module and handle to the entity's `ForeignHeld`
  marker. When the entity is despawned, an observer on removing that marker logs each
  holder in `ModuleDespawnLog`, and each holder's slot is freed and noticed when it next
  drains the log, exactly like its own entities' despawns, so the notice comes once.
  `handle_release(slot, generation)` drops one early: the slot is freed, the module is
  taken off the marker (the marker goes with the last holder), and no notice follows.
  Releasing one of the module's own handles is `HANDLE_NOT_FOREIGN`
- caps: read-only handles count against `MAX_MODULE_HANDLES` like any slot, and a module
  holds at most `MAX_MODULE_FOREIGN_HANDLES` (8,192). Past either, a hit is still
  reported, with `NULL_HANDLE` (all bits set) and `HIT_HANDLE_REFUSED`; releasing some
  lets later hits have them again
- `handle_get` and `handle_release` return a negative `HANDLE_*` code
  (`terobit_v1_abi::handles`) for anything else: `OUT_OF_BOUNDS` -1, `BAD_LENGTH` -2,
  `UNKNOWN_COMPONENT` -3, `STALE` -4, `NOT_FOREIGN` -5, `UNAVAILABLE` -6

## Contact notices (step 5)

Started and stopped touching, queued per module per tick and written before the
post-physics stage like despawn notices, at most `MAX_CONTACT_EVENTS_PER_TICK` per tick
with an overflow flag.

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
| `MAX_GRAVITY_SCALE`           | 10, either way |
| `MAX_DAMPING`                 | 100            |
| `MIN_DENSITY`                 | 0.001 kg/m³    |
| `MAX_DENSITY`                 | 100,000 kg/m³  |
| `DEFAULT_DENSITY`             | 1 kg/m³        |
| `MAX_FRICTION`                | 10             |
| `DEFAULT_FRICTION`            | 0.5            |
| `MAX_RESTITUTION`             | 1              |
| `MAX_LINEAR_SPEED`            | 1,000 m/s      |
| `MAX_ANGULAR_SPEED`           | 1,000 rad/s    |
| `MAX_FORCE`                   | 1e9 N or N·m   |
| `MAX_IMPULSE`                 | 1e8 N·s or N·m·s |
| `MAX_MODULE_BODIES`           | 4,096 per module |
| `MAX_MODULE_COLLIDERS`        | 8,192 per module |
| `MIN_SHAPE_SIZE`              | 0.01 m (radius, half extent or half height) |
| `MAX_SHAPE_SIZE`              | 1,000 m        |
| `MAX_RAY_LENGTH`              | 10,000 m       |
| `MAX_QUERY_HITS`              | 256 per query  |
| `MAX_PHYSICS_QUERIES_PER_STAGE` | 1,024 per module per stage call |
| `MAX_MODULE_FOREIGN_HANDLES` (`runtime_consts::sandbox`) | 8,192 per module |
| `MAX_CONTACT_EVENTS_PER_TICK` | 1,024 per module |

## Realm settings

The tick rate and gravity are per realm, in an optional `[physics]` table of
`manifest.toml` ([source](formats/tbman/source.md#physics)). Both packs get the same
values ([tbman v1](formats/tbman/v1.md)), checked when the manifest is loaded and again
when a pack's manifest is decoded, since pack bytes are untrusted.

`PhysicsPlugin` puts them in the `PhysicsSettings` resource: the defaults until a pack is
read, then the pack's on every `PackReadEvent`. A change to the resource retimes
`Time<Fixed>` and the tick cap in `First`, with the rate clamped into range so a bad value
can't stop the clock or panic, and reaches rapier on the next tick.

## Server authority and determinism

The server is the authority: it runs the real simulation and clients show it (with
prediction for the local player later). Clients never tell the server where bodies are.

Cross-platform determinism isn't required, but two runs of the same build with the same
inputs must reach the same state. Rapier is deterministic in that sense as long as bodies,
colliders and joints are added in the same order with the same handles, so the sync must:

- create, change and remove rapier objects in a fixed order, never in hash map or query
  iteration order. Step 1 sorts by spawn order, and module
  bodies are still in spawn order; sorting by module load order, then handle slot, is
  still open
- step with the fixed `1 / tick_rate`, never the frame's delta
- not use the `parallel` feature without checking it keeps this property

## Spike

`crates/runtime/runtime_physics/examples/spike.rs`: 1,000 dynamic bodies, half boxes and
half spheres of random size, in 10 x 10 columns 10 layers high, dropped onto a fixed
200 m slab and stepped 10,000 times at 1/60 s. The hash is blake3 over every body's
position, rotation, linear and angular velocity bits, in handle order. The scene and hash
are in `examples/common`, shared with `spike_sync` and the determinism tests.

```
cargo run --profile release-dev -p runtime_physics --example spike
cargo run --profile release-dev -p runtime_physics --example spike --features rapier3d/enhanced-determinism
cargo run --profile release-dev -p runtime_physics --example spike_sync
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

### Through the sync (step 1)

`spike_sync` spawns the same scene as `PhysicsBody` and `PhysicsCollider` entities and
times each run of `FixedUpdate` (`SyncIn`, the step, `SyncOut`). Its step is
`Time<Fixed>`'s 16,666,666 ns, not `1.0 / 60.0` (16,666,668 ns as an f32), so it is
compared against rapier stepped directly with that same length. Measured 2026-12-01, same
machine and profile, three quiet runs each:

| build                                 | mean per step | first 600 steps | median   | p99     | asleep at the end | state hash |
|---------------------------------------|---------------|-----------------|----------|---------|-------------------|------------|
| rapier directly, 16,666,666 ns        | 0.34 ms       | 0.73 ms         | 0.108 ms | 0.84 ms | 766 of 1,000      | `bba80085…5ec7`, all runs |
| through `PhysicsPlugin`               | 0.36 ms       | 0.76 ms         | 0.127 ms | 0.87 ms | 766 of 1,000      | `bba80085…5ec7`, all runs |
| step 0's spike, `1.0 / 60.0`, again   | 0.20 ms       | 0.74 ms         | 0.100 ms | 0.84 ms | 771 of 1,000      | `0bed387a…6d34`, as before |

- **The sync hands rapier exactly the scene.** Same hash as rapier driven directly, so it
  adds nothing and reorders nothing. That needed the spawn-order sort: sorting by
  `Entity` gave the bodies handles in reverse and only 105 bodies fell asleep.
- **The sync costs about 0.02 ms a tick for 1,000 bodies**, about 20 ns a body, mostly
  `SyncOut` visiting every body. Sleeping bodies aren't rewritten.
- **The mean is higher than step 0's** only because the two step lengths settle the pile
  differently: at 16,666,666 ns it takes longer to fall asleep. While every body is awake
  (the first 600 steps) the cost is the same.
