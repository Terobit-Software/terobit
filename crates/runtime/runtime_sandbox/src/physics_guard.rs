//! what the sandbox adds to physics' own guards against a hostile module.
//! see docs/PHYSICS.md, "Hostile load".
//!
//! - when physics removes an entity's body and collider (crowded, not finite
//!   or out of bounds), [`on_physics_removed`] names the module that owns
//!   it. the module isn't told any other way: the components are simply gone
//!   the next time it reads them, and a collider that was touching something
//!   gives it a contact stop with the removed flag
//! - [`watch`] runs after every step. it smooths the step time, and once
//!   the smoothed time has been over `PHYSICS_TICK_BUDGET_MICROS` for
//!   `PHYSICS_WATCHDOG_WARN_TICKS` ticks in a row it warns which module owns
//!   most of the awake bodies and contact pairs; after
//!   `PHYSICS_WATCHDOG_POISON_TICKS` it poisons that module and removes its
//!   physics, if it owns at least `PHYSICS_WATCHDOG_BLAME_PERCENT` of them.
//!
//! the step time is wall clock, so whether and when the watchdog trips
//! depends on the machine. who it blames doesn't: that is counted from
//! rapier's state, the same on every run. smoothing and the long run of
//! ticks keep a burst (a pile settling, a frame the OS took) from tripping
//! it, and the count starts over after it acts

use std::collections::BTreeMap;
use std::time::Duration;

use bevy::ecs::{
    entity::Entity,
    observer::On,
    query::{Or, With},
    resource::Resource,
    system::{Query, Res},
    world::{Mut, World},
};
use runtime_consts::{
    physics::PHYSICS_TICK_BUDGET_MICROS,
    sandbox::{
        PHYSICS_WATCHDOG_BLAME_PERCENT, PHYSICS_WATCHDOG_POISON_TICKS, PHYSICS_WATCHDOG_WARN_TICKS,
    },
};
use runtime_physics::{
    PhysicsBody, PhysicsCollider, PhysicsExternalForce, PhysicsExternalImpulse, PhysicsRemoved,
    PhysicsVelocity, PhysicsWorld,
};
use tracing::{error, warn};

use crate::{
    RuntimeSandboxResource,
    owned::{ModuleId, ModuleOwned},
};

/// the name of the module with `id`, or a placeholder
fn module_name(sandbox: Option<&RuntimeSandboxResource>, id: ModuleId) -> String {
    sandbox
        .and_then(|sandbox| {
            sandbox
                .instances
                .iter()
                .find(|module| module.store.data().id() == id)
        })
        .map_or_else(
            || format!("#{}", id.0),
            |module| format!("`{}`", module.name),
        )
}

/// names the module whose entity physics removed
#[allow(
    clippy::needless_pass_by_value,
    reason = "bevy system params are taken by value"
)]
pub fn on_physics_removed(
    event: On<PhysicsRemoved>,
    owned: Query<&ModuleOwned>,
    sandbox: Option<Res<RuntimeSandboxResource>>,
) {
    let PhysicsRemoved { entity, reason } = *event;
    if let Ok(owned) = owned.get(entity) {
        warn!(
            "Physics removed the body and collider of entity {entity} (handle {{ slot: {}, generation: {} }}) of module {}: {reason}",
            owned.handle.slot,
            owned.handle.generation,
            module_name(sandbox.as_deref(), owned.module)
        );
    }
}

/// the watchdog's state and settings
#[derive(Resource, Debug, Clone)]
pub struct PhysicsWatchdog {
    /// how long a tick's step may take on average
    pub budget: Duration,
    /// ticks in a row the smoothed step time was over budget
    over: u32,
    /// the step time, smoothed over about ten ticks
    smoothed: Duration,
    /// the last step count seen, so each step is watched once
    last_step: u64,
    /// modules poisoned by the watchdog, for tests and logs
    pub poisoned: Vec<ModuleId>,
}

impl Default for PhysicsWatchdog {
    fn default() -> Self {
        Self {
            budget: Duration::from_micros(u64::from(PHYSICS_TICK_BUDGET_MICROS)),
            over: 0,
            smoothed: Duration::ZERO,
            last_step: 0,
            poisoned: Vec::new(),
        }
    }
}

