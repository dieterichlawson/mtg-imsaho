//! What a planeswalker's text does, by hand: its loyalty abilities ("0:
//! Create a 2/2 green Wolf creature token.", "+1: Each player discards a
//! card.") and Garruk Relentless's "When Garruk has two or fewer loyalty
//! counters on him, transform him."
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
//! Veil-Cursed's [`A_BLACK_WOLF`], [`HUNTS`] and [`OVERRUNS`], Liliana of
//! the Veil's [`DISCARDS`], [`A_SACRIFICE`] and [`TWO_PILES`]. That the
//! number is the ability the row says is what the row shows of it.

use super::abilities::{comes_to_have_priority, has_priority_in_a_main_phase_of, is_activated, the_top_resolves, A_BRUTE};
use super::combat::{a_creature_of, at_the_beginning_of_combat_of, attacks_the_planeswalker_with, combat_damage_is_dealt, A_BARRIER, A_GIANT, A_WHELP};
use super::dies::{are_new_tokens, fight, is_shuffled_from};
use super::enters::{in_the_graveyard, its_trigger_resolves, A_CREATURE, A_HUMAN, A_STOUT_CREATURE};
use super::rules::{attacks_with, blocks_with, the_step_ends};
use super::steps::{its_trigger_waits, nothing_has_triggered, on_the_battlefield, the_upkeep_begins};
use super::*;
use crate::actions::ResolvedChoice;
use crate::cards::isd::{abattoir_ghoul::AbattoirGhoul, garruk_relentless::GarrukRelentless, geistflame::Geistflame, liliana_of_the_veil::LilianaOfTheVeil};
use crate::cards::isd::{mayor_of_avabruck::MayorOfAvabruck, spectral_flight::SpectralFlight, unruly_mob::UnrulyMob, witchbane_orb::WitchbaneOrb};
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
/// "+1: Each player discards a card."
const DISCARDS: usize = 0;
/// "−2: Target player sacrifices a creature."
const A_SACRIFICE: usize = 1;
/// "−6: Separate all permanents target player controls into two piles.
/// That player sacrifices all permanents in the pile of their choice."
const TWO_PILES: usize = 2;

/// A creature with power −1, as a card may print or an effect leave it.
pub(super) const A_WRAITH: Plain = Plain { name: "Plain Wraith", power: Some(-1), toughness: Some(5), ..A_CREATURE };
/// A 2/2 creature card with hexproof that prints nothing else.
pub(super) const A_HERMIT: Plain = Plain { name: "Plain Hermit", keywords: &[Keyword::Hexproof], ..A_CREATURE };
/// A 2/2 creature card with lifelink that prints nothing else.
pub(super) const A_HEALER: Plain = Plain { name: "Plain Healer", keywords: &[Keyword::Lifelink], ..A_CREATURE };

/// A 2/2 artifact creature card that prints nothing else: a creature card,
/// and a creature, like any other.
pub(super) const AN_AUTOMATON: Plain = Plain { name: "Plain Automaton", types: &[CardType::Artifact, CardType::Creature], ..A_CREATURE };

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
/// first ability is offered at each creature, whoever controls it and an
/// artifact creature among them, unless it is the other player's and has
/// hexproof (CR 702.11b), and at nothing else, and his second once, with no
/// target ([`only_these_are_offered`]); and the first, played all the same
/// at that creature, an artifact, an enchantment, a land, a planeswalker,
/// Garruk himself, a player or no target, is not activated
/// ([`is_not_used`]; CR 115.1, 602.2b, 601.2c).
fn garruk_fights_only_a_creature(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(GarrukRelentless));
    let other = 1 - whose;
    let garruk = a_walker(&mut state, &registry, card, whose, 3);
    let yours = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let theirs = a_creature_of(&mut state, &mut registry, AN_AUTOMATON, other);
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

/// `token`'s name is `name`: "If the spell or ability doesn’t specify the
/// name of the token, its name is the same as its subtype(s) plus the word
/// “Token.”" (CR 111.4)
fn is_named(state: &GameState, registry: &CardRegistry, token: ObjectId, name: &str) {
    let its = state.name_of(token, registry);
    assert!(its == name);
    std::mem::forget(its);
}

