use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    sync::Arc,
};

use crate::{
    gpu::{Gpu, GpuContext, GpuImage, GpuStats},
    graph::{self, Image, Node},
    script::DabProgram,
    storage::{Raster, Rect, ResourceId, ResourceStore, ResourceVersion, validate_dimensions},
};

const MAX_DABS_PER_UPDATE: usize = 10_000;

#[derive(Clone, Copy, Debug)]
pub struct BrushInput {
    pub position: [f32; 2],
    pub amount: f32,
}

#[derive(Clone, Debug)]
pub struct Stamp {
    pub target: ResourceId,
    pub image: Image,
    pub radius: f32,
    pub amount: f32,
    pub canvas_sampling: bool,
    pub offset: [f32; 2],
    pub sample_offset: [f32; 2],
    pub transform: [f32; 4],
    pub mask: Option<Image>,
}

impl Stamp {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if !self.radius.is_finite() || self.radius <= 0.0 {
            return Err("stamp radius must be finite and positive".into());
        }
        if !self.amount.is_finite() || self.amount < 0.0 {
            return Err("stamp amount must be finite and nonnegative".into());
        }
        if self
            .offset
            .iter()
            .chain(&self.sample_offset)
            .any(|value| !value.is_finite())
        {
            return Err("stamp offsets must be finite".into());
        }
        Self::validate_transform(self.transform)
    }

    pub(crate) fn validate_transform(transform: [f32; 4]) -> Result<(), String> {
        let [a, b, c, d] = transform.map(f64::from);
        if transform.iter().any(|v| !v.is_finite()) || a * d - b * c == 0.0 {
            return Err("stamp transform must be finite and invertible".into());
        }
        Ok(())
    }

    pub(crate) fn sources(&self) -> impl Iterator<Item = &Image> {
        std::iter::once(&self.image).chain(self.mask.iter())
    }

    pub(crate) fn placement(&self, position: [f32; 2]) -> StampPlacement {
        let [a, b, c, d] = self.transform.map(f64::from);
        let radius = f64::from(self.radius);
        let divisor = (a * d - b * c) * radius;
        StampPlacement {
            center: [
                f64::from(position[0]) + f64::from(self.offset[0]),
                f64::from(position[1]) + f64::from(self.offset[1]),
            ],
            inverse: [d / divisor, -b / divisor, -c / divisor, a / divisor],
            extent: [(a.abs() + b.abs()) * radius, (c.abs() + d.abs()) * radius],
        }
    }
}

pub(crate) struct StampPlacement {
    pub center: [f64; 2],
    pub inverse: [f64; 4],
    extent: [f64; 2],
}

impl StampPlacement {
    pub fn region(&self, width: u32, height: u32) -> Rect {
        let edge = |axis: usize, size: u32, upper: bool| {
            let value = if upper {
                (self.center[axis] + self.extent[axis]).ceil()
            } else {
                (self.center[axis] - self.extent[axis]).floor()
            };
            value.clamp(0.0, f64::from(size)) as u32
        };
        Rect {
            x0: edge(0, width, false),
            y0: edge(1, height, false),
            x1: edge(0, width, true),
            y1: edge(1, height, true),
        }
    }
}

#[derive(Debug)]
pub struct BrushPlan {
    pub spacing: f32,
    pub interval: Option<f64>,
    pub stamps: Vec<Stamp>,
    pub on_dab: Option<DabProgram>,
}

#[derive(Debug)]
pub struct StrokePlan {
    pub target: ResourceId,
    pub draft: Image,
    pub temporary: HashMap<ResourceId, Arc<ResourceVersion>>,
    pub brush: BrushPlan,
}

struct ActiveStroke {
    plan: StrokePlan,
    original: Arc<ResourceVersion>,
    frozen: HashMap<ResourceId, Arc<ResourceVersion>>,
    input: Option<BrushInput>,
    distance_to_next: f64,
    time: f64,
    elapsed_ticks: u64,
    gpu_temporary: RefCell<HashMap<ResourceId, GpuImage>>,
    gpu_draft: RefCell<Option<Arc<ResourceVersion>>>,
    gpu_draft_source: RefCell<Option<GpuImage>>,
    draft_current: Cell<bool>,
    feedback_images: HashSet<usize>,
}

