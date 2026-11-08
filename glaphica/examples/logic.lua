local tip = round_tip(128, 0.65)
local ink = resource("images/logic.exr", 384, 384)
return {
    image = over(solid(384, 384, {0.94, 0.94, 0.94, 1}), ink),
    edit = {resource = ink, path = {2}},
    on_stroke = function(ctx)
        local paint = ctx.temporary()
        local radius = 8 * ctx.radius_scale
        local draw = ctx.stamp{target = paint, image = tip, radius = radius}
        local count = 0
        return {
            draft = over(ctx.original, pigment(paint, ctx.color or {0.4, 0.1, 0.7, 1}, 0.7)),
            program = {
                spacing = radius * 0.75,
                on_dab = function(input)
                    if input.amount < 0.25 then return end
                    count = count + 1
                    for side = -1, 1, 2 do
                        draw{
                            amount = input.amount * input.amount * 0.5,
                            position = {input.position[1], input.position[2] + side * radius},
                            radius = radius * (count % 2 == 0 and 1 or 0.65),
                        }
                    end
                end,
            },
        }
    end,
}
