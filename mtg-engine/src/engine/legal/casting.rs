//! Spells the player could cast now, from hand or by flashback.

use super::Ctx;
use super::super::*;
use crate::actions::Action;
use crate::ids::CardId;
use crate::types::{Zone, CardType, ManaCost};

/// Whether a card may be cast now, as far as its timing goes (CR 117.1a,
/// 307.1, 301.1, 302.1, 303.1, 306.1, 702.8a): an instant, or a card with
/// flash, whenever its caster has priority; a sorcery, creature,
/// enchantment, artifact or planeswalker only when they could cast a
/// sorcery (`is_sorcery_speed`: their main phase, the stack empty); and a
/// land never (305.9). The same from a hand and from a graveyard: the
/// graveyard's copy of this left out artifacts and planeswalkers.
pub(crate) fn timing_allows(data: &crate::cards::CardData, is_sorcery_speed: bool) -> bool {
    if data.card_types.contains(&CardType::Instant) || data.keywords.contains(&Keyword::Flash) {
        return true;
    }
    let sorcery_speed_type = [CardType::Sorcery, CardType::Creature, CardType::Enchantment, CardType::Artifact, CardType::Planeswalker]
        .iter()
        .any(|t| data.card_types.contains(t));
    sorcery_speed_type && is_sorcery_speed
}

/// Each of `casts` once for each of `creatures`, the ones that may be
/// sacrificed for its additional cost, naming it: which one is its caster's
/// to choose as they pay for the spell (CR 601.2h), from whichever zone and
/// for whichever cost it is cast. The casts as they are when there is none
/// to sacrifice.
fn one_for_each_sacrifice(casts: Vec<Action>, creatures: &[crate::ids::ObjectId]) -> Vec<Action> {
    if creatures.is_empty() {
        return casts;
    }
    let mut each = Vec::with_capacity(casts.len() * creatures.len());
    for cast in casts {
        for &creature in creatures {
            let mut cast = cast.clone();
            if let Action::CastSpell { sacrifice, .. } = &mut cast {
                *sacrifice = Some(creature);
            }
            each.push(cast);
        }
    }
    each
}

