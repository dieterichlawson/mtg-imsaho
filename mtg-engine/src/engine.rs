//! The rules engine: legal actions, applying a chosen action, and the loop
//! that drives a game from setup to a result.
//!
//! Split by what each part is *for*, since this file was once 4,576 lines and
//! over half of it was two functions:
//!
//! - [`actions`] — applying a chosen [`Action`], one module per variant.
//! - [`legal`] — enumerating what a player may do right now.
//! - [`costs`] — what a spell costs to cast (CR 601.2f).
//! - [`mana_sources`] — producing mana and paying costs with it.
//! - [`targeting`] — what a spell or ability may point at.
//! - [`effects`] — applying a resolved effect.
//! - [`cards_flow`] — drawing, milling, discarding.
//! - [`loops`] — ending the loops the players' choices keep going (CR 733.3).

pub(crate) mod actions;
pub(crate) mod legal;
pub(crate) mod cards_flow;
pub(crate) mod costs;
pub(crate) mod effects;
mod loops;
mod mana_sources;
pub(crate) mod targeting;

pub use cards_flow::{discard_cards, draw_cards, mill_cards, mill_one};
/// What a graveyard card may be cast for, which granted flashback's proof
/// reads (`proofs::actions::until_end_of_turn`): named here in every
/// build, the proofs being the only reader, so that no line of this file
/// is another in theirs.
#[allow(unused_imports)]
pub(crate) use legal::casting::{granted_flashback_costs, graveyard_cast_costs};
pub(crate) use cards_flow::card_list;
pub use effects::apply_pending_effect;
pub use costs::{
    AdditionalCostPlan, CastMethod, SpellCost, additional_cost_plan, alternative_costs,
    cost_to_cast, effective_spell_cost, pay_exile_creatures,
};
pub use mana_sources::{
    activate_mana_source, activate_mana_source_reserving, available_mana_abilities,
    can_pay_with_sources, pay_cost_with_sources, payment_plan_with_sources,
};
pub use targeting::can_be_targeted_by;
pub(crate) use targeting::can_target_player;

pub(crate) use cards_flow::{a_mana_tap_would_matter, announced_targets_suffix, card_name, has_castable_with_potential_mana, notify_discard};
pub(crate) use effects::{finalize_spell_cast, finish_spell_resolution_if_idle};
pub(crate) use mana_sources::{
    activatable_mana_abilities, gather_mana_sources, prevents_artifact_abilities,
};
pub(crate) use targeting::{
    arity_ok,
    matches_target_filter,
    build_cast_target_spec, detect_modal_choice_mode, generate_ability_targets,
    generate_cast_actions_with_targets,
    set_slot,
    valid_targets_for_req,
};


use crate::actions::Action;
use crate::cards::CardRegistry;
use crate::combat;
use crate::events::GameEvent;
use crate::ids::{CardId, ObjectId, PlayerId};
use crate::mana;
use crate::sba::check_state_based_actions;
use crate::stack;
use crate::state::{AwaitingAction, GameState, LogLevel};
use crate::triggers;
use crate::types::{Zone, CardType, ContinuousEffect, Keyword, Step};

/// A decklist: card name -> count.
#[derive(Clone)]
pub struct Decklist {
    pub entries: Vec<(String, u32)>,
}

/// Configuration for setting up a game.
pub struct GameConfig {
    pub player_names: Vec<String>,
    pub decklists: Vec<Decklist>,
    pub starting_life: i32,
    /// Which player is on the play (goes first). `None` means `setup_game`
    /// will pick `PlayerId(0)` by default. Callers that want to honour
    /// proper MTG rules (randomised game 1, loser-chooses for games 2+)
    /// should set this explicitly.
    pub starting_player: Option<PlayerId>,
    /// Seed for every random decision the game makes — shuffles, coin flips,
    /// "at random" choices. `None` draws a fresh one, so games differ; setting
    /// it replays a game exactly.
    pub rng_seed: Option<u64>,
}

/// Result of `legal_actions`: a list of actions plus an optional combat prompt.
/// When a combat prompt is present, the player should construct a
/// DeclareAttackers/DeclareBlockers action from it (not pick from the actions list).
#[derive(Clone, serde::Serialize)]
pub struct LegalActions {
    pub actions: Vec<Action>,
    pub combat_prompt: Option<crate::actions::CombatPrompt>,
    /// Castable spells with valid target options, for interactive target selection.
    /// Each entry is one castable spell (collapsed view). The `actions` list still
    /// contains the fully-expanded `CastSpell` entries for LLM/random players.
    pub castable_spells: Vec<crate::actions::CastableSpell>,
    /// Activated abilities with valid target options, for interactive target selection.
    /// Each entry is one ability (collapsed view). The `actions` list still
    /// contains the fully-expanded `ActivateAbility` entries.
    pub activatable_abilities: Vec<crate::actions::ActivatableAbility>,
    /// Human-readable description of why the player has priority or needs to act.
    pub context: Option<String>,
    /// Set when the engine is waiting on a structured mid-resolution choice
    /// (e.g. X-cost funding). Player implementations inspect this to produce
    /// a tailored prompt + response. When present, `actions` is empty —
    /// the only legal response is an `Action::ResolveChoice` constructed by
    /// the player based on this prompt's payload.
    pub resolution_prompt: Option<crate::state::ResolutionChoiceKind>,
    /// Set when the answer is a SET of objects picked out of a list rather
    /// than one row of a menu — the mulligan bottoming and the cleanup
    /// discard. `actions` is empty; the player marks what it wants out of
    /// `options` and answers with `SetPrompt::answer`.
    pub set_prompt: Option<crate::actions::SetPrompt>,
    /// The mana abilities `actions` folded away: one `ActivateManaAbility`
    /// per other permanent that could activate the same ability of the
    /// same card as an offered one. With five untapped Forests `actions`
    /// offers one "Tap Forest" (the CLI's menu and the LLM's schema want
    /// one row per card); these are the other four, which a surface that
    /// hangs verbs off each permanent — the page — offers on the Forest
    /// itself, and which [`Self::permits`] accepts like the offered one
    /// (issue #1003). Only permanents that could activate now are here: a
    /// tapped Forest or a summoning-sick Elves is not.
    pub mana_ability_copies: Vec<Action>,
    /// What the acting player would be offered and is not, because the game
    /// has been in this position before, what they chose in it then led
    /// back to it, and they are the one who must now choose otherwise (CR
    /// 733.3). `context`, and the description of a prompt that has one, say
    /// so in words. Only the game loop, which remembers where the game has
    /// been, puts anything here ([`legal_actions`] cannot).
    pub not_again: Vec<Action>,
}

impl LegalActions {
    /// The offer the game loop makes in place of a pass it would make on a
    /// player's behalf, when [`crate::state::GameState::observe_every_submit`] asks to see
    /// every submitted action: the pass (and the ever-present concede), and
    /// nothing else — not even a context line, which every real priority
    /// offer carries.
    #[must_use]
    pub fn observed_pass() -> Self {
        LegalActions {
            actions: vec![Action::PassPriority, Action::Concede],
            combat_prompt: None,
            castable_spells: vec![],
            activatable_abilities: vec![],
            context: None,
            resolution_prompt: None,
            set_prompt: None,
            mana_ability_copies: vec![],
            not_again: vec![],
        }
    }

    /// Whether this is [`LegalActions::observed_pass`]: a pass the loop
    /// would have made itself had nobody been watching. A player whose own
    /// bookkeeping reacts to every offer it sees has to answer it as the
    /// loop would, without being moved by it, or watching a game
    /// (`--check-invariants`, a gui seat) changes it (#956).
    #[must_use]
    pub fn is_observed_pass(&self) -> bool {
        self.context.is_none()
            && matches!(self.actions.as_slice(), [Action::PassPriority, Action::Concede])
            && self.combat_prompt.is_none()
            && self.castable_spells.is_empty()
            && self.activatable_abilities.is_empty()
            && self.resolution_prompt.is_none()
            && self.set_prompt.is_none()
            && self.mana_ability_copies.is_empty()
    }

    /// Whether this offers the acting player nothing at all — no menu and
    /// no prompt of any kind.
    ///
    /// Four places asked this question with four copies of the same list of
    /// fields: the mulligan loop, the game loop, the runner's checks and the
    /// fuzz harness. Adding a fourth kind of prompt left three of them
    /// saying a bottoming was a game with nothing to do — the mulligan loop
    /// silently skipped it and kept a seven-card hand, and the fuzzer
    /// reported a stuck game. One place to add the next kind to.
    #[must_use]
    pub fn offers_nothing(&self) -> bool {
        self.actions.is_empty()
            && self.combat_prompt.is_none()
            && self.resolution_prompt.is_none()
            && self.set_prompt.is_none()
    }

