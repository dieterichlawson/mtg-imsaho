//! Snapcaster Mage, by hand: "Flash" and "When this creature enters,
//! target instant or sorcery card in your graveyard gains flashback until
//! end of turn. The flashback cost is equal to its mana cost." Every row
//! casts it from its caster's hand for the mana the Oracle prints and
//! plays its trigger, and what is then cast from the graveyard, through
//! the engine's own loop. How the card that gained flashback is cast, or
//! is not, is the parent file's [`is_cast_again`], which Past in Flames'
//! rows end in too. `scripts/kani/claims.tsv` has each row against the
//! lines it is of.

use super::enters::{in_the_graveyard, in_the_main_phase_of, its_trigger_is_aimed, its_trigger_is_on_the_stack, its_trigger_resolves};
use super::*;
use crate::cards::isd::snapcaster_mage::SnapcasterMage;
use crate::state::StackEntry;

const RED: &[ManaSymbol] = &[ManaSymbol::Colored(crate::types::Color::Red)];

/// `mage` is cast from the hand of the player `by` names, who has
/// priority, with exactly the mana of the cost the Oracle prints for it,
/// and each player passes. It is on the battlefield as the Oracle prints
/// it ([`is_there_as_printed`]: {1}{U}, a Human Wizard creature, 2/1, with
/// flash), and the game is at the next thing it asks of anyone. `expected`
/// is changed to that.
fn enters(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, mage: ObjectId, by: u8) {
    let printed = oracle::printed("Snapcaster Mage");
    has_the_mana(state, expected, by, printed.cost);
    casts(state, registry, mage, Vec::new());
    is_on_the_stack(state, registry, expected, mage, by);
    play(state, registry, &Action::PassPriority);
    assert!(state.priority_player == Some(PlayerId(1 - by)));
    play(state, registry, &Action::PassPriority);
    to_the_next_decision(state, registry);
    is_there_as_printed(state, registry, mage, printed, PlayerId(by));
    *expected.of(mage) = printed.on_the_battlefield(*expected.of(mage), 0);
    expected.players[usize::from(by)].mana = 0;
    expected.priority = Some(state.active_player);
}

/// The trigger of `mage` is on the stack aimed at `target`, nothing else
/// is there and nothing else has changed; each player passes and it
/// resolves: `expected` is changed to the game with `costs` flashback
/// costs gained until end of turn, and is what the whole game is.
fn gives_flashback(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, mage: ObjectId, target: ObjectId, costs: usize) {
    its_trigger_is_on_the_stack(state, mage, Some(Target::Object(target)));
    expected.stack = 1;
    assert!(the_same(&everything(state, registry), expected));
    its_trigger_resolves(state, registry, mage, None);
    expected.stack = 0;
    expected.effects_until_end_of_turn += costs;
    assert!(the_same(&everything(state, registry), expected));
}

/// Snapcaster Mage cast by the player `by` names in their own main phase
/// with the card `what` speaks of in their graveyard, and another instant
/// card there. Its trigger is aimed at the one card of the two offered;
/// that card gains flashback and is cast again, or is not, as
/// [`is_cast_again`] says.
fn snapcaster_mage((what, by): (Regained, u8)) {
    let (mut registry, mut state, card) = board(Box::new(SnapcasterMage));
    let laid = is_laid(&mut state, &mut registry, what, by);
    let another = in_the_graveyard(&mut state, &mut registry, AN_INSTANT_CARD, by);
    let mage = state.create_card(card, PlayerId(by), Zone::Hand, &registry);
    in_the_main_phase_of(&mut state, by);
    if what.is_of_the_end_step() {
        state.is_first_turn = false;
        state.step = Step::PostcombatMain;
    }
    let mut expected = everything(&state, &registry);

    enters(&mut state, &registry, &mut expected, mage, by);
    its_trigger_is_aimed(&mut state, &registry, mage, &[laid.card, another], &[], Target::Object(laid.card));
    gives_flashback(&mut state, &registry, &mut expected, mage, laid.card, what.costs_gained());

    is_cast_again(&mut state, &registry, &mut expected, what, laid, by);
    std::mem::forget((registry, state));
}

