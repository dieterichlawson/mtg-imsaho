//! Loops the players' own choices keep going (CR 733.3).
//!
//! "Sometimes a loop can be fragmented, meaning that each player involved in
//! the loop performs an independent action that results in the same game
//! state being reached multiple times. If that happens, the active player
//! (or, if the active player is not involved in the loop, the first player
//! in turn order who is involved) must then make a different game choice so
//! the loop does not continue."
//!
//! The game loop keeps a [`Loops`]: each choice there has been, with the
//! position it was made in. Where a position comes back, what was chosen
//! since the last time is the loop, the players who chose to do something in
//! it are those involved, and the one the rule names is not offered again
//! what they chose there before ([`LegalActions::not_again`]).
//!
//! Three Fiend Hunters are the loop of this pool that two players make: each
//! returns as the one that exiled it is exiled, and exiles the next. A
//! Zombie that returns itself to its owner's hand, cast for nothing and too
//! small to live, is one that a player makes alone.
//!
//! No player is made to act (CR 733.5): passing priority, and declining what
//! an effect lets a player do, are never taken from anyone, and a player who
//! did nothing else in the loop is not involved in it. Nor is a player's last
//! answer taken: one whose every answer has led back is not one who can end
//! the loop there, and the rule asks the next.
//!
//! A loop of nothing but mandatory actions, which is a draw (CR 104.4b), is
//! not looked for: no cards of the pool make one.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{Debug, Write};

use super::LegalActions;
use crate::actions::{Action, CastTargetSpec, CombatPrompt, ResolvedChoice, Target};
use crate::ids::{ObjectId, PlayerId};
use crate::state::{AwaitingAction, GameObject, GameState, ResolutionChoiceKind, StackEntry, TemporaryEffect};
use crate::triggers::{PendingTrigger, TriggerSource};
use crate::types::Zone;

/// The choices made in a game so far, each with the position it was made in.
///
/// Kept by the game loop and not by [`GameState`]: it is about how the game
/// came to be where it is and nothing of the game itself. A game resumed
/// from a save has forgotten it, and goes round a loop once more before the
/// loop is ended.
#[derive(Default)]
pub(crate) struct Loops {
    /// The last choice, its position not yet read: that is done once another
    /// choice has followed, or once the game looks at a glance as it did.
    last: Option<Unread>,
    /// The choices, in the order they were made.
    taken: Vec<Taken>,
    /// Where in `taken` the last choice made at each position is.
    latest: BTreeMap<u64, usize>,
    /// What each position in `taken` looks like at a glance.
    glances: BTreeSet<Glance>,
    /// What a player is not to choose again, at each position where there is
    /// such a thing. A position says whose choice it is.
    not_again: BTreeMap<u64, Vec<Again>>,
    /// Where everything on offer has led back.
    exhausted: BTreeSet<u64>,
    /// The position now, if it has been read, and what is not on offer in it.
    here: Option<(Position, Vec<u64>)>,
}

/// A choice and the game it was made in, as they were.
struct Unread {
    before: GameState,
    who: PlayerId,
    action: Action,
    legal: LegalActions,
    here: Option<Position>,
}

/// A choice to do something: to cast, to activate, to say yes, to name this
/// one and not that one.
struct Taken {
    position: u64,
    who: PlayerId,
    /// What was chosen ([`Position::key`]).
    key: u64,
    action: Action,
    /// Whether anything else was on offer.
    could_differ: bool,
    /// How many actions the game had seen ([`GameState::submit_seq`]).
    seq: u64,
}

/// A choice that led back to where it was made.
struct Again {
    key: u64,
    action: Action,
}

impl Loops {
    /// Take out of `legal`, what `who` is offered in `state`, what they are
    /// not to choose again (CR 733.3), saying so where a player reads it.
    /// The line for the game's log, the first time.
    pub(crate) fn leave_out(&mut self, state: &GameState, who: PlayerId, legal: &mut LegalActions) -> Option<String> {
        self.here = None;
        // One action further on is no loop.
        let last = self.last.as_ref().filter(|l| state.submit_seq > l.before.submit_seq + 1);
        if last.is_none() && self.glances.is_empty() {
            return None;
        }
        let glance = Glance::of(state);
        if !self.glances.contains(&glance) && last.is_none_or(|l| Glance::of(&l.before) != glance) {
            return None;
        }
        self.read_last();
        let here = Position::of(state);
        let more = self.come_back(&here, state);
        let mut left = Vec::new();
        let mut line = None;
        if let Some(again) = self.not_again.get(&here.hash) {
            if let Some(what) = leave_out(state, who, legal, &here, again) {
                left = again.iter().map(|a| a.key).collect();
                line = more.then(|| format!("p{} has been here before, and may not choose what led back here again \
                    (CR 733.3): {what}", who.0));
            } else {
                self.exhausted.insert(here.hash);
            }
        }
        self.here = Some((here, left));
        line
    }

    /// Whether `action` is what the player is not to choose again here. No
    /// row of a menu is, those being left out of it; this is for an answer
    /// the player builds: a set of cards, how an X is paid for, an attack.
    pub(crate) fn refuses(&self, action: &Action) -> bool {
        self.here.as_ref().is_some_and(|(here, left)| !left.is_empty() && left.contains(&here.key(action)))
    }

