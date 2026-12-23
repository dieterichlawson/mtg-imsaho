use crate::cards::{AttackInfo, CardBehavior, CardData, CardRegistry, TriggerKind, TriggeredAbilityDef};
use crate::ids::ObjectId;
use crate::state::GameState;
use crate::types::{ManaCost, ManaSymbol, Color, CardType, Supertype, Keyword};
use crate::actions::Target;

/// Geist of Saint Traft {1}{W}{U} 2/2 Legendary Spirit Cleric with Hexproof.
/// Whenever Geist of Saint Traft attacks, create a 4/4 white Angel creature token
/// with flying that's tapped and attacking. Exile that token at end of combat.
pub struct GeistOfSaintTraft;

impl CardBehavior for GeistOfSaintTraft {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Geist of Saint Traft".into(),
            cost: Some(ManaCost::new(vec![
                ManaSymbol::Generic(1),
                ManaSymbol::Colored(Color::White),
                ManaSymbol::Colored(Color::Blue),
            ])),
            card_types: vec![CardType::Creature],
            supertypes: vec![Supertype::Legendary],
            subtypes: vec!["Spirit".into(), "Cleric".into()],
            power: Some(2),
            toughness: Some(2),
            oracle_text: "Hexproof (This creature can't be the target of spells or abilities your opponents control.)\nWhenever Geist of Saint Traft attacks, create a 4/4 white Angel creature token with flying that's tapped and attacking. Exile that token at end of combat.".into(),
            keywords: vec![Keyword::Hexproof],
            triggered_abilities: vec![
                TriggeredAbilityDef {
                    kind: TriggerKind::Attacks,
                    description: "create a 4/4 Angel token tapped and attacking".into(),
                    target_requirement: None,
                },
            ],
            ..Default::default()
        }
    }

    fn on_attacks(&self, state: &mut GameState, self_id: ObjectId, _attack: AttackInfo, _chosen_targets: &[Target], registry: &CardRegistry) {
        let controller = crate::cards::helpers::ability_controller(state, self_id);
        let Some(source_card_id) = state.asking_card(self_id) else { return };

        // "Create a 4/4 white Angel creature token with flying that's tapped
        // and attacking" — CR 508.4b, and this card's 2020-08-07 ruling: "You
        // choose which player or planeswalker the Angel token is attacking.
        // It doesn't have to be attacking the same player or planeswalker
        // that Geist of Saint Traft is attacking." The engine asks when there
        // is a real choice (another opponent, or a planeswalker an opponent
        // controls) and sends the Angel at the only opponent silently when
        // there is not.
        //
        // "Exile that token at end of combat" is a delayed triggered ability
        // (CR 603.7), drained onto the stack by triggers::collect_triggers on
        // StepStarted { EndCombat }, giving players priority to respond
        // before it resolves.
        state.create_tokens_entering(
            crate::state::TokensEnter::Attacking {
                source: self_id,
                exiled: Some((source_card_id, "exile the Angel token".into())),
            },
            1,
            "",
            controller,
            4, 4,
            vec![Color::White],
            vec![CardType::Creature],
            vec![Keyword::Flying],
            vec!["Angel".into()],
            registry,
        );

        // The Angel itself is counted by the helper that made it (issue
        // #329); what only this card knows is that it arrives in combat.
        state.log(crate::state::LogLevel::Event,
            "Geist of Saint Traft: its Angel enters tapped and attacking".into());
    }
}
