use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};

use crate::{
    geometry::{MeshMap, Point},
    gpu::{Buffer, Gpu, GpuImage, Params},
    graph::{self, Image, Node},
    storage::{Color, Raster, Rect, ResourceId, ResourceVersion, validate_dimensions},
    stroke::Stamp,
};

#[derive(Clone)]
enum CacheKey {
    Resource(Weak<ResourceVersion>),
    Mesh(Weak<MeshMap>),
    Node(Weak<Node>, Vec<Buffer>),
}

impl CacheKey {
    fn matches(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Resource(a), Self::Resource(b)) => a.ptr_eq(b),
            (Self::Mesh(a), Self::Mesh(b)) => a.ptr_eq(b),
            (Self::Node(a, inputs), Self::Node(b, others)) => {
                a.ptr_eq(b)
                    && inputs.len() == others.len()
                    && inputs.iter().zip(others).all(|(a, b)| Arc::ptr_eq(a, b))
            }
            _ => false,
        }
    }

    fn alive(&self) -> bool {
        match self {
            Self::Resource(source) => source.strong_count() > 0,
            Self::Mesh(source) => source.strong_count() > 0,
            Self::Node(source, _) => source.strong_count() > 0,
        }
    }

    fn retained_bytes(&self) -> u64 {
        match self {
            Self::Node(_, inputs) => inputs.iter().map(|input| input.size).sum(),
            _ => 0,
        }
    }
}

#[derive(Clone)]
enum Cached {
    Image(GpuImage),
    Vertices(Buffer),
}

impl Cached {
    fn bytes(&self) -> u64 {
        match self {
            Self::Image(image) => image.buffer.size,
            Self::Vertices(buffer) => buffer.size,
        }
    }
}

#[derive(Default)]
pub(crate) struct GraphCache {
    entries: Vec<(CacheKey, Cached, u64)>,
    clock: u64,
    dummy: Option<Buffer>,
}

impl GraphCache {
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.dummy = None;
    }

    fn get(&mut self, key: &CacheKey) -> Option<Cached> {
        self.clock = self.clock.wrapping_add(1);
        self.entries
            .iter_mut()
            .find(|(existing, _, _)| existing.matches(key))
            .map(|(_, value, used)| {
                *used = self.clock;
                value.clone()
            })
    }

    fn previous_node(&self, node: &Image) -> Option<(Vec<Buffer>, GpuImage)> {
        self.entries
            .iter()
            .find_map(|(key, value, _)| match (key, value) {
                (CacheKey::Node(source, inputs), Cached::Image(image))
                    if source.as_ptr() == Arc::as_ptr(node) =>
                {
                    Some((inputs.clone(), image.clone()))
                }
                _ => None,
            })
    }

    fn insert(&mut self, key: CacheKey, value: Cached) {
        self.clock = self.clock.wrapping_add(1);
        // Drop obsolete versions of a node, while retaining child identities against address reuse.
        self.entries.retain(|(existing, _, _)| {
            existing.alive()
                && !match (existing, &key) {
                    (CacheKey::Node(a, _), CacheKey::Node(b, _)) => a.ptr_eq(b),
                    _ => existing.matches(&key),
                }
        });
        self.entries.push((key, value, self.clock));
        while self.entries.len() > 64
            || self
                .entries
                .iter()
                .map(|(key, value, _)| key.retained_bytes() + value.bytes())
                .sum::<u64>()
                > 64 * 1024 * 1024
        {
            let Some((oldest, _)) = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.2)
            else {
                break;
            };
            self.entries.swap_remove(oldest);
        }
    }
}

impl Gpu {
    pub fn evaluate_image(
        &mut self,
        image: &Image,
        resources: &HashMap<ResourceId, Arc<ResourceVersion>>,
        overrides: &HashMap<ResourceId, GpuImage>,
    ) -> Result<GpuImage, String> {
        let result = (|| {
            graph::validate(image, resources)?;
            for (id, image) in overrides {
                if !image.buffer.belongs_to(&self.context()) {
                    return Err("GPU image belongs to a different device context".into());
                }
                let version = resources
                    .get(id)
                    .ok_or_else(|| format!("GPU override has no resource {id}"))?;
                if (version.width, version.height) != (image.width, image.height) {
                    return Err(format!("GPU override dimensions differ for resource {id}"));
                }
            }
            self.record_image(image, resources, overrides)
        })();
        if result.is_err() {
            self.abort();
        }
        result
    }

