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

use super::abilities::{abilities_offered, comes_to_have_priority, has_priority_in_a_main_phase_of, is_activated, is_aimed_only_at, is_not_activated, the_ability, the_top_resolves};
use super::abilities::{Refused, A_BRUTE};
use super::combat::{a_creature_of, are_declared_blockers, at_the_beginning_of_combat_of, combat_damage_is_dealt};
use super::combat::{has_counters_more, is_declared_an_attacker, A_BARRIER, A_GIANT, A_WHELP};
use super::enters::{in_the_graveyard, in_the_main_phase_of, its_trigger_is_aimed, its_trigger_is_on_the_stack, A_CREATURE, A_HUMAN, A_VAMPIRE, A_ZOMBIE};
use super::lords::{an_answer, changes_size, is_named, is_offered_exactly, is_refused, is_used, the_activation};
use super::rules::{is_attacking, the_step_ends};
use super::sacrifices::discards;
use super::steps::{before_the_turn_of, in_the_second_main_phase_of, its_trigger_waits, nothing_has_triggered, on_the_battlefield, the_end_step_begins, the_upkeep_begins};
use super::walkers::{is_no_answer, AN_AUTOMATON, A_HEALER, A_HERMIT, A_WRAITH};
use super::*;
use crate::actions::ResolvedChoice;
use crate::cards::isd::{
    bloodline_keeper::BloodlineKeeper, butchers_cleaver::ButchersCleaver, cackling_counterpart::CacklingCounterpart,
    champion_of_the_parish::ChampionOfTheParish, daybreak_ranger::DaybreakRanger, dearly_departed::DearlyDeparted, diregraf_ghoul::DiregrafGhoul,
    essence_of_the_wild::EssenceOfTheWild, evil_twin::EvilTwin, festerhide_boar::FesterhideBoar, fiend_hunter::FiendHunter,
    geist_of_saint_traft::GeistOfSaintTraft, grasp_of_phantoms::GraspOfPhantoms, grimoire_of_the_dead::GrimoireOfTheDead,
    moan_of_the_unhallowed::MoanOfTheUnhallowed, moonmist::Moonmist, naturalize::Naturalize, olivia_voldaren::OliviaVoldaren,
    purify_the_grave::PurifyTheGrave, rangers_guile::RangersGuile, sensory_deprivation::SensoryDeprivation, silent_departure::SilentDeparture,
    spectral_flight::SpectralFlight, spidery_grasp::SpideryGrasp, traitorous_blood::TraitorousBlood, unbreathing_horde::UnbreathingHorde,
    unburial_rites::UnburialRites, village_bell_ringer::VillageBellRinger,
};
use crate::cards::{doom_blade::DoomBlade, lightning_bolt::LightningBolt, swords_to_plowshares::SwordsToPlowshares};
use crate::state::{AwaitingAction, PendingEffect, ResolutionChoiceKind, StackEntry};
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
    let flight = registry.the_card(Box::new(SpectralFlight));
    let flight = on_the_battlefield(&mut state, &registry, flight, whose);
    let cleaver = registry.the_card(Box::new(ButchersCleaver));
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
    let grimoire = registry.the_card(Box::new(GrimoireOfTheDead));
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
    let grimoire = registry.the_card(Box::new(GrimoireOfTheDead));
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
    let riser = registry.the_card(riser);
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

// ---------------------------------------------------------------------
// Olivia Voldaren
// ---------------------------------------------------------------------

const OLIVIA: &str = "Olivia Voldaren";
/// "{1}{R}: Olivia Voldaren deals 1 damage to another target creature.
/// That creature becomes a Vampire in addition to its other types. Put a
/// +1/+1 counter on Olivia Voldaren."
const BITES: usize = 0;
/// "{3}{B}{B}: Gain control of target Vampire for as long as you control
/// Olivia Voldaren."
const TAKES: usize = 1;

/// The player with priority uses the `n`th ability of `source`, whose face
/// that is up the Oracle names `name`, at `target`, for the mana of its
/// printed cost: the engine offers it there, and it is on the stack with
/// that target, the mana spent, and nothing else changed but what
/// `expected` says already, which is the rest of its cost. `expected` is
/// changed to that.
fn is_used_at(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, source: ObjectId, (name, n): (&str, usize), target: ObjectId) {
    let you = state.priority_player.expect("someone has priority");
    assert!(state.players[usize::from(you.0)].mana_pool.total() == 0);
    mana_for_symbols(state, you, oracle::ability_cost(name, n));
    let target = Target::Object(target);
    let ability = the_ability(state, registry, source, Some(&target)).expect("the engine offers the ability");
    is_activated(state, registry, expected, source, &ability);
    std::mem::forget((ability, target));
}

/// "{1}{R}: ..." of `olivia`, aimed at `bitten`, has resolved: the creature
/// has 1 damage more marked on it (CR 120.3e), or, with 1 toughness, has
/// died of it (704.5g), and Olivia has a +1/+1 counter more. `expected` is
/// changed to that.
fn has_bitten(state: &GameState, expected: &mut Everything, olivia: ObjectId, bitten: ObjectId) {
    let seen = expected.of(bitten);
    seen.damage += 1;
    if seen.toughness_now.is_some_and(|t| i64::from(t) <= i64::from(seen.damage)) {
        has_died(expected, bitten);
    }
    has_counters_more(state, expected, olivia, 1);
}

/// `id` is under the player `under` names, who did not control it, and so
/// is new there this turn (CR 302.6); whatever else it is, it still is.
/// `expected` is changed to that.
fn is_under(expected: &mut Everything, id: ObjectId, under: u8) {
    let seen = expected.of(id);
    *seen = Seen { controller: PlayerId(under), sick: true, ..*seen };
}

/// How a row of [`olivia_bites`] or of [`olivia_takes`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Hers {
    InHerControllersTurn,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// The turn she comes under her controller's control: neither ability
    /// has {T} in its cost (CR 302.6).
    TheTurnSheArrives,
    /// Used, and once it has resolved used at the same creature again.
    Twice,
    /// In the other player's end step, and the turn ends.
    AndTheTurnEnds,
    /// The other player destroys the target with Doom Blade in response.
    TheTargetIsDestroyedInResponse,
    /// The other player gives the target, their creature, hexproof with
    /// Ranger's Guile in response: "Target creature you control gets +1/+1
    /// and gains hexproof until end of turn."
    TheTargetGainsHexproofInResponse,
    /// The other player destroys her with Lightning Bolt in response.
    SheIsDestroyedInResponse,
    /// The same, and her controller answers in turn with Grimoire of the
    /// Dead, which brings her back before the ability resolves.
    SheIsBroughtBackInResponse,
    NotForOneManaLess,
    NotForManaOfNoColour,
}

/// What the other player and her controller answer an ability of Olivia's
/// with.
struct Answers {
    blade: ObjectId,
    guile: ObjectId,
    bolt: ObjectId,
    grimoire: ObjectId,
}

/// The cards a row of Olivia's is answered with: Doom Blade, Ranger's
/// Guile and Lightning Bolt in the other player's hand, and Grimoire of
/// the Dead with three study counters on the battlefield under her
/// controller, the player `whose` names.
fn answers_to_her(state: &mut GameState, registry: &mut CardRegistry, whose: u8) -> Answers {
    let other = 1 - whose;
    let grimoire = registry.the_card(Box::new(GrimoireOfTheDead));
    Answers {
        blade: an_answer(state, registry, Box::new(DoomBlade), other),
        guile: an_answer(state, registry, Box::new(RangersGuile), other),
        bolt: an_answer(state, registry, Box::new(LightningBolt), other),
        grimoire: a_grimoire(state, registry, grimoire, 3, (whose, whose)),
    }
}

/// With an ability of `olivia`, whose controller the player `whose` names,
/// on the stack aimed at `target`, the players answer it as `how` says, if
/// it says so, and each answer resolves first. `expected` is changed to
/// that.
fn is_answered(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, (olivia, whose): (ObjectId, u8), target: ObjectId, (how, with): (Hers, &Answers)) {
    let other = 1 - whose;
    match how {
        Hers::TheTargetIsDestroyedInResponse => {
            is_doom_bladed(state, registry, expected, (with.blade, other), target);
        }
        Hers::TheTargetGainsHexproofInResponse => {
            is_cast_by(state, registry, expected, other, (with.guile, "Ranger's Guile"), vec![Target::Object(target)]);
            changes_size(expected, target, 1);
            // The effects the engine keeps until end of turn are its own;
            // the keyword they give is asked of the engine.
            expected.effects_until_end_of_turn = state.until_end_of_turn.len();
            assert!(state.has_keyword(target, Keyword::Hexproof, registry));
        }
        Hers::SheIsDestroyedInResponse | Hers::SheIsBroughtBackInResponse => {
            is_cast_by(state, registry, expected, other, (with.bolt, "Lightning Bolt"), vec![Target::Object(olivia)]);
            has_died(expected, olivia);
            if how == Hers::SheIsBroughtBackInResponse {
                assert!(the_same(&everything(state, registry), expected));
                comes_to_have_priority(state, registry, PlayerId(whose));
                the_dead_are_called(state, registry, expected, with.grimoire);
                the_top_resolves(state, registry, expected);
                has_risen(expected, olivia, oracle::printed(OLIVIA), whose);
            }
        }
        _ => return,
    }
    assert!(state.stack.len() == 1 && state.awaiting_action.is_none());
    assert!(the_same(&everything(state, registry), expected));
}

