//! Declaring blockers (`engine::actions::combat::declare_blockers`,
//! `combat::declare_blockers_with_registry` and `combat::declare_blockers`,
//! CR 509.1-2): which of the blocks a player submits stand, how they are
//! recorded, and what the declaration does after.
//!
//! Which pairs a declaration may hold is `mtg_kernel::blocks::judge_blocks`,
//! proved in Verus to accept exactly a legal declaration (509.1a-b); who
//! may block whom is `combat::can_block_attacker` (`blocking`) and how many
//! must block an attacker `combat::minimum_blockers`, each any answer here.
//! These are of how the declaration reads the board into the kernel's terms
//! and acts on its answer.

use crate::proofs::held::Held;
use crate::cards::CardRegistry;
use crate::events::GameEvent;
use crate::ids::{ObjectId, PlayerId};
use crate::proofs::cards::{card_proof, in_room, Blank};
use crate::state::{CombatState, GameState};
use crate::types::Zone;

/// Whether each of the two blockers (3 and 4) may block each of the two
/// attackers (1 and 2), and the fewest creatures that may block each
/// attacker: any answer, the same each time.
static mut MAY_BLOCK: Held<[[Option<bool>; 2]; 2]> = Held::new([[None; 2]; 2], (&raw const MAY_BLOCK).cast());
static mut MINIMUM: Held<[Option<u32>; 2]> = Held::new([None; 2], (&raw const MINIMUM).cast());

fn attacker(id: ObjectId) -> usize {
    match id.0 {
        1 => 0,
        2 => 1,
        _ => panic!("an attacker this proof does not make"),
    }
}

fn blocker(id: ObjectId) -> usize {
    match id.0 {
        3 => 0,
        4 => 1,
        _ => panic!("a blocker this proof does not make"),
    }
}

/// Stands in for `combat::can_block_attacker`: any answer.
#[allow(dead_code)] // named only by `kani::stub`
fn can_block_attacker(_: &GameState, b: ObjectId, a: ObjectId, _: &CardRegistry) -> bool {
    // SAFETY: a proof runs on one thread, and only this function names MAY_BLOCK.
    let answers = unsafe { &mut *std::ptr::addr_of_mut!(MAY_BLOCK.value) };
    *answers[blocker(b)][attacker(a)].get_or_insert_with(kani::any::<bool>)
}

/// Stands in for `combat::minimum_blockers`: one or two.
#[allow(dead_code)] // named only by `kani::stub`
fn minimum_blockers(_: &GameState, a: ObjectId, _: &CardRegistry) -> u32 {
    // SAFETY: as in `can_block_attacker`, for MINIMUM.
    let answers = unsafe { &mut *std::ptr::addr_of_mut!(MINIMUM.value) };
    *answers[attacker(a)].get_or_insert_with(|| 1 + u32::from(kani::any::<bool>()))
}

/// A combat of the active player's two creatures (1 and 2), each attacking
/// the defending player as `attacking` says (a constant of each harness:
/// left to the solver, the combat's maps were built every way and ran
/// symbolic execution out of memory), and two creatures (3 and 4), each
/// either player's.
fn board(attacking: [bool; 2]) -> (CardRegistry, GameState, PlayerId, [bool; 2], [PlayerId; 2]) {
    let mut registry = CardRegistry::new();
    let blank = registry.register(Box::new(Blank));
    let mut state = crate::proofs::cards::new_game();
    let active = PlayerId(u8::from(kani::any::<bool>()));
    state.active_player = active;
    let defending = state.opponent(active);
    let mut combat = CombatState::default();
    for &a in &attacking {
        let id = state.create_object(blank, active, Zone::Battlefield, Some(1), Some(1));
        if a {
            combat.attackers.insert(id, defending);
            combat.blocker_assignments.insert(id, Vec::with_capacity(2));
        }
    }
    let mut controllers = [PlayerId(0); 2];
    for c in &mut controllers {
        *c = PlayerId(u8::from(kani::any::<bool>()));
        state.create_object(blank, *c, Zone::Battlefield, Some(1), Some(1));
    }
    state.combat = Some(combat);
    (registry, state, defending, attacking, controllers)
}

/// The blocks handed on to be recorded.
static mut RECORDED: Held<[(ObjectId, ObjectId); 4]> = Held::new([(ObjectId(0), ObjectId(0)); 4], (&raw const RECORDED).cast());
static mut RECORDED_N: Held<Option<usize>> = Held::new(None, (&raw const RECORDED_N).cast());

/// Stands in for `combat::declare_blockers`: records what it is handed.
#[allow(dead_code)] // named only by `kani::stub`
fn record_blocks(_: &mut GameState, blocks: &[(ObjectId, ObjectId)]) {
    // SAFETY: as in `can_block_attacker`, for RECORDED and RECORDED_N.
    let (list, n) = unsafe { (&mut *std::ptr::addr_of_mut!(RECORDED.value), &mut *std::ptr::addr_of_mut!(RECORDED_N.value)) };
    assert!(n.is_none(), "blocks recorded twice");
    // Element by element: `copy_from_slice` is a byte copy, and CBMC's,
    // through a pointer that may be to more than one buffer, kept none of
    // what it copied, so a block judged to stand read back as (0, 0).
    for (k, &pair) in blocks.iter().enumerate() {
        list[k] = pair;
    }
    *n = Some(blocks.len());
}

