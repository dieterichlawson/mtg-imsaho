//! Priority passing, the stack, and action timing — including that a spell
//! cast through the real game loop resolves exactly once.

mod common;

use common::*;
use mtg_engine::actions::{Action, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine;
use mtg_engine::types::*;

/// Rule 117.4: Both players must pass in succession with an empty stack
/// for a phase to end. One player passing alone is not sufficient.
#[test]
fn both_players_must_pass_for_step_to_advance() {
    let registry = CardRegistry::with_all_cards();
    let state = game_at_step(Step::Upkeep, P0);

    let new_state = engine::submit_action(&state, &Action::PassPriority, &registry);
    assert_eq!(new_state.consecutive_passes, 1,
        "Only one player has passed — step should not advance");
}

/// Rule 117.3c: After casting a spell, the caster retains priority.
#[test]
fn caster_retains_priority_after_casting() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let creature = castable_spell(&mut state, &registry, "Kalonian Tusker", P0);

    let new_state = engine::submit_action(
        &state, &Action::CastSpell { object_id: creature, targets: vec![], sacrifice: None, exile_count: None, exile_ids: vec![], alternative_cost: None, tap_plan: vec![] }, &registry,
    );

    assert_eq!(new_state.stack.len(), 1);
    assert_eq!(new_state.get_player(P0).mana_pool.total(), 0, "Mana should be spent");
    assert_eq!(new_state.priority_player, Some(P0), "the caster has priority again");

    // In the other player's turn too: it is the caster's, not the active
    // player's.
    let mut state = game_at_step(Step::PrecombatMain, P1);
    state.priority_player = Some(P0);
    let bears = named_permanent(&mut state, &registry, "Grizzly Bears", P1);
    let bolt = castable_spell(&mut state, &registry, "Lightning Bolt", P0);
    let new_state = cast_onto_stack(&state, &registry, bolt, vec![Target::Object(bears)]);
    assert_eq!(new_state.stack.len(), 1);
    assert_eq!(new_state.priority_player, Some(P0), "the caster has priority again");
}

/// CR 117.4: "if all players pass in succession (that is, if all players
/// pass without taking any actions in between passing)". A mana ability is
/// an action, so the pass before it no longer counts, though its player
/// keeps priority and nothing goes on the stack (605.3b).
#[test]
fn a_mana_ability_breaks_the_succession_of_passes_and_uses_no_stack() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    // P1 has passed since anybody last did anything.
    state.consecutive_passes = 1;

    let forest_id = registry.get_id_by_name("Forest").unwrap();
    let forest = state.create_object(forest_id, P0, Zone::Battlefield, None, None);
    state.get_object_mut(forest).unwrap().summoning_sick = false;

    let new_state = engine::submit_action(
        &state,
        &Action::ActivateManaAbility { object_id: forest, ability_index: 0 },
        &registry,
    );

    assert_eq!(new_state.consecutive_passes, 0, "somebody has done something since the last pass");
    assert_eq!(new_state.priority_player, Some(P0));
    assert!(new_state.stack.is_empty());
    assert_eq!(new_state.get_player(P0).mana_pool.get(ManaType::Green), 1);
}

/// Rule 116.3: After a special action (playing a land), the player retains priority.
#[test]
fn player_retains_priority_after_playing_land() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let land = spell_in_hand(&mut state, &registry, "Forest", P0);

    let new_state = engine::submit_action(
        &state, &Action::PlayLand { object_id: land }, &registry,
    );

    assert_eq!(new_state.get_object(land).unwrap().zone, Zone::Battlefield);
    assert_eq!(new_state.priority_player, Some(P0),
        "Player should retain priority after playing a land (rule 116.3)");
}

/// Rule 117.1a: Creature spells can only be cast during your main phase
/// with an empty stack.
#[test]
fn creatures_only_castable_at_sorcery_speed() {
    let registry = CardRegistry::with_all_cards();

    // During combat.
    let mut state = game_at_step(Step::BeginCombat, P0);
    castable_spell(&mut state, &registry, "Kalonian Tusker", P0);

    let actions = engine::legal_actions(&state, &registry);
    assert!(!actions.actions.iter().any(|a| matches!(a, Action::CastSpell { .. })),
        "Should not be able to cast creatures during combat");

    // During opponent's turn.
    let mut state2 = game_at_step(Step::PrecombatMain, P1);
    state2.priority_player = Some(P0);
    castable_spell(&mut state2, &registry, "Kalonian Tusker", P0);

    let actions2 = engine::legal_actions(&state2, &registry);
    assert!(!actions2.actions.iter().any(|a| matches!(a, Action::CastSpell { .. })),
        "Should not be able to cast creatures during opponent's turn");
}

/// Can't cast a spell you can't afford.
#[test]
fn cannot_cast_without_mana() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    spell_in_hand(&mut state, &registry, "Kalonian Tusker", P0);

    let actions = engine::legal_actions(&state, &registry);
    assert!(!actions.actions.iter().any(|a| matches!(a, Action::CastSpell { .. })),
        "Should not be able to cast without enough mana");
}

/// Can't cast with the wrong color of mana.
#[test]
fn cannot_cast_with_wrong_color() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    state.get_player_mut(P0).mana_pool.add(ManaType::Red, 5);
    spell_in_hand(&mut state, &registry, "Kalonian Tusker", P0);

    let actions = engine::legal_actions(&state, &registry);
    assert!(!actions.actions.iter().any(|a| matches!(a, Action::CastSpell { .. })),
        "Should not be able to cast GG with only red mana");
}

// -------------------------------------------------------------------------
// One resolution per spell, through the real loop
// -------------------------------------------------------------------------

/// A spell cast through the game loop resolves once. The loop used to run
/// `resolve_top_of_stack` on a clone it then threw away before resolving for
/// real; a Lightning Bolt dealing 6 instead of 3 is what a second resolution
/// would look like.
#[test]
fn a_spell_cast_through_the_game_loop_resolves_exactly_once() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    state.get_player_mut(P1).life = 10;

    let bolt = castable_spell(&mut state, &reg, "Lightning Bolt", P0);
    stock_library(&mut state, &reg, P0, 20);
    stock_library(&mut state, &reg, P1, 20);

    let mut cast = false;
    let mut actions = 0;
    engine::run_game_loop(&mut state, &reg, |_, player, _| {
        actions += 1;
        if actions > 30 {
            return mtg_engine::actions::Action::Concede;
        }
        if player == P0 && !cast {
            cast = true;
            return cast_action(bolt, vec![mtg_engine::actions::Target::Player(P1)]);
        }
        mtg_engine::actions::Action::PassPriority
    });

    assert_eq!(state.get_player(P1).life, 7,
        "10 less Lightning Bolt's 3 — 4 would mean it resolved twice");
}