/// Spells the player can cast from hand.
pub(crate) fn from_hand(
    ctx: &Ctx,
    actions: &mut Vec<Action>,
    castable_spells: &mut Vec<crate::actions::CastableSpell>,
) {
    let Ctx { state, registry, player, is_sorcery_speed, .. } = *ctx;
    let mana_sources = &ctx.mana_sources;
    let demands = &ctx.demands;
    let casting_banned = &ctx.casting_banned;
    let player_state = state.get_player(player);
    // Cast spells from hand.
    // Deduplicate untargeted spells — only show one "Cast Kalonian Tusker" even if you have 3.
    // Targeted spells still get one entry per valid target.
    let mut seen_untargeted_casts: Vec<CardId> = Vec::new();
    for obj in state.objects_in_zone(Zone::Hand, player) {
        if let Some(behavior) = registry.get(obj.card_id) {
            let data = behavior.card_data();

            // Check PreventCastingNamed: spells with the banned name can't be cast.
            if casting_banned.contains(&data.name.as_str()) {
                continue;
            }

            // Determine if this spell can be cast right now.
            if !timing_allows(&data, is_sorcery_speed) {
                continue;
            }

            // Check mana via autotap (applying cost reduction effects).
            // Also check if any continuous effects provide an alternative cost.
            let alt_costs = alternative_costs(state, registry, obj.card_id, player);
            let has_alt_cost = !alt_costs.is_empty();

            // What else could be paid for, excluding the spell being cast
            // BY ID. The old index-based exclusion compared positions in a
            // cost-filtered list against the unfiltered hand, so with a land
            // in hand it excluded the wrong spell and left this spell's own
            // colors inflating the demand map (issue #114).
            let others: Vec<mana::Demand> = demands.iter()
                .filter(|(id, _)| *id != obj.id)
                .map(|(_, d)| d.clone())
                .collect();

            // Compute autotap plan for the normal cost (if not X-cost).
            let has_x = data.cost.as_ref()
                .is_some_and(|c| c.has_x());
            let (can_pay_normal, normal_tap_plan) = if has_x {
                // X-cost spells: only autotap for the non-X portion. After the
                // agent chooses X, a second autotap pass covers the X generic.
                if let Some(cost) = &data.cost {
                    let effective_cost = effective_spell_cost(state, registry, obj.card_id, cost, player);
                    let non_x_cost = effective_cost.without_x();
                    if non_x_cost.symbols.is_empty() {
                        // No non-X cost (e.g., Mikaeus {X}{W} with W already floating).
                        if mana::can_pay(&player_state.mana_pool, &non_x_cost) {
                            (true, vec![])
                        } else {
                            // Need to tap for the colored portion.
                            match mana::compute_autotap_around(&non_x_cost, &player_state.mana_pool, &mana_sources, &others) {
                                Some(plan) => (true, plan),
                                None => (false, vec![]),
                            }
                        }
                    } else {
                        match mana::compute_autotap_around(&non_x_cost, &player_state.mana_pool, &mana_sources, &others) {
                            Some(plan) => (true, plan),
                            None => (false, vec![]),
                        }
                    }
                } else {
                    (true, vec![])
                }
            } else if let Some(cost) = &data.cost {
                let effective_cost = effective_spell_cost(state, registry, obj.card_id, cost, player);
                match mana::compute_autotap_around(&effective_cost, &player_state.mana_pool, &mana_sources, &others) {
                    Some(plan) => (true, plan),
                    None => (false, vec![]),
                }
            } else {
                // No mana cost is an unpayable cost, not a cost of nothing
                // (CR 118.6, 202.1b): only an alternative cost, if there is
                // one, may be paid for it (118.6a).
                (false, vec![])
            };
            if !can_pay_normal && !has_alt_cost {
                continue;
            }

            // Additional costs (CR 601.2b): can it be paid, and what are the
            // choices? One determination, shared with the flashback path and
            // with the cast handler.
            let additional = additional_cost_plan(state, registry, obj.card_id, obj.id, player);
            if !additional.payable { continue; }
            let eligible_sacrifices = additional.sacrifice_options.clone();

            // Generate cast actions with valid targets.
            let target_req = behavior.target_requirement();

            // For untargeted spells, deduplicate by card_id.
            if matches!(target_req, crate::cards::TargetRequirement::None) {
                if seen_untargeted_casts.contains(&obj.card_id) {
                    continue;
                }
                seen_untargeted_casts.push(obj.card_id);
            }

            // Chosen with the spell on the stack (CR 601.2a, 601.2c).
            let chosen_in = crate::engine::targeting::as_targets_are_chosen(state, obj.id, &target_req);
            let mut cast_actions = generate_cast_actions_with_targets(
                &chosen_in, player, obj.id, &target_req, behavior, registry,
            );

            // Set the autotap plan on all generated cast actions.
            if !normal_tap_plan.is_empty() {
                for action in &mut cast_actions {
                    if let Action::CastSpell { tap_plan, .. } = action {
                        tap_plan.clone_from(&normal_tap_plan);
                    }
                }
            }

            cast_actions = one_for_each_sacrifice(cast_actions, &eligible_sacrifices);

            // Exile-from-graveyard additional costs: emit exactly ONE
            // CastSpell per (target, sacrifice) with exile_ids=[] and
            // exile_count=None. The engine sets up a
            // `ChooseExileFromGraveyard` prompt when the action is
            // submitted, and the player picks which cards to exile
            // via `ResolvedChoice::ChosenExileSet`. Subset enumeration
            // here would flood the action list with C(gy,k) entries per
            // target — 2^N for Harvest Pyre with an N-card graveyard.
            // See `ResolutionChoiceKind::ChooseExileFromGraveyard`.

            // Generate alternative cost actions from continuous effects (e.g. Rooftop Storm).
            // The player chooses between the normal cost and the alternative cost.
            if has_alt_cost {
                // Use the first (cheapest) alternative cost. Multiple alternative costs
                // would need a chooser, but for now there's only one source at a time.
                // An alternative cost is a base cost, not a total: CR 601.2f
                // reductions still come off it.
                let alt_mana = cost_to_cast(
                    state, registry, obj.card_id, player,
                    &CastMethod::Alternative(alt_costs[0].clone()),
                ).mana;
                // Compute autotap for the alternative cost.
                let alt_tap_plan = mana::compute_autotap_around(&alt_mana, &player_state.mana_pool, &mana_sources, &others)
                    .unwrap_or_default();
                if can_pay_normal {
                    // Player can pay normally — add alternative cost copies
                    // alongside normal ones, and a second CastableSpell so
                    // collapsed UIs offer the CR 601.2b choice too (#128).
                    let alt_actions: Vec<Action> = cast_actions.iter().filter_map(|a| {
                        if let Action::CastSpell { object_id, targets, sacrifice, exile_count, exile_ids, .. } = a {
                            Some(Action::CastSpell {
                                object_id: *object_id,
                                targets: targets.clone(),
                                sacrifice: *sacrifice,
                                exile_count: *exile_count,
                                exile_ids: exile_ids.clone(),
                                alternative_cost: Some(alt_mana.clone()), tap_plan: alt_tap_plan.clone(),
                            })
                        } else {
                            None
                        }
                    }).collect();
                    cast_actions.extend(alt_actions);
                } else {
                    // Player can't pay normally — replace all actions with alternative cost versions.
                    for action in &mut cast_actions {
                        if let Action::CastSpell { alternative_cost, tap_plan, .. } = action {
                            *alternative_cost = Some(alt_mana.clone());
                            tap_plan.clone_from(&alt_tap_plan);
                        }
                    }
                }
            }

            if !cast_actions.is_empty() {
                // Use the tap_plan and cost of the first cast action for the
                // CastableSpell (when the normal cost was unpayable, the
                // actions were all replaced with alternative-cost ones, and
                // the entry must carry that cost for the player to cast it).
                let (spell_tap_plan, first_alt) = cast_actions.iter().find_map(|a| {
                    if let Action::CastSpell { tap_plan, alternative_cost, .. } = a {
                        Some((tap_plan.clone(), alternative_cost.clone()))
                    } else {
                        None
                    }
                }).unwrap_or_default();
                // One CastableSpell per distinct way to cast: if the actions
                // hold both a normal-cost and an alternative-cost variant,
                // emit an entry for each (issue #128).
                let alt_variant = if first_alt.is_none() {
                    cast_actions.iter().find_map(|a| {
                        if let Action::CastSpell { tap_plan, alternative_cost: Some(alt), .. } = a {
                            Some((tap_plan.clone(), alt.clone()))
                        } else {
                            None
                        }
                    })
                } else {
                    None
                };
                // Expose max X for ExileXFromGraveyard spells so the player
                // UI can show the effective damage in the label.
                let exile_x_from_gy_max = additional.exile_x_max;
                actions.extend(cast_actions);
                let spec = build_cast_target_spec(&chosen_in, player, obj.id, &target_req, behavior, registry);
                let additional_cost_label = additional.label.clone();
                castable_spells.push(crate::actions::CastableSpell {
                    object_id: obj.id,
                    name: data.name.clone(),
                    is_flashback: false,
                    target_spec: spec.clone(),
                    tap_plan: spell_tap_plan,
                    exile_x_from_gy_max,
                    sacrifice_options: eligible_sacrifices.clone(),
                    additional_cost_label: additional_cost_label.clone(),
                    alternative_cost: first_alt,
                    from_graveyard: false,
                });
                if let Some((alt_tap, alt_cost)) = alt_variant {
                    castable_spells.push(crate::actions::CastableSpell {
                        object_id: obj.id,
                        name: data.name.clone(),
                        is_flashback: false,
                        target_spec: spec,
                        tap_plan: alt_tap,
                        exile_x_from_gy_max,
                        sacrifice_options: eligible_sacrifices.clone(),
                        additional_cost_label,
                        alternative_cost: Some(alt_cost),
                        from_graveyard: false,
                    });
                }
            }
        }
    }
}

