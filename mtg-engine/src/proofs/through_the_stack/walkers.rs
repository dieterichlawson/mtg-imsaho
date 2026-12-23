//! What a planeswalker's text does, by hand: its loyalty abilities ("0:
//! Create a 2/2 green Wolf creature token.") and Garruk Relentless's "When
//! Garruk has two or fewer loyalty counters on him, transform him."
//!
//! Every row takes the ability from what the engine offers the player it
//! is asking, plays it through the engine's own loop, holds its cost to
//! the loyalty symbol the Oracle prints (CR 606.4: "The cost to activate a
//! loyalty ability of a permanent is to put on or remove from that
//! permanent a certain number of loyalty counters, as shown by the loyalty
//! symbol in the ability's cost."), and has each player pass until it
//! resolves; what it asks as it resolves is answered through the loop too.
//! No row puts an ability on the stack, transforms Garruk or resolves
//! anything itself. `scripts/kani/claims.tsv` has each row against the
//! lines it is of.
//!
//! The engine names a loyalty ability by a number of the card's own: here
//! Garruk Relentless's are [`FIGHTS`] and [`A_WOLF`], Garruk, the
//! Veil-Cursed's [`A_BLACK_WOLF`], [`HUNTS`] and [`OVERRUNS`]. That the
//! number is the ability the row says is what the row shows of it.

use super::abilities::{comes_to_have_priority, has_priority_in_a_main_phase_of, is_activated, the_top_resolves, A_BRUTE};
use super::combat::{a_creature_of, at_the_beginning_of_combat_of, attacks_the_planeswalker_with, combat_damage_is_dealt, A_BARRIER, A_GIANT, A_WHELP};
use super::dies::{are_new_tokens, is_shuffled_from};
use super::enters::{in_the_graveyard, A_CREATURE, A_HUMAN, A_STOUT_CREATURE};
use super::rules::{blocks_with, the_step_ends};
use super::steps::{nothing_has_triggered, on_the_battlefield, the_upkeep_begins};
use super::*;
use crate::actions::ResolvedChoice;
use crate::cards::isd::{garruk_relentless::GarrukRelentless, geistflame::Geistflame};
use crate::cards::isd::{rangers_guile::RangersGuile, spidery_grasp::SpideryGrasp, traitorous_blood::TraitorousBlood, unbreathing_horde::UnbreathingHorde};
use crate::cards::{doom_blade::DoomBlade, lightning_bolt::LightningBolt};
use crate::state::{AwaitingAction, ResolutionChoiceKind, StackEntry};
use crate::types::{Color, CounterType};

/// "0: Garruk deals 3 damage to target creature. That creature deals
/// damage equal to its power to him."
const FIGHTS: usize = 0;
/// "0: Create a 2/2 green Wolf creature token."
const A_WOLF: usize = 1;
/// "+1: Create a 1/1 black Wolf creature token with deathtouch."
const A_BLACK_WOLF: usize = 10;
/// "−1: Sacrifice a creature. If you do, search your library for a
/// creature card, reveal it, put it into your hand, then shuffle."
const HUNTS: usize = 11;
/// "−3: Creatures you control gain trample and get +X/+X until end of
/// turn, where X is the number of creature cards in your graveyard."
const OVERRUNS: usize = 12;

/// A creature with power −1, as a card may print or an effect leave it.
const A_WRAITH: Plain = Plain { name: "Plain Wraith", power: Some(-1), toughness: Some(5), ..A_CREATURE };
/// A 2/2 creature card with hexproof that prints nothing else.
const A_HERMIT: Plain = Plain { name: "Plain Hermit", keywords: &[Keyword::Hexproof], ..A_CREATURE };
/// A 2/2 creature card with lifelink that prints nothing else.
const A_HEALER: Plain = Plain { name: "Plain Healer", keywords: &[Keyword::Lifelink], ..A_CREATURE };

/// The planeswalker card `card` on the battlefield under the player
/// `whose` names, there since before this turn, with `loyalty` loyalty
/// counters on it.
fn a_walker(state: &mut GameState, registry: &CardRegistry, card: CardId, whose: u8, loyalty: u32) -> ObjectId {
    let id = on_the_battlefield(state, registry, card, whose);
    state.get_object_mut(id).expect("just created").counters.insert(CounterType::Loyalty, loyalty);
    id
}

/// The action that activates the loyalty ability `n` of `walker`, at
/// `target` if it has one.
fn the_loyalty_ability(walker: ObjectId, n: usize, target: Option<&Target>) -> Action {
    let targets = match target {
        Some(target) => vec![target.clone()],
        None => Vec::new(),
    };
    Action::ActivateLoyaltyAbility { object_id: walker, ability_index: n, targets }
}

/// The loyalty abilities the engine offers the player it is asking are
/// `abilities`, each an ability of `walker` and its one target if it has
/// one, each offered once, and no other of `walker` or of anything else.
fn only_these_are_offered(state: &GameState, registry: &CardRegistry, walker: ObjectId, abilities: &[(usize, Option<Target>)]) {
    let legal = crate::engine::legal_actions(state, registry);
    let mut offered = 0;
    for action in &legal.actions {
        if matches!(action, Action::ActivateLoyaltyAbility { .. }) {
            offered += 1;
        }
    }
    assert!(offered == abilities.len());
    for (n, target) in abilities {
        let ability = the_loyalty_ability(walker, *n, target.as_ref());
        assert!(legal.actions.iter().filter(|action| **action == ability).count() == 1);
        std::mem::forget(ability);
    }
    std::mem::forget(legal);
}

/// The loyalty ability `n` of `walker`, which the engine does not offer
/// the player it is asking, is answered with all the same, at `target`
/// if it has one: the engine plays nothing, and the whole game is as it
/// was.
fn is_not_used(state: &mut GameState, registry: &CardRegistry, walker: ObjectId, (n, target): (usize, Option<Target>)) {
    let before = everything(state, registry);
    let ability = the_loyalty_ability(walker, n, target.as_ref());
    play(state, registry, &ability);
    assert!(state.awaiting_action.is_none() && the_same(&everything(state, registry), &before));
    std::mem::forget((ability, target));
}

/// `walker` has `loyalty` loyalty counters on it and no other counter.
fn has_loyalty(state: &GameState, walker: ObjectId, loyalty: u32) {
    let counters = &state.get_object(walker).expect("still an object").counters;
    assert!(counters.values().sum::<u32>() == loyalty);
    assert!(counters.get(&CounterType::Loyalty).copied().unwrap_or(0) == loyalty);
}

/// The player with priority is offered the loyalty ability `n` of
/// `walker`, at `target` if it has one, and plays it. `cost` is the
/// number its loyalty symbol shows: that many loyalty counters are put on
/// `walker` or removed from it as the cost is paid (CR 606.4), before
/// anyone may respond; and the ability is on the stack with that target,
/// theirs, nothing of it having happened yet ([`is_activated`]). A
/// planeswalker left with none is in its owner's graveyard before anyone
/// has priority (704.5i), and its ability is still on the stack (113.7a).
/// `expected` is changed to that.
fn is_used(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, walker: ObjectId, (n, target): (usize, Option<Target>), cost: i32) {
    let ability = the_loyalty_ability(walker, n, target.as_ref());
    let owner = state.get_object(walker).expect("an object").owner;
    let loyalty = expected.of(walker).counters.checked_add_signed(cost).expect("as many counters as the cost removes");
    expected.of(walker).counters = loyalty;
    is_activated(state, registry, expected, walker, &ability);
    assert!(matches!(state.stack.last(), Some(StackEntry::Ability { targets, .. }) if targets.len() == usize::from(target.is_some()) && targets.first() == target.as_ref()));
    has_loyalty(state, walker, loyalty);
    to_the_next_decision(state, registry);
    if loyalty == 0 {
        expected.is_buried(walker, owner.0);
    }
    assert!(the_same(&everything(state, registry), expected));
    std::mem::forget((ability, target));
}

