// Order here is the variant order.
pub mod seer;
pub mod mafia;
// Not a variant: no #[partial_enum::variant] inside.
pub mod helpers;
// Tagged for `Faction`, not `Role`.
pub mod factions;
// Turned off, so the variant disappears too (ghost.rs doesn't even compile).
#[cfg(any())]
pub mod ghost;

#[partial_enum::define]
#[derive(Debug, PartialEq, PartialOrd)]
pub trait Role {
    pub fn name(&self) -> String;

    pub fn is_evil(&self) -> bool {
        false
    }
}

#[partial_enum::kind(Role)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub trait RoleKind {
    pub fn max_count(&self) -> Option<u8> {
        None
    }
}

#[partial_enum::define]
pub trait Faction {
    pub fn label(&self) -> &'static str;
}
