//! Games of the official rulings of the cards from Gutter Grime to the end of
//! the ledger of rulings (`scripts/kani/rulings.tsv`): each `every_` test
//! plays every combination of what its ruling speaks of through the engine's
//! own game loop (`common/every.rs` counts and prints them), every action
//! one the engine offers, and works out what must come of it from the
//! ruling's words, the cards' Oracle text and the Comprehensive Rules in
//! force. The whole table is compared, so that what a ruling says does not
//! happen is seen not to.

mod common;
#[path = "common/every.rs"]
mod every;

use common::*;
use every::every;
use mtg_engine::actions::{Action, ResolvedChoice, Target};
use mtg_engine::cards::{CardBehavior, CardData, CardRegistry, TriggerKind, TriggeredAbilityDef};
use mtg_engine::engine::{self, LegalActions};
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
    fn attach(&mut self, name: &str, who: PlayerId, to: ObjectId) -> ObjectId {
        let it = self.put(name, who);
        self.state.get_object_mut(it).unwrap().attached_to = Some(to);
        it
    }
    /// A double-faced permanent with its back face up.
    fn put_back_up(&mut self, front: &str, who: PlayerId) -> ObjectId {
        let it = self.put(front, who);
        mtg_engine::cards::helpers::apply_transform(&mut self.state, it, &self.reg.clone());
        it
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
    /// Resolve until the stack is empty, a question is asked or the game is over.
    fn resolve_all(&mut self) {
        while !self.over() && self.state.awaiting_action.is_none() && !self.state.stack.is_empty() {
            self.resolve_top();
        }
    }

    /// Every way in which `who`, who has priority, may cast `spell` now.
    fn casts(&self, who: PlayerId, spell: ObjectId) -> Vec<Action> {
        if self.holder() != who { return vec![]; }
        self.legal().actions.into_iter()
            .filter(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell)).collect()
    }
    fn may_cast(&self, who: PlayerId, spell: ObjectId) -> bool { !self.casts(who, spell).is_empty() }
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
    /// The same for a spell that asks for its targets as it is cast: each of
    /// `picks` answers one question.
    fn cast_asked(&mut self, who: PlayerId, spell: ObjectId, picks: &[Vec<Target>]) {
        self.cast_paid(who, spell, &[]);
        for pick in picks { self.pick(who, pick); }
        assert!(self.state.awaiting_action.is_none(), "it asks for more: {:?}", self.state.awaiting_action);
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
    /// The triggered abilities waiting to be put on the stack are, as they
    /// are offered, if their controller is asked for an order.
    fn order_triggers(&mut self) {
        while let Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseTriggerOrder { options, .. }, .. }) =
            self.state.awaiting_action.clone()
        {
            self.answer(ResolvedChoice::ChosenOrder((0..options.len()).collect()));
        }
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

    /// The sources of the triggered abilities on the stack, the top one last.
    fn triggers(&self) -> Vec<ObjectId> {
        self.state.stack.iter().filter_map(|e| match e { StackEntry::Trigger(t) => Some(t.source_object()), _ => None }).collect()
    }
    fn zone(&self, id: ObjectId) -> Option<Zone> { self.state.get_object(id).map(|o| o.zone) }
    fn controller(&self, id: ObjectId) -> PlayerId { self.state.get_object(id).expect("it is there").controller }
    fn life(&self, who: PlayerId) -> i32 { self.state.get_player(who).life }
    fn pt(&self, id: ObjectId) -> (i32, i32) {
        (self.state.effective_power(id, &self.reg).unwrap(), self.state.effective_toughness(id, &self.reg).unwrap())
    }
    fn counters(&self, id: ObjectId, kind: CounterType) -> u32 { counters_of(&self.state, id, kind) }
    fn has(&self, id: ObjectId, k: Keyword) -> bool { self.state.has_keyword(id, k, &self.reg) }
    fn on_battlefield(&self, id: ObjectId) -> bool { self.zone(id) == Some(Zone::Battlefield) }
    fn tokens(&self, who: PlayerId) -> Vec<ObjectId> {
        self.state.objects_in_id_order().iter()
            .filter(|o| o.zone == Zone::Battlefield && o.controller == who && o.is_token).map(|o| o.id).collect()
    }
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

/// Every way to take `n` of these.
fn sets(of: &[ObjectId], n: usize) -> Vec<Vec<ObjectId>> {
    if n == 0 { return vec![vec![]]; }
    if of.len() < n { return vec![]; }
    let mut with: Vec<Vec<ObjectId>> = sets(&of[1..], n - 1).into_iter()
        .map(|mut s| { s.insert(0, of[0]); s }).collect();
    with.extend(sets(&of[1..], n));
    with
}

/// The printed front of each card of the pool that `keep` accepts, by name
/// (`card_characteristics.rs` holds every one to its Oracle record).
fn pool(reg: &CardRegistry, keep: impl Fn(&CardData) -> bool) -> Vec<CardData> {
    let mut all: Vec<CardData> = reg.all_names().iter()
        .filter_map(|n| reg.card_data(reg.get_id_by_name(n)?)).filter(|d| keep(d)).collect();
    all.sort_by(|a, b| a.name.cmp(&b.name));
    all
}

// ------------------------------------------------------------ Gutter Grime

/// Gutter Grime, 2011-09-22: "The power and toughness of the Ooze tokens will
/// constantly update as Gutter Grime accumulates slime counters." And: "If you
/// control more than one Gutter Grime, each Ooze token remembers which one
/// created it. The power and toughness of that Ooze will be equal to the
/// number of slime counters on that Gutter Grime only."
#[test]
fn every_ooze_is_as_large_as_the_slime_on_the_grime_that_made_it() {
    let reg = cards();
    every("Gutter Grime of either player, none to three nontoken creatures of theirs dying one at a time beside it alone, then \
           none to three beside a second one of theirs come since; every Ooze looked at after each ability", |e| {
        let who = e.one(&[P0, P1]);
        let (before, after) = (e.of(4), e.of(4));
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let first = g.put("Gutter Grime", who);
        let bears: Vec<ObjectId> = (0..before + after).map(|_| g.put("Grizzly Bears", who)).collect();
        g.start();
        let mut slime: BTreeMap<ObjectId, i32> = [(first, 0)].into();
        let mut maker: BTreeMap<ObjectId, ObjectId> = BTreeMap::new();
        for (n, &bear) in bears.iter().enumerate() {
            if n == before {
                let second = g.cast_new(who, "Gutter Grime", &[]);
                g.resolve_all();
                slime.insert(second, 0);
            }
            g.cast_new(other(who), "Doom Blade", &[obj(bear)]);
            g.resolve_top();
            g.order_triggers();
            let mut waiting = g.triggers();
            assert_eq!(waiting.len(), slime.len(), "each Grime sees it die once\n{}", g.log());
            while let Some(grime) = waiting.pop() {
                g.resolve_top();
                *slime.get_mut(&grime).unwrap() += 1;
                let new: Vec<ObjectId> = g.tokens(who).into_iter().filter(|t| !maker.contains_key(t)).collect();
                assert_eq!(new.len(), 1, "{}", g.log());
                maker.insert(new[0], grime);
                for (&grime, &n) in &slime { assert_eq!(g.counters(grime, CounterType::Slime), n as u32); }
                for (&ooze, grime) in &maker {
                    assert_eq!(g.pt(ooze), (slime[grime], slime[grime]), "an Ooze of {grime:?}, {slime:?}\n{}", g.log());
                }
            }
        }
        assert_eq!(maker.len(), before + 2 * after);
        assert!(g.tokens(other(who)).is_empty());
    });
}

/// Gutter Grime, 2011-09-22: "If Gutter Grime leaves the battlefield, the
/// power and toughness of each Ooze token it created will become 0. Unless
/// another effect is raising its toughness above 0, each of these Ooze tokens
/// will be put into its owner's graveyard the next time state-based actions
/// are checked."
#[test]
fn every_ooze_of_a_grime_that_leaves_is_a_0_0_and_dies_unless_something_raises_it() {
    let reg = cards();
    every("Gutter Grime of either player with one to three Oozes, beside a second one with an Ooze of its own; the first \
           destroyed, exiled or returned to its owner's hand; its Oozes raised by nothing, by Glorious Anthem, one of them by \
           Holy Strength, by a +1/+1 counter, or until end of turn by Giant Growth", |e| {
        let who = e.one(&[P0, P1]);
        let deaths = e.of(3) + 1;
        let way = e.one(&["destroyed", "exiled", "returned"]);
        let raise = e.one(&["nothing", "Glorious Anthem", "Holy Strength", "Travel Preparations", "Giant Growth"]);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let grime = g.put("Gutter Grime", who);
        for _ in 0..deaths + 1 { g.put("Grizzly Bears", who); }
        let fox = g.put("Silverchase Fox", other(who));
        g.start();
        let bears: Vec<ObjectId> = g.cards_in(Zone::Battlefield, who).into_iter().filter(|&id| id != grime).collect();
        for &bear in &bears[..deaths] {
            g.cast_new(other(who), "Doom Blade", &[obj(bear)]);
            g.resolve_all();
        }
        let oozes = g.tokens(who);
        // The second one comes, and its Ooze: the first one has put another
        // counter on itself and made another Ooze as well.
        let second = g.cast_new(who, "Gutter Grime", &[]);
        g.resolve_all();
        g.cast_new(other(who), "Doom Blade", &[obj(bears[deaths])]);
        g.resolve_top();
        g.order_triggers();
        let mut its = None;
        for _ in 0..2 {
            let source = *g.triggers().last().unwrap();
            let had = g.tokens(who);
            g.resolve_top();
            if source == second { its = g.tokens(who).into_iter().find(|t| !had.contains(t)); }
        }
        let its = its.expect("an Ooze of the second one");
        let oozes: Vec<ObjectId> = g.tokens(who).into_iter().filter(|&t| t != its).collect::<Vec<_>>().into_iter()
            .inspect(|o| assert!(oozes.contains(o) || g.on_battlefield(*o))).collect();
        assert_eq!((oozes.len(), g.pt(oozes[0]), g.pt(its)), (deaths + 1, (deaths as i32 + 1, deaths as i32 + 1), (1, 1)));

        let first = oozes[0];
        match raise {
            "nothing" => {}
            "Glorious Anthem" => { g.cast_new(who, raise, &[]); g.resolve_all(); }
            "Travel Preparations" => {
                let spell = g.hand(raise, who);
                g.cast_asked(who, spell, &[vec![obj(first)]]);
                g.resolve_all();
            }
            _ => { g.cast_new(who, raise, &[obj(first)]); g.resolve_all(); }
        }
        let raised = |ooze: ObjectId| match raise {
            "Glorious Anthem" => (1, 1),
            "Holy Strength" if ooze == first => (1, 2),
            "Travel Preparations" if ooze == first => (1, 1),
            "Giant Growth" if ooze == first => (3, 3),
            _ => (0, 0),
        };
        let its_size = (1 + raised(its).0, 1 + raised(its).1);
        assert_eq!(g.pt(its), its_size);

        match way {
            "destroyed" => { g.cast_new(other(who), "Naturalize", &[obj(grime)]); }
            "exiled" => { g.mana(other(who), &[(ManaType::White, 2)]); g.activate(other(who), fox, 0, &[obj(grime)]); }
            _ => {
                let bolt = g.cast_new(who, "Lightning Bolt", &[Target::Player(other(who))]);
                let mist = g.hand("Lost in the Mist", other(who));
                g.cast_asked(other(who), mist, &[vec![obj(bolt)], vec![obj(grime)]]);
            }
        }
        g.resolve_all();
        let to = match way { "destroyed" => Zone::Graveyard, "exiled" => Zone::Exile, _ => Zone::Hand };
        assert_eq!(g.zone(grime), Some(to), "{}", g.log());
        for &ooze in &oozes {
            let size = raised(ooze);
            if size.1 > 0 {
                assert!(g.on_battlefield(ooze), "{raise} holds it\n{}", g.log());
                assert_eq!(g.pt(ooze), size, "{raise}");
            } else {
                assert!(!g.on_battlefield(ooze), "a 0/0 is put into the graveyard\n{}", g.log());
            }
        }
        assert_eq!(g.pt(its), its_size, "the Ooze of the other Grime is as it was");
        // Until end of turn: the next turn the Growth is gone, and so is the Ooze.
        if raise == "Giant Growth" {
            g.library("Forest", P0, 2);
            g.library("Forest", P1, 2);
            g.next_main();
            assert!(!g.on_battlefield(first), "{}", g.log());
            assert!(g.on_battlefield(its));
        }
    });
}

// ----------------------------------------------------- Heartless Summoning

/// Heartless Summoning, 2025-01-24: "Heartless Summoning's first ability can
/// only reduce the generic mana portion of a creature spell's cost."
#[test]
fn every_creature_spell_costs_less_generic_mana_and_no_less_of_a_color_beside_heartless_summoning() {
    let reg = cards();
    let creatures = pool(&reg, |d| d.card_types.contains(&CardType::Creature) && d.cost.as_ref().is_some_and(|c| !c.has_x()));
    assert!(creatures.len() > 120, "{}", creatures.len());
    let colorless = |n: u32| (ManaType::Colorless, n);
    every("every creature card of the pool with a mana cost and no X in it, cast by either player beside none to three Heartless \
           Summonings of theirs: with exactly the cost less {2} for each, with a generic mana less, and with colorless mana in \
           place of each colored one", |e| {
        let (who, summonings, card) = (e.one(&[P0, P1]), e.of(4), e.one(&creatures));
        let cost = card.cost.as_ref().unwrap();
        let generic: u32 = cost.symbols.iter().map(|s| if let ManaSymbol::Generic(n) = s { *n } else { 0 }).sum();
        let colored: Vec<(ManaType, u32)> = cost.colored_requirements().iter().map(|(&c, &n)| (mana_of(c), n)).collect();
        let left = generic.saturating_sub(2 * summonings as u32);

        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        for _ in 0..summonings { g.put("Heartless Summoning", who); }
        // What a few of them exile from the graveyard besides.
        for _ in 0..3 { g.graveyard("Walking Corpse", who); }
        let spell = g.hand(&card.name, who);
        g.start();
        let with = |pool: &[(ManaType, u32)]| { let mut g = g.clone(); g.mana(who, pool); g };
        let exact: Vec<(ManaType, u32)> = colored.iter().copied().chain([colorless(left)]).collect();
        if left > 0 {
            let short: Vec<_> = colored.iter().copied().chain([colorless(left - 1)]).collect();
            assert!(!with(&short).may_cast(who, spell), "{} for a mana less", card.name);
        }
        for (i, _) in colored.iter().enumerate() {
            let mut pool = colored.clone();
            pool[i].1 -= 1;
            pool.push(colorless(left + 1));
            assert!(!with(&pool).may_cast(who, spell), "{} with colorless mana for colored", card.name);
        }
        let mut g = with(&exact);
        assert!(g.may_cast(who, spell), "{} for {exact:?}", card.name);
        g.cast(who, spell, &[]);
        if let Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseExileFromGraveyard { options, min, .. }, .. }) =
            g.state.awaiting_action.clone()
        {
            g.answer(ResolvedChoice::ChosenExileSet(options[..min].to_vec()));
        }
        assert_eq!(g.zone(spell), Some(Zone::Stack), "{}", card.name);
        assert!(g.state.get_player(who).mana_pool.mana.values().all(|&n| n == 0), "{}: all of it is spent", card.name);
    });
}

fn mana_of(c: Color) -> ManaType {
    match c {
        Color::White => ManaType::White,
        Color::Blue => ManaType::Blue,
        Color::Black => ManaType::Black,
        Color::Red => ManaType::Red,
        Color::Green => ManaType::Green,
    }
}

// ----------------------------------------------------- Heretic's Punishment

/// Heretic's Punishment, 2011-09-22: "If you have two or fewer cards in your
/// library when the ability resolves, all of them will be put into your
/// graveyard. Heretic's Punishment will still deal damage equal to the
/// highest mana value among those cards." "If all three cards have a mana
/// value of 0, no damage will be dealt." And of a double-faced card the mana
/// value of the front face, Village Ironsmith's {1}{R}, counts.
#[test]
fn every_heretics_punishment_mills_what_there_is_and_deals_the_greatest_mana_value() {
    let reg = cards();
    const LIBRARY: [(&str, i32); 4] = [("Forest", 0), ("Devil's Play", 1), ("Village Ironsmith", 2), ("Blasphemous Act", 9)];
    every("Heretic's Punishment of either player, a library of none to four cards, each a Forest, Devil's Play, Village \
           Ironsmith or Blasphemous Act, aimed at the other player, its controller, a creature or a planeswalker", |e| {
        let who = e.one(&[P0, P1]);
        let aim = e.one(&["them", "me", "creature", "planeswalker"]);
        let library: Vec<(&str, i32)> = (0..e.of(5)).map(|_| e.one(&LIBRARY)).collect();
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let punishment = g.put("Heretic's Punishment", who);
        let tree = g.put("Tree of Redemption", other(who));
        let garruk = g.put("Garruk Relentless", other(who));
        set_loyalty(&mut g.state, garruk, 20);
        let deck: Vec<ObjectId> = library.iter().map(|(n, _)| g.library(n, who, 1)[0]).collect();
        g.library("Blasphemous Act", other(who), 4);
        g.start();
        g.mana(who, &[(ManaType::Red, 4)]);
        let target = match aim {
            "them" => Target::Player(other(who)),
            "me" => Target::Player(who),
            "creature" => obj(tree),
            _ => obj(garruk),
        };
        g.activate(who, punishment, 0, &[target]);
        let mut want = g.table();
        g.resolve_top();
        let milled = library.len().min(3);
        for &card in &deck[..milled] { want.moved(card, Zone::Graveyard, who); }
        let most = library[..milled].iter().map(|&(_, mv)| mv).max().unwrap_or(0);
        match aim {
            "them" => want.life[at(other(who))] -= most,
            "me" => want.life[at(who)] -= most,
            "creature" => want.at(tree).damage = most as u32,
            _ => want.at(garruk).counters = vec![(CounterType::Loyalty, 20 - most as u32)],
        }
        g.table().is(&want, &g, "after Heretic's Punishment");
    });
}

/// Heretic's Punishment, 2011-09-22: "The mana value of a double-faced card
/// in your graveyard is the mana value of the front face."
#[test]
fn every_double_faced_card_heretics_punishment_mills_counts_by_its_front_face() {
    let reg = cards();
    let two_faced = pool(&reg, |d| reg.has_back_face(reg.get_id_by_name(&d.name).unwrap()));
    assert_eq!(two_faced.len(), 20);
    every("each double-faced card of the pool milled alone by Heretic's Punishment of either player", |e| {
        let (who, card) = (e.one(&[P0, P1]), e.one(&two_faced));
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let punishment = g.put("Heretic's Punishment", who);
        let deck = g.library(&card.name, who, 1);
        g.start();
        g.mana(who, &[(ManaType::Red, 4)]);
        g.activate(who, punishment, 0, &[Target::Player(other(who))]);
        g.resolve_top();
        assert_eq!(g.zone(deck[0]), Some(Zone::Graveyard));
        let front: u32 = card.cost.as_ref().unwrap().symbols.iter().map(|s| match s {
            ManaSymbol::Generic(n) | ManaSymbol::Colorless(n) => *n,
            ManaSymbol::Colored(_) => 1,
            ManaSymbol::X => 0,
        }).sum();
        assert!(front > 0);
        assert_eq!(g.life(other(who)), 20 - front as i32, "{}\n{}", card.name, g.log());
    });
}

/// How a creature of `whose` is made an illegal target in response, by
/// `by` or by its controller; the last only of a creature of the player who
/// is not aiming at it.
const CREATURE_GONE: [&str; 4] = ["destroyed", "exiled", "sacrificed", "hexproof"];

impl Game {
    /// `creature` is no legal target of its controller's opponent any more.
    fn make_illegal(&mut self, creature: ObjectId, way: &str) {
        let whose = self.controller(creature);
        match way {
            "destroyed" => { self.cast_new(other(whose), "Lightning Bolt", &[obj(creature)]); }
            "exiled" => { self.cast_new(whose, "Swords to Plowshares", &[obj(creature)]); }
            "sacrificed" => self.sacrifice_for_altars_reap(whose, creature),
            "hexproof" => { self.cast_new(whose, "Ranger's Guile", &[obj(creature)]); }
            other => panic!("{other}"),
        }
        self.resolve_top();
        match way {
            "hexproof" => assert!(self.has(creature, Keyword::Hexproof)),
            _ => assert!(!self.on_battlefield(creature), "{way}\n{}", self.log()),
        }
    }
    fn sacrifice_for_altars_reap(&mut self, who: PlayerId, creature: ObjectId) {
        // It draws them two cards.
        if self.state.get_player(who).library_order.is_empty() { self.library("Island", who, 2); }
        let reap = self.hand("Altar's Reap", who);
        self.give_priority(who);
        self.mana(who, &[(ManaType::Black, 2)]);
        let cast = self.casts(who, reap).into_iter()
            .find(|a| matches!(a, Action::CastSpell { sacrifice: Some(c), .. } if *c == creature)).expect("it may be sacrificed");
        self.act(who, &cast);
    }
}

/// Heretic's Punishment, 2011-09-22: "If the targeted permanent or player is
/// an illegal target by the time the ability resolves, the entire ability
/// won't resolve. No cards will be put into your graveyard, and no damage
/// will be dealt." No card of the pool makes a player an illegal target at
/// instant speed, so a Witchbane Orb is put onto the battlefield by hand.
#[test]
fn every_heretics_punishment_whose_target_is_illegal_mills_and_deals_nothing() {
    let reg = cards();
    every("Heretic's Punishment of either player, in either player's turn, aimed at the other player's creature or their own, at \
           a planeswalker of either, or at the other player; the creature destroyed, exiled, sacrificed or given hexproof by \
           the other player, the planeswalker burned out or returned to hand, the player given hexproof, all in response", |e| {
        let (who, active) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
        let aim = e.one(&["their creature", "my creature", "their planeswalker", "my planeswalker", "them"]);
        let way = match aim {
            "their creature" => e.one(&CREATURE_GONE),
            "my creature" => e.one(&CREATURE_GONE[..3]),
            "them" => "an Orb",
            _ => e.one(&["burned", "returned"]),
        };
        let owner = if aim.starts_with("my") { who } else { other(who) };
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let punishment = g.put("Heretic's Punishment", who);
        let bears = g.put("Grizzly Bears", owner);
        let liliana = g.put("Liliana of the Veil", owner);
        g.library("Blasphemous Act", P0, 6);
        g.library("Blasphemous Act", P1, 6);
        g.start();
        g.give_priority(who);
        g.mana(who, &[(ManaType::Red, 4)]);
        let target = match aim {
            "them" => Target::Player(other(who)),
            _ if aim.ends_with("creature") => obj(bears),
            _ => obj(liliana),
        };
        g.activate(who, punishment, 0, &[target]);
        match way {
            "an Orb" => { g.put("Witchbane Orb", other(who)); }
            "burned" => {
                g.cast_new(other(owner), "Lightning Bolt", &[obj(liliana)]);
                g.resolve_top();
            }
            "returned" => {
                let bolt = g.cast_new(owner, "Lightning Bolt", &[Target::Player(owner)]);
                let mist = g.hand("Lost in the Mist", owner);
                g.cast_asked(owner, mist, &[vec![obj(bolt)], vec![obj(liliana)]]);
                g.resolve_top();
            }
            _ => g.make_illegal(bears, way),
        }
        if aim.ends_with("planeswalker") { assert!(!g.on_battlefield(liliana), "{}", g.log()); }
        assert_eq!(g.state.stack.len(), 1);
        let before = g.table();
        g.resolve_top();
        assert!(g.state.stack.is_empty() && g.state.awaiting_action.is_none());
        g.table().is(&before, &g, "the ability does not resolve");
    });
}

// ----------------------------------------------------- Hysterical Blindness

/// Hysterical Blindness, 2011-09-22: "Only creatures controlled by your
/// opponent when Hysterical Blindness resolves will get -4/-0. Creatures that
/// enter or that an opponent gains control of later in the turn will be
/// unaffected." And: "Hysterical Blindness's effect will continue to apply to
/// a creature even if you (or a teammate) gains control of that creature
/// later in the turn." Olivia Voldaren takes a Vampire at instant speed.
#[test]
fn every_creature_is_blinded_that_the_opponent_controls_as_hysterical_blindness_resolves_and_no_other() {
    let reg = cards();
    every("Hysterical Blindness cast by either player in either player's turn; a Vampire of either player taken by the other \
           one's Olivia before the spell is cast, in response to it, after it, or never; a creature of either player come \
           before, in response or after", |e| {
        let (who, active, owner, newcomers) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.one(&[P0, P1]), e.one(&[P0, P1]));
        let taken = e.one(&["before", "in response", "after", "never"]);
        let comes = e.one(&["before", "in response", "after"]);
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let vampire = g.put("Stromkirk Patrol", owner);
        let olivia = g.put("Olivia Voldaren", other(owner));
        g.library("Forest", P0, 3);
        g.library("Forest", P1, 3);
        g.start();
        let mut viper = None;
        let mut moment = |g: &mut Game, now: &str| {
            if taken == now {
                g.give_priority(other(owner));
                g.mana(other(owner), &[(ManaType::Black, 5)]);
                g.activate(other(owner), olivia, 1, &[obj(vampire)]);
                g.resolve_top();
                assert_eq!(g.controller(vampire), other(owner));
            }
            if comes == now {
                viper = Some(g.cast_new(newcomers, "Ambush Viper", &[]));
                g.resolve_top();
            }
        };
        moment(&mut g, "before");
        g.cast_new(who, "Hysterical Blindness", &[]);
        moment(&mut g, "in response");
        g.resolve_top();
        // Who controlled each creature then; its printed power and toughness.
        let theirs_then: Vec<ObjectId> = g.cards_in(Zone::Battlefield, other(who));
        moment(&mut g, "after");
        g.resolve_all();
        let printed = [(vampire, (4, 3)), (olivia, (3, 3)), (viper.unwrap(), (2, 1))];
        for (creature, (power, toughness)) in printed {
            let blinded = theirs_then.contains(&creature);
            assert_eq!(g.pt(creature), (if blinded { power - 4 } else { power }, toughness),
                "{} taken {taken}, the Viper come {comes}\n{}", g.state.obj_name(creature), g.log());
        }
        // Whose they are says which those must be.
        let vampires_then = if taken == "before" || taken == "in response" { other(owner) } else { owner };
        assert_eq!(theirs_then.contains(&vampire), vampires_then == other(who));
        assert_eq!(theirs_then.contains(&viper.unwrap()), comes != "after" && newcomers == other(who));
        // "Until end of turn."
        g.next_main();
        for (creature, printed) in printed { assert_eq!(g.pt(creature), printed, "the turn after\n{}", g.log()); }
    });
}

// ------------------------------------------------------- Inquisitor's Flail

/// Inquisitor's Flail, 2011-09-22: "If a creature is equipped with a second
/// Inquisitor's Flail, combat damage dealt by and dealt to that creature will
/// be multiplied by four. A third Inquisitor's Flail would multiply the
/// combat damage by eight, and so on." The two creatures are plain ones, a
/// 1/1000 and a 3/1000, so that every multiple is seen marked on them.
#[test]
fn every_inquisitors_flail_doubles_again_what_its_creature_deals_and_is_dealt() {
    let reg = cards();
    every("an attacking creature of either player with none to three Inquisitor's Flails, not blocked, or blocked by a creature \
           with none to three of its own", |e| {
        let (who, mine) = (e.one(&[P0, P1]), e.of(4) as u32);
        let blocked = e.yes();
        let theirs = if blocked { e.of(4) as u32 } else { 0 };
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let attacker = ready_creature(&mut g.state, who, 1, 1000);
        let blocker = ready_creature(&mut g.state, other(who), 3, 1000);
        for _ in 0..mine { g.attach("Inquisitor's Flail", who, attacker); }
        for _ in 0..theirs { g.attach("Inquisitor's Flail", other(who), blocker); }
        g.start();
        g.attack(&[attacker]);
        g.block(&[(blocker, attacker)][..usize::from(blocked)]);
        let mut want = g.table();
        g.advance_to(Step::EndCombat);
        // Each Flail on either of the two doubles what passes between them.
        let times = 1 << (mine + theirs);
        want.at(attacker).damage = if blocked { 3 * times } else { 0 };
        want.at(blocker).damage = if blocked { times } else { 0 };
        want.life = [20, 20];
        if !blocked { want.life[at(other(who))] -= times as i32; }
        g.table().is(&want, &g, "combat damage dealt");
    });
}

/// Inquisitor's Flail, 2011-09-22: "If you divide the combat damage dealt by
/// the equipped creature, perhaps because the creature has trample or is
/// dealing combat damage to multiple creatures, you'll divide the original
/// amount and then double the results. For example, if a 5/5 creature with
/// trample is blocked by a 2/2 creature, you can assign 2 damage to the
/// blocker and 3 damage to the defending player. These amounts are then
/// doubled to 4 and 6 damage, respectively. You can't double the damage to 10
/// first and then assign 2 to the creature and 8 to the player." Manor
/// Gargoyles block, which nothing destroys, so that what each is dealt stays
/// marked: 4 of toughness, which is lethal, whatever it is doubled to.
#[test]
fn every_division_of_an_equipped_creatures_damage_is_of_the_printed_amount_and_doubled_after() {
    let reg = cards();
    every("a creature of either player with one to three Inquisitor's Flails, with trample (Moldgraf Monstrosity, 8/8) or without \
           (Grizzled Outcasts with four +1/+1 counters, 8/8), blocked by one or two Manor Gargoyles, its damage divided \
           between them and the defending player in every way", |e| {
        let (who, flails, trample, blockers) = (e.one(&[P0, P1]), e.of(3) as u32 + 1, e.yes(), e.of(2) + 1);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let attacker = g.put(if trample { "Moldgraf Monstrosity" } else { "Grizzled Outcasts" }, who);
        if !trample { g.state.add_counters(attacker, CounterType::PlusOnePlusOne, 4); }
        for _ in 0..flails { g.attach("Inquisitor's Flail", who, attacker); }
        // Enough to be there afterwards.
        g.state.get_player_mut(other(who)).life = 100;
        let gargoyles: Vec<ObjectId> = (0..blockers).map(|_| g.put("Manor Gargoyle", other(who))).collect();
        g.start();
        assert_eq!(g.pt(attacker).0, 8);
        g.attack(&[attacker]);
        g.block(&gargoyles.iter().map(|&b| (b, attacker)).collect::<Vec<_>>());
        g.advance_to(Step::DeclareBlockers);
        while g.state.step == Step::DeclareBlockers && g.state.awaiting_action.is_none() { g.pass(); }

        // What is assigned to each, of 8 and not of 16.
        let mut left = 8;
        let mut assigned: BTreeMap<ObjectId, u32> = BTreeMap::new();
        while let Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::AssignCombatDamage {
            blocker, min, max, options, .. }, .. }) = g.state.awaiting_action.clone()
        {
            let last = assigned.len() + 1 == blockers;
            assert_eq!((player, max), (who, left), "of the damage the creature deals, not of twice that");
            assert_eq!(min, if last { 4 } else { 0 }, "of the last only what is lethal must be, for the rest to go on");
            let i = e.of(options.len());
            assert_eq!(options.len() as u32, max - min + 1);
            assigned.insert(blocker, min + i as u32);
            left -= min + i as u32;
            g.act(who, &Action::ResolveChoice { choice: ResolvedChoice::ChosenIndex(i, options[i].clone()) });
        }
        // Where there is no choice at the last blocker, it takes what is left.
        for &gargoyle in &gargoyles {
            if let std::collections::btree_map::Entry::Vacant(place) = assigned.entry(gargoyle) {
                place.insert(left);
                left = 0;
            }
        }
        g.advance_to(Step::EndCombat);
        for &gargoyle in &gargoyles {
            assert_eq!(g.table().at(gargoyle).damage, assigned[&gargoyle] << flails, "{assigned:?}\n{}", g.log());
        }
        assert_eq!(g.life(other(who)), 100 - (left << flails) as i32, "{assigned:?}\n{}", g.log());
        if !trample || assigned.values().any(|&n| n < 4) { assert_eq!(left, 0); }
    });
}

