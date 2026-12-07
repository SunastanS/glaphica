local search = ""
local selected

return function(ui, view)
    ui:label("Resources")
    search = ui:text_edit(search)
    local count = view:resource_count(search)
    local apply = selected and view.can_select_target and ui:button("Use as target")
    local first, last = ui:begin_list("resources", count)
    for i = first, last do
        local id, name = view:resource_at(i)
        if ui:selectable(name, selected == id) then selected = id end
    end
    ui:end_list()
    if apply then return selected, 1 end
end