/// Olivia Voldaren, a 3/3, "{1}{R}: Olivia Voldaren deals 1 damage to
/// another target creature. That creature becomes a Vampire in addition to
/// its other types. Put a +1/+1 counter on Olivia Voldaren.", on the
/// battlefield under the player `whose` names; `bitten` is a creature of
/// the other player's or, `its_theirs` being false, of her controller's,
/// with the colours it prints, and a plain creature of the other player's
/// is beside it.
///
/// Her controller has priority with the mana of that cost in their pool,
/// and uses the ability at the creature: it is on the stack and nothing of
/// it has happened. Each player passes and it resolves in the order it is
/// written (CR 608.2c): the creature has 1 damage marked on it, is a
/// Vampire as well as what it was, once if it was one, with its name, its
/// other types, its colours and its keywords as they were, and she has a
/// +1/+1 counter. One of toughness 1 is dead of it before anyone has
/// priority, a card in its owner's graveyard that is no Vampire (400.7),
/// and she has her counter all the same. The creature beside it is as it
/// was. Used at it again, there is another of each, and it is a Vampire
/// once. The turn ended, the damage is gone (514.2); that it is a Vampire
/// is not, having no end, and nor is her counter.
///
/// The target gone in response, or one she may no longer target, the
/// ability does not resolve (608.2b), and she has no counter either.
/// Herself gone, the damage is dealt by what she last was (113.7a: "The
/// source can still perform the action even though it no longer exists."),
/// and the creature becomes a Vampire; the counter goes nowhere, and not on
/// the Olivia Voldaren who has been brought back meanwhile, a new object
/// (400.7).
///
/// The ability is not offered, and played all the same does nothing, for a
/// mana less or with no red mana.
fn olivia_bites((bitten, colours, its_theirs, how, whose): (Plain, &'static [Color], bool, Hers, u8)) {
    let (mut registry, mut state, card) = board(Box::new(OliviaVoldaren));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let printed = what_it_prints(bitten);
    let olivia = on_the_battlefield(&mut state, &registry, card, whose);
    let target = a_creature_of(&mut state, &mut registry, bitten, if its_theirs { other } else { whose });
    let beside = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    let with = answers_to_her(&mut state, &mut registry, whose);
    if how == Hers::TheTurnSheArrives {
        state.get_object_mut(olivia).expect("just created").summoning_sick = true;
    }
    if how == Hers::AndTheTurnEnds {
        before_the_turn_of(&mut state, whose);
        comes_to_have_priority(&mut state, &registry, you);
    } else {
        has_priority_in_a_main_phase_of(&mut state, &registry, you, if how == Hers::InTheOtherPlayersTurn { other } else { whose });
    }
    if matches!(how, Hers::NotForOneManaLess | Hers::NotForManaOfNoColour) {
        let why = if how == Hers::NotForOneManaLess { Refused::ForOneManaLess } else { Refused::ForManaOfNoColour };
        is_not_activated(&mut state, &registry, olivia, (OLIVIA, BITES), Some(Target::Object(target)), why);
        std::mem::forget((registry, state));
        return;
    }
    let mut expected = everything(&state, &registry);

    is_used_at(&mut state, &registry, &mut expected, olivia, (OLIVIA, BITES), target);
    is_answered(&mut state, &registry, &mut expected, (olivia, whose), target, (how, &with));
    the_top_resolves(&mut state, &registry, &mut expected);
    let is_bitten = match how {
        Hers::TheTargetIsDestroyedInResponse | Hers::TheTargetGainsHexproofInResponse => false,
        Hers::SheIsDestroyedInResponse | Hers::SheIsBroughtBackInResponse => {
            expected.of(target).damage += 1;
            assert!(state.get_object(olivia).expect("still an object").counters.is_empty());
            true
        }
        _ => {
            has_bitten(&state, &mut expected, olivia, target);
            true
        }
    };
    nothing_has_triggered(&state, &registry, &expected);
    if how == Hers::Twice {
        is_used_at(&mut state, &registry, &mut expected, olivia, (OLIVIA, BITES), target);
        the_top_resolves(&mut state, &registry, &mut expected);
        has_bitten(&state, &mut expected, olivia, target);
        nothing_has_triggered(&state, &registry, &expected);
    }
    if how == Hers::AndTheTurnEnds {
        the_upkeep_begins(&mut state, &registry, &mut expected, whose);
        expected.of(target).damage = 0;
        nothing_has_triggered(&state, &registry, &expected);
    }

    if is_bitten && expected.of(target).zone == Zone::Battlefield {
        is_printed_and(&state, &registry, target, (bitten.name, printed), "Vampire", colours);
    } else {
        // In a graveyard, or not bitten: of the types it prints.
        let subtypes = state.subtypes_of(target, &registry);
        assert!(subtypes.len() == printed.subtypes.len());
        for subtype in printed.subtypes {
            assert!(subtypes.iter().any(|s| s == subtype));
        }
        std::mem::forget(subtypes);
    }
    has_what_is_printed(&state, &registry, beside, what_it_prints(A_CREATURE));
    std::mem::forget((registry, state));
}

const THEIRS: bool = true;
const YOURS: bool = false;
const WHITE_AND_BLUE: &[Color] = &[Color::White, Color::Blue];

through_the_stack! {
    olivia_voldaren_makes_a_vampire_of_the_other_players_creature: olivia_bites((A_BRUTE, &[], THEIRS, Hers::InHerControllersTurn, 0));
    olivia_voldaren_of_the_second_player_makes_a_vampire_of_the_other_players_creature: olivia_bites((A_WINGED_CREATURE_CARD, WHITE_AND_BLUE, THEIRS, Hers::InHerControllersTurn, 1));
    olivia_voldaren_makes_a_vampire_of_her_controllers_own_creature: olivia_bites((A_WINGED_CREATURE_CARD, WHITE_AND_BLUE, YOURS, Hers::InHerControllersTurn, 0));
    olivia_voldaren_bites_a_creature_that_is_a_vampire_already: olivia_bites((A_VAMPIRE, &[], THEIRS, Hers::InHerControllersTurn, 0));
    olivia_voldaren_kills_a_creature_of_toughness_one_and_has_her_counter: olivia_bites((A_WHELP, &[], THEIRS, Hers::InHerControllersTurn, 0));
    olivia_voldaren_of_the_second_player_kills_a_creature_of_toughness_one_and_has_her_counter: olivia_bites((A_WHELP, &[], THEIRS, Hers::InHerControllersTurn, 1));
    olivia_voldaren_makes_a_vampire_in_the_other_players_turn: olivia_bites((A_BRUTE, &[], THEIRS, Hers::InTheOtherPlayersTurn, 0));
    olivia_voldaren_makes_a_vampire_the_turn_she_arrives: olivia_bites((A_BRUTE, &[], THEIRS, Hers::TheTurnSheArrives, 0));
    olivia_voldaren_bites_the_same_creature_twice: olivia_bites((A_BRUTE, &[], THEIRS, Hers::Twice, 0));
    olivia_voldaren_kills_a_creature_with_her_second_bite: olivia_bites((A_CREATURE, &[], THEIRS, Hers::Twice, 1));
    olivia_voldaren_makes_a_vampire_past_the_end_of_the_turn: olivia_bites((A_BRUTE, &[], THEIRS, Hers::AndTheTurnEnds, 0));
    olivia_voldaren_has_no_counter_for_a_target_destroyed_in_response: olivia_bites((A_BRUTE, &[], THEIRS, Hers::TheTargetIsDestroyedInResponse, 0));
    olivia_voldaren_has_no_counter_for_a_target_that_gains_hexproof_in_response: olivia_bites((A_BRUTE, &[], THEIRS, Hers::TheTargetGainsHexproofInResponse, 0));
    olivia_voldaren_destroyed_in_response_makes_a_vampire_all_the_same: olivia_bites((A_BRUTE, &[], THEIRS, Hers::SheIsDestroyedInResponse, 0));
    olivia_voldaren_of_the_second_player_destroyed_in_response_makes_a_vampire_all_the_same: olivia_bites((A_BRUTE, &[], THEIRS, Hers::SheIsDestroyedInResponse, 1));
    olivia_voldaren_brought_back_in_response_has_no_counter: olivia_bites((A_BRUTE, &[], THEIRS, Hers::SheIsBroughtBackInResponse, 0));
    olivia_voldaren_makes_no_vampire_for_one_mana_less: olivia_bites((A_BRUTE, &[], THEIRS, Hers::NotForOneManaLess, 0));
    olivia_voldaren_makes_no_vampire_for_mana_of_no_colour: olivia_bites((A_BRUTE, &[], THEIRS, Hers::NotForManaOfNoColour, 0));
}

a_colour_short! { Red
    olivia_voldaren_makes_no_vampire_with_colourless_for_its_red: olivia_bites((A_BRUTE, &[], THEIRS, Hers::NotForOneManaLess, 0));
}

/// What each ability of Olivia Voldaren's may be aimed at (CR 115.1,
/// 602.2b, 601.2c). On the battlefield, each player has a plain creature
/// and a Vampire, and the other player an artifact, a creature with
/// hexproof and a Vampire with it; in their graveyard is a Vampire card.
///
/// "another target creature": every creature there but herself, whosever
/// it is, and not one of the other player's that has hexproof (702.11b).
/// "target Vampire": every Vampire on the battlefield, her controller's
/// own and herself among them, and no creature that is none; a Vampire
/// card in a graveyard is not a Vampire (109.2). Neither at a player or at
/// a permanent that is no creature.
fn olivia_is_aimed_only_as_she_says((n, whose): (usize, u8)) {
    let (mut registry, mut state, card) = board(Box::new(OliviaVoldaren));
    let other = 1 - whose;
    let olivia = on_the_battlefield(&mut state, &registry, card, whose);
    let mut there = [olivia; 4];
    for (slot, (plain, whose)) in there.iter_mut().zip([(A_CREATURE, whose), (A_CREATURE, other), (A_VAMPIRE, whose), (A_VAMPIRE, other)]) {
        *slot = a_creature_of(&mut state, &mut registry, plain, whose);
    }
    let artifact = a_permanent(&mut state, &mut registry, Permanent::Artifact, (other, other));
    let hermit = a_creature_of(&mut state, &mut registry, A_HERMIT, other);
    let hidden = a_creature_of(&mut state, &mut registry, A_HIDDEN_VAMPIRE, other);
    let buried = in_the_graveyard(&mut state, &mut registry, A_VAMPIRE, other);
    in_the_main_phase_of(&mut state, whose);
    let it = Target::Object;
    let (you, them) = (Target::Player(PlayerId(whose)), Target::Player(PlayerId(other)));
    if n == BITES {
        is_aimed_only_at(&mut state, &registry, olivia, (OLIVIA, n), &there.map(it), &[it(olivia), it(artifact), it(hermit), it(hidden), it(buried), you, them]);
    } else {
        is_aimed_only_at(&mut state, &registry, olivia, (OLIVIA, n), &[it(olivia), it(there[2]), it(there[3])],
            &[it(there[0]), it(there[1]), it(artifact), it(hermit), it(hidden), it(buried), you, them]);
    }
    std::mem::forget((registry, state));
}

/// Olivia Voldaren bites a 1/1 of her controller's with Lord of Lineage
/// beside them, "Other Vampire creatures you control get +2/+2." (the
/// ruling of 2017-03-14: "If Olivia Voldaren deals lethal damage to a
/// creature with its first activated ability, that creature will become a
/// Vampire before dying."): the damage is dealt and the creature becomes a
/// Vampire in the one resolution, and whether it dies is asked after (CR
/// 704.3, 704.4). It is a 3/3 with 1 damage marked on it, and lives. She
/// is a 6/6 with the Lord's +2/+2 and her counter.
fn olivia_bites_one_that_lives_as_a_vampire(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(OliviaVoldaren));
    let olivia = on_the_battlefield(&mut state, &registry, card, whose);
    let lord = registry.the_card(Box::new(BloodlineKeeper));
    let lord = on_the_battlefield(&mut state, &registry, lord, whose);
    state.get_object_mut(lord).expect("just created").is_transformed = true;
    let whelp = a_creature_of(&mut state, &mut registry, A_WHELP, whose);
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);
    assert!(expected.of(olivia).power_now == Some(5) && expected.of(whelp).power_now == Some(1));

    is_used_at(&mut state, &registry, &mut expected, olivia, (OLIVIA, BITES), whelp);
    the_top_resolves(&mut state, &registry, &mut expected);
    expected.of(whelp).damage = 1;
    changes_size(&mut expected, whelp, 2);
    has_counters_more(&state, &mut expected, olivia, 1);
    nothing_has_triggered(&state, &registry, &expected);
    is_printed_and(&state, &registry, whelp, (A_WHELP.name, what_it_prints(A_WHELP)), "Vampire", &[]);
    std::mem::forget((registry, state));
}

/// Olivia Voldaren bites the other player's Unbreathing Horde with two
/// +1/+1 counters: "If this creature would be dealt damage, prevent that
/// damage and remove a +1/+1 counter from it." No damage is marked on it
/// (CR 615.6), it has a counter fewer, and what the rest of her ability
/// says does not hang on the damage: it is a Vampire as well as a Zombie,
/// and she has her counter.
fn olivia_bites_the_horde(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(OliviaVoldaren));
    let olivia = on_the_battlefield(&mut state, &registry, card, whose);
    let horde = registry.the_card(Box::new(UnbreathingHorde));
    let horde = on_the_battlefield(&mut state, &registry, horde, 1 - whose);
    state.get_object_mut(horde).expect("just created").counters.insert(CounterType::PlusOnePlusOne, 2);
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    is_used_at(&mut state, &registry, &mut expected, olivia, (OLIVIA, BITES), horde);
    the_top_resolves(&mut state, &registry, &mut expected);
    expected.of(horde).counters = 1;
    changes_size(&mut expected, horde, -1);
    has_counters_more(&state, &mut expected, olivia, 1);
    nothing_has_triggered(&state, &registry, &expected);
    is_printed_and(&state, &registry, horde, ("Unbreathing Horde", oracle::printed("Unbreathing Horde")), "Vampire", JUST_BLACK);
    std::mem::forget((registry, state));
}

/// A 2/2 Vampire creature card with hexproof that prints nothing else.
const A_HIDDEN_VAMPIRE: Plain = Plain { name: "Plain Hidden Vampire", subtypes: &["Vampire"], keywords: &[Keyword::Hexproof], ..A_CREATURE };

/// Olivia Voldaren, "{3}{B}{B}: Gain control of target Vampire for as long
/// as you control Olivia Voldaren.", on the battlefield under the player
/// `whose` names. The other player has a 2/2 Vampire, tapped, with 1
/// damage marked on it, and a second Vampire beside it.
///
/// Her controller has priority with the mana of that cost in their pool,
/// and uses the ability at the first: it is on the stack, and the Vampire
/// still the other player's. Each player passes and it resolves: they
/// control the Vampire (CR 613.1b), which is still its owner's, tapped and
/// damaged as it was, and new to them this turn (302.6). The second is as
/// it was. The turn ends, and they control it yet; it untaps with their
/// permanents. Used at it again, nothing is other than it was.
///
/// The target gone in response, or one she may no longer target, the
/// ability does not resolve (608.2b). Herself gone before it does, "for as
/// long as you control Olivia Voldaren" has never started, and the effect
/// does nothing (611.2b); nor does it for the Olivia Voldaren who has been
/// brought back meanwhile, who is a new object (400.7).
///
/// The ability is not offered, and played all the same does nothing, for a
/// mana less or with no black mana.
fn olivia_takes((how, whose): (Hers, u8)) {
    let (mut registry, mut state, card) = board(Box::new(OliviaVoldaren));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let olivia = on_the_battlefield(&mut state, &registry, card, whose);
    let vampire = a_creature_of(&mut state, &mut registry, A_VAMPIRE, other);
    let o = state.get_object_mut(vampire).expect("just created");
    o.tapped = true;
    o.damage_marked = 1;
    a_creature_of(&mut state, &mut registry, A_VAMPIRE, other);
    let with = answers_to_her(&mut state, &mut registry, whose);
    if how == Hers::TheTurnSheArrives {
        state.get_object_mut(olivia).expect("just created").summoning_sick = true;
    }
    if how == Hers::AndTheTurnEnds {
        before_the_turn_of(&mut state, whose);
        comes_to_have_priority(&mut state, &registry, you);
    } else {
        has_priority_in_a_main_phase_of(&mut state, &registry, you, if how == Hers::InTheOtherPlayersTurn { other } else { whose });
    }
    if matches!(how, Hers::NotForOneManaLess | Hers::NotForManaOfNoColour) {
        let why = if how == Hers::NotForOneManaLess { Refused::ForOneManaLess } else { Refused::ForManaOfNoColour };
        is_not_activated(&mut state, &registry, olivia, (OLIVIA, TAKES), Some(Target::Object(vampire)), why);
        std::mem::forget((registry, state));
        return;
    }
    let mut expected = everything(&state, &registry);

    is_used_at(&mut state, &registry, &mut expected, olivia, (OLIVIA, TAKES), vampire);
    is_answered(&mut state, &registry, &mut expected, (olivia, whose), vampire, (how, &with));
    the_top_resolves(&mut state, &registry, &mut expected);
    if matches!(how, Hers::InHerControllersTurn | Hers::InTheOtherPlayersTurn | Hers::TheTurnSheArrives | Hers::Twice | Hers::AndTheTurnEnds) {
        is_under(&mut expected, vampire, whose);
    }
    nothing_has_triggered(&state, &registry, &expected);
    if how == Hers::Twice {
        is_used_at(&mut state, &registry, &mut expected, olivia, (OLIVIA, TAKES), vampire);
        the_top_resolves(&mut state, &registry, &mut expected);
        nothing_has_triggered(&state, &registry, &expected);
    }
    if how == Hers::AndTheTurnEnds {
        the_upkeep_begins(&mut state, &registry, &mut expected, whose);
        expected.of(vampire).damage = 0;
        nothing_has_triggered(&state, &registry, &expected);
    }
    std::mem::forget((registry, state));
}

