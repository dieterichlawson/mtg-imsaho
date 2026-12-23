use crate::cards::{CardBehavior, CardData, CardRegistry, TargetRequirement, TriggerKind, TriggeredAbilityDef};
use crate::ids::{ObjectId, PlayerId};
use crate::state::GameState;
use crate::types::{ManaCost, ManaSymbol, Color, CardType, Keyword};
use crate::actions::Target;

/// Snapcaster Mage — {1}{U} 2/1 Human Wizard. Flash.
/// When this creature enters, target instant or sorcery card in your graveyard
/// gains flashback until end of turn. The flashback cost is equal to its mana cost.
pub struct SnapcasterMage;

impl CardBehavior for SnapcasterMage {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Snapcaster Mage".into(),
            cost: Some(ManaCost::new(vec![
                ManaSymbol::Generic(1),
                ManaSymbol::Colored(Color::Blue),
            ])),
            card_types: vec![CardType::Creature],
            subtypes: vec!["Human".into(), "Wizard".into()],
            power: Some(2),
            toughness: Some(1),
            oracle_text: "Flash\nWhen this creature enters, target instant or sorcery card in your graveyard gains flashback until end of turn. The flashback cost is equal to its mana cost. (You may cast that card from your graveyard for its flashback cost. Then exile it.)".into(),
            keywords: vec![Keyword::Flash],
            triggered_abilities: vec![
                TriggeredAbilityDef {
                    kind: TriggerKind::EntersBattlefield,
                    description: "grant flashback to instant or sorcery in graveyard".into(),
                    // CR 603.3d: target chosen as the trigger goes on the stack.
                    target_requirement: Some(TargetRequirement::GraveyardCardOwnedByCaster),
                },
            ],
            ..Default::default()
        }
    }

    fn has_etb_handler(&self) -> bool { true }

    /// "target instant or sorcery card": of the cards of the graveyard, the
    /// instant and sorcery cards, with flashback already or without.
    fn is_valid_target(&self, state: &GameState, _caster: PlayerId, target: &Target, registry: &CardRegistry) -> bool {
        let Target::Object(id) = target else { return false; };
        let Some(obj) = state.get_object(*id) else { return false; };
        let types = state.face_card_types(obj.id, registry);
        let is_instant_or_sorcery = types.contains(&CardType::Instant) || types.contains(&CardType::Sorcery);
        if !is_instant_or_sorcery { return false; }
        // A card that already has a flashback grant is still a legal target:
        // "target instant or sorcery card in your graveyard" has no clause
        // excluding it, and a card may have flashback several times over
        // (ruling of 2021-03-19: "If a card has multiple instances of
        // flashback, you may choose any of its flashback costs to pay.").
        // Refusing meant a second Snapcaster found no legal target and its
        // trigger was removed under CR 603.3d.
        true
    }

    fn on_enter_battlefield(&self, state: &mut GameState, _object_id: ObjectId, chosen_targets: &[Target], registry: &CardRegistry) {
        // CR 603.3d: target was chosen when the trigger went on the stack.
        let Some(Target::Object(target_id)) = chosen_targets.first() else { return };
        // "The flashback cost is equal to its mana cost." Ruling of 2021-03-19:
        // "If a card with no mana cost gains flashback, it has no flashback
        // cost. It can't be cast this way." Substituting a free cost made it
        // castable for {0}.
        let Some(cost) = state.face_cost(*target_id, registry).cloned() else { return };
        let Some(name) = state.get_object(*target_id).map(|o| o.name.clone()) else { return };
        state.until_end_of_turn.push(crate::state::TemporaryEffect::GrantFlashback { target: *target_id, cost });
        state.log(crate::state::LogLevel::Event,
            format!("Snapcaster Mage grants flashback to {name}"));
    }
}
