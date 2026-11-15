local tip = round_tip(128, 0.65)
local canvas = resource("images/logic.exr", 384, 384)
local normal_ctx = render_ctx { mode = normal, opacity = 1 }

local function on_dab(input)
    if input.amount < 0.25 then return {} end
    local state, operations = input.state, {}
    state.count = state.count + 1
    for side=-1,1,2 do
        operations[#operations+1] = draw_stamp {
            pos={input.pos[1],input.pos[2]+side*state.radius}, image=tip,
            scale=state.radius*(state.count%2 == 0 and 1 or 0.65),
            render_ctx=render_ctx {mode=add, opacity=input.amount*input.amount*0.5},
        }
    end
    return operations
end

local function render_stroke(ctx)
    local paint = ctx:resource { size = ctx.target_size, initial = "clear" }
    ctx.set_target(paint)
    ctx.set_tool(on_dab)
    ctx.state.radius = 8 * ctx.radius_scale
    ctx.spacing = ctx.state.radius * 0.75
    ctx.state.count = 0
    return series_render {
        { ctx.original, normal_ctx },
        { pigment(paint, ctx.color or {0.4,0.1,0.7,1}, 0.7), normal_ctx },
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
