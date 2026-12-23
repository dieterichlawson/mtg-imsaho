//! CR 510.1c: a creature blocked by two or more "assigns its combat damage
//! to those creatures divided as its controller chooses among them" (issues
//! #637, #982). Any amounts will do, lethal or not, and no blocker comes
//! before another; only trample asks for lethal damage, to every blocker,
//! before any goes past them (CR 702.19b). The engine used to make the
//! division itself, and then to hold the player to an order of the blockers
//! that the rules no longer have.

mod common;

use common::*;
use mtg_engine::actions::{Action, ResolvedChoice};
use mtg_engine::cards::CardRegistry;
use mtg_engine::combat::{default_assignment, divide_combat_damage};
use mtg_engine::ids::{ObjectId, PlayerId};
use mtg_engine::state::{AwaitingAction, GameState, ResolutionChoiceKind};
use mtg_engine::types::*;

/// The open division prompt's (min, max, lethal).
fn bounds(state: &GameState) -> Option<(u32, u32, u32)> {
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice {
            choice: ResolutionChoiceKind::AssignCombatDamage { min, max, lethal, .. }, ..
        }) => Some((*min, *max, *lethal)),
        _ => None,
    }
}

/// The open division prompt: (player, blocker, min, max, options, first-strike step).
fn division_prompt(state: &GameState) -> Option<(PlayerId, ObjectId, u32, u32, Vec<String>, bool)> {
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice {
            player,
            choice: ResolutionChoiceKind::AssignCombatDamage { blocker, min, max, options, first_strike_only, .. },
            ..
        }) => Some((*player, *blocker, *min, *max, options.clone(), *first_strike_only)),
        _ => None,
    }
}

/// Answer the open division prompt by assigning `amount`.
fn assign(state: &GameState, amount: u32, registry: &CardRegistry) -> GameState {
    let (_, _, min, _, options, _) = division_prompt(state).expect("a division prompt is open");
    let index = (amount - min) as usize;
    mtg_engine::engine::submit_action(state, &Action::ResolveChoice {
        choice: ResolvedChoice::ChosenIndex(index, options[index].clone()),
    }, registry)
}

/// A P0 attacker of `power` blocked by P1 creatures of `toughnesses`, as
/// the declare blockers step ends.
fn blocked(power: i32, toughnesses: &[i32], keywords: &[Keyword], registry: &CardRegistry)
    -> (GameState, ObjectId, Vec<ObjectId>)
{
    let mut state = game_at_step(Step::DeclareBlockers, P0);
    let attacker = ready_creature(&mut state, P0, power, power);
    state.get_object_mut(attacker).unwrap().keywords.extend_from_slice(keywords);
    let blockers: Vec<ObjectId> = toughnesses.iter()
        .map(|&t| ready_creature(&mut state, P1, 1, t))
        .collect();
    submit_declare_attackers(&mut state, &[(attacker, P1)], registry);
    let blocks: Vec<(ObjectId, ObjectId)> = blockers.iter().map(|&b| (b, attacker)).collect();
    submit_declare_blockers(&mut state, P1, &blocks, registry);
    assert!(state.awaiting_action.is_none(), "nothing is asked of a declared block: {:?}", state.awaiting_action);
    state.priority_player = None;
    (state, attacker, blockers)
}

fn enter_damage_step(state: &mut GameState, registry: &CardRegistry) {
    mtg_engine::engine::advance_step(state, registry);
    assert_eq!(state.step, Step::CombatDamage);
}

/// The invariant checker has nothing to say about the combat or the
/// division. (The anonymous test creatures draw complaints of their own,
/// and state-based actions are the game loop's to run, not the answer's.)
fn assert_combat_settled(state: &GameState, registry: &CardRegistry) {
    let complaints: Vec<String> = mtg_engine::invariants::check_settled(state, registry).into_iter()
        .filter(|c| c.contains("division") || c.contains("combat") || c.contains("queued"))
        .collect();
    assert!(complaints.is_empty(), "{complaints:?}");
}

fn marked(state: &GameState, id: ObjectId) -> u32 {
    state.get_object(id).map_or(0, |o| o.damage_marked)
}

