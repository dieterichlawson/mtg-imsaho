//! What a card's activated ability does, by hand: "{1}{R}: This creature
//! gets +2/+0 until end of turn." and its kin. Every row takes the
//! ability from what the engine offers the player it is asking, with
//! the mana of the cost the Oracle prints for it in their pool
//! (`oracle::ability_cost`), plays it through the engine's own loop and
//! has each player pass until it resolves. No row puts an ability on the
//! stack or resolves one itself. `scripts/kani/claims.tsv` has each row
//! against the lines it is of.

use super::combat::{a_creature_of, are_declared_blockers, at_the_beginning_of_combat_of, combat_damage_is_dealt, combat_ends_with_no_attack};
use super::combat::{is_asked_to_attack, is_declared_an_attacker, the_ability_of, A_GIANT, A_WHELP};
use super::dies::are_new_tokens;
use super::enters::{A_CREATURE, A_HUMAN};
use super::rules::{is_blocking, the_damage_is_divided, the_step_ends};
use super::steps::{before_the_turn_of, nothing_has_triggered, on_the_battlefield, the_upkeep_begins};
use super::*;
use crate::actions::ResolvedChoice;
use crate::cards::doom_blade::DoomBlade;
use crate::cards::isd::avacynian_priest::AvacynianPriest;
use crate::cards::isd::{gavony_township::GavonyTownship, nephalia_drownyard::NephaliaDrownyard, stensia_bloodhall::StensiaBloodhall};
use crate::cards::isd::{cellar_door::CellarDoor, deranged_assistant::DerangedAssistant, graveyard_shovel::GraveyardShovel};
use crate::cards::isd::{ghoulcallers_bell::GhoulcallersBell, tree_of_redemption::TreeOfRedemption};
use crate::cards::isd::{darkthicket_wolf::DarkthicketWolf, feral_ridgewolf::FeralRidgewolf, kessig_wolf::KessigWolf, lantern_spirit::LanternSpirit};
use crate::cards::isd::{manor_skeleton::ManorSkeleton, skeletal_grimace::SkeletalGrimace, ulvenwald_mystics::UlvenwaldMystics, victim_of_night::VictimOfNight};
use crate::state::{AwaitingAction, ResolutionChoiceKind, StackEntry};

/// A 3/3 creature card that prints nothing else.
pub(super) const A_BRUTE: Plain = Plain { name: "Plain Brute", power: Some(3), toughness: Some(3), ..A_CREATURE };
/// A 7/7 creature card with first strike that prints nothing else.
const A_LANCER: Plain = Plain { name: "Plain Lancer", keywords: &[Keyword::FirstStrike], ..A_GIANT };

/// `you` has priority: if the other player has it, they pass, and the
/// stack is as it was (CR 117.3d).
pub(super) fn comes_to_have_priority(state: &mut GameState, registry: &CardRegistry, you: PlayerId) {
    assert!(state.awaiting_action.is_none());
    if state.priority_player != Some(you) {
        let depth = state.stack.len();
        play(state, registry, &Action::PassPriority);
        assert!(state.priority_player == Some(you) && state.stack.len() == depth);
    }
}

/// The first main phase of a turn of the player `turn` names, the stack
/// empty, and `you` with priority in it: the active player has it first
/// (CR 117.3a), and if that is not `you`, has passed.
pub(super) fn has_priority_in_a_main_phase_of(state: &mut GameState, registry: &CardRegistry, you: PlayerId, turn: u8) {
    state.active_player = PlayerId(turn);
    state.step = Step::PrecombatMain;
    state.priority_player = Some(PlayerId(turn));
    comes_to_have_priority(state, registry, you);
}

/// How much mana a cost of these symbols is.
fn mana_in(symbols: &[ManaSymbol]) -> u32 {
    let mut total = 0;
    for symbol in symbols {
        total += match *symbol {
            ManaSymbol::Generic(n) => n,
            _ => 1,
        };
    }
    total
}

/// As much mana as a cost of these symbols asks for, none of it of any
/// colour, in `player`'s pool.
pub(super) fn mana_of_no_colour(state: &mut GameState, player: PlayerId, symbols: &[ManaSymbol]) {
    state.players[usize::from(player.0)].mana_pool.add(ManaType::Colorless, mana_in(symbols));
}

/// The ability of `source` with no target, the `n`th activated ability
/// the Oracle prints for the card named `name`, as the engine offers it
/// to the player with priority once the mana of its printed cost is in
/// their pool, which was empty (CR 602.1a): the action a seat would
/// play. The pool is left holding that mana.
fn is_offered_for_its_cost(state: &mut GameState, registry: &CardRegistry, source: ObjectId, (name, n): (&str, usize)) -> Action {
    let you = state.priority_player.expect("someone has priority");
    assert!(state.players[usize::from(you.0)].mana_pool.total() == 0);
    mana_for_symbols(state, you, oracle::ability_cost(name, n));
    the_ability_of(state, registry, source).expect("the engine offers the ability")
}

/// The ability of `source` with the one target `target` that the engine
/// offers the player it is asking, if it offers exactly one such.
fn the_ability_aimed_at(state: &GameState, registry: &CardRegistry, source: ObjectId, target: &Target) -> Option<Action> {
    let legal = crate::engine::legal_actions(state, registry);
    let (mut found, mut offered) = (None, 0);
    for action in &legal.actions {
        if let Action::ActivateAbility { object_id, targets, .. } = action {
            if *object_id == source && targets.len() == 1 && targets[0] == *target {
                offered += 1;
                found = Some(action.clone());
            }
        }
    }
    std::mem::forget(legal);
    assert!(offered <= 1);
    found
}

/// The ability of `source` the engine offers at `target`, or, of an
/// ability with no target, the one it offers with none.
pub(super) fn the_ability(state: &GameState, registry: &CardRegistry, source: ObjectId, target: Option<&Target>) -> Option<Action> {
    match target {
        Some(target) => the_ability_aimed_at(state, registry, source, target),
        None => the_ability_of(state, registry, source),
    }
}

/// How many abilities of `source` the engine offers the player it is
/// asking: one for each target it may be activated at.
pub(super) fn abilities_offered(state: &GameState, registry: &CardRegistry, source: ObjectId) -> usize {
    let legal = crate::engine::legal_actions(state, registry);
    let offered = legal.actions.iter().filter(|action| matches!(action, Action::ActivateAbility { object_id, .. } if *object_id == source)).count();
    std::mem::forget(legal);
    offered
}

/// Why an ability may not be activated.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Refused {
    /// One mana fewer than the cost in the pool of the player who would
    /// activate it.
    ForOneManaLess,
    /// As much mana as the cost, none of it of a colour the cost asks
    /// for.
    ForManaOfNoColour,
    /// Its source is tapped, and its cost has {T} in it.
    Tapped,
    /// Its source is a creature that came under its controller's
    /// control this turn, and its cost has {T} in it (CR 602.5a).
    TheTurnItArrives,
}

/// The player with priority is offered the `n`th activated ability the
/// Oracle prints for the card named `name`, an ability of `source`, at
/// `target` if it has a target, for its printed cost
/// ([`is_offered_for_its_cost`]); and for the reason `why` gives is not:
/// the engine does not offer it, and answered with it all the same plays
/// nothing (CR 602.2b, 601.2h). The whole game is as it was. Short of
/// its mana, the cost the engine has for the ability is then no less
/// than the printed one, and no mana of another kind pays for the
/// coloured mana in it; and no mana of the source's own pays for an
/// ability the source is tapped for.
pub(super) fn is_not_activated(state: &mut GameState, registry: &CardRegistry, source: ObjectId, (name, n): (&str, usize), target: Option<Target>, why: Refused) {
    let you = state.priority_player.expect("someone has priority");
    let cost = oracle::ability_cost(name, n);
    assert!(state.players[usize::from(you.0)].mana_pool.total() == 0);
    mana_for_symbols(state, you, cost);
    let ability = the_ability(state, registry, source, target.as_ref()).expect("the engine offers the ability");
    match why {
        Refused::ForOneManaLess => {
            state.players[usize::from(you.0)].mana_pool.empty();
            mana_for_one_less(state, you, cost);
        }
        Refused::ForManaOfNoColour => {
            assert!(cost.iter().any(|symbol| matches!(symbol, ManaSymbol::Colored(_))));
            state.players[usize::from(you.0)].mana_pool.empty();
            mana_of_no_colour(state, you, cost);
        }
        Refused::Tapped => {
            state.get_object_mut(source).expect("an object").tapped = true;
        }
        Refused::TheTurnItArrives => {
            state.get_object_mut(source).expect("an object").summoning_sick = true;
        }
    }
    assert!(abilities_offered(state, registry, source) == 0);
    let before = everything(state, registry);
    play(state, registry, &ability);
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());
    assert!(the_same(&everything(state, registry), &before));
    std::mem::forget((ability, target));
}

/// The player with priority plays `ability`, an ability of `source` the
/// engine has offered them: it is on the stack above what was there, an
/// ability of that source and theirs (CR 602.2a); every mana in their
/// pool is spent on it, so that the engine's cost for it is no more than
/// what the row put there (602.2b, 601.2h); and they have priority
/// (117.3c). `expected` is changed to that, and the whole game is as it
/// says: nothing of the ability has happened yet.
pub(super) fn is_activated(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, source: ObjectId, ability: &Action) {
    let you = state.priority_player.expect("someone has priority");
    let depth = state.stack.len();
    play(state, registry, ability);
    assert!(state.stack.len() == depth + 1 && state.awaiting_action.is_none());
    assert!(matches!(&state.stack[depth], StackEntry::Ability { source_id, activator, .. } if *source_id == source && *activator == you));
    expected.stack = depth + 1;
    expected.players[usize::from(you.0)].mana = 0;
    expected.priority = Some(you);
    assert!(the_same(&everything(state, registry), expected));
}

/// Each player passes in turn and the top of the stack resolves (CR
/// 117.4, 608.2n): `expected` is changed to a stack one entry shorter
/// and priority the active player's (117.3b), and to nothing else.
pub(super) fn the_top_resolves(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything) {
    all_pass(state, registry);
    expected.stack -= 1;
    expected.priority = Some(state.active_player);
}

/// A creature card with one activated ability, which gives the creature
/// itself something until end of turn.
#[derive(Clone, Copy)]
struct Wolf {
    name: &'static str,
    /// The power and toughness the ability gives it.
    gets: (i32, i32),
    /// The keywords the ability gives it.
    gains: &'static [Keyword],
    /// "Activate only once each turn."
    once_each_turn: bool,
}

/// "{1}{R}: This creature gets +2/+0 until end of turn."
const FERAL_RIDGEWOLF: Wolf = Wolf { name: "Feral Ridgewolf", gets: (2, 0), gains: &[], once_each_turn: false };
/// "{2}{G}: This creature gets +2/+2 until end of turn. Activate only
/// once each turn."
const DARKTHICKET_WOLF: Wolf = Wolf { name: "Darkthicket Wolf", gets: (2, 2), gains: &[], once_each_turn: true };
/// "{1}{R}: This creature gains first strike until end of turn."
const KESSIG_WOLF: Wolf = Wolf { name: "Kessig Wolf", gets: (0, 0), gains: &[Keyword::FirstStrike], once_each_turn: false };

impl Wolf {
    fn card(self) -> Box<dyn CardBehavior> {
        match self.name {
            "Feral Ridgewolf" => Box::new(FeralRidgewolf),
            "Darkthicket Wolf" => Box::new(DarkthicketWolf),
            _ => Box::new(KessigWolf),
        }
    }
}

/// The permanent `id` of `wolf` is what the Oracle prints with its
/// ability resolved `times` times this turn: the printed power and
/// toughness and what the ability gives for each time; and each of the
/// engine's keywords exactly if the Oracle prints it for the card or,
/// the ability having resolved, the ability gives it.
fn the_wolf_is(state: &GameState, registry: &CardRegistry, wolf: Wolf, id: ObjectId, times: i32) {
    let printed = oracle::printed(wolf.name);
    assert!(state.effective_power(id, registry) == printed.power.map(|p| p + wolf.gets.0 * times));
    assert!(state.effective_toughness(id, registry) == printed.toughness.map(|t| t + wolf.gets.1 * times));
    for k in Keyword::ALL {
        let has = printed.keywords.contains(&k) || printed.with_its_own.contains(&k) || (times > 0 && wolf.gains.contains(&k));
        assert!(state.has_keyword(id, k, registry) == has);
    }
}

/// The controller of the permanent `id` of `wolf`, who has priority and
/// an empty pool, is offered its ability for the cost the Oracle prints
/// and plays it ([`is_offered_for_its_cost`], [`is_activated`]); each
/// player passes and it resolves. `expected` is changed to that: the
/// creature has that much more power and toughness, and one effect more
/// lasts until end of turn. The action that was played.
fn is_pumped(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, wolf: Wolf, id: ObjectId) -> Action {
    let ability = is_offered_for_its_cost(state, registry, id, (wolf.name, 0));
    is_activated(state, registry, expected, id, &ability);
    the_top_resolves(state, registry, expected);
    has_been_pumped(expected, wolf, id, 1);
    ability
}

/// `expected` with the ability of `wolf` resolved `times` more times
/// for the permanent `id`, or, where `times` is less than none, with as
/// many of those effects ended.
fn has_been_pumped(expected: &mut Everything, wolf: Wolf, id: ObjectId, times: i32) {
    let seen = expected.of(id);
    seen.power_now = seen.power_now.map(|p| p + wolf.gets.0 * times);
    seen.toughness_now = seen.toughness_now.map(|t| t + wolf.gets.1 * times);
    if times > 0 {
        expected.effects_until_end_of_turn += 1;
    } else {
        expected.effects_until_end_of_turn -= 1;
    }
}

/// How a row of [`pumps_itself`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Pump {
    /// Its controller activates the ability in their own main phase.
    Once,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// In their own main phase, and again once it has resolved.
    Twice,
    NotForOneManaLess,
    NotForManaOfNoColour,
    /// In the second player's end step, and the turn ends.
    UntilEndOfTurn,
}

