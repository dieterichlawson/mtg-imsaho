//! What a card's text counts, by hand. A creature whose power and
//! toughness are a number of cards or of permanents its text names: the
//! four the Oracle prints as */*, and one it prints 3/3 and gives more.
//! And an Aura and an Equipment that give the creature they are on as
//! much as a number of cards in their controller's graveyard. Every row
//! casts the card, activates it, or casts the spell that changes what it
//! counts, through the engine's own loop for the cost the Oracle prints,
//! and holds the whole game after to what the text says; the numbers a
//! row expects are written in the row, not counted from the game. `scripts/kani/claims.tsv` has each row against the lines it is
//! of.

use super::combat::a_creature_of;
use super::dies::are_new_tokens;
use super::enters::{in_the_graveyard, its_trigger_resolves, A_CREATURE};
use super::steps::{its_trigger_waits, nothing_has_triggered, on_the_battlefield};
use super::*;
use crate::cards::doom_blade::DoomBlade;
use crate::cards::isd::{
    boneyard_wurm::BoneyardWurm, geist_honored_monk::GeistHonoredMonk, runechanters_pike::RunechantersPike,
    scourge_of_geier_reach::ScourgeOfGeierReach, splinterfright::Splinterfright, sturmgeist::Sturmgeist, wreath_of_geists::WreathOfGeists,
};

/// A creature card whose power and toughness its text has follow a
/// count: four the Oracle prints as */*, and one it prints 3/3.
#[derive(Clone, Copy, PartialEq)]
enum Counts {
    /// "Boneyard Wurm's power and toughness are each equal to the number
    /// of creature cards in your graveyard."
    BoneyardWurm,
    /// "Splinterfright's power and toughness are each equal to the
    /// number of creature cards in your graveyard.", with trample.
    Splinterfright,
    /// "Sturmgeist's power and toughness are each equal to the number of
    /// cards in your hand.", with flying.
    Sturmgeist,
    /// "Geist-Honored Monk's power and toughness are each equal to the
    /// number of creatures you control.", with vigilance.
    GeistHonoredMonk,
    /// Printed 3/3: "This creature gets +1/+1 for each creature your
    /// opponents control."
    ScourgeOfGeierReach,
}

impl Counts {
    fn name(self) -> &'static str {
        match self {
            Counts::BoneyardWurm => "Boneyard Wurm",
            Counts::Splinterfright => "Splinterfright",
            Counts::Sturmgeist => "Sturmgeist",
            Counts::GeistHonoredMonk => "Geist-Honored Monk",
            Counts::ScourgeOfGeierReach => "Scourge of Geier Reach",
        }
    }

    fn card(self) -> Box<dyn CardBehavior> {
        match self {
            Counts::BoneyardWurm => Box::new(BoneyardWurm),
            Counts::Splinterfright => Box::new(Splinterfright),
            Counts::Sturmgeist => Box::new(Sturmgeist),
            Counts::GeistHonoredMonk => Box::new(GeistHonoredMonk),
            Counts::ScourgeOfGeierReach => Box::new(ScourgeOfGeierReach),
        }
    }

    /// What the Oracle prints on its frame, its power and toughness the
    /// number `size` a row says its text comes to: nothing of them is
    /// counted from the game the row is held against.
    fn printed(self, size: i32) -> Printed {
        Printed { power: Some(size), toughness: Some(size), for_each_opposing_creature: (0, 0), ..oracle::printed(self.name()) }
    }

    /// Its power and toughness on the battlefield with `n` of what a
    /// row gives it to count: that number; one more of Geist-Honored
    /// Monk, a creature its controller controls; and three more of
    /// Scourge of Geier Reach, which the Oracle prints 3/3.
    fn with(self, n: usize) -> i32 {
        let n = i32::try_from(n).expect("a few");
        match self {
            Counts::GeistHonoredMonk => n + 1,
            Counts::ScourgeOfGeierReach => n + 3,
            _ => n,
        }
    }

    /// Whether what it counts is creature cards in a graveyard.
    fn counts_a_graveyard(self) -> bool {
        matches!(self, Counts::BoneyardWurm | Counts::Splinterfright)
    }
}

