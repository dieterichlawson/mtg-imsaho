//! Who has priority once an action has been played
//! (`engine::hand_on_priority`, CR 117.3-117.4): the game loop's last step
//! after each action it plays. Which step comes after one ends is
//! `turn_based`'s, and what resolving the top of the stack does is
//! `resolving`'s; each stands in here as recorded.

use crate::proofs::held::Held;
use crate::actions::{Action, ResolvedChoice};
use crate::cards::CardRegistry;
use crate::ids::{ObjectId, PlayerId};
use crate::state::{GameState, StackEntry};

/// What the priority step did besides handing priority: 1 ended the step,
/// 2 resolved the top of the stack.
static mut DID: Held<[u8; 2]> = Held::new([0; 2], (&raw const DID).cast());
static mut DID_N: Held<usize> = Held::new(0, (&raw const DID_N).cast());

fn did(n: u8) {
    // SAFETY: a proof runs on one thread, and only this function writes DID and DID_N.
    let (d, k) = unsafe { (&mut *std::ptr::addr_of_mut!(DID.value), &mut *std::ptr::addr_of_mut!(DID_N.value)) };
    d[*k] = n;
    *k += 1;
}

#[allow(dead_code)] // each named only by `kani::stub`
fn step_ended(_: &mut GameState, _: &CardRegistry) {
    did(1);
}
#[allow(dead_code)]
fn top_resolved(_: &mut GameState, _: &CardRegistry) {
    did(2);
}

crate::proofs::cards::card_proof! {
    #[kani::stub(crate::engine::advance_step, step_ended)]
    #[kani::stub(crate::stack::resolve_top_of_stack, top_resolved)]
    /// A pass of priority (CR 117.3d, 117.4): with fewer than both players
    /// having passed in succession, priority goes to the other player (and
    /// stays with nobody if nobody held it); with both having passed and
    /// the stack empty, the step ends, nobody holding priority as it does;
    /// with both having passed and something on the stack, the top of it
    /// resolves, the passes in a row start again, and the active player
    /// receives priority (117.3b). Which, of these, is the turn kernel's
    /// (`mtg_kernel::turn::after_pass`, proved for every number of
    /// players). For either player active, priority with either or with
    /// nobody, none to three passes in a row, and the stack empty or not.
    fn a_pass_hands_priority_on_or_resolves_the_top_of_the_stack_or_ends_the_step() {
        let mut registry = CardRegistry::new();
        let _ = registry.register(Box::new(crate::proofs::cards::Blank));
        let mut state = crate::proofs::cards::new_game();
        let active = PlayerId(u8::from(kani::any::<bool>()));
        state.active_player = active;
        let holder: Option<PlayerId> = if kani::any() { Some(PlayerId(u8::from(kani::any::<bool>()))) } else { None };
        state.priority_player = holder;
        let passes = u32::from(kani::any::<u8>() % 4);
        state.consecutive_passes = passes;
        let stacked: bool = kani::any();
        if stacked {
            state.stack.push(StackEntry::Spell(ObjectId(1)));
        }

        crate::engine::hand_on_priority(&mut state, &Action::PassPriority, 2, &registry);

        // SAFETY: as in `did`.
        let (d, n) = unsafe { (*std::ptr::addr_of!(DID.value), *std::ptr::addr_of!(DID_N.value)) };
        if passes < 2 {
            let current = holder.unwrap_or(active);
            assert!(n == 0 && state.consecutive_passes == passes);
            assert!(state.priority_player == holder.map(|_| PlayerId(1 - current.0)));
        } else if !stacked {
            assert!(n == 1 && d[0] == 1 && state.priority_player.is_none());
        } else {
            assert!(n == 1 && d[0] == 2 && state.consecutive_passes == 0 && state.priority_player == Some(active));
        }
        std::mem::forget((registry, state));
    }
}

crate::proofs::cards::card_proof! {
    #[kani::stub(crate::engine::advance_step, step_ended)]
    #[kani::stub(crate::stack::resolve_top_of_stack, top_resolved)]
    /// Priority after an action other than a pass (CR 117.3b-c, 508.1,
    /// 509.1): a declaration of attackers or of blockers gives it to the
    /// active player; an answer to a question leaves it with the player
    /// who held it as the question was asked, who is the one casting or
    /// activating, the active player once something has resolved, or
    /// whoever would have received priority as triggered abilities were
    /// put on the stack (117.5), and gives it to the active player if
    /// nobody held it; a land played, a spell cast, an ability activated,
    /// a mulligan or a discard leaves it where it is; and none of them
    /// ends the step or resolves anything. For either player active, and
    /// priority with either or with nobody.
    fn an_action_other_than_a_pass_leaves_priority_where_the_rules_put_it() {
        let mut registry = CardRegistry::new();
        let _ = registry.register(Box::new(crate::proofs::cards::Blank));
        let mut state = crate::proofs::cards::new_game();
        let active = PlayerId(u8::from(kani::any::<bool>()));
        state.active_player = active;
        let holder: Option<PlayerId> = if kani::any() { Some(PlayerId(u8::from(kani::any::<bool>()))) } else { None };
        state.priority_player = holder;
        let kind = kani::any::<u8>() % 7;
        let action = match kind {
            0 => Action::DeclareAttackers { attackers: Vec::new(), planeswalker_attacks: Vec::new() },
            1 => Action::DeclareBlockers { assignments: Vec::new() },
            2 => Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(kani::any()) },
            3 => Action::PlayLand { object_id: ObjectId(1) },
            4 => Action::ActivateManaAbility { object_id: ObjectId(1), ability_index: 0 },
            5 => Action::MulliganKeep,
            _ => Action::DiscardCards { cards: Vec::new() },
        };

        crate::engine::hand_on_priority(&mut state, &action, 2, &registry);

        // SAFETY: as in `did`.
        let n = unsafe { *std::ptr::addr_of!(DID_N.value) };
        let expected = match kind {
            0 | 1 => Some(active),
            2 => Some(holder.unwrap_or(active)),
            _ => holder,
        };
        assert!(n == 0 && state.priority_player == expected);
        std::mem::forget((registry, state, action));
    }
}

