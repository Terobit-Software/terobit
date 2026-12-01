//! the crowd check before every step: no collider reaches rapier's broad
//! phase overlapping more than `MAX_COLLIDER_PAIRS` colliders its size or
//! larger. see docs/PHYSICS.md, "Hostile load".
//!
//! rapier's contact graph finds an edge by walking a collider's edges, so a
//! collider with d pairs costs d² to pair and to remove, and a pile of n
//! overlapping bodies makes n² pairs at once: 1,024 in one place took 4 s
//! and 2.4 GB in one step. counting rapier's pairs after the step
//! (`PhysicsWorld::crowded`) is too late for that, so the crowd has to be
//! found first.
//!
//! every collider is put in one bounding volume tree for its size level (a
//! factor of 4 in bounding radius apart): colliders of bodies that move
//! updated in place each tick and refitted, fixed ones rebuilt only when one
//! changes. a collider is counted again only once it is new or has drifted
//! more than a quarter of its radius from where it was last counted, with
//! its box grown by twice that, so a crowd can't gather between counts.
//!
//! a collider counts the colliders at least its size whose bounding box
//! overlaps its own, in its level and the ones above, stopping once it
//! passes the cap. counting only ones at least its size is the rule the
//! count after the step charges by, so a floor under a thousand boxes
//! counts none and each box one; and it bounds the work: a count visits at
//! most `VISIT_CAP` overlapping leaves.
//!
//! only pairs rapier would make are counted: collision groups that let the
//! two touch, and body kinds whose collisions are active. the bounding boxes
//! are the ones the step's broad phase sees, at the pose each body has
//! after `SyncIn`, so a pile spawned, teleported or flown together in the
//! last step is found before rapier pairs it

