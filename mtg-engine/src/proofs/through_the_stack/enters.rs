//! What happens as a permanent enters, by hand: the lines of the cards
//! that say "When this creature enters, ..." or "This creature enters
//! ...". Each card is cast from a hand for the cost the Oracle prints
//! (`oracle::cost`) and held to the frame the Oracle prints
//! (`oracle::printed`); `scripts/kani/claims.tsv` has each row against
//! the lines it is of. The rows of these cards not being cast, a mana
//! short or at another time, are written from the same frames
//! (`printed.rs`).

use super::rules::{attacks_with, blocks_with, is_attacking, is_blocking, the_step_ends};
use super::*;
use crate::actions::ResolvedChoice;
use crate::state::{AwaitingAction, PendingEffect, ResolutionChoiceKind, StackEntry, TemporaryEffect};

/// A 2/6 creature card with flying that prints nothing else.
const A_STOUT_FLIER: Plain = Plain { name: "Plain Stout Flier", toughness: Some(6), keywords: &[Keyword::Flying], ..A_CREATURE_CARD };

/// The first main phase of the player `by` names, priority theirs and
/// the stack empty.
fn in_the_main_phase_of(state: &mut GameState, by: u8) {
    state.active_player = PlayerId(by);
    state.step = Step::PrecombatMain;
    state.priority_player = Some(PlayerId(by));
}

/// A creature of the player `whose` names dies before anything is cast:
/// a plain 2/2 with two damage marked on it, which the engine puts into
/// its owner's graveyard when it next checks the state of the game (CR
/// 704.5g), and with that it has a creature having died this turn
/// (700.4). The death is the engine's doing, not the row's.
fn a_creature_dies(state: &mut GameState, registry: &mut CardRegistry, whose: u8) -> ObjectId {
    let id = a_permanent(state, registry, Permanent::Creature, (whose, whose));
    state.get_object_mut(id).expect("just created").damage_marked = 2;
    assert!(!state.creature_died_this_turn);
    to_the_next_decision(state, registry);
    assert!(state.get_object(id).expect("still an object").zone == Zone::Graveyard && state.creature_died_this_turn);
    id
}

/// The card in the hand of the player `by` names, with the mana of the
/// cost the Oracle prints for `name` in their pool.
fn holds_to_cast(state: &mut GameState, registry: &CardRegistry, card: CardId, name: &str, by: u8) -> ObjectId {
    let spell = state.create_card(card, PlayerId(by), Zone::Hand, registry);
    mana_for_symbols(state, PlayerId(by), oracle::cost(name));
    spell
}

/// `spell` is cast with no target by the player with priority and each
/// player passes: it resolves (CR 608.3), and the game comes to its next
/// decision.
fn is_cast_and_resolves(state: &mut GameState, registry: &CardRegistry, spell: ObjectId) {
    let caster = state.priority_player.expect("someone has priority");
    casts(state, registry, spell, Vec::new());
    play(state, registry, &Action::PassPriority);
    assert!(state.priority_player == Some(PlayerId(1 - caster.0)) && state.stack.len() == 1);
    play(state, registry, &Action::PassPriority);
    to_the_next_decision(state, registry);
}

/// The engine asks the controller of `source` for the target of its
/// trigger as the trigger is put on the stack (CR 603.3d), offering each
/// of `options` and nothing else, the trigger not yet there; they answer
/// `target`.
fn its_trigger_is_aimed(state: &mut GameState, registry: &CardRegistry, source: ObjectId, options: &[ObjectId], target: ObjectId) {
    let controller = state.get_object(source).expect("still an object").controller;
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, source: asked_of, choice: ResolutionChoiceKind::ChooseTarget { options: offered, optional, effect, .. } }) => {
            assert!(*player == controller && *asked_of == source && !*optional);
            assert!(matches!(effect, PendingEffect::AttachTargetToPendingTrigger));
            assert!(offered.len() == options.len());
            for option in options {
                assert!(offered.contains(&Target::Object(*option)));
            }
        }
        _ => panic!("the engine asks for the target of the trigger"),
    }
    assert!(state.stack.is_empty());
    let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(Target::Object(target))) };
    play(state, registry, &answer);
    std::mem::forget(answer);
    to_the_next_decision(state, registry);
}

/// The trigger of `source` is on the stack and nothing else is, aimed at
/// `target` if it has one; nothing is asked, and priority is the active
/// player's (CR 603.3b, 117.3b).
fn its_trigger_is_on_the_stack(state: &GameState, source: ObjectId, target: Option<ObjectId>) {
    assert!(state.awaiting_action.is_none() && state.stack.len() == 1 && state.priority_player == Some(state.active_player));
    match &state.stack[0] {
        StackEntry::Trigger(trigger) => {
            assert!(trigger.source.id == source);
            match target {
                Some(target) => assert!(trigger.source.chosen_targets.len() == 1 && trigger.source.chosen_targets[0] == Target::Object(target)),
                None => assert!(trigger.source.chosen_targets.is_empty()),
            }
        }
        _ => panic!("a trigger is on the stack"),
    }
}

/// Each player passes and the trigger of `source` resolves. Where its
/// text says "you may", the engine then asks its controller whether,
/// naming the one target and nothing else, and is answered `may.1`.
/// After, the stack is empty, nothing is asked and priority is the
/// active player's.
fn its_trigger_resolves(state: &mut GameState, registry: &CardRegistry, source: ObjectId, may: Option<(ObjectId, bool)>) {
    let (active, controller) = (state.active_player, state.get_object(source).expect("still an object").controller);
    play(state, registry, &Action::PassPriority);
    assert!(state.priority_player == Some(PlayerId(1 - active.0)) && state.stack.len() == 1);
    play(state, registry, &Action::PassPriority);
    to_the_next_decision(state, registry);
    assert!(state.stack.is_empty());
    if let Some((target, yes)) = may {
        match &state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, source: asked_of, choice: ResolutionChoiceKind::ChooseTarget { options, optional, .. } }) => {
                assert!(*player == controller && *asked_of == source && *optional);
                assert!(options.len() == 1 && options[0] == Target::Object(target));
            }
            _ => panic!("the engine asks whether"),
        }
        let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(yes.then_some(Target::Object(target))) };
        play(state, registry, &answer);
        std::mem::forget(answer);
        to_the_next_decision(state, registry);
    }
    assert!(state.awaiting_action.is_none() && state.stack.is_empty() && state.priority_player == Some(active));
}

