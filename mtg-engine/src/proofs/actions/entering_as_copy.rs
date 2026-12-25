//! A permanent that may enter as a copy of a creature (Evil Twin, CR
//! 614.12a, 707.5), and one that others would each have enter as a copy of
//! them (two unlike Essences of the Wild, CR 616.1c): its entry waits on the
//! choice, which is asked before anything else looks at the board
//! (`replacement::process_pending_entry_choices`) and, answered, finishes the
//! entry (`record_entry_choice`). What the permanent is once it has entered as
//! a copy is Evil Twin's own proof; the answer itself is `answering`'s; and
//! the question is played over a range on the engine itself, in
//! `rules_in_force_16_3` and `rules_in_force_19`.
//!
//! Not proved here: an entry that is one of several put onto the
//! battlefield in one event (`GameState::put_onto_battlefield_together`,
//! #1064, #1065), which waits for every answer of its event and then
//! enters with the rest. `tests/enters_as_copy.rs` and
//! `tests/cards_complex_creatures.rs` play those.

use crate::proofs::held::Held;
use crate::actions::Target;
use crate::cards::{CardBehavior, CardData, CardRegistry};
use crate::ids::{ObjectId, PlayerId};
use crate::proofs::cards::{asked_for, card_proof, Act, Blank};
use crate::state::{AwaitingAction, EnterAsCopyChoice, GameState, PendingEffect};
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

/// Whether each of the board's objects 2 and 3 is a creature: any answer
/// where the proof has not said.
static mut CREATURE: Held<[Option<bool>; 2]> = Held::new([None; 2], (&raw const CREATURE).cast());

/// Stands in for `GameState::is_creature` (`predicates`): what the proof has
/// said of objects 2 and 3, or any answer, the same each time.
#[allow(dead_code)] // each named only by `kani::stub`
fn creature(_: &GameState, id: ObjectId, _: &CardRegistry) -> bool {
    let i = match id.0 {
        2 => 0,
        3 => 1,
        _ => panic!("an object this proof does not ask about"),
    };
    // SAFETY: a proof runs on one thread, and only this function names
    // CREATURE once the engine is called.
    let answers = unsafe { &mut *std::ptr::addr_of_mut!(CREATURE.value) };
    *answers[i].get_or_insert_with(kani::any::<bool>)
}

/// What the entry was told, once.
static mut TOLD: Held<Option<EnterAsCopyChoice>> = Held::new(None, (&raw const TOLD).cast());

#[allow(dead_code)]
fn entry_recorded(state: &mut GameState, object: ObjectId, choice: EnterAsCopyChoice, _: &CardRegistry) {
    // SAFETY: as in `creature`, for TOLD.
    let t = unsafe { &mut *std::ptr::addr_of_mut!(TOLD.value) };
    assert!(t.is_none(), "told once");
    *t = Some(choice);
    state.pending_entry_choices.retain(|&id| id != object);
}

/// The question asked, once: whom, for which permanent, among which, up to
/// two and how many, and whether it may be declined.
type Question = (PlayerId, ObjectId, [Option<ObjectId>; 2], usize, bool);
static mut ASKED: Held<Option<Question>> = Held::new(None, (&raw const ASKED).cast());

fn told() -> (Option<EnterAsCopyChoice>, Option<Question>) {
    // SAFETY: as in `entry_recorded` and `asked`; both are plain values.
    unsafe { (*std::ptr::addr_of!(TOLD.value), *std::ptr::addr_of!(ASKED.value)) }
}

/// Stands in for `helpers::present_target_choice` (`choosing_targets` proves
/// it): recorded, and a question left waiting, as asking leaves. The real one
/// asks nothing of a single option that may not be declined, and applies it
/// there and then: this must not be asked that.
#[allow(dead_code, clippy::too_many_arguments)]
fn asked(
    state: &mut GameState, source: ObjectId, player: PlayerId, options: Vec<Target>, effect: PendingEffect, _: &str, optional: bool, _: &CardRegistry,
) {
    assert!(options.len() > 1 || optional && options.len() == 1, "asked with a choice to make");
    let id = |i: usize| match options.get(i) {
        Some(Target::Object(o)) => Some(*o),
        _ => None,
    };
    assert!(matches!(effect, PendingEffect::EnterAsCopy { object } if object == source), "of what enters");
    // SAFETY: as in `entry_recorded`, for ASKED.
    let a = unsafe { &mut *std::ptr::addr_of_mut!(ASKED.value) };
    assert!(a.is_none(), "asked once");
    *a = Some((player, source, [id(0), id(1)], options.len(), optional));
    state.awaiting_action = Some(AwaitingAction::DeclareAttackers);
    std::mem::forget((options, effect));
}

