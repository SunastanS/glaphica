use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use exr::{compression::Compression, meta::MetaData, prelude::SampleType};
use glaphica::{
    graph,
    script::Document,
    storage::{Color, Raster},
    stroke::{BrushInput, Engine},
    workspace::Workspace,
};

const RED: Color = [1.0, 0.0, 0.0, 1.0];
const GREEN: Color = [0.0, 1.0, 0.0, 1.0];
const BLUE: Color = [0.0, 0.0, 1.0, 1.0];

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = Self(std::env::temp_dir().join(format!(
            "glaphica-workspace-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )));
        fs::create_dir(&directory.0).unwrap();
        directory
    }

    fn workspace(&self) -> Workspace {
        Workspace::new(self.0.clone()).unwrap()
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn engine(gpu: bool) -> Engine {
    let mut engine = Engine::default();
    if gpu {
        engine.enable_gpu().unwrap();
    }
    engine
}

fn source(path: &str, color: Color) -> String {
    let [r, g, b, a] = color;
    format!(
        r#"
local canvas = resource("{path}", 4, 2)
local left = mesh(canvas, quad(4,2,{{{{0,0}},{{4,0}},{{4,2}},{{0,2}}}}), 10,2)
local right = mesh(canvas, quad(4,2,{{{{6,0}},{{10,0}},{{10,2}},{{6,2}}}}), 10,2)
return {{
    image = over(solid(10,2,{{0.25,0.25,0.25,1}}), over(left, right)),
    edit = {{resource=canvas, path={{2,1,1}}}},
    on_stroke = function(ctx)
        local paint = ctx.temporary()
        local draw = ctx.stamp{{target=paint,image=solid(1,1,{{{r},{g},{b},{a}}}),radius=0.5}}
        return {{
            draft=over(ctx.original,paint),
            program={{spacing=1,on_dab=function(input) draw{{amount=input.amount}} end}},
        }}
    end,
}}
"#
    )
}

fn load(workspace: &mut Workspace, engine: &mut Engine, source: &str) -> Document {
    workspace.load(engine, source, "glaphica.lua").unwrap().0
}

fn paint(engine: &mut Engine, document: &Document, x: f32) {
    engine
        .begin(document.stroke_plan(&engine.resources, 1.0, None).unwrap())
        .unwrap();
    engine
        .feed_path(&[BrushInput {
            position: [x, 0.5],
            amount: 1.0,
        }])
        .unwrap();
    engine.render(&document.image).unwrap();
    assert!(engine.commit().unwrap());
}

fn pixels(engine: &Engine, document: &Document) -> Raster {
    let frame = engine.render(&graph::resource(document.target)).unwrap();
    engine.read_frame(&frame).unwrap()
}

fn raw_round_trip(gpu: bool) {
    let directory = Directory::new();
    let script = source("images/ink.exr", RED);
    fs::write(directory.0.join("glaphica.lua"), &script).unwrap();
    let expected = Raster {
        width: 4,
        height: 2,
        pixels: vec![
            [2.0_f32.powi(-24), -2.0_f32.powi(-24), 65504.0, 0.0],
            [0.125, 0.25, 0.5, 0.5],
            [0.0; 4],
            [1.0009765625, -0.125, 2.0, 1.0],
            [-4.0, 8.0, 0.0, 2.0],
            RED,
            GREEN,
            BLUE,
        ],
    };
    let mut initial = Engine::default();
    let mut workspace = directory.workspace();
    let document = load(&mut workspace, &mut initial, &script);
    initial
        .resources
        .publish(document.target, Arc::new(expected.to_version()))
        .unwrap();
    assert_eq!(workspace.save(&initial).unwrap(), 1);
    assert_eq!(fs::read_dir(directory.0.join("images")).unwrap().count(), 1);
    assert_eq!(
        fs::read_to_string(directory.0.join("glaphica.lua")).unwrap(),
        script
    );

    let metadata = MetaData::read_from_file(directory.0.join("images/ink.exr"), true).unwrap();
    let header = &metadata.headers[0];
    assert_eq!(metadata.headers.len(), 1);
    assert_eq!(header.channels.uniform_sample_type, Some(SampleType::F16));
    assert_eq!(header.channels.bytes_per_pixel, 8);
    assert!(matches!(
        header.compression,
        Compression::ZIP1 | Compression::ZIP16
    ));

    let mut reopened = engine(gpu);
    let mut workspace = directory.workspace();
    let document = load(&mut workspace, &mut reopened, &script);
    assert!(!workspace.is_dirty(&reopened.resources));
    if let Some(stats) = reopened.gpu_stats() {
        assert_eq!(stats.readback_bytes, 0);
        assert!(
            reopened
                .resources
                .get(document.target)
                .unwrap()
                .gpu_image()
                .is_some()
        );
    }
    assert_eq!(pixels(&reopened, &document).pixels, expected.pixels);
}

#[test]
fn exr_retains_raw_half_channels_and_shared_instances_save_one_resource() {
    raw_round_trip(false);
}

#[test]
#[ignore = "requires Vulkan"]
fn gpu_reopens_raw_half_channels_without_downloading_or_baking_display_instances() {
    raw_round_trip(true);
}

fn reload_and_retry(gpu: bool) {
    let directory = Directory::new();
    let mut workspace = directory.workspace();
    let mut engine = engine(gpu);
    let document = load(&mut workspace, &mut engine, &source("images/ink.exr", RED));
    paint(&mut engine, &document, 0.5);
    assert_eq!(workspace.save(&engine).unwrap(), 1);
    let saved = fs::read(directory.0.join("images/ink.exr")).unwrap();
    let document = load(
        &mut workspace,
        &mut engine,
        &source("images/ink.exr", GREEN),
    );
    paint(&mut engine, &document, 1.5);
    let document = load(&mut workspace, &mut engine, &source("images/ink.exr", BLUE));
    paint(&mut engine, &document, 3.5);
    let document = load(
        &mut workspace,
        &mut engine,
        &source("images/other.exr", BLUE),
    );
    paint(&mut engine, &document, 2.5);
    assert!(
        workspace
            .load(
                &mut engine,
                "resource('images/discarded.exr', 4, 2); error('broken')",
                "glaphica.lua"
            )
            .is_err()
    );
    assert_eq!(engine.resources.snapshot().len(), 2);

    fs::rename(directory.0.join("images"), directory.0.join("backup")).unwrap();
    fs::write(
        directory.0.join("images"),
        "parent is temporarily unavailable",
    )
    .unwrap();
    assert!(workspace.save(&engine).is_err());
    assert!(workspace.is_dirty(&engine.resources));
    assert_eq!(fs::read(directory.0.join("backup/ink.exr")).unwrap(), saved);
    fs::remove_file(directory.0.join("images")).unwrap();
    fs::rename(directory.0.join("backup"), directory.0.join("images")).unwrap();
    assert_eq!(
        workspace.save(&engine).unwrap(),
        2,
        "removed Lua references still own unsaved pixels"
    );
    assert!(!workspace.is_dirty(&engine.resources));
    assert_eq!(fs::read_dir(directory.0.join("images")).unwrap().count(), 2);

    let mut reopened = Engine::default();
    let mut workspace = directory.workspace();
    let document = load(
        &mut workspace,
        &mut reopened,
        &source("images/ink.exr", RED),
    );
    assert_eq!(
        pixels(&reopened, &document).pixels,
        vec![
            RED, GREEN, [0.0; 4], BLUE, [0.0; 4], [0.0; 4], [0.0; 4], [0.0; 4]
        ]
    );
    let document = load(
        &mut workspace,
        &mut reopened,
        &source("images/other.exr", RED),
    );
    assert_eq!(pixels(&reopened, &document).get(2, 0), BLUE);
}

#[test]
fn reload_keeps_unsaved_resources_and_failed_loads_and_saves_are_retryable() {
    reload_and_retry(false);
}

#[test]
#[ignore = "requires Vulkan"]
fn gpu_reload_keeps_unsaved_resources_and_failed_loads_and_saves_are_retryable() {
    reload_and_retry(true);
}

fn saving_and_history(gpu: bool) {
    let directory = Directory::new();
    let mut workspace = directory.workspace();
    let mut engine = engine(gpu);
    let document = load(&mut workspace, &mut engine, &source("images/ink.exr", RED));
    assert!(
        workspace.is_dirty(&engine.resources),
        "new transparent resources must be persisted"
    );
    paint(&mut engine, &document, 0.5);
    if let Some(stats) = engine.gpu_stats() {
        assert_eq!(stats.readback_bytes, 0);
    }
    assert_eq!(workspace.save(&engine).unwrap(), 1);
    assert!(!workspace.is_dirty(&engine.resources));
    assert_eq!(workspace.save(&engine).unwrap(), 0);
    assert!(engine.undo().unwrap());
    assert!(workspace.is_dirty(&engine.resources));
    assert!(engine.redo().unwrap());
    assert!(!workspace.is_dirty(&engine.resources));
    assert_eq!(workspace.save(&engine).unwrap(), 0);
    if let Some(stats) = engine.gpu_stats() {
        assert_eq!(
            stats.readback_bytes,
            4 * 2 * 16,
            "only the raw resource is downloaded, using the current RGBA32F transfer buffer"
        );
    }
    assert!(engine.undo().unwrap());
    assert_eq!(workspace.save(&engine).unwrap(), 1);
    assert!(engine.redo().unwrap());
    assert!(workspace.is_dirty(&engine.resources));
    assert_eq!(workspace.save(&engine).unwrap(), 1);
    let mut reopened = Engine::default();
    let mut workspace = directory.workspace();
    let document = load(
        &mut workspace,
        &mut reopened,
        &source("images/ink.exr", BLUE),
    );
    assert_eq!(pixels(&reopened, &document).get(0, 0), RED);
    assert!(
        !reopened.undo().unwrap(),
        "history is session state, not stored in the workspace"
    );
}

#[test]
fn saved_version_identity_tracks_undo_and_redo() {
    saving_and_history(false);
}

#[test]
#[ignore = "requires Vulkan"]
fn only_explicit_dirty_saves_download_raw_resources() {
    saving_and_history(true);
}
