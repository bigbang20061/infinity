//! Startup ESS reserve-key identities from `sde_native.essreservekeys`.
//! Fields mirror `dynamicresources/common/ess/data.py`; geography and runtime
//! balances are not part of these source rows.

pub struct ReserveKey {
    pub key_type_id: i64,
    pub total_pulses: i64,
    pub location_list_id: i64,
}
