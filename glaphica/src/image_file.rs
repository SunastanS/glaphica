use exr::{
    meta::{BlockDescription, attribute::LevelMode},
    prelude::{
        Encoding, Image, Layer, LayerAttributes, SampleType, SpecificChannels, Vec2, traits::*,
    },
};
use glaphica_render::storage::{Raster, validate_dimensions};
use half::f16;
use std::{
    fs::{self, File, OpenOptions},
    io::{BufReader, BufWriter, ErrorKind, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

pub(crate) fn read_exr(
    path: &Path,
    expected_size: Option<(u32, u32)>,
) -> Result<Option<Raster>, String> {
    if path.metadata().is_ok_and(|m| !m.is_file()) {
        return Err(format!("{} is not a regular EXR file", path.display()));
    }
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let decode = || -> Result<Raster, String> {
        let chunks = exr::block::read(BufReader::new(file), true).map_err(|e| e.to_string())?;
        let [header] = chunks.headers() else {
            return Err("resource EXR must contain exactly one layer".into());
        };
        if header.deep {
            return Err("resource EXR cannot contain deep samples".into());
        }
        let width = u32::try_from(header.layer_size.0)
            .map_err(|_| "resource EXR width exceeds supported dimensions")?;
        let height = u32::try_from(header.layer_size.1)
            .map_err(|_| "resource EXR height exceeds supported dimensions")?;
        validate_dimensions(width, height)?;
        if header.own_attributes.layer_position != Vec2(0, 0) {
            return Err("resource EXR must have origin (0, 0)".into());
        }
        if let Some((expected_width, expected_height)) = expected_size
            && (width, height) != (expected_width, expected_height)
        {
            return Err(format!(
                "resource EXR must have declared size {expected_width} × {expected_height}, found {width} × {height}"
            ));
        }
        if matches!(header.blocks, BlockDescription::Tiles(tiles) if tiles.level_mode != LevelMode::Singular)
        {
            return Err("resource EXR must contain only one resolution level".into());
        }
        if header.channels.list.len() != 4
            || !header
                .channels
                .list
                .iter()
                .zip(["A", "B", "G", "R"])
                .all(|(channel, name)| {
                    channel.name == *name
                        && channel.sample_type == SampleType::F16
                        && channel.sampling == Vec2(1, 1)
                })
        {
            return Err("resource EXR must have exactly R, G, B, A channels of type HALF without subsampling".into());
        }
        let image = read()
            .no_deep_data()
            .largest_resolution_level()
            .rgba_channels(
                move |_, _| Raster {
                    width,
                    height,
                    pixels: vec![[0.0; 4]; width as usize * height as usize],
                },
                |raster, Vec2(x, y), (r, g, b, a): (f16, f16, f16, f16)| {
                    raster.pixels[y * raster.width as usize + x] = [r, g, b, a].map(f16::to_f32);
                },
            )
            .first_valid_layer()
            .all_attributes()
            .pedantic()
            .from_chunks(chunks)
            .map_err(|e| e.to_string())?;
        Ok(image.layer_data.channel_data.pixels)
    };
    decode()
        .map(Some)
        .map_err(|error| format!("{}: {error}", path.display()))
}

pub(crate) fn write_atomic(
    path: &Path,
    write: impl FnOnce(&mut File) -> Result<(), String>,
) -> Result<(), String> {
    static TEMP_ID: AtomicU64 = AtomicU64::new(0);
    let filename = path.file_name().ok_or("expected an output filename")?;
    let parent = path.parent().unwrap();
    fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", path.display()))?;
    let (temp_path, mut file) = loop {
        let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let mut name = filename.to_os_string();
        name.push(format!(".{}.{}.tmp", std::process::id(), id));
        let temp_path = parent.join(name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(file) => break (temp_path, file),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("{}: {error}", path.display())),
        }
    };
    let result = (|| {
        write(&mut file)?;
        file.sync_all().map_err(|e| e.to_string())?;
        fs::rename(&temp_path, path).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result.map_err(|error| format!("{}: {error}", path.display()))
}

pub(crate) fn write_exr(path: &Path, raster: &Raster) -> Result<(), String> {
    write_atomic(path, |file| {
        let channels = SpecificChannels::rgba(|Vec2(x, y): Vec2<usize>| {
            let [r, g, b, a] = raster.pixels[y * raster.width as usize + x].map(f16::from_f32);
            (r, g, b, a)
        });
        let image = Image::from_layer(Layer::new(
            (raster.width as usize, raster.height as usize),
            LayerAttributes::default(),
            Encoding::SMALL_LOSSLESS,
            channels,
        ));
        let mut writer = BufWriter::new(file);
        image
            .write()
            .to_buffered(&mut writer)
            .map_err(|e| e.to_string())?;
        writer.flush().map_err(|e| e.to_string())
    })
}

pub(crate) fn read_png(path: &Path) -> Result<Raster, String> {
    let decode = || -> Result<Raster, String> {
        if !path.is_file() {
            return Err("expected a regular PNG file".into());
        }
        let file = File::open(path).map_err(|e| e.to_string())?;
        let mut decoder = png::Decoder::new(BufReader::new(file));
        decoder.set_transformations(png::Transformations::EXPAND);
        let header = decoder.read_header_info().map_err(|e| e.to_string())?;
        validate_dimensions(header.width, header.height)?;
        let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
        if reader.info().animation_control.is_some() {
            return Err("material must be a still PNG, not an animation".into());
        }
        let mut bytes = vec![0; reader.output_buffer_size().ok_or("PNG is too large")?];
        let info = reader.next_frame(&mut bytes).map_err(|e| e.to_string())?;
        reader.finish().map_err(|e| e.to_string())?;
        let step = if info.bit_depth == png::BitDepth::Sixteen {
            2
        } else {
            1
        };
        let mut raster = Raster::new(info.width, info.height)?;
        for (dest, pixel) in raster
            .pixels
            .iter_mut()
            .zip(bytes.chunks_exact(info.color_type.samples() * step))
        {
            let sample = |i: usize| -> f32 {
                if step == 1 {
                    f32::from(pixel[i]) / 255.0
                } else {
                    f32::from(u16::from_be_bytes([pixel[2 * i], pixel[2 * i + 1]])) / 65535.0
                }
            };
            use png::ColorType::*;
            let (rgb, alpha) = match info.color_type {
                Grayscale => ([sample(0); 3], 1.0),
                GrayscaleAlpha => ([sample(0); 3], sample(1)),
                Rgb => ([sample(0), sample(1), sample(2)], 1.0),
                Rgba => ([sample(0), sample(1), sample(2)], sample(3)),
                Indexed => unreachable!("EXPAND resolves palette indices"),
            };
            let [r, g, b] = rgb.map(|v| {
                let linear = if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                };
                linear * alpha
            });
            // Match the stored EXR exactly, including before the first reopen.
            *dest = [r, g, b, alpha].map(|v| f16::from_f32(v).to_f32());
        }
        Ok(raster)
    };
    decode().map_err(|e| format!("{}: {e}", path.display()))
}

pub fn write_png(path: &Path, raster: &Raster) -> Result<(), String> {
    write_atomic(path, |file| {
        let mut encoder = png::Encoder::new(file, raster.width, raster.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        let mut bytes = Vec::with_capacity(raster.pixels.len() * 4);
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        for &[r, g, b, alpha] in &raster.pixels {
            bytes.extend([r, g, b].map(|channel| {
                let v = if alpha > 0.0 {
                    (channel / alpha).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                byte(if v <= 0.0031308 {
                    12.92 * v
                } else {
                    1.055 * v.powf(1.0 / 2.4) - 0.055
                })
            }));
            bytes.push(byte(alpha));
        }
        writer.write_image_data(&bytes).map_err(|e| e.to_string())?;
        writer.finish().map_err(|e| e.to_string())
    })
}
