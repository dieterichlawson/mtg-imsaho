//! Cards that turn into something else: double-faced cards and the permanents
//! whose transform is driven by a trigger, an upkeep choice, or a cost.
//!
//! The rule itself is in `transform_dfc.rs` (CR 712 — one card, two faces, the
//! active face supplying every printed characteristic) and in
//! `werewolf_cards.rs` (the day/night trigger pair). This file is the
//! acceptance layer: does each card transform when its own text says it does,
//! and does what it becomes behave.
//!
//! Cards covered (9), so this is greppable by name as well as by rule:
//!
//! - Bloodline Keeper
//! - Civilized Scholar
//! - Cloistered Youth
//! - Delver of Secrets
//! - Garruk Relentless
//! - Ludevic's Test Subject
//! - Mikaeus, the Lunarch
//! - Screeching Bat
//! - Thraben Sentry

mod common;
use common::*;
use mtg_engine::actions::Target;
use mtg_engine::cards::CardRegistry;
use mtg_engine::types::*;
use mtg_engine::cards::helpers;
use mtg_engine::events::GameEvent;
use mtg_engine::ids::PlayerId;
use mtg_engine::state::StackEntry;
use mtg_engine::triggers::{PendingTrigger, TriggerEvent, TriggerSource};
use mtg_engine::types::Step;
use mtg_engine::actions::Action;
use mtg_engine::actions::ResolvedChoice;
use mtg_engine::engine;
use mtg_engine::sba::check_state_based_actions;

// -------------------------------------------------------------------------
// Delver of Secrets
// -------------------------------------------------------------------------

#[test]
fn delver_transforms_when_player_reveals_instant() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);

    // Put Delver on the battlefield.
    let delver = named_permanent(&mut state, &reg, "Delver of Secrets", P0);
    assert_eq!(state.get_object(delver).unwrap().power, Some(1));

    // Put a Lightning Bolt (instant) on top of library.
    let bolt = spell_in_hand(&mut state, &reg, "Lightning Bolt", P0);
    state.move_object(bolt, Zone::Library, &reg);
    state.players[0].library_order.insert(0, bolt);

    // Trigger upkeep — should present a YesNo choice.
    let behavior = reg.get(state.get_object(delver).unwrap().card_id).unwrap();
    behavior.on_upkeep(&mut state, delver, &[], &reg);

    // Should NOT be transformed yet — awaiting player choice.
    assert!(!state.get_object(delver).unwrap().is_transformed);
    assert!(state.awaiting_action.is_some(), "Should be awaiting reveal choice");

    // Player chooses to reveal.
    state = engine::submit_action(
        &state,
        &Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(true) },
        &reg,
    );

    // Now should be transformed.
    assert!(state.get_object(delver).unwrap().is_transformed);
    assert_eq!(state.get_object(delver).unwrap().name, "Insectile Aberration");
    // Dynamic P/T should be 3/2.
    assert_eq!(
        (state.effective_power(delver, &reg), state.effective_toughness(delver, &reg)),
        (Some(3), Some(2)),
        "the back face's printed size (CR 712.6d)");

    // The card should still be on top of the library (per ruling).
    assert_eq!(state.players[0].library_order.first().copied(), Some(bolt));
}

/// CR 113.7a, CR 701.27g: a front-face Delver flipped in response to its own
/// upkeep trigger still has that trigger resolve: its controller looks at the
/// top card and may reveal it. Only the transform does nothing, since the
/// Delver has transformed since the trigger went on the stack. The trigger
/// used to read the face up at resolution and return, so the look and the
/// reveal never happened (#986's review).
#[test]
fn a_delver_flipped_in_response_still_looks_and_does_not_flip_back() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    let delver = named_permanent(&mut state, &reg, "Delver of Secrets", P0);
    let bolt = spell_in_hand(&mut state, &reg, "Lightning Bolt", P0);
    state.move_object(bolt, Zone::Library, &reg);
    state.players[0].library_order.insert(0, bolt);

    state.events.push(GameEvent::StepStarted { step: Step::Upkeep });
    mtg_engine::triggers::collect_triggers(&mut state, &reg);
    assert!(!state.stack.is_empty(), "the front face's upkeep trigger is on the stack");

    // In response, something transforms it.
    helpers::apply_transform(&mut state, delver, &reg);
    assert_eq!(state.name_of(delver, &reg), "Insectile Aberration");

    mtg_engine::triggers::resolve_next_trigger(&mut state, &reg);
    assert!(state.awaiting_action.is_some(), "the trigger still asks about the top card");
    let state = engine::submit_action(
        &state,
        &Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(true) },
        &reg,
    );
    assert_eq!(state.name_of(delver, &reg), "Insectile Aberration",
        "revealing an instant does not flip it back (CR 701.27g)");
}

/// #996: a trigger is named after the face it triggered from, not the face
/// up now. Delver's upkeep trigger, the Delver flipped in response, read
/// "Insectile Aberration's upkeep trigger" on the stack and in the log.
#[test]
fn a_trigger_keeps_the_name_of_the_face_it_triggered_from() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    let delver = named_permanent(&mut state, &reg, "Delver of Secrets", P0);
    let bolt = spell_in_hand(&mut state, &reg, "Lightning Bolt", P0);
    state.move_object(bolt, Zone::Library, &reg);
    state.players[0].library_order.insert(0, bolt);
    state.events.push(GameEvent::StepStarted { step: Step::Upkeep });
    mtg_engine::triggers::collect_triggers(&mut state, &reg);
    let stack_name = |state: &mtg_engine::state::GameState| {
        mtg_engine::view::GameView::for_player(state, P0, &reg).stack[0].name.clone()
    };
    assert!(stack_name(&state).starts_with("Delver of Secrets's upkeep trigger"), "{}", stack_name(&state));

    helpers::apply_transform(&mut state, delver, &reg);
    assert!(stack_name(&state).starts_with("Delver of Secrets's upkeep trigger"),
        "flipped in response, still Delver's trigger: {}", stack_name(&state));

    let before = state.game_log.len();
    mtg_engine::triggers::resolve_next_trigger(&mut state, &reg);
    let log: Vec<&str> = state.game_log[before..].iter().map(|e| e.message.as_str()).collect();
    assert!(log.iter().any(|l| l.starts_with("Delver of Secrets (#") && l.contains("upkeep trigger")), "{log:#?}");
    assert!(!log.iter().any(|l| l.contains("Insectile Aberration (#")), "{log:#?}");
}

/// #989: a back-face ability on the stack carries its own face's text, not
/// the front's. Homicidal Brute's end-step trigger read as Civilized
/// Scholar's loot, and Nightfall Predator's fight as Daybreak Ranger's
/// flying ping, on the page's stack inspector.
#[test]
fn a_back_face_ability_on_the_stack_carries_its_own_faces_text() {
    let reg = registry();
    let back_text = |name: &str| reg.get_id_by_name(name).and_then(|id| reg.get(id))
        .and_then(|b| b.back_face_data()).map(|d| d.oracle_text).expect("a back face");
    let front_text = |name: &str| reg.get_id_by_name(name).and_then(|id| reg.card_data(id))
        .map(|d| d.oracle_text).expect("a front face");

    // A back-face trigger, the source flipped back in response: still the back's.
    let mut state = game_at_step(Step::EndStep, P0);
    let scholar = named_permanent(&mut state, &reg, "Civilized Scholar", P0);
    helpers::apply_transform(&mut state, scholar, &reg);
    state.events.push(GameEvent::StepStarted { step: Step::EndStep });
    mtg_engine::triggers::collect_triggers(&mut state, &reg);
    let text = |state: &mtg_engine::state::GameState| {
        mtg_engine::view::GameView::for_player(state, P0, &reg).stack[0].oracle_text.clone()
    };
    assert_eq!(text(&state), back_text("Civilized Scholar"));
    helpers::apply_transform(&mut state, scholar, &reg);
    assert_eq!(text(&state), back_text("Civilized Scholar"), "flipped in response");

    // A front-face trigger whose source flipped in response: the front's.
    let mut state = game_at_step(Step::Upkeep, P0);
    let delver = named_permanent(&mut state, &reg, "Delver of Secrets", P0);
    state.events.push(GameEvent::StepStarted { step: Step::Upkeep });
    mtg_engine::triggers::collect_triggers(&mut state, &reg);
    helpers::apply_transform(&mut state, delver, &reg);
    assert_eq!(text(&state), front_text("Delver of Secrets"));

    // A back face's activated ability: Nightfall Predator's fight.
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let ranger = named_permanent(&mut state, &reg, "Daybreak Ranger", P0);
    helpers::apply_transform(&mut state, ranger, &reg);
    let bear = ready_creature(&mut state, P1, 2, 2);
    add_mana(&mut state, P0, &[(ManaType::Red, 1)]);
    let state = activate_onto_stack(&state, &reg, ranger, Some(Target::Object(bear)));
    let item = &mtg_engine::view::GameView::for_player(&state, P0, &reg).stack[0];
    assert_eq!(item.name, "Nightfall Predator ability");
    assert_eq!(item.oracle_text, back_text("Daybreak Ranger"));
}

/// #996: naming a trigger from the face it recorded is right only while
/// every back-face trigger is collected with its face. Today those are the
/// step triggers (`emit_from_face`); a back face with any other trigger
/// needs its collector to record the face first.
#[test]
fn every_back_face_trigger_records_its_face() {
    use mtg_engine::cards::TriggerKind;
    let reg = registry();
    let mut offenders = Vec::new();
    let mut back_faces = 0usize;
    for name in reg.all_names() {
        let Some(id) = reg.get_id_by_name(name) else { continue };
        let Some(back) = reg.get(id).and_then(|b| b.back_face_data()) else { continue };
        back_faces += 1;
        for t in &back.triggered_abilities {
            if !matches!(t.kind, TriggerKind::Upkeep | TriggerKind::EndStep | TriggerKind::EndCombat) {
                offenders.push(format!("{}: {:?}", back.name, t.kind));
            }
        }
    }
    assert!(back_faces > 10, "test premise: the pool has double-faced cards ({back_faces})");
    assert!(offenders.is_empty(), "back-face triggers not collected with their face: {offenders:?}");
}

#[test]
fn delver_does_not_transform_when_player_declines_reveal() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);

    let delver = named_permanent(&mut state, &reg, "Delver of Secrets", P0);

    // Put a Lightning Bolt (instant) on top of library.
    let bolt = spell_in_hand(&mut state, &reg, "Lightning Bolt", P0);
    state.move_object(bolt, Zone::Library, &reg);
    state.players[0].library_order.insert(0, bolt);

    // Trigger upkeep — should present a YesNo choice.
    let behavior = reg.get(state.get_object(delver).unwrap().card_id).unwrap();
    behavior.on_upkeep(&mut state, delver, &[], &reg);

    assert!(state.awaiting_action.is_some(), "Should be awaiting reveal choice");

    // Player declines to reveal.
    state = engine::submit_action(
        &state,
        &Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(false) },
        &reg,
    );

    // Should NOT be transformed.
    assert!(!state.get_object(delver).unwrap().is_transformed);
    assert_eq!(state.get_object(delver).unwrap().name, "Delver of Secrets");

    // The card should still be on top of the library.
    assert_eq!(state.players[0].library_order.first().copied(), Some(bolt));
}

#[test]
fn delver_does_not_transform_when_top_card_is_creature() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);

    let delver = named_permanent(&mut state, &reg, "Delver of Secrets", P0);

    // Put a creature on top of library.
    let creature = spell_in_hand(&mut state, &reg, "Grizzly Bears", P0);
    state.move_object(creature, Zone::Library, &reg);
    state.players[0].library_order.insert(0, creature);

    let behavior = reg.get(state.get_object(delver).unwrap().card_id).unwrap();
    behavior.on_upkeep(&mut state, delver, &[], &reg);

    // Per oracle ruling: "You may reveal the card even if it's not an instant or sorcery."
    // A choice should be presented. If the player reveals, Delver does NOT transform
    // (since it's a creature, not an instant or sorcery).
    assert!(state.awaiting_action.is_some(), "Should present 'you may reveal' choice");

    // Player chooses to reveal.
    state = engine::submit_action(
        &state,
        &Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(true) },
        &reg,
    );

    // Should NOT transform (top card is a creature).
    assert!(!state.get_object(delver).unwrap().is_transformed);
    assert_eq!(state.get_object(delver).unwrap().name, "Delver of Secrets");
}