/// What another object is to a permanent that may enter as a copy.
#[derive(Clone, Copy, PartialEq)]
enum Other {
    /// Not on the battlefield, and a creature or not.
    Elsewhere,
    /// On the battlefield, and no creature.
    NoCreature,
    Creature,
}

/// A permanent waiting on what it enters as, asked (`process_pending_
/// entry_choices`, CR 614.12a, 707.5): its controller is asked whether
/// it enters as a copy of a creature, and of which, among exactly the
/// creatures on the battlefield, in the board's order (a choice and not
/// a target, so none is left out for hexproof or protection), and may
/// decline, with one to copy as with two; with no creature there to copy,
/// it enters as its printed self, unasked; and one waiting that is no
/// longer anywhere is passed over. For a permanent either player's waiting
/// behind one gone, and two other objects, whose they are open. What the
/// two are is a constant of each harness: left open, how many there are to
/// copy was too, and the proof ran over seven gigabytes.
fn which_is_copied(others: [Other; 2]) {
    let mut registry = CardRegistry::new();
    let blank = registry.register(Box::new(Blank));
    let twin = registry.register(Box::new(super::tokens::Twin));
    let mut state = crate::proofs::cards::new_game();
    let controller = PlayerId(u8::from(kani::any::<bool>()));
    let entering = state.create_object(twin, controller, Zone::Stack, Some(0), Some(0));
    let mut expected = [None; 2];
    let mut n = 0;
    for (i, &other) in others.iter().enumerate() {
        let zone = if other == Other::Elsewhere { Zone::Graveyard } else { Zone::Battlefield };
        let id = state.create_object(blank, PlayerId(u8::from(kani::any::<bool>())), zone, Some(1), Some(1));
        if other != Other::Elsewhere {
            // SAFETY: as in `creature`, which has not been asked yet.
            unsafe { (*std::ptr::addr_of_mut!(CREATURE.value))[i] = Some(other == Other::Creature) };
        }
        if other == Other::Creature {
            expected[n] = Some(id);
            n += 1;
        }
    }
    state.pending_entry_choices.reserve(2);
    state.pending_entry_choices.push(ObjectId(9));
    state.pending_entry_choices.push(entering);

    crate::replacement::process_pending_entry_choices(&mut state, &registry);

    if n == 0 {
        assert!(told() == (Some(EnterAsCopyChoice::Declined), None) && state.pending_entry_choices.is_empty());
    } else {
        assert!(told() == (None, Some((controller, entering, expected, n, true))));
        assert!(state.pending_entry_choices.as_slice() == [entering]);
    }
    assert!(asked_for(&[]), "nothing enters but as it is recorded");
    std::mem::forget((registry, state));
}

