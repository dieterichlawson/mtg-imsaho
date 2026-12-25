//! What a player may do while the engine is waiting on a specific answer.
//!
//! When `awaiting_action` is set the ordinary priority-based options do not
//! apply: the only legal moves are the ones that answer the question.

use super::super::*;
use crate::actions::Action;
use crate::cards::CardRegistry;
use crate::combat;
use crate::ids::ObjectId;
use crate::state::{AwaitingAction, GameState};

/// The prompt for a set of cards chosen out of a hand — the mulligan
/// bottoming and the cleanup discard, which differ only in what the answer
/// is called. `count` is clamped to the hand: a player asked to discard
/// more cards than they hold discards all of them (CR 514.1).
fn hand_set_prompt(state: &GameState, player: crate::ids::PlayerId, count: usize,
                   kind: crate::actions::SetPromptKind) -> crate::actions::SetPrompt {
    let options = state.cards_in_hand(player);
    let n = count.min(options.len());
    crate::actions::SetPrompt { kind, player, options, min: n, max: n }
}

/// The set prompt the engine is waiting on, or `None` if what it is waiting
/// on is not a set of cards.
///
/// One reading of the question, because there are two callers who must
/// agree about it: `legal_actions_while_awaiting` below, which offers the
/// prompt, and the handler that consumes the answer, which has to hold it
/// to the same `min`/`max` and the same option list the seat was shown.
/// `mulligan::bottom_cards` used to rebuild that judgement from the raw
/// `count` instead (issue #567).
pub(crate) fn pending_set_prompt(state: &GameState) -> Option<crate::actions::SetPrompt> {
    match state.awaiting_action.as_ref()? {
        AwaitingAction::DiscardToHandSize { player, discard_count } =>
            Some(hand_set_prompt(state, *player, *discard_count,
                crate::actions::SetPromptKind::DiscardToHandSize)),
        AwaitingAction::BottomAfterMulligan { player, count } =>
            Some(hand_set_prompt(state, *player, *count,
                crate::actions::SetPromptKind::BottomAfterMulligan)),
        _ => None,
    }
}

