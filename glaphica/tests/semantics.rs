use std::{collections::HashMap, sync::Arc};

use glaphica::{
    geometry::MeshMap,
    graph::{self, Image, Node},
    script::Document,
    storage::{Color, ResourceStore, ResourceVersion},
    stroke::{BrushInput, BrushPlan, Engine, Stamp, StrokePlan},
};

fn inputs(points: &[[f32; 2]]) -> Vec<BrushInput> {
    points
        .iter()
        .map(|&position| BrushInput {
            position,
            amount: 1.0,
        })
        .collect()
}

const CLEAR: Color = [0.0; 4];
const RED: Color = [1.0, 0.0, 0.0, 1.0];
const GREEN: Color = [0.0, 1.0, 0.0, 1.0];
const BLUE: Color = [0.0, 0.0, 1.0, 1.0];

fn color(actual: Color, expected: Color) {
    for channel in 0..4 {
        assert!(
            (actual[channel] - expected[channel]).abs() < 0.0001,
            "expected {expected:?}, got {actual:?}"
        );
    }
}

fn solid(width: u32, height: u32, color: Color) -> Image {
    Arc::new(Node::Solid {
        width,
        height,
        color,
    })
}

fn plan(target: usize, draft: Image) -> StrokePlan {
    StrokePlan {
        target,
        draft,
        temporary: HashMap::new(),
        brush: BrushPlan {
            on_dab: None,
            spacing: 1.0,
            interval: None,
            stamps: Vec::new(),
        },
    }
}

fn stamp(target: usize, image: Image, amount: f32) -> Stamp {
    Stamp {
        target,
        image,
        radius: 0.5,
        amount,
        offset: [0.0; 2],
        sample_offset: [0.0; 2],
        canvas_sampling: false,
        mask: None,
        transform: [1.0, 0.0, 0.0, 1.0],
    }
}

#[test]
fn tile_boundaries_and_publishing_preserve_logical_content() {
    let mut store = ResourceStore::default();
    let id = store.resource("layer", 130, 2).unwrap();
    let mut version = ResourceVersion::new(130, 2);
    version.set(0, 0, [1.0; 4]);
    version.set(63, 0, RED);
    version.set(64, 0, BLUE);
    color(version.sample(64.0, 0.5), [0.5, 0.0, 0.5, 1.0]);
    color(version.sample(0.0, 0.5), [0.5; 4]);
    color(version.get(-1, 0), CLEAR);
    store.publish(id, Arc::new(version)).unwrap();
    let old = store.get(id).unwrap();
    let mut changed = (*old).clone();
    changed.set(63, 0, GREEN);
    store.publish(id, Arc::new(changed)).unwrap();
    assert_eq!(store.resource("layer", 130, 2).unwrap(), id);
    color(
        graph::evaluate(&graph::resource(id), &store.snapshot())
            .unwrap()
            .get(63, 0),
        GREEN,
    );
    color(
        graph::evaluate(&Arc::new(Node::Snapshot(old.clone())), &store.snapshot())
            .unwrap()
            .get(63, 0),
        RED,
    );
    color(old.get(64, 0), BLUE);

    let blank = ResourceVersion::new(130, 2);
    let mut erased = blank.clone();
    erased.set(64, 0, RED);
    erased.set(64, 0, CLEAR);
    assert_eq!(blank, erased, "allocation history is not image content");
}

#[test]
fn group_opacity_applies_after_internal_composition() {
    let group = graph::over(solid(2, 1, RED), solid(2, 1, BLUE));
    let image = Arc::new(Node::Opacity {
        input: group,
        opacity: 0.5,
    });
    let first = graph::evaluate(&image, &HashMap::new()).unwrap();
    let second = graph::evaluate(&image, &HashMap::new()).unwrap();
    color(first.get(0, 0), [0.0, 0.0, 0.5, 0.5]);
    assert_eq!(
        first.pixels, second.pixels,
        "re-evaluation must not accumulate opacity"
    );
}

#[test]
fn nested_meshes_sample_the_materialized_intermediate_image() {
    let mut source = ResourceVersion::new(3, 1);
    source.set(0, 0, RED);
    source.set(2, 0, BLUE);
    let translated = |offset| {
        Arc::new(
            MeshMap::quad(
                3.0,
                1.0,
                [
                    [offset, 0.0],
                    [3.0 + offset, 0.0],
                    [3.0 + offset, 1.0],
                    [offset, 1.0],
                ],
            )
            .unwrap(),
        )
    };
    let inner = Arc::new(Node::Mesh {
        input: Arc::new(Node::Snapshot(Arc::new(source))),
        mapping: translated(0.5),
        width: 3,
        height: 1,
    });
    let outer = Arc::new(Node::Mesh {
        input: inner,
        mapping: translated(-0.5),
        width: 3,
        height: 1,
    });
    let result = graph::evaluate(&outer, &HashMap::new()).unwrap();
    // Opposite translations cancel geometrically, but their two resamplings do not.
    color(result.get(1, 0), [0.25, 0.0, 0.25, 0.5]);
}

