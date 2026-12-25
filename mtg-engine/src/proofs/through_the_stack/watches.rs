//! What a permanent does that watches what happens, puts something else
//! in its place or answers a player, by hand: "Whenever you cast a spell
//! from your graveyard, this enchantment deals 2 damage to any target.",
//! "If an effect would create one or more tokens under your control, it
//! creates twice that many of those tokens instead." No row here puts a
//! trigger or an ability on the stack, draws a card, makes a token or
//! ends the game itself: a player casts, activates, passes and answers
//! through the engine's own loop, and what the permanent does about it is
//! the engine's to do. `scripts/kani/claims.tsv` has each row against the
//! lines it is of.

use super::abilities::{
    abilities_offered, comes_to_have_priority, has_priority_in_a_main_phase_of, is_activated, is_not_activated, is_tapped_for, the_ability,
    the_top_resolves, Refused,
};
use super::combat::{a_creature_of, are_declared_blockers, are_tapped_and_attacking, at_the_beginning_of_combat_of, combat_damage_is_dealt, is_declared_an_attacker};
use super::dies::{are_new_tokens, dies, is_shuffled_from};
use super::enters::{in_the_graveyard, its_trigger_is_aimed, its_trigger_is_aimed_over_the_stack, its_trigger_resolves, A_CREATURE};
use super::lords::{an_answer, is_answered_with, is_refused, is_used};
use super::rules::the_step_ends;
use super::sacrifices::{discards, is_dealt_two};
use super::steps::{before_the_turn_of, in_the_second_main_phase_of, its_trigger_waits, nothing_has_triggered, on_the_battlefield, the_end_step_begins, the_upkeep_begins};
use super::*;
use crate::actions::ResolvedChoice;
use crate::cards::isd::{
    bloodgift_demon::BloodgiftDemon, bloodline_keeper::BloodlineKeeper, bump_in_the_night::BumpInTheNight, burning_vengeance::BurningVengeance,
    cackling_counterpart::CacklingCounterpart, charmbreaker_devils::CharmbreakerDevils, civilized_scholar::CivilizedScholar,
    devils_play::DevilsPlay, doomed_traveler::DoomedTraveler, dream_twist::DreamTwist, evil_twin::EvilTwin, garruk_relentless::GarrukRelentless,
    geist_of_saint_traft::GeistOfSaintTraft, geistflame::Geistflame, grimoire_of_the_dead::GrimoireOfTheDead, gutter_grime::GutterGrime,
    kessig_cagebreakers::KessigCagebreakers, laboratory_maniac::LaboratoryManiac, midnight_haunting::MidnightHaunting,
    mirror_mad_phantasm::MirrorMadPhantasm, moan_of_the_unhallowed::MoanOfTheUnhallowed, moonmist::Moonmist, moorland_haunt::MoorlandHaunt,
    naturalize::Naturalize, parallel_lives::ParallelLives, past_in_flames::PastInFlames, rooftop_storm::RooftopStorm, skaab_ruinator::SkaabRuinator,
    spider_spawning::SpiderSpawning, stitchers_apprentice::StitchersApprentice, think_twice::ThinkTwice, villagers_of_estwald::VillagersOfEstwald,
};
use crate::cards::{counterspell::Counterspell, divination::Divination, doom_blade::DoomBlade};
use crate::events::{DamageTarget, GameEvent, LossReason};
use crate::state::{AwaitingAction, GameResult, PendingEffect, ResolutionChoiceKind, StackEntry};
use crate::types::{Color, CounterType};

/// A 2/2 creature card with hexproof that prints nothing else.
const A_HERMIT: Plain = Plain { name: "Plain Hermit", keywords: &[Keyword::Hexproof], ..A_CREATURE };
/// An artifact card for {2} that prints no text.
const A_RELIC: Plain = Plain { name: "Plain Relic", types: &[CardType::Artifact], power: None, toughness: None, ..A_CREATURE };

/// The card `card` of the player `whose` names in the zone `there`: on the
/// battlefield under their control since before this turn, in their hand
/// or in their graveyard.
fn is_somewhere(state: &mut GameState, registry: &CardRegistry, card: CardId, there: Zone, whose: u8) -> ObjectId {
    match there {
        Zone::Battlefield => on_the_battlefield(state, registry, card, whose),
        Zone::Graveyard => a_buried_card(state, registry, card, whose),
        _ => state.create_card(card, PlayerId(whose), there, registry),
    }
}

/// A spell a player casts in a row, and where they cast it from.
#[derive(Clone, Copy, PartialEq)]
enum Spell {
    /// Think Twice, an instant card, "Draw a card.", from the hand for
    /// {1}{U} or from the graveyard with "Flashback {2}{U}".
    AnInstant,
    AnInstantFlashedBack,
    /// Bump in the Night, a sorcery card, "Target opponent loses 3
    /// life.", from the hand for {B} or from the graveyard with
    /// "Flashback {5}{R}".
    ASorcery,
    ASorceryFlashedBack,
    /// Skaab Ruinator, a creature card for {1}{U}{U}, "As an additional
    /// cost to cast this spell, exile three creature cards from your
    /// graveyard.", from the hand, or from the graveyard: "You may cast
    /// this card from your graveyard."
    ACreature,
    ACreatureFromTheGraveyard,
    /// An artifact card for {2} that prints no text, from the hand.
    AnArtifact,
}

impl Spell {
    /// Whether it is cast from its owner's graveyard.
    fn is_from_the_graveyard(self) -> bool {
        matches!(self, Spell::AnInstantFlashedBack | Spell::ASorceryFlashedBack | Spell::ACreatureFromTheGraveyard)
    }

    /// Whether it is an instant or sorcery spell.
    fn is_an_instant_or_sorcery(self) -> bool {
        matches!(self, Spell::AnInstant | Spell::AnInstantFlashedBack | Spell::ASorcery | Spell::ASorceryFlashedBack)
    }

    /// Whether it is cast at any time its caster has priority (CR 304.1),
    /// and not only in a main phase of theirs with the stack empty
    /// (301.1, 302.1, 307.1).
    fn is_cast_at_any_time(self) -> bool {
        matches!(self, Spell::AnInstant | Spell::AnInstantFlashedBack)
    }

    /// What the Oracle prints that a cast of it from there costs in mana.
    fn cost(self) -> &'static [ManaSymbol] {
        match self {
            Spell::AnInstant => oracle::cost("Think Twice"),
            Spell::AnInstantFlashedBack => oracle::flashback_cost("Think Twice"),
            Spell::ASorcery => oracle::cost("Bump in the Night"),
            Spell::ASorceryFlashedBack => oracle::flashback_cost("Bump in the Night"),
            Spell::ACreature | Spell::ACreatureFromTheGraveyard => oracle::cost("Skaab Ruinator"),
            Spell::AnArtifact => A_RELIC.cost.expect("a cost"),
        }
    }
}

/// The card of `spell` in the hand or the graveyard of the player `by`
/// names, wherever it is cast from; and, made just before it and so with
/// the three ids before its own, the three creature cards in their
/// graveyard that a Skaab Ruinator is cast with ([`exiled_for`]).
fn a_card_to_cast(state: &mut GameState, registry: &mut CardRegistry, spell: Spell, by: u8) -> ObjectId {
    let card = match spell {
        Spell::AnInstant | Spell::AnInstantFlashedBack => registry.the_card(Box::new(ThinkTwice)),
        Spell::ASorcery | Spell::ASorceryFlashedBack => registry.the_card(Box::new(BumpInTheNight)),
        Spell::ACreature | Spell::ACreatureFromTheGraveyard => {
            for _ in 0..3 {
                in_the_graveyard(state, registry, A_CREATURE, by);
            }
            registry.the_card(Box::new(SkaabRuinator))
        }
        Spell::AnArtifact => A_RELIC.id_in(registry),
    };
    if spell.is_from_the_graveyard() {
        a_buried_card(state, registry, card, by)
    } else {
        state.create_card(card, PlayerId(by), Zone::Hand, registry)
    }
}

/// The three creature cards the Skaab Ruinator `ruinator` is cast with.
fn exiled_for(ruinator: ObjectId) -> [ObjectId; 3] {
    [ObjectId(ruinator.0 - 3), ObjectId(ruinator.0 - 2), ObjectId(ruinator.0 - 1)]
}

/// `expected` with `id`, cast by the player `by` names with all the mana
/// in their pool, on top of the stack and priority theirs (CR 601.2a,
/// 601.2i, 117.3c).
fn goes_on_the_stack(expected: &mut Everything, id: ObjectId, by: u8) {
    if expected.of(id).zone == Zone::Graveyard {
        expected.leaves_the_graveyard(id, by);
    }
    expected.of(id).zone = Zone::Stack;
    expected.stack += 1;
    expected.players[usize::from(by)].mana = 0;
    expected.priority = Some(PlayerId(by));
}

/// The player `by` names, who has priority and no mana, casts `id`, the
/// card of `spell`, for what the Oracle prints that it costs from where
/// it is: it is on the stack, and `expected` is changed to that. The
/// engine has not yet come to give anyone priority again, so nothing
/// that triggered is on the stack (CR 603.3).
fn is_cast(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, spell: Spell, id: ObjectId, by: u8) {
    assert!(state.priority_player == Some(PlayerId(by)));
    has_the_mana(state, expected, by, spell.cost());
    match spell {
        Spell::ACreature | Spell::ACreatureFromTheGraveyard => {
            // Its own permission is of where it is cast from (CR 601.3),
            // and it is cast for its mana cost.
            let cast = Action::CastSpell { object_id: id, targets: Vec::new(), sacrifice: None, exile_count: None, exile_ids: Vec::new(), alternative_cost: None, tap_plan: Vec::new() };
            let dead = exiled_for(id);
            is_asked_what_to_exile(state, registry, expected, cast, &dead, (3, 3));
            is_cast_exiling(state, registry, expected, id, by, &dead);
        }
        Spell::AnInstant | Spell::AnInstantFlashedBack | Spell::AnArtifact => casts(state, registry, id, Vec::new()),
        Spell::ASorcery | Spell::ASorceryFlashedBack => casts(state, registry, id, vec![Target::Player(PlayerId(1 - by))]),
    }
    goes_on_the_stack(expected, id, by);
    assert!(the_same(&everything(state, registry), expected));
}

/// Each player passes and `id`, the card of `spell` cast by the player
/// `by` names, on top of the stack, resolves. `expected` is changed to
/// that: what the card's text does, and the card where it rests, an
/// instant or a sorcery in its owner's graveyard (CR 608.2n) or, cast
/// with flashback, in exile (702.34a), a permanent on the battlefield
/// (608.3a).
fn resolves(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, spell: Spell, id: ObjectId, by: u8) {
    assert!(state.stack.last().expect("a spell").as_spell() == Some(id));
    all_pass(state, registry);
    expected.stack -= 1;
    expected.priority = Some(state.active_player);
    match spell {
        Spell::AnInstant | Spell::AnInstantFlashedBack => expected.takes_the_top_card(by, Zone::Hand),
        Spell::ASorcery | Spell::ASorceryFlashedBack => expected.players[usize::from(1 - by)].life -= 3,
        Spell::ACreature | Spell::ACreatureFromTheGraveyard => {
            *expected.of(id) = oracle::printed("Skaab Ruinator").on_the_battlefield(*expected.of(id), 0);
        }
        Spell::AnArtifact => {
            let seen = expected.of(id);
            (seen.zone, seen.sick) = (Zone::Battlefield, true);
        }
    }
    if spell.is_an_instant_or_sorcery() {
        rests_after_a_cast(expected, id, by, spell.is_from_the_graveyard());
    }
    assert!(the_same(&everything(state, registry), expected));
}

/// `expected` with `id`, an instant or sorcery spell of the player `by`
/// names, off the stack: in their graveyard, or in exile if it was cast
/// with flashback (CR 608.2n, 702.34a). It left the graveyard as it was
/// cast.
fn rests_after_a_cast(expected: &mut Everything, id: ObjectId, by: u8, flashed_back: bool) {
    if flashed_back {
        expected.goes_to(id, Zone::Exile);
    } else {
        expected.is_buried(id, by);
    }
}

/// The trigger of `source` is on top of the stack, at `target` if it has
/// one, with `under` entries under it, and is `source`'s controller's (CR
/// 603.3a; of a card in a graveyard, which has none, its owner's). Whether
/// anything is asked is the caller's to say.
fn its_trigger_is_on_top(state: &GameState, source: ObjectId, under: usize, target: Option<&Target>) {
    assert!(state.stack.len() == under + 1);
    match &state.stack[under] {
        StackEntry::Trigger(trigger) => {
            assert!(trigger.source.id == source);
            assert!(trigger.source.controller == state.get_object(source).expect("still an object").controller);
            assert!(trigger.source.chosen_targets.len() == usize::from(target.is_some()));
            assert!(trigger.source.chosen_targets.first() == target);
        }
        _ => panic!("a trigger is on top of the stack"),
    }
}

/// The player who has priority is asked, as their two triggers go on the
/// stack at once, in which order (CR 603.3b), and puts first the one the
/// engine names first. Which of the two that is, is the row's to read
/// from the stack.
fn puts_two_triggers_on_the_stack(state: &mut GameState, registry: &CardRegistry, whose: u8) {
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTriggerOrder { options, .. }, .. }) => {
            assert!(*player == PlayerId(whose) && options.len() == 2);
        }
        _ => panic!("their controller is asked in which order the two go on the stack"),
    }
    let order = Action::ResolveChoice { choice: ResolvedChoice::ChosenOrder(vec![0, 1]) };
    play(state, registry, &order);
    std::mem::forget(order);
    to_the_next_decision(state, registry);
}

/// The Grimoire of the Dead of the player `whose` names, with three study
/// counters on it.
fn a_grimoire(state: &mut GameState, registry: &mut CardRegistry, whose: u8) -> ObjectId {
    let card = registry.the_card(Box::new(GrimoireOfTheDead));
    let id = on_the_battlefield(state, registry, card, whose);
    state.get_object_mut(id).expect("just created").counters.insert(CounterType::Study, 3);
    id
}

/// In response to what is on the stack the player with priority uses
/// `grimoire`, "{T}, Remove three study counters from Grimoire of the
/// Dead and sacrifice it: Put all creature cards from all graveyards onto
/// the battlefield under your control. They're black Zombies in addition
/// to their other colors and types.", and each player passes: it resolves
/// first. `back` is the one creature card in any graveyard, in its
/// owner's, a card of that power and toughness. It is on the battlefield
/// under their control, a new object with no memory of the permanent it
/// was (CR 400.7). `expected` is changed to that.
fn comes_back_in_response(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, grimoire: ObjectId, back: ObjectId, (power, toughness): (i32, i32)) {
    let you = state.priority_player.expect("someone has priority");
    let depth = state.stack.len();
    let ability = the_ability(state, registry, grimoire, None).expect("the engine offers the ability");
    expected.is_buried(grimoire, you.0);
    is_activated(state, registry, expected, grimoire, &ability);
    std::mem::forget(ability);
    all_pass(state, registry);
    expected.stack -= 1;
    expected.priority = Some(state.active_player);
    let owner = expected.of(back).owner;
    expected.leaves_the_graveyard(back, owner.0);
    *expected.of(back) = Seen {
        zone: Zone::Battlefield, controller: you, sick: true, power_now: Some(power), toughness_now: Some(toughness), ..*expected.of(back)
    };
    assert!(state.stack.len() == depth && the_same(&everything(state, registry), expected));
    assert!(state.has_subtype(back, "Zombie", registry));
}

/// What Burning Vengeance's 2 damage is dealt to in a row: a player, a
/// creature or a planeswalker, of its controller's or of the other
/// player's.
#[derive(Clone, Copy, PartialEq)]
enum Burnt {
    TheOtherPlayer,
    ItsController,
    /// The other player's 2/2: it dies.
    TheirCreature,
    /// Its controller's 2/6: 2 damage is marked on it.
    ItsControllersCreature,
    /// The other player's planeswalker, of three loyalty: one is left.
    TheirPlaneswalker,
    /// Its controller's planeswalker, of two loyalty: none is left.
    ItsControllersPlaneswalker,
}

/// What stands beside a Burning Vengeance: what [`Burnt`] names, and what
/// is no target.
struct Bystanders {
    its_controllers_hermit: ObjectId,
    their_creature: ObjectId,
    its_controllers_creature: ObjectId,
    their_planeswalker: ObjectId,
    its_controllers_planeswalker: ObjectId,
}

impl Bystanders {
    /// A 2/6 creature, a 2/2 creature with hexproof and a planeswalker of
    /// two loyalty of the player `whose` names; a 2/2 creature and a planeswalker of three loyalty
    /// of the other player's; and, no target of anything `whose`
    /// controls, a 2/2 creature with hexproof, an artifact, a land and a
    /// creature card in the graveyard of the other player's.
    fn of(state: &mut GameState, registry: &mut CardRegistry, whose: u8) -> Bystanders {
        let other = 1 - whose;
        let its_controllers_creature = a_permanent(state, registry, Permanent::Stout, (whose, whose));
        let its_controllers_hermit = a_card_of(state, registry, A_HERMIT, whose, Zone::Battlefield);
        let its_controllers_planeswalker = a_permanent(state, registry, Permanent::Planeswalker, (whose, whose));
        state.get_object_mut(its_controllers_planeswalker).expect("just created").counters.insert(CounterType::Loyalty, 2);
        let their_creature = a_permanent(state, registry, Permanent::Creature, (other, other));
        let their_planeswalker = a_permanent(state, registry, Permanent::Planeswalker, (other, other));
        a_card_of(state, registry, A_HERMIT, other, Zone::Battlefield);
        a_permanent(state, registry, Permanent::Artifact, (other, other));
        a_permanent(state, registry, Permanent::Land, (other, other));
        in_the_graveyard(state, registry, A_CREATURE, other);
        Bystanders { its_controllers_hermit, their_creature, its_controllers_creature, their_planeswalker, its_controllers_planeswalker }
    }

    /// Each creature and each planeswalker the Vengeance's controller may
    /// aim it at.
    fn targets(&self) -> [ObjectId; 5] {
        [self.its_controllers_hermit, self.their_creature, self.its_controllers_creature, self.their_planeswalker, self.its_controllers_planeswalker]
    }

    /// The target `at` names, the Vengeance being the player `whose`
    /// names'.
    fn at(&self, at: Burnt, whose: u8) -> Target {
        match at {
            Burnt::TheOtherPlayer => Target::Player(PlayerId(1 - whose)),
            Burnt::ItsController => Target::Player(PlayerId(whose)),
            Burnt::TheirCreature => Target::Object(self.their_creature),
            Burnt::ItsControllersCreature => Target::Object(self.its_controllers_creature),
            Burnt::TheirPlaneswalker => Target::Object(self.their_planeswalker),
            Burnt::ItsControllersPlaneswalker => Target::Object(self.its_controllers_planeswalker),
        }
    }
}

/// The engine has come to where a player would receive priority, and the
/// Burning Vengeance `vengeance` has triggered: its controller is asked
/// what it is to be aimed at, each player and each of `options` and
/// nothing else (CR 603.3d, 115.4), and answers `target`. It is on the
/// stack over what was there, and `expected` is changed to that; and if
/// `then_another`, the engine asks for the target of another at once.
fn burning_vengeance_is_aimed(
    state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, vengeance: ObjectId, options: &[ObjectId], target: &Target, then_another: bool,
) {
    let under = state.stack.len();
    expected.asked = true;
    assert!(the_same(&everything(state, registry), expected));
    expected.asked = then_another;
    its_trigger_is_aimed_over_the_stack(state, registry, vengeance, options, &[PlayerId(0), PlayerId(1)], target.clone());
    its_trigger_is_on_top(state, vengeance, under, Some(target));
    expected.stack += 1;
    assert!(the_same(&everything(state, registry), expected));
}

/// Each player passes and the trigger of the Burning Vengeance `vengeance`
/// on top of the stack resolves: `expected` is changed to 2 damage dealt
/// to `target` ([`is_dealt_two`]), a planeswalker left with no loyalty in
/// its owner's graveyard (CR 704.5i). "This enchantment deals 2 damage":
/// it is the Vengeance that has dealt it, and not the spell, and nothing
/// else has been dealt any.
fn burning_vengeance_burns(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, vengeance: ObjectId, target: &Target) {
    all_pass(state, registry);
    let mut dealt = 0;
    for event in &state.events {
        if let GameEvent::NonCombatDamageDealt { source, target: struck, amount } = event {
            assert!(*source == vengeance && *amount == 2);
            match *struck {
                DamageTarget::Player(player) => {
                    assert!(*target == Target::Player(player));
                }
                DamageTarget::Object(id) => {
                    assert!(*target == Target::Object(id));
                }
            }
            dealt += 1;
        }
    }
    assert!(dealt == 1);
    expected.stack -= 1;
    expected.priority = Some(state.active_player);
    is_dealt_two(expected, target);
    if let Target::Object(id) = target {
        let seen = *expected.of(*id);
        if seen.zone == Zone::Battlefield && seen.toughness_now.is_none() && seen.counters == 0 {
            expected.is_buried(*id, seen.owner.0);
        }
    }
    assert!(the_same(&everything(state, registry), expected));
}

