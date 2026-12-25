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

    /// Cast `spell` at `targets`, naming them as the cast asks for them.
    fn cast_naming(&mut self, who: PlayerId, spell: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        let cast = self.legal().actions.into_iter().find(|a| matches!(a,
            Action::CastSpell { object_id, targets: t, .. } if *object_id == spell && targets.starts_with(t)))
            .expect("the spell is offered");
        self.act(who, &cast);
        let mut left = match &cast { Action::CastSpell { targets: t, .. } => &targets[t.len()..], _ => unreachable!() };
        while let Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseTargetSet { max, .. }, .. }) = &self.state.awaiting_action {
            let (these, rest) = left.split_at(left.len().min(*max));
            left = rest;
            self.answer(who, ResolvedChoice::ChosenTargetSet(these.to_vec()));
        }
        assert_eq!(self.zone(spell), Some(Zone::Stack), "{}", self.log());
        assert_eq!(self.state.get_object(spell).unwrap().targets, targets);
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
/// Two decks of twelve different cards, set up from each seed of a range:
/// every card of a deck is in its owner's library or hand and no other is,
/// each card of each deck comes up in each place, whichever place it has in
/// the list, and one card of each deck in every pair of places, so neither
/// deck's order hangs on the other's.
#[test]
fn every_start_puts_each_card_anywhere_in_its_owners_library() {
    let reg = cards();
    let decks = [
        ["Forest", "Grizzly Bears", "Plains", "Divination", "Walking Corpse", "Lightning Bolt", "Chapel Geist", "Doom Blade",
            "Cobbled Wings", "Think Twice", "Fortress Crab", "Moonmist"],
        ["Swamp", "Island", "Elite Inquisitor", "Mountain", "Geistflame", "Sol Ring", "Village Cannibals", "Moan of the Unhallowed",
            "Riot Devils", "Intangible Virtue", "Festerhide Boar", "Dream Twist"],
    ];
    // Where each card of each deck has been: in the opening hand, or at
    // which of the five places of the library left; and the last of the one
    // deck with the last of the other.
    let seen = RefCell::new(BTreeSet::new());
    let together = RefCell::new(BTreeSet::new());
    every("two decks of twelve different cards, set up from each seed from 0 to 799, either player starting",
        |e| {
            let seed = e.number(0..=799);
            let starter = e.one(&[P0, P1]);
            let s = engine::setup_game(&GameConfig {
                player_names: vec!["P0".into(), "P1".into()],
                decklists: decks.iter().map(|deck| Decklist { entries: deck.iter().map(|&card| (card.into(), 1)).collect() }).collect(),
                starting_life: 20,
                starting_player: Some(starter),
                rng_seed: Some(u64::try_from(seed).unwrap()),
            }, &reg);
            let places: Vec<Option<usize>> = [P0, P1].into_iter().zip(decks).map(|(p, deck)| {
                let library = &s.get_player(p).library_order;
                let hand: Vec<ObjectId> = s.objects_in_zone(Zone::Hand, p).iter().map(|o| o.id).collect();
                assert_eq!((hand.len(), library.len()), (7, 5));
                let all: BTreeSet<ObjectId> = hand.iter().chain(library).copied().collect();
                let mut names: Vec<String> = all.iter().map(|&c| s.name_of(c, &reg)).collect();
                names.sort();
                let mut listed = deck.map(String::from);
                listed.sort();
                assert_eq!(names, listed, "each card of the deck once, and no other");
                assert!(all.iter().all(|&c| s.get_object(c).unwrap().owner == p));
                let place = |card: &str| library.iter().position(|&c| s.name_of(c, &reg) == card);
                seen.borrow_mut().extend(deck.map(|card| (card, place(card))));
                place(deck[11])
            }).collect();
            together.borrow_mut().insert((places[0], places[1]));
        });
    assert_eq!(seen.borrow().len(), 2 * 12 * 6, "every card comes up in every place");
    assert_eq!(together.borrow().len(), 6 * 6, "every pair of places comes up");
}

