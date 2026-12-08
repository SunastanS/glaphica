use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    rc::Rc,
    sync::Arc,
};

use mlua::{
    AnyUserData, ChunkMode, Function, HookTriggers, Lua, LuaOptions, StdLib, Table, UserData,
    Value, VmState,
};

use glaphica_render::{
    geometry::{MeshMap, MeshVersion, Point, PointMapping},
    graph::{self, BlendMode, Image, Node},
    storage::{Color, ResourceId, ResourceStore, ResourceVersion, validate_dimensions},
    stroke::{BrushInput, BrushPlan, Stamp, StrokePlan},
};

#[derive(Clone)]
struct LuaImage(Image);
impl UserData for LuaImage {}
struct LuaMap(Arc<MeshMap>);
impl UserData for LuaMap {}

pub struct Document {
    lua: Lua,
    on_stroke: Option<Function>,
    gui_target: bool,
    gui_tool: bool,
    tools: BTreeMap<String, Function>,
    versions: Rc<RefCell<HashMap<ResourceId, (u32, u32)>>>,
    budget: Rc<Cell<u32>>,
    next_temporary_id: Cell<usize>,
    pub image: Image,
    pub target: Option<ResourceId>,
    pub maps: Vec<Arc<MeshMap>>,
    pub mapping: Arc<PointMapping>,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy)]
struct RenderContext {
    mode: BlendMode,
    opacity: f32,
}
impl UserData for RenderContext {}
struct GuiSelect;
impl UserData for GuiSelect {}
#[derive(Clone)]
struct DrawStamp {
    stamp: Stamp,
    position: Point,
}
impl UserData for DrawStamp {}

#[derive(Debug)]
struct DabProgram {
    lua: Lua,
    function: Option<Function>,
    budget: Rc<Cell<u32>>,
    state: Option<Table>,
    target: ResourceId,
}

impl Drop for DabProgram {
    fn drop(&mut self) {
        self.function.take();
        self.state.take();
        // Lua's heap budget does not account for GPU versions held by image userdata.
        let _ = self.lua.gc_collect();
    }
}

impl glaphica_render::stroke::DabProgram for DabProgram {
    fn reset_budget(&self) {
        self.budget.set(0);
    }

    fn record(&self, input: BrushInput, start: bool) -> Result<Vec<(Stamp, Point)>, String> {
        (|| -> mlua::Result<_> {
            let args = self.lua.create_table()?;
            args.set("pos", self.lua.create_sequence_from(input.position)?)?;
            args.set("amount", input.amount)?;
            args.set("pressure", input.pressure)?;
            args.set("speed", input.speed)?;
            args.set("start", start)?;
            args.set("state", self.state.as_ref().unwrap().clone())?;
            let operations: Table = self.function.as_ref().unwrap().call(args)?;
            list::<AnyUserData>(operations)?
                .into_iter()
                .map(|value| {
                    let operation = value.borrow::<DrawStamp>()?.clone();
                    let mut stamp = operation.stamp;
                    stamp.target = self.target;
                    Ok((stamp, operation.position))
                })
                .collect()
        })()
        .map_err(|e| e.to_string())
    }
}

fn bind_context<'scope, 'env>(
    scope: &'scope mlua::Scope<'scope, 'env>,
    ctx: &Table,
) -> mlua::Result<()> {
    for name in ["target", "tool"] {
        let binding = ctx.clone();
        ctx.set(
            format!("set_{name}"),
            scope.create_function(move |_, value: Value| binding.set(name, value))?,
        )?;
    }
    Ok(())
}

fn gui(value: &Value) -> bool {
    matches!(value, Value::UserData(v) if v.is::<GuiSelect>())
}

fn selected_resource(value: Value) -> mlua::Result<Option<ResourceId>> {
    if gui(&value) || value.is_nil() {
        return Ok(None);
    }
    match value {
        Value::UserData(v) => resource_id(v).map(Some),
        _ => Err(error("set_target expects a resource or GUI_SELECT")),
    }
}

