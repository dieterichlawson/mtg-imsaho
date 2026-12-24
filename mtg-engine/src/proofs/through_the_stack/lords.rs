//! What three creatures do for their controller, by hand: Bloodline
//! Keeper, which makes Vampires and with five of them turns into their
//! lord; Ludevic's Test Subject, which hatches; and Mikaeus, the
//! Lunarch, who enters with X counters and gives them away. A card here
//! may print more than one activated ability, so each ability is named
//! by its place among those the face that is up prints. Every row takes
//! the ability from what the engine offers the player it is asking,
//! with the mana of the cost the Oracle prints for it in their pool
//! (`oracle::ability_cost`), and plays it through the engine's own
//! loop; a back face is reached by the front's own ability and in no
//! other way. `scripts/kani/claims.tsv` has each row against the lines
//! it is of.

use super::abilities::{abilities_offered, comes_to_have_priority, has_priority_in_a_main_phase_of, is_activated, mana_of_no_colour, the_ability, the_top_resolves};
use super::combat::{a_creature_of, are_declared_blockers, combat_damage_is_dealt, has_counters_more, is_asked_to_attack, is_declared_an_attacker, is_declared_to_block};
use super::dies::are_new_tokens;
use super::enters::{a_basic_land, in_the_main_phase_of, Basic, A_CREATURE, A_HUMAN, A_STOUT_CREATURE, A_VAMPIRE};
use super::rules::{the_damage_is_divided, the_step_ends};
use super::steps::{before_the_turn_of, nothing_has_triggered, on_the_battlefield, the_upkeep_begins};
use super::*;
use crate::actions::ResolvedChoice;
use crate::cards::isd::{
    ambush_viper::AmbushViper, bloodline_keeper::BloodlineKeeper, heartless_summoning::HeartlessSummoning, ludevics_test_subject::LudevicsTestSubject,
    mentor_of_the_meek::MentorOfTheMeek, mikaeus_the_lunarch::MikaeusTheLunarch, olivia_voldaren::OliviaVoldaren,
    smite_the_monstrous::SmiteTheMonstrous, unburial_rites::UnburialRites, village_bell_ringer::VillageBellRinger,
};
use crate::cards::{doom_blade::DoomBlade, glorious_anthem::GloriousAnthem, lightning_bolt::LightningBolt};
use crate::state::{AwaitingAction, PendingEffect, ResolutionChoiceKind, StackEntry};
use crate::types::{Color, CounterType};

/// The activation of the `n`th ability of `source`, counted from none as
/// its card prints them, an ability with no target and nothing to
/// sacrifice, with no land tapped for it: what a seat with the mana in
/// its pool plays.
pub(super) fn the_activation(source: ObjectId, n: usize) -> Action {
    Action::ActivateAbility { object_id: source, ability_index: n, targets: Vec::new(), tap_plan: Vec::new(), sacrifice: None, x_value: None, source_card_id: None }
}