/// Each way `object_id`, a card in `player`'s graveyard, may be cast from
/// there, and at what base mana cost: what the menu offers, and what the
/// auto-tapper keeps payable while it plans another cost (issue #838).
fn graveyard_casts(
    state: &GameState,
    registry: &CardRegistry,
    object_id: crate::ids::ObjectId,
    player: crate::ids::PlayerId,
) -> Vec<(ManaCost, GyCast)> {
    let Some(obj) = state.get_object(object_id) else { return Vec::new() };
    let Some(behavior) = registry.get(obj.card_id) else { return Vec::new() };
    // The printed costs, read from the registry rather than built with the
    // rest of the card's data: a card in a graveyard shows its front face.
    let (printed_cost, printed_flashback) =
        (registry.printed_cost(obj.card_id, false), registry.printed_flashback_cost(obj.card_id, false));
    // CR 702.33: a card can have several instances of flashback at
    // once — a granted one (Snapcaster Mage, Past in Flames) alongside
    // its printed one — and the player may pay ANY of them. This used
    // to pick a single winner, granted-before-printed, and silently
    // discard the rest. That is not merely a missing choice: with
    // Bump in the Night ({B} printed cost, {5}{R} printed flashback)
    // in the graveyard and only red mana available, the granted {B}
    // cost was found unaffordable and the payable {5}{R} was never
    // offered at all.
    let cast_from_gy = behavior.can_cast_from_graveyard();
    // Each way to cast from the graveyard, and WHICH way it is. A
    // graveyard cast under the card's own permission (Skaab Ruinator)
    // is not an alternative cost — it is permission to cast from
    // another zone at the printed cost (CR 601.3a). Routing it
    // through the flashback plumbing labelled it "(alternative cost
    // {1}{U}{U})" for a {1}{U}{U} card, which reads as a discount
    // that is not there, and left the hand copy and the graveyard
    // copy with indistinguishable menu rows (issue #300).
    let mut fb_costs: Vec<(ManaCost, GyCast)> = granted_flashback_costs(state, obj.id).into_iter()
        .map(|cost| (cost.clone(), GyCast::Flashback))
        .collect();
    if let Some(c) = printed_flashback {
        fb_costs.push((c.clone(), GyCast::Flashback));
    }
    if cast_from_gy {
        // Cast from graveyard uses the normal mana cost.
        if let Some(c) = printed_cost {
            fb_costs.push((c.clone(), GyCast::Permitted));
        }
        // CR 601.2b: an alternative cost replaces the mana cost of
        // casting the spell, whichever zone it is being cast from.
        // Rooftop Storm's "{0} for Zombie creature spells you cast"
        // applies to Skaab Ruinator's graveyard cast as much as to a
        // cast from hand; this path used to ask only about flashback
        // and the printed cost, so the discount stopped at the hand.
        //
        // It replaces the mana cost of a cast that is otherwise
        // permitted, though: an alternative cost is not permission to
        // cast from the graveyard (CR 601.3a), and a flashback cast
        // already IS an alternative cost, so only one applies
        // (CR 601.2b). Extending unconditionally here offered a
        // "flashback" of every Zombie card in the graveyard while
        // Rooftop Storm was out, and choosing one panicked in
        // cast_spell.
        fb_costs.extend(alternative_costs(state, registry, obj.card_id, player)
            .into_iter().map(|c| (c, GyCast::Alternative)));
    }
    // Two identical costs are one option, not two — unless they are
    // two different ways to cast (a printed cost that a Rooftop Storm
    // happens to match is still a distinct offer).
    let mut unique: Vec<(ManaCost, GyCast)> = Vec::new();
    for c in fb_costs {
        if !unique.contains(&c) {
            unique.push(c);
        }
    }
    unique
}

