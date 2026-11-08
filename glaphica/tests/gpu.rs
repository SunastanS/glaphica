use std::{collections::HashMap, sync::Arc};

use glaphica::{
    geometry::{MeshMap, MeshVersion, Point},
    gpu::Gpu,
    graph::{self, Image, Node},
    storage::{Color, Raster, ResourceId, ResourceStore, ResourceVersion},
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

const CLEAR: Color = [0.0; 4];
const RED: Color = [1.0, 0.0, 0.0, 1.0];
const BLUE: Color = [0.0, 0.0, 1.0, 1.0];

fn close(actual: Color, expected: Color, tolerance: f32) {
    for channel in 0..4 {
        assert!(
            actual[channel].is_finite() && (actual[channel] - expected[channel]).abs() <= tolerance,
            "expected {expected:?}, got {actual:?}, tolerance {tolerance}"
        );
    }
}

fn rasters_match(actual: &Raster, expected: &Raster, tolerance: f32) {
    assert_eq!(
        (actual.width, actual.height),
        (expected.width, expected.height)
    );
    assert_eq!(actual.pixels.len(), expected.pixels.len());
    for (index, (a, e)) in actual.pixels.iter().zip(&expected.pixels).enumerate() {
        for channel in 0..4 {
            assert!(
                a[channel].is_finite() && (a[channel] - e[channel]).abs() <= tolerance,
                "pixel ({}, {}), channel {channel}: expected {e:?}, got {a:?}",
                index % actual.width as usize,
                index / actual.width as usize
            );
        }
    }
}

fn solid(width: u32, height: u32, color: Color) -> Image {
    Arc::new(Node::Solid {
        width,
        height,
        color,
    })
}

fn snapshot(version: ResourceVersion) -> Image {
    Arc::new(Node::Snapshot(Arc::new(version)))
}

fn compare_graph(
    gpu: &mut Gpu,
    image: &Image,
    resources: &HashMap<ResourceId, Arc<ResourceVersion>>,
) -> Raster {
    let cpu = graph::evaluate(image, resources).unwrap();
    let actual = gpu.evaluate(image, resources).unwrap();
    rasters_match(&actual, &cpu, 0.00002);
    actual
}

#[test]
#[ignore = "requires Vulkan compute device; run --ignored"]
fn graph_preserves_sampling_groups_and_versions() {
    let mut gpu = Gpu::new().expect("Vulkan compute backend must initialize");
    assert!(!gpu.device_name().is_empty());
    let before = gpu.dispatch_count();
    let mut store = ResourceStore::default();
    let id = store.resource("layer", 130, 3).unwrap();
    let mut resource = ResourceVersion::new(130, 3);
    for y in 0..3 {
        resource.set(0, y, [0.25, 0.125, 0.0, 0.5]);
        resource.set(63, y, RED);
        resource.set(64, y, BLUE);
        resource.set(129, y, [0.125, 0.25, 0.375, 0.5]);
    }
    store.publish(id, Arc::new(resource.clone())).unwrap();
    let original = store.get(id).unwrap();
    let mapped = Arc::new(Node::Mesh {
        input: graph::resource(id),
        mapping: Arc::new(
            MeshMap::quad(
                130.0,
                3.0,
                [[1.25, 0.25], [131.25, 0.25], [131.25, 3.25], [1.25, 3.25]],
            )
            .unwrap(),
        ),
        width: 133,
        height: 5,
    });
    let sampled = compare_graph(&mut gpu, &mapped, &store.snapshot());
    close(sampled.get(65, 1), [0.25, 0.0, 0.75, 1.0], 0.00002);
    close(sampled.get(132, 4), CLEAR, 0.0);
    let group = Arc::new(Node::Opacity {
        input: graph::over(solid(133, 5, RED), solid(129, 3, BLUE)),
        opacity: 0.5,
    });
    compare_graph(&mut gpu, &graph::over(group, mapped), &store.snapshot());
    let group = Arc::new(Node::Opacity {
        input: graph::over(solid(2, 1, RED), solid(2, 1, BLUE)),
        opacity: 0.5,
    });
    close(
        compare_graph(&mut gpu, &group, &store.snapshot()).get(0, 0),
        [0.0, 0.0, 0.5, 0.5],
        0.0,
    );
    assert_eq!(
        *original, resource,
        "rendering must not alter the shared source"
    );

    for iteration in 0..4 {
        compare_graph(&mut gpu, &solid(133, 5, RED), &HashMap::new());
        let result = compare_graph(
            &mut gpu,
            &snapshot(ResourceVersion::new(133, 5)),
            &HashMap::new(),
        );
        assert!(result.pixels.iter().all(|pixel| *pixel == CLEAR));
        let mut next = resource.clone();
        next.set(63, 0, if iteration % 2 == 0 { BLUE } else { CLEAR });
        store.publish(id, Arc::new(next)).unwrap();
        compare_graph(&mut gpu, &graph::resource(id), &store.snapshot());
        let retained = Arc::new(Node::Snapshot(original.clone()));
        close(
            compare_graph(&mut gpu, &retained, &store.snapshot()).get(63, 0),
            RED,
            0.0,
        );
    }
    assert!(
        gpu.dispatch_count() > before,
        "Vulkan must dispatch compute work"
    );
}

fn overlapping_map(top: [Point; 3]) -> Arc<MeshMap> {
    Arc::new(
        MeshMap::new(
            Arc::new(MeshVersion {
                positions: vec![
                    [0.0, 0.0],
                    [16.0, 0.0],
                    [0.0, 16.0],
                    [20.0, 0.0],
                    [24.0, 0.0],
                    [22.0, 4.0],
                ],
                triangles: vec![[0, 1, 2], [3, 4, 5]],
            }),
            vec![[0.0, 0.0], [16.0, 0.0], [0.0, 16.0], top[0], top[1], top[2]],
        )
        .unwrap(),
    )
}

#[test]
#[ignore = "requires Vulkan compute device; run --ignored"]
fn mesh_preserves_intermediate_resampling_and_visible_triangle_order() {
    let mut gpu = Gpu::new().unwrap();
    let mut source = ResourceVersion::new(3, 1);
    source.set(0, 0, RED);
    source.set(2, 0, BLUE);
    let translate = |offset| {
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
        input: snapshot(source),
        mapping: translate(0.5),
        width: 3,
        height: 1,
    });
    let outer = Arc::new(Node::Mesh {
        input: inner,
        mapping: translate(-0.5),
        width: 3,
        height: 1,
    });
    close(
        compare_graph(&mut gpu, &outer, &HashMap::new()).get(1, 0),
        [0.25, 0.0, 0.25, 0.5],
        0.00002,
    );

    let mut source = ResourceVersion::new(32, 16);
    for y in 0..16 {
        for x in 0..32 {
            source.set(x, y, if x < 16 { RED } else { BLUE });
        }
    }
    let source = snapshot(source);
    for top in [
        [[4.0, 1.5], [8.0, 1.5], [6.0, 5.5]],
        [[8.0, 1.5], [4.0, 1.5], [6.0, 5.5]],
    ] {
        let mapped = Arc::new(Node::Mesh {
            input: source.clone(),
            mapping: overlapping_map(top),
            width: 17,
            height: 17,
        });
        let result = compare_graph(&mut gpu, &mapped, &HashMap::new());
        close(result.get(6, 3), BLUE, 0.00002);
        close(result.get(4, 2), BLUE, 0.00002);
        close(result.get(16, 16), CLEAR, 0.0);
    }
    let collapsed = Arc::new(Node::Mesh {
        input: source,
        mapping: overlapping_map([[6.5, 1.0], [6.5, 5.0], [6.5, 3.0]]),
        width: 17,
        height: 17,
    });
    close(
        compare_graph(&mut gpu, &collapsed, &HashMap::new()).get(6, 3),
        RED,
        0.00002,
    );
    assert!(gpu.dispatch_count() >= 5);
}

