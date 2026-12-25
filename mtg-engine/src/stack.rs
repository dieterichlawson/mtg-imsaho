use crate::actions::Target;
use crate::cards::CardRegistry;
use crate::events::GameEvent;
use crate::state::{GameState, LogLevel, StackEntry};
use crate::types::Zone;

/// The targets that stopped being legal as a spell or ability resolved
/// (CR 608.2b): each one `chosen` held as an object that `now` holds as
/// illegal. Named, joined with commas, only when a log line writes them.
///
/// They were a list of names built as the targets were checked, for the
/// log alone. In a proof `format!` stands in as nothing, so the list was
/// built for no reader, and pushed to along paths symbolic execution could
/// not tell apart it was a buffer it could not tell either: each name
/// written into it rewrote every byte of each buffer it might be, which is
/// what every proof of resolving ran out of memory on.
struct NewlyIllegal<'a> {
    state: &'a GameState,
    chosen: &'a [Target],
    now: &'a [Target],
}

impl NewlyIllegal<'_> {
    fn targets(&self) -> impl Iterator<Item = &Target> + '_ {
        self.chosen.iter().zip(self.now)
            .filter(|(chosen, now)| !matches!(chosen, Target::Illegal) && matches!(now, Target::Illegal))
            .map(|(chosen, _)| chosen)
    }
}

impl std::fmt::Display for NewlyIllegal<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (i, target) in self.targets().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            match target {
                Target::Object(id) => f.write_str(&self.state.obj_name(*id))?,
                Target::Player(p) => write!(f, "p{}", p.0)?,
                Target::Illegal => {}
            }
        }
        Ok(())
    }
}

