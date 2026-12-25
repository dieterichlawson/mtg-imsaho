//! The random seat rolls a DECISION, then a way of taking it (#472), on real
//! boards the engine enumerates. These cases hold its grouping key to the
//! rules' idea of one decision where the engine emits one entry per slot or
//! per copy.

#[path = "../../mtg-engine/tests/common/mod.rs"]
#[allow(dead_code, unused_imports)]
mod common;

use common::*;
use mtg_engine::actions::Action;
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine::legal_actions;
use mtg_engine::types::*;
use mtg_engine::view::GameView;
use mtg_player::random::RandomPlayer;
use mtg_player::Player;
use std::collections::BTreeMap;

const DRAWS: usize = 6000;

fn main_phase() -> (GameState, CardRegistry) {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    state.turn_number = 3;
    state.priority_player = Some(P0);
    (state, reg)
}

/// The share of draws each label takes.
fn shares(state: &GameState, reg: &CardRegistry, label: impl Fn(&Action) -> String) -> BTreeMap<String, f64> {
    let legal = legal_actions(state, reg);
    let view = GameView::for_player(state, P0, reg);
    let mut seat = RandomPlayer::with_seed("r", 42);
    let mut out: BTreeMap<String, usize> = BTreeMap::new();
    for _ in 0..DRAWS {
        *out.entry(label(&seat.choose_action(&view, &legal))).or_insert(0) += 1;
    }
    out.into_iter().map(|(k, v)| (k, v as f64 / DRAWS as f64)).collect()
}

fn about(share: f64, expected: f64) -> bool {
    (share - expected).abs() < 0.05
}

/// Issue #664: a loyalty ability is one decision whatever it targets (CR
/// 606.3, 602.2b). The engine emits one `ActivateLoyaltyAbility` per
/// target, and keyed on the entry Garruk Relentless's fight took 80% of
/// the draws on an eight-creature board against his Wolf's 10%.
#[test]
fn a_loyalty_ability_is_one_decision_however_many_targets_it_has() {
    let (mut state, reg) = main_phase();
    let garruk = named_permanent(&mut state, &reg, "Garruk Relentless", P0);
    for _ in 0..4 { named_permanent(&mut state, &reg, "Grizzly Bears", P0); }
    for _ in 0..4 { named_permanent(&mut state, &reg, "Grizzly Bears", P1); }
    let s = shares(&state, &reg, |a| match a {
        Action::PassPriority => "pass".into(),
        Action::ActivateLoyaltyAbility { object_id, ability_index, .. } if *object_id == garruk =>
            format!("ability {ability_index}"),
        Action::Concede => "concede".into(),
        other => format!("other {other:?}"),
    });
    assert_eq!(s.len(), 3, "pass and Garruk's two abilities, nothing else: {s:?}");
    for (k, v) in &s {
        assert!(about(*v, 1.0 / 3.0), "{k} is one of three decisions, not {v:.3}: {s:?}");
    }
}

/// Issue #667: which copy of a card in hand is cast is not a decision. The
/// engine already offers an untargeted spell once however many copies are
/// held; a targeted one is offered per copy and per target, and keyed on
/// the object three Lightning Bolts took 60% of draws against three
/// Kalonian Tuskers' 20%.
#[test]
fn copies_of_a_targeted_spell_in_hand_are_one_decision() {
    let (mut state, reg) = main_phase();
    for _ in 0..3 { castable_spell(&mut state, &reg, "Lightning Bolt", P0); }
    for _ in 0..3 { castable_spell(&mut state, &reg, "Kalonian Tusker", P0); }
    let s = shares(&state, &reg, |a| match a {
        Action::PassPriority => "pass".into(),
        Action::CastSpell { object_id, .. } => format!("cast {}", state.get_object(*object_id).unwrap().name),
        Action::Concede => "concede".into(),
        other => format!("other {other:?}"),
    });
    assert_eq!(s.len(), 3, "{s:?}");
    for (k, v) in &s {
        assert!(about(*v, 1.0 / 3.0), "{k} is one of three decisions, not {v:.3}: {s:?}");
    }
}

