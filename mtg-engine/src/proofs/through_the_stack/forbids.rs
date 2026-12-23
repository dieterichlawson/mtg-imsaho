//! Permanents that say what may be cast or activated and for what, by
//! hand: Heartless Summoning takes {2} from a cost, Rooftop Storm puts
//! {0} in the place of one, Skaab Ruinator is cast from a graveyard,
//! Back from the Brink pays a card's cost and casts nothing. What such a
//! text does is what the engine then offers, so every row here asks for
//! the whole of what is offered, and plays all the same what is not: the
//! engine plays none of it, and the game is as it was. What is offered is
//! then played and resolves. `scripts/kani/claims.tsv` has each row
//! against the lines it is of.

use super::abilities::{comes_to_have_priority, the_top_resolves};
use super::enters::{a_creature_dies, in_the_graveyard, in_the_main_phase_of, A_CREATURE};
use super::steps::{nothing_has_triggered, on_the_battlefield};
use super::*;
use crate::actions::ResolvedChoice;
use crate::cards::doom_blade::DoomBlade;
use crate::cards::isd::{
    heartless_summoning::HeartlessSummoning, makeshift_mauler::MakeshiftMauler, mikaeus_the_lunarch::MikaeusTheLunarch, naturalize::Naturalize,
    rooftop_storm::RooftopStorm, skaab_goliath::SkaabGoliath, skaab_ruinator::SkaabRuinator, stitched_drake::StitchedDrake,
};
use crate::funding::FundingResponse;
use crate::state::{AwaitingAction, ResolutionChoiceKind, StackEntry};
use crate::types::{Color, ManaCost};

const WHITE: ManaSymbol = ManaSymbol::Colored(Color::White);
const BLUE: ManaSymbol = ManaSymbol::Colored(Color::Blue);
const BLACK: ManaSymbol = ManaSymbol::Colored(Color::Black);
const GREEN: ManaSymbol = ManaSymbol::Colored(Color::Green);

/// A cast of `spell` with no target, its additional cost not yet named:
/// for its mana cost, or for `instead` in its place (CR 118.9).
fn a_cast(spell: ObjectId, instead: Option<&[ManaSymbol]>) -> Action {
    Action::CastSpell {
        object_id: spell, targets: Vec::new(), sacrifice: None, exile_count: None, exile_ids: Vec::new(),
        alternative_cost: instead.map(|cost| ManaCost::new(cost.to_vec())), tap_plan: Vec::new(),
    }
}

/// Of the casts of `spell` the engine offers the player it is asking those
/// `ways` names, each once and with no land tapped for it, and no other:
/// `None` for its mana cost, `Some` for that cost in its place.
fn is_offered_cast_exactly(state: &GameState, registry: &CardRegistry, spell: ObjectId, ways: &[Option<&[ManaSymbol]>]) {
    let legal = crate::engine::legal_actions(state, registry);
    for way in ways {
        let one = a_cast(spell, *way);
        assert!(legal.actions.iter().filter(|action| **action == one).count() == 1);
        std::mem::forget(one);
    }
    assert!(legal.actions.iter().filter(|action| matches!(action, Action::CastSpell { object_id, .. } if *object_id == spell)).count() == ways.len());
    std::mem::forget(legal);
}

/// The engine offers the player it is asking no cast of `spell`; and
/// answered with the cast of it for its mana cost, and with the cast of it
/// for {0}, plays neither: "A player can begin to cast a spell only if a
/// rule or effect allows that player to cast it and no rule or effect
/// prohibits that player from casting it." (CR 601.3), and "Unpayable
/// costs can't be paid." (601.2h). The whole game is as it was after each.
fn is_not_cast_at_all(state: &mut GameState, registry: &CardRegistry, spell: ObjectId) {
    is_offered_cast_exactly(state, registry, spell, &[]);
    cast_is_refused_as(state, registry, a_cast(spell, None));
    cast_is_refused_as(state, registry, a_cast(spell, Some(&[])));
}

/// The player with priority casts `spell` for its mana cost or for
/// `instead`, as the engine offers it, and is asked nothing: it is on top
/// of the stack and no longer where it was, `left` mana is still in their
/// pool, and they have priority (CR 601.2a, 601.2h-i, 117.3c). `expected`
/// is changed to that, and the whole game is as it says.
fn is_cast_with_mana_left(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, spell: ObjectId, instead: Option<&[ManaSymbol]>, left: u32) {
    let caster = state.priority_player.expect("the caster has priority");
    let cast = a_cast(spell, instead);
    play(state, registry, &cast);
    std::mem::forget(cast);
    assert!(state.awaiting_action.is_none() && state.stack.last().and_then(StackEntry::as_spell) == Some(spell));
    if expected.of(spell).zone == Zone::Graveyard {
        expected.leaves_the_graveyard(spell, caster.0);
    }
    expected.of(spell).zone = Zone::Stack;
    expected.stack += 1;
    expected.players[usize::from(caster.0)].mana = left;
    expected.priority = Some(caster);
    assert!(the_same(&everything(state, registry), expected));
}

/// The spell or permanent `id` has the mana cost `printed`, whatever was
/// paid for it: "An alternative cost doesn't change a spell's mana cost,
/// only what its controller has to pay to cast it." (CR 118.9c), and
/// "Paying a cost changed or reduced by an effect counts as paying the
/// original cost." (118.7).
fn has_the_mana_cost(state: &GameState, registry: &CardRegistry, id: ObjectId, printed: Option<&[ManaSymbol]>) {
    match (state.face_cost(id, registry), printed) {
        (Some(cost), Some(printed)) => {
            assert!(cost.symbols == printed);
        }
        (None, None) => {}
        _ => panic!("a mana cost where none is printed, or none where one is"),
    }
}

/// Each permanent of a plain card just resolved: on the battlefield under
/// its caster as it prints, new there this turn, its power and toughness
/// `less` each than printed. A card that is no permanent card is in its
/// owner's graveyard.
fn has_resolved_as_printed(expected: &mut Everything, spell: ObjectId, card: Plain, by: u8, less: i32) {
    if card.types.contains(&CardType::Instant) || card.types.contains(&CardType::Sorcery) {
        expected.is_buried(spell, by);
        return;
    }
    let seen = what_it_prints(card).on_the_battlefield(*expected.of(spell), 0);
    *expected.of(spell) = Seen { power_now: seen.power_now.map(|p| p - less), toughness_now: seen.toughness_now.map(|t| t - less), ..seen };
}

// ---- Heartless Summoning.

/// A 4/4 creature card for `cost` that prints nothing else.
const fn a_beast(cost: &'static [ManaSymbol]) -> Plain {
    Plain { name: "Plain Beast", cost: Some(cost), power: Some(4), toughness: Some(4), ..A_CREATURE_CARD }
}

/// A card of `types` for `cost` that is no creature card and prints
/// nothing else.
const fn no_creature(name: &'static str, types: &'static [CardType], cost: &'static [ManaSymbol]) -> Plain {
    Plain { name, types, cost: Some(cost), power: None, toughness: None, ..A_CREATURE_CARD }
}

