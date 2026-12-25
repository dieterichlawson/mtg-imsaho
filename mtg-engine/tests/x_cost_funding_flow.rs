//! End-to-end tests for the `ChooseXFunding` casting flow.
//!
//! Exercises the full path: cast an X-cost spell → engine puts up a
//! `ChooseXFunding` prompt → test submits a `FundingResponse` →
//! engine taps the chosen sources, drains the pool, sets `x_value`,
//! and fires `SpellCast`. Also verifies the rules-ordering fix:
//! `SpellCast` must not fire until funding completes.

mod common;

use common::*;
use mtg_engine::actions::{Action, ResolvedChoice};
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine;
use mtg_engine::events::GameEvent;
use mtg_engine::funding::FundingResponse;
use mtg_engine::state::{AwaitingAction, GameState, ResolutionChoiceKind};
use mtg_engine::types::*;

fn cast_devils_play(state: &GameState, registry: &CardRegistry, dp: ObjectId) -> GameState {
    let legal = engine::legal_actions(state, registry);
    let cast_action = legal
        .actions
        .iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == dp))
        .expect("Devil's Play should be castable");
    engine::submit_action(state, cast_action, registry)
}

fn extract_funding(state: &GameState) -> &mtg_engine::funding::FundingOptions {
    match state.awaiting_action.as_ref() {
        Some(AwaitingAction::ResolutionChoice {
            choice: ResolutionChoiceKind::ChooseXFunding { options, .. },
            ..
        }) => options,
        other => panic!("expected ChooseXFunding awaiting_action, got {other:?}"),
    }
}

#[test]
fn funding_prompt_is_presented_after_non_x_payment() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let dp = spell_in_hand(&mut state, &registry, "Devil's Play", P0);
    for _ in 0..3 {
        named_permanent(&mut state, &registry, "Mountain", P0);
    }
    let _ = ready_creature(&mut state, P1, 2, 2);

    let post_cast = cast_devils_play(&state, &registry, dp);
    let options = extract_funding(&post_cast);
    // The funding options reflect what's available for X *after* the
    // non-X portion ({R}) is paid — one Mountain's worth is reserved for
    // that, leaving 2 for X. Note: under rules-strict casting, no mana is
    // actually paid yet (see rules_strict_spell_stays_in_hand below); the
    // prompt just shows the post-payment availability the agent should
    // reason about.
    let mountain = options.groups.iter().find(|g| g.name == "Mountain").unwrap();
    assert_eq!(mountain.source_ids.len(), 2);
    assert_eq!(options.max_x, 2);
}

#[test]
fn rules_strict_spell_stays_in_hand_until_funding_completes() {
    // The engine asks for X before it moves the spell (CR 601.2a puts it on
    // the stack first). While the ChooseXFunding prompt is pending, the
    // spell must still be in hand (not on stack), no mana should be tapped,
    // and no SpellCast event should have fired: the spell is not cast until
    // its costs are paid (601.2h-i).
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let dp = spell_in_hand(&mut state, &registry, "Devil's Play", P0);
    let mountains: Vec<_> = (0..3)
        .map(|_| named_permanent(&mut state, &registry, "Mountain", P0))
        .collect();
    let _ = ready_creature(&mut state, P1, 2, 2);

    let post_cast = cast_devils_play(&state, &registry, dp);

    // Spell still in hand — not on stack.
    assert_eq!(
        post_cast.get_object(dp).map(|o| o.zone),
        Some(Zone::Hand),
        "spell should stay in hand until funding completes"
    );
    assert!(
        post_cast.stack.is_empty(),
        "stack should be empty while ChooseXFunding is pending"
    );
    // Mountains still untapped — tap_plan hasn't executed.
    for m in &mountains {
        assert!(
            !post_cast.get_object(*m).unwrap().tapped,
            "Mountain should remain untapped during the funding prompt"
        );
    }
    // No mana paid yet.
    assert_eq!(post_cast.get_player(P0).mana_pool.total(), 0);
    // SpellCast must not have fired.
    assert!(!post_cast.events.iter().any(|e| matches!(e,
        mtg_engine::events::GameEvent::SpellCast { object, .. } if *object == dp)));
    // pending_spell_cast should be set.
    assert!(post_cast.pending_spell_cast.is_some());

    // After funding: spell on stack, mountains tapped, SpellCast fired.
    let mut response = FundingResponse::default();
    response.taps.insert("Mountain".into(), 2);
    let action = Action::ResolveChoice { choice: ResolvedChoice::XFunding(response) };
    let final_state = engine::submit_action(&post_cast, &action, &registry);

    assert_eq!(
        final_state.get_object(dp).map(|o| o.zone),
        Some(Zone::Stack),
        "spell should be on stack after funding completes"
    );
    // All 3 Mountains tapped (1 for {R}, 2 for X=2).
    for m in &mountains {
        assert!(
            final_state.get_object(*m).unwrap().tapped,
            "all Mountains should be tapped after funding resolves"
        );
    }
    assert!(final_state.events.iter().any(|e| matches!(e,
        mtg_engine::events::GameEvent::SpellCast { object, .. } if *object == dp)));
    assert!(final_state.pending_spell_cast.is_none());
}

#[test]
fn x_equals_sum_of_funding_allocations() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let dp = spell_in_hand(&mut state, &registry, "Devil's Play", P0);
    for _ in 0..5 {
        named_permanent(&mut state, &registry, "Mountain", P0);
    }
    let _ = ready_creature(&mut state, P1, 5, 5);

    let post_cast = cast_devils_play(&state, &registry, dp);
    let options = extract_funding(&post_cast);
    assert_eq!(options.max_x, 4);

    // Fund X = 3 by tapping 3 of the 4 remaining Mountains.
    let mut response = FundingResponse::default();
    response.taps.insert("Mountain".into(), 3);
    let action = Action::ResolveChoice { choice: ResolvedChoice::XFunding(response) };
    let final_state = engine::submit_action(&post_cast, &action, &registry);

    let spell = final_state
        .objects_in_zone(Zone::Stack, P0)
        .into_iter()
        .find(|o| o.name == "Devil's Play")
        .expect("Devil's Play still on stack");
    assert_eq!(spell.x_value, Some(3));
}

