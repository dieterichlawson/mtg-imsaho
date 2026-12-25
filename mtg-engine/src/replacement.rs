//! Replacement effects (CR 614): watching for an event and changing what
//! happens instead.
//!
//! One mechanism, one place it is applied. Before this there were seven —
//! `replacement_effects` (a closed engine enum), `enters_tapped`,
//! `entering_with_counters`, `modify_creature_entering_counters`,
//! `entering_modifier_zones`, `enters_as_copy` and
//! `replace_combat_damage_to_player` — each consulted from exactly one site,
//! so a new call site had to remember all seven and none of them could express
//! CR 614.5 (an effect applies at most once per event) or CR 616.1 (the
//! affected player orders several applicable ones).
//!
//! The shape follows XMage's `replaceEvent`: the engine builds the event it is
//! about to perform, offers it to everything that might replace it, and
//! performs whatever comes back.

use crate::cards::CardRegistry;
use crate::events::DamageTarget;
use crate::ids::{CardId, ObjectId, PlayerId};
use crate::state::GameState;
use crate::types::{CounterType, Zone};

/// A permanent on its way onto the battlefield.
///
/// Replacement effects here change *how* it arrives, not whether — CR 614.1c
/// ("enters with counters", "enters as a copy") and 614.1d ("enters tapped",
/// "creatures you control enter as ...") are all modifications of this one
/// event.
#[derive(Debug, Clone, PartialEq)]
pub struct EnteringPermanent {
    pub object: ObjectId,
    /// Where it is coming from. `None` for a token, which comes from nowhere.
    pub from: Option<Zone>,
    pub controller: PlayerId,
    pub tapped: bool,
    pub counters: Vec<(CounterType, u32)>,
    pub copy_of: Option<EntersAsCopy>,
}

/// What a permanent enters as a copy of (CR 707.5), and with what besides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntersAsCopy {
    /// The permanent copied. A permanent rather than a card: CR 707.2 copies
    /// the *copiable values* of the chosen object, which for an object that
    /// is itself a copy are the copied ones, and for a token are the
    /// token's own. Naming the card lost both.
    pub of: ObjectId,
    /// The card whose effect has it "enter as a copy ..., except it has"
    /// an ability of that card's saying (CR 707.9a), if this one does.
    pub except: Option<CardId>,
}

impl EntersAsCopy {
    /// "Enter as a copy of" that permanent, and no more.
    #[must_use]
    pub fn of(of: ObjectId) -> Self {
        Self { of, except: None }
    }
}

/// An event a replacement effect may act on before it happens.
#[derive(Debug, Clone, PartialEq)]
#[repr(u8)] // a tag of its own, for the proofs: scripts/precise-enums.py says why
pub enum ReplaceableEvent {
    EntersBattlefield(EnteringPermanent),
    /// One or more tokens are about to be created under `controller`.
    CreatesTokens { controller: PlayerId, count: u32 },
    /// `player` would draw a card with an empty library.
    DrawsFromEmptyLibrary { player: PlayerId },
    /// Damage is about to be dealt.
    DealsDamage {
        source: ObjectId,
        target: DamageTarget,
        amount: u32,
        combat: bool,
    },
    /// `player` mills `amount` cards: what Undead Alchemist has happen in
    /// the place of damage.
    Mills { player: PlayerId, amount: u32 },
}

/// What a replacement effect did to an event.
#[derive(Debug, Clone, PartialEq)]
pub enum Replacement {
    /// The event happens, but like this instead (CR 614.6), when it would
    /// have. An effect that puts another event in its place says which and
    /// does nothing itself: Undead Alchemist's mill waits with the rest of
    /// the damage until every choice about it is made.
    Modified(ReplaceableEvent),
    /// The event does not happen at all. The effect has already done whatever
    /// it does instead: Laboratory Maniac has won the game.
    Replaced,
}

