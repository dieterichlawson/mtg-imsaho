//! Permanents that say what may be cast or activated and for what, by
//! hand: Heartless Summoning takes {2} from a cost, Rooftop Storm puts
//! {0} in the place of one, Skaab Ruinator is cast from a graveyard,
//! Stony Silence stops the abilities of artifacts, Nevermore the spells
//! of a name, Witchbane Orb those aimed at a player, and Back from the
//! Brink pays a card's cost and casts nothing. What such a
//! text does is what the engine then offers, so every row here asks for
//! the whole of what is offered, and plays all the same what is not: the
//! engine plays none of it, and the game is as it was. What is offered is
//! then played and resolves. `scripts/kani/claims.tsv` has each row
//! against the lines it is of.

use super::abilities::{comes_to_have_priority, is_activated, is_aimed_only_at, the_ability, the_top_resolves};
use super::combat::a_creature_of;
use super::enters::{
    a_basic_land, a_creature_dies, in_the_graveyard, in_the_main_phase_of, its_trigger_is_aimed, its_trigger_is_on_the_stack, Basic, A_CREATURE,
    A_STOUT_CREATURE,
};
use super::steps::{its_trigger_waits, nothing_has_triggered, on_the_battlefield};
use super::*;
use crate::actions::ResolvedChoice;
use crate::cards::isd::{
    avacynian_priest::AvacynianPriest, avacyns_pilgrim::AvacynsPilgrim, back_from_the_brink::BackFromTheBrink, blazing_torch::BlazingTorch,
    bump_in_the_night::BumpInTheNight, butchers_cleaver::ButchersCleaver, cellar_door::CellarDoor, claustrophobia::Claustrophobia,
    cobbled_wings::CobbledWings, curse_of_deaths_hold::CurseOfDeathsHold, curse_of_the_pierced_heart::CurseOfThePiercedHeart,
    diregraf_ghoul::DiregrafGhoul, dream_twist::DreamTwist, evil_twin::EvilTwin, garruk_relentless::GarrukRelentless,
    ghoulcallers_bell::GhoulcallersBell, heartless_summoning::HeartlessSummoning, makeshift_mauler::MakeshiftMauler, manor_gargoyle::ManorGargoyle,
    mikaeus_the_lunarch::MikaeusTheLunarch, naturalize::Naturalize, nephalia_drownyard::NephaliaDrownyard, nevermore::Nevermore,
    rooftop_storm::RooftopStorm, selhoff_occultist::SelhoffOccultist, skaab_goliath::SkaabGoliath, skaab_ruinator::SkaabRuinator,
    stensia_bloodhall::StensiaBloodhall, stitched_drake::StitchedDrake, stony_silence::StonySilence, think_twice::ThinkTwice,
    travelers_amulet::TravelersAmulet, unbreathing_horde::UnbreathingHorde, village_bell_ringer::VillageBellRinger,
    villagers_of_estwald::VillagersOfEstwald, walking_corpse::WalkingCorpse, witchbane_orb::WitchbaneOrb,
};
use crate::cards::{doom_blade::DoomBlade, glorious_anthem::GloriousAnthem, lightning_bolt::LightningBolt, sol_ring::SolRing, CardData, TargetRequirement};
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
    let mikaeus = registry.the_card(Box::new(MikaeusTheLunarch));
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
    let card = registry.the_card(Box::new(Naturalize));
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
    let card = registry.the_card(card);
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
            let summonings = registry.the_card(Box::new(HeartlessSummoning));
            on_the_battlefield(&mut state, &registry, summonings, by);
        }
        Alongside::ARooftopStorm | Alongside::ARooftopStormNotUsed => {
            let storms = registry.the_card(Box::new(RooftopStorm));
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
    let answer = if how == Fell::Destroyed { registry.the_card(Box::new(DoomBlade)) } else { registry.the_card(Box::new(Counterspell)) };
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

// ---- Stony Silence.

/// Every activation of an ability of `source` the engine offers the player
/// it is asking: a mana ability, a loyalty ability or another, once for
/// each target.
fn the_activations_offered(state: &GameState, registry: &CardRegistry, source: ObjectId) -> Vec<Action> {
    let legal = crate::engine::legal_actions(state, registry);
    let mut offered = Vec::with_capacity(8);
    for action in &legal.actions {
        if let Action::ActivateAbility { object_id, .. } | Action::ActivateManaAbility { object_id, .. } | Action::ActivateLoyaltyAbility { object_id, .. } = action {
            if *object_id == source {
                offered.push(action.clone());
            }
        }
    }
    std::mem::forget(legal);
    offered
}

/// None of `offered`, activations the engine offered earlier, is offered
/// the player it is asking now, nor is any other of an ability of `source`;
/// and answered with each of them all the same it plays none: "A player
/// can't begin to activate an ability that's prohibited from being
/// activated." (CR 602.5). The whole game is as it was after each.
fn is_activated_no_more(state: &mut GameState, registry: &CardRegistry, source: ObjectId, offered: &[Action]) {
    let now = the_activations_offered(state, registry, source);
    assert!(now.is_empty() && !offered.is_empty());
    std::mem::forget(now);
    let (before, depth) = (everything(state, registry), state.stack.len());
    for action in offered {
        play(state, registry, action);
        assert!(state.stack.len() == depth && state.awaiting_action.is_none());
        assert!(the_same(&everything(state, registry), &before));
    }
}

/// An artifact with an activated ability.
#[derive(Clone, Copy, PartialEq)]
enum OfAnArtifact {
    /// Cobbled Wings, "Equip {1}", attached to nothing.
    Equip,
    /// Butcher's Cleaver, "Equipped creature gets +3/+0." and "Equip {3}",
    /// attached to a creature.
    EquipOfAnEquipmentOnACreature,
    /// Ghoulcaller's Bell, "{T}: Each player mills a card."
    WithTheTapSymbol,
    /// Cellar Door, "{3}, {T}: Target player puts the bottom card of their
    /// library into their graveyard. ..."
    WithATarget,
    /// Traveler's Amulet, "{1}, Sacrifice this artifact: Search your library
    /// for a basic land card, ..."
    WithASacrifice,
    /// Manor Gargoyle, an artifact creature, "{1}: Until end of turn, this
    /// creature loses defender and gains flying."
    OfAnArtifactCreature,
    /// Sol Ring, "{T}: Add {C}{C}.", a mana ability (CR 605.1a).
    OfMana,
}

impl OfAnArtifact {
    fn card(self) -> (&'static str, Box<dyn CardBehavior>) {
        match self {
            OfAnArtifact::Equip => ("Cobbled Wings", Box::new(CobbledWings)),
            OfAnArtifact::EquipOfAnEquipmentOnACreature => ("Butcher's Cleaver", Box::new(ButchersCleaver)),
            OfAnArtifact::WithTheTapSymbol => ("Ghoulcaller's Bell", Box::new(GhoulcallersBell)),
            OfAnArtifact::WithATarget => ("Cellar Door", Box::new(CellarDoor)),
            OfAnArtifact::WithASacrifice => ("Traveler's Amulet", Box::new(TravelersAmulet)),
            OfAnArtifact::OfAnArtifactCreature => ("Manor Gargoyle", Box::new(ManorGargoyle)),
            OfAnArtifact::OfMana => ("Sol Ring", Box::new(SolRing)),
        }
    }

    /// The mana in the cost of that ability: an Equipment's is not in
    /// `oracle::ability_cost`, which has what is printed before a colon.
    fn cost(self) -> &'static [ManaSymbol] {
        match self {
            OfAnArtifact::Equip => &[ManaSymbol::Generic(1)],
            OfAnArtifact::EquipOfAnEquipmentOnACreature => &[ManaSymbol::Generic(3)],
            _ => oracle::ability_cost(self.card().0, 0),
        }
    }
}

/// An artifact of the kind `what` on the battlefield under the player
/// `whose` names since before this turn, and two creatures of theirs that
/// print nothing, a 2/2 and a 2/6, the first with the Cleaver attached to
/// it where that is the artifact.
fn an_artifact(state: &mut GameState, registry: &mut CardRegistry, what: OfAnArtifact, whose: u8) -> ObjectId {
    let card = registry.the_card(what.card().1);
    let artifact = on_the_battlefield(state, registry, card, whose);
    let bearer = a_creature_of(state, registry, A_CREATURE, whose);
    a_creature_of(state, registry, A_STOUT_CREATURE, whose);
    if what == OfAnArtifact::EquipOfAnEquipmentOnACreature {
        assert!(state.attach(artifact, bearer));
    }
    artifact
}

/// Stony Silence, "Activated abilities of artifacts can't be activated.",
/// under the player `of` names, and an artifact with an activated ability
/// ([`OfAnArtifact`]) under the player `whose` names, in whose main phase
/// the row is.
///
/// With the mana of its cost there the engine offers its controller the
/// ability, at each of its targets if it has any. Then Stony Silence is
/// there: the player whose turn it is casts it for {1}{W} and it resolves,
/// or, being the other player's, it was put there before. With that mana
/// in the pool again none of it is offered, and activated all the same
/// nothing is done and nothing is paid ([`is_activated_no_more`]): "No
/// abilities of artifacts can be activated, including mana abilities." and
/// "Some keyword abilities, such as equip, are activated abilities"
/// (rulings of 2017-03-14; CR 602.1). It is so of either player's
/// artifacts; and nothing else is done to an artifact: the Cleaver is
/// attached to the creature it was attached to, which is a 5/2 still, for
/// what the Equipment says of it is a static ability (113.3d).
fn stony_silence_stops((what, of, whose): (OfAnArtifact, u8, u8)) {
    let (mut registry, mut state, silence) = board(Box::new(StonySilence));
    let you = PlayerId(whose);
    let artifact = an_artifact(&mut state, &mut registry, what, whose);
    in_the_main_phase_of(&mut state, whose);
    mana_for_symbols(&mut state, you, what.cost());
    let offered = the_activations_offered(&state, &registry, artifact);
    let ways = if matches!(what, OfAnArtifact::Equip | OfAnArtifact::EquipOfAnEquipmentOnACreature | OfAnArtifact::WithATarget) { 2 } else { 1 };
    assert!(offered.len() == ways);
    state.players[usize::from(whose)].mana_pool.empty();

    let mut expected;
    if of == whose {
        let spell = holds(&mut state, &registry, silence, you);
        expected = everything(&state, &registry);
        casts(&mut state, &registry, spell, Vec::new());
        expected.of(spell).zone = Zone::Stack;
        expected.stack = 1;
        expected.players[usize::from(whose)].mana = 0;
        the_top_resolves(&mut state, &registry, &mut expected);
        *expected.of(spell) = oracle::printed("Stony Silence").on_the_battlefield(*expected.of(spell), 0);
    } else {
        on_the_battlefield(&mut state, &registry, silence, of);
        expected = everything(&state, &registry);
    }
    nothing_has_triggered(&state, &registry, &expected);
    if what == OfAnArtifact::EquipOfAnEquipmentOnACreature {
        let bearer = expected.objects.iter().flatten().find(|seen| seen.power_now == Some(5)).expect("the creature that carries it");
        assert!(bearer.toughness_now == Some(2) && bearer.power == Some(2) && expected.of(artifact).attached_to.is_some());
    }
    has_the_mana(&mut state, &mut expected, whose, what.cost());
    is_activated_no_more(&mut state, &registry, artifact, &offered);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, offered));
}

through_the_stack! {
    stony_silence_stops_its_controllers_equipment_from_being_attached: stony_silence_stops((OfAnArtifact::Equip, 0, 0));
    stony_silence_stops_the_other_players_equipment_from_being_attached: stony_silence_stops((OfAnArtifact::Equip, 0, 1));
    stony_silence_leaves_an_equipment_where_it_is_and_stops_it_from_being_moved: stony_silence_stops((OfAnArtifact::EquipOfAnEquipmentOnACreature, 0, 0));
    stony_silence_leaves_the_other_players_equipment_where_it_is_and_stops_it_from_being_moved: stony_silence_stops((OfAnArtifact::EquipOfAnEquipmentOnACreature, 0, 1));
    stony_silence_stops_its_controllers_ghoulcallers_bell: stony_silence_stops((OfAnArtifact::WithTheTapSymbol, 0, 0));
    stony_silence_of_the_second_player_stops_their_ghoulcallers_bell: stony_silence_stops((OfAnArtifact::WithTheTapSymbol, 1, 1));
    stony_silence_of_the_second_player_stops_the_firsts_ghoulcallers_bell: stony_silence_stops((OfAnArtifact::WithTheTapSymbol, 1, 0));
    stony_silence_stops_the_other_players_cellar_door_at_every_target: stony_silence_stops((OfAnArtifact::WithATarget, 0, 1));
    stony_silence_stops_its_controllers_travelers_amulet_and_it_is_not_sacrificed: stony_silence_stops((OfAnArtifact::WithASacrifice, 0, 0));
    stony_silence_stops_its_controllers_artifact_creature: stony_silence_stops((OfAnArtifact::OfAnArtifactCreature, 0, 0));
    stony_silence_stops_the_other_players_artifact_creature: stony_silence_stops((OfAnArtifact::OfAnArtifactCreature, 0, 1));
    stony_silence_stops_its_controllers_sol_ring: stony_silence_stops((OfAnArtifact::OfMana, 0, 0));
    stony_silence_stops_the_other_players_sol_ring: stony_silence_stops((OfAnArtifact::OfMana, 0, 1));
    stony_silence_of_the_second_player_stops_the_firsts_sol_ring: stony_silence_stops((OfAnArtifact::OfMana, 1, 0));
}

/// "No abilities of artifacts can be activated, including mana abilities."
/// (ruling of 2017-03-14): nor as a spell is paid for (CR 601.2g). The
/// player `whose` names has an untapped Sol Ring, "{T}: Add {C}{C}.", no
/// mana, and a creature card for {2} in their hand. The engine offers the
/// cast, the Ring named as what is tapped for it. With a Stony Silence of
/// the player `of` names there it offers it no more, and played all the
/// same nothing is done: the Ring is untapped and the card in their hand.
fn stony_silence_and_a_spell_a_sol_ring_would_pay_for((of, whose): (u8, u8)) {
    let (mut registry, mut state, silence) = board(Box::new(StonySilence));
    let rings = registry.the_card(Box::new(SolRing));
    let ring = on_the_battlefield(&mut state, &registry, rings, whose);
    let spell = a_card_of(&mut state, &mut registry, A_CREATURE, whose, Zone::Hand);
    in_the_main_phase_of(&mut state, whose);
    let legal = crate::engine::legal_actions(&state, &registry);
    let mut cast = None;
    for action in &legal.actions {
        if let Action::CastSpell { object_id, tap_plan, .. } = action {
            assert!(*object_id == spell && tap_plan.len() == 1 && tap_plan[0].0 == ring && cast.is_none());
            cast = Some(action.clone());
        }
    }
    std::mem::forget(legal);

    on_the_battlefield(&mut state, &registry, silence, of);
    is_offered_cast_exactly(&state, &registry, spell, &[]);
    cast_is_refused_as(&mut state, &registry, cast.expect("the engine offers the cast"));
    std::mem::forget((registry, state));
}