/// CR 103.5: "a player shuffles the cards in their hand back into their
/// library, draws a new hand of cards equal to their starting hand size".
/// Wherever a card was before, in the hand or at a place of the library, it
/// comes up in the new hand and at each place of the library.
#[test]
fn every_mulligan_shuffles_the_hand_into_the_library() {
    let reg = cards();
    let deck = ["Forest", "Grizzly Bears", "Plains", "Divination", "Walking Corpse", "Lightning Bolt", "Chapel Geist", "Doom Blade",
        "Cobbled Wings", "Think Twice", "Fortress Crab", "Moonmist"];
    // Whose card, with who took a mulligan, was in the hand or at which of
    // the five places of the library, and is now.
    let seen = RefCell::new(BTreeSet::new());
    every("a mulligan taken by the first player, by the second or by both, either starting, two decks of twelve different cards set up \
           from each seed from 0 to 99", |e| {
        let seed = e.number(0..=99);
        let starter = e.one(&[P0, P1]);
        let takers = e.one(&[vec![P0], vec![P1], vec![P0, P1]]);
        let list = Decklist { entries: deck.iter().map(|&card| (card.into(), 1)).collect() };
        let mut g = Game { reg: reg.clone(), state: engine::setup_game(&GameConfig {
            player_names: vec!["P0".into(), "P1".into()],
            decklists: vec![list.clone(), list],
            starting_life: 20,
            starting_player: Some(starter),
            rng_seed: Some(u64::try_from(seed).unwrap()),
        }, &reg) };
        // Each card, and at which place of the library if it is not in the hand.
        let places = |g: &Game, p: PlayerId| -> Vec<(ObjectId, Option<usize>)> {
            let library = &g.state.get_player(p).library_order;
            let hand = g.state.objects_in_zone(Zone::Hand, p);
            assert_eq!((hand.len(), library.len()), (7, 5));
            let mut all: Vec<(ObjectId, Option<usize>)> = hand.iter().map(|o| (o.id, None))
                .chain(library.iter().enumerate().map(|(i, &c)| (c, Some(i)))).collect();
            all.sort();
            all
        };
        let before = [P0, P1].map(|p| places(&g, p));
        for p in [starter, other(starter)] {
            g.act(p, &if takers.contains(&p) { Action::MulliganMull } else { Action::MulliganKeep });
        }
        for p in [P0, P1] {
            let now = places(&g, p);
            if !takers.contains(&p) { assert_eq!(now, before[at(p)], "who keeps has what they had"); continue; }
            for ((card, was), (same, is)) in before[at(p)].iter().zip(&now) {
                assert_eq!(card, same, "the twelve cards of the deck are there and no other");
                seen.borrow_mut().insert((at(p), takers.len(), *was, *is));
            }
        }
    });
    assert_eq!(seen.borrow().len(), 2 * 2 * 6 * 6, "from every place to every place");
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

/// CR 117.1d, 106.4: mana made while something that would take its source is
/// on the stack is still there once it has resolved, for the rest of the
/// step.
///
/// A player with an empty hand, a Think Twice on the stack and one source of
/// white mana, and the other player's answer aimed at the source or at
/// something else: they are asked, though they could do nothing but tap for
/// mana, exactly when the source is aimed at. The card Think Twice draws is
/// a Swords to Plowshares, which they may cast in that step exactly if the
/// source is there to tap or was tapped in time.
#[test]
fn every_source_of_mana_about_to_be_taken_may_be_tapped_first() {
    let reg = cards();
    every("an Avacyn's Pilgrim under Doom Blade, Olivia Voldaren's damage or Swords to Plowshares and a Plains under Ghost Quarter, or something else of its controller's under it, the source able to be tapped or tapped, tapped in response or not, with every pass asked for or only those that matter, for either player on either player's turn",
        |e| {
            let who = e.one(&[P0, P1]);
            let active = e.one(&[P0, P1]);
            let by = e.one(&["Doom Blade", "Olivia Voldaren", "Swords to Plowshares", "Ghost Quarter"]);
            let aimed = e.yes();
            let able = e.yes();
            let tap = e.yes();
            let foe = other(who);
            let mut g = Game::new(&reg, Step::PrecombatMain, active);
            g.state.observe_every_submit = e.yes();
            let quarter = by == "Ghost Quarter";
            let source = g.put(if quarter { "Plains" } else { "Avacyn's Pilgrim" }, who);
            let island = g.put("Island", who);
            let bears = g.put("Grizzly Bears", who);
            g.state.get_object_mut(island).unwrap().tapped = true;
            g.state.get_object_mut(source).unwrap().tapped = !able;
            for land in ["Swamp", "Mountain"] { g.lands(land, foe, 1); }
            g.lands("Plains", foe, if by == "Swords to Plowshares" { 1 } else { 0 });
            let theirs = g.put("Grizzly Bears", foe);
            let answer = if matches!(by, "Ghost Quarter" | "Olivia Voldaren") { g.put(by, foe) } else { g.hand(by, foe) };
            let at = obj(if aimed { source } else if quarter { island } else { bears });
            let twice = g.hand("Think Twice", who);
            // Enough for it and no more, so that the source does not pay.
            g.state.get_player_mut(who).mana_pool.add(ManaType::Blue, 2);
            let swords = g.library("Swords to Plowshares", who, 1)[0];
            g.library("Kalonian Tusker", who, 2);
            g.library("Kalonian Tusker", foe, 3);
            g.state.forget_events();
            let ability = Action::ActivateManaAbility { object_id: source, ability_index: 0 };
            let (mut answered, mut asked, mut tapped, mut castable) = (false, false, false, false);
            engine::resume_game_loop(&mut g.state, &reg, |s, p, legal| {
                if s.step != Step::PrecombatMain { return Action::AbandonGame; }
                if s.awaiting_action.is_some() {
                    // Ghost Quarter: they may search for a basic land, and do not.
                    return Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(false) };
                }
                let find = |want: &dyn Fn(&Action) -> bool| legal.actions.iter().find(|a| want(a)).cloned();
                let drawn = s.get_object(swords).unwrap().zone == Zone::Hand;
                if p == who && !drawn {
                    if s.stack.len() == 2 && legal.permits(&ability) {
                        asked = true;
                        if tap && !tapped { tapped = true; return ability.clone(); }
                    }
                    if let Some(cast) = find(&|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == twice))
                        .filter(|_| s.stack.is_empty() && !answered) { return cast; }
                } else if p == who {
                    castable |= find(&|a| matches!(a, Action::CastSpell { object_id, targets, .. }
                        if *object_id == swords && targets.as_slice() == [obj(theirs)])).is_some();
                } else if s.stack.len() == 1 && !answered {
                    if let Some(play) = find(&|a| match a {
                        Action::CastSpell { object_id, targets, .. } => *object_id == answer && targets.as_slice() == [at.clone()],
                        Action::ActivateAbility { object_id, targets, .. } => *object_id == answer && targets.as_slice() == [at.clone()],
                        _ => false,
                    }) { answered = true; return play; }
                }
                Action::PassPriority
            });
            assert!(answered, "{by} is on the stack over Think Twice\n{}", g.log());
            assert_eq!(asked, aimed && able, "asked exactly with the source about to go\n{}", g.log());
            // One source, one mana: aimed at, it is there only if it was
            // tapped in time.
            assert_eq!(castable, able && (!aimed || tap), "Swords to Plowshares, drawn after it\n{}", g.log());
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
/// The creatures of the pool with an ability that does something for "you",
/// the card their own or the other player's: in response the other player
/// takes the creature with Olivia Voldaren, or exiles it, or does nothing,
/// and what the ability does it does for the player who controlled it as it
/// triggered or activated it, whoever owns it.
#[test]
fn every_ability_is_its_first_controllers_whoever_has_its_source_as_it_resolves() {
    let reg = cards();
    every("thirty-two creatures of the pool whose triggered or activated ability says you, controlled by either player, who owns it or \
        (but for those whose ability is of their entering and Mirror-Mad Phantasm) has it from the other player, and with the ability on \
        the stack nothing done, the creature taken by the other player's Olivia Voldaren, or exiled",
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
            // What the Phantasm does is its owner's to do.
            let owner = if of.event != Event::Enters && !phantasm && e.yes() { they } else { you };
            let source = if of.event == Event::Enters { g.hand(of.name, you) } else { g.put(of.name, owner) };
            if owner == they {
                // By an Olivia Voldaren, some turns ago.
                let yours = g.put("Olivia Voldaren", you);
                g.state.gain_control_while_source_controlled(source, yours, &reg);
                g.state.get_object_mut(source).unwrap().summoning_sick = false;
            }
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
            let o = g.state.get_object(source).unwrap();
            assert_eq!((o.owner, o.controller), (owner, you));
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

// ------------------------------------- 107: negative and unknown numbers, X

/// CR 107.1b: "it's possible for a game value, such as a creature's power,
/// to be less than zero. If a calculation or comparison needs to use a
/// negative value, it does so. If a calculation that would determine the
/// result of an effect yields a negative number, zero is used instead".
///
/// A Grizzly Bears of power from -4 to 5: each thing of the pool that reads
/// a creature's power as an amount.
#[test]
fn every_power_below_none_is_kept_and_deals_and_gains_none() {
    let reg = cards();
    every("a creature of either player with none to two Sensory Deprivations and none to three +1/+1 counters, so of each power from -4 to 5, read by Swords to Plowshares, by a fight, by Garruk Relentless, by the damage of an attack unblocked and blocked, by the damage of a block and by Smite the Monstrous",
        |e| {
            let who = e.one(&[P0, P1]);
            let less = e.of(3);
            let more = e.of(4);
            let reader = e.of(7);
            let foe = other(who);
            let active = if matches!(reader, 5) { foe } else { who };
            let mut g = Game::new(&reg, if (3..=5).contains(&reader) { Step::BeginCombat } else { Step::PrecombatMain }, active);
            let bears = g.put("Grizzly Bears", who);
            // 0/13, which deals nothing in a fight or a block; 6/6 to attack.
            let tree = g.put("Tree of Redemption", foe);
            let big = g.put("Kindercatch", foe);
            let garruk = g.put("Garruk Relentless", foe);
            for _ in 0..less {
                let aura = g.put("Sensory Deprivation", foe);
                g.state.get_object_mut(aura).unwrap().attached_to = Some(bears);
            }
            g.state.add_counters(bears, CounterType::PlusOnePlusOne, u32::try_from(more).unwrap());
            let swords = g.hand("Swords to Plowshares", foe);
            let smite = g.hand("Smite the Monstrous", foe);
            let prey = g.hand("Prey Upon", who);
            g.lands("Plains", foe, 4);
            g.lands("Forest", who, 1);
            g.library("Forest", P0, 3);
            g.library("Forest", P1, 3);
            g.start();
            let power = 2 - 3 * i32::try_from(less).unwrap() + i32::try_from(more).unwrap();
            let dealt = power.max(0);
            assert_eq!(g.power(bears), power, "the calculation goes below none and back");
            let marked = |g: &Game, c: ObjectId| i32::try_from(g.state.get_object(c).map_or(0, |o| o.damage_marked)).unwrap();
            let life = |g: &Game| [who, foe].map(|p| g.state.get_player(p).life);
            match reader {
                0 => {
                    g.cast(foe, swords, &[obj(bears)]);
                    g.resolve_top();
                    assert_eq!(life(&g), [20 + dealt, 20], "life gained equal to a power of {power}");
                }
                1 => {
                    g.cast_naming(who, prey, &[obj(bears), obj(tree)]);
                    g.resolve_top();
                    assert_eq!((marked(&g, tree), marked(&g, bears)), (dealt, 0));
                }
                2 => {
                    // The other player's Garruk, in their own main phase.
                    g.reach(Step::EndStep, &[]);
                    g.reach(Step::PrecombatMain, &[]);
                    let action = g.legal().actions.iter().find(|a| matches!(a, Action::ActivateLoyaltyAbility { object_id, targets, .. }
                        if *object_id == garruk && targets.as_slice() == [obj(bears)])).expect("0: 3 damage to target creature").clone();
                    g.act(foe, &action);
                    g.resolve_top();
                    let left = 3 - dealt;
                    let loyalty = g.state.get_object(garruk).filter(|o| o.zone == Zone::Battlefield).map(|o| o.counters.get(&CounterType::Loyalty).copied().unwrap_or(0));
                    assert_eq!(loyalty, u32::try_from(left).ok().filter(|&n| n > 0), "loyalty of three, dealt a power of {power}\n{}", g.log());
                }
                3 => {
                    g.reach(Step::CombatDamage, &[bears]);
                    assert_eq!(life(&g), [20, 20 - dealt], "damage to the player attacked");
                }
                4 | 5 => {
                    let (attacker, blocker) = if reader == 4 { (bears, tree) } else { (big, bears) };
                    g.pass();
                    g.pass();
                    g.attack(&[attacker]);
                    g.pass();
                    g.pass();
                    g.act(other(active), &Action::DeclareBlockers { assignments: vec![(blocker, attacker)] });
                    g.reach(Step::CombatDamage, &[]);
                    assert_eq!(marked(&g, if reader == 4 { tree } else { big }), dealt, "damage of a power of {power}\n{}", g.log());
                    assert_eq!(life(&g), [20, 20]);
                }
                _ => {
                    // "Destroy target creature with power 4 or greater."
                    g.give_priority(foe);
                    let offered = g.legal().actions.iter().any(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
                        if *object_id == smite && targets.as_slice() == [obj(bears)]));
                    assert_eq!(offered, power >= 4, "a power of {power} is compared as it is");
                }
            }
        });
}

/// CR 107.2: "If anything needs to use a number that can't be determined,
/// either as a result or in a calculation, it uses 0 instead."
///
/// The mana value of a card milled, with none milled: Mindshrieker ("Target
/// player mills a card. This creature gets +X/+X until end of turn, where X
/// is the milled card's mana value") and Heretic's Punishment ("mill three
/// cards. This enchantment deals damage [...] equal to the greatest mana
/// value among the milled cards").
#[test]
fn every_number_with_nothing_to_read_it_from_is_none() {
    let reg = cards();
    let kinds = [("Forest", 0), ("Grizzly Bears", 2), ("Kindercatch", 6)];
    every("a library of none to three cards, each a land, a Grizzly Bears or a Kindercatch, with a Kindercatch under three or not, milled by either player's Mindshrieker or Heretic's Punishment",
        |e| {
            let who = e.one(&[P0, P1]);
            let shrieker = e.yes();
            let many = e.of(4);
            let there: Vec<(&str, i32)> = (0..many).map(|_| e.one(&kinds)).collect();
            let deeper = there.len() == 3 && e.yes();
            let foe = other(who);
            let mut g = Game::new(&reg, Step::PrecombatMain, who);
            let source = g.put(if shrieker { "Mindshrieker" } else { "Heretic's Punishment" }, who);
            g.lands("Mountain", who, 4);
            for (name, _) in &there { g.library(name, who, 1); }
            if deeper { g.library("Kindercatch", who, 1); }
            g.library("Forest", foe, 3);
            g.start();
            if shrieker {
                g.activate(who, source, 0, &[Target::Player(who)]);
                g.resolve_top();
                let x = there.first().map_or(0, |c| c.1);
                assert_eq!((g.power(source), g.toughness(source)), (1 + x, 1 + x), "{there:?}\n{}", g.log());
                assert_eq!(g.state.objects_in_zone(Zone::Graveyard, who).len(), there.len().min(1));
            } else {
                g.activate(who, source, 0, &[Target::Player(foe)]);
                g.resolve_top();
                let x = there.iter().map(|c| c.1).max().unwrap_or(0);
                assert_eq!(g.state.get_player(foe).life, 20 - x, "{there:?}\n{}", g.log());
                assert_eq!(g.state.objects_in_zone(Zone::Graveyard, who).len(), there.len());
            }
            assert_eq!(g.state.get_player(who).life, 20);
            assert!(!g.over(), "a card not there to be milled loses nobody the game");
        });
}

impl Game {
    /// Resolve the top of the stack until this many are left on it.
    fn resolve_down_to(&mut self, left: usize) {
        while self.state.stack.len() > left { self.resolve_top(); }
    }
}

/// CR 107.3c: "If a spell or activated ability has an {X}, [-X], or X in its
/// cost and/or its text, and the value of X is defined by the text of that
/// spell or ability, then that's the value of X while that spell or ability
/// is on the stack. [...] Note that the value of X may change while that
/// spell or ability is on the stack."
///
/// Elder of Laurels ("X is the number of creatures you control") and Garruk,
/// the Veil-Cursed ("X is the number of creature cards in your graveyard"):
/// one more or one fewer to count in response, and one fewer once it has
/// resolved, which changes the bonus no more.
#[test]
fn every_x_a_text_defines_is_what_it_counts_as_the_ability_resolves() {
    let reg = cards();
    every("Elder of Laurels beside none to three other creatures and Garruk, the Veil-Cursed with none to three creature cards in the graveyard, of either player, with one more, one fewer or as many to count once the ability is on the stack, and one fewer or as many after",
        |e| {
            let who = e.one(&[P0, P1]);
            let elder = e.yes();
            let n = e.of(4);
            let then = e.one(&[0, 1, -1]);
            let after = e.yes();
            let foe = other(who);
            let mut g = Game::new(&reg, Step::PrecombatMain, who);
            // The creature that gets the bonus, which no one kills.
            let target = g.put("Tree of Redemption", who);
            let source = g.put(if elder { "Elder of Laurels" } else { "Garruk Relentless" }, who);
            if !elder {
                mtg_engine::cards::helpers::apply_transform(&mut g.state, source, &reg);
                set_loyalty(&mut g.state, source, 5);
            }
            let counted: Vec<ObjectId> = (0..n).map(|_| if elder { g.put("Grizzly Bears", who) } else { g.graveyard("Grizzly Bears", who) }).collect();
            // The other player's are never counted.
            g.put("Grizzly Bears", foe);
            g.graveyard("Grizzly Bears", foe);
            g.lands("Forest", who, 7);
            g.lands("Plains", who, 7);
            let ringer = g.hand("Village Bell-Ringer", who);
            let walking = if elder { None } else { Some(g.put("Doomed Traveler", who)) };
            g.lands("Mountain", foe, 3);
            g.lands("Plains", foe, 3);
            let bolts = [0, 1].map(|_| g.hand("Lightning Bolt", foe));
            let purify = [0, 1].map(|_| g.hand("Purify the Grave", foe));
            g.library("Forest", P0, 3);
            g.library("Forest", P1, 3);
            g.start();
            let offers = g.legal().actions;
            let action = offers.iter().rfind(|a| match a {
                Action::ActivateAbility { object_id, targets, .. } => elder && *object_id == source && targets.as_slice() == [obj(target)],
                // The -3 is the last ability of Garruk, the Veil-Cursed.
                Action::ActivateLoyaltyAbility { object_id, .. } => !elder && *object_id == source,
                _ => false,
            }).unwrap_or_else(|| panic!("offered: {offers:?}")).clone();
            g.act(who, &action);
            assert_eq!(g.state.stack.len(), 1);
            let mut count = i32::try_from(n).unwrap() + if elder { 2 } else { 0 };
            let fewer = |g: &mut Game, k: usize| -> bool {
                let Some(&c) = counted.get(k) else { return false };
                g.cast(foe, if elder { bolts[k] } else { purify[k] }, &[obj(c)]);
                g.resolve_top();
                true
            };
            match then {
                1 => {
                    if elder { g.cast(who, ringer, &[]); g.resolve_down_to(1); } else { g.cast(foe, bolts[0], &[obj(walking.unwrap())]); g.resolve_down_to(1); }
                    count += 1;
                }
                -1 => if fewer(&mut g, 0) { count -= 1; },
                _ => {}
            }
            g.resolve_top();
            assert!(g.state.stack.is_empty());
            let bonus = |g: &Game| (g.power(target), g.toughness(target) - 13);
            assert_eq!(bonus(&g), (count, count), "counted as it resolves\n{}", g.log());
            if after && fewer(&mut g, 1) {
                assert_eq!(bonus(&g), (count, count), "and no more after");
            }
        });
}

// --------------------------------------------- 113.2c: each by itself

/// CR 113.2c: "If an object has multiple instances of the same ability, each
/// instance functions independently." 109.5: "your" is the Aura's controller.
///
/// Curiosity ("Whenever enchanted creature deals damage to an opponent, you
/// may draw a card"), as many as four times on one creature, each player
/// controlling some: each of the attacker's triggers for itself and is
/// answered for itself, and none of the player who is hit does.
#[test]
fn every_curiosity_on_a_creature_triggers_and_is_answered_by_itself() {
    let reg = cards();
    every("none to three Curiosities of the attacker's controller and none or one of the player it hits, each taken up or not, with either player attacking",
        |e| {
            let who = e.one(&[P0, P1]);
            let mine = e.of(4);
            let theirs = e.of(2);
            let foe = other(who);
            let mut g = Game::new(&reg, Step::BeginCombat, who);
            let bears = g.put("Grizzly Bears", who);
            for p in std::iter::repeat_n(who, mine).chain(std::iter::repeat_n(foe, theirs)) {
                let aura = g.put("Curiosity", p);
                g.state.get_object_mut(aura).unwrap().attached_to = Some(bears);
            }
            g.library("Forest", P0, 6);
            g.library("Forest", P1, 6);
            g.start();
            g.reach(Step::DeclareBlockers, &[bears]);
            g.pass();
            g.pass();
            // The order of abilities that are the same is no matter.
            while let Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTriggerOrder { options, .. }, .. }) = &g.state.awaiting_action {
                let (player, all) = (*player, (0..options.len()).collect());
                g.answer(player, ResolvedChoice::ChosenOrder(all));
            }
            assert_eq!((g.state.step, g.state.stack.len()), (Step::CombatDamage, mine), "one ability for each of its controller's\n{}", g.log());
            let mut drawn = 0;
            for _ in 0..mine {
                g.resolve_top();
                let yes = e.yes();
                g.answer(who, ResolvedChoice::YesNoDecision(yes));
                drawn += usize::from(yes);
                assert_eq!(g.state.objects_in_zone(Zone::Hand, who).len(), drawn);
            }
            assert!(g.state.stack.is_empty() && g.state.awaiting_action.is_none());
            assert_eq!(g.state.objects_in_zone(Zone::Hand, foe).len(), 0);
        });
}

// ----------------------------------------------------------- 115: targets

/// CR 115.3: "The same target can't be chosen multiple times for any one
/// instance of the word 'target' on a spell or ability."
///
/// Every spell of the pool with more than one target in one instance of the
/// word: with none to four things to choose from, every list of as many as
/// it may name and one more, repeats among them, is taken exactly when it
/// names different ones and no more of them than the text allows.
#[test]
fn every_list_of_targets_that_names_one_twice_is_refused() {
    let reg = cards();
    // How many it names at the least and the most.
    let spells: [(&str, usize, usize); 5] = [("Travel Preparations", 0, 2), ("Feeling of Dread", 0, 2),
        ("Nightbird's Clutches", 0, 2), ("Memory's Journey", 0, 3), ("Ghoulcaller's Chant", 1, 2)];
    every("each spell of the pool with several targets of one kind, cast by either player with none to four to choose from, and every list of one to four of them, one named twice or not",
        |e| {
            let who = e.one(&[P0, P1]);
            let (name, least, most) = e.one(&spells);
            let there = e.of(5);
            let mut g = Game::new(&reg, Step::PrecombatMain, who);
            let spell = g.hand(name, who);
            for land in ["Plains", "Island", "Swamp", "Mountain", "Forest"] { g.lands(land, who, 2); }
            let cards_in_graveyard = matches!(name, "Memory's Journey" | "Ghoulcaller's Chant");
            let choices: Vec<ObjectId> = (0..there).map(|_| if cards_in_graveyard { g.graveyard("Walking Corpse", who) } else { g.put("Walking Corpse", who) }).collect();
            g.library("Forest", P0, 3);
            g.library("Forest", P1, 3);
            g.start();
            // The player whose graveyard it is comes first for the Journey.
            let fixed: Vec<Target> = if name == "Memory's Journey" { vec![Target::Player(who)] } else { vec![] };
            let long = 1 + e.of(4);
            let list: Vec<Target> = if there == 0 { return } else { (0..long).map(|_| obj(e.one(&choices))).collect() };
            let distinct = list.iter().enumerate().all(|(i, t)| !list[..i].contains(t));
            let fits = distinct && (least..=most).contains(&list.len());
            let casts: Vec<Action> = g.legal().actions.into_iter().filter(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell)).collect();
            for a in &casts {
                let Action::CastSpell { targets, .. } = a else { unreachable!() };
                assert!(targets.iter().enumerate().all(|(i, t)| !targets[..i].contains(t)), "{name} is offered {targets:?}");
            }
            // Named outright.
            let whole: Vec<Target> = fixed.iter().cloned().chain(list.iter().cloned()).collect();
            let outright = casts.iter().any(|a| matches!(a, Action::CastSpell { targets, .. } if *targets == whole));
            // Or as the answer to the question the cast asks.
            let mut taken = false;
            if let Some(cast) = casts.iter().find(|a| matches!(a, Action::CastSpell { targets, .. } if *targets == fixed)) {
                let mut h = g.clone();
                h.act(who, cast);
                if matches!(h.state.awaiting_action, Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseTargetSet { .. }, .. })) {
                    h.answer(who, ResolvedChoice::ChosenTargetSet(list.clone()));
                    taken = h.zone(spell) == Some(Zone::Stack);
                    if taken {
                        assert_eq!(h.state.get_object(spell).unwrap().targets, whole);
                    } else {
                        // The whole cast is taken back (CR 734.1).
                        assert_eq!((h.zone(spell), h.state.awaiting_action.is_none()), (Some(Zone::Hand), true));
                        assert!(h.state.objects.values().all(|o| !o.tapped), "nothing is paid for it");
                    }
                }
            }
            assert_eq!(outright || taken, fits, "{name} at {list:?} of {there}");
        });
}

