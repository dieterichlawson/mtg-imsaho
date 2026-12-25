//! Things that happen "at once" have to actually happen at once.
//!
//! CR 608.2f: an effect that destroys several permanents destroys them
//! simultaneously. CR 101.4: when several players each make a choice for one
//! effect, they choose in APNAP order and the results take effect together.
//!
//! Both were implemented as loops, and a loop is observably different. Each
//! step of a destruction loop changes the battlefield the next step is judged
//! against, and each step of a choice loop hands control back to the game
//! loop — which collects triggers — before the remaining players have chosen.

mod common;
use common::*;
use mtg_engine::actions::{Action, ResolvedChoice, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::state::{AwaitingAction, ResolutionChoiceKind};
use mtg_engine::types::*;

// ---------------------------------------------------------------------------
// CR 608.2f — simultaneous destruction.
// ---------------------------------------------------------------------------

/// Angelic Overseer is "indestructible as long as you control a Human". When
/// a sweeper catches the Overseer and its controller's last Human together,
/// the Human is still on the battlefield at the moment destruction happens,
/// so the Overseer survives. Destroying one at a time gets this wrong
/// whenever the Human is reached first.
#[test]
fn conditional_indestructible_survives_when_last_protector_dies_simultaneously() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let human = named_permanent(&mut state, &reg, "Avacyn's Pilgrim", P0);
    let overseer = named_permanent(&mut state, &reg, "Angelic Overseer", P0);
    assert!(state.has_subtype(human, "Human", &reg), "test precondition");
    assert!(state.has_keyword(overseer, Keyword::Indestructible, &reg),
        "test precondition: the Overseer is indestructible while the Human is around");

    // Doomed in the order that used to break it: Human first.
    mtg_engine::destruction::try_destroy_all(&mut state, &[human, overseer], &reg);

    assert_eq!(state.get_object(human).unwrap().zone, Zone::Graveyard,
        "the Human is destroyed");
    assert_eq!(state.get_object(overseer).unwrap().zone, Zone::Battlefield,
        "the Overseer was indestructible at the moment destruction happened, so it \
         survives even though its Human died in the same event (CR 608.2f)");
}

/// Order must not matter. Same board, Overseer listed first.
#[test]
fn simultaneous_destruction_is_order_independent() {
    let reg = registry();
    for overseer_first in [true, false] {
        let mut state = game_at_step(Step::PrecombatMain, P0);
        let human = named_permanent(&mut state, &reg, "Avacyn's Pilgrim", P0);
        let overseer = named_permanent(&mut state, &reg, "Angelic Overseer", P0);

        let doomed = if overseer_first { [overseer, human] } else { [human, overseer] };
        mtg_engine::destruction::try_destroy_all(&mut state, &doomed, &reg);

        assert_eq!(state.get_object(overseer).unwrap().zone, Zone::Battlefield,
            "overseer_first={overseer_first}: the outcome must not depend on list order");
    }
}

/// Nothing conditional in play: everything doomed dies, once each.
#[test]
fn all_unchosen_creatures_destroyed_without_intermediate_state_changes() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let doomed: Vec<_> = (0..3)
        .map(|_| named_permanent(&mut state, &reg, "Walking Corpse", P0))
        .collect();

    let results = mtg_engine::destruction::try_destroy_all(&mut state, &doomed, &reg);

    assert_eq!(results.len(), 3);
    for (id, result) in results {
        assert_eq!(result, mtg_engine::destruction::DestroyResult::Died);
        assert_eq!(state.get_object(id).unwrap().zone, Zone::Graveyard);
    }
    let deaths = state.events.iter()
        .filter(|e| matches!(e, mtg_engine::events::GameEvent::CreatureDied { .. }))
        .count();
    assert_eq!(deaths, 3, "one death announced per creature, no more and no fewer");
}