/// each module's share of the awake bodies and active contact pairs, the
/// most first (ties by id), and the total. a pair between two modules
/// counts for each. deterministic: counted from rapier's state
fn blame(world: &World, physics: &PhysicsWorld) -> (Vec<(ModuleId, u64)>, u64) {
    let rapier = physics.rapier();
    let owner = |user_data: u128| {
        let entity = PhysicsWorld::entity_of(user_data)?;
        world.get::<ModuleOwned>(entity).map(|owned| owned.module)
    };
    let mut costs: BTreeMap<u32, u64> = BTreeMap::new();
    let mut total = 0u64;
    for (_, body) in rapier.bodies.iter() {
        if body.is_sleeping() || body.is_fixed() {
            continue;
        }
        total += 1;
        if let Some(module) = owner(body.user_data) {
            *costs.entry(module.0).or_default() += 1;
        }
    }
    for pair in rapier.narrow_phase.contact_pairs() {
        if !pair.has_any_active_contact() {
            continue;
        }
        total += 1;
        let mut owners = [pair.collider1, pair.collider2].map(|handle| {
            rapier
                .colliders
                .get(handle)
                .and_then(|c| owner(c.user_data))
        });
        if owners[0] == owners[1] {
            owners[1] = None;
        }
        for module in owners.into_iter().flatten() {
            *costs.entry(module.0).or_default() += 1;
        }
    }
    let mut costs: Vec<_> = costs
        .into_iter()
        .map(|(id, cost)| (ModuleId(id), cost))
        .collect();
    costs.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.0.cmp(&b.0.0)));
    (costs, total)
}

/// takes every physics component off `module`'s entities. the removal
/// observers take them out of rapier
fn strip_physics(world: &mut World, module: ModuleId) {
    let Some(mut query) = world.try_query_filtered::<(Entity, &ModuleOwned), Or<(
        With<PhysicsBody>,
        With<PhysicsCollider>,
    )>>() else {
        return;
    };
    let entities: Vec<Entity> = query
        .iter(world)
        .filter(|(_, owned)| owned.module == module)
        .map(|(entity, _)| entity)
        .collect();
    for entity in entities {
        if let Ok(mut entity) = world.get_entity_mut(entity) {
            entity.remove::<(
                PhysicsBody,
                PhysicsCollider,
                PhysicsVelocity,
                PhysicsExternalForce,
                PhysicsExternalImpulse,
            )>();
        }
    }
}

/// watches the step just run: see the module docs
pub fn watch(world: &mut World) {
    let Some(physics) = world.get_resource::<PhysicsWorld>() else {
        return;
    };
    let (steps, took) = (physics.steps(), physics.last_step_duration());
    let mut watchdog = world.get_resource_or_insert_with(PhysicsWatchdog::default);
    if steps == watchdog.last_step {
        return;
    }
    watchdog.last_step = steps;
    // an exponential average over about ten ticks
    watchdog.smoothed = (watchdog.smoothed * 9 + took) / 10;
    if watchdog.smoothed <= watchdog.budget {
        watchdog.over = 0;
        return;
    }
    watchdog.over = watchdog.over.saturating_add(1);
    let over = watchdog.over;
    let (smoothed, budget) = (watchdog.smoothed, watchdog.budget);
    if over != PHYSICS_WATCHDOG_WARN_TICKS && over < PHYSICS_WATCHDOG_POISON_TICKS {
        return;
    }

    world.resource_scope(|world, physics: Mut<PhysicsWorld>| {
        let (costs, total) = blame(world, &physics);
        let sandbox = world.get_resource::<RuntimeSandboxResource>();
        let top = costs.first().copied();
        let share = |cost: u64| cost.saturating_mul(100) / total.max(1);
        let describe = |module: ModuleId, cost: u64| {
            format!(
                "module {} owns {cost} of the {total} awake bodies and contact pairs ({}%)",
                module_name(sandbox, module),
                share(cost)
            )
        };
        if over == PHYSICS_WATCHDOG_WARN_TICKS {
            if let Some((module, cost)) = top { warn!(
                "Physics steps have taken {smoothed:?} on average for {over} ticks, over the {budget:?} budget: {}",
                describe(module, cost)
            ); } else { warn!(
                "Physics steps have taken {smoothed:?} on average for {over} ticks, over the {budget:?} budget, and no module owns the bodies"
            ); }
            return;
        }
        // past the poison threshold: the top module, if it dominates
        let blamed = top.filter(|(_, cost)| share(*cost) >= u64::from(PHYSICS_WATCHDOG_BLAME_PERCENT));
        let Some((module, cost)) = blamed else {
            if over == PHYSICS_WATCHDOG_POISON_TICKS {
                warn!(
                    "Physics steps have taken {smoothed:?} on average for {over} ticks, over the {budget:?} budget, but no module owns {PHYSICS_WATCHDOG_BLAME_PERCENT}% of the load"
                );
            }
            return;
        };
        error!(
            "Physics steps have taken {smoothed:?} on average for {over} ticks, over the {budget:?} budget: {}. Poisoning it and removing its physics",
            describe(module, cost)
        );
        if let Some(mut sandbox) = world.get_resource_mut::<RuntimeSandboxResource>()
            && let Some(instance) = sandbox
                .instances
                .iter_mut()
                .find(|instance| instance.store.data().id() == module)
        {
            instance.poison("its physics kept every step over budget");
        }
        strip_physics(world, module);
        if let Some(mut watchdog) = world.get_resource_mut::<PhysicsWatchdog>() {
            watchdog.over = 0;
            watchdog.smoothed = Duration::ZERO;
            watchdog.poisoned.push(module);
        }
    });
}