struct HistoryEntry {
    target: ResourceId,
    before: Arc<ResourceVersion>,
    after: Arc<ResourceVersion>,
}

pub enum Frame {
    Cpu(Raster),
    Gpu(GpuImage),
}

impl Frame {
    pub fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::Cpu(image) => (image.width, image.height),
            Self::Gpu(image) => (image.width, image.height),
        }
    }
}

#[derive(Default)]
pub struct Engine {
    pub resources: ResourceStore,
    gpu: Option<RefCell<Gpu>>,
    active: Option<ActiveStroke>,
    history: Vec<HistoryEntry>,
    history_cursor: usize,
}

impl Engine {
    pub fn enable_gpu(&mut self) -> Result<(), String> {
        self.require_idle()?;
        if self.gpu.is_none() {
            self.gpu = Some(RefCell::new(Gpu::new()?));
        }
        Ok(())
    }

    pub fn backend_name(&self) -> String {
        self.gpu.as_ref().map_or_else(
            || "CPU reference".into(),
            |gpu| format!("Vulkan compute: {}", gpu.borrow().device_name()),
        )
    }

    /// Explicit CPU inspection; downloads pixels when the GPU backend is enabled.
    pub fn evaluate(
        &self,
        image: &Image,
        resources: &HashMap<ResourceId, Arc<ResourceVersion>>,
    ) -> Result<Raster, String> {
        evaluate(self.gpu.as_ref(), image, resources)
    }

    pub fn gpu_context(&self) -> Option<Arc<GpuContext>> {
        self.gpu.as_ref().map(|gpu| gpu.borrow().context())
    }

    pub fn gpu_stats(&self) -> Option<GpuStats> {
        self.gpu.as_ref().map(|gpu| gpu.borrow().stats())
    }

    /// The graph has passed validation for this resource layout; replacing versions keeps dimensions.
    pub fn render_snapshot(
        &self,
        image: &Image,
        resources: &HashMap<ResourceId, Arc<ResourceVersion>>,
    ) -> Result<Frame, String> {
        match &self.gpu {
            Some(gpu) => {
                let mut gpu = gpu.borrow_mut();
                let result = (|| {
                    let output = gpu.record_image(image, resources, &HashMap::new())?;
                    gpu.submit()?;
                    Ok(Frame::Gpu(output))
                })();
                if result.is_err() {
                    gpu.abort();
                }
                result
            }
            None => graph::evaluate_validated(image, resources).map(Frame::Cpu),
        }
    }

    /// Renders a validated document graph against its current resource versions.
    pub fn render(&self, image: &Image) -> Result<Frame, String> {
        match (&self.gpu, &self.active) {
            (Some(gpu), Some(active)) => {
                let mut gpu = gpu.borrow_mut();
                let result = (|| {
                    let draft = active.resident_draft(&mut gpu)?;
                    let mut resources = active.frozen.clone();
                    resources.insert(active.plan.target, draft);
                    let output = gpu.record_image(image, &resources, &HashMap::new())?;
                    gpu.submit()?;
                    Ok(Frame::Gpu(output))
                })();
                if result.is_err() {
                    // Aborting may discard the commands that produced this cached draft.
                    *active.gpu_draft.borrow_mut() = None;
                    *active.gpu_draft_source.borrow_mut() = None;
                    active.draft_current.set(false);
                    gpu.abort();
                }
                result
            }
            (None, Some(_)) => graph::evaluate_validated(image, &self.preview()?).map(Frame::Cpu),
            _ => self.render_snapshot(image, &self.resources.snapshot()),
        }
    }

    pub fn read_frame(&self, frame: &Frame) -> Result<Raster, String> {
        match frame {
            Frame::Cpu(raster) => Ok(raster.clone()),
            Frame::Gpu(image) => self
                .gpu
                .as_ref()
                .ok_or("GPU frame without a GPU backend")?
                .borrow_mut()
                .read_image(image),
        }
    }