    /// `who`, offered `legal` in the game `before`, chose `action`, and the
    /// game is `after`.
    pub(crate) fn chose(&mut self, before: GameState, after: &GameState, who: PlayerId, action: &Action, legal: LegalActions) {
        let begun = |s: &GameState| s.pending_spell_cast.is_some() || s.pending_ability_effect.is_some();
        if begun(&before) && !begun(after) && after.stack_puts == before.stack_puts {
            // The cast or the activation is taken back (CR 734.1), and with
            // it every choice made in it: this is no position come back to,
            // and the player may do the same again (734.2).
            self.read_last();
            while let Some(t) = self.taken.pop() {
                if matches!(t.action, Action::CastSpell { .. } | Action::ActivateAbility { .. }) {
                    break;
                }
            }
            self.latest.retain(|_, i| *i < self.taken.len());
        } else if does_something(action) {
            self.read_last();
            let here = self.here.take().map(|(here, _)| here);
            self.last = Some(Unread { before, who, action: action.clone(), legal, here });
        }
    }

    /// Read the position of the last choice, and keep the choice.
    fn read_last(&mut self) {
        let Some(Unread { before, who, action, legal, here }) = self.last.take() else { return };
        let here = here.unwrap_or_else(|| Position::of(&before));
        self.latest.insert(here.hash, self.taken.len());
        self.glances.insert(Glance::of(&before));
        self.taken.push(Taken {
            position: here.hash,
            who,
            key: here.key(&action),
            action,
            could_differ: could_differ(&here, &legal),
            seq: before.submit_seq,
        });
    }

    /// The game stands at `here`: if it has before, the loop is what was
    /// chosen since, and what was chosen here may be what is not to be again.
    /// Whether it is, and was not before.
    fn come_back(&mut self, here: &Position, state: &GameState) -> bool {
        let Some(there) = self.latest.get(&here.hash).and_then(|&i| self.taken.get(i..)) else { return false };
        let Some(then) = there.first().filter(|t| state.submit_seq > t.seq + 1) else { return false };
        let involved = |p: PlayerId| there.iter()
            .any(|t| t.who == p && t.could_differ && !self.exhausted.contains(&t.position));
        let players = state.players.len();
        let first = (0..players)
            .map(|i| state.players[(usize::from(state.active_player.0) + i) % players].id)
            .find(|&p| involved(p));
        if first != Some(then.who) || !then.could_differ || self.exhausted.contains(&here.hash) {
            return false;
        }
        let again = self.not_again.entry(here.hash).or_default();
        let more = !again.iter().any(|a| a.key == then.key);
        if more {
            again.push(Again { key: then.key, action: then.action.clone() });
        }
        more
    }
}

/// Whether `action` is a choice to do something. Passing priority and
/// declining are not, nor are the harness's moves, and a mulligan is over
/// before there is a loop to be in. Nor is adding mana: what the mana is for
/// is.
fn does_something(action: &Action) -> bool {
    match action {
        Action::PassPriority | Action::Concede | Action::PlayerConcedes { .. } | Action::Forfeit | Action::AbandonGame
        | Action::MulliganKeep | Action::MulliganMull | Action::BottomCards { .. }
        | Action::ActivateManaAbility { .. } => false,
        Action::PlayLand { .. } | Action::CastSpell { .. } | Action::ActivateAbility { .. }
        | Action::ActivateLoyaltyAbility { .. } | Action::DiscardCards { .. } => true,
        Action::DeclareAttackers { attackers, planeswalker_attacks } =>
            !attackers.is_empty() || !planeswalker_attacks.is_empty(),
        Action::DeclareBlockers { assignments } => !assignments.is_empty(),
        Action::ResolveChoice { choice } => match choice {
            ResolvedChoice::PayDecision(yes) | ResolvedChoice::YesNoDecision(yes) => *yes,
            ResolvedChoice::ChosenTarget(target) => target.is_some(),
            ResolvedChoice::ChosenTargetSet(targets) => !targets.is_empty(),
            ResolvedChoice::ChosenObjectSet(ids) | ResolvedChoice::ChosenExileSet(ids) => !ids.is_empty(),
            ResolvedChoice::ChosenCard(_) | ResolvedChoice::ChosenIndex(..) | ResolvedChoice::ChosenOrder(_)
            | ResolvedChoice::ChosenSubset(_) | ResolvedChoice::XFunding(_) => true,
            ResolvedChoice::CancelCast => false,
        },
    }
}

