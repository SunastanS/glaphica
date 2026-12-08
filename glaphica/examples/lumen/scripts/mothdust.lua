local grain = round_tip(32, 0.84)
local add_grain = render_ctx { mode = add }
local over = render_ctx { mode = normal }

local function scatter(input)
    local s, p = input.state, input.pressure or 1
    local r = s.radius * math.sqrt(p)
    local angle = s.angle
    s.angle = (angle + 2.39996) % (2 * math.pi)
    local function speck(scale, dx, dy, transform)
        return draw_stamp {
            image = grain, pos = input.pos, scale = r * scale,
            offset = {r * dx, r * dy}, transform = transform,
            amount = input.amount * p, render_ctx = add_grain,
        }
    end
    local c, t = math.cos(angle), math.sin(angle)
    return {
        speck(0.88, 0, 0, {0.24, 0, 0, 1}),
        speck(0.67, 0, 0, {1, 0, 0, 0.27}),
        speck(0.22, 1.1 * c, 1.1 * t),
        speck(0.13, -1.6 * t, 1.6 * c),
    }
end

return function(ctx)
    local dust = ctx:resource {size = ctx.target_size, initial = 'clear'}
    ctx.set_target(dust)
    ctx.set_tool(scatter)
    ctx.state.radius = 4.5 * ctx.radius_scale
    ctx.state.angle = 0
    ctx.spacing = math.max(1, 3.1 * ctx.state.radius)
    return series_render {
        {ctx.original, over},
        {pigment(dust, ctx.color or {1, 0.77, 0.42, 1}, 1), over},
    }
end
