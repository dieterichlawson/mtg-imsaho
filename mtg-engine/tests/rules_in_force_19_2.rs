//! Ranges of what is prevented where two effects would, of what is paid as
//! something resolves, and of what an Aura may stay on: the rest of what the
//! proofs of the engine's functions take for granted of one another that
//! `rules_in_force_19` begins with; and of blocks of a creature with menace.
//! Each test plays every combination its `every(...)` line states
//! (`common/every.rs`), through the engine's own loop, and works out what must
//! come of it from the text of the rule and of the cards.

mod common;
#[path = "common/every.rs"]
mod every;

use common::*;
use every::{every, Every};
use mtg_engine::actions::{Action, ResolvedChoice, Target};
use mtg_engine::cards::{CardBehavior, CardData, CardRegistry, TargetFilter, TargetRequirement};
use mtg_engine::damage::{DamageEffect, Prevention};
use mtg_engine::engine::{self, LegalActions};
use mtg_engine::events::DamageTarget;
use mtg_engine::state::{AwaitingAction, ResolutionChoiceKind, TemporaryEffect};
use mtg_engine::types::*;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

thread_local! {
    /// The cards, and the test's own, made once for all the games of a test.
    static CARDS: Rc<CardRegistry> = Rc::new({
        let mut reg = registry();
        reg.register(Box::new(Interruption));
        reg
    });
    static DOES: RefCell<Option<Doing>> = const { RefCell::new(None) };
}

type Doing = Box<dyn Fn(&mut GameState, &CardRegistry)>;

/// "Interruption", {0}, an instant of the test's own: what it does is what
/// the test says as it is cast. So what a card could do as the game goes on
/// is done where a card would do it, as something resolves.
struct Interruption;

impl CardBehavior for Interruption {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Interruption".into(),
            cost: Some(ManaCost::new(vec![])),
            card_types: vec![CardType::Instant],
            oracle_text: "The test says what this does.".into(),
            ..Default::default()
        }
    }
    fn on_resolve(&self, state: &mut GameState, _: ObjectId, _: &[Target], registry: &CardRegistry) {
        let does = DOES.with(|d| d.borrow_mut().take()).expect("the test has said what it does");
        does(state, registry);
    }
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
    fn hand(&mut self, name: &str, who: PlayerId) -> ObjectId {
        spell_in_hand(&mut self.state, &self.reg, name, who)
    }
    fn library(&mut self, name: &str, who: PlayerId, n: usize) -> Vec<ObjectId> {
        stock_library_with(&mut self.state, &self.reg, who, name, n)
    }

    /// Setup done: nothing that placing the board queued is an event of the
    /// game, and the loop runs to the first decision.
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
            assert_eq!(p, who, "p{} is asked, not p{}, for {action:?}; awaiting {:?}", p.0, who.0, s.awaiting_action);
            assert!(legal.permits(action), "not offered to p{}: {action:?}; offered {:?}", p.0, legal.actions);
            played = true;
            action.clone()
        });
        assert!(played, "nobody was asked");
    }

    fn legal(&self) -> LegalActions { engine::legal_actions(&self.state, &self.reg) }
    fn holder(&self) -> PlayerId {
        assert!(self.state.awaiting_action.is_none(), "a prompt is open: {}", self.asked());
        self.state.priority_player.expect("someone has priority")
    }
    fn pass(&mut self) { let p = self.holder(); self.act(p, &Action::PassPriority); }
    fn give_priority(&mut self, who: PlayerId) {
        if self.holder() != who { self.pass(); }
        assert_eq!(self.holder(), who, "{}", self.asked());
    }

    /// Cast `spell` at `targets`, as the engine offers it.
    fn cast(&mut self, who: PlayerId, spell: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        let legal = self.legal();
        let action = legal.actions.iter().find(|a| matches!(a,
            Action::CastSpell { object_id, targets: t, .. } if *object_id == spell && t.as_slice() == targets))
            .unwrap_or_else(|| panic!("{} at {targets:?} is not offered; offered {:?}\n{}",
                self.state.obj_name(spell), legal.actions, self.asked())).clone();
        self.act(who, &action);
    }
    /// The top of the stack resolves: both players pass.
    fn resolve(&mut self) { self.pass(); self.pass(); }

    /// Who has priority casts an Interruption that does `this`, and it
    /// resolves.
    fn interrupt(&mut self, this: impl Fn(&mut GameState, &CardRegistry) + 'static) {
        let who = self.holder();
        let card = self.hand("Interruption", who);
        DOES.with(|d| *d.borrow_mut() = Some(Box::new(this)));
        self.cast(who, card, &[]);
        self.resolve();
        assert!(DOES.with(|d| d.borrow().is_none()), "it resolved: {}", self.asked());
    }

    fn prompt(&self) -> (PlayerId, ResolutionChoiceKind) {
        match &self.state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, choice, .. }) => (*player, choice.clone()),
            _ => panic!("expected a question: {}", self.asked()),
        }
    }
    fn answer(&mut self, choice: ResolvedChoice) {
        let (who, _) = self.prompt();
        self.act(who, &Action::ResolveChoice { choice });
    }
    /// The game goes on from what its save says.
    fn save_and_load(&mut self) {
        let save = serde_json::to_string(&self.state).expect("a game can be saved");
        self.state = serde_json::from_str(&save).expect("and loaded");
        self.state.observe_every_submit = true;
    }
    fn attack(&mut self, attackers: &[ObjectId]) {
        while !matches!(self.state.awaiting_action, Some(AwaitingAction::DeclareAttackers)) { self.pass(); }
        let active = self.state.active_player;
        self.act(active, &Action::DeclareAttackers {
            attackers: attackers.iter().map(|&a| (a, other(active))).collect(), planeswalker_attacks: vec![] });
    }
    fn block(&mut self, blocks: &[(ObjectId, ObjectId)]) {
        while !matches!(self.state.awaiting_action, Some(AwaitingAction::DeclareBlockers { .. })) { self.pass(); }
        let defender = other(self.state.active_player);
        self.act(defender, &Action::DeclareBlockers { assignments: blocks.to_vec() });
    }

    fn zone(&self, id: ObjectId) -> Option<Zone> { self.state.get_object(id).map(|o| o.zone) }
    fn life(&self, who: PlayerId) -> i32 { self.state.get_player(who).life }
    /// Who is asked what now: what is open, the stack, who has priority and
    /// what has happened.
    fn asked(&self) -> String {
        format!("{:?}, turn {} {:?}, stack {:?}, priority {:?}\n{}", self.state.awaiting_action,
            self.state.turn_number, self.state.step, self.state.stack, self.state.priority_player, self.log())
    }
    fn log(&self) -> String {
        self.state.game_log.iter().rev().take(40).rev().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}

fn obj(id: ObjectId) -> Target { Target::Object(id) }
fn other(p: PlayerId) -> PlayerId { if p == P0 { P1 } else { P0 } }

// ------------------------------- 616.1: Unbreathing Horde's prevention beside another

/// What deals an Unbreathing Horde damage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dealer {
    /// Walking Corpse, 2/2.
    Zombie,
    /// Selfless Cathar, 1/1.
    Human,
    /// Darkthicket Wolf, 2/2.
    Wolf,
    /// Krallenhorde Wantons, 7/7: no Human.
    Werewolf,
    /// Grizzled Outcasts, 4/4: a Human Werewolf, and the Wantons once
    /// Moonmist has resolved.
    HumanWerewolf,
    /// A Walking Corpse with a Sharpened Pitchfork: "Equipped creature has
    /// first strike."
    FirstStriker,
    /// Another Unbreathing Horde, with two counters.
    Horde,
}
const DEALERS: [Dealer; 6] = [Dealer::Zombie, Dealer::Human, Dealer::Werewolf, Dealer::HumanWerewolf, Dealer::FirstStriker, Dealer::Horde];

/// What else prevents damage to a Horde.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Shield {
    /// Spare from Evil, cast by the Horde's controller: "Creatures you
    /// control gain protection from non-Human creatures until end of turn."
    Spare,
    /// Ghostly Possession on the Horde, or on the first that deals it
    /// damage: "Prevent all combat damage that would be dealt to and dealt by
    /// enchanted creature."
    PossessedHorde,
    PossessedDealer,
    /// Moonmist: "Transform all Humans. Prevent all combat damage that would
    /// be dealt this turn by creatures other than Werewolves and Wolves."
    Moonmist,
}

/// None, each one and every two. The first alone counts for damage that is no
/// combat damage.
const SHIELDS: [&[Shield]; 11] = {
    use Shield::*;
    [&[], &[Spare], &[PossessedHorde], &[PossessedDealer], &[Moonmist], &[Spare, PossessedHorde], &[Spare, PossessedDealer],
        &[Spare, Moonmist], &[PossessedHorde, PossessedDealer], &[PossessedHorde, Moonmist], &[PossessedDealer, Moonmist]]
};

