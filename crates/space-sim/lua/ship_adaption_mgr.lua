-- The package is optional without a configured deployment bundle.
if content.data('shipadaptionnodes') == nil then return end

register.content {
    key = 'ship_adaption',
    schema_version = 1,
    content_version = '3',
    datasets = {
        'shipadaptionnodes', 'shipadaptiontrees', 'shipadaptionnodetypes',
        'shipadaptionnodeunlocktypes', 'shipadaptionconfig', 'shipadaptionchips',
        'shipadaptionchipexchangeconfig',
    },
    state_schema = 'ship_adaption_nodes_v1',
    operations = { 'InjectChips', 'ChipExchange', 'UnlockNode', 'AssignMission', 'FinishMission' },
    progress_rules = {},
}

local function invoke(ctx, args, kwargs)
    local revision = ctx:content_snapshot('ship_adaption')
    return ctx:content_commit('ship_adaption', revision)
end

register.rpc('shipAdaptionMgr', 'fetch_tree_data', invoke)
register.rpc('shipAdaptionMgr', 'fetch_missions', invoke)
register.rpc('shipAdaptionMgr', 'fetch_user_data', invoke)
register.rpc('shipAdaptionMgr', 'InjectChips', invoke)
register.rpc('shipAdaptionMgr', 'call_chip_exchange', invoke)
register.rpc('shipAdaptionMgr', 'call_unlock_node', invoke)
register.rpc('shipAdaptionMgr', 'call_assign_mission', invoke)
register.rpc('shipAdaptionMgr', 'call_finish_node_mission', invoke)
