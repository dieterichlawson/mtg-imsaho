//! The rules the cards lean on, each played through the engine and proved
//! of it once. A card's own rows say that it has a keyword
//! (`enters_as_printed`: the engine's `has_keyword` answers with the
//! printed ones and no others). What the keyword does is no card's: it is
//! the game's, and is asked here of a creature that has the keyword and
//! nothing else, in a combat the engine runs from the beginning of combat
//! step to the damage: each player passes, the engine asks for the
//! attackers and then for the blockers, and deals the damage as the
//! combat damage step begins. No function of the engine is called for it
//! but the ones every row of this module plays an action with ([`play`]),
//! and none is stood in for.
//!
//! A row's name begins with the rule it is of (`flying_...`,
//! `first_strike_...`), which is how `scripts/kani-claims.py` knows
//! whether a keyword's rule is proved: every row of that name is.
//!
//! The creatures are plain cards (`proofs::plain::Plain`): each prints the
//! power, toughness, cost, card types and keywords a row gives it and no
//! text, and is a card of the game as a deck's are, so that one that dies
//! is in its owner's graveyard the creature card it was.
//!
//! And the turn around a combat: its end, the cleanup and untap steps no
//! player has priority in, the draw, and the hand a player keeps.
//!
//! What is not here yet: more than two blockers on an attacker (how the
//! damage is divided among any number is `mtg_kernel::combat::divide`'s
//! proof), and the phases of a turn in their whole order.

use super::*;
use crate::actions::{CombatPrompt, ResolvedChoice};
use crate::state::{AwaitingAction, ResolutionChoiceKind};

/// A creature for a row.
#[derive(Clone, Copy)]
struct Fighter {
    power: i32,
    toughness: i32,
    keywords: &'static [Keyword],
    /// Black, where it is otherwise colourless.
    black: bool,
    /// An artifact creature.
    artifact: bool,
    tapped: bool,
    /// Come under its controller's control this turn (CR 302.6).
    sick: bool,
}

const A_BEAR: Fighter = Fighter { power: 2, toughness: 2, keywords: &[], black: false, artifact: false, tapped: false, sick: false };
const A_WALL: Fighter = Fighter { power: 2, toughness: 6, ..A_BEAR };
const A_FOUR_FOUR: Fighter = Fighter { power: 4, toughness: 4, ..A_BEAR };
/// A 4/4 with trample.
const A_TRAMPLER: Fighter = Fighter { keywords: &[Keyword::Trample], ..A_FOUR_FOUR };
/// A 5/5 with trample.
const A_BIG_TRAMPLER: Fighter = Fighter { power: 5, toughness: 5, ..A_TRAMPLER };

/// A 2/2 with `keywords`.
const fn with(keywords: &'static [Keyword]) -> Fighter {
    Fighter { keywords, ..A_BEAR }
}

/// The names a row's creature cards go by: a row has at most three kinds
/// of creature.
const NAMES: [&str; 3] = ["Plain Creature", "Another Plain Creature", "A Third Plain Creature"];

/// `fighter` on the battlefield, the player `whose` its owner and
/// controller: a permanent of a plain card that prints its power, its
/// toughness, its keywords, the cost its colour comes of ({1}{B} for a
/// black one and {2} for the rest) and its types. Two fighters that print
/// alike are two of one card.
fn a_fighter(state: &mut GameState, registry: &mut CardRegistry, whose: u8, fighter: Fighter) -> ObjectId {
    let card = Plain {
        name: "",
        cost: Some(if fighter.black { ONE_AND_BLACK } else { TWO }),
        types: if fighter.artifact { &[CardType::Artifact, CardType::Creature] } else { &[CardType::Creature] },
        subtypes: &[],
        power: Some(fighter.power),
        toughness: Some(fighter.toughness),
        keywords: fighter.keywords,
        loyalty: None,
    };
    let card = card.id_among(registry, &NAMES);
    let id = state.create_card(card, PlayerId(whose), Zone::Battlefield, registry);
    let o = state.get_object_mut(id).expect("just created");
    o.tapped = fighter.tapped;
    o.summoning_sick = fighter.sick;
    id
}

/// The first player's beginning of combat step, priority theirs and the
/// stack empty.
pub(super) fn at_the_beginning_of_combat(state: &mut GameState) {
    state.active_player = PlayerId(0);
    state.step = Step::BeginCombat;
    state.priority_player = Some(PlayerId(0));
}

/// Each player passes in turn with the stack empty, the active player
/// first: the step ends and the engine begins `next` (CR 117.4, 500.2).
pub(super) fn the_step_ends(state: &mut GameState, registry: &CardRegistry, next: Step) {
    let active = state.active_player;
    assert!(state.stack.is_empty() && state.priority_player == Some(active) && state.awaiting_action.is_none());
    play(state, registry, &Action::PassPriority);
    assert!(state.priority_player == Some(PlayerId(1 - active.0)));
    play(state, registry, &Action::PassPriority);
    assert!(state.step == next && state.active_player == active);
}

/// The engine has asked the active player for their attackers (CR 508.1),
/// and is answered with `attackers`, each at the other player. Where the
/// rules do not allow that attack, it is taken back whole and the player
/// asked again ([`is_taken_back`]), and they attack with what of
/// `attackers` may attack and with every creature that must (508.1a,
/// 508.1d).
pub(super) fn attacks_with(state: &mut GameState, registry: &CardRegistry, attackers: &[ObjectId]) {
    assert!(state.step == Step::DeclareAttackers && matches!(state.awaiting_action, Some(AwaitingAction::DeclareAttackers)));
    assert!(state.priority_player == Some(state.active_player));
    let defender = PlayerId(1 - state.active_player.0);
    let attack = |with: &[ObjectId]| Action::DeclareAttackers { attackers: with.iter().map(|&a| (a, defender)).collect(), planeswalker_attacks: Vec::new() };
    let action = attack(attackers);
    if is_taken_back(state, registry, &action) {
        let legal = crate::engine::legal_actions(state, registry);
        let Some(CombatPrompt::ChooseAttackers { eligible, must_attack, .. }) = &legal.combat_prompt else {
            panic!("the engine asks for attackers");
        };
        let allowed: Vec<ObjectId> = eligible.iter().copied().filter(|a| attackers.contains(a) || must_attack.contains(a)).collect();
        let action = attack(&allowed);
        std::mem::forget((legal, allowed));
        play(state, registry, &action);
        std::mem::forget(action);
    }
    assert!(state.awaiting_action.is_none() && state.priority_player == Some(state.active_player) && state.stack.is_empty());
    std::mem::forget(action);
}

