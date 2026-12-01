//! headless: a bare `App` with `TimePlugin` and `PhysicsPlugin`, no window or
//! renderer. ticks are run directly, or with a manual clock

mod components;
mod contacts;
mod motion;
mod query;
mod settings;
mod sim;
