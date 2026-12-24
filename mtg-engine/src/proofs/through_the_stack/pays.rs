//! Activated abilities and what pays for them: a mana ability that costs
//! mana, a cost with {X}, a card exiled from a graveyard or two creatures
//! tapped to pay, and what each ability then does. Every row takes the
//! ability from what the engine offers the player it is asking, with the
//! mana of the cost the Oracle prints for it in their pool
//! (`oracle::ability_cost`), plays it through the engine's own loop and
//! has each player pass until it resolves; what the engine asks on the
//! way is answered through the loop too. No row puts an ability on the
//! stack, moves a card or resolves anything itself.
//! `scripts/kani/claims.tsv` has each row against the lines it is of.

use super::abilities::{abilities_offered, comes_to_have_priority, has_priority_in_a_main_phase_of, is_activated, is_aimed_only_at, is_not_activated};
use super::abilities::{the_ability, the_top_resolves, Refused};
use super::combat::{a_creature_of, are_declared_blockers, at_the_beginning_of_combat_of, is_declared_an_attacker, is_declared_to_block, A_BARRIER, A_GIANT};
use super::dies::are_new_tokens;
use super::enters::{a_basic_land, a_creature_dies, in_the_graveyard, Basic, A_CREATURE, A_STOUT_CREATURE};
use super::lords::{an_olivia, is_named, is_taken, the_activation};
use super::rules::{the_damage_is_divided, the_step_ends};
use super::sacrifices::is_sacrificed_for;
use super::steps::{answers_whether, before_the_turn_of, nothing_has_triggered, on_the_battlefield, the_upkeep_begins};
use super::*;
use crate::actions::ResolvedChoice;
use crate::cards::doom_blade::DoomBlade;
use crate::cards::isd::{elder_of_laurels::ElderOfLaurels, ghost_quarter::GhostQuarter, kessig_wolf_run::KessigWolfRun};
use crate::cards::isd::{heretics_punishment::HereticsPunishment, ludevics_test_subject::LudevicsTestSubject};
use crate::cards::isd::{mindshrieker::Mindshrieker, moorland_haunt::MoorlandHaunt};
use crate::cards::isd::{skirsdag_high_priest::SkirsdagHighPriest, victim_of_night::VictimOfNight};
use crate::cards::isd::{midnight_haunting::MidnightHaunting, shimmering_grotto::ShimmeringGrotto, witchbane_orb::WitchbaneOrb};
use crate::state::{AwaitingAction, ResolutionChoiceKind, StackEntry};

/// The six types of mana (CR 106.1b): the five colours (105.1: "There are
/// five colors in the Magic game: white, blue, black, red, and green.")
/// and colourless.
const MANA: [ManaType; 6] = [ManaType::White, ManaType::Blue, ManaType::Black, ManaType::Red, ManaType::Green, ManaType::Colorless];

/// The mana ability of Shimmering Grotto that adds one mana of the type
/// `kind`, as a seat names it: the engine numbers "{T}: Add {C}." none,
/// and has "{1}, {T}: Add one mana of any color." as five, one for each
/// colour, numbered from one in the order the rules list them (CR 105.1).
/// That the number is the mana the row says is what the row shows of it.
fn the_grotto_for(grotto: ObjectId, kind: ManaType) -> Action {
    let ability_index = match kind {
        ManaType::White => 1,
        ManaType::Blue => 2,
        ManaType::Black => 3,
        ManaType::Red => 4,
        ManaType::Green => 5,
        _ => 0,
    };
    Action::ActivateManaAbility { object_id: grotto, ability_index }
}

/// The mana abilities of `grotto` the engine offers the player it is
/// asking are the ones for the mana in `kinds`, each offered once, and no
/// other of it.
fn the_grotto_is_offered_for(state: &GameState, registry: &CardRegistry, grotto: ObjectId, kinds: &[ManaType]) {
    let legal = crate::engine::legal_actions(state, registry);
    let mut offered = 0;
    for action in &legal.actions {
        if matches!(action, Action::ActivateManaAbility { object_id, .. } if *object_id == grotto) {
            offered += 1;
        }
    }
    assert!(offered == kinds.len());
    for kind in kinds {
        let one = the_grotto_for(grotto, *kind);
        assert!(legal.actions.iter().filter(|action| **action == one).count() == 1);
    }
    std::mem::forget(legal);
}

/// The pool of the player `whose` names is one mana of each of `kinds`
/// and nothing else.
fn the_pool_is(state: &GameState, whose: u8, kinds: &[ManaType]) {
    let pool = &state.players[usize::from(whose)].mana_pool;
    let mut total = 0;
    for kind in MANA {
        let n = u32::try_from(kinds.iter().filter(|k| **k == kind).count()).expect("a few");
        assert!(pool.get(kind) == n);
        total += n;
    }
    assert!(pool.total() == total);
}

/// When a row of [`shimmering_grotto`] taps it.
#[derive(Clone, Copy, PartialEq)]
enum Tapped {
    InTheirMainPhase,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// With the other player's sorcery on the stack.
    WithASpellOnTheStack,
    /// In the main phase its controller plays it from their hand in.
    TheTurnItIsPlayed,
}

/// Shimmering Grotto, "{T}: Add {C}." and "{1}, {T}: Add one mana of any
/// color.", of the player `whose` names, who has priority and holds an
/// instant card they could cast with a mana ([`taps_for`] says why). In
/// their pool is the one mana `there` names, or none.
///
/// With no mana there the engine offers them the first ability and no
/// other: the {1} of the second cannot be paid (CR 118.3), and the
/// Grotto's own mana does not pay for it. With a mana, of whatever type
/// (107.4b: "Generic mana in costs can be paid with any type of mana."),
/// it offers the first and the second for each of the five colours
/// ([`the_grotto_is_offered_for`]).
///
/// They tap it for `kind`. For {C}, the Grotto is tapped and their pool
/// has that and what was there. For a colour, it is tapped, the one mana
/// is spent (118.3a), and their pool is one mana of that colour. Neither
/// went on the stack and priority is still theirs (605.3b: "An activated
/// mana ability doesn't go on the stack, so it can't be targeted,
/// countered, or otherwise responded to. Rather, it resolves immediately
/// after it is activated."); and nothing else of the game has changed. So
/// in either player's turn, with a spell on the stack (605.3a), and the
/// turn it is played: it is a land and no creature, and 302.6 is not of
/// it.
///
/// Then it is tapped, and has no more mana: neither ability is offered,
/// though the mana in their pool would pay the {1}, and played all the
/// same neither does anything.
fn shimmering_grotto((kind, there, when, whose): (ManaType, Option<ManaType>, Tapped, u8)) {
    let (mut registry, mut state, card) = board(Box::new(ShimmeringGrotto));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let played = when == Tapped::TheTurnItIsPlayed;
    let grotto = state.create_card(card, you, if played { Zone::Hand } else { Zone::Battlefield }, &registry);
    a_card_of(&mut state, &mut registry, AN_INSTANT_CARD, whose, Zone::Hand);
    match when {
        Tapped::InTheirMainPhase => has_priority_in_a_main_phase_of(&mut state, &registry, you, whose),
        Tapped::InTheOtherPlayersTurn => has_priority_in_a_main_phase_of(&mut state, &registry, you, other),
        Tapped::WithASpellOnTheStack => {
            let sorcery = a_card_of(&mut state, &mut registry, A_SORCERY_CARD, other, Zone::Hand);
            mana_for_symbols(&mut state, PlayerId(other), TWO);
            has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(other), other);
            casts(&mut state, &registry, sorcery, vec![]);
            play(&mut state, &registry, &Action::PassPriority);
            assert!(state.priority_player == Some(you) && state.stack.len() == 1);
        }
        Tapped::TheTurnItIsPlayed => {
            has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
            play(&mut state, &registry, &Action::PlayLand { object_id: grotto });
            assert!(state.get_object(grotto).expect("an object").zone == Zone::Battlefield);
        }
    }
    if let Some(mana) = there {
        state.players[usize::from(whose)].mana_pool.add(mana, 1);
        the_grotto_is_offered_for(&state, &registry, grotto, &MANA);
    } else {
        the_grotto_is_offered_for(&state, &registry, grotto, &[ManaType::Colorless]);
    }
    let mut expected = everything(&state, &registry);

    play(&mut state, &registry, &the_grotto_for(grotto, kind));

    expected.of(grotto).tapped = true;
    match there {
        Some(mana) if kind == ManaType::Colorless => {
            expected.players[usize::from(whose)].mana = 2;
            the_pool_is(&state, whose, &[mana, ManaType::Colorless]);
        }
        _ => {
            expected.players[usize::from(whose)].mana = 1;
            the_pool_is(&state, whose, &[kind]);
        }
    }
    assert!(state.awaiting_action.is_none() && state.priority_player == Some(you));
    assert!(the_same(&everything(&state, &registry), &expected));

    the_grotto_is_offered_for(&state, &registry, grotto, &[]);
    for again in [ManaType::Colorless, ManaType::Green] {
        play(&mut state, &registry, &the_grotto_for(grotto, again));
        assert!(state.awaiting_action.is_none() && the_same(&everything(&state, &registry), &expected));
    }
    std::mem::forget((registry, state));
}

/// Why a row of [`shimmering_grotto_is_not_tapped`] has no mana of it.
#[derive(Clone, Copy, PartialEq)]
enum NoMana {
    /// Its controller has no mana to pay the {1} with.
    WithNoneToPay,
    /// It is tapped, and there is a mana to pay with.
    WhenTapped,
    /// The player with priority and a mana does not control it.
    ByTheOtherPlayer,
}

/// Shimmering Grotto under the player `whose` names, in their main
/// phase. Its controller having no mana, none of the five colours is
/// offered, and played all the same none is made and the Grotto is not
/// tapped: a cost is paid in full or not at all (CR 118.3, 602.2b,
/// 601.2h: "Partial payments are not allowed. Unpayable costs can't be
/// paid."). Tapped, with a mana in their pool, none of the six is offered
/// and none is made, "a permanent that's already tapped can't be tapped to
/// pay a cost" (118.3). And the other player, with priority and a mana, is
/// offered none of it and makes none with it (602.2: "Only an object's
/// controller (or its owner, if it doesn't have a controller) can activate
/// its activated ability"). The whole game is as it was each time.
fn shimmering_grotto_is_not_tapped((why, whose): (NoMana, u8)) {
    let (mut registry, mut state, card) = board(Box::new(ShimmeringGrotto));
    let by = if why == NoMana::ByTheOtherPlayer { 1 - whose } else { whose };
    let grotto = state.create_card(card, PlayerId(whose), Zone::Battlefield, &registry);
    a_card_of(&mut state, &mut registry, AN_INSTANT_CARD, by, Zone::Hand);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(by), whose);
    if why == NoMana::WithNoneToPay {
        the_grotto_is_offered_for(&state, &registry, grotto, &[ManaType::Colorless]);
    } else {
        state.players[usize::from(by)].mana_pool.add(ManaType::Colorless, 1);
        state.get_object_mut(grotto).expect("just created").tapped = why == NoMana::WhenTapped;
        the_grotto_is_offered_for(&state, &registry, grotto, &[]);
    }
    let before = everything(&state, &registry);
    for kind in MANA {
        if why == NoMana::WithNoneToPay && kind == ManaType::Colorless {
            continue;
        }
        play(&mut state, &registry, &the_grotto_for(grotto, kind));
        assert!(state.awaiting_action.is_none() && the_same(&everything(&state, &registry), &before));
    }
    std::mem::forget((registry, state));
}