/// A creature with one activated ability that gives it something until
/// end of turn, on the battlefield under the player `whose` names, a
/// plain creature of each player's beside it. It has what the Oracle
/// prints for it and nothing of its ability.
///
/// Its controller has priority, in their own main phase or in the other
/// player's, the other player having passed to them (CR 117.1b), with
/// the mana of the ability's printed cost in their pool. The engine
/// offers them the ability; played, it is on the stack with that mana
/// spent and nothing else changed ([`is_activated`]); each player
/// passes, it resolves, and the creature has what the text gives it:
/// that much more power and toughness as the layers have it (613.4c),
/// the keyword, and no keyword besides those it prints. Nothing else of
/// the game has changed.
///
/// Activated a second time the same turn, it has as much again; or, of
/// a text with "Activate only once each turn.", the engine does not
/// offer it again, with the first on the stack or once it has resolved,
/// the mana for it in the pool; and played all the same nothing changes
/// (602.5b).
///
/// It is not offered, and played all the same nothing changes, for one
/// mana less than the printed cost, nor for as much mana with none of
/// the colour the cost asks for ([`is_not_activated`]).
///
/// Activated in the second player's end step, the effect ends with that
/// turn (514.2): in the upkeep of the next the creature is as printed
/// again. An ability to activate only once each turn is offered again in
/// that turn, and resolves as it did.
fn pumps_itself((wolf, how, whose): (Wolf, Pump, u8)) {
    let (mut registry, mut state, card) = board(wolf.card());
    let you = PlayerId(whose);
    let id = on_the_battlefield(&mut state, &registry, card, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    has_what_is_printed(&state, &registry, id, oracle::printed(wolf.name));
    the_wolf_is(&state, &registry, wolf, id, 0);

    match how {
        Pump::Once | Pump::InTheOtherPlayersTurn => {
            let turn = if how == Pump::InTheOtherPlayersTurn { 1 - whose } else { whose };
            has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
            let mut expected = everything(&state, &registry);
            let ability = is_pumped(&mut state, &registry, &mut expected, wolf, id);
            nothing_has_triggered(&state, &registry, &expected);
            the_wolf_is(&state, &registry, wolf, id, 1);
            std::mem::forget(ability);
        }
        Pump::Twice if wolf.once_each_turn => {
            has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
            let mut expected = everything(&state, &registry);
            let cost = oracle::ability_cost(wolf.name, 0);
            let ability = is_offered_for_its_cost(&mut state, &registry, id, (wolf.name, 0));
            is_activated(&mut state, &registry, &mut expected, id, &ability);
            // The mana for a second, with the first on the stack.
            mana_for_symbols(&mut state, you, cost);
            expected.players[usize::from(whose)].mana = mana_in(cost);
            assert!(the_ability_of(&state, &registry, id).is_none());
            play(&mut state, &registry, &ability);
            assert!(the_same(&everything(&state, &registry), &expected));
            the_top_resolves(&mut state, &registry, &mut expected);
            has_been_pumped(&mut expected, wolf, id, 1);
            nothing_has_triggered(&state, &registry, &expected);
            // And with the first resolved.
            assert!(the_ability_of(&state, &registry, id).is_none());
            play(&mut state, &registry, &ability);
            nothing_has_triggered(&state, &registry, &expected);
            the_wolf_is(&state, &registry, wolf, id, 1);
            std::mem::forget(ability);
        }
        Pump::Twice => {
            has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
            let mut expected = everything(&state, &registry);
            let first = is_pumped(&mut state, &registry, &mut expected, wolf, id);
            nothing_has_triggered(&state, &registry, &expected);
            let second = is_pumped(&mut state, &registry, &mut expected, wolf, id);
            nothing_has_triggered(&state, &registry, &expected);
            the_wolf_is(&state, &registry, wolf, id, 2);
            std::mem::forget((first, second));
        }
        Pump::NotForOneManaLess | Pump::NotForManaOfNoColour => {
            has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
            let why = if how == Pump::NotForOneManaLess { Refused::ForOneManaLess } else { Refused::ForManaOfNoColour };
            is_not_activated(&mut state, &registry, id, (wolf.name, 0), None, why);
            the_wolf_is(&state, &registry, wolf, id, 0);
        }
        Pump::UntilEndOfTurn => {
            before_the_turn_of(&mut state, 0);
            comes_to_have_priority(&mut state, &registry, you);
            let mut expected = everything(&state, &registry);
            let ability = is_pumped(&mut state, &registry, &mut expected, wolf, id);
            nothing_has_triggered(&state, &registry, &expected);
            the_wolf_is(&state, &registry, wolf, id, 1);
            the_upkeep_begins(&mut state, &registry, &mut expected, 0);
            has_been_pumped(&mut expected, wolf, id, -1);
            nothing_has_triggered(&state, &registry, &expected);
            the_wolf_is(&state, &registry, wolf, id, 0);
            if wolf.once_each_turn {
                comes_to_have_priority(&mut state, &registry, you);
                let again = is_pumped(&mut state, &registry, &mut expected, wolf, id);
                nothing_has_triggered(&state, &registry, &expected);
                the_wolf_is(&state, &registry, wolf, id, 1);
                std::mem::forget(again);
            }
            std::mem::forget(ability);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    feral_ridgewolf_gets_two_more_power_until_end_of_turn: pumps_itself((FERAL_RIDGEWOLF, Pump::Once, 0));
    feral_ridgewolf_of_the_second_player_gets_two_more_power: pumps_itself((FERAL_RIDGEWOLF, Pump::Once, 1));
    feral_ridgewolf_gets_two_more_power_in_the_other_players_turn: pumps_itself((FERAL_RIDGEWOLF, Pump::InTheOtherPlayersTurn, 0));
    feral_ridgewolf_gets_four_more_power_for_its_ability_twice: pumps_itself((FERAL_RIDGEWOLF, Pump::Twice, 0));
    feral_ridgewolf_is_not_given_power_for_one_mana_less: pumps_itself((FERAL_RIDGEWOLF, Pump::NotForOneManaLess, 0));
    feral_ridgewolf_is_not_given_power_for_mana_of_no_colour: pumps_itself((FERAL_RIDGEWOLF, Pump::NotForManaOfNoColour, 0));
    feral_ridgewolf_has_its_printed_power_again_in_the_next_turn: pumps_itself((FERAL_RIDGEWOLF, Pump::UntilEndOfTurn, 0));
    feral_ridgewolf_of_the_second_player_has_its_printed_power_again_in_the_next_turn: pumps_itself((FERAL_RIDGEWOLF, Pump::UntilEndOfTurn, 1));
    darkthicket_wolf_gets_two_more_power_and_toughness_until_end_of_turn: pumps_itself((DARKTHICKET_WOLF, Pump::Once, 0));
    darkthicket_wolf_of_the_second_player_gets_two_more_power_and_toughness: pumps_itself((DARKTHICKET_WOLF, Pump::Once, 1));
    darkthicket_wolf_gets_two_more_power_and_toughness_in_the_other_players_turn: pumps_itself((DARKTHICKET_WOLF, Pump::InTheOtherPlayersTurn, 0));
    darkthicket_wolf_is_not_offered_its_ability_twice_in_a_turn: pumps_itself((DARKTHICKET_WOLF, Pump::Twice, 0));
    darkthicket_wolf_of_the_second_player_is_not_offered_its_ability_twice_in_a_turn: pumps_itself((DARKTHICKET_WOLF, Pump::Twice, 1));
    darkthicket_wolf_is_not_given_power_and_toughness_for_one_mana_less: pumps_itself((DARKTHICKET_WOLF, Pump::NotForOneManaLess, 0));
    darkthicket_wolf_is_not_given_power_and_toughness_for_mana_of_no_colour: pumps_itself((DARKTHICKET_WOLF, Pump::NotForManaOfNoColour, 0));
    darkthicket_wolf_is_as_printed_in_the_next_turn_and_is_offered_its_ability_again: pumps_itself((DARKTHICKET_WOLF, Pump::UntilEndOfTurn, 0));
    darkthicket_wolf_of_the_second_player_is_as_printed_in_the_next_turn_and_is_offered_its_ability_again: pumps_itself((DARKTHICKET_WOLF, Pump::UntilEndOfTurn, 1));
    kessig_wolf_gains_first_strike_until_end_of_turn: pumps_itself((KESSIG_WOLF, Pump::Once, 0));
    kessig_wolf_of_the_second_player_gains_first_strike: pumps_itself((KESSIG_WOLF, Pump::Once, 1));
    kessig_wolf_gains_first_strike_in_the_other_players_turn: pumps_itself((KESSIG_WOLF, Pump::InTheOtherPlayersTurn, 0));
    kessig_wolf_has_first_strike_for_its_ability_twice: pumps_itself((KESSIG_WOLF, Pump::Twice, 0));
    kessig_wolf_does_not_gain_first_strike_for_one_mana_less: pumps_itself((KESSIG_WOLF, Pump::NotForOneManaLess, 0));
    kessig_wolf_does_not_gain_first_strike_for_mana_of_no_colour: pumps_itself((KESSIG_WOLF, Pump::NotForManaOfNoColour, 0));
    kessig_wolf_has_no_first_strike_in_the_next_turn: pumps_itself((KESSIG_WOLF, Pump::UntilEndOfTurn, 0));
    kessig_wolf_of_the_second_player_has_no_first_strike_in_the_next_turn: pumps_itself((KESSIG_WOLF, Pump::UntilEndOfTurn, 1));
}

a_colour_short! { Red
    feral_ridgewolf_is_not_given_power_with_colourless_for_its_red: pumps_itself((FERAL_RIDGEWOLF, Pump::NotForOneManaLess, 0));
    kessig_wolf_does_not_gain_first_strike_with_colourless_for_its_red: pumps_itself((KESSIG_WOLF, Pump::NotForOneManaLess, 0));
}

a_colour_short! { Green
    darkthicket_wolf_is_not_given_power_and_toughness_with_colourless_for_its_green: pumps_itself((DARKTHICKET_WOLF, Pump::NotForOneManaLess, 0));
}

/// Feral Ridgewolf, a 1/2 with trample and "{1}{R}: This creature gets
/// +2/+0 until end of turn.", attacks for the player `whose` names, and
/// the other player's 1/1 blocks it.
///
/// With blockers declared its controller activates the ability, if the
/// row is `pumped`, and it resolves ([`is_pumped`]). Combat damage is
/// then dealt. As a 3/2 it has more power than is lethal to its blocker,
/// and the engine asks its controller how its damage is assigned; they
/// assign the blocker lethal damage and no more, and the other 2 is
/// dealt to the defending player (CR 702.19b). As a 1/2 it has no more
/// than that, the engine asks nothing, and the player is dealt none.
/// Either way the 1/1 is destroyed and its 1 damage is marked on the
/// Ridgewolf, and nothing else of the game has changed.
fn feral_ridgewolf_in_combat((pumped, whose): (bool, u8)) {
    let wolf = FERAL_RIDGEWOLF;
    let (mut registry, mut state, card) = board(wolf.card());
    let id = on_the_battlefield(&mut state, &registry, card, whose);
    let whelp = a_creature_of(&mut state, &mut registry, A_WHELP, 1 - whose);
    at_the_beginning_of_combat_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    is_declared_an_attacker(&mut state, &registry, &mut expected, id);
    are_declared_blockers(&mut state, &registry, &mut expected, &[(whelp, id)]);
    if pumped {
        let ability = is_pumped(&mut state, &registry, &mut expected, wolf, id);
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget(ability);
    }
    the_step_ends(&mut state, &registry, Step::CombatDamage);
    the_damage_is_divided(&mut state, &registry, id, pumped.then_some(0));
    to_the_next_decision(&mut state, &registry);

    expected.step = Step::CombatDamage;
    expected.is_buried(whelp, 1 - whose);
    expected.a_creature_died = true;
    expected.of(id).damage = 1;
    if pumped {
        expected.players[usize::from(1 - whose)].life -= 2;
    }
    nothing_has_triggered(&state, &registry, &expected);
    the_wolf_is(&state, &registry, wolf, id, i32::from(pumped));
    std::mem::forget((registry, state));
}

/// Darkthicket Wolf, a 2/2 with "{2}{G}: This creature gets +2/+2 until
/// end of turn. Activate only once each turn.", under the player `whose`
/// names, blocks the other player's attacking 3/3.
///
/// As printed it is dealt 3 damage, which is lethal to it, and is
/// destroyed; its 2 is marked on the 3/3. If the row is `pumped`, its
/// controller, the active player having passed to them with blockers
/// declared, activates the ability and it resolves ([`is_pumped`]): as a
/// 4/4 it destroys the 3/3 and has 3 damage marked on it, which is not
/// lethal to it (CR 704.5g). The turn then ends. The damage marked on
/// it is removed as the effect ends, at once (514.2), and it is not
/// destroyed: in its controller's upkeep it is the 2/2 the Oracle
/// prints, undamaged. Nothing else of the game has changed.
fn darkthicket_wolf_in_combat((pumped, whose): (bool, u8)) {
    let wolf = DARKTHICKET_WOLF;
    let (mut registry, mut state, card) = board(wolf.card());
    let you = PlayerId(whose);
    let id = on_the_battlefield(&mut state, &registry, card, whose);
    let brute = a_creature_of(&mut state, &mut registry, A_BRUTE, 1 - whose);
    state.is_first_turn = false;
    at_the_beginning_of_combat_of(&mut state, 1 - whose);
    let mut expected = everything(&state, &registry);

    is_declared_an_attacker(&mut state, &registry, &mut expected, brute);
    are_declared_blockers(&mut state, &registry, &mut expected, &[(id, brute)]);
    if !pumped {
        combat_damage_is_dealt(&mut state, &registry, &mut expected);
        expected.is_buried(id, whose);
        expected.a_creature_died = true;
        expected.of(brute).damage = 2;
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    }
    comes_to_have_priority(&mut state, &registry, you);
    let ability = is_pumped(&mut state, &registry, &mut expected, wolf, id);
    nothing_has_triggered(&state, &registry, &expected);
    combat_damage_is_dealt(&mut state, &registry, &mut expected);
    expected.is_buried(brute, 1 - whose);
    expected.a_creature_died = true;
    expected.of(id).damage = 3;
    nothing_has_triggered(&state, &registry, &expected);
    the_wolf_is(&state, &registry, wolf, id, 1);

    the_step_ends(&mut state, &registry, Step::EndCombat);
    the_step_ends(&mut state, &registry, Step::PostcombatMain);
    the_step_ends(&mut state, &registry, Step::EndStep);
    expected.step = Step::EndStep;
    nothing_has_triggered(&state, &registry, &expected);
    the_upkeep_begins(&mut state, &registry, &mut expected, whose);
    has_been_pumped(&mut expected, wolf, id, -1);
    expected.of(id).damage = 0;
    expected.a_creature_died = false;
    nothing_has_triggered(&state, &registry, &expected);
    the_wolf_is(&state, &registry, wolf, id, 0);
    std::mem::forget((registry, state, ability));
}

/// Kessig Wolf, a 3/1 with "{1}{R}: This creature gains first strike
/// until end of turn.", attacks for the player `whose` names, and the
/// other player's 2/2 blocks it.
///
/// As printed each deals its damage to the other at once and both are
/// destroyed (CR 510.2, 704.5g). If the row is `pumped`, its controller
/// activates the ability with blockers declared and it resolves
/// ([`is_pumped`]): the Wolf deals its 3 in a combat damage step of its
/// own, the 2/2 is destroyed before it has dealt any, and in the second
/// combat damage step nothing is left to deal damage to the Wolf
/// (510.4, 702.7b). It is undamaged, and nothing else of the game has
/// changed.
fn kessig_wolf_in_combat((pumped, whose): (bool, u8)) {
    let wolf = KESSIG_WOLF;
    let (mut registry, mut state, card) = board(wolf.card());
    let id = on_the_battlefield(&mut state, &registry, card, whose);
    let bear = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    at_the_beginning_of_combat_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    is_declared_an_attacker(&mut state, &registry, &mut expected, id);
    are_declared_blockers(&mut state, &registry, &mut expected, &[(bear, id)]);
    if pumped {
        let ability = is_pumped(&mut state, &registry, &mut expected, wolf, id);
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget(ability);
    }
    combat_damage_is_dealt(&mut state, &registry, &mut expected);
    expected.is_buried(bear, 1 - whose);
    expected.a_creature_died = true;
    if pumped {
        nothing_has_triggered(&state, &registry, &expected);
        the_step_ends(&mut state, &registry, Step::CombatDamage);
        to_the_next_decision(&mut state, &registry);
        the_wolf_is(&state, &registry, wolf, id, 1);
    } else {
        expected.is_buried(id, whose);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    feral_ridgewolf_given_power_once_blocked_tramples_over_its_blocker: feral_ridgewolf_in_combat((true, 0));
    feral_ridgewolf_of_the_second_player_given_power_once_blocked_tramples_over_its_blocker: feral_ridgewolf_in_combat((true, 1));
    feral_ridgewolf_as_printed_deals_no_damage_past_a_blocker_it_only_kills: feral_ridgewolf_in_combat((false, 0));
    darkthicket_wolf_given_toughness_survives_a_three_three_and_the_end_of_the_turn: darkthicket_wolf_in_combat((true, 0));
    darkthicket_wolf_of_the_second_player_given_toughness_survives_a_three_three_and_the_end_of_the_turn: darkthicket_wolf_in_combat((true, 1));
    darkthicket_wolf_as_printed_is_destroyed_by_a_three_three: darkthicket_wolf_in_combat((false, 0));
    kessig_wolf_given_first_strike_kills_its_blocker_before_it_is_dealt_damage: kessig_wolf_in_combat((true, 0));
    kessig_wolf_of_the_second_player_given_first_strike_kills_its_blocker_first: kessig_wolf_in_combat((true, 1));
    kessig_wolf_as_printed_and_its_blocker_destroy_each_other: kessig_wolf_in_combat((false, 0));
}

/// Which card's "Regenerate this creature." a row is of.
#[derive(Clone, Copy, PartialEq)]
enum Regenerator {
    /// "{1}{B}: Regenerate this creature.", of a 1/1.
    ManorSkeleton,
    /// The back face of Ulvenwald Mystics, a 5/5 Werewolf: "{G}:
    /// Regenerate this creature."
    UlvenwaldPrimordials,
    /// An Aura on a plain 2/2: "Enchanted creature gets +1/+1 and has
    /// \"{B}: Regenerate this creature.\""
    SkeletalGrimace,
}

/// The creature of a row of [`regenerates`].
#[derive(Clone, Copy)]
struct Shielded {
    creature: ObjectId,
    /// The Aura it has its ability from, if it has it from one.
    aura: Option<ObjectId>,
    /// The name the Oracle prints the ability under.
    name: &'static str,
    /// The combat damage it deals: its power.
    power: u32,
}

/// A board with that creature on it under the player `whose` names,
/// there since before this turn, with what the Oracle prints: Manor
/// Skeleton; Ulvenwald Mystics with its back face up, which is Ulvenwald
/// Primordials; or a plain 2/2 with Skeletal Grimace attached to it,
/// both under the same player, a 3/3 for it.
fn a_regenerator(which: Regenerator, whose: u8) -> (CardRegistry, GameState, Shielded) {
    match which {
        Regenerator::ManorSkeleton => {
            let (registry, mut state, card) = board(Box::new(ManorSkeleton));
            let creature = on_the_battlefield(&mut state, &registry, card, whose);
            has_what_is_printed(&state, &registry, creature, oracle::printed("Manor Skeleton"));
            (registry, state, Shielded { creature, aura: None, name: "Manor Skeleton", power: 1 })
        }
        Regenerator::UlvenwaldPrimordials => {
            let (registry, mut state, card) = board(Box::new(UlvenwaldMystics));
            let creature = on_the_battlefield(&mut state, &registry, card, whose);
            state.get_object_mut(creature).expect("just created").is_transformed = true;
            has_what_is_printed(&state, &registry, creature, oracle::printed("Ulvenwald Primordials"));
            (registry, state, Shielded { creature, aura: None, name: "Ulvenwald Primordials", power: 5 })
        }
        Regenerator::SkeletalGrimace => {
            let (mut registry, mut state, card) = board(Box::new(SkeletalGrimace));
            let creature = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
            let aura = on_the_battlefield(&mut state, &registry, card, whose);
            state.attach(aura, creature);
            has_what_is_printed(&state, &registry, aura, oracle::printed("Skeletal Grimace"));
            assert!(state.effective_power(creature, &registry) == Some(3) && state.effective_toughness(creature, &registry) == Some(3));
            (registry, state, Shielded { creature, aura: Some(aura), name: "Skeletal Grimace", power: 3 })
        }
    }
}

/// The controller of `it`, who has priority and an empty pool, is
/// offered its ability for the cost the Oracle prints and plays it;
/// each player passes and it resolves ([`is_offered_for_its_cost`],
/// [`is_activated`]). `expected` is changed to that: the creature has
/// one regeneration shield more (CR 701.19a, c).
fn is_shielded(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, it: Shielded) {
    let ability = is_offered_for_its_cost(state, registry, it.creature, (it.name, 0));
    is_activated(state, registry, expected, it.creature, &ability);
    the_top_resolves(state, registry, expected);
    expected.of(it.creature).shields += 1;
    std::mem::forget(ability);
}

/// `expected` with `it` regenerated in place of destroyed (CR 701.19a):
/// still on the battlefield, all damage marked on it removed, tapped,
/// and one shield fewer on it.
fn has_regenerated(expected: &mut Everything, it: Shielded) {
    let seen = expected.of(it.creature);
    seen.tapped = true;
    seen.damage = 0;
    seen.shields -= 1;
}

/// `expected` with `it` destroyed: in its owner `player`'s graveyard,
/// and after it the Aura that was on it (CR 704.5m).
fn has_been_destroyed(expected: &mut Everything, it: Shielded, player: u8) {
    expected.is_buried(it.creature, player);
    if let Some(aura) = it.aura {
        expected.is_buried(aura, player);
    }
    expected.a_creature_died = true;
}

/// How a row of [`regenerates`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Regenerate {
    /// Its controller activates the ability in their own main phase.
    Once,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    NotForOneManaLess,
    NotForManaOfNoColour,
    /// The other player casts a spell that destroys it, in their own
    /// main phase, and nothing is done about it.
    IsDestroyed,
    /// Its controller activates the ability in their own main phase and
    /// passes; the other player casts that spell at it.
    ThenIsDestroyed,
    /// The same, the ability activated twice.
    TwiceThenIsDestroyed,
    /// The other player casts that spell in their own main phase, and
    /// its controller activates the ability with the spell on the stack.
    InResponse,
    /// It blocks the other player's 7/7, and nothing is done about it.
    BlocksAGiant,
    /// The same, its controller activating the ability once it blocks.
    ShieldedBlocksAGiant,
    /// The same, the 7/7 with first strike.
    ShieldedBlocksAFirstStriker,
    /// In the second player's end step, and the turn ends.
    UntilEndOfTurn,
}

/// A creature with "Regenerate this creature." for a mana cost, its own
/// or an Aura's ([`a_regenerator`]), under the player `whose` names, a
/// plain creature of the other player's beside it.
///
/// Its controller, with priority in either player's main phase and the
/// mana of the printed cost in their pool, is offered the ability;
/// played, it is on the stack with that mana spent ([`is_activated`]);
/// resolved, the creature has a regeneration shield and nothing else of
/// the game has changed (CR 701.19a). It is not offered for one mana
/// less than the printed cost, nor for as much mana of no colour
/// ([`is_not_activated`]).
///
/// The other player casts a spell that destroys it: Victim of Night,
/// "Destroy target non-Vampire, non-Werewolf, non-Zombie creature.", or,
/// of the Werewolf, Doom Blade, "Destroy target nonblack creature."
/// Unshielded it is destroyed, and the Aura on it follows it to the
/// graveyard (704.5m). Shielded, before the spell is cast or with the
/// spell on the stack, it regenerates: it is still on the battlefield,
/// tapped, with one shield fewer, the Aura still on it (701.19a). With
/// two shields one is left.
///
/// It blocks a 7/7. Unshielded it is destroyed, its own damage marked
/// on the 7/7. Shielded once it blocks, its controller having received
/// priority from the active player, it deals that damage and
/// regenerates: the 7 damage is removed from it, it is tapped, and it is
/// no longer blocking (506.4). And blocking a 7/7 with first strike it
/// regenerates in the first combat damage step and is removed from
/// combat before the second: it deals no damage, and the 7/7, still a
/// blocked creature with nothing blocking it, deals none to the
/// defending player (509.1h, 510.1c).
///
/// A shield not used ends with the turn (701.19a: "this turn"; 514.2):
/// put up in the second player's end step, it is gone in the upkeep of
/// the next turn. Nothing else of the game has changed in any row.
fn regenerates((which, how, whose): (Regenerator, Regenerate, u8)) {
    let (mut registry, mut state, it) = a_regenerator(which, whose);
    let (you, other) = (PlayerId(whose), PlayerId(1 - whose));
    a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);

    match how {
        Regenerate::Once | Regenerate::InTheOtherPlayersTurn => {
            let turn = if how == Regenerate::InTheOtherPlayersTurn { 1 - whose } else { whose };
            has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
            let mut expected = everything(&state, &registry);
            is_shielded(&mut state, &registry, &mut expected, it);
            nothing_has_triggered(&state, &registry, &expected);
        }
        Regenerate::NotForOneManaLess | Regenerate::NotForManaOfNoColour => {
            has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
            let why = if how == Regenerate::NotForOneManaLess { Refused::ForOneManaLess } else { Refused::ForManaOfNoColour };
            is_not_activated(&mut state, &registry, it.creature, (it.name, 0), None, why);
        }
        Regenerate::IsDestroyed | Regenerate::ThenIsDestroyed | Regenerate::TwiceThenIsDestroyed | Regenerate::InResponse => {
            let werewolf = which == Regenerator::UlvenwaldPrimordials;
            let a_spell: Box<dyn CardBehavior> = if werewolf { Box::new(DoomBlade) } else { Box::new(VictimOfNight) };
            let a_spell = registry.the_card(a_spell);
            let in_your_turn = how == Regenerate::ThenIsDestroyed || how == Regenerate::TwiceThenIsDestroyed;
            let active = if in_your_turn { you } else { other };
            state.active_player = active;
            state.step = Step::PrecombatMain;
            state.priority_player = Some(active);
            let spell = holds(&mut state, &registry, a_spell, other);
            let mut expected = everything(&state, &registry);
            let cast = Cast { by: 1 - whose, flashback: false };
            match how {
                Regenerate::IsDestroyed => {
                    cast_and_resolve(&mut state, &registry, spell, vec![Target::Object(it.creature)]);
                    has_been_destroyed(&mut expected, it, whose);
                }
                Regenerate::InResponse => {
                    casts(&mut state, &registry, spell, vec![Target::Object(it.creature)]);
                    expected.of(spell).zone = Zone::Stack;
                    expected.players[usize::from(1 - whose)].mana = 0;
                    expected.stack = 1;
                    assert!(the_same(&everything(&state, &registry), &expected));
                    comes_to_have_priority(&mut state, &registry, you);
                    is_shielded(&mut state, &registry, &mut expected, it);
                    assert!(the_same(&everything(&state, &registry), &expected));
                    the_top_resolves(&mut state, &registry, &mut expected);
                    has_regenerated(&mut expected, it);
                }
                _ => {
                    is_shielded(&mut state, &registry, &mut expected, it);
                    if how == Regenerate::TwiceThenIsDestroyed {
                        is_shielded(&mut state, &registry, &mut expected, it);
                    }
                    nothing_has_triggered(&state, &registry, &expected);
                    comes_to_have_priority(&mut state, &registry, other);
                    cast_and_resolve(&mut state, &registry, spell, vec![Target::Object(it.creature)]);
                    has_regenerated(&mut expected, it);
                }
            }
            expected.has_resolved(spell, cast, active);
            nothing_has_triggered(&state, &registry, &expected);
        }
        Regenerate::BlocksAGiant | Regenerate::ShieldedBlocksAGiant | Regenerate::ShieldedBlocksAFirstStriker => {
            let strikes_first = how == Regenerate::ShieldedBlocksAFirstStriker;
            let giant = a_creature_of(&mut state, &mut registry, if strikes_first { A_LANCER } else { A_GIANT }, 1 - whose);
            at_the_beginning_of_combat_of(&mut state, 1 - whose);
            let mut expected = everything(&state, &registry);
            is_declared_an_attacker(&mut state, &registry, &mut expected, giant);
            are_declared_blockers(&mut state, &registry, &mut expected, &[(it.creature, giant)]);
            if how != Regenerate::BlocksAGiant {
                comes_to_have_priority(&mut state, &registry, you);
                is_shielded(&mut state, &registry, &mut expected, it);
                nothing_has_triggered(&state, &registry, &expected);
            }
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            if how == Regenerate::BlocksAGiant {
                expected.of(giant).damage = it.power;
                has_been_destroyed(&mut expected, it, whose);
            } else {
                has_regenerated(&mut expected, it);
                assert!(!is_blocking(&state, it.creature, giant));
                if strikes_first {
                    nothing_has_triggered(&state, &registry, &expected);
                    the_step_ends(&mut state, &registry, Step::CombatDamage);
                    to_the_next_decision(&mut state, &registry);
                } else {
                    expected.of(giant).damage = it.power;
                }
            }
            nothing_has_triggered(&state, &registry, &expected);
        }
        Regenerate::UntilEndOfTurn => {
            before_the_turn_of(&mut state, 0);
            comes_to_have_priority(&mut state, &registry, you);
            let mut expected = everything(&state, &registry);
            is_shielded(&mut state, &registry, &mut expected, it);
            nothing_has_triggered(&state, &registry, &expected);
            the_upkeep_begins(&mut state, &registry, &mut expected, 0);
            expected.of(it.creature).shields = 0;
            nothing_has_triggered(&state, &registry, &expected);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    manor_skeleton_has_a_regeneration_shield_for_its_ability: regenerates((Regenerator::ManorSkeleton, Regenerate::Once, 0));
    manor_skeleton_of_the_second_player_has_a_regeneration_shield_for_its_ability: regenerates((Regenerator::ManorSkeleton, Regenerate::Once, 1));
    manor_skeleton_has_a_regeneration_shield_in_the_other_players_turn: regenerates((Regenerator::ManorSkeleton, Regenerate::InTheOtherPlayersTurn, 0));
    manor_skeleton_is_not_shielded_for_one_mana_less: regenerates((Regenerator::ManorSkeleton, Regenerate::NotForOneManaLess, 0));
    manor_skeleton_is_not_shielded_for_mana_of_no_colour: regenerates((Regenerator::ManorSkeleton, Regenerate::NotForManaOfNoColour, 0));
    manor_skeleton_unshielded_is_destroyed_by_victim_of_night: regenerates((Regenerator::ManorSkeleton, Regenerate::IsDestroyed, 0));
    manor_skeleton_regenerates_from_victim_of_night: regenerates((Regenerator::ManorSkeleton, Regenerate::ThenIsDestroyed, 0));
    manor_skeleton_of_the_second_player_regenerates_from_victim_of_night: regenerates((Regenerator::ManorSkeleton, Regenerate::ThenIsDestroyed, 1));
    manor_skeleton_with_two_shields_has_one_left_after_victim_of_night: regenerates((Regenerator::ManorSkeleton, Regenerate::TwiceThenIsDestroyed, 0));
    manor_skeleton_regenerates_for_its_ability_in_response_to_victim_of_night: regenerates((Regenerator::ManorSkeleton, Regenerate::InResponse, 0));
    manor_skeleton_unshielded_is_destroyed_blocking_a_seven_seven: regenerates((Regenerator::ManorSkeleton, Regenerate::BlocksAGiant, 0));
    manor_skeleton_regenerates_blocking_a_seven_seven_and_is_removed_from_combat: regenerates((Regenerator::ManorSkeleton, Regenerate::ShieldedBlocksAGiant, 0));
    manor_skeleton_of_the_second_player_regenerates_blocking_a_seven_seven: regenerates((Regenerator::ManorSkeleton, Regenerate::ShieldedBlocksAGiant, 1));
    manor_skeleton_that_regenerates_from_first_strike_damage_deals_none: regenerates((Regenerator::ManorSkeleton, Regenerate::ShieldedBlocksAFirstStriker, 0));
    manor_skeleton_has_no_shield_left_in_the_next_turn: regenerates((Regenerator::ManorSkeleton, Regenerate::UntilEndOfTurn, 0));
    manor_skeleton_of_the_second_player_has_no_shield_left_in_the_next_turn: regenerates((Regenerator::ManorSkeleton, Regenerate::UntilEndOfTurn, 1));
    ulvenwald_primordials_has_a_regeneration_shield_for_its_ability: regenerates((Regenerator::UlvenwaldPrimordials, Regenerate::Once, 0));
    ulvenwald_primordials_of_the_second_player_has_a_regeneration_shield_for_its_ability: regenerates((Regenerator::UlvenwaldPrimordials, Regenerate::Once, 1));
    ulvenwald_primordials_has_a_regeneration_shield_in_the_other_players_turn: regenerates((Regenerator::UlvenwaldPrimordials, Regenerate::InTheOtherPlayersTurn, 0));
    ulvenwald_primordials_is_not_shielded_for_no_mana: regenerates((Regenerator::UlvenwaldPrimordials, Regenerate::NotForOneManaLess, 0));
    ulvenwald_primordials_is_not_shielded_for_mana_of_no_colour: regenerates((Regenerator::UlvenwaldPrimordials, Regenerate::NotForManaOfNoColour, 0));
    ulvenwald_primordials_unshielded_is_destroyed_by_doom_blade: regenerates((Regenerator::UlvenwaldPrimordials, Regenerate::IsDestroyed, 0));
    ulvenwald_primordials_regenerates_from_doom_blade: regenerates((Regenerator::UlvenwaldPrimordials, Regenerate::ThenIsDestroyed, 0));
    ulvenwald_primordials_of_the_second_player_regenerates_from_doom_blade: regenerates((Regenerator::UlvenwaldPrimordials, Regenerate::ThenIsDestroyed, 1));
    ulvenwald_primordials_with_two_shields_has_one_left_after_doom_blade: regenerates((Regenerator::UlvenwaldPrimordials, Regenerate::TwiceThenIsDestroyed, 0));
    ulvenwald_primordials_regenerates_for_its_ability_in_response_to_doom_blade: regenerates((Regenerator::UlvenwaldPrimordials, Regenerate::InResponse, 0));
    ulvenwald_primordials_unshielded_is_destroyed_blocking_a_seven_seven: regenerates((Regenerator::UlvenwaldPrimordials, Regenerate::BlocksAGiant, 0));
    ulvenwald_primordials_regenerates_blocking_a_seven_seven_and_is_removed_from_combat: regenerates((Regenerator::UlvenwaldPrimordials, Regenerate::ShieldedBlocksAGiant, 0));
    ulvenwald_primordials_that_regenerates_from_first_strike_damage_deals_none: regenerates((Regenerator::UlvenwaldPrimordials, Regenerate::ShieldedBlocksAFirstStriker, 0));
    ulvenwald_primordials_has_no_shield_left_in_the_next_turn: regenerates((Regenerator::UlvenwaldPrimordials, Regenerate::UntilEndOfTurn, 0));
    skeletal_grimace_gives_the_enchanted_creature_a_regeneration_shield_for_its_ability: regenerates((Regenerator::SkeletalGrimace, Regenerate::Once, 0));
    skeletal_grimace_of_the_second_player_gives_their_creature_a_regeneration_shield: regenerates((Regenerator::SkeletalGrimace, Regenerate::Once, 1));
    skeletal_grimace_gives_a_regeneration_shield_in_the_other_players_turn: regenerates((Regenerator::SkeletalGrimace, Regenerate::InTheOtherPlayersTurn, 0));
    skeletal_grimace_gives_no_shield_for_no_mana: regenerates((Regenerator::SkeletalGrimace, Regenerate::NotForOneManaLess, 0));
    skeletal_grimace_gives_no_shield_for_mana_of_no_colour: regenerates((Regenerator::SkeletalGrimace, Regenerate::NotForManaOfNoColour, 0));
    skeletal_grimace_goes_to_the_graveyard_with_an_unshielded_creature: regenerates((Regenerator::SkeletalGrimace, Regenerate::IsDestroyed, 0));
    skeletal_grimace_stays_on_the_creature_that_regenerates_from_victim_of_night: regenerates((Regenerator::SkeletalGrimace, Regenerate::ThenIsDestroyed, 0));
    skeletal_grimace_of_the_second_player_stays_on_the_creature_that_regenerates: regenerates((Regenerator::SkeletalGrimace, Regenerate::ThenIsDestroyed, 1));
    skeletal_grimace_gives_two_shields_and_one_is_left_after_victim_of_night: regenerates((Regenerator::SkeletalGrimace, Regenerate::TwiceThenIsDestroyed, 0));
    skeletal_grimace_has_the_creature_regenerate_in_response_to_victim_of_night: regenerates((Regenerator::SkeletalGrimace, Regenerate::InResponse, 0));
    skeletal_grimace_on_an_unshielded_creature_that_blocks_a_seven_seven_goes_with_it: regenerates((Regenerator::SkeletalGrimace, Regenerate::BlocksAGiant, 0));
    skeletal_grimace_has_the_creature_regenerate_blocking_a_seven_seven: regenerates((Regenerator::SkeletalGrimace, Regenerate::ShieldedBlocksAGiant, 0));
    skeletal_grimace_has_the_creature_that_regenerates_from_first_strike_damage_deal_none: regenerates((Regenerator::SkeletalGrimace, Regenerate::ShieldedBlocksAFirstStriker, 0));
    skeletal_grimace_leaves_no_shield_in_the_next_turn: regenerates((Regenerator::SkeletalGrimace, Regenerate::UntilEndOfTurn, 0));
}

a_colour_short! { Black
    manor_skeleton_is_not_shielded_with_colourless_for_its_black: regenerates((Regenerator::ManorSkeleton, Regenerate::NotForOneManaLess, 0));
}

/// Ulvenwald Primordials under the player `whose` names, in the second
/// player's end step of a turn in which the first player cast two
/// spells. Each player passes, and in the first player's upkeep its
/// ability, "At the beginning of each upkeep, if a player cast two or
/// more spells last turn, transform this creature.", is on the stack.
///
/// Its controller, with priority and {G}, activates "{G}: Regenerate
/// this creature." with that on the stack; it resolves first, and the
/// Primordials has a shield; then the triggered ability resolves, and
/// the permanent is Ulvenwald Mystics as the Oracle prints it, the
/// shield still on it. The other player casts Doom Blade at it, and it
/// regenerates. The ruling of 2011-09-22: "You can regenerate Ulvenwald
/// Primordials in response to the triggered ability that would
/// transform it. If you do, the regeneration shield will apply to
/// Ulvenwald Mystics that turn." Nothing else of the game has changed.
/// And the front face prints no such ability: its controller, with
/// priority and {G}, is offered none.
fn ulvenwald_primordials_regenerates_before_it_transforms(whose: u8) {
    let (mut registry, mut state, it) = a_regenerator(Regenerator::UlvenwaldPrimordials, whose);
    let (you, other) = (PlayerId(whose), PlayerId(1 - whose));
    let a_doom_blade = registry.the_card(Box::new(DoomBlade));
    let blade = state.create_card(a_doom_blade, other, Zone::Hand, &registry);
    state.num_spells_cast_this_turn.insert(PlayerId(0), 2);
    before_the_turn_of(&mut state, 0);
    let mut expected = everything(&state, &registry);

    the_upkeep_begins(&mut state, &registry, &mut expected, 0);
    assert!(state.stack.len() == 1 && state.awaiting_action.is_none() && state.priority_player == Some(PlayerId(0)));
    expected.stack = 1;
    assert!(the_same(&everything(&state, &registry), &expected));
    comes_to_have_priority(&mut state, &registry, you);
    is_shielded(&mut state, &registry, &mut expected, it);
    assert!(the_same(&everything(&state, &registry), &expected));
    has_what_is_printed(&state, &registry, it.creature, oracle::printed("Ulvenwald Primordials"));

    the_top_resolves(&mut state, &registry, &mut expected);
    let mystics = oracle::printed("Ulvenwald Mystics");
    let seen = expected.of(it.creature);
    seen.transformed = false;
    (seen.power_now, seen.toughness_now) = (mystics.power, mystics.toughness);
    nothing_has_triggered(&state, &registry, &expected);
    has_what_is_printed(&state, &registry, it.creature, mystics);

    comes_to_have_priority(&mut state, &registry, other);
    mana_for_symbols(&mut state, other, oracle::cost("Doom Blade"));
    cast_and_resolve(&mut state, &registry, blade, vec![Target::Object(it.creature)]);
    expected.has_resolved(blade, Cast { by: 1 - whose, flashback: false }, PlayerId(0));
    has_regenerated(&mut expected, it);
    nothing_has_triggered(&state, &registry, &expected);
    has_what_is_printed(&state, &registry, it.creature, mystics);

    // The ability is the back face's: with {G} in their pool, the
    // controller of Ulvenwald Mystics is offered none.
    comes_to_have_priority(&mut state, &registry, you);
    mana_for_symbols(&mut state, you, oracle::ability_cost(it.name, 0));
    assert!(the_ability_of(&state, &registry, it.creature).is_none());
    std::mem::forget((registry, state));
}

/// Skeletal Grimace under one player's control on a creature of the
/// other's, the player `whose` names. The creature has the ability, and
/// its controller is the one who may activate it (CR 602.2): the
/// Aura's controller, with priority in their own main phase and {B} in
/// their pool, is offered no ability of the creature or of the Aura;
/// they pass, and the creature's controller, with {B}, is offered it,
/// activates it, and the creature has a regeneration shield. Nothing
/// else of the game has changed: the Aura's controller still has their
/// mana.
fn skeletal_grimace_on_the_other_players_creature(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(SkeletalGrimace));
    let (you, other) = (PlayerId(whose), PlayerId(1 - whose));
    let creature = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let aura = on_the_battlefield(&mut state, &registry, card, 1 - whose);
    state.attach(aura, creature);
    let it = Shielded { creature, aura: Some(aura), name: "Skeletal Grimace", power: 3 };
    has_priority_in_a_main_phase_of(&mut state, &registry, other, 1 - whose);
    mana_for_symbols(&mut state, other, oracle::ability_cost(it.name, 0));
    assert!(the_ability_of(&state, &registry, creature).is_none() && the_ability_of(&state, &registry, aura).is_none());
    let mut expected = everything(&state, &registry);
    assert!(expected.of(creature).power_now == Some(3) && expected.of(creature).toughness_now == Some(3));

    comes_to_have_priority(&mut state, &registry, you);
    is_shielded(&mut state, &registry, &mut expected, it);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    ulvenwald_primordials_regenerated_before_it_transforms_has_the_shield_as_ulvenwald_mystics: ulvenwald_primordials_regenerates_before_it_transforms(0);
    ulvenwald_primordials_of_the_second_player_regenerated_before_it_transforms_has_the_shield: ulvenwald_primordials_regenerates_before_it_transforms(1);
    skeletal_grimace_has_the_creatures_controller_and_not_its_own_activate_the_ability: skeletal_grimace_on_the_other_players_creature(0);
    skeletal_grimace_of_the_first_player_has_the_second_players_creature_regenerate: skeletal_grimace_on_the_other_players_creature(1);
}

/// How a row of [`lantern_spirit`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Lantern {
    /// Its controller activates the ability in their own main phase.
    Returns,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    NotForNoMana,
    NotForManaOfNoColour,
    /// It is the other player's card, under the control of the player
    /// the row names, in the other player's main phase.
    OfTheOtherPlayers,
    /// The other player casts Victim of Night at it, and its controller
    /// activates the ability with the spell on the stack.
    InResponseToVictimOfNight,
    /// Its controller activates the ability twice before either
    /// resolves.
    Twice,
    /// It blocks the other player's 7/7, and its controller activates
    /// the ability once it blocks.
    HavingBlocked,
}

/// Lantern Spirit, "Flying" and "{U}: Return this creature to its
/// owner's hand.", on the battlefield under the player `whose` names, a
/// plain creature of each player's beside it, with what the Oracle
/// prints.
///
/// Its controller, with priority in either player's main phase and {U}
/// in their pool, is offered the ability; played, it is on the stack
/// with the mana spent ([`is_activated`]); resolved, the card is in its
/// owner's hand, a new object there (CR 400.7), and nothing else of the
/// game has changed. With an empty pool, or with one mana of no colour,
/// it is not offered, and played all the same nothing changes.
///
/// Of a Spirit one player owns and the other controls, the ruling of
/// 2011-09-22, "Only Lantern Spirit's controller may activate its
/// ability.": its owner, with priority and {U}, is not offered it; its
/// controller is, and the card goes to its owner's hand, not to theirs.
///
/// Activated with Victim of Night on the stack aimed at it, the ability
/// resolves first; the spell, its one target no longer where it was, is
/// put into its owner's graveyard having done nothing (608.2b).
/// Activated twice before either resolves, the first to resolve returns
/// it and the second does nothing: the card in hand is not the
/// permanent it was (400.7). And activated once it has blocked a 7/7,
/// it is dealt no combat damage, and the 7/7, blocked still with
/// nothing blocking it, deals none (509.1h, 510.1c).
fn lantern_spirit((how, whose): (Lantern, u8)) {
    const ITS_ABILITY: (&str, usize) = ("Lantern Spirit", 0);
    let (mut registry, mut state, card) = board(Box::new(LanternSpirit));
    let (you, other) = (PlayerId(whose), PlayerId(1 - whose));
    let owner = if how == Lantern::OfTheOtherPlayers { 1 - whose } else { whose };
    let spirit = on_the_battlefield(&mut state, &registry, card, owner);
    state.get_object_mut(spirit).expect("just created").controller = you;
    a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    has_what_is_printed(&state, &registry, spirit, oracle::printed("Lantern Spirit"));

    match how {
        Lantern::Returns | Lantern::InTheOtherPlayersTurn | Lantern::OfTheOtherPlayers => {
            let turn = if how == Lantern::Returns { whose } else { 1 - whose };
            has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(turn), turn);
            if how == Lantern::OfTheOtherPlayers {
                mana_for_symbols(&mut state, other, oracle::ability_cost(ITS_ABILITY.0, ITS_ABILITY.1));
                assert!(the_ability_of(&state, &registry, spirit).is_none());
            }
            comes_to_have_priority(&mut state, &registry, you);
            let mut expected = everything(&state, &registry);
            is_returned(&mut state, &registry, &mut expected, spirit, ITS_ABILITY);
            nothing_has_triggered(&state, &registry, &expected);
        }
        Lantern::NotForNoMana | Lantern::NotForManaOfNoColour => {
            has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
            let why = if how == Lantern::NotForNoMana { Refused::ForOneManaLess } else { Refused::ForManaOfNoColour };
            is_not_activated(&mut state, &registry, spirit, ITS_ABILITY, None, why);
        }
        Lantern::InResponseToVictimOfNight => {
            let a_victim = registry.the_card(Box::new(VictimOfNight));
            has_priority_in_a_main_phase_of(&mut state, &registry, other, 1 - whose);
            let victim = holds(&mut state, &registry, a_victim, other);
            let mut expected = everything(&state, &registry);
            casts(&mut state, &registry, victim, vec![Target::Object(spirit)]);
            expected.of(victim).zone = Zone::Stack;
            expected.players[usize::from(1 - whose)].mana = 0;
            expected.stack = 1;
            assert!(the_same(&everything(&state, &registry), &expected));
            comes_to_have_priority(&mut state, &registry, you);
            is_returned(&mut state, &registry, &mut expected, spirit, ITS_ABILITY);
            assert!(the_same(&everything(&state, &registry), &expected));
            the_top_resolves(&mut state, &registry, &mut expected);
            expected.has_resolved(victim, Cast { by: 1 - whose, flashback: false }, other);
            nothing_has_triggered(&state, &registry, &expected);
        }
        Lantern::Twice => {
            has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
            let mut expected = everything(&state, &registry);
            let first = is_offered_for_its_cost(&mut state, &registry, spirit, ITS_ABILITY);
            is_activated(&mut state, &registry, &mut expected, spirit, &first);
            let second = is_offered_for_its_cost(&mut state, &registry, spirit, ITS_ABILITY);
            is_activated(&mut state, &registry, &mut expected, spirit, &second);
            the_top_resolves(&mut state, &registry, &mut expected);
            expected.goes_to(spirit, Zone::Hand);
            assert!(the_same(&everything(&state, &registry), &expected));
            the_top_resolves(&mut state, &registry, &mut expected);
            nothing_has_triggered(&state, &registry, &expected);
            std::mem::forget((first, second));
        }
        Lantern::HavingBlocked => {
            let giant = a_creature_of(&mut state, &mut registry, A_GIANT, 1 - whose);
            at_the_beginning_of_combat_of(&mut state, 1 - whose);
            let mut expected = everything(&state, &registry);
            is_declared_an_attacker(&mut state, &registry, &mut expected, giant);
            are_declared_blockers(&mut state, &registry, &mut expected, &[(spirit, giant)]);
            comes_to_have_priority(&mut state, &registry, you);
            is_returned(&mut state, &registry, &mut expected, spirit, ITS_ABILITY);
            nothing_has_triggered(&state, &registry, &expected);
            combat_damage_is_dealt(&mut state, &registry, &mut expected);
            nothing_has_triggered(&state, &registry, &expected);
        }
    }
    std::mem::forget((registry, state));
}

/// The controller of `spirit`, who has priority and an empty pool, is
/// offered its ability for the cost the Oracle prints and plays it;
/// each player passes and it resolves. `expected` is changed to that:
/// the card is in its owner's hand.
fn is_returned(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, spirit: ObjectId, its_ability: (&str, usize)) {
    let ability = is_offered_for_its_cost(state, registry, spirit, its_ability);
    is_activated(state, registry, expected, spirit, &ability);
    the_top_resolves(state, registry, expected);
    expected.goes_to(spirit, Zone::Hand);
    std::mem::forget(ability);
}

through_the_stack! {
    lantern_spirit_returns_to_its_owners_hand: lantern_spirit((Lantern::Returns, 0));
    lantern_spirit_of_the_second_player_returns_to_its_owners_hand: lantern_spirit((Lantern::Returns, 1));
    lantern_spirit_returns_to_its_owners_hand_in_the_other_players_turn: lantern_spirit((Lantern::InTheOtherPlayersTurn, 0));
    lantern_spirit_does_not_return_for_no_mana: lantern_spirit((Lantern::NotForNoMana, 0));
    lantern_spirit_does_not_return_for_mana_of_no_colour: lantern_spirit((Lantern::NotForManaOfNoColour, 0));
    lantern_spirit_is_returned_by_its_controller_to_its_owners_hand: lantern_spirit((Lantern::OfTheOtherPlayers, 0));
    lantern_spirit_the_second_player_controls_is_returned_to_the_first_players_hand: lantern_spirit((Lantern::OfTheOtherPlayers, 1));
    lantern_spirit_returned_in_response_leaves_victim_of_night_no_target: lantern_spirit((Lantern::InResponseToVictimOfNight, 0));
    lantern_spirit_of_the_second_player_returned_in_response_leaves_victim_of_night_no_target: lantern_spirit((Lantern::InResponseToVictimOfNight, 1));
    lantern_spirit_returned_twice_returns_once: lantern_spirit((Lantern::Twice, 0));
    lantern_spirit_returned_once_it_has_blocked_is_dealt_no_damage: lantern_spirit((Lantern::HavingBlocked, 0));
    lantern_spirit_of_the_first_player_returned_once_it_has_blocked_is_dealt_no_damage: lantern_spirit((Lantern::HavingBlocked, 1));
}

/// The player with priority, their pool empty, is offered the `n`th
/// activated ability the Oracle prints for the card named `name`, an
/// ability of the untapped `source` with {T} in its cost, at `target`
/// if it has a target, once the mana of its printed cost is in their
/// pool; and plays it. It is on the stack with that target, that mana is
/// spent and the source is tapped (CR 602.2b, 601.2h), and nothing else
/// has changed ([`is_activated`]). `expected` is changed to that.
pub(super) fn is_tapped_for(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, source: ObjectId, (name, n): (&str, usize), target: Option<Target>) {
    let you = state.priority_player.expect("someone has priority");
    assert!(state.players[usize::from(you.0)].mana_pool.total() == 0);
    assert!(!state.get_object(source).expect("an object").tapped);
    mana_for_symbols(state, you, oracle::ability_cost(name, n));
    let ability = the_ability(state, registry, source, target.as_ref()).expect("the engine offers the ability");
    expected.of(source).tapped = true;
    is_activated(state, registry, expected, source, &ability);
    assert!(matches!(state.stack.last(), Some(StackEntry::Ability { targets, .. }) if targets.len() == usize::from(target.is_some()) && targets.first() == target.as_ref()));
    std::mem::forget((ability, target));
}

/// Whether the engine offers the player it is asking an ability of
/// `source` at `target`.
fn is_offered_at(state: &GameState, registry: &CardRegistry, source: ObjectId, target: &Target) -> bool {
    let offered = the_ability_aimed_at(state, registry, source, target);
    let is = offered.is_some();
    std::mem::forget(offered);
    is
}

/// The player with priority, the mana of the printed cost of the `n`th
/// activated ability of the card named `name` in their pool, is offered
/// that ability of `source` at each of `at` and at nothing else, and so
/// at none of `not`; and answered with it at one of those all the same,
/// the engine plays nothing, and the whole game is as it was (CR 115.1,
/// 602.2b, 601.2c).
pub(super) fn is_aimed_only_at(state: &mut GameState, registry: &CardRegistry, source: ObjectId, (name, n): (&str, usize), at: &[Target], not: &[Target]) {
    let you = state.priority_player.expect("someone has priority");
    assert!(state.players[usize::from(you.0)].mana_pool.total() == 0);
    mana_for_symbols(state, you, oracle::ability_cost(name, n));
    assert!(abilities_offered(state, registry, source) == at.len());
    for target in at {
        assert!(is_offered_at(state, registry, source, target));
    }
    let mut forged = the_ability_aimed_at(state, registry, source, &at[0]).expect("offered");
    let before = everything(state, registry);
    for target in not {
        assert!(!is_offered_at(state, registry, source, target));
        if let Action::ActivateAbility { targets, .. } = &mut forged {
            targets[0] = target.clone();
        }
        play(state, registry, &forged);
        assert!(state.stack.is_empty() && state.awaiting_action.is_none());
        assert!(the_same(&everything(state, registry), &before));
    }
    std::mem::forget(forged);
}

/// How a row of [`avacynian_priest`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Priest {
    TapsTheOtherPlayersCreature,
    TapsItsControllersCreature,
    /// The creature it is aimed at is tapped already.
    TapsACreatureAlreadyTapped,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// What the engine offers the ability at.
    NotAHuman,
    /// In the other player's beginning of combat step, at the creature
    /// they would attack with.
    BeforeTheOtherPlayerAttacks,
    NotForNoMana,
    NotWhenTapped,
    NotTheTurnItArrives,
}

