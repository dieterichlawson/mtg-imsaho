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

use super::abilities::{comes_to_have_priority, the_top_resolves};
use super::combat::a_creature_of;
use super::enters::{in_the_main_phase_of, its_trigger_is_aimed, its_trigger_is_on_the_stack, A_CREATURE};
use super::lords::{an_answer, is_used};
use super::steps::{nothing_has_triggered, on_the_battlefield};
use super::*;
use crate::actions::ResolvedChoice;
use crate::cards::isd::{
    butchers_cleaver::ButchersCleaver, cackling_counterpart::CacklingCounterpart, fiend_hunter::FiendHunter, grasp_of_phantoms::GraspOfPhantoms,
    grimoire_of_the_dead::GrimoireOfTheDead, moan_of_the_unhallowed::MoanOfTheUnhallowed, silent_departure::SilentDeparture,
    spectral_flight::SpectralFlight, unburial_rites::UnburialRites,
};
use crate::cards::{doom_blade::DoomBlade, lightning_bolt::LightningBolt, swords_to_plowshares::SwordsToPlowshares};
use crate::state::{AwaitingAction, ResolutionChoiceKind, StackEntry};
use crate::types::CounterType;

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
