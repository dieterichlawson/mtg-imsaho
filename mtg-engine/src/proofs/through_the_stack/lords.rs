//! What Bloodline Keeper does for its controller, by hand: it makes
//! Vampires, and with five of them turns into their lord. A card here
//! may print more than one activated ability, so each ability is named
//! by its place among those the face that is up prints. Every row takes
//! the ability from what the engine offers the player it is asking,
//! with the mana of the cost the Oracle prints for it in their pool
//! (`oracle::ability_cost`), and plays it through the engine's own
//! loop; a back face is reached by the front's own ability and in no
//! other way. `scripts/kani/claims.tsv` has each row against the lines
//! it is of.

use super::abilities::{abilities_offered, comes_to_have_priority, has_priority_in_a_main_phase_of, is_activated, mana_of_no_colour, the_ability, the_top_resolves};
use super::combat::{a_creature_of, combat_damage_is_dealt, has_counters_more, is_declared_an_attacker, is_declared_to_block};
use super::dies::are_new_tokens;
use super::enters::{A_CREATURE, A_VAMPIRE};
use super::rules::the_step_ends;
use super::steps::{nothing_has_triggered, on_the_battlefield};
use super::*;
use crate::cards::isd::{bloodline_keeper::BloodlineKeeper, olivia_voldaren::OliviaVoldaren, smite_the_monstrous::SmiteTheMonstrous};
use crate::cards::{doom_blade::DoomBlade, lightning_bolt::LightningBolt};
use crate::state::StackEntry;
use crate::types::Color;

/// The activation of the `n`th ability of `source`, counted from none as
/// its card prints them, an ability with no target and nothing to
/// sacrifice, with no land tapped for it: what a seat with the mana in
/// its pool plays.
fn the_activation(source: ObjectId, n: usize) -> Action {
    Action::ActivateAbility { object_id: source, ability_index: n, targets: Vec::new(), tap_plan: Vec::new(), sacrifice: None, x_value: None, source_card_id: None }
}

/// The engine offers the player it is asking, of the abilities of
/// `source`, exactly those whose places `which` names, each once.
fn is_offered_exactly(state: &GameState, registry: &CardRegistry, source: ObjectId, which: &[usize]) {
    let legal = crate::engine::legal_actions(state, registry);
    for &n in which {
        let one = the_activation(source, n);
        assert!(legal.actions.iter().filter(|action| **action == one).count() == 1);
        std::mem::forget(one);
    }
    std::mem::forget(legal);
    assert!(abilities_offered(state, registry, source) == which.len());
}

/// The player with priority is not offered the `n`th ability of
/// `source`, of whose abilities `offered` are; and answered with it all
/// the same, the engine plays nothing (CR 602.2: "the activation is
/// illegal; the game returns to the moment before that ability started
/// to be activated"). The whole game is as it was.
fn is_refused(state: &mut GameState, registry: &CardRegistry, source: ObjectId, n: usize, offered: &[usize]) {
    is_offered_exactly(state, registry, source, offered);
    assert!(!offered.contains(&n));
    let (forged, before, depth) = (the_activation(source, n), everything(state, registry), state.stack.len());
    play(state, registry, &forged);
    assert!(state.stack.len() == depth && state.awaiting_action.is_none());
    assert!(the_same(&everything(state, registry), &before));
    std::mem::forget(forged);
}

/// The player with priority, their pool empty, is offered the `n`th
/// ability the Oracle prints for the face named `name`, an ability of
/// `source`, once the mana of its printed cost is in their pool, and
/// plays it: it is on the stack, that mana is spent, and nothing else
/// has changed but what `expected` says already, which is the rest of
/// its cost ([`is_activated`]).
fn is_used(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, source: ObjectId, (name, n): (&str, usize)) {
    let you = state.priority_player.expect("someone has priority");
    assert!(state.players[usize::from(you.0)].mana_pool.total() == 0);
    mana_for_symbols(state, you, oracle::ability_cost(name, n));
    let ability = the_activation(source, n);
    let legal = crate::engine::legal_actions(state, registry);
    assert!(legal.permits(&ability));
    std::mem::forget(legal);
    is_activated(state, registry, expected, source, &ability);
    assert!(matches!(state.stack.last(), Some(StackEntry::Ability { ability_index, targets, .. }) if *ability_index == n && targets.is_empty()));
    std::mem::forget(ability);
}

/// A card of the player `whose` names in their hand, for them to answer
/// with.
fn an_answer(state: &mut GameState, registry: &mut CardRegistry, card: Box<dyn CardBehavior>, whose: u8) -> ObjectId {
    let card = registry.register(card);
    state.create_card(card, PlayerId(whose), Zone::Hand, registry)
}

