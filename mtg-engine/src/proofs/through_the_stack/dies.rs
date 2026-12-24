//! What a card's text has happen when a creature dies, by hand: "When
//! this creature dies, ..." and "Whenever another creature dies, ...".
//! No row here puts a creature into a graveyard or a trigger on the
//! stack: lethal damage is marked on the creature and the engine, in
//! what it checks before a player would receive priority, destroys it
//! for that, finds what triggers and asks what it asks ([`dies`]).
//! `scripts/kani/claims.tsv` has each row against the lines it is of.

use super::enters::{in_the_main_phase_of, its_trigger_is_aimed, its_trigger_is_on_the_stack, its_trigger_resolves, A_CREATURE, A_HUMAN};
use super::rules::{at_the_beginning_of_combat, attacks_with, blocks_with, the_step_ends};
use super::steps::{answers_whether, is_asked_whether, its_trigger_resolves_as_far_as_it_asks, its_trigger_waits, nothing_has_triggered};
use super::steps::{on_the_battlefield, the_upkeep_begins};
use super::*;
use crate::actions::ResolvedChoice;
use crate::cards::isd::{abattoir_ghoul::AbattoirGhoul, bitterheart_witch::BitterheartWitch, curse_of_the_bloody_tome::CurseOfTheBloodyTome};
use crate::cards::isd::{gutter_grime::GutterGrime, moldgraf_monstrosity::MoldgrafMonstrosity, murder_of_crows::MurderOfCrows};
use crate::cards::isd::{doomed_traveler::DoomedTraveler, elder_cathar::ElderCathar, falkenrath_noble::FalkenrathNoble};
use crate::cards::isd::{galvanic_juggernaut::GalvanicJuggernaut, lumberknot::Lumberknot, mausoleum_guard::MausoleumGuard};
use crate::cards::isd::{pitchburn_devils::PitchburnDevils, rage_thrower::RageThrower, selhoff_occultist::SelhoffOccultist};
use crate::cards::isd::{thraben_sentry::ThrabenSentry, unruly_mob::UnrulyMob, village_cannibals::VillageCannibals};
use crate::state::{AwaitingAction, PendingEffect, ResolutionChoiceKind};

/// The creature that dies in a row.
#[derive(Clone, Copy, PartialEq)]
enum Dies {
    /// The card the row is of.
    Itself,
    /// Another creature its controller controls, of this plain card.
    Yours(Plain),
    /// A creature the other player controls, of this plain card.
    Theirs(Plain),
    /// A 1/1 creature token its controller controls.
    YourToken,
}

/// The creature of a row that is to die, on the battlefield beside
/// `card`, whose controller the player `whose` names.
fn the_one_to_die(state: &mut GameState, registry: &mut CardRegistry, card: ObjectId, whose: u8, dies: Dies) -> ObjectId {
    match dies {
        Dies::Itself => card,
        Dies::Yours(plain) => a_card_of(state, registry, plain, whose, Zone::Battlefield),
        Dies::Theirs(plain) => a_card_of(state, registry, plain, 1 - whose, Zone::Battlefield),
        Dies::YourToken => {
            let made = state.create_token("Plain Token", PlayerId(whose), 1, 1, Vec::new(), vec![CardType::Creature], Vec::new(), registry);
            let id = made[0];
            std::mem::forget(made);
            id
        }
    }
}

/// Damage equal to its toughness is marked on the creature `id`, the
/// one thing a row here does to the game itself, and the engine comes
/// to its next decision: checking the state of the game before a
/// player would receive priority (CR 117.5), it destroys the creature
/// for its lethal damage (704.5g). The creature is in its owner's
/// graveyard, which is to have died (700.4), or, a token, has ceased
/// to exist there (111.7); and a creature has died this turn.
/// `expected` is changed to that.
pub(super) fn dies(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, id: ObjectId) {
    let toughness = state.effective_toughness(id, registry).expect("a creature");
    let o = state.get_object_mut(id).expect("an object");
    let (owner, token) = (o.owner, o.is_token);
    o.damage_marked = u32::try_from(toughness).expect("a toughness above 0");
    assert!(state.creature_died_this_turn == expected.a_creature_died);
    to_the_next_decision(state, registry);
    assert!(state.creature_died_this_turn);
    expected.a_creature_died = true;
    if token {
        assert!(state.get_object(id).is_none());
        expected.objects[usize::try_from(id.0).expect("a small id")] = None;
    } else {
        assert!(state.get_object(id).expect("still an object").zone == Zone::Graveyard);
        expected.is_buried(id, owner.0);
    }
}

/// The `n` permanents made after the object `last` are new creature
/// tokens under the player `whose` names, each a `size` of that colour
/// and subtype with exactly those keywords (CR 111.1, 111.2), a creature
/// and of no other card type, and not legendary (111.3); and no other
/// object was made. `expected` is changed to that.
pub(super) fn are_new_tokens(
    state: &GameState, registry: &CardRegistry, expected: &mut Everything,
    (last, n, whose): (ObjectId, u64, u8), size: (i32, i32), colour: Color, subtype: &str, keywords: &[Keyword],
) {
    for k in 1..=n {
        let id = ObjectId(last.0 + k);
        expected.is_a_new_token(id, whose, size);
        let t = state.get_object(id).expect("made");
        assert!(t.is_token && state.is_creature(id, registry) && !state.is_legendary(id, registry));
        for other in [CardType::Land, CardType::Enchantment, CardType::Artifact, CardType::Planeswalker] {
            assert!(!state.has_card_type(id, other, registry));
        }
        assert!(t.colors == [colour] && t.subtypes.len() == 1 && t.subtypes[0] == subtype);
        for keyword in Keyword::ALL {
            assert!(state.has_keyword(id, keyword, registry) == keywords.contains(&keyword));
        }
    }
    assert!(state.get_object(ObjectId(last.0 + n + 1)).is_none());
}