/// The player `by` names comes to have priority, the other player having
/// passed if they had it, casts `spell`, a card named `name` in their
/// hand, at `target` for the cost the Oracle prints, and each player
/// passes: it resolves before what was on the stack under it, and the
/// game comes to its next decision.
fn is_cast_in_response(state: &mut GameState, registry: &CardRegistry, (name, spell, by): (&str, ObjectId, u8), target: Target) {
    comes_to_have_priority(state, registry, PlayerId(by));
    mana_for_symbols(state, PlayerId(by), oracle::cost(name));
    casts(state, registry, spell, vec![target]);
    all_pass(state, registry);
}

/// What the engine asked is answered with `choice`, and the game comes to
/// its next decision.
fn is_answered(state: &mut GameState, registry: &CardRegistry, choice: ResolvedChoice) {
    let answer = Action::ResolveChoice { choice };
    play(state, registry, &answer);
    std::mem::forget(answer);
    to_the_next_decision(state, registry);
}

/// Something is asked, and the whole game is otherwise as `expected`:
/// nothing that comes after the question has been done.
fn is_asked(state: &GameState, registry: &CardRegistry, expected: &mut Everything) {
    expected.asked = true;
    assert!(the_same(&everything(state, registry), expected));
    expected.asked = false;
}

/// Garruk Relentless, or, if `back`, Garruk, the Veil-Cursed, is what the
/// Oracle prints for that face ([`has_what_is_printed`]) with `loyalty`
/// loyalty counters on him: his name, a legendary planeswalker with the
/// subtype Garruk, no power, toughness or keyword; and green for his mana cost (CR 202.2)
/// or black and green for the color indicator of his back face (202.2e).
fn garruk_is(state: &GameState, registry: &CardRegistry, garruk: ObjectId, back: bool, loyalty: u32) {
    let name = if back { "Garruk, the Veil-Cursed" } else { "Garruk Relentless" };
    let his = state.name_of(garruk, registry);
    assert!(his == name);
    has_what_is_printed(state, registry, garruk, Printed { loyalty: Some(loyalty), ..oracle::printed(name) });
    let colours = state.colors_of(garruk, registry);
    assert!(colours.len() == if back { 2 } else { 1 } && colours.contains(&Color::Green) && colours.contains(&Color::Black) == back);
    std::mem::forget((his, colours));
}

/// "When Garruk has two or fewer loyalty counters on him, transform him."
/// has triggered: the ability is on top of the stack, `garruk`'s and the
/// player's `whose` names, with no target, and it is there once (CR
/// 603.8). Nothing else has changed. `expected` is changed to that.
fn his_ability_has_triggered(state: &GameState, registry: &CardRegistry, expected: &mut Everything, garruk: ObjectId, whose: u8) {
    expected.stack += 1;
    let mut his = 0;
    for entry in &state.stack {
        if matches!(entry, StackEntry::Trigger(trigger) if trigger.source.id == garruk) {
            his += 1;
        }
    }
    assert!(his == 1);
    assert!(matches!(state.stack.last(), Some(StackEntry::Trigger(trigger))
        if trigger.source.id == garruk && trigger.source.controller == PlayerId(whose) && trigger.source.chosen_targets.is_empty()));
    assert!(the_same(&everything(state, registry), expected));
}

/// Each player passes and that ability resolves: Garruk, if he is still
/// on the battlefield, is transformed, with the loyalty counters he had
/// (ruling of 2011-09-22: "You don't add or remove loyalty counters from
/// Garruk Relentless when he transforms into Garruk, the Veil-Cursed. In
/// most cases, he'll have one or two loyalty counters on him."). A card in
/// a graveyard is not (CR 400.7). `expected` is changed to that.
fn he_transforms(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, garruk: ObjectId) {
    the_top_resolves(state, registry, expected);
    let there = expected.of(garruk).zone == Zone::Battlefield;
    expected.of(garruk).transformed = there;
    assert!(the_same(&everything(state, registry), expected));
}

/// `amount` damage is dealt to `garruk`: that many loyalty counters are
/// removed from him (CR 120.3c), and none are left where it is as many as
/// he has or more, in which case he is in his owner's graveyard before
/// anyone has priority (704.5i). How many he has left.
fn garruk_is_dealt(expected: &mut Everything, garruk: ObjectId, amount: u32) -> u32 {
    let seen = *expected.of(garruk);
    let left = seen.counters.saturating_sub(amount);
    if left == 0 {
        expected.is_buried(garruk, seen.owner.0);
    } else {
        expected.of(garruk).counters = left;
    }
    left
}

/// Three damage is dealt to `creature`: one of toughness 3 or less is
/// destroyed for it (CR 704.5g) and is in its owner's graveyard, and any
/// other has 3 damage marked on it (120.3e).
fn a_creature_is_dealt_three(expected: &mut Everything, creature: ObjectId) {
    let seen = *expected.of(creature);
    if seen.toughness_now.expect("a creature") <= 3 {
        expected.is_buried(creature, seen.owner.0);
        expected.a_creature_died = true;
    } else {
        expected.of(creature).damage += 3;
    }
}

/// Garruk Relentless, "0: Garruk deals 3 damage to target creature. That
/// creature deals damage equal to its power to him.", on the battlefield
/// under the player `whose` names with `loyalty` loyalty counters. The
/// ability is activated at a creature of the plain card `creature`, the
/// other player's if `theirs` and his controller's if not; each player has
/// a 2/6 besides.
///
/// It costs no counter ([`is_used`]). Each player passes and it resolves:
/// the creature is dealt 3 damage, and Garruk is dealt as much as the
/// creature has power, whether it dies of his 3 or not: a creature with 3
/// toughness or less is still there to deal it, as state-based actions
/// "pay no attention to what happens during the resolution of a spell or
/// ability" (CR 704.4). A creature with no power deals him none (120.8),
/// nor does one whose power is negative (107.1b).
/// The creature is the source of what he is dealt: one with lifelink gains
/// its controller that much life (702.15b).
///
/// With two or fewer counters left he has triggered, and he transforms
/// ([`his_ability_has_triggered`], [`he_transforms`]); with more he has
/// not. With none left he is in the graveyard by the time the ability is
/// put on the stack (CR 704.3), where it does nothing to him. Nothing else
/// of the game has changed; and none of his abilities is offered again
/// this turn, or activated if played all the same (606.3), those of his
/// back face among them (ruling of 2011-09-22: "You can't activate a
/// loyalty ability of Garruk Relentless and later that turn after he
/// transforms activate a loyalty ability of Garruk, the Veil-Cursed.").
fn garruk_fights((creature, loyalty, theirs, whose): (Plain, u32, bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GarrukRelentless));
    let controller = if theirs { 1 - whose } else { whose };
    let garruk = a_walker(&mut state, &registry, card, whose, loyalty);
    let target = a_creature_of(&mut state, &mut registry, creature, controller);
    a_creature_of(&mut state, &mut registry, A_STOUT_CREATURE, whose);
    a_creature_of(&mut state, &mut registry, A_STOUT_CREATURE, 1 - whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);

    is_used(&mut state, &registry, &mut expected, garruk, (FIGHTS, Some(Target::Object(target))), 0);
    garruk_is(&state, &registry, garruk, false, loyalty);
    the_top_resolves(&mut state, &registry, &mut expected);

    let power = creature.power.expect("a creature");
    a_creature_is_dealt_three(&mut expected, target);
    if creature.keywords.contains(&Keyword::Lifelink) {
        expected.players[usize::from(controller)].life += power;
    }
    let left = garruk_is_dealt(&mut expected, garruk, u32::try_from(power).unwrap_or(0));
    if left <= 2 {
        his_ability_has_triggered(&state, &registry, &mut expected, garruk, whose);
        he_transforms(&mut state, &registry, &mut expected, garruk);
    }
    nothing_has_triggered(&state, &registry, &expected);
    only_these_are_offered(&state, &registry, garruk, &[]);
    if left > 0 {
        garruk_is(&state, &registry, garruk, left <= 2, left);
        is_not_used(&mut state, &registry, garruk, (if left <= 2 { A_BLACK_WOLF } else { A_WOLF }, None));
    }
    std::mem::forget((registry, state));
}

const THEIRS: bool = true;
const YOURS: bool = false;

