//! What a card's activated ability does when the card itself is
//! sacrificed for it, by hand: "Sacrifice this creature: ..." and its
//! kin. Every row takes the ability from what the engine offers the
//! player it is asking, with the mana of the cost the Oracle prints for
//! it in their pool (`oracle::ability_cost`), plays it through the
//! engine's own loop and has each player pass until it resolves; what it
//! asks as it resolves is answered through the loop too.
//! `scripts/kani/claims.tsv` has each row against the lines it is of.

use super::abilities::{has_priority_in_a_main_phase_of, is_activated, is_aimed_only_at, is_not_activated, the_ability, the_top_resolves, Refused};
use super::abilities::{abilities_offered, comes_to_have_priority, mana_of_no_colour};
use super::combat::a_creature_of;
use super::dies::{are_new_tokens, is_shuffled};
use super::enters::A_CREATURE;
use super::steps::{answers_whether, before_the_turn_of, nothing_has_triggered, on_the_battlefield, the_upkeep_begins};
use super::*;
use crate::actions::ResolvedChoice;
use crate::cards::doom_blade::DoomBlade;
use crate::cards::isd::{
    brain_weevil::BrainWeevil, full_moons_rise::FullMoonsRise, selfless_cathar::SelflessCathar, silverchase_fox::SilverchaseFox,
    spectral_flight::SpectralFlight, travelers_amulet::TravelersAmulet,
};
use crate::cards::isd::{blazing_torch::BlazingTorch, ghost_quarter::GhostQuarter, skirsdag_cultist::SkirsdagCultist, stitchers_apprentice::StitchersApprentice};
use crate::cards::isd::{disciple_of_griselbrand::DiscipleOfGriselbrand, grimgrin_corpse_born::GrimgrinCorpseBorn, smite_the_monstrous::SmiteTheMonstrous};
use crate::state::{AwaitingAction, PendingEffect, ResolutionChoiceKind, StackEntry};
use crate::types::{Color, CounterType};

/// The player with priority, their pool empty, is offered the `n`th
/// activated ability the Oracle prints for the card named `name`, an
/// ability of `source` that `source` is sacrificed for, at `target` if it
/// has a target, once the mana of its printed cost is in their pool; and
/// plays it. The engine asks for nothing else to be sacrificed. `source`
/// is in its owner's graveyard as the cost is paid (CR 602.2b, 601.2h,
/// 701.21a), the ability is on the stack with that target, an ability of
/// the source that is gone (113.7a), that mana is spent, and nothing else
/// has changed ([`is_activated`]). `expected` is changed to that; a row
/// whose source is a creature says that a creature died.
pub(super) fn is_sacrificed_for(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, source: ObjectId, (name, n): (&str, usize), target: Option<Target>) {
    let you = state.priority_player.expect("someone has priority");
    assert!(state.players[usize::from(you.0)].mana_pool.total() == 0);
    mana_for_symbols(state, you, oracle::ability_cost(name, n));
    let ability = the_ability(state, registry, source, target.as_ref()).expect("the engine offers the ability");
    assert!(matches!(&ability, Action::ActivateAbility { sacrifice: None, .. }));
    let owner = state.get_object(source).expect("an object").owner;
    expected.is_buried(source, owner.0);
    is_activated(state, registry, expected, source, &ability);
    assert!(matches!(state.stack.last(), Some(StackEntry::Ability { targets, .. }) if targets.len() == usize::from(target.is_some()) && targets.first() == target.as_ref()));
    std::mem::forget((ability, target));
}

/// How a row of [`selfless_cathar`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Cathar {
    /// Beside two creatures of its controller's, in their main phase.
    BesideTwoCreatures,
    /// With no other creature of its controller's.
    Alone,
    /// In the other player's main phase, the other player having passed.
    InTheOtherPlayersTurn,
    /// The turn it came under its controller's control.
    TheTurnItArrives,
    /// And its controller then casts a creature card.
    BeforeACreatureEnters,
    /// In the second player's end step, and the turn ends.
    UntilEndOfTurn,
    NotForOneManaLess,
    NotForManaOfNoColour,
}

/// Selfless Cathar, "{1}{W}, Sacrifice this creature: Creatures you
/// control get +1/+1 until end of turn.", on the battlefield under the
/// player `whose` names, with two 2/2 creatures of theirs beside it
/// unless it is `Alone`, and a 2/2 of the other player's.
///
/// Its controller has priority with {1}{W} in their pool and is offered
/// the ability; played, the Cathar is in its owner's graveyard and the
/// ability on the stack ([`is_sacrificed_for`]). Resolved, each creature
/// its controller controls is a 3/3 as the layers have it (CR 613.4c),
/// an effect for each lasting until end of turn, and the other player's
/// creature is as it was. With no other creature the ability is
/// activated all the same and gives nothing (ruling of 2011-09-22: "You
/// can activate Selfless Cathar's ability even if you control no other
/// creatures."). It has no {T} in its cost, and is activated the turn the
/// Cathar arrives (602.5a), and in the other player's turn.
///
/// A creature card its controller casts once the ability has resolved
/// enters the 2/2 it prints (611.2c; the ruling of 2011-09-22: "Only
/// creatures you control when Selfless Cathar's ability resolves will be
/// affected."). Activated in the second player's end step, the effect
/// ends with that turn (514.2): in the next upkeep the two are 2/2.
///
/// It is not offered, and played all the same nothing changes, for one
/// mana less nor for two mana neither of them white
/// ([`is_not_activated`]).
fn selfless_cathar((how, whose): (Cathar, u8)) {
    let (mut registry, mut state, card) = board(Box::new(SelflessCathar));
    let you = PlayerId(whose);
    let its = ("Selfless Cathar", 0);
    let cathar = on_the_battlefield(&mut state, &registry, card, whose);
    let mut beside = [cathar; 2];
    let others = if how == Cathar::Alone { 0 } else { 2 };
    for slot in beside.iter_mut().take(others) {
        *slot = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    }
    a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    let later = a_card_of(&mut state, &mut registry, A_CREATURE, whose, Zone::Hand);
    has_what_is_printed(&state, &registry, cathar, oracle::printed("Selfless Cathar"));
    if how == Cathar::TheTurnItArrives {
        state.get_object_mut(cathar).expect("an object").summoning_sick = true;
    }
    match how {
        Cathar::NotForOneManaLess | Cathar::NotForManaOfNoColour => {
            has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
            let why = if how == Cathar::NotForOneManaLess { Refused::ForOneManaLess } else { Refused::ForManaOfNoColour };
            is_not_activated(&mut state, &registry, cathar, its, None, why);
            std::mem::forget((registry, state));
            return;
        }
        Cathar::UntilEndOfTurn => {
            before_the_turn_of(&mut state, 0);
            comes_to_have_priority(&mut state, &registry, you);
        }
        Cathar::InTheOtherPlayersTurn => has_priority_in_a_main_phase_of(&mut state, &registry, you, 1 - whose),
        _ => has_priority_in_a_main_phase_of(&mut state, &registry, you, whose),
    }
    let mut expected = everything(&state, &registry);

    expected.a_creature_died = true;
    is_sacrificed_for(&mut state, &registry, &mut expected, cathar, its, None);
    the_top_resolves(&mut state, &registry, &mut expected);

    for creature in beside.iter().take(others) {
        let seen = expected.of(*creature);
        (seen.power_now, seen.toughness_now) = (Some(3), Some(3));
    }
    expected.effects_until_end_of_turn += others;
    nothing_has_triggered(&state, &registry, &expected);

    if how == Cathar::BeforeACreatureEnters {
        mana_for_symbols(&mut state, you, TWO);
        casts(&mut state, &registry, later, Vec::new());
        all_pass(&mut state, &registry);
        let seen = expected.of(later);
        (seen.zone, seen.sick, seen.power_now, seen.toughness_now) = (Zone::Battlefield, true, Some(2), Some(2));
        nothing_has_triggered(&state, &registry, &expected);
    }
    if how == Cathar::UntilEndOfTurn {
        the_upkeep_begins(&mut state, &registry, &mut expected, 0);
        for creature in beside {
            let seen = expected.of(creature);
            (seen.power_now, seen.toughness_now) = (Some(2), Some(2));
        }
        expected.effects_until_end_of_turn -= 2;
        // No creature has died in the turn that has begun.
        expected.a_creature_died = false;
        nothing_has_triggered(&state, &registry, &expected);
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    selfless_cathar_sacrificed_gives_each_creature_of_its_controllers_one_and_one: selfless_cathar((Cathar::BesideTwoCreatures, 0));
    selfless_cathar_of_the_second_player_sacrificed_gives_each_creature_of_theirs_one_and_one: selfless_cathar((Cathar::BesideTwoCreatures, 1));
    selfless_cathar_is_sacrificed_with_no_other_creature_to_give_anything: selfless_cathar((Cathar::Alone, 0));
    selfless_cathar_is_sacrificed_in_the_other_players_turn: selfless_cathar((Cathar::InTheOtherPlayersTurn, 0));
    selfless_cathar_is_sacrificed_the_turn_it_arrives: selfless_cathar((Cathar::TheTurnItArrives, 0));
    selfless_cathar_gives_nothing_to_a_creature_that_enters_once_its_ability_has_resolved: selfless_cathar((Cathar::BeforeACreatureEnters, 0));
    selfless_cathar_gives_nothing_in_the_next_turn: selfless_cathar((Cathar::UntilEndOfTurn, 0));
    selfless_cathar_of_the_second_player_gives_nothing_in_the_next_turn: selfless_cathar((Cathar::UntilEndOfTurn, 1));
    selfless_cathar_is_not_sacrificed_for_one_mana_less: selfless_cathar((Cathar::NotForOneManaLess, 0));
    selfless_cathar_is_not_sacrificed_for_mana_of_no_colour: selfless_cathar((Cathar::NotForManaOfNoColour, 0));
}

a_colour_short! { White
    selfless_cathar_is_not_sacrificed_with_colourless_for_its_white: selfless_cathar((Cathar::NotForOneManaLess, 0));
}

/// How a row of [`silverchase_fox`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Fox {
    AtTheOtherPlayersEnchantment,
    AtItsControllersEnchantment,
    /// At Spectral Flight on the other player's creature.
    AtAnAura,
    /// At the other player's enchantment, in the other player's main
    /// phase, the other player having passed.
    InTheOtherPlayersTurn,
    IsAimedOnlyAtEnchantments,
    NotForOneManaLess,
    NotForManaOfNoColour,
}

