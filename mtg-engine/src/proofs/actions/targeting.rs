//! `engine::valid_targets_for_req`: which targets a requirement offers.
//!
//! Each proof is of the function's own logic: the questions it asks about
//! each object (is it a creature, does it match the requirement's filter,
//! can this player target it with this spell, does the card itself accept
//! it) are answered by [`decided`], so the proof holds for every answer,
//! and each answering function has its own proof.

use crate::actions::Target;
use crate::cards::{CardBehavior, CardRegistry, TargetFilter, TargetRequirement};
use crate::ids::{ObjectId, PlayerId};
use crate::proofs::cards::board;
use crate::proofs::decide::{about_player, decided, Question};
use crate::state::{GameObject, GameState};
use crate::types::Zone;

#[allow(dead_code)] // named only by `kani::stub`
fn is_creature(_: &GameState, id: ObjectId, _: &CardRegistry) -> bool {
    decided(Question::IsCreature, id)
}

#[allow(dead_code)] // named only by `kani::stub`
fn matches_filter(_: &GameState, obj: &GameObject, _: &TargetFilter, _: PlayerId, _: Option<ObjectId>, _: &CardRegistry) -> bool {
    decided(Question::MatchesFilter, obj.id)
}

#[allow(dead_code)] // named only by `kani::stub`
fn has_card_type(_: &GameState, id: ObjectId, t: crate::types::CardType, _: &CardRegistry) -> bool {
    assert!(t == crate::types::CardType::Planeswalker, "targeting asks this only of planeswalkers");
    decided(Question::IsPlaneswalker, id)
}

#[allow(dead_code)] // named only by `kani::stub`
fn can_target_player(_: &GameState, p: PlayerId, _: PlayerId, _: Option<ObjectId>, _: &CardRegistry) -> bool {
    decided(Question::CanTargetPlayer, about_player(p))
}

#[allow(dead_code)] // named only by `kani::stub`
fn can_be_targeted(_: &GameState, id: ObjectId, _: PlayerId, _: Option<ObjectId>, _: &CardRegistry) -> bool {
    decided(Question::CanBeTargeted, id)
}

/// A card that accepts, as `is_valid_target`, whatever Kani decides.
struct Accepting;

impl CardBehavior for Accepting {
    fn card_data(&self) -> crate::cards::CardData {
        crate::cards::CardData { name: "Accepting".into(), ..Default::default() }
    }

    fn is_valid_target(&self, _: &GameState, _: PlayerId, target: &Target, _: &CardRegistry) -> bool {
        match target {
            Target::Object(id) => decided(Question::IsValidTarget, *id),
            Target::Player(p) => decided(Question::IsValidTarget, about_player(*p)),
            Target::Illegal => false,
        }
    }
}

/// Two objects, one each player's, each on the battlefield or not.
fn two_objects(state: &mut GameState, blank: crate::ids::CardId) -> [ObjectId; 2] {
    [PlayerId(0), PlayerId(1)].map(|p| {
        let zone = if kani::any() { Zone::Battlefield } else { Zone::Graveyard };
        state.create_object(blank, p, zone, None, None)
    })
}

#[kani::proof]
#[kani::unwind(7)]
#[kani::stub(alloc::alloc::Global::grow_impl_runtime, crate::proofs::cards::no_growing)]
#[kani::stub(alloc::alloc::Global::deallocate_impl_runtime, crate::proofs::cards::no_freeing)]
#[kani::stub(std::fmt::format, crate::proofs::cards::no_format)]
#[kani::stub(crate::state::GameState::obj_name, crate::proofs::cards::no_name)]
#[kani::stub(crate::state::GameState::is_creature, is_creature)]
#[kani::stub(crate::engine::matches_target_filter, matches_filter)]
#[kani::stub(crate::engine::can_be_targeted_by, can_be_targeted)]
/// "Target <filter> creature" offers each object on the battlefield, in id
/// order, that is a creature, matches the filter, can be targeted by this
/// player with this spell, and that the card accepts, and nothing else (CR
/// 115.1, 601.2c): for two objects, each on the battlefield or not, and
/// every answer to each of those questions.
fn a_filtered_creature_requirement_offers_the_creatures_that_pass() {
    let (registry, mut state, blank, card) = board(Box::new(Accepting));
    let objects = two_objects(&mut state, blank);
    let caster = PlayerId(0);
    let spell = state.create_object(card, caster, Zone::Stack, None, None);

    let offered = crate::engine::valid_targets_for_req(&state, caster, spell,
        &TargetRequirement::CreatureWithFilter(TargetFilter::Nonblack), &Accepting, &registry);

    let mut expected = Vec::new();
    for id in objects {
        let on = state.get_object(id).is_some_and(|o| o.zone == Zone::Battlefield);
        if on && decided(Question::IsCreature, id) && decided(Question::MatchesFilter, id)
            && decided(Question::CanBeTargeted, id) && decided(Question::IsValidTarget, id)
        {
            expected.push(Target::Object(id));
        }
    }
    assert!(offered == expected);
    kani::cover!(offered.len() == 2, "both offered");
    std::mem::forget((registry, state, offered, expected));
}