through_the_stack! {
    garruk_relentless_destroys_a_creature_that_deals_him_two_and_transforms: garruk_fights((A_CREATURE, 3, THEIRS, 0));
    garruk_relentless_of_the_second_player_destroys_a_creature_that_deals_him_two_and_transforms: garruk_fights((A_CREATURE, 3, THEIRS, 1));
    garruk_relentless_destroys_his_controllers_own_creature_that_deals_him_two: garruk_fights((A_CREATURE, 3, YOURS, 0));
    garruk_relentless_deals_three_to_a_creature_that_lives_and_deals_him_two: garruk_fights((A_STOUT_CREATURE, 3, THEIRS, 0));
    garruk_relentless_is_dealt_none_by_a_creature_with_no_power: garruk_fights((A_BARRIER, 3, THEIRS, 0));
    garruk_relentless_is_dealt_none_by_a_creature_with_negative_power: garruk_fights((A_WRAITH, 3, THEIRS, 0));
    garruk_relentless_dealt_one_of_three_has_two_left_and_transforms: garruk_fights((A_WHELP, 3, THEIRS, 0));
    garruk_relentless_dealt_one_of_four_has_three_left_and_does_not_transform: garruk_fights((A_WHELP, 4, THEIRS, 0));
    garruk_relentless_dealt_two_of_four_has_two_left_and_transforms: garruk_fights((A_CREATURE, 4, THEIRS, 0));
    garruk_relentless_dealt_two_of_five_has_three_left_and_does_not_transform: garruk_fights((A_CREATURE, 5, THEIRS, 1));
    garruk_relentless_dealt_three_of_three_dies_with_the_creature_he_destroys: garruk_fights((A_BRUTE, 3, THEIRS, 0));
    garruk_relentless_dealt_seven_dies_and_the_creature_has_three_damage: garruk_fights((A_GIANT, 3, THEIRS, 0));
    garruk_relentless_dealt_seven_of_eight_has_one_left_and_transforms: garruk_fights((A_GIANT, 8, THEIRS, 0));
    garruk_relentless_dealt_two_by_a_creature_with_lifelink_gains_its_controller_two_life: garruk_fights((A_HEALER, 3, THEIRS, 0));
}

/// Garruk Relentless with `loyalty` loyalty counters, his first ability
/// activated at Unbreathing Horde ("If this creature would be dealt
/// damage, prevent that damage and remove a +1/+1 counter from it."), the
/// other player's 0/0 with `counters` +1/+1 counters on it.
///
/// The two sentences of the ability are done in the order they are
/// written (CR 608.2c): Garruk's 3 damage to the Horde is prevented and
/// one counter removed, "immediately afterward" (615.5); and then the
/// Horde deals him damage equal to the power it has then, one less than
/// it had, as what an effect asks of the game is determined "when the
/// effect is applied" (608.2h). With its one counter gone it has none to
/// deal, and as a 0/0 it is put into its owner's graveyard (704.5f).
fn garruk_fights_the_horde((counters, loyalty, whose): (u32, u32, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GarrukRelentless));
    let other = 1 - whose;
    let garruk = a_walker(&mut state, &registry, card, whose, loyalty);
    let a_horde = registry.register(Box::new(UnbreathingHorde));
    let horde = on_the_battlefield(&mut state, &registry, a_horde, other);
    state.get_object_mut(horde).expect("just created").counters.insert(CounterType::PlusOnePlusOne, counters);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);
    assert!(expected.of(horde).power_now == Some(i32::try_from(counters).expect("a few")));

    is_used(&mut state, &registry, &mut expected, garruk, (FIGHTS, Some(Target::Object(horde))), 0);
    the_top_resolves(&mut state, &registry, &mut expected);

    let power = counters - 1;
    if power == 0 {
        expected.is_buried(horde, other);
        expected.a_creature_died = true;
    } else {
        let size = i32::try_from(power).expect("a few");
        let seen = expected.of(horde);
        (seen.counters, seen.power_now, seen.toughness_now) = (power, Some(size), Some(size));
    }
    let left = garruk_is_dealt(&mut expected, garruk, power);
    if left <= 2 {
        his_ability_has_triggered(&state, &registry, &mut expected, garruk, whose);
        he_transforms(&mut state, &registry, &mut expected, garruk);
    }
    nothing_has_triggered(&state, &registry, &expected);
    garruk_is(&state, &registry, garruk, left <= 2, left);
    std::mem::forget((registry, state));
}

through_the_stack! {
    garruk_relentless_is_dealt_what_power_unbreathing_horde_has_left_with_a_counter_removed: garruk_fights_the_horde((3, 5, 0));
    garruk_relentless_of_the_second_player_is_dealt_what_power_unbreathing_horde_has_left: garruk_fights_the_horde((2, 3, 1));
    garruk_relentless_is_dealt_none_by_unbreathing_horde_with_its_last_counter_removed: garruk_fights_the_horde((1, 3, 0));
}

/// What is cast with Garruk Relentless's first ability on the stack.
#[derive(Clone, Copy, PartialEq)]
enum Reply {
    /// Doom Blade, at the creature the ability is aimed at.
    DestroysTheCreature,
    /// Ranger's Guile, at that creature by its controller: "Target
    /// creature you control gets +1/+1 and gains hexproof until end of
    /// turn."
    MakesItHexproof,
    /// Spidery Grasp, at that creature: "Untap target creature. It gets
    /// +2/+4 and gains reach until end of turn."
    MakesItLarger,
    /// Lightning Bolt, at Garruk with three loyalty counters.
    DestroysGarruk,
    /// Geistflame, at Garruk with three loyalty counters: "Geistflame
    /// deals 1 damage to any target."
    TransformsGarruk,
}

