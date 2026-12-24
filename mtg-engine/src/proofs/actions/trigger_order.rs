//! The order in which abilities that triggered together go on the stack
//! (`triggers::process_pending_trigger_pushes`, CR 603.3b): the active
//! player's first, then the other's, each player's in the order they
//! choose, asked of them when it matters. What going on the stack does to
//! one trigger is `trigger_targets`' (`push_one_pending_trigger`), recorded
//! here; what an ordering question says of each trigger (its name, its
//! source's power and toughness, `order_question_words`) is display, stood
//! in for as nothing.

use crate::proofs::held::Held;
use crate::cards::{CardBehavior, CardData, CardRegistry, TriggerKind};
use crate::ids::{ObjectId, PlayerId};
use crate::proofs::cards::{card_proof, Blank};
use crate::state::{AwaitingAction, GameState, ResolutionChoiceKind};
use crate::triggers::{PendingTrigger, TriggerEvent};
use crate::types::Zone;

/// The triggers put on the stack, in order: each one's source and whether
/// it had been ordered by its controller already.
static mut PUSHED: Held<[Option<(ObjectId, bool)>; 3]> = Held::new([None; 3], (&raw const PUSHED).cast());
static mut PUSHED_N: Held<usize> = Held::new(0, (&raw const PUSHED_N).cast());

/// Stands in for `triggers::push_one_pending_trigger`: recorded.
#[allow(dead_code)] // each named only by `kani::stub`
fn pushed(_: &mut GameState, trigger: PendingTrigger, _: &CardRegistry) {
    // SAFETY: a proof runs on one thread, and only this function writes PUSHED and PUSHED_N.
    let (p, n) = unsafe { (&mut *std::ptr::addr_of_mut!(PUSHED.value), &mut *std::ptr::addr_of_mut!(PUSHED_N.value)) };
    assert!(*n < 3, "no more triggers than this proof queues");
    p[*n] = Some((trigger.source.id, trigger.ordered));
    *n += 1;
    std::mem::forget(trigger);
}
/// Stands in for `triggers::order_question_words`, the words of an
/// ordering question: a name for each trigger asked about, each nothing,
/// and no details.
#[allow(dead_code)]
fn no_words(_: &GameState, _: &CardRegistry, _: &[PendingTrigger], indices: &[usize]) -> (Vec<String>, Vec<crate::state::TriggerOrderOption>) {
    // Pushed, not `vec![String::new(); n]`, which clones each through the
    // general path, a tenth of what the proof of a question cost.
    let mut names = Vec::with_capacity(2);
    for _ in indices {
        names.push(String::new());
    }
    (names, Vec::new())
}

