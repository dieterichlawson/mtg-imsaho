//! Attacking planeswalkers (CR 508.1b, 510.1a, 510.1c, 702.19b).
//!
//! Garruk Relentless and Liliana of the Veil are in the pool, so a
//! planeswalker on the defending side is a legal attack target: the attacker
//! still defends against the walker's controller, its combat damage removes
//! loyalty instead of life, trample overflow past *blockers* lands on the
//! walker and never on its controller, and a walker that leaves before
//! damage takes the damage with it (no redirect to the player — that rule
//! left the game in 2018).

mod common;

use common::*;
use mtg_engine::actions::{Action, CombatPrompt};
use mtg_engine::combat;
use mtg_engine::sba::check_state_based_actions;
use mtg_engine::types::*;

/// Declare `attacker` attacking `walker` through the real submit path.
fn submit_attack_on_walker(
    state: &mut mtg_engine::state::GameState,
    attacker: mtg_engine::ids::ObjectId,
    walker: mtg_engine::ids::ObjectId,
    reg: &mtg_engine::cards::CardRegistry,
) {
    state.awaiting_action = Some(mtg_engine::state::AwaitingAction::DeclareAttackers);
    *state = mtg_engine::engine::submit_action(
        state,
        &Action::DeclareAttackers {
            attackers: vec![],
            planeswalker_attacks: vec![(attacker, walker)],
        },
        reg,
    );
}

/// The attack prompt lists the defender's planeswalkers as attackable.
#[test]
fn the_attack_prompt_offers_the_defenders_planeswalkers() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);
    state.awaiting_action = Some(mtg_engine::state::AwaitingAction::DeclareAttackers);

    let _attacker = ready_creature(&mut state, P0, 2, 2);
    let liliana = named_permanent(&mut state, &reg, "Liliana of the Veil", P1);
    set_loyalty(&mut state, liliana, 3);
    // Your OWN walker is not an attack target.
    let own = named_permanent(&mut state, &reg, "Garruk Relentless", P0);
    set_loyalty(&mut state, own, 3);

    let legal = mtg_engine::engine::legal_actions(&state, &reg);
    let Some(CombatPrompt::ChooseAttackers { defending_planeswalkers, .. }) = legal.combat_prompt
    else { panic!("expected an attack prompt") };

    assert_eq!(defending_planeswalkers, vec![liliana],
        "the opponent's walker is attackable; your own is not");
}

/// Unblocked combat damage to a planeswalker removes that much loyalty and
/// touches nobody's life total (CR 120.3c).
#[test]
fn an_unblocked_attacker_knocks_loyalty_off_the_walker() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);

    let attacker = ready_creature(&mut state, P0, 2, 2);
    let liliana = named_permanent(&mut state, &reg, "Liliana of the Veil", P1);
    set_loyalty(&mut state, liliana, 3);

    submit_attack_on_walker(&mut state, attacker, liliana, &reg);
    assert!(state.combat.as_ref().is_some_and(|c| c.attackers.contains_key(&attacker)),
        "the walker's controller is the defending player, so the attack is real");
    combat::deal_combat_damage(&mut state, &reg);

    assert_eq!(loyalty_of(&state, liliana), 1, "3 loyalty - 2 damage");
    assert_eq!(state.get_player(P1).life, 20, "the player took nothing");
    assert_eq!(state.get_object(liliana).unwrap().zone, Zone::Battlefield);
}

/// Lethal combat damage: loyalty hits 0 and the walker dies to the SBA
/// (CR 704.5i).
#[test]
fn lethal_combat_damage_kills_the_walker() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);

    // Liliana, not Garruk: Garruk Relentless has a STATE trigger at <=2
    // loyalty (transform) that CR 603.8 fires before the zero-loyalty SBA,
    // which is its own card's test. Liliana dies plainly.
    let attacker = ready_creature(&mut state, P0, 4, 4);
    let garruk = named_permanent(&mut state, &reg, "Liliana of the Veil", P1);
    set_loyalty(&mut state, garruk, 3);

    submit_attack_on_walker(&mut state, attacker, garruk, &reg);
    combat::deal_combat_damage(&mut state, &reg);
    check_state_based_actions(&mut state, &reg);

    assert_eq!(state.get_object(garruk).unwrap().zone, Zone::Graveyard,
        "0 loyalty is a dead planeswalker");
    assert_eq!(state.get_player(P1).life, 20,
        "without trample the excess over its loyalty is NOT dealt to the player");
}

