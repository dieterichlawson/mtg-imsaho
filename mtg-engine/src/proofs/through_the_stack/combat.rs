//! What a card's text has happen in combat, by hand: "Whenever this
//! creature deals combat damage to a player, ..." and its kin. Every
//! row begins in the beginning of combat step of the attacking
//! player's turn and plays the combat through the engine's own loop:
//! each player passes, the engine asks for the attackers and then for
//! the blockers, and deals the damage as the combat damage step
//! begins. No row declares an attacker, marks combat damage or puts a
//! trigger on the stack itself. `scripts/kani/claims.tsv` has each row
//! against the lines it is of.

use super::dies::are_new_tokens;
use super::enters::{its_trigger_is_aimed, its_trigger_is_on_the_stack, its_trigger_resolves, A_CREATURE, A_HUMAN, A_STOUT_CREATURE, A_VAMPIRE, A_WEREWOLF, A_ZOMBIE};
use super::rules::{attacks_with, blocks_with, is_assigned, is_attacking, is_blocking, the_damage_is_divided, the_step_ends, Asked};
use super::steps::{a_curse_on, before_the_turn_of, is_asked_whether, its_trigger_resolves_as_far_as_it_asks, its_trigger_waits, nothing_has_triggered, on_the_battlefield, the_upkeep_begins};
use super::*;
use crate::actions::{CombatPrompt, ResolvedChoice};
use crate::cards::isd::{blazing_torch::BlazingTorch, bonds_of_faith::BondsOfFaith, curse_of_the_nightly_hunt::CurseOfTheNightlyHunt};
use crate::cards::isd::{furor_of_the_bitten::FurorOfTheBitten, galvanic_juggernaut::GalvanicJuggernaut, hanweir_watchkeep::HanweirWatchkeep};
use crate::cards::isd::{invisible_stalker::InvisibleStalker, kruin_outlaw::KruinOutlaw, orchard_spirit::OrchardSpirit, vampire_interloper::VampireInterloper};
use crate::cards::pacifism::Pacifism;
use crate::cards::isd::{ashmouth_hound::AshmouthHound, geist_of_saint_traft::GeistOfSaintTraft, grimgrin_corpse_born::GrimgrinCorpseBorn};
use crate::cards::isd::{hamlet_captain::HamletCaptain, kessig_cagebreakers::KessigCagebreakers, trepanation_blade::TrepanationBlade};
use crate::cards::isd::{balefire_dragon::BalefireDragon, bloodcrazed_neonate::BloodcrazedNeonate, creepy_doll::CreepyDoll, wooden_stake::WoodenStake};
use crate::cards::isd::{curiosity::Curiosity, curse_of_stalked_prey::CurseOfStalkedPrey, falkenrath_marauders::FalkenrathMarauders};
use crate::cards::isd::{rakish_heir::RakishHeir, stromkirk_noble::StromkirkNoble, stromkirk_patrol::StromkirkPatrol, sturmgeist::Sturmgeist};
use crate::cards::isd::{butchers_cleaver::ButchersCleaver, elite_inquisitor::EliteInquisitor, ghostly_possession::GhostlyPossession};
use crate::cards::isd::{grave_bramble::GraveBramble, inquisitors_flail::InquisitorsFlail, instigator_gang::InstigatorGang};
use crate::cards::isd::{spectral_flight::SpectralFlight, unbreathing_horde::UnbreathingHorde, undead_alchemist::UndeadAlchemist};
use crate::cards::forest::Forest;
use crate::cards::isd::{manor_gargoyle::ManorGargoyle, moonmist::Moonmist, thraben_sentry::ThrabenSentry};
use crate::cards::isd::{victim_of_night::VictimOfNight, villagers_of_estwald::VillagersOfEstwald};
use crate::state::{AwaitingAction, ResolutionChoiceKind, StackEntry};

/// A 0/6 creature card with reach that prints nothing else: it blocks
/// a creature with flying (CR 702.17b) and deals no damage.
const A_BULWARK: Plain = Plain { name: "Plain Bulwark", power: Some(0), toughness: Some(6), keywords: &[Keyword::Reach], ..A_CREATURE };
/// A 7/7 creature card that prints nothing else.
pub(super) const A_GIANT: Plain = Plain { name: "Plain Giant", power: Some(7), toughness: Some(7), ..A_CREATURE };

/// The beginning of combat step of a turn of the player `whose` names,
/// priority theirs and the stack empty.
pub(super) fn at_the_beginning_of_combat_of(state: &mut GameState, whose: u8) {
    state.active_player = PlayerId(whose);
    state.step = Step::BeginCombat;
    state.priority_player = Some(PlayerId(whose));
}

/// A creature of the plain card `card` on the battlefield under the
/// player `whose` names, there since before this turn.
pub(super) fn a_creature_of(state: &mut GameState, registry: &mut CardRegistry, card: Plain, whose: u8) -> ObjectId {
    let id = a_card_of(state, registry, card, whose, Zone::Battlefield);
    state.get_object_mut(id).expect("just created").summoning_sick = false;
    id
}

/// How an attack goes for the one creature in it.
#[derive(Clone, Copy, PartialEq)]
enum Attack {
    /// Nothing blocks it: its combat damage is dealt to the defending
    /// player (CR 510.1b).
    Unblocked,
    /// A 0/6 with reach blocks it: its combat damage is dealt to that
    /// creature (510.1c).
    Blocked,
    /// It is sent at the defending player's planeswalker and nothing
    /// blocks it: its combat damage is dealt to the planeswalker
    /// (510.1b).
    AtAPlaneswalker,
}

/// What the one attacker of a row may meet: the defending player's 0/6
/// with reach, and their planeswalker with three loyalty counters.
#[derive(Clone, Copy)]
struct Defence {
    bulwark: ObjectId,
    planeswalker: ObjectId,
}

/// That 0/6 and that planeswalker, under the player `whose` names.
fn a_defence(state: &mut GameState, registry: &mut CardRegistry, whose: u8) -> Defence {
    Defence {
        bulwark: a_creature_of(state, registry, A_BULWARK, whose),
        planeswalker: a_permanent(state, registry, Permanent::Planeswalker, (whose, whose)),
    }
}

/// The engine has asked the active player for their attackers, and is
/// answered `attacker` at the planeswalker `walker` (CR 508.1b).
pub(super) fn attacks_the_planeswalker_with(state: &mut GameState, registry: &CardRegistry, attacker: ObjectId, walker: ObjectId) {
    assert!(state.step == Step::DeclareAttackers && matches!(state.awaiting_action, Some(AwaitingAction::DeclareAttackers)));
    assert!(state.priority_player == Some(state.active_player));
    let action = Action::DeclareAttackers { attackers: Vec::new(), planeswalker_attacks: vec![(attacker, walker)] };
    play(state, registry, &action);
    assert!(state.awaiting_action.is_none() && state.priority_player == Some(state.active_player) && state.stack.is_empty());
    std::mem::forget(action);
}

/// The active player's `attacker` attacks as `attack` says and combat
/// damage is dealt, nothing triggering on the way. Each player passes
/// in the beginning of combat step; the engine asks the active player
/// for their attackers (CR 508.1) and is answered `attacker`, at the
/// other player or at their planeswalker; each player passes; the
/// engine asks the defending player for their blockers (509.1) and is
/// answered the 0/6 or none; each player passes, and the combat damage
/// step begins with the damage dealt (510.2). The engine has come to
/// its next decision after that.
///
/// `expected` is changed to what that is for an attacker that deals
/// `power` and has no vigilance: the combat damage step; the attacker
/// tapped (508.1f); and its damage off the defending player's life
/// total (120.3a), marked on the blocker (120.3e), which with 6 of it
/// is destroyed (704.5g), or off the planeswalker's loyalty (120.3c),
/// which with none left is in its owner's graveyard (704.5i).
fn attacks(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, attack: Attack, (attacker, power): (ObjectId, i32), defence: Defence) {
    let defender = 1 - state.active_player.0;
    the_step_ends(state, registry, Step::DeclareAttackers);
    if attack == Attack::AtAPlaneswalker {
        attacks_the_planeswalker_with(state, registry, attacker, defence.planeswalker);
    } else {
        attacks_with(state, registry, &[attacker]);
    }
    the_step_ends(state, registry, Step::DeclareBlockers);
    let blocks = [(defence.bulwark, attacker)];
    blocks_with(state, registry, if attack == Attack::Blocked { &blocks[..] } else { &blocks[..0] });
    the_step_ends(state, registry, Step::CombatDamage);
    to_the_next_decision(state, registry);

    expected.step = Step::CombatDamage;
    expected.of(attacker).tapped = true;
    let damage = u32::try_from(power).expect("a power of 0 or more");
    match attack {
        Attack::Unblocked => expected.players[usize::from(defender)].life -= power,
        Attack::Blocked if damage >= 6 => {
            expected.is_buried(defence.bulwark, defender);
            expected.a_creature_died = true;
        }
        Attack::Blocked => expected.of(defence.bulwark).damage += damage,
        Attack::AtAPlaneswalker if damage >= 3 => expected.is_buried(defence.planeswalker, defender),
        Attack::AtAPlaneswalker => expected.of(defence.planeswalker).counters -= damage,
    }
}

/// `id` has `n` +1/+1 counters more than `expected` had it with, no
/// counter of another kind, and is that much larger (CR 122.1a,
/// 613.4c). `expected` is changed to that.
pub(super) fn has_counters_more(state: &GameState, expected: &mut Everything, id: ObjectId, n: u32) {
    let seen = expected.of(id);
    seen.counters += n;
    let more = i32::try_from(n).expect("a few");
    seen.power_now = seen.power_now.map(|p| p + more);
    seen.toughness_now = seen.toughness_now.map(|t| t + more);
    let counters = seen.counters;
    assert!(state.get_object(id).expect("still an object").counters.get(&crate::types::CounterType::PlusOnePlusOne).copied() == Some(counters));
}