/// The legal actions for the pending `awaiting_action`, or `None` if the
/// engine is not waiting on one.
pub(crate) fn legal_actions_while_awaiting(
    state: &GameState,
    registry: &CardRegistry,
) -> Option<LegalActions> {
    let awaiting = state.awaiting_action.as_ref()?;
    Some(match awaiting {
        AwaitingAction::DeclareAttackers => {
            let active = state.active_player;
            let eligible = combat::eligible_attackers(state, active, registry);
            let defending = state.opponent(active);
            // Find creatures that must attack (e.g., enchanted by Furor of the Bitten).
            let must_attack: Vec<ObjectId> = eligible
                .iter()
                .filter(|&&id| state.must_attack(id, registry))
                .copied()
                .collect();
            LegalActions {
                actions: vec![],
                combat_prompt: Some(crate::actions::CombatPrompt::ChooseAttackers {
                    eligible,
                    must_attack,
                    defending_player: defending,
                    // CR 508.1b: each attacker may be sent at the player or at
                    // a planeswalker that player controls.
                    defending_planeswalkers: state.objects_in_zone(crate::types::Zone::Battlefield, defending)
                        .iter()
                        .filter(|o| state.has_card_type(o.id, crate::types::CardType::Planeswalker, registry))
                        .map(|o| o.id)
                        .collect(),
                }),
                castable_spells: vec![],
                activatable_abilities: vec![],
                context: Some("DECLARE ATTACKERS".into()),
                resolution_prompt: None,
                set_prompt: None,
                mana_ability_copies: vec![],
                not_again: vec![],
            }
        }
        AwaitingAction::DeclareBlockers { defending_player } => {
            let eligible_blockers = combat::eligible_blockers(state, *defending_player, registry);
            let attacker_ids: Vec<_> = state
                .combat
                .as_ref()
                .map(|c| c.attackers.keys().copied().collect())
                .unwrap_or_default();
            let legal_blocks = combat::legal_blocks(state, &eligible_blockers, &attacker_ids, registry);
            // CR 509.1b: tell the defender up front which attackers need 2+
            // blockers (menace, Terror of Kruin Pass), so clients can refuse
            // an under-minimum declaration instead of the engine silently
            // discarding it (issue #72).
            let min_blockers = attacker_ids.iter()
                .map(|&att| (att, combat::minimum_blockers(state, att, registry)))
                .filter(|&(_, min)| min > 1)
                .collect();
            LegalActions {
                actions: vec![],
                combat_prompt: Some(crate::actions::CombatPrompt::ChooseBlockers {
                    eligible_blockers,
                    attackers: attacker_ids,
                    legal_blocks,
                    min_blockers,
                }),
                castable_spells: vec![],
                activatable_abilities: vec![],
                context: Some("DECLARE BLOCKERS".into()),
                resolution_prompt: None,
                set_prompt: None,
                mana_ability_copies: vec![],
                not_again: vec![],
            }
        }
        AwaitingAction::DiscardToHandSize {
            discard_count, ..
        } => LegalActions {
            // CR 514.1: the cards are chosen, not picked out of a list of
            // every way of choosing them. Enumerating the subsets is
            // C(hand, n) rows of "Discard A, B, C" — 35 of them at a hand
            // of seven discarding three — and reading a menu like that is
            // working a combination lock.
            actions: vec![],
            set_prompt: pending_set_prompt(state),
            combat_prompt: None,
            castable_spells: vec![],
            activatable_abilities: vec![],
            context: Some(format!(
                "DISCARD {} CARD{}",
                discard_count,
                if *discard_count == 1 { "" } else { "S" }
            )),
            resolution_prompt: None,
            mana_ability_copies: vec![],
            not_again: vec![],
        },
        AwaitingAction::MulliganDecision { player } => {
            let mull_count = state.get_player(*player).mulligan_count;
            // CR 103.5: "a player can take mulligans until their opening
            // hand would be zero cards, after which they may not take
            // further mulligans". `advance_mulligan_phase` asks nobody who
            // has taken seven; a position handed in that does is not
            // offered an eighth.
            let mut actions = vec![Action::MulliganKeep];
            if (mull_count as usize) < crate::state::OPENING_HAND_SIZE {
                actions.push(Action::MulliganMull);
            }
            LegalActions {
                actions,
                combat_prompt: None,
                castable_spells: vec![],
                activatable_abilities: vec![],
                context: Some(format!(
                    "MULLIGAN DECISION (mulligans taken: {mull_count})"
                )),
                resolution_prompt: None,
                set_prompt: None,
                mana_ability_copies: vec![],
                not_again: vec![],
            }
        }
        AwaitingAction::BottomAfterMulligan { count, .. } => {
            // CR 103.5: the cards are chosen. This used to enumerate every
            // subset so the action list was self-contained for simple
            // players, which is C(hand, count) entries — 35 at "bottom 3 of
            // 7", 14 of them printing as the same five lines at 100
            // columns. The prompt says which cards and how many; every
            // player builds the answer from that.
            LegalActions {
                actions: vec![],
                set_prompt: pending_set_prompt(state),
                combat_prompt: None,
                castable_spells: vec![],
                activatable_abilities: vec![],
                context: Some(format!(
                    "BOTTOM {} CARD{} AFTER MULLIGAN",
                    count,
                    if *count == 1 { "" } else { "S" }
                )),
                resolution_prompt: None,
                mana_ability_copies: vec![],
                not_again: vec![],
            }
        }
        AwaitingAction::ResolutionChoice {
            choice,
            source,
            player,
            ..
        } => {
            use crate::actions::ResolvedChoice;
            use crate::state::ResolutionChoiceKind;
            // An ability asking its question is named as it went on the
            // stack: Garruk, the Veil-Cursed's search, after his own cost
            // killed him, was headed "Garruk Relentless (#3)" (#980).
            let source_name = state.resolving_source_name(*source);
            // "Pay" taps whatever the engine's plan picks (CR 608.2g), so the
            // question says what that is, the way every cast row names its
            // tap plan. Said in the description rather than a row label
            // because the description is the one text every seat shows —
            // the terminal's heading, the model's prompt, the page's title —
            // and `PayDecision(true)` carries nothing to label (issue #621).
            let annotated;
            let choice = match choice {
                ResolutionChoiceKind::PayOrNot { description, cost, spell_id, source_spell_id } => {
                    match crate::engine::mana_sources::payment_plan_with_sources(
                        state, *player, cost, registry)
                    {
                        Some(plan) => {
                            let how = if plan.is_empty() {
                                "paid from your mana pool".to_string()
                            } else {
                                crate::cards::helpers::format_tap_plan_names(state, &plan)
                            };
                            annotated = ResolutionChoiceKind::PayOrNot {
                                description: format!("{description} (Pay: {how})"),
                                cost: cost.clone(),
                                spell_id: *spell_id,
                                source_spell_id: *source_spell_id,
                            };
                            &annotated
                        }
                        None => choice,
                    }
                }
                // The offers are one per card, not per copy (#721), so with
                // two copies among the cards looked at the rows were the only
                // place they were shown and one of them was never seen: the
                // second Moan of the Unhallowed going to the graveyard
                // (#1018, CR 701.20e). The copies are said in the one text
                // every seat shows, at the front of the question, since the
                // page cuts a long title at its end.
                ResolutionChoiceKind::ChooseFromLookedAt { description, looked_at } => {
                    match crate::cards::helpers::copies_note(state, looked_at) {
                        Some(note) => {
                            let what = if description.is_empty() {
                                format!("{source_name}: choose a card")
                            } else {
                                description.clone()
                            };
                            let description = match what.split_once(": ") {
                                Some((who, question)) => format!("{who}: ({note}) {question}"),
                                None => format!("({note}) {what}"),
                            };
                            annotated = ResolutionChoiceKind::ChooseFromLookedAt {
                                description,
                                looked_at: looked_at.clone(),
                            };
                            &annotated
                        }
                        None => choice,
                    }
                }
                _ => choice,
            };
            let actions = match choice {
                ResolutionChoiceKind::PayOrNot { cost, .. } => {
                    // Declining is always available; paying is offered only
                    // when the player can actually produce the mana, here
                    // or by tapping (CR 608.2g).
                    let mut acts = Vec::new();
                    if can_pay_with_sources(state, *player, cost, registry) {
                        acts.push(Action::ResolveChoice {
                            choice: ResolvedChoice::PayDecision(true),
                        });
                    }
                    acts.push(Action::ResolveChoice {
                        choice: ResolvedChoice::PayDecision(false),
                    });
                    acts
                }
                ResolutionChoiceKind::ChooseTarget {
                    options, optional, ..
                } => {
                    let mut acts: Vec<Action> = options
                        .iter()
                        .map(|t| Action::ResolveChoice {
                            choice: ResolvedChoice::ChosenTarget(Some(t.clone())),
                        })
                        .collect();
                    if *optional {
                        acts.push(Action::ResolveChoice {
                            choice: ResolvedChoice::ChosenTarget(None),
                        });
                    }
                    acts
                }
                ResolutionChoiceKind::YesNo { .. } => {
                    vec![
                        Action::ResolveChoice {
                            choice: ResolvedChoice::YesNoDecision(true),
                        },
                        Action::ResolveChoice {
                            choice: ResolvedChoice::YesNoDecision(false),
                        },
                    ]
                }
                // One offer per card here too: two copies in a hand are the
                // same card, and which of them is discarded or put down is
                // no choice. Per copy, Civilized Scholar's discard was seven
                // rows for two answers and the random seat weighted its pick
                // by copy count (#739).
                ResolutionChoiceKind::ChooseCardFromHand { cards, .. } =>
                    crate::cards::helpers::one_of_each_card(state, cards.clone())
                    .into_iter()
                    .map(|id| Action::ResolveChoice {
                        choice: ResolvedChoice::ChosenCard(id),
                    })
                    .collect(),
                // One offer per card, not per copy: the cards not taken all
                // go to the same place, so which of two copies is taken is
                // no choice (#721, the looked-at sibling of #692). The full
                // `looked_at` stays on the prompt for the handler.
                ResolutionChoiceKind::ChooseFromLookedAt { looked_at, .. } =>
                    crate::cards::helpers::one_of_each_card(state, looked_at.clone())
                    .into_iter()
                    .map(|id| Action::ResolveChoice {
                        choice: ResolvedChoice::ChosenCard(id),
                    })
                    .collect(),
                ResolutionChoiceKind::ChooseFromLibrary { options, .. } => options
                    .iter()
                    .map(|&id| Action::ResolveChoice {
                        choice: ResolvedChoice::ChosenCard(id),
                    })
                    // CR 701.23b: a search for a card of a stated quality, which
                    // every search of the pool is, may find none, so "take none
                    // of them" is always one of the answers.
                    .chain(std::iter::once(Action::ResolveChoice {
                        choice: ResolvedChoice::ChosenTarget(None),
                    }))
                    .collect(),
                ResolutionChoiceKind::ChooseCardType { options, .. } => options
                    .iter()
                    .enumerate()
                    .map(|(i, name)| Action::ResolveChoice {
                        choice: ResolvedChoice::ChosenIndex(i, name.clone()),
                    })
                    .collect(),
                ResolutionChoiceKind::DividePermanentsIntoPiles { .. } => {
                    // Structured prompt — enumerating every subset is 2^N
                    // actions, which on a wide board is an out-of-memory
                    // abort, not a menu (issue #142: 36 permanents asked for
                    // a 64 GiB Vec). Players see the permanent list in
                    // `resolution_prompt` and construct a ChosenSubset
                    // directly; submit_action validates membership.
                    vec![]
                }
                ResolutionChoiceKind::ChoosePile { pile_1, pile_2, .. } => {
                    let fmt_pile = |ids: &[ObjectId]| -> String {
                        if ids.is_empty() {
                            return "empty".to_string();
                        }
                        ids.iter()
                            .filter_map(|id| state.objects.get(id).map(|o| o.name.clone()))
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    vec![
                        Action::ResolveChoice {
                            choice: ResolvedChoice::ChosenIndex(
                                0,
                                format!("Pile A: [{}]", fmt_pile(pile_1)),
                            ),
                        },
                        Action::ResolveChoice {
                            choice: ResolvedChoice::ChosenIndex(
                                1,
                                format!("Pile B: [{}]", fmt_pile(pile_2)),
                            ),
                        },
                    ]
                }
                ResolutionChoiceKind::ChooseCardName { options, .. } => options
                    .iter()
                    .enumerate()
                    .map(|(i, name)| Action::ResolveChoice {
                        choice: ResolvedChoice::ChosenIndex(i, name.clone()),
                    })
                    .collect(),
                ResolutionChoiceKind::ChooseTriggerOrder { options, .. }
                | ResolutionChoiceKind::AssignCombatDamage { options, .. }
                | ResolutionChoiceKind::ChooseDamageEffect { options, .. } => options
                    .iter()
                    .enumerate()
                    .map(|(i, name)| Action::ResolveChoice {
                        choice: ResolvedChoice::ChosenIndex(i, name.clone()),
                    })
                    .collect(),
                ResolutionChoiceKind::ChooseXFunding { .. }
                | ResolutionChoiceKind::ChooseTargetSet { .. }
                | ResolutionChoiceKind::ChooseObjectSet { .. }
                | ResolutionChoiceKind::ChooseExileFromGraveyard { .. } => {
                    // Structured prompt — can't be enumerated as a flat
                    // action list. Player implementations see the
                    // `resolution_prompt` field and construct the
                    // response directly (XFunding / ChosenExileSet).
                    vec![]
                }
            };
            let context = match choice {
                ResolutionChoiceKind::ChooseTarget { description, .. }
                | ResolutionChoiceKind::PayOrNot { description, .. }
                | ResolutionChoiceKind::ChooseCardFromHand { description, .. }
                | ResolutionChoiceKind::ChooseCardName { description, .. }
                | ResolutionChoiceKind::ChooseXFunding { description, .. }
                | ResolutionChoiceKind::ChooseExileFromGraveyard { description, .. }
                | ResolutionChoiceKind::ChooseTargetSet { description, .. }
                | ResolutionChoiceKind::ChooseObjectSet { description, .. }
                | ResolutionChoiceKind::ChooseTriggerOrder { description, .. }
                | ResolutionChoiceKind::AssignCombatDamage { description, .. }
                | ResolutionChoiceKind::ChooseDamageEffect { description, .. } => {
                    description.clone()
                }
                // The description says what is being decided AND carries the
                // information the decision runs on — Delver of Secrets names
                // the looked-at top card there (CR 701.20e), and the generic
                // header hid it, making the reveal choice blind (issue #87).
                ResolutionChoiceKind::YesNo { description, .. } if !description.is_empty() => {
                    description.clone()
                }
                ResolutionChoiceKind::YesNo { .. } => format!("{source_name}: choose yes or no"),
                // The description says what choosing does ("Forbidden
                // Alchemy: choose a card to put into your hand") — same
                // rule as YesNo above (issues #87/#95).
                ResolutionChoiceKind::ChooseFromLookedAt { description, .. }
                    if !description.is_empty() => description.clone(),
                ResolutionChoiceKind::ChooseFromLookedAt { .. } => {
                    format!("{source_name}: choose a card")
                }
                ResolutionChoiceKind::ChooseFromLibrary { .. } => {
                    format!("{source_name}: search library")
                }
                ResolutionChoiceKind::ChooseCardType { options, .. } => {
                    let opts = options
                        .iter()
                        .enumerate()
                        .map(|(i, name)| format!("{i}: {name}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("{source_name}: choose a card type ({opts})")
                }
                ResolutionChoiceKind::DividePermanentsIntoPiles { .. } => {
                    format!("{source_name}: divide into piles")
                }
                ResolutionChoiceKind::ChoosePile { pile_1, pile_2, .. } => {
                    let fmt_pile = |ids: &[ObjectId]| -> String {
                        if ids.is_empty() {
                            return "empty".to_string();
                        }
                        ids.iter()
                            .filter_map(|id| state.objects.get(id).map(|o| o.name.clone()))
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    // The piles are lettered, not numbered, here and on the
                    // rows and in the log: the heading said "0:"/"1:" while
                    // the rows said "Pile 1"/"Pile 2", so the menu's `1` was
                    // "Pile 2" and a player who typed the number they read
                    // sacrificed the other pile (issue #636).
                    format!(
                        "{}: choose which pile to sacrifice (Pile A: [{}], Pile B: [{}])",
                        source_name,
                        fmt_pile(pile_1),
                        fmt_pile(pile_2)
                    )
                }
            };
            // CR 603.3b makes an ordering choice identify what is being
            // ordered, and the trigger menu does. The decisions it orders
            // did not: control two Thraben Sentries, lose a third creature,
            // and the menu names both sources — and then puts up two
            // byte-identical "Transform Thraben Sentry into Thraben
            // Militia?" prompts with nothing saying which Sentry either one
            // will flip. One may be a summoning-sick body just cast and the
            // other an untapped vigilance blocker, and Thraben Militia has
            // lost vigilance, so yes on one and no on the other are
            // materially different plays; the only way to find out which
            // was which was to answer and read the log (issue #362).
            //
            // A decision names the permanent it is about whenever the card's
            // name alone cannot, which is a property of the board, not of
            // the card — so every prompt raised from a permanent gets this,
            // not the handful that have been noticed. The tail is the one
            // the target pickers and the ordering menu already use.
            //
            // The ordering menu itself is excluded: it is about a SET of
            // sources and tags them inside its own options.
            let context = if matches!(choice, ResolutionChoiceKind::ChooseTriggerOrder { .. })
                || !crate::engine::cards_flow::source_needs_disambiguating(
                    state, registry, *player, *source)
            {
                context
            } else {
                format!("{context}{}",
                    crate::engine::cards_flow::source_tag(state, registry, *source))
            };
            LegalActions {
                actions,
                combat_prompt: None,
                castable_spells: vec![],
                activatable_abilities: vec![],
                context: Some(context),
                resolution_prompt: Some(choice.clone()),
                set_prompt: None,
                mana_ability_copies: vec![],
                not_again: vec![],
            }
        }
    })
}