/// Which of a declaration's blocks stand (`declare_blockers_with_registry`,
/// CR 509.1a-b): the board read into the kernel's terms, each blocker and
/// attacker numbered in the order first named, a blocker allowed to block
/// an attacker exactly when the attacker is attacking, the blocker is the
/// defending player's and the rule (`can_block_attacker`) lets it, and
/// each attacker's fewest blockers `minimum_blockers`; the blocks recorded
/// are exactly those the kernel accepts, in the order submitted. For each
/// blocker either player's, each question any answer, and `blocks` and
/// which attackers attack constants of each harness. The declaration is
/// handed over in an array of room (`cards::in_room`): as an array of its
/// own length, none declared ran out of 12 GB.
fn deciding<const N: usize>(blocks: [(u64, u64); N], attacking: [bool; 2]) {
    let (registry, mut state, defending, attacking, controllers) = board(attacking);
    let room: [(ObjectId, ObjectId); 4] = in_room(&blocks.map(|(b, a)| (ObjectId(b), ObjectId(a))), (ObjectId(0), ObjectId(0)));
    let submitted = &room[..N];

    crate::combat::declare_blockers_with_registry(&mut state, submitted, &registry);

    // The terms, each numbered in the order first named.
    let (mut bs, mut as_) = (Vec::with_capacity(N), Vec::with_capacity(N));
    fn number(list: &mut Vec<ObjectId>, id: ObjectId) -> usize {
        match list.iter().position(|&x| x == id) {
            Some(i) => i,
            None => {
                list.push(id);
                list.len() - 1
            }
        }
    }
    let pairs: Vec<(usize, usize)> = submitted.iter().map(|&(b, a)| (number(&mut bs, b), number(&mut as_, a))).collect();
    let legal: Vec<Vec<bool>> = bs.iter().map(|&b| as_.iter().map(|&a| {
        attacking[attacker(a)] && controllers[blocker(b)] == defending && can_block_attacker(&state, b, a, &registry)
    }).collect()).collect();
    let minimum: Vec<u32> = as_.iter().map(|&a| minimum_blockers(&state, a, &registry)).collect();
    let verdicts = mtg_kernel::blocks::judge_blocks(&pairs, &legal, &minimum);
    let mut n = 0;
    // SAFETY: as in `can_block_attacker`.
    let (list, m) = unsafe { (&*std::ptr::addr_of!(RECORDED.value), *std::ptr::addr_of!(RECORDED_N.value)) };
    for (k, &pair) in submitted.iter().enumerate() {
        if matches!(verdicts[k], mtg_kernel::blocks::Verdict::Accepted) {
            assert!(list[n] == pair);
            n += 1;
        }
    }
    assert!(m == Some(n));
    std::mem::forget((registry, state, bs, as_, pairs, legal, minimum, verdicts));
}

/// The proofs of which blocks stand, the blocks recorded as handed on.
macro_rules! each_block {
    ($($name:ident: $blocks:expr, $attacking:expr;)*) => {$(
        card_proof! {
            #[kani::stub(crate::combat::can_block_attacker, can_block_attacker)]
            #[kani::stub(crate::combat::minimum_blockers, minimum_blockers)]
            #[kani::stub(crate::combat::declare_blockers, record_blocks)]
            /// [`deciding`] for the blocks of its name.
            fn $name() {
                deciding($blocks, $attacking);
            }
        }
    )*};
}

each_block! {
    no_blocks_stand_of_none_declared: [], [true, true];
    one_block_stands_as_the_rules_allow: [(3, 1)], [true, true];
    a_block_of_a_creature_not_attacking_does_not_stand: [(3, 2)], [true, false];
    two_blockers_on_one_attacker_stand_as_the_rules_allow: [(3, 1), (4, 1)], [true, true];
    one_blocker_on_two_attackers_stands_on_one_at_most: [(3, 1), (3, 2)], [true, true];
    one_block_declared_twice_stands_once_at_most: [(3, 1), (3, 1)], [true, true];
    two_blockers_on_two_attackers_stand_as_the_rules_allow: [(4, 2), (3, 1)], [true, true];
}

