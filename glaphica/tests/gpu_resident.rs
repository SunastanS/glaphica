use glaphica_render::gpu::GpuImage;
use std::{collections::HashMap, sync::Arc};

use glaphica_render::{
    graph::{self, Image, Node},
    storage::{Color, Raster, ResourceVersion},
    stroke::{BrushInput, BrushPlan, Engine, Stamp, StrokePlan},
};

fn inputs(points: &[[f32; 2]]) -> Vec<BrushInput> {
    points
        .iter()
        .map(|&position| BrushInput {
            position,
            amount: 1.0,
            ..BrushInput::default()
        })
        .collect()
}

const RED: Color = [1.0, 0.0, 0.0, 1.0];

fn solid(width: u32, height: u32, color: Color) -> Image {
    Arc::new(Node::Solid {
        width,
        height,
        color,
    })
}

fn gpu_engine(width: u32, height: u32) -> Engine {
    let mut engine = Engine::new().unwrap();
    engine.resources.resource("canvas", width, height).unwrap();
    engine
}

fn paint_plan(width: u32, height: u32) -> StrokePlan {
    configured_plan(width, height, |_| {})
}

fn configured_plan(width: u32, height: u32, configure: impl FnOnce(&mut Stamp)) -> StrokePlan {
    let mut brush = Stamp {
        mode: glaphica_render::graph::BlendMode::Add,
        target: 100,
        image: solid(1, 1, RED),
        radius: 0.5,
        amount: 0.5,
        offset: [0.0; 2],
        sample_offset: [0.0; 2],
        canvas_sampling: false,
        mask: None,
        transform: [1.0, 0.0, 0.0, 1.0],
    };
    configure(&mut brush);
    StrokePlan {
        target: 0,
        draft: graph::resource(100),
        temporary: HashMap::from([(100, Arc::new(ResourceVersion::new(width, height)))]),
        brush: BrushPlan {
            spacing: 1.0,
            interval: None,
            on_dab: Box::new(vec![brush]),
        },
    }
}

fn assert_raster(actual: &Raster, expected: &Raster) {
    assert_eq!(
        (actual.width, actual.height),
        (expected.width, expected.height)
    );
    for (index, (actual, expected)) in actual.pixels.iter().zip(&expected.pixels).enumerate() {
        for channel in 0..4 {
            assert!(
                actual[channel].is_finite() && (actual[channel] - expected[channel]).abs() <= 0.001,
                "pixel {index}, channel {channel}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}

fn read(engine: &Engine, frame: &GpuImage) -> Raster {
    engine.read_frame(frame).unwrap()
}

#[test]
#[ignore = "requires Vulkan compute device; run --ignored"]
fn interactive_updates_keep_pixels_resident_and_batch_small_brush_work() {
    let mut engine = gpu_engine(130, 7);
    let mut plan = configured_plan(130, 7, |stamp| stamp.radius = 0.75);
    plan.brush.spacing = 0.5;
    plan.brush.interval = Some(0.01);
    let before = engine.gpu_stats();
    engine.begin(plan).unwrap();
    engine
        .feed_path(&inputs(&[[1.5, 3.5], [121.5, 3.5]]))
        .unwrap();
    engine.tick(0.25).unwrap();
    let frame = engine.render(&graph::resource(0)).unwrap();
    let after = engine.gpu_stats();
    let dabs = 241 + 25;
    assert_eq!(
        after.readback_bytes, before.readback_bytes,
        "begin, path, timer and rendering must not download image pixels"
    );
    assert!(
        after.dispatches > before.dispatches,
        "painting must execute GPU work"
    );
    assert!(
        (after.submissions - before.submissions) * 8 < dabs,
        "many dabs in one input update must share submissions"
    );
    assert!(
        after.dispatch_pixels - before.dispatch_pixels < dabs * 130 * 7 / 4,
        "small brush dispatches must be restricted to their affected region"
    );
    engine.cancel();
    assert_eq!(engine.gpu_stats().readback_bytes, 0);
    let pixels = read(&engine, &frame);
    assert!(pixels.get(1, 3)[0] > 0.0);
    assert_eq!(pixels.get(129, 6), [0.0; 4]);
    let persisted = read(&engine, &engine.render(&graph::resource(0)).unwrap());
    assert_eq!(persisted.get(1, 3), [0.0; 4]);
}

#[test]
#[ignore = "requires Vulkan compute device; run --ignored"]
fn frame_snapshots_survive_slot_reuse_cancellation_errors_and_history() {
    let mut engine = gpu_engine(67, 5);
    engine.begin(paint_plan(67, 5)).unwrap();
    engine.feed_path(&inputs(&[[1.5, 2.5]])).unwrap();
    let retained = engine.render(&graph::resource(0)).unwrap();
    let mut expected = Raster::new(67, 5).unwrap();
    expected.set(1, 2, [0.5, 0.0, 0.0, 0.5]);
    let before = engine.gpu_stats();
    for x in 2..50 {
        engine.feed_path(&inputs(&[[x as f32 + 0.5, 2.5]])).unwrap();
        engine.render(&graph::resource(0)).unwrap();
    }
    assert!(
        engine.gpu_stats().reused_allocations > before.reused_allocations,
        "completed submissions should recycle allocations without recycling retained images"
    );
    engine.cancel();
    let cancelled = engine.render(&graph::resource(0)).unwrap();
    engine.begin(paint_plan(67, 5)).unwrap();
    assert!(
        engine
            .feed_path(&inputs(&[[1.5, 2.5], [100_000.5, 2.5]]))
            .is_err(),
        "an oversized second segment cancels a batch after its first dab was recorded"
    );
    assert!(!engine.is_active());
    engine.begin(paint_plan(67, 5)).unwrap();
    engine.feed_path(&inputs(&[[1.5, 2.5]])).unwrap();
    assert!(engine.commit().unwrap());
    let committed = engine.render(&graph::resource(0)).unwrap();
    assert!(engine.undo().unwrap());
    let undone = engine.render(&graph::resource(0)).unwrap();
    assert!(engine.redo().unwrap());
    let redone = engine.render(&graph::resource(0)).unwrap();
    let churn: Vec<_> = (0..96)
        .map(|i| solid(67, 5, [i as f32 / 512.0, 0.0, 0.0, 0.25]))
        .collect();
    for image in &churn {
        engine.render(image).unwrap();
    }
    engine.undo().unwrap();
    engine.redo().unwrap();
    let version = engine.resources.get(0).unwrap();
    let snapshot = HashMap::from([(0, Arc::new((*version).clone()))]);
    let before = engine.gpu_stats();
    let reimported = engine
        .render_snapshot(&graph::resource(0), &snapshot)
        .unwrap();
    let after = engine.gpu_stats();
    assert_eq!(
        (before.upload_bytes, before.dispatches),
        (after.upload_bytes, after.dispatches)
    );
    let mut foreign = glaphica_render::gpu::Gpu::new().unwrap();
    assert!(foreign.upload_version(&version).is_err());
    assert_eq!(
        engine.gpu_stats().readback_bytes,
        0,
        "path-error recovery, cancellation, commit and history are normal GPU interactions"
    );
    for frame in [retained, committed, redone, reimported] {
        assert_raster(&read(&engine, &frame), &expected);
    }
    for frame in [cancelled, undone] {
        assert_raster(&read(&engine, &frame), &Raster::new(67, 5).unwrap());
    }
}
