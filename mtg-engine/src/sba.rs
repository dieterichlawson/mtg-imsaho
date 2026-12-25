use crate::cards::CardRegistry;
use crate::events::LossReason;
use crate::ids::ObjectId;
use crate::state::{AwaitingAction, GameState, LogLevel};
use crate::types::Zone;

/// Whether the game is part-way through a resolution, waiting on a choice
/// somebody has to make before it can carry on.
///
/// CR 704.3 checks state-based actions only when a player *would receive
/// priority*, and CR 608.2 gives nobody priority in the middle of a
/// resolution. A `ResolutionChoice` is exactly that middle: the damage-effect
/// prompt CR 616.1 raises between a queued damage event and its being dealt,
/// a target chosen on resolution, a "you may" question. Nobody is receiving
/// priority while one is open.
///
/// It is not only a rules nicety. The question has already been asked, and
/// the options in it were computed from the board as it stood. An SBA that
/// runs underneath a question already on the table rewrites the board it
/// describes: the combat damage step that queues three events against an
/// Unbreathing Horde asks about the second one, the counter the first answer
/// removed leaves it a 0/0, and CR 704.5f then kills it while the player is
/// still looking at a prompt offering the Horde's own prevention and the
/// Aura shielding it — neither of which exists any more (issue #499, found
/// by the nightly fuzzer, bg vs wb coverage decks, seed 20710225118).
///
/// The enters-as-a-copy choice (CR 614.12a) is one too. It used to be the
/// exception — the permanent is not on the battlefield until it is answered,
/// so the reasoning went that SBAs had nothing to say about it — but the
/// entry is the last step of the effect that put it there, and the rest of
/// the board is part of that resolution. Two Evil Twins returned by one
/// Grimoire of the Dead had SBAs run between their answers: a 0/0 Boneyard
/// Wurm died mid-resolution, and the second Twin's Festerhide Boar copy
/// entered with morbid (#1064).
fn mid_resolution(state: &GameState) -> bool {
    matches!(state.awaiting_action, Some(AwaitingAction::ResolutionChoice { .. }))
}

/// Perform state-based actions. Returns true if any were performed.
/// Per rule 704.3, this is called repeatedly until no actions are taken.
///
/// Nothing happens while a mid-resolution choice is open — see
/// [`mid_resolution`].
///
/// # Panics
/// Panics if an Aura object on the battlefield has no `attached_to` value, which
/// would indicate a malformed game state (Auras must always be attached to
/// something while on the battlefield).
pub fn check_state_based_actions(state: &mut GameState, registry: &CardRegistry) -> bool {
    if mid_resolution(state) {
        return false;
    }
    let mut any_action = false;
    loop {
        // CR 603.2: what has happened so far has triggered what it triggers,
        // before this check does anything: an ability triggers as its event
        // happens and only waits to be put on the stack (704.3). Read off
        // the board after the checks had settled, a token that entered and
        // died in the first of them was one nobody had seen enter.
        crate::triggers::note_triggers(state, registry);
        // CR 704.3: this check is one event, separate from whatever came
        // before it in the action — including the previous check.
        if state.sba_check_starts.last() != Some(&state.events.len()) {
            state.sba_check_starts.push(state.events.len());
        }
        // CR 611.2b: a "for as long as" duration ends the moment its
        // condition stops being true. The engine has no continuous
        // re-evaluation, so the durations are looked at with the state-based
        // actions, the closest thing to "the moment". First, because a
        // permanent that has just changed hands should be back with its
        // owner before anything else looks at who controls what.
        //
        // Not one of the actions: 704.5 names none for it, and a duration
        // that ends in the cleanup step, where only an action performed or
        // an ability waiting gives anyone priority (514.3a), gives nobody
        // any and no second cleanup step.
        let ended = state.expire_control_effects();
        match one_pass(state, registry) {
            // The one that ended may be what another lasted by.
            Pass::Settled if ended => {}
            Pass::Settled => return any_action,
            Pass::Acted => any_action = true,
            Pass::Stopped => return true,
        }
    }
}

