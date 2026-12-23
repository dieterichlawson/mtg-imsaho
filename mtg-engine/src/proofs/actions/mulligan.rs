//! The London mulligan (`actions::mulligan`, `engine::advance_mulligan_phase`,
//! CR 103.5): who is asked to declare, in what order, what a declaration
//! does, when the mulligans declared are taken and what each costs. Putting a
//! card into a library, shuffling and drawing stand in as recorded, each
//! its own proof (`library`, `simple_actions`).

use crate::proofs::held::Held;
use crate::cards::CardRegistry;
use crate::ids::PlayerId;
use crate::proofs::cards::{asked_for, card_proof, Act, Blank};
use crate::state::{AwaitingAction, GameState, LibraryPosition};
use crate::types::Zone;

/// How many times the mulligan phase was driven on.
static mut ADVANCED: Held<usize> = Held::new(0, (&raw const ADVANCED).cast());

#[allow(dead_code)] // named only by `kani::stub`
fn advanced(_: &mut GameState, _: &CardRegistry) {
    // SAFETY: a proof runs on one thread, and only this function writes ADVANCED.
    unsafe { *std::ptr::addr_of_mut!(ADVANCED.value) += 1 };
}

card_proof! {
    #[kani::stub(crate::engine::advance_mulligan_phase, advanced)]
    /// Keeping a hand (CR 103.5): the player asked has kept, and may take no
    /// further mulligan; nothing goes to the bottom, what the mulligans they
    /// took cost being there already; the next player in the round is asked;
    /// and the passes in a row start again. For either player asked, after 0
    /// to 6 mulligans, the other having declared one in this round or not.
    fn keeping_a_hand_costs_nothing_more() {
        let registry = CardRegistry::new();
        let mut state = crate::proofs::cards::new_game();
        let player = PlayerId(u8::from(kani::any::<bool>()));
        let taken: u32 = kani::any();
        kani::assume(taken <= 6);
        state.get_player_mut(player).mulligan_count = taken;
        state.awaiting_action = Some(AwaitingAction::MulliganDecision { player });
        state.mulligan_round_position = 0;
        state.consecutive_passes = 1;
        let other: bool = kani::any();
        if other {
            state.mulligans_declared.push(state.opponent(player));
        }

        let applied = crate::engine::actions::mulligan::mulligan_keep(&mut state, &registry);

        assert!(matches!(applied, crate::engine::Applied::Continue));
        assert!(state.get_player(player).mulligan_kept && state.get_player(player).mulligan_count == taken);
        assert!(state.pending_mulligan_bottoms.is_empty() && state.mulligans_declared.len() == usize::from(other));
        // SAFETY: as in `advanced`.
        assert!(state.mulligan_round_position == 1 && unsafe { *std::ptr::addr_of!(ADVANCED.value) } == 1);
        assert!(state.consecutive_passes == 0);
        std::mem::forget((registry, state));
    }
}

card_proof! {
    #[kani::stub(crate::engine::advance_mulligan_phase, advanced)]
    /// Declaring a mulligan (CR 103.5): the player asked has decided to take
    /// one more, after any the other has declared, and has not kept; no card
    /// moves until everyone has declared; and the next player in the round
    /// is asked. For either player asked, with a card in hand, after 0 to 6
    /// mulligans, the other having declared one in this round or not.
    fn a_mulligan_is_declared_before_it_is_taken() {
        let mut registry = CardRegistry::new();
        let blank = registry.register(Box::new(Blank));
        let mut state = crate::proofs::cards::new_game();
        let player = PlayerId(u8::from(kani::any::<bool>()));
        let card = state.create_object(blank, player, Zone::Hand, None, None);
        let taken: u32 = kani::any();
        kani::assume(taken <= 6);
        state.get_player_mut(player).mulligan_count = taken;
        state.awaiting_action = Some(AwaitingAction::MulliganDecision { player });
        state.mulligan_round_position = 0;
        let before = state.opponent(player);
        let other: bool = kani::any();
        state.mulligans_declared.reserve(2);
        if other {
            state.mulligans_declared.push(before);
        }

        let applied = crate::engine::actions::mulligan::mulligan_mull(&mut state, &registry);

        assert!(matches!(applied, crate::engine::Applied::Continue));
        assert!(asked_for(&[]));
        assert!(state.get_object(card).expect("an object").zone == Zone::Hand);
        assert!(state.get_player(player).mulligan_count == taken + 1 && !state.get_player(player).mulligan_kept);
        assert!(if other { state.mulligans_declared == [before, player] } else { state.mulligans_declared == [player] });
        assert!(state.pending_mulligan_bottoms.is_empty() && state.mulligan_round_position == 1);
        // SAFETY: as in `advanced`.
        assert!(unsafe { *std::ptr::addr_of!(ADVANCED.value) } == 1);
        std::mem::forget((registry, state));
    }
}