// --------------------------------- Into the Maw of Hell, Lost in the Mist

/// Into the Maw of Hell, 2011-09-22: "Into the Maw of Hell targets both the
/// land and the creature. You can only cast it if you can choose a legal
/// target for both." Lost in the Mist, 2011-09-22: "Lost in the Mist targets
/// both the spell and the permanent. You can only cast it if you can choose
/// legal targets for both parts."
#[test]
fn every_spell_of_two_targets_is_cast_exactly_where_there_is_a_legal_one_for_each() {
    let reg = cards();
    every("Into the Maw of Hell cast by either player beside none or one land and none or one creature of each player, and Lost \
           in the Mist beside none or one spell of each player on the stack and none or one permanent of each on the \
           battlefield", |e| {
        let (who, maw) = (e.one(&[P0, P1]), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let (mut first, mut second) = (vec![], vec![]);
        for p in [P0, P1] {
            if maw {
                if e.yes() { first.push(obj(g.put("Forest", p))); }
                if e.yes() { second.push(obj(g.put("Grizzly Bears", p))); }
            } else if e.yes() {
                second.push(obj(g.put("Glorious Anthem", p)));
            }
        }
        let spells: Vec<PlayerId> = if maw { vec![] } else { e.some(&[P0, P1]) };
        let name = if maw { "Into the Maw of Hell" } else { "Lost in the Mist" };
        let spell = g.hand(name, who);
        g.start();
        for p in spells { first.push(obj(g.cast_new(p, "Lightning Bolt", &[Target::Player(other(p))]))); }
        g.give_priority(who);
        add_mana_for(&mut g.state, &reg, name, who);
        let both = !first.is_empty() && !second.is_empty();
        assert_eq!(g.may_cast(who, spell), both, "{name} at {first:?} and {second:?}");
        if !both { return; }
        g.cast(who, spell, &[]);
        let want = [first, second].map(|mut s| { s.sort(); s });
        let mut named = vec![];
        for wants in &want {
            let (mut options, min, max) = g.slot(who);
            options.sort();
            assert_eq!((&options, min, max), (wants, 1, 1), "exactly one of each");
            named.push(e.one(wants));
            g.pick(who, &named[named.len() - 1..]);
        }
        assert_eq!(g.zone(spell), Some(Zone::Stack));
        assert_eq!(g.state.get_object(spell).unwrap().targets, named, "both are targets");
    });
}

/// Into the Maw of Hell, 2011-09-22: "If one of Into the Maw of Hell's
/// targets is illegal by the time it resolves, Into the Maw of Hell will
/// still affect the remaining legal target. If both targets are illegal at
/// this time, Into the Maw of Hell won't resolve."
#[test]
fn every_target_of_into_the_maw_of_hell_that_is_still_legal_is_affected_and_no_other() {
    let reg = cards();
    every("Into the Maw of Hell cast by either player at a land and a creature of 14 toughness, each of either player; the land \
           sacrificed in response, destroyed by another, or still there; the creature destroyed, exiled, sacrificed, given \
           hexproof by the other player, or still there", |e| {
        let (who, lands, creatures) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.one(&[P0, P1]));
        let land_goes = e.one(&["stays", "sacrificed", "destroyed"]);
        let mut ways = vec!["stays", "destroyed", "exiled", "sacrificed"];
        if creatures != who { ways.push("hexproof"); }
        let creature_goes = e.one(&ways);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let land = g.put("Ghost Quarter", lands);
        let another = g.put("Ghost Quarter", other(who));
        let spare = g.put("Forest", other(lands));
        let tree = g.put("Tree of Redemption", creatures);
        g.state.add_counters(tree, CounterType::PlusOnePlusOne, 1);
        let spell = g.hand("Into the Maw of Hell", who);
        g.start();
        g.cast_asked(who, spell, &[vec![obj(land)], vec![obj(tree)]]);
        match land_goes {
            "stays" => {}
            "sacrificed" => { g.activate_quarter(lands, land, spare); }
            _ => { g.activate_quarter(other(who), another, land); }
        }
        match creature_goes {
            "stays" => {}
            // 14 toughness is more than a Bolt takes.
            "destroyed" => {
                g.cast_new(other(creatures), "Doom Blade", &[obj(tree)]);
                g.resolve_top();
            }
            way => g.make_illegal(tree, way),
        }
        assert_eq!(g.state.stack.len(), 1);
        let mut want = g.table();
        g.resolve_top();
        want.moved(spell, Zone::Graveyard, who);
        if land_goes == "stays" { want.moved(land, Zone::Graveyard, lands); }
        if creature_goes == "stays" { want.at(tree).damage = 13; }
        g.table().is(&want, &g, "after Into the Maw of Hell");
    });
}

impl Game {
    /// `who` sacrifices `quarter` to destroy `land`, and no basic land is
    /// looked for in its place.
    fn activate_quarter(&mut self, who: PlayerId, quarter: ObjectId, land: ObjectId) {
        self.activate(who, quarter, 1, &[obj(land)]);
        self.resolve_top();
        if let Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::YesNo { .. }, .. }) = self.state.awaiting_action {
            self.answer(ResolvedChoice::YesNoDecision(false));
        }
        assert!(self.state.awaiting_action.is_none(), "{:?}", self.state.awaiting_action);
        assert!(!self.on_battlefield(quarter) && !self.on_battlefield(land));
    }
}

/// Lost in the Mist, 2011-09-22: "If one of Lost in the Mist's targets is
/// illegal by the time it resolves, Lost in the Mist will still affect the
/// remaining legal target. If both targets are illegal at this time, Lost in
/// the Mist won't resolve."
#[test]
fn every_target_of_lost_in_the_mist_that_is_still_legal_is_affected_and_no_other() {
    let reg = cards();
    every("Lost in the Mist cast by either player at a spell of either player and at a creature of either; the spell countered in \
           response into the graveyard, into exile, or still on the stack; the creature destroyed, exiled, sacrificed, given \
           hexproof by the other player, or still there", |e| {
        let (who, casts, creatures) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.one(&[P0, P1]));
        let spell_goes = e.one(&["stays", "Counterspell", "Dissipate"]);
        let mut ways = vec!["stays"];
        ways.extend(&CREATURE_GONE[..if creatures == who { 3 } else { 4 }]);
        let creature_goes = e.one(&ways);
        let mut g = Game::new(&reg, Step::PrecombatMain, casts);
        let bears = g.put("Grizzly Bears", creatures);
        let mist = g.hand("Lost in the Mist", who);
        g.start();
        let divination = g.cast_new(casts, "Divination", &[]);
        g.cast_asked(who, mist, &[vec![obj(divination)], vec![obj(bears)]]);
        if spell_goes != "stays" {
            g.cast_new(other(who), spell_goes, &[obj(divination)]);
            g.resolve_top();
            assert_ne!(g.zone(divination), Some(Zone::Stack));
        }
        if creature_goes != "stays" { g.make_illegal(bears, creature_goes); }
        let mut want = g.table();
        g.resolve_top();
        want.moved(mist, Zone::Graveyard, who);
        if spell_goes == "stays" { want.moved(divination, Zone::Graveyard, casts); }
        if creature_goes == "stays" { want.moved(bears, Zone::Hand, creatures); }
        g.table().is(&want, &g, "after Lost in the Mist");
        assert!(g.state.stack.is_empty(), "the Divination is countered, not resolved");
    });
}

// ------------------------------------------------------ Kessig Cagebreakers

/// Kessig Cagebreakers, 2011-09-22: "You count the number of creature cards
/// in your graveyard when the triggered ability resolves." "You declare which
/// player or planeswalker each token is attacking as you put it onto the
/// battlefield. It doesn't have to be the same player or planeswalker Kessig
/// Cagebreakers is attacking." And "Although the tokens are attacking, they
/// were never declared as attacking creatures (for purposes of abilities that
/// trigger whenever a creature attacks, for example)": Trepanation Blade,
/// "Whenever equipped creature attacks", on the Cagebreakers triggers once,
/// and nothing for the Wolves.
#[test]
fn every_wolf_of_kessig_cagebreakers_is_sent_where_its_controller_says_and_was_never_declared() {
    let reg = cards();
    every("Kessig Cagebreakers of either player attacking the other player or a planeswalker of theirs, of which they have none \
           to two; none to two creature cards in the graveyard as they attack, a creature of theirs dying in response, one \
           card exiled in response, or neither; each Wolf sent at the player or at each planeswalker", |e| {
        let who = e.one(&[P0, P1]);
        let (walkers, buried) = (e.of(3), e.of(3));
        let meanwhile = e.one(&["nothing", "a death", "an exile"]);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let cagebreakers = g.put("Kessig Cagebreakers", who);
        let blade = g.attach("Trepanation Blade", who, cagebreakers);
        let bears = g.put("Grizzly Bears", who);
        let there: Vec<ObjectId> = ["Garruk Relentless", "Liliana of the Veil"][..walkers].iter().map(|n| g.put(n, other(who))).collect();
        // No creature card: it does not count.
        g.graveyard("Divination", who);
        g.graveyard("Walking Corpse", other(who));
        let cards: Vec<ObjectId> = (0..buried).map(|_| g.graveyard("Walking Corpse", who)).collect();
        g.library("Forest", other(who), 3);
        g.start();
        let sent = e.of(walkers + 1);
        if sent == 0 { g.attack(&[cagebreakers]); } else { g.attack_at(&[], &[(cagebreakers, there[sent - 1])]); }
        g.order_triggers();
        let mut triggers = g.triggers();
        triggers.sort();
        assert_eq!(triggers, vec![cagebreakers, blade], "each attacked once\n{}", g.log());
        // The Blade's first, if it is on top.
        if *g.triggers().last().unwrap() == blade { g.resolve_top(); }
        let mut wolves = buried;
        match meanwhile {
            "a death" => {
                g.cast_new(other(who), "Doom Blade", &[obj(bears)]);
                g.resolve_top();
                wolves += 1;
            }
            "an exile" => {
                if let Some(&card) = cards.first() {
                    g.cast_new(other(who), "Purify the Grave", &[obj(card)]);
                    g.resolve_top();
                    wolves -= 1;
                }
            }
            _ => {}
        }
        g.resolve_top();
        // Where each goes is asked one Wolf at a time where there is a choice.
        let mut goes = vec![];
        while let Some(AwaitingAction::ResolutionChoice { player, choice, .. }) = g.state.awaiting_action.clone() {
            assert_eq!(player, who);
            let ResolutionChoiceKind::ChooseTarget { mut options, .. } = choice else { panic!("{choice:?}") };
            options.sort();
            let mut want: Vec<Target> = there.iter().map(|&w| obj(w)).chain([Target::Player(other(who))]).collect();
            want.sort();
            assert_eq!(options, want);
            let pick = e.one(&options);
            goes.push(pick.clone());
            g.choose(pick);
        }
        assert_eq!(goes.len(), if walkers == 0 { 0 } else { wolves }, "one answer for each\n{}", g.log());
        goes.resize(wolves, Target::Player(other(who)));

        let tokens = g.tokens(who);
        assert_eq!(tokens.len(), wolves, "{meanwhile}, {buried} before\n{}", g.log());
        let combat = g.state.combat.clone().unwrap();
        let mut sent_at: Vec<Target> = tokens.iter().map(|w| {
            assert_eq!((g.pt(*w), g.state.name_of(*w, &reg)), ((2, 2), "Wolf Token".to_string()));
            assert!(g.state.get_object(*w).unwrap().tapped);
            assert_eq!(combat.attackers.get(w), Some(&other(who)), "it is attacking");
            combat.planeswalker_defenders.get(w).map_or(Target::Player(other(who)), |&p| obj(p))
        }).collect();
        sent_at.sort();
        goes.sort();
        assert_eq!(sent_at, goes);
        assert_eq!(combat.planeswalker_defenders.get(&cagebreakers).copied(), sent.checked_sub(1).map(|i| there[i]));
        // They attack, and were not declared to: nothing triggers of it.
        assert!(g.triggers().iter().all(|&t| t == blade), "{:?}", g.triggers());
        assert!(g.triggers().len() <= 1);
        for w in &tokens { assert!(!g.state.attacked_this_turn(*w), "a Wolf did not attack this turn"); }
        assert!(g.state.attacked_this_turn(cagebreakers));
        // And each deals its damage to what it was sent at.
        g.resolve_all();
        let power = g.pt(cagebreakers).0;
        let (life, loyalty) = (g.life(other(who)), there.iter().map(|&w| g.counters(w, CounterType::Loyalty) as i32).collect::<Vec<_>>());
        g.advance_to(Step::EndCombat);
        let to = |t: &Target| goes.iter().filter(|x| *x == t).count() as i32 * 2;
        assert_eq!(g.life(other(who)), life - to(&Target::Player(other(who))) - if sent == 0 { power } else { 0 }, "{}", g.log());
        for (i, &w) in there.iter().enumerate() {
            let left = loyalty[i] - to(&obj(w)) - if sent == i + 1 { power } else { 0 };
            assert_eq!((g.on_battlefield(w), g.counters(w, CounterType::Loyalty) as i32), (left > 0, left.max(0)), "{}", g.log());
        }
    });
}

/// A test's own enchantment: "Whenever a creature attacks, you gain 1 life."
/// Of the pool, what triggers on an attack is the attacker's own or what is
/// attached to it, and neither a new Wolf nor a new Angel has any.
struct Fanfare;

impl CardBehavior for Fanfare {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Fanfare".into(),
            cost: Some(ManaCost::new(vec![ManaSymbol::Generic(2)])),
            card_types: vec![CardType::Enchantment],
            oracle_text: "Whenever a creature attacks, you gain 1 life.".into(),
            triggered_abilities: vec![TriggeredAbilityDef {
                kind: TriggerKind::AnyCreatureAttacks,
                description: "gain 1 life".into(),
                target_requirement: None,
            }],
            ..Default::default()
        }
    }
    fn on_any_creature_attacks(&self, state: &mut GameState, self_id: ObjectId, _attacker: ObjectId, _whose: PlayerId, _reg: &CardRegistry) {
        let you = mtg_engine::cards::helpers::ability_controller(state, self_id);
        state.change_life(you, 1);
    }
}

/// Kessig Cagebreakers, 2011-09-22: "Although the tokens are attacking, they
/// were never declared as attacking creatures (for purposes of abilities that
/// trigger whenever a creature attacks, for example)." And Geist of Saint
/// Traft, 2020-08-07: "Although the Angel is an attacking creature, it was
/// never declared as an attacking creature. This means that abilities that
/// trigger whenever a creature attacks won't trigger when it enters the
/// battlefield attacking."
#[test]
fn every_token_that_enters_attacking_sets_off_nothing_that_triggers_whenever_a_creature_attacks() {
    let mut with_fanfare = CardRegistry::with_all_cards();
    with_fanfare.register(Box::new(Fanfare));
    let reg = Rc::new(with_fanfare);
    every("Geist of Saint Traft, or Kessig Cagebreakers with one to three creature cards in the graveyard, of either player, \
           attacking the other player alone or beside a Grizzly Bears, with a Parallel Lives or none, beside an enchantment of \
           either player that triggers whenever a creature attacks", |e| {
        let (who, whose, (maker, made)) = (e.one(&[P0, P1]), e.one(&[P0, P1]),
            e.one(&[("Geist of Saint Traft", 1), ("Kessig Cagebreakers", 1), ("Kessig Cagebreakers", 2), ("Kessig Cagebreakers", 3)]));
        let (lives, beside) = (e.yes(), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let mut attackers = vec![g.put(maker, who)];
        if beside { attackers.push(g.put("Grizzly Bears", who)); }
        if lives { g.put("Parallel Lives", who); }
        for _ in 0..made { g.graveyard("Walking Corpse", who); }
        let fanfare = g.put("Fanfare", whose);
        g.start();
        g.attack(&attackers);
        g.order_triggers();
        let of_it = |g: &Game| g.triggers().iter().filter(|&&t| t == fanfare).count();
        assert_eq!(of_it(&g), attackers.len(), "one for each attacker declared\n{}", g.log());
        while !g.state.stack.is_empty() {
            g.resolve_top();
            g.order_triggers();
        }
        let tokens = g.tokens(who);
        assert_eq!(tokens.len(), if lives { made * 2 } else { made });
        assert!(tokens.iter().all(|t| g.state.combat.as_ref().unwrap().attackers.contains_key(t)), "they are attacking");
        assert_eq!((g.life(whose), g.life(other(whose))), (20 + attackers.len() as i32, 20), "{}", g.log());
    });
}

// ------------------------------------------------------------- Kruin Outlaw

/// Kruin Outlaw, 2011-09-22: "If Kruin Outlaw somehow transforms after
/// blockers have been declared but before combat ends, any Werewolves you
/// control that are blocked by a single creature will remain blocked."
/// Moonmist transforms it into Terror of Kruin Pass ("Werewolves you control
/// have menace") and prevents what the blockers, no Werewolves, would deal.
#[test]
fn every_werewolf_blocked_by_one_creature_stays_blocked_when_kruin_outlaw_transforms() {
    let reg = cards();
    every("Kruin Outlaw and Rampaging Werewolf of either player attacking, each blocked by none, one or two creatures; Moonmist \
           cast by either player after blocks or between the two combat damage steps, or not", |e| {
        let who = e.one(&[P0, P1]);
        let blocked = [e.of(3), e.of(3)];
        let turned = e.one(&["never", "after blocks", "between the steps"]);
        let by = if turned == "never" { P0 } else { e.one(&[P0, P1]) };
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let outlaw = g.put("Kruin Outlaw", who);
        let werewolf = g.put_back_up("Tormented Pariah", who);
        let blockers: Vec<Vec<ObjectId>> = blocked.iter()
            .map(|&n| (0..n).map(|_| g.put("Manor Gargoyle", other(who))).collect()).collect();
        g.start();
        assert_eq!((g.pt(outlaw), g.pt(werewolf)), ((2, 2), (6, 4)));
        g.attack(&[outlaw, werewolf]);
        let blocks: Vec<(ObjectId, ObjectId)> = blockers[0].iter().map(|&b| (b, outlaw))
            .chain(blockers[1].iter().map(|&b| (b, werewolf))).collect();
        g.block(&blocks);
        let moonmist = |g: &mut Game| {
            g.cast_new(by, "Moonmist", &[]);
            g.resolve_top();
            assert_eq!(g.state.name_of(outlaw, &reg), "Terror of Kruin Pass");
            assert!(g.has(outlaw, Keyword::Menace) && g.has(werewolf, Keyword::Menace));
        };
        if turned == "after blocks" { moonmist(&mut g); }
        g.assign_all_to_the_first(&[Step::CombatDamage]);
        if turned == "between the steps" { moonmist(&mut g); }
        g.assign_all_to_the_first(&[Step::EndCombat]);

        // The Outlaw has first strike and deals 2 once; the Terror deals 3
        // in each step it is there for, by double strike.
        let outlaws = match turned { "never" => 2, "after blocks" => 6, _ => 2 + 3 };
        let through = [outlaws, 6].iter().zip(blocked).map(|(&d, n)| if n == 0 { d } else { 0 }).sum::<i32>();
        assert_eq!(g.life(other(who)), 20 - through, "blocked {blocked:?}, turned {turned}\n{}", g.log());
        for (their, dealt) in blockers.iter().zip([outlaws, 6]) {
            let marked: Vec<u32> = their.iter().map(|&b| g.table().at(b).damage).collect();
            assert_eq!(marked.iter().sum::<u32>() as i32, if their.is_empty() { 0 } else { dealt }, "{marked:?}\n{}", g.log());
        }
        assert_eq!(g.life(who), 20);
    });
}

impl Game {
    /// On to one of `steps` with nothing done, an attacker's damage all
    /// assigned to its first blocker where its controller is asked.
    fn assign_all_to_the_first(&mut self, steps: &[Step]) {
        for _ in 0..200 {
            if steps.contains(&self.state.step) && self.state.awaiting_action.is_none() { return; }
            if let Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::AssignCombatDamage { options, .. }, .. }) =
                self.state.awaiting_action.clone()
            {
                let i = options.len() - 1;
                self.act(player, &Action::ResolveChoice { choice: ResolvedChoice::ChosenIndex(i, options[i].clone()) });
            } else {
                self.do_nothing();
            }
        }
        panic!("never reached {steps:?}\n{}", self.log());
    }
}

// ----------------------------------------------------------- Lantern Spirit

/// Lantern Spirit, 2011-09-22: "Only Lantern Spirit's controller may activate
/// its ability."
#[test]
fn every_lantern_spirit_is_returned_by_its_controller_and_offered_to_nobody_else() {
    let reg = cards();
    every("a Lantern Spirit owned by either player and controlled by them or by the other one, who took it with Traitorous \
           Blood, at each player's priority in each step from the main phase to the end step", |e| {
        let (owner, taken) = (e.one(&[P0, P1]), e.yes());
        let controller = if taken { other(owner) } else { owner };
        // Traitorous Blood is a sorcery: its caster's turn.
        let active = if taken { controller } else { e.one(&[P0, P1]) };
        let step = e.one(&[Step::PrecombatMain, Step::BeginCombat, Step::EndCombat, Step::PostcombatMain, Step::EndStep]);
        let asks = e.one(&[P0, P1]);
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let spirit = g.put("Lantern Spirit", owner);
        g.start();
        if taken {
            g.cast_new(controller, "Traitorous Blood", &[obj(spirit)]);
            g.resolve_top();
            assert_eq!(g.controller(spirit), controller);
        }
        g.advance_to(step);
        g.give_priority(asks);
        for p in [P0, P1] { g.mana(p, &[(ManaType::Blue, 1)]); }
        let may = g.activations(spirit, 0).len() == 1;
        assert_eq!(may, asks == controller, "p{} asks at {step:?}", asks.0);
        if may {
            g.activate(controller, spirit, 0, &[]);
            let mut want = g.table();
            g.resolve_top();
            want.moved(spirit, Zone::Hand, owner);
            g.table().is(&want, &g, "it goes to its owner's hand");
        }
    });
}

// ---------------------------------------------------- Liliana of the Veil

/// Liliana of the Veil, 2022-09-09: "When Liliana's third ability resolves,
/// you put each permanent the player controls into one of the two piles. For
/// example, you could put a creature into one pile and an Aura enchanting
/// that creature into the other pile." And: "A pile can be empty. If the
/// player chooses an empty pile, no permanents will be sacrificed."
#[test]
fn every_way_to_split_a_players_permanents_is_open_to_liliana_and_one_pile_is_sacrificed() {
    let reg = cards();
    every("Liliana of the Veil of either player, aimed at the other one or at her controller, who controls a creature, an Aura on \
           it, an artifact and a land: each way of putting each of them, and her if hers, into two piles, and each pile chosen", |e| {
        let (who, target) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let liliana = g.put("Liliana of the Veil", who);
        set_loyalty(&mut g.state, liliana, 7);
        let bears = g.put("Grizzly Bears", target);
        let aura = g.attach("Holy Strength", target, bears);
        let ring = g.put("Sol Ring", target);
        let land = g.put("Forest", target);
        let safe = g.put("Walking Corpse", other(target));
        g.start();
        let mut all = vec![bears, aura, ring, land];
        if who == target { all.push(liliana); }
        g.activate(who, liliana, 2, &[Target::Player(target)]);
        g.resolve_top();
        let (p, ResolutionChoiceKind::DividePermanentsIntoPiles { mut permanents, target_player, .. }) = g.prompt() else {
            panic!("{:?}", g.prompt())
        };
        permanents.sort();
        let mut sorted = all.clone();
        sorted.sort();
        assert_eq!((p, target_player, &permanents), (who, target, &sorted), "each permanent they control, and no other");
        let first: Vec<ObjectId> = e.some(&all);
        g.answer(ResolvedChoice::ChosenSubset(first.clone()));
        let rest: Vec<ObjectId> = all.iter().copied().filter(|id| !first.contains(id)).collect();
        let (p, ResolutionChoiceKind::ChoosePile { mut pile_1, mut pile_2, .. }) = g.prompt() else { panic!("{:?}", g.prompt()) };
        let piles = [first, rest].map(|mut pile| { pile.sort(); pile });
        pile_1.sort();
        pile_2.sort();
        assert_eq!((p, [&pile_1, &pile_2]), (target, [&piles[0], &piles[1]]), "that player chooses, and sees both, an empty one too");
        let pick = e.of(2);
        let before = g.table();
        let labels = g.legal().actions.iter().filter_map(|a| match a {
            Action::ResolveChoice { choice: ResolvedChoice::ChosenIndex(i, label) } if *i == pick => Some(label.clone()),
            _ => None,
        }).next().unwrap_or_default();
        g.answer(ResolvedChoice::ChosenIndex(pick, labels));
        let mut want = before;
        for &id in &piles[pick] { want.moved(id, Zone::Graveyard, target); }
        // An Aura on nothing is put into its owner's graveyard (CR 704.5m).
        if piles[pick].contains(&bears) && !piles[pick].contains(&aura) { want.moved(aura, Zone::Graveyard, target); }
        if !piles[pick].contains(&bears) && piles[pick].contains(&aura) { want.at(bears).pt = Some((2, 2)); }
        assert_eq!(want.things[&safe].zone, Zone::Battlefield);
        g.table().is(&want, &g, "one pile is sacrificed");
    });
}

// ------------------------------------------------------------- Make a Wish

/// Make a Wish, 2011-09-22: "Make a Wish isn't put into its owner's graveyard
/// until it is finished resolving, so it can't be returned by its own
/// effect." "The cards aren't randomly chosen until Make a Wish resolves."
/// "If you only have one card in your graveyard when Make a Wish resolves,
/// that card will be returned to your hand."
///
/// The game's random numbers are set anew while the spell is on the stack:
/// were the cards chosen before, they would be the same whatever is set.
#[test]
fn every_wish_returns_two_cards_of_the_graveyard_as_it_resolves_chosen_only_then() {
    let reg = cards();
    let returned: std::cell::RefCell<BTreeMap<(usize, &str), std::collections::BTreeSet<Vec<usize>>>> = Default::default();
    every("Make a Wish cast by either player with none to four cards in their graveyard, one of them exiled in response, one \
           more put there in response, or neither, for each of sixty random numbers set after it was cast", |e| {
        let (who, there) = (e.one(&[P0, P1]), e.of(5));
        let meanwhile = e.one(&["nothing", "one exiled", "one more"]);
        let seed = e.of(60) as u64;
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let names = ["Forest", "Grizzly Bears", "Divination", "Sol Ring"];
        let mut cards: Vec<ObjectId> = names[..there].iter().map(|n| g.graveyard(n, who)).collect();
        let theirs = g.graveyard("Walking Corpse", other(who));
        g.start();
        let wish = g.cast_new(who, "Make a Wish", &[]);
        assert!(g.state.get_object(wish).unwrap().targets.is_empty(), "it has no target");
        match meanwhile {
            "one exiled" if there > 0 => {
                g.cast_new(other(who), "Purify the Grave", &[obj(cards[0])]);
                g.resolve_top();
                cards.remove(0);
            }
            "one more" => {
                cards.push(g.cast_new(who, "Lightning Bolt", &[Target::Player(who)]));
                g.resolve_top();
            }
            _ => {}
        }
        g.state.rng_state = seed;
        let mut want = g.table();
        g.resolve_top();
        want.moved(wish, Zone::Graveyard, who);
        let back: Vec<ObjectId> = cards.iter().copied().filter(|&c| g.zone(c) == Some(Zone::Hand)).collect();
        assert_eq!(back.len(), cards.len().min(2), "{}", g.log());
        for &c in &back { want.moved(c, Zone::Hand, who); }
        assert_eq!(want.things[&theirs].zone, Zone::Graveyard);
        g.table().is(&want, &g, "after Make a Wish");
        returned.borrow_mut().entry((cards.len(), meanwhile)).or_default()
            .insert(back.iter().map(|b| cards.iter().position(|c| c == b).unwrap()).collect());
    });
    // At random: every pair there is comes up.
    for ((n, meanwhile), sets) in returned.borrow().iter() {
        let pairs = if *n < 2 { 1 } else { n * (n - 1) / 2 };
        assert_eq!(sets.len(), pairs, "of {n} cards, {meanwhile}: {sets:?}");
    }
}

// ------------------------------------------------------------ Manor Gargoyle

/// Manor Gargoyle, 2013-07-01: "Lethal damage dealt to Manor Gargoyle while
/// it has indestructible will stay marked on it that turn. If Manor Gargoyle
/// loses indestructible after having been dealt lethal damage earlier in the
/// turn, it will be destroyed."
#[test]
fn every_manor_gargoyle_that_loses_indestructible_is_destroyed_by_the_lethal_damage_of_that_turn() {
    let reg = cards();
    every("Manor Gargoyle (4/4) of either player, in either player's turn, dealt none to six damage one at a time, losing \
           defender after them, before the last of them, or in the turn after", |e| {
        let (who, active, damage) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.of(7));
        let when = e.one(&["after", "before the last", "the turn after"]);
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let gargoyle = g.put("Manor Gargoyle", who);
        g.library("Forest", P0, 3);
        g.library("Forest", P1, 3);
        g.start();
        let fly = |g: &mut Game| {
            g.give_priority(who);
            g.mana(who, &[(ManaType::Colorless, 1)]);
            g.activate(who, gargoyle, 0, &[]);
            g.resolve_top();
        };
        for n in 1..=damage {
            if when == "before the last" && n == damage {
                fly(&mut g);
                assert_eq!(g.on_battlefield(gargoyle), damage <= 4, "{} damage was on it\n{}", damage - 1, g.log());
                if damage > 4 { return; }
            }
            g.cast_new(other(who), "Geistflame", &[obj(gargoyle)]);
            g.resolve_top();
            if when != "before the last" || n < damage {
                assert_eq!(g.table().at(gargoyle).damage, n as u32, "indestructible, and it stays marked");
                assert_eq!(g.zone(gargoyle), Some(Zone::Battlefield));
            }
        }
        match when {
            "after" => fly(&mut g),
            "the turn after" => { g.next_main(); fly(&mut g); }
            _ => {}
        }
        let dies = damage >= 4 && when != "the turn after";
        assert_eq!(g.zone(gargoyle), Some(if dies { Zone::Graveyard } else { Zone::Battlefield }), "{damage} damage, {when}\n{}", g.log());
        if damage > 0 && !dies { assert_eq!(g.has(gargoyle, Keyword::Flying), true); }
    });
}

// ----------------------------------------------------------- Mask of Avacyn

