use std::{collections::HashSet, sync::Arc};

use glaphica_render::{
    geometry::{MeshMap, MeshVersion},
    graph::{self, Image, Node},
    storage::{ResourceStore, validate_dimensions},
};
use serde::{Deserialize, Serialize};

pub const MAX_COORD: f32 = 1_048_576.0;
pub const MAX_PARTS: usize = 96;
pub const MAX_VERTICES: usize = 4096;
pub const MAX_TRIANGLES: usize = 8192;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rig {
    pub version: u32,
    pub size: [u32; 2],
    pub pivot: [f32; 3],
    pub pose: Pose,
    /// Painter order, bottom to top; depth moves artwork but never reorders it.
    pub parts: Vec<Part>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pose {
    pub blink: f32,
    pub yaw: f32,
    pub pitch: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub resource: String,
    /// Source pixel coordinates; the image corners are (0, 0) and (width, height).
    pub uv: Vec<[f32; 2]>,
    pub open: Vec<[f32; 3]>,
    pub closed: Vec<[f32; 3]>,
    pub triangles: Vec<[usize; 3]>,
    #[serde(default = "yes")]
    pub visible: bool,
    #[serde(default = "yes")]
    pub turn: bool,
}

fn yes() -> bool {
    true
}

impl Rig {
    pub fn empty(size: [u32; 2]) -> Self {
        Self {
            version: 1,
            size,
            pivot: [size[0] as f32 * 0.5, size[1] as f32 * 0.5, 0.0],
            pose: Pose::default(),
            parts: Vec::new(),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err(format!(
                "unsupported rig version {} (expected 1)",
                self.version
            ));
        }
        validate_dimensions(self.size[0], self.size[1])?;
        self.pose.validate()?;
        if !self.pivot.iter().all(|v| v.abs() <= MAX_COORD) {
            return Err(format!("rig pivot coordinates must be within ±{MAX_COORD}"));
        }
        if self.parts.len() > MAX_PARTS {
            return Err(format!("rig exceeds {MAX_PARTS} parts"));
        }
        let mut names = HashSet::new();
        for part in &self.parts {
            part.validate()?;
            if !names.insert(&part.resource) {
                return Err(format!("duplicate rig part '{}'", part.resource));
            }
        }
        Ok(())
    }

    /// Interpolate in stage space (x right, y down, +z toward the viewer), then yaw
    /// about Y and pitch about X before discarding depth. Positive angles turn the nose right/up.
    pub fn projected(&self, part: &Part) -> Vec<[f32; 2]> {
        let Pose { blink, yaw, pitch } = self.pose;
        let (sy, cy) = yaw.to_radians().sin_cos();
        let (sp, cp) = pitch.to_radians().sin_cos();
        let [px, py, pz] = self.pivot;
        part.open
            .iter()
            .zip(&part.closed)
            .map(|(open, closed)| {
                let [x, y, z] = [0, 1, 2].map(|i| (1.0 - blink) * open[i] + blink * closed[i]);
                if !part.turn || (yaw == 0.0 && pitch == 0.0) {
                    return [x, y];
                }
                let (x, y, z) = (x - px, y - py, z - pz);
                let depth = cy * z - sy * x;
                [px + cy * x + sy * z, py + cp * y - sp * depth]
            })
            .collect()
    }

    /// Build the document graph from a validated rig; retain resource identities for painting.
    pub fn image(&self, resources: &ResourceStore) -> Result<Image, String> {
        let [width, height] = self.size;
        let mut image = None;
        for part in &self.parts {
            let id = resources
                .find(&part.resource)
                .ok_or_else(|| format!("rig references missing resource '{}'", part.resource))?;
            if !part.visible {
                continue;
            }
            let layer = Arc::new(Node::Mesh {
                input: graph::resource(id),
                mapping: Arc::new(part.mapping(self.projected(part))?),
                width,
                height,
            });
            image = Some(match image {
                Some(bottom) => graph::over(bottom, layer),
                None => layer,
            });
        }
        Ok(image.unwrap_or_else(|| {
            Arc::new(Node::Solid {
                width,
                height,
                color: [0.0; 4],
            })
        }))
    }
}

impl Pose {
    pub fn validate(&self) -> Result<(), String> {
        if !(0.0..=1.0).contains(&self.blink)
            || !(-45.0..=45.0).contains(&self.yaw)
            || !(-30.0..=30.0).contains(&self.pitch)
        {
            return Err("pose needs blink in [0, 1], yaw in ±45° and pitch in ±30°".into());
        }
        Ok(())
    }
}

impl Part {
    /// A centered 3×3 lattice at native scale, fit down if larger than the stage.
    pub fn grid(name: String, texture: [u32; 2], stage: [u32; 2]) -> Self {
        let [w, h] = texture.map(|v| v as f32);
        let [sw, sh] = stage.map(|v| v as f32);
        let scale = (sw / w).min(sh / h).min(1.0);
        let (left, top) = ((sw - w * scale) * 0.5, (sh - h * scale) * 0.5);
        let uv: Vec<_> = (0..9)
            .map(|i| [(i % 3) as f32 * 0.5 * w, (i / 3) as f32 * 0.5 * h])
            .collect();
        let open: Vec<_> = uv
            .iter()
            .map(|[u, v]| [left + u * scale, top + v * scale, 0.0])
            .collect();
        let triangles = [0, 1, 3, 4]
            .into_iter()
            .flat_map(|i| [[i, i + 1, i + 4], [i, i + 4, i + 3]])
            .collect();
        Self {
            resource: name,
            uv,
            closed: open.clone(),
            open,
            triangles,
            visible: true,
            turn: true,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.resource.trim().is_empty() {
            return Err("rig part needs a resource name".into());
        }
        let n = self.uv.len();
        if !(3..=MAX_VERTICES).contains(&n) || self.open.len() != n || self.closed.len() != n {
            return Err(format!(
                "part '{}': expected 3–{MAX_VERTICES} UVs with matching open and closed vertices",
                self.resource
            ));
        }
        if !(1..=MAX_TRIANGLES).contains(&self.triangles.len()) {
            return Err(format!(
                "part '{}': expected 1–{MAX_TRIANGLES} triangles",
                self.resource
            ));
        }
        if !self
            .uv
            .iter()
            .flatten()
            .chain(self.open.iter().flatten())
            .chain(self.closed.iter().flatten())
            .all(|v| v.abs() <= MAX_COORD)
        {
            return Err(format!(
                "part '{}': coordinates must be within ±{MAX_COORD}",
                self.resource
            ));
        }
        // The renderer owns zero-based index and source triangle degeneracy checks.
        self.mapping(self.uv.clone()).map(drop)
    }

    fn mapping(&self, positions: Vec<[f32; 2]>) -> Result<MeshMap, String> {
        let source = Arc::new(MeshVersion {
            positions: self.uv.clone(),
            triangles: self.triangles.clone(),
        });
        MeshMap::new(source, positions).map_err(|e| format!("part '{}': {e}", self.resource))
    }
}