/// The engine has asked the defending player for their blockers (CR
/// 509.1), and is answered with `blocks`, each a blocker and the attacker
/// it blocks. Where the rules do not allow those blocks, they are taken
/// back whole and the player asked again ([`is_taken_back`]), and they
/// block with what of `blocks` may block (509.1a-b): each by a creature
/// that may block that attacker, and by as many as it takes to block it.
pub(super) fn blocks_with(state: &mut GameState, registry: &CardRegistry, blocks: &[(ObjectId, ObjectId)]) {
    assert!(state.step == Step::DeclareBlockers);
    let defender = PlayerId(1 - state.active_player.0);
    assert!(matches!(state.awaiting_action, Some(AwaitingAction::DeclareBlockers { defending_player }) if defending_player == defender));
    assert!(state.priority_player == Some(defender));
    let action = Action::DeclareBlockers { assignments: blocks.to_vec() };
    if is_taken_back(state, registry, &action) {
        let legal = crate::engine::legal_actions(state, registry);
        let Some(CombatPrompt::ChooseBlockers { legal_blocks, min_blockers, .. }) = &legal.combat_prompt else {
            panic!("the engine asks for blockers");
        };
        let may = |&(b, a): &(ObjectId, ObjectId)| legal_blocks.get(&b).is_some_and(|l| l.contains(&a));
        let enough = |a: ObjectId| {
            let n = blocks.iter().filter(|b| b.1 == a && may(b)).count();
            min_blockers.get(&a).is_none_or(|&min| n >= min as usize)
        };
        let allowed: Vec<(ObjectId, ObjectId)> = blocks.iter().copied().filter(|b| may(b) && enough(b.1)).collect();
        std::mem::forget(legal);
        let action = Action::DeclareBlockers { assignments: allowed };
        play(state, registry, &action);
        std::mem::forget(action);
    }
    assert!(state.awaiting_action.is_none() && state.priority_player == Some(state.active_player) && state.stack.is_empty());
    std::mem::forget(action);
}

/// The engine is answered with `declaration`, of attackers or of
/// blockers. One the rules do not allow is no declaration, "the game
/// returns to the moment before" it (CR 508.1, 509.1): the whole game is
/// as it was, the same player asked the same, and that is the answer.
fn is_taken_back(state: &mut GameState, registry: &CardRegistry, declaration: &Action) -> bool {
    let before = everything(state, registry);
    play(state, registry, declaration);
    let asked_again = state.awaiting_action.is_some();
    assert!(!asked_again || the_same(&everything(state, registry), &before));
    asked_again
}

pub(super) fn is_attacking(state: &GameState, id: ObjectId) -> bool {
    state.combat.as_ref().is_some_and(|c| c.attackers.contains_key(&id))
}

pub(super) fn is_blocking(state: &GameState, blocker: ObjectId, attacker: ObjectId) -> bool {
    state.combat.as_ref().is_some_and(|c| c.blocker_assignments.get(&attacker).is_some_and(|b| b.contains(&blocker)))
}

