//! Ranges of the rules of parts 701, 702, 705, 712 and 733-734 of the
//! Comprehensive Rules in force (effective November 6, 2026): each test
//! plays every combination its `every(...)` line states
//! (`common/every.rs`), through the engine's own game loop and with actions
//! the engine offers, and works out what the rule wants from the rule.
#[path = "common/every.rs"]
mod every;
mod common;

use common::*;
use every::every;
use mtg_engine::actions::{Action, CombatPrompt, ResolvedChoice, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine::{self, LegalActions};
use mtg_engine::events::GameEvent;
use mtg_engine::state::{AwaitingAction, ResolutionChoiceKind, StackEntry};
use mtg_engine::types::*;
use mtg_engine::view::GameView;
use std::rc::Rc;

thread_local! {
    /// The cards, made once for all the games of a test.
    static CARDS: Rc<CardRegistry> = Rc::new(registry());
}

/// A game played one decision at a time through the engine's loop.
#[derive(Clone)]
struct Game {
    state: GameState,
    reg: Rc<CardRegistry>,
}

impl Game {
    fn new(step: Step, active: PlayerId) -> Self {
        let mut state = game_at_step(step, active);
        state.observe_every_submit = true;
        Self { state, reg: CARDS.with(Rc::clone) }
    }

    fn put(&mut self, name: &str, who: PlayerId) -> ObjectId {
        named_permanent(&mut self.state, &self.reg, name, who)
    }
    fn lands(&mut self, name: &str, who: PlayerId, n: usize) {
        for _ in 0..n { self.put(name, who); }
    }
    fn hand(&mut self, name: &str, who: PlayerId) -> ObjectId {
        spell_in_hand(&mut self.state, &self.reg, name, who)
    }
    fn library(&mut self, name: &str, who: PlayerId, n: usize) -> Vec<ObjectId> {
        let ids = stock_library_with(&mut self.state, &self.reg, who, name, n);
        for id in &ids { self.state.get_object_mut(*id).unwrap().name = name.into(); }
        ids
    }
    fn graveyard(&mut self, name: &str, who: PlayerId) -> ObjectId {
        named_card_in_graveyard(&mut self.state, &self.reg, name, who)
    }

    /// Setup done: nothing that placing the board queued is an event of the game.
    fn start(&mut self) {
        self.state.forget_events();
        self.state.pending_triggers.clear();
        self.state.creature_died_this_turn = false;
        self.settle();
    }

    /// Run the loop up to the next decision and stop there.
    fn settle(&mut self) {
        engine::resume_game_loop(&mut self.state, &self.reg, |_, _, _| Action::AbandonGame);
    }

    /// `who` takes `action`, which must be offered to them now; the loop then
    /// runs to the next decision.
    fn act(&mut self, who: PlayerId, action: &Action) {
        let mut played = false;
        engine::resume_game_loop(&mut self.state, &self.reg, |s, p, legal| {
            if played { return Action::AbandonGame; }
            assert_eq!(p, who, "p{} is asked, not p{}, for {action:?}; awaiting {:?}",
                p.0, who.0, s.awaiting_action);
            assert!(legal.permits(action), "not offered to p{}: {action:?}; offered {:?}",
                p.0, legal.actions);
            played = true;
            action.clone()
        });
        assert!(played, "nobody was asked");
    }

    fn legal(&self) -> LegalActions { engine::legal_actions(&self.state, &self.reg) }

    fn holder(&self) -> PlayerId {
        assert!(self.state.awaiting_action.is_none(), "a prompt is open: {:?}", self.state.awaiting_action);
        self.state.priority_player.expect("someone has priority")
    }
    fn pass(&mut self) { let p = self.holder(); self.act(p, &Action::PassPriority); }

    /// Bring priority to `who` within this round.
    fn give_priority(&mut self, who: PlayerId) {
        if self.holder() != who { self.pass(); }
        assert_eq!(self.holder(), who);
    }

    /// Both players pass: the top of the stack resolves (up to its first question).
    fn resolve_top(&mut self) {
        assert!(!self.state.stack.is_empty(), "nothing to resolve\n{}", self.log());
        self.pass();
        if self.state.awaiting_action.is_none() { self.pass(); }
    }

    /// Cast `spell` at `targets`, as the engine offers it.
    fn cast(&mut self, who: PlayerId, spell: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        let legal = self.legal();
        let action = legal.actions.iter().find(|a| matches!(a,
            Action::CastSpell { object_id, targets: t, .. } if *object_id == spell && t.as_slice() == targets))
            .unwrap_or_else(|| panic!("{} at {targets:?} is not offered; offered {:?}\n{}",
                self.state.obj_name(spell), legal.actions, self.log())).clone();
        self.act(who, &action);
    }

    fn activation(&self, source: ObjectId, targets: &[Target]) -> Option<Action> {
        self.legal().actions.iter().find(|a| match a {
            Action::ActivateAbility { object_id, targets: t, .. }
            | Action::ActivateLoyaltyAbility { object_id, targets: t, .. } =>
                *object_id == source && t.as_slice() == targets,
            _ => false,
        }).cloned()
    }
    fn activate(&mut self, who: PlayerId, source: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        let action = self.activation(source, targets).unwrap_or_else(|| panic!(
            "no ability of {} at {targets:?}; offered {:?}", self.state.obj_name(source), self.legal().actions));
        self.act(who, &action);
    }

    fn prompt(&self) -> (PlayerId, ResolutionChoiceKind) {
        match &self.state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, choice, .. }) => (*player, choice.clone()),
            other => panic!("expected a question, got {other:?}\n{}", self.log()),
        }
    }
    fn answer(&mut self, choice: ResolvedChoice) {
        let (who, _) = self.prompt();
        self.act(who, &Action::ResolveChoice { choice });
    }
    fn choose(&mut self, target: ObjectId) {
        match self.prompt().1 {
            ResolutionChoiceKind::ChooseTarget { options, .. } =>
                assert!(options.contains(&Target::Object(target)), "{target:?} not among {options:?}"),
            other => panic!("expected a target to choose, got {other:?}"),
        }
        self.answer(ResolvedChoice::ChosenTarget(Some(Target::Object(target))));
    }

    /// Pass (declaring no attack and no block) until `step` has begun and
    /// `who` is asked something there.
    fn advance_to(&mut self, step: Step) {
        for _ in 0..200 {
            if self.state.step == step { return; }
            match &self.state.awaiting_action {
                Some(AwaitingAction::DeclareAttackers) => self.attack(&[]),
                Some(AwaitingAction::DeclareBlockers { .. }) => self.block(&[]),
                None => self.pass(),
                other => panic!("on the way to {step:?}: {other:?}"),
            }
        }
        panic!("never reached {step:?}");
    }
    /// On to the main phase of the next turn.
    fn next_main(&mut self) {
        let turn = self.state.turn_number;
        while self.state.turn_number == turn {
            match &self.state.awaiting_action {
                Some(AwaitingAction::DeclareAttackers) => self.attack(&[]),
                Some(AwaitingAction::DeclareBlockers { .. }) => self.block(&[]),
                None => self.pass(),
                other => panic!("on the way to the next turn: {other:?}"),
            }
        }
        self.advance_to(Step::PrecombatMain);
    }
    fn attack(&mut self, attackers: &[ObjectId]) {
        self.advance_to(Step::DeclareAttackers);
        let active = self.state.active_player;
        let defender = self.state.opponent(active);
        if let Some(CombatPrompt::ChooseAttackers { eligible, .. }) = self.legal().combat_prompt {
            for a in attackers { assert!(eligible.contains(a), "{a:?} may not attack"); }
        } else { panic!("no attack to declare: {:?}", self.state.awaiting_action); }
        self.act(active, &Action::DeclareAttackers {
            attackers: attackers.iter().map(|&a| (a, defender)).collect(), planeswalker_attacks: vec![] });
    }
    fn block(&mut self, blocks: &[(ObjectId, ObjectId)]) {
        self.advance_to(Step::DeclareBlockers);
        let defender = self.state.opponent(self.state.active_player);
        if let Some(CombatPrompt::ChooseBlockers { legal_blocks, .. }) = self.legal().combat_prompt {
            for (b, a) in blocks { assert!(legal_blocks[b].contains(a), "{b:?} may not block {a:?}"); }
        } else { panic!("no block to declare: {:?}", self.state.awaiting_action); }
        self.act(defender, &Action::DeclareBlockers { assignments: blocks.to_vec() });
    }

    fn zone(&self, id: ObjectId) -> Option<Zone> { self.state.get_object(id).map(|o| o.zone) }
    fn pt(&self, id: ObjectId) -> (i32, i32) {
        (self.state.effective_power(id, &self.reg).unwrap(), self.state.effective_toughness(id, &self.reg).unwrap())
    }
    fn named(&self, name: &str, who: PlayerId) -> Vec<ObjectId> {
        self.state.objects_in_id_order().iter()
            .filter(|o| o.zone == Zone::Battlefield && o.controller == who && self.state.name_of(o.id, &self.reg) == name)
            .map(|o| o.id).collect()
    }
    fn log(&self) -> String {
        self.state.game_log.iter().rev().take(40).rev().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}

fn obj(id: ObjectId) -> Target { Target::Object(id) }

impl Game {
    fn life(&self, who: PlayerId) -> i32 { self.state.get_player(who).life }
    fn has(&self, id: ObjectId, k: Keyword) -> bool { self.state.has_keyword(id, k, &self.reg) }
    fn name(&self, id: ObjectId) -> String { self.state.name_of(id, &self.reg) }
    /// The next decision of a turn in which nothing is done.
    fn pass_or_declare_nothing(&mut self) {
        match &self.state.awaiting_action {
            Some(AwaitingAction::DeclareAttackers) => self.attack(&[]),
            Some(AwaitingAction::DeclareBlockers { .. }) => self.block(&[]),
            None => self.pass(),
            other => panic!("{other:?}"),
        }
    }
    /// Everything on the stack resolves, no question on the way.
    fn resolve_all(&mut self) { while !self.state.stack.is_empty() { self.resolve_top(); } }
    /// The attackers each creature that may block may block.
    fn may_block(&self, blocker: ObjectId, attacker: ObjectId) -> bool {
        match self.legal().combat_prompt {
            Some(CombatPrompt::ChooseBlockers { legal_blocks, .. }) =>
                legal_blocks.get(&blocker).is_some_and(|a| a.contains(&attacker)),
            other => panic!("no block to declare: {other:?}"),
        }
    }
}

// ---------------------------------------------------------------------------
// CR 733.3: "Sometimes a loop can be fragmented, meaning that each player
// involved in the loop performs an independent action that results in the
// same game state being reached multiple times. If that happens, the active
// player (or, if the active player is not involved in the loop, the first
// player in turn order who is involved) must then make a different game
// choice so the loop does not continue."
// CR 733.5: "No player can be forced to perform an action that would end a
// loop other than actions called for by objects involved in the loop."
// ---------------------------------------------------------------------------

fn opponent(who: PlayerId) -> PlayerId { PlayerId(1 - who.0) }

/// What is left out of an offer the game loop made, everything else being in
/// it as the state alone has it, and the player being told.
fn offered_but(state: &GameState, reg: &CardRegistry, now: &LegalActions) -> Vec<Action> {
    let all = engine::legal_actions(state, reg);
    let (kept, out): (Vec<Action>, Vec<Action>) = all.actions.iter().cloned().partition(|a| now.actions.contains(a));
    assert_eq!(now.actions, kept, "the offer is what it would be, less some of it");
    assert_eq!(now.not_again, out, "and what it is less is said");
    assert_eq!(now.context.as_deref().is_some_and(|c| c.contains("CR 733.3")), !out.is_empty(), "{:?}", now.context);
    out
}

