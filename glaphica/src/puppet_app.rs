use super::*;
use std::result::Result;

pub(super) const PANEL_WIDTH: f32 = 280.0;

pub(super) fn stage_labels(
    p: &egui::Painter,
    rect: egui::Rect,
    studio: &Studio,
    ws: &Workspace,
    zoom: f32,
) {
    use egui::{Align2, Color32, FontId, Rect, pos2};
    let (x, y) = (rect.left(), rect.top());
    let band = Color32::from_rgb(26, 33, 39);
    let light = Color32::from_rgb(180, 200, 199);
    let accent = Color32::from_rgb(115, 216, 192);
    let head = Rect::from_min_max(rect.min, pos2(rect.right(), y + 31.0));
    let foot = Rect::from_min_max(pos2(x, rect.bottom() - 24.0), rect.max);
    p.rect_filled(head, 0.0, band);
    p.rect_filled(foot, 0.0, band);
    p.circle_filled(pos2(x + 16.0, head.center().y), 3.0, accent);
    let title = ws.root().file_name().unwrap_or_default().to_string_lossy();
    p.text(
        pos2(x + 29.0, head.center().y),
        Align2::LEFT_CENTER,
        format!("ARTBOARD   /   {title}"),
        FontId::proportional(13.0),
        light,
    );
    let name = match studio.mode {
        Mode::Paint => "MATERIAL",
        Mode::Open => "OPEN KEYFORM",
        Mode::Closed => "CLOSED KEYFORM",
        Mode::Preview => "POSE PREVIEW",
        Mode::Tool => "PLUGIN TOOL",
    };
    if rect.width() > 390.0 {
        p.text(
            pos2(rect.right() - 13.0, head.center().y),
            Align2::RIGHT_CENTER,
            name,
            FontId::monospace(11.0),
            accent,
        );
        p.text(
            pos2(rect.right() - 13.0, foot.center().y),
            Align2::RIGHT_CENTER,
            format!(
                "{} × {}   |   {:.0}%",
                studio.rig.size[0],
                studio.rig.size[1],
                zoom * 100.0
            ),
            FontId::monospace(11.0),
            light,
        );
    }
    let hint = match studio.mode {
        Mode::Paint => "Drag to paint  ·  [ ] brush size  ·  F fit",
        Mode::Tool => studio.tool.as_deref().unwrap_or("Canvas tool"),
        Mode::Open | Mode::Closed => "Drag a control point  ·  Esc cancel  ·  Ctrl+Z undo",
        Mode::Preview => "Drag to turn head  ·  Space play / pause  ·  F fit",
    };
    p.text(
        pos2(x + 14.0, foot.center().y),
        Align2::LEFT_CENTER,
        hint,
        FontId::proportional(11.0),
        light,
    );
}

impl App {
    pub(super) fn bind_studio(
        doc: &mut Document,
        engine: &Engine,
        studio: &mut Studio,
    ) -> Result<(), String> {
        if doc.allows_target_selection() {
            if let Some(part) = studio.selected_part().filter(|p| p.visible) {
                let target = engine
                    .resources
                    .find(&part.resource)
                    .ok_or("missing selected material")?;
                doc.select_target(target, 1, &engine.resources)?;
            } else {
                doc.target = None;
            }
        }
        let brush = doc
            .tool_names()
            .find(|name| *name == studio.brush)
            .or_else(|| doc.tool_names().next())
            .map(str::to_owned);
        if doc.allows_tool_selection()
            && let Some(brush) = brush
        {
            doc.select_tool(&brush)?;
            studio.brush = brush;
        }
        Ok(())
    }

    // Build against the last *accepted* script. An invalid file being edited on disk
    // must not freeze the model, publish a partial pose or discard unsaved strokes.
    fn model_frame(
        &self,
        source: &str,
        studio: &mut Studio,
    ) -> Result<(Document, GpuImage), String> {
        let image = studio.display_rig().image(&self.engine.resources)?;
        let mut doc = Document::load_with_model(
            source,
            "puppet document",
            &self.engine.resources,
            Some(image),
        )?;
        Self::bind_studio(&mut doc, &self.engine, studio)?;
        let frame = self.engine.render(&doc.image)?;
        Ok((doc, frame))
    }