/// `n` of what `which` counts for the player `whose` names, and beside
/// them what it does not count. Of creature cards in a graveyard: a
/// sorcery card in the same graveyard, a creature card in the other
/// player's, and a creature of their own on the battlefield. Of cards in
/// hand: a card in the other player's hand, and a card in their own
/// graveyard. Of creatures they control: an artifact of theirs, and a
/// creature of the other player's. Of creatures the other player
/// controls: two creatures of their own, and an artifact of the other
/// player's.
fn what_it_counts(state: &mut GameState, registry: &mut CardRegistry, which: Counts, whose: u8, n: usize) {
    match which {
        Counts::BoneyardWurm | Counts::Splinterfright => {
            for _ in 0..n {
                a_card_in(state, registry, whose, Zone::Graveyard, true);
            }
            a_card_in(state, registry, whose, Zone::Graveyard, false);
            a_card_in(state, registry, 1 - whose, Zone::Graveyard, true);
            a_creature_of(state, registry, A_CREATURE, whose);
        }
        Counts::Sturmgeist => {
            for _ in 0..n {
                a_card_in(state, registry, whose, Zone::Hand, false);
            }
            a_card_in(state, registry, 1 - whose, Zone::Hand, false);
            a_card_in(state, registry, whose, Zone::Graveyard, false);
        }
        Counts::GeistHonoredMonk => {
            for _ in 0..n {
                a_creature_of(state, registry, A_CREATURE, whose);
            }
            a_permanent(state, registry, Permanent::Artifact, (whose, whose));
            a_creature_of(state, registry, A_CREATURE, 1 - whose);
        }
        Counts::ScourgeOfGeierReach => {
            for _ in 0..n {
                a_creature_of(state, registry, A_CREATURE, 1 - whose);
            }
            a_creature_of(state, registry, A_CREATURE, whose);
            a_creature_of(state, registry, A_CREATURE, whose);
            a_permanent(state, registry, Permanent::Artifact, (1 - whose, 1 - whose));
        }
    }
}