/// One Fiend Hunter after another exiles the one that holds the next, for as
/// long as its controller says yes. A fourth, killed on either player's
/// turn, lets the first of them go, so the player whose turn it is may own
/// all of the three, some, or none. Where there is another creature, each
/// Hunter's controller first chooses which of the two it aims at (CR
/// 603.3d), and exiling that one ends the loop as well as declining does: the
/// one who has to end it may not aim at the Hunter again, and may still
/// decline. They try to all the same, and it is not taken.
///
/// What the position is at each question is worked out here: which of the
/// three has entered, which it may exile and which that one has exiled, each
/// being the card of its owner that it is (CR 400.7: a card that comes back
/// is a new object, and one Fiend Hunter of a player's is like another),
/// and whether each has been its controller's since their turn began (CR
/// 302.6).
#[test]
fn a_loop_of_fiend_hunters_is_ended_by_the_player_the_rule_names() {
    every("three Fiend Hunters that let each other go, each owned by either player, on either player's turn, \
        with no other creature or one of either player's, and each answer to each \"you may\"",
        |e| {
            let owners = [e.one(&[P0, P1]), e.one(&[P0, P1]), e.one(&[P0, P1])];
            let active = e.one(&[P0, P1]);
            let besides = e.one(&[None, Some(P0), Some(P1)]);
            let [enters, holder, held] = owners;
            let mut g = Game::new(Step::PrecombatMain, holder);
            let ids = [g.put("Fiend Hunter", enters), g.hand("Fiend Hunter", holder), g.put("Fiend Hunter", held)];
            let fourth = g.hand("Fiend Hunter", holder);
            let besides = besides.map(|who| g.put("Kalonian Tusker", who));
            g.lands("Plains", holder, 6);
            let kill = g.hand("Victim of Night", active);
            g.lands("Swamp", active, 2);
            for who in [P0, P1] { g.library("Forest", who, 5); }
            g.start();
            for (hunter, exiles) in [(ids[1], ids[2]), (fourth, ids[0])] {
                g.cast(holder, hunter, &[]);
                g.resolve_top();
                while g.state.awaiting_action.is_none() { g.pass(); }
                if g.state.stack.is_empty() { g.choose(exiles); }
                while g.state.awaiting_action.is_none() { g.pass(); }
                g.choose(exiles);
                g.resolve_all();
                assert_eq!(g.zone(exiles), Some(Zone::Exile), "{}", g.log());
            }
            if active != holder { g.next_main(); }
            let began = |who: PlayerId| if who == active { g.state.turn_number } else { g.state.turn_number - 1 };
            let since = [began(P0), began(P1)];
            let now = g.state.turn_number;
            // The turn each came under its controller's control.
            let mut entered = [now, if active == holder { now } else { now - 1 }, now];
            g.cast(active, kill, &[obj(fourth)]);

            // From here the game runs in one piece, as it does for players.
            // The three, by their places: who has entered, whom they may
            // exile, and whom that one holds.
            let mut place = [0, 1, 2];
            // Whom the one that has entered aims at, once that is settled.
            let mut aimed: Option<ObjectId> = None;
            // Who was asked, at what position.
            let mut been: Vec<(PlayerId, String)> = Vec::new();
            let mut asked_again = false;
            // Whether the one who may not choose the Hunter again has tried.
            let mut tried = false;
            // What was exiled by the answer that ended it.
            let mut ended: Option<Option<ObjectId>> = None;
            g.state.observe_every_submit = false;
            let Game { state, reg } = &mut g;
            engine::resume_game_loop(state, reg, |s, p, legal| {
                let out = offered_but(s, reg, legal);
                if ended.is_some() && s.stack.is_empty() && !matches!(s.awaiting_action, Some(AwaitingAction::ResolutionChoice { .. })) {
                    // The turn goes on, to the attack of the other creature
                    // if there is nothing to do before it.
                    return Action::AbandonGame;
                }
                if s.awaiting_action.is_none() {
                    assert!(out.is_empty(), "{out:?}");
                    assert_eq!(ended, None, "nothing goes on once one of them has chosen otherwise");
                    return Action::PassPriority;
                }
                let [a, b, c] = place;
                assert_eq!(p, owners[a], "the one that entered asks its controller");
                assert_eq!((s.get_object(ids[a]).unwrap().zone, s.get_object(ids[b]).unwrap().zone, s.get_object(ids[c]).unwrap().zone),
                    (Zone::Battlefield, Zone::Battlefield, Zone::Exile));
                assert_eq!(ended, None, "and nobody is asked again: {:?}", s.awaiting_action);
                let exile = |id: ObjectId| Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(obj(id))) };
                let no = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(None) };
                // With one creature to aim at, it is aimed at.
                let aim = aimed.or(if besides.is_none() { Some(ids[b]) } else { None });
                let all = match (aim, besides) {
                    (None, Some(other)) => vec![exile(ids[b]), exile(other)],
                    (Some(at), _) => vec![exile(at), no.clone()],
                    (None, None) => unreachable!(),
                };
                let sick = |h: usize| entered[h] >= since[usize::from(owners[h].0)];
                let position = format!("{:?} {} by {:?} {} holding {:?}, aimed at a Hunter: {:?}", owners[a], sick(a), owners[b], sick(b),
                    owners[c], aim.map(|at| at == ids[b]));
                // The loop is what has been since the game was last here, and
                // everyone asked in it chose the Hunter that holds the next.
                let named = been.iter().rposition(|(_, q)| *q == position).map(|i| {
                    let involved = |who: PlayerId| been[i..].iter().any(|(q, _)| *q == who);
                    if involved(active) { active } else { opponent(active) }
                });
                let again = named == Some(p);
                let may: Vec<Action> = all.into_iter().filter(|answer| !again || *answer != exile(ids[b])).collect();
                assert_eq!(legal.actions, may, "{been:#?}");
                asked_again |= again;
                assert!(been.len() < 17, "the loop goes on: {been:#?}");
                // An answer that is not on offer is no answer, and the same is
                // asked again.
                tried = again && !tried;
                if tried { return exile(ids[b]); }
                let answer = e.one(&may);
                been.push((p, position));
                match aim {
                    None => aimed = if answer == exile(ids[b]) { Some(ids[b]) } else { besides },
                    Some(at) => {
                        aimed = None;
                        if answer == no { ended = Some(None); }
                        else if at != ids[b] { ended = Some(besides); }
                        else {
                            place = [c, a, b];
                            entered[c] = now;
                        }
                    }
                }
                answer
            });
            // The last to enter exiles the other creature or nothing, and the
            // rest stay as they were.
            let [a, b, c] = place;
            let exiled = ended.expect("someone chose otherwise");
            assert_eq!(besides.map(|id| g.zone(id)), besides.map(|id| Some(if exiled == Some(id) { Zone::Exile } else { Zone::Battlefield })));
            assert_eq!([a, b, c].map(|h| g.zone(ids[h])), [Some(Zone::Battlefield), Some(Zone::Battlefield), Some(Zone::Exile)]);
            assert_eq!([a, b, c].map(|h| g.state.get_object(ids[h]).unwrap().controller), [a, b, c].map(|h| owners[h]));
            assert_eq!(g.zone(fourth), Some(Zone::Graveyard));
            assert_eq!([P0, P1].map(|p| g.life(p)), [20, 20]);
            let told = g.state.game_log.iter().filter(|l| l.message.contains("CR 733.3")).count();
            assert_eq!(told, usize::from(asked_again), "the log says so, once\n{}", g.log());
        });
}

/// What else is on the battlefield as the Ghoulraiser goes round, and what
/// each of its deaths does there.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Watches {
    /// Unruly Mob: "Whenever another creature you control dies, put a +1/+1
    /// counter on this creature."
    Mob,
    /// Falkenrath Noble: "Whenever this creature or another creature dies,
    /// target player loses 1 life and you gain 1 life."
    Noble,
    /// Selhoff Occultist: "Whenever this creature or another creature dies,
    /// target player mills a card."
    Occultist,
}

/// Rooftop Storm lets a Ghoulraiser be cast for nothing, two Heartless
/// Summonings kill it as it enters (and take the {1} off its cost where there
/// is no Storm, leaving {B}{B}), and dying it is a Zombie card for its own
/// ability to return, at random among the Zombie cards there are. What the
/// position is, is which cards are in hand, in the graveyard and in each
/// library, how many spells were cast this turn (none, one, or more, which is
/// all that anything asks), both players' life, which lands are tapped, and
/// what counters an Unruly Mob has. Where a death or the cast changes one of
/// these each time, no position comes back and nothing may be taken from
/// them, until there is no more to change: an Occultist's opponent has five
/// cards to mill and no more.
#[test]
fn a_loop_a_player_makes_alone_is_ended_by_them_and_no_other() {
    use Watches::*;
    every("a Ghoulraiser cast for nothing, or for two of six Swamps each time, that dies and returns a Zombie card, for \
        either player, with one or two Zombie cards to return, five states of the random numbers, and none of Unruly Mob, \
        Falkenrath Noble and Selhoff Occultist there or one of them, of either player's",
        |e| {
            const MOST: u32 = 9;
            let who = e.one(&[P0, P1]);
            let watcher = e.one(&[None, Some(Mob), Some(Noble), Some(Occultist)]).map(|w| (w, e.one(&[who, opponent(who)])));
            let (corpse, storm) = (e.yes(), e.yes());
            let mut g = Game::new(Step::PrecombatMain, who);
            let raiser = g.hand("Ghoulraiser", who);
            for _ in 0..2 { g.put("Heartless Summoning", who); }
            if storm { g.put("Rooftop Storm", who); } else { g.lands("Swamp", who, 6); }
            let watching = watcher.map(|(w, p)| {
                let id = g.put(match w { Mob => "Unruly Mob", Noble => "Falkenrath Noble", Occultist => "Selhoff Occultist" }, p);
                // The Summonings are of its creatures too.
                g.state.add_counters(id, CounterType::PlusOnePlusOne, 4);
                id
            });
            if corpse { g.graveyard("Walking Corpse", who); }
            // Something else to do, so that a turn is not passed for them.
            g.hand("Geistflame", who);
            g.lands("Mountain", who, 1);
            for p in [P0, P1] { g.library("Forest", p, 5); }
            g.state.rng_state = u64::try_from(e.of(5)).unwrap() * 1_000_003;
            g.start();
            g.state.observe_every_submit = false;

            let mut casts: u32 = 0;
            let mut been = std::collections::BTreeSet::new();
            let mut ended = false;
            let step = g.state.step;
            let Game { state, reg } = &mut g;
            engine::resume_game_loop(state, reg, |s, p, legal| {
                let out = offered_but(s, reg, legal);
                if s.step != step { return Action::AbandonGame; }
                if s.awaiting_action.is_some() {
                    // The order of the watcher's trigger and the Ghoulraiser's
                    // own, and the player it targets, its controller's
                    // opponent: nothing returns to a position here.
                    let (w, theirs) = watcher.expect("nothing else asks");
                    assert!(out.is_empty() && p == theirs, "{:?}", s.awaiting_action);
                    let at = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(Target::Player(opponent(theirs)))) };
                    return if w != Mob && legal.actions.contains(&at) { at } else { legal.actions[0].clone() };
                }
                if p != who || !s.stack.is_empty() {
                    assert!(out.is_empty(), "{out:?}");
                    return Action::PassPriority;
                }
                if s.get_object(raiser).unwrap().zone != Zone::Hand {
                    // The other Zombie was returned instead.
                    assert!(corpse && out.is_empty(), "{:?}\n{:#?}", s.awaiting_action, s.game_log);
                    ended = true;
                    return Action::AbandonGame;
                }
                // What each cast before this one has changed.
                let changed = match watcher {
                    Some((Mob, p)) if p == who => casts,
                    Some((Noble, _)) => casts,
                    Some((Occultist, _)) => casts.min(5),
                    _ => 0,
                };
                let swamps = if storm { 0 } else { 2 * casts };
                let position = (casts.min(2), changed, swamps);
                let again = !been.insert(position);
                let cast = |a: &Action| matches!(a, Action::CastSpell { object_id, .. } if *object_id == raiser);
                let offer = legal.actions.iter().find(|a| cast(a)).cloned();
                assert_eq!(offer.is_some(), !again && swamps < 6, "after {casts} casts");
                assert_eq!(out.iter().filter(|a| cast(a)).count(), out.len(), "nothing else is taken from them");
                assert_eq!(out.is_empty(), !again, "after {casts} casts");
                match offer {
                    Some(cast) if casts < MOST => { casts += 1; cast }
                    _ => { ended = true; Action::AbandonGame }
                }
            });
            assert!(ended, "{}", g.log());
            let deaths = i32::try_from(casts).unwrap();
            let counters = watching.map_or(0, |id| counters_of(&g.state, id, CounterType::PlusOnePlusOne));
            let life = |p: PlayerId| 20 + match watcher { Some((Noble, theirs)) => if p == theirs { deaths } else { -deaths }, _ => 0 };
            let milled = |p: PlayerId| match watcher { Some((Occultist, theirs)) if p != theirs => casts.min(5), _ => 0 };
            assert_eq!(counters, match watcher { None => 0, Some((Mob, p)) if p == who => 4 + casts, _ => 4 }, "a death each time");
            assert_eq!([P0, P1].map(|p| g.life(p)), [P0, P1].map(life), "{}", g.log());
            assert_eq!([P0, P1].map(|p| g.library_of(p).len()), [P0, P1].map(|p| 5 - milled(p) as usize), "{}", g.log());
        });
}

/// The same Ghoulraiser beside a Selhoff Occultist with no card left to mill:
/// the loop then has choices in it that nobody may decline, which player mills
/// and, both abilities being one player's, which goes on the stack first. Of
/// these too what led back is taken from the player whose loop it is, and from
/// nobody else, there is always something left to answer, and the loop ends.
#[test]
fn a_choice_in_a_loop_that_cannot_be_declined_is_made_otherwise() {
    let taken = std::cell::Cell::new(0);
    every("a Ghoulraiser cast for nothing that dies and returns itself, beside a Selhoff Occultist of either player's, with no \
        card in either library; for either player; each order of the two abilities, and each player to mill a card, each time",
        |e| {
            let (who, theirs) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
            let mut g = Game::new(Step::PrecombatMain, who);
            let raiser = g.hand("Ghoulraiser", who);
            for _ in 0..2 { g.put("Heartless Summoning", who); }
            g.put("Rooftop Storm", who);
            let occultist = g.put("Selhoff Occultist", theirs);
            g.state.add_counters(occultist, CounterType::PlusOnePlusOne, 4);
            g.hand("Geistflame", who);
            g.lands("Mountain", who, 1);
            g.start();
            g.state.observe_every_submit = false;
            let (mut casts, mut ended) = (0, false);
            let Game { state, reg } = &mut g;
            engine::resume_game_loop(state, reg, |s, p, legal| {
                let out = offered_but(s, reg, legal);
                assert!(out.is_empty() || p == who, "p{} has made no loop: {out:?}", p.0);
                if s.awaiting_action.is_some() {
                    assert_eq!(p, theirs);
                    taken.set(taken.get() + out.len());
                    return e.one(&legal.actions);
                }
                if p != who || !s.stack.is_empty() {
                    assert!(out.is_empty(), "{out:?}");
                    return Action::PassPriority;
                }
                let cast = legal.actions.iter().find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == raiser));
                assert_eq!(cast.is_some(), out.is_empty(), "{out:?}");
                assert!(casts < 9, "the loop goes on");
                casts += 1;
                cast.cloned().unwrap_or_else(|| { ended = true; Action::AbandonGame })
            });
            assert!(ended && casts > 3, "{casts} casts\n{}", g.log());
        });
    println!("{} answers taken from the player whose loop it is", taken.get());
    assert!(taken.get() > 0, "no such choice led back to itself");
}