fn error(message: impl ToString) -> mlua::Error {
    mlua::Error::RuntimeError(message.to_string())
}

fn image(value: AnyUserData) -> mlua::Result<Image> {
    Ok(value.borrow::<LuaImage>()?.0.clone())
}

fn resource_id(value: AnyUserData) -> mlua::Result<ResourceId> {
    match image(value)?.as_ref() {
        Node::Resource(id) => Ok(*id),
        _ => Err(error("expected a resource, not a computed image")),
    }
}

fn list<T: mlua::FromLua>(table: Table) -> mlua::Result<Vec<T>> {
    let len = table.raw_len();
    if len > 128 || table.clone().pairs::<Value, Value>().count() != len {
        return Err(error("expected a dense list with at most 128 entries"));
    }
    (1..=len).map(|index| table.raw_get(index)).collect()
}

fn point(table: Table) -> mlua::Result<Point> {
    let p = [table.get::<f32>(1)?, table.get::<f32>(2)?];
    if p.iter().all(|v| v.is_finite()) {
        Ok(p)
    } else {
        Err(error("non-finite point"))
    }
}

fn transform(table: Table) -> mlua::Result<[f32; 4]> {
    Ok([table.get(1)?, table.get(2)?, table.get(3)?, table.get(4)?])
}

fn color(table: Table) -> mlua::Result<Color> {
    let rgba = [
        table.get::<f32>(1)?,
        table.get::<f32>(2)?,
        table.get::<f32>(3)?,
        table.get::<Option<f32>>(4)?.unwrap_or(1.0),
    ];
    if rgba
        .iter()
        .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
    {
        return Err(error(
            "color must contain straight linear RGBA values in [0,1]",
        ));
    }
    Ok([
        rgba[0] * rgba[3],
        rgba[1] * rgba[3],
        rgba[2] * rgba[3],
        rgba[3],
    ])
}

fn resource_sizes(resources: &ResourceStore) -> HashMap<ResourceId, (u32, u32)> {
    resources
        .snapshot()
        .into_iter()
        .map(|(id, v)| (id, (v.width, v.height)))
        .collect()
}

fn bounds(
    node: &Image,
    resources: &HashMap<ResourceId, (u32, u32)>,
    depth: usize,
) -> mlua::Result<(u32, u32)> {
    if depth > 128 {
        return Err(error("image graph is too deep"));
    }
    match node.as_ref() {
        Node::Resource(id) => {
            let v = resources.get(id).ok_or_else(|| error("unknown resource"))?;
            Ok(*v)
        }
        Node::Snapshot(v) => Ok((v.width, v.height)),
        Node::RoundTip { size, .. } => Ok((*size, *size)),
        Node::Solid { width, height, .. } | Node::Mesh { width, height, .. } => {
            Ok((*width, *height))
        }
        Node::Over { bottom, .. } | Node::Mix { bottom, .. } => {
            bounds(bottom, resources, depth + 1)
        }
        Node::Opacity { input, .. }
        | Node::Pigment { input, .. }
        | Node::Normalize { input, .. } => bounds(input, resources, depth + 1),
    }
}

fn clip_map(
    node: &Image,
    resources: &HashMap<ResourceId, (u32, u32)>,
) -> mlua::Result<Arc<MeshMap>> {
    let (w, h) = bounds(node, resources, 0)?;
    let (w, h) = (w as f32, h as f32);
    Ok(Arc::new(
        MeshMap::quad(w, h, [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]).map_err(error)?,
    ))
}