/// Mask of Avacyn, 2011-09-22: "If Mask of Avacyn somehow becomes attached to
/// a creature an opponent controls, that creature can't be the target of
/// spells or abilities you control." So it does when a player takes the other
/// one's creature, equips it with their Mask, and it goes home: as Traitorous
/// Blood's turn ends, or as Olivia Voldaren dies. The creature's controller
/// may aim at it all the same.
#[test]
fn every_creature_that_goes_home_with_mask_of_avacyn_on_it_is_no_target_of_the_masks_controller() {
    let reg = cards();
    every("a Vampire of either player taken by the other one with Traitorous Blood or with Olivia Voldaren, equipped with that \
           player's Mask of Avacyn or not, and still theirs or gone home, at the end of the turn or as Olivia dies; each player \
           at priority with a spell of each of three kinds and with Skirsdag Cultist's ability", |e| {
        let (who, by_olivia, masked, home) = (e.one(&[P0, P1]), e.yes(), e.yes(), e.yes());
        let owner = other(who);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let vampire = g.put("Rakish Heir", owner);
        let mask = g.put("Mask of Avacyn", who);
        let olivia = g.put("Olivia Voldaren", who);
        let cultists = [P0, P1].map(|p| g.put("Skirsdag Cultist", p));
        let spells: Vec<Vec<ObjectId>> = [P0, P1].iter()
            .map(|&p| ["Lightning Bolt", "Giant Growth", "Doom Blade"].iter().map(|n| g.hand(n, p)).collect()).collect();
        for p in [P0, P1] { g.library("Forest", p, 3); }
        g.start();
        if by_olivia {
            g.mana(who, &[(ManaType::Black, 5)]);
            g.activate(who, olivia, 1, &[obj(vampire)]);
            g.resolve_top();
        } else {
            g.cast_new(who, "Traitorous Blood", &[obj(vampire)]);
            g.resolve_top();
        }
        assert_eq!(g.controller(vampire), who);
        if masked {
            g.mana(who, &[(ManaType::Colorless, 3)]);
            g.activate(who, mask, 0, &[obj(vampire)]);
            g.resolve_top();
        }
        if home && by_olivia { g.cast_new(owner, "Lightning Bolt", &[obj(olivia)]); g.resolve_top(); }
        if home && !by_olivia { g.next_main(); }
        let controller = if home { owner } else { who };
        assert_eq!((g.controller(vampire), g.controller(mask)), (controller, who), "{}", g.log());
        assert_eq!(g.state.get_object(mask).unwrap().attached_to, masked.then_some(vampire), "it stays on it\n{}", g.log());
        assert_eq!(g.pt(vampire), if masked { (3, 4) } else { (2, 2) });
        for asks in [P0, P1] {
            let mut g = g.clone();
            g.give_priority(asks);
            g.mana(asks, &[(ManaType::Red, 2), (ManaType::Green, 1), (ManaType::Black, 2)]);
            let may = !masked || asks == controller;
            for &spell in &spells[at(asks)] {
                let aims = g.casts(asks, spell).iter()
                    .any(|a| matches!(a, Action::CastSpell { targets, .. } if targets.contains(&obj(vampire))));
                assert_eq!(aims, may, "p{} and {}", asks.0, g.state.obj_name(spell));
            }
            let aims = g.activations(cultists[at(asks)], 0).iter()
                .any(|a| matches!(a, Action::ActivateAbility { targets, .. } if targets.contains(&obj(vampire))));
            assert_eq!(aims, may, "p{} and the Cultist", asks.0);
        }
    });
}

// --------------------------------------------------------- Maw of the Mire

/// Maw of the Mire, 2011-09-22: "If the targeted land is an illegal target by
/// the time Maw of the Mire resolves, it won't resolve and none of its
/// effects will occur. You won't gain 4 life."
#[test]
fn every_maw_of_the_mire_whose_land_is_gone_gains_nobody_life() {
    let reg = cards();
    every("Maw of the Mire cast by either player at a land of either player, sacrificed in response, destroyed by another in \
           response, returned to its owner's hand, or still there", |e| {
        let (who, lands) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
        let goes = e.one(&["stays", "sacrificed", "destroyed", "returned"]);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let land = g.put("Ghost Quarter", lands);
        let another = g.put("Ghost Quarter", other(who));
        let spare = g.put("Forest", other(lands));
        g.start();
        let maw = g.cast_new(who, "Maw of the Mire", &[obj(land)]);
        match goes {
            "stays" => {}
            "sacrificed" => g.activate_quarter(lands, land, spare),
            "destroyed" => g.activate_quarter(other(who), another, land),
            _ => {
                let bolt = g.cast_new(who, "Lightning Bolt", &[Target::Player(who)]);
                let mist = g.hand("Lost in the Mist", other(who));
                g.cast_asked(other(who), mist, &[vec![obj(bolt)], vec![obj(land)]]);
                g.resolve_top();
                assert_eq!(g.zone(land), Some(Zone::Hand));
            }
        }
        assert_eq!(g.state.stack.len(), 1);
        let mut want = g.table();
        g.resolve_top();
        want.moved(maw, Zone::Graveyard, who);
        if goes == "stays" {
            want.moved(land, Zone::Graveyard, lands);
            want.life[at(who)] += 4;
        }
        g.table().is(&want, &g, "after Maw of the Mire");
    });
}

// ---------------------------------------------------- Mayor of Avabruck

/// A 2/2 that is both a Werewolf and a Wolf, which no card of the pool is.
struct WolfWerewolf;

impl CardBehavior for WolfWerewolf {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Wolf Werewolf".into(),
            cost: Some(ManaCost::new(vec![ManaSymbol::Colored(Color::Green)])),
            card_types: vec![CardType::Creature],
            subtypes: vec!["Wolf".into(), "Werewolf".into()],
            power: Some(2),
            toughness: Some(2),
            ..Default::default()
        }
    }
}

/// Mayor of Avabruck, 2025-01-24: "A creature that is both a Werewolf and a
/// Wolf will only get +1/+1 from Howlpack Alpha's first ability." The
/// creature is a card registered beside the pool's; the pool's own Wolves,
/// Werewolves and others get what it says too.
#[test]
fn every_wolf_and_werewolf_gets_one_and_one_from_each_howlpack_alpha_and_once_for_being_both() {
    let mut with_both = CardRegistry::with_all_cards();
    with_both.register(Box::new(WolfWerewolf));
    let reg = Rc::new(with_both);
    const CREATURES: [(&str, (i32, i32), bool); 4] = [("Wolf Werewolf", (2, 2), true), ("Darkthicket Wolf", (2, 2), true),
        ("Villagers of Estwald", (2, 3), true), ("Grizzly Bears", (2, 2), false)];
    every("none to three Howlpack Alphas of each player beside a creature of either player that is a Wolf and a Werewolf, a \
           Wolf, a Werewolf, or neither", |e| {
        let (who, mine, theirs) = (e.one(&[P0, P1]), e.of(4), e.of(4));
        let (name, printed, counts) = e.one(&CREATURES);
        let mut g = Game::new(&reg, Step::PrecombatMain, P0);
        let creature = g.put(name, who);
        let alphas: Vec<ObjectId> = (0..mine).map(|_| g.put_back_up("Mayor of Avabruck", who)).collect();
        for _ in 0..theirs { g.put_back_up("Mayor of Avabruck", other(who)); }
        g.start();
        let more = if counts { mine as i32 } else { 0 };
        assert_eq!(g.pt(creature), (printed.0 + more, printed.1 + more), "{name} beside {mine}");
        // Each Alpha is a Werewolf: it gets one of each other.
        for &alpha in &alphas { assert_eq!(g.pt(alpha), (3 + mine as i32 - 1, 3 + mine as i32 - 1)); }
    });
}

// ---------------------------------------------------------- Memory's Journey

impl Game {
    /// Memory's Journey cast at `target` and these cards of their graveyard.
    fn cast_journey(&mut self, who: PlayerId, journey: ObjectId, target: PlayerId, picks: &[ObjectId]) {
        self.give_priority(who);
        self.mana(who, &[(ManaType::Green, 1)]);
        if self.zone(journey) == Some(Zone::Hand) { self.mana(who, &[(ManaType::Blue, 1), (ManaType::Colorless, 1)]); }
        self.cast(who, journey, &[Target::Player(target)]);
        if self.state.awaiting_action.is_some() {
            self.pick(who, &picks.iter().map(|&c| obj(c)).collect::<Vec<_>>());
        } else {
            assert!(picks.is_empty(), "nothing is asked for\n{}", self.log());
        }
        assert_eq!(self.zone(journey), Some(Zone::Stack));
    }
}

/// Memory's Journey, 2011-09-22: "Any of the targeted cards that are illegal
/// targets by the time Memory's Journey resolves aren't shuffled into their
/// owner's library." And: "If no cards were targeted by Memory's Journey or
/// if all the targeted cards are illegal targets by the time Memory's Journey
/// resolves, the targeted player will still shuffle their library." A
/// shuffle is seen by the game's random numbers it draws on.
#[test]
fn every_memorys_journey_shuffles_the_cards_that_are_still_there_and_the_library_with_none() {
    let reg = cards();
    every("Memory's Journey cast by either player at either player from hand or with flashback, none to three of the four cards \
           of that graveyard named, any of those named exiled in response", |e| {
        let (who, target, flashback) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let buried: Vec<ObjectId> = ["Forest", "Grizzly Bears", "Divination", "Sol Ring"].iter().map(|n| g.graveyard(n, target)).collect();
        let deck = g.library("Island", target, 3);
        let theirs = g.library("Island", other(target), 3);
        let journey = if flashback { g.graveyard("Memory's Journey", who) } else { g.hand("Memory's Journey", who) };
        g.start();
        let named = buried[..e.of(4)].to_vec();
        let exiled: Vec<ObjectId> = e.some(&named);
        g.cast_journey(who, journey, target, &named);
        for &card in &exiled {
            g.cast_new(other(who), "Purify the Grave", &[obj(card)]);
            g.resolve_top();
            assert_eq!(g.zone(card), Some(Zone::Exile));
        }
        let random = g.state.rng_state;
        let mut want = g.table();
        g.resolve_top();
        want.moved(journey, if flashback { Zone::Exile } else { Zone::Graveyard }, who);
        let mut library = deck.clone();
        for &card in &named {
            if !exiled.contains(&card) { want.moved(card, Zone::Library, target); library.push(card); }
        }
        g.table().is(&want, &g, "after Memory's Journey");
        let mut order = g.state.get_player(target).library_order.clone();
        order.sort();
        library.sort();
        assert_eq!(order, library, "each card is in it once");
        assert_ne!(g.state.rng_state, random, "it is shuffled");
        assert_eq!(g.state.get_player(other(target)).library_order, theirs, "the other library is not touched");
    });
}

/// Memory's Journey, 2011-09-22: "If the player is an illegal target by the
/// time Memory's Journey resolves, the spell will have no effect, even if the
/// cards are still legal targets. This is because a spell can't make an
/// illegal target (the player) perform any actions (such as shuffling their
/// library)." No card of the pool gives a player hexproof at instant speed:
/// a Witchbane Orb is put onto the battlefield by hand.
#[test]
fn every_memorys_journey_whose_player_is_an_illegal_target_does_nothing() {
    let reg = cards();
    every("Memory's Journey cast by either player at either player and none to three cards of that graveyard, from hand or with \
           flashback; a Witchbane Orb of either player come in response, or none", |e| {
        let (who, target, flashback, picks) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.yes(), e.of(4));
        let orb = e.one(&[None, Some(P0), Some(P1)]);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let buried: Vec<ObjectId> = ["Forest", "Grizzly Bears", "Divination"].iter().map(|n| g.graveyard(n, target)).collect();
        let deck = g.library("Island", target, 3);
        let journey = if flashback { g.graveyard("Memory's Journey", who) } else { g.hand("Memory's Journey", who) };
        g.start();
        g.cast_journey(who, journey, target, &buried[..picks]);
        if let Some(p) = orb { g.put("Witchbane Orb", p); }
        let random = g.state.rng_state;
        let mut want = g.table();
        g.resolve_top();
        want.moved(journey, if flashback { Zone::Exile } else { Zone::Graveyard }, who);
        // "Spells or abilities your opponents control": one's own Orb does
        // not make one an illegal target of one's own spell.
        let illegal = orb == Some(target) && who != target;
        if !illegal { for &card in &buried[..picks] { want.moved(card, Zone::Library, target); } }
        g.table().is(&want, &g, "after Memory's Journey");
        assert_eq!(g.state.rng_state == random, illegal, "shuffled exactly if the player is a legal target");
        if illegal { assert_eq!(g.state.get_player(target).library_order, deck); }
    });
}

/// Memory's Journey, 2011-09-22: "If you cast Memory's Journey with
/// flashback, it won't be in the graveyard when you choose targets. It can't
/// target itself." And: "You don't have to target any cards when you cast
/// Memory's Journey, but you must target a player."
#[test]
fn every_memorys_journey_targets_a_player_and_none_to_three_cards_and_never_itself() {
    let reg = cards();
    every("Memory's Journey of either player, from hand or with flashback, with none to four other cards in their graveyard and \
           none to four in the other's", |e| {
        let (who, flashback, mine, theirs) = (e.one(&[P0, P1]), e.yes(), e.of(5), e.of(5));
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let journey = if flashback { g.graveyard("Memory's Journey", who) } else { g.hand("Memory's Journey", who) };
        let mut buried = [vec![], vec![]];
        for _ in 0..mine { buried[at(who)].push(obj(g.graveyard("Forest", who))); }
        for _ in 0..theirs { buried[at(other(who))].push(obj(g.graveyard("Forest", other(who)))); }
        g.start();
        g.mana(who, &[(ManaType::Green, 1)]);
        if !flashback { g.mana(who, &[(ManaType::Blue, 1), (ManaType::Colorless, 1)]); }
        let mut aims: Vec<Vec<Target>> = g.casts(who, journey).into_iter()
            .map(|a| if let Action::CastSpell { targets, .. } = a { targets } else { unreachable!() }).collect();
        aims.sort();
        assert_eq!(aims, vec![vec![Target::Player(P0)], vec![Target::Player(P1)]], "it must target a player");
        for target in [P0, P1] {
            let mut g = g.clone();
            g.cast(who, journey, &[Target::Player(target)]);
            let there = &buried[at(target)];
            if there.is_empty() {
                assert!(g.state.awaiting_action.is_none(), "there is nothing else to target");
            } else {
                let (options, min, max) = g.slot(who);
                assert_eq!((&options, min, max), (there, 0, there.len().min(3)), "it is not among them, and none need be named");
                g.pick(who, &[]);
            }
            assert_eq!(g.state.get_object(journey).unwrap().targets, vec![Target::Player(target)]);
        }
    });
}

// -------------------------------------------------------- Mentor of the Meek

/// Mentor of the Meek, 2025-01-24: "If a creature enters with +1/+1 counters
/// or a continuous effect such as that of Wedding Festivity will apply to the
/// creature on the battlefield, those effects apply when checking to see if
/// Mentor of the Meek's ability will trigger." Glorious Anthem, Heartless
/// Summoning, Dearly Departed, morbid and Unbreathing Horde's own counters
/// stand for them.
#[test]
fn every_creature_is_seen_by_mentor_of_the_meek_with_the_power_it_has_on_the_battlefield() {
    let reg = cards();
    // The name, its power, whether it is a Human, its counters from morbid.
    const CREATURES: [(&str, i32, bool, i32); 8] = [("Selfless Cathar", 1, true, 0), ("Grizzly Bears", 2, false, 0),
        ("Slayer of the Wicked", 3, true, 0), ("Kalonian Tusker", 3, false, 0), ("Doomed Traveler", 1, true, 0),
        ("Somberwald Spider", 2, false, 2), ("Unbreathing Horde", 0, false, 0), ("Splinterfright", 0, false, 0)];
    every("eight creature spells of power none to three, two of a counted power and one with morbid, cast by either player beside \
           their Mentor of the Meek, none to two Glorious Anthems, a Heartless Summoning or none, a Dearly Departed in their \
           graveyard or none, and one to three Zombie cards there, after a creature died that turn or not", |e| {
        let who = e.one(&[P0, P1]);
        let (name, power, human, morbid) = e.one(&CREATURES);
        let (anthems, heartless, departed, zombies, died) = (e.of(3) as i32, e.yes(), e.yes(), e.of(3) as i32 + 1, e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let mentor = g.put("Mentor of the Meek", who);
        for _ in 0..anthems { g.put("Glorious Anthem", who); }
        if heartless { g.put("Heartless Summoning", who); }
        if departed { g.graveyard("Dearly Departed", who); }
        for _ in 0..zombies { g.graveyard("Walking Corpse", who); }
        let bears = g.put("Grizzly Bears", other(who));
        let spell = g.hand(name, who);
        g.start();
        if died {
            g.cast_new(who, "Doom Blade", &[obj(bears)]);
            g.resolve_top();
        }
        add_mana_for(&mut g.state, &reg, name, who);
        g.cast(who, spell, &[]);
        g.state.get_player_mut(who).mana_pool.mana.clear();
        // Slayer of the Wicked's own trigger finds nothing to aim at.
        g.resolve_top();
        g.order_triggers();
        let counters = match name {
            "Unbreathing Horde" => zombies,
            _ => (if died { morbid } else { 0 }) + i32::from(human && departed),
        };
        let own = if name == "Splinterfright" { zombies + i32::from(departed) } else { power };
        let there = own + counters + anthems - i32::from(heartless);
        let sees = g.triggers().iter().filter(|&&t| t == mentor).count();
        assert_eq!(sees, usize::from(there <= 2), "{name} of power {there}\n{}", g.log());
        if g.on_battlefield(spell) { assert_eq!(g.pt(spell).0, there); }
    });
}

/// Mentor of the Meek, 2025-01-24: "Mentor of the Meek's ability checks the
/// power of the other creature only as it enters. If that creature's power is
/// 2 or less, the ability will trigger. Once the ability triggers, raising
/// that creature's power above 2 won't affect that ability. Similarly,
/// reducing the creature's power to 2 or less after it enters won't cause the
/// ability to trigger." And: "While resolving the triggered ability of Mentor
/// of the Meek, you can't pay {1} multiple times to draw more than one card."
#[test]
fn every_mentor_of_the_meek_reads_the_power_once_and_is_paid_once() {
    let reg = cards();
    every("a creature of power 1 to 4 cast by either player beside their Mentor of the Meek, left alone, raised by 3 or taken 4 \
           from before the ability resolves; none to four mana to pay with; paid and not", |e| {
        let who = e.one(&[P0, P1]);
        let (name, power) = e.one(&[("Selfless Cathar", 1), ("Grizzly Bears", 2), ("Kalonian Tusker", 3), ("Grizzled Outcasts", 4)]);
        let change = e.one(&["none", "raised", "reduced"]);
        let mana = e.of(5) as u32;
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let mentor = g.put("Mentor of the Meek", who);
        let deck = g.library("Island", who, 4);
        g.start();
        let creature = g.cast_new(who, name, &[]);
        g.resolve_top();
        let triggered = power <= 2;
        assert_eq!(g.triggers(), if triggered { vec![mentor] } else { vec![] });
        match change {
            "raised" => { g.cast_new(who, "Giant Growth", &[obj(creature)]); g.resolve_top(); }
            "reduced" => { g.cast_new(other(who), "Hysterical Blindness", &[]); g.resolve_top(); }
            _ => {}
        }
        assert_eq!(g.pt(creature).0, power + match change { "raised" => 3, "reduced" => -4, _ => 0 });
        assert_eq!(g.triggers(), if triggered { vec![mentor] } else { vec![] }, "a change of power triggers nothing and undoes nothing");
        let mut drawn = 0;
        g.mana(who, &[(ManaType::Colorless, mana)]);
        let total = |g: &Game| g.state.get_player(who).mana_pool.mana.values().sum::<u32>();
        if triggered {
            g.resolve_top();
            if mana > 0 {
                assert!(matches!(g.prompt(), (p, ResolutionChoiceKind::YesNo { .. } | ResolutionChoiceKind::PayOrNot { .. }) if p == who));
                let pays = e.yes();
                g.answer(ResolvedChoice::YesNoDecision(pays));
                if pays { drawn = 1; }
            }
        }
        // Asked once, whatever mana is left.
        assert!(g.state.awaiting_action.is_none() && g.state.stack.is_empty(), "{:?}", g.state.awaiting_action);
        assert_eq!(total(&g), mana - drawn, "{{1}} is paid once");
        assert_eq!(g.cards_in(Zone::Hand, who), deck[..drawn as usize]);
        assert_eq!(g.state.get_player(who).library_order, deck[drawn as usize..]);
    });
}

// ------------------------------------------------------ Mirror-Mad Phantasm

/// Mirror-Mad Phantasm, 2011-09-22: "You can only activate the ability if you
/// control Mirror-Mad Phantasm, even if you don't own it."
#[test]
fn every_mirror_mad_phantasm_is_activated_by_its_controller_alone() {
    let reg = cards();
    every("a Mirror-Mad Phantasm owned by either player, on the battlefield under its owner or under the other player, who took \
           it with Traitorous Blood, or in its owner's hand, graveyard, library or exile; at each player's priority", |e| {
        let (owner, place, asks) = (e.one(&[P0, P1]),
            e.one(&["its owner's", "taken", "hand", "graveyard", "library", "exile"]), e.one(&[P0, P1]));
        let taker = other(owner);
        let mut g = Game::new(&reg, Step::PrecombatMain, taker);
        let phantasm = match place {
            "hand" => g.hand("Mirror-Mad Phantasm", owner),
            "library" => g.library("Mirror-Mad Phantasm", owner, 1)[0],
            _ => g.put("Mirror-Mad Phantasm", owner),
        };
        if place == "graveyard" { g.state.move_object(phantasm, Zone::Graveyard, &reg); }
        if place == "exile" { g.state.move_object(phantasm, Zone::Exile, &reg); }
        g.library("Island", owner, 2);
        g.start();
        if place == "taken" {
            g.cast_new(taker, "Traitorous Blood", &[obj(phantasm)]);
            g.resolve_top();
            assert_eq!(g.controller(phantasm), taker);
        }
        g.give_priority(asks);
        g.mana(P0, &[(ManaType::Blue, 2)]);
        g.mana(P1, &[(ManaType::Blue, 2)]);
        let may = match place { "its owner's" => asks == owner, "taken" => asks == taker, _ => false };
        assert_eq!(!g.activations(phantasm, 0).is_empty(), may, "p{} asks of one {place}", asks.0);
        if may {
            g.activate(asks, phantasm, 0, &[]);
            g.resolve_top();
            // It is the owner who shuffles, reveals and puts it there.
            assert_eq!((g.zone(phantasm), g.controller(phantasm)), (Some(Zone::Battlefield), owner), "{}", g.log());
        }
    });
}

/// Mirror-Mad Phantasm, 2011-09-22: "If no card named Mirror-Mad Phantasm is
/// revealed (possibly because it was a card copying Mirror-Mad Phantasm or it
/// was a token), all cards from that library will be put into their owner's
/// graveyard." And: "If another creature (such as Necrotic Ooze) gains
/// Mirror-Mad Phantasm's activated ability, its owner reveals cards until
/// they reveal a card named Mirror-Mad Phantasm": Evil Twin and a token of
/// Cackling Counterpart have it here.
#[test]
fn every_phantasm_shuffled_in_is_looked_for_by_name_whatever_was_shuffled_in() {
    let reg = cards();
    let cards_revealed: std::cell::RefCell<BTreeMap<(&str, usize, bool), std::collections::BTreeSet<usize>>> = Default::default();
    every("Mirror-Mad Phantasm's ability, activated by either player on the card, on a token copy of it and on an Evil Twin \
           that is a copy of it, with none to three other cards in the library and a Phantasm among them or not, for each of \
           twenty-four random numbers", |e| {
        let who = e.one(&[P0, P1]);
        let what = e.one(&["the card", "a token", "an Evil Twin"]);
        let (others, another, seed) = (e.of(4), e.yes(), e.of(24) as u64);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        // The one that is copied is the other player's.
        let model = g.put("Mirror-Mad Phantasm", if what == "the card" { who } else { other(who) });
        let deck = g.library("Island", who, others);
        let second = another.then(|| g.library("Mirror-Mad Phantasm", who, 1)[0]);
        let theirs = g.library("Island", other(who), 2);
        g.start();
        let it = match what {
            "the card" => model,
            "a token" => {
                g.state.get_object_mut(model).unwrap().controller = who;
                g.state.get_object_mut(model).unwrap().base_controller = who;
                g.cast_new(who, "Cackling Counterpart", &[obj(model)]);
                g.resolve_top();
                g.tokens(who)[0]
            }
            _ => {
                let twin = g.cast_new(who, "Evil Twin", &[]);
                g.resolve_top();
                g.choose(obj(model));
                assert_eq!(g.state.name_of(twin, &reg), "Mirror-Mad Phantasm");
                twin
            }
        };
        g.state.rng_state = seed;
        g.mana(who, &[(ManaType::Blue, 2)]);
        g.activate(who, it, 0, &[]);
        g.resolve_top();
        // The cards named Mirror-Mad Phantasm in the library after the shuffle.
        let named: Vec<ObjectId> = second.into_iter().chain((what == "the card").then_some(it)).collect();
        let mut library = deck.clone();
        library.extend(second);
        if what != "a token" { library.push(it); }
        let found: Vec<ObjectId> = named.iter().copied().filter(|&c| g.on_battlefield(c)).collect();
        assert_eq!(found.len(), usize::from(!named.is_empty()), "one is found if there is one\n{}", g.log());
        if let Some(&f) = found.first() { assert_eq!(g.controller(f), who); }
        let left = g.state.get_player(who).library_order.clone();
        let graveyard: Vec<ObjectId> = g.cards_in(Zone::Graveyard, who).into_iter().filter(|c| library.contains(c)).collect();
        assert!(graveyard.iter().all(|c| !named.contains(c)), "the first of them ends it");
        if named.is_empty() { assert!(left.is_empty(), "all of it is revealed\n{}", g.log()); }
        let mut all: Vec<ObjectId> = found.iter().chain(&left).chain(&graveyard).copied().collect();
        all.sort();
        library.sort();
        assert_eq!(all, library, "each card of it is in one of the three places\n{}", g.log());
        if what == "a token" { assert!(g.state.get_object(it).is_none(), "the token is gone"); }
        assert_eq!(g.state.get_player(other(who)).library_order, theirs);
        cards_revealed.borrow_mut().entry((what, others, another)).or_default().insert(graveyard.len());
    });
    // The shuffle is one: each number of cards over the Phantasm comes up.
    for ((what, others, another), over) in cards_revealed.borrow().iter() {
        let rest = others + usize::from(*what == "an Evil Twin");
        let want: Vec<usize> = match (*what, another) {
            ("the card", _) | (_, true) => (0..=rest).collect(),
            _ => vec![rest],
        };
        // Of two Phantasms among the cards the first ends it.
        assert_eq!(over.iter().copied().collect::<Vec<_>>(), want, "{what}, {others} other cards, another Phantasm: {another}");
    }
}

/// The last of those rulings' "its owner reveals cards" where the owner is not
/// who activated it: "This creature's owner shuffles it into their library. If
/// that player does, they reveal cards [...]. The player puts that card onto
/// the battlefield and all other cards revealed this way into their
/// graveyard."
#[test]
fn every_copy_of_a_phantasm_is_shuffled_in_and_looked_for_by_its_owner_whoever_activates_it() {
    let reg = cards();
    every("a Mirror-Mad Phantasm, an Evil Twin that is a copy of one and a token copy of one, owned by either player, whose \
           ability is activated in the other player's turn, by its owner or by that player, who took it with Traitorous Blood; \
           none to three other cards and a Phantasm or none in its owner's library; for each of eight random numbers", |e| {
        let (owner, taken) = (e.one(&[P0, P1]), e.yes());
        let what = e.one(&["the card", "an Evil Twin", "a token"]);
        let (others, another, seed) = (e.of(4), e.yes(), e.of(8) as u64);
        let taker = other(owner);
        let mut g = Game::new(&reg, Step::PrecombatMain, owner);
        let model = g.put("Mirror-Mad Phantasm", if what == "an Evil Twin" { taker } else { owner });
        let deck = g.library("Island", owner, others);
        let second = another.then(|| g.library("Mirror-Mad Phantasm", owner, 1)[0]);
        g.library("Island", taker, 5);
        g.start();
        let it = match what {
            "the card" => model,
            "an Evil Twin" => {
                let twin = g.cast_new(owner, "Evil Twin", &[]);
                g.resolve_top();
                g.choose(obj(model));
                twin
            }
            _ => {
                g.cast_new(owner, "Cackling Counterpart", &[obj(model)]);
                g.resolve_top();
                g.tokens(owner)[0]
            }
        };
        g.next_main();
        if taken {
            g.cast_new(taker, "Traitorous Blood", &[obj(it)]);
            g.resolve_top();
        }
        let by = if taken { taker } else { owner };
        assert_eq!((g.controller(it), g.state.active_player), (by, taker));
        let theirs = (g.state.get_player(taker).library_order.clone(), g.cards_in(Zone::Graveyard, taker));
        g.state.rng_state = seed;
        g.give_priority(by);
        g.mana(by, &[(ManaType::Blue, 2)]);
        g.activate(by, it, 0, &[]);
        g.resolve_top();
        let mut library = deck.clone();
        library.extend(second);
        if what != "a token" { library.push(it); }
        let named: Vec<ObjectId> = second.into_iter().chain((what == "the card").then_some(it)).collect();
        let found: Vec<ObjectId> = library.iter().copied().filter(|&c| g.on_battlefield(c)).collect();
        assert_eq!(found.len(), usize::from(!named.is_empty()), "one is found if there is one\n{}", g.log());
        for &f in &found { assert!(named.contains(&f) && g.controller(f) == owner, "its owner puts it there\n{}", g.log()); }
        let left = g.state.get_player(owner).library_order.clone();
        if named.is_empty() { assert!(left.is_empty(), "all of it is revealed\n{}", g.log()); }
        let mut all: Vec<ObjectId> = g.cards_in(Zone::Graveyard, owner).into_iter().filter(|c| library.contains(c))
            .chain(found).chain(left).collect();
        all.sort();
        library.sort();
        assert_eq!(all, library, "each card of its owner's library is in one of the three places\n{}", g.log());
        assert_eq!((g.state.get_player(taker).library_order.clone(), g.cards_in(Zone::Graveyard, taker)), theirs,
            "nothing of the other player's is touched");
    });
}

// ---------------------------------------------------- Moldgraf Monstrosity

/// Moldgraf Monstrosity, 2011-09-22: "If Moldgraf Monstrosity's ability can't
/// exile it (perhaps because it's not still in the graveyard when the ability
/// resolves), the two creature cards are still returned to the battlefield."
#[test]
fn every_moldgraf_monstrosity_returns_two_creature_cards_whether_or_not_it_is_exiled() {
    let reg = cards();
    let pairs: std::cell::RefCell<BTreeMap<usize, std::collections::BTreeSet<Vec<usize>>>> = Default::default();
    every("Moldgraf Monstrosity of either player, or a token copy of one, dying with none to four other creature cards in the \
           graveyard; exiled from there in response, shuffled into the library in response, or still there; for each of twenty \
           random numbers", |e| {
        let who = e.one(&[P0, P1]);
        let what = e.one(&["still there", "exiled", "shuffled in", "a token"]);
        let (there, seed) = (e.of(5), e.of(20) as u64);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let mut monstrosity = g.put("Moldgraf Monstrosity", who);
        let names = ["Grizzly Bears", "Walking Corpse", "Goblin Piker", "Savannah Lions"];
        let cards: Vec<ObjectId> = names[..there].iter().map(|n| g.graveyard(n, who)).collect();
        // Neither a card that is no creature nor the other player's is returned.
        g.graveyard("Divination", who);
        g.graveyard("Grizzly Bears", other(who));
        g.library("Island", who, 2);
        g.start();
        if what == "a token" {
            g.cast_new(who, "Cackling Counterpart", &[obj(monstrosity)]);
            g.resolve_top();
            monstrosity = g.tokens(who)[0];
        }
        g.cast_new(other(who), "Doom Blade", &[obj(monstrosity)]);
        g.resolve_top();
        assert_eq!(g.triggers(), vec![monstrosity]);
        match what {
            "exiled" => { g.cast_new(other(who), "Purify the Grave", &[obj(monstrosity)]); g.resolve_top(); }
            "shuffled in" => {
                let journey = g.hand("Memory's Journey", other(who));
                g.cast_journey(other(who), journey, who, &[monstrosity]);
                g.resolve_top();
                assert_eq!(g.zone(monstrosity), Some(Zone::Library));
            }
            _ => {}
        }
        g.state.rng_state = seed;
        let mut want = g.table();
        g.resolve_top();
        if what == "still there" { want.moved(monstrosity, Zone::Exile, who); }
        let back: Vec<ObjectId> = cards.iter().copied().filter(|&c| g.on_battlefield(c)).collect();
        assert_eq!(back.len(), there.min(2), "{what}\n{}", g.log());
        for &c in &back {
            want.moved(c, Zone::Battlefield, who);
            let printed = reg.card_data(reg.get_id_by_name(&want.things[&c].name).unwrap()).unwrap();
            want.at(c).pt = Some((printed.power.unwrap(), printed.toughness.unwrap()));
        }
        g.table().is(&want, &g, "after the Monstrosity's ability");
        pairs.borrow_mut().entry(there).or_default()
            .insert(back.iter().map(|b| cards.iter().position(|c| c == b).unwrap()).collect());
    });
    for (n, sets) in pairs.borrow().iter() {
        assert_eq!(sets.len(), if *n < 2 { 1 } else { n * (n - 1) / 2 }, "of {n} cards, at random: {sets:?}");
    }
}

/// Moldgraf Monstrosity, 2011-09-22: "If two Moldgraf Monstrosities die
/// simultaneously, the first ability to resolve could return the other
/// Moldgraf Monstrosity to the battlefield. If it does, the second Moldgraf
/// Monstrosity's ability won't exile it but it will return two more creature
/// cards to the battlefield."
#[test]
fn every_second_monstrosity_the_first_returned_stays_and_its_ability_returns_two_more() {
    let reg = cards();
    let seen: std::cell::RefCell<BTreeMap<usize, [usize; 2]>> = Default::default();
    every("two Moldgraf Monstrosities of either player dying at once to Blasphemous Act with none to four other creature cards in \
           their graveyard, for each of thirty random numbers", |e| {
        let (who, there, seed) = (e.one(&[P0, P1]), e.of(5), e.of(30) as u64);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let two = [g.put("Moldgraf Monstrosity", who), g.put("Moldgraf Monstrosity", who)];
        let cards: Vec<ObjectId> = (0..there).map(|_| g.graveyard("Grizzly Bears", who)).collect();
        g.start();
        g.state.rng_state = seed;
        g.cast_new(who, "Blasphemous Act", &[]);
        g.resolve_top();
        g.order_triggers();
        assert_eq!(g.triggers().len(), 2, "{}", g.log());
        let first = *g.triggers().last().unwrap();
        let second = if first == two[0] { two[1] } else { two[0] };
        g.resolve_top();
        assert_eq!(g.zone(first), Some(Zone::Exile), "the first exiles itself");
        // The other one was in the graveyard with the rest: any two of them.
        let returned = |g: &Game| cards.iter().chain([&second]).filter(|&&c| g.on_battlefield(c)).count();
        assert_eq!(returned(&g), (there + 1).min(2), "{}", g.log());
        let other_is_back = g.on_battlefield(second);
        g.resolve_top();
        assert_eq!(g.zone(second), Some(if other_is_back { Zone::Battlefield } else { Zone::Exile }), "{}", g.log());
        // Two more of what is left: with the second one back, one of the
        // other cards was returned with it, and else two were.
        let bears = cards.iter().filter(|&&c| g.on_battlefield(c)).count();
        let first_took = if other_is_back { there.min(1) } else { there.min(2) };
        assert_eq!(bears, first_took + (there - first_took).min(2), "{}", g.log());
        assert!(g.state.stack.is_empty());
        seen.borrow_mut().entry(there).or_default()[usize::from(other_is_back)] += 1;
    });
    for (there, [not, back]) in seen.borrow().iter() {
        assert!(*back > 0 && (*not > 0 || *there < 2), "{there} others: back {back} times, not {not}");
    }
}

// -------------------------------------------------------- Moment of Heroism

/// Moment of Heroism, 2019-07-12: "Multiple instances of lifelink on the same
/// creature are redundant."
#[test]
fn every_creature_given_lifelink_many_times_gains_its_damage_once() {
    let reg = cards();
    every("none to four Moments of Heroism on a creature of either player that attacks, not blocked or blocked, or that blocks", |e| {
        let (who, times, role) = (e.one(&[P0, P1]), e.of(5) as i32, e.one(&["attacks", "is blocked", "blocks"]));
        let active = if role == "blocks" { other(who) } else { who };
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let bears = g.put("Grizzly Bears", who);
        let gargoyle = ready_creature(&mut g.state, other(who), 0, 1000);
        g.start();
        for _ in 0..times {
            g.cast_new(who, "Moment of Heroism", &[obj(bears)]);
            g.resolve_top();
        }
        let power = 2 + 2 * times;
        assert_eq!(g.pt(bears), (power, power));
        g.attack(&[if role == "blocks" { gargoyle } else { bears }]);
        let pair = if role == "is blocked" { (gargoyle, bears) } else { (bears, gargoyle) };
        g.block(&[pair][..usize::from(role != "attacks")]);
        g.advance_to(Step::EndCombat);
        let dealt = if role == "attacks" { 20 - g.life(other(who)) } else { g.table().at(gargoyle).damage as i32 };
        assert_eq!(dealt, power);
        assert_eq!(g.life(who), 20 + if times > 0 { power } else { 0 }, "{times} times lifelink\n{}", g.log());
    });
}

// ----------------------------------------------------------------- Moonmist

/// Moonmist, 2011-09-22: "Moonmist causes any double-faced Human to transform,
/// not just Werewolves."
#[test]
fn every_double_faced_human_and_no_other_permanent_is_transformed_by_moonmist() {
    let reg = cards();
    let two_faced = pool(&reg, |d| reg.has_back_face(reg.get_id_by_name(&d.name).unwrap()));
    let humans = std::cell::Cell::new(0);
    every("each double-faced card of the pool on either player's battlefield, either face up, as Moonmist cast by either player \
           resolves, beside a Human with one face", |e| {
        let (who, whose, card, back) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.one(&two_faced), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, P0);
        let it = if back { g.put_back_up(&card.name, whose) } else { g.put(&card.name, whose) };
        let traveler = g.put("Doomed Traveler", whose);
        g.start();
        let id = reg.get_id_by_name(&card.name).unwrap();
        let face = if back { reg.face_data_by_name(reg.printed_back_name(id).unwrap()).unwrap() } else { card.clone() };
        assert_eq!(g.state.name_of(it, &reg), face.name);
        let human = face.subtypes.iter().any(|t| t == "Human");
        g.cast_new(who, "Moonmist", &[]);
        g.resolve_top();
        assert_eq!(g.state.get_object(it).unwrap().is_transformed, back != human, "{}\n{}", face.name, g.log());
        assert!(!g.state.get_object(traveler).unwrap().is_transformed && g.on_battlefield(traveler));
        if human && !face.subtypes.iter().any(|t| t == "Werewolf") { humans.set(humans.get() + 1); }
    });
    assert!(humans.get() > 0, "Humans that are no Werewolves are among them");
}