through_the_stack! {
    snapcaster_mage_gives_an_instant_card_flashback_for_its_mana_cost: snapcaster_mage((Regained::TheInstant, 0));
    snapcaster_mage_cast_by_the_second_player_gives_their_instant_card_flashback: snapcaster_mage((Regained::TheInstant, 1));
    snapcaster_mage_gives_a_sorcery_card_flashback_for_its_mana_cost: snapcaster_mage((Regained::TheSorcery, 0));
    snapcaster_mage_cast_by_the_second_player_gives_their_sorcery_card_flashback: snapcaster_mage((Regained::TheSorcery, 1));
    snapcaster_mage_the_sorcery_is_not_cast_again_for_a_mana_less_than_its_cost: snapcaster_mage((Regained::TheSorceryNotForOneManaLess, 0));
    snapcaster_mage_the_sorcery_is_not_cast_again_with_a_spell_on_the_stack: snapcaster_mage((Regained::TheSorceryNotWithASpellOnTheStack, 0));
    snapcaster_mage_the_instant_cast_again_is_exiled_when_it_is_countered: snapcaster_mage((Regained::TheInstantCountered, 0));
    snapcaster_mage_the_instant_cast_again_is_exiled_when_its_target_is_gone: snapcaster_mage((Regained::TheInstantItsTargetGone, 0));
    snapcaster_mage_the_instant_is_cast_again_in_the_end_step: snapcaster_mage((Regained::TheInstantInTheEndStep, 0));
    snapcaster_mage_the_sorcery_is_not_cast_again_in_the_end_step: snapcaster_mage((Regained::TheSorceryNotInTheEndStep, 0));
    snapcaster_mage_the_instant_is_not_cast_again_in_the_next_turn: snapcaster_mage((Regained::TheInstantNotInTheNextTurn, 0));
    snapcaster_mage_think_twice_is_cast_again_for_its_mana_cost: snapcaster_mage((Regained::ThinkTwiceForItsManaCost, 0));
    snapcaster_mage_think_twice_is_cast_again_for_the_flashback_cost_it_prints: snapcaster_mage((Regained::ThinkTwiceForTheFlashbackCostItPrints, 0));
    snapcaster_mage_think_twice_returned_to_hand_has_no_more_the_flashback_it_gained: snapcaster_mage((Regained::ThinkTwiceNotOnceMore, 0));
    snapcaster_mage_devils_play_is_cast_again_for_the_x_its_caster_chooses: snapcaster_mage((Regained::DevilsPlay, 0));
    snapcaster_mage_corpse_lunge_cast_again_exiles_a_creature_card: snapcaster_mage((Regained::CorpseLunge, 0));
    snapcaster_mage_corpse_lunge_has_flashback_still_once_its_cast_is_undone: snapcaster_mage((Regained::CorpseLungeOnceUndone, 0));
    snapcaster_mage_harvest_pyre_cast_again_exiles_other_cards_and_not_itself: snapcaster_mage((Regained::HarvestPyre, 0));
    snapcaster_mage_altars_reap_cast_again_sacrifices_the_creature_named: snapcaster_mage((Regained::AltarsReap, 0));
    snapcaster_mage_blasphemous_act_cast_again_costs_less_for_each_creature: snapcaster_mage((Regained::BlasphemousAct, 0));
    snapcaster_mage_a_card_with_no_mana_cost_is_not_cast_again: snapcaster_mage((Regained::NotACardWithNoManaCost, 0));
}

/// What Snapcaster Mage's trigger is offered, and what becomes of its
/// target.
#[derive(Clone, Copy, PartialEq)]
enum Aimed {
    /// The sorcery card of the instant card and the sorcery card offered.
    AtTheOneNamed,
    /// One of two Lightning Bolts offered.
    AtOneOfTwoAlike,
    /// A Think Twice, of that and the instant card offered.
    AtThinkTwice,
    /// The graveyard holds one card it may be aimed at.
    AtTheOnlyOne,
    /// The graveyard holds none.
    AtNone,
    /// Exiled in response by the other player (Purify the Grave).
    ItsTargetExiledInResponse,
    /// Shuffled into its owner's library in response (Memory's Journey)
    /// and milled from there (Dream Twist).
    ItsTargetBackInTheGraveyard,
    /// Snapcaster Mage destroyed in response (Lightning Bolt).
    TheMageGoneInResponse,
    /// Two of them, one after the other, at one card.
    TwiceAtOneCard,
}