    // The graph is validated at load/begin, and resource replacements preserve dimensions.
    pub(crate) fn record_image(
        &mut self,
        image: &Image,
        resources: &HashMap<ResourceId, Arc<ResourceVersion>>,
        overrides: &HashMap<ResourceId, GpuImage>,
    ) -> Result<GpuImage, String> {
        self.graph_cache.entries.retain(|(key, _, _)| key.alive());
        let dummy = match &self.graph_cache.dummy {
            Some(buffer) => buffer.clone(),
            None => {
                let buffer = self.upload(&[0; 16])?;
                self.graph_cache.dummy = Some(buffer.clone());
                buffer
            }
        };
        self.lower_image(image, resources, overrides, &dummy, &mut HashMap::new())
    }

    pub fn upload_version(&mut self, version: &Arc<ResourceVersion>) -> Result<GpuImage, String> {
        let result = (|| {
            validate_dimensions(version.width, version.height)?;
            if let Some(image) = version.gpu_image() {
                if (version.width, version.height) != (image.width, image.height) {
                    return Err("GPU resource dimensions differ from its image".into());
                }
            }
            self.import_version(version)
        })();
        if result.is_err() {
            self.abort();
        }
        result
    }

    pub(crate) fn import_version(
        &mut self,
        version: &Arc<ResourceVersion>,
    ) -> Result<GpuImage, String> {
        if let Some(image) = version.gpu_image() {
            if !image.buffer.belongs_to(&self.context()) {
                return Err("GPU image belongs to a different device context".into());
            }
            return Ok(image.clone());
        }
        let key = CacheKey::Resource(Arc::downgrade(version));
        if let Some(Cached::Image(image)) = self.graph_cache.get(&key) {
            return Ok(image);
        }
        let image = GpuImage {
            width: version.width,
            height: version.height,
            change: None,
            buffer: if version.is_host_empty() {
                self.allocate(image_bytes(version.width, version.height))?
            } else {
                self.upload(&resource_bytes(version))?
            },
        };
        self.graph_cache.insert(key, Cached::Image(image.clone()));
        Ok(image)
    }

    pub fn read_image(&mut self, image: &GpuImage) -> Result<Raster, String> {
        let result = (|| {
            if !image.buffer.belongs_to(&self.context()) {
                return Err("GPU image belongs to a different device context".into());
            }
            Ok(raster_from_bytes(
                image.width,
                image.height,
                &self.readback(&image.buffer)?,
            ))
        })();
        if result.is_err() {
            self.abort();
        }
        result
    }