/// Moonmist, 2011-09-22: "Whether or not a creature is a Werewolf or a Wolf is
/// checked only as combat damage is dealt. If the creature isn't a Werewolf
/// or a Wolf at that time, its combat damage will be prevented." "Moonmist
/// will prevent combat damage dealt by a creature that isn't a Werewolf or a
/// Wolf even if that creature wasn't on the battlefield (or was a Werewolf or
/// a Wolf) when Moonmist resolved." No card of the pool makes a creature a
/// Wolf or stops one being it, so that is granted and taken by hand.
#[test]
fn every_creature_that_is_no_werewolf_or_wolf_as_damage_is_dealt_deals_none_under_moonmist() {
    let reg = cards();
    every("a Bear, a Darkthicket Wolf and a Rampaging Werewolf of either player attacking, Moonmist cast by either player before \
           the attack, after it, or not at all; the Bear made a Wolf or a Werewolf as Moonmist resolves, as damage is dealt, both \
           times or never; a Viper come after Moonmist blocking the Wolf or not", |e| {
        let (who, by) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
        let when = e.one(&["before", "after", "never"]);
        let kind = e.one(&["Wolf", "Werewolf"]);
        let (as_it_resolves, as_damage_is_dealt, viper) = (e.yes(), e.yes(), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let bears = g.put("Grizzly Bears", who);
        let wolf = g.put("Darkthicket Wolf", who);
        let werewolf = g.put_back_up("Tormented Pariah", who);
        g.start();
        let is = |g: &mut Game, yes: bool| {
            let grants = &mut g.state.get_object_mut(bears).unwrap().subtypes;
            grants.clear();
            if yes { grants.push(kind.into()); }
            assert_eq!(g.state.has_subtype(bears, kind, &reg), yes);
        };
        let moonmist = |g: &mut Game| {
            g.cast_new(by, "Moonmist", &[]);
            is(g, as_it_resolves);
            g.resolve_top();
            is(g, false);
        };
        if when == "before" { moonmist(&mut g); }
        g.attack(&[bears, wolf, werewolf]);
        if when == "after" { moonmist(&mut g); }
        let blocker = viper.then(|| { let v = g.cast_new(other(who), "Ambush Viper", &[]); g.resolve_top(); v });
        g.block(&blocker.iter().map(|&v| (v, wolf)).collect::<Vec<_>>());
        is(&mut g, as_damage_is_dealt);
        g.advance_to(Step::EndCombat);
        let prevented = when != "never";
        let through = 6 + if viper { 0 } else { 2 } + if prevented && !as_damage_is_dealt { 0 } else { 2 };
        assert_eq!(g.life(other(who)), 20 - through, "Moonmist {when}\n{}", g.log());
        if let Some(v) = blocker {
            // The Viper, 2/1 with deathtouch, is no Wolf: it deals nothing.
            assert!(!g.on_battlefield(v), "the Wolf deals its damage");
            assert_eq!(g.on_battlefield(wolf), prevented, "{}", g.log());
        }
    });
}

// --------------------------------------------------------- Morkrut Banshee

/// Morkrut Banshee, 2020-08-07: "Morkrut Banshee's morbid ability triggers
/// only once, not once for each creature that has died this turn. If no
/// creatures have died by the time it enters the battlefield, its ability
/// won't trigger at all." And: "If there are no other creatures on the
/// battlefield when the morbid ability triggers, the ability must target
/// Morkrut Banshee itself."
#[test]
fn every_morkrut_banshee_triggers_once_after_any_deaths_and_aims_at_itself_if_alone() {
    let reg = cards();
    every("Morkrut Banshee cast by either player after none to three creatures died that turn, one of them in response to it or \
           not, with none to two other creatures of either player there; each target there is", |e| {
        let who = e.one(&[P0, P1]);
        let deaths = e.of(4);
        let in_response = deaths > 0 && e.yes();
        let others: Vec<PlayerId> = (0..e.of(3)).map(|_| e.one(&[P0, P1])).collect();
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let dying: Vec<ObjectId> = (0..deaths).map(|n| g.put("Goblin Piker", if n % 2 == 0 { who } else { other(who) })).collect();
        let there: Vec<ObjectId> = others.iter().map(|&p| g.put("Fortress Crab", p)).collect();
        g.start();
        let kill = |g: &mut Game, id: ObjectId| { g.cast_new(who, "Lightning Bolt", &[obj(id)]); g.resolve_top(); };
        for &id in &dying[..deaths - usize::from(in_response)] { kill(&mut g, id); }
        let banshee = g.cast_new(who, "Morkrut Banshee", &[]);
        if in_response { kill(&mut g, dying[deaths - 1]); }
        g.resolve_top();
        if deaths == 0 {
            assert!(g.state.stack.is_empty() && g.state.awaiting_action.is_none(), "it does not trigger");
            return;
        }
        let want: Vec<ObjectId> = there.iter().copied().chain([banshee]).collect();
        let aim = e.one(&want);
        if g.state.awaiting_action.is_some() {
            let (p, ResolutionChoiceKind::ChooseTarget { mut options, optional, .. }) = g.prompt() else { panic!("{:?}", g.prompt()) };
            options.sort();
            let mut all: Vec<Target> = want.iter().map(|&id| obj(id)).collect();
            all.sort();
            assert_eq!((p, options, optional), (who, all, false), "it must target one of them");
            g.choose(obj(aim));
        } else {
            assert_eq!(want.len(), 1, "there is only itself");
        }
        assert_eq!(g.triggers(), vec![banshee], "once, for {deaths} deaths");
        let mut table = g.table();
        g.resolve_all();
        if aim == banshee {
            table.moved(banshee, Zone::Graveyard, who);
        } else {
            table.at(aim).pt = Some((1 - 4, 6 - 4));
        }
        g.table().is(&table, &g, "after the Banshee's ability");
    });
}

// ---------------------------------------- Murder of Crows and Rage Thrower

/// Murder of Crows, 2018-03-16: "If another creature dies at the same time as
/// Murder of Crows, its last ability triggers." Rage Thrower, 2011-09-22: "If
/// Rage Thrower dies at the same time as another creature, its ability will
/// trigger."
#[test]
fn every_murder_of_crows_and_rage_thrower_that_dies_with_others_triggers_for_each_of_them() {
    let reg = cards();
    every("one or two of Murder of Crows or of Rage Thrower, each of either player, dying to Blasphemous Act with none to three \
           other creatures, cards and tokens, of either player", |e| {
        let name = e.one(&["Murder of Crows", "Rage Thrower"]);
        let watchers: Vec<PlayerId> = (0..e.of(2) + 1).map(|_| e.one(&[P0, P1])).collect();
        let others: Vec<(PlayerId, bool)> = (0..e.of(4)).map(|_| (e.one(&[P0, P1]), e.yes())).collect();
        let mut g = Game::new(&reg, Step::PrecombatMain, P0);
        let theirs: Vec<ObjectId> = watchers.iter().map(|&p| g.put(name, p)).collect();
        for &(p, token) in &others {
            if token {
                g.state.create_token_with_subtypes("", p, 2, 2, vec![Color::Black], vec![CardType::Creature], vec![],
                    vec!["Zombie".into()], &reg);
            } else {
                g.put("Grizzly Bears", p);
            }
        }
        for p in [P0, P1] { g.library("Forest", p, 10); }
        g.start();
        g.cast_new(P0, "Blasphemous Act", &[]);
        g.resolve_top();
        // A player is asked for their triggers' order, and for each target.
        for _ in 0..40 {
            g.order_triggers();
            match g.state.awaiting_action.clone() {
                Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseTarget { options, .. }, .. }) => {
                    g.choose(options[0].clone());
                }
                _ => break,
            }
        }
        assert!(g.cards_in(Zone::Battlefield, P0).is_empty() && g.cards_in(Zone::Battlefield, P1).is_empty(), "all died\n{}", g.log());
        let died = watchers.len() + others.len();
        for &w in &theirs {
            assert_eq!(g.triggers().iter().filter(|&&t| t == w).count(), died - 1, "one for each other creature\n{}", g.log());
        }
    });
}

/// Murder of Crows, 2018-03-16: "You can't do anything in between drawing a
/// card and discarding a card, including casting or cycling the card you
/// drew." (That every draw is followed by the discard of a card of their
/// choice is `rules_in_force_3.rs`.)
#[test]
fn nothing_can_be_done_between_the_draw_and_the_discard_of_murder_of_crows() {
    let reg = cards();
    every("Murder of Crows of either player, in either player's turn, drawing an instant they could cast, a land they could play \
           or a creature with flash, with one to three cards in hand and mana for all of them; either player holding an \
           instant; each card discarded", |e| {
        let (who, active, held) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.of(3) + 1);
        let draws = e.one(&["Lightning Bolt", "Mountain", "Ambush Viper"]);
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        g.put("Murder of Crows", who);
        let bears = g.put("Grizzly Bears", other(who));
        let top = g.library(draws, who, 1)[0];
        let mut hand: Vec<ObjectId> = (0..held).map(|_| g.hand("Lightning Bolt", who)).collect();
        g.hand("Lightning Bolt", other(who));
        g.start();
        g.cast_new(active, "Doom Blade", &[obj(bears)]);
        g.resolve_top();
        for p in [P0, P1] { g.mana(p, &[(ManaType::Red, 3), (ManaType::Green, 3)]); }
        g.resolve_top();
        assert_eq!(g.prompt().0, who);
        g.answer(ResolvedChoice::YesNoDecision(true));
        hand.push(top);
        // Drawn, and the next anyone is asked is which card to discard:
        // nobody has priority, and nothing else is offered.
        assert_eq!(g.zone(top), Some(Zone::Hand));
        let (p, ResolutionChoiceKind::ChooseCardFromHand { mut cards, .. }) = g.prompt() else { panic!("{:?}", g.prompt()) };
        cards.sort();
        hand.sort();
        assert_eq!((p, &cards), (who, &hand));
        assert!(g.legal().actions.iter().all(|a| matches!(a, Action::ResolveChoice { .. } | Action::Concede)),
            "{:?}", g.legal().actions);
        let gone = e.one(&hand);
        let mut want = g.table();
        g.answer(ResolvedChoice::ChosenCard(gone));
        want.moved(gone, Zone::Graveyard, who);
        g.table().is(&want, &g, "one card is discarded");
    });
}

// ---------------------------------------------------------------- Nevermore

impl Game {
    /// Mana of every colour, more than anything costs.
    fn rich(&mut self, who: PlayerId) {
        for m in [ManaType::White, ManaType::Blue, ManaType::Black, ManaType::Red, ManaType::Green, ManaType::Colorless] {
            self.mana(who, &[(m, 20)]);
        }
    }
    /// The card name asked for is `name`, which is offered.
    fn name_card(&mut self, name: &str) {
        let (_, ResolutionChoiceKind::ChooseCardName { options, .. }) = self.prompt() else { panic!("{:?}", self.prompt()) };
        let i = options.iter().position(|o| o == name).unwrap_or_else(|| panic!("{name} is not offered"));
        self.answer(ResolvedChoice::ChosenIndex(i, name.into()));
    }
}

/// Nevermore, 2011-09-22: "No one can cast spells or activate abilities
/// between the time a card is named and the time that Nevermore's ability
/// starts to work." "Spells with the chosen name that somehow happen to
/// already be on the stack when Nevermore enters are not affected by
/// Nevermore's ability." "The named card can be cast again once Nevermore
/// leaves the battlefield." Nothing of the pool puts Nevermore onto the
/// battlefield over a spell: it is put on top of the stack by hand.
#[test]
fn every_nevermore_works_from_the_naming_until_it_leaves_and_not_on_what_is_on_the_stack() {
    let reg = cards();
    every("a Nevermore of either player, over one Lightning Bolt of each player on the stack or alone; the card named Lightning \
           Bolt or Giant Growth; then destroyed, returned to its owner's hand, or left there, alone or \
           beside a second one with the same name", |e| {
        let who = e.one(&[P0, P1]);
        let (over, named) = (e.yes(), e.one(&["Lightning Bolt", "Giant Growth"]));
        let leaves = e.one(&["not", "destroyed", "returned"]);
        let second = e.yes();
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        g.put("Grizzly Bears", P0);
        let bolts = [P0, P1].map(|p| g.hand("Lightning Bolt", p));
        g.start();
        let nevermore = g.cast_new(who, "Nevermore", &[]);
        if over {
            for p in [P0, P1] { g.cast_new(p, "Lightning Bolt", &[Target::Player(other(p))]); }
            g.state.stack.rotate_left(1);
        }
        for p in [P0, P1] { g.rich(p); }
        g.resolve_top();
        assert_eq!(g.prompt().0, who, "its controller names a card");
        assert!(g.legal().actions.iter().all(|a| matches!(a, Action::ResolveChoice { .. } | Action::Concede)), "and nothing else");
        g.name_card(named);
        // The next anyone may do anything, it is there and works.
        let check = |g: &Game, banned: bool| for p in [g.holder(), other(g.holder())] {
            let mut g = g.clone();
            g.give_priority(p);
            assert_eq!(g.may_cast(p, bolts[at(p)]), !(banned && named == "Lightning Bolt"), "p{}\n{}", p.0, g.log());
        };
        // Passing priority round with spells on the stack would resolve one.
        assert!(g.on_battlefield(nevermore) && g.state.awaiting_action.is_none());
        if over {
            let p = g.holder();
            assert_eq!((p, g.may_cast(p, bolts[at(p)])), (who, named != "Lightning Bolt"));
            // The Bolts that are there resolve.
            g.resolve_all();
            assert_eq!([g.life(P0), g.life(P1)], [17, 17], "{}", g.log());
        }
        if second {
            g.cast_new(who, "Nevermore", &[]);
            g.resolve_top();
            g.name_card(named);
        }
        for p in [P0, P1] { g.rich(p); }
        check(&g, true);
        match leaves {
            "destroyed" => { g.cast_new(other(who), "Naturalize", &[obj(nevermore)]); g.resolve_top(); }
            "returned" => {
                let mist = g.hand("Lost in the Mist", other(who));
                let aimed = g.cast_new(who, "Divination", &[]);
                g.cast_asked(other(who), mist, &[vec![obj(aimed)], vec![obj(nevermore)]]);
                g.resolve_top();
            }
            _ => {}
        }
        assert_eq!(g.on_battlefield(nevermore), leaves == "not");
        for p in [P0, P1] { g.rich(p); }
        check(&g, leaves == "not" || second);
    });
}

/// Nevermore, 2011-09-22: "Although the named card can't be cast, it can
/// still be put onto the battlefield by a spell or ability (if it's a
/// permanent card)."
#[test]
fn every_creature_card_nevermore_names_is_still_put_onto_the_battlefield_by_unburial_rites() {
    let reg = cards();
    let creatures = pool(&reg, |d| d.card_types.contains(&CardType::Creature));
    every("each creature card of the pool named by a Nevermore of either player, one in the hand and one in the graveyard of \
           either player, who casts Unburial Rites in their turn", |e| {
        let (who, whose, card) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.one(&creatures));
        let mut g = Game::new(&reg, Step::PrecombatMain, whose);
        for p in [P0, P1] {
            g.put("Grizzly Bears", p);
            for _ in 0..3 { g.graveyard("Walking Corpse", p); }
            g.library("Forest", p, 5);
        }
        // Mikaeus, the Lunarch, for whom no X was paid, is a 0/0 without it.
        g.put("Glorious Anthem", who);
        let held = g.hand(&card.name, who);
        let buried = g.graveyard(&card.name, who);
        let rites = g.hand("Unburial Rites", who);
        g.start();
        let nevermore = g.cast_new(whose, "Nevermore", &[]);
        g.resolve_top();
        g.name_card(&card.name);
        if whose != who { g.next_main(); }
        g.rich(who);
        g.give_priority(who);
        assert!(!g.may_cast(who, held) && !g.may_cast(who, buried), "{} can't be cast\n{}", card.name, g.log());
        g.cast(who, rites, &[obj(buried)]);
        g.resolve_top();
        // Evil Twin asks what it enters as a copy of before it is there.
        if card.name == "Evil Twin" { let first = g.options()[0].clone(); g.choose(first); }
        assert!(g.on_battlefield(buried) && g.on_battlefield(nevermore), "{} is put there\n{}", card.name, g.log());
        assert_eq!(g.controller(buried), who);
    });
}

/// Nevermore, 2021-03-19: "If you name one of the faces of a modal
/// double-faced card, players may still play the face you didn't name.
/// (Players can never cast the back face of a transforming double-faced
/// card)". Those of the pool all transform. CR 712.8c: "Only the face that
/// will be face up on the stack is evaluated to determine if it can be cast.
/// Only that face is considered to be put onto the stack." Whatever is named
/// but its front face, such a card is cast, and as its front face.
#[test]
fn every_double_faced_card_is_cast_as_its_front_face_and_stopped_by_that_name_alone() {
    let reg = cards();
    let faces: Vec<(String, String)> = {
        let mut all: Vec<(&str, _, bool)> = reg.faces().collect();
        all.sort_by_key(|(name, _, _)| *name);
        all.iter().filter(|(_, _, back)| !back).filter_map(|(front, id, _)|
            all.iter().find(|(_, i, back)| i == id && *back).map(|(b, _, _)| (front.to_string(), b.to_string()))).collect()
    };
    assert_eq!(faces.len(), 20, "{faces:?}");
    every("each of the 20 double-faced cards of the pool in the hand of either player, in their main phase, beside a Nevermore of \
           either player naming its front face, its back face or another card", |e| {
        let (who, whose, (front, back)) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.one(&faces));
        let named = e.one(&["its front face", "its back face", "another card"]);
        let mut g = Game::new(&reg, Step::PrecombatMain, whose);
        for p in [P0, P1] { g.library("Forest", p, 5); }
        let card = g.hand(&front, who);
        g.start();
        g.cast_new(whose, "Nevermore", &[]);
        g.resolve_top();
        g.name_card(match named { "its front face" => &front, "its back face" => &back, _ => "Lightning Bolt" });
        if whose != who { g.next_main(); }
        g.rich(who);
        g.give_priority(who);
        let ways = g.casts(who, card);
        assert_eq!(ways.is_empty(), named == "its front face", "{front} // {back} with {named} named");
        for way in ways {
            let mut g = g.clone();
            g.act(who, &way);
            assert_eq!((g.zone(card), g.state.name_of(card, &reg)), (Some(Zone::Stack), front.clone()), "never {back}");
            g.resolve_top();
            assert_eq!((g.zone(card), g.state.name_of(card, &reg)), (Some(Zone::Battlefield), front.clone()), "never {back}\n{}", g.log());
        }
    });
}

// ------------------------------------------------------------ Night Terrors

/// Night Terrors, 2014-02-01: "If you target yourself with this spell, you
/// must reveal your entire hand to the other players just as any other player
/// would." What is revealed is written for all in the game's log, which every
/// seat reads.
#[test]
fn every_hand_night_terrors_is_aimed_at_is_revealed_whole_its_casters_own_too() {
    let reg = cards();
    every("Night Terrors cast by either player at either player with none to two each of a land, a creature and a sorcery card in \
           hand; each nonland card exiled", |e| {
        let (who, target) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let mut hand: Vec<(ObjectId, &str)> = vec![];
        for name in ["Swamp", "Grizzly Bears", "Divination"] {
            for _ in 0..e.of(3) { hand.push((g.hand(name, target), name)); }
        }
        g.hand("Lightning Bolt", other(target));
        g.start();
        let spell = g.cast_new(who, "Night Terrors", &[Target::Player(target)]);
        let before = g.state.game_log.len();
        let mut want = g.table();
        g.resolve_top();
        want.moved(spell, Zone::Graveyard, who);
        let said: Vec<String> = g.state.game_log[before..].iter().map(|l| l.message.clone())
            .filter(|m| m.contains("reveals hand")).collect();
        assert_eq!(said.len(), 1, "{}", g.log());
        assert!(said[0].contains(&format!("p{} reveals", target.0)), "{said:?}");
        for name in ["Swamp", "Grizzly Bears", "Divination", "Lightning Bolt"] {
            assert_eq!(said[0].matches(name).count(), hand.iter().filter(|(_, n)| *n == name).count(), "{name} in {said:?}");
        }
        let nonland: Vec<ObjectId> = hand.iter().filter(|(_, n)| *n != "Swamp").map(|(id, _)| *id).collect();
        let exiled = if nonland.len() > 1 {
            assert_eq!(g.prompt().0, who, "the caster chooses");
            let mut options = g.options();
            options.sort();
            assert_eq!(options, nonland.iter().map(|&id| obj(id)).collect::<Vec<_>>());
            let pick = e.one(&nonland);
            g.choose(obj(pick));
            Some(pick)
        } else {
            nonland.first().copied()
        };
        if let Some(id) = exiled { want.moved(id, Zone::Exile, target); }
        g.table().is(&want, &g, "after Night Terrors");
    });
}

// ---------------------------------------------------------- Olivia Voldaren

/// Olivia Voldaren, 2017-03-14: "If Olivia Voldaren deals lethal damage to a
/// creature with its first activated ability, that creature will become a
/// Vampire before dying." Beside Lord of Lineage, "Other Vampire creatures
/// you control get +2/+2", one that is a Vampire in time does not die at all.
#[test]
fn every_creature_olivia_voldaren_deals_lethal_damage_to_is_a_vampire_before_it_dies() {
    let reg = cards();
    const CREATURES: [(&str, i32, bool); 5] = [("Savannah Lions", 1, false), ("Grizzly Bears", 2, false), ("Villagers of Estwald", 3, false),
        ("Fortress Crab", 6, false), ("Falkenrath Noble", 2, true)];
    every("Olivia Voldaren of either player, one to four times at a creature of either player of toughness 1, 2, 3 or 6 or at a \
           Vampire, with a Lord of Lineage of each player there or not", |e| {
        let (who, whose, times) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.of(4) + 1);
        let (name, toughness, vampire) = e.one(&CREATURES);
        let lords = [e.yes(), e.yes()];
        let mut g = Game::new(&reg, Step::PrecombatMain, P0);
        let olivia = g.put("Olivia Voldaren", who);
        let creature = g.put(name, whose);
        for p in [P0, P1] { if lords[at(p)] { g.put_back_up("Bloodline Keeper", p); } }
        g.start();
        let lord = if lords[at(whose)] { 2 } else { 0 };
        let base = g.pt(olivia);
        for n in 1..=times as i32 {
            g.rich(who);
            g.activate(who, olivia, 0, &[obj(creature)]);
            let before = g.state.game_log.len();
            g.resolve_top();
            assert_eq!(g.pt(olivia), (base.0 + n, base.1 + n));
            let dies = n >= toughness + lord;
            assert_eq!(g.zone(creature), Some(if dies { Zone::Graveyard } else { Zone::Battlefield }),
                "{name}, {n} damage, Lord: {lord}\n{}", g.log());
            let said: Vec<String> = g.state.game_log[before..].iter().map(|l| l.message.clone()).collect();
            let made = said.iter().position(|m| m.contains(&format!("makes {name} (")) && m.ends_with("a Vampire"));
            if !vampire { assert_eq!(made.is_some(), n == 1, "{said:?}"); }
            if dies {
                let died = said.iter().position(|m| m.ends_with(" died")).unwrap_or_else(|| panic!("{said:?}"));
                assert!(made.is_none_or(|m| m < died), "before it dies: {said:?}");
                return;
            }
            assert!(g.state.has_subtype(creature, "Vampire", &reg));
            assert_eq!(g.pt(creature).1, toughness + lord);
        }
    });
}

/// Olivia Voldaren, 2017-03-14: "If you activate Olivia Voldaren's last
/// ability, and before that ability resolves you lose control of Olivia
/// Voldaren, the ability will resolve with no effect. You won't gain control
/// of the targeted Vampire." Nor once she has come back: CR 611.2b, "if that
/// duration ends before the moment the effect would first be applied and
/// doesn't begin again during that spell or ability's resolution, the effect
/// does nothing." The other player's Olivia takes her, the two are legends of
/// one name (CR 704.5j), and the one that player does not keep is their own,
/// with which the effect that took her ends.
#[test]
fn every_vampire_olivia_was_to_take_stays_where_it_is_once_she_is_not_under_that_players_control() {
    let reg = cards();
    every("Olivia Voldaren's last ability, activated by either player in either player's turn at a Vampire of either; she is \
           exiled, destroyed, returned to her owner's hand, taken by the other player's own Olivia, who keeps their own, or \
           keeps her and so loses her again at once; or she stays", |e| {
        let (who, whose, active) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.one(&[P0, P1]));
        let lost = e.one(&["stays", "exiled", "destroyed", "returned", "taken", "taken and back"]);
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let olivia = g.put("Olivia Voldaren", who);
        let vampire = g.put("Stromkirk Patrol", whose);
        let theirs = lost.starts_with("taken").then(|| g.put("Olivia Voldaren", other(who)));
        for p in [P0, P1] { g.library("Forest", p, 5); }
        g.start();
        g.rich(who);
        g.activate(who, olivia, 1, &[obj(vampire)]);
        match lost {
            "stays" => {}
            "exiled" => { g.cast_new(other(who), "Swords to Plowshares", &[obj(olivia)]); g.resolve_top(); }
            "destroyed" => { g.cast_new(other(who), "Lightning Bolt", &[obj(olivia)]); g.resolve_top(); }
            "returned" => {
                let mist = g.hand("Lost in the Mist", other(who));
                let bolt = g.cast_new(who, "Lightning Bolt", &[Target::Player(who)]);
                g.cast_asked(other(who), mist, &[vec![obj(bolt)], vec![obj(olivia)]]);
                g.resolve_top();
            }
            _ => {
                let theirs = theirs.unwrap();
                g.rich(other(who));
                g.activate(other(who), theirs, 1, &[obj(olivia)]);
                g.resolve_top();
                assert_eq!((g.prompt().0, g.controller(olivia)), (other(who), other(who)), "{}", g.log());
                if lost == "taken" {
                    g.choose(obj(theirs));
                    assert_eq!(g.zone(olivia), Some(Zone::Graveyard));
                } else {
                    g.choose(obj(olivia));
                    assert_eq!(g.zone(theirs), Some(Zone::Graveyard));
                    assert!(g.on_battlefield(olivia) && g.controller(olivia) == who, "she is back\n{}", g.log());
                }
            }
        }
        assert_eq!(g.triggers().len() + g.state.stack.len(), 1, "her ability is there still");
        let mut want = g.table();
        g.resolve_top();
        if lost == "stays" { want.at(vampire).controller = who; }
        g.table().is(&want, &g, "her ability resolved");
        // Activated anew, by who has had her ever since, it does.
        if lost == "taken and back" {
            let mut g = g.clone();
            g.rich(who);
            g.activate(who, olivia, 1, &[obj(vampire)]);
            g.resolve_top();
            assert_eq!(g.controller(vampire), who, "{}", g.log());
        }
        // And it does not begin later.
        if !g.on_battlefield(olivia) { g.put("Olivia Voldaren", who); }
        g.pass();
        assert_eq!(g.controller(vampire), if lost == "stays" { who } else { whose });
    });
}