/// Issue #665: every interactive seat answers an ordering prompt with the
/// whole order (`ChosenOrder`, #325), and the engine runs that answer
/// through arms of its own. The random seat answered only from
/// `legal.actions`, which enumerates "this one next", so no fuzz game
/// reached the whole-order path. It now rolls both shapes, and the order
/// it sends is one the engine accepts (CR 603.3b).
#[test]
fn an_ordering_prompt_is_sometimes_answered_with_the_whole_order() {
    use mtg_engine::actions::ResolvedChoice;
    use mtg_engine::engine::submit_action;
    use mtg_engine::state::ResolutionChoiceKind;
    let (mut state, reg) = main_phase();
    for _ in 0..4 {
        named_permanent(&mut state, &reg, "Unruly Mob", P0);
    }
    let victim = ready_creature(&mut state, P0, 1, 1);
    kill_by_damage(&mut state, &reg, victim);
    mtg_engine::triggers::collect_triggers(&mut state, &reg);
    let legal = legal_actions(&state, &reg);
    let Some(ResolutionChoiceKind::ChooseTriggerOrder { details, .. }) = legal.resolution_prompt.clone()
    else { panic!("four triggers of one death are ordered: {:?}", legal.resolution_prompt) };
    assert_eq!(details.len(), 4);

    let view = GameView::for_player(&state, P0, &reg);
    let mut seat = RandomPlayer::with_seed("r", 1);
    let (mut one, mut whole) = (0, 0);
    for _ in 0..400 {
        let answer = seat.choose_action(&view, &legal);
        match &answer {
            Action::ResolveChoice { choice: ResolvedChoice::ChosenIndex(..) } => one += 1,
            Action::ResolveChoice { choice: ResolvedChoice::ChosenOrder(order) } => {
                whole += 1;
                let after = submit_action(&state, &answer, &reg);
                let put: Vec<_> = after.stack.iter()
                    .filter_map(|e| e.as_trigger().map(mtg_engine::triggers::PendingTrigger::source_object)).collect();
                let expected: Vec<_> = order.iter().map(|&i| details[i].source).collect();
                assert_eq!(put, expected, "the engine took the order {order:?} as sent");
            }
            other => panic!("an ordering answer, not {other:?}"),
        }
    }
    assert!(one > 100 && whole > 100,
        "both answer shapes are rolled: {one} one-at-a-time, {whole} whole orders");
}

/// Issue #666: a modal set's count is its mode, and each mode names from its
/// own candidates. Rolling a count over the union, the seat drew a legal
/// two-Zombie pair for Ghoulcaller's Chant 1 time in 28 and nearly half its
/// answers were refused. It now rolls the mode and names from that mode's
/// list, so every answer it gives is a cast.
#[test]
fn a_modal_set_is_answered_one_mode_at_a_time() {
    use mtg_engine::actions::ResolvedChoice;
    use mtg_engine::engine::submit_action;
    let (mut state, reg) = main_phase();
    named_card_in_graveyard(&mut state, &reg, "Diregraf Ghoul", P0);
    named_card_in_graveyard(&mut state, &reg, "Walking Corpse", P0);
    for _ in 0..6 { named_card_in_graveyard(&mut state, &reg, "Grizzly Bears", P0); }
    let chant = castable_spell(&mut state, &reg, "Ghoulcaller's Chant", P0);
    let asked = submit_action(&state, &cast_action(chant, vec![]), &reg);
    let legal = legal_actions(&asked, &reg);
    let view = GameView::for_player(&asked, P0, &reg);
    let mut seat = RandomPlayer::with_seed("r", 42);
    let mut modes: BTreeMap<String, usize> = BTreeMap::new();
    for _ in 0..600 {
        let answer = seat.choose_action(&view, &legal);
        if matches!(answer, Action::ResolveChoice { choice: ResolvedChoice::CancelCast }) {
            continue;
        }
        let after = submit_action(&asked, &answer, &reg);
        let key = match after.get_object(chant) {
            Some(o) if o.zone == Zone::Stack => format!("mode {:?}", o.chosen_mode),
            _ => format!("refused {answer:?}"),
        };
        *modes.entry(key).or_insert(0) += 1;
    }
    assert!(modes.keys().all(|k| k.starts_with("mode")), "every answer is a cast: {modes:?}");
    let two = modes.get("mode Some(1)").copied().unwrap_or(0);
    assert!(two > 150, "mode two is one of two modes, not a 1-in-28 accident: {modes:?}");
}

