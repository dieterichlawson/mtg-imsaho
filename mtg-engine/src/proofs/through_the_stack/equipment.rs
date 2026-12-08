//! What an Equipment gives for what the creature it is on is, and the
//! Equipment whose equip costs a creature and no mana, by hand. Every row
//! activates the equip the engine offers through its own loop for the
//! cost the Oracle prints, or has the creature become something else
//! through the loop, and holds the whole game after to what the text
//! says. `scripts/kani/claims.tsv` has each row against the lines it is
//! of.

use super::abilities::{is_activated, the_top_resolves};
use super::steps::{nothing_has_triggered, on_the_battlefield};
use super::*;
use crate::cards::isd::{
    demonmail_hauberk::DemonmailHauberk, sharpened_pitchfork::SharpenedPitchfork, silver_inlaid_dagger::SilverInlaidDagger,
    tormented_pariah::TormentedPariah,
};

/// An Equipment whose text gives a Human more than it gives another
/// creature.
#[derive(Clone, Copy, PartialEq)]
enum Arms {
    /// "Equipped creature has first strike." "As long as equipped
    /// creature is a Human, it gets +1/+1." "Equip {1}"
    SharpenedPitchfork,
    /// "Equipped creature gets +2/+0." "As long as equipped creature is
    /// a Human, it gets an additional +1/+0." "Equip {2}"
    SilverInlaidDagger,
}

impl Arms {
    fn card(self) -> Box<dyn CardBehavior> {
        match self {
            Arms::SharpenedPitchfork => Box::new(SharpenedPitchfork),
            Arms::SilverInlaidDagger => Box::new(SilverInlaidDagger),
        }
    }

    /// Its equip cost, as the Oracle prints it.
    fn equip(self) -> &'static [ManaSymbol] {
        match self {
            Arms::SharpenedPitchfork => &[ManaSymbol::Generic(1)],
            Arms::SilverInlaidDagger => &[ManaSymbol::Generic(2)],
        }
    }

    /// The power and toughness its text gives the creature it is on, a
    /// Human or not.
    fn gives(self, a_human: bool) -> (i32, i32) {
        match (self, a_human) {
            (Arms::SharpenedPitchfork, true) => (1, 1),
            (Arms::SharpenedPitchfork, false) => (0, 0),
            (Arms::SilverInlaidDagger, true) => (3, 0),
            (Arms::SilverInlaidDagger, false) => (2, 0),
        }
    }

    /// The keywords its text gives the creature it is on.
    fn keywords(self) -> &'static [Keyword] {
        match self {
            Arms::SharpenedPitchfork => &[Keyword::FirstStrike],
            Arms::SilverInlaidDagger => &[],
        }
    }

    /// `face`, a creature's face as the Oracle prints it with no keyword
    /// of its own, with this on the creature: a Human if its type line
    /// says so.
    fn on(self, face: Printed) -> Printed {
        assert!(face.keywords.is_empty());
        let (power, toughness) = self.gives(face.subtypes.contains(&"Human"));
        Printed { power: face.power.map(|p| p + power), toughness: face.toughness.map(|t| t + toughness), keywords: self.keywords(), ..face }
    }
}