/// A creature card whose text counts, cast by the player `by` names in
/// their own main phase for the mana of its printed cost, with `n` of
/// what its text counts and, beside them, what it does not ([`what_it_counts`]);
/// and resolved. The cast is accepted and leaves the pool empty, so the
/// engine's cost for the card is the printed one (CR 601.2f-h).
///
/// With one or more to count, a card printed */* is on the battlefield
/// under its caster with the types, subtypes and keywords the Oracle
/// prints and no others, its power and toughness each that number
/// (208.2a, 613.4a): creature cards in its controller's graveyard, or
/// cards in their hand, itself no longer one of them. With none it is a
/// 0/0, and is in its
/// owner's graveyard before anyone has priority (704.5f); there Boneyard
/// Wurm and Splinterfright are 1/1, by the rulings of 2018-12-07 and
/// 2025-01-24: the ability "works in all zones, not just the
/// battlefield" and in the graveyard "it will count itself."
///
/// Geist-Honored Monk counts creatures its controller controls, and is
/// one of them (ruling of 2011-09-22: "As long as Geist-Honored Monk is
/// on the battlefield, its second ability will count itself."): with no
/// other it enters a 1/1. "When this creature enters, create two 1/1
/// white Spirit creature tokens with flying." is on the stack with no
/// target (603.6a); each player passes and it resolves: two new tokens
/// under its controller, each a 1/1 white Spirit creature with flying
/// and no other keyword, and the Monk two larger for them.
///
/// Scourge of Geier Reach, "This creature gets +1/+1 for each creature
/// your opponents control", is the 3/3 the Oracle prints with no creature
/// under the other player, and one more each way for each there is
/// (613.4c): not for the two creatures of its controller's, nor for the
/// other player's artifact.
///
/// Nothing else of the game has changed.
fn enters_the_size_it_counts((which, n, by): (Counts, usize, u8)) {
    let (mut registry, mut state, card) = board(which.card());
    let caster = PlayerId(by);
    what_it_counts(&mut state, &mut registry, which, by, n);
    state.active_player = caster;
    state.step = Step::PrecombatMain;
    state.priority_player = Some(caster);
    let spell = holds(&mut state, &registry, card, caster);
    let mut expected = everything(&state, &registry);

    // The Monk's ability is on the stack once the Monk has resolved.
    casts(&mut state, &registry, spell, Vec::new());
    all_pass(&mut state, &registry);
    assert!(state.stack.len() == usize::from(which == Counts::GeistHonoredMonk));

    expected.players[usize::from(by)].mana = 0;
    let size = which.with(n);
    if which == Counts::GeistHonoredMonk {
        let alone = which.printed(size);
        is_there_as_printed(&state, &registry, spell, alone, caster);
        *expected.of(spell) = alone.on_the_battlefield(*expected.of(spell), 0);
        its_trigger_waits(&state, &registry, spell, &mut expected);
        its_trigger_resolves(&mut state, &registry, spell, None);
        are_new_tokens(&state, &registry, &mut expected, (spell, 2, by), (1, 1), Color::White, "Spirit", &[Keyword::Flying]);
        let seen = expected.of(spell);
        (seen.power_now, seen.toughness_now) = (Some(size + 2), Some(size + 2));
        nothing_has_triggered(&state, &registry, &expected);
        has_what_is_printed(&state, &registry, spell, which.printed(size + 2));
    } else if size == 0 {
        expected.is_buried(spell, by);
        expected.a_creature_died = true;
        nothing_has_triggered(&state, &registry, &expected);
        let there = if which.counts_a_graveyard() { 1 } else { 0 };
        assert!(state.effective_power(spell, &registry) == Some(there) && state.effective_toughness(spell, &registry) == Some(there));
    } else {
        let printed = which.printed(size);
        is_there_as_printed(&state, &registry, spell, printed, caster);
        *expected.of(spell) = printed.on_the_battlefield(*expected.of(spell), 0);
        nothing_has_triggered(&state, &registry, &expected);
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    boneyard_wurm_cast_with_two_creature_cards_in_its_casters_graveyard_enters_a_two_two: enters_the_size_it_counts((Counts::BoneyardWurm, 2, 0));
    boneyard_wurm_cast_by_the_second_player_with_two_creature_cards_enters_a_two_two: enters_the_size_it_counts((Counts::BoneyardWurm, 2, 1));
    boneyard_wurm_cast_with_one_creature_card_in_its_casters_graveyard_enters_a_one_one: enters_the_size_it_counts((Counts::BoneyardWurm, 1, 0));
    boneyard_wurm_cast_with_no_creature_card_in_its_casters_graveyard_is_put_there: enters_the_size_it_counts((Counts::BoneyardWurm, 0, 0));
    splinterfright_cast_with_two_creature_cards_in_its_casters_graveyard_enters_a_two_two: enters_the_size_it_counts((Counts::Splinterfright, 2, 0));
    splinterfright_cast_by_the_second_player_with_two_creature_cards_enters_a_two_two: enters_the_size_it_counts((Counts::Splinterfright, 2, 1));
    splinterfright_cast_with_one_creature_card_in_its_casters_graveyard_enters_a_one_one: enters_the_size_it_counts((Counts::Splinterfright, 1, 0));
    splinterfright_cast_with_no_creature_card_in_its_casters_graveyard_is_put_there: enters_the_size_it_counts((Counts::Splinterfright, 0, 0));
    sturmgeist_cast_with_two_more_cards_in_hand_enters_a_two_two: enters_the_size_it_counts((Counts::Sturmgeist, 2, 0));
    sturmgeist_cast_by_the_second_player_with_two_more_cards_in_hand_enters_a_two_two: enters_the_size_it_counts((Counts::Sturmgeist, 2, 1));
    sturmgeist_cast_with_one_more_card_in_hand_enters_a_one_one: enters_the_size_it_counts((Counts::Sturmgeist, 1, 0));
    sturmgeist_cast_from_a_hand_of_one_is_put_into_its_owners_graveyard: enters_the_size_it_counts((Counts::Sturmgeist, 0, 0));
    geist_honored_monk_cast_alone_enters_a_one_one_and_makes_two_spirits: enters_the_size_it_counts((Counts::GeistHonoredMonk, 0, 0));
    geist_honored_monk_cast_by_the_second_player_alone_enters_a_one_one_and_makes_two_spirits: enters_the_size_it_counts((Counts::GeistHonoredMonk, 0, 1));
    geist_honored_monk_cast_beside_two_creatures_enters_a_three_three_and_makes_two_spirits: enters_the_size_it_counts((Counts::GeistHonoredMonk, 2, 0));
    scourge_of_geier_reach_cast_with_no_creature_under_the_other_player_enters_a_three_three: enters_the_size_it_counts((Counts::ScourgeOfGeierReach, 0, 0));
    scourge_of_geier_reach_cast_with_two_creatures_under_the_other_player_enters_a_five_five: enters_the_size_it_counts((Counts::ScourgeOfGeierReach, 2, 0));
    scourge_of_geier_reach_cast_by_the_second_player_with_two_creatures_under_the_first_enters_a_five_five: enters_the_size_it_counts((Counts::ScourgeOfGeierReach, 2, 1));
}

/// How what a row of [`follows_what_it_counts`] counts is changed: by Doom Blade,
/// cast by the creature's controller.
#[derive(Clone, Copy, PartialEq)]
enum Follows {
    /// At another creature of theirs.
    ACreatureOfItsControllersDies,
    /// At the other player's creature.
    ACreatureOfTheOtherPlayersDies,
    /// At the creature itself.
    ItDies,
    /// At the other player's creature, Doom Blade the one card in their
    /// hand.
    WithTheirLastCard,
}

/// A creature whose text counts, `owner`'s card on the battlefield under
/// `controller`, with one of what its text counts and, beside it, what
/// it does not ([`what_it_counts`]); its controller, who holds Doom Blade
/// besides, has another creature and so has the other player. It has
/// what the Oracle prints, with the power and toughness the row says its
/// text comes to: what its controller has, whoever owns it (CR 109.5).
///
/// Its controller casts Doom Blade in their main phase, and each player
/// passes. The whole game after each is what the row says: the creature
/// the spell was aimed at in its owner's graveyard, the spell in its
/// caster's, and the creature what its text then counts (613.4a, 613.4c).
/// Boneyard Wurm and Splinterfright are one larger for a creature card
/// come to their controller's graveyard, and no larger for one come to
/// the other player's or for the instant; destroyed themselves, they
/// are in their owner's graveyard and count that graveyard, themselves
/// among it. Sturmgeist is one smaller as soon as the spell has left its
/// controller's hand for the stack, and with no card left there is a 0/0
/// and in its owner's graveyard before the spell resolves (704.5f).
/// Geist-Honored Monk is one smaller for a creature its controller no
/// longer controls, and no smaller for the other player's. Scourge of
/// Geier Reach is one smaller for a creature the other player no longer
/// controls and no smaller for one of its controller's; "your opponents"
/// are its controller's, whoever owns it.
fn follows_what_it_counts((which, how, (owner, controller)): (Counts, Follows, (u8, u8))) {
    let (mut registry, mut state, card) = board(which.card());
    let you = PlayerId(controller);
    let it = on_the_battlefield(&mut state, &registry, card, owner);
    state.get_object_mut(it).expect("just created").controller = you;
    what_it_counts(&mut state, &mut registry, which, controller, if how == Follows::WithTheirLastCard { 0 } else { 1 });
    let yours = a_creature_of(&mut state, &mut registry, A_CREATURE, controller);
    let theirs = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - controller);
    let a_blade = registry.register(Box::new(DoomBlade));
    state.active_player = you;
    state.step = Step::PrecombatMain;
    state.priority_player = Some(you);
    let blade = holds(&mut state, &registry, a_blade, you);
    // What its text comes to: before the spell is cast, with the spell
    // on the stack, and with the spell resolved.
    let (before, cast, after) = match (which, how) {
        // The one creature card in its controller's graveyard, and the
        // creature card that comes there.
        (Counts::BoneyardWurm | Counts::Splinterfright, Follows::ACreatureOfItsControllersDies) => (1, 1, 2),
        // In its owner's graveyard: the creature card there, and itself.
        (Counts::BoneyardWurm | Counts::Splinterfright, Follows::ItDies) => (1, 1, 2),
        (Counts::BoneyardWurm | Counts::Splinterfright, _) => (1, 1, 1),
        // Doom Blade, the one card in its controller's hand.
        (Counts::Sturmgeist, Follows::WithTheirLastCard) => (1, 0, 0),
        // Doom Blade and one card more.
        (Counts::Sturmgeist, _) => (2, 1, 1),
        // Itself, the creature it is given to count, and the other
        // creature of its controller's.
        (Counts::GeistHonoredMonk, Follows::ACreatureOfItsControllersDies) => (3, 3, 2),
        (Counts::GeistHonoredMonk, _) => (3, 3, 3),
        // The 3/3 it prints, the creature it is given to count, and the
        // other creature of the other player's.
        (Counts::ScourgeOfGeierReach, Follows::ACreatureOfTheOtherPlayersDies) => (5, 5, 4),
        (Counts::ScourgeOfGeierReach, _) => (5, 5, 5),
    };
    has_what_is_printed(&state, &registry, it, which.printed(before));
    let victim = match how {
        Follows::ACreatureOfItsControllersDies => yours,
        Follows::ItDies => it,
        _ => theirs,
    };
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, blade, vec![Target::Object(victim)]);
    to_the_next_decision(&mut state, &registry);

    expected.of(blade).zone = Zone::Stack;
    expected.players[usize::from(controller)].mana = 0;
    expected.stack = 1;
    let mut there = true;
    if cast == 0 {
        expected.is_buried(it, owner);
        expected.a_creature_died = true;
        there = false;
    } else {
        (expected.of(it).power_now, expected.of(it).toughness_now) = (Some(cast), Some(cast));
    }
    assert!(the_same(&everything(&state, &registry), &expected));

    all_pass(&mut state, &registry);

    expected.stack = 0;
    let its_owner = state.get_object(victim).expect("still an object").owner;
    expected.is_buried(victim, its_owner.0);
    expected.a_creature_died = true;
    expected.has_resolved(blade, Cast { by: controller, flashback: false }, you);
    if victim == it {
        there = false;
    }
    if there {
        (expected.of(it).power_now, expected.of(it).toughness_now) = (Some(after), Some(after));
    }
    nothing_has_triggered(&state, &registry, &expected);
    if there {
        has_what_is_printed(&state, &registry, it, which.printed(after));
    } else if which.counts_a_graveyard() {
        assert!(state.effective_power(it, &registry) == Some(after) && state.effective_toughness(it, &registry) == Some(after));
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    boneyard_wurm_is_one_larger_for_a_creature_of_its_controllers_that_dies: follows_what_it_counts((Counts::BoneyardWurm, Follows::ACreatureOfItsControllersDies, (0, 0)));
    boneyard_wurm_of_the_second_player_is_one_larger_for_a_creature_of_theirs_that_dies: follows_what_it_counts((Counts::BoneyardWurm, Follows::ACreatureOfItsControllersDies, (1, 1)));
    boneyard_wurm_is_no_larger_for_a_creature_of_the_other_players_that_dies: follows_what_it_counts((Counts::BoneyardWurm, Follows::ACreatureOfTheOtherPlayersDies, (0, 0)));
    boneyard_wurm_destroyed_counts_itself_in_its_owners_graveyard: follows_what_it_counts((Counts::BoneyardWurm, Follows::ItDies, (0, 0)));
    boneyard_wurm_the_other_player_owns_counts_its_controllers_graveyard: follows_what_it_counts((Counts::BoneyardWurm, Follows::ACreatureOfItsControllersDies, (1, 0)));
    boneyard_wurm_the_other_player_owns_destroyed_counts_its_owners_graveyard: follows_what_it_counts((Counts::BoneyardWurm, Follows::ItDies, (1, 0)));
    splinterfright_is_one_larger_for_a_creature_of_its_controllers_that_dies: follows_what_it_counts((Counts::Splinterfright, Follows::ACreatureOfItsControllersDies, (0, 0)));
    splinterfright_of_the_second_player_is_one_larger_for_a_creature_of_theirs_that_dies: follows_what_it_counts((Counts::Splinterfright, Follows::ACreatureOfItsControllersDies, (1, 1)));
    splinterfright_is_no_larger_for_a_creature_of_the_other_players_that_dies: follows_what_it_counts((Counts::Splinterfright, Follows::ACreatureOfTheOtherPlayersDies, (0, 0)));
    splinterfright_destroyed_counts_itself_in_its_owners_graveyard: follows_what_it_counts((Counts::Splinterfright, Follows::ItDies, (0, 0)));
    splinterfright_the_other_player_owns_counts_its_controllers_graveyard: follows_what_it_counts((Counts::Splinterfright, Follows::ACreatureOfItsControllersDies, (1, 0)));
    splinterfright_the_other_player_owns_destroyed_counts_its_owners_graveyard: follows_what_it_counts((Counts::Splinterfright, Follows::ItDies, (1, 0)));
    sturmgeist_is_one_smaller_once_its_controller_has_cast_a_card_from_their_hand: follows_what_it_counts((Counts::Sturmgeist, Follows::ACreatureOfTheOtherPlayersDies, (0, 0)));
    sturmgeist_the_other_player_owns_counts_its_controllers_hand: follows_what_it_counts((Counts::Sturmgeist, Follows::ACreatureOfTheOtherPlayersDies, (1, 0)));
    sturmgeist_is_put_into_its_owners_graveyard_once_its_controller_has_cast_their_last_card: follows_what_it_counts((Counts::Sturmgeist, Follows::WithTheirLastCard, (0, 0)));
    sturmgeist_of_the_second_player_is_put_into_its_owners_graveyard_once_they_have_cast_their_last_card: follows_what_it_counts((Counts::Sturmgeist, Follows::WithTheirLastCard, (1, 1)));
    geist_honored_monk_is_one_smaller_for_a_creature_of_its_controllers_that_dies: follows_what_it_counts((Counts::GeistHonoredMonk, Follows::ACreatureOfItsControllersDies, (0, 0)));
    geist_honored_monk_of_the_second_player_is_one_smaller_for_a_creature_of_theirs_that_dies: follows_what_it_counts((Counts::GeistHonoredMonk, Follows::ACreatureOfItsControllersDies, (1, 1)));
    geist_honored_monk_is_no_smaller_for_a_creature_of_the_other_players_that_dies: follows_what_it_counts((Counts::GeistHonoredMonk, Follows::ACreatureOfTheOtherPlayersDies, (0, 0)));
    geist_honored_monk_the_other_player_owns_counts_its_controllers_creatures: follows_what_it_counts((Counts::GeistHonoredMonk, Follows::ACreatureOfItsControllersDies, (1, 0)));
    scourge_of_geier_reach_is_one_smaller_for_a_creature_of_the_other_players_that_dies: follows_what_it_counts((Counts::ScourgeOfGeierReach, Follows::ACreatureOfTheOtherPlayersDies, (0, 0)));
    scourge_of_geier_reach_of_the_second_player_is_one_smaller_for_a_creature_of_the_first_players_that_dies: follows_what_it_counts((Counts::ScourgeOfGeierReach, Follows::ACreatureOfTheOtherPlayersDies, (1, 1)));
    scourge_of_geier_reach_is_no_smaller_for_a_creature_of_its_controllers_that_dies: follows_what_it_counts((Counts::ScourgeOfGeierReach, Follows::ACreatureOfItsControllersDies, (0, 0)));
    scourge_of_geier_reach_the_other_player_owns_counts_the_creatures_of_its_controllers_opponent: follows_what_it_counts((Counts::ScourgeOfGeierReach, Follows::ACreatureOfTheOtherPlayersDies, (1, 0)));
}