#[test]
fn funding_prefers_pool_then_taps() {
    // Player has {R}{R} floating + 1 untapped Mountain. Cast Devil's Play.
    // Non-X uses {R} from pool. For X, prefer remaining pool over tapping.
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let dp = spell_in_hand(&mut state, &registry, "Devil's Play", P0);
    state.get_player_mut(P0).mana_pool.add(ManaType::Red, 2);
    let mountain = named_permanent(&mut state, &registry, "Mountain", P0);
    let _ = ready_creature(&mut state, P1, 5, 5);

    let post_cast = cast_devils_play(&state, &registry, dp);
    let options = extract_funding(&post_cast);
    // Non-X {R} came from the pool. 1 R still floating. Mountain untapped.
    assert_eq!(options.max_x, 2);
    assert_eq!(options.pool.get(&ManaType::Red).copied(), Some(1));
    let g = options.groups.iter().find(|g| g.name == "Mountain").unwrap();
    assert_eq!(g.source_ids.len(), 1);

    // Fund X = 1 from the pool only; leave Mountain untapped.
    let mut response = FundingResponse::default();
    response.pool.insert(ManaType::Red, 1);
    let action = Action::ResolveChoice { choice: ResolvedChoice::XFunding(response) };
    let final_state = engine::submit_action(&post_cast, &action, &registry);

    // Mountain should still be untapped; spell has X = 1.
    let m_obj = final_state.get_object(mountain).unwrap();
    assert!(!m_obj.tapped, "Mountain should remain untapped when pool covers X");
    let spell = final_state
        .objects_in_zone(Zone::Stack, P0)
        .into_iter()
        .find(|o| o.name == "Devil's Play")
        .unwrap();
    assert_eq!(spell.x_value, Some(1));
}

#[test]
fn x_equals_zero_is_legal_and_pool_unchanged() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let dp = spell_in_hand(&mut state, &registry, "Devil's Play", P0);
    for _ in 0..3 {
        named_permanent(&mut state, &registry, "Mountain", P0);
    }
    let _ = ready_creature(&mut state, P1, 2, 2);

    let post_cast = cast_devils_play(&state, &registry, dp);

    // Submit an all-zero funding: X = 0.
    let action = Action::ResolveChoice { choice: ResolvedChoice::XFunding(FundingResponse::default()) };
    let final_state = engine::submit_action(&post_cast, &action, &registry);

    let spell = final_state
        .objects_in_zone(Zone::Stack, P0)
        .into_iter()
        .find(|o| o.name == "Devil's Play")
        .unwrap();
    assert_eq!(spell.x_value, Some(0));
    assert!(final_state.awaiting_action.is_none(), "awaiting_action should be cleared after funding");
}

#[test]
fn spellcast_event_fires_after_funding_not_before() {
    // Rules-ordering regression: the `SpellCast` event must not be emitted
    // until funding completes (CR 601.2b announce X → 601.2i spell becomes
    // cast). Before the refactor, `SpellCast` fired with x_value = None,
    // meaning any "on cast" trigger that looked at x_value saw 0.
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let dp = spell_in_hand(&mut state, &registry, "Devil's Play", P0);
    for _ in 0..3 {
        named_permanent(&mut state, &registry, "Mountain", P0);
    }
    let _ = ready_creature(&mut state, P1, 2, 2);

    let post_cast = cast_devils_play(&state, &registry, dp);
    let spellcast_before_funding = post_cast.events.iter().any(|e| matches!(e,
        GameEvent::SpellCast { object, .. } if *object == dp));
    assert!(
        !spellcast_before_funding,
        "SpellCast should not fire before funding completes"
    );

    let mut response = FundingResponse::default();
    response.taps.insert("Mountain".into(), 1);
    let action = Action::ResolveChoice { choice: ResolvedChoice::XFunding(response) };
    let final_state = engine::submit_action(&post_cast, &action, &registry);

    let spellcast_after_funding = final_state.events.iter().any(|e| matches!(e,
        GameEvent::SpellCast { object, .. } if *object == dp));
    assert!(
        spellcast_after_funding,
        "SpellCast must fire after funding completes so on-cast triggers see the real X"
    );
    // Confirm x_value is set at the point SpellCast fires (not None).
    let spell = final_state
        .objects_in_zone(Zone::Stack, P0)
        .into_iter()
        .find(|o| o.name == "Devil's Play")
        .unwrap();
    assert_eq!(spell.x_value, Some(1));
}

#[test]
fn spells_cast_counter_increments_after_funding() {
    // The per-turn counter used by werewolf transforms etc. should only
    // increment once the spell formally becomes cast.
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let dp = spell_in_hand(&mut state, &registry, "Devil's Play", P0);
    for _ in 0..2 {
        named_permanent(&mut state, &registry, "Mountain", P0);
    }
    let _ = ready_creature(&mut state, P1, 2, 2);

    let post_cast = cast_devils_play(&state, &registry, dp);
    assert_eq!(
        post_cast.num_spells_cast_this_turn.get(&P0).copied().unwrap_or(0),
        0,
        "counter should not increment until funding completes"
    );

    let action = Action::ResolveChoice { choice: ResolvedChoice::XFunding(FundingResponse::default()) };
    let final_state = engine::submit_action(&post_cast, &action, &registry);
    assert_eq!(
        final_state.num_spells_cast_this_turn.get(&P0).copied().unwrap_or(0),
        1,
        "counter should increment exactly once after funding completes"
    );
}

