//! Variants discovered across the crate, in module order.
mod role;
mod elsewhere;

use role::{Faction, Role, RoleKind};

#[test]
fn discovers_tagged_files_in_mod_declaration_order() {
    let roles = [Role::from(role::seer::Seer), Role::from(role::mafia::Mafia { kills: 0 })];
    assert!(matches!(roles[0], Role::Seer(_)));
    assert!(matches!(roles[1], Role::Mafia(_)));
    // Seer's `mod` line comes first, so it's the first variant.
    assert!(roles[0] < roles[1]);
}

#[test]
fn dispatches_to_discovered_variants() {
    assert_eq!(Role::from(role::seer::Seer).name(), "seer");
    assert_eq!(Role::from(role::mafia::Mafia { kills: 2 }).name(), "mafia (2 kills)");
    assert!(Role::from(role::mafia::Mafia { kills: 0 }).is_evil());
    assert!(!Role::from(role::seer::Seer).is_evil());
}

#[test]
fn second_enum_in_the_same_module_only_takes_its_own_variants() {
    assert_eq!(Faction::from(role::factions::Town).label(), "town");
}

#[test]
fn variants_anywhere_in_the_crate_and_of_several_enums() {
    assert_eq!(Role::from(elsewhere::Doctor).name(), "doctor");
    assert!(!Role::from(elsewhere::Doctor).is_evil());
    assert_eq!(Faction::from(elsewhere::Doctor).label(), "medical");
}

#[test]
fn kind_enum_of_discovered_variants_skips_cfgd_ones() {
    assert_eq!(RoleKind::ALL, &[RoleKind::Seer, RoleKind::Mafia, RoleKind::Doctor]);
    assert_eq!(RoleKind::Mafia.max_count(), Some(1));
    assert_eq!(RoleKind::Seer.max_count(), None);
    assert_eq!(RoleKind::from(&Role::from(role::seer::Seer)), RoleKind::Seer);
}