/// An Aura and an Equipment whose text gives the creature it is on as
/// much as a number of cards in its controller's graveyard.
#[derive(Clone, Copy, PartialEq)]
enum Worn {
    /// "Enchanted creature gets +X/+X, where X is the number of creature
    /// cards in your graveyard."
    WreathOfGeists,
    /// "Equipped creature has first strike and gets +X/+0, where X is the
    /// number of instant and sorcery cards in your graveyard.", with
    /// "Equip {2}".
    RunechantersPike,
}

impl Worn {
    fn card(self) -> Box<dyn CardBehavior> {
        match self {
            Worn::WreathOfGeists => Box::new(WreathOfGeists),
            Worn::RunechantersPike => Box::new(RunechantersPike),
        }
    }

    /// The power and toughness its text gives for an X of `x`.
    fn gives(self, x: i32) -> (i32, i32) {
        match self {
            Worn::WreathOfGeists => (x, x),
            Worn::RunechantersPike => (x, 0),
        }
    }

    /// The keywords its text gives.
    fn keywords(self) -> &'static [Keyword] {
        match self {
            Worn::WreathOfGeists => &[],
            Worn::RunechantersPike => &[Keyword::FirstStrike],
        }
    }
}

/// `n` of the cards `which` counts in the graveyard of the player `whose`
/// names, and beside them what it does not count. Of Wreath of Geists,
/// creature cards: a sorcery card in the same graveyard and a creature
/// card in the other player's. Of Runechanter's Pike, an instant card and
/// then a sorcery card: a creature card in the same graveyard and an
/// instant card in the other player's.
fn the_cards_it_counts(state: &mut GameState, registry: &mut CardRegistry, which: Worn, whose: u8, n: usize) {
    match which {
        Worn::WreathOfGeists => {
            for _ in 0..n {
                in_the_graveyard(state, registry, A_CREATURE, whose);
            }
            in_the_graveyard(state, registry, A_SORCERY_CARD, whose);
            in_the_graveyard(state, registry, A_CREATURE, 1 - whose);
        }
        Worn::RunechantersPike => {
            for card in [AN_INSTANT_CARD, A_SORCERY_CARD].into_iter().take(n) {
                in_the_graveyard(state, registry, card, whose);
            }
            in_the_graveyard(state, registry, A_CREATURE, whose);
            in_the_graveyard(state, registry, AN_INSTANT_CARD, 1 - whose);
        }
    }
}

