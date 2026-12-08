use glaphica::{
    interface::{Action, Panel},
    rig::{Part, Pose},
    studio::{Mode, Studio},
    workspace::Workspace,
};
use glaphica_lua::Document;
mod commands;
mod display;
mod overlay;
mod puppet_app;
mod renderer;

#[cfg(test)]
mod live_reload_tests;

use std::{
    os::unix::net::UnixDatagram,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use glaphica_render::{
    geometry::{self, Point},
    gpu::GpuImage,
    storage::Color,
    stroke::{BrushInput, Engine},
};
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalSize,
    event::{
        ButtonSource, DeviceId, ElementState, MouseButton, MouseScrollDelta, PointerKind,
        PointerSource, TabletToolButton, WindowEvent,
    },
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, run_on_demand::EventLoopExtRunOnDemand},
    keyboard::{KeyCode, ModifiersState, PhysicalKey},
    window::{WindowAttributes, WindowId},
};

use display::View;
use renderer::Renderer;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const SCRIPT_POLL_INTERVAL: Duration = Duration::from_millis(250);
const PALETTE: [Color; 4] = [
    [0.03, 0.35, 0.62, 1.0],
    [0.95, 0.21, 0.08, 1.0],
    [0.12, 0.58, 0.32, 1.0],
    [0.12, 0.09, 0.18, 1.0],
];

#[derive(Default)]
struct Options {
    workspace: Option<PathBuf>,
    output: Option<PathBuf>,
    demo: bool,
    smoke: bool,
    stats: bool,
    save: bool,
    new_puppet: bool,
    size: Option<[u32; 2]>,
    pose: Option<Pose>,
}

fn install_panel_font(gui: &egui::Context) -> Result<()> {
    let font = std::process::Command::new("fc-match")
        .args(["--format", "%{index}\n%{file}", "sans-serif"])
        .output()?;
    let descriptor = std::str::from_utf8(&font.stdout)?;
    let (index, path) = descriptor
        .split_once('\n')
        .ok_or("Fontconfig found no UI font")?;
    let mut data = egui::FontData::from_owned(std::fs::read(path)?);
    data.index = index.parse()?;
    let mut fonts = egui::FontDefinitions::empty();
    fonts.font_data.insert("system".into(), data.into());
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts.families.insert(family, vec!["system".into()]);
    }
    gui.set_fonts(fonts);
    Ok(())
}

struct WatchedScript {
    observed: std::result::Result<String, String>,
    pending: bool,
    deadline: Instant,
}

impl WatchedScript {
    fn new(source: String) -> Self {
        Self {
            observed: Ok(source),
            pending: false,
            deadline: Instant::now() + SCRIPT_POLL_INTERVAL,
        }
    }

    fn poll(
        &mut self,
        read: impl FnOnce() -> std::result::Result<String, String>,
        now: Instant,
        can_apply: bool,
    ) -> Option<std::result::Result<String, String>> {
        if now < self.deadline {
            return None;
        }
        self.deadline = now + SCRIPT_POLL_INTERVAL;
        let observed = read();
        if observed != self.observed {
            self.observed = observed;
            self.pending = true;
        } else if self.pending && can_apply {
            // Two equal reads avoid applying the truncate/write phase of an editor save.
            self.pending = false;
            return Some(self.observed.clone());
        }
        None
    }

    fn read_now(&mut self, workspace: &Workspace) -> std::result::Result<String, String> {
        self.observed = workspace.read();
        self.pending = false;
        self.observed.clone()
    }
}