/// The first player declares their one creature, `attacker`, as an
/// attacker. Where the rules let it attack (`attacks`), it is attacking
/// the other player and has been tapped for it unless it has vigilance
/// (CR 508.1f, 702.20b), and the declare blockers step follows. Where
/// they do not (508.1a: it is tapped, or has defender, 702.3b, or came
/// under its controller's control this turn and has no haste, 302.6,
/// 702.10b), the attack is taken back and the player, asked again, attacks
/// with nothing ([`attacks_with`]): nothing is tapped, and the turn goes on
/// to the end of combat step with no blockers asked for and no damage dealt
/// (508.8). Either way nothing else of the game has changed.
fn an_attack((attacker, attacks): (Fighter, bool)) {
    let (mut registry, mut state) = a_table();
    let creature = a_fighter(&mut state, &mut registry, 0, attacker);
    let theirs = a_fighter(&mut state, &mut registry, 1, A_BEAR);
    at_the_beginning_of_combat(&mut state);
    let mut expected = everything(&state, &registry);

    the_step_ends(&mut state, &registry, Step::DeclareAttackers);
    attacks_with(&mut state, &registry, &[creature]);

    assert!(is_attacking(&state, creature) == attacks && !is_attacking(&state, theirs));
    let taps = attacks && !attacker.keywords.contains(&Keyword::Vigilance);
    expected.of(creature).tapped = attacker.tapped || taps;
    expected.step = Step::DeclareAttackers;
    assert!(the_same(&everything(&state, &registry), &expected));

    the_step_ends(&mut state, &registry, if attacks { Step::DeclareBlockers } else { Step::EndCombat });
    expected.step = state.step;
    expected.priority = Some(if attacks { PlayerId(1) } else { PlayerId(0) });
    expected.asked = attacks;
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// The first player's `attacker` attacks and the second player declares
/// `blocker` as blocking it. Where the rules let it block (`blocks`), it
/// is blocking the attacker; where they do not (CR 509.1a-b: the blocker
/// is tapped; the attacker has flying and the blocker neither flying nor
/// reach, 702.9b, 702.17b; the attacker has intimidate and the blocker is
/// no artifact creature and shares no colour with it, 702.13b), the block
/// is taken back, the player, asked again, blocks with nothing
/// ([`blocks_with`]), and the attacker is unblocked. Either way nothing of
/// the game has changed but the attacker tapped for its attack.
fn a_block((attacker, blocker, blocks): (Fighter, Fighter, bool)) {
    let (mut registry, mut state) = a_table();
    let attacking = a_fighter(&mut state, &mut registry, 0, attacker);
    let blocking = a_fighter(&mut state, &mut registry, 1, blocker);
    at_the_beginning_of_combat(&mut state);
    let mut expected = everything(&state, &registry);

    the_step_ends(&mut state, &registry, Step::DeclareAttackers);
    attacks_with(&mut state, &registry, &[attacking]);
    assert!(is_attacking(&state, attacking));
    the_step_ends(&mut state, &registry, Step::DeclareBlockers);
    blocks_with(&mut state, &registry, &[(blocking, attacking)]);

    assert!(is_blocking(&state, blocking, attacking) == blocks && is_attacking(&state, attacking));
    expected.of(attacking).tapped = !attacker.keywords.contains(&Keyword::Vigilance);
    expected.step = Step::DeclareBlockers;
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// What has become of a creature once combat damage has been dealt and
/// the state-based actions checked.
#[derive(Clone, Copy)]
enum Fate {
    /// On the battlefield with this much damage marked on it.
    Marked(u32),
    /// In its owner's graveyard (CR 704.5g-h).
    Dead,
}

/// What a combat comes to.
#[derive(Clone, Copy)]
struct Outcome {
    /// The life the defending player has lost.
    to_the_player: i32,
    /// The life the attacking player has gained.
    gained: i32,
    attacker: Fate,
    /// The blocker's, where there is one.
    blocker: Fate,
}

/// The first player's `attacker` attacks, the second player blocks it
/// with `blocker` if there is one, and combat damage is dealt: in one
/// combat damage step, or in two if either creature has first strike or
/// double strike (CR 510.4), the state-based actions checked after each.
/// Where an attacker with trample is blocked and has more power than is
/// lethal to its blocker, the engine asks its controller how much of it
/// the blocker is assigned (510.1c, 702.19b: at least lethal damage, the
/// rest to the player), and `assigns` is the answer: that many more than
/// lethal. The engine asks then and at no other time.
/// The game is then as `outcome` says and nothing else of it has changed:
/// the defending player's life, the attacking player's, each creature
/// dead or with its damage marked, the attacker tapped unless it has
/// vigilance. What `outcome` is for a row is written from the rules, in
/// the row: an unblocked attacker deals its power to the player (510.1b),
/// a blocked one and its blocker to each other (510.1c-d), each at once
/// (510.2) but for first strike and double strike (702.7b, 702.4b); a
/// creature with damage at least its toughness, or any damage from a
/// source with deathtouch, is destroyed (704.5g-h, 702.2b) unless it is
/// indestructible (702.12b); and damage from a source with lifelink has
/// its controller gain that much life (702.15b).
fn a_combat((attacker, blocker, assigns, outcome): (Fighter, Option<Fighter>, Option<usize>, Outcome)) {
    let (mut registry, mut state) = a_table();
    let attacking = a_fighter(&mut state, &mut registry, 0, attacker);
    let blocking = blocker.map(|b| a_fighter(&mut state, &mut registry, 1, b));
    at_the_beginning_of_combat(&mut state);
    let mut expected = everything(&state, &registry);

    the_step_ends(&mut state, &registry, Step::DeclareAttackers);
    attacks_with(&mut state, &registry, &[attacking]);
    assert!(is_attacking(&state, attacking));
    the_step_ends(&mut state, &registry, Step::DeclareBlockers);
    match blocking {
        Some(b) => {
            blocks_with(&mut state, &registry, &[(b, attacking)]);
            assert!(is_blocking(&state, b, attacking));
        }
        None => blocks_with(&mut state, &registry, &[]),
    }
    the_step_ends(&mut state, &registry, Step::CombatDamage);
    the_damage_is_divided(&mut state, &registry, attacking, assigns);
    to_the_next_decision(&mut state, &registry);
    let strikes_first = |f: Fighter| f.keywords.contains(&Keyword::FirstStrike) || f.keywords.contains(&Keyword::DoubleStrike);
    if strikes_first(attacker) || blocker.is_some_and(strikes_first) {
        // A second combat damage step, for the creatures that did not
        // deal theirs in the first and for double strike (CR 510.4).
        the_step_ends(&mut state, &registry, Step::CombatDamage);
        to_the_next_decision(&mut state, &registry);
    }

    assert!(state.stack.is_empty() && state.awaiting_action.is_none() && state.pending_damage.is_empty());
    expected.step = Step::CombatDamage;
    expected.players[1].life -= outcome.to_the_player;
    expected.players[0].life += outcome.gained;
    expected.of(attacking).tapped = !attacker.keywords.contains(&Keyword::Vigilance);
    match outcome.attacker {
        Fate::Marked(damage) => expected.of(attacking).damage = damage,
        Fate::Dead => {
            expected.is_buried(attacking, 0);
            expected.a_creature_died = true;
        }
    }
    if let Some(b) = blocking {
        match outcome.blocker {
            Fate::Marked(damage) => expected.of(b).damage = damage,
            Fate::Dead => {
                expected.is_buried(b, 1);
                expected.a_creature_died = true;
            }
        }
    }
    // The effects a creature's keywords were given by are the board's
    // own, and whether the engine keeps one for a creature that has died
    // is its own affair: nothing can ask it of a card in a graveyard.
    expected.effects_until_end_of_turn = state.until_end_of_turn.len();
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

const UNHURT: Fate = Fate::Marked(0);

/// As a combat damage step begins the engine asks the attacking player
/// how `attacker`'s damage is divided, or does not: it asks exactly when
/// `assigns` is an answer, and is answered with it (so many more than
/// lethal damage to the blocker asked of), after which the damage has
/// been dealt.
pub(super) fn the_damage_is_divided(state: &mut GameState, registry: &CardRegistry, attacker: ObjectId, assigns: Option<usize>) {
    let asked = matches!(&state.awaiting_action, Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::AssignCombatDamage { .. } })
        if *player == state.active_player && *source == attacker);
    assert!(asked == assigns.is_some() && (asked || state.awaiting_action.is_none()));
    if let Some(more) = assigns {
        let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenIndex(more, String::new()) };
        play(state, registry, &answer);
        assert!(state.awaiting_action.is_none() && state.priority_player == Some(state.active_player));
        std::mem::forget(answer);
    }
}

/// A question of how an attacker's combat damage is divided (CR 510.1c),
/// and its answer: the least and the most of it the blocker asked of may
/// be assigned, how much is lethal damage to that blocker (702.19b), and
/// how much the attacking player assigns it.
#[derive(Clone, Copy)]
pub(super) struct Asked {
    pub(super) least: u32,
    pub(super) most: u32,
    pub(super) lethal: u32,
    pub(super) assigns: u32,
}

/// From none to `most` of the damage, `lethal` of it lethal: what may be
/// assigned to a blocker with another still to be assigned any.
pub(super) const fn any_of(most: u32, lethal: u32, assigns: u32) -> Option<Asked> {
    Some(Asked { least: 0, most, lethal, assigns })
}

/// From `lethal` to `most` of the damage: what may be assigned to the last
/// blocker of a creature with trample, the rest going past it.
pub(super) const fn at_least(lethal: u32, most: u32, assigns: u32) -> Option<Asked> {
    Some(Asked { least: lethal, most, lethal, assigns })
}

/// The engine is asking the attacking player how much of `attacker`'s
/// combat damage is assigned to `blocker`, exactly as `asked` says, with
/// an amount to choose for each from the least to the most, and is
/// answered.
pub(super) fn is_assigned(state: &mut GameState, registry: &CardRegistry, attacker: ObjectId, blocker: ObjectId, asked: Asked) {
    assert!(matches!(&state.awaiting_action, Some(AwaitingAction::ResolutionChoice { player, source,
        choice: ResolutionChoiceKind::AssignCombatDamage { attacker: a, blocker: b, min, max, lethal, options, .. } })
        if *player == state.active_player && *source == attacker && *a == attacker && *b == blocker
            && (*min, *max, *lethal) == (asked.least, asked.most, asked.lethal)
            && options.len() == (asked.most - asked.least + 1) as usize));
    let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenIndex((asked.assigns - asked.least) as usize, String::new()) };
    play(state, registry, &answer);
    std::mem::forget(answer);
}