// ---------------------------------------------------------------------------
// CR 734.2: "When reversing illegal spells and abilities, the player who had
// priority retains it and may take another action or pass. The player may
// redo the reversed action in a legal way or take any other action allowed
// by the rules."
// ---------------------------------------------------------------------------

/// The game as it stands, all of it but its clock and its log.
fn position(g: &Game) -> serde_json::Value {
    let mut all = serde_json::to_value(&g.state).expect("a game can be saved");
    for clock in ["submit_seq", "game_log", "events", "sba_check_starts", "trigger_event_index", "next_effect_timestamp"] {
        all.as_object_mut().expect("a game is an object").remove(clock);
    }
    all
}

impl Game {
    /// `who` answers `action`, whether or not they may; the loop then runs
    /// to the next decision.
    fn tries(&mut self, who: PlayerId, action: &Action) {
        let mut said = false;
        engine::resume_game_loop(&mut self.state, &self.reg, |_, p, _| {
            if said { return Action::AbandonGame; }
            assert_eq!(p, who);
            said = true;
            action.clone()
        });
        assert!(said, "nobody was asked");
    }
    /// The ways the engine offers to cast `spell` or to use an ability of it.
    fn ways(&self, id: ObjectId) -> Vec<Action> {
        self.legal().actions.into_iter().filter(|a| matches!(a,
            Action::CastSpell { object_id, .. } | Action::ActivateAbility { object_id, .. }
            | Action::ActivateLoyaltyAbility { object_id, .. } | Action::ActivateManaAbility { object_id, .. }
                if *object_id == id)).collect()
    }
}

/// What a player starts to do and does not complete.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Begun {
    /// Memory's Journey, at "up to three target cards".
    Journey,
    /// The same from the graveyard, by its flashback.
    JourneysFlashback,
    /// Corpse Lunge, at the creature card to exile.
    Lunge,
    /// Harvest Pyre, at the cards to exile.
    Pyre,
    /// Skirsdag High Priest's ability, at the creatures to tap.
    Priest,
    /// Skaab Goliath, at the two creature cards to exile.
    Goliath,
    /// Ghoulcaller's Chant, at the cards to return.
    Chant,
    /// Devil's Play, at what pays for X.
    Play,
    /// The same from the graveyard, by its flashback.
    PlaysFlashback,
    /// Kessig Wolf Run's ability, at what pays for X.
    WolfRun,
    /// Brimstone Volley at a land.
    AtALand,
    /// An ability no permanent has.
    NoSuchAbility,
    /// A second land in a turn, or one in another player's.
    Land,
}

#[test]
fn a_player_whose_action_is_undone_has_priority_and_may_do_it_again() {
    use Begun::*;
    every("each question at which a cast or an activation can be taken back, taken back or answered illegally, \
        and three actions no player may take, by either player on either player's turn, first to have priority or after \
        the other has passed, who then passes, does it rightly, or casts something else",
        |e| {
            let who = e.one(&[P0, P1]);
            let other = opponent(who);
            let active = e.one(&[P0, P1]);
            let passed = e.yes();
            let begun = if active == who && !passed {
                e.one(&[Journey, JourneysFlashback, Lunge, Pyre, Priest, WolfRun, AtALand, NoSuchAbility, Land, Goliath, Chant, Play, PlaysFlashback])
            } else {
                e.one(&[Journey, JourneysFlashback, Lunge, Pyre, Priest, WolfRun, AtALand, NoSuchAbility, Land])
            };
            let mut g = Game::new(Step::PrecombatMain, active);
            for land in ["Island", "Swamp", "Mountain", "Forest"] { g.lands(land, who, 3); }
            g.lands("Mountain", other, 1);
            let theirs = g.put("Grizzly Bears", other);
            let priest = g.put("Skirsdag High Priest", who);
            let pair = [g.put("Kalonian Tusker", who), g.put("Kalonian Tusker", who)];
            let dead = ["Grizzly Bears", "Walking Corpse", "Diregraf Ghoul"].map(|n| g.graveyard(n, who));
            let [volley, flame] = ["Brimstone Volley", "Geistflame"].map(|n| g.hand(n, who));
            let card = match begun {
                Journey => g.hand("Memory's Journey", who),
                JourneysFlashback => g.graveyard("Memory's Journey", who),
                Lunge => g.hand("Corpse Lunge", who),
                Pyre => g.hand("Harvest Pyre", who),
                Goliath => g.hand("Skaab Goliath", who),
                Chant => g.hand("Ghoulcaller's Chant", who),
                Play => g.hand("Devil's Play", who),
                PlaysFlashback => g.graveyard("Devil's Play", who),
                WolfRun => g.put("Kessig Wolf Run", who),
                Land => g.hand("Forest", who),
                Priest | AtALand | NoSuchAbility => priest,
            };
            let their_flame = g.hand("Geistflame", other);
            for p in [P0, P1] { g.library("Forest", p, 5); }
            g.start();
            // The Priest asks for a death, and one has been.
            g.state.creature_died_this_turn = true;
            g.state.get_player_mut(who).land_plays_remaining = 0;
            match (active == who, passed) {
                (true, false) => {}
                (true, true) => { g.cast(other, their_flame, &[Target::Player(who)]); g.pass(); }
                (false, true) => g.pass(),
                (false, false) => g.cast(who, flame, &[Target::Player(other)]),
            }
            assert_eq!(g.holder(), who);
            assert_eq!(g.state.consecutive_passes, u32::from(passed));

            let row = |g: &Game, id: ObjectId, at: &[Target]| g.ways(id).into_iter().find(|a| match a {
                Action::CastSpell { targets, .. } | Action::ActivateAbility { targets, .. } => targets == at,
                _ => false,
            }).unwrap_or_else(|| panic!("{begun:?}: {:?}", g.ways(id)));
            let shoot = |g: &mut Game| { let at = row(g, volley, &[Target::Player(other)]); g.act(who, &at); };
            let begin = |g: &mut Game| {
                let at = match begun {
                    Journey | JourneysFlashback => row(g, card, &[Target::Player(who)]),
                    Lunge | Pyre | Play => row(g, card, &[obj(theirs)]),
                    Priest | Goliath | Chant => row(g, card, &[]),
                    PlaysFlashback => row(g, card, &[Target::Player(other)]),
                    WolfRun => row(g, card, &[obj(pair[0])]),
                    AtALand | NoSuchAbility | Land => unreachable!(),
                };
                g.act(who, &at);
                assert_eq!(g.prompt().0, who, "asked as they cast it");
            };
            let complete = |g: &mut Game| {
                let kind = g.prompt().1;
                g.answer(match begun {
                    Play | PlaysFlashback | WolfRun => match kind {
                        ResolutionChoiceKind::ChooseXFunding { options, .. } =>
                            ResolvedChoice::XFunding(mtg_engine::funding::allocate_for_x(&options, 1).0),
                        other => panic!("{other:?}"),
                    },
                    Journey | JourneysFlashback => ResolvedChoice::ChosenTargetSet(vec![obj(dead[0]), obj(dead[2])]),
                    Lunge => ResolvedChoice::ChosenExileSet(vec![dead[1]]),
                    Pyre => ResolvedChoice::ChosenExileSet(vec![dead[0], dead[1]]),
                    Priest => ResolvedChoice::ChosenObjectSet(pair.to_vec()),
                    Goliath => ResolvedChoice::ChosenExileSet(vec![dead[0], dead[2]]),
                    Chant => ResolvedChoice::ChosenTargetSet(vec![obj(dead[1]), obj(dead[2])]),
                    AtALand | NoSuchAbility | Land => unreachable!(),
                });
            };
            let as_if_never = g.clone();
            let before = position(&g);
            match begun {
                AtALand => {
                    let Action::CastSpell { object_id, sacrifice, exile_count, exile_ids, alternative_cost, tap_plan, .. } =
                        row(&g, volley, &[Target::Player(other)]) else { unreachable!() };
                    let forest = g.named("Forest", who)[0];
                    g.tries(who, &Action::CastSpell { object_id, targets: vec![obj(forest)], sacrifice, exile_count, exile_ids,
                        alternative_cost, tap_plan });
                }
                NoSuchAbility => g.tries(who, &Action::ActivateAbility { object_id: priest, ability_index: 7, targets: vec![],
                    tap_plan: vec![], sacrifice: None, x_value: None, source_card_id: None }),
                Land => g.tries(who, &Action::PlayLand { object_id: card }),
                _ => {
                    begin(&mut g);
                    // A set of creatures to tap that is none stays asked for.
                    let badly = begun != Priest && e.yes();
                    g.answer(match begun {
                        _ if !badly => ResolvedChoice::CancelCast,
                        Play | PlaysFlashback | WolfRun => ResolvedChoice::ChosenTarget(None),
                        Journey | JourneysFlashback | Chant => ResolvedChoice::ChosenTargetSet(vec![obj(dead[0]), obj(dead[0])]),
                        _ => ResolvedChoice::ChosenExileSet(vec![theirs]),
                    });
                }
            }
            assert!(g.state.awaiting_action.is_none(), "{:?}", g.state.awaiting_action);
            assert_eq!(g.holder(), who, "{begun:?}: the player who had priority has it");
            assert_eq!(position(&g), before, "{begun:?}: and all is as it was");

            // What they do next is what it would have been.
            let mut plain = as_if_never;
            let next = e.of(3);
            for g in [&mut g, &mut plain] {
                match next {
                    0 => g.pass(),
                    1 if !matches!(begun, AtALand | NoSuchAbility | Land) => { begin(g); complete(g); }
                    _ => shoot(g),
                }
            }
            if next == 0 {
                let was = usize::from(passed == (active == who));
                if passed {
                    // Both have passed in succession (CR 117.4).
                    assert!(g.state.stack.is_empty(), "what was there has resolved");
                    if was == 0 { assert_ne!(g.state.step, Step::PrecombatMain, "the phase has ended"); }
                    assert_eq!(g.life(who), if was == 1 { 19 } else { 20 });
                } else {
                    assert_eq!(g.holder(), other);
                    assert_eq!(g.state.stack.len(), was);
                }
            } else {
                assert_eq!(g.holder(), who, "who casts or activates has priority after (CR 117.3c)");
                assert_eq!(g.state.stack.len(), usize::from(passed == (active == who)) + 1);
            }
            assert_eq!(position(&g), position(&plain), "{begun:?}, then {next}: as if it had never been begun");
        });
}

/// A cast taken back is no loop to be ended (CR 733.3): the game is where it
/// was because nothing has been done, and the player may do it again.
#[test]
fn a_cast_may_be_taken_back_again_and_again() {
    every("Memory's Journey, Harvest Pyre and Devil's Play, each begun five times and taken back in either way but \
        the last, by either player",
        |e| {
            let who = e.one(&[P0, P1]);
            let name = e.one(&["Memory's Journey", "Harvest Pyre", "Devil's Play"]);
            let badly = e.yes();
            let mut g = Game::new(Step::PrecombatMain, who);
            for land in ["Island", "Mountain"] { g.lands(land, who, 3); }
            let spell = g.hand(name, who);
            let dead = [g.graveyard("Grizzly Bears", who), g.graveyard("Walking Corpse", who)];
            let theirs = g.put("Grizzly Bears", opponent(who));
            g.start();
            let mut begun = 0;
            let Game { state, reg } = &mut g;
            engine::resume_game_loop(state, reg, |s, p, legal| {
                assert_eq!(p, who);
                if s.awaiting_action.is_none() && begun == 5 { return Action::AbandonGame; }
                assert!(offered_but(s, reg, legal).is_empty(), "taken back {begun} times");
                if s.awaiting_action.is_none() {
                    begun += 1;
                    return legal.actions.iter().find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
                            if *object_id == spell && (targets.contains(&Target::Player(who)) || targets.contains(&obj(theirs)))))
                        .unwrap_or_else(|| panic!("taken back {} times", begun - 1)).clone();
                }
                let set = |badly: bool| if badly { vec![dead[0], dead[0]] } else { vec![dead[0]] };
                Action::ResolveChoice { choice: match (name, &legal.resolution_prompt) {
                    _ if begun < 5 && !badly => ResolvedChoice::CancelCast,
                    ("Memory's Journey", _) => ResolvedChoice::ChosenTargetSet(set(begun < 5).into_iter().map(obj).collect()),
                    ("Harvest Pyre", _) => ResolvedChoice::ChosenExileSet(set(begun < 5)),
                    (_, Some(ResolutionChoiceKind::ChooseXFunding { options, .. })) if begun == 5 =>
                        ResolvedChoice::XFunding(mtg_engine::funding::allocate_for_x(options, 2).0),
                    _ => ResolvedChoice::ChosenTarget(None),
                } }
            });
            assert_eq!(g.state.stack.len(), 1, "cast the fifth time\n{}", g.log());
            assert!(g.zone(theirs) == Some(Zone::Battlefield));
        });
}