/// Taking a mulligan (CR 103.5): the player's hand goes into their
/// library, each card, the library is shuffled, and they draw seven
/// cards, of which they owe one to the bottom for each mulligan they
/// have taken, this one counted, after what is owed already. For `player`
/// with two cards in hand, the first to the seventh mulligan.
#[allow(dead_code)] // called only by the proofs
fn takes_a_mulligan(player: PlayerId) {
    let mut registry = CardRegistry::new();
    let blank = registry.register(Box::new(Blank));
    let mut state = crate::proofs::cards::new_game();
    let hand = [
        state.create_object(blank, player, Zone::Hand, None, None),
        state.create_object(blank, player, Zone::Hand, None, None),
    ];
    let taken: u32 = kani::any();
    kani::assume(1 <= taken && taken <= 7);
    state.get_player_mut(player).mulligan_count = taken;
    state.pending_mulligan_bottoms.reserve(2);
    let owed = (state.opponent(player), 1);
    state.pending_mulligan_bottoms.push(owed);

    crate::engine::actions::mulligan::take_mulligan(&mut state, player, &registry);

    assert!(asked_for(&[
        Act::ToLibrary(hand[0], LibraryPosition::Bottom),
        Act::ToLibrary(hand[1], LibraryPosition::Bottom),
        Act::Shuffle(player),
        Act::Draw(player, 7),
    ]));
    assert!(state.get_player(player).mulligan_count == taken && !state.get_player(player).mulligan_kept);
    assert!(state.pending_mulligan_bottoms.as_slice() == [owed, (player, taken as usize)]);
    std::mem::forget((registry, state, hand));
}

card_proof! {
    /// [`takes_a_mulligan`], the first player.
    fn a_mulligan_of_the_first_player_shuffles_the_hand_away_draws_seven_and_owes_a_card_for_each() {
        takes_a_mulligan(PlayerId(0));
    }
}

card_proof! {
    /// [`takes_a_mulligan`], the second player.
    fn a_mulligan_of_the_second_player_shuffles_the_hand_away_draws_seven_and_owes_a_card_for_each() {
        takes_a_mulligan(PlayerId(1));
    }
}

/// Stands in for `take_mulligan`, proved above: the player owes its cards.
#[allow(dead_code)] // named only by `kani::stub`
fn taken(state: &mut GameState, player: PlayerId, _: &CardRegistry) {
    let count = state.get_player(player).mulligan_count as usize;
    state.pending_mulligan_bottoms.push((player, count));
}

