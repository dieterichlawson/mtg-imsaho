//! Answering a mid-resolution choice the engine asked for.

use super::super::Applied;
use crate::cards::CardRegistry;
use crate::ids::{ObjectId, PlayerId};
use crate::mana;
use crate::state::{AwaitingAction, GameState, LogLevel};
use crate::types::{Zone, ContinuousEffect};
use super::super::*;

pub(crate) fn resolve_choice(state: &mut GameState, resolved: &crate::actions::ResolvedChoice, registry: &CardRegistry) -> Applied {
        use crate::state::ResolutionChoiceKind;
        use crate::actions::ResolvedChoice;
        let mut awaiting = state.awaiting_action.take();
        // A refused answer has to leave the prompt exactly where it was. The
        // engine asked a question; being handed something that does not answer
        // it is not an answer, and nothing about the game has moved on. Taking
        // the prompt and dropping it would resume a resolution that never got
        // its choice. So the prompt is read where it lies and put back as it
        // was, not cloned to be put back, and what an answer keeps of it is
        // taken out of it: a proof reads the lists and strings of a clone of
        // a choice as any at all (CBMC's copy of a buffer it reaches through
        // a pointer of more than one target keeps only its first byte), and
        // a refused answer then restored a prompt of anything, every proof
        // of a choice's answer with it.
        if let Some(AwaitingAction::ResolutionChoice { choice: kind, source: choice_source, player: chooser, .. }) = &mut awaiting {
            let (choice_source, chooser) = (*choice_source, *chooser);
            match (&mut *kind, resolved) {
                (ResolutionChoiceKind::PayOrNot { spell_id, source_spell_id, cost, .. },
                 ResolvedChoice::PayDecision(pay)) => {
                    // CR 608.2g: paying may involve tapping for the mana.
                    // If it can't actually be paid the cost is unpaid, and
                    // the "unless" clause takes effect as if declined —
                    // this used to ignore the payment's result, so saying
                    // "pay" with an empty pool saved the spell for free.
                    let payer = state.get_object(*spell_id).map_or(PlayerId(0), |o| o.controller);
                    let paid = *pay
                        && pay_cost_with_sources(&mut *state, payer, cost, registry);
                    if paid {
                        state.log(LogLevel::Event, "Paid the cost to prevent the counter".into());
                    } else {
                        crate::cards::helpers::counter_spell(state, *spell_id, registry);
                    }

                    // Whatever else the card says happens is the card's, not
                    // this handler's. `payer` is passed rather than re-read:
                    // the spell may now be in a graveyard, where CR 108.4
                    // leaves it with no controller.
                    let source_card_id = state.asking_card(*source_spell_id);
                    if let Some(behavior) = source_card_id.and_then(|cid| registry.get(cid)) {
                        behavior.on_pay_decision(&mut *state, *source_spell_id, payer, paid, registry);
                    }
                    if state.awaiting_action.is_some() {
                        return Applied::ReturnNow;
                    }
                }
                (ResolutionChoiceKind::YesNo { source_card, .. },
                 ResolvedChoice::YesNoDecision(yes)) => {
                    // Dispatch to the card's on_yes_no_choice hook.
                    let source_card_id = state.asking_card(*source_card);
                    if let Some(behavior) = source_card_id.and_then(|cid| registry.get(cid)) {
                        behavior.on_yes_no_choice(&mut *state, *source_card, *yes, registry);
                    }
                }
                (ResolutionChoiceKind::ChooseTarget { effect, options, optional, .. },
                 ResolvedChoice::ChosenTarget(chosen)) => {
                    // The third place a submitted target used to be taken on
                    // trust, after the cast and activation paths. Here the
                    // legal set is the `options` the prompt offered, so the
                    // check is that the answer is one of them — a target the
                    // player was never shown is not a choice they could make
                    // (CR 601.2c). Rage Thrower's "target player or
                    // planeswalker" is the one this was found on: submitting a
                    // planeswalker worked whatever the ability had declared.
                    if chosen.as_ref().is_some_and(|t| !options.contains(t)) {
                        state.log(LogLevel::Debug, format!(
                            "choice refused, {chosen:?} was not among the options offered"));
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    }
                    // Declining is only an answer when the choice allows it.
                    if chosen.is_none() && !*optional {
                        state.log(LogLevel::Debug,
                            "choice refused, this one is not optional".into());
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    }
                    if let Some(t) = chosen {
                        apply_pending_effect(&mut *state, t, effect, registry);
                    } else {
                        // "None of them" is an answer, not an absence of one.
                        let source_card_id = state.asking_card(choice_source);
                        if let Some(behavior) = source_card_id.and_then(|cid| registry.get(cid)) {
                            behavior.on_declined_choice(&mut *state, choice_source, registry);
                        }
                        // "You may have this enter as a copy" declined (CR
                        // 614.12b): record the answer and let the permanent
                        // finish entering as its printed self. For Evil Twin
                        // that is a 0/0, and state-based actions will have it.
                        //
                        // Only on a decline. This sat after the branch and so
                        // ran after a chosen copy too, overwriting the answer
                        // with `Declined` — unseen while the answer entered
                        // the permanent at once, but a Twin waiting on the
                        // rest of its batch entered as a printed 0/0 (#1064
                        // repro).
                        if let crate::state::PendingEffect::EnterAsCopy { object } = effect {
                            crate::replacement::record_entry_choice(
                                &mut *state, *object, crate::state::EnterAsCopyChoice::Declined, registry);
                        }
                    }
                }
                (ResolutionChoiceKind::ChooseCardFromHand { discard_immediately, remaining, player, description, .. },
                 ResolvedChoice::ChosenCard(discard_id)) => {
                    // The offered set is that player's hand, and nothing else
                    // is theirs to discard — not a card in their library, and
                    // certainly not one in somebody else's hand.
                    if !state.objects_in_zone(Zone::Hand, *player).iter().any(|o| o.id == *discard_id) {
                        state.log(LogLevel::Debug, format!(
                            "choice refused, {discard_id:?} is not in p{}'s hand", player.0));
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    }
                    // CR 101.4: when several players are each choosing a
                    // card to discard, the source collects the choices and
                    // discards them together once the last one has chosen
                    // — see `discard_immediately`.
                    if *discard_immediately {
                        // The description is "<source>: choose a card to
                        // discard", so its head names the effect. The log line
                        // used to be a bare "Discarded Forest" — no player, no
                        // source, indistinguishable between seats.
                        let source = description.split(':').next().unwrap_or("Discard").to_string();
                        state.discard_card_for(*discard_id, &source, registry);
                    }
                    // Notify the source card about the discard (e.g., Civilized Scholar
                    // checks if the discarded card was a creature to trigger transform).
                    notify_discard(&mut *state, choice_source, *discard_id, registry);
                    // "Discards two cards" is one choice with a count on it,
                    // so come back for the rest — unless the card's own hook
                    // has already asked the player something else, in which
                    // case that question is mid-flight and this one waits for
                    // the chain to unwind.
                    if *discard_immediately && *remaining > 1 && state.awaiting_action.is_none() {
                        let source = description.split(':').next().unwrap_or("Discard").to_string();
                        crate::engine::discard_cards(
                            &mut *state, *player, *remaining - 1, choice_source, &source, registry);
                    }
                }
                (ResolutionChoiceKind::ChooseFromLookedAt { looked_at, .. },
                 ResolvedChoice::ChosenCard(keep_id)) => {
                    // "Put ONE OF THEM into your hand" — one of the cards this
                    // spell looked at. Taken on trust, this was a tutor: name
                    // any card in your library and it came to hand.
                    if !looked_at.contains(keep_id) {
                        state.log(LogLevel::Debug, format!(
                            "choice refused, {keep_id:?} was not among the cards looked at"));
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    }
                    let keep_name = state.obj_name(*keep_id);
                    state.move_object(*keep_id, Zone::Hand, registry);
                    // "…and the rest into your graveyard" — library to
                    // graveyard, so it goes through `mill_one` and emits
                    // CreatureCardMilled. Moving them directly hid them from
                    // an opponent's Undead Alchemist.
                    let mut rest: Vec<String> = Vec::new();
                    for &card_id in looked_at.iter() {
                        if card_id != *keep_id {
                            rest.push(state.get_object(card_id).map(|o| o.name.clone()).unwrap_or_default());
                            crate::engine::mill_one(state, card_id, registry);
                        }
                    }
                    // The card kept went to a hidden zone (CR 400.2) and was
                    // never revealed (CR 701.18a), so its name is the chooser's
                    // alone. That an unnamed card was taken is public — the
                    // rest land in the graveyard where everyone can count them
                    // (issue #217).
                    state.log(LogLevel::Private, format!("Kept {keep_name}"));
                    // The rest are named: they are in the graveyard, a
                    // public zone, for everyone to read (#1001).
                    state.log(LogLevel::Event, if rest.is_empty() {
                        "Kept one card, the rest go to the graveyard".to_string()
                    } else {
                        format!("Kept one card, the rest go to the graveyard: {}", crate::engine::card_list(&rest))
                    });
                }
                (ResolutionChoiceKind::ChooseFromLibrary { options, searcher, destination, tapped, .. },
                 ResolvedChoice::ChosenCard(chosen_id)) => {
                    // One of the cards the search offered (CR 701.19a-b),
                    // the ones with the quality it searches for. Taken on
                    // trust, as the looked-at choice above once was, any
                    // card named was found: "a basic land card" fetched a
                    // creature, or a card from another zone.
                    if !options.contains(chosen_id) {
                        state.log(LogLevel::Debug, format!(
                            "choice refused, {chosen_id:?} is not one of the cards the search offered"));
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    }
                    crate::cards::helpers::finish_library_search(
                        &mut *state, *searcher, *chosen_id, *destination, *tapped, registry);
                }
                // CR 701.19b: the player searched and chose to find nothing.
                // CR 701.19a: they searched, so they still shuffle.
                (ResolutionChoiceKind::ChooseFromLibrary { searcher, .. },
                 ResolvedChoice::ChosenTarget(None)) => {
                    let searcher = *searcher;
                    state.log(LogLevel::Event, format!("p{}: found nothing", searcher.0));
                    crate::cards::helpers::shuffle_library(&mut *state, searcher);
                }
                (ResolutionChoiceKind::ChooseDamageAssignmentOrder { attacker, remaining, options, .. },
                 ResolvedChoice::ChosenIndex(index, _)) => {
                    // CR 509.2: the chosen blocker takes the next place in
                    // this attacker's damage assignment order. The prompt is
                    // re-raised until every blocker has a place.
                    let Some(&blocker) = remaining.get(*index) else {
                        state.log(LogLevel::Debug, format!(
                            "choice refused, {index} is not one of the {} blockers offered", options.len()));
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    };
                    let attacker = *attacker;
                    crate::combat::place_in_damage_assignment_order(&mut *state, attacker, blocker);
                    crate::combat::announce_damage_assignment_order(&mut *state, registry);
                    if state.awaiting_action.is_some() {
                        return Applied::ReturnNow;
                    }
                }
                (ResolutionChoiceKind::ChooseDamageAssignmentOrder { attacker, remaining, options, .. },
                 ResolvedChoice::ChosenOrder(order)) => {
                    // CR 509.2, the whole order at once: every blocker still
                    // to be placed, each exactly once, first to last.
                    if !is_permutation(order, remaining.len()) {
                        state.log(LogLevel::Debug, format!(
                            "choice refused, {order:?} is not an ordering of the {} blockers offered", options.len()));
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    }
                    let attacker = *attacker;
                    for &k in order {
                        crate::combat::place_in_damage_assignment_order(&mut *state, attacker, remaining[k]);
                    }
                    crate::combat::log_completed_order(&mut *state, attacker);
                    crate::combat::announce_damage_assignment_order(&mut *state, registry);
                    if state.awaiting_action.is_some() {
                        return Applied::ReturnNow;
                    }
                }
                (ResolutionChoiceKind::AssignCombatDamage { attacker, blocker, min, options, first_strike_only, .. },
                 ResolvedChoice::ChosenIndex(index, _)) => {
                    // CR 510.1c-d: index `i` assigns `min + i` to this
                    // blocker. The step asks about the next open division,
                    // or deals its damage once none is left.
                    let Some(amount) = (*index < options.len())
                        .then(|| u32::try_from(*index).ok().map(|i| *min + i))
                        .flatten()
                    else {
                        state.log(LogLevel::Debug, format!(
                            "choice refused, {index} is not one of the {} amounts offered", options.len()));
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    };
                    let (attacker, blocker, first_strike_only) = (*attacker, *blocker, *first_strike_only);
                    state.log(LogLevel::Event, format!(
                        "p{} assigned {amount} of {}'s combat damage to {} (CR 510.1c)",
                        chooser.0, state.obj_name(attacker), state.obj_name(blocker)));
                    crate::combat::record_damage_assignment(&mut *state, attacker, blocker, amount);
                    crate::combat::combat_damage_step(&mut *state, registry, first_strike_only);
                    if state.awaiting_action.is_some() {
                        return Applied::ReturnNow;
                    }
                }
                (ResolutionChoiceKind::ChooseDamageEffect { effects, options, source, target, amount, kind, .. },
                 ResolvedChoice::ChosenIndex(index, _)) => {
                    // CR 616.1: the chosen effect applies to the damage
                    // first; the pipeline then re-reads what still applies
                    // and asks again only if the order among the rest
                    // matters (issue #323).
                    let Some(effect) = effects.get(*index) else {
                        state.log(LogLevel::Debug, format!(
                            "choice refused, {index} is not one of the {} effects offered", options.len()));
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    };
                    let event = crate::damage::PendingDamage {
                        source: *source, target: *target, amount: *amount, kind: *kind,
                        applied: Vec::new(), settled: false,
                    };
                    let chooser = crate::damage::affected_player(&*state, target);
                    crate::damage::apply_chosen_effect(&mut *state, chooser, &event, effect, registry);
                    if state.awaiting_action.is_some() {
                        return Applied::ReturnNow;
                    }
                }
                (ResolutionChoiceKind::ChooseTriggerOrder { options, ap_queue, indices, .. },
                 ResolvedChoice::ChosenOrder(order)) => {
                    // CR 603.3b, the whole order at once (issue #325): every
                    // offered trigger exactly once, first to last. The group
                    // is lifted out of its queue and put back at the front
                    // in that order, each marked as ordered, so the pushes —
                    // and any target prompt one of them raises on the way
                    // (CR 603.3d) — run through with no further ordering
                    // prompt.
                    let n = options.len();
                    if !is_permutation(order, n) {
                        state.log(LogLevel::Debug, format!(
                            "choice refused, {order:?} is not an ordering of the {n} triggers offered"));
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    }
                    let queue_len = if *ap_queue {
                        state.pending_trigger_pushes_ap.len()
                    } else {
                        state.pending_trigger_pushes_nap.len()
                    };
                    if indices.len() != n || indices.iter().any(|&q| q >= queue_len) {
                        state.log(LogLevel::Debug,
                            "choice refused, the trigger queue no longer holds that group".into());
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    }
                    // The group's positions in queue order, as the prompt
                    // lists them (`process_pending_trigger_pushes`): none
                    // named twice, each past the one before.
                    if indices.windows(2).any(|w| w[0] >= w[1]) {
                        state.log(LogLevel::Debug,
                            "choice refused, the prompt does not list its triggers in queue order".into());
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    }
                    {
                        let queue = if *ap_queue {
                            &mut state.pending_trigger_pushes_ap
                        } else {
                            &mut state.pending_trigger_pushes_nap
                        };
                        // In place, by swaps: the group brought to the front,
                        // prompt index k's trigger at position k and the rest
                        // after it in the order they were, then the front put
                        // in the order chosen. Lifted out into a list of
                        // optional triggers and put back, the triggers ran
                        // the proofs' solver out of memory where these swaps
                        // cost it a fifth of the steps.
                        for (k, &q) in indices.iter().enumerate() {
                            let mut j = q;
                            while j > k {
                                queue.swap(j - 1, j);
                                j -= 1;
                            }
                        }
                        // `holds[slot]`: the prompt index of the trigger at
                        // `slot` of the front.
                        let mut holds: Vec<usize> = (0..n).collect();
                        for (slot, &k) in order.iter().enumerate() {
                            let mut at = slot;
                            while holds[at] != k {
                                at += 1;
                            }
                            if at != slot {
                                queue.swap(slot, at);
                                holds.swap(slot, at);
                            }
                        }
                        for trigger in &mut queue[..n] {
                            trigger.ordered = true;
                        }
                    }
                    // Named as the line is written, from the front of the
                    // queue, where they now are in the order chosen.
                    let line = {
                        let queue = if *ap_queue {
                            &state.pending_trigger_pushes_ap
                        } else {
                            &state.pending_trigger_pushes_nap
                        };
                        format!("p{}: ordered {n} triggers — {} (the first goes on the stack first and resolves last)",
                            queue[0].source.controller.0, OrderedNames { triggers: &queue[..n], registry, state })
                    };
                    state.log(LogLevel::Event, line);
                    crate::triggers::process_pending_trigger_pushes(&mut *state, registry);
                    if state.awaiting_action.is_some() {
                        return Applied::ReturnNow;
                    }
                }
                (ResolutionChoiceKind::ChooseTriggerOrder { options, ap_queue, indices, .. },
                 ResolvedChoice::ChosenIndex(index, _)) => {
                    // CR 603.3b: the chosen trigger goes on the stack next.
                    // The answer indexes the offered options, which map to
                    // positions in the pending queue the prompt recorded — no
                    // player received priority in between, so the queue is as
                    // it was.
                    let Some(&queue_index) = indices.get(*index) else {
                        state.log(LogLevel::Debug, format!(
                            "choice refused, {index} is not one of the {} triggers offered", options.len()));
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    };
                    let queue = if *ap_queue {
                        &mut state.pending_trigger_pushes_ap
                    } else {
                        &mut state.pending_trigger_pushes_nap
                    };
                    if queue_index >= queue.len() {
                        state.log(LogLevel::Debug,
                            "choice refused, the trigger queue no longer holds that entry".into());
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    }
                    let trigger = queue.remove(queue_index);
                    // Named with the source id, as the prompt named it — the
                    // one record of which of several same-named triggers the
                    // player chose to put on next (issue #326).
                    let chosen = trigger.log_name(registry, state);
                    state.log(LogLevel::Event, format!(
                        "p{}: put {chosen} on the stack", trigger.source.controller.0));

                    crate::triggers::push_one_pending_trigger(&mut *state, trigger, registry);
                    // The rest of the queue — including a re-prompt for the
                    // remaining group, or a target choice the pushed trigger
                    // raised — continues from here.
                    if state.awaiting_action.is_none() {
                        crate::triggers::process_pending_trigger_pushes(&mut *state, registry);
                    }
                    if state.awaiting_action.is_some() {
                        return Applied::ReturnNow;
                    }
                }
                (ResolutionChoiceKind::ChooseCardType { options, .. },
                 ResolvedChoice::ChosenIndex(index, _)) => {
                    // An index past the end used to fall through
                    // `unwrap_or_default()` to an empty string and then to a
                    // `_` arm, quietly choosing "Creature".
                    // Taken out of the prompt, which is spent once answered,
                    // not cloned: a proof reads a clone of a string held in
                    // the prompt as any string at all (`awaiting` says why).
                    let Some(chosen_type) = options.get_mut(*index).map(std::mem::take) else {
                        state.log(LogLevel::Debug, format!(
                            "choice refused, {index} is not one of the {} types offered", options.len()));
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    };
                    // What the type is *for* belongs to the card that asked.
                    let source_card_id = state.asking_card(choice_source);
                    if let Some(behavior) = source_card_id.and_then(|cid| registry.get(cid)) {
                        behavior.on_card_type_choice(&mut *state, choice_source, &chosen_type, registry);
                    }
                }
                (ResolutionChoiceKind::DividePermanentsIntoPiles { permanents, target_player, source_id, .. },
                 ResolvedChoice::ChosenSubset(pile_1_ids)) => {
                    // "Divide THE permanents into two piles" — a division of
                    // the set offered, so a pile cannot contain something that
                    // was never in it. Unchecked, anything named here ended up
                    // in pile 1 and was sacrificed if that pile was chosen.
                    if let Some(stray) = pile_1_ids.iter().find(|id| !permanents.contains(id)) {
                        state.log(LogLevel::Debug, format!(
                            "choice refused, {stray:?} is not one of the permanents being divided"));
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    }
                    // Nor the same one twice: "Each of the affected objects
                    // must be put into exactly one of those piles" (CR
                    // 700.3a). The player who chooses was shown a pile with
                    // the one permanent in it twice.
                    if pile_1_ids.iter().enumerate().any(|(i, id)| pile_1_ids[..i].contains(id)) {
                        state.log(LogLevel::Debug, "choice refused, the same permanent twice (CR 700.3a)".into());
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    }
                    // Controller has divided permanents into two piles.
                    // pile_1 = the chosen subset, pile_2 = the rest, in the
                    // order offered: a loop, not a filter collected
                    // (`engine::targeting`'s `push_battlefield_targets` says
                    // why).
                    let pile_1: Vec<ObjectId> = pile_1_ids.clone();
                    let mut pile_2: Vec<ObjectId> = Vec::new();
                    for id in permanents.iter() {
                        if !pile_1_ids.contains(id) {
                            pile_2.push(*id);
                        }
                    }

                    // Log the division.
                    state.log(LogLevel::Event,
                        format!("{}: Pile A: [{}], Pile B: [{}]",
                            state.obj_name(*source_id), PileNames(state, &pile_1), PileNames(state, &pile_2)));

                    // Now the target player chooses which pile to sacrifice.
                    let description = format!(
                        "{}: Choose a pile to sacrifice.\nPile A: [{}]\nPile B: [{}]",
                        state.obj_name(*source_id), PileNames(state, &pile_1), PileNames(state, &pile_2));
                    state.awaiting_action = Some(AwaitingAction::ResolutionChoice {
                        player: *target_player,
                        source: *source_id,
                        choice: ResolutionChoiceKind::ChoosePile {
                            description,
                            pile_1,
                            pile_2,
                            source_id: *source_id,
                        },
                    });
                }
                (ResolutionChoiceKind::ChoosePile { pile_1, pile_2, .. },
                 ResolvedChoice::ChosenIndex(index, _)) => {
                    // There are two piles. Anything other than 0 or 1 used to
                    // mean pile 2 by falling off the end of the comparison.
                    if *index > 1 {
                        state.log(LogLevel::Debug, format!(
                            "choice refused, {index} is not one of the two piles"));
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    }
                    // Target player chose which pile to sacrifice.
                    let chosen_pile = if *index == 0 { pile_1 } else { pile_2 };
                    let pile_label = if *index == 0 { "Pile A" } else { "Pile B" };
                    // The player who chose, not the card that asked: the
                    // line used to credit Liliana with her opponent's choice
                    // (issue #636).
                    state.log(LogLevel::Event,
                        format!("p{} chose to sacrifice {pile_label} ({})", chooser.0, state.obj_name(choice_source)));
                    let reason = format!("to {}", state.obj_name(choice_source));
                    crate::destruction::sacrifice_all_by(&mut *state, chosen_pile, &reason, registry);
                }
                (ResolutionChoiceKind::ChooseCardName { options, source_id, .. },
                 ResolvedChoice::ChosenIndex(index, _)) => {
                    // Same as the card-type choice: an index past the end used
                    // to name the empty string, which names nothing and
                    // prevents nothing.
                    // Taken out of the prompt, as the card type is above.
                    let Some(chosen_name) = options.get_mut(*index).map(std::mem::take) else {
                        state.log(LogLevel::Debug, format!(
                            "choice refused, {index} is not one of the {} names offered", options.len()));
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    };
                    state.log(LogLevel::Event,
                        format!("{} names \"{chosen_name}\"", state.obj_name(*source_id)));
                    // Store the restriction as an instance continuous effect on
                    // the source, found by a scan of the objects rather than
                    // looked up by its id. A proof reads the id back out of the
                    // prompt as one it cannot pin down, and a lookup by such an
                    // id hands back a reference that may be to no object at
                    // all: through it the effects the assignment replaces are
                    // any value, and dropping them went into every variant of
                    // every effect (Nevermore's proof, out of memory). An
                    // object the scan hands out is one that exists.
                    for obj in state.objects.values_mut() {
                        if obj.id == *source_id {
                            let effect = ContinuousEffect::PreventCastingNamed { name: chosen_name };
                            obj.instance_continuous_effects = Some(vec![effect]);
                            break;
                        }
                    }
                }
                // X-cost funding resolution: rules-strict atomic cast.
                // For spells: the spell is still in its origin zone.
                // Execute the stashed tap_plan, pay the non-X mana cost,
                // apply the funding response (pays X), pay additional
                // costs (sacrifice / exile), move the spell to the
                // stack, and fire SpellCast — all in one step. This
                // implements CR 601.2b → 601.2i: announce X, pay total
                // cost, THEN the spell becomes cast.
                //
                // For abilities: the ability was already partially
                // committed (tap/sac paid eagerly in the activate
                // handler); apply funding and fire the deferred effect.
                //
                // NOTE: If you change this, also update the "X-cost
                // spells" bullet in GAME_RULES in mtg-player/src/llm.rs.
                // Cancelling an X-cost SPELL cast at the funding prompt: at
                // this point the spell is still in hand, no mana is paid and
                // no taps have run (see the stash comment in cast.rs), so
                // backing out is a pure un-stash. The X prompt was the one
                // cast step with no way back, and its idle key burned the
                // card for X=0 (issue #123). An ability's activation costs
                // (tap, counters, sacrifice) are already paid by funding
                // time, so cancel is refused there like any non-answer.
                (ResolutionChoiceKind::ChooseXFunding { is_ability: false, .. },
                 ResolvedChoice::ChosenTarget(None) | ResolvedChoice::CancelCast) => {
                    cancel_stashed_cast(state, registry);
                }
                // An ability's costs are no longer paid before its X is
                // announced (CR 601.2b via 602.2b), so backing out here is a
                // pure un-stash too: the permanent is still untapped, the
                // mana unspent and the sacrifice unmade (issue #290).
                (ResolutionChoiceKind::ChooseXFunding { is_ability: true, .. },
                 ResolvedChoice::ChosenTarget(None) | ResolvedChoice::CancelCast) => {
                    let pending = state.pending_ability_effect.take();
                    let name = pending.as_ref()
                        .map(|p| card_name(&*state, registry, p.source_id))
                        .unwrap_or_else(|| "ability".into());
                    state.log(LogLevel::Event, format!("{name}: activation cancelled"));
                }
                (ResolutionChoiceKind::ChooseXFunding { options, source_id, is_ability, .. },
                 ResolvedChoice::XFunding(response)) => {
                    let player = state.priority_player
                        .unwrap_or(state.active_player);
                    // An answer that is not one the prompt offers (more
                    // mana than there is, a source that is not among them)
                    // pays for nothing: a player can't pay a cost without
                    // the resources to pay it fully (CR 118.3). It is
                    // refused and the question left standing, as every
                    // other is. It used to be an `expect`, so that a seat
                    // sending one, a browser's or a socket's, ended the
                    // program and not only its own answer.
                    if let Err(why) = crate::funding::validate(response, options) {
                        state.log(LogLevel::Debug, format!("choice refused, {why} (CR 118.3)"));
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    }

                    if *is_ability {
                        let pending = state.pending_ability_effect.take()
                            .expect("pending_ability_effect must be set for X-cost ability funding");
                        // CR 601.2b then 601.2h, via 602.2b: X is announced,
                        // and only then is the total cost paid. The
                        // permanent is untapped, unmana'd and unsacrificed
                        // until this point, which is what let the prompt be
                        // cancelled at all (issue #290).
                        let funded = crate::funding::apply(&mut *state, player, options, response, registry);
                        let x = funded + options.x_discount;
                        state.last_activated_x_value = Some(x);
                        super::abilities::announce_activation(
                            &mut *state, pending.activator, pending.source_id,
                            &pending.description, &pending.targets, Some(x), registry);
                        if let Some(cost) = &pending.unpaid {
                            super::abilities::pay_activation_costs(
                                &mut *state, pending.activator, pending.source_id,
                                pending.ability_index, cost, registry);
                        }
                        // CR 117.3b: every player gets priority again before
                        // the ability resolves.
                        state.consecutive_passes = 0;
                        super::abilities::put_ability_on_stack(
                            &mut *state,
                            pending.source_id,
                            pending.ability_index,
                            pending.behavior_card_id,
                            &pending.targets,
                            pending.activator,
                            pending.target_requirement.clone(),
                            registry,
                        );
                    } else {
                        // Spells: pull the stashed casting context and
                        // run the full casting sequence atomically.
                        let pending = state.pending_spell_cast.take()
                            .expect("pending_spell_cast must be set for X-cost spell funding");
                        debug_assert_eq!(pending.object_id, *source_id);
                        debug_assert_eq!(pending.player, player);

                        // Step 1: execute tap_plan for the non-X cost.
                        for (src_id, ability_index) in &pending.tap_plan {
                            activate_mana_source_reserving(&mut *state, *src_id, *ability_index,
                                Some(&pending.non_x_mana_cost), registry);
                        }

                        // Step 2: pay the non-X mana portion, around what
                        // everything else needs, as a cast without X does
                        // (issue #678; from the review of #840).
                        let reserve = demand_reserve(&*state, registry, player, Some(pending.object_id));
                        mana::auto_pay_reserving(
                            &mut state.get_player_mut(player).mana_pool,
                            &pending.non_x_mana_cost,
                            &reserve,
                        ).expect("non-X mana should be payable after tap_plan");

                        // Step 3: apply the funding response (pays X by
                        // tapping funding sources + draining pool). A cost
                        // reduction with no generic pips to come off pays for
                        // the first `x_discount` of X, so the announced value
                        // is the funded mana plus that (CR 601.2f).
                        let funded = crate::funding::apply(&mut *state, player, options, response, registry);
                        let x = funded + options.x_discount;
                        state.log(LogLevel::Event, format!("Funded X = {x}"));

                        // Step 4: move spell to stack, set metadata,
                        // push StackEntry.
                        // Read before the move, for the same reason the eager
                        // cast path does: after it, nothing remembers the zone
                        // the spell was cast from (CR 601.2a).
                        let cast_from = state.get_object(pending.object_id).map(|o| o.zone);
                        state.move_object(pending.object_id, Zone::Stack, registry);

                        // Step 5: pay additional costs with the spell on the
                        // stack (CR 601.2h), through the same dispatch the
                        // eager cast path uses.
                        crate::engine::costs::pay_additional_cost(
                            state, registry, pending.card_id, pending.object_id, player,
                            pending.sacrifice, pending.exile_count, &pending.exile_ids);
                        {
                            let obj = state.get_object_mut(pending.object_id)
                                .expect("spell must exist after moving to stack");
                            obj.targets.clone_from(&pending.targets);
                            obj.cast_from_zone = cast_from;
                            if pending.is_flashback {
                                obj.cast_with_flashback = true;
                            }
                            obj.x_value = Some(x);
                        }
                        if let Some(behavior) = registry.get(pending.card_id) {
                            if let crate::cards::TargetRequirement::ModalChoice(ref modes) =
                                behavior.target_requirement()
                            {
                                let chosen = detect_modal_choice_mode(
                                    &state, player, pending.object_id, &pending.targets, modes, behavior, registry,
                                );
                                if let Some(obj) = state.get_object_mut(pending.object_id) {
                                    obj.chosen_mode = Some(chosen);
                                }
                            }
                        }
                        state.put_on_stack(crate::state::StackEntry::Spell(pending.object_id));

                        // Step 6: fire SpellCast + bookkeeping.
                        let printed = state.face_data(pending.object_id, registry)
                            .and_then(|d| d.cost.clone());
                        let payment = crate::engine::effects::CastPayment {
                            is_flashback: pending.is_flashback,
                            alternative: match (&pending.alternative_cost, pending.is_flashback) {
                                (Some(c), false) => Some(c),
                                _ => None,
                            },
                            // The stashed cost is the non-X portion, already
                            // reduced; the X the player just announced is
                            // reported on its own.
                            printed: printed.as_ref(),
                            paid: None,
                            x: Some(x),
                            from_graveyard: pending.cast_from_graveyard,
                        };
                        finalize_spell_cast(
                            &mut *state, player, pending.object_id,
                            &payment, &pending.targets, registry,
                        );
                    }
                }
                // Exile-choice resolution: player picked a subset of
                // graveyard cards to exile as the additional cost.
                // Reconstruct the CastSpell action with exile_ids
                // populated and recurse through submit_action — this
                // re-enters the CastSpell handler, which now sees a
                // non-empty exile_ids and takes the eager path
                // (tap mana, pay mana, exile, move to stack, fire
                // SpellCast).
                // CR 601.2c: the "up to N" slot comes back as a set, and
                // the cast resumes with the fixed targets in front of it.
                // The creatures an activation's cost taps (issue #670):
                // checked like any set, then the activation resumes where it
                // stopped — X, then the whole cost, then the stack.
                (ResolutionChoiceKind::ChooseObjectSet {
                    min, max, options, effect: crate::state::PendingEffect::PayActivationTaps { source_id }, ..
                 },
                 ResolvedChoice::ChosenObjectSet(chosen)) => {
                    let n = chosen.len();
                    let still_untapped = |id: &ObjectId| state.get_object(*id).is_some_and(|o|
                        o.zone == Zone::Battlefield && !o.tapped && o.controller == chooser && o.id != *source_id)
                        && state.is_creature(*id, registry);
                    let refusal = if n < *min || n > *max {
                        Some(format!("chose {n} to tap, required {min}..={max}"))
                    } else if chosen.iter().any(|id| !options.contains(id)) {
                        Some("a creature to tap that the prompt did not offer".to_string())
                    } else if chosen.iter().enumerate().any(|(i, id)| chosen[..i].contains(id)) {
                        Some("the same creature twice".to_string())
                    } else if !chosen.iter().all(still_untapped) {
                        Some("a creature that is no longer an untapped creature you control".to_string())
                    } else {
                        None
                    };
                    if let Some(err) = refusal {
                        state.log(LogLevel::Debug, format!("choice refused, {err} (CR 601.2h)"));
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    }
                    let Some(pending) = state.pending_ability_effect.take() else {
                        state.log(LogLevel::Debug, "choice refused, no activation is waiting on this cost".into());
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    };
                    let mut cost = pending.unpaid.clone().unwrap_or_else(|| crate::state::DeferredActivationCost {
                        tap_plan: Vec::new(), non_x_mana_cost: crate::types::ManaCost::new(vec![]),
                        requires_tap: false, counter_cost: None, sacrifice: None,
                        sacrifice_cost: crate::cards::SacrificeCost::None, once_per_turn: false,
                        tapped_creatures: Vec::new(),
                    });
                    cost.tapped_creatures.clone_from(chosen);
                    let applied = super::abilities::finish_activation(&mut *state, &super::abilities::Activation {
                        player: pending.activator,
                        object_id: pending.source_id,
                        ability_index: pending.ability_index,
                        behavior_card_id: pending.behavior_card_id,
                        targets: pending.targets.clone(),
                        description: pending.description.clone(),
                        target_requirement: pending.target_requirement.clone(),
                        has_x: pending.has_x,
                    }, cost, registry);
                    if matches!(applied, Applied::ReturnNow) {
                        return Applied::ReturnNow;
                    }
                }
                // Backing out of an activation whose cost is still being
                // chosen: nothing has been paid, so it is a pure un-stash.
                (ResolutionChoiceKind::ChooseObjectSet { effect: crate::state::PendingEffect::PayActivationTaps { .. }, .. },
                 ResolvedChoice::CancelCast) => {
                    let pending = state.pending_ability_effect.take();
                    let name = pending.as_ref()
                        .map(|p| card_name(&*state, registry, p.source_id))
                        .unwrap_or_else(|| "ability".into());
                    state.log(LogLevel::Event, format!("{name}: activation cancelled"));
                }
                (ResolutionChoiceKind::ChooseObjectSet { min, max, options, effect, .. },
                 ResolvedChoice::ChosenObjectSet(chosen)) => {
                    let n = chosen.len();
                    let refusal = if n < *min || n > *max {
                        Some(format!("chose {n}, required {min}..={max}"))
                    } else if chosen.iter().any(|id| !options.contains(id)) {
                        Some("chosen object is not one the prompt offered".to_string())
                    } else if chosen.iter().enumerate().any(|(i, id)| chosen[..i].contains(id)) {
                        Some("the same object twice".to_string())
                    } else {
                        None
                    };
                    if let Some(err) = refusal {
                        // Nothing is mid-cast here and nothing has been paid,
                        // so a refused set is a question still unanswered
                        // rather than an effect half-applied.
                        state.log(LogLevel::Debug,
                            format!("choice refused, {err}"));
                        state.awaiting_action = awaiting;
                        return Applied::ReturnNow;
                    }
                    // The effect read in the prompt, not cloned out of it.
                    for &id in chosen {
                        apply_pending_effect(
                            &mut *state, &crate::actions::Target::Object(id), effect, registry);
                    }
                }
                (ResolutionChoiceKind::ChooseTargetSet { min, max, options, fixed, by_count, .. },
                 ResolvedChoice::ChosenTargetSet(chosen)) => {
                    let n = chosen.len();
                    // A modal set's count is its mode, and each mode names
                    // from its own candidates (CR 700.2a, 601.2c): a Zombie
                    // and a Grizzly Bears is no mode of Ghoulcaller's Chant.
                    // Passed through, the cast handler refused it at Debug
                    // and the cast vanished with nothing on screen (#666).
                    let outside_its_mode = !by_count.is_empty()
                        && !by_count.iter().any(|(k, allowed)|
                            *k == n && chosen.iter().all(|t| allowed.contains(t)));
                    let refusal = if n < *min || n > *max {
                        Some(format!("chose {n} targets, required {min}..={max}"))
                    } else if chosen.iter().any(|t| !options.contains(t)) {
                        Some("chosen target is not one the spell offered".to_string())
                    } else if outside_its_mode {
                        Some(format!("no mode takes those {n} targets (CR 700.2a, 601.2c)"))
                    } else if chosen.iter().enumerate().any(|(i, t)| chosen[..i].contains(t)) {
                        Some("the same target twice (CR 601.2c)".to_string())
                    } else {
                        None
                    };
                    if let Some(err) = refusal {
                        // Nothing has been paid: the spell is still in its
                        // origin zone, so a refused set is a cast that did
                        // not happen, not one that happened for nothing.
                        // Why, then the one cancel line, naming the card (#761).
                        state.log(LogLevel::Event, format!("Target choice rejected: {err}"));
                        cancel_stashed_cast(state, registry);
                        return Applied::ReturnNow;
                    }
                    // The stash STAYS while the cast is resubmitted: it is
                    // what tells the cast handler this spell has already
                    // been asked, so "none" is an answer rather than a
                    // question not yet put. It is cleared once the cast has
                    // been made.
                    let pending = state.pending_spell_cast.clone()
                        .expect("pending_spell_cast must be set for ChosenTargetSet");
                    // Room for both made once: a clone of the fixed ones has
                    // room for those alone, and extended by the chosen it
                    // grew, which the proofs of this answer forbid.
                    let mut targets = Vec::with_capacity(fixed.len() + chosen.len());
                    targets.extend(fixed.iter().cloned());
                    targets.extend(chosen.iter().cloned());
                    let cast = crate::actions::Action::CastSpell {
                        object_id: pending.object_id,
                        targets,
                        sacrifice: pending.sacrifice,
                        exile_count: pending.exile_count,
                        exile_ids: pending.exile_ids.clone(),
                        alternative_cost: pending.alternative_cost.clone(),
                        tap_plan: pending.tap_plan.clone(),
                    };
                    state.awaiting_action = None;
                    let mut after = crate::engine::submit_action_inner(state, &cast, registry);
                    // A cast with two slots asks twice, and the second
                    // question arrives on the way out of the first: the
                    // stash it just set is that question's, not this one's
                    // leftovers, and clearing it would strand the cast
                    // mid-flight with a prompt and nothing behind it.
                    let asking_again = matches!(&after.awaiting_action,
                        Some(crate::state::AwaitingAction::ResolutionChoice {
                            choice: ResolutionChoiceKind::ChooseTargetSet { source_id, .. }, .. })
                        if *source_id == pending.object_id);
                    if !asking_again && after.pending_spell_cast.as_ref()
                        .is_some_and(|p| p.object_id == pending.object_id)
                    {
                        after.pending_spell_cast = None;
                    }
                    return Applied::Replace(after);
                }
                // Backing out of the target choice is backing out of the
                // cast, the same escape the exile-cost prompt gives (#262).
                (ResolutionChoiceKind::ChooseTargetSet { .. }, ResolvedChoice::CancelCast) => {
                    cancel_stashed_cast(state, registry);
                    state.awaiting_action = None;
                    return Applied::ReturnNow;
                }
                (ResolutionChoiceKind::ChooseExileFromGraveyard { min, max, options, .. },
                 ResolvedChoice::ChosenExileSet(chosen)) => {
                    // Validate: every chosen id must be in options,
                    // no duplicates, count in [min, max].
                    let validation_error = {
                        let n = chosen.len();
                        if n < *min || n > *max {
                            Some(format!("chose {n}, required {min}..={max}"))
                        } else if chosen.iter().any(|id| !options.contains(id)) {
                            Some("chosen id not in options".to_string())
                        } else if chosen.iter().enumerate().any(|(i, id)| chosen[..i].contains(id)) {
                            // Each against those before it, not a sorted
                            // copy deduplicated: the same answer, and a
                            // proof follows no sort (`cast_answers`).
                            Some("duplicate ids in choice".to_string())
                        } else {
                            None
                        }
                    };
                    if let Some(err) = validation_error {
                        // Invalid response — cancel the cast (spell stays
                        // in hand, no mana paid). Matches the rules-strict
                        // "if you can't pay all costs the spell was never
                        // cast" semantics.
                        // Why, then the one cancel line, naming the card (#761).
                        state.log(LogLevel::Event, format!("Exile-choice rejected: {err}"));
                        cancel_stashed_cast(state, registry);
                        return Applied::ReturnNow;
                    }

                    let pending = state.pending_spell_cast.take()
                        .expect("pending_spell_cast must be set for ChosenExileSet");
                    // Reconstruct a CastSpell with exile_ids populated.
                    // exile_count mirrors chosen.len() for ExileXFromGraveyard;
                    // ignored for fixed-count ExileCreaturesFromGraveyard.
                    let cast = crate::actions::Action::CastSpell {
                        object_id: pending.object_id,
                        targets: pending.targets.clone(),
                        sacrifice: pending.sacrifice,
                        exile_count: Some(u32::try_from(chosen.len()).unwrap_or(u32::MAX)),
                        exile_ids: chosen.clone(),
                        alternative_cost: pending.alternative_cost.clone(),
                        tap_plan: pending.tap_plan.clone(),
                    };
                    // Clear awaiting_action so the recursive submit_action
                    // doesn't treat this as another resolution choice.
                    state.awaiting_action = None;
                    return Applied::Replace(crate::engine::submit_action_inner(state, &cast, registry));
                }
                // The player backed out of an exile-cost prompt (the human's
                // escape, issue #262; also how a seat answers a fixed-count
                // exile choice it cannot satisfy).
                //
                // Narrow on purpose: this is a CAST-time prompt, so
                // `pending_spell_cast` is what has to be un-stashed. The arm
                // used to match ANY pending prompt, which would have dropped
                // an ability's funding question while leaving
                // `pending_ability_effect` stranded and its activation costs
                // spent. Anything else paired with `CancelCast` falls to the
                // refusal below, and the question stands.
                (ResolutionChoiceKind::ChooseExileFromGraveyard { .. },
                 ResolvedChoice::CancelCast) => {
                    cancel_stashed_cast(state, registry);
                }
                // An answer of the wrong shape for the question asked — a
                // yes/no handed to a "choose a target" prompt. Same rule as a
                // target that was never offered: not an answer, so the
                // question stands.
                _ => {
                    state.log(LogLevel::Debug, format!(
                        "choice refused, {resolved:?} does not answer {kind:?}"));
                    state.awaiting_action = awaiting;
                    return Applied::ReturnNow;
                }
            }
        }
        state.consecutive_passes = 0;
    // The activated ability that raised this choice is finished once no
    // further choice is pending. Until then its "you" is still the activator,
    // which `helpers::ability_controller` reads (CR 602.2a). And it has
    // finished resolving, so it leaves the stack the view shows (#833).
    if state.awaiting_action.is_none() {
        state.resolving_ability_activator = None;
        state.resolving_ability = None;
    }
    Applied::Continue
}

