use std::{
    borrow::Cow,
    collections::{HashMap, HashSet, VecDeque},
    mem,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use crate::rig::{MAX_COORD, MAX_PARTS, MAX_TRIANGLES, MAX_VERTICES, Part, Pose, Rig};
use egui::{Color32, Painter, Stroke, pos2};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Paint,
    Open,
    Closed,
    Preview,
    Tool,
}

impl Mode {
    fn closed_key(self) -> Option<bool> {
        match self {
            Self::Open => Some(false),
            Self::Closed => Some(true),
            _ => None,
        }
    }

    fn displayed_key(self) -> Option<bool> {
        if self == Self::Tool {
            Some(false)
        } else {
            self.closed_key()
        }
    }
}

fn points(part: &Part, closed: bool) -> &[[f32; 3]] {
    if closed { &part.closed } else { &part.open }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Handle {
    part: usize,
    closed: bool,
    index: usize,
}

impl Handle {
    fn replace(self, rig: &mut Rig, point: [f32; 3]) -> [f32; 3] {
        let part = &mut rig.parts[self.part];
        let vertices = if self.closed {
            &mut part.closed
        } else {
            &mut part.open
        };
        mem::replace(&mut vertices[self.index], point)
    }
}

fn bounded(coordinates: &[f32]) -> bool {
    coordinates.iter().all(|v| v.abs() <= MAX_COORD)
}

fn subdivided(source: &Part) -> Result<Part, String> {
    if source.triangles.len() > MAX_TRIANGLES / 4 {
        return Err(format!(
            "subdivision would exceed {MAX_TRIANGLES} triangles"
        ));
    }
    fn midpoint<const N: usize>(a: [f32; N], b: [f32; N]) -> [f32; N] {
        std::array::from_fn(|i| a[i].midpoint(b[i]))
    }
    let mut part = source.clone();
    let mut edges = HashMap::new();
    let mut split = |a: usize, b: usize| -> Result<usize, String> {
        let edge = (a.min(b), a.max(b));
        if let Some(&index) = edges.get(&edge) {
            return Ok(index);
        }
        let index = part.uv.len();
        if index == MAX_VERTICES {
            return Err(format!("subdivision would exceed {MAX_VERTICES} vertices"));
        }
        part.uv.push(midpoint(source.uv[a], source.uv[b]));
        part.open.push(midpoint(source.open[a], source.open[b]));
        part.closed
            .push(midpoint(source.closed[a], source.closed[b]));
        edges.insert(edge, index);
        Ok(index)
    };
    part.triangles = Vec::with_capacity(source.triangles.len() * 4);
    for &[a, b, c] in &source.triangles {
        let (ab, bc, ca) = (split(a, b)?, split(b, c)?, split(c, a)?);
        part.triangles
            .extend([[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]);
    }
    // At f32 precision a very thin source face can collapse when bisected.
    part.validate()?;
    Ok(part)
}

// Each change returns its inverse. LIFO order restores part indices before using them.
#[derive(Clone)]
enum Change {
    Pose(Pose),
    Pivot([f32; 3]),
    Vertex(Handle, [f32; 3]),
    Visibility(usize),
    Turn(usize),
    Move { from: usize, to: usize },
    Insert(usize, Arc<Part>),
    Remove(usize),
    Replace(usize, Arc<Part>),
    Gesture(Arc<Vec<Change>>),
}

impl Change {
    fn apply(self, rig: &mut Rig) -> Self {
        match self {
            Self::Pose(to) => Self::Pose(mem::replace(&mut rig.pose, to)),
            Self::Pivot(to) => Self::Pivot(mem::replace(&mut rig.pivot, to)),
            Self::Vertex(handle, to) => Self::Vertex(handle, handle.replace(rig, to)),
            Self::Visibility(i) => {
                rig.parts[i].visible ^= true;
                self
            }
            Self::Turn(i) => {
                rig.parts[i].turn ^= true;
                self
            }
            Self::Move { from, to } => {
                let part = rig.parts.remove(from);
                rig.parts.insert(to, part);
                Self::Move { from: to, to: from }
            }
            Self::Insert(i, part) => {
                rig.parts.insert(i, Arc::unwrap_or_clone(part));
                Self::Remove(i)
            }
            Self::Remove(i) => Self::Insert(i, Arc::new(rig.parts.remove(i))),
            Self::Replace(i, part) => Self::Replace(
                i,
                Arc::new(mem::replace(&mut rig.parts[i], Arc::unwrap_or_clone(part))),
            ),
            Self::Gesture(changes) => {
                let mut inverse: Vec<_> = Arc::unwrap_or_clone(changes)
                    .into_iter()
                    .map(|change| change.apply(rig))
                    .collect();
                inverse.reverse();
                Self::Gesture(Arc::new(inverse))
            }
        }
    }
}

#[derive(Clone)]
struct Drag {
    handle: Handle,
    original: [f32; 3],
    press: [f32; 2],
    next_on_tap: Option<usize>,
}

#[derive(Clone)]
pub struct Studio {
    /// Authored model for saving. Use display_rig when generating the viewport graph.
    pub rig: Rig,
    pub selected: Option<String>,
    pub vertex: Option<usize>,
    pub mode: Mode,
    pub brush: String,
    pub tool: Option<String>,
    pub playing: bool,
    preview_pose: Pose,
    saved: Arc<Rig>,
    undo: VecDeque<Change>,
    redo: Vec<Change>,
    drag: Option<Drag>,
    revision: u64,
    serial: Arc<AtomicU64>,
}

const HISTORY_LIMIT: usize = 64;

fn preferred_part(rig: &Rig) -> Option<String> {
    rig.parts
        .iter()
        .filter(|p| p.visible)
        .min_by_key(|p| {
            let name = p.resource.to_lowercase();
            if name == "eye.l" {
                0
            } else if name.contains("eye") && !name.contains("brow") || name.contains('眼') {
                1
            } else if name.contains("face") || name.contains('脸') {
                2
            } else {
                3
            }
        })
        .map(|p| p.resource.clone())
}

impl Studio {
    pub fn new(rig: Rig) -> Self {
        Self {
            selected: preferred_part(&rig),
            vertex: None,
            mode: Mode::Paint,
            brush: "Ink".into(),
            tool: None,
            playing: false,
            preview_pose: rig.pose,
            saved: Arc::new(rig.clone()),
            rig,
            undo: VecDeque::new(),
            redo: Vec::new(),
            drag: None,
            revision: 0,
            serial: Arc::new(AtomicU64::new(1)),
        }
    }

    // Candidates can branch from the same press state; different geometry must not reuse a stamp.
    fn invalidate(&mut self) {
        self.revision = self.serial.fetch_add(1, Ordering::Relaxed);
    }

    /// Geometry/pose revision, including uncommitted drag samples and playback, not selection.
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn is_dirty(&self) -> bool {
        self.rig != *self.saved
    }
    pub fn mark_saved(&mut self) {
        self.saved = Arc::new(self.rig.clone());
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    fn part_index(&self, name: &str) -> Result<usize, String> {
        self.rig
            .parts
            .iter()
            .position(|p| p.resource == name)
            .ok_or_else(|| format!("unknown rig part '{name}'"))
    }

    pub fn selected_part(&self) -> Option<&Part> {
        let name = self.selected.as_deref()?;
        self.rig.parts.iter().find(|p| p.resource == name)
    }

    pub fn vertex_position(&self) -> Option<[f32; 3]> {
        points(self.selected_part()?, self.mode.displayed_key()?)
            .get(self.vertex?)
            .copied()
    }

    pub fn select(&mut self, name: &str) -> Result<bool, String> {
        self.part_index(name)?;
        if self.selected.as_deref() == Some(name) {
            return Ok(false);
        }
        self.cancel_drag();
        self.selected = Some(name.to_owned());
        self.vertex = None;
        Ok(true)
    }

    pub fn select_vertex(&mut self, index: Option<usize>) -> Result<bool, String> {
        if let Some(i) = index
            && self.selected_part().is_none_or(|p| i >= p.open.len())
        {
            return Err("vertex index outside selected part".into());
        }
        if self.vertex == index {
            return Ok(false);
        }
        self.cancel_drag();
        self.vertex = index;
        Ok(true)
    }

    pub fn display_pose(&self) -> Pose {
        match self.mode {
            Mode::Open | Mode::Tool => Pose::default(),
            Mode::Closed => Pose {
                blink: 1.0,
                ..Pose::default()
            },
            Mode::Preview if self.playing => self.preview_pose,
            _ => self.rig.pose,
        }
    }

    pub fn display_rig(&self) -> Cow<'_, Rig> {
        let pose = self.display_pose();
        if self.rig.pose == pose {
            return Cow::Borrowed(&self.rig);
        }
        let mut rig = self.rig.clone();
        rig.pose = pose;
        Cow::Owned(rig)
    }

    pub fn set_mode(&mut self, mode: Mode) -> bool {
        if self.mode == mode {
            return false;
        }
        self.cancel_drag();
        self.playing = false;
        self.mode = mode;
        self.invalidate();
        true
    }

    pub fn set_playing(&mut self, playing: bool) -> bool {
        if self.playing == playing {
            return false;
        }
        if playing {
            self.set_mode(Mode::Preview);
        }
        let before = self.display_pose();
        self.preview_pose = self.rig.pose;
        self.playing = playing;
        if self.display_pose() != before {
            self.invalidate();
        }
        true
    }

    pub fn set_transient_pose(&mut self, pose: Pose) -> Result<bool, String> {
        if !self.playing || self.mode != Mode::Preview {
            return Ok(false);
        }
        pose.validate()?;
        if self.preview_pose == pose {
            return Ok(false);
        }
        self.preview_pose = pose;
        self.invalidate();
        Ok(true)
    }

    fn require_idle(&self) -> Result<(), String> {
        if self.is_dragging() {
            Err("finish or cancel the vertex drag first".into())
        } else {
            Ok(())
        }
    }

    fn trim_undo(&mut self) {
        if self.undo.len() > HISTORY_LIMIT {
            self.undo.pop_front();
        }
    }

    fn remember(&mut self, inverse: Change) {
        // Keep one provisional slot: coalescing the newest sample must not evict an extra step.
        self.trim_undo();
        self.undo.push_back(inverse);
        self.redo.clear();
    }

    fn edit(&mut self, change: Change) -> Result<bool, String> {
        self.require_idle()?;
        let inverse = change.apply(&mut self.rig);
        self.remember(inverse);
        self.invalidate();
        Ok(true)
    }

    pub fn set_pose(&mut self, pose: Pose) -> Result<bool, String> {
        pose.validate()?;
        let changed = self.rig.pose != pose;
        if changed {
            self.edit(Change::Pose(pose))?;
        }
        self.set_playing(false);
        Ok(changed)
    }

    pub fn set_pivot(&mut self, pivot: [f32; 3]) -> Result<bool, String> {
        if !bounded(&pivot) {
            return Err(format!("pivot coordinates must be within ±{MAX_COORD}"));
        }
        if self.rig.pivot == pivot {
            return Ok(false);
        }
        self.edit(Change::Pivot(pivot))
    }

    /// Finish a canvas tool gesture using its pre-press state, even if intermediate edits
    /// overflowed local history. Only changed layers and parameters are retained.
    pub fn squash_edits(&mut self, base: &Studio) -> bool {
        let old = &base.rig;
        let mut inverse = Vec::new();
        if self.rig.pose != old.pose {
            inverse.push(Change::Pose(old.pose));
        }
        if self.rig.pivot != old.pivot {
            inverse.push(Change::Pivot(old.pivot));
        }
        for i in (old.parts.len()..self.rig.parts.len()).rev() {
            inverse.push(Change::Remove(i));
        }
        for (i, before) in old.parts.iter().enumerate() {
            match self.rig.parts.get(i) {
                Some(after) if after != before => {
                    inverse.push(Change::Replace(i, Arc::new(before.clone())))
                }
                None => inverse.push(Change::Insert(i, Arc::new(before.clone()))),
                _ => {}
            }
        }
        self.undo.clone_from(&base.undo);
        if inverse.is_empty() {
            self.redo.clone_from(&base.redo);
            false
        } else {
            self.remember(Change::Gesture(Arc::new(inverse)));
            true
        }
    }

    /// Combine scalar samples from one continuous inspector gesture. The host owns gesture boundaries.
    pub fn merge_last_scalar_edit(&mut self) -> bool {
        let n = self.undo.len();
        if n < 2 || !self.redo.is_empty() {
            return false;
        }
        let same = match (&self.undo[n - 2], &self.undo[n - 1]) {
            (Change::Pose(_), Change::Pose(_)) | (Change::Pivot(_), Change::Pivot(_)) => true,
            (Change::Vertex(a, _), Change::Vertex(b, _)) => a == b,
            _ => false,
        };
        if same {
            self.undo.pop_back();
        }
        same
    }

    pub fn set_visible(&mut self, name: &str, visible: bool) -> Result<bool, String> {
        let i = self.part_index(name)?;
        if self.rig.parts[i].visible == visible {
            return Ok(false);
        }
        self.edit(Change::Visibility(i))
    }

    pub fn set_turn(&mut self, name: &str, turn: bool) -> Result<bool, String> {
        let i = self.part_index(name)?;
        if self.rig.parts[i].turn == turn {
            return Ok(false);
        }
        self.edit(Change::Turn(i))
    }

    /// Positive delta moves toward the viewer, preserving the other parts' order.
    pub fn move_part(&mut self, name: &str, delta: isize) -> Result<bool, String> {
        let from = self.part_index(name)?;
        let to = from
            .saturating_add_signed(delta)
            .min(self.rig.parts.len() - 1);
        if from == to {
            return Ok(false);
        }
        self.edit(Change::Move { from, to })
    }

    pub fn add_part(&mut self, part: Part) -> Result<bool, String> {
        if self.rig.parts.len() == MAX_PARTS {
            return Err(format!("rig exceeds {MAX_PARTS} parts"));
        }
        if self.rig.parts.iter().any(|p| p.resource == part.resource) {
            return Err(format!("duplicate rig part '{}'", part.resource));
        }
        part.validate()?;
        let name = part.resource.clone();
        self.edit(Change::Insert(self.rig.parts.len(), Arc::new(part)))?;
        self.selected = Some(name);
        self.vertex = None;
        Ok(true)
    }

    /// Detaches geometry only; material lifetime belongs to the resource catalog.
    pub fn remove_part(&mut self, name: &str) -> Result<bool, String> {
        let i = self.part_index(name)?;
        self.edit(Change::Remove(i))?;
        if self.selected.as_deref() == Some(name) {
            self.selected = self
                .rig
                .parts
                .iter()
                .enumerate()
                .min_by_key(|(j, p)| (!p.visible, j.abs_diff(i)))
                .map(|(_, p)| p.resource.clone());
            self.vertex = None;
        }
        Ok(true)
    }

    pub fn subdivide(&mut self, name: &str) -> Result<bool, String> {
        let i = self.part_index(name)?;
        let part = subdivided(&self.rig.parts[i])?;
        self.edit(Change::Replace(i, Arc::new(part)))
    }

    /// Replace one authored endpoint as a single plugin edit; topology and the other endpoint stay intact.
    pub fn set_key(
        &mut self,
        name: &str,
        key: Mode,
        vertices: Vec<[f32; 3]>,
    ) -> Result<bool, String> {
        let i = self.part_index(name)?;
        let closed = key
            .closed_key()
            .ok_or("choose an open or closed key shape")?;
        let current = points(&self.rig.parts[i], closed);
        if vertices.len() != current.len() {
            return Err(format!(
                "part '{name}' needs {} key vertices",
                current.len()
            ));
        }
        if !vertices.iter().all(|p| bounded(p)) {
            return Err(format!("vertex coordinates must be within ±{MAX_COORD}"));
        }
        if vertices == current {
            return Ok(false);
        }
        let mut part = self.rig.parts[i].clone();
        if closed {
            part.closed = vertices;
        } else {
            part.open = vertices;
        }
        self.edit(Change::Replace(i, Arc::new(part)))
    }

    pub fn set_vertex(
        &mut self,
        name: &str,
        key: Mode,
        index: usize,
        point: [f32; 3],
    ) -> Result<bool, String> {
        let closed = key
            .closed_key()
            .ok_or("choose an open or closed key shape")?;
        let part = self.part_index(name)?;
        let before = points(&self.rig.parts[part], closed)
            .get(index)
            .ok_or("vertex index outside part")?;
        if !bounded(&point) {
            return Err(format!("vertex coordinates must be within ±{MAX_COORD}"));
        }
        if *before == point {
            return Ok(false);
        }
        self.edit(Change::Vertex(
            Handle {
                part,
                closed,
                index,
            },
            point,
        ))
    }

    fn after_history(&mut self) {
        self.playing = false;
        match self.selected_part() {
            None => {
                self.selected = preferred_part(&self.rig);
                self.vertex = None;
            }
            Some(part) if self.vertex.is_some_and(|i| i >= part.open.len()) => self.vertex = None,
            _ => {}
        }
        self.invalidate();
    }

    pub fn undo(&mut self) -> bool {
        if self.is_dragging() {
            return self.cancel_drag();
        }
        self.trim_undo();
        let Some(change) = self.undo.pop_back() else {
            return false;
        };
        self.redo.push(change.apply(&mut self.rig));
        self.after_history();
        true
    }

    pub fn redo(&mut self) -> bool {
        if self.is_dragging() {
            return self.cancel_drag();
        }
        let Some(change) = self.redo.pop() else {
            return false;
        };
        self.undo.push_back(change.apply(&mut self.rig));
        self.after_history();
        true
    }

    /// `press` and the hit radius are in document units. A press beside a handle does not move it.
    pub fn begin_drag(&mut self, press: [f32; 2], radius: f32) -> bool {
        if self.is_dragging() {
            return false;
        }
        let Some(closed) = self.mode.closed_key() else {
            return false;
        };
        let Some(part) = self
            .selected
            .as_deref()
            .and_then(|name| self.part_index(name).ok())
        else {
            return false;
        };
        let vertices = points(&self.rig.parts[part], closed);
        let nearest = vertices
            .iter()
            .enumerate()
            .map(|(i, p)| (i, (p[0] - press[0]).hypot(p[1] - press[1])))
            .filter(|&(_, distance)| distance <= radius)
            .min_by(|(i, a), (j, b)| {
                a.total_cmp(b)
                    .then_with(|| (Some(*i) != self.vertex).cmp(&(Some(*j) != self.vertex)))
            });
        let Some((index, _)) = nearest else {
            self.vertex = None;
            return false;
        };
        let original = vertices[index];
        // A collapsed lid can put several handles at identical xy. Tap repeatedly to cycle;
        // pressing and moving instead always drags the current handle.
        let next_on_tap = if self.vertex == Some(index) {
            (index + 1..vertices.len())
                .chain(0..index)
                .find(|&i| vertices[i][..2] == original[..2])
        } else {
            None
        };
        self.vertex = Some(index);
        self.drag = Some(Drag {
            handle: Handle {
                part,
                closed,
                index,
            },
            original,
            press,
            next_on_tap,
        });
        true
    }

    pub fn drag_to(&mut self, cursor: [f32; 2]) -> bool {
        let Some(d) = &mut self.drag else {
            return false;
        };
        let mut point = d.original;
        for i in 0..2 {
            point[i] += cursor[i] - d.press[i];
        }
        if !bounded(&point[..2]) || d.handle.replace(&mut self.rig, point) == point {
            return false;
        }
        d.next_on_tap = None;
        self.invalidate();
        true
    }

    /// Returns true only when this gesture added an undo step.
    pub fn end_drag(&mut self) -> bool {
        let Some(d) = self.drag.take() else {
            return false;
        };
        let h = d.handle;
        if points(&self.rig.parts[h.part], h.closed)[h.index] == d.original {
            if let Some(next) = d.next_on_tap {
                self.vertex = Some(next);
            }
            return false;
        }
        self.remember(Change::Vertex(h, d.original));
        true
    }

    /// Focus loss / Escape: discard only this gesture, leaving both history stacks intact.
    pub fn cancel_drag(&mut self) -> bool {
        let Some(d) = self.drag.take() else {
            return false;
        };
        if d.handle.replace(&mut self.rig, d.original) == d.original {
            return false;
        }
        self.invalidate();
        true
    }

    /// `scale` and `offset` map document units into physical window pixels;
    /// `pixels_per_point` includes the native scale and egui zoom.
    pub fn overlay(&self, painter: &Painter, scale: f32, offset: [f32; 2], pixels_per_point: f32) {
        let Some(closed) = self.mode.displayed_key() else {
            return;
        };
        let Some(part) = self.selected_part() else {
            return;
        };
        let handles: Vec<_> = points(part, closed)
            .iter()
            .map(|p| {
                pos2(
                    (offset[0] + p[0] * scale) / pixels_per_point,
                    (offset[1] + p[1] * scale) / pixels_per_point,
                )
            })
            .collect();
        let color = if closed {
            Color32::from_rgb(255, 189, 117)
        } else {
            Color32::from_rgb(138, 239, 211)
        };
        let dark = Color32::from_rgb(28, 42, 45);
        let mut edges = HashSet::new();
        for &[a, b, c] in &part.triangles {
            for (i, j) in [(a, b), (b, c), (c, a)] {
                if edges.insert((i.min(j), i.max(j))) {
                    let edge = [handles[i], handles[j]];
                    painter.line_segment(edge, Stroke::new(2.4, dark));
                    painter.line_segment(edge, Stroke::new(1.0, color));
                }
            }
        }
        for &point in &handles {
            painter.circle(point, 3.5, color, Stroke::new(1.4, dark));
        }
        if let Some(point) = self.vertex.and_then(|i| handles.get(i)) {
            painter.circle(*point, 5.0, Color32::WHITE, Stroke::new(2.0, dark));
            painter.circle_stroke(*point, 7.5, Stroke::new(1.8, color));
        }
    }
}