/// In response to what is on the stack the player with priority passes,
/// and the other player casts `answer`, their card of the Oracle's name
/// `name`, at `target` for its printed cost; each player passes and it
/// resolves first (CR 117.7). `expected` is changed to that spell
/// resolved with the stack as it was under it; what the spell does is
/// the row's to say.
fn is_answered_with(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, (answer, name): (ObjectId, &str), target: ObjectId) {
    let you = state.priority_player.expect("someone has priority");
    let (other, depth) = (1 - you.0, state.stack.len());
    comes_to_have_priority(state, registry, PlayerId(other));
    mana_for_symbols(state, PlayerId(other), oracle::cost(name));
    casts(state, registry, answer, vec![Target::Object(target)]);
    all_pass(state, registry);
    assert!(state.stack.len() == depth && state.awaiting_action.is_none());
    expected.has_resolved(answer, Cast { by: other, flashback: false }, state.active_player);
}

/// Olivia Voldaren, a 3/3, on the battlefield under the player `whose`
/// names, there since before this turn.
fn an_olivia(state: &mut GameState, registry: &mut CardRegistry, whose: u8) -> ObjectId {
    let olivias = registry.register(Box::new(OliviaVoldaren));
    on_the_battlefield(state, registry, olivias, whose)
}

/// In response to what is on the stack `olivia`'s controller gains
/// control of `taken`, a creature of the other player's, with "{3}{B}{B}:
/// Gain control of target Vampire for as long as you control Olivia
/// Voldaren." A creature that is no Vampire (`made_one_first`) they make
/// one with "{1}{R}: Olivia Voldaren deals 1 damage to another target
/// creature. That creature becomes a Vampire in addition to its other
/// types. Put a +1/+1 counter on Olivia Voldaren." Each resolves before
/// what it is in response to (CR 117.7). `expected` is changed to that:
/// `taken` is under their control, and new there (302.6).
fn is_taken(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, olivia: ObjectId, taken: ObjectId, made_one_first: bool) {
    let them = state.get_object(olivia).expect("still an object").controller;
    let it = Target::Object(taken);
    for n in usize::from(!made_one_first)..2 {
        comes_to_have_priority(state, registry, them);
        mana_for_symbols(state, them, oracle::ability_cost("Olivia Voldaren", n));
        let hers = the_ability(state, registry, olivia, Some(&it)).expect("the engine offers the ability");
        is_activated(state, registry, expected, olivia, &hers);
        the_top_resolves(state, registry, expected);
        if n == 0 {
            expected.of(taken).damage = 1;
            has_counters_more(state, expected, olivia, 1);
        } else {
            let seen = expected.of(taken);
            *seen = Seen { controller: them, sick: true, ..*seen };
        }
        std::mem::forget(hers);
    }
    std::mem::forget(it);
}

/// `id` has `by` more power and toughness than `expected` had it with,
/// or that much less. `expected` is changed to that.
fn changes_size(expected: &mut Everything, id: ObjectId, by: i32) {
    let seen = expected.of(id);
    seen.power_now = seen.power_now.map(|p| p + by);
    seen.toughness_now = seen.toughness_now.map(|t| t + by);
}

/// The permanent `id` is named `name` and is of the one colour `colour`.
fn is_named(state: &GameState, registry: &CardRegistry, id: ObjectId, name: &str, colour: Color) {
    let (its_name, colours) = (state.name_of(id, registry), state.colors_of(id, registry));
    assert!(its_name == name && colours.len() == 1 && colours[0] == colour);
    std::mem::forget((its_name, colours));
}

// ---------------------------------------------------------------------
// Bloodline Keeper // Lord of Lineage
// ---------------------------------------------------------------------

const KEEPER: &str = "Bloodline Keeper";
const LORD: &str = "Lord of Lineage";

/// Bloodline Keeper and what is beside it.
struct Coven {
    keeper: ObjectId,
    /// Its controller's other Vampires: 2/2 creature cards that print
    /// nothing else, unless a row puts another here.
    others: [Option<ObjectId>; 5],
    /// Its controller's 2/2 that is no Vampire.
    plain: ObjectId,
    /// The other player's Vampire.
    theirs: ObjectId,
}

/// Bloodline Keeper on the battlefield under the player `whose` names,
/// `owner`'s card, there since before this turn, with `others` plain
/// Vampires of its controller's beside it, a 2/2 of theirs that is no
/// Vampire and a Vampire of the other player's.
fn a_coven(state: &mut GameState, registry: &mut CardRegistry, card: CardId, others: usize, (owner, whose): (u8, u8)) -> Coven {
    let keeper = on_the_battlefield(state, registry, card, owner);
    state.get_object_mut(keeper).expect("just created").controller = PlayerId(whose);
    has_what_is_printed(state, registry, keeper, oracle::printed(KEEPER));
    is_named(state, registry, keeper, KEEPER, Color::Black);
    let mut vampires = [None; 5];
    for slot in vampires.iter_mut().take(others) {
        *slot = Some(a_creature_of(state, registry, A_VAMPIRE, whose));
    }
    let plain = a_creature_of(state, registry, A_CREATURE, whose);
    let theirs = a_creature_of(state, registry, A_VAMPIRE, 1 - whose);
    Coven { keeper, others: vampires, plain, theirs }
}