/// Offer `event` to everything that might replace it and return the event as
/// it should actually happen, or `None` if it was replaced entirely.
///
/// CR 614.5: a given replacement effect applies at most once to a given
/// event, which is why each candidate is asked once and dropped afterwards.
///
/// CR 616.1 says the affected player chooses the order when several apply.
/// Damage, where different effects do meet — Inquisitor's Flail and Undead
/// Alchemist on one Zombie's combat damage, Ghostly Possession and the
/// Alchemist — does not come through here: `damage::process_pending_damage`
/// lists every effect on a damage event, cards' own (by
/// `replacement_offer`) alongside the engine's preventions and multipliers,
/// and asks the affected player (issue #323). What is left here — token
/// creation, a draw from an empty library — can only meet several copies of
/// one card (two Parallel Lives, two Laboratory Maniacs), which are
/// interchangeable, so candidates are taken in object-id order without a
/// prompt.
pub fn apply(
    state: &mut GameState,
    event: ReplaceableEvent,
    registry: &CardRegistry,
) -> Option<ReplaceableEvent> {
    let mut candidates: Vec<(ObjectId, CardId)> = state
        .objects
        .values()
        .filter(|o| {
            registry
                .get(o.card_id)
                .is_some_and(|b| b.replacement_zones().contains(&o.zone))
        })
        .map(|o| (o.id, o.card_id))
        .collect();
    candidates.sort_by_key(|(id, _)| id.0);

    let mut current = event;
    for (object, card_id) in candidates {
        let Some(behavior) = registry.get(card_id) else { continue };
        match behavior.replace_event(state, object, &current, registry) {
            None => {}
            Some(Replacement::Replaced) => return None,
            Some(Replacement::Modified(next)) => current = next,
        }
    }
    Some(current)
}

/// Run `event` through the replacement layer and return the entering
/// permanent as it should arrive.
///
/// Entering the battlefield can be modified but never prevented, so this
/// always yields an `EnteringPermanent`.
pub fn for_entering(
    state: &mut GameState,
    entering: EnteringPermanent,
    registry: &CardRegistry,
) -> EnteringPermanent {
    // CR 616.1, and the ruling Essence of the Wild is written against:
    // "Replacement effects that modify how a creature enters are applied in
    // the following order: first control-changing effects, then copy effects,
    // then all other effects."
    //
    // The order matters because a copy effect decides *what is entering*, and
    // the rest of the effects belong to whatever that turns out to be:
    // "Other 'enters' replacement abilities printed on the creature entering
    // won't be applied because the creature will already be Essence of the
    // Wild at that point (and therefore it won't have those abilities). For
    // example, a creature that normally enters tapped will enter as an
    // untapped Essence of the Wild."
    //
    // So: one pass that keeps only the copy decision, then a second pass over
    // the same candidates for everything else — by which time the entering
    // permanent's own abilities are read from the card it is copying.
    let fallback = entering.clone();
    let after_copy = run_entering_pass(state, entering, registry, Pass::CopyOnly)
        .unwrap_or_else(|| fallback.clone());
    run_entering_pass(state, after_copy.clone(), registry, Pass::EverythingElse)
        .unwrap_or(after_copy)
}

/// Whether the permanent `e` says is entering has `subtype` as it enters.
/// CR 614.12 reads the permanent as it would exist on the battlefield,
/// after the replacement effects already applied to how it enters, so one
/// entering as a copy has the subtypes of what it copies (its copiable
/// values, CR 707.2) and one entering as itself its own: an Evil Twin
/// entering as a copy of a Human token is a Human to a Dearly Departed.
#[must_use]
pub fn enters_with_subtype(state: &GameState, e: &EnteringPermanent, subtype: &str, registry: &CardRegistry) -> bool {
    match e.copy_of {
        Some(copy) => state.printed_subtypes_of(copy.of, registry).iter().any(|s| s == subtype),
        None => state.has_subtype(e.object, subtype, registry),
    }
}