/// Heartless Summoning, "Creature spells you cast cost {2} less to cast.",
/// so many of them (none to three) under the player `summonings.1` names.
/// The player `by` names casts `card`, a plain card of any types whose
/// toughness, if it has one, is more than the Summonings are, from their
/// hand in their own main phase; `pays` is what the Oracle's text and the
/// rules leave of its cost for them to pay.
///
/// With one mana less than `pays` in their pool, and with as much mana as
/// it but none of any colour where it has a coloured symbol, the engine
/// does not offer the cast, and does not play it. With the mana of `pays`
/// it offers it once, and played it leaves the pool empty: the spell costs
/// that and no more and no less. On the stack it has the mana cost it
/// prints ([`has_the_mana_cost`]). Resolved it is what it prints, but for
/// "Creatures you control get -1/-1.", once for each Summoning of theirs.
///
/// What is left of a cost: "Effects that reduce a cost by an amount of
/// generic mana affect only the generic mana component of that cost. They
/// can't affect the colored or colorless mana components of that cost."
/// (CR 118.7a; the card's ruling of 2025-01-24: "Heartless Summoning's
/// first ability can only reduce the generic mana portion of a creature
/// spell's cost."), and "If the mana component of the total cost is
/// reduced to nothing by cost reduction effects, it is considered to be
/// {0}. It can't be reduced to less than {0}." (601.2f). Each Summoning
/// takes its {2}. A spell that is no creature spell, and one the other
/// player casts, cost what they print: "you" is the controller of the
/// Summoning (109.5).
fn heartless_summoning_takes((card, pays, summonings, by): (Plain, &'static [ManaSymbol], (usize, u8), u8)) {
    let (mut registry, mut state, summoning) = board(Box::new(HeartlessSummoning));
    for _ in 0..summonings.0 {
        on_the_battlefield(&mut state, &registry, summoning, summonings.1);
    }
    let (caster, me) = (PlayerId(by), usize::from(by));
    in_the_main_phase_of(&mut state, by);
    let spell = a_card_of(&mut state, &mut registry, card, by, Zone::Hand);
    if !pays.is_empty() {
        mana_for_one_less(&mut state, caster, pays);
        is_offered_cast_exactly(&state, &registry, spell, &[]);
        cast_is_refused_as(&mut state, &registry, a_cast(spell, None));
        state.players[me].mana_pool.empty();
    }
    if pays.iter().any(|symbol| matches!(symbol, ManaSymbol::Colored(_))) {
        has_only_mana_of_no_colour(&mut state, caster, pays);
        is_offered_cast_exactly(&state, &registry, spell, &[]);
        cast_is_refused_as(&mut state, &registry, a_cast(spell, None));
        state.players[me].mana_pool.empty();
    }
    mana_for_symbols(&mut state, caster, pays);
    let mut expected = everything(&state, &registry);

    is_offered_cast_exactly(&state, &registry, spell, &[None]);
    is_cast_with_mana_left(&mut state, &registry, &mut expected, spell, None, 0);
    has_the_mana_cost(&state, &registry, spell, card.cost);
    the_top_resolves(&mut state, &registry, &mut expected);
    let less = if by == summonings.1 { i32::try_from(summonings.0).expect("a few") } else { 0 };
    has_resolved_as_printed(&mut expected, spell, card, by, less);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    heartless_summoning_takes_two_of_five_generic_mana: heartless_summoning_takes((a_beast(&[ManaSymbol::Generic(5)]), &[ManaSymbol::Generic(3)], (1, 0), 0));
    heartless_summoning_of_the_second_player_takes_two_of_five_generic_mana: heartless_summoning_takes((a_beast(&[ManaSymbol::Generic(5)]), &[ManaSymbol::Generic(3)], (1, 1), 1));
    heartless_summoning_takes_two_of_three_generic_mana_and_leaves_the_green: heartless_summoning_takes((a_beast(&[ManaSymbol::Generic(3), GREEN, GREEN]), &[ManaSymbol::Generic(1), GREEN, GREEN], (1, 0), 0));
    heartless_summoning_takes_both_of_two_generic_mana_and_leaves_the_black: heartless_summoning_takes((a_beast(&[ManaSymbol::Generic(2), BLACK]), &[BLACK], (1, 0), 0));
    heartless_summoning_takes_the_one_generic_mana_and_leaves_the_black: heartless_summoning_takes((a_beast(&[ManaSymbol::Generic(1), BLACK]), &[BLACK], (1, 0), 0));
    heartless_summoning_takes_nothing_of_a_cost_with_no_generic_mana: heartless_summoning_takes((a_beast(&[BLACK, BLACK]), &[BLACK, BLACK], (1, 0), 0));
    heartless_summoning_leaves_nothing_of_two_generic_mana: heartless_summoning_takes((a_beast(&[ManaSymbol::Generic(2)]), &[], (1, 0), 0));
    heartless_summoning_leaves_nothing_of_one_generic_mana: heartless_summoning_takes((a_beast(&[ManaSymbol::Generic(1)]), &[], (1, 0), 0));
    heartless_summoning_leaves_nothing_of_a_cost_of_none: heartless_summoning_takes((a_beast(&[ManaSymbol::Generic(0)]), &[], (1, 0), 0));
    heartless_summoning_and_a_second_take_four_of_five_generic_mana: heartless_summoning_takes((a_beast(&[ManaSymbol::Generic(5), BLACK]), &[ManaSymbol::Generic(1), BLACK], (2, 0), 0));
    heartless_summoning_and_a_second_take_all_of_three_generic_mana_and_leave_the_black: heartless_summoning_takes((a_beast(&[ManaSymbol::Generic(3), BLACK]), &[BLACK], (2, 0), 0));
    heartless_summoning_and_two_more_take_six_of_seven_generic_mana: heartless_summoning_takes((a_beast(&[ManaSymbol::Generic(7)]), &[ManaSymbol::Generic(1)], (3, 0), 0));
    heartless_summoning_takes_two_of_an_artifact_creatures_cost: heartless_summoning_takes((Plain { types: &[CardType::Artifact, CardType::Creature], ..a_beast(&[ManaSymbol::Generic(3)]) }, &[ManaSymbol::Generic(1)], (1, 0), 0));
    heartless_summoning_takes_nothing_from_the_other_players_creature: heartless_summoning_takes((a_beast(&[ManaSymbol::Generic(3), GREEN]), &[ManaSymbol::Generic(3), GREEN], (1, 0), 1));
    heartless_summoning_of_the_second_player_takes_nothing_from_the_first_players_creature: heartless_summoning_takes((a_beast(&[ManaSymbol::Generic(3), GREEN]), &[ManaSymbol::Generic(3), GREEN], (1, 1), 0));
    heartless_summoning_takes_nothing_from_a_sorcery: heartless_summoning_takes((no_creature("Plain Sorcery", &[CardType::Sorcery], &[ManaSymbol::Generic(3)]), &[ManaSymbol::Generic(3)], (1, 0), 0));
    heartless_summoning_takes_nothing_from_an_instant: heartless_summoning_takes((no_creature("Plain Instant", &[CardType::Instant], &[ManaSymbol::Generic(2), BLUE]), &[ManaSymbol::Generic(2), BLUE], (1, 0), 0));
    heartless_summoning_takes_nothing_from_an_artifact: heartless_summoning_takes((no_creature("Plain Artifact", &[CardType::Artifact], &[ManaSymbol::Generic(2)]), &[ManaSymbol::Generic(2)], (1, 0), 0));
    heartless_summoning_takes_nothing_from_an_enchantment: heartless_summoning_takes((no_creature("Plain Enchantment", &[CardType::Enchantment], &[ManaSymbol::Generic(1), WHITE]), &[ManaSymbol::Generic(1), WHITE], (1, 0), 0));
    heartless_summoning_takes_nothing_from_a_planeswalker: heartless_summoning_takes((Plain { loyalty: Some(3), ..no_creature("Plain Planeswalker", &[CardType::Planeswalker], &[ManaSymbol::Generic(3), GREEN]) }, &[ManaSymbol::Generic(3), GREEN], (1, 0), 0));
}

/// What the player `by` names pays of a Mikaeus, the Lunarch, {X}{W}, as
/// they answer the question of X: that they announce `x` and pay `mana`
/// colourless mana for it.
fn announces(x: u32, mana: u32) -> Action {
    let mut funds = FundingResponse { x: Some(x), ..FundingResponse::default() };
    if mana > 0 {
        funds.pool.insert(ManaType::Colorless, mana);
    }
    Action::ResolveChoice { choice: ResolvedChoice::XFunding(funds) }
}

/// Mikaeus, the Lunarch, {X}{W}, "Mikaeus enters with X +1/+1 counters on
/// it.", cast by the player `by` names beside their Heartless Summoning,
/// for an X of `x`, any at all, with `spare` colourless mana more in their
/// pool than that costs, any at all.
///
/// The value of X is announced before the total cost is determined (CR
/// 601.2b, 601.2f, 107.3a), and it is generic mana the {2} comes off (107.4b,
/// 118.7a): with an X of 0, 1, 2 and 3 he costs {W}, {W}, {W} and {1}{W}.
/// The engine offers the cast with the {W} and that much more, and asks
/// its caster for X, with nothing paid yet: the largest they may announce
/// is two more than the mana they have beside the {W}. Answered with `x`
/// and one mana more for it than it costs, or, of an X that costs mana,
/// with one less, it takes neither: the question stands and the game is as
/// it was. Answered with `x` and what it costs, the spell is on the stack,
/// its X the one announced, and `spare` mana is left.
///
/// Resolved, he has X counters, and is an X/X less the one of "Creatures
/// you control get -1/-1.": for an X of 0 or 1 his toughness is 0 or less
/// and he is put into his owner's graveyard (704.5f).
fn heartless_summoning_and_x((x, spare, by): (u32, u32, u8)) {
    let (mut registry, mut state, summoning) = board(Box::new(HeartlessSummoning));
    let mikaeus = registry.register(Box::new(MikaeusTheLunarch));
    on_the_battlefield(&mut state, &registry, summoning, by);
    in_the_main_phase_of(&mut state, by);
    let spell = state.create_card(mikaeus, PlayerId(by), Zone::Hand, &registry);
    let (caster, me, costs) = (PlayerId(by), usize::from(by), if x < 2 { 0 } else { x - 2 });
    assert!(oracle::cost("Mikaeus, the Lunarch") == [ManaSymbol::X, WHITE]);
    state.players[me].mana_pool.add(ManaType::Colorless, costs + spare);
    is_offered_cast_exactly(&state, &registry, spell, &[]);
    state.players[me].mana_pool.add(ManaType::White, 1);
    let mut expected = everything(&state, &registry);

    is_offered_cast_exactly(&state, &registry, spell, &[None]);
    let cast = a_cast(spell, None);
    play(&mut state, &registry, &cast);
    std::mem::forget(cast);
    expected.asked = true;
    let wrong = [announces(x, costs + 1), announces(x, if costs == 0 { 1 } else { costs - 1 }), announces(costs + spare + 3, costs + spare)];
    for answer in &wrong {
        match &state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseXFunding { options, is_ability, .. } }) => {
                assert!(*player == caster && *source == spell && !*is_ability);
                assert!(options.max_announceable_x() == costs + spare + 2 && options.groups.is_empty());
            }
            _ => panic!("the engine asks for X"),
        }
        assert!(the_same(&everything(&state, &registry), &expected));
        play(&mut state, &registry, answer);
    }
    std::mem::forget(wrong);
    assert!(the_same(&everything(&state, &registry), &expected));
    let answer = announces(x, costs);
    play(&mut state, &registry, &answer);
    std::mem::forget(answer);
    expected.asked = false;
    expected.of(spell).zone = Zone::Stack;
    expected.stack = 1;
    expected.players[me].mana = spare;
    assert!(the_same(&everything(&state, &registry), &expected));
    assert!(state.get_object(spell).expect("still an object").x_value == Some(x));

    the_top_resolves(&mut state, &registry, &mut expected);
    if x < 2 {
        expected.is_buried(spell, by);
        expected.a_creature_died = true;
    } else {
        let size = i32::try_from(x).expect("a few") - 1;
        let seen = expected.of(spell);
        *seen = Seen { zone: Zone::Battlefield, sick: true, counters: x, power_now: Some(size), toughness_now: Some(size), ..*seen };
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    heartless_summoning_pays_for_an_x_of_none: heartless_summoning_and_x((0, 0, 0));
    heartless_summoning_pays_for_an_x_of_one: heartless_summoning_and_x((1, 0, 0));
    heartless_summoning_pays_for_an_x_of_two: heartless_summoning_and_x((2, 0, 0));
    heartless_summoning_pays_for_two_of_an_x_of_three: heartless_summoning_and_x((3, 0, 0));
    heartless_summoning_pays_for_two_of_an_x_of_five: heartless_summoning_and_x((5, 0, 0));
    heartless_summoning_of_the_second_player_pays_for_an_x_of_two: heartless_summoning_and_x((2, 0, 1));
    heartless_summoning_of_the_second_player_pays_for_two_of_an_x_of_three: heartless_summoning_and_x((3, 0, 1));
    heartless_summoning_pays_for_an_x_of_one_with_two_mana_to_spare: heartless_summoning_and_x((1, 2, 0));
    heartless_summoning_pays_for_two_of_an_x_of_three_with_one_mana_to_spare: heartless_summoning_and_x((3, 1, 0));
}

