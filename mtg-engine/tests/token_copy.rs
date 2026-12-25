//! `create_token_*` has to carry across everything the token needs.
//!
//! A token is built from scratch rather than from a card, so every
//! characteristic and flag the caller depends on is one the helper must copy
//! or set explicitly — and each one it drops fails silently. The legend rule
//! stops noticing a legendary token; a registry lookup on `CardId(0)` returns
//! `None`, so a copy has no `CardBehavior` and misses every trigger its source
//! has; a caller that taps the id it was handed taps only half the tokens
//! Parallel Lives made.
//!
//! Each of these failed when it was written and passes now; they stay to
//! protect against the flag being dropped again.

mod common;
use common::*;

use mtg_engine::types::*;

/// CR 704.5j keys the legend rule on the object's legendary flag, and a token
/// is not built from a card — so a token copy of a legendary creature used to
/// be non-legendary, and the two coexisted indefinitely.
#[test]
fn a_token_copy_of_a_legendary_creature_is_itself_legendary() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let olivia = named_permanent(&mut state, &reg, "Olivia Voldaren", P0);
    assert!(state.get_object(olivia).unwrap().is_legendary,
        "test precondition: the original is flagged legendary");

    let token = state.create_token_copy(olivia, P0, &reg);

    assert!(state.get_object(token).unwrap().is_legendary,
        "a token copy of Olivia Voldaren must be legendary too, or the legend \
         rule finds no pair and lets both stay (CR 704.5j)");
}

/// Parallel Lives makes two tokens where the effect asked for one. Both are
/// copies, so both need the source's `card_id` — a token left at `CardId(0)`
/// has no registry entry and therefore no `CardBehavior`, losing every trigger,
/// static ability and characteristic-defining P/T its source has.
#[test]
fn every_doubled_token_copy_carries_the_sources_card_id() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    named_permanent(&mut state, &reg, "Parallel Lives", P0);
    // Splinterfright's P/T counts creature cards in the graveyard; give it some
    // so the copies are not 0/0 and swept away before they can be examined.
    for _ in 0..3 {
        named_card_in_graveyard(&mut state, &reg, "Grizzly Bears", P0);
    }

    let splinter = named_permanent(&mut state, &reg, "Splinterfright", P0);
    let source_card_id = state.get_object(splinter).unwrap().card_id;
    state.create_token_copy(splinter, P0, &reg);

    let copies: Vec<_> = state.objects.values()
        .filter(|o| o.is_token && o.name == "Splinterfright")
        .map(|o| (o.id, o.card_id))
        .collect();

    assert!(copies.len() >= 2,
        "test precondition: Parallel Lives should have doubled the copy, got {}",
        copies.len());
    for (id, card_id) in &copies {
        assert_eq!(*card_id, source_card_id,
            "token {id:?} has card_id {card_id:?}, so a registry lookup finds \
             nothing and it behaves like a vanilla token");
    }
}

/// The doubled tokens also have to reach the caller. Army of the Damned makes
/// its thirteen Zombies *tapped* by setting the flag on the id the helper
/// returned — so a helper that returns only the primary leaves half the tokens
/// untapped.
#[test]
fn a_caller_that_mutates_the_returned_tokens_reaches_the_doubled_ones() {
    let reg = registry();
    let mut state = game_at_step(Step::PostcombatMain, P0);

    named_permanent(&mut state, &reg, "Parallel Lives", P0);

    let card_id = reg.get_id_by_name("Army of the Damned").unwrap();
    let army = state.create_object(card_id, P0, Zone::Stack, None, None);
    state.get_object_mut(army).unwrap().name = "Army of the Damned".into();
    reg.get(card_id).unwrap().on_resolve(&mut state, army, &[], &reg);

    let zombies = count_tokens_named_by(&state, "Zombie Token", P0);
    assert!(zombies >= 26,
        "test precondition: 13 tokens doubled is 26, got {zombies}");
    // The name is "Zombie Token" (CR 111.4). A loop filtering on any other string
    // runs over nothing, which is exactly the claim the test exists to make.
    let tokens: Vec<_> = state.objects.values()
        .filter(|o| o.is_token && o.name == "Zombie Token" && o.controller == P0)
        .collect();
    assert_eq!(tokens.len(), zombies, "the loop below has to run over something");
    for z in tokens {
        assert!(z.tapped,
            "token {:?} is untapped: 'create thirteen tapped Zombies' has to \
             mean all of them, doubled ones included", z.id);
    }
}

