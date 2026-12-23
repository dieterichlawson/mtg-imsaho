use crate::actions::Target;
use crate::cards::{ActivatedAbilityDef, CardBehavior, CardData, CardRegistry, SacrificeCost};
use crate::ids::ObjectId;
use crate::state::GameState;
use crate::types::{ManaCost, ManaSymbol, Color, CardType, ManaType};

/// Deranged Assistant — {1}{U} 1/1 Human Wizard.
/// {T}, Mill a card: Add {C}.
///
/// Note: The mill-a-card cost is handled as part of the mana ability resolution.
/// The engine's mana ability system calls `on_activate_mana_ability` (via the
/// standard tap-for-mana path), so we mill during the mana production step.
pub struct DerangedAssistant;

impl CardBehavior for DerangedAssistant {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Deranged Assistant".into(),
            cost: Some(ManaCost::new(vec![
                ManaSymbol::Generic(1),
                ManaSymbol::Colored(Color::Blue),
            ])),
            card_types: vec![CardType::Creature],
            subtypes: vec!["Human".into(), "Wizard".into()],
            power: Some(1),
            toughness: Some(1),
            oracle_text: "{T}, Mill a card: Add {C}. (Activate only as an instant. To mill a card, put the top card of your library into your graveyard.)".into(),
            ..Default::default()
        }
    }

    /// Offered with a card left to mill: "the player can't pay a cost that
    /// includes milling a number of cards greater than the number of cards in
    /// their library" (CR 701.17b).
    ///
    /// Not a mana ability, though it adds mana: CR 605.1a wants of one that
    /// "its cost and effect don't move any card to or from a library". So it
    /// is activated with priority, as an instant would be cast, uses the
    /// stack, and pays for nothing in the middle of a cast.
    fn activated_abilities(&self, state: &GameState, object_id: ObjectId, _registry: &CardRegistry) -> Vec<ActivatedAbilityDef> {
        let Some(obj) = state.get_object(object_id) else { return vec![]; };
        if state.get_player(obj.controller).library_order.is_empty() {
            return vec![];
        }
        vec![ActivatedAbilityDef {
            ability_index: 0,
            description: "{T}, Mill a card: Add {C}".into(),
            cost: ManaCost::free(),
            requires_tap: true,
            sacrifice_cost: SacrificeCost::None,
            target_requirement: None,
            once_per_turn: false,
            sorcery_speed_only: false,
            counter_cost: None,
            tap_cost: None,
        }]
    }

    fn pay_activation_cost(&self, state: &mut GameState, object_id: ObjectId, _ability_index: usize, _targets: &[Target], registry: &CardRegistry) {
        let controller = crate::cards::helpers::controller_of(state, object_id);
        crate::engine::mill_cards(state, controller, 1, "Deranged Assistant", registry);
    }

    fn resolve_activated_ability(&self, state: &mut GameState, object_id: ObjectId, _ability_index: usize, _targets: &[Target], _registry: &CardRegistry) {
        let controller = crate::cards::helpers::ability_controller(state, object_id);
        state.add_mana(controller, ManaType::Colorless, 1);
    }
}