/// A card that says "Whenever this creature deals combat damage to a
/// player, put" so many "+1/+1 counter(s) on it.", on the battlefield
/// under the player `whose` names in the beginning of combat step of
/// their turn; the other player controls a 0/6 creature with reach and
/// a planeswalker with three loyalty counters. It attacks as `attack`
/// says and combat damage is dealt.
///
/// Unblocked, it has dealt its power to the defending player; the
/// ability is on the stack with no target; each player passes and it
/// resolves: the creature has that many +1/+1 counters and is that
/// much larger. Blocked, its damage is marked on the blocker, and sent
/// at the planeswalker it has taken that much loyalty: neither is
/// combat damage to a player, and nothing triggers. Nothing else of
/// the game has changed.
fn grows_when_it_deals_combat_damage_to_a_player((card, name, counters, attack, whose): (Box<dyn CardBehavior>, &'static str, u32, Attack, u8)) {
    let (mut registry, mut state, card) = board(card);
    let creature = on_the_battlefield(&mut state, &registry, card, whose);
    let defence = a_defence(&mut state, &mut registry, 1 - whose);
    at_the_beginning_of_combat_of(&mut state, whose);
    let printed = oracle::printed(name);
    has_what_is_printed(&state, &registry, creature, printed);
    let mut expected = everything(&state, &registry);

    attacks(&mut state, &registry, &mut expected, attack, (creature, printed.power.expect("a creature")), defence);

    if attack == Attack::Unblocked {
        its_trigger_waits(&state, &registry, creature, &mut expected);
        its_trigger_resolves(&mut state, &registry, creature, None);
        has_counters_more(&state, &mut expected, creature, counters);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    stromkirk_noble_gets_a_counter_when_it_deals_combat_damage_to_the_other_player: grows_when_it_deals_combat_damage_to_a_player((Box::new(StromkirkNoble), "Stromkirk Noble", 1, Attack::Unblocked, 0));
    stromkirk_noble_of_the_second_player_gets_a_counter_when_it_deals_combat_damage_to_the_first: grows_when_it_deals_combat_damage_to_a_player((Box::new(StromkirkNoble), "Stromkirk Noble", 1, Attack::Unblocked, 1));
    stromkirk_noble_that_is_blocked_gets_no_counter: grows_when_it_deals_combat_damage_to_a_player((Box::new(StromkirkNoble), "Stromkirk Noble", 1, Attack::Blocked, 0));
    stromkirk_noble_sent_at_a_planeswalker_gets_no_counter: grows_when_it_deals_combat_damage_to_a_player((Box::new(StromkirkNoble), "Stromkirk Noble", 1, Attack::AtAPlaneswalker, 0));
    stromkirk_patrol_gets_a_counter_when_it_deals_combat_damage_to_the_other_player: grows_when_it_deals_combat_damage_to_a_player((Box::new(StromkirkPatrol), "Stromkirk Patrol", 1, Attack::Unblocked, 0));
    stromkirk_patrol_of_the_second_player_gets_a_counter_when_it_deals_combat_damage_to_the_first: grows_when_it_deals_combat_damage_to_a_player((Box::new(StromkirkPatrol), "Stromkirk Patrol", 1, Attack::Unblocked, 1));
    stromkirk_patrol_that_is_blocked_gets_no_counter: grows_when_it_deals_combat_damage_to_a_player((Box::new(StromkirkPatrol), "Stromkirk Patrol", 1, Attack::Blocked, 0));
    stromkirk_patrol_sent_at_a_planeswalker_gets_no_counter: grows_when_it_deals_combat_damage_to_a_player((Box::new(StromkirkPatrol), "Stromkirk Patrol", 1, Attack::AtAPlaneswalker, 0));
    bloodcrazed_neonate_gets_a_counter_when_it_deals_combat_damage_to_the_other_player: grows_when_it_deals_combat_damage_to_a_player((Box::new(BloodcrazedNeonate), "Bloodcrazed Neonate", 1, Attack::Unblocked, 0));
    bloodcrazed_neonate_of_the_second_player_gets_a_counter_when_it_deals_combat_damage_to_the_first: grows_when_it_deals_combat_damage_to_a_player((Box::new(BloodcrazedNeonate), "Bloodcrazed Neonate", 1, Attack::Unblocked, 1));
    bloodcrazed_neonate_that_is_blocked_gets_no_counter: grows_when_it_deals_combat_damage_to_a_player((Box::new(BloodcrazedNeonate), "Bloodcrazed Neonate", 1, Attack::Blocked, 0));
    bloodcrazed_neonate_sent_at_a_planeswalker_gets_no_counter: grows_when_it_deals_combat_damage_to_a_player((Box::new(BloodcrazedNeonate), "Bloodcrazed Neonate", 1, Attack::AtAPlaneswalker, 0));
    falkenrath_marauders_gets_two_counters_when_it_deals_combat_damage_to_the_other_player: grows_when_it_deals_combat_damage_to_a_player((Box::new(FalkenrathMarauders), "Falkenrath Marauders", 2, Attack::Unblocked, 0));
    falkenrath_marauders_of_the_second_player_gets_two_counters_when_it_deals_combat_damage_to_the_first: grows_when_it_deals_combat_damage_to_a_player((Box::new(FalkenrathMarauders), "Falkenrath Marauders", 2, Attack::Unblocked, 1));
    falkenrath_marauders_that_is_blocked_gets_no_counter: grows_when_it_deals_combat_damage_to_a_player((Box::new(FalkenrathMarauders), "Falkenrath Marauders", 2, Attack::Blocked, 0));
    falkenrath_marauders_sent_at_a_planeswalker_gets_no_counter: grows_when_it_deals_combat_damage_to_a_player((Box::new(FalkenrathMarauders), "Falkenrath Marauders", 2, Attack::AtAPlaneswalker, 0));
}

/// Which creature deals combat damage on a board with Rakish Heir.
#[derive(Clone, Copy, PartialEq)]
enum Heir {
    /// The Heir, a Vampire itself.
    Itself,
    /// Another Vampire of its controller's, a 2/2.
    AnotherVampireOfYours,
    /// A Vampire of its controller's that is blocked: its damage is
    /// dealt to a creature.
    AVampireOfYoursBlocked,
    /// A 2/2 of its controller's that is no Vampire.
    ACreatureThatIsNoVampire,
    /// The other player's Vampire, attacking the Heir's controller.
    TheOtherPlayersVampire,
}

/// Rakish Heir, "Whenever a Vampire you control deals combat damage to
/// a player, put a +1/+1 counter on it.", on the battlefield under the
/// player `whose` names. The creature `how` names attacks in its
/// controller's turn and combat damage is dealt.
///
/// For a Vampire of the Heir's controller's that deals its damage to
/// the other player, the Heir among them, the Heir's ability is on the
/// stack with no target; each player passes and it resolves: that
/// Vampire, "it", has one +1/+1 counter and is that much larger, and
/// the Heir, where it stayed at home, has none. For a creature that is
/// no Vampire, for the other player's Vampire and for a Vampire whose
/// damage was dealt to its blocker, nothing triggers. Nothing else of
/// the game has changed.
fn rakish_heir((how, whose): (Heir, u8)) {
    let (mut registry, mut state, card) = board(Box::new(RakishHeir));
    let heir = on_the_battlefield(&mut state, &registry, card, whose);
    let attacking = if how == Heir::TheOtherPlayersVampire { 1 - whose } else { whose };
    let attacker = match how {
        Heir::Itself => heir,
        Heir::ACreatureThatIsNoVampire => a_creature_of(&mut state, &mut registry, A_CREATURE, attacking),
        Heir::AnotherVampireOfYours | Heir::AVampireOfYoursBlocked | Heir::TheOtherPlayersVampire => a_creature_of(&mut state, &mut registry, A_VAMPIRE, attacking),
    };
    let defence = a_defence(&mut state, &mut registry, 1 - attacking);
    at_the_beginning_of_combat_of(&mut state, attacking);
    let mut expected = everything(&state, &registry);

    let attack = if how == Heir::AVampireOfYoursBlocked { Attack::Blocked } else { Attack::Unblocked };
    attacks(&mut state, &registry, &mut expected, attack, (attacker, 2), defence);

    if how == Heir::Itself || how == Heir::AnotherVampireOfYours {
        its_trigger_waits(&state, &registry, heir, &mut expected);
        its_trigger_resolves(&mut state, &registry, heir, None);
        has_counters_more(&state, &mut expected, attacker, 1);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    rakish_heir_gets_a_counter_when_it_deals_combat_damage_to_the_other_player: rakish_heir((Heir::Itself, 0));
    rakish_heir_of_the_second_player_gets_a_counter_when_it_deals_combat_damage_to_the_first: rakish_heir((Heir::Itself, 1));
    rakish_heir_puts_a_counter_on_another_vampire_of_its_controllers_that_deals_combat_damage_to_a_player: rakish_heir((Heir::AnotherVampireOfYours, 0));
    rakish_heir_of_the_second_player_puts_a_counter_on_another_vampire_of_theirs: rakish_heir((Heir::AnotherVampireOfYours, 1));
    rakish_heir_does_not_trigger_for_a_vampire_that_is_blocked: rakish_heir((Heir::AVampireOfYoursBlocked, 0));
    rakish_heir_does_not_trigger_for_a_creature_that_is_no_vampire: rakish_heir((Heir::ACreatureThatIsNoVampire, 0));
    rakish_heir_does_not_trigger_for_the_other_players_vampire: rakish_heir((Heir::TheOtherPlayersVampire, 0));
}

/// Who deals combat damage to whom on a board with Curse of Stalked
/// Prey.
#[derive(Clone, Copy, PartialEq)]
enum Prey {
    /// A creature of the other player's hits the enchanted player.
    IsHit,
    /// A creature of the other player's attacks the enchanted player
    /// and is blocked.
    Blocks,
    /// A creature of the enchanted player's hits the other player.
    HitsTheOtherPlayer,
}

/// Curse of Stalked Prey, "Whenever a creature deals combat damage to
/// enchanted player, put a +1/+1 counter on that creature.", attached
/// to the player `cursed` names and under the control of the player
/// `by` names. A 2/2 attacks as `how` says and combat damage is dealt.
///
/// When its damage is dealt to the enchanted player, the Curse's
/// ability is on the stack with no target; each player passes and it
/// resolves: that creature has one +1/+1 counter and is that much
/// larger, whoever controls the Curse. When it is blocked, and when
/// the player it hits is not the enchanted one, nothing triggers.
/// Nothing else of the game has changed.
fn curse_of_stalked_prey((how, cursed, by): (Prey, u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(CurseOfStalkedPrey));
    let curse = on_the_battlefield(&mut state, &registry, card, by);
    state.get_object_mut(curse).expect("just created").attached_to_player = Some(PlayerId(cursed));
    let attacking = if how == Prey::HitsTheOtherPlayer { cursed } else { 1 - cursed };
    let attacker = a_creature_of(&mut state, &mut registry, A_CREATURE, attacking);
    let defence = a_defence(&mut state, &mut registry, 1 - attacking);
    at_the_beginning_of_combat_of(&mut state, attacking);
    let mut expected = everything(&state, &registry);

    attacks(&mut state, &registry, &mut expected, if how == Prey::Blocks { Attack::Blocked } else { Attack::Unblocked }, (attacker, 2), defence);

    if how == Prey::IsHit {
        its_trigger_waits(&state, &registry, curse, &mut expected);
        its_trigger_resolves(&mut state, &registry, curse, None);
        has_counters_more(&state, &mut expected, attacker, 1);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    curse_of_stalked_prey_puts_a_counter_on_the_creature_that_deals_combat_damage_to_the_enchanted_player: curse_of_stalked_prey((Prey::IsHit, 1, 0));
    curse_of_stalked_prey_on_the_first_player_puts_a_counter_on_the_second_players_creature: curse_of_stalked_prey((Prey::IsHit, 0, 1));
    curse_of_stalked_prey_under_the_enchanted_players_own_control_puts_a_counter_on_the_creature: curse_of_stalked_prey((Prey::IsHit, 1, 1));
    curse_of_stalked_prey_does_not_trigger_when_the_creature_is_blocked: curse_of_stalked_prey((Prey::Blocks, 1, 0));
    curse_of_stalked_prey_does_not_trigger_when_the_other_player_is_dealt_the_damage: curse_of_stalked_prey((Prey::HitsTheOtherPlayer, 1, 0));
}

/// Sturmgeist, "Sturmgeist's power and toughness are each equal to the
/// number of cards in your hand." and "Whenever this creature deals
/// combat damage to a player, draw a card.", on the battlefield under
/// the player `whose` names, who has `cards` cards in hand and a
/// library of two; the other player has a card in hand too.
///
/// Its power and toughness are that number, its controller's hand and
/// not the other player's (CR 604.3, 613.4a). With no card in hand it
/// is a 0/0, and is put into its owner's graveyard the next time the
/// state of the game is checked (704.5f), before any combat. Otherwise
/// it attacks as `attack` says and combat damage is dealt. Unblocked,
/// it has dealt that much to the defending player; its ability is on
/// the stack with no target; each player passes and it resolves: its
/// controller has drawn the top card of their library (121.1), and
/// with a card more in hand Sturmgeist is one larger. Blocked, or sent
/// at a planeswalker, nothing triggers. Nothing else of the game has
/// changed.
fn sturmgeist((cards, attack, whose): (usize, Attack, u8)) {
    let (mut registry, mut state, card) = board(Box::new(Sturmgeist));
    let sturmgeist = on_the_battlefield(&mut state, &registry, card, whose);
    for _ in 0..cards {
        a_card_in(&mut state, &mut registry, whose, Zone::Hand, false);
    }
    a_card_in(&mut state, &mut registry, 1 - whose, Zone::Hand, false);
    a_library(&mut state, &mut registry, whose, 2);
    let defence = a_defence(&mut state, &mut registry, 1 - whose);
    at_the_beginning_of_combat_of(&mut state, whose);
    let mut expected = everything(&state, &registry);
    let size = i32::try_from(cards).expect("a few");
    assert!(expected.of(sturmgeist).power_now == Some(size) && expected.of(sturmgeist).toughness_now == Some(size));

    if cards == 0 {
        to_the_next_decision(&mut state, &registry);
        expected.is_buried(sturmgeist, whose);
        expected.a_creature_died = true;
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    }
    attacks(&mut state, &registry, &mut expected, attack, (sturmgeist, size), defence);

    if attack == Attack::Unblocked {
        its_trigger_waits(&state, &registry, sturmgeist, &mut expected);
        its_trigger_resolves(&mut state, &registry, sturmgeist, None);
        expected.takes_the_top_card(whose, Zone::Hand);
        let seen = expected.of(sturmgeist);
        (seen.power_now, seen.toughness_now) = (Some(size + 1), Some(size + 1));
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    sturmgeist_with_two_cards_in_hand_deals_two_and_draws_a_card_and_is_a_three_three: sturmgeist((2, Attack::Unblocked, 0));
    sturmgeist_of_the_second_player_with_one_card_in_hand_deals_one_and_draws_a_card: sturmgeist((1, Attack::Unblocked, 1));
    sturmgeist_that_is_blocked_draws_no_card: sturmgeist((2, Attack::Blocked, 0));
    sturmgeist_sent_at_a_planeswalker_draws_no_card: sturmgeist((2, Attack::AtAPlaneswalker, 0));
    sturmgeist_with_no_card_in_its_controllers_hand_is_put_into_the_graveyard: sturmgeist((0, Attack::Unblocked, 0));
}

/// Balefire Dragon, a 6/6 with "Whenever this creature deals combat
/// damage to a player, it deals that much damage to each creature that
/// player controls.", on the battlefield under the player `whose`
/// names beside a 2/2 of theirs; the other player controls a 7/7, a
/// 0/6 with reach and a planeswalker with three loyalty counters. The
/// Dragon attacks as `attack` says and combat damage is dealt.
///
/// Unblocked, it has dealt 6 to the defending player; its ability is
/// on the stack with no target; each player passes and it resolves:
/// that much, 6, is marked on each creature that player controls (CR
/// 120.3e), the 7/7 with it and the 0/6 destroyed for it (704.5g);
/// their planeswalker, no creature, and the Dragon's controller's own
/// 2/2 are as they were. Blocked, its 6 destroy the blocker, and sent
/// at the planeswalker they take all its loyalty: nothing triggers.
/// Nothing else of the game has changed.
fn balefire_dragon((attack, whose): (Attack, u8)) {
    let (mut registry, mut state, card) = board(Box::new(BalefireDragon));
    let dragon = on_the_battlefield(&mut state, &registry, card, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let giant = a_creature_of(&mut state, &mut registry, A_GIANT, 1 - whose);
    let defence = a_defence(&mut state, &mut registry, 1 - whose);
    at_the_beginning_of_combat_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    attacks(&mut state, &registry, &mut expected, attack, (dragon, 6), defence);

    if attack == Attack::Unblocked {
        its_trigger_waits(&state, &registry, dragon, &mut expected);
        its_trigger_resolves(&mut state, &registry, dragon, None);
        expected.of(giant).damage = 6;
        expected.is_buried(defence.bulwark, 1 - whose);
        expected.a_creature_died = true;
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    balefire_dragon_deals_six_to_each_creature_of_the_player_it_dealt_combat_damage_to: balefire_dragon((Attack::Unblocked, 0));
    balefire_dragon_of_the_second_player_deals_six_to_each_creature_of_the_first: balefire_dragon((Attack::Unblocked, 1));
    balefire_dragon_that_is_blocked_does_not_trigger: balefire_dragon((Attack::Blocked, 0));
    balefire_dragon_sent_at_a_planeswalker_does_not_trigger: balefire_dragon((Attack::AtAPlaneswalker, 0));
}

/// What becomes of an attack by the creature Curiosity enchants.
#[derive(Clone, Copy, PartialEq)]
enum Curious {
    /// It hits the other player and Curiosity's controller says yes.
    Draws,
    /// It hits the other player and Curiosity's controller says no.
    Declines,
    /// It is blocked.
    IsBlocked,
    /// It is sent at the other player's planeswalker.
    HitsAPlaneswalker,
    /// It is the other player's creature, and hits Curiosity's
    /// controller.
    HitsItsController,
}

/// Curiosity, "Whenever enchanted creature deals damage to an
/// opponent, you may draw a card.", on the battlefield under the
/// player `whose` names, attached to a 2/2; they have a library of two
/// cards. The 2/2 attacks in its controller's turn as `how` says and
/// combat damage is dealt.
///
/// Where the 2/2 is its controller's own and deals its damage to the
/// other player, their opponent (CR 102.2), Curiosity's ability is on
/// the stack with no target; each player passes, and as it resolves
/// the engine asks Curiosity's controller a yes or a no: on a yes they
/// have drawn the top card of their library (121.1), on a no nothing
/// is done. Blocked, or sent at a planeswalker, it dealt no damage to
/// a player; and where the 2/2 is the other player's and hits
/// Curiosity's controller, the player dealt damage is no opponent of
/// theirs: nothing triggers. Nothing else of the game has changed.
fn curiosity((how, whose): (Curious, u8)) {
    let (mut registry, mut state, card) = board(Box::new(Curiosity));
    let attacking = if how == Curious::HitsItsController { 1 - whose } else { whose };
    let creature = a_creature_of(&mut state, &mut registry, A_CREATURE, attacking);
    let aura = on_the_battlefield(&mut state, &registry, card, whose);
    state.attach(aura, creature);
    a_library(&mut state, &mut registry, whose, 2);
    let defence = a_defence(&mut state, &mut registry, 1 - attacking);
    at_the_beginning_of_combat_of(&mut state, attacking);
    let mut expected = everything(&state, &registry);

    let attack = match how {
        Curious::IsBlocked => Attack::Blocked,
        Curious::HitsAPlaneswalker => Attack::AtAPlaneswalker,
        Curious::Draws | Curious::Declines | Curious::HitsItsController => Attack::Unblocked,
    };
    attacks(&mut state, &registry, &mut expected, attack, (creature, 2), defence);

    if how == Curious::Draws || how == Curious::Declines {
        its_trigger_waits(&state, &registry, aura, &mut expected);
        its_trigger_resolves_as_far_as_it_asks(&mut state, &registry);
        is_asked_whether(&mut state, &registry, aura, whose, how == Curious::Draws, &mut expected);
        if how == Curious::Draws {
            expected.takes_the_top_card(whose, Zone::Hand);
        }
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    curiosity_draws_its_controller_a_card_when_the_enchanted_creature_deals_damage_to_the_other_player: curiosity((Curious::Draws, 0));
    curiosity_of_the_second_player_draws_them_a_card_when_the_enchanted_creature_deals_damage_to_the_first: curiosity((Curious::Draws, 1));
    curiosity_draws_no_card_when_its_controller_says_no: curiosity((Curious::Declines, 0));
    curiosity_does_not_trigger_when_the_enchanted_creature_is_blocked: curiosity((Curious::IsBlocked, 0));
    curiosity_does_not_trigger_when_the_enchanted_creature_deals_its_damage_to_a_planeswalker: curiosity((Curious::HitsAPlaneswalker, 0));
    curiosity_on_the_other_players_creature_does_not_trigger_when_it_deals_damage_to_curiositys_controller: curiosity((Curious::HitsItsController, 0));
}

/// How Creepy Doll comes to deal combat damage.
#[derive(Clone, Copy, PartialEq)]
enum Doll {
    /// The first player's Doll attacks and a 2/6 blocks it.
    IsBlocked,
    /// The second player's Doll blocks a 2/6 that attacks.
    Blocks,
    /// The first player's Doll attacks and nothing blocks it.
    IsNotBlocked,
}

/// Creepy Doll, a 1/1 with "Indestructible" and "Whenever this
/// creature deals combat damage to a creature, flip a coin. If you win
/// the flip, destroy that creature.", in a game whose random stream
/// stands at `seed`. It meets a 2/6 of the other player's in combat as
/// `how` says and combat damage is dealt.
///
/// The Doll's 1 is marked on the 2/6 and the 2/6's 2 on the Doll,
/// which is not destroyed for it (CR 702.12b). The Doll's ability is
/// on the stack with no target. The coin it will flip as it resolves
/// is the next of the game's random stream: the row has the engine's
/// own flip say of that stream whether it is won, puts the stream
/// back, and holds the answer to `wins`. Each player passes and the
/// ability resolves: with the flip won the 2/6 is destroyed, and with
/// it lost the 2/6 is as it was, 1 damage marked. Unblocked, the Doll
/// deals its 1 to the defending player and nothing triggers. Nothing
/// else of the game has changed.
fn creepy_doll((how, seed, wins): (Doll, u64, bool)) {
    let (mut registry, mut state, card) = board(Box::new(CreepyDoll));
    let whose: u8 = if how == Doll::Blocks { 1 } else { 0 };
    let doll = on_the_battlefield(&mut state, &registry, card, whose);
    let stout = a_creature_of(&mut state, &mut registry, A_STOUT_CREATURE, 1 - whose);
    state.rng_state = seed;
    at_the_beginning_of_combat_of(&mut state, 0);
    let mut expected = everything(&state, &registry);

    let (attacker, blocker) = if whose == 0 { (doll, stout) } else { (stout, doll) };
    the_step_ends(&mut state, &registry, Step::DeclareAttackers);
    attacks_with(&mut state, &registry, &[attacker]);
    the_step_ends(&mut state, &registry, Step::DeclareBlockers);
    let blocks = [(blocker, attacker)];
    blocks_with(&mut state, &registry, if how == Doll::IsNotBlocked { &blocks[..0] } else { &blocks[..] });
    the_step_ends(&mut state, &registry, Step::CombatDamage);
    to_the_next_decision(&mut state, &registry);

    expected.step = Step::CombatDamage;
    expected.of(attacker).tapped = true;
    if how == Doll::IsNotBlocked {
        expected.players[1].life -= 1;
    } else {
        expected.of(stout).damage = 1;
        expected.of(doll).damage = 2;
        its_trigger_waits(&state, &registry, doll, &mut expected);
        let stream = state.rng_state;
        let won = state.flip_coin();
        state.rng_state = stream;
        assert!(won == wins);
        its_trigger_resolves(&mut state, &registry, doll, None);
        if wins {
            expected.is_buried(stout, 1 - whose);
            expected.a_creature_died = true;
        }
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    creepy_doll_that_wins_the_flip_destroys_the_creature_that_blocked_it: creepy_doll((Doll::IsBlocked, 1, true));
    creepy_doll_that_loses_the_flip_leaves_the_creature_that_blocked_it: creepy_doll((Doll::IsBlocked, 2, false));
    creepy_doll_that_wins_the_flip_destroys_the_creature_it_blocked: creepy_doll((Doll::Blocks, 1, true));
    creepy_doll_that_loses_the_flip_leaves_the_creature_it_blocked: creepy_doll((Doll::Blocks, 2, false));
    creepy_doll_that_deals_its_combat_damage_to_a_player_does_not_trigger: creepy_doll((Doll::IsNotBlocked, 1, true));
}

/// The beginning of combat step ends, the engine asks the active
/// player for their attackers and is answered `attacker`, at the other
/// player, and comes to its next decision: what triggered on the
/// attack (CR 508.1m, 508.3a) is on the stack, or has asked for its
/// target. `expected` is changed to the declare attackers step with
/// that attacker tapped (508.1f).
pub(super) fn is_declared_an_attacker(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, attacker: ObjectId) {
    the_step_ends(state, registry, Step::DeclareAttackers);
    attacks_with(state, registry, &[attacker]);
    to_the_next_decision(state, registry);
    assert!(is_attacking(state, attacker));
    expected.step = Step::DeclareAttackers;
    expected.of(attacker).tapped = true;
}

/// The declare attackers step ends, the engine asks the defending
/// player for their blockers and is answered `blocks`, and comes to
/// its next decision: what triggered on the block (CR 509.1i, 509.2a)
/// is on the stack. `expected` is changed to the declare blockers
/// step.
pub(super) fn are_declared_blockers(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, blocks: &[(ObjectId, ObjectId)]) {
    the_step_ends(state, registry, Step::DeclareBlockers);
    blocks_with(state, registry, blocks);
    to_the_next_decision(state, registry);
    for (blocker, attacker) in blocks {
        assert!(is_blocking(state, *blocker, *attacker));
    }
    expected.step = Step::DeclareBlockers;
}

/// The declare blockers step ends and the combat damage step begins
/// with its damage dealt (CR 510.2), the engine come to its next
/// decision after it. `expected` is changed to that step.
pub(super) fn combat_damage_is_dealt(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything) {
    the_step_ends(state, registry, Step::CombatDamage);
    to_the_next_decision(state, registry);
    expected.step = Step::CombatDamage;
}

/// The `n` creature tokens made after the object `last` are tapped
/// and attacking (CR 508.4), though none was declared an attacker.
/// `expected`, which has them as new tokens, is changed to that.
pub(super) fn are_tapped_and_attacking(state: &GameState, expected: &mut Everything, last: ObjectId, n: u64) {
    for k in 1..=n {
        let token = ObjectId(last.0 + k);
        assert!(is_attacking(state, token));
        expected.of(token).tapped = true;
    }
}

/// Geist of Saint Traft, "Whenever Geist of Saint Traft attacks,
/// create a 4/4 white Angel creature token with flying that's tapped
/// and attacking. Exile that token at end of combat.", on the
/// battlefield under the player `whose` names in the beginning of
/// combat step of their turn. It attacks.
///
/// Its ability is on the stack with no target; each player passes and
/// it resolves: one new permanent, a token, is a 4/4 white Angel
/// creature with flying under the Geist's controller, tapped and
/// attacking. Nothing blocks, and combat damage is dealt: the Geist's
/// 2 and the Angel's 4 to the defending player. As the end of combat
/// step begins the delayed ability is on the stack (CR 603.7, 511.2),
/// its source the Geist; each player passes and it resolves: the token
/// is exiled, and has ceased to exist (111.7). Nothing else of the
/// game has changed.
fn geist_of_saint_traft(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(GeistOfSaintTraft));
    let geist = on_the_battlefield(&mut state, &registry, card, whose);
    let last = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    at_the_beginning_of_combat_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    is_declared_an_attacker(&mut state, &registry, &mut expected, geist);
    its_trigger_waits(&state, &registry, geist, &mut expected);
    its_trigger_resolves(&mut state, &registry, geist, None);
    are_new_tokens(&state, &registry, &mut expected, (last, 1, whose), (4, 4), Color::White, "Angel", &[Keyword::Flying]);
    are_tapped_and_attacking(&state, &mut expected, last, 1);
    nothing_has_triggered(&state, &registry, &expected);

    are_declared_blockers(&mut state, &registry, &mut expected, &[]);
    combat_damage_is_dealt(&mut state, &registry, &mut expected);
    expected.players[usize::from(1 - whose)].life -= 6;
    nothing_has_triggered(&state, &registry, &expected);

    the_step_ends(&mut state, &registry, Step::EndCombat);
    to_the_next_decision(&mut state, &registry);
    expected.step = Step::EndCombat;
    its_trigger_waits(&state, &registry, geist, &mut expected);
    its_trigger_resolves(&mut state, &registry, geist, None);
    let angel = ObjectId(last.0 + 1);
    assert!(state.get_object(angel).is_none());
    expected.objects[usize::try_from(angel.0).expect("a small id")] = None;
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    geist_of_saint_traft_of_the_first_player_attacks_with_an_angel_that_is_exiled_at_end_of_combat: geist_of_saint_traft(0);
    geist_of_saint_traft_of_the_second_player_attacks_with_an_angel_that_is_exiled_at_end_of_combat: geist_of_saint_traft(1);
}

/// Kessig Cagebreakers, a 3/4 with "Whenever this creature attacks,
/// create a 2/2 green Wolf creature token that's tapped and attacking
/// for each creature card in your graveyard.", on the battlefield
/// under the player `whose` names in the beginning of combat step of
/// their turn. Their graveyard holds `cards` creature cards and a
/// sorcery card, and the other player's a creature card. It attacks.
///
/// Its ability is on the stack with no target; each player passes and
/// it resolves: there are `cards` new permanents, each a token, a 2/2
/// green Wolf creature with no keyword under the Cagebreakers'
/// controller, tapped and attacking: one for each creature card in
/// their graveyard and none for the sorcery card or for the other
/// player's creature card. Nothing blocks, and combat damage is
/// dealt: the Cagebreakers' 3 and 2 for each Wolf to the defending
/// player. Nothing else of the game has changed.
fn kessig_cagebreakers((cards, whose): (u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(KessigCagebreakers));
    let cagebreakers = on_the_battlefield(&mut state, &registry, card, whose);
    for _ in 0..cards {
        a_card_in(&mut state, &mut registry, whose, Zone::Graveyard, true);
    }
    a_card_in(&mut state, &mut registry, whose, Zone::Graveyard, false);
    let last = a_card_in(&mut state, &mut registry, 1 - whose, Zone::Graveyard, true);
    at_the_beginning_of_combat_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    is_declared_an_attacker(&mut state, &registry, &mut expected, cagebreakers);
    its_trigger_waits(&state, &registry, cagebreakers, &mut expected);
    its_trigger_resolves(&mut state, &registry, cagebreakers, None);
    are_new_tokens(&state, &registry, &mut expected, (last, u64::from(cards), whose), (2, 2), Color::Green, "Wolf", &[]);
    are_tapped_and_attacking(&state, &mut expected, last, u64::from(cards));
    nothing_has_triggered(&state, &registry, &expected);

    are_declared_blockers(&mut state, &registry, &mut expected, &[]);
    combat_damage_is_dealt(&mut state, &registry, &mut expected);
    expected.players[usize::from(1 - whose)].life -= 3 + 2 * i32::from(cards);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    kessig_cagebreakers_attacks_with_a_wolf_for_the_one_creature_card_in_its_controllers_graveyard: kessig_cagebreakers((1, 0));
    kessig_cagebreakers_attacks_with_three_wolves_for_three_creature_cards: kessig_cagebreakers((3, 0));
    kessig_cagebreakers_of_the_second_player_attacks_with_two_wolves_for_two_creature_cards: kessig_cagebreakers((2, 1));
    kessig_cagebreakers_with_no_creature_card_in_its_controllers_graveyard_attacks_alone: kessig_cagebreakers((0, 0));
}

/// Grimgrin, Corpse-Born, a 5/5 with "Whenever Grimgrin attacks,
/// destroy target creature defending player controls, then put a
/// +1/+1 counter on Grimgrin.", untapped on the battlefield under the
/// player `whose` names beside a 2/2 of theirs, in the beginning of
/// combat step of their turn; the other player controls `creatures`
/// 2/2 creatures. Grimgrin attacks.
///
/// With no creature of the defending player's the ability has no
/// legal target and is not put on the stack (CR 603.3d); with one it
/// is on the stack aimed at it, nothing asked; with two the engine
/// asks Grimgrin's controller which, offering those two and not their
/// own creature, and is answered the one `at` names. Each player
/// passes and it resolves: that creature is destroyed (701.8a) and
/// Grimgrin has a +1/+1 counter and is that much larger. Nothing else
/// of the game has changed.
fn grimgrin_attacks((creatures, at, whose): (usize, usize, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GrimgrinCorpseBorn));
    let grimgrin = on_the_battlefield(&mut state, &registry, card, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let mut theirs = [grimgrin; 2];
    for slot in theirs.iter_mut().take(creatures) {
        *slot = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    }
    at_the_beginning_of_combat_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    is_declared_an_attacker(&mut state, &registry, &mut expected, grimgrin);

    if creatures == 0 {
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    }
    let target = theirs[at];
    if creatures > 1 {
        expected.asked = true;
        assert!(the_same(&everything(&state, &registry), &expected));
        expected.asked = false;
        its_trigger_is_aimed(&mut state, &registry, grimgrin, &theirs[..creatures], &[], Target::Object(target));
    }
    its_trigger_is_on_the_stack(&state, grimgrin, Some(Target::Object(target)));
    expected.stack = 1;
    assert!(the_same(&everything(&state, &registry), &expected));
    expected.stack = 0;
    its_trigger_resolves(&mut state, &registry, grimgrin, None);

    expected.is_buried(target, 1 - whose);
    expected.a_creature_died = true;
    has_counters_more(&state, &mut expected, grimgrin, 1);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    grimgrin_attacking_destroys_the_defending_players_one_creature_and_gets_a_counter: grimgrin_attacks((1, 0, 0));
    grimgrin_of_the_second_player_attacking_destroys_the_first_players_creature_and_gets_a_counter: grimgrin_attacks((1, 0, 1));
    grimgrin_attacking_destroys_the_first_creature_chosen_of_two: grimgrin_attacks((2, 0, 0));
    grimgrin_attacking_destroys_the_second_creature_chosen_of_two: grimgrin_attacks((2, 1, 0));
    grimgrin_attacking_a_player_with_no_creature_does_not_trigger: grimgrin_attacks((0, 0, 0));
}

/// Hamlet Captain, "Whenever this creature attacks or blocks, other
/// Humans you control get +1/+1 until end of turn.", on the
/// battlefield under the player `whose` names beside a 2/2 Human and
/// a 2/2 that is no Human of theirs; the other player controls a 2/2
/// Human. The Captain attacks in its controller's turn, or (`blocks`)
/// blocks that Human, attacking in the other player's.
///
/// Its ability is on the stack with no target; each player passes and
/// it resolves: the other Human of its controller's is a 3/3 by an
/// effect that lasts until end of turn (CR 613.4c). The Captain, a
/// Human itself, is as it was: "other". So are the creature that is
/// no Human and the other player's Human. Nothing else of the game
/// has changed.
fn hamlet_captain((blocks, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(HamletCaptain));
    let captain = on_the_battlefield(&mut state, &registry, card, whose);
    let human = a_creature_of(&mut state, &mut registry, A_HUMAN, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let theirs = a_creature_of(&mut state, &mut registry, A_HUMAN, 1 - whose);
    at_the_beginning_of_combat_of(&mut state, if blocks { 1 - whose } else { whose });
    let mut expected = everything(&state, &registry);

    if blocks {
        is_declared_an_attacker(&mut state, &registry, &mut expected, theirs);
        nothing_has_triggered(&state, &registry, &expected);
        are_declared_blockers(&mut state, &registry, &mut expected, &[(captain, theirs)]);
    } else {
        is_declared_an_attacker(&mut state, &registry, &mut expected, captain);
    }
    its_trigger_waits(&state, &registry, captain, &mut expected);
    its_trigger_resolves(&mut state, &registry, captain, None);

    let seen = expected.of(human);
    (seen.power_now, seen.toughness_now) = (Some(3), Some(3));
    expected.effects_until_end_of_turn += 1;
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    hamlet_captain_attacking_gives_its_controllers_other_human_one_and_one: hamlet_captain((false, 0));
    hamlet_captain_of_the_second_player_attacking_gives_their_other_human_one_and_one: hamlet_captain((false, 1));
    hamlet_captain_blocking_gives_its_controllers_other_human_one_and_one: hamlet_captain((true, 1));
    hamlet_captain_of_the_first_player_blocking_gives_their_other_human_one_and_one: hamlet_captain((true, 0));
}

/// Trepanation Blade, "Whenever equipped creature attacks, defending
/// player reveals cards from the top of their library until they
/// reveal a land card. The creature gets +1/+0 until end of turn for
/// each card revealed this way. That player puts the revealed cards
/// into their graveyard.", on the battlefield under the player `whose`
/// names, attached to a 2/2 of theirs. The other player's library is
/// `library`, top first, a land card where it says `true` and a
/// creature card where not. The 2/2 attacks.
///
/// The Blade's ability is on the stack with no target; each player
/// passes and it resolves: the cards of that library down to its
/// first land card, that card among them, or all of it where it has
/// none, are in that player's graveyard in that order, the rest still
/// their library; and the 2/2 has that many more power, by an effect
/// that lasts until end of turn where there is any. Nothing blocks,
/// and combat damage is dealt: that power to the defending player.
/// The attacking player's own library, a land card, is untouched.
/// Nothing else of the game has changed.
fn trepanation_blade((library, whose): (&'static [bool], u8)) {
    let (mut registry, mut state, card) = board(Box::new(TrepanationBlade));
    let bearer = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let blade = on_the_battlefield(&mut state, &registry, card, whose);
    state.attach(blade, bearer);
    let in_a_library = |state: &mut GameState, registry: &mut CardRegistry, land: bool, who: u8| {
        let id = a_card_of(state, registry, if land { Permanent::Land.card() } else { A_CREATURE }, who, Zone::Library);
        if who == 0 {
            state.players[0].library_order.push(id);
        } else {
            state.players[1].library_order.push(id);
        }
    };
    for land in library {
        in_a_library(&mut state, &mut registry, *land, 1 - whose);
    }
    in_a_library(&mut state, &mut registry, true, whose);
    at_the_beginning_of_combat_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    is_declared_an_attacker(&mut state, &registry, &mut expected, bearer);
    its_trigger_waits(&state, &registry, blade, &mut expected);
    its_trigger_resolves(&mut state, &registry, blade, None);

    let revealed = library.iter().position(|land| *land).map_or(library.len(), |at| at + 1);
    for _ in 0..revealed {
        expected.takes_the_top_card(1 - whose, Zone::Graveyard);
    }
    let more = i32::try_from(revealed).expect("a few");
    expected.of(bearer).power_now = Some(2 + more);
    expected.effects_until_end_of_turn += usize::from(revealed > 0);
    nothing_has_triggered(&state, &registry, &expected);

    are_declared_blockers(&mut state, &registry, &mut expected, &[]);
    combat_damage_is_dealt(&mut state, &registry, &mut expected);
    expected.players[usize::from(1 - whose)].life -= 2 + more;
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    trepanation_blade_reveals_down_to_the_third_card_a_land_and_gives_three_power: trepanation_blade((&[false, false, true, false], 0));
    trepanation_blade_of_the_second_player_reveals_down_to_the_second_card_a_land: trepanation_blade((&[false, true, false], 1));
    trepanation_blade_reveals_a_land_on_top_and_gives_one_power: trepanation_blade((&[true, false], 0));
    trepanation_blade_reveals_a_whole_library_with_no_land_in_it: trepanation_blade((&[false, false], 0));
    trepanation_blade_reveals_nothing_of_an_empty_library_and_gives_no_power: trepanation_blade((&[], 0));
}

/// A 1/1 creature card that prints nothing else.
pub(super) const A_WHELP: Plain = Plain { name: "Plain Whelp", power: Some(1), toughness: Some(1), ..A_CREATURE };

/// What Ashmouth Hound meets in combat.
#[derive(Clone, Copy, PartialEq)]
enum Hound {
    /// The first player's Hound attacks and a 2/6 blocks it.
    IsBlockedByATwoSix,
    /// The first player's Hound attacks and a 1/1 blocks it.
    IsBlockedByAOneOne,
    /// The second player's Hound blocks a 2/6 that attacks.
    BlocksATwoSix,
    /// The first player's Hound attacks and nothing blocks it.
    IsNotBlocked,
}

/// Ashmouth Hound, a 2/1 with "Whenever this creature blocks or
/// becomes blocked by a creature, this creature deals 1 damage to that
/// creature.", in a combat with a creature of the other player's as
/// `how` says.
///
/// As the block is declared its ability is on the stack with no
/// target; each player passes and it resolves: 1 damage is marked on
/// the creature it blocked or was blocked by (CR 120.3e). Combat
/// damage is then dealt. A 2/6 has the Hound's 2 marked beside that 1,
/// and its own 2 destroy the Hound (704.5g). A 1/1 was destroyed for
/// the 1 before combat damage, and the Hound, blocked and with nothing
/// blocking it any longer, deals none (510.1c) and is dealt none.
/// Unblocked, nothing triggers and the Hound deals its 2 to the
/// defending player. Nothing else of the game has changed.
fn ashmouth_hound(how: Hound) {
    let (mut registry, mut state, card) = board(Box::new(AshmouthHound));
    let whose: u8 = if how == Hound::BlocksATwoSix { 1 } else { 0 };
    let hound = on_the_battlefield(&mut state, &registry, card, whose);
    let other = a_creature_of(&mut state, &mut registry, if how == Hound::IsBlockedByAOneOne { A_WHELP } else { A_STOUT_CREATURE }, 1 - whose);
    at_the_beginning_of_combat_of(&mut state, 0);
    let mut expected = everything(&state, &registry);

    let (attacker, blocker) = if whose == 0 { (hound, other) } else { (other, hound) };
    is_declared_an_attacker(&mut state, &registry, &mut expected, attacker);
    nothing_has_triggered(&state, &registry, &expected);
    if how == Hound::IsNotBlocked {
        are_declared_blockers(&mut state, &registry, &mut expected, &[]);
        nothing_has_triggered(&state, &registry, &expected);
        combat_damage_is_dealt(&mut state, &registry, &mut expected);
        expected.players[1].life -= 2;
    } else {
        are_declared_blockers(&mut state, &registry, &mut expected, &[(blocker, attacker)]);
        its_trigger_waits(&state, &registry, hound, &mut expected);
        its_trigger_resolves(&mut state, &registry, hound, None);
        if how == Hound::IsBlockedByAOneOne {
            expected.is_buried(other, 1 - whose);
        } else {
            expected.of(other).damage = 1;
        }
        expected.a_creature_died = how == Hound::IsBlockedByAOneOne;
        nothing_has_triggered(&state, &registry, &expected);
        combat_damage_is_dealt(&mut state, &registry, &mut expected);
        if how != Hound::IsBlockedByAOneOne {
            expected.of(other).damage = 3;
            expected.is_buried(hound, whose);
            expected.a_creature_died = true;
        }
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    ashmouth_hound_deals_one_damage_to_the_creature_that_blocks_it: ashmouth_hound(Hound::IsBlockedByATwoSix);
    ashmouth_hound_kills_a_one_one_that_blocks_it_before_combat_damage: ashmouth_hound(Hound::IsBlockedByAOneOne);
    ashmouth_hound_of_the_second_player_deals_one_damage_to_the_creature_it_blocks: ashmouth_hound(Hound::BlocksATwoSix);
    ashmouth_hound_that_is_not_blocked_does_not_trigger: ashmouth_hound(Hound::IsNotBlocked);
}

/// What the creature Wooden Stake equips meets in combat.
#[derive(Clone, Copy, PartialEq)]
enum Stake {
    /// It attacks and a Vampire blocks it.
    IsBlockedByAVampire,
    /// The same, the Vampire with a regeneration shield.
    IsBlockedByAVampireWithAShield,
    /// It blocks a Vampire that attacks.
    BlocksAVampire,
    /// It attacks and a creature that is no Vampire blocks it.
    IsBlockedByNoVampire,
    /// It blocks a creature that is no Vampire.
    BlocksNoVampire,
}

/// Wooden Stake, "Whenever equipped creature blocks or becomes blocked
/// by a Vampire, destroy that creature. It can't be regenerated.",
/// attached to a 2/2 of its controller's, in a combat with a 2/2 of
/// the other player's as `how` says: the first player attacks.
///
/// As a Vampire blocks the equipped creature or is blocked by it, the
/// Stake's ability is on the stack with no target; each player passes
/// and it resolves: the Vampire is destroyed (CR 701.8a), and one
/// with a regeneration shield is destroyed all the same, the shield
/// not used for it (701.19c). For a creature that is no Vampire
/// nothing triggers. Nothing else of the game has changed.
fn wooden_stake(how: Stake) {
    let (mut registry, mut state, card) = board(Box::new(WoodenStake));
    let whose: u8 = if how == Stake::BlocksAVampire || how == Stake::BlocksNoVampire { 1 } else { 0 };
    let bearer = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let stake = on_the_battlefield(&mut state, &registry, card, whose);
    state.attach(stake, bearer);
    let vampire = how != Stake::IsBlockedByNoVampire && how != Stake::BlocksNoVampire;
    let other = a_creature_of(&mut state, &mut registry, if vampire { A_VAMPIRE } else { A_HUMAN }, 1 - whose);
    if how == Stake::IsBlockedByAVampireWithAShield {
        state.get_object_mut(other).expect("just created").regeneration_shields = 1;
    }
    at_the_beginning_of_combat_of(&mut state, 0);
    let mut expected = everything(&state, &registry);

    let (attacker, blocker) = if whose == 0 { (bearer, other) } else { (other, bearer) };
    is_declared_an_attacker(&mut state, &registry, &mut expected, attacker);
    nothing_has_triggered(&state, &registry, &expected);
    are_declared_blockers(&mut state, &registry, &mut expected, &[(blocker, attacker)]);

    if vampire {
        its_trigger_waits(&state, &registry, stake, &mut expected);
        its_trigger_resolves(&mut state, &registry, stake, None);
        expected.is_buried(other, 1 - whose);
        expected.a_creature_died = true;
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    wooden_stake_destroys_the_vampire_that_blocks_the_equipped_creature: wooden_stake(Stake::IsBlockedByAVampire);
    wooden_stake_destroys_a_vampire_with_a_regeneration_shield_all_the_same: wooden_stake(Stake::IsBlockedByAVampireWithAShield);
    wooden_stake_destroys_the_vampire_the_equipped_creature_blocks: wooden_stake(Stake::BlocksAVampire);
    wooden_stake_does_not_trigger_when_no_vampire_blocks_the_equipped_creature: wooden_stake(Stake::IsBlockedByNoVampire);
    wooden_stake_does_not_trigger_when_the_equipped_creature_blocks_no_vampire: wooden_stake(Stake::BlocksNoVampire);
}

/// A 0/6 creature card that prints nothing else: what it blocks or is
/// blocked by takes no damage from it.
pub(super) const A_BARRIER: Plain = Plain { name: "Plain Barrier", power: Some(0), toughness: Some(6), ..A_CREATURE };
/// A 0/6 creature card with flying that prints nothing else.
const A_KITE: Plain = Plain { name: "Plain Kite", keywords: &[Keyword::Flying], ..A_BARRIER };
/// A 0/6 Human creature card that prints nothing else.
const A_HUMAN_BARRIER: Plain = Plain { name: "Plain Human Barrier", subtypes: &["Human"], ..A_BARRIER };
/// A 0/6 Vampire creature card that prints nothing else.
const A_VAMPIRE_BARRIER: Plain = Plain { name: "Plain Vampire Barrier", subtypes: &["Vampire"], ..A_BARRIER };
/// A 0/6 Zombie creature card that prints nothing else.
const A_ZOMBIE_BARRIER: Plain = Plain { name: "Plain Zombie Barrier", subtypes: &["Zombie"], ..A_BARRIER };
/// A 0/7 creature card that prints nothing else.
const A_BASTION: Plain = Plain { name: "Plain Bastion", power: Some(0), toughness: Some(7), ..A_CREATURE };
/// A 2/2 creature card with haste that prints nothing else.
const A_RUNNER: Plain = Plain { name: "Plain Runner", keywords: &[Keyword::Haste], ..A_CREATURE };

/// What the engine offers the player it has asked for their blockers
/// (`CombatPrompt::ChooseBlockers`): whether `blocker` may block
/// `attacker`, and the number of creatures `attacker` can't be blocked
/// by fewer than, 1 where the offer names none.
fn the_block_offered(state: &GameState, registry: &CardRegistry, blocker: ObjectId, attacker: ObjectId) -> (bool, u32) {
    let legal = crate::engine::legal_actions(state, registry);
    let offered = match &legal.combat_prompt {
        Some(CombatPrompt::ChooseBlockers { legal_blocks, min_blockers, .. }) => (
            legal_blocks.get(&blocker).is_some_and(|attackers| attackers.contains(&attacker)),
            min_blockers.get(&attacker).copied().unwrap_or(1),
        ),
        _ => panic!("the engine asks for blockers"),
    };
    std::mem::forget(legal);
    offered
}

/// What the engine offers the player it has asked for their attackers
/// (`CombatPrompt::ChooseAttackers`): whether `creature` may attack,
/// and whether it must.
fn the_attack_offered(state: &GameState, registry: &CardRegistry, creature: ObjectId) -> (bool, bool) {
    let legal = crate::engine::legal_actions(state, registry);
    let offered = match &legal.combat_prompt {
        Some(CombatPrompt::ChooseAttackers { eligible, must_attack, .. }) => (eligible.contains(&creature), must_attack.contains(&creature)),
        _ => panic!("the engine asks for attackers"),
    };
    std::mem::forget(legal);
    offered
}

/// The declare attackers step ends and the engine asks the defending
/// player for their blockers, offering them `blocker` to block
/// `attacker` with exactly where `may` says (CR 509.1a-b). It is
/// answered that block all the same: one the rules do not allow is taken
/// back and the player asked again ([`blocks_with`]), and the attacker is
/// unblocked. The engine comes to its next decision. `expected` is
/// changed to the declare blockers step.
pub(super) fn is_declared_to_block(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, (blocker, attacker): (ObjectId, ObjectId), may: bool) {
    the_step_ends(state, registry, Step::DeclareBlockers);
    assert!(the_block_offered(state, registry, blocker, attacker).0 == may);
    blocks_with(state, registry, &[(blocker, attacker)]);
    to_the_next_decision(state, registry);
    assert!(is_blocking(state, blocker, attacker) == may);
    assert!(state.combat.as_ref().is_some_and(|c| c.blocked_attackers.contains(&attacker)) == may);
    expected.step = Step::DeclareBlockers;
}

/// The beginning of combat step ends and the engine asks the active
/// player for their attackers, offering them `creature` as one that
/// may attack, and as one that must, exactly where `offered` says (CR
/// 508.1a, 508.1d). It is answered `creature` at the other player, or
/// no attacker at all (`declares`). An attack with a creature that may not,
/// or without one that must and can, is taken back, and the player, asked
/// again, attacks without the one and with the other ([`attacks_with`]).
/// The engine comes to its next decision.
/// `expected` is changed to the declare attackers step, with the
/// creature tapped if it attacks (508.1f): whether it does is
/// returned.
pub(super) fn is_asked_to_attack(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, creature: ObjectId, offered: (bool, bool), declares: bool) -> bool {
    the_step_ends(state, registry, Step::DeclareAttackers);
    assert!(the_attack_offered(state, registry, creature) == offered);
    let named = [creature];
    attacks_with(state, registry, if declares { &named[..] } else { &named[..0] });
    to_the_next_decision(state, registry);
    let (may, must) = offered;
    let attacks = may && (declares || must);
    assert!(is_attacking(state, creature) == attacks);
    expected.step = Step::DeclareAttackers;
    if attacks {
        expected.of(creature).tapped = true;
    }
    attacks
}

/// No creature attacks, so no blockers are asked for and no combat
/// damage is dealt (CR 508.8): each player passes in the declare
/// attackers step, and the end of combat step begins. `expected` is
/// changed to that step.
pub(super) fn combat_ends_with_no_attack(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything) {
    the_step_ends(state, registry, Step::EndCombat);
    to_the_next_decision(state, registry);
    expected.step = Step::EndCombat;
}

/// A creature card whose text says what can't block it, on the
/// battlefield under the player `whose` names in the beginning of
/// combat step of their turn; the other player controls the 0/6
/// creature `blocker`. It attacks, and the defending player, asked for
/// their blockers, is offered that creature to block it with exactly
/// where the text allows (`may`), and answers with that block all the
/// same.
///
/// Where the text allows it the block stands, and combat damage is
/// dealt: the attacker's is marked on the blocker (CR 510.1c), which
/// deals none. Where it does not, the block is taken back (509.1b,
/// [`is_declared_to_block`]), the attacker is unblocked and its damage is dealt to the
/// defending player (510.1b); a card that also says "Whenever this
/// creature deals combat damage to a player, put a +1/+1 counter on
/// it." then has that ability on the stack, and with each player's
/// pass it resolves (`counters`). Nothing else of the game has
/// changed.
///
/// Orchard Spirit's "can't be blocked except by creatures with flying
/// or reach" asks of a blocker what its own flying asks (702.9b): no
/// card of the pool takes flying from it, so no board of the pool's
/// cards tells the two lines apart, and its rows are rows of both.
fn is_blocked_only_as_its_text_allows((card, name, blocker, may, counters, whose): (Box<dyn CardBehavior>, &'static str, Plain, bool, u32, u8)) {
    let (mut registry, mut state, card) = board(card);
    let creature = on_the_battlefield(&mut state, &registry, card, whose);
    let blocker = a_creature_of(&mut state, &mut registry, blocker, 1 - whose);
    at_the_beginning_of_combat_of(&mut state, whose);
    let printed = oracle::printed(name);
    has_what_is_printed(&state, &registry, creature, printed);
    let mut expected = everything(&state, &registry);

    is_declared_an_attacker(&mut state, &registry, &mut expected, creature);
    nothing_has_triggered(&state, &registry, &expected);
    is_declared_to_block(&mut state, &registry, &mut expected, (blocker, creature), may);
    nothing_has_triggered(&state, &registry, &expected);
    combat_damage_is_dealt(&mut state, &registry, &mut expected);

    let power = printed.power.expect("a creature");
    if may {
        expected.of(blocker).damage += u32::try_from(power).expect("a power of 0 or more");
    } else {
        expected.players[usize::from(1 - whose)].life -= power;
        if counters > 0 {
            its_trigger_waits(&state, &registry, creature, &mut expected);
            its_trigger_resolves(&mut state, &registry, creature, None);
            has_counters_more(&state, &mut expected, creature, counters);
        }
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    stromkirk_noble_is_not_blocked_by_a_human: is_blocked_only_as_its_text_allows((Box::new(StromkirkNoble), "Stromkirk Noble", A_HUMAN_BARRIER, false, 1, 0));
    stromkirk_noble_of_the_second_player_is_not_blocked_by_a_human: is_blocked_only_as_its_text_allows((Box::new(StromkirkNoble), "Stromkirk Noble", A_HUMAN_BARRIER, false, 1, 1));
    stromkirk_noble_is_blocked_by_a_creature_that_is_no_human: is_blocked_only_as_its_text_allows((Box::new(StromkirkNoble), "Stromkirk Noble", A_BARRIER, true, 1, 0));
    stromkirk_noble_is_blocked_by_a_vampire: is_blocked_only_as_its_text_allows((Box::new(StromkirkNoble), "Stromkirk Noble", A_VAMPIRE_BARRIER, true, 1, 0));
    invisible_stalker_is_not_blocked_by_a_creature: is_blocked_only_as_its_text_allows((Box::new(InvisibleStalker), "Invisible Stalker", A_BARRIER, false, 0, 0));
    invisible_stalker_of_the_second_player_is_not_blocked_by_a_creature: is_blocked_only_as_its_text_allows((Box::new(InvisibleStalker), "Invisible Stalker", A_BARRIER, false, 0, 1));
    invisible_stalker_is_not_blocked_by_a_creature_with_flying: is_blocked_only_as_its_text_allows((Box::new(InvisibleStalker), "Invisible Stalker", A_KITE, false, 0, 0));
    invisible_stalker_is_not_blocked_by_a_creature_with_reach: is_blocked_only_as_its_text_allows((Box::new(InvisibleStalker), "Invisible Stalker", A_BULWARK, false, 0, 0));
    orchard_spirit_is_not_blocked_by_a_creature_on_the_ground: is_blocked_only_as_its_text_allows((Box::new(OrchardSpirit), "Orchard Spirit", A_BARRIER, false, 0, 0));
    orchard_spirit_of_the_second_player_is_not_blocked_by_a_creature_on_the_ground: is_blocked_only_as_its_text_allows((Box::new(OrchardSpirit), "Orchard Spirit", A_BARRIER, false, 0, 1));
    orchard_spirit_is_blocked_by_a_creature_with_flying: is_blocked_only_as_its_text_allows((Box::new(OrchardSpirit), "Orchard Spirit", A_KITE, true, 0, 0));
    orchard_spirit_is_blocked_by_a_creature_with_reach: is_blocked_only_as_its_text_allows((Box::new(OrchardSpirit), "Orchard Spirit", A_BULWARK, true, 0, 0));
}

/// Blazing Torch, "Equipped creature can't be blocked by Vampires or
/// Zombies.", on the battlefield under the player `whose` names beside
/// a 2/2 of theirs, attached to it or not (`attached`), in the
/// beginning of combat step of their turn; the other player controls
/// the 0/6 creature `blocker`. The 2/2 attacks, and the defending
/// player, asked for their blockers, is offered that creature to block
/// it with exactly where the text allows (`may`), and answers with
/// that block all the same.
///
/// A Vampire or a Zombie declared as blocking the equipped creature is
/// taken back (CR 509.1, 509.1b), and with no block declared then the
/// 2/2's damage is dealt to the defending player; a creature that is
/// neither blocks it, and so does
/// a Vampire where the Torch is attached to nothing (301.5: it is the
/// equipped creature the text speaks of), and the damage is marked on
/// the blocker. Nothing else of the game has changed.
fn blazing_torch_keeps_blockers_away((blocker, attached, may, whose): (Plain, bool, bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(BlazingTorch));
    let bearer = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let torch = on_the_battlefield(&mut state, &registry, card, whose);
    if attached {
        state.attach(torch, bearer);
    }
    let blocker = a_creature_of(&mut state, &mut registry, blocker, 1 - whose);
    at_the_beginning_of_combat_of(&mut state, whose);
    has_what_is_printed(&state, &registry, torch, oracle::printed("Blazing Torch"));
    let mut expected = everything(&state, &registry);
    assert!(expected.of(torch).attached_to == if attached { Some(bearer) } else { None });

    is_declared_an_attacker(&mut state, &registry, &mut expected, bearer);
    nothing_has_triggered(&state, &registry, &expected);
    is_declared_to_block(&mut state, &registry, &mut expected, (blocker, bearer), may);
    nothing_has_triggered(&state, &registry, &expected);
    combat_damage_is_dealt(&mut state, &registry, &mut expected);

    if may {
        expected.of(blocker).damage += 2;
    } else {
        expected.players[usize::from(1 - whose)].life -= 2;
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    blazing_torch_keeps_a_vampire_from_blocking_the_equipped_creature: blazing_torch_keeps_blockers_away((A_VAMPIRE_BARRIER, true, false, 0));
    blazing_torch_keeps_a_zombie_from_blocking_the_equipped_creature: blazing_torch_keeps_blockers_away((A_ZOMBIE_BARRIER, true, false, 0));
    blazing_torch_of_the_second_player_keeps_a_zombie_from_blocking_the_equipped_creature: blazing_torch_keeps_blockers_away((A_ZOMBIE_BARRIER, true, false, 1));
    blazing_torch_lets_a_creature_that_is_neither_block_the_equipped_creature: blazing_torch_keeps_blockers_away((A_HUMAN_BARRIER, true, true, 0));
    blazing_torch_attached_to_nothing_lets_a_vampire_block_its_controllers_creature: blazing_torch_keeps_blockers_away((A_VAMPIRE_BARRIER, false, true, 0));
}

/// What Vampire Interloper is asked to do in combat.
#[derive(Clone, Copy, PartialEq)]
enum Interloper {
    /// The other player's 2/2 attacks, and the Interloper is declared
    /// as blocking it.
    IsDeclaredABlocker,
    /// The same, its controller's 0/6 declared as blocking beside it.
    IsDeclaredABlockerBesideAnother,
    /// It is declared an attacker in its controller's own turn.
    Attacks,
}

/// Vampire Interloper, "This creature can't block.", on the
/// battlefield under the player `whose` names beside a 0/6 of theirs;
/// the other player controls a 2/2.
///
/// In the other player's turn the 2/2 attacks. The defending player,
/// asked for their blockers, is offered the 0/6 to block it with and
/// not the Interloper; declared with the Interloper blocking all the same,
/// alone or beside the 0/6, the blocks are taken back (CR 509.1b), and the
/// player, asked again, blocks with the 0/6 or with nothing
/// ([`blocks_with`]). Combat damage is dealt: the 2/2's to the defending player
/// where nothing blocks it, and marked on the 0/6 where that does. In
/// its controller's own turn the text stops nothing: the Interloper is
/// offered as an attacker, attacks, and with nothing blocking it deals
/// its 2 to the other player. Nothing else of the game has changed.
fn vampire_interloper((how, whose): (Interloper, u8)) {
    let (mut registry, mut state, card) = board(Box::new(VampireInterloper));
    let interloper = on_the_battlefield(&mut state, &registry, card, whose);
    let other = a_creature_of(&mut state, &mut registry, A_BARRIER, whose);
    let theirs = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    at_the_beginning_of_combat_of(&mut state, if how == Interloper::Attacks { whose } else { 1 - whose });
    has_what_is_printed(&state, &registry, interloper, oracle::printed("Vampire Interloper"));
    let mut expected = everything(&state, &registry);

    if how == Interloper::Attacks {
        let attacks = is_asked_to_attack(&mut state, &registry, &mut expected, interloper, (true, false), true);
        assert!(attacks);
        nothing_has_triggered(&state, &registry, &expected);
        are_declared_blockers(&mut state, &registry, &mut expected, &[]);
        combat_damage_is_dealt(&mut state, &registry, &mut expected);
        expected.players[usize::from(1 - whose)].life -= 2;
    } else {
        is_declared_an_attacker(&mut state, &registry, &mut expected, theirs);
        nothing_has_triggered(&state, &registry, &expected);
        the_step_ends(&mut state, &registry, Step::DeclareBlockers);
        assert!(the_block_offered(&state, &registry, interloper, theirs) == (false, 1));
        assert!(the_block_offered(&state, &registry, other, theirs) == (true, 1));
        let beside = how == Interloper::IsDeclaredABlockerBesideAnother;
        let both = [(interloper, theirs), (other, theirs)];
        blocks_with(&mut state, &registry, if beside { &both[..] } else { &both[..1] });
        to_the_next_decision(&mut state, &registry);
        assert!(!is_blocking(&state, interloper, theirs) && is_blocking(&state, other, theirs) == beside);
        expected.step = Step::DeclareBlockers;
        nothing_has_triggered(&state, &registry, &expected);
        combat_damage_is_dealt(&mut state, &registry, &mut expected);
        if beside {
            expected.of(other).damage += 2;
        } else {
            expected.players[usize::from(whose)].life -= 2;
        }
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    vampire_interloper_declared_a_blocker_does_not_block: vampire_interloper((Interloper::IsDeclaredABlocker, 0));
    vampire_interloper_of_the_second_player_declared_a_blocker_does_not_block: vampire_interloper((Interloper::IsDeclaredABlocker, 1));
    vampire_interloper_does_not_block_beside_a_creature_that_does: vampire_interloper((Interloper::IsDeclaredABlockerBesideAnother, 0));
    vampire_interloper_attacks_all_the_same: vampire_interloper((Interloper::Attacks, 0));
}

/// What the enchanted creature is asked to do in combat.
#[derive(Clone, Copy, PartialEq)]
enum Bound {
    /// It is declared an attacker in its controller's turn.
    Attack,
    /// The other player's 7/7 attacks, and it is declared as blocking
    /// that.
    Block,
}

/// An Aura that says "Enchanted creature can't attack or block."
/// (Pacifism), or "Enchanted creature gets +2/+2 as long as it's a
/// Human. Otherwise, it can't attack or block." (Bonds of Faith), on
/// the battlefield under the player `whose` names, attached to a 0/6
/// creature, a Human or not (`human`), of theirs (`yours`) or of the
/// other player's; the creature's opponent controls a 7/7.
///
/// The creature is held where the Aura is Pacifism, or Bonds of Faith
/// on a creature that is no Human, and is then the 0/6 it was; a Human
/// with Bonds of Faith is a 2/8 (CR 613.4c) and is not held.
///
/// Asked to attack in its controller's turn: held, it is not offered
/// as an attacker, and an attack with it is taken back (508.1a-c,
/// [`is_asked_to_attack`]): nothing attacks, and the turn goes on to the
/// end of combat step with no blockers asked for (508.8). Not held, it
/// attacks, nothing blocks, and it deals its 2 to the other player.
/// Asked to block the 7/7 in the other player's turn: held, it is not
/// offered as a blocker, and a block by it is taken back (509.1a-b,
/// [`is_declared_to_block`]): the 7/7 deals its damage to the creature's controller.
/// Not held, it blocks, has 7 damage marked on it and marks 2 on the
/// 7/7. Nothing else of the game has changed.
fn cant_attack_or_block((card, name, human, what, whose, yours): (Box<dyn CardBehavior>, &'static str, bool, Bound, u8, bool)) {
    let (mut registry, mut state, card) = board(card);
    let of = if yours { whose } else { 1 - whose };
    let creature = a_creature_of(&mut state, &mut registry, if human { A_HUMAN_BARRIER } else { A_BARRIER }, of);
    let aura = on_the_battlefield(&mut state, &registry, card, whose);
    state.attach(aura, creature);
    let giant = a_creature_of(&mut state, &mut registry, A_GIANT, 1 - of);
    at_the_beginning_of_combat_of(&mut state, if what == Bound::Attack { of } else { 1 - of });
    has_what_is_printed(&state, &registry, aura, oracle::printed(name));
    let mut expected = everything(&state, &registry);
    let held = !(human && name == "Bonds of Faith");
    let power = if held { 0 } else { 2 };
    assert!(expected.of(aura).attached_to == Some(creature));
    assert!(expected.of(creature).power_now == Some(power) && expected.of(creature).toughness_now == Some(6 + power));

    if what == Bound::Attack {
        let attacks = is_asked_to_attack(&mut state, &registry, &mut expected, creature, (!held, false), true);
        assert!(attacks == !held);
        nothing_has_triggered(&state, &registry, &expected);
        if attacks {
            are_declared_blockers(&mut state, &registry, &mut expected, &[]);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            expected.players[usize::from(1 - of)].life -= power;
        } else {
            combat_ends_with_no_attack(&mut state, &registry, &mut expected);
        }
    } else {
        is_declared_an_attacker(&mut state, &registry, &mut expected, giant);
        nothing_has_triggered(&state, &registry, &expected);
        is_declared_to_block(&mut state, &registry, &mut expected, (creature, giant), !held);
        nothing_has_triggered(&state, &registry, &expected);
        combat_damage_is_dealt(&mut state, &registry, &mut expected);
        if held {
            expected.players[usize::from(of)].life -= 7;
        } else {
            expected.of(creature).damage += 7;
            expected.of(giant).damage += 2;
        }
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    pacifism_keeps_the_other_players_creature_from_attacking: cant_attack_or_block((Box::new(Pacifism), "Pacifism", false, Bound::Attack, 0, false));
    pacifism_keeps_the_other_players_creature_from_blocking: cant_attack_or_block((Box::new(Pacifism), "Pacifism", false, Bound::Block, 0, false));
    pacifism_of_the_second_player_keeps_the_first_players_creature_from_attacking: cant_attack_or_block((Box::new(Pacifism), "Pacifism", false, Bound::Attack, 1, false));
    pacifism_of_the_second_player_keeps_the_first_players_creature_from_blocking: cant_attack_or_block((Box::new(Pacifism), "Pacifism", false, Bound::Block, 1, false));
    pacifism_keeps_a_human_from_attacking: cant_attack_or_block((Box::new(Pacifism), "Pacifism", true, Bound::Attack, 0, false));
    pacifism_keeps_its_controllers_own_creature_from_blocking: cant_attack_or_block((Box::new(Pacifism), "Pacifism", false, Bound::Block, 0, true));
    bonds_of_faith_keeps_a_creature_that_is_no_human_from_attacking: cant_attack_or_block((Box::new(BondsOfFaith), "Bonds of Faith", false, Bound::Attack, 0, false));
    bonds_of_faith_keeps_a_creature_that_is_no_human_from_blocking: cant_attack_or_block((Box::new(BondsOfFaith), "Bonds of Faith", false, Bound::Block, 0, false));
    bonds_of_faith_of_the_second_player_keeps_a_creature_that_is_no_human_from_attacking: cant_attack_or_block((Box::new(BondsOfFaith), "Bonds of Faith", false, Bound::Attack, 1, false));
    bonds_of_faith_lets_its_controllers_human_attack_as_a_two_eight: cant_attack_or_block((Box::new(BondsOfFaith), "Bonds of Faith", true, Bound::Attack, 0, true));
    bonds_of_faith_lets_its_controllers_human_block_as_a_two_eight: cant_attack_or_block((Box::new(BondsOfFaith), "Bonds of Faith", true, Bound::Block, 0, true));
    bonds_of_faith_lets_the_other_players_human_attack_as_a_two_eight: cant_attack_or_block((Box::new(BondsOfFaith), "Bonds of Faith", true, Bound::Attack, 0, false));
}

/// What a card's text has attack each combat.
#[derive(Clone, Copy, PartialEq)]
enum Driven {
    /// The creature the card is.
    Itself,
    /// The creature the card is with its back face up.
    ItsBackFace,
    /// The 2/2 the Aura is attached to: its controller's own (`true`),
    /// or the other player's.
    WhatItEnchants(bool),
}

/// Whether a creature is able to attack as its controller's attackers
/// are declared.
#[derive(Clone, Copy, PartialEq)]
enum Able {
    /// Untapped, and under its controller's control since before the
    /// turn began.
    Able,
    /// Tapped (CR 508.1a).
    Tapped,
    /// Come under its controller's control this turn, and without
    /// haste (302.6).
    CameThisTurn,
}

/// A card that says a creature "attacks each combat if able": the
/// creature it is, the creature its back face is, or the 2/2 the Aura
/// is attached to (`driven`), the card on the battlefield under the
/// player `whose` names, in the beginning of combat step of a turn of
/// the creature's controller; the other player controls a 0/6 with
/// reach.
///
/// The engine asks the active player for their attackers and is
/// answered none. Where the creature is able to attack it is offered
/// as one that must, the attack without it is taken back, and asked again
/// the player attacks with it (CR 508.1d, [`is_asked_to_attack`]): it is
/// tapped (508.1f), the 0/6 blocks it and its combat damage is marked
/// on that. Tapped, or come under its controller's control this turn,
/// it is not able (508.1a, 302.6), is offered neither as one that may
/// attack nor as one that must, and does not attack: the turn goes on
/// to the end of combat step with no blockers asked for (508.8).
/// Furor of the Bitten's creature is a 4/4 throughout ("gets +2/+2",
/// 613.4c). Nothing else of the game has changed.
fn attacks_each_combat_if_able((card, name, driven, able, whose): (Box<dyn CardBehavior>, &'static str, Driven, Able, u8)) {
    let (mut registry, mut state, card) = board(card);
    let of = if driven == Driven::WhatItEnchants(false) { 1 - whose } else { whose };
    let permanent = on_the_battlefield(&mut state, &registry, card, whose);
    let creature = if matches!(driven, Driven::WhatItEnchants(_)) {
        let creature = a_creature_of(&mut state, &mut registry, A_CREATURE, of);
        state.attach(permanent, creature);
        creature
    } else {
        state.get_object_mut(permanent).expect("just created").is_transformed = driven == Driven::ItsBackFace;
        permanent
    };
    let wall = a_creature_of(&mut state, &mut registry, A_BULWARK, 1 - of);
    {
        let o = state.get_object_mut(creature).expect("an object");
        o.tapped = able == Able::Tapped;
        o.summoning_sick = able == Able::CameThisTurn;
    }
    at_the_beginning_of_combat_of(&mut state, of);
    has_what_is_printed(&state, &registry, permanent, oracle::printed(name));
    let mut expected = everything(&state, &registry);
    let power = expected.of(creature).power_now.expect("a creature");
    if matches!(driven, Driven::WhatItEnchants(_)) {
        assert!(expected.of(permanent).attached_to == Some(creature));
        assert!(power == 4 && expected.of(creature).toughness_now == Some(4));
    }

    let can = able == Able::Able;
    let attacks = is_asked_to_attack(&mut state, &registry, &mut expected, creature, (can, can), false);
    assert!(attacks == can);
    nothing_has_triggered(&state, &registry, &expected);
    if attacks {
        are_declared_blockers(&mut state, &registry, &mut expected, &[(wall, creature)]);
        nothing_has_triggered(&state, &registry, &expected);
        combat_damage_is_dealt(&mut state, &registry, &mut expected);
        expected.of(wall).damage += u32::try_from(power).expect("a power of 0 or more");
    } else {
        combat_ends_with_no_attack(&mut state, &registry, &mut expected);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    bloodcrazed_neonate_attacks_though_its_controller_declares_no_attacker: attacks_each_combat_if_able((Box::new(BloodcrazedNeonate), "Bloodcrazed Neonate", Driven::Itself, Able::Able, 0));
    bloodcrazed_neonate_of_the_second_player_attacks_though_its_controller_declares_no_attacker: attacks_each_combat_if_able((Box::new(BloodcrazedNeonate), "Bloodcrazed Neonate", Driven::Itself, Able::Able, 1));
    bloodcrazed_neonate_that_is_tapped_does_not_attack: attacks_each_combat_if_able((Box::new(BloodcrazedNeonate), "Bloodcrazed Neonate", Driven::Itself, Able::Tapped, 0));
    bloodcrazed_neonate_that_came_this_turn_does_not_attack: attacks_each_combat_if_able((Box::new(BloodcrazedNeonate), "Bloodcrazed Neonate", Driven::Itself, Able::CameThisTurn, 0));
    galvanic_juggernaut_attacks_though_its_controller_declares_no_attacker: attacks_each_combat_if_able((Box::new(GalvanicJuggernaut), "Galvanic Juggernaut", Driven::Itself, Able::Able, 0));
    galvanic_juggernaut_of_the_second_player_attacks_though_its_controller_declares_no_attacker: attacks_each_combat_if_able((Box::new(GalvanicJuggernaut), "Galvanic Juggernaut", Driven::Itself, Able::Able, 1));
    galvanic_juggernaut_that_is_tapped_does_not_attack: attacks_each_combat_if_able((Box::new(GalvanicJuggernaut), "Galvanic Juggernaut", Driven::Itself, Able::Tapped, 0));
    galvanic_juggernaut_that_came_this_turn_does_not_attack: attacks_each_combat_if_able((Box::new(GalvanicJuggernaut), "Galvanic Juggernaut", Driven::Itself, Able::CameThisTurn, 0));
    bane_of_hanweir_attacks_though_its_controller_declares_no_attacker: attacks_each_combat_if_able((Box::new(HanweirWatchkeep), "Bane of Hanweir", Driven::ItsBackFace, Able::Able, 0));
    bane_of_hanweir_of_the_second_player_attacks_though_its_controller_declares_no_attacker: attacks_each_combat_if_able((Box::new(HanweirWatchkeep), "Bane of Hanweir", Driven::ItsBackFace, Able::Able, 1));
    bane_of_hanweir_that_is_tapped_does_not_attack: attacks_each_combat_if_able((Box::new(HanweirWatchkeep), "Bane of Hanweir", Driven::ItsBackFace, Able::Tapped, 0));
    bane_of_hanweir_that_came_this_turn_does_not_attack: attacks_each_combat_if_able((Box::new(HanweirWatchkeep), "Bane of Hanweir", Driven::ItsBackFace, Able::CameThisTurn, 0));
    furor_of_the_bitten_has_its_controllers_creature_attack_as_a_four_four: attacks_each_combat_if_able((Box::new(FurorOfTheBitten), "Furor of the Bitten", Driven::WhatItEnchants(true), Able::Able, 0));
    furor_of_the_bitten_of_the_second_player_has_their_creature_attack_as_a_four_four: attacks_each_combat_if_able((Box::new(FurorOfTheBitten), "Furor of the Bitten", Driven::WhatItEnchants(true), Able::Able, 1));
    furor_of_the_bitten_has_the_other_players_creature_attack_as_a_four_four: attacks_each_combat_if_able((Box::new(FurorOfTheBitten), "Furor of the Bitten", Driven::WhatItEnchants(false), Able::Able, 0));
    furor_of_the_bitten_has_no_tapped_creature_attack: attacks_each_combat_if_able((Box::new(FurorOfTheBitten), "Furor of the Bitten", Driven::WhatItEnchants(true), Able::Tapped, 0));
    furor_of_the_bitten_has_no_creature_that_came_this_turn_attack: attacks_each_combat_if_able((Box::new(FurorOfTheBitten), "Furor of the Bitten", Driven::WhatItEnchants(true), Able::CameThisTurn, 0));
}

/// The creatures on a board with Curse of the Nightly Hunt, and whose
/// turn it is.
#[derive(Clone, Copy, PartialEq)]
enum Hunted {
    /// The enchanted player's 2/2, in their turn.
    One,
    /// The enchanted player's two 2/2s, in their turn.
    Two,
    /// The enchanted player's 2/2, tapped, in their turn.
    Tapped,
    /// The enchanted player's 2/2, come under their control this
    /// turn.
    CameThisTurn,
    /// The enchanted player's 2/2 with haste, come under their control
    /// this turn.
    WithHasteCameThisTurn,
    /// The 2/2 of the Curse's controller, in their turn.
    ItsControllers,
}

/// Curse of the Nightly Hunt, "Creatures enchanted player controls
/// attack each combat if able.", on the battlefield under the other
/// player, attached to the player `cursed` names; the creatures of
/// `how` under the player whose turn it is, in their beginning of
/// combat step, and a 0/6 with reach under the defending player.
///
/// The engine asks the active player for their attackers and is
/// answered none. Each creature of the enchanted player that is able
/// to attack is offered as one that must, the attack without it is taken
/// back, and asked again the player attacks with each ([`attacks_with`], CR
/// 508.1d), a creature with haste that came this turn among them
/// (702.10b); the 0/6 blocks the first, whose 2 damage is marked on
/// it, and a second deals its 2 to the defending player. One that is
/// tapped or came this turn without haste is offered as neither and
/// does not attack (508.1a, 302.6). The creature of the Curse's own
/// controller is offered as one that may attack and not as one that
/// must, and with none declared it stays home. Where nothing attacks
/// the turn goes on to the end of combat step with no blockers asked
/// for (508.8). Nothing else of the game has changed.
fn curse_of_the_nightly_hunt((how, cursed): (Hunted, u8)) {
    let (mut registry, mut state, card) = board(Box::new(CurseOfTheNightlyHunt));
    let curse = a_curse_on(&mut state, &registry, card, cursed);
    let active = if how == Hunted::ItsControllers { 1 - cursed } else { cursed };
    let first = a_creature_of(&mut state, &mut registry, if how == Hunted::WithHasteCameThisTurn { A_RUNNER } else { A_CREATURE }, active);
    let second = if how == Hunted::Two { Some(a_creature_of(&mut state, &mut registry, A_CREATURE, active)) } else { None };
    let wall = a_creature_of(&mut state, &mut registry, A_BULWARK, 1 - active);
    {
        let o = state.get_object_mut(first).expect("just created");
        o.tapped = how == Hunted::Tapped;
        o.summoning_sick = matches!(how, Hunted::CameThisTurn | Hunted::WithHasteCameThisTurn);
    }
    at_the_beginning_of_combat_of(&mut state, active);
    has_what_is_printed(&state, &registry, curse, oracle::printed("Curse of the Nightly Hunt"));
    let mut expected = everything(&state, &registry);
    assert!(expected.of(curse).attached_to_player == Some(PlayerId(cursed)) && expected.of(curse).controller == PlayerId(1 - cursed));

    let may = !matches!(how, Hunted::Tapped | Hunted::CameThisTurn);
    let must = may && how != Hunted::ItsControllers;
    the_step_ends(&mut state, &registry, Step::DeclareAttackers);
    assert!(the_attack_offered(&state, &registry, first) == (may, must));
    if let Some(second) = second {
        assert!(the_attack_offered(&state, &registry, second) == (true, true));
    }
    attacks_with(&mut state, &registry, &[]);
    to_the_next_decision(&mut state, &registry);
    assert!(is_attacking(&state, first) == must && !is_attacking(&state, wall));
    expected.step = Step::DeclareAttackers;
    expected.of(first).tapped = how == Hunted::Tapped || must;
    if let Some(second) = second {
        assert!(is_attacking(&state, second));
        expected.of(second).tapped = true;
    }
    nothing_has_triggered(&state, &registry, &expected);

    if must {
        are_declared_blockers(&mut state, &registry, &mut expected, &[(wall, first)]);
        nothing_has_triggered(&state, &registry, &expected);
        combat_damage_is_dealt(&mut state, &registry, &mut expected);
        expected.of(wall).damage += 2;
        if second.is_some() {
            expected.players[usize::from(1 - active)].life -= 2;
        }
    } else {
        combat_ends_with_no_attack(&mut state, &registry, &mut expected);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    curse_of_the_nightly_hunt_has_the_enchanted_players_creature_attack: curse_of_the_nightly_hunt((Hunted::One, 1));
    curse_of_the_nightly_hunt_on_the_first_player_has_their_creature_attack: curse_of_the_nightly_hunt((Hunted::One, 0));
    curse_of_the_nightly_hunt_has_both_of_the_enchanted_players_creatures_attack: curse_of_the_nightly_hunt((Hunted::Two, 1));
    curse_of_the_nightly_hunt_has_no_tapped_creature_attack: curse_of_the_nightly_hunt((Hunted::Tapped, 1));
    curse_of_the_nightly_hunt_has_no_creature_that_came_this_turn_attack: curse_of_the_nightly_hunt((Hunted::CameThisTurn, 1));
    curse_of_the_nightly_hunt_has_a_creature_with_haste_that_came_this_turn_attack: curse_of_the_nightly_hunt((Hunted::WithHasteCameThisTurn, 1));
    curse_of_the_nightly_hunt_does_not_have_its_controllers_creature_attack: curse_of_the_nightly_hunt((Hunted::ItsControllers, 1));
}

/// Which creature attacks on a board with Kruin Outlaw.
#[derive(Clone, Copy, PartialEq)]
enum Pack {
    /// Terror of Kruin Pass itself, the card's back face: a Werewolf.
    TheTerror,
    /// Another Werewolf of its controller's, a 2/2.
    AnotherWerewolfOfYours,
    /// A 2/2 of its controller's that is no Werewolf.
    ACreatureOfYoursThatIsNoWerewolf,
    /// The other player's Werewolf, a 2/2, attacking the Terror's
    /// controller.
    TheOtherPlayersWerewolf,
    /// Kruin Outlaw, the card with its front face up: a Werewolf too,
    /// and its text says nothing of menace.
    TheFrontFace,
}

/// Kruin Outlaw on the battlefield under the player `whose` names,
/// its back face up, "Werewolves you control have menace." (Terror of
/// Kruin Pass), unless the row is of the front face. The creature of
/// `who` attacks in its controller's turn, and the defending player,
/// who controls two 0/7 creatures, declares `blockers` of them as
/// blocking it.
///
/// A Werewolf of the Terror's controller, the Terror among them, has
/// menace, and the engine's offer says it can't be blocked by fewer
/// than two creatures (CR 702.111b). One blocker declared is taken back
/// (509.1b, [`blocks_with`]) and the attacker is unblocked; two block it.
/// A creature that is no Werewolf, the other player's Werewolf, and the Outlaw with its
/// front face up have no menace, and one creature blocks each.
///
/// Combat damage is dealt, in two steps where the attacker has first
/// strike or double strike (510.4): the attacker's power, twice over
/// for the Terror's double strike (702.4b), to the defending player
/// where it is unblocked, and marked on the one blocker where it has
/// one. Where it has two the engine asks its controller in each step how
/// it is divided, any of it to the first (510.1c), who is assigned 1 and
/// the second the rest, never lethal to a 0/7. Nothing else of the game
/// has changed.
fn terror_of_kruin_pass((who, blockers, whose): (Pack, usize, u8)) {
    let (mut registry, mut state, card) = board(Box::new(KruinOutlaw));
    let outlaw = on_the_battlefield(&mut state, &registry, card, whose);
    state.get_object_mut(outlaw).expect("just created").is_transformed = who != Pack::TheFrontFace;
    let active = if who == Pack::TheOtherPlayersWerewolf { 1 - whose } else { whose };
    let attacker = match who {
        Pack::TheTerror | Pack::TheFrontFace => outlaw,
        Pack::AnotherWerewolfOfYours | Pack::TheOtherPlayersWerewolf => a_creature_of(&mut state, &mut registry, A_WEREWOLF, active),
        Pack::ACreatureOfYoursThatIsNoWerewolf => a_creature_of(&mut state, &mut registry, A_CREATURE, active),
    };
    let walls = [a_creature_of(&mut state, &mut registry, A_BASTION, 1 - active), a_creature_of(&mut state, &mut registry, A_BASTION, 1 - active)];
    at_the_beginning_of_combat_of(&mut state, active);
    has_what_is_printed(&state, &registry, outlaw, oracle::printed(if who == Pack::TheFrontFace { "Kruin Outlaw" } else { "Terror of Kruin Pass" }));
    let menace = matches!(who, Pack::TheTerror | Pack::AnotherWerewolfOfYours);
    assert!(state.has_keyword(attacker, Keyword::Menace, &registry) == menace);
    let mut expected = everything(&state, &registry);
    let power = expected.of(attacker).power_now.expect("a creature");

    is_declared_an_attacker(&mut state, &registry, &mut expected, attacker);
    nothing_has_triggered(&state, &registry, &expected);

    the_step_ends(&mut state, &registry, Step::DeclareBlockers);
    for wall in walls {
        assert!(the_block_offered(&state, &registry, wall, attacker) == (true, if menace { 2 } else { 1 }));
    }
    let blocked = !menace || blockers == 2;
    let declared = [(walls[0], attacker), (walls[1], attacker)];
    blocks_with(&mut state, &registry, &declared[..blockers]);
    to_the_next_decision(&mut state, &registry);
    for (k, wall) in walls.iter().enumerate() {
        assert!(is_blocking(&state, *wall, attacker) == (blocked && k < blockers));
    }
    expected.step = Step::DeclareBlockers;
    nothing_has_triggered(&state, &registry, &expected);

    // A second combat damage step, for the creatures that did not deal
    // theirs in the first and for double strike (CR 510.4).
    let steps = if matches!(who, Pack::TheTerror | Pack::TheFrontFace) { 2 } else { 1 };
    let all = u32::try_from(power).expect("a power of 0 or more");
    for step in 0..steps {
        the_step_ends(&mut state, &registry, Step::CombatDamage);
        if blocked && blockers == 2 {
            is_assigned(&mut state, &registry, attacker, walls[0], Asked { least: 0, most: all, lethal: 7 - step, assigns: 1 });
        }
        to_the_next_decision(&mut state, &registry);
    }
    expected.step = Step::CombatDamage;
    let dealt = if who == Pack::TheTerror { 2 * power } else { power };
    if blocked {
        let to_the_first = if blockers == 2 { steps } else { u32::try_from(dealt).expect("a power of 0 or more") };
        expected.of(walls[0]).damage += to_the_first;
        expected.of(walls[1]).damage += u32::try_from(dealt).expect("a power of 0 or more") - to_the_first;
    } else {
        expected.players[usize::from(1 - active)].life -= dealt;
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    terror_of_kruin_pass_is_not_blocked_by_one_creature: terror_of_kruin_pass((Pack::TheTerror, 1, 0));
    terror_of_kruin_pass_of_the_second_player_is_not_blocked_by_one_creature: terror_of_kruin_pass((Pack::TheTerror, 1, 1));
    terror_of_kruin_pass_is_blocked_by_two_creatures: terror_of_kruin_pass((Pack::TheTerror, 2, 0));
    terror_of_kruin_pass_gives_another_werewolf_of_its_controllers_menace_and_one_creature_does_not_block_it: terror_of_kruin_pass((Pack::AnotherWerewolfOfYours, 1, 0));
    terror_of_kruin_pass_gives_another_werewolf_of_its_controllers_menace_and_two_creatures_block_it: terror_of_kruin_pass((Pack::AnotherWerewolfOfYours, 2, 0));
    terror_of_kruin_pass_gives_a_creature_that_is_no_werewolf_no_menace: terror_of_kruin_pass((Pack::ACreatureOfYoursThatIsNoWerewolf, 1, 0));
    terror_of_kruin_pass_gives_the_other_players_werewolf_no_menace: terror_of_kruin_pass((Pack::TheOtherPlayersWerewolf, 1, 0));
    kruin_outlaw_with_its_front_face_up_has_no_menace: terror_of_kruin_pass((Pack::TheFrontFace, 1, 0));
}

/// A 5/5 creature card with trample that prints nothing else.
const A_TRAMPLER: Plain = Plain { name: "Plain Trampler", power: Some(5), toughness: Some(5), keywords: &[Keyword::Trample], ..A_CREATURE };
/// A 2/6 creature card with reach that prints nothing else.
const A_SENTRY: Plain = Plain { name: "Plain Sentry", toughness: Some(6), keywords: &[Keyword::Reach], ..A_CREATURE };

/// The same ([`is_declared_an_attacker`]) of several attackers
/// declared at once.
fn are_declared_attackers(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, attackers: &[ObjectId]) {
    the_step_ends(state, registry, Step::DeclareAttackers);
    attacks_with(state, registry, attackers);
    to_the_next_decision(state, registry);
    expected.step = Step::DeclareAttackers;
    for attacker in attackers {
        assert!(is_attacking(state, *attacker));
        expected.of(*attacker).tapped = true;
    }
}

/// The combat damage step of the creatures with first strike has
/// ended with each player's pass, and a second combat damage step
/// begins with the damage of the others dealt (CR 510.4), the engine
/// come to its next decision after it.
fn the_rest_of_the_combat_damage_is_dealt(state: &mut GameState, registry: &CardRegistry) {
    the_step_ends(state, registry, Step::CombatDamage);
    to_the_next_decision(state, registry);
}

/// How the creature Inquisitor's Flail equips meets combat.
#[derive(Clone, Copy, PartialEq)]
enum Flail {
    /// A 2/2, it attacks and nothing blocks it.
    IsNotBlocked,
    /// A 2/2, it attacks the defending player's planeswalker.
    AttacksAPlaneswalker,
    /// A 2/2, it attacks and a 0/6 blocks it.
    IsBlockedByAZeroSix,
    /// A 2/2, it attacks and a 1/1 blocks it.
    IsBlockedByAOneOne,
    /// A 0/6, it blocks a 2/2 that attacks.
    BlocksATwoTwo,
    /// The Flail is attached to nothing, and its controller's 2/2
    /// attacks.
    IsNotAttached,
    /// A 2/2, it attacks beside another 2/2 of its controller's.
    BesideAnotherAttacker,
    /// A 2/2 with two Flails attached, it attacks and nothing blocks
    /// it.
    TwiceOver,
    /// A 5/5 with trample, it attacks and a 2/2 blocks it.
    Tramples,
    /// A 2/6, it blocks Ashmouth Hound.
    BlocksTheHound,
}

/// Inquisitor's Flail, "If equipped creature would deal combat damage,
/// it deals double that damage instead." and "If another creature
/// would deal combat damage to equipped creature, it deals double that
/// damage to equipped creature instead.", on the battlefield under the
/// player `whose` names and attached to a creature of theirs, which
/// meets combat as `how` says.
///
/// The combat damage it deals is twice its power: to the defending
/// player, off a planeswalker's loyalty, and marked on its blocker.
/// The combat damage dealt to it is twice the power of what deals it:
/// a 1/1 that blocks a 2/2 with the Flail destroys it, and is
/// destroyed. Another attacker beside it deals its own power, and a
/// Flail attached to nothing doubles nothing (CR 301.5). Two Flails on
/// one creature double the damage twice (614.5: each once). The
/// damage of an attacker with trample is divided first, lethal damage
/// to its blocker by its power as it is (702.19b), and each part is
/// then doubled. Damage that is not combat damage is not doubled:
/// Ashmouth Hound's 1 to the creature that blocks it is 1, and its 2
/// in combat is 4. Nothing else of the game has changed.
fn inquisitors_flail((how, whose): (Flail, u8)) {
    let (mut registry, mut state, card) = board(Box::new(InquisitorsFlail));
    let flail = on_the_battlefield(&mut state, &registry, card, whose);
    let bearer = a_creature_of(&mut state, &mut registry, match how {
        Flail::Tramples => A_TRAMPLER,
        Flail::BlocksATwoTwo => A_BARRIER,
        Flail::BlocksTheHound => A_STOUT_CREATURE,
        _ => A_CREATURE,
    }, whose);
    if how != Flail::IsNotAttached {
        state.attach(flail, bearer);
    }
    if how == Flail::TwiceOver {
        let second = on_the_battlefield(&mut state, &registry, card, whose);
        state.attach(second, bearer);
    }
    let blocks = how == Flail::BlocksATwoTwo || how == Flail::BlocksTheHound;
    let active = if blocks { 1 - whose } else { whose };
    let them = 1 - whose;
    has_what_is_printed(&state, &registry, flail, oracle::printed("Inquisitor's Flail"));

    match how {
        Flail::IsNotBlocked | Flail::AttacksAPlaneswalker | Flail::IsBlockedByAZeroSix | Flail::IsNotAttached | Flail::TwiceOver => {
            let defence = a_defence(&mut state, &mut registry, them);
            at_the_beginning_of_combat_of(&mut state, active);
            let mut expected = everything(&state, &registry);
            let attack = match how {
                Flail::AttacksAPlaneswalker => Attack::AtAPlaneswalker,
                Flail::IsBlockedByAZeroSix => Attack::Blocked,
                _ => Attack::Unblocked,
            };
            let dealt = match how {
                Flail::IsNotAttached => 2,
                Flail::TwiceOver => 8,
                _ => 4,
            };
            attacks(&mut state, &registry, &mut expected, attack, (bearer, dealt), defence);
            nothing_has_triggered(&state, &registry, &expected);
        }
        Flail::BesideAnotherAttacker => {
            let other = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
            at_the_beginning_of_combat_of(&mut state, active);
            let mut expected = everything(&state, &registry);
            are_declared_attackers(&mut state, &registry, &mut expected, &[bearer, other]);
            nothing_has_triggered(&state, &registry, &expected);
            are_declared_blockers(&mut state, &registry, &mut expected, &[]);
            nothing_has_triggered(&state, &registry, &expected);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            expected.players[usize::from(them)].life -= 4 + 2;
            nothing_has_triggered(&state, &registry, &expected);
        }
        Flail::IsBlockedByAOneOne => {
            let whelp = a_creature_of(&mut state, &mut registry, A_WHELP, them);
            at_the_beginning_of_combat_of(&mut state, active);
            let mut expected = everything(&state, &registry);
            is_declared_an_attacker(&mut state, &registry, &mut expected, bearer);
            are_declared_blockers(&mut state, &registry, &mut expected, &[(whelp, bearer)]);
            nothing_has_triggered(&state, &registry, &expected);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            // The 1/1's 1 is 2 to a 2/2, and the 2/2's 2 is 4 to it.
            expected.is_buried(bearer, whose);
            expected.is_buried(whelp, them);
            expected.a_creature_died = true;
            expected.of(flail).attached_to = None;
            nothing_has_triggered(&state, &registry, &expected);
        }
        Flail::BlocksATwoTwo => {
            let attacker = a_creature_of(&mut state, &mut registry, A_CREATURE, them);
            at_the_beginning_of_combat_of(&mut state, active);
            let mut expected = everything(&state, &registry);
            is_declared_an_attacker(&mut state, &registry, &mut expected, attacker);
            are_declared_blockers(&mut state, &registry, &mut expected, &[(bearer, attacker)]);
            nothing_has_triggered(&state, &registry, &expected);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            expected.of(bearer).damage = 4;
            nothing_has_triggered(&state, &registry, &expected);
        }
        Flail::Tramples => {
            let blocker = a_creature_of(&mut state, &mut registry, A_CREATURE, them);
            at_the_beginning_of_combat_of(&mut state, active);
            let mut expected = everything(&state, &registry);
            is_declared_an_attacker(&mut state, &registry, &mut expected, bearer);
            are_declared_blockers(&mut state, &registry, &mut expected, &[(blocker, bearer)]);
            nothing_has_triggered(&state, &registry, &expected);
            // The engine asks how the 5 is divided: lethal damage to
            // the 2/2 is 2, and no more than that is assigned it.
            the_step_ends(&mut state, &registry, Step::CombatDamage);
            the_damage_is_divided(&mut state, &registry, bearer, Some(0));
            to_the_next_decision(&mut state, &registry);
            expected.step = Step::CombatDamage;
            // 2 and 3, doubled to 4 and 6; and the 2/2's 2 to the
            // equipped creature is 4.
            expected.is_buried(blocker, them);
            expected.a_creature_died = true;
            expected.players[usize::from(them)].life -= 6;
            expected.of(bearer).damage = 4;
            nothing_has_triggered(&state, &registry, &expected);
        }
        Flail::BlocksTheHound => {
            let hound_card = registry.the_card(Box::new(AshmouthHound));
            let hound = on_the_battlefield(&mut state, &registry, hound_card, them);
            at_the_beginning_of_combat_of(&mut state, active);
            let mut expected = everything(&state, &registry);
            is_declared_an_attacker(&mut state, &registry, &mut expected, hound);
            nothing_has_triggered(&state, &registry, &expected);
            are_declared_blockers(&mut state, &registry, &mut expected, &[(bearer, hound)]);
            its_trigger_waits(&state, &registry, hound, &mut expected);
            its_trigger_resolves(&mut state, &registry, hound, None);
            // "This creature deals 1 damage to that creature": no
            // combat damage, and 1.
            expected.of(bearer).damage = 1;
            nothing_has_triggered(&state, &registry, &expected);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            // The Hound's 2 is 4 beside that 1, and the 2/6's 2 is 4
            // to the Hound, a 2/1.
            expected.of(bearer).damage = 5;
            expected.is_buried(hound, them);
            expected.a_creature_died = true;
            nothing_has_triggered(&state, &registry, &expected);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    inquisitors_flail_doubles_the_combat_damage_the_equipped_creature_deals_to_a_player: inquisitors_flail((Flail::IsNotBlocked, 0));
    inquisitors_flail_of_the_second_player_doubles_the_combat_damage_dealt_to_the_first: inquisitors_flail((Flail::IsNotBlocked, 1));
    inquisitors_flail_doubles_the_combat_damage_the_equipped_creature_deals_to_a_planeswalker: inquisitors_flail((Flail::AttacksAPlaneswalker, 0));
    inquisitors_flail_doubles_the_combat_damage_the_equipped_creature_deals_to_its_blocker: inquisitors_flail((Flail::IsBlockedByAZeroSix, 0));
    inquisitors_flail_doubles_the_combat_damage_a_creature_deals_to_the_equipped_creature: inquisitors_flail((Flail::BlocksATwoTwo, 0));
    inquisitors_flail_of_the_second_player_doubles_the_combat_damage_dealt_to_the_equipped_creature: inquisitors_flail((Flail::BlocksATwoTwo, 1));
    inquisitors_flail_doubles_the_damage_each_way_and_a_one_one_destroys_the_equipped_two_two: inquisitors_flail((Flail::IsBlockedByAOneOne, 0));
    inquisitors_flail_attached_to_nothing_doubles_nothing: inquisitors_flail((Flail::IsNotAttached, 0));
    inquisitors_flail_does_not_double_the_damage_of_another_attacker: inquisitors_flail((Flail::BesideAnotherAttacker, 0));
    inquisitors_flail_twice_over_deals_four_times_the_damage: inquisitors_flail((Flail::TwiceOver, 0));
    inquisitors_flail_doubles_the_damage_of_a_trampler_after_it_is_divided: inquisitors_flail((Flail::Tramples, 0));
    inquisitors_flail_does_not_double_damage_that_is_not_combat_damage: inquisitors_flail((Flail::BlocksTheHound, 0));
}

/// Which creature attacks on a board with Instigator Gang.
#[derive(Clone, Copy, PartialEq)]
enum Gang {
    /// The Gang itself.
    Itself,
    /// Another creature of its controller's, a 2/2.
    AnotherCreatureOfYours,
    /// The other player's 2/2, attacking the Gang's controller.
    TheOtherPlayersCreature,
}

/// Instigator Gang, "Attacking creatures you control get +1/+0.", or
/// with its back face up Wildblood Pack, "Attacking creatures you
/// control get +3/+0.", on the battlefield under the player `whose`
/// names beside a 2/2 of theirs that stays at home. The creature of
/// `who` attacks in its controller's turn, and nothing blocks it.
///
/// From the moment it is declared an attacker a creature of the
/// Gang's controller, the Gang among them, has that much more power
/// (CR 613.4c) and deals that much more combat damage to the defending
/// player. The creature at home has its own power throughout, and so
/// does the other player's attacker. As the end of combat step ends
/// the creature is removed from combat (511.3), and in the postcombat
/// main phase its power is its own again. Nothing else of the game has
/// changed.
fn gives_its_controllers_attackers_power((name, who, whose): (&'static str, Gang, u8)) {
    let (mut registry, mut state, card) = board(Box::new(InstigatorGang));
    let gang = on_the_battlefield(&mut state, &registry, card, whose);
    let on_its_back = name == "Wildblood Pack";
    state.get_object_mut(gang).expect("just created").is_transformed = on_its_back;
    let active = if who == Gang::TheOtherPlayersCreature { 1 - whose } else { whose };
    let at_home = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let attacker = if who == Gang::Itself { gang } else { a_creature_of(&mut state, &mut registry, A_CREATURE, active) };
    at_the_beginning_of_combat_of(&mut state, active);
    has_what_is_printed(&state, &registry, gang, oracle::printed(name));
    let mut expected = everything(&state, &registry);
    let power = expected.of(attacker).power_now.expect("a creature");
    assert!(expected.of(at_home).power_now == Some(2));
    let more = match who {
        Gang::TheOtherPlayersCreature => 0,
        _ if on_its_back => 3,
        _ => 1,
    };

    is_declared_an_attacker(&mut state, &registry, &mut expected, attacker);
    expected.of(attacker).power_now = Some(power + more);
    nothing_has_triggered(&state, &registry, &expected);
    are_declared_blockers(&mut state, &registry, &mut expected, &[]);
    nothing_has_triggered(&state, &registry, &expected);
    combat_damage_is_dealt(&mut state, &registry, &mut expected);
    expected.players[usize::from(1 - active)].life -= power + more;
    nothing_has_triggered(&state, &registry, &expected);

    the_step_ends(&mut state, &registry, Step::EndCombat);
    to_the_next_decision(&mut state, &registry);
    expected.step = Step::EndCombat;
    nothing_has_triggered(&state, &registry, &expected);
    the_step_ends(&mut state, &registry, Step::PostcombatMain);
    to_the_next_decision(&mut state, &registry);
    expected.step = Step::PostcombatMain;
    expected.of(attacker).power_now = Some(power);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    instigator_gang_gives_an_attacking_creature_of_its_controllers_one_power: gives_its_controllers_attackers_power(("Instigator Gang", Gang::AnotherCreatureOfYours, 0));
    instigator_gang_of_the_second_player_gives_their_attacking_creature_one_power: gives_its_controllers_attackers_power(("Instigator Gang", Gang::AnotherCreatureOfYours, 1));
    instigator_gang_that_attacks_has_one_power_more: gives_its_controllers_attackers_power(("Instigator Gang", Gang::Itself, 0));
    instigator_gang_gives_the_other_players_attacking_creature_nothing: gives_its_controllers_attackers_power(("Instigator Gang", Gang::TheOtherPlayersCreature, 0));
    wildblood_pack_gives_an_attacking_creature_of_its_controllers_three_power: gives_its_controllers_attackers_power(("Wildblood Pack", Gang::AnotherCreatureOfYours, 0));
    wildblood_pack_of_the_second_player_gives_their_attacking_creature_three_power: gives_its_controllers_attackers_power(("Wildblood Pack", Gang::AnotherCreatureOfYours, 1));
    wildblood_pack_that_attacks_has_three_power_more: gives_its_controllers_attackers_power(("Wildblood Pack", Gang::Itself, 0));
    wildblood_pack_gives_the_other_players_attacking_creature_nothing: gives_its_controllers_attackers_power(("Wildblood Pack", Gang::TheOtherPlayersCreature, 0));
}

/// How the creature Ghostly Possession enchants meets combat.
#[derive(Clone, Copy, PartialEq)]
enum Possessed {
    /// It attacks and nothing blocks it.
    IsNotBlocked,
    /// It attacks and a 2/6 with reach blocks it.
    IsBlocked,
    /// It blocks a 2/2 that attacks.
    Blocks,
    /// It attacks beside another 2/2 of its controller's, and nothing
    /// blocks either.
    BesideAnotherAttacker,
    /// It blocks Ashmouth Hound.
    BlocksTheHound,
}

/// Ghostly Possession, "Enchanted creature has flying." and "Prevent
/// all combat damage that would be dealt to and dealt by enchanted
/// creature.", on the battlefield under the player `by` names and
/// attached to a 2/2 of the player `whose` names, which meets combat
/// as `how` says.
///
/// The creature has flying. The combat damage it would deal, to a
/// player or to a creature, and the combat damage a creature would
/// deal to it are not dealt (CR 615.6): no life is lost and no damage
/// is marked, whoever controls the Aura. Another attacker beside it
/// deals its own. Damage that is not combat damage is dealt: Ashmouth
/// Hound's 1 to the creature that blocks it is marked on the enchanted
/// creature, and the Hound's 2 in combat is not. Nothing else of the
/// game has changed.
fn ghostly_possession((how, whose, by): (Possessed, u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GhostlyPossession));
    let enchanted = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let aura = on_the_battlefield(&mut state, &registry, card, by);
    state.attach(aura, enchanted);
    let them = 1 - whose;
    let blocks = how == Possessed::Blocks || how == Possessed::BlocksTheHound;
    let active = if blocks { them } else { whose };
    has_what_is_printed(&state, &registry, aura, oracle::printed("Ghostly Possession"));
    assert!(state.has_keyword(enchanted, Keyword::Flying, &registry));

    match how {
        Possessed::IsNotBlocked | Possessed::IsBlocked => {
            let sentry = a_creature_of(&mut state, &mut registry, A_SENTRY, them);
            at_the_beginning_of_combat_of(&mut state, active);
            let mut expected = everything(&state, &registry);
            is_declared_an_attacker(&mut state, &registry, &mut expected, enchanted);
            let blocked = [(sentry, enchanted)];
            are_declared_blockers(&mut state, &registry, &mut expected, if how == Possessed::IsBlocked { &blocked[..] } else { &blocked[..0] });
            nothing_has_triggered(&state, &registry, &expected);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            nothing_has_triggered(&state, &registry, &expected);
        }
        Possessed::Blocks => {
            let attacker = a_creature_of(&mut state, &mut registry, A_CREATURE, them);
            at_the_beginning_of_combat_of(&mut state, active);
            let mut expected = everything(&state, &registry);
            is_declared_an_attacker(&mut state, &registry, &mut expected, attacker);
            are_declared_blockers(&mut state, &registry, &mut expected, &[(enchanted, attacker)]);
            nothing_has_triggered(&state, &registry, &expected);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            nothing_has_triggered(&state, &registry, &expected);
        }
        Possessed::BesideAnotherAttacker => {
            let other = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
            at_the_beginning_of_combat_of(&mut state, active);
            let mut expected = everything(&state, &registry);
            are_declared_attackers(&mut state, &registry, &mut expected, &[enchanted, other]);
            are_declared_blockers(&mut state, &registry, &mut expected, &[]);
            nothing_has_triggered(&state, &registry, &expected);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            expected.players[usize::from(them)].life -= 2;
            nothing_has_triggered(&state, &registry, &expected);
        }
        Possessed::BlocksTheHound => {
            let hound_card = registry.the_card(Box::new(AshmouthHound));
            let hound = on_the_battlefield(&mut state, &registry, hound_card, them);
            at_the_beginning_of_combat_of(&mut state, active);
            let mut expected = everything(&state, &registry);
            is_declared_an_attacker(&mut state, &registry, &mut expected, hound);
            are_declared_blockers(&mut state, &registry, &mut expected, &[(enchanted, hound)]);
            its_trigger_waits(&state, &registry, hound, &mut expected);
            its_trigger_resolves(&mut state, &registry, hound, None);
            expected.of(enchanted).damage = 1;
            nothing_has_triggered(&state, &registry, &expected);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            nothing_has_triggered(&state, &registry, &expected);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    ghostly_possession_prevents_the_combat_damage_the_enchanted_creature_would_deal_to_a_player: ghostly_possession((Possessed::IsNotBlocked, 0, 0));
    ghostly_possession_of_the_second_player_prevents_the_combat_damage_their_creature_would_deal: ghostly_possession((Possessed::IsNotBlocked, 1, 1));
    ghostly_possession_on_the_other_players_creature_prevents_its_combat_damage: ghostly_possession((Possessed::IsNotBlocked, 0, 1));
    ghostly_possession_prevents_the_combat_damage_dealt_by_and_to_the_enchanted_attacker: ghostly_possession((Possessed::IsBlocked, 0, 0));
    ghostly_possession_prevents_the_combat_damage_dealt_by_and_to_the_enchanted_blocker: ghostly_possession((Possessed::Blocks, 0, 0));
    ghostly_possession_does_not_prevent_the_combat_damage_of_another_attacker: ghostly_possession((Possessed::BesideAnotherAttacker, 0, 0));
    ghostly_possession_does_not_prevent_damage_that_is_not_combat_damage: ghostly_possession((Possessed::BlocksTheHound, 0, 0));
}

/// Which creature attacks on a board with Undead Alchemist.
#[derive(Clone, Copy, PartialEq)]
enum Alchemy {
    /// The Alchemist, a 4/2 Zombie, and nothing blocks it.
    Itself,
    /// Another Zombie of its controller's, a 2/2, unblocked.
    AnotherZombieOfYours,
    /// A 2/2 of its controller's that is no Zombie, unblocked.
    ACreatureOfYoursThatIsNoZombie,
    /// The other player's Zombie, a 2/2, attacking the Alchemist's
    /// controller, unblocked.
    TheOtherPlayersZombie,
    /// The Alchemist, and a 0/6 with reach blocks it.
    IsBlocked,
    /// The Alchemist, at the defending player's planeswalker.
    AttacksAPlaneswalker,
    /// The Alchemist, beside a second Alchemist of its controller's
    /// that stays at home.
    TwoOfThem,
    /// The Alchemist, the defending player controlling an Alchemist of
    /// their own that stays out of the combat.
    BothPlayersHaveOne,
}

/// Undead Alchemist, "If a Zombie you control would deal combat damage
/// to a player, instead that player mills that many cards." and
/// "Whenever a creature card is put into an opponent's graveyard from
/// their library, exile that card and create a 2/2 black Zombie
/// creature token.", on the battlefield under the player `whose`
/// names. The defending player's library is `library`, top first, a
/// creature card where it says `true` and a sorcery card where not;
/// the attacking player's is one creature card. The creature of `how`
/// attacks and combat damage is dealt.
///
/// A Zombie of the Alchemist's controller, the Alchemist among them,
/// deals no damage to the player it is not blocked from: that player
/// loses no life, and the top cards of their library, as many as the
/// damage would have been or all of it where there are fewer (CR
/// 701.17b), are in their graveyard in that order. Two Alchemists
/// replace the damage once between them (614.5). For each creature
/// card among those milled the ability of each Alchemist that player's
/// opponent controls is on the stack with no target, two of them, of
/// two Alchemists or of one for two cards, in the order their controller
/// is asked for (603.3b); each player passes for each, and they resolve: the card is exiled,
/// and for each ability its controller has a new 2/2 black Zombie
/// creature token, the card already gone or not. The defending
/// player's own Alchemist does not trigger: the graveyard is no
/// opponent's of its controller.
///
/// A creature that is no Zombie and the other player's Zombie deal
/// their damage to the player. The Alchemist's damage to the creature
/// that blocks it and to a planeswalker is dealt: neither is a player.
/// Nothing else of the game has changed.
fn undead_alchemist((how, library, whose): (Alchemy, &'static [bool], u8)) {
    let (mut registry, mut state, card) = board(Box::new(UndeadAlchemist));
    let alchemist = on_the_battlefield(&mut state, &registry, card, whose);
    let active = if how == Alchemy::TheOtherPlayersZombie { 1 - whose } else { whose };
    let defender = 1 - active;
    let attacker = match how {
        Alchemy::AnotherZombieOfYours | Alchemy::TheOtherPlayersZombie => a_creature_of(&mut state, &mut registry, A_ZOMBIE, active),
        Alchemy::ACreatureOfYoursThatIsNoZombie => a_creature_of(&mut state, &mut registry, A_CREATURE, active),
        _ => alchemist,
    };
    let second = match how {
        Alchemy::TwoOfThem => on_the_battlefield(&mut state, &registry, card, whose),
        Alchemy::BothPlayersHaveOne => on_the_battlefield(&mut state, &registry, card, 1 - whose),
        _ => alchemist,
    };
    let defence = a_defence(&mut state, &mut registry, defender);
    let in_a_library = |state: &mut GameState, registry: &mut CardRegistry, creature: bool, who: u8| {
        let id = a_card_of(state, registry, if creature { A_CREATURE } else { A_SORCERY_CARD }, who, Zone::Library);
        if who == 0 {
            state.players[0].library_order.push(id);
        } else {
            state.players[1].library_order.push(id);
        }
        id
    };
    let mut cards = [alchemist; 6];
    for (slot, creature) in cards.iter_mut().zip(library) {
        *slot = in_a_library(&mut state, &mut registry, *creature, defender);
    }
    let last = in_a_library(&mut state, &mut registry, true, active);
    at_the_beginning_of_combat_of(&mut state, active);
    has_what_is_printed(&state, &registry, alchemist, oracle::printed("Undead Alchemist"));
    let mut expected = everything(&state, &registry);

    let replaced = matches!(how, Alchemy::Itself | Alchemy::AnotherZombieOfYours | Alchemy::TwoOfThem | Alchemy::BothPlayersHaveOne);
    let power: usize = if attacker == alchemist { 4 } else { 2 };
    let attack = match how {
        Alchemy::IsBlocked => Attack::Blocked,
        Alchemy::AttacksAPlaneswalker => Attack::AtAPlaneswalker,
        _ => Attack::Unblocked,
    };
    let dealt = if replaced { 0 } else { i32::try_from(power).expect("a few") };
    attacks(&mut state, &registry, &mut expected, attack, (attacker, dealt), defence);
    if !replaced {
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    }

    let milled = library.len().min(power);
    for _ in 0..milled {
        expected.takes_the_top_card(defender, Zone::Graveyard);
    }
    let creatures = library[..milled].iter().filter(|creature| **creature).count();
    let triggers = if how == Alchemy::TwoOfThem { 2 * creatures } else { creatures };
    if triggers > 1 {
        // Two abilities triggered at once, of two permanents or of one for
        // two cards: their controller is asked which goes on the stack
        // first (CR 603.3b), and answers the first Alchemist's, or the one
        // for the first card.
        assert!(triggers == 2 && state.stack.is_empty());
        assert!(matches!(&state.awaiting_action, Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTriggerOrder { options, .. }, .. })
            if *player == PlayerId(whose) && options.len() == 2));
        expected.asked = true;
        assert!(the_same(&everything(&state, &registry), &expected));
        expected.asked = false;
        let first = Action::ResolveChoice { choice: ResolvedChoice::ChosenIndex(0, String::new()) };
        play(&mut state, &registry, &first);
        std::mem::forget(first);
        to_the_next_decision(&mut state, &registry);
    }
    assert!(state.stack.len() == triggers && state.awaiting_action.is_none() && state.priority_player == Some(PlayerId(active)));
    for entry in &state.stack {
        match entry {
            StackEntry::Trigger(trigger) => {
                assert!(trigger.source.id == alchemist || (how == Alchemy::TwoOfThem && trigger.source.id == second));
                assert!(trigger.source.chosen_targets.is_empty());
            }
            _ => panic!("a trigger is on the stack"),
        }
    }
    expected.stack = triggers;
    assert!(the_same(&everything(&state, &registry), &expected));
    expected.stack = 0;
    for left in (0..triggers).rev() {
        play(&mut state, &registry, &Action::PassPriority);
        assert!(state.priority_player == Some(PlayerId(defender)) && state.stack.len() == left + 1);
        play(&mut state, &registry, &Action::PassPriority);
        to_the_next_decision(&mut state, &registry);
        assert!(state.stack.len() == left && state.awaiting_action.is_none() && state.priority_player == Some(PlayerId(active)));
    }
    for (card, creature) in cards.iter().zip(&library[..milled]) {
        if *creature {
            expected.goes_to(*card, Zone::Exile);
            expected.leaves_the_graveyard(*card, defender);
        }
    }
    are_new_tokens(&state, &registry, &mut expected, (last, u64::try_from(triggers).expect("a few"), whose), (2, 2), Color::Black, "Zombie", &[]);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    undead_alchemist_has_the_player_it_would_damage_mill_four_cards_instead: undead_alchemist((Alchemy::Itself, &[false, false, false, false, false], 0));
    undead_alchemist_exiles_the_creature_card_milled_and_makes_a_zombie: undead_alchemist((Alchemy::Itself, &[false, true, false, false, false], 0));
    undead_alchemist_of_the_second_player_has_the_first_mill_and_makes_a_zombie: undead_alchemist((Alchemy::Itself, &[false, false, false, true, true], 1));
    undead_alchemist_makes_a_zombie_for_each_of_two_creature_cards_milled: undead_alchemist((Alchemy::Itself, &[true, true], 0));
    undead_alchemist_mills_nothing_of_an_empty_library_and_deals_no_damage: undead_alchemist((Alchemy::Itself, &[], 0));
    undead_alchemist_has_another_zombie_of_its_controllers_mill_the_player_too: undead_alchemist((Alchemy::AnotherZombieOfYours, &[true, false, false], 0));
    undead_alchemist_leaves_the_damage_of_a_creature_that_is_no_zombie: undead_alchemist((Alchemy::ACreatureOfYoursThatIsNoZombie, &[true, false, false], 0));
    undead_alchemist_leaves_the_damage_of_the_other_players_zombie: undead_alchemist((Alchemy::TheOtherPlayersZombie, &[true, false, false], 0));
    undead_alchemist_that_is_blocked_deals_its_damage_to_the_creature: undead_alchemist((Alchemy::IsBlocked, &[true, false, false], 0));
    undead_alchemist_sent_at_a_planeswalker_deals_its_damage_to_it: undead_alchemist((Alchemy::AttacksAPlaneswalker, &[true, false, false], 0));
    undead_alchemist_beside_a_second_has_the_player_mill_once_and_each_makes_a_zombie: undead_alchemist((Alchemy::TwoOfThem, &[true, false, false, false, false], 0));
    undead_alchemist_of_the_player_who_mills_does_not_trigger: undead_alchemist((Alchemy::BothPlayersHaveOne, &[true, false, false, false, false], 0));
}

/// What Unbreathing Horde meets in combat.
#[derive(Clone, Copy, PartialEq)]
enum Horde {
    /// It blocks a 7/7 that attacks.
    BlocksAGiant,
    /// It attacks and a 2/6 blocks it.
    IsBlockedByATwoSix,
    /// It attacks and two 2/2 creatures block it.
    IsBlockedByTwo,
    /// It blocks Ashmouth Hound.
    BlocksTheHound,
    /// It blocks a 7/7 with Spectral Flight, "Enchanted creature gets
    /// +2/+2 and has flying.", attached to it.
    BlocksAGiantUnderSpectralFlight,
}

/// Unbreathing Horde, a 0/0 with "If this creature would be dealt
/// damage, prevent that damage and remove a +1/+1 counter from it.",
/// on the battlefield under the player `whose` names with `counters`
/// +1/+1 counters on it, which meets combat as `how` says.
///
/// The damage it would be dealt is not dealt, none is marked on it,
/// and it has one counter fewer and is that much smaller, however
/// much the damage was. With its last counter gone it is a 0/0 and is
/// put into its owner's graveyard, which the regeneration shield it
/// has in that row does not replace (CR 704.5f): it was not destroyed
/// for damage, which the shield would have kept it from (704.5g). It
/// deals its own damage, its power as the damage is dealt. Two creatures that block
/// it deal their damage at once (510.2), and the Horde's text applies
/// to that damage once: one counter is removed (615.5). Damage that is
/// not combat damage is prevented the same way: Ashmouth Hound's 1 to
/// the creature that blocks it takes a counter, and its 2 in combat
/// another. With no counter on it, alive by Spectral Flight's +2/+2,
/// the damage is prevented all the same and no counter is removed.
/// Nothing else of the game has changed.
fn unbreathing_horde((how, counters, whose): (Horde, u32, u8)) {
    let (mut registry, mut state, card) = board(Box::new(UnbreathingHorde));
    let horde = on_the_battlefield(&mut state, &registry, card, whose);
    if counters > 0 {
        *state.get_object_mut(horde).expect("just created").counters.entry(crate::types::CounterType::PlusOnePlusOne).or_insert(0) = counters;
    }
    let them = 1 - whose;
    let attacks = how == Horde::IsBlockedByATwoSix || how == Horde::IsBlockedByTwo;
    let active = if attacks { whose } else { them };
    let size = i32::try_from(counters).expect("a few");
    let fewer = |expected: &mut Everything, left: i32| {
        let seen = expected.of(horde);
        seen.counters = u32::try_from(left).expect("a counter or none");
        (seen.power_now, seen.toughness_now) = (Some(left), Some(left));
    };

    match how {
        Horde::BlocksAGiant | Horde::BlocksAGiantUnderSpectralFlight => {
            let under = how == Horde::BlocksAGiantUnderSpectralFlight;
            if under {
                let flight_card = registry.the_card(Box::new(SpectralFlight));
                let flight = on_the_battlefield(&mut state, &registry, flight_card, whose);
                state.attach(flight, horde);
            }
            let giant = a_creature_of(&mut state, &mut registry, A_GIANT, them);
            if counters == 1 {
                state.get_object_mut(horde).expect("still an object").regeneration_shields = 1;
            }
            at_the_beginning_of_combat_of(&mut state, active);
            let mut expected = everything(&state, &registry);
            let power = if under { size + 2 } else { size };
            assert!(expected.of(horde).power_now == Some(power) && expected.of(horde).toughness_now == Some(power));
            is_declared_an_attacker(&mut state, &registry, &mut expected, giant);
            are_declared_blockers(&mut state, &registry, &mut expected, &[(horde, giant)]);
            nothing_has_triggered(&state, &registry, &expected);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            expected.of(giant).damage = u32::try_from(power).expect("a few");
            if under {
                assert!(counters == 0);
            } else if counters == 1 {
                expected.is_buried(horde, whose);
                expected.a_creature_died = true;
            } else {
                fewer(&mut expected, size - 1);
            }
            nothing_has_triggered(&state, &registry, &expected);
        }
        Horde::IsBlockedByATwoSix => {
            let blocker = a_creature_of(&mut state, &mut registry, A_STOUT_CREATURE, them);
            at_the_beginning_of_combat_of(&mut state, active);
            let mut expected = everything(&state, &registry);
            is_declared_an_attacker(&mut state, &registry, &mut expected, horde);
            are_declared_blockers(&mut state, &registry, &mut expected, &[(blocker, horde)]);
            nothing_has_triggered(&state, &registry, &expected);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            expected.of(blocker).damage = counters;
            fewer(&mut expected, size - 1);
            nothing_has_triggered(&state, &registry, &expected);
        }
        Horde::IsBlockedByTwo => {
            // A 2/2 Horde: the engine asks how its 2 is divided, any of
            // it to the first of the two (CR 510.1c), who is assigned
            // both: lethal damage.
            assert!(counters == 2);
            let blockers = [a_creature_of(&mut state, &mut registry, A_CREATURE, them), a_creature_of(&mut state, &mut registry, A_CREATURE, them)];
            at_the_beginning_of_combat_of(&mut state, active);
            let mut expected = everything(&state, &registry);
            is_declared_an_attacker(&mut state, &registry, &mut expected, horde);
            the_step_ends(&mut state, &registry, Step::DeclareBlockers);
            let blocks = Action::DeclareBlockers { assignments: vec![(blockers[0], horde), (blockers[1], horde)] };
            play(&mut state, &registry, &blocks);
            to_the_next_decision(&mut state, &registry);
            assert!(is_blocking(&state, blockers[0], horde) && is_blocking(&state, blockers[1], horde));
            expected.step = Step::DeclareBlockers;
            nothing_has_triggered(&state, &registry, &expected);
            the_step_ends(&mut state, &registry, Step::CombatDamage);
            is_assigned(&mut state, &registry, horde, blockers[0], Asked { least: 0, most: 2, lethal: 2, assigns: 2 });
            to_the_next_decision(&mut state, &registry);
            expected.step = Step::CombatDamage;
            expected.is_buried(blockers[0], them);
            expected.a_creature_died = true;
            fewer(&mut expected, size - 1);
            nothing_has_triggered(&state, &registry, &expected);
            std::mem::forget(blocks);
        }
        Horde::BlocksTheHound => {
            assert!(counters == 3);
            let hound_card = registry.the_card(Box::new(AshmouthHound));
            let hound = on_the_battlefield(&mut state, &registry, hound_card, them);
            at_the_beginning_of_combat_of(&mut state, active);
            let mut expected = everything(&state, &registry);
            is_declared_an_attacker(&mut state, &registry, &mut expected, hound);
            are_declared_blockers(&mut state, &registry, &mut expected, &[(horde, hound)]);
            its_trigger_waits(&state, &registry, hound, &mut expected);
            its_trigger_resolves(&mut state, &registry, hound, None);
            fewer(&mut expected, 2);
            nothing_has_triggered(&state, &registry, &expected);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            // The Horde, a 2/2 as the damage is dealt, destroys the
            // Hound, a 2/1.
            fewer(&mut expected, 1);
            expected.is_buried(hound, them);
            expected.a_creature_died = true;
            nothing_has_triggered(&state, &registry, &expected);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    unbreathing_horde_is_dealt_no_damage_and_loses_a_counter: unbreathing_horde((Horde::BlocksAGiant, 3, 0));
    unbreathing_horde_of_the_second_player_is_dealt_no_damage_and_loses_a_counter: unbreathing_horde((Horde::BlocksAGiant, 3, 1));
    unbreathing_horde_that_attacks_is_dealt_no_damage_by_its_blocker_and_loses_a_counter: unbreathing_horde((Horde::IsBlockedByATwoSix, 3, 0));
    unbreathing_horde_that_loses_its_last_counter_is_put_into_the_graveyard_whatever_would_regenerate_it: unbreathing_horde((Horde::BlocksAGiant, 1, 0));
    unbreathing_horde_dealt_damage_by_two_creatures_at_once_loses_one_counter: unbreathing_horde((Horde::IsBlockedByTwo, 2, 0));
    unbreathing_horde_loses_a_counter_for_damage_that_is_not_combat_damage: unbreathing_horde((Horde::BlocksTheHound, 3, 0));
    unbreathing_horde_with_no_counter_is_dealt_no_damage_all_the_same: unbreathing_horde((Horde::BlocksAGiantUnderSpectralFlight, 0, 0));
}

/// A creature card with protection from a kind of creature, on the
/// battlefield under the player `whose` names, and a creature of the
/// other player's that is of `kind`: a 2/6 that attacks and that the
/// card blocks (`blocks`), or a 0/6 the card attacks and that is
/// declared as blocking it. `protected` says whether the card's text
/// gives it protection from that kind.
///
/// Blocking, the card deals its combat damage to the attacker, in a
/// first combat damage step of its own if it has first strike (CR
/// 510.4), and the attacker's damage to it is prevented where it has
/// protection from the attacker (702.16e) and marked on it, or lethal
/// to it, where it has not. Attacking, the defending player is offered
/// the creature to block it with exactly where the card has no
/// protection from it (702.16f), and answers with that block all the
/// same: one the rules do not allow is taken back
/// ([`is_declared_to_block`]), and the card's damage is dealt to the player. Nothing else of the game has
/// changed.
fn has_protection_from((card, name, kind, protected, blocks, whose): (Box<dyn CardBehavior>, &'static str, Plain, bool, bool, u8)) {
    let (mut registry, mut state, card) = board(card);
    let creature = on_the_battlefield(&mut state, &registry, card, whose);
    let them = 1 - whose;
    let other = a_creature_of(&mut state, &mut registry, Plain { power: Some(if blocks { 2 } else { 0 }), toughness: Some(6), ..kind }, them);
    let active = if blocks { them } else { whose };
    at_the_beginning_of_combat_of(&mut state, active);
    let printed = oracle::printed(name);
    has_what_is_printed(&state, &registry, creature, printed);
    let (power, toughness) = (printed.power.expect("a creature"), printed.toughness.expect("a creature"));
    let first_strike = printed.keywords.contains(&Keyword::FirstStrike);
    let mut expected = everything(&state, &registry);

    if blocks {
        is_declared_an_attacker(&mut state, &registry, &mut expected, other);
        are_declared_blockers(&mut state, &registry, &mut expected, &[(creature, other)]);
        nothing_has_triggered(&state, &registry, &expected);
        combat_damage_is_dealt(&mut state, &registry, &mut expected);
        expected.of(other).damage = u32::try_from(power).expect("a power of 0 or more");
        if first_strike {
            nothing_has_triggered(&state, &registry, &expected);
            the_rest_of_the_combat_damage_is_dealt(&mut state, &registry);
        }
        if !protected && toughness <= 2 {
            expected.is_buried(creature, whose);
            expected.a_creature_died = true;
        } else if !protected {
            expected.of(creature).damage = 2;
        }
    } else {
        is_declared_an_attacker(&mut state, &registry, &mut expected, creature);
        expected.of(creature).tapped = !printed.keywords.contains(&Keyword::Vigilance);
        nothing_has_triggered(&state, &registry, &expected);
        is_declared_to_block(&mut state, &registry, &mut expected, (other, creature), !protected);
        nothing_has_triggered(&state, &registry, &expected);
        combat_damage_is_dealt(&mut state, &registry, &mut expected);
        if protected {
            expected.players[usize::from(them)].life -= power;
        } else {
            expected.of(other).damage = u32::try_from(power).expect("a power of 0 or more");
        }
        if first_strike {
            nothing_has_triggered(&state, &registry, &expected);
            the_rest_of_the_combat_damage_is_dealt(&mut state, &registry);
        }
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    grave_bramble_is_dealt_no_damage_by_the_zombie_it_blocks: has_protection_from((Box::new(GraveBramble), "Grave Bramble", A_ZOMBIE, true, true, 0));
    grave_bramble_of_the_second_player_is_dealt_no_damage_by_the_zombie_it_blocks: has_protection_from((Box::new(GraveBramble), "Grave Bramble", A_ZOMBIE, true, true, 1));
    grave_bramble_is_dealt_the_damage_of_a_vampire_it_blocks: has_protection_from((Box::new(GraveBramble), "Grave Bramble", A_VAMPIRE, false, true, 0));
    elite_inquisitor_is_dealt_no_damage_by_the_vampire_it_blocks: has_protection_from((Box::new(EliteInquisitor), "Elite Inquisitor", A_VAMPIRE, true, true, 0));
    elite_inquisitor_is_dealt_no_damage_by_the_werewolf_it_blocks: has_protection_from((Box::new(EliteInquisitor), "Elite Inquisitor", A_WEREWOLF, true, true, 0));
    elite_inquisitor_is_dealt_no_damage_by_the_zombie_it_blocks: has_protection_from((Box::new(EliteInquisitor), "Elite Inquisitor", A_ZOMBIE, true, true, 0));
    elite_inquisitor_of_the_second_player_is_dealt_no_damage_by_the_zombie_it_blocks: has_protection_from((Box::new(EliteInquisitor), "Elite Inquisitor", A_ZOMBIE, true, true, 1));
    elite_inquisitor_is_destroyed_by_the_damage_of_a_human_it_blocks: has_protection_from((Box::new(EliteInquisitor), "Elite Inquisitor", A_HUMAN, false, true, 0));
    elite_inquisitor_is_not_blocked_by_a_vampire: has_protection_from((Box::new(EliteInquisitor), "Elite Inquisitor", A_VAMPIRE, true, false, 0));
    elite_inquisitor_is_not_blocked_by_a_werewolf: has_protection_from((Box::new(EliteInquisitor), "Elite Inquisitor", A_WEREWOLF, true, false, 0));
    elite_inquisitor_is_not_blocked_by_a_zombie: has_protection_from((Box::new(EliteInquisitor), "Elite Inquisitor", A_ZOMBIE, true, false, 0));
    elite_inquisitor_of_the_second_player_is_not_blocked_by_a_vampire: has_protection_from((Box::new(EliteInquisitor), "Elite Inquisitor", A_VAMPIRE, true, false, 1));
    elite_inquisitor_is_blocked_by_a_human: has_protection_from((Box::new(EliteInquisitor), "Elite Inquisitor", A_HUMAN, false, false, 0));
}

/// The second player's Grave Bramble, a 3/4 with protection from Zombies,
/// blocks the first player's 6/6 Zombie with trample. All the damage the
/// Zombie would deal it is prevented (CR 702.16e), and what is lethal to it
/// is 4 all the same: "When checking for assigned lethal damage, take into
/// account damage already marked on the creature and damage from other
/// creatures that's being assigned during the same combat damage step, but
/// not any abilities or effects that might change the amount of damage
/// that's actually dealt" (702.19b). The engine asks how much of the 6 the
/// Bramble is assigned, from 4; it is `assigns`, and the player is dealt
/// the rest. No damage is marked on the Bramble, its 3 is on the Zombie,
/// and nothing else of the game has changed.
fn grave_bramble_blocks_a_trampler(assigns: u32) {
    let (mut registry, mut state, card) = board(Box::new(GraveBramble));
    let bramble = on_the_battlefield(&mut state, &registry, card, 1);
    let zombie = a_creature_of(&mut state, &mut registry, Plain { power: Some(6), toughness: Some(6), keywords: &[Keyword::Trample], ..A_ZOMBIE }, 0);
    at_the_beginning_of_combat_of(&mut state, 0);
    let mut expected = everything(&state, &registry);

    is_declared_an_attacker(&mut state, &registry, &mut expected, zombie);
    are_declared_blockers(&mut state, &registry, &mut expected, &[(bramble, zombie)]);
    the_step_ends(&mut state, &registry, Step::CombatDamage);
    is_assigned(&mut state, &registry, zombie, bramble, Asked { least: 4, most: 6, lethal: 4, assigns });
    to_the_next_decision(&mut state, &registry);
    expected.step = Step::CombatDamage;
    expected.of(zombie).damage = 3;
    expected.players[1].life -= i32::try_from(6 - assigns).expect("at most 2");
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    grave_bramble_is_assigned_lethal_damage_by_a_zombie_with_trample_though_none_is_dealt_it: grave_bramble_blocks_a_trampler(4);
    grave_bramble_may_be_assigned_all_the_damage_of_a_zombie_with_trample: grave_bramble_blocks_a_trampler(6);
}

/// A creature card with protection from Zombies, on the battlefield
/// under the player `whose` names beside a 2/2 of theirs. The other
/// player's Grimgrin, Corpse-Born, a Zombie with "Whenever Grimgrin
/// attacks, destroy target creature defending player controls, then
/// put a +1/+1 counter on Grimgrin.", attacks; with `alone` the card
/// is the defending player's only creature.
///
/// The card can't be the target of the ability, whose source is a
/// Zombie (CR 702.16b). Beside the 2/2 the ability is on the stack
/// aimed at the 2/2, its one legal target, and the engine has asked
/// nothing; each player passes and it resolves, the 2/2 destroyed and
/// Grimgrin with a +1/+1 counter. Alone, the ability has no legal
/// target and is not put on the stack (603.3d). The card is as it
/// was. Nothing else of the game has changed.
fn is_no_target_of_a_zombies_ability((card, name, alone, whose): (Box<dyn CardBehavior>, &'static str, bool, u8)) {
    let (mut registry, mut state, card) = board(card);
    let creature = on_the_battlefield(&mut state, &registry, card, whose);
    let them = 1 - whose;
    let grimgrin_card = registry.the_card(Box::new(GrimgrinCorpseBorn));
    let grimgrin = on_the_battlefield(&mut state, &registry, grimgrin_card, them);
    let beside = if alone { creature } else { a_creature_of(&mut state, &mut registry, A_CREATURE, whose) };
    at_the_beginning_of_combat_of(&mut state, them);
    has_what_is_printed(&state, &registry, creature, oracle::printed(name));
    let mut expected = everything(&state, &registry);

    is_declared_an_attacker(&mut state, &registry, &mut expected, grimgrin);
    if !alone {
        its_trigger_is_on_the_stack(&state, grimgrin, Some(Target::Object(beside)));
        expected.stack = 1;
        assert!(the_same(&everything(&state, &registry), &expected));
        expected.stack = 0;
        its_trigger_resolves(&mut state, &registry, grimgrin, None);
        expected.is_buried(beside, whose);
        expected.a_creature_died = true;
        has_counters_more(&state, &mut expected, grimgrin, 1);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    grave_bramble_is_no_target_of_a_zombies_ability: is_no_target_of_a_zombies_ability((Box::new(GraveBramble), "Grave Bramble", false, 1));
    grave_bramble_alone_leaves_a_zombies_ability_no_target: is_no_target_of_a_zombies_ability((Box::new(GraveBramble), "Grave Bramble", true, 1));
    grave_bramble_of_the_first_player_is_no_target_of_a_zombies_ability: is_no_target_of_a_zombies_ability((Box::new(GraveBramble), "Grave Bramble", false, 0));
    elite_inquisitor_is_no_target_of_a_zombies_ability: is_no_target_of_a_zombies_ability((Box::new(EliteInquisitor), "Elite Inquisitor", false, 1));
    elite_inquisitor_alone_leaves_a_zombies_ability_no_target: is_no_target_of_a_zombies_ability((Box::new(EliteInquisitor), "Elite Inquisitor", true, 1));
}

/// Grave Bramble, "Defender, protection from Zombies", on the
/// battlefield under the player `whose` names in the beginning of
/// combat step of their turn, untapped and there since before the
/// turn. The engine, asking them for their attackers, does not offer
/// it (CR 702.3b), and an attack with it all the same is taken back
/// ([`attacks_with`]): no creature attacks, and the end of combat step
/// begins. Nothing else of the game has changed.
fn grave_bramble_does_not_attack(whose: u8) {
    let (registry, mut state, card) = board(Box::new(GraveBramble));
    let bramble = on_the_battlefield(&mut state, &registry, card, whose);
    at_the_beginning_of_combat_of(&mut state, whose);
    has_what_is_printed(&state, &registry, bramble, oracle::printed("Grave Bramble"));
    let mut expected = everything(&state, &registry);

    assert!(!is_asked_to_attack(&mut state, &registry, &mut expected, bramble, (false, false), true));
    nothing_has_triggered(&state, &registry, &expected);
    combat_ends_with_no_attack(&mut state, &registry, &mut expected);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    grave_bramble_is_not_offered_as_an_attacker: grave_bramble_does_not_attack(0);
    grave_bramble_of_the_second_player_is_not_offered_as_an_attacker: grave_bramble_does_not_attack(1);
}

/// Butcher's Cleaver, "Equipped creature gets +3/+0." and "As long as
/// equipped creature is a Human, it has lifelink.", on the battlefield
/// under the player `whose` names and attached to a 2/2 of theirs, a
/// Human or (`human` not) a creature that is none. The creature
/// attacks as `attack` says and combat damage is dealt.
///
/// It deals 5. A Human has lifelink, and its controller gains that
/// much life as the damage is dealt, to a player, to a creature or to
/// a planeswalker (CR 702.15b, 120.3f); no ability goes on the stack
/// for it. A creature that is no Human has no lifelink, and its
/// controller gains nothing. Nothing else of the game has changed.
fn butchers_cleaver((human, attack, whose): (bool, Attack, u8)) {
    let (mut registry, mut state, card) = board(Box::new(ButchersCleaver));
    let bearer = a_creature_of(&mut state, &mut registry, if human { A_HUMAN } else { A_CREATURE }, whose);
    let cleaver = on_the_battlefield(&mut state, &registry, card, whose);
    state.attach(cleaver, bearer);
    let defence = a_defence(&mut state, &mut registry, 1 - whose);
    at_the_beginning_of_combat_of(&mut state, whose);
    has_what_is_printed(&state, &registry, cleaver, oracle::printed("Butcher's Cleaver"));
    assert!(state.has_keyword(bearer, Keyword::Lifelink, &registry) == human);
    let mut expected = everything(&state, &registry);
    assert!(expected.of(bearer).power_now == Some(5) && expected.of(bearer).toughness_now == Some(2));

    attacks(&mut state, &registry, &mut expected, attack, (bearer, 5), defence);
    if human {
        expected.players[usize::from(whose)].life += 5;
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    butchers_cleaver_gives_an_equipped_human_lifelink: butchers_cleaver((true, Attack::Unblocked, 0));
    butchers_cleaver_of_the_second_player_gives_their_human_lifelink: butchers_cleaver((true, Attack::Unblocked, 1));
    butchers_cleaver_gives_a_human_lifelink_for_the_damage_it_deals_to_a_creature: butchers_cleaver((true, Attack::Blocked, 0));
    butchers_cleaver_gives_a_human_lifelink_for_the_damage_it_deals_to_a_planeswalker: butchers_cleaver((true, Attack::AtAPlaneswalker, 0));
    butchers_cleaver_gives_a_creature_that_is_no_human_no_lifelink: butchers_cleaver((false, Attack::Unblocked, 0));
    butchers_cleaver_gives_a_blocked_creature_that_is_no_human_no_lifelink: butchers_cleaver((false, Attack::Blocked, 0));
}

/// A 7/7 creature card with flying that prints nothing else.
const A_ROC: Plain = Plain { name: "Plain Roc", keywords: &[Keyword::Flying], ..A_GIANT };

/// The ability of `source` with no target that the engine offers the
/// player it is asking, if it offers exactly one such: how a seat
/// comes by the action that activates it, which names the ability by
/// its place among the card's and the lands the engine would tap for
/// its cost.
pub(super) fn the_ability_of(state: &GameState, registry: &CardRegistry, source: ObjectId) -> Option<Action> {
    let legal = crate::engine::legal_actions(state, registry);
    let (mut found, mut offered) = (None, 0);
    for action in &legal.actions {
        if let Action::ActivateAbility { object_id, targets, .. } = action {
            if *object_id == source && targets.is_empty() {
                offered += 1;
                found = Some(action.clone());
            }
        }
    }
    std::mem::forget(legal);
    assert!(offered <= 1);
    found
}

/// Manor Gargoyle on the ground has defender and, for having it,
/// indestructible; on the wing it has flying and neither. It has no
/// other of the engine's keywords either way.
fn the_gargoyle_is(state: &GameState, registry: &CardRegistry, gargoyle: ObjectId, on_the_ground: bool) {
    for k in Keyword::ALL {
        let has = if on_the_ground { k == Keyword::Defender || k == Keyword::Indestructible } else { k == Keyword::Flying };
        assert!(state.has_keyword(gargoyle, k, registry) == has);
    }
}

/// Manor Gargoyle's controller activates "{1}: Until end of turn, this
/// creature loses defender and gains flying." as the engine offers it
/// to them, the active player having passed to them first if the turn
/// is the other player's (CR 117.1b, 117.3d). What the engine offers
/// names their one untapped land, `forest`, as the land tapped for
/// the cost (601.2g). Played, the ability is on the stack, the Forest
/// is tapped, no mana is left in the pool and the ability's controller
/// has priority (602.2a-b, 117.3c); the Gargoyle is as it was. Each
/// player passes and the ability resolves.
///
/// `expected` is changed to what that is while the Gargoyle stays on
/// the battlefield: the Forest tapped, and two effects that last until
/// end of turn more than there were.
fn its_ability_resolves(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, gargoyle: ObjectId, forest: ObjectId) {
    let controller = state.get_object(gargoyle).expect("an object").controller;
    assert!(state.stack.is_empty() && state.awaiting_action.is_none() && state.priority_player == Some(state.active_player));
    if state.active_player != controller {
        play(state, registry, &Action::PassPriority);
        assert!(state.priority_player == Some(controller) && state.stack.is_empty());
    }
    let ability = the_ability_of(state, registry, gargoyle).expect("the engine offers the ability");
    assert!(matches!(&ability, Action::ActivateAbility { tap_plan, .. } if tap_plan.len() == 1 && tap_plan[0].0 == forest));
    play(state, registry, &ability);
    the_gargoyle_is(state, registry, gargoyle, true);
    expected.of(forest).tapped = true;
    expected.stack = 1;
    expected.priority = Some(controller);
    assert!(state.awaiting_action.is_none());
    assert!(the_same(&everything(state, registry), expected));
    all_pass(state, registry);
    expected.stack = 0;
    expected.priority = Some(state.active_player);
    expected.effects_until_end_of_turn += 2;
    std::mem::forget(ability);
}

/// [`its_ability_resolves`], and the Gargoyle is on the wing: it has
/// flying, and neither defender nor indestructible, and nothing else
/// of the game has changed.
fn takes_wing(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, gargoyle: ObjectId, forest: ObjectId) {
    its_ability_resolves(state, registry, expected, gargoyle, forest);
    nothing_has_triggered(state, registry, expected);
    the_gargoyle_is(state, registry, gargoyle, false);
}

/// `id`, a creature that had taken wing, is destroyed: it is in its
/// owner `player`'s graveyard, and what its ability did until end of
/// turn has ended with the permanent it was done to (CR 400.7).
fn the_gargoyle_on_the_wing_is_destroyed(expected: &mut Everything, id: ObjectId, player: u8) {
    expected.is_buried(id, player);
    expected.a_creature_died = true;
    expected.effects_until_end_of_turn -= 2;
}

/// How a row of [`manor_gargoyle`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Gargoyle {
    /// The other player's 7/7 attacks and the Gargoyle blocks it.
    BlocksAGiant,
    /// The same, and with that damage marked on it its controller
    /// activates its ability.
    TakesWingWithLethalDamageMarked,
    /// The other player casts Victim of Night, "Destroy target
    /// non-Vampire, non-Werewolf, non-Zombie creature.", at it.
    IsTheVictimOfNight,
    /// Its controller activates its ability first.
    TakesWingAndIsTheVictimOfNight,
    /// Its controller names it an attacker.
    IsNamedAnAttacker,
    /// Its controller activates its ability in the beginning of combat
    /// step and names it an attacker; the defending player names
    /// their 0/6, which has neither flying nor reach, to block it.
    TakesWingAndAttacks,
    /// The same, the defending player naming their 7/7 with flying.
    TakesWingAndIsBlockedByAFlier,
    /// The other player's 7/7 with flying attacks, and the Gargoyle's
    /// controller names it to block.
    DoesNotBlockAFlier,
    /// The same, its controller activating its ability once the
    /// attack is declared.
    TakesWingToBlockAFlier,
    /// Its controller's one land is tapped and their pool empty.
    DoesNotTakeWingForNoMana,
    /// Its ability is activated in the second player's end step, and
    /// the turn ends.
    LandsAsTheTurnEnds,
}

/// Manor Gargoyle, "Defender", "This creature has indestructible as
/// long as it has defender." and "{1}: Until end of turn, this
/// creature loses defender and gains flying.", on the battlefield
/// under the player `whose` names, who also controls a Forest. It has
/// what the Oracle prints: a 4/4 with defender, and with it
/// indestructible, and no other keyword.
///
/// On the ground. It blocks a 7/7: the 7 damage is marked on it and
/// it is not destroyed, for all that 7 is lethal damage to a 4/4 (CR
/// 702.12b, 704.5g); its 4 is marked on the attacker. Victim of Night
/// cast at it resolves and does not destroy it (702.12b). Asked for
/// their attackers, its controller is not offered it, and named all
/// the same it does not attack (702.3b). Named to block a creature
/// with flying it does not block, and the attacker's damage is dealt
/// to its controller (702.9b).
///
/// The ability is not offered to a player whose land is tapped and
/// whose pool is empty, and played all the same nothing changes: its
/// cost is no less than the {1} the Oracle prints. Offered, the cost
/// is the one land the engine names, tapped for one mana
/// ([`its_ability_resolves`]): no more than {1}. It is activated in
/// either player's turn, in a main phase, in combat and in an end
/// step (117.1b).
///
/// On the wing. It has flying and no defender, and so no
/// indestructible. It is offered as an attacker and attacks; a
/// creature with neither flying nor reach is not offered to block it
/// and does not, and its 4 damage is dealt to the defending player; a
/// 7/7 with flying blocks it and destroys it. It blocks a 7/7 with
/// flying, and is destroyed by the damage. Victim of Night destroys
/// it. And of the Gargoyle that took the 7 damage of a blocked 7/7 on
/// the ground, the ruling of 2013-07-01: "Lethal damage dealt to Manor
/// Gargoyle while it has indestructible will stay marked on it that
/// turn. If Manor Gargoyle loses indestructible after having been
/// dealt lethal damage earlier in the turn, it will be destroyed."
/// Its ability resolves, and it is destroyed as the next player would
/// receive priority.
///
/// As the turn ends the effect ends (514.2): in the next turn's upkeep
/// the Gargoyle is on the ground again, with defender and
/// indestructible and without flying. Nothing else of the game has
/// changed in any row.
fn manor_gargoyle((how, whose): (Gargoyle, u8)) {
    let (mut registry, mut state, card) = board(Box::new(ManorGargoyle));
    let (you, other) = (PlayerId(whose), PlayerId(1 - whose));
    let gargoyle = on_the_battlefield(&mut state, &registry, card, whose);
    let a_forest = registry.the_card(Box::new(Forest));
    let forest = on_the_battlefield(&mut state, &registry, a_forest, whose);
    has_what_is_printed(&state, &registry, gargoyle, oracle::printed("Manor Gargoyle"));
    the_gargoyle_is(&state, &registry, gargoyle, true);

    match how {
        Gargoyle::BlocksAGiant | Gargoyle::TakesWingWithLethalDamageMarked => {
            let giant = a_creature_of(&mut state, &mut registry, A_GIANT, 1 - whose);
            at_the_beginning_of_combat_of(&mut state, 1 - whose);
            let mut expected = everything(&state, &registry);
            is_declared_an_attacker(&mut state, &registry, &mut expected, giant);
            are_declared_blockers(&mut state, &registry, &mut expected, &[(gargoyle, giant)]);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            expected.of(gargoyle).damage = 7;
            expected.of(giant).damage = 4;
            nothing_has_triggered(&state, &registry, &expected);
            the_gargoyle_is(&state, &registry, gargoyle, true);
            if how == Gargoyle::TakesWingWithLethalDamageMarked {
                its_ability_resolves(&mut state, &registry, &mut expected, gargoyle, forest);
                the_gargoyle_on_the_wing_is_destroyed(&mut expected, gargoyle, whose);
                nothing_has_triggered(&state, &registry, &expected);
            }
        }
        Gargoyle::IsTheVictimOfNight | Gargoyle::TakesWingAndIsTheVictimOfNight => {
            let a_victim = registry.the_card(Box::new(VictimOfNight));
            state.active_player = you;
            state.step = Step::PrecombatMain;
            state.priority_player = Some(you);
            let victim = holds(&mut state, &registry, a_victim, other);
            let mut expected = everything(&state, &registry);
            let on_the_wing = how == Gargoyle::TakesWingAndIsTheVictimOfNight;
            if on_the_wing {
                takes_wing(&mut state, &registry, &mut expected, gargoyle, forest);
            }
            play(&mut state, &registry, &Action::PassPriority);
            assert!(state.priority_player == Some(other) && state.stack.is_empty());
            cast_and_resolve(&mut state, &registry, victim, vec![Target::Object(gargoyle)]);
            expected.has_resolved(victim, Cast { by: 1 - whose, flashback: false }, you);
            if on_the_wing {
                the_gargoyle_on_the_wing_is_destroyed(&mut expected, gargoyle, whose);
            } else {
                the_gargoyle_is(&state, &registry, gargoyle, true);
            }
            nothing_has_triggered(&state, &registry, &expected);
        }
        Gargoyle::IsNamedAnAttacker => {
            at_the_beginning_of_combat_of(&mut state, whose);
            let mut expected = everything(&state, &registry);
            assert!(!is_asked_to_attack(&mut state, &registry, &mut expected, gargoyle, (false, false), true));
            nothing_has_triggered(&state, &registry, &expected);
            combat_ends_with_no_attack(&mut state, &registry, &mut expected);
            nothing_has_triggered(&state, &registry, &expected);
        }
        Gargoyle::TakesWingAndAttacks | Gargoyle::TakesWingAndIsBlockedByAFlier => {
            let blocked = how == Gargoyle::TakesWingAndIsBlockedByAFlier;
            let blocker = a_creature_of(&mut state, &mut registry, if blocked { A_ROC } else { A_BARRIER }, 1 - whose);
            at_the_beginning_of_combat_of(&mut state, whose);
            let mut expected = everything(&state, &registry);
            takes_wing(&mut state, &registry, &mut expected, gargoyle, forest);
            assert!(is_asked_to_attack(&mut state, &registry, &mut expected, gargoyle, (true, false), true));
            nothing_has_triggered(&state, &registry, &expected);
            is_declared_to_block(&mut state, &registry, &mut expected, (blocker, gargoyle), blocked);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            if blocked {
                expected.of(blocker).damage = 4;
                the_gargoyle_on_the_wing_is_destroyed(&mut expected, gargoyle, whose);
            } else {
                expected.players[usize::from(1 - whose)].life -= 4;
                the_gargoyle_is(&state, &registry, gargoyle, false);
            }
            nothing_has_triggered(&state, &registry, &expected);
        }
        Gargoyle::DoesNotBlockAFlier | Gargoyle::TakesWingToBlockAFlier => {
            let on_the_wing = how == Gargoyle::TakesWingToBlockAFlier;
            let roc = a_creature_of(&mut state, &mut registry, A_ROC, 1 - whose);
            at_the_beginning_of_combat_of(&mut state, 1 - whose);
            let mut expected = everything(&state, &registry);
            is_declared_an_attacker(&mut state, &registry, &mut expected, roc);
            if on_the_wing {
                takes_wing(&mut state, &registry, &mut expected, gargoyle, forest);
            }
            is_declared_to_block(&mut state, &registry, &mut expected, (gargoyle, roc), on_the_wing);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            if on_the_wing {
                expected.of(roc).damage = 4;
                the_gargoyle_on_the_wing_is_destroyed(&mut expected, gargoyle, whose);
            } else {
                expected.players[usize::from(whose)].life -= 7;
                the_gargoyle_is(&state, &registry, gargoyle, true);
            }
            nothing_has_triggered(&state, &registry, &expected);
        }
        Gargoyle::DoesNotTakeWingForNoMana => {
            state.active_player = you;
            state.step = Step::PrecombatMain;
            state.priority_player = Some(you);
            let ability = the_ability_of(&state, &registry, gargoyle).expect("the engine offers the ability");
            state.get_object_mut(forest).expect("an object").tapped = true;
            assert!(the_ability_of(&state, &registry, gargoyle).is_none());
            let before = everything(&state, &registry);
            play(&mut state, &registry, &ability);
            nothing_has_triggered(&state, &registry, &before);
            // The same, naming no land to tap for it.
            let Action::ActivateAbility { object_id, ability_index, targets, sacrifice, x_value, source_card_id, .. } = ability else { panic!("an ability") };
            let unpaid = Action::ActivateAbility { object_id, ability_index, targets, tap_plan: Vec::new(), sacrifice, x_value, source_card_id };
            play(&mut state, &registry, &unpaid);
            nothing_has_triggered(&state, &registry, &before);
            the_gargoyle_is(&state, &registry, gargoyle, true);
            std::mem::forget(unpaid);
        }
        Gargoyle::LandsAsTheTurnEnds => {
            before_the_turn_of(&mut state, 0);
            let mut expected = everything(&state, &registry);
            takes_wing(&mut state, &registry, &mut expected, gargoyle, forest);
            the_upkeep_begins(&mut state, &registry, &mut expected, 0);
            expected.effects_until_end_of_turn -= 2;
            nothing_has_triggered(&state, &registry, &expected);
            the_gargoyle_is(&state, &registry, gargoyle, true);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    manor_gargoyle_blocks_a_seven_seven_and_is_not_destroyed: manor_gargoyle((Gargoyle::BlocksAGiant, 1));
    manor_gargoyle_of_the_first_player_blocks_a_seven_seven_and_is_not_destroyed: manor_gargoyle((Gargoyle::BlocksAGiant, 0));
    manor_gargoyle_that_takes_wing_with_lethal_damage_marked_is_destroyed: manor_gargoyle((Gargoyle::TakesWingWithLethalDamageMarked, 1));
    manor_gargoyle_of_the_first_player_that_takes_wing_with_lethal_damage_marked_is_destroyed: manor_gargoyle((Gargoyle::TakesWingWithLethalDamageMarked, 0));
    manor_gargoyle_is_not_destroyed_by_victim_of_night: manor_gargoyle((Gargoyle::IsTheVictimOfNight, 0));
    manor_gargoyle_that_has_taken_wing_is_destroyed_by_victim_of_night: manor_gargoyle((Gargoyle::TakesWingAndIsTheVictimOfNight, 0));
    manor_gargoyle_is_not_offered_as_an_attacker: manor_gargoyle((Gargoyle::IsNamedAnAttacker, 0));
    manor_gargoyle_takes_wing_and_attacks_over_a_creature_without_flying: manor_gargoyle((Gargoyle::TakesWingAndAttacks, 0));
    manor_gargoyle_of_the_second_player_takes_wing_and_attacks: manor_gargoyle((Gargoyle::TakesWingAndAttacks, 1));
    manor_gargoyle_that_has_taken_wing_is_destroyed_by_the_damage_of_a_flier_that_blocks_it: manor_gargoyle((Gargoyle::TakesWingAndIsBlockedByAFlier, 0));
    manor_gargoyle_on_the_ground_does_not_block_a_flier: manor_gargoyle((Gargoyle::DoesNotBlockAFlier, 1));
    manor_gargoyle_takes_wing_to_block_a_flier_and_is_destroyed_by_its_damage: manor_gargoyle((Gargoyle::TakesWingToBlockAFlier, 1));
    manor_gargoyle_does_not_take_wing_for_no_mana: manor_gargoyle((Gargoyle::DoesNotTakeWingForNoMana, 0));
    manor_gargoyle_lands_as_its_controllers_turn_ends: manor_gargoyle((Gargoyle::LandsAsTheTurnEnds, 1));
    manor_gargoyle_that_took_wing_in_the_other_players_turn_lands_as_it_ends: manor_gargoyle((Gargoyle::LandsAsTheTurnEnds, 0));
}

/// A 2/2 Wolf creature card that prints nothing else.
const A_WOLF: Plain = Plain { name: "Plain Wolf", subtypes: &["Wolf"], ..A_CREATURE };

/// Whether a plain creature card prints Wolf or Werewolf among its
/// subtypes.
fn is_a_wolf_or_a_werewolf(card: Plain) -> bool {
    card.subtypes.iter().any(|s| *s == "Wolf" || *s == "Werewolf")
}

/// The player `by` names casts the Moonmist they hold, with the mana
/// the Oracle prints for it, and it resolves, the active player having
/// passed to them first if the turn is the other player's (CR 117.1a,
/// 117.3d). `expected` is changed to that for a board with no
/// double-faced Human on it: the spell in its owner's graveyard, its
/// mana spent, and one effect more that lasts until end of turn.
fn the_mist_rises(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, mist: ObjectId, by: u8) {
    assert!(state.stack.is_empty() && state.awaiting_action.is_none() && state.priority_player == Some(state.active_player));
    if state.active_player != PlayerId(by) {
        play(state, registry, &Action::PassPriority);
        assert!(state.priority_player == Some(PlayerId(by)) && state.stack.is_empty());
    }
    cast_and_resolve(state, registry, mist, Vec::new());
    expected.has_resolved(mist, Cast { by, flashback: false }, state.active_player);
    expected.effects_until_end_of_turn += 1;
}

/// What the one attacker of a row of [`moonmist_in_combat`] meets.
#[derive(Clone, Copy)]
enum Meets {
    /// Nothing blocks it.
    NoBlocker,
    /// It is sent at the defending player's planeswalker, and nothing
    /// blocks it.
    APlaneswalker,
    /// The defending player's 2/2 of this plain card blocks it.
    ABlocker(Plain),
}

/// Moonmist, "Transform all Humans. Prevent all combat damage that
/// would be dealt this turn by creatures other than Werewolves and
/// Wolves. (Only double-faced cards can be transformed.)", in the hand
/// of the player `by` names in the beginning of combat step of a turn
/// of the player `whose` names, who controls a 2/2 of the plain card
/// `attacker`; the other player controls a planeswalker with three
/// loyalty counters, and a 2/2 if `meets` names one. Moonmist is cast
/// and resolves ([`the_mist_rises`]): no permanent here has two faces,
/// and none is transformed, a Human among them (CR 701.27d). The 2/2
/// attacks as `meets` says, and the combat damage step begins.
///
/// A creature that is a Werewolf or a Wolf deals its combat damage:
/// 2 to the defending player (120.3a), to the planeswalker, which
/// loses that much loyalty (120.3c), or to the creature in combat
/// with it, a 2/2, which is destroyed (120.3e, 704.5g). Any other
/// creature deals none, attacking or blocking, whichever player
/// controls it and whichever cast the spell (615.1a): no life is
/// lost, no loyalty, and no damage is marked. Nothing else of the
/// game has changed.
fn moonmist_in_combat((attacker, meets, by, whose): (Plain, Meets, u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(Moonmist));
    let defender = 1 - whose;
    let creature = a_creature_of(&mut state, &mut registry, attacker, whose);
    let blocker = match meets {
        Meets::ABlocker(card) => Some(a_creature_of(&mut state, &mut registry, card, defender)),
        _ => None,
    };
    let walker = a_permanent(&mut state, &mut registry, Permanent::Planeswalker, (defender, defender));
    at_the_beginning_of_combat_of(&mut state, whose);
    let mist = holds(&mut state, &registry, card, PlayerId(by));
    let mut expected = everything(&state, &registry);

    the_mist_rises(&mut state, &registry, &mut expected, mist, by);
    nothing_has_triggered(&state, &registry, &expected);

    the_step_ends(&mut state, &registry, Step::DeclareAttackers);
    if matches!(meets, Meets::APlaneswalker) {
        attacks_the_planeswalker_with(&mut state, &registry, creature, walker);
    } else {
        attacks_with(&mut state, &registry, &[creature]);
    }
    the_step_ends(&mut state, &registry, Step::DeclareBlockers);
    let blocks = [(blocker.unwrap_or(creature), creature)];
    blocks_with(&mut state, &registry, if blocker.is_some() { &blocks[..] } else { &blocks[..0] });
    the_step_ends(&mut state, &registry, Step::CombatDamage);
    to_the_next_decision(&mut state, &registry);

    expected.step = Step::CombatDamage;
    expected.of(creature).tapped = true;
    let dealt = is_a_wolf_or_a_werewolf(attacker);
    match meets {
        Meets::NoBlocker if dealt => expected.players[usize::from(defender)].life -= 2,
        Meets::APlaneswalker if dealt => expected.of(walker).counters -= 2,
        Meets::ABlocker(card) => {
            if dealt {
                expected.is_buried(blocker.expect("a blocker"), defender);
                expected.a_creature_died = true;
            }
            if is_a_wolf_or_a_werewolf(card) {
                expected.is_buried(creature, whose);
                expected.a_creature_died = true;
            }
        }
        _ => {}
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    moonmist_prevents_the_combat_damage_of_a_creature_that_is_neither_a_werewolf_nor_a_wolf: moonmist_in_combat((A_CREATURE, Meets::NoBlocker, 0, 0));
    moonmist_cast_by_the_defending_player_prevents_the_combat_damage_of_an_attacker: moonmist_in_combat((A_CREATURE, Meets::NoBlocker, 1, 0));
    moonmist_of_the_second_player_prevents_the_combat_damage_of_their_own_attacker: moonmist_in_combat((A_CREATURE, Meets::NoBlocker, 1, 1));
    moonmist_prevents_the_combat_damage_dealt_to_a_planeswalker: moonmist_in_combat((A_CREATURE, Meets::APlaneswalker, 0, 0));
    moonmist_prevents_the_combat_damage_of_a_human_with_one_face_and_does_not_transform_it: moonmist_in_combat((A_HUMAN, Meets::NoBlocker, 0, 0));
    moonmist_does_not_prevent_the_combat_damage_of_a_werewolf: moonmist_in_combat((A_WEREWOLF, Meets::NoBlocker, 0, 0));
    moonmist_cast_by_the_defending_player_does_not_prevent_the_combat_damage_of_a_werewolf: moonmist_in_combat((A_WEREWOLF, Meets::NoBlocker, 1, 0));
    moonmist_does_not_prevent_the_combat_damage_of_a_wolf: moonmist_in_combat((A_WOLF, Meets::NoBlocker, 0, 0));
    moonmist_does_not_prevent_the_combat_damage_of_a_werewolf_to_a_planeswalker: moonmist_in_combat((A_WEREWOLF, Meets::APlaneswalker, 0, 0));
    moonmist_prevents_the_combat_damage_of_a_blocker_and_not_that_of_the_werewolf_it_blocks: moonmist_in_combat((A_WEREWOLF, Meets::ABlocker(A_CREATURE), 0, 0));
    moonmist_prevents_the_combat_damage_of_an_attacker_and_not_that_of_the_wolf_that_blocks_it: moonmist_in_combat((A_CREATURE, Meets::ABlocker(A_WOLF), 0, 0));
    moonmist_prevents_the_combat_damage_of_neither_a_wolf_nor_the_werewolf_that_blocks_it: moonmist_in_combat((A_WOLF, Meets::ABlocker(A_WEREWOLF), 1, 1));
    moonmist_prevents_the_combat_damage_of_an_attacker_and_of_the_human_that_blocks_it: moonmist_in_combat((A_CREATURE, Meets::ABlocker(A_HUMAN), 0, 0));
}

/// What Moonmist meets in a row of [`moonmist_meets`].
#[derive(Clone, Copy, PartialEq)]
enum Mist {
    /// Villagers of Estwald, a Human Werewolf, and Thraben Sentry, a
    /// Human Soldier, of the attacking player's, each with its front
    /// face up. They attack.
    TheHumansItTransforms,
    /// Kessig Cagebreakers, a Human Rogue with one face, "Whenever
    /// this creature attacks, create a 2/2 green Wolf creature token
    /// that's tapped and attacking for each creature card in your
    /// graveyard.", its controller's graveyard holding two creature
    /// cards. It attacks.
    KessigCagebreakers,
    /// Geist of Saint Traft, "Whenever Geist of Saint Traft attacks,
    /// create a 4/4 white Angel creature token with flying that's
    /// tapped and attacking. Exile that token at end of combat." It
    /// attacks.
    GeistOfSaintTraft,
    /// Ashmouth Hound, "Whenever this creature blocks or becomes
    /// blocked by a creature, this creature deals 1 damage to that
    /// creature." It attacks and a 2/6 blocks it.
    AshmouthHound,
    /// Stromkirk Noble, "Whenever this creature deals combat damage to
    /// a player, put a +1/+1 counter on it." It attacks.
    StromkirkNoble,
    /// Moonmist is cast in the end step of the turn before, and a 2/2
    /// that is neither a Werewolf nor a Wolf attacks.
    TheTurnAfter,
}

/// Moonmist in the hand of the player `by` names, and cards of the
/// pool on the battlefield under the player `whose` names, in the
/// beginning of combat step of their turn. Moonmist is cast and
/// resolves, and they attack with nothing blocking but where a row
/// says so.
///
/// The Humans it transforms. Villagers of Estwald is Howlpack of
/// Estwald, a 4/6 Werewolf, and Thraben Sentry is Thraben Militia, a
/// 5/4 Human Soldier, each as the Oracle prints that face. Both
/// attack: the Howlpack's 4 is dealt to the defending player and the
/// Militia's 5 is not.
///
/// What arrives after it has resolved. The rulings of 2011-09-22:
/// "Whether or not a creature is a Werewolf or a Wolf is checked only
/// as combat damage is dealt. If the creature isn't a Werewolf or a
/// Wolf at that time, its combat damage will be prevented." and
/// "Moonmist will prevent combat damage dealt by a creature that isn't
/// a Werewolf or a Wolf even if that creature wasn't on the
/// battlefield (or was a Werewolf or a Wolf) when Moonmist resolved."
/// Kessig Cagebreakers attacks and its two Wolf tokens are created
/// attacking: the 2 of each is dealt to the defending player, and the
/// Cagebreakers' 3 is not. Geist of Saint Traft attacks and its Angel
/// token is created attacking: neither the Geist's 2 nor the Angel's
/// 4 is dealt.
///
/// Damage that is not combat damage. Ashmouth Hound is blocked by a
/// 2/6 and its ability resolves: its 1 damage is marked on the
/// blocker. Then neither the Hound's 2 combat damage nor the
/// blocker's 2 is dealt: the blocker has that 1 marked, and the Hound
/// is not destroyed.
///
/// Damage that is prevented is not dealt (CR 615.1a), and what
/// triggers on its being dealt does not trigger: Stromkirk Noble
/// attacks, the defending player loses no life, nothing is on the
/// stack and the Noble has no counter.
///
/// "This turn" (514.2). Cast in the end step of the turn before the
/// attacking player's, the effect has ended by their upkeep. The turn
/// goes on through the draw step and the first main phase to combat,
/// their 2/2 attacks, and its 2 damage is dealt to the defending
/// player.
///
/// Nothing else of the game has changed in any row.
fn moonmist_meets((what, by, whose): (Mist, u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(Moonmist));
    let defender = usize::from(1 - whose);
    match what {
        Mist::TheHumansItTransforms => {
            let the_villagers = registry.the_card(Box::new(VillagersOfEstwald));
            let the_sentry = registry.the_card(Box::new(ThrabenSentry));
            let villagers = on_the_battlefield(&mut state, &registry, the_villagers, whose);
            let sentry = on_the_battlefield(&mut state, &registry, the_sentry, whose);
            at_the_beginning_of_combat_of(&mut state, whose);
            let mist = holds(&mut state, &registry, card, PlayerId(by));
            has_what_is_printed(&state, &registry, villagers, oracle::printed("Villagers of Estwald"));
            has_what_is_printed(&state, &registry, sentry, oracle::printed("Thraben Sentry"));
            let mut expected = everything(&state, &registry);

            the_mist_rises(&mut state, &registry, &mut expected, mist, by);
            has_what_is_printed(&state, &registry, villagers, oracle::printed("Howlpack of Estwald"));
            has_what_is_printed(&state, &registry, sentry, oracle::printed("Thraben Militia"));
            *expected.of(villagers) = Seen { transformed: true, power_now: Some(4), toughness_now: Some(6), ..*expected.of(villagers) };
            *expected.of(sentry) = Seen { transformed: true, power_now: Some(5), toughness_now: Some(4), ..*expected.of(sentry) };
            nothing_has_triggered(&state, &registry, &expected);

            are_declared_attackers(&mut state, &registry, &mut expected, &[villagers, sentry]);
            are_declared_blockers(&mut state, &registry, &mut expected, &[]);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            expected.players[defender].life -= 4;
            nothing_has_triggered(&state, &registry, &expected);
        }
        Mist::KessigCagebreakers | Mist::GeistOfSaintTraft => {
            let wolves = what == Mist::KessigCagebreakers;
            let its_card = registry.the_card(if wolves { Box::new(KessigCagebreakers) } else { Box::new(GeistOfSaintTraft) });
            let attacker = on_the_battlefield(&mut state, &registry, its_card, whose);
            a_card_in(&mut state, &mut registry, whose, Zone::Graveyard, true);
            a_card_in(&mut state, &mut registry, whose, Zone::Graveyard, true);
            at_the_beginning_of_combat_of(&mut state, whose);
            let mist = holds(&mut state, &registry, card, PlayerId(by));
            let mut expected = everything(&state, &registry);

            the_mist_rises(&mut state, &registry, &mut expected, mist, by);
            nothing_has_triggered(&state, &registry, &expected);

            is_declared_an_attacker(&mut state, &registry, &mut expected, attacker);
            its_trigger_waits(&state, &registry, attacker, &mut expected);
            its_trigger_resolves(&mut state, &registry, attacker, None);
            if wolves {
                are_new_tokens(&state, &registry, &mut expected, (mist, 2, whose), (2, 2), Color::Green, "Wolf", &[]);
                are_tapped_and_attacking(&state, &mut expected, mist, 2);
            } else {
                are_new_tokens(&state, &registry, &mut expected, (mist, 1, whose), (4, 4), Color::White, "Angel", &[Keyword::Flying]);
                are_tapped_and_attacking(&state, &mut expected, mist, 1);
            }
            nothing_has_triggered(&state, &registry, &expected);

            are_declared_blockers(&mut state, &registry, &mut expected, &[]);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            if wolves {
                expected.players[defender].life -= 4;
            }
            nothing_has_triggered(&state, &registry, &expected);
        }
        Mist::AshmouthHound => {
            let the_hound = registry.the_card(Box::new(AshmouthHound));
            let hound = on_the_battlefield(&mut state, &registry, the_hound, whose);
            let blocker = a_creature_of(&mut state, &mut registry, A_STOUT_CREATURE, 1 - whose);
            at_the_beginning_of_combat_of(&mut state, whose);
            let mist = holds(&mut state, &registry, card, PlayerId(by));
            let mut expected = everything(&state, &registry);

            the_mist_rises(&mut state, &registry, &mut expected, mist, by);
            nothing_has_triggered(&state, &registry, &expected);

            is_declared_an_attacker(&mut state, &registry, &mut expected, hound);
            are_declared_blockers(&mut state, &registry, &mut expected, &[(blocker, hound)]);
            its_trigger_waits(&state, &registry, hound, &mut expected);
            its_trigger_resolves(&mut state, &registry, hound, None);
            expected.of(blocker).damage = 1;
            nothing_has_triggered(&state, &registry, &expected);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            nothing_has_triggered(&state, &registry, &expected);
        }
        Mist::StromkirkNoble => {
            let the_noble = registry.the_card(Box::new(StromkirkNoble));
            let noble = on_the_battlefield(&mut state, &registry, the_noble, whose);
            at_the_beginning_of_combat_of(&mut state, whose);
            let mist = holds(&mut state, &registry, card, PlayerId(by));
            let mut expected = everything(&state, &registry);

            the_mist_rises(&mut state, &registry, &mut expected, mist, by);
            nothing_has_triggered(&state, &registry, &expected);

            is_declared_an_attacker(&mut state, &registry, &mut expected, noble);
            are_declared_blockers(&mut state, &registry, &mut expected, &[]);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            nothing_has_triggered(&state, &registry, &expected);
        }
        Mist::TheTurnAfter => {
            let creature = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
            a_library(&mut state, &mut registry, whose, 1);
            before_the_turn_of(&mut state, whose);
            let mist = holds(&mut state, &registry, card, PlayerId(by));
            let mut expected = everything(&state, &registry);

            the_mist_rises(&mut state, &registry, &mut expected, mist, by);
            nothing_has_triggered(&state, &registry, &expected);

            the_upkeep_begins(&mut state, &registry, &mut expected, whose);
            expected.effects_until_end_of_turn -= 1;
            nothing_has_triggered(&state, &registry, &expected);
            the_step_ends(&mut state, &registry, Step::Draw);
            expected.step = Step::Draw;
            expected.takes_the_top_card(whose, Zone::Hand);
            nothing_has_triggered(&state, &registry, &expected);
            the_step_ends(&mut state, &registry, Step::PrecombatMain);
            the_step_ends(&mut state, &registry, Step::BeginCombat);
            expected.step = Step::BeginCombat;
            nothing_has_triggered(&state, &registry, &expected);

            is_declared_an_attacker(&mut state, &registry, &mut expected, creature);
            are_declared_blockers(&mut state, &registry, &mut expected, &[]);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            expected.players[defender].life -= 2;
            nothing_has_triggered(&state, &registry, &expected);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    moonmist_transforms_the_humans_that_attack_and_prevents_the_damage_of_the_one_that_is_no_werewolf: moonmist_meets((Mist::TheHumansItTransforms, 0, 0));
    moonmist_of_the_defending_player_transforms_the_humans_that_attack: moonmist_meets((Mist::TheHumansItTransforms, 0, 1));
    moonmist_does_not_prevent_the_combat_damage_of_wolves_created_after_it_resolved: moonmist_meets((Mist::KessigCagebreakers, 0, 0));
    moonmist_of_the_defending_player_does_not_prevent_the_combat_damage_of_wolves_created_after_it_resolved: moonmist_meets((Mist::KessigCagebreakers, 0, 1));
    moonmist_prevents_the_combat_damage_of_an_angel_created_after_it_resolved: moonmist_meets((Mist::GeistOfSaintTraft, 1, 1));
    moonmist_does_not_prevent_damage_that_is_not_combat_damage: moonmist_meets((Mist::AshmouthHound, 0, 0));
    moonmist_leaves_stromkirk_noble_no_combat_damage_to_trigger_on: moonmist_meets((Mist::StromkirkNoble, 1, 0));
    moonmist_cast_in_its_casters_end_step_prevents_no_combat_damage_the_turn_after: moonmist_meets((Mist::TheTurnAfter, 1, 0));
    moonmist_cast_in_the_other_players_end_step_prevents_no_combat_damage_the_turn_after: moonmist_meets((Mist::TheTurnAfter, 1, 1));
}
