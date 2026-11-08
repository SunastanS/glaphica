-- Set mode to "paint" and draw colored marks first. Set it back to "smudge"
-- and save the file, then drag from a colored mark into the blank canvas.
local config = {mode = "smudge", radius = 20, hardness = 0.3, amount = 0.6, opacity = 0.8}
local tip = round_tip(128, config.hardness)
local canvas = resource("images/brush-study.exr", 384, 384)

local function brush(ctx, settings)
    local weight = ctx.temporary()
    local radius = settings.radius * ctx.radius_scale
    local deposit = ctx.stamp{target = weight, image = tip, radius = radius}
    if settings.mode == "paint" then
        return {
            draft = over(ctx.original, pigment(weight, ctx.color or {0.06, 0.25, 0.7, 1}, 1)),
            program = {
                spacing = radius * 0.2,
                on_dab = function(input)
                    deposit{amount = input.amount * settings.amount}
                end,
            },
        }
    end

    local color = ctx.temporary()
    local carry = ctx.stamp{
        target = color, image = ctx.target, mask = tip,
        radius = radius, canvas_sampling = true,
    }
    local previous
    return {
        draft = mix(ctx.original, normalize(color, weight), pigment(weight, {1, 1, 1, 1}, settings.opacity)),
        program = {
            spacing = radius * 0.2,
            on_dab = function(input)
                local position = input.position
                if input.start then previous = nil end
                if previous then
                    local amount = input.amount * settings.amount
                    carry{
                        amount = amount,
                        sample_offset = {previous[1] - position[1], previous[2] - position[2]},
                    }
                    deposit{amount = amount}
                end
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
