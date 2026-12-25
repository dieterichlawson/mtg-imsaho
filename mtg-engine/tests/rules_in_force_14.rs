//! Ranges of the rules of part 1 of the Comprehensive Rules in force
//! (effective November 6, 2026), 101 to 117, that the ledger had for a range
//! only proofs of one engine function with its neighbours stood in for: the
//! turn and who does what in it, what costs are paid with, and what a spell
//! or ability has for its targets. Each `every_` test plays every combination
//! of what its rules range over on the engine as it ships, through its own
//! game loop as in `rules_in_force_3.rs`, and works out what must come of it
//! from the rules' words and the cards' Oracle text. What an object is and
//! whose is in `rules_in_force_14_2.rs`.

mod common;
#[path = "common/every.rs"]
mod every;

use common::*;
use every::every;
use mtg_engine::actions::{Action, ResolvedChoice, Target};
use mtg_engine::cards::{CardData, CardRegistry};
use mtg_engine::engine::{self, Decklist, GameConfig, LegalActions};
use mtg_engine::state::{AwaitingAction, GameResult, GameState, ResolutionChoiceKind, StackEntry};
use mtg_engine::types::*;
use std::collections::BTreeMap;
use std::rc::Rc;

/// A game played one decision at a time through the engine's loop.
#[derive(Clone)]
struct Game {
    state: GameState,
    reg: Rc<CardRegistry>,
}

/// One object as a player sees it.
#[derive(Clone, Debug, PartialEq)]
struct Thing {
    name: String,
    zone: Zone,
    controller: PlayerId,
    tapped: bool,
    /// Of a creature on the battlefield.
    pt: Option<(i32, i32)>,
    damage: u32,
    counters: Vec<(CounterType, u32)>,
    attached: Option<ObjectId>,
}

/// Everything there is, and each player's life.
#[derive(Clone, Debug, PartialEq)]
struct Table {
    things: BTreeMap<ObjectId, Thing>,
    life: [i32; 2],
}

impl Table {
    /// `id` is in `zone` of its owner `owner` now: a new object there, with
    /// nothing of what it was (CR 400.7).
    fn moved(&mut self, id: ObjectId, zone: Zone, owner: PlayerId) {
        let thing = self.things.get_mut(&id).expect("it is there");
        *thing = Thing { name: thing.name.clone(), zone, controller: owner, tapped: false, pt: None, damage: 0,
            counters: vec![], attached: None };
    }
    fn at(&mut self, id: ObjectId) -> &mut Thing { self.things.get_mut(&id).expect("it is there") }
    fn is(&self, want: &Table, g: &Game, what: &str) {
        if self == want { return; }
        let mut wrong = vec![];
        for id in self.things.keys().chain(want.things.keys().filter(|id| !self.things.contains_key(id))) {
            let (is, should) = (self.things.get(id), want.things.get(id));
            if is != should { wrong.push(format!("{id:?} is {is:?}\n   and should be {should:?}")); }
        }
        panic!("{what}: life {:?}, should be {:?}\n{}\n{}", self.life, want.life, wrong.join("\n"), g.log());
    }
}

impl Game {
    fn new(reg: &Rc<CardRegistry>, step: Step, active: PlayerId) -> Self {
        let mut state = game_at_step(step, active);
        state.observe_every_submit = true;
        Self { state, reg: reg.clone() }
    }

    fn put(&mut self, name: &str, who: PlayerId) -> ObjectId {
        named_permanent(&mut self.state, &self.reg, name, who)
    }
    fn hand(&mut self, name: &str, who: PlayerId) -> ObjectId {
        spell_in_hand(&mut self.state, &self.reg, name, who)
    }
    fn library(&mut self, name: &str, who: PlayerId, n: usize) -> Vec<ObjectId> {
        let cards = stock_library_with(&mut self.state, &self.reg, who, name, n);
        let printed = self.reg.card_data(self.reg.get_id_by_name(name).unwrap()).unwrap();
        for &card in &cards {
            let o = self.state.get_object_mut(card).unwrap();
            (o.name, o.power, o.toughness) = (name.into(), printed.power, printed.toughness);
        }
        cards
    }
    fn graveyard(&mut self, name: &str, who: PlayerId) -> ObjectId {
        named_card_in_graveyard(&mut self.state, &self.reg, name, who)
    }
    fn exiled(&mut self, name: &str, who: PlayerId) -> ObjectId {
        let card = self.graveyard(name, who);
        self.state.move_object(card, Zone::Exile, &self.reg.clone());
        card
    }

