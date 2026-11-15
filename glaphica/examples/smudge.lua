local tip = round_tip(128, 0.3)
local canvas = resource("images/brush-study.exr", 384, 384)
local normal_ctx = render_ctx {mode=normal, opacity=1}
local function on_dab(input)
    local state, previous = input.state, input.state.previous
    state.previous = input.pos
    if input.start or not previous then return {} end
    return {draw_stamp {
        pos=input.pos, image=state.source, mask=tip, scale=state.radius,
        canvas_sampling=true,
        sample_offset={previous[1]-input.pos[1],previous[2]-input.pos[2]},
        render_ctx=render_ctx {mode=add, opacity=input.amount*0.6},
    }, draw_stamp {
        pos={input.pos[1]+state.width,input.pos[2]}, image=tip, scale=state.radius,
        render_ctx=render_ctx {mode=add, opacity=input.amount*0.6},
    }}
end
local function render_stroke(ctx)
    local w,h = ctx.target_size[1],ctx.target_size[2]
    -- Keep color and weight in one target; a gap prevents cross-region stamp writes.
    local radius = 20 * ctx.radius_scale
    local offset = w + math.ceil(2*radius)
    local span = offset + w
    local carried = ctx:resource {size={span,h}, initial="clear"}
    local function view(offset)
        return mesh(carried,quad(span,h,{{offset,0},{offset+span,0},{offset+span,h},{offset,h}}),w,h)
    end
    local color, weight = view(0), view(-offset)
    ctx.set_target(carried)
    ctx.set_tool(on_dab)
    ctx.state.source = ctx.input
    ctx.state.width = offset
    ctx.state.radius = radius
    ctx.spacing = ctx.state.radius * 0.2
    return mix(ctx.original, normalize(color,weight), pigment(weight,{1,1,1,1},0.8))
end
local function render_doc(ctx)
    ctx.set_target(canvas)
    ctx.set_tool(render_stroke)
    return series_render {{solid(384,384,{0.94,0.94,0.94,1}),normal_ctx},{canvas,normal_ctx}}
end
return render_doc