/// "{B}: Transform this creature." has resolved: Bloodline Keeper has
/// its other face up and is no new object (CR 701.27a, 701.27c), Lord
/// of Lineage, black by the colour indicator the Oracle has for it
/// (204.2), "Creature — Vampire" 5/5 with flying and nothing else as
/// the layers have it (712.6d); and "Other Vampire creatures you control
/// get +2/+2." gives each other Vampire of its controller's that much
/// and nothing to any other creature. `expected` is changed to that, and
/// the whole game is as it says.
fn is_the_lord(state: &GameState, registry: &CardRegistry, expected: &mut Everything, coven: &Coven) {
    let seen = expected.of(coven.keeper);
    *seen = Seen { transformed: true, power_now: Some(5), toughness_now: Some(5), ..*seen };
    for vampire in coven.others.iter().flatten() {
        changes_size(expected, *vampire, 2);
    }
    has_what_is_printed(state, registry, coven.keeper, oracle::printed(LORD));
    is_named(state, registry, coven.keeper, LORD, Color::Black);
    assert!(state.stack.len() == expected.stack && state.awaiting_action.is_none());
    assert!(the_same(&everything(state, registry), expected));
}

/// The Keeper's controller, who has priority, uses "{B}: Transform this
/// creature." for its printed cost ([`is_used`]), each player passes and
/// it resolves ([`is_the_lord`]); and that player comes to have priority
/// again. `expected` is changed to that.
fn becomes_the_lord(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, coven: &Coven) {
    let you = state.priority_player.expect("someone has priority");
    is_used(state, registry, expected, coven.keeper, (KEEPER, 1));
    the_top_resolves(state, registry, expected);
    is_the_lord(state, registry, expected, coven);
    comes_to_have_priority(state, registry, you);
    expected.priority = Some(you);
}

/// How a row of [`bloodline_keeper_makes_a_vampire`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Making {
    InItsControllersTurn,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// The card is the other player's.
    OfTheOtherPlayersCard,
    /// The other player destroys it with the ability on the stack: the
    /// Keeper with Lightning Bolt, the Lord with Smite the Monstrous.
    DestroyedInResponse,
    /// The other player gains control of it with the ability on the
    /// stack ([`is_taken`]).
    TakenInResponse,
    WhenTapped,
    TheTurnItArrives,
}