/// Two creatures that block one attacker, and what comes of it.
#[derive(Clone, Copy)]
struct DoubleBlock {
    attacker: Fighter,
    blockers: [Fighter; 2],
    /// The damage marked on each blocker already as the combat begins.
    marked: [u32; 2],
    /// What the engine asks about each blocker, in each combat damage
    /// step: nothing where the rules leave nothing to choose.
    asks: [[Option<Asked>; 2]; 2],
    /// The life the defending player has lost.
    to_the_player: i32,
    /// What has become of the attacker, and of each blocker.
    fates: [Fate; 3],
}

/// `attacker` blocked by two 2/2 creatures with no damage marked on them,
/// its damage dealt in one combat damage step.
const fn by_two_bears(attacker: Fighter, asks: [Option<Asked>; 2], to_the_player: i32, fates: [Fate; 3]) -> DoubleBlock {
    DoubleBlock { attacker, blockers: [A_BEAR; 2], marked: [0; 2], asks: [asks, [None; 2]], to_the_player, fates }
}

/// The first player's attacker attacks and the second player declares two
/// creatures as blocking it. Unless the attacker has a keyword that
/// forbids it they both block (CR 509.1a), and nothing is asked before
/// the active player has priority (509.2): neither blocker is before the
/// other. As combat damage is assigned the engine asks the attacking
/// player how much of the attacker's goes to the first, any amount of it
/// (510.1c: "divided as its controller chooses among them"), and the
/// second is assigned the rest. With trample the second is asked of too,
/// if the first was assigned lethal damage and there is more left than is
/// lethal to the second: at least that, and the rest to the defending
/// player; with less than lethal damage assigned to either, no damage is
/// assigned to the player (702.19b). What is lethal counts the damage
/// already marked on the blocker (702.19b), and is one damage from a
/// source with deathtouch (702.2c). Each blocker's damage is dealt to the
/// attacker (510.1d) at the same time (510.2); an attacker with double
/// strike has its damage divided again in the second step (510.4), among
/// the blockers still there: all of it to the one left without a
/// question, or, with none left, none of it (510.1c: "If no creatures are
/// currently blocking it (if, for example, they were destroyed or removed
/// from combat), it assigns no combat damage") unless it has trample, and
/// then all of it to the defending player (702.19d: "as though all
/// blocking creatures have been assigned lethal damage"). The
/// game is then as the row says and nothing else of it has changed.
fn a_double_block(row: DoubleBlock) {
    let (mut registry, mut state) = a_table();
    let attacking = a_fighter(&mut state, &mut registry, 0, row.attacker);
    let blockers = [a_fighter(&mut state, &mut registry, 1, row.blockers[0]), a_fighter(&mut state, &mut registry, 1, row.blockers[1])];
    for (b, marked) in blockers.into_iter().zip(row.marked) {
        state.get_object_mut(b).expect("just created").damage_marked = marked;
    }
    at_the_beginning_of_combat(&mut state);
    let mut expected = everything(&state, &registry);

    the_step_ends(&mut state, &registry, Step::DeclareAttackers);
    attacks_with(&mut state, &registry, &[attacking]);
    the_step_ends(&mut state, &registry, Step::DeclareBlockers);
    blocks_with(&mut state, &registry, &[(blockers[0], attacking), (blockers[1], attacking)]);
    assert!(is_blocking(&state, blockers[0], attacking) && is_blocking(&state, blockers[1], attacking));

    let strikes_twice = row.attacker.keywords.contains(&Keyword::DoubleStrike);
    for asks in &row.asks[..if strikes_twice { 2 } else { 1 }] {
        the_step_ends(&mut state, &registry, Step::CombatDamage);
        for (b, ask) in blockers.into_iter().zip(asks) {
            if let Some(asked) = *ask {
                is_assigned(&mut state, &registry, attacking, b, asked);
            }
        }
        assert!(state.awaiting_action.is_none());
        to_the_next_decision(&mut state, &registry);
    }

    assert!(state.stack.is_empty() && state.awaiting_action.is_none() && state.pending_damage.is_empty());
    expected.step = Step::CombatDamage;
    expected.players[1].life -= row.to_the_player;
    expected.of(attacking).tapped = true;
    // The dead go each to its owner's graveyard, the second player's two
    // in the order the engine has them (CR 404.3: their owner's to
    // choose, and the engine's choice is the order of its objects).
    for ((id, owner), fate) in [(attacking, 0), (blockers[0], 1), (blockers[1], 1)].into_iter().zip(row.fates) {
        match fate {
            Fate::Marked(damage) => expected.of(id).damage = damage,
            Fate::Dead => {
                expected.is_buried(id, owner);
                expected.a_creature_died = true;
            }
        }
    }
    expected.effects_until_end_of_turn = state.until_end_of_turn.len();
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// The first player's two 2/2 creatures attack and two 2/2 creatures of
/// the second player's block each. The attacking player announces how the
/// combat damage of each attacker is assigned (CR 510.1) before any is
/// dealt (510.2): the engine asks of the one's first blocker and then of
/// the other's, any of the 2 each, with no damage marked on any creature
/// yet. All of the one's goes to its first blocker and none of the
/// other's, so its second is assigned it: those two blockers die, the
/// other two are unhurt, and each attacker, dealt 2 by each creature
/// blocking it, dies. Nothing else of the game has changed.
fn two_double_blocks((): ()) {
    let (mut registry, mut state) = a_table();
    let attackers = [a_fighter(&mut state, &mut registry, 0, A_BEAR), a_fighter(&mut state, &mut registry, 0, A_BEAR)];
    let mut blockers = [ObjectId(0); 4];
    for b in &mut blockers {
        *b = a_fighter(&mut state, &mut registry, 1, A_BEAR);
    }
    at_the_beginning_of_combat(&mut state);
    let mut expected = everything(&state, &registry);

    the_step_ends(&mut state, &registry, Step::DeclareAttackers);
    attacks_with(&mut state, &registry, &attackers);
    the_step_ends(&mut state, &registry, Step::DeclareBlockers);
    blocks_with(&mut state, &registry, &[(blockers[0], attackers[0]), (blockers[1], attackers[0]), (blockers[2], attackers[1]), (blockers[3], attackers[1])]);
    the_step_ends(&mut state, &registry, Step::CombatDamage);
    is_assigned(&mut state, &registry, attackers[0], blockers[0], Asked { least: 0, most: 2, lethal: 2, assigns: 2 });
    for id in attackers.into_iter().chain(blockers) {
        let o = state.get_object(id).expect("a creature in combat");
        assert!(o.zone == Zone::Battlefield && o.damage_marked == 0);
    }
    is_assigned(&mut state, &registry, attackers[1], blockers[2], Asked { least: 0, most: 2, lethal: 2, assigns: 0 });
    to_the_next_decision(&mut state, &registry);

    assert!(state.stack.is_empty() && state.awaiting_action.is_none() && state.pending_damage.is_empty());
    expected.step = Step::CombatDamage;
    expected.a_creature_died = true;
    for a in attackers {
        expected.is_buried(a, 0);
    }
    expected.is_buried(blockers[0], 1);
    expected.is_buried(blockers[3], 1);
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// The first player's 5/5 with trample and double strike attacks the
/// second player's planeswalker, which has three loyalty counters, and is
/// blocked by a 2/2 with indestructible. In the first combat damage step
/// `first` of its 5 is assigned to the blocker, at least 2, and the rest
/// to the planeswalker (CR 702.19b). In the second its damage is assigned
/// again (510.4). With the planeswalker still there the engine asks again
/// (`again`): the blocker has lethal damage marked on it, so none of the 5
/// need be assigned it. With the planeswalker gone the attacker is
/// attacking neither it nor any player (506.4c): nothing is asked, all 5
/// go to the blocker, and none to the player (702.19f). `loyalty` is what
/// the planeswalker has left, none if it is in its owner's graveyard, and
/// `marked` the damage marked on the blocker.
fn a_trampler_at_a_planeswalker((first, again, loyalty, marked): (u32, Option<Asked>, Option<u32>, u32)) {
    let (mut registry, mut state) = a_table();
    let attacker = a_fighter(&mut state, &mut registry, 0, Fighter { power: 5, toughness: 5, keywords: &[Keyword::Trample, Keyword::DoubleStrike], ..A_BEAR });
    let blocker = a_fighter(&mut state, &mut registry, 1, with(&[Keyword::Indestructible]));
    let walker = a_permanent(&mut state, &mut registry, Permanent::Planeswalker, (1, 1));
    at_the_beginning_of_combat(&mut state);
    let mut expected = everything(&state, &registry);

    the_step_ends(&mut state, &registry, Step::DeclareAttackers);
    let attack = Action::DeclareAttackers { attackers: Vec::new(), planeswalker_attacks: vec![(attacker, walker)] };
    play(&mut state, &registry, &attack);
    the_step_ends(&mut state, &registry, Step::DeclareBlockers);
    blocks_with(&mut state, &registry, &[(blocker, attacker)]);
    the_step_ends(&mut state, &registry, Step::CombatDamage);
    is_assigned(&mut state, &registry, attacker, blocker, Asked { least: 2, most: 5, lethal: 2, assigns: first });
    to_the_next_decision(&mut state, &registry);
    the_step_ends(&mut state, &registry, Step::CombatDamage);
    if let Some(asked) = again {
        is_assigned(&mut state, &registry, attacker, blocker, asked);
    }
    assert!(state.awaiting_action.is_none());
    to_the_next_decision(&mut state, &registry);

    assert!(state.stack.is_empty() && state.awaiting_action.is_none() && state.pending_damage.is_empty());
    expected.step = Step::CombatDamage;
    expected.of(attacker).tapped = true;
    expected.of(attacker).damage = 2;
    expected.of(blocker).damage = marked;
    match loyalty {
        Some(left) => expected.of(walker).counters = left,
        None => expected.is_buried(walker, 1),
    }
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state, attack));
}

