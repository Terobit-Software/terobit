//! doc

use terobit_sdk::prelude::*;

#[derive(Component)]
struct TestComponent {
    pub value: bool,
}

#[system]
/// test
fn example(query: Query<(&Transform, &mut TestComponent)>, quer1: Query<&TestComponent>) {
    for (transform, test) in query {}
}
