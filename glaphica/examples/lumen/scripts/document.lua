local brushes = require('brushes')
local mothdust = require('mothdust')

return function(ctx)
    brushes.register(ctx)
    ctx.tools['Moth dust'] = mothdust
    ctx.set_target(GUI_SELECT)
    ctx.set_tool(GUI_SELECT)
    return model_image()
end