/// Ask for the enters-as-a-copy choices that deferred entries are waiting on
/// (CR 614.12a), one at a time.
///
/// `move_object` queues a card here rather than putting it onto the
/// battlefield with the choice unanswered, and `create_token_copy` and the
/// rest a token (#1068). The engine calls this before any player receives
/// priority; each answer records itself through `record_entry_choice`,
/// which completes that object's entry and comes back here for the next
/// one. A queue rather than a single prompt because one effect can bring
/// several such permanents in at once (Grimoire of the Dead returns every
/// creature card in every graveyard).
pub fn process_pending_entry_choices(state: &mut GameState, registry: &CardRegistry) {
    while state.awaiting_action.is_none() {
        let Some(&object) = state.pending_entry_choices.first() else {
            // The last of them entered with nothing asked: the spell that
            // put it there has resolved.
            crate::engine::finish_spell_resolution_if_idle(state, registry);
            return;
        };
        let Some((controller, question)) = state.waiting_entry(object, registry) else {
            state.pending_entry_controllers.remove(&object);
            state.pending_entry_choices.remove(0);
            // A batch it belonged to is waiting on one fewer answer.
            if let Some(Some(batch)) = state.take_ready_entry_batch(object) {
                state.enter_batch(batch, registry);
            }
            continue;
        };
        let name = state.entering_name(object);
        let (options, optional, words) = match question {
            // What was to be asked when it was queued no longer is: an entry
            // before it in the queue has changed what applies to it.
            None => {
                finish_entry(state, object, registry);
                continue;
            }
            Some(crate::state::CopyQuestion::WhichAppliesLast(of)) =>
                (of.into_iter().map(crate::actions::Target::Object).collect(), false,
                    format!("{name}: choose which of these it enters as a copy of")),
            Some(crate::state::CopyQuestion::MayCopyACreature) =>
                (copy_options(state, object, registry), true,
                    format!("{name}: you may have it enter as a copy of a creature on the battlefield")),
        };
        if options.is_empty() {
            // Nothing to copy: the choice cannot be made, so the permanent
            // enters as its printed self.
            record_entry_choice(state, object, crate::state::EnterAsCopyChoice::Declined, registry);
            continue;
        }
        crate::cards::helpers::present_target_choice(
            state,
            object,
            controller,
            options,
            crate::state::PendingEffect::EnterAsCopy { object },
            &words,
            optional,
            registry,
        );
    }
}

/// "A copy of any creature on the battlefield" is a choice, not a target
/// (CR 115.1, 614.12a), so hexproof and protection do not narrow it.
///
/// Asked a second time, because the creature chosen was a printed Evil Twin
/// and the ability copied from it asks again (CR 707.5), one that chooses
/// as it does is left out: it is that already, and choosing it would only
/// have the same question asked once more.
fn copy_options(state: &GameState, entering: ObjectId, registry: &CardRegistry) -> Vec<crate::actions::Target> {
    let again = state.entering_object(entering)
        .is_some_and(|o| matches!(o.entering_copy_choice, crate::state::EnterAsCopyChoice::Copy(_)));
    state
        .all_objects_in_zone(Zone::Battlefield)
        .iter()
        .filter(|o| state.is_creature(o.id, registry) && !(again && chooses_what_to_copy(o.card_id, registry)))
        .map(|o| crate::actions::Target::Object(o.id))
        .collect()
}

fn chooses_what_to_copy(card: CardId, registry: &CardRegistry) -> bool {
    registry.get(card).is_some_and(crate::cards::CardBehavior::chooses_copy_as_it_enters)
}

/// Record the answer to what a permanent enters as a copy of, and finish its
/// entry.
///
/// The entry was deferred (see `GameState::move_object` and
/// `tokens_arrive`), so this is where it actually happens — with the answer
/// already on the object, the card's own replacement effect can turn it into
/// `copy_of` as it enters.
///
/// Unless the answer is a printed Evil Twin, and there is something else to
/// copy: "if the text that's being copied includes any abilities that
/// replace the enters-the-battlefield event ..., those abilities will take
/// effect" (CR 707.5), so the same is asked again, and declined the second
/// time it is a copy of the Twin.
pub fn record_entry_choice(
    state: &mut GameState,
    object: ObjectId,
    choice: crate::state::EnterAsCopyChoice,
    registry: &CardRegistry,
) {
    use crate::state::EnterAsCopyChoice::{Copy, Declined, Unasked};
    let mut first = false;
    if let Some(obj) = state.entering_object_mut(object) {
        first = obj.entering_copy_choice == Unasked;
        if first || choice != Declined {
            obj.entering_copy_choice = choice;
        }
    }
    let copies_a_chooser = matches!(choice, Copy(of)
        if state.get_object(of).is_some_and(|o| chooses_what_to_copy(o.card_id, registry)));
    if first && copies_a_chooser && !copy_options(state, object, registry).is_empty() {
        return;
    }
    finish_entry(state, object, registry);
}