/// A creature that deals or is dealt damage, as the test keeps count of it.
#[derive(Clone, Debug)]
struct Fighter {
    id: ObjectId,
    whose: PlayerId,
    horde: bool,
    human: bool,
    /// A Werewolf or a Wolf, whose damage Moonmist does not prevent.
    werewolf: bool,
    first: bool,
    power: u32,
    toughness: u32,
    /// Of a Horde: its +1/+1 counters.
    counters: u32,
    marked: u32,
    alive: bool,
}

/// Damage about to be dealt by one to another, all of what is dealt at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Piece { by: ObjectId, to: ObjectId, amount: u32 }

struct Prevented {
    fighters: Vec<Fighter>,
    /// Who cast Spare from Evil.
    spared: Option<PlayerId>,
    possessed: Vec<ObjectId>,
    moonmist: bool,
    /// What each Inquisitor's Flail is on.
    flails: Vec<ObjectId>,
    /// Whether the game is saved and loaded with a question open that is not
    /// the first about the same damage.
    saved: bool,
    questions: usize,
}

impl Prevented {
    fn of(&self, id: ObjectId) -> &Fighter { self.fighters.iter().find(|f| f.id == id).unwrap() }

    /// What prevents `piece` and does nothing else: protection from what
    /// deals it (CR 702.16e), and of combat damage the others.
    fn plain(&self, piece: &Piece, combat: bool) -> usize {
        let by = self.of(piece.by);
        usize::from(self.spared == Some(self.of(piece.to).whose) && !by.human)
            + if combat {
                self.possessed.iter().filter(|p| [piece.by, piece.to].contains(p)).count() + usize::from(self.moonmist && !by.werewolf)
            } else { 0 }
    }

    /// How many Flails double `piece`, of combat damage: "If equipped creature
    /// would deal combat damage", and "If another creature would deal combat
    /// damage to equipped creature".
    fn doubles(&self, piece: &Piece, combat: bool) -> u32 {
        if combat { self.flails.iter().filter(|p| [piece.by, piece.to].contains(p)).count() as u32 } else { 0 }
    }

    /// The damage `pieces` is dealt at once, the questions answered every
    /// way, and what has come of it is what must.
    fn dealt(&mut self, g: &mut Game, e: &mut Every, pieces: &[Piece], combat: bool) {
        let active = g.state.active_player;
        let horde = |me: &Self, p: &Piece| me.of(p.to).horde;
        // With the Flails that have not doubled it yet.
        let mut open: Vec<(Piece, u32)> = pieces.iter().copied().filter(|p| p.amount > 0).map(|p| (p, self.doubles(&p, combat))).collect();
        // CR 616.1e, 616.1f: a Horde's own effect is all that applies to some
        // of the damage, and takes a counter whatever is chosen for the rest.
        let forced: BTreeSet<ObjectId> = open.iter().map(|(p, _)| p).filter(|p| horde(self, p) && self.plain(p, combat) == 0).map(|p| p.to).collect();
        let mut own: BTreeSet<ObjectId> = forced.clone();
        let nothing_yet = |g: &Game| {
            let each: Vec<_> = self.fighters.iter().map(|f| g.state.get_object(f.id).map(|o| (o.zone, o.damage_marked, o.counters.clone()))).collect();
            (each, g.life(P0), g.life(P1))
        };
        let was = nothing_yet(g);
        let mut asked = 0;
        while let Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseDamageEffect { effects, source, target, amount, .. }, player, .. })
            = g.state.awaiting_action.clone()
        {
            let DamageTarget::Object(to) = target else { panic!("a player is asked about their own damage: {}", g.asked()) };
            let at = open.iter().position(|(p, _)| *p == Piece { by: source, to, amount })
                .unwrap_or_else(|| panic!("not a piece of it still open, {open:?}: {}", g.asked()));
            let (piece, flails) = open[at];
            assert!(horde(self, &piece) && self.plain(&piece, combat) > 0, "two effects apply, and one is the Horde's: {}", g.asked());
            assert_eq!(player, self.of(to).whose, "616.1: the affected object's controller chooses: {}", g.asked());
            // Where the other's choice comes to something, theirs waits
            // for the active player's (101.4).
            if player != active {
                let first = open.iter().map(|(p, _)| p).find(|p| self.of(p.to).whose == active && horde(self, p) && self.plain(p, combat) > 0 && !forced.contains(&p.to));
                assert_eq!(first, None, "the active player chooses first: {}", g.asked());
            }
            assert_eq!(nothing_yet(g), was, "510.2: nothing of the damage has happened: {}", g.asked());
            // One option for the Horde's own effect, one for all those that
            // prevent the damage and do nothing else, which are one answer,
            // and one for a Flail that has not doubled it yet (614.5).
            assert_eq!(effects.len(), if flails > 0 { 3 } else { 2 }, "{}", g.asked());
            let own_at = effects.iter().position(|x| *x == DamageEffect::PreventAndRemoveCounter { by: to }).expect("the Horde's own");
            let double_at = effects.iter().position(|x| matches!(x, DamageEffect::Double { .. }));
            assert_eq!(double_at.is_some(), flails > 0, "{}", g.asked());
            let plain_at = (0..effects.len()).find(|&i| i != own_at && Some(i) != double_at).unwrap();
            match &effects[plain_at] {
                DamageEffect::PreventAll(Prevention::Protection) => assert!(self.spared == Some(player) && !self.of(source).human),
                DamageEffect::PreventAll(Prevention::Permanent(by)) => {
                    let on = g.state.get_object(*by).unwrap().attached_to.unwrap();
                    assert!(combat && self.possessed.contains(&on) && [source, to].contains(&on));
                }
                DamageEffect::PreventAll(Prevention::ThisTurn(by)) => assert!(combat && self.moonmist && by == "Moonmist"),
                other => panic!("{other:?}"),
            }
            if self.saved && asked > 0 { g.save_and_load(); }
            asked += 1;
            assert!(asked < 20, "asked again and again: {}", g.asked());
            let options = match g.prompt().1 { ResolutionChoiceKind::ChooseDamageEffect { options, .. } => options, _ => unreachable!() };
            let pick = match e.of(effects.len()) {
                0 => {
                    own.insert(to);
                    open.retain(|(p, _)| p.to != to);
                    own_at
                }
                1 => {
                    open.remove(at);
                    plain_at
                }
                // It is twice as much, and what prevents it still would.
                _ => {
                    open[at] = (Piece { amount: amount * 2, ..piece }, flails - 1);
                    double_at.unwrap()
                }
            };
            g.answer(ResolvedChoice::ChosenIndex(pick, options[pick].clone()));
        }
        self.questions += asked;
        // What is still open had no choice in it, or none that came to anything.
        for (p, _) in &open {
            assert!(!horde(self, p) || self.plain(p, combat) == 0 || own.contains(&p.to), "nobody was asked about {p:?}: {}", g.asked());
        }

        // All of it is dealt, or prevented, at once.
        for p in pieces.iter().filter(|p| p.amount > 0) {
            if !horde(self, p) && self.plain(p, combat) == 0 {
                self.fighters.iter_mut().find(|f| f.id == p.to).unwrap().marked += p.amount << self.doubles(p, combat);
            }
        }
        for f in self.fighters.iter_mut().filter(|f| f.alive) {
            if own.contains(&f.id) && f.counters > 0 { (f.power, f.toughness, f.counters) = (f.power - 1, f.toughness - 1, f.counters - 1); }
            f.alive = f.marked < f.toughness;
        }
        self.as_it_must_be(g);
    }

    fn as_it_must_be(&self, g: &Game) {
        for f in &self.fighters {
            let o = g.state.get_object(f.id).unwrap();
            if !f.alive {
                assert_eq!(o.zone, Zone::Graveyard, "{f:?} is dead: {}", g.asked());
                continue;
            }
            assert_eq!(o.zone, Zone::Battlefield, "{f:?} lives: {}", g.asked());
            assert_eq!(o.damage_marked, f.marked, "{f:?}: {}", g.asked());
            if f.horde {
                assert_eq!(o.counters.get(&CounterType::PlusOnePlusOne).copied().unwrap_or(0), f.counters, "{f:?}: {}", g.asked());
            }
        }
    }
}

/// How a Horde comes to be dealt damage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum By {
    /// Attacking, and blocked by so many; blocking one.
    Blocked(usize),
    Blocking,
    /// Prey Upon, cast by whose turn it is.
    Fight,
    /// "Whenever this creature deals combat damage to a player, it deals
    /// that much damage to each creature that player controls."
    Dragon,
}