    pub(super) fn publish_studio(&mut self, mut next: Studio) -> Result<(), String> {
        let old = self.studio.as_ref().unwrap();
        if old.revision() != next.revision() || old.display_pose() != next.display_pose() {
            (self.document, self.frame) = self.model_frame(&self.active_source, &mut next)?;
            self.frame_dirty = false;
        } else if old.selected != next.selected || old.brush != next.brush {
            Self::bind_studio(&mut self.document, &self.engine, &mut next)?;
        }
        if !next.playing {
            self.play_next = None;
            self.play_start = None;
        }
        self.studio = Some(next);
        self.redraw();
        Ok(())
    }

    pub(super) fn reload_puppet(&mut self, source: &str) -> Result<(), String> {
        let mut next = self.studio.clone().unwrap();
        (self.document, self.frame) = self.model_frame(source, &mut next)?;
        self.studio = Some(next);
        Ok(())
    }

    pub(super) fn remember(&mut self, kind: EditKind) {
        if self.studio.is_some() {
            self.history.truncate(self.history_pos);
            self.history.push(kind);
            if self.history.len() > 32 {
                self.history.remove(0);
            }
            self.history_pos = self.history.len();
        }
    }

    pub(super) fn history_step(&mut self, redo: bool) -> Result<(), String> {
        if self.left || self.engine.is_active() {
            return Err("Finish or cancel the gesture first".into());
        }
        if let Some(mut next) = self.studio.clone() {
            let index = if redo {
                Some(self.history_pos)
            } else {
                self.history_pos.checked_sub(1)
            };
            let Some(kind) = index.and_then(|i| self.history.get(i)).copied() else {
                self.status = if redo {
                    "Nothing to redo"
                } else {
                    "Nothing to undo"
                }
                .into();
                self.redraw();
                return Ok(());
            };
            match kind {
                EditKind::Rig => {
                    if redo {
                        next.redo();
                    } else {
                        next.undo();
                    }
                    self.publish_studio(next)?;
                }
                EditKind::Ink => {
                    if redo {
                        self.engine.redo()?;
                    } else {
                        self.engine.undo()?;
                    }
                }
            }
            self.history_pos = if redo {
                self.history_pos + 1
            } else {
                self.history_pos - 1
            };
        } else if redo {
            self.engine.redo()?;
        } else {
            self.engine.undo()?;
        }
        self.status = if redo { "Redo" } else { "Undo" }.into();
        self.refresh()
    }

