local poses = require("poses")
local last_key, filter = "Open", ""
local mixing, advanced, pose_path, form = false, nil, nil, nil

local function linear(x)
    x = x / 255
    return x <= 0.04045 and x / 12.92 or ((x + 0.055) / 1.055)^2.4
end
local function srgb(x)
    return 255 * (x <= 0.0031308 and x * 12.92 or 1.055 * x^(1 / 2.4) - 0.055)
end
local swatches = {}
for _, c in ipairs({{40, 38, 57}, {246, 230, 200}, {224, 143, 122}, {231, 188, 104}, {108, 196, 175}, {132, 142, 215}}) do
    swatches[#swatches+1] = {linear(c[1]), linear(c[2]), linear(c[3]), 1}
end

local function choices(ui, labels, selected)
    local clicked, i = nil, 1
    for remaining = math.ceil(#labels / 3), 1, -1 do
        local n = math.ceil((#labels - i + 1) / remaining)
        clicked = ui:row({table.unpack(labels, i, i + n - 1)}, selected) or clicked
        i = i + n
    end
    return clicked
end

local function paint(ui, v, send)
    local p = v.part
    ui:muted(v.target and ("Painting on  ·  " .. v.target) or (not p.visible and "Hidden layer  ·  " .. p.name or "No paint target bound"))
    if v.can_select_tool then
        local tool = choices(ui, v.tools, v.brush)
        if tool and tool ~= v.brush then send("brush", tool) end
    else ui:muted("Brush bound by document script") end
    local r = ui:slider("Size", v.radius, 0.125, 8, {suffix = "×", logarithmic = true})
    if r then send("radius", r) end
    local c, toggle = ui:palette(mixing and "Close mixer" or "Mix color…", v.color, swatches)
    if c then send("color", c) end
    if toggle then mixing = not mixing end
    if mixing then
        local out, changed = {table.unpack(v.color)}, false
        for i, label in ipairs({"Red", "Green", "Blue", "Opacity"}) do
            local alpha = i == 4
            local x = ui:slider(label, alpha and out[i]*100 or srgb(out[i]), 0, alpha and 100 or 255,
                {decimals = 0, suffix = alpha and "%" or ""})
            if x then out[i], changed = alpha and x / 100 or linear(x), true end
        end
        if changed then send("color", out) end
    end
end

local function mesh(ui, v, send)
    local closed = v.mode == "Closed"
    ui:muted((v.mode == "Tool" and v.tool or "Key shape") .. "  ·  " .. v.part.name)
    local key = ui:row({"Open", "Closed"}, v.mode)
    if key and key ~= v.mode then last_key = key; send("mode", key) end
    if v.mode == "Tool" then
        ui:muted((poses.hints or {})[v.tool] or "Drag on the artboard to use this tool.")
        if v.vertex then
            local p = v:vertex_at(v.vertex)
            ui:muted(("Vertex %d   ·   Open Z %.1f   /   Closed Z %.1f"):format(v.vertex, p.open[3], p.closed[3]))
        end
        ui:muted("Esc cancels. Pick a key to leave this tool.")
        return
    end
    local follows = ui:row({"Follows head", "Fixed layer"}, v.part.turn and "Follows head" or "Fixed layer")
    if follows and (follows == "Follows head") ~= v.part.turn then send("turn", follows == "Follows head") end
    if v.vertex then
        local points = v:vertex_at(v.vertex)
        local p = closed and points.closed or points.open
        ui:muted(("Vertex %d / %d   ·   X %.1f   Y %.1f"):format(v.vertex, v.part.vertices, p[1], p[2]))
        local zmax = math.max(v.size[1], v.size[2], math.abs(p[3]))
        local z = ui:slider("Depth Z", p[3], -zmax, zmax, {suffix = " px", decimals = 1})
        if z then send({op = "vertex", index = v.vertex, closed = closed, point = {p[1], p[2], z}}) end
        if poses.match_depth and ui:button("Match depth on the other key") then send(poses.match_depth(v)) end
    else
        ui:muted("Drag a handle for X / Y. Select it to edit Z.")
    end
    local setup = ui:row({"Subdivide", "Edit pivot", "Shape tools"}, advanced)
    if setup == "Subdivide" then send("subdivide")
    elseif setup then
        if advanced == setup then advanced = nil else advanced = setup end
    end
    if advanced == "Shape tools" then
        local tool = choices(ui, poses.tools or {})
        if tool then send("tool", tool) end
        if poses.lid_from_open then
            ui:muted("Lid assist replaces the closed key. Undoable.")
            if ui:button("Build closed lid from open") then
                send(poses.lid_from_open(v))
                if not closed then send("mode", "Closed") end
            end
        end
    elseif advanced == "Edit pivot" then
        ui:muted("Pivot for all layers that follow the head")
        local p, changed = {table.unpack(v.pivot)}, false
        for i, label in ipairs({"Pivot X", "Pivot Y", "Pivot Z"}) do
            local side = v.size[i] or math.max(v.size[1], v.size[2])
            local x = ui:slider(label, p[i], math.min(i == 3 and -side or 0, p[i]), math.max(side, p[i]),
                {suffix = " px", decimals = 1})
            if x then p[i], changed = x, true end
        end
        if changed then send("pivot", p) end
    end
end

local function preview(ui, v, send)
    local player = ui:row({v.playing and "Pause" or "Play", "Reset pose", "Export pose"}, pose_path and "Export pose" or nil)
    if player == "Play" or player == "Pause" then send("play") end
    if player == "Reset pose" then send({op = "pose", blink = 0, yaw = 0, pitch = 0}) end
    if player == "Export pose" then
        if pose_path then pose_path = nil else pose_path = "exports/pose.png" end
    end
    if pose_path then
        ui:muted("Rendered PNG  ·  workspace-relative path")
        pose_path = ui:text_edit(pose_path, {id = "pose.path", hint = "exports/pose.png"})
        local a = ui:row({"Write pose PNG", "Cancel"}, nil, {disabled = {["Write pose PNG"] = not pose_path:match("%S")}})
        if a == "Write pose PNG" then send("export_pose", pose_path) end
        if a == "Cancel" then pose_path = nil end
    end
    local p = v.pose
    local blink = ui:slider("Blink", p.blink * 100, 0, 100, {suffix = "%", decimals = 0})
    local yaw = ui:slider("Yaw", p.yaw, -45, 45, {suffix = "°", decimals = 1})
    local pitch = ui:slider("Pitch", p.pitch, -30, 30, {suffix = "°", decimals = 1})
    if blink or yaw or pitch then
        send({op = "pose", blink = blink and blink / 100 or p.blink, yaw = yaw or p.yaw, pitch = pitch or p.pitch})
    end
    local names = {}
    for i, preset in ipairs(poses.presets or {}) do names[i] = preset.name end
    local pick = choices(ui, names)
    if pick then
        for _, k in ipairs(poses.presets or {}) do
            if pick == k.name then send({op = "pose", blink = k.blink, yaw = k.yaw, pitch = k.pitch}); break end
        end
    end
end

local function layer_form(ui, v, send)
    local empty = not v.part
    if form and ((form.target and form.target ~= v.selected) or
       (form.waiting and v.selected == form.name and form.started_on ~= v.selected)) then form = nil end
    local a = ui:row({"New", "Import", "Export", "Remove"}, form and form.kind,
        {disabled = {Export = empty, Remove = empty}})
    if a then
        if form and a == form.kind then form = nil else
            form = {kind = a, name = "Layer " .. (v.layer_total + 1), path = "", started_on = v.selected}
            if a == "Export" or a == "Remove" then form.target = v.selected end
            if a == "Export" then form.path = "exports/" .. v.selected:gsub("[/\\%c]", "_") .. ".png" end
        end
    end
    if not form then return end
    local k = form.kind
    if k == "Remove" then
        ui:muted("Detach layer? Its material will be kept.")
    elseif k ~= "Export" then
        ui:muted(k == "New" and "New transparent layer  ·  name" or "Import as layer  ·  name")
        form.name = ui:text_edit(form.name, {id = "layer.name", hint = "Layer name"})
    end
    if k == "Import" or k == "Export" then
        ui:muted("PNG path  ·  relative to workspace")
        form.path = ui:text_edit(form.path, {id = "layer.path", hint = "assets/layer.png"})
    end
    local ok = ({New = "Create layer", Import = "Read PNG", Export = "Write PNG", Remove = "Detach layer"})[k]
    local invalid = ((k == "New" or k == "Import") and not form.name:match("%S")) or
                    ((k == "Import" or k == "Export") and not form.path:match("%S"))
    local commit = ui:row({ok, "Cancel"}, nil, {disabled = {[ok] = invalid}})
    if commit == "Cancel" then form = nil elseif commit then
        if k == "New" then send("new", form.name)
        elseif k == "Import" then send({op = "import", name = form.name, path = form.path})
        elseif k == "Export" then send("export", form.path)
        else send("remove") end
        form.waiting = true
    end
end

local function layers(ui, v, send)
    ui:heading("Layer stack", {detail = v.layer_total .. (v.layer_total == 1 and " layer" or " layers")})
    local p = v.part
    if p then
        local dims = p.size and ("   ·   %d × %d"):format(p.size[1], p.size[2]) or ""
        ui:muted("Selected  /  " .. p.name .. dims)
        local visible = p.visible and "Hide" or "Show"
        local act = ui:row({visible, "Raise", "Lower"}, nil,
            {disabled = {["Raise"] = p.position == 1, ["Lower"] = p.position == v.layer_total}})
        if act == visible then send("visible", not p.visible)
        elseif act then send("order", act == "Raise" and 1 or -1) end
    end
    layer_form(ui, v, send)
    if v.layer_total > 6 or filter ~= "" then filter = ui:text_edit(filter, {id = "layer.search", hint = "Filter layers…"}) end
    local count = v:layer_count(filter)
    local first, last = ui:begin_list("stack", count)
    for i = first, last do
        local layer = v:layer_at(i)
        local tag = not layer.visible and "HIDDEN" or (layer.turn and "TURN" or "FIXED")
        if ui:item(layer.name, layer.name == v.selected, tag) then send("select", layer.name) end
    end
    ui:end_list()
    if count == 0 and filter ~= "" then ui:muted("No matching layers.") end
end

local function draw(ui, v)
    local edits = {}
    local function send(op, value)
        edits[#edits+1] = type(op) == "string" and {op = op, value = value} or op
    end
    ui:heading("GLAPHICA  /  ATELIER", {kind = "eyebrow", detail = v.workspace})
    ui:heading("Puppet Studio", {kind = "title", detail = ("%d × %d"):format(v.size[1], v.size[2])})
    local file = ui:row({"Save", "Undo", "Redo"})
    ui:muted(v.status ~= "" and v.status or "Ready")

    local shaping = v.mode == "Open" or v.mode == "Closed"
    if shaping then last_key = v.mode end
    local page = (shaping or v.mode == "Tool") and "Mesh" or v.mode
    ui:heading("Workbench", {detail = page == "Preview" and "MOTION" or "AUTHORING"})
    local tab = ui:row({"Paint", "Mesh", "Preview"}, page)
    if tab and tab ~= page then send("mode", tab == "Mesh" and last_key or tab) end
    if page == "Preview" then preview(ui, v, send)
    elseif not v.part then ui:muted("Add a layer or import a PNG to begin.")
    elseif page == "Mesh" then mesh(ui, v, send)
    else paint(ui, v, send) end
    layers(ui, v, send)
    if file then send(file:lower()) end
    return edits
end

return {
    draw = draw,
    pointer = poses.on_pointer and function(event, view)
        return poses.on_pointer(view.tool, event, view)
    end,
}