// -------------------------------------------------------------------------
// Cloistered Youth
// -------------------------------------------------------------------------

#[test]
fn cloistered_youth_presents_transform_choice_at_upkeep() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);

    let youth = named_permanent(&mut state, &reg, "Cloistered Youth", P0);

    let behavior = reg.get(state.get_object(youth).unwrap().card_id).unwrap();
    behavior.on_upkeep(&mut state, youth, &[], &reg);

    // Should NOT be transformed yet — awaiting player choice.
    assert!(!state.get_object(youth).unwrap().is_transformed);
    assert!(state.awaiting_action.is_some(), "Should be awaiting yes/no choice");

    // Player chooses yes to transform.
    state = engine::submit_action(
        &state,
        &Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(true) },
        &reg,
    );

    // Now should be transformed.
    assert!(state.get_object(youth).unwrap().is_transformed);
    assert_eq!(state.get_object(youth).unwrap().name, "Unholy Fiend");
    assert_eq!(
        (state.effective_power(youth, &reg), state.effective_toughness(youth, &reg)),
        (Some(3), Some(3)),
        "the back face's printed size (CR 712.6d)");
}

#[test]
fn cloistered_youth_can_decline_transform() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);

    let youth = named_permanent(&mut state, &reg, "Cloistered Youth", P0);

    let behavior = reg.get(state.get_object(youth).unwrap().card_id).unwrap();
    behavior.on_upkeep(&mut state, youth, &[], &reg);

    // Should be awaiting player choice.
    assert!(state.awaiting_action.is_some());

    // Player declines to transform.
    state = engine::submit_action(
        &state,
        &Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(false) },
        &reg,
    );

    // Should NOT be transformed.
    assert!(!state.get_object(youth).unwrap().is_transformed);
    assert_eq!(state.get_object(youth).unwrap().name, "Cloistered Youth");
}

#[test]
fn unholy_fiend_drains_life_at_end_step() {
    let reg = registry();
    let mut state = game_at_step(Step::EndStep, P0);

    let youth = named_permanent(&mut state, &reg, "Cloistered Youth", P0);
    // Pre-transform.
    mtg_engine::cards::helpers::apply_transform(&mut state, youth, &reg);

    let life_before = state.players[0].life;
    let behavior = reg.get(state.get_object(youth).unwrap().card_id).unwrap();
    behavior.on_end_step(&mut state, youth, &[], &reg);

    assert_eq!(state.players[0].life, life_before - 1);
}

// -------------------------------------------------------------------------
// Screeching Bat
// -------------------------------------------------------------------------

#[test]
fn screeching_bat_transforms_at_upkeep_when_player_pays() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);

    let bat = named_permanent(&mut state, &reg, "Screeching Bat", P0);
    assert!(!state.get_object(bat).unwrap().is_transformed);

    // Add mana for the upkeep transform cost: {2}{B}{B}.
    state.get_player_mut(P0).mana_pool.add(ManaType::Colorless, 2);
    state.get_player_mut(P0).mana_pool.add(ManaType::Black, 2);

    let behavior = reg.get(state.get_object(bat).unwrap().card_id).unwrap();
    behavior.on_upkeep(&mut state, bat, &[], &reg);

    // Should NOT be transformed yet — awaiting player choice.
    assert!(!state.get_object(bat).unwrap().is_transformed);
    assert!(state.awaiting_action.is_some(), "Should be awaiting pay choice");

    // Player chooses to pay.
    state = engine::submit_action(
        &state,
        &Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(true) },
        &reg,
    );

    // Now should be transformed.
    assert!(state.get_object(bat).unwrap().is_transformed);
    assert_eq!(state.get_object(bat).unwrap().name, "Stalking Vampire");
    assert_eq!(
        (state.effective_power(bat, &reg), state.effective_toughness(bat, &reg)),
        (Some(5), Some(5)),
        "the back face's printed size (CR 712.6d)");

    // Mana should have been spent.
    assert_eq!(state.get_player(P0).mana_pool.total(), 0);
}

#[test]
fn screeching_bat_does_not_transform_when_player_declines() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);

    let bat = named_permanent(&mut state, &reg, "Screeching Bat", P0);
    assert!(!state.get_object(bat).unwrap().is_transformed);

    // Add mana for the upkeep transform cost: {2}{B}{B}.
    state.get_player_mut(P0).mana_pool.add(ManaType::Colorless, 2);
    state.get_player_mut(P0).mana_pool.add(ManaType::Black, 2);

    let behavior = reg.get(state.get_object(bat).unwrap().card_id).unwrap();
    behavior.on_upkeep(&mut state, bat, &[], &reg);

    assert!(state.awaiting_action.is_some(), "Should be awaiting pay choice");

    // Player declines to pay.
    state = engine::submit_action(
        &state,
        &Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(false) },
        &reg,
    );

    // Should NOT be transformed.
    assert!(!state.get_object(bat).unwrap().is_transformed);
    assert_eq!(state.get_object(bat).unwrap().name, "Screeching Bat");

    // Mana should NOT have been spent.
    assert_eq!(state.get_player(P0).mana_pool.total(), 4);
}

#[test]
fn screeching_bat_no_choice_without_mana() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);

    let bat = named_permanent(&mut state, &reg, "Screeching Bat", P0);

    // No mana in pool — choice should not be presented.
    let behavior = reg.get(state.get_object(bat).unwrap().card_id).unwrap();
    behavior.on_upkeep(&mut state, bat, &[], &reg);

    assert!(!state.get_object(bat).unwrap().is_transformed);
    assert!(state.awaiting_action.is_none(), "No choice should be presented without mana");
}

/// Under Stony Silence Sol Ring's mana ability can't be activated (CR 602.5),
/// so the Bat's may-pay sees only the lands. Its planner used to count Sol
/// Ring: with Plains + 2 Swamps it offered "(tap 2x Swamp, Sol Ring)", and a
/// Yes tapped both Swamps and logged "Could not pay" (issue #866).
#[test]
fn screeching_bat_does_not_offer_sol_ring_mana_under_stony_silence() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    let bat = named_permanent(&mut state, &reg, "Screeching Bat", P0);
    named_permanent(&mut state, &reg, "Plains", P0);
    let swamps = [
        named_permanent(&mut state, &reg, "Swamp", P0),
        named_permanent(&mut state, &reg, "Swamp", P0),
    ];
    named_permanent(&mut state, &reg, "Sol Ring", P0);
    named_permanent(&mut state, &reg, "Stony Silence", P0);

    let behavior = reg.get(state.get_object(bat).unwrap().card_id).unwrap();
    behavior.on_upkeep(&mut state, bat, &[], &reg);

    assert!(state.awaiting_action.is_none(),
        "three lands can't pay {{2}}{{B}}{{B}} and Sol Ring can't be activated: {:?}",
        state.awaiting_action);
    assert!(swamps.iter().all(|&s| !state.get_object(s).unwrap().tapped));
}

/// The same board with a third Swamp: the lands alone pay, and a Yes pays
/// with them. The planner used to pick Sol Ring for the generic and fail
/// after tapping two Swamps (issue #866).
#[test]
fn screeching_bat_pays_with_lands_alone_under_stony_silence() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    let bat = named_permanent(&mut state, &reg, "Screeching Bat", P0);
    let mut lands = vec![named_permanent(&mut state, &reg, "Plains", P0)];
    for _ in 0..3 {
        lands.push(named_permanent(&mut state, &reg, "Swamp", P0));
    }
    let sol_ring = named_permanent(&mut state, &reg, "Sol Ring", P0);
    named_permanent(&mut state, &reg, "Stony Silence", P0);

    let behavior = reg.get(state.get_object(bat).unwrap().card_id).unwrap();
    behavior.on_upkeep(&mut state, bat, &[], &reg);
    match &state.awaiting_action {
        Some(mtg_engine::state::AwaitingAction::ResolutionChoice {
            choice: mtg_engine::state::ResolutionChoiceKind::YesNo { description, .. }, ..
        }) => assert!(!description.contains("Sol Ring"),
            "the prompt names a source that can't be activated: {description}"),
        other => panic!("expected the may-pay question, got {other:?}"),
    }

    state = engine::submit_action(
        &state,
        &Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(true) },
        &reg,
    );

    assert!(state.get_object(bat).unwrap().is_transformed, "the lands paid {{2}}{{B}}{{B}}");
    assert!(lands.iter().all(|&l| state.get_object(l).unwrap().tapped));
    assert!(!state.get_object(sol_ring).unwrap().tapped);
}

#[test]
fn stalking_vampire_transforms_back_when_player_pays() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);

    let bat = named_permanent(&mut state, &reg, "Screeching Bat", P0);

    // Transform to Stalking Vampire first.
    mtg_engine::cards::helpers::apply_transform(&mut state, bat, &reg);

    // Add mana for the upkeep transform cost: {2}{B}{B}.
    state.get_player_mut(P0).mana_pool.add(ManaType::Colorless, 2);
    state.get_player_mut(P0).mana_pool.add(ManaType::Black, 2);

    let behavior = reg.get(state.get_object(bat).unwrap().card_id).unwrap();
    behavior.on_upkeep(&mut state, bat, &[], &reg);

    // Should be awaiting choice.
    assert!(state.awaiting_action.is_some(), "Should be awaiting pay choice");

    // Player chooses to pay.
    state = engine::submit_action(
        &state,
        &Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(true) },
        &reg,
    );

    // Should transform back to Screeching Bat.
    assert!(!state.get_object(bat).unwrap().is_transformed);
    assert_eq!(state.get_object(bat).unwrap().name, "Screeching Bat");
}

#[test]
fn stalking_vampire_does_not_have_flying() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);

    let bat = named_permanent(&mut state, &reg, "Screeching Bat", P0);

    // (No hand-seeding of obj.keywords: printed keywords live on the card's
    // active face, so `has_keyword` reads them straight from the registry.)

    // Verify front face has Flying.
    assert!(state.has_keyword(bat, Keyword::Flying, &reg));

    // Add mana and transform.
    state.get_player_mut(P0).mana_pool.add(ManaType::Colorless, 2);
    state.get_player_mut(P0).mana_pool.add(ManaType::Black, 2);

    let behavior = reg.get(state.get_object(bat).unwrap().card_id).unwrap();
    behavior.on_upkeep(&mut state, bat, &[], &reg);
    state = engine::submit_action(
        &state,
        &Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(true) },
        &reg,
    );

    // Now Stalking Vampire — should NOT have Flying.
    assert!(state.get_object(bat).unwrap().is_transformed);
    assert_eq!(state.get_object(bat).unwrap().name, "Stalking Vampire");
    assert!(!state.has_keyword(bat, Keyword::Flying, &reg),
        "Stalking Vampire should not have Flying");
}

#[test]
fn screeching_bat_regains_flying_on_transform_back() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);

    let bat = named_permanent(&mut state, &reg, "Screeching Bat", P0);

    // Start already on the back face. Flipping `is_transformed` is the whole
    // of it — the characteristics accessors read the active face.
    mtg_engine::cards::helpers::apply_transform(&mut state, bat, &reg);

    // Add mana and transform back.
    state.get_player_mut(P0).mana_pool.add(ManaType::Colorless, 2);
    state.get_player_mut(P0).mana_pool.add(ManaType::Black, 2);

    let behavior = reg.get(state.get_object(bat).unwrap().card_id).unwrap();
    behavior.on_upkeep(&mut state, bat, &[], &reg);
    state = engine::submit_action(
        &state,
        &Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(true) },
        &reg,
    );

    // Should be back to Screeching Bat with Flying restored.
    assert!(!state.get_object(bat).unwrap().is_transformed);
    assert_eq!(state.get_object(bat).unwrap().name, "Screeching Bat");
    assert!(state.has_keyword(bat, Keyword::Flying, &reg),
        "Screeching Bat should have Flying after transforming back");
}