    pub(super) fn studio_action(&mut self, action: Action) -> Result<(), String> {
        if self.left || self.engine.is_active() {
            return Err("Finish or cancel the current gesture first".into());
        }
        let mut next = self.studio.clone().ok_or("Open a puppet project first")?;
        let name = || {
            next.selected
                .clone()
                .ok_or_else(|| "Select a part first".to_owned())
        };
        let scalar = matches!(
            action,
            Action::Pose { .. } | Action::SetVertex { .. } | Action::Pivot(_)
        );
        let changed = match action {
            Action::Select(name) => {
                next.select(&name)?;
                false
            }
            Action::PickVertex(i) => {
                next.select_vertex(Some(i))?;
                false
            }
            Action::Tool(name) => {
                if !self.panel.as_ref().is_some_and(Panel::has_pointer) {
                    return Err("The UI plugin has no pointer handler".into());
                }
                next.set_mode(Mode::Tool);
                next.tool = Some(name);
                false
            }
            Action::Mode(mode) => {
                next.set_mode(match mode.as_str() {
                    "Paint" => Mode::Paint,
                    "Open" => Mode::Open,
                    "Closed" => Mode::Closed,
                    "Preview" => Mode::Preview,
                    _ => return Err(format!("Unknown workspace mode: {mode}")),
                });
                false
            }
            Action::Brush(brush) => {
                if !self.document.allows_tool_selection() {
                    return Err("This document explicitly binds its tool".into());
                }
                if !self.document.tool_names().any(|n| n == brush) {
                    return Err(format!("Unknown brush: {brush}"));
                }
                next.brush = brush;
                false
            }
            Action::Color(rgba) => {
                self.color = Some(rgba);
                false
            }
            Action::Radius(scale) => {
                self.radius_scale = scale;
                false
            }
            Action::SetKey { closed, points } => next.set_key(
                &name()?,
                if closed { Mode::Closed } else { Mode::Open },
                points,
            )?,
            Action::Pivot(p) => next.set_pivot(p)?,
            Action::Remove => next.remove_part(&name()?)?,
            Action::Subdivide => next.subdivide(&name()?)?,
            Action::Visible(visible) => next.set_visible(&name()?, visible)?,
            Action::Turn(turn) => next.set_turn(&name()?, turn)?,
            Action::Order(by) => next.move_part(&name()?, by as isize)?,
            Action::Pose { blink, yaw, pitch } => next.set_pose(Pose { blink, yaw, pitch })?,
            Action::SetVertex {
                index,
                closed,
                point,
            } => next.set_vertex(
                &name()?,
                if closed { Mode::Closed } else { Mode::Open },
                index,
                point,
            )?,
            Action::New(_) | Action::Import { .. } => {
                let (name, png) = match action {
                    Action::New(name) => (name, None),
                    Action::Import { name, path } => (name, Some(path)),
                    _ => unreachable!(),
                };
                if next.rig.parts.len() >= glaphica::rig::MAX_PARTS {
                    return Err("Maximum part count reached".into());
                }
                if next.rig.parts.iter().any(|p| p.resource == name) {
                    return Err(format!("Part '{name}' already exists"));
                }
                let size = if png.is_none()
                    && let Some(id) = self.engine.resources.find(&name)
                {
                    let old = self.engine.resources.get(id)?;
                    [old.width, old.height]
                } else {
                    self.workspace.add_material(
                        &mut self.engine,
                        &name,
                        next.rig.size,
                        png.as_deref(),
                    )?
                };
                let part = Part::grid(name.clone(), size, next.rig.size);
                next.add_part(part)?;
                next.select(&name)?;
                next.set_mode(Mode::Paint);
                self.status = format!("Added part · {name}");
                true
            }
            Action::Export(path) => {
                self.workspace.export_png(&self.engine, &name()?, &path)?;
                self.status = format!("Exported {path}");
                false
            }
            Action::ExportPose(path) => {
                self.update_frame()?;
                self.workspace
                    .export_pose_png(&self.engine, &self.frame, &path)?;
                self.status = format!("Exported pose · {path}");
                false
            }
            Action::Play => {
                next.set_playing(!next.playing);
                false
            }
            Action::Undo => return self.history_step(false),
            Action::Redo => return self.history_step(true),
            Action::Save => return self.save_workspace(),
            Action::Init => return Err("This project already has a puppet".into()),
        };
        let merged = changed
            && scalar
            && self.panel_drag
            && self.scalar_gesture
            && next.merge_last_scalar_edit();
        let playing = next.playing;
        self.publish_studio(next)?;
        self.scalar_gesture = scalar && self.panel_drag && (changed || self.scalar_gesture);
        if playing && self.play_start.is_none() {
            let now = Instant::now();
            self.play_start = Some(now);
            self.play_next = Some(now);
        }
        if changed && !merged {
            self.remember(EditKind::Rig);
        }
        Ok(())
    }

    pub(super) fn animate(&mut self, now: Instant) -> Result<(), String> {
        let Some(start) = self.play_start else {
            return Ok(());
        };
        let t = now.duration_since(start).as_secs_f32();
        let mut next = self.studio.clone().unwrap();
        next.set_transient_pose(Pose {
            blink: (1.0 - ((t + 0.5) % 3.4 - 1.7).abs() / 0.2).max(0.0),
            yaw: 32.0 * (0.9 * t).sin(),
            pitch: 14.0 * (0.65 * t).sin(),
        })?;
        self.publish_studio(next)?;
        self.play_next = Some(Instant::now() + Duration::from_millis(33));
        Ok(())
    }

    pub(super) fn tool_event(&mut self, phase: &'static str) -> Result<(), String> {
        use glaphica::interface::StudioPointer;
        let event = StudioPointer {
            phase,
            pos: self.view.document_point(self.cursor),
            pressure: self.pressure,
        };
        let studio = self.studio.as_ref().unwrap();
        let actions = self
            .panel
            .as_mut()
            .ok_or("No tool panel loaded")?
            .pointer_studio(
                event,
                &self.workspace,
                &self.document,
                studio,
                self.radius_scale,
                self.color.unwrap_or(PALETTE[3]),
                &self.status,
            )?;
        if phase == "cancel" || actions.is_empty() {
            return Ok(());
        }
        let mut next = studio.clone();
        let name = next
            .selected
            .clone()
            .ok_or("Select a part before using the tool")?;
        let key = |closed| if closed { Mode::Closed } else { Mode::Open };
        for action in actions {
            match action {
                Action::PickVertex(i) => { next.select_vertex(Some(i))?; }
                Action::SetVertex { index, closed, point } => { next.set_vertex(&name, key(closed), index, point)?; }
                Action::SetKey { closed, points } => { next.set_key(&name, key(closed), points)?; }
                Action::Pose { blink, yaw, pitch } => { next.set_pose(Pose {blink, yaw, pitch})?; }
                Action::Pivot(p) => { next.set_pivot(p)?; }
                _ => return Err("A canvas gesture can edit vertices, key shapes, the pivot or pose; use panels for project operations".into()),
            }
        }
        self.publish_studio(next)
    }

