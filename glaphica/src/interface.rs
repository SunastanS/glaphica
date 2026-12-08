use crate::{
    rig::Part,
    studio::{Mode, Studio},
    workspace::Workspace,
};
use egui::{Button, Color32, Label, RichText};
use glaphica_lua::Document;
use glaphica_render::storage::{ResourceId, ResourceStore};
use mlua::{Function, Lua, Table, UserData, UserDataMethods, Value};
use std::{cell::RefCell, rc::Rc};

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Init,
    Mode(String),
    Select(String),
    Brush(String),
    Tool(String),
    Radius(f32),
    Color([f32; 4]),
    Pivot([f32; 3]),
    Remove,
    Subdivide,
    ExportPose(String),
    Pose {
        blink: f32,
        yaw: f32,
        pitch: f32,
    },
    PickVertex(usize),
    SetVertex {
        index: usize,
        closed: bool,
        point: [f32; 3],
    },
    SetKey {
        closed: bool,
        points: Vec<[f32; 3]>,
    },
    Visible(bool),
    Turn(bool),
    Order(i32),
    New(String),
    Import {
        name: String,
        path: String,
    },
    Export(String),
    Play,
    Save,
    Undo,
    Redo,
}

fn index0(index: usize) -> mlua::Result<usize> {
    index
        .checked_sub(1)
        .ok_or_else(|| mlua::Error::runtime("indices start at one"))
}

fn decode_actions(list: Option<Table>) -> mlua::Result<Vec<Action>> {
    let Some(list) = list else {
        return Ok(Vec::new());
    };
    let count = list.raw_len();
    if count > 128 || list.clone().pairs::<Value, Value>().count() != count {
        return Err(mlua::Error::runtime(
            "return a dense list of at most 128 commands",
        ));
    }
    (1..=count)
        .map(|i| {
            let cmd: Table = list.raw_get(i)?;
            let boolean = |key| match cmd.raw_get::<Value>(key)? {
                Value::Boolean(b) => Ok(b),
                _ => Err(mlua::Error::runtime(format!("{key} must be a boolean"))),
            };
            Ok(match cmd.raw_get::<String>("op")?.as_str() {
                "mode" => Action::Mode(cmd.raw_get("value")?),
                "select" => Action::Select(cmd.raw_get("value")?),
                "brush" => Action::Brush(cmd.raw_get("value")?),
                "tool" => Action::Tool(cmd.raw_get("value")?),
                "radius" => {
                    let value = cmd.raw_get("value")?;
                    if !(0.125..=8.0).contains(&value) {
                        return Err(mlua::Error::runtime("brush size must be in [0.125, 8]"));
                    }
                    Action::Radius(value)
                }
                "color" => {
                    let rgba: [f32; 4] = cmd.raw_get("value")?;
                    if !rgba.iter().all(|v| (0.0..=1.0).contains(v)) {
                        return Err(mlua::Error::runtime(
                            "expected straight linear RGBA in [0, 1]",
                        ));
                    }
                    Action::Color(rgba)
                }
                "pose" => Action::Pose {
                    blink: cmd.raw_get("blink")?,
                    yaw: cmd.raw_get("yaw")?,
                    pitch: cmd.raw_get("pitch")?,
                },
                "pick_vertex" => Action::PickVertex(index0(cmd.raw_get("index")?)?),
                "vertex" => Action::SetVertex {
                    index: index0(cmd.raw_get("index")?)?,
                    closed: boolean("closed")?,
                    point: cmd.raw_get("point")?,
                },
                "key" => {
                    let points: Table = cmd.raw_get("points")?;
                    let n = points.raw_len();
                    if !(1..=4096).contains(&n)
                        || points.clone().pairs::<Value, Value>().count() != n
                    {
                        return Err(mlua::Error::runtime(
                            "key expects a dense array of 1–4096 XYZ points",
                        ));
                    }
                    Action::SetKey {
                        closed: boolean("closed")?,
                        points: (1..=n)
                            .map(|i| points.raw_get(i))
                            .collect::<mlua::Result<_>>()?,
                    }
                }
                "visible" => Action::Visible(boolean("value")?),
                "turn" => Action::Turn(boolean("value")?),
                "order" => Action::Order(cmd.raw_get("value")?),
                "new" => Action::New(cmd.raw_get("value")?),
                "import" => Action::Import {
                    name: cmd.raw_get("name")?,
                    path: cmd.raw_get("path")?,
                },
                "export" => Action::Export(cmd.raw_get("value")?),
                "export_pose" => Action::ExportPose(cmd.raw_get("value")?),
                "pivot" => Action::Pivot(cmd.raw_get("value")?),
                "subdivide" => Action::Subdivide,
                "remove" => Action::Remove,
                "init" => Action::Init,
                "play" => Action::Play,
                "save" => Action::Save,
                "undo" => Action::Undo,
                "redo" => Action::Redo,
                op => {
                    return Err(mlua::Error::runtime(format!(
                        "unknown studio command '{op}'"
                    )));
                }
            })
        })
        .collect()
}

