local tip = round_tip(128, 0.8)
local canvas = resource("images/brush-study.exr", 384, 384)
local normal_ctx = render_ctx { mode = normal, opacity = 1 }

local function on_dab(input)
    local state, pos = input.state, input.pos
    if input.start then state.previous, state.angle = nil, 0 end
    if state.previous then
        local dx, dy = pos[1]-state.previous[1], pos[2]-state.previous[2]
        if dx ~= 0 or dy ~= 0 then state.angle = math.atan(dy, dx) end
    end
    local c, s = math.cos(state.angle), math.sin(state.angle)
    state.previous = pos
    return { draw_stamp {
        pos=pos, image=tip, scale=state.radius, transform={c,-s*0.25,s,c*0.25},
        render_ctx=render_ctx {mode=add, opacity=input.amount*0.65},
    } }
end

local function render_stroke(ctx)
    local paint = ctx:resource { size = ctx.target_size, initial = "clear" }
    ctx.set_target(paint)
    ctx.set_tool(on_dab)
    ctx.state.radius = 18 * ctx.radius_scale
    ctx.spacing = 3 * ctx.radius_scale

    return series_render {
        { ctx.original, normal_ctx },
        { pigment(paint, ctx.color or {0.02,0.3,0.5,1}, 0.8), normal_ctx },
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