/// CR 111.4: "If the spell or ability doesn't specify the name of the token,
/// its name is the same as its subtype(s) plus the word 'Token.'" The rule's
/// worked example, Dwarven Reinforcements' Dwarf Berserker, is named
/// `Dwarf Berserker Token`.
///
/// This is a characteristic, not a label. "Creatures with the same name"
/// (Sever the Bloodline) and "cards named" (Nevermore) compare it, and a
/// card that enters as a copy of a token takes it (CR 707.2). Issues #331
/// and #334 quoted an older edition of the rule, whose example named a
/// "Goblin Scout creature token" `Goblin Scout`, and the name lost its
/// "Token"; Evil Twin copying a Spirit token was then a card named
/// `Spirit`. The generated boards of `card_semantics.rs` found it.
#[test]
fn an_unnamed_tokens_name_is_its_subtypes_plus_token() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let spirit = state.create_token_with_subtypes("", P0, 1, 1, vec![Color::White],
        vec![CardType::Creature], vec![Keyword::Flying], vec!["Spirit".into()], &reg)[0];
    assert_eq!(state.get_object(spirit).unwrap().name, "Spirit Token");
    assert_eq!(state.name_of(spirit, &reg), "Spirit Token",
        "the name every same-name comparison reads is the subtype and the word Token (CR 111.4)");

    let berserker = state.create_token_with_subtypes("", P0, 2, 1, vec![Color::Red],
        vec![CardType::Creature], vec![], vec!["Dwarf".into(), "Berserker".into()], &reg)[0];
    assert_eq!(state.name_of(berserker, &reg), "Dwarf Berserker Token",
        "two subtypes and the word Token, the rule's own example");

    // The other half of CR 111.4: an effect that *does* name its token keeps
    // that name, subtypes or not.
    let named = state.create_token_with_subtypes("Ashaya, the Awoken World", P0, 4, 4,
        vec![Color::Green], vec![CardType::Creature], vec![], vec!["Elemental".into()], &reg)[0];
    assert_eq!(state.name_of(named, &reg), "Ashaya, the Awoken World",
        "a name the effect gave is not overwritten by the subtypes");
}

/// CR 707.2: the copiable values are the printed text "as modified by other
/// copy effects", so an Evil Twin clone's "except it has `{U}{B}, {T}:
/// Destroy target creature with the same name`" is part of what a later copy
/// of that clone copies. The whole of that ability hangs off
/// `copied_ability`, and `create_token_copy` used to stamp the token with the
/// copied card and leave it `None` — a Cackling Counterpart token of an Evil Twin
/// clone came out as a plain copy of the creature the Twin had copied, with
/// the ability gone and nothing able to put it back (#554).
#[test]
fn a_token_copy_of_a_clone_keeps_the_ability_the_clone_was_granted() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let bears = named_permanent(&mut state, &reg, "Grizzly Bears", P0);
    let twin = enters_as_copy_of(&mut state, &reg, "Evil Twin", P0, Some(bears));
    assert!(state.get_object(twin).unwrap().copied_ability.is_some(),
        "test precondition: the clone itself has the granted ability");

    let token = state.create_token_copy(twin, P0, &reg);

    assert_eq!(
        state.get_object(token).unwrap().copied_ability,
        state.get_object(twin).unwrap().copied_ability,
        "a token copy of an Evil Twin clone has the clause the clone has \
         (CR 707.2) — it is a copiable value, not something the Twin kept");
    assert_eq!(state.get_object(token).unwrap().name, "Grizzly Bears",
        "and it is still a copy of what the clone copied");
}

/// The other side of the same rule: a token copy of a permanent that is NOT a
/// copy has no ability but the card's.
#[test]
fn a_token_copy_of_an_ordinary_creature_is_granted_nothing() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let bears = named_permanent(&mut state, &reg, "Grizzly Bears", P0);
    let token = state.create_token_copy(bears, P0, &reg);

    assert_eq!(state.get_object(token).unwrap().copied_ability, None,
        "nothing granted this token an ability, so nothing may be looked up as \
         having granted it one");
}

/// A clone that enters as a copy of another clone. The ability survives twice
/// over: its own copy effect gives it, and it is among the copiable values of
/// what it copies (CR 707.9a). What copies one by an effect that gives
/// nothing, Essence of the Wild's, is in `tests/rules_in_force_1.rs`.
#[test]
fn a_clone_of_a_clone_still_has_the_granted_ability() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let bears = named_permanent(&mut state, &reg, "Grizzly Bears", P0);
    let first = enters_as_copy_of(&mut state, &reg, "Evil Twin", P0, Some(bears));
    let second = enters_as_copy_of(&mut state, &reg, "Evil Twin", P0, Some(first));

    assert!(state.get_object(second).unwrap().copied_ability.is_some(),
        "a copy of an Evil Twin clone has the granted ability (CR 707.2)");
}

