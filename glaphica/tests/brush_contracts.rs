use std::sync::Arc;

use glaphica::{
    script::Document,
    storage::{Color, Raster},
    stroke::{BrushInput, Engine, Frame},
};

const BLUE: Color = [0.0, 0.0, 1.0, 1.0];
const GREEN: Color = [0.0, 1.0, 0.0, 1.0];
const TRANSLUCENT_RED: Color = [0.25, 0.0, 0.0, 0.5];

fn setup(script: &str, gpu: bool) -> (Engine, Document) {
    let mut engine = Engine::default();
    if gpu {
        engine.enable_gpu().unwrap();
    }
    let document = Document::load(script, "brush-contract.lua", &mut engine.resources).unwrap();
    (engine, document)
}

fn input(x: f32, y: f32) -> BrushInput {
    BrushInput {
        position: [x, y],
        amount: 1.0,
    }
}

fn verify(engine: &Engine, frames: Vec<(Frame, Raster)>) {
    if let Some(stats) = engine.gpu_stats() {
        assert_eq!(
            stats.readback_bytes, 0,
            "feedback, masks, previews, commit and history must stay resident"
        );
        assert!(
            frames
                .iter()
                .all(|(frame, _)| matches!(frame, Frame::Gpu(_)))
        );
    }
    for (frame, expected) in frames {
        let actual = engine.read_frame(&frame).unwrap();
        assert_eq!(
            (actual.width, actual.height),
            (expected.width, expected.height)
        );
        for (index, (actual, expected)) in actual.pixels.iter().zip(expected.pixels).enumerate() {
            for channel in 0..4 {
                assert!(
                    actual[channel].is_finite()
                        && (actual[channel] - expected[channel]).abs() < 0.0001,
                    "pixel {index}: expected {expected:?}, got {actual:?}"
                );
            }
        }
    }
}

const SMUDGE: &str = r#"
local canvas = resource("canvas",18,2)
local unit = solid(1,1,{1,1,1,1})
return {image=canvas,edit={resource=canvas},on_stroke=function(ctx)
  local weighted, mass = ctx.temporary(), ctx.temporary()
  local accumulate = ctx.stamp{
    target=weighted,image=ctx.target,mask=unit,radius=0.5,canvas_sampling=true,
  }
  local weigh = ctx.stamp{target=mass,image=unit,radius=0.5}
  local previous
  return {
    draft=mix(ctx.original,normalize(weighted,mass),pigment(mass,{1,1,1,1},ctx.color[1])),
    program={spacing=4,on_dab=function(sample)
      if sample.start then previous=sample.position; return end
      local offset={previous[1]-sample.position[1],0}
      for row=0,1 do
        local position={sample.position[1],row+0.5}
        accumulate{position=position,sample_offset=offset,amount=4*sample.amount}
        weigh{position=position,amount=4*sample.amount}
      end
      previous=sample.position
    end},
  }
end}
"#;

fn smudge(gpu: bool) {
    let (mut engine, document) = setup(SMUDGE, gpu);
    let mut original = Raster::new(18, 2).unwrap();
    original.set(0, 0, TRANSLUCENT_RED);
    for row in 0..2 {
        for x in [4, 8, 16] {
            original.set(x, row, BLUE);
        }
        original.set(12, row, GREEN);
    }
    engine
        .resources
        .publish(document.target, Arc::new(original.to_version()))
        .unwrap();
    let mut frames = Vec::new();
    for opacity in [1.0, 0.5] {
        engine
            .begin(
                document
                    .stroke_plan(&engine.resources, 1.0, Some([opacity, 0.0, 0.0, 1.0]))
                    .unwrap(),
            )
            .unwrap();
        engine
            .feed_path(&[input(0.5, 0.5), input(8.5, 0.5)])
            .unwrap();
        let mut expected = original.clone();
        if opacity == 1.0 {
            for x in [4, 8] {
                expected.set(x, 0, TRANSLUCENT_RED);
                expected.set(x, 1, [0.0; 4]);
            }
        } else {
            expected.set(4, 0, [0.125, 0.0, 0.5, 0.75]);
            expected.set(8, 0, [0.0625, 0.0, 0.75, 0.875]);
            expected.set(4, 1, [0.0, 0.0, 0.5, 0.5]);
            expected.set(8, 1, [0.0, 0.0, 0.75, 0.75]);
        }
        frames.push((engine.render(&document.image).unwrap(), expected.clone()));
        engine.break_path();
        engine
            .feed_path(&[input(12.5, 0.5), input(16.5, 0.5)])
            .unwrap();
        for row in 0..2 {
            expected.set(16, row, [0.0, opacity, 1.0 - opacity, 1.0]);
        }
        frames.push((engine.render(&document.image).unwrap(), expected.clone()));
        assert!(engine.commit().unwrap());
        frames.push((engine.render(&document.image).unwrap(), expected.clone()));
        assert!(engine.undo().unwrap());
        frames.push((engine.render(&document.image).unwrap(), original.clone()));
        assert!(engine.redo().unwrap());
        frames.push((engine.render(&document.image).unwrap(), expected));
        assert!(engine.undo().unwrap());
    }
    verify(&engine, frames);
}