/// How many answers, up to `enough`, there are to what `legal` asks, two
/// that differ only in which of two objects just alike they name being one.
/// For an answer the player builds, whether to answer at all makes more than
/// any number.
fn answers(here: &Position, legal: &LegalActions, enough: usize) -> usize {
    if !legal.actions.is_empty() {
        let mut keys = BTreeSet::new();
        for a in legal.actions.iter().filter(|a| !matches!(a, Action::Concede | Action::PlayerConcedes { .. })) {
            if keys.len() >= enough {
                break;
            }
            keys.insert(here.key(a));
        }
        return keys.len();
    }
    let sets = |options: BTreeSet<u64>, n: usize, min: usize, max: usize| match min {
        0 => enough,
        // All there is to choose from, or some of what is all alike.
        _ if min == max && (n <= max || options.len() == 1) => 1,
        // And any set but one of two that are not alike.
        _ => 2,
    };
    let kinds = |ids: &[ObjectId]| ids.iter().map(|id| here.what(*id)).collect::<BTreeSet<u64>>();
    match (&legal.combat_prompt, &legal.set_prompt, &legal.resolution_prompt) {
        // Attacking with none, blocking with none.
        (Some(CombatPrompt::ChooseAttackers { must_attack, .. }), ..) => if must_attack.is_empty() { enough } else { 1 },
        (Some(CombatPrompt::ChooseBlockers { .. }), ..) => enough,
        (_, Some(set), _) => sets(kinds(&set.options), set.options.len(), set.min, set.max),
        (.., Some(ResolutionChoiceKind::ChooseObjectSet { options, min, max, .. })) =>
            sets(kinds(options), options.len(), *min, *max),
        // One of the two piles may hold any of them. The rest are asked
        // during a cast, which may be taken back instead.
        _ => enough,
    }
}

/// Whether `legal`, offered at `here`, held more than one choice.
fn could_differ(here: &Position, legal: &LegalActions) -> bool {
    matches!(legal.actions.first(), Some(Action::PassPriority)) || answers(here, legal, 2) > 1
}

/// Take `again` out of what `legal` offers, and say so: in words, what was
/// taken out. An offer of nothing else is left as it is.
fn leave_out(state: &GameState, who: PlayerId, legal: &mut LegalActions, here: &Position, again: &[Again]) -> Option<String> {
    if again.len() >= answers(here, legal, again.len() + 1) {
        return None;
    }
    if legal.actions.is_empty() {
        legal.not_again = again.iter().map(|a| a.action.clone()).collect();
    } else {
        let led_back = |a: &Action| {
            let key = here.key(a);
            again.iter().any(|b| b.key == key)
        };
        let (out, kept) = std::mem::take(&mut legal.actions).into_iter().partition(led_back);
        legal.actions = kept;
        legal.not_again = out;
        collapsed_as_offered(legal);
    }
    let what: Vec<String> = legal.not_again.iter().map(|a| in_words(state, who, a)).collect();
    let what = what.join("; ");
    let note = format!("the game has been here before, and you may not choose what led back here again (CR 733.3): {what}");
    let with = |s: &str| if s.is_empty() { note.clone() } else { format!("{s} ({note})") };
    legal.context = Some(with(legal.context.as_deref().unwrap_or("")));
    if let Some(kind) = &mut legal.resolution_prompt {
        let description = description_of(kind);
        *description = with(description);
    }
    Some(what)
}

/// The views the seats build their menus from, holding no more than the
/// actions the offer has left.
fn collapsed_as_offered(legal: &mut LegalActions) {
    let LegalActions { actions, castable_spells, activatable_abilities, resolution_prompt, .. } = legal;
    castable_spells.retain_mut(|spell| {
        let ways: Vec<&Vec<Target>> = actions.iter().filter_map(|a| match a {
            Action::CastSpell { object_id, targets, alternative_cost, .. }
                if *object_id == spell.object_id && *alternative_cost == spell.alternative_cost => Some(targets),
            _ => None,
        }).collect();
        if let CastTargetSpec::SingleTarget(targets) = &mut spell.target_spec {
            targets.retain(|t| ways.iter().any(|w| w.contains(t)));
        }
        !ways.is_empty()
    });
    activatable_abilities.retain_mut(|ability| {
        let ways: Vec<(&Vec<Target>, Option<ObjectId>)> = actions.iter().filter_map(|a| match a {
            Action::ActivateAbility { object_id, ability_index, targets, sacrifice, source_card_id, .. }
                if *object_id == ability.object_id && *ability_index == ability.ability_index
                    && *source_card_id == ability.source_card_id => Some((targets, *sacrifice)),
            _ => None,
        }).collect();
        ability.option_combos.retain(|o| ways.iter().any(|(t, s)| **t == o.targets && *s == o.sacrifice));
        ability.target_options.retain(|t| ways.iter().any(|(w, _)| w.contains(t)));
        !ways.is_empty()
    });
    let offered = |choice: ResolvedChoice| actions.contains(&Action::ResolveChoice { choice });
    match resolution_prompt {
        Some(ResolutionChoiceKind::ChooseTarget { options, .. }) =>
            options.retain(|t| offered(ResolvedChoice::ChosenTarget(Some(t.clone())))),
        Some(ResolutionChoiceKind::ChooseFromLibrary { options, .. }) =>
            options.retain(|&id| offered(ResolvedChoice::ChosenCard(id))),
        _ => {}
    }
}