/// The creature `bearer`, a 2/6 that prints no keyword, has what `which`
/// gives it for an X of `x` and nothing more: the keywords of its text
/// and no other, and that much power and toughness, which the game
/// expected has for it too.
fn bears(state: &GameState, registry: &CardRegistry, expected: &mut Everything, which: Worn, bearer: ObjectId, x: i32) {
    for k in Keyword::ALL {
        assert!(state.has_keyword(bearer, k, registry) == which.keywords().contains(&k));
    }
    let (power, toughness) = which.gives(x);
    let seen = expected.of(bearer);
    (seen.power_now, seen.toughness_now) = (Some(2 + power), Some(6 + toughness));
    assert!(state.effective_power(bearer, registry) == Some(2 + power) && state.effective_toughness(bearer, registry) == Some(6 + toughness));
}

/// The Aura or the Equipment put on a 2/6 creature through the loop by
/// the player `by` names, in their own main phase, with `n` of the cards
/// its text counts in their graveyard and, beside them, what it does not
/// count ([`the_cards_it_counts`]). Wreath of Geists is cast at the
/// creature for the mana of its printed cost, and resolves (CR 303.4f);
/// Runechanter's Pike, on the battlefield under them, is equipped to it
/// by the ability the engine offers, for the {2} the Oracle prints
/// (702.6a). Either leaves the pool empty.
///
/// It is attached to the creature, which has the keywords its text gives
/// and no other, and as much power and toughness more as its text gives
/// for that number (613.4c): X is the cards of the kind it names in its
/// controller's graveyard, "your graveyard", and not the other player's,
/// nor cards of another kind. Where the Wreath is cast at the other
/// player's creature (`theirs`), X is still of its own controller's
/// graveyard, and not of the creature's controller's. A second creature
/// of its controller's is given nothing, and nothing else of the game
/// has changed.
fn is_put_on((which, n, theirs, by): (Worn, usize, bool, u8)) {
    let (mut registry, mut state, card) = board(which.card());
    let you = PlayerId(by);
    the_cards_it_counts(&mut state, &mut registry, which, by, n);
    let of = if theirs { 1 - by } else { by };
    let bearer = a_permanent(&mut state, &mut registry, Permanent::Stout, (of, of));
    a_permanent(&mut state, &mut registry, Permanent::Stout, (by, by));
    let mut expected;
    let worn = match which {
        Worn::WreathOfGeists => {
            let aura = a_spell(&mut state, &registry, card, Cast { by, flashback: false });
            expected = everything(&state, &registry);
            cast_and_resolve(&mut state, &registry, aura, vec![Target::Object(bearer)]);
            let printed = oracle::printed("Wreath of Geists");
            is_there_as_printed(&state, &registry, aura, printed, you);
            *expected.of(aura) = printed.on_the_battlefield(*expected.of(aura), 0);
            aura
        }
        Worn::RunechantersPike => {
            assert!(!theirs);
            let pike = state.create_card(card, you, Zone::Battlefield, &registry);
            state.active_player = you;
            state.step = Step::PrecombatMain;
            state.priority_player = Some(you);
            mana_for_symbols(&mut state, you, &[ManaSymbol::Generic(2)]);
            let equip = the_ability_at(&state, &registry, pike, bearer).expect("the engine offers the equip");
            expected = everything(&state, &registry);
            play(&mut state, &registry, &equip);
            assert!(state.stack.len() == 1 && state.priority_player == Some(you));
            all_pass(&mut state, &registry);
            std::mem::forget(equip);
            pike
        }
    };
    expected.of(worn).attached_to = Some(bearer);
    expected.players[usize::from(by)].mana = 0;
    bears(&state, &registry, &mut expected, which, bearer, i32::try_from(n).expect("a few"));
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    wreath_of_geists_gives_nothing_with_no_creature_card_in_its_controllers_graveyard: is_put_on((Worn::WreathOfGeists, 0, false, 0));
    wreath_of_geists_gives_two_and_two_for_two_creature_cards_in_its_controllers_graveyard: is_put_on((Worn::WreathOfGeists, 2, false, 0));
    wreath_of_geists_of_the_second_player_gives_two_and_two_for_two_creature_cards_in_their_graveyard: is_put_on((Worn::WreathOfGeists, 2, false, 1));
    wreath_of_geists_on_the_other_players_creature_counts_its_own_controllers_graveyard: is_put_on((Worn::WreathOfGeists, 2, true, 0));
    wreath_of_geists_gives_one_and_one_for_one_creature_card_in_its_controllers_graveyard: is_put_on((Worn::WreathOfGeists, 1, false, 0));
    runechanters_pike_gives_first_strike_and_no_power_with_no_instant_or_sorcery_card_in_its_controllers_graveyard: is_put_on((Worn::RunechantersPike, 0, false, 0));
    runechanters_pike_gives_first_strike_and_one_power_for_an_instant_card_in_its_controllers_graveyard: is_put_on((Worn::RunechantersPike, 1, false, 0));
    runechanters_pike_gives_first_strike_and_two_power_for_an_instant_and_a_sorcery_card_in_its_controllers_graveyard: is_put_on((Worn::RunechantersPike, 2, false, 0));
    runechanters_pike_of_the_second_player_gives_first_strike_and_two_power_for_an_instant_and_a_sorcery_card: is_put_on((Worn::RunechantersPike, 2, false, 1));
}

