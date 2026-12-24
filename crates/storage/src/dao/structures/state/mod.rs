//! Upwell custody and timers for ui/services/structure/structureDeployment.py.
//! game.structures references a single game.items root; no services or core installation.
mod rows;
mod write;
pub use rows::*;
pub use write::*;