/// Whether `id` is on the battlefield.
fn on_battlefield(state: &GameState, id: ObjectId) -> bool {
    state.get_object(id).is_some_and(|o| o.zone == Zone::Battlefield)
}

#[kani::proof]
#[kani::unwind(7)]
#[kani::stub(alloc::alloc::Global::grow_impl_runtime, crate::proofs::cards::no_growing)]
#[kani::stub(alloc::alloc::Global::deallocate_impl_runtime, crate::proofs::cards::no_freeing)]
#[kani::stub(std::fmt::format, crate::proofs::cards::no_format)]
#[kani::stub(crate::state::GameState::obj_name, crate::proofs::cards::no_name)]
#[kani::stub(crate::engine::matches_target_filter, matches_filter)]
#[kani::stub(crate::engine::can_be_targeted_by, can_be_targeted)]
/// "Target <filter> permanent" offers each object on the battlefield, in id
/// order, that matches the filter, can be targeted by this player with
/// this spell, and that the card accepts, and nothing else (CR 115.1,
/// 110.1): for two objects, each on the battlefield or not, and every
/// answer to each of those questions.
fn a_filtered_permanent_requirement_offers_the_permanents_that_pass() {
    let (registry, mut state, blank, card) = board(Box::new(Accepting));
    let objects = two_objects(&mut state, blank);
    let caster = PlayerId(0);
    let spell = state.create_object(card, caster, Zone::Stack, None, None);

    let offered = crate::engine::valid_targets_for_req(&state, caster, spell,
        &TargetRequirement::PermanentWithFilter(TargetFilter::Noncreature), &Accepting, &registry);

    let mut expected = Vec::new();
    for id in objects {
        if on_battlefield(&state, id) && decided(Question::MatchesFilter, id)
            && decided(Question::CanBeTargeted, id) && decided(Question::IsValidTarget, id)
        {
            expected.push(Target::Object(id));
        }
    }
    assert!(offered == expected);
    kani::cover!(offered.len() == 2, "both offered");
    std::mem::forget((registry, state, offered, expected));
}

#[kani::proof]
#[kani::unwind(7)]
#[kani::stub(alloc::alloc::Global::grow_impl_runtime, crate::proofs::cards::no_growing)]
#[kani::stub(alloc::alloc::Global::deallocate_impl_runtime, crate::proofs::cards::no_freeing)]
#[kani::stub(std::fmt::format, crate::proofs::cards::no_format)]
#[kani::stub(crate::state::GameState::obj_name, crate::proofs::cards::no_name)]
#[kani::stub(crate::state::GameState::is_creature, is_creature)]
#[kani::stub(crate::state::GameState::has_card_type, has_card_type)]
#[kani::stub(crate::engine::can_be_targeted_by, can_be_targeted)]
#[kani::stub(crate::engine::can_target_player, can_target_player)]
/// "Any target" offers each object on the battlefield, in id order, that
/// is a creature or a planeswalker, can be targeted by this player with
/// this spell and that the card accepts; then each player this player may
/// target and the card accepts, in turn order; and nothing else (CR
/// 115.4): for two objects, each on the battlefield or not, and every
/// answer to each of those questions.
fn any_target_offers_creatures_planeswalkers_and_players_that_pass() {
    let (registry, mut state, blank, card) = board(Box::new(Accepting));
    let objects = two_objects(&mut state, blank);
    let caster = PlayerId(0);
    let spell = state.create_object(card, caster, Zone::Stack, None, None);

    let offered = crate::engine::valid_targets_for_req(&state, caster, spell,
        &TargetRequirement::AnyTarget, &Accepting, &registry);

    let mut expected = Vec::new();
    for id in objects {
        if on_battlefield(&state, id)
            && (decided(Question::IsCreature, id) || decided(Question::IsPlaneswalker, id))
            && decided(Question::CanBeTargeted, id) && decided(Question::IsValidTarget, id)
        {
            expected.push(Target::Object(id));
        }
    }
    for p in [PlayerId(0), PlayerId(1)] {
        if decided(Question::CanTargetPlayer, about_player(p)) && decided(Question::IsValidTarget, about_player(p)) {
            expected.push(Target::Player(p));
        }
    }
    assert!(offered == expected);
    kani::cover!(offered.len() == 4, "everything offered");
    std::mem::forget((registry, state, offered, expected));
}