fn dealer(g: &mut Game, kind: Dealer, whose: PlayerId) -> Fighter {
    let name = match kind {
        Dealer::Zombie | Dealer::FirstStriker => "Walking Corpse",
        Dealer::Human => "Selfless Cathar",
        Dealer::Wolf => "Darkthicket Wolf",
        Dealer::Werewolf | Dealer::HumanWerewolf => "Grizzled Outcasts",
        Dealer::Horde => "Unbreathing Horde",
    };
    let id = g.put(name, whose);
    let (power, toughness) = match kind {
        Dealer::Zombie | Dealer::FirstStriker | Dealer::Horde | Dealer::Wolf => (2, 2),
        Dealer::Human => (1, 1),
        Dealer::Werewolf => (7, 7),
        Dealer::HumanWerewolf => (4, 4),
    };
    match kind {
        Dealer::Werewolf => {
            let o = g.state.get_object_mut(id).unwrap();
            (o.is_transformed, o.name) = (true, "Krallenhorde Wantons".into());
        }
        Dealer::FirstStriker => {
            let fork = g.put("Sharpened Pitchfork", whose);
            g.state.get_object_mut(fork).unwrap().attached_to = Some(id);
        }
        Dealer::Horde => { g.state.get_object_mut(id).unwrap().counters.insert(CounterType::PlusOnePlusOne, 2); }
        _ => {}
    }
    Fighter {
        id, whose, horde: kind == Dealer::Horde, human: matches!(kind, Dealer::Human | Dealer::HumanWerewolf),
        werewolf: matches!(kind, Dealer::Werewolf | Dealer::HumanWerewolf | Dealer::Wolf), first: kind == Dealer::FirstStriker,
        power, toughness, counters: if kind == Dealer::Horde { 2 } else { 0 }, marked: 0, alive: true,
    }
}

/// Where an Inquisitor's Flail is: "If equipped creature would deal combat
/// damage, it deals double that damage instead. If another creature would deal
/// combat damage to equipped creature, it deals double that damage to equipped
/// creature instead."
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flail { Nowhere, Horde, Dealer, TwoOnDealer }

/// An Unbreathing Horde about to be dealt damage, and what else is there.
struct Set {
    /// Who controls the Horde.
    who: PlayerId,
    by: By,
    active: PlayerId,
    kinds: Vec<Dealer>,
    counters: u32,
    /// A second Horde of theirs.
    second: bool,
    shields: &'static [Shield],
    /// It is the other player's card.
    taken: bool,
    /// With a Glorious Anthem: "Creatures you control get +1/+1."
    anthem: bool,
    flail: Flail,
    saved: bool,
}

/// The Horde is dealt the damage and each question is answered each way: how
/// many there were.
fn a_horde_is_dealt_damage(e: &mut Every, set: &Set) -> usize {
    let Set { who, by, active, shields, .. } = *set;
    let mut g = Game::new(Step::PrecombatMain, active);
    let more = u32::from(set.anthem);
    if set.anthem { g.put("Glorious Anthem", who); }
    let horde = |g: &mut Game, n: u32| {
        let id = g.put("Unbreathing Horde", if set.taken { other(who) } else { who });
        if set.taken { g.state.change_control(id, who); }
        let o = g.state.get_object_mut(id).unwrap();
        o.summoning_sick = false;
        if n > 0 { o.counters.insert(CounterType::PlusOnePlusOne, n); }
        Fighter { id, whose: who, horde: true, human: false, werewolf: false, first: false, power: n + more, toughness: n + more, counters: n, marked: 0, alive: true }
    };
    let h = horde(&mut g, set.counters);
    let dealers: Vec<Fighter> = set.kinds.iter().map(|&k| dealer(&mut g, k, other(who))).collect();
    let second = set.second.then(|| (horde(&mut g, 2), (by != By::Dragon).then(|| dealer(&mut g, Dealer::Zombie, other(who)))));
    let beside = (by == By::Dragon).then(|| dealer(&mut g, Dealer::Human, who));
    let dragon = (by == By::Dragon).then(|| g.put("Balefire Dragon", other(who)));
    let mut flails = Vec::new();
    for on in match set.flail { Flail::Nowhere => vec![], Flail::Horde => vec![h.id], Flail::Dealer => vec![dealers[0].id], Flail::TwoOnDealer => vec![dealers[0].id; 2] } {
        let id = g.put("Inquisitor's Flail", who);
        g.state.get_object_mut(id).unwrap().attached_to = Some(on);
        flails.push(on);
    }
    let prey = (by == By::Fight).then(|| g.hand("Prey Upon", active));
    let spare = shields.contains(&Shield::Spare).then(|| g.hand("Spare from Evil", who));
    let mist = shields.contains(&Shield::Moonmist).then(|| g.hand("Moonmist", who));
    for p in [P0, P1] { g.library("Forest", p, 3); }
    g.start();

    // To where the damage is about to be dealt.
    match by {
        By::Blocked(_) => {
            let mut attackers = vec![h.id];
            let mut blocks: Vec<(ObjectId, ObjectId)> = dealers.iter().map(|d| (d.id, h.id)).collect();
            if let Some((x, Some(y))) = &second { attackers.push(x.id); blocks.push((y.id, x.id)); }
            g.attack(&attackers);
            g.block(&blocks);
        }
        By::Blocking => {
            let mut attackers = vec![dealers[0].id];
            let mut blocks = vec![(h.id, dealers[0].id)];
            if let Some((x, Some(y))) = &second { attackers.push(y.id); blocks.push((x.id, y.id)); }
            g.attack(&attackers);
            g.block(&blocks);
        }
        By::Fight => {
            add_mana(&mut g.state, active, &[(ManaType::Green, 1)]);
            let at = if active == who { [h.id, dealers[0].id] } else { [dealers[0].id, h.id] };
            // Asked for one at a time as it is cast.
            g.cast(active, prey.unwrap(), &[]);
            for t in at { g.answer(ResolvedChoice::ChosenTargetSet(vec![obj(t)])); }
            assert_eq!(g.state.get_object(prey.unwrap()).unwrap().targets, at.map(obj), "{}", g.asked());
        }
        By::Dragon => {
            g.attack(&[dragon.unwrap()]);
            g.block(&[]);
            while g.state.stack.is_empty() { g.pass(); }
            assert_eq!(g.life(who), 14);
        }
    }
    // What else prevents it.
    let mut p = Prevented { fighters: vec![h.clone()], spared: None, possessed: vec![], moonmist: false, flails, saved: set.saved, questions: 0 };
    p.fighters.extend(dealers.iter().cloned());
    if let Some((x, y)) = &second { p.fighters.push(x.clone()); p.fighters.extend(y.clone()); }
    p.fighters.extend(beside.clone());
    for on in [(Shield::PossessedHorde, Some(h.id)), (Shield::PossessedDealer, dealers.first().map(|d| d.id).or(dragon))] {
        let (shield, Some(on)) = on else { continue };
        if !shields.contains(&shield) { continue; }
        g.interrupt(move |s, r| {
            let id = named_permanent(s, r, "Ghostly Possession", who);
            s.get_object_mut(id).unwrap().attached_to = Some(on);
        });
        p.possessed.push(on);
    }
    if let Some(mist) = mist {
        g.give_priority(who);
        add_mana(&mut g.state, who, &[(ManaType::Green, 2)]);
        g.cast(who, mist, &[]);
        g.resolve();
        p.moonmist = true;
        for f in &mut p.fighters {
            if f.human && f.werewolf { (f.human, f.power, f.toughness) = (false, 7, 7); }
        }
    }
    if let Some(spare) = spare {
        g.give_priority(who);
        add_mana(&mut g.state, who, &[(ManaType::White, 2)]);
        g.cast(who, spare, &[]);
        g.resolve();
        p.spared = Some(who);
    }

    match by {
        By::Fight => {
            g.pass();
            g.pass();
            let (a, d) = (&p.fighters[0], &p.fighters[1]);
            let pieces = [Piece { by: a.id, to: d.id, amount: a.power }, Piece { by: d.id, to: a.id, amount: d.power }];
            p.dealt(&mut g, e, &pieces, false);
            assert_eq!(g.zone(prey.unwrap()), Some(Zone::Graveyard), "{}", g.asked());
        }
        By::Dragon => {
            g.pass();
            g.pass();
            let id = dragon.unwrap();
            p.fighters.push(Fighter { id, whose: other(who), horde: false, human: false, werewolf: false, first: false, power: 6, toughness: 6, counters: 0, marked: 0, alive: true });
            let pieces: Vec<Piece> = p.fighters.iter().filter(|f| f.whose == who).map(|f| Piece { by: id, to: f.id, amount: 6 }).collect();
            p.dealt(&mut g, e, &pieces, false);
            assert_eq!(g.life(who), 14);
        }
        By::Blocked(_) | By::Blocking => {
            // Who is dealt damage by whom, and how the one with several
            // blockers divides its own.
            let mut pairs: Vec<(ObjectId, Vec<ObjectId>)> = vec![(h.id, dealers.iter().map(|d| d.id).collect())];
            if let Some((x, Some(y))) = &second { pairs.push((x.id, vec![y.id])); }
            g.pass();
            g.pass();
            // CR 510.4: with first strike there, a step of its own first.
            let steps = if p.fighters.iter().any(|f| f.first) { vec![true, false] } else { vec![false] };
            for first in steps {
                if !first && p.fighters.iter().any(|f| f.first) { g.pass(); g.pass(); }
                let mut divided: BTreeMap<ObjectId, u32> = BTreeMap::new();
                let mut left = p.of(h.id).power;
                while let Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::AssignCombatDamage { attacker, blocker, min, max, options, .. }, .. })
                    = g.state.awaiting_action.clone()
                {
                    assert_eq!((attacker, min, max), (h.id, 0, left), "{}", g.asked());
                    // One to each while there is any, the last taking the rest.
                    divided.insert(blocker, 1);
                    left -= 1;
                    g.answer(ResolvedChoice::ChosenIndex(1, options[1].clone()));
                }
                let mut pieces = Vec::new();
                for (x, ys) in &pairs {
                    let x = p.of(*x);
                    let there: Vec<&Fighter> = ys.iter().map(|y| p.of(*y)).filter(|y| y.alive).collect();
                    if !x.alive { continue; }
                    for y in &there {
                        if y.first == first { pieces.push(Piece { by: y.id, to: x.id, amount: y.power }); }
                    }
                    if x.first != first { continue; }
                    let rest: Vec<&&Fighter> = there.iter().filter(|y| !divided.contains_key(&y.id)).collect();
                    for y in &there {
                        let amount = divided.get(&y.id).copied().unwrap_or(if rest[0].id == y.id && x.id == h.id { left } else if x.id == h.id { 0 } else { x.power });
                        pieces.push(Piece { by: x.id, to: y.id, amount });
                    }
                }
                p.dealt(&mut g, e, &pieces, true);
            }
            assert_eq!((g.life(P0), g.life(P1)), (20, 20), "nothing got through: {}", g.asked());
        }
    }
    p.questions
}