const MINT: Color32 = Color32::from_rgb(158, 227, 207);

fn studio_style(ui: &mut egui::Ui) {
    let style = ui.style_mut();
    style.spacing.item_spacing = egui::vec2(4.0, 4.0);
    style.spacing.interact_size.y = 25.0;
    style.spacing.button_padding.x = 5.0;
    let v = &mut style.visuals;
    v.override_text_color = Some(Color32::from_rgb(230, 236, 238));
    v.weak_text_color = Some(Color32::from_rgb(170, 186, 193));
    v.selection.bg_fill = Color32::from_rgb(43, 86, 80);
    v.selection.stroke = egui::Stroke::new(1.0, MINT);
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(46, 59, 68);
    v.widgets.inactive.bg_fill = Color32::from_rgb(61, 76, 84);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(62, 82, 91);
    v.widgets.noninteractive.bg_stroke.color = Color32::from_rgb(57, 72, 79);
    v.extreme_bg_color = Color32::from_rgb(15, 23, 28);
    v.slider_trailing_fill = true;
}

fn part_info(lua: &Lua, part: &Part) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set("name", part.resource.as_str())?;
    t.set("visible", part.visible)?;
    t.set("turn", part.turn)?;
    t.set("vertices", part.uv.len())?;
    Ok(t)
}

fn opt<T: mlua::FromLua>(options: &Option<Table>, key: &str) -> mlua::Result<Option<T>> {
    match options {
        Some(table) => table.raw_get(key),
        None => Ok(None),
    }
}

fn display_color([r, g, b, a]: [f32; 4]) -> Color32 {
    egui::Rgba::from_rgba_unmultiplied(r, g, b, a).into()
}

struct PanelUi<'a> {
    ui: &'a mut egui::Ui,
    list_tail: Option<f32>,
}

impl PanelUi<'_> {
    fn row_size(&self) -> egui::Vec2 {
        egui::vec2(self.ui.available_width(), self.ui.spacing().interact_size.y)
    }
}