/// Burning Vengeance, "Whenever you cast a spell from your graveyard,
/// this enchantment deals 2 damage to any target.", on the battlefield
/// under the player `whose` names, who casts `spell` from their graveyard
/// (an instant or a sorcery with flashback, or the creature card that may
/// be cast from there) in a main phase of the player `turn` names: their
/// own, or, of an instant, the other player's too.
///
/// The spell is on the stack; and as a player would next receive priority
/// (CR 603.3) the Vengeance's controller is asked what it is aimed at:
/// either player, either's creature and either's planeswalker, its own
/// controller's creature with hexproof among them, and not the other
/// player's creature with hexproof (702.11b), an artifact, a land, the Vengeance itself, the spell or a card in a graveyard. It is
/// on the stack over the spell. Each player passes and it resolves,
/// "before the spell you cast from your graveyard" (2025-01-24): 2 damage
/// has been dealt to what `at` names, by the Vengeance, and the spell is
/// still on the stack with nothing of it done. Each player passes again
/// and the spell resolves as it does. Nothing else of the game has
/// changed.
fn burning_vengeance((spell, at, whose, turn): (Spell, Burnt, u8, u8)) {
    assert!(spell.is_from_the_graveyard() && (turn == whose || spell.is_cast_at_any_time()));
    let (mut registry, mut state, card) = board(Box::new(BurningVengeance));
    let vengeance = on_the_battlefield(&mut state, &registry, card, whose);
    let beside = Bystanders::of(&mut state, &mut registry, whose);
    a_library(&mut state, &mut registry, whose, 2);
    let id = a_card_to_cast(&mut state, &mut registry, spell, whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), turn);
    let mut expected = everything(&state, &registry);
    let target = beside.at(at, whose);

    is_cast(&mut state, &registry, &mut expected, spell, id, whose);
    to_the_next_decision(&mut state, &registry);
    burning_vengeance_is_aimed(&mut state, &registry, &mut expected, vengeance, &beside.targets(), &target, false);
    burning_vengeance_burns(&mut state, &registry, &mut expected, vengeance, &target);
    resolves(&mut state, &registry, &mut expected, spell, id, whose);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, target));
}

through_the_stack! {
    burning_vengeance_deals_two_damage_to_the_other_player_for_an_instant_flashed_back: burning_vengeance((Spell::AnInstantFlashedBack, Burnt::TheOtherPlayer, 0, 0));
    burning_vengeance_of_the_second_player_deals_two_damage_to_the_first: burning_vengeance((Spell::AnInstantFlashedBack, Burnt::TheOtherPlayer, 1, 1));
    burning_vengeance_deals_two_damage_for_an_instant_flashed_back_in_the_other_players_turn: burning_vengeance((Spell::AnInstantFlashedBack, Burnt::TheOtherPlayer, 0, 1));
    burning_vengeance_deals_two_damage_for_a_sorcery_flashed_back: burning_vengeance((Spell::ASorceryFlashedBack, Burnt::TheOtherPlayer, 0, 0));
    burning_vengeance_deals_two_damage_for_a_creature_spell_cast_from_the_graveyard: burning_vengeance((Spell::ACreatureFromTheGraveyard, Burnt::TheOtherPlayer, 0, 0));
    burning_vengeance_deals_two_damage_to_its_controller: burning_vengeance((Spell::AnInstantFlashedBack, Burnt::ItsController, 0, 0));
    burning_vengeance_destroys_the_other_players_two_two: burning_vengeance((Spell::AnInstantFlashedBack, Burnt::TheirCreature, 0, 0));
    burning_vengeance_marks_two_damage_on_its_controllers_two_six: burning_vengeance((Spell::ASorceryFlashedBack, Burnt::ItsControllersCreature, 1, 1));
    burning_vengeance_takes_two_of_three_loyalty: burning_vengeance((Spell::AnInstantFlashedBack, Burnt::TheirPlaneswalker, 0, 0));
    burning_vengeance_takes_the_last_two_loyalty_of_its_controllers_planeswalker: burning_vengeance((Spell::AnInstantFlashedBack, Burnt::ItsControllersPlaneswalker, 0, 0));
}

/// Burning Vengeance of the player `whose` names in the zone `there`,
/// and `spell` cast by its controller (or, in a zone with none, its
/// owner) if `theirs` is false and by the other player if it is true, in
/// a main phase of the caster's. One of the three is not as the text has
/// it: "Whenever you cast a spell from your graveyard": the Vengeance is
/// not on the battlefield (CR 113.6), it is not its controller who casts
/// (109.5), or the spell is not cast from a graveyard, a Skaab Ruinator
/// cast from the hand with three cards exiled from the graveyard among
/// those. Nothing triggers: the spell is alone on the stack, and it
/// resolves as it does. Nothing else of the game has changed.
fn burning_vengeance_does_nothing((spell, theirs, there, whose): (Spell, bool, Zone, u8)) {
    assert!(!spell.is_from_the_graveyard() || theirs || there != Zone::Battlefield);
    let (mut registry, mut state, card) = board(Box::new(BurningVengeance));
    let by = if theirs { 1 - whose } else { whose };
    is_somewhere(&mut state, &registry, card, there, whose);
    a_library(&mut state, &mut registry, by, 2);
    let id = a_card_to_cast(&mut state, &mut registry, spell, by);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(by), by);
    let mut expected = everything(&state, &registry);

    is_cast(&mut state, &registry, &mut expected, spell, id, by);
    to_the_next_decision(&mut state, &registry);
    assert!(the_same(&everything(&state, &registry), &expected));
    resolves(&mut state, &registry, &mut expected, spell, id, by);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    burning_vengeance_does_nothing_for_an_instant_cast_from_the_hand: burning_vengeance_does_nothing((Spell::AnInstant, false, Zone::Battlefield, 0));
    burning_vengeance_of_the_second_player_does_nothing_for_an_instant_cast_from_the_hand: burning_vengeance_does_nothing((Spell::AnInstant, false, Zone::Battlefield, 1));
    burning_vengeance_does_nothing_for_a_sorcery_cast_from_the_hand: burning_vengeance_does_nothing((Spell::ASorcery, false, Zone::Battlefield, 0));
    burning_vengeance_does_nothing_for_a_creature_spell_cast_from_the_hand_exiling_cards_of_the_graveyard: burning_vengeance_does_nothing((Spell::ACreature, false, Zone::Battlefield, 0));
    burning_vengeance_does_nothing_for_the_other_players_instant_flashed_back: burning_vengeance_does_nothing((Spell::AnInstantFlashedBack, true, Zone::Battlefield, 0));
    burning_vengeance_of_the_second_player_does_nothing_for_the_first_players_sorcery_flashed_back: burning_vengeance_does_nothing((Spell::ASorceryFlashedBack, true, Zone::Battlefield, 1));
    burning_vengeance_does_nothing_for_the_other_players_creature_spell_from_their_graveyard: burning_vengeance_does_nothing((Spell::ACreatureFromTheGraveyard, true, Zone::Battlefield, 0));
    burning_vengeance_in_its_owners_hand_does_nothing: burning_vengeance_does_nothing((Spell::AnInstantFlashedBack, false, Zone::Hand, 0));
    burning_vengeance_in_its_owners_graveyard_does_nothing: burning_vengeance_does_nothing((Spell::AnInstantFlashedBack, false, Zone::Graveyard, 0));
}

/// What happens with Burning Vengeance's trigger on the stack over the
/// spell cast from the graveyard, before either has resolved.
#[derive(Clone, Copy, PartialEq)]
enum BeforeItBurns {
    /// The other player counters the spell (Counterspell).
    TheSpellIsCountered,
    /// The other player destroys their own creature it is aimed at (Doom
    /// Blade).
    ItsTargetIsDestroyed,
    /// The other player destroys the Vengeance (Naturalize).
    TheVengeanceIsDestroyed,
}

/// Burning Vengeance of the player `whose` names, triggered by their
/// Think Twice cast from their graveyard in their main phase and aimed
/// at the other player's 2/2 creature or, where that is destroyed for
/// another reason than the damage, at that player too; and `how` it is
/// answered.
///
/// The spell countered, it is in exile (CR 702.34a) and no card is drawn;
/// the ability is of the spell having been cast and resolves all the
/// same, 2 damage to the creature, which dies. Its target destroyed, the
/// ability "doesn't resolve" (608.2b) and nothing is dealt damage; the
/// spell under it resolves. The Vengeance destroyed, the ability is on
/// the stack independently of it (113.7a), and "this enchantment deals 2
/// damage" of the enchantment as it last was (608.2h): the creature
/// dies, and the spell resolves. Nothing else of the game has changed.
fn burning_vengeance_answered((how, whose): (BeforeItBurns, u8)) {
    let (mut registry, mut state, card) = board(Box::new(BurningVengeance));
    let vengeance = on_the_battlefield(&mut state, &registry, card, whose);
    let creature = a_permanent(&mut state, &mut registry, Permanent::Creature, (1 - whose, 1 - whose));
    a_library(&mut state, &mut registry, whose, 2);
    let id = a_card_to_cast(&mut state, &mut registry, Spell::AnInstantFlashedBack, whose);
    let answer = match how {
        BeforeItBurns::TheSpellIsCountered => an_answer(&mut state, &mut registry, Box::new(Counterspell), 1 - whose),
        BeforeItBurns::ItsTargetIsDestroyed => an_answer(&mut state, &mut registry, Box::new(DoomBlade), 1 - whose),
        BeforeItBurns::TheVengeanceIsDestroyed => an_answer(&mut state, &mut registry, Box::new(Naturalize), 1 - whose),
    };
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);
    let target = Target::Object(creature);

    is_cast(&mut state, &registry, &mut expected, Spell::AnInstantFlashedBack, id, whose);
    to_the_next_decision(&mut state, &registry);
    burning_vengeance_is_aimed(&mut state, &registry, &mut expected, vengeance, &[creature], &target, false);
    match how {
        BeforeItBurns::TheSpellIsCountered => {
            answers_a_spell_under_the_top(&mut state, &registry, &mut expected, (answer, "Counterspell"), id);
            expected.goes_to(id, Zone::Exile);
            expected.stack -= 1;
        }
        BeforeItBurns::ItsTargetIsDestroyed => {
            // Destroyed before the Doom Blade that does it is in the same
            // graveyard (CR 608.2n).
            expected.is_buried(creature, 1 - whose);
            is_answered_with(&mut state, &registry, &mut expected, (answer, "Doom Blade"), creature);
            expected.a_creature_died = true;
        }
        BeforeItBurns::TheVengeanceIsDestroyed => {
            is_answered_with(&mut state, &registry, &mut expected, (answer, "Naturalize"), vengeance);
            expected.is_buried(vengeance, whose);
        }
    }
    assert!(the_same(&everything(&state, &registry), &expected));
    if how == BeforeItBurns::ItsTargetIsDestroyed {
        all_pass(&mut state, &registry);
        expected.stack -= 1;
        assert!(the_same(&everything(&state, &registry), &expected));
    } else {
        burning_vengeance_burns(&mut state, &registry, &mut expected, vengeance, &target);
    }
    if how != BeforeItBurns::TheSpellIsCountered {
        resolves(&mut state, &registry, &mut expected, Spell::AnInstantFlashedBack, id, whose);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, target));
}

/// In response to what is on the stack the player with priority passes,
/// and the other player counters `spell`, which is on the stack under a
/// trigger, with `answer`, their card of the Oracle's name `name`, for its
/// printed cost; each player passes and it resolves first (CR 117.7).
/// `expected` is changed to that answer resolved; that the spell is off
/// the stack, and where it is, is the row's to say.
fn answers_a_spell_under_the_top(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, (answer, name): (ObjectId, &str), spell: ObjectId) {
    let you = state.priority_player.expect("someone has priority");
    let (other, depth) = (1 - you.0, state.stack.len());
    comes_to_have_priority(state, registry, PlayerId(other));
    mana_for_symbols(state, PlayerId(other), oracle::cost(name));
    casts(state, registry, answer, vec![Target::Object(spell)]);
    all_pass(state, registry);
    assert!(state.stack.len() == depth - 1 && state.awaiting_action.is_none());
    expected.has_resolved(answer, Cast { by: other, flashback: false }, state.active_player);
}

through_the_stack! {
    burning_vengeance_deals_its_damage_though_the_spell_is_countered: burning_vengeance_answered((BeforeItBurns::TheSpellIsCountered, 0));
    burning_vengeance_of_the_second_player_deals_its_damage_though_the_spell_is_countered: burning_vengeance_answered((BeforeItBurns::TheSpellIsCountered, 1));
    burning_vengeance_does_nothing_once_its_target_is_gone: burning_vengeance_answered((BeforeItBurns::ItsTargetIsDestroyed, 0));
    burning_vengeance_destroyed_in_response_deals_its_damage_all_the_same: burning_vengeance_answered((BeforeItBurns::TheVengeanceIsDestroyed, 0));
}

/// Geistflame, "Geistflame deals 1 damage to any target.", cast with
/// "Flashback {3}{R}" by the player `whose` names, who controls a Burning
/// Vengeance, at the other player's 2/2 creature; the Vengeance's trigger
/// aimed at the same creature. The trigger resolves first (2025-01-24)
/// and the creature dies of its 2 damage. Geistflame's one target is
/// gone, so it doesn't resolve (CR 608.2b), deals no damage and is in
/// exile (702.34a). Nothing else of the game has changed.
fn burning_vengeance_burns_the_spells_own_target(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(BurningVengeance));
    let geistflame = registry.the_card(Box::new(Geistflame));
    let vengeance = on_the_battlefield(&mut state, &registry, card, whose);
    let creature = a_permanent(&mut state, &mut registry, Permanent::Creature, (1 - whose, 1 - whose));
    let spell = a_buried_card(&mut state, &registry, geistflame, whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);
    let target = Target::Object(creature);

    is_cast_from_the_graveyard(&mut state, &registry, &mut expected, spell, vec![target.clone()], whose, oracle::flashback_cost("Geistflame"));
    goes_on_the_stack(&mut expected, spell, whose);
    to_the_next_decision(&mut state, &registry);
    burning_vengeance_is_aimed(&mut state, &registry, &mut expected, vengeance, &[creature], &target, false);
    burning_vengeance_burns(&mut state, &registry, &mut expected, vengeance, &target);
    assert!(expected.of(creature).zone == Zone::Graveyard);
    all_pass(&mut state, &registry);
    expected.stack -= 1;
    expected.goes_to(spell, Zone::Exile);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, target));
}

through_the_stack! {
    burning_vengeance_destroys_the_target_of_the_spell_before_the_spell_resolves: burning_vengeance_burns_the_spells_own_target(0);
    burning_vengeance_of_the_second_player_destroys_the_target_of_the_spell_first: burning_vengeance_burns_the_spells_own_target(1);
}

/// Two Burning Vengeances, both under the player `whose` names or
/// (`one_each`) one of them under the other player, and a Think Twice
/// that `whose` casts from their graveyard in their main phase.
///
/// "Whenever you cast": with one each only the caster's triggers. With
/// both the caster's each triggers; their controller is asked in which
/// order the two go on the stack (CR 603.3b) and for the target of each,
/// and each deals 2 damage as it resolves: the second put on the stack
/// first, to its controller, and the first after, to the other player,
/// the spell still under them. Then the spell resolves. Nothing else of
/// the game has changed.
fn two_burning_vengeances((one_each, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(BurningVengeance));
    let vengeance = on_the_battlefield(&mut state, &registry, card, whose);
    let second = on_the_battlefield(&mut state, &registry, card, if one_each { 1 - whose } else { whose });
    a_library(&mut state, &mut registry, whose, 2);
    let id = a_card_to_cast(&mut state, &mut registry, Spell::AnInstantFlashedBack, whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);
    let (them, you) = (Target::Player(PlayerId(1 - whose)), Target::Player(PlayerId(whose)));

    is_cast(&mut state, &registry, &mut expected, Spell::AnInstantFlashedBack, id, whose);
    to_the_next_decision(&mut state, &registry);
    if one_each {
        burning_vengeance_is_aimed(&mut state, &registry, &mut expected, vengeance, &[], &them, false);
    } else {
        puts_two_triggers_on_the_stack(&mut state, &registry, whose);
        burning_vengeance_is_aimed(&mut state, &registry, &mut expected, vengeance, &[], &them, true);
        burning_vengeance_is_aimed(&mut state, &registry, &mut expected, second, &[], &you, false);
        burning_vengeance_burns(&mut state, &registry, &mut expected, second, &you);
    }
    burning_vengeance_burns(&mut state, &registry, &mut expected, vengeance, &them);
    resolves(&mut state, &registry, &mut expected, Spell::AnInstantFlashedBack, id, whose);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, them, you));
}

through_the_stack! {
    burning_vengeance_twice_deals_two_damage_twice: two_burning_vengeances((false, 0));
    burning_vengeance_twice_of_the_second_player_deals_two_damage_twice: two_burning_vengeances((false, 1));
    burning_vengeance_of_each_player_triggers_for_the_caster_only: two_burning_vengeances((true, 0));
    burning_vengeance_of_each_player_triggers_for_the_second_player_casting: two_burning_vengeances((true, 1));
}

/// Burning Vengeance of the player `whose` names, who casts Past in
/// Flames, "Each instant and sorcery card in your graveyard gains
/// flashback until end of turn. The flashback cost is equal to its mana
/// cost.", from their hand, a Divination in their graveyard. That spell
/// is not cast from a graveyard and nothing triggers. The Divination,
/// that prints no flashback, is then cast from the graveyard for its mana
/// cost, {2}{U}, with the flashback it has gained (CR 702.34a), and the
/// Vengeance triggers for it: 2 damage to the other player, and then the
/// Divination draws its two cards and is in exile. Nothing else of the
/// game has changed.
fn burning_vengeance_and_past_in_flames(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(BurningVengeance));
    let (flames, divination) = (registry.the_card(Box::new(PastInFlames)), registry.the_card(Box::new(Divination)));
    let vengeance = on_the_battlefield(&mut state, &registry, card, whose);
    a_library(&mut state, &mut registry, whose, 3);
    let id = a_buried_card(&mut state, &registry, divination, whose);
    let flames = state.create_card(flames, PlayerId(whose), Zone::Hand, &registry);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);
    let them = Target::Player(PlayerId(1 - whose));

    is_cast_from_hand_and_resolves(&mut state, &registry, &mut expected, flames, Vec::new(), whose, oracle::cost("Past in Flames"));
    expected.effects_until_end_of_turn += 1;
    nothing_has_triggered(&state, &registry, &expected);
    is_cast_from_the_graveyard(&mut state, &registry, &mut expected, id, Vec::new(), whose, oracle::cost("Divination"));
    goes_on_the_stack(&mut expected, id, whose);
    to_the_next_decision(&mut state, &registry);
    burning_vengeance_is_aimed(&mut state, &registry, &mut expected, vengeance, &[], &them, false);
    burning_vengeance_burns(&mut state, &registry, &mut expected, vengeance, &them);
    all_pass(&mut state, &registry);
    expected.stack -= 1;
    expected.takes_the_top_card(whose, Zone::Hand);
    expected.takes_the_top_card(whose, Zone::Hand);
    expected.goes_to(id, Zone::Exile);
    // The flashback it had gained went with the object it was (400.7).
    expected.effects_until_end_of_turn -= 1;
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, them));
}

/// Burning Vengeance of the player `whose` names, who controls a Moorland
/// Haunt too and activates its "{W}{U}, {T}, Exile a creature card from
/// your graveyard: Create a 1/1 white Spirit creature token with flying."
/// "Burning Vengeance doesn't trigger when you activate an ability of a
/// card in your graveyard" (2025-01-24), and so not for an ability that
/// is paid for with one: the card is exiled, the ability is alone on the
/// stack, and it resolves. Nothing else of the game has changed.
fn burning_vengeance_and_moorland_haunt(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(BurningVengeance));
    let haunt = registry.the_card(Box::new(MoorlandHaunt));
    on_the_battlefield(&mut state, &registry, card, whose);
    let haunt = on_the_battlefield(&mut state, &registry, haunt, whose);
    let dead = in_the_graveyard(&mut state, &mut registry, A_CREATURE, whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);

    expected.goes_to(dead, Zone::Exile);
    expected.leaves_the_graveyard(dead, whose);
    is_tapped_for(&mut state, &registry, &mut expected, haunt, ("Moorland Haunt", 1), None);
    to_the_next_decision(&mut state, &registry);
    assert!(state.awaiting_action.is_none() && the_same(&everything(&state, &registry), &expected));
    all_pass(&mut state, &registry);
    expected.stack -= 1;
    are_new_tokens(&state, &registry, &mut expected, (dead, 1, whose), (1, 1), Color::White, "Spirit", &[Keyword::Flying]);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    burning_vengeance_triggers_for_a_card_that_has_gained_flashback_and_not_for_what_gave_it: burning_vengeance_and_past_in_flames(0);
    burning_vengeance_of_the_second_player_triggers_for_a_card_that_has_gained_flashback: burning_vengeance_and_past_in_flames(1);
    burning_vengeance_does_nothing_for_an_ability_paid_for_with_a_card_of_the_graveyard: burning_vengeance_and_moorland_haunt(0);
}

