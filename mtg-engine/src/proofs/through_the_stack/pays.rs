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

use super::abilities::{abilities_offered, comes_to_have_priority, has_priority_in_a_main_phase_of, is_aimed_only_at, is_not_activated, the_ability, the_top_resolves, Refused};
use super::combat::{a_creature_of, are_declared_blockers, at_the_beginning_of_combat_of, is_declared_an_attacker, A_BARRIER, A_GIANT};
use super::enters::{a_basic_land, Basic, A_CREATURE};
use super::rules::{the_damage_is_divided, the_step_ends};
use super::sacrifices::is_sacrificed_for;
use super::steps::{answers_whether, before_the_turn_of, nothing_has_triggered, on_the_battlefield, the_upkeep_begins};
use super::*;
use crate::cards::doom_blade::DoomBlade;
use crate::cards::isd::{ghost_quarter::GhostQuarter, kessig_wolf_run::KessigWolfRun, shimmering_grotto::ShimmeringGrotto};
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
    let grottos = registry.register(Box::new(ShimmeringGrotto));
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
/// card in their hand named `name`, cast at `target` for the cost the
/// Oracle prints for it: if the other player has priority, they pass
/// (CR 117.3d); the answer is cast, each player passes, and it resolves,
/// the stack under it as it was. `expected` is changed to that: the
/// creature `dies` names, if the answer destroys one, is in its owner's
/// graveyard, the answer is in its own after it (608.2n), and priority is
/// the active player's. What else it did is the row's to say.
fn is_answered_by(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, by: u8, (answer, name): (ObjectId, &str), target: ObjectId, dies: Option<ObjectId>) {
    let (you, depth) = (PlayerId(by), state.stack.len());
    comes_to_have_priority(state, registry, you);
    assert!(state.players[usize::from(by)].mana_pool.total() == 0);
    mana_for_symbols(state, you, oracle::cost(name));
    casts(state, registry, answer, vec![Target::Object(target)]);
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
    let card = registry.register(card);
    state.create_card(card, PlayerId(whose), Zone::Hand, registry)
}

/// Ghost Quarter under the player `whose` names, and a card that is no
/// land in the library of the other, whose land it will be aimed at.
fn a_quarter(state: &mut GameState, registry: &mut CardRegistry, whose: u8) -> ObjectId {
    let quarters = registry.register(Box::new(GhostQuarter));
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
            let answer = Action::ResolveChoice { choice: crate::actions::ResolvedChoice::XFunding(tapped) };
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
        is_answered_by(&mut state, &registry, &mut expected, other, (blade, "Doom Blade"), target, Some(target));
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
