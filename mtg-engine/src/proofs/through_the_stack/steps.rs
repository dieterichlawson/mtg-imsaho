//! What a card's text has happen at a step of the turn, by hand: "doesn't
//! untap during your untap step", "At the beginning of your upkeep, ..."
//! and "At the beginning of your end step, ...". No row here puts a
//! trigger on the stack or takes a turn's step itself: each begins in the
//! step before, each player passes, and the engine's own loop ends that
//! step and begins the next (`to_the_next_decision`), finds what
//! triggers there and asks what it asks. `scripts/kani/claims.tsv` has
//! each row against the lines it is of.

use super::enters::{a_basic_land, a_creature_dies, in_the_graveyard, is_cast_at_and_resolves, its_trigger_is_aimed, its_trigger_is_on_the_stack, its_trigger_resolves};
use super::enters::{Basic, A_CREATURE, A_ZOMBIE};
use super::rules::{attacks_with, blocks_with, the_step_ends};
use super::*;
use crate::actions::ResolvedChoice;
use crate::cards::isd::{civilized_scholar::CivilizedScholar, mayor_of_avabruck::MayorOfAvabruck, reaper_from_the_abyss::ReaperFromTheAbyss};
use crate::cards::isd::{angel_of_flight_alabaster::AngelOfFlightAlabaster, bloodgift_demon::BloodgiftDemon, charmbreaker_devils::CharmbreakerDevils};
use crate::cards::isd::{claustrophobia::Claustrophobia, cloistered_youth::CloisteredYouth, curse_of_oblivion::CurseOfOblivion};
use crate::cards::isd::{curse_of_the_bloody_tome::CurseOfTheBloodyTome, curse_of_the_pierced_heart::CurseOfThePiercedHeart};
use crate::cards::isd::{delver_of_secrets::DelverOfSecrets, endless_ranks_of_the_dead::EndlessRanksOfTheDead, galvanic_juggernaut::GalvanicJuggernaut};
use crate::cards::isd::{grimgrin_corpse_born::GrimgrinCorpseBorn, screeching_bat::ScreechingBat, splinterfright::Splinterfright};
use crate::state::{AwaitingAction, PendingEffect, ResolutionChoiceKind};

/// A Spirit creature card that prints nothing else.
const A_SPIRIT: Plain = Plain { name: "Plain Spirit", subtypes: &["Spirit"], ..A_CREATURE_CARD };

/// The end step of the turn before a turn of the player `whose` names:
/// the other player's, the stack empty and priority theirs, in a game
/// past its first turn.
pub(super) fn before_the_turn_of(state: &mut GameState, whose: u8) {
    state.is_first_turn = false;
    state.active_player = PlayerId(1 - whose);
    state.step = Step::EndStep;
    state.priority_player = Some(PlayerId(1 - whose));
}

/// Each player passes in that end step and it ends (CR 500.2); the
/// cleanup step has nothing to do on a board here (514); the next turn
/// begins with its untap step, in which the player `whose` names untaps
/// their permanents (502.3) and what came under their control last turn
/// is no longer new (302.6); and the game comes to their upkeep (503.1)
/// and to the first thing the engine asks of anyone there. `expected` is
/// changed to that: the next turn, theirs, in its upkeep, each permanent
/// of theirs untapped and none of them new. A row whose card holds a
/// permanent down says so after.
pub(super) fn the_upkeep_begins(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, whose: u8) {
    play(state, registry, &Action::PassPriority);
    play(state, registry, &Action::PassPriority);
    assert!(state.step == Step::Cleanup);
    to_the_next_decision(state, registry);
    assert!(state.step == Step::Upkeep && state.active_player == PlayerId(whose));
    expected.turn += 1;
    expected.active = PlayerId(whose);
    expected.step = Step::Upkeep;
    expected.priority = Some(PlayerId(whose));
    for seen in expected.objects.iter_mut().flatten() {
        if seen.zone == Zone::Battlefield && seen.controller == PlayerId(whose) {
            seen.tapped = false;
            seen.sick = false;
        }
    }
}

/// The card on the battlefield under the player `whose` names, there
/// since before this turn.
pub(super) fn on_the_battlefield(state: &mut GameState, registry: &CardRegistry, card: CardId, whose: u8) -> ObjectId {
    let id = state.create_card(card, PlayerId(whose), Zone::Battlefield, registry);
    state.get_object_mut(id).expect("just created").summoning_sick = false;
    id
}

/// Nothing has triggered and nothing is asked: the stack is empty, the
/// active player has priority, and the whole game is as `expected`.
pub(super) fn nothing_has_triggered(state: &GameState, registry: &CardRegistry, expected: &Everything) {
    assert!(state.stack.is_empty() && state.awaiting_action.is_none() && state.priority_player == Some(state.active_player));
    assert!(the_same(&everything(state, registry), expected));
}

/// The trigger of `source` is on the stack with no target and nothing
/// else is, the whole game otherwise as `expected` (CR 603.3b).
pub(super) fn its_trigger_waits(state: &GameState, registry: &CardRegistry, source: ObjectId, expected: &mut Everything) {
    its_trigger_is_on_the_stack(state, source, None);
    expected.stack = 1;
    assert!(the_same(&everything(state, registry), expected));
    expected.stack = 0;
}

/// Each player passes and the trigger on the stack resolves as far as
/// the first thing it asks, if it asks anything: the stack is empty.
pub(super) fn its_trigger_resolves_as_far_as_it_asks(state: &mut GameState, registry: &CardRegistry) {
    let active = state.active_player;
    play(state, registry, &Action::PassPriority);
    assert!(state.priority_player == Some(PlayerId(1 - active.0)) && state.stack.len() == 1);
    play(state, registry, &Action::PassPriority);
    to_the_next_decision(state, registry);
    assert!(state.stack.is_empty());
}

/// The engine asks the player `asked` names a yes or a no of `source`
/// and nothing else, the whole game otherwise as `expected`; they answer
/// `yes`, and the engine comes to its next decision.
pub(super) fn answers_whether(state: &mut GameState, registry: &CardRegistry, source: ObjectId, asked: u8, yes: bool, expected: &mut Everything) {
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, source: of, choice: ResolutionChoiceKind::YesNo { source_card, .. } }) => {
            assert!(*player == PlayerId(asked) && *of == source && *source_card == source);
        }
        _ => panic!("the engine asks whether"),
    }
    expected.asked = true;
    assert!(the_same(&everything(state, registry), expected));
    expected.asked = false;
    let answer = Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(yes) };
    play(state, registry, &answer);
    std::mem::forget(answer);
    to_the_next_decision(state, registry);
}

/// The same ([`answers_whether`]), of a text that asks nothing after
/// its yes or no: nothing is asked, the stack is empty and priority is
/// the active player's.
pub(super) fn is_asked_whether(state: &mut GameState, registry: &CardRegistry, source: ObjectId, asked: u8, yes: bool, expected: &mut Everything) {
    answers_whether(state, registry, source, asked, yes, expected);
    assert!(state.awaiting_action.is_none() && state.stack.is_empty() && state.priority_player == Some(state.active_player));
}

/// What a card's text keeps from untapping.
#[derive(Clone, Copy, PartialEq)]
enum Held {
    /// "This creature doesn't untap during your untap step."
    Itself,
    /// "Enchanted creature doesn't untap during its controller's untap
    /// step.", the Aura under the creature's controller (`true`) or
    /// under the other player.
    WhatItEnchants(bool),
}

