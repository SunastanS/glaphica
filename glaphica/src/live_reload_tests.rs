use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

const RED: &str = "1,0,0,1";
const GREEN: &str = "0,1,0,1";
const BLUE: &str = "0,0,1,1";
const CLEAR: &str = "0,0,0,0";

fn source(brush: &str, paper: &str) -> String {
    format!(
        r#"
local canvas = resource("canvas")
local rc = render_ctx {{mode=normal,opacity=1}}
local function stroke(ctx)
    local paint = ctx:resource {{size=ctx.target_size,initial="clear"}}
    ctx.set_target(paint)
    ctx.set_tool(function(input)
        return {{draw_stamp {{pos=input.pos,image=solid(1,1,{{{brush}}}),scale=0.5,render_ctx=rc}}}}
    end)
    ctx.spacing=1
    return series_render {{{{ctx.original,rc}},{{paint,rc}}}}
end
return function(ctx)
    ctx.set_target(canvas)
    ctx.set_tool(stroke)
    return series_render {{{{solid(4,2,{{{paper}}}), rc}},{{canvas,rc}}}}
end
"#
    )
}

struct ScriptFile(PathBuf);

impl ScriptFile {
    fn new(source: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "glaphica-live-reload-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&directory).unwrap();
        let file = Self(directory.join("drawing.lua"));
        std::fs::write(directory.join("glaphica.yaml"), "script:\n  main: drawing.lua\nresources:\n  canvas:\n    solid:\n      size: [4, 2]\n      color: [0, 0, 0, 0]\n").unwrap();
        file.write(source);
        file
    }

    fn write(&self, source: &str) {
        std::fs::write(&self.0, source).unwrap();
    }

    fn app(&self) -> App {
        App::new(&Options {
            workspace: Some(self.0.parent().unwrap().to_owned()),
            ..Options::default()
        })
        .unwrap()
    }
}

impl Drop for ScriptFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
    }
}

fn poll(app: &mut App) {
    app.poll_script(app.script.as_ref().unwrap().deadline);
}

fn press(app: &mut App, x: f32) {
    app.cursor = [
        app.view.offset[0] + x * app.view.scale,
        app.view.offset[1] + 0.5 * app.view.scale,
    ];
    app.left = true;
    app.paint().unwrap();
}

fn release(app: &mut App) {
    app.left = false;
    app.finish().unwrap();
}

fn pixel(app: &mut App, x: i32) -> Color {
    app.update_frame().unwrap();
    app.engine.read_frame(&app.frame).unwrap().get(x, 0)
}