/// How her controller comes to control Olivia Voldaren no more, or she
/// what she took, in a row of [`olivia_no_longer_holds`].
#[derive(Clone, Copy, PartialEq)]
enum Lost {
    /// The other player destroys her with Lightning Bolt.
    SheIsDestroyed,
    /// Her controller returns her to her owner's hand with Silent
    /// Departure.
    SheIsReturnedToHand,
    /// The other player gains control of her with Traitorous Blood, "Gain
    /// control of target creature until end of turn. Untap it. It gains
    /// trample and haste until end of turn.", and the turn ends.
    SheIsTakenForATurn,
}

/// Olivia Voldaren has made a Vampire of the other player's plain creature
/// with her first ability, and taken it and their own Vampire with her
/// second, both for the player `whose` names, and that player controls her
/// no more: "for as long as you control Olivia Voldaren" is over (CR
/// 611.2b), and both creatures are the other player's again before anyone
/// has priority, new to them this turn (302.6). The one she made a Vampire
/// is a Vampire yet: that has no end.
///
/// Taken from them with Traitorous Blood, in the other player's second
/// main phase, she is her controller's again when that turn ends (514.2).
/// What she held is not: the duration ended, and it does not begin again.
fn olivia_no_longer_holds((how, whose): (Lost, u8)) {
    let (mut registry, mut state, card) = board(Box::new(OliviaVoldaren));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let olivia = on_the_battlefield(&mut state, &registry, card, whose);
    let made = a_creature_of(&mut state, &mut registry, A_BRUTE, other);
    let vampire = a_creature_of(&mut state, &mut registry, A_VAMPIRE, other);
    let (by, name, spell): (_, _, Box<dyn CardBehavior>) = match how {
        // Two, for a 4/4.
        Lost::SheIsDestroyed => (other, "Lightning Bolt", Box::new(LightningBolt)),
        Lost::SheIsReturnedToHand => (whose, "Silent Departure", Box::new(SilentDeparture)),
        Lost::SheIsTakenForATurn => (other, "Traitorous Blood", Box::new(TraitorousBlood)),
    };
    let spell = an_answer(&mut state, &mut registry, spell, by);
    let another = an_answer(&mut state, &mut registry, Box::new(LightningBolt), other);
    if how == Lost::SheIsTakenForATurn {
        in_the_second_main_phase_of(&mut state, other);
        comes_to_have_priority(&mut state, &registry, you);
    } else {
        in_the_main_phase_of(&mut state, whose);
    }
    let mut expected = everything(&state, &registry);

    is_used_at(&mut state, &registry, &mut expected, olivia, (OLIVIA, BITES), made);
    the_top_resolves(&mut state, &registry, &mut expected);
    has_bitten(&state, &mut expected, olivia, made);
    for taken in [made, vampire] {
        comes_to_have_priority(&mut state, &registry, you);
        is_used_at(&mut state, &registry, &mut expected, olivia, (OLIVIA, TAKES), taken);
        the_top_resolves(&mut state, &registry, &mut expected);
        is_under(&mut expected, taken, whose);
        nothing_has_triggered(&state, &registry, &expected);
    }

    is_cast_by(&mut state, &registry, &mut expected, by, (spell, name), vec![Target::Object(olivia)]);
    match how {
        Lost::SheIsDestroyed => {
            expected.of(olivia).damage = 3;
            nothing_has_triggered(&state, &registry, &expected);
            is_cast_by(&mut state, &registry, &mut expected, other, (another, name), vec![Target::Object(olivia)]);
            has_died(&mut expected, olivia);
        }
        Lost::SheIsReturnedToHand => expected.goes_to(olivia, Zone::Hand),
        Lost::SheIsTakenForATurn => {
            is_under(&mut expected, olivia, other);
            expected.effects_until_end_of_turn = state.until_end_of_turn.len();
        }
    }
    is_under(&mut expected, made, other);
    is_under(&mut expected, vampire, other);
    nothing_has_triggered(&state, &registry, &expected);
    is_printed_and(&state, &registry, made, (A_BRUTE.name, what_it_prints(A_BRUTE)), "Vampire", &[]);

    if how == Lost::SheIsTakenForATurn {
        the_end_step_begins(&mut state, &registry, &mut expected);
        is_under(&mut expected, olivia, whose);
        expected.effects_until_end_of_turn = 0;
        expected.of(made).damage = 0;
        the_upkeep_begins(&mut state, &registry, &mut expected, whose);
        nothing_has_triggered(&state, &registry, &expected);
        is_printed_and(&state, &registry, made, (A_BRUTE.name, what_it_prints(A_BRUTE)), "Vampire", &[]);
    }
    std::mem::forget((registry, state));
}

/// Olivia Voldaren's second ability at a Vampire her controller, the
/// player `whose` names, already controls: a Vampire of their own, or
/// herself (`herself`), who is one. Both may be targeted, and it resolves
/// with nothing in the game other than it was: neither has come under
/// anyone's control who did not have it (CR 302.6).
fn olivia_takes_her_own((herself, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(OliviaVoldaren));
    let olivia = on_the_battlefield(&mut state, &registry, card, whose);
    let vampire = a_creature_of(&mut state, &mut registry, A_VAMPIRE, whose);
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);
    is_used_at(&mut state, &registry, &mut expected, olivia, (OLIVIA, TAKES), if herself { olivia } else { vampire });
    the_top_resolves(&mut state, &registry, &mut expected);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// The player `whose` names has gained control of the other player's Vampire
/// until end of turn with Traitorous Blood, and uses Olivia Voldaren's
/// second ability at it. Nothing changes: it is theirs already. But they
/// have it by two effects now, the later the one for as long as they control
/// Olivia (CR 613.7), and as the turn ends and the first is over it is
/// theirs yet. Olivia is destroyed in the other player's upkeep, and the
/// Vampire is the other player's again.
fn olivia_takes_what_is_borrowed(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(OliviaVoldaren));
    let other = 1 - whose;
    let olivia = on_the_battlefield(&mut state, &registry, card, whose);
    let vampire = a_creature_of(&mut state, &mut registry, A_VAMPIRE, other);
    let blood = an_answer(&mut state, &mut registry, Box::new(TraitorousBlood), whose);
    let bolt = an_answer(&mut state, &mut registry, Box::new(LightningBolt), other);
    in_the_second_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    is_cast_by(&mut state, &registry, &mut expected, whose, (blood, "Traitorous Blood"), vec![Target::Object(vampire)]);
    is_under(&mut expected, vampire, whose);
    expected.effects_until_end_of_turn = state.until_end_of_turn.len();
    nothing_has_triggered(&state, &registry, &expected);
    is_used_at(&mut state, &registry, &mut expected, olivia, (OLIVIA, TAKES), vampire);
    the_top_resolves(&mut state, &registry, &mut expected);
    nothing_has_triggered(&state, &registry, &expected);

    the_end_step_begins(&mut state, &registry, &mut expected);
    expected.effects_until_end_of_turn = 0;
    the_upkeep_begins(&mut state, &registry, &mut expected, other);
    nothing_has_triggered(&state, &registry, &expected);
    is_cast_by(&mut state, &registry, &mut expected, other, (bolt, "Lightning Bolt"), vec![Target::Object(olivia)]);
    has_died(&mut expected, olivia);
    is_under(&mut expected, vampire, other);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// Olivia Voldaren takes a Vampire of the other player's that is attacking
/// the player `whose` names, her controller: its controller changes, and it
/// is removed from combat (CR 506.4). It is still tapped. A creature having
/// been declared as an attacker, the declare blockers and combat damage steps
/// come all the same (508.8), with nothing attacking and no blockers asked
/// for, and no damage is dealt.
fn olivia_takes_an_attacker(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(OliviaVoldaren));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let olivia = on_the_battlefield(&mut state, &registry, card, whose);
    let vampire = a_creature_of(&mut state, &mut registry, A_VAMPIRE, other);
    at_the_beginning_of_combat_of(&mut state, other);
    let mut expected = everything(&state, &registry);

    is_declared_an_attacker(&mut state, &registry, &mut expected, vampire);
    comes_to_have_priority(&mut state, &registry, you);
    is_used_at(&mut state, &registry, &mut expected, olivia, (OLIVIA, TAKES), vampire);
    the_top_resolves(&mut state, &registry, &mut expected);
    is_under(&mut expected, vampire, whose);
    nothing_has_triggered(&state, &registry, &expected);
    assert!(!is_attacking(&state, vampire));
    for step in [Step::DeclareBlockers, Step::CombatDamage, Step::EndCombat] {
        the_step_ends(&mut state, &registry, step);
        to_the_next_decision(&mut state, &registry);
        expected.step = step;
        nothing_has_triggered(&state, &registry, &expected);
    }
    std::mem::forget((registry, state));
}

