use std::{collections::HashMap, sync::Arc};

use crate::{
    geometry::MeshMap,
    storage::{Color, Raster, ResourceId, ResourceVersion},
};

pub type Image = Arc<Node>;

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
    Arc::new(Node::Over { bottom, top })
}

pub fn evaluate(
    image: &Image,
    resources: &HashMap<ResourceId, Arc<ResourceVersion>>,
) -> Result<Raster, String> {
    validate(image, resources)?;
    evaluate_validated(image, resources)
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
        Node::Over { bottom, top } => {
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
            let probes = (u64::from(*width) * u64::from(*height))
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
pub(crate) fn evaluate_validated(
    image: &Image,
    resources: &HashMap<ResourceId, Arc<ResourceVersion>>,
) -> Result<Raster, String> {
    match image.as_ref() {
        Node::Resource(id) => copy_resource(&resources[id]),
        Node::Snapshot(version) => copy_resource(version),
        Node::Solid {
            width,
            height,
            color,
        } => Ok(Raster {
            width: *width,
            height: *height,
            pixels: vec![*color; *width as usize * *height as usize],
        }),
        Node::RoundTip { size, hardness } => {
            let square = hardness * hardness;
            let h = square * square * square;
            let exponent = 1.5 * (1.0 - h);
            let gain = 1.0 + 3.0 * h;
            let pixels = (0..*size)
                .flat_map(|y| {
                    (0..*size).map(move |x| {
                        let x = (x as f32 + 0.5) * 2.0 / *size as f32 - 1.0;
                        let y = (y as f32 + 0.5) * 2.0 / *size as f32 - 1.0;
                        let radius2 = x * x + y * y;
                        let thickness = if radius2 < 1.0 {
                            (1.0 - radius2).powf(exponent) * gain
                        } else {
                            0.0
                        };
                        [thickness; 4]
                    })
                })
                .collect();
            Ok(Raster {
                width: *size,
                height: *size,
                pixels,
            })
        }
        Node::Pigment {
            input,
            color,
            opacity,
        } => {
            let mut result = evaluate_validated(input, resources)?;
            for pixel in &mut result.pixels {
                let alpha = (1.05 * (1.0 - (-pixel[3]).exp())).min(1.0) * opacity;
                *pixel = color.map(|channel| channel * alpha);
            }
            Ok(result)
        }
        Node::Over { bottom, top } => {
            let mut target = evaluate_validated(bottom, resources)?;
            let source = evaluate_validated(top, resources)?;
            for y in 0..target.height.min(source.height) {
                for x in 0..target.width.min(source.width) {
                    let src = source.get(x as i32, y as i32);
                    let dst = target.get(x as i32, y as i32);
                    target.set(
                        x,
                        y,
                        std::array::from_fn(|i| src[i] + (1.0 - src[3]) * dst[i]),
                    );
                }
            }
            Ok(target)
        }
        Node::Normalize { input, weight } => {
            let mut target = evaluate_validated(input, resources)?;
            let weight = evaluate_validated(weight, resources)?;
            for y in 0..target.height {
                for x in 0..target.width {
                    let mass = weight.get(x as i32, y as i32)[3];
                    let value = if mass == 0.0 {
                        [0.0; 4]
                    } else {
                        target.get(x as i32, y as i32).map(|v| v / mass)
                    };
                    target.set(x, y, value);
                }
            }
            Ok(target)
        }
        Node::Mix { bottom, top, mask } => {
            let mut target = evaluate_validated(bottom, resources)?;
            let source = evaluate_validated(top, resources)?;
            let mask = evaluate_validated(mask, resources)?;
            for y in 0..target.height {
                for x in 0..target.width {
                    let t = mask.get(x as i32, y as i32)[3].clamp(0.0, 1.0);
                    let a = target.get(x as i32, y as i32);
                    let b = source.get(x as i32, y as i32);
                    target.set(x, y, std::array::from_fn(|i| a[i] * (1.0 - t) + b[i] * t));
                }
            }
            Ok(target)
        }
        Node::Opacity { input, opacity } => {
            let mut result = evaluate_validated(input, resources)?;
            for color in &mut result.pixels {
                for channel in color {
                    *channel *= opacity;
                }
            }
            Ok(result)
        }
        Node::Mesh {
            input,
            mapping,
            width,
            height,
        } => {
            let source = evaluate_validated(input, resources)?;
            let mut result = Raster {
                width: *width,
                height: *height,
                pixels: vec![[0.0; 4]; *width as usize * *height as usize],
            };
            for y in 0..*height {
                for x in 0..*width {
                    if let Some(hit) = mapping.sample([x as f32 + 0.5, y as f32 + 0.5], false) {
                        result.set(x, y, source.sample(hit.position[0], hit.position[1]));
                    }
                }
            }
            Ok(result)
        }
    }
}

fn copy_resource(version: &ResourceVersion) -> Result<Raster, String> {
    if version.gpu_image().is_some() {
        return Err(
            "CPU evaluation cannot access a GPU resource; use render and explicit read_frame"
                .into(),
        );
    }
    Ok(Raster {
        width: version.width,
        height: version.height,
        pixels: (0..version.height)
            .flat_map(|y| (0..version.width).map(move |x| version.get(x as i32, y as i32)))
            .collect(),
    })
}