/// A token on its way off the battlefield is not rewritten into the card it
/// copied.
///
/// CR 400.7 makes a permanent that changes zones a new object printed as its
/// front face, and `move_object` writes that printed name and P/T back from
/// the registry — for a CARD, which has one. A token does not (CR 111.1):
/// what it is, it is on the object.
///
/// The window is short — the next state-based action pass removes it
/// (CR 111.7) — but the death line and every LTB trigger read the object
/// inside it. Written after a mutation sweep of `move_object_inner` found
/// this the one live difference in the guard (#548).
#[test]
fn a_token_copy_leaving_the_battlefield_is_still_what_it_was() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let bears = named_permanent(&mut state, &reg, "Grizzly Bears", P0);
    let twin = enters_as_copy_of(&mut state, &reg, "Evil Twin", P0, Some(bears));
    let token = state.create_token_copy(twin, P0, &reg);

    let before = state.get_object(token).unwrap().clone();
    assert_eq!(before.name, "Grizzly Bears", "test setup: the token is a copy of the Bears");

    state.move_object(token, Zone::Graveyard, &reg);

    let after = state.get_object(token).unwrap();
    assert_eq!(after.name, before.name,
        "a token keeps its name on the way out — there is no printed card to restore it from");
    assert_eq!((after.power, after.toughness), (before.power, before.toughness),
        "and its power and toughness, which are equally its own (CR 111.3)");
    assert_eq!(after.card_id, before.card_id,
        "and the card it is a copy of, which is not the card that granted it an ability");
}

/// p0's Gutter Grime with three slime counters, and an Ooze token it made.
fn a_grime_and_its_ooze(state: &mut mtg_engine::state::GameState, reg: &mtg_engine::cards::CardRegistry)
    -> (mtg_engine::ids::ObjectId, mtg_engine::ids::ObjectId)
{
    let grime = named_permanent(state, reg, "Gutter Grime", P0);
    state.add_counters(grime, CounterType::Slime, 3);
    let ooze = state.create_token_with_defined_pt(grime, "", P0, vec![Color::Green],
        vec![CardType::Creature], vec![], vec!["Ooze".into()], reg)[0];
    (grime, ooze)
}

fn size(state: &mtg_engine::state::GameState, reg: &mtg_engine::cards::CardRegistry, id: mtg_engine::ids::ObjectId)
    -> (Option<i32>, Option<i32>)
{
    (state.effective_power(id, reg), state.effective_toughness(id, reg))
}

/// CR 201.5a: "This token's power and toughness are each equal to the number
/// of slime counters on Gutter Grime" is an ability the Grime's effect grants
/// the Ooze, the name in it is that one Grime, and "this is also true if the
/// second ability is copied onto a new object". A token copy of the Ooze was
/// made as the 0/0 the Ooze is without the ability, and died at once.
#[test]
fn a_token_copy_of_a_gutter_grime_ooze_counts_that_grimes_slime() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let (grime, ooze) = a_grime_and_its_ooze(&mut state, &reg);

    let token = state.create_token_copy(ooze, P0, &reg);
    assert_eq!(size(&state, &reg, token), (Some(3), Some(3)));

    state.add_counters(grime, CounterType::Slime, 1);
    assert_eq!(size(&state, &reg, token), (Some(4), Some(4)), "it goes on counting");
    let copy_of_the_copy = state.create_token_copy(token, P0, &reg);
    assert_eq!(size(&state, &reg, copy_of_the_copy), (Some(4), Some(4)));

    mtg_engine::sba::check_state_based_actions(&mut state, &reg);
    assert!(state.get_object(token).is_some(), "and lives");
    state.move_object(grime, Zone::Graveyard, &reg);
    assert_eq!(size(&state, &reg, token), (Some(0), Some(0)),
        "with the Grime gone there are no slime counters on it (ruling of 2011-09-22)");
}

/// The same of a card that enters as a copy of the Ooze. It is the Ooze while
/// it is on the battlefield, and a printed 0/0 again once it has left it (CR
/// 400.7), whatever the Grime has on it.
#[test]
fn an_evil_twin_of_a_gutter_grime_ooze_counts_that_grimes_slime() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let (_, ooze) = a_grime_and_its_ooze(&mut state, &reg);

    let twin = enters_as_copy_of(&mut state, &reg, "Evil Twin", P1, Some(ooze));
    assert_eq!(state.name_of(twin, &reg), "Ooze Token");
    assert_eq!(size(&state, &reg, twin), (Some(3), Some(3)));

    let token = state.create_token_copy(twin, P1, &reg);
    assert_eq!(size(&state, &reg, token), (Some(3), Some(3)), "and a token copy of the Twin");

    state.move_object(twin, Zone::Graveyard, &reg);
    assert_eq!(state.name_of(twin, &reg), "Evil Twin");
    assert_eq!(size(&state, &reg, twin), (Some(0), Some(0)));
}

/// Essence of the Wild, "Creatures you control enter as a copy of this
/// creature.": the Ooze Gutter Grime makes then is no Ooze, has not its
/// ability, and is a 6/6. It was a 6/6 that counted slime.
#[test]
fn an_ooze_that_enters_as_a_copy_of_something_else_does_not_count_slime() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    named_permanent(&mut state, &reg, "Essence of the Wild", P0);
    let (_, ooze) = a_grime_and_its_ooze(&mut state, &reg);

    assert_eq!(state.name_of(ooze, &reg), "Essence of the Wild");
    assert_eq!(size(&state, &reg, ooze), (Some(6), Some(6)));
}