/// Garruk Relentless, "0: Create a 2/2 green Wolf creature token.", with
/// `loyalty` loyalty counters under the player `whose` names, a creature of
/// each player's beside him. The ability costs no counter, and each player
/// passes and it resolves: one new permanent, a token, is a 2/2 green Wolf
/// creature with no keyword under his controller (CR 111.2), named Wolf
/// Token ([`is_named`]), and nothing else of the game has changed. None of
/// his abilities is offered again this turn (606.3).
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
    is_named(&state, &registry, ObjectId(last.0 + 1), "Wolf Token");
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
/// one new permanent, a token, is a 1/1 black Wolf creature with deathtouch
/// and no other keyword under his controller, named Wolf Token
/// ([`is_named`]), and nothing else of the game has changed. He has not
/// transformed back, and his abilities are not offered again this turn
/// (606.3).
fn garruk_makes_a_black_wolf((loyalty, whose): (u32, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GarrukRelentless));
    let garruk = the_veil_cursed(&mut state, &registry, card, whose, loyalty);
    a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let last = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    let mut expected = everything(&state, &registry);

    is_used(&mut state, &registry, &mut expected, garruk, (A_BLACK_WOLF, None), 1);
    the_top_resolves(&mut state, &registry, &mut expected);

    are_new_tokens(&state, &registry, &mut expected, (last, 1, whose), (1, 1), Color::Black, "Wolf", &[Keyword::Deathtouch]);
    is_named(&state, &registry, ObjectId(last.0 + 1), "Wolf Token");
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
pub(super) fn is_no_answer(state: &mut GameState, registry: &CardRegistry, choice: ResolvedChoice) {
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
    /// The same, and he is the other player's card.
    IsTheOtherPlayersCard,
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

/// Whether the log every seat is sent names the card `card`: how the
/// engine shows a card to all players (CR 701.20a), and what it must not
/// do of a card in a hidden zone (400.2). A proof has no log to read, it
/// being taken out, so a row asks this only run as a test.
#[cfg(not(kani))]
fn is_named_to_all(state: &GameState, card: ObjectId) -> bool {
    let name = state.obj_name(card);
    state.game_log.iter().any(|line| line.level > crate::state::LogLevel::Private && line.message.contains(&name))
}

/// A 2/2 creature card with indestructible that prints nothing else.
const AN_IDOL: Plain = Plain { name: "Plain Idol", keywords: &[Keyword::Indestructible], ..A_CREATURE };

/// Garruk, the Veil-Cursed, "−1: Sacrifice a creature. If you do, search
/// your library for a creature card, reveal it, put it into your hand, then
/// shuffle.", with two loyalty counters, or one, under the player `whose`
/// names. They have a creature or two or none, and an artifact; the other
/// player has a creature that is this player's card. Their library is two
/// creature cards, the second an artifact creature card, a sorcery card and
/// an instant card, or has no creature card, or no card. The game's random
/// stream stands at `seed`.
///
/// One counter is removed from him as the cost, and nothing is sacrificed
/// yet; he may be gone, by that or by a spell cast in response, and the
/// ability resolves all the same (CR 113.7a). "You" is the player who
/// activated it (109.5), whoever's card he is. They sacrifice a creature
/// they control (701.21a), whoever owns it, and not the artifact nor the
/// creature the other player controls: with one there is nothing to choose,
/// and with two they are asked which as the ability resolves (the ruling of
/// 2011-09-22: "The second ability of Garruk, the Veil-Cursed doesn’t
/// target a creature. However, when that ability resolves, you must
/// sacrifice a creature if you control one."), so "none" is no answer. It
/// is not destroyed: indestructible and a regeneration shield do not save
/// it (701.21a).
///
/// Then they search: they are offered the creature cards in their library
/// and nothing else, and may take none (701.23b); the card taken is
/// revealed ([`is_named_to_all`]) and in their hand; and the library has
/// been shuffled ([`is_shuffled_from`]), whatever they took and whatever
/// was there to take. No card is shown that was not taken. With no creature
/// "you do" not, and they do not search or shuffle: the library and the
/// random stream are as they were. Nothing else of the game has changed.
fn garruk_hunts((how, seed, whose): (Hunt, u64, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GarrukRelentless));
    let other = 1 - whose;
    let garruk = the_veil_cursed(&mut state, &registry, card, whose, if matches!(how, Hunt::WithHisLastLoyalty | Hunt::IsTheOtherPlayersCard) { 1 } else { 2 });
    if how == Hunt::IsTheOtherPlayersCard {
        state.get_object_mut(garruk).expect("an object").owner = PlayerId(other);
    }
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
        _ => &[A_SORCERY_CARD, A_HUMAN, AN_INSTANT_CARD, AN_AUTOMATON],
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
            #[cfg(not(kani))]
            for card in library {
                assert!(!is_named_to_all(&state, *card));
            }
        }
        _ => {
            let (taken, left) = if how == Hunt::TakesTheOther {
                (second, [library[0], first, library[2]])
            } else {
                (first, [library[0], library[2], second])
            };
            is_answered(&mut state, &registry, ResolvedChoice::ChosenCard(taken));
            #[cfg(not(kani))]
            {
                assert!(is_named_to_all(&state, taken));
                for card in left {
                    assert!(!is_named_to_all(&state, card));
                }
            }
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
    garruk_relentless_transformed_finds_a_card_for_his_controller_though_he_is_the_other_players: garruk_hunts((Hunt::IsTheOtherPlayersCard, FROM_THE_START, 0));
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

/// Garruk, the Veil-Cursed, "−3: Creatures you control gain trample and get
/// +X/+X until end of turn, where X is the number of creature cards in your
/// graveyard.", with `loyalty` loyalty counters under the player `whose`
/// names, in whose graveyard are `cards` creature cards, the first an
/// artifact creature card, and a sorcery card; two creature cards are in
/// the other player's. This player controls a 2/2 and a 2/6 that is a token
/// and the other player's; the other player a 2/2, and a 2/2 that is this
/// player's card.
///
/// Three counters are removed from him as the cost, and each player passes
/// and it resolves, he being there or, with none left, in the graveyard
/// (CR 113.7a): each creature this player controls gets +1/+1 for each
/// creature card in their graveyard, and not for the sorcery card nor for
/// the other player's, and has trample, with none there as well; and the
/// other player's creatures are as they were, and so is Garruk, a
/// permanent they control that is no creature.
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
/// and one they gain control of after the 2/2 it was. It ends in the
/// cleanup step (514.2) and not before: in the end step each has it still,
/// and in the next upkeep each is as it was before. Nothing else of the
/// game has changed.
fn garruk_overruns((how, cards, loyalty, whose): (Overrun, usize, u32, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GarrukRelentless));
    let other = 1 - whose;
    let garruk = the_veil_cursed(&mut state, &registry, card, whose, loyalty);
    let first = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let second = a_creature_of(&mut state, &mut registry, A_STOUT_CREATURE, whose);
    let token = state.get_object_mut(second).expect("just created");
    (token.owner, token.is_token) = (PlayerId(other), true);
    let theirs = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    let away = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    state.get_object_mut(away).expect("just created").owner = PlayerId(whose);
    for i in 0..cards {
        in_the_graveyard(&mut state, &mut registry, if i == 0 { AN_AUTOMATON } else { A_CREATURE }, whose);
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
    if loyalty > 3 {
        garruk_is(&state, &registry, garruk, true, loyalty - 3);
    }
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
            expected.step = Step::EndStep;
            nothing_has_triggered(&state, &registry, &expected);
            has_only_trample(&state, &registry, first, true);
            has_only_trample(&state, &registry, second, true);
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

/// The three planeswalker faces these rows are of.
#[derive(Clone, Copy, PartialEq)]
enum Walker {
    GarrukRelentless,
    /// Garruk, the Veil-Cursed.
    TheVeilCursed,
    Liliana,
}

/// `walker` on the battlefield under the player `whose` names, in their
/// main phase with priority, with `loyalty` loyalty counters.
fn a_board_with(walker: Walker, loyalty: u32, whose: u8) -> (CardRegistry, GameState, ObjectId) {
    let (registry, mut state, card) = board(if walker == Walker::Liliana { Box::new(LilianaOfTheVeil) } else { Box::new(GarrukRelentless) });
    let id = if walker == Walker::TheVeilCursed {
        the_veil_cursed(&mut state, &registry, card, whose, loyalty)
    } else {
        a_walker(&mut state, &registry, card, whose, loyalty)
    };
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    (registry, state, id)
}

/// Every loyalty ability of `walker`, where no creature is on the
/// battlefield, that a player with `loyalty` loyalty counters on it may
/// activate: those that cost no more counters than that (CR 606.6), one at
/// each player where a player is its target. Garruk Relentless's first has
/// no creature to be aimed at.
fn its_abilities(walker: Walker, loyalty: u32) -> &'static [(usize, Option<Target>)] {
    const FIRST: Option<Target> = Some(Target::Player(PlayerId(0)));
    const SECOND: Option<Target> = Some(Target::Player(PlayerId(1)));
    match walker {
        Walker::GarrukRelentless => &[(A_WOLF, None)],
        Walker::TheVeilCursed if loyalty < 3 => &[(A_BLACK_WOLF, None), (HUNTS, None)],
        Walker::TheVeilCursed => &[(A_BLACK_WOLF, None), (HUNTS, None), (OVERRUNS, None)],
        Walker::Liliana => match loyalty {
            0 | 1 => &[(DISCARDS, None)],
            2..=5 => &[(DISCARDS, None), (A_SACRIFICE, FIRST), (A_SACRIFICE, SECOND)],
            _ => &[(DISCARDS, None), (A_SACRIFICE, FIRST), (A_SACRIFICE, SECOND), (TWO_PILES, FIRST), (TWO_PILES, SECOND)],
        },
    }
}

/// The planeswalker `walker` names, with `loyalty` loyalty counters under
/// the player `whose` names in their main phase, no creature in the game:
/// they are offered its abilities that cost no more counters than it has,
/// and no other; and one that costs more, played all the same, is not
/// activated (CR 606.6: "A loyalty ability with a negative loyalty cost",
/// here −2, −3 or −6, "can’t be activated unless the permanent has at
/// least that many loyalty counters on it.").
fn costs_no_more_loyalty_than_there_is((walker, loyalty, whose): (Walker, u32, u8)) {
    let (registry, mut state, id) = a_board_with(walker, loyalty, whose);
    let offered = its_abilities(walker, loyalty);
    only_these_are_offered(&state, &registry, id, offered);
    for ability in &its_abilities(walker, 7)[offered.len()..] {
        is_not_used(&mut state, &registry, id, ability.clone());
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    garruk_relentless_transformed_with_one_loyalty_does_not_pay_three: costs_no_more_loyalty_than_there_is((Walker::TheVeilCursed, 1, 0));
    garruk_relentless_transformed_with_two_loyalty_does_not_pay_three: costs_no_more_loyalty_than_there_is((Walker::TheVeilCursed, 2, 1));
    garruk_relentless_transformed_with_three_loyalty_has_each_ability: costs_no_more_loyalty_than_there_is((Walker::TheVeilCursed, 3, 0));
    liliana_of_the_veil_with_one_loyalty_does_not_pay_two: costs_no_more_loyalty_than_there_is((Walker::Liliana, 1, 0));
    liliana_of_the_veil_with_two_loyalty_pays_two_and_not_six: costs_no_more_loyalty_than_there_is((Walker::Liliana, 2, 1));
    liliana_of_the_veil_with_five_loyalty_does_not_pay_six: costs_no_more_loyalty_than_there_is((Walker::Liliana, 5, 0));
    liliana_of_the_veil_with_six_loyalty_has_each_ability: costs_no_more_loyalty_than_there_is((Walker::Liliana, 6, 0));
}

/// When its controller, or the other player, would use a planeswalker's
/// ability.
#[derive(Clone, Copy, PartialEq)]
enum When {
    /// Its controller, in another step of their turn than a main phase.
    InTheirOwn(Step),
    /// Its controller, in the other player's main phase.
    InTheOtherPlayersTurn,
    /// Its controller, in their main phase with a spell of theirs on the
    /// stack.
    WithASpellOnTheStack,
    /// Its controller's opponent, in their own main phase.
    ByTheOtherPlayer,
}

/// The planeswalker `walker` names, with enough loyalty counters for each
/// ability it has, under the player `whose` names. The player with
/// priority at the time `when` names is offered none of its abilities, and
/// one played all the same is not activated: "A player may activate a
/// loyalty ability of a permanent they control any time they have priority
/// and the stack is empty during a main phase of their turn, but only if
/// no player has previously activated a loyalty ability of that permanent
/// that turn." (CR 606.3)
fn is_not_used_at_another_time((walker, when, whose): (Walker, When, u8)) {
    let (mut registry, mut state, id) = a_board_with(walker, 7, whose);
    let other = 1 - whose;
    match when {
        When::InTheirOwn(step) => state.step = step,
        When::InTheOtherPlayersTurn => has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), other),
        When::ByTheOtherPlayer => has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(other), other),
        When::WithASpellOnTheStack => {
            let card = registry.register(Box::new(Geistflame));
            let spell = state.create_card(card, PlayerId(whose), Zone::Hand, &registry);
            mana_for_symbols(&mut state, PlayerId(whose), oracle::cost("Geistflame"));
            casts(&mut state, &registry, spell, vec![Target::Player(PlayerId(other))]);
        }
    }
    assert!(state.priority_player == Some(PlayerId(if when == When::ByTheOtherPlayer { other } else { whose })));
    only_these_are_offered(&state, &registry, id, &[]);
    for ability in its_abilities(walker, 7) {
        is_not_used(&mut state, &registry, id, ability.clone());
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    garruk_relentless_is_not_used_in_his_controllers_upkeep: is_not_used_at_another_time((Walker::GarrukRelentless, When::InTheirOwn(Step::Upkeep), 0));
    garruk_relentless_is_not_used_in_his_controllers_draw_step: is_not_used_at_another_time((Walker::GarrukRelentless, When::InTheirOwn(Step::Draw), 0));
    garruk_relentless_is_not_used_in_combat: is_not_used_at_another_time((Walker::GarrukRelentless, When::InTheirOwn(Step::BeginCombat), 0));
    garruk_relentless_is_not_used_in_his_controllers_end_step: is_not_used_at_another_time((Walker::GarrukRelentless, When::InTheirOwn(Step::EndStep), 1));
    garruk_relentless_is_not_used_in_the_other_players_turn: is_not_used_at_another_time((Walker::GarrukRelentless, When::InTheOtherPlayersTurn, 0));
    garruk_relentless_is_not_used_with_a_spell_on_the_stack: is_not_used_at_another_time((Walker::GarrukRelentless, When::WithASpellOnTheStack, 0));
    garruk_relentless_is_not_used_by_the_other_player: is_not_used_at_another_time((Walker::GarrukRelentless, When::ByTheOtherPlayer, 0));
    garruk_relentless_transformed_is_not_used_in_his_controllers_upkeep: is_not_used_at_another_time((Walker::TheVeilCursed, When::InTheirOwn(Step::Upkeep), 0));
    garruk_relentless_transformed_is_not_used_in_his_controllers_end_step: is_not_used_at_another_time((Walker::TheVeilCursed, When::InTheirOwn(Step::EndStep), 0));
    garruk_relentless_transformed_is_not_used_in_the_other_players_turn: is_not_used_at_another_time((Walker::TheVeilCursed, When::InTheOtherPlayersTurn, 0));
    garruk_relentless_transformed_is_not_used_with_a_spell_on_the_stack: is_not_used_at_another_time((Walker::TheVeilCursed, When::WithASpellOnTheStack, 0));
    garruk_relentless_transformed_is_not_used_by_the_other_player: is_not_used_at_another_time((Walker::TheVeilCursed, When::ByTheOtherPlayer, 1));
    liliana_of_the_veil_is_not_used_in_her_controllers_upkeep: is_not_used_at_another_time((Walker::Liliana, When::InTheirOwn(Step::Upkeep), 0));
    liliana_of_the_veil_is_not_used_in_her_controllers_draw_step: is_not_used_at_another_time((Walker::Liliana, When::InTheirOwn(Step::Draw), 1));
    liliana_of_the_veil_is_not_used_in_combat: is_not_used_at_another_time((Walker::Liliana, When::InTheirOwn(Step::EndCombat), 0));
    liliana_of_the_veil_is_not_used_in_her_controllers_end_step: is_not_used_at_another_time((Walker::Liliana, When::InTheirOwn(Step::EndStep), 0));
    liliana_of_the_veil_is_not_used_in_the_other_players_turn: is_not_used_at_another_time((Walker::Liliana, When::InTheOtherPlayersTurn, 0));
    liliana_of_the_veil_is_not_used_with_a_spell_on_the_stack: is_not_used_at_another_time((Walker::Liliana, When::WithASpellOnTheStack, 0));
    liliana_of_the_veil_is_not_used_by_the_other_player: is_not_used_at_another_time((Walker::Liliana, When::ByTheOtherPlayer, 0));
}