#[kani::proof]
#[kani::unwind(7)]
#[kani::stub(alloc::alloc::Global::grow_impl_runtime, crate::proofs::cards::no_growing)]
#[kani::stub(alloc::alloc::Global::deallocate_impl_runtime, crate::proofs::cards::no_freeing)]
#[kani::stub(std::fmt::format, crate::proofs::cards::no_format)]
#[kani::stub(crate::state::GameState::obj_name, crate::proofs::cards::no_name)]
#[kani::stub(crate::state::GameState::has_card_type, has_card_type)]
#[kani::stub(crate::engine::can_be_targeted_by, can_be_targeted)]
#[kani::stub(crate::engine::can_target_player, can_target_player)]
/// "Target player or planeswalker" offers each player this player may
/// target and the card accepts, in turn order, then each planeswalker on
/// the battlefield, in id order, that can be targeted by this player with
/// this spell and the card accepts; and nothing else (CR 115.4): for two
/// objects, each on the battlefield or not, and every answer.
fn player_or_planeswalker_offers_the_players_and_planeswalkers_that_pass() {
    let (registry, mut state, blank, card) = board(Box::new(Accepting));
    let objects = two_objects(&mut state, blank);
    let caster = PlayerId(0);
    let spell = state.create_object(card, caster, Zone::Stack, None, None);

    let offered = crate::engine::valid_targets_for_req(&state, caster, spell,
        &TargetRequirement::PlayerOrPlaneswalker, &Accepting, &registry);

    let mut expected = Vec::new();
    for p in [PlayerId(0), PlayerId(1)] {
        if decided(Question::CanTargetPlayer, about_player(p)) && decided(Question::IsValidTarget, about_player(p)) {
            expected.push(Target::Player(p));
        }
    }
    for id in objects {
        if on_battlefield(&state, id) && decided(Question::IsPlaneswalker, id)
            && decided(Question::CanBeTargeted, id) && decided(Question::IsValidTarget, id)
        {
            expected.push(Target::Object(id));
        }
    }
    assert!(offered == expected);
    std::mem::forget((registry, state, offered, expected));
}

/// Stands in for `GameState::has_keyword`: any answer for a permanent's
/// hexproof, no for what is not on the battlefield, where the ability does
/// not function (CR 113.6).
#[allow(dead_code)] // named only by `kani::stub`
fn hexproof(state: &GameState, id: ObjectId, keyword: crate::types::Keyword, _: &CardRegistry) -> bool {
    assert!(keyword == crate::types::Keyword::Hexproof, "targeting asks only about hexproof");
    on_battlefield(state, id) && decided(Question::HasHexproof, id)
}

/// Stands in for `GameState::has_protection_from`: the same of a permanent's
/// protection from the source.
#[allow(dead_code)] // named only by `kani::stub`
fn protection(state: &GameState, id: ObjectId, _: ObjectId, _: &CardRegistry) -> bool {
    on_battlefield(state, id) && decided(Question::HasProtection, id)
}

/// Stands in for `GameState::has_subtype`: any answer to whether an object
/// has the one subtype a requirement names.
#[allow(dead_code)] // named only by `kani::stub`
fn has_subtype(_: &GameState, id: ObjectId, subtype: &str, _: &CardRegistry) -> bool {
    assert!(subtype.len() == 6, "the subtype the requirement names");
    decided(Question::MatchesFilter, id)
}

/// What is offered as a target is what is taken as one: for a requirement,
/// [`valid_targets_for_req`](crate::engine::valid_targets_for_req), whose
/// list the proofs above hold to the rules, lists an object or a player
/// exactly if `stack::is_target_legal`, `can_be_targeted_by` and the card
/// say yes of it, which is what a submitted cast or activation is held to
/// (`legal_under_mode`, CR 601.2c, 602.2b) and what each target is held to
/// again as the spell or ability resolves (CR 608.2b). `is_target_legal` said
/// yes of a creature spell for "target creature" and of a land for "any
/// target", which nothing had offered.
///
/// For one object in any zone, a card or a token, on the stack a spell or a
/// card on its way there, either player's and controlled by either; the
/// source the object itself or another; either player's to target; either
/// player as the target; and any answer to whether it is a creature, a
/// planeswalker, of the subtype named and what the filter or the card asks,
/// to whether it has hexproof or protection, and to whether the player may be targeted.
fn legal_exactly_if_offered(req: &TargetRequirement) {
    let (registry, mut state, blank, card) = board(Box::new(Accepting));
    let any_player = || PlayerId(u8::from(kani::any::<bool>()));
    let caster = any_player();
    let id = state.create_object(blank, any_player(), Zone::Battlefield, None, None);
    let spell = state.create_object(card, caster, Zone::Stack, None, None);
    let zone = match kani::any::<u8>() % 6 {
        0 => Zone::Battlefield,
        1 => Zone::Graveyard,
        2 => Zone::Exile,
        3 => Zone::Hand,
        4 => Zone::Library,
        _ => Zone::Stack,
    };
    let object = state.get_object_mut(id).expect("made above");
    (object.zone, object.controller, object.is_token) = (zone, any_player(), kani::any());
    // One spell on the stack, whichever it is, so that how many are there is
    // no question.
    let waits = zone == Zone::Stack && kani::any();
    state.stack.push(crate::state::StackEntry::Spell(if waits { id } else { spell }));
    let source = if kani::any() { id } else { spell };

    let offered = crate::engine::valid_targets_for_req(&state, caster, source, req, &Accepting, &registry);

    let taken = |t: &Target| {
        crate::stack::is_target_legal(&state, t, req, caster, Some(source), &registry)
            && match t {
                Target::Object(id) => crate::engine::can_be_targeted_by(&state, *id, caster, Some(source), &registry),
                _ => true,
            }
            && Accepting.is_valid_target(&state, caster, t, &registry)
    };
    for t in [Target::Object(id), Target::Player(PlayerId(0)), Target::Player(PlayerId(1))] {
        assert!(offered.contains(&t) == taken(&t));
    }
    kani::cover!(offered.is_empty() == matches!(req, TargetRequirement::None), "something is offered, but for no target");
    std::mem::forget((registry, state, offered));
}

