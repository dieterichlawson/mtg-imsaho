//! What permanents do to other creatures by taking them, exiling them,
//! bringing them back, fighting them or having them enter as what they
//! are not: Fiend Hunter, whose exiled card comes back when it leaves;
//! Grimoire of the Dead, which raises every graveyard; Olivia Voldaren,
//! who makes Vampires and takes them; Daybreak Ranger // Nightfall
//! Predator, which shoots and fights; and Essence of the Wild, which its
//! controller's creatures enter as copies of. Every spell is cast from a
//! hand for the cost the Oracle prints (`oracle::cost`), and every
//! ability is taken from what the engine offers for the mana of its
//! printed cost (`oracle::ability_cost`) and played through the engine's
//! own loop; a back face is reached by the front's own trigger and in no
//! other way. `scripts/kani/claims.tsv` has each row against the lines it
//! is of.

use super::abilities::{comes_to_have_priority, has_priority_in_a_main_phase_of, the_top_resolves};
use super::combat::a_creature_of;
use super::combat::has_counters_more;
use super::enters::{in_the_graveyard, in_the_main_phase_of, its_trigger_is_aimed, its_trigger_is_on_the_stack, A_CREATURE, A_ZOMBIE};
use super::lords::{an_answer, is_offered_exactly, is_refused, is_used, the_activation};
use super::sacrifices::discards;
use super::steps::{before_the_turn_of, nothing_has_triggered, on_the_battlefield, the_upkeep_begins};
use super::walkers::{is_no_answer, AN_AUTOMATON};
use super::*;
use crate::actions::ResolvedChoice;
use crate::cards::isd::{
    butchers_cleaver::ButchersCleaver, cackling_counterpart::CacklingCounterpart, daybreak_ranger::DaybreakRanger, diregraf_ghoul::DiregrafGhoul,
    fiend_hunter::FiendHunter, grasp_of_phantoms::GraspOfPhantoms, grimoire_of_the_dead::GrimoireOfTheDead, moan_of_the_unhallowed::MoanOfTheUnhallowed,
    naturalize::Naturalize, purify_the_grave::PurifyTheGrave, silent_departure::SilentDeparture, spectral_flight::SpectralFlight,
    unbreathing_horde::UnbreathingHorde, unburial_rites::UnburialRites, village_bell_ringer::VillageBellRinger,
};
use crate::cards::{doom_blade::DoomBlade, lightning_bolt::LightningBolt, swords_to_plowshares::SwordsToPlowshares};
use crate::state::{AwaitingAction, ResolutionChoiceKind, StackEntry};
use crate::types::{Color, CounterType};

// ---------------------------------------------------------------------
// What the rows of this module play
// ---------------------------------------------------------------------

/// The player `by` names, once the other has passed if it is they who
/// have priority, casts `spell`, their card of the Oracle's name `name`,
/// at `targets` for its printed cost; each player passes and it resolves
/// (CR 117.4), before whatever was on the stack under it. `expected` is
/// changed to that spell resolved and to nothing else: what it does, and
/// what has triggered, is the row's to say.
fn is_cast_by(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, by: u8, (spell, name): (ObjectId, &str), targets: Vec<Target>) {
    comes_to_have_priority(state, registry, PlayerId(by));
    mana_for_symbols(state, PlayerId(by), oracle::cost(name));
    casts(state, registry, spell, targets);
    play(state, registry, &Action::PassPriority);
    assert!(state.priority_player == Some(PlayerId(1 - by)));
    play(state, registry, &Action::PassPriority);
    to_the_next_decision(state, registry);
    expected.has_resolved(spell, Cast { by, flashback: false }, state.active_player);
}

/// `id`, a creature, is put into its owner's graveyard from the
/// battlefield: a creature has died this turn (CR 700.4). `expected` is
/// changed to that.
fn has_died(expected: &mut Everything, id: ObjectId) {
    let owner = expected.of(id).owner;
    expected.is_buried(id, owner.0);
    expected.a_creature_died = true;
}

/// `id`, a card in exile or in a hand or on the stack, is on the
/// battlefield as a card that prints `printed` is, under the player
/// `under` names, whoever owns it: untapped, undamaged, with no counter,
/// nothing attached to it or it to anything, its front face up, and come
/// under that player's control this turn. `expected` is changed to that.
fn is_there(expected: &mut Everything, id: ObjectId, printed: Printed, under: u8) {
    let seen = expected.of(id);
    *seen = Seen { controller: PlayerId(under), ..printed.on_the_battlefield(*seen, 0) };
}

/// The top of the stack is a trigger of `source`, aimed at `target` if it
/// has one, and there are `depth` things on the stack; nothing is asked,
/// and priority is the active player's (CR 603.3b, 117.3b).
fn the_top_is_a_trigger_of(state: &GameState, source: ObjectId, target: Option<Target>, depth: usize) {
    assert!(state.awaiting_action.is_none() && state.stack.len() == depth && state.priority_player == Some(state.active_player));
    match &state.stack[depth - 1] {
        StackEntry::Trigger(trigger) => {
            assert!(trigger.source.id == source && trigger.source.chosen_targets.len() == usize::from(target.is_some()));
            if let Some(target) = target {
                assert!(trigger.source.chosen_targets[0] == target);
            }
        }
        _ => panic!("a trigger is on top of the stack"),
    }
}

/// Each player passes and the trigger of `source` on top of the stack
/// resolves as far as its "you may": the engine asks `controller`
/// whether, naming the one target `prey` and nothing else, the whole game
/// otherwise as `expected` has it with the trigger off the stack; and is
/// answered `yes`. After, nothing is asked, and priority is the active
/// player's. `expected` is changed to the trigger resolved and to nothing
/// else: what was exiled, and what has triggered on that, is the row's to
/// say.
fn the_top_asks_whether(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, (source, controller): (ObjectId, u8), (prey, yes): (ObjectId, bool)) {
    let depth = state.stack.len();
    play(state, registry, &Action::PassPriority);
    assert!(state.stack.len() == depth && state.awaiting_action.is_none());
    play(state, registry, &Action::PassPriority);
    to_the_next_decision(state, registry);
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, source: asked_of, choice: ResolutionChoiceKind::ChooseTarget { options, optional, .. } }) => {
            assert!(*player == PlayerId(controller) && *asked_of == source && *optional);
            assert!(options.len() == 1 && options[0] == Target::Object(prey));
        }
        _ => panic!("the engine asks whether"),
    }
    expected.stack = depth - 1;
    expected.priority = Some(state.active_player);
    expected.asked = true;
    assert!(the_same(&everything(state, registry), expected));
    expected.asked = false;
    let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(yes.then_some(Target::Object(prey))) };
    play(state, registry, &answer);
    std::mem::forget(answer);
    to_the_next_decision(state, registry);
    assert!(state.awaiting_action.is_none() && state.priority_player == Some(state.active_player));
}

// ---------------------------------------------------------------------
// Fiend Hunter
// ---------------------------------------------------------------------

const HUNTER: &str = "Fiend Hunter";
const GRIMOIRE: &str = "Grimoire of the Dead";

/// The player `by` names, whose main phase it is, casts `hunter`, their
/// Fiend Hunter, for its printed cost, and it resolves: it is on the
/// battlefield as the Oracle prints it, and "When this creature enters,
/// you may exile another target creature." has triggered. The engine
/// offers its controller each of `options` as a target and nothing else,
/// or, there being only one, aims it there unasked (CR 603.3d), and the
/// trigger is on the stack at `prey`. `expected` is changed to that.
fn a_hunter_enters(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, (hunter, by): (ObjectId, u8), options: &[ObjectId], prey: ObjectId) {
    let printed = oracle::printed(HUNTER);
    mana_for_symbols(state, PlayerId(by), printed.cost);
    casts(state, registry, hunter, Vec::new());
    play(state, registry, &Action::PassPriority);
    play(state, registry, &Action::PassPriority);
    to_the_next_decision(state, registry);
    is_there_as_printed(state, registry, hunter, printed, PlayerId(by));
    is_there(expected, hunter, printed, by);
    if options.len() > 1 {
        expected.asked = true;
        assert!(the_same(&everything(state, registry), expected));
        expected.asked = false;
        its_trigger_is_aimed(state, registry, hunter, options, &[], Target::Object(prey));
    }
    its_trigger_is_on_the_stack(state, hunter, Some(Target::Object(prey)));
    expected.stack = 1;
    assert!(the_same(&everything(state, registry), expected));
}

/// The same ([`a_hunter_enters`]), and the trigger resolves with its
/// controller answering that they do exile `prey`: it is in exile and
/// nothing else has changed, or, if it was a token, it is nowhere (CR
/// 111.7). `expected` is changed to that.
fn hunts(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, (hunter, by): (ObjectId, u8), options: &[ObjectId], prey: ObjectId) {
    a_hunter_enters(state, registry, expected, (hunter, by), options, prey);
    the_top_asks_whether(state, registry, expected, (hunter, by), (prey, true));
    if expected.of(prey).token {
        expected.objects[usize::try_from(prey.0).expect("a small id")] = None;
    } else {
        expected.goes_to(prey, Zone::Exile);
    }
}