#[test]
fn screeching_bat_transform_updates_subtypes() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);

    let bat = named_permanent(&mut state, &reg, "Screeching Bat", P0);

    // Front face is a Bat, per the registry — nothing to seed.
    assert!(state.has_subtype(bat, "Bat", &reg));

    // Add mana and transform.
    state.get_player_mut(P0).mana_pool.add(ManaType::Colorless, 2);
    state.get_player_mut(P0).mana_pool.add(ManaType::Black, 2);

    let behavior = reg.get(state.get_object(bat).unwrap().card_id).unwrap();
    behavior.on_upkeep(&mut state, bat, &[], &reg);
    state = engine::submit_action(
        &state,
        &Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(true) },
        &reg,
    );

    // Stalking Vampire should have "Vampire" subtype, not "Bat".
    assert!(state.has_subtype(bat, "Vampire", &reg),
        "Stalking Vampire should have Vampire subtype");
    assert!(!state.has_subtype(bat, "Bat", &reg),
        "Stalking Vampire should not have Bat subtype");
}

// -------------------------------------------------------------------------
// Ludevic's Test Subject
// -------------------------------------------------------------------------

#[test]
fn ludevics_test_subject_transforms_at_five_counters() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let subject = named_permanent(&mut state, &reg, "Ludevic's Test Subject", P0);
    assert_eq!(state.get_object(subject).unwrap().power, Some(0));


    // Activate 4 times — should not transform yet.
    for _ in 0..4 {
        activate_via_hooks(&mut state, &reg, subject, 0, &[]);
        mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);
    }
    assert!(!state.get_object(subject).unwrap().is_transformed);

    // 5th activation — should transform.
    activate_via_hooks(&mut state, &reg, subject, 0, &[]);
    mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);
    let obj = state.get_object(subject).unwrap();
    assert!(obj.is_transformed);
    assert_eq!(obj.name, "Ludevic's Abomination");
    assert_eq!(
        (state.effective_power(subject, &reg), state.effective_toughness(subject, &reg)),
        (Some(13), Some(13)),
        "the back face's printed size (CR 712.6d)");
    // The back face's keywords and subtypes come from the active face.
    assert!(state.has_keyword(subject, Keyword::Trample, &reg), "back face should have Trample");
    assert!(!state.has_keyword(subject, Keyword::Defender, &reg), "back face should not have Defender");
    assert!(state.has_subtype(subject, "Lizard", &reg));
    assert!(state.has_subtype(subject, "Horror", &reg));
}

/// CR 204.2: the back face carries no mana cost, so its colour comes from its
/// colour indicator. Without one Ludevic's Abomination was colourless and slid
/// past every "blue creature" effect in the set.
#[test]
fn ludevics_abomination_is_blue() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let subject = named_permanent(&mut state, &reg, "Ludevic's Test Subject", P0);
    assert_eq!(state.colors_of(subject, &reg), vec![Color::Blue],
        "the front face is blue from its {{1}}{{U}} cost");

    state.add_counters(subject, CounterType::Hatchling, 4);
    activate_via_hooks(&mut state, &reg, subject, 0, &[]);
    mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);

    assert!(state.get_object(subject).unwrap().is_transformed);
    assert_eq!(state.colors_of(subject, &reg), vec![Color::Blue],
        "the back face's colour indicator is blue (CR 204.2)");
}

/// "Then if there are five or more hatchling counters on it" counts counters,
/// not activations. Anything that puts hatchling counters on it — proliferate
/// (CR 701.34), Doubling Season — moves it toward the flip, so the code cannot
/// keep its own tally of how many times the ability has resolved.
#[test]
fn ludevic_counts_hatchling_counters_it_did_not_put_there_itself() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let subject = named_permanent(&mut state, &reg, "Ludevic's Test Subject", P0);
    state.add_counters(subject, CounterType::Hatchling, 4);

    // A single activation is now the fifth counter.
    activate_via_hooks(&mut state, &reg, subject, 0, &[]);
    mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);

    assert!(state.get_object(subject).unwrap().is_transformed,
        "one activation on top of four counters from elsewhere reaches five");
}

/// "remove all of them" — all, not five. A permanent pushed past the threshold
/// before the ability resolves loses the surplus with the rest.
#[test]
fn ludevic_transforming_removes_every_hatchling_counter() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let subject = named_permanent(&mut state, &reg, "Ludevic's Test Subject", P0);
    state.add_counters(subject, CounterType::Hatchling, 8);

    activate_via_hooks(&mut state, &reg, subject, 0, &[]);
    mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);

    assert!(state.get_object(subject).unwrap().is_transformed);
    assert_eq!(state.get_counter_count(subject, CounterType::Hatchling), 0,
        "all nine counters go, not just five");
}

/// The ability is printed on the front face, so it can only be activated while
/// that face is up (CR 712.6d).
#[test]
fn ludevics_abomination_offers_no_activated_ability() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let subject = named_permanent(&mut state, &reg, "Ludevic's Test Subject", P0);
    state.add_counters(subject, CounterType::Hatchling, 4);
    activate_via_hooks(&mut state, &reg, subject, 0, &[]);
    mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);
    assert!(state.get_object(subject).unwrap().is_transformed);

    let card_id = state.get_object(subject).unwrap().card_id;
    let abilities = reg.get(card_id).unwrap().activated_abilities(&state, subject, &reg);
    assert!(abilities.is_empty(),
        "Ludevic's Abomination's only printed ability is trample");
}

/// Once the ability is on the stack it is its own object and resolves on its
/// own terms (CR 113.7a); transforming is not a zone change, so the permanent
/// underneath it is the same object throughout (CR 400.7, CR 712.15). Nothing
/// in "put a hatchling counter on this creature ... remove all of them" asks
/// which face is up, so activations held on the stack from before the flip
/// land their counters on Ludevic's Abomination, and at five remove them. Their
/// "transform it" does nothing: the permanent has transformed since they went
/// on the stack (CR 701.27g).
///
/// The card used to open its resolution with `if is_transformed { return }`,
/// reasoning that the back face has no activated abilities — which is true and
/// beside the point, since the ability is no longer on the permanent. This test
/// then said the fifth surplus activation flips it back, and simulated "held"
/// activations by activating them after the flip, where 701.27g has nothing to
/// say; all six are on the stack at once here.
#[test]
fn surplus_activations_keep_working_after_the_flip() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let subject = named_permanent(&mut state, &reg, "Ludevic's Test Subject", P0);

    // Six activations on the stack at once, four counters on it already.
    state.add_counters(subject, CounterType::Hatchling, 4);
    for _ in 0..6 {
        activate_via_hooks(&mut state, &reg, subject, 0, &[]);
    }

    // The first to resolve reaches five and flips it.
    mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);
    assert!(state.get_object(subject).unwrap().is_transformed,
        "precondition: it is Ludevic's Abomination now");

    for expected in 1..=4 {
        mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);
        assert_eq!(state.get_counter_count(subject, CounterType::Hatchling), expected,
            "the counter goes on the permanent whichever face is up");
        assert!(state.get_object(subject).unwrap().is_transformed,
            "four counters is not five");
    }

    // The last removes them all, and does not transform it: it has transformed
    // since this activation went on the stack.
    mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);
    assert!(state.stack.is_empty());
    let obj = state.get_object(subject).unwrap();
    assert!(obj.is_transformed, "\"transform it\" is ignored after a transform since it was activated (CR 701.27g)");
    assert_eq!(state.name_of(subject, &reg), "Ludevic's Abomination");
    assert_eq!(state.get_counter_count(subject, CounterType::Hatchling), 0, "\"remove all of them\" still happens");
}

// -------------------------------------------------------------------------
// Thraben Sentry
// -------------------------------------------------------------------------

#[test]
fn thraben_sentry_transforms_when_creature_dies() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let sentry = named_permanent(&mut state, &reg, "Thraben Sentry", P0);
    let other = ready_creature(&mut state, P0, 1, 1);

    assert!(!state.get_object(sentry).unwrap().is_transformed);

    // Simulate another creature dying — presents "you may transform" choice.
    let behavior = reg.get(state.get_object(sentry).unwrap().card_id).unwrap();
    behavior.on_any_creature_dies(&mut state, sentry, other, P0, &[], 1, false, &[], &reg);

    // Oracle: "you may transform" — choice should be presented.
    assert!(state.awaiting_action.is_some(), "Should present 'you may transform' choice");

    // Player chooses yes.
    state = engine::submit_action(
        &state,
        &Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(true) },
        &reg,
    );

    assert!(state.get_object(sentry).unwrap().is_transformed);
    assert_eq!(state.get_object(sentry).unwrap().name, "Thraben Militia");
    assert_eq!(
        (state.effective_power(sentry, &reg), state.effective_toughness(sentry, &reg)),
        (Some(5), Some(4)),
        "Thraben Militia is a 5/4 — its back face's printed size (CR 712.6d)");
    // CR 204.2: the back face has no mana cost, so this can only come from the
    // colour indicator. Without one it would be colourless.
    assert_eq!(state.colors_of(sentry, &reg), vec![Color::White],
        "Thraben Militia is white by its colour indicator");
    assert!(state.has_keyword(sentry, Keyword::Trample, &reg),
        "and it has trample");
    assert!(!state.has_keyword(sentry, Keyword::Vigilance, &reg),
        "but not the front face's vigilance");
}

#[test]
fn thraben_sentry_does_not_transform_when_opponent_creature_dies() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let sentry = named_permanent(&mut state, &reg, "Thraben Sentry", P0);
    let opp_creature = ready_creature(&mut state, P1, 1, 1);

    let behavior = reg.get(state.get_object(sentry).unwrap().card_id).unwrap();
    behavior.on_any_creature_dies(&mut state, sentry, opp_creature, P1, &[], 1, false, &[], &reg);

    // Should NOT transform.
    assert!(!state.get_object(sentry).unwrap().is_transformed);
}

/// Ruling: "If multiple creatures you control die simultaneously, Thraben
/// Sentry's ability will trigger that many times. Only the first one to
/// resolve will cause it to transform."
///
/// Both halves matter and they are separate claims: the ability is a
/// leaves-the-battlefield trigger that looks back at each death, so two deaths
/// put two copies on the stack — and the second, resolving against a Sentry
/// that is now Thraben Militia, must not flip it back.
#[test]
fn two_simultaneous_deaths_trigger_twice_and_transform_once() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let sentry = named_permanent(&mut state, &reg, "Thraben Sentry", P0);
    let a = ready_creature(&mut state, P0, 1, 1);
    let b = ready_creature(&mut state, P0, 1, 1);

    mtg_engine::destruction::try_destroy_all(&mut state, &[a, b], &reg);
    mtg_engine::sba::check_state_based_actions(&mut state, &reg);
    mtg_engine::triggers::collect_triggers(&mut state, &reg);

    assert_eq!(state.stack.len(), 2,
        "two creatures died, so the ability triggered twice");

    // The first to resolve asks, and is answered yes.
    mtg_engine::triggers::process_triggers(&mut state, &reg);
    assert!(state.awaiting_action.is_some(), "the first trigger asks");
    let mut state = engine::submit_action(
        &state,
        &Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(true) },
        &reg,
    );
    assert_eq!(state.get_object(sentry).unwrap().name, "Thraben Militia",
        "the first one transforms it");
    assert_eq!(state.stack.len(), 1, "the second trigger is still there");

    // The second resolves against a Sentry that is already a Militia.
    mtg_engine::triggers::process_triggers(&mut state, &reg);
    assert!(state.awaiting_action.is_none(),
        "the second does not ask again — there is nothing left for it to do");
    assert_eq!(state.get_object(sentry).unwrap().name, "Thraben Militia",
        "and above all it does not flip back");
    assert_eq!(state.stack.len(), 0);
}