/// "{T}: Create a 2/2 black Vampire creature token with flying.", the
/// line Bloodline Keeper prints and Lord of Lineage prints again, of a
/// Keeper under the player `whose` names ([`a_coven`]): of its front
/// face, with no other Vampire of theirs, or, `on_its_back`, of the Lord
/// its own ability has turned it into with four beside it
/// ([`becomes_the_lord`]).
///
/// Its controller has priority in either player's main phase and is
/// offered the ability for no mana; played, it is on the stack and the
/// creature is tapped (CR 602.2b, 601.2h); resolved, there is one new
/// permanent, a creature token named Vampire Token (111.4), 2/2, black,
/// a Vampire, with flying and no other keyword, under the control of the
/// player who activated the ability (111.2, 602.2a), who owns it though
/// the card be the other player's. Of the Lord's own token it is lord
/// too: 4/4 as the layers have it, "Other Vampire creatures you control
/// get +2/+2." being no list made when it began (611.3a). Tapped, it is
/// not offered the ability again.
///
/// Destroyed in response, or taken by the other player, the ability
/// resolves as it would have (113.7a, 602.2a), the token its
/// activator's. The Lord destroyed, its card is in its owner's graveyard
/// with its front face up (712.6a) and gives nothing any longer
/// (611.3b); taken, "you" is its new controller: their Vampires get
/// +2/+2, Olivia among them, and the token and the four do not.
///
/// It is not offered, and played all the same nothing changes, with the
/// creature tapped (107.5) or in the turn it came under its controller's
/// control (302.6, 602.5a), whichever face is up.
fn bloodline_keeper_makes_a_vampire((on_its_back, how, whose): (bool, Making, u8)) {
    let (mut registry, mut state, card) = board(Box::new(BloodlineKeeper));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let owner = if how == Making::OfTheOtherPlayersCard { other } else { whose };
    let coven = a_coven(&mut state, &mut registry, card, if on_its_back { 4 } else { 0 }, (owner, whose));
    // What the other player answers with, made whether they do or not.
    let answer = if on_its_back { ("Smite the Monstrous", an_answer(&mut state, &mut registry, Box::new(SmiteTheMonstrous), other)) }
        else { ("Lightning Bolt", an_answer(&mut state, &mut registry, Box::new(LightningBolt), other)) };
    let olivia = an_olivia(&mut state, &mut registry, other);
    let last = olivia;
    let o = state.get_object_mut(coven.keeper).expect("just created");
    o.tapped = how == Making::WhenTapped;
    o.summoning_sick = how == Making::TheTurnItArrives;
    has_priority_in_a_main_phase_of(&mut state, &registry, you, if how == Making::InTheOtherPlayersTurn { other } else { whose });
    let mut expected = everything(&state, &registry);
    let its = if on_its_back {
        becomes_the_lord(&mut state, &registry, &mut expected, &coven);
        LORD
    } else {
        KEEPER
    };

    if how == Making::WhenTapped || how == Making::TheTurnItArrives {
        is_refused(&mut state, &registry, coven.keeper, 0, &[]);
        assert!(the_same(&everything(&state, &registry), &expected));
        std::mem::forget((registry, state));
        return;
    }

    is_offered_exactly(&state, &registry, coven.keeper, &[0]);
    expected.of(coven.keeper).tapped = true;
    is_used(&mut state, &registry, &mut expected, coven.keeper, (its, 0));
    let mut its_lord = on_its_back;
    if how == Making::DestroyedInResponse {
        is_answered_with(&mut state, &registry, &mut expected, (answer.1, answer.0), coven.keeper);
        expected.is_buried(coven.keeper, owner);
        expected.a_creature_died = true;
        its_lord = false;
    } else if how == Making::TakenInResponse {
        is_taken(&mut state, &registry, &mut expected, olivia, coven.keeper, false);
        if on_its_back {
            changes_size(&mut expected, coven.theirs, 2);
            changes_size(&mut expected, olivia, 2);
        }
        its_lord = false;
    }
    if on_its_back && !its_lord {
        for vampire in coven.others.iter().flatten() {
            changes_size(&mut expected, *vampire, -2);
        }
    }
    assert!(the_same(&everything(&state, &registry), &expected));

    the_top_resolves(&mut state, &registry, &mut expected);
    are_new_tokens(&state, &registry, &mut expected, (last, 1, whose), (2, 2), Color::Black, "Vampire", &[Keyword::Flying]);
    let token = ObjectId(last.0 + 1);
    is_named(&state, &registry, token, "Vampire Token", Color::Black);
    if its_lord {
        changes_size(&mut expected, token, 2);
    }
    nothing_has_triggered(&state, &registry, &expected);
    if state.priority_player == Some(you) && how != Making::DestroyedInResponse {
        is_offered_exactly(&state, &registry, coven.keeper, &[]);
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    bloodline_keeper_makes_a_vampire_with_flying: bloodline_keeper_makes_a_vampire((false, Making::InItsControllersTurn, 0));
    bloodline_keeper_of_the_second_player_makes_them_a_vampire: bloodline_keeper_makes_a_vampire((false, Making::InItsControllersTurn, 1));
    bloodline_keeper_makes_a_vampire_in_the_other_players_turn: bloodline_keeper_makes_a_vampire((false, Making::InTheOtherPlayersTurn, 0));
    bloodline_keeper_makes_its_controller_a_vampire_though_the_card_is_the_other_players: bloodline_keeper_makes_a_vampire((false, Making::OfTheOtherPlayersCard, 0));
    bloodline_keeper_destroyed_in_response_makes_a_vampire: bloodline_keeper_makes_a_vampire((false, Making::DestroyedInResponse, 0));
    bloodline_keeper_taken_in_response_makes_the_player_who_activated_it_a_vampire: bloodline_keeper_makes_a_vampire((false, Making::TakenInResponse, 0));
    bloodline_keeper_of_the_second_player_taken_in_response_makes_them_a_vampire: bloodline_keeper_makes_a_vampire((false, Making::TakenInResponse, 1));
    bloodline_keeper_tapped_makes_no_vampire: bloodline_keeper_makes_a_vampire((false, Making::WhenTapped, 0));
    bloodline_keeper_makes_no_vampire_the_turn_it_arrives: bloodline_keeper_makes_a_vampire((false, Making::TheTurnItArrives, 0));
    lord_of_lineage_makes_a_vampire_with_flying_and_gives_it_two_and_two: bloodline_keeper_makes_a_vampire((true, Making::InItsControllersTurn, 0));
    lord_of_lineage_of_the_second_player_makes_them_a_vampire: bloodline_keeper_makes_a_vampire((true, Making::InItsControllersTurn, 1));
    lord_of_lineage_makes_a_vampire_in_the_other_players_turn: bloodline_keeper_makes_a_vampire((true, Making::InTheOtherPlayersTurn, 0));
    lord_of_lineage_makes_its_controller_a_vampire_though_the_card_is_the_other_players: bloodline_keeper_makes_a_vampire((true, Making::OfTheOtherPlayersCard, 0));
    lord_of_lineage_destroyed_in_response_makes_a_vampire_and_gives_it_nothing: bloodline_keeper_makes_a_vampire((true, Making::DestroyedInResponse, 0));
    lord_of_lineage_taken_in_response_gives_its_new_controllers_vampires_two_and_two: bloodline_keeper_makes_a_vampire((true, Making::TakenInResponse, 0));
    lord_of_lineage_of_the_second_player_taken_in_response_makes_them_a_vampire: bloodline_keeper_makes_a_vampire((true, Making::TakenInResponse, 1));
    lord_of_lineage_tapped_makes_no_vampire: bloodline_keeper_makes_a_vampire((true, Making::WhenTapped, 0));
    lord_of_lineage_makes_no_vampire_the_turn_it_arrives: bloodline_keeper_makes_a_vampire((true, Making::TheTurnItArrives, 0));
}

/// How a row of [`bloodline_keeper_transforms`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Turning {
    InItsControllersTurn,
    InTheOtherPlayersTurn,
    /// The card is the other player's, and its controller's Vampires are
    /// what is counted.
    OfTheOtherPlayersCard,
    WhenTapped,
    TheTurnItArrives,
    ForNoMana,
    /// For one mana of no colour.
    ForManaOfNoColour,
    /// The other player casts Doom Blade at one of the other Vampires
    /// with the ability on the stack.
    AVampireIsDestroyedInResponse,
    /// The other player casts Lightning Bolt at the Keeper with the
    /// ability on the stack.
    DestroyedInResponse,
    /// Its controller activates the ability twice before either
    /// resolves.
    Twice,
    /// It transforms, and the other player then casts Smite the
    /// Monstrous at the Lord.
    ThenDestroyed,
}