/// A permanent of the player `whose` names that the card's text keeps
/// from untapping, tapped, in the end step before their turn: the card
/// itself, or a 2/2 creature the card, an Aura, is attached to. Beside
/// it they control another tapped creature and a tapped Island, and the
/// other player controls a tapped creature. Each player passes, and
/// the turn ends and theirs begins.
///
/// In their upkeep the permanent is still tapped and their other
/// creature and their Island are untapped (CR 502.3: "Normally, all of
/// a player's permanents untap, but effects can keep one or more of a
/// player's permanents from untapping"); the other player's creature,
/// whose untap step it was not, is still tapped. Nothing triggered, the card has what the Oracle prints for
/// it, and nothing else of the game has changed but the turn.
fn does_not_untap((card, name, held, whose): (Box<dyn CardBehavior>, &'static str, Held, u8)) {
    let (mut registry, mut state, card) = board(card);
    let other = 1 - whose;
    let (held_down, permanent) = match held {
        Held::Itself => {
            let id = on_the_battlefield(&mut state, &registry, card, whose);
            (id, id)
        }
        Held::WhatItEnchants(yours) => {
            let creature = a_permanent(&mut state, &mut registry, Permanent::Creature, (whose, whose));
            let aura = on_the_battlefield(&mut state, &registry, card, if yours { whose } else { other });
            state.attach(aura, creature);
            (creature, aura)
        }
    };
    let beside = a_permanent(&mut state, &mut registry, Permanent::Creature, (whose, whose));
    let island = a_basic_land(&mut state, &mut registry, Basic::Island, whose);
    let theirs = a_permanent(&mut state, &mut registry, Permanent::Creature, (other, other));
    for id in [held_down, beside, island, theirs] {
        let o = state.get_object_mut(id).expect("just created");
        o.tapped = true;
        o.summoning_sick = false;
    }
    before_the_turn_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    the_upkeep_begins(&mut state, &registry, &mut expected, whose);

    expected.of(held_down).tapped = true;
    nothing_has_triggered(&state, &registry, &expected);
    assert!(state.get_object(held_down).expect("still an object").tapped);
    assert!(!state.get_object(beside).expect("still an object").tapped && !state.get_object(island).expect("still an object").tapped);
    assert!(state.get_object(theirs).expect("still an object").tapped);
    has_what_is_printed(&state, &registry, permanent, oracle::printed(name));
    std::mem::forget((registry, state));
}

through_the_stack! {
    galvanic_juggernaut_does_not_untap_in_the_first_players_untap_step: does_not_untap((Box::new(GalvanicJuggernaut), "Galvanic Juggernaut", Held::Itself, 0));
    galvanic_juggernaut_does_not_untap_in_the_second_players_untap_step: does_not_untap((Box::new(GalvanicJuggernaut), "Galvanic Juggernaut", Held::Itself, 1));
    grimgrin_does_not_untap_in_the_first_players_untap_step: does_not_untap((Box::new(GrimgrinCorpseBorn), "Grimgrin, Corpse-Born", Held::Itself, 0));
    grimgrin_does_not_untap_in_the_second_players_untap_step: does_not_untap((Box::new(GrimgrinCorpseBorn), "Grimgrin, Corpse-Born", Held::Itself, 1));
    claustrophobia_keeps_the_other_players_creature_from_untapping_in_the_first_players_untap_step: does_not_untap((Box::new(Claustrophobia), "Claustrophobia", Held::WhatItEnchants(false), 0));
    claustrophobia_keeps_the_other_players_creature_from_untapping_in_the_second_players_untap_step: does_not_untap((Box::new(Claustrophobia), "Claustrophobia", Held::WhatItEnchants(false), 1));
    claustrophobia_keeps_its_controllers_own_creature_from_untapping_in_the_first_players_untap_step: does_not_untap((Box::new(Claustrophobia), "Claustrophobia", Held::WhatItEnchants(true), 0));
    claustrophobia_keeps_its_controllers_own_creature_from_untapping_in_the_second_players_untap_step: does_not_untap((Box::new(Claustrophobia), "Claustrophobia", Held::WhatItEnchants(true), 1));
}

/// Claustrophobia, "Enchant creature" and "When this Aura enters, tap
/// enchanted creature.", cast by `cast` for the cost the Oracle prints
/// at a 2/2 creature of the player `controller` names, untapped or
/// `tapped` already, with a second creature of theirs beside it.
///
/// It resolves onto the battlefield attached to that creature (CR
/// 608.3c) as the Oracle prints it, the creature still as it was, and
/// its ability has triggered and is on the stack with no target
/// (603.3b). Each player passes and it resolves: the creature is tapped
/// (701.26a), and one tapped already is as it was. The second creature
/// is untouched, and nothing else of the game has changed but the mana
/// spent.
fn claustrophobia((cast, controller, tapped): (Cast, u8, bool)) {
    let (mut registry, mut state, card) = board(Box::new(Claustrophobia));
    let creature = a_permanent(&mut state, &mut registry, Permanent::Creature, (controller, controller));
    a_permanent(&mut state, &mut registry, Permanent::Creature, (controller, controller));
    state.get_object_mut(creature).expect("just created").tapped = tapped;
    let aura = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);

    is_cast_at_and_resolves(&mut state, &registry, aura, vec![Target::Object(creature)]);

    let printed = oracle::printed("Claustrophobia");
    is_there_as_printed(&state, &registry, aura, printed, PlayerId(cast.by));
    *expected.of(aura) = printed.on_the_battlefield(*expected.of(aura), 0);
    expected.of(aura).attached_to = Some(creature);
    expected.players[usize::from(cast.by)].mana = 0;
    its_trigger_waits(&state, &registry, aura, &mut expected);

    its_trigger_resolves(&mut state, &registry, aura, None);

    expected.of(creature).tapped = true;
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    claustrophobia_cast_by_the_first_player_taps_the_other_players_creature: claustrophobia((FIRST, 1, false));
    claustrophobia_cast_by_the_second_player_taps_the_other_players_creature: claustrophobia((SECOND, 0, false));
    claustrophobia_taps_its_casters_own_creature: claustrophobia((FIRST, 0, false));
    claustrophobia_leaves_a_tapped_creature_tapped: claustrophobia((FIRST, 1, true));
}

/// Angel of Flight Alabaster, "At the beginning of your upkeep, return
/// target Spirit card from your graveyard to your hand.", on the
/// battlefield under the player `whose` names, in whose graveyard are a
/// creature card that is no Spirit and then `spirits` Spirit cards; the
/// other player's graveyard has a Spirit card too. The turn before ends
/// and an upkeep begins: its controller's, or the other player's.
///
/// In the other player's upkeep nothing triggers. In its controller's,
/// with no Spirit card in their graveyard the ability has no legal
/// target and is not put on the stack (CR 603.3d); with one, it is on
/// the stack aimed at that card, nothing asked; with two the engine
/// asks which of the two, and no other card, and is answered the
/// first. Each player passes and it resolves: that card is in its
/// owner's hand and the cards put into the graveyard after it are each
/// a place lower. Nothing else of the game has changed but the turn.
fn angel_of_flight_alabaster((spirits, whose, in_its_controllers_upkeep): (usize, u8, bool)) {
    let (mut registry, mut state, card) = board(Box::new(AngelOfFlightAlabaster));
    let angel = on_the_battlefield(&mut state, &registry, card, whose);
    in_the_graveyard(&mut state, &mut registry, A_CREATURE, whose);
    let mut cards = [angel; 2];
    for card in cards.iter_mut().take(spirits) {
        *card = in_the_graveyard(&mut state, &mut registry, A_SPIRIT, whose);
    }
    in_the_graveyard(&mut state, &mut registry, A_SPIRIT, 1 - whose);
    let upkeep_of = if in_its_controllers_upkeep { whose } else { 1 - whose };
    before_the_turn_of(&mut state, upkeep_of);
    let mut expected = everything(&state, &registry);

    the_upkeep_begins(&mut state, &registry, &mut expected, upkeep_of);

    if !in_its_controllers_upkeep || spirits == 0 {
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    }
    let target = cards[0];
    if spirits > 1 {
        expected.asked = true;
        assert!(the_same(&everything(&state, &registry), &expected));
        expected.asked = false;
        its_trigger_is_aimed(&mut state, &registry, angel, &cards[..spirits], &[], Target::Object(target));
    }
    its_trigger_is_on_the_stack(&state, angel, Some(Target::Object(target)));
    expected.stack = 1;
    assert!(the_same(&everything(&state, &registry), &expected));
    expected.stack = 0;

    its_trigger_resolves(&mut state, &registry, angel, None);

    expected.goes_to(target, Zone::Hand);
    expected.leaves_the_graveyard(target, whose);
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    angel_of_flight_alabaster_returns_the_one_spirit_card_in_the_first_players_upkeep: angel_of_flight_alabaster((1, 0, true));
    angel_of_flight_alabaster_returns_the_one_spirit_card_in_the_second_players_upkeep: angel_of_flight_alabaster((1, 1, true));
    angel_of_flight_alabaster_returns_the_spirit_card_chosen_of_two: angel_of_flight_alabaster((2, 0, true));
    angel_of_flight_alabaster_with_no_spirit_card_in_its_controllers_graveyard_does_not_trigger: angel_of_flight_alabaster((0, 0, true));
    angel_of_flight_alabaster_does_not_trigger_in_the_other_players_upkeep: angel_of_flight_alabaster((1, 0, false));
}

