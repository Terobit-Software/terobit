//! the crowd check before every step: no collider reaches rapier's broad
//! phase overlapping more than `MAX_COLLIDER_PAIRS` colliders its size or
//! larger. see docs/PHYSICS.md, "Hostile load".
//!
//! rapier's contact graph finds an edge by walking a collider's edges, so a
//! collider with d pairs costs d² to pair and to remove, and a pile of n
//! overlapping bodies makes n² pairs at once: 1,024 in one place took 4 s
//! and 2.4 GB in one step. [`PairBudget`](crate::guard::PairBudget) caps
//! the contacts rapier computes, but only after the broad phase has made
//! the pairs, so the crowd has to be found first.
//!
//! every collider is put in one bounding volume tree for its size level (a
//! factor of 4 in bounding radius apart), awake ones rebuilt each tick and
//! fixed ones only when one changes. each awake collider then counts the
//! colliders at least its size whose bounding box overlaps its own, in its
//! level and the ones above, stopping once it passes the cap. counting only
//! ones at least its size is what [`PairBudget`] charges, so a floor under a
//! thousand boxes counts none and each box one; and it bounds the work: a
//! query visits at most `VISIT_CAP` overlapping leaves.
//!
//! only pairs rapier would make are counted: collision groups that let the
//! two touch, and body kinds whose collisions are active. the bounding boxes
//! are the ones the step's broad phase sees, at the pose each body has
//! after `SyncIn`, so a pile spawned, teleported or flown together in the
//! last step is found before rapier pairs it

use rapier3d::parry::bounding_volume::{Aabb, BoundingVolume};
use rapier3d::parry::partitioning::{Bvh, BvhBuildStrategy};
use rapier3d::prelude::{
    ActiveCollisionTypes, ColliderHandle, ColliderSet, InteractionGroups, RigidBodySet,
    RigidBodyType,
};
use runtime_consts::physics::MAX_COLLIDER_PAIRS;

use crate::world::PhysicsWorld;

/// size levels, by bounding radius: level 0 under 4 cm, each next one 4
/// times larger. the largest allowed shape (a 1 km cube, radius 1.7 km)
/// is level 8
const LEVELS: usize = 10;

/// the smallest radius level 0 covers up to, in meters
const LEVEL_0: f32 = 0.04;

/// overlapping leaves one count may visit, at least its size or not. a
/// query among many smaller colliders gives up here; those smaller ones are
/// crowded themselves and counted from their own side
const VISIT_CAP: u32 = 8 * MAX_COLLIDER_PAIRS;

/// a collider's size level
fn level(radius: f32) -> usize {
    let mut level = 0;
    let mut bound = LEVEL_0;
    while radius > bound && level + 1 < LEVELS {
        bound *= 4.0;
        level += 1;
    }
    level
}

/// what a leaf stands for
#[derive(Debug, Clone, Copy)]
struct Leaf {
    handle: ColliderHandle,
    radius: f32,
    groups: InteractionGroups,
    /// the kind of the collider's body, fixed when it has none
    body: RigidBodyType,
    /// the body kinds it makes pairs with
    active: ActiveCollisionTypes,
}

/// one tree for each size level
#[derive(Default)]
struct Levels {
    trees: Vec<(Bvh, Vec<Leaf>)>,
}

impl Levels {
    fn build(mut leaves: [Vec<(Aabb, Leaf)>; LEVELS]) -> Self {
        let trees = leaves
            .iter_mut()
            .map(|level| {
                let aabbs: Vec<Aabb> = level.iter().map(|(aabb, _)| *aabb).collect();
                let leaves = level.drain(..).map(|(_, leaf)| leaf).collect();
                (Bvh::from_leaves(BvhBuildStrategy::Binned, &aabbs), leaves)
            })
            .collect();
        Self { trees }
    }
}

/// the fixed colliders' trees, kept between ticks
#[derive(Default)]
pub(crate) struct CrowdIndex {
    fixed: Levels,
    /// a fixed collider (one with no body or a fixed body) was added,
    /// changed, moved or removed since the trees were built
    pub dirty: bool,
}

/// one collider ready to be counted
struct Entry {
    aabb: Aabb,
    leaf: Leaf,
}

/// the collider's body kind and its bounding box at the pose the step will
/// see, grown by `margin`. None for a disabled collider or one whose body
/// is gone
fn entry(
    bodies: &RigidBodySet,
    colliders: &ColliderSet,
    handle: ColliderHandle,
    margin: f32,
) -> Option<Entry> {
    let collider = colliders.get(handle)?;
    if !collider.is_enabled() {
        return None;
    }
    let (body, pose) = match collider.parent() {
        Some(parent) => {
            let rb = bodies.get(parent)?;
            let local = collider.position_wrt_parent().copied().unwrap_or_default();
            (rb.body_type(), *rb.position() * local)
        }
        None => (RigidBodyType::Fixed, *collider.position()),
    };
    let aabb = collider.shape().compute_aabb(&pose).loosened(margin);
    Some(Entry {
        aabb,
        leaf: Leaf {
            handle,
            radius: collider.shape().compute_local_bounding_sphere().radius,
            groups: collider.collision_groups(),
            body,
            active: collider.active_collision_types(),
        },
    })
}