through_the_stack! {
    stony_silence_stops_its_controllers_sol_ring_from_paying_for_a_spell: stony_silence_and_a_spell_a_sol_ring_would_pay_for((0, 0));
    stony_silence_stops_the_other_players_sol_ring_from_paying_for_a_spell: stony_silence_and_a_spell_a_sol_ring_would_pay_for((0, 1));
}

/// An activated ability of something that is no artifact.
#[derive(Clone, Copy, PartialEq)]
enum OfNoArtifact {
    /// Avacynian Priest, "{1}, {T}: Tap target non-Human creature."
    ACreature,
    /// Stensia Bloodhall, "{3}{B}{R}, {T}: This land deals 2 damage to
    /// target player or planeswalker."
    ALand,
    /// Forest: "{T}: Add {G}." (CR 305.6).
    ALandsMana,
    /// Avacyn's Pilgrim, "{T}: Add {W}."
    ACreaturesMana,
    /// A creature that carries a Blazing Torch: "Equipped creature has "{T},
    /// Sacrifice Blazing Torch: Blazing Torch deals 2 damage to any
    /// target."" The ability is the creature's (CR 113.3b, 604.2).
    ACreatureWithABlazingTorch,
}

/// Stony Silence stops the abilities of artifacts and no others. The player
/// `whose` names, in their own main phase, with a Stony Silence of the
/// player `of` names on the battlefield and an instant card in their hand,
/// is offered the ability `what` is of with the mana of its cost and
/// activates it, at the other player or a 2/2 of theirs if it has a target;
/// its cost is paid, and it does what it says: the Priest taps the
/// creature, the Bloodhall and the Torch deal 2 damage to the other player,
/// the Torch being sacrificed, and the Forest and the Pilgrim make one
/// mana, on no stack (CR 605.3b).
fn stony_silence_does_not_stop((what, of, whose): (OfNoArtifact, u8, u8)) {
    let (mut registry, mut state, silence) = board(Box::new(StonySilence));
    let (you, other) = (PlayerId(whose), PlayerId(1 - whose));
    on_the_battlefield(&mut state, &registry, silence, of);
    a_card_of(&mut state, &mut registry, AN_INSTANT_CARD, whose, Zone::Hand);
    let theirs = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    let mut torch = None;
    let source = match what {
        OfNoArtifact::ACreature => {
            let card = registry.the_card(Box::new(AvacynianPriest));
            on_the_battlefield(&mut state, &registry, card, whose)
        }
        OfNoArtifact::ALand => {
            let card = registry.the_card(Box::new(StensiaBloodhall));
            on_the_battlefield(&mut state, &registry, card, whose)
        }
        OfNoArtifact::ALandsMana => a_basic_land(&mut state, &mut registry, Basic::Forest, whose),
        OfNoArtifact::ACreaturesMana => {
            let card = registry.the_card(Box::new(AvacynsPilgrim));
            on_the_battlefield(&mut state, &registry, card, whose)
        }
        OfNoArtifact::ACreatureWithABlazingTorch => {
            let card = registry.the_card(Box::new(BlazingTorch));
            let carried = on_the_battlefield(&mut state, &registry, card, whose);
            let bearer = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
            assert!(state.attach(carried, bearer));
            torch = Some(carried);
            bearer
        }
    };
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    if matches!(what, OfNoArtifact::ALandsMana | OfNoArtifact::ACreaturesMana) {
        let offered = the_activations_offered(&state, &registry, source);
        assert!(offered.len() == 1 && matches!(offered[0], Action::ActivateManaAbility { .. }));
        play(&mut state, &registry, &offered[0]);
        std::mem::forget(offered);
        expected.of(source).tapped = true;
        expected.players[usize::from(whose)].mana = 1;
        let kind = if what == OfNoArtifact::ALandsMana { ManaType::Green } else { ManaType::White };
        assert!(state.players[usize::from(whose)].mana_pool.get(kind) == 1);
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    }
    let (cost, target) = match what {
        OfNoArtifact::ACreature => (oracle::ability_cost("Avacynian Priest", 0), Target::Object(theirs)),
        OfNoArtifact::ALand => (oracle::ability_cost("Stensia Bloodhall", 1), Target::Player(other)),
        _ => (oracle::ability_cost("Blazing Torch", 0), Target::Player(other)),
    };
    mana_for_symbols(&mut state, you, cost);
    let ability = the_ability(&state, &registry, source, Some(&target)).expect("the engine offers the ability");
    expected.of(source).tapped = true;
    if let Some(torch) = torch {
        expected.is_buried(torch, whose);
    }
    is_activated(&mut state, &registry, &mut expected, source, &ability);
    the_top_resolves(&mut state, &registry, &mut expected);
    if what == OfNoArtifact::ACreature {
        expected.of(theirs).tapped = true;
    } else {
        expected.players[usize::from(other.0)].life -= 2;
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, ability, target));
}

through_the_stack! {
    stony_silence_does_not_stop_a_creatures_ability: stony_silence_does_not_stop((OfNoArtifact::ACreature, 0, 0));
    stony_silence_does_not_stop_the_other_players_creatures_ability: stony_silence_does_not_stop((OfNoArtifact::ACreature, 0, 1));
    stony_silence_does_not_stop_a_lands_ability: stony_silence_does_not_stop((OfNoArtifact::ALand, 0, 0));
    stony_silence_does_not_stop_a_lands_mana_ability: stony_silence_does_not_stop((OfNoArtifact::ALandsMana, 0, 0));
    stony_silence_does_not_stop_the_other_players_lands_mana_ability: stony_silence_does_not_stop((OfNoArtifact::ALandsMana, 0, 1));
    stony_silence_does_not_stop_a_creatures_mana_ability: stony_silence_does_not_stop((OfNoArtifact::ACreaturesMana, 0, 0));
    stony_silence_does_not_stop_the_ability_a_blazing_torch_gives_a_creature: stony_silence_does_not_stop((OfNoArtifact::ACreatureWithABlazingTorch, 0, 0));
    stony_silence_does_not_stop_the_ability_a_blazing_torch_gives_the_other_players_creature: stony_silence_does_not_stop((OfNoArtifact::ACreatureWithABlazingTorch, 0, 1));
}

/// "Triggered abilities (starting with "when," "whenever," or "at") are
/// unaffected." (ruling of 2017-03-14), and a static ability is not activated
/// either (CR 113.3d). With a Stony Silence of the player `of` names on the
/// battlefield the player `whose` names, to whom a Curse of the Pierced Heart
/// of the other player's is attached, casts Witchbane Orb. "When this
/// artifact enters, destroy all Curses attached to you." triggers and
/// destroys it; and "You have hexproof." is so: Lightning Bolt, in the other
/// player's hand with its mana in their pool, is offered at themself and not
/// at the Orb's controller.
fn stony_silence_and_an_artifact_that_triggers((of, whose): (u8, u8)) {
    let (mut registry, mut state, silence) = board(Box::new(StonySilence));
    let (you, other) = (PlayerId(whose), PlayerId(1 - whose));
    on_the_battlefield(&mut state, &registry, silence, of);
    let curses = registry.the_card(Box::new(CurseOfThePiercedHeart));
    let curse = super::steps::a_curse_on(&mut state, &registry, curses, whose);
    let orbs = registry.the_card(Box::new(WitchbaneOrb));
    let bolts = registry.the_card(Box::new(LightningBolt));
    let bolt = state.create_card(bolts, other, Zone::Hand, &registry);
    in_the_main_phase_of(&mut state, whose);
    let orb = holds(&mut state, &registry, orbs, you);
    let mut expected = everything(&state, &registry);
    casts(&mut state, &registry, orb, Vec::new());
    all_pass(&mut state, &registry);
    expected.players[usize::from(whose)].mana = 0;
    *expected.of(orb) = oracle::printed("Witchbane Orb").on_the_battlefield(*expected.of(orb), 0);
    its_trigger_waits(&state, &registry, orb, &mut expected);
    all_pass(&mut state, &registry);
    expected.is_buried(curse, other.0);
    nothing_has_triggered(&state, &registry, &expected);
    comes_to_have_priority(&mut state, &registry, other);
    mana_for_symbols(&mut state, other, oracle::cost("Lightning Bolt"));
    is_offered_at_exactly(&mut state, &registry, bolt, &[Target::Player(other)]);
    std::mem::forget((registry, state));
}

through_the_stack! {
    stony_silence_does_not_stop_an_artifacts_triggered_and_static_abilities: stony_silence_and_an_artifact_that_triggers((0, 0));
    stony_silence_does_not_stop_the_other_players_artifacts_triggered_and_static_abilities: stony_silence_and_an_artifact_that_triggers((0, 1));
}

/// The ability of `gargoyle`, a Manor Gargoyle of the player with priority,
/// "{1}: Until end of turn, this creature loses defender and gains flying.",
/// is offered them for {1} and activated, and resolves: `expected` is
/// changed to two effects more that last until end of turn.
fn the_gargoyle_takes_wing(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, gargoyle: ObjectId) {
    let you = state.priority_player.expect("someone has priority");
    mana_for_symbols(state, you, oracle::ability_cost("Manor Gargoyle", 0));
    let ability = the_ability(state, registry, gargoyle, None).expect("the engine offers the ability");
    is_activated(state, registry, expected, gargoyle, &ability);
    std::mem::forget(ability);
    the_top_resolves(state, registry, expected);
    expected.effects_until_end_of_turn += 2;
    assert!(the_same(&everything(state, registry), expected));
    assert!(state.has_keyword(gargoyle, crate::types::Keyword::Flying, registry) && !state.has_keyword(gargoyle, crate::types::Keyword::Defender, registry));
}

/// The ability of Manor Gargoyle, which the player `whose` names controls,
/// from before Stony Silence to after it, in a main phase of the other
/// player, who casts the Silence. In response, with the Silence on the
/// stack and not yet the battlefield, the ability is offered and activated
/// and resolves (CR 117.7, 604.2). The Silence resolves: it is offered no
/// more, and played all the same nothing is done, but what it did stays
/// done until end of turn: the Gargoyle has flying still. Its controller
/// destroys the Silence with Naturalize, and the ability is offered and
/// activated and resolves again.
fn stony_silence_from_first_to_last(whose: u8) {
    let (mut registry, mut state, silence) = board(Box::new(StonySilence));
    let (you, by) = (PlayerId(whose), 1 - whose);
    let gargoyle = registry.the_card(Box::new(ManorGargoyle));
    let gargoyle = on_the_battlefield(&mut state, &registry, gargoyle, whose);
    let naturalize = a_naturalize(&mut state, &mut registry, whose);
    in_the_main_phase_of(&mut state, by);
    let spell = holds(&mut state, &registry, silence, PlayerId(by));
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, spell, Vec::new());
    expected.of(spell).zone = Zone::Stack;
    expected.stack = 1;
    expected.players[usize::from(by)].mana = 0;
    comes_to_have_priority(&mut state, &registry, you);
    the_gargoyle_takes_wing(&mut state, &registry, &mut expected, gargoyle);
    assert!(state.stack.len() == 1 && state.stack[0].as_spell() == Some(spell));
    comes_to_have_priority(&mut state, &registry, you);
    mana_for_symbols(&mut state, you, oracle::ability_cost("Manor Gargoyle", 0));
    let offered = the_activations_offered(&state, &registry, gargoyle);
    state.players[usize::from(whose)].mana_pool.empty();
    // The other player has passed: they pass too, and it resolves.
    play(&mut state, &registry, &Action::PassPriority);
    to_the_next_decision(&mut state, &registry);
    expected.stack = 0;
    expected.priority = Some(PlayerId(by));
    *expected.of(spell) = oracle::printed("Stony Silence").on_the_battlefield(*expected.of(spell), 0);
    nothing_has_triggered(&state, &registry, &expected);

    comes_to_have_priority(&mut state, &registry, you);
    mana_for_symbols(&mut state, you, oracle::ability_cost("Manor Gargoyle", 0));
    is_activated_no_more(&mut state, &registry, gargoyle, &offered);
    assert!(state.has_keyword(gargoyle, crate::types::Keyword::Flying, &registry));
    state.players[usize::from(whose)].mana_pool.empty();
    is_naturalized(&mut state, &mut registry, &mut expected, naturalize, spell, by);
    comes_to_have_priority(&mut state, &registry, you);
    the_gargoyle_takes_wing(&mut state, &registry, &mut expected, gargoyle);
    std::mem::forget((registry, state, offered));
}

through_the_stack! {
    stony_silence_stops_an_ability_from_when_it_enters_to_when_it_leaves: stony_silence_from_first_to_last(1);
    stony_silence_of_the_second_player_stops_an_ability_from_when_it_enters_to_when_it_leaves: stony_silence_from_first_to_last(0);
}

// ---- Nevermore.

/// The engine asks the player `by` names, who controls it, for the name
/// `nevermore` is to forbid, and offers exactly `names`, each once: "If a
/// player is instructed to choose a card name with certain characteristics,
/// the player must choose the name of a card whose Oracle text matches
/// those characteristics." (CR 201.4a).
fn is_asked_for_a_name(state: &GameState, nevermore: ObjectId, by: u8, names: &[&str]) {
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseCardName { options, source_id, .. } }) => {
            assert!(*player == PlayerId(by) && *source == nevermore && *source_id == nevermore);
            assert!(options.len() == names.len());
            for name in names {
                assert!(options.iter().filter(|option| option == name).count() == 1);
            }
        }
        _ => panic!("the engine asks for a card name"),
    }
}

/// That question is answered with `name`, one of the names it offers, and
/// the game comes to its next decision.
fn names(state: &mut GameState, registry: &CardRegistry, name: &str) {
    let index = match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseCardName { options, .. }, .. }) => options.iter().position(|option| option == name).expect("a name it offers"),
        _ => panic!("the engine asks for a card name"),
    };
    let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenIndex(index, name.to_string()) };
    play(state, registry, &answer);
    std::mem::forget(answer);
    to_the_next_decision(state, registry);
}