/// A watcher that dies in the same event as the creature it sees die
/// triggers from the face it had (CR 603.10a, 712.6d): leaving the
/// battlefield turns a double-faced card face up (712.6a), and the face
/// was read off the card after its move, so a Thraben Militia, which has
/// no death trigger, dying beside another creature raised Thraben Sentry's,
/// which then sat on the stack doing nothing. A Sentry dying so still
/// triggers.
#[test]
fn a_watcher_dying_with_the_creature_triggers_from_the_face_it_had() {
    let reg = registry();
    for transformed in [true, false] {
        let mut state = game_at_step(Step::PrecombatMain, P0);
        let sentry = named_permanent(&mut state, &reg, "Thraben Sentry", P0);
        if transformed {
            mtg_engine::cards::helpers::apply_transform(&mut state, sentry, &reg);
            assert_eq!(state.get_object(sentry).unwrap().name, "Thraben Militia");
        }
        let other = ready_creature(&mut state, P0, 1, 1);

        mtg_engine::destruction::try_destroy_all(&mut state, &[sentry, other], &reg);
        mtg_engine::sba::check_state_based_actions(&mut state, &reg);
        mtg_engine::triggers::collect_triggers(&mut state, &reg);

        let face = if transformed { "Thraben Militia" } else { "Thraben Sentry" };
        assert_eq!(state.get_object(sentry).unwrap().zone, Zone::Graveyard, "{face} died");
        let triggers = state.stack.len() + state.pending_trigger_pushes_ap.len() + state.pending_trigger_pushes_nap.len();
        assert_eq!(triggers, usize::from(!transformed),
            "{face}, dying beside another creature, triggers {} (stack {:?})",
            if transformed { "nothing: Militia has no death trigger" } else { "once" }, state.stack);
    }
}

// -------------------------------------------------------------------------
// Bloodline Keeper
// -------------------------------------------------------------------------

#[test]
fn bloodline_keeper_creates_vampire_token() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let keeper = named_permanent(&mut state, &reg, "Bloodline Keeper", P0);

    activate_via_hooks(&mut state, &reg, keeper, 0, &[]);
    mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);

    // Should have a Vampire token.
    assert_eq!(count_tokens_named(&state, "Vampire Token"), 1);
    let token = find_token_named(&state, "Vampire Token").unwrap();
    let obj = state.get_object(token).unwrap();
    assert_eq!(obj.power, Some(2));
    assert_eq!(obj.toughness, Some(2));
}

/// CR 701.27g, #987: an activated ability of a permanent that transforms it
/// does nothing if the permanent has transformed since the ability went on
/// the stack. Two Bloodline Keeper "{B}: Transform" activations on the stack
/// at once flip it once: the second resolves against a Lord of Lineage and
/// must not turn it back into a Keeper.
#[test]
fn two_bloodline_keeper_transforms_on_the_stack_transform_it_once() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let keeper = named_permanent(&mut state, &reg, "Bloodline Keeper", P0);
    for _ in 0..4 {
        state.create_token_with_subtypes("", P0, 2, 2, vec![Color::Black], vec![CardType::Creature],
            vec![Keyword::Flying], vec!["Vampire".into()], &reg);
    }

    activate_via_hooks(&mut state, &reg, keeper, 1, &[]);
    activate_via_hooks(&mut state, &reg, keeper, 1, &[]);
    assert_eq!(state.stack.len(), 2, "both activations are on the stack");

    mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);
    assert_eq!(state.name_of(keeper, &reg), "Lord of Lineage", "the first one transforms it");

    mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);
    assert!(state.stack.is_empty());
    assert_eq!(state.name_of(keeper, &reg), "Lord of Lineage",
        "the second does nothing: it has transformed since that ability went on the stack");

    // And Lord of Lineage has no transform ability of its own to activate.
    let card_id = state.get_object(keeper).unwrap().card_id;
    let abilities = reg.get(card_id).unwrap().activated_abilities(&state, keeper, &reg);
    assert!(abilities.iter().all(|a| a.ability_index != 1), "Lord of Lineage has no transform ability");
}

// -------------------------------------------------------------------------
// Mikaeus, the Lunarch
// -------------------------------------------------------------------------

#[test]
fn mikaeus_enters_with_x_counters() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    // Create Mikaeus with x_value = 3.
    let card_id = reg.get_id_by_name("Mikaeus, the Lunarch").unwrap();
    let id = state.create_object(card_id, P0, Zone::Stack, Some(0), Some(0));
    state.get_object_mut(id).unwrap().name = "Mikaeus, the Lunarch".into();
    state.get_object_mut(id).unwrap().x_value = Some(3);

    let behavior = reg.get(card_id).unwrap();
    behavior.on_resolve(&mut state, id, &[], &reg);

    assert_eq!(state.get_object(id).unwrap().zone, Zone::Battlefield);
    assert_eq!(state.get_counter_count(id, CounterType::PlusOnePlusOne), 3);
}

#[test]
fn mikaeus_distributes_counters() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let mikaeus = named_permanent(&mut state, &reg, "Mikaeus, the Lunarch", P0);
    // Give Mikaeus 2 +1/+1 counters.
    state.add_counters(mikaeus, CounterType::PlusOnePlusOne, 2);

    let other1 = ready_creature(&mut state, P0, 2, 2);
    let other2 = ready_creature(&mut state, P0, 1, 1);
    let theirs = ready_creature(&mut state, P1, 2, 2);

    // Use ability 1: remove a counter, give +1/+1 to each other creature.
    activate_via_hooks(&mut state, &reg, mikaeus, 1, &[]);
    mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);

    // Mikaeus should have lost a counter.
    assert_eq!(state.get_counter_count(mikaeus, CounterType::PlusOnePlusOne), 1,
        "the removed counter is the cost, and \"each OTHER creature\" is not \
         Mikaeus — so it is down one and gained none");
    // Other creatures should each have a counter.
    assert_eq!(state.get_counter_count(other1, CounterType::PlusOnePlusOne), 1);
    assert_eq!(state.get_counter_count(other2, CounterType::PlusOnePlusOne), 1);
    assert_eq!(state.get_counter_count(theirs, CounterType::PlusOnePlusOne), 0,
        "\"each other creature YOU control\" — an opponent's creature gets nothing");
}

/// "{T}, Remove a +1/+1 counter from Mikaeus: ..." — the removal is a cost, so
/// a Mikaeus down to its last counter pays it, becomes a 0/0, and is gone to
/// state-based action (CR 704.5f) before the ability resolves. The ability is
/// on the stack independently of it (CR 113.7a), so the rest of the team still
/// gets their counters.
#[test]
fn mikaeus_can_pay_its_last_counter_and_die_before_the_ability_resolves() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let mikaeus = named_permanent(&mut state, &reg, "Mikaeus, the Lunarch", P0);
    state.add_counters(mikaeus, CounterType::PlusOnePlusOne, 1);
    let friend = ready_creature(&mut state, P0, 2, 2);

    // Ability 1 specifically — `activate_onto_stack` would take whichever is
    // offered first, and with a counter on it both are.
    let mut state = mtg_engine::engine::submit_action(&state, &Action::ActivateAbility {
        object_id: mikaeus, ability_index: 1, targets: vec![],
        tap_plan: vec![], sacrifice: None, x_value: None, source_card_id: None,
    }, &reg);
    // The cost is paid, so Mikaeus is a 0/0 with its ability still on the stack.
    assert_eq!(state.get_counter_count(mikaeus, CounterType::PlusOnePlusOne), 0);
    mtg_engine::sba::check_state_based_actions(&mut state, &reg);
    assert_eq!(state.get_object(mikaeus).unwrap().zone, Zone::Graveyard,
        "a 0/0 does not stay on the battlefield");

    mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);
    assert_eq!(state.get_counter_count(friend, CounterType::PlusOnePlusOne), 1,
        "the ability resolves without its source (CR 113.7a)");
}

/// CR 601.2h: a cost that cannot be paid cannot be chosen. With no +1/+1
/// counters on it, only the first ability is on offer.
#[test]
fn mikaeus_second_ability_needs_a_counter_to_remove() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let mikaeus = named_permanent(&mut state, &reg, "Mikaeus, the Lunarch", P0);
    ready_creature(&mut state, P0, 2, 2);

    let offered = |s: &mtg_engine::state::GameState| -> usize {
        mtg_engine::engine::legal_actions(s, &reg).actions.iter()
            .filter(|a| matches!(a, Action::ActivateAbility { object_id, .. } if *object_id == mikaeus))
            .count()
    };
    assert_eq!(offered(&state), 1, "no counters, so only \"{{T}}: put a counter\"");

    state.add_counters(mikaeus, CounterType::PlusOnePlusOne, 1);
    assert_eq!(offered(&state), 2, "with a counter to remove, both are payable");
}

/// CR 118.3: one tap pays one cost. Both of Mikaeus's abilities need {T}, so
/// using either one takes the other off the table until it untaps.
#[test]
fn mikaeus_only_gets_one_of_its_two_tap_abilities_per_untap() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let mikaeus = named_permanent(&mut state, &reg, "Mikaeus, the Lunarch", P0);
    state.add_counters(mikaeus, CounterType::PlusOnePlusOne, 2);
    ready_creature(&mut state, P0, 2, 2);

    let state = mtg_engine::engine::submit_action(&state, &Action::ActivateAbility {
        object_id: mikaeus, ability_index: 1, targets: vec![],
        tap_plan: vec![], sacrifice: None, x_value: None, source_card_id: None,
    }, &reg);
    assert!(state.get_object(mikaeus).unwrap().tapped, "the {{T}} was paid");
    assert!(!offers_ability_of(&state, &reg, mikaeus),
        "a tapped Mikaeus cannot pay {{T}} again for the other ability");
}

// -------------------------------------------------------------------------
// Garruk Relentless
// -------------------------------------------------------------------------

#[test]
fn garruk_creates_wolf_token() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let garruk = named_permanent(&mut state, &reg, "Garruk Relentless", P0);
    set_loyalty(&mut state, garruk, 3);

    let behavior = reg.get(state.get_object(garruk).unwrap().card_id).unwrap();
    behavior.on_loyalty_ability(&mut state, garruk, 1, &[], &reg);

    assert_eq!(count_tokens_named(&state, "Wolf Token"), 1);
    let wolf = find_token_named(&state, "Wolf Token").unwrap();
    assert_eq!(state.get_object(wolf).unwrap().power, Some(2));
}

#[test]
fn garruk_transforms_at_two_or_fewer_loyalty() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let garruk = named_permanent(&mut state, &reg, "Garruk Relentless", P0);
    set_loyalty(&mut state, garruk, 2);

    let behavior = reg.get(state.get_object(garruk).unwrap().card_id).unwrap();
    // Use the wolf token ability (costs 0 loyalty).
    behavior.on_loyalty_ability(&mut state, garruk, 1, &[], &reg);

    // Transform is now a state-triggered ability: SBA detects the condition and
    // queues a trigger, which then goes on the stack and resolves.
    check_state_based_actions(&mut state, &reg);
    mtg_engine::triggers::process_triggers(&mut state, &reg);

    // Should have transformed.
    assert!(state.get_object(garruk).unwrap().is_transformed);
    assert_eq!(state.get_object(garruk).unwrap().name, "Garruk, the Veil-Cursed");
}

#[test]
fn garruk_back_face_creates_deathtouch_wolf() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let garruk = named_permanent(&mut state, &reg, "Garruk Relentless", P0);
    set_loyalty(&mut state, garruk, 2);
    helpers::apply_transform(&mut state, garruk, &reg);

    let behavior = reg.get(state.get_object(garruk).unwrap().card_id).unwrap();
    // +1: Create a 1/1 black Wolf with deathtouch (ability_index 10).
    behavior.on_loyalty_ability(&mut state, garruk, 10, &[], &reg);

    assert_eq!(count_tokens_named(&state, "Wolf Token"), 1, "Should create a Wolf token");
    let wolf = find_token_named(&state, "Wolf Token").unwrap();
    let obj = state.get_object(wolf).unwrap();
    assert_eq!(obj.power, Some(1), "Wolf should be 1/1");
    assert_eq!(obj.toughness, Some(1), "Wolf should be 1/1");
    assert!(obj.keywords.contains(&Keyword::Deathtouch), "Wolf should have deathtouch");
}