/// The defending player may block for their walker; a blocked attacker
/// without trample deals the walker nothing.
#[test]
fn a_blocker_keeps_the_damage_off_the_walker() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);

    let attacker = ready_creature(&mut state, P0, 3, 3);
    let liliana = named_permanent(&mut state, &reg, "Liliana of the Veil", P1);
    set_loyalty(&mut state, liliana, 3);
    let blocker = ready_creature(&mut state, P1, 2, 4);

    submit_attack_on_walker(&mut state, attacker, liliana, &reg);
    state.step = Step::DeclareBlockers;
    combat::declare_blockers_with_registry(&mut state, &[(blocker, attacker)], &reg);
    combat::deal_combat_damage(&mut state, &reg);

    assert_eq!(state.get_object(blocker).unwrap().damage_marked, 3, "the blocker ate it");
    assert_eq!(loyalty_of(&state, liliana), 3, "the walker is untouched");
}

/// Trample through a blocker: lethal to the blocker, the rest to the WALKER
/// (CR 702.19b — excess goes to the player or planeswalker being attacked).
#[test]
fn trample_overflow_lands_on_the_attacked_walker() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);

    let attacker = ready_creature(&mut state, P0, 5, 5);
    state.get_object_mut(attacker).unwrap().keywords.push(Keyword::Trample);
    let liliana = named_permanent(&mut state, &reg, "Liliana of the Veil", P1);
    set_loyalty(&mut state, liliana, 3);
    let blocker = ready_creature(&mut state, P1, 2, 2);

    submit_attack_on_walker(&mut state, attacker, liliana, &reg);
    state.step = Step::DeclareBlockers;
    combat::declare_blockers_with_registry(&mut state, &[(blocker, attacker)], &reg);
    combat::deal_combat_damage(&mut state, &reg);

    assert_eq!(loyalty_of(&state, liliana), 0, "5 power - 2 lethal to the blocker = 3 to the walker");
    assert_eq!(state.get_player(P1).life, 20,
        "exactly lethal to the walker leaves nothing to spill to the player");
}

/// Trample does not carry past the walker itself.
///
/// A creature attacking a planeswalker assigns its combat damage among that
/// walker and its blockers and nowhere else (CR 510.1b-c); trample carries
/// excess past *blockers*, to "the player, planeswalker, or battle the
/// creature is attacking" (CR 702.19b) — which for this attacker is the walker.
/// Damage beyond a walker's loyalty is simply not dealt anywhere. This used
/// to spill onto the defending player, asserted here as correct (issue
/// #246).
#[test]
fn trample_past_an_attacked_walker_does_not_reach_its_controller() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);

    let attacker = ready_creature(&mut state, P0, 6, 6);
    state.get_object_mut(attacker).unwrap().keywords.push(Keyword::Trample);
    let garruk = named_permanent(&mut state, &reg, "Liliana of the Veil", P1);
    set_loyalty(&mut state, garruk, 2);

    submit_attack_on_walker(&mut state, attacker, garruk, &reg);
    combat::deal_combat_damage(&mut state, &reg);
    check_state_based_actions(&mut state, &reg);

    assert_eq!(state.get_object(garruk).unwrap().zone, Zone::Graveyard, "the 6 finish the walker");
    assert_eq!(state.get_player(P1).life, 20,
        "the other 4 are not dealt to anything: trample never crosses from an \
         attacked planeswalker to its controller");
}

/// The same, blocked: lethal to the blocker, and every point of the rest to
/// the walker rather than some of it to the player.
#[test]
fn trample_over_a_blocker_lands_entirely_on_the_attacked_walker() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);

    let attacker = ready_creature(&mut state, P0, 7, 7);
    state.get_object_mut(attacker).unwrap().keywords.push(Keyword::Trample);
    let liliana = named_permanent(&mut state, &reg, "Liliana of the Veil", P1);
    set_loyalty(&mut state, liliana, 3);
    let blocker = ready_creature(&mut state, P1, 2, 2);

    submit_attack_on_walker(&mut state, attacker, liliana, &reg);
    state.step = Step::DeclareBlockers;
    combat::declare_blockers_with_registry(&mut state, &[(blocker, attacker)], &reg);
    combat::deal_combat_damage(&mut state, &reg);
    check_state_based_actions(&mut state, &reg);

    assert_eq!(state.get_object(liliana).unwrap().zone, Zone::Graveyard,
        "2 lethal to the blocker, the remaining 5 to the walker");
    assert_eq!(state.get_player(P1).life, 20,
        "and none of it to the player (CR 510.1a)");
}