/// The planeswalker `walker` names under the player `whose` names, in
/// their second main phase with three loyalty counters, no creature in the
/// game, no card in either hand and one card in each library. They are
/// offered each of its abilities there too (CR 606.3), and use the second:
/// Garruk Relentless's Wolf, Garruk, the Veil-Cursed's sacrifice, with no
/// creature, or Liliana's, at a player with none. It resolves, and no
/// ability of its is offered again: one played all the same is not
/// activated, "if no player has previously activated a loyalty ability of
/// that permanent that turn".
///
/// The turn ends, the other player has their whole turn, each player
/// passing in each step and no creature attacking, and in their next main
/// phase the abilities are offered once more, those its loyalty pays for,
/// and one is used.
fn is_used_once_each_turn((walker, whose): (Walker, u8)) {
    let (mut registry, mut state, id) = a_board_with(walker, 3, whose);
    a_library(&mut state, &mut registry, 0, 1);
    a_library(&mut state, &mut registry, 1, 1);
    state.is_first_turn = false;
    state.step = Step::PostcombatMain;
    let mut expected = everything(&state, &registry);
    let last = ObjectId(state.objects.len() as u64);
    only_these_are_offered(&state, &registry, id, its_abilities(walker, 3));

    let (second, cost) = match walker {
        Walker::GarrukRelentless => ((A_WOLF, None), 0),
        Walker::TheVeilCursed => ((HUNTS, None), -1),
        Walker::Liliana => ((A_SACRIFICE, Some(Target::Player(PlayerId(whose)))), -2),
    };
    is_used(&mut state, &registry, &mut expected, id, second, cost);
    the_top_resolves(&mut state, &registry, &mut expected);
    if walker == Walker::GarrukRelentless {
        are_new_tokens(&state, &registry, &mut expected, (last, 1, whose), (2, 2), Color::Green, "Wolf", &[]);
    }
    nothing_has_triggered(&state, &registry, &expected);
    only_these_are_offered(&state, &registry, id, &[]);
    for ability in its_abilities(walker, 1) {
        is_not_used(&mut state, &registry, id, ability.clone());
    }

    let turn = state.turn_number;
    for _ in 0..25 {
        if state.turn_number == turn + 2 && state.step == Step::PrecombatMain {
            break;
        }
        if matches!(state.awaiting_action, Some(AwaitingAction::DeclareAttackers)) {
            attacks_with(&mut state, &registry, &[]);
        } else {
            play(&mut state, &registry, &Action::PassPriority);
        }
        to_the_next_decision(&mut state, &registry);
    }
    assert!(state.turn_number == turn + 2 && state.step == Step::PrecombatMain && state.active_player == PlayerId(whose));
    let loyalty = 3 - u32::try_from(-cost).expect("0 or more");
    if walker == Walker::GarrukRelentless {
        // There is a creature now, to aim his first at.
        only_these_are_offered(&state, &registry, id, &[(FIGHTS, Some(Target::Object(ObjectId(last.0 + 1)))), (A_WOLF, None)]);
    } else {
        only_these_are_offered(&state, &registry, id, its_abilities(walker, loyalty));
    }
    let mut expected = everything(&state, &registry);
    let (first, cost) = match walker {
        Walker::GarrukRelentless => ((A_WOLF, None), 0),
        Walker::TheVeilCursed => ((A_BLACK_WOLF, None), 1),
        Walker::Liliana => ((DISCARDS, None), 1),
    };
    is_used(&mut state, &registry, &mut expected, id, first, cost);
    std::mem::forget((registry, state));
}

through_the_stack! {
    garruk_relentless_is_used_once_in_a_turn_and_again_in_the_next: is_used_once_each_turn((Walker::GarrukRelentless, 0));
    garruk_relentless_transformed_is_used_once_in_a_turn_and_again_in_the_next: is_used_once_each_turn((Walker::TheVeilCursed, 1));
    liliana_of_the_veil_is_used_once_in_a_turn_and_again_in_the_next: is_used_once_each_turn((Walker::Liliana, 0));
}