    pub(crate) fn import_resource(&self, raster: &Raster) -> Result<Arc<ResourceVersion>, String> {
        let Some(gpu) = &self.gpu else {
            return Ok(Arc::new(raster.to_version()));
        };
        let mut gpu = gpu.borrow_mut();
        let result = (|| {
            let bytes = raster
                .pixels
                .iter()
                .flat_map(|pixel| pixel.iter().flat_map(|channel| channel.to_ne_bytes()))
                .collect::<Vec<_>>();
            let image = GpuImage {
                width: raster.width,
                height: raster.height,
                buffer: gpu.upload(&bytes)?,
                change: None,
            };
            gpu.submit()?;
            Ok(Arc::new(ResourceVersion::from_gpu(image)))
        })();
        if result.is_err() {
            gpu.abort();
        }
        result
    }

    pub(crate) fn read_resource(&self, version: &ResourceVersion) -> Result<Raster, String> {
        if let Some(image) = version.gpu_image() {
            return self.gpu.as_ref().unwrap().borrow_mut().read_image(image);
        }
        Ok(Raster {
            width: version.width,
            height: version.height,
            pixels: (0..version.height)
                .flat_map(|y| (0..version.width).map(move |x| version.get(x as i32, y as i32)))
                .collect(),
        })
    }

    pub fn begin(&mut self, plan: StrokePlan) -> Result<(), String> {
        self.require_idle()?;
        let original = self.resources.get(plan.target)?;
        let frozen = self.resources.snapshot();
        if !plan.brush.spacing.is_finite() || plan.brush.spacing <= 0.0 {
            return Err("brush spacing must be finite and positive".into());
        }
        if plan
            .brush
            .interval
            .is_some_and(|time| !time.is_finite() || time <= 0.0)
        {
            return Err("brush interval must be finite and positive".into());
        }
        if plan.temporary.len() > 128 || plan.brush.stamps.len() > 128 {
            return Err("a stroke is limited to 128 temporary resources and stamps".into());
        }
        for (&id, resource) in &plan.temporary {
            if frozen.contains_key(&id) {
                return Err(format!(
                    "temporary resource {id} collides with a document resource"
                ));
            }
            validate_dimensions(resource.width, resource.height)?;
        }
        for stamp in &plan.brush.stamps {
            if !plan.temporary.contains_key(&stamp.target) {
                return Err("stamps can only write to declared temporary resources".into());
            }
            stamp.validate()?;
        }
        let mut reads = frozen.clone();
        reads.extend(
            plan.temporary
                .iter()
                .map(|(&id, version)| (id, version.clone())),
        );
        graph::validate(&plan.draft, &reads)?;
        let mut pattern_pixels = 0u64;
        let mut feedback_images = HashSet::new();
        for stamp in &plan.brush.stamps {
            for source in stamp.sources() {
                let (width, height) = graph::validate(source, &reads)?;
                pattern_pixels += u64::from(width) * u64::from(height);
                if references_resource(source, plan.target) {
                    feedback_images.insert(Arc::as_ptr(source) as usize);
                }
            }
        }
        if pattern_pixels > 16_777_216 {
            return Err("dab patterns exceed the evaluation pixel budget".into());
        }
        // ActiveStroke owns the accepted plan; only pixels change until the stroke ends.
        let active = ActiveStroke {
            distance_to_next: f64::from(plan.brush.spacing),
            elapsed_ticks: 0,
            gpu_temporary: RefCell::new(HashMap::new()),
            gpu_draft: RefCell::new(None),
            gpu_draft_source: RefCell::new(None),
            draft_current: Cell::new(false),
            plan,
            original,
            frozen,
            input: None,
            time: 0.0,
            feedback_images,
        };
        if let Some(gpu) = &self.gpu {
            let mut gpu = gpu.borrow_mut();
            let result = (|| {
                for (&id, version) in &active.plan.temporary {
                    active
                        .gpu_temporary
                        .borrow_mut()
                        .insert(id, gpu.import_version(version)?);
                }
                let draft = active.resident_draft(&mut gpu)?;
                let mut overrides = active.gpu_temporary.borrow().clone();
                overrides.insert(active.plan.target, draft.gpu_image().unwrap().clone());
                for stamp in &active.plan.brush.stamps {
                    for source in stamp.sources() {
                        gpu.record_image(source, &reads, &overrides)?;
                    }
                }
                gpu.submit()
            })();
            if result.is_err() {
                gpu.abort();
            }
            result?;
        } else {
            let preview = Arc::new(active.materialize_cpu()?);
            reads.insert(active.plan.target, preview);
            for stamp in &active.plan.brush.stamps {
                for source in stamp.sources() {
                    graph::evaluate_validated(source, &reads)?;
                }
            }
        }
        self.active = Some(active);
        Ok(())
    }