/// Burning Vengeance, the card of one player and controlled by the other,
/// the one `whose` names. "Whenever you cast a spell from your graveyard"
/// is of its controller (CR 109.5): Think Twice cast from the graveyard by
/// its owner (`by_its_owner`) in their main phase triggers nothing, and by
/// its controller in theirs it triggers, its controller is asked what it is
/// aimed at, and it deals 2 damage to its owner before the spell resolves.
/// Nothing else of the game has changed.
fn burning_vengeance_of_the_other_players((by_its_owner, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(BurningVengeance));
    let owner = 1 - whose;
    let vengeance = on_the_battlefield(&mut state, &registry, card, owner);
    state.get_object_mut(vengeance).expect("just created").controller = PlayerId(whose);
    let by = if by_its_owner { owner } else { whose };
    a_library(&mut state, &mut registry, by, 2);
    let id = a_card_to_cast(&mut state, &mut registry, Spell::AnInstantFlashedBack, by);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(by), by);
    let mut expected = everything(&state, &registry);
    let target = Target::Player(PlayerId(owner));

    is_cast(&mut state, &registry, &mut expected, Spell::AnInstantFlashedBack, id, by);
    to_the_next_decision(&mut state, &registry);
    if by_its_owner {
        assert!(the_same(&everything(&state, &registry), &expected));
    } else {
        burning_vengeance_is_aimed(&mut state, &registry, &mut expected, vengeance, &[], &target, false);
        burning_vengeance_burns(&mut state, &registry, &mut expected, vengeance, &target);
    }
    resolves(&mut state, &registry, &mut expected, Spell::AnInstantFlashedBack, id, by);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, target));
}

/// Burning Vengeance of the player `whose` names, who casts two Think
/// Twices from their graveyard in one main phase, the second once the first
/// has resolved or, `in_response`, with the Vengeance's trigger for the
/// first still on the stack. "Whenever": it triggers for each, and each of
/// the two triggers deals 2 damage to the other player as it resolves,
/// before the spell it is for. Nothing else of the game has changed.
fn burning_vengeance_for_each_spell((in_response, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(BurningVengeance));
    let vengeance = on_the_battlefield(&mut state, &registry, card, whose);
    a_library(&mut state, &mut registry, whose, 3);
    let first = a_card_to_cast(&mut state, &mut registry, Spell::AnInstantFlashedBack, whose);
    let second = a_card_to_cast(&mut state, &mut registry, Spell::AnInstantFlashedBack, whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);
    let them = Target::Player(PlayerId(1 - whose));

    is_cast(&mut state, &registry, &mut expected, Spell::AnInstantFlashedBack, first, whose);
    to_the_next_decision(&mut state, &registry);
    burning_vengeance_is_aimed(&mut state, &registry, &mut expected, vengeance, &[], &them, false);
    if !in_response {
        burning_vengeance_burns(&mut state, &registry, &mut expected, vengeance, &them);
        resolves(&mut state, &registry, &mut expected, Spell::AnInstantFlashedBack, first, whose);
    }
    is_cast(&mut state, &registry, &mut expected, Spell::AnInstantFlashedBack, second, whose);
    to_the_next_decision(&mut state, &registry);
    burning_vengeance_is_aimed(&mut state, &registry, &mut expected, vengeance, &[], &them, false);
    burning_vengeance_burns(&mut state, &registry, &mut expected, vengeance, &them);
    resolves(&mut state, &registry, &mut expected, Spell::AnInstantFlashedBack, second, whose);
    if in_response {
        burning_vengeance_burns(&mut state, &registry, &mut expected, vengeance, &them);
        resolves(&mut state, &registry, &mut expected, Spell::AnInstantFlashedBack, first, whose);
    }
    assert!(state.players[usize::from(1 - whose)].life == 16);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, them));
}

/// Burning Vengeance of the player `whose` names, who casts Devil's Play,
/// "Devil's Play deals X damage to any target.", with "Flashback
/// {X}{R}{R}{R}" at the other player, X being `x` of the `most` mana they
/// have beside the {R}{R}{R}. What X is is asked as it is cast, where there
/// is any choice of it (CR 107.3a, 601.2b); it is cast from the graveyard
/// all the same, and the Vengeance triggers: 2 damage to the other player,
/// and then X from the spell, which is in exile. Nothing else of the game
/// has changed.
fn burning_vengeance_and_devils_play(((x, most), whose): ((u32, u32), u8)) {
    let (mut registry, mut state, card) = board(Box::new(BurningVengeance));
    let vengeance = on_the_battlefield(&mut state, &registry, card, whose);
    let plays = registry.the_card(Box::new(DevilsPlay));
    let spell = a_buried_card(&mut state, &registry, plays, whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);
    let them = Target::Player(PlayerId(1 - whose));

    mana_for_symbols(&mut state, PlayerId(whose), oracle::flashback_cost("Devil's Play"));
    state.players[usize::from(whose)].mana_pool.add(ManaType::Colorless, most);
    casts_for_x(&mut state, &registry, spell, vec![them.clone()], (x, most, ManaType::Colorless));
    goes_on_the_stack(&mut expected, spell, whose);
    expected.players[usize::from(whose)].mana = most - x;
    to_the_next_decision(&mut state, &registry);
    burning_vengeance_is_aimed(&mut state, &registry, &mut expected, vengeance, &[], &them, false);
    burning_vengeance_burns(&mut state, &registry, &mut expected, vengeance, &them);
    all_pass(&mut state, &registry);
    expected.stack -= 1;
    expected.players[usize::from(1 - whose)].life -= i32::try_from(x).expect("small");
    expected.goes_to(spell, Zone::Exile);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, them));
}

/// Burning Vengeance and Rooftop Storm, "You may pay {0} rather than pay
/// the mana cost for Zombie creature spells you cast.", of the player
/// `whose` names, who casts Skaab Ruinator, a Zombie Horror, from their
/// graveyard, "You may cast this card from your graveyard.", for {0} and
/// three creature cards exiled. It is cast from the graveyard whatever is
/// paid for it, and the Vengeance triggers: 2 damage to the other player,
/// and then the Ruinator is on the battlefield. Nothing else of the game
/// has changed.
fn burning_vengeance_and_rooftop_storm(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(BurningVengeance));
    let vengeance = on_the_battlefield(&mut state, &registry, card, whose);
    let storm = registry.the_card(Box::new(RooftopStorm));
    on_the_battlefield(&mut state, &registry, storm, whose);
    let id = a_card_to_cast(&mut state, &mut registry, Spell::ACreatureFromTheGraveyard, whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);
    let them = Target::Player(PlayerId(1 - whose));

    let dead = exiled_for(id);
    let cast = with_flashback_for(id, Vec::new(), &[]);
    is_asked_what_to_exile(&mut state, &registry, &expected, cast, &dead, (3, 3));
    is_cast_exiling(&mut state, &registry, &mut expected, id, whose, &dead);
    goes_on_the_stack(&mut expected, id, whose);
    to_the_next_decision(&mut state, &registry);
    burning_vengeance_is_aimed(&mut state, &registry, &mut expected, vengeance, &[], &them, false);
    burning_vengeance_burns(&mut state, &registry, &mut expected, vengeance, &them);
    resolves(&mut state, &registry, &mut expected, Spell::ACreatureFromTheGraveyard, id, whose);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state, them));
}

through_the_stack! {
    burning_vengeance_of_the_second_players_triggers_for_the_first_who_controls_it: burning_vengeance_of_the_other_players((false, 0));
    burning_vengeance_of_the_first_players_triggers_for_the_second_who_controls_it: burning_vengeance_of_the_other_players((false, 1));
    burning_vengeance_controlled_by_the_other_player_does_nothing_for_its_owner: burning_vengeance_of_the_other_players((true, 0));
    burning_vengeance_triggers_for_each_of_two_spells: burning_vengeance_for_each_spell((false, 0));
    burning_vengeance_triggers_for_a_second_spell_cast_in_response: burning_vengeance_for_each_spell((true, 1));
    burning_vengeance_triggers_for_a_spell_flashed_back_with_two_paid_for_x: burning_vengeance_and_devils_play(((2, 2), 0));
    burning_vengeance_triggers_for_a_spell_flashed_back_with_one_of_two_paid_for_x: burning_vengeance_and_devils_play(((1, 2), 1));
    burning_vengeance_triggers_for_a_spell_flashed_back_with_nothing_for_x: burning_vengeance_and_devils_play(((0, 0), 0));
    burning_vengeance_triggers_for_a_creature_spell_cast_from_the_graveyard_for_no_mana: burning_vengeance_and_rooftop_storm(0);
}

/// `expected` with the Charmbreaker Devils `devils` given +4/+0 until end
/// of turn.
fn has_grown(expected: &mut Everything, devils: ObjectId) {
    let seen = expected.of(devils);
    seen.power_now = seen.power_now.map(|power| power + 4);
    expected.effects_until_end_of_turn += 1;
}

/// The trigger of the Charmbreaker Devils `devils` has gone on the stack
/// over what was there, `expected`, with no target and nothing asked.
fn charmbreaker_devils_have_triggered(state: &GameState, registry: &CardRegistry, expected: &mut Everything, devils: ObjectId) {
    its_trigger_is_on_top(state, devils, expected.stack, None);
    expected.stack += 1;
    assert!(the_same(&everything(state, registry), expected));
}

/// Each player passes and the trigger of `devils` on top of the stack
/// resolves: `expected` is changed to what [`has_grown`] says.
fn charmbreaker_devils_grow(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, devils: ObjectId) {
    all_pass(state, registry);
    expected.stack -= 1;
    expected.priority = Some(state.active_player);
    has_grown(expected, devils);
    assert!(the_same(&everything(state, registry), expected));
}

/// Charmbreaker Devils, a 4/4, "Whenever you cast an instant or sorcery
/// spell, this creature gets +4/+0 until end of turn.", on the
/// battlefield under the player `whose` names beside another creature of
/// theirs and one of the other player's. Their controller casts `spell`,
/// an instant or a sorcery, from their hand or their graveyard, in a main
/// phase of the player `turn` names: their own, or, of an instant, the
/// other player's too.
///
/// The Devils' ability is on the stack over the spell with no target (CR
/// 603.3); each player passes and it resolves with the spell still under
/// it: the Devils are 8/4 with no keyword, and no other creature is
/// changed. Then the spell resolves as it does. Nothing else of the game
/// has changed.
fn charmbreaker_devils((spell, whose, turn): (Spell, u8, u8)) {
    assert!(spell.is_an_instant_or_sorcery() && (turn == whose || spell.is_cast_at_any_time()));
    let (mut registry, mut state, card) = board(Box::new(CharmbreakerDevils));
    let devils = on_the_battlefield(&mut state, &registry, card, whose);
    a_permanent(&mut state, &mut registry, Permanent::Creature, (whose, whose));
    a_permanent(&mut state, &mut registry, Permanent::Creature, (1 - whose, 1 - whose));
    a_library(&mut state, &mut registry, whose, 2);
    let id = a_card_to_cast(&mut state, &mut registry, spell, whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), turn);
    let mut expected = everything(&state, &registry);
    has_what_is_printed(&state, &registry, devils, oracle::printed("Charmbreaker Devils"));

    is_cast(&mut state, &registry, &mut expected, spell, id, whose);
    to_the_next_decision(&mut state, &registry);
    charmbreaker_devils_have_triggered(&state, &registry, &mut expected, devils);
    charmbreaker_devils_grow(&mut state, &registry, &mut expected, devils);
    assert!(state.effective_power(devils, &registry) == Some(8) && state.effective_toughness(devils, &registry) == Some(4));
    has_the_type_line_printed(&state, &registry, devils, oracle::printed("Charmbreaker Devils"));
    resolves(&mut state, &registry, &mut expected, spell, id, whose);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    charmbreaker_devils_get_four_power_for_an_instant: charmbreaker_devils((Spell::AnInstant, 0, 0));
    charmbreaker_devils_of_the_second_player_get_four_power_for_an_instant: charmbreaker_devils((Spell::AnInstant, 1, 1));
    charmbreaker_devils_get_four_power_for_an_instant_cast_in_the_other_players_turn: charmbreaker_devils((Spell::AnInstant, 0, 1));
    charmbreaker_devils_get_four_power_for_a_sorcery: charmbreaker_devils((Spell::ASorcery, 0, 0));
    charmbreaker_devils_of_the_second_player_get_four_power_for_a_sorcery: charmbreaker_devils((Spell::ASorcery, 1, 1));
    charmbreaker_devils_get_four_power_for_an_instant_flashed_back: charmbreaker_devils((Spell::AnInstantFlashedBack, 0, 0));
    charmbreaker_devils_get_four_power_for_a_sorcery_flashed_back: charmbreaker_devils((Spell::ASorceryFlashedBack, 0, 0));
}

/// Charmbreaker Devils of the player `whose` names in the zone `there`,
/// and `spell` cast by their controller (or, in a zone with none, their
/// owner) if `theirs` is false and by the other player if it is true, in
/// a main phase of the caster's. One of the three is not as the text has
/// it: "Whenever you cast an instant or sorcery spell": the Devils are
/// not on the battlefield (CR 113.6), it is not their controller who
/// casts (109.5), or the spell is a creature or an artifact spell.
/// Nothing triggers: the spell is alone on the stack, and it resolves as
/// it does. Nothing else of the game has changed.
fn charmbreaker_devils_stay_as_they_are((spell, theirs, there, whose): (Spell, bool, Zone, u8)) {
    assert!(!spell.is_an_instant_or_sorcery() || theirs || there != Zone::Battlefield);
    // A Ruinator is cast with three creature cards of a graveyard and no
    // others there.
    assert!(there != Zone::Graveyard || spell.is_an_instant_or_sorcery());
    let (mut registry, mut state, card) = board(Box::new(CharmbreakerDevils));
    let by = if theirs { 1 - whose } else { whose };
    is_somewhere(&mut state, &registry, card, there, whose);
    a_library(&mut state, &mut registry, by, 2);
    let id = a_card_to_cast(&mut state, &mut registry, spell, by);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(by), by);
    let mut expected = everything(&state, &registry);

    is_cast(&mut state, &registry, &mut expected, spell, id, by);
    to_the_next_decision(&mut state, &registry);
    assert!(the_same(&everything(&state, &registry), &expected));
    resolves(&mut state, &registry, &mut expected, spell, id, by);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    charmbreaker_devils_get_nothing_for_a_creature_spell: charmbreaker_devils_stay_as_they_are((Spell::ACreature, false, Zone::Battlefield, 0));
    charmbreaker_devils_get_nothing_for_a_creature_spell_cast_from_the_graveyard: charmbreaker_devils_stay_as_they_are((Spell::ACreatureFromTheGraveyard, false, Zone::Battlefield, 0));
    charmbreaker_devils_get_nothing_for_an_artifact_spell: charmbreaker_devils_stay_as_they_are((Spell::AnArtifact, false, Zone::Battlefield, 1));
    charmbreaker_devils_get_nothing_for_the_other_players_instant: charmbreaker_devils_stay_as_they_are((Spell::AnInstant, true, Zone::Battlefield, 0));
    charmbreaker_devils_of_the_second_player_get_nothing_for_the_first_players_sorcery: charmbreaker_devils_stay_as_they_are((Spell::ASorcery, true, Zone::Battlefield, 1));
    charmbreaker_devils_get_nothing_for_the_other_players_sorcery_flashed_back: charmbreaker_devils_stay_as_they_are((Spell::ASorceryFlashedBack, true, Zone::Battlefield, 0));
    charmbreaker_devils_in_their_owners_hand_do_not_trigger: charmbreaker_devils_stay_as_they_are((Spell::AnInstant, false, Zone::Hand, 0));
    charmbreaker_devils_in_their_owners_graveyard_do_not_trigger: charmbreaker_devils_stay_as_they_are((Spell::AnInstant, false, Zone::Graveyard, 1));
}

/// What happens to Charmbreaker Devils beyond one spell cast.
#[derive(Clone, Copy, PartialEq)]
enum Charmed {
    /// Two instants are cast, the second once the first has resolved.
    ByOneSpellAfterAnother,
    /// Two are cast, the second with the first trigger on the stack.
    ByASpellInResponse,
    /// The other player counters the spell under the trigger.
    ThoughTheSpellIsCountered,
    /// Two Devils of the same controller.
    BothOfTwo,
    /// The other player destroys the Devils under the trigger.
    NotOnceDestroyed,
    /// The same, and their owner puts them back onto the battlefield
    /// before the trigger resolves (Grimoire of the Dead).
    NotAsANewObject,
}

/// Charmbreaker Devils of the player `whose` names, who casts Think Twice
/// from their hand in their main phase; and what `how` says.
///
/// Two spells cast give +4/+0 twice, whether the second is cast after the
/// first has resolved or in response to its trigger: the Devils are 12/4.
/// The spell countered, the ability is of its having been cast and
/// resolves all the same. Of two Devils each has its own ability, their
/// controller is asked in which order they go on the stack (CR 603.3b),
/// and each gets +4/+0. The Devils destroyed in response, the ability is
/// on the stack without them (113.7a) and there is nothing for it to
/// change; and put onto the battlefield again before it resolves, they
/// are a new object and not "this creature" (400.7): a 4/4. The spell
/// resolves in each unless it was countered. Nothing else of the game has
/// changed.
fn charmbreaker_devils_more((how, whose): (Charmed, u8)) {
    let (mut registry, mut state, card) = board(Box::new(CharmbreakerDevils));
    let devils = on_the_battlefield(&mut state, &registry, card, whose);
    let others = if how == Charmed::BothOfTwo { on_the_battlefield(&mut state, &registry, card, whose) } else { devils };
    a_library(&mut state, &mut registry, whose, 3);
    let id = a_card_to_cast(&mut state, &mut registry, Spell::AnInstant, whose);
    let second = if matches!(how, Charmed::ByOneSpellAfterAnother | Charmed::ByASpellInResponse) { a_card_to_cast(&mut state, &mut registry, Spell::AnInstant, whose) } else { id };
    let answer = match how {
        Charmed::ThoughTheSpellIsCountered => an_answer(&mut state, &mut registry, Box::new(Counterspell), 1 - whose),
        Charmed::NotOnceDestroyed | Charmed::NotAsANewObject => an_answer(&mut state, &mut registry, Box::new(DoomBlade), 1 - whose),
        _ => id,
    };
    let grimoire = if how == Charmed::NotAsANewObject { a_grimoire(&mut state, &mut registry, whose) } else { id };
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);

    is_cast(&mut state, &registry, &mut expected, Spell::AnInstant, id, whose);
    to_the_next_decision(&mut state, &registry);
    if how == Charmed::BothOfTwo {
        expected.asked = true;
        assert!(the_same(&everything(&state, &registry), &expected));
        expected.asked = false;
        puts_two_triggers_on_the_stack(&mut state, &registry, whose);
        its_trigger_is_on_top(&state, others, 2, None);
        expected.stack += 2;
        assert!(the_same(&everything(&state, &registry), &expected));
    } else {
        charmbreaker_devils_have_triggered(&state, &registry, &mut expected, devils);
    }
    match how {
        Charmed::ByOneSpellAfterAnother => {
            charmbreaker_devils_grow(&mut state, &registry, &mut expected, devils);
            resolves(&mut state, &registry, &mut expected, Spell::AnInstant, id, whose);
            is_cast(&mut state, &registry, &mut expected, Spell::AnInstant, second, whose);
            to_the_next_decision(&mut state, &registry);
            charmbreaker_devils_have_triggered(&state, &registry, &mut expected, devils);
            charmbreaker_devils_grow(&mut state, &registry, &mut expected, devils);
            assert!(state.effective_power(devils, &registry) == Some(12));
            resolves(&mut state, &registry, &mut expected, Spell::AnInstant, second, whose);
        }
        Charmed::ByASpellInResponse => {
            is_cast(&mut state, &registry, &mut expected, Spell::AnInstant, second, whose);
            to_the_next_decision(&mut state, &registry);
            charmbreaker_devils_have_triggered(&state, &registry, &mut expected, devils);
            charmbreaker_devils_grow(&mut state, &registry, &mut expected, devils);
            resolves(&mut state, &registry, &mut expected, Spell::AnInstant, second, whose);
            charmbreaker_devils_grow(&mut state, &registry, &mut expected, devils);
            assert!(state.effective_power(devils, &registry) == Some(12));
            resolves(&mut state, &registry, &mut expected, Spell::AnInstant, id, whose);
        }
        Charmed::ThoughTheSpellIsCountered => {
            answers_a_spell_under_the_top(&mut state, &registry, &mut expected, (answer, "Counterspell"), id);
            expected.is_buried(id, whose);
            expected.stack -= 1;
            charmbreaker_devils_grow(&mut state, &registry, &mut expected, devils);
        }
        Charmed::BothOfTwo => {
            charmbreaker_devils_grow(&mut state, &registry, &mut expected, others);
            charmbreaker_devils_grow(&mut state, &registry, &mut expected, devils);
            resolves(&mut state, &registry, &mut expected, Spell::AnInstant, id, whose);
        }
        Charmed::NotOnceDestroyed | Charmed::NotAsANewObject => {
            is_answered_with(&mut state, &registry, &mut expected, (answer, "Doom Blade"), devils);
            expected.is_buried(devils, whose);
            expected.a_creature_died = true;
            if how == Charmed::NotAsANewObject {
                comes_back_in_response(&mut state, &registry, &mut expected, grimoire, devils, (4, 4));
            }
            all_pass(&mut state, &registry);
            expected.stack -= 1;
            assert!(the_same(&everything(&state, &registry), &expected));
            resolves(&mut state, &registry, &mut expected, Spell::AnInstant, id, whose);
        }
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    charmbreaker_devils_get_four_power_for_each_of_two_instants: charmbreaker_devils_more((Charmed::ByOneSpellAfterAnother, 0));
    charmbreaker_devils_get_four_power_for_an_instant_cast_in_response_too: charmbreaker_devils_more((Charmed::ByASpellInResponse, 1));
    charmbreaker_devils_get_four_power_though_the_spell_is_countered: charmbreaker_devils_more((Charmed::ThoughTheSpellIsCountered, 0));
    charmbreaker_devils_two_of_one_player_each_get_four_power: charmbreaker_devils_more((Charmed::BothOfTwo, 0));
    charmbreaker_devils_destroyed_in_response_get_nothing: charmbreaker_devils_more((Charmed::NotOnceDestroyed, 0));
    charmbreaker_devils_destroyed_and_put_back_in_response_get_nothing: charmbreaker_devils_more((Charmed::NotAsANewObject, 0));
}

