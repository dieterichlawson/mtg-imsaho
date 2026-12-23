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

use super::abilities::{comes_to_have_priority, has_priority_in_a_main_phase_of, is_activated, is_tapped_for, the_ability};
use super::dies::are_new_tokens;
use super::enters::{in_the_graveyard, its_trigger_is_aimed_over_the_stack, A_CREATURE};
use super::lords::{an_answer, is_answered_with};
use super::sacrifices::is_dealt_two;
use super::steps::{before_the_turn_of, nothing_has_triggered, on_the_battlefield, the_upkeep_begins};
use super::*;
use crate::actions::ResolvedChoice;
use crate::cards::isd::{
    bump_in_the_night::BumpInTheNight, burning_vengeance::BurningVengeance, charmbreaker_devils::CharmbreakerDevils, geistflame::Geistflame,
    grimoire_of_the_dead::GrimoireOfTheDead, moorland_haunt::MoorlandHaunt, naturalize::Naturalize, past_in_flames::PastInFlames,
    skaab_ruinator::SkaabRuinator, think_twice::ThinkTwice,
};
use crate::cards::{counterspell::Counterspell, divination::Divination, doom_blade::DoomBlade};
use crate::state::{AwaitingAction, ResolutionChoiceKind, StackEntry};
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
        Spell::AnInstant | Spell::AnInstantFlashedBack => registry.register(Box::new(ThinkTwice)),
        Spell::ASorcery | Spell::ASorceryFlashedBack => registry.register(Box::new(BumpInTheNight)),
        Spell::ACreature | Spell::ACreatureFromTheGraveyard => {
            for _ in 0..3 {
                in_the_graveyard(state, registry, A_CREATURE, by);
            }
            registry.register(Box::new(SkaabRuinator))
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
/// (608.3).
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
/// one, with `under` entries under it. Whether anything is asked is the
/// caller's to say.
fn its_trigger_is_on_top(state: &GameState, source: ObjectId, under: usize, target: Option<&Target>) {
    assert!(state.stack.len() == under + 1);
    match &state.stack[under] {
        StackEntry::Trigger(trigger) => {
            assert!(trigger.source.id == source);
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
    let card = registry.register(Box::new(GrimoireOfTheDead));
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
    their_creature: ObjectId,
    its_controllers_creature: ObjectId,
    their_planeswalker: ObjectId,
    its_controllers_planeswalker: ObjectId,
}

impl Bystanders {
    /// A 2/6 creature and a planeswalker of two loyalty of the player
    /// `whose` names; a 2/2 creature and a planeswalker of three loyalty
    /// of the other player's; and, no target of anything `whose`
    /// controls, a 2/2 creature with hexproof, an artifact, a land and a
    /// creature card in the graveyard of the other player's.
    fn of(state: &mut GameState, registry: &mut CardRegistry, whose: u8) -> Bystanders {
        let other = 1 - whose;
        let its_controllers_creature = a_permanent(state, registry, Permanent::Stout, (whose, whose));
        let its_controllers_planeswalker = a_permanent(state, registry, Permanent::Planeswalker, (whose, whose));
        state.get_object_mut(its_controllers_planeswalker).expect("just created").counters.insert(CounterType::Loyalty, 2);
        let their_creature = a_permanent(state, registry, Permanent::Creature, (other, other));
        let their_planeswalker = a_permanent(state, registry, Permanent::Planeswalker, (other, other));
        a_card_of(state, registry, A_HERMIT, other, Zone::Battlefield);
        a_permanent(state, registry, Permanent::Artifact, (other, other));
        a_permanent(state, registry, Permanent::Land, (other, other));
        in_the_graveyard(state, registry, A_CREATURE, other);
        Bystanders { their_creature, its_controllers_creature, their_planeswalker, its_controllers_planeswalker }
    }

    /// Each creature and each planeswalker the Vengeance's controller may
    /// aim it at.
    fn targets(&self) -> [ObjectId; 4] {
        [self.their_creature, self.its_controllers_creature, self.their_planeswalker, self.its_controllers_planeswalker]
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

/// Each player passes and the trigger of a Burning Vengeance on top of
/// the stack resolves: `expected` is changed to 2 damage dealt to
/// `target` ([`is_dealt_two`]), a planeswalker left with no loyalty in
/// its owner's graveyard (CR 704.5i).
fn burning_vengeance_burns(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, target: &Target) {
    all_pass(state, registry);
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
/// either player, either's creature and either's planeswalker, and not
/// the other player's creature with hexproof (702.11b), an artifact, a
/// land, the Vengeance itself, the spell or a card in a graveyard. It is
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
    burning_vengeance_burns(&mut state, &registry, &mut expected, &target);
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
        burning_vengeance_burns(&mut state, &registry, &mut expected, &target);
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
    let geistflame = registry.register(Box::new(Geistflame));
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
    burning_vengeance_burns(&mut state, &registry, &mut expected, &target);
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
        burning_vengeance_burns(&mut state, &registry, &mut expected, &you);
    }
    burning_vengeance_burns(&mut state, &registry, &mut expected, &them);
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
    let (flames, divination) = (registry.register(Box::new(PastInFlames)), registry.register(Box::new(Divination)));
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
    burning_vengeance_burns(&mut state, &registry, &mut expected, &them);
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
    let haunt = registry.register(Box::new(MoorlandHaunt));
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