/// Check if a target is still legal at resolution time.
pub(crate) fn is_target_legal(state: &GameState, target: &Target, target_req: &crate::cards::TargetRequirement, caster: crate::ids::PlayerId, source_id: Option<crate::ids::ObjectId>, registry: &crate::cards::CardRegistry) -> bool {
    use crate::cards::TargetRequirement;

    // ModalChoice: legal if legal under any mode.
    if let TargetRequirement::ModalChoice(ref modes) = target_req {
        return modes.iter().any(|mode_req| is_target_legal(state, target, mode_req, caster, source_id, registry));
    }

    // TwoTargets: the same shape. This is asked one target at a time, with no
    // way to know which slot the target came from, so it used to unwrap to the
    // FIRST slot and judge everything against that. For Into the Maw of Hell —
    // "Destroy target land. ... deals 13 damage to target creature" — that
    // meant the creature was tested against `PermanentWithFilter(Land)` and
    // could never count as legal. Whenever the land target became illegal,
    // `any_legal` was false and the whole spell was countered, against its own
    // ruling: "If one of Into the Maw of Hell's targets is illegal by the time
    // it resolves, Into the Maw of Hell will still affect the remaining legal
    // target."
    //
    // So: legal under either slot, which is all that can be said of a target
    // whose slot is not known. The re-check at resolution knows it
    // ([`requirement_of_slot`]) and asks of that slot alone.
    if let TargetRequirement::TwoTargets(ref first, ref second) = target_req {
        return is_target_legal(state, target, first, caster, source_id, registry)
            || is_target_legal(state, target, second, caster, source_id, registry);
    }

    // Unwrap nested requirements (UpToTargets — every target shares the inner
    // requirement, so unwrapping is exact there).
    let inner_req = match target_req {
        TargetRequirement::UpToTargets(_, inner) => inner.as_ref(),
        other => other,
    };
    match target {
        Target::Object(id) => {
            match state.get_object(*id) {
                Some(obj) => {
                    // Check zone legality, each requirement named one by one,
                    // as for a player below, so that a new one has to say
                    // where what it names is. "Any target", "target creature"
                    // and "target Forest" say nothing of a zone and so mean a
                    // permanent (CR 109.2, 115.2); they took what is on the
                    // stack too, so a submitted cast could aim Giant Growth
                    // at a creature spell.
                    //
                    // CR 108.2b: every one of the graveyard's says "card", and
                    // a token sits in a graveyard until the next state-based
                    // action pass, so it can be there when the target is
                    // chosen and still be there when the spell resolves.
                    let itself = source_id == Some(*id);
                    let zone_ok = match inner_req {
                        TargetRequirement::GraveyardCard
                        | TargetRequirement::GraveyardCreature
                        | TargetRequirement::GraveyardCreatureOfSubtype(_)
                        | TargetRequirement::GraveyardCardOwnedByCaster
                        | TargetRequirement::GraveyardCardOwnedByOpponent
                        | TargetRequirement::GraveyardCardOwnedByTargetPlayer =>
                            // Not the spell itself, cast from there: it is on
                            // the stack by the time it has targets (CR 601.2a,
                            // 601.2c), as `valid_targets_for_req` says.
                            obj.zone == Zone::Graveyard && state.is_card(*id) && !itself,
                        TargetRequirement::ExileCard =>
                            obj.zone == Zone::Exile && state.is_card(*id) && obj.owner == caster && !itself,
                        // CR 115.5: a spell is no target of its own.
                        TargetRequirement::Spell =>
                            !itself && state.stack.iter().any(|e| e.as_spell() == Some(*id)),
                        TargetRequirement::Creature
                        | TargetRequirement::CreatureWithFilter(_)
                        | TargetRequirement::PermanentWithFilter(_)
                        | TargetRequirement::AnyTarget
                        | TargetRequirement::PlayerOrPlaneswalker => obj.zone == Zone::Battlefield,
                        // These name a player, or nothing.
                        TargetRequirement::None
                        | TargetRequirement::PlayerOnly
                        | TargetRequirement::OpponentOnly
                        // Unwrapped above, before `inner_req` was taken.
                        | TargetRequirement::TwoTargets(..)
                        | TargetRequirement::UpToTargets(..)
                        | TargetRequirement::ModalChoice(_) => false,
                    };
                    if !zone_ok { return false; }

                    // Check hexproof: opponent's creature with hexproof can't be targeted.
                    if obj.zone == Zone::Battlefield && obj.controller != caster
                        && state.has_keyword(*id, crate::types::Keyword::Hexproof, registry) {
                        return false;
                    }

                    // "Target **creature**" has to still be one (CR 608.2b).
                    // The filter below carries the rest of the restriction —
                    // "you control", "power 4 or greater" — but never
                    // creature-ness, so this was the one part of
                    // `CreatureWithFilter` that the re-check did not re-check.
                    // Seven cards each put it back in their own
                    // `is_valid_target`; four of them are there for a further
                    // restriction anyway, but the preamble was doing this job.
                    //
                    // Bare `Creature` asks exactly the same question and was
                    // left out of it, so "target creature" with no further
                    // restriction was the one wording the re-check took on
                    // trust. "Any target" and "target player or planeswalker"
                    // were left out after that: "These targets may be
                    // creatures, players, planeswalkers, or battles. Other
                    // game objects, such as noncreature artifacts or spells,
                    // can't be chosen" (CR 115.4), and Geistflame could be
                    // submitted at a Forest.
                    let planeswalker = || state.has_card_type(*id, crate::types::CardType::Planeswalker, registry);
                    let type_ok = match inner_req {
                        TargetRequirement::Creature | TargetRequirement::CreatureWithFilter(_) => state.is_creature(*id, registry),
                        TargetRequirement::AnyTarget => state.is_creature(*id, registry) || planeswalker(),
                        TargetRequirement::PlayerOrPlaneswalker => planeswalker(),
                        _ => true,
                    };
                    if !type_ok { return false; }

                    // The graveyard requirements say more than a zone, and the
                    // table above says only the zone. "Return target creature
                    // card from **your** graveyard" (Unburial Rites) and
                    // "return target **Zombie** creature card from your
                    // graveyard" (Ghoulcaller's Chant) were re-checked as
                    // "some card in some graveyard" — so a target the engine
                    // would never have offered, an opponent's creature card,
                    // survived the re-check and was reanimated. Each clause is
                    // the one `targeting.rs` generates against.
                    let graveyard_ok = match inner_req {
                        TargetRequirement::GraveyardCard => true,
                        TargetRequirement::GraveyardCreature =>
                            obj.owner == caster && state.is_creature(*id, registry),
                        TargetRequirement::GraveyardCreatureOfSubtype(subtype) =>
                            obj.owner == caster
                                && state.is_creature(*id, registry)
                                && state.has_subtype(*id, subtype, registry),
                        TargetRequirement::GraveyardCardOwnedByCaster => obj.owner == caster,
                        TargetRequirement::GraveyardCardOwnedByOpponent => obj.owner != caster,
                        // Whose graveyard is named by this spell's *other*
                        // target (Memory's Journey), which this function is
                        // asked one target at a time and cannot see. The card
                        // checks it on resolution.
                        TargetRequirement::GraveyardCardOwnedByTargetPlayer => true,
                        _ => true,
                    };
                    if !graveyard_ok { return false; }

                    // Check TargetFilter for requirements that carry one.
                    let filter = match inner_req {
                        TargetRequirement::CreatureWithFilter(f) | TargetRequirement::PermanentWithFilter(f) => Some(f),
                        _ => None,
                    };
                    if let Some(filter) = filter {
                        // Re-run the full canonical filter check: a target
                        // whose characteristics changed in response (e.g. a
                        // creature that became black vs a Nonblack filter)
                        // is no longer legal (CR 608.2b).
                        if !crate::engine::matches_target_filter(state, obj, filter, caster, source_id, registry) {
                            return false;
                        }
                    }

                    true
                }
                None => false,
            }
        }
        // CR 608.2b: a target that stopped being legal is skipped.
        Target::Illegal => false,
        // CR 608.2b re-checks legality with the same rule that offered the
        // target in the first place, so this calls the one function rather
        // than restating it — plus the requirement's own restriction, which
        // `can_target_player` does not know about.
        Target::Player(pid) => {
            // Which requirements take a player at all, named one by one so a
            // new one has to answer the question rather than inherit an
            // answer. This used to reject only `OpponentOnly` targeting its
            // own caster and accept a player for everything else, so "target
            // creature" accepted a player — at the cast check and again at the
            // CR 608.2b re-check on resolution. The offer lists never produce
            // such a target, but neither client picks a whole offered action:
            // both assemble one from per-slot choices, so this is the check
            // that has to hold.
            let takes_a_player = match inner_req {
                TargetRequirement::PlayerOnly
                | TargetRequirement::AnyTarget
                | TargetRequirement::PlayerOrPlaneswalker => true,
                TargetRequirement::OpponentOnly => *pid != caster,
                // Everything else names a card, a permanent, or a spell.
                TargetRequirement::None
                | TargetRequirement::Creature
                | TargetRequirement::CreatureWithFilter(_)
                | TargetRequirement::Spell
                | TargetRequirement::PermanentWithFilter(_)
                | TargetRequirement::GraveyardCard
                | TargetRequirement::GraveyardCreature
                | TargetRequirement::GraveyardCreatureOfSubtype(_)
                | TargetRequirement::GraveyardCardOwnedByCaster
                | TargetRequirement::GraveyardCardOwnedByOpponent
                | TargetRequirement::GraveyardCardOwnedByTargetPlayer
                | TargetRequirement::ExileCard => false,
                // Unwrapped above, before `inner_req` was taken.
                TargetRequirement::TwoTargets(..)
                | TargetRequirement::UpToTargets(..)
                | TargetRequirement::ModalChoice(_) => false,
            };
            takes_a_player && crate::engine::can_target_player(state, *pid, caster, source_id, registry)
        }
    }
}