#[test]
fn garruk_back_face_sacrifice_to_tutor() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let garruk = named_permanent(&mut state, &reg, "Garruk Relentless", P0);
    set_loyalty(&mut state, garruk, 3);
    helpers::apply_transform(&mut state, garruk, &reg);

    // Put a creature on the battlefield to sacrifice.
    let sac_target = ready_creature(&mut state, P0, 1, 1);
    state.get_object_mut(sac_target).unwrap().card_types = vec![CardType::Creature];

    // Put a creature card in the library.
    let lib_creature = spell_in_hand(&mut state, &reg, "Grizzly Bears", P0);
    state.move_object(lib_creature, Zone::Library, &reg);
    state.get_player_mut(P0).library_order.push(lib_creature);
    if let Some(obj) = state.get_object_mut(lib_creature) {
        obj.card_types = vec![CardType::Creature];
    }

    let behavior = reg.get(state.get_object(garruk).unwrap().card_id).unwrap();
    // -1: Sacrifice a creature, search for a creature card (ability_index 11).
    behavior.on_loyalty_ability(&mut state, garruk, 11, &[], &reg);

    // Sac target should be in graveyard.
    assert_eq!(state.get_object(sac_target).unwrap().zone, Zone::Graveyard,
        "Sacrificed creature should be in graveyard");

    // CR 701.23b: the find is offered rather than taken, even with one
    // creature card in the library.
    let state = answer_library_search(&state, &reg, Some(lib_creature));

    // Library creature should now be in hand.
    assert_eq!(state.get_object(lib_creature).unwrap().zone, Zone::Hand,
        "Tutored creature should be in hand");
}

#[test]
fn garruk_back_face_tutor_presents_sacrifice_choice() {
    // With multiple creatures, the -1 ability should present a sacrifice choice.
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let garruk = named_permanent(&mut state, &reg, "Garruk Relentless", P0);
    set_loyalty(&mut state, garruk, 4);
    helpers::apply_transform(&mut state, garruk, &reg);

    // Two creatures to choose from.
    let creature1 = ready_creature(&mut state, P0, 1, 1);
    state.get_object_mut(creature1).unwrap().card_types = vec![CardType::Creature];
    let creature2 = ready_creature(&mut state, P0, 3, 3);
    state.get_object_mut(creature2).unwrap().card_types = vec![CardType::Creature];

    let behavior = reg.get(state.get_object(garruk).unwrap().card_id).unwrap();
    behavior.on_loyalty_ability(&mut state, garruk, 11, &[], &reg);

    // Should be awaiting a sacrifice choice (not auto-selected).
    assert!(state.awaiting_action.is_some(),
        "Should present sacrifice choice when multiple creatures available");

    // Resolve with the specific creature we want to sacrifice.
    let new_state = engine::submit_action(
        &state,
        &Action::ResolveChoice {
            choice: ResolvedChoice::ChosenTarget(Some(mtg_engine::actions::Target::Object(creature1))),
        },
        &reg,
    );

    // creature1 should be sacrificed (in graveyard).
    assert_eq!(new_state.get_object(creature1).unwrap().zone, Zone::Graveyard,
        "Chosen creature should be sacrificed");
    // creature2 should still be on the battlefield.
    assert_eq!(new_state.get_object(creature2).unwrap().zone, Zone::Battlefield,
        "Non-chosen creature should remain on battlefield");
}

/// Garruk, the Veil-Cursed's -1 searches the library of the player who
/// activated it (CR 602.2a: "you" is the ability's controller), not of
/// whoever controls Garruk by the time it resolves. It sacrificed the
/// activator's creature and then searched the new controller's library.
#[test]
fn garruk_back_face_tutor_searches_the_activators_library() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let garruk = named_permanent(&mut state, &reg, "Garruk Relentless", P0);
    set_loyalty(&mut state, garruk, 3);
    helpers::apply_transform(&mut state, garruk, &reg);
    let sac_target = ready_creature(&mut state, P0, 1, 1);
    state.get_object_mut(sac_target).unwrap().card_types = vec![CardType::Creature];
    let mut in_library = |player| {
        let card = spell_in_hand(&mut state, &reg, "Grizzly Bears", player);
        state.move_object(card, Zone::Library, &reg);
        state.get_player_mut(player).library_order.push(card);
        card
    };
    let ours = in_library(P0);
    let theirs = in_library(P1);

    // P0 activated the -1; P1 took Garruk before it resolved.
    state.get_object_mut(garruk).unwrap().controller = P1;
    state.resolving_ability_activator = Some(P0);
    let behavior = reg.get(state.get_object(garruk).unwrap().card_id).unwrap();
    behavior.on_loyalty_ability(&mut state, garruk, 11, &[], &reg);

    assert_eq!(state.get_object(sac_target).unwrap().zone, Zone::Graveyard,
        "the activator's creature is sacrificed");
    match &state.awaiting_action {
        Some(mtg_engine::state::AwaitingAction::ResolutionChoice {
            player, choice: mtg_engine::state::ResolutionChoiceKind::ChooseFromLibrary { options, searcher, .. }, ..
        }) => {
            assert_eq!((*player, *searcher), (P0, P0), "the activator searches");
            assert_eq!(options, &vec![ours], "in their own library; {theirs:?} is in the other player's");
        }
        other => panic!("expected a library search, got {other:?}"),
    }
}

/// Garruk, the Veil-Cursed's -1: "Search your library for a creature card, reveal
/// it, put it into your hand, then shuffle." The shuffle is the part that is easy
/// to leave out, so assert it: over repeated runs the remaining library must come
/// back in more than one order. A single run cannot tell a shuffle from a no-op.
#[test]
fn garruk_back_face_tutor_shuffles_library() {
    let reg = registry();

    let run = |seed: u64| {
        let mut state = game_at_step(Step::PrecombatMain, P0);
        state.rng_state = seed;
        let garruk = named_permanent(&mut state, &reg, "Garruk Relentless", P0);
        set_loyalty(&mut state, garruk, 4);
        helpers::apply_transform(&mut state, garruk, &reg);

        let sac_target = ready_creature(&mut state, P0, 1, 1);
        state.get_object_mut(sac_target).unwrap().card_types = vec![CardType::Creature];

        let mut lib_ids = Vec::new();
        for name in &["Grizzly Bears", "Doom Blade", "Giant Growth", "Divination", "Lightning Bolt"] {
            let id = spell_in_hand(&mut state, &reg, name, P0);
            state.move_object(id, Zone::Library, &reg);
            state.get_player_mut(P0).library_order.push(id);
            if *name == "Grizzly Bears" {
                state.get_object_mut(id).unwrap().card_types = vec![CardType::Creature];
            }
            lib_ids.push(id);
        }
        let before = state.get_player(P0).library_order.clone();

        let behavior = reg.get(state.get_object(garruk).unwrap().card_id).unwrap();
        behavior.on_loyalty_ability(&mut state, garruk, 11, &[], &reg);
        // CR 701.23b: the find is offered rather than taken.
        let state = answer_library_search(&state, &reg, Some(lib_ids[0]));

        let after = state.get_player(P0).library_order.clone();
        assert!(!after.contains(&lib_ids[0]),
            "the tutored creature is in hand, not still in the library");
        assert_eq!(after.len(), before.len() - 1,
            "exactly one card left the library");
        assert_eq!(state.get_object(lib_ids[0]).unwrap().zone, Zone::Hand,
            "the tutored creature ends up in hand");
        after
    };

    let first = run(0);
    // Four cards remain, so a library that was not shuffled comes back in the
    // same order whatever the seed. Twenty seeds that all agree would mean the
    // shuffle never happened.
    let shuffled = (1..21u64).any(|seed| run(seed) != first);
    assert!(shuffled, "the library came back in the same order under 20 seeds — it was never shuffled");
}

#[test]
fn garruk_back_face_overrun() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let garruk = named_permanent(&mut state, &reg, "Garruk Relentless", P0);
    set_loyalty(&mut state, garruk, 4);
    helpers::apply_transform(&mut state, garruk, &reg);

    // Put 2 creature cards in graveyard.
    for _ in 0..2 {
        let c = ready_creature(&mut state, P0, 1, 1);
        state.get_object_mut(c).unwrap().card_types = vec![CardType::Creature];
        state.move_object(c, Zone::Graveyard, &reg);
    }

    // Put a creature on the battlefield.
    let creature = ready_creature(&mut state, P0, 3, 3);
    state.get_object_mut(creature).unwrap().card_types = vec![CardType::Creature];

    let behavior = reg.get(state.get_object(garruk).unwrap().card_id).unwrap();
    // -3: Creatures get +X/+X and trample (ability_index 12).
    behavior.on_loyalty_ability(&mut state, garruk, 12, &[], &reg);

    // X should be 2 (2 creature cards in graveyard).
    // Creature should have +2/+2 until end of turn.
    let has_buff = state.until_end_of_turn.iter()
        .any(|e| matches!(e, mtg_engine::state::TemporaryEffect::ModifyPT { target, power_mod, toughness_mod } if *target == creature && *power_mod == 2 && *toughness_mod == 2));
    assert!(has_buff, "Creature should have +2/+2 until end of turn");

    // Should have trample.
    let has_trample = state.until_end_of_turn.iter()
        .any(|e| matches!(e, mtg_engine::state::TemporaryEffect::GrantKeyword { target, keyword } if *target == creature && *keyword == Keyword::Trample));
    assert!(has_trample, "Creature should have trample until end of turn");
}

#[test]
fn garruk_back_face_loyalty_abilities_shown_when_transformed() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let garruk = named_permanent(&mut state, &reg, "Garruk Relentless", P0);
    set_loyalty(&mut state, garruk, 3);
    helpers::apply_transform(&mut state, garruk, &reg);

    let behavior = reg.get(state.get_object(garruk).unwrap().card_id).unwrap();
    let abilities = behavior.loyalty_abilities(&state, garruk);

    // Back face should have 3 abilities with indices 10, 11, 12.
    assert_eq!(abilities.len(), 3, "Back face should have 3 loyalty abilities");
    assert_eq!(abilities[0].ability_index, 10);
    assert_eq!(abilities[0].loyalty_change, 1); // +1
    assert_eq!(abilities[1].ability_index, 11);
    assert_eq!(abilities[1].loyalty_change, -1); // -1
    assert_eq!(abilities[2].ability_index, 12);
    assert_eq!(abilities[2].loyalty_change, -3); // -3
}

// -------------------------------------------------------------------------
// Civilized Scholar
// -------------------------------------------------------------------------

#[test]
fn civilized_scholar_discard_creature_transforms() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let scholar = named_permanent(&mut state, &reg, "Civilized Scholar", P0);

    // Put a card in the library (will be drawn).
    let lib_card = spell_in_hand(&mut state, &reg, "Grizzly Bears", P0);
    state.move_object(lib_card, Zone::Library, &reg);
    state.players[0].library_order = vec![lib_card];

    // Put a non-creature in hand (so we have a choice after drawing).
    let _hand_spell = spell_in_hand(&mut state, &reg, "Doom Blade", P0);

    // Activate the ability — draws a card, then prompts for discard.
    let new_state = activate(&state, &reg, scholar, 0, vec![]);

    // Should be awaiting a discard choice now.
    assert!(new_state.awaiting_action.is_some(),
        "Should be awaiting discard choice");

    // Choose to discard the creature (Grizzly Bears we drew).
    let new_state = engine::submit_action(
        &new_state,
        &Action::ResolveChoice { choice: ResolvedChoice::ChosenCard(lib_card) },
        &reg,
    );

    // Should have transformed (discarded a creature).
    assert!(new_state.get_object(scholar).unwrap().is_transformed,
        "Should transform after discarding a creature");
    assert_eq!(new_state.get_object(scholar).unwrap().name, "Homicidal Brute");
    assert!(!new_state.get_object(scholar).unwrap().tapped,
        "Should be untapped after transform");
}