    /// Whether this offer admits `action` — the gate between what a seat
    /// says and what the game does.
    ///
    /// The loop used to trust a seat to answer its own prompt, and a seat
    /// that did not corrupted the state rather than being ignored. A
    /// `PassPriority` sent at a declare-attackers prompt left the
    /// declaration outstanding (right) and moved priority to the non-active
    /// player anyway (wrong: CR 508.1 makes declaring attackers a turn-based
    /// action of the active player, and no player has priority until it is
    /// done). The same pass at a `ResolutionChoice` was executed while the
    /// choice stood, so the step machinery advanced past it and carried
    /// queued triggers into the declare-attackers step. Both are states
    /// `invariants/prompts.rs` exists to say the rules never produce, and
    /// both are reachable from any seat speaking the socket protocol
    /// (issue #514).
    ///
    /// This asks about *shape*, not validity. A menu row has to be a row
    /// that is on the menu. An answer a seat builds from a prompt rather
    /// than picks from a list — a mid-resolution choice — is admitted by
    /// the prompt it answers, and `submit_action` checks its contents,
    /// which is where that check has always lived.
    ///
    /// A declaration of attackers or blockers is not: one the rules do not
    /// allow is no declaration, "the game returns to the moment before"
    /// it, and the player declares again (CR 508.1, 509.1). The prompt
    /// holds all there is to judge it by ([`CombatPrompt::accepts`]).
    /// `submit_action` used to be handed it anyway and mend it, dropping
    /// the creatures that could not and adding those that must, so a
    /// player who blocked a creature with menace with one creature blocked
    /// nothing and was not asked again.
    ///
    /// [`CombatPrompt::accepts`]: crate::actions::CombatPrompt::accepts
    ///
    /// A set of cards is judged here too, because for a set
    /// prompt the shape *is* the contents: there is no menu row behind it
    /// to be wrong about and no handler that can refuse one. `discard_cards`
    /// discarded whatever it was handed and then cleared the prompt
    /// unconditionally, so a seat that answered the empty set kept its whole
    /// hand and the engine believed the cleanup step had happened — the hand
    /// grew by one a turn for thirty turns, with no panic, no invariant
    /// violation and no line in the log (issue #567). Refusing here leaves
    /// the prompt standing, which turns a silent rule-skip into the spin the
    /// progress watchdog catches, exactly as #514 intended. The one check
    /// written for this is `SetPrompt::accepts`, which had no caller.
    ///
    /// `Action` has no `PartialEq`, so a row is matched the way
    /// `invariants::legal`'s `distinct_offers` matches one: by its `Debug`
    /// form.
    #[must_use]
    pub fn permits(&self, action: &Action) -> bool {
        use crate::actions::SetPromptKind;
        match action {
            // Not a game action at all: the harness is stopping, not the
            // player (issue #233). The loop returns on it before asking.
            Action::AbandonGame => true,
            // CR 104.3a: a player may concede at any time. No prompt lists
            // it, so no prompt may refuse it either: of the player asked,
            // and of one who is not.
            Action::Concede | Action::PlayerConcedes { .. } => true,
            // The harness's, for a seat that stopped answering (#742): like
            // `AbandonGame`, never listed and never refused here.
            Action::Forfeit => true,
            Action::DeclareAttackers { .. } | Action::DeclareBlockers { .. } =>
                self.combat_prompt.as_ref().is_some_and(|prompt| prompt.accepts(action)),
            Action::DiscardCards { cards } => matches!(&self.set_prompt,
                Some(p) if p.kind == SetPromptKind::DiscardToHandSize && p.accepts(cards)),
            Action::BottomCards { cards } => matches!(&self.set_prompt,
                Some(p) if p.kind == SetPromptKind::BottomAfterMulligan && p.accepts(cards)),
            Action::ResolveChoice { .. } => self.resolution_prompt.is_some(),
            row => self.actions.iter().chain(&self.mana_ability_copies).any(|a| a == row),
        }
    }
}














/// Everything else `player` could pay mana for now, each keyed by the
/// object that would pay it: every spell in hand as it would be cast now
/// (cost changes applied), every way to cast a card from the graveyard
/// (flashback, CR 702.34a), and every activated ability of a permanent they
/// control whose other costs can be paid. What the auto-tapper protects
/// when it plans a payment, and what paying from the pool spends around
/// when it executes one — the two have to agree, or a plan that keeps a
/// spell castable is paid in a way that does not (issue #678).
///
/// It was the hand alone, so a plan spent the second Swamp Moan of the
/// Unhallowed's flashback needed (#838), tapped Nephalia Drownyard for {C}
/// and spent its own mill with it (#837), and paid during resolution, which
/// planned against nothing at all, with the only Mountain in hand's way
/// (#840).
pub(crate) fn mana_demands(state: &GameState, registry: &CardRegistry, player: PlayerId)
    -> Vec<(ObjectId, mana::Demand)>
{
    let mut demands: Vec<(ObjectId, mana::Demand)> = state.objects_in_zone(Zone::Hand, player).iter()
        .filter(|obj| !obj.is_token)
        .filter_map(|obj| {
            let data = registry.get(obj.card_id)?.card_data();
            data.cost.as_ref()
                .map(|c| (obj.id, mana::Demand {
                    cost: effective_spell_cost(state, registry, obj.card_id, c, player),
                    keep: None,
                }))
        })
        .collect();
    for obj in state.objects_in_zone(Zone::Graveyard, player).into_iter().filter(|obj| !obj.is_token) {
        for cost in legal::casting::graveyard_cast_costs(state, registry, obj.id, player) {
            demands.push((obj.id, mana::Demand { cost, keep: None }));
        }
    }
    let prevent_artifact_abilities = prevents_artifact_abilities(state, registry);
    for obj in state.objects_in_zone(Zone::Battlefield, player) {
        if prevent_artifact_abilities && state.has_card_type(obj.id, CardType::Artifact, registry) {
            continue;
        }
        for (_, ab) in legal::abilities::activated_abilities_of(state, registry, obj.id) {
            if ab.cost.symbols.is_empty()
                || (ab.requires_tap && (obj.tapped || state.has_summoning_sickness(obj.id, registry)))
                || (ab.once_per_turn && obj.abilities_activated_this_turn.contains(&ab.ability_index))
                || ab.counter_cost.is_some_and(|(kind, n)| state.get_counter_count(obj.id, kind) < n)
            {
                continue;
            }
            demands.push((obj.id, mana::Demand {
                cost: ab.cost.clone(),
                keep: ab.requires_tap.then_some(obj.id),
            }));
        }
    }
    demands
}

/// What paying from `player`'s pool should spend last: the pips the rest of
/// what they could pay for needs, leaving out what `paying_for` (the spell
/// being cast, or the permanent whose ability is being activated) needs,
/// which is no longer "the rest".
pub(crate) fn demand_reserve(state: &GameState, registry: &CardRegistry, player: PlayerId,
    paying_for: Option<ObjectId>) -> crate::types::ManaCost
{
    let costs: Vec<crate::types::ManaCost> = mana_demands(state, registry, player).into_iter()
        .filter(|(id, _)| Some(*id) != paying_for)
        .map(|(_, d)| d.cost)
        .collect();
    crate::mana::hand_reserve(&costs)
}

