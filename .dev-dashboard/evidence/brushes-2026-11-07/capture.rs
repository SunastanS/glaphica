use std::{fs, io::Write, path::Path};

use glaphica::{script::Document, storage::Raster, stroke::{BrushInput, Engine, Frame}};

fn export(image: &Raster, path: &Path) -> std::io::Result<()> {
    let mut file = std::io::BufWriter::new(fs::File::create(path)?);
    write!(file, "P6\n{} {}\n255\n", image.width, image.height)?;
    for pixel in &image.pixels {
        file.write_all(&[0, 1, 2].map(|i| {
            let v = (pixel[i] + 1.0 - pixel[3]).clamp(0.0, 1.0);
            let v = if v <= 0.0031308 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
            (v * 255.0 + 0.5) as u8
        }))?;
    }
    file.flush()
}

fn stroke(engine: &mut Engine, document: &Document, points: Vec<[f32; 2]>, color: [f32; 4], scale: f32, hold: bool) -> Result<(), String> {
    engine.begin(document.stroke_plan(&engine.resources, scale, Some(color))?)?;
    let inputs: Vec<_> = points.into_iter().enumerate().map(|(i, position)| BrushInput {
        position,
        amount: 0.65 + 0.35 * (i as f32 * 0.08).sin().abs(),
    }).collect();
    for packet in inputs.chunks(20) {
        engine.feed_path(packet)?;
        assert!(matches!(engine.render(&document.image)?, Frame::Gpu(_)));
    }
    if hold { engine.tick(0.6)?; }
    assert!(engine.commit()?);
    assert_eq!(engine.gpu_stats().unwrap().readback_bytes, 0);
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = Path::new("/tmp/glaphica-brush-preview");
    fs::create_dir_all(root)?;
    let colors = [[0.03, 0.35, 0.62, 1.0], [0.95, 0.21, 0.08, 1.0], [0.12, 0.58, 0.32, 1.0]];
    let mut stats = Vec::new();
    for name in ["painting", "airbrush", "scatter", "flat", "eraser", "smudge"] {
        let source = fs::read_to_string(format!("glaphica/examples/{name}.lua"))?;
        let mut engine = Engine::default();
        let seeded = name == "eraser" || name == "smudge";
        let paint_source = source.replacen(&format!("mode = \"{}\"", if name == "eraser" { "erase" } else { "smudge" }), "mode = \"paint\"", 1);
        let mut document = Document::load(if seeded { &paint_source } else { &source }, name, &mut engine.resources)?;
        engine.enable_gpu()?;
        let target = engine.resources.get(document.target)?;
        let (width, height) = (target.width as f32, target.height as f32);
        if seeded {
            for (column, color) in colors.iter().enumerate() {
                let points = (0..=80).map(|step| [width * (0.25 + column as f32 * 0.25), height * (0.2 + 0.6 * step as f32 / 80.0)]).collect();
                stroke(&mut engine, &document, points, *color, 1.6, false)?;
            }
            document = Document::load(&source, name, &mut engine.resources)?;
            for row in 0..3 {
                let points = (0..=100).map(|step| {
                    let t = step as f32 / 100.0;
                    [width * (0.23 + 0.69 * t), height * (0.3 + row as f32 * 0.2 + 0.05 * (t * std::f32::consts::TAU).sin())]
                }).collect();
                stroke(&mut engine, &document, points, colors[row], 1.0, false)?;
            }
        } else {
            for (row, color) in colors.iter().enumerate() {
                let points = (0..=120).map(|step| {
                    let t = step as f32 / 120.0;
                    [width * (0.14 + 0.72 * t), height * (0.22 + row as f32 * 0.27 + 0.07 * (t * std::f32::consts::TAU * 1.25).sin())]
                }).collect();
                stroke(&mut engine, &document, points, *color, 1.0, name == "airbrush")?;
            }
        }
        let frame = engine.render(&document.image)?;
        assert!(matches!(frame, Frame::Gpu(_)));
        let before = engine.gpu_stats().unwrap();
        assert_eq!(before.readback_bytes, 0);
        let raster = engine.read_frame(&frame)?;
        export(&raster, &root.join(format!("{name}.ppm")))?;
        let after = engine.gpu_stats().unwrap();
        assert_eq!(after.readback_bytes, u64::from(raster.width) * u64::from(raster.height) * 16);
        stats.push(format!("{{\"brush\":\"{name}\",\"width\":{},\"height\":{},\"seeded\":{seeded},\"strokes\":{},\"interactive_readback_bytes\":{},\"export_readback_bytes\":{},\"dispatches\":{},\"dispatch_pixels\":{},\"submissions\":{},\"peak_allocated_bytes\":{}}}", raster.width, raster.height, if seeded { 6 } else { 3 }, before.readback_bytes, after.readback_bytes, after.dispatches, after.dispatch_pixels, after.submissions, after.peak_allocated_bytes));
        println!("{name}: {} x {}, interactive readback=0, final export={}", raster.width, raster.height, after.readback_bytes);
    }
    fs::write(root.join("stats.json"), format!("[\n{}\n]\n", stats.join(",\n")))?;
    Ok(())
}
