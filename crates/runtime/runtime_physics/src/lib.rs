//! physics: rapier3d stepped at a fixed rate in `FixedUpdate`, kept in sync
//! with Bevy entities. see docs/PHYSICS.md.
//!
//! groundwork only for now: the realm's settings and the fixed clock. no
//! module can make a body yet

use std::time::Duration;

use bevy_app::{App, First, FixedUpdate, Plugin};
use bevy_ecs::prelude::{
    IntoScheduleConfigs, On, Res, ResMut, Resource, SystemSet, resource_changed,
};
use bevy_time::{Fixed, Time};
use runtime_assets::PackReadEvent;
use runtime_assets::pack::PhysicsV1;
use runtime_assets::registry::PackRegistry;
use runtime_consts::physics::{MAX_TICK_RATE, MIN_TICK_RATE};
use tracing::info;

#[cfg(test)]
mod tests;

/// adds physics. needs `TimePlugin`; reads the realm's settings from the
/// `PackRegistry` when `RuntimePackReaderPlugin` is added, and uses the
/// defaults when it isn't or no pack is loaded
pub struct PhysicsPlugin;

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
    pub fn timestep(&self) -> Duration {
        Duration::from_secs(1) / self.tick_rate.clamp(MIN_TICK_RATE, MAX_TICK_RATE)
    }
}

/// the systems physics runs in `FixedUpdate`
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum PhysicsSystems {
    /// one rapier step
    Step,
}

impl Plugin for PhysicsPlugin {
    fn build(&self, app: &mut App) {
        let settings = app
            .world()
            .get_resource::<PackRegistry>()
            .map(|registry| PhysicsSettings::from(registry.physics()))
            .unwrap_or_default();
        app.insert_resource(settings);
        app.insert_resource(Time::<Fixed>::from_duration(settings.timestep()));
        app.add_observer(on_pack_read);
        // in `First`, so a new rate applies before this frame's fixed ticks
        app.add_systems(
            First,
            sync_fixed_timestep.run_if(resource_changed::<PhysicsSettings>),
        );
        app.add_systems(FixedUpdate, step.in_set(PhysicsSystems::Step));
    }
}

/// a pack was read: take its realm's settings
fn on_pack_read(
    _event: On<PackReadEvent>,
    registry: Option<Res<PackRegistry>>,
    mut settings: ResMut<PhysicsSettings>,
) {
    let loaded = registry
        .map(|registry| PhysicsSettings::from(registry.physics()))
        .unwrap_or_default();
    if *settings != loaded {
        info!(
            "Physics settings from the pack: {} Hz, gravity {:?}",
            loaded.tick_rate, loaded.gravity
        );
        *settings = loaded;
    }
}

/// points `Time<Fixed>` at the settings' tick rate
fn sync_fixed_timestep(settings: Res<PhysicsSettings>, mut time: ResMut<Time<Fixed>>) {
    let timestep = settings.timestep();
    if time.timestep() != timestep {
        time.set_timestep(timestep);
    }
}

/// one physics tick. empty until bodies exist
fn step() {}
