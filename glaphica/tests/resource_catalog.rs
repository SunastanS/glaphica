use glaphica::workspace::Workspace;
use glaphica_lua::Document;
use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use glaphica_render::{
    storage::Raster,
    stroke::{BrushInput, Engine},
};

const SAVED: &str = "images/nested/颜料\"留白.exr";
const BROKEN: &str = "images/a-broken.exr";
const MEMORY: &str = "images/z-memory.exr";
const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "glaphica-resource-catalog-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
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

fn source(declarations: &str) -> String {
    format!(
        r#"{declarations}
local rc = render_ctx {{mode=normal,opacity=1}}
local function stroke(ctx)
    local paint = ctx:resource {{size=ctx.target_size,initial="clear"}}
    ctx.set_target(paint)
    ctx.set_tool(function(input)
        return {{draw_stamp {{pos=input.pos,image=solid(1,1,{{1,0,0,1}}),scale=0.5,render_ctx=rc}}}}
    end)
    ctx.spacing=1
    return series_render {{{{ctx.original,rc}},{{paint,rc}}}}
end
return function(ctx)
    ctx.set_target(canvas)
    ctx.set_tool(stroke)
    return canvas
end
"#
    )
}

fn load(workspace: &mut Workspace, engine: &mut Engine, declarations: &str) -> Document {
    workspace
        .load(engine, &source(declarations), "glaphica.lua")
        .unwrap()
        .0
}

fn fixture() -> (Directory, Raster) {
    let directory = Directory::new();
    let mut workspace = directory.workspace();
    let mut engine = Engine::new().unwrap();
    let document = load(
        &mut workspace,
        &mut engine,
        &format!("local canvas=resource([[{SAVED}]],3,2)"),
    );
    let pixels = Raster {
        width: 3,
        height: 2,
        pixels: vec![
            [0.0; 4],
            [0.125, 0.25, 0.5, 0.5],
            [2.0, -0.25, 0.0, 1.0],
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
        ],
    };
    engine
        .resources
        .publish(document.target.unwrap(), Arc::new(pixels.to_version()))
        .unwrap();
    workspace.save(&engine).unwrap();
    fs::write(directory.0.join(BROKEN), b"not an EXR").unwrap();
    fs::write(directory.0.join("images/notes.txt"), b"not a resource").unwrap();
    (directory, pixels)
}

fn catalogue_and_live_identity() {
    let (directory, expected) = fixture();
    let mut workspace = directory.workspace();
    let mut engine = Engine::new().unwrap();
    let before = engine.gpu_stats();
    let initial = workspace.catalog(&engine.resources).unwrap();
    assert_eq!(
        initial.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(),
        [BROKEN, SAVED]
    );
    assert!(
        initial
            .iter()
            .all(|r| r.id.is_none() && r.size.is_none() && !r.dirty)
    );
    assert!(engine.resources.snapshot().is_empty());
    {
        let after = engine.gpu_stats();
        assert_eq!(after.upload_bytes, before.upload_bytes);
        assert_eq!(after.readback_bytes, before.readback_bytes);
    }

    let document = load(
        &mut workspace,
        &mut engine,
        &format!(
            r#"
local before=resources()
assert(#before==2 and before[1].path==[[{BROKEN}]])
assert(not before[1].loaded and before[1].image==nil and before[1].width==nil)
resource([[{MEMORY}]],4,1)
resource([[{SAVED}]])
local current=resources()
assert(#current==3 and current[2].path==[[{SAVED}]] and current[3].path==[[{MEMORY}]])
assert(current[2].loaded and not current[2].dirty and current[2].width==3 and current[2].height==2)
assert(current[3].loaded and current[3].dirty and current[3].width==4 and current[3].height==1)
local canvas=current[2].image
"#
        ),
    );
    engine
        .begin(document.stroke_plan(&engine.resources, 1.0, None).unwrap())
        .unwrap();
    engine
        .feed_path(&[BrushInput {
            position: [0.5, 0.5],
            amount: 1.0,
            ..BrushInput::default()
        }])
        .unwrap();
    assert!(engine.commit().unwrap());

    fs::remove_file(directory.0.join(SAVED)).unwrap();
    let reused = load(
        &mut workspace,
        &mut engine,
        &format!("local canvas=resource([[{SAVED}]])"),
    );
    assert_eq!(reused.target.unwrap(), document.target.unwrap());
    load(
        &mut workspace,
        &mut engine,
        &format!("local canvas=resource([[{MEMORY}]])"),
    );

    assert!(engine.undo().unwrap());
    let undone = engine.render(&document.image).unwrap();
    let catalog = workspace.catalog(&engine.resources).unwrap();
    assert_eq!(catalog[1].path, SAVED);
    assert_eq!(catalog[1].id, Some(document.target.unwrap()));
    assert!(
        !catalog[1].dirty,
        "undo restores the saved version even without its file"
    );
    assert!(engine.redo().unwrap());
    let redone = engine.render(&document.image).unwrap();
    let before = engine.gpu_stats();
    let catalog = workspace.catalog(&engine.resources).unwrap();
    assert!(catalog[1].dirty && catalog[2].dirty);
    assert!(catalog[0].id.is_none());
    {
        let after = engine.gpu_stats();
        assert_eq!(after.upload_bytes, before.upload_bytes);
        assert_eq!(after.readback_bytes, 0);
    }
    assert_eq!(engine.read_frame(&undone).unwrap().pixels, expected.pixels);
    let mut painted = expected;
    painted.pixels[0] = RED;
    assert_eq!(engine.read_frame(&redone).unwrap().pixels, painted.pixels);
}

#[test]
#[ignore = "requires Vulkan"]
fn gpu_discovery_is_metadata_only_and_handles_keep_pixels_resident() {
    catalogue_and_live_identity();
}

#[test]
#[ignore = "requires Vulkan"]
fn failed_candidate_does_not_publish_discovered_or_new_resources() {
    let (directory, expected) = fixture();
    let mut workspace = directory.workspace();
    let mut engine = Engine::new().unwrap();
    let document = load(
        &mut workspace,
        &mut engine,
        &format!("local canvas=resource([[{MEMORY}]],4,1)"),
    );
    let version = engine.resources.get(document.target.unwrap()).unwrap();
    let error = workspace
        .load(
            &mut engine,
            &format!(
                r#"resource("images/discarded.exr",1,1)
resource([[{SAVED}]])
resource("images/missing.exr")"#
            ),
            "glaphica.lua",
        )
        .err()
        .unwrap();
    assert!(error.contains("missing.exr"));
    assert!(Arc::ptr_eq(
        &version,
        &engine.resources.get(document.target.unwrap()).unwrap()
    ));
    assert_eq!(engine.resources.snapshot().len(), 1);
    let catalog = workspace.catalog(&engine.resources).unwrap();
    assert_eq!(catalog.len(), 3);
    assert!(catalog[1].id.is_none());
    assert_eq!(catalog[2].id, Some(document.target.unwrap()));
    let reopened = load(
        &mut workspace,
        &mut engine,
        &format!("local canvas=resource([[{SAVED}]])"),
    );
    let frame = engine.render(&reopened.image).unwrap();
    assert_eq!(engine.read_frame(&frame).unwrap().pixels, expected.pixels);
    assert!(!directory.0.join("images/missing.exr").exists());
}