    pub fn feed_path(&mut self, points: &[BrushInput]) -> Result<(), String> {
        let mut active = self.active.take().ok_or("there is no active stroke")?;
        let result = active.feed_path(points, self.gpu.as_ref());
        self.finish_update(result)?;
        self.active = Some(active);
        Ok(())
    }

    pub fn break_path(&mut self) {
        if let Some(active) = &mut self.active {
            active.input = None;
            active.distance_to_next = f64::from(active.plan.brush.spacing);
        }
    }

    pub fn tick(&mut self, time_seconds: f64) -> Result<(), String> {
        let mut active = self.active.take().ok_or("there is no active stroke")?;
        let result = active.tick(time_seconds, self.gpu.as_ref());
        self.finish_update(result)?;
        self.active = Some(active);
        Ok(())
    }

    pub fn commit(&mut self) -> Result<bool, String> {
        let active = self.active.take().ok_or("there is no active stroke")?;
        let after = active.version(self.gpu.as_ref())?;
        if Arc::ptr_eq(&after, &active.original) || after == active.original {
            return Ok(false);
        }
        self.resources.publish(active.plan.target, after.clone())?;
        self.history.truncate(self.history_cursor);
        self.history.push(HistoryEntry {
            target: active.plan.target,
            before: active.original,
            after,
        });
        self.history_cursor = self.history.len();
        Ok(true)
    }

    pub fn cancel(&mut self) {
        self.active = None;
    }

    pub fn undo(&mut self) -> Result<bool, String> {
        self.require_idle()?;
        if self.history_cursor == 0 {
            return Ok(false);
        }
        let entry = &self.history[self.history_cursor - 1];
        self.resources.publish(entry.target, entry.before.clone())?;
        self.history_cursor -= 1;
        Ok(true)
    }

    pub fn redo(&mut self) -> Result<bool, String> {
        self.require_idle()?;
        let Some(entry) = self.history.get(self.history_cursor) else {
            return Ok(false);
        };
        self.resources.publish(entry.target, entry.after.clone())?;
        self.history_cursor += 1;
        Ok(true)
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub fn active_interval(&self) -> Option<f64> {
        self.active
            .as_ref()
            .and_then(|active| active.plan.brush.interval)
    }

    pub fn preview(&self) -> Result<HashMap<ResourceId, Arc<ResourceVersion>>, String> {
        let Some(active) = &self.active else {
            return Ok(self.resources.snapshot());
        };
        let mut resources = active.frozen.clone();
        resources.insert(active.plan.target, active.version(self.gpu.as_ref())?);
        Ok(resources)
    }

    fn finish_update(&self, result: Result<(), String>) -> Result<(), String> {
        if let Some(gpu) = &self.gpu {
            let mut gpu = gpu.borrow_mut();
            if result.is_err() {
                gpu.abort();
            } else {
                gpu.submit()?;
            }
        }
        result
    }

    pub(crate) fn require_idle(&self) -> Result<(), String> {
        if self.is_active() {
            Err("finish or cancel the active stroke first".into())
        } else {
            Ok(())
        }
    }
}

impl ActiveStroke {
    fn base_snapshot(&self) -> HashMap<ResourceId, Arc<ResourceVersion>> {
        let mut resources = self.frozen.clone();
        resources.extend(
            self.plan
                .temporary
                .iter()
                .map(|(&id, version)| (id, version.clone())),
        );
        resources
    }

