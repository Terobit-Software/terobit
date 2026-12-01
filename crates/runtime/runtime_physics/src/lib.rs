//! physics: rapier3d stepped at a fixed rate in `FixedUpdate`, kept in sync
//! with Bevy entities. see docs/PHYSICS.md.
//!
//! host code makes bodies with [`PhysicsBody`], [`PhysicsCollider`],
//! [`PhysicsVelocity`], [`PhysicsExternalForce`] and
//! [`PhysicsExternalImpulse`]; modules get the same components through the
//! sandbox's ABI decode

use std::time::Duration;

use bevy_app::{App, First, FixedUpdate, Plugin, PostUpdate};
use bevy_ecs::prelude::{
    IntoScheduleConfigs, On, Res, ResMut, Resource, SystemSet, resource_changed,
};
use bevy_time::{Fixed, Time, TimeSystems, Virtual};
use bevy_transform::TransformSystems;
use runtime_assets::PackReadEvent;
use runtime_assets::pack::PhysicsV1;
use runtime_assets::registry::PackRegistry;
use runtime_consts::physics::{MAX_PHYSICS_TICKS_PER_FRAME, MAX_TICK_RATE, MIN_TICK_RATE};
use tracing::info;

mod components;
mod contacts;
mod crowd;
mod guard;
mod interpolate;
mod query;
mod sync;
mod world;

#[cfg(test)]
mod tests;

#[cfg(any(test, feature = "test-support"))]
#[allow(
    clippy::panic,
    reason = "test assertion helpers: panicking is how they report a failure"
)]
pub mod test_support;

#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
#[allow(
    clippy::indexing_slicing,
    reason = "fuzz harness: a panic is how a found bug is reported"
)]
pub mod fuzz;

pub use components::{
    BodyKind, ColliderShape, CollisionGroups, LockedAxes, PhysicsBody, PhysicsCollider,
    PhysicsExternalForce, PhysicsExternalImpulse, PhysicsValueError, PhysicsVelocity,
};
pub use contacts::{ContactEvent, ContactKind, ContactPoint};
pub use guard::{PhysicsRemoved, RemovalReason};
pub use query::{
    OverlapRequest, QueryBudget, QueryBudgetExhausted, QueryFilterSpec, QueryHit,
    QueryRequestError, QueryShape, RayRequest, ShapeCastRequest,
};
pub use world::PhysicsWorld;

/// adds physics. needs `TimePlugin`; reads the realm's settings from the
/// `PackRegistry` when `RuntimePackReaderPlugin` is added, and uses the
/// defaults when it isn't or no pack is loaded
#[derive(Debug, Clone, Copy, Default)]
pub struct PhysicsPlugin {
    /// draw bodies between their last two tick poses, in `PostUpdate`. the
    /// client turns it on; the server leaves it off, it only needs the ticked
    /// state
    pub interpolate: bool,
}

/// the loaded realm's physics settings, from its manifest's `[physics]`
/// table. the defaults until a pack is read, and replaced whenever one is
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct PhysicsSettings {
    /// physics ticks per second
    pub tick_rate: u32,
    /// gravity in m/s², `[x, y, z]`
    pub gravity: [f32; 3],
}

impl Default for PhysicsSettings {
    fn default() -> Self {
        PhysicsV1::default().into()
    }
}

impl From<PhysicsV1> for PhysicsSettings {
    fn from(PhysicsV1 { tick_rate, gravity }: PhysicsV1) -> Self {
        Self { tick_rate, gravity }
    }
}

impl PhysicsSettings {
    /// the length of one physics tick. the rate is clamped into the allowed
    /// range first: manifests are checked when read, but the resource can be
    /// changed by anything, and a zero rate must not reach `Time<Fixed>`
    #[must_use]
    pub fn timestep(&self) -> Duration {
        Duration::from_secs(1) / self.tick_rate.clamp(MIN_TICK_RATE, MAX_TICK_RATE)
    }

    /// the most virtual time one frame may advance:
    /// `MAX_PHYSICS_TICKS_PER_FRAME` ticks. after a stall the rest is dropped,
    /// so at most that many ticks run and the game slows down instead of
    /// spiralling
    #[must_use]
    pub fn max_frame_delta(&self) -> Duration {
        self.timestep() * MAX_PHYSICS_TICKS_PER_FRAME
    }
}

