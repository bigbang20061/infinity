-- Original server policy: expand only the declared runtime-build catalogue.
-- Rust validates static identities and owns eligibility, timers and settlement.
return {
    Compile = function(input)
        local sites = {}
        for _, entry in ipairs(input.catalogue) do
            for faction_index, ids in ipairs(entry.ids) do
                local faction = input.factions[faction_index]
                for _, id in ipairs(ids) do
                    local groups = {}
                    for _, index in ipairs(entry.npc_indices) do
                        groups[#groups + 1] = faction.npc_group_ids[index]
                    end
                    sites[#sites + 1] = {
                        dungeon_id = id, faction_id = faction.faction_id,
                        tier = entry.tier, variant = entry.variant,
                        archetype = entry.archetype,
                        allowed_ships_list = entry.allowed_ships_list,
                        denied_fitted_list = entry.denied_fitted_list,
                        duration_seconds = entry.duration_seconds,
                        base_lp = entry.base_lp, base_vp = entry.base_vp,
                        npc_groups = groups,
                    }
                end
            end
        end
        input.catalogue = nil
        input.sites = sites
        return input
    end,
}