/// "Creatures you control enter as a copy of this creature", under a name of
/// its own, and whether it says so of what enters here. What Essence of the
/// Wild itself answers, and what enters as a copy of which, is
/// `tests/rules_in_force_1.rs`'s.
struct Essence { name: &'static str, has_it: bool }

impl CardBehavior for Essence {
    fn card_data(&self) -> CardData {
        CardData { name: self.name.into(), ..CardData::default() }
    }
    fn has_enter_as_a_copy_of_it(&self, _: &GameState, _: ObjectId, _: ObjectId, _: PlayerId, _: &CardRegistry) -> bool {
        self.has_it
    }
}

/// The two permanents that may have a creature enter as a copy of them: which
/// are on the battlefield, and which have it do so; and whether they are two
/// of one card, and then of the same face or not.
struct Two { there: [bool; 2], has_it: [bool; 2], alike: bool, turned: bool }

/// A permanent waiting because others may have it enter as a copy of them,
/// asked (`process_pending_entry_choices`). CR 616.1c: "If any of the
/// replacement and/or prevention effects would cause an object to become a
/// copy of another object as it enters the battlefield, one of them must be
/// chosen." So with two that would, and would make unlike copies, the
/// player under whose control it enters is asked which, among the two in
/// the board's order, and may not decline; with one, or with two whose
/// copies would be the same (CR 707.2), nobody is asked, and it enters. For
/// a creature entering of either player's; the two permanents are a constant
/// of each harness.
fn which_applies_last(two: &Two) {
    let mut registry = CardRegistry::new();
    let blank = registry.register(Box::new(Blank));
    let one = registry.register(Box::new(Essence { name: "Essence", has_it: two.has_it[0] }));
    let other = registry.register(Box::new(Essence { name: "Other Essence", has_it: two.has_it[1] }));
    let mut state = crate::proofs::cards::new_game();
    let controller = PlayerId(u8::from(kani::any::<bool>()));
    let entering = state.create_object(blank, controller, Zone::Stack, Some(0), Some(0));
    let zone = |i: usize| if two.there[i] { Zone::Battlefield } else { Zone::Graveyard };
    let first = state.create_object(one, controller, zone(0), Some(6), Some(6));
    let second = state.create_object(if two.alike { one } else { other }, controller, zone(1), Some(6), Some(6));
    state.get_object_mut(second).expect("made above").is_transformed = two.turned;
    state.pending_entry_choices.reserve(2);
    state.pending_entry_choices.push(entering);

    crate::replacement::process_pending_entry_choices(&mut state, &registry);

    if two.there == [true; 2] && two.has_it == [true; 2] && (!two.alike || two.turned) {
        assert!(told() == (None, Some((controller, entering, [Some(first), Some(second)], 2, false))));
        assert!(state.pending_entry_choices.as_slice() == [entering]);
        assert!(asked_for(&[]), "it does not enter before the answer");
    } else {
        assert!(told() == (None, None) && state.pending_entry_choices.is_empty());
        assert!(asked_for(&[Act::Move(entering, Zone::Battlefield)]));
    }
    std::mem::forget((registry, state));
}

/// The proofs of `process_pending_entry_choices`, for each board. Not
/// `card_proof!`, whose recorder of a question leaves none waiting: the loop
/// asking it would ask again.
macro_rules! each_entry {
    ($($name:ident: $proof:ident($board:expr);)*) => {$(
        #[kani::proof]
        #[kani::unwind(7)]
        #[kani::stub(std::fmt::format, crate::proofs::cards::no_format)]
        #[kani::stub(crate::state::GameState::obj_name, crate::proofs::cards::no_name)]
        #[kani::stub(alloc::alloc::Global::grow_impl_runtime, crate::proofs::cards::no_growing)]
        #[kani::stub(alloc::alloc::Global::deallocate_impl_runtime, crate::proofs::cards::no_freeing)]
        #[kani::stub(crate::state::GameState::log, crate::proofs::cards::no_log)]
        #[kani::stub(crate::state::GameState::is_creature, creature)]
        #[kani::stub(crate::state::GameState::move_object, crate::proofs::cards::record_move)]
        #[kani::stub(crate::replacement::record_entry_choice, entry_recorded)]
        #[kani::stub(crate::cards::helpers::present_target_choice, asked)]
        /// [`which_is_copied`], or [`which_applies_last`], of this board.
        fn $name() { $proof($board); }
    )*};
}

each_entry! {
    a_permanent_with_nothing_there_to_copy_enters_unasked: which_is_copied([Other::Elsewhere, Other::Elsewhere]);
    a_permanent_with_a_first_that_is_no_creature_there_enters_unasked: which_is_copied([Other::NoCreature, Other::Elsewhere]);
    a_permanent_with_a_second_that_is_no_creature_there_enters_unasked: which_is_copied([Other::Elsewhere, Other::NoCreature]);
    a_permanent_with_two_that_are_no_creatures_there_enters_unasked: which_is_copied([Other::NoCreature, Other::NoCreature]);
    a_permanent_that_may_enter_as_a_copy_of_the_first_alone_is_asked: which_is_copied([Other::Creature, Other::Elsewhere]);
    a_permanent_that_may_enter_as_a_copy_of_the_second_alone_is_asked: which_is_copied([Other::Elsewhere, Other::Creature]);
    a_permanent_that_may_enter_as_a_copy_of_the_first_and_not_the_second_is_asked: which_is_copied([Other::Creature, Other::NoCreature]);
    a_permanent_that_may_enter_as_a_copy_of_the_second_and_not_the_first_is_asked: which_is_copied([Other::NoCreature, Other::Creature]);
    a_permanent_that_may_enter_as_a_copy_of_either_is_asked_which: which_is_copied([Other::Creature, Other::Creature]);
    a_permanent_two_unlike_effects_would_make_a_copy_is_asked_which_and_may_not_decline:
        which_applies_last(&Two { there: [true, true], has_it: [true, true], alike: false, turned: false });
    a_permanent_two_faces_of_one_card_would_make_a_copy_is_asked_which_and_may_not_decline:
        which_applies_last(&Two { there: [true, true], has_it: [true, true], alike: true, turned: true });
    a_permanent_two_of_one_card_would_make_a_copy_enters_unasked:
        which_applies_last(&Two { there: [true, true], has_it: [true, true], alike: true, turned: false });
    a_permanent_the_first_of_two_would_make_a_copy_enters_unasked:
        which_applies_last(&Two { there: [true, true], has_it: [true, false], alike: false, turned: false });
    a_permanent_the_second_of_two_would_make_a_copy_enters_unasked:
        which_applies_last(&Two { there: [true, true], has_it: [false, true], alike: false, turned: false });
    a_permanent_one_that_is_gone_would_have_made_a_copy_enters_unasked:
        which_applies_last(&Two { there: [false, true], has_it: [true, true], alike: false, turned: false });
}