/// Charmbreaker Devils of the player `whose` names, who casts Think Twice
/// in the end step of their own turn. The Devils are 8/4 once the trigger
/// has resolved, and still in that end step once the spell has. The turn
/// ends: in its cleanup step "until end of turn" ends (CR 514.2), and in
/// the other player's upkeep, where the Devils' "At the beginning of your
/// upkeep" does not trigger, they are a 4/4 again. Nothing else of the
/// game has changed but the turn.
fn charmbreaker_devils_until_end_of_turn(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(CharmbreakerDevils));
    let devils = on_the_battlefield(&mut state, &registry, card, whose);
    a_library(&mut state, &mut registry, whose, 2);
    let id = a_card_to_cast(&mut state, &mut registry, Spell::AnInstant, whose);
    before_the_turn_of(&mut state, 1 - whose);
    let mut expected = everything(&state, &registry);

    is_cast(&mut state, &registry, &mut expected, Spell::AnInstant, id, whose);
    to_the_next_decision(&mut state, &registry);
    charmbreaker_devils_have_triggered(&state, &registry, &mut expected, devils);
    charmbreaker_devils_grow(&mut state, &registry, &mut expected, devils);
    resolves(&mut state, &registry, &mut expected, Spell::AnInstant, id, whose);
    assert!(state.step == Step::EndStep && state.effective_power(devils, &registry) == Some(8));

    the_upkeep_begins(&mut state, &registry, &mut expected, 1 - whose);
    expected.of(devils).power_now = Some(4);
    expected.effects_until_end_of_turn = 0;
    nothing_has_triggered(&state, &registry, &expected);
    has_what_is_printed(&state, &registry, devils, oracle::printed("Charmbreaker Devils"));
    std::mem::forget((registry, state));
}

through_the_stack! {
    charmbreaker_devils_have_the_four_power_until_the_turn_ends: charmbreaker_devils_until_end_of_turn(0);
    charmbreaker_devils_of_the_second_player_have_the_four_power_until_the_turn_ends: charmbreaker_devils_until_end_of_turn(1);
}

/// Charmbreaker Devils of the player `whose` names, in whose graveyard is
/// no instant or sorcery card as their upkeep begins. "At the beginning of
/// your upkeep, return an instant or sorcery card at random from your
/// graveyard to your hand." has triggered, and in response they cast Think
/// Twice from their hand, for which the Devils' other ability triggers.
///
/// That one resolves and the Devils are 8/4; Think Twice resolves, a card
/// is drawn and Think Twice is in their graveyard; and then the first
/// ability returns it to their hand: "Because the first ability doesn't
/// target the instant or sorcery card, any instants or sorceries put into
/// your graveyard in response to that ability may be returned to your
/// hand." (2017-11-17). Nothing else of the game has changed but the turn.
fn charmbreaker_devils_in_their_controllers_upkeep(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(CharmbreakerDevils));
    let devils = on_the_battlefield(&mut state, &registry, card, whose);
    a_library(&mut state, &mut registry, whose, 2);
    let id = a_card_to_cast(&mut state, &mut registry, Spell::AnInstant, whose);
    before_the_turn_of(&mut state, whose);
    let mut expected = everything(&state, &registry);

    the_upkeep_begins(&mut state, &registry, &mut expected, whose);
    charmbreaker_devils_have_triggered(&state, &registry, &mut expected, devils);
    is_cast(&mut state, &registry, &mut expected, Spell::AnInstant, id, whose);
    to_the_next_decision(&mut state, &registry);
    charmbreaker_devils_have_triggered(&state, &registry, &mut expected, devils);
    charmbreaker_devils_grow(&mut state, &registry, &mut expected, devils);
    resolves(&mut state, &registry, &mut expected, Spell::AnInstant, id, whose);
    assert!(state.stack.len() == 1 && expected.of(id).zone == Zone::Graveyard);

    all_pass(&mut state, &registry);
    expected.stack -= 1;
    expected.goes_to(id, Zone::Hand);
    expected.leaves_the_graveyard(id, whose);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    charmbreaker_devils_return_an_instant_card_put_into_the_graveyard_in_response: charmbreaker_devils_in_their_controllers_upkeep(0);
    charmbreaker_devils_of_the_second_player_return_an_instant_card_cast_in_response: charmbreaker_devils_in_their_controllers_upkeep(1);
}

/// A 3/3 artifact creature card that prints no text.
const A_GOLEM: Plain = Plain { name: "Plain Golem", types: &[CardType::Artifact, CardType::Creature], power: Some(3), toughness: Some(3), ..A_CREATURE };

/// A double-faced card with an enchantment on its front face and a 1/1
/// creature on its back, neither with any text. No card of the pool has a
/// creature on its back face alone.
struct AnOmen;

impl CardBehavior for AnOmen {
    fn card_data(&self) -> crate::cards::CardData {
        crate::cards::CardData { name: "Plain Omen".into(), card_types: vec![CardType::Enchantment], ..crate::cards::CardData::default() }
    }

    fn back_face_data(&self) -> Option<crate::cards::CardData> {
        Some(crate::cards::CardData { name: "Plain Omen Come True".into(), card_types: vec![CardType::Creature], power: Some(1), toughness: Some(1), ..crate::cards::CardData::default() })
    }
}

/// A card in the hand or the library of a player whose Civilized Scholar
/// has them draw and discard.
#[derive(Clone, Copy, PartialEq)]
enum Held {
    ACreature,
    /// An artifact creature card.
    AnArtifactCreature,
    /// Villagers of Estwald, a creature on each of its two faces.
    ATwoFacedCreature,
    /// [`AnOmen`], an enchantment card with a creature on its back face.
    ACreatureOnItsBackOnly,
    ASorcery,
    ALand,
}

impl Held {
    /// Whether it is a creature card: "While a double-faced card is
    /// outside the game or in a zone other than the battlefield or stack,
    /// it has only the characteristics of its front face." (CR 712.6a)
    fn is_a_creature_card(self) -> bool {
        matches!(self, Held::ACreature | Held::AnArtifactCreature | Held::ATwoFacedCreature)
    }

    /// One of it, of the player `whose` names, in their hand, or on the
    /// bottom of their library.
    fn dealt(self, state: &mut GameState, registry: &mut CardRegistry, whose: u8, zone: Zone) -> ObjectId {
        let card = match self {
            Held::ACreature => A_CREATURE.id_in(registry),
            Held::AnArtifactCreature => A_GOLEM.id_in(registry),
            Held::ATwoFacedCreature => registry.the_card(Box::new(VillagersOfEstwald)),
            Held::ACreatureOnItsBackOnly => registry.the_card(Box::new(AnOmen)),
            Held::ASorcery => A_SORCERY_CARD.id_in(registry),
            Held::ALand => Permanent::Land.card().id_in(registry),
        };
        let id = state.create_card(card, PlayerId(whose), zone, registry);
        if zone == Zone::Library {
            state.players[usize::from(whose)].library_order.push(id);
        }
        id
    }
}

/// The ability of the Civilized Scholar `scholar`, activated by the player
/// `whose` names and on top of the stack, resolves once each player has
/// passed: "Draw a card, then discard a card." `hand` is that player's
/// hand but for the card drawn, if there is a library to draw it from.
/// With two cards or more in it the engine asks them which one, each of
/// that hand and nothing else, and is answered the one `discard` counts to
/// from none, the card drawn being the last; one card is discarded with
/// nothing asked (CR 701.9b), and of an empty hand none is. `expected` is
/// changed to that. The card discarded.
fn draws_then_discards(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, scholar: ObjectId, whose: u8, hand: &[ObjectId], discard: usize) -> Option<ObjectId> {
    let (mut cards, mut n) = ([ObjectId(0); 4], 0);
    for id in hand {
        cards[n] = *id;
        n += 1;
    }
    the_top_resolves(state, registry, expected);
    if let Some(top) = expected.players[usize::from(whose)].library[0] {
        cards[n] = top;
        n += 1;
        expected.takes_the_top_card(whose, Zone::Hand);
    }
    match n {
        0 => None,
        1 => {
            assert!(discard == 0);
            expected.is_buried(cards[0], whose);
            Some(cards[0])
        }
        _ => {
            // Every card stays where it is, and the Scholar as it is,
            // until they have answered.
            discards(state, registry, expected, scholar, PlayerId(whose), (&cards[..n], 1), cards[discard]);
            Some(cards[discard])
        }
    }
}

/// `expected` with the tapped Civilized Scholar `scholar` untapped and
/// transformed (CR 701.26b, 701.27a): Homicidal Brute, as the Oracle
/// prints it.
fn becomes_the_brute(state: &GameState, registry: &CardRegistry, expected: &mut Everything, scholar: ObjectId) {
    let brute = oracle::printed("Homicidal Brute");
    has_what_is_printed(state, registry, scholar, brute);
    let seen = expected.of(scholar);
    (seen.tapped, seen.transformed) = (false, true);
    (seen.power_now, seen.toughness_now) = (brute.power, brute.toughness);
}

/// Civilized Scholar, "{T}: Draw a card, then discard a card. If a
/// creature card is discarded this way, untap this creature, then
/// transform it.", on the battlefield under the player `whose` names,
/// whose hand is `hand`, up to three cards, and whose library is `top`, if
/// it is anything, and two cards under it. They activate it for its {T} in
/// a main phase of the player `turn` names, and discard one card of their
/// hand once they have drawn: the one `discard` counts to from none, the
/// one drawn being the last.
///
/// The ability is on the stack and the Scholar tapped. Each player passes
/// and it resolves: the top card of their library is in their hand (CR
/// 121.1), and they choose a card of that hand, the one drawn among them,
/// to discard (701.9b; [`draws_then_discards`]). If it is a creature card,
/// an artifact creature card or a double-faced card with a creature on its
/// front face as well, the Scholar is untapped and transformed, Homicidal
/// Brute as the Oracle prints it, which has no such ability: "You don't
/// have priority between untapping Civilized Scholar and transforming it.
/// You can't activate the draw-and-discard ability again, for example."
/// (2011-09-22). If it is not, a double-faced card with a creature only
/// on its back face among those (712.6a), the Scholar is as it was,
/// tapped.
///
/// With no library they draw nothing and discard all the same: "then
/// discard a card" is not of having drawn. They have attempted to draw
/// from an empty library, and lose the game when its state is next
/// checked, which is after the whole ability (121.4, 704.5b, 704.3): the
/// Scholar has transformed by then if a creature card was discarded.
/// Nothing else of the game has changed.
fn civilized_scholar((hand, top, discard, whose, turn): (&[Held], Option<Held>, usize, u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(CivilizedScholar));
    let scholar = on_the_battlefield(&mut state, &registry, card, whose);
    let mut held = [ObjectId(0); 3];
    for (k, what) in hand.iter().enumerate() {
        held[k] = what.dealt(&mut state, &mut registry, whose, Zone::Hand);
    }
    if let Some(top) = top {
        for what in [top, Held::ALand, Held::ACreature] {
            what.dealt(&mut state, &mut registry, whose, Zone::Library);
        }
    }
    a_card_in(&mut state, &mut registry, 1 - whose, Zone::Hand, true);
    a_library(&mut state, &mut registry, 1 - whose, 2);
    has_what_is_printed(&state, &registry, scholar, oracle::printed("Civilized Scholar"));
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), turn);
    let mut expected = everything(&state, &registry);

    is_tapped_for(&mut state, &registry, &mut expected, scholar, ("Civilized Scholar", 0), None);
    let discarded = draws_then_discards(&mut state, &registry, &mut expected, scholar, whose, &held[..hand.len()], discard);

    let what = if discard < hand.len() { Some(hand[discard]) } else { top };
    assert!(discarded.is_some() == what.is_some());
    if what.is_some_and(Held::is_a_creature_card) {
        becomes_the_brute(&state, &registry, &mut expected, scholar);
    } else {
        has_what_is_printed(&state, &registry, scholar, oracle::printed("Civilized Scholar"));
    }
    expected.players[usize::from(whose)].lost = top.is_none();
    nothing_has_triggered(&state, &registry, &expected);
    assert!(state.is_game_over() == top.is_none());
    if top.is_some() {
        comes_to_have_priority(&mut state, &registry, PlayerId(whose));
        assert!(abilities_offered(&state, &registry, scholar) == 0);
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    civilized_scholar_draws_a_creature_card_discards_it_and_transforms: civilized_scholar((&[Held::ASorcery], Some(Held::ACreature), 1, 0, 0));
    civilized_scholar_discards_the_creature_card_held_and_transforms: civilized_scholar((&[Held::ACreature], Some(Held::ASorcery), 0, 0, 0));
    civilized_scholar_discards_the_sorcery_card_drawn_and_stays_tapped: civilized_scholar((&[Held::ACreature], Some(Held::ASorcery), 1, 0, 0));
    civilized_scholar_discards_the_land_card_held_and_stays_tapped: civilized_scholar((&[Held::ALand], Some(Held::ACreature), 0, 0, 0));
    civilized_scholar_discards_one_card_of_four_in_hand: civilized_scholar((&[Held::ASorcery, Held::ACreature, Held::ALand], Some(Held::ACreature), 1, 0, 0));
    civilized_scholar_discards_an_artifact_creature_card_and_transforms: civilized_scholar((&[Held::AnArtifactCreature], Some(Held::ALand), 0, 0, 0));
    civilized_scholar_discards_a_double_faced_creature_card_and_transforms: civilized_scholar((&[Held::ATwoFacedCreature], Some(Held::ALand), 0, 0, 0));
    civilized_scholar_discards_a_card_with_a_creature_on_its_back_alone_and_stays_tapped: civilized_scholar((&[Held::ACreatureOnItsBackOnly], Some(Held::ACreature), 0, 0, 0));
    civilized_scholar_with_no_card_in_hand_discards_the_creature_card_drawn_and_transforms: civilized_scholar((&[], Some(Held::ACreature), 0, 0, 0));
    civilized_scholar_with_no_card_in_hand_discards_the_sorcery_card_drawn_and_stays_tapped: civilized_scholar((&[], Some(Held::ASorcery), 0, 0, 0));
    civilized_scholar_with_no_card_in_hand_discards_the_artifact_creature_card_drawn_and_transforms: civilized_scholar((&[], Some(Held::AnArtifactCreature), 0, 0, 0));
    civilized_scholar_with_no_card_in_hand_discards_the_double_faced_creature_card_drawn_and_transforms: civilized_scholar((&[], Some(Held::ATwoFacedCreature), 0, 0, 0));
    civilized_scholar_with_no_card_in_hand_discards_a_card_with_a_creature_on_its_back_alone_and_stays_tapped: civilized_scholar((&[], Some(Held::ACreatureOnItsBackOnly), 0, 0, 0));
    civilized_scholar_transforms_in_the_other_players_turn: civilized_scholar((&[Held::ACreature], Some(Held::ASorcery), 0, 0, 1));
    civilized_scholar_of_the_second_player_discards_a_creature_card_and_transforms: civilized_scholar((&[Held::ACreature], Some(Held::ASorcery), 0, 1, 1));
    civilized_scholar_of_the_second_player_discards_the_land_card_drawn_and_stays_tapped: civilized_scholar((&[Held::ACreature], Some(Held::ALand), 1, 1, 0));
    civilized_scholar_with_no_library_transforms_for_the_one_card_in_hand_before_its_controller_loses: civilized_scholar((&[Held::ACreature], None, 0, 0, 0));
    civilized_scholar_with_no_library_transforms_for_a_card_of_two_before_its_controller_loses: civilized_scholar((&[Held::ASorcery, Held::ACreature], None, 1, 0, 0));
    civilized_scholar_with_no_library_discards_a_sorcery_card_before_its_controller_loses: civilized_scholar((&[Held::ASorcery], None, 0, 0, 0));
    civilized_scholar_with_no_library_and_no_hand_discards_nothing_and_its_controller_loses: civilized_scholar((&[], None, 0, 1, 1));
}

/// Why Civilized Scholar's ability is not there to be activated.
#[derive(Clone, Copy, PartialEq)]
enum Unoffered {
    /// It is tapped (CR 602.2b, 601.2h: its cost is {T}).
    Tapped,
    /// It came under its controller's control this turn (302.6, 602.5a).
    TheTurnItArrives,
    /// The other player has priority: only its controller may activate it
    /// (602.2, "Only an object's controller (or its owner, if it doesn't
    /// have a controller) can activate its activated ability").
    ToTheOtherPlayer,
    /// Its other face is up, Homicidal Brute, which does not print it.
    OfTheBrute,
    /// It is a card in its owner's graveyard (113.6).
    InTheGraveyard,
}

