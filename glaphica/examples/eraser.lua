local tip = round_tip(128, 0.4)
local canvas = resource("images/brush-study.exr", 384, 384)
local normal_ctx = render_ctx {mode=normal, opacity=1}
local function on_dab(input)
    return {draw_stamp {
        pos=input.pos, image=tip, scale=input.state.radius,
        render_ctx=render_ctx {mode=add, opacity=input.amount*0.7},
    }}
end
local function render_stroke(ctx)
    local coverage = ctx:resource {size=ctx.target_size, initial="clear"}
    ctx.set_target(coverage)
    ctx.set_tool(on_dab)
    ctx.state.radius = 18 * ctx.radius_scale
    ctx.spacing = ctx.state.radius * 0.2
    return mix(ctx.original, solid(ctx.target_size[1],ctx.target_size[2],{0,0,0,0}),
        pigment(coverage,{1,1,1,1},0.8))
end
local function render_doc(ctx)
    ctx.set_target(canvas)
    ctx.set_tool(render_stroke)
    return series_render {{solid(384,384,{0.94,0.94,0.94,1}),normal_ctx},{canvas,normal_ctx}}
end
return render_doc