/// What one pass of [`check_state_based_actions`] came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pass {
    /// Nothing was done: no state-based action applies (CR 704.3).
    Settled,
    /// Something was done, and the board is checked again (704.3).
    Acted,
    /// A player is asked which legend to keep, and the pass is taken once
    /// they have answered; or the game has ended (104.1), and nothing
    /// more is done in it.
    Stopped,
}

/// One pass of state-based actions (CR 704.3), each part its own function
/// so that each is proved apart (`proofs::actions::state_based`), in the
/// order the parts are taken.
pub(crate) fn one_pass(state: &mut GameState, registry: &CardRegistry) -> Pass {
    // Before any part that puts a token into a graveyard: one that this
    // check moves there ceases to exist in the next (704.3), after the
    // abilities that its going triggered have been noted (111.7).
    let mut took_action = remove_tokens_elsewhere(state);
    took_action |= players_lose(state);
    // The legend rule's choice is asked before anything of this check is
    // done, since the rest of the check happens with it (704.3): asked after
    // the creatures had gone, a player with two legends of one name, one of
    // them without toughness, was never asked, and kept the other. Not of a
    // game that this check ends (104.2a).
    if !state.is_decided() && apply_legend_rule(state, registry) {
        return Pass::Stopped;
    }
    // Before anything of this check leaves the battlefield. It is no
    // state-based action (603.8), so by itself it repeats no check.
    raise_state_triggers(state, registry);
    let (zero_toughness_ids, destroyed_ids) = creature_fates(state, registry);
    let legends = legends_not_kept(state, registry);
    took_action |= remove_creatures(state, zero_toughness_ids, destroyed_ids, legends, registry);
    forget_deathtouch(state);
    took_action |= remove_illegal_attachments(state, registry);
    took_action |= annihilate_counters(state);
    took_action |= remove_planeswalkers_without_loyalty(state, registry);
    // Last, so that the board a game ends on is the one the whole check
    // leaves (704.3), and nothing is done after (104.1).
    if state.end_game_if_decided() {
        return Pass::Stopped;
    }
    if took_action { Pass::Acted } else { Pass::Settled }
}

/// Rules 704.5a-b: a player with 0 or less life loses the game, and so does
/// a player who attempted to draw from an empty library. Whether anyone
/// lost.
pub(crate) fn players_lose(state: &mut GameState) -> bool {
    let mut took_action = false;
    // Rule 704.5a: A player with 0 or less life loses the game.
    for i in 0..state.players.len() {
        let (lost, life, id) = {
            let p = &state.players[i];
            (p.lost, p.life, p.id)
        };
        if !lost && life <= 0 {
            state.player_loses(id, LossReason::LifeReachedZero);
            took_action = true;
        }
    }

    // Rule 704.5b: A player who attempted to draw from an empty library loses.
    for i in 0..state.players.len() {
        let (lost, drawn_empty, id) = {
            let p = &state.players[i];
            (p.lost, p.has_drawn_from_empty, p.id)
        };
        if !lost && drawn_empty {
            state.player_loses(id, LossReason::DrewFromEmptyLibrary);
            took_action = true;
        }
    }
    took_action
}