// ----------------------------------------------------------- Parallel Lives

/// What a token is, but for its number.
#[derive(Clone, Debug, PartialEq)]
struct TokenLook { name: String, pt: (i32, i32), colors: Vec<Color>, subtypes: Vec<String>, keywords: Vec<Keyword>, tapped: bool, attacks: bool }

/// Parallel Lives, 2023-09-01: "If you control two Parallel Lives, then the
/// number of tokens created is four times the original number. If you control
/// three, then the number of tokens created is eight times the original
/// number, and so on." And: "Everything that is specified by the effect
/// creating the original token or tokens will also be true about the
/// additional token or tokens created by Parallel Lives's replacement effect.
/// For example, if an effect tells you to create a token "tapped and
/// attacking," the additional tokens will also be tapped and attacking."
#[test]
fn every_token_is_doubled_by_each_parallel_lives_of_its_player_with_all_that_is_said_of_it() {
    let reg = cards();
    let look = |name: &str, pt, color, subtype: &str, keywords: &[Keyword]| TokenLook { name: name.into(), pt, colors: vec![color],
        subtypes: vec![subtype.into()], keywords: keywords.to_vec(), tapped: false, attacks: false };
    let effects: Vec<(&str, usize, TokenLook)> = vec![
        ("Midnight Haunting", 2, look("Spirit Token", (1, 1), Color::White, "Spirit", &[Keyword::Flying])),
        ("Moan of the Unhallowed", 2, look("Zombie Token", (2, 2), Color::Black, "Zombie", &[])),
        ("Spider Spawning", 3, look("Spider Token", (1, 2), Color::Green, "Spider", &[Keyword::Reach])),
        ("Army of the Damned", 13, TokenLook { tapped: true, ..look("Zombie Token", (2, 2), Color::Black, "Zombie", &[]) }),
        ("Cackling Counterpart", 1, look("Darkthicket Wolf", (2, 2), Color::Green, "Wolf", &[])),
        ("Kessig Cagebreakers", 3, TokenLook { tapped: true, attacks: true, ..look("Wolf Token", (2, 2), Color::Green, "Wolf", &[]) }),
    ];
    every("six effects that create one to thirteen tokens (with flying, with reach, tapped, a copy, tapped and attacking) under \
           either player, who controls none to four Parallel Lives, beside none or one of the other player's", |e| {
        let (who, lives, theirs) = (e.one(&[P0, P1]), e.of(5), e.of(2));
        let (name, count, want) = e.one(&effects);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        for _ in 0..lives { g.put("Parallel Lives", who); }
        for _ in 0..theirs { g.put("Parallel Lives", other(who)); }
        let wolf = g.put("Darkthicket Wolf", who);
        for _ in 0..3 { g.graveyard("Grizzly Bears", who); }
        g.library("Forest", other(who), 3);
        let source = if name == "Kessig Cagebreakers" { g.put(name, who) } else { g.hand(name, who) };
        g.start();
        match name {
            "Kessig Cagebreakers" => g.attack(&[source]),
            "Cackling Counterpart" => g.cast_paid(who, source, &[obj(wolf)]),
            _ => g.cast_paid(who, source, &[]),
        }
        g.resolve_top();
        assert!(g.state.awaiting_action.is_none(), "{:?}", g.state.awaiting_action);
        let tokens = g.tokens(who);
        assert_eq!(tokens.len(), count * (1 << lives), "{name} beside {lives}");
        assert!(g.tokens(other(who)).is_empty());
        for t in tokens {
            let is = TokenLook {
                name: g.state.name_of(t, &reg), pt: g.pt(t), colors: g.state.colors_of(t, &reg),
                subtypes: g.state.subtypes_of(t, &reg),
                keywords: [Keyword::Flying, Keyword::Reach, Keyword::Trample, Keyword::Haste].into_iter().filter(|&k| g.has(t, k)).collect(),
                tapped: g.state.get_object(t).unwrap().tapped,
                attacks: g.state.combat.as_ref().is_some_and(|c| c.attackers.get(&t) == Some(&other(who))),
            };
            assert_eq!(is, want, "{name} beside {lives}");
        }
    });
}

// ----------------------------------------------------------- Past in Flames

