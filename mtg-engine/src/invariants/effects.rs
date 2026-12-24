//! Continuous effects the engine tracks on the game state: until-end-of-turn
//! effects and "for as long as" control effects (CR 611, 400.7). Settled
//! tier: a resolution may create an effect and move its target in either
//! order, and one expires as state-based actions are checked.

use super::{player_ok, Violations};
use crate::cards::CardRegistry;
use crate::state::{until_eot_object_target, GameState, StackEntry, TemporaryEffect};
use crate::triggers::TriggerEvent;
use crate::types::{CardType, Zone};

/// Objects as a violation names them: "#3", "#3 and #4".
pub(super) fn numbered(ids: &[crate::ids::ObjectId]) -> String {
    ids.iter().map(|id| format!("#{}", id.0)).collect::<Vec<_>>().join(" and ")
}

pub(super) fn check_core(state: &GameState, registry: &CardRegistry, v: &mut Violations) {
    for e in &state.until_end_of_turn {
        // CR 611.2c: every until-end-of-turn effect on an object in this pool
        // is written for a creature; creature-ness never changes here.
        if let Some(t) = until_eot_object_target(e) {
            if state.get_object(t).is_some_and(|o| o.zone == Zone::Battlefield) && !state.is_creature(t, registry) {
                v.push(format!("until-end-of-turn effect on #{} which is no creature", t.0));
            }
        }
        // CR 702.34a: granted flashback is the card's own mana cost, on an
        // instant or sorcery card.
        if let TemporaryEffect::GrantFlashback { target, cost } = e {
            match state.get_object(*target) {
                None => v.push(format!("flashback granted to #{} which does not exist", target.0)),
                Some(o) => {
                    if o.is_token {
                        v.push(format!("flashback granted to token #{}", target.0));
                    }
                    if !state.has_card_type(*target, CardType::Instant, registry)
                        && !state.has_card_type(*target, CardType::Sorcery, registry)
                    {
                        v.push(format!("flashback granted to #{} ({}) which is no instant or sorcery (CR 702.34a)", target.0, o.name));
                    }
                    let printed = state.face_data(*target, registry).and_then(|d| d.cost);
                    if printed.as_ref() != Some(cost) {
                        v.push(format!("flashback granted to #{} ({}) for {cost:?} but its cost is {printed:?}", target.0, o.name));
                    }
                }
            }
        }
    }
    for c in &state.control_effects {
        if state.get_object(c.object).is_some_and(|o| o.zone == Zone::Battlefield) && !state.is_creature(c.object, registry) {
            v.push(format!("control effect over #{} which is no creature", c.object.0));
        }
    }
    // CR 110.2a/613.1b: a permanent's controller is whoever put it onto the
    // battlefield, changed only by a control effect in force. A save whose
    // `base_controller` was lost (an old save, or a misspelled key that serde
    // dropped) used to load every permanent as p0's by default, and a
    // creature stolen from p1 went back to p0 when the effect ended (#1047).
    for o in state.objects_in_id_order() {
        if o.zone != Zone::Battlefield {
            continue;
        }
        if !player_ok(state, o.base_controller) {
            v.push(format!("#{} ({}) was put onto the battlefield by p{}, who is no player", o.id.0, o.name, o.base_controller.0));
        } else if state.derived_controller(o.id) != Some(o.controller) {
            v.push(format!(
                "#{} ({}) is controlled by p{} but its control effects and base controller p{} say p{}",
                o.id.0, o.name, o.controller.0, o.base_controller.0,
                state.derived_controller(o.id).map_or(u8::MAX, |p| p.0),
            ));
        }
    }
    // CR 302.6: control taken this turn (the effect ends at cleanup, so it
    // began after this turn's untap step) leaves the permanent summoning
    // sick under its new controller.
    for e in &state.until_end_of_turn {
        if let TemporaryEffect::ChangeControl { target, controller, .. } = e {
            if let Some(o) = state.get_object(*target) {
                // Sick only while this effect is the one in force: a later
                // effect handing the permanent somewhere else is a control
                // change of its own, and this one no longer says anything
                // about the creature's summoning sickness.
                let in_force = state.derived_controller(*target) == Some(*controller);
                if o.zone == Zone::Battlefield && in_force
                    && o.base_controller != *controller && !o.summoning_sick
                {
                    v.push(format!("#{} ({}) was taken from p{} this turn but is not summoning sick (CR 302.6)",
                        target.0, o.name, o.base_controller.0));
                }
            }
        }
    }
    // CR 603.7d: the delayed exiles in this pool are for tokens.
    let delayed = state.end_of_combat_exiles.iter().map(|e| &e.tokens)
        .chain(state.stack.iter().filter_map(|e| match e {
            StackEntry::Trigger(t) => match &t.event { TriggerEvent::DelayedTokenExile { tokens } => Some(tokens), _ => None },
            _ => None,
        }));
    for t in delayed.flatten() {
        if state.get_object(*t).is_some_and(|o| !o.is_token) {
            v.push(format!("delayed exile of #{} which is a card, not a token", t.0));
        }
    }
}

