//! Moving an object along a spline: `SplineFollowerComponent`.

use engine_class_derive::{engine_class, world_component};
use pulsar_events::EventHub;
use pulsar_events::gamma::{Channel, DynValue, EventDescriptor, FieldType};
use pulsar_reflection::Reflectable;
use pulsar_scene_model::{attachments, object_ref::NamedObject};
use pulsar_scenedb::{Entity, World};
use pulsar_world_registry::pulsar_script_vm::{EventDecl, EventField, Type};
use pulsar_world_registry::systems::{COMPONENTS, System, SystemContext};
use serde::{Deserialize, Deserializer, Serialize};
use splines_api::{SplineCurve, SplineFrame, SplineOrient};

pub const FOLLOWER_CLASS_NAME: &str = "SplineFollowerComponent";
/// Raised when a follower reaches an end of its spline, or finishes a lap of
/// a closed one.
pub const REACHED_END: &str = "SplineFollowerReachedEnd";
/// The system's label: what a follower moved is where it ends up after it.
pub const FOLLOW_SYSTEM: &str = "pulsar.splines.follow";

pub const FOLLOW: System = System::new(FOLLOW_SYSTEM, follow).after(&[COMPONENTS]);

/// What a follower does at the end of an open spline. A closed spline has no
/// end: it is gone round.
#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq, Reflectable)]
pub enum FollowEnd {
    /// Stays there.
    #[default]
    Stop,
    /// Starts again from the other end.
    Loop,
    /// Turns back.
    PingPong,
}

/// Accepts the variant name and the variant index (the reflection JSON form).
impl<'de> Deserialize<'de> for FollowEnd {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Name(String),
            Index(u64),
        }
        match Repr::deserialize(deserializer)? {
            Repr::Name(name) if name == "Stop" => Ok(Self::Stop),
            Repr::Name(name) if name == "Loop" => Ok(Self::Loop),
            Repr::Name(name) if name == "PingPong" => Ok(Self::PingPong),
            Repr::Index(0) => Ok(Self::Stop),
            Repr::Index(1) => Ok(Self::Loop),
            Repr::Index(2) => Ok(Self::PingPong),
            _ => Err(serde::de::Error::custom("unknown follow end")),
        }
    }
}

/// Moves its object along another object's spline while the game is played.
#[engine_class(category = "Gameplay", clone, debug, serialize, deserialize)]
#[serde(default)]
pub struct SplineFollowerComponent {
    #[property]
    pub enabled: bool,
    /// The object with the spline, by id or name.
    #[property]
    pub spline: String,
    /// Metres along the spline.
    #[property(min = -100000.0, max = 100000.0, step = 0.1)]
    pub distance: f32,
    /// Metres a second; negative goes backwards, 0 leaves the distance to
    /// whoever writes it.
    #[property(min = -1000.0, max = 1000.0, step = 0.1)]
    pub speed: f32,
    #[property]
    pub at_end: FollowEnd,
    #[property]
    pub orient: SplineOrient,
}

impl Default for SplineFollowerComponent {
    fn default() -> Self {
        Self {
            enabled: true,
            spline: String::new(),
            distance: 0.0,
            speed: 1.0,
            at_end: FollowEnd::Stop,
            orient: SplineOrient::Forward,
        }
    }
}

#[world_component]
impl SplineFollowerComponent {}

/// Where a follower is after moving.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Advance {
    pub distance: f32,
    /// Negated when a ping-pong follower turned back.
    pub speed: f32,
    /// It reached an end, or finished a lap, on the way.
    pub reached_end: bool,
}

/// Moves `distance` by `speed * dt` on a curve `length` metres long. A step
/// longer than the curve comes out where going there piece by piece would.
pub fn advance(
    distance: f32,
    speed: f32,
    dt: f32,
    length: f32,
    closed: bool,
    at_end: FollowEnd,
) -> Advance {
    let still = |distance| Advance {
        distance,
        speed,
        reached_end: false,
    };
    if !(length > 0.0) || !distance.is_finite() {
        return still(0.0);
    }
    let step = speed * dt;
    if !step.is_finite() || step == 0.0 {
        return still(distance);
    }
    let from = if closed {
        distance.rem_euclid(length)
    } else {
        distance.clamp(0.0, length)
    };
    let to = from + step;
    // Arriving at an end counts, leaving one does not.
    let past = if step > 0.0 { to >= length } else { to <= 0.0 };
    if !past {
        return still(to);
    }
    // Going back from the very start is leaving an end, not arriving at one.
    let arrived = step > 0.0 || from > 0.0 || -step >= length;
    if closed || at_end == FollowEnd::Loop {
        return Advance {
            distance: to.rem_euclid(length),
            speed,
            reached_end: arrived,
        };
    }
    if at_end == FollowEnd::Stop {
        let end = if step > 0.0 { length } else { 0.0 };
        return Advance {
            distance: end,
            speed,
            // Said once: a follower already there arrives no more.
            reached_end: from != end,
        };
    }
    // There and back is a period of twice the length.
    let folded = to.rem_euclid(2.0 * length);
    let (distance, returning) = if folded <= length {
        (folded, false)
    } else {
        (2.0 * length - folded, true)
    };
    let speed = if distance >= length {
        -speed.abs()
    } else if distance <= 0.0 {
        speed.abs()
    } else if returning == (step > 0.0) {
        -speed.abs()
    } else {
        speed.abs()
    };
    Advance {
        distance,
        speed,
        reached_end: arrived,
    }
}

/// What a follower found, beside its component.
#[derive(Default)]
struct FollowState {
    found: NamedObject,
    /// That the object refused to move has been said.
    refused: bool,
}