/// Past in Flames, 2021-03-19: "Past in Flames affects only cards in your
/// graveyard at the time it resolves. Instant and sorcery cards put into your
/// graveyard later in the turn won't gain flashback."
#[test]
fn every_card_in_the_graveyard_as_past_in_flames_resolves_gains_flashback_and_no_later_one() {
    let reg = cards();
    every("Past in Flames cast by either player from hand or with flashback, with each of a Lightning Bolt, a Divination and a \
           Grizzly Bears in their graveyard from before, exiled from there in response, put there in response (but the \
           Divination, a sorcery) or put there after it resolved; and a Lightning Bolt in the other player's graveyard", |e| {
        let (who, again) = (e.one(&[P0, P1]), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let past = if again { g.graveyard("Past in Flames", who) } else { g.hand("Past in Flames", who) };
        // Divination draws two: from a library of lands.
        for p in [P0, P1] { g.library("Forest", p, 4); }
        let theirs = g.graveyard("Lightning Bolt", other(who));
        let when: Vec<(&str, &str)> = ["Lightning Bolt", "Divination", "Grizzly Bears"].iter()
            .map(|n| (*n, e.one(&["before", "exiled", "after", "in response"][..if *n == "Divination" { 3 } else { 4 }]))).collect();
        let cards: Vec<ObjectId> = when.iter().map(|&(n, w)| match w {
            "before" | "exiled" => g.graveyard(n, who),
            _ if n == "Grizzly Bears" => g.put(n, who),
            _ => g.hand(n, who),
        }).collect();
        g.start();
        // Into the graveyard: the Bears destroyed, the others cast.
        let bury = |g: &mut Game, i: usize| {
            match when[i].0 {
                "Grizzly Bears" => { g.cast_new(other(who), "Doom Blade", &[obj(cards[i])]); }
                "Lightning Bolt" => g.cast_paid(who, cards[i], &[Target::Player(who)]),
                _ => g.cast_paid(who, cards[i], &[]),
            }
            g.resolve_top();
        };
        g.rich(who);
        g.cast(who, past, &[]);
        g.state.get_player_mut(who).mana_pool.mana.clear();
        for (i, &(_, w)) in when.iter().enumerate() {
            if w == "in response" { bury(&mut g, i); }
            if w == "exiled" { g.cast_new(other(who), "Purify the Grave", &[obj(cards[i])]); g.resolve_top(); }
        }
        g.resolve_top();
        for (i, &(_, w)) in when.iter().enumerate() {
            if w == "after" { bury(&mut g, i); }
        }
        g.rich(who);
        g.give_priority(who);
        for (i, &(name, w)) in when.iter().enumerate() {
            let there = w == "before" || w == "in response";
            assert_eq!(g.zone(cards[i]), Some(if w == "exiled" { Zone::Exile } else { Zone::Graveyard }), "{name}, {w}\n{}", g.log());
            assert_eq!(g.may_cast(who, cards[i]), there && name != "Grizzly Bears", "{name}, {w}\n{}", g.log());
        }
        assert!(!g.may_cast(who, theirs));
        g.rich(other(who));
        g.give_priority(other(who));
        assert!(!g.may_cast(other(who), theirs), "it is no card of the caster's");
    });
}

// --------------------------------------------------------- Pitchburn Devils

/// Pitchburn Devils, 2020-06-23: "If your life total is brought to 0 or less
/// at the same time that Pitchburn Devils is dealt lethal damage, you lose
/// the game before the ability goes on the stack."
#[test]
fn every_pitchburn_devils_that_die_with_their_controllers_last_life_deal_no_damage() {
    let reg = cards();
    every("Pitchburn Devils of either player blocking a 3/3 as a second attacker of power 1 to 3 deals its damage to that player, \
           who is at 1 to 4 life, the other player at 1 to 4", |e| {
        let who = e.one(&[P0, P1]);
        let (power, mine, theirs) = (e.of(3) as i32 + 1, e.of(4) as i32 + 1, e.of(4) as i32 + 1);
        let mut g = Game::new(&reg, Step::PrecombatMain, other(who));
        let devils = g.put("Pitchburn Devils", who);
        let tusker = g.put("Kalonian Tusker", other(who));
        let second = ready_creature(&mut g.state, other(who), power, 3);
        g.state.get_player_mut(who).life = mine;
        g.state.get_player_mut(other(who)).life = theirs;
        g.start();
        g.attack(&[tusker, second]);
        g.block(&[(devils, tusker)]);
        while !g.over() && g.state.step != Step::EndCombat && g.state.awaiting_action.is_none() && g.state.stack.is_empty() { g.pass(); }
        assert_eq!(g.life(who), mine - power, "{}", g.log());
        assert_eq!(g.zone(devils), Some(Zone::Graveyard));
        if mine <= power {
            assert!(g.over() && g.state.stack.is_empty() && g.state.awaiting_action.is_none(), "{}", g.log());
            assert_eq!(g.state.result, Some(GameResult::Winner(other(who))), "{}", g.log());
            assert_eq!(g.life(other(who)), theirs, "the ability never went on the stack");
        } else {
            g.choose(Target::Player(other(who)));
            assert_eq!(g.triggers(), vec![devils]);
            g.resolve_top();
            assert_eq!(g.life(other(who)), theirs - 3);
            assert_eq!(g.over(), theirs <= 3);
        }
    });
}

// --------------------------------------------------------------- Prey Upon

impl Game {
    /// `who` casts `spell` at `targets`, named with the cast or as it asks for
    /// them, one at a time.
    fn cast_at(&mut self, who: PlayerId, spell: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        let name = self.state.get_object(spell).unwrap().name.clone();
        add_mana_for(&mut self.state, &self.reg, &name, who);
        if self.casts(who, spell).iter().any(|a| matches!(a, Action::CastSpell { targets: t, .. } if t.as_slice() == targets)) {
            self.cast(who, spell, targets);
        } else {
            self.cast(who, spell, &[]);
            for t in targets { self.pick(who, std::slice::from_ref(t)); }
        }
        assert_eq!(self.state.get_object(spell).unwrap().targets, targets);
    }
}

/// Prey Upon, 2018-12-07: "If either target is an illegal target as Prey Upon
/// resolves, no creature will deal or be dealt damage."
#[test]
fn every_prey_upon_with_either_target_illegal_deals_no_damage() {
    let reg = cards();
    every("Prey Upon cast by either player at a Vampire of theirs and one of the other player's; each of the two destroyed, \
           exiled, sacrificed, taken by the other player's Olivia Voldaren in response, or still there, and the other player's \
           given hexproof", |e| {
        let who = e.one(&[P0, P1]);
        const WAYS: [&str; 6] = ["stays", "destroyed", "exiled", "sacrificed", "taken", "hexproof"];
        let ways = [e.one(&WAYS[..5]), e.one(&WAYS)];
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        // Each is a 4/3.
        let two = [who, other(who)].map(|p| g.put("Stromkirk Patrol", p));
        let olivias = [P0, P1].map(|p| g.put("Olivia Voldaren", p));
        let prey = g.hand("Prey Upon", who);
        g.start();
        g.cast_at(who, prey, &two.map(obj));
        for (i, way) in ways.into_iter().enumerate() {
            let controller = [who, other(who)][i];
            match way {
                "stays" => {}
                "taken" => {
                    let taker = other(controller);
                    g.rich(taker);
                    g.activate(taker, olivias[at(taker)], 1, &[obj(two[i])]);
                    g.resolve_top();
                    assert_eq!(g.controller(two[i]), taker);
                }
                _ => g.make_illegal(two[i], way),
            }
        }
        let mut want = g.table();
        g.resolve_top();
        want.moved(prey, Zone::Graveyard, who);
        if ways == ["stays", "stays"] {
            for (i, id) in two.into_iter().enumerate() { want.moved(id, Zone::Graveyard, [who, other(who)][i]); }
        }
        g.table().is(&want, &g, "after Prey Upon");
    });
}

// ---------------------------------------------------------- Purify the Grave

impl Game {
    /// The first answer there is to each question open, or the greatest
    /// number of things where a number of them is asked for.
    fn answer_anything(&mut self) {
        while let Some(AwaitingAction::ResolutionChoice { choice, .. }) = self.state.awaiting_action.clone() {
            let answer = match choice {
                ResolutionChoiceKind::ChooseTargetSet { options, max, .. } => ResolvedChoice::ChosenTargetSet(options[..max].to_vec()),
                ResolutionChoiceKind::ChooseExileFromGraveyard { options, max, .. } => ResolvedChoice::ChosenExileSet(options[..max].to_vec()),
                ResolutionChoiceKind::ChooseObjectSet { options, max, .. } => ResolvedChoice::ChosenObjectSet(options[..max].to_vec()),
                ResolutionChoiceKind::ChooseTriggerOrder { options, .. } => ResolvedChoice::ChosenOrder((0..options.len()).collect()),
                ResolutionChoiceKind::ChooseXFunding { options, .. } =>
                    ResolvedChoice::XFunding(mtg_engine::funding::FundingResponse { pool: options.pool.clone(), ..Default::default() }),
                other => self.legal().actions.into_iter()
                    .find_map(|a| if let Action::ResolveChoice { choice } = a { Some(choice) } else { None })
                    .unwrap_or_else(|| panic!("no answer to {other:?}")),
            };
            self.answer(answer);
        }
    }
}

/// Purify the Grave, 2011-09-22: "If it's your turn, and you cast a spell with
/// flashback from your hand, you'll have priority to cast that spell again
/// using flashback before any other player has priority to cast Purify the
/// Grave in order to remove that card from your graveyard." And: "Purify the
/// Grave can't be used in response to a spell being cast with flashback or a
/// spell that requires cards to exiled from a graveyard as an additional cost
/// to try and counter the spell or prevent it from being cast."
#[test]
fn every_flashback_spell_is_cast_again_before_purify_the_grave_can_be_and_is_out_of_its_reach() {
    let reg = cards();
    let flashback = pool(&reg, |d| d.oracle_text.contains("Flashback {"));
    assert_eq!(flashback.len(), 27);
    every("each of the 27 cards of the pool with flashback, cast by either player in their own turn from hand and then again \
           from the graveyard, with the other player holding Purify the Grave, one for each time they have priority", |e| {
        let (who, card) = (e.one(&[P0, P1]), e.one(&flashback));
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        for p in [P0, P1] {
            for name in ["Grizzly Bears", "Fortress Crab", "Tree of Redemption", "Sol Ring", "Forest"] { g.put(name, p); }
            for name in ["Kalonian Tusker", "Savannah Lions", "Divination"] { g.graveyard(name, p); }
            g.library("Forest", p, 30);
        }
        let purify = g.hand("Purify the Grave", other(who));
        let spell = g.hand(&card.name, who);
        g.start();
        g.rich(who);
        g.rich(other(who));
        let from_hand = g.casts(who, spell)[0].clone();
        g.act(who, &from_hand);
        g.answer_anything();
        assert_eq!(g.zone(spell), Some(Zone::Stack));
        g.give_priority(other(who));
        g.pass();
        g.answer_anything();
        g.resolve_all();
        assert_eq!(g.zone(spell), Some(Zone::Graveyard), "{} has resolved\n{}", card.name, g.log());
        // The active player is the first who may do anything (CR 117.3b).
        assert_eq!(g.holder(), who);
        g.rich(who);
        let again = g.casts(who, spell).first().unwrap_or_else(|| panic!("{} is not cast again\n{}", card.name, g.log())).clone();
        g.act(who, &again);
        g.answer_anything();
        assert_eq!(g.zone(spell), Some(Zone::Stack));
        g.give_priority(other(who));
        let aims: Vec<Target> = g.casts(other(who), purify).into_iter()
            .flat_map(|a| if let Action::CastSpell { targets, .. } = a { targets } else { vec![] }).collect();
        assert!(!aims.contains(&obj(spell)), "{} is a spell on the stack, not a card in a graveyard", card.name);
        assert!(aims.iter().all(|t| matches!(t, Target::Object(id) if g.zone(*id) == Some(Zone::Graveyard))));
        // Whatever else it takes from there, the spell resolves.
        if let Some(aim) = aims.first() {
            g.cast(other(who), purify, &[aim.clone()]);
            g.resolve_top();
        }
        g.resolve_top();
        g.answer_anything();
        assert_eq!(g.zone(spell), Some(Zone::Exile), "{} resolved and is exiled\n{}", card.name, g.log());
        assert!(g.state.stack.iter().all(|s| !matches!(s, StackEntry::Spell(s) if *s == spell)));
    });
}

/// The second of those rulings for the cards exiled to pay for a spell: they
/// are in exile when anyone can cast Purify the Grave, and it can't take them.
#[test]
fn every_card_exiled_to_pay_for_a_spell_is_out_of_purify_the_graves_reach() {
    let reg = cards();
    const SPELLS: [(&str, usize); 5] = [("Stitched Drake", 1), ("Makeshift Mauler", 1), ("Corpse Lunge", 1), ("Skaab Goliath", 2),
        ("Skaab Ruinator", 3)];
    every("each of the five spells of the pool that ask for one to three creature cards of the graveyard to be exiled, cast by \
           either player with that many or up to two more there, each set of them exiled; the other player holding Purify the \
           Grave, cast at each card left there or not cast", |e| {
        let (who, (name, n), more) = (e.one(&[P0, P1]), e.one(&SPELLS), e.of(3));
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let bears = g.put("Grizzly Bears", other(who));
        let buried: Vec<ObjectId> = (0..n + more).map(|_| g.graveyard("Walking Corpse", who)).collect();
        let purify = g.hand("Purify the Grave", other(who));
        let spell = g.hand(name, who);
        g.start();
        let aim = [obj(bears)];
        g.cast_paid(who, spell, &aim[..usize::from(name == "Corpse Lunge")]);
        let mut paid = buried.clone();
        if let Some(AwaitingAction::ResolutionChoice { player, choice, .. }) = g.state.awaiting_action.clone() {
            let ResolutionChoiceKind::ChooseExileFromGraveyard { mut options, min, max, .. } = choice else { panic!("{choice:?}") };
            options.sort();
            assert_eq!((player, &options, min, max), (who, &buried, n, n));
            paid = e.one(&sets(&buried, n));
            g.answer(ResolvedChoice::ChosenExileSet(paid.clone()));
        }
        assert_eq!(paid.len(), n, "{name} is asked which where there is a choice");
        assert_eq!(g.holder(), who, "its caster has priority, and it is cast and paid for");
        assert_eq!(g.zone(spell), Some(Zone::Stack));
        for &c in &paid { assert_eq!(g.zone(c), Some(Zone::Exile)); }
        g.give_priority(other(who));
        g.mana(other(who), &[(ManaType::White, 1)]);
        let left: Vec<ObjectId> = buried.iter().copied().filter(|c| !paid.contains(c)).collect();
        for &c in paid.iter().chain([&spell]) {
            assert!(!g.casts(other(who), purify).iter().any(|a| matches!(a, Action::CastSpell { targets, .. } if targets.contains(&obj(c)))));
        }
        assert_eq!(g.casts(other(who), purify).len(), left.len(), "at the cards left there and no other");
        if !left.is_empty() && e.yes() {
            g.cast(other(who), purify, &[obj(e.one(&left))]);
            g.resolve_top();
        }
        g.resolve_all();
        if name == "Corpse Lunge" {
            assert_eq!((g.zone(spell), g.zone(bears)), (Some(Zone::Graveyard), Some(Zone::Graveyard)), "2 damage\n{}", g.log());
        } else {
            assert!(g.on_battlefield(spell), "{}", g.log());
        }
    });
}

// ----- Rally the Peasants, Selfless Cathar, Spare from Evil, Vampiric Fury

/// Rally the Peasants, 2016-06-08: "Only creatures you control when Rally the
/// Peasants resolves will be affected. Creatures that enter the battlefield
/// or that you gain control of later in the turn will not." Selfless Cathar
/// and Spare from Evil, 2011-09-22: the same of theirs. Vampiric Fury,
/// 2011-09-22: "Only Vampires you control when Vampiric Fury resolves will
/// receive the bonus. Creatures that enter later in the turn, that you gain
/// control of later in the turn, or that become Vampires later in the turn
/// won't be affected."
#[test]
fn every_creature_is_affected_exactly_if_its_player_controlled_it_as_the_spell_resolved() {
    let reg = cards();
    every("Rally the Peasants, Vampiric Fury, Spare from Evil and Selfless Cathar's ability of either player, in either \
           player's turn: a creature entering before, in response or after; the other player's Vampire taken with Olivia \
           Voldaren in response, after, or never; one of their own taken by the other player's Olivia in response, after, or \
           never; a creature that is no Vampire bitten by Olivia in response, after, or never (Spare from Evil once it has \
           resolved keeps both Olivias, no Humans, off what it was cast for)", |e| {
        let (who, active) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
        let what = e.one(&["Rally the Peasants", "Vampiric Fury", "Spare from Evil", "Selfless Cathar"]);
        let enters = e.one(&["before", "in response", "after"]);
        const WHEN: [&str; 3] = ["in response", "after", "never"];
        let kept_off: &[&str] = if what == "Spare from Evil" { &["in response", "never"] } else { &WHEN };
        let (taken, lost, bitten) = (e.one(&WHEN), e.one(kept_off), e.one(kept_off));
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let olivias = [P0, P1].map(|p| g.put("Olivia Voldaren", p));
        let theirs = g.put("Stromkirk Patrol", other(who));
        let ours = g.put("Stromkirk Patrol", who);
        let crab = g.put("Fortress Crab", who);
        let stays = g.put("Stromkirk Patrol", other(who));
        let viper = g.hand("Ambush Viper", who);
        let cathar = (what == "Selfless Cathar").then(|| g.put(what, who));
        g.start();
        let step = |g: &mut Game, now: &str| {
            if enters == now { g.cast_paid(who, viper, &[]); g.resolve_top(); }
            if taken == now { g.rich(who); g.activate(who, olivias[at(who)], 1, &[obj(theirs)]); g.resolve_top(); }
            if lost == now { g.rich(other(who)); g.activate(other(who), olivias[at(other(who))], 1, &[obj(ours)]); g.resolve_top(); }
            if bitten == now { g.rich(who); g.activate(who, olivias[at(who)], 0, &[obj(crab)]); g.resolve_top(); }
        };
        step(&mut g, "before");
        match cathar {
            Some(cathar) => {
                g.mana(who, &[(ManaType::White, 2)]);
                g.activate(who, cathar, 0, &[]);
                assert_eq!(g.zone(cathar), Some(Zone::Graveyard), "it is sacrificed");
            }
            None => { g.cast_new(who, what, &[]); }
        }
        step(&mut g, "in response");
        g.resolve_top();
        step(&mut g, "after");

        let vampires_only = what == "Vampiric Fury";
        // The Crab and Olivia are bitten and grow of themselves.
        let grown = i32::from(bitten != "never");
        for (id, (p, t), there, vampire) in [
            (viper, (2, 1), enters != "after", false),
            (theirs, (4, 3), taken == "in response", true),
            (ours, (4, 3), lost != "in response", true),
            (crab, (1, 6), true, bitten == "in response"),
            (stays, (4, 3), false, true),
            (olivias[at(who)], (3 + grown, 3 + grown), true, true),
            (olivias[at(other(who))], (3, 3), false, true),
        ] {
            let gets = there && (vampire || !vampires_only);
            let name = g.state.name_of(id, &reg);
            let more = match what { "Rally the Peasants" | "Vampiric Fury" => (2, 0), "Selfless Cathar" => (1, 1), _ => (0, 0) };
            let want = if gets { (p + more.0, t + more.1) } else { (p, t) };
            assert_eq!(g.pt(id), want, "{what} on {name}: enters {enters}, taken {taken}, lost {lost}, bitten {bitten}\n{}", g.log());
            assert_eq!(g.has(id, Keyword::FirstStrike), gets && vampires_only, "{what} on {name}");
            // From the Vampire that stays the other player's, no Human.
            assert_eq!(g.state.has_protection_from(id, stays, &reg), gets && what == "Spare from Evil", "{what} on {name}");
        }
    });
}

/// Selfless Cathar, 2011-09-22: "You can activate Selfless Cathar's ability
/// even if you control no other creatures."
#[test]
fn every_selfless_cathar_alone_may_be_sacrificed() {
    let reg = cards();
    every("Selfless Cathar of either player, in either player's turn, there since before the turn or come this turn, the only \
           creature of its controller's or of anyone's", |e| {
        let (who, active, sick, theirs) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.yes(), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let cathar = g.put("Selfless Cathar", who);
        if sick { g.state.get_object_mut(cathar).unwrap().summoning_sick = true; }
        if theirs { g.put("Grizzly Bears", other(who)); }
        g.start();
        g.mana(who, &[(ManaType::White, 2)]);
        let mut want = g.table();
        g.activate(who, cathar, 0, &[]);
        want.moved(cathar, Zone::Graveyard, who);
        g.resolve_top();
        g.table().is(&want, &g, "it is sacrificed for nothing");
        // A creature that comes afterwards gets nothing either.
        let viper = g.cast_new(who, "Ambush Viper", &[]);
        g.resolve_top();
        assert_eq!(g.pt(viper), (2, 1));
    });
}

/// Spare from Evil, 2011-09-22: "A "non-Human creature" is any creature that
/// doesn't have the creature type Human. A creature that is a Human in
/// addition to other creature types is not a non-Human creature."
#[test]
fn every_creature_that_is_a_human_with_or_without_other_types_is_not_kept_off_by_spare_from_evil() {
    let reg = cards();
    let creatures = pool(&reg, |d| d.card_types.contains(&CardType::Creature));
    let seen = std::cell::Cell::new((0, 0));
    every("each creature card of the pool, either face up where it has two, with two +1/+1 counters, fighting by Prey Upon a \
           creature of either player that Spare from Evil was cast for", |e| {
        let (who, card) = (e.one(&[P0, P1]), e.one(&creatures));
        let back = reg.has_back_face(reg.get_id_by_name(&card.name).unwrap()) && e.yes();
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let it = if back { g.put_back_up(&card.name, other(who)) } else { g.put(&card.name, other(who)) };
        g.state.add_counters(it, CounterType::PlusOnePlusOne, 2);
        // 0/13: it deals no damage back.
        let tree = g.put("Tree of Redemption", who);
        let prey = g.hand("Prey Upon", who);
        g.start();
        assert!(g.state.is_creature(it, &reg));
        g.cast_new(who, "Spare from Evil", &[]);
        g.resolve_top();
        let (name, power) = (g.state.name_of(it, &reg), g.pt(it).0);
        let human = g.state.subtypes_of(it, &reg).iter().any(|t| t == "Human");
        assert_eq!(g.state.has_protection_from(tree, it, &reg), !human, "{name}");
        if !g.has(it, Keyword::Hexproof) {
            g.cast_at(who, prey, &[obj(tree), obj(it)]);
            g.resolve_top();
            // Damage from a source it has protection from is prevented (CR 702.16e).
            let (dealt, there) = (g.table().at(tree).damage as i32, g.on_battlefield(tree));
            // Deathtouch destroys the Tree, and a card that is gone has no damage on it.
            let deadly = human && g.has(it, Keyword::Deathtouch);
            assert_eq!((dealt, there), (if human && !deadly { power } else { 0 }, !deadly), "{name}\n{}", g.log());
        }
        seen.set(if human { (seen.get().0 + 1, seen.get().1) } else { (seen.get().0, seen.get().1 + 1) });
    });
    let (humans, others) = seen.get();
    assert!(humans > 40 && others > 40, "{humans} times a Human, {others} times none");
}

// --------------------------------------------------- Reaper from the Abyss

/// Reaper from the Abyss, 2011-09-22: "The morbid ability is mandatory. If you
/// control the only non-Demon creature when the ability triggers, you must
/// choose it as the target."
#[test]
fn every_reaper_from_the_abyss_must_destroy_the_only_creature_that_is_no_demon_its_controllers_own_too() {
    let reg = cards();
    every("Reaper from the Abyss of either player, in either player's end step after a creature died, with one or two creatures \
           that are no Demons, each of either player, and none or one other Demon of either player", |e| {
        let (who, active) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
        let owners: Vec<PlayerId> = (0..e.of(2) + 1).map(|_| e.one(&[P0, P1])).collect();
        let demon = e.one(&[None, Some(P0), Some(P1)]);
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let reaper = g.put("Reaper from the Abyss", who);
        let there: Vec<ObjectId> = owners.iter().map(|&p| g.put("Grizzly Bears", p)).collect();
        // Skirsdag High Priest's Demon.
        if let Some(p) = demon {
            g.state.create_token_with_subtypes("", p, 5, 5, vec![Color::Black], vec![CardType::Creature], vec![Keyword::Flying],
                vec!["Demon".into()], &reg);
        }
        let dying = g.put("Goblin Piker", other(who));
        g.start();
        g.cast_new(who, "Lightning Bolt", &[obj(dying)]);
        g.resolve_top();
        while g.state.step != Step::EndStep { g.do_nothing(); }
        let mut aim = there[0];
        if there.len() == 2 {
            let (p, ResolutionChoiceKind::ChooseTarget { mut options, optional, .. }) = g.prompt() else { panic!("{:?}", g.prompt()) };
            options.sort();
            assert_eq!((p, options, optional), (who, there.iter().map(|&c| obj(c)).collect(), false), "one of them must be");
            aim = e.one(&there);
            g.choose(obj(aim));
        }
        assert!(g.state.awaiting_action.is_none(), "the only one is the target, and nothing is asked");
        assert_eq!(g.triggers(), vec![reaper]);
        let mut want = g.table();
        g.resolve_top();
        want.moved(aim, Zone::Graveyard, owners[there.iter().position(|&c| c == aim).unwrap()]);
        g.table().is(&want, &g, "it is destroyed, and nobody is asked whether");
    });
}

// ------------------------------------------------------------ Rooftop Storm

/// Rooftop Storm, 2011-09-22: "The mana cost and mana value of the spell are
/// unchanged. Rooftop Storm only changes what you pay."
#[test]
fn every_zombie_cast_for_nothing_beside_rooftop_storm_has_its_printed_mana_cost_value_and_colors() {
    let reg = cards();
    let zombies = pool(&reg, |d| d.card_types.contains(&CardType::Creature) && d.subtypes.iter().any(|t| t == "Zombie"));
    assert!(zombies.len() > 10, "{}", zombies.len());
    every("each Zombie creature card of the pool, cast by either player without any mana beside their Rooftop Storm", |e| {
        let (who, card) = (e.one(&[P0, P1]), e.one(&zombies));
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        g.put("Rooftop Storm", who);
        // Four creature cards, two of them Zombies: what the Skaabs ask for,
        // and what Unbreathing Horde lives by.
        for name in ["Grizzly Bears", "Walking Corpse"] { for _ in 0..2 { g.graveyard(name, who); } }
        let spell = g.hand(&card.name, who);
        g.start();
        assert!(g.state.get_player(who).mana_pool.mana.values().all(|&n| n == 0));
        g.cast(who, spell, &[]);
        g.answer_anything();
        let cost = card.cost.clone().unwrap();
        for zone in [Zone::Stack, Zone::Battlefield] {
            assert_eq!(g.zone(spell), Some(zone));
            assert_eq!(g.state.face_cost(spell, &reg), Some(&cost), "{}", card.name);
            assert_eq!(g.state.face_cost(spell, &reg).unwrap().mana_value(), cost.mana_value());
            let mut colors: Vec<Color> = cost.symbols.iter()
                .filter_map(|s| if let ManaSymbol::Colored(c) = s { Some(*c) } else { None }).collect();
            colors.dedup();
            assert_eq!(g.state.colors_of(spell, &reg), colors, "{} in {zone:?}", card.name);
            if zone == Zone::Stack { g.resolve_top(); }
        }
    });
}

// ---------------------------------- Runechanter's Pike and Wreath of Geists

/// Runechanter's Pike, 2011-09-22: "The value of X is constantly updated as
/// instant cards and sorcery cards are put into or removed from your
/// graveyard." Wreath of Geists, 2011-09-22: "The value of X is constantly
/// updated as creature cards are put into or removed from your graveyard."
#[test]
fn every_runechanters_pike_and_wreath_of_geists_counts_the_graveyard_as_it_is() {
    let reg = cards();
    every("a creature of either player with their Runechanter's Pike and Wreath of Geists on it, and none to two instants and \
           creature cards in their graveyard; three times over, a Lightning Bolt of theirs resolving, one of the other \
           player's, a creature of theirs dying, one of the other player's, a card exiled from the graveyard with Purify the \
           Grave, or two shuffled into the library with Memory's Journey", |e| {
        let who = e.one(&[P0, P1]);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let bears = g.put("Grizzly Bears", who);
        g.attach("Runechanter's Pike", who, bears);
        g.attach("Wreath of Geists", who, bears);
        let mut spells: Vec<ObjectId> = (0..e.of(3)).map(|_| g.graveyard("Lightning Bolt", who)).collect();
        let mut creatures: Vec<ObjectId> = (0..e.of(3)).map(|_| g.graveyard("Walking Corpse", who)).collect();
        g.graveyard("Forest", who);
        let dying = [P0, P1].map(|p| (0..3).map(|_| g.put("Goblin Piker", p)).collect::<Vec<_>>());
        g.start();
        let check = |g: &Game, spells: usize, creatures: usize| {
            let (x, y) = (spells as i32, creatures as i32);
            assert_eq!(g.pt(bears), (2 + x + y, 2 + y), "{x} instants and sorceries, {y} creatures\n{}", g.log());
            assert!(g.has(bears, Keyword::FirstStrike));
        };
        check(&g, spells.len(), creatures.len());
        for n in 0..3 {
            match e.one(&["my Bolt", "their Bolt", "mine dies", "theirs dies", "Purify", "Journey"]) {
                "my Bolt" => {
                    let bolt = g.cast_new(who, "Lightning Bolt", &[Target::Player(who)]);
                    // On the stack it is not in the graveyard yet.
                    check(&g, spells.len(), creatures.len());
                    g.resolve_top();
                    spells.push(bolt);
                }
                "their Bolt" => { g.cast_new(other(who), "Lightning Bolt", &[Target::Player(who)]); g.resolve_top(); }
                "mine dies" => {
                    let c = dying[at(who)][n];
                    g.cast_new(other(who), "Doom Blade", &[obj(c)]);
                    g.resolve_top();
                    creatures.push(c);
                }
                "theirs dies" => {
                    let blade = g.cast_new(who, "Doom Blade", &[obj(dying[at(other(who))][n])]);
                    g.resolve_top();
                    spells.push(blade);
                }
                "Purify" => {
                    let Some(card) = spells.last().or(creatures.last()).copied() else { continue };
                    g.cast_new(other(who), "Purify the Grave", &[obj(card)]);
                    g.resolve_top();
                    spells.retain(|&c| c != card);
                    creatures.retain(|&c| c != card);
                }
                _ => {
                    let cards: Vec<ObjectId> = spells.first().into_iter().chain(creatures.first()).copied().collect();
                    let journey = g.hand("Memory's Journey", other(who));
                    g.cast_journey(other(who), journey, who, &cards);
                    g.resolve_top();
                    spells.retain(|c| !cards.contains(c));
                    creatures.retain(|c| !cards.contains(c));
                }
            }
            check(&g, spells.len(), creatures.len());
        }
    });
}

// --------------------------------------------------------- Runic Repetition

/// Runic Repetition, 2011-09-22: "The card could have been exiled for any
/// reason, not just because it was cast using flashback." And: "An effect
/// that gives flashback to an instant or sorcery card in your graveyard stops
/// applying once that card has left the stack. The card won't have flashback
/// while exiled and can't be the target of Runic Repetition (unless it
/// naturally has flashback)."
#[test]
fn every_exiled_card_with_flashback_of_its_own_is_returned_by_runic_repetition_and_no_other() {
    let reg = cards();
    every("a Think Twice, a Rally the Peasants, a Divination and a Lightning Bolt of either player, exiled by its own flashback, \
           by flashback that Snapcaster Mage or Past in Flames gave it, by Purify the Grave from the graveyard, by Night Terrors \
           from the hand, or countered by Dissipate; Runic Repetition cast by either player in the same turn or in a later one", |e| {
        let (owner, caster) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
        let (name, natural) = e.one(&[("Think Twice", true), ("Rally the Peasants", true), ("Divination", false), ("Lightning Bolt", false)]);
        let mut ways = vec!["Snapcaster Mage", "Past in Flames", "Purify the Grave", "Night Terrors", "Dissipate"];
        if natural { ways.push("its own"); }
        let (way, later) = (e.one(&ways), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, owner);
        for p in [P0, P1] { g.library("Forest", p, 20); }
        let in_hand = way == "Night Terrors" || way == "Dissipate";
        let card = if in_hand { g.hand(name, owner) } else { g.graveyard(name, owner) };
        let runic = g.hand("Runic Repetition", caster);
        g.start();
        let aims = [Target::Player(owner)];
        let aims = &aims[..usize::from(name == "Lightning Bolt")];
        match way {
            "Purify the Grave" => { g.cast_new(other(owner), way, &[obj(card)]); }
            "Night Terrors" => {
                g.cast_new(owner, way, &[Target::Player(owner)]);
                if caster == owner { g.resolve_top(); g.choose(obj(card)); }
            }
            "Dissipate" => {
                g.cast_paid(owner, card, aims);
                g.cast_new(other(owner), way, &[obj(card)]);
            }
            _ => {
                if way == "Snapcaster Mage" {
                    g.cast_new(owner, way, &[]);
                    g.resolve_top();
                    if g.state.awaiting_action.is_some() { g.choose(obj(card)); }
                    g.resolve_top();
                } else if way == "Past in Flames" {
                    g.cast_new(owner, way, &[]);
                    g.resolve_top();
                }
                g.rich(owner);
                g.cast(owner, card, aims);
            }
        }
        g.resolve_all();
        assert_eq!(g.zone(card), Some(Zone::Exile), "{name} by {way}\n{}", g.log());
        // Runic Repetition is a sorcery: in its caster's own turn.
        if later || caster != owner { g.next_main(); }
        if later && caster == owner { g.next_main(); }
        g.rich(caster);
        g.give_priority(caster);
        // Past in Flames, exiled or not, is no card of these.
        let may = natural && caster == owner;
        assert_eq!(g.may_cast(caster, runic), may, "{name} of p{}, by {way}\n{}", owner.0, g.log());
        if may {
            let mut want = g.table();
            g.cast(caster, runic, &[obj(card)]);
            g.resolve_top();
            want.moved(card, Zone::Hand, owner);
            want.moved(runic, Zone::Graveyard, caster);
            g.table().is(&want, &g, "it is returned");
        }
    });
}

// ----------------------------------------------------- Sever the Bloodline

/// Sever the Bloodline, 2025-01-24: "Sever the Bloodline has only one target.
/// Other creatures with the same name will be exiled even if they have
/// hexproof or protection." "If the target creature is an illegal target by
/// the time Sever the Bloodline tries to resolve, the spell won't resolve.
/// You won't exile any creatures at all." 2017-03-14: "Only creatures on the
/// battlefield will be exiled. In other zones, they're "creature cards," not
/// "creatures.""
#[test]
fn every_namesake_of_the_target_of_sever_the_bloodline_on_the_battlefield_is_exiled_and_no_other() {
    let reg = cards();
    every("Sever the Bloodline cast by either player at a creature of either player, with none to two of the same name of each \
           player, given hexproof or not, one of the name in each player's hand, graveyard and library, and other creatures; \
           the target destroyed, exiled, sacrificed, given hexproof by the other player in response, or still there", |e| {
        let (who, whose) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
        let others: Vec<PlayerId> = [P0, P1].into_iter().flat_map(|p| vec![p; e.of(3)]).collect();
        let hexproof = e.yes();
        let mut ways = vec!["stays"];
        ways.extend(&CREATURE_GONE[..if whose == who { 3 } else { 4 }]);
        let goes = e.one(&ways);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let target = g.put("Grizzly Bears", whose);
        let namesakes: Vec<ObjectId> = others.iter().map(|&p| g.put("Grizzly Bears", p)).collect();
        for p in [P0, P1] {
            g.put("Walking Corpse", p);
            g.put("Sol Ring", p);
            g.hand("Grizzly Bears", p);
            g.graveyard("Grizzly Bears", p);
            g.library("Grizzly Bears", p, 1);
            g.library("Island", p, 2);
        }
        g.start();
        if hexproof {
            for (&n, &p) in namesakes.iter().zip(&others) { g.cast_new(p, "Ranger's Guile", &[obj(n)]); g.resolve_top(); }
        }
        let sever = g.cast_new(who, "Sever the Bloodline", &[obj(target)]);
        assert_eq!(g.state.get_object(sever).unwrap().targets, vec![obj(target)], "it has only one target");
        if goes != "stays" { g.make_illegal(target, goes); }
        let mut want = g.table();
        g.resolve_top();
        want.moved(sever, Zone::Graveyard, who);
        if goes == "stays" {
            want.moved(target, Zone::Exile, whose);
            for (&n, &p) in namesakes.iter().zip(&others) { want.moved(n, Zone::Exile, p); }
        }
        g.table().is(&want, &g, "after Sever the Bloodline");
    });
}

/// Sever the Bloodline, 2025-01-24: "Unless a token is a copy of another
/// permanent or was explicitly given a name by the effect that created it,
/// its name is the subtypes it was given when it was created plus the word
/// "Token."" The tokens of each effect of the pool that creates any (but the
/// copies): that name, and those of the name are exiled together, whatever
/// their size and abilities.
#[test]
fn every_token_is_named_for_its_subtypes_and_severed_with_those_of_the_name() {
    let reg = cards();
    // Each face with an effect that creates a token that is no copy, and the
    // subtype it gives.
    const MAKERS: [(&str, &str); 21] = [("Army of the Damned", "Zombie"), ("Moan of the Unhallowed", "Zombie"),
        ("Endless Ranks of the Dead", "Zombie"), ("Undead Alchemist", "Zombie"), ("Cellar Door", "Zombie"),
        ("Bloodline Keeper", "Vampire"), ("Lord of Lineage", "Vampire"), ("Doomed Traveler", "Spirit"),
        ("Mausoleum Guard", "Spirit"), ("Geist-Honored Monk", "Spirit"), ("Midnight Haunting", "Spirit"),
        ("Moorland Haunt", "Spirit"), ("Garruk Relentless", "Wolf"), ("Garruk, the Veil-Cursed", "Wolf"),
        ("Kessig Cagebreakers", "Wolf"), ("Howlpack Alpha", "Wolf"), ("Geist of Saint Traft", "Angel"),
        ("Gutter Grime", "Ooze"), ("Skirsdag High Priest", "Demon"), ("Spider Spawning", "Spider"),
        ("Stitcher's Apprentice", "Homunculus")];
    every("each of the 21 faces of the pool that create a token that is no copy, under either player, and a 7/7 token of each of \
           the nine names under the other player; Sever the Bloodline cast in the next main phase at a token it made (but the \
           Angel, exiled by then)", |e| {
        let (who, (maker, subtype)) = (e.one(&[P0, P1]), e.one(&MAKERS));
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        for p in [P0, P1] {
            for (name, n) in [("Walking Corpse", 3), ("Forest", 10), ("Walking Corpse", 3)] { g.library(name, p, n); }
        }
        g.graveyard("Walking Corpse", who);
        let zombies: Vec<ObjectId> = (0..3).map(|_| g.put("Walking Corpse", who)).collect();
        let theirs: Vec<(&str, ObjectId)> = ["Zombie", "Vampire", "Spirit", "Wolf", "Angel", "Ooze", "Demon", "Spider", "Homunculus"]
            .into_iter().map(|t| (t, g.state.create_token_with_subtypes("", other(who), 7, 7, vec![], vec![CardType::Creature],
                vec![], vec![t.into()], &reg)[0])).collect();
        let from_hand = ["Army of the Damned", "Moan of the Unhallowed", "Geist-Honored Monk", "Midnight Haunting", "Spider Spawning"];
        let source = match maker {
            "Lord of Lineage" => g.put_back_up("Bloodline Keeper", who),
            "Garruk, the Veil-Cursed" => g.put_back_up("Garruk Relentless", who),
            "Howlpack Alpha" => g.put_back_up("Mayor of Avabruck", who),
            _ if from_hand.contains(&maker) => g.hand(maker, who),
            _ => g.put(maker, who),
        };
        g.start();
        assert!(g.tokens(who).is_empty() && (from_hand.contains(&maker) || g.state.name_of(source, &reg) == maker));
        g.rich(who);
        let bolt = |g: &mut Game, at: ObjectId| { g.cast_new(who, "Lightning Bolt", &[obj(at)]); g.resolve_top(); };
        match maker {
            _ if from_hand.contains(&maker) => g.cast(who, source, &[]),
            "Endless Ranks of the Dead" => { for _ in 0..2 { while g.state.step != Step::EndStep { g.do_nothing(); } g.advance_to(Step::Upkeep); } }
            "Undead Alchemist" => { g.cast_new(who, "Dream Twist", &[Target::Player(other(who))]); }
            "Cellar Door" => g.activate(who, source, 0, &[Target::Player(who)]),
            "Doomed Traveler" | "Mausoleum Guard" => bolt(&mut g, source),
            "Gutter Grime" => bolt(&mut g, zombies[0]),
            "Kessig Cagebreakers" | "Geist of Saint Traft" => g.attack(&[source]),
            "Howlpack Alpha" => while g.state.step != Step::EndStep { g.do_nothing(); },
            _ => {
                if maker == "Skirsdag High Priest" { bolt(&mut g, zombies[0]); }
                let index = match maker { "Garruk Relentless" | "Moorland Haunt" => 1, "Garruk, the Veil-Cursed" => 10, _ => 0 };
                let first = g.activations(source, index)[0].clone();
                g.act(who, &first);
            }
        }
        for _ in 0..3 { g.answer_anything(); g.resolve_all(); }
        let made = g.tokens(who);
        assert!(!made.is_empty(), "{maker} makes one\n{}", g.log());
        for &t in &made { assert_eq!(g.state.name_of(t, &reg), format!("{subtype} Token"), "of {maker}"); }
        if maker == "Geist of Saint Traft" { return; }

        while g.state.active_player != who || ![Step::PrecombatMain, Step::PostcombatMain].contains(&g.state.step) { g.do_nothing(); }
        g.rich(who);
        g.give_priority(who);
        let aim = made.iter().copied().find(|&t| g.on_battlefield(t)).expect("one is there still");
        let sever = g.hand("Sever the Bloodline", who);
        g.cast(who, sever, &[obj(aim)]);
        g.resolve_top();
        for &t in &made { assert!(!g.on_battlefield(t), "{maker}\n{}", g.log()); }
        for (t, id) in &theirs { assert_eq!(g.on_battlefield(*id), *t != subtype, "{t} Token, of {maker}\n{}", g.log()); }
        for &z in &zombies[1..] { assert!(g.on_battlefield(z), "a Walking Corpse has another name"); }
    });
}

/// Sever the Bloodline, 2017-03-14: "A double-faced creature only has the name
/// of the face that's up. For example, if Village Ironsmith is targeted by
/// Sever the Bloodline, Ironfang wouldn't be exiled."
#[test]
fn every_double_faced_creature_is_severed_by_the_name_of_the_face_that_is_up() {
    let reg = cards();
    let creatures = pool(&reg, |d| d.card_types.contains(&CardType::Creature) && reg.has_back_face(reg.get_id_by_name(&d.name).unwrap()));
    assert!(creatures.iter().any(|d| d.name == "Village Ironsmith"));
    every("each double-faced creature card of the pool, either face up, and one of each face of it of each player beside it; \
           Sever the Bloodline cast at it by either player", |e| {
        let (who, whose, card, back) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.one(&creatures), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let up = |g: &mut Game, p, back| if back { g.put_back_up(&card.name, p) } else { g.put(&card.name, p) };
        let target = up(&mut g, whose, back);
        let beside: Vec<(ObjectId, PlayerId, bool)> = [P0, P1].into_iter().flat_map(|p| [(p, false), (p, true)])
            .map(|(p, b)| (up(&mut g, p, b), p, b)).collect();
        g.start();
        assert!(g.state.is_creature(target, &reg));
        let sever = g.cast_new(who, "Sever the Bloodline", &[obj(target)]);
        g.resolve_top();
        assert_eq!((g.zone(sever), g.zone(target)), (Some(Zone::Graveyard), Some(Zone::Exile)));
        for (id, _, b) in beside {
            assert_eq!(g.zone(id), Some(if b == back { Zone::Exile } else { Zone::Battlefield }), "{} beside it\n{}",
                g.state.name_of(id, &reg), g.log());
        }
    });
}

// ----------------------------------------------------------- Skaab Ruinator

/// Skaab Ruinator, 2011-09-22: "Skaab Ruinator is on the stack when you pay its
/// costs. It can't be exiled to pay for itself." And: "You must exile three
/// creature cards from your graveyard no matter what zone you're casting
/// Skaab Ruinator from."
#[test]
fn every_skaab_ruinator_is_paid_for_with_three_other_creature_cards_from_hand_or_graveyard() {
    let reg = cards();
    every("Skaab Ruinator of either player, cast from hand or graveyard, with none to five other creature cards and a card that \
           is no creature's in their graveyard and three in the other player's, beside Rooftop Storm or for its cost; each \
           three of them exiled", |e| {
        let (who, buried, there, storm) = (e.one(&[P0, P1]), e.yes(), e.of(6), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        if storm { g.put("Rooftop Storm", who); }
        let ruinator = if buried { g.graveyard("Skaab Ruinator", who) } else { g.hand("Skaab Ruinator", who) };
        let others: Vec<ObjectId> = (0..there).map(|_| g.graveyard("Grizzly Bears", who)).collect();
        g.graveyard("Divination", who);
        for _ in 0..3 { g.graveyard("Grizzly Bears", other(who)); }
        g.start();
        if !storm { add_mana_for(&mut g.state, &reg, "Skaab Ruinator", who); }
        assert_eq!(g.may_cast(who, ruinator), there >= 3, "{there} others");
        if there < 3 { return; }
        let mut want = g.table();
        g.cast(who, ruinator, &[]);
        let paid = {
            let (p, ResolutionChoiceKind::ChooseExileFromGraveyard { mut options, min, max, .. }) = g.prompt() else { panic!("{:?}", g.prompt()) };
            options.sort();
            assert_eq!((p, &options, min, max), (who, &others, 3, 3), "itself is not among them");
            for n in (0..=others.len()).filter(|&n| n != 3) {
                let no = g.after_answering(who, ResolvedChoice::ChosenExileSet(others[..n].to_vec()));
                assert!(no.zone(ruinator) != Some(Zone::Stack) && no.cards_in(Zone::Exile, who).is_empty(), "three, and no other number");
            }
            let paid = e.one(&sets(&others, 3));
            g.answer(ResolvedChoice::ChosenExileSet(paid.clone()));
            paid
        };
        for &c in &paid { want.moved(c, Zone::Exile, who); }
        want.moved(ruinator, Zone::Stack, who);
        g.table().is(&want, &g, "it is on the stack, three cards in exile");
        g.resolve_top();
        want.at(ruinator).zone = Zone::Battlefield;
        want.at(ruinator).pt = Some((5, 6));
        g.table().is(&want, &g, "it enters");
    });
}

// ---------------------------------------------------- Skirsdag High Priest

/// Skirsdag High Priest, 2020-08-07: "Unlike Skirsdag High Priest itself, the
/// two other creatures you tap to activate its ability aren't required to
/// have been under your control continuously since the beginning of your most
/// recent turn."
#[test]
fn every_untapped_creature_helps_skirsdag_high_priest_the_turn_it_comes_and_the_priest_does_not() {
    let reg = cards();
    every("Skirsdag High Priest of either player, in either player's turn after a creature died or with none dead, come this turn \
           or before, with three other creatures, each of them come this turn, there since before, or tapped; each two of the \
           untapped ones tapped for it", |e| {
        let (who, active, sick, died) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.yes(), e.yes());
        let states: Vec<&str> = (0..3).map(|_| e.one(&["new", "old", "tapped"])).collect();
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let priest = g.put("Skirsdag High Priest", who);
        g.state.get_object_mut(priest).unwrap().summoning_sick = sick;
        let helpers: Vec<ObjectId> = states.iter().map(|&s| {
            let c = g.put("Grizzly Bears", who);
            let o = g.state.get_object_mut(c).unwrap();
            o.summoning_sick = s == "new";
            o.tapped = s == "tapped";
            c
        }).collect();
        let theirs = g.put("Goblin Piker", other(who));
        g.start();
        if died { g.cast_new(who, "Lightning Bolt", &[obj(theirs)]); g.resolve_top(); }
        g.give_priority(who);
        let free: Vec<ObjectId> = helpers.iter().zip(&states).filter(|(_, s)| **s != "tapped").map(|(&h, _)| h).collect();
        let may = died && !sick && free.len() >= 2;
        assert_eq!(!g.activations(priest, 0).is_empty(), may, "Priest new: {sick}, others {states:?}, one died: {died}");
        if !may { return; }
        let mut want = g.table();
        let act = g.activations(priest, 0)[0].clone();
        g.act(who, &act);
        let tapped = {
            let (p, ResolutionChoiceKind::ChooseObjectSet { mut options, min, max, .. }) = g.prompt() else { panic!("{:?}", g.prompt()) };
            options.sort();
            assert_eq!((p, &options, min, max), (who, &free, 2, 2), "any two, new or not");
            let tapped = e.one(&sets(&free, 2));
            g.answer(ResolvedChoice::ChosenObjectSet(tapped.clone()));
            tapped
        };
        for &c in tapped.iter().chain([&priest]) { want.at(c).tapped = true; }
        g.table().is(&want, &g, "the cost is paid");
        g.resolve_top();
        let demon = g.tokens(who);
        assert_eq!((demon.len(), g.pt(demon[0])), (1, (5, 5)));
    });
}

// ----------------------------------------------------- Slayer of the Wicked

/// Slayer of the Wicked, 2011-09-22: "If you control the only Vampire,
/// Werewolf, or Zombie, you must target it with Slayer of the Wicked's
/// ability. You choose whether or not to destroy the target when the ability
/// resolves."
#[test]
fn every_slayer_of_the_wicked_must_target_one_and_may_destroy_it_as_the_ability_resolves() {
    let reg = cards();
    const WICKED: [&str; 4] = ["Stromkirk Patrol", "Gatstaf Howler", "Walking Corpse", "Grizzly Bears"];
    every("Slayer of the Wicked cast by either player with one or two creatures there, each a Vampire, a Werewolf, a Zombie or \
           none of them and each of either player; destroyed or not", |e| {
        let who = e.one(&[P0, P1]);
        let there: Vec<(&str, PlayerId)> = (0..e.of(2) + 1).map(|_| (e.one(&WICKED), e.one(&[P0, P1]))).collect();
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let ids: Vec<ObjectId> = there.iter()
            .map(|&(n, p)| if n == "Gatstaf Howler" { g.put_back_up("Gatstaf Shepherd", p) } else { g.put(n, p) }).collect();
        g.start();
        let slayer = g.cast_new(who, "Slayer of the Wicked", &[]);
        g.resolve_top();
        let wicked: Vec<ObjectId> = ids.iter().zip(&there).filter(|(_, (n, _))| *n != "Grizzly Bears").map(|(&id, _)| id).collect();
        if wicked.is_empty() {
            assert!(g.state.stack.is_empty() && g.state.awaiting_action.is_none(), "there is nothing to target");
            return;
        }
        let mut aim = wicked[0];
        if wicked.len() > 1 {
            let (p, ResolutionChoiceKind::ChooseTarget { mut options, optional, .. }) = g.prompt() else { panic!("{:?}", g.prompt()) };
            options.sort();
            assert_eq!((p, options, optional), (who, wicked.iter().map(|&w| obj(w)).collect(), false), "one must be");
            aim = e.one(&wicked);
            g.choose(obj(aim));
        }
        assert!(g.state.awaiting_action.is_none(), "whether is not asked as it is targeted: {:?}", g.state.awaiting_action);
        assert_eq!(g.triggers(), vec![slayer]);
        g.give_priority(other(who));
        g.pass();
        // Asked as the ability resolves: the target, or nothing.
        let (p, ResolutionChoiceKind::ChooseTarget { options, optional, .. }) = g.prompt() else { panic!("{:?}", g.prompt()) };
        assert_eq!((p, options, optional), (who, vec![obj(aim)], true));
        let yes = e.yes();
        let mut want = g.table();
        g.answer(ResolvedChoice::ChosenTarget(yes.then(|| obj(aim))));
        if yes {
            let (name, owner) = there[ids.iter().position(|&i| i == aim).unwrap()];
            want.moved(aim, Zone::Graveyard, owner);
            // There it has its front face alone (CR 712.6a).
            if name == "Gatstaf Howler" { want.at(aim).name = "Gatstaf Shepherd".into(); }
        }
        g.table().is(&want, &g, "destroyed if its caster says so");
    });
}

// ----------------------------------------------------------- Snapcaster Mage

/// Snapcaster Mage, 2025-06-06: ""Flashback [cost]" means "You may cast this
/// card from your graveyard if the resulting spell is an instant or sorcery
/// spell by paying [cost] rather than paying its mana cost" and "If the
/// flashback cost was paid, exile this card instead of putting it anywhere
/// else any time it would leave the stack.""
#[test]
fn every_instant_and_sorcery_snapcaster_mage_gives_flashback_is_cast_for_its_mana_cost_and_exiled() {
    let reg = cards();
    let spells = pool(&reg, |d| d.card_types.contains(&CardType::Instant) || d.card_types.contains(&CardType::Sorcery));
    let never = std::cell::RefCell::new(std::collections::BTreeSet::new());
    every("each instant and sorcery card of the pool in the graveyard of either player, given flashback by Snapcaster Mage and cast \
           for exactly its mana cost, an X in it being 2; it resolves, or is countered by Counterspell or by Lost in the Mist", |e| {
        let (who, card, countered) = (e.one(&[P0, P1]), e.one(&spells), e.one(&["no", "Counterspell", "Lost in the Mist"]));
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        for p in [P0, P1] {
            for name in ["Grizzly Bears", "Fortress Crab", "Tree of Redemption", "Grizzled Outcasts", "Sol Ring", "Forest",
                "Glorious Anthem"] { g.put(name, p); }
            for name in ["Kalonian Tusker", "Savannah Lions"] { g.graveyard(name, p); }
            g.library("Forest", p, 30);
        }
        let spell = g.graveyard(&card.name, who);
        g.start();
        // Runic Repetition: an exiled card with flashback of the caster's own.
        let think = g.graveyard("Think Twice", who);
        g.state.move_object(think, Zone::Exile, &reg.clone());
        g.cast_new(who, "Snapcaster Mage", &[]);
        g.resolve_top();
        if g.state.awaiting_action.is_some() { g.choose(obj(spell)); }
        g.resolve_top();
        let has_x = card.cost.as_ref().unwrap().symbols.contains(&ManaSymbol::X);
        let only_its_cost = |g: &mut Game| {
            for p in [P0, P1] { g.state.get_player_mut(p).mana_pool.mana.clear(); }
            add_mana_for(&mut g.state, &reg, &card.name, who);
            if has_x { g.mana(who, &[(ManaType::Colorless, 2)]); }
        };
        only_its_cost(&mut g);
        let offered = |g: &Game| g.casts(who, spell).into_iter().next();
        let mut cast = offered(&g);
        // What needs a spell to aim at has one.
        if cast.is_none() {
            for p in [P0, P1] { g.state.get_player_mut(p).mana_pool.mana.clear(); }
            g.cast_new(other(who), "Lightning Bolt", &[Target::Player(who)]);
            g.give_priority(who);
            only_its_cost(&mut g);
            cast = offered(&g);
        }
        // And what needs an attacker one of its caster's own.
        if cast.is_none() {
            g.resolve_all();
            let attacker = g.cards_in(Zone::Battlefield, who)[0];
            g.attack(&[attacker]);
            only_its_cost(&mut g);
            cast = offered(&g);
        }
        let Some(cast) = cast else { never.borrow_mut().insert(card.name.clone()); return };
        g.act(who, &cast);
        g.answer_anything();
        assert_eq!(g.zone(spell), Some(Zone::Stack), "{}\n{}", card.name, g.log());
        // Blasphemous Act costs {1} less for each creature there, cast so too:
        // beside these four of each player's and Snapcaster Mage it is {R}.
        let less = if card.name == "Blasphemous Act" { 8 } else { 0 };
        assert_eq!(g.state.get_player(who).mana_pool.mana.values().sum::<u32>(), less, "its mana cost, all of it");
        match countered {
            "no" => {}
            "Counterspell" => { g.cast_new(other(who), countered, &[obj(spell)]); g.resolve_top(); }
            _ => {
                let mist = g.hand(countered, other(who));
                let ring = g.cards_in(Zone::Battlefield, who)[0];
                g.cast_asked(other(who), mist, &[vec![obj(spell)], vec![obj(ring)]]);
                g.resolve_top();
            }
        }
        for _ in 0..40 {
            if g.state.awaiting_action.is_some() { g.answer_anything(); }
            else if g.zone(spell) == Some(Zone::Stack) { g.resolve_top(); }
            else { break; }
        }
        assert_eq!(g.zone(spell), Some(Zone::Exile), "{}, countered: {countered}\n{}", card.name, g.log());
        // Not cast again, from there or from anywhere.
        g.rich(who);
        if !g.over() && g.state.awaiting_action.is_none() { g.give_priority(who); assert!(!g.may_cast(who, spell)); }
    });
    assert!(never.borrow().is_empty(), "never cast: {:?}", never.borrow());
}

/// The same of a flashback spell whose target is gone: it does not resolve,
/// and leaves the stack into exile.
#[test]
fn every_flashback_spell_whose_target_is_gone_is_exiled_all_the_same() {
    let reg = cards();
    every("a Lightning Bolt with flashback from Snapcaster Mage or from Past in Flames, and a Geistflame with its own, cast by \
           either player at a creature of either player that is destroyed, exiled or sacrificed in response", |e| {
        let (who, whose, way) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.one(&CREATURE_GONE[..3]));
        let (name, giver) = e.one(&[("Lightning Bolt", "Snapcaster Mage"), ("Lightning Bolt", "Past in Flames"), ("Geistflame", "")]);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let bears = g.put("Grizzly Bears", whose);
        let spell = g.graveyard(name, who);
        g.start();
        if !giver.is_empty() {
            g.cast_new(who, giver, &[]);
            g.resolve_all();
        }
        g.rich(who);
        g.cast(who, spell, &[obj(bears)]);
        g.make_illegal(bears, way);
        let mut want = g.table();
        g.resolve_top();
        want.moved(spell, Zone::Exile, who);
        g.table().is(&want, &g, "it does nothing and is exiled");
    });
}