/// Garruk Relentless's first ability on the stack, aimed at a creature of
/// the other player's; they cast the spell `how` names in response, and
/// it resolves first.
///
/// The creature gone, or no legal target of its controller's opponents
/// any more (CR 702.11b), the ability does not resolve (608.2b: "If all
/// its targets, for every instance of the word “target,” are now illegal,
/// the spell or ability doesn’t resolve."): nothing is dealt to the
/// creature nor to Garruk. The creature larger, a 4/6, it deals Garruk the
/// 4 it has power as the ability resolves (608.2h).
///
/// Garruk gone, his ability is on the stack all the same and he deals the
/// creature 3 damage (113.7a: "The source can still perform the action even
/// though it no longer exists."); it deals him none, as he is no permanent
/// any more. Garruk transformed by
/// his other ability, which went on the stack above this one and resolved
/// first, this one resolves as it was activated: he deals the 1/1 his 3
/// and is dealt its 1, which leaves him one counter, and he does not
/// trigger, as Garruk, the Veil-Cursed has no such ability.
fn garruk_is_replied_to((how, whose): (Reply, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GarrukRelentless));
    let other = 1 - whose;
    let loyalty = if how == Reply::MakesItLarger { 5 } else { 3 };
    let garruk = a_walker(&mut state, &registry, card, whose, loyalty);
    let creature = a_creature_of(&mut state, &mut registry, if how == Reply::TransformsGarruk { A_WHELP } else { A_CREATURE }, other);
    let (name, spell): (&str, Box<dyn CardBehavior>) = match how {
        Reply::DestroysTheCreature => ("Doom Blade", Box::new(DoomBlade)),
        Reply::MakesItHexproof => ("Ranger's Guile", Box::new(RangersGuile)),
        Reply::MakesItLarger => ("Spidery Grasp", Box::new(SpideryGrasp)),
        Reply::DestroysGarruk => ("Lightning Bolt", Box::new(LightningBolt)),
        Reply::TransformsGarruk => ("Geistflame", Box::new(Geistflame)),
    };
    let spell = registry.register(spell);
    let spell = state.create_card(spell, PlayerId(other), Zone::Hand, &registry);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);

    is_used(&mut state, &registry, &mut expected, garruk, (FIGHTS, Some(Target::Object(creature))), 0);
    let at = if matches!(how, Reply::DestroysGarruk | Reply::TransformsGarruk) { garruk } else { creature };
    is_cast_in_response(&mut state, &registry, (name, spell, other), Target::Object(at));
    expected.priority = Some(PlayerId(whose));
    match how {
        Reply::DestroysTheCreature => {
            expected.is_buried(creature, other);
            expected.a_creature_died = true;
            expected.is_buried(spell, other);
        }
        Reply::MakesItHexproof | Reply::MakesItLarger => {
            let size = if how == Reply::MakesItLarger { (4, 6) } else { (3, 3) };
            let seen = expected.of(creature);
            (seen.power_now, seen.toughness_now) = (Some(size.0), Some(size.1));
            // How many effects the engine keeps for what the spell does
            // is its own affair.
            expected.effects_until_end_of_turn = state.until_end_of_turn.len();
            expected.is_buried(spell, other);
        }
        Reply::DestroysGarruk => {
            expected.is_buried(spell, other);
            assert!(garruk_is_dealt(&mut expected, garruk, 3) == 0);
            his_ability_has_triggered(&state, &registry, &mut expected, garruk, whose);
            he_transforms(&mut state, &registry, &mut expected, garruk);
        }
        Reply::TransformsGarruk => {
            expected.is_buried(spell, other);
            assert!(garruk_is_dealt(&mut expected, garruk, 1) == 2);
            his_ability_has_triggered(&state, &registry, &mut expected, garruk, whose);
            he_transforms(&mut state, &registry, &mut expected, garruk);
            garruk_is(&state, &registry, garruk, true, 2);
        }
    }
    assert!(the_same(&everything(&state, &registry), &expected));

    the_top_resolves(&mut state, &registry, &mut expected);

    match how {
        Reply::DestroysTheCreature | Reply::MakesItHexproof => {
            nothing_has_triggered(&state, &registry, &expected);
            garruk_is(&state, &registry, garruk, false, 3);
        }
        Reply::MakesItLarger => {
            a_creature_is_dealt_three(&mut expected, creature);
            assert!(garruk_is_dealt(&mut expected, garruk, 4) == 1);
            his_ability_has_triggered(&state, &registry, &mut expected, garruk, whose);
            he_transforms(&mut state, &registry, &mut expected, garruk);
            nothing_has_triggered(&state, &registry, &expected);
        }
        Reply::DestroysGarruk => {
            a_creature_is_dealt_three(&mut expected, creature);
            nothing_has_triggered(&state, &registry, &expected);
        }
        Reply::TransformsGarruk => {
            a_creature_is_dealt_three(&mut expected, creature);
            assert!(garruk_is_dealt(&mut expected, garruk, 1) == 1);
            nothing_has_triggered(&state, &registry, &expected);
            garruk_is(&state, &registry, garruk, true, 1);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    garruk_relentless_deals_and_is_dealt_nothing_once_the_creature_is_gone: garruk_is_replied_to((Reply::DestroysTheCreature, 0));
    garruk_relentless_of_the_second_player_deals_and_is_dealt_nothing_once_the_creature_is_gone: garruk_is_replied_to((Reply::DestroysTheCreature, 1));
    garruk_relentless_deals_and_is_dealt_nothing_once_the_creature_has_hexproof: garruk_is_replied_to((Reply::MakesItHexproof, 0));
    garruk_relentless_is_dealt_what_power_the_creature_has_as_the_ability_resolves: garruk_is_replied_to((Reply::MakesItLarger, 0));
    garruk_relentless_gone_in_response_still_deals_the_creature_three: garruk_is_replied_to((Reply::DestroysGarruk, 0));
    garruk_relentless_of_the_second_player_gone_in_response_still_deals_the_creature_three: garruk_is_replied_to((Reply::DestroysGarruk, 1));
    garruk_relentless_transformed_in_response_still_deals_the_creature_three: garruk_is_replied_to((Reply::TransformsGarruk, 0));
}

/// Garruk Relentless under the player `whose` names, in their main phase,
/// beside a permanent of each kind of each player's or the other's. His
/// first ability is offered at each creature, whoever controls it, unless
/// it is the other player's and has hexproof (CR 702.11b), and at nothing
/// else, and his second once, with no target ([`only_these_are_offered`]);
/// and the first, played all the same at that creature, an artifact, an
/// enchantment, a land, a planeswalker, Garruk himself, a player or no
/// target, is not activated ([`is_not_used`]; CR 115.1, 602.2b, 601.2c).
fn garruk_fights_only_a_creature(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(GarrukRelentless));
    let other = 1 - whose;
    let garruk = a_walker(&mut state, &registry, card, whose, 3);
    let yours = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let theirs = a_creature_of(&mut state, &mut registry, A_STOUT_CREATURE, other);
    let hermit = a_creature_of(&mut state, &mut registry, A_HERMIT, whose);
    let hidden = a_creature_of(&mut state, &mut registry, A_HERMIT, other);
    let artifact = a_permanent(&mut state, &mut registry, Permanent::Artifact, (other, other));
    let enchantment = a_permanent(&mut state, &mut registry, Permanent::Enchantment, (whose, whose));
    let land = a_permanent(&mut state, &mut registry, Permanent::Land, (other, other));
    let walker = a_permanent(&mut state, &mut registry, Permanent::Planeswalker, (other, other));
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);

    only_these_are_offered(&state, &registry, garruk, &[
        (FIGHTS, Some(Target::Object(yours))), (FIGHTS, Some(Target::Object(hermit))), (FIGHTS, Some(Target::Object(theirs))), (A_WOLF, None),
    ]);
    for not in [hidden, artifact, enchantment, land, walker, garruk] {
        is_not_used(&mut state, &registry, garruk, (FIGHTS, Some(Target::Object(not))));
    }
    is_not_used(&mut state, &registry, garruk, (FIGHTS, Some(Target::Player(PlayerId(0)))));
    is_not_used(&mut state, &registry, garruk, (FIGHTS, Some(Target::Player(PlayerId(1)))));
    is_not_used(&mut state, &registry, garruk, (FIGHTS, None));
    std::mem::forget((registry, state));
}

/// Garruk Relentless, "0: Create a 2/2 green Wolf creature token.", with
/// `loyalty` loyalty counters under the player `whose` names, a creature
/// of each player's beside him. The ability costs no counter, and each
/// player passes and it resolves: one new permanent, a token, is a 2/2
/// green Wolf creature with no keyword under his controller (CR 111.2),
/// and nothing else of the game has changed. None of his abilities is
/// offered again this turn (606.3).
fn garruk_makes_a_wolf((loyalty, whose): (u32, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GarrukRelentless));
    let garruk = a_walker(&mut state, &registry, card, whose, loyalty);
    a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let last = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);

    is_used(&mut state, &registry, &mut expected, garruk, (A_WOLF, None), 0);
    the_top_resolves(&mut state, &registry, &mut expected);

    are_new_tokens(&state, &registry, &mut expected, (last, 1, whose), (2, 2), Color::Green, "Wolf", &[]);
    nothing_has_triggered(&state, &registry, &expected);
    garruk_is(&state, &registry, garruk, false, loyalty);
    only_these_are_offered(&state, &registry, garruk, &[]);
    std::mem::forget((registry, state));
}

through_the_stack! {
    garruk_relentless_deals_damage_only_to_a_creature: garruk_fights_only_a_creature(0);
    garruk_relentless_of_the_second_player_deals_damage_only_to_a_creature: garruk_fights_only_a_creature(1);
    garruk_relentless_makes_a_green_wolf_for_no_loyalty: garruk_makes_a_wolf((3, 0));
    garruk_relentless_of_the_second_player_makes_a_green_wolf_for_no_loyalty: garruk_makes_a_wolf((3, 1));
    garruk_relentless_with_five_loyalty_makes_a_green_wolf_and_has_five: garruk_makes_a_wolf((5, 0));
}