/// The question a prompt puts to its player, which every seat shows.
fn description_of(kind: &mut ResolutionChoiceKind) -> &mut String {
    match kind {
        ResolutionChoiceKind::PayOrNot { description, .. }
        | ResolutionChoiceKind::ChooseTarget { description, .. }
        | ResolutionChoiceKind::YesNo { description, .. }
        | ResolutionChoiceKind::ChooseCardFromHand { description, .. }
        | ResolutionChoiceKind::ChooseFromLookedAt { description, .. }
        | ResolutionChoiceKind::ChooseFromLibrary { description, .. }
        | ResolutionChoiceKind::ChooseCardType { description, .. }
        | ResolutionChoiceKind::ChooseTriggerOrder { description, .. }
        | ResolutionChoiceKind::AssignCombatDamage { description, .. }
        | ResolutionChoiceKind::ChooseDamageEffect { description, .. }
        | ResolutionChoiceKind::DividePermanentsIntoPiles { description, .. }
        | ResolutionChoiceKind::ChoosePile { description, .. }
        | ResolutionChoiceKind::ChooseCardName { description, .. }
        | ResolutionChoiceKind::ChooseTargetSet { description, .. }
        | ResolutionChoiceKind::ChooseObjectSet { description, .. }
        | ResolutionChoiceKind::ChooseExileFromGraveyard { description, .. }
        | ResolutionChoiceKind::ChooseXFunding { description, .. } => description,
    }
}

/// A choice, as the player it is kept from is told of it.
fn in_words(state: &GameState, who: PlayerId, action: &Action) -> String {
    let target = |t: &Target| match t {
        Target::Object(id) => state.obj_name(*id),
        Target::Player(p) if *p == who => "you".to_string(),
        Target::Player(_) => "your opponent".to_string(),
        Target::Illegal => "nothing".to_string(),
    };
    let at = |targets: &[Target]| crate::engine::cards_flow::announced_targets_suffix(state, who, targets);
    let names = |ids: &[ObjectId]| ids.iter().map(|id| state.obj_name(*id)).collect::<Vec<_>>().join(", ");
    match action {
        Action::PlayLand { object_id } => format!("play {}", state.obj_name(*object_id)),
        Action::CastSpell { object_id, targets, .. } => format!("cast {}{}", state.obj_name(*object_id), at(targets)),
        Action::ActivateAbility { object_id, targets, .. } | Action::ActivateLoyaltyAbility { object_id, targets, .. } =>
            format!("activate {}{}", state.obj_name(*object_id), at(targets)),
        Action::DeclareAttackers { .. } => "the attack declared before".into(),
        Action::DeclareBlockers { .. } => "the blocks declared before".into(),
        Action::DiscardCards { cards } | Action::BottomCards { cards } => names(cards),
        Action::ResolveChoice { choice } => match choice {
            ResolvedChoice::PayDecision(_) => "pay".into(),
            ResolvedChoice::YesNoDecision(_) => "yes".into(),
            ResolvedChoice::ChosenTarget(Some(t)) => target(t),
            ResolvedChoice::ChosenCard(id) => state.obj_name(*id),
            ResolvedChoice::ChosenIndex(_, label) => label.clone(),
            ResolvedChoice::ChosenTargetSet(targets) => targets.iter().map(target).collect::<Vec<_>>().join(", "),
            ResolvedChoice::ChosenSubset(ids) | ResolvedChoice::ChosenObjectSet(ids)
            | ResolvedChoice::ChosenExileSet(ids) => names(ids),
            ResolvedChoice::ChosenOrder(_) | ResolvedChoice::XFunding(_) | ResolvedChoice::ChosenTarget(None)
            | ResolvedChoice::CancelCast => "the same answer as before".into(),
        },
        other => other.to_string(),
    }
}

/// What of a position is quickly read off it: a game that has never looked
/// like this at a glance has not been here.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Glance {
    step: u8,
    active: PlayerId,
    asked: Option<PlayerId>,
    a_question: bool,
    passes: u32,
    stack: usize,
    /// Life, and the cards in library and graveyard.
    players: Vec<(i32, usize, usize)>,
    /// Permanents, and those of them that are tapped.
    permanents: (usize, usize),
}

impl Glance {
    fn of(state: &GameState) -> Self {
        let mut permanents = (0, 0);
        for o in state.each_object().filter(|o| o.zone == Zone::Battlefield) {
            permanents.0 += 1;
            permanents.1 += usize::from(o.tapped);
        }
        Glance {
            step: state.step as u8,
            active: state.active_player,
            asked: state.player_to_act(),
            a_question: state.awaiting_action.is_some(),
            passes: state.consecutive_passes,
            stack: state.stack.len(),
            players: state.players.iter().map(|p| (p.life, p.library_order.len(), p.graveyard_order.len())).collect(),
            permanents,
        }
    }
}

/// A position: all that the players could tell it from another by, and all
/// that the rules would play it differently for.
///
/// Not the clock (turn numbers, timestamps, how often an object has changed
/// zones, how many actions there have been), the log, what has only passed,
/// or the order of a library, which nobody knows. And not which of the
/// game's objects is which: "nothing in the game cares" whether it is this
/// Fiend Hunter that holds that one or the other way round, so an object is
/// what it is and what it has to do with the others.
struct Position {
    hash: u64,
    /// What each object is, in id order.
    objects: Vec<(ObjectId, u64)>,
}