/// CR 616.1: "If two or more replacement and/or prevention effects are
/// attempting to modify the way an event affects an object or player, the
/// affected object's controller ... chooses one to apply"; 616.1e: "Any of the
/// applicable replacement and/or prevention effects may be chosen"; 616.1f:
/// "this process is repeated (taking into account only replacement or
/// prevention effects that would now be applicable) until there are no more
/// left to apply"; "If two or more players have to make these choices at the
/// same time, choices are made in APNAP order".
///
/// Unbreathing Horde: "If this creature would be dealt damage, prevent that
/// damage and remove a +1/+1 counter from it", and of its rulings
/// (2011-09-22): "Only one +1/+1 counter will be removed, no matter how much
/// damage is prevented." So the choice is worth something: with another
/// prevention chosen, no counter is removed. And CR 510.2: "all combat damage
/// that's been assigned is dealt simultaneously", and 701.14a of a fight:
/// until the last choice is made nothing of it has happened.
///
/// Two effects that both prevent the damage and do nothing else are one
/// answer, and offered as one.
#[test]
fn every_damage_an_unbreathing_horde_would_be_dealt_is_prevented_by_the_effect_its_controller_chooses() {
    each_horde_is_dealt_damage(&[By::Blocked(1), By::Blocking, By::Fight, By::Dragon],
        "an Unbreathing Horde of either player's with one to three counters, attacking and blocked by one, blocking one, in a fight \
         by Prey Upon of either player's, or dealt damage by Balefire Dragon's ability beside another creature; what else deals it \
         damage a Zombie, a Human, a Werewolf, a Human Werewolf, one with first strike or another Horde; Spare from Evil, Ghostly \
         Possession on either side, Moonmist, two of them or none; a second Horde of the same player's in the same combat, or dealt \
         the Dragon's damage, or not; each question answered each way");
}

/// The same where one answer is for the damage of several creatures: with
/// another prevention chosen for all of it, no counter is removed, and with
/// the Horde's own chosen for some of it, or alone in applying to some, one.
#[test]
fn every_damage_two_or_three_blockers_would_deal_an_unbreathing_horde_is_prevented_by_the_effects_its_controller_chooses() {
    each_horde_is_dealt_damage(&[By::Blocked(2), By::Blocked(3)],
        "an Unbreathing Horde of either player's with one or two counters, attacking and blocked by two or three; what blocks it two \
         in order of a Zombie, a Human, a Werewolf, a Human Werewolf, one with first strike and another Horde, one of a kind or of \
         two, or two of these in one order and a Zombie; Spare from Evil, Ghostly Possession on the Horde or on the first of them, \
         Moonmist, two of them or none; each question answered each way");
}

fn each_horde_is_dealt_damage(ways: &[By], range: &str) {
    let questions = std::cell::Cell::new(0);
    every(range, |e| {
        let who = e.one(&[P0, P1]);
        let by = e.one(ways);
        let active = match by {
            By::Blocked(_) => who,
            By::Blocking | By::Dragon => other(who),
            By::Fight => e.one(&[P0, P1]),
        };
        let kinds: Vec<Dealer> = match by {
            By::Dragon => vec![],
            // The two of every order are By::Blocked(2)'s; a third beside them.
            By::Blocked(3) => {
                let i = e.of(DEALERS.len());
                vec![DEALERS[i], e.one(&DEALERS[i..]), Dealer::Zombie]
            }
            By::Blocked(2) => vec![e.one(&DEALERS), e.one(&DEALERS)],
            _ => vec![e.one(&DEALERS)],
        };
        // With one dealer, any number of counters; with more, one that leaves
        // a Horde in play and one that does not.
        let counters = if kinds.len() < 2 { e.number(1..=3) as u32 } else { e.number(1..=2) as u32 };
        let two = by != By::Fight && kinds.len() < 2 && e.yes();
        let shields = e.one(&SHIELDS);

        let set = Set { who, by, active, kinds, counters, second: two, shields, taken: false, anthem: false, flail: Flail::Nowhere, saved: false };
        questions.set(questions.get() + a_horde_is_dealt_damage(e, &set));
    });
    println!("{} questions asked", questions.get());
}

/// The same choice for a Horde that is the other player's card ("the affected
/// object's controller ... chooses one to apply", CR 616.1), for one with no
/// counter that a Glorious Anthem keeps alive (its ruling of 2011-09-22: "any
/// damage dealt to it will still be prevented, even though no counter will be
/// removed"), and beside an Inquisitor's Flail. The Flail's effect is one more
/// that may be chosen, once (CR 614.5: "it gets only one opportunity to affect
/// an event"), and what may prevent the damage is asked about again, of twice
/// as much; the Flail's own ruling (2011-09-22) has a second one double it
/// again.
#[test]
fn every_effect_on_damage_to_an_unbreathing_horde_is_its_controllers_to_order_whoever_owns_it() {
    let questions = std::cell::Cell::new(0);
    every("an Unbreathing Horde of either player's with one or two counters, or none beside a Glorious Anthem, attacking and \
           blocked by one, blocking one, or in a fight by Prey Upon of either player's; what deals it damage a Zombie, a Human, a \
           Wolf, a Werewolf, a Human Werewolf, one with first strike or another Horde; an Inquisitor's Flail on the one, on the \
           other or two on the other; or none, the Horde its controller's card or the other player's, and the game saved and loaded \
           with every question open but the first; Spare from Evil, Ghostly Possession on either, Moonmist or none; each question \
           answered each way", |e| {
        let who = e.one(&[P0, P1]);
        let by = e.one(&[By::Blocked(1), By::Blocking, By::Fight]);
        let active = match by { By::Blocking => other(who), By::Fight => e.one(&[P0, P1]), _ => who };
        let kinds = vec![e.one(&[&DEALERS[..], &[Dealer::Wolf]].concat())];
        let counters = e.number(0..=2) as u32;
        let flail = e.one(&[Flail::Nowhere, Flail::Horde, Flail::Dealer, Flail::TwoOnDealer]);
        let set = Set {
            who, by, active, kinds, counters, second: false, shields: e.one(&SHIELDS[..5]),
            taken: flail == Flail::Nowhere && e.yes(), anthem: counters == 0, flail, saved: flail == Flail::Nowhere,
        };
        questions.set(questions.get() + a_horde_is_dealt_damage(e, &set));
    });
    println!("{} questions asked", questions.get());
}

