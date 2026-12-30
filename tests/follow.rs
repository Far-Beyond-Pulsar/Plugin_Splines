//! A follower and the spline's script methods as a game has them: the classes
//! registered by the plugin, driven by a playing session.

use std::sync::{Arc, Mutex};

use glam::{DVec3, Vec3};
use pulsar_events::{
    EventHub,
    gamma::{Channel, SubscribeOptions},
};
use pulsar_scene_model::{
    SceneWorldExt as _, SpawnObject, Transform, TransformValue, attachments,
    attachments::NewInstance,
};
use pulsar_scenedb::{Component, Entity, World};
use pulsar_world_registry::{ComponentRuntimeState, tick_live_components};
use splines_api::{SplineCurve, SplineFrame};
use splines_component::{
    CurveAlgorithm, FollowEnd, SplineComponent, SplineFollowerComponent, SplinePoint,
    follow::REACHED_END,
};
use splines_plugin as _;

struct Game {
    store: pulsar_scenedb::SceneDb,
    events: EventHub,
    session: ComponentRuntimeState,
}

impl Game {
    fn new() -> Self {
        let events = EventHub::default();
        pulsar_world_registry::register_component_events(&events).unwrap();
        Self {
            store: engine_backend::scene::new_scene(),
            events,
            session: ComponentRuntimeState::default(),
        }
    }

    fn world(&mut self) -> &mut World {
        &mut self.store.world
    }

    fn object(&mut self, name: &str, position: [f64; 3], scale: f32) -> Entity {
        let entity = self
            .world()
            .spawn_object(SpawnObject::new(name).with_id(name))
            .unwrap();
        self.world().insert(
            entity,
            Transform::new(TransformValue {
                position,
                rotation: [0.0; 3],
                scale: [scale; 3],
            }),
        );
        entity
    }

    fn give<T: Component>(&mut self, owner: Entity, class: &str, value: T) -> Entity {
        let instance =
            attachments::spawn_instance(self.world(), owner, NewInstance::new(class)).unwrap();
        self.world().insert(instance, value);
        instance
    }

    fn tick(&mut self, dt: f32) {
        tick_live_components(
            &mut self.store.world,
            &self.events,
            dt,
            1,
            &mut self.session,
        );
    }

    fn position(&self, entity: Entity) -> DVec3 {
        DVec3::from(
            self.store
                .world
                .get::<Transform>(entity)
                .unwrap()
                .load()
                .position,
        )
    }
}

/// A straight line of four metres along +X, on an object at (10, 0, 0) scaled
/// by two: eight metres in the world.
fn road(game: &mut Game) -> (Entity, Entity) {
    let object = game.object("road", [10.0, 0.0, 0.0], 2.0);
    let spline = SplineComponent {
        points: vec![
            SplinePoint::new([0.0; 3]),
            SplinePoint::new([4.0, 0.0, 0.0]),
        ],
        algorithm: CurveAlgorithm::Linear,
        ..Default::default()
    };
    let instance = game.give(object, "SplineComponent", spline);
    (object, instance)
}

#[test]
fn distances_and_positions_are_in_the_world() {
    let mut game = Game::new();
    let (object, instance) = road(&mut game);
    let splines = SplineCurve::resolve().unwrap();
    let frame = SplineFrame::of(game.world(), &splines, instance).unwrap();
    assert!((frame.length() - 8.0).abs() < 1e-4);
    let (at, direction) = frame.at(3.0).unwrap();
    assert!(at.abs_diff_eq(DVec3::new(13.0, 0.0, 0.0), 1e-3), "{at}");
    assert!(direction.abs_diff_eq(DVec3::X, 1e-5));
    assert!((frame.closest(DVec3::new(15.0, 2.0, 0.0)).unwrap() - 5.0).abs() < 1e-3);
    // The object, by its spline, is the same, and the table is shared.
    let again = SplineFrame::of(game.world(), &splines, object).unwrap();
    assert!(Arc::ptr_eq(&frame.table, &again.table));
}

#[test]
fn a_follower_rides_the_spline_and_says_when_it_arrives() {
    let mut game = Game::new();
    road(&mut game);
    let cart = game.object("cart", [0.0; 3], 1.0);
    let follower = game.give(
        cart,
        "SplineFollowerComponent",
        SplineFollowerComponent {
            spline: "road".into(),
            speed: 3.0,
            at_end: FollowEnd::Stop,
            ..Default::default()
        },
    );
    let arrived = Arc::new(Mutex::new(0));
    let count = arrived.clone();
    let id = game.events.descriptor_by_name(REACHED_END).unwrap().id;
    let _listening = game.events.bus().subscribe_dyn(
        id,
        SubscribeOptions::channel(Channel::Entity(cart.bits())),
        move |_| *count.lock().unwrap() += 1,
    );

    game.tick(1.0);
    assert!(
        game.position(cart)
            .abs_diff_eq(DVec3::new(13.0, 0.0, 0.0), 1e-3)
    );
    let turned = game.world().get::<Transform>(cart).unwrap().load().rotation;
    // Forward (-Z) turned along +X.
    assert!((Vec3::from(turned) - Vec3::new(0.0, -90.0, 0.0)).length() < 0.1);
    for _ in 0..4 {
        game.tick(1.0);
    }
    assert!(
        game.position(cart)
            .abs_diff_eq(DVec3::new(18.0, 0.0, 0.0), 1e-3)
    );
    let distance = game
        .world()
        .get::<SplineFollowerComponent>(follower)
        .unwrap()
        .distance;
    assert!((distance - 8.0).abs() < 1e-4);
    game.events.drain_queued();
    assert_eq!(*arrived.lock().unwrap(), 1);
}

/// What followers cost a frame, all on one winding spline of 64 points.
///
/// cargo test --release -p splines_plugin --test follow what_followers_cost -- --ignored --nocapture
#[test]
#[ignore = "benchmark"]
fn what_followers_cost() {
    for count in [1usize, 100, 1000] {
        let mut game = Game::new();
        let object = game.object("road", [0.0; 3], 1.0);
        let spline = SplineComponent {
            points: (0..64)
                .map(|i| SplinePoint::new([i as f32 * 4.0, 0.0, (i as f32).sin() * 3.0]))
                .collect(),
            ..Default::default()
        };
        game.give(object, "SplineComponent", spline);
        for i in 0..count {
            let cart = game.object(&format!("cart{i}"), [0.0; 3], 1.0);
            let follower = SplineFollowerComponent {
                spline: "road".into(),
                distance: i as f32 % 200.0,
                at_end: FollowEnd::PingPong,
                ..Default::default()
            };
            game.give(cart, "SplineFollowerComponent", follower);
        }
        for _ in 0..30 {
            game.tick(1.0 / 60.0);
        }
        let mut times: Vec<f64> = (0..300)
            .map(|_| {
                let start = std::time::Instant::now();
                game.tick(1.0 / 60.0);
                start.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        times.sort_by(f64::total_cmp);
        println!("FOLLOW {count} followers: {:.4} ms a frame", times[150]);
    }
}