/// Avacynian Priest, "{1}, {T}: Tap target non-Human creature.", on the
/// battlefield under the player `whose` names since before this turn,
/// with what the Oracle prints; a plain 2/2 of each player's and a plain
/// Human of the other player's are beside it.
///
/// Its controller, with priority in either player's main phase and {1}
/// in their pool, is offered the ability at a creature; played, it is on
/// the stack with the mana spent and the Priest tapped
/// ([`is_tapped_for`]); resolved, the creature is tapped (CR 701.26a),
/// and nothing else of the game has changed. A creature tapped already
/// is one it may be aimed at, and stays tapped.
///
/// It is offered at each creature that is not a Human, either player's,
/// and at nothing else: not at a Human of either player's, not at the
/// Priest, a Human itself, and at no player ([`is_aimed_only_at`]).
///
/// Activated in the other player's beginning of combat step at their
/// creature, that creature is tapped when attackers are declared: the
/// engine does not offer it as an attacker, and declared one all the
/// same it does not attack (508.1a).
///
/// The ability is not offered, and played all the same nothing changes,
/// with no mana, with the Priest tapped, or in the turn the Priest came
/// under its controller's control (602.5a) ([`is_not_activated`]).
fn avacynian_priest((how, whose): (Priest, u8)) {
    const ITS_ABILITY: (&str, usize) = ("Avacynian Priest", 0);
    let (mut registry, mut state, card) = board(Box::new(AvacynianPriest));
    let you = PlayerId(whose);
    let priest = on_the_battlefield(&mut state, &registry, card, whose);
    let yours = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let theirs = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    let a_human = a_creature_of(&mut state, &mut registry, A_HUMAN, 1 - whose);
    has_what_is_printed(&state, &registry, priest, oracle::printed("Avacynian Priest"));

    match how {
        Priest::TapsTheOtherPlayersCreature | Priest::TapsItsControllersCreature | Priest::TapsACreatureAlreadyTapped | Priest::InTheOtherPlayersTurn => {
            let turn = if how == Priest::InTheOtherPlayersTurn { 1 - whose } else { whose };
            let creature = if how == Priest::TapsItsControllersCreature { yours } else { theirs };
            if how == Priest::TapsACreatureAlreadyTapped {
                state.get_object_mut(theirs).expect("just created").tapped = true;
            }
            has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
            let mut expected = everything(&state, &registry);
            is_tapped_for(&mut state, &registry, &mut expected, priest, ITS_ABILITY, Some(Target::Object(creature)));
            the_top_resolves(&mut state, &registry, &mut expected);
            expected.of(creature).tapped = true;
            nothing_has_triggered(&state, &registry, &expected);
        }
        Priest::NotAHuman => {
            let your_human = a_creature_of(&mut state, &mut registry, A_HUMAN, whose);
            has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
            let at = [Target::Object(yours), Target::Object(theirs)];
            let not = [Target::Object(a_human), Target::Object(your_human), Target::Object(priest), Target::Player(you), Target::Player(PlayerId(1 - whose))];
            is_aimed_only_at(&mut state, &registry, priest, ITS_ABILITY, &at, &not);
            std::mem::forget((at, not));
        }
        Priest::BeforeTheOtherPlayerAttacks => {
            at_the_beginning_of_combat_of(&mut state, 1 - whose);
            comes_to_have_priority(&mut state, &registry, you);
            let mut expected = everything(&state, &registry);
            is_tapped_for(&mut state, &registry, &mut expected, priest, ITS_ABILITY, Some(Target::Object(theirs)));
            the_top_resolves(&mut state, &registry, &mut expected);
            expected.of(theirs).tapped = true;
            nothing_has_triggered(&state, &registry, &expected);
            assert!(!is_asked_to_attack(&mut state, &registry, &mut expected, theirs, (false, false), true));
            nothing_has_triggered(&state, &registry, &expected);
            combat_ends_with_no_attack(&mut state, &registry, &mut expected);
            nothing_has_triggered(&state, &registry, &expected);
        }
        Priest::NotForNoMana | Priest::NotWhenTapped | Priest::NotTheTurnItArrives => {
            has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
            let why = match how {
                Priest::NotForNoMana => Refused::ForOneManaLess,
                Priest::NotWhenTapped => Refused::Tapped,
                _ => Refused::TheTurnItArrives,
            };
            is_not_activated(&mut state, &registry, priest, ITS_ABILITY, Some(Target::Object(theirs)), why);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    avacynian_priest_taps_the_other_players_creature: avacynian_priest((Priest::TapsTheOtherPlayersCreature, 0));
    avacynian_priest_of_the_second_player_taps_the_first_players_creature: avacynian_priest((Priest::TapsTheOtherPlayersCreature, 1));
    avacynian_priest_taps_its_controllers_creature: avacynian_priest((Priest::TapsItsControllersCreature, 0));
    avacynian_priest_is_aimed_at_a_creature_tapped_already: avacynian_priest((Priest::TapsACreatureAlreadyTapped, 0));
    avacynian_priest_taps_a_creature_in_the_other_players_turn: avacynian_priest((Priest::InTheOtherPlayersTurn, 0));
    avacynian_priest_is_aimed_only_at_a_creature_that_is_no_human: avacynian_priest((Priest::NotAHuman, 0));
    avacynian_priest_of_the_second_player_is_aimed_only_at_a_creature_that_is_no_human: avacynian_priest((Priest::NotAHuman, 1));
    avacynian_priest_taps_a_creature_before_it_can_attack: avacynian_priest((Priest::BeforeTheOtherPlayerAttacks, 0));
    avacynian_priest_of_the_second_player_taps_a_creature_before_it_can_attack: avacynian_priest((Priest::BeforeTheOtherPlayerAttacks, 1));
    avacynian_priest_does_not_tap_a_creature_for_no_mana: avacynian_priest((Priest::NotForNoMana, 0));
    avacynian_priest_tapped_does_not_tap_a_creature: avacynian_priest((Priest::NotWhenTapped, 0));
    avacynian_priest_does_not_tap_a_creature_the_turn_it_arrives: avacynian_priest((Priest::NotTheTurnItArrives, 0));
}

/// A land of the pool with an activated ability that is not a mana
/// ability, the second ability the Oracle prints for it: its first is
/// "{T}: Add {C}."
#[derive(Clone, Copy, PartialEq)]
enum Land {
    /// "{3}{B}{R}, {T}: This land deals 2 damage to target player or
    /// planeswalker."
    StensiaBloodhall,
    /// "{1}{U}{B}, {T}: Target player mills three cards."
    NephaliaDrownyard,
    /// "{2}{G}{W}, {T}: Put a +1/+1 counter on each creature you
    /// control."
    GavonyTownship,
}

impl Land {
    fn name(self) -> &'static str {
        match self {
            Land::StensiaBloodhall => "Stensia Bloodhall",
            Land::NephaliaDrownyard => "Nephalia Drownyard",
            Land::GavonyTownship => "Gavony Township",
        }
    }
}

/// How a row of such a land goes.
#[derive(Clone, Copy, PartialEq)]
enum Use {
    InItsControllersTurn,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// The land is in its controller's hand: they play it, and activate
    /// its ability the same turn.
    TheTurnItIsPlayed,
    /// One mana less than the cost in its controller's pool, the land
    /// untapped: the mana the land itself could make is no part of it.
    NotForOneManaLess,
    NotForManaOfNoColour,
    NotWhenTapped,
}

/// The land `card` of a row that goes as `how` says, the player `whose`
/// names its controller: on the battlefield since before this turn, with
/// what the Oracle prints for `which`, or in their hand.
fn a_land_of(state: &mut GameState, registry: &CardRegistry, (which, card): (Land, CardId), how: Use, whose: u8) -> ObjectId {
    if how == Use::TheTurnItIsPlayed {
        state.create_card(card, PlayerId(whose), Zone::Hand, registry)
    } else {
        let land = on_the_battlefield(state, registry, card, whose);
        has_what_is_printed(state, registry, land, oracle::printed(which.name()));
        land
    }
}

/// The controller of `land`, the player `whose` names, comes to have
/// priority in a main phase and uses the land's ability at `target` as
/// `how` says.
///
/// In their own turn or the other player's (CR 602.1a, 117.1b), or in
/// the turn they played the land, which is no creature for rule 302.6 to
/// hold: with the mana of the printed cost in their pool they are
/// offered the ability and play it, and it is on the stack with the mana
/// spent and the land tapped ([`is_tapped_for`]). The whole game as it
/// is expected then is returned, for the row to say what the ability
/// does.
///
/// Or it is not activated, and nothing is returned: for one mana less,
/// for mana of no colour, or with the land tapped
/// ([`is_not_activated`]).
fn the_land_is_used(state: &mut GameState, registry: &CardRegistry, (which, land): (Land, ObjectId), target: Option<Target>, how: Use, whose: u8) -> Option<Everything> {
    let you = PlayerId(whose);
    let its_ability = (which.name(), 1);
    match how {
        Use::InItsControllersTurn | Use::InTheOtherPlayersTurn | Use::TheTurnItIsPlayed => {
            let turn = if how == Use::InTheOtherPlayersTurn { 1 - whose } else { whose };
            has_priority_in_a_main_phase_of(state, registry, you, turn);
            let mut expected = everything(state, registry);
            if how == Use::TheTurnItIsPlayed {
                let printed = oracle::printed(which.name());
                let it = Action::PlayLand { object_id: land };
                play(state, registry, &it);
                std::mem::forget(it);
                is_there_as_printed(state, registry, land, printed, you);
                *expected.of(land) = printed.on_the_battlefield(*expected.of(land), 0);
                expected.players[usize::from(whose)].land_plays = 0;
                assert!(the_same(&everything(state, registry), &expected));
            }
            is_tapped_for(state, registry, &mut expected, land, its_ability, target);
            Some(expected)
        }
        Use::NotForOneManaLess | Use::NotForManaOfNoColour | Use::NotWhenTapped => {
            has_priority_in_a_main_phase_of(state, registry, you, whose);
            let why = match how {
                Use::NotForOneManaLess => Refused::ForOneManaLess,
                Use::NotForManaOfNoColour => Refused::ForManaOfNoColour,
                _ => Refused::Tapped,
            };
            is_not_activated(state, registry, land, its_ability, target, why);
            None
        }
    }
}

/// What a row of [`stensia_bloodhall`] aims the ability at.
#[derive(Clone, Copy, PartialEq)]
enum At {
    TheOtherPlayer,
    Yourself,
    TheirPlaneswalker,
}

/// Stensia Bloodhall, "{3}{B}{R}, {T}: This land deals 2 damage to target
/// player or planeswalker.", under the player `whose` names, a plain
/// creature of each player's and a planeswalker of the other player's
/// with three loyalty counters beside it.
///
/// Its controller uses the ability at a player or at the planeswalker
/// ([`the_land_is_used`]); each player passes and it resolves: that
/// player has lost 2 life (CR 120.3a), or two loyalty counters are gone
/// from the planeswalker (120.3c), and nothing else of the game has
/// changed.
fn stensia_bloodhall((at, how, whose): (At, Use, u8)) {
    let (mut registry, mut state, card) = board(Box::new(StensiaBloodhall));
    let land = a_land_of(&mut state, &registry, (Land::StensiaBloodhall, card), how, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    let planeswalker = a_permanent(&mut state, &mut registry, Permanent::Planeswalker, (1 - whose, 1 - whose));
    let target = match at {
        At::TheOtherPlayer => Target::Player(PlayerId(1 - whose)),
        At::Yourself => Target::Player(PlayerId(whose)),
        At::TheirPlaneswalker => Target::Object(planeswalker),
    };

    if let Some(mut expected) = the_land_is_used(&mut state, &registry, (Land::StensiaBloodhall, land), Some(target), how, whose) {
        the_top_resolves(&mut state, &registry, &mut expected);
        match at {
            At::TheOtherPlayer => {
                expected.players[usize::from(1 - whose)].life -= 2;
            }
            At::Yourself => {
                expected.players[usize::from(whose)].life -= 2;
            }
            At::TheirPlaneswalker => {
                expected.of(planeswalker).counters -= 2;
            }
        }
        nothing_has_triggered(&state, &registry, &expected);
    }
    std::mem::forget((registry, state));
}

/// Stensia Bloodhall's ability is offered at each player and at a
/// planeswalker, and at nothing else: not at a creature of either
/// player's, and not at a land ([`is_aimed_only_at`]).
fn the_bloodhall_is_aimed_only_at_a_player_or_planeswalker(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(StensiaBloodhall));
    let (you, other) = (PlayerId(whose), PlayerId(1 - whose));
    let land = on_the_battlefield(&mut state, &registry, card, whose);
    let yours = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let theirs = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    let planeswalker = a_permanent(&mut state, &mut registry, Permanent::Planeswalker, (1 - whose, 1 - whose));
    let own = a_permanent(&mut state, &mut registry, Permanent::Planeswalker, (whose, whose));
    has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
    let at = [Target::Player(you), Target::Player(other), Target::Object(planeswalker), Target::Object(own)];
    let not = [Target::Object(yours), Target::Object(theirs), Target::Object(land)];
    is_aimed_only_at(&mut state, &registry, land, ("Stensia Bloodhall", 1), &at, &not);
    std::mem::forget((registry, state, at, not));
}

through_the_stack! {
    stensia_bloodhall_deals_two_damage_to_the_other_player: stensia_bloodhall((At::TheOtherPlayer, Use::InItsControllersTurn, 0));
    stensia_bloodhall_of_the_second_player_deals_two_damage_to_the_first: stensia_bloodhall((At::TheOtherPlayer, Use::InItsControllersTurn, 1));
    stensia_bloodhall_deals_two_damage_to_its_controller: stensia_bloodhall((At::Yourself, Use::InItsControllersTurn, 0));
    stensia_bloodhall_deals_two_damage_to_a_planeswalker: stensia_bloodhall((At::TheirPlaneswalker, Use::InItsControllersTurn, 0));
    stensia_bloodhall_of_the_second_player_deals_two_damage_to_a_planeswalker: stensia_bloodhall((At::TheirPlaneswalker, Use::InItsControllersTurn, 1));
    stensia_bloodhall_deals_two_damage_in_the_other_players_turn: stensia_bloodhall((At::TheOtherPlayer, Use::InTheOtherPlayersTurn, 0));
    stensia_bloodhall_deals_two_damage_the_turn_it_is_played: stensia_bloodhall((At::TheOtherPlayer, Use::TheTurnItIsPlayed, 0));
    stensia_bloodhall_deals_no_damage_for_one_mana_less: stensia_bloodhall((At::TheOtherPlayer, Use::NotForOneManaLess, 0));
    stensia_bloodhall_deals_no_damage_for_mana_of_no_colour: stensia_bloodhall((At::TheOtherPlayer, Use::NotForManaOfNoColour, 0));
    stensia_bloodhall_tapped_deals_no_damage: stensia_bloodhall((At::TheOtherPlayer, Use::NotWhenTapped, 0));
    stensia_bloodhall_is_aimed_only_at_a_player_or_a_planeswalker: the_bloodhall_is_aimed_only_at_a_player_or_planeswalker(0);
    stensia_bloodhall_of_the_second_player_is_aimed_only_at_a_player_or_a_planeswalker: the_bloodhall_is_aimed_only_at_a_player_or_planeswalker(1);
}

a_colour_short! { Black
    stensia_bloodhall_deals_no_damage_with_colourless_for_its_black: stensia_bloodhall((At::TheOtherPlayer, Use::NotForOneManaLess, 0));
}

a_colour_short! { Red
    stensia_bloodhall_deals_no_damage_with_colourless_for_its_red: stensia_bloodhall((At::TheOtherPlayer, Use::NotForOneManaLess, 0));
}

/// Nephalia Drownyard, "{1}{U}{B}, {T}: Target player mills three
/// cards.", under the player `whose` names, a plain creature of each
/// player's beside it; the player it is aimed at, its controller
/// (`yourself`) or the other player, has a library of `cards` cards, and
/// the player it is not aimed at a library of one.
///
/// Its controller uses the ability at that player
/// ([`the_land_is_used`]); each player passes and it resolves: the top
/// three cards of that library are in its owner's graveyard, top first
/// (CR 701.17a), or both cards of a library of two, and a player whose
/// library that empties has not lost for it (701.17b, 704.5b). Nothing
/// else of the game has changed: the other library is as it was.
fn nephalia_drownyard((yourself, cards, how, whose): (bool, usize, Use, u8)) {
    let (mut registry, mut state, card) = board(Box::new(NephaliaDrownyard));
    let land = a_land_of(&mut state, &registry, (Land::NephaliaDrownyard, card), how, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    let who = if yourself { whose } else { 1 - whose };
    a_library(&mut state, &mut registry, who, cards);
    a_library(&mut state, &mut registry, 1 - who, 1);

    if let Some(mut expected) = the_land_is_used(&mut state, &registry, (Land::NephaliaDrownyard, land), Some(Target::Player(PlayerId(who))), how, whose) {
        the_top_resolves(&mut state, &registry, &mut expected);
        let milled = cards.min(3);
        for _ in 0..milled {
            expected.takes_the_top_card(who, Zone::Graveyard);
        }
        nothing_has_triggered(&state, &registry, &expected);
        let player = &state.players[usize::from(who)];
        assert!(player.library_order.len() == cards - milled && player.graveyard_order.len() == milled);
        assert!(!player.has_drawn_from_empty && !player.lost);
    }
    std::mem::forget((registry, state));
}

/// Nephalia Drownyard's ability is offered at each player and at nothing
/// else: not at a creature, a planeswalker or a land
/// ([`is_aimed_only_at`]).
fn the_drownyard_is_aimed_only_at_a_player(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(NephaliaDrownyard));
    let (you, other) = (PlayerId(whose), PlayerId(1 - whose));
    let land = on_the_battlefield(&mut state, &registry, card, whose);
    let yours = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let theirs = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    let planeswalker = a_permanent(&mut state, &mut registry, Permanent::Planeswalker, (1 - whose, 1 - whose));
    has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
    let at = [Target::Player(you), Target::Player(other)];
    let not = [Target::Object(yours), Target::Object(theirs), Target::Object(planeswalker), Target::Object(land)];
    is_aimed_only_at(&mut state, &registry, land, ("Nephalia Drownyard", 1), &at, &not);
    std::mem::forget((registry, state, at, not));
}

through_the_stack! {
    nephalia_drownyard_mills_three_cards_of_the_other_players: nephalia_drownyard((false, 4, Use::InItsControllersTurn, 0));
    nephalia_drownyard_of_the_second_player_mills_three_cards_of_the_first_players: nephalia_drownyard((false, 4, Use::InItsControllersTurn, 1));
    nephalia_drownyard_mills_three_cards_of_its_controllers: nephalia_drownyard((true, 4, Use::InItsControllersTurn, 0));
    nephalia_drownyard_mills_a_library_of_three: nephalia_drownyard((false, 3, Use::InItsControllersTurn, 0));
    nephalia_drownyard_mills_both_cards_of_a_library_of_two: nephalia_drownyard((false, 2, Use::InItsControllersTurn, 0));
    nephalia_drownyard_mills_no_card_of_an_empty_library: nephalia_drownyard((false, 0, Use::InItsControllersTurn, 0));
    nephalia_drownyard_mills_three_cards_in_the_other_players_turn: nephalia_drownyard((false, 4, Use::InTheOtherPlayersTurn, 0));
    nephalia_drownyard_mills_three_cards_the_turn_it_is_played: nephalia_drownyard((false, 4, Use::TheTurnItIsPlayed, 0));
    nephalia_drownyard_mills_no_card_for_one_mana_less: nephalia_drownyard((false, 4, Use::NotForOneManaLess, 0));
    nephalia_drownyard_mills_no_card_for_mana_of_no_colour: nephalia_drownyard((false, 4, Use::NotForManaOfNoColour, 0));
    nephalia_drownyard_tapped_mills_no_card: nephalia_drownyard((false, 4, Use::NotWhenTapped, 0));
    nephalia_drownyard_is_aimed_only_at_a_player: the_drownyard_is_aimed_only_at_a_player(0);
    nephalia_drownyard_of_the_second_player_is_aimed_only_at_a_player: the_drownyard_is_aimed_only_at_a_player(1);
}

a_colour_short! { Blue
    nephalia_drownyard_mills_no_card_with_colourless_for_its_blue: nephalia_drownyard((false, 4, Use::NotForOneManaLess, 0));
}

a_colour_short! { Black
    nephalia_drownyard_mills_no_card_with_colourless_for_its_black: nephalia_drownyard((false, 4, Use::NotForOneManaLess, 0));
}

/// Gavony Township, "{2}{G}{W}, {T}: Put a +1/+1 counter on each
/// creature you control.", under the player `whose` names, a plain
/// creature of the other player's beside it; and, if `creatures`, two
/// creatures under its controller, a 7/7 of their own and a 2/2 the
/// other player owns.
///
/// Its controller uses the ability ([`the_land_is_used`]); each player
/// passes and it resolves: each creature they control, whoever owns it,
/// has one +1/+1 counter and is that much larger (CR 122.1a), the other
/// player's creature has none, and nothing else of the game has changed.
/// With no creature of theirs it resolves and does nothing.
fn gavony_township((how, creatures, whose): (Use, bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GavonyTownship));
    let land = a_land_of(&mut state, &registry, (Land::GavonyTownship, card), how, whose);
    let theirs = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    let mut yours = [None; 2];
    if creatures {
        yours[0] = Some(a_creature_of(&mut state, &mut registry, A_GIANT, whose));
        yours[1] = Some(a_permanent(&mut state, &mut registry, Permanent::Creature, (1 - whose, whose)));
    }

    if let Some(mut expected) = the_land_is_used(&mut state, &registry, (Land::GavonyTownship, land), None, how, whose) {
        the_top_resolves(&mut state, &registry, &mut expected);
        for id in yours.into_iter().flatten() {
            let seen = expected.of(id);
            seen.counters += 1;
            seen.power_now = seen.power_now.map(|p| p + 1);
            seen.toughness_now = seen.toughness_now.map(|t| t + 1);
            assert!(state.get_object(id).expect("an object").counters.get(&crate::types::CounterType::PlusOnePlusOne) == Some(&1));
        }
        nothing_has_triggered(&state, &registry, &expected);
        assert!(state.get_object(theirs).expect("an object").counters.is_empty());
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    gavony_township_puts_a_counter_on_each_creature_its_controller_controls: gavony_township((Use::InItsControllersTurn, true, 0));
    gavony_township_of_the_second_player_puts_a_counter_on_each_creature_they_control: gavony_township((Use::InItsControllersTurn, true, 1));
    gavony_township_puts_no_counter_with_no_creature: gavony_township((Use::InItsControllersTurn, false, 0));
    gavony_township_puts_counters_in_the_other_players_turn: gavony_township((Use::InTheOtherPlayersTurn, true, 0));
    gavony_township_puts_counters_the_turn_it_is_played: gavony_township((Use::TheTurnItIsPlayed, true, 0));
    gavony_township_puts_no_counter_for_one_mana_less: gavony_township((Use::NotForOneManaLess, true, 0));
    gavony_township_puts_no_counter_for_mana_of_no_colour: gavony_township((Use::NotForManaOfNoColour, true, 0));
    gavony_township_tapped_puts_no_counter: gavony_township((Use::NotWhenTapped, true, 0));
}

a_colour_short! { White
    gavony_township_puts_no_counter_with_colourless_for_its_white: gavony_township((Use::NotForOneManaLess, true, 0));
}

a_colour_short! { Green
    gavony_township_puts_no_counter_with_colourless_for_its_green: gavony_township((Use::NotForOneManaLess, true, 0));
}

/// How a row of [`graveyard_shovel`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Shovel {
    /// The other player's graveyard holds one card, a creature card.
    ExilesACreatureCard,
    /// It holds one card, a sorcery card.
    ExilesAnotherCard,
    FromAnEmptyGraveyard,
    /// Aimed at its controller, whose graveyard holds a creature card.
    FromItsControllersGraveyard,
    /// The other player's graveyard holds a creature card and a sorcery
    /// card, and they exile the one or the other.
    TheirChoiceACreatureCard,
    TheirChoiceAnotherCard,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// The Shovel came under its controller's control this turn.
    TheTurnItArrives,
    NotForOneManaLess,
    NotWhenTapped,
}