/// The card of `walker` cast by the player `by` names for the cost the
/// Oracle prints, and each player passes: it is on the battlefield under
/// them with three loyalty counters. A planeswalker needs no turn under
/// their control for its abilities (CR 302.6 is of creatures): they are
/// offered at once, and Garruk Relentless makes his Wolf, or each player
/// discards for Liliana, the turn it came. Nothing else of the game has
/// changed.
fn is_used_the_turn_it_is_cast((walker, by): (Walker, u8)) {
    let (mut registry, mut state, card) = board(if walker == Walker::Liliana { Box::new(LilianaOfTheVeil) } else { Box::new(GarrukRelentless) });
    let id = state.create_card(card, PlayerId(by), Zone::Hand, &registry);
    let last = a_card_in(&mut state, &mut registry, 1 - by, Zone::Hand, true);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(by), by);
    let mut expected = everything(&state, &registry);

    mana_for_symbols(&mut state, PlayerId(by), oracle::cost(if walker == Walker::Liliana { "Liliana of the Veil" } else { "Garruk Relentless" }));
    casts(&mut state, &registry, id, Vec::new());
    all_pass(&mut state, &registry);
    let seen = expected.of(id);
    (seen.zone, seen.sick, seen.counters) = (Zone::Battlefield, true, 3);
    nothing_has_triggered(&state, &registry, &expected);
    only_these_are_offered(&state, &registry, id, its_abilities(walker, 3));

    if walker == Walker::Liliana {
        is_used(&mut state, &registry, &mut expected, id, (DISCARDS, None), 1);
        the_top_resolves(&mut state, &registry, &mut expected);
        expected.is_buried(last, 1 - by);
    } else {
        is_used(&mut state, &registry, &mut expected, id, (A_WOLF, None), 0);
        the_top_resolves(&mut state, &registry, &mut expected);
        are_new_tokens(&state, &registry, &mut expected, (last, 1, by), (2, 2), Color::Green, "Wolf", &[]);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// Garruk Relentless and Liliana of the Veil under the player `whose`
/// names. They use Garruk's second ability, and it resolves; none of his
/// is offered again, and Liliana's are all the same, each planeswalker's
/// own once a turn (CR 606.3: "a loyalty ability of that permanent"): they
/// use her first, which costs a counter put on her and none on him, and
/// none of either's is offered after.
fn two_walkers_are_each_used(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(GarrukRelentless));
    let garruk = a_walker(&mut state, &registry, card, whose, 3);
    let hers = registry.register(Box::new(LilianaOfTheVeil));
    let liliana = a_walker(&mut state, &registry, hers, whose, 3);
    let last = a_permanent(&mut state, &mut registry, Permanent::Artifact, (whose, whose));
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);

    is_used(&mut state, &registry, &mut expected, garruk, (A_WOLF, None), 0);
    the_top_resolves(&mut state, &registry, &mut expected);
    are_new_tokens(&state, &registry, &mut expected, (last, 1, whose), (2, 2), Color::Green, "Wolf", &[]);
    nothing_has_triggered(&state, &registry, &expected);
    only_these_are_offered(&state, &registry, liliana, its_abilities(Walker::Liliana, 3));

    is_used(&mut state, &registry, &mut expected, liliana, (DISCARDS, None), 1);
    the_top_resolves(&mut state, &registry, &mut expected);
    nothing_has_triggered(&state, &registry, &expected);
    only_these_are_offered(&state, &registry, liliana, &[]);
    std::mem::forget((registry, state));
}

/// Garruk, the Veil-Cursed on the battlefield under the player `whose`
/// names, who casts Garruk Relentless: he enters with three loyalty
/// counters and both stay, as the "legend rule" is of permanents "with the
/// same name" (CR 704.5j) and theirs are not. The other player casts
/// Geistflame at the second, who has two counters left and transforms:
/// now both are named Garruk, the Veil-Cursed, their controller is asked
/// which to keep, and the other is in his owner's graveyard. The one kept
/// is as he was, and nothing else of the game has changed.
fn two_garruks((keeps_the_first, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(GarrukRelentless));
    let other = 1 - whose;
    let first = the_veil_cursed(&mut state, &registry, card, whose, 1);
    let second = state.create_card(card, PlayerId(whose), Zone::Hand, &registry);
    let flame = registry.register(Box::new(Geistflame));
    let flame = state.create_card(flame, PlayerId(other), Zone::Hand, &registry);
    let mut expected = everything(&state, &registry);

    mana_for_symbols(&mut state, PlayerId(whose), oracle::cost("Garruk Relentless"));
    casts(&mut state, &registry, second, Vec::new());
    all_pass(&mut state, &registry);
    let seen = expected.of(second);
    (seen.zone, seen.sick, seen.counters) = (Zone::Battlefield, true, 3);
    nothing_has_triggered(&state, &registry, &expected);
    garruk_is(&state, &registry, first, true, 1);
    garruk_is(&state, &registry, second, false, 3);

    is_cast_in_response(&mut state, &registry, ("Geistflame", flame, other), Target::Object(second));
    expected.is_buried(flame, other);
    assert!(garruk_is_dealt(&mut expected, second, 1) == 2);
    his_ability_has_triggered(&state, &registry, &mut expected, second, whose);
    the_top_resolves(&mut state, &registry, &mut expected);
    expected.of(second).transformed = true;
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTarget { options, optional, .. }, .. }) => {
            assert!(*player == PlayerId(whose) && !*optional && options.len() == 2);
            assert!(options.contains(&Target::Object(first)) && options.contains(&Target::Object(second)));
        }
        _ => panic!("their controller is asked which to keep"),
    }
    is_asked(&state, &registry, &mut expected);
    let (kept, not, loyalty) = if keeps_the_first { (first, second, 1) } else { (second, first, 2) };
    is_answered(&mut state, &registry, ResolvedChoice::ChosenTarget(Some(Target::Object(kept))));
    expected.is_buried(not, whose);
    nothing_has_triggered(&state, &registry, &expected);
    garruk_is(&state, &registry, kept, true, loyalty);
    std::mem::forget((registry, state));
}

through_the_stack! {
    garruk_relentless_is_used_the_turn_he_is_cast: is_used_the_turn_it_is_cast((Walker::GarrukRelentless, 0));
    liliana_of_the_veil_is_used_the_turn_she_is_cast: is_used_the_turn_it_is_cast((Walker::Liliana, 1));
    garruk_relentless_and_liliana_of_the_veil_are_each_used_in_one_turn: two_walkers_are_each_used(0);
    garruk_relentless_stays_beside_a_garruk_who_has_transformed: two_garruks((true, 0));
    garruk_relentless_transformed_leaves_his_controller_one_garruk_of_that_name: two_garruks((false, 1));
}

/// What comes between Liliana's first ability and its resolution.
#[derive(Clone, Copy, PartialEq)]
enum Meanwhile {
    Nothing,
    /// Her controller casts Lightning Bolt at Liliana, who has two loyalty
    /// counters by then.
    LilianaDies,
}

/// Liliana of the Veil, "+1: Each player discards a card.", under the
/// player `whose` names, who has `hands.0` cards in hand; the other player
/// has `hands.1`, a creature card first and sorcery cards after it. A
/// player with two or more discards the one `picks` names, theirs by its
/// place in the hand.
///
/// One counter is put on her as the cost, and nothing is discarded yet.
/// Each player passes and it resolves. A player with two or more cards is
/// asked for one, offered the cards in their hand and no others, the player
/// whose turn it is first (CR 101.4; the ruling of 2022-09-09: "When
/// Liliana’s first ability resolves, first the player whose turn it is
/// chooses a card in hand without revealing it, then each other player in
/// turn order does the same. Then all the chosen cards are discarded at the
/// same time."): while anyone is still asked no card has left any hand, and
/// none that was chosen has been named to the player who is asked
/// ([`is_named_to_all`]); they may not choose none; and after the last has
/// answered each player has discarded the card they chose, their one card
/// if they had one, and nothing if they had none (the same day's "You can
/// activate Liliana’s first ability even if some or all players will be
/// unable to discard a card."). It resolves so too with Liliana gone in
/// response (113.7a). Nothing else of the game has changed.
fn each_player_discards((hands, picks, between, whose): ((usize, usize), (usize, usize), Meanwhile, u8)) {
    let (mut registry, mut state, card) = board(Box::new(LilianaOfTheVeil));
    let other = 1 - whose;
    let liliana = a_walker(&mut state, &registry, card, whose, if between == Meanwhile::LilianaDies { 1 } else { 3 });
    let mut held = [[liliana; 3]; 2];
    for (hand, (who, n)) in held.iter_mut().zip([(whose, hands.0), (other, hands.1)]) {
        for (i, slot) in hand.iter_mut().enumerate().take(n) {
            *slot = a_card_in(&mut state, &mut registry, who, Zone::Hand, i == 0);
        }
    }
    a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let bolt = if between == Meanwhile::LilianaDies {
        let bolt = registry.register(Box::new(LightningBolt));
        Some(state.create_card(bolt, PlayerId(whose), Zone::Hand, &registry))
    } else {
        None
    };
    let mut expected = everything(&state, &registry);

    is_used(&mut state, &registry, &mut expected, liliana, (DISCARDS, None), 1);
    if let Some(bolt) = bolt {
        is_cast_in_response(&mut state, &registry, ("Lightning Bolt", bolt, whose), Target::Object(liliana));
        expected.is_buried(bolt, whose);
        expected.is_buried(liliana, whose);
        assert!(the_same(&everything(&state, &registry), &expected));
    }
    the_top_resolves(&mut state, &registry, &mut expected);

    for (hand, (who, n, pick)) in held.iter().zip([(whose, hands.0, picks.0), (other, hands.1, picks.1)]) {
        if n < 2 {
            continue;
        }
        match &state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseCardFromHand { player: whose_hand, cards, remaining, .. }, .. }) => {
                assert!(*player == PlayerId(who) && *whose_hand == PlayerId(who) && *remaining == 1);
                assert!(cards.len() == n);
                for card in &hand[..n] {
                    assert!(cards.contains(card));
                }
            }
            _ => panic!("the player is asked for a card in their hand"),
        }
        is_asked(&state, &registry, &mut expected);
        // Nothing of anyone else's is an answer.
        is_no_answer(&mut state, &registry, ResolvedChoice::ChosenCard(if who == whose && hands.1 > 0 { held[1][0] } else { liliana }));
        if n == 3 {
            // Nor is none.
            is_no_answer(&mut state, &registry, ResolvedChoice::ChosenTarget(None));
        }
        #[cfg(not(kani))]
        for (hand, n) in held.iter().zip([hands.0, hands.1]) {
            for card in &hand[..n] {
                assert!(!is_named_to_all(&state, *card));
            }
        }
        is_answered(&mut state, &registry, ResolvedChoice::ChosenCard(hand[pick]));
    }
    for (hand, (who, n, pick)) in held.iter().zip([(whose, hands.0, picks.0), (other, hands.1, picks.1)]) {
        match n {
            0 => {}
            1 => expected.is_buried(hand[0], who),
            _ => expected.is_buried(hand[pick], who),
        }
    }
    nothing_has_triggered(&state, &registry, &expected);
    if between == Meanwhile::Nothing {
        only_these_are_offered(&state, &registry, liliana, &[]);
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    liliana_of_the_veil_has_each_player_discard_their_one_card: each_player_discards(((1, 1), (0, 0), Meanwhile::Nothing, 0));
    liliana_of_the_veil_has_each_player_choose_a_card_of_two_and_discard_it: each_player_discards(((2, 2), (0, 1), Meanwhile::Nothing, 0));
    liliana_of_the_veil_of_the_second_player_has_each_player_choose_a_card_of_two: each_player_discards(((2, 2), (1, 0), Meanwhile::Nothing, 1));
    liliana_of_the_veil_has_each_player_choose_a_card_of_three_and_discard_it: each_player_discards(((3, 3), (2, 1), Meanwhile::Nothing, 0));
    liliana_of_the_veil_is_used_with_no_card_in_any_hand: each_player_discards(((0, 0), (0, 0), Meanwhile::Nothing, 0));
    liliana_of_the_veil_with_an_empty_hand_has_the_other_player_discard: each_player_discards(((0, 1), (0, 0), Meanwhile::Nothing, 0));
    liliana_of_the_veil_with_an_empty_hand_has_the_other_player_choose_of_two: each_player_discards(((0, 2), (0, 1), Meanwhile::Nothing, 0));
    liliana_of_the_veil_has_her_controller_discard_with_the_other_hand_empty: each_player_discards(((2, 0), (1, 0), Meanwhile::Nothing, 0));
    liliana_of_the_veil_discards_no_card_before_the_other_player_has_chosen: each_player_discards(((1, 2), (0, 0), Meanwhile::Nothing, 0));
    liliana_of_the_veil_discards_no_card_before_her_controller_has_chosen: each_player_discards(((2, 1), (0, 0), Meanwhile::Nothing, 1));
    liliana_of_the_veil_gone_in_response_still_has_each_player_discard: each_player_discards(((3, 2), (1, 1), Meanwhile::LilianaDies, 0));
}