impl Position {
    fn of(state: &GameState) -> Self {
        let mut facts = Facts::default();
        let mut objects: Vec<(ObjectId, u64)> = state.each_object().map(|o| (o.id, object(o, state, &mut facts))).collect();
        game(state, &mut facts);
        // What an object has to do with the others, and those with others.
        for _ in 0..2 {
            let mut more = vec![0u64; objects.len()];
            for fact in &facts.0 {
                let whole = fact.of(&objects);
                for &(place, id) in &fact.about {
                    if let Ok(i) = objects.binary_search_by_key(&id, |o| o.0) {
                        more[i] = more[i].wrapping_add(mixed(whole, place as u64 + 1));
                    }
                }
            }
            for ((_, what), more) in objects.iter_mut().zip(more) {
                if more != 0 {
                    *what = mixed(*what, more);
                }
            }
        }
        let mut hash = facts.0.iter().map(|f| mixed(f.of(&objects), 2)).fold(0, u64::wrapping_add);
        for (_, what) in &objects {
            hash = hash.wrapping_add(mixed(*what, 1));
        }
        Position { hash, objects }
    }

    /// What the object `id` is, 0 for one that is gone.
    fn what(&self, id: ObjectId) -> u64 {
        self.objects.binary_search_by_key(&id, |o| o.0).map_or(0, |i| self.objects[i].1)
    }

    /// A choice made here: the same for two that differ in nothing but which
    /// of two objects just alike they name. How a cost is paid is no part of
    /// it, but for what is sacrificed or exiled.
    fn key(&self, action: &Action) -> u64 {
        let (said, order) = match action {
            Action::CastSpell { object_id, targets, sacrifice, exile_count, exile_ids, alternative_cost, tap_plan: _ } =>
                (format!("Cast {:?}", (object_id, targets, sacrifice, exile_count, exile_ids, alternative_cost)), true),
            Action::ActivateAbility { object_id, ability_index, targets, sacrifice, x_value, source_card_id, tap_plan: _ } =>
                (format!("Activate {:?}", (object_id, ability_index, targets, sacrifice, x_value, source_card_id)), true),
            other => (format!("{other:?}"), false),
        };
        Fact::read(&said, order).of(&self.objects)
    }
}

/// Facts of a position, each about any number of its objects.
#[derive(Default)]
struct Facts(Vec<Fact>);

impl Facts {
    /// A fact that names its objects in an order that matters.
    fn note(&mut self, what: std::fmt::Arguments<'_>) {
        self.0.push(Fact::read(&what.to_string(), true));
    }

    /// A fact in which a list of objects is what is in it.
    fn lists(&mut self, what: std::fmt::Arguments<'_>) {
        self.0.push(Fact::read(&what.to_string(), false));
    }
}

/// One fact: its words but for the objects, and the objects, each with its
/// place among the words.
struct Fact {
    words: u64,
    about: Vec<(usize, ObjectId)>,
}

impl Fact {
    /// Read `text`, in which an object is `ObjectId(12)`, as `Debug` writes
    /// it, or `#12`, as the game's own sentences do. Unless their order
    /// matters, those of one `[...]` have one place.
    fn read(text: &str, order: bool) -> Self {
        let mut words = Mixer::new();
        let mut about = Vec::new();
        let mut lists: Vec<usize> = Vec::new();
        let mut place = 0;
        let mut rest = text;
        while let Some(at) = rest.find(|c| matches!(c, '#' | '(' | '[' | ']')) {
            let (before, from) = rest.split_at(at);
            words.text(before);
            let digits = from[1..].bytes().take_while(u8::is_ascii_digit).count();
            let names_one = from.starts_with('#') || (from.starts_with('(') && before.ends_with("ObjectId"));
            let id = if names_one { from[1..=digits].parse().ok() } else { None };
            if let Some(id) = id {
                place += 1;
                about.push((lists.last().copied().filter(|_| !order).unwrap_or(place), ObjectId(id)));
                rest = &from[1 + digits..];
                continue;
            }
            if from.starts_with('[') {
                place += 1;
                lists.push(place);
            } else if from.starts_with(']') {
                lists.pop();
            }
            words.text(&from[..1]);
            rest = &from[1..];
        }
        words.text(rest);
        Fact { words: words.value(), about }
    }

    /// The fact with its objects being what `objects` says they are. One
    /// that is not there is gone, and nothing more is to be said of it.
    fn of(&self, objects: &[(ObjectId, u64)]) -> u64 {
        self.about.iter().fold(self.words, |sum, &(place, id)| {
            let what = objects.binary_search_by_key(&id, |o| o.0).map_or(0, |i| objects[i].1);
            sum.wrapping_add(mixed(what, place as u64 + 1))
        })
    }
}

