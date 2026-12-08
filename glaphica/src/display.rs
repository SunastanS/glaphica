use std::{io::Write, path::Path};

use glaphica_render::{geometry::Point, storage::Raster};

pub struct View {
    pub scale: f32,
    pub offset: Point,
}

impl View {
    pub fn fit(width: u32, height: u32, document: (u32, u32)) -> Self {
        let scale = ((width as f32 - 48.0) / document.0 as f32)
            .min((height as f32 - 48.0) / document.1 as f32)
            .max(0.01);
        Self {
            scale,
            offset: [
                (width as f32 - document.0 as f32 * scale) * 0.5,
                (height as f32 - document.1 as f32 * scale) * 0.5,
            ],
        }
    }

    pub fn document_point(&self, point: Point) -> Point {
        [
            (point[0] - self.offset[0]) / self.scale,
            (point[1] - self.offset[1]) / self.scale,
        ]
    }

    pub fn zoom(&mut self, point: Point, factor: f32) {
        let before = self.document_point(point);
        self.scale = (self.scale * factor).clamp(0.05, 32.0);
        self.offset = [
            point[0] - before[0] * self.scale,
            point[1] - before[1] * self.scale,
        ];
    }
}

fn srgb(value: f32) -> u8 {
    let value = value.clamp(0.0, 1.0);
    let value = if value <= 0.0031308 {
        12.92 * value
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    (value * 255.0 + 0.5) as u8
}

pub fn export(image: &Raster, path: &Path) -> std::io::Result<()> {
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("png"))
    {
        return glaphica::write_png(path, image).map_err(std::io::Error::other);
    }
    let mut output = std::io::BufWriter::new(std::fs::File::create(path)?);
    write!(output, "P6\n{} {}\n255\n", image.width, image.height)?;
    for pixel in &image.pixels {
        output.write_all(&[0, 1, 2].map(|i| srgb(pixel[i] + 1.0 - pixel[3])))?;
    }
    output.flush()
}