/// whether rapier would make a pair of these two
fn pairs(a: &Leaf, b: &Leaf) -> bool {
    let active = a.active.test(a.body, b.body) || b.active.test(a.body, b.body);
    active && a.groups.test(b.groups)
}

/// how many colliders at least `me`'s size overlap it in `levels`' trees,
/// from its own level up, stopping past the cap or at the visit cap
fn count(me: &Entry, trees: [&Levels; 2], visited: &mut u32, counted: &mut u32) {
    let from = level(me.leaf.radius);
    for lvl in from..LEVELS {
        for levels in trees {
            let Some((tree, leaves)) = levels.trees.get(lvl) else {
                continue;
            };
            for index in tree.intersect_aabb(&me.aabb) {
                let Some(other) = leaves.get(index as usize) else {
                    continue;
                };
                if other.handle == me.leaf.handle {
                    continue;
                }
                *visited += 1;
                if other.radius >= me.leaf.radius && pairs(&me.leaf, other) {
                    *counted += 1;
                    if *counted > MAX_COLLIDER_PAIRS {
                        return;
                    }
                }
                if *visited >= VISIT_CAP {
                    return;
                }
            }
        }
    }
}

impl PhysicsWorld {
    /// colliders on awake bodies that overlap more than
    /// `MAX_COLLIDER_PAIRS` colliders at least their size, with how many
    /// they counted, in collider set order
    pub(crate) fn crowds(&mut self) -> Vec<(ColliderHandle, u32)> {
        let margin = self.rapier.integration_parameters.prediction_distance();
        let bodies = &self.rapier.bodies;
        let colliders = &self.rapier.colliders;
        // nothing awake, nothing new can crowd: a settled scene costs one
        // pass over the bodies
        let any_awake = bodies
            .iter()
            .any(|(_, rb)| rb.body_type() != RigidBodyType::Fixed && !rb.is_sleeping());
        if !any_awake {
            return Vec::new();
        }
        if self.crowd.dirty {
            let mut fixed: [Vec<(Aabb, Leaf)>; LEVELS] = Default::default();
            for (handle, collider) in colliders.iter() {
                let on_fixed = collider
                    .parent()
                    .and_then(|parent| bodies.get(parent))
                    .is_none_or(|rb| rb.body_type() == RigidBodyType::Fixed);
                if !on_fixed {
                    continue;
                }
                if let Some(e) = entry(bodies, colliders, handle, margin)
                    && let Some(level) = fixed.get_mut(level(e.leaf.radius))
                {
                    level.push((e.aabb, e.leaf));
                }
            }
            self.crowd.fixed = Levels::build(fixed);
            self.crowd.dirty = false;
        }

        // every collider on a body that moves, asleep or not: a sleeping
        // one can still be crowded by an awake one
        let mut moving: [Vec<(Aabb, Leaf)>; LEVELS] = Default::default();
        let mut awake = Vec::new();
        for (_, rb) in bodies.iter() {
            if rb.body_type() == RigidBodyType::Fixed {
                continue;
            }
            for &handle in rb.colliders() {
                let Some(e) = entry(bodies, colliders, handle, margin) else {
                    continue;
                };
                if let Some(level) = moving.get_mut(level(e.leaf.radius)) {
                    level.push((e.aabb, e.leaf));
                }
                if !rb.is_sleeping() {
                    awake.push(e);
                }
            }
        }
        let moving = Levels::build(moving);

        let mut crowded = Vec::new();
        for me in &awake {
            let (mut visited, mut counted) = (0, 0);
            count(me, [&moving, &self.crowd.fixed], &mut visited, &mut counted);
            if counted > MAX_COLLIDER_PAIRS {
                crowded.push((me.leaf.handle, counted));
            }
        }
        crowded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_are_a_factor_of_four_apart() {
        assert_eq!(level(0.0), 0);
        assert_eq!(level(0.04), 0);
        assert_eq!(level(0.041), 1);
        assert_eq!(level(0.16), 1);
        assert_eq!(level(0.17), 2);
        // the largest allowed shape, a 1 km cube
        let largest = (3.0f32).sqrt() * runtime_consts::physics::MAX_SHAPE_SIZE;
        assert_eq!(level(largest), 8);
        assert_eq!(level(f32::MAX), LEVELS - 1);
    }
}