/// A card that says "When this creature dies, create" so many "1/1
/// white Spirit creature token(s) with flying.", on the battlefield
/// under the player `whose` names in the first player's main phase,
/// beside another creature of theirs and one of the other player's.
/// The creature `dies` names dies.
///
/// When it is the card itself, its ability has triggered and is on the
/// stack with no target, the card in its owner's graveyard (CR
/// 603.10a: it looks back to the battlefield it left); each player
/// passes and it resolves: that many new permanents, each a token, a
/// 1/1 white Spirit creature with flying under the player who
/// controlled the card, and no other. When it is another creature,
/// nothing triggers. Nothing else of the game has changed.
fn makes_spirits_when_it_dies((card, n, dies_here, whose): (Box<dyn CardBehavior>, u64, Dies, u8)) {
    let (mut registry, mut state, card) = board(card);
    let creature = on_the_battlefield(&mut state, &registry, card, whose);
    let yours = a_permanent(&mut state, &mut registry, Permanent::Creature, (whose, whose));
    let last = a_permanent(&mut state, &mut registry, Permanent::Creature, (1 - whose, 1 - whose));
    let dying = match dies_here {
        Dies::Itself => creature,
        Dies::Yours(_) | Dies::YourToken => yours,
        Dies::Theirs(_) => last,
    };
    in_the_main_phase_of(&mut state, 0);
    let mut expected = everything(&state, &registry);

    dies(&mut state, &registry, &mut expected, dying);

    if dies_here == Dies::Itself {
        its_trigger_waits(&state, &registry, creature, &mut expected);
        its_trigger_resolves(&mut state, &registry, creature, None);
        are_new_tokens(&state, &registry, &mut expected, (last, n, whose), (1, 1), Color::White, "Spirit", &[Keyword::Flying]);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    doomed_traveler_of_the_first_player_leaves_a_spirit_when_it_dies: makes_spirits_when_it_dies((Box::new(DoomedTraveler), 1, Dies::Itself, 0));
    doomed_traveler_of_the_second_player_leaves_a_spirit_when_it_dies: makes_spirits_when_it_dies((Box::new(DoomedTraveler), 1, Dies::Itself, 1));
    doomed_traveler_leaves_nothing_when_another_creature_dies: makes_spirits_when_it_dies((Box::new(DoomedTraveler), 1, Dies::Yours(A_CREATURE), 0));
    mausoleum_guard_of_the_first_player_leaves_two_spirits_when_it_dies: makes_spirits_when_it_dies((Box::new(MausoleumGuard), 2, Dies::Itself, 0));
    mausoleum_guard_of_the_second_player_leaves_two_spirits_when_it_dies: makes_spirits_when_it_dies((Box::new(MausoleumGuard), 2, Dies::Itself, 1));
    mausoleum_guard_leaves_nothing_when_another_creature_dies: makes_spirits_when_it_dies((Box::new(MausoleumGuard), 2, Dies::Theirs(A_CREATURE), 0));
}

const YOURS: bool = true;
const THEIRS: bool = false;

/// Elder Cathar, "When this creature dies, put a +1/+1 counter on
/// target creature you control. If that creature is a Human, put two
/// +1/+1 counters on it instead.", on the battlefield under the player
/// `whose` names in the first player's main phase, beside each 2/2
/// creature of `beside`: its card, and whether it is its controller's
/// (`YOURS`) or the other player's. Elder Cathar dies.
///
/// With no creature of its controller's left, the ability has no legal
/// target and is not put on the stack (CR 603.3d); with one, it is on
/// the stack aimed at that creature, nothing asked; with two, the
/// engine asks its controller which of their two, the other player's
/// creature not among them, and is answered the one `at` names. Each
/// player passes and it resolves: that creature has one +1/+1 counter,
/// or two if it is a Human, and is that much larger (122.1a, 613.4c).
/// Nothing else of the game has changed.
fn elder_cathar((beside, at, whose): (&'static [(Plain, bool)], Option<usize>, u8)) {
    let (mut registry, mut state, card) = board(Box::new(ElderCathar));
    let cathar = on_the_battlefield(&mut state, &registry, card, whose);
    let (mut there, mut legal, mut n) = ([cathar; 3], [cathar; 3], 0);
    for (i, (plain, yours)) in beside.iter().enumerate() {
        there[i] = a_card_of(&mut state, &mut registry, *plain, if *yours { whose } else { 1 - whose }, Zone::Battlefield);
        if *yours {
            legal[n] = there[i];
            n += 1;
        }
    }
    in_the_main_phase_of(&mut state, 0);
    let mut expected = everything(&state, &registry);

    dies(&mut state, &registry, &mut expected, cathar);

    let Some(at) = at else {
        assert!(n == 0);
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    };
    let target = there[at];
    assert!(legal[..n].contains(&target));
    if n > 1 {
        expected.asked = true;
        assert!(the_same(&everything(&state, &registry), &expected));
        expected.asked = false;
        its_trigger_is_aimed(&mut state, &registry, cathar, &legal[..n], &[], Target::Object(target));
    }
    its_trigger_is_on_the_stack(&state, cathar, Some(Target::Object(target)));
    expected.stack = 1;
    assert!(the_same(&everything(&state, &registry), &expected));
    expected.stack = 0;

    its_trigger_resolves(&mut state, &registry, cathar, None);

    let counters: u8 = if beside[at].0.subtypes.contains(&"Human") { 2 } else { 1 };
    let seen = expected.of(target);
    seen.counters += u32::from(counters);
    seen.power_now = seen.power_now.map(|p| p + i32::from(counters));
    seen.toughness_now = seen.toughness_now.map(|t| t + i32::from(counters));
    assert!(state.get_object(target).expect("still an object").counters.get(&crate::types::CounterType::PlusOnePlusOne).copied() == Some(u32::from(counters)));
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    elder_cathar_puts_a_counter_on_its_controllers_one_creature: elder_cathar((&[(A_CREATURE, YOURS), (A_CREATURE, THEIRS)], Some(0), 0));
    elder_cathar_puts_two_counters_on_its_controllers_one_human: elder_cathar((&[(A_HUMAN, YOURS), (A_HUMAN, THEIRS)], Some(0), 0));
    elder_cathar_of_the_second_player_puts_two_counters_on_their_human: elder_cathar((&[(A_HUMAN, YOURS), (A_CREATURE, THEIRS)], Some(0), 1));
    elder_cathar_puts_a_counter_on_the_creature_chosen_of_two: elder_cathar((&[(A_CREATURE, YOURS), (A_HUMAN, YOURS), (A_CREATURE, THEIRS)], Some(0), 0));
    elder_cathar_puts_two_counters_on_the_human_chosen_of_two: elder_cathar((&[(A_CREATURE, YOURS), (A_HUMAN, YOURS), (A_CREATURE, THEIRS)], Some(1), 0));
    elder_cathar_with_no_creature_of_its_controllers_left_does_not_trigger: elder_cathar((&[(A_HUMAN, THEIRS)], None, 0));
}

/// What a trigger aimed at a player does.
#[derive(Clone, Copy, PartialEq)]
enum ToAPlayer {
    /// "target player loses 1 life and you gain 1 life."
    Drains,
    /// "target player mills a card."
    Mills,
}

/// A card that says "Whenever this creature or another creature dies,
/// target player" does so much, on the battlefield under the player
/// `whose` names in the first player's main phase, each player with a
/// library of two cards. The creature `dies` names dies: the card, a
/// creature of its controller's or one of the other player's.
///
/// For each of them the ability triggers. The engine asks the card's
/// controller which player, offering the two players and nothing else,
/// and is answered the player `at` names; the ability is on the stack
/// aimed at them; each player passes and it resolves. For Falkenrath
/// Noble that player has a life less and its controller a life more
/// (CR 119.3), which leaves a controller who named themself where they
/// were. For Selhoff Occultist the top card of that player's library
/// is in their graveyard (701.17a). Nothing else of the game has
/// changed.
fn when_a_creature_dies_a_player((card, does, dies_here, at, whose): (Box<dyn CardBehavior>, ToAPlayer, Dies, u8, u8)) {
    let (mut registry, mut state, card) = board(card);
    let creature = on_the_battlefield(&mut state, &registry, card, whose);
    let dying = the_one_to_die(&mut state, &mut registry, creature, whose, dies_here);
    a_library(&mut state, &mut registry, 0, 2);
    a_library(&mut state, &mut registry, 1, 2);
    in_the_main_phase_of(&mut state, 0);
    let mut expected = everything(&state, &registry);

    dies(&mut state, &registry, &mut expected, dying);

    expected.asked = true;
    assert!(the_same(&everything(&state, &registry), &expected));
    expected.asked = false;
    its_trigger_is_aimed(&mut state, &registry, creature, &[], &[PlayerId(0), PlayerId(1)], Target::Player(PlayerId(at)));
    its_trigger_is_on_the_stack(&state, creature, Some(Target::Player(PlayerId(at))));
    expected.stack = 1;
    assert!(the_same(&everything(&state, &registry), &expected));
    expected.stack = 0;

    its_trigger_resolves(&mut state, &registry, creature, None);

    match does {
        ToAPlayer::Drains => {
            expected.players[usize::from(at)].life -= 1;
            expected.players[usize::from(whose)].life += 1;
        }
        ToAPlayer::Mills => expected.takes_the_top_card(at, Zone::Graveyard),
    }
    nothing_has_triggered(&state, &registry, &expected);
    assert!(!state.players[0].lost && !state.players[1].lost);
    std::mem::forget((registry, state));
}

through_the_stack! {
    falkenrath_noble_drains_the_other_player_when_it_dies: when_a_creature_dies_a_player((Box::new(FalkenrathNoble), ToAPlayer::Drains, Dies::Itself, 1, 0));
    falkenrath_noble_of_the_second_player_drains_the_first_when_it_dies: when_a_creature_dies_a_player((Box::new(FalkenrathNoble), ToAPlayer::Drains, Dies::Itself, 0, 1));
    falkenrath_noble_drains_the_other_player_when_another_creature_of_its_controllers_dies: when_a_creature_dies_a_player((Box::new(FalkenrathNoble), ToAPlayer::Drains, Dies::Yours(A_CREATURE), 1, 0));
    falkenrath_noble_drains_the_other_player_when_a_creature_of_theirs_dies: when_a_creature_dies_a_player((Box::new(FalkenrathNoble), ToAPlayer::Drains, Dies::Theirs(A_CREATURE), 1, 0));
    falkenrath_noble_aimed_at_its_controller_leaves_their_life_as_it_was: when_a_creature_dies_a_player((Box::new(FalkenrathNoble), ToAPlayer::Drains, Dies::Theirs(A_CREATURE), 0, 0));
    selhoff_occultist_has_the_other_player_mill_a_card_when_it_dies: when_a_creature_dies_a_player((Box::new(SelhoffOccultist), ToAPlayer::Mills, Dies::Itself, 1, 0));
    selhoff_occultist_of_the_second_player_has_the_first_mill_a_card_when_it_dies: when_a_creature_dies_a_player((Box::new(SelhoffOccultist), ToAPlayer::Mills, Dies::Itself, 0, 1));
    selhoff_occultist_has_the_other_player_mill_a_card_when_another_creature_of_its_controllers_dies: when_a_creature_dies_a_player((Box::new(SelhoffOccultist), ToAPlayer::Mills, Dies::Yours(A_CREATURE), 1, 0));
    selhoff_occultist_has_its_controller_mill_a_card_when_a_creature_of_the_other_players_dies: when_a_creature_dies_a_player((Box::new(SelhoffOccultist), ToAPlayer::Mills, Dies::Theirs(A_CREATURE), 0, 0));
}

/// What a trigger that deals damage is aimed at.
#[derive(Clone, Copy, PartialEq)]
enum Aimed {
    ThePlayer(u8),
    /// The other player's planeswalker, with three loyalty counters.
    TheirPlaneswalker,
    /// The other player's 2/6 creature.
    TheirCreature,
}

/// A card whose text has it deal damage when a creature dies, on the
/// battlefield under the player `whose` names in the first player's
/// main phase; the other player controls a planeswalker with three
/// loyalty counters and a 2/6 creature. The creature `dies` names
/// dies. `any_target` says which the text is:
///
/// - Pitchburn Devils, "When this creature dies, it deals 3 damage to
///   any target.": it triggers for its own death and no other, and
///   the engine offers the two players, the planeswalker and the 2/6.
/// - Rage Thrower, "Whenever another creature dies, this creature
///   deals 2 damage to target player or planeswalker.": it triggers
///   for another creature's death and not its own, and the engine
///   offers the two players and the planeswalker, no creature.
///
/// The engine asks the card's controller which and is answered `at`;
/// the ability is on the stack aimed at that; each player passes and
/// it resolves. A player has that much life less (CR 120.3a); the 2/6
/// has that much damage marked (120.3e); the planeswalker has that
/// many loyalty counters fewer (120.3c), and with none left is put
/// into its owner's graveyard (704.5i). Where the text does not
/// trigger for that death, nothing is on the stack. Nothing else of
/// the game has changed.
fn deals_damage_when_a_creature_dies((card, amount, any_target, dies_here, at, whose): (Box<dyn CardBehavior>, u32, bool, Dies, Option<Aimed>, u8)) {
    let (mut registry, mut state, card) = board(card);
    let creature = on_the_battlefield(&mut state, &registry, card, whose);
    let planeswalker = a_permanent(&mut state, &mut registry, Permanent::Planeswalker, (1 - whose, 1 - whose));
    let stout = a_permanent(&mut state, &mut registry, Permanent::Stout, (1 - whose, 1 - whose));
    let dying = the_one_to_die(&mut state, &mut registry, creature, whose, dies_here);
    in_the_main_phase_of(&mut state, 0);
    let mut expected = everything(&state, &registry);

    dies(&mut state, &registry, &mut expected, dying);

    let Some(at) = at else {
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    };
    let target = match at {
        Aimed::ThePlayer(player) => Target::Player(PlayerId(player)),
        Aimed::TheirPlaneswalker => Target::Object(planeswalker),
        Aimed::TheirCreature => Target::Object(stout),
    };
    expected.asked = true;
    assert!(the_same(&everything(&state, &registry), &expected));
    expected.asked = false;
    let objects = [planeswalker, stout];
    its_trigger_is_aimed(&mut state, &registry, creature, if any_target { &objects[..] } else { &objects[..1] }, &[PlayerId(0), PlayerId(1)], target.clone());
    its_trigger_is_on_the_stack(&state, creature, Some(target));
    expected.stack = 1;
    assert!(the_same(&everything(&state, &registry), &expected));
    expected.stack = 0;

    its_trigger_resolves(&mut state, &registry, creature, None);

    match at {
        Aimed::ThePlayer(player) => expected.players[usize::from(player)].life -= i32::try_from(amount).expect("a little"),
        Aimed::TheirCreature => expected.of(stout).damage += amount,
        Aimed::TheirPlaneswalker if amount >= 3 => expected.is_buried(planeswalker, 1 - whose),
        Aimed::TheirPlaneswalker => expected.of(planeswalker).counters -= amount,
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    pitchburn_devils_deals_three_damage_to_the_other_player_when_it_dies: deals_damage_when_a_creature_dies((Box::new(PitchburnDevils), 3, true, Dies::Itself, Some(Aimed::ThePlayer(1)), 0));
    pitchburn_devils_of_the_second_player_deals_three_damage_to_the_first_when_it_dies: deals_damage_when_a_creature_dies((Box::new(PitchburnDevils), 3, true, Dies::Itself, Some(Aimed::ThePlayer(0)), 1));
    pitchburn_devils_deals_three_damage_to_its_controller_when_they_say_so: deals_damage_when_a_creature_dies((Box::new(PitchburnDevils), 3, true, Dies::Itself, Some(Aimed::ThePlayer(0)), 0));
    pitchburn_devils_deals_three_damage_to_a_creature_when_it_dies: deals_damage_when_a_creature_dies((Box::new(PitchburnDevils), 3, true, Dies::Itself, Some(Aimed::TheirCreature), 0));
    pitchburn_devils_deals_three_damage_to_a_planeswalker_when_it_dies: deals_damage_when_a_creature_dies((Box::new(PitchburnDevils), 3, true, Dies::Itself, Some(Aimed::TheirPlaneswalker), 0));
    pitchburn_devils_does_not_trigger_when_another_creature_dies: deals_damage_when_a_creature_dies((Box::new(PitchburnDevils), 3, true, Dies::Yours(A_CREATURE), None, 0));
    rage_thrower_deals_two_damage_to_the_other_player_when_a_creature_of_its_controllers_dies: deals_damage_when_a_creature_dies((Box::new(RageThrower), 2, false, Dies::Yours(A_CREATURE), Some(Aimed::ThePlayer(1)), 0));
    rage_thrower_deals_two_damage_to_the_other_player_when_a_creature_of_theirs_dies: deals_damage_when_a_creature_dies((Box::new(RageThrower), 2, false, Dies::Theirs(A_CREATURE), Some(Aimed::ThePlayer(1)), 0));
    rage_thrower_of_the_second_player_deals_two_damage_to_the_first: deals_damage_when_a_creature_dies((Box::new(RageThrower), 2, false, Dies::Yours(A_CREATURE), Some(Aimed::ThePlayer(0)), 1));
    rage_thrower_deals_two_damage_to_a_planeswalker_when_a_creature_dies: deals_damage_when_a_creature_dies((Box::new(RageThrower), 2, false, Dies::Yours(A_CREATURE), Some(Aimed::TheirPlaneswalker), 0));
    rage_thrower_does_not_trigger_when_it_dies_itself: deals_damage_when_a_creature_dies((Box::new(RageThrower), 2, false, Dies::Itself, None, 0));
}

/// A card that says "Whenever" a creature of some kind "dies, put a
/// +1/+1 counter on this creature.", on the battlefield under the
/// player `whose` names in the first player's main phase. The creature
/// `dies` names dies. `triggers` and `grows` say what the text makes
/// of that death:
///
/// - Lumberknot, "Whenever a creature dies": any creature's, its own
///   among them, for which the ability resolves with Lumberknot in a
///   graveyard and no counter is put anywhere (CR 603.10a, 122.1).
/// - Unruly Mob, "Whenever another creature you control dies": its
///   controller's creature or token, not the other player's and not
///   its own.
/// - Village Cannibals, "Whenever another Human creature dies":
///   either player's Human, not a creature that is no Human, and not
///   its own, Human though it is.
///
/// Where it triggers the ability is on the stack with no target; each
/// player passes and it resolves: the card has one +1/+1 counter more
/// and is that much larger (613.4c). Where it does not, nothing is on
/// the stack. Nothing else of the game has changed.
fn grows_when_a_creature_dies((card, name, dies_here, triggers, grows, whose): (Box<dyn CardBehavior>, &'static str, Dies, bool, bool, u8)) {
    let (mut registry, mut state, card) = board(card);
    let creature = on_the_battlefield(&mut state, &registry, card, whose);
    let dying = the_one_to_die(&mut state, &mut registry, creature, whose, dies_here);
    in_the_main_phase_of(&mut state, 0);
    let printed = oracle::printed(name);
    has_what_is_printed(&state, &registry, creature, printed);
    let mut expected = everything(&state, &registry);

    dies(&mut state, &registry, &mut expected, dying);

    if triggers {
        its_trigger_waits(&state, &registry, creature, &mut expected);
        its_trigger_resolves(&mut state, &registry, creature, None);
    }
    if grows {
        let seen = expected.of(creature);
        seen.counters += 1;
        (seen.power_now, seen.toughness_now) = (printed.power.map(|p| p + 1), printed.toughness.map(|t| t + 1));
        assert!(state.get_object(creature).expect("still an object").counters.get(&crate::types::CounterType::PlusOnePlusOne).copied() == Some(1));
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    lumberknot_grows_when_a_creature_of_its_controllers_dies: grows_when_a_creature_dies((Box::new(Lumberknot), "Lumberknot", Dies::Yours(A_CREATURE), true, true, 0));
    lumberknot_grows_when_a_creature_of_the_other_players_dies: grows_when_a_creature_dies((Box::new(Lumberknot), "Lumberknot", Dies::Theirs(A_CREATURE), true, true, 0));
    lumberknot_of_the_second_player_grows_when_a_creature_dies: grows_when_a_creature_dies((Box::new(Lumberknot), "Lumberknot", Dies::Theirs(A_CREATURE), true, true, 1));
    lumberknot_grows_when_a_token_dies: grows_when_a_creature_dies((Box::new(Lumberknot), "Lumberknot", Dies::YourToken, true, true, 0));
    lumberknot_that_dies_itself_triggers_and_gets_no_counter: grows_when_a_creature_dies((Box::new(Lumberknot), "Lumberknot", Dies::Itself, true, false, 0));
    unruly_mob_grows_when_another_creature_of_its_controllers_dies: grows_when_a_creature_dies((Box::new(UnrulyMob), "Unruly Mob", Dies::Yours(A_CREATURE), true, true, 0));
    unruly_mob_of_the_second_player_grows_when_another_creature_of_theirs_dies: grows_when_a_creature_dies((Box::new(UnrulyMob), "Unruly Mob", Dies::Yours(A_CREATURE), true, true, 1));
    unruly_mob_grows_when_a_token_of_its_controllers_dies: grows_when_a_creature_dies((Box::new(UnrulyMob), "Unruly Mob", Dies::YourToken, true, true, 0));
    unruly_mob_does_not_trigger_when_the_other_players_creature_dies: grows_when_a_creature_dies((Box::new(UnrulyMob), "Unruly Mob", Dies::Theirs(A_CREATURE), false, false, 0));
    unruly_mob_does_not_trigger_when_it_dies_itself: grows_when_a_creature_dies((Box::new(UnrulyMob), "Unruly Mob", Dies::Itself, false, false, 0));
    village_cannibals_grows_when_a_human_of_its_controllers_dies: grows_when_a_creature_dies((Box::new(VillageCannibals), "Village Cannibals", Dies::Yours(A_HUMAN), true, true, 0));
    village_cannibals_grows_when_a_human_of_the_other_players_dies: grows_when_a_creature_dies((Box::new(VillageCannibals), "Village Cannibals", Dies::Theirs(A_HUMAN), true, true, 0));
    village_cannibals_of_the_second_player_grows_when_a_human_dies: grows_when_a_creature_dies((Box::new(VillageCannibals), "Village Cannibals", Dies::Theirs(A_HUMAN), true, true, 1));
    village_cannibals_does_not_trigger_when_a_creature_that_is_no_human_dies: grows_when_a_creature_dies((Box::new(VillageCannibals), "Village Cannibals", Dies::Yours(A_CREATURE), false, false, 0));
    village_cannibals_does_not_trigger_when_it_dies_itself: grows_when_a_creature_dies((Box::new(VillageCannibals), "Village Cannibals", Dies::Itself, false, false, 0));
}

/// Galvanic Juggernaut, "Whenever another creature dies, untap this
/// creature.", on the battlefield under the player `whose` names in
/// the first player's main phase, tapped or not. The creature `dies`
/// names dies.
///
/// For another creature, of either player, the ability is on the
/// stack with no target; each player passes and it resolves: the
/// Juggernaut is untapped (CR 701.26b), and one untapped already is as
/// it was. For its own death nothing triggers. Nothing else of the
/// game has changed.
fn galvanic_juggernaut((dies_here, tapped, whose): (Dies, bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GalvanicJuggernaut));
    let juggernaut = on_the_battlefield(&mut state, &registry, card, whose);
    state.get_object_mut(juggernaut).expect("just created").tapped = tapped;
    let dying = the_one_to_die(&mut state, &mut registry, juggernaut, whose, dies_here);
    in_the_main_phase_of(&mut state, 0);
    let mut expected = everything(&state, &registry);

    dies(&mut state, &registry, &mut expected, dying);

    if dies_here != Dies::Itself {
        its_trigger_waits(&state, &registry, juggernaut, &mut expected);
        its_trigger_resolves(&mut state, &registry, juggernaut, None);
        expected.of(juggernaut).tapped = false;
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    galvanic_juggernaut_untaps_when_a_creature_of_its_controllers_dies: galvanic_juggernaut((Dies::Yours(A_CREATURE), true, 0));
    galvanic_juggernaut_untaps_when_a_creature_of_the_other_players_dies: galvanic_juggernaut((Dies::Theirs(A_CREATURE), true, 0));
    galvanic_juggernaut_of_the_second_player_untaps_when_a_creature_dies: galvanic_juggernaut((Dies::Theirs(A_CREATURE), true, 1));
    galvanic_juggernaut_untapped_already_stays_untapped: galvanic_juggernaut((Dies::Yours(A_CREATURE), false, 0));
    galvanic_juggernaut_does_not_trigger_when_it_dies_itself: galvanic_juggernaut((Dies::Itself, true, 0));
}

/// Thraben Sentry, "Whenever another creature you control dies, you
/// may transform this creature.", on the battlefield under the player
/// `whose` names in the first player's main phase. The creature `dies`
/// names dies, and where the ability triggers its controller answers
/// `transforms`.
///
/// For another creature of its controller's the ability is on the
/// stack with no target; each player passes, and as it resolves the
/// engine asks its controller a yes or a no. A yes transforms it (CR
/// 701.27a): the same permanent is Thraben Militia as the Oracle
/// prints that face. A no leaves it Thraben Sentry as the Oracle
/// prints it. For the other player's creature, and for its own death,
/// nothing triggers. Nothing else of the game has changed.
fn thraben_sentry((dies_here, transforms, whose): (Dies, Option<bool>, u8)) {
    let (mut registry, mut state, card) = board(Box::new(ThrabenSentry));
    let sentry = on_the_battlefield(&mut state, &registry, card, whose);
    let dying = the_one_to_die(&mut state, &mut registry, sentry, whose, dies_here);
    in_the_main_phase_of(&mut state, 0);
    let front = oracle::printed("Thraben Sentry");
    has_what_is_printed(&state, &registry, sentry, front);
    let mut expected = everything(&state, &registry);

    dies(&mut state, &registry, &mut expected, dying);

    let Some(transforms) = transforms else {
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    };
    its_trigger_waits(&state, &registry, sentry, &mut expected);
    its_trigger_resolves_as_far_as_it_asks(&mut state, &registry);
    is_asked_whether(&mut state, &registry, sentry, whose, transforms, &mut expected);

    let face = if transforms { oracle::printed("Thraben Militia") } else { front };
    has_what_is_printed(&state, &registry, sentry, face);
    let seen = expected.of(sentry);
    seen.transformed = transforms;
    (seen.power_now, seen.toughness_now) = (face.power, face.toughness);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    thraben_sentry_transforms_when_another_creature_of_its_controllers_dies_and_they_say_so: thraben_sentry((Dies::Yours(A_CREATURE), Some(true), 0));
    thraben_sentry_of_the_second_player_transforms_when_they_say_so: thraben_sentry((Dies::Yours(A_CREATURE), Some(true), 1));
    thraben_sentry_transforms_when_a_token_of_its_controllers_dies_and_they_say_so: thraben_sentry((Dies::YourToken, Some(true), 0));
    thraben_sentry_stays_as_it_is_when_its_controller_says_no: thraben_sentry((Dies::Yours(A_CREATURE), Some(false), 0));
    thraben_sentry_does_not_trigger_when_the_other_players_creature_dies: thraben_sentry((Dies::Theirs(A_CREATURE), None, 0));
    thraben_sentry_does_not_trigger_when_it_dies_itself: thraben_sentry((Dies::Itself, None, 0));
}

/// What Murder of Crows' controller does with its trigger, and with
/// what in hand.
#[derive(Clone, Copy, PartialEq)]
enum Crows {
    /// Says no.
    Declines,
    /// Says yes with no card in hand: the card drawn is their whole
    /// hand.
    DrawsToAnEmptyHand,
    /// Says yes with one card in hand, and discards the card drawn.
    DiscardsTheCardDrawn,
    /// Says yes with one card in hand, and discards that one.
    DiscardsTheCardHeld,
    /// Says yes with one card in hand and no library.
    DrawsFromNoLibrary,
}

/// Murder of Crows, "Whenever another creature dies, you may draw a
/// card. If you do, discard a card.", on the battlefield under the
/// player `whose` names in the first player's main phase; they have a
/// library of two cards. The creature `dies` names dies, and where the
/// ability triggers its controller does as `how` says.
///
/// For another creature of either player's, a token among them, the
/// ability is on the stack with no target; each player passes, and as
/// it resolves the engine asks its controller a yes or a no. A no does
/// nothing. On a yes the top card of their library is in their hand
/// (CR 121.1), and then a card of that hand is discarded (701.9a):
/// where the card drawn is the whole hand, that card, nothing asked;
/// where there are two, the engine asks which of the two, and the one
/// answered is in the graveyard and the other still in hand. A yes
/// with no library (121.3: the choice can be taken) draws nothing, and
/// the card held is discarded all the same: "if you do" asks whether
/// they chose to, "regardless of what events actually occurred"
/// (118.12). That player has lost the game when its state is next
/// checked (121.4, 704.5b). For its own death nothing triggers
/// (`None`). Nothing else of the game has changed.
fn murder_of_crows((dies_here, how, whose): (Dies, Option<Crows>, u8)) {
    let (mut registry, mut state, card) = board(Box::new(MurderOfCrows));
    let crows = on_the_battlefield(&mut state, &registry, card, whose);
    let dying = the_one_to_die(&mut state, &mut registry, crows, whose, dies_here);
    if how != Some(Crows::DrawsFromNoLibrary) {
        a_library(&mut state, &mut registry, whose, 2);
    }
    a_library(&mut state, &mut registry, 1 - whose, 1);
    let held = match how {
        Some(Crows::DiscardsTheCardDrawn | Crows::DiscardsTheCardHeld | Crows::DrawsFromNoLibrary) => Some(a_card_in(&mut state, &mut registry, whose, Zone::Hand, false)),
        _ => None,
    };
    in_the_main_phase_of(&mut state, 0);
    let mut expected = everything(&state, &registry);

    dies(&mut state, &registry, &mut expected, dying);

    let Some(how) = how else {
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    };
    its_trigger_waits(&state, &registry, crows, &mut expected);
    its_trigger_resolves_as_far_as_it_asks(&mut state, &registry);
    let top = expected.players[usize::from(whose)].library[0];
    answers_whether(&mut state, &registry, crows, whose, how != Crows::Declines, &mut expected);

    match how {
        Crows::Declines => {}
        Crows::DrawsToAnEmptyHand => {
            expected.takes_the_top_card(whose, Zone::Hand);
            expected.is_buried(top.expect("a library"), whose);
        }
        Crows::DiscardsTheCardDrawn | Crows::DiscardsTheCardHeld => {
            let (top, held) = (top.expect("a library"), held.expect("a card in hand"));
            expected.takes_the_top_card(whose, Zone::Hand);
            match &state.awaiting_action {
                Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseCardFromHand { player: of, cards, discard_immediately, remaining, .. } }) => {
                    assert!(*player == PlayerId(whose) && *of == PlayerId(whose) && *source == crows);
                    assert!(cards.len() == 2 && cards.contains(&top) && cards.contains(&held));
                    assert!(*discard_immediately && *remaining == 1);
                }
                _ => panic!("the engine asks which card"),
            }
            expected.asked = true;
            assert!(the_same(&everything(&state, &registry), &expected));
            expected.asked = false;
            let discarded = if how == Crows::DiscardsTheCardDrawn { top } else { held };
            let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenCard(discarded) };
            play(&mut state, &registry, &answer);
            std::mem::forget(answer);
            to_the_next_decision(&mut state, &registry);
            expected.is_buried(discarded, whose);
        }
        Crows::DrawsFromNoLibrary => {
            assert!(top.is_none());
            expected.is_buried(held.expect("a card in hand"), whose);
            expected.players[usize::from(whose)].lost = true;
        }
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    murder_of_crows_draws_and_discards_the_card_when_a_creature_of_its_controllers_dies: murder_of_crows((Dies::Yours(A_CREATURE), Some(Crows::DrawsToAnEmptyHand), 0));
    murder_of_crows_draws_and_discards_the_card_when_a_creature_of_the_other_players_dies: murder_of_crows((Dies::Theirs(A_CREATURE), Some(Crows::DrawsToAnEmptyHand), 0));
    murder_of_crows_of_the_second_player_draws_and_discards_the_card_when_a_creature_dies: murder_of_crows((Dies::Theirs(A_CREATURE), Some(Crows::DrawsToAnEmptyHand), 1));
    murder_of_crows_draws_and_discards_the_card_when_a_token_dies: murder_of_crows((Dies::YourToken, Some(Crows::DrawsToAnEmptyHand), 0));
    murder_of_crows_discards_the_card_drawn_of_two_in_hand: murder_of_crows((Dies::Yours(A_CREATURE), Some(Crows::DiscardsTheCardDrawn), 0));
    murder_of_crows_discards_the_card_held_of_two_in_hand: murder_of_crows((Dies::Yours(A_CREATURE), Some(Crows::DiscardsTheCardHeld), 0));
    murder_of_crows_does_nothing_when_its_controller_says_no: murder_of_crows((Dies::Yours(A_CREATURE), Some(Crows::Declines), 0));
    murder_of_crows_with_no_library_draws_nothing_discards_the_card_held_and_its_controller_loses: murder_of_crows((Dies::Yours(A_CREATURE), Some(Crows::DrawsFromNoLibrary), 0));
    murder_of_crows_does_not_trigger_when_it_dies_itself: murder_of_crows((Dies::Itself, None, 0));
}

/// Gutter Grime, "Whenever a nontoken creature you control dies, put a
/// slime counter on this enchantment, then create a green Ooze creature
/// token with "This token's power and toughness are each equal to the
/// number of slime counters on Gutter Grime."", on the battlefield
/// under the player `whose` names in the first player's main phase.
/// The creature `dies` names dies, and where that triggers and
/// `deaths` is 2, a second creature of the Grime's controller's dies
/// once the first trigger has resolved.
///
/// For a creature of its controller's that is no token the ability is
/// on the stack with no target; each player passes and it resolves:
/// the Grime has one slime counter more, and one new permanent, a
/// token, is a green Ooze creature with no keyword under the Grime's
/// controller (CR 111.2), its power and toughness the number of those
/// counters by its own ability (604.3a, 613.4a) and not by what it is
/// made as. So after the second death there are two Oozes and each is
/// a 2/2, the first having grown with the second counter. For a token
/// of its controller's and for the other player's creature nothing
/// triggers (`deaths` 0). Nothing else of the game has changed.
fn gutter_grime((dies_here, deaths, whose): (Dies, u32, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GutterGrime));
    let grime = on_the_battlefield(&mut state, &registry, card, whose);
    let dying = the_one_to_die(&mut state, &mut registry, grime, whose, dies_here);
    let last = a_card_of(&mut state, &mut registry, A_CREATURE, whose, Zone::Battlefield);
    in_the_main_phase_of(&mut state, 0);
    let mut expected = everything(&state, &registry);

    if deaths == 0 {
        dies(&mut state, &registry, &mut expected, dying);
    }
    for n in 1..=deaths {
        dies(&mut state, &registry, &mut expected, if n == 1 { dying } else { last });
        its_trigger_waits(&state, &registry, grime, &mut expected);
        its_trigger_resolves(&mut state, &registry, grime, None);

        expected.of(grime).counters += 1;
        assert!(state.get_counter_count(grime, crate::types::CounterType::Slime) == n);
        let size = i32::try_from(n).expect("a little");
        are_new_tokens(&state, &registry, &mut expected, (ObjectId(last.0 + u64::from(n) - 1), 1, whose), (size, size), Color::Green, "Ooze", &[]);
        for k in 1..=n {
            let ooze = expected.of(ObjectId(last.0 + u64::from(k)));
            (ooze.power, ooze.toughness) = (Some(0), Some(0));
            (ooze.power_now, ooze.toughness_now) = (Some(size), Some(size));
        }
        nothing_has_triggered(&state, &registry, &expected);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    gutter_grime_gets_a_slime_counter_and_makes_an_ooze_when_a_creature_of_its_controllers_dies: gutter_grime((Dies::Yours(A_CREATURE), 1, 0));
    gutter_grime_of_the_second_player_gets_a_slime_counter_and_makes_an_ooze: gutter_grime((Dies::Yours(A_CREATURE), 1, 1));
    gutter_grime_with_two_slime_counters_has_two_oozes_each_a_two_two: gutter_grime((Dies::Yours(A_CREATURE), 2, 0));
    gutter_grime_does_not_trigger_when_a_token_of_its_controllers_dies: gutter_grime((Dies::YourToken, 0, 0));
    gutter_grime_does_not_trigger_when_the_other_players_creature_dies: gutter_grime((Dies::Theirs(A_CREATURE), 0, 0));
}

/// Moldgraf Monstrosity, "When this creature dies, exile it, then
/// return two creature cards at random from your graveyard to the
/// battlefield.", on the battlefield under the player `whose` names in
/// the first player's main phase. Their graveyard holds `cards`
/// creature cards and a sorcery card, and the other player's a
/// creature card. The Monstrosity dies.
///
/// Its ability is on the stack with no target, the Monstrosity in its
/// owner's graveyard (CR 603.10a); each player passes and it resolves.
/// The Monstrosity is in exile and out of that graveyard (701.13a). Of
/// its controller's creature cards two are on the battlefield under
/// their control, come there this turn (110.2a): both where there are
/// two, the one where there is one, and where there are three, two of
/// them, the third still in the graveyard: which two is the engine's
/// to say, and the row asks only that it is two. The sorcery card and
/// the other player's creature card are where they were. Nothing else
/// of the game has changed.
fn moldgraf_monstrosity((cards, whose): (usize, u8)) {
    let (mut registry, mut state, card) = board(Box::new(MoldgrafMonstrosity));
    let monstrosity = on_the_battlefield(&mut state, &registry, card, whose);
    let mut theirs = [monstrosity; 3];
    for slot in theirs.iter_mut().take(cards) {
        *slot = a_card_in(&mut state, &mut registry, whose, Zone::Graveyard, true);
    }
    a_card_in(&mut state, &mut registry, whose, Zone::Graveyard, false);
    a_card_in(&mut state, &mut registry, 1 - whose, Zone::Graveyard, true);
    in_the_main_phase_of(&mut state, 0);
    let mut expected = everything(&state, &registry);

    dies(&mut state, &registry, &mut expected, monstrosity);
    its_trigger_waits(&state, &registry, monstrosity, &mut expected);
    its_trigger_resolves(&mut state, &registry, monstrosity, None);

    expected.goes_to(monstrosity, Zone::Exile);
    expected.leaves_the_graveyard(monstrosity, whose);
    let mut returned = 0;
    for &id in &theirs[..cards] {
        if state.get_object(id).expect("still an object").zone == Zone::Battlefield {
            returned += 1;
            expected.leaves_the_graveyard(id, whose);
            let seen = expected.of(id);
            (seen.zone, seen.sick) = (Zone::Battlefield, true);
            (seen.power_now, seen.toughness_now) = (seen.power, seen.toughness);
        }
    }
    assert!(returned == cards.min(2));
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    moldgraf_monstrosity_is_exiled_and_returns_two_creature_cards_of_three: moldgraf_monstrosity((3, 0));
    moldgraf_monstrosity_is_exiled_and_returns_both_creature_cards_of_two: moldgraf_monstrosity((2, 0));
    moldgraf_monstrosity_of_the_second_player_returns_both_creature_cards_of_two: moldgraf_monstrosity((2, 1));
    moldgraf_monstrosity_is_exiled_and_returns_the_one_creature_card: moldgraf_monstrosity((1, 0));
    moldgraf_monstrosity_with_no_creature_card_to_return_is_exiled: moldgraf_monstrosity((0, 0));
}

/// A 1/6 creature card that prints nothing else: Abattoir Ghoul's 3
/// damage does not kill it, and its 1 does not kill the Ghoul.
const A_RAMPART: Plain = Plain { name: "Plain Rampart", power: Some(1), toughness: Some(6), ..A_CREATURE };
/// A 2/2 creature card with first strike.
const A_DUELIST: Plain = Plain { name: "Plain Duelist", keywords: &[Keyword::FirstStrike], ..A_CREATURE };

/// How a creature comes to die on a board with Abattoir Ghoul.
#[derive(Clone, Copy, PartialEq)]
enum Ghoul {
    /// The first player's Ghoul attacks and a 2/2 blocks it.
    KillsItsBlocker,
    /// The second player's Ghoul blocks a 2/2 that attacks.
    KillsTheAttackerItBlocks,
    /// The first player's Ghoul attacks and a 2/2 with first strike
    /// blocks it.
    DiesWithItsBlocker,
    /// The first player's Ghoul attacks and a 1/6 blocks it, lives
    /// through the combat, and dies after it in that turn.
    ItsBlockerDiesLaterInTheTurn,
    /// The same, and the 1/6 dies in the next turn's upkeep.
    ItsBlockerDiesNextTurn,
    /// The same combat, and after it a creature that was not in it
    /// dies.
    AnotherDies,
}

/// The first player attacks with `attacker`, the second blocks it with
/// `blocker`, and the damage of the first combat damage step is dealt:
/// the step of first strike, where a creature in the combat has it (CR
/// 510.4). The engine has come to its next decision after it.
pub(super) fn fight(state: &mut GameState, registry: &CardRegistry, attacker: ObjectId, blocker: ObjectId) {
    the_step_ends(state, registry, Step::DeclareAttackers);
    attacks_with(state, registry, &[attacker]);
    the_step_ends(state, registry, Step::DeclareBlockers);
    blocks_with(state, registry, &[(blocker, attacker)]);
    the_step_ends(state, registry, Step::CombatDamage);
    to_the_next_decision(state, registry);
}

/// Abattoir Ghoul, a 3/2 with "First strike" and "Whenever a creature
/// dealt damage by this creature this turn dies, you gain life equal
/// to that creature's toughness.", on the battlefield in the first
/// player's beginning of combat step, beside a creature of the other
/// player's that it meets in combat and a 2/2 of the second player's
/// that stays out of it. `how` says what the combat is and what dies.
///
/// The Ghoul deals its 3 in the first of two combat damage steps (CR
/// 510.4, 702.7b). A 2/2 it meets is destroyed for that before it
/// deals damage of its own (704.5g); the Ghoul's ability is on the
/// stack with no target; each player passes and it resolves: the
/// Ghoul's controller has 2 life more, the 2/2's toughness (119.3). A
/// 2/2 with first strike deals its 2 in that same step and the two die
/// together: the ability triggers all the same (603.10a) and its
/// controller has 2 life more. A 1/6 has 3 damage marked, deals its 1
/// to the Ghoul in the second step and nothing has triggered; when it
/// dies later in that turn the ability triggers and the Ghoul's
/// controller has 6 life more. When it dies in the next turn, the
/// damage worn off in the cleanup step between (514.2), nothing
/// triggers: "this turn". And when the creature that stayed out of
/// the combat dies, nothing triggers: the Ghoul dealt it no damage.
/// Nothing else of the game has changed.
fn abattoir_ghoul(how: Ghoul) {
    let (mut registry, mut state, card) = board(Box::new(AbattoirGhoul));
    let whose: u8 = if how == Ghoul::KillsTheAttackerItBlocks { 1 } else { 0 };
    let ghoul = on_the_battlefield(&mut state, &registry, card, whose);
    let met = match how {
        Ghoul::KillsItsBlocker | Ghoul::KillsTheAttackerItBlocks => A_CREATURE,
        Ghoul::DiesWithItsBlocker => A_DUELIST,
        Ghoul::ItsBlockerDiesLaterInTheTurn | Ghoul::ItsBlockerDiesNextTurn | Ghoul::AnotherDies => A_RAMPART,
    };
    let other = a_card_of(&mut state, &mut registry, met, 1 - whose, Zone::Battlefield);
    state.get_object_mut(other).expect("just created").summoning_sick = false;
    let bystander = a_card_of(&mut state, &mut registry, A_HUMAN, 1, Zone::Battlefield);
    at_the_beginning_of_combat(&mut state);
    let mut expected = everything(&state, &registry);

    let (attacker, blocker) = if whose == 0 { (ghoul, other) } else { (other, ghoul) };
    fight(&mut state, &registry, attacker, blocker);

    expected.step = Step::CombatDamage;
    expected.of(attacker).tapped = true;
    match how {
        Ghoul::KillsItsBlocker | Ghoul::KillsTheAttackerItBlocks | Ghoul::DiesWithItsBlocker => {
            expected.is_buried(other, 1 - whose);
            if how == Ghoul::DiesWithItsBlocker {
                expected.is_buried(ghoul, whose);
            }
            expected.a_creature_died = true;
            its_trigger_waits(&state, &registry, ghoul, &mut expected);
            its_trigger_resolves(&mut state, &registry, ghoul, None);
            expected.players[usize::from(whose)].life += 2;
        }
        Ghoul::ItsBlockerDiesLaterInTheTurn | Ghoul::ItsBlockerDiesNextTurn | Ghoul::AnotherDies => {
            expected.of(other).damage = 3;
            nothing_has_triggered(&state, &registry, &expected);
            the_step_ends(&mut state, &registry, Step::CombatDamage);
            to_the_next_decision(&mut state, &registry);
            expected.of(ghoul).damage = 1;
            nothing_has_triggered(&state, &registry, &expected);
            if how == Ghoul::ItsBlockerDiesLaterInTheTurn {
                dies(&mut state, &registry, &mut expected, other);
                its_trigger_waits(&state, &registry, ghoul, &mut expected);
                its_trigger_resolves(&mut state, &registry, ghoul, None);
                expected.players[0].life += 6;
            } else if how == Ghoul::ItsBlockerDiesNextTurn {
                the_step_ends(&mut state, &registry, Step::EndCombat);
                to_the_next_decision(&mut state, &registry);
                the_step_ends(&mut state, &registry, Step::PostcombatMain);
                to_the_next_decision(&mut state, &registry);
                the_step_ends(&mut state, &registry, Step::EndStep);
                to_the_next_decision(&mut state, &registry);
                the_upkeep_begins(&mut state, &registry, &mut expected, 1);
                (expected.of(ghoul).damage, expected.of(other).damage) = (0, 0);
                nothing_has_triggered(&state, &registry, &expected);
                dies(&mut state, &registry, &mut expected, other);
            } else {
                dies(&mut state, &registry, &mut expected, bystander);
            }
        }
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    abattoir_ghoul_kills_its_blocker_and_its_controller_gains_the_blockers_toughness: abattoir_ghoul(Ghoul::KillsItsBlocker);
    abattoir_ghoul_of_the_second_player_kills_the_attacker_it_blocks_and_they_gain_its_toughness: abattoir_ghoul(Ghoul::KillsTheAttackerItBlocks);
    abattoir_ghoul_that_dies_with_the_creature_it_damaged_still_gains_its_controller_the_life: abattoir_ghoul(Ghoul::DiesWithItsBlocker);
    abattoir_ghoul_gains_its_controller_six_when_the_one_six_it_damaged_dies_later_in_the_turn: abattoir_ghoul(Ghoul::ItsBlockerDiesLaterInTheTurn);
    abattoir_ghoul_does_not_trigger_when_the_creature_it_damaged_dies_in_the_next_turn: abattoir_ghoul(Ghoul::ItsBlockerDiesNextTurn);
    abattoir_ghoul_does_not_trigger_when_a_creature_it_dealt_no_damage_dies: abattoir_ghoul(Ghoul::AnotherDies);
}

/// What Bitterheart Witch's controller does with its trigger, and
/// with what library.
#[derive(Clone, Copy, PartialEq)]
enum Witch {
    /// Says no to the search.
    DoesNotSearch,
    /// Searches and takes the Curse.
    TakesTheCurse,
    /// Searches and takes nothing, though the Curse is there.
    FindsNothing,
    /// Searches a library with no Curse card in it.
    HasNoCurse,
}

/// The library of the player `whose` names is `cards`, given in the
/// order they were in before, shuffled (CR 701.24a): they are in the
/// order the engine's own shuffle gives them from the game's random
/// stream as it stood when the game began, and the stream has moved on
/// by the numbers that one shuffle takes and no others. A library left
/// as it was is not that, unless it has fewer than two cards, which no
/// shuffle changes. `expected` is changed to that order.
pub(super) fn is_shuffled(state: &mut GameState, expected: &mut Everything, whose: u8, cards: &[ObjectId]) {
    is_shuffled_from(state, expected, whose, cards, crate::state::default_rng_seed());
}

/// The same with the random stream as it stood before the shuffle:
/// `began`.
pub(super) fn is_shuffled_from(state: &mut GameState, expected: &mut Everything, whose: u8, cards: &[ObjectId], began: u64) {
    let after = state.rng_state;
    let mut order = [ObjectId(0); 6];
    order[..cards.len()].copy_from_slice(cards);
    state.rng_state = began;
    state.shuffle(&mut order[..cards.len()]);
    assert!(state.rng_state == after);
    assert!(cards.len() < 2 || after != began);
    let library = &state.players[usize::from(whose)].library_order;
    assert!(library.len() == cards.len());
    let seen = &mut expected.players[usize::from(whose)].library;
    for (i, id) in library.iter().enumerate() {
        assert!(order[i] == *id);
        seen[i] = Some(*id);
    }
}

/// Bitterheart Witch, "When this creature dies, you may search your
/// library for a Curse card, put it onto the battlefield attached to
/// target player, then shuffle.", on the battlefield under the player
/// `whose` names in the first player's main phase. Their library is a
/// creature card, Curse of the Bloody Tome and a creature card, or
/// three creature cards (`HasNoCurse`). The Witch dies.
///
/// The engine asks its controller which player, offering the two
/// players and nothing else, and is answered the player `at` names;
/// the ability is on the stack aimed at them. Each player passes, and
/// as it resolves the engine asks its controller a yes or a no. A no
/// does nothing: the library is as it was, in its order. On a yes
/// they search (CR 701.23a): where the Curse is there the engine
/// offers it and nothing else, and takes "none" for an answer
/// (701.23b). The Curse taken is on the battlefield under the Witch's
/// controller (110.2a), attached to the player aimed at; one not
/// taken is still in the library. Either way, and where there was no
/// Curse to offer, the library has been shuffled (701.24a): the cards
/// left in it, in whatever order the engine has put them. Nothing
/// else of the game has changed.
fn bitterheart_witch((how, at, whose): (Witch, u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(BitterheartWitch));
    let witch = on_the_battlefield(&mut state, &registry, card, whose);
    let curse_card = registry.the_card(Box::new(CurseOfTheBloodyTome));
    let mut library = [witch; 3];
    for (i, slot) in library.iter_mut().enumerate() {
        let id = if i == 1 && how != Witch::HasNoCurse {
            state.create_card(curse_card, PlayerId(whose), Zone::Library, &registry)
        } else {
            a_card_of(&mut state, &mut registry, A_CREATURE, whose, Zone::Library)
        };
        if whose == 0 {
            state.players[0].library_order.push(id);
        } else {
            state.players[1].library_order.push(id);
        }
        *slot = id;
    }
    a_library(&mut state, &mut registry, 1 - whose, 1);
    in_the_main_phase_of(&mut state, 0);
    let mut expected = everything(&state, &registry);

    dies(&mut state, &registry, &mut expected, witch);

    expected.asked = true;
    assert!(the_same(&everything(&state, &registry), &expected));
    expected.asked = false;
    its_trigger_is_aimed(&mut state, &registry, witch, &[], &[PlayerId(0), PlayerId(1)], Target::Player(PlayerId(at)));
    its_trigger_is_on_the_stack(&state, witch, Some(Target::Player(PlayerId(at))));
    expected.stack = 1;
    assert!(the_same(&everything(&state, &registry), &expected));
    expected.stack = 0;

    its_trigger_resolves_as_far_as_it_asks(&mut state, &registry);
    answers_whether(&mut state, &registry, witch, whose, how != Witch::DoesNotSearch, &mut expected);

    let curse = library[1];
    if how == Witch::TakesTheCurse || how == Witch::FindsNothing {
        match &state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseTarget { options, optional, effect: PendingEffect::CardEffect { source_id, .. }, .. } }) => {
                assert!(*player == PlayerId(whose) && *source == witch && *source_id == witch);
                assert!(*optional && options.len() == 1 && options[0] == Target::Object(curse));
            }
            _ => panic!("the engine offers the Curse"),
        }
        is_shuffled(&mut state, &mut expected, whose, &library);
        expected.asked = true;
        assert!(the_same(&everything(&state, &registry), &expected));
        expected.asked = false;
        let taken = if how == Witch::TakesTheCurse { Some(Target::Object(curse)) } else { None };
        let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(taken) };
        play(&mut state, &registry, &answer);
        std::mem::forget(answer);
        to_the_next_decision(&mut state, &registry);
        if how == Witch::TakesTheCurse {
            let left = &mut expected.players[usize::from(whose)].library;
            let was = left.iter().position(|c| *c == Some(curse)).expect("in the library");
            left.copy_within(was + 1.., was);
            left[5] = None;
            let seen = expected.of(curse);
            (seen.zone, seen.sick, seen.attached_to_player) = (Zone::Battlefield, true, Some(PlayerId(at)));
        }
    } else if how == Witch::HasNoCurse {
        is_shuffled(&mut state, &mut expected, whose, &library);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    bitterheart_witch_puts_a_curse_from_its_controllers_library_on_the_other_player: bitterheart_witch((Witch::TakesTheCurse, 1, 0));
    bitterheart_witch_of_the_second_player_puts_a_curse_on_the_first: bitterheart_witch((Witch::TakesTheCurse, 0, 1));
    bitterheart_witch_puts_a_curse_on_its_controller_when_they_aim_it_so: bitterheart_witch((Witch::TakesTheCurse, 0, 0));
    bitterheart_witch_whose_controller_takes_no_curse_only_shuffles: bitterheart_witch((Witch::FindsNothing, 1, 0));
    bitterheart_witch_with_no_curse_in_the_library_only_shuffles: bitterheart_witch((Witch::HasNoCurse, 1, 0));
    bitterheart_witch_does_nothing_when_its_controller_does_not_search: bitterheart_witch((Witch::DoesNotSearch, 1, 0));
}