/// The walker is destroyed before combat damage: the attack has nothing left
/// to hit. No damage is dealt to anything — in particular not to the player
/// (the pre-2018 redirect rule is gone).
#[test]
fn a_walker_that_dies_first_takes_the_attack_with_it() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);

    let attacker = ready_creature(&mut state, P0, 4, 4);
    let liliana = named_permanent(&mut state, &reg, "Liliana of the Veil", P1);
    set_loyalty(&mut state, liliana, 3);

    submit_attack_on_walker(&mut state, attacker, liliana, &reg);
    // Removed in response to the attack (Victim of Night, a minus ability...).
    state.move_object(liliana, Zone::Graveyard, &reg);
    combat::deal_combat_damage(&mut state, &reg);

    assert_eq!(state.get_player(P1).life, 20,
        "an attacker whose walker left combat deals no combat damage (CR 510.1b)");
}

/// The submit path is the authority: attacking your own walker, or a
/// non-planeswalker, is dropped rather than trusted.
#[test]
fn illegal_walker_attacks_are_dropped_on_submit() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);

    let attacker = ready_creature(&mut state, P0, 2, 2);
    let own_walker = named_permanent(&mut state, &reg, "Garruk Relentless", P0);
    set_loyalty(&mut state, own_walker, 3);
    let their_creature = ready_creature(&mut state, P1, 1, 1);

    for bogus in [own_walker, their_creature] {
        let mut probe = state.clone();
        submit_attack_on_walker(&mut probe, attacker, bogus, &reg);
        let attacking = probe.combat.as_ref().is_some_and(|c| c.attackers.contains_key(&attacker));
        assert!(!attacking, "an attack on {} must be dropped",
            probe.get_object(bogus).unwrap().name);
    }
}

fn loyalty_of(state: &mtg_engine::state::GameState, id: mtg_engine::ids::ObjectId) -> u32 {
    state.get_object(id).unwrap().counters.get(&CounterType::Loyalty).copied().unwrap_or(0)
}

// ── Tokens created "tapped and attacking" choose their defender ──────
//
// CR 508.4b, and the matching rulings on both cards (Geist of Saint Traft
// 2020-08-07, Kessig Cagebreakers 2011-09-22): "You choose which player or
// planeswalker the token is attacking. It doesn't have to be attacking the
// same player or planeswalker [the creature] is attacking." With a single
// opponent and no planeswalkers there is only one legal choice and nothing is
// asked — which is what every pre-planeswalker test of these cards exercises.

fn answer_attack_target(
    state: &mtg_engine::state::GameState,
    chosen: mtg_engine::actions::Target,
    reg: &mtg_engine::cards::CardRegistry,
) -> mtg_engine::state::GameState {
    use mtg_engine::state::{AwaitingAction, ResolutionChoiceKind};
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice {
            choice: ResolutionChoiceKind::ChooseTarget { options, .. }, ..
        }) => assert!(options.contains(&chosen), "{chosen:?} not among {options:?}"),
        other => panic!("expected an attack-target choice, got {other:?}"),
    }
    mtg_engine::engine::submit_action(state, &Action::ResolveChoice {
        choice: mtg_engine::actions::ResolvedChoice::ChosenTarget(Some(chosen)),
    }, reg)
}

/// Geist's Angel may be sent at a planeswalker the defending player controls,
/// and its combat damage then removes loyalty rather than life.
#[test]
fn geists_angel_can_be_sent_at_a_planeswalker() {
    use mtg_engine::actions::Target;
    use mtg_engine::cards::AttackInfo;

    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);

    let geist = named_permanent(&mut state, &reg, "Geist of Saint Traft", P0);
    let liliana = named_permanent(&mut state, &reg, "Liliana of the Veil", P1);
    set_loyalty(&mut state, liliana, 3);
    attacks_unblocked(&mut state, geist, P1);

    let card_id = state.get_object(geist).unwrap().card_id;
    reg.get(card_id).unwrap()
        .on_attacks(&mut state, geist, AttackInfo::new(geist, P1), &[], &reg);

    // The walker makes it a real choice: the player or their planeswalker.
    let state = answer_attack_target(&state, Target::Object(liliana), &reg);
    let mut state = state;

    let angel = find_token_named(&state, "Angel Token").expect("the Angel exists");
    assert_eq!(state.combat.as_ref().and_then(|c| c.attackers.get(&angel).copied()), Some(P1),
        "the Angel still defends against the walker's controller (CR 506.2)");
    assert_eq!(
        state.combat.as_ref().and_then(|c| c.planeswalker_defenders.get(&angel).copied()),
        Some(liliana),
        "and the walker is what it is attacking");

    combat::deal_combat_damage(&mut state, &reg);
    check_state_based_actions(&mut state, &reg);

    assert_eq!(state.get_player(P1).life, 18,
        "only Geist's 2 reached the player; the Angel's 4 went to the walker");
    assert_ne!(state.get_object(liliana).map(|o| o.zone), Some(Zone::Battlefield),
        "3 loyalty - 4 damage: Liliana died to the loyalty SBA");
}