    fn resident_draft(&self, gpu: &mut Gpu) -> Result<Arc<ResourceVersion>, String> {
        if self.draft_current.get() {
            return Ok(self.gpu_draft.borrow().as_ref().unwrap().clone());
        }
        let source = gpu.record_image(
            &self.plan.draft,
            &self.base_snapshot(),
            &self.gpu_temporary.borrow(),
        )?;
        let previous = self.gpu_draft.borrow();
        let full = Rect::full(self.original.width, self.original.height);
        let dirty = self
            .gpu_draft_source
            .borrow()
            .as_ref()
            .and_then(|base| source.changed_region(&base.buffer))
            .unwrap_or(full)
            .clip(self.original.width, self.original.height);
        let image = if matches!(
            self.plan.draft.as_ref(),
            Node::Resource(_) | Node::Snapshot(_)
        ) && source.dimensions() == (self.original.width, self.original.height)
        {
            source.clone()
        } else {
            gpu.quantize_image(
                &source,
                self.original.width,
                self.original.height,
                previous.as_ref().and_then(|version| version.gpu_image()),
                dirty,
            )?
        };
        let version = match previous.as_ref() {
            Some(version) if Arc::ptr_eq(&image.buffer, &version.gpu_image().unwrap().buffer) => {
                version.clone()
            }
            _ => Arc::new(ResourceVersion::from_gpu(image)),
        };
        drop(previous);
        *self.gpu_draft.borrow_mut() = Some(version.clone());
        *self.gpu_draft_source.borrow_mut() = Some(source);
        self.draft_current.set(true);
        // Subsequent writes accumulate against the versions consumed by this graph.
        for image in self.gpu_temporary.borrow_mut().values_mut() {
            image.change = None;
        }
        Ok(version)
    }

    fn version(&self, gpu: Option<&RefCell<Gpu>>) -> Result<Arc<ResourceVersion>, String> {
        let Some(gpu) = gpu else {
            return self.materialize_cpu().map(Arc::new);
        };
        let mut gpu = gpu.borrow_mut();
        let result = (|| {
            let version = self.resident_draft(&mut gpu)?;
            gpu.submit()?;
            match self.plan.draft.as_ref() {
                Node::Snapshot(version) if Arc::ptr_eq(version, &self.original) => {
                    Ok(self.original.clone())
                }
                Node::Resource(id) if *id == self.plan.target => Ok(self.original.clone()),
                _ => Ok(version),
            }
        })();
        if result.is_err() {
            *self.gpu_draft.borrow_mut() = None;
            *self.gpu_draft_source.borrow_mut() = None;
            self.draft_current.set(false);
            gpu.abort();
        }
        result
    }

    fn materialize_cpu(&self) -> Result<ResourceVersion, String> {
        let raster = graph::evaluate_validated(&self.plan.draft, &self.base_snapshot())?;
        if self.original.gpu_image().is_some() {
            return Err("CPU stroke cannot modify a GPU resource".into());
        }
        let mut result = (*self.original).clone();
        for y in 0..result.height {
            for x in 0..result.width {
                let color = raster.get(x as i32, y as i32);
                if color != result.get(x as i32, y as i32) {
                    result.set(x, y, color);
                }
            }
        }
        Ok(result)
    }

