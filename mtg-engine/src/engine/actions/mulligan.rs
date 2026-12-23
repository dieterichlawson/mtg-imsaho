//! The mulligan phase: keeping, mulliganing, and bottoming.

use super::super::Applied;
use crate::cards::CardRegistry;
use crate::ids::{ObjectId, PlayerId};
use crate::state::{AwaitingAction, GameState, LogLevel};
use crate::types::Zone;
use super::super::*;

/// The player asked keeps their hand (CR 103.5): "the remaining cards become
/// that player's opening hand, and that player may not take any further
/// mulligans".
pub(crate) fn mulligan_keep(state: &mut GameState, registry: &CardRegistry) -> Applied {
        let player = match &state.awaiting_action {
            Some(AwaitingAction::MulliganDecision { player }) => *player,
            _ => panic!("MulliganKeep without MulliganDecision awaiting"),
        };
        keep_hand(state, player);
        // Advance the within-round position past this player.
        state.mulligan_round_position += 1;
        advance_mulligan_phase(&mut *state, registry);
        state.consecutive_passes = 0;
    Applied::Continue
}

/// `player`'s hand is their opening hand, by their own declaration or
/// because they may take no further mulligan.
pub(crate) fn keep_hand(state: &mut GameState, player: PlayerId) {
    let mull_count = state.get_player(player).mulligan_count;
    state.log(LogLevel::Event,
        format!("p{} keeps ({} mulligan{})", player.0, mull_count,
            if mull_count == 1 { "" } else { "s" }));
    state.get_player_mut(player).mulligan_kept = true;
}

/// The player asked declares that they will take a mulligan (CR 103.5).
/// Declares only: "once each player has made a declaration, all players who
/// decided to take mulligans do so at the same time", which is
/// `take_mulligan`, called by `advance_mulligan_phase` at the end of the
/// round. The count moves now, since the declaration is what the players
/// still to declare are told.
pub(crate) fn mulligan_mull(state: &mut GameState, registry: &CardRegistry) -> Applied {
        let player = match &state.awaiting_action {
            Some(AwaitingAction::MulliganDecision { player }) => *player,
            _ => panic!("MulliganMull without MulliganDecision awaiting"),
        };
        state.get_player_mut(player).mulligan_count += 1;
        let mull_count = state.get_player(player).mulligan_count;
        // The hand this mulligan leads to. No mulligan is offered past the
        // seventh, which leads to none, so it is never below that (issue
        // #321).
        let keeps = crate::state::OPENING_HAND_SIZE.saturating_sub(mull_count as usize);
        state.log(LogLevel::Event, format!("p{} mulligans to {keeps}", player.0));
        state.mulligans_declared.push(player);
        state.mulligan_round_position += 1;
        advance_mulligan_phase(&mut *state, registry);
        state.consecutive_passes = 0;
    Applied::Continue
}

/// `player` takes the mulligan they declared (CR 103.5): "a player shuffles
/// the cards in their hand back into their library, draws a new hand of
/// cards equal to their starting hand size, then puts a number of those
/// cards equal to the number of times that player has taken a mulligan on
/// the bottom of their library in any order". The last part is theirs to
/// choose, and is owed here, to be asked for before anyone declares again.
pub(crate) fn take_mulligan(state: &mut GameState, player: PlayerId, registry: &CardRegistry) {
    let hand_ids: Vec<ObjectId> = state.objects_in_zone(Zone::Hand, player)
        .iter().map(|o| o.id).collect();
    for id in &hand_ids {
        state.put_into_library(*id, crate::state::LibraryPosition::Bottom, registry);
    }
    crate::cards::helpers::shuffle_library(&mut *state, player);
    let _ = draw_cards(&mut *state, player, 7, registry);
    let owed = (state.get_player(player).mulligan_count as usize).min(crate::state::OPENING_HAND_SIZE);
    state.pending_mulligan_bottoms.push((player, owed));
}

pub(crate) fn bottom_cards(state: &mut GameState, cards: &[ObjectId], registry: &CardRegistry) -> Applied {
        // The right number, all from the hand, none of them twice — asked
        // of the prompt the engine is actually offering rather than
        // re-derived here. This was three assertions rebuilding what
        // `SetPrompt::accepts` says in one line, and the count they checked
        // was the raw `count` rather than the clamped one the prompt asks
        // for. `LegalActions::permits` refuses a bad answer before it gets
        // this far (issue #567); reaching here with one is an engine bug,
        // not a seat's, which is what an assertion is for.
        let prompt = crate::engine::legal::awaiting::pending_set_prompt(state)
            .filter(|p| p.kind == crate::actions::SetPromptKind::BottomAfterMulligan)
            .expect("BottomCards without BottomAfterMulligan awaiting");
        assert!(prompt.accepts(cards),
            "BottomCards: {cards:?} is not a legal answer to a prompt for {} of {:?}",
            prompt.min, prompt.options);
        let (player, count) = (prompt.player, cards.len());
        // Move each card from hand to library and append to the bottom, in
        // the order given (so `cards[0]` ends up bottom-most of the group).
        for &card_id in cards {
            state.put_into_library(card_id, crate::state::LibraryPosition::Bottom, registry);
        }
        // Bottoming is a hidden action — the opponent must not see which
        // specific cards were sent to the bottom. Log only the count.
        state.log(LogLevel::Event,
            format!("p{} bottomed {} card{}", player.0, count,
                if count == 1 { "" } else { "s" }));
        state.awaiting_action = None;
        advance_mulligan_phase(&mut *state, registry);
        state.consecutive_passes = 0;
    Applied::Continue
}
