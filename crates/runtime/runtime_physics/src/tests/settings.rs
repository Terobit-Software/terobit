//! the realm's settings and the fixed clock: only the time, pack reader and
//! physics plugins

use std::path::PathBuf;
use std::time::Duration;

use bevy_app::{App, FixedUpdate};
use bevy_ecs::prelude::{ResMut, Resource};
use bevy_time::{Fixed, Time, TimePlugin, TimeUpdateStrategy, Virtual};
use runtime_assets::pack::Target;
use runtime_assets::{LoadPackFileEvent, RuntimePackConfig, RuntimePackReaderPlugin};
use runtime_consts::physics::{DEFAULT_GRAVITY, DEFAULT_TICK_RATE, MAX_TICK_RATE, MIN_TICK_RATE};

use crate::{PhysicsPlugin, PhysicsSettings};

/// a dev directory, removed when dropped
struct Dev(PathBuf);

impl Drop for Dev {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// a dev directory with one asset and `physics` appended to its manifest
fn dev(name: &str, physics: &str) -> Dev {
    let dir =
        Dev(std::env::temp_dir().join(format!("terobit_physics_{}_{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    std::fs::write(dir.0.join("a.txt"), b"a").unwrap();
    std::fs::write(
        dir.0.join("manifest.toml"),
        format!(
            "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"free\"\n\
             [assets]\n\"self:a\" = \"a.txt\"\n{physics}"
        ),
    )
    .unwrap();
    dir
}

/// time and physics, plus the pack reader reading dev directories
fn app_with_reader() -> App {
    let mut app = App::new();
    app.add_plugins((
        TimePlugin,
        RuntimePackReaderPlugin,
        PhysicsPlugin::default(),
    ));
    app.world_mut()
        .resource_mut::<RuntimePackConfig>()
        .set_allow_dir_read(true);
    app
}

fn load(app: &mut App, dir: &Dev) {
    app.world_mut().trigger(LoadPackFileEvent {
        path: dir.0.clone().into(),
        target: Target::Client,
    });
    app.world_mut().flush();
}

fn settings(app: &App) -> PhysicsSettings {
    *app.world().resource::<PhysicsSettings>()
}

fn timestep(app: &App) -> Duration {
    app.world().resource::<Time<Fixed>>().timestep()
}

fn hz(rate: u32) -> Duration {
    Duration::from_secs(1) / rate
}

#[test]
fn without_a_pack_the_defaults_apply() {
    let mut app = App::new();
    app.add_plugins((TimePlugin, PhysicsPlugin::default()));
    app.update();
    assert_eq!(
        settings(&app),
        PhysicsSettings {
            tick_rate: DEFAULT_TICK_RATE,
            gravity: DEFAULT_GRAVITY
        }
    );
    assert_eq!(timestep(&app), hz(DEFAULT_TICK_RATE));
}

#[test]
fn the_plugin_order_with_time_doesnt_matter() {
    let mut app = App::new();
    app.add_plugins((PhysicsPlugin::default(), TimePlugin));
    app.update();
    assert_eq!(timestep(&app), hz(DEFAULT_TICK_RATE));
}

#[test]
fn a_reader_with_nothing_loaded_gives_the_defaults() {
    let mut app = app_with_reader();
    app.update();
    assert_eq!(settings(&app), PhysicsSettings::default());
    assert_eq!(timestep(&app), hz(DEFAULT_TICK_RATE));
}

#[test]
fn a_loaded_pack_sets_the_settings_and_the_fixed_rate() {
    let dir = dev(
        "loaded",
        "[physics]\ntick_rate = 30\ngravity = [0, -1.62, 0]\n",
    );
    let mut app = app_with_reader();
    load(&mut app, &dir);
    app.update();
    assert_eq!(
        settings(&app),
        PhysicsSettings {
            tick_rate: 30,
            gravity: [0.0, -1.62, 0.0]
        }
    );
    assert_eq!(timestep(&app), hz(30));
}

#[test]
fn the_next_pack_replaces_the_settings_and_one_without_physics_resets_them() {
    let fast = dev("replace_fast", "[physics]\ntick_rate = 120\n");
    let plain = dev("replace_plain", "");
    let mut app = app_with_reader();
    load(&mut app, &fast);
    app.update();
    assert_eq!(timestep(&app), hz(120));
    load(&mut app, &plain);
    app.update();
    assert_eq!(settings(&app), PhysicsSettings::default());
    assert_eq!(timestep(&app), hz(DEFAULT_TICK_RATE));
}

#[test]
fn a_pack_with_bad_physics_never_changes_the_settings() {
    let good = dev("bad_after_good", "[physics]\ntick_rate = 20\n");
    let bad = dev("bad", "[physics]\ntick_rate = 1000\n");
    let mut app = app_with_reader();
    load(&mut app, &good);
    app.update();
    // the bad pack fails to load, so the last good one's settings stay
    load(&mut app, &bad);
    app.update();
    assert_eq!(settings(&app).tick_rate, 20);
    assert_eq!(timestep(&app), hz(20));
}

#[test]
fn a_pack_loaded_before_the_plugin_is_picked_up_at_build() {
    let dir = dev("before_build", "[physics]\ntick_rate = 15\n");
    let mut app = App::new();
    app.add_plugins((TimePlugin, RuntimePackReaderPlugin));
    app.world_mut()
        .resource_mut::<RuntimePackConfig>()
        .set_allow_dir_read(true);
    load(&mut app, &dir);
    app.add_plugins(PhysicsPlugin::default());
    app.update();
    assert_eq!(settings(&app).tick_rate, 15);
    assert_eq!(timestep(&app), hz(15));
}

#[test]
fn changing_the_resource_retimes_the_fixed_clock() {
    let mut app = App::new();
    app.add_plugins((TimePlugin, PhysicsPlugin::default()));
    app.update();
    app.world_mut().resource_mut::<PhysicsSettings>().tick_rate = 120;
    app.update();
    assert_eq!(timestep(&app), hz(120));
}

#[test]
fn an_out_of_range_rate_in_the_resource_is_clamped_not_a_panic() {
    let mut app = App::new();
    app.add_plugins((TimePlugin, PhysicsPlugin::default()));
    for (rate, expected) in [
        (0, MIN_TICK_RATE),
        (1, MIN_TICK_RATE),
        (MAX_TICK_RATE + 1, MAX_TICK_RATE),
        (u32::MAX, MAX_TICK_RATE),
    ] {
        app.world_mut().resource_mut::<PhysicsSettings>().tick_rate = rate;
        app.update();
        assert_eq!(timestep(&app), hz(expected), "{rate}");
    }
}

#[derive(Resource, Default)]
struct Ticks(u32);

fn count(mut ticks: ResMut<Ticks>) {
    ticks.0 += 1;
}

/// how many `FixedUpdate` runs one simulated second gives at `tick_rate`,
/// fed in 10 ms frames: under the tick cap even at the fastest rate
fn ticks_in_one_second(tick_rate: u32) -> u32 {
    let mut app = App::new();
    app.add_plugins((TimePlugin, PhysicsPlugin::default()));
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        10,
    )));
    app.init_resource::<Ticks>();
    app.add_systems(FixedUpdate, count);
    app.world_mut().resource_mut::<PhysicsSettings>().tick_rate = tick_rate;
    // the first update only starts the clock
    app.update();
    app.world_mut().resource_mut::<Ticks>().0 = 0;
    let start = app.world().resource::<Time<Virtual>>().elapsed();
    while app
        .world()
        .resource::<Time<Virtual>>()
        .elapsed()
        .checked_sub(start)
        .unwrap()
        < Duration::from_secs(1)
    {
        app.update();
    }
    app.world().resource::<Ticks>().0
}

#[test]
fn fixed_update_runs_at_the_tick_rate() {
    for rate in [MIN_TICK_RATE, 30, DEFAULT_TICK_RATE, 120, MAX_TICK_RATE] {
        assert_eq!(ticks_in_one_second(rate), rate, "{rate} Hz");
    }
}
