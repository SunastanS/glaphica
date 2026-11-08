use std::{collections::HashMap, fmt, sync::Arc};

use half::f16;

use crate::gpu::GpuImage;

pub type Color = [f32; 4];
pub type ResourceId = usize;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceInfo {
    pub path: String,
    pub id: Option<ResourceId>,
    pub size: Option<(u32, u32)>,
    pub dirty: bool,
}

/// Half-open pixel bounds, independent of the resource's physical storage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl Rect {
    pub fn full(width: u32, height: u32) -> Self {
        Self {
            x0: 0,
            y0: 0,
            x1: width,
            y1: height,
        }
    }

    pub fn is_empty(self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    pub fn clip(self, width: u32, height: u32) -> Self {
        Self {
            x0: self.x0.min(width),
            y0: self.y0.min(height),
            x1: self.x1.min(width),
            y1: self.y1.min(height),
        }
    }

    pub fn region(self) -> [u32; 4] {
        [self.x0, self.y0, self.x1 - self.x0, self.y1 - self.y0]
    }
}

const TILE_SIDE: u32 = 64;
const TILE_PIXELS: usize = (TILE_SIDE * TILE_SIDE) as usize;
const TRANSPARENT: Color = [0.0; 4];
type Tile = Vec<[f16; 4]>;

pub fn validate_dimensions(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err("image dimensions must be positive".into());
    }
    if width > 4096 || height > 4096 || u64::from(width) * u64::from(height) > 4_194_304 {
        return Err("images are limited to 4096 per side and 4,194,304 pixels".into());
    }
    Ok(())
}

#[derive(Clone)]
pub struct ResourceVersion {
    pub width: u32,
    pub height: u32,
    data: ResourceData,
}

#[derive(Clone)]
enum ResourceData {
    Cpu(HashMap<(u32, u32), Arc<Tile>>),
    Gpu(GpuImage),
}

impl fmt::Debug for ResourceVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResourceVersion")
            .field("width", &self.width)
            .field("height", &self.height)
            .field(
                "storage",
                &if self.gpu_image().is_some() {
                    "GPU"
                } else {
                    "CPU"
                },
            )
            .finish()
    }
}

// CPU versions compare pixels; resident versions compare immutable buffer identity.
impl PartialEq for ResourceVersion {
    fn eq(&self, other: &Self) -> bool {
        if (self.width, self.height) != (other.width, other.height) {
            return false;
        }
        match (&self.data, &other.data) {
            (ResourceData::Gpu(a), ResourceData::Gpu(b)) => Arc::ptr_eq(&a.buffer, &b.buffer),
            (ResourceData::Cpu(tiles), ResourceData::Cpu(other_tiles)) => {
                tiles.iter().all(|(coord, tile)| {
                    other_tiles.get(coord).map_or_else(
                        || tile.iter().all(|pixel| *pixel == [f16::ZERO; 4]),
                        |other_tile| tile == other_tile,
                    )
                }) && other_tiles.iter().all(|(coord, tile)| {
                    tiles.contains_key(coord) || tile.iter().all(|pixel| *pixel == [f16::ZERO; 4])
                })
            }
            _ => false,
        }
    }
}

impl ResourceVersion {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            data: ResourceData::Cpu(HashMap::new()),
        }
    }

    // Pixels use f16 values; submit recorded writes before publishing or returning the version.
    pub(crate) fn from_gpu(image: GpuImage) -> Self {
        Self {
            width: image.width,
            height: image.height,
            data: ResourceData::Gpu(image),
        }
    }

    pub fn gpu_image(&self) -> Option<&GpuImage> {
        match &self.data {
            ResourceData::Gpu(image) => Some(image),
            ResourceData::Cpu(_) => None,
        }
    }

    pub(crate) fn is_cpu_empty(&self) -> bool {
        matches!(&self.data, ResourceData::Cpu(tiles) if tiles.is_empty())
    }

    /// CPU reference access. Resident versions require an explicit Engine::read_frame.
    pub fn get(&self, x: i32, y: i32) -> Color {
        let ResourceData::Cpu(tiles) = &self.data else {
            panic!("GPU resource pixels require explicit read_frame");
        };
        if x < 0 || y < 0 || x as u32 >= self.width || y as u32 >= self.height {
            return TRANSPARENT;
        }
        let (x, y) = (x as u32, y as u32);
        tiles
            .get(&(x / TILE_SIDE, y / TILE_SIDE))
            .map(|tile| {
                tile[((y % TILE_SIDE) * TILE_SIDE + x % TILE_SIDE) as usize].map(f16::to_f32)
            })
            .unwrap_or(TRANSPARENT)
    }

    pub fn set(&mut self, x: u32, y: u32, color: Color) {
        let ResourceData::Cpu(tiles) = &mut self.data else {
            panic!("GPU resource versions are immutable");
        };
        if x >= self.width || y >= self.height {
            return;
        }
        let coord = (x / TILE_SIDE, y / TILE_SIDE);
        if color == TRANSPARENT && !tiles.contains_key(&coord) {
            return;
        }
        let tile = tiles
            .entry(coord)
            .or_insert_with(|| Arc::new(vec![[f16::ZERO; 4]; TILE_PIXELS]));
        Arc::make_mut(tile)[((y % TILE_SIDE) * TILE_SIDE + x % TILE_SIDE) as usize] =
            color.map(f16::from_f32);
    }

    pub fn sample(&self, x: f32, y: f32) -> Color {
        bilinear(x, y, self.width, self.height, |x, y| self.get(x, y))
    }
}