/// The Equipment on the battlefield under the player `by` names, in
/// their main phase with the stack empty and the mana of the equip cost
/// the Oracle prints in their pool. They have two 2/2 creatures of the
/// kind `what`, a Human or a Werewolf that is none, and the other player
/// has a Human. The equip the engine offers at the first is activated,
/// the pool is empty, and it resolves (CR 702.6a).
///
/// The Equipment is attached to that creature, which has the keywords
/// its text gives and no other, and the power and toughness its text
/// gives a creature of that kind (613.4c): Sharpened Pitchfork +1/+1 to
/// a Human and nothing to another; Silver-Inlaid Dagger +2/+0, and "an
/// additional +1/+0", +3/+0 in all, to a Human. The second creature and
/// the other player's Human are given nothing, and nothing else of the
/// game has changed.
fn arms((which, what, by): (Arms, Permanent, u8)) {
    let (mut registry, mut state, card) = board(which.card());
    let you = PlayerId(by);
    let arms = on_the_battlefield(&mut state, &registry, card, by);
    let bearer = a_permanent(&mut state, &mut registry, what, (by, by));
    a_permanent(&mut state, &mut registry, what, (by, by));
    a_permanent(&mut state, &mut registry, Permanent::Human, (1 - by, 1 - by));
    state.active_player = you;
    state.step = Step::PrecombatMain;
    state.priority_player = Some(you);
    mana_for_symbols(&mut state, you, which.equip());
    let equip = the_ability_at(&state, &registry, arms, bearer).expect("the engine offers the equip");
    let mut expected = everything(&state, &registry);

    is_activated(&mut state, &registry, &mut expected, arms, &equip);
    the_top_resolves(&mut state, &registry, &mut expected);

    expected.of(arms).attached_to = Some(bearer);
    let (power, toughness) = which.gives(what == Permanent::Human);
    let seen = expected.of(bearer);
    (seen.power_now, seen.toughness_now) = (Some(2 + power), Some(2 + toughness));
    for k in Keyword::ALL {
        assert!(state.has_keyword(bearer, k, &registry) == which.keywords().contains(&k));
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, equip));
}

through_the_stack! {
    sharpened_pitchfork_gives_a_human_one_and_one: arms((Arms::SharpenedPitchfork, Permanent::Human, 0));
    sharpened_pitchfork_of_the_second_player_gives_a_human_one_and_one: arms((Arms::SharpenedPitchfork, Permanent::Human, 1));
    sharpened_pitchfork_gives_a_werewolf_first_strike_and_no_more: arms((Arms::SharpenedPitchfork, Permanent::Werewolf, 0));
    silver_inlaid_dagger_gives_a_human_three_power: arms((Arms::SilverInlaidDagger, Permanent::Human, 0));
    silver_inlaid_dagger_of_the_second_player_gives_a_human_three_power: arms((Arms::SilverInlaidDagger, Permanent::Human, 1));
    silver_inlaid_dagger_gives_a_werewolf_two_power: arms((Arms::SilverInlaidDagger, Permanent::Werewolf, 0));
}

/// "As long as equipped creature is a Human": the Equipment on Tormented
/// Pariah, which the Oracle prints a Human Warrior Werewolf 3/2 whose
/// other face, Rampaging Werewolf, is a Werewolf 6/4 and no Human. The
/// creature is on the battlefield under the player `whose` names, its
/// back face up if `on_its_back`, at the second player's end step, in a
/// turn in which no spell was cast or, of the back face, the second
/// player cast two. It has what that face prints and what the Equipment
/// gives a creature of that face's types.
///
/// Each player passes, and the game comes to the first player's upkeep
/// with the face's ability on the stack and the creature as it was. Each
/// player passes again and it transforms (CR 701.27a): the same
/// permanent, the Equipment still on it (701.27c), with what its other
/// face prints and what the Equipment gives that face (611.3a: the
/// effect "applies at any given moment to whatever its text indicates").
/// Sharpened Pitchfork's +1/+1 ends with the Human and begins with it,
/// the first strike staying; Silver-Inlaid Dagger gives +3/+0 to the
/// Human and +2/+0 to the Werewolf. Nothing else of the game has changed
/// but the turn.
fn while_it_is_a_human((which, on_its_back, whose): (Arms, bool, u8)) {
    let (mut registry, mut state, card) = board(which.card());
    let arms = on_the_battlefield(&mut state, &registry, card, whose);
    let a_pariah = registry.register(Box::new(TormentedPariah));
    let pariah = on_the_battlefield(&mut state, &registry, a_pariah, whose);
    state.get_object_mut(pariah).expect("just created").is_transformed = on_its_back;
    assert!(state.attach(arms, pariah));
    if on_its_back {
        state.num_spells_cast_this_turn.insert(PlayerId(1), 2);
    }
    state.is_first_turn = false;
    state.active_player = PlayerId(1);
    state.step = Step::EndStep;
    state.priority_player = Some(PlayerId(1));
    let (human, werewolf) = (which.on(oracle::printed("Tormented Pariah")), which.on(oracle::printed("Rampaging Werewolf")));
    let (before, after) = if on_its_back { (werewolf, human) } else { (human, werewolf) };
    has_what_is_printed(&state, &registry, pariah, before);
    let mut expected = everything(&state, &registry);

    play(&mut state, &registry, &Action::PassPriority);
    play(&mut state, &registry, &Action::PassPriority);
    assert!(state.step == Step::Cleanup);
    to_the_next_decision(&mut state, &registry);
    assert!(state.step == Step::Upkeep && state.active_player == PlayerId(0) && state.stack.len() == 1);
    has_what_is_printed(&state, &registry, pariah, before);
    all_pass(&mut state, &registry);

    has_what_is_printed(&state, &registry, pariah, after);
    expected.turn += 1;
    expected.active = PlayerId(0);
    expected.step = Step::Upkeep;
    let seen = expected.of(pariah);
    seen.transformed = !on_its_back;
    (seen.power_now, seen.toughness_now) = (after.power, after.toughness);
    expected.priority = Some(PlayerId(0));
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    sharpened_pitchfork_gives_no_more_once_the_human_it_is_on_has_transformed: while_it_is_a_human((Arms::SharpenedPitchfork, false, 0));
    sharpened_pitchfork_of_the_second_player_gives_no_more_once_the_human_it_is_on_has_transformed: while_it_is_a_human((Arms::SharpenedPitchfork, false, 1));
    sharpened_pitchfork_gives_one_and_one_once_the_werewolf_it_is_on_is_a_human_again: while_it_is_a_human((Arms::SharpenedPitchfork, true, 0));
    silver_inlaid_dagger_gives_two_power_once_the_human_it_is_on_has_transformed: while_it_is_a_human((Arms::SilverInlaidDagger, false, 0));
    silver_inlaid_dagger_of_the_second_player_gives_two_power_once_the_human_it_is_on_has_transformed: while_it_is_a_human((Arms::SilverInlaidDagger, false, 1));
    silver_inlaid_dagger_gives_three_power_once_the_werewolf_it_is_on_is_a_human_again: while_it_is_a_human((Arms::SilverInlaidDagger, true, 0));
}

