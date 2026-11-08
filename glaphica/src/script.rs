use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::Arc,
};

use mlua::{
    AnyUserData, Function, HookTriggers, Lua, LuaOptions, StdLib, Table, UserData, VmState,
};

use crate::{
    geometry::{MeshMap, MeshVersion, Point, PointMapping},
    graph::{self, Image, Node},
    storage::{
        Color, ResourceId, ResourceInfo, ResourceStore, ResourceVersion, validate_dimensions,
    },
    stroke::{BrushInput, BrushPlan, Stamp, StrokePlan},
};

#[derive(Clone)]
struct LuaImage(Image);
impl UserData for LuaImage {}
struct LuaMap(Arc<MeshMap>);
impl UserData for LuaMap {}

pub struct Document {
    lua: Lua,
    on_stroke: Function,
    budget: Rc<Cell<u32>>,
    next_temporary_id: Rc<Cell<usize>>,
    pub image: Image,
    pub target: ResourceId,
    pub maps: Vec<Arc<MeshMap>>,
    pub mapping: Arc<PointMapping>,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug)]
struct DabCalls {
    position: Point,
    stamps: Vec<(Stamp, Point)>,
}

#[derive(Debug)]
pub struct DabProgram {
    lua: Lua,
    function: Option<Function>,
    budget: Rc<Cell<u32>>,
    recording: Rc<RefCell<Option<DabCalls>>>,
}

impl Drop for DabProgram {
    fn drop(&mut self) {
        self.function.take();
        // Lua's heap budget does not account for GPU versions held by image userdata.
        let _ = self.lua.gc_collect();
    }
}

impl DabProgram {
    pub(crate) fn reset_budget(&self) {
        self.budget.set(0);
    }