/// Bloodgift Demon, "At the beginning of your upkeep, target player
/// draws a card and loses 1 life.", on the battlefield under the player
/// `whose` names, each player with a library of two cards. The turn
/// before ends and an upkeep begins: its controller's, or the other
/// player's.
///
/// In the other player's upkeep nothing triggers. In its controller's
/// the engine asks them which player, offering the two players and
/// nothing else, and is answered the player `at` names; the ability is
/// on the stack aimed at that player; each player passes and it
/// resolves: that player has drawn the top card of their library (CR
/// 121.1) and has a life less (119.3). The other library and life total
/// are as they were, and nothing else of the game has changed but the
/// turn.
fn bloodgift_demon((whose, at, in_its_controllers_upkeep): (u8, u8, bool)) {
    let (mut registry, mut state, card) = board(Box::new(BloodgiftDemon));
    let demon = on_the_battlefield(&mut state, &registry, card, whose);
    a_library(&mut state, &mut registry, 0, 2);
    a_library(&mut state, &mut registry, 1, 2);
    let upkeep_of = if in_its_controllers_upkeep { whose } else { 1 - whose };
    before_the_turn_of(&mut state, upkeep_of);
    let mut expected = everything(&state, &registry);

    the_upkeep_begins(&mut state, &registry, &mut expected, upkeep_of);

    if !in_its_controllers_upkeep {
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    }
    expected.asked = true;
    assert!(the_same(&everything(&state, &registry), &expected));
    expected.asked = false;
    its_trigger_is_aimed(&mut state, &registry, demon, &[], &[PlayerId(0), PlayerId(1)], Target::Player(PlayerId(at)));
    its_trigger_is_on_the_stack(&state, demon, Some(Target::Player(PlayerId(at))));
    expected.stack = 1;
    assert!(the_same(&everything(&state, &registry), &expected));
    expected.stack = 0;

    its_trigger_resolves(&mut state, &registry, demon, None);

    expected.takes_the_top_card(at, Zone::Hand);
    expected.players[usize::from(at)].life -= 1;
    assert!(the_same(&everything(&state, &registry), &expected));
    assert!(!state.players[0].lost && !state.players[1].lost);
    std::mem::forget((registry, state));
}

through_the_stack! {
    bloodgift_demon_has_its_controller_draw_and_lose_a_life: bloodgift_demon((0, 0, true));
    bloodgift_demon_has_the_other_player_draw_and_lose_a_life: bloodgift_demon((0, 1, true));
    bloodgift_demon_of_the_second_player_has_the_first_draw_and_lose_a_life: bloodgift_demon((1, 0, true));
    bloodgift_demon_of_the_second_player_has_its_controller_draw_and_lose_a_life: bloodgift_demon((1, 1, true));
    bloodgift_demon_does_not_trigger_in_the_other_players_upkeep: bloodgift_demon((0, 0, false));
}

/// Charmbreaker Devils, "At the beginning of your upkeep, return an
/// instant or sorcery card at random from your graveyard to your
/// hand.", on the battlefield under the player `whose` names, in whose
/// graveyard are a creature card and then, of an instant card and a
/// sorcery card, the first `cards`; the other player's graveyard has an
/// instant card. The turn before ends and an upkeep begins: its
/// controller's, or the other player's.
///
/// In the other player's upkeep nothing triggers. In its controller's
/// the ability is on the stack with no target, whatever is in the
/// graveyard; each player passes and it resolves. With no instant or
/// sorcery card there, nothing is returned; with one, that card is in
/// its owner's hand; with the two, exactly one of them is, whichever
/// the engine drew. The creature card and the other player's instant
/// card are where they were, and nothing else of the game has changed
/// but the turn.
fn charmbreaker_devils((cards, whose, in_its_controllers_upkeep): (usize, u8, bool)) {
    let (mut registry, mut state, card) = board(Box::new(CharmbreakerDevils));
    let devils = on_the_battlefield(&mut state, &registry, card, whose);
    in_the_graveyard(&mut state, &mut registry, A_CREATURE, whose);
    let mut there = [devils; 2];
    for (slot, card) in there.iter_mut().zip([AN_INSTANT_CARD, A_SORCERY_CARD]).take(cards) {
        *slot = in_the_graveyard(&mut state, &mut registry, card, whose);
    }
    in_the_graveyard(&mut state, &mut registry, AN_INSTANT_CARD, 1 - whose);
    let upkeep_of = if in_its_controllers_upkeep { whose } else { 1 - whose };
    before_the_turn_of(&mut state, upkeep_of);
    let mut expected = everything(&state, &registry);

    the_upkeep_begins(&mut state, &registry, &mut expected, upkeep_of);

    if !in_its_controllers_upkeep {
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    }
    its_trigger_waits(&state, &registry, devils, &mut expected);

    its_trigger_resolves(&mut state, &registry, devils, None);

    let mut returned = 0;
    for id in &there[..cards] {
        if state.get_object(*id).expect("still an object").zone == Zone::Hand {
            returned += 1;
            expected.goes_to(*id, Zone::Hand);
            expected.leaves_the_graveyard(*id, whose);
        }
    }
    assert!(returned == cards.min(1));
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    charmbreaker_devils_returns_the_one_instant_card_in_the_first_players_upkeep: charmbreaker_devils((1, 0, true));
    charmbreaker_devils_returns_the_one_instant_card_in_the_second_players_upkeep: charmbreaker_devils((1, 1, true));
    charmbreaker_devils_returns_one_of_an_instant_and_a_sorcery_card: charmbreaker_devils((2, 0, true));
    charmbreaker_devils_with_only_a_creature_card_in_the_graveyard_returns_nothing: charmbreaker_devils((0, 0, true));
    charmbreaker_devils_does_not_trigger_in_the_other_players_upkeep: charmbreaker_devils((1, 0, false));
}

/// Cloistered Youth, "At the beginning of your upkeep, you may
/// transform this creature.", on the battlefield under the player
/// `whose` names, front face up. The turn before ends and an upkeep
/// begins: its controller's, where they answer `transforms`, or with
/// `None` the other player's.
///
/// In the other player's upkeep nothing triggers. In its controller's
/// the ability is on the stack with no target; each player passes, and
/// as it resolves the engine asks its controller a yes or a no. A yes
/// transforms it (CR 701.27a): the same permanent is Unholy Fiend as
/// the Oracle prints that face, untapped where it was. A no leaves it
/// Cloistered Youth as the Oracle prints it. Nothing else of the game
/// has changed but the turn.
fn cloistered_youth((whose, transforms): (u8, Option<bool>)) {
    let (registry, mut state, card) = board(Box::new(CloisteredYouth));
    let youth = on_the_battlefield(&mut state, &registry, card, whose);
    let upkeep_of = if transforms.is_some() { whose } else { 1 - whose };
    before_the_turn_of(&mut state, upkeep_of);
    let mut expected = everything(&state, &registry);

    the_upkeep_begins(&mut state, &registry, &mut expected, upkeep_of);

    let Some(transforms) = transforms else {
        nothing_has_triggered(&state, &registry, &expected);
        has_what_is_printed(&state, &registry, youth, oracle::printed("Cloistered Youth"));
        std::mem::forget((registry, state));
        return;
    };
    its_trigger_waits(&state, &registry, youth, &mut expected);
    its_trigger_resolves_as_far_as_it_asks(&mut state, &registry);
    is_asked_whether(&mut state, &registry, youth, whose, transforms, &mut expected);

    let face = oracle::printed(if transforms { "Unholy Fiend" } else { "Cloistered Youth" });
    has_what_is_printed(&state, &registry, youth, face);
    let seen = expected.of(youth);
    seen.transformed = transforms;
    (seen.power_now, seen.toughness_now) = (face.power, face.toughness);
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    cloistered_youth_of_the_first_player_transforms_when_they_say_so: cloistered_youth((0, Some(true)));
    cloistered_youth_of_the_second_player_transforms_when_they_say_so: cloistered_youth((1, Some(true)));
    cloistered_youth_stays_as_it_is_when_its_controller_says_no: cloistered_youth((0, Some(false)));
    cloistered_youth_does_not_trigger_in_the_other_players_upkeep: cloistered_youth((0, None));
}