/// Two or more blockers on one attacker are no question as they are
/// declared: the next thing that happens is the active player getting
/// priority (CR 509.2). The rules once had the attacking player announce an
/// order for the blockers there.
#[test]
fn a_double_block_asks_nothing_before_damage() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareBlockers, P0);
    let attacker = ready_creature(&mut state, P0, 3, 3);
    let blockers = [ready_creature(&mut state, P1, 1, 1), ready_creature(&mut state, P1, 3, 3)];
    submit_declare_attackers(&mut state, &[(attacker, P1)], &reg);
    submit_declare_blockers(&mut state, P1, &[(blockers[0], attacker), (blockers[1], attacker)], &reg);
    assert!(state.awaiting_action.is_none(), "{:?}", state.awaiting_action);
    assert_eq!(state.priority_player, Some(P0));
}

/// A 5-power attacker double-blocked by two 2-toughness creatures: its 5
/// damage is the attacking player's to divide between them in each of the
/// six ways there are (CR 510.1c), asked as how much goes to the first.
#[test]
fn damage_over_two_blockers_is_divided_as_the_attacking_player_chooses() {
    let reg = registry();
    let (mut asked, _, blockers) = blocked(5, &[2, 2], &[], &reg);
    enter_damage_step(&mut asked, &reg);

    let (player, blocker, min, max, options, first_strike) = division_prompt(&asked)
        .expect("the combat damage step asks how to divide the damage");
    assert_eq!(player, P0, "the attacking player divides the damage (CR 510.1c)");
    assert_eq!(blocker, blockers[0]);
    assert_eq!((min, max), (0, 5), "from none of it to all of it");
    assert_eq!(bounds(&asked), Some((0, 5, 2)), "2 is lethal");
    assert_eq!(options.len(), 6);
    assert!(!first_strike);
    assert_combat_settled(&asked, &reg);
    assert_eq!(marked(&asked, blockers[0]), 0, "nothing is dealt while the division is open");

    for first in 0..=5 {
        let state = assign(&asked, first, &reg);
        assert!(division_prompt(&state).is_none(), "the last blocker without trample takes the rest");
        assert_eq!((marked(&state, blockers[0]), marked(&state, blockers[1])), (first, 5 - first));
        assert!(state.game_log.iter().any(|e| e.message.contains(&format!("assigned {first} of"))),
            "the division is logged");
        assert_eq!(state.players[1].life, 20, "none of it goes past the blockers without trample");
        assert_combat_settled(&state, &reg);
    }
}

/// Damage short of lethal to any blocker is divided too: 3 power over a
/// 5-toughness creature and a 1-toughness one may all be spent on either,
/// or be split without killing the larger.
#[test]
fn a_blocker_may_be_assigned_less_than_lethal_and_the_next_still_some() {
    let reg = registry();
    let (mut asked, _, blockers) = blocked(3, &[5, 1], &[], &reg);
    enter_damage_step(&mut asked, &reg);
    assert_eq!(bounds(&asked), Some((0, 3, 5)), "lethal may be more than there is");
    for first in 0..=3 {
        let state = assign(&asked, first, &reg);
        assert_eq!((marked(&state, blockers[0]), marked(&state, blockers[1])), (first, 3 - first));
    }
}

/// Three blockers are two questions, each of what is left, and the last
/// takes the rest.
#[test]
fn each_blocker_but_the_last_is_asked_about() {
    let reg = registry();
    let (mut state, _, blockers) = blocked(6, &[2, 3, 4], &[], &reg);
    enter_damage_step(&mut state, &reg);
    assert_eq!(bounds(&state), Some((0, 6, 2)));
    let state = assign(&state, 1, &reg);
    assert_eq!(division_prompt(&state).expect("the second blocker").1, blockers[1]);
    assert_eq!(bounds(&state), Some((0, 5, 3)));
    assert_combat_settled(&state, &reg);
    let state = assign(&state, 0, &reg);
    assert!(division_prompt(&state).is_none());
    assert_eq!(blockers.iter().map(|&b| marked(&state, b)).collect::<Vec<_>>(), [1, 0, 5]);
    // With all of it on the first there is nothing left to ask about.
    let (mut state, _, blockers) = blocked(6, &[2, 3, 4], &[], &reg);
    enter_damage_step(&mut state, &reg);
    let state = assign(&state, 6, &reg);
    assert!(division_prompt(&state).is_none());
    assert_eq!(blockers.iter().map(|&b| marked(&state, b)).collect::<Vec<_>>(), [6, 0, 0]);
}