impl UserData for PanelUi<'_> {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method_mut("label", |_, this, text: String| {
            this.ui
                .add_sized(this.row_size(), egui::Label::new(text).truncate());
            Ok(())
        });
        methods.add_method_mut("button", |_, this, text: String| {
            Ok(this
                .ui
                .add_sized(this.row_size(), egui::Button::new(text).truncate())
                .clicked())
        });
        methods.add_method_mut("selectable", |_, this, (text, selected): (String, bool)| {
            Ok(this
                .ui
                .add_sized(
                    this.row_size(),
                    egui::Button::selectable(selected, text).truncate(),
                )
                .clicked())
        });
        methods.add_method_mut(
            "heading",
            |_, this, (text, opts): (String, Option<Table>)| {
                let kind: Option<String> = opt(&opts, "kind")?;
                let detail: Option<String> = opt(&opts, "detail")?;
                let title = match kind.as_deref() {
                    Some("title") => RichText::new(text).size(23.0).strong(),
                    Some("eyebrow") => RichText::new(text)
                        .size(11.5)
                        .extra_letter_spacing(1.0)
                        .color(MINT),
                    _ => {
                        this.ui.add_space(4.0);
                        this.ui.separator();
                        RichText::new(text).size(15.0).strong()
                    }
                };
                this.ui.horizontal(|ui| {
                    ui.add(Label::new(title).truncate());
                    if let Some(detail) = detail {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add(Label::new(RichText::new(detail).size(11.0).weak()).truncate());
                        });
                    }
                });
                Ok(())
            },
        );
        methods.add_method_mut("muted", |_, this, text: String| {
            this.ui
                .add(Label::new(RichText::new(&text).size(12.5).weak()).truncate())
                .on_hover_text(text);
            Ok(())
        });
        methods.add_method_mut(
            "row",
            |_, this, (labels, selected, opts): (Vec<String>, Option<String>, Option<Table>)| {
                if labels.is_empty() || labels.len() > 12 {
                    return Err(mlua::Error::runtime("a button row takes 1 to 12 labels"));
                }
                let disabled: Option<Table> = opt(&opts, "disabled")?;
                let height = this.ui.spacing().interact_size.y;
                let gap = this.ui.spacing().item_spacing.x;
                let width =
                    ((this.ui.available_width() + gap) / labels.len() as f32 - gap).max(1.0);
                this.ui
                    .horizontal(|ui| {
                        let mut clicked = None;
                        for text in labels {
                            let mut button = Button::new(text.as_str()).truncate();
                            if let Some(selected) = &selected {
                                button = button.selected(selected == &text);
                            }
                            let enabled = !opt::<bool>(&disabled, &text)?.unwrap_or(false);
                            let response = ui
                                .add_enabled_ui(enabled, |ui| ui.add_sized([width, height], button))
                                .inner;
                            if response.clicked() {
                                clicked = Some(text);
                            }
                        }
                        Ok(clicked)
                    })
                    .inner
            },
        );
        methods.add_method_mut(
            "slider",
            |_, this, (text, mut value, min, max, opts): (String, f32, f32, f32, Option<Table>)| {
                if !value.is_finite() || !min.is_finite() || !max.is_finite() || min >= max {
                    return Err(mlua::Error::runtime(
                        "slider requires finite values and min < max",
                    ));
                }
                let suffix = opt::<String>(&opts, "suffix")?.unwrap_or_default();
                let decimals = opt::<usize>(&opts, "decimals")?.unwrap_or(2).min(6);
                let logarithmic = opt::<bool>(&opts, "logarithmic")?.unwrap_or(false);
                let changed = this
                    .ui
                    .horizontal(|ui| {
                        ui.add_sized(
                            [52.0, ui.spacing().interact_size.y],
                            Label::new(text).halign(egui::Align::Min).truncate(),
                        );
                        ui.spacing_mut().slider_width = (ui.available_width() - 66.0).max(20.0);
                        ui.add(
                            egui::Slider::new(&mut value, min..=max)
                                .max_decimals(decimals)
                                .suffix(suffix)
                                .logarithmic(logarithmic)
                                .clamping(egui::SliderClamping::Edits),
                        )
                        .changed()
                    })
                    .inner;
                Ok(changed.then_some(value))
            },
        );
        methods.add_method_mut(
            "palette",
            |_, this, (label, rgba, colors): (String, [f32; 4], Vec<[f32; 4]>)| {
                if colors.len() > 12 {
                    return Err(mlua::Error::runtime(
                        "a palette row takes at most 12 swatches",
                    ));
                }
                let result = this.ui.horizontal(|ui| {
                    let h = ui.spacing().interact_size.y;
                    let [r, g, b, _] = rgba;
                    let ink = if 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.179 {
                        Color32::BLACK
                    } else {
                        Color32::WHITE
                    };
                    let well = Button::new(RichText::new(label).color(ink))
                        .fill(display_color([r, g, b, 1.0]));
                    let mix = ui
                        .add_sized([88.0, h], well)
                        .on_hover_text("Edit color channels")
                        .clicked();
                    let mut picked = None;
                    let gap = ui.spacing().item_spacing.x;
                    let width =
                        ((ui.available_width() + gap) / colors.len().max(1) as f32 - gap).max(1.0);
                    for color in colors {
                        let selected = color == rgba;
                        let stroke = if selected {
                            egui::Stroke::new(2.0, MINT)
                        } else {
                            egui::Stroke::NONE
                        };
                        if ui
                            .add_sized(
                                [width, h],
                                Button::new("").fill(display_color(color)).stroke(stroke),
                            )
                            .clicked()
                        {
                            picked = Some(color);
                        }
                    }
                    (picked, mix)
                });
                Ok(result.inner)
            },
        );
        methods.add_method_mut(
            "item",
            |_, this, (label, selected, detail): (String, bool, Option<String>)| {
                let text = RichText::new(&label);
                let mut button = Button::selectable(selected, text).truncate();
                if let Some(detail) = detail {
                    button = button.shortcut_text(RichText::new(detail).size(11.5));
                }
                Ok(this
                    .ui
                    .add_sized(this.row_size(), button)
                    .on_hover_text(label)
                    .clicked())
            },
        );
        methods.add_method_mut(
            "text_edit",
            |_, this, (mut text, opts): (String, Option<Table>)| {
                let mut edit = egui::TextEdit::singleline(&mut text).desired_width(f32::INFINITY);
                if let Some(hint) = opt::<String>(&opts, "hint")? {
                    edit = edit.hint_text(hint);
                }
                if let Some(id) = opt::<String>(&opts, "id")? {
                    edit = edit.id_salt(id);
                }
                this.ui.add(edit);
                Ok(text)
            },
        );
        methods.add_method_mut("begin_list", |_, this, (_id, count): (String, usize)| {
            if this.list_tail.is_some() {
                return Err(mlua::Error::runtime("lists cannot nest"));
            }
            let top = this.ui.next_widget_position().y;
            let stride = this.row_size().y + this.ui.spacing().item_spacing.y;
            let clip = this.ui.clip_rect();
            let start = (((clip.top() - top) / stride).floor() as usize).min(count);
            let end = (((clip.bottom() - top) / stride).ceil() as usize).min(count);
            this.ui.add_space(start as f32 * stride);
            this.ui.skip_ahead_auto_ids(start);
            this.list_tail = Some((count - end) as f32 * stride);
            Ok((start + 1, end))
        });
        methods.add_method_mut("end_list", |_, this, ()| {
            let tail = this
                .list_tail
                .take()
                .ok_or_else(|| mlua::Error::runtime("no open list"))?;
            this.ui.add_space(tail);
            Ok(())
        });
    }
}