pub(super) fn check_settled(state: &GameState, _registry: &CardRegistry, v: &mut Violations) {
    // CR 611.2c/400.7: an effect on a permanent is on a permanent that is
    // there. (`move_object` prunes these the moment the target leaves.)
    for e in &state.until_end_of_turn {
        if let Some(t) = until_eot_object_target(e) {
            if !state.get_object(t).is_some_and(|o| o.zone == Zone::Battlefield) {
                v.push(format!("until-end-of-turn effect {e:?} on #{} which is not on the battlefield (CR 400.7)", t.0));
            }
        }
        // CR 400.7, 400.7g: granted flashback is the card's while it is in
        // the graveyard, and the spell's it becomes by being cast.
        if let TemporaryEffect::GrantFlashback { target, .. } = e {
            match state.get_object(*target) {
                None => v.push(format!("flashback granted to missing #{}", target.0)),
                Some(o) if !matches!(o.zone, Zone::Graveyard | Zone::Stack) =>
                    v.push(format!("flashback granted to #{} ({}) which is in {:?} (CR 400.7)", target.0, o.name, o.zone)),
                Some(_) => {}
            }
        }
    }
    // CR 611.2b: a "for as long as you control" effect holds its condition
    // once SBAs have settled, and is about permanents that are there.
    for c in &state.control_effects {
        let what = format!("control effect over #{}", c.object.0);
        // The player the effect gives the permanent to is the player who has
        // to keep controlling its source ("gain control ... for as long as
        // you control Olivia Voldaren").
        //
        // `controller == original_controller` is NOT a violation. A control
        // effect that changes nothing right now is still a real layer-2
        // effect with its own timestamp (CR 613.1b, 613.7a): Olivia's ability
        // says "target Vampire", with no "another" and no "you don't
        // control", so she is a legal target for her own ability, as is any
        // Vampire you already control. The effect has to be recorded — that
        // is what makes it outlast an until-end-of-turn steal — and this
        // check used to abort the game on it (issue #286, and every fuzz seed
        // where a random player took the offered menu entry).
        if c.controller != c.source_controller {
            v.push(format!("{what}: p{} took it via p{}'s source from p{}", c.controller.0, c.source_controller.0, c.original_controller.0));
        }
        if !player_ok(state, c.controller) || !player_ok(state, c.original_controller) {
            continue; // reported by the core check
        }
        match state.get_object(c.source) {
            Some(s) if s.zone == Zone::Battlefield && s.controller == c.source_controller => {}
            _ => v.push(format!("{what} survives its source #{} leaving p{}'s control (CR 611.2b)", c.source.0, c.source_controller.0)),
        }
        if !state.get_object(c.object).is_some_and(|o| o.zone == Zone::Battlefield) {
            v.push(format!("{what} survives the object leaving the battlefield (CR 400.7)"));
        }
    }
}