/// The amount a seat assigns when it takes the ordinary play is the one
/// the engine gives a blocker nobody is asked about: lethal, or all that is
/// left where that is less, or the least a trampler's last blocker may be
/// assigned. A prompt saved before it said what is lethal had that as its
/// least.
#[test]
fn the_default_is_lethal_or_the_nearest_to_it() {
    let reg = registry();
    let (mut state, _, blockers) = blocked(5, &[2, 2], &[], &reg);
    enter_damage_step(&mut state, &reg);
    let (min, max, lethal) = bounds(&state).expect("asked");
    assert_eq!(default_assignment(min, max, lethal), 2);
    let unasked = divide_combat_damage(5, &[(blockers[0], 2), (blockers[1], 2)], false, &[]);
    assert_eq!(unasked.to_blockers, [(blockers[0], 2), (blockers[1], 3)]);
    assert_eq!(default_assignment(0, 3, 5), 3, "all that is left");
    assert_eq!(default_assignment(0, 3, 0), 0, "lethal damage is marked already");
    assert_eq!(default_assignment(2, 5, 2), 2, "a trampler's last blocker");
    assert_eq!(default_assignment(2, 5, 0), 2, "a prompt from an older save");
}

/// No choice, no question: a lone blocker without trample takes everything
/// (CR 510.1c), and a creature with no power assigns nothing (CR 510.1a).
#[test]
fn no_choice_is_no_question() {
    let reg = registry();
    let (mut state, _, blockers) = blocked(5, &[2], &[], &reg);
    enter_damage_step(&mut state, &reg);
    assert!(division_prompt(&state).is_none(), "a lone blocker without trample is no choice");
    assert_eq!(marked(&state, blockers[0]), 5);

    let (mut state, _, blockers) = blocked(0, &[2, 2], &[Keyword::Trample], &reg);
    enter_damage_step(&mut state, &reg);
    assert!(division_prompt(&state).is_none(), "nothing to divide");
    assert_eq!((marked(&state, blockers[0]), marked(&state, blockers[1])), (0, 0));
}

/// An amount recorded outside what the rules allow, as only a save could
/// hold, is brought to the nearest they do: no blocker is assigned more
/// than is left, and a trampler sends nothing past a last blocker short of
/// lethal damage because it was said to be assigned less.
#[test]
fn a_recorded_amount_the_rules_forbid_is_brought_within_them() {
    let (a, b) = (ObjectId(1), ObjectId(2));
    let past = divide_combat_damage(6, &[(a, 2), (b, 2)], true, &[(a, 3), (b, 1)]);
    assert_eq!((past.to_blockers, past.overflow, past.open), (vec![(a, 3), (b, 2)], 1, None));
    let over = divide_combat_damage(6, &[(a, 2), (b, 2)], true, &[(a, 9)]);
    assert_eq!((over.to_blockers, over.overflow, over.open), (vec![(a, 6), (b, 0)], 0, None));
}

/// Each attacker's damage is asked about before any is dealt: the player
/// announces how all their attackers assign theirs (CR 510.1), and it is
/// dealt at the same time (CR 510.2).
#[test]
fn every_attackers_division_is_asked_before_any_damage_is_dealt() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareBlockers, P0);
    let attackers = [ready_creature(&mut state, P0, 2, 9), ready_creature(&mut state, P0, 3, 9)];
    let blockers: Vec<ObjectId> = (0..4).map(|_| ready_creature(&mut state, P1, 1, 9)).collect();
    submit_declare_attackers(&mut state, &[(attackers[0], P1), (attackers[1], P1)], &reg);
    submit_declare_blockers(&mut state, P1, &[(blockers[0], attackers[0]), (blockers[2], attackers[1]),
        (blockers[1], attackers[0]), (blockers[3], attackers[1])], &reg);
    state.priority_player = None;
    enter_damage_step(&mut state, &reg);
    assert_eq!((division_prompt(&state).expect("the first attacker's").1, bounds(&state)), (blockers[0], Some((0, 2, 9))));
    let state = assign(&state, 1, &reg);
    assert_eq!((division_prompt(&state).expect("the second attacker's").1, bounds(&state)), (blockers[2], Some((0, 3, 9))));
    assert!(attackers.iter().chain(&blockers).all(|&c| marked(&state, c) == 0), "nothing dealt yet");
    let state = assign(&state, 0, &reg);
    assert_eq!(blockers.iter().map(|&b| marked(&state, b)).collect::<Vec<_>>(), [1, 1, 0, 3]);
    assert_eq!(attackers.map(|a| marked(&state, a)), [2, 2], "each blocker's 1, at the same time");
}