card_proof! {
    #[kani::stub(crate::engine::actions::mulligan::take_mulligan, taken)]
    /// The mulligan phase driven on (`advance_mulligan_phase`, CR 103.5):
    /// a player who still owes cards of their new hand to the bottom is
    /// asked for them, before anything else; else, of the players in turn
    /// order from the starting player, from where the round has got to, the
    /// first who has not kept declares, but for one who has taken seven
    /// mulligans, who has no card left and keeps; with none left in the
    /// round, those who declared a mulligan take it, all of them, in turn
    /// order, and the first is asked for the cards it costs, another round
    /// to follow from the starting player; and when nobody declared one the
    /// phase is over and nothing is asked. For the starting player either
    /// player, each player kept or not, after 0 to 7 mulligans, the round at
    /// either position or past both, each player before it having declared a
    /// mulligan or not, and cards owed by either player or by none.
    fn the_mulligan_phase_goes_round_until_nobody_takes_one() {
        let registry = CardRegistry::new();
        let mut state = crate::proofs::cards::new_game();
        let active = PlayerId(u8::from(kani::any::<bool>()));
        state.active_player = active;
        let in_turn = |pos: u8| PlayerId((active.0 + pos) % 2);
        let mut kept: [bool; 2] = [kani::any(), kani::any()];
        let count: [u32; 2] = [kani::any(), kani::any()];
        kani::assume(count[0] <= 7 && count[1] <= 7);
        for p in 0..2 {
            state.players[p].mulligan_kept = kept[p];
            state.players[p].mulligan_count = count[p];
        }
        let position: u8 = kani::any();
        kani::assume(position <= 2);
        state.mulligan_round_position = position;
        state.mulligans_declared = Vec::with_capacity(2);
        let mut declared = [false; 2];
        for pos in 0..position.min(2) {
            let p = in_turn(pos);
            if !kept[usize::from(p.0)] && count[usize::from(p.0)] > 0 && kani::any() {
                declared[usize::from(p.0)] = true;
                state.mulligans_declared.push(p);
            }
        }
        state.pending_mulligan_bottoms = Vec::with_capacity(3);
        let owing: bool = kani::any();
        let owed = (PlayerId(u8::from(kani::any::<bool>())), kani::any::<usize>());
        if owing {
            state.pending_mulligan_bottoms.push(owed);
        }

        crate::engine::advance_mulligan_phase(&mut state, &registry);

        let bottoms = |player: PlayerId, count: usize| matches!(state.awaiting_action,
            Some(AwaitingAction::BottomAfterMulligan { player: p, count: n }) if p == player && n == count);
        if owing {
            assert!(bottoms(owed.0, owed.1) && state.pending_mulligan_bottoms.is_empty());
            assert!(state.mulligan_round_position == position);
            std::mem::forget((registry, state));
            return;
        }
        // Who declares next, everyone in between who can take no more keeping.
        let mut asked = None;
        for pos in position..2 {
            let p = usize::from(in_turn(pos).0);
            if kept[p] {
                continue;
            }
            if count[p] < 7 {
                asked = Some(pos);
                break;
            }
            kept[p] = true;
        }
        for p in 0..2 {
            assert!(state.players[p].mulligan_kept == kept[p] && state.players[p].mulligan_count == count[p]);
        }
        if let Some(pos) = asked {
            assert!(matches!(state.awaiting_action, Some(AwaitingAction::MulliganDecision { player }) if player == in_turn(pos)));
            assert!(state.mulligan_round_position == pos);
            assert!(state.mulligans_declared.len() == usize::from(declared[0]) + usize::from(declared[1]));
        } else if declared[0] || declared[1] {
            let first = in_turn(u8::from(!declared[usize::from(active.0)]));
            let second = declared[0] && declared[1];
            assert!(bottoms(first, count[usize::from(first.0)] as usize));
            assert!(state.pending_mulligan_bottoms.len() == usize::from(second));
            if second {
                let other = in_turn(1);
                assert!(state.pending_mulligan_bottoms[0] == (other, count[usize::from(other.0)] as usize));
            }
            assert!(state.mulligans_declared.is_empty() && state.mulligan_round_position == 0);
        } else {
            assert!(state.awaiting_action.is_none() && state.mulligans_declared.is_empty());
        }
        std::mem::forget((registry, state));
    }
}