/// The engine offers the player it is asking, of the abilities of
/// `source`, exactly those whose places `which` names, each once.
pub(super) fn is_offered_exactly(state: &GameState, registry: &CardRegistry, source: ObjectId, which: &[usize]) {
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
pub(super) fn is_refused(state: &mut GameState, registry: &CardRegistry, source: ObjectId, n: usize, offered: &[usize]) {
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
pub(super) fn is_used(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, source: ObjectId, (name, n): (&str, usize)) {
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
pub(super) fn an_answer(state: &mut GameState, registry: &mut CardRegistry, card: Box<dyn CardBehavior>, whose: u8) -> ObjectId {
    let card = registry.the_card(card);
    state.create_card(card, PlayerId(whose), Zone::Hand, registry)
}

/// In response to what is on the stack the player with priority passes,
/// and the other player casts `answer`, their card of the Oracle's name
/// `name`, at `target` for its printed cost; each player passes and it
/// resolves first (CR 117.7). `expected` is changed to that spell
/// resolved with the stack as it was under it; what the spell does is
/// the row's to say.
pub(super) fn is_answered_with(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, (answer, name): (ObjectId, &str), target: ObjectId) {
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
pub(super) fn an_olivia(state: &mut GameState, registry: &mut CardRegistry, whose: u8) -> ObjectId {
    let olivias = registry.the_card(Box::new(OliviaVoldaren));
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
pub(super) fn is_taken(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, olivia: ObjectId, taken: ObjectId, made_one_first: bool) {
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

/// The player with priority, whose turn it is, casts `ringer`, their
/// Village Bell-Ringer, from their hand for its printed cost, and it
/// resolves: "When this creature enters, untap all creatures you
/// control." triggers, and resolved it untaps `tapped`, the one creature
/// of theirs that is tapped (CR 701.26b). `expected` is changed to that.
fn is_untapped_by(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, ringer: ObjectId, tapped: ObjectId) {
    let (you, printed) = (state.active_player, oracle::printed("Village Bell-Ringer"));
    mana_for_symbols(state, you, printed.cost);
    casts(state, registry, ringer, Vec::new());
    all_pass(state, registry);
    *expected.of(ringer) = printed.on_the_battlefield(*expected.of(ringer), 0);
    expected.stack += 1;
    assert!(the_same(&everything(state, registry), expected));
    the_top_resolves(state, registry, expected);
    expected.of(tapped).tapped = false;
    assert!(the_same(&everything(state, registry), expected));
}

/// `id` has `by` more power and toughness than `expected` had it with,
/// or that much less. `expected` is changed to that.
pub(super) fn changes_size(expected: &mut Everything, id: ObjectId, by: i32) {
    let seen = expected.of(id);
    seen.power_now = seen.power_now.map(|p| p + by);
    seen.toughness_now = seen.toughness_now.map(|t| t + by);
}

/// The permanent `id` is named `name` and is of the one colour `colour`.
pub(super) fn is_named(state: &GameState, registry: &CardRegistry, id: ObjectId, name: &str, colour: Color) {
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

/// "{T}: Create a 2/2 black Vampire creature token with flying." is an
/// ability with no "Activate only once each turn": in a turn of the
/// player `whose` names their Keeper makes them a Vampire, or
/// `on_its_back` the Lord does, is untapped by a Village Bell-Ringer
/// ([`is_untapped_by`]), is offered the ability again, and makes them a
/// second (CR 117.1b). The Lord gives each of the two +2/+2.
fn bloodline_keeper_makes_another_vampire((on_its_back, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(BloodlineKeeper));
    let coven = a_coven(&mut state, &mut registry, card, if on_its_back { 4 } else { 0 }, (whose, whose));
    let ringer = an_answer(&mut state, &mut registry, Box::new(VillageBellRinger), whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);
    if on_its_back {
        becomes_the_lord(&mut state, &registry, &mut expected, &coven);
    }
    for made in 0..2 {
        let last = ObjectId(ringer.0 + made);
        is_offered_exactly(&state, &registry, coven.keeper, &[0]);
        expected.of(coven.keeper).tapped = true;
        is_used(&mut state, &registry, &mut expected, coven.keeper, (if on_its_back { LORD } else { KEEPER }, 0));
        the_top_resolves(&mut state, &registry, &mut expected);
        are_new_tokens(&state, &registry, &mut expected, (last, 1, whose), (2, 2), Color::Black, "Vampire", &[Keyword::Flying]);
        if on_its_back {
            changes_size(&mut expected, ObjectId(last.0 + 1), 2);
        }
        nothing_has_triggered(&state, &registry, &expected);
        if made == 0 {
            is_untapped_by(&mut state, &registry, &mut expected, ringer, coven.keeper);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    bloodline_keeper_makes_another_vampire_once_untapped: bloodline_keeper_makes_another_vampire((false, 0));
    lord_of_lineage_makes_another_vampire_once_untapped: bloodline_keeper_makes_another_vampire((true, 0));
    lord_of_lineage_of_the_second_player_makes_them_another_vampire_once_untapped: bloodline_keeper_makes_another_vampire((true, 1));
}

/// How a row of [`bloodline_keeper_transforms`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Turning {
    InItsControllersTurn,
    InTheOtherPlayersTurn,
    /// In its controller's end step, and it is looked at again in the
    /// other player's upkeep.
    InTheEndStep,
    /// The card is the other player's, and its controller's Vampires are
    /// what is counted.
    OfTheOtherPlayersCard,
    /// Its controller has a Vampire card in their hand, one in their
    /// library, one in their graveyard and one in exile.
    WithVampireCardsElsewhere,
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
    /// The other player gains control of the Keeper with the ability on
    /// the stack ([`is_taken`]).
    TakenInResponse,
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
/// It transforms and stays so: in the turn after, the Lord is what it was
/// and gives what it gave, "transform" having no end.
///
/// With fewer than five the ability is not offered, however many the
/// other player controls, and played all the same nothing changes
/// (602.5); nor is it for no mana, or for one mana of no colour
/// (601.2h). "Vampires" are permanents on the battlefield (109.2): with
/// four there, the Vampire cards in its controller's hand, library and
/// graveyard and in exile are none of the five.
///
/// "Activate only if" is an instruction for activating it and no part of
/// its effect (602.1b): with a Vampire destroyed in response its
/// controller has four, and it transforms all the same. With the Keeper
/// itself destroyed in response nothing transforms: the card in the
/// graveyard is a new object (400.7). Taken by the other player in
/// response, "this creature" is that permanent still and transforms
/// (113.7a): "you" of the Lord's text is its new controller, whose
/// Vampires get +2/+2, Olivia among them, where those of the player who
/// activated the ability get nothing. And of two activations before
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
    let olivia = (how == Turning::TakenInResponse).then(|| an_olivia(&mut state, &mut registry, other));
    if how == Turning::WithVampireCardsElsewhere {
        for zone in [Zone::Hand, Zone::Library, Zone::Graveyard, Zone::Exile] {
            let vampire = a_card_of(&mut state, &mut registry, A_VAMPIRE, whose, zone);
            let theirs = &mut state.players[usize::from(whose)];
            match zone {
                Zone::Library => theirs.library_order.push(vampire),
                Zone::Graveyard => theirs.graveyard_order.push(vampire),
                _ => {}
            }
        }
    }
    has_priority_in_a_main_phase_of(&mut state, &registry, you, if how == Turning::InTheOtherPlayersTurn { other } else { whose });
    if how == Turning::InTheEndStep {
        before_the_turn_of(&mut state, other);
    }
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
        Turning::TakenInResponse => {
            is_used(&mut state, &registry, &mut expected, coven.keeper, (KEEPER, 1));
            is_taken(&mut state, &registry, &mut expected, olivia.expect("made"), coven.keeper, false);
            assert!(the_same(&everything(&state, &registry), &expected));
            the_top_resolves(&mut state, &registry, &mut expected);
            let of_the_other_player = Coven { others: [Some(coven.theirs), olivia, None, None, None], ..coven };
            is_the_lord(&state, &registry, &mut expected, &of_the_other_player);
        }
        Turning::InTheEndStep => {
            becomes_the_lord(&mut state, &registry, &mut expected, &coven);
            the_upkeep_begins(&mut state, &registry, &mut expected, other);
            has_what_is_printed(&state, &registry, coven.keeper, oracle::printed(LORD));
            is_named(&state, &registry, coven.keeper, LORD, Color::Black);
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
    bloodline_keeper_does_not_transform_for_vampire_cards_that_are_not_on_the_battlefield: bloodline_keeper_transforms((3, Turning::WithVampireCardsElsewhere, 0));
    bloodline_keeper_becomes_lord_of_lineage_in_an_end_step_and_is_still_in_the_next_turn: bloodline_keeper_transforms((4, Turning::InTheEndStep, 0));
    bloodline_keeper_taken_in_response_becomes_its_new_controllers_lord_of_lineage: bloodline_keeper_transforms((4, Turning::TakenInResponse, 0));
    bloodline_keeper_of_the_second_player_taken_in_response_becomes_the_firsts_lord_of_lineage: bloodline_keeper_transforms((4, Turning::TakenInResponse, 1));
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
/// may block it, and does: it is destroyed (510.1c, 704.5g), and its 2 is
/// marked on the Lord (510.1d).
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

// ---------------------------------------------------------------------
// Mikaeus, the Lunarch
// ---------------------------------------------------------------------

const MIKAEUS: &str = "Mikaeus, the Lunarch";

/// The frame the Oracle prints for Mikaeus: "Legendary Creature — Human
/// Cleric", 0/0, for {X}{W}. `oracle::printed` has no card whose cost
/// has {X} in it.
const HIS_FRAME: Printed = Printed {
    cost: &[ManaSymbol::X, ManaSymbol::Colored(Color::White)], basic: false, legendary: true, types: &[CardType::Creature], subtypes: &["Human", "Cleric"],
    power: Some(0), toughness: Some(0), loyalty: None, keywords: &[], for_each_opposing_creature: (0, 0), with_its_own: &[],
};

/// The permanent `id` is Mikaeus as printed, white for his mana cost (CR
/// 202.2), with `counters` +1/+1 counters and no counter of another
/// kind: 0/0 but for them and for the `more` power and toughness other
/// permanents give him (122.1a).
fn is_mikaeus(state: &GameState, registry: &CardRegistry, id: ObjectId, counters: u32, more: i32) {
    has_the_type_line_printed(state, registry, id, HIS_FRAME);
    is_named(state, registry, id, MIKAEUS, Color::White);
    let o = state.get_object(id).expect("still an object");
    assert!(o.counters.len() == usize::from(counters > 0));
    assert!(o.counters.get(&CounterType::PlusOnePlusOne).copied().unwrap_or(0) == counters);
    let size = i32::try_from(counters).expect("a few") + more;
    assert!(state.effective_power(id, registry) == HIS_FRAME.power.map(|p| p + size));
    assert!(state.effective_toughness(id, registry) == HIS_FRAME.toughness.map(|t| t + size));
}

/// Mikaeus in the hand of the player `cast` names, in their own main
/// phase, with one white mana for the {W} of his cost and `rest` mana of
/// the kind `of` in their pool.
fn mikaeus_in_hand(state: &mut GameState, registry: &CardRegistry, card: CardId, cast: Cast, (rest, of): (u32, ManaType)) -> ObjectId {
    in_the_main_phase_of(state, cast.by);
    let spell = state.create_card(card, PlayerId(cast.by), Zone::Hand, registry);
    let pool = &mut state.players[usize::from(cast.by)].mana_pool;
    pool.add(ManaType::White, 1);
    pool.add(of, rest);
    assert!(oracle::cost(MIKAEUS) == HIS_FRAME.cost);
    spell
}

/// `spell`, a card whose mana cost is {X}{W}, cast by the player with
/// priority for an X of `x` with its cost `less` generic mana less, none
/// of which the {W} can take: `x - less` mana of the kind `of` is paid
/// for X and `spare` mana left in their pool. The cast is played as the
/// engine offers it. With any X but 0 to be had the engine then asks its
/// caster for X, no more than that mana and what the cost is less by,
/// before anything is paid or the card has moved (CR 107.3a, 601.2b),
/// and is answered `x`; with none it asks nothing. The spell is then on
/// the stack, its X what was announced (107.3a), the {W} and that much
/// more mana spent and no more (601.2f, 601.2h), and its caster still
/// has priority. `expected` is changed to that, and the whole game is as
/// it says.
fn is_cast_for_x(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, spell: ObjectId, (x, spare, less): (u32, u32, u32), of: ManaType) {
    let caster = state.priority_player.expect("the caster has priority");
    let cast = the_cast(state, registry, spell, Vec::new());
    play(state, registry, &cast);
    if x + spare > 0 {
        match &state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseXFunding { options, is_ability, .. } }) => {
                assert!(*player == caster && *source == spell && !*is_ability);
                assert!(options.max_announceable_x() == x + spare && options.groups.is_empty());
            }
            _ => panic!("the engine asks for X"),
        }
        expected.asked = true;
        assert!(the_same(&everything(state, registry), expected));
        expected.asked = false;
        let mut funds = crate::funding::FundingResponse::default();
        if x > less {
            funds.pool.insert(of, x - less);
        }
        let answer = Action::ResolveChoice { choice: ResolvedChoice::XFunding(funds) };
        play(state, registry, &answer);
        std::mem::forget(answer);
    }
    assert!(state.awaiting_action.is_none() && state.stack.last().and_then(StackEntry::as_spell) == Some(spell));
    assert!(state.get_object(spell).expect("still an object").x_value == Some(x));
    expected.of(spell).zone = Zone::Stack;
    expected.stack += 1;
    expected.players[usize::from(caster.0)].mana = spare;
    assert!(the_same(&everything(state, registry), expected));
    std::mem::forget(cast);
}

/// What his caster has on the battlefield as Mikaeus is cast.
#[derive(Clone, Copy, PartialEq)]
enum Beside {
    NothingOfNote,
    /// Glorious Anthem: "Creatures you control get +1/+1."
    AGloriousAnthem,
    /// Heartless Summoning: "Creature spells you cast cost {2} less to
    /// cast." and "Creatures you control get -1/-1."
    AHeartlessSummoning,
    /// Mentor of the Meek: "Whenever another creature you control with
    /// power 2 or less enters, you may pay {1}. If you do, draw a card."
    AMentorOfTheMeek,
}

/// Mikaeus, the Lunarch, "{X}{W}", "Legendary Creature — Human Cleric"
/// 0/0, "Mikaeus enters with X +1/+1 counters on it.", cast by `cast`
/// for an X of `x` paid with mana of the kind `of`, `spare` mana more in
/// their pool, a 2/2 of each player's on the battlefield and what
/// `beside` says of his caster's.
///
/// The spell is on the stack for {W} and `x` mana more
/// ([`is_cast_for_x`]); each player passes and it resolves. He is on the
/// battlefield under his caster's control, new there this turn (CR
/// 302.6), with the frame the Oracle prints and that many +1/+1 counters
/// (107.3m, 614.1c), no more for the mana not spent on X, which is still
/// in the pool. For an X of 0 he is a 0/0 with no counter, and is put
/// into his owner's graveyard before anyone has priority (704.5f); but
/// with the Anthem he is a 1/1 with none, and stays. With Heartless
/// Summoning the {2} his cost is less by comes off X, the only generic
/// mana in it (118.7a): X is what was announced, two more than the mana
/// paid for it, and he is that many less one. Nothing else of the game
/// has changed: no other creature has a counter.
///
/// He enters with the counters, a 0/0 at no time on the battlefield (CR
/// 603.6d, 614.1c). Mentor of the Meek sees it: "If a creature enters
/// with +1/+1 counters or a continuous effect such as that of Wedding
/// Festivity will apply to the creature on the battlefield, those
/// effects apply when checking to see if Mentor of the Meek's ability
/// will trigger." (ruling of the Mentor's, 2025-01-24). For an X of 3 he
/// enters with a power of 3 and it does not trigger; for an X of 2 it
/// does, and his caster, with no mana to pay {1} with, draws nothing.
fn mikaeus_is_cast((x, spare, of, beside, cast): (u32, u32, ManaType, Beside, Cast)) {
    let (mut registry, mut state, card) = board(Box::new(MikaeusTheLunarch));
    let caster = PlayerId(cast.by);
    a_creature_of(&mut state, &mut registry, A_CREATURE, cast.by);
    a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - cast.by);
    let (more, less) = match beside {
        Beside::NothingOfNote => (0, 0),
        Beside::AGloriousAnthem => {
            let anthems = registry.the_card(Box::new(GloriousAnthem));
            on_the_battlefield(&mut state, &registry, anthems, cast.by);
            (1, 0)
        }
        Beside::AHeartlessSummoning => {
            let summonings = registry.the_card(Box::new(HeartlessSummoning));
            on_the_battlefield(&mut state, &registry, summonings, cast.by);
            (-1, 2)
        }
        Beside::AMentorOfTheMeek => {
            let mentors = registry.the_card(Box::new(MentorOfTheMeek));
            on_the_battlefield(&mut state, &registry, mentors, cast.by);
            (0, 0)
        }
    };
    let spell = mikaeus_in_hand(&mut state, &registry, card, cast, (x - less + spare, of));
    let mut expected = everything(&state, &registry);

    is_cast_for_x(&mut state, &registry, &mut expected, spell, (x, spare, less), of);
    the_top_resolves(&mut state, &registry, &mut expected);

    if x == 0 && more == 0 {
        expected.is_buried(spell, cast.by);
        expected.a_creature_died = true;
        assert!(state.get_object(spell).expect("still an object").counters.is_empty());
    } else {
        let size = Some(i32::try_from(x).expect("a few") + more);
        let seen = expected.of(spell);
        *seen = Seen { zone: Zone::Battlefield, sick: true, counters: x, power_now: size, toughness_now: size, ..*seen };
        is_mikaeus(&state, &registry, spell, x, more);
        assert!(state.get_object(spell).expect("still an object").controller == caster);
    }
    if beside == Beside::AMentorOfTheMeek && x <= 2 {
        expected.stack = 1;
        assert!(the_same(&everything(&state, &registry), &expected));
        the_top_resolves(&mut state, &registry, &mut expected);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    mikaeus_the_lunarch_for_none_dies_at_once: mikaeus_is_cast((0, 0, ManaType::Colorless, Beside::NothingOfNote, FIRST));
    mikaeus_the_lunarch_cast_by_the_second_player_for_none_dies_at_once: mikaeus_is_cast((0, 0, ManaType::Colorless, Beside::NothingOfNote, SECOND));
    mikaeus_the_lunarch_for_none_beside_a_glorious_anthem_enters_with_no_counter: mikaeus_is_cast((0, 0, ManaType::Colorless, Beside::AGloriousAnthem, FIRST));
    mikaeus_the_lunarch_for_one_enters_with_one_counter: mikaeus_is_cast((1, 0, ManaType::Colorless, Beside::NothingOfNote, FIRST));
    mikaeus_the_lunarch_for_three_enters_with_three_counters: mikaeus_is_cast((3, 0, ManaType::Colorless, Beside::NothingOfNote, FIRST));
    mikaeus_the_lunarch_cast_by_the_second_player_for_two_enters_with_two_counters: mikaeus_is_cast((2, 0, ManaType::Colorless, Beside::NothingOfNote, SECOND));
    mikaeus_the_lunarch_for_two_of_white_mana_enters_with_two_counters: mikaeus_is_cast((2, 0, ManaType::White, Beside::NothingOfNote, FIRST));
    mikaeus_the_lunarch_for_one_with_two_mana_to_spare_enters_with_one_counter: mikaeus_is_cast((1, 2, ManaType::Red, Beside::NothingOfNote, FIRST));
    mikaeus_the_lunarch_for_three_beside_heartless_summoning_costs_one_mana_for_x: mikaeus_is_cast((3, 0, ManaType::Colorless, Beside::AHeartlessSummoning, FIRST));
    mikaeus_the_lunarch_for_three_enters_with_a_power_of_three_beside_a_mentor_of_the_meek: mikaeus_is_cast((3, 0, ManaType::Colorless, Beside::AMentorOfTheMeek, FIRST));
    mikaeus_the_lunarch_for_two_enters_with_a_power_of_two_beside_a_mentor_of_the_meek: mikaeus_is_cast((2, 0, ManaType::Colorless, Beside::AMentorOfTheMeek, FIRST));
    mikaeus_the_lunarch_for_none_with_two_mana_to_spare_dies_at_once: mikaeus_is_cast((0, 2, ManaType::Colorless, Beside::NothingOfNote, FIRST));
}

/// Mikaeus, the Lunarch, {X}{W}, with one mana in his caster's pool
/// beyond the {W}. Asked for X, they answer with two mana for it, which
/// is more than they have, and with the white mana, which the {W} is to
/// be paid with: "Unpayable costs can't be paid" (CR 601.2h). Neither is
/// an answer to what was asked: the question stands, and the whole game
/// is as it was as it was put, nothing paid and the card in their hand.
/// They answer with the one, and he enters with one counter.
fn mikaeus_is_not_funded_with_mana_there_is_not(cast: Cast) {
    let (caster, by) = (PlayerId(cast.by), usize::from(cast.by));
    let (registry, mut state, card) = board(Box::new(MikaeusTheLunarch));
    let spell = mikaeus_in_hand(&mut state, &registry, card, cast, (1, ManaType::Colorless));
    let mut expected = everything(&state, &registry);
    let the_spell = the_cast(&state, &registry, spell, Vec::new());
    play(&mut state, &registry, &the_spell);
    let asked = everything(&state, &registry);
    for (of, mana) in [(ManaType::Colorless, 2), (ManaType::White, 1), (ManaType::Colorless, 1)] {
        assert!(matches!(&state.awaiting_action, Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseXFunding { options, .. } })
            if *player == caster && *source == spell && options.max_announceable_x() == 1));
        assert!(the_same(&everything(&state, &registry), &asked));
        let mut funds = crate::funding::FundingResponse::default();
        funds.pool.insert(of, mana);
        let answer = Action::ResolveChoice { choice: ResolvedChoice::XFunding(funds) };
        play(&mut state, &registry, &answer);
        std::mem::forget(answer);
    }
    expected.of(spell).zone = Zone::Stack;
    expected.stack = 1;
    expected.players[by].mana = 0;
    the_top_resolves(&mut state, &registry, &mut expected);
    let seen = expected.of(spell);
    *seen = Seen { zone: Zone::Battlefield, sick: true, counters: 1, power_now: Some(1), toughness_now: Some(1), ..*seen };
    is_mikaeus(&state, &registry, spell, 1, 0);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, the_spell));
}

through_the_stack! {
    mikaeus_the_lunarch_asked_for_x_is_not_paid_for_with_mana_there_is_not: mikaeus_is_not_funded_with_mana_there_is_not(FIRST);
}

/// Mikaeus, the Lunarch, {X}{W}, with a Plains of his caster's untapped
/// and one colourless mana in their pool beside the {W}: the engine
/// offers both for X, no more than 2, and is answered with the Plains
/// alone. It is tapped for the one mana X is (CR 601.2g-h), the
/// colourless mana is still in the pool, and he enters with one counter.
fn mikaeus_is_paid_for_with_a_land(cast: Cast) {
    let (mut registry, mut state, card) = board(Box::new(MikaeusTheLunarch));
    let plains = a_basic_land(&mut state, &mut registry, Basic::Plains, cast.by);
    let spell = mikaeus_in_hand(&mut state, &registry, card, cast, (1, ManaType::Colorless));
    let mut expected = everything(&state, &registry);
    let the_spell = the_cast(&state, &registry, spell, Vec::new());
    play(&mut state, &registry, &the_spell);
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseXFunding { options, .. } }) => {
            assert!(*player == PlayerId(cast.by) && *source == spell && options.max_announceable_x() == 2);
            assert!(options.groups.len() == 1 && options.groups[0].source_ids == [plains] && options.groups[0].name == "Plains");
        }
        _ => panic!("the engine asks for X"),
    }
    let mut funds = crate::funding::FundingResponse::default();
    funds.taps.insert("Plains".into(), 1);
    let answer = Action::ResolveChoice { choice: ResolvedChoice::XFunding(funds) };
    play(&mut state, &registry, &answer);
    expected.of(spell).zone = Zone::Stack;
    expected.of(plains).tapped = true;
    expected.stack = 1;
    expected.players[usize::from(cast.by)].mana = 1;
    assert!(state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));

    the_top_resolves(&mut state, &registry, &mut expected);
    let seen = expected.of(spell);
    *seen = Seen { zone: Zone::Battlefield, sick: true, counters: 1, power_now: Some(1), toughness_now: Some(1), ..*seen };
    is_mikaeus(&state, &registry, spell, 1, 0);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, the_spell, answer));
}