#[test]
fn smudge_transports_premultiplied_rgba_and_resets_at_path_breaks() {
    smudge(false);
}

#[test]
#[ignore = "requires Vulkan compute device; run --ignored"]
fn resident_smudge_transports_premultiplied_rgba_and_resets_at_path_breaks() {
    smudge(true);
}

const AFFINE_ERASER: &str = r#"
local canvas = resource("canvas",22,13)
return {image=canvas,edit={resource=canvas},on_stroke=function(ctx)
  local mass=ctx.temporary()
  local draw=ctx.stamp{
    target=mass,image=solid(22,13,{1,1,1,1}),mask=solid(9,9,{0.9,0.3,0.7,0.5}),
    radius=4,transform={1,0,0,1},canvas_sampling=true,
  }
  return {
    draft=mix(ctx.original,solid(22,13,{0,0,0,0}),pigment(mass,{1,1,1,1},0.5)),
    program={spacing=1,interval=0.1,on_dab=function(sample)
      draw{amount=8*sample.amount,radius=1,offset={1,1},transform={2.25,0.75,0,1.5}}
    end},
  }
end}
"#;

fn affine_eraser(gpu: bool) {
    let (mut engine, document) = setup(AFFINE_ERASER, gpu);
    let original_color = [0.125, 0.25, 0.375, 0.5];
    let original = Raster {
        width: 22,
        height: 13,
        pixels: vec![original_color; 22 * 13],
    };
    engine
        .resources
        .publish(document.target, Arc::new(original.to_version()))
        .unwrap();
    engine
        .begin(document.stroke_plan(&engine.resources, 1.0, None).unwrap())
        .unwrap();
    engine.feed_path(&[input(11.5, 5.5)]).unwrap();
    let mut expected = original.clone();
    // This sheared 4.5 by 3 footprint covers four, five, four pixel centers.
    for (y, xs) in [(5, 10..14), (6, 10..15), (7, 11..15)] {
        for x in xs {
            expected.set(x, y, [0.0625, 0.125, 0.1875, 0.25]);
        }
    }
    let mut frames = vec![(engine.render(&document.image).unwrap(), expected.clone())];
    engine.tick(0.1).unwrap();
    frames.push((engine.render(&document.image).unwrap(), expected.clone()));
    assert!(engine.commit().unwrap());
    frames.push((engine.render(&document.image).unwrap(), expected));
    assert!(engine.undo().unwrap());
    frames.push((engine.render(&document.image).unwrap(), original));
    verify(&engine, frames);
}

#[test]
fn affine_masked_eraser_preserves_premultiplication_and_stroke_opacity() {
    affine_eraser(false);
}

#[test]
#[ignore = "requires Vulkan compute device; run --ignored"]
fn resident_affine_masked_eraser_preserves_premultiplication_and_stroke_opacity() {
    affine_eraser(true);
}

const READ_ISOLATION: &str = r#"
local canvas=resource("canvas",1,1)
return {image=canvas,edit={resource=canvas},on_stroke=function(ctx)
  local colors, masks, output=ctx.temporary(),ctx.temporary(),ctx.temporary()
  local add_color=ctx.stamp{target=colors,image=solid(1,1,{1,0,0,1}),radius=0.5}
  local add_mask=ctx.stamp{target=masks,image=solid(1,1,{1,1,1,1}),radius=0.5}
  local take=ctx.stamp{
    target=output,image=colors,mask=mix(solid(1,1,{0,0,0,0}),ctx.target,masks),
    radius=0.5,canvas_sampling=true,
  }
  return {draft=over(ctx.original,output),program={spacing=1,interval=0.1,on_dab=function(sample)
    add_color{amount=0.25}
    add_mask{amount=0.5}
    take{amount=1}
  end}}
end}
"#;

fn source_and_mask_isolation(gpu: bool) {
    let (mut engine, document) = setup(READ_ISOLATION, gpu);
    let original = Raster {
        width: 1,
        height: 1,
        pixels: vec![[0.0, 0.0, 0.5, 0.5]],
    };
    engine
        .resources
        .publish(document.target, Arc::new(original.to_version()))
        .unwrap();
    engine
        .begin(document.stroke_plan(&engine.resources, 1.0, None).unwrap())
        .unwrap();
    engine.feed_path(&[input(0.5, 0.5)]).unwrap();
    let mut frames = vec![(engine.render(&document.image).unwrap(), original)];
    for (time, expected) in [
        (0.1, [0.0625, 0.0, 0.46875, 0.53125]),
        (0.2, [0.328125, 0.0, 0.3359375, 0.6640625]),
    ] {
        engine.tick(time).unwrap();
        frames.push((
            engine.render(&document.image).unwrap(),
            Raster {
                width: 1,
                height: 1,
                pixels: vec![expected],
            },
        ));
    }
    engine.cancel();
    verify(&engine, frames);
}

#[test]
fn source_and_mask_reads_precede_writes_and_mask_only_target_feedback_is_live() {
    source_and_mask_isolation(false);
}

#[test]
#[ignore = "requires Vulkan compute device; run --ignored"]
fn resident_source_and_mask_reads_precede_writes_and_mask_only_target_feedback_is_live() {
    source_and_mask_isolation(true);
}
