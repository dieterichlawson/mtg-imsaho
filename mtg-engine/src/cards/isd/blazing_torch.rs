use crate::actions::Target;
use crate::cards::{ActivatedAbilityDef, CardBehavior, CardData, CardRegistry, SacrificeCost, TargetRequirement};
use crate::events::DamageTarget;
use crate::ids::{ObjectId, PlayerId};
use crate::state::GameState;
use crate::types::{ManaCost, ManaSymbol, CardType, ContinuousEffect, CreatureFilter, EffectScope, Zone};

/// Blazing Torch — {1} Artifact — Equipment.
/// Equipped creature can't be blocked by Vampires or Zombies.
/// Equipped creature has "{T}, Sacrifice Blazing Torch: Blazing Torch deals 2 damage
/// to any target."
/// Equip {1}.
pub struct BlazingTorch;

impl CardBehavior for BlazingTorch {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Blazing Torch".into(),
            cost: Some(ManaCost::new(vec![
                ManaSymbol::Generic(1),
            ])),
            card_types: vec![CardType::Artifact],
            subtypes: vec!["Equipment".into()],
            oracle_text: "Equipped creature can't be blocked by Vampires or Zombies.\nEquipped creature has \"{T}, Sacrifice Blazing Torch: Blazing Torch deals 2 damage to any target.\"\nEquip {1} ({1}: Attach to target creature you control. Equip only as a sorcery.)".into(),
            continuous_effects: vec![
                ContinuousEffect::CanOnlyBeBlockedBy {
                    allowed_blockers: CreatureFilter::Not(Box::new(CreatureFilter::Or(vec![
                        CreatureFilter::HasSubtype("Vampire".into()),
                        CreatureFilter::HasSubtype("Zombie".into()),
                    ]))),
                    scope: EffectScope::Attached,
                },
            ],
            ..Default::default()
        }
    }


    fn is_valid_target(&self, state: &GameState, _caster: PlayerId, target: &Target, _registry: &CardRegistry) -> bool {
        match target {
            Target::Object(id) => state.get_object(*id)
                .is_some_and(|o| o.zone == Zone::Battlefield),
            Target::Player(pid) => !state.get_player(*pid).lost,
            // CR 608.2b: a target that stopped being legal is skipped.
            Target::Illegal => false,
        }
    }

    fn activated_abilities(&self, state: &GameState, object_id: ObjectId, registry: &CardRegistry) -> Vec<ActivatedAbilityDef> {
        if state.get_object(object_id).is_none_or(|o| o.zone != Zone::Battlefield) {
            return vec![];
        }

        // Asked about the Torch itself: its own equip ability. The helper
        // returns nothing when asked about a creature, which is how the two
        // cases below stay apart.
        let equip = crate::cards::helpers::equip_for_generic(state, object_id, registry, 1);
        if !equip.is_empty() {
            return equip;
        }
        // The equipped creature's ability, whose cost sacrifices the Torch:
        // only a player who controls a Torch on it can pay that (CR 701.21a).
        if attached_torch(state, object_id, registry).is_none() {
            return vec![];
        }

        // Asked about the creature the Torch is attached to: the ability the
        // Torch grants it.
        vec![ActivatedAbilityDef {
            ability_index: 1,
            description: "{T}, Sacrifice Blazing Torch: Deal 2 damage to any target".into(),
            cost: ManaCost::free(),
            requires_tap: true,
            // The Torch is not the object the ability is activated on, so
            // `SacrificeCost` cannot say it; `pay_activation_cost` does.
            sacrifice_cost: SacrificeCost::None,
            target_requirement: Some(TargetRequirement::AnyTarget),
            once_per_turn: false,
            sorcery_speed_only: false,
            counter_cost: None,
            tap_cost: None,
        }]
    }

    /// "{T}, Sacrifice Blazing Torch:" — the sacrifice is a cost, so it is paid
    /// on activation (CR 601.2h via 602.2b) and an opponent responding to the
    /// ability already sees the Torch in the graveyard.
    fn pay_activation_cost(&self, state: &mut GameState, object_id: ObjectId, ability_index: usize, _targets: &[Target], registry: &CardRegistry) {
        if ability_index == 1 {
            if let Some(torch) = attached_torch(state, object_id, registry) {
                // Which Torch paid goes on the stack with the ability, as a
                // sacrificed creature does: it is the one that deals the
                // damage (CR 201.5a).
                state.last_activated_sacrifice = Some(torch);
                // The ability is the equipped creature's (#763).
                crate::destruction::sacrifice_for_ability(state, torch, object_id, registry);
            }
        }
    }

    fn resolve_activated_ability(&self, state: &mut GameState, object_id: ObjectId, ability_index: usize, targets: &[Target], registry: &CardRegistry) {
        if ability_index == 0 {
            // Equip: attach to target creature.
            crate::cards::helpers::resolve_equip(state, object_id, targets, registry);
        } else if ability_index == 1 {
            // Per ruling: "The source of the damage is Blazing Torch, not the
            // equipped creature." It is the Torch that paid for this ability
            // and no other (CR 201.5a). Any Torch once attached to the
            // creature used to do, the lowest id first, so the second Torch a
            // creature threw had the first deal its damage. An ability on the
            // stack of a game saved then does not say which Torch paid, and
            // is still a Torch's.
            let damage_source = state.last_activated_sacrifice
                .or_else(|| thrown_torch(state, object_id, registry))
                .unwrap_or(object_id);

            if let Some(target) = targets.first() {
                let damage_target = match target {
                    Target::Object(target_id) => DamageTarget::Object(*target_id),
                    Target::Player(player_id) => DamageTarget::Player(*player_id),
                    // CR 608.2b: a target that is no longer legal is not
                    // dealt damage at all.
                    Target::Illegal => return,
                };
                crate::damage::deal_damage(state, damage_source, damage_target, 2,
                    crate::damage::DamageKind::NonCombat, registry);
            }
        }
    }
}

/// A Blazing Torch attached to `creature_id` that the creature's controller
/// controls: one they can sacrifice to activate the ability it grants.
fn attached_torch(state: &GameState, creature_id: ObjectId, registry: &CardRegistry) -> Option<ObjectId> {
    let torch_card_id = registry.get_id_by_name("Blazing Torch")?;
    let controller = state.get_object(creature_id)?.controller;
    state.all_objects_in_zone(Zone::Battlefield).into_iter()
        .find(|o| o.attached_to == Some(creature_id)
            && o.card_id == torch_card_id
            && o.controller == controller)
        .map(|o| o.id)
}

/// The Blazing Torch last attached to `creature_id`, for an ability that does
/// not say which one paid for it.
fn thrown_torch(state: &GameState, creature_id: ObjectId, registry: &CardRegistry) -> Option<ObjectId> {
    let torch_card_id = registry.get_id_by_name("Blazing Torch")?;
    state.objects_in_id_order().into_iter()
        .find(|o| o.card_id == torch_card_id
            && o.card_state.get("last_attached_to") == Some(&creature_id))
        .map(|o| o.id)
}