/// `spell`, a Nevermore on top of the stack above `under` spells and cast by
/// the player `by` names, whose turn it is. Each player passes, the one with
/// priority first, and it resolves: "As this enchantment enters, choose a nonland
/// card name." Its controller is asked, before it is on the battlefield (CR
/// 614.12a: "that choice is made before the permanent enters the
/// battlefield") and before anyone has priority again, and answers `name`.
/// It is on the battlefield then, new there this turn, with nothing of it
/// on the stack: that is no triggered ability (603.6a, 614.1c), and "No one
/// can cast spells or activate abilities between the time a card is named
/// and the time that Nevermore's ability starts to work." (ruling of
/// 2011-09-22). `expected`, which has it on the stack, is changed to that.
fn nevermore_resolves_naming(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, (spell, under): (ObjectId, usize), by: u8, name: &str) {
    let first = state.priority_player.expect("someone has priority");
    assert!(state.active_player == PlayerId(by) && state.stack.len() == under + 1);
    play(state, registry, &Action::PassPriority);
    assert!(state.priority_player == Some(PlayerId(1 - first.0)) && state.stack.len() == under + 1);
    play(state, registry, &Action::PassPriority);
    to_the_next_decision(state, registry);
    expected.stack = under;
    expected.asked = true;
    // No one has it while a question stands.
    expected.priority = state.priority_player;
    assert!(the_same(&everything(state, registry), expected));
    names(state, registry, name);
    expected.asked = false;
    expected.priority = Some(PlayerId(by));
    *expected.of(spell) = oracle::printed("Nevermore").on_the_battlefield(*expected.of(spell), 0);
    assert!(state.awaiting_action.is_none() && state.stack.len() == under);
    assert!(the_same(&everything(state, registry), expected));
}

/// The player `by` names, in their own main phase with the stack empty,
/// casts a Nevermore from their hand for {1}{W}{W}, names `name` as it
/// enters ([`nevermore_resolves_naming`]), and it is on the battlefield. The
/// card is made for it: `expected` is what the game is after.
fn a_nevermore_names(state: &mut GameState, registry: &CardRegistry, card: CardId, by: u8, name: &str) -> (ObjectId, Everything) {
    in_the_main_phase_of(state, by);
    let spell = holds(state, registry, card, PlayerId(by));
    let mut expected = everything(state, registry);
    casts(state, registry, spell, Vec::new());
    expected.of(spell).zone = Zone::Stack;
    expected.players[usize::from(by)].mana = 0;
    nevermore_resolves_naming(state, registry, &mut expected, (spell, 0), by, name);
    nothing_has_triggered(state, registry, &expected);
    (spell, expected)
}

/// Nevermore, "As this enchantment enters, choose a nonland card name.",
/// cast by the player `by` names in a game whose cards are a creature card,
/// an instant card, a land card that is basic and one that is not, two
/// double-faced cards, Villagers of Estwald and Garruk Relentless, and
/// itself.
///
/// The names its controller is offered are those of the faces of those
/// cards that are no lands, front and back, each once, and no other: "If a
/// player wants to choose the name of the back face of a double-faced card,
/// the player may do so. ... use only the characteristics of the back face
/// to determine if this name can be chosen." (CR 201.4d; 712.16). An answer
/// that is none of them is not taken: the question stands, and the game is
/// as it was. The name `name` is taken, any one of them.
fn nevermore_asks((name, by): (&'static str, u8)) {
    let (mut registry, mut state, card) = board(Box::new(Nevermore));
    A_CREATURE.id_in(&mut registry);
    AN_INSTANT_CARD.id_in(&mut registry);
    Permanent::Land.card().id_in(&mut registry);
    registry.the_card(Box::new(crate::cards::forest::Forest));
    registry.the_card(Box::new(VillagersOfEstwald));
    registry.the_card(Box::new(GarrukRelentless));
    in_the_main_phase_of(&mut state, by);
    let spell = holds(&mut state, &registry, card, PlayerId(by));
    let mut expected = everything(&state, &registry);
    casts(&mut state, &registry, spell, Vec::new());
    play(&mut state, &registry, &Action::PassPriority);
    play(&mut state, &registry, &Action::PassPriority);
    to_the_next_decision(&mut state, &registry);
    let nonland = [
        "Plain Creature", "Plain Instant", "Villagers of Estwald", "Howlpack of Estwald", "Garruk Relentless", "Garruk, the Veil-Cursed", "Nevermore",
    ];
    is_asked_for_a_name(&state, spell, by, &nonland);
    let asked = everything(&state, &registry);
    let no_answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenIndex(nonland.len(), String::new()) };
    play(&mut state, &registry, &no_answer);
    std::mem::forget(no_answer);
    is_asked_for_a_name(&state, spell, by, &nonland);
    assert!(the_same(&everything(&state, &registry), &asked));

    names(&mut state, &registry, name);
    expected.players[usize::from(by)].mana = 0;
    *expected.of(spell) = oracle::printed("Nevermore").on_the_battlefield(*expected.of(spell), 0);
    is_there_as_printed(&state, &registry, spell, oracle::printed("Nevermore"), PlayerId(by));
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    nevermore_offers_its_controller_every_nonland_name_and_takes_a_creature_cards: nevermore_asks(("Plain Creature", 0));
    nevermore_of_the_second_player_offers_them_every_nonland_name_and_takes_an_instant_cards: nevermore_asks(("Plain Instant", 1));
    nevermore_offers_the_names_of_back_faces_and_takes_one: nevermore_asks(("Howlpack of Estwald", 0));
    nevermore_offers_its_own_name_and_takes_it: nevermore_asks(("Nevermore", 0));
}

/// Where a spell in a row of [`nevermore_bars`] is cast from, and for what.
#[derive(Clone, Copy, PartialEq)]
enum CastFrom {
    /// Its owner's hand, for its mana cost.
    TheHand,
    /// Its owner's hand, for {0}, a Rooftop Storm of theirs beside it.
    TheHandForNothing,
    /// Its owner's graveyard, for its flashback cost.
    TheGraveyardWithFlashback,
    /// Its owner's graveyard, for its mana cost and three creature cards
    /// there: "You may cast this card from your graveyard."
    TheGraveyardAsItSays,
}

/// Nevermore, "Spells with the chosen name can't be cast.", naming `named`,
/// under the player `by` names; and a card of the Oracle's name `name` with
/// no target, any at all, which the player `whose` names owns and would
/// cast as `from` says in their own main phase, with the mana there.
///
/// Before there is a Nevermore the engine offers them the cast. Once it is
/// there and `barred` (the name is the name of the card, which is its front
/// face's: "Only the face that will be face up on the stack is evaluated to
/// determine if it can be cast.", CR 712.8c), it offers none of it, and the
/// same cast played nothing is done: either player's card, wherever it is
/// cast from and whatever for (601.3). A card of another name they may cast
/// still. Where the name is another, the back face's of the card among
/// them, it is offered as before; cast for its mana cost from their hand it
/// is on the stack.
fn nevermore_bars((card, name, named, barred, from, by, whose): (Box<dyn CardBehavior>, &'static str, &'static str, bool, CastFrom, u8, u8)) {
    let (mut registry, mut state, nevermore) = board(Box::new(Nevermore));
    let card = registry.the_card(card);
    let (you, me) = (PlayerId(whose), usize::from(whose));
    if from == CastFrom::TheHandForNothing {
        let storm = registry.the_card(Box::new(RooftopStorm));
        on_the_battlefield(&mut state, &registry, storm, whose);
    }
    let (spell, cost) = match from {
        CastFrom::TheHand => (state.create_card(card, you, Zone::Hand, &registry), oracle::cost(name)),
        CastFrom::TheHandForNothing => (state.create_card(card, you, Zone::Hand, &registry), [].as_slice()),
        CastFrom::TheGraveyardWithFlashback => (a_buried_card(&mut state, &registry, card, whose), oracle::flashback_cost(name)),
        CastFrom::TheGraveyardAsItSays => {
            for _ in 0..3 {
                in_the_graveyard(&mut state, &mut registry, A_CREATURE, whose);
            }
            (a_buried_card(&mut state, &registry, card, whose), oracle::cost(name))
        }
    };
    let instead = match from {
        CastFrom::TheHand | CastFrom::TheGraveyardAsItSays => None,
        CastFrom::TheHandForNothing | CastFrom::TheGraveyardWithFlashback => Some(cost),
    };
    let another = a_card_of(&mut state, &mut registry, AN_INSTANT_CARD, whose, Zone::Hand);
    in_the_main_phase_of(&mut state, whose);
    mana_for_symbols(&mut state, you, cost);
    is_offered_cast_exactly(&state, &registry, spell, &[instead]);
    state.players[me].mana_pool.empty();

    a_nevermore_names(&mut state, &registry, nevermore, by, named);
    in_the_main_phase_of(&mut state, whose);
    mana_for_symbols(&mut state, you, cost);
    let mut expected = everything(&state, &registry);
    if barred {
        is_offered_cast_exactly(&state, &registry, spell, &[]);
        cast_is_refused_as(&mut state, &registry, a_cast(spell, instead));
        state.players[me].mana_pool.empty();
        mana_for_symbols(&mut state, you, AN_INSTANT_CARD.cost.expect("a cost"));
        is_offered_cast_exactly(&state, &registry, another, &[None]);
    } else {
        is_offered_cast_exactly(&state, &registry, spell, &[instead]);
        is_cast_with_mana_left(&mut state, &registry, &mut expected, spell, instead, 0);
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    nevermore_naming_a_creature_card_stops_its_controller_from_casting_it: nevermore_bars((Box::new(WalkingCorpse), "Walking Corpse", "Walking Corpse", true, CastFrom::TheHand, 0, 0));
    nevermore_naming_a_creature_card_stops_the_other_player_from_casting_it: nevermore_bars((Box::new(WalkingCorpse), "Walking Corpse", "Walking Corpse", true, CastFrom::TheHand, 0, 1));
    nevermore_of_the_second_player_stops_the_first_from_casting_a_card_of_the_name: nevermore_bars((Box::new(WalkingCorpse), "Walking Corpse", "Walking Corpse", true, CastFrom::TheHand, 1, 0));
    nevermore_naming_an_instant_card_stops_the_other_player_from_casting_it: nevermore_bars((Box::new(ThinkTwice), "Think Twice", "Think Twice", true, CastFrom::TheHand, 0, 1));
    nevermore_naming_itself_stops_the_other_players_nevermore: nevermore_bars((Box::new(Nevermore), "Nevermore", "Nevermore", true, CastFrom::TheHand, 0, 1));
    nevermore_naming_a_card_with_flashback_stops_its_controller_from_flashing_it_back: nevermore_bars((Box::new(ThinkTwice), "Think Twice", "Think Twice", true, CastFrom::TheGraveyardWithFlashback, 0, 0));
    nevermore_naming_a_card_with_flashback_stops_the_other_player_from_flashing_it_back: nevermore_bars((Box::new(ThinkTwice), "Think Twice", "Think Twice", true, CastFrom::TheGraveyardWithFlashback, 0, 1));
    nevermore_naming_skaab_ruinator_stops_the_other_player_from_casting_it_from_their_graveyard: nevermore_bars((Box::new(SkaabRuinator), "Skaab Ruinator", "Skaab Ruinator", true, CastFrom::TheGraveyardAsItSays, 0, 1));
    nevermore_naming_a_zombie_card_stops_its_controller_from_casting_it_for_nothing: nevermore_bars((Box::new(WalkingCorpse), "Walking Corpse", "Walking Corpse", true, CastFrom::TheHandForNothing, 0, 0));
    nevermore_naming_a_front_face_stops_its_controller_from_casting_the_card: nevermore_bars((Box::new(VillagersOfEstwald), "Villagers of Estwald", "Villagers of Estwald", true, CastFrom::TheHand, 0, 0));
    nevermore_naming_a_front_face_stops_the_other_player_from_casting_the_card: nevermore_bars((Box::new(VillagersOfEstwald), "Villagers of Estwald", "Villagers of Estwald", true, CastFrom::TheHand, 0, 1));
    nevermore_naming_a_back_face_does_not_stop_its_controller_from_casting_the_card: nevermore_bars((Box::new(VillagersOfEstwald), "Villagers of Estwald", "Howlpack of Estwald", false, CastFrom::TheHand, 0, 0));
    nevermore_naming_a_back_face_does_not_stop_the_other_player_from_casting_the_card: nevermore_bars((Box::new(VillagersOfEstwald), "Villagers of Estwald", "Howlpack of Estwald", false, CastFrom::TheHand, 0, 1));
    nevermore_naming_another_card_does_not_stop_its_controller_from_casting_one: nevermore_bars((Box::new(WalkingCorpse), "Walking Corpse", "Plain Instant", false, CastFrom::TheHand, 0, 0));
    nevermore_naming_another_card_does_not_stop_the_other_player_from_flashing_one_back: nevermore_bars((Box::new(ThinkTwice), "Think Twice", "Plain Instant", false, CastFrom::TheGraveyardWithFlashback, 0, 1));
}

/// Nevermore says of the name that spells with it can't be cast and says no
/// more. The player `whose` names controls Avacynian Priest, "{1}, {T}: Tap
/// target non-Human creature."; a Nevermore of the player `by` names is
/// cast and names it. The Priest is on the battlefield as it was, and in
/// their own main phase its controller is offered its ability at the other
/// player's creature and activates it, and it taps the creature.
fn nevermore_does_nothing_to_a_permanent((by, whose): (u8, u8)) {
    let (mut registry, mut state, nevermore) = board(Box::new(Nevermore));
    let priests = registry.the_card(Box::new(AvacynianPriest));
    let priest = on_the_battlefield(&mut state, &registry, priests, whose);
    let theirs = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    a_nevermore_names(&mut state, &registry, nevermore, by, "Avacynian Priest");
    has_what_is_printed(&state, &registry, priest, oracle::printed("Avacynian Priest"));

    in_the_main_phase_of(&mut state, whose);
    mana_for_symbols(&mut state, PlayerId(whose), oracle::ability_cost("Avacynian Priest", 0));
    let mut expected = everything(&state, &registry);
    let ability = the_ability(&state, &registry, priest, Some(&Target::Object(theirs))).expect("the engine offers the ability");
    expected.of(priest).tapped = true;
    is_activated(&mut state, &registry, &mut expected, priest, &ability);
    the_top_resolves(&mut state, &registry, &mut expected);
    expected.of(theirs).tapped = true;
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, ability));
}