/// What a trigger with one target does to it.
#[derive(Clone, Copy, PartialEq)]
enum Does {
    /// "target creature can't block this turn."
    KeepsFromBlocking,
    /// "you may exile another target creature."
    MayExile,
    /// "you may have it deal N damage to target creature with flying."
    MayDeal(u32),
    /// "you may destroy target Vampire, Werewolf, or Zombie."
    MayDestroy,
    /// "target creature gets +A/+B until end of turn."
    Gives(i32, i32),
}

/// A row of [`aims`].
#[derive(Clone, Copy)]
struct Aim {
    by: u8,
    /// For a card whose trigger asks whether a creature died this turn
    /// (morbid), whether one has; `None` for a card that does not ask.
    died: Option<bool>,
    /// Each creature beside the card: its card, whether it is the
    /// caster's (`YOURS`) or the other player's, and whether the text
    /// lets the trigger target it.
    beside: &'static [(Plain, bool, bool)],
    /// Whether the text lets the trigger target the card itself.
    itself: bool,
    /// What it is aimed at: that one of `beside`, or the card itself.
    at: Option<usize>,
    /// The answer where the text says "you may".
    yes: bool,
}
const YOURS: bool = true;
const THEIRS: bool = false;
const A_TARGET: bool = true;
const NO_TARGET: bool = false;