/// Doom Blade, {1}{B}, cast at a creature of the other player's by the
/// player `whose` names, who has Shimmering Grotto, no other source of
/// mana and `there` mana of no colour in their pool. A player may
/// activate a mana ability while they are "casting a spell" that
/// "requires a mana payment" (CR 605.3a, 601.2g).
///
/// With two mana the engine offers the cast with the Grotto tapped for
/// it, and played, the Blade is on the stack, the Grotto is tapped and
/// nothing is left in their pool: one of the two went through the Grotto
/// for the {B} and the other paid the {1}. Resolved, the creature is
/// destroyed.
///
/// With one mana there is not enough: the Grotto adds one for the one it
/// takes, or one for none and no {B}, and is tapped for one of the two.
/// The engine does not offer the cast; and the cast played all the same,
/// with the Grotto named to be tapped for {B}, or for {C} and then for
/// {B}, is refused and nothing of it is done.
fn shimmering_grotto_pays_for_doom_blade((there, whose): (u32, u8)) {
    let (mut registry, mut state, card) = board(Box::new(DoomBlade));
    let you = PlayerId(whose);
    let grottos = registry.the_card(Box::new(ShimmeringGrotto));
    let grotto = state.create_card(grottos, you, Zone::Battlefield, &registry);
    let creature = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    let blade = state.create_card(card, you, Zone::Hand, &registry);
    state.players[usize::from(whose)].mana_pool.add(ManaType::Colorless, there);
    has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
    let legal = crate::engine::legal_actions(&state, &registry);
    let mut offered = None;
    for action in &legal.actions {
        if let Action::CastSpell { object_id, targets, .. } = action {
            if *object_id == blade && targets.len() == 1 && targets[0] == Target::Object(creature) {
                offered = Some(action.clone());
            }
        }
    }
    std::mem::forget(legal);
    if there < 2 {
        assert!(offered.is_none());
        for taps in [&[(grotto, 3)][..], &[(grotto, 0), (grotto, 3)][..]] {
            let mut cast = the_cast(&state, &registry, blade, vec![Target::Object(creature)]);
            let Action::CastSpell { tap_plan, .. } = &mut cast else { panic!("a cast") };
            tap_plan.extend_from_slice(taps);
            cast_is_refused_as(&mut state, &registry, cast);
        }
    } else {
        let cast = offered.expect("the engine offers the cast");
        assert!(matches!(&cast, Action::CastSpell { tap_plan, .. } if tap_plan.len() == 1 && tap_plan[0].0 == grotto));
        let mut expected = everything(&state, &registry);
        play(&mut state, &registry, &cast);
        std::mem::forget(cast);
        expected.of(grotto).tapped = true;
        expected.of(blade).zone = Zone::Stack;
        expected.players[usize::from(whose)].mana = 0;
        expected.stack = 1;
        assert!(state.awaiting_action.is_none() && the_same(&everything(&state, &registry), &expected));
        all_pass(&mut state, &registry);
        expected.stack = 0;
        expected.is_buried(creature, 1 - whose);
        expected.a_creature_died = true;
        expected.has_resolved(blade, Cast { by: whose, flashback: false }, you);
        assert!(state.awaiting_action.is_none() && the_same(&everything(&state, &registry), &expected));
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    shimmering_grotto_adds_colorless_with_no_mana_there: shimmering_grotto((ManaType::Colorless, None, Tapped::InTheirMainPhase, 0));
    shimmering_grotto_of_the_second_player_adds_colorless: shimmering_grotto((ManaType::Colorless, None, Tapped::InTheirMainPhase, 1));
    shimmering_grotto_adds_colorless_and_leaves_the_mana_there: shimmering_grotto((ManaType::Colorless, Some(ManaType::Red), Tapped::InTheirMainPhase, 0));
    shimmering_grotto_adds_colorless_in_the_other_players_turn: shimmering_grotto((ManaType::Colorless, None, Tapped::InTheOtherPlayersTurn, 0));
    shimmering_grotto_adds_colorless_with_a_spell_on_the_stack: shimmering_grotto((ManaType::Colorless, None, Tapped::WithASpellOnTheStack, 1));
    shimmering_grotto_adds_colorless_the_turn_it_is_played: shimmering_grotto((ManaType::Colorless, None, Tapped::TheTurnItIsPlayed, 0));
    shimmering_grotto_adds_white_for_one_mana: shimmering_grotto((ManaType::White, Some(ManaType::Colorless), Tapped::InTheirMainPhase, 0));
    shimmering_grotto_adds_blue_for_one_mana: shimmering_grotto((ManaType::Blue, Some(ManaType::Colorless), Tapped::InTheirMainPhase, 0));
    shimmering_grotto_adds_black_for_one_mana: shimmering_grotto((ManaType::Black, Some(ManaType::Colorless), Tapped::InTheirMainPhase, 0));
    shimmering_grotto_adds_red_for_one_mana: shimmering_grotto((ManaType::Red, Some(ManaType::Colorless), Tapped::InTheirMainPhase, 0));
    shimmering_grotto_adds_green_for_one_mana: shimmering_grotto((ManaType::Green, Some(ManaType::Colorless), Tapped::InTheirMainPhase, 0));
    shimmering_grotto_of_the_second_player_adds_white_for_one_mana: shimmering_grotto((ManaType::White, Some(ManaType::Colorless), Tapped::InTheirMainPhase, 1));
    shimmering_grotto_of_the_second_player_adds_green_for_one_mana: shimmering_grotto((ManaType::Green, Some(ManaType::Colorless), Tapped::InTheirMainPhase, 1));
    shimmering_grotto_adds_red_for_one_blue_mana: shimmering_grotto((ManaType::Red, Some(ManaType::Blue), Tapped::InTheirMainPhase, 0));
    shimmering_grotto_adds_black_for_one_black_mana: shimmering_grotto((ManaType::Black, Some(ManaType::Black), Tapped::InTheirMainPhase, 0));
    shimmering_grotto_adds_blue_for_one_mana_in_the_other_players_turn: shimmering_grotto((ManaType::Blue, Some(ManaType::White), Tapped::InTheOtherPlayersTurn, 0));
    shimmering_grotto_adds_white_for_one_mana_with_a_spell_on_the_stack: shimmering_grotto((ManaType::White, Some(ManaType::Green), Tapped::WithASpellOnTheStack, 0));
    shimmering_grotto_adds_black_for_one_mana_the_turn_it_is_played: shimmering_grotto((ManaType::Black, Some(ManaType::Colorless), Tapped::TheTurnItIsPlayed, 1));
    shimmering_grotto_adds_no_colour_with_no_mana_to_pay: shimmering_grotto_is_not_tapped((NoMana::WithNoneToPay, 0));
    shimmering_grotto_of_the_second_player_adds_no_colour_with_no_mana_to_pay: shimmering_grotto_is_not_tapped((NoMana::WithNoneToPay, 1));
    shimmering_grotto_tapped_adds_neither_colorless_nor_a_colour: shimmering_grotto_is_not_tapped((NoMana::WhenTapped, 0));
    shimmering_grotto_adds_nothing_for_the_other_player: shimmering_grotto_is_not_tapped((NoMana::ByTheOtherPlayer, 0));
    shimmering_grotto_pays_the_black_of_doom_blade_as_it_is_cast: shimmering_grotto_pays_for_doom_blade((2, 0));
    shimmering_grotto_of_the_second_player_pays_the_black_of_doom_blade_as_it_is_cast: shimmering_grotto_pays_for_doom_blade((2, 1));
    shimmering_grotto_and_one_mana_are_not_two_mana_for_doom_blade: shimmering_grotto_pays_for_doom_blade((1, 0));
}

/// The player `by` names answers what is on the stack with `answer`, a
/// card in their hand named `name`, cast for the cost the Oracle prints
/// for it, at `target` if it has one: if the other player has priority, they pass
/// (CR 117.3d); the answer is cast, each player passes, and it resolves,
/// the stack under it as it was. `expected` is changed to that: the
/// creature `dies` names, if the answer destroys one, is in its owner's
/// graveyard, the answer is in its own after it (608.2n), and priority is
/// the active player's. What else it did is the row's to say.
fn is_answered_by(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, by: u8, (answer, name): (ObjectId, &str), target: Option<ObjectId>, dies: Option<ObjectId>) {
    let (you, depth) = (PlayerId(by), state.stack.len());
    comes_to_have_priority(state, registry, you);
    assert!(state.players[usize::from(by)].mana_pool.total() == 0);
    mana_for_symbols(state, you, oracle::cost(name));
    let at = match target {
        Some(target) => vec![Target::Object(target)],
        None => Vec::new(),
    };
    casts(state, registry, answer, at);
    all_pass(state, registry);
    assert!(state.stack.len() == depth && state.awaiting_action.is_none());
    if let Some(creature) = dies {
        let owner = expected.of(creature).owner;
        expected.is_buried(creature, owner.0);
        expected.a_creature_died = true;
    }
    expected.has_resolved(answer, Cast { by, flashback: false }, state.active_player);
}

/// A card of the player `whose` names in their hand, to answer with.
fn an_answer_of(state: &mut GameState, registry: &mut CardRegistry, card: Box<dyn CardBehavior>, whose: u8) -> ObjectId {
    let card = registry.the_card(card);
    state.create_card(card, PlayerId(whose), Zone::Hand, registry)
}

/// Ghost Quarter under the player `whose` names, and a card that is no
/// land in the library of the other, whose land it will be aimed at.
fn a_quarter(state: &mut GameState, registry: &mut CardRegistry, whose: u8) -> ObjectId {
    let quarters = registry.the_card(Box::new(GhostQuarter));
    a_library(state, registry, 1 - whose, 1);
    on_the_battlefield(state, registry, quarters, whose)
}

/// The land `land` is destroyed with its ability on the stack: the other
/// player sacrifices Ghost Quarter ("{T}, Sacrifice this land: Destroy
/// target land. Its controller may search their library for a basic land
/// card, put it onto the battlefield, then shuffle.") at it, that
/// resolves, and the land's controller does not search. `expected` is
/// changed to that: both lands are in their owners' graveyards.
fn is_quartered(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, quarter: ObjectId, land: ObjectId) {
    let of = state.get_object(quarter).expect("an object").controller;
    let (owner, searcher) = state.get_object(land).map(|o| (o.owner, o.controller)).expect("an object");
    comes_to_have_priority(state, registry, of);
    is_sacrificed_for(state, registry, expected, quarter, ("Ghost Quarter", 1), Some(Target::Object(land)));
    the_top_resolves(state, registry, expected);
    expected.is_buried(land, owner.0);
    answers_whether(state, registry, quarter, searcher.0, false, expected);
    assert!(state.awaiting_action.is_none() && the_same(&everything(state, registry), expected));
}

/// The keywords of the permanent `id` are those in `keywords` and no
/// other of the engine's.
fn has_only(state: &GameState, registry: &CardRegistry, id: ObjectId, keywords: &[Keyword]) {
    for k in Keyword::ALL {
        assert!(state.has_keyword(id, k, registry) == keywords.contains(&k));
    }
}

/// `expected` with so much more power and toughness on the permanent
/// `id`, for a time: an effect of the layers (CR 613.4c), what it has of
/// its own unchanged.
fn gets(expected: &mut Everything, id: ObjectId, (power, toughness): (i32, i32)) {
    let seen = expected.of(id);
    seen.power_now = seen.power_now.map(|p| p + power);
    seen.toughness_now = seen.toughness_now.map(|t| t + toughness);
}

/// Every effect until end of turn there was on the board has ended, and
/// the engine keeps none (CR 514.2).
fn no_effect_lasts(state: &GameState, expected: &mut Everything) {
    assert!(state.until_end_of_turn.is_empty());
    expected.effects_until_end_of_turn = 0;
}

/// The player with priority, their pool empty, is offered the `n`th
/// activated ability the Oracle prints for the card named `name`, an
/// ability of `source`, at `target` if it has a target, for the mana of
/// its printed cost; and with the mana in `mana` in their pool in its
/// place is not. Answered with it all the same the engine plays nothing
/// (CR 602.2b, 601.2h), and the whole game is as it was.
fn is_not_paid_for_with(state: &mut GameState, registry: &CardRegistry, source: ObjectId, (name, n): (&str, usize), target: Option<Target>, mana: &[ManaType]) {
    let you = state.priority_player.expect("someone has priority");
    assert!(state.players[usize::from(you.0)].mana_pool.total() == 0);
    mana_for_symbols(state, you, oracle::ability_cost(name, n));
    let ability = the_ability(state, registry, source, target.as_ref()).expect("the engine offers the ability");
    let pool = &mut state.players[usize::from(you.0)].mana_pool;
    pool.empty();
    for kind in mana {
        pool.add(*kind, 1);
    }
    assert!(abilities_offered(state, registry, source) == 0);
    let before = everything(state, registry);
    play(state, registry, &ability);
    assert!(state.awaiting_action.is_none() && the_same(&everything(state, registry), &before));
    std::mem::forget((ability, target));
}

/// Kessig Wolf Run's second ability, the name of its card and which of
/// the abilities the Oracle prints for it that is.
const RUNS: (&str, usize) = ("Kessig Wolf Run", 1);

/// The engine asks the player with priority for the X of an ability of
/// `source` they have begun to activate: any amount to `most`, the mana
/// they have beside the rest of its cost (CR 107.3a, 602.2b, 601.2b).
/// Nothing is paid and nothing is on the stack for it yet: the whole game
/// is `before`, but for the question.
fn is_asked_for_the_x_of(state: &GameState, registry: &CardRegistry, source: ObjectId, most: u32, before: &Everything) {
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, source: of, choice: ResolutionChoiceKind::ChooseXFunding { options, source_id, is_ability, .. } }) => {
            assert!(Some(*player) == state.priority_player && *of == source && *source_id == source && *is_ability);
            assert!(options.max_announceable_x() == most);
        }
        _ => panic!("the engine asks for X"),
    }
    assert!(the_same(&everything(state, registry), &Everything { asked: true, ..*before }));
}

/// The player with priority, their pool empty, is given the {R}{G} of
/// Kessig Wolf Run's ability and `most` colourless mana beside it, is
/// offered the ability of `run` at `target`, and plays it. With no mana
/// beside the {R}{G}, and no land beside the Run that would tap for one,
/// X is 0 and nothing is asked; with some they are asked for X, up to
/// `most` and the `lands` that would each tap for one more
/// ([`is_asked_for_the_x_of`]), and answer `x`, of the mana there is.
///
/// Then the ability is on the stack, of that source, that target and
/// theirs (CR 602.2a); the Run is tapped; {R}{G} and X mana are spent,
/// and what is left in their pool is the mana X did not take; and they
/// have priority. `expected` is changed to that, and the whole game is as
/// it says: nothing of the ability has happened yet.
fn is_run_for(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, run: ObjectId, target: ObjectId, (x, most, lands): (u32, u32, u32)) {
    let you = state.priority_player.expect("someone has priority");
    let (at, depth) = (usize::from(you.0), state.stack.len());
    assert!(state.players[at].mana_pool.total() == 0);
    mana_for_symbols(state, you, oracle::ability_cost(RUNS.0, RUNS.1));
    state.players[at].mana_pool.add(ManaType::Colorless, most);
    let ability = the_ability(state, registry, run, Some(&Target::Object(target))).expect("the engine offers the ability");
    let before = everything(state, registry);
    play(state, registry, &ability);
    if most + lands > 0 {
        is_asked_for_the_x_of(state, registry, run, most + lands, &before);
        let answer = x_as(x, ManaType::Colorless);
        play(state, registry, &answer);
        std::mem::forget(answer);
    }
    is_on_the_stack_for_x(state, expected, (run, target), you, depth);
    expected.players[at].mana = most - x;
    assert!(state.players[at].mana_pool.get(ManaType::Colorless) == most - x);
    assert!(the_same(&everything(state, registry), expected));
    std::mem::forget(ability);
}

/// The ability of `run` at `target` is on the stack above the `depth`
/// that was there, the activation of `you`, who has priority. `expected`
/// is changed to that and to the Run being tapped.
fn is_on_the_stack_for_x(state: &GameState, expected: &mut Everything, (run, target): (ObjectId, ObjectId), you: PlayerId, depth: usize) {
    assert!(state.stack.len() == depth + 1 && state.awaiting_action.is_none());
    assert!(matches!(&state.stack[depth], StackEntry::Ability { source_id, activator, targets, .. }
        if *source_id == run && *activator == you && targets.len() == 1 && targets[0] == Target::Object(target)));
    expected.of(run).tapped = true;
    expected.stack = depth + 1;
    expected.priority = Some(you);
}

/// The ability of the Run on the top of the stack has resolved for
/// `target`: `x` more power, no more toughness, and trample. How many
/// effects the engine keeps for that is its own affair, as in
/// [`pumps`]. `expected` is changed to that.
fn has_been_run_for(state: &GameState, registry: &CardRegistry, expected: &mut Everything, target: ObjectId, x: u32) {
    gets(expected, target, (i32::try_from(x).expect("a small X"), 0));
    expected.effects_until_end_of_turn = state.until_end_of_turn.len();
    has_only(state, registry, target, &[Keyword::Trample]);
}

/// How a row of [`kessig_wolf_run`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Run {
    /// In its controller's main phase, and it resolves.
    Resolves,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// The turn the Run came under its controller's control.
    TheTurnItArrives,
    /// With an empty pool: a Mountain and a Forest pay {R}{G}, and as
    /// many Mountains more as `most` are there to pay for X.
    PaidForWithLands,
    /// With an X of one more than there is mana for first, and then an X
    /// of 1 paid for with the red mana that is to pay {R}.
    NotForMoreThanThereIs,
    /// The creature is destroyed with the ability on the stack.
    TheTargetGoneInResponse,
    /// The Run is destroyed with its ability on the stack.
    TheRunGoneInResponse,
    /// In the second player's end step, and the turn ends.
    UntilEndOfTurn,
}

/// Kessig Wolf Run, "{X}{R}{G}, {T}: Target creature gets +X/+0 and gains
/// trample until end of turn.", under the player `whose` names, a plain
/// 2/2 of each player's beside it. Its controller has priority and an
/// empty pool, is given {R}{G} and `most` colourless mana, and activates
/// it at the creature of the player `at` names with X as `x`
/// ([`is_run_for`]).
///
/// Each player passes and it resolves. That creature has `x` more power,
/// and trample and no other keyword; an X of 0 gives it no power and
/// trample all the same. X is the amount they announced and not the mana
/// they had (CR 107.3a). The other creature has neither, and nothing else
/// of the game has changed. So at a creature of either player's
/// ("target creature"), in either player's turn (117.1b), and the turn the
/// Run arrives, a land being no creature (302.6).
///
/// Its cost may be paid with lands: the engine offers it with a Mountain
/// and the Forest tapped for {R}{G}, and X is paid for with the Mountains
/// beside them (605.3a). It has {T} in its own cost, and the {C} it could
/// tap for is no mana for that cost: X can be no more than the mana there
/// is without it. An X of more, or of mana that is to pay the {R}, is not
/// taken (118.3): the question stands, nothing is paid, and the
/// activation goes on from an answer of `x`.
///
/// Its target destroyed in response, by the other player's Doom Blade,
/// the ability does not resolve and nothing has more power or trample
/// (608.2b). The Run destroyed in response, by the other player's Ghost
/// Quarter, the ability resolves as it would have (113.7a).
///
/// Activated in the second player's end step, it ends with that turn
/// (514.2): in the upkeep of the next the creature has its printed power
/// and no trample.
fn kessig_wolf_run((how, (x, most), at, whose): (Run, (u32, u32), u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(KessigWolfRun));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let run = on_the_battlefield(&mut state, &registry, card, whose);
    let yours = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let theirs = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    let (target, beside) = if at == whose { (yours, theirs) } else { (theirs, yours) };
    let blade = (how == Run::TheTargetGoneInResponse).then(|| an_answer_of(&mut state, &mut registry, Box::new(DoomBlade), other));
    let quarter = (how == Run::TheRunGoneInResponse).then(|| a_quarter(&mut state, &mut registry, other));
    let mut mountains = [run; 4];
    let mut forest = run;
    if how == Run::PaidForWithLands {
        forest = a_basic_land(&mut state, &mut registry, Basic::Forest, whose);
        for slot in mountains.iter_mut().take(usize::try_from(most).expect("a few") + 1) {
            *slot = a_basic_land(&mut state, &mut registry, Basic::Mountain, whose);
        }
    }
    if how == Run::TheTurnItArrives {
        state.get_object_mut(run).expect("just created").summoning_sick = true;
    }
    if how == Run::UntilEndOfTurn {
        before_the_turn_of(&mut state, 0);
        comes_to_have_priority(&mut state, &registry, you);
    } else {
        has_priority_in_a_main_phase_of(&mut state, &registry, you, if how == Run::InTheOtherPlayersTurn { other } else { whose });
    }
    let mut expected = everything(&state, &registry);

    match how {
        Run::PaidForWithLands => {
            let ability = the_ability(&state, &registry, run, Some(&Target::Object(target))).expect("the engine offers the ability");
            assert!(matches!(&ability, Action::ActivateAbility { tap_plan, .. } if tap_plan.len() == 2));
            play(&mut state, &registry, &ability);
            is_asked_for_the_x_of(&state, &registry, run, most, &expected);
            let mut tapped = crate::funding::FundingResponse::default();
            tapped.taps.insert("Mountain".into(), x);
            let answer = Action::ResolveChoice { choice: ResolvedChoice::XFunding(tapped) };
            play(&mut state, &registry, &answer);
            std::mem::forget((answer, ability));
            is_on_the_stack_for_x(&state, &mut expected, (run, target), you, 0);
            expected.of(forest).tapped = true;
            // Which Mountains is the engine's to say; how many is not.
            let mut untapped = 0;
            for mountain in mountains.iter().filter(|id| **id != run) {
                let tapped = state.get_object(*mountain).expect("an object").tapped;
                expected.of(*mountain).tapped = tapped;
                untapped += u32::from(!tapped);
            }
            assert!(untapped == most - x);
            assert!(the_same(&everything(&state, &registry), &expected));
        }
        Run::NotForMoreThanThereIs => {
            mana_for_symbols(&mut state, you, oracle::ability_cost(RUNS.0, RUNS.1));
            state.players[usize::from(whose)].mana_pool.add(ManaType::Colorless, most);
            let ability = the_ability(&state, &registry, run, Some(&Target::Object(target))).expect("the engine offers the ability");
            let before = everything(&state, &registry);
            play(&mut state, &registry, &ability);
            for (much, kind) in [(most + 1, ManaType::Colorless), (1, ManaType::Red), (1, ManaType::Green)] {
                is_asked_for_the_x_of(&state, &registry, run, most, &before);
                let answer = x_as(much, kind);
                play(&mut state, &registry, &answer);
                std::mem::forget(answer);
            }
            is_asked_for_the_x_of(&state, &registry, run, most, &before);
            let answer = x_as(x, ManaType::Colorless);
            play(&mut state, &registry, &answer);
            std::mem::forget((answer, ability));
            is_on_the_stack_for_x(&state, &mut expected, (run, target), you, 0);
            expected.players[usize::from(whose)].mana = most - x;
            assert!(the_same(&everything(&state, &registry), &expected));
        }
        _ => is_run_for(&mut state, &registry, &mut expected, run, target, (x, most, 0)),
    }
    if let Some(blade) = blade {
        is_answered_by(&mut state, &registry, &mut expected, other, (blade, "Doom Blade"), Some(target), Some(target));
        assert!(the_same(&everything(&state, &registry), &expected));
    }
    if let Some(quarter) = quarter {
        is_quartered(&mut state, &registry, &mut expected, quarter, run);
    }
    the_top_resolves(&mut state, &registry, &mut expected);
    if how == Run::TheTargetGoneInResponse {
        assert!(state.until_end_of_turn.is_empty());
    } else {
        has_been_run_for(&state, &registry, &mut expected, target, x);
    }
    nothing_has_triggered(&state, &registry, &expected);
    has_only(&state, &registry, beside, &[]);

    if how == Run::UntilEndOfTurn {
        expected.players[usize::from(whose)].mana = 0;
        the_upkeep_begins(&mut state, &registry, &mut expected, 0);
        gets(&mut expected, target, (-i32::try_from(x).expect("a small X"), 0));
        no_effect_lasts(&state, &mut expected);
        nothing_has_triggered(&state, &registry, &expected);
        has_only(&state, &registry, target, &[]);
    }
    std::mem::forget((registry, state));
}