/// What the target named at `slot` was chosen for (CR 601.2c): of a spell
/// with two slots the first target named fills the first, and whatever is
/// named after it the second ("up to three target cards" among them).
///
/// CR 608.2b asks whether a target is still legal for what it was chosen
/// for. Prey Upon's "target creature you control", taken by its opponent in
/// response, is a "target creature you don't control" by then, which is no
/// part of the spell it was the target of: asked of either slot, it was
/// legal, and it fought.
fn requirement_of_slot(req: &crate::cards::TargetRequirement, slot: usize) -> &crate::cards::TargetRequirement {
    match req {
        crate::cards::TargetRequirement::TwoTargets(first, second) => if slot == 0 { first } else { second },
        _ => req,
    }
}

/// Resolve the top item on the stack (spell or trigger).
///
/// For spells: checks target legality (CR 608.2b fizzle), calls `on_resolve`.
/// For triggers: delegates to `triggers::resolve_next_trigger`.
pub fn resolve_top_of_stack(state: &mut GameState, registry: &CardRegistry) {
    let over_on_entry = state.is_game_over();
    resolve_top_of_stack_inner(state, registry);
    state.prune_effects_on_departed_objects();
    // CR 104.1: a resolution that ends the game (a draw replaced by
    // Laboratory Maniac's win) stops there — the rest of the card's
    // `on_resolve` did not happen (issue #622).
    state.settle_game_end(over_on_entry);
}

