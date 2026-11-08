local tip = round_tip(128, 0)
local ink = resource("images/airbrush.exr", 384, 384)
return {
    image = over(solid(384, 384, {0.94, 0.94, 0.94, 1}), ink),
    edit = {resource = ink, path = {2}},
    on_stroke = function(ctx)
        local paint = ctx.temporary()
        local draw = ctx.stamp{target = paint, image = tip, radius = 24 * ctx.radius_scale}
        return {
            draft = over(ctx.original, pigment(paint, ctx.color or {0.8, 0.04, 0.1, 1}, 0.8)),
            program = {
                spacing = 5,
                interval = 0.04,
                on_dab = function(input)
                    draw{amount = input.amount * 0.08}
                end,
            },
        }
    end,
}