/// Kessig Wolf Run of the player `whose` names, each player's plain 2/2
/// beside it. Its ability is not activated at theirs, though it is
/// offered for its printed cost: not for one mana less, nor for as much
/// mana with none of it red, or green, or either; nor with the Run
/// tapped ([`is_not_activated`], [`is_not_paid_for_with`]). And it is
/// offered at each creature, whoever controls it, and at nothing else: at
/// no artifact, land, enchantment or planeswalker and at no player
/// ([`is_aimed_only_at`]).
fn kessig_wolf_run_is_not_activated(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(KessigWolfRun));
    let run = on_the_battlefield(&mut state, &registry, card, whose);
    let yours = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let theirs = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    let mut not = [Target::Player(PlayerId(0)), Target::Player(PlayerId(1)), Target::Object(run), Target::Object(run), Target::Object(run), Target::Object(run)];
    for (slot, what) in not[3..].iter_mut().zip([Permanent::Artifact, Permanent::Enchantment, Permanent::Planeswalker]) {
        *slot = Target::Object(a_permanent(&mut state, &mut registry, what, (1 - whose, 1 - whose)));
    }
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    is_aimed_only_at(&mut state, &registry, run, RUNS, &[Target::Object(yours), Target::Object(theirs)], &not);
    let at = || Some(Target::Object(yours));
    for mana in [[ManaType::Red, ManaType::Colorless], [ManaType::Green, ManaType::Colorless], [ManaType::Colorless, ManaType::Colorless]] {
        state.players[usize::from(whose)].mana_pool.empty();
        is_not_paid_for_with(&mut state, &registry, run, RUNS, at(), &mana);
    }
    for why in [Refused::ForOneManaLess, Refused::Tapped] {
        state.players[usize::from(whose)].mana_pool.empty();
        is_not_activated(&mut state, &registry, run, RUNS, at(), why);
    }
    std::mem::forget((registry, state, not));
}

/// Two Wolf Runs of the player `whose` names, each activated at one plain
/// 2/2 of theirs, the second with the first on the stack: the first with
/// X as `first`, the second as `second`. The second Run, untapped, could
/// tap for a mana of the first's X, and does not. The second ability resolves first (CR
/// 117.7), for its own X, and the first for its own after it (107.3a:
/// "While an activated ability is on the stack, any X in its activation
/// cost equals the announced value."). The creature has as much power
/// more as the two come to, and trample.
fn kessig_wolf_run_in_response_to_another((first, second, whose): (u32, u32, u8)) {
    let (mut registry, mut state, card) = board(Box::new(KessigWolfRun));
    let run = on_the_battlefield(&mut state, &registry, card, whose);
    let another = on_the_battlefield(&mut state, &registry, card, whose);
    let creature = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);

    is_run_for(&mut state, &registry, &mut expected, run, creature, (first, first, 1));
    is_run_for(&mut state, &registry, &mut expected, another, creature, (second, second, 0));
    for x in [second, first] {
        has_priority_still(&state, whose);
        the_top_resolves(&mut state, &registry, &mut expected);
        has_been_run_for(&state, &registry, &mut expected, creature, x);
        assert!(state.awaiting_action.is_none() && the_same(&everything(&state, &registry), &expected));
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// The player `whose` names has priority.
fn has_priority_still(state: &GameState, whose: u8) {
    assert!(state.priority_player == Some(PlayerId(whose)) && state.awaiting_action.is_none());
}

/// The creature Kessig Wolf Run is activated at in a row of
/// [`kessig_wolf_run_in_combat`].
#[derive(Clone, Copy, PartialEq)]
enum Fighter {
    TheAttacker,
    TheBlocker,
}

/// A creature attacks and another blocks it, `cards` in that order. With
/// blockers declared the player `whose` names, who has Kessig Wolf Run
/// and is the attacking player if it is activated at the attacker and the
/// defending player if at the blocker, activates it at that creature with
/// the X in `x` ([`is_run_for`]), and it resolves; or, `x` being none,
/// does not. Combat damage is then dealt.
///
/// The attacker with trample and more power than its blocker has
/// toughness: the engine asks its controller how its damage is assigned,
/// and they assign the blocker lethal damage and `more`, and the rest is
/// dealt to the defending player (CR 702.19b). With no more power than
/// that, or no trample, or trample on the blocker ("The ability has no
/// effect when a creature with trample is blocking", 702.19a), nothing is
/// asked and no player is dealt damage. Each creature is dealt the
/// other's power as it is with X added, and one dealt as much as its
/// toughness is destroyed (704.5g). Nothing else of the game has changed.
fn kessig_wolf_run_in_combat((x, at, cards, more, whose): (Option<u32>, Fighter, [Plain; 2], u32, u8)) {
    let (mut registry, mut state, card) = board(Box::new(KessigWolfRun));
    let you = PlayerId(whose);
    let run = on_the_battlefield(&mut state, &registry, card, whose);
    let attacking = if at == Fighter::TheAttacker { whose } else { 1 - whose };
    let attacker = a_creature_of(&mut state, &mut registry, cards[0], attacking);
    let blocker = a_creature_of(&mut state, &mut registry, cards[1], 1 - attacking);
    at_the_beginning_of_combat_of(&mut state, attacking);
    let mut expected = everything(&state, &registry);
    is_declared_an_attacker(&mut state, &registry, &mut expected, attacker);
    are_declared_blockers(&mut state, &registry, &mut expected, &[(blocker, attacker)]);

    let size = |card: Plain| (card.power.expect("a creature"), card.toughness.expect("a creature"));
    let ((mut strikes, toughness), (mut strikes_back, lethal)) = (size(cards[0]), size(cards[1]));
    if let Some(x) = x {
        let target = if at == Fighter::TheAttacker { attacker } else { blocker };
        comes_to_have_priority(&mut state, &registry, you);
        is_run_for(&mut state, &registry, &mut expected, run, target, (x, x, 0));
        the_top_resolves(&mut state, &registry, &mut expected);
        has_been_run_for(&state, &registry, &mut expected, target, x);
        nothing_has_triggered(&state, &registry, &expected);
        let struck = if at == Fighter::TheAttacker { &mut strikes } else { &mut strikes_back };
        *struck += i32::try_from(x).expect("a small X");
    }
    let tramples = x.is_some() && at == Fighter::TheAttacker && strikes > lethal;
    the_step_ends(&mut state, &registry, Step::CombatDamage);
    the_damage_is_divided(&mut state, &registry, attacker, tramples.then(|| usize::try_from(more).expect("a little")));
    to_the_next_decision(&mut state, &registry);

    expected.step = Step::CombatDamage;
    let to_the_blocker = if tramples { lethal + i32::try_from(more).expect("a little") } else { strikes };
    if tramples {
        expected.players[usize::from(1 - attacking)].life -= strikes - to_the_blocker;
    }
    for (id, whose, damage, toughness) in [(attacker, attacking, strikes_back, toughness), (blocker, 1 - attacking, to_the_blocker, lethal)] {
        if damage >= toughness {
            expected.is_buried(id, whose);
            expected.a_creature_died = true;
        } else {
            expected.of(id).damage = u32::try_from(damage).expect("some damage or none");
        }
    }
    // Whether the engine keeps an effect for a creature that has died is
    // its own affair: nothing can ask it of a card in a graveyard.
    expected.effects_until_end_of_turn = state.until_end_of_turn.len();
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    kessig_wolf_run_gives_three_more_power_and_trample: kessig_wolf_run((Run::Resolves, (3, 3), 0, 0));
    kessig_wolf_run_of_the_second_player_gives_three_more_power_and_trample: kessig_wolf_run((Run::Resolves, (3, 3), 1, 1));
    kessig_wolf_run_with_x_as_one_gives_one_more_power_and_trample: kessig_wolf_run((Run::Resolves, (1, 1), 0, 0));
    kessig_wolf_run_with_no_mana_for_x_gives_trample_and_no_power: kessig_wolf_run((Run::Resolves, (0, 0), 0, 0));
    kessig_wolf_run_with_x_as_none_of_two_mana_gives_trample_and_no_power: kessig_wolf_run((Run::Resolves, (0, 2), 0, 0));
    kessig_wolf_run_gives_the_x_announced_and_leaves_the_mana_over: kessig_wolf_run((Run::Resolves, (2, 5), 0, 0));
    kessig_wolf_run_gives_the_other_players_creature_power_and_trample: kessig_wolf_run((Run::Resolves, (2, 2), 1, 0));
    kessig_wolf_run_of_the_second_player_gives_the_first_players_creature_power_and_trample: kessig_wolf_run((Run::Resolves, (1, 1), 0, 1));
    kessig_wolf_run_is_activated_in_the_other_players_turn: kessig_wolf_run((Run::InTheOtherPlayersTurn, (2, 2), 0, 0));
    kessig_wolf_run_is_activated_the_turn_it_arrives: kessig_wolf_run((Run::TheTurnItArrives, (1, 1), 0, 0));
    kessig_wolf_run_is_paid_for_with_lands: kessig_wolf_run((Run::PaidForWithLands, (2, 2), 0, 0));
    kessig_wolf_run_of_the_second_player_leaves_the_lands_x_does_not_take: kessig_wolf_run((Run::PaidForWithLands, (1, 3), 1, 1));
    kessig_wolf_run_takes_no_x_of_more_than_there_is: kessig_wolf_run((Run::NotForMoreThanThereIs, (2, 2), 0, 0));
    kessig_wolf_run_of_the_second_player_takes_no_x_of_more_than_there_is: kessig_wolf_run((Run::NotForMoreThanThereIs, (1, 3), 1, 1));
    kessig_wolf_run_does_nothing_once_its_target_is_gone: kessig_wolf_run((Run::TheTargetGoneInResponse, (2, 2), 0, 0));
    kessig_wolf_run_does_nothing_once_the_other_players_creature_is_gone: kessig_wolf_run((Run::TheTargetGoneInResponse, (2, 2), 1, 0));
    kessig_wolf_run_destroyed_in_response_gives_power_and_trample: kessig_wolf_run((Run::TheRunGoneInResponse, (3, 3), 0, 0));
    kessig_wolf_run_of_the_second_player_destroyed_in_response_gives_power_and_trample: kessig_wolf_run((Run::TheRunGoneInResponse, (1, 1), 1, 1));
    kessig_wolf_run_gives_nothing_in_the_next_turn: kessig_wolf_run((Run::UntilEndOfTurn, (3, 3), 0, 0));
    kessig_wolf_run_of_the_second_player_gives_nothing_in_the_next_turn: kessig_wolf_run((Run::UntilEndOfTurn, (2, 2), 1, 1));
    kessig_wolf_run_is_not_activated_for_other_mana_or_tapped_or_at_what_is_no_creature: kessig_wolf_run_is_not_activated(0);
    kessig_wolf_run_of_the_second_player_is_not_activated_for_other_mana_or_tapped: kessig_wolf_run_is_not_activated(1);
    kessig_wolf_run_in_response_to_another_gives_the_x_of_each: kessig_wolf_run_in_response_to_another((1, 3, 0));
    kessig_wolf_run_with_no_x_in_response_to_another_gives_the_x_of_each: kessig_wolf_run_in_response_to_another((2, 0, 1));
    kessig_wolf_run_has_a_blocked_creature_trample_over: kessig_wolf_run_in_combat((Some(3), Fighter::TheAttacker, [A_CREATURE, A_CREATURE], 0, 0));
    kessig_wolf_run_with_x_as_none_has_a_blocked_creature_trample_over: kessig_wolf_run_in_combat((Some(0), Fighter::TheAttacker, [A_GIANT, A_CREATURE], 0, 0));
    kessig_wolf_run_has_a_blocked_creature_trample_over_by_what_is_not_assigned: kessig_wolf_run_in_combat((Some(2), Fighter::TheAttacker, [A_GIANT, A_CREATURE], 3, 1));
    kessig_wolf_run_has_a_creature_trample_over_no_blocker_it_does_not_kill: kessig_wolf_run_in_combat((Some(1), Fighter::TheAttacker, [A_CREATURE, A_BARRIER], 0, 0));
    kessig_wolf_run_not_activated_has_no_creature_trample_over: kessig_wolf_run_in_combat((None, Fighter::TheAttacker, [A_GIANT, A_CREATURE], 0, 0));
    kessig_wolf_run_has_a_blocker_deal_more_damage_and_none_to_a_player: kessig_wolf_run_in_combat((Some(4), Fighter::TheBlocker, [A_GIANT, A_BARRIER], 0, 0));
    kessig_wolf_run_has_a_blocker_kill_the_attacker_and_deal_none_to_a_player: kessig_wolf_run_in_combat((Some(5), Fighter::TheBlocker, [A_CREATURE, A_CREATURE], 0, 1));
}

/// The player with priority, their pool empty, is given the mana of the
/// printed cost of the `n`th activated ability the Oracle prints for the
/// card named `name`, is offered that ability of `source`, at `target` if
/// it has one, and plays it: it is on the stack, theirs, with that target
/// and no other, that mana is spent, and nothing else has changed
/// ([`is_activated`]). `expected` is changed to that; what else the cost
/// is, the row has said.
fn is_paid_for(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, source: ObjectId, (name, n): (&str, usize), target: Option<&Target>) {
    let you = state.priority_player.expect("someone has priority");
    assert!(state.players[usize::from(you.0)].mana_pool.total() == 0);
    mana_for_symbols(state, you, oracle::ability_cost(name, n));
    let ability = the_ability(state, registry, source, target).expect("the engine offers the ability");
    is_activated(state, registry, expected, source, &ability);
    assert!(matches!(state.stack.last(), Some(StackEntry::Ability { targets, .. }) if targets.len() == usize::from(target.is_some()) && targets.first() == target));
    std::mem::forget(ability);
}

/// The newest object there has been in the game: a token made next is the
/// one after.
fn the_newest(state: &GameState) -> ObjectId {
    ObjectId(state.next_object_id - 1)
}

/// What Elder of Laurels's ability is aimed at in a row of
/// [`elder_of_laurels`].
#[derive(Clone, Copy, PartialEq)]
enum Crowned {
    TheElder,
    /// The first of its controller's other creatures.
    AnotherOfYours,
    /// The first of the other player's creatures.
    OneOfTheirs,
}

/// How a row of [`elder_of_laurels`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Laurels {
    /// In its controller's main phase, and it resolves.
    Resolves,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// The Elder is tapped, and came under its controller's control this
    /// turn.
    TappedAndNew,
    /// The last of its controller's other creatures is destroyed with the
    /// ability on the stack.
    ACreatureDiesInResponse,
    /// Its controller makes two Spirits with the ability on the stack.
    CreaturesArriveInResponse,
    /// The Elder is destroyed with its ability on the stack.
    TheElderGoneInResponse,
    /// The other player's Olivia Voldaren takes the Elder with its ability
    /// on the stack.
    TheElderTakenInResponse,
    /// The target is destroyed with the ability on the stack.
    TheTargetGoneInResponse,
    /// The last of its controller's other creatures is destroyed once the
    /// ability has resolved.
    ThenACreatureDies,
    /// Its controller makes two Spirits once it has resolved.
    ThenCreaturesArrive,
    /// It resolves, and is activated and resolves again.
    Twice,
    /// In the second player's end step, and the turn ends.
    UntilEndOfTurn,
}