/// What `before_priority` did, in order: 1 asked what a permanent enters
/// as, 2 and 3 checked state-based actions (none performed, some), 4 and 5
/// put triggered abilities on the stack (none, some), 6 checked and found
/// the game ended.
static mut TRACE: Held<[u8; 16]> = Held::new([0; 16], (&raw const TRACE).cast());
static mut TRACE_N: Held<usize> = Held::new(0, (&raw const TRACE_N).cast());
static mut CHECKS: Held<[usize; 2]> = Held::new([0; 2], (&raw const CHECKS).cast());

fn traced(step: u8) {
    // SAFETY: as in `did`, for TRACE and TRACE_N.
    let (t, n) = unsafe { (&mut *std::ptr::addr_of_mut!(TRACE.value), &mut *std::ptr::addr_of_mut!(TRACE_N.value)) };
    assert!(*n < 16, "no longer a trace than this proof bounds");
    t[*n] = step;
    *n += 1;
}

#[allow(dead_code)] // each named only by `kani::stub`
fn entry_choices(_: &mut GameState, _: &CardRegistry) {
    traced(1);
}
/// Stands in for `sba::check_state_based_actions` (`state_based`): any
/// answer, but none after the second check, which bounds the proof and not
/// the engine (a game's state-based actions run out, each one removing or
/// changing what it acts on): up to five rounds, the trace's fourteen
/// places at most. Any check may end the game, which it then says is a
/// thing done.
#[allow(dead_code)]
fn checked(state: &mut GameState, _: &CardRegistry) -> bool {
    // SAFETY: as in `did`, for CHECKS.
    let c = unsafe { &mut (*std::ptr::addr_of_mut!(CHECKS.value))[0] };
    *c += 1;
    if kani::any() {
        state.result = Some(crate::state::GameResult::Draw);
        traced(6);
        return true;
    }
    let acted = *c <= 2 && kani::any::<bool>();
    traced(if acted { 3 } else { 2 });
    acted
}
/// Stands in for `triggers::collect_triggers` (`triggering`): any answer,
/// but none after the second, as above.
#[allow(dead_code)]
fn collected(_: &mut GameState, _: &CardRegistry) -> bool {
    // SAFETY: as in `checked`.
    let c = unsafe { &mut (*std::ptr::addr_of_mut!(CHECKS.value))[1] };
    *c += 1;
    let put = *c <= 2 && kani::any::<bool>();
    traced(if put { 5 } else { 4 });
    put
}
// The trace is walked to its sixteen places.
crate::proofs::cards::card_proof! {
    unwind(17)
    #[kani::stub(crate::replacement::process_pending_entry_choices, entry_choices)]
    #[kani::stub(crate::sba::check_state_based_actions, checked)]
    #[kani::stub(crate::triggers::collect_triggers, collected)]
    /// Before a player receives priority (`engine::before_priority`, CR
    /// 117.5, 704.3, 603.3, 614.12a): a permanent waiting on what it enters
    /// as is asked about first; then, round after round, state-based
    /// actions are checked until a check performs none, and then the
    /// abilities that triggered are put on the stack; another round follows
    /// exactly when the round before did something, so the last round
    /// performs no state-based action and puts nothing on the stack. A
    /// check that ends the game is the last thing done (104.1). For every
    /// answer each check and each collection may give, and the game ended
    /// by any check or by none.
    fn before_priority_state_based_actions_and_triggers_are_done_until_neither_does_anything() {
        let mut registry = CardRegistry::new();
        let _ = registry.register(Box::new(crate::proofs::cards::Blank));
        let mut state = crate::proofs::cards::new_game();

        crate::engine::before_priority(&mut state, &registry);

        // SAFETY: as in `did`.
        let (t, n) = unsafe { (*std::ptr::addr_of!(TRACE.value), *std::ptr::addr_of!(TRACE_N.value)) };
        assert!(n >= 2 && t[0] == 1);
        // The rounds between, read one at a time: checks until one finds
        // nothing, then a collection; a round that did something is
        // followed by another, and the one that did not is the last, unless
        // a check ended the game.
        let mut i = 1;
        let mut last_round_idle = false;
        while i < n {
            let mut worked = false;
            while i < n && t[i] == 3 {
                worked = true;
                i += 1;
            }
            if i < n && t[i] == 6 {
                assert!(i == n - 1 && state.is_game_over());
                break;
            }
            assert!(i < n - 1 && t[i] == 2 && (t[i + 1] == 4 || t[i + 1] == 5));
            worked |= t[i + 1] == 5;
            i += 2;
            last_round_idle = !worked;
            assert!(worked == (i < n));
        }
        assert!(last_round_idle || state.is_game_over());
        std::mem::forget((registry, state));
    }
}
