//! Every combination of a stated range, played on the engine as it ships.
//!
//! A proof over a range either leaves the values open to a prover or plays
//! every combination of them. This plays them: a game asks for each value
//! it leaves open ([`Every::of`] and the rest), and [`every`] plays it once
//! for each way of answering all it asks, in order, the values asked for
//! later free to depend on those before. Nothing is drawn at random and
//! nothing is left out but what the game itself says is no combination,
//! and how many were played is printed with the range, on one line that
//! `scripts/native-rows.py` keeps:
//!
//! `every: TEST | RANGE | games N`
//!
//! Used as `#[path = "common/every.rs"] mod every;`.
#![allow(dead_code)] // no test asks for a value in all of these ways

/// The answers given so far, each with how many there were to choose from.
pub struct Every {
    taken: Vec<(usize, usize)>,
    at: usize,
}

impl Every {
    /// A number below `n`: each of them, a game each.
    pub fn of(&mut self, n: usize) -> usize {
        assert!(n > 0, "a choice of nothing");
        if self.at == self.taken.len() {
            self.taken.push((0, n));
        }
        let (now, of) = self.taken[self.at];
        assert_eq!(of, n, "the same answers led to another choice than before");
        self.at += 1;
        now
    }

    /// No, and yes.
    pub fn yes(&mut self) -> bool {
        self.of(2) == 1
    }

    /// Each of these.
    pub fn one<T: Clone>(&mut self, of: &[T]) -> T {
        of[self.of(of.len())].clone()
    }

    /// Each number from the first to the last, both among them.
    pub fn number(&mut self, range: std::ops::RangeInclusive<i32>) -> i32 {
        let many = usize::try_from(range.end() - range.start() + 1).expect("a range the right way round");
        range.start() + i32::try_from(self.of(many)).expect("a number of the range")
    }

    /// Each set of these, the empty one first.
    pub fn some<T: Clone>(&mut self, of: &[T]) -> Vec<T> {
        of.iter().filter(|_| self.yes()).cloned().collect()
    }
}

/// Play `game` for every combination of what it asks for, and print the
/// range it is said to be of and how many games that was. A combination
/// that fails is named, by the place of each answer among its choices.
///
/// `range` says what every combination of is played, in words that are true
/// as they stand, with no `|` in them.
pub fn every(range: &str, game: impl Fn(&mut Every)) -> usize {
    let mut e = Every { taken: Vec::new(), at: 0 };
    let mut games = 0;
    loop {
        e.at = 0;
        let played = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| game(&mut e)));
        if let Err(why) = played {
            let taken: Vec<usize> = e.taken[..e.at].iter().map(|&(now, _)| now).collect();
            eprintln!("every: this combination fails: {taken:?}");
            std::panic::resume_unwind(why);
        }
        assert_eq!(e.at, e.taken.len(), "the same answers led to fewer choices than before");
        games += 1;
        while e.taken.last().is_some_and(|&(now, of)| now + 1 == of) {
            e.taken.pop();
        }
        match e.taken.last_mut() {
            Some((now, _)) => *now += 1,
            None => break,
        }
    }
    println!("every: {} | {range} | games {games}", std::thread::current().name().unwrap_or("?"));
    games
}