/// Compute all legal actions for the player who currently needs to act.
///
/// # Panics
/// Panics if internal invariants are violated while enumerating actions — for
/// example, if a just-confirmed-affordable flashback cost suddenly fails its
/// autotap lookup, or if other object/registry lookups that were checked
/// earlier in the function disagree with themselves later on.
pub fn legal_actions(state: &GameState, registry: &CardRegistry) -> LegalActions {
    use crate::actions::ActivatableAbilityOption;
    

    struct AbilityGroup {
        name: String,
        description: String,
        target_options: Vec<crate::actions::Target>,
        tap_plan: Vec<(ObjectId, usize)>,
        option_combos: Vec<ActivatableAbilityOption>,
        sorcery_speed: bool,
    }

    if state.is_game_over() {
        return LegalActions { actions: vec![], combat_prompt: None, castable_spells: vec![], activatable_abilities: vec![], context: None, resolution_prompt: None, set_prompt: None, mana_ability_copies: vec![], not_again: vec![] };
    }

    // If we're waiting for a specific action (attackers, blockers, discard),
    // the only legal moves are the ones that answer it.
    if let Some(la) = legal::awaiting::legal_actions_while_awaiting(state, registry) {
        return la;
    }

    let Some(player) = state.priority_player else {
        return LegalActions { actions: vec![], combat_prompt: None, castable_spells: vec![], activatable_abilities: vec![], context: None, resolution_prompt: None, set_prompt: None, mana_ability_copies: vec![], not_again: vec![] };
    };

    let mut actions = Vec::new();
    let mut castable_spells = Vec::new();

    // PassPriority is always available when you have priority.
    actions.push(Action::PassPriority);

    // Stony Silence: no ability of an artifact may be activated, mana
    // abilities included.
    let prevent_artifact_abilities = prevents_artifact_abilities(state, registry);
    let ctx = legal::Ctx {
        state,
        registry,
        player,
        prevent_artifact_abilities,
        is_sorcery_speed: state.step.is_main_phase()
            && state.stack.is_empty()
            && state.active_player == player,
        mana_sources: gather_mana_sources(state, player, registry),
        demands: mana_demands(state, registry, player),
        casting_banned: names_that_cant_be_cast(state, registry),
    };

    // Mana abilities: can activate anytime you have priority.
    // Deduplicate by card_id — if you have 5 untapped Forests, only show one "Tap Forest".
    // The copies folded away are kept beside the offer (issue #1003).
    let mut seen_mana_abilities: Vec<(CardId, usize)> = Vec::new();
    let mut mana_ability_copies: Vec<Action> = Vec::new();
    for obj in state.objects_in_zone(Zone::Battlefield, player) {
        // Stony Silence: skip mana abilities from artifacts.
        if prevent_artifact_abilities {
            if state.has_card_type(obj.id, CardType::Artifact, registry) { continue; }
        }
        for ma in activatable_mana_abilities(state, obj.id, registry) {
            let key = (obj.card_id, ma.ability_index);
            let action = Action::ActivateManaAbility {
                object_id: obj.id,
                ability_index: ma.ability_index,
            };
            if seen_mana_abilities.contains(&key) {
                mana_ability_copies.push(action);
            } else {
                seen_mana_abilities.push(key);
                actions.push(action);
            }
        }
    }



    legal::abilities::activated(&ctx, &mut actions);

    legal::abilities::loyalty(&ctx, &mut actions);




    legal::casting::from_hand(&ctx, &mut actions, &mut castable_spells);

    legal::casting::flashback(&ctx, &mut actions, &mut castable_spells);

    // Concede is always last.
    actions.push(Action::Concede);

    // Build context string based on game state.
    let context = if state.stack.is_empty() {
        // Normal priority — show the phase, with context for opponent's turn.
        let is_your_turn = state.active_player == player;
        let step_name = match state.step {
            Step::PrecombatMain => "MAIN PHASE 1",
            Step::PostcombatMain => "MAIN PHASE 2",
            Step::BeginCombat => "BEGIN COMBAT",
            Step::EndCombat => "END COMBAT",
            Step::Upkeep => "UPKEEP",
            Step::EndStep => "END STEP",
            Step::Draw => "DRAW",
            Step::DeclareAttackers => "AFTER ATTACKERS DECLARED",
            Step::DeclareBlockers => "AFTER BLOCKERS DECLARED",
            // CR 510.4: the first-strike combat damage step is its own step
            // and is named as such (issue #140).
            Step::CombatDamage if state.combat_damage_step_pending => "FIRST-STRIKE COMBAT DAMAGE",
            Step::CombatDamage => "COMBAT DAMAGE",
            Step::Untap => "UNTAP",
            Step::Cleanup => "CLEANUP",
        };
        if is_your_turn {
            step_name.into()
        } else {
            format!("OPPONENT'S TURN: {step_name}")
        }
    } else {
        // Responding to something on the stack.
        let top_name = match state.stack.last() {
            Some(crate::state::StackEntry::Spell(id)) => card_name(state, registry, *id),
            Some(crate::state::StackEntry::Trigger(t)) => t.display_name_with_state(registry, Some(state)),
            // As it went on the stack (CR 113.7a, #980).
            Some(crate::state::StackEntry::Ability { source_id, source_name: Some(name), .. }) =>
                format!("{name} (#{})", source_id.0),
            Some(crate::state::StackEntry::Ability { source_id, .. }) => card_name(state, registry, *source_id),
            None => "?".into(),
        };
        let caster = match state.stack.last() {
            Some(crate::state::StackEntry::Spell(id)) =>
                state.get_object(*id).map(|o| o.controller),
            Some(crate::state::StackEntry::Trigger(t)) => Some(t.controller()),
            Some(crate::state::StackEntry::Ability { activator, .. }) => Some(*activator),
            None => None,
        };
        let who = match caster {
            Some(p) if p == player => "your".into(),
            Some(p) => format!("p{}'s", p.0),
            None => "?".into(),
        };
        format!("RESPOND TO {who} {top_name}")
    };

    // Build collapsed activatable abilities from the expanded ActivateAbility actions.
    // Group by (object_id, source_card_id, ability_index) — including source_card_id
    // ensures aura-granted abilities don't collapse into native ones with the same
    // ability_index. Collect every (target, sacrifice) combo as well as the
    // de-duplicated target list. We capture the tap_plan from the first action in
    // each group so player UIs can display "(tap Forest, Mountain)" alongside the
    // ability label, like Cast does.
    let mut ability_map: std::collections::BTreeMap<(ObjectId, Option<crate::ids::CardId>, usize), AbilityGroup> =
        std::collections::BTreeMap::new();
    for action in &actions {
        if let Action::ActivateAbility { object_id, ability_index, targets, tap_plan, sacrifice, source_card_id, .. } = action {
            let entry = ability_map.entry((*object_id, *source_card_id, *ability_index)).or_insert_with(|| {
                let name = state.obj_name(*object_id);
                // Look up the description from the source card's behavior. For
                // native (source_card_id = None), use the object's own card.
                let lookup_card_id = source_card_id.unwrap_or_else(|| {
                    state.get_object(*object_id).map_or(crate::ids::CardId(0), |o| o.card_id)
                });
                let (desc, sorcery_speed) = registry.get(lookup_card_id)
                    .and_then(|b| {
                        b.activated_abilities(state, *object_id, registry)
                            .into_iter()
                            .find(|a| a.ability_index == *ability_index)
                            .map(|a| (a.description.clone(), a.sorcery_speed_only))
                    }).unwrap_or_default();
                AbilityGroup {
                    name,
                    description: desc,
                    sorcery_speed,
                    target_options: Vec::new(),
                    tap_plan: tap_plan.clone(),
                    option_combos: Vec::new(),
                }
            });
            for t in targets {
                if !entry.target_options.contains(t) {
                    entry.target_options.push(t.clone());
                }
            }
            entry.option_combos.push(ActivatableAbilityOption {
                targets: targets.clone(),
                sacrifice: *sacrifice,
            });
        }
    }
    // Sorted: this list is what the player picks an ability from by
    // position. `ability_map` was a `HashMap`, and draining it in map order
    // offered the same abilities under different indices on a replay of
    // the same game; it is ordered now, and the sort says by what.
    let mut ability_entries: Vec<_> = ability_map.into_iter().collect();
    ability_entries.sort_by_key(|((object_id, source_card_id, ability_index), _)| {
        (object_id.0, source_card_id.map_or(0, |c| c.0), *ability_index)
    });
    let activatable_abilities: Vec<crate::actions::ActivatableAbility> = ability_entries
        .into_iter()
        .map(|((object_id, source_card_id, ability_index), g)| {
            crate::actions::ActivatableAbility {
                object_id,
                ability_index,
                source_card_id,
                name: g.name,
                description: g.description,
                target_options: g.target_options,
                tap_plan: g.tap_plan,
                option_combos: g.option_combos,
                sorcery_speed: g.sorcery_speed,
            }
        })
        .collect();

    LegalActions { actions, combat_prompt: None, castable_spells, activatable_abilities, context: Some(context), resolution_prompt: None, set_prompt: None, mana_ability_copies, not_again: vec![] }
}











// Attacker/blocker enumeration removed — players now construct combat
// actions from CombatPrompt data. The engine validates on submission.




/// Apply a chosen action, returning the resulting game state.
///
/// A pure transition: the caller's state is untouched. Each `Action` variant
/// is handled by its own function in [`actions`]; this is the dispatch and the
/// bookkeeping either side of it.
pub fn submit_action(state: &GameState, action: &Action, registry: &CardRegistry) -> GameState {
    let mut new_state = state.clone();
    submit_action_on(&mut new_state, action, registry);
    new_state
}

/// [`submit_action`] played on the game itself and not on a copy of it:
/// every step of it but the copy. `submit_action` is a copy and this, so
/// what is shown of this is shown of an action as the game loop plays it;
/// the proofs that take a card through a cast and its resolution
/// (`proofs::through_the_stack`) run this, a copy of a whole game being
/// more than symbolic execution gets through.
pub(crate) fn submit_action_on(state: &mut GameState, action: &Action, registry: &CardRegistry) {
    let (over_on_entry, seq) = (state.is_game_over(), state.submit_seq);
    apply_action(state, action, registry);
    // CR 104.1: if the action ended the game, nothing after the end happened.
    state.settle_game_end(over_on_entry);
    // Counted once per action the caller submits; a cast that re-enters
    // through its own cost prompt is still one action.
    state.submit_seq = seq + 1;
    // The frozen end of the game counts the action that ended it too. An
    // action that ends the game from inside itself (a concede, since #764)
    // froze the state before this count, and whatever restores or saves
    // the frozen copy — a resume's "finished game" refusal — said one
    // action fewer than the runner's summary (#773).
    let seq = state.submit_seq;
    if let Some(frozen) = state.final_state.as_mut().filter(|_| !over_on_entry) {
        frozen.submit_seq = seq;
    }
}

pub(crate) fn submit_action_inner(state: &GameState, action: &Action, registry: &CardRegistry) -> GameState {
    let mut new_state = state.clone();
    apply_action(&mut new_state, action, registry);
    new_state
}

/// What an action does to the game it is played on, short of
/// [`submit_action_on`]'s bookkeeping for the game's end.
fn apply_action(state: &mut GameState, action: &Action, registry: &CardRegistry) {
    state.forget_events();

    let applied = match action {
        Action::PassPriority => actions::simple::pass_priority(state, registry),
        Action::PlayLand { object_id } =>
            actions::simple::play_land(state, *object_id, registry),
        Action::DiscardCards { cards } =>
            actions::simple::discard_cards(state, cards, registry),
        Action::Concede => actions::simple::concede(state, registry),
        Action::PlayerConcedes { player } => actions::simple::player_concedes(state, *player, registry),
        Action::Forfeit => actions::simple::forfeit(state, registry),
        // Not a game action: the harness is stopping. The game loop returns
        // before ever reaching here; a direct submit is a no-op (issue #233).
        Action::AbandonGame => Applied::ReturnNow,

        Action::CastSpell { object_id, targets, sacrifice, exile_count, exile_ids,
                            alternative_cost, tap_plan } =>
            actions::cast::cast_spell(state, *object_id, targets, *sacrifice,
                *exile_count, exile_ids, alternative_cost.as_ref(), tap_plan, registry),

        Action::ActivateManaAbility { object_id, ability_index } =>
            actions::abilities::activate_mana_ability(state, *object_id, *ability_index, registry),
        Action::ActivateAbility { object_id, ability_index, targets, tap_plan, sacrifice,
                                  source_card_id, .. } =>
            actions::abilities::activate_ability(state, *object_id, *ability_index,
                targets, tap_plan, *sacrifice, *source_card_id, registry),
        Action::ActivateLoyaltyAbility { object_id, ability_index, targets } =>
            actions::abilities::activate_loyalty_ability(state, *object_id, *ability_index,
                targets, registry),

        Action::DeclareAttackers { attackers, planeswalker_attacks } =>
            actions::combat::declare_attackers(state, attackers, planeswalker_attacks, registry),
        Action::DeclareBlockers { assignments } =>
            actions::combat::declare_blockers(state, assignments, registry),

        Action::MulliganKeep => actions::mulligan::mulligan_keep(state, registry),
        Action::MulliganMull => actions::mulligan::mulligan_mull(state, registry),
        Action::BottomCards { cards } =>
            actions::mulligan::bottom_cards(state, cards, registry),

        Action::ResolveChoice { choice: resolved } =>
            actions::choices::resolve_choice(state, resolved, registry),
    };

    match applied {
        // The handler asked to return this state verbatim, skipping the
        // end-of-action cleanup below — it is mid-way through a choice chain.
        Applied::ReturnNow => {
            state.prune_effects_on_departed_objects();
            return;
        }
        // The handler re-entered submit_action (a cast resumed after its
        // prompts were answered); that call already did the cleanup.
        Applied::Replace(s) => {
            *state = s;
            return;
        }
        Applied::Continue => {}
    }

    finish_spell_resolution_if_idle(state, registry);
    state.prune_effects_on_departed_objects();
}

