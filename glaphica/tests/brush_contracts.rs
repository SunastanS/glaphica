use glaphica_lua::Document;
use glaphica_render::gpu::GpuImage;
use glaphica_render::{
    storage::{Color, Raster},
    stroke::{BrushInput, Engine},
};
use std::sync::Arc;

const BLUE: Color = [0.0, 0.0, 1.0, 1.0];
const GREEN: Color = [0.0, 1.0, 0.0, 1.0];
const TRANSLUCENT_RED: Color = [0.25, 0.0, 0.0, 0.5];

fn setup(script: &str, width: u32, height: u32) -> (Engine, Document) {
    let mut engine = Engine::new().unwrap();
    engine.resources.resource("canvas", width, height).unwrap();
    let document = Document::load(script, "brush-contract.lua", &mut engine.resources).unwrap();
    (engine, document)
}

fn input(x: f32, y: f32) -> BrushInput {
    BrushInput {
        position: [x, y],
        amount: 1.0,
        ..BrushInput::default()
    }
}

fn verify(engine: &Engine, frames: Vec<(GpuImage, Raster)>) {
    {
        let stats = engine.gpu_stats();
        assert_eq!(
            stats.readback_bytes, 0,
            "feedback, masks, previews, commit and history must stay resident"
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
local canvas=resource("canvas")
local unit=solid(1,1,{1,1,1,1})
local rc=render_ctx{mode=add,opacity=1}
local function stroke(ctx)
    local data=ctx:resource{size={37,2},initial="clear"}
    local function view(offset)
        return mesh(data,quad(37,2,{{offset,0},{offset+37,0},{offset+37,2},{offset,2}}),18,2)
    end
    local weighted,mass=view(0),view(-19)
    ctx.set_target(data)
    ctx.spacing=4
    local previous
    ctx.set_tool(function(input)
        local position=input.pos
        if input.start then previous=position;return {} end
        local operations={}
        for row=0,1 do
            operations[#operations+1]=draw_stamp{pos={position[1],row+0.5},image=ctx.input,mask=unit,
                scale=0.5,canvas_sampling=true,sample_offset={previous[1]-position[1],0},amount=4*input.amount,render_ctx=rc}
            operations[#operations+1]=draw_stamp{pos={position[1]+19,row+0.5},image=unit,
                scale=0.5,amount=4*input.amount,render_ctx=rc}
        end
        previous=position
        return operations
    end)
    return mix(ctx.original,normalize(weighted,mass),pigment(mass,{1,1,1,1},ctx.color[1]))
end
return function(ctx) ctx.set_target(canvas);ctx.set_tool(stroke);return canvas end
"#;

fn smudge() {
    let (mut engine, document) = setup(SMUDGE, 18, 2);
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
        .publish(document.target.unwrap(), Arc::new(original.to_version()))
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
#[ignore = "requires Vulkan compute device; run --ignored"]
fn resident_smudge_transports_premultiplied_rgba_and_resets_at_path_breaks() {
    smudge();
}

const AFFINE_ERASER: &str = r#"
local canvas=resource("canvas")
local function stroke(ctx)
    local mass=ctx:resource{size=ctx.target_size,initial="clear"}
    ctx.set_target(mass)
    ctx.spacing=1;ctx.interval=0.1
    ctx.set_tool(function(input)
        return {draw_stamp{pos=input.pos,image=solid(22,13,{1,1,1,1}),mask=solid(9,9,{0.9,0.3,0.7,0.5}),
            scale=1,offset={1,1},transform={2.25,0.75,0,1.5},canvas_sampling=true,
            amount=8*input.amount,render_ctx=render_ctx{mode=add,opacity=1}}}
    end)
    return mix(ctx.original,solid(22,13,{0,0,0,0}),pigment(mass,{1,1,1,1},0.5))
end
return function(ctx) ctx.set_target(canvas);ctx.set_tool(stroke);return canvas end
"#;

fn affine_eraser() {
    let (mut engine, document) = setup(AFFINE_ERASER, 22, 13);
    let original_color = [0.125, 0.25, 0.375, 0.5];
    let original = Raster {
        width: 22,
        height: 13,
        pixels: vec![original_color; 22 * 13],
    };
    engine
        .resources
        .publish(document.target.unwrap(), Arc::new(original.to_version()))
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
#[ignore = "requires Vulkan compute device; run --ignored"]
fn resident_affine_masked_eraser_preserves_premultiplication_and_stroke_opacity() {
    affine_eraser();
}

const READ_ISOLATION: &str = r#"
local canvas=resource("canvas")
local function stroke(ctx)
    local data=ctx:resource{size={3,1},initial="clear"}
    local function view(offset)
        return mesh(data,quad(3,1,{{offset,0},{offset+3,0},{offset+3,1},{offset,1}}),1,1)
    end
    local colors,masks,output=view(0),view(-1),view(-2)
    ctx.set_target(data)
    ctx.spacing=1;ctx.interval=0.1
    ctx.set_tool(function(input)
        return {
            draw_stamp{pos={0.5,0.5},image=solid(1,1,{1,0,0,1}),scale=0.5,render_ctx=render_ctx{mode=add,opacity=0.25}},
            draw_stamp{pos={1.5,0.5},image=solid(1,1,{1,1,1,1}),scale=0.5,render_ctx=render_ctx{mode=add,opacity=0.5}},
            draw_stamp{pos={2.5,0.5},image=colors,mask=mix(solid(1,1,{0,0,0,0}),ctx.input,masks),
                scale=0.5,canvas_sampling=true,sample_offset={-2,0},render_ctx=render_ctx{mode=add,opacity=1}},
        }
    end)
    return series_render{{ctx.original,render_ctx{}},{output,render_ctx{}}}
end
return function(ctx) ctx.set_target(canvas);ctx.set_tool(stroke);return canvas end
"#;

fn source_and_mask_isolation() {
    let (mut engine, document) = setup(READ_ISOLATION, 1, 1);
    let original = Raster {
        width: 1,
        height: 1,
        pixels: vec![[0.0, 0.0, 0.5, 0.5]],
    };
    engine
        .resources
        .publish(document.target.unwrap(), Arc::new(original.to_version()))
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
#[ignore = "requires Vulkan compute device; run --ignored"]
fn resident_source_and_mask_reads_precede_writes_and_mask_only_target_feedback_is_live() {
    source_and_mask_isolation();
}