/// Issue #637: dividing combat damage among blockers (CR 510.1c) is rolled
/// over the whole range, from none of it to all, not answered with the
/// minimum or with lethal, the division the engine makes without asking.
/// A seat that took either would never reach a blocker short of lethal
/// damage beside one that has it, nor an over-assignment.
#[test]
fn a_combat_damage_division_is_rolled_over_its_whole_range() {
    use mtg_engine::engine::submit_action;
    let reg = registry();
    let mut state = game_at_step(Step::DeclareBlockers, P0);
    let attacker = ready_creature(&mut state, P0, 6, 6);
    let first = ready_creature(&mut state, P1, 1, 2);
    let second = ready_creature(&mut state, P1, 1, 2);
    submit_declare_attackers(&mut state, &[(attacker, P1)], &reg);
    submit_declare_blockers(&mut state, P1, &[(first, attacker), (second, attacker)], &reg);
    state.priority_player = None;
    mtg_engine::engine::advance_step(&mut state, &reg);
    let legal = legal_actions(&state, &reg);
    let Some(mtg_engine::state::ResolutionChoiceKind::AssignCombatDamage { min, max, .. }) = legal.resolution_prompt
    else { panic!("the damage step asks for the division: {:?}", legal.resolution_prompt) };
    assert_eq!((min, max), (0, 6));

    let view = GameView::for_player(&state, P0, &reg);
    let mut seat = RandomPlayer::with_seed("r", 3);
    let mut seen = std::collections::BTreeMap::<u32, usize>::new();
    for _ in 0..2000 {
        let answer = seat.choose_action(&view, &legal);
        let after = submit_action(&state, &answer, &reg);
        assert!(after.awaiting_action.is_none(), "the engine took {answer:?}: {:?}", after.awaiting_action);
        let (on_first, on_second) = (after.get_object(first).unwrap().damage_marked, after.get_object(second).unwrap().damage_marked);
        assert_eq!(on_first + on_second, 6, "all of it is assigned");
        *seen.entry(on_first).or_default() += 1;
    }
    assert_eq!(seen.keys().copied().collect::<Vec<_>>(), (0..=6).collect::<Vec<_>>(),
        "every amount from none to all of it is reached: {seen:?}");
    for (amount, n) in &seen {
        assert!(about(*n as f64 / 2000.0, 1.0 / 7.0), "{amount} is one of seven amounts, drawn {n}/2000: {seen:?}");
    }
}

/// Issue #670: Skirsdag High Priest's "tap two untapped creatures you
/// control" is asked as one set. The seat activates it as one decision,
/// answers with a random pair the engine takes — not always the same two —
/// and now and then backs out, which is an engine path of its own.
#[test]
fn a_tap_creatures_cost_is_answered_with_a_random_pair_or_backed_out_of() {
    use mtg_engine::engine::submit_action;
    let (mut state, reg) = main_phase();
    let priest = named_permanent(&mut state, &reg, "Skirsdag High Priest", P0);
    let others: Vec<_> = (0..4).map(|_| named_permanent(&mut state, &reg, "Grizzly Bears", P0)).collect();
    state.creature_died_this_turn = true;

    let offers: Vec<Action> = legal_actions(&state, &reg).actions.into_iter()
        .filter(|a| matches!(a, Action::ActivateAbility { object_id, .. } if *object_id == priest))
        .collect();
    assert_eq!(offers.len(), 1, "one decision, not one per pair");
    let asked = submit_action(&state, &offers[0], &reg);
    let legal = legal_actions(&asked, &reg);
    assert!(matches!(legal.resolution_prompt,
        Some(mtg_engine::state::ResolutionChoiceKind::ChooseObjectSet { .. })), "{:?}", legal.resolution_prompt);

    let view = GameView::for_player(&asked, P0, &reg);
    let mut seat = RandomPlayer::with_seed("r", 9);
    let (mut paid, mut cancelled) = (0, 0);
    let mut pairs = std::collections::BTreeSet::new();
    for _ in 0..300 {
        let answer = seat.choose_action(&view, &legal);
        let after = submit_action(&asked, &answer, &reg);
        assert!(after.awaiting_action.is_none(), "the engine took {answer:?}");
        if after.stack.is_empty() {
            cancelled += 1;
            assert!(!after.get_object(priest).unwrap().tapped, "a cancel pays nothing");
        } else {
            paid += 1;
            let tapped: Vec<_> = others.iter().copied().filter(|&o| after.get_object(o).unwrap().tapped).collect();
            assert_eq!(tapped.len(), 2);
            pairs.insert(tapped);
        }
    }
    assert!(paid > 200 && cancelled > 0, "paid {paid}, cancelled {cancelled}");
    assert_eq!(pairs.len(), 6, "every pair of the four is reached: {pairs:?}");
}

