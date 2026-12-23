//! The shape of every prompt the engine can park in `awaiting_action`: a
//! choice offers real things (CR 608.2d, 101.4), and a turn-based-action
//! prompt sits in the step that raises it with the state that step
//! guarantees (CR 703, 508.1, 509.1, 514.1, 103.4). Core tier: a prompt is
//! its own decision point and nothing moves while it is up.

use super::{player_ok, Violations};
use crate::actions::Target;
use crate::cards::CardRegistry;
use crate::ids::{ObjectId, PlayerId};
use crate::state::{AwaitingAction, GameState, OPENING_HAND_SIZE, PendingEffect, ResolutionChoiceKind};
use crate::types::{CardType, ManaSymbol, Step, Zone};

fn distinct(ids: &[ObjectId], what: &str, v: &mut Violations) {
    let mut seen = std::collections::HashSet::new();
    for id in ids {
        if !seen.insert(*id) {
            v.push(format!("{what} lists #{} twice", id.0));
        }
    }
}

fn on_battlefield(state: &GameState, id: ObjectId) -> bool {
    state.get_object(id).is_some_and(|o| o.zone == Zone::Battlefield)
}

fn pools_empty(state: &GameState, what: &str, v: &mut Violations) {
    for p in &state.players {
        if !p.mana_pool.is_empty() {
            v.push(format!("{what}: p{} has mana floating (CR 500.5)", p.id.0));
        }
    }
}