pub struct StudioPointer {
    pub phase: &'static str,
    pub pos: [f32; 2],
    pub pressure: Option<f32>,
}

enum StudioInput<'a> {
    Draw(&'a mut egui::Ui),
    Pointer(StudioPointer),
}

pub struct Panel {
    lua: Lua,
    draw: Function,
    pointer: Option<Function>,
    budget: Rc<std::cell::Cell<u32>>,
    filter: Option<String>,
    matches: Vec<(String, ResourceId)>,
}

impl Panel {
    pub fn load(source: &str) -> mlua::Result<Self> {
        let (lua, budget) = glaphica_lua::script_vm()?;
        let entry = lua
            .load(source)
            .set_name("UI script")
            .set_mode(mlua::ChunkMode::Text)
            .eval()?;
        let (draw, pointer) = match entry {
            Value::Function(f) => (f, None),
            Value::Table(t) => (t.get("draw")?, t.get("pointer")?),
            _ => {
                return Err(mlua::Error::runtime(
                    "panel must return a draw function or {draw, pointer}",
                ));
            }
        };
        Ok(Self {
            lua,
            draw,
            pointer,
            budget,
            filter: None,
            matches: Vec::new(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn frame_studio(
        &mut self,
        ui: &mut egui::Ui,
        workspace: &Workspace,
        document: &Document,
        studio: &Studio,
        radius: f32,
        color: [f32; 4],
        status: &str,
    ) -> Result<Vec<Action>, String> {
        studio_style(ui);
        self.run_studio(
            StudioInput::Draw(ui),
            workspace,
            document,
            studio,
            radius,
            color,
            status,
        )
    }

    pub fn has_pointer(&self) -> bool {
        self.pointer.is_some()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn pointer_studio(
        &mut self,
        event: StudioPointer,
        workspace: &Workspace,
        document: &Document,
        studio: &Studio,
        radius: f32,
        color: [f32; 4],
        status: &str,
    ) -> Result<Vec<Action>, String> {
        self.run_studio(
            StudioInput::Pointer(event),
            workspace,
            document,
            studio,
            radius,
            color,
            status,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn run_studio(
        &self,
        input: StudioInput<'_>,
        workspace: &Workspace,
        document: &Document,
        studio: &Studio,
        radius: f32,
        color: [f32; 4],
        status: &str,
    ) -> Result<Vec<Action>, String> {
        self.budget.set(0);
        let parts = &studio.rig.parts;
        let selected = parts
            .iter()
            .rev()
            .enumerate()
            .find(|(_, p)| studio.selected.as_deref() == Some(p.resource.as_str()));
        let filtered = RefCell::new(None::<Vec<usize>>);
        self.lua
            .scope(|scope| {
                let lua = &self.lua;
                let view = lua.create_table()?;
                let folder = workspace
                    .root()
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Workspace");
                view.set("workspace", folder)?;
                view.set("size", studio.rig.size)?;
                view.set("pivot", studio.rig.pivot)?;
                view.set("revision", studio.revision())?;
                view.set("layer_total", parts.len())?;
                view.set(
                    "mode",
                    match studio.mode {
                        Mode::Paint => "Paint",
                        Mode::Open => "Open",
                        Mode::Closed => "Closed",
                        Mode::Preview => "Preview",
                        Mode::Tool => "Tool",
                    },
                )?;
                view.set("tool", studio.tool.as_deref())?;
                view.set("brush", studio.brush.as_str())?;
                view.set("tools", lua.create_sequence_from(document.tool_names())?)?;
                view.set("can_select_tool", document.allows_tool_selection())?;
                view.set("can_select_target", document.allows_target_selection())?;
                view.set(
                    "target",
                    document.target.and_then(|id| {
                        workspace
                            .resource_names()
                            .find(|(_, r)| *r == id)
                            .map(|(name, _)| name)
                    }),
                )?;
                view.set("radius", radius)?;
                view.set("color", color)?;
                view.set("playing", studio.playing)?;
                view.set("status", status)?;
                let pose = studio.display_pose();
                let params = lua.create_table()?;
                params.set("blink", pose.blink)?;
                params.set("yaw", pose.yaw)?;
                params.set("pitch", pose.pitch)?;
                view.set("pose", params)?;
                view.set("selected", studio.selected.as_deref())?;
                view.set("vertex", studio.vertex.map(|i| i + 1))?;
                if let Some((row, p)) = selected {
                    let part = part_info(lua, p)?;
                    part.set("position", row + 1)?;
                    if let Some((w, h)) = workspace
                        .resource_names()
                        .find(|(name, _)| *name == p.resource)
                        .and_then(|(_, id)| document.resource_size(id))
                    {
                        part.set("size", [w, h])?;
                    }
                    view.set("part", part)?;
                }
                view.set(
                    "vertex_at",
                    scope.create_function(|lua, (_, index): (Table, usize)| {
                        let i = index0(index)?;
                        let (_, p) = selected
                            .filter(|(_, p)| i < p.uv.len())
                            .ok_or_else(|| mlua::Error::runtime("vertex outside selected mesh"))?;
                        let point = lua.create_table()?;
                        point.set("open", p.open[i])?;
                        point.set("closed", p.closed[i])?;
                        point.set("uv", p.uv[i])?;
                        Ok(point)
                    })?,
                )?;
                view.set(
                    "layer_count",
                    scope.create_function(|_, (_, query): (Table, String)| {
                        let needle = query.trim().to_lowercase();
                        let mut rows = filtered.borrow_mut();
                        *rows = (!needle.is_empty()).then(|| {
                            parts
                                .iter()
                                .enumerate()
                                .rev()
                                .filter(|(_, p)| p.resource.to_lowercase().contains(&needle))
                                .map(|(i, _)| i)
                                .collect()
                        });
                        Ok(rows.as_ref().map_or(parts.len(), Vec::len))
                    })?,
                )?;
                view.set(
                    "layer_at",
                    scope.create_function(|lua, (_, index): (Table, usize)| {
                        let i = index0(index)?;
                        let index = match filtered.borrow().as_ref() {
                            Some(rows) => rows.get(i).copied(),
                            None => parts.len().checked_sub(index),
                        }
                        .ok_or_else(|| mlua::Error::runtime("layer row outside filtered list"))?;
                        part_info(lua, &parts[index])
                    })?,
                )?;
                let edits = match input {
                    StudioInput::Draw(ui) => {
                        let raw_ui = scope.create_userdata(PanelUi {
                            ui,
                            list_tail: None,
                        })?;
                        self.draw.call((raw_ui, view))?
                    }
                    StudioInput::Pointer(e) => {
                        let pointer = self.pointer.as_ref().ok_or_else(|| {
                            mlua::Error::runtime("this panel has no pointer callback")
                        })?;
                        let event = lua.create_table()?;
                        event.set("phase", e.phase)?;
                        event.set("pos", e.pos)?;
                        event.set("pressure", e.pressure)?;
                        pointer.call((event, view))?
                    }
                };
                decode_actions(edits)
            })
            .map_err(|e| e.to_string())
    }

    pub fn frame(
        &mut self,
        ui: &mut egui::Ui,
        workspace: &Workspace,
        document: &mut Document,
        resources: &ResourceStore,
    ) -> Result<(), String> {
        self.budget.set(0);
        let rows = RefCell::new(&mut self.matches);
        let filter = &mut self.filter;
        let selection =
            self.lua
                .scope(|scope| {
                    let view = self.lua.create_table()?;
                    view.set("can_select_target", document.allows_target_selection())?;
                    view.set(
                        "resource_count",
                        scope.create_function_mut(|_, (_, query): (Table, String)| {
                            let mut rows = rows.borrow_mut();
                            if filter.as_ref() != Some(&query) {
                                rows.clear();
                                rows.extend(
                                    workspace
                                        .resource_names()
                                        .filter(|(name, _)| name.contains(&query))
                                        .map(|(name, id)| (name.to_owned(), id)),
                                );
                                *filter = Some(query);
                            }
                            Ok(rows.len())
                        })?,
                    )?;
                    view.set(
                        "resource_at",
                        scope.create_function(|_, (_, index): (Table, usize)| {
                            let rows = rows.borrow();
                            let (name, id) =
                                index.checked_sub(1).and_then(|i| rows.get(i)).ok_or_else(
                                    || mlua::Error::runtime("resource row outside filtered list"),
                                )?;
                            Ok((*id, name.clone()))
                        })?,
                    )?;
                    let raw_ui = scope.create_userdata(PanelUi {
                        ui,
                        list_tail: None,
                    })?;
                    self.draw
                        .call::<(Option<ResourceId>, Option<usize>)>((raw_ui, view))
                })
                .map_err(|error| error.to_string())?;
        if let (Some(id), occurrence) = selection {
            let occurrence = occurrence.unwrap_or(1);
            if occurrence == 0 {
                return Err("target occurrence starts at one".into());
            }
            document.select_target(id, occurrence, resources)?;
        }
        Ok(())
    }
}