/// Garruk Relentless, "When Garruk has two or fewer loyalty counters on
/// him, transform him.", with `loyalty` loyalty counters under the player
/// `whose` names, in the main phase of the player `turn` names. The player
/// `by` names casts each of `spells` at him in turn, Geistflame for 1
/// damage or Lightning Bolt for 3, and each resolves before the next is
/// cast.
///
/// Once he has two or fewer counters left the ability is on the stack, his
/// controller's whoever dealt the damage ([`his_ability_has_triggered`]),
/// and with more than two it is not. It is a state trigger (CR 603.8; the
/// ruling of 2011-09-22: "It triggers once Garruk has two or fewer loyalty
/// counters on him and it can't retrigger while that ability is on the
/// stack."): a second spell that takes another counter off him with the
/// ability on the stack puts no second one there. It resolves and he is
/// Garruk, the Veil-Cursed as the Oracle prints him, with the counters he
/// had left, and it does not trigger again. Dealt all he has, before or
/// after it triggers, he is in his owner's graveyard, front face up, and
/// the ability does nothing. Nothing else of the game has changed.
///
/// No loyalty ability of his has been activated this turn, so in his
/// controller's own main phase those of the face that is up are offered,
/// the back face's the turn he transformed (CR 606.3), and in the other
/// player's none.
fn garruk_is_struck((loyalty, spells, by, turn, whose): (u32, &'static [&'static str], u8, u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GarrukRelentless));
    let garruk = a_walker(&mut state, &registry, card, whose, loyalty);
    let creature = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let mut hand = [garruk; 2];
    for (slot, name) in hand.iter_mut().zip(spells) {
        let spell = match registry.get_id_by_name(name) {
            Some(spell) => spell,
            None if *name == "Geistflame" => registry.register(Box::new(Geistflame)),
            None => registry.register(Box::new(LightningBolt)),
        };
        *slot = state.create_card(spell, PlayerId(by), Zone::Hand, &registry);
    }
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(turn), turn);
    let mut expected = everything(&state, &registry);

    let mut left = loyalty;
    for (spell, name) in hand.iter().zip(spells) {
        let had = left;
        is_cast_in_response(&mut state, &registry, (name, *spell, by), Target::Object(garruk));
        expected.is_buried(*spell, by);
        expected.priority = Some(PlayerId(turn));
        left = garruk_is_dealt(&mut expected, garruk, if *name == "Geistflame" { 1 } else { 3 });
        if left <= 2 && had > 2 {
            his_ability_has_triggered(&state, &registry, &mut expected, garruk, whose);
        }
        assert!(the_same(&everything(&state, &registry), &expected));
        assert!(!state.get_object(garruk).expect("still an object").is_transformed);
    }
    if left <= 2 {
        he_transforms(&mut state, &registry, &mut expected, garruk);
    }
    nothing_has_triggered(&state, &registry, &expected);
    if left > 0 {
        garruk_is(&state, &registry, garruk, left <= 2, left);
    }
    let abilities: &[(usize, Option<Target>)] = match left {
        _ if left == 0 || turn != whose => &[],
        1 | 2 => &[(A_BLACK_WOLF, None), (HUNTS, None)],
        _ => &[(FIGHTS, Some(Target::Object(creature))), (A_WOLF, None)],
    };
    only_these_are_offered(&state, &registry, garruk, abilities);
    std::mem::forget((registry, state));
}

through_the_stack! {
    garruk_relentless_dealt_one_of_three_by_a_spell_transforms: garruk_is_struck((3, &["Geistflame"], 1, 0, 0));
    garruk_relentless_dealt_one_of_three_by_a_spell_in_the_other_players_turn_transforms: garruk_is_struck((3, &["Geistflame"], 1, 1, 0));
    garruk_relentless_of_the_second_player_dealt_one_of_three_by_a_spell_transforms: garruk_is_struck((3, &["Geistflame"], 0, 0, 1));
    garruk_relentless_dealt_one_of_three_by_his_controllers_own_spell_transforms: garruk_is_struck((3, &["Geistflame"], 0, 0, 0));
    garruk_relentless_dealt_one_of_four_by_a_spell_does_not_transform: garruk_is_struck((4, &["Geistflame"], 1, 0, 0));
    garruk_relentless_dealt_three_of_four_by_a_spell_transforms: garruk_is_struck((4, &["Lightning Bolt"], 1, 0, 0));
    garruk_relentless_dealt_three_of_six_by_a_spell_does_not_transform: garruk_is_struck((6, &["Lightning Bolt"], 1, 0, 0));
    garruk_relentless_dealt_all_three_by_a_spell_dies_and_is_not_transformed: garruk_is_struck((3, &["Lightning Bolt"], 1, 0, 0));
    garruk_relentless_does_not_trigger_again_with_his_ability_on_the_stack: garruk_is_struck((3, &["Geistflame", "Geistflame"], 1, 0, 0));
    garruk_relentless_dealt_his_last_loyalty_with_his_ability_on_the_stack_is_not_transformed: garruk_is_struck((3, &["Geistflame", "Lightning Bolt"], 1, 0, 0));
}

/// Garruk Relentless with `loyalty` loyalty counters under the player
/// `whose` names, attacked in the other player's turn by a creature of the
/// plain card `attacker` that nothing blocks (CR 306.6, 508.1b). Combat
/// damage is dealt and that many counters are removed from him (120.3c).
/// With two or fewer left his ability is on the stack in that step, his
/// controller's in a turn that is not theirs; each player passes and he
/// transforms. With more than two it does not trigger, and with none left
/// he is in the graveyard and it does nothing. Nothing else of the game
/// has changed.
fn garruk_is_attacked((attacker, loyalty, whose): (Plain, u32, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GarrukRelentless));
    let other = 1 - whose;
    let garruk = a_walker(&mut state, &registry, card, whose, loyalty);
    a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let creature = a_creature_of(&mut state, &mut registry, attacker, other);
    at_the_beginning_of_combat_of(&mut state, other);
    let mut expected = everything(&state, &registry);

    the_step_ends(&mut state, &registry, Step::DeclareAttackers);
    attacks_the_planeswalker_with(&mut state, &registry, creature, garruk);
    the_step_ends(&mut state, &registry, Step::DeclareBlockers);
    blocks_with(&mut state, &registry, &[]);
    combat_damage_is_dealt(&mut state, &registry, &mut expected);

    expected.of(creature).tapped = true;
    let left = garruk_is_dealt(&mut expected, garruk, u32::try_from(attacker.power.expect("a creature")).expect("a power of 0 or more"));
    if left <= 2 {
        his_ability_has_triggered(&state, &registry, &mut expected, garruk, whose);
        he_transforms(&mut state, &registry, &mut expected, garruk);
    }
    nothing_has_triggered(&state, &registry, &expected);
    if left > 0 {
        garruk_is(&state, &registry, garruk, left <= 2, left);
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    garruk_relentless_dealt_two_of_three_in_combat_transforms: garruk_is_attacked((A_CREATURE, 3, 0));
    garruk_relentless_of_the_second_player_dealt_two_of_three_in_combat_transforms: garruk_is_attacked((A_CREATURE, 3, 1));
    garruk_relentless_dealt_two_of_five_in_combat_does_not_transform: garruk_is_attacked((A_CREATURE, 5, 0));
    garruk_relentless_dealt_all_three_in_combat_dies_and_is_not_transformed: garruk_is_attacked((A_BRUTE, 3, 0));
}

/// Garruk, the Veil-Cursed on the battlefield under the player `whose`
/// names, in their main phase, as he comes to be there: Garruk Relentless
/// with one loyalty counter is on the battlefield, the engine puts "When
/// Garruk has two or fewer loyalty counters on him, transform him." on the
/// stack, each player passes, and he is transformed. A row that needs him
/// with more counters than that ability leaves him has them put on him
/// then: `loyalty` of them.
fn the_veil_cursed(state: &mut GameState, registry: &CardRegistry, card: CardId, whose: u8, loyalty: u32) -> ObjectId {
    let garruk = a_walker(state, registry, card, whose, 1);
    has_priority_in_a_main_phase_of(state, registry, PlayerId(whose), whose);
    let mut expected = everything(state, registry);
    to_the_next_decision(state, registry);
    his_ability_has_triggered(state, registry, &mut expected, garruk, whose);
    he_transforms(state, registry, &mut expected, garruk);
    nothing_has_triggered(state, registry, &expected);
    state.get_object_mut(garruk).expect("an object").counters.insert(CounterType::Loyalty, loyalty);
    garruk_is(state, registry, garruk, true, loyalty);
    garruk
}

