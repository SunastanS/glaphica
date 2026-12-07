use crate::workspace::Workspace;
use glaphica_lua::Document;
use glaphica_render::storage::{ResourceId, ResourceStore};
use mlua::{Function, Lua, Table, UserData, UserDataMethods};
use std::{cell::RefCell, rc::Rc};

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
            this.ui.add_sized(this.row_size(), egui::Label::new(text).truncate());
            Ok(())
        });
        methods.add_method_mut("button", |_, this, text: String| {
            Ok(this.ui.add_sized(this.row_size(), egui::Button::new(text).truncate()).clicked())
        });
        methods.add_method_mut("selectable", |_, this, (text, selected): (String, bool)| {
            Ok(this.ui.add_sized(this.row_size(), egui::Button::selectable(selected, text).truncate()).clicked())
        });
        methods.add_method_mut("text_edit", |_, this, mut text: String| {
            this.ui.text_edit_singleline(&mut text);
            Ok(text)
        });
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
            let tail = this.list_tail.take().ok_or_else(|| mlua::Error::runtime("no open list"))?;
            this.ui.add_space(tail);
            Ok(())
        });
    }
}

pub struct Panel {
    lua: Lua,
    draw: Function,
    budget: Rc<std::cell::Cell<u32>>,
    filter: Option<String>,
    matches: Vec<(String, ResourceId)>,
}

impl Panel {
    pub fn load(source: &str) -> mlua::Result<Self> {
        let (lua, budget) = glaphica_lua::script_vm()?;
        let draw = lua.load(source).set_name("UI script").eval()?;
        Ok(Self { lua, draw, budget, filter: None, matches: Vec::new() })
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
        let selection = self.lua.scope(|scope| {
            let view = self.lua.create_table()?;
            view.set("can_select_target", document.allows_target_selection())?;
            view.set("resource_count", scope.create_function_mut(|_, (_, query): (Table, String)| {
                let mut rows = rows.borrow_mut();
                if filter.as_ref() != Some(&query) {
                    rows.clear();
                    rows.extend(workspace.resource_names().filter(|(name, _)| name.contains(&query))
                        .map(|(name, id)| (name.to_owned(), id)));
                    *filter = Some(query);
                }
                Ok(rows.len())
            })?)?;
            view.set("resource_at", scope.create_function(|_, (_, index): (Table, usize)| {
                let rows = rows.borrow();
                let (name, id) = index.checked_sub(1).and_then(|i| rows.get(i))
                    .ok_or_else(|| mlua::Error::runtime("resource row outside filtered list"))?;
                Ok((*id, name.clone()))
            })?)?;
            let raw_ui = scope.create_userdata(PanelUi { ui, list_tail: None })?;
            self.draw.call::<(Option<ResourceId>, Option<usize>)>((raw_ui, view))
        }).map_err(|error| error.to_string())?;
        if let (Some(id), occurrence) = selection {
            let occurrence = occurrence.unwrap_or(1);
            if occurrence == 0 { return Err("target occurrence starts at one".into()); }
            document.select_target(id, occurrence, resources)?;
        }
        Ok(())
    }
}