/// A Curse on the battlefield under the player who is not `cursed`,
/// attached to the player `cursed` names, as it is once it has resolved
/// (CR 608.3c), there since before this turn.
pub(super) fn a_curse_on(state: &mut GameState, registry: &CardRegistry, card: CardId, cursed: u8) -> ObjectId {
    let curse = on_the_battlefield(state, registry, card, 1 - cursed);
    state.get_object_mut(curse).expect("just created").attached_to_player = Some(PlayerId(cursed));
    curse
}

/// Curse of Oblivion, "At the beginning of enchanted player's upkeep,
/// that player exiles two cards from their graveyard.", attached to the
/// player `cursed` names, in whose graveyard are `cards` cards; the
/// other player, who controls the Curse, has two cards in theirs. The
/// turn before ends and an upkeep begins: the enchanted player's, or
/// the other player's.
///
/// In the upkeep of the player who controls the Curse nothing triggers.
/// In the enchanted player's the ability is on the stack with no
/// target; each player passes and it resolves. With three cards in
/// their graveyard the engine asks the enchanted player, not the
/// Curse's controller, for exactly two of the three, and is answered
/// the first and the last: those are in exile and the one between them
/// is the graveyard. With two or one, they are exiled unasked; with
/// none nothing is done. The other player's graveyard is as it was,
/// and nothing else of the game has changed but the turn.
fn curse_of_oblivion((cards, cursed, in_the_enchanted_players_upkeep): (usize, u8, bool)) {
    let (mut registry, mut state, card) = board(Box::new(CurseOfOblivion));
    let curse = a_curse_on(&mut state, &registry, card, cursed);
    let mut there = [curse; 3];
    for (i, slot) in there.iter_mut().enumerate().take(cards) {
        *slot = a_card_in(&mut state, &mut registry, cursed, Zone::Graveyard, i != 1);
    }
    a_card_in(&mut state, &mut registry, 1 - cursed, Zone::Graveyard, true);
    a_card_in(&mut state, &mut registry, 1 - cursed, Zone::Graveyard, false);
    let upkeep_of = if in_the_enchanted_players_upkeep { cursed } else { 1 - cursed };
    before_the_turn_of(&mut state, upkeep_of);
    let mut expected = everything(&state, &registry);

    the_upkeep_begins(&mut state, &registry, &mut expected, upkeep_of);

    if !in_the_enchanted_players_upkeep {
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    }
    its_trigger_waits(&state, &registry, curse, &mut expected);
    its_trigger_resolves_as_far_as_it_asks(&mut state, &registry);

    if cards == 3 {
        match &state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseObjectSet { options, min, max, .. } }) => {
                assert!(*player == PlayerId(cursed) && *source == curse && *min == 2 && *max == 2);
                assert!(options.len() == 3 && options.contains(&there[0]) && options.contains(&there[1]) && options.contains(&there[2]));
            }
            _ => panic!("the engine asks the enchanted player which two"),
        }
        expected.asked = true;
        assert!(the_same(&everything(&state, &registry), &expected));
        expected.asked = false;
        let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenObjectSet(vec![there[0], there[2]]) };
        play(&mut state, &registry, &answer);
        std::mem::forget(answer);
        to_the_next_decision(&mut state, &registry);
    }
    assert!(state.awaiting_action.is_none() && state.stack.is_empty() && state.priority_player == Some(PlayerId(cursed)));
    for (i, id) in there.iter().enumerate().take(cards) {
        if cards < 3 || i != 1 {
            expected.goes_to(*id, Zone::Exile);
            expected.leaves_the_graveyard(*id, cursed);
        }
    }
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    curse_of_oblivion_has_the_first_player_exile_the_two_cards_they_choose_of_three: curse_of_oblivion((3, 0, true));
    curse_of_oblivion_has_the_second_player_exile_the_two_cards_they_choose_of_three: curse_of_oblivion((3, 1, true));
    curse_of_oblivion_exiles_the_only_two_cards_unasked: curse_of_oblivion((2, 0, true));
    curse_of_oblivion_exiles_the_only_card: curse_of_oblivion((1, 0, true));
    curse_of_oblivion_does_nothing_to_an_empty_graveyard: curse_of_oblivion((0, 0, true));
    curse_of_oblivion_does_not_trigger_in_its_controllers_upkeep: curse_of_oblivion((3, 0, false));
}

/// Curse of the Bloody Tome, "At the beginning of enchanted player's
/// upkeep, that player mills two cards.", attached to the player
/// `cursed` names, whose library has `cards` cards; the other player,
/// who controls the Curse, has a library of two. The turn before ends
/// and an upkeep begins: the enchanted player's, or the other player's.
///
/// In the upkeep of the player who controls the Curse nothing triggers.
/// In the enchanted player's the ability is on the stack with no
/// target; each player passes and it resolves: the top two cards of
/// their library, or the one there is, are in their graveyard, top
/// first (CR 701.17a), and a player with no card to mill has not lost
/// for it (701.17b). The other player's library is as it was, and
/// nothing else of the game has changed but the turn.
fn curse_of_the_bloody_tome((cards, cursed, in_the_enchanted_players_upkeep): (usize, u8, bool)) {
    let (mut registry, mut state, card) = board(Box::new(CurseOfTheBloodyTome));
    let curse = a_curse_on(&mut state, &registry, card, cursed);
    a_library(&mut state, &mut registry, cursed, cards);
    a_library(&mut state, &mut registry, 1 - cursed, 2);
    let upkeep_of = if in_the_enchanted_players_upkeep { cursed } else { 1 - cursed };
    before_the_turn_of(&mut state, upkeep_of);
    let mut expected = everything(&state, &registry);

    the_upkeep_begins(&mut state, &registry, &mut expected, upkeep_of);

    if !in_the_enchanted_players_upkeep {
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    }
    its_trigger_waits(&state, &registry, curse, &mut expected);

    its_trigger_resolves(&mut state, &registry, curse, None);

    for _ in 0..cards.min(2) {
        expected.takes_the_top_card(cursed, Zone::Graveyard);
    }
    assert!(the_same(&everything(&state, &registry), &expected));
    assert!(!state.players[usize::from(cursed)].has_drawn_from_empty && !state.players[usize::from(cursed)].lost);
    std::mem::forget((registry, state));
}

through_the_stack! {
    curse_of_the_bloody_tome_has_the_first_player_mill_two_of_three: curse_of_the_bloody_tome((3, 0, true));
    curse_of_the_bloody_tome_has_the_second_player_mill_two_of_three: curse_of_the_bloody_tome((3, 1, true));
    curse_of_the_bloody_tome_mills_the_one_card_there_is: curse_of_the_bloody_tome((1, 0, true));
    curse_of_the_bloody_tome_mills_nothing_from_an_empty_library: curse_of_the_bloody_tome((0, 0, true));
    curse_of_the_bloody_tome_does_not_trigger_in_its_controllers_upkeep: curse_of_the_bloody_tome((3, 0, false));
}

/// What Curse of the Pierced Heart finds and is aimed at.
#[derive(Clone, Copy, PartialEq)]
enum Pierced {
    /// The enchanted player controls no planeswalker.
    ThePlayer,
    /// They control one, and the Curse's controller names the player.
    ThePlayerOverTheirPlaneswalker,
    /// They control one, and the Curse's controller names it.
    TheirPlaneswalker,
    /// The upkeep of the player who controls the Curse.
    NotInItsControllersUpkeep,
}