/// Civilized Scholar on the battlefield under the player `whose` names,
/// who has priority in their main phase with a creature card in hand and
/// is offered its ability. For the reason `why` gives it is not: the
/// engine does not offer it, and answered with it all the same plays
/// nothing. The whole game is as it was.
fn civilized_scholar_is_not_offered((why, whose): (Unoffered, u8)) {
    let (mut registry, mut state, card) = board(Box::new(CivilizedScholar));
    let scholar = on_the_battlefield(&mut state, &registry, card, whose);
    a_card_in(&mut state, &mut registry, whose, Zone::Hand, true);
    a_library(&mut state, &mut registry, whose, 2);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let its = ("Civilized Scholar", 0);
    match why {
        Unoffered::Tapped => is_not_activated(&mut state, &registry, scholar, its, None, Refused::Tapped),
        Unoffered::TheTurnItArrives => is_not_activated(&mut state, &registry, scholar, its, None, Refused::TheTurnItArrives),
        Unoffered::ToTheOtherPlayer | Unoffered::OfTheBrute | Unoffered::InTheGraveyard => {
            let ability = the_ability(&state, &registry, scholar, None).expect("the engine offers the ability");
            match why {
                Unoffered::ToTheOtherPlayer => comes_to_have_priority(&mut state, &registry, PlayerId(1 - whose)),
                Unoffered::OfTheBrute => {
                    state.get_object_mut(scholar).expect("an object").is_transformed = true;
                }
                _ => {
                    let blade = an_answer(&mut state, &mut registry, Box::new(DoomBlade), 1 - whose);
                    comes_to_have_priority(&mut state, &registry, PlayerId(1 - whose));
                    mana_for_symbols(&mut state, PlayerId(1 - whose), oracle::cost("Doom Blade"));
                    casts(&mut state, &registry, blade, vec![Target::Object(scholar)]);
                    all_pass(&mut state, &registry);
                    assert!(state.get_object(scholar).expect("an object").zone == Zone::Graveyard);
                }
            }
            assert!(abilities_offered(&state, &registry, scholar) == 0);
            let before = everything(&state, &registry);
            play(&mut state, &registry, &ability);
            assert!(state.stack.is_empty() && state.awaiting_action.is_none());
            assert!(the_same(&everything(&state, &registry), &before));
            std::mem::forget(ability);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    civilized_scholar_tapped_is_not_activated: civilized_scholar_is_not_offered((Unoffered::Tapped, 0));
    civilized_scholar_is_not_activated_the_turn_it_arrives: civilized_scholar_is_not_offered((Unoffered::TheTurnItArrives, 0));
    civilized_scholar_is_not_activated_by_the_other_player: civilized_scholar_is_not_offered((Unoffered::ToTheOtherPlayer, 0));
    civilized_scholar_with_its_other_face_up_has_no_draw_and_discard: civilized_scholar_is_not_offered((Unoffered::OfTheBrute, 0));
    civilized_scholar_in_the_graveyard_is_not_activated: civilized_scholar_is_not_offered((Unoffered::InTheGraveyard, 1));
}

/// What becomes of a Civilized Scholar whose ability is on the stack.
#[derive(Clone, Copy, PartialEq)]
enum InTheMeantime {
    /// The other player destroys it with Doom Blade.
    ItIsDestroyed,
    /// And its controller puts it back onto the battlefield with a
    /// Grimoire of the Dead ([`comes_back_in_response`]).
    ItIsDestroyedAndBack,
    /// The other player casts Moonmist, "Transform all Humans.", and it is
    /// Homicidal Brute already.
    ItTransforms,
}

/// Civilized Scholar's ability activated by the player `whose` names, with
/// one card in hand if `held` and with none if not, and `what` happening
/// before it resolves.
///
/// The ability exists apart from its source (CR 113.7a), and its
/// controller draws a card and discards a creature card all the same.
/// Destroyed, the Scholar is a card in a graveyard and stays one. Put back
/// it is a new object that the ability knows nothing of (400.7), and is
/// neither tapped, untapped nor transformed by it. Transformed since the
/// ability was put onto the stack it is untapped, and does not transform
/// again (701.27g): Homicidal Brute still. Nothing else of the game has
/// changed.
fn civilized_scholar_answered((what, held, whose): (InTheMeantime, bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(CivilizedScholar));
    let scholar = on_the_battlefield(&mut state, &registry, card, whose);
    let grimoire = a_grimoire(&mut state, &mut registry, whose);
    let mut hand = [scholar; 1];
    if held {
        hand[0] = Held::ACreature.dealt(&mut state, &mut registry, whose, Zone::Hand);
    }
    for what in [Held::AnArtifactCreature, Held::ALand] {
        what.dealt(&mut state, &mut registry, whose, Zone::Library);
    }
    let answer = if what == InTheMeantime::ItTransforms { Box::new(Moonmist) as Box<dyn CardBehavior> } else { Box::new(DoomBlade) };
    let answer = an_answer(&mut state, &mut registry, answer, 1 - whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);

    is_tapped_for(&mut state, &registry, &mut expected, scholar, ("Civilized Scholar", 0), None);
    if what == InTheMeantime::ItTransforms {
        comes_to_have_priority(&mut state, &registry, PlayerId(1 - whose));
        mana_for_symbols(&mut state, PlayerId(1 - whose), oracle::cost("Moonmist"));
        casts(&mut state, &registry, answer, Vec::new());
        all_pass(&mut state, &registry);
        expected.has_resolved(answer, Cast { by: 1 - whose, flashback: false }, state.active_player);
        becomes_the_brute(&state, &registry, &mut expected, scholar);
        // Moonmist untaps nothing; and its prevention lasts the turn.
        expected.of(scholar).tapped = true;
        expected.effects_until_end_of_turn += 1;
    } else {
        expected.is_buried(scholar, whose);
        expected.a_creature_died = true;
        is_answered_with(&mut state, &registry, &mut expected, (answer, "Doom Blade"), scholar);
    }
    if what == InTheMeantime::ItIsDestroyedAndBack {
        comes_back_in_response(&mut state, &registry, &mut expected, grimoire, scholar, (0, 1));
    }
    assert!(state.stack.len() == 1 && the_same(&everything(&state, &registry), &expected));

    let discarded = draws_then_discards(&mut state, &registry, &mut expected, scholar, whose, &hand[..usize::from(held)], 0);
    assert!(discarded.is_some());
    if what == InTheMeantime::ItTransforms {
        becomes_the_brute(&state, &registry, &mut expected, scholar);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    civilized_scholar_destroyed_in_response_still_has_a_card_drawn_and_one_discarded: civilized_scholar_answered((InTheMeantime::ItIsDestroyed, true, 0));
    civilized_scholar_destroyed_in_response_still_has_the_only_card_drawn_discarded: civilized_scholar_answered((InTheMeantime::ItIsDestroyed, false, 1));
    civilized_scholar_destroyed_and_back_is_not_transformed_for_a_card_of_two_discarded: civilized_scholar_answered((InTheMeantime::ItIsDestroyedAndBack, true, 0));
    civilized_scholar_destroyed_and_back_is_not_transformed_for_the_only_card_discarded: civilized_scholar_answered((InTheMeantime::ItIsDestroyedAndBack, false, 0));
    civilized_scholar_transformed_in_response_untaps_and_does_not_transform_back: civilized_scholar_answered((InTheMeantime::ItTransforms, true, 0));
    civilized_scholar_transformed_in_response_untaps_and_does_not_transform_back_for_the_only_card: civilized_scholar_answered((InTheMeantime::ItTransforms, false, 0));
}

/// Civilized Scholar owned by one player and controlled by the other, the
/// one `whose` names, there since before this turn. Its controller
/// activates it; and "Draw a card, then discard a card." is of the player
/// whose ability it is (CR 109.5): they draw, and discard a creature card,
/// and it untaps and transforms under them. Its owner's hand and library
/// are as they were. Nothing else of the game has changed.
fn civilized_scholar_of_the_other_players(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(CivilizedScholar));
    let scholar = on_the_battlefield(&mut state, &registry, card, 1 - whose);
    state.get_object_mut(scholar).expect("just created").controller = PlayerId(whose);
    let held = Held::ACreature.dealt(&mut state, &mut registry, whose, Zone::Hand);
    a_card_in(&mut state, &mut registry, 1 - whose, Zone::Hand, true);
    a_library(&mut state, &mut registry, whose, 2);
    a_library(&mut state, &mut registry, 1 - whose, 2);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);

    is_tapped_for(&mut state, &registry, &mut expected, scholar, ("Civilized Scholar", 0), None);
    let discarded = draws_then_discards(&mut state, &registry, &mut expected, scholar, whose, &[held], 0);
    assert!(discarded == Some(held));
    becomes_the_brute(&state, &registry, &mut expected, scholar);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    civilized_scholar_of_the_second_players_draws_and_discards_for_the_first_who_controls_it: civilized_scholar_of_the_other_players(0);
    civilized_scholar_of_the_first_players_draws_and_discards_for_the_second_who_controls_it: civilized_scholar_of_the_other_players(1);
}

/// The player `whose` names, in their main phase, makes a copy of their
/// creature `original`, which is the one object the engine need ask them
/// about: with Cackling Counterpart, "Create a token that's a copy of
/// target creature you control.", a token; or, `token` false, by casting
/// Evil Twin, "You may have this creature enter as a copy of any creature
/// on the battlefield, except it has" an ability more, a card that is the
/// copy. The copy, under their control since just now, the stack empty and
/// priority theirs.
fn is_copied(state: &mut GameState, registry: &mut CardRegistry, token: bool, original: ObjectId, whose: u8) -> ObjectId {
    let you = PlayerId(whose);
    let (copier, name) = if token { (Box::new(CacklingCounterpart) as Box<dyn CardBehavior>, "Cackling Counterpart") } else { (Box::new(EvilTwin) as Box<dyn CardBehavior>, "Evil Twin") };
    let copier = an_answer(state, registry, copier, whose);
    has_priority_in_a_main_phase_of(state, registry, you, whose);
    mana_for_symbols(state, you, oracle::cost(name));
    let before = everything(state, registry);
    if token {
        casts(state, registry, copier, vec![Target::Object(original)]);
        all_pass(state, registry);
        return the_new_object(state, &before);
    }
    casts(state, registry, copier, Vec::new());
    play(state, registry, &Action::PassPriority);
    play(state, registry, &Action::PassPriority);
    let copied = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(Target::Object(original))) };
    play(state, registry, &copied);
    std::mem::forget(copied);
    to_the_next_decision(state, registry);
    copier
}

