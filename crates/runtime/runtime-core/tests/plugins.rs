//! Checks that `RuntimeCorePlugins` is enough to run a headless app.

#[cfg(test)]
mod tests {
    use bevy::{
        app::{App, PluginGroup, ScheduleRunnerPlugin},
        diagnostic::{DiagnosticsStore, FrameCount},
        prelude::{ChildOf, GlobalTransform, Time, Transform},
    };
    use runtime_core::plugins::RuntimeCorePlugins;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins(RuntimeCorePlugins);
        app.finish();
        app.cleanup();
        app
    }

    #[test]
    fn has_no_runner() {
        assert!(!RuntimeCorePlugins
            .build()
            .contains::<ScheduleRunnerPlugin>());
    }

    #[test]
    fn frames_are_counted() {
        let mut app = app();
        let before = app.world().resource::<FrameCount>().0;
        app.update();
        app.update();
        assert_eq!(app.world().resource::<FrameCount>().0, before + 2);
    }

    #[test]
    fn time_moves_forward() {
        let mut app = app();
        app.update();
        std::thread::sleep(std::time::Duration::from_millis(5));
        app.update();
        assert!(!app.world().resource::<Time>().elapsed().is_zero());
    }

    #[test]
    fn child_transforms_follow_their_parent() {
        let mut app = app();
        let parent = app
            .world_mut()
            .spawn(Transform::from_xyz(1.0, 2.0, 3.0))
            .id();
        let child = app
            .world_mut()
            .spawn((Transform::from_xyz(10.0, 0.0, 0.0), ChildOf(parent)))
            .id();
        app.update();
        let global = app.world().get::<GlobalTransform>(child).unwrap();
        assert_eq!(global.translation().to_array(), [11.0, 2.0, 3.0]);
    }

    #[test]
    fn diagnostics_are_available() {
        assert!(app().world().contains_resource::<DiagnosticsStore>());
    }
}
