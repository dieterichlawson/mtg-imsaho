use crate::actions::Target;
use crate::cards::{ActivatedAbilityDef, CardBehavior, CardData, CardRegistry, SacrificeCost};
use crate::ids::ObjectId;
use crate::state::GameState;
use crate::types::{ManaCost, ManaSymbol, Color, CardType, Keyword, Zone};

/// Mirror-Mad Phantasm — {3}{U}{U} 5/1 Spirit. Flying.
/// {1}{U}: This creature's owner shuffles it into their library. If that
/// player does, they reveal cards from the top of that library until a card
/// named Mirror-Mad Phantasm is revealed. The player puts that card onto the
/// battlefield and all other cards revealed this way into their graveyard.
///
/// Two words in that text carry the whole card. **Owner**, not controller:
/// the ability can be activated by whoever controls the Phantasm, but it is
/// the owner's library that is shuffled and revealed, and the owner who ends
/// up with it (Scryfall, 2011-09-22: "You can only activate the ability if you
/// control Mirror-Mad Phantasm, even if you don't own it"). And **card**, not
/// permanent: a token copy is not a card (CR 108.2b), so it is never what the
/// reveal stops on — the same ruling says a library with no *card* named
/// Mirror-Mad Phantasm in it is put into the graveyard entirely.
///
/// This comment used to quote a pre-errata wording and describe the
/// implementation as "Simplified", which it is not.
pub struct MirrorMadPhantasm;

impl CardBehavior for MirrorMadPhantasm {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Mirror-Mad Phantasm".into(),
            cost: Some(ManaCost::new(vec![
                ManaSymbol::Generic(3),
                ManaSymbol::Colored(Color::Blue),
                ManaSymbol::Colored(Color::Blue),
            ])),
            card_types: vec![CardType::Creature],
            subtypes: vec!["Spirit".into()],
            power: Some(5),
            toughness: Some(1),
            oracle_text: "Flying\n{1}{U}: This creature's owner shuffles it into their library. If that player does, they reveal cards from the top of that library until a card named Mirror-Mad Phantasm is revealed. The player puts that card onto the battlefield and all other cards revealed this way into their graveyard.".into(),
            keywords: vec![Keyword::Flying],
            ..Default::default()
        }
    }

    fn activated_abilities(&self, state: &GameState, object_id: ObjectId, _registry: &CardRegistry) -> Vec<ActivatedAbilityDef> {
        match state.get_object(object_id) {
            Some(o) if o.zone == Zone::Battlefield => {}
            _ => return vec![],
        }

        vec![ActivatedAbilityDef {
            ability_index: 0,
            description: "{1}{U}: Shuffle into library, reveal until Mirror-Mad Phantasm, the rest to the graveyard".into(),
            cost: ManaCost::new(vec![
                ManaSymbol::Generic(1),
                ManaSymbol::Colored(Color::Blue),
            ]),
            requires_tap: false,
            sacrifice_cost: SacrificeCost::None,
            target_requirement: None,
            once_per_turn: false,
            sorcery_speed_only: false,
            counter_cost: None,
            tap_cost: None,
        }]
    }

    fn resolve_activated_ability(&self, state: &mut GameState, object_id: ObjectId, _ability_index: usize, _targets: &[Target], registry: &CardRegistry) {
        // The owner of the Phantasm, or of the token it was.
        let Some(owner) = state.as_last_known(object_id).map(|o| o.owner) else { return };
        // A Phantasm that has left the battlefield is not shuffled in, but
        // the library is shuffled all the same (CR 701.24c). Its owner did
        // not do what "if that player does" asks about, so nothing is
        // revealed.
        let there = crate::cards::helpers::still_on_battlefield(state, object_id);
        if there {
            state.put_into_library(object_id, crate::state::LibraryPosition::Bottom, registry);
        }
        crate::cards::helpers::shuffle_library(state, owner);
        if !there {
            state.log(crate::state::LogLevel::Event,
                format!("Mirror-Mad Phantasm is gone: p{}'s library is shuffled without it", owner.0));
            return;
        }

        state.log(crate::state::LogLevel::Event,
            "Mirror-Mad Phantasm shuffled into library".into());

        let mut milled = Vec::new();
        let mut tokens = Vec::new();
        let mut found = None;
        loop {
            let top = state.get_player_mut(owner).reveal_top_card();
            match top {
                Some(card_id) => {
                    let name = state.get_object(card_id).map(|o| o.name.clone()).unwrap_or_default();
                    // "until **a card** named Mirror-Mad Phantasm is revealed"
                    // — CR 108.2b, a token is not a card. A token copy shuffled
                    // in is still sitting in the library here, because
                    // state-based actions do not run mid-resolution (CR
                    // 704.3), so without this the reveal would stop on it and
                    // put it back onto the battlefield.
                    if name == "Mirror-Mad Phantasm" && state.is_card(card_id) {
                        found = Some(card_id);
                        break;
                    }
                    if state.is_card(card_id) { milled.push(card_id) } else { tokens.push(card_id) }
                }
                None => break,
            }
        }
        // "All other **cards** revealed this way": and a token could not go
        // to a graveyard from here in any case. It stays in the library
        // (CR 111.8) until it ceases to exist.
        state.get_player_mut(owner).library_order.splice(0..0, tokens);

        // Named, as milled cards are (#1001): the graveyard is public.
        let names: Vec<String> = milled.iter()
            .map(|&id| state.get_object(id).map(|o| o.name.clone()).unwrap_or_default())
            .collect();
        let named = if names.is_empty() { String::new() } else { format!(": {}", crate::engine::card_list(&names)) };
        for card_id in &milled {
            state.move_object(*card_id, Zone::Graveyard, registry);
        }

        if let Some(phantasm_id) = found {
            state.move_object(phantasm_id, Zone::Battlefield, registry);
            if let Some(obj) = state.get_object_mut(phantasm_id) {
                obj.controller = owner;
            }
            state.log(crate::state::LogLevel::Event,
                format!("Mirror-Mad Phantasm: found, enters the battlefield; the {} cards revealed before it are in the graveyard{named}", milled.len()));
        } else {
            state.log(crate::state::LogLevel::Event,
                format!("Mirror-Mad Phantasm: not found; the {} cards revealed, the entire library, are in the graveyard{named}", milled.len()));
        }
    }
}