/// How a row of [`a_player_sacrifices`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Victim {
    /// The player has one creature.
    TheOnlyOne,
    /// They have two, and choose the first.
    TheFirst,
    /// They have two, and choose the second.
    TheSecond,
    /// They have no creature.
    None,
    /// Their one creature is the other player's card.
    OwnedByTheOther,
    /// Their one creature is indestructible and has a regeneration shield.
    NotDestroyed,
    /// Their one creature is a token.
    AToken,
    /// Their creature is destroyed by Doom Blade in response.
    GoneInResponse,
    /// They have two and choose the second, and Liliana paid her last
    /// loyalty.
    WithHerLastLoyalty,
}

/// Liliana of the Veil, "−2: Target player sacrifices a creature.", with
/// three loyalty counters, or two, under the player `whose` names,
/// activated at the player `at` names. That player has a creature or two or
/// none, the second an artifact creature, and an artifact; the other of the
/// two players has a creature that is that player's card.
///
/// Two counters are removed from her as the cost, and nothing is
/// sacrificed yet; with none left she is in the graveyard and the ability
/// resolves all the same (CR 113.7a). Each player passes and it resolves:
/// that player sacrifices a creature they control, whoever owns it, and
/// not the artifact nor the creature of theirs that the other player
/// controls (701.21a); with two it is their choice and not Liliana's
/// controller's: they are asked, offered the two and nothing else, and
/// "none" is no answer. It is in its owner's graveyard, though it is
/// indestructible and has a regeneration shield. With no creature, or none
/// any more, nothing is sacrificed. Nothing else of the game has changed.
fn a_player_sacrifices((how, at, whose): (Victim, u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(LilianaOfTheVeil));
    let liliana = a_walker(&mut state, &registry, card, whose, if how == Victim::WithHerLastLoyalty { 2 } else { 3 });
    let mut theirs = [liliana; 2];
    let creatures = match how {
        Victim::None => 0,
        Victim::TheFirst | Victim::TheSecond | Victim::WithHerLastLoyalty => 2,
        _ => 1,
    };
    for (i, slot) in theirs.iter_mut().enumerate().take(creatures) {
        let creature = match how {
            Victim::NotDestroyed => AN_IDOL,
            _ if i == 1 => AN_AUTOMATON,
            _ => A_CREATURE,
        };
        *slot = a_creature_of(&mut state, &mut registry, creature, at);
    }
    match how {
        Victim::OwnedByTheOther => state.get_object_mut(theirs[0]).expect("just created").owner = PlayerId(1 - at),
        Victim::NotDestroyed => state.get_object_mut(theirs[0]).expect("just created").regeneration_shields = 1,
        Victim::AToken => state.get_object_mut(theirs[0]).expect("just created").is_token = true,
        _ => {}
    }
    a_permanent(&mut state, &mut registry, Permanent::Artifact, (at, at));
    a_permanent(&mut state, &mut registry, Permanent::Creature, (at, 1 - at));
    let blade = (how == Victim::GoneInResponse).then(|| {
        let blade = registry.register(Box::new(DoomBlade));
        state.create_card(blade, PlayerId(at), Zone::Hand, &registry)
    });
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);

    is_used(&mut state, &registry, &mut expected, liliana, (A_SACRIFICE, Some(Target::Player(PlayerId(at)))), -2);
    if let Some(blade) = blade {
        is_cast_in_response(&mut state, &registry, ("Doom Blade", blade, at), Target::Object(theirs[0]));
        a_creature_dies(&mut expected, theirs[0]);
        expected.is_buried(blade, at);
        expected.priority = Some(PlayerId(whose));
        assert!(the_same(&everything(&state, &registry), &expected));
    }
    the_top_resolves(&mut state, &registry, &mut expected);

    if creatures == 2 {
        is_asked_for_one_of(&state, at, liliana, &theirs);
        is_asked(&state, &registry, &mut expected);
        is_no_answer(&mut state, &registry, ResolvedChoice::ChosenTarget(None));
        let chosen = if how == Victim::TheFirst { theirs[0] } else { theirs[1] };
        is_answered(&mut state, &registry, ResolvedChoice::ChosenTarget(Some(Target::Object(chosen))));
        a_creature_dies(&mut expected, chosen);
    } else if creatures == 1 && how != Victim::GoneInResponse {
        a_creature_dies(&mut expected, theirs[0]);
    }
    if how == Victim::AToken {
        a_token_is_no_more(&mut expected, theirs[0]);
    }
    nothing_has_triggered(&state, &registry, &expected);
    only_these_are_offered(&state, &registry, liliana, &[]);
    std::mem::forget((registry, state));
}