/// Graveyard Shovel, "{2}, {T}: Target player exiles a card from their
/// graveyard. If it's a creature card, you gain 2 life.", on the
/// battlefield under the player `whose` names with what the Oracle
/// prints, a plain creature of each player's beside it and a creature
/// card in the graveyard of the player it is not aimed at.
///
/// Its controller, with priority in either player's main phase and {2}
/// in their pool, is offered the ability at a player; played, it is on
/// the stack with the mana spent and the Shovel tapped
/// ([`is_tapped_for`]); each player passes and it resolves. The one card
/// of that player's graveyard is in exile and out of the graveyard; if
/// it is a creature card the Shovel's controller has gained 2 life, the
/// target player none, and if it is another card nobody has. Nothing
/// else of the game has changed, the other graveyard among it. Aimed at
/// an empty graveyard it resolves and does nothing.
///
/// Of a graveyard of two cards, the ruling of 2011-09-22, "The targeted
/// player chooses which card to exile when the ability resolves.": the
/// engine asks the target player, not the Shovel's controller, offering
/// both cards and no way to decline; the card they name is exiled, the
/// other stays, and the life follows the card named.
///
/// An artifact is no creature for rule 302.6 to hold: the ability is
/// activated the turn the Shovel arrives. It is not offered, and played
/// all the same nothing changes, for one mana less or with the Shovel
/// tapped ([`is_not_activated`]).
fn graveyard_shovel((how, whose): (Shovel, u8)) {
    const ITS_ABILITY: (&str, usize) = ("Graveyard Shovel", 0);
    let (mut registry, mut state, card) = board(Box::new(GraveyardShovel));
    let (you, other) = (PlayerId(whose), PlayerId(1 - whose));
    let shovel = on_the_battlefield(&mut state, &registry, card, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    has_what_is_printed(&state, &registry, shovel, oracle::printed("Graveyard Shovel"));
    let who = if how == Shovel::FromItsControllersGraveyard { whose } else { 1 - whose };
    a_card_in(&mut state, &mut registry, 1 - who, Zone::Graveyard, true);
    let a_creature_card = if matches!(how, Shovel::ExilesAnotherCard | Shovel::FromAnEmptyGraveyard) {
        None
    } else {
        Some(a_card_in(&mut state, &mut registry, who, Zone::Graveyard, true))
    };
    let another_card = if matches!(how, Shovel::ExilesAnotherCard | Shovel::TheirChoiceACreatureCard | Shovel::TheirChoiceAnotherCard) {
        Some(a_card_in(&mut state, &mut registry, who, Zone::Graveyard, false))
    } else {
        None
    };
    let target = Some(Target::Player(PlayerId(who)));

    if matches!(how, Shovel::NotForOneManaLess | Shovel::NotWhenTapped) {
        has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
        let why = if how == Shovel::NotForOneManaLess { Refused::ForOneManaLess } else { Refused::Tapped };
        is_not_activated(&mut state, &registry, shovel, ITS_ABILITY, target, why);
    } else {
        if how == Shovel::TheTurnItArrives {
            state.get_object_mut(shovel).expect("just created").summoning_sick = true;
        }
        let turn = if how == Shovel::InTheOtherPlayersTurn { 1 - whose } else { whose };
        has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
        let mut expected = everything(&state, &registry);
        is_tapped_for(&mut state, &registry, &mut expected, shovel, ITS_ABILITY, target);
        let exiled = match (a_creature_card, another_card) {
            (Some(a_creature_card), Some(another_card)) => {
                // Each player passes, and the ability resolves as far as
                // its question.
                play(&mut state, &registry, &Action::PassPriority);
                assert!(state.priority_player == Some(other) && state.stack.len() == 1);
                play(&mut state, &registry, &Action::PassPriority);
                to_the_next_decision(&mut state, &registry);
                match &state.awaiting_action {
                    Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseTarget { options, optional, .. } }) => {
                        assert!(*player == PlayerId(who) && *source == shovel && !*optional);
                        assert!(options.len() == 2 && options.contains(&Target::Object(a_creature_card)) && options.contains(&Target::Object(another_card)));
                    }
                    _ => panic!("the engine asks the target player which card"),
                }
                expected.stack = 0;
                expected.priority = Some(state.active_player);
                expected.asked = true;
                assert!(the_same(&everything(&state, &registry), &expected));
                expected.asked = false;
                let named = if how == Shovel::TheirChoiceACreatureCard { a_creature_card } else { another_card };
                let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(Target::Object(named))) };
                play(&mut state, &registry, &answer);
                std::mem::forget(answer);
                to_the_next_decision(&mut state, &registry);
                Some(named)
            }
            (one, or_the_other) => {
                the_top_resolves(&mut state, &registry, &mut expected);
                one.or(or_the_other)
            }
        };
        if let Some(card) = exiled {
            expected.goes_to(card, Zone::Exile);
            expected.leaves_the_graveyard(card, who);
            if Some(card) == a_creature_card {
                expected.players[usize::from(whose)].life += 2;
            }
        }
        nothing_has_triggered(&state, &registry, &expected);
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    graveyard_shovel_exiles_a_creature_card_and_its_controller_gains_two_life: graveyard_shovel((Shovel::ExilesACreatureCard, 0));
    graveyard_shovel_of_the_second_player_exiles_a_creature_card_and_they_gain_two_life: graveyard_shovel((Shovel::ExilesACreatureCard, 1));
    graveyard_shovel_exiles_a_card_that_is_no_creature_card_and_no_life_is_gained: graveyard_shovel((Shovel::ExilesAnotherCard, 0));
    graveyard_shovel_exiles_nothing_from_an_empty_graveyard: graveyard_shovel((Shovel::FromAnEmptyGraveyard, 0));
    graveyard_shovel_exiles_a_creature_card_of_its_controllers: graveyard_shovel((Shovel::FromItsControllersGraveyard, 0));
    graveyard_shovel_the_target_player_chooses_the_creature_card: graveyard_shovel((Shovel::TheirChoiceACreatureCard, 0));
    graveyard_shovel_of_the_second_player_the_first_player_chooses_the_creature_card: graveyard_shovel((Shovel::TheirChoiceACreatureCard, 1));
    graveyard_shovel_the_target_player_chooses_the_other_card: graveyard_shovel((Shovel::TheirChoiceAnotherCard, 0));
    graveyard_shovel_exiles_a_card_in_the_other_players_turn: graveyard_shovel((Shovel::InTheOtherPlayersTurn, 0));
    graveyard_shovel_exiles_a_card_the_turn_it_arrives: graveyard_shovel((Shovel::TheTurnItArrives, 0));
    graveyard_shovel_exiles_nothing_for_one_mana_less: graveyard_shovel((Shovel::NotForOneManaLess, 0));
    graveyard_shovel_tapped_exiles_nothing: graveyard_shovel((Shovel::NotWhenTapped, 0));
}

