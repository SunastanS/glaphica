local over = render_ctx { mode = normal }
local deposit = render_ctx { mode = add }

local function on_dab(input)
    local s, p = input.state, input.pressure or 1
    return { draw_stamp {
        pos = input.pos, image = s.tip, scale = s.radius * math.sqrt(p),
        amount = input.amount * s.flow * p, render_ctx = deposit,
    } }
end

local function paint(spec)
    local tip = round_tip(64, spec.hardness or 1)
    return function(ctx)
        local coverage = ctx:resource { size = ctx.target_size, initial = 'clear' }
        ctx.state.tip = tip
        ctx.state.radius = (spec.radius or 7) * ctx.radius_scale
        ctx.state.flow = spec.flow or 1
        ctx.spacing = math.max(0.5, ctx.state.radius * 0.24)
        ctx.interval = spec.interval
        ctx.set_target(coverage)
        ctx.set_tool(on_dab)
        if spec.erase then
            local clear = solid(ctx.target_size[1], ctx.target_size[2], {0, 0, 0, 0})
            return mix(ctx.original, clear, pigment(coverage, {1, 1, 1, 1}, 1))
        end
        return series_render {
            {ctx.original, over},
            {pigment(coverage, ctx.color or {0.025, 0.035, 0.065, 1}, 1), over},
        }
    end
end

local tools = {
    Ink = paint { radius = 7, hardness = 1, flow = 1 },
    Eraser = paint { radius = 14, hardness = 0.85, flow = 1.5, erase = true },
    Soft = paint { radius = 18, hardness = 0, flow = 0.18, interval = 0.045 },
}

return {
    paint = paint,
    register = function(ctx)
        for name, stroke in pairs(tools) do ctx.tools[name] = stroke end
    end,
}