/// Snapcaster Mage cast by the player `by` names in their own main phase.
/// Their graveyard is a creature card, a land card, a Lightning Bolt and a
/// Divination; the other player's is a Lightning Bolt.
///
/// "target instant or sorcery card in your graveyard": as the trigger is
/// put on the stack its controller is asked for its target (CR 603.3d) and
/// is offered the Bolt and the Divination of their own graveyard, and no
/// other card. The one named gains flashback and is cast for its mana
/// cost, and the other has none. With one such card there it is the
/// target; with none the trigger is removed from the stack (603.3d) and
/// nothing is asked.
///
/// The target exiled in response, the ability does not resolve (608.2b)
/// and no card gains anything. Nor does it resolve when the target has
/// left the graveyard and come back: it is a new object (400.7), and has
/// no flashback. Snapcaster Mage destroyed in response, the ability
/// resolves all the same (113.7a).
///
/// It is the one target that gains flashback: of two Lightning Bolts the
/// one named may be cast for {R}, and for nothing else, and the other not
/// at all. "The flashback cost is equal to its mana cost.": a Think Twice
/// may be cast for {1}{U} and for the {2}{U} it prints, and for nothing
/// else ([`may_be_cast_for`]). A second one may be aimed at a card
/// that has gained flashback, and the card is cast for its mana cost once:
/// it is in exile then, and has neither.
fn snapcaster_mage_aims((how, by): (Aimed, u8)) {
    let (caster, other) = (PlayerId(by), PlayerId(1 - by));
    let (mut registry, mut state, card) = board(Box::new(SnapcasterMage));
    let bolt = registry.the_card(Box::new(LightningBolt));
    let divination = registry.the_card(Box::new(Divination));
    if how != Aimed::ItsTargetBackInTheGraveyard {
        a_library(&mut state, &mut registry, by, 2);
    }
    a_library(&mut state, &mut registry, 1 - by, 1);
    in_the_graveyard(&mut state, &mut registry, A_CREATURE_CARD, by);
    in_the_graveyard(&mut state, &mut registry, Permanent::Land.card(), by);
    let instant = if how == Aimed::AtNone { None } else { Some(a_buried_card(&mut state, &registry, bolt, by)) };
    let sorcery = match how {
        Aimed::AtTheOneNamed => Some(a_buried_card(&mut state, &registry, divination, by)),
        Aimed::AtOneOfTwoAlike => Some(a_buried_card(&mut state, &registry, bolt, by)),
        Aimed::AtThinkTwice => {
            let twice = registry.the_card(Box::new(crate::cards::isd::think_twice::ThinkTwice));
            Some(a_buried_card(&mut state, &registry, twice, by))
        }
        _ => None,
    };
    a_buried_card(&mut state, &registry, bolt, 1 - by);
    let mage = state.create_card(card, caster, Zone::Hand, &registry);
    // What is held for the response, or a second Snapcaster Mage.
    let (mut held, mut also) = (None, None);
    match how {
        Aimed::ItsTargetExiledInResponse => {
            let purify = registry.the_card(Box::new(crate::cards::isd::purify_the_grave::PurifyTheGrave));
            held = Some(state.create_card(purify, other, Zone::Hand, &registry));
        }
        Aimed::ItsTargetBackInTheGraveyard => {
            let journey = registry.the_card(Box::new(crate::cards::isd::memorys_journey::MemorysJourney));
            let twist = registry.the_card(Box::new(crate::cards::isd::dream_twist::DreamTwist));
            held = Some(state.create_card(journey, caster, Zone::Hand, &registry));
            also = Some(state.create_card(twist, caster, Zone::Hand, &registry));
        }
        Aimed::TheMageGoneInResponse => held = Some(state.create_card(bolt, other, Zone::Hand, &registry)),
        Aimed::TwiceAtOneCard => held = Some(state.create_card(card, caster, Zone::Hand, &registry)),
        _ => {}
    }
    in_the_main_phase_of(&mut state, by);
    let mut expected = everything(&state, &registry);

    enters(&mut state, &registry, &mut expected, mage, by);

    let Some(instant) = instant else {
        assert!(state.stack.is_empty() && state.awaiting_action.is_none() && state.priority_player == Some(caster));
        assert!(the_same(&everything(&state, &registry), &expected));
        std::mem::forget((registry, state));
        return;
    };
    match how {
        Aimed::AtNone => panic!("no card to aim at"),
        Aimed::AtTheOneNamed => {
            let sorcery = sorcery.expect("made");
            its_trigger_is_aimed(&mut state, &registry, mage, &[instant, sorcery], &[], Target::Object(sorcery));
            gives_flashback(&mut state, &registry, &mut expected, mage, sorcery, 1);
            is_not_cast_from_the_graveyard(&mut state, &registry, instant, vec![Target::Player(other)], by, RED);
            state.players[usize::from(by)].mana_pool.empty();
            is_cast_from_the_graveyard(&mut state, &registry, &mut expected, sorcery, Vec::new(), by, oracle::cost("Divination"));
            resolves_and_is_exiled(&mut state, &registry, &mut expected, sorcery, by);
            expected.takes_the_top_card(by, Zone::Hand);
            expected.takes_the_top_card(by, Zone::Hand);
        }
        Aimed::AtOneOfTwoAlike | Aimed::AtThinkTwice => {
            const BLUE: ManaSymbol = ManaSymbol::Colored(crate::types::Color::Blue);
            let named = sorcery.expect("made");
            its_trigger_is_aimed(&mut state, &registry, mage, &[instant, named], &[], Target::Object(named));
            gives_flashback(&mut state, &registry, &mut expected, mage, named, 1);
            let costs: &[&[ManaSymbol]] = if how == Aimed::AtOneOfTwoAlike { &[RED] } else { &[&[ManaSymbol::Generic(1), BLUE], &[ManaSymbol::Generic(2), BLUE]] };
            may_be_cast_for(&mut state, &registry, named, by, costs);
            may_be_cast_for(&mut state, &registry, instant, by, &[]);
        }
        Aimed::AtTheOnlyOne => {
            gives_flashback(&mut state, &registry, &mut expected, mage, instant, 1);
            is_cast_from_the_graveyard(&mut state, &registry, &mut expected, instant, vec![Target::Player(other)], by, RED);
            resolves_and_is_exiled(&mut state, &registry, &mut expected, instant, by);
            expected.players[usize::from(other.0)].life -= 3;
        }
        Aimed::TwiceAtOneCard => {
            let second = held.expect("made");
            gives_flashback(&mut state, &registry, &mut expected, mage, instant, 1);
            enters(&mut state, &registry, &mut expected, second, by);
            gives_flashback(&mut state, &registry, &mut expected, second, instant, 1);
            is_cast_from_the_graveyard(&mut state, &registry, &mut expected, instant, vec![Target::Player(other)], by, RED);
            all_pass(&mut state, &registry);
            expected.has_resolved(instant, FLASHBACK_BY[usize::from(by)], caster);
            expected.effects_until_end_of_turn = 0;
            expected.players[usize::from(other.0)].life -= 3;
        }
        Aimed::ItsTargetExiledInResponse | Aimed::TheMageGoneInResponse => {
            let response = held.expect("made");
            let exiles = how == Aimed::ItsTargetExiledInResponse;
            its_trigger_is_on_the_stack(&state, mage, Some(Target::Object(instant)));
            play(&mut state, &registry, &Action::PassPriority);
            assert!(state.priority_player == Some(other));
            mana_for_symbols(&mut state, other, if exiles { oracle::cost("Purify the Grave") } else { RED });
            casts(&mut state, &registry, response, vec![Target::Object(if exiles { instant } else { mage })]);
            assert!(state.stack.len() == 2 && state.stack[1].as_spell() == Some(response));
            all_pass(&mut state, &registry);
            assert!(state.stack.len() == 1);
            if exiles {
                expected.goes_to(instant, Zone::Exile);
                expected.leaves_the_graveyard(instant, by);
            } else {
                expected.is_buried(mage, by);
                expected.a_creature_died = true;
            }
            expected.is_buried(response, 1 - by);
            all_pass(&mut state, &registry);
            assert!(state.stack.is_empty());
            expected.effects_until_end_of_turn = usize::from(!exiles);
            assert!(the_same(&everything(&state, &registry), &expected));
            if !exiles {
                is_cast_from_the_graveyard(&mut state, &registry, &mut expected, instant, vec![Target::Player(other)], by, RED);
                resolves_and_is_exiled(&mut state, &registry, &mut expected, instant, by);
                expected.players[usize::from(other.0)].life -= 3;
            }
        }
        Aimed::ItsTargetBackInTheGraveyard => {
            let (journey, twist) = (held.expect("made"), also.expect("made"));
            its_trigger_is_on_the_stack(&state, mage, Some(Target::Object(instant)));
            mana_for_symbols(&mut state, caster, oracle::cost("Memory's Journey"));
            // Its caster is asked for the cards as they cast it.
            let action = the_cast(&state, &registry, journey, vec![Target::Player(caster)]);
            play(&mut state, &registry, &action);
            std::mem::forget(action);
            let answer = Action::ResolveChoice { choice: crate::actions::ResolvedChoice::ChosenTargetSet(vec![Target::Object(instant)]) };
            play(&mut state, &registry, &answer);
            std::mem::forget(answer);
            assert!(state.stack.len() == 2 && state.stack[1].as_spell() == Some(journey));
            all_pass(&mut state, &registry);
            assert!(state.stack.len() == 1);
            expected.goes_to(instant, Zone::Library);
            expected.leaves_the_graveyard(instant, by);
            dies::is_shuffled(&mut state, &mut expected, by, &[instant]);
            expected.is_buried(journey, by);
            mana_for_symbols(&mut state, caster, oracle::cost("Dream Twist"));
            casts(&mut state, &registry, twist, vec![Target::Player(caster)]);
            all_pass(&mut state, &registry);
            assert!(state.stack.len() == 1);
            expected.takes_the_top_card(by, Zone::Graveyard);
            expected.is_buried(twist, by);
            expected.stack = 1;
            assert!(the_same(&everything(&state, &registry), &expected));
            all_pass(&mut state, &registry);
            expected.stack = 0;
            assert!(the_same(&everything(&state, &registry), &expected));
            is_not_cast_from_the_graveyard(&mut state, &registry, instant, vec![Target::Player(other)], by, RED);
            expected.players[usize::from(by)].mana = 1;
        }
    }
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// A cast from the graveyard with flashback, by each player.
const FLASHBACK_BY: [Cast; 2] = [FLASHBACK, Cast { by: 1, flashback: true }];

through_the_stack! {
    snapcaster_mage_is_offered_each_instant_and_sorcery_card_of_its_casters_graveyard_and_the_one_named_gains_flashback: snapcaster_mage_aims((Aimed::AtTheOneNamed, 0));
    snapcaster_mage_cast_by_the_second_player_is_offered_the_cards_of_their_graveyard: snapcaster_mage_aims((Aimed::AtTheOneNamed, 1));
    snapcaster_mage_aimed_at_one_of_two_cards_alike_gives_the_other_no_flashback: snapcaster_mage_aims((Aimed::AtOneOfTwoAlike, 0));
    snapcaster_mage_gives_think_twice_flashback_for_its_mana_cost_and_for_no_other: snapcaster_mage_aims((Aimed::AtThinkTwice, 0));
    snapcaster_mage_is_aimed_at_the_only_instant_card: snapcaster_mage_aims((Aimed::AtTheOnlyOne, 0));
    snapcaster_mage_with_no_instant_or_sorcery_card_in_its_casters_graveyard_is_aimed_at_none: snapcaster_mage_aims((Aimed::AtNone, 0));
    snapcaster_mage_its_target_exiled_in_response_gains_nothing: snapcaster_mage_aims((Aimed::ItsTargetExiledInResponse, 0));
    snapcaster_mage_its_target_shuffled_away_and_milled_back_in_response_gains_nothing: snapcaster_mage_aims((Aimed::ItsTargetBackInTheGraveyard, 0));
    snapcaster_mage_destroyed_in_response_its_target_gains_flashback: snapcaster_mage_aims((Aimed::TheMageGoneInResponse, 0));
    snapcaster_mage_a_second_one_aimed_at_the_same_card_has_it_cast_again_once: snapcaster_mage_aims((Aimed::TwiceAtOneCard, 0));
}

/// When Snapcaster Mage is cast, and what its caster has for it.
#[derive(Clone, Copy, PartialEq)]
enum Flashes {
    /// In the other player's main phase, an instant card in the graveyard.
    InTheOtherPlayersTurn,
    /// The same, a sorcery card in the graveyard.
    InTheOtherPlayersTurnForASorcery,
    InItsCastersUpkeep,
    /// In the other player's turn, in response to a sorcery of theirs.
    InResponse,
    /// In the other player's end step, and what gained flashback asked for
    /// in its caster's own turn, the next.
    InTheOtherPlayersEndStep,
    NotForOneManaLess,
    /// With two mana, neither of them blue.
    NotForManaOfAnotherColour,
}

/// Snapcaster Mage, "Flash": "You may play this card any time you could
/// cast an instant." (CR 702.8a), so in the other player's main phase and
/// in its caster's own upkeep, with the stack empty, and in response to a
/// spell, each time with exactly the {1}{U} it costs. For {U} alone, or
/// for {1}{R}, it is not cast (601.2h).
///
/// It enters, and its trigger is aimed at the one card there. The
/// Lightning Bolt gains flashback and its caster, once they have priority,
/// casts it then and there for {R}. The Divination does too, and is not
/// cast in the other player's turn (307.1; 2021-03-19: "You must still
/// follow any timing restrictions and permissions, including those based
/// on the card's type. For instance, you can cast a sorcery using
/// flashback only when you could normally cast a sorcery.").
///
/// Cast in response, Snapcaster Mage, its trigger and the Bolt each
/// resolve before the sorcery under them (405.5), which then does.
///
/// Cast in the other player's end step, what it gives lasts "until end of
/// turn", which is that turn and not its caster's next (514.2): in the
/// upkeep of their own turn after it the Bolt has no flashback.
fn snapcaster_mage_flashes((when, by): (Flashes, u8)) {
    let (caster, other) = (PlayerId(by), PlayerId(1 - by));
    let (mut registry, mut state, card) = board(Box::new(SnapcasterMage));
    let (instant, sorcery) = (registry.the_card(Box::new(LightningBolt)), registry.the_card(Box::new(Divination)));
    let buried = a_buried_card(&mut state, &registry, if when == Flashes::InTheOtherPlayersTurnForASorcery { sorcery } else { instant }, by);
    let mage = state.create_card(card, caster, Zone::Hand, &registry);
    in_the_main_phase_of(&mut state, by);
    match when {
        Flashes::InTheOtherPlayersTurn | Flashes::InTheOtherPlayersTurnForASorcery | Flashes::InResponse => state.active_player = other,
        Flashes::InItsCastersUpkeep => state.step = Step::Upkeep,
        Flashes::InTheOtherPlayersEndStep => {
            state.active_player = other;
            state.step = Step::EndStep;
            state.is_first_turn = false;
        }
        Flashes::NotForOneManaLess | Flashes::NotForManaOfAnotherColour => {
            if when == Flashes::NotForOneManaLess {
                mana_for_one_less(&mut state, caster, oracle::cost("Snapcaster Mage"));
            } else {
                mana_for_symbols(&mut state, caster, &[ManaSymbol::Generic(1), ManaSymbol::Colored(crate::types::Color::Red)]);
            }
            cast_is_refused(&mut state, &registry, mage, Vec::new());
            std::mem::forget((registry, state));
            return;
        }
    }
    let theirs = (when == Flashes::InResponse).then(|| a_card_of(&mut state, &mut registry, A_SORCERY_CARD, 1 - by, Zone::Hand));
    let mut expected = everything(&state, &registry);

    let under = usize::from(theirs.is_some());
    if let Some(theirs) = theirs {
        state.priority_player = Some(other);
        has_the_mana(&mut state, &mut expected, 1 - by, TWO);
        casts(&mut state, &registry, theirs, Vec::new());
        is_on_the_stack(&state, &registry, &expected, theirs, 1 - by);
        play(&mut state, &registry, &Action::PassPriority);
        expected.of(theirs).zone = Zone::Stack;
        expected.stack = 1;
        expected.players[usize::from(1 - by)].mana = 0;
    }
    enters(&mut state, &registry, &mut expected, mage, by);

    // Its trigger is aimed at the one card there, on top of the stack.
    assert!(state.stack.len() == under + 1 && state.awaiting_action.is_none());
    match &state.stack[under] {
        StackEntry::Trigger(trigger) => {
            assert!(trigger.source.id == mage && trigger.source.chosen_targets.len() == 1);
            assert!(trigger.source.chosen_targets[0] == Target::Object(buried));
        }
        _ => panic!("a trigger is on the stack"),
    }
    expected.stack = under + 1;
    assert!(the_same(&everything(&state, &registry), &expected));
    all_pass(&mut state, &registry);
    expected.stack = under;
    expected.effects_until_end_of_turn = 1;
    assert!(the_same(&everything(&state, &registry), &expected));

    if when == Flashes::InTheOtherPlayersEndStep {
        steps::the_upkeep_begins(&mut state, &registry, &mut expected, by);
        expected.effects_until_end_of_turn = 0;
        assert!(the_same(&everything(&state, &registry), &expected));
        may_be_cast_for(&mut state, &registry, buried, by, &[]);
        is_not_cast_from_the_graveyard(&mut state, &registry, buried, vec![Target::Player(other)], by, RED);
        std::mem::forget((registry, state));
        return;
    }
    if when != Flashes::InItsCastersUpkeep {
        play(&mut state, &registry, &Action::PassPriority);
        expected.priority = Some(caster);
    }
    if when == Flashes::InTheOtherPlayersTurnForASorcery {
        is_not_cast_from_the_graveyard(&mut state, &registry, buried, Vec::new(), by, oracle::cost("Divination"));
        expected.players[usize::from(by)].mana = 3;
    } else {
        is_cast_from_the_graveyard(&mut state, &registry, &mut expected, buried, vec![Target::Player(other)], by, RED);
        all_pass(&mut state, &registry);
        expected.has_resolved(buried, FLASHBACK_BY[usize::from(by)], state.active_player);
        expected.effects_until_end_of_turn = 0;
        expected.players[usize::from(other.0)].life -= 3;
    }
    if let Some(theirs) = theirs {
        assert!(the_same(&everything(&state, &registry), &expected));
        assert!(state.stack.len() == 1 && state.stack[0].as_spell() == Some(theirs));
        all_pass(&mut state, &registry);
        expected.stack = 0;
        expected.is_buried(theirs, 1 - by);
    }
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    snapcaster_mage_cast_in_the_other_players_turn_has_an_instant_cast_again_there: snapcaster_mage_flashes((Flashes::InTheOtherPlayersTurn, 0));
    snapcaster_mage_cast_by_the_second_player_in_the_firsts_turn_has_an_instant_cast_again_there: snapcaster_mage_flashes((Flashes::InTheOtherPlayersTurn, 1));
    snapcaster_mage_cast_in_the_other_players_turn_has_no_sorcery_cast_again_there: snapcaster_mage_flashes((Flashes::InTheOtherPlayersTurnForASorcery, 0));
    snapcaster_mage_cast_in_its_casters_upkeep_has_an_instant_cast_again_there: snapcaster_mage_flashes((Flashes::InItsCastersUpkeep, 0));
    snapcaster_mage_cast_in_response_to_a_spell_has_an_instant_cast_again_before_it_resolves: snapcaster_mage_flashes((Flashes::InResponse, 0));
    snapcaster_mage_cast_in_the_other_players_end_step_gives_flashback_that_is_gone_in_its_casters_turn: snapcaster_mage_flashes((Flashes::InTheOtherPlayersEndStep, 0));
    snapcaster_mage_is_refused_for_one_mana_less: snapcaster_mage_flashes((Flashes::NotForOneManaLess, 0));
    snapcaster_mage_is_refused_for_mana_of_another_colour: snapcaster_mage_flashes((Flashes::NotForManaOfAnotherColour, 0));
}

a_colour_short! { Blue
    snapcaster_mage_is_refused_with_colourless_for_its_blue: snapcaster_mage_flashes((Flashes::NotForOneManaLess, 0));
}

/// How Snapcaster Mage comes to the battlefield where no one casts it.
#[derive(Clone, Copy, PartialEq)]
enum PutThere {
    /// By its owner, from their graveyard (Unburial Rites).
    ByItsOwner,
    /// By the other player, from its owner's graveyard, under their own
    /// control (Grimoire of the Dead).
    ByTheOtherPlayer,
}

/// Snapcaster Mage put onto the battlefield from the graveyard of the
/// player who owns it, by the first player in their main phase. "When this
/// creature enters": it has entered however it came there (CR 603.6a), and
/// the ability triggers with no one having cast it.
///
/// "target instant or sorcery card in your graveyard": "you" is the player
/// who controls Snapcaster Mage as it triggers (109.5, 603.3a), whoever
/// owns it. The second player's, put there by the first with Grimoire of
/// the Dead ("Put all creature cards from all graveyards onto the
/// battlefield under your control."), is aimed at a card of the first
/// player's graveyard: they are asked, and offered the two instant cards of
/// their own and not the Lightning Bolt of its owner's. Put there by its
/// owner with Unburial Rites it is offered their Lightning Bolt and the
/// Unburial Rites itself, by then in that graveyard (608.2n, 603.3).
///
/// The Lightning Bolt named gains flashback, and the first player casts it
/// for {R}. The other player's Bolt has none.
fn snapcaster_mage_is_put_there(how: PutThere) {
    let (mut registry, mut state, card) = board(Box::new(SnapcasterMage));
    let printed = oracle::printed("Snapcaster Mage");
    let owner = u8::from(how == PutThere::ByTheOtherPlayer);
    let (you, other) = (PlayerId(0), PlayerId(1));
    let bolt = registry.the_card(Box::new(LightningBolt));
    let mage = a_buried_card(&mut state, &registry, card, owner);
    let instant = a_buried_card(&mut state, &registry, bolt, 0);
    let theirs = a_buried_card(&mut state, &registry, bolt, 1);
    in_the_main_phase_of(&mut state, 0);

    let mut expected;
    let another;
    if how == PutThere::ByItsOwner {
        let rites = registry.the_card(Box::new(crate::cards::isd::unburial_rites::UnburialRites));
        let rites = state.create_card(rites, you, Zone::Hand, &registry);
        expected = everything(&state, &registry);
        has_the_mana(&mut state, &mut expected, 0, oracle::cost("Unburial Rites"));
        casts(&mut state, &registry, rites, vec![Target::Object(mage)]);
        is_on_the_stack(&state, &registry, &expected, rites, 0);
        expected.leaves_the_graveyard(mage, owner);
        expected.has_resolved(rites, Cast { by: 0, flashback: false }, you);
        another = rites;
    } else {
        another = in_the_graveyard(&mut state, &mut registry, AN_INSTANT_CARD, 0);
        let grimoire = registry.the_card(Box::new(crate::cards::isd::grimoire_of_the_dead::GrimoireOfTheDead));
        let grimoire = steps::on_the_battlefield(&mut state, &registry, grimoire, 0);
        state.get_object_mut(grimoire).expect("just created").counters.insert(crate::types::CounterType::Study, 3);
        expected = everything(&state, &registry);
        let ability = abilities::the_ability(&state, &registry, grimoire, None).expect("the engine offers the ability");
        play(&mut state, &registry, &ability);
        std::mem::forget(ability);
        // {T}, three study counters and itself are what it costs.
        expected.is_buried(grimoire, 0);
        expected.stack = 1;
        assert!(the_same(&everything(&state, &registry), &expected));
        expected.stack = 0;
        expected.leaves_the_graveyard(mage, owner);
    }
    play(&mut state, &registry, &Action::PassPriority);
    assert!(state.priority_player == Some(other));
    play(&mut state, &registry, &Action::PassPriority);
    to_the_next_decision(&mut state, &registry);
    *expected.of(mage) = printed.on_the_battlefield(*expected.of(mage), 0);
    expected.of(mage).controller = you;

    its_trigger_is_aimed(&mut state, &registry, mage, &[instant, another], &[], Target::Object(instant));
    gives_flashback(&mut state, &registry, &mut expected, mage, instant, 1);

    is_not_cast_from_the_graveyard(&mut state, &registry, theirs, vec![Target::Player(other)], 0, RED);
    state.players[0].mana_pool.empty();
    is_cast_from_the_graveyard(&mut state, &registry, &mut expected, instant, vec![Target::Player(other)], 0, RED);
    resolves_and_is_exiled(&mut state, &registry, &mut expected, instant, 0);
    expected.players[1].life -= 3;
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    snapcaster_mage_put_onto_the_battlefield_by_its_owner_gives_an_instant_card_flashback: snapcaster_mage_is_put_there(PutThere::ByItsOwner);
    snapcaster_mage_put_onto_the_battlefield_by_the_other_player_gives_a_card_of_their_graveyard_flashback: snapcaster_mage_is_put_there(PutThere::ByTheOtherPlayer);
}