/// CR 115.10: "Spells and abilities can affect objects and players they
/// don't target." 115.10a: "Just because an object or player is being
/// affected by a spell or ability doesn't make that object or player a
/// target of that spell or ability."
///
/// Each creature of the pool with hexproof, of either player, under each
/// spell and ability of the pool that reaches creatures it does not target.
#[test]
fn every_creature_with_hexproof_is_reached_by_what_does_not_target_it() {
    let reg = cards();
    let hexproof: Vec<String> = reg.all_names().into_iter().filter_map(|n| reg.face_data_by_name(n))
        .filter(|d| d.toughness.is_some() && d.keywords.contains(&Keyword::Hexproof)).map(|d| d.name).collect();
    assert!(hexproof.len() >= 3, "{hexproof:?}");
    every("each creature of the pool with hexproof, of either player, and Rolling Temblor, Blasphemous Act, Divine Reckoning, Tribute to Hunger, Liliana of the Veil's sacrifice, Sever the Bloodline at another of its name and Curse of Death's Hold, each of the other player",
        |e| {
            let who = e.one(&[P0, P1]);
            let name = e.one(&hexproof);
            let by = e.of(7);
            let foe = other(who);
            let mut g = Game::new(&reg, Step::PrecombatMain, foe);
            let it = g.put(&name, who);
            let toughness = g.toughness(it);
            for land in ["Plains", "Swamp", "Mountain"] { g.lands(land, foe, 4); }
            g.library("Forest", P0, 3);
            g.library("Forest", P1, 3);
            let gone = |g: &Game| g.zone(it) != Some(Zone::Battlefield);
            let spell = |g: &mut Game, name: &str, targets: &[Target]| {
                let s = g.hand(name, foe);
                g.start();
                assert!(!g.legal().actions.iter().any(|a| matches!(a, Action::CastSpell { targets, .. } if targets.contains(&obj(it)))),
                    "it is no target of the other player's");
                g.cast(foe, s, targets);
                g.resolve_top();
            };
            match by {
                0 => { spell(&mut g, "Rolling Temblor", &[]); assert_eq!(gone(&g), toughness <= 2, "2 damage to each creature without flying"); }
                1 => { spell(&mut g, "Blasphemous Act", &[]); assert!(gone(&g), "13 damage to each creature"); }
                2 => {
                    // Its controller keeps the other of their two.
                    let other_one = g.put("Grizzly Bears", who);
                    spell(&mut g, "Divine Reckoning", &[]);
                    g.act(who, &Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(obj(other_one))) });
                    assert!(gone(&g) && g.zone(other_one) == Some(Zone::Battlefield), "destroy the rest");
                }
                3 => { spell(&mut g, "Tribute to Hunger", &[Target::Player(who)]); assert!(gone(&g)); assert_eq!(g.state.get_player(foe).life, 20 + toughness); }
                4 => {
                    let liliana = g.put("Liliana of the Veil", foe);
                    g.start();
                    let action = g.legal().actions.iter().find(|a| matches!(a, Action::ActivateLoyaltyAbility { object_id, ability_index: 1, targets }
                        if *object_id == liliana && targets.as_slice() == [Target::Player(who)])).expect("-2 at the player").clone();
                    g.act(foe, &action);
                    g.resolve_top();
                    assert!(gone(&g), "the player sacrifices it");
                }
                5 => {
                    // The caster's own of that name, which they may target.
                    let own = g.put(&name, foe);
                    spell(&mut g, "Sever the Bloodline", &[obj(own)]);
                    assert_eq!([own, it].map(|c| g.zone(c)), [Some(Zone::Exile); 2], "and all other creatures with the same name");
                }
                _ => {
                    // Creatures enchanted player controls get -1/-1.
                    let curse = g.put("Curse of Death's Hold", foe);
                    g.state.get_object_mut(curse).unwrap().attached_to_player = Some(who);
                    g.start();
                    assert_eq!(gone(&g), toughness <= 1, "{name}");
                    if toughness > 1 { assert_eq!(g.toughness(it), toughness - 1); }
                }
            }
        });
}