fn plan(target: ResourceId, draft: Image) -> StrokePlan {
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

fn stamp(target: ResourceId, image: Image, amount: f32) -> Stamp {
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
#[ignore = "requires Vulkan compute device; run --ignored"]
fn image_stamp_matches_canvas_sampling_addition_and_half_precision_commit() {
    let mut gpu = Gpu::new().unwrap();
    let mut destination = ResourceVersion::new(67, 9);
    let mut source = ResourceVersion::new(67, 9);
    for y in 0..9 {
        for x in 0..67 {
            destination.set(x, y, [0.0, 0.25, 0.0, 0.25]);
            source.set(x, y, if x < 64 { [0.5, 0.0, 0.0, 0.5] } else { BLUE });
        }
    }
    let source = snapshot(source);
    let mut brush_stamp = stamp(100, source.clone(), 0.43);
    brush_stamp.radius = 2.3;
    brush_stamp.canvas_sampling = true;
    brush_stamp.offset = [0.25, -0.375];
    brush_stamp.sample_offset = [-0.75, 0.5];
    let image = graph::evaluate(&source, &HashMap::new()).unwrap();
    let position = [63.25, 4.5];
    let mut cpu = Engine::default();
    let target = cpu.resources.resource("canvas", 67, 9).unwrap();
    let mut stroke = plan(target, graph::resource(100));
    stroke.temporary.insert(100, Arc::new(destination.clone()));
    stroke.brush.stamps.push(brush_stamp.clone());
    cpu.begin(stroke).unwrap();
    cpu.feed_path(&inputs(&[position])).unwrap();
    cpu.commit().unwrap();
    let expected = cpu.resources.get(target).unwrap();
    let actual = gpu
        .stamp(&destination, &brush_stamp, &image, None, position)
        .unwrap();
    let actual = gpu.upload_version(&Arc::new(actual)).unwrap();
    let actual = gpu.read_image(&actual).unwrap();
    for y in 0..9 {
        for x in 0..67 {
            close(actual.get(x, y), expected.get(x, y), 0.001);
        }
    }
    close(destination.get(63, 4), [0.0, 0.25, 0.0, 0.25], 0.0);
    close(actual.get(63, 4), [0.215, 0.25, 0.0, 0.465], 0.001);
    close(actual.get(64, 4), [0.16125, 0.25, 0.1075, 0.51875], 0.001);
    close(actual.get(0, 0), destination.get(0, 0), 0.0);

    let mut tip = ResourceVersion::new(3, 3);
    for (x, y, value) in [
        (0, 0, RED),
        (2, 0, [0.0, 1.0, 0.0, 1.0]),
        (0, 2, BLUE),
        (2, 2, [1.0; 4]),
    ] {
        tip.set(x, y, value);
    }
    let tip = snapshot(tip);
    let tip_pixels = graph::evaluate(&tip, &HashMap::new()).unwrap();
    let mut local = stamp(100, tip, 2.0);
    local.radius = 1.5;
    let mut cpu = Engine::default();
    let target = cpu.resources.resource("square", 7, 7).unwrap();
    let mut stroke = plan(target, graph::resource(100));
    stroke
        .temporary
        .insert(100, Arc::new(ResourceVersion::new(7, 7)));
    stroke.brush.stamps.push(local.clone());
    cpu.begin(stroke).unwrap();
    let readbacks = gpu.stats().readback_bytes;
    let mut actual = ResourceVersion::new(7, 7);
    for _ in 0..2 {
        cpu.break_path();
        cpu.feed_path(&inputs(&[[3.5, 3.5]])).unwrap();
        actual = gpu
            .stamp(&actual, &local, &tip_pixels, None, [3.5, 3.5])
            .unwrap();
    }
    cpu.commit().unwrap();
    assert_eq!(
        gpu.stats().readback_bytes,
        readbacks,
        "stamping must retain the accumulated density on GPU"
    );
    let density = snapshot(actual);
    let actual = gpu.evaluate(&density, &HashMap::new()).unwrap();
    let expected = graph::evaluate(&graph::resource(target), &cpu.resources.snapshot()).unwrap();
    rasters_match(&actual, &expected, 0.0);
    close(actual.get(2, 2), [4.0, 0.0, 0.0, 4.0], 0.0);
    close(actual.get(4, 4), [4.0; 4], 0.0);
    close(actual.get(3, 3), CLEAR, 0.0);
    close(actual.get(1, 3), CLEAR, 0.0);
    let pigment = Arc::new(Node::Pigment {
        input: density,
        color: BLUE,
        opacity: 0.4,
    });
    let rendered = gpu.evaluate(&pigment, &HashMap::new()).unwrap();
    close(rendered.get(2, 2), [0.0, 0.0, 0.4, 0.4], 0.00002);
    close(rendered.get(3, 3), CLEAR, 0.0);
    assert!(gpu.dispatch_count() > 0);
}

fn feedback_plan(target: ResourceId) -> StrokePlan {
    let mut stroke = plan(
        target,
        graph::over(graph::resource(100), graph::resource(101)),
    );
    for temporary in [100, 101] {
        stroke
            .temporary
            .insert(temporary, Arc::new(ResourceVersion::new(1, 1)));
    }
    stroke.brush.stamps = vec![
        stamp(100, solid(1, 1, RED), 0.5),
        stamp(101, graph::resource(target), 1.0),
    ];
    stroke
}

fn history_frames(engine: &mut Engine) -> Vec<Frame> {
    let target = engine.resources.resource("canvas", 1, 1).unwrap();
    let image = graph::resource(target);
    let mut frames = Vec::new();
    engine.begin(feedback_plan(target)).unwrap();
    engine.feed_path(&inputs(&[[0.5, 0.5]])).unwrap();
    frames.push(
        engine
            .render_snapshot(&image, &engine.preview().unwrap())
            .unwrap(),
    );
    frames.push(
        engine
            .render_snapshot(&image, &engine.resources.snapshot())
            .unwrap(),
    );
    engine.break_path();
    engine.feed_path(&inputs(&[[0.5, 0.5]])).unwrap();
    frames.push(
        engine
            .render_snapshot(&image, &engine.preview().unwrap())
            .unwrap(),
    );
    assert!(engine.commit().unwrap());
    let committed = engine.resources.get(target).unwrap();
    frames.push(engine.render(&image).unwrap());
    assert!(engine.undo().unwrap());
    frames.push(engine.render(&image).unwrap());
    assert!(engine.redo().unwrap());
    assert!(Arc::ptr_eq(
        &engine.resources.get(target).unwrap(),
        &committed
    ));
    engine.begin(feedback_plan(target)).unwrap();
    engine.feed_path(&inputs(&[[0.5, 0.5]])).unwrap();
    engine.cancel();
    assert!(Arc::ptr_eq(
        &engine.resources.get(target).unwrap(),
        &committed
    ));
    engine.begin(plan(target, solid(1, 1, BLUE))).unwrap();
    assert!(engine.commit().unwrap());
    frames.push(engine.render(&image).unwrap());
    assert!(engine.undo().unwrap());
    assert!(Arc::ptr_eq(
        &engine.resources.get(target).unwrap(),
        &committed
    ));
    frames.push(engine.render(&image).unwrap());
    frames
}

#[test]
#[ignore = "requires Vulkan compute device; run --ignored"]
fn gpu_engine_matches_dab_snapshots_preview_commit_cancel_and_history() {
    let mut cpu = Engine::default();
    let expected = history_frames(&mut cpu);
    let mut gpu = Engine::default();
    gpu.enable_gpu()
        .expect("GPU mode must not silently fall back to CPU");
    let actual = history_frames(&mut gpu);
    assert_eq!(
        gpu.gpu_stats().unwrap().readback_bytes,
        0,
        "preview, commit and history must preserve GPU residency"
    );
    assert!(
        graph::evaluate(&graph::resource(0), &gpu.resources.snapshot()).is_err(),
        "the CPU evaluator must reject resident-only resources"
    );
    assert_eq!(actual.len(), expected.len());
    for (actual, expected) in actual.iter().zip(&expected) {
        assert!(matches!(actual, Frame::Gpu(_)));
        rasters_match(
            &gpu.read_frame(actual).unwrap(),
            &cpu.read_frame(expected).unwrap(),
            0.00002,
        );
    }
    close(
        gpu.read_frame(&actual[0]).unwrap().get(0, 0),
        [0.5, 0.0, 0.0, 0.5],
        0.00002,
    );
    close(
        gpu.read_frame(&actual[2]).unwrap().get(0, 0),
        [1.0, 0.0, 0.0, 1.0],
        0.00002,
    );
}
