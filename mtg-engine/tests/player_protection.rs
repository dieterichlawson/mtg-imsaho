//! Protection from a color, on a player.
//!
//! Hexproof and protection are different restrictions and the engine only had
//! the first. Hexproof stops a player being targeted by their opponents;
//! protection stops them being targeted by a spell or a source of the color,
//! whoever's it is (CR 702.16b), and being *enchanted* by an Aura of that
//! color (CR 702.16c). So a player can be a legal target for "attached to
//! target player" of a black creature and still not be somewhere a red Curse
//! can go — and CR 303.4h says an Aura that would enter attached to something
//! it can't legally enchant doesn't enter at all.
//!
//! Innistrad has no card that grants a player protection, so the test
//! registers one alongside the real set. `CardBehavior` is the extension
//! point; the rule lives in `GameState`, not in the card.

mod common;
#[path = "common/every.rs"]
mod every;

use common::*;
use every::every;
use mtg_engine::actions::Target;
use mtg_engine::cards::{CardBehavior, CardData, CardRegistry};
use mtg_engine::ids::CardId;
use mtg_engine::state::GameState;
use mtg_engine::types::*;

/// "You have protection from red." Stands in for a Leyline of Sanctity-style
/// effect; the set has none.
struct WardOfRed;

impl CardBehavior for WardOfRed {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Ward of Red".into(),
            cost: Some(ManaCost::new(vec![ManaSymbol::Generic(2)])),
            card_types: vec![CardType::Enchantment],
            supertypes: vec![],
            subtypes: vec![],
            power: None,
            toughness: None,
            oracle_text: "You have protection from red.".into(),
            ..Default::default()
        }
    }

    fn grants_player_protection_from(&self) -> Vec<Color> {
        vec![Color::Red]
    }
}

/// The full set plus the ward. Named apart from `common::registry` rather than
/// shadowing it, so a reader can see at a glance which one a test is using.
fn registry_with_ward() -> (CardRegistry, CardId) {
    let mut reg = CardRegistry::with_all_cards();
    let ward = reg.register(Box::new(WardOfRed));
    (reg, ward)
}

fn give_ward(state: &mut GameState, ward: CardId, player: PlayerId) -> ObjectId {
    let id = state.create_object(ward, player, Zone::Battlefield, None, None);
    state.get_object_mut(id).unwrap().name = "Ward of Red".into();
    id
}

/// Put a named Curse card into a player's library.
fn curse_in_library(state: &mut GameState, reg: &CardRegistry, name: &str, player: PlayerId) -> ObjectId {
    let id = state.create_object(reg.get_id_by_name(name).unwrap(), player, Zone::Library, None, None);
    state.get_object_mut(id).unwrap().name = name.into();
    state.get_player_mut(player).library_order.push(id);
    id
}

#[test]
fn a_player_with_protection_cannot_be_enchanted_by_that_color() {
    let (reg, ward) = registry_with_ward();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    give_ward(&mut state, ward, P1);

    let red_curse = curse_in_library(&mut state, &reg, "Curse of the Pierced Heart", P0);
    let black_curse = curse_in_library(&mut state, &reg, "Curse of Death's Hold", P0);

    assert!(state.player_has_protection_from(P1, Color::Red, &reg));
    assert!(!state.player_has_protection_from(P1, Color::Black, &reg));
    assert!(!state.player_has_protection_from(P0, Color::Red, &reg),
        "the ward protects only its controller");

    assert!(!state.player_can_be_enchanted_by(red_curse, P1, &reg),
        "a red Curse can't enchant a player with protection from red (CR 702.16c)");
    assert!(state.player_can_be_enchanted_by(black_curse, P1, &reg),
        "a black Curse is unaffected");
    assert!(state.player_can_be_enchanted_by(red_curse, P0, &reg),
        "and the unprotected player is fine either way");
}