/// "Although the named card can't be cast, it can still be put onto the
/// battlefield by a spell or ability (if it's a permanent card)." (ruling of
/// 2011-09-22). The player `by` names controls a Nevermore that names
/// Walking Corpse, and has one in their graveyard: they cast Unburial Rites,
/// "Return target creature card from your graveyard to the battlefield.", at
/// it, and it is on the battlefield under their control.
fn nevermore_does_not_stop_a_card_put_onto_the_battlefield(by: u8) {
    let (mut registry, mut state, nevermore) = board(Box::new(Nevermore));
    let corpses = registry.the_card(Box::new(WalkingCorpse));
    let rites = registry.the_card(Box::new(UnburialRites));
    let corpse = a_buried_card(&mut state, &registry, corpses, by);
    let (_, mut expected) = a_nevermore_names(&mut state, &registry, nevermore, by, "Walking Corpse");
    let spell = state.create_card(rites, PlayerId(by), Zone::Hand, &registry);
    let seen = everything(&state, &registry);
    expected.objects = seen.objects;
    has_the_mana(&mut state, &mut expected, by, oracle::cost("Unburial Rites"));
    casts(&mut state, &registry, spell, vec![Target::Object(corpse)]);
    all_pass(&mut state, &registry);
    expected.leaves_the_graveyard(corpse, by);
    expected.has_resolved(spell, Cast { by, flashback: false }, PlayerId(by));
    *expected.of(corpse) = oracle::printed("Walking Corpse").on_the_battlefield(*expected.of(corpse), 0);
    is_there_as_printed(&state, &registry, corpse, oracle::printed("Walking Corpse"), PlayerId(by));
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// "The named card can be cast again once Nevermore leaves the battlefield."
/// (ruling of 2011-09-22). A Nevermore of the player `by` names has named
/// Walking Corpse, and they hold one and can't cast it. The other player
/// destroys the Nevermore with Naturalize; they are offered it and cast it,
/// and it resolves.
fn nevermore_leaves(by: u8) {
    let (mut registry, mut state, nevermore) = board(Box::new(Nevermore));
    let corpses = registry.the_card(Box::new(WalkingCorpse));
    let corpse = state.create_card(corpses, PlayerId(by), Zone::Hand, &registry);
    let naturalize = a_naturalize(&mut state, &mut registry, 1 - by);
    let printed = oracle::printed("Walking Corpse");
    let (gone, mut expected) = a_nevermore_names(&mut state, &registry, nevermore, by, "Walking Corpse");
    mana_for_symbols(&mut state, PlayerId(by), printed.cost);
    is_offered_cast_exactly(&state, &registry, corpse, &[]);
    cast_is_refused_as(&mut state, &registry, a_cast(corpse, None));
    state.players[usize::from(by)].mana_pool.empty();

    is_naturalized(&mut state, &mut registry, &mut expected, naturalize, gone, by);
    mana_for_symbols(&mut state, PlayerId(by), printed.cost);
    is_offered_cast_exactly(&state, &registry, corpse, &[None]);
    is_cast_with_mana_left(&mut state, &registry, &mut expected, corpse, None, 0);
    the_top_resolves(&mut state, &registry, &mut expected);
    *expected.of(corpse) = printed.on_the_battlefield(*expected.of(corpse), 0);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// The player `by` names casts Nevermore, and in response the other player
/// casts one of their two Lightning Bolts, "Lightning Bolt deals 3 damage to
/// any target.", at them: no name is chosen yet, and they may.
///
/// It resolves first (CR 117.7) and deals its damage; Nevermore resolves,
/// names Lightning Bolt, and the second Bolt is not offered. Or, `beneath`
/// it: "Spells with the chosen name that somehow happen to already be on
/// the stack when Nevermore enters are not affected by Nevermore's
/// ability." (ruling of 2011-09-22). No card of the pool lets Nevermore be
/// cast with a spell on the stack, and so the row lays them the other way
/// round, as if one had: Nevermore resolves first, names Lightning Bolt with
/// the Bolt beneath it on the stack, and the Bolt resolves after and deals
/// its damage all the same; the second is not offered with the first on the
/// stack nor after.
fn nevermore_and_a_spell_on_the_stack((beneath, by): (bool, u8)) {
    let (mut registry, mut state, nevermore) = board(Box::new(Nevermore));
    let bolts = registry.the_card(Box::new(LightningBolt));
    let (other, me) = (PlayerId(1 - by), usize::from(by));
    let bolt = state.create_card(bolts, other, Zone::Hand, &registry);
    let second = state.create_card(bolts, other, Zone::Hand, &registry);
    in_the_main_phase_of(&mut state, by);
    let spell = holds(&mut state, &registry, nevermore, PlayerId(by));
    let mut expected = everything(&state, &registry);
    casts(&mut state, &registry, spell, Vec::new());
    expected.of(spell).zone = Zone::Stack;
    expected.players[me].mana = 0;
    comes_to_have_priority(&mut state, &registry, other);
    mana_for_symbols(&mut state, other, oracle::cost("Lightning Bolt"));
    casts(&mut state, &registry, bolt, vec![Target::Player(PlayerId(by))]);
    if beneath {
        state.stack.swap(0, 1);
        expected.of(bolt).zone = Zone::Stack;
        nevermore_resolves_naming(&mut state, &registry, &mut expected, (spell, 1), by, "Lightning Bolt");
        comes_to_have_priority(&mut state, &registry, other);
        mana_for_symbols(&mut state, other, oracle::cost("Lightning Bolt"));
        is_offered_at_exactly(&mut state, &registry, second, &[]);
        cast_is_refused(&mut state, &registry, second, vec![Target::Player(PlayerId(by))]);
        state.players[usize::from(other.0)].mana_pool.empty();
        play(&mut state, &registry, &Action::PassPriority);
        to_the_next_decision(&mut state, &registry);
    } else {
        all_pass(&mut state, &registry);
    }
    expected.players[me].life -= 3;
    expected.has_resolved(bolt, Cast { by: other.0, flashback: false }, PlayerId(by));
    if !beneath {
        expected.stack = 1;
        assert!(the_same(&everything(&state, &registry), &expected));
        nevermore_resolves_naming(&mut state, &registry, &mut expected, (spell, 0), by, "Lightning Bolt");
    }
    expected.stack = 0;
    nothing_has_triggered(&state, &registry, &expected);
    comes_to_have_priority(&mut state, &registry, other);
    mana_for_symbols(&mut state, other, oracle::cost("Lightning Bolt"));
    is_offered_at_exactly(&mut state, &registry, second, &[]);
    cast_is_refused(&mut state, &registry, second, vec![Target::Player(PlayerId(by))]);
    std::mem::forget((registry, state));
}

through_the_stack! {
    nevermore_does_nothing_to_its_controllers_permanent_of_the_name: nevermore_does_nothing_to_a_permanent((0, 0));
    nevermore_does_nothing_to_the_other_players_permanent_of_the_name: nevermore_does_nothing_to_a_permanent((0, 1));
    nevermore_does_not_stop_a_card_of_the_name_from_being_put_onto_the_battlefield: nevermore_does_not_stop_a_card_put_onto_the_battlefield(0);
    nevermore_of_the_second_player_does_not_stop_a_card_of_the_name_from_being_put_onto_the_battlefield: nevermore_does_not_stop_a_card_put_onto_the_battlefield(1);
    nevermore_destroyed_does_not_stop_a_card_of_the_name_from_being_cast: nevermore_leaves(0);
    nevermore_of_the_second_player_destroyed_does_not_stop_a_card_of_the_name_from_being_cast: nevermore_leaves(1);
    nevermore_is_answered_with_the_card_it_then_names: nevermore_and_a_spell_on_the_stack((false, 0));
    nevermore_of_the_second_player_is_answered_with_the_card_it_then_names: nevermore_and_a_spell_on_the_stack((false, 1));
    nevermore_does_not_stop_a_spell_of_the_name_that_is_on_the_stack_already: nevermore_and_a_spell_on_the_stack((true, 0));
    nevermore_of_the_second_player_does_not_stop_a_spell_of_the_name_that_is_on_the_stack_already: nevermore_and_a_spell_on_the_stack((true, 1));
}

// ---- Witchbane Orb.

/// "Enchant player", and nothing more: an Aura attached to a player that is
/// no Curse, which no card of the pool is.
struct AnAuraOfAPlayer;

impl CardBehavior for AnAuraOfAPlayer {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Plain Aura".into(),
            cost: Some(ManaCost::new(vec![ManaSymbol::Generic(1)])),
            card_types: vec![CardType::Enchantment],
            subtypes: vec!["Aura".into()],
            ..Default::default()
        }
    }

    fn target_requirement(&self) -> TargetRequirement {
        TargetRequirement::PlayerOnly
    }
}

/// An Aura on the battlefield as a Witchbane Orb enters; "you" are who
/// controls the Orb.
#[derive(Clone, Copy, PartialEq)]
enum AnAura {
    /// Curse of the Pierced Heart, "Enchant player", attached to you, the
    /// other player's.
    TheirCurseOnYou,
    /// Another, attached to you, your own.
    YourCurseOnYou,
    /// Curse of Death's Hold, "Creatures enchanted player controls get
    /// -1/-1.", attached to you, the other player's.
    AnotherCurseOnYou,
    /// Curse of the Pierced Heart attached to the other player, yours.
    YourCurseOnThem,
    /// Attached to the other player, their own.
    TheirCurseOnThem,
    /// [`AnAuraOfAPlayer`] attached to you, the other player's.
    NoCurseOnYou,
    /// Claustrophobia, "Enchant creature", attached to a creature of yours,
    /// the other player's.
    OnYourCreature,
}