/// the systems physics runs in `FixedUpdate`, in this order
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum PhysicsSystems {
    /// settings, new and changed bodies and colliders, then `Transform`
    /// writes, into rapier
    SyncIn,
    /// one rapier step of exactly one tick
    Step,
    /// body poses back into `Transform`s and velocities into
    /// `PhysicsVelocity`, then impulses reset to zero
    SyncOut,
}

impl Plugin for PhysicsPlugin {
    fn build(&self, app: &mut App) {
        let settings = app
            .world()
            .get_resource::<PackRegistry>()
            .map_or_default(|registry| PhysicsSettings::from(registry.physics()));
        app.insert_resource(settings);
        app.insert_resource(Time::<Fixed>::from_duration(settings.timestep()));
        // `TimePlugin` only adds `Time<Virtual>` if it isn't there, so this
        // keeps the cap whichever plugin is added first
        match app.world_mut().get_resource_mut::<Time<Virtual>>() {
            Some(mut virt) => virt.set_max_delta(settings.max_frame_delta()),
            None => {
                app.insert_resource(Time::<Virtual>::from_max_delta(settings.max_frame_delta()));
            }
        }
        app.init_resource::<world::PhysicsWorld>();
        app.add_observer(on_pack_read);
        app.add_observer(sync::on_body_removed);
        app.add_observer(sync::on_collider_removed);
        app.add_observer(sync::on_force_removed);
        // in `First` before the clocks advance, so a new rate and cap apply
        // to this frame's fixed ticks
        app.add_systems(
            First,
            sync_clocks
                .run_if(resource_changed::<PhysicsSettings>)
                .before(TimeSystems),
        );
        app.configure_sets(
            FixedUpdate,
            (
                PhysicsSystems::SyncIn,
                PhysicsSystems::Step,
                PhysicsSystems::SyncOut,
            )
                .chain(),
        );
        app.add_systems(
            FixedUpdate,
            (
                (
                    sync::apply_settings,
                    sync::sync_bodies,
                    sync::sync_colliders,
                    sync::sync_transforms,
                    sync::sync_velocities,
                    sync::sync_forces,
                    sync::sync_impulses,
                )
                    .chain()
                    .in_set(PhysicsSystems::SyncIn),
                sync::step.in_set(PhysicsSystems::Step),
                (sync::sync_out, sync::reset_impulses)
                    .chain()
                    .in_set(PhysicsSystems::SyncOut),
            ),
        );
        if self.interpolate {
            app.add_systems(
                PostUpdate,
                interpolate::interpolate.before(TransformSystems::Propagate),
            );
        }
    }
}

/// a pack was read: take its realm's settings
fn on_pack_read(
    _event: On<PackReadEvent>,
    registry: Option<Res<PackRegistry>>,
    mut settings: ResMut<PhysicsSettings>,
) {
    let loaded = registry.map_or_default(|registry| PhysicsSettings::from(registry.physics()));
    if *settings != loaded {
        info!(
            "Physics settings from the pack: {} Hz, gravity {:?}",
            loaded.tick_rate, loaded.gravity
        );
        *settings = loaded;
    }
}

/// points `Time<Fixed>` at the settings' tick rate, and caps how far
/// `Time<Virtual>` may advance in one frame to `MAX_PHYSICS_TICKS_PER_FRAME`
/// of those ticks
#[allow(
    clippy::needless_pass_by_value,
    reason = "bevy system params are taken by value"
)]
fn sync_clocks(
    settings: Res<PhysicsSettings>,
    mut fixed: ResMut<Time<Fixed>>,
    mut virt: ResMut<Time<Virtual>>,
) {
    let timestep = settings.timestep();
    if fixed.timestep() != timestep {
        fixed.set_timestep(timestep);
    }
    // never zero: the timestep is at least 1 / MAX_TICK_RATE
    let max_delta = settings.max_frame_delta();
    if virt.max_delta() != max_delta {
        virt.set_max_delta(max_delta);
    }
}