/// Mikaeus, the Lunarch is cast by `cast` for an X of 2 beside their
/// Glorious Anthem, a 3/3; the other player destroys him with Doom Blade,
/// and his caster returns him with Unburial Rites: "Return target
/// creature card from your graveyard to the battlefield." The X that was
/// announced was of the spell he then was (CR 107.3m). He is a new object
/// (400.7), no spell became him, and he enters with no counter, a 1/1.
fn mikaeus_is_returned(cast: Cast) {
    let (mut registry, mut state, card) = board(Box::new(MikaeusTheLunarch));
    let you = PlayerId(cast.by);
    let anthems = registry.the_card(Box::new(GloriousAnthem));
    on_the_battlefield(&mut state, &registry, anthems, cast.by);
    let blade = an_answer(&mut state, &mut registry, Box::new(DoomBlade), 1 - cast.by);
    let rites = an_answer(&mut state, &mut registry, Box::new(UnburialRites), cast.by);
    let mikaeus = mikaeus_in_hand(&mut state, &registry, card, cast, (2, ManaType::Colorless));
    let mut expected = everything(&state, &registry);
    is_cast_for_x(&mut state, &registry, &mut expected, mikaeus, (2, 0, 0), ManaType::Colorless);
    the_top_resolves(&mut state, &registry, &mut expected);
    let seen = expected.of(mikaeus);
    *seen = Seen { zone: Zone::Battlefield, sick: true, counters: 2, power_now: Some(3), toughness_now: Some(3), ..*seen };
    is_mikaeus(&state, &registry, mikaeus, 2, 1);
    nothing_has_triggered(&state, &registry, &expected);

    is_answered_with(&mut state, &registry, &mut expected, (blade, "Doom Blade"), mikaeus);
    expected.is_buried(mikaeus, cast.by);
    expected.a_creature_died = true;
    assert!(the_same(&everything(&state, &registry), &expected));

    mana_for_symbols(&mut state, you, oracle::cost("Unburial Rites"));
    casts(&mut state, &registry, rites, vec![Target::Object(mikaeus)]);
    all_pass(&mut state, &registry);
    expected.leaves_the_graveyard(mikaeus, cast.by);
    let seen = expected.of(mikaeus);
    *seen = Seen { zone: Zone::Battlefield, sick: true, power_now: Some(1), toughness_now: Some(1), ..*seen };
    expected.has_resolved(rites, cast, you);
    is_mikaeus(&state, &registry, mikaeus, 0, 1);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    mikaeus_the_lunarch_for_one_paid_with_a_plains_enters_with_one_counter: mikaeus_is_paid_for_with_a_land(FIRST);
    mikaeus_the_lunarch_cast_by_the_second_player_for_one_paid_with_a_plains_enters_with_one_counter: mikaeus_is_paid_for_with_a_land(SECOND);
    mikaeus_the_lunarch_returned_by_unburial_rites_enters_with_no_counter: mikaeus_is_returned(FIRST);
}