/// The first player's attacker with menace attacks and the second player
/// declares one creature as blocking it: a creature with menace can't be
/// blocked except by two or more creatures (CR 702.111b), the block is
/// taken back ([`blocks_with`]), and the attacker is unblocked.
fn menace_is_not_blocked_by_one((): ()) {
    a_block((with(&[Keyword::Menace]), A_BEAR, false));
}

/// A creature with hexproof can't be the target of a spell an opponent
/// controls, and can be of one its controller does (CR 702.11b): Doom
/// Blade cast at the other player's is refused and nothing is done, and
/// Giant Growth cast at its caster's own resolves and gives it +3/+3.
fn hexproof((yours, card): (bool, Box<dyn CardBehavior>)) {
    let (mut registry, mut state, card) = board(card);
    let creature = a_fighter(&mut state, &mut registry, if yours { 0 } else { 1 }, with(&[Keyword::Hexproof]));
    let spell = a_spell(&mut state, &registry, card, FIRST);
    if yours {
        let mut expected = everything(&state, &registry);
        cast_and_resolve(&mut state, &registry, spell, vec![Target::Object(creature)]);
        let seen = expected.of(creature);
        (seen.power_now, seen.toughness_now) = (Some(5), Some(5));
        expected.effects_until_end_of_turn = state.until_end_of_turn.len();
        expected.has_resolved(spell, FIRST, state.active_player);
        assert!(the_same(&everything(&state, &registry), &expected));
    } else {
        cast_is_refused(&mut state, &registry, spell, vec![Target::Object(creature)]);
    }
    std::mem::forget((registry, state));
}

// Who may attack (CR 508.1a, 302.6), and what attacking costs (508.1f).
through_the_stack! {
    combat_a_creature_attacks_and_is_tapped_for_it: an_attack((A_BEAR, true));
    combat_a_tapped_creature_does_not_attack: an_attack((Fighter { tapped: true, ..A_BEAR }, false));
    summoning_sickness_keeps_a_creature_from_attacking: an_attack((Fighter { sick: true, ..A_BEAR }, false));
    haste_lets_a_creature_attack_the_turn_it_arrives: an_attack((Fighter { sick: true, ..with(&[Keyword::Haste]) }, true));
    defender_keeps_a_creature_from_attacking: an_attack((with(&[Keyword::Defender]), false));
    vigilance_attacks_without_tapping: an_attack((with(&[Keyword::Vigilance]), true));
}

// Who may block whom (CR 509.1a-b).
through_the_stack! {
    combat_a_creature_blocks_an_attacker: a_block((A_BEAR, A_BEAR, true));
    combat_a_tapped_creature_does_not_block: a_block((A_BEAR, Fighter { tapped: true, ..A_BEAR }, false));
    combat_a_creature_that_arrived_this_turn_blocks: a_block((A_BEAR, Fighter { sick: true, ..A_BEAR }, true));
    flying_is_not_blocked_by_a_creature_on_the_ground: a_block((with(&[Keyword::Flying]), A_BEAR, false));
    flying_is_blocked_by_a_creature_with_flying: a_block((with(&[Keyword::Flying]), with(&[Keyword::Flying]), true));
    flying_does_not_keep_a_creature_from_blocking_on_the_ground: a_block((A_BEAR, with(&[Keyword::Flying]), true));
    reach_blocks_a_creature_with_flying: a_block((with(&[Keyword::Flying]), with(&[Keyword::Reach]), true));
    intimidate_is_not_blocked_by_a_creature_of_no_colour_of_its_own: a_block((Fighter { black: true, ..with(&[Keyword::Intimidate]) }, A_BEAR, false));
    intimidate_is_blocked_by_a_creature_that_shares_a_colour: a_block((Fighter { black: true, ..with(&[Keyword::Intimidate]) }, Fighter { black: true, ..A_BEAR }, true));
    intimidate_is_blocked_by_an_artifact_creature: a_block((Fighter { black: true, ..with(&[Keyword::Intimidate]) }, Fighter { artifact: true, ..A_BEAR }, true));
}