/// What an object is by itself; what it has to do with others goes into
/// `facts`. Every field is named, so that a new one is put where it belongs.
fn object(o: &GameObject, state: &GameState, facts: &mut Facts) -> u64 {
    let GameObject {
        id, card_id, name, owner, controller, base_controller, zone, tapped, summoning_sick,
        attacked_on_turn, damage_marked, damaged_by, dealt_deathtouch_damage, power, toughness,
        colors, keywords, card_types, subtypes, targets, target_zone_changes, attached_to,
        attached_to_player, printed_as, copied_ability, is_token, is_legendary, cast_with_flashback,
        cast_from_zone, instance_oracle_text, instance_continuous_effects, card_state, counters,
        regeneration_shields, is_transformed, state_trigger_on_stack, x_value, chosen_mode,
        abilities_activated_this_turn, entering_copy_choice, token_face,
        // What it was when it last left the battlefield is asked by an
        // ability of it that is on the stack, and is said with that.
        last_controller: _, last_transformed: _, last_card_id: _, last_attached_to_player: _,
        // Counts: what matters is whether one has moved since something
        // else was, and that is said with the something else.
        zone_change_count: _, transforms: _,
    } = o;
    let mut h = Mixer::new();
    h.number(card_id.0.into());
    h.number(owner.0.into());
    h.number(*zone as u64);
    // A card in a library, a hand, a graveyard or exile is the card it is.
    if !matches!(zone, Zone::Battlefield | Zone::Stack) {
        return h.value();
    }
    h.text(name);
    h.number(controller.0.into());
    h.number(base_controller.0.into());
    for flag in [tapped, summoning_sick, dealt_deathtouch_damage, is_token, is_legendary, is_transformed,
        state_trigger_on_stack]
    {
        h.number(u64::from(*flag));
    }
    h.number(u64::from(*attacked_on_turn == Some(state.turn_number)));
    h.number(u64::from(*damage_marked));
    h.number(u64::from(*regeneration_shields));
    h.say(format_args!("{power:?} {toughness:?} {colors:?} {keywords:?} {card_types:?} {subtypes:?} {attached_to_player:?} \
        {printed_as:?} {copied_ability:?} {instance_oracle_text:?} {counters:?} {x_value:?} \
        {abilities_activated_this_turn:?} {token_face:?}"));
    if let Some(effects) = instance_continuous_effects {
        facts.note(format_args!("{id:?} has {effects:?}"));
    }
    if let Some(to) = attached_to {
        facts.note(format_args!("{id:?} on {to:?}"));
    }
    for by in damaged_by {
        facts.note(format_args!("{id:?} damaged by {by:?}"));
    }
    for (key, kept) in card_state.iter() {
        // A card keeps a number here as it keeps an object.
        match state.get_object(*kept).filter(|k| matches!(k.zone, Zone::Battlefield | Zone::Exile | Zone::Stack)) {
            Some(_) => facts.note(format_args!("{id:?} keeps {key} {kept:?}")),
            None => facts.note(format_args!("{id:?} keeps {key} {}", kept.0)),
        }
    }
    if *zone == Zone::Stack {
        facts.note(format_args!("{id:?} is cast {cast_with_flashback} {cast_from_zone:?} {chosen_mode:?} {entering_copy_choice:?} \
            at {targets:?} {:?}", still(state, targets, target_zone_changes)));
    }
    h.value()
}

/// Of each target, whether it is still the object it was when it was chosen
/// (CR 400.7).
fn still(state: &GameState, targets: &[Target], then: &[u32]) -> Vec<bool> {
    targets.iter().enumerate()
        .map(|(i, t)| crate::stack::zone_changes_of(state, std::slice::from_ref(t)).first() == then.get(i))
        .collect()
}