/// Doom Blade, cast by the player `by` names at the creature `target`,
/// destroys it as it resolves, and is itself put into its owner's graveyard
/// after, as the last part of its resolution (CR 608.2n): the creature is
/// the lower of the two where one player owns both. `expected` is changed to
/// that.
fn is_doom_bladed(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, (blade, by): (ObjectId, u8), target: ObjectId) {
    has_died(expected, target);
    is_cast_by(state, registry, expected, by, (blade, "Doom Blade"), vec![Target::Object(target)]);
}

/// The other player's Doom Blade destroys `hunter`, whose controller is
/// not the player `by` who casts it, and "When this creature leaves the
/// battlefield" has triggered: it is on top of the stack with no target,
/// and what the Hunter exiled is where it was. `expected` is changed to
/// that.
fn the_hunter_is_slain(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, (blade, by): (ObjectId, u8), hunter: ObjectId) {
    let depth = state.stack.len();
    is_doom_bladed(state, registry, expected, (blade, by), hunter);
    expected.stack = depth + 1;
    the_top_is_a_trigger_of(state, hunter, None, depth + 1);
    assert!(the_same(&everything(state, registry), expected));
}

/// How Fiend Hunter leaves the battlefield in a row of
/// [`fiend_hunter_leaves`].
#[derive(Clone, Copy, PartialEq)]
enum Leaves {
    /// The other player destroys it with Doom Blade.
    Destroyed,
    /// The other player's Lightning Bolt deals it 3 damage, its toughness.
    DealtLethalDamage,
    /// The other player exiles it with Swords to Plowshares.
    Exiled,
    /// Its controller returns it to its owner's hand with Silent
    /// Departure.
    ReturnedToHand,
    /// Its controller puts it on top of its owner's library with Grasp of
    /// Phantoms.
    PutOnTopOfTheLibrary,
}

/// Fiend Hunter, {1}{W}{W}, a 1/3: "When this creature enters, you may
/// exile another target creature." and "When this creature leaves the
/// battlefield, return the exiled card to the battlefield under its
/// owner's control."
///
/// The player `whose` names casts it in their main phase. On the
/// battlefield are a 2/2 creature, `owner`'s card under `controller`,
/// tapped, with 1 damage marked on it, a +1/+1 counter, Spectral Flight
/// and Butcher's Cleaver attached to it, the two of them the Hunter's
/// controller's; and another 2/2 of the other player's. The trigger is
/// aimed at the first and resolved with a yes: the creature is in exile,
/// the Aura in its owner's graveyard and the Equipment on the battlefield
/// attached to nothing (CR 704.5m, 704.5n; the ruling of 2018-12-07:
/// "Auras attached to the exiled creature will be put into their owners'
/// graveyards. Equipment attached to the exiled creature will become
/// unattached and remain on the battlefield. Any counters on the exiled
/// creature will cease to exist.").
///
/// The Hunter leaves the battlefield as `how` says: to a graveyard, to
/// exile, to a hand or to a library, it has left (603.6c), and the second
/// ability is on the stack, the creature still in exile. Each player
/// passes and it resolves: the creature is on the battlefield under its
/// owner's control, whichever player controlled it when it was exiled and
/// whoever exiled it; it is a new object (400.7; the same ruling: "Once
/// the exiled creature returns, it's considered a new object with no
/// relation to the object that it was."): untapped, undamaged, with no
/// counter and nothing attached, a 2/2, and new there. Nothing else of
/// the game has changed.
fn fiend_hunter_leaves((how, (owner, controller), whose): (Leaves, (u8, u8), u8)) {
    let (mut registry, mut state, card) = board(Box::new(FiendHunter));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let prey = a_creature_of(&mut state, &mut registry, A_CREATURE, owner);
    let beside = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    let flight = registry.register(Box::new(SpectralFlight));
    let flight = on_the_battlefield(&mut state, &registry, flight, whose);
    let cleaver = registry.register(Box::new(ButchersCleaver));
    let cleaver = on_the_battlefield(&mut state, &registry, cleaver, whose);
    state.attach(flight, prey);
    state.attach(cleaver, prey);
    let o = state.get_object_mut(prey).expect("just created");
    o.controller = PlayerId(controller);
    o.tapped = true;
    o.damage_marked = 1;
    o.counters.insert(CounterType::PlusOnePlusOne, 1);
    let (answer, name): (Box<dyn CardBehavior>, _) = match how {
        Leaves::Destroyed => (Box::new(DoomBlade), "Doom Blade"),
        Leaves::DealtLethalDamage => (Box::new(LightningBolt), "Lightning Bolt"),
        Leaves::Exiled => (Box::new(SwordsToPlowshares), "Swords to Plowshares"),
        Leaves::ReturnedToHand => (Box::new(SilentDeparture), "Silent Departure"),
        Leaves::PutOnTopOfTheLibrary => (Box::new(GraspOfPhantoms), "Grasp of Phantoms"),
    };
    let by = if matches!(how, Leaves::ReturnedToHand | Leaves::PutOnTopOfTheLibrary) { whose } else { other };
    let answer = an_answer(&mut state, &mut registry, answer, by);
    let hunter = state.create_card(card, you, Zone::Hand, &registry);
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    hunts(&mut state, &registry, &mut expected, (hunter, whose), &[prey, beside], prey);
    expected.is_buried(flight, whose);
    expected.of(cleaver).attached_to = None;
    nothing_has_triggered(&state, &registry, &expected);

    is_cast_by(&mut state, &registry, &mut expected, by, (answer, name), vec![Target::Object(hunter)]);
    match how {
        Leaves::Destroyed | Leaves::DealtLethalDamage => {
            // The spell that did it was still resolving as it died, or
            // its damage was found after: the order the two reach their
            // owners' graveyards in is of two graveyards.
            has_died(&mut expected, hunter);
        }
        Leaves::Exiled => {
            expected.goes_to(hunter, Zone::Exile);
            // "Its controller gains life equal to its power."
            expected.players[usize::from(whose)].life += 1;
        }
        Leaves::ReturnedToHand => expected.goes_to(hunter, Zone::Hand),
        Leaves::PutOnTopOfTheLibrary => expected.is_put_on_top(hunter, whose),
    }
    its_trigger_is_on_the_stack(&state, hunter, None);
    expected.stack = 1;
    assert!(the_same(&everything(&state, &registry), &expected));

    the_top_resolves(&mut state, &registry, &mut expected);
    is_there(&mut expected, prey, what_it_prints(A_CREATURE), owner);
    nothing_has_triggered(&state, &registry, &expected);
    has_what_is_printed(&state, &registry, prey, what_it_prints(A_CREATURE));
    std::mem::forget((registry, state));
}

through_the_stack! {
    fiend_hunter_destroyed_returns_the_other_players_creature: fiend_hunter_leaves((Leaves::Destroyed, (1, 1), 0));
    fiend_hunter_of_the_second_player_destroyed_returns_the_first_players_creature: fiend_hunter_leaves((Leaves::Destroyed, (0, 0), 1));
    fiend_hunter_destroyed_returns_its_controllers_own_creature: fiend_hunter_leaves((Leaves::Destroyed, (0, 0), 0));
    fiend_hunter_destroyed_returns_its_controllers_own_card_that_the_other_player_controlled: fiend_hunter_leaves((Leaves::Destroyed, (0, 1), 0));
    fiend_hunter_destroyed_returns_the_other_players_card_that_its_controller_controlled: fiend_hunter_leaves((Leaves::Destroyed, (1, 0), 0));
    fiend_hunter_of_the_second_player_destroyed_returns_the_first_players_card_they_controlled: fiend_hunter_leaves((Leaves::Destroyed, (0, 1), 1));
    fiend_hunter_dealt_lethal_damage_returns_the_creature: fiend_hunter_leaves((Leaves::DealtLethalDamage, (1, 1), 0));
    fiend_hunter_exiled_itself_returns_the_creature: fiend_hunter_leaves((Leaves::Exiled, (1, 1), 0));
    fiend_hunter_of_the_second_player_exiled_itself_returns_the_creature: fiend_hunter_leaves((Leaves::Exiled, (0, 0), 1));
    fiend_hunter_returned_to_its_owners_hand_returns_the_creature: fiend_hunter_leaves((Leaves::ReturnedToHand, (1, 1), 0));
    fiend_hunter_of_the_second_player_returned_to_its_owners_hand_returns_the_creature: fiend_hunter_leaves((Leaves::ReturnedToHand, (0, 0), 1));
    fiend_hunter_put_on_top_of_its_owners_library_returns_the_creature: fiend_hunter_leaves((Leaves::PutOnTopOfTheLibrary, (1, 1), 0));
}

