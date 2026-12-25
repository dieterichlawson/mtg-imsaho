use crate::actions::Target;
use crate::cards::{ActivatedAbilityDef, CardBehavior, CardData, CardRegistry, SacrificeCost};
use crate::ids::ObjectId;
use crate::state::GameState;
use crate::types::{ManaCost, ManaSymbol, Color, CardType, Zone};

/// Back from the Brink — {4}{U}{U} Enchantment.
/// Exile a creature card from your graveyard and pay its mana cost:
/// Create a token that's a copy of that card. Activate only as a sorcery.
///
/// Implementation: generates one activated ability per distinct creature card
/// (by name) in the controller's graveyard. Each ability's mana cost matches the creature's
/// mana cost, and the `ability_index` encodes the creature's `ObjectId` so that
/// `pay_activation_cost` can identify which creature to exile.
pub struct BackFromTheBrink;

impl CardBehavior for BackFromTheBrink {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Back from the Brink".into(),
            cost: Some(ManaCost::new(vec![
                ManaSymbol::Generic(4),
                ManaSymbol::Colored(Color::Blue),
                ManaSymbol::Colored(Color::Blue),
            ])),
            card_types: vec![CardType::Enchantment],
            oracle_text: "Exile a creature card from your graveyard and pay its mana cost: Create a token that's a copy of that card. Activate only as a sorcery.".into(),
            ..Default::default()
        }
    }

    fn activated_abilities(&self, state: &GameState, object_id: ObjectId, registry: &CardRegistry) -> Vec<ActivatedAbilityDef> {
        let Some(obj) = state.get_object(object_id) else { return vec![]; };
        if obj.zone != Zone::Battlefield {
            return vec![];
        }
        let controller = obj.controller;

        // Generate one ability per distinct creature card in the controller's
        // graveyard. Two cards of one name are the same choice: same mana
        // cost, same copiable values, so the same token (CR 707.2). One row
        // per *object* offered N byte-identical rows for N copies — a menu no
        // surface could tell apart, an `--check-invariants` abort on any
        // non-singleton deck, and a random seat that weighted this ability N
        // times over everything else (issue #631).
        //
        // The names seen are a list, not a `HashSet`: a graveyard is a few
        // dozen cards at most, and a hash set's keys are random, which a
        // proof of this card has to take as any keys at all.
        //
        // In the graveyard's order, by a loop rather than filters collected
        // (Bitterheart Witch's search says why), each list starting empty: a
        // list allocated at the graveyard's length is one of a size a proof
        // leaves open.
        let mut seen: Vec<&str> = Vec::new();
        let mut creatures: Vec<(&crate::state::GameObject, &ManaCost)> = Vec::new();
        for o in state.objects_in_zone(Zone::Graveyard, controller) {
            // "exile a creature **card**" — CR 108.2b: a token in a graveyard
            // is not a card, and is only there until the next SBA check.
            //
            // `&&` binds tighter than `||`, so the second half of this used
            // to read `... || face_data says Creature` with no `is_card`
            // guard at all — saying the opposite of the comment above it.
            // It was also redundant: `is_creature` already consults the
            // active face's card types.
            if !(state.is_card(o.id) && state.is_creature(o.id, registry)) || seen.contains(&o.name.as_str()) {
                continue;
            }
            // "An ability can also have an unpayable cost if its cost is based
            // on the mana cost of an object with no mana cost" (CR 118.6):
            // such a card can't be exiled for it. It was, for nothing.
            let Some(cost) = state.face_cost(o.id, registry) else { continue };
            seen.push(&o.name);
            creatures.push((o, cost));
        }

        creatures.into_iter().map(|(creature, cost)| {
            // X is 0 in a mana cost paid other than by casting the spell, and
            // there is no announcement (CR 107.3h) — without this the engine
            // saw {X} in the ability's cost and put the player through the
            // X-funding prompt, letting them dump mana into a value that can
            // only be 0.
            let mana_cost = cost.without_x();

            // Use the creature's ObjectId as the ability_index so we can
            // identify which creature to exile when the cost is paid.
            let ability_index = usize::try_from(creature.id.0).unwrap_or(usize::MAX);

            ActivatedAbilityDef {
                ability_index,
                description: format!(
                    "Exile {} from graveyard, pay its mana cost, create a token copy",
                    creature.name
                ),
                cost: mana_cost,
                requires_tap: false,
                sacrifice_cost: SacrificeCost::None,
                target_requirement: None,
                once_per_turn: false,
                sorcery_speed_only: true,
                counter_cost: None,
                tap_cost: None,
            }
        }).collect()
    }

    /// "Exile a creature card from your graveyard and pay its mana cost:" —
    /// everything before the colon is cost (CR 602.1a), so the exile happens on
    /// activation, before the ability goes on the stack.
    fn pay_activation_cost(&self, state: &mut GameState, object_id: ObjectId, ability_index: usize, _targets: &[Target], registry: &CardRegistry) {
        let controller = match state.get_object(object_id) {
            Some(o) => o.controller,
            None => return,
        };

        let creature_id = ObjectId(ability_index as u64);

        let valid = state.get_object(creature_id)
            .is_some_and(|o| o.zone == Zone::Graveyard && o.owner == controller);
        if !valid {
            return;
        }

        crate::cards::helpers::exile_from_graveyard_for_ability(state, creature_id, object_id, registry);
    }

    fn resolve_activated_ability(&self, state: &mut GameState, object_id: ObjectId, ability_index: usize, _targets: &[Target], registry: &CardRegistry) {
        // CR 602.2a: an activated ability's controller is the player who
        // activated it, which the engine records (outside a resolving ability,
        // the source's last known controller). Reading `o.controller` here gave the
        // *current* controller, so an opponent taking the permanent in
        // response to the ability collected the effect — and `None => return`
        // threw the whole effect away if the source had left, against
        // CR 113.7a.
        let controller = crate::cards::helpers::ability_controller(state, object_id);

        let creature_id = ObjectId(ability_index as u64);
        let name = state.get_object(creature_id).map(|o| o.name.clone()).unwrap_or_default();

        let token = state.create_token_copy(creature_id, controller, registry);

        // The exile was the cost, logged when it was paid (#760); this line
        // says only what the effect did. A copy of an Evil Twin card is not
        // created until its creator has chosen what it enters as (#1068),
        // and the line that it is choosing has been logged instead.
        if state.get_object(token).is_some() {
            state.log(crate::state::LogLevel::Event,
                format!("Back from the Brink: created a token copy of {name}"));
        }
    }
}
