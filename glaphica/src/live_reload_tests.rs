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
local canvas = resource("images/canvas.exr", 4, 2)
return {{
    image = over(solid(4, 2, {{{paper}}}), canvas),
    edit = {{resource = canvas, path = {{2}}}},
    on_stroke = function(ctx)
        local paint = ctx.temporary()
        local draw = ctx.stamp{{target=paint, image=solid(1, 1, {{{brush}}}), radius=0.5}}
        return {{
            draft = over(ctx.original, paint),
            program = {{spacing=1, on_dab=function(input) draw{{amount=input.amount}} end}},
        }}
    end,
}}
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
        file.write(source);
        file
    }

    fn write(&self, source: &str) {
        std::fs::write(&self.0, source).unwrap();
    }

    fn app(&self, cpu: bool) -> App {
        App::new(&Options {
            script: Some(self.0.clone()),
            cpu,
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

fn edit_transaction(cpu: bool) {
    let file = ScriptFile::new(&source(RED, CLEAR));
    let mut app = file.app(cpu);
    press(&mut app, 0.5);
    release(&mut app);
    let painted = app.engine.resources.get(app.document.target).unwrap();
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
    if cpu {
        assert_eq!(pixel(&mut app, 0), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(pixel(&mut app, 3), [0.0, 0.0, 1.0, 1.0]);
    }
    assert!(Arc::ptr_eq(
        &painted,
        &app.engine.resources.get(app.document.target).unwrap()
    ));
    assert!(app.engine.undo().unwrap());
    app.refresh().unwrap();
    if cpu {
        assert_eq!(pixel(&mut app, 0), [0.0, 0.0, 1.0, 1.0]);
    }
    assert!(app.engine.redo().unwrap());
    let valid_graph = app.document.image.clone();

    file.write("resource('images/discarded.exr', 1, 1); error('broken script')");
    poll(&mut app);
    poll(&mut app);
    assert!(app.script_status.contains("broken script"));
    assert!(app.fatal.is_none());
    assert!(Arc::ptr_eq(&valid_graph, &app.document.image));
    assert!(Arc::ptr_eq(
        &painted,
        &app.engine.resources.get(app.document.target).unwrap()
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
    if let Some(stats) = app.engine.gpu_stats() {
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
fn saved_scripts_replace_the_live_document_without_losing_paint_or_history() {
    edit_transaction(true);
}

#[test]
#[ignore = "requires Vulkan"]
fn gpu_saved_scripts_preserve_paint_and_history_without_readback() {
    edit_transaction(false);
}

#[test]
fn edits_during_a_stroke_wait_and_only_the_latest_version_survives_commit_or_cancel() {
    let file = ScriptFile::new(&source(RED, CLEAR));
    let mut app = file.app(true);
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
fn queued_workspace_save_waits_for_commit_or_cancel_and_does_not_rewrite_lua() {
    let script = source(RED, CLEAR);
    let file = ScriptFile::new(&script);
    let image = file.0.parent().unwrap().join("images/canvas.exr");
    let mut app = file.app(true);
    app.modifiers = ModifiersState::CONTROL;
    press(&mut app, 0.5);
    app.key(KeyCode::KeyS).unwrap();
    assert!(
        !image.exists(),
        "a save during painting must wait for the stroke boundary"
    );
    release(&mut app);
    app.flush_save().unwrap();
    let committed = std::fs::read(&image).unwrap();

    press(&mut app, 1.5);
    app.key(KeyCode::KeyS).unwrap();
    app.key(KeyCode::Escape).unwrap();
    app.flush_save().unwrap();
    assert_eq!(std::fs::read(&image).unwrap(), committed);
    assert_eq!(std::fs::read_to_string(&file.0).unwrap(), script);

    let mut reopened = file.app(true);
    assert_eq!(pixel(&mut reopened, 0), [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(pixel(&mut reopened, 1), [0.0; 4]);
}

#[test]
fn listing_resources_during_painting_preserves_the_stroke_and_prints_reusable_lua() {
    let file = ScriptFile::new(&source(RED, CLEAR));
    let mut app = file.app(true);
    let committed = app.engine.resources.get(app.document.target).unwrap();
    press(&mut app, 0.5);
    app.key(KeyCode::KeyL).unwrap();
    assert!(app.engine.is_active());
    assert!(Arc::ptr_eq(
        &committed,
        &app.engine.resources.get(app.document.target).unwrap()
    ));
    release(&mut app);
    assert_eq!(pixel(&mut app, 0), [1.0, 0.0, 0.0, 1.0]);

    let path = "images/颜料\"'\\\n\t\u{0085}123.exr";
    let lua = mlua::Lua::new();
    lua.globals()
        .set(
            "resource",
            lua.create_function(|_, value: String| Ok(value)).unwrap(),
        )
        .unwrap();
    assert_eq!(
        lua.load(resource_reference(path)).eval::<String>().unwrap(),
        path
    );
}