/// A board of three permanents, and the triggers `sources` names queued
/// as the collector files them, the first player active: each one's
/// source (0 and 1 the active player's, objects 1 and 2; 2 the other's,
/// 3), all ordered already if `ordered`, and of abilities told apart by
/// their descriptions if `described` (the first trigger's `c`, the
/// second's `d`), or all of one undescribed ability. Each trigger is an
/// upkeep's, or, if `blocked` names a card, its source's "becomes blocked
/// by a creature", the kth trigger's blocker the kth other permanent, and
/// the ability that card's.
///
/// A slice of sources walked with a plain loop, not a table of optional
/// rows walked with `flatten`: Kani follows a `Flatten` it is asked for
/// the next item of through every round its loop is unwound to, and
/// building the queues from the table so was most of what each proof of
/// them cost (655,000 steps, and out of memory at 3 GB; 226,000 so).
fn queues(sources: &[usize], ordered: bool, described: bool, blocked: Option<Box<dyn CardBehavior>>) -> (CardRegistry, GameState, [ObjectId; 3]) {
    let mut registry = CardRegistry::new();
    let by_blocker = blocked.is_some();
    let blank = registry.register(blocked.unwrap_or_else(|| Box::new(Blank)));
    let mut state = crate::proofs::cards::new_game();
    state.active_player = PlayerId(0);
    let ids = [
        state.create_object(blank, PlayerId(0), Zone::Battlefield, Some(1), Some(1)),
        state.create_object(blank, PlayerId(0), Zone::Battlefield, Some(1), Some(1)),
        state.create_object(blank, PlayerId(1), Zone::Battlefield, Some(1), Some(1)),
    ];
    let mut c = crate::triggers::collect::Collector::new(PlayerId(0));
    for (k, &source) in sources.iter().enumerate() {
        let controller = if source == 2 { PlayerId(1) } else { PlayerId(0) };
        let description = match (described, k) {
            (false, _) => String::new(),
            (true, 0) => "c".into(),
            (true, _) => "d".into(),
        };
        let event = if by_blocker { TriggerEvent::BecomesBlocked { blocker_id: ids[1 + k] } } else { TriggerEvent::Upkeep };
        c.emit(ids[source], blank, controller, description, event);
    }
    for t in c.ap.iter_mut().chain(c.nap.iter_mut()) {
        t.ordered = ordered;
    }
    // Each queue moved in whole, as the collector's lists are: drained a
    // trigger at a time, every trigger was copied twice more.
    state.pending_trigger_pushes_ap = std::mem::take(&mut c.ap);
    state.pending_trigger_pushes_nap = std::mem::take(&mut c.nap);
    std::mem::forget(c);
    (registry, state, ids)
}

/// A card whose "becomes blocked" ability reads what blocked it, as
/// Ashmouth Hound's does.
struct Reads;
impl CardBehavior for Reads {
    fn card_data(&self) -> CardData { Blank.card_data() }
    fn reads_its_event(&self, kind: &TriggerKind) -> bool { matches!(kind, TriggerKind::BecomesBlocked) }
}

/// The board of case `k`: 0, the active player's two triggers of
/// different sources; 1, two of one source and one ability; 2, one of the
/// active player's and one of the other's; 3, two of the active player's
/// already ordered; 4, the other player's two of different abilities of
/// one source, with nothing of the active player's; 5 and 6, the active
/// player's two of one source and one ability, each for a different
/// creature that blocked it, which the ability reads (5) or not (6).
fn case(k: usize) -> (CardRegistry, GameState, [ObjectId; 3]) {
    match k {
        0 => queues(&[0, 1], false, false, None),
        1 => queues(&[0, 0], false, false, None),
        2 => queues(&[0, 2], false, false, None),
        3 => queues(&[1, 0], true, false, None),
        4 => queues(&[2, 2], false, true, None),
        5 => queues(&[0, 0], false, false, Some(Box::new(Reads))),
        _ => queues(&[0, 0], false, false, Some(Box::new(Blank))),
    }
}

/// Abilities that triggered together put on the stack (CR 603.3b, 101.4):
/// the active player's first, then the other player's; a player's own
/// triggers in the order they choose, so with two or more that can be
/// told apart (of different sources, or different abilities of one, or of
/// one ability of one source that reads what set it off, set off by
/// different objects, `PendingTrigger::told_by`), and not yet ordered, they are
/// asked the order, of exactly those, nothing going on the stack until
/// they answer; with only interchangeable ones, or ones they have ordered
/// already, each goes on front first, unasked. For each of the cases
/// [`case`] builds.
fn processed(k: usize) {
    let (registry, mut state, ids) = case(k);

    crate::triggers::process_pending_trigger_pushes(&mut state, &registry);

    // SAFETY: as in `pushed`.
    let (p, n) = unsafe { (*std::ptr::addr_of!(PUSHED.value), *std::ptr::addr_of!(PUSHED_N.value)) };
    match k {
        0 | 4 | 5 => {
            let (player, ap) = if k == 4 { (PlayerId(1), false) } else { (PlayerId(0), true) };
            assert!(n == 0);
            assert!(matches!(&state.awaiting_action, Some(AwaitingAction::ResolutionChoice {
                player: p, choice: ResolutionChoiceKind::ChooseTriggerOrder { ap_queue, indices, options, .. }, ..
            }) if *p == player && *ap_queue == ap && indices.as_slice() == [0, 1] && options.len() == 2));
            let queued = if ap { &state.pending_trigger_pushes_ap } else { &state.pending_trigger_pushes_nap };
            assert!(queued.len() == 2);
        }
        _ => {
            let expected: [Option<(ObjectId, bool)>; 3] = match k {
                1 | 6 => [Some((ids[0], false)), Some((ids[0], false)), None],
                2 => [Some((ids[0], false)), Some((ids[2], false)), None],
                _ => [Some((ids[1], true)), Some((ids[0], true)), None],
            };
            assert!(n == 2 && p == expected && state.awaiting_action.is_none());
            assert!(state.pending_trigger_pushes_ap.is_empty() && state.pending_trigger_pushes_nap.is_empty());
        }
    }
    std::mem::forget((registry, state));
}