/// Fiend Hunter exiles a creature token and is destroyed (the ruling of
/// 2018-12-07: "If a token is exiled this way, it won't return to the
/// battlefield.").
///
/// The player `whose` names makes two 2/2 Zombie tokens with Moan of the
/// Unhallowed ("Create two 2/2 black Zombie creature tokens."), casts the
/// Hunter and exiles one of the two: it ceases to exist (CR 111.7). The
/// other player destroys the Hunter, the second ability is on the stack
/// and resolves, and nothing returns: the other token is as it was.
fn fiend_hunter_exiles_a_token(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(FiendHunter));
    let you = PlayerId(whose);
    let moan = an_answer(&mut state, &mut registry, Box::new(MoanOfTheUnhallowed), whose);
    let blade = an_answer(&mut state, &mut registry, Box::new(DoomBlade), 1 - whose);
    let hunter = state.create_card(card, you, Zone::Hand, &registry);
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);
    is_cast_by(&mut state, &registry, &mut expected, whose, (moan, "Moan of the Unhallowed"), Vec::new());
    let (one, two) = (ObjectId(hunter.0 + 1), ObjectId(hunter.0 + 2));
    expected.is_a_new_token(one, whose, (2, 2));
    expected.is_a_new_token(two, whose, (2, 2));
    nothing_has_triggered(&state, &registry, &expected);

    hunts(&mut state, &registry, &mut expected, (hunter, whose), &[one, two], one);
    nothing_has_triggered(&state, &registry, &expected);
    the_hunter_is_slain(&mut state, &registry, &mut expected, (blade, 1 - whose), hunter);
    the_top_resolves(&mut state, &registry, &mut expected);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// Fiend Hunter is destroyed with its first ability on the stack, aimed at