    /// Setup done: nothing that placing the board queued is an event of the game.
    fn start(&mut self) {
        self.state.forget_events();
        self.state.pending_triggers.clear();
        self.state.creature_died_this_turn = false;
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
    /// `who` sends `action`, offered or not: who is asked next, if anyone is.
    fn tries(&mut self, who: PlayerId, action: &Action) -> Option<PlayerId> {
        let mut asked = vec![];
        engine::resume_game_loop(&mut self.state, &self.reg, |_, p, _| {
            asked.push(p);
            if asked.len() == 1 { action.clone() } else { Action::AbandonGame }
        });
        assert_eq!(asked[0], who, "p{} is asked, not p{}", asked[0].0, who.0);
        asked.get(1).copied()
    }
    /// What the game is once `who` has answered the question open with one of
    /// the answers it does not take.
    fn after_answering(&self, who: PlayerId, choice: ResolvedChoice) -> Game {
        let mut g = self.clone();
        let mut played = false;
        engine::resume_game_loop(&mut g.state, &g.reg, |_, p, _| {
            if played { return Action::AbandonGame; }
            assert_eq!(p, who);
            played = true;
            Action::ResolveChoice { choice: choice.clone() }
        });
        assert!(played, "nobody was asked");
        g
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

    /// Every way in which `who`, who has priority, may cast `spell` now.
    fn casts(&self, who: PlayerId, spell: ObjectId) -> Vec<Action> {
        if self.holder() != who { return vec![]; }
        self.legal().actions.into_iter()
            .filter(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell)).collect()
    }
    fn cast(&mut self, who: PlayerId, spell: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        let casts = self.casts(who, spell);
        let action = casts.iter().find(|a| matches!(a, Action::CastSpell { targets: t, .. } if t.as_slice() == targets))
            .unwrap_or_else(|| panic!("{} at {targets:?} is not offered; offered {casts:?}\n{}",
                self.state.obj_name(spell), self.log())).clone();
        self.act(who, &action);
    }
    /// The same, paid for with mana put into the pool for it: exactly its cost.
    fn cast_paid(&mut self, who: PlayerId, spell: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        let name = self.state.get_object(spell).unwrap().name.clone();
        add_mana_for(&mut self.state, &self.reg, &name, who);
        self.cast(who, spell, targets);
    }
    /// A spell of `who`'s that no player had: `name` put into their hand and
    /// cast at `targets` for exactly its cost.
    fn cast_new(&mut self, who: PlayerId, name: &str, targets: &[Target]) -> ObjectId {
        let spell = self.hand(name, who);
        self.cast_paid(who, spell, targets);
        spell
    }
    /// The same for a cost other than its mana cost, as it is printed.
    fn cast_paid_for(&mut self, who: PlayerId, spell: ObjectId, cost: &str) {
        self.give_priority(who);
        self.mana(who, &Cost::read(cost).paid_with(ManaType::Colorless, 0));
        self.cast(who, spell, &[]);
    }
    /// Each question open answered with the first of what is offered that is something.
    fn first_answers(&mut self) {
        while self.state.awaiting_action.is_some() {
            let answer = self.legal().actions.into_iter().filter_map(|a| if let Action::ResolveChoice { choice } = a { Some(choice) } else { None })
                .find(|c| !matches!(c, ResolvedChoice::ChosenTarget(None) | ResolvedChoice::PayDecision(true) | ResolvedChoice::YesNoDecision(false)))
                .unwrap_or_else(|| panic!("no answer to {:?}", self.state.awaiting_action));
            self.answer(answer);
        }
    }
    /// `who` names these of the targets they are asked for.
    fn pick(&mut self, who: PlayerId, pick: &[Target]) {
        let (options, min, max) = self.slot(who);
        assert!(pick.iter().all(|t| options.contains(t)) && (min..=max).contains(&pick.len()),
            "{pick:?} is not {min} to {max} of {options:?}\n{}", self.log());
        self.answer(ResolvedChoice::ChosenTargetSet(pick.to_vec()));
    }
    /// The slot `who` is asked to fill: what may go in it, how many at least and at most.
    fn slot(&self, who: PlayerId) -> (Vec<Target>, usize, usize) {
        match self.prompt() {
            (p, ResolutionChoiceKind::ChooseTargetSet { options, min, max, .. }) if p == who => (options, min, max),
            other => panic!("expected p{} to be asked for targets, got {other:?}", who.0),
        }
    }
    /// What the player with priority may do with ability `index` of `source`.
    fn activations(&self, source: ObjectId, index: usize) -> Vec<Action> {
        self.legal().actions.into_iter().filter(|a| match a {
            Action::ActivateAbility { object_id, ability_index, .. }
            | Action::ActivateManaAbility { object_id, ability_index }
            | Action::ActivateLoyaltyAbility { object_id, ability_index, .. } =>
                *object_id == source && *ability_index == index,
            _ => false,
        }).collect()
    }
    fn activate(&mut self, who: PlayerId, source: ObjectId, index: usize, targets: &[Target]) {
        self.give_priority(who);
        let action = self.activations(source, index).into_iter().find(|a| match a {
            Action::ActivateAbility { targets: t, .. } | Action::ActivateLoyaltyAbility { targets: t, .. } => t.as_slice() == targets,
            _ => targets.is_empty(),
        }).unwrap_or_else(|| panic!("no ability {index} of {} at {targets:?}; offered {:?}\n{}",
            self.state.obj_name(source), self.legal().actions, self.log()));
        self.act(who, &action);
    }
    /// A board on which each card of the pool can be cast, and each ability
    /// of one activated, for its mana: something for every target and every
    /// other cost, and no mana but what is put into a pool.
    fn where_all_can_be_paid(reg: &Rc<CardRegistry>, who: PlayerId) -> Self {
        let mut g = Game::new(reg, Step::PrecombatMain, who);
        for p in [who, other(who)] {
            for name in ["Grizzly Bears", "Stromkirk Patrol", "Chapel Geist", "Walking Corpse", "Elder Cathar", "Cobbled Wings",
                "Intangible Virtue"] { g.put(name, p); }
            for name in ["Walking Corpse", "Walking Corpse", "Grizzly Bears", "Grizzly Bears", "Divination"] { g.graveyard(name, p); }
            g.exiled("Think Twice", p);
            g.library("Forest", p, 8);
            let land = g.put("Forest", p);
            g.state.get_object_mut(land).unwrap().tapped = true;
            g.hand("Forest", p);
        }
        g
    }
    /// The questions a cast or an activation asks before it is made, each
    /// answered with the fewest it takes, or one, and an {X} with `x`.
    fn finish(&mut self, x: u32) {
        while self.state.awaiting_action.is_some() {
            let answer = match self.prompt().1 {
                ResolutionChoiceKind::ChooseTargetSet { options, min, by_count, .. } => {
                    let of = by_count.iter().find(|(n, _)| *n == 1).map_or(options, |(_, allowed)| allowed.clone());
                    ResolvedChoice::ChosenTargetSet(of[..min.max(1)].to_vec())
                }
                ResolutionChoiceKind::ChooseExileFromGraveyard { options, min, .. } => ResolvedChoice::ChosenExileSet(options[..min].to_vec()),
                ResolutionChoiceKind::ChooseXFunding { options, .. } =>
                    ResolvedChoice::XFunding(mtg_engine::funding::allocate_for_x(&options, x).0),
                ResolutionChoiceKind::ChooseTarget { options, .. } => ResolvedChoice::ChosenTarget(Some(options[0].clone())),
                other => panic!("a cast or an activation asks {other:?}"),
            };
            self.answer(answer);
        }
    }
    /// What `name` may have as a target only as creatures attack: `who` attacks.
    fn to_attack_for(&mut self, name: &str, who: PlayerId) {
        if name != "Rebuke" { return; }
        let attacker = self.state.objects_in_id_order().iter().find(|o| o.controller == who && o.zone == Zone::Battlefield && o.name == "Grizzly Bears").unwrap().id;
        self.attack(&[attacker]);
    }
    fn empty_pools(&mut self) { for p in [P0, P1] { self.state.get_player_mut(p).mana_pool.empty(); } }
    fn offers_a_land(&self) -> bool { self.legal().actions.iter().any(|a| matches!(a, Action::PlayLand { .. })) }
    fn mana(&mut self, who: PlayerId, mana: &[(ManaType, u32)]) {
        add_mana(&mut self.state, who, mana);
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
    /// The targets the open question offers.
    fn options(&self) -> Vec<Target> {
        match self.prompt().1 {
            ResolutionChoiceKind::ChooseTarget { options, .. } => options,
            other => panic!("expected a target to choose, got {other:?}\n{}", self.log()),
        }
    }
    fn choose(&mut self, target: Target) {
        assert!(self.options().contains(&target), "{target:?} is not offered: {:?}\n{}", self.options(), self.log());
        self.answer(ResolvedChoice::ChosenTarget(Some(target)));
    }

    /// Whether a player has priority in `step`.
    fn is_at(&self, step: Step) -> bool {
        self.state.step == step && self.state.awaiting_action.is_none() && self.state.priority_player.is_some()
    }
    /// The next decision of a turn in which nothing is done.
    fn do_nothing(&mut self) {
        match &self.state.awaiting_action {
            Some(AwaitingAction::DeclareAttackers) => self.attack(&[]),
            Some(AwaitingAction::DeclareBlockers { .. }) => self.block(&[]),
            None => self.pass(),
            other => panic!("doing nothing: {other:?}\n{}", self.log()),
        }
    }
    /// Pass (declaring no attack and no block) until `step` has begun.
    fn advance_to(&mut self, step: Step) {
        for _ in 0..200 {
            if self.state.step == step { return; }
            self.do_nothing();
        }
        panic!("never reached {step:?}\n{}", self.log());
    }
    /// On to the main phase of the next turn.
    fn next_main(&mut self) {
        let turn = self.state.turn_number;
        while self.state.turn_number == turn { self.do_nothing(); }
        self.advance_to(Step::PrecombatMain);
    }
    fn attack(&mut self, attackers: &[ObjectId]) { self.attack_at(attackers, &[]); }
    /// These at the player, these each at a planeswalker.
    fn attack_at(&mut self, attackers: &[ObjectId], at_walkers: &[(ObjectId, ObjectId)]) {
        self.advance_to(Step::DeclareAttackers);
        let active = self.state.active_player;
        self.act(active, &Action::DeclareAttackers {
            attackers: attackers.iter().map(|&a| (a, other(active))).collect(), planeswalker_attacks: at_walkers.to_vec() });
    }
    fn block(&mut self, blocks: &[(ObjectId, ObjectId)]) {
        self.advance_to(Step::DeclareBlockers);
        let defender = other(self.state.active_player);
        self.act(defender, &Action::DeclareBlockers { assignments: blocks.to_vec() });
    }

    fn zone(&self, id: ObjectId) -> Option<Zone> { self.state.get_object(id).map(|o| o.zone) }
    fn owner(&self, id: ObjectId) -> PlayerId { self.state.get_object(id).expect("it is there").owner }
    fn life(&self, who: PlayerId) -> i32 { self.state.get_player(who).life }
    fn pt(&self, id: ObjectId) -> (i32, i32) {
        (self.state.effective_power(id, &self.reg).unwrap(), self.state.effective_toughness(id, &self.reg).unwrap())
    }
    fn counters(&self, id: ObjectId, kind: CounterType) -> u32 { counters_of(&self.state, id, kind) }
    fn tapped(&self, id: ObjectId) -> bool { self.state.get_object(id).expect("it is there").tapped }
    fn cards_in(&self, zone: Zone, who: PlayerId) -> Vec<ObjectId> {
        self.state.objects_in_zone(zone, who).iter().map(|o| o.id).collect()
    }
    fn table(&self) -> Table {
        let things = self.state.objects_in_id_order().iter().map(|o| {
            let here = o.zone == Zone::Battlefield;
            let mut counters: Vec<(CounterType, u32)> = [CounterType::PlusOnePlusOne, CounterType::Loyalty, CounterType::Slime,
                CounterType::Study].iter().map(|&k| (k, self.counters(o.id, k))).filter(|&(_, n)| n > 0).collect();
            counters.shrink_to_fit();
            (o.id, Thing {
                name: self.state.name_of(o.id, &self.reg), zone: o.zone, controller: o.controller, tapped: o.tapped,
                pt: (here && self.state.is_creature(o.id, &self.reg)).then(|| self.pt(o.id)),
                damage: o.damage_marked, counters, attached: o.attached_to,
            })
        }).collect();
        Table { things, life: [self.life(P0), self.life(P1)] }
    }
    fn log(&self) -> String {
        self.state.game_log.iter().rev().take(40).rev().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}

fn cards() -> Rc<CardRegistry> { Rc::new(registry()) }
fn obj(id: ObjectId) -> Target { Target::Object(id) }
fn other(p: PlayerId) -> PlayerId { if p == P0 { P1 } else { P0 } }
fn at(p: PlayerId) -> usize { usize::from(p.0) }

/// The printed front of each card of the pool that `keep` accepts, by name
/// (`card_characteristics.rs` holds every one to its Oracle record).
fn pool(reg: &CardRegistry, keep: impl Fn(&CardData) -> bool) -> Vec<CardData> {
    let mut all: Vec<CardData> = reg.all_names().iter()
        .filter_map(|n| reg.card_data(reg.get_id_by_name(n)?)).filter(|d| keep(d)).collect();
    all.sort_by(|a, b| a.name.cmp(&b.name));
    all
}

/// What the Oracle record of each card says: its mana cost and its text.
fn oracle() -> BTreeMap<String, (String, String)> {
    let raw = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../data/oracle_cache.json")).expect("the Oracle records");
    let json: serde_json::Value = serde_json::from_str(&raw).expect("they are JSON");
    json["cards"].as_object().unwrap().iter().map(|(name, card)| (name.clone(),
        (card["mana_cost"].as_str().unwrap_or("").to_string(), card["oracle_text"].as_str().unwrap_or("").to_string()))).collect()
}

// ------------------------------- 103.5, 101.4e: as the game begins

/// A game of these decks as it begins: `first` starting.
fn begun(reg: &Rc<CardRegistry>, decks: [Vec<(&str, u32)>; 2], first: PlayerId, seed: u64) -> Game {
    let decklists = decks.into_iter()
        .map(|d| Decklist { entries: d.into_iter().map(|(name, n)| (name.to_string(), n)).collect() }).collect();
    let mut state = engine::setup_game(&GameConfig { player_names: vec!["P0".into(), "P1".into()], decklists,
        starting_life: 20, starting_player: Some(first), rng_seed: Some(seed) }, reg);
    state.observe_every_submit = true;
    Game { state, reg: reg.clone() }
}

/// CR 103.5, 101.4e: "First, the starting player declares whether they will
/// take a mulligan. Then each other player in turn order does the same. Once
/// each player has made a declaration, all players who decided to take
/// mulligans do so at the same time. To take a mulligan, a player shuffles
/// the cards in their hand back into their library, draws a new hand of
/// cards equal to their starting hand size, then puts a number of those
/// cards equal to the number of times that player has taken a mulligan on
/// the bottom of their library in any order. Once a player chooses not to
/// take a mulligan [...] that player may not take any further mulligans.
/// This process is then repeated until no player takes a mulligan. A player
/// can take mulligans until their opening hand would be zero cards". And
/// "the starting player is considered the active player": of two who put
/// cards on the bottom, they are asked first.
#[test]
fn every_way_two_players_take_mulligans_is_declared_in_turn_order_and_done_together() {
    let reg = cards();
    every("either player starting, and each of the two taking none to seven mulligans, at each of three seeds", |e| {
        let first = e.one(&[P0, P1]);
        let takes = [e.of(8), e.of(8)];
        let order = [first, other(first)];
        let deck = vec![("Forest", 14), ("Grizzly Bears", 13), ("Divination", 13)];
        let mut g = begun(&reg, [deck.clone(), deck], first, e.of(3) as u64);
        let (mut taken, mut kept) = ([0, 0], [false, false]);
        let held = |g: &Game| [P0, P1].map(|p| (g.cards_in(Zone::Hand, p), g.state.get_player(p).library_order.clone()));
        let every_card = held(&g).map(|(hand, library)| { let mut all = [hand, library].concat(); all.sort(); all });
        while kept != [true, true] {
            let before = held(&g);
            let mut mulling = vec![];
            for p in order {
                if kept[at(p)] { continue; }
                // A hand of no cards is kept unasked.
                if taken[at(p)] == 7 { kept[at(p)] = true; continue; }
                assert!(matches!(g.state.awaiting_action, Some(AwaitingAction::MulliganDecision { player }) if player == p),
                    "p{} is to declare, and {:?}", p.0, g.state.awaiting_action);
                assert_eq!(held(&g), before, "nobody has done what they declared");
                let mulls = taken[at(p)] < takes[at(p)];
                if mulls { taken[at(p)] += 1; mulling.push(p); } else { kept[at(p)] = true; }
                g.act(p, if mulls { &Action::MulliganMull } else { &Action::MulliganKeep });
            }
            if mulling.is_empty() { break; }
            // All of them have shuffled and drawn before one puts a card back.
            let drawn = held(&g);
            for p in [P0, P1] {
                let ((hand, library), i) = (&drawn[at(p)], at(p));
                if !mulling.contains(&p) { assert_eq!(drawn[i], before[i], "p{} took none", p.0); continue; }
                assert_eq!(hand.len(), 7, "a new hand of seven");
                let mut all = [hand.clone(), library.clone()].concat();
                all.sort();
                assert_eq!(all, every_card[i], "of their own deck");
                assert!(library[..] != before[i].1[7.min(before[i].1.len())..], "and the library was shuffled");
            }
            for p in mulling {
                let n = taken[at(p)];
                assert!(matches!(g.state.awaiting_action, Some(AwaitingAction::BottomAfterMulligan { player, count })
                    if (player, count) == (p, n)), "p{} puts {n} back, and {:?}", p.0, g.state.awaiting_action);
                let (hand, library) = held(&g)[at(p)].clone();
                let back: Vec<ObjectId> = hand.iter().rev().take(n).copied().collect();
                let theirs = held(&g)[at(other(p))].clone();
                g.act(p, &Action::BottomCards { cards: back.clone() });
                let now = held(&g);
                assert_eq!(now[at(p)], (hand[..7 - n].to_vec(), [library, back].concat()), "{n} cards on the bottom as named");
                assert_eq!(now[at(other(p))], theirs);
            }
        }
        assert_eq!(taken, takes);
        for p in [P0, P1] { assert_eq!(g.cards_in(Zone::Hand, p).len(), 7 - takes[at(p)], "their opening hand"); }
        assert_eq!((g.state.active_player, g.state.turn_number, g.state.step, g.holder()), (first, 1, Step::Upkeep, first),
            "and the first turn is the starting player's");
    });
}

/// CR 104.4a: "If all the players remaining in a game lose simultaneously, the
/// game is a draw." It is the one way two players of the pool's cards alone
/// lose at once: decks of fewer cards than an opening hand has. No format
/// allows one (100.2a, 100.2b); the engine plays it. Each player "draws a
/// number of cards equal to their starting hand size" (103.5), and those who
/// are "required to draw more cards than are left in their library [...] draw
/// the remaining cards and then lose the game the next time a player would
/// receive priority" (104.3c): not before the mulligans are declared, and
/// before anything of the first turn is asked. One alone leaves the other the
/// winner (104.2a).
#[test]
fn every_two_decks_that_do_not_fill_an_opening_hand_are_a_draw_and_one_alone_loses() {
    let reg = cards();
    every("a deck of none to nine cards for each player, either starting, each of the two taking a mulligan or none", |e| {
        let first = e.one(&[P0, P1]);
        let size = [e.of(10), e.of(10)];
        let takes = [e.yes(), e.yes()];
        let deck = |n: usize| if n == 0 { vec![] } else { vec![("Forest", u32::try_from(n).unwrap())] };
        let mut g = begun(&reg, [deck(size[0]), deck(size[1])], first, 1);
        for p in [first, other(first)] {
            assert_eq!((g.state.result.is_some(), g.cards_in(Zone::Hand, p).len()), (false, size[at(p)].min(7)), "{size:?}: all there are are drawn");
            g.act(p, if takes[at(p)] { &Action::MulliganMull } else { &Action::MulliganKeep });
        }
        while let Some(ask) = g.state.awaiting_action.clone() {
            match ask {
                AwaitingAction::BottomAfterMulligan { player, count } => {
                    // Of a hand of none, none (101.3).
                    let back = g.cards_in(Zone::Hand, player).into_iter().take(count).collect();
                    g.act(player, &Action::BottomCards { cards: back });
                }
                AwaitingAction::MulliganDecision { player } => g.act(player, &Action::MulliganKeep),
                other => panic!("{other:?}\n{}", g.log()),
            }
        }
        let want = match size.map(|n| n < 7) {
            [true, true] => Some(GameResult::Draw),
            [true, false] => Some(GameResult::Winner(P1)),
            [false, true] => Some(GameResult::Winner(P0)),
            [false, false] => None,
        };
        assert_eq!(format!("{:?}", g.state.result), format!("{want:?}"), "decks of {size:?}\n{}", g.log());
        let mut asked = vec![];
        engine::resume_game_loop(&mut g.state, &reg, |_, p, _| { asked.push(p); Action::AbandonGame });
        assert_eq!(asked, if want.is_none() { vec![first] } else { vec![] }, "a game that is over asks nobody anything");
    });
}

// ----------- 102.1, 110.5c: whose turn it is, and what a permanent stays as

/// The steps in which a player always receives priority, in the order of a turn.
const STEPS: [Step; 10] = [Step::Upkeep, Step::Draw, Step::PrecombatMain, Step::BeginCombat, Step::DeclareAttackers,
    Step::DeclareBlockers, Step::CombatDamage, Step::EndCombat, Step::PostcombatMain, Step::EndStep];

/// CR 102.1: "The active player is the player whose turn it is. The other
/// players are nonactive players." In each of their turns it is the active
/// player who untaps, draws, has priority first in each step and declares
/// the attack, and the other who declares the blocks. CR 110.5c: "A
/// permanent retains its status until a spell, ability, or turn-based
/// action changes it, even if that status is not relevant to it": what is
/// tapped is so until its controller's next untap step (502.3), and what is
/// not is not, an enchantment or a planeswalker too; and a creature that
/// attacks is tapped by that (508.1f), one that blocks by nothing.
#[test]
fn every_turn_is_its_active_player_s_and_every_permanent_stays_as_it_is_until_they_untap() {
    let reg = cards();
    every("an artifact, a creature, their own or taken from the other, an enchantment, a land or a planeswalker of each player's, each \
           of the two tapped or untapped in each step in which a player has priority of either player's turn, two whole turns played on; and in the second, the \
           active player's Fortress Crab attacks and is blocked, or not", |e| {
        let active = e.one(&[P0, P1]);
        let step = e.one(&STEPS);
        let card = e.one(&["Cobbled Wings", "Grizzly Bears", "Intangible Virtue", "Forest", "Garruk Relentless"]);
        let tapped = [e.yes(), e.yes()];
        let fights = e.yes();
        let mut g = Game::new(&reg, Step::Upkeep, active);
        let taken = card == "Grizzly Bears" && e.yes();
        let there = [P0, P1].map(|p| g.put(card, if taken { other(p) } else { p }));
        if taken {
            // By an Olivia Voldaren of each, some turns ago.
            for p in [P0, P1] {
                let olivia = g.put("Olivia Voldaren", p);
                g.state.gain_control_while_source_controlled(there[at(p)], olivia, &reg);
            }
        }
        let crabs = [P0, P1].map(|p| g.put("Fortress Crab", p));
        for p in [P0, P1] { g.library("Forest", p, 6); }
        g.start();
        // Every step is reached: a Crab attacks and is not blocked.
        while !g.is_at(step) {
            if matches!(g.state.awaiting_action, Some(AwaitingAction::DeclareAttackers)) { g.attack(&[crabs[at(active)]]); } else { g.do_nothing(); }
        }
        for p in [P0, P1] { g.state.get_object_mut(there[at(p)]).unwrap().tapped = tapped[at(p)]; }
        let mut is_tapped = tapped;
        // The Crab that has attacked is tapped (508.1f), the other is not.
        let mut crab_tapped = [P0, P1].map(|p| p == active && STEPS.iter().position(|&s| s == step) >= Some(4));
        let mut hands = [P0, P1].map(|p| g.cards_in(Zone::Hand, p).len());
        let (mut turn, mut now, begun) = (g.state.turn_number, step, g.state.turn_number);
        loop {
            // Whose turn it is now, by the count of them.
            let whose = if (g.state.turn_number - begun) % 2 == 0 { active } else { other(active) };
            assert_eq!(g.state.active_player, whose);
            let new_turn = g.state.turn_number != turn;
            if new_turn { is_tapped[at(whose)] = false; crab_tapped[at(whose)] = false; }
            if g.state.turn_number == begun + 2 && g.state.step == Step::Draw { return; }
            let new_step = new_turn || g.state.step != now;
            if new_step && g.state.step == Step::Draw { hands[at(whose)] += 1; }
            (turn, now) = (g.state.turn_number, g.state.step);
            assert_eq!(there.map(|t| g.state.get_object(t).unwrap().controller), [P0, P1]);
            assert_eq!(there.map(|t| g.tapped(t)), is_tapped, "{card} in {now:?} of p{}\n{}", whose.0, g.log());
            assert_eq!(crabs.map(|c| g.tapped(c)), crab_tapped, "the Crabs in {now:?} of p{}\n{}", whose.0, g.log());
            assert_eq!([P0, P1].map(|p| g.cards_in(Zone::Hand, p).len()), hands, "only the active player draws, one card a turn");
            let asked = g.state.player_to_act().expect("someone is");
            let second = g.state.turn_number == begun + 1;
            match g.state.awaiting_action.clone() {
                Some(AwaitingAction::DeclareAttackers) => {
                    assert_eq!(asked, whose, "the active player attacks");
                    let crab = crabs[at(whose)];
                    crab_tapped[at(whose)] |= second && fights;
                    g.attack(if second && fights { std::slice::from_ref(&crab) } else { &[] });
                }
                Some(AwaitingAction::DeclareBlockers { .. }) => {
                    assert_eq!(asked, other(whose), "the other blocks");
                    let pair = (crabs[at(other(whose))], crabs[at(whose)]);
                    g.block(if g.tapped(pair.0) { &[] } else { std::slice::from_ref(&pair) });
                }
                Some(other) => panic!("{other:?}"),
                None => {
                    if new_step { assert_eq!(asked, whose, "the active player has priority first in {now:?}"); }
                    g.pass();
                }
            }
        }
    });
}

// ------------------------- 116.1, 116.2a, 116.3, 117.1: whose move it is

/// CR 117.1: "The player with priority may cast spells, activate abilities,
/// and take special actions." CR 116.2a: "To play a land, a player puts that
/// land onto the battlefield from the zone it was in (usually that player's
/// hand). By default, a player can take this action only once during each of
/// their turns. A player can take this action any time they have priority
/// and the stack is empty during a main phase of their turn." CR 116.1: it
/// is a special action, which does not use the stack, and 116.3: "that
/// player receives priority afterward". Each player has a land card in each
/// zone a land card can be in: only the one in hand can be played, nothing
/// of the pool letting a player play one from elsewhere or twice.
#[test]
fn every_moment_of_a_turn_offers_what_its_player_may_do_and_a_land_in_theirs() {
    let reg = cards();
    every("each step in which a player has priority of either player's turn, at either player's priority, the stack empty or with a \
           spell or an activated ability of either player's on it, no land played yet that turn or one; each player with an instant \
           card, a sorcery card, an artifact with an ability, a planeswalker, and a land card in their hand, their graveyard and \
           exile and on top of their library", |e| {
        let (active, holder) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
        let at_step = e.of(STEPS.len());
        let step = STEPS[at_step];
        let stack = e.one(&[None, Some((P0, true)), Some((P1, true)), Some((P0, false)), Some((P1, false))]);
        let played = at_step >= 2 && e.yes();

        let mut g = Game::new(&reg, Step::Upkeep, active);
        let attacker = g.put("Grizzly Bears", active);
        let [mut instants, mut sorceries, mut bells, mut walkers, mut lands] = [[ObjectId(0); 2]; 5];
        let mut elsewhere = vec![];
        for p in [P0, P1] {
            let i = at(p);
            instants[i] = g.hand("Lightning Bolt", p);
            sorceries[i] = g.hand("Divination", p);
            bells[i] = g.put("Ghoulcaller's Bell", p);
            walkers[i] = g.put("Garruk Relentless", p);
            lands[i] = g.hand("Forest", p);
            // Each of a name of its own: two of a name in a hand are offered
            // as one play, which would hide another of that name elsewhere.
            elsewhere.push(g.graveyard("Plains", p));
            elsewhere.push(g.exiled("Mountain", p));
            g.library("Swamp", p, 1); // the turn's draw
            elsewhere.extend(g.library("Shimmering Grotto", p, 4));
        }
        let extra = [P0, P1].map(|p| (g.hand("Lightning Bolt", p), g.put("Traveler's Amulet", p)));
        let first_land = g.hand("Island", active);
        g.start();
        // Mana for everything, out of the pools as it is asked for.
        let fund = |g: &mut Game| for p in [P0, P1] { g.mana(p, &[(ManaType::Blue, 3), (ManaType::Red, 3)]); };
        let mut drawn = false;
        while !g.is_at(step) {
            if g.is_at(Step::PrecombatMain) && played && !drawn { g.act(active, &Action::PlayLand { object_id: first_land }); drawn = true; }
            if matches!(g.state.awaiting_action, Some(AwaitingAction::DeclareAttackers)) { g.attack(&[attacker]); } else { g.do_nothing(); }
        }
        if g.is_at(Step::PrecombatMain) && played && !drawn { g.act(active, &Action::PlayLand { object_id: first_land }); }
        g.empty_pools();
        fund(&mut g);
        match stack {
            Some((p, true)) => g.cast(p, extra[at(p)].0, &[Target::Player(other(p))]),
            Some((p, false)) => g.activate(p, extra[at(p)].1, 0, &[]),
            None => {}
        }
        g.give_priority(holder);

        let as_sorcery = holder == active && stack.is_none() && matches!(step, Step::PrecombatMain | Step::PostcombatMain);
        let mut asked = vec![];
        let mut rows = vec![];
        engine::resume_game_loop(&mut g.state, &reg, |_, p, legal| {
            asked.push(p);
            rows = legal.actions.clone();
            Action::AbandonGame
        });
        assert_eq!(asked, [holder], "the player with priority is asked, and no other");
        for p in [P0, P1] {
            let i = at(p);
            let mine = p == holder;
            let offered = |id: ObjectId| rows.iter().any(|a| matches!(a, Action::CastSpell { object_id, .. } | Action::ActivateAbility { object_id, .. }
                | Action::ActivateLoyaltyAbility { object_id, .. } | Action::PlayLand { object_id } if *object_id == id));
            assert_eq!(offered(instants[i]), mine, "p{}'s instant, p{} having priority", p.0, holder.0);
            assert_eq!(offered(bells[i]), mine, "p{}'s artifact", p.0);
            assert_eq!(offered(sorceries[i]), mine && as_sorcery, "p{}'s sorcery", p.0);
            assert_eq!(offered(walkers[i]), mine && as_sorcery, "p{}'s planeswalker", p.0);
            assert_eq!(offered(lands[i]), mine && as_sorcery && !played, "p{}'s land, {step:?} of p{}, played {played}, {stack:?}", p.0, active.0);
        }
        // Those in other zones never.
        assert!(elsewhere.iter().all(|&c| g.zone(c) != Some(Zone::Hand)), "none of them has been drawn");
        assert!(!rows.iter().any(|a| matches!(a, Action::PlayLand { object_id } if elsewhere.contains(object_id))));

        let land = lands[at(holder)];
        let before = g.table();
        if !(as_sorcery && !played) {
            // Sent all the same, it is not played, and the same is asked again.
            let tried = g.tries(holder, &Action::PlayLand { object_id: land });
            assert_eq!(tried, Some(holder), "the same player is asked again");
            g.table().is(&before, &g, "a land that may not be played");
            return;
        }
        let mut want = before;
        g.act(holder, &Action::PlayLand { object_id: land });
        want.moved(land, Zone::Battlefield, holder);
        g.table().is(&want, &g, "a land played");
        assert_eq!((g.state.stack.len(), g.holder()), (0, holder), "it does not use the stack, and they have priority after it");
        assert!(!g.offers_a_land(), "one a turn");
        // The next turn is the other player's, and they may play theirs; the
        // one after is this player's, who may again.
        for whose in [other(holder), holder] {
            g.next_main();
            assert_eq!((g.state.active_player, g.holder()), (whose, whose));
            assert!(g.offers_a_land(), "one during each of their turns");
            let next = g.legal().actions.into_iter().find(|a| matches!(a, Action::PlayLand { .. })).unwrap();
            g.act(whose, &next);
            assert!(!g.offers_a_land());
        }
    });
}

// --------------------------------- 106.1, 106.2, 107.4: mana and its symbols

const KINDS: [ManaType; 6] =
    [ManaType::White, ManaType::Blue, ManaType::Black, ManaType::Red, ManaType::Green, ManaType::Colorless];

/// What the symbols of a mana cost ask for: this much of each color, this
/// much generic mana, and an {X} or none.
#[derive(Clone, Debug, PartialEq)]
struct Cost { colored: Vec<(ManaType, u32)>, generic: u32, x: bool }

impl Cost {
    /// Read from its symbols as they are printed. "The mana symbols are {W},
    /// {U}, {B}, {R}, {G}, and {C}; the numerical symbols {0}, {1}, {2}, {3},
    /// {4}, and so on; the variable symbol {X}" and others the pool has none
    /// of (CR 107.4).
    fn read(symbols: &str) -> Self {
        let mut cost = Cost { colored: vec![], generic: 0, x: false };
        for symbol in symbols.split(['{', '}']).filter(|s| !s.is_empty()) {
            let color = match symbol {
                "W" => ManaType::White, "U" => ManaType::Blue, "B" => ManaType::Black, "R" => ManaType::Red, "G" => ManaType::Green,
                "X" => { cost.x = true; continue; }
                n => { cost.generic += n.parse::<u32>().unwrap_or_else(|_| panic!("a symbol of none of these kinds: {symbols}")); continue; }
            };
            match cost.colored.iter_mut().find(|(k, _)| *k == color) { Some((_, n)) => *n += 1, None => cost.colored.push((color, 1)) }
        }
        cost
    }
    /// The mana it takes, the generic part of it (one more for an {X} of one) of one kind.
    fn paid_with(&self, kind: ManaType, x: u32) -> Vec<(ManaType, u32)> {
        let mut mana = self.colored.clone();
        mana.push((kind, self.generic + x));
        mana.retain(|&(_, n)| n > 0);
        mana
    }
    /// Each pool a player might try to pay it with that says something of a
    /// symbol of it: what it is, the pool, the X chosen, whether it pays, and
    /// how much is left over.
    fn pools(&self) -> Vec<(String, Vec<(ManaType, u32)>, u32, bool, u32)> {
        let mut all = vec![];
        for x in if self.x { 1..=2 } else { 0..=0 } {
            if self.generic + x == 0 { continue; }
            for kind in KINDS { all.push((format!("the generic mana paid with {kind:?}"), self.paid_with(kind, x), x, true, 0)); }
        }
        let bare = self.paid_with(ManaType::Colorless, 0);
        if self.x || self.generic == 0 { all.push(("no more than its other symbols".into(), bare.clone(), 0, true, 0)); }
        for &(color, _) in &self.colored {
            for kind in KINDS.into_iter().filter(|&k| k != color) {
                let mut pool = bare.clone();
                for (k, n) in &mut pool { if *k == color { *n -= 1; } }
                pool.push((kind, 1));
                all.push((format!("one {kind:?} for one {color:?}"), pool, 0, false, 0));
            }
        }
        for i in 0..bare.len() {
            let mut pool = bare.clone();
            pool[i].1 -= 1;
            all.push((format!("one {:?} too few", pool[i].0), pool, 0, false, 0));
        }
        if !self.x {
            for kind in KINDS {
                let mut pool = bare.clone();
                pool.push((kind, 1));
                all.push((format!("one {kind:?} more"), pool, 0, true, 1));
            }
        }
        all
    }
}

impl Game {
    fn pool(&self, who: PlayerId) -> Vec<(ManaType, u32)> {
        KINDS.into_iter().map(|k| (k, self.state.get_player(who).mana_pool.get(k))).filter(|&(_, n)| n > 0).collect()
    }
    /// Two of each kind for `who`, whose mana pays for nothing of the other's.
    fn beside_a_full_pool_of(&mut self, who: PlayerId) { self.mana(who, &KINDS.map(|k| (k, 2))); }
    fn keeps_a_full_pool(&self, who: PlayerId) { assert_eq!(self.pool(who), KINDS.map(|k| (k, 2)), "it is the other player's\n{}", self.log()); }
    fn pooled(&self, who: PlayerId) -> u32 { self.pool(who).iter().map(|&(_, n)| n).sum() }
}

/// CR 106.1: "Players spend mana to pay costs, usually when casting spells
/// and activating abilities." CR 106.2, 107.4: "Mana is represented by mana
/// symbols", which "also represent mana costs". CR 107.4a: "Colored mana in
/// costs can be paid only with the appropriate color of mana." CR 107.4b:
/// "Generic mana in costs can be paid with any type of mana." Each card is
/// cast for exactly the mana its symbols ask for, whatever kind pays the
/// generic part, and for nothing else: not with one colored mana of another
/// kind, not with one mana too few; and what is left over stays. The other
/// player has two mana of each kind all the while, which pays nothing here.
#[test]
fn every_symbol_of_every_mana_cost_is_paid_with_the_mana_it_asks_for() {
    let reg = cards();
    let printed = oracle();
    // Blasphemous Act costs less for each creature there is, and has a range
    // of its own (`rules_in_force_3.rs`); a land has no mana cost.
    let costs: Vec<(String, Cost)> = pool(&reg, |d| d.cost.is_some() && d.name != "Blasphemous Act").into_iter()
        .map(|d| (d.name.clone(), Cost::read(&printed[&d.name].0))).collect();
    println!("{} cards with a mana cost", costs.len());
    assert!(costs.len() > 230);
    let at_hand = std::cell::RefCell::new(None::<(PlayerId, String, Game, ObjectId)>);
    every(&format!("each of the {} cards of the pool with a mana cost, but Blasphemous Act, cast by either player with a pool of just \
        the mana its symbols ask for, the generic part of each of the six kinds; with one mana of each color of it replaced by each \
        other kind; with one mana of each kind too few; and with one of each kind more; an X of none to two; and the other player with \
        two mana of each kind", costs.len()), |e| {
        let (who, (name, cost)) = (e.one(&[P0, P1]), e.one(&costs));
        let (what, mana, x, pays, left) = e.one(&cost.pools());
        let mut cached = at_hand.borrow_mut();
        if !cached.as_ref().is_some_and(|(p, n, ..)| *p == who && *n == name) {
            let mut g = Game::where_all_can_be_paid(&reg, who);
            let spell = g.hand(&name, who);
            g.start();
            g.to_attack_for(&name, who);
            // "Counter target spell" takes one.
            if printed[&name].1.contains("ounter target spell") { g.cast_new(who, "Lightning Bolt", &[Target::Player(other(who))]); }
            g.beside_a_full_pool_of(other(who));
            *cached = Some((who, name.clone(), g, spell));
        }
        let (_, _, before, spell) = cached.as_ref().unwrap();
        let (mut g, spell) = (before.clone(), *spell);
        assert_eq!(g.pooled(who), 0);
        assert!(g.casts(who, spell).is_empty() || cost.colored.is_empty() && cost.generic == 0, "{name} is not cast for nothing");
        g.mana(who, &mana);
        let casts = g.casts(who, spell);
        assert_eq!(!casts.is_empty(), pays, "{name}, {cost:?}: {what}, {mana:?}\n{}", g.log());
        if !pays { return; }
        let below = g.state.stack.len();
        g.act(who, &casts[0]);
        g.finish(x);
        assert!(g.state.stack.len() == below + 1 && g.zone(spell) == Some(Zone::Stack), "{name} is cast\n{}", g.log());
        assert_eq!(g.pooled(who), left, "{name}: {what}; {mana:?}, and {:?} is left", g.pool(who));
        g.keeps_a_full_pool(other(who));
    });
}

/// The same of the mana costs of activated abilities (CR 106.1, 107.4a-b):
/// every ability of a permanent card, or that an Equipment has of the word
/// equip, whose cost has mana in it, but Back from the Brink's, whose cost is
/// the mana cost of the card exiled for it.
#[test]
fn every_symbol_of_every_activation_cost_is_paid_with_the_mana_it_asks_for() {
    let reg = cards();
    let printed = oracle();
    let symbols = |cost: &ManaCost| cost.symbols.iter().map(|s| match s {
        ManaSymbol::Colored(c) => format!("{{{}}}", match c {
            Color::White => 'W', Color::Blue => 'U', Color::Black => 'B', Color::Red => 'R', Color::Green => 'G' }),
        ManaSymbol::Generic(n) => format!("{{{n}}}"),
        ManaSymbol::Colorless(_) => "{C}".into(),
        ManaSymbol::X => "{X}".into(),
    }).collect::<String>();
    let mut abilities: Vec<(String, usize, Cost)> = vec![];
    for data in pool(&reg, |d| ![CardType::Instant, CardType::Sorcery].iter().any(|t| d.card_types.contains(t))) {
        let mut g = Game::where_all_can_be_paid(&reg, P0);
        let it = g.put(&data.name, P0);
        for ability in reg.get(reg.get_id_by_name(&data.name).unwrap()).unwrap().activated_abilities(&g.state, it, &reg) {
            let cost = symbols(&ability.cost);
            if ability.cost.symbols.is_empty() || data.name == "Back from the Brink" { continue; }
            // Its symbols are printed in the text, before the colon or after "Equip".
            let text = &printed[&data.name].1;
            assert!(text.lines().any(|l| l.starts_with(&format!("Equip {cost}")) || l.split(": ").next().unwrap().contains(&cost)),
                "{}: {cost} in {text}", data.name);
            if !abilities.iter().any(|(n, i, _)| (n, *i) == (&data.name, ability.ability_index)) {
                abilities.push((data.name.clone(), ability.ability_index, Cost::read(&cost)));
            }
        }
    }
    println!("{} abilities: {:?}", abilities.len(), abilities.iter().map(|(n, ..)| n).collect::<Vec<_>>());
    assert!(abilities.len() > 35);
    let at_hand = std::cell::RefCell::new(None::<(PlayerId, String, Game, ObjectId)>);
    every(&format!("each of the {} activated abilities of the pool's permanent cards whose cost has mana in it, but Back from the \
        Brink's, activated by either player with a pool of just the mana its symbols ask for, the generic part of each of the six \
        kinds; with one mana of each color of it replaced by each other kind; with one mana of each kind too few; and with one of each \
        kind more; an X of none to two; and the other player with two mana of each kind", abilities.len()), |e| {
        let (who, (name, index, cost)) = (e.one(&[P0, P1]), e.one(&abilities));
        let (what, mana, x, pays, left) = e.one(&cost.pools());
        let mut cached = at_hand.borrow_mut();
        if !cached.as_ref().is_some_and(|(p, n, ..)| *p == who && *n == name) {
            let mut g = Game::where_all_can_be_paid(&reg, who);
            let it = g.put(&name, who);
            g.start();
            g.beside_a_full_pool_of(other(who));
            *cached = Some((who, name.clone(), g, it));
        }
        let (_, _, before, it) = cached.as_ref().unwrap();
        let (mut g, it) = (before.clone(), *it);
        assert!(g.activations(it, index).is_empty(), "{name}'s is not activated for nothing");
        g.mana(who, &mana);
        let ways = g.activations(it, index);
        assert_eq!(!ways.is_empty(), pays, "{name}, ability {index}, {cost:?}: {what}, {mana:?}\n{}", g.log());
        if !pays { return; }
        g.act(who, &ways[0]);
        g.finish(x);
        assert_eq!(g.state.stack.len(), 1, "{name}'s is activated\n{}", g.log());
        assert_eq!(g.pooled(who), left, "{name}: {what}; {mana:?}, and {:?} is left", g.pool(who));
        g.keeps_a_full_pool(other(who));
    });
}

// --------------------------- 106.4, 109.4a, 113.4: where mana goes, and stays

/// CR 106.4: "When an effect instructs a player to add mana, that mana goes
/// into a player's mana pool. From there, it can be used to pay costs
/// immediately, or it can stay in the player's mana pool as unspent mana.
/// Each player's mana pool empties at the end of each step and phase". CR
/// 113.4: "Some activated abilities [...] are mana abilities. Mana abilities
/// follow special rules: They don't use the stack". CR 109.4a: "The
/// controller of a mana ability is determined as though it were on the
/// stack": the player who activated it, whose pool the mana goes to, though
/// the permanent is another player's card. Every permanent card of the pool
/// with one, by what its text adds, and the one spell that adds mana,
/// Infernal Plunge.
#[test]
fn every_mana_made_goes_to_its_maker_s_pool_and_stays_there_until_it_is_spent_or_the_step_ends() {
    use ManaType::*;
    let reg = cards();
    let printed = oracle();
    let one = |k: ManaType| vec![(k, 1)];
    let sources: Vec<(&str, Vec<Vec<(ManaType, u32)>>)> = vec![
        ("Avacyn's Pilgrim", vec![one(White)]), ("Clifftop Retreat", vec![one(White), one(Red)]), ("Forest", vec![one(Green)]),
        ("Gavony Township", vec![one(Colorless)]), ("Ghost Quarter", vec![one(Colorless)]),
        ("Hinterland Harbor", vec![one(Blue), one(Green)]), ("Infernal Plunge", vec![vec![(Red, 3)]]), ("Island", vec![one(Blue)]), ("Isolated Chapel", vec![one(White), one(Black)]),
        ("Kessig Wolf Run", vec![one(Colorless)]), ("Moorland Haunt", vec![one(Colorless)]), ("Mountain", vec![one(Red)]),
        ("Nephalia Drownyard", vec![one(Colorless)]), ("Plains", vec![one(White)]),
        ("Shimmering Grotto", KINDS.into_iter().map(one).collect()), ("Sol Ring", vec![vec![(Colorless, 2)]]),
        ("Stensia Bloodhall", vec![one(Colorless)]), ("Sulfur Falls", vec![one(Blue), one(Red)]), ("Swamp", vec![one(Black)]),
        ("Woodland Cemetery", vec![one(Black), one(Green)])];
    // Those are the cards whose text adds mana, but Deranged Assistant, whose
    // ability is no mana ability (`rules_in_force_9.rs`).
    let mut adding: Vec<&String> = printed.iter().filter(|(n, (_, text))| reg.get_id_by_name(n).is_some() && text.contains("Add ")).map(|(n, _)| n).collect();
    adding.retain(|n| *n != "Deranged Assistant");
    assert_eq!(adding, sources.iter().map(|(n, _)| *n).collect::<Vec<_>>());
    let options: Vec<(&str, Vec<(ManaType, u32)>)> = sources.iter().flat_map(|(n, all)| all.iter().map(move |o| (*n, o.clone()))).collect();
    // The game as it comes to each step, played there once.
    let at_step = std::cell::RefCell::new(std::collections::HashMap::new());
    every("each option of each of the 19 permanent cards of the pool with a mana ability, under either player, the one creature among \
           them their own or taken from the other player, tapped for mana by them in each step in which a player has priority of either \
           player's turn, the stack empty or with a spell of either player's on it, and Infernal Plunge cast by either player in each of \
           their main phases; the mana spent at once, or once that spell has resolved, or left there as the step ends", |e| {
        let who = e.one(&[P0, P1]);
        let (name, made) = e.one(&options);
        let plunge = name == "Infernal Plunge";
        let active = if plunge { who } else { e.one(&[P0, P1]) };
        let step = if plunge { e.one(&[Step::PrecombatMain, Step::PostcombatMain]) } else { e.one(&STEPS) };
        let spell = if plunge { None } else { e.one(&[None, Some(P0), Some(P1)]) };
        let when = if spell.is_some() { e.one(&["at once", "later", "never"]) } else { e.one(&["at once", "never"]) };
        let mut there = at_step.borrow_mut();
        let (g, amulets, bolts) = there.entry((active, step)).or_insert_with(|| {
            let mut g = Game::new(&reg, Step::Upkeep, active);
            let bears = g.put("Grizzly Bears", active);
            let amulets = [P0, P1].map(|p| g.put("Traveler's Amulet", p));
            for p in [P0, P1] { g.library("Forest", p, 3); }
            let bolts = [P0, P1].map(|p| g.hand("Lightning Bolt", p));
            g.start();
            while !g.is_at(step) {
                if matches!(g.state.awaiting_action, Some(AwaitingAction::DeclareAttackers)) { g.attack(&[bears]); } else { g.do_nothing(); }
            }
            (g, amulets, bolts)
        });
        let (mut g, amulet, bolts) = (g.clone(), amulets[at(who)], *bolts);
        let taken = name == "Avacyn's Pilgrim" && e.yes();
        let source = if plunge { g.hand(name, who) } else { g.put(name, if taken { other(who) } else { who }) };
        if taken {
            // By an Olivia Voldaren, some turns ago.
            let olivia = g.put("Olivia Voldaren", who);
            g.state.gain_control_while_source_controlled(source, olivia, &reg);
            g.state.get_object_mut(source).unwrap().summoning_sick = false;
        }
        g.start();
        assert_eq!((g.owner(source), g.state.get_object(source).unwrap().controller), (if taken { other(who) } else { who }, who));
        if let Some(p) = spell { g.cast_paid(p, bolts[at(p)], &[Target::Player(other(p))]); }
        g.give_priority(who);
        let below = g.state.stack.len();
        if plunge {
            g.mana(who, &[(Red, 1)]);
            let cast = g.casts(who, source)[0].clone();
            g.act(who, &cast);
            assert!(g.pool(P0).is_empty() && g.pool(P1).is_empty(), "a spell adds its mana as it resolves");
            g.resolve_top();
        } else {
            // {1} for the Grotto's second ability.
            let costs = name == "Shimmering Grotto" && made != one(Colorless);
            if costs { g.mana(who, &one(Colorless)); }
            let mut ways: Vec<Game> = vec![];
            let legal = g.legal();
            for way in legal.actions.iter().chain(&legal.mana_ability_copies)
                .filter(|a| matches!(a, Action::ActivateManaAbility { object_id, .. } if *object_id == source))
            {
                let mut tapped = g.clone();
                tapped.act(who, way);
                if tapped.pool(who) == made { ways.push(tapped); }
            }
            assert_eq!(ways.len(), 1, "one way to have {made:?} of {name}");
            g = ways.remove(0);
            assert!(g.tapped(source));
        }
        assert_eq!((g.pool(who), g.pool(other(who))), (made.clone(), vec![]), "in the pool of the player who made it\n{}", g.log());
        assert_eq!((g.state.stack.len(), g.holder()), (below, who), "nothing is put on the stack, and they have priority still");

        let total: u32 = made.iter().map(|&(_, n)| n).sum();
        let search = |g: &mut Game| {
            let below = g.state.stack.len();
            g.activate(who, amulet, 0, &[]);
            assert_eq!((g.pooled(who), g.state.stack.len()), (total - 1, below + 1), "it pays {{1}}\n{}", g.log());
        };
        match when {
            "at once" => search(&mut g),
            "later" => {
                g.resolve_top();
                g.give_priority(who);
                assert_eq!((g.pool(who), g.state.step), (made, step), "it is there still");
                search(&mut g);
            }
            _ => {
                while g.state.step == step && g.state.awaiting_action.is_none() {
                    assert_eq!(g.pool(who), made, "it is there until the step ends");
                    g.pass();
                }
                assert_eq!((g.pooled(P0), g.pooled(P1)), (0, 0), "the pool has emptied\n{}", g.log());
            }
        }
    });
}

// ------------------ 115.3, 115.6: what may be named for "up to N" targets

/// The game but for its log and the count of what was sent to it.
fn whole(state: &GameState) -> String {
    let mut s = state.clone();
    s.game_log.clear();
    s.submit_seq = 0;
    s.forget_events();
    serde_json::to_string(&s).expect("a game is saved")
}

/// What was cast, its targets as it stands on the top of the stack.
fn top_targets(g: &Game) -> (ObjectId, Vec<Target>) {
    match g.state.stack.last() {
        Some(StackEntry::Spell(id)) => (*id, g.state.get_object(*id).unwrap().targets.clone()),
        other => panic!("not a spell: {other:?}\n{}", g.log()),
    }
}

/// CR 115.6: "A spell or ability that requires targets may allow zero targets
/// to be chosen." CR 115.3: "The same target can't be chosen multiple times
/// for any one instance of the word 'target' on a spell or ability." And CR
/// 601.2c, 601.2e: a target is one that the spell may have, and a spell
/// proposed with others is not cast, "the game returns to the moment before
/// the casting of that spell was proposed" (734.1: with nothing paid).
///
/// The four spells of the pool with an "up to" have every reply to the
/// question put to them: those it may take are the targets it is cast with,
/// after the player Memory's Journey names, in the order given, and it does
/// to them and to nothing else what it says; the rest cast nothing, and it
/// can be cast then as it could before.
#[test]
fn every_reply_to_an_up_to_slot_is_the_targets_it_is_cast_with_or_casts_nothing() {
    /// A spell that waits for its targets, and what the game was before.
    struct Question {
        of: (PlayerId, bool, &'static str, PlayerId),
        g: Game,
        uncast: String,
        spell: ObjectId,
        fixed: Vec<Target>,
        might: Vec<Target>,
        most: usize,
        creatures: [ObjectId; 3],
        hidden: ObjectId,
    }
    let reg = cards();
    let question = std::cell::RefCell::new(None::<Question>);
    every("each of Feeling of Dread, Nightbird's Clutches and Travel Preparations, cast by either player from hand or for its flashback \
           cost, and as the targets asked for every list of none to three of: a creature of theirs, two of the other player's, one of the \
           other player's with hexproof, a land and a player; and Memory's Journey, so cast at either player, and every list of none to \
           four of the four cards in that player's graveyard and one of the other's; each in every order and with the same one any number \
           of times", |e| {
        let who = e.one(&[P0, P1]);
        let foe = other(who);
        let flashback = e.yes();
        let name = e.one(&["Feeling of Dread", "Nightbird's Clutches", "Travel Preparations", "Memory's Journey"]);
        let journey = name == "Memory's Journey";
        let named = if journey { e.one(&[P0, P1]) } else { who };
        // The question as it is asked, once for all the replies to it.
        let mut asked_of = question.borrow_mut();
        if !asked_of.as_ref().is_some_and(|a| a.of == (who, flashback, name, named)) {
            let mut g = Game::new(&reg, Step::PrecombatMain, who);
            let creatures = [g.put("Grizzly Bears", who), g.put("Grizzly Bears", foe), g.put("Walking Corpse", foe)];
            let hidden = g.put("Invisible Stalker", foe);
            let land = g.put("Forest", who);
            let theirs = ["Forest", "Grizzly Bears", "Divination", "Cobbled Wings"].map(|n| g.graveyard(n, named));
            let not_theirs = g.graveyard("Swamp", other(named));
            for p in [P0, P1] { g.library("Island", p, 3); }
            let spell = if flashback { g.graveyard(name, who) } else { g.hand(name, who) };
            g.start();
            let (might, most): (Vec<Target>, usize) = if journey {
                (theirs.iter().chain([&not_theirs]).map(|&c| obj(c)).collect(), 3)
            } else {
                (creatures.iter().chain([&hidden, &land]).map(|&c| obj(c)).chain([Target::Player(foe)]).collect(), 2)
            };
            // What it costs, printed: exactly that is in the pool.
            let cost = match (name, flashback) {
                ("Feeling of Dread", false) => "{1}{W}", ("Feeling of Dread", _) => "{1}{U}",
                ("Nightbird's Clutches", false) => "{1}{R}", ("Nightbird's Clutches", _) => "{3}{R}",
                ("Travel Preparations", false) => "{1}{G}", ("Travel Preparations", _) => "{1}{W}",
                (_, false) => "{1}{U}", (_, true) => "{G}",
            };
            g.mana(who, &Cost::read(cost).paid_with(ManaType::Colorless, 0));
            let (uncast, mana) = (whole(&g.state), g.pooled(who));
            let fixed = if journey { vec![Target::Player(named)] } else { vec![] };
            g.cast(who, spell, &fixed);
            assert!(g.state.stack.is_empty() && g.pooled(who) == mana, "nothing is done until they are named");
            let (mut offered, min, max) = g.slot(who);
            let mut want = might[..if journey { 4 } else { 3 }].to_vec();
            for l in [&mut offered, &mut want] { l.sort_by_key(|t| format!("{t:?}")); }
            assert_eq!((offered, min, max), (want, 0, most), "{name}: what may be named, and how many");
            *asked_of = Some(Question { of: (who, flashback, name, named), g, uncast, spell, fixed, might, most, creatures, hidden });
        }
        let Question { g, uncast, spell, fixed, might, most, creatures, hidden, .. } = asked_of.as_ref().unwrap();
        let (mut g, spell, fixed, most, creatures, hidden) = (g.clone(), *spell, fixed.clone(), *most, *creatures, *hidden);
        let may = &might[..if journey { 4 } else { 3 }];

        let reply: Vec<Target> = (0..e.of(most + 2)).map(|_| e.one(might)).collect();
        let twice = (0..reply.len()).any(|i| reply[..i].contains(&reply[i]));
        let good = reply.len() <= most && !twice && reply.iter().all(|t| may.contains(t));
        let table = g.table();
        g = g.after_answering(who, ResolvedChoice::ChosenTargetSet(reply.clone()));
        if !good {
            assert_eq!(&whole(&g.state), uncast, "{name} at {reply:?}: nothing was cast\n{}", g.log());
            g.cast(who, spell, &fixed);
            g.pick(who, &[]);
            assert_eq!(top_targets(&g), (spell, fixed), "and it can be cast then");
            return;
        }
        assert_eq!(top_targets(&g), (spell, [fixed, reply.clone()].concat()), "{name} at {reply:?}\n{}", g.log());
        assert_eq!((g.state.stack.len(), g.pooled(who), g.holder()), (1, 0, who), "paid for, and they have priority");

        // It does to those what it says, and to no others.
        g.resolve_top();
        let chosen: Vec<ObjectId> = reply.iter().map(|t| match t { Target::Object(id) => *id, t => panic!("{t:?}") }).collect();
        let mut want = table;
        want.moved(spell, if flashback { Zone::Exile } else { Zone::Graveyard }, who);
        for &c in &chosen {
            match name {
                "Feeling of Dread" => want.at(c).tapped = true,
                "Travel Preparations" => { want.at(c).counters = vec![(CounterType::PlusOnePlusOne, 1)]; want.at(c).pt = Some((3, 3)); }
                "Memory's Journey" => want.moved(c, Zone::Library, named),
                _ => {}
            }
        }
        g.table().is(&want, &g, &format!("{name} at {reply:?}"));
        if name == "Nightbird's Clutches" {
            // "Up to two target creatures can't block this turn."
            g.attack(&[creatures[0]]);
            g.advance_to(Step::DeclareBlockers);
            let able: Vec<ObjectId> = creatures[1..].iter().copied().chain([hidden]).filter(|c| !chosen.contains(c)).collect();
            for c in [creatures[1], creatures[2], hidden] {
                let blocks = Action::DeclareBlockers { assignments: vec![(c, creatures[0])] };
                assert_eq!(g.legal().permits(&blocks), able.contains(&c), "{chosen:?} can't block, and {c:?}?");
            }
        }
    });
}

// ------------------------------------------------------- 115.4: any target

/// CR 115.4: "Some spells and abilities that refer to damage require 'any
/// target,' [...]. These targets may be creatures, players, planeswalkers, or
/// battles. Other game objects, such as noncreature artifacts or spells,
/// can't be chosen." Each source of the pool that says "any target" is
/// offered exactly those that its controller may target, and its damage is
/// dealt to the one named and to nothing else.
#[test]
fn every_any_target_is_a_creature_a_planeswalker_or_a_player_and_nothing_else() {
    /// Each card whose text says "any target", and the damage it deals here.
    const SAY_IT: [(&str, u32); 9] = [("Blazing Torch", 2), ("Brimstone Volley", 3), ("Burning Vengeance", 2), ("Devil's Play", 2),
        ("Geistflame", 1), ("Heretic's Punishment", 3), ("Lightning Bolt", 3), ("Pitchburn Devils", 3), ("Skirsdag Cultist", 2)];
    let reg = cards();
    let mut said: Vec<String> = oracle().into_iter()
        .filter(|(n, (_, text))| reg.get_id_by_name(n).is_some() && text.contains("any target")).map(|(n, _)| n).collect();
    said.sort();
    assert_eq!(said, SAY_IT.map(|(n, _)| n.to_string()));
    every("each of the nine cards of the pool that say \"any target\", either player's, with or without a creature and a planeswalker of \
           each player's, one with hexproof of each, an artifact creature, an artifact, an enchantment and a land of each, a creature \
           card in each graveyard and hand, and a spell and an ability of the other player's on the stack for what can be done \
           then; and each target it may have", |e| {
        let who = e.one(&[P0, P1]);
        let foe = other(who);
        let (name, damage) = e.one(&SAY_IT);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let mut may: Vec<Target> = vec![Target::Player(P0), Target::Player(P1)];
        let mut source = None;
        for p in [who, foe] {
            if e.yes() { may.push(obj(g.put("Fortress Crab", p))); }
            if e.yes() { may.push(obj(g.put("Liliana of the Veil", p))); }
            may.push(obj(g.put("Geistcatcher's Rig", p)));
            let hidden = g.put("Invisible Stalker", p);
            if p == who { may.push(obj(hidden)); }
            for other in ["Cobbled Wings", "Intangible Virtue", "Forest"] { g.put(other, p); }
            g.graveyard("Grizzly Bears", p);
            g.hand("Grizzly Bears", p);
        }
        // Three cards of mana value 3 to mill.
        let milled = if name == "Heretic's Punishment" { g.library("Village Cannibals", who, 3) } else { vec![] };
        for p in [P0, P1] { g.library("Swamp", p, 4); }
        let flash = (name == "Burning Vengeance").then(|| g.graveyard("Think Twice", who));
        let fodder = (name == "Skirsdag Cultist").then(|| g.put("Walking Corpse", who));
        let sorcery = name == "Devil's Play";
        let spell = matches!(name, "Brimstone Volley" | "Devil's Play" | "Geistflame" | "Lightning Bolt");
        let it = if spell { g.hand(name, who) } else { g.put(name, who) };
        // Brimstone Volley deals 5 if a creature has died this turn, and none has.
        if name == "Blazing Torch" {
            let bearer = g.put("Walking Corpse", who);
            g.state.get_object_mut(it).unwrap().attached_to = Some(bearer);
            source = Some(bearer);
        }
        if ["Pitchburn Devils", "Skirsdag Cultist"].contains(&name) { may.push(obj(it)); }
        if let Some(b) = source.or(fodder) { may.push(obj(b)); }
        let foes = [g.hand("Lightning Bolt", foe), g.put("Traveler's Amulet", foe)];
        g.start();
        if !sorcery {
            g.cast_paid(foe, foes[0], &[Target::Player(who)]);
            g.mana(foe, &[(ManaType::Colorless, 1)]);
            g.activate(foe, foes[1], 0, &[]);
            g.give_priority(who);
        }
        // To the moment at which it asks for its target, or offers itself at each.
        let mut offered: Vec<(Target, Option<Action>)> = vec![];
        let of = |a: &Action| match a {
            Action::CastSpell { targets, .. } | Action::ActivateAbility { targets, .. } => targets[0].clone(),
            a => panic!("{a:?}"),
        };
        match name {
            "Pitchburn Devils" => {
                // It dies: "any target" is asked for as its ability is put on the stack.
                g.cast_new(who, "Victim of Night", &[obj(it)]);
                g.resolve_top();
                may.retain(|t| *t != obj(it));
            }
            "Burning Vengeance" => g.cast_paid_for(who, flash.unwrap(), "{2}{U}"),
            _ => {
                g.mana(who, &[(ManaType::Red, 4)]);
                let from = source.unwrap_or(it);
                offered = g.legal().actions.into_iter()
                    .filter(|a| match a {
                        Action::CastSpell { object_id, .. } => *object_id == it,
                        Action::ActivateAbility { object_id, sacrifice, .. } => *object_id == from && (fodder.is_none() || *sacrifice == fodder),
                        _ => false,
                    })
                    .map(|a| (of(&a), Some(a))).collect();
            }
        }
        if offered.is_empty() { offered = g.options().into_iter().map(|t| (t, None)).collect(); }
        let sorted = |mut l: Vec<Target>| { l.sort_by_key(|t| format!("{t:?}")); l };
        assert_eq!(sorted(offered.iter().map(|(t, _)| t.clone()).collect()), sorted(may), "what {name} may have as its target\n{}", g.log());

        let (target, action) = e.one(&offered);
        match action {
            Some(action) => { g.act(who, &action); g.finish(2); }
            None => g.choose(target.clone()),
        }
        let below = g.state.stack.len();
        let mut want = g.table();
        g.resolve_top();
        assert_eq!(g.state.stack.len(), below - 1);
        for c in milled { want.moved(c, Zone::Graveyard, who); }
        if spell { want.moved(it, Zone::Graveyard, who); }
        match target {
            Target::Player(p) => want.life[at(p)] -= damage as i32,
            // Sacrificed to pay for it, or its bearer's Torch: the target is gone.
            Target::Object(id) if want.at(id).zone != Zone::Battlefield => {}
            Target::Object(id) if want.at(id).pt.is_none() => {
                // Liliana has three loyalty counters, and loses one for each damage.
                let left = 3 - damage;
                if left == 0 { want.moved(id, Zone::Graveyard, g.owner(id)); }
                else { want.at(id).counters = vec![(CounterType::Loyalty, left)]; }
            }
            Target::Object(id) => {
                let (_, toughness) = want.at(id).pt.unwrap();
                if toughness <= damage as i32 {
                    want.moved(id, Zone::Graveyard, g.owner(id));
                } else { want.at(id).damage = damage; }
            }
            t => panic!("{t:?}"),
        }
        g.table().is(&want, &g, &format!("{name} at {target:?}"));
    });
}

// ----------------------- 109.1, 109.2b, 113.1c, 113.9: spells and abilities

/// What was put on the stack: whose, and which kind of object.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Put { Spell, Activated, Triggered }

/// CR 109.2b: "If a spell or ability uses a description of an object that
/// includes the word 'spell,' it means a spell matching that description on
/// the stack." CR 109.1, 113.1c: an ability on the stack is an object too,
/// but, 113.9, "Activated and triggered abilities on the stack aren't spells,
/// and therefore can't be countered by anything that counters only spells."
/// Each of the pool's four counterspells may have each spell on the stack as
/// its target, and none of the abilities there, nor a card that is not on
/// the stack; that spell does nothing then, and all the rest does what it
/// says.
#[test]
fn every_counterspell_may_have_any_spell_on_the_stack_and_no_ability_and_counters_that_alone() {
    const COUNTERS: [&str; 4] = ["Counterspell", "Dissipate", "Frightful Delusion", "Lost in the Mist"];
    /// Spells and abilities on the stack, the bottom one first: whose each
    /// is, whether it is a spell, and the object it is or is of.
    struct Stacked {
        who: PlayerId,
        active: PlayerId,
        begins: bool,
        plan: Vec<(PlayerId, Put)>,
        g: Game,
        put: Vec<(PlayerId, Put, ObjectId)>,
        bears: ObjectId,
        counters: [ObjectId; 4],
        stack: Vec<(PlayerId, bool, ObjectId)>,
    }
    let reg = cards();
    let mut said: Vec<String> = oracle().into_iter()
        .filter(|(n, (_, text))| reg.get_id_by_name(n).is_some() && text.contains("Counter target spell")).map(|(n, _)| n).collect();
    said.sort();
    assert_eq!(said, COUNTERS);
    let stacked = std::cell::RefCell::new(None::<Stacked>);
    every("each of the pool's four counterspells, cast by either player in the upkeep of either's turn, over every one to three of: a \
           spell of either player's, an activated ability of either's, and a triggered ability of the player's whose turn it is, or that \
           a spell of either's has set off, in every order they can be put there; and each target it may have", |e| {
        let (who, active) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
        // Its controller's upkeep puts its ability on the stack first of all.
        let begins = e.yes();
        let ways = [(P0, Put::Spell), (P1, Put::Spell), (P0, Put::Activated), (P1, Put::Activated), (P0, Put::Triggered), (P1, Put::Triggered)];
        let n = if begins { e.of(3) } else { 1 + e.of(3) };
        let plan: Vec<(PlayerId, Put)> = (0..n).map(|_| e.one(&ways)).collect();
        // Those on the stack, once for all four counterspells.
        let mut over = stacked.borrow_mut();
        if !over.as_ref().is_some_and(|o| (o.who, o.active, o.begins, &o.plan) == (who, active, begins, &plan)) {
            let mut g = Game::new(&reg, Step::Untap, active);
            // As large as the creature cards of its controller's graveyard.
            if begins { g.put("Splinterfright", active); g.graveyard("Walking Corpse", active); }
            let mut put: Vec<(PlayerId, Put, ObjectId)> = vec![];
            for &(p, what) in &plan {
                let id = match what {
                    Put::Spell => g.hand("Lightning Bolt", p),
                    Put::Activated => g.put("Traveler's Amulet", p),
                    // "Whenever you cast an instant or sorcery spell": cast from
                    // the graveyard, Burning Vengeance's.
                    Put::Triggered => g.graveyard("Think Twice", p),
                };
                put.push((p, what, id));
            }
            for p in [P0, P1] {
                if plan.contains(&(p, Put::Triggered)) { g.put("Burning Vengeance", p); }
                g.library("Forest", p, 9);
                // Spells that are not on the stack, and a permanent.
                g.hand("Lightning Bolt", p);
                g.graveyard("Lightning Bolt", p);
                g.exiled("Lightning Bolt", p);
            }
            let bears = g.put("Grizzly Bears", other(who));
            let counters = COUNTERS.map(|n| g.hand(n, who));
            g.start();
            g.advance_to(Step::Upkeep);
            let mut stack: Vec<(PlayerId, bool, ObjectId)> = vec![];
            if begins { assert_eq!(g.state.stack.len(), 1); stack.push((active, false, ObjectId(0))); }
            for &(p, what, id) in &put {
                g.give_priority(p);
                match what {
                    Put::Spell => { g.cast_paid(p, id, &[Target::Player(other(p))]); stack.push((p, true, id)); }
                    Put::Activated => { g.mana(p, &[(ManaType::Colorless, 1)]); g.activate(p, id, 0, &[]); stack.push((p, false, id)); }
                    Put::Triggered => {
                        g.cast_paid_for(p, id, "{2}{U}");
                        g.choose(Target::Player(other(p)));
                        stack.extend([(p, true, id), (p, false, id)]);
                    }
                }
                assert_eq!(g.state.stack.len(), stack.len(), "{plan:?}\n{}", g.log());
            }
            g.give_priority(who);
            *over = Some(Stacked { who, active, begins, plan: plan.clone(), g, put, bears, counters, stack });
        }
        let Stacked { g, put, bears, counters, stack, .. } = over.as_ref().unwrap();
        let (mut g, bears, mut stack) = (g.clone(), *bears, stack.clone());
        let which = e.of(COUNTERS.len());
        let (name, counter) = (COUNTERS[which], counters[which]);
        let mist = name == "Lost in the Mist";
        add_mana_for(&mut g.state, &reg, name, who);
        let casts = g.casts(who, counter);
        // Lost in the Mist asks for its spell and then for a permanent as it is cast.
        let spell_of = |a: &Action| match a { Action::CastSpell { targets, .. } => targets[0].clone(), a => panic!("{a:?}") };
        let offered: Vec<Target> = if mist && !casts.is_empty() {
            g.act(who, &casts[0]);
            g.slot(who).0
        } else { casts.iter().map(spell_of).collect() };
        let sorted = |mut l: Vec<Target>| { l.sort_by_key(|t| format!("{t:?}")); l.dedup(); l };
        let spells: Vec<Target> = stack.iter().filter(|s| s.1).map(|s| obj(s.2)).collect();
        assert_eq!(sorted(offered), sorted(spells.clone()), "{name} over {stack:?}\n{}", g.log());
        if spells.is_empty() { return; }
        let target = e.one(&spells);
        if mist {
            g.pick(who, std::slice::from_ref(&target));
            g.pick(who, &[obj(bears)]);
        } else {
            let cast = casts.iter().find(|a| spell_of(a) == target).unwrap();
            g.act(who, cast);
        }
        assert_eq!(g.state.stack.len(), stack.len() + 1);
        let hands = [P0, P1].map(|p| g.cards_in(Zone::Hand, p).len());
        g.resolve_top();
        let (its, _, countered) = *stack.iter().find(|s| obj(s.2) == target).unwrap();
        if name == "Frightful Delusion" {
            // "Counter target spell unless its controller pays {1}": they
            // have no mana to, and discard a card.
            g.first_answers();
            assert_eq!(g.cards_in(Zone::Hand, its).len(), hands[at(its)] - 1);
        }
        let flashed = put.iter().any(|&(_, what, id)| id == countered && what == Put::Triggered);
        let gone = if name == "Dissipate" || flashed { Zone::Exile } else { Zone::Graveyard };
        assert_eq!(g.zone(countered), Some(gone), "{name} counters it\n{}", g.log());
        assert_eq!(g.zone(bears), Some(if mist { Zone::Hand } else { Zone::Battlefield }));
        stack.retain(|s| !(s.1 && s.2 == countered));
        assert_eq!(g.state.stack.len(), stack.len(), "and nothing else has left the stack");

        // All the rest resolves, whoever's it is: a Bolt for 3, a Think Twice
        // for a card, Burning Vengeance for 2, an Amulet for a basic land,
        // Splinterfright for two cards milled.
        let life = [g.life(P0), g.life(P1)];
        let held = [P0, P1].map(|p| (g.cards_in(Zone::Hand, p).len(), g.state.get_player(p).library_order.len()));
        while !g.state.stack.is_empty() {
            g.resolve_top();
            g.first_answers();
        }
        let (mut want_life, mut want) = (life, held);
        for &(p, is_spell, id) in &stack {
            if id == ObjectId(0) { want[at(p)].1 -= 2; continue; }
            let what = put.iter().find(|x| x.2 == id).unwrap().1;
            match (what, is_spell) {
                (Put::Spell, _) => want_life[at(other(p))] -= 3,
                (Put::Triggered, false) => want_life[at(other(p))] -= 2,
                _ => { want[at(p)].0 += 1; want[at(p)].1 -= 1; }
            }
        }
        assert_eq!([g.life(P0), g.life(P1)], want_life, "{stack:?}\n{}", g.log());
        assert_eq!([P0, P1].map(|p| (g.cards_in(Zone::Hand, p).len(), g.state.get_player(p).library_order.len())), want, "{stack:?}\n{}", g.log());
    });
}