/// In response to Olivia Voldaren's second ability, aimed at a Vampire of
/// theirs, the other player takes her with an Olivia Voldaren of their own
/// (the ruling of 2017-03-14: "If you activate Olivia Voldaren's last
/// ability, and before that ability resolves you lose control of Olivia
/// Voldaren, the ability will resolve with no effect. You won't gain
/// control of the targeted Vampire.").
///
/// They then control two legendary permanents of that name, and keep their
/// own: the first is put into its owner's graveyard (CR 704.5j). Her
/// ability resolves for the player `whose` names, who controls no Olivia
/// Voldaren, and does nothing: the Vampire is the other player's, untapped
/// and not new to them.
fn olivia_is_taken_by_another_olivia(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(OliviaVoldaren));
    let other = 1 - whose;
    let olivia = on_the_battlefield(&mut state, &registry, card, whose);
    let theirs = on_the_battlefield(&mut state, &registry, card, other);
    let vampire = a_creature_of(&mut state, &mut registry, A_VAMPIRE, other);
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    is_used_at(&mut state, &registry, &mut expected, olivia, (OLIVIA, TAKES), vampire);
    comes_to_have_priority(&mut state, &registry, PlayerId(other));
    is_used_at(&mut state, &registry, &mut expected, theirs, (OLIVIA, TAKES), olivia);
    play(&mut state, &registry, &Action::PassPriority);
    play(&mut state, &registry, &Action::PassPriority);
    to_the_next_decision(&mut state, &registry);
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTarget { options, optional, effect, .. }, .. }) => {
            assert!(*player == PlayerId(other) && !*optional && matches!(effect, PendingEffect::LegendRuleKeep { .. }));
            assert!(options.len() == 2 && options.contains(&Target::Object(olivia)) && options.contains(&Target::Object(theirs)));
        }
        _ => panic!("the engine asks which of the two they keep"),
    }
    let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(Target::Object(theirs))) };
    play(&mut state, &registry, &answer);
    std::mem::forget(answer);
    to_the_next_decision(&mut state, &registry);
    has_died(&mut expected, olivia);
    expected.stack = 1;
    expected.priority = Some(state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));

    the_top_resolves(&mut state, &registry, &mut expected);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    olivia_voldaren_bites_only_another_creature: olivia_is_aimed_only_as_she_says((BITES, 0));
    olivia_voldaren_of_the_second_player_bites_only_another_creature: olivia_is_aimed_only_as_she_says((BITES, 1));
    olivia_voldaren_takes_only_a_vampire: olivia_is_aimed_only_as_she_says((TAKES, 0));
    olivia_voldaren_of_the_second_player_takes_only_a_vampire: olivia_is_aimed_only_as_she_says((TAKES, 1));
    olivia_voldaren_bites_a_creature_that_lives_as_a_vampire_of_the_lord_of_lineages: olivia_bites_one_that_lives_as_a_vampire(0);
    olivia_voldaren_makes_a_vampire_of_a_creature_her_damage_to_is_prevented: olivia_bites_the_horde(0);
    olivia_voldaren_takes_the_other_players_vampire: olivia_takes((Hers::InHerControllersTurn, 0));
    olivia_voldaren_of_the_second_player_takes_the_other_players_vampire: olivia_takes((Hers::InHerControllersTurn, 1));
    olivia_voldaren_takes_a_vampire_in_the_other_players_turn: olivia_takes((Hers::InTheOtherPlayersTurn, 0));
    olivia_voldaren_of_the_second_player_takes_a_vampire_in_the_other_players_turn: olivia_takes((Hers::InTheOtherPlayersTurn, 1));
    olivia_voldaren_takes_a_vampire_the_turn_she_arrives: olivia_takes((Hers::TheTurnSheArrives, 0));
    olivia_voldaren_takes_the_same_vampire_twice: olivia_takes((Hers::Twice, 0));
    olivia_voldaren_takes_a_vampire_past_the_end_of_the_turn: olivia_takes((Hers::AndTheTurnEnds, 0));
    olivia_voldaren_of_the_second_player_takes_a_vampire_past_the_end_of_the_turn: olivia_takes((Hers::AndTheTurnEnds, 1));
    olivia_voldaren_takes_no_vampire_destroyed_in_response: olivia_takes((Hers::TheTargetIsDestroyedInResponse, 0));
    olivia_voldaren_takes_no_vampire_that_gains_hexproof_in_response: olivia_takes((Hers::TheTargetGainsHexproofInResponse, 0));
    olivia_voldaren_destroyed_in_response_takes_nothing: olivia_takes((Hers::SheIsDestroyedInResponse, 0));
    olivia_voldaren_of_the_second_player_destroyed_in_response_takes_nothing: olivia_takes((Hers::SheIsDestroyedInResponse, 1));
    olivia_voldaren_brought_back_in_response_takes_nothing: olivia_takes((Hers::SheIsBroughtBackInResponse, 0));
    olivia_voldaren_takes_no_vampire_for_one_mana_less: olivia_takes((Hers::NotForOneManaLess, 0));
    olivia_voldaren_takes_no_vampire_for_mana_of_no_colour: olivia_takes((Hers::NotForManaOfNoColour, 0));
    olivia_voldaren_destroyed_gives_back_what_she_took: olivia_no_longer_holds((Lost::SheIsDestroyed, 0));
    olivia_voldaren_of_the_second_player_destroyed_gives_back_what_she_took: olivia_no_longer_holds((Lost::SheIsDestroyed, 1));
    olivia_voldaren_returned_to_hand_gives_back_what_she_took: olivia_no_longer_holds((Lost::SheIsReturnedToHand, 0));
    olivia_voldaren_taken_for_a_turn_gives_back_what_she_took_for_good: olivia_no_longer_holds((Lost::SheIsTakenForATurn, 0));
    olivia_voldaren_of_the_second_player_taken_for_a_turn_gives_back_what_she_took_for_good: olivia_no_longer_holds((Lost::SheIsTakenForATurn, 1));
    olivia_voldaren_takes_her_controllers_own_vampire: olivia_takes_her_own((false, 0));
    olivia_voldaren_takes_herself: olivia_takes_her_own((true, 0));
    olivia_voldaren_takes_past_the_end_of_the_turn_a_vampire_borrowed_for_it: olivia_takes_what_is_borrowed(0);
    olivia_voldaren_of_the_second_player_takes_past_the_end_of_the_turn_a_vampire_borrowed_for_it: olivia_takes_what_is_borrowed(1);
    olivia_voldaren_takes_an_attacking_vampire_out_of_combat: olivia_takes_an_attacker(0);
    olivia_voldaren_of_the_second_player_takes_an_attacking_vampire_out_of_combat: olivia_takes_an_attacker(1);
    olivia_voldaren_taken_in_response_takes_nothing: olivia_is_taken_by_another_olivia(0);
}

a_colour_short! { Black
    olivia_voldaren_takes_no_vampire_with_colourless_for_its_black: olivia_takes((Hers::NotForOneManaLess, 0));
}

// ---------------------------------------------------------------------
// Daybreak Ranger // Nightfall Predator
// ---------------------------------------------------------------------

const RANGER: &str = "Daybreak Ranger";
const PREDATOR: &str = "Nightfall Predator";

/// A 2/2 creature card with flying that prints nothing else.
const A_FLEDGLING: Plain = Plain { name: "Plain Fledgling", keywords: &[Keyword::Flying], ..A_CREATURE };
/// A 2/2 creature card with flying and hexproof that prints nothing else.
const A_HIDDEN_FLIER: Plain = Plain { name: "Plain Hidden Flier", keywords: &[Keyword::Flying, Keyword::Hexproof], ..A_CREATURE };
/// A 4/4 creature card that prints nothing else.
const A_MATCH: Plain = Plain { name: "Plain Match", power: Some(4), toughness: Some(4), ..A_CREATURE };

/// `id`, a creature, is dealt `n` damage by another (CR 120.3e), and dies
/// if that is lethal (704.5g). `expected` is changed to that.
fn is_dealt(expected: &mut Everything, id: ObjectId, n: u32) {
    let seen = expected.of(id);
    seen.damage += n;
    if n > 0 && seen.toughness_now.is_some_and(|t| i64::from(t) <= i64::from(seen.damage)) {
        has_died(expected, id);
    }
}

/// How a row of [`daybreak_ranger_shoots`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Shot {
    InItsControllersTurn,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// The other player destroys the target with Doom Blade in response.
    TheTargetIsDestroyedInResponse,
    /// The other player destroys the Ranger with Lightning Bolt in
    /// response.
    TheRangerIsDestroyedInResponse,
    /// The Ranger's controller casts Moonmist in response: "Transform all
    /// Humans." The Ranger, a Human, is Nightfall Predator as its ability
    /// resolves.
    TheRangerTransformsInResponse,
    NotTapped,
    NotTheTurnItArrives,
}