/// Curse of the Pierced Heart, "At the beginning of enchanted player's
/// upkeep, this Aura deals 1 damage to that player or a planeswalker
/// that player controls.", attached to the player `cursed` names. The
/// other player, who controls the Curse, controls a planeswalker with
/// three loyalty counters; for the rows that say so the enchanted
/// player controls one too. The turn before ends and an upkeep begins.
///
/// In the upkeep of the player who controls the Curse nothing triggers.
/// In the enchanted player's the ability is on the stack with no
/// target; each player passes and it resolves. With no planeswalker of
/// the enchanted player's it deals 1 damage to that player, unasked:
/// they have a life less (CR 120.3a). With one, the engine asks the
/// Curse's controller which, offering that player and that planeswalker
/// and not their own: named, the player has a life less, or the
/// planeswalker a loyalty counter less (120.3c). The Curse controller's
/// own planeswalker and life are as they were, and nothing else of the
/// game has changed but the turn.
fn curse_of_the_pierced_heart((how, cursed): (Pierced, u8)) {
    let (mut registry, mut state, card) = board(Box::new(CurseOfThePiercedHeart));
    let curse = a_curse_on(&mut state, &registry, card, cursed);
    a_permanent(&mut state, &mut registry, Permanent::Planeswalker, (1 - cursed, 1 - cursed));
    let theirs = matches!(how, Pierced::ThePlayerOverTheirPlaneswalker | Pierced::TheirPlaneswalker)
        .then(|| a_permanent(&mut state, &mut registry, Permanent::Planeswalker, (cursed, cursed)));
    let upkeep_of = if how == Pierced::NotInItsControllersUpkeep { 1 - cursed } else { cursed };
    before_the_turn_of(&mut state, upkeep_of);
    let mut expected = everything(&state, &registry);

    the_upkeep_begins(&mut state, &registry, &mut expected, upkeep_of);

    if how == Pierced::NotInItsControllersUpkeep {
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    }
    its_trigger_waits(&state, &registry, curse, &mut expected);
    its_trigger_resolves_as_far_as_it_asks(&mut state, &registry);

    if let Some(planeswalker) = theirs {
        match &state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseTarget { options, optional, effect, .. } }) => {
                assert!(*player == PlayerId(1 - cursed) && *source == curse && !*optional);
                assert!(matches!(effect, PendingEffect::DealDamage { amount: 1, source_id } if *source_id == curse));
                assert!(options.len() == 2 && options.contains(&Target::Player(PlayerId(cursed))) && options.contains(&Target::Object(planeswalker)));
            }
            _ => panic!("the engine asks the Curse's controller which"),
        }
        expected.asked = true;
        assert!(the_same(&everything(&state, &registry), &expected));
        expected.asked = false;
        let named = if how == Pierced::TheirPlaneswalker { Target::Object(planeswalker) } else { Target::Player(PlayerId(cursed)) };
        let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(named)) };
        play(&mut state, &registry, &answer);
        std::mem::forget(answer);
        to_the_next_decision(&mut state, &registry);
    }
    assert!(state.awaiting_action.is_none() && state.stack.is_empty() && state.priority_player == Some(PlayerId(cursed)));
    match (how, theirs) {
        (Pierced::TheirPlaneswalker, Some(planeswalker)) => expected.of(planeswalker).counters -= 1,
        _ => expected.players[usize::from(cursed)].life -= 1,
    }
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    curse_of_the_pierced_heart_deals_one_damage_to_the_first_player: curse_of_the_pierced_heart((Pierced::ThePlayer, 0));
    curse_of_the_pierced_heart_deals_one_damage_to_the_second_player: curse_of_the_pierced_heart((Pierced::ThePlayer, 1));
    curse_of_the_pierced_heart_deals_one_damage_to_the_player_named_over_their_planeswalker: curse_of_the_pierced_heart((Pierced::ThePlayerOverTheirPlaneswalker, 0));
    curse_of_the_pierced_heart_deals_one_damage_to_the_planeswalker_named: curse_of_the_pierced_heart((Pierced::TheirPlaneswalker, 0));
    curse_of_the_pierced_heart_deals_one_damage_to_the_second_players_planeswalker_named: curse_of_the_pierced_heart((Pierced::TheirPlaneswalker, 1));
    curse_of_the_pierced_heart_does_not_trigger_in_its_controllers_upkeep: curse_of_the_pierced_heart((Pierced::NotInItsControllersUpkeep, 0));
}

/// The top card of the library of Delver of Secrets' controller.
#[derive(Clone, Copy, PartialEq)]
enum Top {
    AnInstant,
    ASorcery,
    ACreature,
    /// The library is empty.
    Nothing,
}

/// Delver of Secrets, "At the beginning of your upkeep, look at the top
/// card of your library. You may reveal that card. If an instant or
/// sorcery card is revealed this way, transform this creature.", on
/// the battlefield under the player `whose` names, the top card of
/// whose library is `top` with a creature card under it. The turn
/// before ends and an upkeep begins: its controller's, where they
/// answer `reveals`, or with `None` the other player's.
///
/// In the other player's upkeep nothing triggers. In its controller's
/// the ability is on the stack with no target; each player passes, and
/// as it resolves the engine asks its controller whether to reveal the
/// card, unless the library is empty and there is none to look at. An
/// instant or a sorcery card revealed transforms it (CR 701.27a): the
/// same permanent is Insectile Aberration as the Oracle prints that
/// face. A creature card revealed, or a card not revealed, leaves it
/// Delver of Secrets. The library is as it was whatever the answer:
/// the card was looked at, not drawn. Nothing else of the game has
/// changed but the turn.
fn delver_of_secrets((top, whose, reveals): (Top, u8, Option<bool>)) {
    let (mut registry, mut state, card) = board(Box::new(DelverOfSecrets));
    let delver = on_the_battlefield(&mut state, &registry, card, whose);
    if top != Top::Nothing {
        let top_card = match top {
            Top::AnInstant => AN_INSTANT_CARD,
            Top::ASorcery => A_SORCERY_CARD,
            _ => A_CREATURE,
        };
        let id = a_card_of(&mut state, &mut registry, top_card, whose, Zone::Library);
        if whose == 0 {
            state.players[0].library_order.push(id);
        } else {
            state.players[1].library_order.push(id);
        }
        a_library(&mut state, &mut registry, whose, 1);
    }
    let upkeep_of = if reveals.is_some() { whose } else { 1 - whose };
    before_the_turn_of(&mut state, upkeep_of);
    let mut expected = everything(&state, &registry);

    the_upkeep_begins(&mut state, &registry, &mut expected, upkeep_of);

    let Some(reveals) = reveals else {
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    };
    its_trigger_waits(&state, &registry, delver, &mut expected);
    its_trigger_resolves_as_far_as_it_asks(&mut state, &registry);
    if top != Top::Nothing {
        is_asked_whether(&mut state, &registry, delver, whose, reveals, &mut expected);
    }
    assert!(state.awaiting_action.is_none() && state.stack.is_empty() && state.priority_player == Some(PlayerId(whose)));

    let transforms = reveals && matches!(top, Top::AnInstant | Top::ASorcery);
    let face = oracle::printed(if transforms { "Insectile Aberration" } else { "Delver of Secrets" });
    has_what_is_printed(&state, &registry, delver, face);
    let seen = expected.of(delver);
    seen.transformed = transforms;
    (seen.power_now, seen.toughness_now) = (face.power, face.toughness);
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    delver_of_secrets_of_the_first_player_transforms_when_an_instant_card_is_revealed: delver_of_secrets((Top::AnInstant, 0, Some(true)));
    delver_of_secrets_of_the_second_player_transforms_when_an_instant_card_is_revealed: delver_of_secrets((Top::AnInstant, 1, Some(true)));
    delver_of_secrets_transforms_when_a_sorcery_card_is_revealed: delver_of_secrets((Top::ASorcery, 0, Some(true)));
    delver_of_secrets_does_not_transform_when_a_creature_card_is_revealed: delver_of_secrets((Top::ACreature, 0, Some(true)));
    delver_of_secrets_does_not_transform_when_an_instant_card_is_not_revealed: delver_of_secrets((Top::AnInstant, 0, Some(false)));
    delver_of_secrets_with_an_empty_library_is_not_asked: delver_of_secrets((Top::Nothing, 0, Some(true)));
    delver_of_secrets_does_not_trigger_in_the_other_players_upkeep: delver_of_secrets((Top::AnInstant, 0, None));
}