/// A blocker that leaves combat before damage is assigned none of it (CR
/// 510.1c: the creatures blocking it), and the one left takes it all,
/// without a question.
#[test]
fn a_blocker_that_leaves_combat_is_not_asked_about() {
    let reg = registry();
    let (mut state, _, blockers) = blocked(4, &[1, 3], &[], &reg);
    state.move_object(blockers[0], Zone::Graveyard, &reg);
    enter_damage_step(&mut state, &reg);
    assert!(division_prompt(&state).is_none());
    assert_eq!(marked(&state, blockers[1]), 4);
}

/// CR 702.19b over two blockers: once each has been assigned lethal damage
/// the rest may go to the player, to the last of them or some to each; with
/// either short of lethal none goes to the player, and nothing more is
/// asked.
#[test]
fn a_trampler_needs_lethal_on_every_blocker_before_any_goes_past() {
    let reg = registry();
    let (mut asked, _, blockers) = blocked(6, &[2, 2], &[Keyword::Trample], &reg);
    enter_damage_step(&mut asked, &reg);
    assert_eq!(bounds(&asked), Some((0, 6, 2)));
    for first in 0..=6 {
        let state = assign(&asked, first, &reg);
        if (2..4).contains(&first) {
            // Lethal to the first, and more than lethal to the second left.
            assert_eq!(division_prompt(&state).expect("the last blocker of a trampler").1, blockers[1]);
            assert_eq!(bounds(&state), Some((2, 6 - first, 2)));
            assert_combat_settled(&state, &reg);
            for second in 2..=6 - first {
                let state = assign(&state, second, &reg);
                assert_eq!((marked(&state, blockers[0]), marked(&state, blockers[1])), (first, second));
                assert_eq!(state.players[1].life, 20 - (6 - first - second) as i32);
            }
        } else {
            assert!(division_prompt(&state).is_none(), "{first} to the first leaves nothing to choose");
            assert_eq!((marked(&state, blockers[0]), marked(&state, blockers[1])), (first, 6 - first));
            assert_eq!(state.players[1].life, 20, "none past a blocker short of lethal damage");
        }
    }
}

/// What is lethal counts the damage marked already (CR 702.19b), and is one
/// damage from a source with deathtouch (CR 702.2c), none where the blocker
/// has lethal damage marked on it as it is.
#[test]
fn lethal_counts_marked_damage_and_deathtouch() {
    let reg = registry();
    for (keywords, marks, want) in [
        (&[Keyword::Trample][..], [3, 0], [(0, 6, 1), (4, 5, 4)]),
        (&[Keyword::Trample][..], [4, 1], [(0, 6, 0), (3, 6, 3)]),
        (&[Keyword::Trample, Keyword::Deathtouch][..], [0, 3], [(0, 6, 1), (1, 5, 1)]),
        (&[Keyword::Trample, Keyword::Deathtouch][..], [4, 0], [(0, 6, 0), (1, 6, 1)]),
    ] {
        let (mut state, _, blockers) = blocked(6, &[4, 4], keywords, &reg);
        for (&b, mark) in blockers.iter().zip(marks) {
            let o = state.get_object_mut(b).unwrap();
            o.damage_marked = mark;
            o.keywords.push(Keyword::Indestructible);
        }
        enter_damage_step(&mut state, &reg);
        assert_eq!(bounds(&state), Some(want[0]), "{keywords:?} over {marks:?}");
        let state = assign(&state, want[0].2, &reg);
        assert_eq!(bounds(&state), Some(want[1]), "{keywords:?} over {marks:?}, the second");
    }
}

/// What is lethal is measured against the toughness the blocker has (CR
/// 120.6: "the total damage marked on a creature is greater than or equal
/// to its toughness") and not the one it was printed with: a counter that
/// makes it bigger makes it take more.
#[test]
fn lethal_counts_the_toughness_a_blocker_has_now() {
    let reg = registry();
    let (mut state, _, blockers) = blocked(6, &[2, 2], &[Keyword::Trample], &reg);
    for (&b, n) in blockers.iter().zip([1, 2]) {
        state.get_object_mut(b).unwrap().counters.insert(CounterType::PlusOnePlusOne, n);
    }
    enter_damage_step(&mut state, &reg);
    assert_eq!(bounds(&state), Some((0, 6, 3)), "a 2/2 with one counter");
    let state = assign(&state, 2, &reg);
    assert!(division_prompt(&state).is_none(), "2 is short of lethal, and none can go past");
    assert_eq!((marked(&state, blockers[0]), marked(&state, blockers[1])), (2, 4));
    assert_eq!(state.players[1].life, 20);
}