/// What an action handler wants `submit_action` to do once it returns.
///
/// The arms of the old single-function `submit_action` reached this by falling
/// off the end or by an early `return`; as separate functions they have to say
/// so explicitly.
pub(crate) enum Applied {
    /// Run the end-of-action cleanup and return.
    Continue,
    /// Return immediately, skipping the cleanup.
    ReturnNow,
    /// Return this state instead — the handler produced it by re-entering
    /// `submit_action`.
    Replace(GameState),
}



/// Pick a starting player for game 1 of a match by a fair coin flip
/// (uniform over `num_players`). Per MTG tournament rules, the player
/// chosen always elects to play first in this implementation — declining
/// to play is a legal choice but is almost never strategically correct.
///
/// One of the two places the engine reaches outside itself for randomness,
/// and for the same reason as the other (`setup_game` seeding
/// `GameState::rng_state`): this answers a question asked *before* there is a
/// game to ask it of. Everything the game itself decides at random — coin
/// flips, "at random" choices, shuffles — draws from the seeded stream on
/// `GameState`, so a game replays exactly from its seed.
///
/// # Panics
/// Panics if `num_players` is 0.
#[must_use]
pub fn random_starting_player(num_players: u8) -> PlayerId {
    use rand::Rng;
    assert!(num_players >= 1, "random_starting_player needs at least 1 player");
    PlayerId(rand::thread_rng().gen_range(0..num_players))
}

/// Pick the starting player for the next game of a match, baking in the
/// "loser always chooses to play first" strategic default.
///
/// Per MTG tournament rules (MTR §2.3) the loser of the previous game is
/// the one who *chooses* who takes the first turn of the next game. In
/// practice the loser effectively always elects to play first — going on
/// the draw is a legitimate but extremely rare strategic choice, and
/// never correct in Limited. This helper bakes in that default choice
/// and returns the loser directly; callers who want to expose play/draw
/// as a real decision should implement their own flow.
///
/// - `previous_starter`: who was on the play in the previous game
/// - `previous_winner`: the previous game's winner, or `None` for a draw
/// - `num_players`: currently only 2-player matches are supported
///
/// On a drawn game there is no loser, so the previous starter stays on
/// the play (per MTR §2.3 — the pre-game choice simply persists).
///
/// # Panics
/// Panics if `num_players` is not 2; only 2-player matches are supported.
#[must_use]
pub fn next_starter_loser_plays(
    previous_starter: PlayerId,
    previous_winner: Option<PlayerId>,
    num_players: u8,
) -> PlayerId {
    assert_eq!(num_players, 2,
        "next_starter_loser_plays only supports 2-player matches");
    match previous_winner {
        None => previous_starter,
        Some(winner) => PlayerId(1 - winner.0),
    }
}

/// Set up a new game: create objects, shuffle libraries, draw opening hands.
///
/// # Panics
/// Panics if `config.starting_player` is set to a `PlayerId` outside the
/// range of players in the config, or if any card name in a decklist is not
/// present in `registry`.
#[must_use]
pub fn setup_game(config: &GameConfig, registry: &CardRegistry) -> GameState {
    let num_players = u8::try_from(config.player_names.len()).unwrap_or(u8::MAX);
    let mut state = GameState::new(num_players);

    // Set starting life.
    for p in &mut state.players {
        p.life = config.starting_life;
    }

    // Seed the game's randomness before anything draws from it. Without a
    // seed from the caller, one from the OS — so an unconfigured game is a
    // different game each time, and a configured one is the same game every
    // time.
    state.rng_state = config.rng_seed.unwrap_or_else(|| {
        use rand::Rng;
        rand::thread_rng().gen()
    });

    // Who takes the first turn. An explicit choice from the caller wins
    // (loser-chooses for games 2+, or a --on-the-play flag); otherwise the
    // opening player is determined at random (CR 103.1), from the seeded
    // stream so a --seed game replays identically. Defaulting to p0 made
    // --deck1 win the die roll 100% of the time, biasing every recorded
    // match and A/B deck test (issue #112).
    if let Some(starting) = config.starting_player {
        assert!(
            starting.0 < num_players,
            "starting_player {starting:?} out of range for {num_players}-player game",
        );
        state.active_player = starting;
    } else {
        state.active_player =
            PlayerId(u8::try_from(state.random_below(u64::from(num_players))).unwrap_or(0));
    }

    // Create card objects for each player's deck.
    for (player_idx, decklist) in config.decklists.iter().enumerate() {
        let player_id = PlayerId(u8::try_from(player_idx).unwrap_or(u8::MAX));
        let mut library_ids = Vec::new();

        for (card_name, count) in &decklist.entries {
            let card_id = registry.get_id_by_name(card_name)
                .unwrap_or_else(|| panic!("Unknown card: {card_name}"));

            for _ in 0..*count {
                let obj_id = state.create_card(card_id, player_id, Zone::Library, registry);
                // Printed characteristics are NOT copied onto the object: they
                // live on the card's active face and are read through the
                // characteristics accessors. Copying them here was the source
                // of a test/production split — a real game's objects had
                // populated `card_types`/`subtypes`/`colors` while every object
                // built by `create_object` (tests, tokens, reanimation) had them
                // empty, so code reading the raw fields worked in play and
                // silently did nothing under test. `name` stays as a display
                // cache; `name_of` is the authoritative read.
                let obj = state.get_object_mut(obj_id).expect("object must exist for library draw");
                obj.name.clone_from(card_name);
                library_ids.push(obj_id);
            }
        }

        // Shuffle the library.
        state.shuffle(&mut library_ids);
        state.get_player_mut(player_id).library_order = library_ids;
    }

    state.log(
        LogLevel::Milestone,
        format!("Game started (p{} on the play)", state.active_player.0),
    );

    // Draw opening hands (7 cards each).
    for player_idx in 0..num_players {
        let player_id = PlayerId(player_idx);
        let _ = draw_cards(&mut state, player_id, 7, registry);
    }

    state.events.push(GameEvent::GameStarted);

    // Enter the London mulligan phase. The first turn banner is logged once
    // the mulligan phase completes (see advance_mulligan_phase).
    state.log(LogLevel::Milestone, "Mulligan phase".into());
    state.awaiting_action = Some(AwaitingAction::MulliganDecision {
        player: state.active_player,
    });
    state
}

/// Drive the London mulligan phase forward after a declaration or a
/// bottoming (CR 103.5).
///
/// The phase runs in rounds. In each, every player who has not kept
/// declares, in turn order from the active player, whether they will take a
/// mulligan; each sees the declarations before theirs and none after. Once
/// all have, those who decided to take one do so together: they shuffle,
/// draw seven, and put a card on the bottom for each mulligan they have
/// taken. "This process is then repeated until no player takes a
/// mulligan", so a player declares again looking at the hand they would
/// keep, not at seven cards some of which are still to go. (The bottoming
/// used to wait until every player had kept, as the rule once had it.)
///
/// "A player can take mulligans until their opening hand would be zero
/// cards, after which they may not take further mulligans": one who has
/// taken seven has nothing to declare, and keeps.
///
/// The caller has already advanced `state.mulligan_round_position` past the
/// player who declared, or cleared `state.awaiting_action` after a
/// bottoming.
pub(crate) fn advance_mulligan_phase(state: &mut GameState, registry: &CardRegistry) {
    let num_players = u8::try_from(state.players.len()).unwrap_or(u8::MAX);

    loop {
        // The mulligans being taken end with each player's cards going to
        // the bottom, in turn order.
        if !state.pending_mulligan_bottoms.is_empty() {
            let (player, count) = state.pending_mulligan_bottoms.remove(0);
            state.awaiting_action = Some(AwaitingAction::BottomAfterMulligan { player, count });
            return;
        }

        // The next player in this round who has not kept declares.
        while state.mulligan_round_position < num_players {
            let player = PlayerId((state.active_player.0 + state.mulligan_round_position) % num_players);
            let p = state.get_player(player);
            if !p.mulligan_kept {
                if (p.mulligan_count as usize) < crate::state::OPENING_HAND_SIZE {
                    state.awaiting_action = Some(AwaitingAction::MulliganDecision { player });
                    return;
                }
                actions::mulligan::keep_hand(state, player);
            }
            state.mulligan_round_position += 1;
        }

        // Everyone has declared. Those who decided to take a mulligan do so,
        // and another round follows; if none did, every hand is kept.
        if state.mulligans_declared.is_empty() {
            break;
        }
        for player in std::mem::take(&mut state.mulligans_declared) {
            actions::mulligan::take_mulligan(state, player, registry);
        }
        state.mulligan_round_position = 0;
    }

    // Mulligan phase fully complete.
    state.awaiting_action = None;
    // Built from the real active player, exactly like every later banner in
    // `advance_step`. As a literal it said p0 whoever was on the play, so a
    // game where p1 won the roll opened with turn 1 attributed to the player
    // who was not taking it — in the --log file and, through
    // `rewrite_turn_banner`, in the first prompt every LLM seat ever sees.
    // The turn-1 `TurnStarted` event has always carried the right player;
    // only the line humans and seats read was wrong.
    state.log(LogLevel::Milestone,
        format!("── Turn {} (p{}) ──", state.turn_number, state.active_player.0));
}