#[test]
fn a_dab_reads_before_all_its_writes_and_the_next_reads_the_current_draft() {
    let mut engine = Engine::default();
    let target = engine.resources.resource("canvas", 1, 1).unwrap();
    let (paint, sampled) = (100, 101);
    let mut stroke = plan(
        target,
        graph::over(graph::resource(paint), graph::resource(sampled)),
    );
    for id in [paint, sampled] {
        stroke
            .temporary
            .insert(id, Arc::new(ResourceVersion::new(1, 1)));
    }
    stroke.brush.stamps = vec![
        stamp(paint, solid(1, 1, RED), 0.5),
        stamp(sampled, graph::resource(target), 1.0),
    ];
    engine.begin(stroke).unwrap();
    engine.feed_path(&inputs(&[[0.5, 0.5]])).unwrap();
    color(
        engine.preview().unwrap()[&target].get(0, 0),
        [0.5, 0.0, 0.0, 0.5],
    );
    color(engine.resources.get(target).unwrap().get(0, 0), CLEAR);
    engine.break_path();
    engine.feed_path(&inputs(&[[0.5, 0.5]])).unwrap();
    color(
        engine.preview().unwrap()[&target].get(0, 0),
        [1.0, 0.0, 0.0, 1.0],
    );
    assert!(engine.commit().unwrap());
    color(
        engine.resources.get(target).unwrap().get(0, 0),
        [1.0, 0.0, 0.0, 1.0],
    );
}

#[test]
fn non_round_stamps_accumulate_all_channels_before_pigment_opacity_caps_the_stroke() {
    let mut tip = ResourceVersion::new(3, 3);
    for (x, y, value) in [(0, 0, RED), (2, 0, GREEN), (0, 2, BLUE), (2, 2, [1.0; 4])] {
        tip.set(x, y, value);
    }
    let mut engine = Engine::default();
    let target = engine.resources.resource("canvas", 7, 7).unwrap();
    let mut brush = stamp(100, Arc::new(Node::Snapshot(Arc::new(tip))), 2.0);
    brush.radius = 1.5;
    let mut stroke = plan(target, graph::resource(100));
    stroke
        .temporary
        .insert(100, Arc::new(ResourceVersion::new(7, 7)));
    stroke.brush.stamps.push(brush);
    engine.begin(stroke).unwrap();
    let rendered = Arc::new(Node::Pigment {
        input: graph::resource(target),
        color: BLUE,
        opacity: 0.4,
    });
    engine.feed_path(&inputs(&[[3.5, 3.5]])).unwrap();
    let first = engine.preview().unwrap();
    color(first[&target].get(2, 2), [2.0, 0.0, 0.0, 2.0]);
    let first_alpha = graph::evaluate(&rendered, &first).unwrap().get(2, 2)[3];
    assert!(first_alpha > 0.3 && first_alpha < 0.4);
    engine.break_path();
    engine.feed_path(&inputs(&[[3.5, 3.5]])).unwrap();
    let second = engine.preview().unwrap();
    for (x, y, value) in [(2, 2, RED), (4, 2, GREEN), (2, 4, BLUE), (4, 4, [1.0; 4])] {
        color(second[&target].get(x, y), value.map(|v| v * 4.0));
    }
    color(second[&target].get(3, 3), CLEAR);
    color(second[&target].get(1, 3), CLEAR);
    color(
        graph::evaluate(&rendered, &second).unwrap().get(2, 2),
        [0.0, 0.0, 0.4, 0.4],
    );
    for _ in 0..4 {
        engine.break_path();
        engine.feed_path(&inputs(&[[3.5, 3.5]])).unwrap();
    }
    color(
        graph::evaluate(&rendered, &engine.preview().unwrap())
            .unwrap()
            .get(2, 2),
        [0.0, 0.0, 0.4, 0.4],
    );
    engine.cancel();
}

#[test]
fn zero_dab_draft_is_a_complete_atomic_replacement_with_one_history_entry() {
    let mut engine = Engine::default();
    let target = engine.resources.resource("canvas", 2, 1).unwrap();
    let mut initial = ResourceVersion::new(2, 1);
    initial.set(1, 0, BLUE);
    engine
        .resources
        .publish(target, Arc::new(initial.clone()))
        .unwrap();
    engine.begin(plan(target, solid(1, 1, RED))).unwrap();
    let preview = engine.preview().unwrap();
    color(preview[&target].get(0, 0), RED);
    color(preview[&target].get(1, 0), CLEAR);
    engine.cancel();
    assert_eq!(*engine.resources.get(target).unwrap(), initial);
    assert!(!engine.undo().unwrap());

    engine.begin(plan(target, solid(1, 1, RED))).unwrap();
    assert!(engine.commit().unwrap());
    let committed = engine.resources.get(target).unwrap();
    color(committed.get(0, 0), RED);
    color(committed.get(1, 0), CLEAR);
    assert!(engine.undo().unwrap());
    assert_eq!(*engine.resources.get(target).unwrap(), initial);
    assert!(engine.redo().unwrap());
    assert_eq!(engine.resources.get(target).unwrap(), committed);
    engine
        .begin(plan(target, Arc::new(Node::Snapshot(committed))))
        .unwrap();
    assert!(!engine.commit().unwrap());
    assert!(engine.undo().unwrap());
    assert_eq!(*engine.resources.get(target).unwrap(), initial);
    assert!(!engine.undo().unwrap());
}