/// Silverchase Fox, "{1}{W}, Sacrifice this creature: Exile target
/// enchantment.", on the battlefield under the player `whose` names.
/// Each player has an enchantment, and the other player an artifact and
/// a 2/6 creature besides; in the row of an Aura, Spectral Flight
/// ("Enchanted creature gets +2/+2 and has flying.") is on that
/// creature.
///
/// Its controller has priority with {1}{W} in their pool. The engine
/// offers them the ability at each enchantment, whoever controls it, and
/// at nothing else: not the artifact, the creature, the Fox or a player
/// ([`is_aimed_only_at`]). Played at one, the Fox is in its owner's
/// graveyard and the ability on the stack with that target
/// ([`is_sacrificed_for`]); resolved, the enchantment is in exile and
/// nothing else of the game has changed. The creature Spectral Flight
/// was on is the 2/6 it prints, without flying.
///
/// It is not offered, and played all the same nothing changes, for one
/// mana less nor for two mana neither of them white
/// ([`is_not_activated`]).
fn silverchase_fox((how, whose): (Fox, u8)) {
    let (mut registry, mut state, card) = board(Box::new(SilverchaseFox));
    let you = PlayerId(whose);
    let its = ("Silverchase Fox", 0);
    let other = 1 - whose;
    let fox = on_the_battlefield(&mut state, &registry, card, whose);
    let theirs = a_permanent(&mut state, &mut registry, Permanent::Enchantment, (other, other));
    let yours = a_permanent(&mut state, &mut registry, Permanent::Enchantment, (whose, whose));
    let artifact = a_permanent(&mut state, &mut registry, Permanent::Artifact, (other, other));
    let creature = a_permanent(&mut state, &mut registry, Permanent::Stout, (other, other));
    let mut aura = None;
    if how == Fox::AtAnAura {
        let flight = registry.the_card(Box::new(SpectralFlight));
        let id = on_the_battlefield(&mut state, &registry, flight, other);
        assert!(state.attach(id, creature));
        assert!(state.effective_power(creature, &registry) == Some(4) && state.effective_toughness(creature, &registry) == Some(8));
        assert!(state.has_keyword(creature, Keyword::Flying, &registry));
        aura = Some(id);
    }
    let turn = if how == Fox::InTheOtherPlayersTurn { other } else { whose };
    has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
    match how {
        Fox::IsAimedOnlyAtEnchantments => {
            let at = [Target::Object(theirs), Target::Object(yours)];
            let not = [Target::Object(artifact), Target::Object(creature), Target::Object(fox), Target::Player(PlayerId(0)), Target::Player(PlayerId(1))];
            is_aimed_only_at(&mut state, &registry, fox, its, &at, &not);
        }
        Fox::NotForOneManaLess | Fox::NotForManaOfNoColour => {
            let why = if how == Fox::NotForOneManaLess { Refused::ForOneManaLess } else { Refused::ForManaOfNoColour };
            is_not_activated(&mut state, &registry, fox, its, Some(Target::Object(theirs)), why);
        }
        _ => {
            let exiled = match how {
                Fox::AtItsControllersEnchantment => yours,
                Fox::AtAnAura => aura.expect("an Aura"),
                _ => theirs,
            };
            let mut expected = everything(&state, &registry);
            expected.a_creature_died = true;
            is_sacrificed_for(&mut state, &registry, &mut expected, fox, its, Some(Target::Object(exiled)));
            the_top_resolves(&mut state, &registry, &mut expected);
            expected.goes_to(exiled, Zone::Exile);
            if how == Fox::AtAnAura {
                let seen = expected.of(creature);
                (seen.power_now, seen.toughness_now) = (Some(2), Some(6));
                assert!(!state.has_keyword(creature, Keyword::Flying, &registry));
            }
            nothing_has_triggered(&state, &registry, &expected);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    silverchase_fox_sacrificed_exiles_the_other_players_enchantment: silverchase_fox((Fox::AtTheOtherPlayersEnchantment, 0));
    silverchase_fox_of_the_second_player_sacrificed_exiles_the_first_players_enchantment: silverchase_fox((Fox::AtTheOtherPlayersEnchantment, 1));
    silverchase_fox_sacrificed_exiles_its_controllers_enchantment: silverchase_fox((Fox::AtItsControllersEnchantment, 0));
    silverchase_fox_sacrificed_exiles_an_aura_and_what_it_gave_is_gone: silverchase_fox((Fox::AtAnAura, 0));
    silverchase_fox_is_sacrificed_in_the_other_players_turn: silverchase_fox((Fox::InTheOtherPlayersTurn, 0));
    silverchase_fox_is_aimed_only_at_an_enchantment: silverchase_fox((Fox::IsAimedOnlyAtEnchantments, 0));
    silverchase_fox_of_the_second_player_is_aimed_only_at_an_enchantment: silverchase_fox((Fox::IsAimedOnlyAtEnchantments, 1));
    silverchase_fox_is_not_sacrificed_for_one_mana_less: silverchase_fox((Fox::NotForOneManaLess, 0));
    silverchase_fox_is_not_sacrificed_for_mana_of_no_colour: silverchase_fox((Fox::NotForManaOfNoColour, 0));
}

a_colour_short! { White
    silverchase_fox_is_not_sacrificed_with_colourless_for_its_white: silverchase_fox((Fox::NotForOneManaLess, 0));
}

/// What a card in a row's library is.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum InLibrary {
    ACreatureCard,
    AForest,
    AnIsland,
    /// A land card with no supertype.
    ALandThatIsNotBasic,
}

/// A card of the kind `what` on the bottom of the library of the player
/// `whose` names.
pub(super) fn in_the_library(state: &mut GameState, registry: &mut CardRegistry, whose: u8, what: InLibrary) -> ObjectId {
    let id = match what {
        InLibrary::ACreatureCard => a_card_of(state, registry, A_CREATURE, whose, Zone::Library),
        InLibrary::ALandThatIsNotBasic => a_card_of(state, registry, Permanent::Land.card(), whose, Zone::Library),
        InLibrary::AForest | InLibrary::AnIsland => {
            let (name, card): (&str, Box<dyn CardBehavior>) = if what == InLibrary::AForest {
                ("Forest", Box::new(crate::cards::forest::Forest))
            } else {
                ("Island", Box::new(crate::cards::island::Island))
            };
            let basic = match registry.get_id_by_name(name) {
                Some(id) => id,
                None => registry.the_card(card),
            };
            state.create_card(basic, PlayerId(whose), Zone::Library, registry)
        }
    };
    if whose == 0 {
        state.players[0].library_order.push(id);
    } else {
        state.players[1].library_order.push(id);
    }
    id
}

/// How a row of [`travelers_amulet`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Amulet {
    TakesTheForest,
    TakesTheIsland,
    /// Searches and takes nothing, though basic land cards are there.
    FindsNothing,
    /// Searches a library with no basic land card in it.
    HasNoBasicLand,
    /// Takes the Forest, in the other player's main phase.
    InTheOtherPlayersTurn,
    NotForOneManaLess,
}

/// Traveler's Amulet, "{1}, Sacrifice this artifact: Search your library
/// for a basic land card, reveal it, put it into your hand, then
/// shuffle.", on the battlefield under the player `whose` names. Their
/// library is a creature card, a Forest, a land card that is not basic
/// and an Island, or with `HasNoBasicLand` no basic land card; the other
/// player's is one card.
///
/// Its controller has priority with {1} in their pool and is offered the
/// ability; played, the Amulet is in its owner's graveyard and the
/// ability on the stack ([`is_sacrificed_for`]). As it resolves the
/// engine asks them which card, offering the Forest and the Island and
/// nothing else (CR 701.23a), and takes "none" for an answer (701.23b).
/// The card taken is in their hand; one not taken is still in the
/// library. Either way, and where there was no basic land card to offer,
/// the library has been shuffled (701.24a): the cards left in it, in
/// whatever order the engine has put them. Nothing else of the game has
/// changed, the other player's library among it.
///
/// It is not offered, and played all the same nothing changes, with no
/// mana in the pool ([`is_not_activated`]).
fn travelers_amulet((how, whose): (Amulet, u8)) {
    let (mut registry, mut state, card) = board(Box::new(TravelersAmulet));
    let you = PlayerId(whose);
    let its = ("Traveler's Amulet", 0);
    let amulet = on_the_battlefield(&mut state, &registry, card, whose);
    let kinds = if how == Amulet::HasNoBasicLand {
        [InLibrary::ACreatureCard, InLibrary::ALandThatIsNotBasic, InLibrary::ACreatureCard, InLibrary::ACreatureCard]
    } else {
        [InLibrary::ACreatureCard, InLibrary::AForest, InLibrary::ALandThatIsNotBasic, InLibrary::AnIsland]
    };
    let mut library = [amulet; 4];
    for (slot, what) in library.iter_mut().zip(kinds) {
        *slot = in_the_library(&mut state, &mut registry, whose, what);
    }
    a_library(&mut state, &mut registry, 1 - whose, 1);
    let turn = if how == Amulet::InTheOtherPlayersTurn { 1 - whose } else { whose };
    has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
    if how == Amulet::NotForOneManaLess {
        is_not_activated(&mut state, &registry, amulet, its, None, Refused::ForOneManaLess);
        std::mem::forget((registry, state));
        return;
    }
    let mut expected = everything(&state, &registry);

    is_sacrificed_for(&mut state, &registry, &mut expected, amulet, its, None);
    the_top_resolves(&mut state, &registry, &mut expected);

    if how == Amulet::HasNoBasicLand {
        is_shuffled(&mut state, &mut expected, whose, &library);
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    }
    let (forest, island) = (library[1], library[3]);
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseFromLibrary { options, searcher, destination, tapped, .. } }) => {
            assert!(*player == you && *source == amulet && *searcher == you && *destination == Zone::Hand && !*tapped);
            assert!(options.len() == 2 && options.contains(&forest) && options.contains(&island));
        }
        _ => panic!("the engine offers the basic land cards"),
    }
    expected.asked = true;
    assert!(the_same(&everything(&state, &registry), &expected));
    expected.asked = false;
    let taken = match how {
        Amulet::TakesTheIsland => Some(island),
        Amulet::FindsNothing => None,
        _ => Some(forest),
    };
    let answer = Action::ResolveChoice { choice: taken.map_or(ResolvedChoice::ChosenTarget(None), ResolvedChoice::ChosenCard) };
    play(&mut state, &registry, &answer);
    std::mem::forget(answer);
    to_the_next_decision(&mut state, &registry);
    match taken {
        Some(card) => {
            expected.of(card).zone = Zone::Hand;
            let mut left = [amulet; 3];
            let mut n = 0;
            for id in library {
                if id != card {
                    left[n] = id;
                    n += 1;
                }
            }
            assert!(n == 3);
            expected.players[usize::from(whose)].library[3] = None;
            is_shuffled(&mut state, &mut expected, whose, &left);
        }
        None => is_shuffled(&mut state, &mut expected, whose, &library),
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    travelers_amulet_sacrificed_finds_a_forest_for_its_controllers_hand: travelers_amulet((Amulet::TakesTheForest, 0));
    travelers_amulet_of_the_second_player_sacrificed_finds_a_forest_for_their_hand: travelers_amulet((Amulet::TakesTheForest, 1));
    travelers_amulet_sacrificed_finds_the_island_its_controller_chooses: travelers_amulet((Amulet::TakesTheIsland, 0));
    travelers_amulet_whose_controller_takes_no_card_only_shuffles: travelers_amulet((Amulet::FindsNothing, 0));
    travelers_amulet_with_no_basic_land_card_in_the_library_only_shuffles: travelers_amulet((Amulet::HasNoBasicLand, 0));
    travelers_amulet_is_sacrificed_in_the_other_players_turn: travelers_amulet((Amulet::InTheOtherPlayersTurn, 0));
    travelers_amulet_is_not_sacrificed_with_no_mana: travelers_amulet((Amulet::NotForOneManaLess, 0));
}