/// The blocks recorded (`combat::declare_blockers`, CR 509.1g-h):
/// each attacker attacking is blocked by exactly the blockers declared on
/// it, in order, and is blocked for the rest of the combat if any was
/// declared on it; an attacker not attacking is neither; a creature is a
/// blocking creature exactly if it was declared blocking an attacker
/// attacking (509.1g), which it stays whatever becomes of the attacker
/// (510.1d, `leaving_combat`); and the declaration's one event lists
/// exactly the blocks declared, in order.
/// For `blocks` and which attackers attack constants of each harness.
fn recording(blocks: &[(u64, u64)], attacking: [bool; 2]) {
    let (registry, mut state, _, attacking, _) = board(attacking);
    let declared: Vec<(ObjectId, ObjectId)> = blocks.iter().map(|&(b, a)| (ObjectId(b), ObjectId(a))).collect();
    let events = state.events.len();

    crate::combat::declare_blockers(&mut state, &declared);

    let combat = state.combat.as_ref().expect("a combat");
    for (i, &on) in attacking.iter().enumerate() {
        let a = ObjectId(i as u64 + 1);
        let on_it = blocks.iter().filter(|&&(_, x)| x == a.0).count();
        if on {
            let recorded = combat.blocker_assignments.get(&a).expect("an attacker's blockers");
            assert!(recorded.len() == on_it);
            let mut k = 0;
            for &(b, x) in blocks {
                if x == a.0 {
                    assert!(recorded[k] == ObjectId(b));
                    k += 1;
                }
            }
            assert!(combat.blocked_attackers.contains(&a) == (on_it > 0));
        } else {
            assert!(combat.blocker_assignments.get(&a).is_none() && !combat.blocked_attackers.contains(&a));
        }
    }
    for id in 1..=4u64 {
        let blocking = blocks.iter().any(|&(b, x)| b == id && attacking[usize::try_from(x).expect("small") - 1]);
        assert!(combat.blocking_creatures.contains(&ObjectId(id)) == blocking);
    }
    assert!(matches!(&state.events[events..], [GameEvent::BlockersDeclared { assignments }] if *assignments == declared));
    std::mem::forget((registry, state, declared));
}

/// The proofs of recording blocks.
macro_rules! each_block_recorded {
    ($($name:ident: $blocks:expr, $attacking:expr;)*) => {$(
        card_proof! {
            /// [`recording`] for the blocks of its name.
            fn $name() {
                recording(&$blocks, $attacking);
            }
        }
    )*};
}

each_block_recorded! {
    no_blocks_are_recorded_as_none: [], [true, true];
    one_block_is_recorded_on_its_attacker: [(3, 1)], [true, false];
    a_block_of_a_creature_not_attacking_is_listed_but_not_recorded_on_it: [(3, 2)], [true, false];
    two_blocks_on_one_attacker_are_recorded_in_order: [(4, 1), (3, 1)], [true, true];
    blocks_on_two_attackers_are_recorded_each_on_its_own: [(3, 2), (4, 1)], [true, true];
}

/// How many times the blocks were judged, and whether the last time was of
/// the blocks submitted.
static mut JUDGED: Held<usize> = Held::new(0, (&raw const JUDGED).cast());
static mut HANDED: Held<bool> = Held::new(false, (&raw const HANDED).cast());

/// Stands in for `combat::declare_blockers_with_registry`: records that it
/// was handed the submission.
#[allow(dead_code)] // named only by `kani::stub`
fn judged(_: &mut GameState, blocks: &[(ObjectId, ObjectId)], _: &CardRegistry) {
    // SAFETY: as in `can_block_attacker`, for JUDGED and HANDED.
    unsafe {
        *std::ptr::addr_of_mut!(JUDGED.value) += 1;
        *std::ptr::addr_of_mut!(HANDED.value) = blocks == [(ObjectId(3), ObjectId(1)), (ObjectId(4), ObjectId(1))];
    }
}

card_proof! {
    #[kani::stub(crate::combat::declare_blockers_with_registry, judged)]
    /// The declaration as a whole (CR 509.1, 509.2): the blocks submitted
    /// are judged and recorded as they say, the declaration's prompt is
    /// answered, the passes in a row start again, and nothing is asked
    /// before players have priority: the rules have no damage assignment
    /// order, so two creatures blocking one attacker are a question only
    /// once damage is assigned (510.1c).
    fn the_blocks_are_judged_and_nothing_is_asked_before_priority() {
        // A combat of two attackers, as declared: what the blocks do to it
        // is the judging's and the recording's proofs'; over attackers
        // attacking or not, this read the blocks back out of a combat of a
        // size the solver left open, and ran out of memory.
        let mut registry = CardRegistry::new();
        let blank = registry.register(Box::new(Blank));
        let mut state = crate::proofs::cards::new_game();
        let mut combat = CombatState::default();
        for _ in 0..2 {
            let id = state.create_object(blank, state.active_player, Zone::Battlefield, Some(1), Some(1));
            combat.attackers.insert(id, state.opponent(state.active_player));
            combat.blocker_assignments.insert(id, Vec::new());
        }
        state.combat = Some(combat);
        state.awaiting_action = Some(crate::state::AwaitingAction::DeclareBlockers { defending_player: PlayerId(0) });
        state.consecutive_passes = 1;
        let submitted = [(ObjectId(3), ObjectId(1)), (ObjectId(4), ObjectId(1))];

        let applied = crate::engine::actions::combat::declare_blockers(&mut state, &submitted, &registry);

        assert!(matches!(applied, crate::engine::Applied::Continue));
        // SAFETY: as in `can_block_attacker`.
        let (n, handed) = unsafe { (*std::ptr::addr_of!(JUDGED.value), *std::ptr::addr_of!(HANDED.value)) };
        assert!(n == 1 && handed);
        assert!(state.awaiting_action.is_none() && state.consecutive_passes == 0);
        std::mem::forget((registry, state));
    }
}