fn resolve_top_of_stack_inner(state: &mut GameState, registry: &CardRegistry) {
    // The entry is read where it lies, not cloned: in a proof a clone of an
    // entry read off the heap clones the ability's target requirement as
    // every shape one may have.
    match state.stack.last() {
        None => {}
        Some(StackEntry::Trigger(_)) => {
            // Trigger resolution is handled by the triggers module.
            crate::triggers::resolve_next_trigger(state, registry);
        }
        Some(&StackEntry::Spell(object_id)) => {
            state.stack.pop(); // Remove the spell from the stack.
            resolve_spell(state, registry, object_id);
        }
        Some(StackEntry::Ability { .. }) => {
            // Still on the stack while it resolves (CR 608.2n), so a question
            // it asks is asked under it (#833).
            // It is the ability resolving from here on, its targets' legality
            // included: its source may have left, or come back as another
            // object (CR 113.7a, 400.7), and which one it was is read here.
            let on_stack = state.stack.pop();
            crate::cards::discard(std::mem::replace(&mut state.resolving_ability, on_stack));
            let Some(&StackEntry::Ability { source_id, ability_index, behavior_card_id, x_value, activator,
                sacrificed, sacrificed_toughness, loyalty, .. }) = state.resolving_ability.as_ref()
            else {
                unreachable!("the top of the stack is an ability")
            };
            state.last_activated_x_value = x_value;
            state.last_activated_sacrifice = sacrificed;
            state.last_activated_sacrifice_toughness = sacrificed_toughness;
            let Some(StackEntry::Ability { targets, target_requirement, target_zone_changes, .. }) = &state.resolving_ability
            else {
                unreachable!("set above")
            };
            // Named as it went on the stack (CR 113.7a, #980).
            let name = state.resolving_ability.as_ref()
                .and_then(|e| state.ability_source_name(e, registry))
                .unwrap_or_else(|| state.name_of(source_id, registry));

            // CR 608.2b applies to abilities as well as spells, and this path
            // used to skip the check entirely — an activated ability resolved
            // against whatever it had targeted however the board had changed.
            // Ghost Quarter's ruling is the plain statement of it: "If the
            // targeted land is an illegal target by the time Ghost Quarter's
            // ability resolves, it won't resolve and none of its effects will
            // happen. The land's controller won't get to search for a basic
            // land card."
            //
            // Two ways a target stops being legal: it can stop being targetable
            // at all (hexproof, protection), and it can stop satisfying what the
            // ability asks of it — Avacynian Priest's "target non-Human
            // creature" is not a legal target once it has become a Human. The
            // second is the card's own `is_valid_target`, and the behavior to
            // ask is the one that *granted* the ability, which is why
            // `behavior_card_id` rides on the stack entry.
            // CR 602.2a: the ability's controller is the player who activated
            // it, recorded on the stack entry. Re-reading the source's
            // `controller` here handed the ability to whoever had taken the
            // source in response.
            let controller = activator;
            let behavior = registry.get(behavior_card_id);
            // Three ways a target stops being legal, and the entry now
            // carries what it needs for all three: it can stop being
            // targetable at all (hexproof, protection); it can stop
            // satisfying the requirement the ability declared, which rides on
            // the stack entry because the source may be gone by now; and it
            // can stop satisfying whatever the card additionally restated in
            // `is_valid_target`. Only the first and third were checked, so an
            // ability whose card restated nothing resolved against a target
            // that no longer matched its own wording.
            let chosen = targets;
            let mut any_newly_illegal = false;
            let targets: Vec<Target> = chosen.iter().enumerate()
                .map(|(i, t)| {
                    // A player is asked of as an object is: one who has gained
                    // hexproof since is no legal target (CR 702.11c), and an
                    // ability with no other does not resolve. Only objects
                    // were, and Heretic's Punishment milled and dealt its
                    // damage to a player with a Witchbane Orb.
                    let legal = !matches!(t, Target::Illegal)
                        // A new object since, as for a spell (CR 400.7).
                        && still_the_object(state, t, target_zone_changes, i)
                        && match *t {
                            Target::Object(id) => crate::engine::can_be_targeted_by(state, id, controller, Some(source_id), registry),
                            _ => true,
                        }
                        && target_requirement.as_ref().is_none_or(|req|
                            is_target_legal(state, t, requirement_of_slot(req, i), controller, Some(source_id), registry))
                        && behavior.is_none_or(|b| b.is_valid_target(state, controller, t, registry));
                    if legal {
                        t.clone()
                    } else {
                        any_newly_illegal = true;
                        Target::Illegal
                    }
                })
                .collect();
            if !targets.is_empty() && targets.iter().all(|t| matches!(t, Target::Illegal)) {
                state.log(LogLevel::Event,
                    format!("{name} ability fizzled (all targets illegal)"));
                crate::cards::discard(state.resolving_ability.take());
                return;
            }
            // Partial fizzle is said out loud, as for spells (CR 608.2b,
            // issue #135).
            if any_newly_illegal {
                let illegal = NewlyIllegal { state, chosen, now: &targets };
                let line = format!(
                    "{name} ability: target {illegal} is illegal, resolving with the rest (CR 608.2b)");
                state.log(LogLevel::Event, line);
            }

            state.log(LogLevel::Event, format!("{name} ability resolved"));
            if let Some(behavior) = registry.get(behavior_card_id) {
                state.resolving_ability_activator = Some(activator);
                if loyalty {
                    // CR 606.2: loyalty abilities resolve like any other
                    // activated ability; their effects live in the loyalty
                    // hook. The source may be gone — a planeswalker that paid
                    // itself to 0 died to CR 704.5i in the meantime — and the
                    // ability resolves anyway (CR 113.7a), reading the
                    // battlefield as it is now.
                    behavior.on_loyalty_ability(state, source_id, ability_index, &targets, registry);
                } else {
                    behavior.resolve_activated_ability(state, source_id, ability_index, &targets, registry);
                }
                // Held across a choice the ability raised: the rest of the
                // effect happens when that choice is answered, and it is still
                // this ability's effect, so its "you" is still the activator.
                // `choices.rs` clears it when the chain runs out.
                if state.awaiting_action.is_none() {
                    state.resolving_ability_activator = None;
                    crate::cards::discard(state.resolving_ability.take());
                }
            } else {
                crate::cards::discard(state.resolving_ability.take());
            }
        }
    }
}