/// Divine Reckoning's "destroy the rest" goes through the same path.
#[test]
fn divine_reckoning_spares_a_conditionally_indestructible_creature() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    // P0 keeps a Walking Corpse; the Overseer and the last Human are "the rest".
    let keeper = named_permanent(&mut state, &reg, "Walking Corpse", P0);
    let human = named_permanent(&mut state, &reg, "Avacyn's Pilgrim", P0);
    let overseer = named_permanent(&mut state, &reg, "Angelic Overseer", P0);

    let reckoning = spell_in_hand(&mut state, &reg, "Divine Reckoning", P0);
    state.move_object(reckoning, Zone::Stack, &reg);
    reg.get(state.get_object(reckoning).unwrap().card_id).unwrap()
        .on_resolve(&mut state, reckoning, &[], &reg);

    // P0 is asked which creature to keep; P1 controls nothing, so P0 is the
    // only chooser. Asserted rather than tested for: with the answer inside an
    // `if`, a Divine Reckoning that never asked would keep nothing and the
    // assertions below would be measuring a different spell.
    assert!(state.awaiting_action.is_some(), "P0 is asked which creature to keep");
    state = mtg_engine::engine::submit_action(&state, &Action::ResolveChoice {
        choice: ResolvedChoice::ChosenTarget(Some(Target::Object(keeper))),
    }, &reg);

    assert_eq!(state.get_object(keeper).unwrap().zone, Zone::Battlefield,
        "the kept creature survives");
    assert_eq!(state.get_object(human).unwrap().zone, Zone::Graveyard,
        "the unchosen Human is destroyed");
    assert_eq!(state.get_object(overseer).unwrap().zone, Zone::Battlefield,
        "the Overseer's Human was alive when 'destroy the rest' happened (CR 608.2f)");
}

/// Liliana of the Veil's "That player sacrifices all permanents in the pile
/// of their choice" is one event too (CR 608.2f). Abattoir Ghoul's
/// controller gains "life equal to that creature's toughness", its last
/// known toughness before it died (its ruling of 2011-09-22), so a 0/4
/// Human the Mayor of Avabruck makes a 1/5 is worth 5, whichever of the two
/// is named first in the pile that is sacrificed.
#[test]
fn a_pile_is_sacrificed_at_once_whatever_order_it_is_named_in() {
    let reg = registry();
    for mayor_first in [true, false] {
        let mut state = game_at_step(Step::PrecombatMain, P0);
        let liliana = named_permanent(&mut state, &reg, "Liliana of the Veil", P0);
        set_loyalty(&mut state, liliana, 7);
        let ghoul = named_permanent(&mut state, &reg, "Abattoir Ghoul", P0);
        let mayor = named_permanent(&mut state, &reg, "Mayor of Avabruck", P1);
        let human = ready_creature(&mut state, P1, 0, 4);
        state.get_object_mut(human).unwrap().subtypes = vec!["Human".into()];
        mtg_engine::damage::deal_damage(&mut state, ghoul, mtg_engine::events::DamageTarget::Object(human), 3,
            mtg_engine::damage::DamageKind::NonCombat, &reg);
        assert_eq!(state.effective_toughness(human, &reg), Some(5), "test setup");

        let mut state = mtg_engine::engine::submit_action(&state, &Action::ActivateLoyaltyAbility {
            object_id: liliana, ability_index: 2, targets: vec![Target::Player(P1)],
        }, &reg);
        mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);
        let pile = if mayor_first { vec![mayor, human] } else { vec![human, mayor] };
        for choice in [ResolvedChoice::ChosenSubset(pile), ResolvedChoice::ChosenIndex(0, String::new())] {
            state = mtg_engine::engine::submit_action(&state, &Action::ResolveChoice { choice }, &reg);
        }
        assert_eq!(state.get_object(human).map(|o| o.zone), Some(Zone::Graveyard));
        mtg_engine::triggers::process_triggers(&mut state, &reg);

        assert_eq!(state.get_player(P0).life, 25,
            "the Human died a 1/5, the Mayor still there (mayor first: {mayor_first})");
    }
}

// ---------------------------------------------------------------------------
// CR 101.4 — each player chooses, then it all happens at once.
// ---------------------------------------------------------------------------

