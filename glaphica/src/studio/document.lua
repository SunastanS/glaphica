local brushes = require('brushes')

return function(ctx)
    brushes.register(ctx)
    ctx.set_tool(GUI_SELECT)
    ctx.set_target(GUI_SELECT)
    return model_image()
end
