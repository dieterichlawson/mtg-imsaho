//! Turning game events into pending triggered abilities.
//!
//! One function per [`GameEvent`] that can trigger something. They were arms
//! of a single 722-line `collect_triggers`.

use crate::ids::PlayerId;
use crate::triggers::PendingTrigger;

mod combat;
mod damage;
mod timing;
mod zones;

/// Accumulates triggers in APNAP order (CR 603.3b): the active player's
/// triggers go on the stack first, then each other player's.
///
/// Within one player's group the order is the order the watchers were
/// scanned, and every scan goes through `objects_in_id_order` so that order is
/// object id — fixed, and the same on a replay. Scanning `state.objects`
/// directly put simultaneous triggers on the stack in HashMap order, which is
/// seeded per process.
///
/// CR 603.3b lets a player with several simultaneous triggers choose the
/// order to put them on the stack. The collector itself does not ask — it
/// only buckets — but `process_pending_trigger_pushes` does, whenever one
/// player's group holds two distinguishable triggers; the id order here is
/// just the stable order the *offer* is made in, and the front-first order
/// for interchangeable copies.
///
/// Every arm used to spell this out as `if controller == active_player {
/// ap.push(t) } else { nap.push(t) }` — twenty-one times.
pub(crate) struct Collector {
    pub active_player: PlayerId,
    pub ap: Vec<PendingTrigger>,
    pub nap: Vec<PendingTrigger>,
}

impl Collector {
    pub fn new(active_player: PlayerId) -> Self {
        Self { active_player, ap: Self::list(), nap: Self::list() }
    }

    /// An empty list of triggers, with room for the few a board raises
    /// from the start. The room is for the proofs, and is given in every
    /// build so that the proofs are of the engine as it ships: a list
    /// empty, and so unallocated, until a push the solver may or may not
    /// take is one it follows into an allocation down each way, with the
    /// trigger written into each (most of what a proof of the collector
    /// cost).
    fn list() -> Vec<PendingTrigger> {
        Vec::with_capacity(2)
    }

    /// Add a trigger, filing it by whether its controller is the active
    /// player. The controller is read off the trigger's source, so the twenty
    /// `if controller == active_player { ap.push } else { nap.push }` blocks
    /// that used to follow every construction are gone.
    pub fn push(&mut self, trigger: PendingTrigger) {
        if trigger.source.controller == self.active_player {
            self.ap.push(trigger);
        } else {
            self.nap.push(trigger);
        }
    }

    /// Build a trigger from its source parts and file it. `description` is the
    /// source's `TriggeredAbilityDef` text, shown on the stack.
    pub fn emit(
        &mut self,
        id: crate::ids::ObjectId,
        card_id: crate::ids::CardId,
        controller: PlayerId,
        description: String,
        event: crate::triggers::TriggerEvent,
    ) {
        self.push(PendingTrigger::new(
            crate::triggers::TriggerSource::new(id, card_id, controller, description),
            event,
        ));
    }

    /// Emit a trigger, recording which face of a double-faced card it fired
    /// from (CR 712.6 — the two faces have different abilities, and an
    /// intervening-if re-checked on resolution belongs to the face that
    /// triggered).
    pub fn emit_from_face(
        &mut self,
        id: crate::ids::ObjectId,
        card_id: crate::ids::CardId,
        controller: PlayerId,
        description: String,
        event: crate::triggers::TriggerEvent,
        is_transformed: bool,
    ) {
        self.push(PendingTrigger::new(
            crate::triggers::TriggerSource::new(id, card_id, controller, description)
                .from_face(is_transformed),
            event,
        ));
    }

    pub fn is_empty(&self) -> bool {
        self.ap.is_empty() && self.nap.is_empty()
    }
}

/// What a permanent is, or was as it last left the battlefield (CR
/// 603.10a): its card, its controller and whether its back face was up. A
/// copy is its printed card again once it has left, a stolen permanent its
/// owner's, and a transformed one front face up.
pub(crate) fn as_it_was(o: &crate::state::GameObject) -> (crate::ids::CardId, PlayerId, bool) {
    if o.zone == crate::types::Zone::Battlefield {
        (o.card_id, o.controller, o.is_transformed)
    } else {
        (o.last_card_id.unwrap_or(o.card_id), o.last_controller.unwrap_or(o.controller), o.last_transformed)
    }
}

/// Was this permanent on the battlefield when the event being collected
/// happened?
///
/// Not the same question as "is it on the battlefield now": what died in
/// the same state-based check as a creature saw it die (CR 603.10a), and
/// is in a graveyard by the time the check is over and its triggers are
/// noted.
///
/// A permanent counts as present if it is still there, or if it left the
/// battlefield in `events`, which runs from the start of the event being
/// collected to the end of the action. A departure at or after that start is
/// the event's own, or a consequence of it (combat damage, then the check
/// that kills the creature that dealt it). A departure before it is not in
/// the list: a watcher that died in one state-based check is not around for
/// a death in the next one (CR 704.3, 603.10a; #1000).
pub(crate) fn was_on_the_battlefield(
    state: &crate::state::GameState,
    events: &[crate::events::GameEvent],
    id: crate::ids::ObjectId,
) -> bool {
    use crate::events::GameEvent as E;
    if state.get_object(id).is_some_and(|o| o.zone == crate::types::Zone::Battlefield) {
        return true;
    }
    events.iter().any(|e| match e {
        E::LeftBattlefield { object, .. } | E::CreatureDied { object, .. } => *object == id,
        _ => false,
    })
}

/// Dispatch one event to whichever collector cares about it.
pub(crate) fn for_event(
    state: &mut crate::state::GameState,
    events: &[crate::events::GameEvent],
    event: &crate::events::GameEvent,
    registry: &crate::cards::CardRegistry,
    c: &mut Collector,
) {
    use crate::events::GameEvent as E;
    match event {
        E::EnteredBattlefield { .. } => zones::entered_battlefield(state, events, event, registry, c),
        E::CreatureDied { .. } => zones::creature_died(state, events, event, registry, c),
        E::LeftBattlefield { .. } => zones::left_battlefield(state, events, event, registry, c),
        E::CombatDamageDealt { .. } => damage::combat_damage(state, events, event, registry, c),
        E::NonCombatDamageDealt { .. } => damage::noncombat_damage(state, events, event, registry, c),
        E::StepStarted { .. } => timing::step_started(state, events, event, registry, c),
        E::SpellCast { .. } => timing::spell_cast(state, events, event, registry, c),
        E::AttackersDeclared { .. } => combat::attackers_declared(state, events, event, registry, c),
        E::BlockersDeclared { .. } => combat::blockers_declared(state, events, event, registry, c),
        E::CreatureCardMilled { .. } => zones::creature_card_milled(state, events, event, registry, c),
        _ => {}
    }
}