/// Liliana's +1 is "Each player discards a card". Discarding as each player
/// chooses lets the game loop collect a discard trigger — Murder of Crows'
/// "whenever another creature dies, you may draw a card then discard a card"
/// is the classic watcher — while a later player is still being asked.
#[test]
fn liliana_plus_one_holds_every_discard_until_the_last_player_has_chosen() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let liliana = named_permanent(&mut state, &reg, "Liliana of the Veil", P0);
    set_loyalty(&mut state, liliana, 3);

    let p0_a = spell_in_hand(&mut state, &reg, "Walking Corpse", P0);
    let p0_b = spell_in_hand(&mut state, &reg, "Chapel Geist", P0);
    let p1_a = spell_in_hand(&mut state, &reg, "Walking Corpse", P1);
    let p1_b = spell_in_hand(&mut state, &reg, "Chapel Geist", P1);

    reg.get(state.get_object(liliana).unwrap().card_id).unwrap()
        .on_loyalty_ability(&mut state, liliana, 0, &[], &reg);

    // P0 chooses first.
    state = mtg_engine::engine::submit_action(&state, &Action::ResolveChoice {
        choice: ResolvedChoice::ChosenCard(p0_a),
    }, &reg);

    assert_eq!(state.get_object(p0_a).unwrap().zone, Zone::Hand,
        "P0's card must not leave their hand while P1 is still choosing (CR 101.4)");
    assert!(!state.events.iter().any(|e|
        matches!(e, mtg_engine::events::GameEvent::Discarded { .. })),
        "and no discard may be announced yet — a watcher would see it early");
    assert!(matches!(&state.awaiting_action,
        Some(AwaitingAction::ResolutionChoice {
            player, choice: ResolutionChoiceKind::ChooseCardFromHand { .. }, .. }) if *player == P1),
        "P1 is asked next; got {:?}", state.awaiting_action);

    // P1 chooses; now both cards go at once.
    state = mtg_engine::engine::submit_action(&state, &Action::ResolveChoice {
        choice: ResolvedChoice::ChosenCard(p1_b),
    }, &reg);

    assert_eq!(state.get_object(p0_a).unwrap().zone, Zone::Graveyard);
    assert_eq!(state.get_object(p1_b).unwrap().zone, Zone::Graveyard);
    assert_eq!(state.get_object(p0_b).unwrap().zone, Zone::Hand);
    assert_eq!(state.get_object(p1_a).unwrap().zone, Zone::Hand);
}

/// The auto-discard path — a player with exactly one card gets no choice —
/// must wait too.
#[test]
fn auto_discard_also_waits_for_the_other_player() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let liliana = named_permanent(&mut state, &reg, "Liliana of the Veil", P0);
    set_loyalty(&mut state, liliana, 3);
    let p0_only = spell_in_hand(&mut state, &reg, "Walking Corpse", P0);
    let p1_a = spell_in_hand(&mut state, &reg, "Walking Corpse", P1);
    let p1_b = spell_in_hand(&mut state, &reg, "Chapel Geist", P1);

    reg.get(state.get_object(liliana).unwrap().card_id).unwrap()
        .on_loyalty_ability(&mut state, liliana, 0, &[], &reg);

    assert_eq!(state.get_object(p0_only).unwrap().zone, Zone::Hand,
        "P0's forced discard must still wait for P1's choice (CR 101.4)");
    assert!(matches!(&state.awaiting_action,
        Some(AwaitingAction::ResolutionChoice { player, .. }) if *player == P1),
        "P1 is being asked; got {:?}", state.awaiting_action);

    state = mtg_engine::engine::submit_action(&state, &Action::ResolveChoice {
        choice: ResolvedChoice::ChosenCard(p1_a),
    }, &reg);

    assert_eq!(state.get_object(p0_only).unwrap().zone, Zone::Graveyard);
    assert_eq!(state.get_object(p1_a).unwrap().zone, Zone::Graveyard);
    assert_eq!(state.get_object(p1_b).unwrap().zone, Zone::Hand);
}

/// An ordinary single-player discard is unaffected — the card goes as soon as
/// it is chosen.
#[test]
fn a_single_player_discard_still_applies_immediately() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let weevil = named_permanent(&mut state, &reg, "Brain Weevil", P0);
    let a = spell_in_hand(&mut state, &reg, "Walking Corpse", P1);
    spell_in_hand(&mut state, &reg, "Chapel Geist", P1);
    spell_in_hand(&mut state, &reg, "Avacyn's Pilgrim", P1);

    activate_via_hooks(&mut state, &reg, weevil, 0, &[Target::Player(P1)]);
    mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);

    state = mtg_engine::engine::submit_action(&state, &Action::ResolveChoice {
        choice: ResolvedChoice::ChosenCard(a),
    }, &reg);

    assert_eq!(state.get_object(a).unwrap().zone, Zone::Graveyard,
        "one player, one choice — nothing to wait for");
}

// -------------------------------------------------------------------------
// From the bug-audit files, re-filed by the rule each one exercises.
// -------------------------------------------------------------------------