    fn lower_image(
        &mut self,
        image: &Image,
        resources: &HashMap<ResourceId, Arc<ResourceVersion>>,
        overrides: &HashMap<ResourceId, GpuImage>,
        dummy: &Buffer,
        memo: &mut HashMap<usize, GpuImage>,
    ) -> Result<GpuImage, String> {
        let identity = Arc::as_ptr(image) as usize;
        if let Some(output) = memo.get(&identity) {
            return Ok(output.clone());
        }
        let imported = match image.as_ref() {
            Node::Resource(id) => Some(match overrides.get(id) {
                Some(image) => image.clone(),
                None => self.import_version(&resources[id])?,
            }),
            Node::Snapshot(version) => Some(self.import_version(version)?),
            _ => None,
        };
        if let Some(output) = imported {
            memo.insert(identity, output.clone());
            return Ok(output);
        }
        let mut params = Params::default();
        let mut inputs = [dummy.clone(), dummy.clone(), dummy.clone()];
        let mut dependencies = Vec::new();
        let previous = self.graph_cache.previous_node(image);
        let changed = |image: &GpuImage, index: usize| {
            previous
                .as_ref()
                .and_then(|(inputs, _)| image.changed_region(&inputs[index]))
        };
        let mut dirty = None;
        let (width, height) = match image.as_ref() {
            Node::Solid {
                width,
                height,
                color,
            } => {
                params.color = *color;
                (*width, *height)
            }
            Node::RoundTip { size, hardness } => {
                params.meta[0] = 7;
                params.brush[0] = *hardness;
                (*size, *size)
            }
            Node::Pigment {
                input,
                color,
                opacity,
            } => {
                let a = self.lower_image(input, resources, overrides, dummy, memo)?;
                dirty = changed(&a, 0);
                params.meta[0] = 8;
                params.sizes = [a.width, a.height, 0, 0];
                params.color = *color;
                params.brush[3] = *opacity;
                dependencies.push(a.buffer.clone());
                inputs[0] = a.buffer;
                (a.width, a.height)
            }
            Node::Over { bottom, top, mode } => {
                let a = self.lower_image(bottom, resources, overrides, dummy, memo)?;
                let b = self.lower_image(top, resources, overrides, dummy, memo)?;
                dirty = changed(&a, 0).zip(changed(&b, 1)).map(|(a, b)| a.union(b));
                params.meta[0] = 2;
                params.meta[3] = u32::from(*mode == crate::graph::BlendMode::Add);
                params.sizes = [a.width, a.height, b.width, b.height];
                dependencies = vec![a.buffer.clone(), b.buffer.clone()];
                inputs = [a.buffer, b.buffer, dummy.clone()];
                (a.width, a.height)
            }
            Node::Normalize { input, weight } => {
                let a = self.lower_image(input, resources, overrides, dummy, memo)?;
                let b = self.lower_image(weight, resources, overrides, dummy, memo)?;
                dirty = changed(&a, 0).zip(changed(&b, 1)).map(|(a, b)| a.union(b));
                params.meta[0] = 9;
                params.sizes = [a.width, a.height, b.width, b.height];
                dependencies = vec![a.buffer.clone(), b.buffer.clone()];
                inputs = [a.buffer, b.buffer, dummy.clone()];
                (a.width, a.height)
            }
            Node::Mix { bottom, top, mask } => {
                let a = self.lower_image(bottom, resources, overrides, dummy, memo)?;
                let b = self.lower_image(top, resources, overrides, dummy, memo)?;
                let c = self.lower_image(mask, resources, overrides, dummy, memo)?;
                dirty = changed(&a, 0)
                    .zip(changed(&b, 1))
                    .zip(changed(&c, 2))
                    .map(|((a, b), c)| a.union(b).union(c));
                params.meta[0] = 10;
                params.sizes = [a.width, a.height, b.width, b.height];
                // Image dimensions are at most 4096, exactly representable as f32.
                params.brush[0] = c.width as f32;
                params.brush[1] = c.height as f32;
                dependencies = vec![a.buffer.clone(), b.buffer.clone(), c.buffer.clone()];
                inputs = [a.buffer, b.buffer, c.buffer];
                (a.width, a.height)
            }
            Node::Opacity { input, opacity } => {
                let a = self.lower_image(input, resources, overrides, dummy, memo)?;
                dirty = changed(&a, 0);
                params.meta[0] = 3;
                params.sizes = [a.width, a.height, 0, 0];
                params.brush[3] = *opacity;
                dependencies.push(a.buffer.clone());
                inputs[0] = a.buffer;
                (a.width, a.height)
            }
            Node::Mesh {
                input,
                mapping,
                width,
                height,
            } => {
                let a = self.lower_image(input, resources, overrides, dummy, memo)?;
                dirty = changed(&a, 0).map(|dirty| mapping.project_region(dirty, *width, *height));
                let vertices = self.mesh_vertices(mapping)?;
                dependencies = vec![a.buffer.clone(), vertices.clone()];
                inputs = [a.buffer, dummy.clone(), vertices];
                params.meta[0] = 4;
                params.meta[3] = mapping.source.triangles.len() as u32;
                params.sizes = [a.width, a.height, 0, 0];
                (*width, *height)
            }
            Node::Resource(_) | Node::Snapshot(_) => unreachable!(),
        };
        let key = CacheKey::Node(Arc::downgrade(image), dependencies);
        let output = if let Some(Cached::Image(output)) = self.graph_cache.get(&key) {
            output
        } else {
            let full = Rect::full(width, height);
            // A fresh mesh buffer is cleared on allocation. Only shaded pixels inside
            // the projected part can differ from transparent black.
            let region = match image.as_ref() {
                Node::Mesh { mapping, .. } => {
                    let bounds = mapping.output_bounds(width, height);
                    dirty.map_or(bounds, |r| Rect {
                        x0: r.x0.max(bounds.x0),
                        y0: r.y0.max(bounds.y0),
                        x1: r.x1.min(bounds.x1),
                        y1: r.y1.min(bounds.y1),
                    })
                }
                _ => dirty.unwrap_or(full).clip(width, height),
            };
            if region.is_empty()
                && let Some((_, output)) = &previous
            {
                self.graph_cache.insert(key, Cached::Image(output.clone()));
                memo.insert(identity, output.clone());
                return Ok(output.clone());
            }
            params.meta[1] = width;
            params.meta[2] = height;
            let output = GpuImage {
                width,
                height,
                buffer: self.allocate(image_bytes(width, height))?,
                change: previous
                    .as_ref()
                    .map(|(_, image)| (Arc::downgrade(&image.buffer), region)),
            };
            if dirty.is_some() && region != full {
                self.copy(&previous.as_ref().unwrap().1.buffer, &output.buffer)?;
            }
            if !region.is_empty() {
                params.region = region.region();
                self.dispatch(params, [&inputs[0], &inputs[1], &inputs[2]], &output.buffer)?;
            }
            self.graph_cache.insert(key, Cached::Image(output.clone()));
            output
        };
        memo.insert(identity, output.clone());
        Ok(output)
    }