/// A trampler sent at a planeswalker that has left the battlefield is
/// attacking nothing (CR 506.4c), and none of its damage can be assigned to
/// the player (CR 702.19f): all of it goes to its blocker, or is divided
/// among them, and nothing is asked about what would go past.
#[test]
fn a_trampler_with_nothing_to_attack_spends_it_all_on_its_blockers() {
    let reg = registry();
    for toughnesses in [&[2][..], &[2, 2][..]] {
        let (mut state, attacker, blockers) = blocked(6, toughnesses, &[Keyword::Trample], &reg);
        let walker = named_permanent(&mut state, &reg, "Liliana of the Veil", P1);
        state.combat.as_mut().unwrap().planeswalker_defenders.insert(attacker, walker);
        state.move_object(walker, Zone::Graveyard, &reg);
        enter_damage_step(&mut state, &reg);
        if blockers.len() == 2 {
            assert_eq!(bounds(&state), Some((0, 6, 2)));
            assert!(!division_description(&state).contains("CR 702.19b"), "{}", division_description(&state));
            state = assign(&state, 3, &reg);
        }
        assert!(division_prompt(&state).is_none(), "nothing may go past: {:?}", state.awaiting_action);
        assert_eq!(blockers.iter().map(|&b| marked(&state, b)).sum::<u32>(), 6);
        assert_eq!(state.players[1].life, 20);
    }
}

/// CR 702.19b: a trampler may assign more than lethal to its blocker and
/// trample over less — or nothing.
#[test]
fn a_trampler_may_keep_its_damage_on_the_blocker() {
    let reg = registry();
    let (mut state, _, blockers) = blocked(5, &[2], &[Keyword::Trample], &reg);
    enter_damage_step(&mut state, &reg);
    let (_, blocker, min, max, ..) = division_prompt(&state).expect("a trampler with a surplus is asked");
    assert_eq!((blocker, min, max), (blockers[0], 2, 5));

    let kept = assign(&state, 5, &reg);
    assert_eq!(marked(&kept, blockers[0]), 5);
    assert_eq!(kept.players[1].life, 20, "nothing trampled over");

    let default = assign(&state, 2, &reg);
    assert_eq!(marked(&default, blockers[0]), 2);
    assert_eq!(default.players[1].life, 17, "the default tramples the rest over");
}

/// An out-of-range answer is refused and the prompt stands.
#[test]
fn an_amount_outside_the_range_is_refused() {
    let reg = registry();
    let (mut state, _, blockers) = blocked(5, &[2, 2], &[], &reg);
    enter_damage_step(&mut state, &reg);
    let refused = mtg_engine::engine::submit_action(&state, &Action::ResolveChoice {
        choice: ResolvedChoice::ChosenIndex(6, "6".into()),
    }, &reg);
    assert_eq!(bounds(&refused), Some((0, 5, 2)), "the prompt is still open");
    assert_eq!(marked(&refused, blockers[0]) + marked(&refused, blockers[1]), 0, "no damage is dealt");
    assert!(refused.combat.as_ref().unwrap().chosen_damage.is_empty(), "and nothing is recorded as chosen");
    let last = assign(&refused, 5, &reg);
    assert_eq!(marked(&last, blockers[0]), 5, "the most on offer is taken at the prompt left standing");
}

/// Each damage step divides its own damage, against what is already
/// marked (CR 510.4): a double striker is asked in the first-strike step,
/// and its answer does not carry into the regular one.
#[test]
fn each_damage_step_asks_its_own_division() {
    let reg = registry();
    let (mut state, _, blockers) = blocked(5, &[9, 9], &[Keyword::DoubleStrike], &reg);
    enter_damage_step(&mut state, &reg);
    let (_, blocker, _, _, _, first_strike) = division_prompt(&state)
        .expect("the first-strike step asks");
    assert!(first_strike);
    assert_eq!((blocker, bounds(&state)), (blockers[0], Some((0, 5, 9))));
    let mut state = assign(&state, 2, &reg);
    assert_eq!((marked(&state, blockers[0]), marked(&state, blockers[1])), (2, 3));
    assert!(state.combat.as_ref().unwrap().chosen_damage.is_empty(), "the step spent its answers");

    state.priority_player = None;
    mtg_engine::engine::advance_step(&mut state, &reg);
    let (_, blocker, _, _, _, first_strike) = division_prompt(&state).expect("and so does the regular step");
    assert!(!first_strike);
    assert_eq!((blocker, bounds(&state)), (blockers[0], Some((0, 5, 7))), "against the 2 marked on it");
    let state = assign(&state, 0, &reg);
    assert_eq!((marked(&state, blockers[0]), marked(&state, blockers[1])), (2, 8));
}