/// How a row of [`full_moons_rise`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Rise {
    ShieldsTheWerewolves,
    /// Its controller has no Werewolf.
    WithNoWerewolf,
    InTheOtherPlayersTurn,
    /// And its controller then casts Doom Blade at one of the
    /// Werewolves.
    BeforeDoomBlade,
}

/// Full Moon's Rise, "Sacrifice this enchantment: Regenerate all
/// Werewolf creatures you control.", on the battlefield under the player
/// `whose` names. They have two 2/2 Werewolves, unless the row is
/// `WithNoWerewolf`, and a creature that is none; the other player has a
/// Werewolf. For its first line, "Werewolf creatures you control get
/// +1/+0 and have trample.", the two are 3/2 with trample.
///
/// Its controller has priority and no mana, and is offered the ability;
/// played, the Rise is in its owner's graveyard and the ability on the
/// stack ([`is_sacrificed_for`]), and the two are 2/2 without trample
/// again (ruling of 2011-09-22: "they will lose the +1/+0 and trample
/// bonuses"). Resolved, each Werewolf its controller controls has a
/// regeneration shield (CR 701.19a), and the creature that is no
/// Werewolf and the other player's Werewolf have none. With no Werewolf
/// it is sacrificed all the same and nothing is shielded.
///
/// Doom Blade its controller then casts at one of the two does not
/// destroy it: it is tapped, its shield is used, and it is on the
/// battlefield (701.19a).
fn full_moons_rise((how, whose): (Rise, u8)) {
    let (mut registry, mut state, card) = board(Box::new(FullMoonsRise));
    let you = PlayerId(whose);
    let rise = on_the_battlefield(&mut state, &registry, card, whose);
    let mut werewolves = [rise; 2];
    let there = if how == Rise::WithNoWerewolf { 0 } else { 2 };
    for slot in werewolves.iter_mut().take(there) {
        *slot = a_permanent(&mut state, &mut registry, Permanent::Werewolf, (whose, whose));
    }
    a_permanent(&mut state, &mut registry, Permanent::Creature, (whose, whose));
    a_permanent(&mut state, &mut registry, Permanent::Werewolf, (1 - whose, 1 - whose));
    let a_blade = registry.the_card(Box::new(DoomBlade));
    let blade = state.create_card(a_blade, you, Zone::Hand, &registry);
    for werewolf in werewolves.iter().take(there) {
        assert!(state.effective_power(*werewolf, &registry) == Some(3) && state.effective_toughness(*werewolf, &registry) == Some(2));
        assert!(state.has_keyword(*werewolf, Keyword::Trample, &registry));
    }
    let turn = if how == Rise::InTheOtherPlayersTurn { 1 - whose } else { whose };
    has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
    let mut expected = everything(&state, &registry);

    for werewolf in werewolves.iter().take(there) {
        expected.of(*werewolf).power_now = Some(2);
    }
    is_sacrificed_for(&mut state, &registry, &mut expected, rise, ("Full Moon's Rise", 0), None);
    the_top_resolves(&mut state, &registry, &mut expected);

    for werewolf in werewolves.iter().take(there) {
        expected.of(*werewolf).shields = 1;
        assert!(!state.has_keyword(*werewolf, Keyword::Trample, &registry));
    }
    nothing_has_triggered(&state, &registry, &expected);

    if how == Rise::BeforeDoomBlade {
        mana_for_symbols(&mut state, you, oracle::cost("Doom Blade"));
        casts(&mut state, &registry, blade, vec![Target::Object(werewolves[0])]);
        all_pass(&mut state, &registry);
        expected.has_resolved(blade, Cast { by: whose, flashback: false }, you);
        let seen = expected.of(werewolves[0]);
        (seen.tapped, seen.shields) = (true, 0);
        nothing_has_triggered(&state, &registry, &expected);
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    full_moons_rise_sacrificed_shields_each_werewolf_of_its_controllers: full_moons_rise((Rise::ShieldsTheWerewolves, 0));
    full_moons_rise_of_the_second_player_sacrificed_shields_each_werewolf_of_theirs: full_moons_rise((Rise::ShieldsTheWerewolves, 1));
    full_moons_rise_is_sacrificed_with_no_werewolf_to_shield: full_moons_rise((Rise::WithNoWerewolf, 0));
    full_moons_rise_is_sacrificed_in_the_other_players_turn: full_moons_rise((Rise::InTheOtherPlayersTurn, 0));
    full_moons_rise_sacrificed_saves_a_werewolf_from_doom_blade: full_moons_rise((Rise::BeforeDoomBlade, 0));
    full_moons_rise_of_the_second_player_sacrificed_saves_a_werewolf_from_doom_blade: full_moons_rise((Rise::BeforeDoomBlade, 1));
}

/// How a row of [`brain_weevil`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Weevil {
    AtTheOtherPlayer,
    AtItsController,
    /// At the other player, the turn it came under its controller's
    /// control.
    TheTurnItArrives,
    NotInTheOtherPlayersTurn,
    NotInItsControllersUpkeep,
    IsAimedOnlyAtAPlayer,
}

/// The engine asks the player `who` which card of `cards` to discard for
/// `weevil`, with `left` still to discard counting that one, and nothing
/// else; the whole game is otherwise as `expected`. They answer `card`,
/// which is in their graveyard, and the engine comes to its next
/// decision.
pub(super) fn discards(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, weevil: ObjectId, who: PlayerId, (cards, left): (&[ObjectId], usize), card: ObjectId) {
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseCardFromHand { player: of, cards: offered, discard_immediately, remaining, .. } }) => {
            assert!(*player == who && *of == who && *source == weevil);
            assert!(offered.len() == cards.len());
            for id in cards {
                assert!(offered.contains(id));
            }
            assert!(*discard_immediately && *remaining == left);
        }
        _ => panic!("the engine asks which card"),
    }
    expected.asked = true;
    assert!(the_same(&everything(state, registry), expected));
    expected.asked = false;
    let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenCard(card) };
    play(state, registry, &answer);
    std::mem::forget(answer);
    to_the_next_decision(state, registry);
    expected.is_buried(card, who.0);
}