pub(super) fn check_core(state: &GameState, registry: &CardRegistry, v: &mut Violations) {
    let Some(awaiting) = &state.awaiting_action else { return };
    let active = state.active_player;
    match awaiting {
        AwaitingAction::ResolutionChoice { player, source, choice } => {
            check_choice(state, registry, *player, *source, choice, v);
        }
        AwaitingAction::DeclareAttackers => {
            let w = "attackers prompt";
            if state.step != Step::DeclareAttackers {
                v.push(format!("{w} in {:?} (CR 508.1)", state.step));
            }
            if state.combat.is_some() {
                v.push(format!("{w} with combat state already present"));
            }
            if state.priority_player != Some(active) {
                v.push(format!("{w} but priority is {:?}, not the active player's", state.priority_player));
            }
            tba_common(state, w, v);
            if state.combat_damage_step_pending || !state.end_of_combat_exiles.is_empty() {
                v.push(format!("{w} with leftovers from a previous combat"));
            }
        }
        AwaitingAction::DeclareBlockers { defending_player } => {
            let w = "blockers prompt";
            let d = *defending_player;
            if state.step != Step::DeclareBlockers {
                v.push(format!("{w} in {:?} (CR 509.1)", state.step));
            }
            if !player_ok(state, d) || d != state.opponent(active) {
                v.push(format!("{w} for p{} who is not the defending player (CR 506.2)", d.0));
            }
            if state.priority_player != Some(d) {
                v.push(format!("{w} but priority is {:?}, not the defender's", state.priority_player));
            }
            tba_common(state, w, v);
            match &state.combat {
                None => v.push(format!("{w} with no combat")),
                Some(c) => {
                    if c.attackers.is_empty() || !c.any_attackers_declared {
                        v.push(format!("{w} with no attackers declared (CR 508.8)"));
                    }
                    if c.attackers.values().any(|p| *p != d) {
                        v.push(format!("{w} but an attacker attacks someone other than p{}", d.0));
                    }
                    if c.blocker_assignments.values().any(|b| !b.is_empty())
                        || !c.blocked_attackers.is_empty() || !c.blocking_creatures.is_empty()
                        || !c.dealt_first_strike.is_empty()
                    {
                        v.push(format!("{w} but blocks or damage are already recorded"));
                    }
                }
            }
            if state.combat_damage_step_pending {
                v.push(format!("{w} with a second damage step pending"));
            }
        }
        AwaitingAction::DiscardToHandSize { player, discard_count } => {
            let w = "discard-to-hand-size prompt";
            if state.step != Step::Cleanup {
                v.push(format!("{w} in {:?} (CR 514.1)", state.step));
            }
            if *player != active {
                v.push(format!("{w} for p{}; it is p{}'s cleanup", player.0, active.0));
            }
            // CR 514.1, 514.3: the discard is the cleanup step's first act,
            // and nobody receives priority in the step but after a
            // state-based action or a trigger, which come after it.
            if let Some(p) = state.priority_player {
                v.push(format!("{w} with p{} holding priority (CR 514.3)", p.0));
            }
            tba_common(state, w, v);
            if state.combat.is_some() {
                v.push(format!("{w} with combat state present"));
            }
            if player_ok(state, *player) {
                let hand = state.objects_in_zone(Zone::Hand, *player).len();
                if *discard_count == 0 || hand != discard_count + 7 {
                    v.push(format!("{w} asks for {discard_count} discards from a hand of {hand} (CR 514.1)"));
                }
            }
        }
        AwaitingAction::MulliganDecision { player } | AwaitingAction::BottomAfterMulligan { player, .. } => {
            mulligan_shape(state, v);
            if player_ok(state, *player) {
                let ps = state.get_player(*player);
                let hand = state.objects_in_zone(Zone::Hand, *player).len();
                let taken = ps.mulligan_count as usize;
                // CR 103.5: each mulligan draws seven and puts one more card
                // than the last on the bottom, so a player declares holding
                // what is left and bottoms out of the seven.
                let held = match awaiting {
                    AwaitingAction::MulliganDecision { .. } => OPENING_HAND_SIZE.saturating_sub(taken),
                    _ => OPENING_HAND_SIZE,
                };
                if hand != held {
                    v.push(format!("mulligan prompt for p{} holding {hand} cards after {taken} mulligans (CR 103.5)", player.0));
                }
                if ps.mulligan_kept {
                    v.push(format!("mulligan prompt for p{} who already kept", player.0));
                }
                match awaiting {
                    AwaitingAction::MulliganDecision { .. } => {
                        if taken >= OPENING_HAND_SIZE {
                            v.push(format!("p{} asked to declare after {taken} mulligans (CR 103.5)", player.0));
                        }
                        if !state.pending_mulligan_bottoms.is_empty() {
                            v.push("a declaration asked for before the last mulligans are finished (CR 103.5)".into());
                        }
                        if state.mulligans_declared.contains(player) {
                            v.push(format!("p{} asked to declare twice in one round (CR 103.5)", player.0));
                        }
                    }
                    AwaitingAction::BottomAfterMulligan { count, .. } => {
                        if *count != taken || *count == 0 {
                            v.push(format!("bottoming prompt for p{}: bottom {count} after {taken} mulligans", player.0));
                        }
                        if !state.mulligans_declared.is_empty() {
                            v.push("bottoming while mulligans are being declared (CR 103.5)".into());
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

/// What every in-turn turn-based-action prompt guarantees (CR 703.3, 500.2).
fn tba_common(state: &GameState, w: &str, v: &mut Violations) {
    if !state.stack.is_empty() {
        v.push(format!("{w} with {} entries on the stack (CR 500.2)", state.stack.len()));
    }
    if !state.pending_triggers.is_empty() || !state.pending_trigger_pushes_ap.is_empty()
        || !state.pending_trigger_pushes_nap.is_empty()
    {
        v.push(format!("{w} with triggers still queued"));
    }
    if state.pending_spell_cast.is_some() || state.pending_ability_effect.is_some() || state.resolving_spell.is_some() {
        v.push(format!("{w} with a cast or resolution in progress"));
    }
    pools_empty(state, w, v);
}

/// CR 103: the opening-hand phase is turn 1 before anything has happened.
fn mulligan_shape(state: &GameState, v: &mut Violations) {
    let w = "mulligan phase";
    if state.turn_number != 1 || !state.is_first_turn || state.step != Step::Untap {
        v.push(format!("{w} on turn {} in {:?}", state.turn_number, state.step));
    }
    if state.priority_player.is_some() {
        v.push(format!("{w} with a priority holder"));
    }
    // A game can end here — a concede or a harness forfeit at the keep or
    // bottom prompt (CR 104.3a) — and the position it ended in is a valid
    // final one (CR 104.1), as a game ended mid-resolution is (#675). The
    // result and the loss are checked against each other in `turn.rs`;
    // rejecting them here made every such final save "an invalid game
    // state" to `--resume`, not a finished game (issue #765).
    let over = state.result.is_some();
    if !state.stack.is_empty() || state.combat.is_some() {
        v.push(format!("{w} with a stack or combat"));
    }
    if !state.until_end_of_turn.is_empty() || !state.control_effects.is_empty() {
        v.push(format!("{w} with effects in force"));
    }
    tba_common(state, w, v);
    for obj in state.objects_in_id_order() {
        if obj.is_token || !matches!(obj.zone, Zone::Library | Zone::Hand) {
            v.push(format!("{w}: {} (#{}) is a {} in {:?}", obj.name, obj.id.0,
                if obj.is_token { "token" } else { "card" }, obj.zone));
        }
    }
    for p in &state.players {
        if p.mulligan_count as usize > OPENING_HAND_SIZE {
            v.push(format!("{w}: p{} has taken {} mulligans (CR 103.5)", p.id.0, p.mulligan_count));
        }
        if (p.lost && !over) || p.has_drawn_from_empty || p.land_plays_remaining != 1 {
            v.push(format!("{w}: p{} already has turn state (lost={}, drew from empty={}, land plays={}, mulligans={})",
                p.id.0, p.lost, p.has_drawn_from_empty, p.land_plays_remaining, p.mulligan_count));
        }
    }
    for (p, c) in &state.pending_mulligan_bottoms {
        if !player_ok(state, *p) || *c > OPENING_HAND_SIZE {
            v.push(format!("{w}: queued bottoming of {c} for p{}", p.0));
        }
    }
    for p in &state.mulligans_declared {
        if player_ok(state, *p) && (state.get_player(*p).mulligan_kept || state.get_player(*p).mulligan_count == 0) {
            v.push(format!("{w}: p{} is to take a mulligan they did not declare", p.0));
        }
    }
}

fn check_choice(state: &GameState, registry: &CardRegistry, player: crate::ids::PlayerId, source: ObjectId,
                choice: &ResolutionChoiceKind, v: &mut Violations) {
    use ResolutionChoiceKind as K;
    // The answer resumes the effect from this source (a card's
    // `resolve_card_effect`, an entry, a search), so it is an object the
    // allocator handed out — the prompt half of #1062.
    if source.0 >= state.next_object_id {
        v.push(format!("prompt from #{} which is at or past next_object_id {}", source.0, state.next_object_id));
    }
    // CR 608.2: the answer is routed back through two copies of the source
    // id (the prompt's and the choice's); they name the same object.
    let inner = match choice {
        K::ChooseTarget { effect: PendingEffect::CardEffect { source_id, .. }, .. }
        | K::ChooseTarget { effect: PendingEffect::EnterAsCopy { object: source_id }, .. }
        | K::ChooseTarget { effect: PendingEffect::TokenAttacks { source_id, .. }, .. }
        | K::ChooseFromLibrary { source_id, .. }
        | K::ChooseCardName { source_id, .. }
        | K::DividePermanentsIntoPiles { source_id, .. }
        | K::ChoosePile { source_id, .. }
        | K::ChooseExileFromGraveyard { source_id, .. } => Some(*source_id),
        K::YesNo { source_card, .. } => Some(*source_card),
        K::PayOrNot { source_spell_id, .. } => Some(*source_spell_id),
        _ => None,
    };
    if let Some(inner) = inner {
        if inner != source {
            v.push(format!("prompt from #{} carries a choice for #{} (CR 608.2)", source.0, inner.0));
        }
    }
    if let K::ChooseCardType { controller, .. } = choice {
        if *controller != player {
            v.push(format!("card-type prompt for p{} answered by p{}", controller.0, player.0));
        }
    }
    // A choice out of a library offers one copy of each card: the zone is
    // hidden and shuffled afterwards (CR 701.19a), so "which copy" is no
    // choice (#673). Hand-rolled searches kept listing every copy (#692).
    let library_options: Vec<ObjectId> = match choice {
        K::ChooseTarget { options, .. } => options.iter()
            .filter_map(|t| if let crate::actions::Target::Object(id) = t { Some(*id) } else { None })
            .collect(),
        K::ChooseFromLibrary { options, .. } => options.clone(),
        _ => Vec::new(),
    };
    let mut library_cards = std::collections::HashSet::new();
    for id in library_options {
        if let Some(o) = state.get_object(id).filter(|o| o.zone == Zone::Library) {
            if !library_cards.insert(o.card_id) {
                v.push(format!("library choice offers two copies of {} (#{}) — one per card (#673)", o.name, id.0));
            }
        }
    }
    match choice {
        K::ChooseTarget { options, optional, effect, .. } => {
            let w = "target prompt";
            // The options are in the zone the effect acts on (CR 608.2d):
            // permanents for destroy, creatures for the rest, one's own for
            // a sacrifice (CR 701.17a), a creature or planeswalker for damage.
            let zone_rule = match effect {
                PendingEffect::Destroy { .. } => Some(("destroy", false, false)),
                PendingEffect::DestroyCreature { .. } => Some(("destroy-creature", true, false)),
                PendingEffect::DebuffUntilEOT { .. } => Some(("debuff", true, false)),
                PendingEffect::CantBlockThisTurn { .. } => Some(("can't-block", true, false)),
                PendingEffect::EnterAsCopy { .. } => Some(("enter-as-copy", true, false)),
                PendingEffect::SacrificeCreature { .. } => Some(("sacrifice", true, true)),
                _ => None,
            };
            if let Some((what, creature, own)) = zone_rule {
                for t in options {
                    match t {
                        Target::Object(id) => {
                            let Some(o) = state.get_object(*id) else { continue };
                            if o.zone != Zone::Battlefield {
                                v.push(format!("{what} prompt offers #{} in {:?} (CR 608.2d)", id.0, o.zone));
                            } else if creature && !state.is_creature(*id, registry) {
                                v.push(format!("{what} prompt offers #{} which is no creature", id.0));
                            } else if own && o.controller != player {
                                v.push(format!("{what} prompt offers #{} which p{} does not control (CR 701.17a)", id.0, player.0));
                            }
                        }
                        other => v.push(format!("{what} prompt offers {other:?}")),
                    }
                }
            }
            if let PendingEffect::DealDamage { .. } = effect {
                for t in options {
                    if let Target::Object(id) = t {
                        let ok = state.get_object(*id).is_none_or(|o| o.zone == Zone::Battlefield
                            && (state.is_creature(*id, registry) || state.has_card_type(*id, CardType::Planeswalker, registry)));
                        if !ok {
                            v.push(format!("damage prompt offers #{} which is no battlefield creature or planeswalker", id.0));
                        }
                    }
                }
            }
            if let PendingEffect::TokenAttacks { .. } = effect {
                for t in options {
                    let ok = match t {
                        Target::Player(p) => *p != player && player_ok(state, *p) && !state.get_player(*p).lost,
                        Target::Object(w) => state.get_object(*w).is_none_or(|o| o.zone == Zone::Battlefield
                            && o.controller != player && state.has_card_type(*w, CardType::Planeswalker, registry)),
                        Target::Illegal => true,
                    };
                    if !ok {
                        v.push(format!("token-attacks prompt offers {t:?} which is no opponent or opposing planeswalker (CR 508.4b)"));
                    }
                }
            }
            for (i, t) in options.iter().enumerate() {
                match t {
                    Target::Object(id) if state.get_object(*id).is_none() => v.push(format!("{w} offers missing #{}", id.0)),
                    Target::Player(p) if !player_ok(state, *p) => v.push(format!("{w} offers p{} who is not a player", p.0)),
                    Target::Illegal => v.push(format!("{w} offers an Illegal target")),
                    _ => {}
                }
                if options[..i].contains(t) {
                    v.push(format!("{w} offers {t:?} twice"));
                }
            }
            match effect {
                PendingEffect::LegendRuleKeep { player: p2, legend_name } => {
                    // CR 704.5j: the prompt is exactly the duplicate group.
                    if *p2 != player || *optional {
                        v.push(format!("legend-rule prompt for p{} answered by p{}, optional={optional}", p2.0, player.0));
                    }
                    let offered: std::collections::BTreeSet<ObjectId> = options.iter()
                        .filter_map(|t| match t { Target::Object(id) => Some(*id), _ => None })
                        .collect();
                    // The group is everything sharing the offered legends'
                    // face name (the prompt's label is a display string).
                    let face = offered.iter().next().map(|id| state.name_of(*id, registry)).unwrap_or_default();
                    let group: std::collections::BTreeSet<ObjectId> = state.objects_in_id_order().into_iter()
                        .filter(|o| o.zone == Zone::Battlefield && o.controller == player
                            && state.name_of(o.id, registry) == face && state.is_legendary(o.id, registry))
                        .map(|o| o.id)
                        .collect();
                    if offered.len() != options.len() || offered != group || group.len() < 2 {
                        v.push(format!("legend-rule prompt for {legend_name:?} offers {offered:?} but the duplicate group is {group:?} (CR 704.5j)"));
                    }
                }
                PendingEffect::AttachTargetToPendingTrigger => {
                    // CR 603.3d: the prompt is for the trigger the answer will pop.
                    let q = if state.pending_trigger_pushes_ap.is_empty() {
                        &state.pending_trigger_pushes_nap
                    } else {
                        &state.pending_trigger_pushes_ap
                    };
                    match q.first() {
                        None => v.push("trigger-target prompt with no queued trigger".into()),
                        Some(t) => {
                            if t.source.id != source || t.source.controller != player || !t.source.chosen_targets.is_empty() {
                                v.push(format!("trigger-target prompt for #{} (p{}) but the queue's front is #{} (p{}, {} targets)",
                                    source.0, player.0, t.source.id.0, t.source.controller.0, t.source.chosen_targets.len()));
                            }
                        }
                    }
                    if *optional || options.len() < 2 {
                        v.push(format!("trigger-target prompt with {} options, optional={optional}", options.len()));
                    }
                    if player != state.active_player && !state.pending_trigger_pushes_ap.is_empty() {
                        v.push("the non-active player is choosing a trigger target while the active player's triggers wait (CR 603.3b)".into());
                    }
                }
                PendingEffect::TokenAttacks { token_id, remaining, .. } => {
                    if !state.get_object(*token_id).is_some_and(|o| o.zone == Zone::Battlefield && o.controller == player) {
                        v.push(format!("token-attacks prompt for #{} which p{} does not control on the battlefield", token_id.0, player.0));
                    }
                    if state.combat.is_none() {
                        v.push("token-attacks prompt outside combat".into());
                    }
                    distinct(remaining, "token-attacks prompt", v);
                    if remaining.contains(token_id) {
                        v.push("token-attacks prompt lists the token among the remaining ones".into());
                    }
                }
                _ => {}
            }
        }
        K::ChooseCardFromHand { player: p, cards, remaining, .. } => {
            let w = "hand prompt";
            if *p != player {
                v.push(format!("{w} for p{} answered by p{}", p.0, player.0));
            }
            if *remaining == 0 {
                v.push(format!("{w} with nothing left to choose"));
            }
            distinct(cards, w, v);
            for c in cards {
                if !state.get_object(*c).is_some_and(|o| o.zone == Zone::Hand && o.owner == *p) {
                    v.push(format!("{w} offers #{} which is not in p{}'s hand", c.0, p.0));
                }
            }
        }
        K::ChooseFromLibrary { options, searcher, .. } => {
            distinct(options, "library prompt", v);
            for o in options {
                library_option(state, *searcher, *o, "library prompt", v);
            }
        }
        K::ChooseFromLookedAt { looked_at, .. } => {
            distinct(looked_at, "looked-at prompt", v);
            for r in looked_at {
                match state.get_object(*r) {
                    None => v.push(format!("looked-at prompt offers missing #{}", r.0)),
                    Some(o) if o.is_token => v.push(format!("looked-at prompt offers token #{}", r.0)),
                    // CR 701.16a: looking moves nothing — the cards are still
                    // in the library until the answer.
                    _ => library_option(state, player, *r, "looked-at prompt", v),
                }
            }
        }
        K::DividePermanentsIntoPiles { permanents, target_player, .. } => {
            let w = "pile prompt";
            distinct(permanents, w, v);
            if !player_ok(state, *target_player) {
                v.push(format!("{w} for p{} who is not a player", target_player.0));
            }
            for id in permanents {
                if !state.get_object(*id).is_some_and(|o| o.zone == Zone::Battlefield && o.controller == *target_player) {
                    v.push(format!("{w} lists #{} which p{} does not control on the battlefield (CR 700.3c)", id.0, target_player.0));
                }
            }
        }
        K::ChoosePile { pile_1, pile_2, .. } => {
            let w = "pile choice";
            distinct(pile_1, w, v);
            distinct(pile_2, w, v);
            for id in pile_1 {
                if pile_2.contains(id) {
                    v.push(format!("{w}: #{} is in both piles (CR 700.3a)", id.0));
                }
            }
            for id in pile_1.iter().chain(pile_2) {
                if !on_battlefield(state, *id) {
                    v.push(format!("{w}: #{} is not on the battlefield (CR 700.3c)", id.0));
                }
            }
            if pile_1.is_empty() && pile_2.is_empty() {
                v.push(format!("{w} between two empty piles"));
            }
        }
        K::PayOrNot { spell_id, source_spell_id, cost, .. } => {
            // The spell asked about is on the stack; the one asking is resolving.
            if !state.stack.iter().any(|e| e.as_spell() == Some(*spell_id)) {
                v.push(format!("pay-or-not prompt for #{} which is not on the stack", spell_id.0));
            }
            if state.resolving_spell != Some(*source_spell_id) {
                v.push(format!("pay-or-not prompt from #{} which is not the resolving spell", source_spell_id.0));
            }
            if cost.symbols.iter().any(|s| matches!(s, ManaSymbol::X)) {
                v.push("pay-or-not prompt with an unannounced X".into());
            }
        }
        K::AssignCombatDamage { attacker, blocker, min, max, lethal, options, .. } => {
            let w = "combat-damage division prompt";
            // CR 510.1c: the attacking player divides one attacker's
            // damage, a blocker at a time, and is asked only where the
            // amount is theirs to choose.
            if min >= max {
                v.push(format!("{w} offers {min}..={max}, which is no choice"));
            }
            if options.len() as u64 != u64::from(max.saturating_sub(*min)) + 1 {
                v.push(format!("{w} with {} options for the amounts {min}..={max}", options.len()));
            }
            if player != state.active_player {
                v.push(format!("{w} asks p{}, not the attacking player p{}",
                    player.0, state.active_player.0));
            }
            if source != *attacker {
                v.push(format!("{w} sourced at #{} while dividing #{}'s damage", source.0, attacker.0));
            }
            if state.step != crate::types::Step::CombatDamage {
                v.push(format!("{w} outside the combat damage step ({:?})", state.step));
            }
            match state.combat.as_ref() {
                None => v.push(format!("{w} outside combat")),
                Some(c) => {
                    if !c.attackers.contains_key(attacker) {
                        v.push(format!("{w} for #{} which is not attacking", attacker.0));
                    }
                    if !c.blocker_assignments.get(attacker).is_some_and(|b| b.contains(blocker)) {
                        v.push(format!("{w} assigns to #{} which is not blocking #{}", blocker.0, attacker.0));
                    }
                    if c.chosen_damage.get(attacker).is_some_and(|d| d.iter().any(|(b, _)| b == blocker)) {
                        v.push(format!("{w} asks again about #{}, already assigned", blocker.0));
                    }
                }
            }
            let power = state.effective_power(*attacker, registry).unwrap_or(0).max(0);
            if i64::from(*max) > i64::from(power) {
                v.push(format!("{w} offers up to {max} from a {power}-power attacker"));
            }
            // The least is none while another blocker is still to be
            // assigned some (CR 510.1c: divided as its controller chooses),
            // and lethal at the last, which only a trampler whose blockers
            // were all assigned lethal damage is asked about (CR 702.19b).
            // The prompt of an older save (`lethal` 0, `min` not) asked for
            // lethal at every blocker, which these rules allow too.
            if let Some(c) = state.combat.as_ref().filter(|_| *lethal > 0 || *min == 0) {
                let chosen = c.chosen_damage.get(attacker).map_or(&[][..], Vec::as_slice);
                let assigned: u32 = chosen.iter().map(|&(_, a)| a).sum();
                if i64::from(*max) + i64::from(assigned) != i64::from(power) {
                    v.push(format!("{w} offers up to {max} with {assigned} of {power} assigned"));
                }
                let last = !c.blocker_assignments.get(attacker).into_iter().flatten().any(|b| {
                    b != blocker && on_battlefield(state, *b) && !chosen.iter().any(|(x, _)| x == b)
                });
                let tramples = state.has_keyword(*attacker, crate::types::Keyword::Trample, registry);
                if last && !tramples {
                    v.push(format!("{w} asks about the last blocker of an attacker without trample"));
                }
                if *min != if last { *lethal } else { 0 } {
                    v.push(format!("{w} offers from {min} with {lethal} lethal, {} the last blocker",
                        if last { "at" } else { "before" }));
                }
            }
        }
        K::ChooseDamageEffect { effects, options, source: event_source, target, amount, kind, .. } => {
            let w = "damage-effect prompt";
            // CR 616.1: the choice is the affected player's, among two or
            // more effects that apply to one event still waiting to be dealt.
            if options.len() != effects.len() || effects.len() < 2 {
                v.push(format!("{w} with {} options for {} effects", options.len(), effects.len()));
            }
            let affected = crate::damage::affected_player(state, target);
            if player != affected {
                v.push(format!("{w} asks p{}, not the affected player p{}", player.0, affected.0));
            }
            if source != *event_source {
                v.push(format!("{w} sourced at #{} for damage from #{}", source.0, event_source.0));
            }
            let mut seen: Vec<&crate::damage::DamageEffect> = Vec::new();
            for e in effects {
                if seen.contains(&e) {
                    v.push(format!("{w} offers {e:?} twice"));
                }
                seen.push(e);
            }
            // CR 616.1, 101.4: the active player's choices come first, and
            // a player's in the order the damage was queued.
            let waits_for = |p: PlayerId| state.pending_damage.iter()
                .find(|d| !d.settled && crate::damage::affected_player(state, &d.target) == p);
            if player != state.active_player && waits_for(state.active_player).is_some() {
                v.push(format!("{w} asks p{} with the active player's damage unsettled", player.0));
            }
            match waits_for(player) {
                None => v.push(format!("{w} with no damage waiting to be dealt")),
                Some(p) => {
                    if p.source != *event_source || p.target != *target || p.amount != *amount || p.kind != *kind {
                        v.push(format!("{w} describes {}'s {} damage but the player's next event is {}'s {}",
                            event_source.0, amount, p.source.0, p.amount));
                    }
                    let applicable = crate::damage::applicable_effects(state, p, registry);
                    for e in effects {
                        if !applicable.contains(e) {
                            v.push(format!("{w} offers {e:?}, which does not apply to the event"));
                        }
                    }
                }
            }
        }
        K::ChooseTriggerOrder { options, ap_queue, indices, details, .. } => {
            let w = "trigger-order prompt";
            let q = if *ap_queue { &state.pending_trigger_pushes_ap } else { &state.pending_trigger_pushes_nap };
            if indices.len() != options.len() || indices.len() < 2 {
                v.push(format!("{w} with {} options for {} indices", options.len(), indices.len()));
            }
            // The parts describe the same triggers as the options, in the
            // same order (issue #325); a prompt from an older save has none.
            if !details.is_empty() {
                if details.len() != options.len() {
                    v.push(format!("{w} with {} details for {} options", details.len(), options.len()));
                }
                for (k, (d, &i)) in details.iter().zip(indices).enumerate() {
                    if let Some(t) = q.get(i) {
                        if d.source != t.source.id {
                            v.push(format!("{w} detail {k} names #{} for a trigger from #{}", d.source.0, t.source.id.0));
                        }
                    }
                }
            }

            if indices.windows(2).any(|w2| w2[0] >= w2[1]) {
                v.push(format!("{w} indices {indices:?} are not increasing"));
            }
            for &i in indices {
                match q.get(i) {
                    None => v.push(format!("{w} index {i} is past the queue of {}", q.len())),
                    Some(t) if t.source.controller != player =>
                        v.push(format!("{w} for p{} orders p{}'s trigger", player.0, t.source.controller.0)),
                    _ => {}
                }
            }
            if let Some(t) = indices.first().and_then(|&i| q.get(i)) {
                if t.source.id != source {
                    v.push(format!("{w} names source #{} but its first trigger is from #{}", source.0, t.source.id.0));
                }
            }
            if *ap_queue != (player == state.active_player) {
                v.push(format!("{w}: ap_queue={ap_queue} for p{} while p{} is active (CR 603.3b)", player.0, state.active_player.0));
            }
            if !*ap_queue && !state.pending_trigger_pushes_ap.is_empty() {
                v.push(format!("{w} for the non-active player while active-player triggers wait (CR 603.3b)"));
            }
        }
        K::ChooseCardType { options, .. } | K::ChooseCardName { options, .. } => {
            if options.is_empty() {
                v.push("a name/type prompt offers nothing".into());
            }
        }
        // CR 601.2c: the options for an "up to N" slot are targets the
        // spell could legally have chosen, offered once each, and the slot
        // never asks for more than it holds.
        K::ChooseTargetSet { options, min, max, fixed, .. } => {
            let w = "target-set prompt";
            for (i, t) in options.iter().enumerate() {
                match t {
                    Target::Object(id) if state.get_object(*id).is_none() =>
                        v.push(format!("{w} offers missing #{}", id.0)),
                    Target::Player(p) if !player_ok(state, *p) =>
                        v.push(format!("{w} offers p{} who is not a player", p.0)),
                    Target::Illegal => v.push(format!("{w} offers an Illegal target")),
                    _ => {}
                }
                if options[..i].contains(t) {
                    v.push(format!("{w} offers {t:?} twice"));
                }
                if fixed.contains(t) {
                    v.push(format!("{w} offers {t:?} which the spell already targets"));
                }
            }
            if min > max {
                v.push(format!("{w} asks for {min}-{max} targets"));
            }
            if *max > options.len() {
                v.push(format!("{w} asks for up to {max} of {} options", options.len()));
            }
        }
        K::ChooseObjectSet { options, min, max, effect, .. } => {
            let w = "object-set prompt";
            // The creatures an activation's cost taps (CR 601.2h, #670):
            // the activator's own other untapped creatures, exactly N of
            // them, and the activation it pays for is the one waiting.
            if let PendingEffect::PayActivationTaps { source_id } = effect {
                if min != max {
                    v.push(format!("activation cost prompt asks for {min}-{max} creatures, not a number"));
                }
                if *source_id != source {
                    v.push(format!("activation cost prompt for #{} raised by #{}", source_id.0, source.0));
                }
                for id in options {
                    let ok = state.get_object(*id).is_some_and(|o|
                        o.zone == Zone::Battlefield && !o.tapped && o.controller == player && o.id != *source_id)
                        && state.is_creature(*id, registry);
                    if !ok {
                        v.push(format!("activation cost prompt offers #{} which is not another untapped creature p{} controls", id.0, player.0));
                    }
                }
            }
            for (i, id) in options.iter().enumerate() {
                if state.get_object(*id).is_none() {
                    v.push(format!("{w} offers missing #{}", id.0));
                }
                if options[..i].contains(id) {
                    v.push(format!("{w} offers #{} twice", id.0));
                }
            }
            if min > max {
                v.push(format!("{w} asks for {min}-{max} objects"));
            }
            // The bounds are clamped to what is there when the prompt is
            // built, so a `max` past the options is a question with no legal
            // answer — the effect would stall rather than resolve.
            if *max > options.len() {
                v.push(format!("{w} asks for up to {max} of {} options", options.len()));
            }
        }
        // Stash links and exile options live with the stack checks.
        K::ChooseXFunding { .. } | K::ChooseExileFromGraveyard { .. } | K::YesNo { .. } => {}
    }
}

fn library_option(state: &GameState, searcher: crate::ids::PlayerId, id: ObjectId, w: &str, v: &mut Violations) {
    if !player_ok(state, searcher) {
        v.push(format!("{w} for p{} who is not a player", searcher.0));
        return;
    }
    let listed = state.get_player(searcher).library_order.contains(&id);
    let ok = state.get_object(id).is_some_and(|o| o.zone == Zone::Library && o.owner == searcher) && listed;
    if !ok {
        v.push(format!("{w} offers #{} which is not in p{}'s library (CR 701.23a)", id.0, searcher.0));
    }
}