fn main() -> Result<()> {
    let mut options = Options::default();
    let mut args = std::env::args().skip(1);
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--workspace" if options.workspace.is_none() => {
                options.workspace = Some(args.next().ok_or("--workspace needs a directory")?.into())
            }
            "write" | "read" => {
                let name = args.next().ok_or("read/write needs a resource name")?;
                if args.next().is_some() {
                    return Err("read/write takes one resource name".into());
                }
                let root = options
                    .workspace
                    .clone()
                    .unwrap_or(std::env::current_dir()?)
                    .canonicalize()?;
                println!("{}", commands::send(&root, &argument, &name)?);
                return Ok(());
            }
            "list-resources" | "create-resource" | "delete-resource" => {
                let root = options
                    .workspace
                    .clone()
                    .unwrap_or(std::env::current_dir()?);
                let workspace = Workspace::new(root)?;
                match argument.as_str() {
                    "list-resources" => {
                        if args.next().is_some() {
                            return Err("list-resources takes no arguments".into());
                        }
                        workspace.list_resources()?;
                    }
                    "delete-resource" => {
                        let name = args.next().ok_or("delete-resource needs a name")?;
                        if args.next().is_some() {
                            return Err("delete-resource takes one name".into());
                        }
                        workspace.delete_resource(&name)?;
                    }
                    _ => {
                        let name = args.next().ok_or("create-resource needs a name")?;
                        let (mut width, mut height) = (None, None);
                        let mut color = [0.0; 4];
                        while let Some(flag) = args.next() {
                            let value =
                                args.next().ok_or_else(|| format!("{flag} needs a value"))?;
                            match flag.as_str() {
                                "--width" => width = Some(value.parse()?),
                                "--height" => height = Some(value.parse()?),
                                "--color" => {
                                    color = value
                                        .split(',')
                                        .map(str::parse)
                                        .collect::<std::result::Result<Vec<f32>, _>>()?
                                        .try_into()
                                        .map_err(|_| "--color needs r,g,b,a")?
                                }
                                _ => return Err(format!("unknown resource option: {flag}").into()),
                            }
                        }
                        workspace.create_resource(
                            name,
                            [
                                width.ok_or("--width is required")?,
                                height.ok_or("--height is required")?,
                            ],
                            color,
                        )?;
                    }
                }
                return Ok(());
            }
            "--new-puppet" if options.workspace.is_none() => {
                options.workspace = Some(
                    args.next()
                        .ok_or("--new-puppet needs an empty or new directory")?
                        .into(),
                );
                options.new_puppet = true;
            }
            "--size" => {
                let value = args.next().ok_or("--size needs WIDTHxHEIGHT")?;
                let (w, h) = value.split_once('x').ok_or("--size needs WIDTHxHEIGHT")?;
                options.size = Some([w.parse()?, h.parse()?]);
            }
            "--pose" => {
                let value = args.next().ok_or("--pose needs blink,yaw,pitch")?;
                let values = value
                    .split(',')
                    .map(str::parse::<f32>)
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                let [blink, yaw, pitch] = values
                    .try_into()
                    .map_err(|_| "--pose needs blink,yaw,pitch")?;
                options.pose = Some(Pose { blink, yaw, pitch });
            }
            "--headless" => {
                options.output = Some(
                    args.next()
                        .ok_or("--headless needs an output.ppm path")?
                        .into(),
                )
            }
            "--demo" => options.demo = true,
            "--stats" => options.stats = true,
            "--save" => options.save = true,
            "--smoke-test" => options.smoke = true,
            "--help" | "-h" => {
                println!(
                    "Glaphica [directory | --workspace directory | --new-puppet directory] [--size WIDTHxHEIGHT] [--pose blink,yaw,pitch] [--demo] [--headless output.png|output.ppm [--save]] [--smoke-test] [--stats]\n\
                    Puppet studio: paint materials, edit open/closed meshes, preview 3D yaw/pitch. Ctrl+S saves model and textures.\n\
                    Drag: paint | Middle drag: pan | Wheel: zoom | F: fit\n\
                    Esc: cancel | Ctrl+Z / Ctrl+Shift+Z / Ctrl+Y: history\n\
                    1-4: color | [ ]: size | R: reload Lua | Ctrl+S: save | Space: playback | S: export pose PNG (legacy: PPM)\n\
                    Opens the workspace in glaphica.yaml. From the source tree the default is Lumen. --new-puppet creates an editable studio project in an empty directory.\n\
                    Glaphica directory list-resources | create-resource name --width W --height H [--color r,g,b,a] | delete-resource name | write name | read name"
                );
                return Ok(());
            }
            _ if !argument.starts_with('-') && options.workspace.is_none() => {
                options.workspace = Some(argument.into());
            }
            _ => return Err(format!("unknown argument: {argument}").into()),
        }
    }
    if options.size.is_some() && !options.new_puppet {
        return Err("--size is for --new-puppet projects".into());
    }
    if options.workspace.is_none() && !Path::new("glaphica.yaml").exists() {
        for candidate in ["glaphica/examples/lumen", "examples/lumen"] {
            if Path::new(candidate).join("glaphica.yaml").is_file() {
                options.workspace = Some(candidate.into());
                break;
            }
        }
    }
    if options.smoke && options.output.is_some() {
        return Err("--smoke-test requires a window; do not combine it with --headless".into());
    }
    if options.save && options.output.is_none() {
        return Err("--save requires --headless; use Ctrl+S in the GUI".into());
    }
    if let Some(pose) = options.pose {
        pose.validate()?;
    }
    if let Some(output) = &options.output
        && !output
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png") || ext.eq_ignore_ascii_case("ppm"))
    {
        return Err("headless output must end in .png or .ppm".into());
    }
    let mut app = App::new(&options)?;
    if options.demo && !options.smoke {
        demo(&mut app.engine, &app.document)?;
        app.refresh()?;
    }
    if let Some(output) = options.output {
        let png = output
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"));
        app.update_frame()?;
        if png
            && let Ok(relative) = std::path::absolute(&output)?.strip_prefix(app.workspace.root())
        {
            app.workspace.export_pose_png(
                &app.engine,
                &app.frame,
                relative
                    .to_str()
                    .ok_or("PNG output filename is not UTF-8")?,
            )?;
        } else {
            display::export(&app.engine.read_frame(&app.frame)?, &output)?;
        }
        if options.save {
            app.save_workspace()?;
        }
        println!("Exported {}", output.display());
        if options.stats {
            eprintln!("GPU stats: {:?}", app.engine.gpu_stats());
        }
        return Ok(());
    }
    EventLoop::new()?.run_app_on_demand(&mut app)?;
    if options.stats {
        eprintln!("GPU stats: {:?}", app.engine.gpu_stats());
    }
    if let Some(error) = app.fatal {
        return Err(error.into());
    }
    if options.smoke && !app.smoke_complete {
        return Err("Vulkan smoke test ended before painting and resize completed".into());
    }
    Ok(())
}

fn resource_reference(path: &str) -> String {
    let mut reference = String::from("resource(\"");
    for character in path.chars() {
        match character {
            '\\' | '"' => {
                reference.push('\\');
                reference.push(character);
            }
            character if character.is_control() => {
                for byte in character.encode_utf8(&mut [0; 4]).bytes() {
                    reference.push_str(&format!("\\{byte:03}"));
                }
            }
            _ => reference.push(character),
        }
    }
    reference.push_str("\")");
    reference
}

