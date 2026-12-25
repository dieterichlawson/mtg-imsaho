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
use mtg_engine::actions::{Action, CombatPrompt, ResolvedChoice, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine::{self, Decklist, GameConfig, LegalActions};
use mtg_engine::state::{AwaitingAction, ResolutionChoiceKind, StackEntry};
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

    fn zone(&self, id: ObjectId) -> Option<Zone> { self.state.get_object(id).map(|o| o.zone) }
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

/// CR 117.1d: "A player may activate a mana ability whenever they have
/// priority". 508.1d: a creature that must attack need not if it is tapped.
///
/// The engine passes for a player who has nothing to do but tap for mana.
/// That is right only where the tap can change nothing: a creature that
/// makes mana and must attack is spared the attack by it. An Avacyn's Pilgrim
/// that must attack or need not, and that can or cannot be tapped for mana,
/// of a player with nothing else at all to do: they are asked before the
/// attack exactly when it would otherwise have to attack, and it does not
/// attack if they tap it then.
#[test]
fn every_creature_that_must_attack_may_be_tapped_for_its_mana_first() {
    let reg = cards();
    every("an Avacyn's Pilgrim of either player made to attack by Curse of the Nightly Hunt, by Furor of the Bitten or by nothing, able to be tapped, tapped, new this turn or under a Pacifism, tapped for mana as soon as its controller is asked or not at all, with every pass asked for or only those that matter, on its controller's turn and the other player's",
        |e| {
            let who = e.one(&[P0, P1]);
            let active = e.one(&[P0, P1]);
            let made = e.of(3);
            let how = e.of(4);
            let tap = e.yes();
            let mut g = Game::new(&reg, Step::Upkeep, active);
            g.state.observe_every_submit = e.yes();
            let pilgrim = g.put("Avacyn's Pilgrim", who);
            match made {
                0 => { let curse = g.put("Curse of the Nightly Hunt", other(who)); g.state.get_object_mut(curse).unwrap().attached_to_player = Some(who); }
                1 => { let furor = g.put("Furor of the Bitten", other(who)); g.state.get_object_mut(furor).unwrap().attached_to = Some(pilgrim); }
                _ => {}
            }
            match how {
                1 => g.state.get_object_mut(pilgrim).unwrap().tapped = true,
                2 => g.state.get_object_mut(pilgrim).unwrap().summoning_sick = true,
                3 => { let pacifism = g.put("Pacifism", other(who)); g.state.get_object_mut(pacifism).unwrap().attached_to = Some(pilgrim); }
                _ => {}
            }
            // Cards drawn that they cannot cast.
            g.library("Kalonian Tusker", P0, 3);
            g.library("Kalonian Tusker", P1, 3);
            g.state.forget_events();
            let turn = g.state.turn_number;
            assert!(g.state.objects_in_zone(Zone::Hand, who).is_empty());
            let ability = Action::ActivateManaAbility { object_id: pilgrim, ability_index: 0 };
            let (mut asked, mut tapped) = (false, false);
            let mut attacked = None;
            engine::resume_game_loop(&mut g.state, &reg, |s, p, legal| {
                if s.turn_number != turn { return Action::AbandonGame; }
                if let Some(engine_prompt) = &legal.combat_prompt {
                    let CombatPrompt::ChooseAttackers { eligible, must_attack, .. } = engine_prompt
                        else { return Action::DeclareBlockers { assignments: vec![] } };
                    assert_eq!(p, active);
                    attacked = Some(must_attack.contains(&pilgrim));
                    assert!(must_attack.iter().all(|m| eligible.contains(m)));
                    return Action::DeclareAttackers { attackers: must_attack.iter().map(|&m| (m, other(active))).collect(), planeswalker_attacks: vec![] };
                }
                // Before the attack its controller may tap it.
                if attacked.is_none() && p == who && legal.permits(&ability) {
                    asked = true;
                    if tap && !tapped { tapped = true; return ability.clone(); }
                }
                Action::PassPriority
            });
            let must = made < 2 && how == 0 && active == who;
            assert_eq!(asked, must, "asked before the attack exactly when it matters\n{}", g.log());
            assert_eq!(attacked.unwrap_or(false), must && !tap, "it attacks\n{}", g.log());
            assert_eq!(g.state.get_player(other(who)).life, 20 - if must && !tap { if made == 1 { 3 } else { 1 } } else { 0 });
        });
}

// ------------------------- 109.4b, 109.5, 113.7a, 113.8: whose ability it is

/// What a player has that an ability of a permanent of theirs may change.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct Side { life: i32, hand: i32, library: i32, graveyard: i32, tokens: i32 }

const NONE: Side = Side { life: 0, hand: 0, library: 0, graveyard: 0, tokens: 0 };

impl Side {
    fn of(g: &Game, p: PlayerId) -> Self {
        let count = |z: Zone| i32::try_from(g.state.objects_in_zone(z, p).len()).unwrap();
        Self {
            life: g.state.get_player(p).life,
            hand: count(Zone::Hand),
            library: i32::try_from(g.state.get_player(p).library_order.len()).unwrap(),
            graveyard: count(Zone::Graveyard),
            tokens: i32::try_from(g.state.objects_in_zone(Zone::Battlefield, p).iter().filter(|o| o.is_token).count()).unwrap(),
        }
    }
    fn less(self, from: Self) -> Self {
        Self { life: self.life - from.life, hand: self.hand - from.hand, library: self.library - from.library,
            graveyard: self.graveyard - from.graveyard, tokens: self.tokens - from.tokens }
    }
}

/// What makes an ability of a permanent trigger, or that it is activated.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Event { Upkeep, EndStep, Enters, AnotherEnters, AnotherDies, Attacks, HitsPlayer, HitsAndKills, Mills, Activated }

/// What happens before the ability resolves: nothing, the other player's
/// Olivia Voldaren takes the source, or it is exiled.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Then { Nothing, Taken, Gone }

/// A creature, on its back face or not, with an ability that says "you",
/// and what that does to its controller and to the other player.
struct Yours { name: &'static str, back: bool, event: Event, you: Side, they: Side }

const YOURS: &[Yours] = &[
    // At the beginning of your upkeep, mill two cards.
    Yours { name: "Splinterfright", back: false, event: Event::Upkeep, you: Side { library: -2, graveyard: 2, ..NONE }, they: NONE },
    // Target player draws a card and loses 1 life: aimed at the other.
    Yours { name: "Bloodgift Demon", back: false, event: Event::Upkeep, you: NONE, they: Side { life: -1, hand: 1, library: -1, ..NONE } },
    // Return an instant or sorcery card at random from your graveyard to your hand.
    Yours { name: "Charmbreaker Devils", back: false, event: Event::Upkeep, you: Side { hand: 1, graveyard: -1, ..NONE }, they: NONE },
    // Return target Spirit card from your graveyard to your hand.
    Yours { name: "Angel of Flight Alabaster", back: false, event: Event::Upkeep, you: Side { hand: 1, graveyard: -1, ..NONE }, they: NONE },
    // You may transform this creature.
    Yours { name: "Cloistered Youth", back: false, event: Event::Upkeep, you: NONE, they: NONE },
    // Look at the top card of your library. You may reveal that card.
    Yours { name: "Delver of Secrets", back: false, event: Event::Upkeep, you: NONE, they: NONE },
    // You may pay {2}{B}{B}. If you do, transform this creature.
    Yours { name: "Screeching Bat", back: false, event: Event::Upkeep, you: NONE, they: NONE },
    // At the beginning of your end step, you lose 1 life.
    Yours { name: "Cloistered Youth", back: true, event: Event::EndStep, you: Side { life: -1, ..NONE }, they: NONE },
    // Create a 2/2 green Wolf creature token.
    Yours { name: "Mayor of Avabruck", back: true, event: Event::EndStep, you: Side { tokens: 1, ..NONE }, they: NONE },
    // Mill four cards.
    Yours { name: "Armored Skaab", back: false, event: Event::Enters, you: Side { library: -4, graveyard: 4, ..NONE }, they: NONE },
    // Return a Zombie card at random from your graveyard to your hand.
    Yours { name: "Ghoulraiser", back: false, event: Event::Enters, you: Side { hand: 1, graveyard: -1, ..NONE }, they: NONE },
    // Create two 1/1 white Spirit creature tokens with flying.
    Yours { name: "Geist-Honored Monk", back: false, event: Event::Enters, you: Side { tokens: 2, ..NONE }, they: NONE },
    // You gain 5 life.
    Yours { name: "Hollowhenge Scavenger", back: false, event: Event::Enters, you: Side { life: 5, ..NONE }, they: NONE },
    // Return a creature card at random from your graveyard to your hand.
    Yours { name: "Woodland Sleuth", back: false, event: Event::Enters, you: Side { hand: 1, graveyard: -1, ..NONE }, they: NONE },
    // Untap all creatures you control.
    Yours { name: "Village Bell-Ringer", back: false, event: Event::Enters, you: NONE, they: NONE },
    // Target instant or sorcery card in your graveyard gains flashback.
    Yours { name: "Snapcaster Mage", back: false, event: Event::Enters, you: NONE, they: NONE },
    // You may pay {1}. If you do, draw a card.
    Yours { name: "Mentor of the Meek", back: false, event: Event::AnotherEnters, you: Side { hand: 1, library: -1, ..NONE }, they: NONE },
    // You may draw a card. If you do, discard a card.
    Yours { name: "Murder of Crows", back: false, event: Event::AnotherDies, you: Side { library: -1, graveyard: 1, ..NONE }, they: NONE },
    // Target player loses 1 life and you gain 1 life.
    Yours { name: "Falkenrath Noble", back: false, event: Event::AnotherDies, you: Side { life: 1, ..NONE }, they: Side { life: -1, ..NONE } },
    // Create a tapped and attacking Wolf for each creature card in your graveyard.
    Yours { name: "Kessig Cagebreakers", back: false, event: Event::Attacks, you: Side { tokens: 3, ..NONE }, they: NONE },
    // Other Humans you control get +1/+1 until end of turn.
    Yours { name: "Hamlet Captain", back: false, event: Event::Attacks, you: NONE, they: NONE },
    // Draw a card.
    Yours { name: "Sturmgeist", back: false, event: Event::HitsPlayer, you: Side { hand: 1, library: -1, ..NONE }, they: NONE },
    // You gain life equal to that creature's toughness.
    Yours { name: "Abattoir Ghoul", back: false, event: Event::HitsAndKills, you: Side { life: 2, ..NONE }, they: NONE },
    // Exile that card and create a 2/2 black Zombie creature token.
    Yours { name: "Undead Alchemist", back: false, event: Event::Mills, you: Side { tokens: 1, ..NONE }, they: Side { graveyard: -1, ..NONE } },
    // Draw a card, then discard a card.
    Yours { name: "Civilized Scholar", back: false, event: Event::Activated, you: Side { library: -1, graveyard: 1, ..NONE }, they: NONE },
    // You gain life equal to the sacrificed creature's toughness.
    Yours { name: "Disciple of Griselbrand", back: false, event: Event::Activated, you: Side { life: 2, ..NONE }, they: NONE },
    // Create a 5/5 black Demon creature token with flying.
    Yours { name: "Skirsdag High Priest", back: false, event: Event::Activated, you: Side { tokens: 1, ..NONE }, they: NONE },
    // Create a 2/2 blue Homunculus creature token, then sacrifice a creature.
    Yours { name: "Stitcher's Apprentice", back: false, event: Event::Activated, you: Side { graveyard: 1, tokens: 1, ..NONE }, they: NONE },
    // Create a 2/2 black Vampire creature token with flying.
    Yours { name: "Bloodline Keeper", back: false, event: Event::Activated, you: Side { tokens: 1, ..NONE }, they: NONE },
    // Exchange your life total with this creature's toughness: 13 and two counters.
    Yours { name: "Tree of Redemption", back: false, event: Event::Activated, you: Side { life: -5, ..NONE }, they: NONE },
    // Add {C}.
    Yours { name: "Deranged Assistant", back: false, event: Event::Activated, you: NONE, they: NONE },
    // This creature's owner shuffles it into their library, and so on.
    Yours { name: "Mirror-Mad Phantasm", back: false, event: Event::Activated, you: NONE, they: NONE },
];

impl Game {
    /// `who` answers the question they are asked, which is then no longer open.
    fn answer(&mut self, who: PlayerId, choice: ResolvedChoice) {
        let asked = format!("{:?}", self.state.awaiting_action);
        self.act(who, &Action::ResolveChoice { choice: choice.clone() });
        assert_ne!(format!("{:?}", self.state.awaiting_action), asked, "{choice:?} is refused\n{}", self.log());
    }

    /// Every question open now, each of which must be `who`'s: yes, pay, the
    /// other player where a player may be named, and else the first offered
    /// that is not a token.
    fn answer_all(&mut self, who: PlayerId) {
        while let Some(AwaitingAction::ResolutionChoice { player, choice, .. }) = self.state.awaiting_action.clone() {
            assert_eq!(player, who, "the ability is p{}'s and the question is asked of p{}: {choice:?}\n{}", who.0, player.0, self.log());
            let reply = match choice {
                ResolutionChoiceKind::YesNo { .. } => ResolvedChoice::YesNoDecision(true),
                ResolutionChoiceKind::PayOrNot { .. } => ResolvedChoice::PayDecision(true),
                ResolutionChoiceKind::ChooseCardFromHand { cards, .. } => ResolvedChoice::ChosenCard(cards[0]),
                ResolutionChoiceKind::ChooseTarget { options, .. } => {
                    let token = |t: &Target| matches!(t, Target::Object(id) if self.state.get_object(*id).unwrap().is_token);
                    let best = options.iter().find(|t| **t == Target::Player(other(who)))
                        .or_else(|| options.iter().find(|t| !token(t))).unwrap_or(&options[0]);
                    ResolvedChoice::ChosenTarget(Some(best.clone()))
                }
                asked => panic!("{asked:?}"),
            };
            self.answer(who, reply);
        }
    }

    /// `who` activates the ability of `source` with this index, at these
    /// targets, the first way it is offered.
    fn activate(&mut self, who: PlayerId, source: ObjectId, index: usize, targets: &[Target]) {
        self.give_priority(who);
        let action = self.legal().actions.iter().find(|a| matches!(a,
            Action::ActivateAbility { object_id, ability_index, targets: t, .. }
                if *object_id == source && *ability_index == index && t.as_slice() == targets))
            .unwrap_or_else(|| panic!("ability {index} of {} at {targets:?} is not offered; offered {:?}\n{}",
                self.state.obj_name(source), self.legal().actions, self.log())).clone();
        self.act(who, &action);
    }

    /// `thief`'s Olivia makes `victim` a Vampire and takes it, whatever is
    /// on the stack under her abilities staying there.
    fn take(&mut self, thief: PlayerId, olivia: ObjectId, victim: ObjectId) {
        self.activate(thief, olivia, 0, &[obj(victim)]);
        self.resolve_top();
        self.activate(thief, olivia, 1, &[obj(victim)]);
        self.resolve_top();
        assert_eq!(self.state.get_object(victim).unwrap().controller, thief, "Olivia takes it\n{}", self.log());
    }
    fn power(&self, id: ObjectId) -> i32 { self.state.effective_power(id, &self.reg).unwrap() }
    fn toughness(&self, id: ObjectId) -> i32 { self.state.effective_toughness(id, &self.reg).unwrap() }
}

/// CR 109.5: "For an activated ability, this is the player who activated the
/// ability. For a triggered ability, this is the controller of the object
/// when the ability triggered". 113.8 says the same of the ability on the
/// stack, and 109.4b of the one waiting. 113.7a: "Once activated or
/// triggered, an ability exists on the stack independently of its source."
///
/// The creatures of the pool with an ability that does something for "you":
/// in response the other player takes the creature with Olivia Voldaren, or
/// exiles it, or does nothing, and what the ability does it does for the
/// player who controlled it as it triggered or activated it.
#[test]
fn every_ability_is_its_first_controllers_whoever_has_its_source_as_it_resolves() {
    let reg = cards();
    every("thirty-two creatures of the pool whose triggered or activated ability says you, controlled by either player, and with the ability on the stack nothing done, the creature taken by the other player's Olivia Voldaren, or exiled",
        |e| {
            let of = &YOURS[e.of(YOURS.len())];
            let you = e.one(&[P0, P1]);
            let then = e.one(&[Then::Nothing, Then::Taken, Then::Gone]);
            let they = other(you);
            let mut g = Game::new(&reg, match of.event {
                Event::Upkeep => Step::Untap,
                Event::EndStep => Step::PostcombatMain,
                Event::Attacks | Event::HitsPlayer | Event::HitsAndKills => Step::BeginCombat,
                _ => Step::PrecombatMain,
            }, you);
            if of.event == Event::Upkeep { g.state.priority_player = None; }
            let olivia = g.put("Olivia Voldaren", they);
            g.lands("Swamp", they, 6);
            g.lands("Mountain", they, 2);
            g.lands("Plains", they, 1);
            let swords = g.hand("Swords to Plowshares", they);
            for land in ["Plains", "Island", "Swamp", "Mountain", "Forest"] { g.lands(land, you, 3); }
            // Each has the same cards where an ability may look for them.
            let mut twice = [None; 2];
            for p in [you, they] {
                for name in ["Ghoulraiser", "Chapel Geist", "Grizzly Bears"] { g.graveyard(name, p); }
                twice[at(p)] = Some(g.graveyard("Think Twice", p));
            }
            // A Human enters with a counter then, and lives through the damage
            // Olivia does it.
            if of.name == "Snapcaster Mage" { g.graveyard("Dearly Departed", you); }
            let phantasm = of.name == "Mirror-Mad Phantasm";
            if of.name == "Delver of Secrets" { g.library("Lightning Bolt", you, 1); }
            if !phantasm { g.library("Forest", you, 6); }
            g.library(if of.name == "Undead Alchemist" { "Grizzly Bears" } else { "Island" }, they, 1);
            g.library("Island", they, 6);
            let bears = g.put("Grizzly Bears", you);
            let fox = g.put("Silverchase Fox", you);
            let theirs = g.put("Grizzly Bears", they);
            let captain = of.name == "Hamlet Captain";
            let humans = [you, they].map(|p| if captain { Some(g.put("Unruly Mob", p)) } else { None });
            for c in [bears, theirs] { g.state.get_object_mut(c).unwrap().tapped = of.name == "Village Bell-Ringer"; }
            let source = if of.event == Event::Enters { g.hand(of.name, you) } else { g.put(of.name, you) };
            // Two counters, so that Olivia's point of damage kills none of them.
            if of.event != Event::Enters { g.state.add_counters(source, CounterType::PlusOnePlusOne, 2); }
            if of.back { mtg_engine::cards::helpers::apply_transform(&mut g.state, source, &reg); }
            let another = g.hand("Grizzly Bears", you);
            let kill = g.hand("Lightning Bolt", you);
            let twist = g.hand("Dream Twist", you);
            g.start();
            if matches!(of.name, "Hollowhenge Scavenger" | "Woodland Sleuth" | "Skirsdag High Priest") {
                g.state.creature_died_this_turn = true;
            }
            match of.event {
                Event::Upkeep => assert_eq!(g.state.step, Step::Upkeep),
                Event::EndStep => { g.pass(); g.pass(); assert_eq!(g.state.step, Step::EndStep); }
                Event::Enters => { g.cast(you, source, &[]); g.resolve_top(); }
                Event::AnotherEnters => { g.cast(you, another, &[]); g.resolve_top(); }
                Event::AnotherDies => { g.cast(you, kill, &[obj(bears)]); g.resolve_top(); }
                Event::Mills => { g.cast(you, twist, &[Target::Player(they)]); g.resolve_top(); }
                Event::Attacks | Event::HitsPlayer | Event::HitsAndKills => {
                    g.pass();
                    g.pass();
                    g.attack(&[source]);
                    if of.event != Event::Attacks {
                        g.pass();
                        g.pass();
                        let blocks = if of.event == Event::HitsAndKills { vec![(theirs, source)] } else { vec![] };
                        g.act(they, &Action::DeclareBlockers { assignments: blocks });
                        g.pass();
                        g.pass();
                        assert_eq!(g.state.step, Step::CombatDamage);
                    }
                }
                Event::Activated => {
                    let offers = g.legal().actions;
                    let action = offers.iter().find(|a| matches!(a, Action::ActivateAbility { object_id, sacrifice, ability_index: 0, .. }
                        if *object_id == source && (sacrifice.is_none() || *sacrifice == Some(bears))))
                        .unwrap_or_else(|| panic!("{} may be activated: {offers:?}", of.name)).clone();
                    g.act(you, &action);
                    if let Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseObjectSet { .. }, .. }) = g.state.awaiting_action {
                        g.answer(you, ResolvedChoice::ChosenObjectSet(vec![bears, fox]));
                    }
                }
            }
            g.answer_all(you);
            assert_eq!(g.state.stack.len(), 1, "{} has its ability on the stack\n{}", of.name, g.log());
            match then {
                Then::Nothing => {}
                Then::Taken => g.take(they, olivia, source),
                Then::Gone => {
                    g.cast(they, swords, &[obj(source)]);
                    g.resolve_top();
                    assert_eq!(g.zone(source), Some(Zone::Exile));
                }
            }
            assert_eq!(g.state.stack.len(), 1, "the ability waits still\n{}", g.log());
            let before = [Side::of(&g, you), Side::of(&g, they)];
            g.resolve_top();
            g.answer_all(you);
            assert!(g.state.stack.is_empty());
            let after = [Side::of(&g, you).less(before[0]), Side::of(&g, they).less(before[1])];
            // An exchange with a creature that is gone does not happen.
            let mine = if of.name == "Tree of Redemption" && then == Then::Gone { NONE } else { of.you };
            assert_eq!(after, [mine, of.they], "{} {then:?}: what it does to p{}, who had it, and to p{}\n{}",
                of.name, you.0, they.0, g.log());

            // What is no count of either player's.
            let there = then != Then::Gone;
            let turned = |g: &Game| g.state.get_object(source).unwrap().is_transformed;
            let holder = if then == Then::Taken { they } else { you };
            match of.name {
                "Cloistered Youth" | "Delver of Secrets" | "Screeching Bat" if !of.back => {
                    assert_eq!(turned(&g), there, "{} transforms if it is there", of.name);
                    if there { assert_eq!(g.state.get_object(source).unwrap().controller, holder); }
                }
                "Village Bell-Ringer" => assert_eq!([bears, theirs].map(|c| g.state.get_object(c).unwrap().tapped), [false, true]),
                "Snapcaster Mage" => for p in [you, they] {
                    g.give_priority(p);
                    let cast = g.legal().actions.iter().any(|a| matches!(a, Action::CastSpell { object_id, .. } if Some(*object_id) == twice[at(p)]
                        && g.legal().actions.iter().filter(|b| matches!(b, Action::CastSpell { object_id: o, .. } if o == object_id)).count() > 1));
                    assert_eq!(cast, p == you, "a second way to cast Think Twice from p{}'s graveyard", p.0);
                },
                "Hamlet Captain" => {
                    let [mine, others] = humans.map(|h| h.unwrap());
                    assert_eq!([g.power(mine), g.power(others)], [2, 1], "the Humans of the one who controlled the Captain");
                }
                "Tree of Redemption" if there => assert_eq!(g.toughness(source), 20 + 2, "20 life as its toughness, and two counters"),
                "Deranged Assistant" => assert_eq!([you, they].map(|p| g.state.get_player(p).mana_pool.total()), [1, 0]),
                "Mirror-Mad Phantasm" => {
                    let o = g.state.get_object(source).unwrap();
                    assert_eq!((o.zone, o.controller), (if there { Zone::Battlefield } else { Zone::Exile }, you), "under its owner's control");
                }
                _ => {}
            }
        });
}