/// "{B}: Transform this creature. Activate only if you control five or
/// more Vampires.", of a Bloodline Keeper under the player `whose`
/// names, with `others` plain Vampires of theirs beside it, a 2/2 of
/// theirs that is no Vampire, and enough Vampires of the other player's
/// that there are six on the battlefield at least ([`a_coven`]).
///
/// The Keeper is a Vampire itself: with four others its controller
/// controls five. They have priority in either player's main phase, with
/// {B} in their pool, and are offered the ability; played, it is on the
/// stack and that mana is spent; each player passes and it resolves
/// ([`is_the_lord`]). There is no {T} in its cost: it transforms tapped,
/// staying so, and the turn it arrives. The Lord has none of the
/// Keeper's abilities (CR 712.6d): with {B} in the pool again only the
/// Lord's own "{T}" is offered.
///
/// With fewer than five the ability is not offered, however many the
/// other player controls, and played all the same nothing changes
/// (602.5); nor is it for no mana, or for one mana of no colour
/// (601.2h).
///
/// "Activate only if" is an instruction for activating it and no part of
/// its effect (602.1b): with a Vampire destroyed in response its
/// controller has four, and it transforms all the same. With the Keeper
/// itself destroyed in response nothing transforms: the card in the
/// graveyard is a new object (400.7). And of two activations before
/// either resolves the second does nothing, the Keeper having
/// transformed since it was put on the stack (701.27g).
///
/// The Lord destroyed, its card is in its owner's graveyard with its
/// front face up (712.6a), and its controller's other Vampires are as
/// they were before it (611.3b).
fn bloodline_keeper_transforms((others, how, whose): (usize, Turning, u8)) {
    let (mut registry, mut state, card) = board(Box::new(BloodlineKeeper));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let owner = if how == Turning::OfTheOtherPlayersCard { other } else { whose };
    let mut coven = a_coven(&mut state, &mut registry, card, others, (owner, whose));
    for _ in others..4 {
        a_creature_of(&mut state, &mut registry, A_VAMPIRE, other);
    }
    let (name, answer) = match how {
        Turning::AVampireIsDestroyedInResponse => ("Doom Blade", an_answer(&mut state, &mut registry, Box::new(DoomBlade), other)),
        Turning::ThenDestroyed => ("Smite the Monstrous", an_answer(&mut state, &mut registry, Box::new(SmiteTheMonstrous), other)),
        _ => ("Lightning Bolt", an_answer(&mut state, &mut registry, Box::new(LightningBolt), other)),
    };
    let o = state.get_object_mut(coven.keeper).expect("just created");
    o.tapped = how == Turning::WhenTapped;
    o.summoning_sick = how == Turning::TheTurnItArrives;
    has_priority_in_a_main_phase_of(&mut state, &registry, you, if how == Turning::InTheOtherPlayersTurn { other } else { whose });
    let its_cost = oracle::ability_cost(KEEPER, 1);

    if others < 4 || how == Turning::ForNoMana || how == Turning::ForManaOfNoColour {
        if how == Turning::ForManaOfNoColour {
            mana_of_no_colour(&mut state, you, its_cost);
        } else if how != Turning::ForNoMana {
            mana_for_symbols(&mut state, you, its_cost);
        }
        is_refused(&mut state, &registry, coven.keeper, 1, &[0]);
        has_what_is_printed(&state, &registry, coven.keeper, oracle::printed(KEEPER));
        std::mem::forget((registry, state));
        return;
    }

    let mut expected = everything(&state, &registry);
    match how {
        Turning::AVampireIsDestroyedInResponse => {
            is_used(&mut state, &registry, &mut expected, coven.keeper, (KEEPER, 1));
            let dead = coven.others[0].take().expect("made");
            is_answered_with(&mut state, &registry, &mut expected, (answer, name), dead);
            expected.is_buried(dead, whose);
            expected.a_creature_died = true;
            assert!(the_same(&everything(&state, &registry), &expected));
            the_top_resolves(&mut state, &registry, &mut expected);
            is_the_lord(&state, &registry, &mut expected, &coven);
        }
        Turning::DestroyedInResponse => {
            is_used(&mut state, &registry, &mut expected, coven.keeper, (KEEPER, 1));
            is_answered_with(&mut state, &registry, &mut expected, (answer, name), coven.keeper);
            expected.is_buried(coven.keeper, whose);
            expected.a_creature_died = true;
            assert!(the_same(&everything(&state, &registry), &expected));
            the_top_resolves(&mut state, &registry, &mut expected);
        }
        Turning::Twice => {
            is_used(&mut state, &registry, &mut expected, coven.keeper, (KEEPER, 1));
            is_used(&mut state, &registry, &mut expected, coven.keeper, (KEEPER, 1));
            the_top_resolves(&mut state, &registry, &mut expected);
            is_the_lord(&state, &registry, &mut expected, &coven);
            the_top_resolves(&mut state, &registry, &mut expected);
        }
        Turning::ThenDestroyed => {
            becomes_the_lord(&mut state, &registry, &mut expected, &coven);
            is_answered_with(&mut state, &registry, &mut expected, (answer, name), coven.keeper);
            expected.is_buried(coven.keeper, whose);
            expected.a_creature_died = true;
            for vampire in coven.others.iter().flatten() {
                changes_size(&mut expected, *vampire, -2);
            }
        }
        _ => {
            becomes_the_lord(&mut state, &registry, &mut expected, &coven);
            mana_for_symbols(&mut state, you, its_cost);
            let its_own: &[usize] = if how == Turning::WhenTapped || how == Turning::TheTurnItArrives { &[] } else { &[0] };
            is_refused(&mut state, &registry, coven.keeper, 1, its_own);
            state.players[usize::from(whose)].mana_pool.empty();
            assert!(the_same(&everything(&state, &registry), &expected));
            comes_to_have_priority(&mut state, &registry, PlayerId(whose));
        }
    }
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    bloodline_keeper_with_four_other_vampires_becomes_lord_of_lineage: bloodline_keeper_transforms((4, Turning::InItsControllersTurn, 0));
    bloodline_keeper_of_the_second_player_with_four_other_vampires_becomes_lord_of_lineage: bloodline_keeper_transforms((4, Turning::InItsControllersTurn, 1));
    bloodline_keeper_with_five_other_vampires_becomes_lord_of_lineage: bloodline_keeper_transforms((5, Turning::InItsControllersTurn, 0));
    bloodline_keeper_becomes_lord_of_lineage_in_the_other_players_turn: bloodline_keeper_transforms((4, Turning::InTheOtherPlayersTurn, 0));
    bloodline_keeper_that_is_the_other_players_card_becomes_its_controllers_lord_of_lineage: bloodline_keeper_transforms((4, Turning::OfTheOtherPlayersCard, 0));
    bloodline_keeper_tapped_becomes_lord_of_lineage: bloodline_keeper_transforms((4, Turning::WhenTapped, 0));
    bloodline_keeper_becomes_lord_of_lineage_the_turn_it_arrives: bloodline_keeper_transforms((4, Turning::TheTurnItArrives, 0));
    bloodline_keeper_with_three_other_vampires_does_not_transform: bloodline_keeper_transforms((3, Turning::InItsControllersTurn, 0));
    bloodline_keeper_of_the_second_player_with_three_other_vampires_does_not_transform: bloodline_keeper_transforms((3, Turning::InItsControllersTurn, 1));
    bloodline_keeper_with_no_other_vampire_does_not_transform: bloodline_keeper_transforms((0, Turning::InItsControllersTurn, 0));
    bloodline_keeper_that_is_the_other_players_card_is_not_transformed_for_the_other_players_vampires: bloodline_keeper_transforms((3, Turning::OfTheOtherPlayersCard, 0));
    bloodline_keeper_does_not_transform_for_no_mana: bloodline_keeper_transforms((4, Turning::ForNoMana, 0));
    bloodline_keeper_does_not_transform_for_mana_of_no_colour: bloodline_keeper_transforms((4, Turning::ForManaOfNoColour, 0));
    bloodline_keeper_transforms_though_a_vampire_is_destroyed_in_response: bloodline_keeper_transforms((4, Turning::AVampireIsDestroyedInResponse, 0));
    bloodline_keeper_destroyed_in_response_does_not_transform: bloodline_keeper_transforms((4, Turning::DestroyedInResponse, 0));
    bloodline_keeper_activated_twice_transforms_once: bloodline_keeper_transforms((4, Turning::Twice, 0));
    lord_of_lineage_destroyed_gives_the_other_vampires_nothing: bloodline_keeper_transforms((4, Turning::ThenDestroyed, 0));
    lord_of_lineage_of_the_second_player_destroyed_gives_the_other_vampires_nothing: bloodline_keeper_transforms((4, Turning::ThenDestroyed, 1));
}

