//! Real socket filament flows; these require resident SDE and a dedicated DB.
//! Mirrors randomJumpSvc.py and filamentSpoolup.py through ordinary requests.
//! Fixtures own only their accounts/items; no native client consumption is claimed.
use super::*;
use crate::services::tests::fixture as shared;
use infinity_core::consts::{CATEGORY_SHIP, FLAG_CARGO, GROUP_CAPSULE};
use infinity_wire::{conn::Conn, macho::{Address, Packet, cmd}};
use crate::client::tests::panic_containment::{call_req, response_observing};
use std::sync::Arc;

mod fixture;
mod success;
mod refusals;
mod triglavian;
