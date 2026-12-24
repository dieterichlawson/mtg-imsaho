//! The enumerator the range tests play by (`common/every.rs`) plays every
//! combination once and no other, says how many, and fails where a game does.

#[path = "common/every.rs"]
mod every;
use every::{every, Every};
use std::cell::RefCell;

/// All that `game` returned, a combination each.
fn all<T>(game: impl Fn(&mut Every) -> T) -> Vec<T> {
    let seen = RefCell::new(Vec::new());
    let games = every("what a test of the enumerator asks for", |e| {
        let one = game(e);
        seen.borrow_mut().push(one);
    });
    let seen = seen.into_inner();
    assert_eq!(games, seen.len());
    seen
}

#[test]
fn every_combination_is_played_once() {
    let seen = all(|e| (e.of(3), e.yes(), e.one(&['a', 'b'])));
    let mut each = seen.clone();
    each.sort_unstable();
    each.dedup();
    assert_eq!((seen.len(), each.len()), (12, 12));
    assert_eq!(all(|e| e.number(-1..=2)), [-1, 0, 1, 2]);
    assert_eq!(all(|e| e.some(&[1, 2])), [vec![], vec![2], vec![1], vec![1, 2]]);
}

/// What is asked for later may depend on what was answered before: as many
/// targets as there are creatures, of each number of creatures.
#[test]
fn a_later_choice_may_depend_on_an_earlier_one() {
    let seen = all(|e| {
        let creatures = e.of(4);
        (creatures, (creatures > 0).then(|| e.of(creatures)))
    });
    assert_eq!(seen, [(0, None), (1, Some(0)), (2, Some(0)), (2, Some(1)), (3, Some(0)), (3, Some(1)), (3, Some(2))]);
}

/// A game that asks for nothing is one game.
#[test]
fn a_game_with_nothing_open_is_one_game() {
    assert_eq!(all(|_| ()).len(), 1);
}

#[test]
#[should_panic(expected = "the last of six")]
fn a_combination_that_fails_fails_the_range() {
    every("what a test of the enumerator asks for", |e| assert!(e.of(6) < 5, "the last of six"));
}

/// A game that is not decided by its answers has no combinations to play.
#[test]
#[should_panic(expected = "led to another choice than before")]
fn a_game_that_asks_differently_the_second_time_is_refused() {
    let times = RefCell::new(0);
    every("what a test of the enumerator asks for", |e| {
        *times.borrow_mut() += 1;
        let many = *times.borrow() + 1;
        e.of(many);
        e.of(2);
    });
}