/// The permanent `gone`, an artifact or an enchantment under the player
/// `whose` names, is destroyed by the other player, who casts Naturalize,
/// "Destroy target artifact or enchantment.", from their hand at it, in
/// the main phase of the player who has priority with the stack empty.
/// `expected` is changed to that: both cards are in their owners'
/// graveyards, and the active player has priority.
fn is_naturalized(state: &mut GameState, registry: &mut CardRegistry, expected: &mut Everything, naturalize: ObjectId, gone: ObjectId, whose: u8) {
    let other = 1 - whose;
    comes_to_have_priority(state, registry, PlayerId(other));
    mana_for_symbols(state, PlayerId(other), oracle::cost("Naturalize"));
    casts(state, registry, naturalize, vec![Target::Object(gone)]);
    all_pass(state, registry);
    expected.is_buried(gone, whose);
    expected.has_resolved(naturalize, Cast { by: other, flashback: false }, state.active_player);
    nothing_has_triggered(state, registry, expected);
}

/// A Naturalize in the hand of the player `whose` names.
fn a_naturalize(state: &mut GameState, registry: &mut CardRegistry, whose: u8) -> ObjectId {
    let card = registry.register(Box::new(Naturalize));
    state.create_card(card, PlayerId(whose), Zone::Hand, registry)
}

/// "Creature spells you cast cost {2} less to cast." is so while Heartless
/// Summoning is on the battlefield and no longer (CR 604.2). In a main
/// phase of the player `by` names, who controls it and holds a 4/4
/// creature card for {3}{G}, the engine offers them the creature for
/// {1}{G}. The other player destroys the Summoning with Naturalize; it
/// offers it for {1}{G} no more, with the Summoning in their graveyard,
/// but for the {3}{G} it prints, and it enters a 4/4.
fn heartless_summoning_leaves(by: u8) {
    let (mut registry, mut state, summoning) = board(Box::new(HeartlessSummoning));
    let gone = on_the_battlefield(&mut state, &registry, summoning, by);
    let naturalize = a_naturalize(&mut state, &mut registry, 1 - by);
    in_the_main_phase_of(&mut state, by);
    let (caster, me, card) = (PlayerId(by), usize::from(by), a_beast(&[ManaSymbol::Generic(3), GREEN]));
    let spell = a_card_of(&mut state, &mut registry, card, by, Zone::Hand);
    let less = &[ManaSymbol::Generic(1), GREEN];
    let mut expected = everything(&state, &registry);
    mana_for_symbols(&mut state, caster, less);
    is_offered_cast_exactly(&state, &registry, spell, &[None]);
    state.players[me].mana_pool.empty();

    is_naturalized(&mut state, &mut registry, &mut expected, naturalize, gone, by);
    mana_for_symbols(&mut state, caster, less);
    is_not_cast_at_all(&mut state, &registry, spell);
    state.players[me].mana_pool.add(ManaType::Colorless, 2);
    is_cast_with_mana_left(&mut state, &registry, &mut expected, spell, None, 0);
    the_top_resolves(&mut state, &registry, &mut expected);
    has_resolved_as_printed(&mut expected, spell, card, by, 0);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    heartless_summoning_destroyed_takes_nothing_from_a_creature: heartless_summoning_leaves(0);
    heartless_summoning_of_the_second_player_destroyed_takes_nothing_from_a_creature: heartless_summoning_leaves(1);
}

