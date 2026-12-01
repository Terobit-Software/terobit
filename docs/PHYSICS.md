# Physics

How physics works in terobit, what's built, and what's still to come. Open work is
tracked as [F12](../TODO.md) in the TODO.

**State:** step 8 (hardening). Modules make and drive bodies with the `RigidBody`,
`Collider`, `Velocity`, `ExternalForce` and `ExternalImpulse` components, decoded into the
host components `PhysicsBody`, `PhysicsCollider`, `PhysicsVelocity`,
`PhysicsExternalForce` and `PhysicsExternalImpulse`. They are synced into rapier, stepped
at the realm's tick rate and written back to `Transform`s and velocities, at most four
ticks a frame, with the client drawing between ticks. Modules' pre-physics and
post-physics stages run once per tick around the step. Modules can raycast, shape cast
and overlap against every collider, and get read-only handles to entities they don't
own. Colliders that ask for it send their module contact notices when they start or
stop touching something. A hostile module can't take the host down through physics (see
[Hostile load](#hostile-load)). Mesh colliders come next.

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
 │    ├─ route contact events                 first thing in the post-physics system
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
| `PhysicsCollider` | a cuboid, sphere, capsule or cylinder (capsules and cylinders along y), every size from `MIN_SHAPE_SIZE` to `MAX_SHAPE_SIZE`. Density (`MIN_DENSITY` to `MAX_DENSITY`, default 1 kg/m³ like rapier), friction (0 to `MAX_FRICTION`, default 0.5), restitution (0 to 1), sensor, collision groups, report events (off by default) |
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
- `SyncOut` slows a body past `MAX_LINEAR_SPEED` or `MAX_ANGULAR_SPEED` to just under it
  with a warning, so every velocity a module reads is one it may write back. rapier caps
  linear speed itself at 400 m/s (`normalized_max_linear_velocity`), so in practice only
  the angular clamp ever fires. A body whose pose or velocity comes out of the step not
  finite, or whose pose is past `MAX_POSITION`, is removed from physics instead (see
  [Hostile load](#hostile-load))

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

**`Collider`, id 7, 44 bytes**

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
| 40     | `u32`      | `report_events` | 0 or 1: contact notices for this collider (step 5) |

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
buffer must despawn before it spawns. Host entities and other modules' don't count toward
the module's cap. The same pass counts every module's, and a record that takes all
modules together past `MAX_WORLD_MODULE_BODIES` or `MAX_WORLD_MODULE_COLLIDERS` is
refused the same way; host entities don't count there either.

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
module call (a stage, or `main`) may make `MAX_PHYSICS_QUERIES_PER_STAGE` queries, and
all of them together may reach `MAX_PHYSICS_QUERY_COLLIDERS_PER_STAGE` colliders: each
collider whose bounding box the ray or shape crosses costs one, hit or not, filtered out
or not, since that is what rapier tests (`QueryBudget`, the `_within` forms of the
queries). The query that passes the budget returns `QUERY_LIMIT_REACHED` and spends the
rest; past either cap every query returns it until the next call. Errors never trap or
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

## Contact notices

A collider built with `report_events` (`PhysicsCollider::with_report_events`, the ABI
`Collider`'s `report_events` 1, the SDK's `Collider::report_events()`) has rapier track
when it starts and stops touching other colliders, through
`ActiveEvents::COLLISION_EVENTS`. Sensors use the same flag: entering and leaving one is
a start and a stop. Changing the flag (DIRECT `set` or `INSERT`) reaches rapier at the
next `SyncIn`.

### In physics

`sync::step` hands rapier a collector (`contacts.rs`) that buffers each event with its
two entities, and replaces `PhysicsWorld::contact_events` with the step's list, so it is
read after `SyncOut` and cleared by the next step. `PhysicsWorld::steps` counts steps, so
a reader can tell a new tick's list from one it has seen. Each `ContactEvent` has:

- `kind`: started or stopped
- `a` and `b`: the two entities, `a` the one spawned first, and whether each one's
  collider reports events (rapier reports a pair when either does)
- `sensor`: one of them is a sensor
- `removed`: a stop because a collider was removed (its component, or its entity
  despawned). rapier gives it in the next step, after the collider is gone from its sets,
  so the removal observer keeps the collider's entity and flag in `PhysicsWorld` until
  that step
- `contact`, on starts between two solid colliders only: the deepest contact point,
  halfway between the two surfaces, and the unit normal from `a` toward `b`. Cheap:
  rapier passes the contact pair with the event, and the point is two transforms of its
  deepest contact. Sensors compute no contacts and a stop has none left, so they have
  none. Both are where the narrow phase found them during the step, before the step's
  motion, so they can trail the written pose by up to a tick

The list is sorted by kind (stops first: a removal is noticed at the start of the step,
before any new touch), then by the pair's spawn order, and capped at
`MAX_CONTACT_EVENTS_PER_TICK`; `contact_events_dropped` counts the rest, with a warning.

rapier only reports changes, so a resting pile makes no events. Some edges:

- turning the flag off mid-contact means no stop is reported
- turning it on mid-contact gives no start, but rapier does report the stop when they
  part
- a removed collider gives a stop only for contacts that had started with events on

### To modules

`runtime_sandbox::contacts`. The post-physics system first routes the tick's list (once
per step), so after `SyncOut` and before the module stage of the same tick:

- a module gets an event when it owns at least one of the two entities and that entity's
  collider reports events. Ownership is `ModuleOwned`, or, for a collider removed since
  the last step, who owned it when it went (`ContactRouting`, filled by an observer on
  removing `PhysicsCollider`, which runs while `ModuleOwned` is still there)
- a contact between two of a module's own entities is one event: `this` is the one that
  reports, or `a` if both do
- the module's entity is `this`, with its own handle. `other` is:
  - the module's own handle, for its own entity
  - a read-only handle for another module's entity, from the same `handle_for` as
    queries, so the same handle a query returns, under the same caps. Past them, null
    with `CONTACT_OTHER_REFUSED`
  - for another module's entity already despawned: the read-only handle the module held,
    if any (its despawn notice frees it before the next stage), else null; both with
    `CONTACT_OTHER_FOREIGN`
  - null for an entity no module owns. Unlike queries, host entities get no handle
- the normal is turned around for `this`: it points from `other` toward `this`, `other`'s
  surface normal there, so a cube landing on the ground gets `[0, 1, 0]`
- only live modules that export `_terobit_v1_contact_notices_ptr` are routed to, so a
  module that can't read them is handed no read-only handles

Each module's `ContactQueue` holds at most `MAX_MODULE_CONTACT_NOTICES` (4,096); past
that new events aren't queued and are counted in `dropped`. Before every stage (with the
despawn notices) the host writes up to 128 into the guest's `ContactNotices`, so a tick's
events arrive in its post-physics stage and the rest carry over to the next stages, with
`overflow` 1 while more are queued. A guest without the export gets none and its queue is
dropped; a pointer whose buffer doesn't fit in its memory, or an export that traps, keeps
them queued with a warning. The host never reads the buffer back, and nothing a guest puts
there traps the host.

An event about an entity despawned in the same tick (or since) still arrives, with that
handle already stale: `this` after the module's own `DESPAWN` or a host despawn, and
`other` once the despawn notice is drained.

**`ContactNotices`, 6,156 bytes** (`terobit_v1_abi::notices`)

| offset | type                  | field      |
|--------|-----------------------|------------|
| 0      | `u32`                 | `count`, at most `CONTACT_NOTICE_CAPACITY` (128) |
| 4      | `u32`                 | `overflow`, 1 if more stay queued |
| 8      | `u32`                 | `dropped`, events lost to the queue cap since the last write |
| 12     | `[ContactEvent; 128]` | `events`, only `..count` are valid |

**`ContactEvent`, 48 bytes**

| offset | type       | field    |
|--------|------------|----------|
| 0      | `u32`      | `kind`: `CONTACT_STARTED` 0, `CONTACT_STOPPED` 1 |
| 4      | `u32`      | `flags`: `SENSOR` 1, `REMOVED` 2, `OTHER_FOREIGN` 4, `OTHER_REFUSED` 8, `HAS_POINT` 16 |
| 8      | `Handle`   | `this`   |
| 16     | `Handle`   | `other`  |
| 24     | `[f32; 3]` | `point`, with `HAS_POINT`, else zero |
| 36     | `[f32; 3]` | `normal`, with `HAS_POINT`, else zero |

The SDK's `terobit_v1::physics::contacts()` iterates this stage's events as
`ContactEvent`s: `kind()`, `sensor()`, `removed()`, `this()`, `other()` (an
`Option<Target>`), `other_is_foreign()`, `other_refused()`, `point()` and `normal()`, with
`more_queued()` and `dropped()` on the iterator.

## Limits

Every limit, in `runtime_consts::physics` unless it says otherwise, each with its reason
in its doc comment too.

| constant | value | why | past it |
|----------|-------|-----|---------|
| `DEFAULT_TICK_RATE` | 60 Hz | matches most displays | (a default) |
| `MIN_TICK_RATE` | 10 Hz | slower and ordinary speeds pass through thin colliders | the manifest is refused; the resource is clamped |
| `MAX_TICK_RATE` | 240 Hz | cost grows with the rate, and a server runs every realm | as `MIN_TICK_RATE` |
| `MAX_PHYSICS_TICKS_PER_FRAME` | 4 | the spiral of death after a stall | the rest of the frame's ticks are dropped: the game slows down |
| `DEFAULT_GRAVITY` | (0, -9.81, 0) m/s² | earth's, down -Y | (a default) |
| `MAX_GRAVITY` | 100 m/s² | about 10 g, keeps falling bodies within f32 and solver range | the manifest is refused; a bad resource value is kept out of rapier with a warning |
| `MAX_GRAVITY_SCALE` | 10, either way | a body's gravity stays under 10 x `MAX_GRAVITY` | the component is refused |
| `MAX_DAMPING` | 100 | stops a body within a few ticks; more fights the solver | refused |
| `MIN_DENSITY` / `MAX_DENSITY` | 0.001 / 100,000 kg/m³ | masses rapier can invert; mass and inertia stay inside f32 | refused |
| `DEFAULT_DENSITY` | 1 kg/m³ | rapier's default | (a default) |
| `MAX_FRICTION` / `DEFAULT_FRICTION` | 10 / 0.5 | past 10 everything already grips | refused |
| `MAX_RESTITUTION` | 1 | more adds energy every bounce | refused |
| `MIN_SHAPE_SIZE` | 0.01 m | under the solver's contact tolerances things jitter and tunnel | refused |
| `MAX_SHAPE_SIZE` | 1,000 m | f32 precision, and one shape can't cover the broad phase | refused |
| `MAX_LINEAR_SPEED` | 1,000 m/s | crosses a 1 m shape in under a tick even at 240 Hz | a component is refused; `SyncOut` slows a body to it (rapier's own cap is 400 m/s) |
| `MAX_ANGULAR_SPEED` | 1,000 rad/s | a tick would turn a body several times over | refused; slowed |
| `MAX_FORCE` | 1e9 N or N·m | throws 1 t to the speed limit in a tick; sums stay far from f32's range | refused |
| `MAX_IMPULSE` | 1e8 N·s or N·m·s | `MAX_FORCE` for one tick at 10 Hz | refused |
| `MAX_POSITION` | 100,000 m, each axis | f32 resolves about 8 mm there | a `Transform` past it never reaches rapier (a new body starts at the origin); a body the step takes past it is removed from physics |
| `MAX_MODULE_BODIES` | 1,024 per module | 1,024 awake bodies packed against each other step in about 6 ms ([Hostile load](#hostile-load)) | the buffer is refused, `LIMIT_REACHED` |
| `MAX_MODULE_COLLIDERS` | 2,048 per module | twice the bodies; fixed colliders never pair with each other | `LIMIT_REACHED` |
| `MAX_WORLD_MODULE_BODIES` | 4,096, all modules | bounds memory however many modules load | `LIMIT_REACHED` |
| `MAX_WORLD_MODULE_COLLIDERS` | 8,192, all modules | as above | `LIMIT_REACHED` |
| `MAX_COLLIDER_PAIRS` | 32 per collider per tick | a box packed among equal boxes touches 26; a pile costs a pair for every two bodies | the crowd check removes the collider's body and collider before the step; the count after the step removes any rapier paired past it anyway |
| `MAX_CONTACT_EVENTS_PER_TICK` | 1,024 per tick, the world | only a burst reaches it; bounds routing | the rest are dropped (stops kept first) and counted, with a warning |
| `MAX_RAY_LENGTH` | 10,000 m | past any scene that keeps f32 precision | the request is refused, `QUERY_BAD_REQUEST` |
| `MAX_QUERY_HITS` | 256 per query | bounds one call's copy into guest memory | the farthest are dropped |
| `MAX_PHYSICS_QUERIES_PER_STAGE` | 1,024 per module per stage call | bounds the calls | `QUERY_LIMIT_REACHED` until the next stage |
| `MAX_PHYSICS_QUERY_COLLIDERS_PER_STAGE` | 16,384 per module per stage call | a query's cost is the colliders it reaches, about 2 ms here | the query that passes it and every later one: `QUERY_LIMIT_REACHED` |
| `PHYSICS_TICK_BUDGET_MICROS` | 8,000 µs | half a 60 Hz frame; the rest is modules and rendering | the watchdog counts the tick as over |
| `MAX_MODULE_FOREIGN_HANDLES` (`sandbox`) | 8,192 per module | read-only handles are slots | the hit has no handle, `HIT_HANDLE_REFUSED` |
| `MAX_MODULE_CONTACT_NOTICES` (`sandbox`) | 4,096 queued per module | a module that never reads can't grow the queue | new events are dropped and counted |
| `PHYSICS_WATCHDOG_WARN_TICKS` (`sandbox`) | 30 ticks over budget | half a second: past a burst | a warning naming the dominant module |
| `PHYSICS_WATCHDOG_POISON_TICKS` (`sandbox`) | 180 ticks over budget | three seconds: a pile settling never lasts that long | the dominant module is poisoned and its physics removed |
| `PHYSICS_WATCHDOG_BLAME_PERCENT` (`sandbox`) | 50% | a module under it shares the load | it is only warned about |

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

**What is covered:** two runs of the same build on the same machine, with the same
inputs, reach the same state, in one process or in two. Rapier is deterministic in that
sense as long as bodies, colliders and joints are added in the same order with the same
handles, so the sync:

- creates, changes and removes rapier objects in a fixed order, never in hash map or
  query iteration order: every list is sorted by spawn order, and module bodies are in
  spawn order. Sorting by module load order, then handle slot, is still open
- steps with the fixed `1 / tick_rate`, never the frame's delta
- refuses pairs, removes crowds and removes broken bodies in spawn order, from rapier's
  state alone (never from wall clock time), so the guards decide the same way every run.
  The watchdog is the exception: it reads the step time, so whether it trips depends on
  the machine, though who it blames doesn't
- doesn't use the `parallel` feature without checking it keeps this property

Tested at three levels: `spike_scene_hash` (rapier and the sync, `tests/sim.rs`), the
fuzz harness (every invariant after every tick), and a recorded scene through the whole
stack (`runtime_core/src/determinism_tests.rs`). In the last, a wasm module plays a
script: it spawns a fixed ground and 24 cubes that report contacts, pushes some with
impulses on ticks 30, 120 and 170, despawns five on tick 90 and respawns them on 91, and
raycasts down through the pile four times, logging every hit and every contact notice it
is handed. The hash covers every module entity's `Transform` and `PhysicsVelocity` by
handle, plus both logs. It is the same for two runs in one process, and for two child
processes of the test binary run by `two_processes_hash_the_same`.

**What isn't:** cross-platform determinism isn't a goal, since physics is server
authoritative and clients only show the server's state. A different CPU, OS, compiler or
build profile can round differently and diverge; nothing tests or promises otherwise.
`rapier3d/enhanced-determinism` would cover it at a cost (see the spike), and is off.

## Hostile load

Modules are hostile: one will try to make the host slow, crash it, or grow its memory
without bound. Per-module caps alone don't stop a module making the step slow, so step 8
built the worst scenes one module can make within its caps, measured them, and added
guards until none of them pushes a tick past the budget.

**Budget:** `PHYSICS_TICK_BUDGET_MICROS`, 8 ms for a physics tick at 60 Hz, half the
frame, leaving the rest for modules and rendering. **Reference machine:** an Apple M5
(10 cores, 16 GB), single threaded physics, `release-dev` profile, rustc 1.100.1, rapier3d
0.36.1.

`crates/runtime/runtime_physics/examples/hostile.rs` builds each scene through
`PhysicsPlugin` and prints the step time, rapier's active contact pairs and the memory the
world holds (a counting allocator):

```
cargo run --profile release-dev -p runtime_physics --example hostile [scene] [bodies] [ticks]
RUST_LOG=off cargo run --profile release-dev -p runtime_physics --example hostile queries
```

### What it found

| scene (one module) | before | after |
|--------------------|--------|-------|
| `pile`: every body spawned at one point, all overlapping | 256 bodies: 80 ms first tick, 25 ms after, 97 MB. 512: 0.7 s, 520 MB. 1,024: **4.0 s and 2.4 GB in one tick**. 4,096 (the old cap) didn't finish in 10 minutes | 1,024: 3.3 ms the tick it appears (0.9 ms in the bench), 3.6 MB, every body removed before rapier pairs it. 4,096 (four modules): 9.9 ms, 12 MB, once |
| `pile-events`: the same, every collider reporting | 512 bodies: 0.43 s, 530 MB, 245,776 events | 4,096: 7.2 ms, 12 MB, no events: nothing ever touches |
| `stack`: one tall stack | 4,096: 16 ms first tick, 3 ms after | 1,024: 3.9 ms first, 1.0 ms after |
| `ccd`: fast CCD spheres fired at a wall | 4,096: 3.7 ms, 31 ms worst | 1,024: 1.1 ms, 2.2 ms worst |
| `grid`: cubes packed so each touches its neighbours, never sleeping (the densest scene that isn't a pile) | 4,096: 31 ms a tick, 139 MB | 1,024 (the new cap): **5.9 ms** a tick, 34 MB; the tick all 1,024 are spawned in is 15 ms. 4,096 (four modules at their caps): 32 ms; the watchdog poisons the module with the most |
| `queries`: 1,024 of each query in one stage, through a line of 1,024 bodies and 2,048 fixed colliders | `raycast_all`: 183 ms, `overlap` of a 2 km box: 365 ms, a stage. raycast and shapecast: under 1 ms | the stage stops at 16,384 colliders reached: 0.96 ms for the `raycast_all`s |

So on the reference machine no single module's scene keeps a 60 Hz tick over the 8 ms
budget. Two things still pass it for one tick: spawning 1,024 bodies at once (15 ms, rapier
inserting them all), and a pile of 4,096 from four modules (9.9 ms, removing them); the
watchdog's average ignores a single tick by design.

The pile is the one that kills the host, and it isn't rapier's solver: rapier makes a
contact pair for every two overlapping colliders, and its contact graph finds an edge by
walking a collider's edges, so a collider with d pairs costs d² to pair and to remove.
1,024 bodies in one place is 523,776 pairs, each about 3 KB. Filtering those pairs out with
collision groups left the broad phase fast (80 ms the first tick for 4,096, then about
1 ms), so the pairs are what had to be stopped, before rapier makes them.

### The guards

- **Lower caps.** `MAX_MODULE_BODIES` 4,096 to 1,024 and `MAX_MODULE_COLLIDERS` 8,192 to
  2,048: the densest legal scene, 1,024 awake bodies each touching its neighbours, is
  7.7 ms a tick, under budget. 4,096 was 31 ms.
- **World caps.** `MAX_WORLD_MODULE_BODIES` (4,096) and `MAX_WORLD_MODULE_COLLIDERS`
  (8,192) across all modules, so loading more modules can't grow memory without bound.
  Four modules at their caps can still be over the time budget together; the watchdog
  handles that.
- **The crowd check** (`crowd.rs`), before every step. Every collider is in a bounding
  volume tree for its size level (bounding radius, levels a factor of 4 apart): colliders
  of bodies that move updated in place each tick and refitted, the way rapier keeps its
  broad phase, and fixed colliders rebuilt only when one changes. A collider on an awake
  body counts the colliders at least its size whose boxes overlap its own, from its level
  up, stopping past `MAX_COLLIDER_PAIRS`. Only pairs rapier would make count (collision
  groups, and body kinds whose collisions are active: two kinematic bodies never pair).
  Counting only ones at least its size is what makes it hold for honest scenes: a floor
  under a thousand boxes counts none, each box one, a raft carrying a hundred crates
  none. It also bounds the work: a count visits at most `8 x MAX_COLLIDER_PAIRS`
  overlapping leaves, and one among many smaller colliders gives up, since those are
  crowded themselves and counted from their own side. A collider is counted again only
  once it is new or has drifted more than a quarter of its radius from where it was last
  counted, with its box grown by twice that, so nothing can gather around it between
  counts; a body moving fast is counted every tick. A collider past the cap is removed
  (see below) before rapier's broad phase sees it. The boxes are the poses after
  `SyncIn`, which the step's broad phase uses, so a pile spawned, teleported or flown
  together on the last tick is caught before it is paired. It costs about 0.05 ms a tick
  for the spike's 1,000 bodies, and nothing once every body sleeps.
- **The count after the step** (`PhysicsWorld::crowded`): every contact and sensor pair
  rapier kept is charged to the smaller of its two colliders (both when they are the same
  size), and a collider charged past `MAX_COLLIDER_PAIRS` is removed. It catches what the
  crowd check's boxes miss (rapier pairs within a small skin the check doesn't add), and
  costs almost nothing. The first version did this inside the step, as a rapier pair
  filter hook that refused pairs past the budget, but a collider with hooks turns off
  rapier's contact recycling: every honest scene simulated differently (the spike's hash
  changed) and a third slower, so it was dropped. With it gone the spike's hash is the
  same as before step 8.
- **Removal of broken bodies.** Every place rapier output reaches Bevy or a module is
  checked: `SyncOut` poses and velocities, contact points and normals, and query hits.
  - a body whose pose or velocity comes out of the step not finite, or whose pose is past
    `MAX_POSITION`, is removed (below), and none of it is written to its `Transform` or
    `PhysicsVelocity`, which keep the last good values
  - a contact point that isn't finite or is out of bounds is dropped; the event still
    arrives, without a point
  - a query hit that isn't finite is dropped
  - a `Transform` that isn't finite or is past `MAX_POSITION` never reaches rapier
- **Removing an entity from physics** (`guard::remove_from_physics`): its body and
  collider leave rapier at once, so no query or routing reads them again; its
  `PhysicsBody`, `PhysicsCollider`, `PhysicsVelocity` and force components are removed;
  a collider that was touching something gives a removed stop next step; physics logs a
  warning and triggers `PhysicsRemoved { entity, reason }`, and the sandbox's observer
  logs the owning module. The entity itself stays.
- **The query budget.** A query costs one for every collider whose box its ray or shape
  reaches, hit or not, filtered or not (counted in rapier's filter predicate, which runs
  before every shape test). A stage's queries may reach
  `MAX_PHYSICS_QUERY_COLLIDERS_PER_STAGE` together.
- **The watchdog** (`runtime_sandbox::physics_guard`), after every step: it smooths the
  step time over about ten ticks. Once the average has been over budget for
  `PHYSICS_WATCHDOG_WARN_TICKS` ticks in a row it warns which module owns most of the
  awake bodies and active contact pairs; after `PHYSICS_WATCHDOG_POISON_TICKS` it poisons
  that module and removes its physics, if it owns at least
  `PHYSICS_WATCHDOG_BLAME_PERCENT` of them, and starts counting again. Blame is counted
  from rapier's state, so it's the same every run; only when it trips depends on the
  machine, and the average and the long run of ticks keep a burst from tripping it, so it
  doesn't flap.

Not chosen: a cap on solver iterations (rapier's defaults are already low, and honest
stacks need them), a global contact pair cap (it would let one module's pairs starve
another's; the per-collider cap charges each crowd to itself), and a pair filter hook
(see above).

**What a module learns.** Nothing new: its components are simply gone the next time it
reads them (DIRECT, MIRROR or `handle_get`), and if the collider was touching something
that reported events, the contact stop carries the removed flag. A notice would only say
the same thing later, and the only modules that hit this are ones building piles or
blowing up the solver, which are bugs or attacks. The host log names the module, entity,
handle and reason.

**rapier panics.** Can anything that passes validation make rapier panic? Not in this
step's testing. Degenerate shapes at the size limits, extreme mass ratios (a 1 cm sphere
at the lowest density against a 1 km box at the highest), zero gravity scale, every
locked axis and the force and impulse limits all ran through the `physics_ops` fuzzer
(below) and the tests without a panic. Rapier handles bad numbers itself in places: a
velocity that isn't finite is zeroed and linear speed is capped at 400 m/s. So the
inputs stay validated, and the step isn't wrapped in `catch_unwind`: a Bevy system that
panics brings the app down anyway, `PhysicsWorld` isn't `UnwindSafe`, and rebuilding the
world from the components after an unwind would hide the bug the fuzzer exists to find.
If one turns up, the input that causes it gets validated away.

### Fuzzing

`physics_ops` drives `runtime_physics` directly, no wasm: spawns and despawns; adds,
changes and removes every component; `Transform` writes (teleports, finite or not, in
bounds or not); ticks with tick rate and gravity changes; piles at one point; and every
query against a budget, all through the validated constructors with floats that lean
towards the limits. After every tick it checks the entity and handle maps against
rapier's sets, that nothing rapier holds or physics wrote is non-finite or out of bounds,
that contact lists are within their cap with finite points, and that no collider rapier
kept has far more pairs than the cap. See [fuzz/README](../fuzz/README.md) for runs and
seeds.

## Debug drawing

`--physics-debug` (dev builds only, like `--dev`) draws every collider as a wireframe
with Bevy gizmos (`client_dev::physics_debug`), in its pose, ignoring scale like physics
does: dynamic bodies green, fixed bodies and colliders without a body grey, position
kinematic blue, velocity kinematic violet; sensors dashed and tinted yellow; sleeping
bodies dimmed. F9 turns it off and on. The flag is read through `RuntimeFlags`; without
the `dev` feature it is ignored with a warning, and the module, `runtime_physics` and the
gizmo feature aren't compiled into `client_dev` at all, so neither a release client nor
the server has it.

```
cargo build --profile release-dev -p terobit_client --features dev
target/release-dev/terobit_client --dev --pack-file tests/examples/source_to_tbpk/physics_cubes1 --physics-debug
```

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

### Through the sync with the guards (step 8)

The same `spike_sync`, 2026-12-01, same machine and profile, two quiet runs each:

| build | mean per step | first 600 steps | median | p99 | asleep at the end | state hash |
|-------|---------------|-----------------|--------|-----|-------------------|------------|
| step 8, every guard on | 0.47 ms | 0.89 to 0.93 ms | 0.235 ms | 1.01 ms | 766 of 1,000 | `bba80085…5ec7`, all runs |
| step 8 without the crowd check | 0.42 ms | 0.82 to 0.86 ms | 0.183 ms | 0.94 ms | 766 of 1,000 | `bba80085…5ec7` |

- **The guards don't change the simulation.** Same hash as step 1.
- **The crowd check costs about 0.05 ms a tick** for 1,000 bodies; the rest of the change
  from step 1 (0.36 ms) is step 5's contact collection and the post-step checks.

## Benches

Criterion benches, 2026-12-01, Apple M5, `release-dev`, nothing else running:

```
cargo bench --profile release-dev -p runtime_physics --features test-support --bench physics
cargo bench --profile release-dev -p runtime_sandbox --bench physics_tick
```

`runtime_physics` (`benches/physics.rs`), each a whole tick through `test_support` unless
it says otherwise:

| bench | time |
|-------|------|
| `step`, 1,000 awake spheres resting apart, never sleeping | 0.42 ms |
| `step`, 10,000 of them | 4.46 ms |
| `sync`, `SyncIn` with 1,000 velocities written | 16.4 µs, 16 ns a body |
| `sync`, `SyncOut` after a step moved 1,000 bodies | 22.0 µs, 22 ns a body |
| `query`, raycast down into the settled scene | 103 ns |
| `query`, `raycast_all` along a row | 1.35 µs |
| `query`, shapecast down | 349 ns |
| `query`, overlap of a 6 x 4 x 6 m box | 1.40 µs |
| `contacts`, the tick 1,000 bodies land, not reporting | 2.42 ms |
| `contacts`, the same, every collider reporting (1,000 starts collected) | 2.49 ms |
| `hostile`, the tick a pile of 1,024 appears (all removed before the step) | 0.88 ms |
| `hostile`, a packed block of 1,024 that never sleeps | 5.88 ms |
| `hostile`, a stack of 1,024 | 75 µs |
| `hostile`, 1,024 CCD spheres at 399 m/s | 0.69 ms |
| `hostile`, a stage of `raycast_all` through 3,072 colliders, until the budget runs out | 0.96 ms |

`runtime_sandbox` (`benches/physics_tick.rs`), each a whole `FixedUpdate` with the
sandbox and physics in the core plugins' order:

| bench | time |
|-------|------|
| 1,000 awake host bodies, no module | 0.47 ms |
| one module that owns 1,000 awake bodies, mirrors `Write<Velocity>, Read<Transform>` and rewrites every velocity each tick | 0.49 ms |
| routing one tick of 1,000 contact starts to the module's queue | 30.8 µs |

So collecting a contact costs about 70 ns and routing one about 31 ns, and a module
mirroring and driving 1,000 bodies adds about 20 to 60 µs to a tick.