// ----------------------------------------------------------- Spider Spawning

/// Spider Spawning, 2011-09-22: "The number of creature cards in your
/// graveyard is counted when Spider Spawning resolves."
#[test]
fn every_spider_spawning_counts_the_creature_cards_as_it_resolves() {
    let reg = cards();
    every("Spider Spawning cast by either player from hand or with flashback, with none to four creature cards in their graveyard \
           and none to two in the other's; in response a creature of theirs dies, a token of theirs dies, one of the other \
           player's dies, a creature card is exiled from there, up to three are shuffled into the library, or nothing", |e| {
        let (who, again, there) = (e.one(&[P0, P1]), e.yes(), e.of(5));
        let theirs = e.of(3);
        let meanwhile = e.one(&["nothing", "mine dies", "a token dies", "theirs dies", "one exiled", "three shuffled in"]);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let cards: Vec<ObjectId> = (0..there).map(|_| g.graveyard("Walking Corpse", who)).collect();
        for _ in 0..theirs { g.graveyard("Walking Corpse", other(who)); }
        g.graveyard("Forest", who);
        g.library("Forest", who, 2);
        let mine = g.put("Goblin Piker", who);
        let others = g.put("Goblin Piker", other(who));
        let token = g.state.create_token_with_subtypes("", who, 1, 1, vec![], vec![CardType::Creature], vec![], vec!["Ooze".into()], &reg)[0];
        let spell = if again { g.graveyard("Spider Spawning", who) } else { g.hand("Spider Spawning", who) };
        g.start();
        g.rich(who);
        g.cast(who, spell, &[]);
        let mut count = there;
        let bolt = |g: &mut Game, at| { g.cast_new(who, "Lightning Bolt", &[obj(at)]); g.resolve_top(); };
        match meanwhile {
            "mine dies" => { bolt(&mut g, mine); count += 1; }
            "a token dies" => bolt(&mut g, token),
            "theirs dies" => bolt(&mut g, others),
            "one exiled" => if there > 0 {
                g.cast_new(other(who), "Purify the Grave", &[obj(cards[0])]);
                g.resolve_top();
                count -= 1;
            },
            "three shuffled in" => {
                let journey = g.hand("Memory's Journey", other(who));
                g.cast_journey(other(who), journey, who, &cards[..there.min(3)]);
                g.resolve_top();
                count -= there.min(3);
            }
            _ => {}
        }
        let before = g.tokens(who).len();
        g.resolve_top();
        let spiders: Vec<ObjectId> = g.tokens(who).split_off(before);
        assert_eq!(spiders.len(), count, "{there} creature cards, then {meanwhile}\n{}", g.log());
        for s in spiders { assert_eq!((g.pt(s), g.has(s, Keyword::Reach)), ((1, 2), true)); }
        assert_eq!(g.zone(spell), Some(if again { Zone::Exile } else { Zone::Graveyard }));
    });
}

// ------------------------------------------------------------ Spidery Grasp

/// Spidery Grasp, 2011-09-22: "Spidery Grasp can target a creature that's
/// already untapped. It will still get +2/+4 and gain reach."
#[test]
fn every_creature_spidery_grasp_is_cast_at_is_untapped_and_grows_tapped_or_not() {
    let reg = cards();
    let creatures = pool(&reg, |d| d.card_types.contains(&CardType::Creature));
    every("Spidery Grasp cast by either player in either player's turn at each creature card of the pool, tapped or untapped, of \
           either player", |e| {
        let (who, whose, active, tapped) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.one(&[P0, P1]), e.yes());
        let card = e.one(&creatures);
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        // Those of no size of their own have one.
        g.graveyard("Walking Corpse", whose);
        g.hand("Forest", whose);
        let it = g.put(&card.name, whose);
        g.state.add_counters(it, CounterType::PlusOnePlusOne, 1);
        g.state.get_object_mut(it).unwrap().tapped = tapped;
        g.start();
        let grasp = g.hand("Spidery Grasp", who);
        add_mana_for(&mut g.state, &reg, "Spidery Grasp", who);
        g.give_priority(who);
        let may = who == whose || !g.has(it, Keyword::Hexproof);
        assert_eq!(g.casts(who, grasp).iter().any(|a| matches!(a, Action::CastSpell { targets, .. } if targets[..] == [obj(it)])), may);
        if !may { return; }
        g.cast(who, grasp, &[obj(it)]);
        // Charmbreaker Devils grow by their own ability as it is cast.
        while g.state.stack.len() > 1 { g.resolve_top(); }
        let mut want = g.table();
        g.resolve_top();
        want.moved(grasp, Zone::Graveyard, who);
        let thing = want.at(it);
        thing.tapped = false;
        let (p, t) = thing.pt.unwrap();
        thing.pt = Some((p + 2, t + 4));
        g.table().is(&want, &g, "after Spidery Grasp");
        assert!(g.has(it, Keyword::Reach));
    });
}

// ------------------------------------------- Splinterfright and Sturmgeist

/// Splinterfright, 2025-01-24: "The ability that defines Splinterfright's
/// power and toughness works in all zones, not just the battlefield. If
/// Splinterfright is in your graveyard, it will count itself." Sturmgeist,
/// 2011-09-22: "The ability that defines Sturmgeist's power and toughness
/// works in all zones, not just the battlefield." What reads the power of a
/// card in a graveyard is Corpse Lunge, exiling it to be cast.
#[test]
fn every_splinterfright_and_sturmgeist_has_its_size_in_every_zone() {
    let reg = cards();
    every("Splinterfright and Sturmgeist of either player in each of the six zones (hand, library, graveyard, battlefield, stack, \
           exile), with none to four creature cards in their graveyard, none to four other cards in their hand, and two of each \
           of the other player's", |e| {
        let (who, name) = (e.one(&[P0, P1]), e.one(&["Splinterfright", "Sturmgeist"]));
        let zone = e.one(&[Zone::Hand, Zone::Library, Zone::Graveyard, Zone::Battlefield, Zone::Stack, Zone::Exile]);
        let (buried, held) = (e.of(5), e.of(5));
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        for _ in 0..buried { g.graveyard("Grizzly Bears", who); }
        g.graveyard("Divination", who);
        for _ in 0..held { g.hand("Forest", who); }
        for _ in 0..2 { g.graveyard("Grizzly Bears", other(who)); g.hand("Forest", other(who)); }
        // One that would die of having no size is raised by an Anthem.
        let anthem = i32::from(zone == Zone::Battlefield);
        if anthem == 1 { g.put("Glorious Anthem", who); }
        let it = match zone {
            Zone::Library => g.library(name, who, 1)[0],
            Zone::Graveyard => g.graveyard(name, who),
            Zone::Battlefield => g.put(name, who),
            _ => g.hand(name, who),
        };
        if zone == Zone::Exile { g.state.move_object(it, zone, &reg.clone()); }
        g.start();
        if zone == Zone::Stack { g.cast_paid(who, it, &[]); }
        assert_eq!(g.zone(it), Some(zone));
        let size = if name == "Splinterfright" { buried + usize::from(zone == Zone::Graveyard) }
            else { held + usize::from(zone == Zone::Hand) } as i32;
        assert_eq!(g.pt(it), (size + anthem, size + anthem), "{name} in {zone:?}, {buried} creature cards and {held} others in hand");
    });
    every("Corpse Lunge cast by either player exiling a Splinterfright or a Sturmgeist, with none to four other creature cards \
           in their graveyard and none to four cards left in their hand, at a creature of toughness 6 or at one of toughness 2", |e| {
        let (who, name) = (e.one(&[P0, P1]), e.one(&["Splinterfright", "Sturmgeist"]));
        let (buried, held, crab) = (e.of(5), e.of(5), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let it = g.graveyard(name, who);
        for _ in 0..buried { g.graveyard("Grizzly Bears", who); }
        for _ in 0..held { g.hand("Forest", who); }
        let aim = g.put(if crab { "Fortress Crab" } else { "Grizzly Bears" }, other(who));
        g.start();
        let lunge = g.hand("Corpse Lunge", who);
        g.cast_paid(who, lunge, &[obj(aim)]);
        if g.state.awaiting_action.is_some() { g.answer(ResolvedChoice::ChosenExileSet(vec![it])); }
        assert_eq!(g.zone(it), Some(Zone::Exile));
        g.resolve_top();
        // Its power as it was exiled: there, Splinterfright counted itself.
        let power = if name == "Splinterfright" { buried + 1 } else { held };
        let toughness = if crab { 6 } else { 2 };
        assert_eq!(g.on_battlefield(aim), power < toughness, "{name} of power {power}\n{}", g.log());
        if power < toughness { assert_eq!(g.table().at(aim).damage, power as u32, "{}", g.log()); }
    });
}

/// Splinterfright, 2025-01-24: "If Splinterfright's controller has only one
/// card in their library when its triggered ability resolves, they put that
/// card into their graveyard."
#[test]
fn every_splinterfright_mills_two_cards_or_what_there_is() {
    let reg = cards();
    every("Splinterfright of either player with none to four cards in the library as the upkeep of its controller comes, one \
           or two of the top cards creature cards or not", |e| {
        let (who, there, kinds) = (e.one(&[P0, P1]), e.of(5), [e.yes(), e.yes()]);
        let mut g = Game::new(&reg, Step::Cleanup, other(who));
        g.library("Forest", other(who), 3);
        let fright = g.put("Splinterfright", who);
        g.graveyard("Grizzly Bears", who);
        let deck: Vec<ObjectId> = (0..there).map(|n| g.library(if kinds.get(n) == Some(&true) { "Grizzly Bears" } else { "Forest" }, who, 1)[0]).collect();
        g.start();
        while g.state.step != Step::Upkeep { g.do_nothing(); }
        assert_eq!((g.state.active_player, g.triggers()), (who, vec![fright]));
        let mut want = g.table();
        g.resolve_top();
        let milled = there.min(2);
        for &c in &deck[..milled] { want.moved(c, Zone::Graveyard, who); }
        let creatures = 1 + (0..milled).filter(|&n| kinds[n]).count() as i32;
        want.at(fright).pt = Some((creatures, creatures));
        g.table().is(&want, &g, "after its ability");
        assert_eq!(g.state.get_player(who).library_order, deck[milled..]);
        assert!(!g.over(), "nobody lost for it");
    });
}

// --------------------------------------------------------- Stensia Bloodhall

/// A test's own enchantment: "You have protection from white, from blue, from
/// black, from red, and from green." No card of the pool gives a player any.
struct WardOfColors;

impl CardBehavior for WardOfColors {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Ward of Colors".into(),
            cost: Some(ManaCost::new(vec![ManaSymbol::Generic(2)])),
            card_types: vec![CardType::Enchantment],
            oracle_text: "You have protection from white, from blue, from black, from red, and from green.".into(),
            ..Default::default()
        }
    }
    fn grants_player_protection_from(&self) -> Vec<Color> {
        vec![Color::White, Color::Blue, Color::Black, Color::Red, Color::Green]
    }
}

/// Stensia Bloodhall, 2011-09-22: "Like other lands, Stensia Bloodhall is
/// colorless. The damage it deals is from a colorless source, even though
/// activating its ability requires colored mana." A player with protection
/// from every colour is dealt the Bloodhall's damage.
#[test]
fn every_land_is_colorless_and_stensia_bloodhalls_damage_is() {
    let mut with_ward = CardRegistry::with_all_cards();
    with_ward.register(Box::new(WardOfColors));
    let reg = Rc::new(with_ward);
    let lands = pool(&reg, |d| d.card_types.contains(&CardType::Land));
    assert!(lands.iter().any(|d| d.name == "Stensia Bloodhall"));
    every("each land card of the pool, in hand and on the battlefield", |e| {
        let (card, hand) = (e.one(&lands), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, P0);
        let land = if hand { g.hand(&card.name, P0) } else { g.put(&card.name, P0) };
        assert!(g.state.colors_of(land, &reg).is_empty(), "{}", card.name);
    });
    every("Stensia Bloodhall of either player, in either player's turn, at either player or a planeswalker of either, each player \
           with protection from every colour or without", |e| {
        let (who, active, target, walker) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.one(&[P0, P1]), e.yes());
        let warded = [e.yes(), e.yes()];
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let hall = g.put("Stensia Bloodhall", who);
        for p in [P0, P1] { if warded[at(p)] { g.put("Ward of Colors", p); } }
        let garruk = g.put("Garruk Relentless", target);
        let loyalty = g.counters(garruk, CounterType::Loyalty);
        g.start();
        for p in [P0, P1] {
            assert!(Color::ALL.iter().all(|&c| g.state.player_has_protection_from(p, c, &reg) == warded[at(p)]), "protected or not");
        }
        g.give_priority(who);
        g.mana(who, &[(ManaType::Red, 1), (ManaType::Black, 1), (ManaType::Colorless, 3)]);
        let aim = if walker { obj(garruk) } else { Target::Player(target) };
        g.activate(who, hall, 1, &[aim]);
        g.resolve_top();
        assert_eq!(g.life(target), if walker { 20 } else { 18 }, "{}", g.log());
        assert_eq!(g.counters(garruk, CounterType::Loyalty), loyalty - if walker { 2 } else { 0 });
    });
}

// ----------------------------------------------------- Stitcher's Apprentice

/// Stitcher's Apprentice, 2018-12-07: "The creature you sacrifice for the
/// ability of Stitcher's Apprentice could be the Homunculus you've just
/// created. It could also be Stitcher's Apprentice itself." "You create a
/// token and sacrifice a creature all while the activated ability is
/// resolving. Nothing can happen between the two, and no player may choose to
/// take actions." "Any abilities that trigger on the Homunculus token
/// entering the battlefield will resolve after you've sacrificed a creature."
#[test]
fn every_creature_may_be_sacrificed_to_stitchers_apprentice_before_anything_else_happens() {
    let reg = cards();
    every("Stitcher's Apprentice of either player, in either player's turn, beside none to two other creatures and a Mentor of the \
           Meek of theirs or none, each player with an instant to cast; the Apprentice there as its ability resolves or \
           destroyed in response; each creature there sacrificed", |e| {
        let (who, active, others, meek, gone) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.of(3), e.yes(), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let apprentice = g.put("Stitcher's Apprentice", who);
        let mentor = meek.then(|| g.put("Mentor of the Meek", who));
        let mut all: Vec<ObjectId> = (0..others).map(|_| g.put("Grizzly Bears", who)).collect();
        let deck = g.library("Island", who, 2);
        for p in [P0, P1] { g.put("Kalonian Tusker", other(who)); g.hand("Lightning Bolt", p); }
        g.start();
        for p in [P0, P1] { g.rich(p); }
        g.activate(who, apprentice, 0, &[]);
        if gone { g.cast_new(other(who), "Doom Blade", &[obj(apprentice)]); g.resolve_top(); }
        let mut want = g.table();
        g.resolve_top();
        let token = g.tokens(who);
        // A token sacrificed in the same breath ceases to exist.
        all.extend(mentor);
        if !gone { all.push(apprentice); }
        let sacrificed = if all.is_empty() {
            assert!(token.is_empty(), "the Homunculus is the only creature: it is sacrificed");
            None
        } else {
            let homunculus = token[0];
            assert_eq!((token.len(), g.pt(homunculus), g.state.name_of(homunculus, &reg)), (1, (2, 2), "Homunculus Token".into()));
            all.push(homunculus);
            all.sort();
            let (p, mut options) = (g.prompt().0, g.options());
            options.sort();
            assert_eq!((p, options), (who, all.iter().map(|&c| obj(c)).collect()), "any creature of theirs");
            // Nobody has priority, and nothing is on the stack for it.
            assert!(g.legal().actions.iter().all(|a| matches!(a, Action::ResolveChoice { .. } | Action::Concede)));
            assert!(g.triggers().is_empty(), "the Mentor's ability waits");
            let pick = e.one(&all);
            g.choose(obj(pick));
            if pick != homunculus {
                let new = g.table().at(homunculus).clone();
                want.things.insert(homunculus, new);
                want.moved(pick, Zone::Graveyard, who);
            }
            Some(pick)
        };
        g.table().is(&want, &g, "one is made and one is sacrificed");
        // The Mentor saw a creature of power 2 enter, sacrificed or not since.
        assert_eq!(g.triggers(), mentor.into_iter().collect::<Vec<_>>(), "{sacrificed:?}\n{}", g.log());
        if meek {
            g.resolve_top();
            assert_eq!(g.prompt().0, who);
            g.answer(ResolvedChoice::YesNoDecision(true));
            assert_eq!(g.zone(deck[0]), Some(Zone::Hand), "{}", g.log());
        }
    });
}

// ------------------------------------------------------------ Stony Silence

/// Stony Silence, 2017-03-14: "Activated abilities contain a colon. They're
/// generally written "[Cost]: [Effect]." Some keyword abilities, such as
/// equip, are activated abilities and will have colons in their reminder
/// text." "No abilities of artifacts can be activated, including mana
/// abilities." "Stony Silence's ability affects only artifacts on the
/// battlefield. Activated abilities that work in other zones (such as cycling)
/// can still be activated. Triggered abilities (starting with "when,"
/// "whenever," or "at") are unaffected." No artifact of the pool has an
/// ability that works in another zone; Moorland Haunt, a land, is no artifact.
#[test]
fn every_activated_ability_of_every_artifact_and_of_nothing_else_is_shut_off_by_stony_silence() {
    let reg = cards();
    let permanents = pool(&reg, |d| ![CardType::Instant, CardType::Sorcery].iter().any(|t| d.card_types.contains(t)));
    let counts = std::cell::RefCell::new((std::collections::BTreeSet::new(), std::collections::BTreeSet::new()));
    every("each permanent card of the pool under either player in their own main phase, its costs and targets there, beside a \
           Stony Silence of either player or none", |e| {
        let (who, card) = (e.one(&[P0, P1]), e.one(&permanents));
        let silence = e.one(&[None, Some(P0), Some(P1)]);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        for p in [P0, P1] {
            for name in ["Grizzly Bears", "Stromkirk Patrol", "Chapel Geist"] { g.put(name, p); }
            for _ in 0..3 { g.graveyard("Walking Corpse", p); }
            g.hand("Swamp", p);
            g.library("Forest", p, 3);
        }
        let it = g.put(&card.name, who);
        if g.state.is_creature(it, &reg) { g.state.add_counters(it, CounterType::PlusOnePlusOne, 1); }
        if card.name == "Grimoire of the Dead" { g.state.add_counters(it, CounterType::Study, 3); }
        if let Some(p) = silence { g.put("Stony Silence", p); }
        g.start();
        // Of the Skirsdag High Priest's: a creature died this turn.
        let dying = g.hand("Lightning Bolt", who);
        let bat = g.put("Goblin Piker", other(who));
        g.cast_paid(who, dying, &[obj(bat)]);
        g.resolve_top();
        g.rich(who);
        // The abilities whose cost and effect the card's own text states with
        // a colon, or by the word equip.
        let own: usize = card.oracle_text.lines().map(|l| {
            let l = l.split(" (").next().unwrap();
            let quoted = l.contains(" has \"");
            usize::from(!quoted && (l.starts_with("Equip") && !l.starts_with("Equipped") || l.contains(": ")))
        }).sum();
        let offered: std::collections::BTreeSet<usize> = g.legal().actions.iter().filter_map(|a| match a {
            Action::ActivateAbility { object_id, ability_index, source_card_id: None, .. }
            | Action::ActivateManaAbility { object_id, ability_index } if *object_id == it => Some(*ability_index),
            _ => None,
        }).collect();
        let artifact = card.card_types.contains(&CardType::Artifact);
        if artifact && silence.is_some() {
            assert!(offered.is_empty(), "{}: {offered:?} beside Stony Silence", card.name);
        } else {
            // The same with it as without.
            let mut without = g.clone();
            if let Some(s) = g.cards_in(Zone::Battlefield, silence.unwrap_or(who)).into_iter().find(|&s| g.state.obj_name(s) == "Stony Silence") {
                without.state.move_object(s, Zone::Exile, &reg.clone());
            }
            let as_before: std::collections::BTreeSet<usize> = without.legal().actions.iter().filter_map(|a| match a {
                Action::ActivateAbility { object_id, ability_index, source_card_id: None, .. }
                | Action::ActivateManaAbility { object_id, ability_index } if *object_id == it => Some(*ability_index),
                _ => None,
            }).collect();
            assert_eq!(offered, as_before, "{}", card.name);
            if artifact && own > 0 {
                assert!(!offered.is_empty(), "{} has {own} and they can be activated without it\n{:?}", card.name, card.oracle_text);
            }
        }
        if own > 0 { if artifact { counts.borrow_mut().0.insert(card.name) } else { counts.borrow_mut().1.insert(card.name) }; }
    });
    let (artifacts, others) = counts.into_inner();
    println!("{} artifacts with activated abilities, {} other permanents with them", artifacts.len(), others.len());
    assert!(artifacts.len() > 10 && others.len() > 20, "{artifacts:?}\n{others:?}");
    assert!(["Sol Ring", "Butcher's Cleaver", "Cellar Door"].iter().all(|a| artifacts.contains(*a)));
}

/// "Stony Silence's ability affects only artifacts": the "{T}, Sacrifice
/// Blazing Torch" of a creature that carries the Torch is the creature's
/// ability, and is shut off exactly if the creature is an artifact.
#[test]
fn every_creature_that_is_no_artifact_may_throw_its_blazing_torch_beside_stony_silence() {
    let reg = cards();
    let creatures = pool(&reg, |d| d.card_types.contains(&CardType::Creature));
    let shut_off = std::cell::RefCell::new(std::collections::BTreeSet::new());
    every("each creature card of the pool with a Blazing Torch on it, under either player in their own main phase, beside a Stony \
           Silence of either player or none", |e| {
        let (who, card, silence) = (e.one(&[P0, P1]), e.one(&creatures), e.one(&[None, Some(P0), Some(P1)]));
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let it = g.put(&card.name, who);
        g.state.add_counters(it, CounterType::PlusOnePlusOne, 1);
        let torch = g.attach("Blazing Torch", who, it);
        if let Some(p) = silence { g.put("Stony Silence", p); }
        g.start();
        g.rich(who);
        let theirs = Target::Player(other(who));
        let throw = g.legal().actions.into_iter().find(|a| matches!(a, Action::ActivateAbility { object_id, targets, source_card_id: Some(c), .. }
            if *object_id == it && *c == reg.get_id_by_name("Blazing Torch").unwrap() && targets[..] == [theirs.clone()]));
        assert!(silence.is_none() || g.activations(torch, 0).is_empty(), "the Torch's own ability is an artifact's");
        if silence.is_some() && card.card_types.contains(&CardType::Artifact) {
            assert_eq!(throw, None, "{}", card.name);
            shut_off.borrow_mut().insert(card.name);
            return;
        }
        g.act(who, &throw.unwrap_or_else(|| panic!("{} may not throw it\n{:?}", card.name, g.legal().actions)));
        assert_eq!(g.zone(torch), Some(Zone::Graveyard));
        g.resolve_top();
        assert_eq!(g.life(other(who)), 18, "{}\n{}", card.name, g.log());
    });
    assert!(!shut_off.borrow().is_empty(), "no creature of the pool is an artifact");
}

/// The last of those rulings' words for the triggered abilities of artifacts.
#[test]
fn every_triggered_ability_of_an_artifact_triggers_beside_stony_silence() {
    let reg = cards();
    every("Trepanation Blade, Wooden Stake, Geistcatcher's Rig, Witchbane Orb and Galvanic Juggernaut of either player, beside a \
           Stony Silence of either player or none", |e| {
        let (who, silence) = (e.one(&[P0, P1]), e.one(&[None, Some(P0), Some(P1)]));
        let name = e.one(&["Trepanation Blade", "Wooden Stake", "Geistcatcher's Rig", "Witchbane Orb", "Galvanic Juggernaut"]);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        if let Some(p) = silence { g.put("Stony Silence", p); }
        let bears = g.put("Grizzly Bears", who);
        let vampire = g.put("Stromkirk Patrol", other(who));
        let ghost = g.put("Chapel Geist", other(who));
        g.library("Forest", other(who), 2);
        let held = ["Geistcatcher's Rig", "Witchbane Orb"].contains(&name);
        let it = if held { g.hand(name, who) } else if name == "Galvanic Juggernaut" { g.put(name, who) } else { g.attach(name, who, bears) };
        if name == "Galvanic Juggernaut" { g.state.get_object_mut(it).unwrap().tapped = true; }
        g.start();
        match name {
            "Trepanation Blade" => g.attack(&[bears]),
            "Wooden Stake" => { g.attack(&[bears]); g.block(&[(vampire, bears)]); }
            "Galvanic Juggernaut" => { g.cast_new(who, "Lightning Bolt", &[obj(vampire)]); g.resolve_top(); }
            _ => { g.cast_paid(who, it, &[]); g.resolve_top(); }
        }
        if name == "Geistcatcher's Rig" {
            while g.state.awaiting_action.is_some() { if g.triggers().is_empty() { g.answer_anything(); } else { break; } }
        }
        assert_eq!(g.triggers(), vec![it], "{name}\n{}", g.log());
        g.resolve_top();
        match name {
            "Trepanation Blade" => assert_eq!(g.pt(bears), (3, 2), "{}", g.log()),
            "Wooden Stake" => assert!(!g.on_battlefield(vampire), "{}", g.log()),
            "Galvanic Juggernaut" => assert!(!g.state.get_object(it).unwrap().tapped),
            "Geistcatcher's Rig" => {
                g.choose(obj(ghost));
                assert!(!g.on_battlefield(ghost), "{}", g.log());
            }
            _ => assert!(g.state.stack.is_empty()),
        }
    });
}

// ----------------------------------------------------------- Thraben Sentry

/// Thraben Sentry, 2016-04-08: "If multiple creatures you control die
/// simultaneously, Thraben Sentry's ability will trigger that many times.
/// Only the first one to resolve will cause it to transform."
#[test]
fn every_thraben_sentry_triggers_for_each_death_and_is_transformed_by_the_first_ability_alone() {
    let reg = cards();
    every("Thraben Sentry of either player surviving a Rolling Temblor in which none to three other creatures of its controller's \
           die, and one of the other player's or none; each ability said yes or no to; Moonmist cast before the second resolves \
           or not", |e| {
        let (who, deaths, theirs, mist) = (e.one(&[P0, P1]), e.of(4), e.yes(), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let sentry = g.put("Thraben Sentry", who);
        g.state.add_counters(sentry, CounterType::PlusOnePlusOne, 2);
        for _ in 0..deaths { g.put("Grizzly Bears", who); }
        if theirs { g.put("Grizzly Bears", other(who)); }
        g.start();
        g.cast_new(who, "Rolling Temblor", &[]);
        g.resolve_top();
        g.order_triggers();
        assert_eq!(g.triggers(), vec![sentry; deaths], "one for each of its controller's\n{}", g.log());
        // It has transformed since the abilities went on the stack, once one
        // of them or Moonmist has transformed it.
        let (mut changed, mut back) = (false, false);
        for n in 0..deaths {
            if n == 1 && mist {
                g.cast_new(other(who), "Moonmist", &[]);
                g.resolve_top();
                changed = true;
                back = !back;
            }
            g.resolve_top();
            if g.state.awaiting_action.is_some() {
                assert!(!back, "a Thraben Militia is asked nothing\n{}", g.log());
                assert_eq!(g.prompt().0, who);
                let yes = e.yes();
                g.answer(ResolvedChoice::YesNoDecision(yes));
                if yes && !changed { changed = true; back = true; }
            } else {
                assert!(changed, "it is asked while it can be transformed");
            }
            assert_eq!(g.state.name_of(sentry, &reg), if back { "Thraben Militia" } else { "Thraben Sentry" }, "ability {n}\n{}", g.log());
        }
        assert!(g.state.stack.is_empty() && g.triggers().is_empty());
    });
}

// ---------------------------------------------------------- Traitorous Blood

/// Traitorous Blood, 2011-09-22: "Traitorous Blood can target any creature,
/// even one that's tapped or one you already control." And: "Gaining control
/// of a creature doesn't cause you gain control of any Auras or Equipment
/// attached to it."
#[test]
fn every_creature_traitorous_blood_is_cast_at_changes_hands_without_what_is_attached_to_it() {
    let reg = cards();
    every("Traitorous Blood cast by either player at a creature of either, tapped or untapped, with a Holy Strength, a Skeletal \
           Grimace and a Butcher's Cleaver on it, each of either player or none", |e| {
        let (who, whose, tapped) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.yes());
        let attached: Vec<Option<PlayerId>> = (0..3).map(|_| e.one(&[None, Some(P0), Some(P1)])).collect();
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let bears = g.put("Grizzly Bears", whose);
        let second = [P0, P1].map(|p| g.put("Kalonian Tusker", p));
        let on: Vec<Option<ObjectId>> = ["Holy Strength", "Skeletal Grimace", "Butcher's Cleaver"].iter().zip(&attached)
            .map(|(n, p)| p.map(|p| g.attach(n, p, bears))).collect();
        g.state.get_object_mut(bears).unwrap().tapped = tapped;
        for p in [P0, P1] { g.library("Forest", p, 3); }
        g.start();
        let mut want = g.table();
        let blood = g.cast_new(who, "Traitorous Blood", &[obj(bears)]);
        g.resolve_top();
        want.things.insert(blood, g.table().at(blood).clone());
        assert_eq!(g.zone(blood), Some(Zone::Graveyard));
        want.at(bears).tapped = false;
        want.at(bears).controller = who;
        g.table().is(&want, &g, "the creature is untapped and changes hands, what is on it does not");
        assert!(g.has(bears, Keyword::Trample) && g.has(bears, Keyword::Haste));
        // The Equipment's controller may move it to a creature of theirs, and
        // nobody else may.
        if let (Some(cleaver), Some(p)) = (on[2], attached[2]) {
            g.rich(who);
            let may = !g.activations(cleaver, 0).is_empty();
            assert_eq!(may, p == who, "it equips at sorcery speed, in this turn {who:?}'s");
            if may {
                g.activate(who, cleaver, 0, &[obj(second[at(who)])]);
                g.resolve_top();
                assert_eq!(g.state.get_object(cleaver).unwrap().attached_to, Some(second[at(who)]));
            }
        }
        // And for the turn alone.
        g.next_main();
        assert_eq!(g.controller(bears), whose);
        for (id, p) in on.iter().zip(&attached) { if let (Some(id), Some(p)) = (id, p) { assert_eq!(g.controller(*id), *p); } }
    });
}

// ------------------------------------------------------- Travel Preparations