/// Elder of Laurels, "{3}{G}: Target creature gets +X/+X until end of
/// turn, where X is the number of creatures you control.", under the
/// player `whose` names with `mine` plain 2/2s of theirs beside it, the
/// second of which the other player owns, and `theirs` of the other
/// player's. Its controller has an artifact and a land on the battlefield
/// and a creature card in their graveyard and one in their hand: none of
/// those is a creature they control (CR 109.2: "it means a permanent of
/// that card type or subtype on the battlefield").
///
/// They activate it at the creature `at` names ([`is_paid_for`]) and each
/// player passes. X is the number of creatures they control: `mine` and
/// the Elder, and none of the other player's. The creature has X more
/// power and toughness, and no other creature has any; nothing else of the
/// game has changed. The cost has no {T} in it, and a tapped Elder that
/// arrived this turn has its ability all the same (302.6 is of abilities
/// "with the tap symbol").
///
/// "The number of creatures you control is counted as the ability
/// resolves." (ruling of 2011-09-22; CR 608.2h: "the answer is determined
/// only once, when the effect is applied"). A creature of theirs destroyed
/// in response is not counted, and two Spirits they made in response are;
/// the Elder destroyed in response is not, and the ability resolves
/// without it (113.7a), for an X of 0 where they control no other. Nor is
/// the Elder counted where the other player has taken control of it in
/// response; and "you" is still the player who activated the ability
/// (109.5), so none of that player's creatures is. Its
/// target gone, it does not resolve (608.2b). And "Once the ability has
/// resolved, the bonus won't change if the number of creatures you
/// control changes later in the turn." (the same day's): a creature of
/// theirs destroyed after, or two Spirits made, changes nothing of it.
///
/// Activated again, it counts again and the creature has both. In the
/// next turn it has neither (514.2).
fn elder_of_laurels((how, (mine, theirs), at, whose): (Laurels, (usize, usize), Crowned, u8)) {
    let (mut registry, mut state, card) = board(Box::new(ElderOfLaurels));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let elder = on_the_battlefield(&mut state, &registry, card, whose);
    let (mut yours, mut others) = ([None; 3], [None; 3]);
    for (n, slot) in yours.iter_mut().take(mine).enumerate() {
        let id = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
        if n == 1 {
            state.get_object_mut(id).expect("just created").owner = PlayerId(other);
        }
        *slot = Some(id);
    }
    for slot in others.iter_mut().take(theirs) {
        *slot = Some(a_creature_of(&mut state, &mut registry, A_CREATURE, other));
    }
    a_permanent(&mut state, &mut registry, Permanent::Artifact, (whose, whose));
    a_permanent(&mut state, &mut registry, Permanent::Land, (whose, whose));
    in_the_graveyard(&mut state, &mut registry, A_CREATURE, whose);
    a_card_of(&mut state, &mut registry, A_CREATURE, whose, Zone::Hand);
    let target = match at {
        Crowned::TheElder => elder,
        Crowned::AnotherOfYours => yours[0].expect("another of theirs"),
        Crowned::OneOfTheirs => others[0].expect("one of the other player's"),
    };
    let dies = match how {
        Laurels::ACreatureDiesInResponse | Laurels::ThenACreatureDies => yours[mine - 1],
        Laurels::TheElderGoneInResponse => Some(elder),
        Laurels::TheTargetGoneInResponse => Some(target),
        _ => None,
    };
    let olivia = (how == Laurels::TheElderTakenInResponse).then(|| an_olivia(&mut state, &mut registry, other));
    let arrive = matches!(how, Laurels::CreaturesArriveInResponse | Laurels::ThenCreaturesArrive);
    let blade = dies.map(|_| an_answer_of(&mut state, &mut registry, Box::new(DoomBlade), other));
    let haunting = arrive.then(|| an_answer_of(&mut state, &mut registry, Box::new(MidnightHaunting), whose));
    if how == Laurels::TappedAndNew {
        let o = state.get_object_mut(elder).expect("just created");
        (o.tapped, o.summoning_sick) = (true, true);
    }
    if how == Laurels::UntilEndOfTurn {
        before_the_turn_of(&mut state, 0);
        comes_to_have_priority(&mut state, &registry, you);
    } else {
        has_priority_in_a_main_phase_of(&mut state, &registry, you, if how == Laurels::InTheOtherPlayersTurn { other } else { whose });
    }
    let mut expected = everything(&state, &registry);

    let changes = |state: &mut GameState, expected: &mut Everything| {
        if let (Some(blade), Some(dies)) = (blade, dies) {
            is_answered_by(state, &registry, expected, other, (blade, "Doom Blade"), Some(dies), Some(dies));
        }
        if let Some(haunting) = haunting {
            let last = the_newest(state);
            is_answered_by(state, &registry, expected, whose, (haunting, "Midnight Haunting"), None, None);
            are_new_tokens(state, &registry, expected, (last, 2, whose), (1, 1), Color::White, "Spirit", &[Keyword::Flying]);
        }
        if let Some(olivia) = olivia {
            is_taken(state, &registry, expected, olivia, elder, true);
        }
        assert!(the_same(&everything(state, &registry), expected));
    };
    let mut x = i32::try_from(mine + 1).expect("a few");
    is_paid_for(&mut state, &registry, &mut expected, elder, LAURELS, Some(&Target::Object(target)));
    if matches!(how, Laurels::ACreatureDiesInResponse | Laurels::CreaturesArriveInResponse | Laurels::TheElderGoneInResponse
        | Laurels::TheElderTakenInResponse | Laurels::TheTargetGoneInResponse) {
        changes(&mut state, &mut expected);
        x += if arrive { 2 } else { -1 };
    }
    the_top_resolves(&mut state, &registry, &mut expected);
    if how == Laurels::TheTargetGoneInResponse {
        assert!(state.until_end_of_turn.is_empty());
    } else {
        gets(&mut expected, target, (x, x));
        expected.effects_until_end_of_turn = state.until_end_of_turn.len();
    }
    nothing_has_triggered(&state, &registry, &expected);

    match how {
        Laurels::ThenACreatureDies | Laurels::ThenCreaturesArrive => {
            changes(&mut state, &mut expected);
            nothing_has_triggered(&state, &registry, &expected);
        }
        Laurels::Twice => {
            is_paid_for(&mut state, &registry, &mut expected, elder, LAURELS, Some(&Target::Object(target)));
            the_top_resolves(&mut state, &registry, &mut expected);
            gets(&mut expected, target, (x, x));
            expected.effects_until_end_of_turn = state.until_end_of_turn.len();
            nothing_has_triggered(&state, &registry, &expected);
        }
        Laurels::UntilEndOfTurn => {
            the_upkeep_begins(&mut state, &registry, &mut expected, 0);
            gets(&mut expected, target, (-x, -x));
            no_effect_lasts(&state, &mut expected);
            nothing_has_triggered(&state, &registry, &expected);
        }
        _ => {}
    }
    std::mem::forget((registry, state));
}

/// Elder of Laurels's ability, the name of its card and which of the
/// abilities the Oracle prints for it that is.
const LAURELS: (&str, usize) = ("Elder of Laurels", 0);

/// Elder of Laurels under the player `whose` names, a creature, an
/// artifact, a land, an enchantment and a planeswalker of the other
/// player's beside it, and a creature of theirs. For its printed cost its
/// ability is offered at each creature, the Elder itself among them and
/// whoever controls it, and at nothing else ([`is_aimed_only_at`]); and
/// not for one mana less, nor for four mana with none of it green
/// ([`is_not_activated`]).
fn elder_of_laurels_is_not_activated(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(ElderOfLaurels));
    let elder = on_the_battlefield(&mut state, &registry, card, whose);
    let yours = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let theirs = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    let mut not = [const { Target::Player(PlayerId(0)) }; 6];
    not[1] = Target::Player(PlayerId(1));
    for (slot, what) in not[2..].iter_mut().zip([Permanent::Artifact, Permanent::Land, Permanent::Enchantment, Permanent::Planeswalker]) {
        *slot = Target::Object(a_permanent(&mut state, &mut registry, what, (1 - whose, 1 - whose)));
    }
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    is_aimed_only_at(&mut state, &registry, elder, LAURELS, &[Target::Object(elder), Target::Object(yours), Target::Object(theirs)], &not);
    for why in [Refused::ForOneManaLess, Refused::ForManaOfNoColour] {
        state.players[usize::from(whose)].mana_pool.empty();
        is_not_activated(&mut state, &registry, elder, LAURELS, Some(Target::Object(yours)), why);
    }
    std::mem::forget((registry, state, not));
}

through_the_stack! {
    elder_of_laurels_alone_gives_itself_one: elder_of_laurels((Laurels::Resolves, (0, 0), Crowned::TheElder, 0));
    elder_of_laurels_with_three_others_gives_another_four: elder_of_laurels((Laurels::Resolves, (3, 0), Crowned::AnotherOfYours, 0));
    elder_of_laurels_of_the_second_player_with_three_others_gives_another_four: elder_of_laurels((Laurels::Resolves, (3, 0), Crowned::AnotherOfYours, 1));
    elder_of_laurels_does_not_count_the_other_players_creatures: elder_of_laurels((Laurels::Resolves, (1, 3), Crowned::TheElder, 0));
    elder_of_laurels_gives_the_other_players_creature_what_its_controller_has: elder_of_laurels((Laurels::Resolves, (2, 1), Crowned::OneOfTheirs, 0));
    elder_of_laurels_of_the_second_player_gives_the_first_players_creature_what_its_controller_has: elder_of_laurels((Laurels::Resolves, (0, 3), Crowned::OneOfTheirs, 1));
    elder_of_laurels_counts_its_controllers_creatures_in_the_other_players_turn: elder_of_laurels((Laurels::InTheOtherPlayersTurn, (1, 2), Crowned::AnotherOfYours, 0));
    elder_of_laurels_tapped_the_turn_it_arrives_has_its_ability: elder_of_laurels((Laurels::TappedAndNew, (1, 0), Crowned::AnotherOfYours, 0));
    elder_of_laurels_does_not_count_a_creature_destroyed_in_response: elder_of_laurels((Laurels::ACreatureDiesInResponse, (2, 1), Crowned::TheElder, 0));
    elder_of_laurels_of_the_second_player_does_not_count_a_creature_destroyed_in_response: elder_of_laurels((Laurels::ACreatureDiesInResponse, (1, 1), Crowned::OneOfTheirs, 1));
    elder_of_laurels_counts_the_creatures_made_in_response: elder_of_laurels((Laurels::CreaturesArriveInResponse, (0, 1), Crowned::TheElder, 0));
    elder_of_laurels_of_the_second_player_counts_the_creatures_made_in_response: elder_of_laurels((Laurels::CreaturesArriveInResponse, (1, 0), Crowned::AnotherOfYours, 1));
    elder_of_laurels_destroyed_in_response_is_not_counted: elder_of_laurels((Laurels::TheElderGoneInResponse, (2, 1), Crowned::AnotherOfYours, 0));
    elder_of_laurels_destroyed_in_response_with_no_other_creature_gives_nothing: elder_of_laurels((Laurels::TheElderGoneInResponse, (0, 1), Crowned::OneOfTheirs, 0));
    elder_of_laurels_taken_in_response_counts_for_who_activated_it: elder_of_laurels((Laurels::TheElderTakenInResponse, (2, 1), Crowned::AnotherOfYours, 0));
    elder_of_laurels_of_the_second_player_taken_in_response_to_giving_itself_counts_for_them: elder_of_laurels((Laurels::TheElderTakenInResponse, (1, 2), Crowned::TheElder, 1));
    elder_of_laurels_destroyed_in_response_to_giving_itself_gives_nothing: elder_of_laurels((Laurels::TheTargetGoneInResponse, (2, 1), Crowned::TheElder, 0));
    elder_of_laurels_does_nothing_once_its_target_is_gone: elder_of_laurels((Laurels::TheTargetGoneInResponse, (2, 1), Crowned::AnotherOfYours, 0));
    elder_of_laurels_of_the_second_player_does_nothing_once_its_target_is_gone: elder_of_laurels((Laurels::TheTargetGoneInResponse, (0, 1), Crowned::OneOfTheirs, 1));
    elder_of_laurels_gives_no_less_for_a_creature_that_dies_after: elder_of_laurels((Laurels::ThenACreatureDies, (2, 0), Crowned::TheElder, 0));
    elder_of_laurels_gives_no_more_for_creatures_that_arrive_after: elder_of_laurels((Laurels::ThenCreaturesArrive, (1, 0), Crowned::AnotherOfYours, 0));
    elder_of_laurels_activated_twice_gives_twice: elder_of_laurels((Laurels::Twice, (1, 1), Crowned::TheElder, 0));
    elder_of_laurels_gives_nothing_in_the_next_turn: elder_of_laurels((Laurels::UntilEndOfTurn, (1, 0), Crowned::TheElder, 0));
    elder_of_laurels_of_the_second_player_gives_nothing_in_the_next_turn: elder_of_laurels((Laurels::UntilEndOfTurn, (2, 1), Crowned::OneOfTheirs, 1));
    elder_of_laurels_is_not_activated_for_other_mana_or_at_what_is_no_creature: elder_of_laurels_is_not_activated(0);
    elder_of_laurels_of_the_second_player_is_not_activated_for_other_mana: elder_of_laurels_is_not_activated(1);
}

/// A card of a library that is milled for its mana value (CR 202.3), of
/// [`heretics_punishment`] and [`mindshrieker`].
#[derive(Clone, Copy, PartialEq)]
enum Worth {
    /// A land card: it has no mana cost, and its mana value is 0 (202.3a).
    Nothing,
    /// An instant card for {1}.
    One,
    /// A creature card for {2}.
    Two,
    /// A sorcery card for {1}{B}{B}: 3.
    Three,
    /// A creature card for {3}{G}{G}: 5.
    Five,
    /// Devil's Play, {X}{R}: 1, X being 0 in a library and in a graveyard
    /// (202.3e: "X is treated as 0 while the object is not on the stack").
    OneAndX,
    /// Ludevic's Test Subject, {1}{U}, whose back face has no mana cost:
    /// 2, for in a graveyard a double-faced card "has only the
    /// characteristics of its front face" (712.6a).
    TwoOnItsFront,
}

/// A sorcery card for {1}{B}{B} that prints no text.
const A_RITE: Plain = Plain {
    name: "Plain Rite", cost: Some(&[ManaSymbol::Generic(1), ManaSymbol::Colored(Color::Black), ManaSymbol::Colored(Color::Black)]), ..A_SORCERY_CARD
};
/// A 5/5 creature card for {3}{G}{G} that prints nothing else.
const A_COLOSSUS: Plain = Plain {
    name: "Plain Colossus", cost: Some(&[ManaSymbol::Generic(3), ManaSymbol::Colored(Color::Green), ManaSymbol::Colored(Color::Green)]),
    power: Some(5), toughness: Some(5), ..A_CREATURE
};