// ------------------------------- 118.3, 118.12: what is paid as something resolves

const MANA: [ManaType; 6] = [ManaType::White, ManaType::Blue, ManaType::Black, ManaType::Red, ManaType::Green, ManaType::Colorless];
const W: usize = 0;
const B: usize = 2;
const C: usize = 5;

/// Mana by type, in the order of [`MANA`].
type Pool = [u32; 6];

/// What is there to tap for mana.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Source { Swamp, Forest, Chapel, Drownyard, Grotto, SolRing, Pilgrim }
const SOURCES: [Source; 7] = [Source::Swamp, Source::Forest, Source::Chapel, Source::Drownyard, Source::Grotto, Source::SolRing, Source::Pilgrim];

impl Source {
    fn card(self) -> &'static str {
        match self {
            Self::Swamp => "Swamp", Self::Forest => "Forest", Self::Chapel => "Isolated Chapel", Self::Drownyard => "Nephalia Drownyard",
            Self::Grotto => "Shimmering Grotto", Self::SolRing => "Sol Ring", Self::Pilgrim => "Avacyn's Pilgrim",
        }
    }
    /// Its mana abilities: the generic mana each costs beside "{T}", and what
    /// each of its choices adds.
    fn makes(self) -> Vec<(u32, usize, u32)> {
        match self {
            Self::Swamp => vec![(0, B, 1)],
            Self::Forest => vec![(0, 4, 1)],
            // "{T}: Add {W} or {B}."
            Self::Chapel => vec![(0, W, 1), (0, B, 1)],
            // "{T}: Add {C}."
            Self::Drownyard => vec![(0, C, 1)],
            // "{T}: Add {C}. {1}, {T}: Add one mana of any color."
            Self::Grotto => vec![(0, C, 1), (1, 0, 1), (1, 1, 1), (1, 2, 1), (1, 3, 1), (1, 4, 1)],
            // "{T}: Add {C}{C}."
            Self::SolRing => vec![(0, C, 2)],
            // "{T}: Add {W}."
            Self::Pilgrim => vec![(0, W, 1)],
        }
    }
}

/// Every way `cost` (generic, black) can be paid by hand from `pool` and the
/// sources that can be tapped, `free`: which are tapped, and what is left in
/// the pool. Any of them at any time and in any order, for any of what they
/// make (CR 605.3a), each once (its "{T}"), each paid for from the pool.
fn ways(sources: &[Source], free: u32, pool: Pool, cost: (u32, u32)) -> BTreeSet<(u32, Pool)> {
    /// The pools left once `n` of any type have been paid out of `pool`.
    fn less(pool: Pool, n: u32) -> BTreeSet<Pool> {
        let mut out = BTreeSet::from([pool]);
        for _ in 0..n {
            out = out.iter().flat_map(|p| (0..6).filter(|&k| p[k] > 0).map(|k| { let mut p = *p; p[k] -= 1; p }).collect::<Vec<_>>()).collect();
        }
        out
    }
    let (mut seen, mut next) = (BTreeSet::new(), vec![(0u32, pool)]);
    while let Some((tapped, pool)) = next.pop() {
        if !seen.insert((tapped, pool)) { continue; }
        for (i, s) in sources.iter().enumerate().filter(|(i, _)| (free & !tapped) >> i & 1 == 1) {
            for (costs, kind, n) in s.makes() {
                for mut p in less(pool, costs) {
                    p[kind] += n;
                    next.push((tapped | 1 << i, p));
                }
            }
        }
    }
    seen.into_iter().filter(|(_, p)| p[B] >= cost.1).flat_map(|(tapped, mut p)| {
        p[B] -= cost.1;
        less(p, cost.0).into_iter().map(move |p| (tapped, p))
    }).collect()
}

/// The payments of the pool made as something resolves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pays {
    /// "At the beginning of your upkeep, you may pay {2}{B}{B}. If you do,
    /// transform this creature": Screeching Bat, and Stalking Vampire.
    Bat { back: bool },
    /// "Whenever another creature you control with power 2 or less enters,
    /// you may pay {1}. If you do, draw a card": Mentor of the Meek.
    Mentor,
    /// "Counter target spell unless its controller pays {1}. That player
    /// discards a card": Frightful Delusion.
    Delusion,
}

/// `who` about to pay: the ability, or the Delusion, on the stack and both
/// to pass; whose ability it is or what it would counter, and the card in
/// hand.
fn about_to_pay(pays: Pays, who: PlayerId) -> (Game, ObjectId, ObjectId) {
    let mut g = match pays {
        Pays::Bat { .. } => Game::new(Step::EndStep, other(who)),
        Pays::Mentor => Game::new(Step::PrecombatMain, who),
        Pays::Delusion => Game::new(Step::PrecombatMain, who),
    };
    for p in [P0, P1] { g.library("Forest", p, 5); }
    let of = match pays {
        Pays::Bat { .. } => g.put("Screeching Bat", who),
        Pays::Mentor => g.put("Mentor of the Meek", who),
        Pays::Delusion => g.hand("Grizzly Bears", who),
    };
    if pays == (Pays::Bat { back: true }) {
        let o = g.state.get_object_mut(of).unwrap();
        (o.is_transformed, o.name) = (true, "Stalking Vampire".into());
    }
    let held = g.hand("Coral Merfolk", who);
    let second = if pays == Pays::Delusion { g.hand("Frightful Delusion", other(who)) } else { g.hand("Grizzly Bears", who) };
    g.start();
    match pays {
        Pays::Bat { .. } => while g.state.stack.is_empty() { g.pass(); },
        Pays::Mentor => {
            add_mana(&mut g.state, who, &[(ManaType::Green, 2)]);
            g.cast(who, second, &[]);
            g.resolve();
        }
        Pays::Delusion => {
            add_mana(&mut g.state, who, &[(ManaType::Green, 2)]);
            g.cast(who, of, &[]);
            add_mana(&mut g.state, other(who), &[(ManaType::Blue, 3)]);
            g.cast(other(who), second, &[obj(of)]);
        }
    }
    assert_eq!(g.state.stack.len(), if pays == Pays::Delusion { 2 } else { 1 }, "{}", g.asked());
    (g, of, held)
}

/// A payment of `who`'s that something asks for as it resolves.
struct Paying<'a> {
    pays: Pays,
    who: PlayerId,
    of: ObjectId,
    held: ObjectId,
    /// What there is to tap, by kind and by id, which of it can be, and what
    /// floats.
    sources: &'a [Source],
    ids: &'a [ObjectId],
    free: u32,
    floats: Pool,
    /// Every way by hand ([`ways`]).
    ways: &'a BTreeSet<(u32, Pool)>,
}

