use crate::actions::Target;
use crate::cards::{AttackInfo, ActivatedAbilityDef, CardBehavior, CardData, CardRegistry, TriggerKind, TriggeredAbilityDef};
use crate::ids::{ObjectId, PlayerId};
use crate::state::GameState;
use crate::types::{ManaCost, ManaSymbol, CardType, Zone};

/// Trepanation Blade — {3} Artifact — Equipment.
/// Whenever equipped creature attacks, defending player reveals cards from the top
/// of their library until they reveal a land card. The creature gets +1/+0 until end
/// of turn for each card revealed this way. That player puts the revealed cards into
/// their graveyard.
/// Equip {2}.
pub struct TrepanationBlade;

impl CardBehavior for TrepanationBlade {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Trepanation Blade".into(),
            cost: Some(ManaCost::new(vec![
                ManaSymbol::Generic(3),
            ])),
            card_types: vec![CardType::Artifact],
            subtypes: vec!["Equipment".into()],
            oracle_text: "Whenever equipped creature attacks, defending player reveals cards from the top of their library until they reveal a land card. The creature gets +1/+0 until end of turn for each card revealed this way. That player puts the revealed cards into their graveyard.\nEquip {2}".into(),
            triggered_abilities: vec![
                TriggeredAbilityDef {
                    kind: TriggerKind::Attacks,
                    description: "reveal until land, equipped creature gets +1/+0 per card revealed, cards to graveyard".into(),
                target_requirement: None,
                },
            ],
            ..Default::default()
        }
    }


    /// CR 702.6a: equip attaches to "target creature you control".
    fn is_valid_target(&self, state: &GameState, caster: PlayerId, target: &Target, registry: &CardRegistry) -> bool {
        crate::cards::helpers::equip_target_is_legal(state, caster, target, registry)
    }

    fn on_attacks(&self, state: &mut GameState, _self_id: ObjectId, attack: AttackInfo, _chosen_targets: &[Target], registry: &CardRegistry) {
        // "Whenever equipped creature attacks, defending player reveals cards
        // from the top of their library until they reveal a land card. The
        // creature gets +1/+0 until end of turn for each card revealed this
        // way. That player puts the revealed cards into their graveyard."
        //
        // The bonus counts cards **revealed**, not cards that reached the
        // graveyard — the card was errata'd from the latter, and the comment
        // here still quoted the printed wording. Nothing in this set can
        // separate the two counts, but the distinction is the card's, so the
        // count is named for what it counts.
        //
        // Ruling: "The land card is counted when calculating the bonus, and it
        // will be put into the graveyard with the other revealed cards" — so
        // the land is revealed, counted, and put there before the loop stops.
        //
        // Both halves are about the attack that happened, so they read the
        // snapshot rather than the Blade's current `attached_to`. Killing the
        // equipped creature in response used to cancel the reveal as well as the
        // buff, and re-equipping the Blade before the trigger resolved moved
        // the buff onto a creature that never attacked.
        let creature_id = attack.attacker;
        let defending_player = attack.defending_player;

        // Reveal cards from defending player's library until a land is revealed.
        let mut cards_revealed = 0;
        let mut names: Vec<String> = Vec::new();
        loop {
            let card_id = {
                let player = state.get_player(defending_player);
                if player.library_order.is_empty() {
                    break;
                }
                player.library_order[0]
            };

            // Check if this card is a land via the registry (object card_types
            // may be empty for non-token cards).
            // A card in a library has its printed types (CR 400.7), which
            // `has_card_type` reads without building the whole card.
            let is_land = state.has_card_type(card_id, CardType::Land, registry);

            // "That player puts the revealed cards into their graveyard": no
            // mill (CR 701.17a), but `mill_one` is what makes the move.
            names.push(state.get_object(card_id).map(|o| o.name.clone()).unwrap_or_default());
            crate::engine::mill_one(state, card_id, registry);
            cards_revealed += 1;

            if is_land {
                break; // Stop after revealing a land.
            }
        }

        if cards_revealed > 0 {
            state.log(crate::state::LogLevel::Event,
                format!("Trepanation Blade: p{} revealed {} card{}, now in their graveyard: {}", defending_player.0, cards_revealed,
                    if cards_revealed == 1 { "" } else { "s" }, crate::engine::card_list(&names)));

            // The buff needs a creature to land on: skipped if the attacker
            // died, and it goes on the creature that attacked even if the
            // Blade has since moved elsewhere. Not on a creature that died and
            // came back: that one did not attack (CR 400.7).
            if state.get_object(creature_id).is_some_and(|o| o.zone == Zone::Battlefield)
                && state.add_until_end_of_turn(crate::state::TemporaryEffect::ModifyPT {
                    target: creature_id,
                    power_mod: cards_revealed,
                    toughness_mod: 0,
                })
            {
                state.log(crate::state::LogLevel::Event,
                    format!("Trepanation Blade: equipped creature gets +{cards_revealed}/+0"));
            }
        }
    }

    fn activated_abilities(&self, state: &GameState, object_id: ObjectId, registry: &CardRegistry) -> Vec<ActivatedAbilityDef> {
        crate::cards::helpers::equip_for_generic(state, object_id, registry, 2)
    }

    fn resolve_activated_ability(&self, state: &mut GameState, object_id: ObjectId, _ability_index: usize, targets: &[Target], registry: &CardRegistry) {
        crate::cards::helpers::resolve_equip(state, object_id, targets, registry);
    }
}
