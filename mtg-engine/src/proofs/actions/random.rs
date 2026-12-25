//! The actions that leave something to chance, which a card proof's
//! `record_random` and `record_shuffle` stand in for: `choose_at_random`,
//! `GameState::shuffle` and `helpers::shuffle_library` (CR 701.20a), all of
//! them by way of `random_below`.
//!
//! What "at random" promises a player is that any of the candidates may be
//! the one, and that the choice is among them: never one twice, never one
//! that was not offered, and as many as asked for when there are that many.
//! The proofs here hold every action to that for every answer the random
//! numbers can give, with `random_below` standing in as any number below
//! its bound (its own proof shows it is one). That each answer is equally
//! likely is proved of a coin's two (`no_two_states_give_the_same_random_number`,
//! `a_coin_is_won_on_the_odd_numbers_alone`), and of a choice among more it is
//! the random numbers' own business, and not proved.

use crate::events::GameEvent;
use crate::ids::{ObjectId, PlayerId};
use crate::proofs::cards::new_game;
use crate::state::GameState;

/// Stands in for `GameState::random_below`: any number below `bound`.
#[allow(dead_code)] // named only by `kani::stub`
fn any_below(_: &mut GameState, bound: u64) -> u64 {
    assert!(bound > 0, "random_below needs a positive bound");
    let n: u64 = kani::any();
    kani::assume(n < bound);
    n
}

/// Up to four distinct ids: how many, and the ids.
fn some_ids() -> ([ObjectId; 4], usize) {
    let len: usize = kani::any();
    kani::assume(len <= 4);
    (core::array::from_fn(|i| ObjectId(10 + i as u64)), len)
}

/// Whether `items` holds each of `of` exactly once, and nothing else.
fn is_a_reordering(items: &[ObjectId], of: &[ObjectId]) -> bool {
    items.len() == of.len() && of.iter().all(|x| items.iter().filter(|y| *y == x).count() == 1)
}

#[kani::proof]
#[kani::unwind(3)]
/// `random_below(bound)` is below `bound`, for every state of the game's
/// random numbers and every bound but 0.
fn a_random_number_is_below_its_bound() {
    let mut state = new_game();
    state.rng_state = kani::any();
    let bound: u64 = kani::any();
    kani::assume(bound > 0);
    assert!(state.random_below(bound) < bound);
    std::mem::forget(state);
}

#[kani::proof]
#[kani::unwind(6)]
#[kani::stub(alloc::alloc::Global::grow_impl_runtime, crate::proofs::cards::no_growing)]
#[kani::stub(alloc::alloc::Global::deallocate_impl_runtime, crate::proofs::cards::no_freeing)]
#[kani::stub(crate::state::GameState::random_below, any_below)]
/// A shuffle (CR 701.20a) puts the same items in an order: each once, none
/// lost, none added; and any of them may come first. For up to four items.
fn a_shuffle_reorders_and_keeps_every_item() {
    let mut state = new_game();
    let (ids, len) = some_ids();
    let mut items = ids;
    state.shuffle(&mut items[..len]);
    assert!(is_a_reordering(&items[..len], &ids[..len]));
    kani::cover!(len == 4 && items[0] == ids[3], "the last first");
    std::mem::forget(state);
}

/// "Choose N at random", for `LEN` candidates: N of them, or all if there
/// are fewer, none twice and none not offered. The list is copied as it is
/// chosen from, and a copy of a length the solver leaves open is an
/// allocation of a size it leaves open, so each length has a proof of its
/// own.
fn choosing_at_random_from<const LEN: usize>() {
    let mut state = new_game();
    let ids: [ObjectId; LEN] = core::array::from_fn(|i| ObjectId(10 + i as u64));
    let n: usize = kani::any();
    kani::assume(n <= 4);

    let chosen = state.choose_at_random(&ids, n);

    assert!(chosen.len() == n.min(LEN));
    assert!(chosen.iter().all(|c| ids.contains(c)));
    assert!(chosen.iter().enumerate().all(|(i, c)| !chosen[..i].contains(c)));
    kani::cover!(n == 1 && LEN > 0 && chosen[0] == ids[LEN - 1], "the last chosen");
    std::mem::forget((state, chosen));
}

macro_rules! choosing_at_random {
    ($($name:ident: $len:literal,)*) => {$(
        #[kani::proof]
        #[kani::unwind(6)]
        #[kani::stub(alloc::alloc::Global::grow_impl_runtime, crate::proofs::cards::no_growing)]
        #[kani::stub(alloc::alloc::Global::deallocate_impl_runtime, crate::proofs::cards::no_freeing)]
        #[kani::stub(crate::state::GameState::random_below, any_below)]
        /// "Choose N at random", from that many candidates, N up to four.
        fn $name() {
            choosing_at_random_from::<$len>();
        }
    )*};
}