/// Travel Preparations, 2018-12-07: "If Travel Preparations targets two
/// creatures, and one of them is an illegal target by the time Travel
/// Preparations resolves, you'll still put a +1/+1 counter on the other
/// creature." And: "You can't target the same creature twice to put two
/// +1/+1 counters on it."
#[test]
fn every_creature_travel_preparations_targets_that_is_still_legal_gets_one_counter() {
    let reg = cards();
    every("Travel Preparations cast by either player at two creatures, each of either player, one of them or both destroyed, \
           exiled, sacrificed or given hexproof by the other player in response, or neither", |e| {
        let (who, owners) = (e.one(&[P0, P1]), [e.one(&[P0, P1]), e.one(&[P0, P1])]);
        let ways = owners.map(|p| {
            let mut ways = vec!["stays"];
            ways.extend(&CREATURE_GONE[..if p == who { 3 } else { 4 }]);
            e.one(&ways)
        });
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let two = owners.map(|p| g.put("Grizzly Bears", p));
        let spell = g.hand("Travel Preparations", who);
        g.start();
        let before = g.table();
        g.cast_paid(who, spell, &[]);
        let (options, min, max) = g.slot(who);
        assert_eq!((options.len(), min, max), (2, 0, 2));
        // The same one twice is no cast of it: it is in their hand, and
        // nothing has a counter (CR 734.1).
        for &t in &two {
            let refused = g.after_answering(who, ResolvedChoice::ChosenTargetSet(vec![obj(t), obj(t)]));
            assert!(refused.state.stack.is_empty() && refused.state.awaiting_action.is_none());
            refused.table().is(&before, &refused, "one creature twice");
        }
        g.pick(who, &two.map(obj));
        assert_eq!(g.state.get_object(spell).unwrap().targets, two.map(obj));
        for (&t, way) in two.iter().zip(ways) { if way != "stays" { g.make_illegal(t, way); } }
        let mut want = g.table();
        g.resolve_top();
        want.moved(spell, Zone::Graveyard, who);
        for (&t, way) in two.iter().zip(ways) {
            if way == "stays" {
                want.at(t).counters = vec![(CounterType::PlusOnePlusOne, 1)];
                want.at(t).pt = Some((3, 3));
            }
        }
        g.table().is(&want, &g, "after Travel Preparations");
    });
}

// ------------------------------------------------------- Tree of Redemption

/// Tree of Redemption, 2018-03-16: "When its activated ability resolves, Tree
/// of Redemption's toughness will become your former life total and you will
/// gain or lose an amount of life necessary so that your life total equals
/// Tree of Redemption's former toughness." "Any toughness-modifying effects,
/// counters, Auras, or Equipment will apply after its toughness is set to
/// your former life total. For example, say Tree of Redemption is enchanted
/// with Lunarch Mantle (which makes it 2/15) and your life total is 7. After
/// the exchange, Tree of Redemption would be a 2/9 creature [...] and your
/// life total would be 15." Spectral Flight is +2/+2 as Lunarch Mantle is.
/// "If Tree of Redemption isn't on the battlefield when its activated ability
/// resolves, the exchange can't happen and the ability will have no effect."
#[test]
fn every_life_total_is_exchanged_with_the_toughness_the_tree_has_and_what_changes_it_applies_after() {
    let reg = cards();
    let example = std::cell::Cell::new(false);
    every("Tree of Redemption of either player at 1 to 30 life, with nothing on it, Spectral Flight, two +1/+1 counters, Giant \
           Growth cast before or in response, Mask of Avacyn, or all four; exchanged in this turn and again in their next; or \
           destroyed, exiled or returned to hand in response", |e| {
        let (who, life) = (e.one(&[P0, P1]), e.number(1..=30) as i32);
        let with = e.one(&["nothing", "Spectral Flight", "counters", "Giant Growth", "a late Growth", "Mask of Avacyn", "all"]);
        let gone = e.one(&["no", "destroyed", "exiled", "returned"]);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        for p in [P0, P1] { g.library("Forest", p, 5); }
        let tree = g.put("Tree of Redemption", who);
        g.state.get_player_mut(who).life = life;
        let has = |what: &str| with == what || with == "all";
        // Power, toughness for good, and until end of turn.
        let (mut lasting, mut turn) = ((0, 0), (0, 0));
        if has("Spectral Flight") { g.attach("Spectral Flight", who, tree); lasting = (2, 2); }
        if has("Mask of Avacyn") { g.attach("Mask of Avacyn", who, tree); lasting = (lasting.0 + 1, lasting.1 + 2); }
        if has("counters") { g.state.add_counters(tree, CounterType::PlusOnePlusOne, 2); lasting = (lasting.0 + 2, lasting.1 + 2); }
        g.start();
        let grow = |g: &mut Game| { g.cast_new(who, "Giant Growth", &[obj(tree)]); g.resolve_top(); };
        if has("Giant Growth") { grow(&mut g); turn = (3, 3); }
        assert_eq!(g.pt(tree), (lasting.0 + turn.0, 13 + lasting.1 + turn.1));
        g.activate(who, tree, 0, &[]);
        if with == "a late Growth" { grow(&mut g); turn = (3, 3); }
        match gone {
            "no" => {}
            // The Mask keeps the other player's spells off it: its own player's.
            "destroyed" => { g.cast_new(who, "Doom Blade", &[obj(tree)]); g.resolve_top(); }
            "exiled" => { g.cast_new(who, "Swords to Plowshares", &[obj(tree)]); g.resolve_top(); }
            _ => {
                let bolt = g.cast_new(other(who), "Lightning Bolt", &[Target::Player(other(who))]);
                let mist = g.hand("Lost in the Mist", who);
                g.cast_asked(who, mist, &[vec![obj(bolt)], vec![obj(tree)]]);
                g.resolve_top();
            }
        }
        let mut want = g.table();
        g.resolve_top();
        if gone == "no" {
            want.life[at(who)] = 13 + lasting.1 + turn.1;
            want.at(tree).pt = Some((lasting.0 + turn.0, life + lasting.1 + turn.1));
        }
        g.table().is(&want, &g, "after the exchange");
        if gone != "no" { return; }
        if with == "Spectral Flight" && life == 7 {
            assert_eq!((g.life(who), g.pt(tree)), (15, (2, 9)), "the ruling's own example");
            example.set(true);
        }
        // Once more, in the next turn of theirs: the other way round.
        let first = g.life(who);
        g.next_main();
        g.next_main();
        assert_eq!(g.pt(tree), (lasting.0, life + lasting.1), "until end of turn is over");
        g.activate(who, tree, 0, &[]);
        g.resolve_top();
        assert_eq!((g.life(who), g.pt(tree)), (life + lasting.1, (lasting.0, first + lasting.1)), "{}", g.log());
    });
    assert!(example.get());
}

// -------------------------------------------------------- Trepanation Blade

/// Trepanation Blade, 2017-11-17: "The land card is counted when calculating
/// the bonus, and it will be put into the graveyard with the other revealed
/// cards." And: "If the equipped creature is attacking a planeswalker, the
/// controller of the planeswalker is the defending player."
#[test]
fn every_card_trepanation_blade_reveals_counts_the_land_too_and_goes_to_the_graveyard() {
    let reg = cards();
    every("a creature of either player with Trepanation Blade of its controller's or of the other player's, attacking the other \
           player or a planeswalker of theirs, whose library has none to five cards that are no lands and then a land or none, \
           and more below it", |e| {
        let (who, blades, walker) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.yes());
        let (over, land) = (e.of(6), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let bears = g.put("Grizzly Bears", who);
        let blade = g.attach("Trepanation Blade", blades, bears);
        let garruk = g.put("Garruk Relentless", other(who));
        let deck = g.library("Grizzly Bears", other(who), over);
        let lands = if land { g.library("Forest", other(who), 2) } else { vec![] };
        let mine = g.library("Forest", who, 3);
        g.start();
        if walker { g.attack_at(&[], &[(bears, garruk)]); } else { g.attack(&[bears]); }
        assert_eq!(g.triggers(), vec![blade]);
        let mut want = g.table();
        g.resolve_top();
        let revealed: Vec<ObjectId> = deck.iter().chain(lands.first()).copied().collect();
        for &c in &revealed { want.moved(c, Zone::Graveyard, other(who)); }
        want.at(bears).pt = Some((2 + revealed.len() as i32, 2));
        g.table().is(&want, &g, "each card revealed counts");
        assert_eq!(g.state.get_player(other(who)).library_order, lands.get(1).copied().into_iter().collect::<Vec<_>>());
        assert_eq!(g.state.get_player(who).library_order, mine, "the attacker's library is not touched");
    });
}

// ------------------------------- Tribute to Hunger and Swords to Plowshares

/// Tribute to Hunger, 2024-11-08: "Use the sacrificed creature's toughness as
/// it last existed on the battlefield to determine how much life to gain."
/// Swords to Plowshares, 2022-12-08: "Use the power of the creature from when
/// it was last on the battlefield to determine how much life is gained."
#[test]
fn every_creature_that_leaves_for_life_counts_as_it_was_on_the_battlefield() {
    let reg = cards();
    every("Tribute to Hunger and Swords to Plowshares cast by either player with a creature of the other player's there (a 2/2, a \
           Splinterfright beside one to three creature cards in the graveyard, or none and a Glorious Anthem, or a Sturmgeist beside one to three cards in \
           hand) with each of a +1/+1 counter, a Mask of Avacyn, a Holy Strength, a Giant Growth and a Hysterical Blindness on \
           it or not; Swords at a creature of the caster's too", |e| {
        let (who, swords) = (e.one(&[P0, P1]), e.yes());
        let whose = if swords { e.one(&[P0, P1]) } else { other(who) };
        let name = e.one(&["Grizzly Bears", "Splinterfright", "Sturmgeist"]);
        // One of no toughness is not there to begin with.
        let n = match name { "Grizzly Bears" => 0, "Splinterfright" => e.number(0..=3), _ => e.number(1..=3) };
        let anthem = n == 0 && name == "Splinterfright";
        let changes: Vec<&str> = e.some(&["a counter", "Mask of Avacyn", "Holy Strength", "Giant Growth", "Hysterical Blindness"]);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let it = g.put(name, whose);
        for _ in 0..n { if name == "Sturmgeist" { g.hand("Forest", whose); } else { g.graveyard("Walking Corpse", whose); } }
        let own = if name == "Grizzly Bears" { 2 } else { n };
        let mut pt = (own, own);
        let mut add = |p, t| { pt.0 += p; pt.1 += t; };
        if anthem { g.put("Glorious Anthem", whose); add(1, 1); }
        if changes.contains(&"a counter") { g.state.add_counters(it, CounterType::PlusOnePlusOne, 1); add(1, 1); }
        if changes.contains(&"Holy Strength") { g.attach("Holy Strength", whose, it); add(1, 2); }
        // The Mask only where its hexproof is in nobody's way.
        let mask = changes.contains(&"Mask of Avacyn") && !(swords && whose != who);
        if mask { g.attach("Mask of Avacyn", whose, it); add(1, 2); }
        let growth = changes.contains(&"Giant Growth");
        if growth { add(3, 3); }
        g.start();
        if growth {
            g.cast_new(whose, "Giant Growth", &[obj(it)]);
            g.resolve_top();
        }
        if changes.contains(&"Hysterical Blindness") {
            let caster = other(whose);
            g.cast_new(caster, "Hysterical Blindness", &[]);
            g.resolve_top();
            pt.0 -= 4;
        }
        assert_eq!(g.pt(it), pt, "{name} with {changes:?}");
        let before = [g.life(P0), g.life(P1)];
        let spell = g.cast_new(who, if swords { "Swords to Plowshares" } else { "Tribute to Hunger" },
            &[if swords { obj(it) } else { Target::Player(whose) }]);
        g.resolve_top();
        assert!(g.state.awaiting_action.is_none(), "one creature: nothing to choose");
        assert_eq!((g.zone(it), g.zone(spell)), (Some(if swords { Zone::Exile } else { Zone::Graveyard }), Some(Zone::Graveyard)));
        // Swords: "Its controller gains life equal to its power."; Tribute:
        // its caster, "equal to that creature's toughness". Less than nothing
        // is nothing (CR 107.1b).
        let (gains, much) = if swords { (whose, pt.0.max(0)) } else { (who, pt.1) };
        assert_eq!(g.life(gains), before[at(gains)] + much, "{name} was {pt:?}\n{}", g.log());
        assert_eq!(g.life(other(gains)), before[at(other(gains))]);
    });
}

// ------------------------------------------------------- Ulvenwald Mystics

/// Ulvenwald Mystics, 2011-09-22: "You can regenerate Ulvenwald Primordials in
/// response to the triggered ability that would transform it. If you do, the
/// regeneration shield will apply to Ulvenwald Mystics that turn."
#[test]
fn every_shield_ulvenwald_primordials_have_is_ulvenwald_mystics_that_turn() {
    let reg = cards();
    every("Ulvenwald Primordials of either player in the upkeep of either player after a turn in which two spells were cast, \
           regenerated none, once or twice before the ability that transforms them resolves; Ulvenwald Mystics then dealt \
           lethal damage one to three times that turn, or first in the next one", |e| {
        let (who, active, shields, times, later) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.of(3), e.of(3) + 1, e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, other(active));
        let mystics = g.put_back_up("Ulvenwald Mystics", who);
        for p in [P0, P1] { g.library("Forest", p, 5); }
        g.start();
        assert_eq!(g.state.name_of(mystics, &reg), "Ulvenwald Primordials");
        for _ in 0..2 { g.cast_new(other(active), "Think Twice", &[]); g.resolve_top(); }
        while !(g.state.active_player == active && g.state.step == Step::Upkeep) { g.do_nothing(); }
        assert_eq!(g.triggers(), vec![mystics]);
        for _ in 0..shields {
            g.give_priority(who);
            g.mana(who, &[(ManaType::Green, 1)]);
            g.activate(who, mystics, 0, &[]);
            g.resolve_top();
        }
        g.resolve_top();
        assert_eq!((g.state.name_of(mystics, &reg), g.pt(mystics)), ("Ulvenwald Mystics".into(), (3, 3)));
        assert!(g.activations(mystics, 0).is_empty());
        if later {
            // One spell in this turn keeps it as it is in the next one's upkeep.
            g.advance_to(Step::PrecombatMain);
            assert_eq!(g.state.active_player, active);
            g.cast_new(active, "Think Twice", &[]);
            g.resolve_top();
            g.next_main();
        }
        let mut left = if later { 0 } else { shields };
        for n in 0..times {
            g.cast_new(other(who), "Lightning Bolt", &[obj(mystics)]);
            g.resolve_top();
            if left == 0 {
                assert_eq!(g.zone(mystics), Some(Zone::Graveyard), "{shields} shields, Bolt {n}\n{}", g.log());
                return;
            }
            left -= 1;
            // Regenerated: tapped, and no damage on it (CR 701.19a).
            let thing = g.table().at(mystics).clone();
            assert_eq!((thing.zone, thing.tapped, thing.damage), (Zone::Battlefield, true, 0), "{shields} shields, Bolt {n}\n{}", g.log());
        }
    });
}

// --------------------------------------------------------- Unbreathing Horde

/// Unbreathing Horde, 2011-09-22: "Only one +1/+1 counter will be removed, no
/// matter how much damage is prevented." And: "If Unbreathing Horde has no
/// +1/+1 counters on it (but its toughness is raised above 0 by another
/// effect), any damage dealt to it will still be prevented, even though no
/// counter will be removed."
#[test]
fn every_damage_to_unbreathing_horde_is_prevented_for_one_counter_or_none() {
    let reg = cards();
    every("Unbreathing Horde of either player with one to four +1/+1 counters, or none to four beside a Glorious Anthem, dealt 1, \
           2, 3 or 13 damage by a spell of either player, or combat damage as it is blocked by one to three creatures or \
           blocks one, once or twice over", |e| {
        let (who, anthem) = (e.one(&[P0, P1]), e.yes());
        let counters = e.number(if anthem { 0..=4 } else { 1..=4 });
        let way = e.one(&["Geistflame", "Rolling Temblor", "Lightning Bolt", "Blasphemous Act", "one blocker", "two blockers",
            "three blockers", "it blocks"]);
        let blockers = ["one blocker", "two blockers", "three blockers"].iter().position(|w| *w == way).map_or(0, |n| n + 1);
        let combat = blockers > 0 || way == "it blocks";
        let caster = if combat { who } else { e.one(&[P0, P1]) };
        let active = if way == "it blocks" { other(who) } else if combat { who } else { caster };
        let twice = !combat && e.yes();
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let horde = g.put("Unbreathing Horde", who);
        g.state.add_counters(horde, CounterType::PlusOnePlusOne, counters as u32);
        if anthem { g.put("Glorious Anthem", who); }
        let foes: Vec<ObjectId> = (0..blockers.max(usize::from(combat))).map(|_| g.put("Fortress Crab", other(who))).collect();
        let more = i32::from(anthem);
        g.start();
        assert_eq!(g.pt(horde), (counters + more, counters + more));
        let mut left = counters;
        for _ in 0..if twice { 2 } else { 1 } {
            if way == "it blocks" {
                g.attack(&[foes[0]]);
                g.block(&[(horde, foes[0])]);
                g.assign_all_to_the_first(&[Step::EndCombat]);
            } else if combat {
                g.attack(&[horde]);
                g.block(&foes.iter().map(|&f| (f, horde)).collect::<Vec<_>>());
                g.assign_all_to_the_first(&[Step::EndCombat]);
            } else {
                let aim = [obj(horde)];
                g.cast_new(caster, way, &aim[..usize::from(["Geistflame", "Lightning Bolt"].contains(&way))]);
                g.resolve_top();
            }
            left = (left - 1).max(0);
            if left + more == 0 {
                assert_eq!(g.zone(horde), Some(Zone::Graveyard), "a 0/0\n{}", g.log());
                return;
            }
            let thing = g.table().at(horde).clone();
            let want: Vec<(CounterType, u32)> = if left == 0 { vec![] } else { vec![(CounterType::PlusOnePlusOne, left as u32)] };
            assert_eq!((thing.zone, thing.damage, thing.counters, thing.pt), (Zone::Battlefield, 0, want, Some((left + more, left + more))),
                "{way}, {counters} counters before\n{}", g.log());
        }
    });
}

/// Unbreathing Horde, 2011-09-22: "If Unbreathing Horde enters from a
/// graveyard, it will count itself when determining how many +1/+1 counters
/// it enters with."
#[test]
fn every_unbreathing_horde_counts_the_zombies_there_are_and_itself_in_the_graveyard_it_enters_from() {
    let reg = cards();
    every("Unbreathing Horde of either player cast from hand, or returned from its owner's graveyard by Unburial Rites, with \
           none to three other Zombies of theirs on the battlefield and none to three other Zombie cards in their graveyard, \
           or by Moldgraf Monstrosity with none there; and two of each of the other player's", |e| {
        let (who, way) = (e.one(&[P0, P1]), e.one(&["cast", "Unburial Rites", "Moldgraf Monstrosity"]));
        // The Monstrosity returns two cards at random: the Horde alone here.
        let (there, buried) = (e.of(4), if way == "Moldgraf Monstrosity" { 0 } else { e.of(4) });
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        for _ in 0..there { g.put("Walking Corpse", who); }
        for _ in 0..buried { g.graveyard("Walking Corpse", who); }
        g.graveyard("Divination", who);
        for _ in 0..2 { g.put("Walking Corpse", other(who)); g.graveyard("Walking Corpse", other(who)); }
        let horde = if way == "cast" { g.hand("Unbreathing Horde", who) } else { g.graveyard("Unbreathing Horde", who) };
        let monstrosity = (way == "Moldgraf Monstrosity").then(|| g.put(way, who));
        g.start();
        match way {
            "cast" => g.cast_paid(who, horde, &[]),
            "Unburial Rites" => { g.cast_new(who, way, &[obj(horde)]); }
            _ => { g.cast_new(other(who), "Doom Blade", &[obj(monstrosity.unwrap())]); g.resolve_top(); }
        }
        g.resolve_top();
        let count = there + buried + usize::from(way != "cast");
        if count == 0 {
            assert_eq!(g.zone(horde), Some(Zone::Graveyard), "a 0/0");
        } else {
            assert_eq!((g.zone(horde), g.counters(horde, CounterType::PlusOnePlusOne)), (Some(Zone::Battlefield), count as u32),
                "{way}, {there} there and {buried} in the graveyard\n{}", g.log());
            assert_eq!(g.pt(horde), (count as i32, count as i32));
        }
    });
}

// --------------------------------------------------------- Undead Alchemist

/// Undead Alchemist, 2011-09-22: "If you control multiple Undead Alchemists,
/// the multiple replacement abilities will have no added effect. Combat
/// damage dealt to a player by a Zombie you control will be replaced only
/// once with cards being put into that player's graveyard." And: "Whenever a
/// creature card is put into an opponent's graveyard from their library, the
/// triggered ability of each Undead Alchemist you control will trigger. The
/// first such ability to resolve will exile that creature card and create a
/// Zombie token. Subsequent abilities won't exile the creature card, but each
/// will create another Zombie token."
#[test]
fn every_combat_damage_is_milled_once_and_every_creature_card_makes_a_zombie_for_each_undead_alchemist() {
    let reg = cards();
    every("one to three Undead Alchemists of either player, a Zombie of theirs of power 2 to 4 and a creature that is no Zombie \
           attacking, each blocked or not, and each of the top four cards of the other player's library a creature card or not", |e| {
        let (who, alchemists, more) = (e.one(&[P0, P1]), e.of(3) + 1, e.of(3) as u32);
        let blocked = [e.yes(), e.yes()];
        let kinds: Vec<bool> = (0..4).map(|_| e.yes()).collect();
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let makers: Vec<ObjectId> = (0..alchemists).map(|_| g.put("Undead Alchemist", who)).collect();
        let attackers = [g.put("Walking Corpse", who), g.put("Grizzly Bears", who)];
        g.state.add_counters(attackers[0], CounterType::PlusOnePlusOne, more);
        let blockers = [0, 1].map(|_| g.put("Tree of Redemption", other(who)));
        let deck: Vec<ObjectId> = kinds.iter().map(|&c| g.library(if c { "Goblin Piker" } else { "Forest" }, other(who), 1)[0]).collect();
        let below = g.library("Forest", other(who), 2);
        g.start();
        g.attack(&attackers);
        g.block(&(0..2).filter(|&i| blocked[i]).map(|i| (blockers[i], attackers[i])).collect::<Vec<_>>());
        // The replacement effects are the same, and one of them is chosen.
        while g.state.step != Step::CombatDamage { g.do_nothing(); }
        while matches!(&g.state.awaiting_action, Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseDamageEffect { .. }, .. })) {
            g.answer_anything();
        }
        g.order_triggers();
        assert_eq!(g.life(other(who)), 20 - if blocked[1] { 0 } else { 2 }, "the Bears' damage is dealt, the Zombie's is not\n{}", g.log());
        let milled = if blocked[0] { 0 } else { 2 + more as usize };
        assert_eq!(g.state.get_player(other(who)).library_order, [&deck[milled..], &below[..]].concat(), "once\n{}", g.log());
        let creatures: Vec<ObjectId> = (0..milled).filter(|&i| kinds[i]).map(|i| deck[i]).collect();
        let mut triggers = g.triggers();
        triggers.sort();
        let mut want: Vec<ObjectId> = makers.iter().flat_map(|&m| vec![m; creatures.len()]).collect();
        want.sort();
        assert_eq!(triggers, want, "each Alchemist's for each creature card\n{}", g.log());
        for n in 1..=want.len() {
            g.resolve_top();
            assert_eq!(g.tokens(who).len(), n, "each makes a Zombie\n{}", g.log());
        }
        for &c in &creatures { assert_eq!(g.zone(c), Some(Zone::Exile)); }
        for i in 0..milled { if !kinds[i] { assert_eq!(g.zone(deck[i]), Some(Zone::Graveyard)); } }
        // Exile is one zone, whoever's the cards are.
        assert_eq!(g.cards_in(Zone::Exile, who), creatures, "each is exiled, and nothing else");
    });
}

// ------------------------------------------------------ Village Bell-Ringer

/// Village Bell-Ringer, 2011-09-22: "Untapping an attacking creature doesn't
/// remove it from combat."
#[test]
fn every_attacker_village_bell_ringer_untaps_still_attacks_and_deals_its_damage() {
    let reg = cards();
    every("one to three creatures of either player attacking, each blocked or not, at the player or at a planeswalker of theirs; \
           Village Bell-Ringer cast by their controller once attackers or once blockers have been declared, or by the other \
           player", |e| {
        let (who, n, walker) = (e.one(&[P0, P1]), e.of(3) + 1, e.yes());
        let blocked: Vec<bool> = (0..n).map(|_| e.yes()).collect();
        let (late, by) = (e.yes(), e.one(&[P0, P1]));
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let attackers: Vec<ObjectId> = (0..n).map(|_| g.put("Kalonian Tusker", who)).collect();
        let blockers: Vec<ObjectId> = (0..n).map(|_| g.put("Fortress Crab", other(who))).collect();
        let garruk = g.put("Liliana of the Veil", other(who));
        set_loyalty(&mut g.state, garruk, 20);
        g.start();
        if walker { g.attack_at(&[], &attackers.iter().map(|&a| (a, garruk)).collect::<Vec<_>>()); } else { g.attack(&attackers); }
        for &a in &attackers { assert!(g.state.get_object(a).unwrap().tapped); }
        let blocks: Vec<(ObjectId, ObjectId)> = (0..n).filter(|&i| blocked[i]).map(|i| (blockers[i], attackers[i])).collect();
        let ring = |g: &mut Game| {
            let combat = |g: &Game| {
                let c = g.state.combat.as_ref().unwrap();
                (c.attackers.clone(), c.planeswalker_defenders.clone(), c.blocked_attackers.clone())
            };
            let before = combat(g);
            g.cast_new(by, "Village Bell-Ringer", &[]);
            g.resolve_all();
            for &a in &attackers { assert_eq!(g.state.get_object(a).unwrap().tapped, by != who); }
            assert_eq!(combat(g), before, "nothing of the combat has changed");
        };
        if !late { ring(&mut g); }
        g.block(&blocks);
        if late { ring(&mut g); }
        g.advance_to(Step::EndCombat);
        let through = 3 * blocked.iter().filter(|&&b| !b).count() as i32;
        assert_eq!(g.life(other(who)), 20 - if walker { 0 } else { through }, "{}", g.log());
        assert_eq!(g.counters(garruk, CounterType::Loyalty) as i32, 20 - if walker { through } else { 0 });
        for (i, &b) in blockers.iter().enumerate() { assert_eq!(g.table().at(b).damage, if blocked[i] { 3 } else { 0 }); }
    });
}

// ------------------------------------------------------------- Wooden Stake

/// Wooden Stake, 2011-09-22: "The Vampire is destroyed before any combat damage
/// is dealt."
#[test]
fn every_vampire_wooden_stake_destroys_is_gone_before_combat_damage() {
    let reg = cards();
    every("a creature of either player with Wooden Stake attacking or blocking, met by none to two creatures as it attacks or one \
           as it blocks, each a Vampire, a Vampire of Olivia Voldaren's making, or none", |e| {
        let (who, attacks) = (e.one(&[P0, P1]), e.yes());
        let count = if attacks { e.of(3) } else { 1 };
        let kinds: Vec<&str> = (0..count).map(|_| e.one(&["a Vampire", "made one", "none"])).collect();
        let mut g = Game::new(&reg, Step::PrecombatMain, if attacks { who } else { other(who) });
        // 3/3 with the Stake 4/3; the others 4/3 and 1/6.
        let tusker = g.put("Kalonian Tusker", who);
        let stake = g.attach("Wooden Stake", who, tusker);
        let olivia = g.put("Olivia Voldaren", who);
        let foes: Vec<ObjectId> = kinds.iter().map(|&k| g.put(if k == "a Vampire" { "Stromkirk Patrol" } else { "Fortress Crab" }, other(who))).collect();
        g.start();
        for (&f, &k) in foes.iter().zip(&kinds) {
            if k == "made one" { g.rich(who); g.activate(who, olivia, 0, &[obj(f)]); g.resolve_top(); }
        }
        if attacks {
            g.attack(&[tusker]);
            g.block(&foes.iter().map(|&f| (f, tusker)).collect::<Vec<_>>());
        } else {
            g.attack(&foes);
            g.block(&[(tusker, foes[0])]);
        }
        g.order_triggers();
        let vampires: Vec<ObjectId> = foes.iter().zip(&kinds).filter(|(_, k)| **k != "none").map(|(&f, _)| f).collect();
        assert_eq!(g.triggers(), vec![stake; vampires.len()]);
        g.resolve_all();
        assert_eq!(g.state.step, Step::DeclareBlockers, "no damage has been dealt");
        for &v in &vampires { assert_eq!(g.zone(v), Some(Zone::Graveyard)); }
        let marked = |g: &Game, id| g.table().things.get(&id).map_or(0, |t| t.damage);
        assert_eq!(marked(&g, tusker), 0);
        g.assign_all_to_the_first(&[Step::EndCombat]);
        // What is left deals its damage, the Vampires none.
        let left: Vec<ObjectId> = foes.iter().copied().filter(|f| !vampires.contains(f)).collect();
        assert_eq!(marked(&g, tusker), left.len() as u32, "a Fortress Crab deals 1\n{}", g.log());
        assert_eq!(left.iter().map(|&f| marked(&g, f)).sum::<u32>(), if left.is_empty() { 0 } else { 4 }, "{}", g.log());
        // Blocked is blocked: nothing goes through (CR 509.1h).
        let through = if attacks && foes.is_empty() { 4 } else { 0 };
        assert_eq!((g.life(who), g.life(other(who))), (20, 20 - through), "{}", g.log());
    });
}

// --------------------------------------------------------- Woodland Sleuth

/// Woodland Sleuth, 2011-09-22: "The creature card isn't chosen at random until
/// the ability resolves." And: "Woodland Sleuth could die in response to its
/// own morbid ability. If this happens, the ability could return Woodland
/// Sleuth to its owner's hand."
#[test]
fn every_woodland_sleuth_returns_a_card_chosen_as_its_ability_resolves_itself_perhaps() {
    let reg = cards();
    let returned: std::cell::RefCell<BTreeMap<(usize, &str), std::collections::BTreeSet<Option<usize>>>> = Default::default();
    every("Woodland Sleuth cast by either player after a creature of the other player's died, with none to three creature cards in \
           their graveyard; in response the Sleuth is destroyed, one of those cards exiled, or nothing happens; for each of \
           thirty random numbers set only then", |e| {
        let (who, there) = (e.one(&[P0, P1]), e.of(4));
        let meanwhile = e.one(&["nothing", "it dies", "one exiled"]);
        let seed = e.of(30) as u64;
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let mut cards: Vec<ObjectId> = (0..there).map(|_| g.graveyard("Grizzly Bears", who)).collect();
        g.graveyard("Divination", who);
        let dying = g.put("Goblin Piker", other(who));
        g.start();
        g.cast_new(who, "Lightning Bolt", &[obj(dying)]);
        g.resolve_top();
        let sleuth = g.cast_new(who, "Woodland Sleuth", &[]);
        g.resolve_top();
        assert_eq!(g.triggers(), vec![sleuth]);
        match meanwhile {
            "it dies" => { g.cast_new(other(who), "Doom Blade", &[obj(sleuth)]); g.resolve_top(); cards.push(sleuth); }
            "one exiled" if there > 0 => {
                g.cast_new(other(who), "Purify the Grave", &[obj(cards[0])]);
                g.resolve_top();
                cards.remove(0);
            }
            _ => {}
        }
        g.state.rng_state = seed;
        let mut want = g.table();
        g.resolve_top();
        let back = cards.iter().position(|&c| g.zone(c) == Some(Zone::Hand));
        assert_eq!(back.is_some(), !cards.is_empty(), "one is returned if there is one\n{}", g.log());
        if let Some(i) = back { want.moved(cards[i], Zone::Hand, who); }
        g.table().is(&want, &g, "after its ability");
        returned.borrow_mut().entry((cards.len(), meanwhile)).or_default().insert(back);
    });
    // At random: each of them comes up, the Sleuth (the last) too.
    for ((n, meanwhile), which) in returned.borrow().iter() {
        assert_eq!(which.len(), (*n).max(1), "of {n} cards, {meanwhile}: {which:?}");
    }
}