/// Witchbane Orb, "When this artifact enters, destroy all Curses attached to
/// you.", cast for {4} by the player `by` names with the Auras `there` on the
/// battlefield and a 2/2 creature under each player.
///
/// It resolves and its ability triggers, whatever is there (CR 603.6a): it
/// is on the stack with no target, the Auras as they were. It resolves, and
/// every Curse attached to its controller is destroyed, put into its owner's
/// graveyard (701.8a), be it theirs or the other player's; a Curse attached
/// to the other player is where it was, and so is an Aura that is no Curse,
/// attached to its controller or to a creature of theirs. Where the ability
/// is answered with a Naturalize of the other player's at the Orb, it
/// resolves all the same with the Orb in its owner's graveyard: "Once
/// activated or triggered, an ability exists on the stack independently of
/// its source." (113.7a).
fn witchbane_orb_enters((there, answered, by): (&'static [AnAura], bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(WitchbaneOrb));
    let other = 1 - by;
    let heart = registry.the_card(Box::new(CurseOfThePiercedHeart));
    let hold = registry.the_card(Box::new(CurseOfDeathsHold));
    let plain = registry.the_card(Box::new(AnAuraOfAPlayer));
    let claustrophobia = registry.the_card(Box::new(Claustrophobia));
    let yours = a_creature_of(&mut state, &mut registry, A_STOUT_CREATURE, by);
    a_creature_of(&mut state, &mut registry, A_STOUT_CREATURE, other);
    let naturalize = a_naturalize(&mut state, &mut registry, other);
    let mut auras = [None; 5];
    for (slot, aura) in auras.iter_mut().zip(there) {
        let (card, whose, on) = match aura {
            AnAura::TheirCurseOnYou => (heart, other, Some(by)),
            AnAura::YourCurseOnYou => (heart, by, Some(by)),
            AnAura::AnotherCurseOnYou => (hold, other, Some(by)),
            AnAura::YourCurseOnThem => (heart, by, Some(other)),
            AnAura::TheirCurseOnThem => (heart, other, Some(other)),
            AnAura::NoCurseOnYou => (plain, other, Some(by)),
            AnAura::OnYourCreature => (claustrophobia, other, None),
        };
        let id = on_the_battlefield(&mut state, &registry, card, whose);
        match on {
            Some(player) => {
                state.get_object_mut(id).expect("just created").attached_to_player = Some(PlayerId(player));
            }
            None => {
                assert!(state.attach(id, yours));
            }
        }
        *slot = Some((*aura, id, whose));
    }
    in_the_main_phase_of(&mut state, by);
    let spell = holds(&mut state, &registry, card, PlayerId(by));
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, spell, Vec::new());
    all_pass(&mut state, &registry);
    expected.players[usize::from(by)].mana = 0;
    *expected.of(spell) = oracle::printed("Witchbane Orb").on_the_battlefield(*expected.of(spell), 0);
    is_there_as_printed(&state, &registry, spell, oracle::printed("Witchbane Orb"), PlayerId(by));
    its_trigger_waits(&state, &registry, spell, &mut expected);

    if answered {
        comes_to_have_priority(&mut state, &registry, PlayerId(other));
        mana_for_symbols(&mut state, PlayerId(other), oracle::cost("Naturalize"));
        casts(&mut state, &registry, naturalize, vec![Target::Object(spell)]);
        all_pass(&mut state, &registry);
        expected.is_buried(spell, by);
        expected.has_resolved(naturalize, Cast { by: other, flashback: false }, PlayerId(by));
        its_trigger_waits(&state, &registry, spell, &mut expected);
    }
    all_pass(&mut state, &registry);
    for (aura, id, whose) in auras.into_iter().flatten() {
        match aura {
            AnAura::TheirCurseOnYou | AnAura::YourCurseOnYou | AnAura::AnotherCurseOnYou => {
                expected.is_buried(id, whose);
            }
            AnAura::YourCurseOnThem | AnAura::TheirCurseOnThem | AnAura::NoCurseOnYou | AnAura::OnYourCreature => {
                assert!(state.get_object(id).expect("still an object").zone == Zone::Battlefield);
            }
        }
        if aura == AnAura::AnotherCurseOnYou {
            // Its -1/-1 is gone with it.
            expected.of(yours).power_now = expected.of(yours).power;
            expected.of(yours).toughness_now = expected.of(yours).toughness;
        }
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    witchbane_orb_destroys_the_other_players_curse_attached_to_its_controller: witchbane_orb_enters((&[AnAura::TheirCurseOnYou], false, 0));
    witchbane_orb_of_the_second_player_destroys_the_firsts_curse_attached_to_them: witchbane_orb_enters((&[AnAura::TheirCurseOnYou], false, 1));
    witchbane_orb_destroys_its_controllers_own_curse_attached_to_them: witchbane_orb_enters((&[AnAura::YourCurseOnYou], false, 0));
    witchbane_orb_destroys_every_curse_attached_to_its_controller: witchbane_orb_enters((&[AnAura::TheirCurseOnYou, AnAura::YourCurseOnYou, AnAura::AnotherCurseOnYou], false, 0));
    witchbane_orb_of_the_second_player_destroys_every_curse_attached_to_them: witchbane_orb_enters((&[AnAura::TheirCurseOnYou, AnAura::YourCurseOnYou, AnAura::AnotherCurseOnYou], false, 1));
    witchbane_orb_leaves_the_curses_attached_to_the_other_player: witchbane_orb_enters((&[AnAura::YourCurseOnThem, AnAura::TheirCurseOnThem], false, 0));
    witchbane_orb_leaves_the_auras_that_are_no_curses: witchbane_orb_enters((&[AnAura::NoCurseOnYou, AnAura::OnYourCreature], false, 0));
    witchbane_orb_destroys_a_curse_from_among_other_auras: witchbane_orb_enters((&[AnAura::YourCurseOnThem, AnAura::TheirCurseOnYou, AnAura::NoCurseOnYou, AnAura::OnYourCreature], false, 0));
    witchbane_orb_of_the_second_player_destroys_a_curse_from_among_other_auras: witchbane_orb_enters((&[AnAura::YourCurseOnThem, AnAura::TheirCurseOnYou, AnAura::NoCurseOnYou, AnAura::OnYourCreature], false, 1));
    witchbane_orb_with_no_curse_there_triggers_and_does_nothing: witchbane_orb_enters((&[], false, 0));
    witchbane_orb_destroyed_in_response_has_the_curse_destroyed_all_the_same: witchbane_orb_enters((&[AnAura::TheirCurseOnYou, AnAura::YourCurseOnThem], true, 0));
    witchbane_orb_of_the_second_player_destroyed_in_response_has_the_curse_destroyed_all_the_same: witchbane_orb_enters((&[AnAura::TheirCurseOnYou, AnAura::YourCurseOnThem], true, 1));
}

/// A spell or an ability with a target a player may be.
#[derive(Clone, Copy, PartialEq)]
enum AimedAt {
    /// Dream Twist, an instant, "Target player mills three cards."
    DreamTwist,
    /// Curse of the Pierced Heart, "Enchant player": an Aura spell's target
    /// is what it says it enchants (CR 303.4a).
    ACurse,
    /// Bump in the Night, "Target opponent loses 3 life."
    BumpInTheNight,
    /// Lightning Bolt, "Lightning Bolt deals 3 damage to any target."
    LightningBolt,
    /// Cellar Door, "{3}, {T}: Target player puts the bottom card of their
    /// library into their graveyard. ..."
    CellarDoor,
    /// Nephalia Drownyard, "{1}{U}{B}, {T}: Target player mills three cards."
    NephaliaDrownyard,
}

/// Witchbane Orb, "You have hexproof. (You can't be the target of spells or
/// abilities your opponents control, including Aura spells.)", under the
/// player `by` names, and a spell in the hand or an ability of a permanent
/// of the player `whose` names, whose main phase it is.
///
/// Before the Orb is there it is offered at each player, or at the one
/// opponent there is; Lightning Bolt also at each player's creature. With
/// it there, `whose` spell or ability it is says which: the other player's
/// is offered at themself and not at the Orb's controller (CR 702.11c),
/// whose creature the Bolt is still offered at, and a spell that can be
/// aimed at no one but them is not offered at all; the Orb's controller's
/// own is offered at whom it was before, themself among them. At a player
/// it is not offered at it is played all the same, and nothing is done.
fn witchbane_orb_and((what, whose, by): (AimedAt, u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(WitchbaneOrb));
    let you = PlayerId(whose);
    let hexproof = whose != by;
    let mine = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let theirs = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    in_the_main_phase_of(&mut state, whose);
    let me = Target::Player(you);
    let them = Target::Player(PlayerId(1 - whose));
    let before: Vec<Target> = match what {
        AimedAt::BumpInTheNight => vec![them.clone()],
        AimedAt::LightningBolt => vec![me.clone(), them.clone(), Target::Object(mine), Target::Object(theirs)],
        _ => vec![me.clone(), them.clone()],
    };
    let mut after = Vec::with_capacity(4);
    for target in &before {
        if !(hexproof && *target == them) {
            after.push(target.clone());
        }
    }
    let ability = match what {
        AimedAt::CellarDoor => Some((registry.the_card(Box::new(CellarDoor)), ("Cellar Door", 0))),
        AimedAt::NephaliaDrownyard => Some((registry.the_card(Box::new(NephaliaDrownyard)), ("Nephalia Drownyard", 1))),
        _ => None,
    };
    if let Some((source, printed)) = ability {
        let source = on_the_battlefield(&mut state, &registry, source, whose);
        is_aimed_only_at(&mut state, &registry, source, printed, &before, &[]);
        state.players[usize::from(whose)].mana_pool.empty();
        on_the_battlefield(&mut state, &registry, card, by);
        let not: &[Target] = if hexproof { std::slice::from_ref(&them) } else { &[] };
        is_aimed_only_at(&mut state, &registry, source, printed, &after, not);
        std::mem::forget((registry, state, before, after, me, them));
        return;
    }
    let (spell, name): (Box<dyn CardBehavior>, &str) = match what {
        AimedAt::DreamTwist => (Box::new(DreamTwist), "Dream Twist"),
        AimedAt::ACurse => (Box::new(CurseOfThePiercedHeart), "Curse of the Pierced Heart"),
        AimedAt::BumpInTheNight => (Box::new(BumpInTheNight), "Bump in the Night"),
        _ => (Box::new(LightningBolt), "Lightning Bolt"),
    };
    let spell = registry.the_card(spell);
    let spell = state.create_card(spell, you, Zone::Hand, &registry);
    mana_for_symbols(&mut state, you, oracle::cost(name));
    is_offered_at_exactly(&mut state, &registry, spell, &before);
    on_the_battlefield(&mut state, &registry, card, by);
    is_offered_at_exactly(&mut state, &registry, spell, &after);
    if hexproof {
        cast_is_refused(&mut state, &registry, spell, vec![them.clone()]);
    }
    std::mem::forget((registry, state, before, after, me, them));
}

through_the_stack! {
    witchbane_orb_keeps_the_other_players_instant_from_its_controller: witchbane_orb_and((AimedAt::DreamTwist, 1, 0));
    witchbane_orb_of_the_second_player_keeps_the_firsts_instant_from_them: witchbane_orb_and((AimedAt::DreamTwist, 0, 1));
    witchbane_orb_keeps_the_other_players_curse_from_its_controller: witchbane_orb_and((AimedAt::ACurse, 1, 0));
    witchbane_orb_of_the_second_player_keeps_the_firsts_curse_from_them: witchbane_orb_and((AimedAt::ACurse, 0, 1));
    witchbane_orb_keeps_a_spell_aimed_at_an_opponent_from_being_cast_at_all: witchbane_orb_and((AimedAt::BumpInTheNight, 1, 0));
    witchbane_orb_keeps_any_target_from_its_controller_and_not_from_their_creature: witchbane_orb_and((AimedAt::LightningBolt, 1, 0));
    witchbane_orb_keeps_the_ability_of_the_other_players_artifact_from_its_controller: witchbane_orb_and((AimedAt::CellarDoor, 1, 0));
    witchbane_orb_keeps_the_ability_of_the_other_players_land_from_its_controller: witchbane_orb_and((AimedAt::NephaliaDrownyard, 1, 0));
    witchbane_orb_of_the_second_player_keeps_the_ability_of_the_firsts_land_from_them: witchbane_orb_and((AimedAt::NephaliaDrownyard, 0, 1));
    witchbane_orb_does_not_keep_its_controllers_instant_from_either_player: witchbane_orb_and((AimedAt::DreamTwist, 0, 0));
    witchbane_orb_does_not_keep_its_controllers_curse_from_either_player: witchbane_orb_and((AimedAt::ACurse, 0, 0));
    witchbane_orb_does_not_keep_its_controllers_spell_from_their_opponent: witchbane_orb_and((AimedAt::BumpInTheNight, 0, 0));
    witchbane_orb_does_not_keep_its_controllers_bolt_from_anything: witchbane_orb_and((AimedAt::LightningBolt, 0, 0));
    witchbane_orb_does_not_keep_the_ability_of_its_controllers_artifact_from_either_player: witchbane_orb_and((AimedAt::CellarDoor, 0, 0));
    witchbane_orb_of_the_second_player_does_not_keep_the_ability_of_their_land_from_either_player: witchbane_orb_and((AimedAt::NephaliaDrownyard, 1, 1));
}

/// The player `by` names has a Witchbane Orb, and aims at themself, in their
/// own main phase, a spell from their hand; each player has a library of
/// four cards. Dream Twist, "Target player mills three cards.", mills them
/// three. Curse of the Pierced Heart enters attached to them and stays: the
/// Orb's hexproof says who may be a target, and what destroys Curses is an
/// ability that triggers as the Orb enters and at no other time.
fn witchbane_orb_lets_its_controller_aim_at_themself((curse, by): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(WitchbaneOrb));
    on_the_battlefield(&mut state, &registry, card, by);
    a_library(&mut state, &mut registry, 0, 4);
    a_library(&mut state, &mut registry, 1, 4);
    in_the_main_phase_of(&mut state, by);
    let spell = registry.the_card(if curse { Box::new(CurseOfThePiercedHeart) as Box<dyn CardBehavior> } else { Box::new(DreamTwist) });
    let spell = holds(&mut state, &registry, spell, PlayerId(by));
    let mut expected = everything(&state, &registry);
    casts(&mut state, &registry, spell, vec![Target::Player(PlayerId(by))]);
    all_pass(&mut state, &registry);
    if curse {
        expected.players[usize::from(by)].mana = 0;
        let seen = expected.of(spell);
        *seen = oracle::printed("Curse of the Pierced Heart").on_the_battlefield(*seen, 0);
        seen.attached_to_player = Some(PlayerId(by));
    } else {
        for _ in 0..3 {
            expected.takes_the_top_card(by, Zone::Graveyard);
        }
        expected.has_resolved(spell, Cast { by, flashback: false }, PlayerId(by));
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// Selhoff Occultist, "Whenever this creature or another creature dies,
/// target player mills a card.", under the player `whose` names, and a
/// Witchbane Orb under the player `by` names; each player has a library of
/// two cards. A creature of the Orb's controller's dies and the ability
/// triggers. The other player's has one legal target, that player, so its
/// target is not asked, and it is on the stack aimed at them; the Orb's
/// controller's own is asked, each player offered, and they answer
/// themself. The player it is aimed at mills a card.
fn witchbane_orb_and_a_trigger((whose, by): (u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(WitchbaneOrb));
    let occultists = registry.the_card(Box::new(SelhoffOccultist));
    on_the_battlefield(&mut state, &registry, card, by);
    let occultist = on_the_battlefield(&mut state, &registry, occultists, whose);
    a_library(&mut state, &mut registry, 0, 2);
    a_library(&mut state, &mut registry, 1, 2);
    in_the_main_phase_of(&mut state, 0);
    let dying = a_creature_dies(&mut state, &mut registry, by);
    assert!(state.get_object(dying).expect("still an object").zone == Zone::Graveyard);
    let mut expected = everything(&state, &registry);
    let at = Target::Player(PlayerId(whose));
    if whose == by {
        expected.asked = false;
        its_trigger_is_aimed(&mut state, &registry, occultist, &[], &[PlayerId(0), PlayerId(1)], at.clone());
    }
    its_trigger_is_on_the_stack(&state, occultist, Some(at.clone()));
    expected.priority = Some(PlayerId(0));
    expected.stack = 1;
    assert!(the_same(&everything(&state, &registry), &expected));
    the_top_resolves(&mut state, &registry, &mut expected);
    expected.takes_the_top_card(whose, Zone::Graveyard);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, at));
}

/// Hexproof keeps a player from being a target and from nothing else. The
/// player `whose` names activates Ghoulcaller's Bell, "{T}: Each player mills
/// a card.", with a Witchbane Orb under the other: each player mills a card.
fn witchbane_orb_and_what_has_no_target(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(WitchbaneOrb));
    let bells = registry.the_card(Box::new(GhoulcallersBell));
    on_the_battlefield(&mut state, &registry, card, 1 - whose);
    let bell = on_the_battlefield(&mut state, &registry, bells, whose);
    a_library(&mut state, &mut registry, 0, 2);
    a_library(&mut state, &mut registry, 1, 2);
    in_the_main_phase_of(&mut state, whose);
    let mut expected = everything(&state, &registry);
    let ability = the_ability(&state, &registry, bell, None).expect("the engine offers the ability");
    expected.of(bell).tapped = true;
    is_activated(&mut state, &registry, &mut expected, bell, &ability);
    the_top_resolves(&mut state, &registry, &mut expected);
    expected.takes_the_top_card(0, Zone::Graveyard);
    expected.takes_the_top_card(1, Zone::Graveyard);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, ability));
}

/// The player `by` names casts Witchbane Orb in their main phase, and the
/// other player holds three Lightning Bolts and a Naturalize. With the Orb a
/// spell on the stack its controller has no hexproof yet (CR 604.2): the
/// first Bolt is offered at them, cast and resolves for 3 damage. The Orb
/// resolves and its ability with it: the second Bolt is offered at the other
/// player alone. They destroy the Orb with Naturalize, and it is offered at
/// both again, is cast at the Orb's controller and resolves.
fn witchbane_orb_from_first_to_last(by: u8) {
    let (mut registry, mut state, card) = board(Box::new(WitchbaneOrb));
    let bolts = registry.the_card(Box::new(LightningBolt));
    let (other, me) = (1 - by, usize::from(by));
    let first = state.create_card(bolts, PlayerId(other), Zone::Hand, &registry);
    let second = state.create_card(bolts, PlayerId(other), Zone::Hand, &registry);
    let naturalize = a_naturalize(&mut state, &mut registry, other);
    in_the_main_phase_of(&mut state, by);
    let spell = holds(&mut state, &registry, card, PlayerId(by));
    let at = [Target::Player(PlayerId(by)), Target::Player(PlayerId(other))];
    let bolted = Cast { by: other, flashback: false };
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, spell, Vec::new());
    expected.of(spell).zone = Zone::Stack;
    expected.players[me].mana = 0;
    comes_to_have_priority(&mut state, &registry, PlayerId(other));
    mana_for_symbols(&mut state, PlayerId(other), oracle::cost("Lightning Bolt"));
    is_offered_at_exactly(&mut state, &registry, first, &at);
    casts(&mut state, &registry, first, vec![at[0].clone()]);
    all_pass(&mut state, &registry);
    expected.players[me].life -= 3;
    expected.has_resolved(first, bolted, PlayerId(by));
    expected.stack = 1;
    assert!(the_same(&everything(&state, &registry), &expected));

    all_pass(&mut state, &registry);
    *expected.of(spell) = oracle::printed("Witchbane Orb").on_the_battlefield(*expected.of(spell), 0);
    its_trigger_waits(&state, &registry, spell, &mut expected);
    comes_to_have_priority(&mut state, &registry, PlayerId(other));
    mana_for_symbols(&mut state, PlayerId(other), oracle::cost("Lightning Bolt"));
    is_offered_at_exactly(&mut state, &registry, second, &at[1..]);
    cast_is_refused(&mut state, &registry, second, vec![at[0].clone()]);
    state.players[usize::from(other)].mana_pool.empty();
    play(&mut state, &registry, &Action::PassPriority);
    to_the_next_decision(&mut state, &registry);
    nothing_has_triggered(&state, &registry, &expected);

    is_naturalized(&mut state, &mut registry, &mut expected, naturalize, spell, by);
    comes_to_have_priority(&mut state, &registry, PlayerId(other));
    mana_for_symbols(&mut state, PlayerId(other), oracle::cost("Lightning Bolt"));
    is_offered_at_exactly(&mut state, &registry, second, &at);
    casts(&mut state, &registry, second, vec![at[0].clone()]);
    all_pass(&mut state, &registry);
    expected.players[me].life -= 3;
    expected.has_resolved(second, bolted, PlayerId(by));
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, at));
}

