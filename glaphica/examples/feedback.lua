local tip = round_tip(128, 0.85)
local canvas = resource("images/feedback.exr", 384, 384)
local normal_ctx = render_ctx { mode = normal, opacity = 1 }

local function on_dab(input)
    return {
        draw_stamp { pos=input.pos, image=tip, scale=input.state.radius,
            render_ctx=render_ctx {mode=add, opacity=input.amount*0.15} },
        draw_stamp { pos=input.pos, image=input.state.paint, scale=input.state.radius*1.5,
            canvas_sampling=true, sample_offset={-12,0},
            render_ctx=render_ctx {mode=add, opacity=input.amount*0.3} },
    }
end

local function render_stroke(ctx)
    local paint = ctx:resource { size = ctx.target_size, initial = "clear" }
    ctx.set_target(paint)
    ctx.set_tool(on_dab)
    ctx.state.radius = 12 * ctx.radius_scale
    ctx.spacing = 3
    ctx.state.paint = paint
    return series_render {
        { ctx.original, normal_ctx },
        { pigment(paint, ctx.color or {0.02,0.4,0.3,1}, 0.8), normal_ctx },
    }
end

local function render_doc(ctx)
    ctx.set_target(canvas)
    ctx.set_tool(render_stroke)
    return series_render {
        { solid(384, 384, {0.94, 0.94, 0.94, 1}), normal_ctx },
        { canvas, normal_ctx },
    }
end
return render_doc