/// The `zone_change_count` of each of `targets`' objects as they are now,
/// a player's place held by 0: what each target is as it is locked in. An
/// object id outlives the object's zone changes, and the object does not
/// (CR 400.7): one that leaves and comes back is a new object, which what
/// targeted the old one does not target.
#[must_use]
pub(crate) fn zone_changes_of(state: &GameState, targets: &[Target]) -> Vec<u32> {
    targets.iter()
        .map(|t| match t {
            Target::Object(id) => state.get_object(*id).map_or(0, |o| o.zone_change_count),
            _ => 0,
        })
        .collect()
}

/// Whether the `i`th of a list of targets is still the object it was as
/// it was locked in, by the counts `zone_changes_of` recorded: a player is,
/// and so is a target with no count recorded (an entry made before counts
/// were, as a saved game's may be).
#[must_use]
pub(crate) fn still_the_object(state: &GameState, target: &Target, recorded: &[u32], i: usize) -> bool {
    match (target, recorded.get(i)) {
        (Target::Object(id), Some(&then)) => state.get_object(*id).is_some_and(|o| o.zone_change_count == then),
        _ => true,
    }
}

/// Resolve a spell from the stack.
fn resolve_spell(state: &mut GameState, registry: &CardRegistry, object_id: crate::ids::ObjectId) {
    let (card_id, targets, recorded, caster) = match state.get_object(object_id) {
        Some(obj) => (obj.card_id, obj.targets.clone(), obj.target_zone_changes.clone(), obj.controller),
        None => return,
    };
    resolve_spell_as(state, registry, object_id, card_id, targets, &recorded, caster);
}