fn target_maps(
    node: &Image,
    target: ResourceId,
    occurrence: &mut usize,
    resources: &HashMap<ResourceId, (u32, u32)>,
) -> mlua::Result<Option<Vec<Arc<MeshMap>>>> {
    let mut children = Vec::new();
    match node.as_ref() {
        Node::Resource(id) if *id == target => {
            if *occurrence == 0 {
                return Err(error("target occurrence starts at 1"));
            }
            *occurrence -= 1;
            return if *occurrence == 0 {
                Ok(Some(vec![clip_map(node, resources)?]))
            } else {
                Ok(None)
            };
        }
        Node::Over { bottom, top, .. } => children.extend([bottom, top]),
        Node::Mix { bottom, top, mask } => children.extend([bottom, top, mask]),
        Node::Normalize { input, weight } => children.extend([input, weight]),
        Node::Opacity { input, .. } | Node::Pigment { input, .. } | Node::Mesh { input, .. } => {
            children.push(input)
        }
        _ => {}
    }
    for child in children {
        if let Some(mut maps) = target_maps(child, target, occurrence, resources)? {
            if let Node::Mesh { mapping, .. } = node.as_ref() {
                maps.insert(0, mapping.clone());
            }
            maps.insert(0, clip_map(node, resources)?);
            return Ok(Some(maps));
        }
    }
    Ok(None)
}

pub fn script_vm() -> mlua::Result<(Lua, Rc<Cell<u32>>)> {
    let lua = Lua::new_with(
        StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8,
        LuaOptions::default(),
    )?;
    lua.set_memory_limit(32 * 1024 * 1024)?;
    let budget = Rc::new(Cell::new(0));
    let check = |ticks| {
        if ticks > 100 {
            Err(error("Lua instruction budget exceeded"))
        } else {
            Ok(())
        }
    };
    let counter = budget.clone();
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(10_000),
        move |_, _| {
            counter.set(counter.get() + 1);
            check(counter.get())?;
            Ok(VmState::Continue)
        },
    )?;
    // The base library itself includes file loaders. Also prevent protected calls
    // from swallowing the instruction limit, and finalizers (which skip Lua hooks).
    let counter = budget.clone();
    lua.load(r#"
        dofile, loadfile, warn = nil, nil, nil
        local log, show, nth, min, sub, clean, join = print, tostring, select, math.min, string.sub, string.gsub, table.concat
        local lines = 0
        function print(...)
            if lines >= 32 then return end
            lines = lines + 1
            local fields = {}
            for i = 1, min(nth('#', ...), 8) do
                fields[i] = clean(sub(show((nth(i, ...))), 1, 64), '%c', '?')
            end
            log(join(fields, '\t'))
        end
        local check = ...
        local function checked(...) check(); return ... end
        local function guarded(call) return function(...) return checked(call(...)) end end
        pcall, xpcall = guarded(pcall), guarded(xpcall)
        local compile, kind, fail, setmt, get = load, type, error, setmetatable, rawget
        function load(text, name, mode, ...)
            if kind(text) ~= 'string' or (mode ~= nil and mode ~= 't') then
                return nil, 'load accepts source text only'
            end
            return compile(text, name, 't', ...)
        end
        function setmetatable(t, mt)
            if kind(mt) == 'table' and get(mt, '__gc') ~= nil then
                fail('Lua table finalizers are disabled', 2)
            end
            return setmt(t, mt)
        end
        function require(name)
            if kind(name) ~= 'string' then fail('require expects a module name', 2) end
            fail("unknown workspace module '" .. name .. "'", 2)
        end
    "#).set_name("workspace sandbox").call::<()>(
        lua.create_function(move |_, ()| check(counter.get()))?
    )?;
    Ok((lua, budget))
}

impl Document {
    pub fn load(source: &str, name: &str, resources: &ResourceStore) -> Result<Self, String> {
        Self::load_with_model(source, name, resources, None)
    }

    pub fn load_with_model(
        source: &str,
        name: &str,
        resources: &ResourceStore,
        model: Option<Image>,
    ) -> Result<Self, String> {
        Self::load_lua(source, name, resources, model).map_err(|e| e.to_string())
    }

