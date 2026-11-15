local tip = round_tip(128, 1)
local canvas = resource("images/ink.exr", 256, 320)
local normal_ctx = render_ctx { mode = normal, opacity = 1 }

local function on_dab(input)
    return { draw_stamp {
        pos = input.pos, image = tip, scale = input.state.radius,
        render_ctx = render_ctx { mode = add, opacity = input.amount * 1 },
    } }
end

local function render_stroke(ctx)
    local paint = ctx:resource { size = ctx.target_size, initial = "clear" }
    ctx.set_target(paint)
    ctx.set_tool(on_dab)
    ctx.state.radius = 9 * ctx.radius_scale
    ctx.spacing = ctx.state.radius * 0.3

    return series_render {
        { ctx.original, normal_ctx },
        { pigment(paint, ctx.color or {0.02,0.12,0.8,1}, 0.7), normal_ctx },
    }
end

local function render_doc(ctx)
    ctx.set_target(canvas)
    ctx.set_tool(render_stroke)
    local paper = series_render {
        {solid(256,320,{0.96,0.94,0.88,1}),normal_ctx}, {canvas,normal_ctx},
    }
    local left = quad(256,320,{{32,32},{288,32},{288,352},{32,352}})
    local warped = quad(256,320,{{348,62},{582,26},{602,334},{324,366}})
    return series_render {
        {solid(640,400,{0.055,0.065,0.085,1}),normal_ctx},
        {mesh(paper,left,640,400),normal_ctx},
        {mesh(paper,warped,640,400),normal_ctx},
    }
end
return render_doc