// ---------------------------------------------------------------------------
// CR 701.2a: "To activate an activated ability is to put it onto the stack
// and pay its costs, so that it will eventually resolve and have its effect.
// Only an object's controller (or its owner, if it doesn't have a
// controller) can activate its activated ability unless the object
// specifically says otherwise. A player may activate an ability if they have
// priority. See rule 602, 'Activating Activated Abilities.'"
// ---------------------------------------------------------------------------

impl Game {
    fn tokens(&self, who: PlayerId) -> usize {
        self.state.objects.values().filter(|o| o.is_token && o.zone == Zone::Battlefield && o.controller == who).count()
    }
}

/// What each ability asked for here is: the card, the ability among the
/// card's, whether it is a mana ability, whether it waits for its
/// controller's main phase and an empty stack, and whether it taps the card.
struct Ability { card: &'static str, index: usize, mana: bool, sorcery: bool, taps: bool, creature: bool }

const ABILITIES: [Ability; 7] = [
    Ability { card: "Bloodline Keeper", index: 0, mana: false, sorcery: false, taps: true, creature: true },
    Ability { card: "Darkthicket Wolf", index: 0, mana: false, sorcery: false, taps: false, creature: true },
    Ability { card: "Avacyn's Pilgrim", index: 0, mana: true, sorcery: false, taps: true, creature: true },
    Ability { card: "Traveler's Amulet", index: 0, mana: false, sorcery: false, taps: false, creature: false },
    Ability { card: "Butcher's Cleaver", index: 0, mana: false, sorcery: true, taps: false, creature: false },
    Ability { card: "Garruk Relentless", index: 1, mana: false, sorcery: true, taps: false, creature: false },
    Ability { card: "Ghost Quarter", index: 1, mana: false, sorcery: false, taps: true, creature: false },
];

#[test]
fn only_the_controller_with_priority_activates_an_ability() {
    every("an ability of each of seven cards (two creatures', a creature's mana ability, an artifact's, an equip ability, \
        a loyalty ability and a land's), on the battlefield under its owner's control or taken from them, or in its owner's \
        hand or graveyard, for either owner, on either player's turn, with either player having priority",
        |e| {
            let ability = &ABILITIES[e.of(ABILITIES.len())];
            let owner = e.one(&[P0, P1]);
            let zone = e.one(&[Zone::Battlefield, Zone::Hand, Zone::Graveyard]);
            let taken = ability.creature && zone == Zone::Battlefield && e.yes();
            let controller = if taken { opponent(owner) } else { owner };
            // One taken is its taker's for their turn.
            let active = if taken { controller } else { e.one(&[P0, P1]) };
            let holder = e.one(&[P0, P1]);
            let mut g = Game::new(Step::PrecombatMain, active);
            let id = match zone {
                Zone::Battlefield => g.put(ability.card, owner),
                Zone::Hand => g.hand(ability.card, owner),
                _ => g.graveyard(ability.card, owner),
            };
            for p in [P0, P1] {
                for land in ["Mountain", "Forest"] { g.lands(land, p, 4); }
                g.library("Forest", p, 5);
                g.put("Grizzly Bears", p);
            }
            let blood = g.hand("Traitorous Blood", active);
            // Mana alone, with nothing to spend it on, is passed for a player.
            g.hand("Geistflame", holder);
            g.start();
            if taken {
                g.cast(active, blood, &[obj(id)]);
                g.resolve_top();
                assert_eq!(g.state.get_object(id).unwrap().controller, controller);
            }
            g.give_priority(holder);

            let mine = |a: &Action| match a {
                Action::ActivateManaAbility { object_id, ability_index } => ability.mana && (*object_id, *ability_index) == (id, ability.index),
                Action::ActivateAbility { object_id, ability_index, .. } | Action::ActivateLoyaltyAbility { object_id, ability_index, .. } =>
                    !ability.mana && (*object_id, *ability_index) == (id, ability.index),
                _ => false,
            };
            let legal = g.legal();
            let offered: Vec<Action> = legal.actions.iter().chain(&legal.mana_ability_copies).filter(|a| mine(a)).cloned().collect();
            let may = zone == Zone::Battlefield && holder == controller && (!ability.sorcery || holder == active);
            assert_eq!(!offered.is_empty(), may, "{}: {offered:?}", ability.card);
            if !may {
                // The one that its controller would send is not played.
                let before = position(&g);
                g.tries(holder, &if ability.mana {
                    Action::ActivateManaAbility { object_id: id, ability_index: ability.index }
                } else if ability.card == "Garruk Relentless" {
                    Action::ActivateLoyaltyAbility { object_id: id, ability_index: ability.index, targets: vec![] }
                } else {
                    Action::ActivateAbility { object_id: id, ability_index: ability.index, targets: vec![], tap_plan: vec![],
                        sacrifice: None, x_value: None, source_card_id: None }
                });
                assert_eq!(position(&g), before, "{}: nothing is activated", ability.card);
                return;
            }
            let white = |g: &Game| g.state.get_player(holder).mana_pool.mana.get(&ManaType::White).copied().unwrap_or(0);
            let bears = g.named("Grizzly Bears", holder)[0];
            let action = offered.iter().find(|a| match a {
                Action::ActivateAbility { targets, .. } if ability.card == "Butcher's Cleaver" => targets[..] == [obj(bears)],
                Action::ActivateAbility { targets, .. } if ability.card == "Ghost Quarter" =>
                    targets[..] == [obj(g.named("Mountain", opponent(holder))[0])],
                _ => true,
            }).expect("the target").clone();
            g.act(holder, &action);
            // Its costs are paid.
            if let Some(o) = g.state.get_object(id).filter(|o| o.zone == Zone::Battlefield) {
                assert_eq!(o.tapped, ability.taps);
            }
            let gone = matches!(ability.card, "Traveler's Amulet" | "Ghost Quarter");
            assert_eq!(g.zone(id), Some(if gone { Zone::Graveyard } else { Zone::Battlefield }));
            if ability.mana {
                assert!(g.state.stack.is_empty(), "a mana ability does not use the stack (CR 605.3b)");
                assert_eq!(white(&g), 1);
                return;
            }
            // It is on the stack, its activator's, and in time has its effect.
            assert!(matches!(g.state.stack.last(), Some(StackEntry::Ability { source_id, activator, .. })
                if (*source_id, *activator) == (id, holder)));
            assert_eq!(g.holder(), holder);
            let power = g.pt(bears).0;
            g.resolve_top();
            match ability.card {
                "Bloodline Keeper" => assert_eq!(g.tokens(holder), 1),
                "Darkthicket Wolf" => assert_eq!(g.pt(id), (4, 4)),
                "Traveler's Amulet" => assert_eq!(g.prompt().0, holder, "who searches"),
                "Butcher's Cleaver" => assert_eq!(g.pt(bears).0, power + 3),
                "Garruk Relentless" => assert_eq!(g.tokens(holder), 1),
                _ => assert_eq!(g.prompt().0, opponent(holder), "the destroyed land's controller may search"),
            }
        });
}

// ---------------------------------------------------------------------------
// CR 701.20a: "To reveal a card, show that card to all players for a brief
// time. [...]"
// CR 701.20b: "Revealing a card doesn't cause it to leave the zone it's in."
// CR 701.20e: "Some effects instruct a player to look at one or more cards.
// Looking at a card follows the same rules as revealing a card, except that
// the card is shown only to the specified player."
// ---------------------------------------------------------------------------

const BASICS: [&str; 5] = ["Forest", "Island", "Swamp", "Mountain", "Plains"];
const CREATURES: [&str; 5] = ["Grizzly Bears", "Walking Corpse", "Kalonian Tusker", "Diregraf Ghoul", "Orchard Spirit"];
const SPELLS: [&str; 5] = ["Brimstone Volley", "Victim of Night", "Rebuke", "Dissipate", "Think Twice"];

/// Whether what `who` is shown of the game, its log included, names a card:
/// a card by its name, that is, and not a text that says the word.
fn shown(g: &Game, who: PlayerId, name: &str) -> bool {
    let view = serde_json::to_string(&GameView::for_player(&g.state, who, &g.reg)).expect("a view is sent as this");
    view.contains(&format!("\"{name}\"")) || told(g, name)
}
/// Whether the log both players read names a card.
fn told(g: &Game, name: &str) -> bool {
    let [a, b] = [P0, P1].map(|p| GameView::for_player(&g.state, p, &g.reg).display_log);
    assert_eq!(a, b, "one log for both");
    a.iter().any(|l| l.contains(name))
}

/// Cards that reveal, and what they are played on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Reveals {
    /// "Search your library for a basic land card, reveal it, put it into
    /// your hand, then shuffle."
    CaravanVigil,
    /// The same, and with morbid it may go onto the battlefield instead.
    CaravanVigilMorbid,
    TravelersAmulet,
    /// "Search your library for a creature card, reveal it, put it into your
    /// hand, then shuffle."
    Garruk,
    /// "Look at the top card of your library. You may reveal that card."
    Delver,
    /// "Reveal the top four cards of your library."
    Mulch,
    /// "Target player reveals their hand."
    NightTerrors,
    /// "They reveal cards from the top of that library until a card named
    /// Mirror-Mad Phantasm is revealed."
    Phantasm,
    /// "Defending player reveals cards from the top of their library until
    /// they reveal a land card."
    TrepanationBlade,
}