/// The event's Gamma descriptor.
pub fn reached_end_descriptor() -> EventDescriptor {
    EventDescriptor::dynamic(
        REACHED_END,
        [("entity", FieldType::U64), ("distance", FieldType::F64)],
    )
}

/// The event's script-side declaration.
pub fn reached_end_declaration() -> EventDecl {
    EventDecl {
        name: REACHED_END.to_owned(),
        fields: vec![
            EventField::new("entity", Type::Entity),
            EventField::new("distance", Type::Float),
        ],
    }
}

fn publish_reached_end(events: &EventHub, owner: Entity, instance: Entity, distance: f32) {
    let other = (instance != owner).then_some(instance);
    for channel in std::iter::once(owner).chain(other) {
        let fields = vec![
            DynValue::U64(owner.bits()),
            DynValue::F64(f64::from(distance)),
        ];
        if let Err(error) =
            events.publish_named(Channel::Entity(channel.bits()), REACHED_END, fields)
        {
            tracing::warn!(event = REACHED_END, %error, "spline event was refused");
        }
    }
}

/// Moves every enabled follower. Followers of one spline share its table.
pub fn follow(cx: &mut SystemContext<'_>) {
    let followers: Vec<(Entity, Entity)> = cx
        .world
        .query::<&SplineFollowerComponent>()
        .filter(|(_, follower)| follower.enabled)
        .filter_map(
            |(instance, _)| match attachments::owner_of(cx.world, instance) {
                Some(owner) => {
                    attachments::is_enabled(cx.world, instance).then_some((instance, owner))
                }
                None => Some((instance, instance)),
            },
        )
        .collect();
    if followers.is_empty() {
        return;
    }
    let Some(splines) = SplineCurve::resolve() else {
        return;
    };
    for (instance, owner) in followers {
        let mut state = cx.world.remove::<FollowState>(instance).unwrap_or_default();
        step(cx, &splines, instance, owner, &mut state);
        cx.world.insert(instance, state);
    }
}

fn step(
    cx: &mut SystemContext<'_>,
    splines: &SplineCurve,
    instance: Entity,
    owner: Entity,
    state: &mut FollowState,
) {
    let dt = cx.delta_seconds;
    let world: &mut World = cx.world;
    let Some(follower) = world.get::<SplineFollowerComponent>(instance) else {
        return;
    };
    let (distance, speed, at_end, orient, name) = (
        follower.distance,
        follower.speed,
        follower.at_end,
        follower.orient,
        follower.spline.clone(),
    );
    let Some(object) = state.found.find(world, &name, dt) else {
        return;
    };
    // Following itself would drag the spline along.
    if object == owner {
        return;
    }
    let Some(frame) = SplineFrame::of(world, splines, object) else {
        return;
    };
    let closed = splines
        .on(world, object)
        .and_then(|spline| splines.closed.get(world, spline).copied())
        .unwrap_or(false);
    let moved = advance(distance, speed, dt, frame.length(), closed, at_end);
    // With no speed the distance is someone else's to say, and stays as said.
    let target = if speed == 0.0 {
        distance
    } else {
        moved.distance
    };
    match frame.place(world, owner, target, orient) {
        Ok(()) => state.refused = false,
        Err(error) => {
            if !state.refused {
                tracing::warn!(%error, "a spline follower cannot move its object");
                state.refused = true;
            }
            return;
        }
    }
    if speed != 0.0
        && (moved.distance != distance || moved.speed != speed)
        && let Some(mut follower) = world.get_mut::<SplineFollowerComponent>(instance)
    {
        follower.distance = moved.distance;
        follower.speed = moved.speed;
    }
    if moved.reached_end {
        publish_reached_end(cx.events, owner, instance, moved.distance);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(distance: f32, speed: f32, at_end: FollowEnd) -> (f32, f32, bool) {
        let moved = advance(distance, speed, 1.0, 10.0, false, at_end);
        (moved.distance, moved.speed, moved.reached_end)
    }

    #[test]
    fn a_follower_stops_loops_or_turns_back_at_the_end() {
        assert_eq!(run(2.0, 3.0, FollowEnd::Stop), (5.0, 3.0, false));
        assert_eq!(run(9.0, 3.0, FollowEnd::Stop), (10.0, 3.0, true));
        assert_eq!(run(10.0, 3.0, FollowEnd::Stop), (10.0, 3.0, false));
        assert_eq!(run(1.0, -3.0, FollowEnd::Stop), (0.0, -3.0, true));
        assert_eq!(run(9.0, 3.0, FollowEnd::Loop), (2.0, 3.0, true));
        assert_eq!(run(1.0, -3.0, FollowEnd::Loop), (8.0, -3.0, true));
        assert_eq!(run(9.0, 3.0, FollowEnd::PingPong), (8.0, -3.0, true));
        assert_eq!(run(1.0, -3.0, FollowEnd::PingPong), (2.0, 3.0, true));
        // Longer than there and back.
        assert_eq!(run(0.0, 23.0, FollowEnd::PingPong), (3.0, 23.0, true));
        assert_eq!(run(0.0, 10.0, FollowEnd::PingPong), (10.0, -10.0, true));
    }

    #[test]
    fn a_closed_curve_is_gone_round_and_no_length_holds_still() {
        let moved = advance(9.0, 3.0, 1.0, 10.0, true, FollowEnd::Stop);
        assert_eq!((moved.distance, moved.reached_end), (2.0, true));
        let moved = advance(4.0, 3.0, 1.0, 0.0, false, FollowEnd::Loop);
        assert_eq!((moved.distance, moved.reached_end), (0.0, false));
        let moved = advance(4.0, 0.0, 1.0, 10.0, false, FollowEnd::Loop);
        assert_eq!((moved.distance, moved.reached_end), (4.0, false));
    }
}
