local config = {radius = 18, aspect = 0.25, angle = 0, spacing = 3, amount = 0.65, opacity = 0.8}
local tip = round_tip(128, 0.8)
local canvas = resource("images/brush-study.exr", 384, 384)

local function brush(ctx, settings)
    local paint = ctx.temporary()
    local draw = ctx.stamp{target = paint, image = tip, radius = settings.radius * ctx.radius_scale}
    local previous, angle
    return {
        draft = over(ctx.original, pigment(paint, ctx.color or {0.02, 0.3, 0.5, 1}, settings.opacity)),
        program = {
            spacing = settings.spacing * ctx.radius_scale,
            on_dab = function(input)
                local position = input.position
                if input.start then
                    previous = nil
                    angle = settings.angle
                end
                if previous then
                    local dx, dy = position[1] - previous[1], position[2] - previous[2]
                    if dx ~= 0 or dy ~= 0 then angle = math.atan(dy, dx) end
                end
                local c, s = math.cos(angle), math.sin(angle)
                draw{
                    amount = input.amount * settings.amount,
                    transform = {c, -s * settings.aspect, s, c * settings.aspect},
                }
                previous = position
            end,
        },
    }
end

return {
    image = over(solid(384, 384, {0.94, 0.94, 0.94, 1}), canvas),
    edit = {resource = canvas, path = {2}},
    on_stroke = function(ctx) return brush(ctx, config) end,
}