/// Endless Ranks of the Dead, "At the beginning of your upkeep, create
/// X 2/2 black Zombie creature tokens, where X is half the number of
/// Zombies you control, rounded down.", on the battlefield under the
/// player `whose` names, who controls `zombies` Zombie creatures and a
/// creature that is no Zombie; the other player controls two Zombies.
/// The turn before ends and an upkeep begins: its controller's, or the
/// other player's.
///
/// In the other player's upkeep nothing triggers. In its controller's
/// the ability is on the stack with no target, however many Zombies
/// there are; each player passes and it resolves: half as many new
/// permanents as its controller has Zombies, rounded down, each a
/// token, a 2/2 black Zombie creature under its controller (CR 111.1,
/// 111.2), and no other. The other player's Zombies count for nothing.
/// Nothing else of the game has changed but the turn.
fn endless_ranks_of_the_dead((zombies, whose, in_its_controllers_upkeep): (usize, u8, bool)) {
    let (mut registry, mut state, card) = board(Box::new(EndlessRanksOfTheDead));
    let ranks = on_the_battlefield(&mut state, &registry, card, whose);
    for _ in 0..zombies {
        let id = a_card_of(&mut state, &mut registry, A_ZOMBIE, whose, Zone::Battlefield);
        state.get_object_mut(id).expect("just created").summoning_sick = false;
    }
    a_permanent(&mut state, &mut registry, Permanent::Creature, (whose, whose));
    a_permanent(&mut state, &mut registry, Permanent::Zombie, (1 - whose, 1 - whose));
    let last = a_permanent(&mut state, &mut registry, Permanent::Zombie, (1 - whose, 1 - whose));
    let objects = state.objects.len();
    let upkeep_of = if in_its_controllers_upkeep { whose } else { 1 - whose };
    before_the_turn_of(&mut state, upkeep_of);
    let mut expected = everything(&state, &registry);

    the_upkeep_begins(&mut state, &registry, &mut expected, upkeep_of);

    if !in_its_controllers_upkeep {
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    }
    its_trigger_waits(&state, &registry, ranks, &mut expected);

    its_trigger_resolves(&mut state, &registry, ranks, None);

    let tokens = zombies / 2;
    assert!(state.objects.len() == objects + tokens);
    for k in 1..=tokens {
        let id = ObjectId(last.0 + u64::try_from(k).expect("a few"));
        expected.is_a_new_token(id, whose, (2, 2));
        let t = state.get_object(id).expect("made");
        assert!(t.is_token && t.owner == PlayerId(whose) && state.is_creature(id, &registry));
        assert!(t.colors == [crate::types::Color::Black] && t.subtypes.len() == 1 && t.subtypes[0] == "Zombie");
        for keyword in Keyword::ALL {
            assert!(!state.has_keyword(id, keyword, &registry));
        }
    }
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    endless_ranks_of_the_dead_makes_one_zombie_for_the_first_players_two: endless_ranks_of_the_dead((2, 0, true));
    endless_ranks_of_the_dead_makes_one_zombie_for_the_second_players_two: endless_ranks_of_the_dead((2, 1, true));
    endless_ranks_of_the_dead_makes_one_zombie_for_three: endless_ranks_of_the_dead((3, 0, true));
    endless_ranks_of_the_dead_makes_two_zombies_for_four: endless_ranks_of_the_dead((4, 0, true));
    endless_ranks_of_the_dead_makes_none_for_one_zombie: endless_ranks_of_the_dead((1, 0, true));
    endless_ranks_of_the_dead_makes_none_for_no_zombie: endless_ranks_of_the_dead((0, 0, true));
    endless_ranks_of_the_dead_does_not_trigger_in_the_other_players_upkeep: endless_ranks_of_the_dead((4, 0, false));
}

/// How the controller of Screeching Bat answers its upkeep.
#[derive(Clone, Copy, PartialEq)]
enum Bat {
    Pays,
    DoesNotPay,
    /// They control three Swamps and not four.
    CannotPay,
    /// The upkeep of the other player.
    NotInItsControllersUpkeep,
}

/// Screeching Bat, and on its other face Stalking Vampire, each "At the
/// beginning of your upkeep, you may pay {2}{B}{B}. If you do,
/// transform this creature.", on the battlefield under the player
/// `whose` names with that face up, beside four Swamps of theirs, the
/// pool's own card, tapped since their last turn (three for the row
/// that cannot pay). The turn before ends and an upkeep begins.
///
/// In the other player's upkeep nothing triggers. In its controller's
/// the Swamps have untapped and the ability is on the stack with no
/// target; each player passes, and as it resolves the engine asks its
/// controller whether to pay. A yes taps the four Swamps for it (CR
/// 605.3a), leaves no mana over, and transforms the creature
/// (701.27a): the same permanent has the other face as the Oracle
/// prints it. A no taps nothing and leaves it the face it was. With
/// three Swamps they cannot pay and are not asked. Nothing else of the
/// game has changed but the turn.
fn screeching_bat((on_its_back, how, whose): (bool, Bat, u8)) {
    let (mut registry, mut state, card) = board(Box::new(ScreechingBat));
    let bat = on_the_battlefield(&mut state, &registry, card, whose);
    state.get_object_mut(bat).expect("just created").is_transformed = on_its_back;
    let mut swamps = [bat; 4];
    let lands = if how == Bat::CannotPay { 3 } else { 4 };
    for swamp in swamps.iter_mut().take(lands) {
        *swamp = a_basic_land(&mut state, &mut registry, Basic::Swamp, whose);
        let o = state.get_object_mut(*swamp).expect("just created");
        o.tapped = true;
        o.summoning_sick = false;
    }
    let upkeep_of = if how == Bat::NotInItsControllersUpkeep { 1 - whose } else { whose };
    before_the_turn_of(&mut state, upkeep_of);
    let mut expected = everything(&state, &registry);
    let (front, back) = (oracle::printed("Screeching Bat"), oracle::printed("Stalking Vampire"));
    let was = if on_its_back { back } else { front };

    the_upkeep_begins(&mut state, &registry, &mut expected, upkeep_of);

    if how == Bat::NotInItsControllersUpkeep {
        nothing_has_triggered(&state, &registry, &expected);
        has_what_is_printed(&state, &registry, bat, was);
        std::mem::forget((registry, state));
        return;
    }
    its_trigger_waits(&state, &registry, bat, &mut expected);
    its_trigger_resolves_as_far_as_it_asks(&mut state, &registry);
    if how != Bat::CannotPay {
        is_asked_whether(&mut state, &registry, bat, whose, how == Bat::Pays, &mut expected);
    }
    assert!(state.awaiting_action.is_none() && state.stack.is_empty() && state.priority_player == Some(PlayerId(whose)));

    let is = if (how == Bat::Pays) != on_its_back { back } else { front };
    has_what_is_printed(&state, &registry, bat, is);
    if how == Bat::Pays {
        for swamp in &swamps {
            expected.of(*swamp).tapped = true;
        }
        let seen = expected.of(bat);
        seen.transformed = !on_its_back;
        (seen.power_now, seen.toughness_now) = (is.power, is.toughness);
    }
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    screeching_bat_of_the_first_player_transforms_when_they_pay: screeching_bat((false, Bat::Pays, 0));
    screeching_bat_of_the_second_player_transforms_when_they_pay: screeching_bat((false, Bat::Pays, 1));
    screeching_bat_stays_as_it_is_when_its_controller_does_not_pay: screeching_bat((false, Bat::DoesNotPay, 0));
    screeching_bat_with_three_swamps_is_not_asked: screeching_bat((false, Bat::CannotPay, 0));
    screeching_bat_does_not_trigger_in_the_other_players_upkeep: screeching_bat((false, Bat::NotInItsControllersUpkeep, 0));
    stalking_vampire_of_the_first_player_transforms_when_they_pay: screeching_bat((true, Bat::Pays, 0));
    stalking_vampire_of_the_second_player_transforms_when_they_pay: screeching_bat((true, Bat::Pays, 1));
    stalking_vampire_stays_as_it_is_when_its_controller_does_not_pay: screeching_bat((true, Bat::DoesNotPay, 0));
    stalking_vampire_with_three_swamps_is_not_asked: screeching_bat((true, Bat::CannotPay, 0));
    stalking_vampire_does_not_trigger_in_the_other_players_upkeep: screeching_bat((true, Bat::NotInItsControllersUpkeep, 0));
}