#[test]
fn a_revealed_card_is_shown_to_both_players_and_no_other_is() {
    use Reveals::*;
    every("each of the eight cards that reveal, played by either player, on a library or a hand of up to five cards \
        for the two that reveal some of a library's top, up to four for Night Terrors and up to three for the rest, each \
        card one it looks for or not, with each answer to what it asks",
        |e| {
            let card = e.one(&[CaravanVigil, CaravanVigilMorbid, TravelersAmulet, Garruk, Delver, Mulch, NightTerrors, Phantasm, TrepanationBlade]);
            let who = e.one(&[P0, P1]);
            // Whose cards they are.
            let whose = match card {
                NightTerrors => e.one(&[P0, P1]),
                TrepanationBlade => opponent(who),
                _ => who,
            };
            let most = match card { Mulch | TrepanationBlade => 5, NightTerrors => 4, _ => 3 };
            let many = e.of(most + 1);
            // Each has a name of its own, and is what is looked for or not.
            let cards: Vec<(&str, bool)> = (0..many).map(|i| {
                let sought = e.yes();
                (match (card, sought) {
                    (Garruk, true) | (Mulch | NightTerrors | TrepanationBlade | Phantasm, false) => CREATURES[i],
                    (Delver, true) | (CaravanVigil | CaravanVigilMorbid | TravelersAmulet | Garruk, false) => SPELLS[i],
                    (Delver, false) => CREATURES[i],
                    _ => BASICS[i],
                }, sought)
            }).collect();

            let step = if card == Delver { Step::Untap } else { Step::PrecombatMain };
            let mut g = Game::new(step, who);
            // Nothing else in the game is called what one of them is.
            g.lands("Woodland Cemetery", who, 3);
            g.lands("Sulfur Falls", who, 3);
            let source = match card {
                CaravanVigil | CaravanVigilMorbid => g.hand("Caravan Vigil", who),
                TravelersAmulet => g.put("Traveler's Amulet", who),
                Garruk => g.put("Garruk Relentless", who),
                Delver => g.put("Delver of Secrets", who),
                Mulch => g.hand("Mulch", who),
                NightTerrors => g.hand("Night Terrors", who),
                Phantasm => g.put("Mirror-Mad Phantasm", who),
                TrepanationBlade => g.put("Trepanation Blade", who),
            };
            let bearer = (card == TrepanationBlade).then(|| {
                let bearer = g.put("Silverchase Fox", who);
                g.state.get_object_mut(source).unwrap().attached_to = Some(bearer);
                bearer
            });
            if card == Garruk {
                g.put("Silverchase Fox", who);
                // Two or fewer loyalty counters: he transforms.
                set_loyalty(&mut g.state, source, 2);
            }
            let ids: Vec<ObjectId> = cards.iter().map(|(name, _)| match card {
                NightTerrors => g.hand(name, whose),
                _ => g.library(name, whose, 1)[0],
            }).collect();
            if card == Delver { g.state.priority_player = None; }
            g.start();
            if card == CaravanVigilMorbid { g.state.creature_died_this_turn = true; }

            // Up to the first question or the end of it.
            match card {
                CaravanVigil | CaravanVigilMorbid | Mulch => { g.cast(who, source, &[]); g.resolve_top(); }
                NightTerrors => { g.cast(who, source, &[Target::Player(whose)]); g.resolve_top(); }
                TravelersAmulet => { g.activate(who, source, &[]); g.resolve_top(); }
                Phantasm => { g.activate(who, source, &[]); g.resolve_top(); }
                Garruk => {
                    g.resolve_top();
                    assert_eq!(g.name(source), "Garruk, the Veil-Cursed");
                    let minus = g.ways(source).into_iter().find(|a| matches!(a, Action::ActivateLoyaltyAbility { ability_index: 11, .. })).unwrap();
                    g.act(who, &minus);
                    g.resolve_top();
                }
                Delver => {
                    assert_eq!((g.state.step, g.state.active_player), (Step::Upkeep, who));
                    g.resolve_top();
                }
                TrepanationBlade => { g.attack(&[bearer.unwrap()]); g.resolve_top(); }
            }

            // What the rule has them see, worked out as each card reads.
            let sought: Vec<usize> = (0..many).filter(|&i| cards[i].1).collect();
            let all: Vec<usize> = (0..many).collect();
            let mut revealed: Vec<usize> = Vec::new();
            let mut goes: Vec<Option<Zone>> = vec![None; many];
            match card {
                CaravanVigil | CaravanVigilMorbid | TravelersAmulet | Garruk => {
                    // Until one is found nobody but who searches is shown any.
                    for (name, _) in &cards { assert!(!shown(&g, opponent(who), name) && !told(&g, name), "{name}"); }
                    if !sought.is_empty() {
                        let found = e.of(sought.len() + 1);
                        let found = sought.get(found).copied();
                        g.answer(match (found, &g.prompt().1) {
                            (None, _) => ResolvedChoice::ChosenTarget(None),
                            (Some(i), ResolutionChoiceKind::ChooseFromLibrary { .. }) => ResolvedChoice::ChosenCard(ids[i]),
                            (Some(i), _) => ResolvedChoice::ChosenTarget(Some(obj(ids[i]))),
                        });
                        if let Some(i) = found {
                            revealed = vec![i];
                            goes[i] = Some(Zone::Hand);
                            if card == CaravanVigilMorbid {
                                let onto = e.yes();
                                g.answer(ResolvedChoice::YesNoDecision(onto));
                                if onto { goes[i] = Some(Zone::Battlefield); }
                            }
                        }
                    }
                }
                Delver => if many > 0 {
                    for (name, _) in &cards { assert!(!shown(&g, opponent(who), name) && !told(&g, name), "{name}"); }
                    let yes = e.yes();
                    g.answer(ResolvedChoice::YesNoDecision(yes));
                    if yes { revealed = vec![0]; }
                    assert_eq!(g.name(source), if yes && cards[0].1 { "Insectile Aberration" } else { "Delver of Secrets" });
                },
                Mulch => {
                    revealed = all.iter().copied().take(4).collect();
                    for &i in &revealed { goes[i] = Some(if cards[i].1 { Zone::Hand } else { Zone::Graveyard }); }
                }
                NightTerrors => {
                    revealed.clone_from(&all);
                    let nonland: Vec<usize> = all.iter().copied().filter(|&i| !cards[i].1).collect();
                    let taken = if nonland.len() > 1 {
                        // Before one is chosen, both are shown the whole hand.
                        for (name, _) in &cards { assert!([P0, P1].iter().all(|&p| shown(&g, p, name)) && told(&g, name), "{name}"); }
                        let i = e.one(&nonland);
                        assert_eq!(g.prompt().0, who, "who cast it chooses");
                        g.choose(ids[i]);
                        Some(i)
                    } else { nonland.first().copied() };
                    if let Some(i) = taken { goes[i] = Some(Zone::Exile); }
                }
                Phantasm => {
                    // The library is shuffled, so which come before the
                    // Phantasm is where they are now.
                    revealed = all.iter().copied().filter(|&i| g.zone(ids[i]) == Some(Zone::Graveyard)).collect();
                    for &i in &revealed { goes[i] = Some(Zone::Graveyard); }
                    assert_eq!(g.zone(source), Some(Zone::Battlefield));
                    assert!(told(&g, "Mirror-Mad Phantasm"));
                }
                TrepanationBlade => {
                    let until = sought.first().map_or(many, |i| i + 1);
                    revealed = (0..until).collect();
                    for &i in &revealed { goes[i] = Some(Zone::Graveyard); }
                    assert_eq!(g.pt(bearer.unwrap()).0, 2 + i32::try_from(until).unwrap(), "+1/+0 for each");
                }
            }
            let from = if card == NightTerrors { Zone::Hand } else { Zone::Library };
            for (i, (name, _)) in cards.iter().enumerate() {
                let seen = revealed.contains(&i);
                assert_eq!(told(&g, name), seen, "{card:?} {name}: the log\n{}", g.log());
                assert_eq!(shown(&g, opponent(whose), name), seen, "{card:?} {name}: the player it is not the card of");
                assert!(shown(&g, whose, name), "{card:?} {name}: its owner");
                assert_eq!(g.zone(ids[i]), Some(goes[i].unwrap_or(from)), "{card:?} {name}: {}", g.log());
            }
        });
}

/// Forbidden Alchemy looks at the top four cards and Delver of Secrets at the
/// top one; of what is looked at, a card put into a graveyard and one
/// revealed are for all to see, and nothing else is.
#[test]
fn a_card_looked_at_is_shown_to_the_player_who_looks_and_no_other() {
    every("Forbidden Alchemy, cast or by its flashback on either player's turn, and Delver of Secrets in its \
        controller's upkeep, by either player, over a library of up to six cards of different names, with each card kept \
        and the top one revealed or not",
        |e| {
            let who = e.one(&[P0, P1]);
            let alchemy = e.yes();
            let flashback = alchemy && e.yes();
            let active = if alchemy { e.one(&[P0, P1]) } else { who };
            let many = e.of(7);
            let names = [CREATURES[0], SPELLS[0], BASICS[0], CREATURES[1], SPELLS[1], BASICS[1]];
            let mut g = Game::new(if alchemy { Step::PrecombatMain } else { Step::Untap }, active);
            g.lands("Sulfur Falls", who, 4);
            g.lands("Woodland Cemetery", who, 4);
            let source = match (alchemy, flashback) {
                (false, _) => g.put("Delver of Secrets", who),
                (true, false) => g.hand("Forbidden Alchemy", who),
                (true, true) => g.graveyard("Forbidden Alchemy", who),
            };
            let ids: Vec<ObjectId> = names[..many].iter().map(|name| g.library(name, who, 1)[0]).collect();
            if !alchemy { g.state.priority_player = None; }
            g.start();
            if alchemy { g.cast(who, source, &[]); }
            else { assert_eq!((g.state.step, g.state.active_player), (Step::Upkeep, who)); }
            g.resolve_top();
            let seen = many.min(if alchemy { 4 } else { 1 });

            // While they look, each card is shown to them, and which cards
            // these are; the other player is shown none, nor told.
            let asked = if alchemy { many > 1 } else { many > 0 };
            if asked {
                assert_eq!(g.prompt().0, who);
                let mine = GameView::for_player(&g.state, who, &g.reg);
                let heading = g.legal().context.unwrap();
                for (i, (id, name)) in ids.iter().zip(names).enumerate() {
                    let looked_at = mine.revealed_names.get(id).is_some_and(|n| n == name) || heading.contains(name);
                    assert_eq!(looked_at, i < seen, "{name}: {heading}");
                }
                for name in &names[..many] { assert!(!shown(&g, opponent(who), name) && !told(&g, name), "{name}"); }
                assert!(GameView::for_player(&g.state, opponent(who), &g.reg).revealed_names.is_empty());
            }
            let mut public = vec![false; many];
            if alchemy {
                let kept = if asked { e.of(seen) } else { 0 };
                if asked { g.answer(ResolvedChoice::ChosenCard(ids[kept])); }
                for i in 0..many {
                    let to = if i >= seen { Zone::Library } else if i == kept { Zone::Hand } else { Zone::Graveyard };
                    assert_eq!(g.zone(ids[i]), Some(to), "{}", names[i]);
                    public[i] = to == Zone::Graveyard;
                }
            } else if asked {
                let yes = e.yes();
                g.answer(ResolvedChoice::YesNoDecision(yes));
                public[0] = yes;
                assert!(ids.iter().all(|&id| g.zone(id) == Some(Zone::Library)), "looking and revealing move nothing (CR 701.20b)");
            }
            for (i, name) in names[..many].iter().enumerate() {
                assert_eq!(shown(&g, opponent(who), name), public[i], "{name}\n{}", g.log());
            }
        });
}

// ---------------------------------------------------------------------------
// CR 701.23g: "If an effect offers a player a choice to search a zone and
// take additional actions with the cards found, that player may choose to
// search even if the additional actions are illegal or impossible."
// ---------------------------------------------------------------------------

impl Game {
    /// Whether the last thing done shuffled `who`'s library.
    fn shuffled(&self, who: PlayerId) -> bool {
        self.state.events.iter().any(|e| matches!(e, GameEvent::LibraryShuffled { player } if *player == who))
    }
    fn library_of(&self, who: PlayerId) -> Vec<ObjectId> { self.state.get_player(who).library_order.clone() }
}
fn sorted(mut ids: Vec<ObjectId>) -> Vec<ObjectId> { ids.sort(); ids }

#[test]
fn a_player_may_search_though_there_is_nothing_to_do_with_what_is_found() {
    every("Ghost Quarter on a land of either player's, and Bitterheart Witch dying with either player the target of her \
        ability, by either player, over a library of up to three cards each to be found or not, who searches or not \
        and finds one of them or none",
        |e| {
            let who = e.one(&[P0, P1]);
            let quarter = e.yes();
            // The land's controller, and the player the Curse would enchant.
            let at = e.one(&[P0, P1]);
            let searches = if quarter { at } else { who };
            let many = e.of(4);
            let fits: Vec<bool> = (0..many).map(|_| e.yes()).collect();
            let sought = if quarter { BASICS } else { ["Curse of the Nightly Hunt", "Curse of the Bloody Tome", "Curse of Stalked Prey",
                "Curse of Oblivion", "Curse of the Pierced Heart"] };
            let mut g = Game::new(Step::PrecombatMain, who);
            g.lands("Woodland Cemetery", who, 2);
            let ids: Vec<ObjectId> = fits.iter().enumerate()
                .map(|(i, &fit)| g.library(if fit { sought[i] } else { CREATURES[i] }, searches, 1)[0]).collect();
            if quarter {
                let source = g.put("Ghost Quarter", who);
                let land = g.put("Nephalia Drownyard", at);
                g.start();
                g.activate(who, source, &[obj(land)]);
                g.resolve_top();
                assert_eq!(g.zone(land), Some(Zone::Graveyard));
            } else {
                let witch = g.put("Bitterheart Witch", who);
                let kill = g.hand("Victim of Night", who);
                g.start();
                g.cast(who, kill, &[obj(witch)]);
                g.resolve_top();
                g.answer(ResolvedChoice::ChosenTarget(Some(Target::Player(at))));
                g.resolve_top();
            }
            // Whatever is there, they are asked, and may say either.
            let (asked, kind) = g.prompt();
            assert_eq!(asked, searches);
            assert!(matches!(kind, ResolutionChoiceKind::YesNo { .. }), "{kind:?}");
            assert_eq!(g.legal().actions, [true, false].map(|yes| Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(yes) }));
            assert_eq!(g.library_of(searches), ids);
            let random = g.state.rng_state;
            let search = e.yes();
            g.answer(ResolvedChoice::YesNoDecision(search));
            let mut found = None;
            let mut shuffled = g.shuffled(searches);
            let findable: Vec<ObjectId> = (0..many).filter(|&i| fits[i]).map(|i| ids[i]).collect();
            if search && !findable.is_empty() {
                assert_eq!(g.prompt().0, searches);
                let offered: Vec<Action> = g.legal().actions;
                let card = |a: &Action| match a {
                    Action::ResolveChoice { choice: ResolvedChoice::ChosenCard(id) | ResolvedChoice::ChosenTarget(Some(Target::Object(id))) } => Some(*id),
                    _ => None,
                };
                assert_eq!(sorted(offered.iter().filter_map(card).collect()), sorted(findable.clone()), "each that fits, and no other");
                let answer = e.one(&offered);
                found = card(&answer);
                g.act(searches, &answer);
                shuffled |= g.shuffled(searches);
            }
            assert!(g.state.awaiting_action.is_none(), "{:?}", g.state.awaiting_action);
            assert_eq!(shuffled, search, "searched and shuffled, or neither\n{}", g.log());
            let left: Vec<ObjectId> = ids.iter().copied().filter(|&id| Some(id) != found).collect();
            if search {
                assert_eq!(sorted(g.library_of(searches)), left, "the library, less what was found");
                assert!(left.len() < 2 || g.state.rng_state != random, "in an order drawn at random");
            } else {
                assert_eq!((g.library_of(searches), g.state.rng_state), (ids.clone(), random), "in the order it was");
            }
            if let Some(id) = found {
                let o = g.state.get_object(id).unwrap();
                assert_eq!((o.zone, o.controller, o.tapped), (Zone::Battlefield, searches, false));
                assert_eq!(o.attached_to_player, (!quarter).then_some(at));
            }
        });
}

// ---------------------------------------------------------------------------
// CR 701.24c: "If an effect would cause a player to shuffle one or more
// specific objects into a library, that library is shuffled even if none of
// those objects are in the zone they're expected to be in or an effect
// causes all of those objects to be moved to another zone or remain in their
// current zone."
// ---------------------------------------------------------------------------