/// Daybreak Ranger, "{T}: This creature deals 2 damage to target creature
/// with flying.", on the battlefield under the player `whose` names;
/// `flier` is a creature with flying of the other player's or, `its_theirs`
/// being false, of its controller's.
///
/// Its controller has priority and uses the ability at the creature: the
/// Ranger is tapped, and nothing else has happened. Each player passes and
/// it resolves: the creature has 2 damage marked on it, or is dead of it
/// (CR 120.3e, 704.5g), and nothing else of the game has changed.
///
/// The target gone in response, the ability does not resolve (608.2b). The
/// Ranger gone in response, it still deals the damage (113.7a: "The source
/// can still perform the action even though it no longer exists."); and
/// transformed in response, the ability on the stack is the one that was
/// used, and it deals 2 damage and does not fight.
///
/// The ability is not offered, and played all the same does nothing, with
/// the Ranger tapped, and in the turn it came under its controller's
/// control (302.6).
fn daybreak_ranger_shoots((flier, its_theirs, how, whose): (Plain, bool, Shot, u8)) {
    let (mut registry, mut state, card) = board(Box::new(DaybreakRanger));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let ranger = on_the_battlefield(&mut state, &registry, card, whose);
    let target = a_creature_of(&mut state, &mut registry, flier, if its_theirs { other } else { whose });
    let blade = an_answer(&mut state, &mut registry, Box::new(DoomBlade), other);
    let bolt = an_answer(&mut state, &mut registry, Box::new(LightningBolt), other);
    let moonmist = an_answer(&mut state, &mut registry, Box::new(Moonmist), whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, you, if how == Shot::InTheOtherPlayersTurn { other } else { whose });
    if matches!(how, Shot::NotTapped | Shot::NotTheTurnItArrives) {
        let why = if how == Shot::NotTapped { Refused::Tapped } else { Refused::TheTurnItArrives };
        is_not_activated(&mut state, &registry, ranger, (RANGER, 0), Some(Target::Object(target)), why);
        std::mem::forget((registry, state));
        return;
    }
    let mut expected = everything(&state, &registry);

    expected.of(ranger).tapped = true;
    is_used_at(&mut state, &registry, &mut expected, ranger, (RANGER, 0), target);
    match how {
        Shot::TheTargetIsDestroyedInResponse => {
            is_doom_bladed(&mut state, &registry, &mut expected, (blade, other), target);
        }
        Shot::TheRangerIsDestroyedInResponse => {
            is_cast_by(&mut state, &registry, &mut expected, other, (bolt, "Lightning Bolt"), vec![Target::Object(ranger)]);
            has_died(&mut expected, ranger);
        }
        Shot::TheRangerTransformsInResponse => {
            is_cast_by(&mut state, &registry, &mut expected, whose, (moonmist, "Moonmist"), Vec::new());
            has_turned(&mut expected, ranger);
            // "Prevent all combat damage that would be dealt this turn by
            // creatures other than Werewolves and Wolves": it stands there,
            // and is of no damage this row has.
            expected.effects_until_end_of_turn = state.until_end_of_turn.len();
            has_what_is_printed(&state, &registry, ranger, oracle::printed(PREDATOR));
        }
        _ => {}
    }
    assert!(the_same(&everything(&state, &registry), &expected));

    the_top_resolves(&mut state, &registry, &mut expected);
    if how != Shot::TheTargetIsDestroyedInResponse {
        is_dealt(&mut expected, target, 2);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// `ranger` has transformed, Nightfall Predator's face up: a 4/4, or as
/// much larger or smaller than one as it was than a 2/2. `expected` is
/// changed to that: it is the same permanent and nothing else of it has
/// changed (CR 701.27c).
fn has_turned(expected: &mut Everything, ranger: ObjectId) {
    expected.of(ranger).transformed = true;
    changes_size(expected, ranger, 2);
}

/// No creature on the battlefield has flying, and the player `whose` names,
/// in their main phase, is not offered Daybreak Ranger's ability. They cast
/// Spectral Flight on the other player's plain 2/2, "Enchanted creature gets
/// +2/+2 and has flying.", and are offered it at that creature and at
/// nothing else. They use it there.
///
/// Resolved, the 4/4 has 2 damage marked on it. With the Aura destroyed by
/// the other player's Naturalize in response (`grounded`) the target is a
/// creature without flying, no legal one, and the ability does not resolve
/// (CR 608.2b): the 2/2 has no damage on it, and the Ranger stays tapped.
fn daybreak_ranger_shoots_a_creature_given_flight((grounded, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(DaybreakRanger));
    let other = 1 - whose;
    let ranger = on_the_battlefield(&mut state, &registry, card, whose);
    let creature = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    let flight = an_answer(&mut state, &mut registry, Box::new(SpectralFlight), whose);
    let naturalize = an_answer(&mut state, &mut registry, Box::new(Naturalize), other);
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    is_offered_exactly(&state, &registry, ranger, &[]);
    mana_for_symbols(&mut state, PlayerId(whose), oracle::cost("Spectral Flight"));
    cast_and_resolve(&mut state, &registry, flight, vec![Target::Object(creature)]);
    is_there(&mut expected, flight, oracle::printed("Spectral Flight"), whose);
    expected.of(flight).attached_to = Some(creature);
    changes_size(&mut expected, creature, 2);
    nothing_has_triggered(&state, &registry, &expected);

    is_aimed_only_at(&mut state, &registry, ranger, (RANGER, 0), &[Target::Object(creature)], &[Target::Object(ranger)]);
    expected.of(ranger).tapped = true;
    is_used_at(&mut state, &registry, &mut expected, ranger, (RANGER, 0), creature);
    if grounded {
        is_cast_by(&mut state, &registry, &mut expected, other, (naturalize, "Naturalize"), vec![Target::Object(flight)]);
        expected.is_buried(flight, whose);
        changes_size(&mut expected, creature, -2);
        assert!(the_same(&everything(&state, &registry), &expected));
    }
    the_top_resolves(&mut state, &registry, &mut expected);
    if !grounded {
        is_dealt(&mut expected, creature, 2);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// What each face's ability may be aimed at (CR 115.1, 602.2b, 601.2c).
/// On the battlefield, each player has a plain creature and one with
/// flying, and the other player an artifact, and a creature with hexproof
/// and one with that and flying; in their graveyard is a creature card with
/// flying.
///
/// Daybreak Ranger's "target creature with flying" is each creature there
/// with flying, whosever it is, but one of the other player's with hexproof
/// (702.11b), and none without it. Nightfall Predator's "target creature"
/// is each creature there, whosever it is, itself among them, but one of
/// the other player's with hexproof. Neither is a player, a permanent that
/// is no creature, or a card in a graveyard (109.2).
fn daybreak_ranger_is_aimed_only_as_it_says((as_the_predator, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(DaybreakRanger));
    let other = 1 - whose;
    let ranger = on_the_battlefield(&mut state, &registry, card, whose);
    let mut there = [ranger; 4];
    for (slot, (plain, whose)) in there.iter_mut().zip([(A_FLEDGLING, whose), (A_FLEDGLING, other), (A_CREATURE, whose), (A_CREATURE, other)]) {
        *slot = a_creature_of(&mut state, &mut registry, plain, whose);
    }
    let artifact = a_permanent(&mut state, &mut registry, Permanent::Artifact, (other, other));
    let hermit = a_creature_of(&mut state, &mut registry, A_HERMIT, other);
    let hidden = a_creature_of(&mut state, &mut registry, A_HIDDEN_FLIER, other);
    let buried = in_the_graveyard(&mut state, &mut registry, A_FLEDGLING, other);
    let it = Target::Object;
    let (you, them) = (Target::Player(PlayerId(whose)), Target::Player(PlayerId(other)));
    if as_the_predator {
        before_the_turn_of(&mut state, whose);
        let mut expected = everything(&state, &registry);
        night_falls(&mut state, &registry, &mut expected, ranger, whose);
        is_aimed_only_at(&mut state, &registry, ranger, (PREDATOR, 0), &[it(ranger), it(there[0]), it(there[1]), it(there[2]), it(there[3])],
            &[it(artifact), it(hermit), it(hidden), it(buried), you, them]);
    } else {
        in_the_main_phase_of(&mut state, whose);
        is_aimed_only_at(&mut state, &registry, ranger, (RANGER, 0), &[it(there[0]), it(there[1])],
            &[it(ranger), it(there[2]), it(there[3]), it(artifact), it(hermit), it(hidden), it(buried), you, them]);
    }
    std::mem::forget((registry, state));
}

/// No spell was cast this turn. It ends, and at the beginning of the upkeep
/// of the player `whose` names "if no spells were cast last turn, transform
/// this creature" of `ranger`, Daybreak Ranger, whoever controls it, is on
/// the stack and nothing else has changed but the turn; each player passes
/// and it resolves. It is Nightfall Predator, the same permanent.
/// `expected` is changed to that.
fn night_falls(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, ranger: ObjectId, whose: u8) {
    the_upkeep_begins(state, registry, expected, whose);
    the_top_is_a_trigger_of(state, ranger, None, 1);
    expected.stack = 1;
    assert!(the_same(&everything(state, registry), expected));
    the_top_resolves(state, registry, expected);
    has_turned(expected, ranger);
    nothing_has_triggered(state, registry, expected);
}

/// How a row of [`nightfall_predator_fights`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Fight {
    InItsControllersUpkeep,
    InTheOtherPlayersUpkeep,
    /// The other player destroys the target with Doom Blade in response.
    TheTargetIsDestroyedInResponse,
    /// The other player gives the target, their creature, hexproof with
    /// Ranger's Guile in response.
    TheTargetGainsHexproofInResponse,
    /// The other player destroys the Predator with Doom Blade in response.
    ThePredatorIsDestroyedInResponse,
    /// Its controller casts Spidery Grasp on it in response: "Untap target
    /// creature. It gets +2/+4 and gains reach until end of turn."
    ThePredatorGrowsInResponse,
    NotForNoMana,
    NotForManaOfNoColour,
    NotTapped,
    NotTheTurnItArrives,
}

/// Daybreak Ranger under the player `whose` names has become Nightfall
/// Predator at an upkeep by its own trigger ([`night_falls`]), and `with`
/// is a creature of the other player's or, `its_theirs` being false, of its
/// controller's: "{R}, {T}: This creature fights target creature. (Each
/// deals damage equal to its power to the other.)"
///
/// Its controller has priority with {R} in their pool and uses the ability
/// at the creature: the Predator is tapped and the mana spent, and nothing
/// else has happened. Each player passes and it resolves (CR 701.14a): the
/// creature is dealt damage equal to the Predator's power, 4, and the
/// Predator damage equal to the creature's, both at once, and each that has
/// lethal damage dies (704.5g). A creature of power 0 deals none, and nor
/// does one of less (107.1b, 120.8); one with lifelink has its controller
/// gain as much life as it deals (702.15b). What power each has is asked as
/// the ability resolves (608.2h): a Predator grown to 6/8 in response, and
/// untapped by the same spell, deals 6.
///
/// The target destroyed or with hexproof in response, the ability does not
/// resolve, and the Predator is dealt nothing (608.2b); the Predator gone
/// in response, neither deals damage (701.14b).
///
/// The ability is not offered, and played all the same does nothing, with
/// no mana, for mana that is not red, with the Predator tapped, and in the
/// turn it came under its controller's control (302.6).
fn nightfall_predator_fights((with, its_theirs, how, whose): (Plain, bool, Fight, u8)) {
    let (mut registry, mut state, card) = board(Box::new(DaybreakRanger));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let ranger = on_the_battlefield(&mut state, &registry, card, whose);
    let target = a_creature_of(&mut state, &mut registry, with, if its_theirs { other } else { whose });
    let blade = an_answer(&mut state, &mut registry, Box::new(DoomBlade), other);
    let guile = an_answer(&mut state, &mut registry, Box::new(RangersGuile), other);
    let grasp = an_answer(&mut state, &mut registry, Box::new(SpideryGrasp), whose);
    let upkeep_of = if how == Fight::InTheOtherPlayersUpkeep { other } else { whose };
    before_the_turn_of(&mut state, upkeep_of);
    let mut expected = everything(&state, &registry);
    night_falls(&mut state, &registry, &mut expected, ranger, upkeep_of);
    has_what_is_printed(&state, &registry, ranger, oracle::printed(PREDATOR));
    comes_to_have_priority(&mut state, &registry, you);
    let why = match how {
        Fight::NotForNoMana => Some(Refused::ForOneManaLess),
        Fight::NotForManaOfNoColour => Some(Refused::ForManaOfNoColour),
        Fight::NotTapped => Some(Refused::Tapped),
        Fight::NotTheTurnItArrives => Some(Refused::TheTurnItArrives),
        _ => None,
    };
    if let Some(why) = why {
        is_not_activated(&mut state, &registry, ranger, (PREDATOR, 0), Some(Target::Object(target)), why);
        std::mem::forget((registry, state));
        return;
    }

    expected.of(ranger).tapped = true;
    is_used_at(&mut state, &registry, &mut expected, ranger, (PREDATOR, 0), target);
    match how {
        Fight::TheTargetIsDestroyedInResponse => {
            is_doom_bladed(&mut state, &registry, &mut expected, (blade, other), target);
        }
        Fight::ThePredatorIsDestroyedInResponse => {
            is_doom_bladed(&mut state, &registry, &mut expected, (blade, other), ranger);
            // A card in a graveyard has its front face's characteristics.
            expected.of(ranger).transformed = false;
        }
        Fight::TheTargetGainsHexproofInResponse => {
            is_cast_by(&mut state, &registry, &mut expected, other, (guile, "Ranger's Guile"), vec![Target::Object(target)]);
            changes_size(&mut expected, target, 1);
            expected.effects_until_end_of_turn = state.until_end_of_turn.len();
        }
        Fight::ThePredatorGrowsInResponse => {
            is_cast_by(&mut state, &registry, &mut expected, whose, (grasp, "Spidery Grasp"), vec![Target::Object(ranger)]);
            let seen = expected.of(ranger);
            (seen.tapped, seen.power_now, seen.toughness_now) = (false, Some(6), Some(8));
            expected.effects_until_end_of_turn = state.until_end_of_turn.len();
        }
        _ => {}
    }
    assert!(the_same(&everything(&state, &registry), &expected));

    the_top_resolves(&mut state, &registry, &mut expected);
    if !matches!(how, Fight::TheTargetIsDestroyedInResponse | Fight::TheTargetGainsHexproofInResponse | Fight::ThePredatorIsDestroyedInResponse) {
        let deals = u32::try_from(with.power.expect("a creature")).unwrap_or(0);
        if with.keywords.contains(&Keyword::Lifelink) {
            expected.players[usize::from(if its_theirs { other } else { whose })].life += i32::try_from(deals).expect("a small power");
        }
        is_dealt(&mut expected, ranger, deals);
        if expected.of(ranger).zone == Zone::Graveyard {
            expected.of(ranger).transformed = false;
        }
        is_dealt(&mut expected, target, if how == Fight::ThePredatorGrowsInResponse { 6 } else { 4 });
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// Nightfall Predator's ability at itself, a creature like any other: "If a
/// creature fights itself, it deals damage to itself equal to twice its
/// power." (CR 701.14c). A 4/4 deals itself 8 and dies. With Sensory
/// Deprivation on it (`deprived`), "Enchanted creature gets -3/-0.", a 1/4
/// deals itself 2, and lives with that marked on it.
fn nightfall_predator_fights_itself((deprived, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(DaybreakRanger));
    let ranger = on_the_battlefield(&mut state, &registry, card, whose);
    if deprived {
        let aura = registry.the_card(Box::new(SensoryDeprivation));
        let aura = on_the_battlefield(&mut state, &registry, aura, 1 - whose);
        state.get_object_mut(aura).expect("just created").attached_to = Some(ranger);
    }
    before_the_turn_of(&mut state, whose);
    let mut expected = everything(&state, &registry);
    night_falls(&mut state, &registry, &mut expected, ranger, whose);
    assert!(expected.of(ranger).power_now == Some(if deprived { 1 } else { 4 }));

    expected.of(ranger).tapped = true;
    is_used_at(&mut state, &registry, &mut expected, ranger, (PREDATOR, 0), ranger);
    the_top_resolves(&mut state, &registry, &mut expected);
    is_dealt(&mut expected, ranger, if deprived { 2 } else { 8 });
    if !deprived {
        expected.of(ranger).transformed = false;
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    daybreak_ranger_shoots_a_flier: daybreak_ranger_shoots((A_WINGED_CREATURE_CARD, THEIRS, Shot::InItsControllersTurn, 0));
    daybreak_ranger_of_the_second_player_shoots_a_flier: daybreak_ranger_shoots((A_WINGED_CREATURE_CARD, THEIRS, Shot::InItsControllersTurn, 1));
    daybreak_ranger_shoots_a_flier_of_toughness_two_dead: daybreak_ranger_shoots((A_FLEDGLING, THEIRS, Shot::InItsControllersTurn, 0));
    daybreak_ranger_shoots_its_controllers_own_flier: daybreak_ranger_shoots((A_WINGED_CREATURE_CARD, YOURS, Shot::InItsControllersTurn, 0));
    daybreak_ranger_shoots_in_the_other_players_turn: daybreak_ranger_shoots((A_WINGED_CREATURE_CARD, THEIRS, Shot::InTheOtherPlayersTurn, 0));
    daybreak_ranger_of_the_second_player_shoots_in_the_other_players_turn: daybreak_ranger_shoots((A_FLEDGLING, THEIRS, Shot::InTheOtherPlayersTurn, 1));
    daybreak_ranger_shoots_at_a_flier_destroyed_in_response: daybreak_ranger_shoots((A_WINGED_CREATURE_CARD, THEIRS, Shot::TheTargetIsDestroyedInResponse, 0));
    daybreak_ranger_destroyed_in_response_still_shoots: daybreak_ranger_shoots((A_WINGED_CREATURE_CARD, THEIRS, Shot::TheRangerIsDestroyedInResponse, 0));
    daybreak_ranger_of_the_second_player_destroyed_in_response_still_shoots: daybreak_ranger_shoots((A_FLEDGLING, THEIRS, Shot::TheRangerIsDestroyedInResponse, 1));
    daybreak_ranger_transformed_in_response_shoots_and_does_not_fight: daybreak_ranger_shoots((A_WINGED_CREATURE_CARD, THEIRS, Shot::TheRangerTransformsInResponse, 0));
    daybreak_ranger_does_not_shoot_tapped: daybreak_ranger_shoots((A_WINGED_CREATURE_CARD, THEIRS, Shot::NotTapped, 0));
    daybreak_ranger_does_not_shoot_the_turn_it_arrives: daybreak_ranger_shoots((A_WINGED_CREATURE_CARD, THEIRS, Shot::NotTheTurnItArrives, 0));
    daybreak_ranger_shoots_a_creature_an_aura_gives_flying: daybreak_ranger_shoots_a_creature_given_flight((false, 0));
    daybreak_ranger_does_not_shoot_a_creature_that_has_lost_flying: daybreak_ranger_shoots_a_creature_given_flight((true, 0));
    daybreak_ranger_of_the_second_player_does_not_shoot_a_creature_that_has_lost_flying: daybreak_ranger_shoots_a_creature_given_flight((true, 1));
    daybreak_ranger_shoots_only_at_a_creature_with_flying: daybreak_ranger_is_aimed_only_as_it_says((false, 0));
    daybreak_ranger_of_the_second_player_shoots_only_at_a_creature_with_flying: daybreak_ranger_is_aimed_only_as_it_says((false, 1));
    daybreak_ranger_as_the_predator_fights_any_creature_and_nothing_else: daybreak_ranger_is_aimed_only_as_it_says((true, 0));
    daybreak_ranger_of_the_second_player_as_the_predator_fights_any_creature_and_nothing_else: daybreak_ranger_is_aimed_only_as_it_says((true, 1));
    daybreak_ranger_as_the_predator_fights_a_smaller_creature: nightfall_predator_fights((A_CREATURE, THEIRS, Fight::InItsControllersUpkeep, 0));
    daybreak_ranger_of_the_second_player_as_the_predator_fights_a_smaller_creature: nightfall_predator_fights((A_BRUTE, THEIRS, Fight::InItsControllersUpkeep, 1));
    daybreak_ranger_as_the_predator_and_a_creature_of_its_size_kill_each_other: nightfall_predator_fights((A_MATCH, THEIRS, Fight::InItsControllersUpkeep, 0));
    daybreak_ranger_as_the_predator_loses_to_a_larger_creature: nightfall_predator_fights((A_GIANT, THEIRS, Fight::InItsControllersUpkeep, 0));
    daybreak_ranger_as_the_predator_fights_a_creature_of_no_power: nightfall_predator_fights((A_BARRIER, THEIRS, Fight::InItsControllersUpkeep, 0));
    daybreak_ranger_as_the_predator_fights_a_creature_of_less_than_no_power: nightfall_predator_fights((A_WRAITH, THEIRS, Fight::InItsControllersUpkeep, 0));
    daybreak_ranger_as_the_predator_fights_a_creature_with_lifelink: nightfall_predator_fights((A_HEALER, THEIRS, Fight::InItsControllersUpkeep, 0));
    daybreak_ranger_as_the_predator_fights_its_controllers_own_creature: nightfall_predator_fights((A_BRUTE, YOURS, Fight::InItsControllersUpkeep, 0));
    daybreak_ranger_as_the_predator_fights_in_the_other_players_turn: nightfall_predator_fights((A_BRUTE, THEIRS, Fight::InTheOtherPlayersUpkeep, 0));
    daybreak_ranger_of_the_second_player_as_the_predator_fights_in_the_other_players_turn: nightfall_predator_fights((A_CREATURE, THEIRS, Fight::InTheOtherPlayersUpkeep, 1));
    daybreak_ranger_as_the_predator_fights_nothing_once_the_target_is_destroyed: nightfall_predator_fights((A_BRUTE, THEIRS, Fight::TheTargetIsDestroyedInResponse, 0));
    daybreak_ranger_as_the_predator_fights_nothing_once_the_target_has_hexproof: nightfall_predator_fights((A_BRUTE, THEIRS, Fight::TheTargetGainsHexproofInResponse, 0));
    daybreak_ranger_as_the_predator_destroyed_in_response_fights_nothing: nightfall_predator_fights((A_BRUTE, THEIRS, Fight::ThePredatorIsDestroyedInResponse, 0));
    daybreak_ranger_of_the_second_player_as_the_predator_destroyed_in_response_fights_nothing: nightfall_predator_fights((A_CREATURE, THEIRS, Fight::ThePredatorIsDestroyedInResponse, 1));
    daybreak_ranger_as_the_predator_grown_in_response_deals_what_power_it_has: nightfall_predator_fights((A_GIANT, THEIRS, Fight::ThePredatorGrowsInResponse, 0));
    daybreak_ranger_as_the_predator_does_not_fight_for_no_mana: nightfall_predator_fights((A_BRUTE, THEIRS, Fight::NotForNoMana, 0));
    daybreak_ranger_as_the_predator_does_not_fight_for_mana_of_no_colour: nightfall_predator_fights((A_BRUTE, THEIRS, Fight::NotForManaOfNoColour, 0));
    daybreak_ranger_as_the_predator_does_not_fight_tapped: nightfall_predator_fights((A_BRUTE, THEIRS, Fight::NotTapped, 0));
    daybreak_ranger_as_the_predator_does_not_fight_the_turn_it_arrives: nightfall_predator_fights((A_BRUTE, THEIRS, Fight::NotTheTurnItArrives, 0));
    daybreak_ranger_as_the_predator_fights_itself_and_dies: nightfall_predator_fights_itself((false, 0));
    daybreak_ranger_as_the_predator_fights_itself_for_twice_its_power: nightfall_predator_fights_itself((true, 0));
}

// ---------------------------------------------------------------------
// Essence of the Wild
// ---------------------------------------------------------------------

const ESSENCE: &str = "Essence of the Wild";

/// A noncreature artifact card for {2} that prints nothing else.
const A_DEVICE: Plain = Plain { name: "Plain Device", types: &[CardType::Artifact], power: None, toughness: None, ..A_CREATURE };

/// Essence of the Wild, `owner`'s card, on the battlefield under the player
/// `whose` names, there since before this turn. If it is `worn`, it is
/// tapped, has 2 damage marked on it and a +1/+1 counter, and has Spectral
/// Flight attached to it, "Enchanted creature gets +2/+2 and has flying.":
/// a 9/9 with flying.
fn an_essence(state: &mut GameState, registry: &mut CardRegistry, card: CardId, (owner, whose): (u8, u8), worn: bool) -> ObjectId {
    let essence = on_the_battlefield(state, registry, card, owner);
    state.get_object_mut(essence).expect("just created").controller = PlayerId(whose);
    if worn {
        let o = state.get_object_mut(essence).expect("just created");
        o.tapped = true;
        o.damage_marked = 2;
        o.counters.insert(CounterType::PlusOnePlusOne, 1);
        let flight = registry.the_card(Box::new(SpectralFlight));
        let flight = on_the_battlefield(state, registry, flight, whose);
        state.get_object_mut(flight).expect("just created").attached_to = Some(essence);
    }
    essence
}

/// The player `by` names, who has priority, casts `spell`, a permanent card
/// in their hand, for `cost`; each player passes and it resolves (CR 608.3),
/// the game come to its next decision. Whoever's turn it is, it is `by`'s.
fn is_cast_to_enter(state: &mut GameState, registry: &CardRegistry, by: u8, spell: ObjectId, cost: &'static [ManaSymbol]) {
    assert!(state.active_player == PlayerId(by) && state.priority_player == Some(PlayerId(by)));
    mana_for_symbols(state, PlayerId(by), cost);
    casts(state, registry, spell, Vec::new());
    play(state, registry, &Action::PassPriority);
    play(state, registry, &Action::PassPriority);
    to_the_next_decision(state, registry);
}

/// `id`, a card in a hand, a graveyard or on the stack, is on the
/// battlefield under the player `under` names, having entered as a copy of
/// Essence of the Wild: it is there as that card prints itself, untapped,
/// undamaged, with no counter and nothing attached to it, come under that
/// player's control this turn. `expected` is changed to that.
fn is_there_as_essence(expected: &mut Everything, id: ObjectId, under: u8) {
    let printed = oracle::printed(ESSENCE);
    is_there(expected, id, printed, under);
    let seen = expected.of(id);
    (seen.power, seen.toughness) = (printed.power, printed.toughness);
}

/// The permanent `id` has the copiable values of Essence of the Wild (CR
/// 707.2) and nothing beside: its name, its mana cost, its colour, green
/// (202.2), its type line, 6/6, and no keyword and no counter.
fn is_an_essence(state: &GameState, registry: &CardRegistry, id: ObjectId) {
    has_what_is_printed(state, registry, id, oracle::printed(ESSENCE));
    is_named(state, registry, id, ESSENCE, Color::Green);
    match state.face_cost(id, registry) {
        Some(cost) => {
            assert!(cost.symbols == oracle::cost(ESSENCE));
        }
        None => panic!("a copy has the mana cost of what it copies"),
    }
}

/// What enters in a row of [`essence_has_a_creature_enter`].
#[derive(Clone, Copy, PartialEq)]
enum Entrant {
    A(Plain),
    /// A second Essence of the Wild.
    AnEssence,
}

/// Essence of the Wild, "Creatures you control enter as a copy of this
/// creature.", `owner`'s card, on the battlefield under the player `whose`
/// names, worn or not ([`an_essence`]), and beside it a plain creature of
/// each player's.
///
/// The Essence's controller casts a creature card and it resolves: it never
/// is what it is printed as on the battlefield, but enters as a copy of the
/// Essence (CR 614.1d, 614.12), an Avatar, green, 6/6, of that name, with
/// nothing the card itself prints: not its keywords, colours, types or an
/// artifact's being one. The ruling of 2011-09-22: "Creatures you control
/// don't copy whether Essence of the Wild is tapped or untapped, whether it
/// has any counters on it or any Auras and Equipment attached to it, or any
/// non-copy effects that have changed its power, toughness, types, color,
/// or so on." A second Essence of the Wild enters so as well. The creatures
/// that were there already are what they were, and nothing else of the game
/// has changed.
fn essence_has_a_creature_enter((what, worn, (owner, whose)): (Entrant, bool, (u8, u8))) {
    let (mut registry, mut state, card) = board(Box::new(EssenceOfTheWild));
    let essence = an_essence(&mut state, &mut registry, card, (owner, whose), worn);
    let there = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let beside = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    let (spell, cost) = match what {
        Entrant::A(plain) => (a_card_of(&mut state, &mut registry, plain, whose, Zone::Hand), what_it_prints(plain).cost),
        Entrant::AnEssence => (state.create_card(card, PlayerId(whose), Zone::Hand, &registry), oracle::cost(ESSENCE)),
    };
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);
    assert!(expected.of(essence).power_now == Some(if worn { 9 } else { 6 }));

    is_cast_to_enter(&mut state, &registry, whose, spell, cost);
    is_there_as_essence(&mut expected, spell, whose);
    nothing_has_triggered(&state, &registry, &expected);
    is_an_essence(&state, &registry, spell);
    for id in [there, beside] {
        has_what_is_printed(&state, &registry, id, what_it_prints(A_CREATURE));
    }
    std::mem::forget((registry, state));
}

/// Essence of the Wild, `owner`'s card, under the player `whose` names, and
/// a permanent that is none of the "creatures you control" its text is of:
/// a creature card the other player casts, though they own the Essence, or
/// a noncreature artifact card (`a_device`) of its own controller's. It
/// enters as it is printed, and nothing else of the game has changed.
fn essence_leaves_alone((a_device, (owner, whose)): (bool, (u8, u8))) {
    let (mut registry, mut state, card) = board(Box::new(EssenceOfTheWild));
    an_essence(&mut state, &mut registry, card, (owner, whose), false);
    let (plain, by) = if a_device { (A_DEVICE, whose) } else { (A_CREATURE, 1 - whose) };
    let spell = a_card_of(&mut state, &mut registry, plain, by, Zone::Hand);
    in_the_main_phase_of(&mut state, by);
    let mut expected = everything(&state, &registry);
    let printed = what_it_prints(plain);

    is_cast_to_enter(&mut state, &registry, by, spell, printed.cost);
    is_there(&mut expected, spell, printed, by);
    nothing_has_triggered(&state, &registry, &expected);
    is_there_as_printed(&state, &registry, spell, printed, PlayerId(by));
    let name = state.name_of(spell, &registry);
    assert!(name == plain.name);
    std::mem::forget((name, registry, state));
}

/// Two creature tokens made at once with Moan of the Unhallowed, "Create
/// two 2/2 black Zombie creature tokens.", cast by the player `by` names,
/// with Essence of the Wild under the player `whose` names.
///
/// By its controller, each enters as a copy of it (CR 111.1, 614.12): two
/// tokens that are Essence of the Wild and no Zombies. By the other player,
/// they are the 2/2 Zombies the card says.
fn essence_and_two_tokens((by, whose): (u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(EssenceOfTheWild));
    an_essence(&mut state, &mut registry, card, (whose, whose), false);
    let moan = an_answer(&mut state, &mut registry, Box::new(MoanOfTheUnhallowed), by);
    in_the_main_phase_of(&mut state, by);
    let mut expected = everything(&state, &registry);

    is_cast_by(&mut state, &registry, &mut expected, by, (moan, "Moan of the Unhallowed"), Vec::new());
    for n in 1..=2 {
        let token = ObjectId(moan.0 + n);
        expected.is_a_new_token(token, by, if by == whose { (6, 6) } else { (2, 2) });
        if by == whose {
            is_an_essence(&state, &registry, token);
        } else {
            is_named(&state, &registry, token, "Zombie Token", Color::Black);
        }
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// Geist of Saint Traft and Essence of the Wild under the player `whose`
/// names, who attacks with the Geist: "create a 4/4 white Angel creature
/// token with flying that's tapped and attacking. Exile that token at end
/// of combat."
///
/// The token enters as a copy of the Essence, and what the Geist's ability
/// says of how it enters is done to it all the same (the ruling of
/// 2011-09-22: "External abilities may still affect how a creature
/// enters."): a tapped and attacking Essence of the Wild. Nothing blocks,
/// and the Geist's 2 and its 6 are dealt to the defending player; and at
/// end of combat that token is exiled, and is no more (CR 111.7).
fn essence_has_an_attacking_token_enter(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(EssenceOfTheWild));
    an_essence(&mut state, &mut registry, card, (whose, whose), false);
    let geist = registry.the_card(Box::new(GeistOfSaintTraft));
    let geist = on_the_battlefield(&mut state, &registry, geist, whose);
    let token = ObjectId(geist.0 + 1);
    at_the_beginning_of_combat_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    is_declared_an_attacker(&mut state, &registry, &mut expected, geist);
    its_trigger_waits(&state, &registry, geist, &mut expected);
    the_top_resolves_of_one(&mut state, &registry, &mut expected);
    expected.is_a_new_token(token, whose, (6, 6));
    expected.of(token).tapped = true;
    nothing_has_triggered(&state, &registry, &expected);
    is_an_essence(&state, &registry, token);
    assert!(is_attacking(&state, token));

    are_declared_blockers(&mut state, &registry, &mut expected, &[]);
    combat_damage_is_dealt(&mut state, &registry, &mut expected);
    expected.players[usize::from(1 - whose)].life -= 8;
    nothing_has_triggered(&state, &registry, &expected);
    the_step_ends(&mut state, &registry, Step::EndCombat);
    to_the_next_decision(&mut state, &registry);
    expected.step = Step::EndCombat;
    its_trigger_waits(&state, &registry, geist, &mut expected);
    the_top_resolves_of_one(&mut state, &registry, &mut expected);
    expected.objects[usize::try_from(token.0).expect("a small id")] = None;
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// [`the_top_resolves`] of the one trigger there is on the stack.
fn the_top_resolves_of_one(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything) {
    expected.stack = 1;
    the_top_resolves(state, registry, expected);
}

/// The player `whose` names, who controls Essence of the Wild, returns a
/// creature card from their graveyard to the battlefield with Unburial
/// Rites, "Return target creature card from your graveyard to the
/// battlefield.": it enters as a copy of the Essence as one that is cast
/// does.
fn essence_has_a_card_return(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(EssenceOfTheWild));
    an_essence(&mut state, &mut registry, card, (whose, whose), false);
    let buried = in_the_graveyard(&mut state, &mut registry, A_WINGED_CREATURE_CARD, whose);
    let rites = an_answer(&mut state, &mut registry, Box::new(UnburialRites), whose);
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    is_cast_by(&mut state, &registry, &mut expected, whose, (rites, "Unburial Rites"), vec![Target::Object(buried)]);
    expected.leaves_the_graveyard(buried, whose);
    is_there_as_essence(&mut expected, buried, whose);
    nothing_has_triggered(&state, &registry, &expected);
    is_an_essence(&state, &registry, buried);
    std::mem::forget((registry, state));
}

/// Where Essence of the Wild is as Grimoire of the Dead raises every
/// creature card in a row of [`essence_and_the_grimoire`].
#[derive(Clone, Copy, PartialEq)]
enum Where {
    /// On the battlefield under the Grimoire's controller.
    There,
    /// On the battlefield under the other player.
    WithTheOtherPlayer,
    /// In a graveyard, one of the cards raised.
    AmongTheRaised,
}

/// Grimoire of the Dead raises for the player `whose` names a plain
/// creature card from each graveyard and an Essence of the Wild card from
/// the other player's, all at once.
///
/// With another Essence under their control already, each enters as a copy
/// of it, whoever owns it, and is a black Zombie in addition to what it is
/// (the ruling of 2011-09-22: "External abilities may still affect how a
/// creature enters."): green and black, an Avatar and a Zombie. With that
/// one under the other player's control, the creatures are not "creatures
/// you control" to it, and each enters as printed.
///
/// With the raised Essence the only one, no other is a copy of it, though
/// it enters with them: its effect is not there before the event it would
/// modify (CR 614.4), and it does not apply to itself or to what enters
/// beside it.
fn essence_and_the_grimoire((place, whose): (Where, u8)) {
    let (mut registry, mut state, card) = board(Box::new(EssenceOfTheWild));
    let other = 1 - whose;
    let grimoire = registry.the_card(Box::new(GrimoireOfTheDead));
    let grimoire = a_grimoire(&mut state, &registry, grimoire, 3, (whose, whose));
    if place != Where::AmongTheRaised {
        let whose = if place == Where::There { whose } else { other };
        an_essence(&mut state, &mut registry, card, (whose, whose), false);
    }
    let mine = in_the_graveyard(&mut state, &mut registry, A_CREATURE, whose);
    let raised = state.create_card(card, PlayerId(other), Zone::Graveyard, &registry);
    state.players[usize::from(other)].graveyard_order.push(raised);
    let theirs = in_the_graveyard(&mut state, &mut registry, A_WINGED_CREATURE_CARD, other);
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    the_dead_are_called(&mut state, &registry, &mut expected, grimoire);
    the_top_resolves(&mut state, &registry, &mut expected);
    let its = (ESSENCE, oracle::printed(ESSENCE));
    for (id, owner, (name, printed), colours) in [
        (mine, whose, (A_CREATURE.name, what_it_prints(A_CREATURE)), JUST_BLACK),
        (raised, other, its, GREEN_AND_BLACK),
        (theirs, other, (A_WINGED_CREATURE_CARD.name, what_it_prints(A_WINGED_CREATURE_CARD)), AND_BLACK),
    ] {
        expected.leaves_the_graveyard(id, owner);
        if place == Where::There {
            is_there_as_essence(&mut expected, id, whose);
            is_printed_and(&state, &registry, id, its, "Zombie", GREEN_AND_BLACK);
        } else {
            is_there(&mut expected, id, printed, whose);
            is_printed_and(&state, &registry, id, (name, printed), "Zombie", colours);
        }
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

const GREEN_AND_BLACK: &[Color] = &[Color::Green, Color::Black];

/// A creature card with something to say of how it enters, or of what
/// happens when it does.
#[derive(Clone, Copy, PartialEq)]
enum Own {
    /// "This creature enters tapped."
    DiregrafGhoul,
    /// "This creature enters with two +1/+1 counters on it if a creature
    /// died this turn.", and one has.
    FesterhideBoar,
    /// "This creature enters with a +1/+1 counter on it for each other
    /// Zombie you control and each Zombie card in your graveyard.", and
    /// there is one of each.
    UnbreathingHorde,
    /// "When this creature enters, you may exile another target creature."
    FiendHunter,
    /// "When this creature enters, untap all creatures you control."
    VillageBellRinger,
    /// "You may have this creature enter as a copy of any creature on the
    /// battlefield, except it has "{U}{B}, {T}: Destroy target creature
    /// with the same name as this creature.""
    EvilTwin,
}

/// The player `whose` names, who controls Essence of the Wild and a tapped
/// Zombie, has a Zombie card in their graveyard, and in whose turn a
/// creature has died, casts a creature card that says something of how it
/// enters.
///
/// The rulings of 2011-09-22: "Other "enters" replacement abilities printed
/// on the creature entering won't be applied because the creature will
/// already be Essence of the Wild at that point (and therefore it won't
/// have those abilities). For example, a creature that normally enters
/// tapped will enter as an untapped Essence of the Wild, and a creature
/// that would normally enter with counters on it will enter as an Essence
/// of the Wild with no counters."; "Because creatures you control enter as
/// copies of Essence of the Wild, any "enters" triggered abilities printed
/// on such creatures won't trigger."; and of one that would enter as a copy
/// of something itself, "No matter what order these effects are applied,
/// the creature will be a copy of Essence of the Wild when it enters.", so
/// that nothing is asked, and it has no ability to destroy a creature.
fn essence_has_a_creature_enter_that_says_how((what, whose): (Own, u8)) {
    let (mut registry, mut state, card) = board(Box::new(EssenceOfTheWild));
    an_essence(&mut state, &mut registry, card, (whose, whose), false);
    let zombie = a_creature_of(&mut state, &mut registry, A_ZOMBIE, whose);
    state.get_object_mut(zombie).expect("just created").tapped = true;
    a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    in_the_graveyard(&mut state, &mut registry, A_ZOMBIE, whose);
    state.creature_died_this_turn = true;
    let (behaviour, name): (Box<dyn CardBehavior>, _) = match what {
        Own::DiregrafGhoul => (Box::new(DiregrafGhoul), "Diregraf Ghoul"),
        Own::FesterhideBoar => (Box::new(FesterhideBoar), "Festerhide Boar"),
        Own::UnbreathingHorde => (Box::new(UnbreathingHorde), "Unbreathing Horde"),
        Own::FiendHunter => (Box::new(FiendHunter), HUNTER),
        Own::VillageBellRinger => (Box::new(VillageBellRinger), "Village Bell-Ringer"),
        Own::EvilTwin => (Box::new(EvilTwin), "Evil Twin"),
    };
    let spell = registry.the_card(behaviour);
    let spell = state.create_card(spell, PlayerId(whose), Zone::Hand, &registry);
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    is_cast_to_enter(&mut state, &registry, whose, spell, oracle::cost(name));
    is_there_as_essence(&mut expected, spell, whose);
    nothing_has_triggered(&state, &registry, &expected);
    is_an_essence(&state, &registry, spell);
    assert!(state.get_object(spell).expect("still an object").copied_ability.is_none());
    std::mem::forget((registry, state));
}

/// A plain Human creature card is cast by the player `whose` names, who
/// controls Champion of the Parish, "Whenever another Human you control
/// enters, put a +1/+1 counter on this creature.", and has Dearly Departed
/// in their graveyard, "As long as this creature is in your graveyard, each
/// Human creature you control enters with an additional +1/+1 counter on
/// it.".
///
/// With Essence of the Wild under their control (`yours`) no Human enters:
/// it is an Avatar as it would exist on the battlefield (CR 614.12), and
/// has no counter, and the Champion's ability does not trigger. With it
/// under the other player's, the Human enters with the counter, and the
/// Champion's ability triggers and resolves.
fn essence_and_a_human((yours, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(EssenceOfTheWild));
    let essences = if yours { whose } else { 1 - whose };
    an_essence(&mut state, &mut registry, card, (essences, essences), false);
    let champion = registry.the_card(Box::new(ChampionOfTheParish));
    let champion = on_the_battlefield(&mut state, &registry, champion, whose);
    let departed = registry.the_card(Box::new(DearlyDeparted));
    let departed = state.create_card(departed, PlayerId(whose), Zone::Graveyard, &registry);
    state.players[usize::from(whose)].graveyard_order.push(departed);
    let spell = a_card_of(&mut state, &mut registry, A_HUMAN, whose, Zone::Hand);
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);
    let printed = what_it_prints(A_HUMAN);

    is_cast_to_enter(&mut state, &registry, whose, spell, printed.cost);
    if yours {
        is_there_as_essence(&mut expected, spell, whose);
        is_an_essence(&state, &registry, spell);
    } else {
        is_there(&mut expected, spell, printed, whose);
        has_counters_more(&state, &mut expected, spell, 1);
        has_the_type_line_printed(&state, &registry, spell, printed);
        its_trigger_waits(&state, &registry, champion, &mut expected);
        the_top_resolves_of_one(&mut state, &registry, &mut expected);
        has_counters_more(&state, &mut expected, champion, 1);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// The other player destroys Essence of the Wild with Doom Blade while a
/// creature spell of its controller's, the player `whose` names, is on the
/// stack: there is no Essence as the creature would enter (CR 614.4), and
/// it enters as printed. It is Village Bell-Ringer, and "When this creature
/// enters, untap all creatures you control." triggers and untaps the
/// tapped creature beside it.
fn essence_is_gone_first(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(EssenceOfTheWild));
    let you = PlayerId(whose);
    let essence = an_essence(&mut state, &mut registry, card, (whose, whose), false);
    let tapped = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    state.get_object_mut(tapped).expect("just created").tapped = true;
    let ringer = an_answer(&mut state, &mut registry, Box::new(VillageBellRinger), whose);
    let blade = an_answer(&mut state, &mut registry, Box::new(DoomBlade), 1 - whose);
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);
    let printed = oracle::printed("Village Bell-Ringer");

    mana_for_symbols(&mut state, you, printed.cost);
    casts(&mut state, &registry, ringer, Vec::new());
    is_doom_bladed(&mut state, &registry, &mut expected, (blade, 1 - whose), essence);
    assert!(state.stack.len() == 1);
    play(&mut state, &registry, &Action::PassPriority);
    play(&mut state, &registry, &Action::PassPriority);
    to_the_next_decision(&mut state, &registry);
    is_there(&mut expected, ringer, printed, whose);
    is_there_as_printed(&state, &registry, ringer, printed, you);
    its_trigger_waits(&state, &registry, ringer, &mut expected);
    the_top_resolves_of_one(&mut state, &registry, &mut expected);
    expected.of(tapped).tapped = false;
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// A creature the player `whose` names casts enters as a copy of their
/// Essence of the Wild, and the other player destroys the Essence with Doom
/// Blade. What entered is what it entered as, and has no end: it is Essence
/// of the Wild still, with the ability too (CR 707.2a), and the next
/// creature cast enters as a copy of it. Destroyed in its turn, the first
/// is in its owner's graveyard a new object, the card it is printed as
/// (400.7), and the second is as it was.
fn essence_is_followed_by_its_copies(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(EssenceOfTheWild));
    let other = 1 - whose;
    let essence = an_essence(&mut state, &mut registry, card, (whose, whose), false);
    let first = a_card_of(&mut state, &mut registry, A_CREATURE, whose, Zone::Hand);
    let second = a_card_of(&mut state, &mut registry, A_WINGED_CREATURE_CARD, whose, Zone::Hand);
    let blade = registry.the_card(Box::new(DoomBlade));
    let one = state.create_card(blade, PlayerId(other), Zone::Hand, &registry);
    let two = state.create_card(blade, PlayerId(other), Zone::Hand, &registry);
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    is_cast_to_enter(&mut state, &registry, whose, first, what_it_prints(A_CREATURE).cost);
    is_there_as_essence(&mut expected, first, whose);
    nothing_has_triggered(&state, &registry, &expected);
    is_doom_bladed(&mut state, &registry, &mut expected, (one, other), essence);
    nothing_has_triggered(&state, &registry, &expected);
    is_an_essence(&state, &registry, first);

    is_cast_to_enter(&mut state, &registry, whose, second, what_it_prints(A_WINGED_CREATURE_CARD).cost);
    is_there_as_essence(&mut expected, second, whose);
    nothing_has_triggered(&state, &registry, &expected);
    is_an_essence(&state, &registry, second);

    is_doom_bladed(&mut state, &registry, &mut expected, (two, other), first);
    let printed = what_it_prints(A_CREATURE);
    let seen = expected.of(first);
    (seen.power, seen.toughness) = (printed.power, printed.toughness);
    nothing_has_triggered(&state, &registry, &expected);
    is_an_essence(&state, &registry, second);
    let (name, colours, subtypes) = (state.name_of(first, &registry), state.colors_of(first, &registry), state.subtypes_of(first, &registry));
    assert!(name == A_CREATURE.name && colours.is_empty() && subtypes.is_empty());
    std::mem::forget((name, colours, subtypes, registry, state));
}

/// Which Essences of the Wild the player `whose` names controls in a row of
/// [`essence_as_the_evil_twin_has_it`].
#[derive(Clone, Copy, PartialEq)]
enum Essences {
    /// Only their Evil Twin, a copy of the other player's.
    TheTwin,
    /// The other player's too, taken with Traitorous Blood; the Twin's
    /// copy effect is applied last.
    TheTwinLast,
    /// The same; the other's is applied last.
    TheTwinFirst,
}

/// Evil Twin, cast by the player `whose` names, enters as a copy of the
/// other player's Essence of the Wild, "except it has "{U}{B}, {T}: Destroy
/// target creature with the same name as this creature."". They then cast a
/// creature card.
///
/// It enters as a copy of the Twin, and has that ability as well: a copy
/// effect's own changes are copied (CR 707.9a, and the ruling of 2011-09-22
/// on one that "copies Essence of the Wild and modifies its own copy
/// effect, that modification is also copied by creatures entering under
/// your control").
///
/// Having taken the other player's Essence for the turn first, they control
/// two that are not alike, and "creatures you control will enter as a copy
/// of the one whose copy effect you apply last" (the ruling of the same
/// day): the engine asks them which of the two, takes no answer that is
/// neither, and the creature is that one, with the Twin's ability or
/// without it.
fn essence_as_the_evil_twin_has_it((how, whose): (Essences, u8)) {
    let (mut registry, mut state, card) = board(Box::new(EssenceOfTheWild));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let essence = an_essence(&mut state, &mut registry, card, (other, other), false);
    let twin_card = registry.the_card(Box::new(EvilTwin));
    let twin = state.create_card(twin_card, you, Zone::Hand, &registry);
    let blood = an_answer(&mut state, &mut registry, Box::new(TraitorousBlood), whose);
    let spell = a_card_of(&mut state, &mut registry, A_CREATURE, whose, Zone::Hand);
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    is_cast_to_enter(&mut state, &registry, whose, twin, oracle::cost("Evil Twin"));
    is_asked_what_it_copies(&state, twin, you, true, &[essence]);
    let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(Target::Object(essence))) };
    play(&mut state, &registry, &answer);
    to_the_next_decision(&mut state, &registry);
    is_there_as_essence(&mut expected, twin, whose);
    nothing_has_triggered(&state, &registry, &expected);
    if how != Essences::TheTwin {
        is_cast_by(&mut state, &registry, &mut expected, whose, (blood, "Traitorous Blood"), vec![Target::Object(essence)]);
        is_under(&mut expected, essence, whose);
        expected.effects_until_end_of_turn = state.until_end_of_turn.len();
        nothing_has_triggered(&state, &registry, &expected);
    }

    is_cast_to_enter(&mut state, &registry, whose, spell, what_it_prints(A_CREATURE).cost);
    if how != Essences::TheTwin {
        is_asked_what_it_copies(&state, spell, you, false, &[essence, twin]);
        is_no_answer(&mut state, &registry, ResolvedChoice::ChosenTarget(None));
        is_no_answer(&mut state, &registry, ResolvedChoice::ChosenTarget(Some(Target::Object(spell))));
        let last = if how == Essences::TheTwinLast { twin } else { essence };
        let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(Target::Object(last))) };
        play(&mut state, &registry, &answer);
        std::mem::forget(answer);
        to_the_next_decision(&mut state, &registry);
    }
    is_there_as_essence(&mut expected, spell, whose);
    nothing_has_triggered(&state, &registry, &expected);
    is_an_essence(&state, &registry, spell);

    // With the mana of its cost, once it is no longer new to them, the
    // ability is offered at each creature of that name, or there is none.
    state.get_object_mut(spell).expect("still an object").summoning_sick = false;
    mana_for_symbols(&mut state, you, &[ManaSymbol::Colored(Color::Blue), ManaSymbol::Colored(Color::Black)]);
    assert!(abilities_offered(&state, &registry, spell) == if how == Essences::TheTwinFirst { 0 } else { 3 });
    std::mem::forget((answer, registry, state));
}

/// The engine asks `you` which permanent `entering` enters as a copy of:
/// one of `of`, all of them creatures on the battlefield, or, if it is
/// `optional`, none. It is not on the battlefield yet (CR 614.12a).
fn is_asked_what_it_copies(state: &GameState, entering: ObjectId, you: PlayerId, optional: bool, of: &[ObjectId]) {
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseTarget { options, optional: may, effect, .. } }) => {
            assert!(*player == you && *source == entering && *may == optional);
            assert!(matches!(effect, PendingEffect::EnterAsCopy { object } if *object == entering));
            assert!(options.len() == of.len());
            for id in of {
                assert!(options.contains(&Target::Object(*id)));
            }
        }
        _ => panic!("the engine asks what it enters as a copy of"),
    }
    assert!(state.get_object(entering).expect("still an object").zone != Zone::Battlefield);
}

