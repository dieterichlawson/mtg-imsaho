//! A permanent that may enter as a copy of a creature (Evil Twin, CR
//! 614.12a, 707.9): its entry waits on the choice, which is asked before
//! anything else looks at the board (`replacement::
//! process_pending_entry_choices`) and, answered, finishes the entry
//! (`record_entry_choice`). What the permanent is once it has entered as
//! a copy is Evil Twin's own proof; the answer itself is `answering`'s; and
//! who is asked, and among which creatures, is played on the engine itself
//! (`rules_in_force_16_3::every_evil_twin_asks_its_controller_among_all_
//! the_creatures_there_before_it_enters`).
//!
//! Not proved here: an entry that is one of several put onto the
//! battlefield in one event (`GameState::put_onto_battlefield_together`,
//! #1064, #1065), which waits for every answer of its event and then
//! enters with the rest. `tests/enters_as_copy.rs` and
//! `tests/cards_complex_creatures.rs` play those.

use crate::cards::CardRegistry;
use crate::ids::{ObjectId, PlayerId};
use crate::proofs::cards::{asked_for, card_proof, Act, Blank};
use crate::state::EnterAsCopyChoice;
use crate::types::Zone;

/// The answer recorded and the entry finished (`record_entry_choice`, CR
/// 614.12a, 110.2): the permanent holds the answer (a copy of the creature
/// chosen, or declined), is no longer waiting on a choice (every other
/// permanent waiting still is), and is put onto the battlefield, under
/// the player its entry was to give it to if `held` names one, and
/// otherwise as it enters by default (its owner's control). For an entry
/// that is no part of a held event of several, either answer,
/// another permanent waiting or none, and `held` a constant of each
/// harness: left to the solver, the map it is held in was taken apart
/// every way a map of it might be.
fn recording(held: Option<PlayerId>) {
    let mut registry = CardRegistry::new();
    let blank = registry.register(Box::new(Blank));
    let mut state = crate::proofs::cards::new_game();
    let entering = state.create_object(blank, PlayerId(0), Zone::Stack, Some(0), Some(0));
    let copied = state.create_object(blank, PlayerId(1), Zone::Battlefield, Some(2), Some(2));
    let waiting = state.create_object(blank, PlayerId(1), Zone::Stack, Some(0), Some(0));
    let other_waits: bool = kani::any();
    state.pending_entry_choices.reserve(2);
    state.pending_entry_choices.push(entering);
    if other_waits {
        state.pending_entry_choices.push(waiting);
    }
    if let Some(p) = held {
        state.pending_entry_controllers.insert(entering, p);
    }
    let choice = if kani::any() { EnterAsCopyChoice::Copy(copied) } else { EnterAsCopyChoice::Declined };

    crate::replacement::record_entry_choice(&mut state, entering, choice, &registry);

    assert!(state.get_object(entering).expect("on the board").entering_copy_choice == choice);
    let one = [waiting];
    let still: &[ObjectId] = if other_waits { &one } else { &[] };
    assert!(state.pending_entry_choices.as_slice() == still);
    assert!(state.pending_entry_controllers.is_empty() && state.pending_entry_batches.is_empty());
    assert!(match held {
        Some(p) => asked_for(&[Act::MoveUnder(entering, Zone::Battlefield, p)]),
        None => asked_for(&[Act::Move(entering, Zone::Battlefield)]),
    });
    std::mem::forget((registry, state, choice));
}

card_proof! {
    /// [`recording`] of an entry with no controller held for it.
    fn an_entry_choice_recorded_finishes_the_entry_under_its_owner() {
        recording(None);
    }
}

card_proof! {
    /// [`recording`] of an entry held for the other player's control.
    fn an_entry_choice_recorded_finishes_the_entry_under_the_controller_held() {
        recording(Some(PlayerId(1)));
    }
}