/// How a row's Demonmail Hauberk is equipped, or is not.
#[derive(Clone, Copy, PartialEq)]
enum Mail {
    /// At one creature of its controller's, another of theirs
    /// sacrificed.
    ForAnotherCreature,
    /// At a creature, that creature sacrificed.
    ForTheCreatureItIsAimedAt,
    /// Equipped for another creature, and then at a third, the creature
    /// it is on sacrificed.
    MovedForTheCreatureItIsOn,
    NotToTheOtherPlayersCreature,
    NotForTheOtherPlayersCreature,
    NotForAnArtifact,
    NotForNothing,
    NotInTheOtherPlayersTurn,
    NotInItsControllersUpkeep,
}

/// The equip of `hauberk` the engine offers the player it is asking at
/// `at` with `paid` to be sacrificed for it, if it offers exactly one
/// such.
fn the_equip_for(state: &GameState, registry: &CardRegistry, hauberk: ObjectId, at: ObjectId, paid: ObjectId) -> Option<Action> {
    let legal = crate::engine::legal_actions(state, registry);
    let (mut found, mut offered) = (None, 0);
    for action in &legal.actions {
        if let Action::ActivateAbility { object_id, targets, sacrifice, .. } = action {
            if *object_id == hauberk && targets.len() == 1 && targets[0] == Target::Object(at) && *sacrifice == Some(paid) {
                offered += 1;
                found = Some(action.clone());
            }
        }
    }
    std::mem::forget(legal);
    assert!(offered <= 1);
    found
}

/// The engine offers the equip of `hauberk` once at each of `mine` with
/// each of `mine` to be sacrificed for it, and offers no other ability
/// of it.
fn is_offered_at_each_for_each<const N: usize>(state: &GameState, registry: &CardRegistry, hauberk: ObjectId, mine: [ObjectId; N]) {
    let legal = crate::engine::legal_actions(state, registry);
    let (mut offered, mut others) = ([[0usize; N]; N], 0);
    for action in &legal.actions {
        if let Action::ActivateAbility { object_id, targets, sacrifice, .. } = action {
            if *object_id == hauberk {
                let at = mine.iter().position(|c| targets.len() == 1 && targets[0] == Target::Object(*c));
                let paid = mine.iter().position(|c| *sacrifice == Some(*c));
                match (at, paid) {
                    (Some(at), Some(paid)) => offered[at][paid] += 1,
                    _ => others += 1,
                }
            }
        }
    }
    std::mem::forget(legal);
    assert!(others == 0 && offered == [[1; N]; N]);
}