    pub(crate) fn record(
        &self,
        input: BrushInput,
        start: bool,
    ) -> Result<Vec<(Stamp, Point)>, String> {
        let result = (|| -> mlua::Result<_> {
            let args = self.lua.create_table()?;
            args.set("position", self.lua.create_sequence_from(input.position)?)?;
            args.set("amount", input.amount)?;
            args.set("start", start)?;
            *self.recording.borrow_mut() = Some(DabCalls {
                position: input.position,
                stamps: Vec::new(),
            });
            let result = self.function.as_ref().unwrap().call::<()>(args);
            let calls = self.recording.borrow_mut().take().unwrap();
            result?;
            Ok(calls.stamps)
        })();
        result.map_err(|error| error.to_string())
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

fn bounds(node: &Image, resources: &ResourceStore, depth: usize) -> mlua::Result<(u32, u32)> {
    if depth > 128 {
        return Err(error("image graph is too deep"));
    }
    match node.as_ref() {
        Node::Resource(id) => {
            let v = resources.get(*id).map_err(error)?;
            Ok((v.width, v.height))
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

fn clip_map(node: &Image, resources: &ResourceStore) -> mlua::Result<Arc<MeshMap>> {
    let (w, h) = bounds(node, resources, 0)?;
    let (w, h) = (w as f32, h as f32);
    Ok(Arc::new(
        MeshMap::quad(w, h, [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]).map_err(error)?,
    ))
}

impl Document {
    pub fn load(source: &str, name: &str, resources: &mut ResourceStore) -> Result<Self, String> {
        Self::load_with_resources(
            source,
            name,
            resources,
            |resources, name, size| match size {
                Some((width, height)) => resources.resource(name, width, height),
                None => resources
                    .find(name)
                    .ok_or_else(|| format!("unknown resource '{name}'")),
            },
            |resources| Ok(resources.catalog()),
        )
    }

    pub(crate) fn load_with_resources(
        source: &str,
        name: &str,
        resources: &mut ResourceStore,
        resolver: impl FnMut(&mut ResourceStore, &str, Option<(u32, u32)>) -> Result<ResourceId, String>,
        catalog: impl FnMut(&ResourceStore) -> Result<Vec<ResourceInfo>, String>,
    ) -> Result<Self, String> {
        Self::load_lua(source, name, resources, resolver, catalog).map_err(|e| e.to_string())
    }

    fn load_lua(
        source: &str,
        name: &str,
        resources: &mut ResourceStore,
        mut resolver: impl FnMut(
            &mut ResourceStore,
            &str,
            Option<(u32, u32)>,
        ) -> Result<ResourceId, String>,
        mut catalog: impl FnMut(&ResourceStore) -> Result<Vec<ResourceInfo>, String>,
    ) -> mlua::Result<Self> {
        let lua = Lua::new_with(
            StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8,
            LuaOptions::default(),
        )?;
        lua.set_memory_limit(32 * 1024 * 1024)?;
        let budget = Rc::new(Cell::new(0));
        let counter = budget.clone();
        lua.set_hook(
            HookTriggers::new().every_nth_instruction(10_000),
            move |_, _| {
                counter.set(counter.get() + 1);
                if counter.get() > 100 {
                    return Err(error("Lua instruction budget exceeded"));
                }
                Ok(VmState::Continue)
            },
        )?;
        let staged = Rc::new(RefCell::new(resources.clone()));
        let globals = lua.globals();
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
            "over",
            lua.create_function(|_, (bottom, top): (AnyUserData, AnyUserData)| {
                Ok(LuaImage(graph::over(image(bottom)?, image(top)?)))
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
        let result: Table = lua.scope(|scope| {
            globals.set(
                "resource",
                scope.create_function_mut(
                    |_, (name, w, h): (String, Option<u32>, Option<u32>)| {
                        let size = match (w, h) {
                            (None, None) => None,
                            (Some(w), Some(h)) => Some((w, h)),
                            _ => {
                                return Err(error(
                                    "resource needs both width and height, or neither",
                                ));
                            }
                        };
                        let id = resolver(&mut staged.borrow_mut(), &name, size).map_err(error)?;
                        Ok(LuaImage(graph::resource(id)))
                    },
                )?,
            )?;
            globals.set(
                "resources",
                scope.create_function_mut(|lua, ()| {
                    let entries = lua.create_table()?;
                    for (index, info) in catalog(&staged.borrow())
                        .map_err(error)?
                        .into_iter()
                        .enumerate()
                    {
                        let entry = lua.create_table()?;
                        entry.set("path", info.path)?;
                        entry.set("loaded", info.id.is_some())?;
                        entry.set("dirty", info.dirty)?;
                        if let Some((width, height)) = info.size {
                            entry.set("width", width)?;
                            entry.set("height", height)?;
                        }
                        if let Some(id) = info.id {
                            entry.set("image", LuaImage(graph::resource(id)))?;
                        }
                        entries.raw_set(index + 1, entry)?;
                    }
                    Ok(entries)
                })?,
            )?;
            lua.load(source).set_name(name).eval()
        })?;
        for name in ["resource", "resources"] {
            globals.set(
                name,
                lua.create_function(|_, _: mlua::MultiValue| -> mlua::Result<()> {
                    Err(error(
                        "persistent resources can only be queried or declared during document load",
                    ))
                })?,
            )?;
        }
        let display = image(result.get("image")?)?;
        let edit: Table = result.get("edit")?;
        let target = resource_id(edit.get("resource")?)?;
        let path: Option<Table> = edit.get("path")?;
        let mut cursor = display.clone();
        let mut maps = Vec::new();
        if let Some(path) = path {
            if path.raw_len() > 128 {
                return Err(error("edit path exceeds 128 nodes"));
            }
            for child in path.sequence_values::<u32>() {
                maps.push(clip_map(&cursor, &staged.borrow())?);
                cursor = match (cursor.as_ref(), child?) {
                    (Node::Over { bottom, .. } | Node::Mix { bottom, .. }, 1) => bottom.clone(),
                    (Node::Over { top, .. } | Node::Mix { top, .. }, 2) => top.clone(),
                    (Node::Mix { mask, .. }, 3) => mask.clone(),
                    (Node::Normalize { weight, .. }, 2) => weight.clone(),
                    (
                        Node::Opacity { input, .. }
                        | Node::Pigment { input, .. }
                        | Node::Normalize { input, .. },
                        1,
                    ) => input.clone(),
                    (Node::Mesh { input, mapping, .. }, 1) => {
                        maps.push(mapping.clone());
                        input.clone()
                    }
                    _ => return Err(error("invalid edit occurrence path")),
                };
            }
        }
        if !matches!(cursor.as_ref(),Node::Resource(id) if *id==target) {
            return Err(error(
                "edit.path must identify the selected resource occurrence",
            ));
        }
        maps.push(clip_map(&cursor, &staged.borrow())?);
        let (width, height) =
            graph::validate(&display, &staged.borrow().snapshot()).map_err(error)?;
        let on_stroke = result.get("on_stroke")?;
        *resources = staged.borrow().clone();
        Ok(Self {
            lua,
            on_stroke,
            budget,
            next_temporary_id: Rc::new(Cell::new(usize::MAX)),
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

    fn make_plan(
        &self,
        resources: &ResourceStore,
        radius_scale: f32,
        selected_color: Option<Color>,
    ) -> mlua::Result<StrokePlan> {
        self.budget.set(0);
        let original = resources.get(self.target).map_err(error)?;
        let context = self.lua.create_table()?;
        context.set(
            "original",
            LuaImage(Arc::new(Node::Snapshot(original.clone()))),
        )?;
        context.set("target", LuaImage(graph::resource(self.target)))?;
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
        let temporary = Rc::new(RefCell::new(HashMap::new()));
        let temp = temporary.clone();
        let allowed = Rc::new(Cell::new(true));
        let live = allowed.clone();
        let next_id = self.next_temporary_id.clone();
        let width = original.width;
        let height = original.height;
        context.set(
            "temporary",
            self.lua.create_function(move |_, ()| {
                if !live.get() {
                    return Err(error("temporary resource scope has ended"));
                }
                let mut temp = temp.borrow_mut();
                if temp.len() >= 16 {
                    return Err(error("at most 16 temporary resources per stroke"));
                }
                let id = next_id.get();
                if id < 1024 {
                    return Err(error("temporary resource IDs exhausted"));
                }
                next_id.set(id - 1);
                temp.insert(id, Arc::new(ResourceVersion::new(width, height)));
                Ok(LuaImage(graph::resource(id)))
            })?,
        )?;
        let templates = Rc::new(RefCell::new(Vec::new()));
        let declared = templates.clone();
        let declaring = allowed.clone();
        let recording = Rc::new(RefCell::new(None::<DabCalls>));
        let recorder = recording.clone();
        context.set(
            "stamp",
            self.lua.create_function(move |lua, entry: Table| {
                if !declaring.get() {
                    return Err(error("stamp declaration scope has ended"));
                }
                if declared.borrow().len() >= 64 {
                    return Err(error("at most 64 stamp bindings per stroke"));
                }
                let stamp = Stamp {
                    target: resource_id(entry.get("target")?)?,
                    image: image(entry.get("image")?)?,
                    radius: entry.get("radius")?,
                    amount: 1.0,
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
                declared.borrow_mut().push(stamp.clone());
                let recorder = recorder.clone();
                lua.create_function(move |_, parameters: Table| {
                    let position = recorder
                        .borrow()
                        .as_ref()
                        .ok_or_else(|| error("stamp handle is outside its stroke callback"))?
                        .position;
                    let mut call = stamp.clone();
                    call.amount = parameters.get("amount")?;
                    if !call.amount.is_finite() || call.amount < 0.0 {
                        return Err(error("stamp amount must be finite and nonnegative"));
                    }
                    if let Some(radius) = parameters.get::<Option<f32>>("radius")? {
                        if !radius.is_finite() || radius <= 0.0 {
                            return Err(error("stamp radius must be finite and positive"));
                        }
                        call.radius = radius;
                    }
                    if let Some(offset) = parameters.get::<Option<Table>>("offset")? {
                        call.offset = point(offset)?;
                    }
                    if let Some(offset) = parameters.get::<Option<Table>>("sample_offset")? {
                        call.sample_offset = point(offset)?;
                    }
                    if let Some(value) = parameters.get::<Option<Table>>("transform")? {
                        call.transform = transform(value)?;
                        Stamp::validate_transform(call.transform).map_err(error)?;
                    }
                    let position = parameters
                        .get::<Option<Table>>("position")?
                        .map(point)
                        .transpose()?
                        .unwrap_or(position);
                    let mut recording = recorder.borrow_mut();
                    let calls = &mut recording.as_mut().unwrap().stamps;
                    if calls.len() >= 128 {
                        return Err(error("at most 128 stamp calls per dab"));
                    }
                    calls.push((call, position));
                    Ok(())
                })
            })?,
        )?;
        let result = self.on_stroke.call::<Table>(context);
        allowed.set(false);
        let result = result?;
        let draft = image(result.get("draft")?)?;
        let program: Table = result.get("program")?;
        let stamps = templates.borrow().clone();
        let on_dab = DabProgram {
            lua: self.lua.clone(),
            function: Some(program.get("on_dab")?),
            budget: self.budget.clone(),
            recording,
        };
        let temporary = temporary.borrow().clone();
        Ok(StrokePlan {
            target: self.target,
            draft,
            temporary,
            brush: BrushPlan {
                spacing: program.get("spacing")?,
                interval: program.get("interval")?,
                stamps,
                on_dab: Some(on_dab),
            },
        })
    }
}