/// Kessig Cagebreakers' ruling says "each token": with two Wolves and a
/// walker on the defending side, the controller is asked once per Wolf and
/// the answers are independent.
#[test]
fn each_kessig_wolf_chooses_its_own_defender() {
    use mtg_engine::actions::Target;
    use mtg_engine::cards::AttackInfo;

    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);

    let cage = named_permanent(&mut state, &reg, "Kessig Cagebreakers", P0);
    let liliana = named_permanent(&mut state, &reg, "Liliana of the Veil", P1);
    set_loyalty(&mut state, liliana, 3);
    for _ in 0..2 {
        let c = ready_creature(&mut state, P0, 2, 2);
        state.move_object(c, Zone::Graveyard, &reg);
    }
    attacks_unblocked(&mut state, cage, P1);

    let card_id = state.get_object(cage).unwrap().card_id;
    reg.get(card_id).unwrap()
        .on_attacks(&mut state, cage, AttackInfo::new(cage, P1), &[], &reg);

    // First Wolf at the walker, second at the player.
    let state = answer_attack_target(&state, Target::Object(liliana), &reg);
    let state = answer_attack_target(&state, Target::Player(P1), &reg);

    assert!(state.awaiting_action.is_none(), "two tokens, two answers, done");
    let combat = state.combat.as_ref().unwrap();
    let wolves: Vec<_> = state.objects.values()
        .filter(|o| o.is_token && o.name == "Wolf Token")
        .map(|o| o.id)
        .collect();
    assert_eq!(wolves.len(), 2);
    assert!(wolves.iter().all(|w| combat.attackers.get(w) == Some(&P1)),
        "both Wolves defend against the walker's controller");
    let at_walker: Vec<_> = wolves.iter()
        .filter(|w| combat.planeswalker_defenders.get(w) == Some(&liliana))
        .collect();
    assert_eq!(at_walker.len(), 1,
        "exactly one Wolf is attacking Liliana; the other attacks the player");
}

/// Trepanation Blade's ruling: "If the equipped creature is attacking a
/// planeswalker, the controller of the planeswalker is the defending player."
/// Its audit recorded this as unreachable while planeswalkers could not be
/// attacked; they can now, and the trigger's `defending_player` — snapshotted
/// at declaration — is the walker's controller, so the mill hits their
/// library.
#[test]
fn trepanation_blade_mills_the_walker_controllers_library() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);

    let blade = named_permanent(&mut state, &reg, "Trepanation Blade", P0);
    let attacker = ready_creature(&mut state, P0, 2, 2);
    state.get_object_mut(blade).unwrap().attached_to = Some(attacker);

    let liliana = named_permanent(&mut state, &reg, "Liliana of the Veil", P1);
    set_loyalty(&mut state, liliana, 3);

    // P1's library: a nonland then a land — the reveal stops after two.
    let bears_id = reg.get_id_by_name("Grizzly Bears").unwrap();
    let forest_id = reg.get_id_by_name("Forest").unwrap();
    let nl = state.create_object(bears_id, P1, Zone::Library, Some(2), Some(2));
    state.get_object_mut(nl).unwrap().name = "Grizzly Bears".into();
    let land = state.create_object(forest_id, P1, Zone::Library, None, None);
    state.get_object_mut(land).unwrap().name = "Forest".into();
    state.get_player_mut(P1).library_order = vec![nl, land];

    // Declare the attack on the walker through the real submit path, so the
    // AttackersDeclared event — and the Blade's trigger — carry what combat
    // recorded rather than a hand-built AttackInfo.
    submit_attack_on_walker(&mut state, attacker, liliana, &reg);
    mtg_engine::triggers::process_triggers(&mut state, &reg);

    assert_eq!(state.get_player(P1).library_order.len(), 0,
        "both cards revealed and milled from the walker's controller's library");
    assert_eq!(state.effective_power(attacker, &reg), Some(4),
        "+1/+0 for each of the two revealed cards");
}