/// The token Bloodline Keeper makes is a Vampire its controller
/// controls. With three other Vampires beside it, and {B} in the pool of
/// the player `whose` names, its controller, only its first ability is
/// offered. They use that one, and with the token there the second is
/// offered too, the tapped Keeper's first no longer: they use it, and
/// Lord of Lineage gives the token +2/+2 with the rest
/// ([`is_the_lord`]).
fn bloodline_keeper_makes_its_fifth_vampire(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(BloodlineKeeper));
    let you = PlayerId(whose);
    let mut coven = a_coven(&mut state, &mut registry, card, 3, (whose, whose));
    let last = coven.theirs;
    has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
    mana_for_symbols(&mut state, you, oracle::ability_cost(KEEPER, 1));
    is_refused(&mut state, &registry, coven.keeper, 1, &[0]);
    state.players[usize::from(whose)].mana_pool.empty();
    let mut expected = everything(&state, &registry);

    expected.of(coven.keeper).tapped = true;
    is_used(&mut state, &registry, &mut expected, coven.keeper, (KEEPER, 0));
    the_top_resolves(&mut state, &registry, &mut expected);
    are_new_tokens(&state, &registry, &mut expected, (last, 1, whose), (2, 2), Color::Black, "Vampire", &[Keyword::Flying]);
    nothing_has_triggered(&state, &registry, &expected);
    coven.others[3] = Some(ObjectId(last.0 + 1));

    mana_for_symbols(&mut state, you, oracle::ability_cost(KEEPER, 1));
    is_offered_exactly(&state, &registry, coven.keeper, &[1]);
    state.players[usize::from(whose)].mana_pool.empty();
    becomes_the_lord(&mut state, &registry, &mut expected, &coven);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// Two Bloodline Keepers under the player `whose` names, with three