/// What of the game is about no single object, and what is on the stack.
/// Every field is named, so that a new one is put where it belongs.
fn game(state: &GameState, facts: &mut Facts) {
    let GameState {
        players, active_player, priority_player, step, stack, combat, end_of_combat_exiles, awaiting_action,
        combat_damage_step_pending, resolving_trigger_from_back_face, resolving_ability_activator, resolving_spell,
        resolving_ability, consecutive_passes, is_first_turn, events, until_end_of_turn, control_effects,
        creature_died_this_turn, day_night, num_spells_cast_this_turn, num_spells_cast_last_turn,
        pending_ability_effect, pending_spell_cast, trigger_event_index, legends_kept, pending_triggers,
        pending_entry_choices, pending_entry_controllers, pending_entry_batches, arriving_tokens, set_pt_effects,
        pending_trigger_pushes_ap, pending_trigger_pushes_nap, pending_damage, cleanup_repeat,
        last_activated_x_value, last_activated_sacrifice, last_activated_sacrifice_toughness,
        // Each is what it is by itself (`object`).
        objects: _,
        // The clock.
        next_object_id: _, turn_number: _, stack_puts: _, stack_puts_by: _, next_effect_timestamp: _, submit_seq: _,
        // What no player knows.
        rng_state: _,
        // What has happened.
        game_log: _, sba_check_starts: _,
        // Said with the ability that asks for it.
        ceased_tokens: _, departed: _,
        // Over before there is a loop, or once the game is.
        pending_mulligan_bottoms: _, mulligan_round_position: _, mulligans_declared: _, result: _, final_state: _,
        // The harness's.
        acting_by_description: _, observe_every_submit: _,
    } = state;
    for p in players {
        let crate::state::PlayerState {
            id, life, mana_pool, land_plays_remaining, lost, has_drawn_from_empty,
            // What is in each is an object; the order of a graveyard is
            // asked by no card, that of a library is known to nobody.
            library_order: _, graveyard_order: _,
            loss_reason: _, mulligan_count: _, mulligan_kept: _,
        } = p;
        facts.note(format_args!("{id:?} {life} {:?} {land_plays_remaining} {lost} {has_drawn_from_empty}", mana_pool.mana));
    }
    facts.note(format_args!("{active_player:?} {priority_player:?} {step:?} {combat_damage_step_pending} {consecutive_passes} \
        {is_first_turn} {creature_died_this_turn} {day_night:?} {cleanup_repeat}"));
    // What is asked of a number of spells is whether there was one, and
    // whether there were two (the Werewolves).
    for (when, cast) in [("this", num_spells_cast_this_turn), ("last", num_spells_cast_last_turn)] {
        for (p, n) in cast.iter().filter(|(_, n)| **n > 0) {
            facts.note(format_args!("{p:?} cast {} {when} turn", (*n).min(2)));
        }
    }
    for (i, entry) in stack.iter().enumerate() {
        on_the_stack(state, i, entry, facts);
    }
    if let Some(entry) = resolving_ability {
        on_the_stack(state, stack.len(), entry, facts);
        facts.note(format_args!("resolving {resolving_trigger_from_back_face:?} {resolving_ability_activator:?} \
            {last_activated_x_value:?} {last_activated_sacrifice:?} {last_activated_sacrifice_toughness:?}"));
    }
    if let Some(spell) = resolving_spell {
        facts.note(format_args!("resolving {spell:?}"));
    }
    for (when, waiting) in [("first", pending_trigger_pushes_ap), ("then", pending_trigger_pushes_nap), ("last", pending_triggers)] {
        for (i, t) in waiting.iter().enumerate() {
            triggered(state, format_args!("{when} {i}"), t, facts);
        }
    }
    match awaiting_action {
        // Its options in any order: they are in the order of the ids.
        Some(AwaitingAction::ResolutionChoice { player, source, choice }) => {
            facts.note(format_args!("{player:?} is asked by {source:?}"));
            facts.lists(format_args!("{choice:?}"));
        }
        Some(asked) => facts.note(format_args!("{asked:?}")),
        None => {}
    }
    if let Some(c) = combat {
        in_combat(c, facts);
    }
    // Control goes to the last effect of those that give it (CR 613.7).
    let mut gives: Vec<(u64, ObjectId, PlayerId, Option<(ObjectId, PlayerId)>)> = control_effects.iter()
        .map(|e| (e.timestamp, e.object, e.controller, Some((e.source, e.source_controller))))
        .collect();
    for effect in until_end_of_turn {
        match effect {
            TemporaryEffect::ChangeControl { target, controller, timestamp } =>
                gives.push((*timestamp, *target, *controller, None)),
            other => facts.note(format_args!("this turn {other:?}")),
        }
    }
    gives.sort_by_key(|(when, ..)| *when);
    for (i, (_, object, controller, by)) in gives.iter().enumerate() {
        let before = gives[..i].iter().filter(|(_, o, ..)| o == object).count();
        facts.note(format_args!("{object:?} given {before} {controller:?} {by:?}"));
    }
    let mut sizes: Vec<_> = set_pt_effects.iter().collect();
    sizes.sort_by_key(|e| e.timestamp);
    for (i, e) in sizes.iter().enumerate() {
        let before = sizes[..i].iter().filter(|b| b.object == e.object).count();
        facts.note(format_args!("{:?} is {before} {:?} {:?}", e.object, e.power, e.toughness));
    }
    // The rest is empty while a player has priority, and most of it always.
    let once: [(bool, &dyn Debug); 9] = [
        (end_of_combat_exiles.is_empty(), end_of_combat_exiles),
        (pending_ability_effect.is_none(), pending_ability_effect),
        (pending_spell_cast.is_none(), pending_spell_cast),
        (legends_kept.is_empty(), legends_kept),
        (pending_entry_choices.is_empty(), pending_entry_choices),
        (pending_entry_controllers.is_empty(), pending_entry_controllers),
        (pending_entry_batches.is_empty(), pending_entry_batches),
        (arriving_tokens.is_empty(), arriving_tokens),
        (pending_damage.is_empty(), pending_damage),
    ];
    for (i, (nothing, what)) in once.iter().enumerate() {
        if !nothing {
            facts.note(format_args!("{i} {what:?}"));
        }
    }
    // Events whose triggered abilities are still to be looked for.
    for (i, event) in events.iter().skip(*trigger_event_index).enumerate() {
        facts.note(format_args!("event {i} {event:?}"));
    }
}