/// Liliana of the Veil under the player `whose` names, in their main
/// phase with six loyalty counters, beside a creature of each player's,
/// the other player controlling Witchbane Orb ("You have hexproof.") if
/// `hidden`. Her second and third abilities are offered at each player and
/// at nothing else, and with the Orb not at the other player (CR 702.11c)
/// ([`only_these_are_offered`]); played all the same at a creature, at
/// Liliana herself, at nothing or at that player, neither is activated
/// ([`is_not_used`]; CR 115.1, 602.2b, 601.2c).
fn liliana_is_aimed_only_at_a_player((hidden, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(LilianaOfTheVeil));
    let liliana = a_walker(&mut state, &registry, card, whose, 6);
    let yours = a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    let theirs = a_creature_of(&mut state, &mut registry, A_CREATURE, 1 - whose);
    if hidden {
        let orb = registry.register(Box::new(WitchbaneOrb));
        on_the_battlefield(&mut state, &registry, orb, 1 - whose);
    }
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let (you, them) = (Target::Player(PlayerId(whose)), Target::Player(PlayerId(1 - whose)));
    if hidden {
        only_these_are_offered(&state, &registry, liliana, &[(DISCARDS, None), (A_SACRIFICE, Some(you.clone())), (TWO_PILES, Some(you.clone()))]);
        is_not_used(&mut state, &registry, liliana, (A_SACRIFICE, Some(them.clone())));
        is_not_used(&mut state, &registry, liliana, (TWO_PILES, Some(them)));
    } else {
        only_these_are_offered(&state, &registry, liliana, its_abilities(Walker::Liliana, 6));
    }
    for n in [A_SACRIFICE, TWO_PILES] {
        for not in [yours, theirs, liliana] {
            is_not_used(&mut state, &registry, liliana, (n, Some(Target::Object(not))));
        }
        is_not_used(&mut state, &registry, liliana, (n, None));
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    liliana_of_the_veil_has_the_other_player_sacrifice_their_only_creature: a_player_sacrifices((Victim::TheOnlyOne, 1, 0));
    liliana_of_the_veil_of_the_second_player_has_the_first_sacrifice_their_only_creature: a_player_sacrifices((Victim::TheOnlyOne, 0, 1));
    liliana_of_the_veil_has_her_own_controller_sacrifice_a_creature: a_player_sacrifices((Victim::TheOnlyOne, 0, 0));
    liliana_of_the_veil_has_the_other_player_sacrifice_the_first_of_two_as_they_choose: a_player_sacrifices((Victim::TheFirst, 1, 0));
    liliana_of_the_veil_has_the_other_player_sacrifice_the_second_of_two_as_they_choose: a_player_sacrifices((Victim::TheSecond, 1, 0));
    liliana_of_the_veil_has_a_player_with_no_creature_sacrifice_nothing: a_player_sacrifices((Victim::None, 1, 0));
    liliana_of_the_veil_has_a_player_sacrifice_a_creature_they_do_not_own: a_player_sacrifices((Victim::OwnedByTheOther, 1, 0));
    liliana_of_the_veil_has_a_player_sacrifice_a_creature_that_would_not_be_destroyed: a_player_sacrifices((Victim::NotDestroyed, 1, 0));
    liliana_of_the_veil_has_a_player_sacrifice_a_token: a_player_sacrifices((Victim::AToken, 1, 1));
    liliana_of_the_veil_has_a_player_sacrifice_nothing_once_their_creature_is_gone: a_player_sacrifices((Victim::GoneInResponse, 1, 0));
    liliana_of_the_veil_dies_of_her_last_loyalty_and_a_creature_is_still_sacrificed: a_player_sacrifices((Victim::WithHerLastLoyalty, 1, 0));
    liliana_of_the_veil_is_aimed_only_at_a_player: liliana_is_aimed_only_at_a_player((false, 0));
    liliana_of_the_veil_of_the_second_player_is_aimed_only_at_a_player: liliana_is_aimed_only_at_a_player((false, 1));
    liliana_of_the_veil_is_not_aimed_at_a_player_with_hexproof: liliana_is_aimed_only_at_a_player((true, 0));
}

/// Liliana's third ability resolves, asked of the player `at` names by
/// the player `whose` names, that player controlling exactly
/// `permanents`. Nothing is sacrificed before the last answer.
///
/// `whose` is asked for the two piles, offered each of those permanents
/// and no other (CR 700.3a), and names the first pile, `pile`; the rest is
/// the second, and a pile with something else in it is no answer, nor is
/// one with the same permanent in it twice. Then the player `at` names is
/// shown the two piles as they were made and asked for one of them, and
/// answers the first or the `second`; there is no third.
fn is_split((state, registry): (&mut GameState, &CardRegistry), expected: &mut Everything, (whose, at): (u8, u8), permanents: &[ObjectId], pile: &[ObjectId], second: bool) {
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::DividePermanentsIntoPiles { permanents: offered, target_player, .. }, .. }) => {
            assert!(*player == PlayerId(whose) && *target_player == PlayerId(at));
            assert!(offered.len() == permanents.len());
            for id in permanents {
                assert!(offered.contains(id));
            }
        }
        _ => panic!("the piles are asked for"),
    }
    is_asked(state, registry, expected);
    is_no_answer(state, registry, ResolvedChoice::ChosenSubset(vec![ObjectId(23)]));
    if permanents.len() == 2 {
        is_no_answer(state, registry, ResolvedChoice::ChosenSubset(vec![permanents[0], permanents[0]]));
    }
    is_answered(state, registry, ResolvedChoice::ChosenSubset(pile.to_vec()));
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChoosePile { pile_1, pile_2, .. }, .. }) => {
            assert!(*player == PlayerId(at));
            assert!(pile_1.len() == pile.len() && pile_2.len() == permanents.len() - pile.len());
            for id in permanents {
                assert!(pile_1.contains(id) == pile.contains(id) && pile_2.contains(id) != pile.contains(id));
            }
        }
        _ => panic!("a pile is asked for"),
    }
    is_asked(state, registry, expected);
    is_no_answer(state, registry, ResolvedChoice::ChosenIndex(2, String::new()));
    is_answered(state, registry, ResolvedChoice::ChosenIndex(usize::from(second), String::new()));
}

/// Liliana of the Veil, "−6: Separate all permanents target player
/// controls into two piles. That player sacrifices all permanents in the
/// pile of their choice.", with six loyalty counters under the player
/// `whose` names, at the player `at` names, who controls a creature, an
/// artifact and a land. The other of the two players controls a creature
/// that is that player's card, and has a card in hand.
///
/// Six counters are removed from her as the cost, she is in the graveyard,
/// and the ability resolves all the same (CR 113.7a). Her controller puts
/// each of the three into one of the two piles, those `first` names, the
/// creature, the artifact and the land in that order, into the first; that
/// player is asked which pile, and chooses the first or the `second`
/// ([`is_split`]). They sacrifice each permanent in it, and no other: it
/// is in their graveyard. A pile may be empty (700.3d; the ruling of
/// 2022-09-09: "A pile can be empty. If the player chooses an empty pile,
/// no permanents will be sacrificed."). Nothing else of the game has
/// changed.
fn permanents_are_split((first, second, at, whose): ([bool; 3], bool, u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(LilianaOfTheVeil));
    let liliana = a_walker(&mut state, &registry, card, whose, 6);
    let theirs = [Permanent::Creature, Permanent::Artifact, Permanent::Land].map(|kind| a_permanent(&mut state, &mut registry, kind, (at, at)));
    a_permanent(&mut state, &mut registry, Permanent::Creature, (at, 1 - at));
    a_card_in(&mut state, &mut registry, at, Zone::Hand, true);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);

    is_used(&mut state, &registry, &mut expected, liliana, (TWO_PILES, Some(Target::Player(PlayerId(at)))), -6);
    the_top_resolves(&mut state, &registry, &mut expected);
    let mut pile = Vec::with_capacity(3);
    for (id, first) in theirs.iter().zip(first) {
        if first {
            pile.push(*id);
        }
    }
    is_split((&mut state, &registry), &mut expected, (whose, at), &theirs, &pile, second);
    for (id, first) in theirs.iter().zip(first) {
        if first != second {
            expected.is_buried(*id, at);
        }
    }
    expected.a_creature_died = first[0] != second;
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, pile));
}

const IN: bool = true;
const OUT: bool = false;
const THE_FIRST: bool = false;
const THE_SECOND: bool = true;

through_the_stack! {
    liliana_of_the_veil_splits_nothing_from_all_three_and_the_first_pile_is_sacrificed: permanents_are_split(([OUT, OUT, OUT], THE_FIRST, 1, 0));
    liliana_of_the_veil_splits_nothing_from_all_three_and_the_second_pile_is_sacrificed: permanents_are_split(([OUT, OUT, OUT], THE_SECOND, 1, 0));
    liliana_of_the_veil_splits_a_creature_from_the_rest_and_the_first_pile_is_sacrificed: permanents_are_split(([IN, OUT, OUT], THE_FIRST, 1, 0));
    liliana_of_the_veil_splits_a_creature_from_the_rest_and_the_second_pile_is_sacrificed: permanents_are_split(([IN, OUT, OUT], THE_SECOND, 1, 0));
    liliana_of_the_veil_splits_an_artifact_from_the_rest_and_the_first_pile_is_sacrificed: permanents_are_split(([OUT, IN, OUT], THE_FIRST, 1, 0));
    liliana_of_the_veil_splits_an_artifact_from_the_rest_and_the_second_pile_is_sacrificed: permanents_are_split(([OUT, IN, OUT], THE_SECOND, 1, 0));
    liliana_of_the_veil_splits_a_creature_and_an_artifact_from_a_land_and_the_first_pile_is_sacrificed: permanents_are_split(([IN, IN, OUT], THE_FIRST, 1, 0));
    liliana_of_the_veil_splits_a_creature_and_an_artifact_from_a_land_and_the_second_pile_is_sacrificed: permanents_are_split(([IN, IN, OUT], THE_SECOND, 1, 0));
    liliana_of_the_veil_splits_a_land_from_the_rest_and_the_first_pile_is_sacrificed: permanents_are_split(([OUT, OUT, IN], THE_FIRST, 1, 0));
    liliana_of_the_veil_splits_a_land_from_the_rest_and_the_second_pile_is_sacrificed: permanents_are_split(([OUT, OUT, IN], THE_SECOND, 1, 0));
    liliana_of_the_veil_splits_a_creature_and_a_land_from_an_artifact_and_the_first_pile_is_sacrificed: permanents_are_split(([IN, OUT, IN], THE_FIRST, 1, 0));
    liliana_of_the_veil_splits_a_creature_and_a_land_from_an_artifact_and_the_second_pile_is_sacrificed: permanents_are_split(([IN, OUT, IN], THE_SECOND, 1, 0));
    liliana_of_the_veil_splits_an_artifact_and_a_land_from_a_creature_and_the_first_pile_is_sacrificed: permanents_are_split(([OUT, IN, IN], THE_FIRST, 1, 0));
    liliana_of_the_veil_splits_an_artifact_and_a_land_from_a_creature_and_the_second_pile_is_sacrificed: permanents_are_split(([OUT, IN, IN], THE_SECOND, 1, 0));
    liliana_of_the_veil_splits_all_three_from_nothing_and_the_first_pile_is_sacrificed: permanents_are_split(([IN, IN, IN], THE_FIRST, 1, 0));
    liliana_of_the_veil_splits_all_three_from_nothing_and_the_second_pile_is_sacrificed: permanents_are_split(([IN, IN, IN], THE_SECOND, 1, 0));
    liliana_of_the_veil_of_the_second_player_splits_the_first_players_permanents: permanents_are_split(([OUT, IN, OUT], THE_FIRST, 0, 1));
    liliana_of_the_veil_splits_her_own_controllers_permanents_and_they_choose: permanents_are_split(([IN, OUT, OUT], THE_FIRST, 0, 0));
}

