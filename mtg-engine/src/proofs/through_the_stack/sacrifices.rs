//! What a card's activated ability does when the card itself is
//! sacrificed for it, by hand: "Sacrifice this creature: ..." and its
//! kin. Every row takes the ability from what the engine offers the
//! player it is asking, with the mana of the cost the Oracle prints for
//! it in their pool (`oracle::ability_cost`), plays it through the
//! engine's own loop and has each player pass until it resolves; what it
//! asks as it resolves is answered through the loop too.
//! `scripts/kani/claims.tsv` has each row against the lines it is of.

use super::abilities::{has_priority_in_a_main_phase_of, is_activated, is_aimed_only_at, is_not_activated, the_ability, the_top_resolves, Refused};
use super::abilities::{abilities_offered, comes_to_have_priority};
use super::combat::a_creature_of;
use super::dies::is_shuffled;
use super::enters::A_CREATURE;
use super::steps::{before_the_turn_of, nothing_has_triggered, on_the_battlefield, the_upkeep_begins};
use super::*;
use crate::actions::ResolvedChoice;
use crate::cards::doom_blade::DoomBlade;
use crate::cards::isd::{
    brain_weevil::BrainWeevil, full_moons_rise::FullMoonsRise, selfless_cathar::SelflessCathar, silverchase_fox::SilverchaseFox,
    spectral_flight::SpectralFlight, travelers_amulet::TravelersAmulet,
};
use crate::state::{AwaitingAction, ResolutionChoiceKind, StackEntry};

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
fn is_sacrificed_for(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, source: ObjectId, (name, n): (&str, usize), target: Option<Target>) {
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
        let flight = registry.register(Box::new(SpectralFlight));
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

/// What a card in a row's library is.
#[derive(Clone, Copy, PartialEq)]
enum InLibrary {
    ACreatureCard,
    AForest,
    AnIsland,
    /// A land card with no supertype.
    ALandThatIsNotBasic,
}

/// A card of the kind `what` on the bottom of the library of the player
/// `whose` names.
fn in_the_library(state: &mut GameState, registry: &mut CardRegistry, whose: u8, what: InLibrary) -> ObjectId {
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
                None => registry.register(card),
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
        is_shuffled(&state, &mut expected, whose, &library);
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
            is_shuffled(&state, &mut expected, whose, &left);
        }
        None => is_shuffled(&state, &mut expected, whose, &library),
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
    let a_blade = registry.register(Box::new(DoomBlade));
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
fn discards(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, weevil: ObjectId, who: PlayerId, (cards, left): (&[ObjectId], usize), card: ObjectId) {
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