/// Issue #784: the CR 616.1 damage-effect choice was asked in no game of a
/// 12,103-game campaign, because no fuzz deck held both halves of the one
/// pairing in the pool that raises it — Inquisitor's Flail and Undead
/// Alchemist, now together in decks/coverage/wu-coverage.txt. With the two
/// on the board and the mana to equip, random seats on both sides play
/// their way into the question (equip, attack, no block) and the defender
/// answers it both ways.
#[test]
fn random_seats_equip_a_flail_onto_an_alchemist_and_reach_the_damage_effect_choice() {
    use mtg_engine::state::{AwaitingAction, ResolutionChoiceKind};
    let (mut start, reg) = main_phase();
    named_permanent(&mut start, &reg, "Undead Alchemist", P0);
    named_permanent(&mut start, &reg, "Inquisitor's Flail", P0);
    named_permanent(&mut start, &reg, "Island", P0);
    named_permanent(&mut start, &reg, "Island", P0);
    for _ in 0..20 {
        let id = start.create_object(mtg_engine::ids::CardId(9999), P1, Zone::Library, None, None);
        start.get_player_mut(P1).library_order.push(id);
    }

    let mut asked = 0;
    let mut answers = std::collections::BTreeSet::new();
    for seed in 0..300u64 {
        let mut seats = [RandomPlayer::with_seed("p0", seed), RandomPlayer::with_seed("p1", seed + 1000)];
        let mut state = start.clone();
        mtg_engine::engine::run_game_loop(&mut state, &reg, |gs, who, legal| {
            // This turn's combat is the one in question; the game ends after it.
            if gs.turn_number > 3 { return Action::Concede; }
            let seat = &mut seats[who.0 as usize];
            if let Some(prompt) = &legal.combat_prompt { return seat.choose_combat(prompt); }
            let action = seat.choose_action(&GameView::for_player(gs, who, &reg), legal);
            if let Some(AwaitingAction::ResolutionChoice {
                choice: ResolutionChoiceKind::ChooseDamageEffect { .. }, .. }) = &gs.awaiting_action
            {
                assert_eq!(who, P1, "the damaged player chooses (CR 616.1)");
                if let Action::ResolveChoice { choice: mtg_engine::actions::ResolvedChoice::ChosenIndex(i, _) } = &action {
                    answers.insert(*i);
                }
                asked += 1;
            }
            action
        });
    }
    assert!(asked >= 5, "the choice is reached under random play: {asked} of 300 games");
    assert_eq!(answers.len(), 2, "and answered both ways: {answers:?}");
}

/// Issue #844: a seat put back where `rng_state` said it was draws what
/// the original draws next — the save carries this, so a resumed random
/// seat continues the saved game instead of restarting its stream. And a
/// seat seeded with N still draws what `StdRng` seeded with N drew, so a
/// seed plays the game it always played.
#[test]
fn a_restored_seat_draws_what_the_original_draws_next() {
    let (mut state, reg) = main_phase();
    for _ in 0..4 { named_permanent(&mut state, &reg, "Grizzly Bears", P1); }
    named_permanent(&mut state, &reg, "Garruk Relentless", P0);
    let legal = legal_actions(&state, &reg);
    let view = GameView::for_player(&state, P0, &reg);
    let mut seat = RandomPlayer::with_seed("r", 7);
    for _ in 0..37 { seat.choose_action(&view, &legal); }
    let mut resumed = RandomPlayer::with_seed("r", 999);
    resumed.restore_rng(&seat.rng_state()).expect("a state the seat wrote reads back");
    let next = |p: &mut RandomPlayer| (0..50).map(|_| format!("{:?}", p.choose_action(&view, &legal))).collect::<Vec<_>>();
    assert_eq!(next(&mut resumed), next(&mut seat), "the restored seat went elsewhere");
    assert!(resumed.restore_rng("not a state").is_err());

    use rand::{RngCore, SeedableRng};
    let mut std = rand::rngs::StdRng::seed_from_u64(7);
    let mut chacha = rand_chacha::ChaCha12Rng::seed_from_u64(7);
    assert_eq!((0..8).map(|_| std.next_u64()).collect::<Vec<_>>(),
               (0..8).map(|_| chacha.next_u64()).collect::<Vec<_>>(),
               "the seat's generator is StdRng's, seeded alike");
}