// ------------------------------------------- 110.5, 120.6, 122.2: what stays

/// CR 110.5c: "A permanent retains its status until a spell, ability, or
/// turn-based action changes it". 110.5b: "Permanents enter the battlefield
/// untapped". 110.5d: "cards not on the battlefield are neither tapped nor
/// untapped". 120.6: "Damage marked on a creature remains until the cleanup
/// step". 122.2: "Counters on an object are not retained if that object
/// moves from one zone to another."
///
/// A tapped or an untapped creature, with counters and damage, through each
/// thing of the pool that changes what it is or whose, and each way it can
/// leave and come back.
#[test]
fn every_tapped_creature_stays_tapped_until_it_leaves_and_comes_back_untapped() {
    let reg = cards();
    every("a Villagers of Estwald of either player, tapped or not, with none to two counters and damage or none, transformed by Moonmist, taken by Olivia Voldaren, or exiled by Fiend Hunter and returned, killed and returned by Unburial Rites, or returned to the hand by Silent Departure and cast again",
        |e| {
            let who = e.one(&[P0, P1]);
            let tapped = e.yes();
            let counters = u32::try_from(e.of(3)).unwrap();
            let hurt = e.yes();
            let by = e.of(5);
            let foe = other(who);
            let mut g = Game::new(&reg, Step::PrecombatMain, who);
            let it = g.put("Villagers of Estwald", who);
            g.state.get_object_mut(it).unwrap().tapped = tapped;
            g.state.add_counters(it, CounterType::PlusOnePlusOne, counters);
            for land in ["Swamp", "Mountain", "Forest", "Plains", "Island"] { g.lands(land, who, 5); }
            g.lands("Swamp", foe, 6);
            g.lands("Mountain", foe, 2);
            let olivia = g.put("Olivia Voldaren", foe);
            let fire = g.hand("Geistflame", who);
            let mist = g.hand("Moonmist", who);
            let hunter = g.hand("Fiend Hunter", who);
            let blade = g.hand("Doom Blade", who);
            let rites = g.hand("Unburial Rites", who);
            let departure = g.hand("Silent Departure", who);
            g.library("Forest", P0, 3);
            g.library("Forest", P1, 3);
            g.start();
            if hurt { g.cast(who, fire, &[obj(it)]); g.resolve_top(); }
            let status = |g: &Game| {
                let o = g.state.get_object(it).unwrap();
                (o.zone, o.controller, o.tapped, o.damage_marked, o.counters.get(&CounterType::PlusOnePlusOne).copied().unwrap_or(0))
            };
            let damage = u32::from(hurt);
            assert_eq!(status(&g), (Zone::Battlefield, who, tapped, damage, counters));
            match by {
                0 => {
                    g.cast(who, mist, &[]);
                    g.resolve_top();
                    assert!(g.state.get_object(it).unwrap().is_transformed);
                    assert_eq!(status(&g), (Zone::Battlefield, who, tapped, damage, counters), "turned over, and as it was");
                }
                1 => {
                    g.take(foe, olivia, it);
                    assert_eq!(status(&g), (Zone::Battlefield, foe, tapped, damage + 1, counters), "another's, and as it was");
                }
                2 => {
                    g.cast(who, hunter, &[]);
                    g.resolve_top();
                    while g.state.awaiting_action.is_some() || !g.state.stack.is_empty() {
                        match g.state.awaiting_action.clone() {
                            Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTarget { .. }, .. }) =>
                                g.answer(player, ResolvedChoice::ChosenTarget(Some(obj(it)))),
                            Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::YesNo { .. }, .. }) =>
                                g.answer(player, ResolvedChoice::YesNoDecision(true)),
                            Some(asked) => panic!("{asked:?}"),
                            None => g.resolve_top(),
                        }
                    }
                    assert_eq!(status(&g), (Zone::Exile, who, false, 0, 0), "in exile it has none of it\n{}", g.log());
                    g.cast(who, blade, &[obj(hunter)]);
                    g.resolve_all();
                }
                3 => {
                    g.cast(who, blade, &[obj(it)]);
                    g.resolve_top();
                    assert_eq!(status(&g), (Zone::Graveyard, who, false, 0, 0));
                    g.cast(who, rites, &[obj(it)]);
                    g.resolve_top();
                }
                _ => {
                    g.cast(who, departure, &[obj(it)]);
                    g.resolve_top();
                    assert_eq!(status(&g), (Zone::Hand, who, false, 0, 0));
                    g.cast(who, it, &[]);
                    g.resolve_top();
                }
            }
            if by >= 2 {
                assert_eq!(status(&g), (Zone::Battlefield, who, false, 0, 0), "and it comes back a new one\n{}", g.log());
            }
        });
}