/// Rules 704.5m/n: an attachment that is not legally attached. The
/// question is `attachment::illegality`, which is the same one
/// `invariants::permanents` asks of a settled board — this sweep used
/// to ask only "has my host left the battlefield?", so five states the
/// oracle calls corrupt were states the engine called settled (#552).
/// An Aura goes to its owner's graveyard; an Equipment becomes
/// unattached and stays where it is. Whether any did.
pub(crate) fn remove_illegal_attachments(state: &mut GameState, registry: &CardRegistry) -> bool {
    let mut took_action = false;
    let illegal: Vec<(ObjectId, bool)> = state.objects_in_id_order().into_iter()
        .filter(|o| o.zone == Zone::Battlefield)
        .filter(|o| crate::attachment::illegality(state, o.id, registry).is_some())
        .map(|o| (o.id, state.is_equipment(o.id, registry)))
        .collect();
    let unattached_auras: Vec<ObjectId> = illegal.iter()
        .filter(|(_, is_equipment)| !is_equipment)
        .map(|(id, _)| *id)
        .collect();
    let detach_equipment: Vec<ObjectId> = illegal.iter()
        .filter(|(_, is_equipment)| *is_equipment)
        .map(|(id, _)| *id)
        .collect();
    for id in detach_equipment {
        // CR 704.5n: it becomes unattached and remains on the
        // battlefield. Through `unattach`, which is where the line
        // saying so lives — this used to clear the field and write
        // nothing, the only state-based action here that changed the
        // game state silently (issue #502).
        if state.get_object(id).is_some_and(|o| o.attached_to.is_some()) {
            state.unattach(id);
        } else {
            // CR 301.5/704.5n: an Equipment on a player comes off the
            // player. Same event, same line, a different field.
            state.unattach_from_player(id);
        }
        took_action = true;
    }

    for id in unattached_auras {
        state.move_object(id, Zone::Graveyard, registry);
        took_action = true;
    }
    took_action
}

/// Rule 704.5q: +1/+1 and -1/-1 counters on a permanent annihilate in
/// pairs. Whether any did.
pub(crate) fn annihilate_counters(state: &mut GameState) -> bool {
    let mut took_action = false;
    let counter_targets: Vec<_> = state.objects_in_id_order().into_iter()
        .filter(|o| {
            o.zone == Zone::Battlefield
                && *o.counters.get(&crate::types::CounterType::PlusOnePlusOne).unwrap_or(&0) > 0
                && *o.counters.get(&crate::types::CounterType::MinusOneMinusOne).unwrap_or(&0) > 0
        })
        .map(|o| o.id)
        .collect();
    for id in counter_targets {
        if let Some(obj) = state.objects.get_mut(&id) {
            let plus = *obj.counters.get(&crate::types::CounterType::PlusOnePlusOne).unwrap_or(&0);
            let minus = *obj.counters.get(&crate::types::CounterType::MinusOneMinusOne).unwrap_or(&0);
            // Proved in `mtg_kernel::sba::annihilate`: the smaller number
            // of each, so the net effect on P/T is unchanged.
            let (plus_left, minus_left) = mtg_kernel::sba::annihilate(plus, minus);
            obj.counters.insert(crate::types::CounterType::PlusOnePlusOne, plus_left);
            obj.counters.insert(crate::types::CounterType::MinusOneMinusOne, minus_left);
            took_action = true;
        }
    }
    took_action
}

/// State-triggered abilities (CR 603.8), which "trigger as soon as the game
/// state matches the condition": every permanent's whose condition holds and
/// whose last one has left the stack, in the board's order. They wait in
/// `pending_triggers` like any that has triggered.
///
/// A check asks before it removes anything, so that Garruk Relentless, dealt
/// his last counter, has triggered as he leaves for having no loyalty
/// (704.5i), or as the legend not kept (704.5j). That does not save him: he
/// is put into the graveyard before the ability is put on the stack (704.3),
/// and as it resolves there is no Garruk to transform.
pub(crate) fn raise_state_triggers(state: &mut GameState, registry: &CardRegistry) {
    let candidates: Vec<(ObjectId, crate::ids::CardId, crate::ids::PlayerId)> = state.objects_in_id_order().into_iter()
        .filter(|o| o.zone == Zone::Battlefield && !o.state_trigger_on_stack)
        .map(|o| (o.id, o.card_id, o.controller))
        .collect();
    for (id, card_id, controller) in candidates {
        let Some(behavior) = registry.get(card_id) else { continue };
        if !behavior.state_trigger_condition(state, id, registry) {
            continue;
        }
        let description = behavior.state_trigger_description();
        if let Some(obj) = state.get_object_mut(id) {
            obj.state_trigger_on_stack = true;
        }
        state.log(LogLevel::Event,
            format!("{}'s state-triggered ability triggers", state.obj_name(id)));
        state.pending_triggers.push(crate::triggers::PendingTrigger::new(
            crate::triggers::TriggerSource::new(id, card_id, controller, description),
            crate::triggers::TriggerEvent::StateTriggered,
        ));
    }
}