    fn feed_path(
        &mut self,
        points: &[BrushInput],
        gpu: Option<&RefCell<Gpu>>,
    ) -> Result<(), String> {
        if points.iter().any(|input| {
            input.position.iter().any(|v| !v.is_finite())
                || !input.amount.is_finite()
                || input.amount < 0.0
        }) {
            return Err("input needs finite positions and a finite nonnegative amount".into());
        }
        if let Some(program) = &self.plan.brush.on_dab {
            program.reset_budget();
        }
        let spacing = f64::from(self.plan.brush.spacing);
        let mut remaining_dabs = MAX_DABS_PER_UPDATE;
        for &point in points {
            if let Some(previous) = self.input {
                let delta = [
                    f64::from(point.position[0]) - f64::from(previous.position[0]),
                    f64::from(point.position[1]) - f64::from(previous.position[1]),
                ];
                let length = delta[0].hypot(delta[1]);
                if length == 0.0 {
                    self.input = Some(point);
                    continue;
                }
                let count = if length >= self.distance_to_next {
                    ((length - self.distance_to_next) / spacing).floor() + 1.0
                } else {
                    0.0
                };
                if count > remaining_dabs as f64 {
                    return Err("path update exceeds the 10,000 dab limit".into());
                }
                let mut distance = self.distance_to_next;
                for _ in 0..count as usize {
                    let fraction = distance / length;
                    self.dab(
                        BrushInput {
                            position: [
                                (f64::from(previous.position[0]) + delta[0] * fraction) as f32,
                                (f64::from(previous.position[1]) + delta[1] * fraction) as f32,
                            ],
                            amount: (f64::from(previous.amount) * (1.0 - fraction)
                                + f64::from(point.amount) * fraction)
                                as f32,
                        },
                        gpu,
                    )?;
                    distance += spacing;
                }
                remaining_dabs -= count as usize;
                self.distance_to_next = distance - length;
            } else {
                if remaining_dabs == 0 {
                    return Err("path update exceeds the 10,000 dab limit".into());
                }
                self.dab(point, gpu)?;
                remaining_dabs -= 1;
                self.distance_to_next = spacing;
            }
            self.input = Some(point);
        }
        Ok(())
    }

    fn tick(&mut self, time: f64, gpu: Option<&RefCell<Gpu>>) -> Result<(), String> {
        if !time.is_finite() || time < self.time {
            return Err("stroke time must be finite and monotonic".into());
        }
        if let Some(program) = &self.plan.brush.on_dab {
            program.reset_budget();
        }
        if let Some(interval) = self.plan.brush.interval {
            let elapsed = (time / interval + 1e-9).floor();
            if !elapsed.is_finite() || elapsed >= u64::MAX as f64 {
                return Err("stroke time exceeds the timer range".into());
            }
            let elapsed = elapsed as u64;
            let count = elapsed - self.elapsed_ticks;
            if count > MAX_DABS_PER_UPDATE as u64 {
                return Err("time update exceeds the 10,000 dab limit".into());
            }
            if let Some(input) = self.input {
                for _ in 0..count as usize {
                    self.dab(input, gpu)?;
                }
            }
            self.elapsed_ticks = elapsed;
        }
        self.time = time;
        Ok(())
    }

    fn dab_gpu(
        &mut self,
        calls: &[(Stamp, [f32; 2])],
        reads_target: bool,
        gpu: &mut Gpu,
    ) -> Result<(), String> {
        let reads = self.base_snapshot();
        let mut overrides = self.gpu_temporary.borrow().clone();
        if reads_target {
            overrides.insert(
                self.plan.target,
                self.resident_draft(gpu)?.gpu_image().unwrap().clone(),
            );
        }
        let mut patterns = Vec::with_capacity(calls.len());
        for (stamp, _) in calls {
            let image = gpu.record_image(&stamp.image, &reads, &overrides)?;
            let mask = stamp
                .mask
                .as_ref()
                .map(|mask| gpu.record_image(mask, &reads, &overrides))
                .transpose()?;
            patterns.push((image, mask));
        }
        let mut temporary = self.gpu_temporary.borrow_mut();
        for ((stamp, position), (image, mask)) in calls.iter().zip(patterns) {
            let destination = &temporary[&stamp.target];
            let image = gpu.stamp_image(destination, stamp, &image, mask.as_ref(), *position)?;
            temporary.insert(stamp.target, image);
        }
        self.draft_current.set(false);
        Ok(())
    }

