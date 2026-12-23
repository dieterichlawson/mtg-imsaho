//! The answer to combat's one question after the declarations
//! (`actions::choices::resolve_choice`): how much of an attacker's damage
//! one of its blockers is assigned (CR 510.1c). Which question is asked
//! next, after an answer, is `combat::combat_damage_step`'s
//! (`combat_damage`), counted here.

use crate::proofs::held::Held;
use crate::actions::ResolvedChoice;
use crate::cards::CardRegistry;
use crate::ids::{ObjectId, PlayerId};
use crate::proofs::cards::{card_proof, Blank};
use crate::state::{AwaitingAction, CombatState, GameState, ResolutionChoiceKind};
use crate::types::Zone;

/// How many times the step's damage was gone on with (and whether first
/// strike's only).
static mut ASKED_NEXT: Held<usize> = Held::new(0, (&raw const ASKED_NEXT).cast());
static mut FIRST_STRIKE: Held<Option<bool>> = Held::new(None, (&raw const FIRST_STRIKE).cast());

#[allow(dead_code)] // named only by `kani::stub`
fn next_damage(_: &mut GameState, _: &CardRegistry, first_strike_only: bool) {
    // SAFETY: a proof runs on one thread, and only this function writes ASKED_NEXT and FIRST_STRIKE.
    unsafe {
        *std::ptr::addr_of_mut!(ASKED_NEXT.value) += 1;
        *std::ptr::addr_of_mut!(FIRST_STRIKE.value) = Some(first_strike_only);
    }
}

/// An attacker of the first player's blocked by two of the second's, in
/// combat, none of its damage assigned yet.
fn blocked_by_two() -> (CardRegistry, GameState, ObjectId, [ObjectId; 2]) {
    let mut registry = CardRegistry::new();
    let blank = registry.register(Box::new(Blank));
    let mut state = crate::proofs::cards::new_game();
    let attacker = state.create_object(blank, PlayerId(0), Zone::Battlefield, Some(3), Some(3));
    let blockers = [
        state.create_object(blank, PlayerId(1), Zone::Battlefield, Some(1), Some(1)),
        state.create_object(blank, PlayerId(1), Zone::Battlefield, Some(1), Some(1)),
    ];
    let mut combat = CombatState::default();
    combat.attackers.insert(attacker, PlayerId(1));
    combat.blocker_assignments.insert(attacker, blockers.to_vec());
    combat.blocked_attackers.insert(attacker);
    state.combat = Some(combat);
    (registry, state, attacker, blockers)
}

/// The damage one blocker is assigned, answered (CR 510.1c): the
/// amounts offered are those from the least the rules allow up, and the
/// one chosen is recorded as the attacker's damage to that blocker, and
/// the step goes on with its damage (asking about the next division open,
/// or dealing it all, first strike's or the rest's as the question was);
/// an amount past those offered is refused, the question standing as it
/// was asked and nothing recorded. For a least of one, three amounts
/// offered, a question in either half of the step, and the reply each
/// harness's: 0 and 2 an amount offered, 3 one past them.
fn assigned(reply: u8) {
    let (registry, mut state, attacker, blockers) = blocked_by_two();
    let first_strike_only: bool = kani::any();
    state.awaiting_action = Some(AwaitingAction::ResolutionChoice {
        player: PlayerId(0),
        source: attacker,
        choice: ResolutionChoiceKind::AssignCombatDamage {
            description: String::new(),
            attacker,
            blocker: blockers[0],
            min: 1,
            max: 3,
            lethal: 1,
            options: vec![String::new(), String::new(), String::new()],
            first_strike_only,
        },
    });

    let applied = crate::engine::actions::choices::resolve_choice(
        &mut state, &ResolvedChoice::ChosenIndex(usize::from(reply), String::new()), &registry);

    // SAFETY: as in `next_damage`.
    let (asked, strike) = unsafe { (*std::ptr::addr_of!(ASKED_NEXT.value), *std::ptr::addr_of!(FIRST_STRIKE.value)) };
    let chosen = state.combat.as_ref().and_then(|c| c.chosen_damage.get(&attacker));
    if reply < 3 {
        assert!(matches!(applied, crate::engine::Applied::Continue));
        assert!(matches!(chosen.map(Vec::as_slice), Some([(b, amount)]) if *b == blockers[0] && *amount == 1 + u32::from(reply)));
        assert!(asked == 1 && strike == Some(first_strike_only));
    } else {
        assert!(matches!(applied, crate::engine::Applied::ReturnNow));
        assert!(matches!(&state.awaiting_action, Some(AwaitingAction::ResolutionChoice {
            player: PlayerId(0), source: s,
            choice: ResolutionChoiceKind::AssignCombatDamage { attacker: a, blocker: b, min: 1, first_strike_only: f, .. },
        }) if *s == attacker && *a == attacker && *b == blockers[0] && *f == first_strike_only));
        assert!(chosen.is_none_or(Vec::is_empty) && asked == 0);
    }
    std::mem::forget((registry, state));
}

/// The proofs of a division answered, one per reply.
macro_rules! each_division_reply {
    ($($name:ident: $reply:expr;)*) => {$(
        card_proof! {
            #[kani::stub(crate::combat::combat_damage_step, next_damage)]
            /// [`assigned`] for the reply of its name.
            fn $name() {
                assigned($reply);
            }
        }
    )*};
}

each_division_reply! {
    the_least_damage_offered_is_assigned: 0;
    the_most_damage_offered_is_assigned: 2;
    damage_past_that_offered_is_refused: 3;
}