/// Why Mikaeus is not cast.
#[derive(Clone, Copy, PartialEq)]
enum NotCast {
    WithNoMana,
    /// Three mana of no colour, and no white mana among it.
    WithNoWhiteMana,
    /// White mana and two more, in the other player's main phase.
    InTheOtherPlayersTurn,
    /// The same, in his caster's upkeep.
    InHisCastersUpkeep,
    /// The same, in his caster's main phase with an instant of theirs on
    /// the stack.
    WithASpellOnTheStack,
}

/// Mikaeus, the Lunarch, {X}{W}, a creature card with no flash, in the
/// hand of the player `by` names, who has priority. For {W} short of his
/// cost, whatever X would be, or at a time a creature card may not be
/// cast (CR 302.1), the cast is not offered, and played all the same
/// nothing is done (601.2h, 601.3).
fn mikaeus_is_not_cast((why, by): (NotCast, u8)) {
    let (mut registry, mut state, card) = board(Box::new(MikaeusTheLunarch));
    let caster = PlayerId(by);
    let spell = state.create_card(card, caster, Zone::Hand, &registry);
    let answers = AN_INSTANT_CARD.id_in(&mut registry);
    let instant = state.create_card(answers, caster, Zone::Hand, &registry);
    in_the_main_phase_of(&mut state, by);
    match why {
        NotCast::InTheOtherPlayersTurn => has_priority_in_a_main_phase_of(&mut state, &registry, caster, 1 - by),
        NotCast::InHisCastersUpkeep => state.step = Step::Upkeep,
        NotCast::WithASpellOnTheStack => {
            mana_for_symbols(&mut state, caster, AN_INSTANT_CARD.cost.expect("it has one"));
            casts(&mut state, &registry, instant, Vec::new());
        }
        NotCast::WithNoMana | NotCast::WithNoWhiteMana => {}
    }
    let pool = &mut state.players[usize::from(by)].mana_pool;
    match why {
        NotCast::WithNoMana => {}
        NotCast::WithNoWhiteMana => pool.add(ManaType::Colorless, 3),
        _ => {
            pool.add(ManaType::White, 1);
            pool.add(ManaType::Colorless, 2);
        }
    }
    cast_is_refused(&mut state, &registry, spell, Vec::new());
    std::mem::forget((registry, state));
}

through_the_stack! {
    mikaeus_the_lunarch_is_refused_for_no_mana: mikaeus_is_not_cast((NotCast::WithNoMana, 0));
    mikaeus_the_lunarch_is_refused_for_three_mana_none_of_it_white: mikaeus_is_not_cast((NotCast::WithNoWhiteMana, 0));
    mikaeus_the_lunarch_is_refused_in_the_other_players_turn: mikaeus_is_not_cast((NotCast::InTheOtherPlayersTurn, 0));
    mikaeus_the_lunarch_of_the_second_player_is_refused_in_the_first_players_turn: mikaeus_is_not_cast((NotCast::InTheOtherPlayersTurn, 1));
    mikaeus_the_lunarch_is_refused_in_his_casters_upkeep: mikaeus_is_not_cast((NotCast::InHisCastersUpkeep, 0));
    mikaeus_the_lunarch_is_refused_with_a_spell_on_the_stack: mikaeus_is_not_cast((NotCast::WithASpellOnTheStack, 0));
}

/// Which Mikaeus is on the battlefield when another is cast.
#[derive(Clone, Copy, PartialEq)]
enum Legend {
    /// The caster's own, and they keep the new one.
    KeepsTheNew,
    /// The caster's own, and they keep the old one.
    KeepsTheOld,
    /// The other player's.
    TheOtherPlayers,
}

/// "Legendary": a Mikaeus with two +1/+1 counters is on the battlefield
/// and `cast` casts another for an X of 1, which resolves.
///
/// With both under one player's control the engine asks that player
/// which of the two to keep, offering them those and no other, before
/// anyone has priority (CR 704.5j, 704.3); the one they do not choose is
/// put into its owner's graveyard, and the one they choose is as it was.
/// With the other's under the other player's control each player has one,
/// and nothing is asked. Nothing else of the game has changed.
fn mikaeus_is_a_legend((which, cast): (Legend, Cast)) {
    let (mut registry, mut state, card) = board(Box::new(MikaeusTheLunarch));
    let caster = PlayerId(cast.by);
    a_creature_of(&mut state, &mut registry, A_CREATURE, cast.by);
    let old = a_mikaeus(&mut state, &registry, card, 2, if which == Legend::TheOtherPlayers { 1 - cast.by } else { cast.by });
    let new = mikaeus_in_hand(&mut state, &registry, card, cast, (1, ManaType::Colorless));
    let mut expected = everything(&state, &registry);

    is_cast_for_x(&mut state, &registry, &mut expected, new, (1, 0, 0), ManaType::Colorless);
    the_top_resolves(&mut state, &registry, &mut expected);
    let seen = expected.of(new);
    *seen = Seen { zone: Zone::Battlefield, sick: true, counters: 1, power_now: Some(1), toughness_now: Some(1), ..*seen };
    if which != Legend::TheOtherPlayers {
        expected.asked = true;
        assert!(the_same(&everything(&state, &registry), &expected));
        expected.asked = false;
        match &state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTarget { options, optional, effect: PendingEffect::LegendRuleKeep { player: of, .. }, .. }, .. }) => {
                assert!(*player == caster && *of == caster && !*optional && options.len() == 2);
                assert!(options.contains(&Target::Object(old)) && options.contains(&Target::Object(new)));
            }
            _ => panic!("the engine asks which legend to keep"),
        }
        let (kept, buried) = if which == Legend::KeepsTheNew { (new, old) } else { (old, new) };
        let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(Target::Object(kept))) };
        play(&mut state, &registry, &answer);
        std::mem::forget(answer);
        to_the_next_decision(&mut state, &registry);
        expected.is_buried(buried, cast.by);
        expected.a_creature_died = true;
        is_mikaeus(&state, &registry, kept, if which == Legend::KeepsTheNew { 1 } else { 2 }, 0);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    mikaeus_the_lunarch_beside_another_is_kept_and_the_other_put_into_the_graveyard: mikaeus_is_a_legend((Legend::KeepsTheNew, FIRST));
    mikaeus_the_lunarch_beside_another_is_put_into_the_graveyard_and_the_other_kept: mikaeus_is_a_legend((Legend::KeepsTheOld, FIRST));
    mikaeus_the_lunarch_of_the_second_player_beside_another_of_theirs_is_kept: mikaeus_is_a_legend((Legend::KeepsTheNew, SECOND));
    mikaeus_the_lunarch_beside_the_other_players_stays: mikaeus_is_a_legend((Legend::TheOtherPlayers, FIRST));
}

/// Mikaeus on the battlefield under the player `whose` names, there
/// since before this turn, with `counters` +1/+1 counters on him.
fn a_mikaeus(state: &mut GameState, registry: &CardRegistry, card: CardId, counters: u32, whose: u8) -> ObjectId {
    let id = on_the_battlefield(state, registry, card, whose);
    if counters > 0 {
        state.get_object_mut(id).expect("just created").counters.insert(CounterType::PlusOnePlusOne, counters);
    }
    is_mikaeus(state, registry, id, counters, 0);
    id
}

/// How a row of [`mikaeus_grows`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Growing {
    InHisControllersTurn,
    InTheOtherPlayersTurn,
    /// The other player casts Doom Blade at him with the ability on the
    /// stack.
    DestroyedInResponse,
    /// The other player gains control of him with the ability on the
    /// stack ([`is_taken`]).
    TakenInResponse,
    /// The other player, in their turn, casts Lightning Bolt at him, and
    /// his controller activates the ability in response.
    InResponseToLightningBolt,
    WhenTapped,
    TheTurnHeArrives,
}