/// Splinterfright, "At the beginning of your upkeep, mill two cards."
/// and "Splinterfright's power and toughness are each equal to the
/// number of creature cards in your graveyard.", on the battlefield
/// under the player `whose` names, who has a creature card in their
/// graveyard and a library of `cards` creature cards; the other player
/// has a library of two and a creature card in their graveyard. The
/// turn before ends and an upkeep begins: its controller's, or the
/// other player's.
///
/// In the other player's upkeep nothing triggers. In its controller's
/// the ability is on the stack with no target; each player passes and
/// it resolves: the top two cards of their library, or the one there
/// is, are in their graveyard, top first (CR 701.17a), and a player
/// with no card to mill has not lost for it. Splinterfright was a 1/1
/// for the one creature card and is now as much larger as creature
/// cards were milled (613.4a). The other player's library and
/// graveyard are as they were, and nothing else of the game has
/// changed but the turn.
fn splinterfright((cards, whose, in_its_controllers_upkeep): (usize, u8, bool)) {
    let (mut registry, mut state, card) = board(Box::new(Splinterfright));
    let splinterfright = on_the_battlefield(&mut state, &registry, card, whose);
    in_the_graveyard(&mut state, &mut registry, A_CREATURE, whose);
    in_the_graveyard(&mut state, &mut registry, A_CREATURE, 1 - whose);
    a_library(&mut state, &mut registry, whose, cards);
    a_library(&mut state, &mut registry, 1 - whose, 2);
    let upkeep_of = if in_its_controllers_upkeep { whose } else { 1 - whose };
    before_the_turn_of(&mut state, upkeep_of);
    let mut expected = everything(&state, &registry);
    assert!(expected.of(splinterfright).power_now == Some(1) && expected.of(splinterfright).toughness_now == Some(1));

    the_upkeep_begins(&mut state, &registry, &mut expected, upkeep_of);

    if !in_its_controllers_upkeep {
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    }
    its_trigger_waits(&state, &registry, splinterfright, &mut expected);

    its_trigger_resolves(&mut state, &registry, splinterfright, None);

    let milled = cards.min(2);
    for _ in 0..milled {
        expected.takes_the_top_card(whose, Zone::Graveyard);
    }
    let size = Some(1 + i32::try_from(milled).expect("at most two"));
    (expected.of(splinterfright).power_now, expected.of(splinterfright).toughness_now) = (size, size);
    assert!(the_same(&everything(&state, &registry), &expected));
    assert!(!state.players[usize::from(whose)].has_drawn_from_empty && !state.players[usize::from(whose)].lost);
    std::mem::forget((registry, state));
}

through_the_stack! {
    splinterfright_of_the_first_player_mills_two_of_three_and_grows_by_two: splinterfright((3, 0, true));
    splinterfright_of_the_second_player_mills_two_of_three_and_grows_by_two: splinterfright((3, 1, true));
    splinterfright_mills_the_one_card_there_is_and_grows_by_one: splinterfright((1, 0, true));
    splinterfright_mills_nothing_from_an_empty_library: splinterfright((0, 0, true));
    splinterfright_does_not_trigger_in_the_other_players_upkeep: splinterfright((3, 0, false));
}

/// The second main phase of the player `whose` names, the stack empty
/// and priority theirs, in a game past its first turn.
pub(super) fn in_the_second_main_phase_of(state: &mut GameState, whose: u8) {
    state.is_first_turn = false;
    state.active_player = PlayerId(whose);
    state.step = Step::PostcombatMain;
    state.priority_player = Some(PlayerId(whose));
}

/// Each player passes in that main phase and it ends; the end step
/// begins (CR 513.1), and the game comes to the first thing the engine
/// asks of anyone there. `expected` is changed to that step.
pub(super) fn the_end_step_begins(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything) {
    the_step_ends(state, registry, Step::EndStep);
    to_the_next_decision(state, registry);
    expected.step = Step::EndStep;
}

/// Cloistered Youth on the battlefield under the player `whose` names,
/// with its other face up, Unholy Fiend, "At the beginning of your end
/// step, you lose 1 life.", or its front face. A second main phase
/// ends and an end step begins: its controller's, or the other
/// player's.
///
/// With Unholy Fiend up in its controller's end step the ability is on
/// the stack with no target; each player passes and it resolves: its
/// controller has a life less (CR 119.3) and the other player as much
/// as before. In the other player's end step, or with the front face
/// up, which has no such ability, nothing triggers. The permanent has
/// the face it had as the Oracle prints it, and nothing else of the
/// game has changed but the step.
fn unholy_fiend((whose, on_its_back, in_its_controllers_end_step): (u8, bool, bool)) {
    let (registry, mut state, card) = board(Box::new(CloisteredYouth));
    let fiend = on_the_battlefield(&mut state, &registry, card, whose);
    state.get_object_mut(fiend).expect("just created").is_transformed = on_its_back;
    in_the_second_main_phase_of(&mut state, if in_its_controllers_end_step { whose } else { 1 - whose });
    let mut expected = everything(&state, &registry);

    the_end_step_begins(&mut state, &registry, &mut expected);

    if on_its_back && in_its_controllers_end_step {
        its_trigger_waits(&state, &registry, fiend, &mut expected);
        its_trigger_resolves(&mut state, &registry, fiend, None);
        expected.players[usize::from(whose)].life -= 1;
    }
    nothing_has_triggered(&state, &registry, &expected);
    has_what_is_printed(&state, &registry, fiend, oracle::printed(if on_its_back { "Unholy Fiend" } else { "Cloistered Youth" }));
    std::mem::forget((registry, state));
}

through_the_stack! {
    unholy_fiend_takes_a_life_from_the_first_player_in_their_end_step: unholy_fiend((0, true, true));
    unholy_fiend_takes_a_life_from_the_second_player_in_their_end_step: unholy_fiend((1, true, true));
    unholy_fiend_does_not_trigger_in_the_other_players_end_step: unholy_fiend((0, true, false));
    cloistered_youth_front_face_up_does_not_trigger_in_its_controllers_end_step: unholy_fiend((0, false, true));
}

/// Mayor of Avabruck on the battlefield under the player `whose` names
/// with its other face up, Howlpack Alpha, "Each other creature you
/// control that's a Werewolf or a Wolf gets +1/+1." and "At the
/// beginning of your end step, create a 2/2 green Wolf creature
/// token.", or its front face. Beside it they control a 2/2 Werewolf
/// and a 2/2 creature that is neither a Werewolf nor a Wolf, and the
/// other player a 2/2 Werewolf. A second main phase ends and an end
/// step begins: its controller's, or the other player's.
///
/// With Howlpack Alpha up, its controller's Werewolf is a 3/3 as the
/// layers have it (CR 613.4c) and their other creature, the other
/// player's Werewolf and Howlpack Alpha itself are as printed. In its
/// controller's end step the ability is on the stack with no target;
/// each player passes and it resolves: one new permanent, a token, a
/// green Wolf creature under its controller that is a 2/2 (111.1,
/// 111.2) and, being a Wolf of theirs, a 3/3 as the layers have it. In
/// the other player's end step, or with the front face up, nothing
/// triggers. Nothing else of the game has changed but the step.
fn howlpack_alpha((whose, on_its_back, in_its_controllers_end_step): (u8, bool, bool)) {
    let (mut registry, mut state, card) = board(Box::new(MayorOfAvabruck));
    let alpha = on_the_battlefield(&mut state, &registry, card, whose);
    state.get_object_mut(alpha).expect("just created").is_transformed = on_its_back;
    let werewolf = a_permanent(&mut state, &mut registry, Permanent::Werewolf, (whose, whose));
    let creature = a_permanent(&mut state, &mut registry, Permanent::Creature, (whose, whose));
    let theirs = a_permanent(&mut state, &mut registry, Permanent::Werewolf, (1 - whose, 1 - whose));
    let objects = state.objects.len();
    in_the_second_main_phase_of(&mut state, if in_its_controllers_end_step { whose } else { 1 - whose });
    let mut expected = everything(&state, &registry);
    let boosted = if on_its_back { Some(3) } else { Some(2) };
    assert!(expected.of(werewolf).power_now == boosted && expected.of(werewolf).toughness_now == boosted);
    for id in [creature, theirs] {
        assert!(expected.of(id).power_now == Some(2) && expected.of(id).toughness_now == Some(2));
    }

    the_end_step_begins(&mut state, &registry, &mut expected);

    if on_its_back && in_its_controllers_end_step {
        its_trigger_waits(&state, &registry, alpha, &mut expected);
        its_trigger_resolves(&mut state, &registry, alpha, None);
        let token = ObjectId(theirs.0 + 1);
        expected.is_a_new_token(token, whose, (2, 2));
        (expected.of(token).power_now, expected.of(token).toughness_now) = (Some(3), Some(3));
        let t = state.get_object(token).expect("made");
        assert!(state.objects.len() == objects + 1 && t.is_token && state.is_creature(token, &registry));
        assert!(t.colors == [Color::Green] && t.subtypes.len() == 1 && t.subtypes[0] == "Wolf");
        for keyword in Keyword::ALL {
            assert!(!state.has_keyword(token, keyword, &registry));
        }
    }
    nothing_has_triggered(&state, &registry, &expected);
    has_what_is_printed(&state, &registry, alpha, oracle::printed(if on_its_back { "Howlpack Alpha" } else { "Mayor of Avabruck" }));
    std::mem::forget((registry, state));
}