/// A spell of the other player's aimed at the player `by` names is on the
/// stack as that player's Witchbane Orb enters. No card of the pool lets the
/// Orb be cast with a spell on the stack, so the row lays the two the other
/// way round, as if one had: the Orb resolves with a Lightning Bolt beneath
/// it, and its ability. As the Bolt would resolve its only target is a player
/// with hexproof and so illegal: "If all its targets, for every instance of
/// the word "target," are now illegal, the spell or ability doesn't resolve."
/// (CR 608.2b). It is put into its owner's graveyard and deals no damage.
fn witchbane_orb_enters_above_a_spell_aimed_at_its_controller(by: u8) {
    let (mut registry, mut state, card) = board(Box::new(WitchbaneOrb));
    let bolts = registry.the_card(Box::new(LightningBolt));
    let other = 1 - by;
    let bolt = state.create_card(bolts, PlayerId(other), Zone::Hand, &registry);
    in_the_main_phase_of(&mut state, by);
    let spell = holds(&mut state, &registry, card, PlayerId(by));
    let mut expected = everything(&state, &registry);
    casts(&mut state, &registry, spell, Vec::new());
    comes_to_have_priority(&mut state, &registry, PlayerId(other));
    mana_for_symbols(&mut state, PlayerId(other), oracle::cost("Lightning Bolt"));
    casts(&mut state, &registry, bolt, vec![Target::Player(PlayerId(by))]);
    state.stack.swap(0, 1);
    all_pass(&mut state, &registry);
    assert!(state.stack.len() == 2 && state.stack[0].as_spell() == Some(bolt));
    all_pass(&mut state, &registry);
    expected.players[usize::from(by)].mana = 0;
    *expected.of(spell) = oracle::printed("Witchbane Orb").on_the_battlefield(*expected.of(spell), 0);
    expected.of(bolt).zone = Zone::Stack;
    expected.stack = 1;
    assert!(the_same(&everything(&state, &registry), &expected));
    all_pass(&mut state, &registry);
    expected.has_resolved(bolt, Cast { by: other, flashback: false }, PlayerId(by));
    expected.stack = 0;
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    witchbane_orb_lets_its_controller_have_themself_mill: witchbane_orb_lets_its_controller_aim_at_themself((false, 0));
    witchbane_orb_lets_its_controller_curse_themself_and_the_curse_stays: witchbane_orb_lets_its_controller_aim_at_themself((true, 0));
    witchbane_orb_of_the_second_player_lets_them_curse_themself_and_the_curse_stays: witchbane_orb_lets_its_controller_aim_at_themself((true, 1));
    witchbane_orb_keeps_the_other_players_trigger_from_its_controller: witchbane_orb_and_a_trigger((1, 0));
    witchbane_orb_of_the_second_player_keeps_the_firsts_trigger_from_them: witchbane_orb_and_a_trigger((0, 1));
    witchbane_orb_does_not_keep_its_controllers_trigger_from_them: witchbane_orb_and_a_trigger((0, 0));
    witchbane_orb_does_not_stop_the_other_player_from_having_each_player_mill: witchbane_orb_and_what_has_no_target(1);
    witchbane_orb_of_the_second_player_does_not_stop_the_first_from_having_each_player_mill: witchbane_orb_and_what_has_no_target(0);
    witchbane_orb_gives_hexproof_from_when_it_enters_to_when_it_leaves: witchbane_orb_from_first_to_last(0);
    witchbane_orb_of_the_second_player_gives_hexproof_from_when_it_enters_to_when_it_leaves: witchbane_orb_from_first_to_last(1);
    witchbane_orb_makes_its_controller_an_illegal_target_for_a_spell_on_the_stack: witchbane_orb_enters_above_a_spell_aimed_at_its_controller(0);
    witchbane_orb_of_the_second_player_makes_them_an_illegal_target_for_a_spell_on_the_stack: witchbane_orb_enters_above_a_spell_aimed_at_its_controller(1);
}

// ---- Back from the Brink.

/// The activation of `brink`'s ability, "Exile a creature card from your
/// graveyard and pay its mana cost: ...", that exiles `card`, if the engine
/// offers the player it is asking one, which it names by the card.
fn the_return_of(state: &GameState, registry: &CardRegistry, brink: ObjectId, card: ObjectId) -> Option<Action> {
    let at = usize::try_from(card.0).expect("a small id");
    let legal = crate::engine::legal_actions(state, registry);
    let mut found = None;
    for action in &legal.actions {
        if let Action::ActivateAbility { object_id, ability_index, targets, sacrifice, .. } = action {
            if *object_id == brink && *ability_index == at {
                assert!(found.is_none() && targets.is_empty() && sacrifice.is_none());
                found = Some(action.clone());
            }
        }
    }
    std::mem::forget(legal);
    found
}

/// The engine offers the player it is asking `brink`'s ability once for each
/// of `cards`, the card exiled for it, and in no other way.
fn is_offered_to_return_exactly(state: &GameState, registry: &CardRegistry, brink: ObjectId, cards: &[ObjectId]) {
    assert!(super::abilities::abilities_offered(state, registry, brink) == cards.len());
    for card in cards {
        let offered = the_return_of(state, registry, brink, *card);
        assert!(offered.is_some());
        std::mem::forget(offered);
    }
}

/// `brink`'s ability is not offered with `card` exiled for it, and `offered`,
/// an activation of it the engine offered earlier or for another card, says
/// what to answer it with all the same: with that card, nothing is done (CR
/// 602.2, 734.1).
fn is_not_returned(state: &mut GameState, registry: &CardRegistry, brink: ObjectId, card: ObjectId, offered: &Action) {
    let now = the_return_of(state, registry, brink, card);
    assert!(now.is_none());
    let mut forged = offered.clone();
    if let Action::ActivateAbility { ability_index, .. } = &mut forged {
        *ability_index = usize::try_from(card.0).expect("a small id");
    }
    let (before, depth) = (everything(state, registry), state.stack.len());
    play(state, registry, &forged);
    std::mem::forget(forged);
    assert!(state.stack.len() == depth && state.awaiting_action.is_none());
    assert!(the_same(&everything(state, registry), &before));
}

/// The player with priority, with the mana of `cost`, the mana cost the
/// Oracle prints for `card`, a card in their graveyard, and `spare`
/// colourless mana more, activates `brink`'s ability as the engine offers it
/// and is asked nothing. Everything before the colon is its cost (CR 602.1a),
/// paid as it is activated (602.2b, 601.2h): the card is in exile, `spare`
/// mana is left, the ability is on the stack and theirs, and there is no
/// token yet. `expected` is changed to that.
fn is_exiled_for_a_token(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, brink: ObjectId, card: ObjectId, cost: &[ManaSymbol], spare: u32) {
    let you = state.priority_player.expect("someone has priority");
    let pool = &mut state.players[usize::from(you.0)].mana_pool;
    assert!(pool.total() == 0);
    pool.add(ManaType::Colorless, spare);
    mana_for_symbols(state, you, cost);
    let ability = the_return_of(state, registry, brink, card).expect("the engine offers the ability");
    let depth = state.stack.len();
    play(state, registry, &ability);
    std::mem::forget(ability);
    assert!(state.stack.len() == depth + 1 && state.awaiting_action.is_none());
    assert!(matches!(&state.stack[depth], StackEntry::Ability { source_id, activator, .. } if *source_id == brink && *activator == you));
    expected.leaves_the_graveyard(card, you.0);
    expected.goes_to(card, Zone::Exile);
    expected.stack = depth + 1;
    expected.players[usize::from(you.0)].mana = spare;
    expected.priority = Some(you);
    assert!(the_same(&everything(state, registry), expected));
}

/// Back from the Brink on the battlefield under the player `by` names since
/// before this turn, in their main phase, and its card.
fn a_brink(by: u8) -> (CardRegistry, GameState, ObjectId) {
    let (registry, mut state, card) = board(Box::new(BackFromTheBrink));
    let brink = on_the_battlefield(&mut state, &registry, card, by);
    in_the_main_phase_of(&mut state, by);
    (registry, state, brink)
}

