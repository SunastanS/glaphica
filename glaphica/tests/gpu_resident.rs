use std::{collections::HashMap, sync::Arc};

use glaphica::{
    geometry::MeshMap,
    graph::{self, Image, Node},
    script::Document,
    storage::{Color, Raster, ResourceVersion},
    stroke::{BrushInput, BrushPlan, Engine, Frame, Stamp, StrokePlan},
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

const RED: Color = [1.0, 0.0, 0.0, 1.0];
const BLUE: Color = [0.0, 0.0, 1.0, 1.0];

fn solid(width: u32, height: u32, color: Color) -> Image {
    Arc::new(Node::Solid {
        width,
        height,
        color,
    })
}

fn gpu_engine(width: u32, height: u32) -> Engine {
    let mut engine = Engine::default();
    engine.resources.resource("canvas", width, height).unwrap();
    engine
        .enable_gpu()
        .expect("Vulkan compute backend must initialize");
    engine
}

fn paint_plan(width: u32, height: u32) -> StrokePlan {
    StrokePlan {
        target: 0,
        draft: graph::resource(100),
        temporary: HashMap::from([(100, Arc::new(ResourceVersion::new(width, height)))]),
        brush: BrushPlan {
            on_dab: None,
            spacing: 1.0,
            interval: None,
            stamps: vec![Stamp {
                target: 100,
                image: solid(1, 1, RED),
                radius: 0.5,
                amount: 0.5,
                offset: [0.0; 2],
                sample_offset: [0.0; 2],
                canvas_sampling: false,
                mask: None,
                transform: [1.0, 0.0, 0.0, 1.0],
            }],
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

fn read(engine: &Engine, frame: &Frame) -> Raster {
    assert!(
        matches!(frame, Frame::Gpu(_)),
        "GPU must not silently fall back to CPU"
    );
    engine.read_frame(frame).unwrap()
}

#[test]
#[ignore = "requires Vulkan compute device; run --ignored"]
fn interactive_updates_keep_pixels_resident_and_batch_small_brush_work() {
    let mut engine = gpu_engine(130, 7);
    let mut plan = paint_plan(130, 7);
    plan.brush.spacing = 0.5;
    plan.brush.interval = Some(0.01);
    plan.brush.stamps[0].radius = 0.75;
    let before = engine.gpu_stats().unwrap();
    engine.begin(plan).unwrap();
    engine
        .feed_path(&inputs(&[[1.5, 3.5], [121.5, 3.5]]))
        .unwrap();
    engine.tick(0.25).unwrap();
    let frame = engine.render(&graph::resource(0)).unwrap();
    let after = engine.gpu_stats().unwrap();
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
    assert_eq!(engine.gpu_stats().unwrap().readback_bytes, 0);
    let pixels = read(&engine, &frame);
    assert!(pixels.get(1, 3)[0] > 0.0);
    assert_eq!(pixels.get(129, 6), [0.0; 4]);
    let persisted = read(&engine, &engine.render(&graph::resource(0)).unwrap());
    assert_eq!(persisted.get(1, 3), [0.0; 4]);
}

#[test]
#[ignore = "requires Vulkan compute device; run --ignored"]
fn cached_shared_mesh_tracks_live_versions_and_stroke_overrides() {
    let mut engine = gpu_engine(67, 5);
    let mut version = ResourceVersion::new(67, 5);
    version.set(0, 0, RED);
    version.set(64, 2, BLUE);
    engine.resources.publish(0, Arc::new(version)).unwrap();
    let original = engine.resources.get(0).unwrap();
    let shared = Arc::new(Node::Mesh {
        input: graph::resource(0),
        mapping: Arc::new(
            MeshMap::quad(
                67.0,
                5.0,
                [[0.5, 0.25], [67.5, 0.25], [67.5, 5.25], [0.5, 5.25]],
            )
            .unwrap(),
        ),
        width: 71,
        height: 7,
    });
    let image = graph::over(
        shared.clone(),
        Arc::new(Node::Opacity {
            input: shared,
            opacity: 0.5,
        }),
    );
    let resources = engine.resources.snapshot();
    let retained = engine.render_snapshot(&image, &resources).unwrap();
    let warm = engine.gpu_stats().unwrap();
    for _ in 0..5 {
        engine.render_snapshot(&image, &resources).unwrap();
    }
    let cached = engine.gpu_stats().unwrap();
    assert_eq!(
        cached.dispatches, warm.dispatches,
        "unchanged DAG should reuse computed output"
    );
    assert_eq!(
        cached.upload_bytes, warm.upload_bytes,
        "cache hits should not re-upload sources or mesh data"
    );
    assert_eq!(cached.readback_bytes, warm.readback_bytes);

    let mut changed = (*original).clone();
    changed.set(64, 2, [0.0, 1.0, 0.0, 1.0]);
    engine.resources.publish(0, Arc::new(changed)).unwrap();
    let changed_frame = engine.render(&image).unwrap();
    assert!(engine.gpu_stats().unwrap().dispatches > cached.dispatches);
    let changed_expected = graph::evaluate(&image, &engine.resources.snapshot()).unwrap();
    let retained_expected = graph::evaluate(&image, &resources).unwrap();
    let frozen = Arc::new(Node::Snapshot(original));
    let frozen_frame = engine.render(&frozen).unwrap();
    let frozen_expected = graph::evaluate(&frozen, &HashMap::new()).unwrap();

    let mut override_plan = paint_plan(67, 5);
    override_plan.draft = solid(67, 5, BLUE);
    override_plan.brush.stamps.clear();
    engine.begin(override_plan).unwrap();
    let overridden = engine.render(&image).unwrap();
    let blue = graph::evaluate(&solid(67, 5, BLUE), &HashMap::new())
        .unwrap()
        .to_version();
    let overridden_expected =
        graph::evaluate(&image, &HashMap::from([(0, Arc::new(blue))])).unwrap();
    engine.cancel();
    let restored = engine.render(&image).unwrap();
    assert_eq!(engine.gpu_stats().unwrap().readback_bytes, 0);
    for (frame, expected) in [
        (changed_frame, changed_expected.clone()),
        (retained, retained_expected),
        (frozen_frame, frozen_expected),
        (overridden, overridden_expected),
        (restored, changed_expected),
    ] {
        assert_raster(&read(&engine, &frame), &expected);
    }
}

const FEEDBACK_SCRIPT: &str = r#"
local canvas = resource("canvas", 67, 5)
local display_map = quad(67, 5, {{1.25,0.25},{68.25,0.25},{68.25,5.25},{1.25,5.25}})
return {
  image = opacity(over(solid(73,7,{0.1,0.2,0.3,1}), mesh(canvas,display_map,73,7)),0.6),
  edit = {resource=canvas, path={1,2,1}},
  on_stroke = function(ctx)
    local paint, sampled = ctx.temporary(), ctx.temporary()
    local inner = mesh(over(pigment(paint,{1,0,0,1},0.7),pigment(sampled,{0,0,1,1},0.5)),
      quad(67,5,{{0.5,0},{67.5,0},{67.5,5},{0.5,5}}),65,4)
    local outer = mesh(inner,quad(65,4,{{-0.5,0},{64.5,0},{64.5,4},{-0.5,4}}),69,3)
    local draw = ctx.stamp{target=paint,image=solid(1,1,{1,0,0,1}),radius=0.5}
    local sample = ctx.stamp{target=sampled,image=ctx.target,radius=0.5,canvas_sampling=true}
    return {
      draft=opacity(over(solid(69,3,{0,0.2,0,0.25}),outer),0.75),
      program={spacing=1, interval=0.1, on_dab=function(input)
        draw{amount=0.5*input.amount}
        sample{amount=input.amount}
      end},
    }
  end,
}
"#;

#[test]
#[ignore = "requires Vulkan compute device; run --ignored"]
fn resident_lua_feedback_preserves_mesh_intermediates_group_opacity_and_target_extent() {
    let mut cpu = Engine::default();
    let cpu_doc = Document::load(FEEDBACK_SCRIPT, "feedback.lua", &mut cpu.resources).unwrap();
    let mut gpu = Engine::default();
    gpu.enable_gpu().unwrap();
    let gpu_doc = Document::load(FEEDBACK_SCRIPT, "feedback.lua", &mut gpu.resources).unwrap();
    for (engine, document) in [(&mut cpu, &cpu_doc), (&mut gpu, &gpu_doc)] {
        let mut original = ResourceVersion::new(67, 5);
        original.set(66, 4, BLUE);
        engine
            .resources
            .publish(document.target, Arc::new(original))
            .unwrap();
        engine
            .begin(document.stroke_plan(&engine.resources, 1.0, None).unwrap())
            .unwrap();
        engine.feed_path(&inputs(&[[1.5, 1.5]])).unwrap();
    }
    let mut frames = Vec::new();
    for time in [0.0, 0.1, 0.3] {
        cpu.tick(time).unwrap();
        gpu.tick(time).unwrap();
        frames.push((
            gpu.render(&gpu_doc.image).unwrap(),
            cpu.read_frame(&cpu.render(&cpu_doc.image).unwrap())
                .unwrap(),
        ));
        let expected =
            graph::evaluate(&graph::resource(cpu_doc.target), &cpu.preview().unwrap()).unwrap();
        assert_eq!(expected.get(66, 4), [0.0; 4]);
        assert!(expected.get(66, 1)[3] > 0.0);
        frames.push((
            gpu.render_snapshot(&graph::resource(gpu_doc.target), &gpu.preview().unwrap())
                .unwrap(),
            expected,
        ));
    }
    assert!(cpu.commit().unwrap());
    assert!(gpu.commit().unwrap());
    frames.push((
        gpu.render(&graph::resource(gpu_doc.target)).unwrap(),
        graph::evaluate(&graph::resource(cpu_doc.target), &cpu.resources.snapshot()).unwrap(),
    ));
    assert_eq!(
        gpu.gpu_stats().unwrap().readback_bytes,
        0,
        "draft previews, feedback and commit must not download image pixels"
    );
    for (frame, expected) in frames {
        assert_raster(&read(&gpu, &frame), &expected);
    }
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
    let before = engine.gpu_stats().unwrap();
    for x in 2..50 {
        engine.feed_path(&inputs(&[[x as f32 + 0.5, 2.5]])).unwrap();
        engine.render(&graph::resource(0)).unwrap();
    }
    assert!(
        engine.gpu_stats().unwrap().reused_allocations > before.reused_allocations,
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
    assert_eq!(
        engine.gpu_stats().unwrap().readback_bytes,
        0,
        "path-error recovery, cancellation, commit and history are normal GPU interactions"
    );
    for frame in [retained, committed, redone] {
        assert_raster(&read(&engine, &frame), &expected);
    }
    for frame in [cancelled, undone] {
        assert_raster(&read(&engine, &frame), &Raster::new(67, 5).unwrap());
    }
}

const HISTORY_SCRIPT: &str = r#"
local canvas = resource("canvas", 67, 5)
return {
  image=canvas, edit={resource=canvas},
  on_stroke=function(ctx)
    local paint, sampled = ctx.temporary(), ctx.temporary()
    local draw = ctx.stamp{target=paint,image=solid(1,1,{1,1,1,1}),radius=0.5}
    local sample = ctx.stamp{target=sampled,image=ctx.target,radius=0.5,canvas_sampling=true}
    return {
      draft=over(ctx.original,over(pigment(paint,ctx.color,0.6),pigment(sampled,{0,0,1,1},0.3))),
      program={spacing=1,interval=0.1,on_dab=function(input)
        draw{amount=0.25*input.amount}
        sample{amount=0.5*input.amount}
      end},
    }
  end,
}
"#;

fn checkpoint(cpu: &Engine, gpu: &Engine, frames: &mut Vec<(Frame, Raster)>) {
    let image = graph::resource(0);
    frames.push((
        gpu.render(&image).unwrap(),
        graph::evaluate(&image, &cpu.resources.snapshot()).unwrap(),
    ));
    assert_eq!(
        gpu.gpu_stats().unwrap().readback_bytes,
        0,
        "normal document operations must not read image pixels back to CPU"
    );
}

fn identity_drafts(engine: &mut Engine) {
    for frozen in [true, false] {
        let original = engine.resources.get(0).unwrap();
        let draft = if frozen {
            Arc::new(Node::Snapshot(original.clone()))
        } else {
            graph::resource(0)
        };
        engine
            .begin(StrokePlan {
                target: 0,
                draft,
                temporary: HashMap::new(),
                brush: BrushPlan {
                    on_dab: None,
                    spacing: 1.0,
                    interval: None,
                    stamps: Vec::new(),
                },
            })
            .unwrap();
        engine.preview().unwrap();
        assert!(
            !engine.commit().unwrap(),
            "an identity draft must not add an undo step"
        );
        assert!(Arc::ptr_eq(&original, &engine.resources.get(0).unwrap()));
    }
}

#[test]
#[ignore = "requires Vulkan compute device; run --ignored"]
fn lua_history_and_previews_remain_resident_across_reload_branching_and_cache_eviction() {
    let mut cpu = Engine::default();
    let mut gpu = Engine::default();
    gpu.enable_gpu().unwrap();
    let mut cpu_doc = Document::load(HISTORY_SCRIPT, "history.lua", &mut cpu.resources).unwrap();
    let mut gpu_doc = Document::load(HISTORY_SCRIPT, "history.lua", &mut gpu.resources).unwrap();
    for engine in [&mut cpu, &mut gpu] {
        identity_drafts(engine);
        assert!(
            !engine.undo().unwrap(),
            "initial CPU-backed identity drafts must also keep history empty"
        );
    }
    let image = graph::resource(0);
    let mut frames = Vec::new();
    let mut first_preview = None;
    let mut first_commit = None;
    for (index, color) in [RED, BLUE, [0.0, 1.0, 0.0, 1.0]].into_iter().enumerate() {
        for (engine, document) in [(&mut cpu, &cpu_doc), (&mut gpu, &gpu_doc)] {
            engine
                .begin(
                    document
                        .stroke_plan(&engine.resources, 1.0, Some(color))
                        .unwrap(),
                )
                .unwrap();
            engine.feed_path(&inputs(&[[1.5, 2.5]])).unwrap();
        }
        let cpu_preview = cpu.preview().unwrap();
        let gpu_preview = gpu.preview().unwrap();
        assert!(
            graph::evaluate(&image, &gpu_preview).is_err(),
            "CPU evaluation must reject resident-only preview resources"
        );
        frames.push((
            gpu.render_snapshot(&image, &gpu_preview).unwrap(),
            graph::evaluate(&image, &cpu_preview).unwrap(),
        ));
        if index == 0 {
            first_preview = Some((cpu_preview, gpu_preview));
        }
        for engine in [&mut cpu, &mut gpu] {
            engine.tick(0.1).unwrap();
            assert!(engine.commit().unwrap());
        }
        checkpoint(&cpu, &gpu, &mut frames);
        assert!(graph::evaluate(&image, &gpu.resources.snapshot()).is_err());
        if index == 0 {
            first_commit = Some((cpu.resources.snapshot(), gpu.resources.snapshot()));
        }
        if index == 1 {
            let cpu_before = cpu.resources.get(0).unwrap();
            let gpu_before = gpu.resources.get(0).unwrap();
            cpu_doc = Document::load(HISTORY_SCRIPT, "reloaded.lua", &mut cpu.resources).unwrap();
            gpu_doc = Document::load(HISTORY_SCRIPT, "reloaded.lua", &mut gpu.resources).unwrap();
            assert!(Arc::ptr_eq(&cpu_before, &cpu.resources.get(0).unwrap()));
            assert!(Arc::ptr_eq(&gpu_before, &gpu.resources.get(0).unwrap()));
        }
    }
    for engine in [&mut cpu, &mut gpu] {
        assert!(engine.undo().unwrap());
    }
    checkpoint(&cpu, &gpu, &mut frames);
    for engine in [&mut cpu, &mut gpu] {
        assert!(engine.redo().unwrap());
    }
    checkpoint(&cpu, &gpu, &mut frames);
    for (engine, document) in [(&mut cpu, &cpu_doc), (&mut gpu, &gpu_doc)] {
        assert!(engine.undo().unwrap());
        engine
            .begin(
                document
                    .stroke_plan(&engine.resources, 1.0, Some(RED))
                    .unwrap(),
            )
            .unwrap();
        engine.feed_path(&inputs(&[[8.5, 2.5]])).unwrap();
        engine.tick(0.1).unwrap();
        assert!(engine.commit().unwrap());
        assert!(
            !engine.redo().unwrap(),
            "a new commit discards the undone branch"
        );
        identity_drafts(engine);
    }
    checkpoint(&cpu, &gpu, &mut frames);

    // Keeping all nodes alive forces cache eviction rather than merely pruning dead keys.
    let churn: Vec<_> = (0..96)
        .map(|i| solid(67, 5, [i as f32 / 512.0, 0.0625, 0.0, 0.25]))
        .collect();
    for image in &churn {
        gpu.render(image).unwrap();
    }
    for _ in 0..3 {
        for engine in [&mut cpu, &mut gpu] {
            assert!(engine.undo().unwrap());
        }
        checkpoint(&cpu, &gpu, &mut frames);
    }
    for engine in [&mut cpu, &mut gpu] {
        assert!(!engine.undo().unwrap());
    }
    for _ in 0..3 {
        for engine in [&mut cpu, &mut gpu] {
            assert!(engine.redo().unwrap());
        }
        checkpoint(&cpu, &gpu, &mut frames);
    }
    for engine in [&mut cpu, &mut gpu] {
        assert!(!engine.redo().unwrap());
    }
    for (cpu_snapshot, gpu_snapshot) in [first_preview.unwrap(), first_commit.unwrap()] {
        frames.push((
            gpu.render_snapshot(&image, &gpu_snapshot).unwrap(),
            graph::evaluate(&image, &cpu_snapshot).unwrap(),
        ));
        let frozen_gpu = Arc::new(Node::Snapshot(gpu_snapshot[&0].clone()));
        let frozen_cpu = Arc::new(Node::Snapshot(cpu_snapshot[&0].clone()));
        assert!(graph::evaluate(&frozen_gpu, &HashMap::new()).is_err());
        frames.push((
            gpu.render(&frozen_gpu).unwrap(),
            graph::evaluate(&frozen_cpu, &HashMap::new()).unwrap(),
        ));
    }
    let committed = gpu.resources.get(0).unwrap();
    let rewrapped = HashMap::from([(0, Arc::new((*committed).clone()))]);
    let before_import = gpu.gpu_stats().unwrap();
    let imported = gpu.render_snapshot(&image, &rewrapped).unwrap();
    let after_import = gpu.gpu_stats().unwrap();
    assert_eq!(after_import.upload_bytes, before_import.upload_bytes);
    assert_eq!(
        after_import.dispatches, before_import.dispatches,
        "a new resource wrapper should reuse its resident buffer without copying pixels"
    );
    frames.push((
        imported,
        graph::evaluate(&image, &cpu.resources.snapshot()).unwrap(),
    ));
    let mut foreign = glaphica::gpu::Gpu::new().unwrap();
    assert!(
        foreign.upload_version(&committed).is_err(),
        "resident buffers belong to their originating device"
    );
    assert_eq!(
        gpu.gpu_stats().unwrap().readback_bytes,
        0,
        "Lua, preview, reload, commit, undo, redo and retained snapshots must all remain resident"
    );
    for (frame, expected) in frames {
        assert_raster(&read(&gpu, &frame), &expected);
    }
}

const TIP_SCRIPT: &str = r#"
local canvas = resource("canvas", 67, 9)
local tip = round_tip(17, 0.65)
return {
  image=canvas, edit={resource=canvas},
  on_stroke=function(ctx)
    local density = ctx.temporary()
    local draw = ctx.stamp{target=density,image=tip,radius=2*ctx.radius_scale}
    return {
      draft=pigment(density,{0,0,1,1},0.4),
      program={spacing=1,on_dab=function(input) draw{amount=2*input.amount} end},
    }
  end,
}
"#;

#[test]
#[ignore = "requires Vulkan compute device; run --ignored"]
fn a_fixed_round_tip_is_reused_across_brush_sizes_and_pigment_stays_resident() {
    let mut cpu = Engine::default();
    let cpu_doc = Document::load(TIP_SCRIPT, "tip.lua", &mut cpu.resources).unwrap();
    let mut gpu = Engine::default();
    gpu.enable_gpu().unwrap();
    let gpu_doc = Document::load(TIP_SCRIPT, "tip.lua", &mut gpu.resources).unwrap();
    let tip = gpu_doc
        .stroke_plan(&gpu.resources, 1.0, None)
        .unwrap()
        .brush
        .stamps[0]
        .image
        .clone();
    let tip_frame = gpu.render_snapshot(&tip, &HashMap::new()).unwrap();
    let warm = gpu.gpu_stats().unwrap();
    for _ in 0..3 {
        gpu.render_snapshot(&tip, &HashMap::new()).unwrap();
    }
    assert_eq!(gpu.gpu_stats().unwrap().dispatches, warm.dispatches);
    assert_eq!(gpu.gpu_stats().unwrap().upload_bytes, warm.upload_bytes);
    let mut frames = Vec::new();
    for radius_scale in [1.0, 2.0] {
        let cpu_plan = cpu_doc
            .stroke_plan(&cpu.resources, radius_scale, None)
            .unwrap();
        let gpu_plan = gpu_doc
            .stroke_plan(&gpu.resources, radius_scale, None)
            .unwrap();
        assert!(
            Arc::ptr_eq(&tip, &gpu_plan.brush.stamps[0].image),
            "radius changes resample the same fixed tip rather than generating a larger image"
        );
        cpu.begin(cpu_plan).unwrap();
        gpu.begin(gpu_plan).unwrap();
        for _ in 0..3 {
            for engine in [&mut cpu, &mut gpu] {
                engine.break_path();
                engine.feed_path(&inputs(&[[33.5, 4.5]])).unwrap();
            }
            frames.push((
                gpu.render(&gpu_doc.image).unwrap(),
                cpu.read_frame(&cpu.render(&cpu_doc.image).unwrap())
                    .unwrap(),
            ));
        }
        assert!(cpu.commit().unwrap());
        assert!(gpu.commit().unwrap());
    }
    let reused_tip = gpu.render_snapshot(&tip, &HashMap::new()).unwrap();
    if let (Frame::Gpu(a), Frame::Gpu(b)) = (&tip_frame, &reused_tip) {
        assert!(
            Arc::ptr_eq(a.buffer(), b.buffer()),
            "tip pixels stay cached across strokes"
        );
    } else {
        panic!("GPU rendering must remain on the GPU");
    }
    assert_eq!(gpu.gpu_stats().unwrap().readback_bytes, 0);
    assert_eq!(
        gpu.gpu_stats().unwrap().upload_bytes,
        warm.upload_bytes,
        "fixed tips, empty density buffers and GPU history need no image re-upload"
    );
    let tip_pixels = read(&gpu, &tip_frame);
    assert_raster(
        &tip_pixels,
        &graph::evaluate(&tip, &HashMap::new()).unwrap(),
    );
    assert_eq!((tip_pixels.width, tip_pixels.height), (17, 17));
    assert_eq!(tip_pixels.get(0, 0), [0.0; 4]);
    assert!(tip_pixels.get(8, 8)[3] > 0.0);
    for (frame, expected) in frames {
        let pixels = read(&gpu, &frame);
        assert_raster(&pixels, &expected);
        assert!(pixels.get(33, 4)[3] > 0.0);
        assert!(pixels.pixels.iter().all(|pixel| pixel[3] <= 0.40025));
    }
}

#[test]
#[ignore = "requires Vulkan compute device; run --ignored"]
fn dirty_updates_accumulate_through_shared_nested_meshes_without_changing_old_frames() {
    let mut cpu = Engine::default();
    cpu.resources.resource("canvas", 192, 128).unwrap();
    let mut gpu = gpu_engine(192, 128);
    let make_plan = || {
        let mut plan = paint_plan(192, 128);
        plan.draft = Arc::new(Node::Pigment {
            input: graph::resource(100),
            color: BLUE,
            opacity: 0.65,
        });
        plan.brush.spacing = 2.0;
        plan.brush.stamps[0].image = Arc::new(Node::RoundTip {
            size: 17,
            hardness: 0.5,
        });
        plan.brush.stamps[0].radius = 2.25;
        plan.brush.stamps[0].amount = 0.75;
        plan
    };
    let shared = Arc::new(Node::Mesh {
        input: Arc::new(Node::Opacity {
            input: graph::resource(0),
            opacity: 0.8,
        }),
        mapping: Arc::new(
            MeshMap::quad(
                192.0,
                128.0,
                [
                    [2.25, 1.25],
                    [194.25, 1.25],
                    [194.25, 129.25],
                    [2.25, 129.25],
                ],
            )
            .unwrap(),
        ),
        width: 197,
        height: 131,
    });
    let instance = |positions| {
        Arc::new(Node::Mesh {
            input: shared.clone(),
            mapping: Arc::new(MeshMap::quad(197.0, 131.0, positions).unwrap()),
            width: 256,
            height: 160,
        })
    };
    let image = Arc::new(Node::Opacity {
        input: graph::over(
            instance([[4.25, 7.5], [98.25, 2.5], [102.25, 121.5], [8.25, 126.5]]),
            instance([
                [113.25, 10.25],
                [210.25, 14.25],
                [206.25, 129.25],
                [109.25, 125.25],
            ]),
        ),
        opacity: 0.75,
    });
    graph::validate(&image, &cpu.resources.snapshot()).unwrap();
    for engine in [&mut cpu, &mut gpu] {
        engine.begin(make_plan()).unwrap();
        engine.feed_path(&inputs(&[[32.5, 40.5]])).unwrap();
    }
    let mut frames = vec![(
        gpu.render(&image).unwrap(),
        cpu.read_frame(&cpu.render(&image).unwrap()).unwrap(),
    )];
    for points in [
        [[34.5, 41.5], [52.5, 47.5], [66.5, 53.5]],
        [[126.5, 82.5], [137.5, 88.5], [146.5, 96.5]],
    ] {
        let before = gpu.gpu_stats().unwrap();
        for engine in [&mut cpu, &mut gpu] {
            engine.break_path();
            // No render between input batches: every update must survive until consumption.
            for point in points {
                engine.feed_path(&inputs(&[point])).unwrap();
            }
        }
        let frame = gpu.render(&image).unwrap();
        let expected = cpu.read_frame(&cpu.render(&image).unwrap()).unwrap();
        assert_ne!(expected.pixels, frames.last().unwrap().1.pixels);
        frames.push((frame, expected));
        let after = gpu.gpu_stats().unwrap();
        assert!(after.dispatch_pixels > before.dispatch_pixels);
        assert!(
            after.dispatch_pixels - before.dispatch_pixels < 256 * 160,
            "a small edit through this multi-stage graph should cost less than one full output pass"
        );
    }
    gpu.cancel();
    assert_eq!(
        gpu.gpu_stats().unwrap().readback_bytes,
        0,
        "dirty propagation and frame retention must stay entirely on the GPU"
    );
    for (frame, expected) in frames {
        assert_raster(&read(&gpu, &frame), &expected);
    }
}

const LUA_DRAW_AMOUNT: &str = r#"
local canvas = resource("canvas",7,3)
return {image=canvas,edit={resource=canvas},on_stroke=function(ctx)
  local density = ctx.temporary()
  local draw = ctx.stamp{target=density,image=solid(1,1,{1,0,0,1}),radius=0.5}
  return {draft=density,program={spacing=1,interval=0.1,on_dab=function(input)
    if input.amount < 0.75 then return end
    local q = input.amount * input.amount
    for row=0,1 do
      draw{position={input.position[1],input.position[2]+row},amount=q/2}
    end
  end}}
end}
"#;

#[test]
#[ignore = "requires Vulkan compute device; run --ignored"]
fn lua_draws_use_dynamic_positions_and_amounts_independently_of_packet_boundaries() {
    let mut cpu = Engine::default();
    let cpu_doc = Document::load(LUA_DRAW_AMOUNT, "amount.lua", &mut cpu.resources).unwrap();
    let mut gpu = Engine::default();
    gpu.enable_gpu().unwrap();
    let gpu_doc = Document::load(LUA_DRAW_AMOUNT, "amount.lua", &mut gpu.resources).unwrap();
    let samples: Vec<_> = (0..5)
        .map(|i| BrushInput {
            position: [i as f32 + 0.5, 0.5],
            amount: 0.5 + i as f32 * 0.25,
        })
        .collect();
    let mut path = Raster::new(7, 3).unwrap();
    for y in 0..2 {
        for (x, a) in [(1, 0.28125), (2, 0.5), (3, 0.78125), (4, 1.125)] {
            path.set(x, y, [a, 0.0, 0.0, a]);
        }
    }
    let mut frames = Vec::new();
    for split in [false, true] {
        for (engine, document) in [(&mut cpu, &cpu_doc), (&mut gpu, &gpu_doc)] {
            engine
                .begin(document.stroke_plan(&engine.resources, 1.0, None).unwrap())
                .unwrap();
            if split {
                for sample in &samples {
                    engine.feed_path(&[*sample]).unwrap();
                }
            } else {
                engine.feed_path(&[samples[0], samples[4]]).unwrap();
            }
        }
        assert_raster(
            &cpu.read_frame(&cpu.render(&cpu_doc.image).unwrap())
                .unwrap(),
            &path,
        );
        frames.push((gpu.render(&gpu_doc.image).unwrap(), path.clone()));
        for engine in [&mut cpu, &mut gpu] {
            engine.tick(0.1).unwrap();
            engine.tick(0.2).unwrap();
        }
        let mut expected = path.clone();
        for y in 0..2 {
            expected.set(4, y, [3.375, 0.0, 0.0, 3.375]);
        }
        assert_raster(
            &cpu.read_frame(&cpu.render(&cpu_doc.image).unwrap())
                .unwrap(),
            &expected,
        );
        frames.push((gpu.render(&gpu_doc.image).unwrap(), expected.clone()));
        for engine in [&mut cpu, &mut gpu] {
            engine
                .feed_path(&[BrushInput {
                    position: [4.5, 0.5],
                    amount: 2.0,
                }])
                .unwrap();
            engine.tick(0.3).unwrap();
            engine.break_path();
            engine
                .feed_path(&[BrushInput {
                    position: [6.5, 0.5],
                    amount: 1.0,
                }])
                .unwrap();
        }
        for y in 0..2 {
            expected.set(4, y, [5.375, 0.0, 0.0, 5.375]);
            expected.set(6, y, [0.5, 0.0, 0.0, 0.5]);
        }
        assert_raster(
            &cpu.read_frame(&cpu.render(&cpu_doc.image).unwrap())
                .unwrap(),
            &expected,
        );
        frames.push((gpu.render(&gpu_doc.image).unwrap(), expected));
        cpu.cancel();
        gpu.cancel();
    }
    assert_eq!(gpu.gpu_stats().unwrap().readback_bytes, 0);
    for (frame, expected) in frames {
        assert_raster(&read(&gpu, &frame), &expected);
    }
}

const LUA_DRAW_ORDER: &str = r#"
local canvas = resource("canvas",2,1)
return {image=canvas,edit={resource=canvas},on_stroke=function(ctx)
  local a,b = ctx.temporary(),ctx.temporary()
  local paint = ctx.stamp{target=a,image=solid(1,1,{1,0,0,1}),radius=0.5}
  local sample = ctx.stamp{target=b,image=a,radius=0.5,canvas_sampling=true}
  local n = 0
  return {draft=over(a,mesh(b,quad(2,1,{{1,0},{3,0},{3,1},{1,1}}),2,1)),
    program={spacing=1,on_dab=function(input)
      n=n+1
      if n==1 then
        paint{amount=2048}
        paint{amount=1}
        sample{amount=1}
        paint{amount=1}
      else
        for i=1,2 do sample{amount=1} end
      end
    end}}
end}
"#;

#[test]
#[ignore = "requires Vulkan compute device; run --ignored"]
fn lua_draws_preserve_read_isolation_write_order_and_per_stroke_closure_state() {
    let mut cpu = Engine::default();
    let cpu_doc = Document::load(LUA_DRAW_ORDER, "order.lua", &mut cpu.resources).unwrap();
    let mut gpu = Engine::default();
    gpu.enable_gpu().unwrap();
    let gpu_doc = Document::load(LUA_DRAW_ORDER, "order.lua", &mut gpu.resources).unwrap();
    let mut frames = Vec::new();
    for commit in [false, true, false] {
        for (engine, document) in [(&mut cpu, &cpu_doc), (&mut gpu, &gpu_doc)] {
            engine
                .begin(document.stroke_plan(&engine.resources, 1.0, None).unwrap())
                .unwrap();
        }
        for sampled in [0.0, 4096.0] {
            for engine in [&mut cpu, &mut gpu] {
                engine.break_path();
                engine
                    .feed_path(&[BrushInput {
                        position: [0.5, 0.5],
                        amount: 0.25,
                    }])
                    .unwrap();
            }
            let mut expected = Raster::new(2, 1).unwrap();
            // Two separate +1 writes each round back to 2048 in half precision.
            expected.set(0, 0, [2048.0, 0.0, 0.0, 2048.0]);
            expected.set(1, 0, [sampled, 0.0, 0.0, sampled]);
            assert_raster(
                &cpu.read_frame(&cpu.render(&cpu_doc.image).unwrap())
                    .unwrap(),
                &expected,
            );
            frames.push((gpu.render(&gpu_doc.image).unwrap(), expected));
        }
        for engine in [&mut cpu, &mut gpu] {
            if commit {
                assert!(engine.commit().unwrap());
            } else {
                engine.cancel();
            }
        }
    }
    assert_eq!(gpu.gpu_stats().unwrap().readback_bytes, 0);
    for (frame, expected) in frames {
        assert_raster(&read(&gpu, &frame), &expected);
    }
}

const LUA_DRAW_FAILURE: &str = r#"
local canvas = resource("canvas",3,1)
local previous
return {image=canvas,edit={resource=canvas},on_stroke=function(ctx)
  local density = ctx.temporary()
  local draw = ctx.stamp{target=density,image=solid(1,1,{1,0,0,1}),radius=0.5}
  local old = previous
  previous = draw
  local n = 0
  return {draft=density,program={spacing=1,on_dab=function(input)
    n=n+1
    draw{amount=1}
    if MODE then error('failure after recording a draw') end
    if STALE and old then old{amount=1} end
  end}}
end}
"#;

#[test]
#[ignore = "requires Vulkan compute device; run --ignored"]
fn lua_errors_and_expired_draw_handles_cancel_atomically_and_preserve_history() {
    let mut cpu = Engine::default();
    cpu.resources.resource("canvas", 3, 1).unwrap();
    let mut gpu = gpu_engine(3, 1);
    for engine in [&mut cpu, &mut gpu] {
        for value in [BLUE, RED] {
            let mut plan = paint_plan(3, 1);
            plan.draft = solid(3, 1, value);
            plan.brush.stamps.clear();
            engine.begin(plan).unwrap();
            assert!(engine.commit().unwrap());
        }
        assert!(engine.undo().unwrap());
    }
    let originals = [cpu.resources.get(0).unwrap(), gpu.resources.get(0).unwrap()];
    let mut frames = Vec::new();
    let mut first = Raster::new(3, 1).unwrap();
    first.set(0, 0, RED);
    for stale in [false, true] {
        let script = LUA_DRAW_FAILURE
            .replace("MODE", if stale { "false" } else { "n==2" })
            .replace("STALE", if stale { "true" } else { "false" });
        let cpu_doc = Document::load(&script, "failure.lua", &mut cpu.resources).unwrap();
        let gpu_doc = Document::load(&script, "failure.lua", &mut gpu.resources).unwrap();
        for (engine, document) in [(&mut cpu, &cpu_doc), (&mut gpu, &gpu_doc)] {
            engine
                .begin(document.stroke_plan(&engine.resources, 1.0, None).unwrap())
                .unwrap();
            engine.feed_path(&inputs(&[[0.5, 0.5]])).unwrap();
        }
        frames.push((gpu.render(&gpu_doc.image).unwrap(), first.clone()));
        for ((engine, document), original) in [(&mut cpu, &cpu_doc), (&mut gpu, &gpu_doc)]
            .into_iter()
            .zip(&originals)
        {
            if stale {
                engine.cancel();
                engine
                    .begin(document.stroke_plan(&engine.resources, 1.0, None).unwrap())
                    .unwrap();
            }
            assert!(engine.feed_path(&inputs(&[[1.5, 0.5]])).is_err());
            assert!(!engine.is_active());
            assert!(Arc::ptr_eq(original, &engine.resources.get(0).unwrap()));
            assert_eq!(engine.resources.snapshot().len(), 1);
            assert!(engine.redo().unwrap());
            assert!(engine.undo().unwrap());
            assert!(Arc::ptr_eq(original, &engine.resources.get(0).unwrap()));
        }
        frames.push((
            gpu.render(&gpu_doc.image).unwrap(),
            graph::evaluate(&solid(3, 1, BLUE), &HashMap::new()).unwrap(),
        ));
        let valid = LUA_DRAW_FAILURE
            .replace("MODE", "false")
            .replace("STALE", "false");
        for engine in [&mut cpu, &mut gpu] {
            let doc = Document::load(&valid, "recovered.lua", &mut engine.resources).unwrap();
            engine
                .begin(doc.stroke_plan(&engine.resources, 1.0, None).unwrap())
                .unwrap();
            engine.feed_path(&inputs(&[[0.5, 0.5]])).unwrap();
            assert!(engine.commit().unwrap());
            assert!(engine.undo().unwrap());
        }
        frames.push((
            gpu.render(&gpu_doc.image).unwrap(),
            graph::evaluate(&solid(3, 1, BLUE), &HashMap::new()).unwrap(),
        ));
    }
    assert_eq!(gpu.gpu_stats().unwrap().readback_bytes, 0);
    for (frame, expected) in frames {
        assert_raster(&read(&gpu, &frame), &expected);
    }
}

const LUA_DRAW_MAPPING: &str = r#"
local canvas = resource("canvas",5,5)
local mapping = quad(5,5,{{10,20},{30,20},{30,40},{10,40}})
return {image=mesh(canvas,mapping,40,50),edit={resource=canvas,path={1}},on_stroke=function(ctx)
  local density = ctx.temporary()
  local draw = ctx.stamp{target=density,image=solid(3,3,{1,0,0,1}),radius=0.5}
  local n = 0
  return {draft=density,program={spacing=1,on_dab=function(input)
    n=n+1
    local point = ctx.mapping(n==1 and {20,30} or {35,30})
    if point then draw{position=point,radius=1.5,amount=1} end
  end}}
end}
"#;

#[test]
#[ignore = "requires Vulkan compute device; run --ignored"]
fn lua_mapping_changes_the_landing_point_without_scaling_the_stamp() {
    let mut cpu = Engine::default();
    let cpu_doc = Document::load(LUA_DRAW_MAPPING, "mapping.lua", &mut cpu.resources).unwrap();
    let mut gpu = Engine::default();
    gpu.enable_gpu().unwrap();
    let gpu_doc = Document::load(LUA_DRAW_MAPPING, "mapping.lua", &mut gpu.resources).unwrap();
    let mut expected = Raster::new(5, 5).unwrap();
    for y in 1..4 {
        for x in 1..4 {
            expected.set(x, y, RED);
        }
    }
    let mut frames = Vec::new();
    for (engine, document) in [(&mut cpu, &cpu_doc), (&mut gpu, &gpu_doc)] {
        engine
            .begin(document.stroke_plan(&engine.resources, 1.0, None).unwrap())
            .unwrap();
    }
    for _ in 0..2 {
        for engine in [&mut cpu, &mut gpu] {
            engine.break_path();
            engine.feed_path(&inputs(&[[0.5, 0.5]])).unwrap();
        }
        assert_raster(
            &cpu.read_frame(&cpu.render(&graph::resource(0)).unwrap())
                .unwrap(),
            &expected,
        );
        frames.push((gpu.render(&graph::resource(0)).unwrap(), expected.clone()));
        frames.push((
            gpu.render(&gpu_doc.image).unwrap(),
            cpu.read_frame(&cpu.render(&cpu_doc.image).unwrap())
                .unwrap(),
        ));
    }
    assert!(cpu.commit().unwrap());
    assert!(gpu.commit().unwrap());
    assert_eq!(gpu.gpu_stats().unwrap().readback_bytes, 0);
    for (frame, expected) in frames {
        assert_raster(&read(&gpu, &frame), &expected);
    }
}
