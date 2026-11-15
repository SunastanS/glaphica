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

pub(crate) fn write_exr(path: &Path, raster: &Raster) -> Result<(), String> {
    static TEMP_ID: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().unwrap();
    fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", path.display()))?;
    let (temp_path, mut file) = loop {
        let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let mut name = path.file_name().unwrap().to_os_string();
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
    let mut write = || -> Result<(), String> {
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
        let mut writer = BufWriter::new(&mut file);
        image
            .write()
            .to_buffered(&mut writer)
            .map_err(|e| e.to_string())?;
        writer.flush().map_err(|e| e.to_string())?;
        drop(writer);
        file.sync_all().map_err(|e| e.to_string())?;
        fs::rename(&temp_path, path).map_err(|e| e.to_string())
    };
    let result = write();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result.map_err(|error| format!("{}: {error}", path.display()))
}