impl Worth {
    /// The card's mana value: the total amount of mana in its mana cost.
    fn mana_value(self) -> u32 {
        match self {
            Worth::Nothing => 0,
            Worth::One | Worth::OneAndX => 1,
            Worth::Two | Worth::TwoOnItsFront => 2,
            Worth::Three => 3,
            Worth::Five => 5,
        }
    }
}

/// The library of the player `whose` names is `cards`, the first of them
/// on top.
fn the_library_is(state: &mut GameState, registry: &mut CardRegistry, whose: u8, cards: &[Worth]) {
    for card in cards {
        let id = match card {
            Worth::Nothing => a_card_of(state, registry, Permanent::Land.card(), whose, Zone::Library),
            Worth::One => a_card_of(state, registry, AN_INSTANT_CARD, whose, Zone::Library),
            Worth::Two => a_card_of(state, registry, A_CREATURE, whose, Zone::Library),
            Worth::Three => a_card_of(state, registry, A_RITE, whose, Zone::Library),
            Worth::Five => a_card_of(state, registry, A_COLOSSUS, whose, Zone::Library),
            Worth::OneAndX => {
                let card = registry.the_card(Box::new(DevilsPlay));
                state.create_card(card, PlayerId(whose), Zone::Library, registry)
            }
            Worth::TwoOnItsFront => {
                let card = registry.the_card(Box::new(LudevicsTestSubject));
                state.create_card(card, PlayerId(whose), Zone::Library, registry)
            }
        };
        if whose == 0 {
            state.players[0].library_order.push(id);
        } else {
            state.players[1].library_order.push(id);
        }
    }
}

/// `expected` with `n` cards of the player `whose` names milled, one after
/// another from the top of their library, or as many as there are (CR
/// 701.17a, 701.17b). How many that was.
fn mills(expected: &mut Everything, whose: u8, n: usize) -> usize {
    let mut milled = 0;
    while milled < n && expected.players[usize::from(whose)].library[0].is_some() {
        expected.takes_the_top_card(whose, Zone::Graveyard);
        milled += 1;
    }
    milled
}

/// What Heretic's Punishment is aimed at in a row of
/// [`heretics_punishment`]: a player, or a permanent of theirs.
#[derive(Clone, Copy, PartialEq)]
enum Punished {
    ThePlayer(u8),
    ACreatureOf(u8, Plain),
    /// A planeswalker with three loyalty counters.
    ThePlaneswalkerOf(u8),
}

/// How a row of [`heretics_punishment`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Punishment {
    /// In its controller's main phase, and it resolves.
    Resolves,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// The enchantment is the other player's card.
    OwnedByTheOther,
    /// The other player's Doom Blade destroys the creature it is aimed at
    /// with the ability on the stack.
    TheTargetGoneInResponse,
    /// The other player's Ranger's Guile gives that creature, theirs,
    /// hexproof with the ability on the stack.
    TheTargetHiddenInResponse,
    /// The other player's Naturalize destroys the enchantment with its
    /// ability on the stack.
    TheEnchantmentGoneInResponse,
}

/// Heretic's Punishment's ability, the name of its card and which of the
/// abilities the Oracle prints for it that is.
const PUNISHES: (&str, usize) = ("Heretic's Punishment", 0);

/// `expected` with `damage` dealt to what `at` names, `target` if it is a
/// permanent: a player loses that much life (CR 120.3a), a creature has it
/// marked on it (120.3e) and is destroyed if that is as much as its
/// toughness (704.5g), a planeswalker loses that many loyalty counters
/// (120.3c) and with none left is put into its owner's graveyard (704.5i).
fn is_dealt(expected: &mut Everything, at: Punished, target: ObjectId, damage: u32) {
    match at {
        Punished::ThePlayer(player) => expected.players[usize::from(player)].life -= i32::try_from(damage).expect("a little"),
        Punished::ACreatureOf(whose, card) => {
            let seen = expected.of(target);
            seen.damage += damage;
            if i32::try_from(seen.damage).expect("a little") >= card.toughness.expect("a creature") {
                expected.is_buried(target, whose);
                expected.a_creature_died = true;
            }
        }
        Punished::ThePlaneswalkerOf(whose) => {
            let seen = expected.of(target);
            seen.counters = seen.counters.saturating_sub(damage);
            if seen.counters == 0 {
                expected.is_buried(target, whose);
            }
        }
    }
}

/// Heretic's Punishment, "{3}{R}: Choose any target, then mill three
/// cards. This enchantment deals damage to that permanent or player equal
/// to the greatest mana value among the milled cards.", under the player
/// `whose` names, whose library is `library`, the first card on top; the
/// other player's library is three cards for {3}{G}{G}. Its controller
/// activates it at what `at` names ([`is_paid_for`]): the target is chosen
/// then, and no card is milled before anyone may respond.
///
/// Each player passes and it resolves. The top three cards of its
/// controller's library are in their graveyard, and no card of the other
/// player's library; and that player or permanent is dealt as much damage
/// as the greatest mana value among the three ([`is_dealt`]), wherever
/// among them it was, and no more for a greater one under them. The
/// source of the damage is the enchantment ([`is_dealt_damage_by`]).
///
/// "The mana value of a double-faced card in your graveyard is the mana
/// value of the front face." "If all three cards have a mana value of 0,
/// no damage will be dealt." "If you have two or fewer cards in your
/// library when the ability resolves, all of them will be put into your
/// graveyard. Heretic's Punishment will still deal damage equal to the
/// highest mana value among those cards." (rulings of 2011-09-22.) With no
/// card there none is milled and no damage is dealt (CR 107.2), and that
/// loses no one the game.
///
/// "If the targeted permanent or player is an illegal target by the time
/// the ability resolves, the entire ability won't resolve. No cards will
/// be put into your graveyard, and no damage will be dealt." (the same
/// day's; 608.2b): of a creature destroyed in response, and of one given
/// hexproof by its controller (702.11b). The enchantment destroyed in
/// response, the ability resolves as it would have, and the damage is
/// still the enchantment's (113.7a, 608.2h). It is the player who
/// activated it that mills, whoever owns the card (109.5).
fn heretics_punishment((how, library, at, whose): (Punishment, &'static [Worth], Punished, u8)) {
    let (mut registry, mut state, card) = board(Box::new(HereticsPunishment));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let punishment = on_the_battlefield(&mut state, &registry, card, whose);
    let mut owner = whose;
    if how == Punishment::OwnedByTheOther {
        owner = other;
        state.get_object_mut(punishment).expect("just created").owner = PlayerId(other);
    }
    the_library_is(&mut state, &mut registry, whose, library);
    the_library_is(&mut state, &mut registry, other, &[Worth::Five, Worth::Five, Worth::Five]);
    let (target, id) = match at {
        Punished::ThePlayer(player) => (Target::Player(PlayerId(player)), punishment),
        Punished::ACreatureOf(player, card) => {
            let id = a_creature_of(&mut state, &mut registry, card, player);
            (Target::Object(id), id)
        }
        Punished::ThePlaneswalkerOf(player) => {
            let id = a_permanent(&mut state, &mut registry, Permanent::Planeswalker, (player, player));
            (Target::Object(id), id)
        }
    };
    let (answer, name): (Option<Box<dyn CardBehavior>>, &str) = match how {
        Punishment::TheTargetGoneInResponse => (Some(Box::new(DoomBlade)), "Doom Blade"),
        Punishment::TheTargetHiddenInResponse => (Some(Box::new(RangersGuile)), "Ranger's Guile"),
        Punishment::TheEnchantmentGoneInResponse => (Some(Box::new(Naturalize)), "Naturalize"),
        _ => (None, ""),
    };
    let answer = answer.map(|card| an_answer_of(&mut state, &mut registry, card, other));
    has_priority_in_a_main_phase_of(&mut state, &registry, you, if how == Punishment::InTheOtherPlayersTurn { other } else { whose });
    let mut expected = everything(&state, &registry);

    is_paid_for(&mut state, &registry, &mut expected, punishment, PUNISHES, Some(&target));
    let mut resolves = true;
    if let Some(answer) = answer {
        if how == Punishment::TheEnchantmentGoneInResponse {
            comes_to_have_priority(&mut state, &registry, PlayerId(other));
            expected.is_buried(punishment, owner);
            is_answered_by(&mut state, &registry, &mut expected, other, (answer, name), Some(punishment), None);
        } else {
            let dies = (how == Punishment::TheTargetGoneInResponse).then_some(id);
            is_answered_by(&mut state, &registry, &mut expected, other, (answer, name), Some(id), dies);
            if dies.is_none() {
                gets(&mut expected, id, (1, 1));
                expected.effects_until_end_of_turn = state.until_end_of_turn.len();
            }
            resolves = false;
        }
        assert!(the_same(&everything(&state, &registry), &expected));
    }
    the_top_resolves(&mut state, &registry, &mut expected);
    if resolves {
        let milled = mills(&mut expected, whose, 3);
        assert!(milled == library.len().min(3));
        let damage = library.iter().take(3).map(|card| card.mana_value()).max().unwrap_or(0);
        is_dealt(&mut expected, at, id, damage);
        if !matches!(at, Punished::ThePlayer(_)) {
            is_dealt_damage_by(&state, id, punishment, damage);
        }
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, target));
}