/// Brain Weevil, "Sacrifice this creature: Target player discards two
/// cards. Activate only as a sorcery.", on the battlefield under the
/// player `whose` names. The player it will be aimed at has `cards`
/// cards in hand and the other player one.
///
/// Its controller has priority in their main phase, the stack empty and
/// their pool empty, and is offered the ability at each player and at
/// nothing else ([`is_aimed_only_at`]). Played at one, the Weevil is in
/// its owner's graveyard and the ability on the stack with that target
/// ([`is_sacrificed_for`]); it has no {T} in its cost, and is activated
/// the turn the Weevil arrives (CR 602.5a; the ruling of 2013-04-15:
/// "you can activate its ability immediately").
///
/// Resolved, that player discards two cards of their own choosing
/// (701.9a, 701.9b): with three in hand the engine asks them which, and
/// then which of the two left; with two or one, those are discarded with
/// nothing asked; with none, nothing is. The discarded cards are in
/// their graveyard, the other player's hand is as it was, and nothing
/// else of the game has changed.
///
/// The ability is not offered, and played all the same nothing changes,
/// in the other player's turn or in its controller's upkeep (602.5d:
/// "Activate only as a sorcery").
fn brain_weevil((how, cards, whose): (Weevil, usize, u8)) {
    let (mut registry, mut state, card) = board(Box::new(BrainWeevil));
    let you = PlayerId(whose);
    let its = ("Brain Weevil", 0);
    let weevil = on_the_battlefield(&mut state, &registry, card, whose);
    let at = PlayerId(if how == Weevil::AtItsController { whose } else { 1 - whose });
    let mut hand = [weevil; 3];
    for slot in hand.iter_mut().take(cards) {
        *slot = a_card_in(&mut state, &mut registry, at.0, Zone::Hand, false);
    }
    a_card_in(&mut state, &mut registry, 1 - at.0, Zone::Hand, false);
    let creature = a_permanent(&mut state, &mut registry, Permanent::Creature, (1 - whose, 1 - whose));
    let planeswalker = a_permanent(&mut state, &mut registry, Permanent::Planeswalker, (1 - whose, 1 - whose));
    if how == Weevil::TheTurnItArrives {
        state.get_object_mut(weevil).expect("an object").summoning_sick = true;
    }
    has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
    match how {
        Weevil::IsAimedOnlyAtAPlayer => {
            let players = [Target::Player(PlayerId(0)), Target::Player(PlayerId(1))];
            is_aimed_only_at(&mut state, &registry, weevil, its, &players, &[Target::Object(creature), Target::Object(planeswalker)]);
        }
        Weevil::NotInTheOtherPlayersTurn | Weevil::NotInItsControllersUpkeep => {
            let ability = the_ability(&state, &registry, weevil, Some(&Target::Player(at))).expect("the engine offers the ability");
            if how == Weevil::NotInTheOtherPlayersTurn {
                state.active_player = PlayerId(1 - whose);
            } else {
                state.step = Step::Upkeep;
            }
            assert!(abilities_offered(&state, &registry, weevil) == 0);
            let before = everything(&state, &registry);
            play(&mut state, &registry, &ability);
            assert!(state.stack.is_empty() && state.awaiting_action.is_none());
            assert!(the_same(&everything(&state, &registry), &before));
            std::mem::forget(ability);
        }
        _ => {
            let mut expected = everything(&state, &registry);
            expected.a_creature_died = true;
            is_sacrificed_for(&mut state, &registry, &mut expected, weevil, its, Some(Target::Player(at)));
            the_top_resolves(&mut state, &registry, &mut expected);
            if cards == 3 {
                discards(&mut state, &registry, &mut expected, weevil, at, (&hand, 2), hand[1]);
                discards(&mut state, &registry, &mut expected, weevil, at, (&[hand[0], hand[2]], 1), hand[2]);
            } else {
                for card in hand.iter().take(cards) {
                    expected.is_buried(*card, at.0);
                }
            }
            nothing_has_triggered(&state, &registry, &expected);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    brain_weevil_sacrificed_has_the_other_player_discard_the_two_of_three_cards_they_choose: brain_weevil((Weevil::AtTheOtherPlayer, 3, 0));
    brain_weevil_of_the_second_player_sacrificed_has_the_first_discard_the_two_of_three_cards_they_choose: brain_weevil((Weevil::AtTheOtherPlayer, 3, 1));
    brain_weevil_sacrificed_has_the_other_player_discard_both_their_cards: brain_weevil((Weevil::AtTheOtherPlayer, 2, 0));
    brain_weevil_sacrificed_has_the_other_player_discard_their_one_card: brain_weevil((Weevil::AtTheOtherPlayer, 1, 0));
    brain_weevil_sacrificed_does_nothing_to_a_player_with_no_card_in_hand: brain_weevil((Weevil::AtTheOtherPlayer, 0, 0));
    brain_weevil_sacrificed_has_its_controller_discard_the_two_of_three_cards_they_choose: brain_weevil((Weevil::AtItsController, 3, 0));
    brain_weevil_is_sacrificed_the_turn_it_arrives: brain_weevil((Weevil::TheTurnItArrives, 2, 0));
    brain_weevil_is_not_sacrificed_in_the_other_players_turn: brain_weevil((Weevil::NotInTheOtherPlayersTurn, 2, 0));
    brain_weevil_is_not_sacrificed_in_its_controllers_upkeep: brain_weevil((Weevil::NotInItsControllersUpkeep, 2, 0));
    brain_weevil_is_aimed_only_at_a_player: brain_weevil((Weevil::IsAimedOnlyAtAPlayer, 2, 0));
}

/// The ability of `source` the engine offers the player with priority,
/// at `target` if it has a target, with `paid` sacrificed for it: at
/// most one.
fn the_ability_paid_with(state: &GameState, registry: &CardRegistry, source: ObjectId, target: Option<&Target>, paid: Option<ObjectId>) -> Option<Action> {
    let legal = crate::engine::legal_actions(state, registry);
    let (mut found, mut offered) = (None, 0);
    for action in &legal.actions {
        if let Action::ActivateAbility { object_id, targets, sacrifice, .. } = action {
            if *object_id == source && targets.len() == usize::from(target.is_some()) && targets.first() == target && *sacrifice == paid {
                offered += 1;
                found = Some(action.clone());
            }
        }
    }
    std::mem::forget(legal);
    assert!(offered <= 1);
    found
}

/// `ability` with `paid` sacrificed for it in place of what it names.
fn paid_with(ability: &Action, paid: Option<ObjectId>) -> Action {
    let Action::ActivateAbility { object_id, ability_index, targets, tap_plan, x_value, source_card_id, .. } = ability.clone() else { panic!("an ability") };
    Action::ActivateAbility { object_id, ability_index, targets, tap_plan, sacrifice: paid, x_value, source_card_id }
}

/// Answered with `forged`, the engine plays nothing: nothing is on the
/// stack, nothing is asked, and the whole game is as it was.
fn is_refused(state: &mut GameState, registry: &CardRegistry, forged: &Action) {
    let before = everything(state, registry);
    play(state, registry, forged);
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());
    assert!(the_same(&everything(state, registry), &before));
}

/// The player with priority, their pool empty, is offered the `n`th
/// activated ability the Oracle prints for the card named `name`, an
/// ability of `source`, at `target` if it has a target, with the
/// creature `paid` sacrificed for it, once the mana of its printed cost
/// is in their pool; and plays it. `paid` is in its owner's graveyard as
/// the cost is paid (CR 602.2b, 601.2h, 701.21a), a creature has died
/// this turn, the ability is on the stack with that target, that mana is
/// spent, and nothing else has changed ([`is_activated`]). `expected` is
/// changed to that.
fn is_paid_with(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, source: ObjectId, (name, n): (&str, usize), target: Option<Target>, paid: ObjectId) {
    let you = state.priority_player.expect("someone has priority");
    assert!(state.players[usize::from(you.0)].mana_pool.total() == 0);
    mana_for_symbols(state, you, oracle::ability_cost(name, n));
    let ability = the_ability_paid_with(state, registry, source, target.as_ref(), Some(paid)).expect("the engine offers the ability");
    let owner = state.get_object(paid).expect("an object").owner;
    expected.is_buried(paid, owner.0);
    expected.a_creature_died = true;
    is_activated(state, registry, expected, source, &ability);
    assert!(matches!(state.stack.last(), Some(StackEntry::Ability { targets, .. }) if targets.len() == usize::from(target.is_some()) && targets.first() == target.as_ref()));
    std::mem::forget((ability, target));
}

/// How a row of [`disciple_of_griselbrand`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Disciple {
    /// A 2/6 of its controller's is sacrificed.
    OfAStoutCreature,
    /// It is sacrificed itself.
    OfItself,
    /// A 2/2 with a +1/+1 counter on it is sacrificed.
    OfACreatureWithACounter,
    /// The 2/6, in the other player's main phase.
    InTheOtherPlayersTurn,
    /// The 2/6, the turn the Disciple came under its controller's
    /// control.
    TheTurnItArrives,
    IsPaidOnlyWithACreatureOfItsControllers,
    NotWithNoMana,
}