/// the other player's creature (the ruling of 2018-12-07: "If Fiend Hunter
/// leaves the battlefield before its first ability has resolved, its
/// second ability will trigger and do nothing. Then its first ability will
/// resolve and exile the target creature indefinitely.").
///
/// The second ability goes on the stack above the first and resolves with
/// nothing done. The first is not undone by its source being gone (CR
/// 113.7a): its controller is asked whether, and with a yes the creature
/// is in exile, with nothing on the stack to bring it back; with a no
/// (`yes`) it is as it was.
///
/// Then the Hunter's controller returns its card to the battlefield with
/// Unburial Rites, exiles nothing with it, and it is destroyed again: what
/// that Hunter exiled is nothing, and the creature the first one exiled is
/// not "the exiled card" (400.7, 607.2a): it stays in exile.
fn fiend_hunter_is_gone_first((yes, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(FiendHunter));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let prey = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    let beside = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    let blades = [
        an_answer(&mut state, &mut registry, Box::new(DoomBlade), other),
        an_answer(&mut state, &mut registry, Box::new(LightningBolt), other),
    ];
    let rites = an_answer(&mut state, &mut registry, Box::new(UnburialRites), whose);
    let hunter = state.create_card(card, you, Zone::Hand, &registry);
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    a_hunter_enters(&mut state, &registry, &mut expected, (hunter, whose), &[prey, beside], prey);
    the_hunter_is_slain(&mut state, &registry, &mut expected, (blades[0], other), hunter);
    the_top_resolves(&mut state, &registry, &mut expected);
    the_top_is_a_trigger_of(&state, hunter, Some(Target::Object(prey)), 1);
    assert!(the_same(&everything(&state, &registry), &expected));
    the_top_asks_whether(&mut state, &registry, &mut expected, (hunter, whose), (prey, yes));
    if yes {
        expected.goes_to(prey, Zone::Exile);
    }
    nothing_has_triggered(&state, &registry, &expected);

    is_cast_by(&mut state, &registry, &mut expected, whose, (rites, "Unburial Rites"), vec![Target::Object(hunter)]);
    expected.leaves_the_graveyard(hunter, whose);
    is_there(&mut expected, hunter, oracle::printed(HUNTER), whose);
    if !yes {
        expected.asked = true;
        assert!(the_same(&everything(&state, &registry), &expected));
        expected.asked = false;
        its_trigger_is_aimed(&mut state, &registry, hunter, &[prey, beside], &[], Target::Object(beside));
    }
    expected.stack = 1;
    the_top_is_a_trigger_of(&state, hunter, Some(Target::Object(beside)), 1);
    the_top_asks_whether(&mut state, &registry, &mut expected, (hunter, whose), (beside, false));
    nothing_has_triggered(&state, &registry, &expected);
    is_cast_by(&mut state, &registry, &mut expected, other, (blades[1], "Lightning Bolt"), vec![Target::Object(hunter)]);
    has_died(&mut expected, hunter);
    expected.stack = 1;
    the_top_is_a_trigger_of(&state, hunter, None, 1);
    the_top_resolves(&mut state, &registry, &mut expected);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// Why Fiend Hunter has exiled nothing in a row of
/// [`fiend_hunter_has_exiled_nothing`].
#[derive(Clone, Copy, PartialEq)]
enum Nothing {
    /// Its controller, asked whether, says no.
    ItsControllerSaidNo,
    /// There was no other creature to target, and the first ability was
    /// not put on the stack (CR 603.3d).
    NoOtherCreature,
    /// The creature it was aimed at is destroyed in response, and the
    /// first ability does not resolve (608.2b).
    TheTargetIsDestroyedInResponse,
}

/// Fiend Hunter leaves the battlefield having exiled nothing, for the
/// reason `why` gives, with a creature card of the other player's in exile
/// that something else put there. The second ability triggers all the
/// same, is on the stack and resolves, and does nothing: there is no
/// "exiled card" (CR 607.2a: "The second ability refers only to cards in
/// the exile zone that were put there as a result of an instruction to
/// exile them in the first ability."). The card in exile stays there, and
/// so does a creature that died in the graveyard.
fn fiend_hunter_has_exiled_nothing((why, whose): (Nothing, u8)) {
    let (mut registry, mut state, card) = board(Box::new(FiendHunter));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let prey = (why != Nothing::NoOtherCreature).then(|| a_creature_of(&mut state, &mut registry, A_CREATURE, other));
    a_card_of(&mut state, &mut registry, A_CREATURE, other, Zone::Exile);
    let blade = an_answer(&mut state, &mut registry, Box::new(DoomBlade), other);
    let bolt = an_answer(&mut state, &mut registry, Box::new(LightningBolt), whose);
    let hunter = state.create_card(card, you, Zone::Hand, &registry);
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    if let Some(prey) = prey {
        a_hunter_enters(&mut state, &registry, &mut expected, (hunter, whose), &[prey], prey);
        if why == Nothing::TheTargetIsDestroyedInResponse {
            is_cast_by(&mut state, &registry, &mut expected, whose, (bolt, "Lightning Bolt"), vec![Target::Object(prey)]);
            has_died(&mut expected, prey);
            the_top_is_a_trigger_of(&state, hunter, Some(Target::Object(prey)), 1);
            the_top_resolves(&mut state, &registry, &mut expected);
        } else {
            the_top_asks_whether(&mut state, &registry, &mut expected, (hunter, whose), (prey, false));
        }
    } else {
        let printed = oracle::printed(HUNTER);
        mana_for_symbols(&mut state, you, printed.cost);
        cast_and_resolve(&mut state, &registry, hunter, Vec::new());
        is_there(&mut expected, hunter, printed, whose);
    }
    nothing_has_triggered(&state, &registry, &expected);

    the_hunter_is_slain(&mut state, &registry, &mut expected, (blade, other), hunter);
    the_top_resolves(&mut state, &registry, &mut expected);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// Two Fiend Hunters of the player `whose` names, cast one after the
/// other, each exiling a creature of the other player's. The first cast is
/// destroyed, or the second (`the_second_first`): the card that Hunter
/// exiled returns and the other's stays in exile (CR 607.2a). Then the
/// other Hunter is destroyed too, and its card returns.
fn two_fiend_hunters((the_second_first, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(FiendHunter));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let prey = [
        a_creature_of(&mut state, &mut registry, A_CREATURE, other),
        a_creature_of(&mut state, &mut registry, A_CREATURE, other),
    ];
    let blades = [
        an_answer(&mut state, &mut registry, Box::new(DoomBlade), other),
        an_answer(&mut state, &mut registry, Box::new(DoomBlade), other),
    ];
    let hunters = [state.create_card(card, you, Zone::Hand, &registry), state.create_card(card, you, Zone::Hand, &registry)];
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    hunts(&mut state, &registry, &mut expected, (hunters[0], whose), &[prey[0], prey[1]], prey[0]);
    hunts(&mut state, &registry, &mut expected, (hunters[1], whose), &[hunters[0], prey[1]], prey[1]);
    nothing_has_triggered(&state, &registry, &expected);

    for (n, blade) in blades.into_iter().enumerate() {
        let gone = if the_second_first { 1 - n } else { n };
        the_hunter_is_slain(&mut state, &registry, &mut expected, (blade, other), hunters[gone]);
        the_top_resolves(&mut state, &registry, &mut expected);
        is_there(&mut expected, prey[gone], what_it_prints(A_CREATURE), other);
        nothing_has_triggered(&state, &registry, &expected);
    }
    std::mem::forget((registry, state));
}

/// A Fiend Hunter exiled by a Fiend Hunter. The player `whose` names casts
/// one and exiles the other player's 2/2 with it, and then a second, with
/// which they exile the first: the first has left the battlefield, and the
/// 2/2 returns under its owner's control.
///
/// The other player destroys the second Hunter, and the first returns to
/// the battlefield. It is a new object with no relation to what it was (CR
/// 400.7; the ruling of 2018-12-07), and "When this creature enters" has
/// triggered for it: its controller may exile the 2/2 again, and does. The
/// other player destroys it in turn, and the 2/2 returns a second time.
fn a_fiend_hunter_exiles_a_fiend_hunter(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(FiendHunter));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let prey = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    let blades = [
        an_answer(&mut state, &mut registry, Box::new(DoomBlade), other),
        an_answer(&mut state, &mut registry, Box::new(DoomBlade), other),
    ];
    let hunters = [state.create_card(card, you, Zone::Hand, &registry), state.create_card(card, you, Zone::Hand, &registry)];
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    hunts(&mut state, &registry, &mut expected, (hunters[0], whose), &[prey], prey);
    nothing_has_triggered(&state, &registry, &expected);
    hunts(&mut state, &registry, &mut expected, (hunters[1], whose), &[hunters[0]], hunters[0]);
    expected.stack = 1;
    the_top_is_a_trigger_of(&state, hunters[0], None, 1);
    assert!(the_same(&everything(&state, &registry), &expected));
    the_top_resolves(&mut state, &registry, &mut expected);
    is_there(&mut expected, prey, what_it_prints(A_CREATURE), other);
    nothing_has_triggered(&state, &registry, &expected);

    the_hunter_is_slain(&mut state, &registry, &mut expected, (blades[0], other), hunters[1]);
    the_top_resolves(&mut state, &registry, &mut expected);
    is_there(&mut expected, hunters[0], oracle::printed(HUNTER), whose);
    expected.stack = 1;
    the_top_is_a_trigger_of(&state, hunters[0], Some(Target::Object(prey)), 1);
    assert!(the_same(&everything(&state, &registry), &expected));
    the_top_asks_whether(&mut state, &registry, &mut expected, (hunters[0], whose), (prey, true));
    expected.goes_to(prey, Zone::Exile);
    nothing_has_triggered(&state, &registry, &expected);

    the_hunter_is_slain(&mut state, &registry, &mut expected, (blades[1], other), hunters[0]);
    the_top_resolves(&mut state, &registry, &mut expected);
    is_there(&mut expected, prey, what_it_prints(A_CREATURE), other);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// Fiend Hunter is destroyed having exiled a creature of the other
/// player's, and with its second ability on the stack the player `by`
/// names answers with Grimoire of the Dead, three study counters on it:
/// "{T}, Remove three study counters from Grimoire of the Dead and
/// sacrifice it: Put all creature cards from all graveyards onto the
/// battlefield under your control." The Hunter is the one creature card
/// there, and is on the battlefield under that player's control, a new
/// object (CR 400.7), its own first ability triggered and aimed at the one
/// other creature. They exile it, or do not (`exiles_again`).
///
/// Then the ability of the Hunter that died resolves. It was on the stack
/// apart from its source (113.7a), and "the exiled card" is the one that
/// Hunter exiled, by what is last known of it (608.2h, 607.2a): the first
/// creature returns, and what the new Hunter exiled stays in exile. The
/// new Hunter is destroyed after, and only then its creature returns.
fn fiend_hunter_is_brought_back((exiles_again, by, whose): (bool, u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(FiendHunter));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let first = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    let second = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    let grimoire = registry.register(Box::new(GrimoireOfTheDead));
    let grimoire = on_the_battlefield(&mut state, &registry, grimoire, by);
    state.get_object_mut(grimoire).expect("just created").counters.insert(CounterType::Study, 3);
    let blade = an_answer(&mut state, &mut registry, Box::new(DoomBlade), other);
    let bolt = an_answer(&mut state, &mut registry, Box::new(LightningBolt), other);
    let hunter = state.create_card(card, you, Zone::Hand, &registry);
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    hunts(&mut state, &registry, &mut expected, (hunter, whose), &[first, second], first);
    the_hunter_is_slain(&mut state, &registry, &mut expected, (blade, other), hunter);
    comes_to_have_priority(&mut state, &registry, PlayerId(by));
    expected.is_buried(grimoire, by);
    is_used(&mut state, &registry, &mut expected, grimoire, (GRIMOIRE, 1));
    the_top_resolves(&mut state, &registry, &mut expected);
    expected.leaves_the_graveyard(hunter, whose);
    is_there(&mut expected, hunter, oracle::printed(HUNTER), by);
    expected.stack = 2;
    the_top_is_a_trigger_of(&state, hunter, Some(Target::Object(second)), 2);
    assert!(the_same(&everything(&state, &registry), &expected));
    the_top_asks_whether(&mut state, &registry, &mut expected, (hunter, by), (second, exiles_again));
    if exiles_again {
        expected.goes_to(second, Zone::Exile);
    }
    the_top_is_a_trigger_of(&state, hunter, None, 1);
    assert!(the_same(&everything(&state, &registry), &expected));

    the_top_resolves(&mut state, &registry, &mut expected);
    is_there(&mut expected, first, what_it_prints(A_CREATURE), other);
    nothing_has_triggered(&state, &registry, &expected);

    is_cast_by(&mut state, &registry, &mut expected, other, (bolt, "Lightning Bolt"), vec![Target::Object(hunter)]);
    has_died(&mut expected, hunter);
    expected.stack = 1;
    the_top_is_a_trigger_of(&state, hunter, None, 1);
    assert!(the_same(&everything(&state, &registry), &expected));
    the_top_resolves(&mut state, &registry, &mut expected);
    if exiles_again {
        is_there(&mut expected, second, what_it_prints(A_CREATURE), other);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// Fiend Hunter is destroyed with its first ability on the stack, aimed at
/// the other player's one creature, and its second has resolved and done
/// nothing. In response to the first, its controller, the player `whose`
/// names, brings it back with Grimoire of the Dead: a new Fiend Hunter (CR
/// 400.7), whose own first ability is aimed at that creature too, and
/// exiles nothing, its controller saying no.
///
/// The first ability of the one that died resolves, and exiles the
/// creature. The Hunter on the battlefield did not exile it, and destroyed
/// in its turn returns nothing: "the exiled card" is only a card its own
/// first ability exiled (607.2a).
fn fiend_hunter_is_replaced_before_it_exiles(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(FiendHunter));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let prey = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    let grimoire = registry.register(Box::new(GrimoireOfTheDead));
    let grimoire = on_the_battlefield(&mut state, &registry, grimoire, whose);
    state.get_object_mut(grimoire).expect("just created").counters.insert(CounterType::Study, 3);
    let blade = an_answer(&mut state, &mut registry, Box::new(DoomBlade), other);
    let bolt = an_answer(&mut state, &mut registry, Box::new(LightningBolt), other);
    let hunter = state.create_card(card, you, Zone::Hand, &registry);
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    a_hunter_enters(&mut state, &registry, &mut expected, (hunter, whose), &[prey], prey);
    the_hunter_is_slain(&mut state, &registry, &mut expected, (blade, other), hunter);
    the_top_resolves(&mut state, &registry, &mut expected);
    comes_to_have_priority(&mut state, &registry, you);
    expected.is_buried(grimoire, whose);
    is_used(&mut state, &registry, &mut expected, grimoire, (GRIMOIRE, 1));
    the_top_resolves(&mut state, &registry, &mut expected);
    expected.leaves_the_graveyard(hunter, whose);
    is_there(&mut expected, hunter, oracle::printed(HUNTER), whose);
    expected.stack = 2;
    the_top_is_a_trigger_of(&state, hunter, Some(Target::Object(prey)), 2);
    the_top_asks_whether(&mut state, &registry, &mut expected, (hunter, whose), (prey, false));
    the_top_is_a_trigger_of(&state, hunter, Some(Target::Object(prey)), 1);
    assert!(the_same(&everything(&state, &registry), &expected));
    the_top_asks_whether(&mut state, &registry, &mut expected, (hunter, whose), (prey, true));
    expected.goes_to(prey, Zone::Exile);
    nothing_has_triggered(&state, &registry, &expected);

    is_cast_by(&mut state, &registry, &mut expected, other, (bolt, "Lightning Bolt"), vec![Target::Object(hunter)]);
    has_died(&mut expected, hunter);
    expected.stack = 1;
    the_top_is_a_trigger_of(&state, hunter, None, 1);
    assert!(the_same(&everything(&state, &registry), &expected));
    the_top_resolves(&mut state, &registry, &mut expected);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// A token that is a copy of Fiend Hunter exiles and is destroyed. The
/// player `whose` names casts Cackling Counterpart ("Create a token that's
/// a copy of target creature you control.") at their Fiend Hunter, there
/// since before this turn; the token's own first ability triggers as it
/// enters, and exiles the other player's 2/2.
///
/// The other player destroys the token. It has left the battlefield, and
/// its second ability is on the stack; the token has ceased to exist (CR
/// 704.5d), and the ability returns what it had exiled all the same
/// (113.7a). The Hunter it was a copy of is on the battlefield as it was.
fn a_token_fiend_hunter(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(FiendHunter));
    let other = 1 - whose;
    let hunter = on_the_battlefield(&mut state, &registry, card, whose);
    let prey = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    let counterpart = an_answer(&mut state, &mut registry, Box::new(CacklingCounterpart), whose);
    let blade = an_answer(&mut state, &mut registry, Box::new(DoomBlade), other);
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    is_cast_by(&mut state, &registry, &mut expected, whose, (counterpart, "Cackling Counterpart"), vec![Target::Object(hunter)]);
    let token = the_new_object(&state, &expected);
    expected.is_a_new_token(token, whose, (1, 3));
    has_what_is_printed(&state, &registry, token, oracle::printed(HUNTER));
    expected.asked = true;
    assert!(the_same(&everything(&state, &registry), &expected));
    expected.asked = false;
    its_trigger_is_aimed(&mut state, &registry, token, &[hunter, prey], &[], Target::Object(prey));
    expected.stack = 1;
    the_top_is_a_trigger_of(&state, token, Some(Target::Object(prey)), 1);
    the_top_asks_whether(&mut state, &registry, &mut expected, (token, whose), (prey, true));
    expected.goes_to(prey, Zone::Exile);
    nothing_has_triggered(&state, &registry, &expected);

    is_cast_by(&mut state, &registry, &mut expected, other, (blade, "Doom Blade"), vec![Target::Object(token)]);
    expected.objects[usize::try_from(token.0).expect("a small id")] = None;
    expected.a_creature_died = true;
    expected.stack = 1;
    the_top_is_a_trigger_of(&state, token, None, 1);
    assert!(the_same(&everything(&state, &registry), &expected));
    the_top_resolves(&mut state, &registry, &mut expected);
    is_there(&mut expected, prey, what_it_prints(A_CREATURE), other);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    fiend_hunter_destroyed_returns_no_token_it_exiled: fiend_hunter_exiles_a_token(0);
    fiend_hunter_of_the_second_player_destroyed_returns_no_token_it_exiled: fiend_hunter_exiles_a_token(1);
    fiend_hunter_destroyed_before_its_first_ability_resolves_exiles_the_creature_for_good: fiend_hunter_is_gone_first((true, 0));
    fiend_hunter_of_the_second_player_destroyed_before_its_first_ability_resolves_exiles_the_creature_for_good: fiend_hunter_is_gone_first((true, 1));
    fiend_hunter_destroyed_before_its_first_ability_resolves_may_exile_nothing: fiend_hunter_is_gone_first((false, 0));
    fiend_hunter_whose_controller_said_no_returns_nothing: fiend_hunter_has_exiled_nothing((Nothing::ItsControllerSaidNo, 0));
    fiend_hunter_of_the_second_player_whose_controller_said_no_returns_nothing: fiend_hunter_has_exiled_nothing((Nothing::ItsControllerSaidNo, 1));
    fiend_hunter_that_entered_alone_returns_nothing: fiend_hunter_has_exiled_nothing((Nothing::NoOtherCreature, 0));
    fiend_hunter_whose_target_was_destroyed_in_response_returns_nothing: fiend_hunter_has_exiled_nothing((Nothing::TheTargetIsDestroyedInResponse, 0));
    fiend_hunter_and_another_the_first_destroyed_returns_only_what_it_exiled: two_fiend_hunters((false, 0));
    fiend_hunter_and_another_the_second_destroyed_returns_only_what_it_exiled: two_fiend_hunters((true, 0));
    fiend_hunter_and_another_of_the_second_players_each_return_what_they_exiled: two_fiend_hunters((false, 1));
    fiend_hunter_exiled_by_a_fiend_hunter_returns_what_it_exiled_and_comes_back: a_fiend_hunter_exiles_a_fiend_hunter(0);
    fiend_hunter_of_the_second_player_exiled_by_a_fiend_hunter_returns_what_it_exiled_and_comes_back: a_fiend_hunter_exiles_a_fiend_hunter(1);
    fiend_hunter_brought_back_with_its_ability_on_the_stack_returns_what_the_one_that_died_exiled: fiend_hunter_is_brought_back((true, 0, 0));
    fiend_hunter_brought_back_with_its_ability_on_the_stack_and_exiling_nothing_returns_what_it_had_exiled: fiend_hunter_is_brought_back((false, 0, 0));
    fiend_hunter_brought_back_by_the_other_player_returns_what_the_one_that_died_exiled: fiend_hunter_is_brought_back((true, 1, 0));
    fiend_hunter_of_the_second_player_brought_back_returns_what_the_one_that_died_exiled: fiend_hunter_is_brought_back((true, 1, 1));
    fiend_hunter_brought_back_before_its_first_ability_resolves_never_exiled_the_creature: fiend_hunter_is_replaced_before_it_exiles(0);
    fiend_hunter_of_the_second_player_brought_back_before_its_first_ability_resolves_never_exiled_the_creature: fiend_hunter_is_replaced_before_it_exiles(1);
    fiend_hunter_copied_by_a_token_that_is_destroyed_returns_what_the_token_exiled: a_token_fiend_hunter(0);
    fiend_hunter_copied_by_a_token_of_the_second_players_returns_what_the_token_exiled: a_token_fiend_hunter(1);
}

// ---------------------------------------------------------------------
// Grimoire of the Dead
// ---------------------------------------------------------------------

/// The permanent `id` has the characteristics of a card the Oracle or a
/// plain card prints, `name` and `printed`, and is of the creature type
/// `also` "in addition to its other types" (CR 205.1b), once whether or
/// not it prints it; it is of exactly `colours`. Its power and toughness
/// are for the row to say, by what is seen of it.
fn is_printed_and(state: &GameState, registry: &CardRegistry, id: ObjectId, (name, printed): (&str, Printed), also: &str, colours: &[Color]) {
    let (its_name, its_colours, subtypes) = (state.name_of(id, registry), state.colors_of(id, registry), state.subtypes_of(id, registry));
    assert!(its_name == name && state.is_legendary(id, registry) == printed.legendary);
    for t in [CardType::Land, CardType::Creature, CardType::Instant, CardType::Sorcery, CardType::Enchantment, CardType::Artifact, CardType::Planeswalker] {
        assert!(state.has_card_type(id, t, registry) == printed.types.contains(&t));
    }
    assert!(subtypes.len() == printed.subtypes.len() + usize::from(!printed.subtypes.contains(&also)));
    assert!(subtypes.iter().any(|s| s == also));
    for subtype in printed.subtypes {
        assert!(subtypes.iter().any(|s| s == subtype));
    }
    for k in Keyword::ALL {
        assert!(state.has_keyword(id, k, registry) == printed.keywords.contains(&k));
    }
    assert!(its_colours.len() == colours.len());
    for colour in colours {
        assert!(its_colours.contains(colour));
    }
    std::mem::forget((its_name, its_colours, subtypes));
}

/// How a row of [`grimoire_is_studied`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Study {
    InItsControllersTurn,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// The turn its controller casts it, for the {4} it costs.
    TheTurnItIsCast,
    /// The other player destroys it with Naturalize in response.
    TheGrimoireIsDestroyedInResponse,
    /// The {1} is not in the pool.
    NotForNoMana,
    NotTapped,
    NotWithNoCardInHand,
}

/// Grimoire of the Dead, "{1}, {T}, Discard a card: Put a study counter on
/// Grimoire of the Dead.", on the battlefield under the player `whose`
/// names with `studied` study counters, a creature card, a sorcery card
/// and an instant card in their hand, the first `cards` of them, and a
/// card in the other player's hand.
///
/// Its controller has priority with {1} in their pool and is offered the
/// ability, and the other one too where it has three counters. Played, the
/// Grimoire is tapped, the mana spent and a card of theirs in their
/// graveyard before anyone else may do anything: the discard is a cost (CR
/// 118.1, 601.2h, 701.9a). Which card is theirs to choose: with more than
/// one the engine asks them, offering their own cards and no other, does
/// not take the other player's card for an answer, and discards the one
/// `discards` names. Each player passes and it resolves: the Grimoire has
/// one study counter more, and nothing else of the game has changed.
///
/// It is no creature, and may be tapped for a cost the turn it is cast
/// (302.6 is of creatures). Destroyed in response, the cost stays paid and
/// no counter goes anywhere.
///
/// The ability is not offered, and answered with all the same is not
/// played, with no mana, with the Grimoire tapped, and with no card in
/// hand, the cost then not one that can be paid (601.2h).
fn grimoire_is_studied((how, cards, discards_the, studied, whose): (Study, usize, usize, u32, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GrimoireOfTheDead));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let grimoire = if how == Study::TheTurnItIsCast {
        state.create_card(card, you, Zone::Hand, &registry)
    } else {
        on_the_battlefield(&mut state, &registry, card, whose)
    };
    if studied > 0 {
        state.get_object_mut(grimoire).expect("just created").counters.insert(CounterType::Study, studied);
    }
    let mut hand = [grimoire; 3];
    for (slot, plain) in hand.iter_mut().zip([A_CREATURE, A_SORCERY_CARD, AN_INSTANT_CARD]).take(cards) {
        *slot = a_card_of(&mut state, &mut registry, plain, whose, Zone::Hand);
    }
    let theirs = a_card_of(&mut state, &mut registry, A_CREATURE, other, Zone::Hand);
    let naturalize = an_answer(&mut state, &mut registry, Box::new(Naturalize), other);
    let offered: &[usize] = if studied >= 3 { &[0, 1] } else { &[0] };
    has_priority_in_a_main_phase_of(&mut state, &registry, you, if how == Study::InTheOtherPlayersTurn { other } else { whose });
    if matches!(how, Study::NotForNoMana | Study::NotTapped | Study::NotWithNoCardInHand) {
        mana_for_symbols(&mut state, you, oracle::ability_cost(GRIMOIRE, 0));
        if cards > 0 {
            is_offered_exactly(&state, &registry, grimoire, offered);
        }
        if how == Study::NotForNoMana {
            state.players[usize::from(whose)].mana_pool.empty();
        }
        if how == Study::NotTapped {
            state.get_object_mut(grimoire).expect("still an object").tapped = true;
        }
        is_refused(&mut state, &registry, grimoire, 0, &[]);
        std::mem::forget((registry, state));
        return;
    }
    let mut expected = everything(&state, &registry);
    if how == Study::TheTurnItIsCast {
        let printed = oracle::printed(GRIMOIRE);
        mana_for_symbols(&mut state, you, printed.cost);
        cast_and_resolve(&mut state, &registry, grimoire, Vec::new());
        is_there(&mut expected, grimoire, printed, whose);
        assert!(the_same(&everything(&state, &registry), &expected));
    }

    mana_for_symbols(&mut state, you, oracle::ability_cost(GRIMOIRE, 0));
    is_offered_exactly(&state, &registry, grimoire, offered);
    expected.of(grimoire).tapped = true;
    let discarded = hand[discards_the];
    if cards == 1 {
        state.players[usize::from(whose)].mana_pool.empty();
        expected.is_buried(discarded, whose);
        is_used(&mut state, &registry, &mut expected, grimoire, (GRIMOIRE, 0));
    } else {
        let ability = the_activation(grimoire, 0);
        play(&mut state, &registry, &ability);
        std::mem::forget(ability);
        expected.stack = 1;
        is_no_answer(&mut state, &registry, ResolvedChoice::ChosenCard(theirs));
        discards(&mut state, &registry, &mut expected, grimoire, you, (&hand[..cards], 1), discarded);
    }
    assert!(state.stack.len() == 1 && state.awaiting_action.is_none() && state.priority_player == Some(you));
    assert!(the_same(&everything(&state, &registry), &expected));

    if how == Study::TheGrimoireIsDestroyedInResponse {
        is_cast_by(&mut state, &registry, &mut expected, other, (naturalize, "Naturalize"), vec![Target::Object(grimoire)]);
        expected.is_buried(grimoire, whose);
        assert!(the_same(&everything(&state, &registry), &expected));
    }
    the_top_resolves(&mut state, &registry, &mut expected);
    let counters = &state.get_object(grimoire).expect("still an object").counters;
    if how == Study::TheGrimoireIsDestroyedInResponse {
        assert!(counters.is_empty());
    } else {
        expected.of(grimoire).counters += 1;
        assert!(counters.get(&CounterType::Study).copied() == Some(studied + 1) && counters.len() == 1);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    grimoire_of_the_dead_is_given_a_study_counter_for_its_controllers_only_card: grimoire_is_studied((Study::InItsControllersTurn, 1, 0, 0, 0));
    grimoire_of_the_dead_of_the_second_player_is_given_a_study_counter_for_their_only_card: grimoire_is_studied((Study::InItsControllersTurn, 1, 0, 1, 1));
    grimoire_of_the_dead_is_given_a_study_counter_for_the_first_of_two_cards: grimoire_is_studied((Study::InItsControllersTurn, 2, 0, 1, 0));
    grimoire_of_the_dead_is_given_a_study_counter_for_the_last_of_three_cards: grimoire_is_studied((Study::InItsControllersTurn, 3, 2, 2, 0));
    grimoire_of_the_dead_of_the_second_player_is_given_a_study_counter_for_the_second_of_three_cards: grimoire_is_studied((Study::InItsControllersTurn, 3, 1, 0, 1));
    grimoire_of_the_dead_with_three_study_counters_is_given_a_fourth: grimoire_is_studied((Study::InItsControllersTurn, 2, 1, 3, 0));
    grimoire_of_the_dead_is_given_a_study_counter_in_the_other_players_turn: grimoire_is_studied((Study::InTheOtherPlayersTurn, 2, 0, 0, 0));
    grimoire_of_the_dead_of_the_second_player_is_given_a_study_counter_in_the_other_players_turn: grimoire_is_studied((Study::InTheOtherPlayersTurn, 1, 0, 2, 1));
    grimoire_of_the_dead_is_given_a_study_counter_the_turn_it_is_cast: grimoire_is_studied((Study::TheTurnItIsCast, 2, 1, 0, 0));
    grimoire_of_the_dead_destroyed_in_response_leaves_the_card_discarded: grimoire_is_studied((Study::TheGrimoireIsDestroyedInResponse, 2, 0, 1, 0));
    grimoire_of_the_dead_of_the_second_player_destroyed_in_response_leaves_the_card_discarded: grimoire_is_studied((Study::TheGrimoireIsDestroyedInResponse, 1, 0, 0, 1));
    grimoire_of_the_dead_is_given_no_study_counter_for_no_mana: grimoire_is_studied((Study::NotForNoMana, 2, 0, 0, 0));
    grimoire_of_the_dead_is_given_no_study_counter_tapped: grimoire_is_studied((Study::NotTapped, 2, 0, 0, 0));
    grimoire_of_the_dead_is_given_no_study_counter_with_no_card_to_discard: grimoire_is_studied((Study::NotWithNoCardInHand, 0, 0, 0, 0));
    grimoire_of_the_dead_of_the_second_player_is_given_no_study_counter_with_no_card_to_discard: grimoire_is_studied((Study::NotWithNoCardInHand, 0, 0, 2, 1));
}

/// A 2/2 creature card for {1}{B}, black and a Zombie as it is printed,
/// that prints nothing else.
const A_GHOUL: Plain = Plain { name: "Plain Ghoul", cost: Some(ONE_AND_BLACK), subtypes: &["Zombie"], ..A_CREATURE };
/// A land card that prints nothing.
const A_LAND: Plain = Plain { name: "Plain Land", cost: None, types: &[CardType::Land], power: None, toughness: None, ..A_CREATURE };

/// `id`, a creature card in its owner's graveyard, is on the battlefield
/// under the player `under` names, new there, as a card that prints
/// `printed` is ([`is_there`]). `expected` is changed to that.
fn has_risen(expected: &mut Everything, id: ObjectId, printed: Printed, under: u8) {
    let owner = expected.of(id).owner;
    expected.leaves_the_graveyard(id, owner.0);
    is_there(expected, id, printed, under);
}

/// The player with priority uses the second ability of `grimoire`, which
/// has `studied` study counters: "{T}, Remove three study counters from
/// Grimoire of the Dead and sacrifice it: Put all creature cards from all
/// graveyards onto the battlefield under your control." It costs no mana;
/// all of what it does cost is paid as it is activated (CR 601.2h): the
/// Grimoire is in its owner's graveyard, an object with no counters
/// (400.7), and the ability is on the stack without it (113.7a), with
/// nothing yet put anywhere. `expected` is changed to that.
fn the_dead_are_called(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, grimoire: ObjectId) {
    let owner = expected.of(grimoire).owner;
    expected.is_buried(grimoire, owner.0);
    is_used(state, registry, expected, grimoire, (GRIMOIRE, 1));
    assert!(state.get_object(grimoire).expect("still an object").counters.is_empty());
}

/// Grimoire of the Dead, `owner`'s card, on the battlefield under the
/// player `whose` names with `studied` study counters on it.
fn a_grimoire(state: &mut GameState, registry: &CardRegistry, card: CardId, studied: u32, (owner, whose): (u8, u8)) -> ObjectId {
    let grimoire = on_the_battlefield(state, registry, card, owner);
    let o = state.get_object_mut(grimoire).expect("just created");
    o.controller = PlayerId(whose);
    o.counters.insert(CounterType::Study, studied);
    grimoire
}

/// How a row of [`grimoire_raises`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Raise {
    InItsControllersTurn,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// In the other player's end step, and the turn ends.
    AndTheTurnEnds,
    /// The other player's Lightning Bolt destroys a creature of the
    /// Grimoire's controller's with the ability on the stack.
    ACreatureDiesInResponse,
    /// The other player exiles the first card of the Grimoire's
    /// controller's graveyard with Purify the Grave, with the ability on
    /// the stack.
    ACardIsExiledInResponse,
}

/// Grimoire of the Dead, `owner`'s card, on the battlefield under the
/// player `whose` names with `studied` study counters, three or more:
/// "{T}, Remove three study counters from Grimoire of the Dead and
/// sacrifice it: Put all creature cards from all graveyards onto the
/// battlefield under your control. They're black Zombies in addition to
/// their other colors and types."
///
/// In their controller's graveyard are the cards `yours`, in the order
/// they were put there, and in the other player's `theirs`, each given
/// with the colours it will have, its own and black, if it is a creature
/// card. On the battlefield each player has a 2/2, and in each hand and in
/// exile is a creature card.
///
/// The ability costs what [`the_dead_are_called`] says, and no more
/// counters than three make it do no more. Resolved, each creature card of
/// both graveyards is on the battlefield under the player who activated
/// it, whoever owns it (CR 110.2a), new there this turn and as printed:
/// among them one with another type besides (the ruling of 2011-09-22:
/// ""Creature cards" includes each card with the type creature, even if it
/// has additional types, such as artifact."). Each is black as well as its
/// own colours and a Zombie as well as its own types, and one that is
/// either already is that once (105.3, 205.1b, 611.2e). A card that is no
/// creature card stays where it was, as do the cards in hands and in exile;
/// the creatures that were there already are what they were; and the
/// Grimoire is in its owner's graveyard. With no creature card in any
/// graveyard nothing happens.
///
/// Which cards those are is asked as it resolves (608.2h): a creature that
/// died in response rises, and a card exiled in response does not. What
/// they are has no end: in the next turn they are black Zombies yet.
fn grimoire_raises((yours, theirs, studied, how, (owner, whose)): (&'static [(Plain, &'static [Color])], &'static [(Plain, &'static [Color])], u32, Raise, (u8, u8))) {
    let (mut registry, mut state, card) = board(Box::new(GrimoireOfTheDead));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let grimoire = a_grimoire(&mut state, &registry, card, studied, (owner, whose));
    let mine = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let beside = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    let mut dead: [Option<(ObjectId, Plain, &'static [Color])>; 7] = [None; 7];
    let mut n = 0;
    for (cards, whose) in [(yours, whose), (theirs, other)] {
        for (plain, colours) in cards {
            dead[n] = Some((in_the_graveyard(&mut state, &mut registry, *plain, whose), *plain, *colours));
            n += 1;
        }
    }
    a_card_of(&mut state, &mut registry, A_CREATURE, whose, Zone::Hand);
    a_card_of(&mut state, &mut registry, A_CREATURE, other, Zone::Hand);
    a_card_of(&mut state, &mut registry, A_CREATURE, whose, Zone::Exile);
    let bolt = an_answer(&mut state, &mut registry, Box::new(LightningBolt), other);
    let purify = an_answer(&mut state, &mut registry, Box::new(PurifyTheGrave), other);
    if how == Raise::AndTheTurnEnds {
        before_the_turn_of(&mut state, whose);
        comes_to_have_priority(&mut state, &registry, you);
    } else {
        has_priority_in_a_main_phase_of(&mut state, &registry, you, if how == Raise::InTheOtherPlayersTurn { other } else { whose });
    }
    let mut expected = everything(&state, &registry);

    is_offered_exactly(&state, &registry, grimoire, &[1]);
    the_dead_are_called(&mut state, &registry, &mut expected, grimoire);
    if how == Raise::ACreatureDiesInResponse {
        is_cast_by(&mut state, &registry, &mut expected, other, (bolt, "Lightning Bolt"), vec![Target::Object(mine)]);
        has_died(&mut expected, mine);
        assert!(the_same(&everything(&state, &registry), &expected));
        dead[n] = Some((mine, A_CREATURE, &[Color::Black]));
    }
    if how == Raise::ACardIsExiledInResponse {
        let (exiled, ..) = dead[0].take().expect("a card there");
        is_cast_by(&mut state, &registry, &mut expected, other, (purify, "Purify the Grave"), vec![Target::Object(exiled)]);
        expected.leaves_the_graveyard(exiled, whose);
        expected.goes_to(exiled, Zone::Exile);
        assert!(the_same(&everything(&state, &registry), &expected));
    }

    the_top_resolves(&mut state, &registry, &mut expected);
    for (id, plain, _) in dead.iter().flatten() {
        if plain.types.contains(&CardType::Creature) {
            has_risen(&mut expected, *id, what_it_prints(*plain), whose);
        }
    }
    nothing_has_triggered(&state, &registry, &expected);
    if how == Raise::AndTheTurnEnds {
        the_upkeep_begins(&mut state, &registry, &mut expected, whose);
        nothing_has_triggered(&state, &registry, &expected);
    }
    for (id, plain, colours) in dead.iter().flatten() {
        if plain.types.contains(&CardType::Creature) {
            is_printed_and(&state, &registry, *id, (plain.name, what_it_prints(*plain)), "Zombie", colours);
        }
    }
    has_what_is_printed(&state, &registry, beside, what_it_prints(A_CREATURE));
    std::mem::forget((registry, state));
}

const JUST_BLACK: &[Color] = &[Color::Black];
const AND_BLACK: &[Color] = &[Color::White, Color::Blue, Color::Black];

through_the_stack! {
    grimoire_of_the_dead_raises_a_creature_card_of_each_graveyard: grimoire_raises((&[(A_CREATURE, JUST_BLACK)], &[(A_WINGED_CREATURE_CARD, AND_BLACK)], 3, Raise::InItsControllersTurn, (0, 0)));
    grimoire_of_the_dead_of_the_second_player_raises_a_creature_card_of_each_graveyard: grimoire_raises((&[(A_WINGED_CREATURE_CARD, AND_BLACK)], &[(A_CREATURE, JUST_BLACK)], 3, Raise::InItsControllersTurn, (1, 1)));
    grimoire_of_the_dead_raises_every_creature_card_and_leaves_the_rest: grimoire_raises((&[(A_SORCERY_CARD, &[]), (A_ZOMBIE, JUST_BLACK), (A_LAND, &[]), (AN_AUTOMATON, JUST_BLACK)],
        &[(A_GHOUL, JUST_BLACK), (AN_INSTANT_CARD, &[]), (A_WINGED_CREATURE_CARD, AND_BLACK)], 4, Raise::InItsControllersTurn, (0, 0)));
    grimoire_of_the_dead_raises_the_other_players_creature_cards_alone: grimoire_raises((&[(A_LAND, &[])], &[(AN_AUTOMATON, JUST_BLACK), (A_CREATURE, JUST_BLACK)], 5, Raise::InItsControllersTurn, (0, 0)));
    grimoire_of_the_dead_raises_nothing_from_empty_graveyards: grimoire_raises((&[], &[], 3, Raise::InItsControllersTurn, (0, 0)));
    grimoire_of_the_dead_raises_nothing_from_graveyards_with_no_creature_card: grimoire_raises((&[(A_SORCERY_CARD, &[])], &[(A_LAND, &[])], 3, Raise::InItsControllersTurn, (1, 1)));
    grimoire_of_the_dead_raises_the_dead_in_the_other_players_turn: grimoire_raises((&[(A_CREATURE, JUST_BLACK)], &[(A_GHOUL, JUST_BLACK)], 3, Raise::InTheOtherPlayersTurn, (0, 0)));
    grimoire_of_the_dead_of_the_second_player_raises_the_dead_in_the_other_players_turn: grimoire_raises((&[(A_CREATURE, JUST_BLACK)], &[(A_CREATURE, JUST_BLACK)], 3, Raise::InTheOtherPlayersTurn, (1, 1)));
    grimoire_of_the_dead_raises_the_dead_as_black_zombies_past_the_end_of_the_turn: grimoire_raises((&[(A_CREATURE, JUST_BLACK)], &[(A_WINGED_CREATURE_CARD, AND_BLACK)], 3, Raise::AndTheTurnEnds, (0, 0)));
    grimoire_of_the_dead_raises_a_creature_that_dies_in_response: grimoire_raises((&[(A_LAND, &[])], &[(A_CREATURE, JUST_BLACK)], 3, Raise::ACreatureDiesInResponse, (0, 0)));
    grimoire_of_the_dead_raises_no_card_exiled_in_response: grimoire_raises((&[(A_CREATURE, JUST_BLACK), (A_ZOMBIE, JUST_BLACK)], &[(A_CREATURE, JUST_BLACK)], 3, Raise::ACardIsExiledInResponse, (0, 0)));
    grimoire_of_the_dead_that_the_other_player_owns_raises_the_dead_under_its_controller: grimoire_raises((&[(A_CREATURE, JUST_BLACK)], &[(A_CREATURE, JUST_BLACK)], 3, Raise::InItsControllersTurn, (1, 0)));
}

/// Grimoire of the Dead raises nothing with two study counters on it, or
/// tapped with three (`tapped`), a creature card in each graveyard: its
/// cost cannot be paid (CR 602.2b, 601.2h; "Remove three study counters",
/// 118.3), the ability is not offered, and answered with it all the same
/// the engine does nothing.
fn grimoire_raises_nothing((studied, tapped, whose): (u32, bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GrimoireOfTheDead));
    let grimoire = a_grimoire(&mut state, &registry, card, studied, (whose, whose));
    state.get_object_mut(grimoire).expect("just created").tapped = tapped;
    in_the_graveyard(&mut state, &mut registry, A_CREATURE, whose);
    in_the_graveyard(&mut state, &mut registry, A_CREATURE, 1 - whose);
    in_the_main_phase_of(&mut state, whose);
    is_refused(&mut state, &registry, grimoire, 1, &[]);
    std::mem::forget((registry, state));
}

/// A creature Grimoire of the Dead raised for the player `whose` names,
/// `owner`'s card, in `owner`'s main phase, dies again: `owner` destroys it
/// with Lightning Bolt, and it is in `owner`'s graveyard. It is a new
/// object there with no memory of what it was (CR 400.7), the card it is
/// printed as: of its own colours and types, no Zombie and not black.
///
/// `owner` returns it to the battlefield with Unburial Rites ("Return
/// target creature card from your graveyard to the battlefield."): it is
/// under its owner's control, and is as printed there too.
fn grimoire_raises_one_that_dies_again((owner, whose): (u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GrimoireOfTheDead));
    let grimoire = a_grimoire(&mut state, &registry, card, 3, (whose, whose));
    let raised = in_the_graveyard(&mut state, &mut registry, A_CREATURE, owner);
    let bolt = an_answer(&mut state, &mut registry, Box::new(LightningBolt), owner);
    let rites = an_answer(&mut state, &mut registry, Box::new(UnburialRites), owner);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), owner);
    let mut expected = everything(&state, &registry);
    let printed = what_it_prints(A_CREATURE);
    let is_as_printed = |state: &GameState| {
        let (colours, subtypes) = (state.colors_of(raised, &registry), state.subtypes_of(raised, &registry));
        assert!(colours.is_empty() && subtypes.is_empty());
        std::mem::forget((colours, subtypes));
    };

    the_dead_are_called(&mut state, &registry, &mut expected, grimoire);
    the_top_resolves(&mut state, &registry, &mut expected);
    has_risen(&mut expected, raised, printed, whose);
    nothing_has_triggered(&state, &registry, &expected);
    is_printed_and(&state, &registry, raised, (A_CREATURE.name, printed), "Zombie", JUST_BLACK);

    is_cast_by(&mut state, &registry, &mut expected, owner, (bolt, "Lightning Bolt"), vec![Target::Object(raised)]);
    has_died(&mut expected, raised);
    nothing_has_triggered(&state, &registry, &expected);
    is_as_printed(&state);
    is_cast_by(&mut state, &registry, &mut expected, owner, (rites, "Unburial Rites"), vec![Target::Object(raised)]);
    has_risen(&mut expected, raised, printed, owner);
    nothing_has_triggered(&state, &registry, &expected);
    has_what_is_printed(&state, &registry, raised, printed);
    is_as_printed(&state);
    std::mem::forget((registry, state));
}