/// Demonmail Hauberk, "Equipped creature gets +4/+2." and
/// "Equip—Sacrifice a creature.", on the battlefield under the player
/// `whose` names, in their main phase with the stack empty and no mana
/// in their pool. They have three 2/2 creatures and an artifact, and the
/// other player has a creature.
///
/// The engine offers them the equip at each creature of theirs with each
/// creature of theirs to be sacrificed for it, the creature it is aimed
/// at among them, nine in all, and no other (CR 702.6a: "target creature
/// you control"; 701.21a: a player can't sacrifice "a permanent they
/// don't control").
///
/// Activated at the first for the second, the second is in its owner's
/// graveyard as the cost is paid (601.2h, by 602.2b) and the ability is
/// on the stack; no mana was asked for. Resolved, the Hauberk is on the
/// first, a 6/4 (613.4c), and nothing else of the game has changed.
/// Activated then at the third for the first, the creature it is on
/// (ruling of 2011-09-22: "You can sacrifice the creature Demonmail
/// Hauberk is equipping in order to equip it to another creature."), the
/// first is in the graveyard, and the Hauberk is on nothing once
/// state-based actions are checked (704.5n); resolved, it is on the
/// third, a 6/4.
///
/// Activated at the first for the first itself, the creature is
/// sacrificed and the ability, its one target gone, is removed from the
/// stack and does nothing (608.2b): the Hauberk is on nothing.
///
/// The equip is not played, and the whole game is as it was: aimed at
/// the other player's creature; for the other player's creature, for an
/// artifact, or for nothing; in the other player's turn; or in its
/// controller's upkeep (702.6a: "Activate only as a sorcery").
fn demonmail_hauberk((how, whose): (Mail, u8)) {
    let (mut registry, mut state, card) = board(Box::new(DemonmailHauberk));
    let you = PlayerId(whose);
    let hauberk = on_the_battlefield(&mut state, &registry, card, whose);
    let first = a_permanent(&mut state, &mut registry, Permanent::Creature, (whose, whose));
    let second = a_permanent(&mut state, &mut registry, Permanent::Creature, (whose, whose));
    let third = a_permanent(&mut state, &mut registry, Permanent::Creature, (whose, whose));
    let artifact = a_permanent(&mut state, &mut registry, Permanent::Artifact, (whose, whose));
    let theirs = a_permanent(&mut state, &mut registry, Permanent::Creature, (1 - whose, 1 - whose));
    state.active_player = you;
    state.step = Step::PrecombatMain;
    state.priority_player = Some(you);
    is_offered_at_each_for_each(&state, &registry, hauberk, [first, second, third]);
    let equip = the_equip_for(&state, &registry, hauberk, first, second).expect("offered");
    let mut expected = everything(&state, &registry);

    match how {
        Mail::ForAnotherCreature | Mail::MovedForTheCreatureItIsOn => {
            expected.is_buried(second, whose);
            expected.a_creature_died = true;
            is_activated(&mut state, &registry, &mut expected, hauberk, &equip);
            the_top_resolves(&mut state, &registry, &mut expected);
            expected.of(hauberk).attached_to = Some(first);
            let seen = expected.of(first);
            (seen.power_now, seen.toughness_now) = (Some(6), Some(4));
            nothing_has_triggered(&state, &registry, &expected);
            if how == Mail::MovedForTheCreatureItIsOn {
                is_offered_at_each_for_each(&state, &registry, hauberk, [first, third]);
                let again = the_equip_for(&state, &registry, hauberk, third, first).expect("offered");
                expected.is_buried(first, whose);
                is_activated(&mut state, &registry, &mut expected, hauberk, &again);
                // It is off the creature that has left the battlefield
                // by the time a player has priority (704.5n).
                to_the_next_decision(&mut state, &registry);
                expected.of(hauberk).attached_to = None;
                assert!(the_same(&everything(&state, &registry), &expected));
                the_top_resolves(&mut state, &registry, &mut expected);
                expected.of(hauberk).attached_to = Some(third);
                let seen = expected.of(third);
                (seen.power_now, seen.toughness_now) = (Some(6), Some(4));
                nothing_has_triggered(&state, &registry, &expected);
                std::mem::forget(again);
            }
        }
        Mail::ForTheCreatureItIsAimedAt => {
            let at_itself = the_equip_for(&state, &registry, hauberk, first, first).expect("offered");
            expected.is_buried(first, whose);
            expected.a_creature_died = true;
            is_activated(&mut state, &registry, &mut expected, hauberk, &at_itself);
            the_top_resolves(&mut state, &registry, &mut expected);
            nothing_has_triggered(&state, &registry, &expected);
            std::mem::forget(at_itself);
        }
        _ => {
            let Action::ActivateAbility { object_id, ability_index, tap_plan, x_value, source_card_id, .. } = equip.clone() else { panic!("an ability") };
            let forged = |at: ObjectId, paid: Option<ObjectId>| Action::ActivateAbility {
                object_id, ability_index, targets: vec![Target::Object(at)], tap_plan: tap_plan.clone(), sacrifice: paid, x_value, source_card_id,
            };
            let action = match how {
                Mail::NotToTheOtherPlayersCreature => forged(theirs, Some(second)),
                Mail::NotForTheOtherPlayersCreature => forged(first, Some(theirs)),
                Mail::NotForAnArtifact => forged(first, Some(artifact)),
                Mail::NotForNothing => forged(first, None),
                Mail::NotInTheOtherPlayersTurn => {
                    state.active_player = PlayerId(1 - whose);
                    equip.clone()
                }
                _ => {
                    state.step = Step::Upkeep;
                    equip.clone()
                }
            };
            let before = everything(&state, &registry);
            play(&mut state, &registry, &action);
            assert!(state.stack.is_empty() && state.awaiting_action.is_none());
            assert!(the_same(&everything(&state, &registry), &before));
            std::mem::forget((action, tap_plan));
        }
    }
    std::mem::forget((registry, state, equip));
}