/// An attacker nobody can block, before a wide board: Vampire Interloper
/// flies, and none of the defending seat's Zombies does. A declaration with
/// one block that is not allowed is refused whole and asked for again (CR
/// 509.1), so a seat that rolled for each Zombie whether to try had 7.5% of
/// them try, and from forty on hardly a declaration was allowed: a harness
/// stops a game a hundred answers have not moved, and stopped this one.
///
/// Played through the engine's loop, at each size of board: the seat's
/// declaration is taken after a few tries at the most, and some of them are
/// refused, since the refusal is this seat's to try.
#[test]
fn a_wide_board_that_cannot_block_a_flier_does_not_stall_the_game() {
    use mtg_engine::engine::resume_game_loop;
    use mtg_engine::state::AwaitingAction;
    use mtg_player::watchdog::ProgressWatchdog;

    for zombies in [80, 20, 1] {
        let (mut start, reg) = main_phase();
        start.step = Step::DeclareAttackers;
        start.priority_player = None;
        let flier = named_permanent(&mut start, &reg, "Vampire Interloper", P0);
        for _ in 0..zombies { ready_creature(&mut start, P1, 2, 2); }
        start.awaiting_action = Some(AwaitingAction::DeclareAttackers);
        let (mut asked, mut refused, games) = (0, 0, 60);
        for seed in 0..games {
            let mut state = start.clone();
            let mut seat = RandomPlayer::with_seed("p1", seed);
            let mut watchdog = ProgressWatchdog::new();
            let mut tries = 0;
            resume_game_loop(&mut state, &reg, |gs, who, legal| {
                assert!(!watchdog.observe(gs), "{zombies} Zombies, seed {seed}: the game stands still");
                match &gs.awaiting_action {
                    Some(AwaitingAction::DeclareAttackers) =>
                        Action::DeclareAttackers { attackers: vec![(flier, P1)], planeswalker_attacks: vec![] },
                    Some(AwaitingAction::DeclareBlockers { .. }) => {
                        assert_eq!(who, P1);
                        tries += 1;
                        seat.choose_combat(legal.combat_prompt.as_ref().expect("blocks to declare"))
                    }
                    _ if tries == 0 => Action::PassPriority,
                    _ => Action::AbandonGame,
                }
            });
            assert!(tries > 0, "the seat was asked");
            asked += tries;
            refused += tries - 1;
        }
        assert!(refused > 0, "{zombies} Zombies: a block that is not allowed is tried in some of {games} games");
        assert!(asked < games * 3 / 2, "{zombies} Zombies: {asked} declarations asked for in {games} games");
    }
}

/// A declaration of blockers the rules refuse is refused whole and asked
/// for again (CR 509.1), and a harness stops a game whose last 100
/// decisions changed nothing. So how often the seat has one refused does
/// not grow with its board: 80 Walking Corpses facing a Chapel Geist, which
/// flies, beside a Grizzly Bears used to name the Geist with one Corpse in
/// 13, and so in nearly every declaration, a hundred times over.
#[test]
fn a_random_seat_with_a_wide_board_gets_its_blocks_declared() {
    use mtg_player::watchdog::ProgressWatchdog;
    let reg = registry();
    let mut refused = 0;
    for (wide, seed) in [1, 20, 80].into_iter().flat_map(|n| (0..30u64).map(move |s| (n, s))) {
        let mut state = game_at_step(Step::DeclareAttackers, P0);
        state.turn_number = 3;
        state.awaiting_action = Some(mtg_engine::state::AwaitingAction::DeclareAttackers);
        let attackers = [named_permanent(&mut state, &reg, "Chapel Geist", P0), named_permanent(&mut state, &reg, "Grizzly Bears", P0)];
        for _ in 0..wide { named_permanent(&mut state, &reg, "Walking Corpse", P1); }
        let (mut seat, mut watchdog) = (RandomPlayer::with_seed("r", seed), ProgressWatchdog::new());
        let (mut asked, mut allowed) = (0, false);
        mtg_engine::engine::resume_game_loop(&mut state, &reg, |gs, who, legal| {
            assert!(!watchdog.observe(gs), "{wide} Corpses, seed {seed}: stopped after {asked} declarations, none allowed");
            match &legal.combat_prompt {
                _ if allowed => Action::AbandonGame,
                Some(mtg_engine::actions::CombatPrompt::ChooseAttackers { .. }) => Action::DeclareAttackers {
                    attackers: attackers.map(|a| (a, P1)).to_vec(), planeswalker_attacks: vec![] },
                Some(prompt) => {
                    assert_eq!(who, P1);
                    asked += 1;
                    let declared = seat.choose_combat(prompt);
                    allowed = prompt.accepts(&declared);
                    declared
                }
                None => Action::PassPriority,
            }
        });
        assert!(allowed, "{wide} Corpses, seed {seed}: {asked} declarations");
        refused += asked - 1;
    }
    println!("{refused} declarations refused on the way to 90 allowed");
    assert!(refused > 0, "and the engine's refusal of one is still played");
    assert!(refused < 45, "{refused} declarations refused on the way to 90 allowed");
}