fn in_combat(combat: &crate::state::CombatState, facts: &mut Facts) {
    let crate::state::CombatState {
        attackers, planeswalker_defenders, blocker_assignments, blocked_attackers, blocking_creatures,
        dealt_first_strike, any_attackers_declared, chosen_damage,
    } = combat;
    facts.note(format_args!("combat {any_attackers_declared}"));
    for (a, player) in attackers.iter() {
        facts.note(format_args!("{a:?} attacks {player:?}"));
    }
    for (a, walker) in planeswalker_defenders.iter() {
        facts.note(format_args!("{a:?} attacks {walker:?}"));
    }
    for (a, blockers) in blocker_assignments.iter() {
        for (i, b) in blockers.iter().enumerate() {
            facts.note(format_args!("{b:?} blocks {a:?} {i}"));
        }
    }
    for (what, which) in [("blocked", blocked_attackers), ("blocking", blocking_creatures), ("struck", dealt_first_strike)] {
        for id in which.iter() {
            facts.note(format_args!("{id:?} {what}"));
        }
    }
    for (a, amounts) in chosen_damage.iter() {
        facts.note(format_args!("{a:?} deals {amounts:?}"));
    }
}

/// What is on the stack, `place` from the bottom.
fn on_the_stack(state: &GameState, place: usize, entry: &StackEntry, facts: &mut Facts) {
    match entry {
        StackEntry::Spell(id) => facts.note(format_args!("stack {place} {id:?}")),
        StackEntry::Trigger(t) => triggered(state, format_args!("stack {place}"), t, facts),
        StackEntry::Ability {
            source_id, ability_index, behavior_card_id, targets, activator, x_value, target_requirement,
            target_zone_changes, sacrificed, sacrificed_toughness, loyalty, source_transforms, source_zone_changes, source_name,
            source_lost,
        } => {
            facts.note(format_args!("stack {place} {source_id:?} {ability_index} {behavior_card_id:?} {targets:?} {:?} {activator:?} \
                {x_value:?} {target_requirement:?} {sacrificed:?} {sacrificed_toughness:?} {loyalty} {source_name:?} {source_lost} {}",
                still(state, targets, target_zone_changes), its_source(state, *source_id, *source_zone_changes, *source_transforms)));
        }
    }
}

/// A triggered ability on the stack or on its way there.
fn triggered(state: &GameState, place: std::fmt::Arguments<'_>, trigger: &PendingTrigger, facts: &mut Facts) {
    let PendingTrigger { source, event, ordered } = trigger;
    let TriggerSource {
        id, card_id, controller, description, chosen_targets, target_zone_changes, from_back_face,
        source_transforms, source_zone_changes, named_zone_changes,
    } = source;
    let named = named_zone_changes.is_none_or(|then| event.names().and_then(|n| state.get_object(n))
        .is_some_and(|o| o.zone_change_count == then));
    facts.note(format_args!("{place} {id:?} {card_id:?} {controller:?} {description} {chosen_targets:?} {:?} {from_back_face} {named} \
        {ordered} {event:?} {}",
        still(state, chosen_targets, target_zone_changes), its_source(state, *id, *source_zone_changes, *source_transforms)));
}

/// What an ability can still ask of its source: whether it is the object it
/// was, and has turned over since, and what it last was if it is gone.
fn its_source(state: &GameState, id: ObjectId, zone_changes: Option<u32>, transforms: Option<u32>) -> String {
    let mut said = String::new();
    let now = state.get_object(id);
    let same = zone_changes.is_none_or(|then| now.is_some_and(|o| o.zone_change_count == then));
    let turned = transforms.is_some_and(|then| now.is_some_and(|o| o.transforms != then));
    let _ = write!(said, "{same} {turned}");
    if let Some(o) = now.filter(|o| o.zone != Zone::Battlefield) {
        let _ = write!(said, " was {:?} {} {:?} {:?} {:?}", o.last_controller, o.last_transformed, o.last_card_id,
            o.last_attached_to_player, o.card_state);
    }
    let stacked = zone_changes.or(now.map(|o| o.zone_change_count));
    for d in state.departed.iter().filter(|d| d.id == id && stacked.is_some_and(|n| n == d.zone_changes || n == d.zone_changes + 1)) {
        let crate::state::Departed {
            id: _, zone_changes, controller, is_token, name, card_types, subtypes, keywords, card_state, attached_to,
        } = d;
        // Which permanent, and whether that is the object it was on still.
        let on = attached_to.map(|(host, then)| (host, state.get_object(host).is_some_and(|o| o.zone_change_count == then)));
        let _ = write!(said, " left {} {controller:?} {is_token} {name} {card_types:?} {subtypes:?} {keywords:?} {card_state:?} {on:?}",
            stacked == Some(*zone_changes));
    }
    said
}

/// Two numbers as one, neither to be told from it.
fn mixed(a: u64, b: u64) -> u64 {
    let x = (a.rotate_left(23) ^ b).wrapping_add(0x9E37_79B9_7F4A_7C15);
    let x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// A hash of what is written to it. The same in every process: a game
/// replayed from its seed is to end its loops where it did.
struct Mixer(u64);

impl Mixer {
    fn new() -> Self {
        Mixer(0xCBF2_9CE4_8422_2325)
    }
    fn number(&mut self, n: u64) {
        self.0 = mixed(self.0, n);
    }
    fn text(&mut self, s: &str) {
        for b in s.bytes() {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3);
        }
    }
    fn say(&mut self, what: std::fmt::Arguments<'_>) {
        let _ = self.write_fmt(what);
    }
    fn value(&self) -> u64 {
        mixed(self.0, 0)
    }
}

impl Write for Mixer {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.text(s);
        Ok(())
    }
}