/// What the player controls, or what happens first, in a row of
/// [`more_is_split`].
#[derive(Clone, Copy, PartialEq)]
enum Split {
    /// They control nothing.
    Nothing,
    /// A token, a creature the other player owns, an enchantment, a
    /// planeswalker with three loyalty counters, and a creature that is
    /// indestructible and has a regeneration shield, all in the pile they
    /// choose.
    EveryKind,
    /// A creature and Spectral Flight on it, one in each pile, and the
    /// creature is sacrificed.
    ACreatureFromItsAura,
    /// The same, and the Aura is sacrificed.
    AnAuraFromItsCreature,
    /// Liliana herself, with one loyalty counter left, and a creature, and
    /// she is sacrificed.
    LilianaHerself,
    /// The same, and the creature is sacrificed.
    ACreatureFromLiliana,
    /// A creature and an artifact, and the creature is destroyed by Doom
    /// Blade with the ability on the stack.
    WhatIsLeftAfterAResponse,
    /// A creature and an artifact, and Liliana, with one loyalty counter
    /// left, is dealt 1 damage by Geistflame with the ability on the stack.
    WithLilianaGone,
    /// A creature and an artifact, and Liliana, who had six loyalty
    /// counters and is in her owner's graveyard, is that player's card.
    WithLilianaTheirCard,
}