    fn dab(&mut self, input: BrushInput, gpu: Option<&RefCell<Gpu>>) -> Result<(), String> {
        let calls = match &self.plan.brush.on_dab {
            Some(program) => program.record(input, self.input.is_none())?,
            None => self
                .plan
                .brush
                .stamps
                .iter()
                .map(|stamp| {
                    let mut stamp = stamp.clone();
                    stamp.amount *= input.amount;
                    if !stamp.amount.is_finite() {
                        return Err("stamp amount exceeds the finite range".to_string());
                    }
                    Ok((stamp, input.position))
                })
                .collect::<Result<Vec<_>, _>>()?,
        };
        if calls.is_empty() {
            return Ok(());
        }
        let reads_target = calls.iter().any(|(stamp, _)| {
            stamp.sources().any(|source| {
                self.feedback_images
                    .contains(&(Arc::as_ptr(source) as usize))
            })
        });
        if let Some(gpu) = gpu {
            return self.dab_gpu(&calls, reads_target, &mut gpu.borrow_mut());
        }
        let mut reads = self.base_snapshot();
        if reads_target {
            reads.insert(self.plan.target, Arc::new(self.materialize_cpu()?));
        }
        // Every pattern is resolved before any destination is modified.
        let mut patterns = Vec::new();
        for (stamp, _) in &calls {
            let image = graph::evaluate_validated(&stamp.image, &reads)?;
            let mask = stamp
                .mask
                .as_ref()
                .map(|mask| graph::evaluate_validated(mask, &reads))
                .transpose()?;
            patterns.push((image, mask));
        }
        drop(reads);
        for ((stamp, position), (image, mask)) in calls.iter().zip(patterns) {
            let destination = Arc::make_mut(self.plan.temporary.get_mut(&stamp.target).unwrap());
            let placement = stamp.placement(*position);
            let region = placement.region(destination.width, destination.height);
            for y in region.y0..region.y1 {
                for x in region.x0..region.x1 {
                    let pixel = [f64::from(x) + 0.5, f64::from(y) + 0.5];
                    let delta = [
                        pixel[0] - placement.center[0],
                        pixel[1] - placement.center[1],
                    ];
                    let m = placement.inverse;
                    let local = [
                        m[0] * delta[0] + m[1] * delta[1],
                        m[2] * delta[0] + m[3] * delta[1],
                    ];
                    if local[0].abs() > 1.0 || local[1].abs() > 1.0 {
                        continue;
                    }
                    let sample = if stamp.canvas_sampling {
                        [pixel[0], pixel[1]]
                    } else {
                        [
                            (local[0] * 0.5 + 0.5) * f64::from(image.width),
                            (local[1] * 0.5 + 0.5) * f64::from(image.height),
                        ]
                    };
                    let weight = mask.as_ref().map_or(1.0, |mask| {
                        mask.sample(
                            ((local[0] * 0.5 + 0.5) * f64::from(mask.width)) as f32,
                            ((local[1] * 0.5 + 0.5) * f64::from(mask.height)) as f32,
                        )[3]
                    });
                    let amount = weight * stamp.amount;
                    let source = image
                        .sample(
                            (sample[0] + f64::from(stamp.sample_offset[0])) as f32,
                            (sample[1] + f64::from(stamp.sample_offset[1])) as f32,
                        )
                        .map(|value| value * amount);
                    let old = destination.get(x as i32, y as i32);
                    destination.set(
                        x,
                        y,
                        std::array::from_fn(|channel| old[channel] + source[channel]),
                    );
                }
            }
        }
        Ok(())
    }
}

fn evaluate(
    gpu: Option<&RefCell<Gpu>>,
    image: &Image,
    resources: &HashMap<ResourceId, Arc<ResourceVersion>>,
) -> Result<Raster, String> {
    match gpu {
        Some(gpu) => gpu.borrow_mut().evaluate(image, resources),
        None => graph::evaluate(image, resources),
    }
}

fn references_resource(image: &Image, target: ResourceId) -> bool {
    match image.as_ref() {
        Node::Resource(id) => *id == target,
        Node::Over { bottom, top } => {
            references_resource(bottom, target) || references_resource(top, target)
        }
        Node::Normalize { input, weight } => {
            references_resource(input, target) || references_resource(weight, target)
        }
        Node::Mix { bottom, top, mask } => {
            references_resource(bottom, target)
                || references_resource(top, target)
                || references_resource(mask, target)
        }
        Node::Opacity { input, .. } | Node::Pigment { input, .. } | Node::Mesh { input, .. } => {
            references_resource(input, target)
        }
        Node::Solid { .. } | Node::Snapshot(_) | Node::RoundTip { .. } => false,
    }
}