/// Put a permanent whose entry waited onto the battlefield, with whatever
/// enters beside it, unless some of that is still to be answered for.
pub(crate) fn finish_entry(state: &mut GameState, object: ObjectId, registry: &CardRegistry) {
    state.pending_entry_choices.retain(|&id| id != object);
    // A member of a simultaneous entry waits for the rest of it, and the last
    // answer puts every member in at once (#1064, #1065).
    if let Some(ready) = state.take_ready_tokens(object) {
        if let Some(tokens) = ready {
            state.enter_tokens(tokens, registry);
        }
        return;
    }
    if let Some(ready) = state.take_ready_entry_batch(object) {
        if let Some(batch) = ready {
            state.enter_batch(batch, registry);
        }
        return;
    }
    // The entry the deferral belonged to may have asked for a controller
    // other than the owner (Grimoire of the Dead, Moldgraf Monstrosity,
    // Fiend Hunter). It was held rather than written, so it is applied now,
    // as part of the entry it came with (issues #335-#349).
    match state.pending_entry_controllers.remove(&object) {
        Some(controller) =>
            state.move_object_under_control(object, Zone::Battlefield, controller, registry),
        None => state.move_object(object, Zone::Battlefield, registry),
    };
}

/// Which half of the entering-replacement order a pass keeps.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    /// Keep only what a card did to `copy_of`.
    CopyOnly,
    /// Keep everything a card did except changing `copy_of`, which is settled.
    EverythingElse,
}

fn run_entering_pass(
    state: &mut GameState,
    entering: EnteringPermanent,
    registry: &CardRegistry,
    pass: Pass,
) -> Option<EnteringPermanent> {
    let mut candidates: Vec<(ObjectId, CardId)> = state
        .objects
        .values()
        .filter(|o| {
            registry
                .get(o.card_id)
                .is_some_and(|b| b.replacement_zones().contains(&o.zone))
        })
        .map(|o| (o.id, o.card_id))
        .collect();
    candidates.sort_by_key(|(id, _)| id.0);

    // The entering permanent's own arrival abilities, wherever it currently
    // is — see `apply`'s note. On the second pass those abilities are the
    // copied card's, if a copy effect decided one: a Grimgrin entering as an
    // Essence does not have "enters tapped", because it is not a Grimgrin.
    // On the second pass the entering permanent's own arrival abilities are
    // the *copied* permanent's, if a copy effect decided one: a Grimgrin
    // entering as an Essence does not have "enters tapped", because it is
    // not a Grimgrin. `copy_of` names the permanent, so its card is what
    // those abilities are read from.
    let own = match (pass, entering.copy_of) {
        (Pass::EverythingElse, Some(copied)) => state.get_object(copied.of).map(|o| o.card_id),
        _ => state.get_object(entering.object).map(|o| o.card_id),
    };
    if let Some(card_id) = own {
        candidates.retain(|(id, _)| *id != entering.object);
        candidates.insert(0, (entering.object, card_id));
    }
    // CR 616.1c, f: of several effects that each have it enter as a copy of
    // something, the one its controller chose to apply last.
    if let Some(crate::state::EnterAsCopyChoice::Copy(last)) =
        state.get_object(entering.object).map(|o| o.entering_copy_choice)
    {
        if let Some(i) = candidates.iter().position(|(id, _)| *id == last) {
            let last = candidates.remove(i);
            candidates.push(last);
        }
    }

    let mut current = EnteringPermanent { ..entering };
    for (object, card_id) in candidates {
        let Some(behavior) = registry.get(card_id) else { continue };
        let asked = ReplaceableEvent::EntersBattlefield(current.clone());
        let Some(Replacement::Modified(ReplaceableEvent::EntersBattlefield(next))) =
            behavior.replace_event(state, object, &asked, registry)
        else { continue };
        current = match pass {
            // Only the copy decision survives this pass.
            Pass::CopyOnly => EnteringPermanent { copy_of: next.copy_of, ..current },
            // And on the second, everything but it.
            Pass::EverythingElse => EnteringPermanent { copy_of: current.copy_of, ..next },
        };
    }
    Some(current)
}