/// "Whenever another creature dies, target player loses 1 life and you gain 1
/// life." Ruling: "If Falkenrath Noble and another creature die at the same
/// time, Falkenrath Noble's triggered ability will trigger for each of them."
///
/// Three creatures die in one state-based check, one of them the Noble, so the
/// ability triggers three times — once for itself and once for each of the
/// others. Processing the deaths one at a time gets two of those wrong: by the
/// second death the Noble is already in the graveyard.
#[test]
fn falkenrath_noble_triggers_for_every_creature_that_died_with_it() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let p0_life_before = state.get_player(P0).life;

    // Place Falkenrath Noble and two other creatures for P0
    let noble = named_permanent(&mut state, &registry, "Falkenrath Noble", P0);
    let creature1 = ready_creature(&mut state, P0, 1, 1);
    let creature2 = ready_creature(&mut state, P0, 1, 1);

    // Kill all three simultaneously (board wipe — mark lethal damage)
    for id in [noble, creature1, creature2] {
        if let Some(obj) = state.get_object_mut(id) {
            obj.damage_marked = 99;
        }
    }

    // Run SBAs — all three die at once
    mtg_engine::sba::check_state_based_actions(&mut state, &registry);

    // Process death triggers — each trigger presents a "target player" choice,
    // so we must resolve them one at a time.
    let mut drain_count = 0;
    for _ in 0..10 {
        mtg_engine::triggers::process_triggers(&mut state, &registry);
        if state.awaiting_action.is_none() {
            break;
        }
        // Resolve: choose P1 as the drain target
        state = mtg_engine::engine::submit_action(
            &state,
            &Action::ResolveChoice {
                choice: ResolvedChoice::ChosenTarget(
                    Some(Target::Player(P1))
                ),
            },
            &registry,
        );
        drain_count += 1;
    }

    let p0_life = state.get_player(P0).life;

    assert_eq!(drain_count, 3,
        "Noble should trigger 3 times (self + 2 others), got {drain_count} triggers");
    assert_eq!(p0_life, p0_life_before + 3,
        "Noble should trigger 3 times (self + 2 others). P0 life: {} (expected {})",
        p0_life, p0_life_before + 3);
}

/// CR 704.3: each state-based check is one event, and the check is then
/// repeated. CR 603.10a: a leaves-the-battlefield ability looks back only to
/// the event its source left in.
///
/// Falkenrath Noble and Mayor of Avabruck die in the first check. Only then
/// is Village Cannibals (2/2, Dead Weight, +1/+1 from the Mayor) 0/0, so it
/// dies in the second check — when the Noble is already in the graveyard.
/// The Noble triggers for itself and the Mayor, not for the Cannibals
/// (#1000: it triggered three times, because any departure anywhere in the
/// action counted as "was on the battlefield").
#[test]
fn a_watcher_that_died_in_one_sba_check_does_not_see_a_death_in_the_next() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let p0_life_before = state.get_player(P0).life;

    let noble = named_permanent(&mut state, &registry, "Falkenrath Noble", P0);
    let mayor = named_permanent(&mut state, &registry, "Mayor of Avabruck", P1);
    let cannibals = named_permanent(&mut state, &registry, "Village Cannibals", P1);
    let aura = named_permanent(&mut state, &registry, "Dead Weight", P1);
    state.get_object_mut(aura).unwrap().attached_to = Some(cannibals);
    assert_eq!(state.effective_toughness(cannibals, &registry), Some(1),
        "the Cannibals live on the Mayor's +1/+1");
    for id in [noble, mayor] {
        state.get_object_mut(id).unwrap().damage_marked = 99;
    }

    mtg_engine::sba::check_state_based_actions(&mut state, &registry);
    for id in [noble, mayor, cannibals] {
        assert_eq!(state.get_object(id).unwrap().zone, Zone::Graveyard);
    }

    let mut drains = 0;
    for _ in 0..10 {
        mtg_engine::triggers::process_triggers(&mut state, &registry);
        if state.awaiting_action.is_none() {
            break;
        }
        state = mtg_engine::engine::submit_action(
            &state,
            &Action::ResolveChoice {
                choice: ResolvedChoice::ChosenTarget(Some(Target::Player(P1))),
            },
            &registry,
        );
        drains += 1;
    }
    assert_eq!(drains, 2, "the Noble drains for itself and the Mayor only");
    assert_eq!(state.get_player(P0).life, p0_life_before + 2);
}

/// The oracle holds the check starts to the event list they index: a start
/// left over from a cleared list would cut a watcher off from its event.
#[test]
fn the_oracle_refuses_sba_check_starts_past_the_events() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let creature = ready_creature(&mut state, P0, 1, 1);
    state.get_object_mut(creature).unwrap().damage_marked = 1;
    mtg_engine::sba::check_state_based_actions(&mut state, &registry);
    assert!(state.sba_check_starts.len() >= 2, "a check that acted, then one that did not");
    let core = |s: &mtg_engine::state::GameState| mtg_engine::invariants::check_core(s, &registry)
        .into_iter().filter(|v| v.contains("sba_check_starts")).count();
    assert_eq!(core(&state), 0);
    // The events alone, as nothing in the engine does (`forget_events`).
    state.events.clear();
    assert_eq!(core(&state), 1, "starts past a cleared event list are a violation");
}