#[test]
fn civilized_scholar_discard_noncreature_no_transform() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let scholar = named_permanent(&mut state, &reg, "Civilized Scholar", P0);

    // Put a card in the library (will be drawn).
    let lib_card = spell_in_hand(&mut state, &reg, "Doom Blade", P0);
    state.move_object(lib_card, Zone::Library, &reg);
    state.players[0].library_order = vec![lib_card];

    // Put a creature in hand.
    let hand_creature = spell_in_hand(&mut state, &reg, "Grizzly Bears", P0);

    // Activate the ability.
    let new_state = activate(&state, &reg, scholar, 0, vec![]);

    // Should be awaiting a discard choice.
    assert!(new_state.awaiting_action.is_some());

    // Choose to discard the non-creature (Doom Blade we drew), keeping the creature.
    let new_state = engine::submit_action(
        &new_state,
        &Action::ResolveChoice { choice: ResolvedChoice::ChosenCard(lib_card) },
        &reg,
    );

    // Should NOT transform (discarded a non-creature).
    assert!(!new_state.get_object(scholar).unwrap().is_transformed,
        "Should NOT transform after discarding a non-creature");
    assert_eq!(new_state.get_object(scholar).unwrap().name, "Civilized Scholar");
    // Should still be tapped (no untap since no transform).
    assert!(new_state.get_object(scholar).unwrap().tapped,
        "Should remain tapped when no transform");

    // The creature should still be in hand.
    assert_eq!(new_state.get_object(hand_creature).unwrap().zone, Zone::Hand,
        "Player chose to keep the creature in hand");
}

// -------------------------------------------------------------------------
// Garruk Relentless — the rest
// -------------------------------------------------------------------------

// CR 702.16e: protection prevents all damage from sources with the matching quality.
// Garruk's ability 0 deals 3 damage inline (damage_marked += 3), skipping has_protection_from.
#[test]
fn garruk_damage_respects_protection() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let garruk = named_permanent(&mut state, &reg, "Garruk Relentless", P0);
    set_loyalty(&mut state, garruk, 3);
    state.get_object_mut(garruk).unwrap().subtypes.push("Green".into());

    let creature = ready_creature(&mut state, P1, 2, 4);
    state.get_object_mut(creature).unwrap().instance_continuous_effects = Some(vec![
        ContinuousEffect::ProtectionFromSubtype {
            subtype: "Green".into(),
            scope: EffectScope::OnSelf,
        },
    ]);

    let behavior = reg.get(state.get_object(garruk).unwrap().card_id).unwrap();
    behavior.on_loyalty_ability(&mut state, garruk, 0, &[Target::Object(creature)], &reg);

    assert_eq!(
        state.get_object(creature).unwrap().damage_marked, 0,
        "CR 702.16e: creature with protection from green takes 0 damage from Garruk"
    );
}

// CR 702.15b: a source with lifelink causes its controller to gain life
// equal to the damage dealt. Garruk's ability 0 has the creature deal power
// as damage to Garruk by directly decrementing loyalty counters, bypassing
// the lifelink check in apply_pending_effect.
#[test]
fn garruk_fight_creature_lifelink_gains_life() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let garruk = named_permanent(&mut state, &reg, "Garruk Relentless", P0);
    set_loyalty(&mut state, garruk, 3);

    let creature = ready_creature(&mut state, P1, 2, 2);
    state.get_object_mut(creature).unwrap().keywords.push(Keyword::Lifelink);

    let behavior = reg.get(state.get_object(garruk).unwrap().card_id).unwrap();
    behavior.on_loyalty_ability(&mut state, garruk, 0, &[Target::Object(creature)], &reg);

    assert_eq!(
        state.players[1].life, 22,
        "CR 702.15b: opponent gains 2 life from lifelink creature dealing 2 damage to Garruk"
    );
}

/// #988: Homicidal Brute's end-step trigger is the back face's ability
/// whichever face is up when it resolves (CR 113.7a, CR 712.6). Moonmist in
/// response flips the Brute to Civilized Scholar; the trigger still taps it,
/// and only "then transform it" does nothing (CR 701.27g). Reading the face
/// up now made the whole trigger do nothing, leaving the Scholar untapped.
#[test]
fn a_brute_flipped_in_response_is_still_tapped_and_does_not_flip_back() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::EndStep, P0);
    let scholar = named_permanent(&mut state, &registry, "Civilized Scholar", P0);
    helpers::apply_transform(&mut state, scholar, &registry);
    assert_eq!(state.name_of(scholar, &registry), "Homicidal Brute");

    state.events.push(GameEvent::StepStarted { step: Step::EndStep });
    mtg_engine::triggers::collect_triggers(&mut state, &registry);
    assert!(!state.stack.is_empty(), "the Brute's end-step trigger is on the stack");

    // In response, something transforms it (Moonmist).
    helpers::apply_transform(&mut state, scholar, &registry);
    assert_eq!(state.name_of(scholar, &registry), "Civilized Scholar");

    mtg_engine::triggers::resolve_next_trigger(&mut state, &registry);
    let obj = state.get_object(scholar).unwrap();
    assert!(obj.tapped, "the trigger still taps the permanent");
    assert_eq!(state.name_of(scholar, &registry), "Civilized Scholar",
        "it has transformed since the ability went on the stack, so it stays (CR 701.27g)");
}

// -------------------------------------------------------------------------
// From the bug-audit files, re-filed by the rule each one exercises.
// -------------------------------------------------------------------------

/// Bug: Garruk Relentless doesn't set `is_legendary` in `on_resolve`,
/// so the legend rule may not apply to it.
#[test]
fn bug_garruk_relentless_not_legendary_on_battlefield() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    // Cast Garruk
    let garruk = castable_spell(&mut state, &registry, "Garruk Relentless", P0);
    state = cast_and_resolve(&state, &registry, garruk, vec![]);

    // Check if Garruk has the Legendary supertype recognized
    let card_id = state.get_object(garruk).unwrap().card_id;
    let data = registry.card_data(card_id).unwrap();
    let is_legendary_in_data = data.supertypes.contains(&Supertype::Legendary);

    // Also check the object-level flag
    let obj_legendary = state.get_object(garruk).is_some_and(|o| o.is_legendary);

    // BUG: is_legendary not set on the object
    assert!(is_legendary_in_data, "Garruk should be Legendary in card data");
    assert!(obj_legendary,
        "Garruk should have is_legendary set on the object for legend rule enforcement");
}

// -------------------------------------------------------------------------
// Civilized Scholar — the rest
// -------------------------------------------------------------------------

const P0: PlayerId = PlayerId(0);

#[test]
fn front_face_civilized_scholar_has_no_end_step_trigger() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::EndStep, P0);
    let scholar = named_permanent(&mut state, &registry, "Civilized Scholar", P0);
    assert!(!state.get_object(scholar).unwrap().is_transformed,
        "setup sanity: scholar should be on front face");

    state.events.push(GameEvent::StepStarted { step: Step::EndStep });
    mtg_engine::triggers::collect_triggers(&mut state, &registry);

    let end_step_triggers = state.stack.iter().filter(|e| matches!(e,
        StackEntry::Trigger(PendingTrigger { source: TriggerSource { .. }, event: TriggerEvent::EndStep, .. })
    )).count();
    assert_eq!(end_step_triggers, 0,
        "Front-face Civilized Scholar has no EndStep trigger per oracle");
}

#[test]
fn back_face_homicidal_brute_has_end_step_trigger() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::EndStep, P0);
    let scholar = named_permanent(&mut state, &registry, "Civilized Scholar", P0);

    // Transform to Homicidal Brute (back face) via the shared helper.
    helpers::apply_transform(&mut state, scholar, &registry);
    assert!(state.get_object(scholar).unwrap().is_transformed);
    assert_eq!(state.get_object(scholar).unwrap().name, "Homicidal Brute");

    state.events.push(GameEvent::StepStarted { step: Step::EndStep });
    mtg_engine::triggers::collect_triggers(&mut state, &registry);

    let end_step_triggers = state.stack.iter().filter(|e| matches!(e,
        StackEntry::Trigger(PendingTrigger { source: TriggerSource { .. }, event: TriggerEvent::EndStep, .. })
    )).count();
    assert_eq!(end_step_triggers, 1,
        "Back-face Homicidal Brute should fire its end-step transform-back trigger");
}

/// CR 113.7a, 701.27g: Homicidal Brute's end-step ability, answered by
/// Moonmist turning the Brute (a Human) back into Civilized Scholar, is still
/// the Brute's: it taps the Scholar, and its "then transform it" is ignored,
/// the permanent having transformed since the ability went on the stack. The
/// card used to check the face up at resolution and do nothing at all.
#[test]
fn homicidal_brutes_end_step_ability_taps_it_after_a_transform_in_response() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::EndStep, P0);
    let scholar = named_permanent(&mut state, &registry, "Civilized Scholar", P0);
    helpers::apply_transform(&mut state, scholar, &registry);
    state.events.push(GameEvent::StepStarted { step: Step::EndStep });
    mtg_engine::triggers::collect_triggers(&mut state, &registry);
    assert_eq!(state.stack.len(), 1, "the Brute's end-step trigger is on the stack");

    // Moonmist, in response.
    helpers::apply_transform(&mut state, scholar, &registry);
    assert_eq!(state.name_of(scholar, &registry), "Civilized Scholar");
    mtg_engine::triggers::resolve_next_trigger(&mut state, &registry);

    let obj = state.get_object(scholar).unwrap();
    assert!(obj.tapped, "the Brute's ability taps it, whichever face is up");
    assert!(!obj.is_transformed, "and does not transform it back (CR 701.27g)");
}

// -------------------------------------------------------------------------
// From the bug-audit files, re-filed by the rule each one exercises.
// -------------------------------------------------------------------------

/// Ruling: "If Civilized Scholar attacks, and later in the turn (but before the
/// beginning of your end step), it transforms, Homicidal Brute's last ability
/// won't trigger. This is because the creature attacked that turn, even if it
/// had its other face up at the time."
///
/// CR 712.15: transforming does not make a new object, so the attack follows the
/// permanent across the flip. Attacks are declared through the engine here
/// rather than by poking a marker, because the point of the test is that the
/// engine records the attack at all.
#[test]
fn an_attack_before_transforming_still_counts_for_the_back_face() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::DeclareAttackers, P0);
    state.active_player = P0;

    let scholar = named_permanent(&mut state, &registry, "Civilized Scholar", P0);
    state.get_object_mut(scholar).unwrap().summoning_sick = false;

    // It attacks with its front face up.
    mtg_engine::combat::declare_attackers(&mut state, &[(scholar, P1)], &[], &registry);
    assert!(state.attacked_this_turn(scholar),
        "declaring it as an attacker is what makes it have attacked");

    // Then transforms, later in the same turn.
    helpers::apply_transform(&mut state, scholar, &registry);
    assert_eq!(state.get_object(scholar).unwrap().name, "Homicidal Brute");
    assert!(state.attacked_this_turn(scholar),
        "CR 712.15: the flip does not make a new object, so the attack still counts");

    // End step: the Brute's ability does not trigger, so it stays flipped.
    state.step = Step::EndStep;
    let behavior = registry.get(state.get_object(scholar).unwrap().card_id).unwrap();
    behavior.on_end_step(&mut state, scholar, &[], &registry);
    assert!(state.get_object(scholar).unwrap().is_transformed,
        "it attacked this turn, so it does not transform back");
}

/// Civilized Scholar has exactly one ability: the activated draw-and-discard.
/// It used to declare an `Attacks` triggered ability on each face whose only
/// job was to record that it had attacked — and triggers go on the stack, so
/// attacking put a visible, respondable ability on the stack that the card does
/// not have. The attack is a fact the engine records now.
#[test]
fn civilized_scholar_attacking_puts_nothing_on_the_stack() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::DeclareAttackers, P0);
    state.active_player = P0;

    let scholar = named_permanent(&mut state, &registry, "Civilized Scholar", P0);
    state.get_object_mut(scholar).unwrap().summoning_sick = false;

    mtg_engine::combat::declare_attackers(&mut state, &[(scholar, P1)], &[], &registry);
    mtg_engine::triggers::collect_triggers(&mut state, &registry);

    assert!(state.stack.is_empty(),
        "Civilized Scholar has no attack trigger; nothing belongs on the stack");
    assert!(state.attacked_this_turn(scholar),
        "and the attack is recorded regardless");
}

