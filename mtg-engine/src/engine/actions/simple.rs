//! Actions that need no ceremony: priority, lands, discards, conceding.

use super::super::Applied;
use crate::cards::CardRegistry;
use crate::events::GameEvent;
use crate::ids::{ObjectId, PlayerId};
use crate::state::{AwaitingAction, GameState, LogLevel};
use crate::types::Zone;
use super::super::*;

pub(crate) fn pass_priority(state: &mut GameState, _registry: &CardRegistry) -> Applied {
        let player = state.priority_player.unwrap_or(state.active_player);
        state.events.push(GameEvent::PriorityPassed { player });
        state.log(LogLevel::Debug, format!("p{} passes priority", player.0));
        state.consecutive_passes += 1;
    Applied::Continue
}

pub(crate) fn play_land(state: &mut GameState, object_id: ObjectId, registry: &CardRegistry) -> Applied {
        let player = state.priority_player.expect("PlayLand requires priority");
        state.move_object(object_id, Zone::Battlefield, registry);
        // Remove from library order if somehow there (shouldn't be, it's in hand).
        state.get_player_mut(player).land_plays_remaining -= 1;
        state.events.push(GameEvent::LandPlayed {
            player,
            object: object_id,
        });
        // EnteredBattlefield is now emitted by move_object. The land keeps
        // `summoning_sick`, the mark of every permanent that came under its
        // controller's control this turn: only a creature is restricted by
        // it (`has_summoning_sickness`, CR 302.6), and a land that is made
        // one the turn it is played is.
        let name = card_name(&state, registry, object_id);
        state.log(LogLevel::Info, format!("p{} played {}", player.0, name));
        state.consecutive_passes = 0;
    Applied::Continue
}

pub(crate) fn discard_cards(state: &mut GameState, cards: &[ObjectId], registry: &CardRegistry) -> Applied {
        let is_hand_size = matches!(&state.awaiting_action,
            Some(AwaitingAction::DiscardToHandSize { .. }));
        // One line per card, written by `discard_card` itself — the loop used
        // to log a second set of lines here, so every discard appeared twice.
        for &card_id in cards {
            if is_hand_size {
                state.discard_card_for(card_id, "cleanup", registry);
            } else {
                state.discard_card(card_id, registry);
            }
        }
        state.awaiting_action = None;
        // CR 514.2-514.3a: with the hand down to size, the rest of the
        // cleanup step.
        if is_hand_size {
            crate::engine::finish_cleanup(state, registry);
        }
    Applied::Continue
}

pub(crate) fn concede(state: &mut GameState, _registry: &CardRegistry) -> Applied {
    lose_to_act(state, crate::events::LossReason::Conceded)
}

/// `player` concedes, whoever is being asked something (CR 104.3a). Not one
/// who is not in the game.
pub(crate) fn player_concedes(state: &mut GameState, player: PlayerId, _registry: &CardRegistry) -> Applied {
    if usize::from(player.0) < state.players.len() {
        lose_at_once(state, player, crate::events::LossReason::Conceded);
    }
    Applied::Continue
}

/// The harness ending the game against the seat to act (#742): the same
/// loss as a concede, recorded as what it was.
pub(crate) fn forfeit(state: &mut GameState, _registry: &CardRegistry) -> Applied {
    lose_to_act(state, crate::events::LossReason::Forfeited)
}

fn lose_to_act(state: &mut GameState, reason: crate::events::LossReason) -> Applied {
        // The player being asked, not the one holding priority. CR 104.3a
        // lets a concede in at any decision point and `LegalActions::permits`
        // admits it at every prompt, but at a prompt priority is `None` (the
        // whole mulligan phase, a declaration) or belongs to the other player
        // (a blocker prompt) — so this conceded nobody, or the wrong
        // somebody, and the game carried on. A harness forfeiting a stalled
        // seat at its mulligan was a silent no-op followed by the same prompt
        // forever (issue #559).
        if let Some(player) = state.player_to_act() {
            lose_at_once(state, player, reason);
        }
    Applied::Continue
}

/// CR 104.3a: a player who concedes leaves the game immediately, so the game
/// ends now, not at the next state-based check, which a pending resolution
/// choice or trigger target is asked before (#764).
fn lose_at_once(state: &mut GameState, player: PlayerId, reason: crate::events::LossReason) {
    state.player_loses(player, reason);
    state.end_game_if_decided();
}