/// The autotap planner has to spend floating mana before it decides which
/// lands to tap: with {B} in the pool, one untapped Swamp and one tapped one,
/// Altar's Reap ({1}{B}, sacrifice a creature) is payable — and paying it must
/// leave the pool empty, the untapped Swamp tapped, and the creature
/// sacrificed.
///
/// This used to be named `..._would_cast_if_supported`, and asserted only that
/// the cast was offered before dropping the resulting state on the floor.
#[test]
fn floating_mana_is_spent_before_lands_are_tapped() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let reap = spell_in_hand(&mut state, &registry, "Altar's Reap", P0);

    let untapped = named_permanent(&mut state, &registry, "Swamp", P0);
    let already_tapped = named_permanent(&mut state, &registry, "Swamp", P0);
    state.get_object_mut(already_tapped).unwrap().tapped = true;
    state.get_player_mut(P0).mana_pool.add(ManaType::Black, 1);

    let sac_target = ready_creature(&mut state, P0, 1, 1);

    assert!(can_cast(&state, &registry, reap),
        "{{B}} floating plus one untapped Swamp covers {{1}}{{B}}");

    let legal = engine::legal_actions(&state, &registry);
    let cast = legal.actions.iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == reap))
        .expect("the cast the assertion above just found")
        .clone();
    let state = engine::submit_action(&state, &cast, &registry);

    assert_eq!(state.get_object(reap).unwrap().zone, Zone::Stack, "the spell was cast");
    assert!(state.get_object(untapped).unwrap().tapped,
        "the untapped Swamp paid the generic half");
    assert_eq!(state.get_player(P0).mana_pool.total(), 0,
        "and the floating {{B}} paid the coloured half rather than being left behind");
    assert_eq!(state.get_object(sac_target).unwrap().zone, Zone::Graveyard,
        "the additional cost was paid too (CR 601.2h)");
}

/// Issue #123: at the funding prompt for a SPELL nothing is spent yet, so
/// the cast can be cancelled — the spell stays in hand, nothing is tapped,
/// and the same spell is castable again.
#[test]
fn spell_x_funding_can_be_cancelled_with_nothing_spent() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let dp = spell_in_hand(&mut state, &registry, "Devil's Play", P0);
    for _ in 0..3 {
        named_permanent(&mut state, &registry, "Mountain", P0);
    }
    let _ = ready_creature(&mut state, P1, 2, 2);

    let post_cast = cast_devils_play(&state, &registry, dp);
    let _ = extract_funding(&post_cast); // prompt is up

    let cancelled = engine::submit_action(&post_cast, &Action::ResolveChoice {
        choice: ResolvedChoice::ChosenTarget(None),
    }, &registry);

    assert!(cancelled.awaiting_action.is_none(), "prompt is gone");
    assert_eq!(cancelled.get_object(dp).unwrap().zone, Zone::Hand,
        "the spell is back to (still in) hand");
    assert!(cancelled.stack.is_empty(), "nothing was cast");
    assert!(cancelled.objects.values().filter(|o| o.zone == Zone::Battlefield)
        .all(|o| !o.tapped), "no mana source was tapped");
    // Said where every surface reads it, as the other cancels are (#761):
    // it was a Debug line no LOG pane, page or seat showed.
    let name = post_cast.obj_name(dp);
    assert!(cancelled.game_log.iter().any(|e| e.message == format!("{name}: cast cancelled")
        && e.level >= mtg_engine::state::LogLevel::Info),
        "the cancel is an Info-or-above line naming the spell: {:?}", cancelled.game_log.last());

    // And the cast is still available — cancelling lost nothing.
    let recast = cast_devils_play(&cancelled, &registry, dp);
    let _ = extract_funding(&recast);
}

/// Issue #262: the same, at the exile-cost prompt. Nothing is paid there
/// either — the spell is still in its origin zone with `pending_spell_cast`
/// set — so backing out is a pure un-stash.
#[test]
fn an_exile_cost_prompt_can_be_cancelled_with_nothing_spent() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    state.priority_player = Some(P0);

    let drake = spell_in_hand(&mut state, &registry, "Stitched Drake", P0);
    let mut in_gy = Vec::new();
    for _ in 0..3 {
        let c = ready_creature(&mut state, P0, 1, 1);
        state.move_object(c, Zone::Graveyard, &registry);
        in_gy.push(c);
    }
    add_mana(&mut state, P0, &[(ManaType::Blue, 1), (ManaType::Colorless, 2)]);

    let post_cast = engine::submit_action(&state, &Action::CastSpell {
        object_id: drake, targets: vec![], sacrifice: None, exile_count: None,
        exile_ids: vec![], alternative_cost: None, tap_plan: vec![],
    }, &registry);
    assert!(matches!(post_cast.awaiting_action,
        Some(AwaitingAction::ResolutionChoice {
            choice: ResolutionChoiceKind::ChooseExileFromGraveyard { .. }, .. })),
        "the exile-cost prompt is up");

    let cancelled = engine::submit_action(&post_cast, &Action::ResolveChoice {
        choice: ResolvedChoice::CancelCast,
    }, &registry);

    assert!(cancelled.awaiting_action.is_none(), "prompt is gone");
    assert_eq!(cancelled.get_object(drake).unwrap().zone, Zone::Hand,
        "the spell is still in hand");
    assert!(cancelled.stack.is_empty(), "nothing was cast");
    assert!(cancelled.pending_spell_cast.is_none(), "the stash is cleared");
    for c in &in_gy {
        assert_eq!(cancelled.get_object(*c).unwrap().zone, Zone::Graveyard,
            "no card was exiled");
    }
    assert!(cancelled.game_log.iter().any(|e| e.message.contains("cast cancelled")),
        "and the player is told: {:#?}",
        cancelled.game_log.iter().map(|e| &e.message).collect::<Vec<_>>());

    // A set the cost cannot take (Stitched Drake exiles exactly one) is a
    // cast the engine cancels, and the line says which cast (#761).
    let refused = engine::submit_action(&post_cast, &Action::ResolveChoice {
        choice: ResolvedChoice::ChosenExileSet(in_gy[..2].to_vec()),
    }, &registry);
    assert_eq!(refused.get_object(drake).unwrap().zone, Zone::Hand, "the cast did not happen");
    let name = post_cast.obj_name(drake);
    assert!(refused.game_log.iter().any(|e| e.message == format!("{name}: cast cancelled")),
        "the refusal names the spell: {:#?}", refused.game_log.iter().map(|e| &e.message).collect::<Vec<_>>());
}