const SCRIPT: &str = r#"
local canvas = resource("canvas", 2, 1)
local previous
return {
    image = canvas,
    edit = {resource = canvas},
    on_stroke = function(ctx)
        local current = ctx.temporary()
        local draft = previous or current
        previous = current
        local draw = ctx.stamp{target=current,image=solid(1,1,ctx.color or {1,0,0,1}),radius=0.5}
        return {
            draft = draft,
            program = {
                spacing = 1,
                on_dab = function(input) draw{amount=input.amount} end,
            },
        }
    end,
}
"#;

#[test]
fn lua_reload_is_atomic_and_temporary_handles_cannot_alias_a_later_stroke() {
    let mut engine = Engine::default();
    let document = Document::load(SCRIPT, "test.lua", &mut engine.resources).unwrap();
    let target = document.target;
    let failed = "resource('leaked', 1, 1); error('reject reload')";
    assert!(Document::load(failed, "bad.lua", &mut engine.resources).is_err());
    assert_eq!(engine.resources.snapshot().len(), 1);
    let tint = [0.25, 0.0, 0.0, 0.5];
    let first = document
        .stroke_plan(&engine.resources, 1.0, Some(tint))
        .unwrap();
    color(
        graph::evaluate(&first.brush.stamps[0].image, &HashMap::new())
            .unwrap()
            .get(0, 0),
        tint,
    );
    engine.begin(first).unwrap();
    engine.feed_path(&inputs(&[[0.5, 0.5]])).unwrap();
    engine.commit().unwrap();
    let committed = engine.resources.get(target).unwrap();
    color(committed.get(0, 0), tint);

    let stale = document.stroke_plan(&engine.resources, 1.0, None).unwrap();
    assert!(
        engine.begin(stale).is_err(),
        "old temporary must not alias the new allocation"
    );
    assert!(!engine.is_active());
    assert_eq!(engine.resources.get(target).unwrap(), committed);
    let reloaded = Document::load(SCRIPT, "test.lua", &mut engine.resources).unwrap();
    assert_eq!(reloaded.target, target);
    assert_eq!(engine.resources.get(target).unwrap(), committed);
    let resized = SCRIPT.replace("resource(\"canvas\", 2, 1)", "resource(\"canvas\", 3, 1)");
    assert!(Document::load(&resized, "resized.lua", &mut engine.resources).is_err());
    assert_eq!(engine.resources.get(target).unwrap(), committed);
}

fn painting_engine(interval: Option<f64>) -> Engine {
    let mut engine = Engine::default();
    let target = engine.resources.resource("canvas", 6, 1).unwrap();
    let temporary = 100;
    let mut stroke = plan(target, graph::resource(temporary));
    stroke
        .temporary
        .insert(temporary, Arc::new(ResourceVersion::new(6, 1)));
    stroke.brush.spacing = 2.0;
    stroke.brush.interval = interval;
    stroke
        .brush
        .stamps
        .push(stamp(temporary, solid(1, 1, RED), 0.5));
    engine.begin(stroke).unwrap();
    engine
}

#[test]
fn input_packet_boundaries_and_repeated_clock_values_do_not_duplicate_dabs() {
    let mut whole = painting_engine(None);
    whole.feed_path(&inputs(&[[0.5, 0.5], [4.5, 0.5]])).unwrap();
    whole.commit().unwrap();
    let mut split = painting_engine(None);
    for x in [0.5, 1.5, 2.5, 4.5] {
        split.feed_path(&inputs(&[[x, 0.5]])).unwrap();
    }
    split.commit().unwrap();
    assert_eq!(
        whole.resources.get(0).unwrap(),
        split.resources.get(0).unwrap()
    );
    for x in 0..6 {
        color(
            whole.resources.get(0).unwrap().get(x, 0),
            if x % 2 == 0 {
                [0.5, 0.0, 0.0, 0.5]
            } else {
                CLEAR
            },
        );
    }

    let mut timed = painting_engine(Some(0.25));
    timed.feed_path(&inputs(&[[0.5, 0.5]])).unwrap();
    timed.tick(0.5).unwrap();
    timed.tick(0.75).unwrap();
    timed.tick(0.75).unwrap();
    color(timed.preview().unwrap()[&0].get(0, 0), [2.0, 0.0, 0.0, 2.0]);
    timed
        .feed_path(&[BrushInput {
            position: [0.5, 0.5],
            amount: 2.0,
        }])
        .unwrap();
    timed.tick(1.0).unwrap();
    color(timed.preview().unwrap()[&0].get(0, 0), [3.0, 0.0, 0.0, 3.0]);
}