/// CR 120.6: "Damage marked on a creature remains until the cleanup step
/// [...]. If the total damage marked on a creature is greater than or equal
/// to its toughness, that creature has been dealt lethal damage and is
/// destroyed [...]. All damage marked on a permanent is removed when it
/// regenerates [...] and during the cleanup step".
///
/// A Manor Skeleton with two to five counters, dealt 3 damage in one step
/// and none or 3 more in the same or a later one, regenerating or not: at
/// every decision to the end of the turn what is marked on it is what was
/// dealt since it last regenerated, and in the next turn it is none.
#[test]
fn every_mark_of_damage_lasts_to_the_cleanup_step_or_a_regeneration() {
    let reg = cards();
    every("3 damage in each step in which there is priority, 3 more in each later step, the same one or never, at a creature of toughness 3 to 6 with a regeneration shield or none, on either player's turn",
        |e| {
            let who = e.one(&[P0, P1]);
            let active = e.one(&[P0, P1]);
            let first = e.of(STEPS.len());
            let second = first + e.of(STEPS.len() - first + 1);
            let more = 2 + u32::try_from(e.of(4)).unwrap();
            let shield = e.yes();
            let mut g = Game::new(&reg, Step::Upkeep, active);
            let it = g.put("Manor Skeleton", who);
            g.state.add_counters(it, CounterType::PlusOnePlusOne, more);
            // Something attacks, so that every step of combat is played.
            let attacker = g.put("Invisible Stalker", active);
            g.lands("Swamp", who, 2);
            g.lands("Mountain", other(who), 2);
            let bolts = [g.hand("Lightning Bolt", other(who)), g.hand("Lightning Bolt", other(who))];
            g.library("Forest", P0, 3);
            g.library("Forest", P1, 3);
            g.start();
            let toughness = 1 + more;
            let mut marked = 0;
            let mut shielded = false;
            if shield {
                g.activate(who, it, 0, &[]);
                g.resolve_top();
                shielded = true;
            }
            let mut there = true;
            let on = |g: &Game| g.state.get_object(it).filter(|o| o.zone == Zone::Battlefield).map(|o| o.damage_marked);
            for (n, step) in STEPS.into_iter().enumerate() {
                g.reach(step, &[attacker]);
                assert_eq!(on(&g), there.then_some(marked), "as {step:?} begins\n{}", g.log());
                for (k, at) in [first, second].into_iter().enumerate() {
                    if at != n || !there { continue; }
                    g.cast(other(who), bolts[k], &[obj(it)]);
                    g.resolve_top();
                    marked += 3;
                    if marked >= toughness {
                        if shielded { shielded = false; marked = 0; } else { there = false; }
                    }
                    assert_eq!(on(&g), there.then_some(marked), "after 3 damage in {step:?}\n{}", g.log());
                }
            }
            let turn = g.state.turn_number;
            while g.state.turn_number == turn { g.idle(); }
            assert_eq!(on(&g), there.then_some(0), "the cleanup step took it off\n{}", g.log());
        });
}