/// [`legal_exactly_if_offered`] for each requirement that is not a choice of
/// modes, which `targets_are_legal` takes apart first.
macro_rules! each_requirement {
    ($($name:ident: $req:expr,)*) => {$(
        #[kani::proof]
        #[kani::unwind(7)]
        #[kani::stub(alloc::alloc::Global::grow_impl_runtime, crate::proofs::cards::no_growing)]
        #[kani::stub(alloc::alloc::Global::deallocate_impl_runtime, crate::proofs::cards::no_freeing)]
        #[kani::stub(std::fmt::format, crate::proofs::cards::no_format)]
        #[kani::stub(crate::state::GameState::obj_name, crate::proofs::cards::no_name)]
        #[kani::stub(crate::state::GameState::is_creature, is_creature)]
        #[kani::stub(crate::state::GameState::has_card_type, has_card_type)]
        #[kani::stub(crate::state::GameState::has_subtype, has_subtype)]
        #[kani::stub(crate::state::GameState::has_keyword, hexproof)]
        #[kani::stub(crate::state::GameState::has_protection_from, protection)]
        #[kani::stub(crate::engine::matches_target_filter, matches_filter)]
        #[kani::stub(crate::engine::can_target_player, can_target_player)]
        /// [`legal_exactly_if_offered`] for the requirement of its name.
        fn $name() {
            let req = $req;
            legal_exactly_if_offered(&req);
            std::mem::forget(req);
        }
    )*};
}

each_requirement! {
    no_target_is_taken_for_a_spell_with_none: TargetRequirement::None,
    a_target_creature_is_taken_exactly_if_offered: TargetRequirement::Creature,
    a_filtered_target_creature_is_taken_exactly_if_offered: TargetRequirement::CreatureWithFilter(TargetFilter::Nonblack),
    a_filtered_target_permanent_is_taken_exactly_if_offered: TargetRequirement::PermanentWithFilter(TargetFilter::Noncreature),
    a_target_spell_is_taken_exactly_if_offered: TargetRequirement::Spell,
    any_target_is_taken_exactly_if_offered: TargetRequirement::AnyTarget,
    a_target_player_is_taken_exactly_if_offered: TargetRequirement::PlayerOnly,
    a_target_opponent_is_taken_exactly_if_offered: TargetRequirement::OpponentOnly,
    a_target_player_or_planeswalker_is_taken_exactly_if_offered: TargetRequirement::PlayerOrPlaneswalker,
    a_target_card_in_a_graveyard_is_taken_exactly_if_offered: TargetRequirement::GraveyardCard,
    a_target_creature_card_in_your_graveyard_is_taken_exactly_if_offered: TargetRequirement::GraveyardCreature,
    a_target_zombie_card_in_your_graveyard_is_taken_exactly_if_offered: TargetRequirement::GraveyardCreatureOfSubtype("Zombie".into()),
    a_target_card_in_your_graveyard_is_taken_exactly_if_offered: TargetRequirement::GraveyardCardOwnedByCaster,
    a_target_card_in_an_opponents_graveyard_is_taken_exactly_if_offered: TargetRequirement::GraveyardCardOwnedByOpponent,
    a_target_card_in_that_players_graveyard_is_taken_exactly_if_offered: TargetRequirement::GraveyardCardOwnedByTargetPlayer,
    a_target_card_in_exile_you_own_is_taken_exactly_if_offered: TargetRequirement::ExileCard,
    up_to_two_target_creatures_are_taken_exactly_if_offered: TargetRequirement::UpToTargets(2, Box::new(TargetRequirement::Creature)),
}
