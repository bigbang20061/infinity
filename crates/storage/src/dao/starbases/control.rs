//! POS active slots use real item stacks, not game.module_charges. Absolute
//! debits share the snapshot retry contract (including a replayed final delete).
use crate::{Executor, Error, dao::items::quantities::{self,QuantityChange}};
use std::collections::BTreeMap;

pub type Debits = BTreeMap<i64, QuantityChange>;

pub async fn settle(ex: &(impl Executor + ?Sized), changes: &Debits) -> Result<(),Error> {
    if !quantities::save_debits(ex,changes).await? {
        return Err(Error::Progress(anyhow::anyhow!("POS active stack changed during settlement")));
    }
    Ok(())
}