fn demo(engine: &mut Engine, document: &Document) -> std::result::Result<(), String> {
    let target_id = document.target.ok_or("select a document target first")?;
    let target = engine.resources.get(target_id)?;
    let (width, height) = (target.width as f32, target.height as f32);
    for (line, color) in PALETTE[..3].iter().enumerate() {
        let before = engine.resources.get(target_id)?;
        let plan = document.stroke_plan(&engine.resources, 1.0, Some(*color))?;
        engine.begin(plan)?;
        let inputs: Vec<_> = (0..=96)
            .map(|step| {
                let t = step as f32 / 96.0;
                BrushInput {
                    position: [
                        (0.13 + 0.74 * t) * width,
                        (0.25
                            + line as f32 * 0.24
                            + 0.06 * (t * std::f32::consts::TAU * 1.5).sin())
                            * height,
                    ],
                    amount: 1.0,
                    ..BrushInput::default()
                }
            })
            .collect();
        engine.feed_path(&inputs)?;
        if !engine.commit()? {
            return Err("demo stroke did not change the target resource".into());
        }
        let after = engine.resources.get(target_id)?;
        if !engine.undo()? || engine.resources.get(target_id)? != before {
            return Err("demo undo did not restore the previous resource version".into());
        }
        if !engine.redo()? || engine.resources.get(target_id)? != after {
            return Err("demo redo did not restore the committed resource version".into());
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum EditKind {
    Ink,
    Rig,
}

struct App {
    engine: Engine,
    studio: Option<Studio>,
    active_source: String,
    history: Vec<EditKind>,
    history_pos: usize,
    orbit: Option<(Point, Studio)>,
    tool_base: Option<Studio>,
    play_start: Option<Instant>,
    play_next: Option<Instant>,
    document: Document,
    workspace: Workspace,
    commands: Option<UnixDatagram>,
    save_pending: bool,
    script: Option<WatchedScript>,
    script_status: String,
    panel: Option<Panel>,
    previous_panel: Option<Panel>,
    gui: egui::Context,
    gui_input: egui::RawInput,
    panel_right: f32,
    panel_drag: bool,
    scalar_gesture: bool,
    close_prompt: bool,
    gui_repaint: Option<Instant>,
    gui_start: Instant,
    ui_script: Option<WatchedScript>,
    frame: GpuImage,
    frame_dirty: bool,
    view: View,
    renderer: Option<Renderer>,
    cursor: Point,
    pressure: Option<f32>,
    pointer: Option<(Option<DeviceId>, PointerKind)>,
    previous_sample: Option<(Instant, Option<f32>)>,
    modifiers: ModifiersState,
    left: bool,
    middle: bool,
    previous_document: Option<Point>,
    previous_resource: Option<Point>,
    started: Option<Instant>,
    timer: Option<Instant>,
    tick_index: u64,
    radius_scale: f32,
    color: Option<Color>,
    status: String,
    smoke: bool,
    smoke_complete: bool,
    frames: u32,
    watchdog: Instant,
    fatal: Option<String>,
}

impl App {
    fn new(options: &Options) -> Result<Self> {
        let root = options
            .workspace
            .clone()
            .unwrap_or(std::env::current_dir()?);
        if options.new_puppet {
            Workspace::init_puppet(&root, options.size.unwrap_or([384, 384]))?;
        }
        let mut workspace = Workspace::new(root)?;
        workspace.claim()?;
        let source = workspace.read()?;
        let mut studio = workspace.read_rig()?.map(Studio::new);
        if let Some(pose) = options.pose {
            studio
                .as_mut()
                .ok_or("--pose requires a puppet workspace")?
                .set_pose(pose)?;
        }
        let mut engine = Engine::new()?;
        eprintln!("Glaphica backend: {}", engine.backend_name());
        let (mut document, frame) =
            workspace.load_with_rig(&mut engine, &source, studio.as_ref().map(|s| &s.rig))?;
        if let Some(s) = &mut studio {
            Self::bind_studio(&mut document, &engine, s)?;
        }
        let color = studio.as_ref().map(|_| [0.048, 0.027, 0.074, 1.0]);
        let commands = if options.output.is_none() {
            Some(commands::listen(workspace.root())?)
        } else {
            None
        };
        let view = View::fit(1100, 800, frame.dimensions());
        let script = options.output.is_none().then(|| {
            eprintln!(
                "Watching Lua entry in {} — configuration is owned by this session",
                workspace.root().display()
            );
            WatchedScript::new(source.clone())
        });
        let gui = egui::Context::default();
        let mut panel = None;
        let mut ui_script = None;
        if options.output.is_none() {
            install_panel_font(&gui)?;
            let source = workspace.ui_source();
            match source
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|text| Panel::load(text).map_err(|e| e.to_string()))
            {
                Ok(instance) => panel = Some(instance),
                Err(error) => eprintln!("Glaphica UI: {error}"),
            }
            if workspace.has_ui_script() {
                ui_script = Some(WatchedScript {
                    observed: source,
                    pending: false,
                    deadline: Instant::now() + SCRIPT_POLL_INTERVAL,
                });
            }
        }
        let app = Self {
            engine,
            studio,
            active_source: source,
            history: Vec::new(),
            history_pos: 0,
            orbit: None,
            tool_base: None,
            play_start: None,
            play_next: None,
            document,
            workspace,
            commands,
            save_pending: false,
            script,
            panel,
            previous_panel: None,
            gui,
            gui_input: egui::RawInput::default(),
            panel_right: 0.0,
            panel_drag: false,
            scalar_gesture: false,
            close_prompt: false,
            gui_repaint: None,
            gui_start: Instant::now(),
            ui_script,
            script_status: "Watching · save to update".into(),
            frame,
            frame_dirty: false,
            view,
            renderer: None,
            cursor: [0.0; 2],
            pressure: None,
            pointer: None,
            previous_sample: None,
            modifiers: ModifiersState::empty(),
            left: false,
            middle: false,
            previous_document: None,
            previous_resource: None,
            started: None,
            timer: None,
            tick_index: 0,
            radius_scale: 1.0,
            color,
            status: "Ready".into(),
            smoke: options.smoke,
            smoke_complete: false,
            frames: 0,
            watchdog: Instant::now() + Duration::from_secs(15),
            fatal: None,
        };
        app.print_resources();
        Ok(app)
    }

    fn panel_event(&mut self, event: &WindowEvent) -> bool {
        let Some(renderer) = &self.renderer else {
            return false;
        };
        if self.panel.is_none() {
            return false;
        }
        let scale = renderer.window().scale_factor() as f32 * self.gui.zoom_factor();
        let modifiers = egui::Modifiers {
            ctrl: self.modifiers.control_key(),
            command: self.modifiers.control_key(),
            alt: self.modifiers.alt_key(),
            shift: self.modifiers.shift_key(),
            ..Default::default()
        };
        let events = &mut self.gui_input.events;
        let canvas_drag = self.left || self.middle;
        let consumed = match event {
            WindowEvent::PointerMoved { position, .. } if !canvas_drag => {
                let pos = egui::pos2(position.x as f32, position.y as f32) / scale;
                events.push(egui::Event::PointerMoved(pos));
                if pos.x < self.panel_right || self.panel_drag {
                    self.cursor = [position.x as f32, position.y as f32];
                }
                pos.x < self.panel_right || self.panel_drag
            }
            WindowEvent::PointerButton {
                position,
                button,
                state,
                ..
            } if !canvas_drag => {
                let pos = egui::pos2(position.x as f32, position.y as f32) / scale;
                let over = pos.x < self.panel_right;
                let pressed = *state == ElementState::Pressed;
                if !over && !self.panel_drag && pressed {
                    self.gui.memory_mut(|m| {
                        if let Some(id) = m.focused() {
                            m.surrender_focus(id)
                        }
                    });
                }
                let primary = matches!(
                    button,
                    ButtonSource::Mouse(MouseButton::Left)
                        | ButtonSource::TabletTool {
                            button: TabletToolButton::Contact,
                            ..
                        }
                );
                if primary && (over || self.panel_drag) {
                    events.push(egui::Event::PointerMoved(pos));
                    events.push(egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers,
                    });
                    self.panel_drag = pressed;
                    if pressed {
                        self.scalar_gesture = false;
                    }
                    true
                } else {
                    over
                }
            }
            WindowEvent::MouseWheel { delta, .. }
                if !canvas_drag && self.cursor[0] / scale < self.panel_right =>
            {
                let (unit, delta) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => {
                        (egui::MouseWheelUnit::Line, egui::vec2(*x, *y))
                    }
                    MouseScrollDelta::PixelDelta(p) => (
                        egui::MouseWheelUnit::Point,
                        egui::vec2(p.x as f32, p.y as f32) / scale,
                    ),
                    _ => return true,
                };
                events.push(egui::Event::MouseWheel {
                    unit,
                    delta,
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers,
                });
                true
            }
            WindowEvent::KeyboardInput { event, .. }
                if self.gui.egui_wants_keyboard_input()
                    && !(modifiers.command
                        && event.physical_key == PhysicalKey::Code(KeyCode::KeyS)) =>
            {
                use winit::keyboard::Key;
                let key = match &event.logical_key {
                    Key::Character(text) => egui::Key::from_name(text),
                    Key::Named(key) => egui::Key::from_name(&format!("{key:?}")),
                    _ => None,
                };
                let pressed = event.state == ElementState::Pressed;
                if let Some(key) = key {
                    events.push(egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat: event.repeat,
                        modifiers,
                    });
                }
                if pressed
                    && !modifiers.command
                    && let Some(text) = &event.text
                    && !text.chars().any(char::is_control)
                {
                    events.push(egui::Event::Text(text.to_string()));
                }
                true
            }
            WindowEvent::PointerLeft { .. } => {
                events.push(egui::Event::PointerGone);
                false
            }
            WindowEvent::Focused(focus) => {
                self.gui_input.focused = *focus;
                events.push(egui::Event::WindowFocused(*focus));
                if !focus {
                    self.panel_drag = false;
                }
                false
            }
            _ => return false,
        };
        renderer.window().request_redraw();
        consumed
    }

    fn print_resources(&self) {
        eprintln!("Glaphica resources — committed state; L in the window lists again:");
        eprintln!("  {:<12} {:<14} Lua reference", "State", "Size");
        for entry in self.workspace.catalog(&self.engine.resources) {
            let state = if entry.dirty { "unsaved" } else { "saved" };
            let (width, height) = entry.size;
            let size = format!("{width} x {height}");
            eprintln!(
                "  {state:<12} {size:<14} {}",
                resource_reference(&entry.name)
            );
        }
    }

    fn refresh(&mut self) -> std::result::Result<(), String> {
        self.frame_dirty = true;
        self.redraw();
        Ok(())
    }

    fn update_frame(&mut self) -> std::result::Result<(), String> {
        if self.frame_dirty {
            self.frame = self.engine.render(&self.document.image)?;
            self.frame_dirty = false;
        }
        Ok(())
    }

    fn redraw(&self) {
        if let Some(renderer) = &self.renderer {
            let script = self.workspace.root().display();
            let unsaved = if self.workspace.is_dirty(&self.engine.resources)
                || self.studio.as_ref().is_some_and(|s| s.is_dirty())
            {
                " • unsaved"
            } else {
                ""
            };
            renderer.window().set_title(&format!(
                "Glaphica — {}{} | {} | {} | {} | Brush ×{:.2} | {}",
                script,
                unsaved,
                self.script_status,
                self.status,
                self.engine.backend_name(),
                self.radius_scale,
                "1–4 color · [ ] size · Ctrl+Z undo · Ctrl+S save · R retry · L resources · S export",
            ));
            renderer.window().request_redraw();
        }
    }

    fn break_input(&mut self) {
        self.engine.break_path();
        self.previous_document = None;
        self.previous_sample = None;
        self.previous_resource = None;
    }

    fn pause_input(&mut self) -> std::result::Result<(), String> {
        let changed = self.tick()?;
        self.break_input();
        if changed { self.refresh() } else { Ok(()) }
    }

    fn reset_input(&mut self) {
        self.pointer = None;
        self.break_input();
        self.started = None;
        self.timer = None;
        self.tick_index = 0;
    }

    fn tick(&mut self) -> std::result::Result<bool, String> {
        let Some(started) = self.started else {
            return Ok(false);
        };
        let time = started.elapsed().as_secs_f64();
        let index = self
            .engine
            .active_interval()
            .map(|interval| (time / interval + 1e-9).floor() as u64)
            .unwrap_or(0);
        self.engine.tick(time)?;
        let changed = index != self.tick_index && self.previous_resource.is_some();
        self.tick_index = index;
        Ok(changed)
    }

    fn paint(&mut self) -> std::result::Result<(), String> {
        if self
            .studio
            .as_ref()
            .is_some_and(|s| !s.selected_part().is_some_and(|p| p.visible))
        {
            self.status = "Select a visible part to paint".into();
            self.redraw();
            return Ok(());
        }
        if !self.document.is_ready() {
            self.status = "Select a target and tool before drawing".into();
            return Ok(());
        }
        let point = self.view.document_point(self.cursor);
        let now = Instant::now();
        let pressure = self.pressure;
        let previous_pressure = self.previous_sample.and_then(|(_, pressure)| pressure);
        let speed = self.previous_sample.zip(self.previous_document).map_or(
            0.0,
            |((time, _), previous)| {
                let dt = now.duration_since(time).as_secs_f64();
                if dt == 0.0 {
                    0.0
                } else {
                    (f64::from(point[0] - previous[0]).hypot(f64::from(point[1] - previous[1]))
                        / dt) as f32
                }
            },
        );
        let sample = |position, t: f64| BrushInput {
            position,
            pressure: if t == 1.0 {
                pressure
            } else {
                previous_pressure
                    .zip(pressure)
                    .map(|(a, b)| a + (b - a) * t as f32)
            },
            speed,
            ..BrushInput::default()
        };
        if !self.engine.is_active() {
            let Some(mapped) = self.document.mapping.map(point) else {
                return Ok(());
            };
            let color = self.color.map(|[r, g, b, a]| [r * a, g * a, b * a, a]);
            self.engine.begin(self.document.stroke_plan(
                &self.engine.resources,
                self.radius_scale,
                color,
            )?)?;
            self.started = Some(Instant::now());
            self.timer = self
                .engine
                .active_interval()
                .map(|_| Instant::now() + Duration::from_millis(16));
            self.tick_index = 0;
            self.engine.feed_path(&[sample(mapped, 1.0)])?;
            self.previous_resource = Some(mapped);
            self.status = "Painting".into();
        } else {
            self.tick()?;
            let paths = self
                .previous_document
                .map(|previous| geometry::map_path(previous, point, &self.document.maps, sample))
                .unwrap_or_else(|| {
                    self.document
                        .mapping
                        .map(point)
                        .map(|p| vec![vec![sample(p, 1.0)]])
                        .unwrap_or_default()
                });
            if paths.is_empty() {
                self.engine.break_path();
                self.previous_resource = None;
            }
            for (index, path) in paths.iter().enumerate() {
                let reconnect = self.previous_resource.is_some_and(|previous| {
                    (previous[0] - path[0].position[0]).abs() < 1e-4
                        && (previous[1] - path[0].position[1]).abs() < 1e-4
                });
                if index > 0 || !reconnect {
                    self.engine.break_path();
                }
                self.engine.feed_path(path)?;
                self.previous_resource = path.last().map(|input| input.position);
            }
            match self.document.mapping.map(point) {
                None => {
                    self.engine.break_path();
                    self.previous_resource = None;
                }
                Some(mapped) => {
                    let same = self.previous_resource.is_some_and(|previous| {
                        (previous[0] - mapped[0]).abs() < 1e-4
                            && (previous[1] - mapped[1]).abs() < 1e-4
                    });
                    if !same {
                        self.engine.break_path();
                        self.engine.feed_path(&[sample(mapped, 1.0)])?;
                        self.previous_resource = Some(mapped);
                    }
                }
            }
        }
        self.previous_document = Some(point);
        self.previous_sample = Some((now, pressure));
        self.refresh()
    }

    fn finish(&mut self) -> std::result::Result<(), String> {
        if self.tool_base.is_some() {
            self.tool_event("end")?;
            let base = self.tool_base.take().unwrap();
            let studio = self.studio.as_mut().unwrap();
            if studio.squash_edits(&base) {
                self.remember(EditKind::Rig);
            }
            self.redraw();
        }
        if let Some((_, base)) = self.orbit.take()
            && self
                .studio
                .as_ref()
                .is_some_and(|s| s.rig.pose != base.rig.pose)
        {
            self.remember(EditKind::Rig);
        }
        if let Some(studio) = self.studio.as_mut().filter(|s| s.is_dragging()) {
            if studio.end_drag() {
                self.remember(EditKind::Rig);
                self.status = "Keyform edited".into();
            }
            self.redraw();
        }
        if self.engine.is_active() {
            self.tick()?;
            if self.engine.commit()? {
                self.remember(EditKind::Ink);
            }
            self.status = "Stroke committed".into();
            self.refresh()?;
        }
        self.reset_input();
        Ok(())
    }

    fn edit_error(&mut self, error: String) {
        eprintln!("Glaphica: {error}");
        let _ = self.cancel_gesture();
        self.play_start = None;
        self.play_next = None;
        if let Some(mut next) = self.studio.clone().filter(|s| s.playing) {
            next.set_playing(false);
            let _ = self.publish_studio(next);
        }
        self.status = error;
        self.frame_dirty = true;
        self.redraw();
    }

    fn fatal(&mut self, event_loop: &dyn ActiveEventLoop, error: impl ToString) {
        self.fatal = Some(error.to_string());
        event_loop.exit();
    }

    fn apply_script(&mut self, source: &str) -> std::result::Result<(), String> {
        if self.studio.is_some() {
            self.reload_puppet(source)?;
        } else {
            (self.document, self.frame) = self.workspace.load(&mut self.engine, source)?;
        }
        self.active_source = source.to_owned();
        self.frame_dirty = false;
        self.break_input();
        Ok(())
    }

    fn script_result(&mut self, source: std::result::Result<String, String>) {
        match source.and_then(|source| self.apply_script(&source)) {
            Ok(()) => {
                self.script_status = "Lua updated · watching".into();
                eprintln!("Glaphica: Lua updated");
                self.print_resources();
            }
            Err(error) => {
                eprintln!("Glaphica: script update failed; keeping the previous document\n{error}");
                self.script_status = format!(
                    "Lua error: {} · previous version active",
                    error.lines().next().unwrap_or(&error)
                );
            }
        }
        self.redraw();
    }

    fn poll_commands(&mut self) {
        let mut buffer = [0; 8192];
        for _ in 0..8 {
            let Some(socket) = &self.commands else {
                return;
            };
            let (count, sender) = match socket.recv_from(&mut buffer) {
                Ok(request) => request,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return,
                Err(e) => {
                    eprintln!("Glaphica command receive failed: {e}");
                    return;
                }
            };
            let Some(path) = sender.as_pathname() else {
                continue;
            };
            let result = serde_yaml_ng::from_slice::<(String, String)>(&buffer[..count])
                .map_err(|e| e.to_string())
                .and_then(|(operation, name)| {
                    if self.left || self.engine.is_active() {
                        return Err(
                            "finish or cancel the current stroke before synchronizing a resource"
                                .into(),
                        );
                    }
                    match operation.as_str() {
                        "write" => {
                            self.workspace.save(&self.engine, Some(&name))?;
                        }
                        "read" => {
                            self.frame = self.workspace.read_resource(
                                &mut self.engine,
                                &self.document.image,
                                &name,
                            )?;
                            self.frame_dirty = false;
                            self.remember(EditKind::Ink);
                            self.break_input();
                        }
                        _ => return Err(format!("unknown resource command: {operation}")),
                    }
                    self.status = format!("{operation} resource {name}");
                    self.redraw();
                    Ok(self.status.clone())
                });
            let reply = match result {
                Ok(message) => format!("OK\n{message}"),
                Err(error) => format!("ERR\n{error}"),
            };
            if let Err(e) = self
                .commands
                .as_ref()
                .unwrap()
                .send_to(reply.as_bytes(), path)
            {
                eprintln!("Glaphica command reply failed: {e}");
            }
        }
    }

    fn poll_script(&mut self, now: Instant) {
        if let Some(source) = self.ui_script.as_mut().and_then(|watch| {
            watch.poll(
                || self.workspace.ui_source(),
                now,
                !self.left && !self.panel_drag,
            )
        }) {
            match source.and_then(|text| Panel::load(&text).map_err(|e| e.to_string())) {
                Ok(instance) => {
                    self.previous_panel = self.panel.replace(instance);
                    self.redraw();
                }
                Err(error) => {
                    eprintln!("Glaphica UI: {error}");
                    self.status = format!(
                        "Panel reload rejected: {}",
                        error.lines().next().unwrap_or(&error)
                    );
                    self.redraw();
                }
            }
        }
        let can_apply = !self.engine.is_active() && !self.left;
        if let Some(source) = self
            .script
            .as_mut()
            .and_then(|script| script.poll(|| self.workspace.read(), now, can_apply))
        {
            self.script_result(source);
        }
    }

    fn save_workspace(&mut self) -> std::result::Result<(), String> {
        let count = self.workspace.save(&self.engine, None)?;
        self.status = if let Some(studio) = &mut self.studio {
            self.workspace.save_rig(&studio.rig)?;
            studio.mark_saved();
            format!("Project saved · model and {count} changed material(s)")
        } else if count == 0 {
            "Images already saved".into()
        } else {
            format!("Saved {count} image resource(s)")
        };
        eprintln!("Glaphica: {}", self.status);
        self.print_resources();
        self.redraw();
        Ok(())
    }

    fn flush_save(&mut self) -> std::result::Result<(), String> {
        if self.save_pending && !self.engine.is_active() && !self.left {
            self.save_pending = false;
            self.save_workspace()?;
        }
        Ok(())
    }

    fn key(&mut self, key: KeyCode) -> std::result::Result<(), String> {
        if self.modifiers.control_key() && key == KeyCode::KeyS {
            self.save_pending = true;
            if self.engine.is_active() || self.left {
                self.status = "Save queued until the stroke ends".into();
                self.redraw();
            }
            return self.flush_save();
        }
        let history = self.modifiers.control_key() && matches!(key, KeyCode::KeyZ | KeyCode::KeyY);
        if (history || key == KeyCode::KeyR) && (self.engine.is_active() || self.left) {
            self.status = "Finish or cancel the current stroke first".into();
            self.redraw();
            return Ok(());
        }
        if history {
            return self.history_step(key == KeyCode::KeyY || self.modifiers.shift_key());
        }
        match key {
            KeyCode::KeyL => {
                self.print_resources();
                self.status = "Resource list printed to terminal".into();
            }
            KeyCode::Escape => {
                self.close_prompt = false;
                self.status = "Gesture cancelled".into();
                self.cancel_gesture()?;
            }
            KeyCode::Space if self.studio.is_some() && !self.left => {
                return self.studio_action(Action::Play);
            }
            KeyCode::Digit1 => self.color = Some(PALETTE[0]),
            KeyCode::Digit2 => self.color = Some(PALETTE[1]),
            KeyCode::Digit3 => self.color = Some(PALETTE[2]),
            KeyCode::Digit4 => self.color = Some(PALETTE[3]),
            KeyCode::BracketLeft => self.radius_scale = (self.radius_scale / 1.25).max(0.125),
            KeyCode::BracketRight => self.radius_scale = (self.radius_scale * 1.25).min(8.0),
            KeyCode::KeyF => {
                self.pause_input()?;
                self.fit_window();
            }
            KeyCode::KeyR => {
                let source = self
                    .script
                    .as_mut()
                    .map(|watch| watch.read_now(&self.workspace))
                    .unwrap_or_else(|| self.workspace.read());
                self.script_result(source);
            }
            KeyCode::KeyS if self.studio.is_some() => {
                return self.studio_action(Action::ExportPose("exports/pose.png".into()));
            }
            KeyCode::KeyS => {
                self.update_frame()?;
                display::export(
                    &self.engine.read_frame(&self.frame)?,
                    Path::new("glaphica-export.ppm"),
                )
                .map_err(|e| e.to_string())?;
                self.status = "Exported glaphica-export.ppm".into();
            }
            _ => return Ok(()),
        }
        self.redraw();
        Ok(())
    }
}