/// The bottom card of `player`'s library leaves it for their graveyard,
/// where it is the newest: the card.
fn takes_the_bottom_card(expected: &mut Everything, player: u8) -> ObjectId {
    let library = &mut expected.players[usize::from(player)].library;
    let at = library.iter().rposition(Option::is_some).expect("a card in the library");
    let id = library[at].take().expect("a card");
    expected.is_buried(id, player);
    id
}

/// How a row of [`cellar_door`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Door {
    /// The other player's library is three creature cards.
    BuriesACreatureCard,
    /// It is two creature cards on a sorcery card.
    BuriesAnotherCard,
    /// It is one creature card, its top and its bottom.
    FromALibraryOfOne,
    FromAnEmptyLibrary,
    /// Aimed at its controller, whose library is three creature cards.
    FromItsControllersLibrary,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// The Door came under its controller's control this turn.
    TheTurnItArrives,
    NotForOneManaLess,
    NotWhenTapped,
}

/// Cellar Door, "{3}, {T}: Target player puts the bottom card of their
/// library into their graveyard. If it's a creature card, you create a
/// 2/2 black Zombie creature token.", on the battlefield under the
/// player `whose` names with what the Oracle prints, a plain creature of
/// each player's beside it and two cards in the library of the player it
/// is not aimed at.
///
/// Its controller, with priority in either player's main phase and {3}
/// in their pool, is offered the ability at a player; played, it is on
/// the stack with the mana spent and the Door tapped
/// ([`is_tapped_for`]); each player passes and it resolves. The bottom
/// card of that player's library, and no card above it, is in their
/// graveyard; if it is a creature card there is one new permanent, a
/// token, a 2/2 black Zombie creature with no keyword under the Door's
/// controller (CR 111.2), whichever player the library is, and if it is
/// another card there is none. Nothing else of the game has changed.
/// Aimed at an empty library it resolves and does nothing, and that
/// player has not lost (704.5b is of a draw).
///
/// An artifact is no creature for rule 302.6 to hold: the ability is
/// activated the turn the Door arrives. It is not offered, and played
/// all the same nothing changes, for one mana less or with the Door
/// tapped ([`is_not_activated`]).
fn cellar_door((how, whose): (Door, u8)) {
    const ITS_ABILITY: (&str, usize) = ("Cellar Door", 0);
    let (mut registry, mut state, card) = board(Box::new(CellarDoor));
    let you = PlayerId(whose);
    let door = on_the_battlefield(&mut state, &registry, card, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    has_what_is_printed(&state, &registry, door, oracle::printed("Cellar Door"));
    let who = if how == Door::FromItsControllersLibrary { whose } else { 1 - whose };
    a_library(&mut state, &mut registry, 1 - who, 2);
    let creature_cards = match how {
        Door::FromAnEmptyLibrary => 0,
        Door::FromALibraryOfOne => 1,
        Door::BuriesAnotherCard => 2,
        _ => 3,
    };
    let library = a_library(&mut state, &mut registry, who, creature_cards);
    let another_card = if how == Door::BuriesAnotherCard {
        let bottom = a_card_of(&mut state, &mut registry, A_SORCERY_CARD, who, Zone::Library);
        if who == 0 {
            state.players[0].library_order.push(bottom);
        } else {
            state.players[1].library_order.push(bottom);
        }
        Some(bottom)
    } else {
        None
    };
    // The object made last: a token is the one after it.
    let last = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    let target = Some(Target::Player(PlayerId(who)));

    if matches!(how, Door::NotForOneManaLess | Door::NotWhenTapped) {
        has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
        let why = if how == Door::NotForOneManaLess { Refused::ForOneManaLess } else { Refused::Tapped };
        is_not_activated(&mut state, &registry, door, ITS_ABILITY, target, why);
    } else {
        if how == Door::TheTurnItArrives {
            state.get_object_mut(door).expect("just created").summoning_sick = true;
        }
        let turn = if how == Door::InTheOtherPlayersTurn { 1 - whose } else { whose };
        has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
        let mut expected = everything(&state, &registry);
        is_tapped_for(&mut state, &registry, &mut expected, door, ITS_ABILITY, target);
        the_top_resolves(&mut state, &registry, &mut expected);
        if how != Door::FromAnEmptyLibrary {
            let buried = takes_the_bottom_card(&mut expected, who);
            if how == Door::BuriesAnotherCard {
                assert!(Some(buried) == another_card);
            } else {
                assert!(Some(buried) == library[creature_cards - 1]);
                are_new_tokens(&state, &registry, &mut expected, (last, 1, whose), (2, 2), Color::Black, "Zombie", &[]);
            }
        }
        nothing_has_triggered(&state, &registry, &expected);
        let player = &state.players[usize::from(who)];
        assert!(!player.has_drawn_from_empty && !player.lost);
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    cellar_door_buries_a_creature_card_and_its_controller_makes_a_zombie: cellar_door((Door::BuriesACreatureCard, 0));
    cellar_door_of_the_second_player_buries_a_creature_card_and_they_make_a_zombie: cellar_door((Door::BuriesACreatureCard, 1));
    cellar_door_buries_a_card_that_is_no_creature_card_and_makes_no_zombie: cellar_door((Door::BuriesAnotherCard, 0));
    cellar_door_buries_the_one_card_of_a_library_of_one: cellar_door((Door::FromALibraryOfOne, 0));
    cellar_door_buries_nothing_from_an_empty_library: cellar_door((Door::FromAnEmptyLibrary, 0));
    cellar_door_buries_a_creature_card_of_its_controllers_and_they_make_a_zombie: cellar_door((Door::FromItsControllersLibrary, 0));
    cellar_door_of_the_second_player_buries_a_creature_card_of_their_own: cellar_door((Door::FromItsControllersLibrary, 1));
    cellar_door_buries_a_card_in_the_other_players_turn: cellar_door((Door::InTheOtherPlayersTurn, 0));
    cellar_door_buries_a_card_the_turn_it_arrives: cellar_door((Door::TheTurnItArrives, 0));
    cellar_door_buries_nothing_for_one_mana_less: cellar_door((Door::NotForOneManaLess, 0));
    cellar_door_tapped_buries_nothing: cellar_door((Door::NotWhenTapped, 0));
}

/// How a row of [`ghoulcallers_bell`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Bell {
    Rings,
    /// The other player's library is empty.
    WithALibraryEmpty,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// The Bell came under its controller's control this turn.
    TheTurnItArrives,
    /// In the other player's end step, and again in its controller's
    /// upkeep after.
    EachTurn,
    NotWhenTapped,
}

/// The controller of `bell`, who has priority, is offered its ability
/// with no mana in their pool and plays it ([`is_tapped_for`]); each
/// player passes and it resolves. `expected` is changed to that: the top
/// card of each library that has one is in its owner's graveyard.
fn the_bell_rings(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, bell: ObjectId) {
    is_tapped_for(state, registry, expected, bell, ("Ghoulcaller's Bell", 0), None);
    the_top_resolves(state, registry, expected);
    for player in 0..2u8 {
        if expected.players[usize::from(player)].library[0].is_some() {
            expected.takes_the_top_card(player, Zone::Graveyard);
        }
    }
}

/// Ghoulcaller's Bell, "{T}: Each player mills a card.", on the
/// battlefield under the player `whose` names with what the Oracle
/// prints, a plain creature of each player's beside it and two cards in
/// each player's library.
///
/// Its controller, with priority in either player's main phase and no
/// mana, is offered the ability; played, it is on the stack with the
/// Bell tapped ([`is_tapped_for`]); each player passes and it resolves:
/// the top card of each player's library, and that card only, is in its
/// owner's graveyard (CR 701.17a), and nothing else of the game has
/// changed. A player whose library is empty mills nothing and has not
/// lost for it (701.17b), and the other player mills all the same.
///
/// An artifact is no creature for rule 302.6 to hold: the ability is
/// activated the turn the Bell arrives. Tapped, it is not offered, and
/// played all the same nothing changes ([`is_not_activated`]). Rung in
/// the other player's end step, the Bell is untapped in its controller's
/// untap step (502.3) and rings again in their upkeep.
fn ghoulcallers_bell((how, whose): (Bell, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GhoulcallersBell));
    let you = PlayerId(whose);
    let bell = on_the_battlefield(&mut state, &registry, card, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    has_what_is_printed(&state, &registry, bell, oracle::printed("Ghoulcaller's Bell"));
    a_library(&mut state, &mut registry, whose, 2);
    a_library(&mut state, &mut registry, 1 - whose, if how == Bell::WithALibraryEmpty { 0 } else { 2 });

    match how {
        Bell::Rings | Bell::WithALibraryEmpty | Bell::InTheOtherPlayersTurn | Bell::TheTurnItArrives => {
            if how == Bell::TheTurnItArrives {
                state.get_object_mut(bell).expect("just created").summoning_sick = true;
            }
            let turn = if how == Bell::InTheOtherPlayersTurn { 1 - whose } else { whose };
            has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
            let mut expected = everything(&state, &registry);
            the_bell_rings(&mut state, &registry, &mut expected, bell);
            nothing_has_triggered(&state, &registry, &expected);
            let milled = [1, if how == Bell::WithALibraryEmpty { 0 } else { 1 }];
            for (player, milled) in [whose, 1 - whose].into_iter().zip(milled) {
                let player = &state.players[usize::from(player)];
                assert!(player.graveyard_order.len() == milled && !player.has_drawn_from_empty && !player.lost);
            }
        }
        Bell::EachTurn => {
            before_the_turn_of(&mut state, whose);
            comes_to_have_priority(&mut state, &registry, you);
            let mut expected = everything(&state, &registry);
            the_bell_rings(&mut state, &registry, &mut expected, bell);
            nothing_has_triggered(&state, &registry, &expected);
            the_upkeep_begins(&mut state, &registry, &mut expected, whose);
            nothing_has_triggered(&state, &registry, &expected);
            the_bell_rings(&mut state, &registry, &mut expected, bell);
            nothing_has_triggered(&state, &registry, &expected);
            assert!(state.players[0].library_order.is_empty() && state.players[1].library_order.is_empty());
        }
        Bell::NotWhenTapped => {
            has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
            is_not_activated(&mut state, &registry, bell, ("Ghoulcaller's Bell", 0), None, Refused::Tapped);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    ghoulcallers_bell_has_each_player_mill_a_card: ghoulcallers_bell((Bell::Rings, 0));
    ghoulcallers_bell_of_the_second_player_has_each_player_mill_a_card: ghoulcallers_bell((Bell::Rings, 1));
    ghoulcallers_bell_has_a_player_with_no_library_mill_nothing: ghoulcallers_bell((Bell::WithALibraryEmpty, 0));
    ghoulcallers_bell_rings_in_the_other_players_turn: ghoulcallers_bell((Bell::InTheOtherPlayersTurn, 0));
    ghoulcallers_bell_rings_the_turn_it_arrives: ghoulcallers_bell((Bell::TheTurnItArrives, 0));
    ghoulcallers_bell_rings_in_each_of_two_turns: ghoulcallers_bell((Bell::EachTurn, 0));
    ghoulcallers_bell_of_the_second_player_rings_in_each_of_two_turns: ghoulcallers_bell((Bell::EachTurn, 1));
    ghoulcallers_bell_tapped_does_not_ring: ghoulcallers_bell((Bell::NotWhenTapped, 0));
}

/// How a row of [`deranged_assistant`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Assistant {
    /// From a library of two.
    Mills,
    FromALibraryOfOne,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// The Assistant is the other player's card.
    OwnedByTheOther,
    /// In response to the other player's Doom Blade at the Assistant.
    InResponseToDoomBlade,
    /// The other player's Doom Blade destroys the Assistant with its
    /// ability on the stack.
    DestroyedInResponse,
    /// Two Assistants over a library of one: the second's cost cannot be
    /// paid once the first's has been.
    NotWithNoCardToMill,
    NotWhenTapped,
    NotTheTurnItArrives,
    /// Its controller holds an instant card for {1} and has no other mana.
    PaysForNoCastBeforeItResolves,
}

/// The controller of `assistant`, who has priority and an empty pool, is
/// offered its ability and plays it: it is on the stack with its cost
/// paid, the Assistant tapped and the top card of their library, and that
/// card only, in their graveyard (CR 602.2b, 601.2h, 701.17a), and no
/// mana made. `expected` is changed to that.
fn is_tapped_to_mill(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, assistant: ObjectId) {
    let you = state.priority_player.expect("someone has priority");
    let ability = is_offered_for_its_cost(state, registry, assistant, ("Deranged Assistant", 0));
    expected.of(assistant).tapped = true;
    expected.takes_the_top_card(you.0, Zone::Graveyard);
    is_activated(state, registry, expected, assistant, &ability);
    std::mem::forget(ability);
}

/// Each player passes and the Assistant's ability resolves: `whose` has
/// one mana more, with no colour. `expected` is changed to that.
fn its_mana_is_made(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, whose: u8) {
    the_top_resolves(state, registry, expected);
    expected.players[usize::from(whose)].mana += 1;
    assert!(state.players[usize::from(whose)].mana_pool.get(ManaType::Colorless) == expected.players[usize::from(whose)].mana);
    assert!(the_same(&everything(state, registry), expected));
}

/// Deranged Assistant, "{T}, Mill a card: Add {C}.", on the battlefield
/// under the player `whose` names with what the Oracle prints, a plain
/// creature of each player's beside it and cards in each player's
/// library.
///
/// It adds mana and is no mana ability: one's "cost and effect don't move
/// any card to or from a library" (CR 605.1a). So its controller is
/// offered it as any activated ability, with priority in either player's
/// turn and with a spell on the stack; played, it is on the stack with
/// its cost paid ([`is_tapped_to_mill`]), and may be responded to; each
/// player passes, it resolves, and they have one {C}. It does so with the
/// Assistant destroyed in response (113.7a). It is the player who
/// controls the Assistant that mills and has the mana, whoever owns it
/// (109.5). Nothing else of the game has changed.
///
/// Its ruling of 2025-01-24 is of the rules before: "Once Deranged
/// Assistant's ability has been activated, it can't be reversed for any
/// reason. If you activate it while casting a spell and discover you
/// can't produce enough mana to pay that spell's costs, the spell is
/// reversed." It took the ability for a mana ability, which a player may
/// activate while they are casting a spell (605.3a). The Oracle's text
/// now says "Activate only as an instant.", and 605.1a that a cost which
/// moves a card from a library is no mana ability's: there is no
/// activating it while casting a spell, and nothing to reverse. The rows
/// follow the rules in force and not that ruling.
///
/// With no card in their library the cost cannot be paid (701.17b), and
/// tapped, or the turn it arrives (302.6), it is not offered; played all
/// the same nothing changes. An instant card for {1} in their hand is not
/// castable for the mana it could make, not even with the Assistant named
/// as what is tapped for it (601.2g: mana abilities are what may be
/// activated then), and once the ability has resolved it is, and that
/// mana is spent on it.
fn deranged_assistant((how, whose): (Assistant, u8)) {
    let (mut registry, mut state, card) = board(Box::new(DerangedAssistant));
    let (you, other) = (PlayerId(whose), PlayerId(1 - whose));
    let assistant = on_the_battlefield(&mut state, &registry, card, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    has_what_is_printed(&state, &registry, assistant, oracle::printed("Deranged Assistant"));
    let one = matches!(how, Assistant::FromALibraryOfOne | Assistant::NotWithNoCardToMill);
    a_library(&mut state, &mut registry, whose, if one { 1 } else { 2 });
    a_library(&mut state, &mut registry, 1 - whose, 2);
    if how == Assistant::OwnedByTheOther {
        state.get_object_mut(assistant).expect("just created").owner = other;
    }

    match how {
        Assistant::Mills | Assistant::FromALibraryOfOne | Assistant::InTheOtherPlayersTurn | Assistant::OwnedByTheOther => {
            let turn = if how == Assistant::InTheOtherPlayersTurn { 1 - whose } else { whose };
            has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
            let mut expected = everything(&state, &registry);
            is_tapped_to_mill(&mut state, &registry, &mut expected, assistant);
            its_mana_is_made(&mut state, &registry, &mut expected, whose);
            nothing_has_triggered(&state, &registry, &expected);
            assert!(!state.players[usize::from(whose)].has_drawn_from_empty);
        }
        Assistant::InResponseToDoomBlade | Assistant::DestroyedInResponse => {
            let a_blade = registry.the_card(Box::new(DoomBlade));
            let blade = holds(&mut state, &registry, a_blade, other);
            let first = how == Assistant::DestroyedInResponse;
            has_priority_in_a_main_phase_of(&mut state, &registry, if first { you } else { other }, if first { whose } else { 1 - whose });
            let mut expected = everything(&state, &registry);
            if first {
                is_tapped_to_mill(&mut state, &registry, &mut expected, assistant);
                play(&mut state, &registry, &Action::PassPriority);
            }
            casts(&mut state, &registry, blade, vec![Target::Object(assistant)]);
            expected.of(blade).zone = Zone::Stack;
            expected.players[usize::from(1 - whose)].mana = 0;
            expected.stack += 1;
            expected.priority = Some(other);
            assert!(the_same(&everything(&state, &registry), &expected));
            if !first {
                comes_to_have_priority(&mut state, &registry, you);
                is_tapped_to_mill(&mut state, &registry, &mut expected, assistant);
                its_mana_is_made(&mut state, &registry, &mut expected, whose);
            }
            the_top_resolves(&mut state, &registry, &mut expected);
            expected.is_buried(assistant, whose);
            expected.is_buried(blade, 1 - whose);
            expected.a_creature_died = true;
            assert!(the_same(&everything(&state, &registry), &expected));
            if first {
                its_mana_is_made(&mut state, &registry, &mut expected, whose);
            }
            nothing_has_triggered(&state, &registry, &expected);
        }
        Assistant::NotWithNoCardToMill => {
            let second = on_the_battlefield(&mut state, &registry, card, whose);
            has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
            let too_late = is_offered_for_its_cost(&mut state, &registry, second, ("Deranged Assistant", 0));
            let mut expected = everything(&state, &registry);
            is_tapped_to_mill(&mut state, &registry, &mut expected, assistant);
            for resolved in [false, true] {
                if resolved {
                    its_mana_is_made(&mut state, &registry, &mut expected, whose);
                }
                assert!(state.players[usize::from(whose)].library_order.is_empty());
                assert!(abilities_offered(&state, &registry, second) == 0);
                play(&mut state, &registry, &too_late);
                assert!(state.awaiting_action.is_none());
                assert!(the_same(&everything(&state, &registry), &expected));
            }
            nothing_has_triggered(&state, &registry, &expected);
            std::mem::forget(too_late);
        }
        Assistant::NotWhenTapped | Assistant::NotTheTurnItArrives => {
            has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
            let why = if how == Assistant::NotWhenTapped { Refused::Tapped } else { Refused::TheTurnItArrives };
            is_not_activated(&mut state, &registry, assistant, ("Deranged Assistant", 0), None, why);
        }
        Assistant::PaysForNoCastBeforeItResolves => {
            let instant = a_card_of(&mut state, &mut registry, AN_INSTANT_CARD, whose, Zone::Hand);
            has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
            cast_is_refused(&mut state, &registry, instant, vec![]);
            let mut tapping_it = the_cast(&state, &registry, instant, vec![]);
            let Action::CastSpell { tap_plan, .. } = &mut tapping_it else { panic!("a cast") };
            tap_plan.push((assistant, 0));
            cast_is_refused_as(&mut state, &registry, tapping_it);

            let mut expected = everything(&state, &registry);
            is_tapped_to_mill(&mut state, &registry, &mut expected, assistant);
            its_mana_is_made(&mut state, &registry, &mut expected, whose);
            casts(&mut state, &registry, instant, vec![]);
            expected.of(instant).zone = Zone::Stack;
            expected.players[usize::from(whose)].mana = 0;
            expected.stack = 1;
            assert!(the_same(&everything(&state, &registry), &expected));
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    deranged_assistant_mills_a_card_and_adds_colorless_as_it_resolves: deranged_assistant((Assistant::Mills, 0));
    deranged_assistant_of_the_second_player_mills_a_card_and_adds_colorless: deranged_assistant((Assistant::Mills, 1));
    deranged_assistant_mills_the_one_card_of_a_library_of_one: deranged_assistant((Assistant::FromALibraryOfOne, 0));
    deranged_assistant_adds_colorless_in_the_other_players_turn: deranged_assistant((Assistant::InTheOtherPlayersTurn, 0));
    deranged_assistant_mills_and_adds_for_its_controller_and_not_its_owner: deranged_assistant((Assistant::OwnedByTheOther, 0));
    deranged_assistant_adds_colorless_in_response_to_doom_blade: deranged_assistant((Assistant::InResponseToDoomBlade, 0));
    deranged_assistant_of_the_second_player_adds_colorless_in_response_to_doom_blade: deranged_assistant((Assistant::InResponseToDoomBlade, 1));
    deranged_assistant_destroyed_in_response_adds_colorless_all_the_same: deranged_assistant((Assistant::DestroyedInResponse, 0));
    deranged_assistant_of_the_second_player_destroyed_in_response_adds_colorless_all_the_same: deranged_assistant((Assistant::DestroyedInResponse, 1));
    deranged_assistant_does_nothing_with_no_card_to_mill: deranged_assistant((Assistant::NotWithNoCardToMill, 0));
    deranged_assistant_tapped_adds_nothing: deranged_assistant((Assistant::NotWhenTapped, 0));
    deranged_assistant_adds_nothing_the_turn_it_arrives: deranged_assistant((Assistant::NotTheTurnItArrives, 0));
    deranged_assistant_pays_for_no_spell_as_it_is_cast_and_for_one_after: deranged_assistant((Assistant::PaysForNoCastBeforeItResolves, 0));
    deranged_assistant_of_the_second_player_pays_for_no_spell_as_it_is_cast_and_for_one_after: deranged_assistant((Assistant::PaysForNoCastBeforeItResolves, 1));
}

/// How a row of [`tree_of_redemption`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Tree {
    /// At 20 life.
    Exchanges,
    AtFiveLife,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// Skeletal Grimace is attached to it, and its controller is at 7
    /// life.
    WithSkeletalGrimace,
    /// The other player casts Victim of Night at it with the ability on
    /// the stack.
    DestroyedInResponse,
    /// In the other player's end step, and again in its controller's
    /// upkeep after.
    AndBackTheNextTurn,
    /// Its controller is at 2 life, and 2 damage is marked on it.
    WithDamageOnIt,
    NotWhenTapped,
    NotTheTurnItArrives,
}

/// The controller of `tree`, the player `whose` names, who has priority,
/// is offered its ability with no mana in their pool and plays it
/// ([`is_tapped_for`]); each player passes and it resolves. `expected`
/// is changed to that: their life total is what its toughness was, and
/// its toughness is what their life total was and whatever `more`
/// another effect adds to it (CR 701.12g, 613.4b-c).
fn is_exchanged(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, tree: ObjectId, whose: u8, more: i32) {
    is_tapped_for(state, registry, expected, tree, ("Tree of Redemption", 0), None);
    the_top_resolves(state, registry, expected);
    let life = expected.players[usize::from(whose)].life;
    let toughness = expected.of(tree).toughness_now.expect("a creature");
    expected.players[usize::from(whose)].life = toughness;
    expected.of(tree).toughness_now = Some(life + more);
}

/// Tree of Redemption, "{T}: Exchange your life total with this
/// creature's toughness.", a 0/13, on the battlefield under the player
/// `whose` names since before this turn with what the Oracle prints, a
/// plain creature of each player's beside it.
///
/// Its controller, with priority in either player's main phase and no
/// mana, is offered the ability; played, it is on the stack with the
/// Tree tapped ([`is_tapped_for`]); each player passes and it resolves:
/// from 20 life they are at 13 and the Tree's toughness is 20, from 5
/// they are at 13 and it is 5 (CR 701.12g: each value becomes what the
/// other was, the player gaining or losing the life that takes). Its
/// power, the other player's life and everything else of the game are as
/// they were.
///
/// The exchange does not end with the turn: made in the other player's
/// end step, the Tree is a 0/20 still in its controller's upkeep, and
/// the ability, activated again there, puts both back.
///
/// With Skeletal Grimace on it, a 1/14, and its controller at 7 life,
/// the ruling of 2018-03-16, "Any toughness-modifying effects, counters,
/// Auras, or Equipment will apply after its toughness is set to your
/// former life total.": they are at 14 life and the Tree's toughness is
/// 8, the 7 it was set to and the Aura's 1 (613.4b-c).
///
/// Destroyed by Victim of Night with the ability on the stack, the
/// ruling of the same day, "If Tree of Redemption isn't on the
/// battlefield when its activated ability resolves, the exchange can't
/// happen and the ability will have no effect.": the ability resolves
/// and its controller's life is what it was.
///
/// With 2 damage marked on it and its controller at 2 life, they are at
/// 13 and the Tree, its toughness 2, has lethal damage and is destroyed
/// (704.5g).
///
/// The ability is not offered, and played all the same nothing changes,
/// with the Tree tapped, or in the turn it came under its controller's
/// control (602.5a) ([`is_not_activated`]).
fn tree_of_redemption((how, whose): (Tree, u8)) {
    const ITS_ABILITY: (&str, usize) = ("Tree of Redemption", 0);
    let (mut registry, mut state, card) = board(Box::new(TreeOfRedemption));
    let (you, other) = (PlayerId(whose), PlayerId(1 - whose));
    let tree = on_the_battlefield(&mut state, &registry, card, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    has_what_is_printed(&state, &registry, tree, oracle::printed("Tree of Redemption"));
    assert!(state.players[0].life == 20 && state.players[1].life == 20);
    let life = match how {
        Tree::AtFiveLife => 5,
        Tree::WithSkeletalGrimace => 7,
        Tree::WithDamageOnIt => 2,
        _ => 20,
    };
    state.players[usize::from(whose)].life = life;
    let is = |state: &GameState, life: i32, toughness: i32| {
        state.players[usize::from(whose)].life == life && state.players[usize::from(1 - whose)].life == 20 && state.effective_power(tree, &registry) == Some(0) && state.effective_toughness(tree, &registry) == Some(toughness)
    };

    match how {
        Tree::Exchanges | Tree::AtFiveLife | Tree::InTheOtherPlayersTurn => {
            let turn = if how == Tree::InTheOtherPlayersTurn { 1 - whose } else { whose };
            has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
            let mut expected = everything(&state, &registry);
            is_exchanged(&mut state, &registry, &mut expected, tree, whose, 0);
            nothing_has_triggered(&state, &registry, &expected);
            assert!(is(&state, 13, life));
        }
        Tree::WithSkeletalGrimace => {
            let a_grimace = registry.the_card(Box::new(SkeletalGrimace));
            let aura = on_the_battlefield(&mut state, &registry, a_grimace, whose);
            state.attach(aura, tree);
            assert!(state.effective_power(tree, &registry) == Some(1) && state.effective_toughness(tree, &registry) == Some(14));
            has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
            let mut expected = everything(&state, &registry);
            is_exchanged(&mut state, &registry, &mut expected, tree, whose, 1);
            nothing_has_triggered(&state, &registry, &expected);
            assert!(state.players[usize::from(whose)].life == 14);
            assert!(state.effective_power(tree, &registry) == Some(1) && state.effective_toughness(tree, &registry) == Some(8));
        }
        Tree::DestroyedInResponse => {
            let a_victim = registry.the_card(Box::new(VictimOfNight));
            has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
            let victim = holds(&mut state, &registry, a_victim, other);
            let mut expected = everything(&state, &registry);
            is_tapped_for(&mut state, &registry, &mut expected, tree, ITS_ABILITY, None);
            comes_to_have_priority(&mut state, &registry, other);
            expected.priority = Some(other);
            casts(&mut state, &registry, victim, vec![Target::Object(tree)]);
            expected.of(victim).zone = Zone::Stack;
            expected.players[usize::from(1 - whose)].mana = 0;
            expected.stack = 2;
            assert!(the_same(&everything(&state, &registry), &expected));
            the_top_resolves(&mut state, &registry, &mut expected);
            expected.has_resolved(victim, Cast { by: 1 - whose, flashback: false }, you);
            expected.is_buried(tree, whose);
            expected.a_creature_died = true;
            assert!(the_same(&everything(&state, &registry), &expected));
            the_top_resolves(&mut state, &registry, &mut expected);
            nothing_has_triggered(&state, &registry, &expected);
            assert!(state.players[0].life == 20 && state.players[1].life == 20);
        }
        Tree::AndBackTheNextTurn => {
            before_the_turn_of(&mut state, whose);
            comes_to_have_priority(&mut state, &registry, you);
            let mut expected = everything(&state, &registry);
            is_exchanged(&mut state, &registry, &mut expected, tree, whose, 0);
            nothing_has_triggered(&state, &registry, &expected);
            assert!(is(&state, 13, 20));
            the_upkeep_begins(&mut state, &registry, &mut expected, whose);
            nothing_has_triggered(&state, &registry, &expected);
            assert!(is(&state, 13, 20));
            is_exchanged(&mut state, &registry, &mut expected, tree, whose, 0);
            nothing_has_triggered(&state, &registry, &expected);
            assert!(is(&state, 20, 13));
        }
        Tree::WithDamageOnIt => {
            state.get_object_mut(tree).expect("just created").damage_marked = 2;
            has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
            let mut expected = everything(&state, &registry);
            is_exchanged(&mut state, &registry, &mut expected, tree, whose, 0);
            expected.is_buried(tree, whose);
            expected.a_creature_died = true;
            nothing_has_triggered(&state, &registry, &expected);
            assert!(state.players[usize::from(whose)].life == 13);
        }
        Tree::NotWhenTapped | Tree::NotTheTurnItArrives => {
            has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
            let why = if how == Tree::NotWhenTapped { Refused::Tapped } else { Refused::TheTurnItArrives };
            is_not_activated(&mut state, &registry, tree, ITS_ABILITY, None, why);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    tree_of_redemption_exchanges_twenty_life_with_its_toughness: tree_of_redemption((Tree::Exchanges, 0));
    tree_of_redemption_of_the_second_player_exchanges_twenty_life_with_its_toughness: tree_of_redemption((Tree::Exchanges, 1));
    tree_of_redemption_exchanges_five_life_with_its_toughness: tree_of_redemption((Tree::AtFiveLife, 0));
    tree_of_redemption_of_the_second_player_exchanges_five_life_with_its_toughness: tree_of_redemption((Tree::AtFiveLife, 1));
    tree_of_redemption_exchanges_in_the_other_players_turn: tree_of_redemption((Tree::InTheOtherPlayersTurn, 0));
    tree_of_redemption_with_skeletal_grimace_keeps_the_auras_toughness: tree_of_redemption((Tree::WithSkeletalGrimace, 0));
    tree_of_redemption_destroyed_in_response_exchanges_nothing: tree_of_redemption((Tree::DestroyedInResponse, 0));
    tree_of_redemption_of_the_second_player_destroyed_in_response_exchanges_nothing: tree_of_redemption((Tree::DestroyedInResponse, 1));
    tree_of_redemption_exchanges_back_the_next_turn: tree_of_redemption((Tree::AndBackTheNextTurn, 0));
    tree_of_redemption_of_the_second_player_exchanges_back_the_next_turn: tree_of_redemption((Tree::AndBackTheNextTurn, 1));
    tree_of_redemption_with_damage_on_it_exchanged_with_as_little_life_is_destroyed: tree_of_redemption((Tree::WithDamageOnIt, 0));
    tree_of_redemption_tapped_exchanges_nothing: tree_of_redemption((Tree::NotWhenTapped, 0));
    tree_of_redemption_exchanges_nothing_the_turn_it_arrives: tree_of_redemption((Tree::NotTheTurnItArrives, 0));
}