/// Garruk, the Veil-Cursed, "+1: Create a 1/1 black Wolf creature token
/// with deathtouch.", with `loyalty` loyalty counters under the player
/// `whose` names, a creature of each player's beside him. One counter is
/// put on him as the cost (CR 606.4); each player passes and it resolves:
/// one new permanent, a token, is a 1/1 black Wolf creature with
/// deathtouch and no other keyword under his controller, and nothing else
/// of the game has changed. He has not transformed back, and his abilities
/// are not offered again this turn (606.3).
fn garruk_makes_a_black_wolf((loyalty, whose): (u32, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GarrukRelentless));
    let garruk = the_veil_cursed(&mut state, &registry, card, whose, loyalty);
    a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let last = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    let mut expected = everything(&state, &registry);

    is_used(&mut state, &registry, &mut expected, garruk, (A_BLACK_WOLF, None), 1);
    the_top_resolves(&mut state, &registry, &mut expected);

    are_new_tokens(&state, &registry, &mut expected, (last, 1, whose), (1, 1), Color::Black, "Wolf", &[Keyword::Deathtouch]);
    nothing_has_triggered(&state, &registry, &expected);
    garruk_is(&state, &registry, garruk, true, loyalty + 1);
    only_these_are_offered(&state, &registry, garruk, &[]);
    std::mem::forget((registry, state));
}

through_the_stack! {
    garruk_relentless_transformed_makes_a_black_wolf_with_deathtouch_for_a_counter: garruk_makes_a_black_wolf((1, 0));
    garruk_relentless_of_the_second_player_transformed_makes_a_black_wolf_with_deathtouch: garruk_makes_a_black_wolf((2, 1));
}

/// The player `who` is asked for one of `options`, exactly those and each
/// once, by what `source` is doing, and may not say none.
fn is_asked_for_one_of(state: &GameState, who: u8, source: ObjectId, options: &[ObjectId]) {
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, source: by, choice: ResolutionChoiceKind::ChooseTarget { options: offered, optional, .. } }) => {
            assert!(*player == PlayerId(who) && *by == source && !*optional);
            assert!(offered.len() == options.len());
            for id in options {
                assert!(offered.contains(&Target::Object(*id)));
            }
        }
        _ => panic!("a creature is asked for"),
    }
}

/// What the engine asked is answered with `choice`, which is no answer to
/// it: nothing is done, and it is still asked.
fn is_no_answer(state: &mut GameState, registry: &CardRegistry, choice: ResolvedChoice) {
    let before = everything(state, registry);
    let answer = Action::ResolveChoice { choice };
    play(state, registry, &answer);
    std::mem::forget(answer);
    assert!(state.awaiting_action.is_some() && the_same(&everything(state, registry), &before));
}

/// A card of the plain card `card` on the bottom of the library of the
/// player `whose` names.
fn at_the_bottom_of_the_library(state: &mut GameState, registry: &mut CardRegistry, card: Plain, whose: u8) -> ObjectId {
    let id = a_card_of(state, registry, card, whose, Zone::Library);
    if whose == 0 {
        state.players[0].library_order.push(id);
    } else {
        state.players[1].library_order.push(id);
    }
    id
}

/// `creature`, sacrificed or destroyed, is in its owner's graveyard (CR
/// 701.21a), and a creature has died this turn (700.4). `expected` is
/// changed to that.
fn a_creature_dies(expected: &mut Everything, creature: ObjectId) {
    let owner = expected.of(creature).owner;
    expected.is_buried(creature, owner.0);
    expected.a_creature_died = true;
}

/// `token`, in its owner's graveyard, ceases to exist (CR 111.7) by the
/// time anyone has priority (704.5d). `expected` is changed to that.
fn a_token_is_no_more(expected: &mut Everything, token: ObjectId) {
    let owner = expected.of(token).owner;
    expected.leaves_the_graveyard(token, owner.0);
    expected.objects[usize::try_from(token.0).expect("a small id")] = None;
}

/// How a row of [`garruk_hunts`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Hunt {
    /// Garruk's controller has one creature, and takes the first creature
    /// card of the two in their library.
    TakesTheFirst,
    /// They take the other.
    TakesTheOther,
    /// They take none, though there are two.
    TakesNone,
    /// Their library has no creature card in it.
    HasNoCreatureCard,
    HasNoLibrary,
    /// They have two creatures, and sacrifice the first.
    SacrificesTheFirst,
    /// They have two creatures, and sacrifice the second.
    SacrificesTheSecond,
    /// They have no creature.
    HasNoCreature,
    /// Garruk has one loyalty counter, which is the cost.
    WithHisLastLoyalty,
    /// The other player casts Geistflame at Garruk, who has one loyalty
    /// counter left, with the ability on the stack.
    IsGoneInResponse,
    /// The other player casts Doom Blade at the one creature with the
    /// ability on the stack.
    TheCreatureIsGoneInResponse,
    /// The one creature is the other player's card.
    ACreatureTheOtherPlayerOwns,
    /// The one creature is a token.
    AToken,
    /// The one creature is indestructible and has a regeneration shield.
    ACreatureThatIsNotDestroyed,
}

/// A 2/2 creature card with indestructible that prints nothing else.
const AN_IDOL: Plain = Plain { name: "Plain Idol", keywords: &[Keyword::Indestructible], ..A_CREATURE };