/// CR 107.5: "A creature's activated ability with the tap symbol in its
/// activation cost can't be activated unless the creature has been under
/// its controller's control continuously since their most recent turn
/// began."
///
/// An Avacynian Priest taken by the other player's Olivia Voldaren and, some
/// turns later or never, given back as she is exiled: through six turns, who
/// controls it may use it exactly from the first turn of theirs that begins
/// with it theirs.
#[test]
fn every_creature_that_changes_hands_waits_for_a_turn_of_its_new_controllers() {
    let reg = cards();
    every("an Avacynian Priest of either player taken in the first or second of six turns and given back none to three turns later or never, looked at in every step of them, with either player's turn first",
        |e| {
            let who = e.one(&[P0, P1]);
            let active = e.one(&[P0, P1]);
            let taken = 1 + e.of(2);
            let back = [None, Some(taken), Some(taken + 1), Some(taken + 2), Some(taken + 3)][e.of(5)];
            let foe = other(who);
            let mut g = Game::new(&reg, Step::Upkeep, active);
            let priest = g.put("Avacynian Priest", who);
            g.state.add_counters(priest, CounterType::PlusOnePlusOne, 1);
            let olivia = g.put("Olivia Voldaren", foe);
            g.put("Kindercatch", foe);
            g.lands("Swamp", foe, 7);
            g.lands("Mountain", foe, 3);
            g.lands("Plains", who, 3);
            let swords = g.hand("Swords to Plowshares", who);
            g.library("Forest", P0, 8);
            g.library("Forest", P1, 8);
            g.start();
            let begins = g.state.turn_number;
            // The turn, counted from 1, in which its controller came to have
            // it; long ago at first.
            let mut since = -9i32;
            let mut holder = who;
            for turn in 1..=6usize {
                let now = if turn % 2 == 1 { active } else { other(active) };
                for step in STEPS {
                    if matches!(step, Step::DeclareBlockers | Step::CombatDamage) { continue; }
                    g.reach(step, &[]);
                    assert_eq!(usize::try_from(g.state.turn_number - begins).unwrap() + 1, turn);
                    if step == Step::PrecombatMain && turn == taken {
                        g.take(foe, olivia, priest);
                        (holder, since) = (foe, i32::try_from(turn).unwrap());
                    }
                    if step == Step::PostcombatMain && back == Some(turn) {
                        g.cast(who, swords, &[obj(olivia)]);
                        g.resolve_top();
                        (holder, since) = (who, i32::try_from(turn).unwrap());
                    }
                    assert_eq!(g.state.get_object(priest).unwrap().controller, holder);
                    // Its controller's most recent turn began this turn or last.
                    let began = i32::try_from(turn).unwrap() - i32::from(now != holder);
                    let mut h = g.clone();
                    h.give_priority(holder);
                    let offered = h.legal().actions.iter().any(|a| matches!(a, Action::ActivateAbility { object_id, .. } if *object_id == priest));
                    assert_eq!(offered, began > since, "turn {turn} of p{}, {step:?}, held by p{} since turn {since}\n{}", now.0, holder.0, g.log());
                }
            }
        });
}

// --------------------------------------- 101.3: as much of it as can be done