through_the_stack! {
    demonmail_hauberk_is_equipped_for_a_creature_sacrificed_and_gives_four_and_two: demonmail_hauberk((Mail::ForAnotherCreature, 0));
    demonmail_hauberk_of_the_second_player_is_equipped_for_a_creature_sacrificed_and_gives_four_and_two: demonmail_hauberk((Mail::ForAnotherCreature, 1));
    demonmail_hauberk_aimed_at_the_creature_sacrificed_for_it_is_put_on_nothing: demonmail_hauberk((Mail::ForTheCreatureItIsAimedAt, 0));
    demonmail_hauberk_is_moved_for_the_creature_it_is_on_sacrificed: demonmail_hauberk((Mail::MovedForTheCreatureItIsOn, 0));
    demonmail_hauberk_of_the_second_player_is_moved_for_the_creature_it_is_on_sacrificed: demonmail_hauberk((Mail::MovedForTheCreatureItIsOn, 1));
    demonmail_hauberk_is_not_aimed_at_the_other_players_creature: demonmail_hauberk((Mail::NotToTheOtherPlayersCreature, 0));
    demonmail_hauberk_is_not_equipped_for_the_other_players_creature_sacrificed: demonmail_hauberk((Mail::NotForTheOtherPlayersCreature, 0));
    demonmail_hauberk_is_not_equipped_for_an_artifact_sacrificed: demonmail_hauberk((Mail::NotForAnArtifact, 0));
    demonmail_hauberk_is_not_equipped_for_nothing_sacrificed: demonmail_hauberk((Mail::NotForNothing, 0));
    demonmail_hauberk_is_equipped_only_in_its_controllers_turn: demonmail_hauberk((Mail::NotInTheOtherPlayersTurn, 0));
    demonmail_hauberk_is_equipped_only_in_a_main_phase: demonmail_hauberk((Mail::NotInItsControllersUpkeep, 0));
}