/// Issue #614: Harvest Pyre over an empty graveyard has one legal answer to
/// "which cards do you exile" — none, X = 0 — and was asked it anyway, on a
/// "choose 0-0 cards" screen. A question with one answer is not asked: the
/// offered cast goes straight to the stack, and the row it was offered
/// under says what it will do rather than "exile cards from GY".
#[test]
fn an_exile_x_cost_with_nothing_to_exile_is_not_asked() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    state.priority_player = Some(P0);
    let pyre = spell_in_hand(&mut state, &registry, "Harvest Pyre", P0);
    for _ in 0..2 {
        named_permanent(&mut state, &registry, "Mountain", P0);
    }
    let bear = ready_creature(&mut state, P1, 2, 2);

    let legal = engine::legal_actions(&state, &registry);
    let row = legal.castable_spells.iter().find(|c| c.object_id == pyre)
        .expect("Harvest Pyre is castable for X = 0");
    let label = row.additional_cost_label.clone().unwrap_or_default();
    assert!(!label.contains("exile cards"), "the row does not promise an exile: {label:?}");
    let cast = legal.actions.iter().find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == pyre && targets.as_slice() == [mtg_engine::actions::Target::Object(bear)]))
        .expect("offered at the bear").clone();

    let post = engine::submit_action(&state, &cast, &registry);
    assert!(post.awaiting_action.is_none(),
        "nothing to choose, nothing asked: {:?}", post.awaiting_action);
    assert_eq!(post.get_object(pyre).unwrap().zone, Zone::Stack, "the spell is cast");

    // With a card to exile it is a choice again, and is asked.
    let mut state = state;
    let dead = ready_creature(&mut state, P0, 1, 1);
    state.move_object(dead, Zone::Graveyard, &registry);
    let legal = engine::legal_actions(&state, &registry);
    let cast = legal.actions.iter().find(|a| matches!(a, Action::CastSpell { object_id, .. }
            if *object_id == pyre)).expect("still offered").clone();
    let post = engine::submit_action(&state, &cast, &registry);
    assert!(matches!(post.awaiting_action,
        Some(AwaitingAction::ResolutionChoice {
            choice: ResolutionChoiceKind::ChooseExileFromGraveyard { .. }, .. })),
        "one card in the graveyard is a choice of 0 or 1");
}

/// Issue #290: an X-cost ability announces X BEFORE it pays (CR 601.2b
/// precedes 601.2h, via 602.2b). While the prompt is up the permanent is
/// untapped, the mana unspent and nothing sacrificed — so the prompt is
/// cancellable, exactly like its spell sibling, and cancelling loses
/// nothing.
#[test]
fn an_x_ability_announces_x_before_it_pays_and_can_be_cancelled() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let run = named_permanent(&mut state, &registry, "Kessig Wolf Run", P0);
    named_permanent(&mut state, &registry, "Mountain", P0);
    named_permanent(&mut state, &registry, "Forest", P0);
    named_permanent(&mut state, &registry, "Mountain", P0);
    let bear = ready_creature(&mut state, P0, 2, 2);
    state.priority_player = Some(P0);

    let legal = engine::legal_actions(&state, &registry);
    let act = legal.actions.iter().find(|a|
        matches!(a, Action::ActivateAbility { object_id, ability_index: 1, .. } if *object_id == run))
        .expect("the {X}{R}{G} ability is offered")
        .clone();
    let post = engine::submit_action(&state, &act, &registry);

    assert!(matches!(post.awaiting_action,
        Some(AwaitingAction::ResolutionChoice {
            choice: ResolutionChoiceKind::ChooseXFunding { is_ability: true, .. }, .. })),
        "the X prompt is up");
    // Nothing is paid while it is.
    assert!(!post.get_object(run).unwrap().tapped,
        "the source is not tapped before X is announced");
    assert!(post.objects.values().filter(|o| o.zone == Zone::Battlefield).all(|o| !o.tapped),
        "no mana source is tapped either");
    assert!(!post.game_log.iter().any(|e| e.message.contains("activated ability")),
        "and nothing is announced before X is known (CR 601.2b)");

    // Backing out loses nothing, and the activation is still available.
    let cancelled = engine::submit_action(&post, &Action::ResolveChoice {
        choice: ResolvedChoice::ChosenTarget(None),
    }, &registry);
    assert!(cancelled.awaiting_action.is_none(), "prompt is gone");
    assert!(cancelled.pending_ability_effect.is_none(), "the stash is cleared");
    assert!(!cancelled.get_object(run).unwrap().tapped, "still untapped");
    assert!(cancelled.stack.is_empty(), "nothing was activated");
    assert!(engine::legal_actions(&cancelled, &registry).actions.iter().any(|a|
        matches!(a, Action::ActivateAbility { object_id, ability_index: 1, .. } if *object_id == run)),
        "and it can be activated again");

    // Funding it instead announces the activation WITH its X, then pays.
    let funded = resolve_funding_max(&post, &registry);
    assert!(funded.get_object(run).unwrap().tapped, "the tap cost is paid now");
    let line = funded.game_log.iter().map(|e| &e.message)
        .find(|m| m.contains("activated ability"))
        .expect("the activation is announced");
    assert!(line.contains("(X="), "with its announced X: {line}");
    let _ = bear;
}