/// A red Curse can't be put onto the battlefield attached to a player with
/// protection from red (CR 303.4h), so it stays in the library.
///
/// This used to be tested as a *choice filter*: the player was picked after the
/// search, so the list could be narrowed to players the found Curse could
/// enchant. That is not the order the card plays in. "Put it onto the
/// battlefield attached to **target player**" is targeted, so the player is
/// chosen when the trigger goes on the stack (CR 603.3d) — before anyone knows
/// which Curse the search will find. The legality check is the one the ruling
/// describes, applied on resolution: "The Curse must be legally able to enchant
/// the player. For example, if the player has protection from red, you couldn't
/// put a red Curse onto the battlefield this way."
#[test]
fn bitterheart_witch_cannot_attach_a_red_curse_to_a_player_protected_from_red() {
    let (reg, ward) = registry_with_ward();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    give_ward(&mut state, ward, P1);
    let curse = curse_in_library(&mut state, &reg, "Curse of the Pierced Heart", P0);

    let witch = named_permanent(&mut state, &reg, "Bitterheart Witch", P0);
    mtg_engine::destruction::try_destroy(&mut state, witch, &reg);

    let behavior = reg.get(state.get_object(witch).unwrap().card_id).unwrap();
    behavior.on_dies(&mut state, witch, &[Target::Player(P1)], &reg);
    behavior.on_yes_no_choice(&mut state, witch, true, &reg);

    assert_eq!(state.get_object(curse).unwrap().zone, Zone::Library,
        "a red Curse can't enchant a player with protection from red, so it \
         never enters the battlefield (CR 303.4h)");
    assert_eq!(state.get_object(curse).unwrap().attached_to_player, None);
}

/// A black Curse is unaffected by protection from red — the check is per Curse,
/// not per player.
#[test]
fn bitterheart_witch_attaches_a_curse_of_another_color_to_the_same_player() {
    let (reg, ward) = registry_with_ward();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    give_ward(&mut state, ward, P1);
    let curse = curse_in_library(&mut state, &reg, "Curse of Death's Hold", P0);

    let witch = named_permanent(&mut state, &reg, "Bitterheart Witch", P0);
    mtg_engine::destruction::try_destroy(&mut state, witch, &reg);

    let behavior = reg.get(state.get_object(witch).unwrap().card_id).unwrap();
    behavior.on_dies(&mut state, witch, &[Target::Player(P1)], &reg);
    behavior.on_yes_no_choice(&mut state, witch, true, &reg);
    // CR 701.19b: the search offers the Curse rather than forcing it, so the
    // find is a separate step even with one Curse in the library.
    behavior.resolve_card_effect(&mut state, witch, "", &Target::Object(curse), &reg);

    assert_eq!(state.get_object(curse).unwrap().zone, Zone::Battlefield,
        "protection from red says nothing about a black Curse");
    assert_eq!(state.get_object(curse).unwrap().attached_to_player, Some(P1));
}

/// CR 303.4h is checked when the Curse would enter, not when the player was
/// targeted: the ward can arrive in between.
#[test]
fn a_curse_does_not_enter_attached_to_a_player_it_cannot_enchant() {
    let (reg, ward) = registry_with_ward();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let curse = curse_in_library(&mut state, &reg, "Curse of the Pierced Heart", P0);

    let witch = named_permanent(&mut state, &reg, "Bitterheart Witch", P0);
    mtg_engine::destruction::try_destroy(&mut state, witch, &reg);
    let behavior = reg.get(state.get_object(witch).unwrap().card_id).unwrap();

    // P1 is targeted while unprotected...
    behavior.on_dies(&mut state, witch, &[Target::Player(P1)], &reg);
    // ...and the ward arrives before the trigger resolves.
    give_ward(&mut state, ward, P1);
    behavior.on_yes_no_choice(&mut state, witch, true, &reg);
    behavior.resolve_card_effect(&mut state, witch, "", &Target::Object(curse), &reg);

    assert_eq!(state.get_object(curse).unwrap().zone, Zone::Library,
        "the Curse can't legally enchant P1 by the time it would enter, so it \
         never enters the battlefield");
    assert_eq!(state.get_object(curse).unwrap().attached_to_player, None);
}