#[test]
fn a_library_is_shuffled_though_the_cards_to_shuffle_in_are_gone() {
    every("Memory's Journey of either player's at either player and up to three of their cards, each cast by its \
        flashback in response or not, over a library of none, one or five cards",
        |e| {
            let who = e.one(&[P0, P1]);
            let whose = e.one(&[P0, P1]);
            let many = e.of(4);
            let gone: Vec<bool> = (0..many).map(|_| e.yes()).collect();
            let mut g = Game::new(Step::PrecombatMain, who);
            g.lands("Island", who, 2);
            g.lands("Mountain", whose, 12);
            let journey = g.hand("Memory's Journey", who);
            let named: Vec<ObjectId> = (0..many).map(|_| g.graveyard("Geistflame", whose)).collect();
            let stays = g.graveyard("Grizzly Bears", whose);
            let other = g.graveyard("Geistflame", opponent(whose));
            let was = g.library("Forest", whose, [0, 1, 5][e.of(3)]);
            let others = g.library("Forest", opponent(whose), 3);
            g.start();
            g.cast(who, journey, &[Target::Player(whose)]);
            g.answer(ResolvedChoice::ChosenTargetSet(named.iter().map(|&id| obj(id)).collect()));
            for (&id, _) in named.iter().zip(&gone).filter(|(_, gone)| **gone) {
                g.cast(whose, id, &[Target::Player(opponent(whose))]);
                while g.state.stack.len() > 1 { g.pass(); }
                assert_eq!(g.zone(id), Some(Zone::Exile));
            }
            let random = g.state.rng_state;
            g.resolve_top();
            assert!(g.shuffled(whose), "whatever became of the cards\n{}", g.log());
            assert!(!g.shuffled(opponent(whose)));
            let into: Vec<ObjectId> = named.iter().zip(&gone).filter(|(_, gone)| !**gone).map(|(&id, _)| id).collect();
            let now: Vec<ObjectId> = was.iter().chain(&into).copied().collect();
            assert!(now.len() < 2 || g.state.rng_state != random, "in an order drawn at random");
            assert_eq!(sorted(g.library_of(whose)), sorted(now));
            for (&id, &gone) in named.iter().zip(&gone) {
                assert_eq!(g.zone(id), Some(if gone { Zone::Exile } else { Zone::Library }));
            }
            assert_eq!([stays, other].map(|id| g.zone(id)), [Some(Zone::Graveyard); 2]);
            assert_eq!(g.library_of(opponent(whose)), others);
            assert_eq!(g.zone(journey), Some(Zone::Graveyard));
        });
}

/// Mirror-Mad Phantasm: "This creature's owner shuffles it into their
/// library. If that player does, they reveal cards from the top of that
/// library until a card named Mirror-Mad Phantasm is revealed."
#[test]
fn a_phantasms_owners_library_is_shuffled_wherever_it_is() {
    every("Mirror-Mad Phantasm's ability used by its owner or by a player who took it, either player being the owner, \
        with the Phantasm there as it resolves, destroyed, returned to hand, or exiled and back as a new object, over \
        a library of none, one or five cards",
        |e| {
            let owner = e.one(&[P0, P1]);
            let taken = e.yes();
            let user = if taken { opponent(owner) } else { owner };
            let fate = e.of(4);
            let mut g = Game::new(Step::PrecombatMain, user);
            for land in ["Island", "Mountain", "Swamp", "Plains"] { g.lands(land, user, 6); }
            let phantasm = g.put("Mirror-Mad Phantasm", owner);
            let [blood, kill, mist] = ["Traitorous Blood", "Victim of Night", "Lost in the Mist"].map(|n| g.hand(n, user));
            let bait = g.hand("Geistflame", user);
            let hunter = g.put("Fiend Hunter", user);
            let kill_hunter = g.hand("Victim of Night", user);
            let was = g.library("Forest", owner, [0, 1, 5][e.of(3)]);
            let others = g.library("Forest", opponent(owner), 3);
            g.start();
            if taken { g.cast(user, blood, &[obj(phantasm)]); g.resolve_top(); }
            g.activate(user, phantasm, &[]);
            match fate {
                0 => {}
                1 => g.cast(user, kill, &[obj(phantasm)]),
                2 => {
                    g.cast(user, bait, &[Target::Player(owner)]);
                    let bait_spell = g.state.stack.len();
                    let at = g.ways(mist).into_iter().find(|a| matches!(a, Action::CastSpell { targets, .. } if targets.is_empty() || targets.contains(&obj(phantasm))));
                    g.act(user, &at.expect("Lost in the Mist"));
                    while g.state.awaiting_action.is_some() {
                        let want = match g.prompt().1 {
                            ResolutionChoiceKind::ChooseTargetSet { options, .. } =>
                                if options.contains(&obj(phantasm)) { phantasm } else { bait },
                            other => panic!("{other:?}"),
                        };
                        g.answer(ResolvedChoice::ChosenTargetSet(vec![obj(want)]));
                    }
                    assert_eq!(g.state.stack.len(), bait_spell + 1);
                }
                _ => {
                    // Out and back within a resolution is Fiend Hunter's, in two.
                    g.state.get_object_mut(hunter).unwrap().card_state.insert("exiled_creature".into(), phantasm);
                    g.state.move_object(phantasm, Zone::Exile, &CARDS.with(Rc::clone));
                    g.state.forget_events();
                    g.state.pending_triggers.clear();
                    g.cast(user, kill_hunter, &[obj(hunter)]);
                }
            }
            while g.state.stack.len() > 1 { g.pass(); }
            let at = g.zone(phantasm);
            assert_eq!(at, Some([Zone::Battlefield, Zone::Graveyard, Zone::Hand, Zone::Battlefield][fate]));
            let random = g.state.rng_state;
            g.resolve_top();
            assert!(g.shuffled(owner), "{}", g.log());
            assert!(!g.shuffled(opponent(owner)));
            assert_eq!(g.library_of(opponent(owner)), others);
            if fate == 0 {
                // It is among them, found, and enters under its owner's control.
                let o = g.state.get_object(phantasm).unwrap();
                assert_eq!((o.zone, o.controller), (Zone::Battlefield, owner));
                let milled: Vec<ObjectId> = was.iter().copied().filter(|&id| g.zone(id) == Some(Zone::Graveyard)).collect();
                assert_eq!(sorted(g.library_of(owner).into_iter().chain(milled).collect()), sorted(was));
            } else {
                assert_eq!(g.zone(phantasm), at, "it stays where it is");
                assert_eq!(sorted(g.library_of(owner)), sorted(was.clone()), "and nothing is revealed or milled");
                assert!(was.len() < 2 || g.state.rng_state != random);
            }
        });
}

// ---------------------------------------------------------------------------
// CR 702.10c: "If a creature has haste, its controller can activate its
// activated abilities whose cost includes the tap symbol or the untap symbol
// even if that creature hasn't been controlled by that player continuously
// since their most recent turn began. (See rule 302.6.)"
// ---------------------------------------------------------------------------

/// How a permanent came to be its controller's.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Came {
    /// It was before their turn began.
    Before,
    /// They cast it this turn, or played it.
    Cast,
    /// Traitorous Blood gave it to them for the turn, and haste.
    Blood,
    /// Olivia Voldaren gave it to them, and nothing else.
    Olivia,
}

#[test]
fn haste_and_nothing_else_lets_a_creature_tap_for_an_ability_at_once() {
    use Came::*;
    every("a creature with a {T} ability, one with a {T} mana ability, one with an ability without {T}, creatures with \
        haste, without it and with it while an opponent controls a Human that a Blazing Torch gives a {T} ability, and an \
        artifact and a land with {T} abilities, each its controller's since before their turn, cast this turn, taken by \
        Traitorous Blood or (a Vampire) by Olivia Voldaren, tapped or not, for either player, in that main phase, in the \
        other player's next upkeep and in the controller's own next",
        |e| {
            let who = e.one(&[P0, P1]);
            let other = opponent(who);
            let card = e.one(&["Bloodline Keeper", "Avacyn's Pilgrim", "Darkthicket Wolf", "Grizzly Bears", "Falkenrath Marauders",
                "Night Revelers", "Ghoulcaller's Bell", "Ghost Quarter"]);
            let creature = !matches!(card, "Ghoulcaller's Bell" | "Ghost Quarter");
            let came = match card {
                "Bloodline Keeper" | "Falkenrath Marauders" | "Night Revelers" => e.one(&[Before, Cast, Blood, Olivia]),
                _ if creature => e.one(&[Before, Cast, Blood]),
                _ => e.one(&[Before, Cast]),
            };
            // Traitorous Blood's control is over with the turn.
            let when = if came == Blood { 0 } else { e.of(3) };
            let human = card == "Night Revelers" && e.yes();
            let tapped = e.yes();
            let torch = matches!(card, "Grizzly Bears" | "Falkenrath Marauders" | "Night Revelers");

            let mut g = Game::new(Step::PrecombatMain, who);
            for (land, n) in [("Swamp", 6), ("Mountain", 6), ("Forest", 3)] { g.lands(land, who, n); }
            for p in [P0, P1] { g.library("Forest", p, 10); }
            let id = match came {
                Before => g.put(card, who),
                Cast => g.hand(card, who),
                Blood | Olivia => g.put(card, other),
            };
            if human { g.put("Elder Cathar", other); }
            let torch = torch.then(|| g.put("Blazing Torch", who));
            let blood = g.hand("Traitorous Blood", who);
            // Mana alone, with nothing to spend it on, is passed for a player.
            g.hand("Geistflame", who);
            let olivia = (came == Olivia).then(|| g.put("Olivia Voldaren", who));
            g.start();
            match came {
                Before => {}
                Cast if card == "Ghost Quarter" => g.act(who, &Action::PlayLand { object_id: id }),
                Cast => { g.cast(who, id, &[]); g.resolve_top(); }
                Blood => { g.cast(who, blood, &[obj(id)]); g.resolve_top(); }
                Olivia => {
                    let take = g.ways(olivia.unwrap()).into_iter().find(|a| matches!(a, Action::ActivateAbility { ability_index: 1, targets, .. }
                        if targets[..] == [obj(id)])).expect("a Vampire to take");
                    g.act(who, &take);
                    g.resolve_top();
                }
            }
            if let Some(torch) = torch { g.activate(who, torch, &[obj(id)]); g.resolve_top(); }
            assert_eq!(g.state.get_object(id).map(|o| (o.zone, o.controller)), Some((Zone::Battlefield, who)), "{}", g.log());
            for _ in 0..when {
                let turn = g.state.turn_number;
                while g.state.turn_number == turn || g.state.step != Step::Upkeep { g.pass_or_declare_nothing(); }
            }
            if when > 0 { assert_eq!(g.state.active_player, if when == 1 { other } else { who }); }
            g.give_priority(who);
            g.state.get_object_mut(id).unwrap().tapped = tapped;

            // CR 302.6: since their most recent turn began, which for the
            // other player's turn is still the one it came in.
            let since = came == Before || when == 2;
            let haste = match card {
                "Falkenrath Marauders" => true,
                "Night Revelers" => human || came == Blood,
                _ => came == Blood,
            };
            let taps = card != "Darkthicket Wolf";
            let may = !taps || (!tapped && (!creature || since || haste));
            let ways = g.ways(id);
            assert_eq!(!ways.is_empty(), may, "{card} {came:?}: {ways:?}");
            assert_eq!(g.has(id, Keyword::Haste), haste);
            let Some(way) = ways.last() else {
                let before = position(&g);
                g.tries(who, &if card == "Avacyn's Pilgrim" { Action::ActivateManaAbility { object_id: id, ability_index: 0 } } else {
                    Action::ActivateAbility { object_id: id, ability_index: 0, targets: vec![], tap_plan: vec![], sacrifice: None,
                        x_value: None, source_card_id: None }
                });
                assert_eq!(position(&g), before);
                return;
            };
            g.act(who, way);
            let mana = card == "Avacyn's Pilgrim";
            assert_eq!(g.state.stack.len(), usize::from(!mana), "it is activated");
            if let Some(o) = g.state.get_object(id).filter(|o| o.zone == Zone::Battlefield) { assert_eq!(o.tapped, taps || tapped); }
        });
}

// ---------------------------------------------------------------------------
// CR 702.15c: "If an object is no longer in the zone it's expected to be in
// as an effect causes it to deal damage, its last known information is used
// to determine whether it had lifelink."
// ---------------------------------------------------------------------------

/// How a source of damage stands as it deals it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Source {
    /// Skirsdag Cultist, sacrificed to its own ability.
    Sacrificed,
    /// Skirsdag Cultist, another creature sacrificed and the Cultist there.
    There,
    /// The same, and the Cultist destroyed in response.
    Destroyed,
    /// Pitchburn Devils, whose ability triggers on their dying.
    Dead,
    /// A Blazing Torch the Cultist bears, sacrificed: it deals the damage
    /// itself, and what its bearer has it has not.
    Torch,
}