/// The costs flashback granted until end of turn gives object `id` (CR
/// 702.34a: Snapcaster Mage's, Past in Flames'), in the order granted.
///
/// Its own function so that it is proved apart from what
/// [`graveyard_casts`] makes of the costs (`proofs::actions::until_end_of_turn`):
/// an effect read back off the turn's list is a union to symbolic
/// execution, which leaves open which card a grant is on, and walked every
/// way after, the costs offered ran the solver out of memory.
pub(crate) fn granted_flashback_costs(state: &GameState, id: crate::ids::ObjectId) -> Vec<&ManaCost> {
    state.until_end_of_turn.iter()
        .filter_map(|e| match e {
            crate::state::TemporaryEffect::GrantFlashback { target, cost } if *target == id => Some(cost),
            _ => None,
        })
        .collect()
}

/// What casting a graveyard card one of [`graveyard_casts`]' ways costs
/// now, cost changes applied.
fn graveyard_cast_cost(
    state: &GameState,
    registry: &CardRegistry,
    card_id: CardId,
    player: crate::ids::PlayerId,
    cost: &ManaCost,
    kind: GyCast,
) -> ManaCost {
    // A permitted graveyard cast is a NORMAL cast that happens to
    // start in the graveyard, so its cost is determined the normal
    // way — the card's own cost-modifying behaviour included.
    let method = match kind {
        GyCast::Permitted => CastMethod::Normal,
        GyCast::Flashback | GyCast::Alternative =>
            CastMethod::Alternative(cost.clone()),
    };
    cost_to_cast(state, registry, card_id, player, &method).mana
}