/// CR 101.3: "Any part of an instruction that's impossible to perform is
/// ignored."
///
/// Each instruction of the pool that asks for a number of cards or creatures
/// of a player, with none of them there to one more than it asks for: as
/// many as there are, and no more than it asks for, are moved where it says,
/// nothing else of either player's is, and nobody has lost.
#[test]
fn every_instruction_is_carried_out_as_far_as_there_is_anything_to_carry_it_out_on() {
    let reg = cards();
    // The card, how many it asks for, where from and where to.
    let asks: &[(&str, usize, Zone, Zone)] = &[
        ("Make a Wish", 2, Zone::Graveyard, Zone::Hand),
        ("Moldgraf Monstrosity", 2, Zone::Graveyard, Zone::Battlefield),
        ("Ghoulraiser", 1, Zone::Graveyard, Zone::Hand),
        ("Charmbreaker Devils", 1, Zone::Graveyard, Zone::Hand),
        ("Curse of Oblivion", 2, Zone::Graveyard, Zone::Exile),
        ("Graveyard Shovel", 1, Zone::Graveyard, Zone::Exile),
        ("Brain Weevil", 2, Zone::Hand, Zone::Graveyard),
        ("Night Terrors", 1, Zone::Hand, Zone::Exile),
        ("Curse of the Bloody Tome", 2, Zone::Library, Zone::Graveyard),
        ("Splinterfright", 2, Zone::Library, Zone::Graveyard),
        ("Dream Twist", 3, Zone::Library, Zone::Graveyard),
        ("Nephalia Drownyard", 3, Zone::Library, Zone::Graveyard),
        ("Armored Skaab", 4, Zone::Library, Zone::Graveyard),
        ("Ghoulcaller's Bell", 1, Zone::Library, Zone::Graveyard),
        ("Mulch", 4, Zone::Library, Zone::Hand),
        ("Forbidden Alchemy", 4, Zone::Library, Zone::Graveyard),
        ("Liliana of the Veil", 1, Zone::Battlefield, Zone::Graveyard),
    ];
    every("seventeen cards of the pool that have a player return, exile, discard, mill, reveal, look at or sacrifice one to four things, each with none of them there to one more than it asks for, for either player and at every choice of which it leaves",
        |e| {
            let (name, ask, from, to) = e.one(asks);
            let who = e.one(&[P0, P1]);
            let there = e.of(ask + 2);
            // Whose card it is: one that says "you" is the player's own.
            let own = matches!(name, "Make a Wish" | "Moldgraf Monstrosity" | "Ghoulraiser" | "Charmbreaker Devils" | "Splinterfright"
                | "Armored Skaab" | "Mulch" | "Forbidden Alchemy");
            let by = if own { who } else { other(who) };
            let upkeep = matches!(name, "Charmbreaker Devils" | "Curse of Oblivion" | "Curse of the Bloody Tome" | "Splinterfright");
            let mut g = Game::new(&reg, if upkeep { Step::Untap } else { Step::PrecombatMain }, if upkeep { who } else { by });
            if upkeep { g.state.priority_player = None; }
            let one = match name {
                "Charmbreaker Devils" => "Think Twice",
                "Mulch" => "Forest",
                _ => "Walking Corpse",
            };
            let things: Vec<ObjectId> = (0..there).map(|_| match from {
                Zone::Graveyard => g.graveyard(one, who),
                Zone::Hand => g.hand(one, who),
                Zone::Library => g.library(one, who, 1)[0],
                _ => g.put(one, who),
            }).collect();
            g.library("Forest", other(who), 5);
            for land in ["Plains", "Island", "Swamp", "Mountain", "Forest"] { g.lands(land, by, 3); }
            let spell = !upkeep && !matches!(name, "Moldgraf Monstrosity" | "Graveyard Shovel" | "Brain Weevil" | "Nephalia Drownyard"
                | "Ghoulcaller's Bell" | "Liliana of the Veil");
            let source = if spell { g.hand(name, by) } else { g.put(name, by) };
            if name.starts_with("Curse") { g.state.get_object_mut(source).unwrap().attached_to_player = Some(who); }
            if name == "Splinterfright" { g.state.add_counters(source, CounterType::PlusOnePlusOne, 1); }
            let blade = g.hand("Doom Blade", by);
            g.start();
            let choose = |g: &mut Game, e: &mut every::Every| while let Some(AwaitingAction::ResolutionChoice { player, choice, .. }) = g.state.awaiting_action.clone() {
                let reply = match choice {
                    ResolutionChoiceKind::ChooseCardFromHand { cards, .. } => ResolvedChoice::ChosenCard(e.one(&cards)),
                    ResolutionChoiceKind::ChooseTarget { options, .. } => ResolvedChoice::ChosenTarget(Some(e.one(&options))),
                    ResolutionChoiceKind::ChooseFromLookedAt { looked_at, .. } => ResolvedChoice::ChosenCard(e.one(&looked_at)),
                    ResolutionChoiceKind::ChooseObjectSet { options, min, max, .. } => {
                        assert_eq!((min, max), (ask, ask));
                        let left_out = e.of(options.len());
                        ResolvedChoice::ChosenObjectSet(options.iter().enumerate().filter(|(i, _)| *i != left_out).map(|(_, &c)| c).collect())
                    }
                    asked => panic!("{name}: {asked:?}"),
                };
                g.answer(player, reply);
            };
            if spell {
                let at: Vec<Target> = if matches!(name, "Dream Twist" | "Night Terrors") { vec![Target::Player(who)] } else { vec![] };
                g.cast(by, source, &at);
            } else if name == "Moldgraf Monstrosity" {
                g.cast(by, blade, &[obj(source)]);
            } else if !upkeep {
                let offers = g.legal().actions;
                let action = offers.iter().find(|a| match a {
                    Action::ActivateAbility { object_id, targets, .. } => *object_id == source
                        && (targets.is_empty() || targets.as_slice() == [Target::Player(who)]),
                    Action::ActivateLoyaltyAbility { object_id, ability_index: 1, targets } => *object_id == source
                        && targets.as_slice() == [Target::Player(who)],
                    _ => false,
                }).unwrap_or_else(|| panic!("{name}: {offers:?}")).clone();
                g.act(by, &action);
            }
            // The creatures whose abilities these are resolve first.
            if matches!(name, "Moldgraf Monstrosity" | "Ghoulraiser" | "Armored Skaab") { g.resolve_top(); }
            let zones = |g: &Game| g.state.objects_in_id_order().iter().filter(|o| o.owner != who && o.id != source)
                .map(|o| (o.id, o.zone)).collect::<Vec<_>>();
            let (life, others) = ([P0, P1].map(|p| g.state.get_player(p).life), zones(&g));
            g.resolve_top();
            choose(&mut g, e);
            assert!(g.state.stack.is_empty(), "{name}\n{}", g.log());

            let done = there.min(ask);
            let moved = |z: Zone| things.iter().filter(|&&c| g.zone(c) == Some(z)).count();
            assert_eq!(moved(from), there - done, "{name}: of {there} it takes {done} from the {from:?}\n{}", g.log());
            // Forbidden Alchemy has one of them kept in the hand.
            let kept = usize::from(name == "Forbidden Alchemy" && done > 0);
            assert_eq!((moved(to), moved(Zone::Hand)), (done - kept, if to == Zone::Hand { done } else if from == Zone::Hand { there - done } else { kept }));
            assert!(!g.over(), "nobody has lost");
            // Graveyard Shovel: "If it's a creature card, you gain 2 life."
            let gain = if name == "Graveyard Shovel" && done > 0 { 2 } else { 0 };
            for p in [P0, P1] {
                assert_eq!(g.state.get_player(p).life, life[at(p)] + if p == by { gain } else { 0 });
            }
            // The Bell has each player mill a card.
            if name != "Ghoulcaller's Bell" { assert_eq!(zones(&g), others, "nothing of the other player's is touched by {name}\n{}", g.log()); }
        });
}

// ------------------------------------ 113.6: where an ability functions from

/// The game two turns run through: a Human cast from the hand and an instant
/// from the graveyard, an attack with a Zombie that is blocked by a Human,
/// who dies of it, and a Vampire that is not, a second attack, damage dealt
/// to each player, and the beginning and end of each player's turn. `extra` is
/// put where it says beside it all, one of it for each player. `seen` is
/// handed what every player can see at each decision, the extra cards left
/// out, until it says to stop, and a line that says so if a move of these
/// turns is not offered.
fn two_eventful_turns(reg: &std::rc::Rc<CardRegistry>, extra: Option<(&str, Zone)>, mut seen: impl FnMut(&GameState, &str) -> bool) {
    let mut g = Game::new(reg, Step::Untap, P0);
    g.state.priority_player = None;
    g.lands("Plains", P0, 2);
    g.lands("Mountain", P0, 4);
    g.lands("Swamp", P1, 2);
    let vampire = g.put("Vampire Interloper", P0);
    let corpse = g.put("Walking Corpse", P0);
    let blocker = g.put("Selfless Cathar", P1);
    let flyer = g.put("Chapel Geist", P1);
    g.graveyard("Think Twice", P0);
    g.graveyard("Grizzly Bears", P1);
    let inquisitor = g.hand("Elite Inquisitor", P0);
    let flame = g.graveyard("Geistflame", P0);
    let bump = g.hand("Bump in the Night", P1);
    g.library("Forest", P0, 5);
    g.library("Forest", P1, 5);
    let others: Vec<ObjectId> = extra.iter().flat_map(|&(name, zone)| [P0, P1].map(|owner| {
        let id = match zone {
            Zone::Battlefield => g.put(name, owner),
            Zone::Hand => g.hand(name, owner),
            Zone::Library => g.library(name, owner, 1)[0],
            _ => g.graveyard(name, owner),
        };
        if zone == Zone::Exile { g.state.move_object(id, zone, reg); }
        assert_eq!(g.zone(id), Some(zone));
        id
    })).collect();
    g.state.forget_events();
    g.state.pending_triggers.clear();
    g.state.creature_died_this_turn = false;
    let mut turn_of_p1 = false;
    engine::resume_game_loop(&mut g.state, reg, |s, who, legal| {
        turn_of_p1 |= s.active_player == P1;
        let what = |id: ObjectId| {
            let o = s.get_object(id).unwrap();
            format!("{}{:?}{:?}{}{}{:?}", o.name, s.effective_power(id, reg), s.effective_toughness(id, reg),
                if o.tapped { "T" } else { "" }, o.damage_marked, o.counters.iter().filter(|(_, &n)| n > 0).map(|(k, n)| format!("{k:?}{n}")).collect::<Vec<_>>())
        };
        let mut line = format!("turn {} {:?}, p{} to act{}, {} on the stack, life {} and {}:", s.turn_number, s.step, who.0,
            if s.awaiting_action.is_some() { " on a question" } else { "" }, s.stack.len(), s.get_player(P0).life, s.get_player(P1).life);
        for o in s.objects_in_id_order().iter().filter(|o| !others.contains(&o.id)) {
            // A card elsewhere has no more to it than its name.
            let is = if o.zone == Zone::Battlefield { what(o.id) } else { o.name.clone() };
            line.push_str(&format!(" {:?} p{} {is};", o.zone, o.controller.0));
        }
        if !seen(s, &line) || turn_of_p1 && s.active_player == P0 { return Action::AbandonGame; }
        // The moves of the game, each at the first decision it can be made.
        let zone = |c: ObjectId| s.get_object(c).map(|o| o.zone);
        let cast = |c: ObjectId, at: &[Target]| legal.actions.iter().find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == c && targets.as_slice() == at)).cloned();
        let action = match (s.step, &s.awaiting_action) {
            (_, Some(AwaitingAction::DeclareAttackers)) => Some(Action::DeclareAttackers {
                attackers: if turn_of_p1 { vec![(flyer, P0)] } else { vec![(vampire, P1), (corpse, P1)] }, planeswalker_attacks: vec![] }),
            (_, Some(AwaitingAction::DeclareBlockers { .. })) =>
                Some(Action::DeclareBlockers { assignments: if turn_of_p1 { vec![] } else { vec![(blocker, corpse)] } }),
            (Step::PrecombatMain, None) if who == P0 && !turn_of_p1 && zone(inquisitor) == Some(Zone::Hand) => cast(inquisitor, &[]),
            (Step::PrecombatMain, None) if who == P0 && zone(flame) == Some(Zone::Graveyard) && s.stack.is_empty() => cast(flame, &[Target::Player(P1)]),
            (Step::PostcombatMain, None) if turn_of_p1 && who == P1 && zone(bump) == Some(Zone::Hand) => cast(bump, &[Target::Player(P0)]),
            _ => Some(Action::PassPriority),
        };
        match action.filter(|a| legal.permits(a)) {
            Some(action) => action,
            None => { seen(s, "a move of these turns is not offered"); Action::AbandonGame }
        }
    });
}