/// [`resolve_spell`] once its card, its targets, the zone changes they had
/// had as it was cast and its controller are read off the spell.
///
/// Its own function so that each half is proved apart
/// (`proofs::actions::resolving`): read back off the spell's object, the
/// targets are a list whose length symbolic execution does not see, and
/// with the re-check walking that list the solver ran out of memory, at
/// 12 GB as at 7. The read alone, or the re-check of a list it is handed,
/// proves in about a minute.
pub(crate) fn resolve_spell_as(
    state: &mut GameState,
    registry: &CardRegistry,
    object_id: crate::ids::ObjectId,
    card_id: crate::ids::CardId,
    mut targets: Vec<Target>,
    recorded: &[u32],
    caster: crate::ids::PlayerId,
) {
    // A target that has changed zones since the spell was cast is a new
    // object and no longer its target (CR 400.7, 608.2b): illegal, as the
    // re-check below takes an `Illegal` to be. A creature that died and was
    // returned in response (Altar's Reap, then Grimoire of the Dead) was
    // pumped by the Giant Growth cast on the creature it had been. Here and
    // not as the list is read off the spell, whose length a proof does not
    // see: walked there, it ran the read's proof out of memory.
    for (i, t) in targets.iter_mut().enumerate() {
        if !still_the_object(state, t, recorded, i) {
            *t = Target::Illegal;
        }
    }
    // CR 608.2b: Check target legality. If the spell has targets and ALL
    // are illegal, it doesn't resolve (it fizzles).
    // This now checks hexproof at resolution time (not just at cast time).
    // Read and not dropped in a proof (`cards::transient`).
    let target_req: &crate::cards::TargetRequirement = &crate::cards::transient(registry.get(card_id)
        .map_or(crate::cards::TargetRequirement::None, super::cards::CardBehavior::target_requirement));
    if !targets.is_empty() {
        let behavior = registry.get(card_id);
        let legal = |slot: usize, t: &Target| {
            if !is_target_legal(state, t, requirement_of_slot(target_req, slot), caster, Some(object_id), registry) {
                return false;
            }
            // And whether it may still be targeted by this spell at all
            // (CR 702.16b), as the re-checks of activated and triggered
            // abilities ask: `is_target_legal` asks hexproof and not
            // protection, so a spell whose only target gained protection
            // from it resolved with that target marked illegal below, where
            // the rules counter it.
            if let Target::Object(id) = *t {
                if !crate::engine::can_be_targeted_by(state, id, caster, Some(object_id), registry) {
                    return false;
                }
            }
            // Also re-check card-specific validity (e.g., "power 4 or greater").
            if let Some(b) = behavior {
                b.is_valid_target(state, caster, t, registry)
            } else {
                true
            }
        };
        // CR 608.2b: "Illegal targets, if any, won't be affected by parts of a
        // resolving spell's effect for which they're illegal", and the spell
        // still resolves and still affects its other targets. Substitute
        // rather than remove, so a multi-target card's positions hold ("the
        // land is targets[0]" stays true) and the illegal one simply fails to
        // match `Target::Object(..)`.
        //
        // Every way of being illegal counts, for a player as for an object.
        // Only hexproof and protection of an object used to be asked here,
        // the rest being judged for the spell as a whole and left to each
        // card's own guard, so Memory's Journey had a player with a
        // Witchbane Orb shuffle their library, and Prey Upon's creature
        // fought for the player who had taken it.
        let chosen = std::mem::take(&mut targets);
        let mut any_newly_illegal = false;
        targets = chosen.iter().enumerate()
            .map(|(slot, t)| {
                if legal(slot, t) {
                    return t.clone();
                }
                any_newly_illegal |= !matches!(t, Target::Illegal);
                Target::Illegal
            })
            .collect();
        let any_legal = targets.iter().any(|t| !matches!(t, Target::Illegal));
        if !any_legal {
            state.log(LogLevel::Event, format!("{} fizzled (all targets illegal)", state.obj_name(object_id)));
            // Move to graveyard (or exile for flashback) without resolving.
            state.move_spell_after_resolve(object_id, registry);
            return;
        }
        // CR 608.2b's second sentence: the spell resolves but does as much
        // as it can. A partial fizzle used to log byte-identically to a full
        // resolution (issue #135) — say which target dropped out.
        if any_newly_illegal {
            let illegal = NewlyIllegal { state, chosen: &chosen, now: &targets };
            let line = format!(
                "{}: target {illegal} is illegal, resolving with the rest (CR 608.2b)",
                state.obj_name(object_id));
            state.log(LogLevel::Event, line);
        }
    }

    // Spell resolves normally.
    state.log(LogLevel::Event, format!("{} resolved", state.obj_name(object_id)));
    state.events.push(GameEvent::SpellResolved { object: object_id });

    // Track the spell so the ENGINE owns its post-resolution cleanup, even
    // when resolution is suspended on a player choice.
    state.resolving_spell = Some(object_id);

    // Call the card's on_resolve behavior with targets.
    if let Some(behavior) = registry.get(card_id) {
        behavior.on_resolve(state, object_id, &targets, registry);
    }

    // If the card set an awaiting_action, it's mid-resolution (e.g., Unburial
    // Rites waiting for player to choose a creature). Don't clean up yet —
    // `engine::finish_spell_resolution_if_idle` moves the spell once the
    // choice chain completes (CR 608.2n: graveyard as the final step). Nor
    // while something it puts onto the battlefield, itself or another,
    // waits on what it enters as (614.12a): a cast Evil Twin was put into
    // the graveyard here, and what it entered as asked with it there.
    if state.awaiting_action.is_some() || !state.pending_entry_choices.is_empty() {
        return;
    }

    // If the card is still on the stack after resolution, move it to the
    // appropriate zone. Flashback spells go to exile; others to graveyard.
    state.resolving_spell = None;
    if let Some(obj) = state.get_object(object_id) {
        if obj.zone == Zone::Stack {
            state.move_spell_after_resolve(object_id, registry);
        }
    }
}