/// Heretic's Punishment of the player `whose` names, their library the
/// six cards of `library`, activated at the other player and then, with
/// that on the stack, at a 2/6 creature of the other player's. The second
/// resolves first (CR 117.7): it mills the first three cards, and the
/// creature is dealt as much as the greatest among those; then the first
/// mills the other three, and the player is dealt as much as the greatest
/// among them, the cards already milled being none of its own.
fn heretics_punishment_twice((library, whose): (&'static [Worth; 6], u8)) {
    let (mut registry, mut state, card) = board(Box::new(HereticsPunishment));
    let punishment = on_the_battlefield(&mut state, &registry, card, whose);
    let creature = a_creature_of(&mut state, &mut registry, A_STOUT_CREATURE, 1 - whose);
    the_library_is(&mut state, &mut registry, whose, library);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);

    let at = [Punished::ACreatureOf(1 - whose, A_STOUT_CREATURE), Punished::ThePlayer(1 - whose)];
    is_paid_for(&mut state, &registry, &mut expected, punishment, PUNISHES, Some(&Target::Player(PlayerId(1 - whose))));
    is_paid_for(&mut state, &registry, &mut expected, punishment, PUNISHES, Some(&Target::Object(creature)));
    for (three, struck) in library.chunks(3).zip(at) {
        the_top_resolves(&mut state, &registry, &mut expected);
        assert!(mills(&mut expected, whose, 3) == 3);
        is_dealt(&mut expected, struck, creature, three.iter().map(|card| card.mana_value()).max().expect("three cards"));
        assert!(state.awaiting_action.is_none() && the_same(&everything(&state, &registry), &expected));
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// Heretic's Punishment under the player `whose` names, a creature and a
/// planeswalker of each player's beside it, an artifact and a land, and
/// the other player with Witchbane Orb ("You have hexproof.") if
/// `hidden`. For its printed cost its ability is offered at each creature,
/// each planeswalker and each player, and at no other permanent (CR 115.4:
/// "These targets may be creatures, players, planeswalkers, or battles.
/// Other game objects, such as noncreature artifacts or spells, can't be
/// chosen."), itself among those it is not; and with the Orb not at the
/// other player (702.11c) ([`is_aimed_only_at`]). It is not activated for
/// one mana less, nor for four mana with none of it red
/// ([`is_not_activated`]).
fn heretics_punishment_is_not_activated((hidden, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(HereticsPunishment));
    let punishment = on_the_battlefield(&mut state, &registry, card, whose);
    let mut at = [const { Target::Player(PlayerId(0)) }; 6];
    (at[0], at[1]) = (Target::Player(PlayerId(whose)), Target::Player(PlayerId(1 - whose)));
    let kinds = [(Permanent::Creature, whose), (Permanent::Creature, 1 - whose), (Permanent::Planeswalker, whose), (Permanent::Planeswalker, 1 - whose)];
    for (slot, (what, of)) in at[2..].iter_mut().zip(kinds) {
        *slot = Target::Object(a_permanent(&mut state, &mut registry, what, (of, of)));
    }
    let mut not = [Target::Object(punishment), Target::Object(punishment), Target::Object(punishment)];
    for (slot, what) in not[1..].iter_mut().zip([Permanent::Artifact, Permanent::Land]) {
        *slot = Target::Object(a_permanent(&mut state, &mut registry, what, (1 - whose, 1 - whose)));
    }
    if hidden {
        let orb = registry.the_card(Box::new(WitchbaneOrb));
        on_the_battlefield(&mut state, &registry, orb, 1 - whose);
        at.swap(1, 0);
        not[0] = at[0].clone();
    }
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    is_aimed_only_at(&mut state, &registry, punishment, PUNISHES, if hidden { &at[1..] } else { &at }, &not);
    for why in [Refused::ForOneManaLess, Refused::ForManaOfNoColour] {
        state.players[usize::from(whose)].mana_pool.empty();
        is_not_activated(&mut state, &registry, punishment, PUNISHES, Some(at[1].clone()), why);
    }
    std::mem::forget((registry, state, at, not));
}

through_the_stack! {
    heretics_punishment_deals_the_greatest_when_it_is_first: heretics_punishment((Punishment::Resolves, &[Worth::Five, Worth::Nothing, Worth::Two], Punished::ThePlayer(1), 0));
    heretics_punishment_deals_the_greatest_when_it_is_second: heretics_punishment((Punishment::Resolves, &[Worth::One, Worth::Three, Worth::Two], Punished::ThePlayer(1), 0));
    heretics_punishment_deals_the_greatest_when_it_is_third_and_not_a_greater_fourth: heretics_punishment((Punishment::Resolves, &[Worth::Nothing, Worth::Two, Worth::Three, Worth::Five], Punished::ThePlayer(1), 0));
    heretics_punishment_of_the_second_player_deals_the_greatest: heretics_punishment((Punishment::Resolves, &[Worth::Two, Worth::Three, Worth::One, Worth::Five], Punished::ThePlayer(0), 1));
    heretics_punishment_deals_its_own_controller_the_greatest: heretics_punishment((Punishment::Resolves, &[Worth::Two, Worth::Five, Worth::Three], Punished::ThePlayer(0), 0));
    heretics_punishment_with_three_lands_deals_a_player_nothing: heretics_punishment((Punishment::Resolves, &[Worth::Nothing, Worth::Nothing, Worth::Nothing, Worth::Five], Punished::ThePlayer(1), 0));
    heretics_punishment_with_three_lands_deals_a_creature_nothing: heretics_punishment((Punishment::Resolves, &[Worth::Nothing, Worth::Nothing, Worth::Nothing], Punished::ACreatureOf(1, A_CREATURE), 0));
    heretics_punishment_takes_the_x_of_a_card_as_none: heretics_punishment((Punishment::Resolves, &[Worth::Nothing, Worth::OneAndX, Worth::Nothing], Punished::ThePlayer(1), 0));
    heretics_punishment_takes_a_two_faced_card_by_its_front: heretics_punishment((Punishment::Resolves, &[Worth::One, Worth::Nothing, Worth::TwoOnItsFront], Punished::ThePlayer(1), 0));
    heretics_punishment_with_no_library_deals_nothing: heretics_punishment((Punishment::Resolves, &[], Punished::ACreatureOf(1, A_CREATURE), 0));
    heretics_punishment_with_a_library_of_one_deals_that_one: heretics_punishment((Punishment::Resolves, &[Worth::Three], Punished::ThePlayer(1), 0));
    heretics_punishment_with_a_library_of_two_deals_the_greater: heretics_punishment((Punishment::Resolves, &[Worth::Two, Worth::Five], Punished::ThePlayer(1), 1));
    heretics_punishment_destroys_a_creature: heretics_punishment((Punishment::Resolves, &[Worth::Two, Worth::One, Worth::Nothing], Punished::ACreatureOf(1, A_CREATURE), 0));
    heretics_punishment_destroys_its_controllers_own_creature: heretics_punishment((Punishment::Resolves, &[Worth::Three, Worth::One, Worth::Nothing], Punished::ACreatureOf(0, A_CREATURE), 0));
    heretics_punishment_deals_a_creature_less_than_it_dies_of: heretics_punishment((Punishment::Resolves, &[Worth::One, Worth::Nothing, Worth::Five], Punished::ACreatureOf(0, A_STOUT_CREATURE), 1));
    heretics_punishment_takes_loyalty_from_a_planeswalker: heretics_punishment((Punishment::Resolves, &[Worth::Two, Worth::One, Worth::Nothing], Punished::ThePlaneswalkerOf(1), 0));
    heretics_punishment_takes_the_last_loyalty_of_a_planeswalker: heretics_punishment((Punishment::Resolves, &[Worth::Three, Worth::One, Worth::Nothing], Punished::ThePlaneswalkerOf(1), 0));
    heretics_punishment_of_the_second_player_deals_a_planeswalker_more_than_its_loyalty: heretics_punishment((Punishment::Resolves, &[Worth::One, Worth::Five, Worth::Nothing], Punished::ThePlaneswalkerOf(0), 1));
    heretics_punishment_is_activated_in_the_other_players_turn: heretics_punishment((Punishment::InTheOtherPlayersTurn, &[Worth::One, Worth::Three, Worth::Nothing], Punished::ACreatureOf(1, A_CREATURE), 0));
    heretics_punishment_mills_its_controller_and_not_its_owner: heretics_punishment((Punishment::OwnedByTheOther, &[Worth::One, Worth::Three, Worth::Nothing], Punished::ThePlayer(1), 0));
    heretics_punishment_mills_nothing_once_its_target_is_gone: heretics_punishment((Punishment::TheTargetGoneInResponse, &[Worth::One, Worth::Three, Worth::Nothing], Punished::ACreatureOf(1, A_CREATURE), 0));
    heretics_punishment_mills_nothing_once_its_controllers_creature_is_gone: heretics_punishment((Punishment::TheTargetGoneInResponse, &[Worth::One, Worth::Three, Worth::Nothing], Punished::ACreatureOf(1, A_CREATURE), 1));
    heretics_punishment_mills_nothing_once_its_target_has_hexproof: heretics_punishment((Punishment::TheTargetHiddenInResponse, &[Worth::One, Worth::Three, Worth::Nothing], Punished::ACreatureOf(1, A_CREATURE), 0));
    heretics_punishment_destroyed_in_response_deals_a_player_its_damage: heretics_punishment((Punishment::TheEnchantmentGoneInResponse, &[Worth::One, Worth::Three, Worth::Nothing], Punished::ThePlayer(1), 0));
    heretics_punishment_destroyed_in_response_deals_a_creature_its_damage: heretics_punishment((Punishment::TheEnchantmentGoneInResponse, &[Worth::One, Worth::Three, Worth::Nothing], Punished::ACreatureOf(0, A_STOUT_CREATURE), 1));
    heretics_punishment_activated_twice_deals_the_greatest_of_each_three: heretics_punishment_twice((&[Worth::Nothing, Worth::Two, Worth::One, Worth::Five, Worth::One, Worth::Three], 0));
    heretics_punishment_of_the_second_player_activated_twice_deals_the_greatest_of_each_three: heretics_punishment_twice((&[Worth::Five, Worth::Two, Worth::One, Worth::One, Worth::Nothing, Worth::Two], 1));
    heretics_punishment_is_aimed_at_any_target_for_its_printed_cost: heretics_punishment_is_not_activated((false, 0));
    heretics_punishment_of_the_second_player_is_aimed_at_any_target_for_its_printed_cost: heretics_punishment_is_not_activated((false, 1));
    heretics_punishment_is_not_aimed_at_a_player_with_hexproof: heretics_punishment_is_not_activated((true, 0));
}

/// Mindshrieker's ability, the name of its card and which of the
/// abilities the Oracle prints for it that is.
const SHRIEKS: (&str, usize) = ("Mindshrieker", 0);

/// How a row of [`mindshrieker`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Shriek {
    /// In its controller's main phase, and it resolves.
    Resolves,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// The Mindshrieker is tapped, and came under its controller's
    /// control this turn.
    TappedAndNew,
    /// Activated again with the first on the stack.
    InResponseToItself,
    /// Activated again once the first has resolved.
    OnceMore,
    /// The other player's Doom Blade destroys the Mindshrieker with its
    /// ability on the stack.
    GoneInResponse,
    /// In the second player's end step, and the turn ends.
    UntilEndOfTurn,
}

/// Mindshrieker, a 1/1 with flying and "{2}: Target player mills a card.
/// This creature gets +X/+X until end of turn, where X is the milled
/// card's mana value.", under the player `whose` names. The library of
/// the player `at` names is `library`, the first card on top; the other
/// library is three cards for {3}{G}{G}. Its controller activates it at
/// the player `at` names ([`is_paid_for`]), and no card is milled before
/// anyone may respond.
///
/// Each player passes and it resolves. The top card of that player's
/// library, and that card only, is in that player's graveyard, and the
/// Mindshrieker has as much more power and toughness as the card's mana
/// value: 0 of a land card (CR 202.3a), the front face's of a double-faced
/// one (712.6a), 1 of a card for {X}{R} (202.3e). With no card in that
/// library none is milled and it has no more (107.2: "If anything needs to
/// use a number that can't be determined, either as a result or in a
/// calculation, it uses 0 instead."), and that player has not lost.
/// Nothing else of the game has changed, and it has flying and no other
/// keyword. Its cost has no {T} in it, and a tapped Mindshrieker that
/// arrived this turn has its ability all the same.
///
/// Activated again in response to itself, or once it has resolved, the
/// next card is milled for the second to resolve, and it has the bonus of
/// each. Destroyed in response, the ability resolves without it (113.7a):
/// the card is milled, and the card in the graveyard, a new object
/// (400.7), has nothing. In the next turn it is a 1/1 again (514.2).
fn mindshrieker((how, library, at, whose): (Shriek, &'static [Worth], u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(Mindshrieker));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let shrieker = on_the_battlefield(&mut state, &registry, card, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    the_library_is(&mut state, &mut registry, at, library);
    the_library_is(&mut state, &mut registry, 1 - at, &[Worth::Five, Worth::Five, Worth::Five]);
    let blade = (how == Shriek::GoneInResponse).then(|| an_answer_of(&mut state, &mut registry, Box::new(DoomBlade), other));
    if how == Shriek::TappedAndNew {
        let o = state.get_object_mut(shrieker).expect("just created");
        (o.tapped, o.summoning_sick) = (true, true);
    }
    if how == Shriek::UntilEndOfTurn {
        before_the_turn_of(&mut state, 0);
        comes_to_have_priority(&mut state, &registry, you);
    } else {
        has_priority_in_a_main_phase_of(&mut state, &registry, you, if how == Shriek::InTheOtherPlayersTurn { other } else { whose });
    }
    let mut expected = everything(&state, &registry);

    let target = Target::Player(PlayerId(at));
    is_paid_for(&mut state, &registry, &mut expected, shrieker, SHRIEKS, Some(&target));
    if how == Shriek::InResponseToItself {
        is_paid_for(&mut state, &registry, &mut expected, shrieker, SHRIEKS, Some(&target));
    }
    if let Some(blade) = blade {
        is_answered_by(&mut state, &registry, &mut expected, other, (blade, "Doom Blade"), Some(shrieker), Some(shrieker));
        assert!(the_same(&everything(&state, &registry), &expected));
    }
    let times = if matches!(how, Shriek::InResponseToItself | Shriek::OnceMore) { 2 } else { 1 };
    let mut bonus = 0;
    for n in 0..times {
        if how == Shriek::OnceMore && n == 1 {
            is_paid_for(&mut state, &registry, &mut expected, shrieker, SHRIEKS, Some(&target));
        }
        the_top_resolves(&mut state, &registry, &mut expected);
        let milled = mills(&mut expected, at, 1);
        assert!(milled == usize::from(n < library.len()));
        if how == Shriek::GoneInResponse {
            assert!(state.until_end_of_turn.is_empty());
        } else {
            let x = library.get(n).map_or(0, |card| i32::try_from(card.mana_value()).expect("a little"));
            bonus += x;
            gets(&mut expected, shrieker, (x, x));
            expected.effects_until_end_of_turn = state.until_end_of_turn.len();
            has_only(&state, &registry, shrieker, &[Keyword::Flying]);
        }
        assert!(state.awaiting_action.is_none() && the_same(&everything(&state, &registry), &expected));
    }
    nothing_has_triggered(&state, &registry, &expected);
    if how == Shriek::UntilEndOfTurn {
        the_upkeep_begins(&mut state, &registry, &mut expected, 0);
        gets(&mut expected, shrieker, (-bonus, -bonus));
        no_effect_lasts(&state, &mut expected);
        nothing_has_triggered(&state, &registry, &expected);
        has_what_is_printed(&state, &registry, shrieker, oracle::printed("Mindshrieker"));
    }
    std::mem::forget((registry, state));
}

/// Mindshrieker under the player `whose` names, with a creature and a
/// planeswalker of each player's beside it, and Witchbane Orb ("You have
/// hexproof.") under the player `hidden` names, if any. For its printed
/// cost its ability is offered at each player and at nothing else, no
/// creature and no planeswalker, itself among those it is not
/// ([`is_aimed_only_at`]); with the Orb of the other player's not at that
/// player, and with an Orb of its controller's at both, for hexproof on a
/// player means "You can't be the target of spells or abilities your
/// opponents control." (CR 702.11c). It is not activated for one mana
/// less ([`is_not_activated`]).
fn mindshrieker_is_not_activated((hidden, whose): (Option<u8>, u8)) {
    let (mut registry, mut state, card) = board(Box::new(Mindshrieker));
    let shrieker = on_the_battlefield(&mut state, &registry, card, whose);
    let mut not = [const { Target::Player(PlayerId(0)) }; 6];
    not[0] = Target::Object(shrieker);
    let kinds = [(Permanent::Creature, whose), (Permanent::Creature, 1 - whose), (Permanent::Planeswalker, whose), (Permanent::Planeswalker, 1 - whose)];
    for (slot, (what, of)) in not[1..].iter_mut().zip(kinds) {
        *slot = Target::Object(a_permanent(&mut state, &mut registry, what, (of, of)));
    }
    if let Some(player) = hidden {
        let orb = registry.the_card(Box::new(WitchbaneOrb));
        on_the_battlefield(&mut state, &registry, orb, player);
    }
    let at = [Target::Player(PlayerId(whose)), Target::Player(PlayerId(1 - whose))];
    not[5] = at[1].clone();
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    if hidden == Some(1 - whose) {
        is_aimed_only_at(&mut state, &registry, shrieker, SHRIEKS, &at[..1], &not);
    } else {
        is_aimed_only_at(&mut state, &registry, shrieker, SHRIEKS, &at, &not[..5]);
    }
    state.players[usize::from(whose)].mana_pool.empty();
    is_not_activated(&mut state, &registry, shrieker, SHRIEKS, Some(at[0].clone()), Refused::ForOneManaLess);
    std::mem::forget((registry, state, at, not));
}

through_the_stack! {
    mindshrieker_mills_the_other_player_a_card_for_three: mindshrieker((Shriek::Resolves, &[Worth::Three, Worth::Five], 1, 0));
    mindshrieker_mills_its_controller_a_card_for_two: mindshrieker((Shriek::Resolves, &[Worth::Two, Worth::Five], 0, 0));
    mindshrieker_of_the_second_player_mills_the_first_player_a_card_for_five: mindshrieker((Shriek::Resolves, &[Worth::Five, Worth::Nothing], 0, 1));
    mindshrieker_of_the_second_player_mills_them_a_card_for_one: mindshrieker((Shriek::Resolves, &[Worth::One, Worth::Five], 1, 1));
    mindshrieker_gets_nothing_of_a_land: mindshrieker((Shriek::Resolves, &[Worth::Nothing, Worth::Five], 1, 0));
    mindshrieker_gets_one_of_a_card_for_x_and_red: mindshrieker((Shriek::Resolves, &[Worth::OneAndX, Worth::Five], 1, 0));
    mindshrieker_gets_the_front_of_a_two_faced_card: mindshrieker((Shriek::Resolves, &[Worth::TwoOnItsFront, Worth::Five], 1, 0));
    mindshrieker_gets_nothing_of_a_player_with_no_library: mindshrieker((Shriek::Resolves, &[], 1, 0));
    mindshrieker_mills_the_last_card_of_a_library: mindshrieker((Shriek::Resolves, &[Worth::Three], 0, 0));
    mindshrieker_mills_in_the_other_players_turn: mindshrieker((Shriek::InTheOtherPlayersTurn, &[Worth::Two, Worth::Five], 1, 0));
    mindshrieker_tapped_the_turn_it_arrives_has_its_ability: mindshrieker((Shriek::TappedAndNew, &[Worth::Three, Worth::Five], 1, 0));
    mindshrieker_in_response_to_itself_gets_each_card: mindshrieker((Shriek::InResponseToItself, &[Worth::Three, Worth::One, Worth::Five], 1, 0));
    mindshrieker_of_the_second_player_in_response_to_itself_gets_each_card: mindshrieker((Shriek::InResponseToItself, &[Worth::Nothing, Worth::Two, Worth::Five], 1, 1));
    mindshrieker_in_response_to_itself_gets_nothing_of_the_library_it_emptied: mindshrieker((Shriek::InResponseToItself, &[Worth::Two], 1, 0));
    mindshrieker_activated_twice_gets_each_card: mindshrieker((Shriek::OnceMore, &[Worth::Two, Worth::Three, Worth::Five], 1, 0));
    mindshrieker_destroyed_in_response_mills_the_card_all_the_same: mindshrieker((Shriek::GoneInResponse, &[Worth::Three, Worth::Five], 1, 0));
    mindshrieker_of_the_second_player_destroyed_in_response_mills_the_card_all_the_same: mindshrieker((Shriek::GoneInResponse, &[Worth::Three, Worth::Five], 1, 1));
    mindshrieker_is_as_printed_in_the_next_turn: mindshrieker((Shriek::UntilEndOfTurn, &[Worth::Three, Worth::Five], 1, 0));
    mindshrieker_of_the_second_player_is_as_printed_in_the_next_turn: mindshrieker((Shriek::UntilEndOfTurn, &[Worth::Two, Worth::Five], 0, 1));
    mindshrieker_is_aimed_only_at_a_player_for_its_printed_cost: mindshrieker_is_not_activated((None, 0));
    mindshrieker_of_the_second_player_is_aimed_only_at_a_player_for_its_printed_cost: mindshrieker_is_not_activated((None, 1));
    mindshrieker_is_not_aimed_at_the_other_player_with_hexproof: mindshrieker_is_not_activated((Some(1), 0));
    mindshrieker_is_aimed_at_its_controller_with_hexproof: mindshrieker_is_not_activated((Some(0), 0));
}

/// Moorland Haunt's second ability, the name of its card and which of the
/// abilities the Oracle prints for it that is.
const HAUNTS: (&str, usize) = ("Moorland Haunt", 1);

/// A 2/2 artifact creature card that prints nothing else: a creature card
/// like any other.
const AN_AUTOMATON: Plain = Plain { name: "Plain Automaton", types: &[CardType::Artifact, CardType::Creature], ..A_CREATURE };

/// Three creature cards, or the first so many, in the graveyard of the
/// player `whose` names, a sorcery card under them and an artifact card
/// over the first; a creature of theirs on the battlefield and a creature
/// card in their hand; and a creature card in the other player's
/// graveyard. The creature cards of their graveyard: what the cost of
/// Moorland Haunt's ability may exile (CR 109.2a).
fn a_graveyard_of(state: &mut GameState, registry: &mut CardRegistry, whose: u8, cards: usize) -> ([ObjectId; 3], ObjectId) {
    let sorcery = in_the_graveyard(state, registry, A_SORCERY_CARD, whose);
    let mut creatures = [sorcery; 3];
    for (n, slot) in creatures.iter_mut().take(cards).enumerate() {
        *slot = in_the_graveyard(state, registry, if n == 1 { AN_AUTOMATON } else { A_CREATURE }, whose);
        if n == 0 {
            in_the_graveyard(state, registry, Permanent::Artifact.card(), whose);
        }
    }
    a_creature_of(state, registry, A_CREATURE, whose);
    a_card_of(state, registry, A_CREATURE, whose, Zone::Hand);
    let theirs = in_the_graveyard(state, registry, A_CREATURE, 1 - whose);
    (creatures, theirs)
}

/// The player with priority, their pool empty, is given {W}{U}, is offered
/// the second ability of `haunt` and plays it, exiling `exiled` for it.
/// With one creature card in `cards`, those of their graveyard, that is
/// the one; with more the engine asks them which, offering each of
/// `cards` and nothing else, and they may not answer with `not`, a card
/// it does not offer, nor with none: the question stands, the game being
/// as it was, each of the cards in the graveyard still.
///
/// Then the Haunt is tapped, the mana is spent, that card is in exile and
/// no other card has moved, all of it the cost (CR 602.2b, 601.2h); and
/// the ability is on the stack, theirs, and they have priority. `expected`
/// is changed to that, and the whole game is as it says: there is no
/// token yet.
fn is_haunted(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, haunt: ObjectId, cards: &[ObjectId], exiled: ObjectId, not: ObjectId) {
    let you = state.priority_player.expect("someone has priority");
    let depth = state.stack.len();
    assert!(state.players[usize::from(you.0)].mana_pool.total() == 0);
    mana_for_symbols(state, you, oracle::ability_cost(HAUNTS.0, HAUNTS.1));
    let ability = the_ability(state, registry, haunt, None).expect("the engine offers the ability");
    assert!(ability == the_activation(haunt, HAUNTS.1));
    play(state, registry, &ability);
    if cards.len() > 1 {
        let asked = everything(state, registry);
        assert!(asked.asked);
        for answer in [Some(not), None, Some(exiled)] {
            match &state.awaiting_action {
                Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseTarget { options, optional, .. } }) => {
                    assert!(*player == you && *source == haunt && !*optional && options.len() == cards.len());
                    assert!(cards.iter().all(|card| options.contains(&Target::Object(*card))));
                }
                _ => panic!("the engine asks which card is exiled"),
            }
            assert!(the_same(&everything(state, registry), &asked) && cards.iter().all(|card| state.get_object(*card).expect("a card").zone == Zone::Graveyard));
            let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(answer.map(Target::Object)) };
            play(state, registry, &answer);
            std::mem::forget(answer);
        }
    }
    assert!(state.stack.len() == depth + 1 && state.awaiting_action.is_none());
    assert!(matches!(&state.stack[depth], StackEntry::Ability { source_id, activator, targets, .. } if *source_id == haunt && *activator == you && targets.is_empty()));
    expected.of(haunt).tapped = true;
    expected.leaves_the_graveyard(exiled, you.0);
    expected.goes_to(exiled, Zone::Exile);
    expected.stack = depth + 1;
    expected.priority = Some(you);
    assert!(the_same(&everything(state, registry), expected));
    std::mem::forget(ability);
}