    fn mesh_vertices(&mut self, mapping: &Arc<MeshMap>) -> Result<Buffer, String> {
        let key = CacheKey::Mesh(Arc::downgrade(mapping));
        if let Some(Cached::Vertices(buffer)) = self.graph_cache.get(&key) {
            return Ok(buffer);
        }
        let capacity = mapping.source.triangles.len() * 48;
        let mut vertices = Vec::with_capacity(capacity.max(16));
        for triangle in &mapping.source.triangles {
            for &index in triangle {
                let source = &mapping.source.positions[index];
                let output = &mapping.positions[index];
                for value in source.iter().chain(output) {
                    vertices.extend_from_slice(&value.to_ne_bytes());
                }
            }
        }
        if vertices.is_empty() {
            vertices.resize(16, 0);
        }
        let buffer = self.upload(&vertices)?;
        self.graph_cache
            .insert(key, Cached::Vertices(buffer.clone()));
        Ok(buffer)
    }

    pub(crate) fn quantize_image(
        &mut self,
        source: &GpuImage,
        width: u32,
        height: u32,
        previous: Option<&GpuImage>,
        dirty: Rect,
    ) -> Result<GpuImage, String> {
        let full = Rect::full(width, height);
        let dirty = if previous.is_some() {
            dirty.clip(width, height)
        } else {
            full
        };
        if dirty.is_empty() {
            return Ok(previous.unwrap().clone());
        }
        let output = GpuImage {
            width,
            height,
            buffer: self.allocate(image_bytes(width, height))?,
            change: previous.map(|image| (Arc::downgrade(&image.buffer), dirty)),
        };
        if dirty != full {
            self.copy(&previous.unwrap().buffer, &output.buffer)?;
        }
        let params = Params {
            meta: [6, width, height, 0],
            sizes: [source.width, source.height, 0, 0],
            region: dirty.region(),
            ..Params::default()
        };
        self.dispatch(params, [&source.buffer; 3], &output.buffer)?;
        Ok(output)
    }