// What combat damage is dealt, to whom and when (CR 510), and what it does.
through_the_stack! {
    combat_an_unblocked_attacker_deals_its_power_to_the_player: a_combat((A_BEAR, None, None, Outcome { to_the_player: 2, gained: 0, attacker: UNHURT, blocker: UNHURT }));
    combat_a_blocked_attacker_and_its_blocker_deal_damage_to_each_other: a_combat((A_BEAR, Some(A_BEAR), None, Outcome { to_the_player: 0, gained: 0, attacker: Fate::Dead, blocker: Fate::Dead }));
    combat_damage_short_of_toughness_is_marked_and_does_not_destroy: a_combat((A_BEAR, Some(A_WALL), None, Outcome { to_the_player: 0, gained: 0, attacker: Fate::Dead, blocker: Fate::Marked(2) }));
    first_strike_kills_a_blocker_before_it_deals_damage: a_combat((with(&[Keyword::FirstStrike]), Some(A_BEAR), None, Outcome { to_the_player: 0, gained: 0, attacker: UNHURT, blocker: Fate::Dead }));
    first_strike_on_a_blocker_kills_the_attacker_first: a_combat((A_BEAR, Some(with(&[Keyword::FirstStrike])), None, Outcome { to_the_player: 0, gained: 0, attacker: Fate::Dead, blocker: UNHURT }));
    first_strike_against_first_strike_is_dealt_at_once: a_combat((with(&[Keyword::FirstStrike]), Some(with(&[Keyword::FirstStrike])), None, Outcome { to_the_player: 0, gained: 0, attacker: Fate::Dead, blocker: Fate::Dead }));
    first_strike_unblocked_deals_its_damage_once: a_combat((with(&[Keyword::FirstStrike]), None, None, Outcome { to_the_player: 2, gained: 0, attacker: UNHURT, blocker: UNHURT }));
    double_strike_unblocked_deals_its_power_twice: a_combat((with(&[Keyword::DoubleStrike]), None, None, Outcome { to_the_player: 4, gained: 0, attacker: UNHURT, blocker: UNHURT }));
    double_strike_deals_damage_in_both_steps_to_a_blocker_that_survives_the_first: a_combat((with(&[Keyword::DoubleStrike]), Some(A_WALL), None, Outcome { to_the_player: 0, gained: 0, attacker: Fate::Dead, blocker: Fate::Marked(4) }));
    deathtouch_destroys_a_blocker_whatever_its_toughness: a_combat((Fighter { power: 1, toughness: 1, ..with(&[Keyword::Deathtouch]) }, Some(A_WALL), None, Outcome { to_the_player: 0, gained: 0, attacker: Fate::Dead, blocker: Fate::Dead }));
    deathtouch_on_a_blocker_destroys_the_attacker: a_combat((A_WALL, Some(Fighter { power: 1, toughness: 1, ..with(&[Keyword::Deathtouch]) }), None, Outcome { to_the_player: 0, gained: 0, attacker: Fate::Dead, blocker: Fate::Dead }));
    lifelink_gains_its_controller_the_damage_dealt_to_a_player: a_combat((with(&[Keyword::Lifelink]), None, None, Outcome { to_the_player: 2, gained: 2, attacker: UNHURT, blocker: UNHURT }));
    lifelink_gains_its_controller_the_damage_dealt_to_a_creature: a_combat((with(&[Keyword::Lifelink]), Some(A_WALL), None, Outcome { to_the_player: 0, gained: 2, attacker: Fate::Dead, blocker: Fate::Marked(2) }));
    indestructible_is_not_destroyed_by_lethal_damage: a_combat((with(&[Keyword::Indestructible]), Some(A_BEAR), None, Outcome { to_the_player: 0, gained: 0, attacker: Fate::Marked(2), blocker: Fate::Dead }));
    indestructible_is_not_destroyed_by_deathtouch: a_combat((with(&[Keyword::Indestructible]), Some(Fighter { power: 1, toughness: 1, ..with(&[Keyword::Deathtouch]) }), None, Outcome { to_the_player: 0, gained: 0, attacker: Fate::Marked(1), blocker: Fate::Dead }));
    vigilance_deals_combat_damage_untapped: a_combat((with(&[Keyword::Vigilance]), None, None, Outcome { to_the_player: 2, gained: 0, attacker: UNHURT, blocker: UNHURT }));
}

// Trample, and how damage is divided among blockers (CR 510.1c, 702.19).
through_the_stack! {
    trample_unblocked_deals_its_power_to_the_player: a_combat((A_TRAMPLER, None, None, Outcome { to_the_player: 4, gained: 0, attacker: UNHURT, blocker: UNHURT }));
    trample_assigns_lethal_damage_to_its_blocker_and_the_rest_to_the_player: a_combat((A_TRAMPLER, Some(A_BEAR), Some(0), Outcome { to_the_player: 2, gained: 0, attacker: Fate::Marked(2), blocker: Fate::Dead }));
    trample_may_assign_all_its_damage_to_its_blocker: a_combat((A_TRAMPLER, Some(A_BEAR), Some(2), Outcome { to_the_player: 0, gained: 0, attacker: Fate::Marked(2), blocker: Fate::Dead }));
    trample_assigns_nothing_to_the_player_past_a_blocker_it_cannot_kill: a_combat((A_TRAMPLER, Some(A_WALL), None, Outcome { to_the_player: 0, gained: 0, attacker: Fate::Marked(2), blocker: Fate::Marked(4) }));
    trample_with_deathtouch_assigns_one_damage_to_its_blocker: a_combat((Fighter { keywords: &[Keyword::Trample, Keyword::Deathtouch], ..A_TRAMPLER }, Some(A_WALL), Some(0), Outcome { to_the_player: 3, gained: 0, attacker: Fate::Marked(2), blocker: Fate::Dead }));
    combat_without_trample_a_blocked_attacker_deals_nothing_to_the_player: a_combat((Fighter { keywords: &[], ..A_TRAMPLER }, Some(A_BEAR), None, Outcome { to_the_player: 0, gained: 0, attacker: Fate::Marked(2), blocker: Fate::Dead }));
    trample_at_a_planeswalker_that_is_gone_deals_all_its_damage_to_its_blocker: a_trampler_at_a_planeswalker((2, None, None, 7));
    trample_at_a_planeswalker_still_there_is_divided_again_in_the_second_step: a_trampler_at_a_planeswalker((3, any_of(5, 0, 5), Some(1), 8));
}

