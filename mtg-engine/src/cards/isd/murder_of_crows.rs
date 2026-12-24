use crate::cards::{CardBehavior, CardData, CardRegistry, TriggerKind, TriggeredAbilityDef};
use crate::engine::draw_cards;
use crate::ids::{ObjectId, PlayerId};
use crate::state::{AwaitingAction, GameState, ResolutionChoiceKind};
use crate::types::{ManaCost, ManaSymbol, Color, CardType, Keyword};
use crate::actions::Target;

/// Murder of Crows — {3}{U}{U} 4/4 Bird. Flying.
/// Whenever another creature dies, you may draw a card. If you do, discard a card.
pub struct MurderOfCrows;

impl CardBehavior for MurderOfCrows {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Murder of Crows".into(),
            cost: Some(ManaCost::new(vec![
                ManaSymbol::Generic(3),
                ManaSymbol::Colored(Color::Blue),
                ManaSymbol::Colored(Color::Blue),
            ])),
            card_types: vec![CardType::Creature],
            subtypes: vec!["Bird".into()],
            power: Some(4),
            toughness: Some(4),
            oracle_text: "Flying\nWhenever another creature dies, you may draw a card. If you do, discard a card.".into(),
            keywords: vec![Keyword::Flying],
            triggered_abilities: vec![
                TriggeredAbilityDef {
                    kind: TriggerKind::AnyCreatureDies,
                    description: "you may draw a card, then discard a card".into(),
                target_requirement: None,
                },
            ],
            ..Default::default()
        }
    }

    fn on_any_creature_dies(&self, state: &mut GameState, self_id: ObjectId, _dead_id: ObjectId, _dead_controller: PlayerId, _dead_damaged_by: &[ObjectId], _dead_toughness: i32, _dead_is_token: bool, _chosen_targets: &[Target], _registry: &CardRegistry) {
        let controller = crate::cards::helpers::ability_controller(state, self_id);

        // "You may draw a card. If you do, discard a card."
        // Present yes/no choice. If yes, the engine draws and presents discard.
        state.awaiting_action = Some(AwaitingAction::ResolutionChoice {
            player: controller,
            source: self_id,
            choice: ResolutionChoiceKind::YesNo {
                description: "Murder of Crows: draw a card? (you must then discard one)".into(),
                source_card: self_id,
            },
        });
    }

    fn on_yes_no_choice(&self, state: &mut GameState, self_id: ObjectId, yes: bool, registry: &CardRegistry) {
        if !yes {
            return;
        }
        // "You may draw a card. If you do, discard a card."
        let controller = crate::cards::helpers::ability_controller(state, self_id);
        // "If you do" asks whether the player chose to draw, "regardless of
        // what events actually occurred" (CR 118.12), and they may choose to
        // with no card in their library (121.3): whoever said yes discards a
        // card, drawn one or not. Only a hand with nothing in it discards
        // nothing.
        let _drawn = draw_cards(state, controller, 1, registry);
        let hand = state.cards_in_hand(controller);
        if hand.len() == 1 {
            state.discard_card_for(hand[0], "Murder of Crows", registry);
        } else if !hand.is_empty() {
            state.awaiting_action = Some(AwaitingAction::ResolutionChoice {
                player: controller,
                source: self_id,
                choice: ResolutionChoiceKind::ChooseCardFromHand {
                    description: "Murder of Crows: choose a card to discard".into(),
                    player: controller,
                    cards: hand,
                    discard_immediately: true,
                    remaining: 1,
                },
            });
        }
    }
}
