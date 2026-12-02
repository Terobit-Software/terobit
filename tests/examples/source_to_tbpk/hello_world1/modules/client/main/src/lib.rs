//! Spawns a row of entities on start, then logs the frame rate after every
//! render.

#![allow(
    clippy::cast_precision_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]
use std::cell::RefCell;

use terobit_v1::{
    ecs::{Entity, EntityBuilder},
    prelude::*,
};

const STARTING_ENTITIES: usize = 5;

thread_local! {
    static SPAWNED: RefCell<Vec<Entity>> = const { RefCell::new(Vec::new()) };
}

#[main]
fn main() {
    log("yuh");

    for i in 0..STARTING_ENTITIES {
        let transform = Transform::IDENTITY.translation([i as f32 * 2.0, 0.0, 0.0]);
        match EntityBuilder::new().with(transform).spawn() {
            Ok(entity) => SPAWNED.with_borrow_mut(|spawned| spawned.push(entity)),
            Err(e) => log(&format!("spawn failed: {e}")),
        }
    }

    SPAWNED.with_borrow(|spawned| log(&format!("spawned {spawned:?}")));
}

fn print_fps() {
    log(&format!("fps: {:#?}", 1.0 / FrameInfo::get().delta_secs()));
}

#[update::post_render]
fn spawn() {
    // add query code

    print_fps();
}