/// The regular step's lethal counts what the first-strike step marked
/// (CR 702.19b, 510.4): a 4-power double-striking trampler blocked by a
/// 6-toughness creature has no surplus in the first step, and 2 of it to
/// place in the second.
#[test]
fn the_regular_step_measures_lethal_against_damage_already_marked() {
    let reg = registry();
    let (mut state, _, blockers) = blocked(4, &[6], &[Keyword::DoubleStrike, Keyword::Trample], &reg);
    enter_damage_step(&mut state, &reg);
    assert!(division_prompt(&state).is_none(), "4 is short of lethal for a 6-toughness blocker");
    assert_eq!(marked(&state, blockers[0]), 4);

    state.priority_player = None;
    mtg_engine::engine::advance_step(&mut state, &reg);
    assert_eq!(state.step, Step::CombatDamage);
    let (_, blocker, min, max, _, first_strike) = division_prompt(&state)
        .expect("the regular step has a surplus to place");
    assert!(!first_strike);
    assert_eq!((blocker, min, max), (blockers[0], 2, 4), "lethal is what the first step left");
    let state = assign(&state, 3, &reg);
    assert_eq!(marked(&state, blockers[0]), 7);
    assert_eq!(state.players[1].life, 19, "the one not assigned trampled over");
}

/// The division, over every small board: whatever the attacking player
/// chooses, the rules hold — all the power is assigned somewhere (CR
/// 510.1c), and only a trampler sends any past its blockers, each of them
/// assigned lethal damage (CR 702.19b) — and every division the rules allow
/// is one the player can choose. With nothing chosen, each blocker gets
/// lethal and the rest goes forward. (`mtg-kernel` proves all of this for
/// every size; this checks the engine's call into it.)
#[test]
fn every_division_is_one_the_rules_allow_and_each_can_be_chosen() {
    let ids: Vec<ObjectId> = (1..=3).map(ObjectId).collect();
    for power in 0..=7u32 {
        for n in 0..=3usize {
            for code in 0..5u32.pow(n as u32) {
                let lethals: Vec<u32> = (0..n).map(|i| (code / 5u32.pow(i as u32)) % 5).collect();
                let blockers: Vec<(ObjectId, u32)> = ids.iter().copied().zip(lethals.iter().copied()).collect();
                for trample in [false, true] {
                    check_division(power, &blockers, trample);
                }
            }
        }
    }
}

/// CR 510.1c and 702.19b, stated directly: is `amounts` (with `overflow`
/// past the blockers) a legal division of `power`?
fn is_legal(power: u32, blockers: &[(ObjectId, u32)], trample: bool, amounts: &[u32], overflow: u32) -> bool {
    let assigned: u32 = amounts.iter().sum();
    let total_ok = if blockers.is_empty() && !trample { assigned + overflow == 0 } else { assigned + overflow == power };
    let overflow_ok = overflow == 0 || (trample && amounts.iter().zip(blockers).all(|(&a, &(_, l))| a >= l));
    total_ok && overflow_ok
}