/// Disciple of Griselbrand, "{1}, Sacrifice a creature: You gain life
/// equal to the sacrificed creature's toughness.", on the battlefield
/// under the player `whose` names, with a 2/6 creature of theirs, a 2/2
/// of theirs with a +1/+1 counter on it and an artifact of theirs, and a
/// 2/6 of the other player's.
///
/// Its controller has priority with {1} in their pool. The engine offers
/// them the ability once for each creature they control, the Disciple
/// among them, and with nothing else to sacrifice: answered with the
/// other player's creature, with the artifact or with nothing, it plays
/// nothing (CR 701.21a: "A player can't sacrifice ... a permanent they
/// don't control."). Played with one, that creature is in its owner's
/// graveyard and the ability on the stack ([`is_paid_with`]); resolved,
/// its controller has gained that creature's toughness in life (119.3)
/// and nothing else of the game has changed: 6 for the 2/6, 1 for the
/// Disciple, and 3 for the 2/2 with the counter, which is a 2/2 card in
/// the graveyard (ruling of 2011-09-22: "The amount of life you gain is
/// equal to the toughness of the creature as it last existed on the
/// battlefield, not its toughness in the graveyard."). It has no {T} in
/// its cost, and is activated the turn the Disciple arrives (602.5a),
/// and in the other player's turn.
///
/// With no mana in the pool it is not offered, and played all the same
/// nothing changes.
fn disciple_of_griselbrand((how, whose): (Disciple, u8)) {
    let (mut registry, mut state, card) = board(Box::new(DiscipleOfGriselbrand));
    let you = PlayerId(whose);
    let its = ("Disciple of Griselbrand", 0);
    let disciple = on_the_battlefield(&mut state, &registry, card, whose);
    let stout = a_permanent(&mut state, &mut registry, Permanent::Stout, (whose, whose));
    let grown = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    *state.get_object_mut(grown).expect("just created").counters.entry(CounterType::PlusOnePlusOne).or_insert(0) = 1;
    let artifact = a_permanent(&mut state, &mut registry, Permanent::Artifact, (whose, whose));
    let theirs = a_permanent(&mut state, &mut registry, Permanent::Stout, (1 - whose, 1 - whose));
    has_what_is_printed(&state, &registry, disciple, oracle::printed("Disciple of Griselbrand"));
    assert!(state.effective_power(grown, &registry) == Some(3) && state.effective_toughness(grown, &registry) == Some(3));
    if how == Disciple::TheTurnItArrives {
        state.get_object_mut(disciple).expect("an object").summoning_sick = true;
    }
    let turn = if how == Disciple::InTheOtherPlayersTurn { 1 - whose } else { whose };
    has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
    match how {
        Disciple::IsPaidOnlyWithACreatureOfItsControllers | Disciple::NotWithNoMana => {
            mana_for_symbols(&mut state, you, oracle::ability_cost(its.0, its.1));
            assert!(abilities_offered(&state, &registry, disciple) == 3);
            let offered = the_ability_paid_with(&state, &registry, disciple, None, Some(stout)).expect("the engine offers the ability");
            if how == Disciple::NotWithNoMana {
                state.players[usize::from(whose)].mana_pool.empty();
                assert!(abilities_offered(&state, &registry, disciple) == 0);
                is_refused(&mut state, &registry, &offered);
            } else {
                for mine in [disciple, grown] {
                    let with = the_ability_paid_with(&state, &registry, disciple, None, Some(mine));
                    assert!(with.is_some());
                    std::mem::forget(with);
                }
                for paid in [Some(theirs), Some(artifact), None] {
                    let forged = paid_with(&offered, paid);
                    is_refused(&mut state, &registry, &forged);
                    std::mem::forget(forged);
                }
            }
            std::mem::forget(offered);
        }
        _ => {
            let (paid, life) = match how {
                Disciple::OfItself => (disciple, 1),
                Disciple::OfACreatureWithACounter => (grown, 3),
                _ => (stout, 6),
            };
            let mut expected = everything(&state, &registry);
            is_paid_with(&mut state, &registry, &mut expected, disciple, its, None, paid);
            the_top_resolves(&mut state, &registry, &mut expected);
            expected.players[usize::from(whose)].life += life;
            nothing_has_triggered(&state, &registry, &expected);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    disciple_of_griselbrand_gains_its_controller_the_toughness_of_the_creature_sacrificed: disciple_of_griselbrand((Disciple::OfAStoutCreature, 0));
    disciple_of_griselbrand_of_the_second_player_gains_them_the_toughness_of_the_creature_sacrificed: disciple_of_griselbrand((Disciple::OfAStoutCreature, 1));
    disciple_of_griselbrand_sacrificed_to_itself_gains_its_own_toughness: disciple_of_griselbrand((Disciple::OfItself, 0));
    disciple_of_griselbrand_gains_the_toughness_the_creature_had_on_the_battlefield: disciple_of_griselbrand((Disciple::OfACreatureWithACounter, 0));
    disciple_of_griselbrand_is_paid_for_in_the_other_players_turn: disciple_of_griselbrand((Disciple::InTheOtherPlayersTurn, 0));
    disciple_of_griselbrand_is_paid_for_the_turn_it_arrives: disciple_of_griselbrand((Disciple::TheTurnItArrives, 0));
    disciple_of_griselbrand_is_paid_for_only_with_a_creature_of_its_controllers: disciple_of_griselbrand((Disciple::IsPaidOnlyWithACreatureOfItsControllers, 0));
    disciple_of_griselbrand_is_not_paid_for_with_no_mana: disciple_of_griselbrand((Disciple::NotWithNoMana, 0));
}

/// How a row of [`grimgrin`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Grim {
    /// It is tapped, as it enters.
    Tapped,
    Untapped,
    /// Tapped, and the ability is activated and resolved twice.
    Twice,
    InTheOtherPlayersTurn,
    IsPaidOnlyWithAnotherCreatureOfItsControllers,
    /// Its controller has no other creature.
    WithNoOtherCreature,
    /// The other player casts Smite the Monstrous at it with the
    /// ability on the stack.
    DestroyedInResponse,
}

/// Grimgrin, Corpse-Born, "Sacrifice another creature: Untap Grimgrin
/// and put a +1/+1 counter on it.", on the battlefield under the player
/// `whose` names, tapped unless the row says otherwise, with two 2/2
/// creatures and an artifact of theirs, unless it is
/// `WithNoOtherCreature`, and a 2/2 of the other player's.
///
/// Its controller has priority and no mana. The engine offers them the
/// ability once for each other creature they control and with nothing
/// else to sacrifice: answered with Grimgrin itself, with the other
/// player's creature (CR 701.21a), with the artifact or with nothing, it
/// plays nothing; and with no other creature it offers none. Played with
/// one, that creature is in its owner's graveyard and the ability on the
/// stack ([`is_paid_with`]); resolved, Grimgrin is untapped and has a
/// +1/+1 counter, a 6/6 as the layers have it (613.4c), and nothing else
/// of the game has changed. An untapped Grimgrin stays untapped and gets
/// the counter all the same; a second time, it has two and is a 7/7.
///
/// With the ability on the stack the other player casts Smite the
/// Monstrous ("Destroy target creature with power 4 or greater.") at
/// Grimgrin, and it resolves first: Grimgrin is in its owner's
/// graveyard. The ability then resolves and does nothing: the card in
/// the graveyard is a new object (400.7), untouched, with no counter.
fn grimgrin((how, whose): (Grim, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GrimgrinCorpseBorn));
    let you = PlayerId(whose);
    let other = 1 - whose;
    let its = ("Grimgrin, Corpse-Born", 0);
    let grimgrin = on_the_battlefield(&mut state, &registry, card, whose);
    state.get_object_mut(grimgrin).expect("just created").tapped = how != Grim::Untapped;
    let mut mine = [grimgrin; 2];
    let there = if how == Grim::WithNoOtherCreature { 0 } else { 2 };
    for slot in mine.iter_mut().take(there) {
        *slot = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    }
    let artifact = a_permanent(&mut state, &mut registry, Permanent::Artifact, (whose, whose));
    let theirs = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    let a_smite = registry.the_card(Box::new(SmiteTheMonstrous));
    let smite = state.create_card(a_smite, PlayerId(other), Zone::Hand, &registry);
    assert!(state.effective_power(grimgrin, &registry) == Some(5) && state.effective_toughness(grimgrin, &registry) == Some(5));
    let turn = if how == Grim::InTheOtherPlayersTurn { other } else { whose };
    has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
    match how {
        Grim::WithNoOtherCreature => {
            assert!(abilities_offered(&state, &registry, grimgrin) == 0);
        }
        Grim::IsPaidOnlyWithAnotherCreatureOfItsControllers => {
            assert!(abilities_offered(&state, &registry, grimgrin) == 2);
            let offered = the_ability_paid_with(&state, &registry, grimgrin, None, Some(mine[0])).expect("the engine offers the ability");
            let with = the_ability_paid_with(&state, &registry, grimgrin, None, Some(mine[1]));
            assert!(with.is_some());
            for paid in [Some(grimgrin), Some(theirs), Some(artifact), None] {
                let forged = paid_with(&offered, paid);
                is_refused(&mut state, &registry, &forged);
                std::mem::forget(forged);
            }
            std::mem::forget((offered, with));
        }
        Grim::DestroyedInResponse => {
            let mut expected = everything(&state, &registry);
            is_paid_with(&mut state, &registry, &mut expected, grimgrin, its, None, mine[0]);
            play(&mut state, &registry, &Action::PassPriority);
            assert!(state.priority_player == Some(PlayerId(other)) && state.stack.len() == 1);
            mana_for_symbols(&mut state, PlayerId(other), oracle::cost("Smite the Monstrous"));
            casts(&mut state, &registry, smite, vec![Target::Object(grimgrin)]);
            all_pass(&mut state, &registry);
            expected.has_resolved(smite, Cast { by: other, flashback: false }, state.active_player);
            expected.is_buried(grimgrin, whose);
            assert!(state.stack.len() == 1 && state.awaiting_action.is_none());
            assert!(the_same(&everything(&state, &registry), &expected));
            the_top_resolves(&mut state, &registry, &mut expected);
            nothing_has_triggered(&state, &registry, &expected);
        }
        _ => {
            let mut expected = everything(&state, &registry);
            let times = if how == Grim::Twice { 2 } else { 1 };
            for (paid, counters) in mine.iter().zip(1..=times) {
                is_paid_with(&mut state, &registry, &mut expected, grimgrin, its, None, *paid);
                the_top_resolves(&mut state, &registry, &mut expected);
                let seen = expected.of(grimgrin);
                (seen.tapped, seen.counters) = (false, counters);
                (seen.power_now, seen.toughness_now) = (Some(5 + i32::try_from(counters).expect("small")), Some(5 + i32::try_from(counters).expect("small")));
                nothing_has_triggered(&state, &registry, &expected);
            }
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    grimgrin_untaps_and_gets_a_counter_for_another_creature_sacrificed: grimgrin((Grim::Tapped, 0));
    grimgrin_of_the_second_player_untaps_and_gets_a_counter_for_another_creature_sacrificed: grimgrin((Grim::Tapped, 1));
    grimgrin_untapped_gets_a_counter_for_another_creature_sacrificed: grimgrin((Grim::Untapped, 0));
    grimgrin_gets_a_second_counter_for_a_second_creature_sacrificed: grimgrin((Grim::Twice, 0));
    grimgrin_gets_a_counter_for_a_creature_sacrificed_in_the_other_players_turn: grimgrin((Grim::InTheOtherPlayersTurn, 0));
    grimgrin_is_paid_for_only_with_another_creature_of_its_controllers: grimgrin((Grim::IsPaidOnlyWithAnotherCreatureOfItsControllers, 0));
    grimgrin_is_not_paid_for_with_no_other_creature: grimgrin((Grim::WithNoOtherCreature, 0));
    grimgrin_destroyed_with_its_ability_on_the_stack_gets_no_counter: grimgrin((Grim::DestroyedInResponse, 0));
}

/// `expected` after 2 damage is dealt to `at`: a player has lost 2 life
/// (CR 120.3a); a planeswalker has two loyalty counters fewer (120.3c);
/// a creature of toughness greater than 2 has 2 damage marked on it
/// (120.3e), and one of toughness 2 or less has been destroyed for it
/// and is in its owner's graveyard by the time anyone has priority
/// (704.5g).
pub(super) fn is_dealt_two(expected: &mut Everything, at: &Target) {
    match at {
        Target::Player(player) => expected.players[usize::from(player.0)].life -= 2,
        Target::Object(id) => {
            let seen = *expected.of(*id);
            match seen.toughness_now {
                None => expected.of(*id).counters -= 2,
                Some(toughness) if toughness <= 2 => {
                    expected.is_buried(*id, seen.owner.0);
                    expected.a_creature_died = true;
                }
                Some(_) => expected.of(*id).damage += 2,
            }
        }
        Target::Illegal => panic!("a target"),
    }
}

/// The engine offers the player with priority the ability of `source`
/// once at each of `targets` for each creature of `paid` sacrificed, and
/// in no other way.
fn is_offered_at_each_for_each(state: &GameState, registry: &CardRegistry, source: ObjectId, targets: &[Target], paid: &[ObjectId]) {
    assert!(targets.len() <= 8 && paid.len() <= 2);
    let legal = crate::engine::legal_actions(state, registry);
    let mut times = [[0u8; 2]; 8];
    for action in &legal.actions {
        if let Action::ActivateAbility { object_id, targets: at, sacrifice, .. } = action {
            if *object_id == source {
                assert!(at.len() == 1);
                let t = targets.iter().position(|target| *target == at[0]).expect("at one of them");
                let p = paid.iter().position(|id| Some(*id) == *sacrifice).expect("for one of them");
                times[t][p] += 1;
            }
        }
    }
    std::mem::forget(legal);
    for row in times.iter().take(targets.len()) {
        for n in row.iter().take(paid.len()) {
            assert!(*n == 1);
        }
    }
}

/// As [`is_not_activated`], of an ability the creature `paid` is
/// sacrificed for: offered at `target` with `paid` for its printed cost,
/// it is not offered at all for the reason `why` gives, and answered
/// with it all the same the engine plays nothing.
fn is_not_paid_for(state: &mut GameState, registry: &CardRegistry, source: ObjectId, (name, n): (&str, usize), (target, paid): (Target, ObjectId), why: Refused) {
    let you = state.priority_player.expect("someone has priority");
    let cost = oracle::ability_cost(name, n);
    assert!(state.players[usize::from(you.0)].mana_pool.total() == 0);
    mana_for_symbols(state, you, cost);
    let ability = the_ability_paid_with(state, registry, source, Some(&target), Some(paid)).expect("the engine offers the ability");
    match why {
        Refused::ForOneManaLess => {
            state.players[usize::from(you.0)].mana_pool.empty();
            mana_for_one_less(state, you, cost);
        }
        Refused::ForManaOfNoColour => {
            state.players[usize::from(you.0)].mana_pool.empty();
            mana_of_no_colour(state, you, cost);
        }
        Refused::Tapped => {
            state.get_object_mut(source).expect("an object").tapped = true;
        }
        Refused::TheTurnItArrives => {
            state.get_object_mut(source).expect("an object").summoning_sick = true;
        }
    }
    assert!(abilities_offered(state, registry, source) == 0);
    is_refused(state, registry, &ability);
    std::mem::forget((ability, target));
}

/// How a row of [`skirsdag_cultist`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Cultist {
    AtTheOtherPlayer,
    AtItsController,
    /// At the other player's 2/6.
    AtAStoutCreature,
    /// At the other player's 2/2.
    AtASmallCreature,
    AtAPlaneswalker,
    /// At the other player, the Cultist itself sacrificed for it.
    SacrificingItself,
    /// At the creature that is sacrificed for it.
    AtTheCreatureSacrificed,
    InTheOtherPlayersTurn,
    IsOfferedAtEachTargetForEachCreature,
    NotForOneManaLess,
    NotForManaOfNoColour,
    NotTapped,
    NotTheTurnItArrives,
}

/// Skirsdag Cultist, "{R}, {T}, Sacrifice a creature: This creature
/// deals 2 damage to any target.", on the battlefield under the player
/// `whose` names with a 2/2 creature of theirs; the other player has a
/// 2/2, a 2/6, a planeswalker with three loyalty counters and an
/// artifact.
///
/// Its controller has priority with {R} in their pool. The engine offers
/// them the ability once at each player, each creature and the
/// planeswalker (CR 115.4) for each of the two creatures they control,
/// the Cultist among them, and in no other way: answered with it at the
/// artifact, or with the other player's creature, the artifact or
/// nothing sacrificed, it plays nothing (701.21a). Played, the Cultist
/// is tapped, the creature is in its owner's graveyard and the ability
/// on the stack with that target ([`is_paid_with`]); resolved, 2 damage
/// has been dealt to the target ([`is_dealt_two`]) and nothing else of
/// the game has changed. Sacrificed for its own ability, the Cultist
/// deals the damage all the same, as it last existed (608.2h, 113.7a).
/// Aimed at the creature that is then sacrificed for it, the ability
/// does not resolve, its target gone (608.2b), and nothing else changes.
///
/// It is not offered, and played all the same nothing changes, for no
/// mana, for one mana that is not red, with the Cultist tapped, or the
/// turn the Cultist came under its controller's control (602.5a).
fn skirsdag_cultist((how, whose): (Cultist, u8)) {
    let (mut registry, mut state, card) = board(Box::new(SkirsdagCultist));
    let you = PlayerId(whose);
    let other = 1 - whose;
    let its = ("Skirsdag Cultist", 0);
    let cultist = on_the_battlefield(&mut state, &registry, card, whose);
    let mine = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let small = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    let stout = a_permanent(&mut state, &mut registry, Permanent::Stout, (other, other));
    let walker = a_permanent(&mut state, &mut registry, Permanent::Planeswalker, (other, other));
    let artifact = a_permanent(&mut state, &mut registry, Permanent::Artifact, (other, other));
    has_what_is_printed(&state, &registry, cultist, oracle::printed("Skirsdag Cultist"));
    let turn = if how == Cultist::InTheOtherPlayersTurn { other } else { whose };
    has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
    let at_them = Target::Player(PlayerId(other));
    match how {
        Cultist::IsOfferedAtEachTargetForEachCreature => {
            mana_for_symbols(&mut state, you, oracle::ability_cost(its.0, its.1));
            let targets = [
                Target::Player(PlayerId(0)), Target::Player(PlayerId(1)),
                Target::Object(cultist), Target::Object(mine), Target::Object(small), Target::Object(stout), Target::Object(walker),
            ];
            is_offered_at_each_for_each(&state, &registry, cultist, &targets, &[cultist, mine]);
            let offered = the_ability_paid_with(&state, &registry, cultist, Some(&at_them), Some(mine)).expect("the engine offers the ability");
            for paid in [Some(small), Some(artifact), None] {
                let forged = paid_with(&offered, paid);
                is_refused(&mut state, &registry, &forged);
                std::mem::forget(forged);
            }
            let mut forged = offered.clone();
            if let Action::ActivateAbility { targets, .. } = &mut forged {
                targets[0] = Target::Object(artifact);
            }
            is_refused(&mut state, &registry, &forged);
            std::mem::forget((forged, offered, targets));
        }
        Cultist::NotForOneManaLess => is_not_paid_for(&mut state, &registry, cultist, its, (at_them, mine), Refused::ForOneManaLess),
        Cultist::NotForManaOfNoColour => is_not_paid_for(&mut state, &registry, cultist, its, (at_them, mine), Refused::ForManaOfNoColour),
        Cultist::NotTapped => is_not_paid_for(&mut state, &registry, cultist, its, (at_them, mine), Refused::Tapped),
        Cultist::NotTheTurnItArrives => is_not_paid_for(&mut state, &registry, cultist, its, (at_them, mine), Refused::TheTurnItArrives),
        _ => {
            let (target, paid) = match how {
                Cultist::AtItsController => (Target::Player(you), mine),
                Cultist::AtAStoutCreature => (Target::Object(stout), mine),
                Cultist::AtASmallCreature => (Target::Object(small), mine),
                Cultist::AtAPlaneswalker => (Target::Object(walker), mine),
                Cultist::SacrificingItself => (at_them, cultist),
                Cultist::AtTheCreatureSacrificed => (Target::Object(mine), mine),
                _ => (at_them, mine),
            };
            let mut expected = everything(&state, &registry);
            expected.of(cultist).tapped = true;
            is_paid_with(&mut state, &registry, &mut expected, cultist, its, Some(target.clone()), paid);
            the_top_resolves(&mut state, &registry, &mut expected);
            if how != Cultist::AtTheCreatureSacrificed {
                is_dealt_two(&mut expected, &target);
            }
            nothing_has_triggered(&state, &registry, &expected);
            std::mem::forget(target);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    skirsdag_cultist_deals_two_damage_to_the_other_player_for_a_creature_sacrificed: skirsdag_cultist((Cultist::AtTheOtherPlayer, 0));
    skirsdag_cultist_of_the_second_player_deals_two_damage_to_the_first_for_a_creature_sacrificed: skirsdag_cultist((Cultist::AtTheOtherPlayer, 1));
    skirsdag_cultist_deals_two_damage_to_its_controller: skirsdag_cultist((Cultist::AtItsController, 0));
    skirsdag_cultist_deals_two_damage_to_a_creature_that_survives_it: skirsdag_cultist((Cultist::AtAStoutCreature, 0));
    skirsdag_cultist_deals_two_damage_to_a_creature_that_dies_of_it: skirsdag_cultist((Cultist::AtASmallCreature, 0));
    skirsdag_cultist_deals_two_damage_to_a_planeswalker: skirsdag_cultist((Cultist::AtAPlaneswalker, 0));
    skirsdag_cultist_sacrificed_for_its_own_ability_deals_the_damage_all_the_same: skirsdag_cultist((Cultist::SacrificingItself, 0));
    skirsdag_cultist_aimed_at_the_creature_sacrificed_for_it_deals_no_damage: skirsdag_cultist((Cultist::AtTheCreatureSacrificed, 0));
    skirsdag_cultist_deals_two_damage_in_the_other_players_turn: skirsdag_cultist((Cultist::InTheOtherPlayersTurn, 0));
    skirsdag_cultist_is_offered_at_each_target_for_each_creature_of_its_controllers: skirsdag_cultist((Cultist::IsOfferedAtEachTargetForEachCreature, 0));
    skirsdag_cultist_deals_no_damage_for_no_mana: skirsdag_cultist((Cultist::NotForOneManaLess, 0));
    skirsdag_cultist_deals_no_damage_for_mana_that_is_not_red: skirsdag_cultist((Cultist::NotForManaOfNoColour, 0));
    skirsdag_cultist_deals_no_damage_tapped: skirsdag_cultist((Cultist::NotTapped, 0));
    skirsdag_cultist_deals_no_damage_the_turn_it_arrives: skirsdag_cultist((Cultist::NotTheTurnItArrives, 0));
}

/// How a row of [`stitchers_apprentice`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Apprentice {
    SacrificesTheToken,
    SacrificesItself,
    SacrificesAnotherCreature,
    /// The token, in the other player's main phase.
    InTheOtherPlayersTurn,
    NotForOneManaLess,
    NotForManaOfNoColour,
    NotTapped,
    NotTheTurnItArrives,
}

/// Stitcher's Apprentice, "{1}{U}, {T}: Create a 2/2 blue Homunculus
/// creature token, then sacrifice a creature.", on the battlefield under
/// the player `whose` names with a 2/2 creature of theirs, and a 2/2 of
/// the other player's.
///
/// Its controller has priority with {1}{U} in their pool and is offered
/// the ability with nothing to sacrifice for it; played, the Apprentice
/// is tapped and the ability on the stack ([`is_activated`]). As it
/// resolves there is one new permanent, a 2/2 blue Homunculus creature
/// token under its controller's control (CR 111.1), and with the stack
/// empty and no one given priority the engine asks them which creature
/// to sacrifice (ruling of 2018-12-07: "Nothing can happen between the
/// two"), offering the Apprentice, the other creature of theirs and the
/// token, and not the other player's creature. The one they name is
/// sacrificed (ruling of 2018-12-07: "could be the Homunculus you've
/// just created. It could also be Stitcher's Apprentice itself."): a
/// card is in its owner's graveyard (701.21a), and the token is gone
/// from the game by the time anyone has priority (704.5d). Nothing else
/// has changed.
///
/// It is not offered, and played all the same nothing changes, for one
/// mana less, for two mana neither of them blue, with the Apprentice
/// tapped, or the turn it came under its controller's control (602.5a).
fn stitchers_apprentice((how, whose): (Apprentice, u8)) {
    let (mut registry, mut state, card) = board(Box::new(StitchersApprentice));
    let you = PlayerId(whose);
    let its = ("Stitcher's Apprentice", 0);
    let apprentice = on_the_battlefield(&mut state, &registry, card, whose);
    let mine = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let last = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    has_what_is_printed(&state, &registry, apprentice, oracle::printed("Stitcher's Apprentice"));
    let turn = if how == Apprentice::InTheOtherPlayersTurn { 1 - whose } else { whose };
    has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
    let why = match how {
        Apprentice::NotForOneManaLess => Some(Refused::ForOneManaLess),
        Apprentice::NotForManaOfNoColour => Some(Refused::ForManaOfNoColour),
        Apprentice::NotTapped => Some(Refused::Tapped),
        Apprentice::NotTheTurnItArrives => Some(Refused::TheTurnItArrives),
        _ => None,
    };
    if let Some(why) = why {
        is_not_activated(&mut state, &registry, apprentice, its, None, why);
        std::mem::forget((registry, state));
        return;
    }
    let mut expected = everything(&state, &registry);

    mana_for_symbols(&mut state, you, oracle::ability_cost(its.0, its.1));
    let ability = the_ability(&state, &registry, apprentice, None).expect("the engine offers the ability");
    assert!(matches!(&ability, Action::ActivateAbility { sacrifice: None, .. }));
    expected.of(apprentice).tapped = true;
    is_activated(&mut state, &registry, &mut expected, apprentice, &ability);
    std::mem::forget(ability);
    the_top_resolves(&mut state, &registry, &mut expected);

    are_new_tokens(&state, &registry, &mut expected, (last, 1, whose), (2, 2), Color::Blue, "Homunculus", &[]);
    let token = ObjectId(last.0 + 1);
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseTarget { options, optional, effect: PendingEffect::SacrificeCreature { .. }, .. } }) => {
            assert!(*player == you && *source == apprentice && !*optional);
            assert!(options.len() == 3);
            for id in [apprentice, mine, token] {
                assert!(options.contains(&Target::Object(id)));
            }
        }
        _ => panic!("the engine asks which creature"),
    }
    expected.asked = true;
    assert!(the_same(&everything(&state, &registry), &expected));
    expected.asked = false;
    let gone = match how {
        Apprentice::SacrificesItself => apprentice,
        Apprentice::SacrificesAnotherCreature => mine,
        _ => token,
    };
    let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(Target::Object(gone))) };
    play(&mut state, &registry, &answer);
    std::mem::forget(answer);
    to_the_next_decision(&mut state, &registry);
    if gone == token {
        expected.objects[usize::try_from(token.0).expect("a small id")] = None;
    } else {
        expected.is_buried(gone, whose);
    }
    expected.a_creature_died = true;
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    stitchers_apprentice_makes_a_homunculus_and_its_controller_sacrifices_it: stitchers_apprentice((Apprentice::SacrificesTheToken, 0));
    stitchers_apprentice_of_the_second_player_makes_a_homunculus_and_they_sacrifice_it: stitchers_apprentice((Apprentice::SacrificesTheToken, 1));
    stitchers_apprentice_makes_a_homunculus_and_is_sacrificed_itself: stitchers_apprentice((Apprentice::SacrificesItself, 0));
    stitchers_apprentice_makes_a_homunculus_and_its_controller_sacrifices_another_creature: stitchers_apprentice((Apprentice::SacrificesAnotherCreature, 0));
    stitchers_apprentice_makes_a_homunculus_in_the_other_players_turn: stitchers_apprentice((Apprentice::InTheOtherPlayersTurn, 0));
    stitchers_apprentice_makes_nothing_for_one_mana_less: stitchers_apprentice((Apprentice::NotForOneManaLess, 0));
    stitchers_apprentice_makes_nothing_for_mana_that_is_not_blue: stitchers_apprentice((Apprentice::NotForManaOfNoColour, 0));
    stitchers_apprentice_makes_nothing_tapped: stitchers_apprentice((Apprentice::NotTapped, 0));
    stitchers_apprentice_makes_nothing_the_turn_it_arrives: stitchers_apprentice((Apprentice::NotTheTurnItArrives, 0));
}