/// True if the state is in the opening-hand mulligan phase.
#[must_use]
pub fn in_mulligan_phase(state: &GameState) -> bool {
    matches!(state.awaiting_action,
        Some(AwaitingAction::MulliganDecision { .. } |
AwaitingAction::BottomAfterMulligan { .. }))
        || !state.pending_mulligan_bottoms.is_empty()
}





/// Empty every mana pool (CR 500.5), and say what went.
///
/// The last word the log had on a pool was "tapped Swamp for mana (pool:
/// Black:1)"; when the step ended the mana was gone and nothing said so,
/// so the log's own claim went false while the screen's `Mana:` row just
/// disappeared (#708). Cleanup emptied the pools with no event either.
pub(crate) fn empty_mana_pools(state: &mut GameState) {
    let mut emptied = Vec::new();
    for player in &mut state.players {
        if !player.mana_pool.is_empty() {
            let went: Vec<String> = player.mana_pool.mana.iter()
                .filter(|(_, &v)| v > 0)
                .map(|(t, v)| format!("{t:?}:{v}"))
                .collect();
            emptied.push((player.id, went.join(" ")));
            player.mana_pool.empty();
        }
    }
    for (player, went) in emptied {
        state.events.push(GameEvent::ManaPoolEmptied { player });
        state.log(crate::state::LogLevel::Info,
            format!("p{}'s mana pool empties ({went})", player.0));
    }
}

/// Advance the game by one step. Performs turn-based actions for the new step.
/// Returns the updated state.
pub fn advance_step(state: &mut GameState, registry: &CardRegistry) {
    // Empty mana pools between steps.
    empty_mana_pools(state);

    // CR 511.3: as the end of combat step ends, all creatures and
    // planeswalkers are removed from combat. This happened as the step
    // began, so through it an attacker was not attacking: an attacking
    // creature's bonus (Instigator Gang) ended a step early, and nothing
    // could target "attacking creature" in it.
    if state.step == Step::EndCombat {
        combat::end_combat(state, registry);
    }

    // CR 510.4: with first/double strikers in combat there are TWO combat
    // damage steps. The first instance set combat_damage_step_pending; repeat
    // Step::CombatDamage (regular damage) instead of moving to EndCombat.
    // The step that follows is proved in `mtg_kernel::turn::next_step`
    // against CR 500.1's order and the four facts that change it:
    //
    // - CR 510.4: with first/double strikers in combat there are TWO combat
    //   damage steps. The first set combat_damage_step_pending.
    // - CR 514.3a: the cleanup step that opened a priority window is
    //   followed by another cleanup step, not by the next turn. Without
    //   this, damage marked and until-end-of-turn effects created in that
    //   window rode into the next turn, and the hand-size discard was
    //   skipped altogether.
    // - CR 508.8: if no creatures were declared as attackers (or put onto
    //   the battlefield attacking), skip the declare blockers and combat
    //   damage steps. Observable in rules terms: a "beginning of the
    //   declare blockers step" trigger must not fire, and no priority
    //   windows open in steps that don't happen.
    // - CR 103.8a: in a two-player game the player on the play skips the
    //   draw STEP of their first turn — the whole step, so no
    //   beginning-of-draw-step triggers and no priority window in it.
    //   Suppressing only the card draw used to leave an extra priority
    //   round that should not exist (issue #113).
    let facts = mtg_kernel::turn::StepFacts {
        second_damage_step_due: state.combat_damage_step_pending,
        cleanup_repeats: state.step == Step::Cleanup && std::mem::take(&mut state.cleanup_repeat),
        attackers_declared: state.combat.as_ref().is_some_and(|c| c.any_attackers_declared),
        skips_first_draw: state.is_first_turn && state.players.len() == 2,
    };
    let next = mtg_kernel::turn::next_step(state.step.index(), facts).map(Step::from_index);
    if state.step == Step::Upkeep && next == Some(Step::PrecombatMain) {
        state.log(LogLevel::Debug, "Turn 1: draw step skipped (CR 103.8a)".into());
    }
    if let Some(next_step) = next {
        state.step = next_step;
    } else {
        // End of turn: advance to next player's turn.
        let next_player = state.next_player(state.active_player);
        state.active_player = next_player;
        state.turn_number += 1;
        state.step = Step::Untap;
        state.is_first_turn = false;
        state.creature_died_this_turn = false;
        // Copy this turn's spell counts to last_turn, then clear for next turn.
        state.num_spells_cast_last_turn = state.num_spells_cast_this_turn.clone();
        state.num_spells_cast_this_turn.clear();
        // Clear once-per-turn ability tracking for all permanents.
        for obj in state.objects.values_mut() {
            obj.abilities_activated_this_turn.clear();
        }

        state.events.push(GameEvent::TurnStarted {
            player: next_player,
            turn: state.turn_number,
        });
        state.log(LogLevel::Milestone, format!("── Turn {} (p{}) ──", state.turn_number, next_player.0));
    }

    state.events.push(GameEvent::StepStarted { step: state.step });
    state.log(LogLevel::Debug, format!("Step: {:?}", state.step));
    state.consecutive_passes = 0;

    // Perform turn-based actions for this step.
    perform_turn_based_actions(state, registry);
}

/// Perform automatic actions when entering a step.
pub(crate) fn perform_turn_based_actions(state: &mut GameState, registry: &CardRegistry) {
    let active = state.active_player;

    match state.step {
        Step::Untap => {
            // Check which creatures are prevented from untapping (e.g., by Claustrophobia).
            let locked_ids: Vec<ObjectId> = state.objects_in_zone(Zone::Battlefield, active)
                .iter()
                .filter(|o| !state.untaps_normally(o.id, registry))
                .map(|o| o.id)
                .collect();

            // Untap all permanents the active player controls, except locked ones.
            let to_untap: Vec<ObjectId> = state.objects_in_zone(Zone::Battlefield, active)
                .iter()
                .filter(|o| o.tapped && !locked_ids.contains(&o.id))
                .map(|o| o.id)
                .collect();

            for id in to_untap {
                state.untap(id);
            }

            // Clear summoning sickness for creatures the active player controls.
            let creatures: Vec<ObjectId> = state.objects_in_zone(Zone::Battlefield, active)
                .iter()
                .filter(|o| o.summoning_sick)
                .map(|o| o.id)
                .collect();

            for id in creatures {
                state.get_object_mut(id).expect("object must exist for summoning sickness clear").summoning_sick = false;
            }

            // Reset land plays.
            state.get_player_mut(active).land_plays_remaining = 1;

            // No priority during untap step.
            state.priority_player = None;
        }

        Step::Draw => {
            // CR 504.1: the active player draws. The first turn's skip is the
            // whole STEP (CR 103.8a, handled in advance_step), so a draw step
            // that is entered always draws. CR 103.8a is of a two-player
            // game. In a multiplayer game the first player draws (103.8c),
            // except in Two-Headed Giant, whose first team skips (103.8b).
            let _ = draw_cards(state, active, 1, registry);
            state.priority_player = Some(active);
        }

        Step::DeclareAttackers => {
            // Set up the awaiting action for attacker declaration.
            state.awaiting_action = Some(AwaitingAction::DeclareAttackers);
            state.priority_player = Some(active);
        }

        Step::DeclareBlockers => {
            // Check if there are any attackers.
            let has_attackers = state.combat.as_ref()
                .is_some_and(|c| !c.attackers.is_empty());

            if has_attackers {
                let defending = state.opponent(active);
                state.awaiting_action = Some(AwaitingAction::DeclareBlockers {
                    defending_player: defending,
                });
                state.priority_player = Some(defending);
            } else {
                // No attackers, skip.
                state.priority_player = Some(active);
            }
        }

        Step::CombatDamage => {
            // CR 510.4: this flag is what made `advance_step` come back here
            // for the second combat damage step, so entering the step consumes
            // it. It used to be cleared inside the `has_attackers` branch
            // below — and when combat emptied between the two steps (an
            // attacker regenerating, CR 701.19) the branch was skipped, the
            // flag survived, and `advance_step` chose Step::CombatDamage
            // again, forever. The game never reached end of combat: about one
            // random game in twenty-five ground to a halt cycling this step.
            let second_damage_step = std::mem::take(&mut state.combat_damage_step_pending);
            if second_damage_step {
                // Named even when combat emptied between the steps — the
                // step still happened (issue #140, CR 510.4).
                state.log(LogLevel::Debug,
                    "Regular combat damage step (second of two, CR 510.4)".into());
            }

            // Attacking or blocking creatures: a first-strike blocker whose
            // lone attacker was destroyed after blocks is still a blocking
            // creature (CR 510.1d), and the phase still gets its
            // first-strike step (CR 510.4) though no attacker is left
            // (#983).
            let has_combatants = state.combat.as_ref()
                .is_some_and(|c| !c.attackers.is_empty() || c.any_blocking(|_| true));

            if has_combatants {
                if second_damage_step {
                    // Second combat damage step (CR 510.4): regular damage
                    // from creatures that didn't deal first-strike damage,
                    // plus double strikers.
                    combat::combat_damage_step(state, registry, false);
                } else if combat::any_first_strike_in_combat(state, registry) {
                    // First of two combat damage steps (CR 510.4): only
                    // first/double strikers deal damage now. advance_step
                    // repeats Step::CombatDamage after this step's SBA /
                    // trigger / priority round. Say which step this is —
                    // the two logged identically (issue #140). Name the
                    // step, don't forecast the next one: when this step's
                    // damage ends the game no regular step happens, and the
                    // log promised one right above the result (issue #677).
                    state.log(LogLevel::Debug,
                        "First-strike combat damage step (first of two, CR 510.4)".into());
                    combat::combat_damage_step(state, registry, true);
                    state.combat_damage_step_pending = true;
                } else {
                    combat::combat_damage_step(state, registry, false);
                }
            }
            // Players get priority after combat damage is dealt (CR 510.3).
            state.priority_player = Some(active);
        }

        Step::EndCombat => {
            // The creatures stay in combat through this step, and leave it
            // as it ends (CR 511.3, `advance_step`).
            state.priority_player = Some(active);
        }

        Step::Cleanup => {
            // CR 514.1: first, the active player discards down to their
            // maximum hand size. The rest of the step waits on the answer
            // (`finish_cleanup`, which the discard calls). This came last,
            // after the turn's effects had ended, and left its player
            // holding priority in the cleanup step, where a spell cast left
            // its "until end of turn" effect standing into the next turn.
            let hand_size = state.cards_in_hand(active).len();
            if hand_size > 7 {
                state.awaiting_action = Some(AwaitingAction::DiscardToHandSize {
                    player: active,
                    discard_count: hand_size - 7,
                });
                state.priority_player = None;
            } else {
                finish_cleanup(state, registry);
            }
        }

        // All other steps: just give priority to active player.
        _ => {
            state.priority_player = Some(active);
        }
    }
}