use rapier3d::{
    parry::{
        bounding_volume::{Aabb, BoundingVolume},
        partitioning::{Bvh, BvhBuildStrategy, BvhWorkspace},
    },
    prelude::{
        ActiveCollisionTypes, ColliderHandle, ColliderSet, InteractionGroups, RigidBodySet,
        RigidBodyType,
    },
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

/// one tree for each size level that has colliders, built at once
#[derive(Default)]
struct Levels {
    trees: Vec<Option<(Bvh, Vec<Leaf>)>>,
}

impl Levels {
    fn build(mut leaves: [Vec<(Aabb, Leaf)>; LEVELS]) -> Self {
        let trees = leaves
            .iter_mut()
            .map(|level| {
                if level.is_empty() {
                    return None;
                }
                let aabbs: Vec<Aabb> = level.iter().map(|(aabb, _)| *aabb).collect();
                let leaves = level.drain(..).map(|(_, leaf)| leaf).collect();
                Some((Bvh::from_leaves(BvhBuildStrategy::Binned, &aabbs), leaves))
            })
            .collect();
        Self { trees }
    }
}

/// the trees the count runs against: fixed colliders' rebuilt only when one
/// changes, and the colliders of bodies that move (awake or asleep) kept
/// up to date in place, the way rapier keeps its broad phase, since
/// rebuilding them every tick cost more than the step
#[derive(Default)]
pub struct CrowdIndex {
    fixed: Levels,
    /// a fixed collider (one with no body or a fixed body) was added,
    /// changed, moved or removed since the fixed trees were built
    pub dirty: bool,
    /// one tree for each size level, leaf index the collider's slot
    moving: Vec<Bvh>,
    /// what each slot in `moving` holds
    slots: Vec<Option<Slot>>,
    updates: u64,
    workspace: BvhWorkspace,
}

/// one collider in the moving trees
#[derive(Debug, Clone, Copy)]
struct Slot {
    level: usize,
    leaf: Leaf,
    /// the update it was last seen in, to find the ones that went
    seen: u64,
    /// its box's center when it was last counted
    counted_at: [f32; 3],
}

impl CrowdIndex {
    /// what the moving trees stand for at leaf `index`
    fn moving_leaf(&self, index: u32) -> Option<&Leaf> {
        self.slots
            .get(index as usize)
            .and_then(Option::as_ref)
            .map(|slot| &slot.leaf)
    }
}

/// how far a collider may drift from where it was last counted before it
/// is counted again: a quarter of its bounding radius. its count's box is
/// grown by twice this, so whatever it drifts into in between was already
/// in reach
fn drift(radius: f32) -> f32 {
    radius * 0.25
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

/// counts `other` against `me`: false once the count is past the cap or the
/// visits at their cap, to stop
fn visit(me: &Entry, other: &Leaf, visited: &mut u32, counted: &mut u32) -> bool {
    if other.handle == me.leaf.handle {
        return true;
    }
    *visited += 1;
    if other.radius >= me.leaf.radius && pairs(&me.leaf, other) {
        *counted += 1;
        if *counted > MAX_COLLIDER_PAIRS {
            return false;
        }
    }
    *visited < VISIT_CAP
}

/// how many colliders at least `me`'s size overlap it in the trees, from its
/// own level up, stopping past the cap or at the visit cap
fn count(me: &Entry, index: &CrowdIndex) -> u32 {
    let (mut visited, mut counted) = (0, 0);
    for lvl in level(me.leaf.radius)..LEVELS {
        if let Some(tree) = index.moving.get(lvl) {
            for leaf in tree.intersect_aabb(&me.aabb) {
                if let Some(other) = index.moving_leaf(leaf)
                    && !visit(me, other, &mut visited, &mut counted)
                {
                    return counted;
                }
            }
        }
        if let Some(Some((tree, leaves))) = index.fixed.trees.get(lvl) {
            for leaf in tree.intersect_aabb(&me.aabb) {
                if let Some(other) = leaves.get(leaf as usize)
                    && !visit(me, other, &mut visited, &mut counted)
                {
                    return counted;
                }
            }
        }
    }
    counted
}

impl PhysicsWorld {
    /// colliders on awake bodies that overlap more than
    /// `MAX_COLLIDER_PAIRS` colliders at least their size, with how many
    /// they counted, in collider set order
    #[allow(
        clippy::too_many_lines,
        reason = "one sweep over the BVH levels with shared scratch state"
    )]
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
        let index = &mut self.crowd;
        if index.dirty {
            let mut fixed: [Vec<(Aabb, Leaf)>; LEVELS] = Default::default();
            for (handle, collider) in colliders.iter() {
                let on_fixed = collider
                    .parent()
                    .and_then(|parent| bodies.get(parent))
                    .is_none_or(|rb| rb.body_type() == RigidBodyType::Fixed);
                if on_fixed
                    && let Some(e) = entry(bodies, colliders, handle, margin)
                    && let Some(level) = fixed.get_mut(level(e.leaf.radius))
                {
                    level.push((e.aabb, e.leaf));
                }
            }
            index.fixed = Levels::build(fixed);
            index.dirty = false;
        }

        // every collider on a body that moves into the moving trees: an
        // awake one's box updated, a sleeping one's only when it is new
        if index.moving.len() < LEVELS {
            index.moving.resize_with(LEVELS, Bvh::new);
        }
        index.updates += 1;
        let now = index.updates;
        let mut awake = Vec::new();
        let mut changed = [false; LEVELS];
        for (_, rb) in bodies.iter() {
            if rb.body_type() == RigidBodyType::Fixed {
                continue;
            }
            for &handle in rb.colliders() {
                let slot = handle.into_raw_parts().0 as usize;
                if index.slots.len() <= slot {
                    index.slots.resize(slot + 1, None);
                }
                let current = index.slots.get(slot).copied().flatten();
                let known = current.filter(|s| s.leaf.handle == handle);
                if rb.is_sleeping()
                    && let Some(known) = known
                {
                    // it hasn't moved; a sleeping body that was changed or
                    // teleported is woken first
                    set_slot(&mut index.slots, slot, Some(Slot { seen: now, ..known }));
                    continue;
                }
                let Some(e) = entry(bodies, colliders, handle, margin) else {
                    continue;
                };
                let lvl = level(e.leaf.radius);
                if let Some(old) = current
                    && (old.level != lvl || known.is_none())
                    && let Some(tree) = index.moving.get_mut(old.level)
                {
                    tree.remove(bvh_id(slot));
                    mark(&mut changed, old.level);
                }
                if let Some(tree) = index.moving.get_mut(lvl) {
                    tree.insert_or_update_partially(e.aabb, bvh_id(slot), 0.0);
                    mark(&mut changed, lvl);
                }
                let center = e.aabb.center().to_array();
                let tolerance = drift(e.leaf.radius);
                let recount = match known {
                    Some(k) if k.level == lvl => center
                        .iter()
                        .zip(k.counted_at)
                        .any(|(now, then)| (now - then).abs() > tolerance),
                    _ => true,
                };
                let counted_at = match known {
                    Some(k) if !recount => k.counted_at,
                    _ => center,
                };
                set_slot(
                    &mut index.slots,
                    slot,
                    Some(Slot {
                        level: lvl,
                        leaf: e.leaf,
                        seen: now,
                        counted_at,
                    }),
                );
                if recount && !rb.is_sleeping() {
                    awake.push(Entry {
                        aabb: e.aabb.loosened(tolerance * 2.0),
                        leaf: e.leaf,
                    });
                }
            }
        }
        // colliders that went: despawned, or their body fixed now
        for (slot, cell) in index.slots.iter_mut().enumerate() {
            if let Some(gone) = *cell
                && gone.seen != now
            {
                if let Some(tree) = index.moving.get_mut(gone.level) {
                    tree.remove(bvh_id(slot));
                    mark(&mut changed, gone.level);
                }
                *cell = None;
            }
        }
        for (tree, &changed) in index.moving.iter_mut().zip(&changed) {
            if changed && !tree.is_empty() {
                tree.refit(&mut index.workspace);
            }
        }

        let mut crowded = Vec::new();
        for me in &awake {
            let counted = count(me, index);
            if counted > MAX_COLLIDER_PAIRS {
                crowded.push((me.leaf.handle, counted));
            }
        }
        crowded
    }
}

/// marks BVH level `level` as changed
fn mark(changed: &mut [bool; LEVELS], level: usize) {
    if let Some(flag) = changed.get_mut(level) {
        *flag = true;
    }
}

/// sets `slots[slot]`, which the caller has already grown to fit
fn set_slot(slots: &mut [Option<Slot>], slot: usize, value: Option<Slot>) {
    if let Some(cell) = slots.get_mut(slot) {
        *cell = value;
    }
}

/// a body slot as the BVH leaf id; slots are bounded by `MAX_MODULE_BODIES`
fn bvh_id(slot: usize) -> u32 {
    u32::try_from(slot).unwrap_or(u32::MAX)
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