/// Back from the Brink, "Exile a creature card from your graveyard and pay
/// its mana cost: Create a token that's a copy of that card. Activate only as
/// a sorcery.", under the player `by` names, in whose graveyard is `card`,
/// any creature card with a mana cost, of the colours `colours`.
///
/// The mana of the card's mana cost pays for it and the card is exiled
/// ([`is_exiled_for_a_token`]). Each player passes and it resolves: there is
/// a token under that player, who owns it (CR 111.2), new there this turn,
/// with the name, the mana cost, the colours, the types, the abilities and
/// the size the card prints (707.2). The card stays in exile, and Back from
/// the Brink where it is.
fn back_from_the_brink_returns((card, colours, by): (Plain, &'static [Color], u8)) {
    let (mut registry, mut state, brink) = a_brink(by);
    let exiled = in_the_graveyard(&mut state, &mut registry, card, by);
    let mut expected = everything(&state, &registry);
    is_exiled_for_a_token(&mut state, &registry, &mut expected, brink, exiled, card.cost.expect("a mana cost"), 0);
    the_top_resolves(&mut state, &registry, &mut expected);
    let token = the_new_object(&state, &expected);
    is_a_token_as_printed(&state, &registry, token, (card.name, colours, what_it_prints(card)), PlayerId(by));
    expected.is_a_new_token(token, by, (card.power.expect("a creature"), card.toughness.expect("a creature")));
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// An artifact creature card, a 2/2 for {2}.
const AN_ARTIFACT_CREATURE_CARD: Plain = Plain { name: "Plain Artifact Creature", types: &[CardType::Artifact, CardType::Creature], ..A_CREATURE_CARD };

through_the_stack! {
    back_from_the_brink_exiles_a_creature_card_and_makes_a_copy_of_it: back_from_the_brink_returns((A_CREATURE_CARD, &[], 0));
    back_from_the_brink_of_the_second_player_exiles_a_creature_card_and_makes_a_copy_of_it: back_from_the_brink_returns((A_CREATURE_CARD, &[], 1));
    back_from_the_brink_makes_a_copy_with_the_colours_and_keywords_of_the_card: back_from_the_brink_returns((A_WINGED_CREATURE_CARD, &[Color::White, Color::Blue], 0));
    back_from_the_brink_of_the_second_player_makes_a_copy_with_the_colours_and_keywords_of_the_card: back_from_the_brink_returns((A_WINGED_CREATURE_CARD, &[Color::White, Color::Blue], 1));
    back_from_the_brink_makes_a_copy_of_an_artifact_creature_card: back_from_the_brink_returns((AN_ARTIFACT_CREATURE_CARD, &[], 0));
}

/// "Pay its mana cost": all of it and in its colours. The player `by` names
/// has `card` in their graveyard and Back from the Brink, and is offered the
/// ability with the mana of the card's mana cost in their pool. With `pool`
/// there and no more, which does not pay it, it is not offered, and activated
/// all the same nothing is exiled and nothing is paid (CR 107.4a, 602.2b,
/// 601.2h).
fn back_from_the_brink_is_not_paid_for_with((card, pool, by): (Plain, &'static [ManaSymbol], u8)) {
    let (mut registry, mut state, brink) = a_brink(by);
    let buried = in_the_graveyard(&mut state, &mut registry, card, by);
    let you = PlayerId(by);
    mana_for_symbols(&mut state, you, card.cost.expect("a mana cost"));
    let offered = the_return_of(&state, &registry, brink, buried).expect("the engine offers the ability");
    state.players[usize::from(by)].mana_pool.empty();
    mana_for_symbols(&mut state, you, pool);
    is_offered_to_return_exactly(&state, &registry, brink, &[]);
    is_not_returned(&mut state, &registry, brink, buried, &offered);
    std::mem::forget((registry, state, offered));
}

through_the_stack! {
    back_from_the_brink_is_not_activated_for_no_mana: back_from_the_brink_is_not_paid_for_with((A_CREATURE_CARD, &[], 0));
    back_from_the_brink_is_not_activated_for_one_mana_less_than_the_cards_cost: back_from_the_brink_is_not_paid_for_with((A_CREATURE_CARD, &[ManaSymbol::Generic(1)], 0));
    back_from_the_brink_is_not_activated_without_the_generic_mana_of_the_cards_cost: back_from_the_brink_is_not_paid_for_with((A_WINGED_CREATURE_CARD, &[WHITE, BLUE], 0));
    back_from_the_brink_is_not_activated_without_the_white_mana_of_the_cards_cost: back_from_the_brink_is_not_paid_for_with((A_WINGED_CREATURE_CARD, &[ManaSymbol::Generic(1), BLUE, BLUE], 0));
    back_from_the_brink_is_not_activated_without_the_blue_mana_of_the_cards_cost: back_from_the_brink_is_not_paid_for_with((A_WINGED_CREATURE_CARD, &[ManaSymbol::Generic(1), WHITE, WHITE], 1));
    back_from_the_brink_is_not_activated_for_as_much_mana_of_no_colour: back_from_the_brink_is_not_paid_for_with((A_WINGED_CREATURE_CARD, &[ManaSymbol::Generic(3)], 0));
}

/// "Exile a creature card from your graveyard": the player `by` names, with
/// Back from the Brink and mana of each colour, is offered it with each
/// creature card in their graveyard and with no other card: not the sorcery,
/// the artifact and the land card there, not a creature card in the other
/// player's graveyard, nor one in their own hand, library or exile, nor their
/// creature on the battlefield. Activated with one of those all the same,
/// nothing is done.
fn back_from_the_brink_exiles_only(by: u8) {
    let (mut registry, mut state, brink) = a_brink(by);
    let sorcery = in_the_graveyard(&mut state, &mut registry, A_SORCERY_CARD, by);
    let creature = in_the_graveyard(&mut state, &mut registry, A_CREATURE_CARD, by);
    let artifact = in_the_graveyard(&mut state, &mut registry, Permanent::Artifact.card(), by);
    let artifact_creature = in_the_graveyard(&mut state, &mut registry, AN_ARTIFACT_CREATURE_CARD, by);
    let land = in_the_graveyard(&mut state, &mut registry, Permanent::Land.card(), by);
    let a_human = Permanent::Human.card();
    let not = [
        sorcery, artifact, land,
        in_the_graveyard(&mut state, &mut registry, a_human, 1 - by),
        a_card_of(&mut state, &mut registry, a_human, by, Zone::Hand),
        a_card_of(&mut state, &mut registry, a_human, by, Zone::Exile),
        a_card_of(&mut state, &mut registry, a_human, by, Zone::Battlefield),
        a_card_of(&mut state, &mut registry, a_human, by, Zone::Library),
    ];
    state.players[usize::from(by)].library_order.push(not[7]);
    mana_for_symbols(&mut state, PlayerId(by), &[ManaSymbol::Generic(5), WHITE, BLUE, BLACK, GREEN]);
    is_offered_to_return_exactly(&state, &registry, brink, &[creature, artifact_creature]);
    let offered = the_return_of(&state, &registry, brink, creature).expect("the engine offers the ability");
    for card in not {
        is_not_returned(&mut state, &registry, brink, card, &offered);
    }
    std::mem::forget((registry, state, offered));
}

/// Two creature cards of one name in the graveyard of the player `by` names:
/// they are the same choice, the same cost and the same token, and it is
/// offered once. Activated for one of them and resolved, it is offered with
/// the other, and activated for that: both cards are in exile and there are
/// two tokens.
fn back_from_the_brink_returns_two_of_one_name(by: u8) {
    let (mut registry, mut state, brink) = a_brink(by);
    let cards = [in_the_graveyard(&mut state, &mut registry, A_CREATURE_CARD, by), in_the_graveyard(&mut state, &mut registry, A_CREATURE_CARD, by)];
    let cost = A_CREATURE_CARD.cost.expect("a mana cost");
    let mut expected = everything(&state, &registry);
    let mut left = 2;
    for _ in 0..2 {
        mana_for_symbols(&mut state, PlayerId(by), cost);
        assert!(super::abilities::abilities_offered(&state, &registry, brink) == 1);
        let mut first = None;
        for card in cards {
            let offered = the_return_of(&state, &registry, brink, card);
            if offered.is_some() {
                first = Some(card);
            }
            std::mem::forget(offered);
        }
        state.players[usize::from(by)].mana_pool.empty();
        is_exiled_for_a_token(&mut state, &registry, &mut expected, brink, first.expect("one of the two"), cost, 0);
        the_top_resolves(&mut state, &registry, &mut expected);
        let token = the_new_object(&state, &expected);
        expected.is_a_new_token(token, by, (2, 2));
        nothing_has_triggered(&state, &registry, &expected);
        left -= 1;
        assert!(state.objects_in_zone(Zone::Graveyard, PlayerId(by)).len() == left);
    }
    mana_for_symbols(&mut state, PlayerId(by), cost);
    is_offered_to_return_exactly(&state, &registry, brink, &[]);
    std::mem::forget((registry, state));
}

through_the_stack! {
    back_from_the_brink_exiles_a_creature_card_of_its_controllers_graveyard_and_no_other: back_from_the_brink_exiles_only(0);
    back_from_the_brink_of_the_second_player_exiles_a_creature_card_of_their_graveyard_and_no_other: back_from_the_brink_exiles_only(1);
    back_from_the_brink_returns_two_cards_of_one_name_one_after_the_other: back_from_the_brink_returns_two_of_one_name(0);
}

/// When Back from the Brink is tried in a row of [`back_from_the_brink_when`].
#[derive(Clone, Copy, PartialEq)]
enum When {
    /// In the second main phase of its controller's turn.
    InTheSecondMainPhase,
    /// In their upkeep.
    InTheUpkeep,
    /// In their beginning of combat step.
    InCombat,
    /// In their main phase with a spell of theirs on the stack.
    WithASpellOnTheStack,
    /// In the other player's main phase, that player having passed.
    InTheOtherPlayersTurn,
    /// In the other player's main phase, by the other player, who has a
    /// creature card in their graveyard and the mana of its cost.
    ByTheOtherPlayer,
}

/// "Activate only as a sorcery": "it means only that the player must have
/// priority, it must be during the main phase of their turn, and the stack
/// must be empty" (CR 307.5, 602.5d). Back from the Brink is the player `by`
/// names', a creature card in their graveyard and the mana of its cost in
/// their pool, and it is offered to them in their main phase, the first or
/// the second. In their upkeep, in combat, with a spell on the stack and in
/// the other player's turn it is not, and activated all the same nothing is
/// done. Nor is it the other player's to activate, with a card of their own:
/// only its controller may (602.2).
fn back_from_the_brink_when((when, by): (When, u8)) {
    let (mut registry, mut state, brink) = a_brink(by);
    let (you, other) = (PlayerId(by), PlayerId(1 - by));
    let cost = A_CREATURE_CARD.cost.expect("a mana cost");
    let card = in_the_graveyard(&mut state, &mut registry, A_CREATURE_CARD, by);
    let theirs = in_the_graveyard(&mut state, &mut registry, A_CREATURE_CARD, 1 - by);
    let instant = a_card_of(&mut state, &mut registry, AN_INSTANT_CARD, by, Zone::Hand);
    if when == When::InTheSecondMainPhase {
        state.step = Step::PostcombatMain;
    }
    mana_for_symbols(&mut state, you, cost);
    let offered = the_return_of(&state, &registry, brink, card).expect("the engine offers the ability");
    state.players[usize::from(by)].mana_pool.empty();
    match when {
        When::InTheSecondMainPhase => {
            let mut expected = everything(&state, &registry);
            is_exiled_for_a_token(&mut state, &registry, &mut expected, brink, card, cost, 0);
            the_top_resolves(&mut state, &registry, &mut expected);
            let token = the_new_object(&state, &expected);
            expected.is_a_new_token(token, by, (2, 2));
            nothing_has_triggered(&state, &registry, &expected);
            std::mem::forget((registry, state, offered));
            return;
        }
        When::InTheUpkeep => {
            state.step = Step::Upkeep;
        }
        When::InCombat => {
            state.step = Step::BeginCombat;
        }
        When::WithASpellOnTheStack => {
            mana_for_symbols(&mut state, you, AN_INSTANT_CARD.cost.expect("a mana cost"));
            casts(&mut state, &registry, instant, Vec::new());
            assert!(state.stack.len() == 1 && state.priority_player == Some(you));
        }
        When::InTheOtherPlayersTurn => {
            in_the_main_phase_of(&mut state, other.0);
            comes_to_have_priority(&mut state, &registry, you);
        }
        When::ByTheOtherPlayer => {
            in_the_main_phase_of(&mut state, other.0);
        }
    }
    let (who, whose) = if when == When::ByTheOtherPlayer { (other, theirs) } else { (you, card) };
    assert!(state.priority_player == Some(who));
    mana_for_symbols(&mut state, who, cost);
    is_offered_to_return_exactly(&state, &registry, brink, &[]);
    is_not_returned(&mut state, &registry, brink, whose, &offered);
    std::mem::forget((registry, state, offered));
}

through_the_stack! {
    back_from_the_brink_is_activated_in_the_second_main_phase: back_from_the_brink_when((When::InTheSecondMainPhase, 0));
    back_from_the_brink_is_not_activated_in_its_controllers_upkeep: back_from_the_brink_when((When::InTheUpkeep, 0));
    back_from_the_brink_is_not_activated_in_combat: back_from_the_brink_when((When::InCombat, 0));
    back_from_the_brink_is_not_activated_with_a_spell_on_the_stack: back_from_the_brink_when((When::WithASpellOnTheStack, 0));
    back_from_the_brink_is_not_activated_in_the_other_players_turn: back_from_the_brink_when((When::InTheOtherPlayersTurn, 0));
    back_from_the_brink_of_the_second_player_is_not_activated_in_the_firsts_turn: back_from_the_brink_when((When::InTheOtherPlayersTurn, 1));
    back_from_the_brink_is_not_activated_by_the_other_player: back_from_the_brink_when((When::ByTheOtherPlayer, 0));
    back_from_the_brink_of_the_second_player_is_not_activated_by_the_first: back_from_the_brink_when((When::ByTheOtherPlayer, 1));
}

/// "If the exiled creature card has {X} in its mana cost, X is considered to
/// be zero." (ruling of 2011-09-22; CR 107.3g). The card is Mikaeus, the
/// Lunarch, a legendary 0/0 for {X}{W} that "enters with X +1/+1 counters on
/// it", and its controller has the {W} and `spare` colourless mana more, any
/// at all: they pay {W}, are asked for no X, and keep the rest.
///
/// The token has no counter, X being 0 for it too. Beside Glorious Anthem,
/// "Creatures you control get +1/+1.", it is a 1/1; without, its toughness is
/// 0 and it is put into its owner's graveyard (704.5f), where it ceases to
/// exist (111.7).
fn back_from_the_brink_and_x((spare, anthem, by): (u32, bool, u8)) {
    let (mut registry, mut state, brink) = a_brink(by);
    let mikaeus = registry.the_card(Box::new(MikaeusTheLunarch));
    let exiled = a_buried_card(&mut state, &registry, mikaeus, by);
    if anthem {
        let card = registry.the_card(Box::new(GloriousAnthem));
        on_the_battlefield(&mut state, &registry, card, by);
    }
    let mut expected = everything(&state, &registry);
    is_exiled_for_a_token(&mut state, &registry, &mut expected, brink, exiled, &[WHITE], spare);
    the_top_resolves(&mut state, &registry, &mut expected);
    if anthem {
        let token = the_new_object(&state, &expected);
        let as_it_is_there = Printed {
            cost: oracle::cost("Mikaeus, the Lunarch"), legendary: true, subtypes: &["Human", "Cleric"], power: Some(1), toughness: Some(1),
            ..what_it_prints(A_CREATURE_CARD)
        };
        is_a_token_as_printed(&state, &registry, token, ("Mikaeus, the Lunarch", &[Color::White], as_it_is_there), PlayerId(by));
        expected.is_a_new_token(token, by, (0, 0));
        let seen = expected.of(token);
        (seen.power_now, seen.toughness_now) = (Some(1), Some(1));
    } else {
        expected.a_creature_died = true;
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// A creature card with no mana cost: "An ability can also have an unpayable
/// cost if its cost is based on the mana cost of an object with no mana
/// cost." (CR 118.6), and "Unpayable costs can't be paid." (601.2h). The
/// player `by` names has one in their graveyard, Back from the Brink and five
/// mana, and is not offered the ability with it, though they are with the
/// creature card beside it. Activated with it all the same, nothing is done.
fn back_from_the_brink_and_no_mana_cost(by: u8) {
    let (mut registry, mut state, brink) = a_brink(by);
    let costless = in_the_graveyard(&mut state, &mut registry, Plain { name: "Plain Creature of No Mana Cost", cost: None, ..A_CREATURE_CARD }, by);
    let beside = in_the_graveyard(&mut state, &mut registry, A_CREATURE_CARD, by);
    mana_for_symbols(&mut state, PlayerId(by), &[ManaSymbol::Generic(5)]);
    is_offered_to_return_exactly(&state, &registry, brink, &[beside]);
    let offered = the_return_of(&state, &registry, brink, beside).expect("the engine offers the ability");
    is_not_returned(&mut state, &registry, brink, costless, &offered);
    std::mem::forget((registry, state, offered));
}

through_the_stack! {
    back_from_the_brink_pays_nothing_for_the_x_of_a_card: back_from_the_brink_and_x((0, true, 0));
    back_from_the_brink_asks_for_no_x_with_three_mana_to_spare: back_from_the_brink_and_x((3, true, 0));
    back_from_the_brink_of_the_second_player_asks_for_no_x_with_three_mana_to_spare: back_from_the_brink_and_x((3, true, 1));
    back_from_the_brink_of_a_card_that_is_nothing_without_its_x_makes_a_token_that_dies: back_from_the_brink_and_x((0, false, 0));
    back_from_the_brink_does_not_exile_a_card_with_no_mana_cost: back_from_the_brink_and_no_mana_cost(0);
    back_from_the_brink_of_the_second_player_does_not_exile_a_card_with_no_mana_cost: back_from_the_brink_and_no_mana_cost(1);
}

/// "If you exile a double-faced creature card this way, you'll pay the mana
/// cost of the front face. The token will be a copy of the front face"
/// (ruling of 2011-09-22). The card is Villagers of Estwald, a green 2/3
/// Human Werewolf for {2}{G}, whose back face is Howlpack of Estwald, a 4/6
/// Werewolf with no mana cost: its controller pays {2}{G}, and the token is
/// Villagers of Estwald.
///
/// That ruling goes on "and it won't be able to transform", which the rules
/// have since made otherwise: the token of a double-faced card not on the
/// battlefield "is a double-faced token that has both a front face and a back
/// face" (CR 707.8a), and what is double-faced may transform (701.27a). No
/// spell is cast this turn. At the beginning of the next upkeep "if no spells
/// were cast last turn, transform this creature" triggers and resolves, and
/// the token is Howlpack of Estwald.
fn back_from_the_brink_of_a_double_faced_card(by: u8) {
    let (mut registry, mut state, brink) = a_brink(by);
    let villagers = registry.the_card(Box::new(VillagersOfEstwald));
    let exiled = a_buried_card(&mut state, &registry, villagers, by);
    state.is_first_turn = false;
    state.step = Step::PostcombatMain;
    let mut expected = everything(&state, &registry);
    is_exiled_for_a_token(&mut state, &registry, &mut expected, brink, exiled, oracle::cost("Villagers of Estwald"), 0);
    the_top_resolves(&mut state, &registry, &mut expected);
    let token = the_new_object(&state, &expected);
    is_a_token_as_printed(&state, &registry, token, ("Villagers of Estwald", &[Color::Green], oracle::printed("Villagers of Estwald")), PlayerId(by));
    expected.is_a_new_token(token, by, (2, 3));
    nothing_has_triggered(&state, &registry, &expected);

    all_pass(&mut state, &registry);
    assert!(state.step == Step::EndStep);
    play(&mut state, &registry, &Action::PassPriority);
    play(&mut state, &registry, &Action::PassPriority);
    to_the_next_decision(&mut state, &registry);
    assert!(state.step == Step::Upkeep && state.active_player == PlayerId(1 - by));
    its_trigger_is_on_the_stack(&state, token, None);
    all_pass(&mut state, &registry);
    let howlpack = oracle::printed("Howlpack of Estwald");
    has_what_is_printed(&state, &registry, token, howlpack);
    expected.turn += 1;
    expected.active = PlayerId(1 - by);
    expected.step = Step::Upkeep;
    expected.priority = Some(PlayerId(1 - by));
    let seen = expected.of(token);
    seen.transformed = true;
    (seen.power_now, seen.toughness_now) = (howlpack.power, howlpack.toughness);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// "Any "enters" abilities of the creature will trigger when the token
/// enters." (ruling of 2011-09-22). The card is Village Bell-Ringer, "When
/// this creature enters, untap all creatures you control.", and every
/// permanent on the battlefield but Back from the Brink is tapped. The
/// token's ability is on the stack, and as it resolves its controller's
/// creature untaps, an artifact of theirs and the other player's creature
/// staying tapped.
fn back_from_the_brink_of_a_bell_ringer(by: u8) {
    let (mut registry, mut state, brink) = a_brink(by);
    let ringer = registry.the_card(Box::new(VillageBellRinger));
    let exiled = a_buried_card(&mut state, &registry, ringer, by);
    let yours = a_permanent(&mut state, &mut registry, Permanent::Creature, (by, by));
    let artifact = a_permanent(&mut state, &mut registry, Permanent::Artifact, (by, by));
    let theirs = a_permanent(&mut state, &mut registry, Permanent::Creature, (1 - by, 1 - by));
    for id in [yours, artifact, theirs] {
        state.get_object_mut(id).expect("just created").tapped = true;
    }
    let mut expected = everything(&state, &registry);
    is_exiled_for_a_token(&mut state, &registry, &mut expected, brink, exiled, oracle::cost("Village Bell-Ringer"), 0);
    the_top_resolves(&mut state, &registry, &mut expected);
    let token = the_new_object(&state, &expected);
    is_a_token_as_printed(&state, &registry, token, ("Village Bell-Ringer", &[Color::White], oracle::printed("Village Bell-Ringer")), PlayerId(by));
    expected.is_a_new_token(token, by, (1, 4));
    its_trigger_waits(&state, &registry, token, &mut expected);
    all_pass(&mut state, &registry);
    expected.of(yours).tapped = false;
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// "Any "as [this creature] enters" or "[this creature] enters with"
/// abilities of the creature will also work." (ruling of 2011-09-22; CR
/// 614.1c-d). The token of Diregraf Ghoul, "This creature enters tapped.",
/// enters tapped. That of Unbreathing Horde, "This creature enters with a
/// +1/+1 counter on it for each other Zombie you control and each Zombie card
/// in your graveyard.", with one Zombie of its controller's on the
/// battlefield and two Zombie cards in their graveyard, enters with three:
/// the Horde's own card is in exile, and the other player's Zombie and Zombie
/// card are not counted.
fn back_from_the_brink_of_one_that_enters_otherwise((horde, by): (bool, u8)) {
    let (mut registry, mut state, brink) = a_brink(by);
    let (name, card) = if horde {
        ("Unbreathing Horde", registry.the_card(Box::new(UnbreathingHorde)))
    } else {
        ("Diregraf Ghoul", registry.the_card(Box::new(DiregrafGhoul)))
    };
    let exiled = a_buried_card(&mut state, &registry, card, by);
    if horde {
        let a_zombie = Permanent::Zombie.card();
        a_permanent(&mut state, &mut registry, Permanent::Zombie, (0, 0));
        a_permanent(&mut state, &mut registry, Permanent::Zombie, (1, 1));
        for whose in [by, by, 1 - by] {
            in_the_graveyard(&mut state, &mut registry, a_zombie, whose);
        }
    }
    let mut expected = everything(&state, &registry);
    is_exiled_for_a_token(&mut state, &registry, &mut expected, brink, exiled, oracle::cost(name), 0);
    the_top_resolves(&mut state, &registry, &mut expected);
    let token = the_new_object(&state, &expected);
    let printed = oracle::printed(name);
    let (its_name, its_colours) = (state.name_of(token, &registry), state.colors_of(token, &registry));
    assert!(its_name == name && its_colours == [Color::Black] && state.has_subtype(token, "Zombie", &registry));
    std::mem::forget((its_name, its_colours));
    let (power, toughness) = (printed.power.expect("a creature"), printed.toughness.expect("a creature"));
    expected.is_a_new_token(token, by, (power, toughness));
    let seen = expected.of(token);
    if horde {
        (seen.power_now, seen.toughness_now, seen.counters) = (Some(power + 3), Some(toughness + 3), 3);
        assert!(state.get_object(token).expect("still an object").counters.get(&crate::types::CounterType::PlusOnePlusOne) == Some(&3));
    } else {
        seen.tapped = true;
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// The card is Evil Twin, "You may have this creature enter as a copy of any
/// creature on the battlefield, except ...", an ability of the "as [this
/// creature] enters" kind, and so one that works (ruling of 2011-09-22; CR
/// 707.5, 614.1c). As the ability resolves its controller is asked, before
/// the token is there (614.12a), and offered each creature on the
/// battlefield and none. Entered as a copy of the other player's 2/6 it is
/// that; entered as itself it is a 0/0, which is put into its owner's
/// graveyard (704.5f) and ceases to exist there (111.7).
fn back_from_the_brink_of_an_evil_twin((copies, by): (bool, u8)) {
    let (mut registry, mut state, brink) = a_brink(by);
    let twins = registry.the_card(Box::new(EvilTwin));
    let exiled = a_buried_card(&mut state, &registry, twins, by);
    let yours = a_permanent(&mut state, &mut registry, Permanent::Monstrous, (by, by));
    let theirs = a_permanent(&mut state, &mut registry, Permanent::Stout, (1 - by, 1 - by));
    a_permanent(&mut state, &mut registry, Permanent::Artifact, (1 - by, 1 - by));
    let mut expected = everything(&state, &registry);
    is_exiled_for_a_token(&mut state, &registry, &mut expected, brink, exiled, oracle::cost("Evil Twin"), 0);
    play(&mut state, &registry, &Action::PassPriority);
    play(&mut state, &registry, &Action::PassPriority);
    to_the_next_decision(&mut state, &registry);
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTarget { options, optional, .. }, .. }) => {
            assert!(*player == PlayerId(by) && *optional);
            assert!(options.len() == 2 && options.contains(&Target::Object(yours)) && options.contains(&Target::Object(theirs)));
        }
        _ => panic!("the engine asks what the token enters as a copy of"),
    }
    let asked = everything(&state, &registry);
    assert!(asked.objects == expected.objects);
    let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(copies.then_some(Target::Object(theirs))) };
    play(&mut state, &registry, &answer);
    std::mem::forget(answer);
    to_the_next_decision(&mut state, &registry);
    if copies {
        let token = the_new_object(&state, &expected);
        let stout = Permanent::Stout.card();
        is_a_token_as_printed(&state, &registry, token, (stout.name, &[], what_it_prints(stout)), PlayerId(by));
        expected.is_a_new_token(token, by, (2, 6));
    } else {
        expected.a_creature_died = true;
    }
    expected.stack = 0;
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    back_from_the_brink_of_a_double_faced_card_makes_its_front_face_and_the_token_transforms: back_from_the_brink_of_a_double_faced_card(0);
    back_from_the_brink_of_the_second_player_of_a_double_faced_card_makes_its_front_face_and_the_token_transforms: back_from_the_brink_of_a_double_faced_card(1);
    back_from_the_brink_makes_a_token_whose_enters_ability_triggers: back_from_the_brink_of_a_bell_ringer(0);
    back_from_the_brink_of_the_second_player_makes_a_token_whose_enters_ability_triggers: back_from_the_brink_of_a_bell_ringer(1);
    back_from_the_brink_makes_a_token_that_enters_tapped: back_from_the_brink_of_one_that_enters_otherwise((false, 0));
    back_from_the_brink_makes_a_token_that_enters_with_counters: back_from_the_brink_of_one_that_enters_otherwise((true, 0));
    back_from_the_brink_of_the_second_player_makes_a_token_that_enters_with_counters: back_from_the_brink_of_one_that_enters_otherwise((true, 1));
    back_from_the_brink_makes_a_token_that_enters_as_a_copy: back_from_the_brink_of_an_evil_twin((true, 0));
    back_from_the_brink_of_the_second_player_makes_a_token_that_enters_as_a_copy: back_from_the_brink_of_an_evil_twin((true, 1));
    back_from_the_brink_makes_a_token_that_enters_as_a_copy_of_nothing_and_dies: back_from_the_brink_of_an_evil_twin((false, 0));
}

/// What stands beside Back from the Brink and speaks of casting.
#[derive(Clone, Copy, PartialEq)]
enum OfCasting {
    /// The card's own "As an additional cost to cast this spell, exile three
    /// creature cards from your graveyard.": Skaab Ruinator, with no other
    /// card there.
    AnAdditionalCost,
    /// Heartless Summoning, "Creature spells you cast cost {2} less to cast.
    /// Creatures you control get -1/-1.".
    HeartlessSummoning,
    /// Rooftop Storm, "You may pay {0} rather than pay the mana cost for
    /// Zombie creature spells you cast."
    RooftopStorm,
    /// Nevermore, which has named the card: "Spells with the chosen name
    /// can't be cast."
    Nevermore,
}

/// "Although you're paying the card's mana cost, you aren't casting that
/// card. Abilities that reduce the cost to cast a creature spell won't apply,
/// and additional costs to cast that creature can't be paid. Alternative
/// costs that affect what it costs to cast a creature spell, such as evoke,
/// can't." (ruling of 2011-09-22).
///
/// The player `by` names has Back from the Brink, `beside` it a permanent of
/// theirs that speaks of casting, and in their graveyard a Zombie creature
/// card alone: Walking Corpse, {1}{B}, or Skaab Ruinator, {1}{U}{U}. With the
/// mana its cost would be if it were being cast, for a {2} less or for {0},
/// they are not offered the ability, and activated all the same nothing is
/// done. With the mana of its mana cost they are, whatever can't be cast and
/// with no other card to exile, and the token is there; under Heartless
/// Summoning it is 1/1 less.
fn back_from_the_brink_casts_nothing((beside, by): (OfCasting, u8)) {
    let (mut registry, mut state, brink) = a_brink(by);
    let you = PlayerId(by);
    let (name, card): (&str, Box<dyn CardBehavior>) = if beside == OfCasting::AnAdditionalCost {
        ("Skaab Ruinator", Box::new(SkaabRuinator))
    } else {
        ("Walking Corpse", Box::new(WalkingCorpse))
    };
    let card = registry.the_card(card);
    let exiled = a_buried_card(&mut state, &registry, card, by);
    let short: Option<&[ManaSymbol]> = match beside {
        OfCasting::AnAdditionalCost => None,
        OfCasting::HeartlessSummoning => {
            let summoning = registry.the_card(Box::new(HeartlessSummoning));
            on_the_battlefield(&mut state, &registry, summoning, by);
            Some(&[BLACK])
        }
        OfCasting::RooftopStorm => {
            let storm = registry.the_card(Box::new(RooftopStorm));
            on_the_battlefield(&mut state, &registry, storm, by);
            Some(&[])
        }
        OfCasting::Nevermore => {
            let nevermore = registry.the_card(Box::new(Nevermore));
            a_nevermore_names(&mut state, &registry, nevermore, by, name);
            None
        }
    };
    let printed = oracle::printed(name);
    if let Some(short) = short {
        mana_for_symbols(&mut state, you, printed.cost);
        let offered = the_return_of(&state, &registry, brink, exiled).expect("the engine offers the ability");
        state.players[usize::from(by)].mana_pool.empty();
        mana_for_symbols(&mut state, you, short);
        is_offered_to_return_exactly(&state, &registry, brink, &[]);
        is_not_returned(&mut state, &registry, brink, exiled, &offered);
        state.players[usize::from(by)].mana_pool.empty();
        std::mem::forget(offered);
    }
    let mut expected = everything(&state, &registry);
    is_exiled_for_a_token(&mut state, &registry, &mut expected, brink, exiled, printed.cost, 0);
    the_top_resolves(&mut state, &registry, &mut expected);
    let token = the_new_object(&state, &expected);
    let (power, toughness) = (printed.power.expect("a creature"), printed.toughness.expect("a creature"));
    let less = i32::from(beside == OfCasting::HeartlessSummoning);
    let there = Printed { power: Some(power - less), toughness: Some(toughness - less), ..printed };
    let colour = if beside == OfCasting::AnAdditionalCost { Color::Blue } else { Color::Black };
    is_a_token_as_printed(&state, &registry, token, (name, &[colour], there), you);
    expected.is_a_new_token(token, by, (power, toughness));
    let seen = expected.of(token);
    (seen.power_now, seen.toughness_now) = (there.power, there.toughness);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// The player `by` names activates Back from the Brink, and the other player
/// destroys it with Naturalize in response, the ability on the stack: "Once
/// activated or triggered, an ability exists on the stack independently of
/// its source. Destruction or removal of the source after that time won't
/// affect the ability." (CR 113.7a). It resolves with Back from the Brink in
/// its owner's graveyard, and there is a token of the card exiled for it,
/// under the player who activated it (602.2a).
fn back_from_the_brink_is_destroyed_in_response(by: u8) {
    let (mut registry, mut state, brink) = a_brink(by);
    let other = 1 - by;
    let exiled = in_the_graveyard(&mut state, &mut registry, A_CREATURE_CARD, by);
    let naturalize = a_naturalize(&mut state, &mut registry, other);
    let mut expected = everything(&state, &registry);
    is_exiled_for_a_token(&mut state, &registry, &mut expected, brink, exiled, A_CREATURE_CARD.cost.expect("a mana cost"), 0);
    comes_to_have_priority(&mut state, &registry, PlayerId(other));
    mana_for_symbols(&mut state, PlayerId(other), oracle::cost("Naturalize"));
    casts(&mut state, &registry, naturalize, vec![Target::Object(brink)]);
    all_pass(&mut state, &registry);
    expected.is_buried(brink, by);
    expected.has_resolved(naturalize, Cast { by: other, flashback: false }, PlayerId(by));
    expected.stack = 1;
    assert!(the_same(&everything(&state, &registry), &expected));
    the_top_resolves(&mut state, &registry, &mut expected);
    let token = the_new_object(&state, &expected);
    is_a_token_as_printed(&state, &registry, token, (A_CREATURE_CARD.name, &[], what_it_prints(A_CREATURE_CARD)), PlayerId(by));
    expected.is_a_new_token(token, by, (2, 2));
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    back_from_the_brink_does_not_ask_for_the_additional_cost_of_the_card: back_from_the_brink_casts_nothing((OfCasting::AnAdditionalCost, 0));
    back_from_the_brink_is_not_made_cheaper_by_heartless_summoning: back_from_the_brink_casts_nothing((OfCasting::HeartlessSummoning, 0));
    back_from_the_brink_is_not_paid_for_with_nothing_beside_rooftop_storm: back_from_the_brink_casts_nothing((OfCasting::RooftopStorm, 0));
    back_from_the_brink_of_the_second_player_is_not_paid_for_with_nothing_beside_rooftop_storm: back_from_the_brink_casts_nothing((OfCasting::RooftopStorm, 1));
    back_from_the_brink_returns_the_card_nevermore_has_named: back_from_the_brink_casts_nothing((OfCasting::Nevermore, 0));
    back_from_the_brink_destroyed_in_response_makes_the_token_all_the_same: back_from_the_brink_is_destroyed_in_response(0);
    back_from_the_brink_of_the_second_player_destroyed_in_response_makes_the_token_all_the_same: back_from_the_brink_is_destroyed_in_response(1);
}