/// plain Vampires of theirs: each is one of the other's five. The first
/// transforms, and is a 5/5 that gives the second +2/+2 with the rest,
/// the second being a Vampire; the second transforms, and each Lord
/// gives the other +2/+2 and itself nothing: "Other Vampire creatures
/// you control". Both are 7/7, and the three plain Vampires 6/6, given
/// it by both (CR 613.4c).
fn two_bloodline_keepers_transform(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(BloodlineKeeper));
    let you = PlayerId(whose);
    let mut coven = a_coven(&mut state, &mut registry, card, 3, (whose, whose));
    let second = on_the_battlefield(&mut state, &registry, card, whose);
    coven.others[3] = Some(second);
    has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
    let mut expected = everything(&state, &registry);

    becomes_the_lord(&mut state, &registry, &mut expected, &coven);
    is_used(&mut state, &registry, &mut expected, second, (KEEPER, 1));
    the_top_resolves(&mut state, &registry, &mut expected);
    expected.of(second).transformed = true;
    (expected.of(second).power_now, expected.of(second).toughness_now) = (Some(7), Some(7));
    (expected.of(coven.keeper).power_now, expected.of(coven.keeper).toughness_now) = (Some(7), Some(7));
    for vampire in coven.others.iter().take(3).flatten() {
        (expected.of(*vampire).power_now, expected.of(*vampire).toughness_now) = (Some(6), Some(6));
    }
    nothing_has_triggered(&state, &registry, &expected);
    is_named(&state, &registry, second, LORD, Color::Black);
    std::mem::forget((registry, state));
}