fn check_division(power: u32, blockers: &[(ObjectId, u32)], trample: bool) {
    let what = format!("power {power}, lethals {blockers:?}, trample {trample}");
    // Among two or more blockers any damage at all is a choice; over one,
    // only a trampler's damage past lethal.
    let choice = power > 0 && match blockers {
        [] => false,
        [(_, lethal)] => trample && power > *lethal,
        _ => true,
    };

    // The default: exactly lethal, or all that is left, the rest forward.
    let d = divide_combat_damage(power, blockers, trample, &[]);
    let mut left = power;
    for (k, (&(b, lethal), &(db, amount))) in blockers.iter().zip(&d.to_blockers).enumerate() {
        assert_eq!(b, db, "{what}");
        let want = if k + 1 == blockers.len() && !trample { left } else { left.min(lethal) };
        assert_eq!(amount, want, "default for blocker {k}: {what}");
        left -= amount;
    }
    if let Some((b, min, max)) = d.open {
        assert_eq!(b, blockers[0].0, "the first blocker is asked about first: {what}");
        assert_eq!((min, max), (if blockers.len() == 1 { blockers[0].1 } else { 0 }, power), "{what}");
    }
    assert_eq!(d.open.is_some(), choice, "asked iff there is a choice: {what}");

    // Every walk of answers the prompts allow: each ends legal, and between
    // them they reach every legal division.
    let mut reached = std::collections::BTreeSet::new();
    let mut stack: Vec<Vec<(ObjectId, u32)>> = vec![vec![]];
    while let Some(chosen) = stack.pop() {
        let d = divide_combat_damage(power, blockers, trample, &chosen);
        let amounts: Vec<u32> = d.to_blockers.iter().map(|b| b.1).collect();
        assert!(is_legal(power, blockers, trample, &amounts, d.overflow),
            "an illegal division: {what} {chosen:?} {d:?}");
        if let Some((b, min, max)) = d.open {
            assert!(min < max, "an open division is a choice: {what}");
            for a in min..=max {
                let mut next = chosen.clone();
                next.push((b, a));
                stack.push(next);
            }
        } else {
            reached.insert((amounts, d.overflow));
        }
    }
    let mut legal = std::collections::BTreeSet::new();
    for code in 0..(power + 1).pow(blockers.len() as u32) {
        let amounts: Vec<u32> = (0..blockers.len()).map(|i| (code / (power + 1).pow(i as u32)) % (power + 1)).collect();
        let assigned: u32 = amounts.iter().sum();
        if assigned > power {
            continue;
        }
        let overflow = if trample { power - assigned } else { 0 };
        if is_legal(power, blockers, trample, &amounts, overflow) {
            legal.insert((amounts, overflow));
        }
    }
    assert_eq!(reached, legal, "the divisions the prompts reach are the legal ones: {what}");
}

/// The open division prompt's description.
fn division_description(state: &GameState) -> String {
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice {
            choice: ResolutionChoiceKind::AssignCombatDamage { description, .. }, ..
        }) => description.clone(),
        other => panic!("no division prompt is open: {other:?}"),
    }
}

/// CR 510.4: an attacker without first or double strike deals no damage in
/// the first-strike step, so it has nothing to divide there. A first-strike
/// *blocker* makes the step happen; the attacker's division is asked once,
/// in the regular step.
#[test]
fn an_attacker_without_first_strike_divides_only_in_the_regular_step() {
    let reg = registry();
    let (mut state, attacker, blockers) = blocked(5, &[2, 2], &[], &reg);
    grant_keyword(&mut state, blockers[0], Keyword::FirstStrike);
    enter_damage_step(&mut state, &reg);
    assert!(division_prompt(&state).is_none(),
        "the first-strike step asked the attacker how to divide damage it does not deal: {:?}",
        state.awaiting_action);
    assert_eq!(marked(&state, attacker), 1, "the first-striking blocker dealt its damage");

    state.priority_player = None;
    mtg_engine::engine::advance_step(&mut state, &reg);
    let (_, blocker, _, _, _, first_strike) = division_prompt(&state)
        .expect("the regular step asks the division");
    assert!(!first_strike);
    assert_eq!((blocker, bounds(&state)), (blockers[0], Some((0, 5, 2))));
}