// How an attacker's damage is divided among the creatures blocking it (CR
// 510.1c): as its controller chooses, lethal or not and in no order.
through_the_stack! {
    combat_all_of_an_attackers_damage_may_go_to_the_first_of_two_blockers: a_double_block(by_two_bears(A_BEAR, [any_of(2, 2, 2), None], 0, [Fate::Dead, Fate::Dead, UNHURT]));
    combat_all_of_an_attackers_damage_may_go_to_the_second_of_two_blockers: a_double_block(by_two_bears(A_BEAR, [any_of(2, 2, 0), None], 0, [Fate::Dead, UNHURT, Fate::Dead]));
    combat_less_than_lethal_damage_may_be_assigned_to_each_of_two_blockers: a_double_block(by_two_bears(A_BEAR, [any_of(2, 2, 1), None], 0, [Fate::Dead, Fate::Marked(1), Fate::Marked(1)]));
    combat_lethal_damage_may_be_assigned_to_each_of_two_blockers: a_double_block(by_two_bears(A_FOUR_FOUR, [any_of(4, 2, 2), None], 0, [Fate::Dead, Fate::Dead, Fate::Dead]));
    combat_more_than_lethal_damage_to_one_blocker_leaves_the_other_less: a_double_block(by_two_bears(A_FOUR_FOUR, [any_of(4, 2, 3), None], 0, [Fate::Dead, Fate::Dead, Fate::Marked(1)]));
    combat_damage_of_two_attackers_is_divided_before_any_is_dealt: two_double_blocks(());
    deathtouch_divided_between_two_blockers_destroys_each: a_double_block(DoubleBlock {
        blockers: [A_WALL; 2],
        ..by_two_bears(with(&[Keyword::Deathtouch]), [any_of(2, 1, 1), None], 0, [Fate::Dead, Fate::Dead, Fate::Dead])
    });
    double_strike_divides_its_damage_among_two_blockers_in_each_step: a_double_block(DoubleBlock {
        asks: [[any_of(2, 2, 1), None], [any_of(2, 1, 1), None]],
        ..by_two_bears(with(&[Keyword::DoubleStrike]), [None; 2], 0, [Fate::Dead, Fate::Dead, Fate::Dead])
    });
    double_strike_deals_all_its_second_damage_to_the_blocker_left_after_the_first: a_double_block(by_two_bears(with(&[Keyword::DoubleStrike]), [any_of(2, 2, 2), None], 0, [Fate::Dead, Fate::Dead, Fate::Dead]));
    double_strike_without_trample_deals_nothing_in_the_second_step_with_no_blocker_left: a_double_block(by_two_bears(Fighter { keywords: &[Keyword::DoubleStrike], ..A_FOUR_FOUR }, [any_of(4, 2, 2), None], 0, [UNHURT, Fate::Dead, Fate::Dead]));
    menace_is_blocked_by_two_creatures: a_double_block(by_two_bears(with(&[Keyword::Menace]), [any_of(2, 2, 2), None], 0, [Fate::Dead, Fate::Dead, UNHURT]));
    menace_is_not_blocked_by_one_creature: menace_is_not_blocked_by_one(());
}

// Trample over two blockers (CR 702.19b): damage to the player only once
// each has been assigned lethal damage.
through_the_stack! {
    trample_over_two_blockers_deals_the_rest_to_the_player_once_each_has_lethal: a_double_block(by_two_bears(A_BIG_TRAMPLER, [any_of(5, 2, 2), at_least(2, 3, 2)], 1, [Fate::Marked(4), Fate::Dead, Fate::Dead]));
    trample_over_two_blockers_may_deal_the_rest_to_the_second: a_double_block(by_two_bears(A_BIG_TRAMPLER, [any_of(5, 2, 2), at_least(2, 3, 3)], 0, [Fate::Marked(4), Fate::Dead, Fate::Dead]));
    trample_over_two_blockers_may_deal_the_rest_to_the_first: a_double_block(by_two_bears(A_BIG_TRAMPLER, [any_of(5, 2, 3), None], 0, [Fate::Marked(4), Fate::Dead, Fate::Dead]));
    trample_over_two_blockers_deals_nothing_to_the_player_with_less_than_lethal_to_the_first: a_double_block(by_two_bears(A_BIG_TRAMPLER, [any_of(5, 2, 1), None], 0, [Fate::Marked(4), Fate::Marked(1), Fate::Dead]));
    trample_over_two_blockers_deals_nothing_to_the_player_with_less_than_lethal_to_the_second: a_double_block(by_two_bears(A_BIG_TRAMPLER, [any_of(5, 2, 4), None], 0, [Fate::Marked(4), Fate::Dead, Fate::Marked(1)]));
    trample_counts_the_damage_already_marked_on_a_blocker: a_double_block(DoubleBlock {
        marked: [1, 1],
        ..by_two_bears(A_BIG_TRAMPLER, [any_of(5, 1, 1), at_least(1, 4, 1)], 3, [Fate::Marked(4), Fate::Dead, Fate::Dead])
    });
    trample_needs_no_damage_on_a_blocker_with_lethal_damage_marked: a_double_block(DoubleBlock {
        blockers: [with(&[Keyword::Indestructible]), A_BEAR],
        marked: [2, 0],
        ..by_two_bears(A_BIG_TRAMPLER, [any_of(5, 0, 0), at_least(2, 5, 2)], 3, [Fate::Marked(4), Fate::Marked(2), Fate::Dead])
    });
    trample_deals_all_its_second_damage_to_the_player_with_no_blocker_left: a_double_block(by_two_bears(Fighter { keywords: &[Keyword::Trample, Keyword::DoubleStrike], ..A_BIG_TRAMPLER }, [any_of(5, 2, 2), at_least(2, 3, 2)], 6, [UNHURT, Fate::Dead, Fate::Dead]));
    trample_in_the_second_step_needs_lethal_damage_only_on_the_blocker_left: a_double_block(DoubleBlock {
        blockers: [A_BEAR, A_WALL],
        asks: [[any_of(5, 2, 2), None], [None, at_least(3, 5, 3)]],
        ..by_two_bears(Fighter { keywords: &[Keyword::Trample, Keyword::DoubleStrike], ..A_BIG_TRAMPLER }, [None; 2], 2, [Fate::Marked(2), Fate::Dead, Fate::Dead])
    });
    trample_with_deathtouch_needs_one_damage_on_each_of_two_blockers: a_double_block(DoubleBlock {
        blockers: [A_WALL; 2],
        ..by_two_bears(Fighter { keywords: &[Keyword::Trample, Keyword::Deathtouch], ..A_BIG_TRAMPLER }, [any_of(5, 1, 1), at_least(1, 4, 1)], 3, [Fate::Marked(4), Fate::Dead, Fate::Dead])
    });
}