/// "{T}: Put a +1/+1 counter on Mikaeus.", of a Mikaeus with `counters`
/// +1/+1 counters under the player `whose` names, a 2/2 of each
/// player's beside him; with no counter he has a Glorious Anthem of his
/// controller's to live by, a 1/1 (CR 704.5f).
///
/// His controller has priority in either player's main phase and is
/// offered both his abilities, or with no counter to remove only this
/// one; played, it is on the stack and he is tapped (602.2b, 601.2h);
/// resolved, he has one +1/+1 counter more and is that much larger
/// (122.1a, 613.4c). No other creature gets one. Tapped, he is offered
/// neither ability again.
///
/// Destroyed in response, his card in the graveyard is a new object with
/// no counter, and gets none (400.7); taken by the other player in
/// response, he gets the counter and they have it (113.7a). And used in
/// response to a Lightning Bolt a Mikaeus with three counters has four
/// when it deals him 3 damage, and is not destroyed (704.5g).
///
/// Neither ability is offered, and played all the same nothing changes,
/// with him tapped (107.5) or in the turn he came under his controller's
/// control (302.6, 602.5a).
fn mikaeus_grows((counters, how, whose): (u32, Growing, u8)) {
    let (mut registry, mut state, card) = board(Box::new(MikaeusTheLunarch));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let mikaeus = a_mikaeus(&mut state, &registry, card, counters, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    if counters == 0 {
        let anthems = registry.the_card(Box::new(GloriousAnthem));
        on_the_battlefield(&mut state, &registry, anthems, whose);
    }
    let blade = an_answer(&mut state, &mut registry, Box::new(DoomBlade), other);
    let bolt = an_answer(&mut state, &mut registry, Box::new(LightningBolt), other);
    let o = state.get_object_mut(mikaeus).expect("just created");
    o.tapped = how == Growing::WhenTapped;
    o.summoning_sick = how == Growing::TheTurnHeArrives;
    let more = i32::from(counters == 0);
    is_mikaeus(&state, &registry, mikaeus, counters, more);
    let olivia = (how == Growing::TakenInResponse).then(|| an_olivia(&mut state, &mut registry, other));

    if how == Growing::InResponseToLightningBolt {
        has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(other), other);
        mana_for_symbols(&mut state, PlayerId(other), oracle::cost("Lightning Bolt"));
        let mut expected = everything(&state, &registry);
        casts(&mut state, &registry, bolt, vec![Target::Object(mikaeus)]);
        comes_to_have_priority(&mut state, &registry, you);
        expected.of(bolt).zone = Zone::Stack;
        expected.stack = 1;
        expected.players[usize::from(other)].mana = 0;
        expected.of(mikaeus).tapped = true;
        is_used(&mut state, &registry, &mut expected, mikaeus, (MIKAEUS, 0));
        the_top_resolves(&mut state, &registry, &mut expected);
        has_counters_more(&state, &mut expected, mikaeus, 1);
        assert!(the_same(&everything(&state, &registry), &expected));
        the_top_resolves(&mut state, &registry, &mut expected);
        expected.has_resolved(bolt, Cast { by: other, flashback: false }, PlayerId(other));
        expected.of(mikaeus).damage = 3;
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    }

    has_priority_in_a_main_phase_of(&mut state, &registry, you, if how == Growing::InTheOtherPlayersTurn { other } else { whose });
    let mut expected = everything(&state, &registry);
    if how == Growing::WhenTapped || how == Growing::TheTurnHeArrives {
        is_refused(&mut state, &registry, mikaeus, 0, &[]);
        is_refused(&mut state, &registry, mikaeus, 1, &[]);
        std::mem::forget((registry, state));
        return;
    }
    is_offered_exactly(&state, &registry, mikaeus, if counters == 0 { &[0] } else { &[0, 1] });
    expected.of(mikaeus).tapped = true;
    is_used(&mut state, &registry, &mut expected, mikaeus, (MIKAEUS, 0));
    if how == Growing::DestroyedInResponse {
        is_answered_with(&mut state, &registry, &mut expected, (blade, "Doom Blade"), mikaeus);
        expected.is_buried(mikaeus, whose);
        expected.a_creature_died = true;
        assert!(the_same(&everything(&state, &registry), &expected));
    }
    if let Some(olivia) = olivia {
        is_taken(&mut state, &registry, &mut expected, olivia, mikaeus, true);
        assert!(the_same(&everything(&state, &registry), &expected));
    }
    the_top_resolves(&mut state, &registry, &mut expected);
    if how == Growing::DestroyedInResponse {
        assert!(state.get_object(mikaeus).expect("still an object").counters.is_empty());
    } else {
        has_counters_more(&state, &mut expected, mikaeus, 1);
        if olivia.is_none() {
            is_mikaeus(&state, &registry, mikaeus, counters + 1, more);
        }
    }
    nothing_has_triggered(&state, &registry, &expected);
    if state.priority_player == Some(you) {
        is_offered_exactly(&state, &registry, mikaeus, &[]);
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    mikaeus_the_lunarch_puts_a_counter_on_himself: mikaeus_grows((1, Growing::InHisControllersTurn, 0));
    mikaeus_the_lunarch_of_the_second_player_puts_a_counter_on_himself: mikaeus_grows((2, Growing::InHisControllersTurn, 1));
    mikaeus_the_lunarch_with_no_counter_puts_one_on_himself: mikaeus_grows((0, Growing::InHisControllersTurn, 0));
    mikaeus_the_lunarch_puts_a_counter_on_himself_in_the_other_players_turn: mikaeus_grows((1, Growing::InTheOtherPlayersTurn, 0));
    mikaeus_the_lunarch_destroyed_in_response_gets_no_counter: mikaeus_grows((1, Growing::DestroyedInResponse, 0));
    mikaeus_the_lunarch_taken_in_response_gets_his_counter_all_the_same: mikaeus_grows((2, Growing::TakenInResponse, 0));
    mikaeus_the_lunarch_grows_out_of_reach_of_a_lightning_bolt: mikaeus_grows((3, Growing::InResponseToLightningBolt, 0));
    mikaeus_the_lunarch_tapped_is_offered_neither_ability: mikaeus_grows((1, Growing::WhenTapped, 0));
    mikaeus_the_lunarch_is_offered_neither_ability_the_turn_he_arrives: mikaeus_grows((1, Growing::TheTurnHeArrives, 0));
}

/// How a row of [`mikaeus_gives`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Giving {
    /// In his controller's main phase, with two counters.
    InHisControllersTurn,
    InTheOtherPlayersTurn,
    /// With one counter: he pays it, and is a 0/0.
    HisLastCounter,
    /// The same, of a Mikaeus the other player owns.
    HisLastCounterOfTheOtherPlayersCard,
    /// The other player casts Doom Blade at him with the ability on the
    /// stack.
    DestroyedInResponse,
    /// The other player gains control of him with the ability on the
    /// stack ([`is_taken`]); he has three counters.
    TakenInResponse,
    /// The other player casts Doom Blade at the first of the others with
    /// the ability on the stack.
    AnotherDestroyedInResponse,
    /// His controller casts Ambush Viper with the ability on the stack.
    AnotherArrivesInResponse,
    /// With no counter, and a Glorious Anthem to live by.
    WithNoCounter,
    /// The same, with a hatchling counter on him.
    WithACounterOfAnotherKind,
}