/// A pile's permanents by name, joined with ", ", or "empty": written
/// only when the line or the prompt's text is. Joined first, the names were
/// strings built for every permanent of each pile, twice, which a proof of
/// Liliana of the Veil's piles followed name by name.
struct PileNames<'a>(&'a GameState, &'a [ObjectId]);

impl std::fmt::Display for PileNames<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.1.is_empty() {
            return f.write_str("empty");
        }
        for (i, id) in self.1.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            f.write_str(&self.0.obj_name(*id))?;
        }
        Ok(())
    }
}

/// Whether `order` lists each of `0..n` exactly once — what a whole-order
/// answer (`ResolvedChoice::ChosenOrder`) has to be.
/// The triggers a player has just ordered, as the log line saying so names
/// them, worked out only as the line is written: collected and joined as
/// `format!`'s argument, they were built whether or not a line was.
struct OrderedNames<'a> {
    triggers: &'a [crate::triggers::PendingTrigger],
    registry: &'a CardRegistry,
    state: &'a GameState,
}

impl std::fmt::Display for OrderedNames<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (i, trigger) in self.triggers.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            f.write_str(&trigger.log_name(self.registry, self.state))?;
        }
        Ok(())
    }
}

fn is_permutation(order: &[usize], n: usize) -> bool {
    if order.len() != n {
        return false;
    }
    let mut seen = vec![false; n];
    order.iter().all(|&i| i < n && !std::mem::replace(&mut seen[i], true))
}

/// Back out of the cast stashed in `pending_spell_cast`, saying so in the one
/// line every cast-time cancel writes: "Devil's Play (#11): cast cancelled",
/// at `Event`, so every surface shows it. The X-funding arm wrote "X cast
/// cancelled" at `Debug`, which no surface shows, and the target-set arm
/// "Cast cancelled at the target choice" without the card (#761).
fn cancel_stashed_cast(state: &mut GameState, registry: &CardRegistry) {
    let pending = state.pending_spell_cast.take();
    let name = pending.as_ref()
        .map(|p| card_name(&*state, registry, p.object_id))
        .unwrap_or_else(|| "spell".into());
    state.log(LogLevel::Event, format!("{name}: cast cancelled"));
}