/// A creature that leaves the battlefield and comes back is a new object
/// (CR 400.7) — it has not attacked, even in the same turn.
#[test]
fn returning_to_the_battlefield_clears_the_attack(){
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::DeclareAttackers, P0);
    state.active_player = P0;

    let scholar = named_permanent(&mut state, &registry, "Civilized Scholar", P0);
    state.get_object_mut(scholar).unwrap().summoning_sick = false;
    mtg_engine::combat::declare_attackers(&mut state, &[(scholar, P1)], &[], &registry);
    assert!(state.attacked_this_turn(scholar));

    state.move_object(scholar, Zone::Graveyard, &registry);
    state.move_object(scholar, Zone::Battlefield, &registry);
    assert!(!state.attacked_this_turn(scholar),
        "what came back has not attacked");
}

/// CR 603.4: "At the beginning of your end step, **if** this creature didn't
/// attack this turn, tap this creature, then transform it" is an intervening-if
/// clause. The condition is checked when the ability would trigger, not only
/// when it resolves — if it is false the ability never goes on the stack, so
/// the phantom entry and the priority window it opens must not exist.
///
/// `back_face_homicidal_brute_has_end_step_trigger` above covers the trigger
/// firing when the Brute did not attack. This is the other half.
#[test]
fn homicidal_brute_that_attacked_this_turn_puts_no_trigger_on_the_stack() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::EndStep, P0);
    state.active_player = P0;

    let brute = named_permanent(&mut state, &registry, "Civilized Scholar", P0);
    helpers::apply_transform(&mut state, brute, &registry);
    let turn = state.turn_number;
    state.get_object_mut(brute).unwrap().attacked_on_turn = Some(turn);

    state.events.push(GameEvent::StepStarted { step: Step::EndStep });
    mtg_engine::triggers::collect_triggers(&mut state, &registry);

    let end_step_triggers = state.stack.iter().filter(|e| matches!(e,
        StackEntry::Trigger(PendingTrigger { event: TriggerEvent::EndStep, .. })
    )).count();
    assert_eq!(end_step_triggers, 0,
        "it attacked this turn, so the intervening-if is false and the ability \
         never triggers (CR 603.4)");
}

/// Scryfall ruling (2011-09-22): "You can't activate a loyalty ability of
/// Garruk Relentless and later that turn after he transforms activate a
/// loyalty ability of Garruk, the Veil-Cursed."
///
/// CR 606.3 limits a *permanent* to one loyalty ability a turn, and CR 701.27c
/// says transforming does not make a new object — so the front face's
/// activation still counts against the back face. The two faces number their
/// abilities differently (0/1 and 10/11/12), so a per-index limit would let
/// both through; the engine tracks a per-permanent sentinel instead.
#[test]
fn garruk_cannot_activate_a_loyalty_ability_on_each_face_in_one_turn() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let garruk = named_permanent(&mut state, &reg, "Garruk Relentless", P0);
    set_loyalty(&mut state, garruk, 5);

    let loyalty_actions = |s: &mtg_engine::state::GameState| {
        mtg_engine::engine::legal_actions(s, &reg).actions.iter()
            .filter(|a| matches!(a, Action::ActivateLoyaltyAbility { object_id, .. } if *object_id == garruk))
            .count()
    };
    assert!(loyalty_actions(&state) > 0, "setup: the front face offers loyalty abilities");

    // Use the front face's "create a 2/2 Wolf" (index 1, no target).
    let state = mtg_engine::engine::submit_action(&state,
        &Action::ActivateLoyaltyAbility { object_id: garruk, ability_index: 1, targets: vec![] }, &reg);
    assert_eq!(loyalty_actions(&state), 0, "one loyalty ability per turn (CR 606.3)");

    // Now transform him. The activation must survive the flip.
    let mut state = state;
    helpers::apply_transform(&mut state, garruk, &reg);
    assert!(state.get_object(garruk).unwrap().is_transformed, "setup: transformed");

    assert_eq!(loyalty_actions(&state), 0,
        "the back face's abilities are numbered differently, but it is the same \
         permanent — it already used a loyalty ability this turn");
}

/// Every double-faced creature in the set, flipped, is its back face's printed
/// size (CR 712.6d).
///
/// Derived from the registry rather than a hand-written list, and read through
/// `effective_power`/`effective_toughness` rather than any card hook: nineteen
/// DFCs each carried a `dynamic_pt` that only restated their own
/// `back_face_data`, and every test that covered a flip asserted the *hook*,
/// so the two could have disagreed without anything noticing.
#[test]
fn every_transformed_dfc_is_its_back_faces_printed_size() {
    let reg = registry();
    let mut checked = 0;
    for name in reg.all_names() {
        let Some(card_id) = reg.get_id_by_name(name) else { continue };
        let Some(behavior) = reg.get(card_id) else { continue };
        let Some(back) = behavior.back_face_data() else { continue };
        let (Some(bp), Some(bt)) = (back.power, back.toughness) else { continue };
        let front = behavior.card_data();
        let (Some(fp), Some(ft)) = (front.power, front.toughness) else { continue };

        let mut state = game_at_step(Step::PrecombatMain, P0);
        let id = named_permanent(&mut state, &reg, name, P0);
        assert_eq!(
            (state.effective_power(id, &reg), state.effective_toughness(id, &reg)),
            (Some(fp), Some(ft)),
            "{name}: front face is printed {fp}/{ft}");

        mtg_engine::cards::helpers::apply_transform(&mut state, id, &reg);
        assert_eq!(
            (state.effective_power(id, &reg), state.effective_toughness(id, &reg)),
            (Some(bp), Some(bt)),
            "{name} transformed is {}, printed {bp}/{bt}", back.name);
        checked += 1;
    }
    assert!(checked >= 15,
        "only {checked} double-faced creatures checked — the sweep stopped covering the set");
}

/// A transformed Garruk is named Garruk, the Veil-Cursed, and his oracle text is
/// the back face's. `state.name_of` is the authoritative accessor — `obj.name`
/// is a display cache, per the doc comment on `name_of` itself — so a DFC that
/// does not declare its back face reports the front face's name and rules text
/// forever, whatever a hand-written `obj.name` says. That reaches the legend
/// rule (CR 704.5j) and anything matching on names.
#[test]
fn a_transformed_garruk_reports_his_back_face() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let garruk = named_permanent(&mut state, &reg, "Garruk Relentless", P0);
    assert_eq!(state.name_of(garruk, &reg), "Garruk Relentless");

    helpers::apply_transform(&mut state, garruk, &reg);

    assert_eq!(state.name_of(garruk, &reg), "Garruk, the Veil-Cursed",
        "the active face names him");
    let text = state.face_data(garruk, &reg).unwrap().oracle_text;
    assert!(text.contains("deathtouch"),
        "the active face carries the back face's rules text, got: {text}");
    assert!(!text.contains("two or fewer loyalty counters"),
        "and not the front face's, got: {text}");
}

/// CR 113.7a: "At the beginning of your end step, you lose 1 life" names
/// nothing about the Unholy Fiend, so killing it in response to its own trigger
/// does not save the life.
///
/// The handler used to require the source on the battlefield *and* still
/// transformed — and leaving the battlefield clears `is_transformed`, so a dead
/// Fiend failed both checks and the life loss silently vanished.
#[test]
fn unholy_fiends_life_loss_happens_even_if_it_dies_in_response() {
    let reg = registry();
    let mut state = game_at_step(Step::EndStep, P0);

    let youth = named_permanent(&mut state, &reg, "Cloistered Youth", P0);
    helpers::apply_transform(&mut state, youth, &reg);
    assert_eq!(state.name_of(youth, &reg), "Unholy Fiend");
    let before = state.get_player(P0).life;

    // The trigger goes on the stack...
    state.events.push(GameEvent::StepStarted { step: Step::EndStep });
    mtg_engine::triggers::collect_triggers(&mut state, &reg);
    assert!(!state.stack.is_empty(), "the end-step trigger is on the stack");

    // ...and the Fiend is killed in response.
    state.move_object(youth, Zone::Graveyard, &reg);

    mtg_engine::triggers::resolve_next_trigger(&mut state, &reg);

    assert_eq!(state.get_player(P0).life, before - 1,
        "the life is lost even though the source is gone");
}

/// "look at the top card of your library. You may reveal that card." — with an
/// empty library there is no card to look at and nothing to reveal, so there is
/// no choice to offer (CR 608.2: the ability does as much as it can, which here
/// is nothing). It used to prompt "reveal nothing from the top of your
/// library?", a decision with nothing behind it.
#[test]
fn delver_offers_no_reveal_when_the_library_is_empty() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);

    let delver = named_permanent(&mut state, &reg, "Delver of Secrets", P0);
    assert!(state.get_player(P0).library_order.is_empty(), "test precondition");

    let behavior = reg.get(state.get_object(delver).unwrap().card_id).unwrap();
    behavior.on_upkeep(&mut state, delver, &[], &reg);

    assert!(state.awaiting_action.is_none(),
        "no card to look at, so no reveal choice");
    assert!(!state.get_object(delver).unwrap().is_transformed);
}

// -------------------------------------------------------------------------
// A transform that cannot happen says so (issue #500)
// -------------------------------------------------------------------------
//
// `apply_transform` refuses a single-faced clone (CR 701.27d) and a permanent
// that has left the battlefield (CR 400.7), and it used to refuse them by
// returning before its log line. The trigger
// announced itself on the stack, took a full priority round, and resolved
// writing nothing — so "nothing happened" and "never resolved" read
// identically, on the one surface an LLM seat has.

fn refusal_lines(state: &GameState) -> Vec<String> {
    state.game_log.iter()
        .filter(|e| e.message.contains("does not transform"))
        .map(|e| e.message.clone())
        .collect()
}

/// CR 707.8a, and the arm that costs the player ten mana: a token copy of
/// Ludevic's Test Subject is a double-faced token, so the fifth activation
/// takes the counters and transforms it into Ludevic's Abomination. It used
/// to take the counters and refuse the transform on the pre-2021 rule that a
/// token copy has only the copied face (#1060).
#[test]
fn a_token_copy_of_a_double_faced_card_transforms() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let subject = named_permanent(&mut state, &reg, "Ludevic's Test Subject", P0);
    let token = state.create_token_copy(subject, P0, &reg);
    state.get_object_mut(token).unwrap().summoning_sick = false;

    for _ in 0..5 {
        activate_via_hooks(&mut state, &reg, token, 0, &[]);
        mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);
    }

    assert!(state.get_object(token).unwrap().is_transformed,
        "a token copy of a double-faced card is a double-faced token (CR 707.8a)");
    assert_eq!(state.name_of(token, &reg), "Ludevic's Abomination");
    assert_eq!(counters_of(&state, token, CounterType::Hatchling), 0,
        "the counters came off");
    assert!(refusal_lines(&state).is_empty(), "nothing refused: {:?}", refusal_lines(&state));
    assert_eq!(state.get_object(subject).unwrap().is_transformed, false,
        "and the real card, never activated, is untouched");
}

/// CR 701.27d: an Evil Twin entering as a copy of a werewolf shows the
/// werewolf's face, but the card under it has one face, so it cannot
/// transform. Indistinguishable from the real card on every surface, which
/// is the reason the line matters.
#[test]
fn a_single_faced_clone_says_why_its_transform_did_not_happen() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let waif = named_permanent(&mut state, &reg, "Reckless Waif", P0);
    let twin = enters_as_copy_of(&mut state, &reg, "Evil Twin", P0, Some(waif));

    let result = helpers::apply_transform(&mut state, twin, &reg);

    assert_eq!(result, helpers::TransformResult::SingleFaced);
    assert!(!state.get_object(twin).unwrap().is_transformed);
    let refusals = refusal_lines(&state);
    assert_eq!(refusals.len(), 1, "{refusals:?}");
    assert!(refusals[0].contains("only one face") && refusals[0].contains("CR 701.27d"),
        "{refusals:?}");
}

