local poses = {}

poses.presets = {
    {name = "Look left",  blink = 0.12, yaw = -28, pitch = 4},
    {name = "Blink",      blink = 1,    yaw =   0, pitch = 0},
    {name = "Look right", blink = 0.12, yaw =  28, pitch = -4},
}

-- Match depth at the other endpoint without flattening the blink silhouette.
function poses.match_depth(view)
    if not view.vertex or (view.mode ~= "Open" and view.mode ~= "Closed") then return end
    local v = view:vertex_at(view.vertex)
    local closed = view.mode == "Closed"
    local a, b = v.open, v.closed
    if closed then a, b = b, a end
    return {op = "vertex", index = view.vertex, closed = not closed, point = {b[1], b[2], a[3]}}
end

-- Fit the tilt of the open drawing, then compress its vertical distances from
-- a lower-lash line. This affine edit keeps triangle winding and nonzero height.
function poses.lid_from_open(view)
    local n, points = view.part.vertices, {}
    local cx, cy = 0, 0
    for i = 1, n do
        local p = view:vertex_at(i).open
        points[i], cx, cy = p, cx + p[1], cy + p[2]
    end
    cx, cy = cx / n, cy / n
    local xx, xy = 0, 0
    for _, p in ipairs(points) do
        local dx = p[1] - cx
        xx, xy = xx + dx*dx, xy + dx*(p[2] - cy)
    end
    local tilt = xx > 0 and xy / xx or 0
    local lo, hi = math.huge, -math.huge
    for _, p in ipairs(points) do
        local dy = p[2] - cy - tilt*(p[1] - cx)
        lo, hi = math.min(lo, dy), math.max(hi, dy)
    end
    local lash = cy + lo + 0.58*(hi - lo)
    for _, p in ipairs(points) do
        local line = lash + tilt*(p[1] - cx)
        p[2] = line + 0.08*(p[2] - line)
    end
    return {op = "key", closed = true, points = points}
end

poses.tools = {"Sculpt depth"}
poses.hints = {["Sculpt depth"] = "Drag up to lift the nearest handle on both keys."}
local drag

function poses.on_pointer(name, event, view)
    if event.phase == "cancel" or name ~= "Sculpt depth" or not view.part then drag = nil; return end
    if event.phase == "begin" then
        local nearest, d2, pair = nil, math.huge, nil
        for i = 1, view.part.vertices do
            local v = view:vertex_at(i)
            local d = (v.open[1] - event.pos[1])^2 + (v.open[2] - event.pos[2])^2
            if d < d2 or (d == d2 and i == view.vertex) then nearest, d2, pair = i, d, v end
        end
        drag = {name = view.selected, index = nearest, pair = pair, y = event.pos[2], delta = 0,
                gain = 0.35 + 0.65*(event.pressure or 1)}
        return {{op = "pick_vertex", index = nearest}}
    end
    local d = drag
    if event.phase == "end" then drag = nil end
    if not d or d.name ~= view.selected then return end
    local dz = (d.y - event.pos[2]) * d.gain
    if dz == d.delta then return end
    d.delta = dz
    local function point(p, closed)
        return {op = "vertex", closed = closed, index = d.index, point = {p[1], p[2], p[3] + dz}}
    end
    return {point(d.pair.open, false), point(d.pair.closed, true)}
end

return poses