/// Rule 704.5i: A planeswalker with 0 or less loyalty goes to its owner's
/// graveyard. Whether any did.
pub(crate) fn remove_planeswalkers_without_loyalty(state: &mut GameState, registry: &CardRegistry) -> bool {
    let mut took_action = false;
    let pw_zero_loyalty: Vec<_> = state.objects_in_id_order().into_iter()
        .filter(|o| {
            o.zone == Zone::Battlefield
                && *o.counters.get(&crate::types::CounterType::Loyalty).unwrap_or(&0) == 0
        })
        .map(|o| o.id)
        .collect::<Vec<_>>()
        .into_iter()
        .filter(|&id| state.has_card_type(id, crate::types::CardType::Planeswalker, registry))
        .collect();
    for id in pw_zero_loyalty {
        // The cause; `move_object` logs the move itself, which this line
        // used to tell a second time (#738).
        state.log(LogLevel::Event, format!("{} has 0 loyalty", state.obj_name(id)));
        state.move_object(id, Zone::Graveyard, registry);
        took_action = true;
    }
    took_action
}

/// Rule 704.5h: a creature "dealt damage by a source with deathtouch since
/// the last time state-based actions were checked" — and they have just
/// been. One that lived through it, being indestructible, is not destroyed
/// for that damage later in the turn when it is indestructible no longer.
pub(crate) fn forget_deathtouch(state: &mut GameState) {
    let ids: Vec<ObjectId> = state.each_object().filter(|o| o.dealt_deathtouch_damage).map(|o| o.id).collect();
    for id in ids {
        if let Some(obj) = state.get_object_mut(id) {
            obj.dealt_deathtouch_damage = false;
        }
    }
}

/// The legends their controllers have chosen others over (CR 704.5j): of
/// each one kept, every other of the same name its controller has. The
/// answers are spent on it.
pub(crate) fn legends_not_kept(state: &mut GameState, registry: &CardRegistry) -> Vec<ObjectId> {
    let kept = std::mem::take(&mut state.legends_kept);
    let mut rest = Vec::new();
    for &keep in &kept {
        let Some(player) = state.get_object(keep).filter(|o| o.zone == Zone::Battlefield).map(|o| o.controller) else { continue };
        let name = state.name_of(keep, registry);
        for o in state.objects_in_id_order() {
            if o.zone == Zone::Battlefield && o.controller == player && !kept.contains(&o.id) && !rest.contains(&o.id)
                && state.is_legendary(o.id, registry) && state.name_of(o.id, registry) == name
            {
                rest.push(o.id);
            }
        }
    }
    rest
}