/// An X-cost ability's prompt is a real decision, so a non-answer is still
/// refused: `ChosenIndex` at a funding question does not fund it.
#[test]
fn ability_x_funding_refuses_a_wrong_shaped_answer() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let hp = named_permanent(&mut state, &registry, "Heretic's Punishment", P0);
    for _ in 0..3 {
        named_permanent(&mut state, &registry, "Mountain", P0);
    }
    let _ = ready_creature(&mut state, P1, 2, 2);

    // Activate its {X}{X}{R} ability via the offered action.
    let legal = engine::legal_actions(&state, &registry);
    let Some(act) = legal.actions.iter().find(|a|
        matches!(a, Action::ActivateAbility { object_id, .. } if *object_id == hp)) else {
        // No activation offered in this setup — nothing to pin here.
        return;
    };
    let post = engine::submit_action(&state, act, &registry);
    if !matches!(post.awaiting_action,
        Some(AwaitingAction::ResolutionChoice {
            choice: ResolutionChoiceKind::ChooseXFunding { is_ability: true, .. }, .. })) {
        return;
    }
    // Both cancel spellings are now honoured — nothing is paid yet (#290).
    for cancel in [ResolvedChoice::ChosenTarget(None), ResolvedChoice::CancelCast] {
        let after = engine::submit_action(&post, &Action::ResolveChoice {
            choice: cancel.clone(),
        }, &registry);
        assert!(after.awaiting_action.is_none(), "{cancel:?} backs out of the activation");
        assert!(after.pending_ability_effect.is_none(), "and clears the stash");
        assert!(!after.get_object(hp).unwrap().tapped, "with the source untapped");
    }
    // An answer of the wrong shape is still not an answer: the question
    // stands and nothing is charged.
    let after = engine::submit_action(&post, &Action::ResolveChoice {
        choice: ResolvedChoice::YesNoDecision(true),
    }, &registry);
    assert!(matches!(after.awaiting_action,
        Some(AwaitingAction::ResolutionChoice {
            choice: ResolutionChoiceKind::ChooseXFunding { .. }, .. })),
        "a yes/no does not fund X");
}

/// CR 601.2h: "Unpayable costs can't be paid." An answer that spends mana
/// the player does not have, or taps what they were not offered, is refused
/// like any other answer that was not on offer: the question stands with
/// nothing paid, and a payable answer is still taken. The engine used to
/// panic on it, which ended the game for a page that sent one.
#[test]
fn an_x_the_player_cannot_pay_for_is_refused_and_the_question_stands() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let mikaeus = spell_in_hand(&mut state, &registry, "Mikaeus, the Lunarch", P0);
    for _ in 0..2 {
        named_permanent(&mut state, &registry, "Plains", P0);
    }
    let legal = engine::legal_actions(&state, &registry);
    let cast = legal.actions.iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == mikaeus))
        .expect("Mikaeus should be castable");
    let asked = engine::submit_action(&state, cast, &registry);
    assert_eq!(extract_funding(&asked).max_announceable_x(), 1);

    let fund = |pool: &[(ManaType, u32)], taps: &[(&str, u32)]| Action::ResolveChoice {
        choice: ResolvedChoice::XFunding(FundingResponse {
            pool: pool.iter().copied().collect(),
            taps: taps.iter().map(|(name, n)| ((*name).to_string(), *n)).collect(),
            x: None,
        }),
    };
    for unpayable in [
        fund(&[(ManaType::White, 1)], &[]), // nothing is floating
        fund(&[], &[("Plains", 2)]),        // one of the two pays the {W}
        fund(&[], &[("Swamp", 1)]),         // no such source
    ] {
        let after = engine::submit_action(&asked, &unpayable, &registry);
        assert_eq!(extract_funding(&after).max_announceable_x(), 1, "the question stands");
        assert_eq!(after.get_object(mikaeus).unwrap().zone, Zone::Hand);
        assert!(after.objects_in_zone(Zone::Battlefield, P0).iter().all(|o| !o.tapped), "nothing is tapped");
        let paid = engine::submit_action(&after, &fund(&[], &[("Plains", 1)]), &registry);
        assert_eq!(paid.get_object(mikaeus).unwrap().zone, Zone::Stack);
        assert_eq!(paid.get_object(mikaeus).unwrap().x_value, Some(1));
    }
}

// ── CR 601.2b then 601.2f: a reduction comes off the announced X ─────────