    fn load_lua(
        source: &str,
        name: &str,
        resources: &ResourceStore,
        model: Option<Image>,
    ) -> mlua::Result<Self> {
        let (lua, budget) = script_vm()?;
        let globals = lua.globals();
        let versions = Rc::new(RefCell::new(resource_sizes(resources)));
        globals.set("GUI_SELECT", GuiSelect)?;
        globals.set("normal", "normal")?;
        globals.set("add", "add")?;
        globals.set(
            "render_ctx",
            lua.create_function(|_, options: Table| {
                let mode = match options
                    .get::<Option<String>>("mode")?
                    .as_deref()
                    .unwrap_or("normal")
                {
                    "normal" => BlendMode::Normal,
                    "add" => BlendMode::Add,
                    _ => return Err(error("unknown render mode")),
                };
                let opacity = options.get::<Option<f32>>("opacity")?.unwrap_or(1.0);
                if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
                    return Err(error("opacity must be in [0,1]"));
                }
                Ok(RenderContext { mode, opacity })
            })?,
        )?;
        for (name, reverse) in [("series_render", false), ("series_render_up2down", true)] {
            let versions = versions.clone();
            globals.set(
                name,
                lua.create_function(move |_, entries: Table| {
                    let entries = list::<Table>(entries)?;
                    if entries.is_empty() {
                        return Err(error("series needs at least one image"));
                    }
                    let mut layers = Vec::new();
                    let (mut width, mut height) = (0, 0);
                    for entry in entries {
                        let image = image(entry.get(1)?)?;
                        let options = *entry.get::<AnyUserData>(2)?.borrow::<RenderContext>()?;
                        let (w, h) = bounds(&image, &versions.borrow(), 0)?;
                        width = width.max(w);
                        height = height.max(h);
                        layers.push((image, options));
                    }
                    if reverse {
                        layers.reverse();
                    }
                    let mut output = Arc::new(Node::Solid {
                        width,
                        height,
                        color: [0.0; 4],
                    });
                    for (image, options) in layers {
                        let top = if options.opacity == 1.0 {
                            image
                        } else {
                            Arc::new(Node::Opacity {
                                input: image,
                                opacity: options.opacity,
                            })
                        };
                        output = Arc::new(Node::Over {
                            bottom: output,
                            top,
                            mode: options.mode,
                        });
                    }
                    Ok(LuaImage(output))
                })?,
            )?;
        }
        globals.set(
            "draw_stamp",
            lua.create_function(|_, entry: Table| {
                let options = *entry
                    .get::<AnyUserData>("render_ctx")?
                    .borrow::<RenderContext>()?;
                let stamp = Stamp {
                    target: 0,
                    image: image(entry.get("image")?)?,
                    mode: options.mode,
                    radius: entry.get::<Option<f32>>("scale")?.unwrap_or(1.0),
                    amount: options.opacity * entry.get::<Option<f32>>("amount")?.unwrap_or(1.0),
                    canvas_sampling: entry
                        .get::<Option<bool>>("canvas_sampling")?
                        .unwrap_or(false),
                    offset: entry
                        .get::<Option<Table>>("offset")?
                        .map(point)
                        .transpose()?
                        .unwrap_or([0.0; 2]),
                    sample_offset: entry
                        .get::<Option<Table>>("sample_offset")?
                        .map(point)
                        .transpose()?
                        .unwrap_or([0.0; 2]),
                    transform: entry
                        .get::<Option<Table>>("transform")?
                        .map(transform)
                        .transpose()?
                        .unwrap_or([1.0, 0.0, 0.0, 1.0]),
                    mask: entry
                        .get::<Option<AnyUserData>>("mask")?
                        .map(image)
                        .transpose()?,
                };
                Ok(DrawStamp {
                    stamp,
                    position: point(entry.get("pos")?)?,
                })
            })?,
        )?;
        globals.set(
            "solid",
            lua.create_function(|_, (width, height, rgba): (u32, u32, Table)| {
                validate_dimensions(width, height).map_err(error)?;
                Ok(LuaImage(Arc::new(Node::Solid {
                    width,
                    height,
                    color: color(rgba)?,
                })))
            })?,
        )?;
        globals.set(
            "normalize",
            lua.create_function(|_, (input, weight): (AnyUserData, AnyUserData)| {
                Ok(LuaImage(Arc::new(Node::Normalize {
                    input: image(input)?,
                    weight: image(weight)?,
                })))
            })?,
        )?;
        globals.set(
            "mix",
            lua.create_function(
                |_, (bottom, top, mask): (AnyUserData, AnyUserData, AnyUserData)| {
                    Ok(LuaImage(Arc::new(Node::Mix {
                        bottom: image(bottom)?,
                        top: image(top)?,
                        mask: image(mask)?,
                    })))
                },
            )?,
        )?;
        globals.set(
            "opacity",
            lua.create_function(|_, (input, opacity): (AnyUserData, f32)| {
                if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
                    return Err(error("invalid opacity"));
                }
                Ok(LuaImage(Arc::new(Node::Opacity {
                    input: image(input)?,
                    opacity,
                })))
            })?,
        )?;
        globals.set(
            "round_tip",
            lua.create_function(|_, (size, hardness): (u32, f32)| {
                Ok(LuaImage(Arc::new(Node::RoundTip { size, hardness })))
            })?,
        )?;
        globals.set(
            "pigment",
            lua.create_function(|_, (input, rgba, opacity): (AnyUserData, Table, f32)| {
                Ok(LuaImage(Arc::new(Node::Pigment {
                    input: image(input)?,
                    color: color(rgba)?,
                    opacity,
                })))
            })?,
        )?;
        globals.set(
            "quad",
            lua.create_function(|_, (w, h, points): (f32, f32, Table)| {
                let p = [
                    point(points.get(1)?)?,
                    point(points.get(2)?)?,
                    point(points.get(3)?)?,
                    point(points.get(4)?)?,
                ];
                Ok(LuaMap(Arc::new(MeshMap::quad(w, h, p).map_err(error)?)))
            })?,
        )?;
        globals.set(
            "mesh_map",
            lua.create_function(|_, description: Table| {
                let read_points = |table: Table| -> mlua::Result<Vec<Point>> {
                    if table.raw_len() > 4096 {
                        return Err(error("mesh exceeds 4096 vertices"));
                    }
                    table
                        .sequence_values::<Table>()
                        .map(|v| point(v?))
                        .collect()
                };
                let positions = read_points(description.get("source")?)?;
                let output = read_points(description.get("positions")?)?;
                let triangles: Table = description.get("triangles")?;
                if triangles.raw_len() > 8192 {
                    return Err(error("mesh exceeds 8192 triangles"));
                }
                let triangles = triangles
                    .sequence_values::<Table>()
                    .map(|t| {
                        let t = t?;
                        let mut indices = [0; 3];
                        for (i, index) in indices.iter_mut().enumerate() {
                            *index = t
                                .get::<usize>(i + 1)?
                                .checked_sub(1)
                                .ok_or_else(|| error("triangle indices start at 1"))?;
                        }
                        Ok(indices)
                    })
                    .collect::<mlua::Result<Vec<_>>>()?;
                Ok(LuaMap(Arc::new(
                    MeshMap::new(
                        Arc::new(MeshVersion {
                            positions,
                            triangles,
                        }),
                        output,
                    )
                    .map_err(error)?,
                )))
            })?,
        )?;
        globals.set(
            "mesh",
            lua.create_function(
                |_, (input, mapping, width, height): (AnyUserData, AnyUserData, u32, u32)| {
                    validate_dimensions(width, height).map_err(error)?;
                    Ok(LuaImage(Arc::new(Node::Mesh {
                        input: image(input)?,
                        mapping: mapping.borrow::<LuaMap>()?.0.clone(),
                        width,
                        height,
                    })))
                },
            )?,
        )?;
        let context = lua.create_table()?;
        context.set("tools", lua.create_table()?)?;
        let display = lua.scope(|scope| {
            bind_context(scope, &context)?;
            globals.set(
                "resource",
                scope.create_function(|_, args: mlua::MultiValue| {
                    if args.len() != 1 {
                        return Err(error("resource expects exactly one string name"));
                    }
                    let Value::String(name) = &args[0] else {
                        return Err(error("resource expects exactly one string name"));
                    };
                    let name = name.to_str()?;
                    let id = resources.find(&name).ok_or_else(|| {
                        error(format!(
                            "unknown resource '{name}'; declare it in glaphica.yaml"
                        ))
                    })?;
                    Ok(LuaImage(graph::resource(id)))
                })?,
            )?;
            globals.set(
                "resources",
                scope.create_function(|lua, ()| {
                    let entries = lua.create_table()?;
                    for (index, info) in resources.catalog().into_iter().enumerate() {
                        let entry = lua.create_table()?;
                        entry.set("name", info.name)?;
                        let (width, height) = info.size;
                        entry.set("width", width)?;
                        entry.set("height", height)?;
                        entry.set("image", LuaImage(graph::resource(info.id)))?;
                        entries.raw_set(index + 1, entry)?;
                    }
                    Ok(entries)
                })?,
            )?;
            globals.set(
                "model_image",
                scope.create_function(|_, ()| {
                    model
                        .clone()
                        .map(LuaImage)
                        .ok_or_else(|| error("model_image() requires a native model"))
                })?,
            )?;
            let render: Function = lua
                .load(source)
                .set_name(name)
                .set_mode(ChunkMode::Text)
                .eval()?;
            let result = render.call::<AnyUserData>(context.clone());
            image(result?)
        })?;
        let target_value: Value = context.get("target")?;
        let target = selected_resource(target_value.clone())?;
        let tool: Value = context.get("tool")?;
        let gui_tool = gui(&tool);
        let on_stroke = if gui_tool || tool.is_nil() {
            None
        } else if let Value::Function(f) = tool {
            Some(f)
        } else {
            return Err(error("set_tool expects a function or GUI_SELECT"));
        };
        let (width, height) = graph::validate(&display, &resources.snapshot()).map_err(error)?;
        let maps = match target {
            Some(id) => target_maps(
                &display,
                id,
                &mut context
                    .get::<Option<usize>>("target_occurrence")?
                    .unwrap_or(1),
                &versions.borrow(),
            )?
            .ok_or_else(|| error("selected target is not displayed"))?,
            None => Vec::new(),
        };
        let tools = context
            .get::<Table>("tools")?
            .pairs()
            .collect::<mlua::Result<_>>()?;
        Ok(Self {
            lua,
            on_stroke,
            gui_target: gui(&target_value),
            gui_tool,
            tools,
            versions,
            budget,
            next_temporary_id: Cell::new(usize::MAX),
            image: display,
            target,
            mapping: Arc::new(PointMapping::new(&maps)),
            maps,
            width,
            height,
        })
    }

    pub fn stroke_plan(
        &self,
        resources: &ResourceStore,
        radius_scale: f32,
        selected_color: Option<Color>,
    ) -> Result<StrokePlan, String> {
        self.make_plan(resources, radius_scale, selected_color)
            .map_err(|e| e.to_string())
    }

    pub fn select_target(
        &mut self,
        target: ResourceId,
        mut occurrence: usize,
        resources: &ResourceStore,
    ) -> Result<(), String> {
        if !self.gui_target {
            return Err("document target is explicitly bound".into());
        }
        let maps = target_maps(
            &self.image,
            target,
            &mut occurrence,
            &resource_sizes(resources),
        )
        .map_err(|e| e.to_string())?
        .ok_or("selected target is not displayed")?;
        self.mapping = Arc::new(PointMapping::new(&maps));
        self.maps = maps;
        self.target = Some(target);
        Ok(())
    }

    pub fn resource_size(&self, id: ResourceId) -> Option<(u32, u32)> {
        self.versions.borrow().get(&id).copied()
    }

    pub fn allows_target_selection(&self) -> bool {
        self.gui_target
    }

    pub fn allows_tool_selection(&self) -> bool {
        self.gui_tool
    }

    pub fn tool_names(&self) -> impl Iterator<Item = &str> {
        self.tools.keys().map(String::as_str)
    }

    pub fn is_ready(&self) -> bool {
        self.target.is_some() && self.on_stroke.is_some()
    }

    pub fn select_tool(&mut self, name: &str) -> Result<(), String> {
        if !self.gui_tool {
            return Err("document tool is explicitly bound".into());
        }
        let tool = self
            .tools
            .get(name)
            .cloned()
            .ok_or_else(|| format!("unknown tool '{name}'"))?;
        self.on_stroke = Some(tool);
        Ok(())
    }

    fn make_plan(
        &self,
        resources: &ResourceStore,
        radius_scale: f32,
        selected_color: Option<Color>,
    ) -> mlua::Result<StrokePlan> {
        self.budget.set(0);
        let target = self
            .target
            .ok_or_else(|| error("select a document target first"))?;
        let render = self
            .on_stroke
            .as_ref()
            .ok_or_else(|| error("select a document tool first"))?;
        let original = resources.get(target).map_err(error)?;
        let context = self.lua.create_table()?;
        let state = self.lua.create_table()?;
        context.set("state", state.clone())?;
        context.set(
            "original",
            LuaImage(Arc::new(Node::Snapshot(original.clone()))),
        )?;
        context.set("input", LuaImage(graph::resource(target)))?;
        context.set(
            "target_size",
            self.lua
                .create_sequence_from([original.width, original.height])?,
        )?;
        context.set("radius_scale", radius_scale)?;
        let mapping = self.mapping.clone();
        context.set(
            "mapping",
            self.lua.create_function(move |lua, input: Table| {
                mapping
                    .map(point(input)?)
                    .map(|position| lua.create_sequence_from(position))
                    .transpose()
            })?,
        )?;
        if let Some(c) = selected_color {
            let rgba = if c[3] > 0.0 {
                [c[0] / c[3], c[1] / c[3], c[2] / c[3], c[3]]
            } else {
                [0.0; 4]
            };
            context.set("color", self.lua.create_sequence_from(rgba)?)?;
        }
        *self.versions.borrow_mut() = resource_sizes(resources);
        let temporary = RefCell::new(HashMap::new());
        let result = self.lua.scope(|scope| {
            bind_context(scope, &context)?;
            context.set(
                "resource",
                scope.create_function_mut(|_, (_, spec): (Table, Table)| {
                    if temporary.borrow().len() >= 16 {
                        return Err(error("at most 16 temporary resources per stroke"));
                    }
                    let size: Table = spec.get("size")?;
                    let (width, height) = (size.get(1)?, size.get(2)?);
                    validate_dimensions(width, height).map_err(error)?;
                    if spec.get::<String>("initial")? != "clear" {
                        return Err(error("resource initial must be clear"));
                    }
                    let id = self.next_temporary_id.get();
                    self.next_temporary_id.set(
                        id.checked_sub(1)
                            .ok_or_else(|| error("resource IDs exhausted"))?,
                    );
                    let version = Arc::new(ResourceVersion::new(width, height));
                    self.versions.borrow_mut().insert(id, (width, height));
                    temporary.borrow_mut().insert(id, version);
                    Ok(LuaImage(graph::resource(id)))
                })?,
            )?;
            let result = render.call::<AnyUserData>(context.clone());
            image(result?)
        })?;
        let operation_target = resource_id(context.get("target")?)?;
        if operation_target == target {
            temporary.borrow_mut().insert(target, original);
        } else if !temporary.borrow().contains_key(&operation_target) {
            return Err(error(
                "stroke target must be its input or a resource created in this stroke",
            ));
        }
        let on_dab = DabProgram {
            lua: self.lua.clone(),
            function: Some(context.get("tool")?),
            budget: self.budget.clone(),
            state: Some(context.get("state")?),
            target: operation_target,
        };
        Ok(StrokePlan {
            target,
            draft: result,
            temporary: temporary.into_inner(),
            brush: BrushPlan {
                spacing: context.get("spacing")?,
                interval: context.get("interval")?,
                on_dab: Box::new(on_dab),
            },
        })
    }
}