/// A copy of Civilized Scholar that the player `whose` names controls: a
/// token, made by Cackling Counterpart, "Create a token that's a copy of
/// target creature you control.", or a card with one face, their Evil Twin
/// that entered as a copy of it. Each came the turn before, and has the
/// ability that is copied (CR 707.2). They activate it and discard a
/// creature card.
///
/// The copy is untapped. The token has both faces of the card (707.8a) and
/// transforms: Homicidal Brute. The Evil Twin has one face, "nothing
/// happens" (701.27d) and it is Civilized Scholar still. The Scholar that
/// was copied is as it was, and nothing else of the game has changed.
fn civilized_scholar_copied((token, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(CivilizedScholar));
    let scholar = on_the_battlefield(&mut state, &registry, card, whose);
    let held = Held::ACreature.dealt(&mut state, &mut registry, whose, Zone::Hand);
    a_library(&mut state, &mut registry, whose, 2);
    let copy = is_copied(&mut state, &mut registry, token, scholar, whose);
    has_what_is_printed(&state, &registry, copy, oracle::printed("Civilized Scholar"));
    // The next turn of its controller's, for a creature's {T} (CR 302.6).
    state.get_object_mut(copy).expect("an object").summoning_sick = false;
    let mut expected = everything(&state, &registry);

    is_tapped_for(&mut state, &registry, &mut expected, copy, ("Civilized Scholar", 0), None);
    let discarded = draws_then_discards(&mut state, &registry, &mut expected, copy, whose, &[held], 0);
    assert!(discarded == Some(held));
    if token {
        becomes_the_brute(&state, &registry, &mut expected, copy);
    } else {
        has_what_is_printed(&state, &registry, copy, oracle::printed("Civilized Scholar"));
        expected.of(copy).tapped = false;
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    civilized_scholar_copied_by_cackling_counterpart_is_a_token_that_transforms: civilized_scholar_copied((true, 0));
    civilized_scholar_copied_by_an_evil_twin_is_untapped_and_does_not_transform: civilized_scholar_copied((false, 0));
    civilized_scholar_copied_by_the_second_players_evil_twin_is_untapped_and_does_not_transform: civilized_scholar_copied((false, 1));
}

/// Civilized Scholar of the player `whose` names, turned to Homicidal
/// Brute after the combat of their turn: `attacked` or not, "At the
/// beginning of your end step, if this creature didn't attack this turn,
/// tap this creature, then transform it."
///
/// It did not attack: in the second main phase its ability is activated, a
/// creature card discarded, and it is an untapped Homicidal Brute that has
/// had no combat to attack in. "You'll tap and transform Homicidal Brute
/// even if it couldn't attack." (2011-09-22): in the end step its ability
/// triggers, and it is Civilized Scholar again, tapped.
///
/// It attacked, front face up, dealt its 0 damage, and its controller
/// turned it with Moonmist in the second main phase, tapped from the
/// attack. "If Civilized Scholar attacks, and later in the turn (but
/// before the beginning of your end step), it transforms, Homicidal
/// Brute's last ability won't trigger. This is because the creature
/// attacked that turn, even if had its other face up at the time."
/// (2011-09-22): nothing triggers. Nothing else of the game has changed.
fn civilized_scholar_turned_after_combat((attacked, whose): (bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(CivilizedScholar));
    let scholar = on_the_battlefield(&mut state, &registry, card, whose);
    let held = Held::ACreature.dealt(&mut state, &mut registry, whose, Zone::Hand);
    a_library(&mut state, &mut registry, whose, 2);
    let moonmist = an_answer(&mut state, &mut registry, Box::new(Moonmist), whose);
    let mut expected;
    if attacked {
        at_the_beginning_of_combat_of(&mut state, whose);
        expected = everything(&state, &registry);
        is_declared_an_attacker(&mut state, &registry, &mut expected, scholar);
        are_declared_blockers(&mut state, &registry, &mut expected, &[]);
        combat_damage_is_dealt(&mut state, &registry, &mut expected);
        for step in [Step::EndCombat, Step::PostcombatMain] {
            the_step_ends(&mut state, &registry, step);
            to_the_next_decision(&mut state, &registry);
        }
        expected.step = Step::PostcombatMain;
        nothing_has_triggered(&state, &registry, &expected);
        mana_for_symbols(&mut state, PlayerId(whose), oracle::cost("Moonmist"));
        casts(&mut state, &registry, moonmist, Vec::new());
        all_pass(&mut state, &registry);
        expected.has_resolved(moonmist, Cast { by: whose, flashback: false }, PlayerId(whose));
        becomes_the_brute(&state, &registry, &mut expected, scholar);
        expected.of(scholar).tapped = true;
        expected.effects_until_end_of_turn += 1;
    } else {
        in_the_second_main_phase_of(&mut state, whose);
        expected = everything(&state, &registry);
        is_tapped_for(&mut state, &registry, &mut expected, scholar, ("Civilized Scholar", 0), None);
        let discarded = draws_then_discards(&mut state, &registry, &mut expected, scholar, whose, &[held, moonmist], 0);
        assert!(discarded == Some(held));
        becomes_the_brute(&state, &registry, &mut expected, scholar);
    }
    nothing_has_triggered(&state, &registry, &expected);

    the_end_step_begins(&mut state, &registry, &mut expected);
    if !attacked {
        its_trigger_waits(&state, &registry, scholar, &mut expected);
        its_trigger_resolves(&mut state, &registry, scholar, None);
        let front = oracle::printed("Civilized Scholar");
        has_what_is_printed(&state, &registry, scholar, front);
        let seen = expected.of(scholar);
        (seen.tapped, seen.transformed) = (true, false);
        (seen.power_now, seen.toughness_now) = (front.power, front.toughness);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    civilized_scholar_transformed_after_combat_is_tapped_and_turned_back_in_the_end_step: civilized_scholar_turned_after_combat((false, 0));
    civilized_scholar_of_the_second_player_transformed_after_combat_is_turned_back_in_the_end_step: civilized_scholar_turned_after_combat((false, 1));
    civilized_scholar_that_attacked_and_then_transformed_is_not_turned_back_in_the_end_step: civilized_scholar_turned_after_combat((true, 0));
}

/// Each player passes, the one with priority first, and the top of the
/// stack resolves, or with none the step ends (CR 117.4). The game may be
/// over by then.
fn each_player_passes(state: &mut GameState, registry: &CardRegistry) {
    let (first, depth) = (state.priority_player.expect("someone has priority"), state.stack.len());
    play(state, registry, &Action::PassPriority);
    assert!(state.priority_player == Some(PlayerId(1 - first.0)) && state.stack.len() == depth);
    play(state, registry, &Action::PassPriority);
}

/// The player `whose` names has won for the effect of the Laboratory
/// Maniac `maniac`: "An effect may state that a player wins the game." (CR
/// 104.2b). The game ended there and then, "immediately when a player
/// wins" (104.1), in the middle of whatever was happening: it is
/// `expected`, which is what had happened by then, with nothing after it
/// done, nobody asked anything and the winner not on record as having
/// drawn from an empty library: "The draw was still replaced."
/// (2021-03-19). The engine's record has the other player lost for it, by
/// that effect and by nothing that happened to them.
///
/// A finished game has nobody to receive priority, and whether the spell
/// or ability it ended in the middle of is still an entry of the stack
/// says nothing of the game: the record's word is taken for those two.
fn has_won(state: &GameState, registry: &CardRegistry, expected: &mut Everything, maniac: ObjectId, whose: u8) {
    assert!(state.is_game_over() && state.result == Some(GameResult::Winner(PlayerId(whose))));
    assert!(state.awaiting_action.is_none());
    let (winner, other) = (&state.players[usize::from(whose)], &state.players[usize::from(1 - whose)]);
    assert!(!winner.lost && !winner.has_drawn_from_empty);
    assert!(matches!(other.loss_reason, Some(LossReason::OpponentWon { source }) if source == maniac));
    expected.players[usize::from(1 - whose)].lost = true;
    let record = everything(state, registry);
    (expected.priority, expected.stack) = (record.priority, record.stack);
    assert!(the_same(&record, expected));
}

/// The player `whose` names has lost for having attempted to draw from an
/// empty library, the first time a player would next receive priority (CR
/// 121.4, 704.5b), and the game is over with the other player its winner
/// (104.2a). The game is otherwise `expected`.
fn has_lost_for_drawing(state: &GameState, registry: &CardRegistry, expected: &mut Everything, whose: u8) {
    assert!(state.is_game_over() && state.result == Some(GameResult::Winner(PlayerId(1 - whose))));
    assert!(matches!(state.players[usize::from(whose)].loss_reason, Some(LossReason::DrewFromEmptyLibrary)));
    expected.players[usize::from(whose)].lost = true;
    assert!(state.awaiting_action.is_none() && the_same(&everything(state, registry), expected));
}

/// Laboratory Maniac, "If you would draw a card while your library has no
/// cards in it, you win the game instead.", on the battlefield under the
/// player `whose` names, or their card in the zone `there`, their hand or
/// graveyard. Their library has `cards` cards, up to four, and the other
/// player's none. It is the upkeep of
/// their turn; each player passes and the draw step begins, in which they
/// draw a card (CR 504.1).
///
/// With no card in their library and the Maniac on the battlefield they
/// win instead, the draw step just begun and nobody in it with priority.
/// With one, they draw it: that library has a card in it as they would
/// draw, and none after, and nothing has happened yet; nor for the other
/// player's empty library, which is not "your library". With the Maniac in
/// their hand or graveyard, where its ability does nothing (113.6), they
/// have attempted to draw from an empty library and lose. Nothing else of
/// the game has changed but the step.
fn laboratory_maniac_in_the_draw_step((cards, there, whose): (usize, Zone, u8)) {
    let (mut registry, mut state, card) = board(Box::new(LaboratoryManiac));
    let maniac = is_somewhere(&mut state, &registry, card, there, whose);
    a_library(&mut state, &mut registry, whose, cards);
    before_the_turn_of(&mut state, whose);
    let mut expected = everything(&state, &registry);
    the_upkeep_begins(&mut state, &registry, &mut expected, whose);
    nothing_has_triggered(&state, &registry, &expected);

    each_player_passes(&mut state, &registry);
    expected.step = Step::Draw;
    if cards > 0 {
        to_the_next_decision(&mut state, &registry);
        expected.takes_the_top_card(whose, Zone::Hand);
        nothing_has_triggered(&state, &registry, &expected);
        assert!(!state.is_game_over());
    } else if there == Zone::Battlefield {
        has_won(&state, &registry, &mut expected, maniac, whose);
    } else {
        to_the_next_decision(&mut state, &registry);
        has_lost_for_drawing(&state, &registry, &mut expected, whose);
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    laboratory_maniac_wins_for_the_draw_step_with_no_library: laboratory_maniac_in_the_draw_step((0, Zone::Battlefield, 0));
    laboratory_maniac_of_the_second_player_wins_for_their_draw_step_with_no_library: laboratory_maniac_in_the_draw_step((0, Zone::Battlefield, 1));
    laboratory_maniac_does_not_win_as_the_last_card_is_drawn: laboratory_maniac_in_the_draw_step((1, Zone::Battlefield, 0));
    laboratory_maniac_in_hand_does_not_win_and_its_owner_loses: laboratory_maniac_in_the_draw_step((0, Zone::Hand, 0));
    laboratory_maniac_in_the_graveyard_does_not_win_and_its_owner_loses: laboratory_maniac_in_the_draw_step((0, Zone::Graveyard, 0));
}

/// Laboratory Maniac under the player `whose` names, who casts, with
/// `cards` cards in their library, up to four, Think Twice, "Draw a
/// card.", from the hand or with flashback, or Divination, "Draw two
/// cards.", in a main phase of the player `turn` names: their own, or, of
/// the instant, the other player's too. The other player's library is
/// empty.
///
/// The spell draws its cards one at a time (CR 121.2). With enough in the
/// library for it they are drawn and nothing else happens. With fewer, as
/// many as there are, are drawn, and for the next one they win instead, in
/// the middle of the spell's resolution: it is on the stack still, and
/// never comes to rest (608.2n). Nothing else of the game has changed.
fn laboratory_maniac((draws, cards, whose, turn): (Draws, usize, u8, u8)) {
    assert!(turn == whose || draws != Draws::Two);
    let (mut registry, mut state, card) = board(Box::new(LaboratoryManiac));
    let maniac = on_the_battlefield(&mut state, &registry, card, whose);
    let library = a_library(&mut state, &mut registry, whose, cards);
    let spell = draws.held(&mut state, &mut registry, whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), turn);
    let mut expected = everything(&state, &registry);

    draws.is_cast(&mut state, &registry, &mut expected, spell, whose);
    each_player_passes(&mut state, &registry);
    for _ in library.iter().flatten().take(draws.cards()) {
        expected.takes_the_top_card(whose, Zone::Hand);
    }
    if cards < draws.cards() {
        has_won(&state, &registry, &mut expected, maniac, whose);
    } else {
        to_the_next_decision(&mut state, &registry);
        expected.stack = 0;
        expected.priority = Some(PlayerId(turn));
        rests_after_a_cast(&mut expected, spell, whose, draws == Draws::OneFlashedBack);
        nothing_has_triggered(&state, &registry, &expected);
        assert!(!state.is_game_over());
    }
    std::mem::forget((registry, state));
}

/// A spell with which its caster draws.
#[derive(Clone, Copy, PartialEq)]
enum Draws {
    /// Think Twice, "Draw a card.", an instant, from the hand.
    One,
    /// The same for "Flashback {2}{U}".
    OneFlashedBack,
    /// Divination, "Draw two cards.", a sorcery.
    Two,
}

impl Draws {
    fn cards(self) -> usize {
        if self == Draws::Two { 2 } else { 1 }
    }

    /// Its card, in the hand or the graveyard of the player `by` names.
    fn held(self, state: &mut GameState, registry: &mut CardRegistry, by: u8) -> ObjectId {
        let card = if self == Draws::Two { registry.the_card(Box::new(Divination)) } else { registry.the_card(Box::new(ThinkTwice)) };
        is_somewhere(state, registry, card, if self == Draws::OneFlashedBack { Zone::Graveyard } else { Zone::Hand }, by)
    }

    /// Cast by the player `by` names, who has priority, for its printed
    /// cost: `expected` is changed to it on the stack.
    fn is_cast(self, state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, spell: ObjectId, by: u8) {
        let cost = match self {
            Draws::One => oracle::cost("Think Twice"),
            Draws::OneFlashedBack => oracle::flashback_cost("Think Twice"),
            Draws::Two => oracle::cost("Divination"),
        };
        has_the_mana(state, expected, by, cost);
        casts(state, registry, spell, Vec::new());
        goes_on_the_stack(expected, spell, by);
        assert!(the_same(&everything(state, registry), expected));
    }
}

through_the_stack! {
    laboratory_maniac_wins_for_a_card_drawn_with_no_library: laboratory_maniac((Draws::One, 0, 0, 0));
    laboratory_maniac_wins_for_a_card_drawn_in_the_other_players_turn: laboratory_maniac((Draws::One, 0, 0, 1));
    laboratory_maniac_wins_for_a_card_drawn_with_flashback: laboratory_maniac((Draws::OneFlashedBack, 0, 0, 0));
    laboratory_maniac_does_not_win_for_the_last_card_drawn: laboratory_maniac((Draws::One, 1, 0, 0));
    laboratory_maniac_wins_for_the_second_of_two_draws_with_one_card_left: laboratory_maniac((Draws::Two, 1, 0, 0));
    laboratory_maniac_of_the_second_player_wins_for_the_second_of_two_draws: laboratory_maniac((Draws::Two, 1, 1, 1));
    laboratory_maniac_wins_for_the_first_of_two_draws_with_no_library: laboratory_maniac((Draws::Two, 0, 0, 0));
    laboratory_maniac_does_not_win_for_the_last_two_cards_drawn: laboratory_maniac((Draws::Two, 2, 0, 0));
}

/// A draw that is not one Laboratory Maniac has its controller win for, or
/// that is besides something else.
#[derive(Clone, Copy, PartialEq)]
enum Maniacs {
    /// The Maniac is the other player's: "if you would draw".
    TheOtherPlayers,
    /// It is the caster's and is destroyed in response to the spell.
    DestroyedInResponse,
    /// It is the caster's card, controlled by the other player.
    TheirCardUnderTheOtherPlayer,
    /// It is the other player's card, controlled by the caster.
    TheOtherPlayersCardUnderThem,
    /// Each player controls one.
    OneEach,
    /// The caster controls two.
    Two,
    /// The caster cast the Maniac this turn, before the draw.
    ArrivedThisTurn,
}

/// The player `whose` names, whose library is empty, casts Divination,
/// "Draw two cards.", in their main phase, `how` saying what Laboratory
/// Maniac there is.
///
/// "If you would draw a card": it is its controller's own draw that it is
/// about (CR 109.5), whoever owns it. With one under the caster's control
/// as the spell resolves they win, though the other player has one of
/// their own, or it came this turn; and with two they win once. With none,
/// the other player's or one that was destroyed before the spell resolved
/// (614.4: it must exist before the event), they draw nothing, the spell
/// comes to rest, and they lose when the game's state is next checked.
/// Nothing else of the game has changed.
fn laboratory_maniac_and_whose_draw_it_is((how, whose): (Maniacs, u8)) {
    let (mut registry, mut state, card) = board(Box::new(LaboratoryManiac));
    let other = 1 - whose;
    let maniac = match how {
        Maniacs::TheOtherPlayers => on_the_battlefield(&mut state, &registry, card, other),
        Maniacs::DestroyedInResponse | Maniacs::OneEach | Maniacs::Two => on_the_battlefield(&mut state, &registry, card, whose),
        Maniacs::TheirCardUnderTheOtherPlayer | Maniacs::TheOtherPlayersCardUnderThem => {
            let controller = if how == Maniacs::TheirCardUnderTheOtherPlayer { other } else { whose };
            let id = on_the_battlefield(&mut state, &registry, card, 1 - controller);
            state.get_object_mut(id).expect("just created").controller = PlayerId(controller);
            id
        }
        Maniacs::ArrivedThisTurn => state.create_card(card, PlayerId(whose), Zone::Hand, &registry),
    };
    match how {
        Maniacs::OneEach => {
            on_the_battlefield(&mut state, &registry, card, other);
        }
        Maniacs::Two => {
            on_the_battlefield(&mut state, &registry, card, whose);
        }
        _ => {}
    }
    a_library(&mut state, &mut registry, other, 1);
    let blade = an_answer(&mut state, &mut registry, Box::new(DoomBlade), other);
    let spell = Draws::Two.held(&mut state, &mut registry, whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    if how == Maniacs::ArrivedThisTurn {
        mana_for_symbols(&mut state, PlayerId(whose), oracle::cost("Laboratory Maniac"));
        cast_and_resolve(&mut state, &registry, maniac, Vec::new());
        assert!(state.get_object(maniac).expect("an object").summoning_sick);
    }
    let mut expected = everything(&state, &registry);

    Draws::Two.is_cast(&mut state, &registry, &mut expected, spell, whose);
    if how == Maniacs::DestroyedInResponse {
        expected.is_buried(maniac, whose);
        expected.a_creature_died = true;
        is_answered_with(&mut state, &registry, &mut expected, (blade, "Doom Blade"), maniac);
        assert!(the_same(&everything(&state, &registry), &expected));
    }
    each_player_passes(&mut state, &registry);
    match how {
        Maniacs::TheOtherPlayers | Maniacs::DestroyedInResponse | Maniacs::TheirCardUnderTheOtherPlayer => {
            to_the_next_decision(&mut state, &registry);
            expected.stack = 0;
            expected.is_buried(spell, whose);
            has_lost_for_drawing(&state, &registry, &mut expected, whose);
        }
        Maniacs::TheOtherPlayersCardUnderThem | Maniacs::OneEach | Maniacs::Two | Maniacs::ArrivedThisTurn => {
            has_won(&state, &registry, &mut expected, maniac, whose);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    laboratory_maniac_of_the_other_player_does_not_win_for_your_draw: laboratory_maniac_and_whose_draw_it_is((Maniacs::TheOtherPlayers, 0));
    laboratory_maniac_of_the_first_player_does_not_win_for_the_second_players_draw: laboratory_maniac_and_whose_draw_it_is((Maniacs::TheOtherPlayers, 1));
    laboratory_maniac_destroyed_in_response_to_the_draw_does_not_win_and_its_controller_loses: laboratory_maniac_and_whose_draw_it_is((Maniacs::DestroyedInResponse, 0));
    laboratory_maniac_controlled_by_the_other_player_does_not_win_for_its_owners_draw: laboratory_maniac_and_whose_draw_it_is((Maniacs::TheirCardUnderTheOtherPlayer, 0));
    laboratory_maniac_of_the_other_players_wins_for_the_player_who_controls_it: laboratory_maniac_and_whose_draw_it_is((Maniacs::TheOtherPlayersCardUnderThem, 0));
    laboratory_maniac_under_each_player_wins_for_the_one_who_draws: laboratory_maniac_and_whose_draw_it_is((Maniacs::OneEach, 0));
    laboratory_maniac_under_each_player_wins_for_the_second_player_who_draws: laboratory_maniac_and_whose_draw_it_is((Maniacs::OneEach, 1));
    laboratory_maniac_twice_wins_once: laboratory_maniac_and_whose_draw_it_is((Maniacs::Two, 0));
    laboratory_maniac_wins_the_turn_it_arrives: laboratory_maniac_and_whose_draw_it_is((Maniacs::ArrivedThisTurn, 0));
}

/// Something else that takes from an empty library, or that would go on
/// after the draw.
#[derive(Clone, Copy, PartialEq)]
enum Besides {
    /// Dream Twist, "Target player mills three cards.", at the Maniac's
    /// controller.
    AMill,
    /// Civilized Scholar's "Draw a card, then discard a card.", with two
    /// cards in hand to choose between.
    ADrawThenADiscard,
    /// Bloodgift Demon's "target player draws a card and loses 1 life",
    /// at its own controller, who has the Maniac too and 1 life.
    ADrawThenALoss,
    /// The same of the other player's Demon.
    TheOtherPlayersDraw,
}

/// Laboratory Maniac under the player `whose` names, with no card in
/// their library, and `what`.
///
/// To mill is not to draw (CR 701.17a, 121.1): with no library no card is
/// milled (701.17b), nobody wins and nobody loses. What draws has them win, and the game is
/// over before the rest of the same ability: they are not asked what to
/// discard and discard nothing; and at 1 life they lose no life, and win.
/// It is their draw whoever's ability it is. Nothing else of the game has
/// changed.
fn laboratory_maniac_and_the_rest((what, whose): (Besides, u8)) {
    let (mut registry, mut state, card) = board(Box::new(LaboratoryManiac));
    let (you, other) = (PlayerId(whose), 1 - whose);
    let maniac = on_the_battlefield(&mut state, &registry, card, whose);
    a_library(&mut state, &mut registry, other, 2);
    let mut expected;
    match what {
        Besides::AMill => {
            let spell = an_answer(&mut state, &mut registry, Box::new(DreamTwist), whose);
            has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
            mana_for_symbols(&mut state, you, oracle::cost("Dream Twist"));
            expected = everything(&state, &registry);
            cast_and_resolve(&mut state, &registry, spell, vec![Target::Player(you)]);
            expected.has_resolved(spell, Cast { by: whose, flashback: false }, you);
            nothing_has_triggered(&state, &registry, &expected);
            assert!(!state.is_game_over());
        }
        Besides::ADrawThenADiscard => {
            let scholars = registry.the_card(Box::new(CivilizedScholar));
            let scholar = on_the_battlefield(&mut state, &registry, scholars, whose);
            for creature in [true, false] {
                a_card_in(&mut state, &mut registry, whose, Zone::Hand, creature);
            }
            has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
            expected = everything(&state, &registry);
            is_tapped_for(&mut state, &registry, &mut expected, scholar, ("Civilized Scholar", 0), None);
            each_player_passes(&mut state, &registry);
            has_won(&state, &registry, &mut expected, maniac, whose);
        }
        Besides::ADrawThenALoss | Besides::TheOtherPlayersDraw => {
            let demons = registry.the_card(Box::new(BloodgiftDemon));
            let theirs = if what == Besides::ADrawThenALoss { whose } else { other };
            let demon = on_the_battlefield(&mut state, &registry, demons, theirs);
            state.players[usize::from(whose)].life = 1;
            before_the_turn_of(&mut state, theirs);
            expected = everything(&state, &registry);
            the_upkeep_begins(&mut state, &registry, &mut expected, theirs);
            its_trigger_is_aimed(&mut state, &registry, demon, &[], &[PlayerId(0), PlayerId(1)], Target::Player(you));
            expected.stack = 1;
            assert!(the_same(&everything(&state, &registry), &expected));
            each_player_passes(&mut state, &registry);
            has_won(&state, &registry, &mut expected, maniac, whose);
        }
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    laboratory_maniac_does_not_win_for_an_empty_library_milled: laboratory_maniac_and_the_rest((Besides::AMill, 0));
    laboratory_maniac_wins_before_the_discard_that_follows_the_draw: laboratory_maniac_and_the_rest((Besides::ADrawThenADiscard, 0));
    laboratory_maniac_wins_before_the_life_that_follows_the_draw_is_lost: laboratory_maniac_and_the_rest((Besides::ADrawThenALoss, 0));
    laboratory_maniac_wins_for_a_draw_the_other_player_has_its_controller_make: laboratory_maniac_and_the_rest((Besides::TheOtherPlayersDraw, 0));
    laboratory_maniac_of_the_second_player_wins_for_a_draw_the_first_has_them_make: laboratory_maniac_and_the_rest((Besides::TheOtherPlayersDraw, 1));
}

/// `cards` in the order they are in once shuffled into one library (CR
/// 701.24a): the order the engine's own shuffle gives them from the game's
/// random stream as it stood, `began`. The stream has moved on by the
/// numbers that one shuffle takes and no others.
fn shuffled(state: &mut GameState, cards: &[ObjectId], began: u64) -> [Option<ObjectId>; 6] {
    let after = state.rng_state;
    let mut order = [None; 6];
    for (slot, id) in order.iter_mut().zip(cards) {
        *slot = Some(*id);
    }
    state.rng_state = began;
    state.shuffle(&mut order[..cards.len()]);
    assert!(state.rng_state == after);
    order
}

/// `expected` with the library of the player `owner` names in the order
/// `order` and, as each card is revealed from the top of it, those before
/// `named` in their graveyard, the first revealed the oldest there, and
/// `named` out of the library: all of it, where `named` is none. How many
/// were revealed before it.
fn are_revealed(expected: &mut Everything, owner: u8, order: &[Option<ObjectId>; 6], named: Option<ObjectId>) -> usize {
    expected.players[usize::from(owner)].library = [None; 6];
    let (mut before, mut under, mut seen) = (0, 0, false);
    for id in order.iter().flatten() {
        if seen {
            expected.players[usize::from(owner)].library[under] = Some(*id);
            under += 1;
        } else if named == Some(*id) {
            seen = true;
        } else {
            before += 1;
            expected.is_buried(*id, owner);
        }
    }
    assert!(seen == named.is_some());
    before
}

/// `expected` with `id`, a Mirror-Mad Phantasm card, put onto the
/// battlefield from its owner `owner`'s library: a new object (CR 400.7),
/// a 5/1 as the Oracle prints it, untapped, with no counter and come under
/// their control this turn.
fn the_phantasm_is_put_onto_the_battlefield(state: &GameState, registry: &CardRegistry, expected: &mut Everything, id: ObjectId, owner: u8) {
    let printed = oracle::printed("Mirror-Mad Phantasm");
    expected.goes_to(id, Zone::Battlefield);
    *expected.of(id) = printed.on_the_battlefield(*expected.of(id), 0);
    assert!(expected.of(id).controller == PlayerId(owner));
    has_what_is_printed(state, registry, id, printed);
}

/// How a Mirror-Mad Phantasm stands as its ability is activated.
#[derive(Clone, Copy, PartialEq)]
enum Stands {
    /// Untapped, there since before this turn.
    AsItCame,
    /// Tapped, with two +1/+1 counters on it.
    TappedWithCounters,
    /// Come under its controller's control this turn: its cost has no {T}
    /// in it (CR 302.6).
    TheTurnItArrives,
}

/// Mirror-Mad Phantasm, "{1}{U}: This creature's owner shuffles it into
/// their library. If that player does, they reveal cards from the top of
/// that library until a card named Mirror-Mad Phantasm is revealed. The
/// player puts that card onto the battlefield and all other cards revealed
/// this way into their graveyard.", on the battlefield under its owner,
/// the player `whose` names, who activates it in a main phase of the
/// player `turn` names. Their library has `cards` cards, up to four, and
/// their graveyard one; `seed` is where the game's random stream stands,
/// and `at` how many cards are on top of the Phantasm once it is shuffled
/// from there.
///
/// The ability is on the stack for {1}{U} and the Phantasm where it was,
/// as `stands` has it. Each player passes and it resolves: the library
/// with the Phantasm in it is shuffled ([`shuffled`]), and those `at` cards
/// come off the top of it before the Phantasm: none, some or all of them.
/// They are in their owner's graveyard, the rest are in the
/// library under where it was, in the shuffled order, and the Phantasm is
/// on the battlefield, a new object with nothing of what it was
/// ([`the_phantasm_is_put_onto_the_battlefield`]). It has not died
/// (700.4). The other player's library is as it was, and nothing else of
/// the game has changed.
fn mirror_mad_phantasm(((cards, seed, at), stands, whose, turn): ((usize, u64, usize), Stands, u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(MirrorMadPhantasm));
    let phantasm = on_the_battlefield(&mut state, &registry, card, whose);
    match stands {
        Stands::AsItCame => {}
        Stands::TappedWithCounters => {
            let o = state.get_object_mut(phantasm).expect("just created");
            o.tapped = true;
            o.counters.insert(CounterType::PlusOnePlusOne, 2);
        }
        Stands::TheTurnItArrives => {
            state.get_object_mut(phantasm).expect("just created").summoning_sick = true;
        }
    }
    let library = a_library(&mut state, &mut registry, whose, cards);
    a_library(&mut state, &mut registry, 1 - whose, 3);
    a_card_in(&mut state, &mut registry, whose, Zone::Graveyard, false);
    a_creature_of(&mut state, &mut registry, A_CREATURE, whose);
    state.rng_state = seed;
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), turn);
    let mut expected = everything(&state, &registry);

    is_used(&mut state, &registry, &mut expected, phantasm, ("Mirror-Mad Phantasm", 0));
    the_top_resolves(&mut state, &registry, &mut expected);
    let mut all = [phantasm; 5];
    for (slot, id) in all.iter_mut().zip(library.iter().flatten()) {
        *slot = *id;
    }
    let order = shuffled(&mut state, &all[..=cards], seed);
    assert!(are_revealed(&mut expected, whose, &order, Some(phantasm)) == at);
    the_phantasm_is_put_onto_the_battlefield(&state, &registry, &mut expected, phantasm, whose);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    mirror_mad_phantasm_on_top_of_the_shuffled_library_comes_straight_back: mirror_mad_phantasm(((4, 5, 0), Stands::AsItCame, 0, 0));
    mirror_mad_phantasm_in_the_middle_of_the_shuffled_library_has_two_cards_put_into_the_graveyard: mirror_mad_phantasm(((4, 1, 2), Stands::AsItCame, 0, 0));
    mirror_mad_phantasm_on_the_bottom_of_the_shuffled_library_has_all_of_it_put_into_the_graveyard: mirror_mad_phantasm(((4, 17, 4), Stands::AsItCame, 0, 0));
    mirror_mad_phantasm_with_no_library_comes_straight_back: mirror_mad_phantasm(((0, 1, 0), Stands::AsItCame, 0, 0));
    mirror_mad_phantasm_of_the_second_player_comes_back_from_their_library: mirror_mad_phantasm(((4, 1, 2), Stands::AsItCame, 1, 1));
    mirror_mad_phantasm_is_activated_in_the_other_players_turn: mirror_mad_phantasm(((4, 1, 2), Stands::AsItCame, 0, 1));
    mirror_mad_phantasm_tapped_with_counters_comes_back_untapped_with_none: mirror_mad_phantasm(((4, 5, 0), Stands::TappedWithCounters, 0, 0));
    mirror_mad_phantasm_is_activated_the_turn_it_arrives: mirror_mad_phantasm(((4, 1, 2), Stands::TheTurnItArrives, 1, 1));
}

/// Mirror-Mad Phantasm owned by one player and controlled by the other,
/// the one `whose` names, in a turn of its owner's. "You can only activate
/// the ability if you control Mirror-Mad Phantasm, even if you don't own
/// it." (2011-09-22): its owner has priority with the mana for it and is
/// not offered it. They pass, and its controller activates it.
///
/// "This creature's owner shuffles it into their library": it is the
/// owner's library, and the owner puts it onto the battlefield again and
/// so under their own control (CR 110.2a), and the two cards revealed
/// before it into their own graveyard. Its controller's library is as it
/// was, and nothing else of the game has changed.
fn mirror_mad_phantasm_of_the_other_players(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(MirrorMadPhantasm));
    let owner = 1 - whose;
    let phantasm = on_the_battlefield(&mut state, &registry, card, owner);
    state.get_object_mut(phantasm).expect("just created").controller = PlayerId(whose);
    let library = a_library(&mut state, &mut registry, owner, 4);
    a_library(&mut state, &mut registry, whose, 3);
    state.rng_state = 1;
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(owner), owner);
    mana_for_symbols(&mut state, PlayerId(owner), oracle::ability_cost("Mirror-Mad Phantasm", 0));
    assert!(abilities_offered(&state, &registry, phantasm) == 0);
    comes_to_have_priority(&mut state, &registry, PlayerId(whose));
    let mut expected = everything(&state, &registry);

    is_used(&mut state, &registry, &mut expected, phantasm, ("Mirror-Mad Phantasm", 0));
    the_top_resolves(&mut state, &registry, &mut expected);
    let [Some(a), Some(b), Some(c), Some(d)] = library else { panic!("a library of four") };
    let order = shuffled(&mut state, &[a, b, c, d, phantasm], 1);
    assert!(are_revealed(&mut expected, owner, &order, Some(phantasm)) == 2);
    the_phantasm_is_put_onto_the_battlefield(&state, &registry, &mut expected, phantasm, owner);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    mirror_mad_phantasm_of_the_second_players_activated_by_the_first_comes_back_under_the_second: mirror_mad_phantasm_of_the_other_players(0);
    mirror_mad_phantasm_of_the_first_players_activated_by_the_second_comes_back_under_the_first: mirror_mad_phantasm_of_the_other_players(1);
}

/// Two Mirror-Mad Phantasm cards of the player `whose` names: the one on
/// the battlefield whose ability they activate, and one on top of a
/// library of three; a third is on the battlefield beside the first.
///
/// They reveal "until a card named Mirror-Mad Phantasm is revealed": the
/// first of the two that comes off the top of the shuffled library, by
/// `seed` the one shuffled in or the `other`, which was there. That one is
/// on the battlefield, and the one that is not is in the library still, in
/// its place, whichever of the two it is. The third Phantasm is as it was.
/// Nothing else of the game has changed.
fn mirror_mad_phantasm_and_another((seed, other, whose): (u64, bool, u8)) {
    let (mut registry, mut state, card) = board(Box::new(MirrorMadPhantasm));
    let phantasm = on_the_battlefield(&mut state, &registry, card, whose);
    on_the_battlefield(&mut state, &registry, card, whose);
    let second = state.create_card(card, PlayerId(whose), Zone::Library, &registry);
    state.players[usize::from(whose)].library_order.push(second);
    let [Some(a), Some(b), ..] = a_library(&mut state, &mut registry, whose, 2) else { panic!("a library of two") };
    state.rng_state = seed;
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);

    is_used(&mut state, &registry, &mut expected, phantasm, ("Mirror-Mad Phantasm", 0));
    the_top_resolves(&mut state, &registry, &mut expected);
    let order = shuffled(&mut state, &[second, a, b, phantasm], seed);
    // The one activated is in the library now, and one of the two leaves it.
    expected.goes_to(phantasm, Zone::Library);
    let found = if other { second } else { phantasm };
    are_revealed(&mut expected, whose, &order, Some(found));
    the_phantasm_is_put_onto_the_battlefield(&state, &registry, &mut expected, found, whose);
    let left = if other { phantasm } else { second };
    assert!(expected.players[usize::from(whose)].library.contains(&Some(left)));
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    mirror_mad_phantasm_is_found_before_another_in_the_library: mirror_mad_phantasm_and_another((3, false, 0));
    mirror_mad_phantasm_is_left_in_the_library_when_another_is_found_first: mirror_mad_phantasm_and_another((7, true, 0));
}

/// What a copy of Mirror-Mad Phantasm is shuffled into.
#[derive(Clone, Copy, PartialEq)]
enum Finds {
    /// A library with no card of that name in it.
    NoCard,
    /// A library with a Mirror-Mad Phantasm card in it.
    TheCard,
}

/// A copy of Mirror-Mad Phantasm under the player `whose` names, a token
/// of Cackling Counterpart's or their Evil Twin, has the ability (CR
/// 707.2), and they activate it with three other cards in their library.
///
/// It is shuffled into the library: the token, which is not a card
/// (111.6), and will cease to exist (111.7), or the Evil Twin card, which
/// is a copy of nothing there (400.7) and is named Evil Twin. "If no card
/// named Mirror-Mad Phantasm is revealed (possibly because it was a card
/// copying Mirror-Mad Phantasm or it was a token), all cards from that
/// library will be put into their owner's graveyard." (2011-09-22): each
/// of the three, and the Twin with them, and nothing is put onto the
/// battlefield. With a Mirror-Mad Phantasm card in the library that card
/// is found, on the battlefield, and what was under it is in the library
/// still, the Twin among it if that is where it was. The Phantasm that was
/// copied is as it was. Nothing else of the game has changed. `seed` is
/// where the game's random stream stands: at 6 the copy comes off the top
/// of the library before the third card, which is the Phantasm card if
/// there is one, and a card is left under that; at 3 the third card is on
/// top and the copy under it.
fn mirror_mad_phantasm_copied((token, finds, seed, whose): (bool, Finds, u64, u8)) {
    let (mut registry, mut state, card) = board(Box::new(MirrorMadPhantasm));
    let original = on_the_battlefield(&mut state, &registry, card, whose);
    let [Some(a), Some(b), third, _] = a_library(&mut state, &mut registry, whose, if finds == Finds::NoCard { 3 } else { 2 }) else { panic!("a library") };
    let third = if let Some(third) = third {
        third
    } else {
        let there = state.create_card(card, PlayerId(whose), Zone::Library, &registry);
        state.players[usize::from(whose)].library_order.push(there);
        there
    };
    let copy = is_copied(&mut state, &mut registry, token, original, whose);
    has_what_is_printed(&state, &registry, copy, oracle::printed("Mirror-Mad Phantasm"));
    state.rng_state = seed;
    let mut expected = everything(&state, &registry);

    is_used(&mut state, &registry, &mut expected, copy, ("Mirror-Mad Phantasm", 0));
    the_top_resolves(&mut state, &registry, &mut expected);
    let mut order = shuffled(&mut state, &[a, b, third, copy], seed);
    if token {
        // It is no card, wherever in the library it was.
        assert!(state.get_object(copy).is_none());
        expected.objects[usize::try_from(copy.0).expect("a small id")] = None;
        for slot in &mut order {
            if *slot == Some(copy) {
                *slot = None;
            }
        }
    } else {
        let printed = oracle::printed("Evil Twin");
        assert!(state.get_object(copy).expect("still a card").name == "Evil Twin");
        expected.goes_to(copy, Zone::Library);
        (expected.of(copy).power, expected.of(copy).toughness) = (printed.power, printed.toughness);
    }
    let found = if finds == Finds::TheCard { Some(third) } else { None };
    are_revealed(&mut expected, whose, &order, found);
    if let Some(found) = found {
        the_phantasm_is_put_onto_the_battlefield(&state, &registry, &mut expected, found, whose);
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    mirror_mad_phantasm_copied_by_a_token_has_the_whole_library_put_into_the_graveyard: mirror_mad_phantasm_copied((true, Finds::NoCard, 6, 0));
    mirror_mad_phantasm_copied_by_the_second_players_token_has_their_whole_library_put_into_the_graveyard: mirror_mad_phantasm_copied((true, Finds::NoCard, 3, 1));
    mirror_mad_phantasm_copied_by_a_token_finds_the_card_under_it_in_the_library: mirror_mad_phantasm_copied((true, Finds::TheCard, 6, 0));
    mirror_mad_phantasm_copied_by_a_token_finds_the_card_over_it_in_the_library: mirror_mad_phantasm_copied((true, Finds::TheCard, 3, 0));
    mirror_mad_phantasm_copied_by_an_evil_twin_has_the_whole_library_and_the_twin_put_into_the_graveyard: mirror_mad_phantasm_copied((false, Finds::NoCard, 6, 0));
    mirror_mad_phantasm_copied_by_an_evil_twin_finds_the_card_under_the_twin_in_the_library: mirror_mad_phantasm_copied((false, Finds::TheCard, 6, 0));
    mirror_mad_phantasm_copied_by_an_evil_twin_finds_the_card_and_leaves_the_twin_in_the_library: mirror_mad_phantasm_copied((false, Finds::TheCard, 3, 0));
}

/// How a Mirror-Mad Phantasm is not the one it was as its ability
/// resolves.
#[derive(Clone, Copy, PartialEq)]
enum Gone {
    /// The other player destroyed it.
    Destroyed,
    /// It was destroyed, and was the card of the player who did not
    /// control it.
    DestroyedAndTheOtherPlayers,
    /// It was destroyed and its controller has put it back onto the
    /// battlefield with a Grimoire of the Dead.
    DestroyedAndBack,
    /// Its ability was activated twice, and the second to be activated has
    /// resolved and put it back.
    ActivatedTwice,
}

/// Mirror-Mad Phantasm's ability activated by the player `whose` names,
/// and `how` it is gone from the battlefield before that resolves.
///
/// The ability resolves without it (CR 113.7a), and finds no Phantasm to
/// shuffle: one put back onto the battlefield is a new object (400.7).
/// "If an effect would cause a player to shuffle one or more specific
/// objects into a library, that library is shuffled even if none of those
/// objects are in the zone they're expected to be in" (701.24c): its
/// owner's library is shuffled with nothing put into it. The owner did not
/// shuffle it in, "if that player does", so no card is revealed or leaves
/// the library, and the Phantasm is where it was: in the graveyard, or on
/// the battlefield. Nothing else of the game has changed.
fn mirror_mad_phantasm_gone((how, whose): (Gone, u8)) {
    let (mut registry, mut state, card) = board(Box::new(MirrorMadPhantasm));
    let owner = if how == Gone::DestroyedAndTheOtherPlayers { 1 - whose } else { whose };
    let phantasm = on_the_battlefield(&mut state, &registry, card, owner);
    state.get_object_mut(phantasm).expect("just created").controller = PlayerId(whose);
    let grimoire = a_grimoire(&mut state, &mut registry, whose);
    let blade = an_answer(&mut state, &mut registry, Box::new(DoomBlade), 1 - whose);
    let library = a_library(&mut state, &mut registry, owner, 4);
    a_library(&mut state, &mut registry, 1 - owner, 3);
    let [Some(a), Some(b), Some(c), Some(d)] = library else { panic!("a library of four") };
    state.rng_state = 1;
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);

    is_used(&mut state, &registry, &mut expected, phantasm, ("Mirror-Mad Phantasm", 0));
    let mut in_the_library = [a, b, c, d];
    let mut left = 4;
    if how == Gone::ActivatedTwice {
        is_used(&mut state, &registry, &mut expected, phantasm, ("Mirror-Mad Phantasm", 0));
        the_top_resolves(&mut state, &registry, &mut expected);
        let order = shuffled(&mut state, &[a, b, c, d, phantasm], 1);
        assert!(are_revealed(&mut expected, whose, &order, Some(phantasm)) == 2);
        the_phantasm_is_put_onto_the_battlefield(&state, &registry, &mut expected, phantasm, whose);
        left = 0;
        for id in expected.players[usize::from(whose)].library.iter().flatten() {
            in_the_library[left] = *id;
            left += 1;
        }
        assert!(left == 2);
    } else {
        expected.is_buried(phantasm, owner);
        expected.a_creature_died = true;
        is_answered_with(&mut state, &registry, &mut expected, (blade, "Doom Blade"), phantasm);
        if how == Gone::DestroyedAndBack {
            comes_back_in_response(&mut state, &registry, &mut expected, grimoire, phantasm, (5, 1));
        }
    }
    assert!(state.stack.len() == 1 && the_same(&everything(&state, &registry), &expected));

    let began = state.rng_state;
    the_top_resolves(&mut state, &registry, &mut expected);
    is_shuffled_from(&mut state, &mut expected, owner, &in_the_library[..left], began);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    mirror_mad_phantasm_destroyed_in_response_has_the_library_shuffled_and_nothing_revealed: mirror_mad_phantasm_gone((Gone::Destroyed, 0));
    mirror_mad_phantasm_of_the_second_player_destroyed_in_response_has_their_library_shuffled: mirror_mad_phantasm_gone((Gone::Destroyed, 1));
    mirror_mad_phantasm_of_the_other_players_destroyed_in_response_has_its_owners_library_shuffled: mirror_mad_phantasm_gone((Gone::DestroyedAndTheOtherPlayers, 0));
    mirror_mad_phantasm_destroyed_and_back_is_not_shuffled_in: mirror_mad_phantasm_gone((Gone::DestroyedAndBack, 0));
    mirror_mad_phantasm_activated_twice_is_shuffled_in_once: mirror_mad_phantasm_gone((Gone::ActivatedTwice, 0));
}

/// Mirror-Mad Phantasm on the battlefield under the player `whose` names,
/// who has priority in their main phase: its ability is offered for
/// {1}{U}, and not for one mana less, nor for two mana with no blue in it
/// ([`is_not_activated`]).
fn mirror_mad_phantasm_is_not_activated((why, whose): (Refused, u8)) {
    let (mut registry, mut state, card) = board(Box::new(MirrorMadPhantasm));
    let phantasm = on_the_battlefield(&mut state, &registry, card, whose);
    a_library(&mut state, &mut registry, whose, 2);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    is_not_activated(&mut state, &registry, phantasm, ("Mirror-Mad Phantasm", 0), None, why);
    std::mem::forget((registry, state));
}

/// Mirror-Mad Phantasm in the hand or the graveyard of the player `whose`
/// names, the zone `there`: its ability functions only on the battlefield
/// (CR 113.6), and with the mana for it in their pool it is not offered,
/// and played all the same nothing changes ([`is_refused`]).
fn mirror_mad_phantasm_off_the_battlefield((there, whose): (Zone, u8)) {
    let (mut registry, mut state, card) = board(Box::new(MirrorMadPhantasm));
    let phantasm = is_somewhere(&mut state, &registry, card, there, whose);
    a_library(&mut state, &mut registry, whose, 2);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    mana_for_symbols(&mut state, PlayerId(whose), oracle::ability_cost("Mirror-Mad Phantasm", 0));
    is_refused(&mut state, &registry, phantasm, 0, &[]);
    std::mem::forget((registry, state));
}

through_the_stack! {
    mirror_mad_phantasm_is_not_activated_for_one_mana_less: mirror_mad_phantasm_is_not_activated((Refused::ForOneManaLess, 0));
    mirror_mad_phantasm_is_not_activated_for_mana_with_no_blue_in_it: mirror_mad_phantasm_is_not_activated((Refused::ForManaOfNoColour, 0));
    mirror_mad_phantasm_in_hand_is_not_activated: mirror_mad_phantasm_off_the_battlefield((Zone::Hand, 0));
    mirror_mad_phantasm_in_the_graveyard_is_not_activated: mirror_mad_phantasm_off_the_battlefield((Zone::Graveyard, 0));
}

a_colour_short! { Blue
    mirror_mad_phantasm_is_not_activated_with_colourless_for_its_blue: mirror_mad_phantasm_is_not_activated((Refused::ForOneManaLess, 0));
}

/// The object made last of all that are in `expected`: what is made next
/// has the ids after its own.
fn the_newest(expected: &Everything) -> ObjectId {
    let at = expected.objects.iter().rposition(Option::is_some).expect("an object");
    ObjectId(u64::try_from(at).expect("a small id"))
}

/// How many tokens an effect that creates `n` creates under a player who
/// controls `lives` Parallel Lives: "If you control two Parallel Lives,
/// then the number of tokens created is four times the original number. If
/// you control three, then the number of tokens created is eight times the
/// original number, and so on." (2023-09-01)
fn so_many(n: u64, lives: u8) -> u64 {
    n << lives
}

/// What creates tokens in a row of [`parallel_lives`].
#[derive(Clone, Copy, PartialEq)]
enum Maker {
    /// The spell Midnight Haunting, "Create two 1/1 white Spirit creature
    /// tokens with flying."
    MidnightHaunting,
    /// The spell Moan of the Unhallowed, "Create two 2/2 black Zombie
    /// creature tokens.", cast with "Flashback {5}{B}{B}".
    MoanOfTheUnhallowed,
    /// The spell Spider Spawning, "Create a 1/2 green Spider creature token
    /// with reach for each creature card in your graveyard.", with so many
    /// there.
    SpiderSpawning(u8),
    /// The activated ability of Bloodline Keeper, "{T}: Create a 2/2 black
    /// Vampire creature token with flying."
    BloodlineKeeper,
    /// The loyalty ability of Garruk Relentless, "0: Create a 2/2 green
    /// Wolf creature token."
    GarrukRelentless,
    /// The triggered ability of Doomed Traveler, "When this creature dies,
    /// create a 1/1 white Spirit creature token with flying."
    DoomedTraveler,
}

impl Maker {
    /// How many tokens its text creates, and what each is.
    fn creates(self) -> (u64, (i32, i32), Color, &'static str, &'static [Keyword]) {
        match self {
            Maker::MidnightHaunting => (2, (1, 1), Color::White, "Spirit", &[Keyword::Flying]),
            Maker::MoanOfTheUnhallowed => (2, (2, 2), Color::Black, "Zombie", &[]),
            Maker::SpiderSpawning(cards) => (u64::from(cards), (1, 2), Color::Green, "Spider", &[Keyword::Reach]),
            Maker::BloodlineKeeper => (1, (2, 2), Color::Black, "Vampire", &[Keyword::Flying]),
            Maker::GarrukRelentless => (1, (2, 2), Color::Green, "Wolf", &[]),
            Maker::DoomedTraveler => (1, (1, 1), Color::White, "Spirit", &[Keyword::Flying]),
        }
    }

    /// Its card where the player `whose` names uses it from, and what it
    /// counts.
    fn is_there(self, state: &mut GameState, registry: &mut CardRegistry, whose: u8) -> ObjectId {
        let (card, there): (Box<dyn CardBehavior>, Zone) = match self {
            Maker::MidnightHaunting => (Box::new(MidnightHaunting), Zone::Hand),
            Maker::MoanOfTheUnhallowed => (Box::new(MoanOfTheUnhallowed), Zone::Graveyard),
            Maker::SpiderSpawning(cards) => {
                for _ in 0..cards {
                    in_the_graveyard(state, registry, A_CREATURE, whose);
                }
                (Box::new(SpiderSpawning), Zone::Hand)
            }
            Maker::BloodlineKeeper => (Box::new(BloodlineKeeper), Zone::Battlefield),
            Maker::GarrukRelentless => (Box::new(GarrukRelentless), Zone::Battlefield),
            Maker::DoomedTraveler => (Box::new(DoomedTraveler), Zone::Battlefield),
        };
        let card = registry.the_card(card);
        let id = is_somewhere(state, registry, card, there, whose);
        if self == Maker::GarrukRelentless {
            state.get_object_mut(id).expect("just created").counters.insert(CounterType::Loyalty, 3);
        }
        id
    }

    /// The player `whose` names, who has priority and no mana, casts it or
    /// activates it, or it dies: the spell or ability that will create the
    /// tokens is on the stack, and `expected` is changed to that.
    fn is_used(self, state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, id: ObjectId, whose: u8) {
        let cost = match self {
            Maker::MidnightHaunting => oracle::cost("Midnight Haunting"),
            Maker::MoanOfTheUnhallowed => oracle::flashback_cost("Moan of the Unhallowed"),
            Maker::SpiderSpawning(_) => oracle::cost("Spider Spawning"),
            Maker::BloodlineKeeper => return is_tapped_for(state, registry, expected, id, ("Bloodline Keeper", 0), None),
            Maker::GarrukRelentless => {
                let wolf = Action::ActivateLoyaltyAbility { object_id: id, ability_index: 1, targets: Vec::new() };
                is_activated(state, registry, expected, id, &wolf);
                std::mem::forget(wolf);
                return;
            }
            Maker::DoomedTraveler => {
                dies(state, registry, expected, id);
                its_trigger_is_on_top(state, id, 0, None);
                expected.stack = 1;
                return;
            }
        };
        has_the_mana(state, expected, whose, cost);
        casts(state, registry, id, Vec::new());
        goes_on_the_stack(expected, id, whose);
    }

    /// `expected` with it resolved but for the tokens, and with nothing
    /// under it on the stack: a spell is where it rests.
    fn has_resolved(self, expected: &mut Everything, id: ObjectId, whose: u8) {
        if matches!(self, Maker::MidnightHaunting | Maker::MoanOfTheUnhallowed | Maker::SpiderSpawning(_)) {
            rests_after_a_cast(expected, id, whose, self == Maker::MoanOfTheUnhallowed);
        }
    }
}

/// Parallel Lives, "If an effect would create one or more tokens under
/// your control, it creates twice that many of those tokens instead.":
/// `yours` of them on the battlefield under the player `whose` names, up
/// to three, and `theirs` under the other player. In a main phase of the
/// player `turn` names `whose` uses `maker`, a spell, an activated, a
/// loyalty or a triggered ability that creates tokens: few enough that the
/// game has no more than 23 objects. The turn is their own, or, of an
/// instant, an ability with {T} or a creature that dies, the other
/// player's too: the replacement is not of a turn.
///
/// It is on the stack, and no token yet; each player passes and it
/// resolves: there are twice as many tokens as its text says for each
/// Parallel Lives of `whose`'s ([`so_many`]), and as many as it says for
/// all that the other player controls: those tokens are not created under
/// *their* control. An effect that creates none creates none: "one or
/// more". Each token is under `whose`, of the size, colour and subtype and
/// with exactly the keywords the text gives one (111.3): "Everything that
/// is specified by the effect creating the original token or tokens will
/// also be true about the additional token or tokens created by Parallel
/// Lives's replacement effect." (2023-09-01). Nothing is asked, which of
/// two such effects applies first (616.1) making no difference. Nothing
/// else of the game has changed.
fn parallel_lives((maker, yours, theirs, whose, turn): (Maker, u8, u8, u8, u8)) {
    assert!(turn == whose || matches!(maker, Maker::MidnightHaunting | Maker::BloodlineKeeper | Maker::DoomedTraveler));
    let (mut registry, mut state, card) = board(Box::new(ParallelLives));
    for _ in 0..yours {
        on_the_battlefield(&mut state, &registry, card, whose);
    }
    for _ in 0..theirs {
        on_the_battlefield(&mut state, &registry, card, 1 - whose);
    }
    let id = maker.is_there(&mut state, &mut registry, whose);
    // A creature dies with nobody having passed, so with priority the
    // active player's; and `whose` has it to cast or to activate.
    let first = if maker == Maker::DoomedTraveler { turn } else { whose };
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(first), turn);
    let mut expected = everything(&state, &registry);
    let last = the_newest(&expected);

    maker.is_used(&mut state, &registry, &mut expected, id, whose);
    assert!(the_same(&everything(&state, &registry), &expected));
    the_top_resolves(&mut state, &registry, &mut expected);
    let (n, size, colour, subtype, keywords) = maker.creates();
    are_new_tokens(&state, &registry, &mut expected, (last, so_many(n, yours), whose), size, colour, subtype, keywords);
    maker.has_resolved(&mut expected, id, whose);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    parallel_lives_has_a_spell_create_four_spirits_for_two: parallel_lives((Maker::MidnightHaunting, 1, 0, 0, 0));
    parallel_lives_of_the_second_player_has_a_spell_create_four_spirits_for_two: parallel_lives((Maker::MidnightHaunting, 1, 0, 1, 1));
    parallel_lives_has_a_spell_create_four_spirits_in_the_other_players_turn: parallel_lives((Maker::MidnightHaunting, 1, 0, 0, 1));
    parallel_lives_twice_has_a_spell_create_eight_spirits_for_two: parallel_lives((Maker::MidnightHaunting, 2, 0, 0, 0));
    parallel_lives_three_times_has_a_spell_create_sixteen_spirits_for_two: parallel_lives((Maker::MidnightHaunting, 3, 0, 0, 0));
    parallel_lives_of_the_other_player_leaves_two_spirits_two: parallel_lives((Maker::MidnightHaunting, 0, 1, 0, 0));
    parallel_lives_under_each_player_has_a_spell_create_four_spirits_for_two: parallel_lives((Maker::MidnightHaunting, 1, 1, 0, 0));
    parallel_lives_has_a_spell_with_flashback_create_four_zombies_for_two: parallel_lives((Maker::MoanOfTheUnhallowed, 1, 0, 0, 0));
    parallel_lives_has_no_spider_created_for_no_creature_card: parallel_lives((Maker::SpiderSpawning(0), 1, 0, 0, 0));
    parallel_lives_has_two_spiders_created_for_one_creature_card: parallel_lives((Maker::SpiderSpawning(1), 1, 0, 0, 0));
    parallel_lives_has_six_spiders_created_for_three_creature_cards: parallel_lives((Maker::SpiderSpawning(3), 1, 0, 0, 0));
    parallel_lives_has_an_activated_ability_create_two_vampires_for_one: parallel_lives((Maker::BloodlineKeeper, 1, 0, 0, 0));
    parallel_lives_of_the_other_player_leaves_one_vampire_one: parallel_lives((Maker::BloodlineKeeper, 0, 1, 1, 1));
    parallel_lives_has_a_loyalty_ability_create_two_wolves_for_one: parallel_lives((Maker::GarrukRelentless, 1, 0, 0, 0));
    parallel_lives_has_a_triggered_ability_create_two_spirits_for_one: parallel_lives((Maker::DoomedTraveler, 1, 0, 0, 0));
    parallel_lives_of_the_second_player_has_a_triggered_ability_create_two_spirits_in_the_first_players_turn: parallel_lives((Maker::DoomedTraveler, 1, 0, 1, 0));
    parallel_lives_twice_has_a_triggered_ability_create_four_spirits_for_one: parallel_lives((Maker::DoomedTraveler, 2, 0, 1, 1));
}