/// Liliana of the Veil's third ability again, with seven loyalty counters,
/// or six, under the player `whose` names, at a player who controls what
/// `what` says: the other player, or with Liliana among them her own
/// controller.
///
/// It is all permanents they control as the ability resolves, whatever
/// their kind: a player who controls none is asked nothing, one that left
/// in response is in no pile, and Liliana, if she is theirs and there, is
/// in one like any other. The permanents of the chosen pile are sacrificed
/// (CR 701.21a) and not destroyed, so indestructible and a regeneration
/// shield save nothing; each is in its owner's graveyard, and a token
/// ceases to exist (111.7). A creature and the Aura on it may be in
/// different piles (the ruling of 2022-09-09: "When Liliana's third ability
/// resolves, you put each permanent the player controls into one of the two
/// piles. For example, you could put a creature into one pile and an Aura
/// enchanting that creature into the other pile."): the creature
/// sacrificed, the Aura is attached to nothing and is in its owner's
/// graveyard too (704.5m); the Aura sacrificed, the creature is a 2/2
/// again. With Liliana gone in response all goes the same (113.7a), and the
/// piles are made by the player who activated the ability (109.5),
/// whoever's card she is.
fn more_is_split((what, whose): (Split, u8)) {
    let (mut registry, mut state, card) = board(Box::new(LilianaOfTheVeil));
    let other = 1 - whose;
    let theirs_too = what == Split::WithLilianaTheirCard;
    let liliana = a_walker(&mut state, &registry, card, whose, if theirs_too { 6 } else { 7 });
    if theirs_too {
        state.get_object_mut(liliana).expect("just created").owner = PlayerId(other);
    }
    let hers = matches!(what, Split::LilianaHerself | Split::ACreatureFromLiliana);
    let at = if hers { whose } else { other };
    let mut theirs = [liliana; 5];
    let n = match what {
        Split::Nothing => 0,
        Split::EveryKind => {
            theirs = [
                a_creature_of(&mut state, &mut registry, A_CREATURE, at),
                a_creature_of(&mut state, &mut registry, A_CREATURE, at),
                a_permanent(&mut state, &mut registry, Permanent::Enchantment, (at, at)),
                a_permanent(&mut state, &mut registry, Permanent::Planeswalker, (at, at)),
                a_creature_of(&mut state, &mut registry, AN_IDOL, at),
            ];
            state.get_object_mut(theirs[0]).expect("just created").is_token = true;
            state.get_object_mut(theirs[1]).expect("just created").owner = PlayerId(whose);
            state.get_object_mut(theirs[4]).expect("just created").regeneration_shields = 1;
            5
        }
        Split::ACreatureFromItsAura | Split::AnAuraFromItsCreature => {
            theirs[0] = a_creature_of(&mut state, &mut registry, A_CREATURE, at);
            let flight = registry.register(Box::new(SpectralFlight));
            theirs[1] = on_the_battlefield(&mut state, &registry, flight, at);
            state.attach(theirs[1], theirs[0]);
            2
        }
        Split::LilianaHerself | Split::ACreatureFromLiliana => {
            theirs[1] = a_creature_of(&mut state, &mut registry, A_CREATURE, at);
            2
        }
        Split::WhatIsLeftAfterAResponse | Split::WithLilianaGone | Split::WithLilianaTheirCard => {
            theirs[0] = a_permanent(&mut state, &mut registry, Permanent::Artifact, (at, at));
            theirs[1] = a_creature_of(&mut state, &mut registry, A_CREATURE, at);
            2
        }
    };
    let spell: Option<(&str, Box<dyn CardBehavior>, ObjectId)> = match what {
        Split::WhatIsLeftAfterAResponse => Some(("Doom Blade", Box::new(DoomBlade), theirs[1])),
        Split::WithLilianaGone => Some(("Geistflame", Box::new(Geistflame), liliana)),
        _ => None,
    };
    let spell = spell.map(|(name, card, at)| {
        let card = registry.register(card);
        (name, state.create_card(card, PlayerId(other), Zone::Hand, &registry), at)
    });
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);

    is_used(&mut state, &registry, &mut expected, liliana, (TWO_PILES, Some(Target::Player(PlayerId(at)))), -6);
    if let Some((name, spell, target)) = spell {
        is_cast_in_response(&mut state, &registry, (name, spell, other), Target::Object(target));
        if target == liliana {
            expected.is_buried(liliana, whose);
        } else {
            a_creature_dies(&mut expected, target);
        }
        expected.is_buried(spell, other);
        expected.priority = Some(PlayerId(whose));
        assert!(the_same(&everything(&state, &registry), &expected));
    }
    the_top_resolves(&mut state, &registry, &mut expected);

    match what {
        Split::Nothing => {}
        Split::EveryKind => {
            is_split((&mut state, &registry), &mut expected, (whose, at), &theirs, &theirs, THE_FIRST);
            for id in theirs {
                let owner = expected.of(id).owner;
                expected.is_buried(id, owner.0);
            }
            expected.a_creature_died = true;
            a_token_is_no_more(&mut expected, theirs[0]);
        }
        Split::ACreatureFromItsAura => {
            is_split((&mut state, &registry), &mut expected, (whose, at), &theirs[..n], &theirs[..1], THE_FIRST);
            a_creature_dies(&mut expected, theirs[0]);
            expected.is_buried(theirs[1], at);
        }
        Split::AnAuraFromItsCreature => {
            is_split((&mut state, &registry), &mut expected, (whose, at), &theirs[..n], &theirs[..1], THE_SECOND);
            expected.is_buried(theirs[1], at);
            let seen = expected.of(theirs[0]);
            (seen.power_now, seen.toughness_now) = (Some(2), Some(2));
        }
        Split::LilianaHerself => {
            is_split((&mut state, &registry), &mut expected, (whose, at), &theirs[..n], &theirs[..1], THE_FIRST);
            expected.is_buried(liliana, whose);
        }
        Split::ACreatureFromLiliana | Split::WithLilianaGone | Split::WithLilianaTheirCard => {
            is_split((&mut state, &registry), &mut expected, (whose, at), &theirs[..n], &theirs[..1], THE_SECOND);
            a_creature_dies(&mut expected, theirs[1]);
        }
        Split::WhatIsLeftAfterAResponse => {
            is_split((&mut state, &registry), &mut expected, (whose, at), &theirs[..1], &theirs[..1], THE_FIRST);
            expected.is_buried(theirs[0], at);
        }
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// A 0/5 Human creature card that prints nothing else.
const AN_ELDER: Plain = Plain { name: "Plain Elder", power: Some(0), toughness: Some(5), ..A_HUMAN };

/// The first player attacks with Abattoir Ghoul ("Whenever a creature
/// dealt damage by this creature this turn dies, you gain life equal to
/// that creature's toughness."), and the second blocks with a 0/5 Human
/// that Mayor of Avabruck ("Other Human creatures you control get +1/+1.")
/// makes a 1/6: it is dealt 3 and lives. In the second main phase the
/// first player uses Liliana of the Veil's third ability at the second,
/// and the Mayor and the Human are in the pile sacrificed, the Mayor named
/// first.
///
/// They are sacrificed at the same time (CR 608.2f: "Some spells and
/// abilities include actions taken on multiple players and/or objects. In
/// most cases, each such action is processed simultaneously."), so the
/// Human dies a 1/6, the Mayor still there: what triggers on a creature
/// dying looks at "the appearance of objects immediately prior to the
/// event" (603.10), and the first player has 6 life more, not 5. Nothing
/// else of the game has changed.
fn a_pile_is_sacrificed_at_once(mayor_first: bool) {
    let (mut registry, mut state, card) = board(Box::new(LilianaOfTheVeil));
    let liliana = a_walker(&mut state, &registry, card, 0, 7);
    let ghoul = registry.register(Box::new(AbattoirGhoul));
    let ghoul = on_the_battlefield(&mut state, &registry, ghoul, 0);
    let mayor = registry.register(Box::new(MayorOfAvabruck));
    let mayor = on_the_battlefield(&mut state, &registry, mayor, 1);
    let human = a_creature_of(&mut state, &mut registry, AN_ELDER, 1);
    at_the_beginning_of_combat_of(&mut state, 0);
    fight(&mut state, &registry, ghoul, human);
    for next in [Step::CombatDamage, Step::EndCombat, Step::PostcombatMain] {
        the_step_ends(&mut state, &registry, next);
        to_the_next_decision(&mut state, &registry);
    }
    let mut expected = everything(&state, &registry);
    assert!(expected.of(human).damage == 3 && expected.of(human).toughness_now == Some(6));

    is_used(&mut state, &registry, &mut expected, liliana, (TWO_PILES, Some(Target::Player(PlayerId(1)))), -6);
    the_top_resolves(&mut state, &registry, &mut expected);
    let pile = if mayor_first { [mayor, human] } else { [human, mayor] };
    is_split((&mut state, &registry), &mut expected, (0, 1), &[mayor, human], &pile, THE_FIRST);
    a_creature_dies(&mut expected, pile[0]);
    a_creature_dies(&mut expected, pile[1]);
    its_trigger_waits(&state, &registry, ghoul, &mut expected);
    its_trigger_resolves(&mut state, &registry, ghoul, None);
    expected.players[0].life += 6;
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// Liliana of the Veil's third ability at the other player, who controls
/// Unruly Mob ("Whenever another creature you control dies, put a +1/+1
/// counter on this creature.") and a 2/2: both are in the pile they
/// sacrifice, the Mob named first or last in it.
///
/// They die at the same time (CR 608.2f), so the Mob's ability has
/// triggered whichever is named first: abilities that trigger on a
/// permanent leaving the battlefield "look back in time" (603.10a). It is
/// on the stack once, that player's, and does nothing (the Mob's ruling of
/// 2021-09-24: "Unruly Mob won't be on the battlefield as its triggered
/// ability resolves."). Nothing else of the game has changed.
fn a_pile_is_seen_by_what_is_in_it((mob_first, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(LilianaOfTheVeil));
    let other = 1 - whose;
    let liliana = a_walker(&mut state, &registry, card, whose, 7);
    let mob = registry.register(Box::new(UnrulyMob));
    let mob = on_the_battlefield(&mut state, &registry, mob, other);
    let creature = a_creature_of(&mut state, &mut registry, A_CREATURE, other);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);

    is_used(&mut state, &registry, &mut expected, liliana, (TWO_PILES, Some(Target::Player(PlayerId(other)))), -6);
    the_top_resolves(&mut state, &registry, &mut expected);
    let pile = if mob_first { [mob, creature] } else { [creature, mob] };
    is_split((&mut state, &registry), &mut expected, (whose, other), &[mob, creature], &pile, THE_FIRST);
    a_creature_dies(&mut expected, pile[0]);
    a_creature_dies(&mut expected, pile[1]);
    its_trigger_waits(&state, &registry, mob, &mut expected);
    assert!(matches!(state.stack.last(), Some(StackEntry::Trigger(trigger)) if trigger.source.controller == PlayerId(other)));
    its_trigger_resolves(&mut state, &registry, mob, None);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    liliana_of_the_veil_asks_nothing_of_a_player_with_no_permanent: more_is_split((Split::Nothing, 0));
    liliana_of_the_veil_has_every_kind_of_permanent_sacrificed_and_not_destroyed: more_is_split((Split::EveryKind, 0));
    liliana_of_the_veil_splits_a_creature_from_its_aura_and_the_creature_is_sacrificed: more_is_split((Split::ACreatureFromItsAura, 0));
    liliana_of_the_veil_splits_a_creature_from_its_aura_and_the_aura_is_sacrificed: more_is_split((Split::AnAuraFromItsCreature, 1));
    liliana_of_the_veil_is_in_a_pile_of_her_controllers_and_is_sacrificed: more_is_split((Split::LilianaHerself, 0));
    liliana_of_the_veil_is_in_the_pile_that_stays: more_is_split((Split::ACreatureFromLiliana, 0));
    liliana_of_the_veil_splits_what_is_left_once_a_creature_is_gone: more_is_split((Split::WhatIsLeftAfterAResponse, 0));
    liliana_of_the_veil_gone_in_response_still_splits_the_permanents: more_is_split((Split::WithLilianaGone, 1));
    liliana_of_the_veil_splits_the_permanents_of_the_player_whose_card_she_is: more_is_split((Split::WithLilianaTheirCard, 0));
    liliana_of_the_veil_has_a_pile_sacrificed_at_once_the_mayor_of_a_human_named_first: a_pile_is_sacrificed_at_once(true);
    liliana_of_the_veil_has_a_pile_sacrificed_at_once_the_mayor_of_a_human_named_last: a_pile_is_sacrificed_at_once(false);
    liliana_of_the_veil_has_a_pile_sacrificed_at_once_that_unruly_mob_named_first_sees: a_pile_is_seen_by_what_is_in_it((true, 0));
    liliana_of_the_veil_has_a_pile_sacrificed_at_once_that_unruly_mob_named_last_sees: a_pile_is_seen_by_what_is_in_it((false, 1));
}

// Each kind of ability again, each action played by the engine's own game
// loop.
in_the_game_loop! {
    garruk_relentless_in_the_game_loop_destroys_a_creature_that_deals_him_two_and_transforms: garruk_fights((A_CREATURE, 3, THEIRS, 0));
    garruk_relentless_in_the_game_loop_does_not_trigger_again_with_his_ability_on_the_stack: garruk_is_struck((3, &["Geistflame", "Geistflame"], 1, 0, 0));
    garruk_relentless_in_the_game_loop_is_used_the_turn_he_is_cast: is_used_the_turn_it_is_cast((Walker::GarrukRelentless, 0));
    garruk_relentless_in_the_game_loop_transformed_makes_a_black_wolf_with_deathtouch: garruk_makes_a_black_wolf((1, 0));
    garruk_relentless_in_the_game_loop_transformed_sacrifices_a_creature_to_find_a_creature_card: garruk_hunts((Hunt::SacrificesTheSecond, FROM_THE_START, 0));
    garruk_relentless_in_the_game_loop_transformed_gives_trample_and_two_for_two_creature_cards: garruk_overruns((Overrun::Resolves, 2, 4, 0));
    liliana_of_the_veil_in_the_game_loop_has_each_player_choose_a_card_and_discard_it: each_player_discards(((2, 2), (0, 1), Meanwhile::Nothing, 0));
    liliana_of_the_veil_in_the_game_loop_has_the_other_player_choose_a_creature_to_sacrifice: a_player_sacrifices((Victim::TheSecond, 1, 0));
    liliana_of_the_veil_in_the_game_loop_splits_a_creature_from_an_artifact_and_it_is_sacrificed: more_is_split((Split::WithLilianaGone, 0));
}