fn edit_transaction() {
    let file = ScriptFile::new(&source(RED, CLEAR));
    let mut app = file.app();
    press(&mut app, 0.5);
    release(&mut app);
    let painted = app
        .engine
        .resources
        .get(app.document.target.unwrap())
        .unwrap();
    let first_graph = app.document.image.clone();

    let next = source(GREEN, BLUE);
    let replacement = file.0.with_extension("lua.saving");
    std::fs::write(&replacement, &next).unwrap();
    std::fs::rename(replacement, &file.0).unwrap();
    poll(&mut app);
    assert!(
        Arc::ptr_eq(&first_graph, &app.document.image),
        "a single observation is not a completed save"
    );
    poll(&mut app);
    assert!(Arc::ptr_eq(
        &painted,
        &app.engine
            .resources
            .get(app.document.target.unwrap())
            .unwrap()
    ));
    assert!(app.engine.undo().unwrap());
    app.refresh().unwrap();
    assert!(app.engine.redo().unwrap());
    let valid_graph = app.document.image.clone();

    file.write("error('broken script')");
    poll(&mut app);
    poll(&mut app);
    assert!(app.script_status.contains("broken script"));
    assert!(app.fatal.is_none());
    assert!(Arc::ptr_eq(&valid_graph, &app.document.image));
    assert!(Arc::ptr_eq(
        &painted,
        &app.engine
            .resources
            .get(app.document.target.unwrap())
            .unwrap()
    ));
    assert_eq!(
        app.engine.resources.snapshot().len(),
        1,
        "failed declarations must not escape the reload transaction"
    );

    std::fs::remove_file(&file.0).unwrap();
    poll(&mut app);
    poll(&mut app);
    assert!(app.script_status.contains("Lua error"));
    assert!(Arc::ptr_eq(&valid_graph, &app.document.image));
    file.write(&next);
    poll(&mut app);
    poll(&mut app);
    assert!(
        app.script_status.contains("Lua updated"),
        "restoring the last valid text must also recover from an I/O error"
    );
    press(&mut app, 1.5);
    release(&mut app);

    let unchanged = app.document.image.clone();
    poll(&mut app);
    poll(&mut app);
    assert!(Arc::ptr_eq(&unchanged, &app.document.image));
    app.key(KeyCode::KeyR).unwrap();
    assert!(
        !Arc::ptr_eq(&unchanged, &app.document.image),
        "R retries even when the file contents have not changed"
    );
    app.update_frame().unwrap();
    {
        let stats = app.engine.gpu_stats();
        assert_eq!(
            stats.readback_bytes, 0,
            "editing, painting and history must stay on the GPU until explicit inspection"
        );
    }
    let result = app.engine.read_frame(&app.frame).unwrap();
    assert_eq!(result.get(0, 0), [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(result.get(1, 0), [0.0, 1.0, 0.0, 1.0]);
    assert_eq!(result.get(3, 0), [0.0, 0.0, 1.0, 1.0]);
}

#[test]
#[ignore = "requires Vulkan"]
fn gpu_saved_scripts_preserve_paint_and_history_without_readback() {
    edit_transaction();
}

#[test]
#[ignore = "requires Vulkan"]
fn edits_during_a_stroke_wait_and_only_the_latest_version_survives_commit_or_cancel() {
    let file = ScriptFile::new(&source(RED, CLEAR));
    let mut app = file.app();
    let initial_graph = app.document.image.clone();
    press(&mut app, 0.5);
    file.write("error('unfinished save')");
    poll(&mut app);
    poll(&mut app);
    assert!(app.engine.is_active());
    assert!(!app.script_status.contains("Lua error"));
    file.write(&source(BLUE, CLEAR));
    poll(&mut app);
    poll(&mut app);
    file.write(&source(GREEN, CLEAR));
    poll(&mut app);
    assert!(Arc::ptr_eq(&initial_graph, &app.document.image));
    release(&mut app);
    poll(&mut app);
    assert!(!Arc::ptr_eq(&initial_graph, &app.document.image));
    assert_eq!(pixel(&mut app, 0), [1.0, 0.0, 0.0, 1.0]);

    press(&mut app, 1.5);
    assert_eq!(pixel(&mut app, 1), [0.0, 1.0, 0.0, 1.0]);
    let green_graph = app.document.image.clone();
    file.write(&source(BLUE, CLEAR));
    poll(&mut app);
    poll(&mut app);
    assert!(Arc::ptr_eq(&green_graph, &app.document.image));
    app.key(KeyCode::Escape).unwrap();
    poll(&mut app);
    assert!(!app.engine.is_active());
    assert_eq!(pixel(&mut app, 1), [0.0; 4]);
    press(&mut app, 2.5);
    release(&mut app);
    assert_eq!(pixel(&mut app, 0), [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(pixel(&mut app, 2), [0.0, 0.0, 1.0, 1.0]);
    assert!(app.engine.undo().unwrap());
    app.refresh().unwrap();
    assert_eq!(pixel(&mut app, 0), [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(pixel(&mut app, 2), [0.0; 4]);
}

#[test]
#[ignore = "requires Vulkan"]
fn queued_workspace_save_waits_for_commit_or_cancel_and_does_not_rewrite_lua() {
    let script = source(RED, CLEAR);
    let file = ScriptFile::new(&script);
    let images = file.0.parent().unwrap().join("images");
    let mut app = file.app();
    app.modifiers = ModifiersState::CONTROL;
    press(&mut app, 0.5);
    app.key(KeyCode::KeyS).unwrap();
    assert!(
        !images.exists(),
        "a save during painting must wait for the stroke boundary"
    );
    release(&mut app);
    app.flush_save().unwrap();
    let image = std::fs::read_dir(images)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let committed = std::fs::read(&image).unwrap();

    press(&mut app, 1.5);
    app.key(KeyCode::KeyS).unwrap();
    app.key(KeyCode::Escape).unwrap();
    app.flush_save().unwrap();
    assert_eq!(std::fs::read(&image).unwrap(), committed);
    assert_eq!(std::fs::read_to_string(&file.0).unwrap(), script);

    drop(app);
    let mut reopened = file.app();
    assert_eq!(pixel(&mut reopened, 0), [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(pixel(&mut reopened, 1), [0.0; 4]);
}

#[test]
#[ignore = "requires Vulkan"]
fn listing_resources_during_painting_preserves_the_stroke_and_prints_reusable_lua() {
    let file = ScriptFile::new(&source(RED, CLEAR));
    let mut app = file.app();
    let committed = app
        .engine
        .resources
        .get(app.document.target.unwrap())
        .unwrap();
    press(&mut app, 0.5);
    app.key(KeyCode::KeyL).unwrap();
    assert!(app.engine.is_active());
    assert!(Arc::ptr_eq(
        &committed,
        &app.engine
            .resources
            .get(app.document.target.unwrap())
            .unwrap()
    ));
    release(&mut app);
    assert_eq!(pixel(&mut app, 0), [1.0, 0.0, 0.0, 1.0]);

    let path = "images/颜料\"'\\\n\t\u{0085}123.exr";
    let mut resources = glaphica_render::storage::ResourceStore::default();
    let id = resources.resource(path, 1, 1).unwrap();
    let source = format!(
        "local r = {}; return function(ctx) ctx.set_target(r); ctx.set_tool(function() end); return r end",
        resource_reference(path)
    );
    let document = Document::load(&source, "quoted-path", &mut resources).unwrap();
    assert_eq!(document.target, Some(id));
}