/// The cleanup step after the hand-size discard (CR 514.2-514.3a): all
/// damage is removed from permanents and "until end of turn" effects end,
/// at once; then state-based actions are checked, and if any was
/// performed, or a triggered ability is waiting to be put on the stack,
/// the active player receives priority and another cleanup step follows
/// (`cleanup_repeat`); otherwise nobody receives priority (514.3).
pub(crate) fn finish_cleanup(state: &mut GameState, registry: &CardRegistry) {
    let active = state.active_player;
    // CR 514.2: remove all damage marked on permanents, and with it
    // the turn's record of who dealt it.
    //
    // Every permanent, not only those with damage still marked: a
    // creature that regenerated has no marked damage but was still
    // dealt some this turn, and a planeswalker's damage removes
    // loyalty rather than marking. Filtering on `damage_marked > 0`
    // left both carrying a `damaged_by` into the next turn, where
    // "dealt damage by this creature **this turn**" would read it.
    let on_battlefield: Vec<ObjectId> = state.all_objects_in_zone(Zone::Battlefield)
        .iter()
        .map(|o| o.id)
        .collect();

    for id in on_battlefield {
        let obj = state.get_object_mut(id).expect("object must exist for damage clear");
        obj.damage_marked = 0;
        obj.dealt_deathtouch_damage = false;
        obj.damaged_by.clear();
    }

    // Remove "until end of turn" effects.
    end_until_end_of_turn_effects(state);

    // Clear unused regeneration shields.
    for obj in state.objects.values_mut() {
        if obj.zone == Zone::Battlefield {
            obj.regeneration_shields = 0;
        }
    }

    // Empty mana pools.
    empty_mana_pools(state);

    // CR 514.3a: "the game checks to see if any state-based actions would
    // be performed and/or any triggered abilities are waiting to be put
    // onto the stack". Either gives the active player priority; the loop
    // puts the abilities on the stack before they have it. An ability that
    // waited alone was put on the stack and resolved with nobody having had
    // priority.
    let performed = crate::sba::check_state_based_actions(state, registry);
    if triggers::abilities_waiting(state, registry) || performed {
        // Once every player passes, `advance_step` runs this cleanup step
        // again (CR 514.3a) rather than starting the next turn.
        state.priority_player = Some(active);
        state.cleanup_repeat = true;
    } else {
        state.priority_player = None; // No priority in cleanup normally.
    }
}

/// The names of the spells no player may cast (Nevermore's "Spells with
/// the chosen name can't be cast"), from the effects in force, read where
/// they lie.
///
/// Nevermore stores its chosen name as an instance effect, but reading
/// only instance effects meant a card that declared the ban on its face
/// would have been ignored.
pub(crate) fn names_that_cant_be_cast<'a>(state: &'a GameState, registry: &'a CardRegistry) -> Vec<&'a str> {
    let mut names = Vec::new();
    state.visit_global_effects(registry, &mut |e| {
        if let ContinuousEffect::PreventCastingNamed { name } = e {
            names.push(name.as_str());
        }
    });
    names
}

/// CR 514.2: the cleanup step's end of the "until end of turn" effects.
/// Every one ends, and a permanent whose control one of them changed goes
/// to whoever the control effects still in force give it to.
pub(crate) fn end_until_end_of_turn_effects(state: &mut GameState) {
    // First, revert control changes before clearing. Who a permanent
    // goes to is derived from the control effects that are still in
    // force once this one is gone (CR 613.7): a durable "for as long
    // as you control this" effect that outlives the cleanup step
    // keeps it (issue #253), and with nothing left it goes to its
    // default controller (CR 110.2a) — not to whoever happened to
    // hold it when the temporary effect was created, which for a
    // creature stolen back from a thief was the thief (issue #285).
    let ending: Vec<ObjectId> = state.until_end_of_turn.iter()
        .filter_map(|effect| match effect {
            crate::state::TemporaryEffect::ChangeControl { target, .. } => Some(*target),
            _ => None,
        })
        .collect();
    // The effects are removed first so the derivation sees the board
    // as it will be, not as it is.
    state.until_end_of_turn.retain(|e|
        !matches!(e, crate::state::TemporaryEffect::ChangeControl { .. }));
    let reverts: Vec<(ObjectId, PlayerId)> = ending.into_iter()
        .filter_map(|target| state.derived_controller(target).map(|c| (target, c)))
        .collect();
    for (target, controller) in reverts {
        if state.get_object(target).is_none_or(|o| o.zone != Zone::Battlefield) {
            continue;
        }
        let changing = state.get_object(target)
            .is_some_and(|o| o.controller != controller);
        let name = state.obj_name(target);
        // `change_control`, not a direct assignment: it is the single
        // correct way to reassign an in-play permanent's controller,
        // and it carries the summoning-sickness reset (CR 302.6) and
        // the removal from combat (CR 506.4) with it (issue #256).
        state.change_control(target, controller);
        if changing {
            // The other duration (`expire_control_effects`) says so;
            // this one moved a permanent from one side of the board
            // to the other with no record at all, which in a hotseat
            // game is the only signal a player gets (issue #256).
            state.log(crate::state::LogLevel::Event, format!(
                "{name} returns to p{}: the control effect has ended (CR 514.2)",
                controller.0));
        }
    }
    state.until_end_of_turn.clear();
}

/// The main game loop. Takes a mutable game state and player callbacks.
/// `choose_action` receives the game state, acting player, legal actions,
/// and an optional combat prompt. It returns the chosen Action.
pub fn run_game_loop<F>(
    state: &mut GameState,
    registry: &CardRegistry,
    mut choose_action: F,
) where
    F: FnMut(&GameState, PlayerId, &LegalActions) -> Action,
{
    // If we're still in the opening-hand mulligan phase, run it first.
    // The phase clears itself when done and we fall through to turn 1.
    let over_on_entry = state.is_game_over();
    run_game_loop_inner(state, registry, &mut choose_action);
    // CR 104.1: whatever the loop did after the game ended — the rest of a
    // turn-based draw's step, a trigger collected on the way out — did not
    // happen.
    state.settle_game_end(over_on_entry);
}

/// Drive the opening-hand London mulligan phase to completion, asking each
/// player for keep/mull and bottom decisions via `choose_action`. Returns
/// when `in_mulligan_phase` becomes false. Useful for tests that want to
/// exercise the mulligan phase in isolation without driving into turn 1
/// (which would invoke turn-based actions, draws, and auto-pass logic that
/// can mask the post-mulligan state).
pub fn run_mulligan_phase<F>(
    state: &mut GameState,
    registry: &CardRegistry,
    mut choose_action: F,
) where
    F: FnMut(&GameState, PlayerId, &LegalActions) -> Action,
{
    let over_on_entry = state.is_game_over();
    let _stopped = run_mulligan_phase_inner(state, registry, &mut choose_action);
    state.settle_game_end(over_on_entry);
}

