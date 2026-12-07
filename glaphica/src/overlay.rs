use egui::{ColorImage, Rect, TextureId, epaint::{ClippedPrimitive, Primitive}};
use crate::Result;

pub fn update_atlas(atlas: &mut ColorImage, mut delta: egui::TexturesDelta) -> Result<(bool, bool)> {
    let updates = std::mem::take(&mut delta.set);
    let freed = std::mem::take(&mut delta.free);
    let changed = !updates.is_empty();
    for (id, patches) in updates {
        if id != TextureId::default() {
            return Err("unsupported panel texture".into());
        }
        for patch in patches {
            let egui::ImageData::Color(image) = patch.image;
            if let Some([x, y]) = patch.pos {
                let width = atlas.width();
                for (row, pixels) in image.pixels().chunks_exact(image.width()).enumerate() {
                    let start = (y + row) * width + x;
                    atlas.pixels_mut()[start..start + pixels.len()].copy_from_slice(pixels);
                }
            } else {
                *atlas = std::sync::Arc::unwrap_or_clone(image);
            }
        }
    }
    Ok((changed, freed.contains(&TextureId::default())))
}

// The presentation queue only requires compute. Bin triangles in paint order so
// each pixel visits just its tile and blends without atomics or a graphics queue.
pub fn tile_meshes(meshes: &[ClippedPrimitive], scale: f32, size: [u32; 2]) -> Result<Vec<u32>> {
    let cols = size[0].div_ceil(32);
    let rows = size[1].div_ceil(32);
    let mut tiles = vec![Vec::new(); (cols * rows) as usize];
    let mut words = vec![0; tiles.len() + 1];
    let screen = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(size[0] as f32, size[1] as f32));
    for item in meshes {
        let Primitive::Mesh(mesh) = &item.primitive else {
            return Err("unsupported panel paint callback".into());
        };
        if mesh.texture_id != TextureId::default() {
            return Err("unsupported panel mesh texture".into());
        }
        let clip = (item.clip_rect * scale).intersect(screen);
        let clip_at = words.len() as u32;
        words.extend([clip.min.x, clip.min.y, clip.max.x, clip.max.y].map(f32::to_bits));
        let vertices = words.len() as u32;
        for v in &mesh.vertices {
            words.extend([v.pos.x * scale, v.pos.y * scale, v.uv.x, v.uv.y].map(f32::to_bits));
            words.push(u32::from_le_bytes(v.color.to_array()));
        }
        for tri in mesh.indices.chunks_exact(3) {
            let points = [0, 1, 2].map(|i| mesh.vertices[tri[i] as usize].pos * scale);
            let bounds = Rect::from_points(&points).intersect(clip);
            if !bounds.is_positive() {
                continue;
            }
            let index = words.len() as u32;
            words.extend([clip_at, vertices + tri[0] * 5, vertices + tri[1] * 5, vertices + tri[2] * 5]);
            for y in bounds.top() as u32 / 32 .. (bounds.bottom().ceil() as u32).div_ceil(32) {
                for x in bounds.left() as u32 / 32 .. (bounds.right().ceil() as u32).div_ceil(32) {
                    tiles[(y * cols + x) as usize].push(index);
                }
            }
        }
    }
    let end = tiles.len();
    for (i, tile) in tiles.into_iter().enumerate() {
        words[i] = words.len() as u32;
        words.extend(tile);
    }
    words[end] = words.len() as u32;
    Ok(words)
}
