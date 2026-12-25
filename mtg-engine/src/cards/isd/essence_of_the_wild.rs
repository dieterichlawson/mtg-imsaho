use crate::ids::{ObjectId, PlayerId};
use crate::state::GameState;
use crate::cards::{CardRegistry, CardBehavior, CardData};
use crate::types::{ManaCost, ManaSymbol, Color, CardType};

/// Essence of the Wild {3}{G}{G}{G} 6/6 Avatar.
/// Creatures you control enter as a copy of Essence of the Wild.
///
/// This is a replacement effect (CR 614.1d): the creature never exists in its
/// original form on the battlefield. The engine checks for `EnterAsCopy` via
/// the card registry in `apply_entering_copy_replacement`.
pub struct EssenceOfTheWild;

impl CardBehavior for EssenceOfTheWild {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Essence of the Wild".into(),
            cost: Some(ManaCost::new(vec![
                ManaSymbol::Generic(3),
                ManaSymbol::Colored(Color::Green),
                ManaSymbol::Colored(Color::Green),
                ManaSymbol::Colored(Color::Green),
            ])),
            card_types: vec![CardType::Creature],
            subtypes: vec!["Avatar".into()],
            power: Some(6),
            toughness: Some(6),
            oracle_text: "Creatures you control enter as a copy of this creature.".into(),
            ..Default::default()
        }
    }

    /// Another creature, entering under this one's controller.
    fn has_enter_as_a_copy_of_it(
        &self, state: &GameState, self_id: ObjectId, entering: ObjectId, controller: PlayerId, registry: &CardRegistry,
    ) -> bool {
        entering != self_id && state.get_object(self_id).is_some_and(|o| o.controller == controller)
            && state.is_creature(entering, registry)
    }

    fn replace_event(
        &self,
        state: &mut GameState,
        self_id: ObjectId,
        event: &crate::replacement::ReplaceableEvent,
        registry: &CardRegistry,
    ) -> Option<crate::replacement::Replacement> {
        use crate::replacement::{EntersAsCopy, ReplaceableEvent, Replacement};
        let ReplaceableEvent::EntersBattlefield(e) = event else { return None };
        // A creature that would
        // enter as a copy of something else by its own effect (Evil Twin)
        // is a copy of this all the same (ruling 2011-09-22: "No matter
        // what order these effects are applied, the creature will be a copy
        // of Essence of the Wild when it enters"), so a copy already decided
        // is replaced, not kept. Of two Essences, the one applied last (CR
        // 616.1f), which its controller chose if it makes a difference
        // (`GameState::copy_question`).
        let copy = EntersAsCopy::of(self_id);
        if !self.has_enter_as_a_copy_of_it(state, self_id, e.object, e.controller, registry) || e.copy_of == Some(copy) {
            return None;
        }
        let mut e = e.clone();
        // CR 707.3: a copy of this permanent, so that an Essence which is
        // itself a copy of something passes on what it copied.
        e.copy_of = Some(copy);
        Some(Replacement::Modified(ReplaceableEvent::EntersBattlefield(e)))
    }
}