/// Rule 704.5j: Legend rule — if a player controls two or more legendary
/// permanents with the same name, that player chooses one of them, and
/// the rest are put into their owners' graveyards. Whether a player was
/// asked; the pass then stops for the answer, which is put in
/// `legends_kept`, and once every such player has answered, the pass is
/// taken with the rest among what it removes ([`legends_not_kept`]). The
/// active player is asked first (101.4).
///
/// This is the one state-based action that needs a player's answer,
/// and only one choice can be pending at a time. While a prompt is
/// already waiting (this one included — the engine's SBA loop
/// re-checks before the player can answer), hold off rather than
/// raise it again: re-presenting the same keep-choice over its own
/// pending prompt reported an action taken every check, forever — a
/// livelock with no decision points, found by seeded fuzzing
/// (rb-vampires vs ub-zombies, seed 74, two Grimgrins). Every other
/// state-based action — deaths, loss, the game ending — still runs
/// in that window; a concede during a combat prompt has to end the
/// game.
pub(crate) fn apply_legend_rule(state: &mut GameState, registry: &CardRegistry) -> bool {
    if state.awaiting_action.is_some() {
        return false;
    }
    // Each object, in id order, with its controller and name if it is a
    // legend on the battlefield: one entry per object, so each is read where
    // it lies (a list filtered out of the objects, or grouped from them, is
    // one a proof reads at positions the board decides, and the proof of
    // this question ran out of memory on it). Read from the active face,
    // not from the `is_legendary` cache that only the ordinary "resolve a
    // permanent spell" path fills in — a reanimated or returned legend is
    // still a legend. Named by the face that is up (CR 704.5j reads the
    // permanent's name), not the cached string — a decklist entry written as
    // "Front // Back" and a walker that transformed and flipped back carry
    // different caches for the same legend.
    let legends: Vec<(ObjectId, Option<(crate::ids::PlayerId, String)>)> = state.each_object()
        .map(|o| (o.id, (o.zone == Zone::Battlefield && state.is_legendary(o.id, registry))
            .then(|| (o.controller, state.name_of(o.id, registry)))))
        .collect();
    // Which duplicate a player is asked about first is by player, the
    // active one first, then name, not the order the board lists them in: the
    // least that two legends share. Each such pair is found at the first of its
    // legends, which has another after it. One already answered for is not
    // asked about again.
    let active = state.active_player;
    let mut first: Option<(crate::ids::PlayerId, &String)> = None;
    for (i, (_, legend)) in legends.iter().enumerate() {
        let Some((p, n)) = legend else { continue };
        let same = |other: &Option<(crate::ids::PlayerId, String)>| other.as_ref().is_some_and(|(q, m)| q == p && m == n);
        let shared = legends[i + 1..].iter().any(|(_, other)| same(other));
        let answered = !state.legends_kept.is_empty()
            && legends.iter().any(|(id, other)| state.legends_kept.contains(id) && same(other));
        if shared && !answered && first.is_none_or(|(fp, fname)| (*p != active, p.0, n) < (fp != active, fp.0, fname)) {
            first = Some((*p, n));
        }
    }
    let Some((player, name)) = first else { return false };
    // The legends of that player and name, in id order: the player must
    // choose which to keep.
    let ids: Vec<ObjectId> = legends.iter()
        .filter(|(_, legend)| legend.as_ref().is_some_and(|(p, n)| *p == player && n == name))
        .map(|&(id, _)| id)
        .collect();
    let targets: Vec<crate::actions::Target> = ids.iter()
        .map(|&id| crate::actions::Target::Object(id))
        .collect();
    crate::cards::helpers::present_target_choice(
        state,
        ids[0], // source (arbitrary, just for bookkeeping)
        player,
        targets,
        crate::state::PendingEffect::LegendRuleKeep {
            player,
            legend_name: name.clone(),
        },
        &format!("Legend rule: choose which {name} to keep"),
        false,
        registry,
    );
    // The pass stops here, and the engine waits for the player's choice.
    // The next SBA pass (after the choice is resolved) will find no more
    // duplicates.
    true
}

/// Rule 704.5d: A token not on the battlefield ceases to exist. Whether
/// any did.
pub(crate) fn remove_tokens_elsewhere(state: &mut GameState) -> bool {
    let dead_tokens: Vec<_> = state.objects_in_id_order().into_iter()
        .filter(|o| o.is_token && o.zone != Zone::Battlefield)
        .map(|o| o.id)
        .collect();
    let took_action = !dead_tokens.is_empty();
    for id in dead_tokens {
        state.cease_to_exist(id);
    }
    took_action
}