choosing_at_random! {
    choosing_at_random_from_none: 0,
    choosing_at_random_from_one: 1,
    choosing_at_random_from_two: 2,
    choosing_at_random_from_three: 3,
    choosing_at_random_from_four: 4,
}

/// "Shuffle your library" (CR 701.20a): that player's library holds the
/// same cards in an order, the other's is untouched, and the shuffle is
/// announced, once. For `who`'s library of `SIZE` cards, the other's empty.
fn shuffling<const SIZE: usize>(who: PlayerId) {
    let mut state = new_game();
    let ids: [ObjectId; SIZE] = core::array::from_fn(|i| ObjectId(10 + i as u64));
    let other = PlayerId(1 - who.0);
    state.get_player_mut(who).library_order = ids.to_vec();
    let theirs = state.get_player(other).library_order.clone();

    crate::cards::helpers::shuffle_library(&mut state, who);

    assert!(is_a_reordering(&state.get_player(who).library_order, &ids));
    assert!(state.get_player(other).library_order == theirs);
    assert!(matches!(state.events.as_slice(), [GameEvent::LibraryShuffled { player }] if *player == who));
    kani::cover!(SIZE > 1 && state.get_player(who).library_order.first() == ids.last(), "the last first");
    std::mem::forget((state, theirs));
}

/// A harness for each size of library and each player, both constants:
/// for a player the solver chose, the library shuffled is either player's,
/// every swap in it a write through a pointer to one of two buffers, and
/// with the size left open too the proof ran out of memory.
macro_rules! each_library_and_player {
    ($($name:ident: $size:literal),* $(,)?) => {$(
        mod $name {
            use crate::ids::PlayerId;
            #[kani::proof]
            #[kani::unwind(6)]
            #[kani::stub(alloc::alloc::Global::grow_impl_runtime, crate::proofs::cards::no_growing)]
            #[kani::stub(alloc::alloc::Global::deallocate_impl_runtime, crate::proofs::cards::no_freeing)]
            #[kani::stub(crate::state::GameState::random_below, super::any_below)]
            /// The proof above it, for a library of that many cards, the
            /// first player's.
            fn for_the_first_player() {
                super::shuffling::<$size>(PlayerId(0));
            }
            #[kani::proof]
            #[kani::unwind(6)]
            #[kani::stub(alloc::alloc::Global::grow_impl_runtime, crate::proofs::cards::no_growing)]
            #[kani::stub(alloc::alloc::Global::deallocate_impl_runtime, crate::proofs::cards::no_freeing)]
            #[kani::stub(crate::state::GameState::random_below, super::any_below)]
            /// The proof above it, for a library of that many cards, the
            /// second player's.
            fn for_the_second_player() {
                super::shuffling::<$size>(PlayerId(1));
            }
        }
    )*};
}

each_library_and_player! {
    shuffling_an_empty_library: 0,
    shuffling_a_library_of_one: 1,
    shuffling_a_library_of_two: 2,
    shuffling_a_library_of_three: 3,
    shuffling_a_library_of_four: 4,
}

#[kani::proof]
#[kani::unwind(3)]
/// "Flip a coin" (CR 705.2): the flip is won for some states of the game's
/// random numbers and lost for others, which is all a card proof's
/// `record_flip`, answering either, takes of it.
fn a_coin_flip_can_be_won_and_can_be_lost() {
    let mut state = new_game();
    state.rng_state = kani::any();
    let won = state.flip_coin();
    kani::cover!(won, "won");
    kani::cover!(!won, "lost");
    std::mem::forget(state);
}

#[kani::proof]
#[kani::solver(cadical)]
/// No two of the 2^64 states the random numbers can be in give the same
/// number, so each of the 2^64 numbers comes of one state and no more. For
/// any two states.
fn no_two_states_give_the_same_random_number() {
    let (one, another): (u64, u64) = (kani::any(), kani::any());
    kani::assume(one != another);
    assert!(GameState::random_after(one).1 != GameState::random_after(another).1);
}

/// Stands in for `GameState::random_after`: the number is any number, that of
/// a game whose state is `state`.
#[allow(dead_code)] // named only by `kani::stub`
fn any_number_after(state: u64) -> (u64, u64) {
    (state, state)
}

#[kani::proof]
#[kani::unwind(3)]
#[kani::stub(crate::state::GameState::random_after, any_number_after)]
/// "Equal likelihood that either side lands face up" (CR 705.1): a flip is
/// won on the odd numbers and on no other, which are half of them, and each
/// comes of one state (the proof above this one). So a coin is won from
/// exactly as many states as it is lost from. For any number.
fn a_coin_is_won_on_the_odd_numbers_alone() {
    let mut state = new_game();
    let number: u64 = kani::any();
    state.rng_state = number;
    let won = state.flip_coin();
    assert!(won == (number % 2 == 1));
    std::mem::forget(state);
}