#[test]
fn a_source_that_is_gone_has_lifelink_if_it_had_as_it_left() {
    use Source::*;
    every("damage a creature deals from the battlefield, sacrificed to its own ability, destroyed in response to it, or \
        dead, and damage its Equipment deals, with lifelink from a Butcher's Cleaver kept or destroyed in response, from \
        Moment of Heroism before or in response, from both or from neither, the creature its controller's own or taken \
        for the turn, by either player, to either player, a creature or a planeswalker",
        |e| {
            let who = e.one(&[P0, P1]);
            let other = opponent(who);
            let source = e.one(&[Sacrificed, There, Destroyed, Dead, Torch]);
            let taken = e.yes();
            let cleaver = e.yes();
            let grudge = cleaver && e.yes();
            // Not, before, in response.
            let heroism = if source == Sacrificed { e.of(2) } else { e.of(3) };
            let recipient = e.of(4);

            let mut g = Game::new(Step::PrecombatMain, who);
            let kills = matches!(source, Destroyed | Dead);
            g.lands("Mountain", who, 1 + 3 * usize::from(taken) + 2 * usize::from(grudge));
            if heroism > 0 { g.lands("Plains", who, 2); }
            if kills { g.lands("Swamp", who, 2); }
            let id = g.put(if source == Dead { "Pitchburn Devils" } else { "Skirsdag Cultist" }, if taken { other } else { who });
            let food = g.put("Walking Corpse", who);
            let boar = g.put("Festerhide Boar", other);
            let walker = g.put("Liliana of the Veil", other);
            set_loyalty(&mut g.state, walker, 5);
            let torch = g.put("Blazing Torch", who);
            let equipment = g.put("Butcher's Cleaver", who);
            let [blood, hero, kill, grudged] = ["Traitorous Blood", "Moment of Heroism", "Victim of Night", "Ancient Grudge"].map(|n| g.hand(n, who));
            for p in [P0, P1] { g.library("Forest", p, 5); }
            if source == Torch { g.state.get_object_mut(torch).unwrap().attached_to = Some(id); }
            if cleaver { g.state.get_object_mut(equipment).unwrap().attached_to = Some(id); }
            g.start();
            if taken { g.cast(who, blood, &[obj(id)]); g.resolve_top(); }
            if heroism == 1 { g.cast(who, hero, &[obj(id)]); g.resolve_top(); }
            let at = [Target::Player(other), Target::Player(who), obj(boar), obj(walker)][recipient].clone();
            let sacrificed = match source { Sacrificed => Some(id), There | Destroyed => Some(food), _ => None };
            let had_as_activated = heroism == 1 || (cleaver && source != Dead);
            if source == Dead {
                g.cast(who, kill, &[obj(id)]);
            } else {
                let way = g.ways(id).into_iter().find(|a| matches!(a, Action::ActivateAbility { targets, sacrifice, .. }
                    if targets[..] == [at.clone()] && *sacrifice == sacrificed)).unwrap_or_else(|| panic!("{:?}", g.ways(id)));
                g.act(who, &way);
            }
            // In response, the Grudge first and then the rest.
            let below = g.state.stack.len();
            if grudge { g.cast(who, grudged, &[obj(equipment)]); while g.state.stack.len() > below { g.pass(); } }
            if heroism == 2 { g.cast(who, hero, &[obj(id)]); while g.state.stack.len() > below { g.pass(); } }
            if source == Destroyed { g.cast(who, kill, &[obj(id)]); while g.state.stack.len() > below { g.pass(); } }
            if source == Dead {
                g.resolve_top();
                g.answer(ResolvedChoice::ChosenTarget(Some(at)));
            }
            assert_eq!(g.zone(id), Some(if matches!(source, There | Torch) { Zone::Battlefield } else { Zone::Graveyard }));
            let life = [who, other].map(|p| g.life(p));
            assert_eq!(life, [20, 20]);
            g.resolve_all();

            // A Cleaver gives lifelink to a Human alone, which the Devils are
            // not, and while it is attached.
            let lifelink = match source {
                Torch => false,
                Sacrificed => had_as_activated,
                There | Destroyed => heroism > 0 || (cleaver && !grudge),
                Dead => heroism > 0,
            };
            let damage = if source == Dead { 3 } else { 2 };
            let to = |n: usize| if recipient == n { damage } else { 0 };
            assert_eq!(g.life(who), 20 - to(1) + if lifelink { damage } else { 0 }, "{source:?}\n{}", g.log());
            assert_eq!(g.life(other), 20 - to(0), "{source:?}: and nobody else gains");
            assert_eq!(g.state.get_object(boar).map(|o| i32::try_from(o.damage_marked).unwrap()).filter(|_| g.zone(boar) == Some(Zone::Battlefield)),
                (to(2) < 3).then_some(to(2)));
            assert_eq!(i32::try_from(counters_of(&g.state, walker, CounterType::Loyalty)).unwrap(), 5 - to(3));
        });
}

// ---------------------------------------------------------------------------
// CR 702.15f: "Multiple instances of lifelink on the same object are
// redundant."
// ---------------------------------------------------------------------------

#[test]
fn lifelink_any_number_of_times_is_lifelink() {
    every("no, one, two, three or four instances of lifelink on one creature: printed or not, from up to two Moments of \
        Heroism and from up to two Butcher's Cleavers, dealing combat damage unblocked to a player or a planeswalker or \
        to a blocker, or damage of its own ability, for either player",
        |e| {
            let who = e.one(&[P0, P1]);
            let other = opponent(who);
            let printed = e.yes();
            let heroisms = e.of(3);
            let cleavers = e.of(3);
            let how = if printed { e.of(3) } else { e.of(4) };
            let mut g = Game::new(Step::PrecombatMain, who);
            for (land, n) in [("Mountain", 3), ("Plains", 10)] { g.lands(land, who, n); }
            // A Vampire that prints lifelink, whom a Cleaver gives none, and
            // a Human who does not.
            let id = g.put(if printed { "Markov Patrician" } else { "Skirsdag Cultist" }, who);
            let food = g.put("Grizzly Bears", who);
            let blocker = g.put("Festerhide Boar", other);
            let walker = g.put("Liliana of the Veil", other);
            set_loyalty(&mut g.state, walker, 20);
            let hero: Vec<ObjectId> = (0..heroisms).map(|_| g.hand("Moment of Heroism", who)).collect();
            let cleaver: Vec<ObjectId> = (0..cleavers).map(|_| g.put("Butcher's Cleaver", who)).collect();
            for p in [P0, P1] { g.library("Forest", p, 5); }
            g.start();
            for c in cleaver { g.activate(who, c, &[obj(id)]); g.resolve_top(); }
            for h in hero { g.cast(who, h, &[obj(id)]); g.resolve_top(); }
            let instances = usize::from(printed) + heroisms + if printed { 0 } else { cleavers };
            let power = i32::try_from(if printed { 3 } else { 2 } + 2 * heroisms + 3 * cleavers).unwrap();
            assert_eq!((g.pt(id).0, g.has(id, Keyword::Lifelink)), (power, instances > 0));

            let damage = if how == 3 {
                let way = g.ways(id).into_iter().find(|a| matches!(a, Action::ActivateAbility { targets, sacrifice, .. }
                    if targets[..] == [Target::Player(other)] && *sacrifice == Some(food))).expect("its ability");
                g.act(who, &way);
                g.resolve_top();
                2
            } else {
                g.advance_to(Step::DeclareAttackers);
                let (attackers, planeswalker_attacks) = if how == 1 { (vec![], vec![(id, walker)]) } else { (vec![(id, other)], vec![]) };
                g.act(who, &Action::DeclareAttackers { attackers, planeswalker_attacks });
                let blocks = [(blocker, id)];
                g.block(if how == 2 { &blocks } else { &[] });
                g.advance_to(Step::PostcombatMain);
                power
            };
            assert_eq!(g.life(who), 20 + if instances > 0 { damage } else { 0 }, "that much, once\n{}", g.log());
            assert_eq!(g.life(other), 20 - if matches!(how, 0 | 3) { damage } else { 0 });
            assert_eq!(i32::try_from(counters_of(&g.state, walker, CounterType::Loyalty)).unwrap(), 20 - if how == 1 { damage } else { 0 });
        });
}

// ---------------------------------------------------------------------------
// CR 702.16m: "Multiple instances of protection from the same quality on the
// same permanent or player are redundant."
// ---------------------------------------------------------------------------

/// What a source is that protection may be from.
const SOURCES: [(&str, &str); 4] = [
    ("Walking Corpse", "Zombie"), ("Markov Patrician", "Vampire"), ("Elder Cathar", "Human"), ("Kalonian Tusker", "Beast"),
];

#[test]
fn protection_any_number_of_times_is_protection() {
    every("no, one or two Spares from Evil on a creature with protection from Zombies, one with protection from Vampires, \
        Werewolves and Zombies, and one with none, blocked by a Zombie, a Vampire, a Human or a creature that is none of \
        these, dealt combat damage by one, or aimed at by an ability of a Human, of a Vampire or of a land, or by an \
        instant, for either player",
        |e| {
            let who = e.one(&[P0, P1]);
            let other = opponent(who);
            let card = e.one(&["Grizzly Bears", "Grave Bramble", "Elite Inquisitor"]);
            let spares = e.of(3);
            // Attacking and blocked, blocking, or aimed at.
            let event = if card == "Grave Bramble" { 1 + e.of(2) } else { e.of(3) };
            let own: &[&str] = match card { "Grave Bramble" => &["Zombie"], "Elite Inquisitor" => &["Vampire", "Werewolf", "Zombie"], _ => &[] };
            // Protection from non-Human creatures is from creatures.
            let protected = |kind: &str, creature: bool| own.contains(&kind) || (spares > 0 && creature && kind != "Human");

            // In combat the creature attacks on its controller's turn and
            // blocks on the other's; the sources that aim are the other's.
            let active = if event == 0 { who } else { other };
            let mut g = Game::new(Step::PrecombatMain, active);
            g.lands("Plains", who, 4);
            for (land, n) in [("Mountain", 4), ("Forest", 4)] { g.lands(land, other, n); }
            let id = g.put(card, who);
            let hands: Vec<ObjectId> = (0..spares).map(|_| g.hand("Spare from Evil", who)).collect();
            for p in [P0, P1] { g.library("Forest", p, 5); }
            if event == 2 {
                let (name, kind, creature) = e.one(&[("Elder of Laurels", "Human", true), ("Olivia Voldaren", "Vampire", true),
                    ("Kessig Wolf Run", "Land", false), ("Brimstone Volley", "Instant", false)]);
                let source = if name == "Brimstone Volley" { g.hand(name, other) } else { g.put(name, other) };
                let bystander = g.put("Kalonian Tusker", who);
                g.start();
                for h in hands { g.cast(who, h, &[]); g.resolve_top(); }
                g.give_priority(other);
                let aimed = |g: &Game, at: ObjectId| g.ways(source).iter().any(|a| match a {
                    Action::CastSpell { targets, .. } | Action::ActivateAbility { targets, .. } => targets[..] == [obj(at)],
                    _ => false,
                });
                assert_eq!(aimed(&g, id), !protected(kind, creature), "{name} at {card}");
                // A creature with nothing of its own beside it has what the
                // Spares give and no more.
                assert_eq!(aimed(&g, bystander), !(spares > 0 && creature && kind != "Human"));
                return;
            }
            let (name, kind) = e.one(&SOURCES);
            let source = g.put(name, other);
            g.start();
            for h in hands { g.cast(who, h, &[]); g.resolve_top(); }
            let shielded = protected(kind, true);
            if event == 0 {
                g.attack(&[id]);
                g.advance_to(Step::DeclareBlockers);
                assert_eq!(g.may_block(source, id), !shielded, "{name} blocking {card}");
                return;
            }
            let was = [who, other].map(|p| g.life(p));
            let (_, toughness) = g.pt(id);
            let power = g.pt(source).0;
            g.attack(&[source]);
            // It may block what it is protected from, and is dealt nothing.
            g.block(&[(id, source)]);
            g.advance_to(Step::EndCombat);
            let dealt = if shielded { 0 } else { power };
            // One with first strike has killed what would have dealt it.
            let first = card == "Elite Inquisitor" && g.zone(source) == Some(Zone::Graveyard);
            let dealt = if first { 0 } else { dealt };
            assert_eq!(g.zone(id), Some(if dealt >= toughness { Zone::Graveyard } else { Zone::Battlefield }), "{name} against {card}");
            if dealt < toughness { assert_eq!(i32::try_from(g.state.get_object(id).unwrap().damage_marked).unwrap(), dealt, "{name} against {card}"); }
            assert_eq!(g.life(who), was[0], "blocked");
            let gained = if name == "Markov Patrician" { dealt } else { 0 };
            assert_eq!(g.life(other), was[1] + gained, "and prevented damage gains nothing");
        });
}

// ---------------------------------------------------------------------------
// CR 705.1: "A coin used in a flip must be a two-sided object with easily
// distinguished sides and equal likelihood that either side lands face up."
// ---------------------------------------------------------------------------

/// From each of 8192 states of the random numbers, one after another, three
/// flips in a row come up in one of eight ways. A coin that lands on either
/// side as likely, whatever it did before, gives each of them 1024 times or
/// about that: a tenth of it is more than three times what chance moves it.
#[test]
fn three_flips_in_a_row_come_up_each_of_the_eight_ways_as_often() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let mut ways = [0u32; 8];
    for state in 0..8192u64 {
        g.state.rng_state = state;
        let way = (0..3).fold(0, |way, _| 2 * way + usize::from(g.state.flip_coin()));
        ways[way] += 1;
    }
    println!("{ways:?}");
    assert!(ways.iter().all(|n| (922..=1126).contains(n)), "{ways:?}");
}

// ---------------------------------------------------------------------------
// CR 712.4: "Players who are allowed to look at a double-faced card may look
// at both sides of that card."
// CR 712.6a: "While a double-faced card is outside the game or in a zone
// other than the battlefield or stack, it has only the characteristics of
// its front face."
// ---------------------------------------------------------------------------