/// What each way of casting `object_id` from `player`'s graveyard costs now.
pub(crate) fn graveyard_cast_costs(
    state: &GameState,
    registry: &CardRegistry,
    object_id: crate::ids::ObjectId,
    player: crate::ids::PlayerId,
) -> Vec<ManaCost> {
    let Some(card_id) = state.get_object(object_id).map(|o| o.card_id) else { return Vec::new() };
    graveyard_casts(state, registry, object_id, player).into_iter()
        .map(|(cost, kind)| graveyard_cast_cost(state, registry, card_id, player, &cost, kind))
        .collect()
}

/// Which of the three ways a card in a graveyard can be cast this is.
///
/// They are not interchangeable, and only one of them keeps the printed mana
/// cost. Collapsing them was what made a Skaab Ruinator graveyard cast read
/// as "(alternative cost {1}{U}{U})" — its own printed cost, announced as a
/// replacement for itself (issue #300).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GyCast {
    /// Flashback, printed or granted (CR 702.34a) — an alternative cost with
    /// a name of its own.
    Flashback,
    /// "You may cast this card from your graveyard": permission to cast from
    /// another zone (CR 601.3a), at the printed mana cost.
    Permitted,
    /// A genuine alternative cost that applies to that permitted cast
    /// (Rooftop Storm's {0} for a Zombie Skaab Ruinator, CR 601.2b).
    Alternative,
}