const WORN: bool = true;

through_the_stack! {
    essence_of_the_wild_has_a_creature_enter_as_a_copy_of_it: essence_has_a_creature_enter((Entrant::A(A_CREATURE), false, (0, 0)));
    essence_of_the_wild_of_the_second_player_has_a_creature_enter_as_a_copy_of_it: essence_has_a_creature_enter((Entrant::A(A_WINGED_CREATURE_CARD), false, (1, 1)));
    essence_of_the_wild_tapped_damaged_and_enchanted_has_a_creature_enter_as_it_is_printed: essence_has_a_creature_enter((Entrant::A(A_WINGED_CREATURE_CARD), WORN, (0, 0)));
    essence_of_the_wild_of_the_second_player_tapped_damaged_and_enchanted_has_a_creature_enter_as_it_is_printed: essence_has_a_creature_enter((Entrant::A(A_CREATURE), WORN, (1, 1)));
    essence_of_the_wild_has_an_artifact_creature_enter_as_a_copy_of_it: essence_has_a_creature_enter((Entrant::A(AN_AUTOMATON), false, (0, 0)));
    essence_of_the_wild_has_a_creature_with_hexproof_enter_without_it: essence_has_a_creature_enter((Entrant::A(A_HERMIT), false, (0, 0)));
    essence_of_the_wild_that_the_other_player_owns_has_its_controllers_creature_enter_as_a_copy_of_it: essence_has_a_creature_enter((Entrant::A(A_CREATURE), false, (1, 0)));
    essence_of_the_wild_has_a_second_essence_enter_as_it_is_printed: essence_has_a_creature_enter((Entrant::AnEssence, WORN, (0, 0)));
    essence_of_the_wild_leaves_the_other_players_creature_as_printed: essence_leaves_alone((false, (0, 0)));
    essence_of_the_wild_of_the_second_player_leaves_the_first_players_creature_as_printed: essence_leaves_alone((false, (1, 1)));
    essence_of_the_wild_leaves_its_owners_creature_as_printed_under_the_other_players_control: essence_leaves_alone((false, (1, 0)));
    essence_of_the_wild_leaves_a_noncreature_artifact_as_printed: essence_leaves_alone((true, (0, 0)));
    essence_of_the_wild_has_two_tokens_enter_at_once_as_copies_of_it: essence_and_two_tokens((0, 0));
    essence_of_the_wild_of_the_second_player_has_two_tokens_enter_at_once_as_copies_of_it: essence_and_two_tokens((1, 1));
    essence_of_the_wild_leaves_the_other_players_tokens_as_they_are_made: essence_and_two_tokens((1, 0));
    essence_of_the_wild_has_the_angel_of_geist_of_saint_traft_enter_tapped_and_attacking: essence_has_an_attacking_token_enter(0);
    essence_of_the_wild_has_a_card_from_a_graveyard_enter_as_a_copy_of_it: essence_has_a_card_return(0);
    essence_of_the_wild_of_the_second_player_has_a_card_from_a_graveyard_enter_as_a_copy_of_it: essence_has_a_card_return(1);
    essence_of_the_wild_has_all_that_grimoire_of_the_dead_raises_enter_as_copies_of_it: essence_and_the_grimoire((Where::There, 0));
    essence_of_the_wild_of_the_other_player_leaves_all_that_grimoire_of_the_dead_raises: essence_and_the_grimoire((Where::WithTheOtherPlayer, 0));
    essence_of_the_wild_leaves_alone_what_enters_together_with_it: essence_and_the_grimoire((Where::AmongTheRaised, 0));
    essence_of_the_wild_of_the_second_player_leaves_alone_what_enters_together_with_it: essence_and_the_grimoire((Where::AmongTheRaised, 1));
    essence_of_the_wild_has_diregraf_ghoul_enter_untapped: essence_has_a_creature_enter_that_says_how((Own::DiregrafGhoul, 0));
    essence_of_the_wild_has_festerhide_boar_enter_with_no_counter: essence_has_a_creature_enter_that_says_how((Own::FesterhideBoar, 0));
    essence_of_the_wild_has_unbreathing_horde_enter_with_no_counter: essence_has_a_creature_enter_that_says_how((Own::UnbreathingHorde, 1));
    essence_of_the_wild_has_fiend_hunter_enter_and_exile_nothing: essence_has_a_creature_enter_that_says_how((Own::FiendHunter, 0));
    essence_of_the_wild_has_village_bell_ringer_enter_and_untap_nothing: essence_has_a_creature_enter_that_says_how((Own::VillageBellRinger, 1));
    essence_of_the_wild_has_evil_twin_enter_as_a_copy_of_it_unasked: essence_has_a_creature_enter_that_says_how((Own::EvilTwin, 0));
    essence_of_the_wild_has_a_human_enter_that_is_no_human: essence_and_a_human((true, 0));
    essence_of_the_wild_of_the_other_player_leaves_a_human_one: essence_and_a_human((false, 0));
    essence_of_the_wild_destroyed_in_response_leaves_the_creature_as_printed: essence_is_gone_first(0);
    essence_of_the_wild_of_the_second_player_destroyed_in_response_leaves_the_creature_as_printed: essence_is_gone_first(1);
    essence_of_the_wild_gone_leaves_its_copies_with_its_ability: essence_is_followed_by_its_copies(0);
    essence_of_the_wild_of_the_second_player_gone_leaves_its_copies_with_its_ability: essence_is_followed_by_its_copies(1);
    essence_of_the_wild_as_evil_twin_has_it_is_copied_with_the_twins_ability: essence_as_the_evil_twin_has_it((Essences::TheTwin, 0));
    essence_of_the_wild_and_evil_twins_are_asked_between_and_evil_twins_is_last: essence_as_the_evil_twin_has_it((Essences::TheTwinLast, 0));
    essence_of_the_wild_and_evil_twins_are_asked_between_and_evil_twins_is_first: essence_as_the_evil_twin_has_it((Essences::TheTwinFirst, 0));
    essence_of_the_wild_and_evil_twins_of_the_second_player_are_asked_between: essence_as_the_evil_twin_has_it((Essences::TheTwinLast, 1));
}
