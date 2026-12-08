//! Machine-checked proofs about the engine, run with [Kani].
//!
//! Nothing here is compiled by `cargo build`, and `scripts/prove.sh` runs
//! it. One part is compiled by `cargo test` as well:
//! `proofs::through_the_stack`, whose every harness plays one game with
//! nothing left open, is run as a test too, of the engine as it is built
//! for a game and not as it is built for Kani. Each `#[kani::proof]` is
//! a theorem over *every* input inside its stated bounds, not a sample of
//! them: a passing proof means no input in that space breaks the property,
//! and a failing one comes back with the input that does.
//!
//! Each property is stated against a specification written from the
//! Comprehensive Rules, in the proof's own file, and never against the
//! function under proof, so a proof cannot pass by restating the
//! implementation. `docs/plans/formal-verification.md` is the plan these
//! belong to, and lists what each proof covers and what it does not.
//!
//! [Kani]: https://model-checking.github.io/kani/

#[cfg(kani)]
mod actions;
#[cfg(kani)]
mod engine_under_card;
#[cfg(kani)]
mod held;
#[cfg(kani)]
mod cards;
#[cfg(kani)]
mod kind_map;
#[cfg(kani)]
mod decide;
#[cfg(kani)]
mod mana_payment;
mod plain;
mod through_the_stack;
#[cfg(kani)]
mod vec_map;
