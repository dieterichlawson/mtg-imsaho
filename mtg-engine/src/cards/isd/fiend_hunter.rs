use crate::cards::{CardBehavior, CardData, CardRegistry, TriggerKind, TriggeredAbilityDef};
use crate::ids::ObjectId;
use crate::state::{GameState, PendingEffect};
use crate::types::{ManaCost, ManaSymbol, Color, CardType, Zone};
use crate::actions::Target;

/// Fiend Hunter — {1}{W}{W} 1/3 Human Cleric.
/// When Fiend Hunter enters the battlefield, you may exile another target creature.
/// When Fiend Hunter leaves the battlefield, return the exiled card to the battlefield
/// under its owner's control.
pub struct FiendHunter;

impl CardBehavior for FiendHunter {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Fiend Hunter".into(),
            cost: Some(ManaCost::new(vec![
                ManaSymbol::Generic(1),
                ManaSymbol::Colored(Color::White),
                ManaSymbol::Colored(Color::White),
            ])),
            card_types: vec![CardType::Creature],
            subtypes: vec!["Human".into(), "Cleric".into()],
            power: Some(1),
            toughness: Some(3),
            oracle_text: "When this creature enters, you may exile another target creature.\nWhen this creature leaves the battlefield, return the exiled card to the battlefield under its owner's control.".into(),
            triggered_abilities: vec![
                TriggeredAbilityDef {
                    kind: TriggerKind::EntersBattlefield,
                    description: "you may exile another target creature".into(),
                    // CR 603.3d: declaring the requirement makes the engine
                    // lock the target as the trigger goes on the stack.
                    target_requirement: Some(crate::cards::TargetRequirement::CreatureWithFilter(
                        crate::cards::TargetFilter::Another,
                    )),
                },
                TriggeredAbilityDef {
                    kind: TriggerKind::LeavesBattlefield,
                    description: "return exiled card to the battlefield".into(),
                target_requirement: None,
                },
            ],
            ..Default::default()
        }
    }

    fn has_etb_handler(&self) -> bool { true }

    fn on_enter_battlefield(&self, state: &mut GameState, object_id: ObjectId, chosen_targets: &[Target], registry: &CardRegistry) {
        let controller = crate::cards::helpers::ability_controller(state, object_id);
        // CR 603.3d: the target was chosen when the trigger went on the
        // stack; legality was re-checked before resolution. Only the "you
        // may" decision remains — offer exactly the locked target (or
        // decline), never a fresh pick from the current battlefield.
        let Some(target) = chosen_targets.first().cloned() else { return };
        crate::cards::helpers::present_optional_target_choice(
            state, object_id, controller, vec![target],
            PendingEffect::CardEffect { source_id: object_id, key: String::new() },
            "Fiend Hunter: you may exile the targeted creature",
            registry,
        );
    }

    fn on_leave_battlefield(&self, state: &mut GameState, object_id: ObjectId, registry: &CardRegistry) {
        // "The exiled card" is the one this Hunter exiled (CR 607.2a), which
        // is what was known of it as it left (CR 608.2h): a token copy has
        // ceased to exist by now (CR 111.7), and a card brought back with
        // this on the stack is a new Hunter (CR 400.7), which has exiled
        // nothing or something else.
        let exiled_id = state.departed_source(object_id)
            .and_then(|hunter| hunter.card_state.get("exiled_creature").copied());
        if let Some(target_id) = exiled_id {
            if state.get_object(target_id).is_some_and(|o| o.zone == Zone::Exile) {
                let returned_name = state.obj_name(target_id);
                // CR 110.2: the creature returns under its OWNER's control, and that has
                // to be true when EnteredBattlefield fires — not corrected afterwards.
                let Some(owner) = state.get_object(target_id).map(|o| o.owner) else { return };
                state.move_object_under_control(target_id, Zone::Battlefield, owner, registry);
                state.log(crate::state::LogLevel::Event, format!("{returned_name} returned to the battlefield"));
            }
        }
    }

    /// "When this creature enters, exile another target creature." The exiled
    /// creature's id is remembered on this permanent so the leaves-the-
    /// battlefield trigger can return it — the key is this card's own
    /// convention, so the bookkeeping belongs here.
    fn resolve_card_effect(&self, state: &mut GameState, source_id: ObjectId, _key: &str, target: &Target, registry: &CardRegistry) {
        let Target::Object(id) = target else { return };
        // `move_object` logs the exile; a line of the card's own told it a
        // second time in other words (#738).
        state.move_object(*id, Zone::Exile, registry);
        // Kept on the Hunter this ability came from. One gone before it
        // resolved may have its leaves trigger on the stack still, when both
        // went there together and its controller put that one below (CR
        // 603.3b), and "the exiled card" is then this one (607.2a); had it
        // resolved already, the creature stays exiled (the card's ruling).
        // One back since is a new object, whose own leaving returns nothing
        // (400.7).
        let kept = if crate::cards::helpers::still_on_battlefield(state, source_id) {
            state.get_object_mut(source_id).map(|hunter| &mut hunter.card_state)
        } else {
            state.departed_source_mut(source_id).map(|hunter| &mut hunter.card_state)
        };
        if let Some(kept) = kept {
            kept.insert("exiled_creature".into(), *id);
        }
    }
}