#[derive(Clone, Debug)]
pub struct Raster {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<Color>,
}

impl Raster {
    pub fn new(width: u32, height: u32) -> Result<Self, String> {
        validate_dimensions(width, height)?;
        Ok(Self {
            width,
            height,
            pixels: vec![TRANSPARENT; width as usize * height as usize],
        })
    }

    pub fn get(&self, x: i32, y: i32) -> Color {
        if x < 0 || y < 0 || x as u32 >= self.width || y as u32 >= self.height {
            return TRANSPARENT;
        }
        self.pixels[y as usize * self.width as usize + x as usize]
    }

    pub fn set(&mut self, x: u32, y: u32, color: Color) {
        if x < self.width && y < self.height {
            self.pixels[y as usize * self.width as usize + x as usize] = color;
        }
    }

    pub fn sample(&self, x: f32, y: f32) -> Color {
        bilinear(x, y, self.width, self.height, |x, y| self.get(x, y))
    }

    pub fn to_version(&self) -> ResourceVersion {
        let mut version = ResourceVersion::new(self.width, self.height);
        for y in 0..self.height {
            for x in 0..self.width {
                version.set(x, y, self.get(x as i32, y as i32));
            }
        }
        version
    }
}

fn bilinear(x: f32, y: f32, width: u32, height: u32, get: impl Fn(i32, i32) -> Color) -> Color {
    if !x.is_finite()
        || !y.is_finite()
        || x <= -0.5
        || y <= -0.5
        || x >= width as f32 + 0.5
        || y >= height as f32 + 0.5
    {
        return TRANSPARENT;
    }
    let (x, y) = (x - 0.5, y - 0.5);
    let (left, top) = (x.floor() as i32, y.floor() as i32);
    let (dx, dy) = (x - left as f32, y - top as f32);
    let samples = [
        (get(left, top), (1.0 - dx) * (1.0 - dy)),
        (get(left + 1, top), dx * (1.0 - dy)),
        (get(left, top + 1), (1.0 - dx) * dy),
        (get(left + 1, top + 1), dx * dy),
    ];
    let mut color = TRANSPARENT;
    for (pixel, weight) in samples {
        for channel in 0..4 {
            color[channel] += pixel[channel] * weight;
        }
    }
    color
}

#[derive(Clone, Default)]
pub struct ResourceStore {
    names: HashMap<String, ResourceId>,
    versions: Vec<Arc<ResourceVersion>>,
}

impl ResourceStore {
    pub fn find(&self, name: &str) -> Option<ResourceId> {
        self.names.get(name).copied()
    }

    pub fn catalog(&self) -> Vec<ResourceInfo> {
        let mut entries: Vec<_> = self
            .names
            .iter()
            .map(|(path, &id)| {
                let version = &self.versions[id];
                ResourceInfo {
                    path: path.clone(),
                    id: Some(id),
                    size: Some((version.width, version.height)),
                    dirty: true,
                }
            })
            .collect();
        entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        entries
    }

    pub fn resource(&mut self, name: &str, width: u32, height: u32) -> Result<ResourceId, String> {
        validate_dimensions(width, height)?;
        if let Some(&id) = self.names.get(name) {
            let version = &self.versions[id];
            if version.width != width || version.height != height {
                return Err(format!("resource '{name}' already has a different size"));
            }
            return Ok(id);
        }
        if self.versions.len() >= 128 {
            return Err("documents are limited to 128 resources".into());
        }
        let id = self.versions.len();
        self.versions
            .push(Arc::new(ResourceVersion::new(width, height)));
        self.names.insert(name.to_owned(), id);
        Ok(id)
    }

    pub fn snapshot(&self) -> HashMap<ResourceId, Arc<ResourceVersion>> {
        self.versions.iter().cloned().enumerate().collect()
    }

    pub fn get(&self, id: ResourceId) -> Result<Arc<ResourceVersion>, String> {
        self.versions
            .get(id)
            .cloned()
            .ok_or_else(|| format!("unknown resource {id}"))
    }

    pub fn publish(&mut self, id: ResourceId, version: Arc<ResourceVersion>) -> Result<(), String> {
        let current = self
            .versions
            .get_mut(id)
            .ok_or_else(|| format!("unknown resource {id}"))?;
        if current.width != version.width || current.height != version.height {
            return Err("publishing cannot change a resource's dimensions".into());
        }
        *current = version;
        Ok(())
    }
}
