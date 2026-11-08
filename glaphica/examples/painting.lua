-- Coordinates and brush spacing are in resource pixels. Colors are linear RGBA.
local tip = round_tip(128, 1)
local ink = resource("images/ink.exr", 256, 320)
local paper = over(solid(256, 320, {0.96, 0.94, 0.88, 1}), ink)
local left = quad(256, 320, {{32, 32}, {288, 32}, {288, 352}, {32, 352}})
local warped = quad(256, 320, {{348, 62}, {582, 26}, {602, 334}, {324, 366}})
local image = over(
    solid(640, 400, {0.055, 0.065, 0.085, 1}),
    over(mesh(paper, left, 640, 400), mesh(paper, warped, 640, 400))
)

return {
    image = image,
    -- Child 1 = bottom/input; child 2 = top. Select the left occurrence of ink.
    edit = {resource = ink, path = {2, 1, 1, 2}},
    on_stroke = function(ctx)
        local paint = ctx.temporary()
        local radius = 9 * ctx.radius_scale
        local draw = ctx.stamp{target = paint, image = tip, radius = radius}
        return {
            draft = over(ctx.original, pigment(paint, ctx.color or {0.02, 0.12, 0.8, 1}, 0.7)),
            program = {
                spacing = radius * 0.3,
                on_dab = function(input)
                    draw{amount = input.amount}
                end,
            },
        }
    end,
}
