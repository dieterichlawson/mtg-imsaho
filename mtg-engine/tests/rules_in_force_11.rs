//! Rules of the first part of the Comprehensive Rules in force (sections
//! 100 to 122, effective November 6, 2026) whose proofs, read again by a
//! second reader, did not play what the rule ranges over. Each test plays
//! every combination of what its rule names through the engine's own game
//! loop, and works out what must happen from the rule.

mod common;
#[path = "common/every.rs"]
mod every;
use common::*;
use every::every;
use mtg_engine::actions::{Action, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine::{self, Decklist, GameConfig, LegalActions};
use mtg_engine::state::{AwaitingAction, StackEntry};
use mtg_engine::types::*;
use std::cell::RefCell;
use std::collections::BTreeSet;

/// A game played one decision at a time through the engine's loop.
#[derive(Clone)]
struct Game {
    state: GameState,
    reg: std::rc::Rc<CardRegistry>,
}

impl Game {
    fn new(reg: &std::rc::Rc<CardRegistry>, step: Step, active: PlayerId) -> Self {
        let mut state = game_at_step(step, active);
        state.observe_every_submit = true;
        Self { state, reg: reg.clone() }
    }
    fn put(&mut self, name: &str, who: PlayerId) -> ObjectId {
        named_permanent(&mut self.state, &self.reg, name, who)
    }
    fn lands(&mut self, name: &str, who: PlayerId, n: usize) -> Vec<ObjectId> {
        (0..n).map(|_| self.put(name, who)).collect()
    }
    fn hand(&mut self, name: &str, who: PlayerId) -> ObjectId {
        spell_in_hand(&mut self.state, &self.reg, name, who)
    }
    fn library(&mut self, name: &str, who: PlayerId, n: usize) -> Vec<ObjectId> {
        stock_library_with(&mut self.state, &self.reg, who, name, n)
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
    fn over(&self) -> bool { self.state.result.is_some() }
    fn holder(&self) -> PlayerId {
        assert!(self.state.awaiting_action.is_none(), "a prompt is open: {:?}\n{}", self.state.awaiting_action, self.log());
        self.state.priority_player.expect("someone has priority")
    }
    fn pass(&mut self) { let p = self.holder(); self.act(p, &Action::PassPriority); }
    fn give_priority(&mut self, who: PlayerId) {
        if self.holder() != who { self.pass(); }
        assert_eq!(self.holder(), who);
    }
    /// Both players pass: the top of the stack resolves (up to its first question).
    fn resolve_top(&mut self) {
        assert!(!self.state.stack.is_empty(), "nothing to resolve\n{}", self.log());
        self.pass();
        if self.state.awaiting_action.is_none() && !self.over() { self.pass(); }
    }
    /// Resolve until the stack is empty, a question is asked or the game is over.
    fn resolve_all(&mut self) {
        while !self.over() && self.state.awaiting_action.is_none() && !self.state.stack.is_empty() {
            self.resolve_top();
        }
    }

    fn cast(&mut self, who: PlayerId, spell: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        let legal = self.legal();
        let action = legal.actions.iter().find(|a| matches!(a,
            Action::CastSpell { object_id, targets: t, .. } if *object_id == spell && t.as_slice() == targets))
            .unwrap_or_else(|| panic!("{} at {targets:?} is not offered; offered {:?}",
                self.state.obj_name(spell), legal.actions)).clone();
        self.act(who, &action);
    }

    /// The next decision of a turn in which nothing is done: a pass, or no
    /// attacker, or no blocker declared.
    fn idle(&mut self) {
        let active = self.state.active_player;
        match &self.state.awaiting_action {
            None => self.pass(),
            Some(AwaitingAction::DeclareAttackers) => self.attack(&[]),
            Some(AwaitingAction::DeclareBlockers { .. }) =>
                self.act(other(active), &Action::DeclareBlockers { assignments: vec![] }),
            Some(ask) => panic!("on the way: {ask:?}\n{}", self.log()),
        }
    }
    fn attack(&mut self, attackers: &[ObjectId]) {
        let active = self.state.active_player;
        self.act(active, &Action::DeclareAttackers {
            attackers: attackers.iter().map(|&a| (a, other(active))).collect(), planeswalker_attacks: vec![] });
    }
    /// On, attacking with `attackers` and blocking with none, until a player
    /// has priority in `step`.
    fn reach(&mut self, step: Step, attackers: &[ObjectId]) {
        for _ in 0..60 {
            if self.state.step == step && self.state.awaiting_action.is_none() { return; }
            if matches!(self.state.awaiting_action, Some(AwaitingAction::DeclareAttackers)) {
                self.attack(attackers);
            } else {
                self.idle();
            }
        }
        panic!("{step:?} is never reached\n{}", self.log());
    }

    fn log(&self) -> String {
        self.state.game_log.iter().rev().take(40).rev().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}

fn cards() -> std::rc::Rc<CardRegistry> { std::rc::Rc::new(registry()) }
fn obj(id: ObjectId) -> Target { Target::Object(id) }
fn other(p: PlayerId) -> PlayerId { if p == P0 { P1 } else { P0 } }
fn at(p: PlayerId) -> usize { usize::from(p.0) }

/// The steps in which the players are always given priority.
const STEPS: [Step; 10] = [Step::Upkeep, Step::Draw, Step::PrecombatMain, Step::BeginCombat, Step::DeclareAttackers,
    Step::DeclareBlockers, Step::CombatDamage, Step::EndCombat, Step::PostcombatMain, Step::EndStep];

// -------------------------------------------------- 103: starting the game

/// CR 103.3: "each player shuffles their deck so that the cards are in a
/// random order. [...] The players' decks become their libraries."
///
/// Two decks of twelve cards, one of them marked in each, set up from each
/// seed of a range: every card of a deck is in its owner's library or hand
/// and no other is, and the two marked cards come up in every pair of
/// places, so neither deck's order hangs on the other's.
#[test]
fn every_start_puts_each_card_anywhere_in_its_owners_library() {
    let reg = cards();
    let decks = [("Forest", "Grizzly Bears"), ("Swamp", "Walking Corpse")];
    // Where the marked card of a deck is: in the opening hand, or at which
    // of the five places of the library left.
    let seen = RefCell::new(BTreeSet::new());
    every("two decks of twelve cards with one marked in each, set up from each seed from 0 to 799, either player starting",
        |e| {
            let seed = e.number(0..=799);
            let starter = e.one(&[P0, P1]);
            let s = engine::setup_game(&GameConfig {
                player_names: vec!["P0".into(), "P1".into()],
                decklists: decks.iter().map(|(plain, marked)|
                    Decklist { entries: vec![((*plain).into(), 11), ((*marked).into(), 1)] }).collect(),
                starting_life: 20,
                starting_player: Some(starter),
                rng_seed: Some(u64::try_from(seed).unwrap()),
            }, &reg);
            let places: Vec<Option<usize>> = [P0, P1].into_iter().zip(decks).map(|(p, (plain, marked))| {
                let library = &s.get_player(p).library_order;
                let hand: Vec<ObjectId> = s.objects_in_zone(Zone::Hand, p).iter().map(|o| o.id).collect();
                assert_eq!((hand.len(), library.len()), (7, 5));
                let all: BTreeSet<ObjectId> = hand.iter().chain(library).copied().collect();
                let mut names: Vec<String> = all.iter().map(|&c| s.name_of(c, &reg)).collect();
                names.sort();
                let mut deck: Vec<String> = std::iter::repeat_n(plain.to_string(), 11).chain([marked.to_string()]).collect();
                deck.sort();
                assert_eq!(names, deck, "each card of the deck once, and no other");
                assert!(all.iter().all(|&c| s.get_object(c).unwrap().owner == p));
                library.iter().position(|&c| s.name_of(c, &reg) == marked)
            }).collect();
            seen.borrow_mut().insert((places[0], places[1]));
        });
    assert_eq!(seen.borrow().len(), 6 * 6, "every pair of places comes up");
}

/// CR 103.5: "a player shuffles the cards in their hand back into their
/// library, draws a new hand of cards equal to their starting hand size,
/// then puts a number of those cards equal to the number of times that
/// player has taken a mulligan on the bottom of their library in any order.
/// Once a player chooses not to take a mulligan, the remaining cards become
/// that player's opening hand".
#[test]
fn every_mulligan_puts_the_cards_named_on_the_bottom_in_the_order_named() {
    let reg = cards();
    let deck = Decklist { entries: vec![("Forest".into(), 8), ("Swamp".into(), 8)] };
    every("one to three mulligans taken by either player, starting or not, and at the last every choice of the cards to put back and every order of them",
        |e| {
            let who = e.one(&[P0, P1]);
            let starter = e.one(&[P0, P1]);
            let taken = 1 + e.of(3);
            let mut g = Game { reg: reg.clone(), state: engine::setup_game(&GameConfig {
                player_names: vec!["P0".into(), "P1".into()],
                decklists: vec![deck.clone(), deck.clone()],
                starting_life: 20,
                starting_player: Some(starter),
                rng_seed: Some(11),
            }, &reg) };
            g.state.observe_every_submit = true;
            let hand = |g: &Game, p: PlayerId| -> Vec<ObjectId> { g.state.objects_in_zone(Zone::Hand, p).iter().map(|o| o.id).collect() };
            let theirs = hand(&g, other(who));
            for n in 1..=taken {
                // Each declares while they have not kept, the starting player first.
                for p in [starter, other(starter)] {
                    if p == who { g.act(p, &Action::MulliganMull); } else if n == 1 { g.act(p, &Action::MulliganKeep); }
                }
                let seven = hand(&g, who);
                assert_eq!(seven.len(), 7, "seven new cards, however many mulligans were taken");
                let library = g.state.get_player(who).library_order.clone();
                assert_eq!(library.len(), 9);
                let mut left = seven.clone();
                let back: Vec<ObjectId> = (0..n)
                    .map(|_| left.remove(if n == taken { e.of(left.len()) } else { 0 })).collect();
                g.act(who, &Action::BottomCards { cards: back.clone() });
                assert_eq!(hand(&g, who), left, "the others stay in the hand");
                let want: Vec<ObjectId> = library.into_iter().chain(back).collect();
                assert_eq!(g.state.get_player(who).library_order, want, "under the library, in the order named");
            }
            let kept = hand(&g, who);
            g.act(who, &Action::MulliganKeep);
            assert!(!engine::in_mulligan_phase(&g.state), "nobody has a mulligan left to declare");
            assert_eq!(g.state.active_player, starter);
            assert_eq!(hand(&g, who), kept, "the opening hand");
            assert_eq!(hand(&g, other(who)), theirs, "the other player's stays theirs");
        });
}

// ------------------------------------------------------ 106.4: the mana pool

/// CR 106.4: mana "can stay in the player's mana pool as unspent mana. Each
/// player's mana pool empties at the end of each step and phase".
///
/// In each step a player is given priority in, the cleanup step after a
/// state-based action among them, either player or both tap for mana of each
/// type: it is there through a spell that resolves in the step, and none of
/// it is left as the next step begins.
#[test]
fn every_mana_pool_keeps_its_mana_through_a_step_and_loses_it_as_the_step_ends() {
    let reg = cards();
    let makers = [("Plains", ManaType::White), ("Island", ManaType::Blue), ("Swamp", ManaType::Black),
        ("Mountain", ManaType::Red), ("Forest", ManaType::Green), ("Ghost Quarter", ManaType::Colorless)];
    every("mana of each type, or of all six, tapped for by either player or both, in each step in which there is priority, on either player's turn",
        |e| {
            let active = e.one(&[P0, P1]);
            let step = e.one(&[STEPS.as_slice(), &[Step::Cleanup]].concat());
            let floats = e.one(&[vec![P0], vec![P1], vec![P0, P1]]);
            let of = e.of(7);
            let mut g = Game::new(&reg, Step::Upkeep, active);
            let makers: Vec<(&str, ManaType)> = if of == 6 { makers.to_vec() } else { vec![makers[of]] };
            let sources: Vec<(PlayerId, ObjectId, ManaType)> = floats.iter()
                .flat_map(|&p| makers.iter().map(move |&(name, t)| (p, name, t))).collect::<Vec<_>>().into_iter()
                .map(|(p, name, t)| (p, g.put(name, p), t)).collect();
            g.library("Forest", P0, 5);
            g.library("Forest", P1, 5);
            let attacker = g.put("Grizzly Bears", active);
            // Something either player could always do: the engine passes for a
            // player who could do nothing but tap for mana.
            for p in [P0, P1] { g.put("Ghoulcaller's Bell", p); }
            // The spell that resolves with the mana floating, paid for with a
            // mana of its own.
            let bolt = g.hand("Lightning Bolt", active);
            let mountain = g.put("Mountain", active);
            let mut ghost = None;
            if step == Step::Cleanup {
                // A 2/1 that Heartless Summoning makes a 1/0 as the turn's
                // Giant Growth ends (CR 514.3a).
                g.lands("Swamp", active, 2);
                g.lands("Forest", active, 1);
                ghost = Some((g.put("Vampire Interloper", active), g.hand("Heartless Summoning", active), g.hand("Giant Growth", active)));
            }
            g.start();
            if let Some((bat, summoning, growth)) = ghost {
                g.reach(Step::PostcombatMain, &[]);
                g.cast(active, summoning, &[]);
                g.cast(active, growth, &[obj(bat)]);
                g.resolve_all();
                // What the two were paid for with is no matter here.
                for &(_, source, _) in &sources { g.state.get_object_mut(source).unwrap().tapped = false; }
            }
            g.reach(step, &[attacker]);
            assert_eq!(g.holder(), active);
            assert!(g.state.players.iter().all(|p| p.mana_pool.is_empty()), "nothing floats as the step begins");
            for p in [active, other(active)] {
                let mine: Vec<_> = sources.iter().filter(|s| s.0 == p).collect();
                if mine.is_empty() { continue; }
                g.give_priority(p);
                for &&(_, source, t) in &mine {
                    let tap = g.legal().actions.iter().find(|a| matches!(a, Action::ActivateManaAbility { object_id, .. }
                        if *object_id == source)).unwrap_or_else(|| panic!("{t:?} is not offered")).clone();
                    g.act(p, &tap);
                }
            }
            let pools = |g: &Game| -> Vec<(PlayerId, ManaType, u32)> {
                g.state.players.iter().flat_map(|p| p.mana_pool.mana.iter().filter(|(_, &n)| n > 0)
                    .map(|(&t, &n)| (p.id, t, n)).collect::<Vec<_>>()).collect()
            };
            let mut floated: Vec<(PlayerId, ManaType, u32)> = sources.iter().map(|&(p, _, t)| (p, t, 1)).collect();
            floated.sort_unstable();
            let is = |g: &Game| { let mut p = pools(g); p.sort_unstable(); p };
            assert_eq!(is(&g), floated, "each has the mana they tapped for");
            g.give_priority(active);
            let tap = Action::ActivateManaAbility { object_id: mountain, ability_index: 0 };
            g.act(active, &tap);
            g.cast(active, bolt, &[Target::Player(other(active))]);
            assert_eq!(is(&g), floated, "the bolt took the one red mana it costs");
            g.resolve_top();
            assert!(g.state.stack.is_empty());
            assert_eq!(g.state.get_player(other(active)).life, if matches!(step, Step::CombatDamage | Step::EndCombat | Step::PostcombatMain | Step::EndStep) { 15 } else { 17 });
            assert_eq!((g.state.step, is(&g)), (step, floated), "and through the resolution it stays");
            let turn = g.state.turn_number;
            g.pass();
            g.pass();
            assert!((g.state.step, g.state.turn_number) != (step, turn), "the step is over");
            assert_eq!(is(&g), [], "and what was not spent is lost");
        });
}

// ----------------------------------------------------------- 107: numbers

/// CR 107.1a: a spell or ability that could make a fraction says whether to
/// round up or down. Endless Ranks of the Dead: "At the beginning of your
/// upkeep, create X 2/2 black Zombie creature tokens, where X is half the
/// number of Zombies you control, rounded down."
#[test]
fn every_number_of_zombies_makes_half_as_many_more_rounded_down() {
    let reg = cards();
    every("none to nine Zombies of its controller, cards and tokens in every mixture, beside none to three of the other player, for either player",
        |e| {
            let who = e.one(&[P0, P1]);
            let zombies = e.of(10);
            let tokens = e.of(zombies + 1);
            let theirs = e.of(4);
            let mut g = Game::new(&reg, Step::Untap, who);
            g.put("Endless Ranks of the Dead", who);
            for i in 0..zombies {
                let z = g.put("Walking Corpse", who);
                g.state.get_object_mut(z).unwrap().is_token = i < tokens;
            }
            for _ in 0..theirs { g.put("Walking Corpse", other(who)); }
            g.library("Forest", who, 3);
            g.state.priority_player = None;
            g.start();
            assert_eq!(g.state.step, Step::Upkeep);
            g.resolve_all();
            let count = |g: &Game, p: PlayerId| g.state.objects_in_zone(Zone::Battlefield, p).iter()
                .filter(|o| g.state.is_creature(o.id, &g.reg)).count();
            assert_eq!(count(&g, who), zombies + zombies / 2, "{zombies} and half of them, a whole number");
            assert_eq!(count(&g, other(who)), theirs, "the other player's are not counted and none is made for them");
        });
}

// ------------------------------------------- 116, 117: timing and priority

/// What is on the stack, as the rules have it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum On { Spell(ObjectId), Ability(ObjectId) }

/// The timing rules, kept beside the engine: who has priority, who passed
/// since anybody last did anything, and what is on the stack.
#[derive(Clone)]
struct Rules {
    active: PlayerId,
    main: bool,
    holder: PlayerId,
    passed: bool,
    stack: Vec<On>,
    /// What each player has yet to use.
    instant: [Option<ObjectId>; 2],
    sorcery: [Option<ObjectId>; 2],
    land: [Option<ObjectId>; 2],
    bell: [Option<ObjectId>; 2],
    mountain: [Option<ObjectId>; 2],
}

/// CR 117.1a: "A player may cast an instant spell any time they have
/// priority. A player may cast a noninstant spell during their main phase
/// any time they have priority and the stack is empty." 117.1b and 117.1d:
/// an activated ability and a mana ability whenever they have priority.
/// 117.1c, 116.2a: a land in their main phase with the stack empty, once a
/// turn. 117.3b: "The active player receives priority after a spell or
/// ability (other than a mana ability) resolves." 117.3c: who casts,
/// activates or takes a special action has priority afterward. 117.3d: who
/// passes gives it to the next. 117.4: "If all players pass in succession
/// (that is, if all players pass without taking any actions in between
/// passing), the spell or ability on top of the stack resolves or, if the
/// stack is empty, the phase or step ends." 117.7: what is cast in response
/// resolves first.
///
/// Each player has an instant, a sorcery, a land, a Ghoulcaller's Bell and a
/// Mountain. From each step, every sequence of the moves the rules allow is
/// played, and at each decision the engine's holder of priority, its stack
/// and all it offers are what the rules say.
#[test]
fn every_sequence_of_moves_hands_priority_on_as_the_rules_say() {
    let reg = cards();
    let positions = RefCell::new(0u32);
    every("each step in which the players have priority, on either player's turn, and from each every sequence of five moves of all that the rules allow: a pass, an instant, a sorcery, a land, an activated ability or a mana ability",
        |e| {
            let active = e.one(&[P0, P1]);
            let step = e.one(&STEPS);
            let mut g = Game::new(&reg, Step::Upkeep, active);
            let attacker = g.put("Grizzly Bears", active);
            for p in [P0, P1] {
                // One each never uses: the engine passes for a player who
                // has nothing to do but tap for mana.
                g.put("Ghoulcaller's Bell", p);
                // Cards drawn that nobody has the mana to cast.
                g.library("Kalonian Tusker", p, 12);
            }
            let mut each = |name: &str, zone: Zone| [P0, P1].map(|p| Some(match zone {
                Zone::Hand => g.hand(name, p),
                _ => g.put(name, p),
            }));
            let instant = each("Think Twice", Zone::Hand);
            let sorcery = each("Divination", Zone::Hand);
            let land = each("Forest", Zone::Hand);
            let bell = each("Ghoulcaller's Bell", Zone::Battlefield);
            let mountain = each("Mountain", Zone::Battlefield);
            g.start();
            g.reach(step, &[attacker]);
            // Think Twice and Divination are paid for with these, so that the
            // Mountain is tapped by nothing but its player.
            for p in [P0, P1] { g.state.get_player_mut(p).mana_pool.add(ManaType::Blue, 5); }
            let rules = Rules { active, main: matches!(step, Step::PrecombatMain | Step::PostcombatMain),
                holder: active, passed: false, stack: vec![], instant, sorcery, land, bell, mountain };
            play(&g, &rules, step, 5, &positions);
        });
    println!("{} positions", positions.borrow());
}

/// Hold the engine to the rules in this position, and in every position any
/// `moves` moves from it lead to.
fn play(g: &Game, rules: &Rules, step: Step, moves: u32, positions: &RefCell<u32>) {
    *positions.borrow_mut() += 1;
    let who = rules.holder;
    let i = at(who);
    assert_eq!(g.holder(), who, "who has priority\n{}", g.log());
    assert_eq!(g.state.step, step);
    let on: Vec<On> = g.state.stack.iter().map(|s| match s {
        StackEntry::Spell(id) => On::Spell(*id),
        StackEntry::Ability { source_id, .. } => On::Ability(*source_id),
        StackEntry::Trigger(t) => panic!("nothing triggers here: {t:?}"),
    }).collect();
    assert_eq!(on, rules.stack, "what is on the stack");
    let sorcery_time = rules.main && who == rules.active && rules.stack.is_empty();
    let may: [Option<ObjectId>; 5] = [
        rules.instant[i],
        rules.sorcery[i].filter(|_| sorcery_time),
        rules.land[i].filter(|_| sorcery_time),
        rules.bell[i],
        rules.mountain[i],
    ];
    let offers = g.legal().actions;
    // Of all it offers, no more than one way of each is a kind of its own:
    // each player's second Bell is offered too, and is a move of a kind
    // played here.
    for (n, card) in [rules.instant, rules.sorcery, rules.land, rules.bell, rules.mountain].into_iter().enumerate() {
        for owner in [P0, P1] {
            let Some(card) = card[at(owner)] else { continue };
            let offered = offers.iter().any(|a| match a {
                Action::CastSpell { object_id, .. } | Action::PlayLand { object_id }
                | Action::ActivateAbility { object_id, .. } | Action::ActivateManaAbility { object_id, .. } => *object_id == card,
                _ => false,
            });
            assert_eq!(offered, owner == who && may[n].is_some(),
                "{} of p{} offered to p{} in {step:?} of p{}'s turn, {} on the stack",
                g.state.obj_name(card), owner.0, who.0, rules.active.0, rules.stack.len());
        }
    }
    if moves == 0 { return; }

    // A pass.
    let mut next = g.clone();
    next.act(who, &Action::PassPriority);
    let mut then = rules.clone();
    if rules.passed && rules.stack.is_empty() {
        assert_ne!(next.state.step, step, "both passed with nothing on the stack, and the step is over");
        let first = if step == Step::EndStep { other(rules.active) } else { rules.active };
        assert_eq!(next.state.active_player, first);
        if next.state.awaiting_action.is_none() {
            assert_eq!(next.state.priority_player, Some(first), "the active player has it first in the next step (117.3a)");
        }
    } else {
        if rules.passed {
            then.stack.pop();
            then.passed = false;
            then.holder = rules.active;
        } else {
            then.passed = true;
            then.holder = other(who);
        }
        play(&next, &then, step, moves - 1, positions);
    }

    // Anything else: the player has priority again, and nobody has passed.
    for (n, card) in may.into_iter().enumerate() {
        let Some(card) = card else { continue };
        let action = offers.iter().find(|a| match a {
            Action::CastSpell { object_id, .. } | Action::PlayLand { object_id }
            | Action::ActivateAbility { object_id, .. } | Action::ActivateManaAbility { object_id, .. } => *object_id == card,
            _ => false,
        }).unwrap();
        let mut next = g.clone();
        next.act(who, action);
        let mut then = rules.clone();
        then.passed = false;
        match n {
            0 => { then.instant[i] = None; then.stack.push(On::Spell(card)); }
            1 => { then.sorcery[i] = None; then.stack.push(On::Spell(card)); }
            2 => then.land[i] = None,
            3 => { then.bell[i] = None; then.stack.push(On::Ability(card)); }
            _ => then.mountain[i] = None,
        }
        play(&next, &then, step, moves - 1, positions);
    }
}