/// A creature card with something to say of how it enters, or with two
/// faces, for Grimoire of the Dead to raise.
#[derive(Clone, Copy, PartialEq)]
enum Riser {
    /// "This creature enters tapped."
    DiregrafGhoul,
    /// "This creature enters with a +1/+1 counter on it for each other
    /// Zombie you control and each Zombie card in your graveyard."
    UnbreathingHorde,
    /// "When this creature enters, untap all creatures you control."
    VillageBellRinger,
    /// Daybreak Ranger, whose other face is Nightfall Predator.
    DaybreakRanger,
}

/// Grimoire of the Dead raises for the player `whose` names a creature
/// card of `owner`'s that does something as it enters, or that has two
/// faces, out of a graveyard with a plain creature card and a plain Zombie
/// card in it too, there being a creature card and a Zombie card in the
/// other graveyard besides. The Grimoire's controller has a tapped Zombie
/// on the battlefield, and the other player a tapped creature.
///
/// Diregraf Ghoul enters tapped (CR 603.6d, 614.1d). Unbreathing Horde
/// enters with a +1/+1 counter for the Zombie its controller has there and
/// one for each Zombie card in its controller's graveyard as it enters:
/// its controller is the Grimoire's, whoever owns it, and the cards are
/// all still in the graveyard it leaves, the Horde among them if that is
/// its controller's (its ruling of 2011-09-22: "If Unbreathing Horde
/// enters from a graveyard, it will count itself when determining how many
/// +1/+1 counters it enters with."); the plain creature card is no Zombie
/// card. Village Bell-Ringer's ability triggers as it enters (603.6a), is
/// its controller's, and untaps that player's creatures and no other.
/// Daybreak Ranger enters with its front face up. Each is a black Zombie
/// in addition to its own colours and types.
fn grimoire_raises_a((what, owner, whose): (Riser, u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GrimoireOfTheDead));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let grimoire = a_grimoire(&mut state, &registry, card, 3, (whose, whose));
    let tapped = a_creature_of(&mut state, &mut registry, A_ZOMBIE, whose);
    let beside = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    for id in [tapped, beside] {
        state.get_object_mut(id).expect("just created").tapped = true;
    }
    let (riser, name, colours): (Box<dyn CardBehavior>, _, &[Color]) = match what {
        Riser::DiregrafGhoul => (Box::new(DiregrafGhoul), "Diregraf Ghoul", JUST_BLACK),
        Riser::UnbreathingHorde => (Box::new(UnbreathingHorde), "Unbreathing Horde", JUST_BLACK),
        Riser::VillageBellRinger => (Box::new(VillageBellRinger), "Village Bell-Ringer", &[Color::White, Color::Black]),
        Riser::DaybreakRanger => (Box::new(DaybreakRanger), "Daybreak Ranger", &[Color::Green, Color::Black]),
    };
    let riser = registry.register(riser);
    let riser = state.create_card(riser, PlayerId(owner), Zone::Graveyard, &registry);
    state.players[usize::from(owner)].graveyard_order.push(riser);
    let mut beside_it = [None; 4];
    for (n, (plain, whose)) in [(A_CREATURE, whose), (A_ZOMBIE, whose), (A_CREATURE, other), (A_ZOMBIE, other)].into_iter().enumerate() {
        beside_it[n] = Some((in_the_graveyard(&mut state, &mut registry, plain, whose), plain));
    }
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    the_dead_are_called(&mut state, &registry, &mut expected, grimoire);
    the_top_resolves(&mut state, &registry, &mut expected);
    let printed = oracle::printed(name);
    has_risen(&mut expected, riser, printed, whose);
    for (id, plain) in beside_it.into_iter().flatten() {
        has_risen(&mut expected, id, what_it_prints(plain), whose);
    }
    match what {
        Riser::DiregrafGhoul => expected.of(riser).tapped = true,
        Riser::UnbreathingHorde => {
            // The Zombie on the battlefield, the plain Zombie card, and
            // itself if it was in that graveyard.
            has_counters_more(&state, &mut expected, riser, 2 + u32::from(owner == whose));
        }
        Riser::VillageBellRinger => {
            expected.stack = 1;
            the_top_is_a_trigger_of(&state, riser, None, 1);
            assert!(the_same(&everything(&state, &registry), &expected));
            the_top_resolves(&mut state, &registry, &mut expected);
            expected.of(tapped).tapped = false;
        }
        Riser::DaybreakRanger => {}
    }
    nothing_has_triggered(&state, &registry, &expected);
    is_printed_and(&state, &registry, riser, (name, printed), "Zombie", colours);
    assert!(state.get_object(riser).expect("still an object").controller == you);
    std::mem::forget((registry, state));
}

