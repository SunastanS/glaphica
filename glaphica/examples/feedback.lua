-- Both stamps read before either writes: the second samples the previous
-- dab's pigment. Its sampling offset creates a short echo.
local tip = round_tip(128, 0.85)
local ink = resource("images/feedback.exr", 384, 384)
return {
    image = over(solid(384, 384, {0.94, 0.94, 0.94, 1}), ink),
    edit = {resource = ink, path = {2}},
    on_stroke = function(ctx)
        local paint = ctx.temporary()
        local draw = ctx.stamp{target = paint, image = tip, radius = 12 * ctx.radius_scale}
        local echo = ctx.stamp{
            target = paint, image = paint, radius = 18 * ctx.radius_scale,
            sample_offset = {-12, 0}, canvas_sampling = true,
        }
        return {
            draft = over(ctx.original, pigment(paint, ctx.color or {0.02, 0.4, 0.3, 1}, 0.8)),
            program = {
                spacing = 3,
                on_dab = function(input)
                    draw{amount = input.amount * 0.15}
                    echo{amount = input.amount * 0.3}
                end,
            },
        }
    end,
}