/// The double-faced cards of the pool, front and back.
const DOUBLE_FACED: [[&str; 2]; 20] = [
    ["Bloodline Keeper", "Lord of Lineage"], ["Civilized Scholar", "Homicidal Brute"], ["Cloistered Youth", "Unholy Fiend"],
    ["Daybreak Ranger", "Nightfall Predator"], ["Delver of Secrets", "Insectile Aberration"], ["Garruk Relentless", "Garruk, the Veil-Cursed"],
    ["Gatstaf Shepherd", "Gatstaf Howler"], ["Grizzled Outcasts", "Krallenhorde Wantons"], ["Hanweir Watchkeep", "Bane of Hanweir"],
    ["Instigator Gang", "Wildblood Pack"], ["Kruin Outlaw", "Terror of Kruin Pass"], ["Ludevic's Test Subject", "Ludevic's Abomination"],
    ["Mayor of Avabruck", "Howlpack Alpha"], ["Reckless Waif", "Merciless Predator"], ["Screeching Bat", "Stalking Vampire"],
    ["Thraben Sentry", "Thraben Militia"], ["Tormented Pariah", "Rampaging Werewolf"], ["Ulvenwald Mystics", "Ulvenwald Primordials"],
    ["Village Ironsmith", "Ironfang"], ["Villagers of Estwald", "Howlpack of Estwald"],
];

#[test]
fn the_pool_has_these_double_faced_cards() {
    let reg = registry();
    let mut pairs: Vec<[String; 2]> = reg.all_names().iter().filter_map(|name| {
        let id = reg.get_id_by_name(name)?;
        Some([(*name).to_string(), reg.printed_back_name(id)?.to_string()])
    }).collect();
    pairs.sort();
    pairs.dedup();
    assert_eq!(pairs, DOUBLE_FACED.map(|p| p.map(String::from)));
}

/// Both faces' names and texts, if `who` is shown them of the card `front`.
fn both_sides(g: &Game, who: PlayerId, front: &str) -> Option<[(String, String); 2]> {
    let id = g.reg.get_id_by_name(front).unwrap();
    let view = GameView::for_player(&g.state, who, &g.reg);
    view.double_faces.get(&id).map(|faces| [0, 1].map(|i| (faces[i].name.clone(), faces[i].oracle_text.clone())))
}

#[test]
fn whoever_sees_a_double_faced_card_sees_both_its_sides() {
    every("each of the twenty double-faced cards of either player's, on the battlefield with either face up, as a token \
        that is a copy of it, on the stack, in a graveyard, in exile, in its owner's hand, in their library, and in a hand \
        that Night Terrors has them reveal, before either player",
        |e| {
            let [front, back] = e.one(&DOUBLE_FACED);
            let owner = e.one(&[P0, P1]);
            let other = opponent(owner);
            let place = if front == "Garruk Relentless" { e.of(8) } else { e.of(10) };
            let mut g = Game::new(Step::PrecombatMain, if place == 7 { other } else { owner });
            for land in BASICS { g.lands(land, owner, 6); }
            g.lands("Swamp", other, 3);
            let mut everyone = true;
            match place {
                0 | 1 | 8 | 9 => {
                    let id = g.put(front, owner);
                    if place % 2 == 1 {
                        mtg_engine::cards::helpers::apply_transform(&mut g.state, id, &CARDS.with(Rc::clone));
                        assert_eq!(g.name(id), back);
                    }
                    let copy = g.hand("Cackling Counterpart", owner);
                    g.start();
                    if place >= 8 {
                        g.cast(owner, copy, &[obj(id)]);
                        g.resolve_top();
                        assert_eq!(g.tokens(owner), 1);
                        // The token alone: the card is out of sight.
                        g.state.move_object(id, Zone::Library, &CARDS.with(Rc::clone));
                        g.state.forget_events();
                    }
                }
                2 => { let id = g.hand(front, owner); g.start(); g.cast(owner, id, &[]); assert_eq!(g.zone(id), Some(Zone::Stack)); }
                3 => { g.graveyard(front, owner); g.start(); }
                4 => {
                    let id = g.graveyard(front, owner);
                    g.state.move_object(id, Zone::Exile, &CARDS.with(Rc::clone));
                    g.start();
                }
                5 => { g.hand(front, owner); g.start(); everyone = false; }
                6 => { g.library(front, owner, 1); g.start(); everyone = false; }
                _ => {
                    // Two cards to choose between, so that they are looked at.
                    let id = g.hand(front, owner);
                    g.hand("Grizzly Bears", owner);
                    let terrors = g.hand("Night Terrors", other);
                    g.start();
                    g.cast(other, terrors, &[Target::Player(owner)]);
                    g.resolve_top();
                    assert_eq!(g.prompt().0, other);
                    assert_eq!(GameView::for_player(&g.state, other, &g.reg).revealed_names.get(&id).map(String::as_str), Some(front));
                }
            }
            let card = g.reg.get_id_by_name(front).unwrap();
            let printed = [g.reg.card_data(card).unwrap(), g.reg.face_data_by_name(back).unwrap()].map(|d| (d.name, d.oracle_text));
            assert_eq!([&printed[0].0, &printed[1].0], [front, back]);
            assert_eq!(both_sides(&g, owner, front), Some(printed.clone()), "{front}: its owner");
            assert_eq!(both_sides(&g, other, front), everyone.then_some(printed), "{front}: the other player");
            if !everyone { assert!([front, back].iter().all(|name| !shown(&g, other, name)), "{front} is hidden from them"); }
        });
}

/// A card Delver of Secrets reveals stays on top of the library, and one
/// that Garruk, the Veil-Cursed finds goes to its owner's hand: nobody is
/// asked anything while it is shown, and no view holds it for the other
/// player after. The log is where they are shown it, both its sides.
#[test]
fn a_double_faced_card_revealed_and_put_away_was_shown_from_both_sides() {
    every("each of the twenty double-faced cards on top of its owner's library as their Delver of Secrets looks at it, \
        revealed or not, and each of the nineteen creature cards among them in the library their Garruk, the Veil-Cursed \
        searches, found or not, for either player",
        |e| {
            let [front, back] = e.one(&DOUBLE_FACED);
            let who = e.one(&[P0, P1]);
            let delver = front == "Garruk Relentless" || e.yes();
            let mut g = Game::new(if delver { Step::Untap } else { Step::PrecombatMain }, who);
            let source = g.put(if delver { "Delver of Secrets" } else { "Garruk Relentless" }, who);
            let card = g.library(front, who, 1)[0];
            if delver {
                g.state.priority_player = None;
                g.start();
            } else {
                g.put("Silverchase Fox", who);
                set_loyalty(&mut g.state, source, 2);
                g.start();
                g.resolve_top();
                let minus = g.ways(source).into_iter().find(|a| matches!(a, Action::ActivateLoyaltyAbility { ability_index: 11, .. })).unwrap();
                g.act(who, &minus);
            }
            g.resolve_top();
            let lines = |g: &Game, p: PlayerId| GameView::for_player(&g.state, p, &g.reg).display_log;
            let both = |g: &Game, p: PlayerId| lines(g, p).iter().filter(|l| l.contains(front) && l.contains(back)).count();
            assert_eq!([P0, P1].map(|p| both(&g, p)), [0, 0], "{front}: not yet revealed");
            assert_eq!(both_sides(&g, opponent(who), front).is_some(), delver && front == "Delver of Secrets", "nor seen");
            let revealed = e.yes();
            g.answer(match (delver, revealed) {
                (true, yes) => ResolvedChoice::YesNoDecision(yes),
                (false, true) => ResolvedChoice::ChosenCard(card),
                (false, false) => ResolvedChoice::ChosenTarget(None),
            });
            assert_eq!(g.zone(card), Some(if revealed && !delver { Zone::Hand } else { Zone::Library }));
            assert_eq!([P0, P1].map(|p| both(&g, p)), [usize::from(revealed); 2], "{front}\n{}", g.log());
            // Kept hidden, neither side of it is named (but another Delver is).
            assert_eq!(told(&g, back), revealed, "{front}\n{}", g.log());
            if front != "Delver of Secrets" { assert_eq!(told(&g, front), revealed, "{front}\n{}", g.log()); }
        });
}

/// What an object is: its name, supertypes, types, subtypes, colors, and
/// printed power and toughness.
fn characteristics(g: &Game, id: ObjectId) -> (String, Vec<Supertype>, Vec<CardType>, Vec<String>, Vec<Color>, Option<i32>, Option<i32>) {
    let o = g.state.get_object(id).unwrap();
    (g.name(id), g.state.face_supertypes(id, &g.reg).to_vec(), g.state.card_types_of(id, &g.reg), g.state.subtypes_of(id, &g.reg),
        g.state.colors_of(id, &g.reg), o.power, o.toughness)
}

#[test]
fn off_the_battlefield_a_double_faced_card_is_its_front_face() {
    every("each of the nineteen double-faced creatures put into a graveyard, a hand, a library and exile, and Garruk \
        Relentless put into a graveyard and a hand, with either face up as it goes, by either player, the card their own, \
        the other player's, or the other player's and taken for the turn",
        |e| {
            let [front, back] = e.one(&DOUBLE_FACED);
            let garruk = front == "Garruk Relentless";
            let who = e.one(&[P0, P1]);
            let owner = e.one(&[P0, P1]);
            let taken = owner != who && !garruk && e.yes();
            let turned = e.yes();
            let to = if garruk { e.one(&[Zone::Graveyard, Zone::Hand]) } else { e.one(&[Zone::Graveyard, Zone::Hand, Zone::Library, Zone::Exile]) };
            let mut g = Game::new(Step::PrecombatMain, who);
            // What sends it there, and just the lands to pay for it.
            let (name, land, n) = match (to, garruk) {
                (Zone::Graveyard, false) => ("Blasphemous Act", "Mountain", 8),
                (Zone::Graveyard, true) => ("Brimstone Volley", "Mountain", 3),
                (Zone::Hand, false) => ("Silent Departure", "Island", 1),
                (Zone::Hand, true) => ("Lost in the Mist", "Island", 5),
                (Zone::Library, _) => ("Grasp of Phantoms", "Island", 4),
                _ => ("Fiend Hunter", "Plains", 3),
            };
            let (blood, bait) = (g.hand("Traitorous Blood", who), g.hand("Geistflame", who));
            g.lands("Mountain", who, 3 * usize::from(taken) + usize::from(garruk && to == Zone::Hand));
            g.lands(land, who, n);
            let sends = g.hand(name, who);
            let id = g.put(front, owner);
            if garruk { set_loyalty(&mut g.state, id, 3); }
            for p in [P0, P1] { g.library("Forest", p, 5); }
            g.start();
            if taken { g.cast(who, blood, &[obj(id)]); g.resolve_top(); }
            if turned {
                mtg_engine::cards::helpers::apply_transform(&mut g.state, id, &CARDS.with(Rc::clone));
                g.state.forget_events();
            }
            assert_eq!(g.name(id), if turned { back } else { front });
            assert_eq!(g.state.get_object(id).unwrap().controller, if taken { who } else { owner });
            match to {
                Zone::Graveyard if garruk => { g.cast(who, sends, &[obj(id)]); g.resolve_top(); }
                Zone::Graveyard => { g.cast(who, sends, &[]); g.resolve_top(); }
                Zone::Hand if garruk => {
                    g.cast(who, bait, &[Target::Player(who)]);
                    let at = g.ways(sends).remove(0);
                    g.act(who, &at);
                    while g.state.awaiting_action.is_some() {
                        let want = match g.prompt().1 {
                            ResolutionChoiceKind::ChooseTargetSet { options, .. } => if options.contains(&obj(id)) { id } else { bait },
                            other => panic!("{other:?}"),
                        };
                        g.answer(ResolvedChoice::ChosenTargetSet(vec![obj(want)]));
                    }
                    g.resolve_top();
                }
                Zone::Hand | Zone::Library => { g.cast(who, sends, &[obj(id)]); g.resolve_top(); }
                _ => { g.cast(who, sends, &[]); g.resolve_top(); g.resolve_top(); g.choose(id); }
            }
            assert_eq!(g.zone(id), Some(to), "{}", g.log());

            // Its front face as printed, and nothing of the other.
            let card = g.reg.card_data(g.reg.get_id_by_name(front).unwrap()).unwrap();
            let colors: Vec<Color> = Color::ALL.into_iter()
                .filter(|&c| card.cost.as_ref().is_some_and(|cost| cost.symbols.contains(&ManaSymbol::Colored(c)))).collect();
            assert_eq!(characteristics(&g, id), (front.to_string(), card.supertypes.clone(), card.card_types.clone(), card.subtypes.clone(),
                colors, card.power, card.toughness), "{front}");
            let o = g.state.get_object(id).unwrap();
            assert!(!o.is_transformed);
            assert_eq!((o.controller, o.owner), (owner, owner));
            let view = GameView::for_player(&g.state, owner, &g.reg);
            let cards = match to {
                Zone::Graveyard => view.graveyards.iter().find(|(p, _)| *p == owner).unwrap().1.clone(),
                Zone::Hand => view.your_hand,
                Zone::Library => view.your_library_cards,
                _ => view.exile,
            };
            let shown = cards.iter().find(|c| c.object_id == id).expect("it is there");
            assert_eq!((&shown.name, &shown.oracle_text, &shown.cost, shown.power, shown.toughness),
                (&card.name, &card.oracle_text, &card.cost, card.power, card.toughness));
        });
}