a_colour_short! { Blue
    stitchers_apprentice_makes_nothing_with_colourless_for_its_blue: stitchers_apprentice((Apprentice::NotForOneManaLess, 0));
}

/// How a row of [`ghost_quarter`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Quarter {
    /// At the other player's land; they take the Forest.
    TakesTheForest,
    TakesTheIsland,
    /// The other player does not search.
    Declines,
    /// The other player searches, and finds neither of the two there.
    FindsNothing,
    /// At a land of its controller's own; they take the Forest.
    AtItsControllersLand,
    /// At a land the other player controls and the Ghost Quarter's
    /// controller owns; the other player takes the Forest.
    AtALandTheyDoNotOwn,
    AtItself,
    /// At the other player's land, which has a regeneration shield.
    AtALandThatRegenerates,
    /// The other player's library has no basic land card, and they search.
    WithNoBasicLandCard,
    /// The same, and they do not.
    WithNoBasicLandCardDeclines,
    InTheOtherPlayersTurn,
    /// The turn the Ghost Quarter came under its controller's control.
    TheTurnItArrives,
    IsAimedOnlyAtALand,
    NotTapped,
}

/// Ghost Quarter, "{T}, Sacrifice this land: Destroy target land. Its
/// controller may search their library for a basic land card, put it
/// onto the battlefield, then shuffle.", on the battlefield under the
/// player `whose` names. Each player has a land, and the other player a
/// creature and an artifact. The library of the player whose land it
/// will be aimed at is a creature card, a Forest, a land card that is
/// not basic and an Island, or in the rows of no basic land card two
/// creature cards in place of the Forest and the Island; the other
/// library is one card.
///
/// Its controller has priority and no mana, and is offered the ability
/// at each land, their own and the Ghost Quarter itself among them, and
/// at nothing else ([`is_aimed_only_at`]). Played at one, the Ghost
/// Quarter is in its owner's graveyard and the ability on the stack with
/// that target ([`is_sacrificed_for`]). It is a land, not a creature,
/// and is activated the turn it arrives (CR 602.5a); tapped, it is not
/// offered, and played all the same nothing changes.
///
/// Resolved, the land is in its owner's graveyard (701.8a), and the
/// engine asks the player who controlled it, its owner or not, whether to
/// search. If they do not, their library is as it was. If they do it asks
/// which card, offering the Forest and the Island and nothing else
/// (701.23a). The card they name is on the battlefield under their
/// control, untapped, and their library has been shuffled (701.24a): the
/// three cards left, in the order the engine's shuffle gives them. They
/// may find neither (701.23b: they are not "required to find some or all
/// of those cards even if they're present in that zone"), and their
/// library of four has been shuffled all the same. A land with a
/// regeneration shield is not destroyed, tapped instead and its shield
/// used (701.19a), and its controller is asked all the same (ruling of
/// 2013-07-01: "The target land's controller gets to search for a basic
/// land card even if that land wasn't destroyed by Ghost Quarter's
/// ability."). Nothing else of the game has changed.
///
/// Aimed at itself the ability does not resolve, its target gone
/// (608.2b), and no one is asked anything (ruling of 2006-05-01: "You
/// won't get to search for a land card.").
///
/// With no basic land card in that library they are asked whether to
/// search all the same, and if they do the library has been shuffled and
/// nothing else is asked.
///
/// Until 2026-12-23 the engine asked the two as one question, which card
/// or none, and took none as not searching; and with no basic land card
/// there it asked nothing. Neither row of a search that finds nothing
/// could be played.
fn ghost_quarter((how, whose): (Quarter, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GhostQuarter));
    let you = PlayerId(whose);
    let other = 1 - whose;
    let its = ("Ghost Quarter", 1);
    let quarter = on_the_battlefield(&mut state, &registry, card, whose);
    let owner = if how == Quarter::AtALandTheyDoNotOwn { whose } else { other };
    let theirs = a_permanent(&mut state, &mut registry, Permanent::Land, (owner, other));
    let mine = a_permanent(&mut state, &mut registry, Permanent::Land, (whose, whose));
    let creature = a_permanent(&mut state, &mut registry, Permanent::Creature, (other, other));
    let artifact = a_permanent(&mut state, &mut registry, Permanent::Artifact, (other, other));
    let (land, searcher) = if how == Quarter::AtItsControllersLand { (mine, whose) } else { (theirs, other) };
    let no_basic = matches!(how, Quarter::WithNoBasicLandCard | Quarter::WithNoBasicLandCardDeclines);
    let kinds = if no_basic {
        [InLibrary::ACreatureCard, InLibrary::ALandThatIsNotBasic, InLibrary::ACreatureCard, InLibrary::ACreatureCard]
    } else {
        [InLibrary::ACreatureCard, InLibrary::AForest, InLibrary::ALandThatIsNotBasic, InLibrary::AnIsland]
    };
    let mut library = [quarter; 4];
    for (slot, what) in library.iter_mut().zip(kinds) {
        *slot = in_the_library(&mut state, &mut registry, searcher, what);
    }
    a_library(&mut state, &mut registry, 1 - searcher, 1);
    if how == Quarter::AtALandThatRegenerates {
        state.add_regeneration_shield(theirs);
    }
    if how == Quarter::TheTurnItArrives {
        state.get_object_mut(quarter).expect("an object").summoning_sick = true;
    }
    let turn = if how == Quarter::InTheOtherPlayersTurn { other } else { whose };
    has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
    match how {
        Quarter::IsAimedOnlyAtALand => {
            let at = [Target::Object(theirs), Target::Object(mine), Target::Object(quarter)];
            let not = [Target::Object(creature), Target::Object(artifact), Target::Player(PlayerId(0)), Target::Player(PlayerId(1))];
            is_aimed_only_at(&mut state, &registry, quarter, its, &at, &not);
        }
        Quarter::NotTapped => is_not_activated(&mut state, &registry, quarter, its, Some(Target::Object(theirs)), Refused::Tapped),
        Quarter::AtItself => {
            let mut expected = everything(&state, &registry);
            is_sacrificed_for(&mut state, &registry, &mut expected, quarter, its, Some(Target::Object(quarter)));
            the_top_resolves(&mut state, &registry, &mut expected);
            nothing_has_triggered(&state, &registry, &expected);
        }
        _ => {
            let mut expected = everything(&state, &registry);
            is_sacrificed_for(&mut state, &registry, &mut expected, quarter, its, Some(Target::Object(land)));
            the_top_resolves(&mut state, &registry, &mut expected);
            if how == Quarter::AtALandThatRegenerates {
                let seen = expected.of(land);
                (seen.tapped, seen.shields) = (true, 0);
            } else {
                expected.is_buried(land, if land == mine { whose } else { owner });
            }
            let searches = !matches!(how, Quarter::Declines | Quarter::WithNoBasicLandCardDeclines);
            answers_whether(&mut state, &registry, quarter, searcher, searches, &mut expected);
            if !searches {
                nothing_has_triggered(&state, &registry, &expected);
                std::mem::forget((registry, state));
                return;
            }
            if no_basic {
                is_shuffled(&mut state, &mut expected, searcher, &library);
                nothing_has_triggered(&state, &registry, &expected);
                std::mem::forget((registry, state));
                return;
            }
            let (forest, island) = (library[1], library[3]);
            match &state.awaiting_action {
                Some(AwaitingAction::ResolutionChoice {
                    player, source,
                    choice: ResolutionChoiceKind::ChooseFromLibrary { options, searcher: by, source_id, destination, tapped, .. },
                }) => {
                    assert!(*player == PlayerId(searcher) && *source == quarter && *source_id == quarter);
                    assert!(*by == PlayerId(searcher) && *destination == Zone::Battlefield && !*tapped);
                    assert!(options.len() == 2 && options.contains(&forest) && options.contains(&island));
                }
                _ => panic!("the engine asks which card to find"),
            }
            expected.asked = true;
            assert!(the_same(&everything(&state, &registry), &expected));
            expected.asked = false;
            let taken = match how {
                Quarter::TakesTheIsland => Some(island),
                Quarter::FindsNothing => None,
                _ => Some(forest),
            };
            let answer = Action::ResolveChoice {
                choice: match taken {
                    Some(card) => ResolvedChoice::ChosenCard(card),
                    None => ResolvedChoice::ChosenTarget(None),
                },
            };
            play(&mut state, &registry, &answer);
            std::mem::forget(answer);
            to_the_next_decision(&mut state, &registry);
            if let Some(card) = taken {
                let seen = expected.of(card);
                (seen.zone, seen.sick) = (Zone::Battlefield, true);
                let mut left = [quarter; 3];
                let mut n = 0;
                for id in library {
                    if id != card {
                        left[n] = id;
                        n += 1;
                    }
                }
                assert!(n == 3);
                expected.players[usize::from(searcher)].library[3] = None;
                is_shuffled(&mut state, &mut expected, searcher, &left);
            } else {
                is_shuffled(&mut state, &mut expected, searcher, &library);
            }
            nothing_has_triggered(&state, &registry, &expected);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    ghost_quarter_destroys_the_other_players_land_and_they_find_a_forest: ghost_quarter((Quarter::TakesTheForest, 0));
    ghost_quarter_of_the_second_player_destroys_the_first_players_land_and_they_find_a_forest: ghost_quarter((Quarter::TakesTheForest, 1));
    ghost_quarter_destroys_a_land_and_its_controller_finds_the_island_they_choose: ghost_quarter((Quarter::TakesTheIsland, 0));
    ghost_quarter_destroys_a_land_and_its_controller_does_not_search: ghost_quarter((Quarter::Declines, 0));
    ghost_quarter_destroys_its_controllers_own_land_and_they_find_a_forest: ghost_quarter((Quarter::AtItsControllersLand, 0));
    ghost_quarter_lets_the_player_who_controlled_the_land_search_and_not_its_owner: ghost_quarter((Quarter::AtALandTheyDoNotOwn, 0));
    ghost_quarter_aimed_at_itself_does_nothing: ghost_quarter((Quarter::AtItself, 0));
    ghost_quarter_lets_the_controller_of_a_land_that_regenerates_search_all_the_same: ghost_quarter((Quarter::AtALandThatRegenerates, 0));
    ghost_quarter_destroys_a_land_and_its_controller_searches_and_finds_nothing: ghost_quarter((Quarter::FindsNothing, 0));
    ghost_quarter_destroys_a_land_whose_controller_searches_with_no_basic_land_card_to_find: ghost_quarter((Quarter::WithNoBasicLandCard, 0));
    ghost_quarter_destroys_a_land_whose_controller_has_no_basic_land_card_and_does_not_search: ghost_quarter((Quarter::WithNoBasicLandCardDeclines, 0));
    ghost_quarter_destroys_a_land_in_the_other_players_turn: ghost_quarter((Quarter::InTheOtherPlayersTurn, 0));
    ghost_quarter_destroys_a_land_the_turn_it_arrives: ghost_quarter((Quarter::TheTurnItArrives, 0));
    ghost_quarter_is_aimed_only_at_a_land: ghost_quarter((Quarter::IsAimedOnlyAtALand, 0));
    ghost_quarter_destroys_nothing_tapped: ghost_quarter((Quarter::NotTapped, 0));
}

/// How a row of [`blazing_torch_thrown`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Torch {
    AtTheOtherPlayer,
    /// At the other player's 2/6.
    AtAStoutCreature,
    /// At the other player's 2/2.
    AtASmallCreature,
    AtAPlaneswalker,
    /// At the creature that carries it.
    AtItsBearer,
    InTheOtherPlayersTurn,
    IsAimedAtAnyTarget,
    NotTapped,
    NotTheTurnItArrives,
    /// The Torch is attached to nothing.
    NotUnattached,
    /// The Torch is attached to the other player's creature.
    NotOnTheOtherPlayersCreature,
}