impl Paying<'_> {
    /// It resolves, and is paid for or not: with what, if it is.
    fn goes(&self, e: &mut Every, g: &mut Game) -> Option<Vec<Source>> {
        let Self { pays, who, of, held, sources, ids, free, floats, ways } = *self;
        let library = g.state.get_player(who).library_order.len();
        let before: Vec<bool> = ids.iter().map(|&id| g.state.get_object(id).unwrap().tapped).collect();
        g.pass();
        g.pass();

        let what = || format!("{pays:?} with {sources:?}, {free:b} to tap, {floats:?} floating: {}", g.asked());
        let can = !ways.is_empty();
        let says = if can || pays == Pays::Delusion {
            let (asked, choice) = g.prompt();
            assert_eq!(asked, who, "{}", what());
            let says = e.yes();
            let answer = match (&choice, pays) {
                (ResolutionChoiceKind::YesNo { .. }, Pays::Bat { .. } | Pays::Mentor) => ResolvedChoice::YesNoDecision(says),
                (ResolutionChoiceKind::PayOrNot { .. }, Pays::Delusion) => ResolvedChoice::PayDecision(says),
                _ => panic!("{choice:?}: {}", what()),
            };
            if says && !can {
                // Not a choice there is: the question stands, and nothing is
                // tapped or spent.
                let no = Action::ResolveChoice { choice: ResolvedChoice::PayDecision(false) };
                assert_eq!(g.legal().actions, vec![no], "a yes is not offered: {}", what());
                let of = |s: &GameState| (format!("{:?}", s.awaiting_action), s.all_objects_in_zone(Zone::Battlefield).iter().map(|o| (o.id, o.tapped)).collect::<Vec<_>>(),
                    s.get_player(who).mana_pool.clone(), s.stack.len());
                let (before, what) = (of(&g.state), what());
                g.answer(answer);
                assert_eq!(of(&g.state), before, "a yes that cannot be paid is not taken: {what}");
                g.answer(ResolvedChoice::PayDecision(false));
                false
            } else {
                g.answer(answer);
                says
            }
        } else {
            assert!(g.state.awaiting_action.is_none(), "nothing can pay it, and nobody is asked: {}", what());
            false
        };
        if pays == Pays::Delusion {
            // One card in hand, and it is discarded, paid or not.
            assert_eq!(g.zone(held), Some(Zone::Graveyard), "{}", g.asked());
        }
        assert!(g.state.awaiting_action.is_none(), "{}", g.asked());

        // What the payment, or none, brought about.
        match pays {
            Pays::Bat { back } => assert_eq!(g.state.get_object(of).unwrap().is_transformed, back != says, "{}", g.asked()),
            Pays::Mentor => assert_eq!(g.state.get_player(who).library_order.len(), library - usize::from(says), "{}", g.asked()),
            Pays::Delusion => assert_eq!(g.zone(of), Some(if says { Zone::Stack } else { Zone::Graveyard }), "{}", g.asked()),
        }
        let is_tapped: u32 = ids.iter().enumerate().filter(|(i, id)| !before[*i] && g.state.get_object(**id).unwrap().tapped).fold(0, |m, (i, _)| m | 1 << i);
        let left: Pool = MANA.map(|m| g.state.get_player(who).mana_pool.get(m));
        let what = || format!("{pays:?} with {sources:?}, {free:b} to tap, {floats:?} floating: tapped {is_tapped:b}, left {left:?}; {}", g.asked());
        if says {
            assert!(ways.contains(&(is_tapped, left)), "no way by hand taps these and leaves this: {}", what());
            assert!(!ways.iter().any(|(t, _)| t & is_tapped == *t && *t != is_tapped), "some of them would have done: {}", what());
            Some(sources.iter().enumerate().filter(|(i, _)| is_tapped >> i & 1 == 1).map(|(_, &s)| s).collect())
        } else {
            assert_eq!((is_tapped, left), (0, floats), "{}", what());
            None
        }
    }
}

/// CR 118.3: "A player can't pay a cost without having the necessary resources
/// to pay it fully." CR 605.3a: a player may activate a mana ability "whenever
/// a rule or effect asks for a mana payment, even if it's in the middle of
/// casting or resolving a spell". CR 302.6: not that of a creature that has
/// just come, whose cost has "{T}" in it. CR 118.12: "The 'If [a player]
/// [does, doesn't, or can't]' clause checks whether the player chose to pay
/// an optional cost or started to pay a mandatory cost".
///
/// So it is paid exactly where some of the sources, tapped by hand in some
/// order, each for something, would pay it; for a set of them none of which
/// the cost could do without, and nothing else is tapped; and the pool holds
/// what floated in it and what they made, less what they and the cost took.
#[test]
fn every_payment_made_as_something_resolves_is_made_exactly_where_the_sources_can_make_it() {
    let known: RefCell<BTreeMap<(Vec<Source>, u32, Pool, (u32, u32)), BTreeSet<(u32, Pool)>>> = RefCell::default();
    let begun: RefCell<BTreeMap<(usize, PlayerId), (Game, ObjectId, ObjectId)>> = RefCell::default();
    let paid_with = RefCell::new(BTreeSet::new());
    every("the upkeep ability of Screeching Bat and of Stalking Vampire, Mentor of the Meek's and Frightful Delusion's, either \
           player's to pay; with every combination of none to four sources for the first two and none to three for the others, \
           out of a Swamp, a Forest, an Isolated Chapel, a Nephalia Drownyard, a Shimmering Grotto, a Sol Ring and an Avacyn's \
           Pilgrim, some of a kind among them; one of them tapped or none, a Pilgrim there since the turn before or just come; \
           nothing, one black or one colorless mana floating; paid for and not", |e| {
        let all = [Pays::Bat { back: false }, Pays::Bat { back: true }, Pays::Mentor, Pays::Delusion];
        let which = e.of(4);
        let pays = all[which];
        let who = e.one(&[P0, P1]);
        let cost = if matches!(pays, Pays::Bat { .. }) { (2, 2) } else { (1, 0) };
        let mut sources: Vec<Source> = Vec::new();
        for _ in 0..if matches!(pays, Pays::Bat { .. }) { 4 } else { 3 } {
            let from = sources.last().map_or(0, |&s| s as usize);
            // One more, of the same kind or one after it; or no more.
            let k = e.of(SOURCES.len() - from + 1);
            if k == 0 { break; }
            sources.push(SOURCES[from + k - 1]);
        }
        let mut kinds = sources.clone();
        kinds.dedup();
        let tapped = match e.of(kinds.len() + 1) { 0 => None, k => sources.iter().position(|&s| s == kinds[k - 1]) };
        let new = sources.contains(&Source::Pilgrim) && tapped.is_none_or(|t| sources[t] != Source::Pilgrim) && e.yes();
        let floats: Pool = e.one(&[[0; 6], [0, 0, 1, 0, 0, 0], [0, 0, 0, 0, 0, 1]]);

        let (mut g, of, held) = begun.borrow_mut().entry((which, who)).or_insert_with(|| about_to_pay(pays, who)).clone();
        let ids: Vec<ObjectId> = sources.iter().enumerate().map(|(i, s)| {
            let id = g.put(s.card(), who);
            let o = g.state.get_object_mut(id).unwrap();
            (o.tapped, o.summoning_sick) = (tapped == Some(i), *s == Source::Pilgrim && new);
            id
        }).collect();
        // Every Pilgrim there has come at the same time.
        let free = (0..sources.len()).filter(|&i| tapped != Some(i) && !(new && sources[i] == Source::Pilgrim)).fold(0, |m, i| m | 1 << i);
        for (k, n) in floats.iter().enumerate() { add_mana(&mut g.state, who, &[(MANA[k], *n)]); }
        let ways = known.borrow_mut().entry((sources.clone(), free, floats, cost)).or_insert_with(|| ways(&sources, free, floats, cost)).clone();
        let paying = Paying { pays, who, of, held, sources: &sources, ids: &ids, free, floats, ways: &ways };
        if let Some(with) = paying.goes(e, &mut g) {
            paid_with.borrow_mut().extend(with.into_iter().map(|s| (matches!(pays, Pays::Bat { .. }), s)));
        }
    });
    assert_eq!(paid_with.into_inner().len(), 14, "each kind of source has paid for the Bat, and for {{1}}");
}

/// Whose card a source is counts for nothing: a player taps what they control
/// (CR 602.2: "Only an object's controller (or its owner, if it doesn't have a
/// controller) can activate its activated ability"), and nothing of the other
/// player's. And Stony Silence, whoever controls it: "Activated abilities
/// of artifacts can't be activated", mana abilities too (its ruling of
/// 2017-03-14).
#[test]
fn every_payment_made_as_something_resolves_is_made_with_what_its_player_controls_and_may_activate() {
    let known: RefCell<BTreeMap<(Vec<Source>, u32, (u32, u32)), BTreeSet<(u32, Pool)>>> = RefCell::default();
    let begun: RefCell<BTreeMap<(usize, PlayerId), (Game, ObjectId, ObjectId)>> = RefCell::default();
    let paid = std::cell::Cell::new([0; 3]);
    every("the upkeep ability of Screeching Bat and of Stalking Vampire, Mentor of the Meek's and Frightful Delusion's, either \
           player's to pay; with every combination of two to four sources for the first two and none to two for the others, out \
           of a Swamp, an Isolated Chapel, a Shimmering Grotto, a Sol Ring and an Avacyn's Pilgrim, some of a kind among them, \
           each its controller's card, or each the other player's; the other player with a Swamp of each player's and a Sol Ring \
           of their own; either player with Stony Silence, or neither; paid for and not", |e| {
        const OF: [Source; 5] = [Source::Swamp, Source::Chapel, Source::Grotto, Source::SolRing, Source::Pilgrim];
        let which = e.of(4);
        let pays = [Pays::Bat { back: false }, Pays::Bat { back: true }, Pays::Mentor, Pays::Delusion][which];
        let who = e.one(&[P0, P1]);
        let bat = matches!(pays, Pays::Bat { .. });
        let (cost, least, most) = if bat { ((2, 2), 2, 4) } else { ((1, 0), 0, 2) };
        let (mut sources, mut from) = (Vec::new(), 0);
        while sources.len() < most {
            // One more, of the same kind or one after it; or no more.
            let stop = usize::from(sources.len() >= least);
            let k = e.of(OF.len() - from + stop);
            if stop == 1 && k == 0 { break; }
            from += k - stop;
            sources.push(OF[from]);
        }
        let (taken, silence) = (e.yes(), e.one(&[None, Some(who), Some(other(who))]));

        let (mut g, of, held) = begun.borrow_mut().entry((which, who)).or_insert_with(|| about_to_pay(pays, who)).clone();
        let put = |g: &mut Game, s: Source, owner: PlayerId, whose: PlayerId| {
            let id = g.put(s.card(), owner);
            g.state.change_control(id, whose);
            g.state.get_object_mut(id).unwrap().summoning_sick = false;
            id
        };
        let ids: Vec<ObjectId> = sources.iter().map(|&s| put(&mut g, s, if taken { other(who) } else { who }, who)).collect();
        let theirs = [(Source::Swamp, who), (Source::Swamp, other(who)), (Source::SolRing, other(who))].map(|(s, owner)| put(&mut g, s, owner, other(who)));
        if let Some(p) = silence { g.put("Stony Silence", p); }
        g.state.forget_events();
        let free = (0..sources.len()).filter(|&i| silence.is_none() || sources[i] != Source::SolRing).fold(0, |m, i| m | 1 << i);
        let ways = known.borrow_mut().entry((sources.clone(), free, cost)).or_insert_with(|| ways(&sources, free, [0; 6], cost)).clone();
        let paying = Paying { pays, who, of, held, sources: &sources, ids: &ids, free, floats: [0; 6], ways: &ways };
        if paying.goes(e, &mut g).is_some() {
            let mut n = paid.get();
            n[0] += 1;
            n[1] += usize::from(taken);
            n[2] += usize::from(silence.is_some());
            paid.set(n);
        }
        for id in theirs { assert!(!g.state.get_object(id).unwrap().tapped, "the other player's: {}", g.asked()); }
        assert!(MANA.iter().all(|&m| g.state.get_player(other(who)).mana_pool.get(m) == 0), "{}", g.asked());
    });
    assert!(paid.get().iter().all(|&n| n > 100), "paid so often, with the other's cards, under Stony Silence: {:?}", paid.get());
}