/// The first player's end step, each player passing with the stack
/// empty. The turn ends: in the cleanup step the damage marked on every
/// permanent is removed and the effects that last until end of turn end
/// (CR 514.2), and no player receives priority (514.3); the mana in a
/// pool is lost as the step it was added in ends (500.4); the next turn
/// is the second player's (500.7), in whose untap step their permanents
/// untap (502.3), their creatures are no longer new this turn (302.6)
/// and their land play is theirs again (305.2), and no player receives
/// priority (502.4); and the game comes to that player's upkeep with
/// priority theirs (503.1). The first player's tapped creature stays
/// tapped: it is not its controller's untap step. Nothing else of the
/// game has changed.
fn the_turn_ends((): ()) {
    let (mut registry, mut state) = a_table();
    let mine = a_fighter(&mut state, &mut registry, 0, Fighter { tapped: true, ..A_BEAR });
    // An effect that lasts until end of turn has given it flying.
    state.until_end_of_turn.push(crate::state::TemporaryEffect::GrantKeyword { target: mine, keyword: Keyword::Flying });
    let theirs = a_fighter(&mut state, &mut registry, 1, Fighter { tapped: true, sick: true, ..A_WALL });
    state.get_object_mut(mine).expect("just created").damage_marked = 1;
    state.get_object_mut(theirs).expect("just created").damage_marked = 3;
    state.players[0].mana_pool.add(ManaType::Colorless, 2);
    state.players[1].land_plays_remaining = 0;
    state.creature_died_this_turn = true;
    state.active_player = PlayerId(0);
    state.step = Step::EndStep;
    state.priority_player = Some(PlayerId(0));
    let mut expected = everything(&state, &registry);
    assert!(state.has_keyword(mine, Keyword::Flying, &registry));

    the_step_ends(&mut state, &registry, Step::Cleanup);
    // Cleanup is done, and nobody has priority in it.
    assert!(state.priority_player.is_none() && state.awaiting_action.is_none());
    to_the_next_decision(&mut state, &registry);

    assert!(!state.has_keyword(mine, Keyword::Flying, &registry));
    expected.turn += 1;
    expected.active = PlayerId(1);
    expected.step = Step::Upkeep;
    expected.priority = Some(PlayerId(1));
    expected.of(mine).damage = 0;
    *expected.of(theirs) = Seen { tapped: false, sick: false, damage: 0, ..*expected.of(theirs) };
    expected.players[0].mana = 0;
    expected.players[1].land_plays = 1;
    expected.effects_until_end_of_turn = 0;
    expected.a_creature_died = false;
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// The first player's upkeep, each player passing with the stack empty.
/// In a turn that is not the game's first the draw step follows, and as
/// it begins the active player draws the top card of their library (CR
/// 504.1); in the first turn of a two-player game the player on the play
/// has no draw step and the first main phase follows (103.7a). The mana
/// left in a pool is lost as the upkeep ends (500.4). Priority is the
/// active player's, and nothing else of the game has changed.
fn the_upkeep_ends(first_turn: bool) {
    let (mut registry, mut state) = a_table();
    a_library(&mut state, &mut registry, 0, 2);
    a_library(&mut state, &mut registry, 1, 1);
    state.players[1].mana_pool.add(ManaType::Green, 1);
    state.is_first_turn = first_turn;
    state.active_player = PlayerId(0);
    state.step = Step::Upkeep;
    state.priority_player = Some(PlayerId(0));
    let mut expected = everything(&state, &registry);

    the_step_ends(&mut state, &registry, if first_turn { Step::PrecombatMain } else { Step::Draw });

    expected.step = state.step;
    expected.players[1].mana = 0;
    if !first_turn {
        expected.takes_the_top_card(0, Zone::Hand);
    }
    assert!(state.priority_player == Some(PlayerId(0)) && state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// The first player's end step with eight cards in their hand, each
/// player passing. As the cleanup step begins the engine asks the active
/// player to discard down to seven (CR 514.1) before anything else of
/// the step is done; answered with one card, that card is in their
/// graveyard, the seven are still in their hand, and the turn goes on to
/// the second player's upkeep. Nothing else of the game has changed.
fn the_hand_is_discarded_to_seven((): ()) {
    let (mut registry, mut state) = a_table();
    let mut hand = [ObjectId(0); 8];
    for slot in &mut hand {
        *slot = a_card_of(&mut state, &mut registry, A_CREATURE_CARD, 0, Zone::Hand);
    }
    state.active_player = PlayerId(0);
    state.step = Step::EndStep;
    state.priority_player = Some(PlayerId(0));
    let mut expected = everything(&state, &registry);

    the_step_ends(&mut state, &registry, Step::Cleanup);
    assert!(matches!(state.awaiting_action, Some(AwaitingAction::DiscardToHandSize { player, discard_count: 1 }) if player == PlayerId(0)));
    let discard = Action::DiscardCards { cards: vec![hand[3]] };
    play(&mut state, &registry, &discard);
    assert!(state.awaiting_action.is_none());
    to_the_next_decision(&mut state, &registry);

    expected.is_buried(hand[3], 0);
    expected.turn += 1;
    expected.active = PlayerId(1);
    expected.step = Step::Upkeep;
    expected.priority = Some(PlayerId(1));
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state, discard));
}

// The turn outside combat (CR 500-514).
through_the_stack! {
    turn_the_end_step_ends_through_cleanup_and_untap_into_the_next_players_upkeep: the_turn_ends(());
    turn_the_draw_step_draws_the_active_player_a_card: the_upkeep_ends(false);
    turn_the_player_on_the_play_has_no_draw_step_in_the_first_turn: the_upkeep_ends(true);
    turn_a_hand_of_eight_is_discarded_to_seven_in_the_cleanup_step: the_hand_is_discarded_to_seven(());
}

// Hexproof is of targeting, not of combat (CR 702.11b).
through_the_stack! {
    hexproof_is_not_the_target_of_an_opponents_spell: hexproof((false, Box::new(DoomBlade)));
    hexproof_is_the_target_of_its_controllers_own_spell: hexproof((true, Box::new(GiantGrowth)));
}