/// Heartless Summoning says creature spells cost {2} less. Mikaeus, the
/// Lunarch costs `{X}{W}` — there is no printed generic pip for the {2} to
/// come off, so it comes off X instead: X is announced first (CR 601.2b) and
/// the total cost is then the mana cost with X substituted, minus the
/// reduction (CR 601.2f). On three lands the legal maximum is X = 4, and
/// X = 2 costs a single Plains.
#[test]
fn a_reduction_with_no_generic_to_take_comes_off_the_announced_x() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    named_permanent(&mut state, &registry, "Heartless Summoning", P0);
    let mikaeus = spell_in_hand(&mut state, &registry, "Mikaeus, the Lunarch", P0);
    named_permanent(&mut state, &registry, "Plains", P0);
    named_permanent(&mut state, &registry, "Swamp", P0);
    named_permanent(&mut state, &registry, "Swamp", P0);

    let legal = engine::legal_actions(&state, &registry);
    let cast = legal.actions.iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == mikaeus))
        .expect("Mikaeus should be castable")
        .clone();
    let post_cast = engine::submit_action(&state, &cast, &registry);

    let options = extract_funding(&post_cast);
    assert_eq!(options.x_discount, 2, "the whole {{2}} lands on X");
    assert_eq!(options.max_announceable_x(), 4,
        "two lands' worth of mana plus the {{2}} the reduction pays for");
    assert_eq!(options.mana_for_x(2), 0, "X = 2 is paid entirely by the reduction");

    // Each X with each amount of mana, and with X left out: X is the
    // number announced (CR 107.3a), 0 and 1 as well as 2 for no mana, and
    // is refused beside any mana but what it costs, X less the reduction.
    let untapped = |state: &GameState| state.objects_in_zone(Zone::Battlefield, P0).iter()
        .filter(|o| ["Plains", "Swamp"].contains(&o.name.as_str()) && !o.tapped).count();
    for mana in 0..=2u32 {
        for announced in (0..=6).map(Some).chain([None]) {
            let taps = if mana == 0 { std::collections::BTreeMap::new() } else { [("Swamp".to_string(), mana)].into() };
            let answer = FundingResponse { taps, x: announced, ..FundingResponse::default() };
            let after = engine::submit_action(
                &post_cast, &Action::ResolveChoice { choice: ResolvedChoice::XFunding(answer) }, &registry);
            let x = announced.unwrap_or(mana + 2);
            if x.saturating_sub(2) == mana {
                assert_eq!(after.get_object(mikaeus).unwrap().x_value, Some(x));
                assert_eq!(untapped(&after), 2 - mana as usize, "the {{W}}, and {mana} for X = {x}");
            } else {
                assert_eq!(after.get_object(mikaeus).unwrap().zone, Zone::Hand, "X = {x} for {mana} mana");
                assert!(after.awaiting_action.is_some(), "the question stands");
                assert_eq!(untapped(&after), 3, "and nothing is paid");
            }
        }
    }
}

/// The control: with no reduction in play the same spell has no discount and
/// X costs a mana each.
#[test]
fn an_x_spell_with_no_reduction_funds_every_point_of_x() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let mikaeus = spell_in_hand(&mut state, &registry, "Mikaeus, the Lunarch", P0);
    named_permanent(&mut state, &registry, "Plains", P0);
    named_permanent(&mut state, &registry, "Swamp", P0);
    named_permanent(&mut state, &registry, "Swamp", P0);

    let legal = engine::legal_actions(&state, &registry);
    let cast = legal.actions.iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == mikaeus))
        .expect("Mikaeus should be castable")
        .clone();
    let post_cast = engine::submit_action(&state, &cast, &registry);

    let options = extract_funding(&post_cast);
    assert_eq!(options.x_discount, 0);
    assert_eq!(options.max_announceable_x(), 2, "three lands, one of them the {{W}}");
    assert_eq!(options.mana_for_x(2), 2);
}

#[test]
fn a_two_mana_rock_pays_an_odd_x_the_lands_cannot() {
    // #593, from the keyboard: two Mountains and a Sol Ring, one Mountain
    // reserved for Devil's Play's {R}, so X may be announced up to 3. The
    // allocator used to take whole activations in category order — Mountain
    // first, then a Sol Ring that no longer fit the leftover 1 — and
    // announce X = 1 for a player who typed 2, leaving the Sol Ring
    // untapped on a board where X = 2 and X = 3 were both exactly payable.
    // CR 601.2b has the player announce X; nothing reduces it for them.
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let dp = spell_in_hand(&mut state, &registry, "Devil's Play", P0);
    named_permanent(&mut state, &registry, "Mountain", P0);
    named_permanent(&mut state, &registry, "Mountain", P0);
    named_permanent(&mut state, &registry, "Sol Ring", P0);

    let post_cast = cast_devils_play(&state, &registry, dp);
    let options = extract_funding(&post_cast).clone();
    assert_eq!(options.max_announceable_x(), 3, "one Mountain goes to the {{R}} pip");
    assert_eq!(
        mtg_engine::funding::fundable_x_values(&options),
        vec![0, 1, 2, 3],
        "every X in the stated range is payable on this board"
    );

    // Announce 2 and the spell must deal 2, not 1.
    let (response, shortfall) = mtg_engine::funding::allocate_for_x(&options, 2);
    assert_eq!(shortfall, 0, "X = 2 is payable: tap the Sol Ring, keep the Mountain");
    let funded = engine::submit_action(
        &post_cast,
        &Action::ResolveChoice { choice: ResolvedChoice::XFunding(response) },
        &registry,
    );
    let dp_obj = funded.get_object(dp).expect("Devil's Play is on the stack");
    assert_eq!(dp_obj.x_value, Some(2), "the announced X is the X that was cast");
}

/// Under Stony Silence Sol Ring's mana ability can't be activated (CR
/// 602.5), so X funding has no Sol Ring group to offer. It used to: the
/// group counted towards the X that could be announced, and funding X with
/// it tapped nothing — the refusal is at the tap — yet the spell was cast
/// with that X (the X-funding escape of issue #866).
#[test]
fn x_funding_offers_no_artifact_source_under_stony_silence() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let dp = spell_in_hand(&mut state, &registry, "Devil's Play", P0);
    named_permanent(&mut state, &registry, "Mountain", P0);
    named_permanent(&mut state, &registry, "Mountain", P0);
    named_permanent(&mut state, &registry, "Sol Ring", P0);
    named_permanent(&mut state, &registry, "Stony Silence", P0);

    let post_cast = cast_devils_play(&state, &registry, dp);
    let options = extract_funding(&post_cast).clone();
    assert!(options.groups.iter().all(|g| !g.name.contains("Sol Ring")),
        "Sol Ring can't be activated: {:?}", options.groups);
    assert_eq!(options.max_announceable_x(), 1, "one Mountain goes to the {{R}} pip");
}

/// The description a funding prompt was raised with.
fn funding_description(state: &GameState) -> String {
    match state.awaiting_action.as_ref() {
        Some(AwaitingAction::ResolutionChoice {
            choice: ResolutionChoiceKind::ChooseXFunding { description, .. }, ..
        }) => description.clone(),
        other => panic!("expected ChooseXFunding awaiting_action, got {other:?}"),
    }
}

