//! Casting a spell: paying its costs and putting it on the stack (CR 601).

use super::super::Applied;
use crate::actions::Target;
use crate::cards::CardRegistry;
use crate::ids::ObjectId;
use crate::mana;
use crate::state::GameState;
use crate::types::Zone;
use super::super::*;

pub(crate) fn cast_spell(state: &mut GameState, object_id: ObjectId, targets: &[Target], sacrifice: Option<ObjectId>, exile_count: Option<u32>, exile_ids: &[ObjectId], alternative_cost: Option<&crate::types::ManaCost>, tap_plan: &[(ObjectId, usize)], registry: &CardRegistry) -> Applied {
        let player = state.priority_player.expect("CastSpell requires priority");

        // Detect flashback vs cast-from-graveyard.
        // Flashback: card has flashback_cost or dynamically granted flashback.
        // Cast-from-graveyard: card has can_cast_from_graveyard() (Skaab Ruinator) — uses normal mana cost.
        let card_id = state.get_object(object_id).expect("CastSpell object must exist").card_id;
        let data = registry.get(card_id).expect("card must be in registry").card_data();
        let behavior = registry.get(card_id).expect("card must be in registry");
        // CR 601.2c: "The same target can't be chosen multiple times for any
        // one instance of the word 'target'". A list that does is an illegal
        // cast, which is no cast at all (CR 734.1): the second name used to
        // be dropped and the spell cast at the rest, a cast nobody made.
        let target_req = behavior.target_requirement();
        if crate::engine::targeting::names_a_target_twice(&target_req, targets) {
            state.log(crate::state::LogLevel::Debug, format!(
                "{}: cast refused, a target named twice (CR 601.2c)", data.name));
            return Applied::ReturnNow;
        }

        // A slot that may be answered with nothing needs a marker to say it
        // was asked, because "none" leaves the target count exactly where
        // "not asked yet" does and the prompt would be raised for ever. The
        // mid-flight stash is that marker — the same ambiguity
        // `exile_count: Some(_)` settles for the exile cost below.
        //
        // A slot that demands at least one target needs no marker: answering
        // it moves the count past where it started, so the position alone
        // says which slot is next. That is what lets a two-slot cast be
        // asked twice, once per slot, off one stash.
        let resuming = state.pending_spell_cast.as_ref()
            .is_some_and(|p| p.object_id == object_id);
        // Chosen, and checked, with the spell on the stack (CR 601.2a,
        // 601.2c): the move itself comes below, once the cast is known to
        // go ahead.
        let chosen_in = crate::engine::targeting::as_targets_are_chosen(state, object_id, &target_req);
        let pending_slot = crate::engine::targeting::set_slot(
            &chosen_in, player, object_id, &target_req, targets, behavior, registry)
            .filter(|s| !(resuming && s.min == 0) && targets.len() == s.fixed_len && s.max > 0);

        // CR 601.2c: the targets are chosen as the spell is cast, and they must
        // be legal ones. `legal_actions` only offers legal sets, but neither
        // client picks a whole offered action — both assemble their own from
        // per-slot choices — so nothing had read the list back. Refused here,
        // before any cost is paid and before the card moves, so the state is
        // untouched: an illegal choice means the cast did not happen, not that
        // it happened for nothing.
        //
        // A cast that is about to stop and ask has only a prefix in hand, and
        // a prefix is not a declaration: it is checked against the slots it
        // fills, and comes back through this gate in full once answered.
        let named_so_far_are_legal = if pending_slot.is_some() {
            crate::engine::targeting::prefix_is_legal(
                &chosen_in, &target_req, targets, player, object_id, behavior, registry)
        } else {
            crate::engine::targeting::targets_are_legal(
                &chosen_in, &target_req, targets, player, object_id, behavior, registry)
        };
        drop(chosen_in);
        if !named_so_far_are_legal {
            state.log(crate::state::LogLevel::Debug, format!(
                "{}: cast refused, illegal targets {targets:?} (CR 601.2c)", data.name));
            return Applied::ReturnNow;
        }

        // CR 601.2h: the additional cost must be one the caster can pay, and
        // what they named to pay it with must really be theirs to pay. Refused
        // here for the same reason the target check is: before anything is
        // paid, so a refused cast is a cast that did not happen.
        if !crate::engine::costs::additional_cost_is_payable(
            state, registry, card_id, object_id, player, sacrifice, exile_ids)
        {
            state.log(crate::state::LogLevel::Debug, format!(
                "{}: cast refused, additional cost not payable as submitted (CR 601.2h)",
                data.name));
            return Applied::ReturnNow;
        }

        let in_graveyard = state.get_object(object_id)
            .is_some_and(|o| o.zone == Zone::Graveyard);
        let is_cast_from_graveyard = in_graveyard && behavior.can_cast_from_graveyard();
        let is_flashback = in_graveyard && !is_cast_from_graveyard;

        // Resolve the appropriate mana cost (applying cost reduction for
        // non-flashback). If an alternative_cost is provided (e.g.
        // Rooftop Storm's {0}), use it directly.
        // `legal_actions` puts the determined total on the action, so the
        // player is charged the cost they were offered. The fallback is for
        // callers that build a `CastSpell` directly (tests, replays): work the
        // cost out the same way, through the one determination.
        let method = match (alternative_cost, is_flashback) {
            (Some(alt), _) => CastMethod::Alternative(alt.clone()),
            (None, true) => {
                let dynamic_fb = state.until_end_of_turn.iter()
                    .find_map(|e| if let crate::state::TemporaryEffect::GrantFlashback { target, cost } = e {
                        if *target == object_id { Some(cost.clone()) } else { None }
                    } else { None });
                // CR 601.3: without granted or printed flashback (and no
                // cast-from-graveyard permission, ruled out above), there is
                // no way to cast this card from the graveyard. A submitted
                // action can name any object, so refuse rather than panic.
                match dynamic_fb.or_else(|| data.flashback_cost.clone()) {
                    Some(c) => CastMethod::Alternative(c),
                    None => {
                        state.log(crate::state::LogLevel::Debug, format!(
                            "{}: cast refused, no permission to cast from the graveyard (CR 601.3)",
                            data.name));
                        return Applied::ReturnNow;
                    }
                }
            }
            (None, false) => CastMethod::Normal,
        };
        let cost = match &method {
            // Already the determined total — reducing it again would
            // double-count.
            CastMethod::Alternative(c) if alternative_cost.is_some() => c.clone(),
            _ => cost_to_cast(&state, registry, card_id, player, &method).mana,
        };

        // X-cost casting. The rules put the spell on the stack (CR 601.2a),
        // announce X (601.2b) and pay the cost (601.2h). For X-cost spells
        // with a non-zero max_x, we can't pay the cost yet — we don't know
        // X. So we stash the full casting context on `pending_spell_cast`,
        // set up `ChooseXFunding`, and leave the spell in its origin zone
        // (hand / graveyard) while the player answers: the engine's own
        // order, with nothing to undo if they cancel. The resolution
        // handler executes everything atomically once funding lands: tap
        // mana, pay mana, move to stack, pay additional costs, fire
        // SpellCast.
        //
        // The max_x == 0 fallthrough (no funding choice possible) and
        // the non-X path both run the eager flow below — no prompt
        // needed, so paying costs up front is fine.
        //
        // NOTE: If you change this flow, also update the "X-cost spells"
        // bullet in GAME_RULES in mtg-player/src/llm.rs so the agent's
        // system prompt stays accurate.
        let has_x = cost.has_x();
        // A reduction the printed cost had no generic pips to absorb comes
        // off the announced X instead (CR 601.2b then 601.2f).
        let x_discount = match &method {
            CastMethod::Alternative(_) => 0,
            CastMethod::Normal => cost_to_cast(&state, registry, card_id, player, &method).x_discount,
        };

        if has_x {
            let non_x_cost = cost.without_x();
            // Probe max_x without touching state: simulate tap_plan's
            // mana output + existing pool + any remaining untapped
            // sources after the tap_plan runs.
            let probe_options = {
                // Apply tap_plan and non-X payment in a clone to see
                // what's left for X.
                let mut probe = state.clone();
                for &(source_id, ability_index) in tap_plan {
                    activate_mana_source_reserving(
                        &mut probe, source_id, ability_index, Some(&non_x_cost), registry);
                }
                let reserve = demand_reserve(&probe, registry, player, Some(object_id));
                let _ = mana::auto_pay_reserving(&mut probe.get_player_mut(player).mana_pool, &non_x_cost, &reserve);
                let mut options = crate::funding::build_options(&probe, player, registry);
                crate::funding::order_around_demands(&mut options, &probe, registry, player, Some(object_id));
                options.x_discount = x_discount;
                options
            };

            if probe_options.max_announceable_x() > 0 {
                // Stash context; leave spell in hand. Set up the prompt.
                let spell_name = card_name(&state, registry, object_id);
                state.pending_spell_cast = Some(crate::state::PendingSpellCast {
                    object_id: object_id,
                    player,
                    card_id,
                    targets: targets.to_vec(),
                    sacrifice: sacrifice,
                    exile_ids: exile_ids.to_vec(),
                    exile_count: exile_count,
                    tap_plan: tap_plan.to_vec(),
                    alternative_cost: alternative_cost.cloned(),
                    non_x_mana_cost: non_x_cost,
                    is_flashback,
                    cast_from_graveyard: is_cast_from_graveyard,
                });
                state.awaiting_action = Some(crate::state::AwaitingAction::ResolutionChoice {
                    player,
                    source: object_id,
                    choice: crate::state::ResolutionChoiceKind::ChooseXFunding {
                        description: format!("{spell_name}{}: choose X funding (0-{})",
                            announced_targets_suffix(&state, player, targets),
                            probe_options.max_announceable_x()),
                        options: probe_options,
                        source_id: object_id,
                        is_ability: false,
                    },
                });
                // Nothing else happens until the player submits the
                // funding response — spell stays in hand, no mana
                // paid, no taps executed.
                return Applied::ReturnNow;
            }
            // max_x == 0: no legal funding choice, X is forced to 0.
            // Fall through to the eager path and pay as X=0.
        }

        // CR 601.2c: an "up to N" slot is chosen through a prompt rather
        // than enumerated as one cast per subset. The cast stays in its
        // origin zone with nothing paid until the set comes back, exactly
        // as the funding and exile-cost prompts below and above do.
        //
        // The slot is unfilled when the submitted targets stop where it
        // starts: nothing at all for a bare "up to N", the first target
        // alone for Memory's Journey's player-then-cards. A caller that
        // named them (a test, a replay, a resumed cast) has more than that
        // and goes straight through.
        if let Some(slot) = pending_slot {
            let crate::engine::targeting::SetSlot { options, min, max, fixed_len: _, by_count } = slot;
            {
                let non_x_mana_cost = if has_x { cost.without_x() } else { cost.clone() };
                state.pending_spell_cast = Some(crate::state::PendingSpellCast {
                    object_id,
                    player,
                    card_id,
                    targets: targets.to_vec(),
                    sacrifice,
                    exile_ids: exile_ids.to_vec(),
                    exile_count,
                    tap_plan: tap_plan.to_vec(),
                    alternative_cost: alternative_cost.cloned(),
                    non_x_mana_cost,
                    is_flashback,
                    cast_from_graveyard: is_cast_from_graveyard,
                });
                state.awaiting_action = Some(crate::state::AwaitingAction::ResolutionChoice {
                    player,
                    source: object_id,
                    choice: crate::state::ResolutionChoiceKind::ChooseTargetSet {
                        description: {
                            // "up to two" and "two" are different questions,
                            // and the prompt is the only place the player is
                            // told which one this is.
                            let how_many = if min == max {
                                format!("{min}")
                            } else {
                                format!("up to {max}")
                            };
                            if by_count.iter().any(|(_, a)| !options.iter().all(|t| a.contains(t))) {
                                // The count is the mode, and "up to 2" would
                                // not say that two must both be Zombies: the
                                // pair that is not was refused with nothing
                                // on screen (issue #666).
                                let ways: Vec<String> = by_count.iter()
                                    .map(|(n, opts)| set_mode_phrase(state, *n, opts, &options))
                                    .collect();
                                format!("{}: choose {}", data.name, ways.join(", or "))
                            } else {
                                format!("{}: choose {how_many} target{}",
                                    data.name, if max == 1 { "" } else { "s" })
                            }
                        },
                        options,
                        min,
                        max,
                        source_id: object_id,
                        fixed: targets.to_vec(),
                        by_count,
                    },
                });
                // Spell stays where it is; no mana tapped or paid yet.
                return Applied::ReturnNow;
            }
        }

        // Rules-strict exile-cost casting: a spell with an exile-from-graveyard
        // additional cost sets up a `ChooseExileFromGraveyard` prompt and stays
        // in its origin zone until the player submits `ChosenExileSet`, exactly
        // as the ChooseXFunding flow above does. A caller that already named
        // the cards (a test, a replay) skips the prompt.
        if let Some(prompt) = costs::exile_prompt(
            &state, registry, card_id, object_id, player, exile_count, exile_ids,
            &card_name(&state, registry, object_id),
        ) {
            // For X-cost spells the stashed cost is the stripped one.
            let non_x_mana_cost = if has_x { cost.without_x() } else { cost.clone() };
            state.pending_spell_cast = Some(crate::state::PendingSpellCast {
                object_id,
                player,
                card_id,
                targets: targets.to_vec(),
                sacrifice,
                exile_ids: exile_ids.to_vec(),
                exile_count,
                tap_plan: tap_plan.to_vec(),
                alternative_cost: alternative_cost.cloned(),
                non_x_mana_cost,
                is_flashback,
                cast_from_graveyard: is_cast_from_graveyard,
            });
            state.awaiting_action = Some(crate::state::AwaitingAction::ResolutionChoice {
                player,
                source: object_id,
                choice: crate::state::ResolutionChoiceKind::ChooseExileFromGraveyard {
                    description: prompt.description,
                    options: prompt.options,
                    min: prompt.min,
                    max: prompt.max,
                    source_id: object_id,
                },
            });
            // Spell stays in hand; no mana tapped or paid yet.
            return Applied::ReturnNow;
        }

        // Eager path: non-X spells and X-cost spells with max_x == 0.
        // Execute tap_plan, pay mana, move to stack, pay additional costs.
        //
        // Neither client submits a whole offered action, so the funding has to
        // prove itself before anything is tapped or paid: an unfundable cast
        // is refused with the state untouched (CR 601.2h), not a panic
        // mid-payment. The tap plan is rehearsed on a scratch copy because
        // what it produces can depend on state it also changes (Shimmering
        // Grotto's {1} paid from the pool), and `auto_pay` drains the pool
        // as it goes, so a failed payment cannot simply be unwound.
        let pay = if has_x { cost.without_x() } else { cost.clone() };
        {
            // With nothing to tap, the rehearsal is the pool as it is: the
            // copy of the whole game it is made on is left out then.
            let pays = if tap_plan.is_empty() {
                mana::can_pay(&state.get_player(player).mana_pool, &pay)
            } else {
                let mut probe = state.clone();
                for &(source_id, ability_index) in tap_plan {
                    // The cost being funded is passed along so a filter's own
                    // mana cost is not paid with mana this spell needs (#252).
                    activate_mana_source_reserving(
                        &mut probe, source_id, ability_index, Some(&pay), registry);
                }
                mana::can_pay(&probe.get_player(player).mana_pool, &pay)
            };
            if !pays {
                // An offered action that cannot be executed is an engine
                // contract violation, not a player mistake — but it used to
                // be logged where no player would ever see it, so selecting
                // the action just redrew the prompt with no explanation at
                // all (issue #252).
                state.log(crate::state::LogLevel::Event, format!(
                    "{}: cast refused, the offered funding cannot pay the cost (CR 601.2h)",
                    card_name(&state, registry, object_id)));
                return Applied::ReturnNow;
            }
        }
        for &(source_id, ability_index) in tap_plan {
            activate_mana_source_reserving(
                &mut *state, source_id, ability_index, Some(&pay), registry);
        }

        // The generic part is paid with what the rest of the hand needs
        // least, as the plan was chosen assuming (CR 601.2h leaves the
        // choice to the player). The fixed "C, W, U, B, R, G" order paid
        // Grizzly Bears' {1} with the floating {R} and left {G} spare,
        // taking Geistflame off the menu (issue #678).
        let reserve = demand_reserve(state, registry, player, Some(object_id));
        mana::auto_pay_reserving(&mut state.get_player_mut(player).mana_pool, &pay, &reserve)
            .expect("legal_actions should have verified mana availability");

        // Move to stack and store targets. The zone the spell was cast from
        // (CR 601.2a) is read before the move, because after it the spell is
        // on the stack and nothing else remembers where it came from — which
        // is the whole of "whenever you cast a spell from your graveyard".
        let cast_from = state.get_object(object_id).map(|o| o.zone);
        state.move_object(object_id, Zone::Stack, registry);

        // CR 601.2h: the additional costs are paid with the spell on the
        // stack, where 601.2a put it before anything was announced or paid.
        // They were paid with the card still in its owner's hand (citing
        // 601.2b, which announces them), so a count of the hand paid for
        // counted the spell: Sturmgeist exiled to Corpse Lunge was one too
        // big (defect 43). One dispatch on the kind, shared with the
        // exile-choice handler.
        costs::pay_additional_cost(
            state, registry, card_id, object_id, player, sacrifice, exile_count, exile_ids);
        {
            let obj = state.get_object_mut(object_id).expect("spell must exist after moving to stack");
            obj.targets = targets.to_vec();
            obj.cast_from_zone = cast_from;
            if is_flashback {
                obj.cast_with_flashback = true;
            }
        }

        // For ModalChoice spells, determine and store which mode was chosen
        // by checking which mode's valid targets match the actual targets.
        if let Some(behavior) = registry.get(card_id) {
            if let crate::cards::TargetRequirement::ModalChoice(ref modes) = behavior.target_requirement() {
                let chosen = detect_modal_choice_mode(&state, player, object_id, targets, modes, behavior, registry);
                if let Some(obj) = state.get_object_mut(object_id) {
                    obj.chosen_mode = Some(chosen);
                }
            }
        }

        state.put_on_stack(crate::state::StackEntry::Spell(object_id));

        if has_x {
            // Eager path reached here only when max_x == 0 (X forced to
            // 0). The funding-prompt path already returned earlier.
            if let Some(obj) = state.get_object_mut(object_id) {
                obj.x_value = Some(0);
            }
        }
        // What the log says about the cost paid (CR 601.2b/601.2f/118.9).
        let printed = state.face_data(object_id, registry).and_then(|d| d.cost.clone());
        let payment = crate::engine::effects::CastPayment {
            is_flashback,
            alternative: match &method {
                CastMethod::Alternative(c) if !is_flashback => Some(c),
                _ => None,
            },
            printed: printed.as_ref(),
            paid: Some(&cost),
            // An X announced by the cost rather than the mana — Harvest
            // Pyre's "exile X cards" — is the spell's X too, and the cast
            // line said nothing of it while Devil's Play's said `(X=3)`
            // (#639).
            x: if has_x {
                Some(0)
            } else {
                state.get_object(object_id)
                    .and_then(|o| o.card_state.get(crate::cards::EXILE_COUNT))
                    .and_then(|n| u32::try_from(n.0).ok())
            },
            from_graveyard: is_cast_from_graveyard,
        };
        finalize_spell_cast(&mut *state, player, object_id, &payment, targets, registry);
    Applied::Continue
}

/// One way of filling a modal set, in words: "1 target" when that count may
/// name anything offered, "2 targets, only from Diregraf Ghoul (#1), Walking
/// Corpse (#2)" when it may not.
fn set_mode_phrase(
    state: &GameState,
    n: usize,
    allowed: &[crate::actions::Target],
    offered: &[crate::actions::Target],
) -> String {
    let noun = if n == 1 { "target" } else { "targets" };
    if offered.iter().all(|t| allowed.contains(t)) {
        return format!("{n} {noun}");
    }
    let names: Vec<String> = allowed.iter().map(|t| match t {
        crate::actions::Target::Object(id) => state.get_object(*id)
            .map_or_else(|| format!("#{}", id.0), |o| format!("{} (#{})", o.name, id.0)),
        crate::actions::Target::Player(p) => format!("player {}", p.0),
        crate::actions::Target::Illegal => "an illegal target".to_string(),
    }).collect();
    format!("{n} {noun}, only from {}", names.join(", "))
}