/// Returns `true` when the harness stopped the game (an `AbandonGame`),
/// so the caller does not fall through into turn 1.
fn run_mulligan_phase_inner<F>(
    state: &mut GameState,
    registry: &CardRegistry,
    choose_action: &mut F,
) -> bool
where
    F: FnMut(&GameState, PlayerId, &LegalActions) -> Action,
{
    loop {
        if !in_mulligan_phase(state) {
            break;
        }
        // A game can end here: CR 104.3a lets a player concede at any time,
        // and a harness forfeiting a seat that is spinning at its mulligan
        // does exactly that. `in_mulligan_phase` reads the outstanding
        // prompt, which a concede does not clear, so without this the
        // conceded game was asked for a mulligan decision forever — the
        // stopping move landing and the game still not stopping (#559).
        if state.is_game_over() {
            break;
        }
        // If awaiting_action is None but there are queued bottoms, advance.
        if state.awaiting_action.is_none() {
            advance_mulligan_phase(state, registry);
            continue;
        }

        let acting_player = state
            .player_to_act()
            .expect("in_mulligan_phase guaranteed a mulligan awaiting_action");

        let legal = legal_actions(state, registry);
        if legal.offers_nothing() {
            // Safety: if somehow no action is legal (e.g. zero cards to
            // bottom), just clear and continue. Said out loud, because
            // clearing `awaiting_action` papers over whatever state got
            // here and the next reader deserves to know it happened
            // (issue #498).
            state.log(LogLevel::Info, format!(
                "mulligan: p{} was offered no action and no prompt; clearing the \
                 pending decision and advancing the mulligan phase",
                acting_player.0));
            state.awaiting_action = None;
            advance_mulligan_phase(state, registry);
            continue;
        }

        let action = choose_action(state, acting_player, &legal);
        // The harness is stopping, not the game (issue #233) — the same
        // return the main loop makes. Without it an `AbandonGame` fell
        // through to `permits` (which admits it) and `submit_action`
        // (which is a no-op for it), and the same mulligan was asked
        // again: a runner's action ceiling could not end a game that
        // stalled before turn 1 (issue #559).
        if matches!(action, Action::AbandonGame) {
            return true;
        }
        // The same gate the main loop applies: a mulligan prompt takes a
        // keep, a mull or a bottoming, and executing anything else here
        // leaves the phase without advancing it (issue #514).
        if !legal.permits(&action) {
            state.log(LogLevel::Info, format!(
                "mulligan: p{}'s answer was not one this prompt offers, and was \
                 not played: {action:?}",
                acting_player.0));
            continue;
        }
        *state = submit_action(state, &action, registry);
        // CR 104.3a: a player who concedes leaves the game immediately, and
        // CR 104.2a hands the game to the player still in it. No player
        // receives priority during the mulligan phase, so the pass that
        // turns "everyone else has left" into a result (`sba.rs`) never ran
        // here: a conceded seat was marked lost and then asked for its
        // mulligan decision again, with the result still unset (#559).
        // Nothing else an SBA does is reachable before turn 1 — no
        // permanents, no damage, no empty library — so this is that clause
        // and nothing more.
        crate::sba::check_state_based_actions(state, registry);
    }
    false
}

/// Resume a game loop from a previously saved state. Unlike `run_game_loop`,
/// this skips the initial turn setup since the state already has it applied.
pub fn resume_game_loop<F>(
    state: &mut GameState,
    registry: &CardRegistry,
    mut choose_action: F,
) where
    F: FnMut(&GameState, PlayerId, &LegalActions) -> Action,
{
    let over_on_entry = state.is_game_over();
    // CR 104.1, 104.2a: a game with one player left in it is over. A check
    // ends it as it finds the loss, but one that a state trigger had stopped
    // short once asked which of two legends to keep in it, and a save made at
    // that question holds the loss and no result: its winner was asked, and
    // drew the game by conceding.
    state.end_game_if_decided();
    run_game_loop_inner(state, registry, &mut choose_action);
    // CR 104.1: whatever the loop did after the game ended — the rest of a
    // turn-based draw's step, a trigger collected on the way out — did not
    // happen.
    state.settle_game_end(over_on_entry);
}

fn run_game_loop_inner<F>(
    state: &mut GameState,
    registry: &CardRegistry,
    choose_action: &mut F,
) where
    F: FnMut(&GameState, PlayerId, &LegalActions) -> Action,
{
    /// How many auto-passes in a row the loop will take *while the game
    /// stands still* before breaking out of what must be a spin.
    ///
    /// Counted since the game last moved, not since a seat last had a
    /// meaningful action. Those are not the same number: a stack neither
    /// seat can respond to — a pile of activations by a player who has run
    /// out of creatures to sacrifice — drains at two auto-passes per
    /// resolution, so fifty perfectly ordinary resolutions used to trip a
    /// valve meant for a loop that was not moving at all (issue #571).
    const MAX_AUTO_PASSES: u32 = 100;

    /// How many rounds in a row the loop will take the "nothing is on
    /// offer" branch before calling the game stuck. That branch never
    /// reaches the callback, so it is the one the program's other bounds
    /// -- `max_actions` and the progress watchdog, both counted in
    /// DECISIONS -- cannot see (issue #498).
    const MAX_EMPTY_OFFERS: u32 = 100;

    let num_players = u32::try_from(state.players.len()).unwrap_or(u32::MAX);
    let mut auto_pass_count = 0u32;
    // What "the game moved" means for the counter above: a turn, a step, or
    // an object leaving the stack. Anything else an auto-pass can change is
    // bookkeeping the players did not do.
    let mut auto_pass_mark: Option<(u32, crate::types::Step, usize)> = None;
    let mut empty_offers = 0u32;
    // Where the game has been, for the loops the players' choices make.
    let mut loops = loops::Loops::default();

    // Opening-hand mulligan phase. When present, drive it first; it will
    // clear itself by setting awaiting_action = None and draining the
    // pending bottom queue.
    if in_mulligan_phase(state) {
        let abandoned = run_mulligan_phase_inner(state, registry, choose_action);
        if abandoned || state.is_game_over() {
            return;
        }
    }

    // Start of turn 1 (or continuation from a resumed game). If we're at
    // the very start of the game (no prior turn-based actions applied), do
    // them now. We detect "fresh first turn" by checking that step is Untap
    // and there are no priority/awaiting markers yet — a resumed game will
    // already have priority_player set from a saved state.
    if state.is_first_turn
        && state.turn_number == 1
        && state.step == Step::Untap
        && state.priority_player.is_none()
        && state.awaiting_action.is_none()
    {
        state.events.push(GameEvent::TurnStarted {
            player: state.active_player,
            turn: state.turn_number,
        });
        // Turn 1 has an untap step like any other (CR 502 runs normally,
        // there just happens to be nothing to untap) — announce it the way
        // advance_step announces every later step, so the first turn's log
        // doesn't read as if untap were skipped (issue #113).
        state.events.push(GameEvent::StepStarted { step: state.step });
        state.log(LogLevel::Debug, format!("Step: {:?}", state.step));
        perform_turn_based_actions(state, registry);
    }

    loop {
        if state.is_game_over() {
            break;
        }

        // CR 117.5: state-based actions and triggered abilities first.
        before_priority(state, registry);
        if state.is_game_over() {
            break;
        }

        // CR 500.2: a step ends only when the stack is empty. Every fallback
        // below that would advance the step must first resolve what is on the
        // stack — a trigger put on the stack during a combat declaration used
        // to ride through the rest of combat, cleanup, and into the NEXT
        // turn's combat before resolving (Geist of Saint Traft's attack
        // trigger created its Angel a turn late, attacking its own
        // controller's opponent-of-the-moment; found by seeded fuzzing,
        // br vs wu coverage decks, seed 290).
        let advance_or_resolve = |state: &mut GameState, registry: &CardRegistry| {
            if state.stack.is_empty() {
                advance_step(state, registry);
            } else {
                let mut new_state = state.clone();
                stack::resolve_top_of_stack(&mut new_state, registry);
                *state = new_state;
            }
        };

        // If no one has priority and there's no awaiting action, advance step.
        if state.priority_player.is_none() && state.awaiting_action.is_none() {
            advance_or_resolve(state, registry);
            continue;
        }

        // Determine who needs to act. `player_to_act` is the one reading of
        // that question (CR 508.1 for the declaration, the prompt's own
        // player otherwise), shared with the mulligan loop above and with
        // the concede that has to know whose it is (issue #559).
        let Some(acting_player) = state.player_to_act() else {
            advance_or_resolve(state, registry);
            continue;
        };

        let mut legal = legal_actions(state, registry);
        // CR 733.3: in a position the game comes back to, what led back to
        // it is not on offer again to the player who has to end the loop.
        if let Some(line) = loops.leave_out(state, acting_player, &mut legal) {
            state.log(LogLevel::Info, line);
        }
        // A structured prompt (X-funding, exile-from-graveyard costs)
        // enumerates no flat actions — the player builds the response from
        // `resolution_prompt` directly. Skipping the callback for "no legal
        // actions" walked away from every such prompt: the cast was left
        // stranded mid-payment, the unanswered choice stood for the rest of
        // the game, and every later spell's cleanup saw "a choice is
        // pending" and left the resolved card orphaned in the stack zone
        // (found by seeded fuzzing: Corpse Lunge's exile cost, ug vs wb
        // coverage decks, seed 550).
        if legal.offers_nothing() {
            // This branch does not call the callback, so nothing here
            // increments an action count, observes a decision for the
            // progress watchdog (#462, #488) or writes a log line: it is
            // the one place the loop could spin at 100% CPU with an empty
            // stderr and an unchanging log, with every bound added since
            // #462 bypassed. Counted and reported, the way the auto-pass
            // branch below is (issue #498).
            //
            // `legal_actions` returns a prompt for every `AwaitingAction`
            // variant, so this is believed unreachable today and the count
            // is defence, not a live bound.
            empty_offers += 1;
            if empty_offers > MAX_EMPTY_OFFERS {
                state.log(LogLevel::Milestone, format!(
                    "the game is stuck: {MAX_EMPTY_OFFERS} rounds in a row offered p{} no \
                     action and no prompt at turn {} {:?}, and advancing the game did not \
                     change that. The game is a draw (CR 104.4b).",
                    acting_player.0, state.turn_number, state.step));
                state.result = Some(crate::state::GameResult::Draw);
                break;
            }
            advance_or_resolve(state, registry);
            continue;
        }
        empty_offers = 0;

        // Auto-declare zero attackers when there are no eligible creatures.
        if let Some(crate::actions::CombatPrompt::ChooseAttackers {
            ref eligible, ref must_attack, ..
        }) = legal.combat_prompt {
            if eligible.is_empty() && must_attack.is_empty() && !state.observe_every_submit {
                *state = submit_action(state, &Action::DeclareAttackers { attackers: vec![], planeswalker_attacks: vec![] }, registry);
                state.priority_player = Some(state.active_player);
                continue;
            }
        }

        // Auto-pass: if the player has no meaningful actions, auto-pass.
        // Mana abilities alone aren't meaningful UNLESS the player could cast
        // something after tapping — compute potential mana to check.
        //
        // An ability that adds mana and does more than that is another
        // matter: Deranged Assistant's "{T}, Mill a card: Add {C}" grows
        // every graveyard-keyed creature in the deck, and a player with one
        // and nothing else to do was never offered it (issue #266). It is no
        // mana ability (CR 605.1a), and no mana ability of the pool does
        // anything but add mana. Making it can matter all the same, before
        // an attack or while something would take the source.
        let has_meaningful_action = legal.combat_prompt.is_some()
            || state.awaiting_action.is_some()
            || legal.actions.iter().any(|a|
                !matches!(a, Action::PassPriority | Action::Concede | Action::ActivateManaAbility { .. }))
            || has_castable_with_potential_mana(state, acting_player, registry)
            || a_mana_tap_would_matter(state, acting_player, &legal.actions, registry);

        let action = if has_meaningful_action {
            auto_pass_count = 0;
            choose_action(state, acting_player, &legal)
        } else if state.priority_player.is_some() {
            let mark = (state.turn_number, state.step, state.stack.len());
            if auto_pass_mark != Some(mark) {
                auto_pass_mark = Some(mark);
                auto_pass_count = 0;
            }
            auto_pass_count += 1;
            if auto_pass_count > MAX_AUTO_PASSES {
                // Safety: break an auto-pass loop that is not moving.
                //
                // This resolves or advances with nobody having passed
                // (CR 117.4) and without reaching the callback, so it is
                // invisible to every observer the program has — the
                // transition checker, the progress watchdog, the action
                // ceiling. It fired in an ordinary game until #571 and
                // said nothing; whatever it is escaping is now worth a
                // line in the log.
                state.log(LogLevel::Milestone, format!(
                    "the loop auto-passed {MAX_AUTO_PASSES} times at turn {} {:?}                      without the game moving; advancing it directly (CR 117.4                      is not satisfied by this pass round)",
                    state.turn_number, state.step));
                advance_or_resolve(state, registry);
                auto_pass_count = 0;
                auto_pass_mark = None;
                continue;
            }
            if state.observe_every_submit {
                // An observer wants to see this pass as a decision of its
                // own; the menu is the pass (and the ever-present concede).
                choose_action(state, acting_player, &LegalActions::observed_pass())
            } else {
                Action::PassPriority
            }
        } else {
            advance_step(state, registry);
            continue;
        };

        // The harness is stopping, not the game: leave the state exactly as
        // it stands, decide nothing, record nothing (issue #233).
        if matches!(action, Action::AbandonGame) {
            return;
        }

        // An answer the prompt never offered is not played. `legal` was
        // computed above to build the prompt and then never consulted again,
        // so a seat sending anything that deserialized had it executed: a
        // `PassPriority` at a declare-attackers prompt moved priority to the
        // non-active player while the declaration stood (CR 508.1), and the
        // same pass at a `ResolutionChoice` walked the step machinery past
        // an outstanding choice with its triggers still queued. Refuse it,
        // say so where the seat can read it, and ask again — the decision
        // is unchanged, so a seat that keeps answering this way is stopped
        // by the progress watchdog rather than spinning (issue #514).
        if !legal.permits(&action) || loops.refuses(&action) {
            state.log(LogLevel::Info, format!(
                "p{}'s answer was not one this prompt offers, and was not played: {action:?}",
                acting_player.0));
            continue;
        }

        let after = submit_action(state, &action, registry);
        let before = std::mem::replace(state, after);
        loops.chose(before, state, acting_player, &action, legal);

        // After submitting, handle priority flow.
        hand_on_priority(state, &action, num_players, registry);
    }
}