/// Garruk, the Veil-Cursed, "−1: Sacrifice a creature. If you do, search
/// your library for a creature card, reveal it, put it into your hand,
/// then shuffle.", with two loyalty counters, or one, under the player
/// `whose` names. They have a creature or two or none, and an artifact;
/// the other player has a creature that is this player's card. Their
/// library is two creature cards, a sorcery card and an instant card, or
/// has no creature card, or no card. The game's random stream stands at
/// `seed`.
///
/// One counter is removed from him as the cost, and nothing is sacrificed
/// yet; he may be gone, by that or by a spell cast in response, and the
/// ability resolves all the same (CR 113.7a). His controller sacrifices a
/// creature they control (701.21a), whoever owns it, and not the artifact
/// nor the creature the other player controls: with one there is nothing
/// to choose, and with two they are asked which as the ability resolves
/// (the ruling of 2011-09-22: "The second ability of Garruk, the
/// Veil-Cursed doesn’t target a creature. However, when that ability
/// resolves, you must sacrifice a creature if you control one."), so
/// "none" is no answer. It is not destroyed: indestructible and a
/// regeneration shield do not save it (701.21a).
///
/// Then they search: they are offered the creature cards in their library
/// and nothing else, and may take none (701.23b); the card taken is in
/// their hand; and the library has been shuffled ([`is_shuffled_from`]),
/// whatever they took and whatever was there to take. With no creature
/// "you do" not, and they do not search or shuffle: the library and the
/// random stream are as they were. Nothing else of the game has changed.
fn garruk_hunts((how, seed, whose): (Hunt, u64, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GarrukRelentless));
    let other = 1 - whose;
    let garruk = the_veil_cursed(&mut state, &registry, card, whose, if how == Hunt::WithHisLastLoyalty { 1 } else { 2 });
    let mut mine = [garruk; 2];
    let creatures = match how {
        Hunt::HasNoCreature => 0,
        Hunt::SacrificesTheFirst | Hunt::SacrificesTheSecond => 2,
        _ => 1,
    };
    for slot in mine.iter_mut().take(creatures) {
        *slot = a_creature_of(&mut state, &mut registry, if how == Hunt::ACreatureThatIsNotDestroyed { AN_IDOL } else { A_CREATURE }, whose);
    }
    match how {
        Hunt::ACreatureTheOtherPlayerOwns => state.get_object_mut(mine[0]).expect("just created").owner = PlayerId(other),
        Hunt::AToken => state.get_object_mut(mine[0]).expect("just created").is_token = true,
        Hunt::ACreatureThatIsNotDestroyed => state.get_object_mut(mine[0]).expect("just created").regeneration_shields = 1,
        _ => {}
    }
    a_permanent(&mut state, &mut registry, Permanent::Artifact, (whose, whose));
    a_permanent(&mut state, &mut registry, Permanent::Creature, (whose, other));
    let kinds: &[Plain] = match how {
        Hunt::HasNoLibrary => &[],
        Hunt::HasNoCreatureCard => &[A_SORCERY_CARD, AN_INSTANT_CARD, A_SORCERY_CARD],
        _ => &[A_SORCERY_CARD, A_HUMAN, AN_INSTANT_CARD, A_STOUT_CREATURE],
    };
    let mut library = [garruk; 4];
    for (slot, kind) in library.iter_mut().zip(kinds) {
        *slot = at_the_bottom_of_the_library(&mut state, &mut registry, *kind, whose);
    }
    let library = &library[..kinds.len()];
    a_library(&mut state, &mut registry, other, 1);
    let spell: Option<(&str, Box<dyn CardBehavior>, ObjectId)> = match how {
        Hunt::IsGoneInResponse => Some(("Geistflame", Box::new(Geistflame), garruk)),
        Hunt::TheCreatureIsGoneInResponse => Some(("Doom Blade", Box::new(DoomBlade), mine[0])),
        _ => None,
    };
    let spell = spell.map(|(name, card, at)| {
        let card = registry.register(card);
        (name, state.create_card(card, PlayerId(other), Zone::Hand, &registry), at)
    });
    state.rng_state = seed;
    let mut expected = everything(&state, &registry);

    is_used(&mut state, &registry, &mut expected, garruk, (HUNTS, None), -1);
    if let Some((name, spell, at)) = spell {
        is_cast_in_response(&mut state, &registry, (name, spell, other), Target::Object(at));
        expected.priority = Some(PlayerId(whose));
        if at == garruk {
            expected.is_buried(garruk, whose);
        } else {
            a_creature_dies(&mut expected, at);
        }
        expected.is_buried(spell, other);
        assert!(the_same(&everything(&state, &registry), &expected));
    }
    assert!(state.rng_state == seed);
    the_top_resolves(&mut state, &registry, &mut expected);

    if matches!(how, Hunt::HasNoCreature | Hunt::TheCreatureIsGoneInResponse) {
        assert!(state.rng_state == seed);
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    }
    let sacrificed = if how == Hunt::SacrificesTheSecond { mine[1] } else { mine[0] };
    if creatures == 2 {
        is_asked_for_one_of(&state, whose, garruk, &mine);
        is_asked(&state, &registry, &mut expected);
        assert!(state.rng_state == seed);
        is_no_answer(&mut state, &registry, ResolvedChoice::ChosenTarget(None));
        is_answered(&mut state, &registry, ResolvedChoice::ChosenTarget(Some(Target::Object(sacrificed))));
    }
    a_creature_dies(&mut expected, sacrificed);

    if matches!(how, Hunt::HasNoCreatureCard | Hunt::HasNoLibrary) {
        is_shuffled_from(&mut state, &mut expected, whose, library, seed);
        nothing_has_triggered(&state, &registry, &expected);
        std::mem::forget((registry, state));
        return;
    }
    let (first, second) = (library[1], library[3]);
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseFromLibrary { options, searcher, destination, tapped, .. }, .. }) => {
            assert!(*player == PlayerId(whose) && *searcher == PlayerId(whose) && *destination == Zone::Hand && !*tapped);
            assert!(options.len() == 2 && options.contains(&first) && options.contains(&second));
        }
        _ => panic!("the engine offers the creature cards"),
    }
    is_asked(&state, &registry, &mut expected);
    is_no_answer(&mut state, &registry, ResolvedChoice::ChosenCard(library[0]));
    match how {
        Hunt::TakesNone => {
            is_answered(&mut state, &registry, ResolvedChoice::ChosenTarget(None));
            is_shuffled_from(&mut state, &mut expected, whose, library, seed);
        }
        _ => {
            let (taken, left) = if how == Hunt::TakesTheOther {
                (second, [library[0], first, library[2]])
            } else {
                (first, [library[0], library[2], second])
            };
            is_answered(&mut state, &registry, ResolvedChoice::ChosenCard(taken));
            expected.of(taken).zone = Zone::Hand;
            expected.players[usize::from(whose)].library[3] = None;
            is_shuffled_from(&mut state, &mut expected, whose, &left, seed);
            if seed == FROM_ELSEWHERE {
                let (now, mut order) = (state.rng_state, left);
                state.rng_state = FROM_THE_START;
                state.shuffle(&mut order);
                assert!(order != state.players[usize::from(whose)].library_order[..]);
                state.rng_state = now;
            }
        }
    }
    if how == Hunt::AToken {
        a_token_is_no_more(&mut expected, sacrificed);
    }
    nothing_has_triggered(&state, &registry, &expected);
    only_these_are_offered(&state, &registry, garruk, &[]);
    std::mem::forget((registry, state));
}

/// Where a game's random stream stands as it begins
/// (`state::default_rng_seed`), and another place. The row that shuffles
/// three cards from the second shows that the first would have put them in
/// another order.
const FROM_THE_START: u64 = 0x2545_F491_4F6C_DD1D;
const FROM_ELSEWHERE: u64 = 0x1234_5678;

through_the_stack! {
    garruk_relentless_transformed_sacrifices_his_controllers_creature_to_find_a_creature_card: garruk_hunts((Hunt::TakesTheFirst, FROM_THE_START, 0));
    garruk_relentless_transformed_shuffles_another_way_from_another_seed: garruk_hunts((Hunt::TakesTheFirst, FROM_ELSEWHERE, 0));
    garruk_relentless_of_the_second_player_transformed_sacrifices_their_creature_to_find_a_creature_card: garruk_hunts((Hunt::TakesTheFirst, FROM_THE_START, 1));
    garruk_relentless_transformed_finds_the_other_creature_card_his_controller_chooses: garruk_hunts((Hunt::TakesTheOther, FROM_THE_START, 0));
    garruk_relentless_transformed_whose_controller_takes_no_card_only_shuffles: garruk_hunts((Hunt::TakesNone, FROM_THE_START, 0));
    garruk_relentless_transformed_with_no_creature_card_in_the_library_only_shuffles: garruk_hunts((Hunt::HasNoCreatureCard, FROM_ELSEWHERE, 0));
    garruk_relentless_transformed_searches_an_empty_library_for_the_sacrifice: garruk_hunts((Hunt::HasNoLibrary, FROM_THE_START, 0));
    garruk_relentless_transformed_sacrifices_the_first_of_two_creatures_as_his_controller_chooses: garruk_hunts((Hunt::SacrificesTheFirst, FROM_THE_START, 0));
    garruk_relentless_transformed_sacrifices_the_second_of_two_creatures_as_his_controller_chooses: garruk_hunts((Hunt::SacrificesTheSecond, FROM_THE_START, 1));
    garruk_relentless_transformed_with_no_creature_to_sacrifice_does_not_search: garruk_hunts((Hunt::HasNoCreature, FROM_THE_START, 0));
    garruk_relentless_transformed_dies_of_his_last_loyalty_and_still_finds_a_creature_card: garruk_hunts((Hunt::WithHisLastLoyalty, FROM_THE_START, 0));
    garruk_relentless_transformed_gone_in_response_still_finds_a_creature_card: garruk_hunts((Hunt::IsGoneInResponse, FROM_THE_START, 0));
    garruk_relentless_transformed_does_not_search_once_the_only_creature_is_gone: garruk_hunts((Hunt::TheCreatureIsGoneInResponse, FROM_THE_START, 0));
    garruk_relentless_transformed_sacrifices_a_creature_the_other_player_owns: garruk_hunts((Hunt::ACreatureTheOtherPlayerOwns, FROM_THE_START, 0));
    garruk_relentless_transformed_sacrifices_a_token: garruk_hunts((Hunt::AToken, FROM_THE_START, 0));
    garruk_relentless_transformed_sacrifices_a_creature_that_would_not_be_destroyed: garruk_hunts((Hunt::ACreatureThatIsNotDestroyed, FROM_THE_START, 0));
}

/// How a row of [`garruk_overruns`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Overrun {
    /// It resolves, and no more.
    Resolves,
    /// Its controller then casts a creature card.
    ThenACreatureEnters,
    /// Its controller then casts Traitorous Blood ("Gain control of target
    /// creature until end of turn. Untap it. It gains trample and haste
    /// until end of turn.") at the other player's creature.
    ThenACreatureChangesSides,
    /// The other player then casts Doom Blade at one of the creatures.
    ThenACreatureDies,
    /// The other player casts Doom Blade at one of the creatures with the
    /// ability on the stack.
    ACreatureDiesInResponse,
    /// It is activated in the second main phase, and the turn ends.
    ThenTheTurnEnds,
}