    pub(crate) fn stamp_image(
        &mut self,
        destination: &GpuImage,
        stamp: &Stamp,
        resolved: &GpuImage,
        mask: Option<&GpuImage>,
        position: Point,
    ) -> Result<GpuImage, String> {
        if stamp.radius == 0.0 || stamp.amount == 0.0 {
            return Ok(destination.clone());
        }
        let mut params = stamp_params(destination.width, destination.height, stamp, position);
        params.sizes[2] = resolved.width;
        params.sizes[3] = resolved.height;
        if let Some(mask) = mask {
            params.meta[3] |= 2;
            params.sizes[0] = mask.width;
            params.sizes[1] = mask.height;
        }
        let placement = stamp.placement(position);
        let dirty = placement.region(destination.width, destination.height);
        if dirty.is_empty() {
            return Ok(destination.clone());
        }
        params.region = dirty.region();
        params.inverse = placement.inverse;
        let output = GpuImage {
            width: destination.width,
            height: destination.height,
            buffer: self.allocate(image_bytes(destination.width, destination.height))?,
            change: Some(match &destination.change {
                Some((base, prior)) => (base.clone(), prior.union(dirty)),
                None => (Arc::downgrade(&destination.buffer), dirty),
            }),
        };
        self.copy(&destination.buffer, &output.buffer)?;
        self.dispatch(
            params,
            [
                &destination.buffer,
                &resolved.buffer,
                mask.map_or(&destination.buffer, |mask| &mask.buffer),
            ],
            &output.buffer,
        )?;
        Ok(output)
    }

    pub fn stamp(
        &mut self,
        destination: &ResourceVersion,
        stamp: &Stamp,
        resolved: &Raster,
        mask: Option<&Raster>,
        position: Point,
    ) -> Result<ResourceVersion, String> {
        let result = (|| {
            stamp.validate()?;
            if position.iter().any(|value| !value.is_finite()) {
                return Err("stamp positions must be finite".into());
            }
            let destination = self.upload_version(&Arc::new(destination.clone()))?;
            validate_dimensions(resolved.width, resolved.height)?;
            if resolved.pixels.len() != resolved.width as usize * resolved.height as usize {
                return Err("stamp image storage does not match its dimensions".into());
            }
            let resolved = GpuImage {
                width: resolved.width,
                height: resolved.height,
                buffer: self.upload(&color_bytes(resolved.pixels.iter().copied()))?,
                change: None,
            };
            let mask = mask
                .map(|mask| -> Result<GpuImage, String> {
                    validate_dimensions(mask.width, mask.height)?;
                    if mask.pixels.len() != mask.width as usize * mask.height as usize {
                        return Err("stamp mask storage does not match its dimensions".into());
                    }
                    Ok(GpuImage {
                        width: mask.width,
                        height: mask.height,
                        buffer: self.upload(&color_bytes(mask.pixels.iter().copied()))?,
                        change: None,
                    })
                })
                .transpose()?;
            let output =
                self.stamp_image(&destination, stamp, &resolved, mask.as_ref(), position)?;
            self.submit()?;
            Ok(ResourceVersion::from_gpu(output))
        })();
        if result.is_err() {
            self.abort();
        }
        result
    }
}

fn stamp_params(width: u32, height: u32, stamp: &Stamp, position: Point) -> Params {
    Params {
        meta: [
            5,
            width,
            height,
            u32::from(stamp.canvas_sampling)
                | (u32::from(stamp.mode == crate::graph::BlendMode::Normal) << 2),
        ],
        brush: [position[0], position[1], stamp.radius, stamp.amount],
        extra: [
            stamp.offset[0],
            stamp.offset[1],
            stamp.sample_offset[0],
            stamp.sample_offset[1],
        ],
        ..Params::default()
    }
}

fn image_bytes(width: u32, height: u32) -> usize {
    width as usize * height as usize * 16
}

fn resource_bytes(version: &ResourceVersion) -> Vec<u8> {
    color_bytes(
        (0..version.height)
            .flat_map(|y| (0..version.width).map(move |x| version.get(x as i32, y as i32))),
    )
}

fn color_bytes(colors: impl Iterator<Item = Color>) -> Vec<u8> {
    colors
        .flat_map(|color| color.into_iter().flat_map(f32::to_ne_bytes))
        .collect()
}

fn raster_from_bytes(width: u32, height: u32, bytes: &[u8]) -> Raster {
    let pixels = bytes
        .chunks_exact(16)
        .map(|pixel| {
            std::array::from_fn(|channel| {
                f32::from_ne_bytes(pixel[channel * 4..channel * 4 + 4].try_into().unwrap())
            })
        })
        .collect();
    Raster {
        width,
        height,
        pixels,
    }
}