/// What happens each time a player would receive priority, before they do
/// (CR 117.5, 704.3, 603.3): a permanent waiting on what it enters as is
/// asked first (614.12a); then state-based actions are checked until none
/// is performed, and the abilities that have triggered are put on the
/// stack, and both again until neither does anything. If a check ends the
/// game, that is the end of it (104.1). While a choice of
/// what to enter as is open, the effect that asked has not finished
/// resolving, and the state-based check does nothing (704.3,
/// `sba::mid_resolution`; #1064).
pub(crate) fn before_priority(state: &mut GameState, registry: &CardRegistry) {
    // CR 117.5: Before a player gets priority, check SBAs and collect
    // triggered abilities onto the stack. Repeat until neither produces
    // new work. Triggers resolve through the normal priority cycle,
    // giving players a chance to respond between each resolution.
    // CR 614.12a: a permanent whose controller must choose what it
    // enters as is not on the battlefield until they have. Ask before
    // anything else looks at the board — the entry itself is waiting on
    // the answer, so SBAs and triggers have nothing to say about it yet.
    crate::replacement::process_pending_entry_choices(state, registry);
    loop {
        let mut any_work = false;
        loop {
            let sba = check_state_based_actions(state, registry);
            // CR 104.1: nobody receives priority in a game that has ended,
            // nothing more is checked, and no ability is put on the stack.
            if state.is_game_over() { return; }
            if !sba { break; }
            any_work = true;
        }
        if triggers::collect_triggers(state, registry) {
            any_work = true;
        }
        if !any_work { break; }
    }
    // No ability is left that could ask what a token that is gone was
    // (CR 113.7a).
    if state.stack.is_empty() && state.awaiting_action.is_none() {
        state.ceased_tokens.clear();
        state.departed.clear();
    }
}

/// Who has priority once `action` has been played (CR 117.3-117.4): a
/// pass hands it on, or, every player having passed in succession,
/// resolves the top of the stack and gives it to the active player
/// (117.3b) or ends the step with nobody holding it
/// (`mtg_kernel::turn::after_pass`); a declaration of attackers or
/// blockers gives it to the active player; and anything else leaves it
/// where it is, an answer to a question among it, which is asked with
/// priority already where it is to be, or gives it to the active player
/// if nobody held it.
pub(crate) fn hand_on_priority(
    state: &mut GameState,
    action: &Action,
    num_players: u32,
    registry: &CardRegistry,
) {
    match action {
        Action::PassPriority => {
            // What all players passing in succession does is proved in
            // `mtg_kernel::turn::after_pass` (CR 117.4).
            let current = state.priority_player.unwrap_or(state.active_player);
            match mtg_kernel::turn::after_pass(
                state.consecutive_passes, num_players, state.stack.len(), u32::from(current.0),
            ) {
                mtg_kernel::turn::AfterPass::EndStep => {
                    state.priority_player = None;
                    advance_step(state, registry);
                }
                mtg_kernel::turn::AfterPass::ResolveTop => {
                    stack::resolve_top_of_stack(state, registry);
                    state.consecutive_passes = 0;
                    state.priority_player = Some(state.active_player);
                }
                mtg_kernel::turn::AfterPass::NextPlayer(next) => {
                    if state.priority_player.is_some() {
                        state.priority_player = Some(PlayerId(u8::try_from(next).expect("a player index")));
                    }
                }
            }
        }

        Action::DeclareAttackers { .. } => {
            // After declaring attackers (even zero), give priority to active player.
            // When zero were declared, advance_step skips straight to
            // EndCombat (CR 508.8) once this priority round ends.
            state.priority_player = Some(state.active_player);
        }

        Action::DeclareBlockers { .. } => {
            // After declaring blockers, give priority to active player.
            state.priority_player = Some(state.active_player);
        }

        Action::DiscardCards { .. } => {
            // The rest of the cleanup step ran on the discard
            // (`finish_cleanup`), which gave the active player priority
            // if a state-based action was performed or a triggered ability
            // waits (CR 514.3a) and nobody otherwise. Taking it away here
            // skipped that window.
        }

        Action::MulliganKeep
        | Action::MulliganMull
        | Action::BottomCards { .. }
        | Action::ActivateManaAbility { .. }
        | Action::ActivateAbility { .. }
        | Action::ActivateLoyaltyAbility { .. }
        | Action::Concede
        | Action::PlayerConcedes { .. }
        | Action::Forfeit
        | Action::PlayLand { .. }
        | Action::CastSpell { .. } => {
            // Mulligan-phase actions don't touch priority (mulligan advances via
            // awaiting_action), ability activations and spell casts leave priority
            // with the current player, and a Concede has ended the game itself (#764).
        }

        Action::ResolveChoice { .. } => {
            // Whoever is to have priority has it as the question is asked.
            // One raised while a spell or ability resolved finds it with
            // the active player, whom the last pass gave it to (CR 117.3b).
            // One that is part of a cast or an activation, X's funding, a
            // cost to choose, an "up to N" target slot, finds it with the
            // player who is casting or activating, who keeps it (117.3c).
            // And one asked as triggered abilities are put on the stack,
            // their order or a target, finds it with "the player who would
            // have received priority", who then does (117.5): a spell the
            // non-active player had cast lost them priority to the active
            // player when it triggered an ability with a target of theirs
            // (Burning Vengeance).
            if state.priority_player.is_none() {
                state.priority_player = Some(state.active_player);
            }
        }

        // Handled before the submit.
        Action::AbandonGame => unreachable!("AbandonGame returns from the loop"),
    }
}