through_the_stack! {
    grimoire_of_the_dead_raises_nothing_with_two_study_counters: grimoire_raises_nothing((2, false, 0));
    grimoire_of_the_dead_of_the_second_player_raises_nothing_with_two_study_counters: grimoire_raises_nothing((2, false, 1));
    grimoire_of_the_dead_raises_nothing_tapped: grimoire_raises_nothing((3, true, 0));
    grimoire_of_the_dead_raises_its_controllers_card_that_is_as_printed_once_it_has_died_again: grimoire_raises_one_that_dies_again((0, 0));
    grimoire_of_the_dead_raises_the_other_players_card_that_is_as_printed_once_it_has_died_again: grimoire_raises_one_that_dies_again((1, 0));
    grimoire_of_the_dead_of_the_second_player_raises_a_card_that_is_as_printed_once_it_has_died_again: grimoire_raises_one_that_dies_again((0, 1));
    grimoire_of_the_dead_raises_diregraf_ghoul_tapped: grimoire_raises_a((Riser::DiregrafGhoul, 0, 0));
    grimoire_of_the_dead_raises_unbreathing_horde_with_counters_for_its_controllers_graveyard: grimoire_raises_a((Riser::UnbreathingHorde, 0, 0));
    grimoire_of_the_dead_raises_the_other_players_unbreathing_horde_with_counters_for_its_new_controllers_graveyard: grimoire_raises_a((Riser::UnbreathingHorde, 1, 0));
    grimoire_of_the_dead_raises_the_other_players_village_bell_ringer_which_untaps_its_new_controllers_creatures: grimoire_raises_a((Riser::VillageBellRinger, 1, 0));
    grimoire_of_the_dead_of_the_second_player_raises_village_bell_ringer_which_untaps_their_creatures: grimoire_raises_a((Riser::VillageBellRinger, 1, 1));
    grimoire_of_the_dead_raises_daybreak_ranger_with_its_front_face_up: grimoire_raises_a((Riser::DaybreakRanger, 1, 0));
}