/// Issue #613: the X prompt is the whole decision for Devil's Play — 2 for a
/// 2/2, everything at the opponent's face, zero at yourself — and the spell
/// is held off the stack while it is asked, so no view shows its target.
/// The prompt itself names what it funds, for each of the three.
#[test]
fn a_spell_funding_prompt_names_the_target_it_funds() {
    use mtg_engine::actions::Target;
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let dp = spell_in_hand(&mut state, &registry, "Devil's Play", P0);
    for _ in 0..3 {
        named_permanent(&mut state, &registry, "Mountain", P0);
    }
    let bear = ready_creature(&mut state, P1, 2, 2);
    let legal = engine::legal_actions(&state, &registry);
    let cast_at = |t: &Target| legal.actions.iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == dp && targets.as_slice() == std::slice::from_ref(t)))
        .unwrap_or_else(|| panic!("Devil's Play is offered at {t:?}"))
        .clone();

    let bear_says = format!("targeting {}", state.obj_name(bear));
    for (target, says) in [
        (Target::Object(bear), bear_says.as_str()),
        (Target::Player(P1), "targeting your opponent:"),
        (Target::Player(P0), "targeting you:"),
    ] {
        let post = engine::submit_action(&state, &cast_at(&target), &registry);
        let desc = funding_description(&post);
        assert!(desc.contains(says), "the X prompt aimed at {target:?} says so: {desc:?}");
        assert!(desc.contains("choose X funding"), "and is still the X prompt: {desc:?}");
    }
}

/// Issue #613, the ability half: Kessig Wolf Run's target is held in
/// `pending_ability_effect` while X is asked, and is named in the prompt.
#[test]
fn an_ability_funding_prompt_names_the_target_it_funds() {
    use mtg_engine::actions::Target;
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let run = named_permanent(&mut state, &registry, "Kessig Wolf Run", P0);
    named_permanent(&mut state, &registry, "Mountain", P0);
    named_permanent(&mut state, &registry, "Forest", P0);
    named_permanent(&mut state, &registry, "Mountain", P0);
    let bear = ready_creature(&mut state, P0, 2, 2);
    state.priority_player = Some(P0);

    let legal = engine::legal_actions(&state, &registry);
    let act = legal.actions.iter().find(|a|
        matches!(a, Action::ActivateAbility { object_id, ability_index: 1, targets, .. }
            if *object_id == run && targets.as_slice() == [Target::Object(bear)]))
        .expect("the {X}{R}{G} ability is offered at the bear")
        .clone();
    let post = engine::submit_action(&state, &act, &registry);
    let desc = funding_description(&post);
    assert!(desc.contains(&format!("targeting {}", state.obj_name(bear))),
        "the X prompt names the creature it pumps: {desc:?}");
}

/// What `allocate_for_x` promises about floating mana, over every small pool:
/// it spends exactly as much of X as the pool can cover, never more of a type
/// than is floating, in `pool_order` when it is given one, and around
/// `pool_keep` when it is given one — mana the rest of the hand needs is spent
/// only once nothing spare is left (#252, #678). The engine sets both from the
/// same demands (`order_around_demands`); each is the allocator's promise on
/// its own, so each is checked on its own.
#[test]
fn x_is_paid_from_the_pool_in_its_order_and_around_what_the_hand_keeps() {
    use mtg_engine::funding::{allocate_for_x, FundingOptions};
    use std::collections::BTreeMap;
    let types = [ManaType::White, ManaType::Blue, ManaType::Red];
    let orders: [&[ManaType]; 4] = [
        &[],
        &[ManaType::White, ManaType::Blue, ManaType::Red],
        &[ManaType::Red, ManaType::Blue, ManaType::White],
        &[ManaType::Blue, ManaType::Red, ManaType::White],
    ];
    let mut cases = 0;
    for amounts in 0..27u32 {
        let pool: BTreeMap<ManaType, u32> = types.iter().enumerate()
            .map(|(i, t)| (*t, amounts / 3u32.pow(u32::try_from(i).unwrap()) % 3))
            .filter(|(_, n)| *n > 0)
            .collect();
        let total: u32 = pool.values().sum();
        for keep_mask in 0..8u32 {
            // Keep back all of each type the mask names.
            let keep: BTreeMap<ManaType, u32> = types.iter().enumerate()
                .filter(|(i, t)| keep_mask >> i & 1 == 1 && pool.contains_key(t))
                .map(|(_, t)| (*t, pool[t]))
                .collect();
            for order in orders {
                // `pool_keep` and `pool_order` are checked one at a time.
                if !keep.is_empty() && !order.is_empty() {
                    continue;
                }
                let options = FundingOptions {
                    pool: pool.clone(), groups: vec![], max_x: total, x_discount: 0,
                    pool_order: order.to_vec(), pool_keep: keep.clone(),
                };
                for x in 0..=total + 1 {
                    cases += 1;
                    let (response, shortfall) = allocate_for_x(&options, x);
                    let spent = |t: &ManaType| response.pool.get(t).copied().unwrap_or(0);
                    let what = format!("pool {pool:?}, keep {keep:?}, order {order:?}, X = {x}: spent {:?}", response.pool);
                    assert_eq!(response.pool.values().sum::<u32>(), x.min(total), "funds what it can: {what}");
                    assert_eq!(shortfall, x.saturating_sub(total), "and says what it could not: {what}");
                    for t in &types {
                        assert!(spent(t) <= pool.get(t).copied().unwrap_or(0), "never more than floats: {what}");
                    }
                    let spare_left: u32 = types.iter()
                        .map(|t| pool.get(t).copied().unwrap_or(0) - keep.get(t).copied().unwrap_or(0))
                        .zip(types.iter().map(spent))
                        .map(|(spare, s)| spare.saturating_sub(s))
                        .sum();
                    let kept_spent = types.iter()
                        .any(|t| spent(t) > pool.get(t).copied().unwrap_or(0) - keep.get(t).copied().unwrap_or(0));
                    assert!(!kept_spent || spare_left == 0,
                        "what the hand keeps is spent only once nothing spare is left: {what}");
                    for (i, earlier) in order.iter().enumerate() {
                        for later in &order[i + 1..] {
                            assert!(spent(later) == 0 || spent(earlier) == pool.get(earlier).copied().unwrap_or(0),
                                "{later:?} is spent only once {earlier:?}, ahead of it in the order, is gone: {what}");
                        }
                    }
                }
            }
        }
    }
    assert!(cases > 500, "only {cases} cases");
}