// ---- Rooftop Storm.

/// A 3/2 creature card of the subtypes `subtypes` for {2}{B}.
const fn a_ghoul(subtypes: &'static [&'static str]) -> Plain {
    Plain { name: "Plain Ghoul", subtypes, cost: Some(&[ManaSymbol::Generic(2), BLACK]), power: Some(3), toughness: Some(2), ..A_CREATURE_CARD }
}

/// Rooftop Storm, "You may pay {0} rather than pay the mana cost for Zombie
/// creature spells you cast.", under the player `whose` names. The player
/// `by` names casts `card`, a plain card of any kind, from their hand in
/// their own main phase, for {0} (`for_nothing`) or for its mana cost;
/// `may` is whether the text says of it that they may pay {0}: that it is a
/// Zombie creature spell and that they control the Storm.
///
/// With no mana in their pool the engine offers it for {0} if they may, and
/// no other way; with the mana of its printed cost it offers it for that,
/// and for {0} too if they may ("you may", CR 601.2b: which of them is
/// their choice as they cast it). Where they may not, the cast for {0} is
/// not played either, with the mana there or without. Cast for {0}, all of
/// that mana is still in their pool; cast for its mana cost none of it is.
/// Its mana cost is what it prints all the same ([`has_the_mana_cost`]; the
/// card's ruling of 2011-09-22: "The mana cost and mana value of the spell
/// are unchanged. Rooftop Storm only changes what you pay."). It resolves,
/// and is what it prints.
fn rooftop_storm_lets((card, may, for_nothing, whose, by): (Plain, bool, bool, u8, u8)) {
    assert!(may || !for_nothing);
    let (mut registry, mut state, storm) = board(Box::new(RooftopStorm));
    on_the_battlefield(&mut state, &registry, storm, whose);
    let (caster, cost) = (PlayerId(by), card.cost.expect("a card with a cost"));
    in_the_main_phase_of(&mut state, by);
    let spell = a_card_of(&mut state, &mut registry, card, by, Zone::Hand);
    if may {
        is_offered_cast_exactly(&state, &registry, spell, &[Some(&[])]);
        cast_is_refused_as(&mut state, &registry, a_cast(spell, None));
    } else {
        is_not_cast_at_all(&mut state, &registry, spell);
    }
    mana_for_symbols(&mut state, caster, cost);
    let mut expected = everything(&state, &registry);
    let mana = expected.players[usize::from(by)].mana;

    if may {
        is_offered_cast_exactly(&state, &registry, spell, &[None, Some(&[])]);
    } else {
        is_offered_cast_exactly(&state, &registry, spell, &[None]);
        cast_is_refused_as(&mut state, &registry, a_cast(spell, Some(&[])));
    }
    if for_nothing {
        is_cast_with_mana_left(&mut state, &registry, &mut expected, spell, Some(&[]), mana);
    } else {
        is_cast_with_mana_left(&mut state, &registry, &mut expected, spell, None, 0);
    }
    has_the_mana_cost(&state, &registry, spell, card.cost);
    the_top_resolves(&mut state, &registry, &mut expected);
    has_resolved_as_printed(&mut expected, spell, card, by, 0);
    if state.get_object(spell).expect("still an object").zone == Zone::Battlefield {
        has_the_mana_cost(&state, &registry, spell, card.cost);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    rooftop_storm_lets_a_zombie_be_cast_for_nothing: rooftop_storm_lets((a_ghoul(&["Zombie"]), true, true, 0, 0));
    rooftop_storm_of_the_second_player_lets_their_zombie_be_cast_for_nothing: rooftop_storm_lets((a_ghoul(&["Zombie"]), true, true, 1, 1));
    rooftop_storm_lets_a_zombie_be_cast_for_its_mana_cost: rooftop_storm_lets((a_ghoul(&["Zombie"]), true, false, 0, 0));
    rooftop_storm_of_the_second_player_lets_their_zombie_be_cast_for_its_mana_cost: rooftop_storm_lets((a_ghoul(&["Zombie"]), true, false, 1, 1));
    rooftop_storm_lets_a_zombie_of_two_creature_types_be_cast_for_nothing: rooftop_storm_lets((a_ghoul(&["Giant", "Zombie"]), true, true, 0, 0));
    rooftop_storm_lets_an_artifact_creature_zombie_be_cast_for_nothing: rooftop_storm_lets((Plain { types: &[CardType::Artifact, CardType::Creature], ..a_ghoul(&["Zombie"]) }, true, true, 0, 0));
    rooftop_storm_does_not_let_a_creature_that_is_no_zombie_be_cast_for_nothing: rooftop_storm_lets((a_ghoul(&["Skeleton"]), false, false, 0, 0));
    rooftop_storm_does_not_let_a_creature_of_no_creature_type_be_cast_for_nothing: rooftop_storm_lets((a_ghoul(&[]), false, false, 0, 0));
    rooftop_storm_does_not_let_a_zombie_that_is_no_creature_be_cast_for_nothing: rooftop_storm_lets((Plain { subtypes: &["Zombie"], ..no_creature("Plain Sorcery", &[CardType::Sorcery], &[ManaSymbol::Generic(2)]) }, false, false, 0, 0));
    rooftop_storm_does_not_let_the_other_players_zombie_be_cast_for_nothing: rooftop_storm_lets((a_ghoul(&["Zombie"]), false, false, 0, 1));
    rooftop_storm_of_the_second_player_does_not_let_the_first_players_zombie_be_cast_for_nothing: rooftop_storm_lets((a_ghoul(&["Zombie"]), false, false, 1, 0));
}

/// A Zombie creature card with no mana cost, in the hand of the player `by`
/// names in their main phase, beside their Rooftop Storm. It has an
/// "unpayable cost" (CR 118.6, 202.1b), and with nine mana of each kind in
/// their pool the engine does not offer it for that and does not play it
/// ("attempting to pay an unpayable cost is an illegal action"). But "If an
/// alternative cost is applied to an unpayable cost, ... the alternative
/// cost may be paid" (118.6a): it is offered for {0}, cast with every mana
/// still in the pool, and resolves.
fn rooftop_storm_and_a_zombie_with_no_mana_cost(by: u8) {
    use ManaType::{Black, Blue, Colorless, Green, Red, White};
    let (mut registry, mut state, storm) = board(Box::new(RooftopStorm));
    on_the_battlefield(&mut state, &registry, storm, by);
    in_the_main_phase_of(&mut state, by);
    let card = Plain { cost: None, ..a_ghoul(&["Zombie"]) };
    let spell = a_card_of(&mut state, &mut registry, card, by, Zone::Hand);
    for kind in [White, Blue, Black, Red, Green, Colorless] {
        state.players[usize::from(by)].mana_pool.add(kind, 9);
    }
    let mut expected = everything(&state, &registry);
    is_offered_cast_exactly(&state, &registry, spell, &[Some(&[])]);
    cast_is_refused_as(&mut state, &registry, a_cast(spell, None));
    is_cast_with_mana_left(&mut state, &registry, &mut expected, spell, Some(&[]), 54);
    has_the_mana_cost(&state, &registry, spell, None);
    the_top_resolves(&mut state, &registry, &mut expected);
    has_resolved_as_printed(&mut expected, spell, card, by, 0);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// A Zombie creature card for {X}{B}, a 3/2, cast by the player `by` names
/// for {0} beside their Rooftop Storm, with three mana in their pool. "If a
/// player is casting a spell that has an {X} in its mana cost, the value of
/// X isn't defined by the text of that spell, and an effect lets that
/// player cast that spell while paying neither its mana cost nor an
/// alternative cost that includes X, then the only legal choice for X is
/// 0." (CR 107.3b). The engine asks them nothing, X is 0, and the three
/// mana are still in their pool.
fn rooftop_storm_and_x(by: u8) {
    let (mut registry, mut state, storm) = board(Box::new(RooftopStorm));
    on_the_battlefield(&mut state, &registry, storm, by);
    in_the_main_phase_of(&mut state, by);
    let card = Plain { cost: Some(&[ManaSymbol::X, BLACK]), ..a_ghoul(&["Zombie"]) };
    let spell = a_card_of(&mut state, &mut registry, card, by, Zone::Hand);
    state.players[usize::from(by)].mana_pool.add(ManaType::Colorless, 3);
    let mut expected = everything(&state, &registry);
    is_offered_cast_exactly(&state, &registry, spell, &[Some(&[])]);
    is_cast_with_mana_left(&mut state, &registry, &mut expected, spell, Some(&[]), 3);
    assert!(state.get_object(spell).expect("still an object").x_value.unwrap_or(0) == 0);
    has_the_mana_cost(&state, &registry, spell, card.cost);
    the_top_resolves(&mut state, &registry, &mut expected);
    has_resolved_as_printed(&mut expected, spell, card, by, 0);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// Rooftop Storm says for what a Zombie creature spell is cast and not
/// when: in the upkeep of the player `by` names, who controls the Storm and
/// holds a Zombie creature card (`turn` theirs), and in the other player's
/// main phase (`turn` the other's), the engine does not offer it for {0} or
/// for its mana cost, with that mana there, and plays neither (CR 302.1).
fn rooftop_storm_gives_no_other_time((turn, by): (u8, u8)) {
    let (mut registry, mut state, storm) = board(Box::new(RooftopStorm));
    on_the_battlefield(&mut state, &registry, storm, by);
    let card = a_ghoul(&["Zombie"]);
    let spell = a_card_of(&mut state, &mut registry, card, by, Zone::Hand);
    in_the_main_phase_of(&mut state, turn);
    if turn == by {
        state.step = Step::Upkeep;
    }
    comes_to_have_priority(&mut state, &registry, PlayerId(by));
    mana_for_symbols(&mut state, PlayerId(by), card.cost.expect("a card with a cost"));
    is_not_cast_at_all(&mut state, &registry, spell);
    std::mem::forget((registry, state));
}

/// "You may pay {0}" is so while Rooftop Storm is on the battlefield and no
/// longer (CR 604.2): the other player destroys the Storm of the player
/// `by` names with Naturalize, and the Zombie in their hand that the engine
/// offered them for {0} it offers for its mana cost alone.
fn rooftop_storm_leaves(by: u8) {
    let (mut registry, mut state, storm) = board(Box::new(RooftopStorm));
    let gone = on_the_battlefield(&mut state, &registry, storm, by);
    let naturalize = a_naturalize(&mut state, &mut registry, 1 - by);
    in_the_main_phase_of(&mut state, by);
    let card = a_ghoul(&["Zombie"]);
    let spell = a_card_of(&mut state, &mut registry, card, by, Zone::Hand);
    let mut expected = everything(&state, &registry);
    is_offered_cast_exactly(&state, &registry, spell, &[Some(&[])]);

    is_naturalized(&mut state, &mut registry, &mut expected, naturalize, gone, by);
    is_not_cast_at_all(&mut state, &registry, spell);
    mana_for_symbols(&mut state, PlayerId(by), card.cost.expect("a card with a cost"));
    is_offered_cast_exactly(&state, &registry, spell, &[None]);
    is_cast_with_mana_left(&mut state, &registry, &mut expected, spell, None, 0);
    the_top_resolves(&mut state, &registry, &mut expected);
    has_resolved_as_printed(&mut expected, spell, card, by, 0);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    rooftop_storm_lets_a_zombie_with_no_mana_cost_be_cast_for_nothing: rooftop_storm_and_a_zombie_with_no_mana_cost(0);
    rooftop_storm_of_the_second_player_lets_a_zombie_with_no_mana_cost_be_cast_for_nothing: rooftop_storm_and_a_zombie_with_no_mana_cost(1);
    rooftop_storm_lets_a_zombie_with_x_in_its_cost_be_cast_for_nothing_and_an_x_of_none: rooftop_storm_and_x(0);
    rooftop_storm_of_the_second_player_lets_a_zombie_with_x_in_its_cost_be_cast_for_nothing_and_an_x_of_none: rooftop_storm_and_x(1);
    rooftop_storm_does_not_let_a_zombie_be_cast_in_an_upkeep: rooftop_storm_gives_no_other_time((0, 0));
    rooftop_storm_does_not_let_a_zombie_be_cast_in_the_turn_of_the_other_player: rooftop_storm_gives_no_other_time((1, 0));
    rooftop_storm_of_the_second_player_does_not_let_a_zombie_be_cast_in_the_turn_of_the_first: rooftop_storm_gives_no_other_time((0, 1));
    rooftop_storm_destroyed_does_not_let_a_zombie_be_cast_for_nothing: rooftop_storm_leaves(0);
    rooftop_storm_of_the_second_player_destroyed_does_not_let_a_zombie_be_cast_for_nothing: rooftop_storm_leaves(1);
}

/// A Zombie card of the Oracle's name `name` with "As an additional cost to
/// cast this spell, exile [`exiles`] creature card[s] from your
/// graveyard.", cast by the player `by` names from their hand beside their
/// Rooftop Storm, for {0} (`for_nothing`) or for its mana cost, with `there`
/// creature cards in their graveyard, one to four, and a card that is no
/// creature card.
///
/// "You must still pay any mandatory additional costs, such as exiling a
/// creature card from your graveyard for Makeshift Mauler." (the Storm's
/// ruling of 2011-09-22; CR 118.8, 118.9d: "If an alternative cost is being
/// paid to cast a spell, any additional costs, cost increases, and cost
/// reductions that affect that spell are applied to that alternative
/// cost."). With fewer creature cards there than it asks for the engine
/// offers no cast of it, for {0} or for its mana cost with that mana there,
/// and plays none. With as many or more it offers both, asks which cards to
/// exile once the cast is begun ([`is_asked_what_to_exile`]), no fewer and
/// no more than the text says, and those named are exiled. Resolved, it is
/// what the Oracle prints.
fn rooftop_storm_and_an_additional_cost((card, name, exiles, there, for_nothing, by): (Box<dyn CardBehavior>, &'static str, usize, usize, bool, u8)) {
    let (mut registry, mut state, storm) = board(Box::new(RooftopStorm));
    let card = registry.register(card);
    let (caster, printed) = (PlayerId(by), oracle::printed(name));
    on_the_battlefield(&mut state, &registry, storm, by);
    in_the_main_phase_of(&mut state, by);
    let mut dead = Vec::with_capacity(4);
    for _ in 0..there {
        dead.push(in_the_graveyard(&mut state, &mut registry, A_CREATURE, by));
    }
    in_the_graveyard(&mut state, &mut registry, A_SORCERY_CARD, by);
    let spell = state.create_card(card, caster, Zone::Hand, &registry);
    if there < exiles {
        is_not_cast_at_all(&mut state, &registry, spell);
        mana_for_symbols(&mut state, caster, printed.cost);
        is_not_cast_at_all(&mut state, &registry, spell);
        std::mem::forget((registry, state, dead));
        return;
    }
    is_offered_cast_exactly(&state, &registry, spell, &[Some(&[])]);
    mana_for_symbols(&mut state, caster, printed.cost);
    is_offered_cast_exactly(&state, &registry, spell, &[None, Some(&[])]);
    if for_nothing {
        state.players[usize::from(by)].mana_pool.empty();
    }
    let mut expected = everything(&state, &registry);
    is_asked_what_to_exile(&mut state, &registry, &expected, a_cast(spell, if for_nothing { Some(&[]) } else { None }), &dead, (exiles, exiles));
    is_cast_exiling(&mut state, &registry, &mut expected, spell, by, &dead[..exiles]);
    has_the_mana_cost(&state, &registry, spell, Some(printed.cost));
    expected.of(spell).zone = Zone::Stack;
    expected.stack = 1;
    expected.players[usize::from(by)].mana = 0;
    the_top_resolves(&mut state, &registry, &mut expected);
    is_there_as_printed(&state, &registry, spell, printed, caster);
    *expected.of(spell) = printed.on_the_battlefield(*expected.of(spell), 0);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, dead));
}

through_the_stack! {
    rooftop_storm_lets_skaab_goliath_be_cast_for_two_creature_cards_alone: rooftop_storm_and_an_additional_cost((Box::new(SkaabGoliath), "Skaab Goliath", 2, 3, true, 0));
    rooftop_storm_of_the_second_player_lets_skaab_goliath_be_cast_for_two_creature_cards_alone: rooftop_storm_and_an_additional_cost((Box::new(SkaabGoliath), "Skaab Goliath", 2, 2, true, 1));
    rooftop_storm_lets_skaab_goliath_be_cast_for_its_mana_cost_and_two_creature_cards: rooftop_storm_and_an_additional_cost((Box::new(SkaabGoliath), "Skaab Goliath", 2, 2, false, 0));
    rooftop_storm_does_not_let_skaab_goliath_be_cast_for_one_creature_card: rooftop_storm_and_an_additional_cost((Box::new(SkaabGoliath), "Skaab Goliath", 2, 1, true, 0));
    rooftop_storm_lets_stitched_drake_be_cast_for_one_creature_card_alone: rooftop_storm_and_an_additional_cost((Box::new(StitchedDrake), "Stitched Drake", 1, 1, true, 0));
    rooftop_storm_does_not_let_stitched_drake_be_cast_for_nothing_at_all: rooftop_storm_and_an_additional_cost((Box::new(StitchedDrake), "Stitched Drake", 1, 0, true, 0));
    rooftop_storm_lets_makeshift_mauler_be_cast_for_one_of_four_creature_cards: rooftop_storm_and_an_additional_cost((Box::new(MakeshiftMauler), "Makeshift Mauler", 1, 4, true, 0));
}

// ---- Skaab Ruinator.

/// What the player who casts Skaab Ruinator from their graveyard controls.
#[derive(Clone, Copy, PartialEq)]
enum Alongside {
    NothingOfNote,
    /// "Creature spells you cast cost {2} less to cast." and "Creatures you
    /// control get -1/-1."
    AHeartlessSummoning,
    /// "You may pay {0} rather than pay the mana cost for Zombie creature
    /// spells you cast.", and they do.
    ARooftopStorm,
    /// The same, and they pay its mana cost.
    ARooftopStormNotUsed,
}

/// A graveyard of the player `by` names with their Skaab Ruinator in it
/// between `others` creature cards, two of them below it, and with a card
/// that is no creature card on top; and a creature card in the other
/// player's graveyard. The Ruinator, and the creature cards beside it.
fn a_ruinator_among(state: &mut GameState, registry: &mut CardRegistry, card: CardId, others: usize, by: u8) -> (ObjectId, Vec<ObjectId>) {
    let mut dead = Vec::with_capacity(4);
    for _ in 0..others.min(2) {
        dead.push(in_the_graveyard(state, registry, A_CREATURE, by));
    }
    let ruinator = a_buried_card(state, registry, card, by);
    for _ in 2..others {
        dead.push(in_the_graveyard(state, registry, A_CREATURE, by));
    }
    in_the_graveyard(state, registry, A_SORCERY_CARD, by);
    in_the_graveyard(state, registry, A_CREATURE, 1 - by);
    (ruinator, dead)
}

/// Skaab Ruinator, {1}{U}{U}, "As an additional cost to cast this spell,
/// exile three creature cards from your graveyard.", "You may cast this
/// card from your graveyard.", cast from there by the player `by` names in
/// their own main phase, with `others` creature cards beside it there,
/// three or four, one that is no creature card, and one of the other
/// player's in theirs ([`a_ruinator_among`]).
///
/// It is cast as from a hand: for its mana cost, {U}{U} with a Heartless
/// Summoning and {0} with a Rooftop Storm if its caster likes, and for no
/// other cost (CR 601.2f), and once the cast is begun the engine asks for
/// exactly three creature cards of theirs, itself not among them: "Skaab
/// Ruinator is on the stack when you pay its costs. It can't be exiled to
/// pay for itself." and "You must exile three creature cards from your
/// graveyard no matter what zone you're casting Skaab Ruinator from."
/// (rulings of 2011-09-22). Named the newest three, those are in exile, it
/// is on the stack and no longer in the graveyard, and the mana is spent.
/// Resolved, it is on the battlefield as the Oracle prints it, a flying
/// 5/6, or a 4/5 beside the Summoning, and the cards not named are where
/// they were in their order.
fn skaab_ruinator_rises((others, beside, by): (usize, Alongside, u8)) {
    let (mut registry, mut state, card) = board(Box::new(SkaabRuinator));
    let (caster, printed) = (PlayerId(by), oracle::printed("Skaab Ruinator"));
    match beside {
        Alongside::NothingOfNote => {}
        Alongside::AHeartlessSummoning => {
            let summonings = registry.register(Box::new(HeartlessSummoning));
            on_the_battlefield(&mut state, &registry, summonings, by);
        }
        Alongside::ARooftopStorm | Alongside::ARooftopStormNotUsed => {
            let storms = registry.register(Box::new(RooftopStorm));
            on_the_battlefield(&mut state, &registry, storms, by);
        }
    }
    in_the_main_phase_of(&mut state, by);
    let (ruinator, dead) = a_ruinator_among(&mut state, &mut registry, card, others, by);
    let pays: &[ManaSymbol] = match beside {
        Alongside::NothingOfNote | Alongside::ARooftopStormNotUsed => printed.cost,
        Alongside::AHeartlessSummoning => &[BLUE, BLUE],
        Alongside::ARooftopStorm => &[],
    };
    mana_for_symbols(&mut state, caster, pays);
    let instead: Option<&[ManaSymbol]> = if beside == Alongside::ARooftopStorm { Some(&[]) } else { None };
    if beside == Alongside::ARooftopStormNotUsed {
        is_offered_cast_exactly(&state, &registry, ruinator, &[None, Some(&[])]);
    } else {
        is_offered_cast_exactly(&state, &registry, ruinator, &[instead]);
    }
    let mut expected = everything(&state, &registry);

    is_asked_what_to_exile(&mut state, &registry, &expected, a_cast(ruinator, instead), &dead, (3, 3));
    is_cast_exiling(&mut state, &registry, &mut expected, ruinator, by, &dead[others - 3..]);
    has_the_mana_cost(&state, &registry, ruinator, Some(printed.cost));
    expected.leaves_the_graveyard(ruinator, by);
    expected.of(ruinator).zone = Zone::Stack;
    expected.stack = 1;
    expected.players[usize::from(by)].mana = 0;
    the_top_resolves(&mut state, &registry, &mut expected);
    let seen = printed.on_the_battlefield(*expected.of(ruinator), 0);
    if beside == Alongside::AHeartlessSummoning {
        *expected.of(ruinator) = Seen { power_now: Some(4), toughness_now: Some(5), ..seen };
        has_the_type_line_printed(&state, &registry, ruinator, printed);
    } else {
        *expected.of(ruinator) = seen;
        is_there_as_printed(&state, &registry, ruinator, printed, caster);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, dead));
}

through_the_stack! {
    skaab_ruinator_is_cast_from_the_graveyard_for_the_three_other_creature_cards_there: skaab_ruinator_rises((3, Alongside::NothingOfNote, 0));
    skaab_ruinator_of_the_second_player_is_cast_from_the_graveyard_for_the_three_other_creature_cards_there: skaab_ruinator_rises((3, Alongside::NothingOfNote, 1));
    skaab_ruinator_is_cast_from_the_graveyard_for_three_of_the_four_other_creature_cards_there: skaab_ruinator_rises((4, Alongside::NothingOfNote, 0));
    skaab_ruinator_is_cast_from_the_graveyard_for_two_mana_less_beside_heartless_summoning: skaab_ruinator_rises((3, Alongside::AHeartlessSummoning, 0));
    skaab_ruinator_is_cast_from_the_graveyard_for_three_creature_cards_alone_beside_rooftop_storm: skaab_ruinator_rises((3, Alongside::ARooftopStorm, 0));
    skaab_ruinator_of_the_second_player_is_cast_from_the_graveyard_for_three_creature_cards_alone_beside_rooftop_storm: skaab_ruinator_rises((4, Alongside::ARooftopStorm, 1));
    skaab_ruinator_is_cast_from_the_graveyard_for_its_mana_cost_beside_rooftop_storm: skaab_ruinator_rises((3, Alongside::ARooftopStormNotUsed, 0));
}

/// Why Skaab Ruinator is not cast.
#[derive(Clone, Copy, PartialEq)]
enum Unraised {
    /// {U}{U} in its owner's pool.
    ForOneManaLess,
    /// Three mana of no colour.
    ForManaOfNoColour,
    InTheUpkeep,
    InTheTurnOfTheOther,
    /// In its owner's main phase, an instant spell of theirs on the stack.
    WithASpellOnTheStack,
    /// Two other creature cards in its owner's graveyard, itself the third,
    /// a card there that is no creature card and a creature card in the
    /// other player's.
    WithTwoOthers,
    /// In the graveyard of the other player, whose card it is, and four
    /// creature cards in the graveyard of the player who would cast it.
    OutOfTheOtherPlayersGraveyard,
    /// In exile.
    OutOfExile,
}

/// Skaab Ruinator with four other creature cards beside it in the graveyard
/// of the player `by` names, in their own main phase with the mana of its
/// cost in their pool: the engine offers it to them once. For the reason
/// `why` gives alone it does not, and played all the same for its mana cost
/// or for {0} nothing is done and the game is as it was: "You may cast this
/// card from your graveyard" gives it no other price than its cost (CR
/// 601.2h) and no other time than a creature spell's (302.1), and says
/// "your graveyard", of its owner and of nowhere else (601.3).
fn skaab_ruinator_does_not_rise((why, by): (Unraised, u8)) {
    let (mut registry, mut state, card) = board(Box::new(SkaabRuinator));
    let (caster, cost) = (PlayerId(by), oracle::cost("Skaab Ruinator"));
    let instant = a_card_of(&mut state, &mut registry, AN_INSTANT_CARD, by, Zone::Hand);
    in_the_main_phase_of(&mut state, by);
    let others = if why == Unraised::WithTwoOthers { 2 } else { 4 };
    let (ruinator, dead) = a_ruinator_among(&mut state, &mut registry, card, others, by);
    let mut fifth = None;
    if why == Unraised::WithTwoOthers {
        // With a third there it is offered: the third goes again.
        fifth = Some(in_the_graveyard(&mut state, &mut registry, A_CREATURE, by));
    }
    mana_for_symbols(&mut state, caster, cost);
    is_offered_cast_exactly(&state, &registry, ruinator, &[None]);

    match why {
        Unraised::ForOneManaLess => {
            state.players[usize::from(by)].mana_pool.empty();
            mana_for_one_less(&mut state, caster, cost);
        }
        Unraised::ForManaOfNoColour => has_only_mana_of_no_colour(&mut state, caster, cost),
        Unraised::InTheUpkeep => state.step = Step::Upkeep,
        Unraised::InTheTurnOfTheOther => {
            in_the_main_phase_of(&mut state, 1 - by);
            comes_to_have_priority(&mut state, &registry, caster);
        }
        Unraised::WithASpellOnTheStack => {
            state.players[usize::from(by)].mana_pool.add(ManaType::Colorless, 1);
            let cast = a_cast(instant, None);
            play(&mut state, &registry, &cast);
            std::mem::forget(cast);
            assert!(state.stack.len() == 1 && state.players[usize::from(by)].mana_pool.total() == 3);
            // What is left is the cost of the Ruinator, whichever mana the
            // instant took.
            state.players[usize::from(by)].mana_pool.empty();
            mana_for_symbols(&mut state, caster, cost);
        }
        Unraised::WithTwoOthers => {
            let id = fifth.expect("just made");
            state.get_object_mut(id).expect("just made").zone = Zone::Exile;
            state.players[usize::from(by)].graveyard_order.retain(|&there| there != id);
        }
        Unraised::OutOfTheOtherPlayersGraveyard => {
            let o = state.get_object_mut(ruinator).expect("just made");
            (o.owner, o.controller, o.base_controller) = (PlayerId(1 - by), PlayerId(1 - by), PlayerId(1 - by));
            state.players[usize::from(by)].graveyard_order.retain(|&there| there != ruinator);
            state.players[usize::from(1 - by)].graveyard_order.push(ruinator);
        }
        Unraised::OutOfExile => {
            state.get_object_mut(ruinator).expect("just made").zone = Zone::Exile;
            state.players[usize::from(by)].graveyard_order.retain(|&there| there != ruinator);
        }
    }
    is_not_cast_at_all(&mut state, &registry, ruinator);
    std::mem::forget((registry, state, dead));
}

through_the_stack! {
    skaab_ruinator_is_not_cast_from_the_graveyard_a_mana_short: skaab_ruinator_does_not_rise((Unraised::ForOneManaLess, 0));
    skaab_ruinator_is_not_cast_from_the_graveyard_with_mana_of_no_colour: skaab_ruinator_does_not_rise((Unraised::ForManaOfNoColour, 0));
    skaab_ruinator_is_not_cast_from_the_graveyard_in_an_upkeep: skaab_ruinator_does_not_rise((Unraised::InTheUpkeep, 0));
    skaab_ruinator_is_not_cast_from_the_graveyard_in_the_turn_of_the_other_player: skaab_ruinator_does_not_rise((Unraised::InTheTurnOfTheOther, 0));
    skaab_ruinator_of_the_second_player_is_not_cast_from_the_graveyard_in_the_turn_of_the_first: skaab_ruinator_does_not_rise((Unraised::InTheTurnOfTheOther, 1));
    skaab_ruinator_is_not_cast_from_the_graveyard_with_a_spell_on_the_stack: skaab_ruinator_does_not_rise((Unraised::WithASpellOnTheStack, 0));
    skaab_ruinator_is_not_cast_from_the_graveyard_with_two_other_creature_cards_there: skaab_ruinator_does_not_rise((Unraised::WithTwoOthers, 0));
    skaab_ruinator_of_the_second_player_is_not_cast_from_the_graveyard_with_two_other_creature_cards_there: skaab_ruinator_does_not_rise((Unraised::WithTwoOthers, 1));
    skaab_ruinator_is_not_cast_from_the_other_players_graveyard: skaab_ruinator_does_not_rise((Unraised::OutOfTheOtherPlayersGraveyard, 0));
    skaab_ruinator_of_the_first_player_is_not_cast_from_their_graveyard_by_the_second: skaab_ruinator_does_not_rise((Unraised::OutOfTheOtherPlayersGraveyard, 1));
    skaab_ruinator_is_not_cast_from_exile: skaab_ruinator_does_not_rise((Unraised::OutOfExile, 0));
}

/// What its caster names for Skaab Ruinator's additional cost that does not
/// pay it.
#[derive(Clone, Copy, PartialEq)]
enum Misnamed {
    /// Itself and two other creature cards.
    Itself,
    /// A creature card of the other player's graveyard and two of theirs.
    ACardOfTheOtherPlayers,
    /// The card there that is no creature card and two that are.
    ACardThatIsNoCreatureCard,
    /// Two creature cards.
    OneTooFew,
    /// Four creature cards.
    OneTooMany,
    /// Two creature cards, one of them twice.
    OneOfThemTwice,
}

/// Skaab Ruinator is cast from the graveyard of the player `by` names, four
/// other creature cards beside it, and asked for three to exile they name
/// what `what` says: "exile three creature cards from your graveyard" is
/// not paid with it, the cast is illegal, and the game goes back to where
/// it was before it (CR 601.2, 734.1), the Ruinator in its place in the
/// graveyard and the mana in the pool. The engine offers it again.
fn skaab_ruinator_is_not_paid_for_with((what, by): (Misnamed, u8)) {
    let (mut registry, mut state, card) = board(Box::new(SkaabRuinator));
    in_the_main_phase_of(&mut state, by);
    let (ruinator, dead) = a_ruinator_among(&mut state, &mut registry, card, 4, by);
    mana_for_symbols(&mut state, PlayerId(by), oracle::cost("Skaab Ruinator"));
    let before = everything(&state, &registry);
    let no_creature = before.players[usize::from(by)].graveyard[5].expect("the newest card there");
    let theirs = before.players[usize::from(1 - by)].graveyard[0].expect("the one card there");
    is_asked_what_to_exile(&mut state, &registry, &before, a_cast(ruinator, None), &dead, (3, 3));
    let named: &[ObjectId] = match what {
        Misnamed::Itself => &[dead[0], dead[1], ruinator],
        Misnamed::ACardOfTheOtherPlayers => &[dead[0], dead[1], theirs],
        Misnamed::ACardThatIsNoCreatureCard => &[dead[0], no_creature, dead[1]],
        Misnamed::OneTooFew => &dead[..2],
        Misnamed::OneTooMany => &dead[..4],
        Misnamed::OneOfThemTwice => &[dead[0], dead[1], dead[1]],
    };
    is_undone_by_the_answer(&mut state, &registry, &before, named);
    is_offered_cast_exactly(&state, &registry, ruinator, &[None]);
    std::mem::forget((registry, state, dead));
}

through_the_stack! {
    skaab_ruinator_is_not_paid_for_with_itself: skaab_ruinator_is_not_paid_for_with((Misnamed::Itself, 0));
    skaab_ruinator_of_the_second_player_is_not_paid_for_with_itself: skaab_ruinator_is_not_paid_for_with((Misnamed::Itself, 1));
    skaab_ruinator_is_not_paid_for_with_a_card_of_the_other_players_graveyard: skaab_ruinator_is_not_paid_for_with((Misnamed::ACardOfTheOtherPlayers, 0));
    skaab_ruinator_is_not_paid_for_with_a_card_that_is_no_creature_card: skaab_ruinator_is_not_paid_for_with((Misnamed::ACardThatIsNoCreatureCard, 0));
    skaab_ruinator_is_not_paid_for_with_two_creature_cards: skaab_ruinator_is_not_paid_for_with((Misnamed::OneTooFew, 0));
    skaab_ruinator_is_not_paid_for_with_four_creature_cards: skaab_ruinator_is_not_paid_for_with((Misnamed::OneTooMany, 0));
    skaab_ruinator_is_not_paid_for_with_one_creature_card_named_twice: skaab_ruinator_is_not_paid_for_with((Misnamed::OneOfThemTwice, 0));
}

/// How Skaab Ruinator comes to its owner's graveyard.
#[derive(Clone, Copy, PartialEq)]
enum Fell {
    /// Cast from its owner's hand and countered by the other player:
    /// "Counter target spell." (Counterspell).
    Countered,
    /// Cast from its owner's graveyard and countered. It was cast with no
    /// flashback, and is not exiled for it.
    CounteredCastFromTheGraveyard,
    /// From the battlefield, destroyed by the other player: "Destroy target
    /// nonblack creature." (Doom Blade).
    Destroyed,
}

/// Skaab Ruinator falls as `how` says in a main phase of the player `by`
/// names, who owns it, and is put into their graveyard (CR 701.6a, 701.8a);
/// and from there they may cast it again, however it came there and as
/// often as they can pay for it, with three creature cards more in their
/// graveyard, which pay its additional cost again.
fn skaab_ruinator_rises_again((how, by): (Fell, u8)) {
    let (mut registry, mut state, card) = board(Box::new(SkaabRuinator));
    let (caster, other, printed) = (PlayerId(by), 1 - by, oracle::printed("Skaab Ruinator"));
    in_the_main_phase_of(&mut state, by);
    let ruinator = match how {
        Fell::Countered => state.create_card(card, caster, Zone::Hand, &registry),
        Fell::CounteredCastFromTheGraveyard => a_buried_card(&mut state, &registry, card, by),
        Fell::Destroyed => on_the_battlefield(&mut state, &registry, card, by),
    };
    let there = match how {
        Fell::Countered => 6,
        Fell::CounteredCastFromTheGraveyard => 5,
        Fell::Destroyed => 3,
    };
    let mut dead = Vec::with_capacity(6);
    for _ in 0..there {
        dead.push(in_the_graveyard(&mut state, &mut registry, A_CREATURE, by));
    }
    let answer = if how == Fell::Destroyed { registry.register(Box::new(DoomBlade)) } else { registry.register(Box::new(Counterspell)) };
    let answer = state.create_card(answer, PlayerId(other), Zone::Hand, &registry);
    let mut expected = everything(&state, &registry);
    if how == Fell::Destroyed {
        comes_to_have_priority(&mut state, &registry, PlayerId(other));
        mana_for_symbols(&mut state, PlayerId(other), oracle::cost("Doom Blade"));
    } else {
        has_the_mana(&mut state, &mut expected, by, printed.cost);
        is_asked_what_to_exile(&mut state, &registry, &expected, a_cast(ruinator, None), &dead, (3, 3));
        is_cast_exiling(&mut state, &registry, &mut expected, ruinator, by, &dead[..3]);
        if how == Fell::CounteredCastFromTheGraveyard {
            expected.leaves_the_graveyard(ruinator, by);
        }
        expected.players[usize::from(by)].mana = 0;
        comes_to_have_priority(&mut state, &registry, PlayerId(other));
        mana_for_symbols(&mut state, PlayerId(other), oracle::cost("Counterspell"));
    }
    casts(&mut state, &registry, answer, vec![Target::Object(ruinator)]);
    all_pass(&mut state, &registry);
    expected.is_buried(ruinator, by);
    expected.has_resolved(answer, Cast { by: other, flashback: false }, caster);
    expected.a_creature_died = how == Fell::Destroyed;
    nothing_has_triggered(&state, &registry, &expected);

    if how == Fell::CounteredCastFromTheGraveyard {
        // Two creature cards are left beside it, and a third falls there.
        has_the_mana(&mut state, &mut expected, by, printed.cost);
        is_not_cast_at_all(&mut state, &registry, ruinator);
        state.players[usize::from(by)].mana_pool.empty();
        dead.push(a_creature_dies(&mut state, &mut registry, by));
        expected = everything(&state, &registry);
    }
    let left = &dead[dead.len() - 3..];
    has_the_mana(&mut state, &mut expected, by, printed.cost);
    is_offered_cast_exactly(&state, &registry, ruinator, &[None]);
    is_asked_what_to_exile(&mut state, &registry, &expected, a_cast(ruinator, None), left, (3, 3));
    is_cast_exiling(&mut state, &registry, &mut expected, ruinator, by, left);
    expected.leaves_the_graveyard(ruinator, by);
    expected.of(ruinator).zone = Zone::Stack;
    expected.stack = 1;
    expected.players[usize::from(by)].mana = 0;
    the_top_resolves(&mut state, &registry, &mut expected);
    is_there_as_printed(&state, &registry, ruinator, printed, caster);
    *expected.of(ruinator) = printed.on_the_battlefield(*expected.of(ruinator), 0);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, dead));
}

through_the_stack! {
    skaab_ruinator_countered_is_cast_from_the_graveyard: skaab_ruinator_rises_again((Fell::Countered, 0));
    skaab_ruinator_of_the_second_player_countered_is_cast_from_the_graveyard: skaab_ruinator_rises_again((Fell::Countered, 1));
    skaab_ruinator_cast_from_the_graveyard_and_countered_is_cast_from_there_again: skaab_ruinator_rises_again((Fell::CounteredCastFromTheGraveyard, 0));
    skaab_ruinator_destroyed_is_cast_from_the_graveyard: skaab_ruinator_rises_again((Fell::Destroyed, 0));
}