/// What a token with flying of a row is: its name, its power and
/// toughness, its colour and its creature type. "If the spell or ability
/// doesn't specify the name of the token, its name is the same as its
/// subtype(s) plus the word "Token."" (CR 111.4).
type Winged = (&'static str, (i32, i32), Color, &'static str);
/// "a 1/1 white Spirit creature token with flying"
const A_SPIRIT: Winged = ("Spirit Token", (1, 1), Color::White, "Spirit");
/// "a 5/5 black Demon creature token with flying"
const A_DEMON: Winged = ("Demon Token", (5, 5), Color::Black, "Demon");

/// The ability on the top of the stack resolves: it creates one `token`
/// for the player `whose` names, and nothing else of the game changes.
/// `expected` is changed to that. The token.
fn a_token_is_made(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, whose: u8, (name, size, color, subtype): Winged) -> ObjectId {
    let last = the_newest(state);
    the_top_resolves(state, registry, expected);
    are_new_tokens(state, registry, expected, (last, 1, whose), size, color, subtype, &[Keyword::Flying]);
    let token = ObjectId(last.0 + 1);
    is_named(state, registry, token, name, color);
    nothing_has_triggered(state, registry, expected);
    token
}

/// `token`, made for the player `whose` names in the other player's end
/// step, in the upkeep after it. It is no longer new (CR 302.6) and
/// attacks this turn, and the engine offers `blocker`, the other player's one
/// creature, as a blocker of it exactly if it `may` be one: "A creature
/// with flying can't be blocked except by creatures with flying and/or
/// reach." (702.9b). The game comes to the combat damage step, and
/// `expected` is changed to all of it but what the damage did.
fn attacks_this_turn(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, token: ObjectId, (blocker, may): (ObjectId, bool), whose: u8) {
    for step in [Step::Draw, Step::PrecombatMain, Step::BeginCombat] {
        the_step_ends(state, registry, step);
        to_the_next_decision(state, registry);
    }
    expected.takes_the_top_card(whose, Zone::Hand);
    is_declared_an_attacker(state, registry, expected, token);
    is_declared_to_block(state, registry, expected, (blocker, token), may);
    nothing_has_triggered(state, registry, expected);
    the_step_ends(state, registry, Step::CombatDamage);
    to_the_next_decision(state, registry);
    expected.step = Step::CombatDamage;
}

/// How a row of [`moorland_haunt`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Haunting {
    /// In its controller's main phase, and it resolves.
    Resolves,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// The turn the Haunt came under its controller's control.
    TheTurnItArrives,
    /// The Haunt is the other player's card.
    OwnedByTheOther,
    /// The Haunt is destroyed with its ability on the stack.
    GoneInResponse,
}

/// Moorland Haunt, "{W}{U}, {T}, Exile a creature card from your
/// graveyard: Create a 1/1 white Spirit creature token with flying.",
/// under the player `whose` names, whose graveyard has `cards` creature
/// cards in it, and other cards ([`a_graveyard_of`]). They activate it,
/// exiling the one of them `which` names, counted from none
/// ([`is_haunted`]); each player passes, and they have the token
/// ([`a_token_is_made`]).
///
/// So in either player's turn (CR 117.1b), and the turn the Haunt
/// arrives, a land being no creature (302.6). "Your graveyard" is that of
/// the player who activates it, whoever owns the card (109.5). Destroyed
/// in response, by the other player's Ghost Quarter, the Haunt has its
/// ability resolve as it would have (113.7a).
fn moorland_haunt((how, (cards, which), whose): (Haunting, (usize, usize), u8)) {
    let (mut registry, mut state, card) = board(Box::new(MoorlandHaunt));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let haunt = on_the_battlefield(&mut state, &registry, card, whose);
    let (creatures, theirs) = a_graveyard_of(&mut state, &mut registry, whose, cards);
    let quarter = (how == Haunting::GoneInResponse).then(|| a_quarter(&mut state, &mut registry, other));
    let o = state.get_object_mut(haunt).expect("just created");
    o.summoning_sick = how == Haunting::TheTurnItArrives;
    if how == Haunting::OwnedByTheOther {
        o.owner = PlayerId(other);
    }
    has_priority_in_a_main_phase_of(&mut state, &registry, you, if how == Haunting::InTheOtherPlayersTurn { other } else { whose });
    let mut expected = everything(&state, &registry);

    is_haunted(&mut state, &registry, &mut expected, haunt, &creatures[..cards], creatures[which], theirs);
    if let Some(quarter) = quarter {
        is_quartered(&mut state, &registry, &mut expected, quarter, haunt);
    }
    a_token_is_made(&mut state, &registry, &mut expected, whose, A_SPIRIT);
    std::mem::forget((registry, state));
}

/// Moorland Haunt of the player `whose` names, for {W}{U}, with no
/// creature card in their graveyard: not at first, a creature card being in
/// the other player's graveyard, on the battlefield and in their hand
/// ([`a_graveyard_of`]); or, `first`, once the only one has been exiled for
/// another Haunt, whether that one's ability is still on the stack or has
/// resolved. The cost cannot be paid (CR 118.3), and the engine does not
/// offer the ability; played all the same nothing changes.
fn moorland_haunt_with_no_creature_card((first, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(MoorlandHaunt));
    let you = PlayerId(whose);
    let haunt = on_the_battlefield(&mut state, &registry, card, whose);
    let another = on_the_battlefield(&mut state, &registry, card, whose);
    let (creatures, theirs) = a_graveyard_of(&mut state, &mut registry, whose, usize::from(first));
    has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
    let mut expected = everything(&state, &registry);
    if first {
        is_haunted(&mut state, &registry, &mut expected, another, &creatures[..1], creatures[0], theirs);
    }
    let cost = oracle::ability_cost(HAUNTS.0, HAUNTS.1);
    for resolved in [false, true] {
        if resolved && first {
            a_token_is_made(&mut state, &registry, &mut expected, whose, A_SPIRIT);
        }
        mana_for_symbols(&mut state, you, cost);
        expected.players[usize::from(whose)].mana = 2;
        assert!(abilities_offered(&state, &registry, haunt) == 0);
        play(&mut state, &registry, &the_activation(haunt, HAUNTS.1));
        assert!(state.awaiting_action.is_none() && the_same(&everything(&state, &registry), &expected));
        state.players[usize::from(whose)].mana_pool.empty();
        expected.players[usize::from(whose)].mana = 0;
    }
    std::mem::forget((registry, state));
}

/// Moorland Haunt of the player `whose` names with a creature card in
/// their graveyard. Its second ability is offered for {W}{U}, and is not
/// activated for one mana less, nor for two mana with none of it white, or
/// blue, or either, nor with the Haunt tapped ([`is_not_paid_for_with`],
/// [`is_not_activated`]); and the card is still in the graveyard.
fn moorland_haunt_is_not_activated(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(MoorlandHaunt));
    let haunt = on_the_battlefield(&mut state, &registry, card, whose);
    let (creatures, _) = a_graveyard_of(&mut state, &mut registry, whose, 1);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    for mana in [[ManaType::White, ManaType::Colorless], [ManaType::Blue, ManaType::Colorless], [ManaType::Colorless, ManaType::Colorless], [ManaType::White, ManaType::White]] {
        is_not_paid_for_with(&mut state, &registry, haunt, HAUNTS, None, &mana);
        state.players[usize::from(whose)].mana_pool.empty();
    }
    for why in [Refused::ForOneManaLess, Refused::Tapped] {
        is_not_activated(&mut state, &registry, haunt, HAUNTS, None, why);
        state.players[usize::from(whose)].mana_pool.empty();
    }
    assert!(state.get_object(creatures[0]).expect("a card").zone == Zone::Graveyard);
    std::mem::forget((registry, state));
}

/// The Spirit of the player `whose` names, made by Moorland Haunt in the
/// other player's end step, attacks in the turn after it, the other
/// player's one creature being of the plain card `card`, which `may` block
/// it or may not ([`attacks_this_turn`]). Unblocked, the Spirit
/// deals the other player 1 damage; blocked by a 2/2, it is destroyed, and
/// is no more, being a token (CR 704.5g, 704.5d).
fn moorland_haunt_spirit_attacks((card, may, whose): (Plain, bool, u8)) {
    let (mut registry, mut state, haunts) = board(Box::new(MoorlandHaunt));
    let haunt = on_the_battlefield(&mut state, &registry, haunts, whose);
    let exiled = in_the_graveyard(&mut state, &mut registry, A_CREATURE, whose);
    let blocker = a_creature_of(&mut state, &mut registry, card, 1 - whose);
    a_library(&mut state, &mut registry, whose, 2);
    before_the_turn_of(&mut state, whose);
    comes_to_have_priority(&mut state, &registry, PlayerId(whose));
    let mut expected = everything(&state, &registry);

    is_haunted(&mut state, &registry, &mut expected, haunt, &[exiled], exiled, blocker);
    let spirit = a_token_is_made(&mut state, &registry, &mut expected, whose, A_SPIRIT);
    the_upkeep_begins(&mut state, &registry, &mut expected, whose);
    attacks_this_turn(&mut state, &registry, &mut expected, spirit, (blocker, may), whose);
    if may {
        expected.of(blocker).damage = 1;
        expected.objects[usize::try_from(spirit.0).expect("a small id")] = None;
        expected.a_creature_died = true;
    } else {
        expected.players[usize::from(1 - whose)].life -= 1;
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    moorland_haunt_exiles_the_one_creature_card_for_a_spirit: moorland_haunt((Haunting::Resolves, (1, 0), 0));
    moorland_haunt_of_the_second_player_exiles_the_one_creature_card_for_a_spirit: moorland_haunt((Haunting::Resolves, (1, 0), 1));
    moorland_haunt_exiles_the_first_of_two_creature_cards: moorland_haunt((Haunting::Resolves, (2, 0), 0));
    moorland_haunt_exiles_the_artifact_creature_card_of_two: moorland_haunt((Haunting::Resolves, (2, 1), 0));
    moorland_haunt_of_the_second_player_exiles_the_last_of_three_creature_cards: moorland_haunt((Haunting::Resolves, (3, 2), 1));
    moorland_haunt_makes_a_spirit_in_the_other_players_turn: moorland_haunt((Haunting::InTheOtherPlayersTurn, (1, 0), 0));
    moorland_haunt_exiles_the_card_named_in_the_other_players_turn: moorland_haunt((Haunting::InTheOtherPlayersTurn, (3, 1), 0));
    moorland_haunt_makes_a_spirit_the_turn_it_arrives: moorland_haunt((Haunting::TheTurnItArrives, (1, 0), 0));
    moorland_haunt_exiles_from_its_controllers_graveyard_and_not_its_owners: moorland_haunt((Haunting::OwnedByTheOther, (2, 1), 0));
    moorland_haunt_destroyed_in_response_makes_a_spirit: moorland_haunt((Haunting::GoneInResponse, (1, 0), 0));
    moorland_haunt_of_the_second_player_destroyed_in_response_makes_a_spirit: moorland_haunt((Haunting::GoneInResponse, (2, 1), 1));
    moorland_haunt_is_not_activated_with_no_creature_card_in_its_controllers_graveyard: moorland_haunt_with_no_creature_card((false, 0));
    moorland_haunt_of_the_second_player_is_not_activated_with_no_creature_card_in_their_graveyard: moorland_haunt_with_no_creature_card((false, 1));
    moorland_haunt_is_not_activated_once_the_only_creature_card_is_exiled: moorland_haunt_with_no_creature_card((true, 0));
    moorland_haunt_is_not_activated_for_other_mana_or_tapped: moorland_haunt_is_not_activated(0);
    moorland_haunt_of_the_second_player_is_not_activated_for_other_mana_or_tapped: moorland_haunt_is_not_activated(1);
    moorland_haunt_makes_a_spirit_a_creature_on_the_ground_does_not_block: moorland_haunt_spirit_attacks((A_CREATURE, false, 0));
    moorland_haunt_of_the_second_player_makes_a_spirit_a_creature_on_the_ground_does_not_block: moorland_haunt_spirit_attacks((A_CREATURE, false, 1));
    moorland_haunt_makes_a_spirit_a_creature_with_flying_blocks: moorland_haunt_spirit_attacks((A_FLIER, true, 0));
}

/// A 2/2 creature card with flying that prints nothing else.
const A_FLIER: Plain = Plain { name: "Plain Flier", keywords: &[Keyword::Flying], ..A_CREATURE };

/// Which creature has died in a row of Skirsdag High Priest.
#[derive(Clone, Copy)]
enum Death {
    /// A creature of the Priest's controller.
    Yours,
    /// A creature of the other player's.
    Theirs,
    /// A creature token of the Priest's controller.
    YourToken,
    /// A creature token of the other player's.
    TheirToken,
}

/// The creature `death` names dies, of lethal damage (CR 704.5g), the
/// Priest being of the player `whose` names. A token dies as a card does:
/// "The term dies means "is put into a graveyard from the battlefield.""
/// (700.4), and it is put there before it ceases to exist (704.5d).
fn a_death(state: &mut GameState, registry: &mut CardRegistry, whose: u8, death: Death) {
    let of = if matches!(death, Death::Yours | Death::YourToken) { whose } else { 1 - whose };
    if matches!(death, Death::Yours | Death::Theirs) {
        a_creature_dies(state, registry, of);
        return;
    }
    let made = state.create_token("Plain Token", PlayerId(of), 1, 1, Vec::new(), vec![CardType::Creature], Vec::new(), registry);
    state.get_object_mut(made[0]).expect("just created").damage_marked = 1;
    to_the_next_decision(state, registry);
    assert!(state.get_object(made[0]).is_none() && state.creature_died_this_turn);
    std::mem::forget(made);
}

/// The permanents of a row of Skirsdag High Priest.
struct Rite {
    /// The Priest, a 1/2.
    priest: ObjectId,
    /// Untapped creatures of the same player's, the first so many: a plain
    /// creature, an artifact creature and a second Skirsdag High Priest.
    others: [ObjectId; 3],
    /// What may not be tapped for the Priest: itself, a tapped creature
    /// and an artifact of the same player's, and an untapped creature of
    /// the other player's.
    not: [ObjectId; 4],
}

/// Skirsdag High Priest under the player `whose` names, there since before
/// this turn, with the first `n` of the other creatures of [`Rite`], which
/// came under their control this turn if `new`, and what may not be tapped
/// for it.
fn a_rite(state: &mut GameState, registry: &mut CardRegistry, card: CardId, (n, new): (usize, bool), whose: u8) -> Rite {
    let priest = on_the_battlefield(state, registry, card, whose);
    let mut others = [priest; 3];
    for (m, slot) in others.iter_mut().take(n).enumerate() {
        *slot = match m {
            0 => a_creature_of(state, registry, A_CREATURE, whose),
            1 => a_creature_of(state, registry, AN_AUTOMATON, whose),
            _ => on_the_battlefield(state, registry, card, whose),
        };
        state.get_object_mut(*slot).expect("just created").summoning_sick = new;
    }
    let tapped = a_creature_of(state, registry, A_CREATURE, whose);
    state.get_object_mut(tapped).expect("just created").tapped = true;
    let artifact = a_permanent(state, registry, Permanent::Artifact, (whose, whose));
    let theirs = a_creature_of(state, registry, A_CREATURE, 1 - whose);
    Rite { priest, others, not: [priest, tapped, artifact, theirs] }
}

/// The player with priority is offered the ability of the Priest of
/// `rite`, which costs no mana, and plays it, tapping `two` for it. The
/// engine asks which, offering each of the first `n` others and nothing
/// else, and takes neither one of `two` alone, nor one of them twice, nor
/// all three where there are three, nor one of them with any of what may
/// not be tapped: the question stands, and the game is as it was.
///
/// Then the Priest and those two are tapped, all of it the cost (CR
/// 602.2b, 601.2h), and the ability is on the stack, theirs, and they have
/// priority (117.3c). `expected` is changed to that, and the whole game is
/// as it says: there is no token yet.
fn is_held(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, rite: &Rite, n: usize, two: [ObjectId; 2]) {
    let you = state.priority_player.expect("someone has priority");
    let (depth, priest, options_are) = (state.stack.len(), rite.priest, &rite.others[..n]);
    let ability = the_ability(state, registry, priest, None).expect("the engine offers the ability");
    assert!(ability == the_activation(priest, 0) && state.players[usize::from(you.0)].mana_pool.total() == 0);
    play(state, registry, &ability);
    let asked = everything(state, registry);
    assert!(asked.asked && state.stack.len() == depth);
    let refused = [vec![two[0]], vec![two[1], two[1]], rite.others.to_vec(), vec![two[0], rite.not[0]], vec![rite.not[1], two[1]], vec![two[0], rite.not[2]], vec![rite.not[3], two[1]], Vec::new()];
    for answer in refused.into_iter().chain([two.to_vec()]) {
        match &state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseObjectSet { options, min, max, .. } }) => {
                assert!(*player == you && *source == priest && *min == 2 && *max == 2 && options.len() == n);
                assert!(options_are.iter().all(|id| options.contains(id)));
            }
            _ => panic!("the engine asks which two are tapped"),
        }
        assert!(the_same(&everything(state, registry), &asked));
        let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenObjectSet(answer) };
        play(state, registry, &answer);
        std::mem::forget(answer);
    }
    assert!(state.stack.len() == depth + 1 && state.awaiting_action.is_none());
    assert!(matches!(&state.stack[depth], StackEntry::Ability { source_id, activator, targets, .. } if *source_id == priest && *activator == you && targets.is_empty()));
    for id in [priest, two[0], two[1]] {
        expected.of(id).tapped = true;
    }
    expected.stack = depth + 1;
    expected.priority = Some(you);
    assert!(the_same(&everything(state, registry), expected));
    std::mem::forget(ability);
}