/// Where the one Parallel Lives of a row is as the spell resolves, and
/// whose.
#[derive(Clone, Copy, PartialEq)]
enum Lives {
    InHand,
    InTheGraveyard,
    /// On the battlefield as the spell was cast, and destroyed in response
    /// by the other player's Naturalize.
    Destroyed,
    /// The caster's card, controlled by the other player.
    UnderTheOtherPlayer,
    /// The other player's card, controlled by the caster.
    OfTheOtherPlayers,
    /// Cast by the caster this turn, and resolved before the spell was
    /// cast.
    ArrivedThisTurn,
}

/// Parallel Lives where `there` says, the player `whose` names casting
/// Midnight Haunting in their main phase, "Create two 1/1 white Spirit
/// creature tokens with flying."
///
/// Created "under your control" is of who controls the Parallel Lives as
/// the tokens would be created (CR 109.5), whoever owns it: under the caster
/// it is four tokens, that turn too, for it needs nothing of its having
/// been there; and under the other player, in a hand or a graveyard, where
/// it does nothing (113.6), or destroyed before the spell resolves
/// ("Replacement effects must exist before the appropriate event occurs",
/// 614.4), it is two. Nothing else of the game has changed.
fn parallel_lives_there_or_not((there, whose): (Lives, u8)) {
    let (mut registry, mut state, card) = board(Box::new(ParallelLives));
    let maker = Maker::MidnightHaunting;
    let lives = match there {
        Lives::InHand | Lives::ArrivedThisTurn => is_somewhere(&mut state, &registry, card, Zone::Hand, whose),
        Lives::InTheGraveyard => is_somewhere(&mut state, &registry, card, Zone::Graveyard, whose),
        Lives::Destroyed => on_the_battlefield(&mut state, &registry, card, whose),
        Lives::UnderTheOtherPlayer | Lives::OfTheOtherPlayers => {
            let controller = if there == Lives::OfTheOtherPlayers { whose } else { 1 - whose };
            let id = on_the_battlefield(&mut state, &registry, card, 1 - controller);
            state.get_object_mut(id).expect("just created").controller = PlayerId(controller);
            id
        }
    };
    let naturalize = an_answer(&mut state, &mut registry, Box::new(Naturalize), 1 - whose);
    let id = maker.is_there(&mut state, &mut registry, whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    if there == Lives::ArrivedThisTurn {
        mana_for_symbols(&mut state, PlayerId(whose), oracle::cost("Parallel Lives"));
        cast_and_resolve(&mut state, &registry, lives, Vec::new());
    }
    let mut expected = everything(&state, &registry);
    let last = the_newest(&expected);

    maker.is_used(&mut state, &registry, &mut expected, id, whose);
    if there == Lives::Destroyed {
        expected.is_buried(lives, whose);
        is_answered_with(&mut state, &registry, &mut expected, (naturalize, "Naturalize"), lives);
    }
    assert!(the_same(&everything(&state, &registry), &expected));
    the_top_resolves(&mut state, &registry, &mut expected);
    let (n, size, colour, subtype, keywords) = maker.creates();
    let doubled = matches!(there, Lives::OfTheOtherPlayers | Lives::ArrivedThisTurn);
    are_new_tokens(&state, &registry, &mut expected, (last, so_many(n, u8::from(doubled)), whose), size, colour, subtype, keywords);
    maker.has_resolved(&mut expected, id, whose);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    parallel_lives_in_hand_leaves_two_spirits_two: parallel_lives_there_or_not((Lives::InHand, 0));
    parallel_lives_in_the_graveyard_leaves_two_spirits_two: parallel_lives_there_or_not((Lives::InTheGraveyard, 0));
    parallel_lives_destroyed_in_response_leaves_two_spirits_two: parallel_lives_there_or_not((Lives::Destroyed, 0));
    parallel_lives_controlled_by_the_other_player_leaves_its_owners_two_spirits_two: parallel_lives_there_or_not((Lives::UnderTheOtherPlayer, 0));
    parallel_lives_of_the_other_players_has_four_spirits_created_for_the_player_who_controls_it: parallel_lives_there_or_not((Lives::OfTheOtherPlayers, 1));
    parallel_lives_has_four_spirits_created_the_turn_it_arrives: parallel_lives_there_or_not((Lives::ArrivedThisTurn, 0));
}

/// What Cackling Counterpart copies beside a Parallel Lives.
#[derive(Clone, Copy, PartialEq)]
enum Copied {
    /// The artifact creature card [`A_GOLEM`], a 3/3.
    AGolem,
    /// Villagers of Estwald with its other face up, Howlpack of Estwald, a
    /// 4/6.
    AHowlpack,
    /// An Evil Twin that is a copy of nothing, with a +1/+1 counter on it.
    ATwinOfNothing,
}

/// Cackling Counterpart, "Create a token that's a copy of target creature
/// you control.", cast by the player `whose` names, who controls `lives`
/// Parallel Lives, up to three, or one of a Twin, at their creature `what`.
///
/// Each of the tokens is that copy: twice as many for each Parallel Lives,
/// everything specified by the effect being "true about the additional
/// token or tokens" (2023-09-01). Of the 3/3 artifact creature each is
/// that. Of a double-faced permanent with its back face up each enters
/// with its back face up (CR 707.8a). Of an Evil Twin that is a copy of
/// nothing each may enter as a copy of a creature on the battlefield: its
/// controller is asked for each before either is there (614.12a), and
/// offered the three creatures that are there both times and not the other
/// token, which enters at the same time (Evil Twin's ruling of 2017-03-14:
/// "If Evil Twin somehow enters the battlefield at the same time as
/// another creature, Evil Twin can't become a copy of that creature."): the
/// first enters as a copy of the other player's 2/6 and the second as a
/// copy of a 4/2 of theirs. Nothing else of the game has changed.
fn parallel_lives_and_a_copy((what, lives, whose): (Copied, u8, u8)) {
    let (mut registry, mut state, card) = board(Box::new(ParallelLives));
    let you = PlayerId(whose);
    for _ in 0..lives {
        on_the_battlefield(&mut state, &registry, card, whose);
    }
    let mine = a_permanent(&mut state, &mut registry, Permanent::Monstrous, (whose, whose));
    let theirs = a_permanent(&mut state, &mut registry, Permanent::Stout, (1 - whose, 1 - whose));
    let original = match what {
        Copied::AGolem => a_creature_of(&mut state, &mut registry, A_GOLEM, whose),
        Copied::AHowlpack => {
            let card = registry.the_card(Box::new(VillagersOfEstwald));
            let id = on_the_battlefield(&mut state, &registry, card, whose);
            state.get_object_mut(id).expect("just created").is_transformed = true;
            id
        }
        Copied::ATwinOfNothing => {
            let card = registry.the_card(Box::new(EvilTwin));
            let id = on_the_battlefield(&mut state, &registry, card, whose);
            state.get_object_mut(id).expect("just created").counters.insert(CounterType::PlusOnePlusOne, 1);
            id
        }
    };
    let spell = an_answer(&mut state, &mut registry, Box::new(CacklingCounterpart), whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
    let mut expected = everything(&state, &registry);

    has_the_mana(&mut state, &mut expected, whose, oracle::cost("Cackling Counterpart"));
    casts(&mut state, &registry, spell, vec![Target::Object(original)]);
    goes_on_the_stack(&mut expected, spell, whose);
    assert!(the_same(&everything(&state, &registry), &expected));
    the_top_resolves(&mut state, &registry, &mut expected);
    let n = so_many(1, lives);
    match what {
        Copied::AGolem => {
            for k in 1..=n {
                let token = ObjectId(spell.0 + k);
                is_a_token_as_printed(&state, &registry, token, (A_GOLEM.name, &[], what_it_prints(A_GOLEM)), you);
                expected.is_a_new_token(token, whose, (3, 3));
            }
        }
        Copied::AHowlpack => {
            let howlpack = Printed { cost: &[], ..oracle::printed("Howlpack of Estwald") };
            for k in 1..=n {
                let token = ObjectId(spell.0 + k);
                is_a_token_as_printed(&state, &registry, token, ("Howlpack of Estwald", &[Color::Green], howlpack), you);
                expected.objects[usize::try_from(token.0).expect("a small id")] = Some(Seen { sick: true, token: true, ..*expected.of(original) });
            }
            assert!(expected.of(original).transformed);
        }
        Copied::ATwinOfNothing => {
            assert!(n == 2);
            for copied in [theirs, mine] {
                match &state.awaiting_action {
                    Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTarget { options, optional, effect: PendingEffect::EnterAsCopy { .. }, .. }, .. }) => {
                        assert!(*player == you && *optional && options.len() == 3);
                        for id in [original, mine, theirs] {
                            assert!(options.contains(&Target::Object(id)));
                        }
                    }
                    _ => panic!("the engine asks what a token enters as a copy of"),
                }
                let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(Target::Object(copied))) };
                play(&mut state, &registry, &answer);
                std::mem::forget(answer);
                to_the_next_decision(&mut state, &registry);
            }
            let last = the_newest(&expected);
            for (k, plain, size) in [(1, Permanent::Stout.card(), (2, 6)), (2, Permanent::Monstrous.card(), (4, 2))] {
                let token = ObjectId(last.0 + k);
                is_a_token_as_printed(&state, &registry, token, (plain.name, &[], what_it_prints(plain)), you);
                expected.is_a_new_token(token, whose, size);
            }
        }
    }
    rests_after_a_cast(&mut expected, spell, whose, false);
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    parallel_lives_has_two_tokens_created_that_are_copies_of_one_creature: parallel_lives_and_a_copy((Copied::AGolem, 1, 0));
    parallel_lives_twice_has_four_tokens_created_that_are_copies_of_one_creature: parallel_lives_and_a_copy((Copied::AGolem, 2, 1));
    parallel_lives_has_two_tokens_created_with_the_back_face_up_of_a_creature_with_its_back_face_up: parallel_lives_and_a_copy((Copied::AHowlpack, 1, 0));
    parallel_lives_has_two_tokens_created_that_each_enter_as_a_copy_of_a_creature_chosen_for_it: parallel_lives_and_a_copy((Copied::ATwinOfNothing, 1, 0));
}