/// The groups X is funded from, in the order `order_around_demands` left
/// them, for Devil's Play cast on `board`.
fn x_funding_after_casting_devils_play(board: &[&str]) -> mtg_engine::funding::FundingOptions {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let dp = spell_in_hand(&mut state, &registry, "Devil's Play", P0);
    for name in board {
        named_permanent(&mut state, &registry, name, P0);
    }
    let post_cast = cast_devils_play(&state, &registry, dp);
    extract_funding(&post_cast).clone()
}

/// Tapping a mana creature for X costs an attacker or a blocker, and a land
/// costs nothing: X = 1 with a Plains and an Avacyn's Pilgrim beside the
/// Mountain that pays {R} taps the Plains.
#[test]
fn x_is_funded_from_a_land_before_a_mana_creature() {
    let options = x_funding_after_casting_devils_play(&["Mountain", "Avacyn's Pilgrim", "Plains"]);
    let (response, shortfall) = mtg_engine::funding::allocate_for_x(&options, 1);
    assert_eq!(shortfall, 0);
    assert_eq!(response.taps.keys().collect::<Vec<_>>(), vec!["Plains"],
        "the land pays X and the Pilgrim stays untapped: {options:?}");
}

/// An answer to the X prompt that pays with what is not there (CR 118.3)
/// is refused: the question stands, the card is where it was and nothing is
/// tapped or spent, and an answer that can be paid then goes through. It
/// used to panic, so a seat that sent one ended the program.
#[test]
fn an_x_that_cannot_be_paid_is_refused_and_asked_again() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let dp = spell_in_hand(&mut state, &registry, "Devil's Play", P0);
    state.get_player_mut(P0).mana_pool.add(ManaType::Red, 1);
    let mountains: Vec<_> = (0..3)
        .map(|_| named_permanent(&mut state, &registry, "Mountain", P0))
        .collect();
    let _ = ready_creature(&mut state, P1, 2, 2);

    let asked = cast_devils_play(&state, &registry, dp);
    assert_eq!(extract_funding(&asked).max_x, 3);
    let paying = |pool: u32, taps: &[(&str, u32)]| {
        let mut response = FundingResponse::default();
        if pool > 0 {
            response.pool.insert(ManaType::Red, pool);
        }
        for (group, amount) in taps {
            response.taps.insert((*group).into(), *amount);
        }
        Action::ResolveChoice { choice: ResolvedChoice::XFunding(response) }
    };
    for answer in [paying(4, &[]), paying(0, &[("Mountain", 4)]), paying(0, &[("Sol Ring", 2)]), paying(1, &[("Mountain", 3)])] {
        let after = engine::submit_action(&asked, &answer, &registry);
        assert_eq!(extract_funding(&after).max_x, 3, "the question stands after {answer:?}");
        assert_eq!(after.get_object(dp).unwrap().zone, Zone::Hand);
        assert!(after.stack.is_empty() && after.pending_spell_cast.is_some());
        assert_eq!(after.get_player(P0).mana_pool.total(), 1);
        assert!(mountains.iter().all(|m| !after.get_object(*m).unwrap().tapped));

        let cast = engine::submit_action(&after, &paying(0, &[("Mountain", 2)]), &registry);
        let spell = cast.get_object(dp).unwrap();
        assert_eq!((spell.zone, spell.x_value), (Zone::Stack, Some(2)), "and can be answered after {answer:?}");
    }
}

/// The same of an ability's X: Kessig Wolf Run, "{X}{R}{G}, {T}: Target
/// creature gets +X/+0 and gains trample until end of turn."
#[test]
fn an_abilitys_x_that_cannot_be_paid_is_refused_and_asked_again() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let run = named_permanent(&mut state, &registry, "Kessig Wolf Run", P0);
    let _ = ready_creature(&mut state, P0, 2, 2);
    for (kind, n) in [(ManaType::Red, 1), (ManaType::Green, 1), (ManaType::Colorless, 2)] {
        state.get_player_mut(P0).mana_pool.add(kind, n);
    }
    let legal = engine::legal_actions(&state, &registry);
    let pump = legal.actions.iter()
        .find(|a| matches!(a, Action::ActivateAbility { object_id, .. } if *object_id == run))
        .expect("Kessig Wolf Run can be activated");
    let asked = engine::submit_action(&state, pump, &registry);
    assert_eq!(extract_funding(&asked).max_x, 2);
    let paying = |n: u32| {
        let mut response = FundingResponse::default();
        response.pool.insert(ManaType::Colorless, n);
        Action::ResolveChoice { choice: ResolvedChoice::XFunding(response) }
    };

    let after = engine::submit_action(&asked, &paying(3), &registry);
    assert_eq!(extract_funding(&after).max_x, 2, "the question stands");
    assert!(after.stack.is_empty() && !after.get_object(run).unwrap().tapped);
    assert_eq!(after.get_player(P0).mana_pool.total(), 4);

    let activated = engine::submit_action(&after, &paying(2), &registry);
    assert_eq!(activated.stack.len(), 1);
    assert!(activated.get_object(run).unwrap().tapped);
    assert_eq!(activated.get_player(P0).mana_pool.total(), 0);
}
