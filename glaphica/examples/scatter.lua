local tip = round_tip(128, 0.8)
local canvas = resource("images/brush-study.exr", 384, 384)
local normal_ctx = render_ctx { mode = normal, opacity = 1 }

local function random(state)
    state.seed = (state.seed * 48271) % 2147483647
    return state.seed / 2147483647
end
local function on_dab(input)
    local state, operations = input.state, {}
    for i=1,4 do
        local angle = random(state) * 2 * math.pi
        local distance = math.sqrt(random(state)) * state.spread
        operations[i] = draw_stamp {
            pos=input.pos, image=tip, scale=state.radius,
            offset={math.cos(angle)*distance, math.sin(angle)*distance},
            render_ctx=render_ctx {mode=add, opacity=input.amount*0.6},
        }
    end
    return operations
end

local function render_stroke(ctx)
    local paint = ctx:resource { size = ctx.target_size, initial = "clear" }
    ctx.set_target(paint)
    ctx.set_tool(on_dab)
    ctx.state.radius = 3 * ctx.radius_scale
    ctx.spacing = 8 * ctx.radius_scale
    ctx.state.seed = 17
    ctx.state.spread = 14 * ctx.radius_scale
    return series_render {
        { ctx.original, normal_ctx },
        { pigment(paint, ctx.color or {0.35,0.08,0.6,1}, 0.7), normal_ctx },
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