/// The Aura or the Equipment on a 2/6 creature of its controller's, the
/// player `by` names, with one of the cards its text counts in their
/// graveyard and, beside it, what it does not count
/// ([`the_cards_it_counts`]): the creature has what an X of one gives.
/// Its controller, who has another creature as the other player has,
/// casts Doom Blade at one of those in their main phase, and each player
/// passes. The whole game after each is what the row says, and X follows
/// the graveyard as it changes (613.4c; the rulings of 2011-09-22: "The
/// value of X is constantly updated as creature cards are put into or
/// removed from your graveyard." and "... as instant cards and sorcery
/// cards are put into or removed from your graveyard.").
///
/// Wreath of Geists gives one more each way once a creature card of its
/// controller's has come to their graveyard, and no more for one come to
/// the other player's; Doom Blade, an instant card, is not counted.
/// Runechanter's Pike gives no more while Doom Blade is on the stack, and
/// one more power once it has resolved and is in its caster's graveyard
/// (608.2n), whichever creature it destroyed: the creature card that
/// comes there with it is not counted.
fn what_is_worn_follows((which, how, by): (Worn, Follows, u8)) {
    let (mut registry, mut state, card) = board(which.card());
    let you = PlayerId(by);
    let worn = on_the_battlefield(&mut state, &registry, card, by);
    the_cards_it_counts(&mut state, &mut registry, which, by, 1);
    let bearer = a_permanent(&mut state, &mut registry, Permanent::Stout, (by, by));
    assert!(state.attach(worn, bearer));
    let yours = a_creature_of(&mut state, &mut registry, A_CREATURE, by);
    let theirs = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - by);
    let a_blade = registry.register(Box::new(DoomBlade));
    state.active_player = you;
    state.step = Step::PrecombatMain;
    state.priority_player = Some(you);
    let blade = holds(&mut state, &registry, a_blade, you);
    let victim = if how == Follows::ACreatureOfItsControllersDies { yours } else { theirs };
    // X with the spell resolved.
    let after = match (which, how) {
        (Worn::WreathOfGeists, Follows::ACreatureOfItsControllersDies) | (Worn::RunechantersPike, _) => 2,
        (Worn::WreathOfGeists, _) => 1,
    };
    let mut expected = everything(&state, &registry);
    bears(&state, &registry, &mut expected, which, bearer, 1);
    assert!(the_same(&everything(&state, &registry), &expected));

    casts(&mut state, &registry, blade, vec![Target::Object(victim)]);
    to_the_next_decision(&mut state, &registry);

    expected.of(blade).zone = Zone::Stack;
    expected.players[usize::from(by)].mana = 0;
    expected.stack = 1;
    bears(&state, &registry, &mut expected, which, bearer, 1);
    assert!(the_same(&everything(&state, &registry), &expected));

    all_pass(&mut state, &registry);

    expected.stack = 0;
    let its_owner = state.get_object(victim).expect("still an object").owner;
    expected.is_buried(victim, its_owner.0);
    expected.a_creature_died = true;
    expected.has_resolved(blade, Cast { by, flashback: false }, you);
    bears(&state, &registry, &mut expected, which, bearer, after);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    wreath_of_geists_gives_one_more_for_a_creature_of_its_controllers_that_dies: what_is_worn_follows((Worn::WreathOfGeists, Follows::ACreatureOfItsControllersDies, 0));
    wreath_of_geists_of_the_second_player_gives_one_more_for_a_creature_of_theirs_that_dies: what_is_worn_follows((Worn::WreathOfGeists, Follows::ACreatureOfItsControllersDies, 1));
    wreath_of_geists_gives_no_more_for_a_creature_of_the_other_players_that_dies: what_is_worn_follows((Worn::WreathOfGeists, Follows::ACreatureOfTheOtherPlayersDies, 0));
    runechanters_pike_gives_one_more_power_once_an_instant_its_controller_cast_has_resolved: what_is_worn_follows((Worn::RunechantersPike, Follows::ACreatureOfTheOtherPlayersDies, 0));
    runechanters_pike_of_the_second_player_gives_one_more_power_once_an_instant_they_cast_has_resolved: what_is_worn_follows((Worn::RunechantersPike, Follows::ACreatureOfTheOtherPlayersDies, 1));
    runechanters_pike_gives_one_more_power_for_the_instant_and_none_for_the_creature_card_it_buries: what_is_worn_follows((Worn::RunechantersPike, Follows::ACreatureOfItsControllersDies, 0));
}