/// The proofs of the triggers put on the stack, one per case.
macro_rules! each_queue {
    ($($name:ident: $case:expr;)*) => {$(
        card_proof! {
            #[kani::stub(crate::triggers::push_one_pending_trigger, pushed)]
            #[kani::stub(crate::triggers::order_question_words, no_words)]
            /// [`processed`] for the case of its name.
            fn $name() {
                processed($case);
            }
        }
    )*};
}

each_queue! {
    two_triggers_of_the_active_player_from_two_sources_are_asked_their_order: 0;
    two_triggers_of_one_ability_of_one_source_go_on_unasked: 1;
    the_active_players_trigger_goes_on_before_the_other_players: 2;
    triggers_already_ordered_go_on_in_their_order_unasked: 3;
    two_triggers_of_the_other_player_of_two_abilities_are_asked_their_order: 4;
    two_triggers_of_one_ability_of_one_source_for_two_blockers_are_asked_their_order: 5;
    two_triggers_of_one_ability_that_reads_no_blocker_go_on_unasked: 6;
}

/// The active player's queue as `process_pending_trigger_pushes` found it
/// after an ordering answer, each trigger's source and whether it had been
/// ordered, and how many times it was called.
static mut QUEUED: Held<[Option<(ObjectId, bool)>; 2]> = Held::new([None; 2], (&raw const QUEUED).cast());
static mut PROCESSED: Held<usize> = Held::new(0, (&raw const PROCESSED).cast());

/// Stands in for `triggers::process_pending_trigger_pushes`, proved above:
/// the queue recorded.
#[allow(dead_code)] // each named only by `kani::stub`
fn processed_after(state: &mut GameState, _: &CardRegistry) {
    let q = &state.pending_trigger_pushes_ap;
    assert!(q.len() <= 2, "no more triggers than this proof queues");
    // SAFETY: as in `pushed`, for QUEUED and PROCESSED.
    unsafe {
        *std::ptr::addr_of_mut!(QUEUED.value) = [q.first().map(|t| (t.source.id, t.ordered)), q.get(1).map(|t| (t.source.id, t.ordered))];
        *std::ptr::addr_of_mut!(PROCESSED.value) += 1;
    }
}
#[allow(dead_code)]
fn no_log_name(_: &PendingTrigger, _: &CardRegistry, _: &GameState) -> String {
    String::new()
}

