use std::{collections::HashMap, sync::Arc};

use crate::{
    geometry::MeshMap,
    storage::{Color, ResourceId, ResourceVersion},
};

pub type Image = Arc<Node>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendMode {
    Normal,
    Add,
}

#[derive(Clone, Debug)]
pub enum Node {
    Resource(ResourceId),
    Snapshot(Arc<ResourceVersion>),
    Solid {
        width: u32,
        height: u32,
        color: Color,
    },
    RoundTip {
        size: u32,
        hardness: f32,
    },
    Pigment {
        input: Image,
        color: Color,
        opacity: f32,
    },
    Over {
        mode: BlendMode,
        bottom: Image,
        top: Image,
    },
    Normalize {
        input: Image,
        weight: Image,
    },
    Mix {
        bottom: Image,
        top: Image,
        mask: Image,
    },
    Opacity {
        input: Image,
        opacity: f32,
    },
    Mesh {
        input: Image,
        mapping: Arc<MeshMap>,
        width: u32,
        height: u32,
    },
}

pub fn resource(id: ResourceId) -> Image {
    Arc::new(Node::Resource(id))
}

pub fn over(bottom: Image, top: Image) -> Image {
    Arc::new(Node::Over {
        bottom,
        top,
        mode: BlendMode::Normal,
    })
}

/// Checks the complete expression without executing any pixel operations.
pub fn validate(
    image: &Image,
    resources: &HashMap<ResourceId, Arc<ResourceVersion>>,
) -> Result<(u32, u32), String> {
    validate_node(image, resources, 0, &mut 4096, &mut 16_777_216)
}

fn validate_node(
    image: &Image,
    resources: &HashMap<ResourceId, Arc<ResourceVersion>>,
    depth: usize,
    nodes_left: &mut usize,
    pixels_left: &mut u64,
) -> Result<(u32, u32), String> {
    if depth >= 128 || *nodes_left == 0 {
        return Err("render graph exceeds the depth or node limit".into());
    }
    *nodes_left -= 1;
    let size = match image.as_ref() {
        Node::Resource(id) => {
            let version = resources
                .get(id)
                .ok_or_else(|| format!("missing resource {id} in render snapshot"))?;
            (version.width, version.height)
        }
        Node::Snapshot(version) => (version.width, version.height),
        Node::Solid {
            width,
            height,
            color,
        } => {
            if color.iter().any(|c| !c.is_finite()) || !(0.0..=1.0).contains(&color[3]) {
                return Err("solid color must be finite with alpha in [0, 1]".into());
            }
            (*width, *height)
        }
        Node::Over { bottom, top, .. } => {
            let size = validate_node(bottom, resources, depth + 1, nodes_left, pixels_left)?;
            validate_node(top, resources, depth + 1, nodes_left, pixels_left)?;
            size
        }
        Node::Normalize { input, weight } => {
            let size = validate_node(input, resources, depth + 1, nodes_left, pixels_left)?;
            validate_node(weight, resources, depth + 1, nodes_left, pixels_left)?;
            size
        }
        Node::Mix { bottom, top, mask } => {
            let size = validate_node(bottom, resources, depth + 1, nodes_left, pixels_left)?;
            validate_node(top, resources, depth + 1, nodes_left, pixels_left)?;
            validate_node(mask, resources, depth + 1, nodes_left, pixels_left)?;
            size
        }
        Node::RoundTip { size, hardness } => {
            if !hardness.is_finite() || !(0.0..=1.0).contains(hardness) {
                return Err("round tip hardness must be finite and in [0, 1]".into());
            }
            (*size, *size)
        }
        Node::Pigment {
            input,
            color,
            opacity,
        } => {
            if color.iter().any(|c| !c.is_finite()) || !(0.0..=1.0).contains(&color[3]) {
                return Err("pigment color must be finite with alpha in [0, 1]".into());
            }
            if !opacity.is_finite() || !(0.0..=1.0).contains(opacity) {
                return Err("pigment opacity must be finite and in [0, 1]".into());
            }
            validate_node(input, resources, depth + 1, nodes_left, pixels_left)?
        }
        Node::Opacity { input, opacity } => {
            if !opacity.is_finite() || !(0.0..=1.0).contains(opacity) {
                return Err("opacity must be finite and in [0, 1]".into());
            }
            validate_node(input, resources, depth + 1, nodes_left, pixels_left)?
        }
        Node::Mesh {
            input,
            mapping,
            width,
            height,
        } => {
            let bounds = mapping.output_bounds(*width, *height);
            let covered = u64::from(bounds.x1.saturating_sub(bounds.x0))
                * u64::from(bounds.y1.saturating_sub(bounds.y0));
            let probes = covered
                .checked_mul(mapping.source.triangles.len().saturating_sub(1) as u64)
                .ok_or("mesh exceeds the evaluation work budget")?;
            *pixels_left = pixels_left
                .checked_sub(probes)
                .ok_or("mesh exceeds the evaluation work budget")?;
            validate_node(input, resources, depth + 1, nodes_left, pixels_left)?;
            (*width, *height)
        }
    };
    charge(size.0, size.1, pixels_left)?;
    Ok(size)
}

fn charge(width: u32, height: u32, pixels_left: &mut u64) -> Result<(), String> {
    crate::storage::validate_dimensions(width, height)?;
    *pixels_left = pixels_left
        .checked_sub(u64::from(width) * u64::from(height))
        .ok_or("render graph exceeds the evaluation pixel budget")?;
    Ok(())
}

// Resource versions may change after validation; their declared dimensions must stay fixed.