/// "{T}, Remove a +1/+1 counter from Mikaeus: Put a +1/+1 counter on
/// each other creature you control.", of a Mikaeus with two counters
/// unless the row says otherwise under the player `whose` names. They
/// control the first `others` of a 2/2, a 1/1 token and a tapped Human
/// that is new this turn, and an artifact; the other player controls a
/// 2/2.
///
/// His controller has priority in either player's main phase and is
/// offered the ability; played, it is on the stack, he is tapped and one
/// counter is gone from him, before it resolves (CR 602.1a, 601.2h);
/// resolved, each other creature they control has one +1/+1 counter, and
/// he, the artifact and the other player's creature have none of it.
///
/// His last counter removed he is a 0/0 and is put into his owner's
/// graveyard before anyone has priority (704.5f); the ability resolves
/// without him (113.7a), and "you" is the player who activated it
/// (602.2a), though the card be the other player's. So it does with him
/// destroyed in response, or taken by the other player: it is still the
/// creatures of the player who activated it that get a counter. Which
/// creatures those are is looked at as it resolves (608.2h): one
/// destroyed in response gets no counter in its graveyard, and one that
/// arrived in response, with flash, gets one.
///
/// With no counter on him the cost can't be paid (118.3): the ability is
/// not offered, and played all the same nothing changes. So it is with a
/// counter on him that is no +1/+1 counter (122.1).
fn mikaeus_gives((others, how, whose): (usize, Giving, u8)) {
    let (mut registry, mut state, card) = board(Box::new(MikaeusTheLunarch));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let owner = if how == Giving::HisLastCounterOfTheOtherPlayersCard { other } else { whose };
    let counters = match how {
        Giving::WithNoCounter | Giving::WithACounterOfAnotherKind => 0,
        Giving::HisLastCounter | Giving::HisLastCounterOfTheOtherPlayersCard => 1,
        Giving::TakenInResponse => 3,
        _ => 2,
    };
    let mikaeus = a_mikaeus(&mut state, &registry, card, counters, owner);
    state.get_object_mut(mikaeus).expect("just created").controller = you;
    let mut there = [None; 4];
    if others > 0 {
        there[0] = Some(a_creature_of(&mut state, &mut registry, A_CREATURE, whose));
    }
    if others > 1 {
        let made = state.create_token("Plain Token", you, 1, 1, Vec::new(), vec![CardType::Creature], Vec::new(), &registry);
        there[1] = Some(made[0]);
        std::mem::forget(made);
    }
    if others > 2 {
        let human = a_creature_of(&mut state, &mut registry, A_HUMAN, whose);
        let o = state.get_object_mut(human).expect("just created");
        (o.tapped, o.summoning_sick) = (true, true);
        there[2] = Some(human);
    }
    a_permanent(&mut state, &mut registry, Permanent::Artifact, (whose, whose));
    a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    let blade = an_answer(&mut state, &mut registry, Box::new(DoomBlade), other);
    let viper = an_answer(&mut state, &mut registry, Box::new(AmbushViper), whose);
    let olivia = (how == Giving::TakenInResponse).then(|| an_olivia(&mut state, &mut registry, other));
    let cannot_pay = how == Giving::WithNoCounter || how == Giving::WithACounterOfAnotherKind;
    if cannot_pay {
        let anthems = registry.the_card(Box::new(GloriousAnthem));
        on_the_battlefield(&mut state, &registry, anthems, whose);
    }
    if how == Giving::WithACounterOfAnotherKind {
        state.get_object_mut(mikaeus).expect("just created").counters.insert(CounterType::Hatchling, 1);
    }
    has_priority_in_a_main_phase_of(&mut state, &registry, you, if how == Giving::InTheOtherPlayersTurn { other } else { whose });
    if cannot_pay {
        is_refused(&mut state, &registry, mikaeus, 1, &[0]);
        std::mem::forget((registry, state));
        return;
    }
    is_offered_exactly(&state, &registry, mikaeus, &[0, 1]);
    let mut expected = everything(&state, &registry);

    expected.of(mikaeus).tapped = true;
    expected.of(mikaeus).counters -= 1;
    changes_size(&mut expected, mikaeus, -1);
    is_used(&mut state, &registry, &mut expected, mikaeus, (MIKAEUS, 1));
    is_mikaeus(&state, &registry, mikaeus, counters - 1, 0);
    match how {
        Giving::HisLastCounter | Giving::HisLastCounterOfTheOtherPlayersCard => {
            to_the_next_decision(&mut state, &registry);
            expected.is_buried(mikaeus, owner);
            expected.a_creature_died = true;
        }
        Giving::DestroyedInResponse => {
            is_answered_with(&mut state, &registry, &mut expected, (blade, "Doom Blade"), mikaeus);
            expected.is_buried(mikaeus, owner);
            expected.a_creature_died = true;
        }
        Giving::TakenInResponse => is_taken(&mut state, &registry, &mut expected, olivia.expect("made"), mikaeus, true),
        Giving::AnotherDestroyedInResponse => {
            let dead = there[0].take().expect("made");
            is_answered_with(&mut state, &registry, &mut expected, (blade, "Doom Blade"), dead);
            expected.is_buried(dead, whose);
            expected.a_creature_died = true;
        }
        Giving::AnotherArrivesInResponse => {
            mana_for_symbols(&mut state, you, oracle::cost("Ambush Viper"));
            casts(&mut state, &registry, viper, Vec::new());
            all_pass(&mut state, &registry);
            is_there_as_printed(&state, &registry, viper, oracle::printed("Ambush Viper"), you);
            *expected.of(viper) = oracle::printed("Ambush Viper").on_the_battlefield(*expected.of(viper), 1);
            there[3] = Some(viper);
        }
        _ => {}
    }
    assert!(state.stack.len() == 1 && state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));

    the_top_resolves(&mut state, &registry, &mut expected);
    for creature in there.iter().flatten() {
        has_counters_more(&state, &mut expected, *creature, 1);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    mikaeus_the_lunarch_puts_a_counter_on_each_other_creature_of_his_controllers: mikaeus_gives((3, Giving::InHisControllersTurn, 0));
    mikaeus_the_lunarch_of_the_second_player_puts_a_counter_on_each_other_creature_of_theirs: mikaeus_gives((3, Giving::InHisControllersTurn, 1));
    mikaeus_the_lunarch_puts_a_counter_on_the_one_other_creature_of_his_controllers: mikaeus_gives((1, Giving::InHisControllersTurn, 0));
    mikaeus_the_lunarch_with_no_other_creature_puts_a_counter_on_none: mikaeus_gives((0, Giving::InHisControllersTurn, 0));
    mikaeus_the_lunarch_puts_a_counter_on_each_other_creature_in_the_other_players_turn: mikaeus_gives((2, Giving::InTheOtherPlayersTurn, 0));
    mikaeus_the_lunarch_gives_his_last_counter_and_dies_of_it: mikaeus_gives((2, Giving::HisLastCounter, 0));
    mikaeus_the_lunarch_of_the_second_player_gives_his_last_counter_and_dies_of_it: mikaeus_gives((2, Giving::HisLastCounter, 1));
    mikaeus_the_lunarch_gives_his_last_counter_to_the_creatures_of_the_player_who_controlled_him: mikaeus_gives((2, Giving::HisLastCounterOfTheOtherPlayersCard, 0));
    mikaeus_the_lunarch_destroyed_in_response_puts_a_counter_on_each_other_creature: mikaeus_gives((2, Giving::DestroyedInResponse, 0));
    mikaeus_the_lunarch_taken_in_response_puts_a_counter_on_each_creature_of_the_player_who_activated_it: mikaeus_gives((2, Giving::TakenInResponse, 0));
    mikaeus_the_lunarch_puts_no_counter_on_a_creature_destroyed_in_response: mikaeus_gives((2, Giving::AnotherDestroyedInResponse, 0));
    mikaeus_the_lunarch_puts_a_counter_on_a_creature_that_arrives_in_response: mikaeus_gives((1, Giving::AnotherArrivesInResponse, 0));
    mikaeus_the_lunarch_with_no_counter_to_remove_gives_none: mikaeus_gives((1, Giving::WithNoCounter, 0));
    mikaeus_the_lunarch_with_a_counter_of_another_kind_gives_none: mikaeus_gives((1, Giving::WithACounterOfAnotherKind, 0));
}

