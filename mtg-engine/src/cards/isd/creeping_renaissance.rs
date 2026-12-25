use crate::actions::Target;
use crate::cards::{CardBehavior, CardData, CardRegistry};
use crate::ids::ObjectId;
use crate::state::{AwaitingAction, GameState, ResolutionChoiceKind};
use crate::types::{ManaCost, ManaSymbol, Color, CardType, Zone};

/// Creeping Renaissance — {3}{G}{G} Sorcery.
/// Choose a permanent type. Return all cards of the chosen type from your graveyard
/// to your hand. Flashback {5}{G}{G}.
pub struct CreepingRenaissance;

impl CardBehavior for CreepingRenaissance {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Creeping Renaissance".into(),
            cost: Some(ManaCost::new(vec![
                ManaSymbol::Generic(3),
                ManaSymbol::Colored(Color::Green),
                ManaSymbol::Colored(Color::Green),
            ])),
            card_types: vec![CardType::Sorcery],
            oracle_text: "Choose a permanent type. Return all cards of the chosen type from your graveyard to your hand.\nFlashback {5}{G}{G} (You may cast this card from your graveyard for its flashback cost. Then exile it.)".into(),
            flashback_cost: Some(ManaCost::new(vec![
                ManaSymbol::Generic(5),
                ManaSymbol::Colored(Color::Green),
                ManaSymbol::Colored(Color::Green),
            ])),
            ..Default::default()
        }
    }

    fn on_resolve(&self, state: &mut GameState, object_id: ObjectId, _targets: &[Target], _registry: &CardRegistry) {
        let controller = crate::cards::helpers::controller_of(state, object_id);

        // CR 110.4: "There are six permanent types: artifact, battle,
        // creature, enchantment, land, and planeswalker." The ruling of
        // 2011-09-22 lists the five there were then. Battle is last, so the
        // five keep the places they had.
        let options = vec![
            "Creature".to_string(),
            "Artifact".to_string(),
            "Enchantment".to_string(),
            "Land".to_string(),
            "Planeswalker".to_string(),
            "Battle".to_string(),
        ];

        state.awaiting_action = Some(AwaitingAction::ResolutionChoice {
            player: controller,
            source: object_id,
            choice: ResolutionChoiceKind::ChooseCardType {
                description: "Creeping Renaissance: choose a permanent type".into(),
                options,
                controller,
            },
        });
    }

    /// "Return all cards of the chosen type from your graveyard to your hand."
    ///
    /// This used to be the body of the engine's `ChooseCardType` handler, which
    /// made "return them from your graveyard" the only thing naming a permanent
    /// type could ever mean.
    fn on_card_type_choice(&self, state: &mut GameState, self_id: ObjectId, chosen_type: &str, registry: &CardRegistry) {
        let controller = crate::cards::helpers::controller_of(state, self_id);
        // No card of this engine is a battle, so the engine has no such
        // card type and that choice returns nothing. Neither does a name
        // that is none of the six, which used to be read as "Creature".
        let card_type = match chosen_type {
            "Creature" => Some(CardType::Creature),
            "Artifact" => Some(CardType::Artifact),
            "Enchantment" => Some(CardType::Enchantment),
            "Land" => Some(CardType::Land),
            "Planeswalker" => Some(CardType::Planeswalker),
            _ => None,
        };
        // "all **cards** of the chosen type from **your** graveyard": CR 108.2b
        // excludes a token, and a graveyard is keyed by owner (CR 400.3).
        // In the graveyard's order, by a loop rather than a filter collected
        // (Bitterheart Witch's search says why).
        let mut to_return: Vec<ObjectId> = Vec::new();
        for o in state.objects_in_zone(Zone::Graveyard, controller) {
            if state.is_card(o.id) && card_type.is_some_and(|t| state.has_card_type(o.id, t, registry)) {
                to_return.push(o.id);
            }
        }
        // The cards leave a public zone (CR 400.2), so the line names them,
        // as a mill and a graveyard exile do (#1001): a count alone told the
        // opponent, and you a turn later, how many came back but not which
        // (#1028).
        let names: Vec<String> = to_return.iter()
            .map(|&id| state.get_object(id).map(|o| o.name.clone()).unwrap_or_default())
            .collect();
        for id in to_return {
            state.move_object(id, Zone::Hand, registry);
        }
        let returned = match names.len() {
            0 => "returned no cards to hand".to_string(),
            n => format!("returned {n} card{} to hand: {}", if n == 1 { "" } else { "s" }, crate::engine::card_list(&names)),
        };
        state.log(crate::state::LogLevel::Event,
            format!("Creeping Renaissance: chose {chosen_type}, {returned}"));
    }
}