/// Blazing Torch, "Equipped creature has "{T}, Sacrifice Blazing Torch:
/// Blazing Torch deals 2 damage to any target."", on the battlefield
/// under the player `whose` names, attached to a 2/2 creature of theirs
/// unless the row says otherwise; the other player has a 2/2, a 2/6, a
/// planeswalker with three loyalty counters and an artifact.
///
/// Its controller has priority and no mana. The engine offers them the
/// ability as the creature's, at each player, each creature and the
/// planeswalker and at nothing else, not the artifact nor the Torch (CR
/// 115.4; [`is_aimed_only_at`]). Played at one, the creature is tapped,
/// the Torch is in its owner's graveyard, and the ability is on the
/// stack with that target (602.2b, 601.2h, 701.21a); resolved, 2 damage
/// has been dealt to the target ([`is_dealt_two`]) and nothing else of
/// the game has changed. The creature that carried it dies of it too.
///
/// It is the creature's ability with {T} in its cost: it is not offered,
/// and played all the same nothing changes, with the creature tapped or
/// the turn the creature came under its controller's control (602.5a).
/// A creature the Torch is not attached to has no such ability. With the
/// Torch on the other player's creature neither player is offered it
/// (ruling of 2009-10-01: "the damage ability can't be activated by
/// either player").
fn blazing_torch_thrown((how, whose): (Torch, u8)) {
    let (mut registry, mut state, card) = board(Box::new(BlazingTorch));
    let you = PlayerId(whose);
    let other = 1 - whose;
    let its = ("Blazing Torch", 0);
    let torch = on_the_battlefield(&mut state, &registry, card, whose);
    let bearer = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let small = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    let stout = a_permanent(&mut state, &mut registry, Permanent::Stout, (other, other));
    let walker = a_permanent(&mut state, &mut registry, Permanent::Planeswalker, (other, other));
    let artifact = a_permanent(&mut state, &mut registry, Permanent::Artifact, (other, other));
    if how == Torch::NotOnTheOtherPlayersCreature {
        assert!(state.attach(torch, small));
    } else if how != Torch::NotUnattached {
        assert!(state.attach(torch, bearer));
    }
    let turn = if how == Torch::InTheOtherPlayersTurn { other } else { whose };
    let at_them = Target::Player(PlayerId(other));
    match how {
        Torch::NotUnattached => {
            has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
            assert!(abilities_offered(&state, &registry, bearer) == 0);
        }
        Torch::NotOnTheOtherPlayersCreature => {
            has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(other), other);
            assert!(abilities_offered(&state, &registry, small) == 0);
            comes_to_have_priority(&mut state, &registry, you);
            assert!(abilities_offered(&state, &registry, small) == 0);
        }
        Torch::IsAimedAtAnyTarget => {
            has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
            let at = [
                Target::Player(PlayerId(0)), Target::Player(PlayerId(1)),
                Target::Object(bearer), Target::Object(small), Target::Object(stout), Target::Object(walker),
            ];
            is_aimed_only_at(&mut state, &registry, bearer, its, &at, &[Target::Object(artifact), Target::Object(torch)]);
        }
        Torch::NotTapped => {
            has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
            is_not_activated(&mut state, &registry, bearer, its, Some(at_them), Refused::Tapped);
        }
        Torch::NotTheTurnItArrives => {
            has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
            is_not_activated(&mut state, &registry, bearer, its, Some(at_them), Refused::TheTurnItArrives);
        }
        _ => {
            has_priority_in_a_main_phase_of(&mut state, &registry, you, turn);
            let target = match how {
                Torch::AtAStoutCreature => Target::Object(stout),
                Torch::AtASmallCreature => Target::Object(small),
                Torch::AtAPlaneswalker => Target::Object(walker),
                Torch::AtItsBearer => Target::Object(bearer),
                _ => at_them,
            };
            let mut expected = everything(&state, &registry);
            assert!(state.players[usize::from(whose)].mana_pool.total() == 0);
            let ability = the_ability(&state, &registry, bearer, Some(&target)).expect("the engine offers the ability");
            assert!(matches!(&ability, Action::ActivateAbility { sacrifice: None, .. }));
            expected.of(bearer).tapped = true;
            expected.is_buried(torch, whose);
            is_activated(&mut state, &registry, &mut expected, bearer, &ability);
            assert!(matches!(state.stack.last(), Some(StackEntry::Ability { targets, .. }) if targets.len() == 1 && targets[0] == target));
            std::mem::forget(ability);
            the_top_resolves(&mut state, &registry, &mut expected);
            is_dealt_two(&mut expected, &target);
            nothing_has_triggered(&state, &registry, &expected);
            std::mem::forget(target);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    blazing_torch_thrown_deals_two_damage_to_the_other_player: blazing_torch_thrown((Torch::AtTheOtherPlayer, 0));
    blazing_torch_of_the_second_player_thrown_deals_two_damage_to_the_first: blazing_torch_thrown((Torch::AtTheOtherPlayer, 1));
    blazing_torch_thrown_deals_two_damage_to_a_creature_that_survives_it: blazing_torch_thrown((Torch::AtAStoutCreature, 0));
    blazing_torch_thrown_deals_two_damage_to_a_creature_that_dies_of_it: blazing_torch_thrown((Torch::AtASmallCreature, 0));
    blazing_torch_thrown_deals_two_damage_to_a_planeswalker: blazing_torch_thrown((Torch::AtAPlaneswalker, 0));
    blazing_torch_thrown_at_the_creature_that_carries_it_kills_it: blazing_torch_thrown((Torch::AtItsBearer, 0));
    blazing_torch_is_thrown_in_the_other_players_turn: blazing_torch_thrown((Torch::InTheOtherPlayersTurn, 0));
    blazing_torch_is_thrown_at_any_target_and_nothing_else: blazing_torch_thrown((Torch::IsAimedAtAnyTarget, 0));
    blazing_torch_is_not_thrown_by_a_tapped_creature: blazing_torch_thrown((Torch::NotTapped, 0));
    blazing_torch_is_not_thrown_by_a_creature_the_turn_it_arrives: blazing_torch_thrown((Torch::NotTheTurnItArrives, 0));
    blazing_torch_attached_to_nothing_gives_no_creature_the_ability: blazing_torch_thrown((Torch::NotUnattached, 0));
    blazing_torch_on_the_other_players_creature_is_thrown_by_neither_player: blazing_torch_thrown((Torch::NotOnTheOtherPlayersCreature, 0));
}