/// Olivia Voldaren, a Vampire of the player `whose` names, makes one of
/// their 2/2 that is no Vampire with "{1}{R}: Olivia Voldaren deals 1
/// damage to another target creature. That creature becomes a Vampire in
/// addition to its other types. Put a +1/+1 counter on Olivia
/// Voldaren.", beside their Bloodline Keeper and other Vampires.
///
/// With two others the Keeper and Olivia make four, and with {B} in
/// their pool the Keeper's "{B}" is not offered; the creature bitten
/// (`it_is_the_fifth`), it is one of the five as the layers have it (CR
/// 613.1d), and the Keeper transforms. With three others there are five
/// already: the Keeper transforms first, and Lord of Lineage gives the
/// creature +2/+2 as it becomes a Vampire (611.3a, 613.4c). Either way
/// it is a 4/4 with 1 damage marked on it, and Olivia, a 3/3, has 2 of
/// the Lord and 1 of her counter.
fn a_creature_becomes_a_vampire((it_is_the_fifth, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(BloodlineKeeper));
    let you = PlayerId(whose);
    let mut coven = a_coven(&mut state, &mut registry, card, if it_is_the_fifth { 2 } else { 3 }, (whose, whose));
    let olivia = an_olivia(&mut state, &mut registry, whose);
    coven.others[3] = Some(olivia);
    has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
    if it_is_the_fifth {
        mana_for_symbols(&mut state, you, oracle::ability_cost(KEEPER, 1));
        is_refused(&mut state, &registry, coven.keeper, 1, &[0]);
        state.players[usize::from(whose)].mana_pool.empty();
    }
    let mut expected = everything(&state, &registry);
    if !it_is_the_fifth {
        becomes_the_lord(&mut state, &registry, &mut expected, &coven);
    }

    let it = Target::Object(coven.plain);
    mana_for_symbols(&mut state, you, oracle::ability_cost("Olivia Voldaren", 0));
    let bites = the_ability(&state, &registry, olivia, Some(&it)).expect("the engine offers the ability");
    is_activated(&mut state, &registry, &mut expected, olivia, &bites);
    the_top_resolves(&mut state, &registry, &mut expected);
    expected.of(coven.plain).damage = 1;
    has_counters_more(&state, &mut expected, olivia, 1);
    if !it_is_the_fifth {
        changes_size(&mut expected, coven.plain, 2);
    }
    assert!(the_same(&everything(&state, &registry), &expected));

    if it_is_the_fifth {
        coven.others[4] = Some(coven.plain);
        becomes_the_lord(&mut state, &registry, &mut expected, &coven);
    }
    assert!(expected.of(coven.plain).power_now == Some(4) && expected.of(olivia).power_now == Some(6));
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, it, bites));
}

/// Lord of Lineage, "Flying", attacks for the player `whose` names in
/// the turn its own ability made it of a Bloodline Keeper that has been
/// there since before the turn: transforming makes no new object of it
/// (CR 701.27c), and it is not new under its controller's control
/// (302.6).
///
/// The defending player's 2/2 with no flying is not offered to them as a
/// blocker, and declared one all the same does not block it (702.9b):
/// the Lord deals its 5 to them. Their 2/2 with flying (`by_a_flier`)
/// may block it, and does: it is destroyed, and its 2 is marked on the
/// Lord (510.1c, 704.5g).
fn lord_of_lineage_attacks((by_a_flier, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(BloodlineKeeper));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let coven = a_coven(&mut state, &mut registry, card, 4, (whose, whose));
    let flier = a_creature_of(&mut state, &mut registry, Permanent::Flier.card(), other);
    has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
    let mut expected = everything(&state, &registry);
    becomes_the_lord(&mut state, &registry, &mut expected, &coven);

    the_step_ends(&mut state, &registry, Step::BeginCombat);
    is_declared_an_attacker(&mut state, &registry, &mut expected, coven.keeper);
    let blocker = if by_a_flier { flier } else { coven.theirs };
    is_declared_to_block(&mut state, &registry, &mut expected, (blocker, coven.keeper), by_a_flier);
    combat_damage_is_dealt(&mut state, &registry, &mut expected);
    if by_a_flier {
        expected.is_buried(flier, other);
        expected.a_creature_died = true;
        expected.of(coven.keeper).damage = 2;
    } else {
        expected.players[usize::from(other)].life -= 5;
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    bloodline_keeper_transforms_with_its_own_token_the_fifth_vampire: bloodline_keeper_makes_its_fifth_vampire(0);
    bloodline_keeper_of_the_second_player_transforms_with_its_own_token_the_fifth_vampire: bloodline_keeper_makes_its_fifth_vampire(1);
    lord_of_lineage_gives_another_lord_two_and_two_and_itself_nothing: two_bloodline_keepers_transform(0);
    lord_of_lineage_of_the_second_player_gives_another_lord_two_and_two: two_bloodline_keepers_transform(1);
    lord_of_lineage_gives_a_creature_that_becomes_a_vampire_two_and_two: a_creature_becomes_a_vampire((false, 0));
    lord_of_lineage_of_the_second_player_gives_a_creature_that_becomes_a_vampire_two_and_two: a_creature_becomes_a_vampire((false, 1));
    bloodline_keeper_transforms_with_a_creature_that_became_a_vampire_the_fifth: a_creature_becomes_a_vampire((true, 0));
    lord_of_lineage_is_not_blocked_by_a_creature_on_the_ground: lord_of_lineage_attacks((false, 0));
    lord_of_lineage_of_the_second_player_is_not_blocked_by_a_creature_on_the_ground: lord_of_lineage_attacks((false, 1));
    lord_of_lineage_is_blocked_by_a_creature_with_flying: lord_of_lineage_attacks((true, 0));
}
