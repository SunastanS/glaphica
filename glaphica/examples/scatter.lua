local config = {radius = 3, spread = 14, count = 4, spacing = 8, amount = 0.6, opacity = 0.7}
local tip = round_tip(128, 0.8)
local canvas = resource("images/brush-study.exr", 384, 384)

local function brush(ctx, settings)
    local paint = ctx.temporary()
    local scale = ctx.radius_scale
    local draw = ctx.stamp{target = paint, image = tip, radius = settings.radius * scale}
    local seed = 17
    local function random()
        seed = (seed * 48271) % 2147483647
        return seed / 2147483647
    end
    return {
        draft = over(ctx.original, pigment(paint, ctx.color or {0.35, 0.08, 0.6, 1}, settings.opacity)),
        program = {
            spacing = settings.spacing * scale,
            on_dab = function(input)
                for _ = 1, settings.count do
                    local angle = random() * 2 * math.pi
                    local distance = math.sqrt(random()) * settings.spread * scale
                    draw{
                        amount = input.amount * settings.amount,
                        offset = {math.cos(angle) * distance, math.sin(angle) * distance},
                    }
                end
            end,
        },
    }
end

return {
    image = over(solid(384, 384, {0.94, 0.94, 0.94, 1}), canvas),
    edit = {resource = canvas, path = {2}},
    on_stroke = function(ctx) return brush(ctx, config) end,
}