/// Which creatures on the battlefield rules 704.5f-h remove, in the
/// board's order: those of toughness 0 or less, and those otherwise
/// destroyed (lethal damage, or any from a deathtouch source), as
/// `mtg_kernel::sba::creature_fate` decides for each.
///
/// The creatures' part of a pass is this and [`remove_creatures`], each
/// its own function so that each is proved apart (`proofs::actions::state_based`).
pub(crate) fn creature_fates(state: &GameState, registry: &CardRegistry) -> (Vec<ObjectId>, Vec<ObjectId>) {
    let creature_ids: Vec<_> = state.objects_in_id_order().into_iter()
        .filter(|o| o.zone == Zone::Battlefield)
        .map(|o| o.id)
        .collect::<Vec<_>>()
        .into_iter()
        .filter(|&id| state.is_creature(id, registry))
        .collect();

    // Classify each creature: zero toughness vs lethal damage/deathtouch.
    let mut zero_toughness_ids = Vec::new();
    let mut destroyed_ids = Vec::new();

    for id in creature_ids {
        let effective_t = state.effective_toughness(id, registry)
            .or_else(|| state.get_object(id).and_then(|o| o.toughness));
        let obj = state.get_object(id);
        let damage = obj.map_or(0, |o| o.damage_marked);
        let deathtouch = obj.is_some_and(|o| o.dealt_deathtouch_damage);
        // Nothing is exempt here. A permanent whose "enters as a copy"
        // choice is still outstanding is not on the battlefield at all
        // (CR 614.12a — the choice is made as it enters, and the entry
        // waits for it), so the 0/0 window this used to carve an
        // exemption for no longer exists.
        // Which of 704.5f-h applies is proved in
        // `mtg_kernel::sba::creature_fate`.
        match effective_t.map(|t| mtg_kernel::sba::creature_fate(t, damage, deathtouch)) {
            Some(mtg_kernel::sba::Fate::ZeroToughness) => {
                // Rule 704.5f: 0 or less toughness — not destruction,
                // indestructible and regeneration do NOT prevent this.
                zero_toughness_ids.push(id);
            }
            Some(mtg_kernel::sba::Fate::Destroyed) => {
                // Rules 704.5g/h: lethal damage or deathtouch — destruction,
                // checked via try_destroy (indestructible / regeneration apply).
                destroyed_ids.push(id);
            }
            Some(mtg_kernel::sba::Fate::Stays) | None => {}
        }
    }

    (zero_toughness_ids, destroyed_ids)
}

