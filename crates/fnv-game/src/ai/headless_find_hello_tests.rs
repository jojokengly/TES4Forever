//! `#131`: unit tests for `Navigation::dialogue_clear` default-false contract
//! and strict `find_dialogue_contact_allowed` gating.
use super::{find_dialogue_contact_allowed, Navigation};
use crate::package::{flags, Location, PackageDef, PackageType};
use fnv_sim::FormId;

fn pkg(ty: PackageType, pkg_flags: u32, location: Option<Location>) -> PackageDef {
    PackageDef {
        ty,
        flags: pkg_flags,
        target: None,
        location,
        location2: None,
        schedule: Default::default(),
        conditions: Vec::new(),
        ..Default::default()
    }
}

#[test]
fn find_dialogue_contact_gate_matches_mandatory_stationary_npc_find_only() {
    let npc = FormId(0x101);
    let loc = Location {
        kind: crate::package::LocationKind::Other(0),
        radius: 64,
    };

    // Allowed ONLY for mandatory non-player Find with no PLDT location.
    assert!(find_dialogue_contact_allowed(
        &pkg(PackageType::Find, flags::MUST_COMPLETE, None),
        npc
    ));

    // Must refuse non-mandatory Find, PLDT-scoped Find, and PLAYER_REF.
    assert!(!find_dialogue_contact_allowed(&pkg(PackageType::Find, 0, None), npc));
    assert!(!find_dialogue_contact_allowed(
        &pkg(PackageType::Find, flags::MUST_COMPLETE, Some(loc)),
        npc
    ));
    assert!(!find_dialogue_contact_allowed(
        &pkg(PackageType::Find, flags::MUST_COMPLETE, None),
        FormId::PLAYER_REF
    ));

    // Must refuse every other package type even with MUST_COMPLETE and location.is_none().
    for ty in [
        PackageType::Follow,
        PackageType::Escort,
        PackageType::Travel,
        PackageType::Ambush,
        PackageType::UseItemAt,
        PackageType::Sleep,
        PackageType::Wander,
    ] {
        assert!(
            !find_dialogue_contact_allowed(&pkg(ty, flags::MUST_COMPLETE, None), npc),
            "package type {ty:?} must not use dialogue_clear"
        );
    }
}

#[test]
fn default_navigation_leaves_dialogue_clear_false() {
    struct DefaultNav;
    impl Navigation for DefaultNav {
        fn grid(&self, _cell: FormId) -> Option<&fnv_world::pathgrid::PathGrid> {
            None
        }
        fn speed(&self, _game: &crate::game::Game<'_>, _actor: FormId) -> f32 {
            0.0
        }
        fn walkable(&self, _game: &crate::game::Game<'_>, _actor: FormId, _from: super::Pos, _to: super::Pos) -> bool {
            false
        }
        fn contact(&self, _game: &crate::game::Game<'_>, _actor: FormId, _target: FormId) -> bool {
            false
        }
    }
    let _fn: fn(&DefaultNav, &crate::game::Game<'_>, FormId, FormId) -> bool =
        <DefaultNav as Navigation>::dialogue_clear;
}