/// "Whenever this creature deals combat damage to a player" is not "…to a
/// player or planeswalker": combat damage to an attacked walker removes
/// loyalty through the object pipeline and no player was dealt anything, so
/// the trigger must not fire. Recorded in the Rakish Heir audit as
/// unreachable while planeswalker combat was unimplemented.
#[test]
fn combat_damage_to_a_walker_is_not_combat_damage_to_a_player() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);

    // Stromkirk Noble's own trigger: a +1/+1 counter when IT connects with a
    // player.
    let noble = named_permanent(&mut state, &reg, "Stromkirk Noble", P0);
    let liliana = named_permanent(&mut state, &reg, "Liliana of the Veil", P1);
    set_loyalty(&mut state, liliana, 3);

    submit_attack_on_walker(&mut state, noble, liliana, &reg);
    combat::deal_combat_damage(&mut state, &reg);
    mtg_engine::triggers::process_triggers(&mut state, &reg);

    assert_eq!(loyalty_of(&state, liliana), 2, "the Noble's 1 damage hit the walker");
    assert_eq!(state.get_player(P1).life, 20, "and no player was dealt anything");
    assert_eq!(
        state.get_object(noble).unwrap()
            .counters.get(&CounterType::PlusOnePlusOne).copied().unwrap_or(0),
        0,
        "so 'deals combat damage to a player' did not trigger");
}

/// CR 510.1b + CR 702.19: trample overflow past a planeswalker's loyalty
/// goes nowhere when the walker has already left — the 2018 removal of the
/// redirect rule means it does NOT fall through to the player. Both the
/// unblocked and the blocked-overflow paths. Kills the mutation-testing
/// survivors that replaced `walker_still_there` guards with `true`.
#[test]
fn trample_overflow_lands_nowhere_when_the_walker_left() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);

    let trampler = ready_creature(&mut state, P0, 6, 6);
    grant_keyword(&mut state, trampler, Keyword::Trample);
    let liliana = named_permanent(&mut state, &reg, "Liliana of the Veil", P1);
    set_loyalty(&mut state, liliana, 3);

    submit_attack_on_walker(&mut state, trampler, liliana, &reg);
    state.move_object(liliana, Zone::Graveyard, &reg);
    combat::deal_combat_damage(&mut state, &reg);

    assert_eq!(state.get_player(P1).life, 20,
        "unblocked damage at a departed walker is simply not dealt");
}

/// The blocked variant of the same rule: lethal to the blocker, and the
/// trample overflow that would have hit the walker lands nowhere.
#[test]
fn blocked_trample_overflow_lands_nowhere_when_the_walker_left() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);

    let trampler = ready_creature(&mut state, P0, 6, 6);
    grant_keyword(&mut state, trampler, Keyword::Trample);
    let liliana = named_permanent(&mut state, &reg, "Liliana of the Veil", P1);
    set_loyalty(&mut state, liliana, 3);

    submit_attack_on_walker(&mut state, trampler, liliana, &reg);
    let blocker = ready_creature(&mut state, P1, 1, 1);
    combat::declare_blockers(&mut state, &[(blocker, trampler)]);

    state.move_object(liliana, Zone::Graveyard, &reg);
    combat::deal_combat_damage(&mut state, &reg);
    mtg_engine::sba::check_state_based_actions(&mut state, &reg);

    assert_eq!(state.get_object(blocker).unwrap().zone, Zone::Graveyard,
        "the blocker still takes its lethal share");
    assert_eq!(state.get_player(P1).life, 20,
        "and the overflow at the departed walker is not dealt");
}

/// CR 508.1b: one declaration can send some creatures at the defending
/// player and another at that player's planeswalker; the walker entry must
/// not be dropped just because other attackers exist. (The submit path
/// drops a walker entry whose attacker is *already attacking the player* —
/// that dedup must compare against the entry's own attacker, not "anyone".)
#[test]
fn attacking_a_walker_alongside_attacks_on_the_player() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);
    let at_player = ready_creature(&mut state, P0, 2, 2);
    let at_walker = ready_creature(&mut state, P0, 2, 2);
    let liliana = named_permanent(&mut state, &reg, "Liliana of the Veil", P1);
    set_loyalty(&mut state, liliana, 3);

    state.awaiting_action = Some(mtg_engine::state::AwaitingAction::DeclareAttackers);
    state = mtg_engine::engine::submit_action(
        &state,
        &Action::DeclareAttackers {
            attackers: vec![(at_player, P1)],
            planeswalker_attacks: vec![(at_walker, liliana)],
        },
        &reg,
    );

    let combat = state.combat.as_ref().expect("combat is under way");
    assert!(combat.attackers.contains_key(&at_player),
        "the attack on the player was declared");
    assert_eq!(combat.planeswalker_defenders.get(&at_walker), Some(&liliana),
        "the walker attack survives alongside attacks on the player");
}