    pub(super) fn canvas_down(&mut self) -> Result<(), String> {
        let Some(studio) = self.studio.as_mut() else {
            return self.paint();
        };
        match studio.mode {
            Mode::Paint => self.paint(),
            Mode::Tool => {
                self.tool_base = Some(studio.clone());
                self.tool_event("begin")
            }
            Mode::Open | Mode::Closed => {
                let ppp = self
                    .renderer
                    .as_ref()
                    .map_or(1.0, |r| r.window().scale_factor() as f32)
                    * self.gui.zoom_factor();
                studio.begin_drag(
                    self.view.document_point(self.cursor),
                    10.0 * ppp / self.view.scale,
                );
                self.redraw();
                Ok(())
            }
            Mode::Preview => {
                if !studio.playing {
                    self.orbit = Some((self.view.document_point(self.cursor), studio.clone()));
                }
                Ok(())
            }
        }
    }

    pub(super) fn canvas_move(&mut self) -> Result<(), String> {
        match self.studio.as_ref().map(|s| s.mode) {
            Some(Mode::Open | Mode::Closed) => {
                let mut next = self.studio.clone().unwrap();
                if next.drag_to(self.view.document_point(self.cursor)) {
                    self.publish_studio(next)?;
                }
                Ok(())
            }
            Some(Mode::Tool) if self.tool_base.is_some() => self.tool_event("move"),
            Some(Mode::Tool) => Ok(()),
            Some(Mode::Preview) => {
                if let Some((at, base)) = &self.orbit {
                    let p = self.view.document_point(self.cursor);
                    let mut pose = base.rig.pose;
                    pose.yaw = (pose.yaw + 120.0 * (p[0] - at[0]) / base.rig.size[0] as f32)
                        .clamp(-45.0, 45.0);
                    pose.pitch = (pose.pitch - 90.0 * (p[1] - at[1]) / base.rig.size[1] as f32)
                        .clamp(-30.0, 30.0);
                    let mut next = base.clone();
                    next.set_pose(pose)?;
                    self.publish_studio(next)?;
                }
                Ok(())
            }
            _ => self.paint(),
        }
    }

    pub(super) fn cancel_gesture(&mut self) -> Result<(), String> {
        self.engine.cancel();
        self.left = false;
        self.reset_input();
        if let Some((_, base)) = self.orbit.take() {
            self.publish_studio(base)?;
        }
        if let Some(base) = self.tool_base.take() {
            let _ = self.tool_event("cancel");
            self.publish_studio(base)?;
        }
        if let Some(mut next) = self.studio.clone().filter(|s| s.is_dragging()) {
            next.cancel_drag();
            self.publish_studio(next)?;
        }
        self.refresh()
    }

    pub(super) fn over_stage(&self, point: Point) -> bool {
        let ppp = self.gui.pixels_per_point();
        let height = self
            .renderer
            .as_ref()
            .unwrap()
            .window()
            .surface_size()
            .height as f32;
        point[0] >= self.panel_right * ppp
            && point[1] >= 31.0 * ppp
            && point[1] < height - 24.0 * ppp
    }

    pub(super) fn fit_window(&mut self) {
        if let Some(renderer) = &self.renderer {
            let window = renderer.window();
            let size = window.surface_size();
            let ppp = window.scale_factor() as f32 * self.gui.zoom_factor();
            let left = if self.studio.is_some() {
                (PANEL_WIDTH * ppp) as u32
            } else {
                0
            };
            let trim = if self.studio.is_some() {
                (52.0 * ppp) as u32
            } else {
                0
            };
            self.view = View::fit(
                size.width.saturating_sub(left),
                size.height.saturating_sub(trim),
                self.frame.dimensions(),
            );
            self.view.offset[0] += left as f32;
            self.view.offset[1] += trim as f32 * 0.56;
        }
    }
}