impl ApplicationHandler for App {
    fn can_create_surfaces(&mut self, event_loop: &dyn ActiveEventLoop) {
        if self.renderer.is_some() {
            return;
        }
        let result = event_loop
            .create_window(
                WindowAttributes::default()
                    .with_title("Glaphica")
                    .with_surface_size(PhysicalSize::new(1100, 800)),
            )
            .map_err(|error| -> Box<dyn std::error::Error> { error.into() })
            .and_then(|window| Renderer::new(window, self.engine.gpu_context()));
        match result {
            Ok(renderer) => {
                self.renderer = Some(renderer);
                self.fit_window();
                self.redraw();
            }
            Err(error) => self.fatal(event_loop, error),
        }
    }

    fn window_event(&mut self, event_loop: &dyn ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if self.panel_event(&event) {
            return;
        }
        if self.close_prompt
            && matches!(
                event,
                WindowEvent::PointerButton { .. }
                    | WindowEvent::PointerMoved { .. }
                    | WindowEvent::MouseWheel { .. }
            )
        {
            return;
        }
        if self.studio.is_some() && !self.left && !self.middle {
            let pos = match &event {
                WindowEvent::PointerButton {
                    position,
                    state: ElementState::Pressed,
                    ..
                } => Some([position.x as f32, position.y as f32]),
                WindowEvent::MouseWheel { .. } => Some(self.cursor),
                _ => None,
            };
            if pos.is_some_and(|p| !self.over_stage(p)) {
                return;
            }
        }
        let result = match event {
            WindowEvent::CloseRequested => {
                if self.studio.is_some()
                    && self.panel.is_some()
                    && (self.engine.is_active()
                        || self.workspace.is_dirty(&self.engine.resources)
                        || self.studio.as_ref().is_some_and(|s| s.is_dirty()))
                {
                    self.close_prompt = true;
                    self.left = false;
                    self.redraw();
                    self.finish()
                } else {
                    event_loop.exit();
                    Ok(())
                }
            }
            WindowEvent::SurfaceResized(_) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize();
                }
                if self.studio.is_some() && !self.left {
                    self.fit_window();
                }
                self.redraw();
                Ok(())
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.update_frame() {
                    self.fatal(event_loop, error);
                    return;
                }
                let mut presented = false;
                let mut actions = Vec::new();
                let mut quit = None;
                let mut panel_trial = None;
                if let Some(renderer) = &mut self.renderer {
                    let scale = renderer.window().scale_factor() as f32;
                    let size = renderer.window().surface_size();
                    let mut input = self.gui_input.take();
                    input
                        .viewports
                        .get_mut(&egui::ViewportId::ROOT)
                        .unwrap()
                        .native_pixels_per_point = Some(scale);
                    input.screen_rect = Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(size.width as f32, size.height as f32)
                            / (scale * self.gui.zoom_factor()),
                    ));
                    input.time = Some(self.gui_start.elapsed().as_secs_f64());
                    let output = self.gui.run_ui(input, |ui| {
                        if let Some(panel) = &mut self.panel {
                            let native = self.studio.is_some();
                            let mut dock = egui::Panel::left("resources")
                                .resizable(false)
                                .exact_size(if native {
                                    puppet_app::PANEL_WIDTH
                                } else {
                                    210.0
                                });
                            if native {
                                dock = dock.frame(
                                    egui::Frame::new()
                                        .fill(egui::Color32::from_rgb(22, 29, 34))
                                        .inner_margin(egui::Margin::symmetric(10, 9)),
                                );
                            }
                            let response = dock.show(ui, |ui| {
                                if self.close_prompt {
                                    ui.heading("Close project?");
                                    ui.label("There are unsaved material or model edits.");
                                    if ui.button("Save and close").clicked() {
                                        quit = Some(true);
                                    }
                                    if ui.button("Discard and close").clicked() {
                                        quit = Some(false);
                                    }
                                    if ui.button("Keep editing").clicked() {
                                        self.close_prompt = false;
                                    }
                                    ui.label(&self.status);
                                    return;
                                }
                                egui::ScrollArea::vertical().show(ui, |ui| {
                                    let result = if let Some(studio) = &self.studio {
                                        panel
                                            .frame_studio(
                                                ui,
                                                &self.workspace,
                                                &self.document,
                                                studio,
                                                self.radius_scale,
                                                self.color.unwrap_or(PALETTE[3]),
                                                &self.status,
                                            )
                                            .map(|v| actions = v)
                                    } else {
                                        panel.frame(
                                            ui,
                                            &self.workspace,
                                            &mut self.document,
                                            &self.engine.resources,
                                        )
                                    };
                                    if let Err(error) = &result {
                                        ui.colored_label(egui::Color32::LIGHT_RED, error);
                                    }
                                    panel_trial = Some(result);
                                });
                            });
                            self.panel_right = response.response.rect.right();
                            if let Some(studio) = &self.studio {
                                let rect = ui.available_rect_before_wrap();
                                let p = ui.painter().with_clip_rect(rect);
                                let ppp = ui.ctx().pixels_per_point();
                                studio.overlay(&p, self.view.scale, self.view.offset, ppp);
                                puppet_app::stage_labels(
                                    &p,
                                    rect,
                                    studio,
                                    &self.workspace,
                                    self.view.scale / ppp,
                                );
                            }
                        }
                    });
                    self.gui_repaint = Instant::now()
                        .checked_add(output.viewport_output[&egui::ViewportId::ROOT].repaint_delay);
                    let meshes = self.gui.tessellate(output.shapes, output.pixels_per_point);
                    let result = renderer.draw(
                        &self.frame,
                        self.view.scale,
                        self.view.offset,
                        &meshes,
                        output.pixels_per_point,
                        output.textures_delta,
                    );
                    match result {
                        Ok(value) => presented = value,
                        Err(error) => {
                            self.fatal(event_loop, error);
                            return;
                        }
                    }
                }
                if let Some(result) = panel_trial
                    && let Some(previous) = self.previous_panel.take()
                    && let Err(e) = result
                {
                    self.panel = Some(previous);
                    self.status = format!(
                        "Panel failed; previous version restored: {}",
                        e.lines().next().unwrap_or(&e)
                    );
                    eprintln!("Glaphica UI: {e}");
                    self.redraw();
                }
                if !presented {
                    return;
                }
                if let Some(save) = quit {
                    if save && let Err(e) = self.save_workspace() {
                        self.edit_error(e);
                    } else {
                        event_loop.exit();
                    }
                    return;
                }
                for action in actions {
                    if let Err(error) = self.studio_action(action) {
                        self.edit_error(error);
                        break;
                    }
                }
                self.frames += 1;
                if self.smoke {
                    if self.frames == 1 {
                        if let Err(error) =
                            demo(&mut self.engine, &self.document).and_then(|_| self.refresh())
                        {
                            self.fatal(event_loop, error);
                            return;
                        }
                        if let Some(renderer) = &mut self.renderer {
                            let _ = renderer
                                .window()
                                .request_surface_size(PhysicalSize::new(980, 740).into());
                            renderer.resize();
                        }
                    } else if self.frames >= 3 {
                        self.smoke_complete = true;
                        println!(
                            "Vulkan smoke test completed: presented initial frame, painted update, swapchain recreation"
                        );
                        event_loop.exit();
                    } else {
                        self.redraw();
                    }
                }
                Ok(())
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
                self.gui_input
                    .events
                    .push(egui::Event::ModifiersChanged(egui::Modifiers {
                        ctrl: self.modifiers.control_key(),
                        command: self.modifiers.control_key(),
                        alt: self.modifiers.alt_key(),
                        shift: self.modifiers.shift_key(),
                        ..Default::default()
                    }));
                Ok(())
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && !event.repeat =>
            {
                if let PhysicalKey::Code(key) = event.physical_key {
                    self.key(key)
                } else {
                    Ok(())
                }
            }
            WindowEvent::PointerMoved {
                position,
                source,
                device_id,
                ..
            } => {
                let kind = PointerKind::from(source.clone());
                if !matches!(kind, PointerKind::Mouse | PointerKind::TabletTool(_))
                    || self.pointer.is_some_and(|owner| owner != (device_id, kind))
                {
                    return;
                }
                self.pressure = match source {
                    PointerSource::TabletTool { data, .. } => {
                        data.force.map(|force| force.normalized(None) as f32)
                    }
                    _ => None,
                };
                let previous = self.cursor;
                self.cursor = [position.x as f32, position.y as f32];
                if self.middle {
                    self.pause_input().map(|_| {
                        for axis in 0..2 {
                            self.view.offset[axis] += self.cursor[axis] - previous[axis];
                        }
                        self.redraw();
                    })
                } else if self.left
                    && self.studio.as_ref().is_some_and(|s| s.mode == Mode::Paint)
                    && !self.over_stage(self.cursor)
                {
                    self.pause_input()
                } else if self.left {
                    self.canvas_move()
                } else {
                    Ok(())
                }
            }
            WindowEvent::PointerButton {
                state,
                button,
                position,
                device_id,
                ..
            } => {
                let (kind, pressure, button) = match button {
                    ButtonSource::Mouse(button) => (PointerKind::Mouse, None, button),
                    ButtonSource::TabletTool {
                        kind,
                        button: TabletToolButton::Contact,
                        data,
                    } => (
                        PointerKind::TabletTool(kind),
                        data.force.map(|force| force.normalized(None) as f32),
                        MouseButton::Left,
                    ),
                    _ => return,
                };
                if self.pointer.is_some_and(|owner| owner != (device_id, kind)) {
                    return;
                }
                self.cursor = [position.x as f32, position.y as f32];
                self.pressure = pressure;
                match button {
                    MouseButton::Left => {
                        self.left = state == ElementState::Pressed;
                        if self.left {
                            self.pointer = Some((device_id, kind));
                            self.canvas_down()
                        } else {
                            if (self.orbit.is_some()
                                || self.studio.as_ref().is_some_and(|s| s.is_dragging()))
                                && let Err(e) = self.canvas_move()
                            {
                                self.edit_error(e);
                                return;
                            }
                            self.finish()
                        }
                    }
                    MouseButton::Middle => self.pause_input().map(|_| {
                        self.middle = state == ElementState::Pressed;
                    }),
                    _ => Ok(()),
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let amount = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 100.0,
                    _ => return,
                };
                self.pause_input().map(|_| {
                    self.view.zoom(self.cursor, (amount * 0.12).exp());
                    self.redraw();
                })
            }
            WindowEvent::PointerLeft {
                device_id, kind, ..
            } => {
                if self.pointer.is_some_and(|owner| owner != (device_id, kind)) {
                    return;
                }
                if matches!(kind, PointerKind::TabletTool(_)) && self.left {
                    self.cancel_gesture()
                } else {
                    self.pause_input()
                }
            }
            WindowEvent::Focused(false) => {
                self.middle = false;
                self.status = "Ready".into();
                self.cancel_gesture()
            }
            _ => Ok(()),
        };
        if let Err(error) = result {
            if self.smoke {
                self.fatal(event_loop, error);
            } else {
                self.edit_error(error);
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &dyn ActiveEventLoop) {
        let now = Instant::now();
        self.poll_commands();
        self.poll_script(now);
        if let Err(error) = self.flush_save() {
            self.edit_error(error);
        }
        if self.smoke && now >= self.watchdog {
            self.fatal(event_loop, "Vulkan smoke test timed out");
            return;
        }
        if self.timer.is_some_and(|deadline| now >= deadline) {
            let result = self
                .tick()
                .and_then(|changed| if changed { self.refresh() } else { Ok(()) });
            if let Err(error) = result {
                if self.smoke {
                    self.fatal(event_loop, error);
                    return;
                }
                self.edit_error(error);
            }
            self.timer = self
                .engine
                .active_interval()
                .map(|_| Instant::now() + Duration::from_millis(16));
        }
        if self.play_next.is_some_and(|at| now >= at)
            && let Err(e) = self.animate(now)
        {
            self.edit_error(e);
        }
        if self.gui_repaint.is_some_and(|at| now >= at) {
            self.gui_repaint = None;
            if let Some(renderer) = &self.renderer {
                renderer.window().request_redraw();
            }
        }
        let deadline = [
            self.play_next,
            self.gui_repaint,
            self.timer,
            self.script.as_ref().map(|script| script.deadline),
            self.ui_script.as_ref().map(|script| script.deadline),
            self.smoke.then_some(self.watchdog),
        ]
        .into_iter()
        .flatten()
        .min();
        event_loop.set_control_flow(
            deadline
                .map(ControlFlow::WaitUntil)
                .unwrap_or(ControlFlow::Wait),
        );
    }
}