/// An attack that creates tokens beside a Parallel Lives.
#[derive(Clone, Copy, PartialEq)]
enum Attack {
    /// Geist of Saint Traft's: "create a 4/4 white Angel creature token
    /// with flying that's tapped and attacking. Exile that token at end of
    /// combat."
    AGeist,
    /// Kessig Cagebreakers', with two creature cards in their controller's
    /// graveyard: "create a 2/2 green Wolf creature token that's tapped and
    /// attacking for each creature card in your graveyard."
    TheCagebreakers,
}

/// Each player passes until the end of combat step of a turn of the player
/// `whose` names has come and gone, whatever is put on the stack in it
/// resolving, and that player has priority in their second main phase.
///
/// How many abilities that is, this does not say. "Exile that token at end
/// of combat." is one delayed triggered ability (CR 603.7), of however
/// many tokens "that token" is; the engine has one for each token, and asks
/// their controller in which order they go on the stack.
fn the_end_of_combat_is_played_out(state: &mut GameState, registry: &CardRegistry, whose: u8) {
    the_step_ends(state, registry, Step::EndCombat);
    to_the_next_decision(state, registry);
    for _ in 0..4 {
        if state.awaiting_action.is_some() {
            puts_two_triggers_on_the_stack(state, registry, whose);
        } else if state.step == Step::EndCombat {
            each_player_passes(state, registry);
            to_the_next_decision(state, registry);
        }
    }
    assert!(state.step == Step::PostcombatMain);
}

/// Geist of Saint Traft or Kessig Cagebreakers attacks, the player `whose`
/// names controlling it and a Parallel Lives.
///
/// Its ability resolves and there are two Angels, or four Wolves, each
/// tapped and attacking: "if an effect tells you to create a token
/// 'tapped and attacking,' the additional tokens will also be tapped and
/// attacking." (2023-09-01). None is blocked, and each deals its damage to
/// the defending player beside the attacker's own. The end of combat step
/// is played out ([`the_end_of_combat_is_played_out`]) and the second main
/// phase begins: "If you create more than one Angel token (most likely due
/// to Doubling Season), both are exiled at end of combat." (Geist of Saint
/// Traft, 2020-08-07): both have ceased to exist (CR 111.7). The Wolves
/// are there still, tapped. Nothing else of the game has changed.
fn parallel_lives_and_an_attack((attack, whose): (Attack, u8)) {
    let (mut registry, mut state, card) = board(Box::new(ParallelLives));
    on_the_battlefield(&mut state, &registry, card, whose);
    let (attacker, power, n, size, colour, subtype, keywords): (Box<dyn CardBehavior>, i32, u64, (i32, i32), Color, &str, &[Keyword]) = match attack {
        Attack::AGeist => (Box::new(GeistOfSaintTraft), 2, 2, (4, 4), Color::White, "Angel", &[Keyword::Flying]),
        Attack::TheCagebreakers => (Box::new(KessigCagebreakers), 3, 4, (2, 2), Color::Green, "Wolf", &[]),
    };
    let attacker = registry.the_card(attacker);
    let attacker = on_the_battlefield(&mut state, &registry, attacker, whose);
    if attack == Attack::TheCagebreakers {
        in_the_graveyard(&mut state, &mut registry, A_CREATURE, whose);
        in_the_graveyard(&mut state, &mut registry, A_CREATURE, whose);
    }
    at_the_beginning_of_combat_of(&mut state, whose);
    let mut expected = everything(&state, &registry);
    let last = the_newest(&expected);

    is_declared_an_attacker(&mut state, &registry, &mut expected, attacker);
    its_trigger_waits(&state, &registry, attacker, &mut expected);
    its_trigger_resolves(&mut state, &registry, attacker, None);
    are_new_tokens(&state, &registry, &mut expected, (last, n, whose), size, colour, subtype, keywords);
    are_tapped_and_attacking(&state, &mut expected, last, n);
    nothing_has_triggered(&state, &registry, &expected);

    are_declared_blockers(&mut state, &registry, &mut expected, &[]);
    combat_damage_is_dealt(&mut state, &registry, &mut expected);
    expected.players[usize::from(1 - whose)].life -= power + size.0 * i32::try_from(n).expect("a few");
    nothing_has_triggered(&state, &registry, &expected);

    the_end_of_combat_is_played_out(&mut state, &registry, whose);
    expected.step = Step::PostcombatMain;
    if attack == Attack::AGeist {
        for k in 1..=n {
            let angel = ObjectId(last.0 + k);
            assert!(state.get_object(angel).is_none());
            expected.objects[usize::try_from(angel.0).expect("a small id")] = None;
        }
    }
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    parallel_lives_has_geist_of_saint_traft_attack_with_two_angels_exiled_at_end_of_combat: parallel_lives_and_an_attack((Attack::AGeist, 0));
    parallel_lives_of_the_second_player_has_geist_of_saint_traft_attack_with_two_angels: parallel_lives_and_an_attack((Attack::AGeist, 1));
    parallel_lives_has_kessig_cagebreakers_attack_with_four_wolves_for_two_creature_cards: parallel_lives_and_an_attack((Attack::TheCagebreakers, 0));
}

/// Gutter Grime, "Whenever a nontoken creature you control dies, put a
/// slime counter on this enchantment, then create a green Ooze creature
/// token with "This token's power and toughness are each equal to the
/// number of slime counters on Gutter Grime."", and a Parallel Lives under
/// the player `whose` names, two creatures of whose die one after the
/// other.
///
/// For each death there is one slime counter more, "twice that many of
/// those tokens" being of tokens and not of counters, and two Oozes. Each
/// has the ability: with one counter the two are 1/1, and with two the four
/// are 2/2. Nothing else of the game has changed.
fn parallel_lives_and_gutter_grime(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(ParallelLives));
    on_the_battlefield(&mut state, &registry, card, whose);
    let grimes = registry.the_card(Box::new(GutterGrime));
    let grime = on_the_battlefield(&mut state, &registry, grimes, whose);
    let dying = [a_creature_of(&mut state, &mut registry, A_CREATURE, whose), a_creature_of(&mut state, &mut registry, A_CREATURE, whose)];
    has_priority_in_a_main_phase_of(&mut state, &registry, PlayerId(whose), whose);
    let mut expected = everything(&state, &registry);
    let first = the_newest(&expected).0;

    for (deaths, creature) in [(1, dying[0]), (2, dying[1])] {
        dies(&mut state, &registry, &mut expected, creature);
        its_trigger_waits(&state, &registry, grime, &mut expected);
        its_trigger_resolves(&mut state, &registry, grime, None);
        expected.of(grime).counters += 1;
        assert!(state.get_counter_count(grime, CounterType::Slime) == deaths);
        let size = i32::try_from(deaths).expect("a few");
        let last = the_newest(&expected);
        are_new_tokens(&state, &registry, &mut expected, (last, 2, whose), (size, size), Color::Green, "Ooze", &[]);
        for k in 1..=2 * u64::from(deaths) {
            let ooze = expected.of(ObjectId(first + k));
            // Made as a 0/0: what it is is its ability's to say.
            (ooze.power, ooze.toughness) = (Some(0), Some(0));
            (ooze.power_now, ooze.toughness_now) = (Some(size), Some(size));
        }
        nothing_has_triggered(&state, &registry, &expected);
    }
    std::mem::forget((registry, state));
}

/// Stitcher's Apprentice, "{1}{U}, {T}: Create a 2/2 blue Homunculus
/// creature token, then sacrifice a creature.", and a Parallel Lives under
/// the player `whose` names, who activates it.
///
/// "Everything that is specified by the effect creating the original
/// token" is of the tokens, and the rest of the ability is done once: two
/// Homunculi are created, and then their controller is asked for one
/// creature to sacrifice, the Apprentice or either of the two, and
/// sacrifices one of those. The other is there still, and nothing else of
/// the game has changed.
fn parallel_lives_and_stitchers_apprentice(whose: u8) {
    let (mut registry, mut state, card) = board(Box::new(ParallelLives));
    let you = PlayerId(whose);
    on_the_battlefield(&mut state, &registry, card, whose);
    let apprentices = registry.the_card(Box::new(StitchersApprentice));
    let apprentice = on_the_battlefield(&mut state, &registry, apprentices, whose);
    has_priority_in_a_main_phase_of(&mut state, &registry, you, whose);
    let mut expected = everything(&state, &registry);

    is_tapped_for(&mut state, &registry, &mut expected, apprentice, ("Stitcher's Apprentice", 0), None);
    the_top_resolves(&mut state, &registry, &mut expected);
    are_new_tokens(&state, &registry, &mut expected, (apprentice, 2, whose), (2, 2), Color::Blue, "Homunculus", &[]);
    let (first, second) = (ObjectId(apprentice.0 + 1), ObjectId(apprentice.0 + 2));
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseTarget { options, optional, effect: PendingEffect::SacrificeCreature { .. }, .. } }) => {
            assert!(*player == you && *source == apprentice && !*optional && options.len() == 3);
            for id in [apprentice, first, second] {
                assert!(options.contains(&Target::Object(id)));
            }
        }
        _ => panic!("the engine asks which creature"),
    }
    expected.asked = true;
    assert!(the_same(&everything(&state, &registry), &expected));
    expected.asked = false;
    let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(Target::Object(second))) };
    play(&mut state, &registry, &answer);
    std::mem::forget(answer);
    to_the_next_decision(&mut state, &registry);
    expected.objects[usize::try_from(second.0).expect("a small id")] = None;
    expected.a_creature_died = true;
    nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

through_the_stack! {
    parallel_lives_has_gutter_grime_create_two_oozes_for_each_death_and_put_one_counter: parallel_lives_and_gutter_grime(0);
    parallel_lives_of_the_second_player_has_gutter_grime_create_two_oozes_for_each_death: parallel_lives_and_gutter_grime(1);
    parallel_lives_has_stitchers_apprentice_create_two_tokens_and_one_creature_sacrificed: parallel_lives_and_stitchers_apprentice(0);
}