/// CR 113.6: "Abilities of an instant or sorcery spell usually function only
/// while that object is on the stack. Abilities of all other objects usually
/// function only while that object is on the battlefield."
///
/// Two turns in which creatures enter, attack, block, are dealt damage and
/// die, a spell is cast from a graveyard and each step begins, played beside
/// every card of the pool in each zone but the battlefield and the stack,
/// one of each player's: at every decision everything a player can see is
/// as it is without them. But for Dearly Departed, whose text says it works from the
/// graveyard (113.6b). And on the battlefield permanents that watch each of
/// those events do change the turns, or the turns would show nothing.
#[test]
fn every_card_that_is_not_on_the_battlefield_changes_nothing_that_happens() {
    let reg = cards();
    let mut plain = Vec::new();
    two_eventful_turns(&reg, None, |_, line| { plain.push(line.to_string()); true });
    assert!(plain.len() > 40, "{} decisions", plain.len());
    let names: Vec<String> = reg.all_names().into_iter().map(String::from).collect();
    let changes = |name: &str, zone: Zone| {
        let mut at = 0;
        let mut change = None;
        two_eventful_turns(&reg, Some((name, zone)), |s, line| {
            if change.is_none() && plain.get(at).is_none_or(|p| p != line) {
                change = Some(format!("{:?}\n is not\n{line}\n{:?}", plain.get(at), s.game_log.iter().rev().take(12).rev().map(|e| &e.message).collect::<Vec<_>>()));
            }
            at += 1;
            change.is_none()
        });
        if at < plain.len() && change.is_none() { change = Some(format!("the turns end after {at} decisions of {}", plain.len())); }
        change
    };
    every("each card of the pool in the hand, the graveyard, the library or the exile of each player, beside two turns with a Human cast, a flashback, two attacks, a block, a death, and damage to each player",
        |e| {
            let name = e.one(&names);
            let zone = e.one(&[Zone::Hand, Zone::Graveyard, Zone::Library, Zone::Exile]);
            let change = changes(&name, zone);
            // The Human P0 casts enters with a +1/+1 counter.
            let works = name == "Dearly Departed" && zone == Zone::Graveyard;
            assert_eq!(change.is_some(), works, "{name} in the {zone:?}: {}", change.unwrap_or_default());
        });
    // One for each event, on the battlefield, where its ability functions.
    for name in ["Glorious Anthem", "Champion of the Parish", "Mentor of the Meek", "Falkenrath Noble", "Village Cannibals",
        "Rakish Heir", "Burning Vengeance", "Splinterfright", "Reaper from the Abyss", "Village Ironsmith", "Bloodcrazed Neonate"] {
        assert!(changes(name, Zone::Battlefield).is_some(), "the turns show nothing of {name}");
    }
}

/// CR 113.6e-f, 113.6m: a card may be played or cast from where its own text
/// or its type lets it be, and "An ability whose cost or effect specifies
/// that it moves the object it's on out of a particular zone functions only
/// in that zone".
///
/// Every card of the pool in the hand, graveyard, library and exile of either
/// player, with mana for anything and something for each target: all that is
/// ever offered with it is its owner's playing or casting it from their
/// hand, and from the graveyard with flashback or Skaab Ruinator's own words.
#[test]
fn every_card_that_is_not_on_the_battlefield_is_offered_for_nothing_but_a_cast_its_text_allows() {
    let reg = cards();
    let names: Vec<String> = reg.all_names().into_iter().map(String::from).collect();
    every("each card of the pool in the hand, the graveyard, the library or the exile of either player, looked at with each player holding priority in either player's main phase, with nothing on the stack and with a spell there",
        |e| {
            let name = e.one(&names);
            let zone = e.one(&[Zone::Hand, Zone::Graveyard, Zone::Library, Zone::Exile]);
            let owner = e.one(&[P0, P1]);
            let active = e.one(&[P0, P1]);
            let d = reg.face_data_by_name(&name).unwrap();
            let text = d.oracle_text.clone();
            let mut g = Game::new(&reg, Step::PrecombatMain, active);
            for p in [P0, P1] {
                for land in ["Plains", "Island", "Swamp", "Mountain", "Forest"] { g.lands(land, p, 2); }
                // Something for each kind of target, cost and count.
                for permanent in ["Grizzly Bears", "Vampire Interloper", "Traveler's Amulet", "Intangible Virtue"] { g.put(permanent, p); }
                for _ in 0..3 { g.graveyard("Walking Corpse", p); }
                for t in [ManaType::White, ManaType::Blue, ManaType::Black, ManaType::Red, ManaType::Green] {
                    g.state.get_player_mut(p).mana_pool.add(t, 4);
                }
                g.library("Forest", p, 2);
            }
            // Of two that are the same one alone is offered.
            let first = g.hand(if name == "Think Twice" { "Moonmist" } else { "Think Twice" }, active);
            let flashed = g.graveyard("Bump in the Night", owner);
            g.state.move_object(flashed, Zone::Exile, &reg);
            let card = match zone {
                Zone::Graveyard => g.graveyard(&name, owner),
                Zone::Hand => g.hand(&name, owner),
                Zone::Library => g.library(&name, owner, 1)[0],
                _ => { let id = g.graveyard(&name, owner); g.state.move_object(id, zone, &reg); id }
            };
            g.start();
            let land = d.card_types.contains(&CardType::Land);
            let instant = d.card_types.contains(&CardType::Instant) || text.starts_with("Flash\n") || text.starts_with("Flash (");
            for respond in [false, true] {
                let mut g = g.clone();
                if respond { g.cast(active, first, &[]); }
                for holder in [active, other(active)] {
                    g.give_priority(holder);
                    let own_main = holder == active && !respond;
                    let from_here = match zone {
                        Zone::Hand => true,
                        Zone::Graveyard => d.flashback_cost.is_some() || text.contains("You may cast this card from your graveyard."),
                        _ => false,
                    };
                    let may = holder == owner && from_here && (own_main || instant && !land);
                    let mut cast = false;
                    for a in &g.legal().actions {
                        let (id, plays) = match a {
                            Action::CastSpell { object_id, .. } => (*object_id, !land),
                            Action::PlayLand { object_id } => (*object_id, land),
                            Action::ActivateAbility { object_id, .. } | Action::ActivateManaAbility { object_id, .. }
                            | Action::ActivateLoyaltyAbility { object_id, .. } => (*object_id, false),
                            _ => continue,
                        };
                        if id != card { continue; }
                        assert!(plays && may, "{name} in the {zone:?} of p{}, p{} to act: {a:?}", owner.0, holder.0);
                        cast = true;
                    }
                    // Counterspells want a spell, Smite the Monstrous a creature
                    // of power 4, Rebuke one that attacks: what has no target
                    // there is not offered.
                    let no_target = text.contains("target creature with power 4 or greater") || text.contains("target attacking creature")
                        || !respond && text.contains("target spell");
                    assert_eq!(cast, may && !no_target, "{name} in the {zone:?} of p{}, p{} to act, on p{}'s turn, a spell on the stack: {respond}",
                        owner.0, holder.0, active.0);
                }
            }
        });
}