/// `creature` has trample if `tramples`, and no other keyword.
fn has_only_trample(state: &GameState, registry: &CardRegistry, creature: ObjectId, tramples: bool) {
    for keyword in Keyword::ALL {
        assert!(state.has_keyword(creature, keyword, registry) == (tramples && keyword == Keyword::Trample));
    }
}

/// Garruk, the Veil-Cursed, "−3: Creatures you control gain trample and
/// get +X/+X until end of turn, where X is the number of creature cards in
/// your graveyard.", with `loyalty` loyalty counters under the player
/// `whose` names, in whose graveyard are `cards` creature cards and a
/// sorcery card; two creature cards are in the other player's. This player
/// controls a 2/2 and a 2/6 that is the other player's card; the other
/// player a 2/2, and a 2/2 that is this player's card.
///
/// Three counters are removed from him as the cost, and each player passes
/// and it resolves, he being there or, with none left, in the graveyard
/// (CR 113.7a): each creature this player controls gets +1/+1 for each
/// creature card in their graveyard, and not for the sorcery card nor for
/// the other player's, and has trample, with none there as well; and the
/// other player's creatures are as they were.
///
/// The number is counted as the ability resolves (608.2h; the ruling of
/// 2011-09-22: "The number of creature cards in your graveyard is counted
/// when the third ability of Garruk, the Veil-Cursed resolves. Once the
/// ability resolves, the bonus doesn’t change if that number changes later
/// in the turn."): a creature that dies in response is one more, and one
/// that dies after is not. Only the creatures they control then get it
/// (611.2c; the same day's "Only creatures you control when the third
/// ability of Garruk, the Veil-Cursed resolves will receive the bonus.
/// Creatures that enter or that you gain control of later in the turn
/// won’t be affected."): a creature they cast after is the 2/2 it prints,
/// and one they gain control of after the 2/2 it was. It ends with the
/// turn (514.2): in the next upkeep each is as it was before. Nothing else
/// of the game has changed.
fn garruk_overruns((how, cards, loyalty, whose): (Overrun, usize, u32, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GarrukRelentless));
    let other = 1 - whose;
    let garruk = the_veil_cursed(&mut state, &registry, card, whose, loyalty);
    let first = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let second = a_creature_of(&mut state, &mut registry, A_STOUT_CREATURE, whose);
    state.get_object_mut(second).expect("just created").owner = PlayerId(other);
    let theirs = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    let away = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    state.get_object_mut(away).expect("just created").owner = PlayerId(whose);
    for _ in 0..cards {
        in_the_graveyard(&mut state, &mut registry, A_CREATURE, whose);
    }
    in_the_graveyard(&mut state, &mut registry, A_SORCERY_CARD, whose);
    in_the_graveyard(&mut state, &mut registry, A_CREATURE, other);
    in_the_graveyard(&mut state, &mut registry, A_CREATURE, other);
    let hand = match how {
        Overrun::ThenACreatureEnters => a_card_of(&mut state, &mut registry, A_CREATURE, whose, Zone::Hand),
        Overrun::ThenACreatureChangesSides => {
            let blood = registry.register(Box::new(TraitorousBlood));
            state.create_card(blood, PlayerId(whose), Zone::Hand, &registry)
        }
        Overrun::ThenACreatureDies | Overrun::ACreatureDiesInResponse => {
            let blade = registry.register(Box::new(DoomBlade));
            state.create_card(blade, PlayerId(other), Zone::Hand, &registry)
        }
        _ => garruk,
    };
    if how == Overrun::ThenTheTurnEnds {
        state.is_first_turn = false;
        state.step = Step::PostcombatMain;
    }
    let mut expected = everything(&state, &registry);

    is_used(&mut state, &registry, &mut expected, garruk, (OVERRUNS, None), -3);
    let mut x = i32::try_from(cards).expect("a few");
    if how == Overrun::ACreatureDiesInResponse {
        is_cast_in_response(&mut state, &registry, ("Doom Blade", hand, other), Target::Object(first));
        a_creature_dies(&mut expected, first);
        expected.is_buried(hand, other);
        expected.priority = Some(PlayerId(whose));
        assert!(the_same(&everything(&state, &registry), &expected));
        x += 1;
    }
    the_top_resolves(&mut state, &registry, &mut expected);

    if how != Overrun::ACreatureDiesInResponse {
        let seen = expected.of(first);
        (seen.power_now, seen.toughness_now) = (Some(2 + x), Some(2 + x));
        has_only_trample(&state, &registry, first, true);
    }
    let seen = expected.of(second);
    (seen.power_now, seen.toughness_now) = (Some(2 + x), Some(6 + x));
    has_only_trample(&state, &registry, second, true);
    has_only_trample(&state, &registry, theirs, false);
    has_only_trample(&state, &registry, away, false);
    // How many effects the engine keeps for it is its own affair: what they
    // do is above.
    expected.effects_until_end_of_turn = state.until_end_of_turn.len();
    nothing_has_triggered(&state, &registry, &expected);

    match how {
        Overrun::ThenACreatureEnters => {
            mana_for_symbols(&mut state, PlayerId(whose), TWO);
            casts(&mut state, &registry, hand, Vec::new());
            all_pass(&mut state, &registry);
            let seen = expected.of(hand);
            (seen.zone, seen.sick, seen.power_now, seen.toughness_now) = (Zone::Battlefield, true, Some(2), Some(2));
            has_only_trample(&state, &registry, hand, false);
        }
        Overrun::ThenACreatureChangesSides => {
            is_cast_in_response(&mut state, &registry, ("Traitorous Blood", hand, whose), Target::Object(theirs));
            let seen = expected.of(theirs);
            (seen.controller, seen.sick) = (PlayerId(whose), true);
            expected.is_buried(hand, whose);
            expected.effects_until_end_of_turn = state.until_end_of_turn.len();
        }
        Overrun::ThenACreatureDies => {
            is_cast_in_response(&mut state, &registry, ("Doom Blade", hand, other), Target::Object(first));
            a_creature_dies(&mut expected, first);
            expected.is_buried(hand, other);
            expected.effects_until_end_of_turn = state.until_end_of_turn.len();
        }
        Overrun::ThenTheTurnEnds => {
            the_step_ends(&mut state, &registry, Step::EndStep);
            to_the_next_decision(&mut state, &registry);
            the_upkeep_begins(&mut state, &registry, &mut expected, other);
            let seen = expected.of(first);
            (seen.power_now, seen.toughness_now) = (Some(2), Some(2));
            let seen = expected.of(second);
            (seen.power_now, seen.toughness_now) = (Some(2), Some(6));
            has_only_trample(&state, &registry, first, false);
            has_only_trample(&state, &registry, second, false);
            expected.effects_until_end_of_turn = 0;
        }
        _ => {}
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    garruk_relentless_transformed_gives_trample_and_one_for_the_creature_card_in_the_graveyard: garruk_overruns((Overrun::Resolves, 1, 3, 0));
    garruk_relentless_of_the_second_player_transformed_gives_trample_and_two_for_two_creature_cards: garruk_overruns((Overrun::Resolves, 2, 4, 1));
    garruk_relentless_transformed_gives_only_trample_with_no_creature_card_in_the_graveyard: garruk_overruns((Overrun::Resolves, 0, 5, 0));
    garruk_relentless_transformed_gives_a_creature_that_enters_later_nothing: garruk_overruns((Overrun::ThenACreatureEnters, 1, 4, 0));
    garruk_relentless_transformed_gives_a_creature_that_changes_sides_later_nothing: garruk_overruns((Overrun::ThenACreatureChangesSides, 1, 4, 0));
    garruk_relentless_transformed_gives_no_more_for_a_creature_card_that_comes_later: garruk_overruns((Overrun::ThenACreatureDies, 1, 4, 0));
    garruk_relentless_transformed_counts_the_creature_cards_as_the_ability_resolves: garruk_overruns((Overrun::ACreatureDiesInResponse, 1, 3, 0));
    garruk_relentless_transformed_gives_trample_and_more_only_until_the_turn_ends: garruk_overruns((Overrun::ThenTheTurnEnds, 2, 4, 0));
}