/// CR 702.16b: "A permanent or player with protection can't be targeted by
/// spells with the stated quality and can't be targeted by abilities from a
/// source with the stated quality." The engine asked that of a permanent and,
/// of a player, only whether they had hexproof, so a red spell was offered at
/// a player with protection from red.
///
/// Protection that arrives in response makes the target illegal: the spell
/// doesn't resolve (CR 608.2b), and is put into its owner's graveyard with
/// nothing of it done.
#[test]
fn every_spell_aimed_at_a_player_is_stopped_by_protection_from_its_color_and_no_other() {
    let (reg, ward) = registry_with_ward();
    let ready = |name: &str| {
        let mut state = game_at_step(Step::PrecombatMain, P0);
        // Cards to mill, to discard and to sacrifice.
        for p in [P0, P1] {
            stock_library(&mut state, &reg, p, 12);
            spell_in_hand(&mut state, &reg, "Grizzly Bears", p);
            named_permanent(&mut state, &reg, "Grizzly Bears", p);
        }
        let spell = castable_spell(&mut state, &reg, name, P0);
        // For an X.
        add_mana(&mut state, P0, &[(ManaType::Colorless, 3)]);
        (state, spell)
    };
    let at = |state: &GameState, spell, player| offered_target_sets(state, &reg, spell).into_iter()
        .find(|set| set.contains(&Target::Player(player)));
    let mut names: Vec<&str> = reg.all_names();
    names.sort_unstable();
    let aimed: Vec<&str> = names.into_iter()
        .filter(|name| { let (state, spell) = ready(name); at(&state, spell, P1).is_some() }).collect();
    let red = |name: &str| reg.card_data(reg.get_id_by_name(name).unwrap()).unwrap()
        .cost.unwrap().symbols.contains(&ManaSymbol::Colored(Color::Red));
    let reds = aimed.iter().filter(|name| red(name)).count();
    assert!(reds >= 5 && aimed.len() - reds >= 5, "{aimed:?}");

    // What the spell did, or that it did nothing.
    let outcome = |state: &GameState, spell| {
        let o = state.get_object(spell).unwrap();
        let of = |p: PlayerId| (state.get_player(p).life, state.get_player(p).library_order.clone(),
            state.objects_in_zone(Zone::Graveyard, p).len(), state.objects_in_zone(Zone::Hand, p).len());
        (o.zone, o.attached_to_player, of(P0), of(P1))
    };
    every("each card of the pool that is cast at a player, cast by the first player at each player, who has no protection, has protection from red, or is given it in response", |e| {
        let (name, target, protected) = (e.one(&aimed), e.one(&[P0, P1]), e.of(3));
        let (state, spell) = ready(name);
        // "Target opponent" is not the caster.
        let Some(targets) = at(&state, spell, target) else { return };
        let play = |mut state: GameState, response: bool| {
            state = resolve_funding_max(&cast_onto_stack(&state, &reg, spell, targets.clone()), &reg);
            if response { give_ward(&mut state, ward, target); }
            mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);
            outcome(&state, spell)
        };
        let resolved = play(state.clone(), false);
        let (_, _, (life, library, graveyard, hand), them) = outcome(&state, spell);
        let nothing = (Zone::Graveyard, None, (life, library, graveyard + 1, hand - 1), them);
        assert_ne!(resolved, nothing, "{name} does something to a player");
        match protected {
            0 => {}
            1 => {
                let mut state = state;
                give_ward(&mut state, ward, target);
                assert_eq!(at(&state, spell, target).is_none(), red(name), "{name}");
                if !red(name) { assert_eq!(play(state, false), resolved, "{name}"); }
            }
            _ => assert_eq!(play(state, true), if red(name) { nothing } else { resolved }, "{name}"),
        }
    });
}