// ------------------------------- 303.4c, 702.5a: an Aura whose enchant ability has a quality

/// What an Aura of the test's own may be on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Enchant { YouControl, YouDont, Vampire, Nonblack, Flying, Power4 }
const ENCHANTS: [Enchant; 6] = [Enchant::YouControl, Enchant::YouDont, Enchant::Vampire, Enchant::Nonblack, Enchant::Flying, Enchant::Power4];

impl Enchant {
    fn words(self) -> &'static str {
        match self {
            Self::YouControl => "creature you control",
            Self::YouDont => "creature you don't control",
            Self::Vampire => "Vampire creature",
            Self::Nonblack => "nonblack creature",
            Self::Flying => "creature with flying",
            Self::Power4 => "creature with power 4 or greater",
        }
    }
}

/// "Enchant [quality]", and nothing more. No Aura of the pool has a quality
/// in its enchant ability.
struct Choosy(Enchant);

impl CardBehavior for Choosy {
    fn card_data(&self) -> CardData {
        CardData {
            name: format!("Hold on a {}", self.0.words()),
            cost: Some(ManaCost::new(vec![ManaSymbol::Generic(1)])),
            card_types: vec![CardType::Enchantment],
            subtypes: vec!["Aura".into()],
            oracle_text: format!("Enchant {}", self.0.words()),
            ..Default::default()
        }
    }
    fn target_requirement(&self) -> TargetRequirement {
        TargetRequirement::CreatureWithFilter(match self.0 {
            Enchant::YouControl => TargetFilter::YouControl,
            Enchant::YouDont => TargetFilter::YouDontControl,
            Enchant::Vampire => TargetFilter::HasSubtype("Vampire".into()),
            Enchant::Nonblack => TargetFilter::Nonblack,
            Enchant::Flying => TargetFilter::HasKeyword(Keyword::Flying),
            Enchant::Power4 => TargetFilter::PowerAtLeast(4),
        })
    }
    fn on_resolve(&self, state: &mut GameState, id: ObjectId, targets: &[Target], registry: &CardRegistry) {
        mtg_engine::cards::helpers::resolve_aura(state, id, targets, registry);
    }
}

/// What the words may ask of the creature, as it is and as it will be once
/// what lasts until end of turn has ended.
#[derive(Clone, Copy, Debug)]
struct Host { controller: PlayerId, vampire: bool, black: bool, flying: bool, power: i32 }

impl Host {
    fn is_what(&self, words: Enchant, you: PlayerId) -> bool {
        match words {
            Enchant::YouControl => self.controller == you,
            Enchant::YouDont => self.controller != you,
            Enchant::Vampire => self.vampire,
            Enchant::Nonblack => !self.black,
            Enchant::Flying => self.flying,
            Enchant::Power4 => self.power >= 4,
        }
    }
}

/// What happens to the creature or the Aura.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turns {
    Nothing,
    /// The other player gains control of the creature, for good or until end
    /// of turn.
    HostTaken, HostTakenForTheTurn,
    AuraTaken, BothTaken,
    /// It loses the quality or gains it, for good or until end of turn.
    Vampire, Black, Flies, Lands, Grows, Shrinks,
    /// It leaves; it leaves and comes back.
    Dies, Exiled, GoneAndBack,
}