/// Neither ability of Mikaeus's says "Activate only once each turn": in a
/// turn of the player `whose` names they use the `n`th he prints, he is
/// untapped by a Village Bell-Ringer ([`is_untapped_by`]), is offered both
/// again, and they use the same one again (CR 117.1b). He has two
/// counters and a 2/2 beside him. His first puts two more on him; his
/// second takes both from him, and puts two on the 2/2 and one on the
/// Bell-Ringer, which was not there for the first. With none left he is a
/// 0/0, and is put into his owner's graveyard before the last ability
/// resolves (704.5f).
fn mikaeus_is_used_again((n, whose): (usize, u8)) {
    let (mut registry, mut state, card) = board(Box::new(MikaeusTheLunarch));
    let mikaeus = a_mikaeus(&mut state, &registry, card, 2, whose);
    let beside = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let ringer = an_answer(&mut state, &mut registry, Box::new(VillageBellRinger), whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);
    for time in 0..2 {
        is_offered_exactly(&state, &registry, mikaeus, &[0, 1]);
        expected.of(mikaeus).tapped = true;
        if n == 1 {
            expected.of(mikaeus).counters -= 1;
            changes_size(&mut expected, mikaeus, -1);
        }
        is_used(&mut state, &registry, &mut expected, mikaeus, (MIKAEUS, n));
        if n == 1 && time == 1 {
            to_the_next_decision(&mut state, &registry);
            expected.is_buried(mikaeus, whose);
            expected.a_creature_died = true;
            assert!(the_same(&everything(&state, &registry), &expected));
        }
        the_top_resolves(&mut state, &registry, &mut expected);
        if n == 0 {
            has_counters_more(&state, &mut expected, mikaeus, 1);
        } else {
            has_counters_more(&state, &mut expected, beside, 1);
            if time == 1 {
                has_counters_more(&state, &mut expected, ringer, 1);
            }
        }
        nothing_has_triggered(&state, &registry, &expected);
        if time == 0 {
            is_untapped_by(&mut state, &registry, &mut expected, ringer, mikaeus);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    mikaeus_the_lunarch_puts_another_counter_on_himself_once_untapped: mikaeus_is_used_again((0, 0));
    mikaeus_the_lunarch_puts_another_counter_on_each_other_creature_once_untapped: mikaeus_is_used_again((1, 0));
    mikaeus_the_lunarch_of_the_second_player_puts_another_counter_on_each_other_creature_once_untapped: mikaeus_is_used_again((1, 1));
}

// ---------------------------------------------------------------------
// Ludevic's Test Subject // Ludevic's Abomination
// ---------------------------------------------------------------------

const EGG: &str = "Ludevic's Test Subject";
const ABOMINATION: &str = "Ludevic's Abomination";

/// Ludevic's Test Subject on the battlefield, `owner`'s card under the
/// player `whose` names, there since before this turn, with so many
/// hatchling counters on it and so many +1/+1 counters.
fn a_test_subject(state: &mut GameState, registry: &CardRegistry, card: CardId, (hatchlings, growths): (u32, u32), (owner, whose): (u8, u8)) -> ObjectId {
    let egg = on_the_battlefield(state, registry, card, owner);
    has_what_is_printed(state, registry, egg, oracle::printed(EGG));
    is_named(state, registry, egg, EGG, Color::Blue);
    let o = state.get_object_mut(egg).expect("just created");
    o.controller = PlayerId(whose);
    if hatchlings > 0 {
        o.counters.insert(CounterType::Hatchling, hatchlings);
    }
    if growths > 0 {
        o.counters.insert(CounterType::PlusOnePlusOne, growths);
    }
    egg
}

/// The permanent `egg` has that many hatchling counters and that many
/// +1/+1 counters, and no counter of another kind; and it is the front
/// face the Oracle prints, or if `hatched` the back face: Ludevic's
/// Abomination, blue by the colour indicator the Oracle has for it (CR
/// 204.2), "Creature — Lizard Horror" 13/13 with trample, with no
/// defender and none of the front's characteristics (712.6d).
/// `expected` is changed to that, and the whole game is as it says.
fn is_the_test_subject(state: &GameState, registry: &CardRegistry, expected: &mut Everything, egg: ObjectId, (hatchlings, growths): (u32, u32), hatched: bool) {
    let name = if hatched { ABOMINATION } else { EGG };
    let printed = oracle::printed(name);
    has_the_type_line_printed(state, registry, egg, printed);
    is_named(state, registry, egg, name, Color::Blue);
    let o = state.get_object(egg).expect("still an object");
    assert!(o.counters.get(&CounterType::Hatchling).copied().unwrap_or(0) == hatchlings);
    assert!(o.counters.get(&CounterType::PlusOnePlusOne).copied().unwrap_or(0) == growths);
    assert!(o.counters.len() == usize::from(hatchlings > 0) + usize::from(growths > 0));
    let more = i32::try_from(growths).expect("a few");
    let seen = expected.of(egg);
    *seen = Seen {
        transformed: hatched, counters: hatchlings + growths,
        power_now: printed.power.map(|p| p + more), toughness_now: printed.toughness.map(|t| t + more), ..*seen
    };
    assert!(state.stack.len() == expected.stack && state.awaiting_action.is_none());
    assert!(the_same(&everything(state, registry), expected));
}

/// How a row of [`ludevics_test_subject`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Egg {
    InItsControllersTurn,
    InTheOtherPlayersTurn,
    /// The card is the other player's.
    OfTheOtherPlayersCard,
    WhenTapped,
    TheTurnItArrives,
    /// In its controller's end step, and it is looked at again in the
    /// other player's upkeep.
    InTheEndStep,
    /// The other player casts Doom Blade at it with the ability on the
    /// stack.
    DestroyedInResponse,
    /// The other player gains control of it with the ability on the stack
    /// ([`is_taken`]).
    TakenInResponse,
    ForOneManaLess,
    ForManaOfNoColour,
}

/// "{1}{U}: Put a hatchling counter on this creature. Then if there are
/// five or more hatchling counters on it, remove all of them and
/// transform it.", of a Ludevic's Test Subject under the player `whose`
/// names with `hatchlings` hatchling counters and `growths` +1/+1
/// counters on it, a 2/2 of each player's beside it.
///
/// Its controller has priority in either player's main phase, with
/// {1}{U} in their pool, and is offered the ability; played, it is on
/// the stack and that mana is spent; each player passes and it resolves.
/// Up to three counters are one more, and nothing else has changed. With
/// four or more there are five or more once the counter is put, and none
/// after: all are removed and the creature is transformed
/// ([`is_the_test_subject`]). Only hatchling counters are counted, and
/// only they are removed: four +1/+1 counters are none of the five, and
/// one is on the Abomination still, a 14/14 for it. The Abomination has
/// no such ability (CR 712.6d): with {1}{U} in the pool again nothing is
/// offered.
///
/// There is no {T} in its cost: it is activated tapped, staying so, and
/// the turn it arrives. It is not offered, and played all the same
/// nothing changes, for one mana less, nor for two mana of no colour
/// (601.2h). Destroyed in response, its card in the graveyard is a new
/// object that gets no counter and does not transform (400.7). It
/// transforms and stays so: in the turn after it is the Abomination
/// still, with no counter.
///
/// Taken by the other player in response, "this creature" is that
/// permanent still (113.7a): the counter is put, and with four on it
/// already it transforms under its new controller. "Any effects that
/// applied to that permanent will continue to apply to it." (701.27c):
/// Olivia made it a Vampire to take it, and the Abomination is a Lizard,
/// a Horror and a Vampire; and the 1 damage she dealt it is on it yet.
fn ludevics_test_subject((hatchlings, growths, how, whose): (u32, u32, Egg, u8)) {
    let (mut registry, mut state, card) = board(Box::new(LudevicsTestSubject));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let owner = if how == Egg::OfTheOtherPlayersCard { other } else { whose };
    let egg = a_test_subject(&mut state, &registry, card, (hatchlings, growths), (owner, whose));
    a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    let blade = an_answer(&mut state, &mut registry, Box::new(DoomBlade), other);
    let o = state.get_object_mut(egg).expect("just created");
    o.tapped = how == Egg::WhenTapped;
    o.summoning_sick = how == Egg::TheTurnItArrives;
    let olivia = (how == Egg::TakenInResponse).then(|| an_olivia(&mut state, &mut registry, other));
    has_priority_in_a_main_phase_of(&mut state, &registry, you, if how == Egg::InTheOtherPlayersTurn { other } else { whose });
    if how == Egg::InTheEndStep {
        before_the_turn_of(&mut state, other);
    }
    let its_cost = oracle::ability_cost(EGG, 0);
    if how == Egg::ForOneManaLess || how == Egg::ForManaOfNoColour {
        if how == Egg::ForOneManaLess {
            mana_for_one_less(&mut state, you, its_cost);
        } else {
            mana_of_no_colour(&mut state, you, its_cost);
        }
        is_refused(&mut state, &registry, egg, 0, &[]);
        std::mem::forget((registry, state));
        return;
    }
    let mut expected = everything(&state, &registry);

    is_used(&mut state, &registry, &mut expected, egg, (EGG, 0));
    if how == Egg::DestroyedInResponse {
        is_answered_with(&mut state, &registry, &mut expected, (blade, "Doom Blade"), egg);
        expected.is_buried(egg, owner);
        expected.a_creature_died = true;
        assert!(the_same(&everything(&state, &registry), &expected));
    }
    if let Some(olivia) = olivia {
        is_taken(&mut state, &registry, &mut expected, olivia, egg, true);
        assert!(the_same(&everything(&state, &registry), &expected));
    }
    the_top_resolves(&mut state, &registry, &mut expected);
    let hatched = hatchlings >= 4;
    if how == Egg::DestroyedInResponse {
        assert!(state.get_object(egg).expect("still an object").counters.is_empty());
    } else if how == Egg::TakenInResponse {
        is_named(&state, &registry, egg, if hatched { ABOMINATION } else { EGG }, Color::Blue);
        let its_types = state.subtypes_of(egg, &registry);
        assert!(its_types.len() == 3 && its_types.iter().any(|s| s == "Lizard") && its_types.iter().any(|s| s == "Vampire"));
        assert!(its_types.iter().any(|s| s == if hatched { "Horror" } else { "Egg" }));
        std::mem::forget(its_types);
        for keyword in Keyword::ALL {
            assert!(state.has_keyword(egg, keyword, &registry) == (keyword == if hatched { Keyword::Trample } else { Keyword::Defender }));
        }
        let counters = if hatched { 0 } else { hatchlings + 1 };
        let o = state.get_object(egg).expect("still an object");
        assert!(o.counters.get(&CounterType::Hatchling).copied().unwrap_or(0) == counters && o.counters.len() == usize::from(!hatched));
        let (power, toughness) = if hatched { (13, 13) } else { (0, 3) };
        let seen = expected.of(egg);
        *seen = Seen { transformed: hatched, counters, power_now: Some(power), toughness_now: Some(toughness), ..*seen };
    } else if how == Egg::InTheEndStep {
        is_the_test_subject(&state, &registry, &mut expected, egg, (0, growths), true);
        the_upkeep_begins(&mut state, &registry, &mut expected, other);
        is_the_test_subject(&state, &registry, &mut expected, egg, (0, growths), true);
    } else {
        is_the_test_subject(&state, &registry, &mut expected, egg, (if hatched { 0 } else { hatchlings + 1 }, growths), hatched);
        comes_to_have_priority(&mut state, &registry, you);
        mana_for_symbols(&mut state, you, its_cost);
        if hatched {
            is_refused(&mut state, &registry, egg, 0, &[]);
        } else {
            is_offered_exactly(&state, &registry, egg, &[0]);
        }
        state.players[usize::from(whose)].mana_pool.empty();
        expected.priority = Some(you);
    }
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    ludevics_test_subject_with_no_counter_gets_a_hatchling_counter: ludevics_test_subject((0, 0, Egg::InItsControllersTurn, 0));
    ludevics_test_subject_of_the_second_player_gets_a_hatchling_counter: ludevics_test_subject((0, 0, Egg::InItsControllersTurn, 1));
    ludevics_test_subject_with_three_counters_has_four_and_does_not_transform: ludevics_test_subject((3, 0, Egg::InItsControllersTurn, 0));
    ludevics_test_subject_with_four_counters_loses_all_and_transforms: ludevics_test_subject((4, 0, Egg::InItsControllersTurn, 0));
    ludevics_test_subject_of_the_second_player_with_four_counters_loses_all_and_transforms: ludevics_test_subject((4, 0, Egg::InItsControllersTurn, 1));
    ludevics_test_subject_with_six_counters_loses_all_and_transforms: ludevics_test_subject((6, 0, Egg::InItsControllersTurn, 0));
    ludevics_test_subject_with_four_growth_counters_does_not_transform: ludevics_test_subject((0, 4, Egg::InItsControllersTurn, 0));
    ludevics_test_subject_transforms_and_keeps_its_growth_counter: ludevics_test_subject((4, 1, Egg::InItsControllersTurn, 0));
    ludevics_test_subject_gets_a_hatchling_counter_in_the_other_players_turn: ludevics_test_subject((1, 0, Egg::InTheOtherPlayersTurn, 0));
    ludevics_test_subject_transforms_in_the_other_players_turn: ludevics_test_subject((4, 0, Egg::InTheOtherPlayersTurn, 0));
    ludevics_test_subject_that_is_the_other_players_card_transforms: ludevics_test_subject((4, 0, Egg::OfTheOtherPlayersCard, 0));
    ludevics_test_subject_tapped_transforms: ludevics_test_subject((4, 0, Egg::WhenTapped, 0));
    ludevics_test_subject_transforms_the_turn_it_arrives: ludevics_test_subject((4, 0, Egg::TheTurnItArrives, 0));
    ludevics_test_subject_destroyed_in_response_gets_no_counter: ludevics_test_subject((0, 0, Egg::DestroyedInResponse, 0));
    ludevics_test_subject_with_four_counters_destroyed_in_response_does_not_transform: ludevics_test_subject((4, 0, Egg::DestroyedInResponse, 0));
    ludevics_test_subject_taken_in_response_transforms_under_its_new_controller: ludevics_test_subject((4, 0, Egg::TakenInResponse, 0));
    ludevics_test_subject_of_the_second_player_taken_in_response_transforms_under_its_new_controller: ludevics_test_subject((4, 0, Egg::TakenInResponse, 1));
    ludevics_test_subject_taken_in_response_gets_its_counter_under_its_new_controller: ludevics_test_subject((1, 0, Egg::TakenInResponse, 0));
    ludevics_test_subject_transforms_in_an_end_step_and_is_the_abomination_in_the_next_turn: ludevics_test_subject((4, 0, Egg::InTheEndStep, 0));
    ludevics_test_subject_gets_no_counter_for_one_mana_less: ludevics_test_subject((4, 0, Egg::ForOneManaLess, 0));
    ludevics_test_subject_gets_no_counter_for_mana_of_no_colour: ludevics_test_subject((4, 0, Egg::ForManaOfNoColour, 0));
}

a_colour_short! { Blue
    ludevics_test_subject_gets_no_counter_with_colourless_for_its_blue: ludevics_test_subject((4, 0, Egg::ForOneManaLess, 0));
}

/// Ludevic's Test Subject with `hatchlings` hatchling counters, under
/// the player `whose` names, who activates its ability once for each of
/// `after`: each once the one before has resolved, or, if `held`, all of
/// them before any resolves. `after` has the hatchling counters on it as
/// each resolves, in order, and whether it has transformed by then.
///
/// The ability resolves the same whichever face is up: once it has
/// transformed, "this creature" is still that permanent (CR 701.27c,
/// 712.15), and gets a hatchling counter for each activation left on the
/// stack (113.7a). With five on it again all of them are removed, and
/// "transform it" is ignored, the creature having transformed since that
/// activation was put onto the stack (701.27g): it stays Ludevic's
/// Abomination.
fn ludevics_test_subject_again_and_again((hatchlings, held, after, whose): (u32, bool, &'static [(u32, bool)], u8)) {
    let (registry, mut state, card) = board(Box::new(LudevicsTestSubject));
    let egg = a_test_subject(&mut state, &registry, card, (hatchlings, 0), (whose, whose));
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);
    if held {
        for _ in after {
            is_used(&mut state, &registry, &mut expected, egg, (EGG, 0));
        }
    }
    for (counters, hatched) in after {
        if !held {
            is_used(&mut state, &registry, &mut expected, egg, (EGG, 0));
        }
        the_top_resolves(&mut state, &registry, &mut expected);
        is_the_test_subject(&state, &registry, &mut expected, egg, (*counters, 0), *hatched);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    ludevics_test_subject_activated_five_times_transforms_at_the_fifth: ludevics_test_subject_again_and_again((0, false, &[(1, false), (2, false), (3, false), (4, false), (0, true)], 0));
    ludevics_test_subject_of_the_second_player_activated_five_times_transforms_at_the_fifth: ludevics_test_subject_again_and_again((0, false, &[(1, false), (2, false), (3, false), (4, false), (0, true)], 1));
    ludevics_test_subject_with_two_activations_on_the_stack_gets_two_counters: ludevics_test_subject_again_and_again((0, true, &[(1, false), (2, false)], 0));
    ludevics_test_subject_with_an_activation_on_the_stack_when_it_transforms_gets_its_counter_as_the_abomination: ludevics_test_subject_again_and_again((4, true, &[(0, true), (1, true)], 0));
    ludevics_test_subject_with_five_activations_on_the_stack_when_it_transforms_stays_the_abomination: ludevics_test_subject_again_and_again((4, true, &[(0, true), (1, true), (2, true), (3, true), (4, true), (0, true)], 0));
}

/// What Ludevic's Abomination meets as it attacks.
#[derive(Clone, Copy, PartialEq)]
enum Meets {
    Nothing,
    /// A 2/2 blocks it, and it assigns that creature lethal damage and
    /// the rest to the player.
    ACreature,
    /// A 2/2 blocks it, and it assigns that creature all its damage.
    ACreatureThatIsAssignedAll,
    /// A 2/6 blocks it, and it assigns that creature lethal damage and
    /// the rest to the player.
    AWall,
}

/// Ludevic's Abomination, 13/13 with "Trample", attacks for the player
/// `whose` names in the turn the fifth hatchling counter made it of a
/// Test Subject that has been there since before the turn
/// (CR 701.27c, 302.6): its other face's defender is gone with that face
/// (712.6d, 702.3b).
///
/// Unblocked it deals its 13 to the defending player (510.1a). Blocked,
/// the engine asks its controller how the damage is divided (702.19b):
/// lethal damage to the blocker, 2 or 6, and the rest to the player; or
/// all 13 to the blocker, which they may choose. The blocker is
/// destroyed either way, and its 2 is marked on the Abomination.
fn ludevics_abomination_attacks((meets, whose): (Meets, u8)) {
    let (mut registry, mut state, card) = board(Box::new(LudevicsTestSubject));
    let other = 1 - whose;
    let egg = a_test_subject(&mut state, &registry, card, (4, 0), (whose, whose));
    let blocker = a_creature_of(&mut state, &mut registry, if meets == Meets::AWall { A_STOUT_CREATURE } else { A_CREATURE }, other);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);
    is_used(&mut state, &registry, &mut expected, egg, (EGG, 0));
    the_top_resolves(&mut state, &registry, &mut expected);
    is_the_test_subject(&state, &registry, &mut expected, egg, (0, 0), true);

    the_step_ends(&mut state, &registry, Step::BeginCombat);
    is_declared_an_attacker(&mut state, &registry, &mut expected, egg);
    let block = [(blocker, egg)];
    are_declared_blockers(&mut state, &registry, &mut expected, if meets == Meets::Nothing { &block[..0] } else { &block[..] });
    the_step_ends(&mut state, &registry, Step::CombatDamage);
    let (past_lethal, to_the_player) = match meets {
        Meets::Nothing => (None, 13),
        Meets::ACreature => (Some(0), 11),
        Meets::ACreatureThatIsAssignedAll => (Some(11), 0),
        Meets::AWall => (Some(0), 7),
    };
    the_damage_is_divided(&mut state, &registry, egg, past_lethal);
    to_the_next_decision(&mut state, &registry);
    expected.step = Step::CombatDamage;
    expected.players[usize::from(other)].life -= to_the_player;
    if meets != Meets::Nothing {
        expected.is_buried(blocker, other);
        expected.a_creature_died = true;
        expected.of(egg).damage = 2;
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// Ludevic's Test Subject with four hatchling counters, "Defender", in
/// its controller's combat: it is not offered as an attacker, and
/// declared one all the same does not attack (CR 702.3b).
fn ludevics_test_subject_stays_at_home(whose: u8) {
    let (registry, mut state, card) = board(Box::new(LudevicsTestSubject));
    let egg = a_test_subject(&mut state, &registry, card, (4, 0), (whose, whose));
    super::combat::at_the_beginning_of_combat_of(&mut state, whose);
    let mut expected = everything(&state, &registry);
    assert!(!is_asked_to_attack(&mut state, &registry, &mut expected, egg, (false, false), true));
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    ludevics_abomination_unblocked_deals_thirteen_to_the_other_player: ludevics_abomination_attacks((Meets::Nothing, 0));
    ludevics_abomination_blocked_by_a_two_two_deals_eleven_to_the_other_player: ludevics_abomination_attacks((Meets::ACreature, 0));
    ludevics_abomination_of_the_second_player_blocked_by_a_two_two_deals_eleven_to_the_first: ludevics_abomination_attacks((Meets::ACreature, 1));
    ludevics_abomination_blocked_by_a_two_six_deals_seven_to_the_other_player: ludevics_abomination_attacks((Meets::AWall, 0));
    ludevics_abomination_may_assign_all_its_damage_to_its_blocker: ludevics_abomination_attacks((Meets::ACreatureThatIsAssignedAll, 0));
    ludevics_test_subject_with_four_counters_does_not_attack: ludevics_test_subject_stays_at_home(0);
}

// ---------------------------------------------------------------------
// Who may use them
// ---------------------------------------------------------------------

/// `card`, whose front face the Oracle names `name` and prints
/// `abilities` activated abilities on, is under the control of the player
/// `whose` names and the other player's card, beside four Vampires of its
/// controller's and with two +1/+1 counters on it. "Only an object's
/// controller (or its owner, if it doesn't have a controller) can
/// activate its activated ability unless the object specifically says
/// otherwise." (CR 602.2): its owner, with priority in their own main
/// phase and the mana of each ability's cost in their pool, is offered
/// none of them, and played all the same nothing changes. They pass, and
/// its controller, with that mana, is offered every one.
fn is_used_by_its_controller_alone((card, name, abilities, whose): (Box<dyn CardBehavior>, &'static str, usize, u8)) {
    let (mut registry, mut state, card) = board(card);
    let (controller, owner) = (PlayerId(whose), PlayerId(1 - whose));
    let it = on_the_battlefield(&mut state, &registry, card, owner.0);
    let o = state.get_object_mut(it).expect("just created");
    o.controller = controller;
    o.counters.insert(CounterType::PlusOnePlusOne, 2);
    for _ in 0..4 {
        a_creature_of(&mut state, &mut registry, A_VAMPIRE, controller.0);
    }
    has_priority_in_a_main_phase_of(&mut state, &registry, owner, owner.0);
    for n in 0..abilities {
        mana_for_symbols(&mut state, owner, oracle::ability_cost(name, n));
        is_refused(&mut state, &registry, it, n, &[]);
        state.players[usize::from(owner.0)].mana_pool.empty();
    }
    comes_to_have_priority(&mut state, &registry, controller);
    mana_for_symbols(&mut state, controller, oracle::ability_cost(name, abilities - 1));
    is_offered_exactly(&state, &registry, it, &[0, 1][..abilities]);
    std::mem::forget((registry, state));
}

through_the_stack! {
    bloodline_keeper_is_not_used_by_its_owner_while_the_other_player_controls_it: is_used_by_its_controller_alone((Box::new(BloodlineKeeper), KEEPER, 2, 0));
    bloodline_keeper_of_the_second_player_is_not_used_by_its_owner_while_they_control_it: is_used_by_its_controller_alone((Box::new(BloodlineKeeper), KEEPER, 2, 1));
    mikaeus_the_lunarch_is_not_used_by_his_owner_while_the_other_player_controls_him: is_used_by_its_controller_alone((Box::new(MikaeusTheLunarch), MIKAEUS, 2, 0));
    mikaeus_the_lunarch_of_the_second_player_is_not_used_by_his_owner_while_they_control_him: is_used_by_its_controller_alone((Box::new(MikaeusTheLunarch), MIKAEUS, 2, 1));
    ludevics_test_subject_is_not_used_by_its_owner_while_the_other_player_controls_it: is_used_by_its_controller_alone((Box::new(LudevicsTestSubject), EGG, 1, 0));
    ludevics_test_subject_of_the_second_player_is_not_used_by_its_owner_while_they_control_it: is_used_by_its_controller_alone((Box::new(LudevicsTestSubject), EGG, 1, 1));
}