/// The question is the whole of what a seat reads: whose damage and how
/// much, that it is divided as its controller chooses, which amounts are
/// lethal, where the rest goes with what is lethal there, and with trample
/// what the defending player's share needs. Each option says whether it is
/// lethal and what it leaves.
#[test]
fn the_division_prompt_says_what_each_amount_means() {
    let reg = registry();
    let named = |state: &mut GameState, id: ObjectId, name: &str| state.get_object_mut(id).unwrap().name = name.into();
    let over = |power, toughnesses: &[i32], keywords: &[Keyword]| {
        let (mut state, attacker, blockers) = blocked(power, toughnesses, keywords, &reg);
        named(&mut state, attacker, "Boar");
        for (&b, name) in blockers.iter().zip(["Ant", "Bee", "Cub", "Doe", "Elk"]) {
            named(&mut state, b, name);
        }
        enter_damage_step(&mut state, &reg);
        let ids: Vec<String> = std::iter::once(attacker).chain(blockers).map(|id| state.obj_name(id)).collect();
        (state, ids)
    };

    let (state, ids) = over(4, &[2, 3], &[]);
    let [boar, ant, bee] = &ids[..] else { panic!("{ids:?}") };
    assert_eq!(division_description(&state), format!(
        "Combat damage from {boar} (4 power, CR 510.1c), divided among its blockers as you choose: how much of the 4 left goes to {ant}? \
         Any amount from 0 to 4, 2 or more is lethal; the rest goes on to {bee} (lethal: 3)"));
    let (_, _, _, _, options, _) = division_prompt(&state).expect("asked");
    assert_eq!(options, [
        format!("0 to {ant}, 4 on to {bee}"), format!("1 to {ant}, 3 on to {bee}"), format!("2 to {ant} (lethal), 2 on to {bee}"),
        format!("3 to {ant} (lethal), 1 on to {bee}"), format!("4 to {ant} (lethal), 0 on to {bee}"),
    ]);

    // Lethal is more than there is, and a third blocker is named with what
    // is lethal to it.
    let (state, ids) = over(2, &[5, 1, 3], &[]);
    let description = division_description(&state);
    assert!(description.ends_with(&format!("Any amount from 0 to 2, lethal would be 5; the rest goes on to {} (lethal: 1), then {} (lethal: 3)", ids[2], ids[3])),
        "{description}");

    // Trample: what the player's share needs, then the last blocker, where
    // the least is lethal and the rest tramples over.
    let (state, ids) = over(6, &[2, 2], &[Keyword::Trample]);
    let description = division_description(&state);
    assert!(description.ends_with(&format!(
        "the rest goes on to {} (lethal: 2), then p1 by trample, only if every blocker is assigned lethal damage (CR 702.19b)", ids[2])), "{description}");
    let last = division_description(&assign(&state, 3, &reg));
    assert_eq!(last, format!("Combat damage from {} (6 power, CR 510.1c): how much of the 3 left goes to {}? At least 2 (lethal), at most 3; the rest goes on to p1", ids[0], ids[2]));

    // Once a blocker is short of lethal, that none tramples over.
    let (state, ids) = over(6, &[2, 2, 2], &[Keyword::Trample]);
    let description = division_description(&assign(&state, 1, &reg));
    assert!(description.ends_with(&format!(
        "the rest goes on to {} (lethal: 2); none tramples over to p1, a blocker having been assigned less than lethal damage (CR 702.19b)", ids[3])), "{description}");
}

/// The question stays one line however many block: the next blocker by
/// name, and those after it by number, with what is lethal to them all.
#[test]
fn a_question_among_many_blockers_is_no_longer_than_among_a_few() {
    let reg = registry();
    let length = |n: usize| {
        let (mut state, attacker, blockers) = blocked(9, &vec![2; n], &[Keyword::Trample], &reg);
        for id in blockers.into_iter().chain([attacker]) {
            state.get_object_mut(id).unwrap().name = "Spirit".into();
        }
        enter_damage_step(&mut state, &reg);
        let description = division_description(&state);
        assert!(!description.contains("  ") && !description.contains('\n') && description.trim() == description, "{description:?}");
        assert!(description.contains(&format!("then {} more blockers (lethal: {} in all)", n - 2, 2 * (n - 2))), "{description}");
        let (_, _, _, _, options, _) = division_prompt(&state).expect("asked");
        assert_eq!(options.len(), 10, "one amount of one blocker each, not one division each");
        description.len()
    };
    assert!(length(12) <= length(4) + 8, "{} and {}", length(4), length(12));
}

/// Lethal damage counts "damage from other creatures that's being assigned
/// during the same combat damage step" (CR 702.19b), and a blocker of two
/// attackers has its own damage divided (CR 510.1d). Neither can arise
/// while no card in the pool lets a creature block more than one attacker,
/// which is what the engine relies on: a card that does needs both.
#[test]
fn no_card_lets_a_creature_block_two_attackers() {
    let reg = registry();
    let mut read = 0;
    for name in reg.all_names() {
        let id = reg.get_id_by_name(name).expect("a name of the registry");
        let card = reg.get(id).expect("registered");
        for face in std::iter::once(card.card_data()).chain(card.back_face_data()) {
            read += 1;
            let text = face.oracle_text.to_lowercase();
            for more in ["block an additional", "block any number", "block up to", "block two", "additional creature each combat"] {
                assert!(!text.contains(more), "{name} says {more:?}: count what other attackers assign its blockers, and ask how it divides its own damage");
            }
        }
    }
    assert!(read > 250, "the pool was read: {read} faces");
}