/// What rules 704.5f-h and 704.5j do to the creatures [`creature_fates`]
/// names and the `legends` another was kept over: one of toughness 0 or
/// less, and such a legend, goes to its owner's graveyard, which nothing
/// stops; one destroyed is, unless it has indestructible as the pass
/// begins or a regeneration shield, which is used instead. Each death is
/// captured, last known information and all (CR 608.2h), before any of
/// them is acted on (704.3). Whether anything was done.
pub(crate) fn remove_creatures(state: &mut GameState, mut zero_toughness_ids: Vec<ObjectId>, mut destroyed_ids: Vec<ObjectId>, legends: Vec<ObjectId>, registry: &CardRegistry) -> bool {
    let mut took_action = false;
    if !legends.is_empty() {
        destroyed_ids.retain(|id| !legends.contains(id));
        for id in legends {
            if !zero_toughness_ids.contains(&id) {
                zero_toughness_ids.push(id);
            }
        }
    }
    // Per rule 704.3, SBAs happen simultaneously, so what the pass reads of
    // the creatures it removes is read before any of them goes.
    // Indestructible first, so that e.g. Angelic Overseer retains it even if
    // the Human granting it dies in the same batch: this snapshot was taken
    // after the creatures of no toughness had already gone. Then each death's
    // last known information, so that a toughness counting the creature
    // cards in a graveyard (a creature under Wreath of Geists, dying beside
    // the Abattoir Ghoul whose trigger gains life equal to it) does not count
    // one that died beside it: each was read just before its own move, after
    // the moves before it.
    // A list rather than a `HashSet`, whose hasher a proof cannot model.
    let indestructible_snapshot: Vec<ObjectId> = destroyed_ids.iter()
        .filter(|&&id| state.has_keyword(id, crate::types::Keyword::Indestructible, registry))
        .copied()
        .collect();
    let shielded = |state: &GameState, id: ObjectId| state.get_object(id).is_some_and(|o| o.regeneration_shields > 0);
    let zero_deaths: Vec<Option<crate::events::GameEvent>> = zero_toughness_ids.iter()
        .map(|&id| crate::destruction::death_event(state, id, Some(registry)))
        .collect();
    let destroyed_deaths: Vec<Option<crate::events::GameEvent>> = destroyed_ids.iter()
        .map(|&id| if indestructible_snapshot.contains(&id) || shielded(state, id) {
            None
        } else {
            crate::destruction::death_event(state, id, Some(registry))
        })
        .collect();

    // Rules 704.5f and 704.5j: directly to the graveyard. A legend that is
    // no creature does not die (700.4).
    for (id, death) in zero_toughness_ids.into_iter().zip(zero_deaths) {
        if let Some(event) = death {
            state.events.push(event);
            state.creature_died_this_turn = true;
        }
        // move_object handles the death log message.
        state.move_object(id, Zone::Graveyard, registry);
        took_action = true;
    }

    // Rules 704.5g/h: lethal damage or deathtouch — use destruction pipeline.
    for (id, death) in destroyed_ids.into_iter().zip(destroyed_deaths) {
        // Check indestructible from the snapshot (before any deaths in this batch).
        if indestructible_snapshot.contains(&id) {
            continue;
        }
        // Still need regeneration check.
        if shielded(state, id) {
            crate::destruction::regenerate_sba(state, id);
            took_action = true;
            continue;
        }
        crate::destruction::destroy_sba(state, id, death, registry);
        took_action = true;
    }

    took_action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cards::CardRegistry;
    use crate::ids::{CardId, PlayerId};
    use crate::state::GameResult;

    fn registry() -> CardRegistry {
        CardRegistry::with_all_cards()
    }

    #[test]
    fn creature_dies_from_lethal_damage() {
        let reg = registry();
        let mut state = GameState::new(2);
        let id = state.create_object(CardId(1), PlayerId(0), Zone::Battlefield, Some(2), Some(2));
        state.get_object_mut(id).unwrap().damage_marked = 2;

        assert!(check_state_based_actions(&mut state, &reg));
        assert_eq!(state.get_object(id).unwrap().zone, Zone::Graveyard);
    }

    #[test]
    fn creature_dies_from_zero_toughness() {
        let reg = registry();
        let mut state = GameState::new(2);
        let id = state.create_object(CardId(1), PlayerId(0), Zone::Battlefield, Some(1), Some(0));

        assert!(check_state_based_actions(&mut state, &reg));
        assert_eq!(state.get_object(id).unwrap().zone, Zone::Graveyard);
    }

    #[test]
    fn player_loses_at_zero_life() {
        let reg = registry();
        let mut state = GameState::new(2);
        state.players[0].life = 0;

        assert!(check_state_based_actions(&mut state, &reg));
        assert!(state.players[0].lost);
        assert_eq!(state.result, Some(GameResult::Winner(PlayerId(1))));
    }

    #[test]
    fn player_loses_from_empty_library_draw() {
        let reg = registry();
        let mut state = GameState::new(2);
        state.players[1].has_drawn_from_empty = true;

        assert!(check_state_based_actions(&mut state, &reg));
        assert!(state.players[1].lost);
    }

    #[test]
    fn no_action_when_everything_fine() {
        let reg = registry();
        let mut state = GameState::new(2);
        state.create_object(CardId(1), PlayerId(0), Zone::Battlefield, Some(2), Some(3));

        assert!(!check_state_based_actions(&mut state, &reg));
    }
}
