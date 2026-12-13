use super::{declarative, vault::xingyao as spec};

pub fn is_active() -> bool {
    declarative::load_matched_manifest().is_some_and(|model| model.id == spec::MODEL_ID)
}

#[path = "stx_native.rs"]
mod native;
pub use native::*;