/// Spells the player can cast from the graveyard via flashback.
pub(crate) fn flashback(
    ctx: &Ctx,
    actions: &mut Vec<Action>,
    castable_spells: &mut Vec<crate::actions::CastableSpell>,
) {
    let Ctx { state, registry, player, is_sorcery_speed, .. } = *ctx;
    let mana_sources = &ctx.mana_sources;
    let demands = &ctx.demands;
    let casting_banned = &ctx.casting_banned;
    let player_state = state.get_player(player);
    // Cast spells via flashback from graveyard.
    let mut seen_untargeted_flashbacks: Vec<(CardId, ManaCost, GyCast)> = Vec::new();
    for obj in state.objects_in_zone(Zone::Graveyard, player) {
        if let Some(behavior) = registry.get(obj.card_id) {
            let data = behavior.card_data();

            // Check PreventCastingNamed: banned spells can't be cast, even via flashback.
            if casting_banned.contains(&data.name.as_str()) {
                continue;
            }

            let unique = graveyard_casts(state, registry, obj.id, player);
            if unique.is_empty() { continue; }

            // CR 702.34a, 601.2: a card cast from a graveyard follows the
            // timing its type allows, as from a hand.
            if !timing_allows(&data, is_sorcery_speed) { continue; }

            // One castable option per distinct way to cast.
            for (fb_cost, kind) in &unique {
            // Compute autotap for the non-X portion of the flashback cost.
            // X-cost flashback spells (Devil's Play's {X}{R}{R}{R} flashback)
            // are funded via a ChooseXFunding prompt after the spell is
            // cast, exactly like non-flashback X casts — so here we only
            // need to verify the non-X portion is payable.
            // CR 601.2f: a cost reduction applies to whatever the base cost
            // is, including one paid via flashback. This path used to autotap
            // for the printed flashback cost directly, so a Zombie-spell
            // discount reached spells cast from hand and nothing else.
            let fb_total = graveyard_cast_cost(state, registry, obj.card_id, player, fb_cost, *kind);
            let fb_has_x = fb_total.has_x();
            let fb_non_x_cost;
            let fb_cost_for_autotap: &ManaCost = if fb_has_x {
                fb_non_x_cost = fb_total.without_x();
                &fb_non_x_cost
            } else {
                &fb_total
            };
            // The card's own ways of being cast are not "something else".
            let others: Vec<mana::Demand> = demands.iter()
                .filter(|(id, _)| *id != obj.id)
                .map(|(_, d)| d.clone())
                .collect();
            let Some(fb_tap_plan) = mana::compute_autotap_around(fb_cost_for_autotap, &player_state.mana_pool, &mana_sources, &others) else {
                // This particular cost is unaffordable; another may not be.
                continue;
            };

            // CR 601.2b: additional costs apply however the spell is cast.
            // This used to check only `ExileCreaturesFromGraveyard`, the one
            // kind Skaab Ruinator happens to have.
            let additional = additional_cost_plan(state, registry, obj.card_id, obj.id, player);
            if !additional.payable { continue; }

            let target_req = behavior.target_requirement();

            // Collapse identical untargeted flashbacks across duplicate copies
            // of the same card — but keyed on the COST as well, or a card's
            // second flashback option would be swallowed as a duplicate of its
            // first.
            if matches!(target_req, crate::cards::TargetRequirement::None) {
                let key = (obj.card_id, fb_cost.clone(), *kind);
                if seen_untargeted_flashbacks.contains(&key) { continue; }
                seen_untargeted_flashbacks.push(key);
            }

            // Chosen with the spell on the stack (CR 601.2a, 601.2c).
            let chosen_in = crate::engine::targeting::as_targets_are_chosen(state, obj.id, &target_req);
            let mut cast_actions = generate_cast_actions_with_targets(
                &chosen_in, player, obj.id, &target_req, behavior, registry,
            );
            // Each action carries the cost it was offered for, so the cast
            // handler charges the one the player picked rather than
            // re-deriving a winner.
            // `None` for the permitted graveyard cast: `cast_spell` reads
            // this to decide the cast method, and the method is the normal
            // one. Anything else names the cost that replaces the mana cost.
            let carried_cost = match kind {
                GyCast::Permitted => None,
                GyCast::Flashback | GyCast::Alternative => Some(fb_total.clone()),
            };
            for action in &mut cast_actions {
                if let Action::CastSpell { tap_plan, alternative_cost, .. } = action {
                    tap_plan.clone_from(&fb_tap_plan);
                    alternative_cost.clone_from(&carried_cost);
                }
            }
            cast_actions = one_for_each_sacrifice(cast_actions, &additional.sacrifice_options);
            if !cast_actions.is_empty() {
                actions.extend(cast_actions);
                let spec = build_cast_target_spec(&chosen_in, player, obj.id, &target_req, behavior, registry);
                castable_spells.push(crate::actions::CastableSpell {
                    object_id: obj.id,
                    name: data.name.clone(),
                    is_flashback: *kind == GyCast::Flashback,
                    target_spec: spec,
                    tap_plan: fb_tap_plan,
                    exile_x_from_gy_max: additional.exile_x_max,
                    sacrifice_options: additional.sacrifice_options.clone(),
                    additional_cost_label: additional.label.clone(),
                    // The cost this entry casts with — the actions above all
                    // carry it, and the player's CastSpell must too (#128).
                    alternative_cost: carried_cost,
                    from_graveyard: *kind != GyCast::Flashback,
                });
            }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::timing_allows;
    use crate::cards::CardData;
    use crate::types::{CardType, Keyword};

    /// CR 307.1, 117.1a, 702.8a, 305.9: each type's timing, from a hand or
    /// a graveyard alike. The graveyard's own copy of this check left out
    /// artifacts and planeswalkers, and never offered either at any speed.
    #[test]
    fn each_card_type_is_cast_at_the_speed_its_type_allows() {
        let card = |types: &[CardType], flash: bool| CardData {
            card_types: types.to_vec(),
            keywords: if flash { vec![Keyword::Flash] } else { vec![] },
            ..CardData::default()
        };
        for t in [CardType::Sorcery, CardType::Creature, CardType::Enchantment, CardType::Artifact, CardType::Planeswalker] {
            assert!(timing_allows(&card(&[t], false), true), "{t:?} at sorcery speed");
            assert!(!timing_allows(&card(&[t], false), false), "{t:?} not otherwise");
            assert!(timing_allows(&card(&[t], true), false), "{t:?} with flash at any time");
        }
        assert!(timing_allows(&card(&[CardType::Instant], false), false));
        assert!(!timing_allows(&card(&[CardType::Land], false), true), "a land is played, never cast");
    }

    /// An artifact its card lets be cast from a graveyard, costing nothing.
    struct GraveyardArtifact;

    impl crate::cards::CardBehavior for GraveyardArtifact {
        fn card_data(&self) -> CardData {
            CardData {
                name: "Graveyard Artifact".into(),
                card_types: vec![CardType::Artifact],
                cost: Some(crate::types::ManaCost::free()),
                ..CardData::default()
            }
        }
        fn can_cast_from_graveyard(&self) -> bool {
            true
        }
    }

    /// CR 601.3a, 307.1: a card its own text lets be cast from a graveyard
    /// is offered there at the timing its type allows. The graveyard's
    /// timing check left artifacts and planeswalkers out, so one was never
    /// offered; no card in the pool is either, so no game reached it.
    #[test]
    fn an_artifact_castable_from_a_graveyard_is_offered_at_sorcery_speed() {
        let mut registry = crate::cards::CardRegistry::new();
        let card = registry.register(Box::new(GraveyardArtifact));
        let mut state = crate::state::GameState::new(2);
        state.step = crate::types::Step::PrecombatMain;
        state.active_player = crate::ids::PlayerId(0);
        state.priority_player = Some(crate::ids::PlayerId(0));
        let id = state.create_object(card, crate::ids::PlayerId(0), crate::types::Zone::Graveyard, None, None);

        let offered = crate::engine::legal_actions(&state, &registry).actions.iter()
            .any(|a| matches!(a, crate::actions::Action::CastSpell { object_id, .. } if *object_id == id));
        assert!(offered, "cast from the graveyard in its controller's main phase");
    }
}