/// A transformed token copy has its back face's characteristics and none of
/// its front's (CR 707.8a: each face is the copiable values of the same face
/// of what it copied). The token used to store the front face's types and
/// colors as if granted, and every accessor unions those in, so a flipped
/// copy of Villagers of Estwald stayed a Human — Moonmist then flipped it
/// straight back (#1060's propagation review).
#[test]
fn a_transformed_token_copy_has_only_its_back_faces_types() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let villagers = named_permanent(&mut state, &reg, "Villagers of Estwald", P0);
    let token = state.create_token_copy(villagers, P0, &reg);
    assert!(state.has_subtype(token, "Human", &reg), "the front face is a Human Werewolf");

    assert!(helpers::apply_transform(&mut state, token, &reg).transformed());
    let back = state.face_data(token, &reg).expect("the token reads its card's face");
    assert_eq!(back.name, "Howlpack of Estwald");
    let mut subs = state.subtypes_of(token, &reg);
    subs.sort();
    let mut printed = back.subtypes.clone();
    printed.sort();
    assert_eq!(subs, printed, "the back face's subtypes, and no Human");
    assert!(!state.has_subtype(token, "Human", &reg));
    assert_eq!(state.card_types_of(token, &reg), back.card_types);

    // A grant still lands in the token's own vectors, beside the face's
    // types, and the invariant checker reads both (Olivia Voldaren's
    // "Vampire", which writes the subtype on the object).
    state.get_object_mut(token).unwrap().subtypes.push("Vampire".into());
    assert!(state.has_subtype(token, "Vampire", &reg));
    let v: Vec<String> = mtg_engine::invariants::check_core(&state, &reg).into_iter()
        .filter(|m| m.contains("Howlpack of Estwald")).collect();
    assert!(v.is_empty(), "a granted subtype on a token copy is no violation: {v:?}");

    // So Moonmist ("transform all Humans") leaves the flipped token alone.
    let moonmist = named_card_in_graveyard(&mut state, &reg, "Moonmist", P0);
    let card = state.get_object(moonmist).unwrap().card_id;
    reg.get(card).unwrap().on_resolve(&mut state, moonmist, &[], &reg);
    assert!(state.get_object(token).unwrap().is_transformed,
        "a Werewolf is no Human for Moonmist to transform");
}

/// CR 707.8a covers a token copy of a *double-faced* permanent. A token copy
/// of an Evil Twin wearing a werewolf's face copies the Twin, whose card has
/// one face, so it is no double-faced token and refuses as the Twin does
/// (CR 701.27d). The token half of #1060 must not reach past that.
#[test]
fn a_token_copy_of_a_single_faced_clone_does_not_transform() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let waif = named_permanent(&mut state, &reg, "Reckless Waif", P0);
    let twin = enters_as_copy_of(&mut state, &reg, "Evil Twin", P0, Some(waif));
    let token = state.create_token_copy(twin, P0, &reg);
    assert_eq!(state.name_of(token, &reg), "Reckless Waif", "test setup");

    let result = helpers::apply_transform(&mut state, token, &reg);

    assert_eq!(result, helpers::TransformResult::SingleFaced);
    assert!(!state.get_object(token).unwrap().is_transformed);
}

/// CR 400.7: the ability still resolves when its source has gone (CR
/// 113.7a), and there is nothing to transform. That is an outcome too, and
/// the one most easily mistaken for a trigger that never resolved.
#[test]
fn a_transform_with_nothing_left_to_transform_says_so() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let waif = named_permanent(&mut state, &reg, "Reckless Waif", P0);
    state.move_object(waif, Zone::Graveyard, &reg);

    let result = helpers::apply_transform(&mut state, waif, &reg);

    assert_eq!(result, helpers::TransformResult::NotAPermanent);
    let refusals = refusal_lines(&state);
    assert_eq!(refusals.len(), 1, "{refusals:?}");
    assert!(refusals[0].contains("no longer on the battlefield"), "{refusals:?}");
}

/// CR 603.4: the werewolf's intervening "if" is checked again on
/// resolution, and a false answer removes the ability from the stack doing
/// nothing. The fourth silent ending, and the one a player watching the
/// stack is most likely to be surprised by.
#[test]
fn a_werewolf_whose_condition_lapsed_says_so_on_resolution() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    let waif = named_permanent(&mut state, &reg, "Reckless Waif", P0);
    let card_id = state.get_object(waif).unwrap().card_id;
    let behavior = reg.get(card_id).expect("Reckless Waif is registered");
    // A spell was cast last turn, so "no spells were cast last turn" is
    // false by the time the trigger resolves.
    state.num_spells_cast_last_turn.insert(P0, 1);

    helpers::werewolf_on_upkeep(behavior, &mut state, waif, &reg);

    assert!(!state.get_object(waif).unwrap().is_transformed);
    let refusals = refusal_lines(&state);
    assert_eq!(refusals.len(), 1, "{refusals:?}");
    assert!(refusals[0].contains("CR 603.4"), "{refusals:?}");
}

/// The one card that asks many permanents keeps its own accounting: "transform
/// all Humans" sweeps up every single-faced Human on the battlefield, and a
/// refusal line for each would bury the line that says what the spell did.
#[test]
fn moonmist_does_not_write_a_refusal_for_every_human() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    named_permanent(&mut state, &reg, "Avacyn's Pilgrim", P0);
    named_permanent(&mut state, &reg, "Doomed Traveler", P1);
    let waif = named_permanent(&mut state, &reg, "Reckless Waif", P0);

    let moonmist = castable_spell(&mut state, &reg, "Moonmist", P0);
    let state = cast_and_resolve(&state, &reg, moonmist, vec![]);

    assert!(refusal_lines(&state).is_empty(),
        "the single-faced Humans are asked and refused in silence: {:?}",
        refusal_lines(&state));
    assert!(state.get_object(waif).unwrap().is_transformed,
        "test precondition: the werewolf is a Human that really does flip");
    assert!(state.game_log.iter().any(|e| e.message.contains("Moonmist transformed 1 Human")),
        "the spell's own line is the account: {:?}",
        state.game_log.iter().map(|e| e.message.clone()).collect::<Vec<_>>());
}

/// #785: a view carries both faces of every double-faced card the seat can
/// see — the page's inspector had only the face up, so it could not say
/// what a Delver transforms into or what an Insectile Aberration was — and
/// nothing of a double-faced card in the other player's hand.
#[test]
fn a_view_carries_both_faces_of_the_double_faced_cards_it_shows() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let delver = named_permanent(&mut state, &reg, "Delver of Secrets", P0);
    let hidden = spell_in_hand(&mut state, &reg, "Civilized Scholar", P1);

    let view = mtg_engine::view::GameView::for_player(&state, P0, &reg);
    let faces = view.double_faces.get(&state.get_object(delver).unwrap().card_id)
        .expect("the Delver on the battlefield has both faces in the view");
    assert_eq!(faces[0].name, "Delver of Secrets");
    assert_eq!(faces[1].name, "Insectile Aberration");
    assert!(faces[1].oracle_text.contains("Flying") || faces[1].oracle_text.contains("flying"),
        "the back's text: {:?}", faces[1].oracle_text);
    assert!(!view.double_faces.contains_key(&state.get_object(hidden).unwrap().card_id),
        "a double-faced card in the opponent's hand is not described");

    // From the other seat the Scholar is in hand and the Delver in view.
    let theirs = mtg_engine::view::GameView::for_player(&state, P1, &reg);
    assert!(theirs.double_faces.contains_key(&state.get_object(hidden).unwrap().card_id));
}

/// #785's review: a double-faced spell on the stack is public and the page
/// inspects it; its faces are in the view even with no other copy in view.
#[test]
fn a_double_faced_spell_on_the_stack_has_both_faces_in_the_view() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P1);
    let delver = spell_in_hand(&mut state, &reg, "Delver of Secrets", P1);
    state.get_player_mut(P1).mana_pool.add(ManaType::Blue, 1);
    let state = cast_onto_stack(&state, &reg, delver, vec![]);
    let card_id = state.get_object(delver).unwrap().card_id;
    assert!(state.stack.iter().any(|e| matches!(e, StackEntry::Spell { .. })), "the Delver is on the stack");

    let view = mtg_engine::view::GameView::for_player(&state, P0, &reg);
    let faces = view.double_faces.get(&card_id).expect("the spell's faces are in the opponent's view");
    assert_eq!(faces[1].name, "Insectile Aberration");
}

/// #980, CR 113.7a: an ability on the stack is named after the object that
/// activated it. Garruk, the Veil-Cursed paying his -1 from 1 loyalty dies
/// to CR 704.5i with the ability still on the stack, and the card in the
/// graveyard shows its front face (CR 712.6a). The ability was then called
/// "Garruk Relentless ability" on the stack, in the RESPOND TO heading, in
/// its search prompt and in the log: a card that has no -1.
#[test]
fn garruks_ability_keeps_the_veil_cursed_name_after_his_cost_kills_him() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let garruk = named_permanent(&mut state, &reg, "Garruk Relentless", P0);
    set_loyalty(&mut state, garruk, 1);
    helpers::apply_transform(&mut state, garruk, &reg);
    let wolf = ready_creature(&mut state, P0, 2, 2);
    state.get_object_mut(wolf).unwrap().card_types = vec![CardType::Creature];
    stock_library_with(&mut state, &reg, P0, "Festerhide Boar", 2);

    let legal = engine::legal_actions(&state, &reg);
    let minus_one = legal.actions.iter()
        .find(|a| matches!(a, Action::ActivateLoyaltyAbility { object_id, ability_index: 11, .. } if *object_id == garruk))
        .expect("the -1 is offered at 1 loyalty");
    let mut state = engine::submit_action(&state, minus_one, &reg);
    check_state_based_actions(&mut state, &reg);
    assert_eq!(state.get_object(garruk).unwrap().zone, Zone::Graveyard, "his cost killed him");
    assert!(matches!(state.stack.last(), Some(StackEntry::Ability { .. })), "the ability is still on the stack");

    let view = mtg_engine::view::GameView::for_player(&state, P1, &reg);
    let top = &view.stack[0].name;
    assert_eq!(top, "Garruk, the Veil-Cursed ability", "the stack pane");
    let respond = engine::legal_actions(&state, &reg).context.unwrap_or_default();
    assert!(respond.contains("Garruk, the Veil-Cursed (#"), "the RESPOND TO heading: {respond}");

    mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);
    let log: Vec<&str> = state.game_log.iter().map(|e| e.message.as_str()).collect();
    assert!(log.contains(&"Garruk, the Veil-Cursed ability resolved"), "the log: {log:?}");
    assert!(!log.iter().any(|l| l.contains("Garruk Relentless ability")), "{log:?}");
    // Whatever it asks while it resolves is headed by the same name.
    assert!(state.awaiting_action.is_some(), "the search asks which creature card");
    let ask = engine::legal_actions(&state, &reg).context.unwrap_or_default();
    assert!(ask.contains("Garruk, the Veil-Cursed (#"), "the prompt: {ask}");
    // Only the ability's own source takes its stack name: any other object
    // named while it resolves is itself, not "Garruk, the Veil-Cursed (#n)".
    assert_eq!(state.resolving_source_name(wolf), state.obj_name(wolf));
}

/// #980, the same search with nothing to find: its log line names the
/// ability's source as it went on the stack, not the card he became.
#[test]
fn garruks_empty_search_keeps_the_veil_cursed_name_after_his_cost_kills_him() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let garruk = named_permanent(&mut state, &reg, "Garruk Relentless", P0);
    set_loyalty(&mut state, garruk, 1);
    helpers::apply_transform(&mut state, garruk, &reg);
    let wolf = ready_creature(&mut state, P0, 2, 2);
    state.get_object_mut(wolf).unwrap().card_types = vec![CardType::Creature];
    stock_library_with(&mut state, &reg, P0, "Forest", 2);

    let legal = engine::legal_actions(&state, &reg);
    let minus_one = legal.actions.iter()
        .find(|a| matches!(a, Action::ActivateLoyaltyAbility { object_id, ability_index: 11, .. } if *object_id == garruk))
        .expect("the -1 is offered at 1 loyalty");
    let mut state = engine::submit_action(&state, minus_one, &reg);
    check_state_based_actions(&mut state, &reg);
    mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);
    let log: Vec<&str> = state.game_log.iter().map(|e| e.message.as_str()).collect();
    assert!(log.iter().any(|l| l.starts_with("Garruk, the Veil-Cursed (#") && l.contains("no matching card")),
        "{log:?}");
    assert!(!log.iter().any(|l| l.starts_with("Garruk Relentless") && l.contains("no matching")), "{log:?}");
}