/// The order of two triggers of the active player's answered (CR 603.3b,
/// `resolve_choice` of `ChooseTriggerOrder`): with the whole order, each
/// trigger offered exactly once, they are put back at the front of the
/// queue in that order, each marked as ordered (so none is asked about
/// again), and the queue goes on; with one of them, it goes on the stack
/// now, and the queue goes on with the rest, which asks again if it must;
/// anything else (an order naming one twice or leaving one out, one past
/// those offered) is refused, the question standing as it was asked and
/// the queue as it was. The reply each harness's: 0 and 1 the whole order
/// either way round, 2 one twice, 3 one left out, 4 and 5 one of them, 6
/// one past them.
fn order_answered(reply: u8) {
    let (registry, mut state, ids) = case(0);
    state.awaiting_action = Some(AwaitingAction::ResolutionChoice {
        player: PlayerId(0),
        source: ids[0],
        choice: ResolutionChoiceKind::ChooseTriggerOrder {
            description: String::new(),
            options: vec![String::new(), String::new()],
            ap_queue: true,
            indices: vec![0, 1],
            details: Vec::new(),
        },
    });
    let answer = match reply {
        0 => crate::actions::ResolvedChoice::ChosenOrder(vec![0, 1]),
        1 => crate::actions::ResolvedChoice::ChosenOrder(vec![1, 0]),
        2 => crate::actions::ResolvedChoice::ChosenOrder(vec![1, 1]),
        3 => crate::actions::ResolvedChoice::ChosenOrder(vec![0]),
        k => crate::actions::ResolvedChoice::ChosenIndex(usize::from(k - 4), String::new()),
    };

    let applied = crate::engine::actions::choices::resolve_choice(&mut state, &answer, &registry);

    // SAFETY: as in `pushed`.
    let (queued, processed, p, n) = unsafe { (
        *std::ptr::addr_of!(QUEUED.value), *std::ptr::addr_of!(PROCESSED.value),
        *std::ptr::addr_of!(PUSHED.value), *std::ptr::addr_of!(PUSHED_N.value),
    ) };
    match reply {
        0 | 1 => {
            let (a, b) = if reply == 0 { (ids[0], ids[1]) } else { (ids[1], ids[0]) };
            assert!(matches!(applied, crate::engine::Applied::Continue));
            assert!(n == 0 && processed == 1 && queued == [Some((a, true)), Some((b, true))]);
        }
        4 | 5 => {
            let (chosen, rest) = if reply == 4 { (ids[0], ids[1]) } else { (ids[1], ids[0]) };
            assert!(matches!(applied, crate::engine::Applied::Continue));
            assert!(n == 1 && p[0] == Some((chosen, false)));
            assert!(processed == 1 && queued == [Some((rest, false)), None]);
        }
        _ => {
            assert!(matches!(applied, crate::engine::Applied::ReturnNow));
            assert!(matches!(&state.awaiting_action, Some(AwaitingAction::ResolutionChoice {
                player: PlayerId(0),
                choice: ResolutionChoiceKind::ChooseTriggerOrder { ap_queue: true, indices, .. }, ..
            }) if indices.as_slice() == [0, 1]));
            let q = &state.pending_trigger_pushes_ap;
            assert!(n == 0 && processed == 0 && q.len() == 2);
            assert!(q[0].source.id == ids[0] && !q[0].ordered && q[1].source.id == ids[1] && !q[1].ordered);
        }
    }
    std::mem::forget((registry, state, answer));
}

/// The proofs of an ordering answered, one per reply.
macro_rules! each_order_answer {
    ($($name:ident: $reply:expr;)*) => {$(
        card_proof! {
            #[kani::stub(crate::triggers::push_one_pending_trigger, pushed)]
            #[kani::stub(crate::triggers::process_pending_trigger_pushes, processed_after)]
            #[kani::stub(crate::triggers::PendingTrigger::log_name, no_log_name)]
            /// [`order_answered`] for the reply of its name.
            fn $name() {
                order_answered($reply);
            }
        }
    )*};
}

each_order_answer! {
    the_order_given_is_the_order_the_triggers_go_on: 0;
    the_order_given_reversed_is_the_order_the_triggers_go_on: 1;
    an_order_naming_a_trigger_twice_is_refused: 2;
    an_order_leaving_a_trigger_out_is_refused: 3;
    the_first_trigger_chosen_goes_on_now: 4;
    the_second_trigger_chosen_goes_on_now: 5;
    a_trigger_past_those_offered_is_refused: 6;
}