/// CR 303.4c: "If an Aura is enchanting an illegal object or player as defined
/// by its enchant ability and other applicable effects, the object it was
/// attached to no longer exists, or the player it was attached to has left the
/// game, the Aura is put into its owner's graveyard. (This is a state-based
/// action. See rule 704.)" CR 702.5a: "Enchant [object or player]" is what "an
/// Aura spell can target and what an Aura can enchant". 704.3: checked where a
/// player would get priority, and once in the cleanup step, where what lasted
/// until end of turn has ended (514.2) and a player gets priority only if a
/// state-based action was performed (514.3a). "You" is the Aura's controller.
#[test]
fn every_aura_with_a_quality_in_its_enchant_ability_stays_while_the_creature_has_it() {
    let mut reg = registry();
    reg.register(Box::new(Interruption));
    for words in ENCHANTS { reg.register(Box::new(Choosy(words))); }
    let reg = Rc::new(reg);
    let ends = RefCell::new(BTreeMap::new());
    every("an Aura whose enchant ability names a creature you control, one you don't, a Vampire, a nonblack one, one with flying or \
           one with power 4 or greater, either player's, on one that is that by itself or until end of turn, on either player's \
           turn; then nothing, or the creature, the Aura or both under the other player's control, the creature a Vampire, black, \
           with flying or without, with more power or less, dead, exiled, or gone and back; at once and through the cleanup step", |e| {
        let (words, you, active) = (e.one(&ENCHANTS), e.one(&[P0, P1]), e.one(&[P0, P1]));
        // For how long it is what the words ask: not to be had of a subtype or
        // a color of the pool's until end of turn.
        let for_the_turn = matches!(words, Enchant::YouControl | Enchant::YouDont | Enchant::Flying | Enchant::Power4) && e.yes();
        use Turns::*;
        let turns = e.one(&[Nothing, HostTaken, HostTakenForTheTurn, AuraTaken, BothTaken, Vampire, Black, Flies, Lands, Grows, Shrinks,
            Dies, Exiled, GoneAndBack]);
        let mut g = Game::new(Step::PrecombatMain, active);
        g.reg = Rc::clone(&reg);
        // Whose the creature is, and what it is, now and at the end of turn.
        let whose = match words { Enchant::YouControl => you, Enchant::YouDont => other(you), _ => e.one(&[P0, P1]) };
        // Chapel Geist flies by itself, and Grizzly Bears by an effect.
        let name = if words == Enchant::Flying && !for_the_turn { "Chapel Geist" } else { "Grizzly Bears" };
        let host = g.put(name, if for_the_turn && matches!(words, Enchant::YouControl | Enchant::YouDont) { other(whose) } else { whose });
        let mut now = Host { controller: whose, vampire: false, black: false, flying: false, power: 2 };
        let mut then = now;
        let last = |g: &mut Game, effect: TemporaryEffect| g.state.until_end_of_turn.push(effect);
        match words {
            Enchant::YouControl | Enchant::YouDont if for_the_turn => {
                take_for_the_turn(&mut g.state, host, whose);
                then.controller = other(whose);
            }
            Enchant::YouControl | Enchant::YouDont | Enchant::Nonblack => {}
            Enchant::Vampire => {
                g.state.get_object_mut(host).unwrap().subtypes.push("Vampire".into());
                (now.vampire, then.vampire) = (true, true);
            }
            Enchant::Flying => {
                now.flying = true;
                if for_the_turn { last(&mut g, TemporaryEffect::GrantKeyword { target: host, keyword: Keyword::Flying }); }
                else { then.flying = true; }
            }
            Enchant::Power4 => {
                now.power = 4;
                if for_the_turn { last(&mut g, TemporaryEffect::ModifyPT { target: host, power_mod: 2, toughness_mod: 2 }); }
                else { g.state.get_object_mut(host).unwrap().counters.insert(CounterType::PlusOnePlusOne, 2); then.power = 4; }
            }
        }
        let aura = g.put(&format!("Hold on a {}", words.words()), you);
        g.state.get_object_mut(aura).unwrap().attached_to = Some(host);
        let mut yours = you;
        for p in [P0, P1] { g.library("Forest", p, 3); }
        g.start();
        let on = |g: &Game| g.state.get_object(aura).unwrap().attached_to;
        assert_eq!((g.zone(aura), on(&g)), (Some(Zone::Battlefield), Some(host)), "it may be on it: {}", g.asked());

        let mut there = true;
        match turns {
            HostTaken | BothTaken => {
                // What was so until end of turn is over with it.
                (now.controller, then.controller) = (other(now.controller), other(now.controller));
            }
            HostTakenForTheTurn => now.controller = other(now.controller),
            Vampire => (now.vampire, then.vampire) = (true, true),
            Black => (now.black, then.black) = (true, true),
            Flies => now.flying = true,
            Lands => now.flying = false,
            Grows => now.power += 3,
            Shrinks => now.power -= 1,
            Dies | Exiled | GoneAndBack => there = false,
            Nothing | AuraTaken => {}
        }
        if matches!(turns, AuraTaken | BothTaken) { yours = other(yours); }
        let (to_host, to_aura) = (now.controller, yours);
        g.interrupt(move |s, r| {
            let last = |s: &mut GameState, effect| s.until_end_of_turn.push(effect);
            match turns {
                Nothing => {}
                HostTaken => take(s, host, to_host),
                AuraTaken => take(s, aura, to_aura),
                BothTaken => { take(s, host, to_host); take(s, aura, to_aura); }
                HostTakenForTheTurn => take_for_the_turn(s, host, to_host),
                Vampire => s.get_object_mut(host).unwrap().subtypes.push("Vampire".into()),
                Black => s.get_object_mut(host).unwrap().colors.push(Color::Black),
                Flies => last(s, TemporaryEffect::GrantKeyword { target: host, keyword: Keyword::Flying }),
                Lands => last(s, TemporaryEffect::RemoveKeyword { target: host, keyword: Keyword::Flying }),
                Grows => last(s, TemporaryEffect::ModifyPT { target: host, power_mod: 3, toughness_mod: 0 }),
                Shrinks => last(s, TemporaryEffect::ModifyPT { target: host, power_mod: -1, toughness_mod: 0 }),
                Dies => { s.move_object(host, Zone::Graveyard, r); }
                Exiled => { s.move_object(host, Zone::Exile, r); }
                GoneAndBack => { s.move_object(host, Zone::Exile, r); s.move_object(host, Zone::Battlefield, r); }
            }
        });
        let stands = |g: &Game, stays: bool, when: &str| {
            assert_eq!((g.zone(aura), on(g)), if stays { (Some(Zone::Battlefield), Some(host)) } else { (Some(Zone::Graveyard), None) },
                "{words:?} of p{}'s, {when}, {now:?} and then {then:?}: {}", yours.0, g.asked());
            // In its owner's graveyard, whoever controlled it.
            assert_eq!(g.state.get_object(aura).unwrap().owner, you);
            let at = match turns { Dies => Zone::Graveyard, Exiled => Zone::Exile, _ => Zone::Battlefield };
            assert_eq!(g.zone(host), Some(at), "the creature stays: {}", g.asked());
        };
        let stays = there && now.is_what(words, yours);
        stands(&g, stays, "at once");
        // Through the cleanup step, in which a player gets priority exactly if
        // the Aura falls off there.
        let mut in_cleanup = false;
        while g.state.turn_number == 1 {
            in_cleanup |= g.state.step == Step::Cleanup;
            match g.state.awaiting_action {
                Some(AwaitingAction::DeclareAttackers) => g.attack(&[]),
                _ => g.pass(),
            }
        }
        let later = stays && then.is_what(words, yours);
        stands(&g, later, "after the cleanup step");
        assert_eq!(in_cleanup, stays && !later, "{}", g.asked());
        *ends.borrow_mut().entry(format!("{words:?}")).or_insert([0; 3]).get_mut(usize::from(stays) + usize::from(later)).unwrap() += 1;
    });
    for (words, [at_once, in_cleanup, never]) in ends.into_inner() {
        println!("{words}: off at once {at_once}, in the cleanup step {in_cleanup}, never {never}");
        assert!(at_once > 0 && never > 0 && (in_cleanup > 0 || ["Vampire", "Nonblack"].contains(&words.as_str())));
    }
}

/// `to` gains control of `id` for good, whatever had it until end of turn.
fn take(state: &mut GameState, id: ObjectId, to: PlayerId) {
    state.until_end_of_turn.retain(|e| !matches!(e, TemporaryEffect::ChangeControl { target, .. } if *target == id));
    state.change_control(id, to);
}

/// The same until end of turn, as Traitorous Blood has it.
fn take_for_the_turn(state: &mut GameState, id: ObjectId, to: PlayerId) {
    let timestamp = state.next_control_timestamp();
    state.until_end_of_turn.push(TemporaryEffect::ChangeControl { target: id, controller: to, timestamp });
    state.change_control(id, to);
}

// ------------------------------- 702.111: menace, once and more

/// CR 702.111b: "A creature with menace can't be blocked except by two or more
/// creatures." 702.111c: "Multiple instances of menace on the same creature
/// are redundant." Terror of Kruin Pass: "Werewolves you control have menace",
/// itself among them; so with two or three of them a Werewolf has it so often,
/// and two creatures may block it as before.
#[test]
fn every_block_of_a_creature_with_menace_is_by_none_or_by_two_or_more_however_often_it_has_it() {
    let seen = RefCell::new(BTreeSet::new());
    every("a Villagers of Estwald, a Grizzly Bears or a Terror of Kruin Pass of either player's attacks beside a Goblin Piker, with none \
           to two more Terrors under its controller and none or one under the other player, each of whose three creatures blocks \
           the one, the other or neither", |e| {
        let active = e.one(&[P0, P1]);
        let name = e.one(&["Villagers of Estwald", "Grizzly Bears", "Terror of Kruin Pass"]);
        let (beside, theirs) = (e.of(3), e.of(2));
        let mut g = Game::new(Step::PrecombatMain, active);
        let terror = |g: &mut Game, whose: PlayerId| {
            let id = g.put("Kruin Outlaw", whose);
            let o = g.state.get_object_mut(id).unwrap();
            (o.is_transformed, o.name) = (true, "Terror of Kruin Pass".into());
            id
        };
        let attacker = if name == "Terror of Kruin Pass" { terror(&mut g, active) } else { g.put(name, active) };
        let piker = g.put("Goblin Piker", active);
        for _ in 0..beside { terror(&mut g, active); }
        for _ in 0..theirs { terror(&mut g, other(active)); }
        let blockers = [(); 3].map(|()| g.put("Coral Merfolk", other(active)));
        g.start();
        g.attack(&[attacker, piker]);
        while !matches!(g.state.awaiting_action, Some(AwaitingAction::DeclareBlockers { .. })) { g.pass(); }

        let blocks: Vec<(ObjectId, ObjectId)> = blockers.iter().filter_map(|&b| Some((b, e.one(&[None, Some(attacker), Some(piker)])?))).collect();
        let on = |a: ObjectId| blocks.iter().filter(|(_, of)| *of == a).count();
        // "Werewolves you control": the Villagers are Humans and Werewolves.
        let times = if name == "Grizzly Bears" { 0 } else { beside + usize::from(name == "Terror of Kruin Pass") };
        let may = times == 0 || on(attacker) != 1;
        assert_eq!(g.legal().permits(&Action::DeclareBlockers { assignments: blocks.clone() }), may,
            "{} on a {name} that has menace {times} times: {}", on(attacker), g.asked());
        seen.borrow_mut().insert((times, on(attacker), may));
        if may {
            g.block(&blocks);
            for a in [attacker, piker] {
                assert_eq!(g.state.combat.as_ref().unwrap().blocker_assignments.get(&a).map_or(0, Vec::len), on(a), "{}", g.asked());
            }
        }
    });
    let want = (0..=3).flat_map(|times| (0..=3).map(move |n| (times, n, times == 0 || n != 1))).collect();
    assert_eq!(seen.into_inner(), want);
}
