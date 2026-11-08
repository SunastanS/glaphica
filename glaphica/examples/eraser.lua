-- Set mode to "paint" and draw colored marks first. Set it back to "erase"
-- and save the file: the same named resource keeps those pixels across reloads.
local config = {mode = "erase", radius = 18, hardness = 0.4, amount = 0.7, opacity = 0.8}
local tip = round_tip(128, config.hardness)
local canvas = resource("images/brush-study.exr", 384, 384)

local function brush(ctx, settings)
    local paint = ctx.temporary()
    local radius = settings.radius * ctx.radius_scale
    local draw = ctx.stamp{target = paint, image = tip, radius = radius}
    local draft
    if settings.mode == "paint" then
        draft = over(ctx.original, pigment(paint, ctx.color or {0.7, 0.08, 0.15, 1}, 1))
    else
        local coverage = pigment(paint, {1, 1, 1, 1}, settings.opacity)
        draft = mix(ctx.original, solid(384, 384, {0, 0, 0, 0}), coverage)
    end
    return {
        draft = draft,
        program = {
            spacing = radius * 0.2,
            on_dab = function(input)
                draw{amount = input.amount * settings.amount}
            end,
        },
    }
end

return {
    image = over(solid(384, 384, {0.94, 0.94, 0.94, 1}), canvas),
    edit = {resource = canvas, path = {2}},
    on_stroke = function(ctx) return brush(ctx, config) end,
}