/// A creature card with "When this creature enters, ..." and one
/// target, cast by the player `by` names for the Oracle's cost in their
/// main phase, each player passing.
///
/// It resolves and is on the battlefield under its caster as the Oracle
/// prints it (CR 608.3), and its ability has triggered (603.6a) unless
/// its text asks for a creature to have died this turn and none has
/// (603.4). The trigger is put on the stack the next time a player
/// would receive priority, and its controller chooses its target then
/// (603.3b, 603.3d): the engine asks them, offering each permanent the
/// row says the text allows and no other; where only one is allowed it
/// is the target unasked, and where none is the trigger is not put on
/// the stack and nothing more happens. With the trigger on the stack
/// nothing has yet been done to anything.
///
/// Each player passes and it resolves. Where the text says "you may",
/// its controller is asked whether, and a no leaves everything as it
/// was. Otherwise what `does` says is done to the target and to nothing
/// else: the whole game after is the game before with the card on the
/// battlefield, its mana spent, and that.
fn aims((card, name, does, aim): (Box<dyn CardBehavior>, &'static str, Does, Aim)) {
    let (mut registry, mut state, card) = board(card);
    let (caster, other) = (PlayerId(aim.by), 1 - aim.by);
    let printed = oracle::printed(name);
    assert!(aim.beside.len() <= 4);
    let (mut there, mut opposing) = ([None; 4], 0);
    for (i, (plain, yours, _)) in aim.beside.iter().enumerate() {
        there[i] = Some(a_card_of(&mut state, &mut registry, *plain, if *yours { aim.by } else { other }, Zone::Battlefield));
        opposing += i32::from(!*yours);
    }
    in_the_main_phase_of(&mut state, aim.by);
    if aim.died == Some(true) {
        a_creature_dies(&mut state, &mut registry, other);
    }
    let spell = holds_to_cast(&mut state, &registry, card, name, aim.by);
    let mut expected = everything(&state, &registry);

    is_cast_and_resolves(&mut state, &registry, spell);

    is_there_as_printed(&state, &registry, spell, printed, caster);
    *expected.of(spell) = printed.on_the_battlefield(*expected.of(spell), opposing);
    expected.players[usize::from(aim.by)].mana = 0;
    let (mut options, mut n) = ([spell; 5], 0);
    for (i, (_, _, allowed)) in aim.beside.iter().enumerate() {
        if *allowed {
            options[n] = there[i].expect("made");
            n += 1;
        }
    }
    if aim.itself {
        n += 1;
    }
    if aim.died == Some(false) || n == 0 {
        assert!(state.awaiting_action.is_none() && state.stack.is_empty() && state.priority_player == Some(caster));
        assert!(the_same(&everything(&state, &registry), &expected));
        std::mem::forget((registry, state));
        return;
    }
    let target = aim.at.map_or(spell, |i| there[i].expect("made"));
    assert!(options[..n].contains(&target));
    if n > 1 {
        expected.asked = true;
        assert!(the_same(&everything(&state, &registry), &expected));
        expected.asked = false;
        its_trigger_is_aimed(&mut state, &registry, spell, &options[..n], target);
    }
    its_trigger_is_on_the_stack(&state, spell, Some(target));
    expected.stack = 1;
    assert!(the_same(&everything(&state, &registry), &expected));
    expected.stack = 0;

    let may = matches!(does, Does::MayExile | Does::MayDeal(_) | Does::MayDestroy);
    its_trigger_resolves(&mut state, &registry, spell, may.then_some((target, aim.yes)));

    if !may || aim.yes {
        let owner = expected.of(target).owner.0;
        match does {
            Does::KeepsFromBlocking => {
                expected.effects_until_end_of_turn += 1;
                assert!(state.until_end_of_turn.len() == 1);
                assert!(matches!(&state.until_end_of_turn[0], TemporaryEffect::CantBlock { target: kept } if *kept == target));
            }
            Does::MayExile => expected.goes_to(target, Zone::Exile),
            Does::MayDeal(amount) => {
                let seen = expected.of(target);
                seen.damage += amount;
                assert!(seen.toughness_now.is_some_and(|t| i64::from(seen.damage) < i64::from(t)));
            }
            Does::MayDestroy => {
                expected.is_buried(target, owner);
                expected.a_creature_died = true;
            }
            Does::Gives(power, toughness) => {
                let seen = expected.of(target);
                seen.power_now = seen.power_now.map(|p| p + power);
                seen.toughness_now = seen.toughness_now.map(|t| t + toughness);
                assert!(seen.toughness_now.is_some_and(|t| t > 0));
                expected.effects_until_end_of_turn += 1;
            }
        }
    }
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

const A_CREATURE: Plain = A_CREATURE_CARD;

use crate::cards::isd::{
    armored_skaab::ArmoredSkaab, crossway_vampire::CrosswayVampire, diregraf_ghoul::DiregrafGhoul, festerhide_boar::FesterhideBoar,
    fiend_hunter::FiendHunter, geistcatchers_rig::GeistcatchersRig, ghoulraiser::Ghoulraiser, hollowhenge_scavenger::HollowhengeScavenger,
    morkrut_banshee::MorkrutBanshee, slayer_of_the_wicked::SlayerOfTheWicked, somberwald_spider::SomberwaldSpider,
    unbreathing_horde::UnbreathingHorde, village_bell_ringer::VillageBellRinger, woodland_sleuth::WoodlandSleuth,
};

// Crossway Vampire: "When this creature enters, target creature can't
// block this turn." Any creature is a target, itself among them.
through_the_stack! {
    crossway_vampire_cast_by_the_first_player_keeps_the_other_players_creature_from_blocking: aims((Box::new(CrosswayVampire), "Crossway Vampire", Does::KeepsFromBlocking,
        Aim { by: 0, died: None, beside: &[(A_CREATURE, YOURS, A_TARGET), (A_CREATURE, THEIRS, A_TARGET)], itself: true, at: Some(1), yes: true }));
    crossway_vampire_cast_by_the_second_player_keeps_the_other_players_creature_from_blocking: aims((Box::new(CrosswayVampire), "Crossway Vampire", Does::KeepsFromBlocking,
        Aim { by: 1, died: None, beside: &[(A_CREATURE, THEIRS, A_TARGET), (A_STOUT_FLIER, YOURS, A_TARGET)], itself: true, at: Some(0), yes: true }));
    crossway_vampire_keeps_its_controllers_own_creature_from_blocking: aims((Box::new(CrosswayVampire), "Crossway Vampire", Does::KeepsFromBlocking,
        Aim { by: 0, died: None, beside: &[(A_CREATURE, YOURS, A_TARGET), (A_CREATURE, THEIRS, A_TARGET)], itself: true, at: Some(0), yes: true }));
    crossway_vampire_alone_keeps_itself_from_blocking: aims((Box::new(CrosswayVampire), "Crossway Vampire", Does::KeepsFromBlocking,
        Aim { by: 0, died: None, beside: &[], itself: true, at: None, yes: true }));
}

/// Crossway Vampire cast by the first player with a creature of theirs
/// that can attack and two of the other player's, its trigger aimed at
/// the first of those two and resolved; the first player then attacks
/// with their creature, and the other player declares `blocker` of the
/// two as blocking it. The one the trigger was aimed at does not block
/// (CR 509.1a: it "can't block this turn"), and the attacker is
/// unblocked; the other one blocks it.
fn crossway_vampire_and_a_block(the_one_aimed_at: bool) {
    let (mut registry, mut state, card) = board(Box::new(CrosswayVampire));
    let attacker = a_permanent(&mut state, &mut registry, Permanent::Creature, (0, 0));
    let aimed_at = a_permanent(&mut state, &mut registry, Permanent::Creature, (1, 1));
    let free = a_permanent(&mut state, &mut registry, Permanent::Creature, (1, 1));
    for id in [attacker, aimed_at, free] {
        state.get_object_mut(id).expect("just created").summoning_sick = false;
    }
    in_the_main_phase_of(&mut state, 0);
    let spell = holds_to_cast(&mut state, &registry, card, "Crossway Vampire", 0);

    is_cast_and_resolves(&mut state, &registry, spell);
    its_trigger_is_aimed(&mut state, &registry, spell, &[attacker, aimed_at, free, spell], aimed_at);
    its_trigger_is_on_the_stack(&state, spell, Some(aimed_at));
    its_trigger_resolves(&mut state, &registry, spell, None);
    the_step_ends(&mut state, &registry, Step::BeginCombat);
    the_step_ends(&mut state, &registry, Step::DeclareAttackers);
    attacks_with(&mut state, &registry, &[attacker]);
    assert!(is_attacking(&state, attacker));
    the_step_ends(&mut state, &registry, Step::DeclareBlockers);
    let blocker = if the_one_aimed_at { aimed_at } else { free };
    blocks_with(&mut state, &registry, &[(blocker, attacker)]);

    assert!(is_blocking(&state, blocker, attacker) == !the_one_aimed_at);
    assert!(!is_blocking(&state, if the_one_aimed_at { free } else { aimed_at }, attacker));
    std::mem::forget((registry, state));
}

through_the_stack! {
    crossway_vampire_the_creature_it_was_aimed_at_does_not_block: crossway_vampire_and_a_block(true);
    crossway_vampire_a_creature_it_was_not_aimed_at_blocks: crossway_vampire_and_a_block(false);
}

// Fiend Hunter: "When this creature enters, you may exile another
// target creature." Any creature but itself is a target.
through_the_stack! {
    fiend_hunter_cast_by_the_first_player_exiles_the_other_players_creature: aims((Box::new(FiendHunter), "Fiend Hunter", Does::MayExile,
        Aim { by: 0, died: None, beside: &[(A_CREATURE, YOURS, A_TARGET), (A_CREATURE, THEIRS, A_TARGET)], itself: false, at: Some(1), yes: true }));
    fiend_hunter_cast_by_the_second_player_exiles_the_other_players_creature: aims((Box::new(FiendHunter), "Fiend Hunter", Does::MayExile,
        Aim { by: 1, died: None, beside: &[(A_CREATURE, THEIRS, A_TARGET), (A_STOUT_FLIER, YOURS, A_TARGET)], itself: false, at: Some(0), yes: true }));
    fiend_hunter_exiles_its_controllers_own_creature: aims((Box::new(FiendHunter), "Fiend Hunter", Does::MayExile,
        Aim { by: 0, died: None, beside: &[(A_CREATURE, YOURS, A_TARGET), (A_CREATURE, THEIRS, A_TARGET)], itself: false, at: Some(0), yes: true }));
    fiend_hunter_exiles_the_one_other_creature_unasked_for_a_target: aims((Box::new(FiendHunter), "Fiend Hunter", Does::MayExile,
        Aim { by: 0, died: None, beside: &[(A_CREATURE, THEIRS, A_TARGET)], itself: false, at: Some(0), yes: true }));
    fiend_hunter_may_exile_nothing: aims((Box::new(FiendHunter), "Fiend Hunter", Does::MayExile,
        Aim { by: 0, died: None, beside: &[(A_CREATURE, YOURS, A_TARGET), (A_CREATURE, THEIRS, A_TARGET)], itself: false, at: Some(1), yes: false }));
    fiend_hunter_alone_has_no_trigger_on_the_stack: aims((Box::new(FiendHunter), "Fiend Hunter", Does::MayExile,
        Aim { by: 0, died: None, beside: &[], itself: false, at: None, yes: true }));
}

// Geistcatcher's Rig: "When this creature enters, you may have it deal
// 4 damage to target creature with flying."
through_the_stack! {
    geistcatchers_rig_cast_by_the_first_player_deals_four_damage_to_the_other_players_flier: aims((Box::new(GeistcatchersRig), "Geistcatcher's Rig", Does::MayDeal(4),
        Aim { by: 0, died: None, beside: &[(A_STOUT_FLIER, YOURS, A_TARGET), (A_STOUT_FLIER, THEIRS, A_TARGET), (A_CREATURE, THEIRS, NO_TARGET)], itself: false, at: Some(1), yes: true }));
    geistcatchers_rig_cast_by_the_second_player_deals_four_damage_to_the_other_players_flier: aims((Box::new(GeistcatchersRig), "Geistcatcher's Rig", Does::MayDeal(4),
        Aim { by: 1, died: None, beside: &[(A_STOUT_FLIER, THEIRS, A_TARGET), (A_CREATURE, YOURS, NO_TARGET)], itself: false, at: Some(0), yes: true }));
    geistcatchers_rig_deals_four_damage_to_its_controllers_own_flier: aims((Box::new(GeistcatchersRig), "Geistcatcher's Rig", Does::MayDeal(4),
        Aim { by: 0, died: None, beside: &[(A_STOUT_FLIER, YOURS, A_TARGET), (A_STOUT_FLIER, THEIRS, A_TARGET)], itself: false, at: Some(0), yes: true }));
    geistcatchers_rig_may_deal_no_damage: aims((Box::new(GeistcatchersRig), "Geistcatcher's Rig", Does::MayDeal(4),
        Aim { by: 0, died: None, beside: &[(A_STOUT_FLIER, THEIRS, A_TARGET), (A_CREATURE, THEIRS, NO_TARGET)], itself: false, at: Some(0), yes: false }));
    geistcatchers_rig_with_no_flier_has_no_trigger_on_the_stack: aims((Box::new(GeistcatchersRig), "Geistcatcher's Rig", Does::MayDeal(4),
        Aim { by: 0, died: None, beside: &[(A_CREATURE, YOURS, NO_TARGET), (A_CREATURE, THEIRS, NO_TARGET)], itself: false, at: None, yes: true }));
}

const A_VAMPIRE: Plain = Plain { name: "Plain Vampire", subtypes: &["Vampire"], ..A_CREATURE_CARD };
const A_WEREWOLF: Plain = Plain { name: "Plain Werewolf", subtypes: &["Werewolf"], ..A_CREATURE_CARD };
const A_ZOMBIE: Plain = Plain { name: "Plain Zombie", subtypes: &["Zombie"], ..A_CREATURE_CARD };
const A_HUMAN: Plain = Plain { name: "Plain Human", subtypes: &["Human"], ..A_CREATURE_CARD };
const A_STOUT_CREATURE: Plain = Plain { name: "Plain Wall", toughness: Some(6), ..A_CREATURE_CARD };

// Slayer of the Wicked: "When this creature enters, you may destroy
// target Vampire, Werewolf, or Zombie."
through_the_stack! {
    slayer_of_the_wicked_cast_by_the_first_player_destroys_the_other_players_vampire: aims((Box::new(SlayerOfTheWicked), "Slayer of the Wicked", Does::MayDestroy,
        Aim { by: 0, died: None, beside: &[(A_VAMPIRE, THEIRS, A_TARGET), (A_WEREWOLF, THEIRS, A_TARGET), (A_HUMAN, THEIRS, NO_TARGET), (A_ZOMBIE, YOURS, A_TARGET)], itself: false, at: Some(0), yes: true }));
    slayer_of_the_wicked_cast_by_the_second_player_destroys_the_other_players_werewolf: aims((Box::new(SlayerOfTheWicked), "Slayer of the Wicked", Does::MayDestroy,
        Aim { by: 1, died: None, beside: &[(A_VAMPIRE, THEIRS, A_TARGET), (A_WEREWOLF, THEIRS, A_TARGET), (A_CREATURE, THEIRS, NO_TARGET)], itself: false, at: Some(1), yes: true }));
    slayer_of_the_wicked_destroys_its_controllers_own_zombie: aims((Box::new(SlayerOfTheWicked), "Slayer of the Wicked", Does::MayDestroy,
        Aim { by: 0, died: None, beside: &[(A_VAMPIRE, THEIRS, A_TARGET), (A_ZOMBIE, YOURS, A_TARGET), (A_HUMAN, YOURS, NO_TARGET)], itself: false, at: Some(1), yes: true }));
    slayer_of_the_wicked_may_destroy_nothing: aims((Box::new(SlayerOfTheWicked), "Slayer of the Wicked", Does::MayDestroy,
        Aim { by: 0, died: None, beside: &[(A_ZOMBIE, THEIRS, A_TARGET), (A_HUMAN, THEIRS, NO_TARGET)], itself: false, at: Some(0), yes: false }));
    slayer_of_the_wicked_with_none_of_the_three_has_no_trigger_on_the_stack: aims((Box::new(SlayerOfTheWicked), "Slayer of the Wicked", Does::MayDestroy,
        Aim { by: 0, died: None, beside: &[(A_HUMAN, THEIRS, NO_TARGET), (A_CREATURE, YOURS, NO_TARGET)], itself: false, at: None, yes: true }));
}

// Morkrut Banshee: "Morbid — When this creature enters, if a creature
// died this turn, target creature gets -4/-4 until end of turn."
through_the_stack! {
    morkrut_banshee_cast_by_the_first_player_after_a_death_takes_four_and_four_from_the_other_players_creature: aims((Box::new(MorkrutBanshee), "Morkrut Banshee", Does::Gives(-4, -4),
        Aim { by: 0, died: Some(true), beside: &[(A_STOUT_CREATURE, THEIRS, A_TARGET), (A_STOUT_CREATURE, YOURS, A_TARGET)], itself: true, at: Some(0), yes: true }));
    morkrut_banshee_cast_by_the_second_player_after_a_death_takes_four_and_four_from_the_other_players_creature: aims((Box::new(MorkrutBanshee), "Morkrut Banshee", Does::Gives(-4, -4),
        Aim { by: 1, died: Some(true), beside: &[(A_STOUT_CREATURE, THEIRS, A_TARGET)], itself: true, at: Some(0), yes: true }));
    morkrut_banshee_after_a_death_takes_four_and_four_from_its_controllers_own_creature: aims((Box::new(MorkrutBanshee), "Morkrut Banshee", Does::Gives(-4, -4),
        Aim { by: 0, died: Some(true), beside: &[(A_STOUT_CREATURE, THEIRS, A_TARGET), (A_STOUT_CREATURE, YOURS, A_TARGET)], itself: true, at: Some(1), yes: true }));
    morkrut_banshee_with_no_death_this_turn_does_not_trigger: aims((Box::new(MorkrutBanshee), "Morkrut Banshee", Does::Gives(-4, -4),
        Aim { by: 0, died: Some(false), beside: &[(A_STOUT_CREATURE, THEIRS, A_TARGET), (A_STOUT_CREATURE, YOURS, A_TARGET)], itself: true, at: Some(0), yes: true }));
}

/// How a row of [`enters`] has the card arrive.
#[derive(Clone, Copy, PartialEq)]
enum Arrives {
    /// With nothing of note on the board.
    Plainly,
    /// After a creature of the other player's has died this turn.
    AfterADeath,
}

/// Armored Skaab, "When this creature enters, mill four cards.", cast by
/// the player `by` names with `cards` cards in their library and two in
/// the other player's. It is on the battlefield as printed with its
/// trigger on the stack, nothing yet milled; the trigger resolved, the
/// top four cards of its controller's library, or all of it if it has
/// fewer, are in their graveyard, top first (CR 701.17a), and a player
/// who has milled their whole library has drawn from none and has not
/// lost (704.5b). The other player's library is as it was, and nothing
/// else of the game has changed.
fn armored_skaab((cards, by): (usize, u8)) {
    let (mut registry, mut state, card) = board(Box::new(ArmoredSkaab));
    let printed = oracle::printed("Armored Skaab");
    a_library(&mut state, &mut registry, by, cards.min(4));
    a_library(&mut state, &mut registry, by, cards.saturating_sub(4));
    a_library(&mut state, &mut registry, 1 - by, 2);
    in_the_main_phase_of(&mut state, by);
    let spell = holds_to_cast(&mut state, &registry, card, "Armored Skaab", by);
    let mut expected = everything(&state, &registry);

    is_cast_and_resolves(&mut state, &registry, spell);

    is_there_as_printed(&state, &registry, spell, printed, PlayerId(by));
    its_trigger_is_on_the_stack(&state, spell, None);
    *expected.of(spell) = printed.on_the_battlefield(*expected.of(spell), 0);
    expected.players[usize::from(by)].mana = 0;
    expected.stack = 1;
    assert!(the_same(&everything(&state, &registry), &expected));

    its_trigger_resolves(&mut state, &registry, spell, None);

    expected.stack = 0;
    for _ in 0..cards.min(4) {
        expected.takes_the_top_card(by, Zone::Graveyard);
    }
    assert!(the_same(&everything(&state, &registry), &expected));
    let player = &state.players[usize::from(by)];
    assert!(player.library_order.len() == cards - cards.min(4) && !player.has_drawn_from_empty && !player.lost);
    std::mem::forget((registry, state));
}

through_the_stack! {
    armored_skaab_cast_by_the_first_player_mills_four_cards_of_five: armored_skaab((5, 0));
    armored_skaab_cast_by_the_second_player_mills_four_cards_of_five: armored_skaab((5, 1));
    armored_skaab_mills_a_library_of_two_and_its_controller_has_not_lost: armored_skaab((2, 0));
}

/// Hollowhenge Scavenger, "Morbid — When this creature enters, if a
/// creature died this turn, you gain 5 life.", cast by the player `by`
/// names. With a creature having died this turn it is on the
/// battlefield as printed with its trigger on the stack, no life yet
/// gained; resolved, its controller has gained 5 life and the other
/// player none. With none having died the ability does not trigger (CR
/// 603.4): nothing is put on the stack and no life is gained. Nothing
/// else of the game has changed.
fn hollowhenge_scavenger((how, by): (Arrives, u8)) {
    let (mut registry, mut state, card) = board(Box::new(HollowhengeScavenger));
    let printed = oracle::printed("Hollowhenge Scavenger");
    in_the_main_phase_of(&mut state, by);
    if how == Arrives::AfterADeath {
        a_creature_dies(&mut state, &mut registry, 1 - by);
    }
    let spell = holds_to_cast(&mut state, &registry, card, "Hollowhenge Scavenger", by);
    let mut expected = everything(&state, &registry);

    is_cast_and_resolves(&mut state, &registry, spell);

    is_there_as_printed(&state, &registry, spell, printed, PlayerId(by));
    *expected.of(spell) = printed.on_the_battlefield(*expected.of(spell), 0);
    expected.players[usize::from(by)].mana = 0;
    if how == Arrives::AfterADeath {
        its_trigger_is_on_the_stack(&state, spell, None);
        expected.stack = 1;
        assert!(the_same(&everything(&state, &registry), &expected));
        its_trigger_resolves(&mut state, &registry, spell, None);
        expected.stack = 0;
        expected.players[usize::from(by)].life += 5;
    }
    assert!(state.stack.is_empty() && state.awaiting_action.is_none() && state.priority_player == Some(PlayerId(by)));
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    hollowhenge_scavenger_cast_by_the_first_player_after_a_death_gains_them_five_life: hollowhenge_scavenger((Arrives::AfterADeath, 0));
    hollowhenge_scavenger_cast_by_the_second_player_after_a_death_gains_them_five_life: hollowhenge_scavenger((Arrives::AfterADeath, 1));
    hollowhenge_scavenger_with_no_death_this_turn_does_not_trigger: hollowhenge_scavenger((Arrives::Plainly, 0));
}

/// A creature card that "enters tapped" or "enters with two +1/+1
/// counters on it if a creature died this turn", cast by the player
/// `by` names and resolved. Nothing triggers: it is on the battlefield
/// with the stack empty, having entered that way (CR 614.1c, 614.12),
/// tapped if `tapped` and with `counters` +1/+1 counters, its power and
/// toughness the Oracle's and one more each for each counter (122.1a),
/// and everything else about it as the Oracle prints it. Nothing else
/// of the game has changed.
fn enters((card, name, how, by, tapped, counters): (Box<dyn CardBehavior>, &'static str, Arrives, u8, bool, u32)) {
    let (mut registry, mut state, card) = board(card);
    let printed = oracle::printed(name);
    let theirs = a_permanent(&mut state, &mut registry, Permanent::Creature, (1 - by, 1 - by));
    in_the_main_phase_of(&mut state, by);
    if how == Arrives::AfterADeath {
        a_creature_dies(&mut state, &mut registry, 1 - by);
    }
    let spell = holds_to_cast(&mut state, &registry, card, name, by);
    let mut expected = everything(&state, &registry);

    is_cast_and_resolves(&mut state, &registry, spell);

    assert!(state.stack.is_empty() && state.awaiting_action.is_none() && state.priority_player == Some(PlayerId(by)));
    let o = state.get_object(spell).expect("still an object");
    assert!(o.zone == Zone::Battlefield && o.controller == PlayerId(by) && o.tapped == tapped);
    assert!(o.counters.get(&crate::types::CounterType::PlusOnePlusOne).copied().unwrap_or(0) == counters);
    assert!(o.counters.len() == usize::from(counters > 0));
    let up = i32::try_from(counters).expect("a few counters");
    let with_them = Printed { power: printed.power.map(|p| p + up), toughness: printed.toughness.map(|t| t + up), ..printed };
    for t in [CardType::Land, CardType::Creature, CardType::Instant, CardType::Sorcery, CardType::Enchantment, CardType::Artifact, CardType::Planeswalker] {
        assert!(state.has_card_type(spell, t, &registry) == printed.types.contains(&t));
    }
    for k in Keyword::ALL {
        assert!(state.has_keyword(spell, k, &registry) == printed.keywords.contains(&k));
    }
    let subtypes = state.subtypes_of(spell, &registry);
    assert!(subtypes.len() == printed.subtypes.len());
    for subtype in printed.subtypes {
        assert!(subtypes.iter().any(|s| s == subtype));
    }
    std::mem::forget(subtypes);
    *expected.of(spell) = Seen { tapped, counters, power: printed.power, toughness: printed.toughness, ..with_them.on_the_battlefield(*expected.of(spell), 1) };
    expected.players[usize::from(by)].mana = 0;
    assert!(the_same(&everything(&state, &registry), &expected));
    assert!(state.get_object(theirs).expect("still an object").zone == Zone::Battlefield);
    std::mem::forget((registry, state));
}

// Diregraf Ghoul: "This creature enters tapped."
// Festerhide Boar and Somberwald Spider: "Morbid — This creature enters
// with two +1/+1 counters on it if a creature died this turn."
through_the_stack! {
    diregraf_ghoul_cast_by_the_first_player_enters_tapped: enters((Box::new(DiregrafGhoul), "Diregraf Ghoul", Arrives::Plainly, 0, true, 0));
    diregraf_ghoul_cast_by_the_second_player_enters_tapped: enters((Box::new(DiregrafGhoul), "Diregraf Ghoul", Arrives::Plainly, 1, true, 0));
    festerhide_boar_cast_by_the_first_player_after_a_death_enters_with_two_counters: enters((Box::new(FesterhideBoar), "Festerhide Boar", Arrives::AfterADeath, 0, false, 2));
    festerhide_boar_cast_by_the_second_player_after_a_death_enters_with_two_counters: enters((Box::new(FesterhideBoar), "Festerhide Boar", Arrives::AfterADeath, 1, false, 2));
    festerhide_boar_with_no_death_this_turn_enters_with_no_counter: enters((Box::new(FesterhideBoar), "Festerhide Boar", Arrives::Plainly, 0, false, 0));
    somberwald_spider_cast_by_the_first_player_after_a_death_enters_with_two_counters: enters((Box::new(SomberwaldSpider), "Somberwald Spider", Arrives::AfterADeath, 0, false, 2));
    somberwald_spider_cast_by_the_second_player_after_a_death_enters_with_two_counters: enters((Box::new(SomberwaldSpider), "Somberwald Spider", Arrives::AfterADeath, 1, false, 2));
    somberwald_spider_with_no_death_this_turn_enters_with_no_counter: enters((Box::new(SomberwaldSpider), "Somberwald Spider", Arrives::Plainly, 0, false, 0));
}

/// A plain card put into the graveyard of the player `whose` names, the
/// newest there.
fn in_the_graveyard(state: &mut GameState, registry: &mut CardRegistry, card: Plain, whose: u8) -> ObjectId {
    let id = a_card_of(state, registry, card, whose, Zone::Graveyard);
    if whose == 0 {
        state.players[0].graveyard_order.push(id);
    } else {
        state.players[1].graveyard_order.push(id);
    }
    id
}

/// Unbreathing Horde, "This creature enters with a +1/+1 counter on it
/// for each other Zombie you control and each Zombie card in your
/// graveyard.", cast by the player `by` names with `zombies.0` Zombies
/// of theirs on the battlefield and `zombies.1` Zombie cards in their
/// graveyard, and besides them what the line does not count: a creature
/// of theirs and a creature card in their graveyard that are no Zombies,
/// and a Zombie on the battlefield and a Zombie card in the graveyard of
/// the other player. It enters with a counter for each of the first two
/// and no other (CR 614.1c), a 0/0 with that many +1/+1 counters; with
/// none it is put into its owner's graveyard for its toughness of 0
/// when the state of the game is next checked (704.5f), and a creature
/// has died. Nothing else of the game has changed.
fn unbreathing_horde((zombies, by): ((usize, usize), u8)) {
    let (mut registry, mut state, card) = board(Box::new(UnbreathingHorde));
    let printed = oracle::printed("Unbreathing Horde");
    for _ in 0..zombies.0 {
        a_card_of(&mut state, &mut registry, A_ZOMBIE, by, Zone::Battlefield);
    }
    for _ in 0..zombies.1 {
        in_the_graveyard(&mut state, &mut registry, A_ZOMBIE, by);
    }
    a_card_of(&mut state, &mut registry, A_HUMAN, by, Zone::Battlefield);
    in_the_graveyard(&mut state, &mut registry, A_HUMAN, by);
    a_card_of(&mut state, &mut registry, A_ZOMBIE, 1 - by, Zone::Battlefield);
    in_the_graveyard(&mut state, &mut registry, A_ZOMBIE, 1 - by);
    in_the_main_phase_of(&mut state, by);
    let spell = holds_to_cast(&mut state, &registry, card, "Unbreathing Horde", by);
    let mut expected = everything(&state, &registry);

    is_cast_and_resolves(&mut state, &registry, spell);

    assert!(state.stack.is_empty() && state.awaiting_action.is_none() && state.priority_player == Some(PlayerId(by)));
    let counters = u32::try_from(zombies.0 + zombies.1).expect("a few");
    expected.players[usize::from(by)].mana = 0;
    if counters == 0 {
        expected.is_buried(spell, by);
        expected.a_creature_died = true;
    } else {
        let o = state.get_object(spell).expect("still an object");
        assert!(o.counters.get(&crate::types::CounterType::PlusOnePlusOne).copied() == Some(counters) && o.counters.len() == 1);
        let up = i32::try_from(counters).expect("a few");
        let with_them = Printed { power: printed.power.map(|p| p + up), toughness: printed.toughness.map(|t| t + up), ..printed };
        *expected.of(spell) = Seen { counters, power: printed.power, toughness: printed.toughness, ..with_them.on_the_battlefield(*expected.of(spell), 1) };
    }
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    unbreathing_horde_cast_by_the_first_player_enters_with_a_counter_for_each_zombie_of_theirs: unbreathing_horde(((1, 1), 0));
    unbreathing_horde_cast_by_the_second_player_enters_with_a_counter_for_each_zombie_of_theirs: unbreathing_horde(((2, 0), 1));
    unbreathing_horde_counts_the_zombie_cards_in_its_controllers_graveyard: unbreathing_horde(((0, 2), 0));
    unbreathing_horde_with_no_zombie_of_its_controllers_enters_with_no_counter_and_dies: unbreathing_horde(((0, 0), 0));
}

/// A creature card that returns a card of a kind "at random from your
/// graveyard to your hand" as it enters, cast by the player `by` names
/// with `of_the_kind` cards of that kind in their graveyard, cards that
/// are not of it between and around them, and one of the kind in the
/// other player's. The trigger resolved, one card of the kind that was
/// in its controller's graveyard is in their hand, the cards that were
/// over it in the graveyard each one place down, and nothing else of
/// the game has changed: with one such card it is that one, and with
/// two it is one of the two and the other is where it was. (Which of
/// two, a row cannot say and does not: that is the engine's random
/// number, and that each is as likely is not a thing one game shows.)
///
/// Woodland Sleuth's asks for a creature to have died this turn
/// (`after_a_death`, and the creature that died is the other player's,
/// in their graveyard): with none, its ability does not trigger
/// (`triggers`) and no card is returned.
fn returns_one((card, name, kind, other_kind, of_the_kind, after_a_death, triggers, by): (Box<dyn CardBehavior>, &'static str, Plain, Plain, usize, bool, bool, u8)) {
    let (mut registry, mut state, card) = board(card);
    let printed = oracle::printed(name);
    assert!(of_the_kind == 1 || of_the_kind == 2);
    in_the_graveyard(&mut state, &mut registry, other_kind, by);
    let first = in_the_graveyard(&mut state, &mut registry, kind, by);
    in_the_graveyard(&mut state, &mut registry, other_kind, by);
    let second = (of_the_kind == 2).then(|| in_the_graveyard(&mut state, &mut registry, kind, by));
    in_the_graveyard(&mut state, &mut registry, kind, 1 - by);
    in_the_main_phase_of(&mut state, by);
    if after_a_death {
        a_creature_dies(&mut state, &mut registry, 1 - by);
    }
    let spell = holds_to_cast(&mut state, &registry, card, name, by);
    let mut expected = everything(&state, &registry);

    is_cast_and_resolves(&mut state, &registry, spell);

    is_there_as_printed(&state, &registry, spell, printed, PlayerId(by));
    *expected.of(spell) = printed.on_the_battlefield(*expected.of(spell), 0);
    expected.players[usize::from(by)].mana = 0;
    if triggers {
        its_trigger_is_on_the_stack(&state, spell, None);
        expected.stack = 1;
        assert!(the_same(&everything(&state, &registry), &expected));
        its_trigger_resolves(&mut state, &registry, spell, None);
        expected.stack = 0;
        let in_hand = |id: ObjectId| state.get_object(id).expect("still an object").zone == Zone::Hand;
        let returned = match second {
            Some(second) if in_hand(second) => second,
            _ => first,
        };
        expected.goes_to(returned, Zone::Hand);
        expected.leaves_the_graveyard(returned, by);
    }
    assert!(state.stack.is_empty() && state.awaiting_action.is_none() && state.priority_player == Some(PlayerId(by)));
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

// Ghoulraiser: "When this creature enters, return a Zombie card at
// random from your graveyard to your hand."
// Woodland Sleuth: "Morbid — When this creature enters, if a creature
// died this turn, return a creature card at random from your graveyard
// to your hand."
through_the_stack! {
    ghoulraiser_cast_by_the_first_player_returns_the_one_zombie_card_in_their_graveyard: returns_one((Box::new(Ghoulraiser), "Ghoulraiser", A_ZOMBIE, A_HUMAN, 1, false, true, 0));
    ghoulraiser_cast_by_the_second_player_returns_the_one_zombie_card_in_their_graveyard: returns_one((Box::new(Ghoulraiser), "Ghoulraiser", A_ZOMBIE, A_SORCERY_CARD, 1, false, true, 1));
    ghoulraiser_returns_one_of_two_zombie_cards_and_leaves_the_other: returns_one((Box::new(Ghoulraiser), "Ghoulraiser", A_ZOMBIE, A_HUMAN, 2, false, true, 0));
    woodland_sleuth_cast_by_the_first_player_after_a_death_returns_the_one_creature_card_in_their_graveyard: returns_one((Box::new(WoodlandSleuth), "Woodland Sleuth", A_CREATURE, A_SORCERY_CARD, 1, true, true, 0));
    woodland_sleuth_cast_by_the_second_player_after_a_death_returns_the_one_creature_card_in_their_graveyard: returns_one((Box::new(WoodlandSleuth), "Woodland Sleuth", A_HUMAN, A_SORCERY_CARD, 1, true, true, 1));
    woodland_sleuth_after_a_death_returns_one_of_two_creature_cards_and_leaves_the_other: returns_one((Box::new(WoodlandSleuth), "Woodland Sleuth", A_CREATURE, A_SORCERY_CARD, 2, true, true, 0));
    woodland_sleuth_with_no_death_this_turn_does_not_trigger: returns_one((Box::new(WoodlandSleuth), "Woodland Sleuth", A_CREATURE, A_SORCERY_CARD, 1, false, false, 0));
}

/// When Village Bell-Ringer is cast in a row of [`village_bell_ringer`].
#[derive(Clone, Copy, PartialEq)]
enum Rings {
    InItsCastersMainPhase,
    InTheOtherPlayersTurn,
    InItsCastersUpkeep,
    NotForOneManaLess,
}

/// Village Bell-Ringer, "Flash" and "When this creature enters, untap
/// all creatures you control.", cast by the player `by` names with a
/// tapped creature and a tapped artifact of theirs and a tapped creature
/// of the other player's: in their own main phase, in the other player's
/// turn, or in their own upkeep, each of which flash lets a creature
/// card be cast in (CR 702.8a), the caster having priority. It is on
/// the battlefield as printed with its trigger on the stack, nothing
/// yet untapped; resolved, its controller's creature is untapped, and
/// their artifact and the other player's creature are tapped still.
/// Nothing else of the game has changed. For one mana less than its
/// cost it is not cast.
fn village_bell_ringer((when, by): (Rings, u8)) {
    let (mut registry, mut state, card) = board(Box::new(VillageBellRinger));
    let printed = oracle::printed("Village Bell-Ringer");
    let mine = a_permanent(&mut state, &mut registry, Permanent::Creature, (by, by));
    let artifact = a_permanent(&mut state, &mut registry, Permanent::Artifact, (by, by));
    let theirs = a_permanent(&mut state, &mut registry, Permanent::Creature, (1 - by, 1 - by));
    for id in [mine, artifact, theirs] {
        state.get_object_mut(id).expect("just created").tapped = true;
    }
    in_the_main_phase_of(&mut state, by);
    match when {
        Rings::InTheOtherPlayersTurn => state.active_player = PlayerId(1 - by),
        Rings::InItsCastersUpkeep => state.step = Step::Upkeep,
        _ => {}
    }
    let spell = state.create_card(card, PlayerId(by), Zone::Hand, &registry);
    if when == Rings::NotForOneManaLess {
        mana_for_one_less(&mut state, PlayerId(by), printed.cost);
        cast_is_refused(&mut state, &registry, spell, Vec::new());
        std::mem::forget((registry, state));
        return;
    }
    mana_for_symbols(&mut state, PlayerId(by), printed.cost);
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, spell, Vec::new());
    play(&mut state, &registry, &Action::PassPriority);
    assert!(state.priority_player == Some(PlayerId(1 - by)) && state.stack.len() == 1);
    play(&mut state, &registry, &Action::PassPriority);
    to_the_next_decision(&mut state, &registry);

    is_there_as_printed(&state, &registry, spell, printed, PlayerId(by));
    its_trigger_is_on_the_stack(&state, spell, None);
    *expected.of(spell) = printed.on_the_battlefield(*expected.of(spell), 1);
    expected.players[usize::from(by)].mana = 0;
    expected.priority = Some(state.active_player);
    expected.stack = 1;
    assert!(the_same(&everything(&state, &registry), &expected));

    its_trigger_resolves(&mut state, &registry, spell, None);

    expected.stack = 0;
    expected.of(mine).tapped = false;
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    village_bell_ringer_cast_by_the_first_player_untaps_their_creatures: village_bell_ringer((Rings::InItsCastersMainPhase, 0));
    village_bell_ringer_cast_by_the_second_player_untaps_their_creatures: village_bell_ringer((Rings::InItsCastersMainPhase, 1));
    village_bell_ringer_is_cast_in_the_other_players_turn: village_bell_ringer((Rings::InTheOtherPlayersTurn, 0));
    village_bell_ringer_is_cast_in_its_casters_upkeep: village_bell_ringer((Rings::InItsCastersUpkeep, 0));
    village_bell_ringer_is_not_cast_for_one_mana_less: village_bell_ringer((Rings::NotForOneManaLess, 0));
}