/// How a row of [`skirsdag_high_priest`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Prayer {
    /// In its controller's main phase, and it resolves.
    Resolves,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// The other creatures came under their controller's control this
    /// turn, and the Priest did not.
    WithNewOnes,
    /// The Priest is destroyed with its ability on the stack.
    GoneInResponse,
    /// The other player gains control of the Priest with its ability on
    /// the stack.
    TakenInResponse,
    /// The first of the two tapped is destroyed with the ability on the
    /// stack.
    OneOfTheTwoGone,
}

/// Skirsdag High Priest, whose morbid ability is "{T}, Tap two untapped
/// creatures you control: Create a 5/5 black Demon creature token with
/// flying. Activate only if a creature died this turn.", under the player `whose` names,
/// with `n` other untapped creatures of theirs ([`a_rite`]), and the
/// creature `death` names having died this turn. They activate it, tapping
/// the two of those `two` names, counted from none ([`is_held`]); each
/// player passes, and they have the token ([`a_token_is_made`]).
///
/// So whoever's creature died, a token or not, in either player's turn
/// (CR 117.1b), and with creatures that came under their control this
/// turn: "Unlike Skirsdag High Priest itself, the two other creatures you
/// tap to activate its ability aren't required to have been under your
/// control continuously since the beginning of your most recent turn."
/// (ruling, 2020-08-07). With the Priest destroyed in response, or one of
/// the two, the ability resolves as it would have (113.7a); and with the
/// Priest under the other player's control by then, who took it with
/// Olivia Voldaren, the Demon is that of the player who activated it
/// (602.2a).
fn skirsdag_high_priest((how, death, (n, two), whose): (Prayer, Death, (usize, [usize; 2]), u8)) {
    let (mut registry, mut state, card) = board(Box::new(SkirsdagHighPriest));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let rite = a_rite(&mut state, &mut registry, card, (n, how == Prayer::WithNewOnes), whose);
    let two = [rite.others[two[0]], rite.others[two[1]]];
    let answer: Option<(ObjectId, &str, ObjectId)> = match how {
        Prayer::GoneInResponse => Some((an_answer_of(&mut state, &mut registry, Box::new(VictimOfNight), other), "Victim of Night", rite.priest)),
        Prayer::OneOfTheTwoGone => Some((an_answer_of(&mut state, &mut registry, Box::new(DoomBlade), other), "Doom Blade", two[0])),
        _ => None,
    };
    let olivia = (how == Prayer::TakenInResponse).then(|| an_olivia(&mut state, &mut registry, other));
    has_priority_in_a_main_phase_of(&mut state, &registry, you, if how == Prayer::InTheOtherPlayersTurn { other } else { whose });
    a_death(&mut state, &mut registry, whose, death);
    let mut expected = everything(&state, &registry);

    is_held(&mut state, &registry, &mut expected, &rite, n, two);
    if let Some((answer, name, dies)) = answer {
        is_answered_by(&mut state, &registry, &mut expected, other, (answer, name), Some(dies), Some(dies));
    }
    if let Some(olivia) = olivia {
        is_taken(&mut state, &registry, &mut expected, olivia, rite.priest, true);
    }
    assert!(the_same(&everything(&state, &registry), &expected));
    a_token_is_made(&mut state, &registry, &mut expected, whose, A_DEMON);
    std::mem::forget((registry, state));
}

/// Why the ability of Skirsdag High Priest may not be activated.
#[derive(Clone, Copy, PartialEq)]
enum NoRite {
    /// No creature has died this turn, or anything else.
    NothingDied,
    /// A planeswalker with no loyalty has been put into the graveyard (CR
    /// 704.5i), and it is no creature.
    APlaneswalkerDied,
    /// A creature card has been put into the graveyard from a library, and
    /// has not died: that is from the battlefield (700.4).
    ACreatureCardWasMilled,
    /// One other untapped creature is all there is to tap.
    WithOneOther,
    /// The Priest is tapped.
    WhenTapped,
    /// The Priest came under its controller's control this turn (302.6).
    TheTurnItArrives,
}

/// Skirsdag High Priest of the player `whose` names, in their main phase,
/// with a creature having died this turn and two other untapped creatures
/// but for the reason `why` gives. The engine does not offer its ability,
/// and played all the same it asks nothing, and nothing changes.
fn skirsdag_high_priest_is_not_activated((why, whose): (NoRite, u8)) {
    let (mut registry, mut state, card) = board(Box::new(SkirsdagHighPriest));
    let rite = a_rite(&mut state, &mut registry, card, (if why == NoRite::WithOneOther { 1 } else { 2 }, false), whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    match why {
        NoRite::NothingDied => {}
        NoRite::APlaneswalkerDied => {
            let walker = a_permanent(&mut state, &mut registry, Permanent::Planeswalker, (whose, whose));
            state.get_object_mut(walker).expect("just created").counters.insert(crate::types::CounterType::Loyalty, 0);
            to_the_next_decision(&mut state, &registry);
            assert!(state.get_object(walker).expect("an object").zone == Zone::Graveyard);
        }
        NoRite::ACreatureCardWasMilled => {
            the_library_is(&mut state, &mut registry, whose, &[Worth::Two, Worth::Five]);
            let shriekers = registry.the_card(Box::new(Mindshrieker));
            let shrieker = on_the_battlefield(&mut state, &registry, shriekers, whose);
            let mut expected = everything(&state, &registry);
            is_paid_for(&mut state, &registry, &mut expected, shrieker, SHRIEKS, Some(&Target::Player(PlayerId(whose))));
            the_top_resolves(&mut state, &registry, &mut expected);
            assert!(mills(&mut expected, whose, 1) == 1);
            gets(&mut expected, shrieker, (2, 2));
            expected.effects_until_end_of_turn = 1;
            assert!(the_same(&everything(&state, &registry), &expected));
        }
        NoRite::WithOneOther | NoRite::WhenTapped | NoRite::TheTurnItArrives => a_death(&mut state, &mut registry, whose, Death::Theirs),
    }
    let priest = state.get_object_mut(rite.priest).expect("an object");
    (priest.tapped, priest.summoning_sick) = (why == NoRite::WhenTapped, why == NoRite::TheTurnItArrives);
    is_not_offered_the_rite(&mut state, &registry, rite.priest);
    std::mem::forget((registry, state));
}

/// The player with priority is not offered the ability of `priest`, and
/// played all the same it asks nothing, and nothing changes.
fn is_not_offered_the_rite(state: &mut GameState, registry: &CardRegistry, priest: ObjectId) {
    let before = everything(state, registry);
    assert!(abilities_offered(state, registry, priest) == 0);
    play(state, registry, &the_activation(priest, 0));
    assert!(state.stack.is_empty() && state.awaiting_action.is_none() && the_same(&everything(state, registry), &before));
}

/// Skirsdag High Priest of the player `whose` names in the other player's
/// end step, a creature having died that turn. They make a Demon
/// ([`is_held`], [`a_token_is_made`]). In their upkeep after it the Priest
/// and the two are untapped, but no creature has died this turn, and the
/// ability is not offered.
///
/// The Demon attacks, the other player's one creature being a 2/2 on the
/// ground, which may not block it ([`attacks_this_turn`]), and deals
/// them 5 damage.
fn skirsdag_high_priest_in_the_next_turn(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(SkirsdagHighPriest));
    let rite = a_rite(&mut state, &mut registry, card, (2, false), whose);
    a_library(&mut state, &mut registry, whose, 2);
    before_the_turn_of(&mut state, whose);
    comes_to_have_priority(&mut state, &registry, PlayerId(whose));
    a_death(&mut state, &mut registry, whose, Death::Yours);
    let mut expected = everything(&state, &registry);

    is_held(&mut state, &registry, &mut expected, &rite, 2, [rite.others[0], rite.others[1]]);
    let demon = a_token_is_made(&mut state, &registry, &mut expected, whose, A_DEMON);
    the_upkeep_begins(&mut state, &registry, &mut expected, whose);
    expected.a_creature_died = false;
    nothing_has_triggered(&state, &registry, &expected);
    is_not_offered_the_rite(&mut state, &registry, rite.priest);

    attacks_this_turn(&mut state, &registry, &mut expected, demon, (rite.not[3], false), whose);
    expected.players[usize::from(1 - whose)].life -= 5;
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    skirsdag_high_priest_makes_a_demon_for_the_two_others: skirsdag_high_priest((Prayer::Resolves, Death::Yours, (2, [0, 1]), 0));
    skirsdag_high_priest_of_the_second_player_makes_a_demon_for_the_two_others: skirsdag_high_priest((Prayer::Resolves, Death::Yours, (2, [0, 1]), 1));
    skirsdag_high_priest_makes_a_demon_when_the_other_players_creature_died: skirsdag_high_priest((Prayer::Resolves, Death::Theirs, (2, [0, 1]), 0));
    skirsdag_high_priest_makes_a_demon_when_a_token_died: skirsdag_high_priest((Prayer::Resolves, Death::YourToken, (2, [0, 1]), 0));
    skirsdag_high_priest_of_the_second_player_makes_a_demon_when_the_other_players_token_died: skirsdag_high_priest((Prayer::Resolves, Death::TheirToken, (2, [1, 0]), 1));
    skirsdag_high_priest_taps_the_last_two_of_three: skirsdag_high_priest((Prayer::Resolves, Death::Yours, (3, [1, 2]), 0));
    skirsdag_high_priest_of_the_second_player_taps_the_first_and_the_last_of_three: skirsdag_high_priest((Prayer::Resolves, Death::Theirs, (3, [2, 0]), 1));
    skirsdag_high_priest_makes_a_demon_in_the_other_players_turn: skirsdag_high_priest((Prayer::InTheOtherPlayersTurn, Death::Theirs, (2, [0, 1]), 0));
    skirsdag_high_priest_of_the_second_player_makes_a_demon_in_the_other_players_turn: skirsdag_high_priest((Prayer::InTheOtherPlayersTurn, Death::Yours, (3, [0, 1]), 1));
    skirsdag_high_priest_taps_two_that_arrived_this_turn: skirsdag_high_priest((Prayer::WithNewOnes, Death::Yours, (2, [0, 1]), 0));
    skirsdag_high_priest_taps_a_second_priest_that_arrived_this_turn: skirsdag_high_priest((Prayer::WithNewOnes, Death::Theirs, (3, [2, 1]), 0));
    skirsdag_high_priest_destroyed_in_response_makes_a_demon: skirsdag_high_priest((Prayer::GoneInResponse, Death::Yours, (2, [0, 1]), 0));
    skirsdag_high_priest_of_the_second_player_destroyed_in_response_makes_a_demon: skirsdag_high_priest((Prayer::GoneInResponse, Death::Theirs, (2, [0, 1]), 1));
    skirsdag_high_priest_taken_in_response_makes_its_activator_a_demon: skirsdag_high_priest((Prayer::TakenInResponse, Death::Yours, (2, [0, 1]), 0));
    skirsdag_high_priest_of_the_second_player_taken_in_response_makes_its_activator_a_demon: skirsdag_high_priest((Prayer::TakenInResponse, Death::Yours, (2, [0, 1]), 1));
    skirsdag_high_priest_makes_a_demon_with_one_of_the_two_destroyed_in_response: skirsdag_high_priest((Prayer::OneOfTheTwoGone, Death::Yours, (2, [0, 1]), 0));
    skirsdag_high_priest_is_not_activated_when_nothing_died: skirsdag_high_priest_is_not_activated((NoRite::NothingDied, 0));
    skirsdag_high_priest_of_the_second_player_is_not_activated_when_nothing_died: skirsdag_high_priest_is_not_activated((NoRite::NothingDied, 1));
    skirsdag_high_priest_is_not_activated_when_a_planeswalker_died: skirsdag_high_priest_is_not_activated((NoRite::APlaneswalkerDied, 0));
    skirsdag_high_priest_is_not_activated_when_a_creature_card_was_milled: skirsdag_high_priest_is_not_activated((NoRite::ACreatureCardWasMilled, 0));
    skirsdag_high_priest_is_not_activated_with_one_other_untapped_creature: skirsdag_high_priest_is_not_activated((NoRite::WithOneOther, 0));
    skirsdag_high_priest_of_the_second_player_is_not_activated_with_one_other_untapped_creature: skirsdag_high_priest_is_not_activated((NoRite::WithOneOther, 1));
    skirsdag_high_priest_is_not_activated_when_tapped: skirsdag_high_priest_is_not_activated((NoRite::WhenTapped, 0));
    skirsdag_high_priest_is_not_activated_the_turn_it_arrives: skirsdag_high_priest_is_not_activated((NoRite::TheTurnItArrives, 0));
    skirsdag_high_priest_of_the_second_player_is_not_activated_the_turn_it_arrives: skirsdag_high_priest_is_not_activated((NoRite::TheTurnItArrives, 1));
    skirsdag_high_priest_is_not_activated_in_the_next_turn_and_its_demon_flies: skirsdag_high_priest_in_the_next_turn(0);
    skirsdag_high_priest_of_the_second_player_is_not_activated_in_the_next_turn_and_its_demon_flies: skirsdag_high_priest_in_the_next_turn(1);
}