through_the_stack! {
    howlpack_alpha_makes_a_wolf_in_the_first_players_end_step: howlpack_alpha((0, true, true));
    howlpack_alpha_makes_a_wolf_in_the_second_players_end_step: howlpack_alpha((1, true, true));
    howlpack_alpha_does_not_trigger_in_the_other_players_end_step: howlpack_alpha((0, true, false));
    mayor_of_avabruck_front_face_up_does_not_trigger_in_its_controllers_end_step: howlpack_alpha((0, false, true));
}

/// What Homicidal Brute has done by the end step.
#[derive(Clone, Copy, PartialEq)]
enum Brute {
    /// Its controller's end step, in a turn it did not attack in.
    DidNotAttack,
    /// It attacked the other player this turn and was not blocked.
    Attacked,
    /// The other player's end step.
    NotInItsControllersEndStep,
    /// The front face, Civilized Scholar, is up.
    TheFrontFace,
}

/// Civilized Scholar on the battlefield under the player `whose` names
/// with its other face up, Homicidal Brute, "At the beginning of your
/// end step, if this creature didn't attack this turn, tap this
/// creature, then transform it.", or its front face.
///
/// For a turn it did not attack in, a second main phase ends and its
/// controller's end step begins: the ability is on the stack with no
/// target; each player passes and it resolves: the permanent is tapped
/// (CR 701.26a) and has transformed (701.27a), Civilized Scholar as the
/// Oracle prints it. For a turn it attacked in, the row is the first
/// player's turn from the beginning of combat: the engine asks for
/// attackers and is given it, the other player declares no blocker, it
/// deals its five combat damage to them, and each step is passed
/// through to the end step, where nothing triggers (603.4) and it is
/// Homicidal Brute still, tapped from its attack. In the other
/// player's end step, or with the front face up, nothing triggers
/// either. Nothing else of the game has changed but the step.
fn homicidal_brute((how, whose): (Brute, u8)) {
    let (registry, mut state, card) = board(Box::new(CivilizedScholar));
    let brute = on_the_battlefield(&mut state, &registry, card, whose);
    state.get_object_mut(brute).expect("just created").is_transformed = how != Brute::TheFrontFace;
    let was = oracle::printed(if how == Brute::TheFrontFace { "Civilized Scholar" } else { "Homicidal Brute" });
    if how == Brute::Attacked {
        assert!(whose == 0);
        state.is_first_turn = false;
        state.active_player = PlayerId(0);
        state.step = Step::BeginCombat;
        state.priority_player = Some(PlayerId(0));
    } else {
        in_the_second_main_phase_of(&mut state, if how == Brute::NotInItsControllersEndStep { 1 - whose } else { whose });
    }
    has_what_is_printed(&state, &registry, brute, was);
    let mut expected = everything(&state, &registry);

    if how == Brute::Attacked {
        the_step_ends(&mut state, &registry, Step::DeclareAttackers);
        attacks_with(&mut state, &registry, &[brute]);
        the_step_ends(&mut state, &registry, Step::DeclareBlockers);
        blocks_with(&mut state, &registry, &[]);
        the_step_ends(&mut state, &registry, Step::CombatDamage);
        to_the_next_decision(&mut state, &registry);
        the_step_ends(&mut state, &registry, Step::EndCombat);
        to_the_next_decision(&mut state, &registry);
        the_step_ends(&mut state, &registry, Step::PostcombatMain);
        to_the_next_decision(&mut state, &registry);
        expected.of(brute).tapped = true;
        expected.players[1].life -= 5;
    }
    the_end_step_begins(&mut state, &registry, &mut expected);

    if how == Brute::DidNotAttack {
        its_trigger_waits(&state, &registry, brute, &mut expected);
        its_trigger_resolves(&mut state, &registry, brute, None);
        let scholar = oracle::printed("Civilized Scholar");
        has_what_is_printed(&state, &registry, brute, scholar);
        let seen = expected.of(brute);
        seen.tapped = true;
        seen.transformed = false;
        (seen.power_now, seen.toughness_now) = (scholar.power, scholar.toughness);
    } else {
        has_what_is_printed(&state, &registry, brute, was);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    homicidal_brute_of_the_first_player_that_did_not_attack_is_tapped_and_transforms: homicidal_brute((Brute::DidNotAttack, 0));
    homicidal_brute_of_the_second_player_that_did_not_attack_is_tapped_and_transforms: homicidal_brute((Brute::DidNotAttack, 1));
    homicidal_brute_that_attacked_does_not_transform: homicidal_brute((Brute::Attacked, 0));
    homicidal_brute_does_not_trigger_in_the_other_players_end_step: homicidal_brute((Brute::NotInItsControllersEndStep, 0));
    civilized_scholar_front_face_up_does_not_trigger_in_its_controllers_end_step: homicidal_brute((Brute::TheFrontFace, 0));
}

/// Reaper from the Abyss, "Morbid — At the beginning of each end step,
/// if a creature died this turn, destroy target non-Demon creature.",
/// on the battlefield under the player `whose` names, with `creatures`
/// 2/2 creatures that are no Demons beside it: the first the other
/// player's, the second its controller's. In the second main phase of
/// the player `end_step_of` names a creature of the other player's has
/// died, the engine's own doing, or none has; the phase ends and the
/// end step begins.
///
/// If no creature died this turn nothing triggers (CR 603.4). If one
/// did, in either player's end step: with no creature but the Reaper,
/// a Demon, the ability has no legal target and is not put on the
/// stack (603.3d); with one, it is on the stack aimed at that creature,
/// nothing asked; with two, the engine asks its controller which of
/// the two, the Reaper not among them, and is answered the second.
/// Each player passes and it resolves: that creature is destroyed, in
/// its owner's graveyard (701.8a). Nothing else of the game has
/// changed but the step.
fn reaper_from_the_abyss((creatures, died, whose, end_step_of): (usize, bool, u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(ReaperFromTheAbyss));
    let reaper = on_the_battlefield(&mut state, &registry, card, whose);
    let mut there = [reaper; 2];
    for (i, slot) in there.iter_mut().enumerate().take(creatures) {
        let controller = if i == 0 { 1 - whose } else { whose };
        *slot = a_permanent(&mut state, &mut registry, Permanent::Creature, (controller, controller));
    }
    in_the_second_main_phase_of(&mut state, end_step_of);
    if died {
        a_creature_dies(&mut state, &mut registry, 1 - whose);
    }
    let mut expected = everything(&state, &registry);

    the_end_step_begins(&mut state, &registry, &mut expected);

    if died && creatures > 0 {
        let target = there[creatures - 1];
        if creatures > 1 {
            expected.asked = true;
            assert!(the_same(&everything(&state, &registry), &expected));
            expected.asked = false;
            its_trigger_is_aimed(&mut state, &registry, reaper, &there[..creatures], &[], Target::Object(target));
        }
        its_trigger_is_on_the_stack(&state, reaper, Some(Target::Object(target)));
        expected.stack = 1;
        assert!(the_same(&everything(&state, &registry), &expected));
        expected.stack = 0;
        its_trigger_resolves(&mut state, &registry, reaper, None);
        let owner = expected.of(target).owner.0;
        expected.is_buried(target, owner);
    }
    nothing_has_triggered(&state, &registry, &expected);
    has_what_is_printed(&state, &registry, reaper, oracle::printed("Reaper from the Abyss"));
    std::mem::forget((registry, state));
}

through_the_stack! {
    reaper_from_the_abyss_after_a_death_destroys_the_one_creature_in_its_controllers_end_step: reaper_from_the_abyss((1, true, 0, 0));
    reaper_from_the_abyss_after_a_death_destroys_the_one_creature_in_the_other_players_end_step: reaper_from_the_abyss((1, true, 0, 1));
    reaper_from_the_abyss_of_the_second_player_after_a_death_destroys_the_one_creature: reaper_from_the_abyss((1, true, 1, 1));
    reaper_from_the_abyss_after_a_death_destroys_the_creature_chosen_of_two: reaper_from_the_abyss((2, true, 0, 0));
    reaper_from_the_abyss_after_a_death_with_no_other_creature_does_not_trigger: reaper_from_the_abyss((0, true, 0, 0));
    reaper_from_the_abyss_with_no_death_does_not_trigger: reaper_from_the_abyss((2, false, 0, 0));
    reaper_from_the_abyss_with_no_death_does_not_trigger_in_the_other_players_end_step: reaper_from_the_abyss((2, false, 0, 1));
}
