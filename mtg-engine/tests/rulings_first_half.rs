//! The official rulings of the cards from Abattoir Ghoul to Grizzled
//! Outcasts, each played over the range it speaks of. A test's comment
//! quotes the ruling with its date; every combination of what the ruling
//! leaves open is a game (`common/every.rs`), played through the engine's
//! own loop, every action one the engine offers, and the outcome is worked
//! out here from the ruling and the rules in force (effective November 6,
//! 2026). `scripts/kani/rulings.tsv` names these tests beside the rulings.

mod common;
#[path = "common/every.rs"]
mod every;

use common::*;
use every::{every, Every};
use mtg_engine::actions::{Action, CombatPrompt, ResolvedChoice, Target};
use mtg_engine::cards::helpers::apply_transform;
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine::{self, LegalActions};
use mtg_engine::events::DamageTarget;
use mtg_engine::funding::FundingResponse;
use mtg_engine::replacement::{ReplaceableEvent, Replacement};
use mtg_engine::state::{AwaitingAction, GameResult, GameState, ResolutionChoiceKind, StackEntry};
use mtg_engine::types::*;
use mtg_engine::view::GameView;
use std::collections::BTreeMap;
use std::rc::Rc;

thread_local! {
    static CARDS: Rc<CardRegistry> = Rc::new(registry());
}

/// What anyone can see of a permanent.
#[derive(Clone, Debug, PartialEq)]
struct Thing {
    name: String,
    controller: PlayerId,
    pt: Option<(i32, i32)>,
    damage: u32,
    /// Not of a land: which lands paid is no part of what these games ask.
    tapped: bool,
    counters: Vec<(String, u32)>,
    on: Option<ObjectId>,
    on_player: Option<PlayerId>,
}

/// The whole table: what a game must have come to, and nothing besides.
#[derive(Clone, Debug, PartialEq)]
struct Table {
    life: [i32; 2],
    hands: [Vec<ObjectId>; 2],
    libraries: [Vec<ObjectId>; 2],
    graveyards: [Vec<ObjectId>; 2],
    exile: Vec<ObjectId>,
    battlefield: BTreeMap<ObjectId, Thing>,
}

impl Table {
    /// `id` leaves the battlefield, a player's hand or a graveyard for its owner's graveyard.
    fn dies(&mut self, id: ObjectId, owner: PlayerId) {
        assert!(self.battlefield.remove(&id).is_some(), "{id:?} was not on the battlefield");
        self.graveyards[at(owner)].push(id);
    }
    fn on(&mut self, id: ObjectId) -> &mut Thing {
        self.battlefield.get_mut(&id).expect("on the battlefield")
    }
    /// A graveyard is compared as a set: cards put there at once lie in an order their owner chooses (CR 404.3).
    fn sorted(mut self) -> Self {
        for g in &mut self.graveyards { g.sort(); }
        for h in &mut self.hands { h.sort(); }
        self.exile.sort();
        self
    }
}

fn same(got: Table, wanted: Table, why: &str) {
    let (got, wanted) = (got.sorted(), wanted.sorted());
    assert_eq!(got.life, wanted.life, "life totals; {why}");
    assert_eq!(got.hands, wanted.hands, "hands; {why}");
    assert_eq!(got.graveyards, wanted.graveyards, "graveyards; {why}");
    assert_eq!(got.libraries, wanted.libraries, "libraries; {why}");
    assert_eq!(got.exile, wanted.exile, "exile; {why}");
    for (id, thing) in &wanted.battlefield { assert_eq!(got.battlefield.get(id), Some(thing), "{id:?}; {why}"); }
    assert_eq!(got.battlefield, wanted.battlefield, "the battlefield; {why}");
}

/// A game played one decision at a time through the engine's loop.
#[derive(Clone)]
struct Game {
    state: GameState,
    reg: Rc<CardRegistry>,
}

impl Game {
    fn new(step: Step, active: PlayerId) -> Self {
        Self::with(CARDS.with(Rc::clone), step, active)
    }
    fn with(reg: Rc<CardRegistry>, step: Step, active: PlayerId) -> Self {
        let mut state = game_at_step(step, active);
        state.observe_every_submit = true;
        for who in [P0, P1] { state.get_player_mut(who).life = 20; }
        Self { state, reg }
    }
    fn put(&mut self, name: &str, who: PlayerId) -> ObjectId {
        named_permanent(&mut self.state, &self.reg, name, who)
    }
    /// `name` attached to `host` as the board is set up.
    fn put_on(&mut self, name: &str, who: PlayerId, host: ObjectId) -> ObjectId {
        let id = self.put(name, who);
        self.state.attach(id, host);
        id
    }
    /// A creature with `n` +1/+1 counters.
    fn grown(&mut self, name: &str, who: PlayerId, n: u32) -> ObjectId {
        let id = self.put(name, who);
        if n > 0 { self.state.add_counters(id, CounterType::PlusOnePlusOne, n); }
        id
    }
    /// Lands that make exactly this mana: a letter a basic land of that
    /// colour, a digit that many Wastes' worth of Plains.
    fn mana(&mut self, who: PlayerId, cost: &str) {
        for c in cost.chars() {
            let (land, n) = match c {
                'W' => ("Plains", 1), 'U' => ("Island", 1), 'B' => ("Swamp", 1),
                'R' => ("Mountain", 1), 'G' => ("Forest", 1),
                d => ("Plains", d.to_digit(10).expect("a mana symbol") as usize),
            };
            for _ in 0..n { self.put(land, who); }
        }
    }
    /// Mana of every type in `who`'s pool, more than anything costs: where
    /// the ruling does not speak of paying.
    fn rich(&mut self, who: PlayerId) {
        let all = [ManaType::White, ManaType::Blue, ManaType::Black, ManaType::Red, ManaType::Green, ManaType::Colorless];
        add_mana(&mut self.state, who, &all.map(|m| (m, 20)));
    }
    fn hand(&mut self, name: &str, who: PlayerId) -> ObjectId {
        spell_in_hand(&mut self.state, &self.reg, name, who)
    }
    /// `n` cards named `name` under what `who`'s library holds already.
    fn library(&mut self, name: &str, who: PlayerId, n: usize) -> Vec<ObjectId> {
        let card = self.reg.get_id_by_name(name).unwrap_or_else(|| panic!("{name} is a card of the pool"));
        let ids: Vec<ObjectId> = (0..n).map(|_| self.state.create_card(card, who, Zone::Library, &self.reg)).collect();
        self.state.get_player_mut(who).library_order.extend(&ids);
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
    fn winner(&self) -> Option<PlayerId> {
        match self.state.result { Some(GameResult::Winner(p)) => Some(p), _ => None }
    }
    fn asked(&self) -> bool { self.state.awaiting_action.is_some() }
    fn holder(&self) -> PlayerId {
        assert!(!self.asked(), "a prompt is open: {:?}\n{}", self.state.awaiting_action, self.log());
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
        if !self.asked() && !self.over() { self.pass(); }
    }
    /// Resolve until the stack is empty, a question is asked or the game is over.
    fn resolve_all(&mut self) {
        while !self.over() && !self.asked() && !self.state.stack.is_empty() { self.resolve_top(); }
    }

    /// Every way the engine offers the one with priority to cast `spell`.
    fn casts_of(&self, spell: ObjectId) -> Vec<Action> {
        self.legal().actions.into_iter()
            .filter(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell)).collect()
    }
    fn may_cast(&mut self, who: PlayerId, spell: ObjectId) -> bool {
        self.give_priority(who);
        !self.casts_of(spell).is_empty()
    }
    fn cast(&mut self, who: PlayerId, spell: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        let at_once = |a: &Action, of: &[Target]| matches!(a, Action::CastSpell { targets: t, .. } if t.as_slice() == of);
        let rows = self.casts_of(spell);
        if let Some(action) = rows.iter().find(|a| at_once(a, targets)) { return self.act(who, action); }
        // One asked for slot by slot, the targets being too many to list the ways of.
        let action = rows.iter().find(|a| at_once(a, &[])).unwrap_or_else(|| panic!("{} at {targets:?} is not offered; offered {rows:?}\n{}",
            self.name(spell), self.log()));
        self.act(who, action);
        let mut left = targets.iter().peekable();
        while self.asked() {
            let ResolutionChoiceKind::ChooseTargetSet { options, max, .. } = self.prompt().1 else { panic!("{:?}", self.prompt()) };
            let mut set = Vec::new();
            while set.len() < max && left.peek().is_some_and(|t| options.contains(t)) { set.extend(left.next().cloned()); }
            assert!(!set.is_empty(), "{left:?} of {targets:?} may not be named: {options:?}");
            self.answer(who, ResolvedChoice::ChosenTargetSet(set));
        }
        assert!(left.next().is_none(), "not asked for all of {targets:?}");
    }
    /// `spell`, cast with no target by sacrificing `fodder`.
    fn cast_sacrificing(&mut self, who: PlayerId, spell: ObjectId, fodder: ObjectId) {
        self.give_priority(who);
        let action = self.casts_of(spell).into_iter()
            .find(|a| matches!(a, Action::CastSpell { sacrifice, .. } if *sacrifice == Some(fodder)))
            .unwrap_or_else(|| panic!("{} by sacrificing {fodder:?} is not offered", self.name(spell)));
        self.act(who, &action);
    }
    /// Cast and resolved, whatever triggers on its being cast first.
    fn casts(&mut self, who: PlayerId, spell: ObjectId, targets: &[Target]) {
        self.cast(who, spell, targets);
        self.order();
        while self.zone(spell) == Some(Zone::Stack) && !self.asked() { self.resolve_top(); self.order(); }
    }
    /// Everything on the stack resolved, no "you may" taken: where the ruling
    /// speaks of nothing that triggered.
    fn settle(&mut self) {
        loop {
            self.order();
            if !self.asked() {
                if self.state.stack.is_empty() { return; }
                self.resolve_top();
                continue;
            }
            let (who, kind) = self.prompt();
            self.answer(who, match kind {
                ResolutionChoiceKind::PayOrNot { .. } => ResolvedChoice::PayDecision(false),
                ResolutionChoiceKind::YesNo { .. } => ResolvedChoice::YesNoDecision(false),
                ResolutionChoiceKind::ChooseTarget { optional: true, .. } => ResolvedChoice::ChosenTarget(None),
                other => panic!("{other:?}"),
            });
        }
    }
    /// A card in `who`'s hand by its name: of two alike the engine offers one.
    fn in_hand(&self, name: &str, who: PlayerId) -> ObjectId {
        self.state.objects_in_zone(Zone::Hand, who).iter().find(|o| o.name == name).unwrap_or_else(|| panic!("no {name} in hand")).id
    }

    /// Every activation of `source` the engine offers the one with priority.
    fn activations_of(&self, source: ObjectId) -> Vec<Action> {
        self.legal().actions.into_iter().filter(|a| matches!(a,
            Action::ActivateAbility { object_id, .. } | Action::ActivateLoyaltyAbility { object_id, .. }
                if *object_id == source)).collect()
    }
    fn activate(&mut self, who: PlayerId, source: ObjectId, index: usize, targets: &[Target]) {
        self.give_priority(who);
        let action = self.activations_of(source).into_iter().find(|a| match a {
            Action::ActivateAbility { ability_index, targets: t, .. }
            | Action::ActivateLoyaltyAbility { ability_index, targets: t, .. } =>
                *ability_index == index && t.as_slice() == targets,
            _ => false,
        }).unwrap_or_else(|| panic!("ability {index} of {} at {targets:?} is not offered; offered {:?}\n{}",
            self.name(source), self.activations_of(source), self.log()));
        self.act(who, &action);
    }
    /// The targets the ability `index` of `source` is offered at.
    fn targets_of(&self, source: ObjectId, index: usize) -> Vec<Vec<Target>> {
        self.activations_of(source).into_iter().filter_map(|a| match a {
            Action::ActivateAbility { ability_index, targets, .. }
            | Action::ActivateLoyaltyAbility { ability_index, targets, .. } if ability_index == index => Some(targets),
            _ => None,
        }).collect()
    }

    fn prompt(&self) -> (PlayerId, ResolutionChoiceKind) {
        match &self.state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, choice, .. }) => (*player, choice.clone()),
            other => panic!("expected a question, got {other:?}\n{}", self.log()),
        }
    }
    fn answer(&mut self, who: PlayerId, choice: ResolvedChoice) {
        assert_eq!(self.prompt().0, who, "who is asked: {:?}", self.prompt().1);
        self.act(who, &Action::ResolveChoice { choice });
    }
    /// Whether the open question offers this answer.
    fn offers(&self, choice: ResolvedChoice) -> bool { self.legal().actions.contains(&Action::ResolveChoice { choice }) }
    /// Abilities that triggered at once are put on the stack as they come,
    /// where the ruling does not speak of their order.
    fn order(&mut self) {
        while self.asked() {
            let (who, ResolutionChoiceKind::ChooseTriggerOrder { options, .. }) = self.prompt() else { return };
            self.answer(who, ResolvedChoice::ChosenIndex(0, options[0].clone()));
        }
    }
    /// And in each order there is, where a game is to be played for each.
    fn each_order(&mut self, e: &mut Every) {
        while let Some(AwaitingAction::ResolutionChoice { .. }) = self.state.awaiting_action {
            let (who, ResolutionChoiceKind::ChooseTriggerOrder { options, .. }) = self.prompt() else { return };
            let next = e.of(options.len());
            self.answer(who, ResolvedChoice::ChosenIndex(next, options[next].clone()));
        }
    }
    /// On to `step` as [`Self::advance_to`] goes, abilities that trigger
    /// together put on the stack in each order.
    fn advance_ordering(&mut self, step: Step, e: &mut Every) {
        for _ in 0..200 {
            self.each_order(e);
            if self.state.step == step || self.over() { return; }
            self.idle();
        }
        panic!("never reached {step:?}");
    }
    fn say(&mut self, who: PlayerId, yes: bool) { self.answer(who, ResolvedChoice::YesNoDecision(yes)); }
    /// The targets or objects the open question offers.
    fn options(&self) -> Vec<Target> {
        let objects = |ids: Vec<ObjectId>| ids.into_iter().map(Target::Object).collect();
        match self.prompt().1 {
            ResolutionChoiceKind::ChooseTarget { options, .. } => options,
            ResolutionChoiceKind::ChooseCardFromHand { cards, .. } => objects(cards),
            ResolutionChoiceKind::ChooseFromLookedAt { looked_at, .. } => objects(looked_at),
            ResolutionChoiceKind::ChooseFromLibrary { options, .. } => objects(options),
            other => panic!("expected objects to choose from, got {other:?}"),
        }
    }
    fn choose(&mut self, who: PlayerId, target: Target) {
        assert!(self.options().contains(&target), "{target:?} is not offered: {:?}", self.options());
        let choice = match (self.prompt().1, target) {
            (ResolutionChoiceKind::ChooseTarget { .. }, t) => ResolvedChoice::ChosenTarget(Some(t)),
            (_, Target::Object(id)) => ResolvedChoice::ChosenCard(id),
            (kind, _) => panic!("{kind:?}"),
        };
        self.answer(who, choice);
    }

    /// Pass, declaring no attack but what must and no block, until `step` is reached and someone is asked something there.
    fn advance_to(&mut self, step: Step) {
        for _ in 0..200 {
            if self.state.step == step || self.over() { return; }
            self.idle();
        }
        panic!("never reached {step:?}");
    }
    /// The next decision of a turn in which nothing is done.
    fn idle(&mut self) {
        match &self.state.awaiting_action {
            Some(AwaitingAction::DeclareAttackers) => { let must = self.eligible().1; self.attack(&must); }
            Some(AwaitingAction::DeclareBlockers { .. }) => self.block(&[]),
            None => self.pass(),
            other => panic!("{other:?}\n{}", self.log()),
        }
    }
    fn next_turn(&mut self) {
        let turn = self.state.turn_number;
        while self.state.turn_number == turn && !self.over() { self.idle(); }
    }
    /// On to `step` of `who`'s next turn after this one.
    fn on_to(&mut self, who: PlayerId, step: Step) {
        self.next_turn();
        while self.state.active_player != who { self.next_turn(); }
        self.advance_to(step);
    }
    fn eligible(&self) -> (Vec<ObjectId>, Vec<ObjectId>) {
        match self.legal().combat_prompt {
            Some(CombatPrompt::ChooseAttackers { eligible, must_attack, .. }) => (eligible, must_attack),
            other => panic!("no attack to declare: {other:?}"),
        }
    }
    fn attack(&mut self, attackers: &[ObjectId]) {
        self.advance_to(Step::DeclareAttackers);
        let active = self.state.active_player;
        let defender = other(active);
        self.act(active, &Action::DeclareAttackers {
            attackers: attackers.iter().map(|&a| (a, defender)).collect(), planeswalker_attacks: vec![] });
    }
    fn attack_planeswalker(&mut self, attacker: ObjectId, walker: ObjectId) {
        self.advance_to(Step::DeclareAttackers);
        self.act(self.state.active_player,
            &Action::DeclareAttackers { attackers: vec![], planeswalker_attacks: vec![(attacker, walker)] });
    }
    fn block(&mut self, blocks: &[(ObjectId, ObjectId)]) {
        self.advance_to(Step::DeclareBlockers);
        self.act(other(self.state.active_player), &Action::DeclareBlockers { assignments: blocks.to_vec() });
    }

    fn zone(&self, id: ObjectId) -> Option<Zone> { self.state.get_object(id).map(|o| o.zone) }
    fn here(&self, id: ObjectId) -> bool { self.zone(id) == Some(Zone::Battlefield) }
    fn life(&self, who: PlayerId) -> i32 { self.state.get_player(who).life }
    fn pt(&self, id: ObjectId) -> (i32, i32) {
        (self.state.effective_power(id, &self.reg).unwrap(), self.state.effective_toughness(id, &self.reg).unwrap())
    }
    fn is_land(&self, id: ObjectId) -> bool { self.state.has_card_type(id, CardType::Land, &self.reg) }
    fn has(&self, id: ObjectId, k: Keyword) -> bool { self.state.has_keyword(id, k, &self.reg) }
    fn tapped(&self, id: ObjectId) -> bool { self.state.get_object(id).unwrap().tapped }
    fn name(&self, id: ObjectId) -> String { self.state.name_of(id, &self.reg) }
    fn counters(&self, id: ObjectId, kind: CounterType) -> u32 { counters_of(&self.state, id, kind) }
    fn library_of(&self, who: PlayerId) -> Vec<ObjectId> { self.state.get_player(who).library_order.clone() }
    fn view(&self, who: PlayerId) -> GameView { GameView::for_player(&self.state, who, &self.reg) }
    /// How many triggered abilities of `source` are on the stack.
    fn triggers_of(&self, source: ObjectId) -> usize {
        self.state.stack.iter().filter(|e| matches!(e, StackEntry::Trigger(t) if t.source.id == source)).count()
    }
    fn table(&self) -> Table {
        let zone = |who: PlayerId, z: Zone| self.state.objects_in_id_order().iter()
            .filter(|o| o.zone == z && o.owner == who).map(|o| o.id).collect::<Vec<_>>();
        let battlefield = self.state.objects_in_id_order().iter().filter(|o| o.zone == Zone::Battlefield).map(|o| {
            let mut counters: Vec<(String, u32)> = o.counters.iter()
                .map(|(k, n)| (format!("{k:?}"), *n)).filter(|(_, n)| *n > 0).collect();
            counters.sort();
            (o.id, Thing {
                name: self.name(o.id),
                controller: o.controller,
                pt: self.state.is_creature(o.id, &self.reg).then(|| self.pt(o.id)),
                damage: o.damage_marked,
                tapped: o.tapped && !self.is_land(o.id),
                counters,
                on: o.attached_to,
                on_player: o.attached_to_player,
            })
        }).collect();
        Table {
            life: [self.life(P0), self.life(P1)],
            hands: [zone(P0, Zone::Hand), zone(P1, Zone::Hand)],
            libraries: [self.library_of(P0), self.library_of(P1)],
            graveyards: [zone(P0, Zone::Graveyard), zone(P1, Zone::Graveyard)],
            exile: [zone(P0, Zone::Exile), zone(P1, Zone::Exile)].concat(),
            battlefield,
        }
    }
    fn log(&self) -> String {
        self.state.game_log.iter().rev().take(40).rev().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}

fn obj(id: ObjectId) -> Target { Target::Object(id) }
fn other(p: PlayerId) -> PlayerId { if p == P0 { P1 } else { P0 } }
fn at(p: PlayerId) -> usize { usize::from(p.0) }
fn player(e: &mut Every) -> PlayerId { e.one(&[P0, P1]) }

// ------------------------------------------------------- Abattoir Ghoul

/// Abattoir Ghoul, 2011-09-22: "You'll gain life equal to the creature's
/// last known toughness before it died. For example, if Abattoir Ghoul deals
/// 3 first-strike damage to a 7/7 creature and then you give the creature
/// -5/-5 before the regular combat damage step, you'll gain 2 life."
///
/// A toughness below zero is no life (CR 107.1b).
#[test]
fn every_creature_an_abattoir_ghoul_damaged_gives_the_toughness_it_last_had() {
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Then { DoomBlade, AltarsReap, AnthemGone, StrengthGone, HauberkGone, GrowthThenDoomBlade, DeadWeight, Banshee }
    use Then::*;
    every("Abattoir Ghoul under each player, attacking and blocking, dealing 3 damage or 2, to a creature of each toughness up to 7 that dies of the damage or after it of each of: Doom Blade, being sacrificed to Altar's Reap, losing to Naturalize the bonus of Glorious Anthem, of Holy Strength or of Demonmail Hauberk, Giant Growth and then Doom Blade, Dead Weight or Morkrut Banshee in the second main phase", |e| {
        let who = player(e);
        let them = other(who);
        let ghoul_attacks = e.yes();
        let weaker = e.yes();
        let then = e.one(&[DoomBlade, AltarsReap, AnthemGone, StrengthGone, HauberkGone, GrowthThenDoomBlade, DeadWeight, Banshee]);
        let bonus = match then { AnthemGone => 1, StrengthGone | HauberkGone => 2, _ => 0 };
        let toughness = e.number(1 + bonus..=7);
        let active = if ghoul_attacks { who } else { them };

        let mut g = Game::new(Step::PrecombatMain, active);
        let ghoul = g.put("Abattoir Ghoul", who);
        if weaker {
            attach_curse_to_player(&mut g.state, &CARDS.with(Rc::clone), "Curse of Death's Hold", them, who);
        }
        let damage = if weaker { 2 } else { 3 };
        // It deals no damage of its own, so that the Ghoul lives to see it die.
        let victim = g.grown("Savannah Lions", them, u32::try_from(toughness - bonus - 1).unwrap());
        for _ in 0..4 { g.put_on("Sensory Deprivation", who, victim); }
        let lent = match then {
            AnthemGone => Some(g.put("Glorious Anthem", them)),
            StrengthGone => Some(g.put_on("Holy Strength", them, victim)),
            HauberkGone => Some(g.put_on("Demonmail Hauberk", them, victim)),
            _ => None,
        };
        for p in [P0, P1] { g.library("Forest", p, 6); }
        let (does, cost, what): (PlayerId, &str, &[&str]) = match then {
            DoomBlade => (active, "1B", &["Doom Blade"]),
            AltarsReap => (them, "1B", &["Altar's Reap"]),
            AnthemGone | StrengthGone | HauberkGone => (active, "1G", &["Naturalize"]),
            GrowthThenDoomBlade => (active, "G1B", &["Giant Growth", "Doom Blade"]),
            DeadWeight => (active, "B", &["Dead Weight"]),
            Banshee => (active, "R3BB", &["Lightning Bolt", "Morkrut Banshee"]),
        };
        g.mana(does, cost);
        let cards: Vec<ObjectId> = what.iter().map(|n| g.hand(n, does)).collect();
        let bystander = g.put("Grizzly Bears", active);
        g.start();
        assert_eq!(g.pt(victim).1, toughness);
        if then == Banshee {
            g.casts(active, cards[0], &[obj(bystander)]);    // for its morbid
        }
        let (attacker, blocker) = if ghoul_attacks { (ghoul, victim) } else { (victim, ghoul) };
        g.attack(&[attacker]);
        g.block(&[(blocker, attacker)]);
        g.advance_to(Step::CombatDamage);

        // What the creature's toughness is as it dies, or that it does not.
        let died_with = if toughness <= damage { Some(toughness) } else {
            assert_eq!((g.here(victim), g.triggers_of(ghoul)), (true, 0), "not dead yet\n{}", g.log());
            let left = match then {
                DoomBlade => { g.cast(active, cards[0], &[obj(victim)]); toughness }
                AltarsReap => { g.cast_sacrificing(them, cards[0], victim); toughness }
                AnthemGone | StrengthGone | HauberkGone => { g.cast(active, cards[0], &[obj(lent.unwrap())]); toughness - bonus }
                GrowthThenDoomBlade => {
                    g.casts(active, cards[0], &[obj(victim)]);
                    g.cast(active, cards[1], &[obj(victim)]);
                    toughness + 3
                }
                DeadWeight => { g.advance_to(Step::PostcombatMain); g.cast(active, cards[0], &[obj(victim)]); toughness - 2 }
                Banshee => {
                    g.advance_to(Step::PostcombatMain);
                    g.casts(active, cards[1], &[]);
                    g.choose(active, obj(victim));
                    toughness - 4
                }
            };
            g.resolve_all();
            let shrunk = matches!(then, AnthemGone | StrengthGone | HauberkGone | DeadWeight | Banshee);
            (!shrunk || left <= damage).then_some(left)
        };
        g.resolve_all();
        assert_eq!(g.here(victim), died_with.is_none(), "{then:?}, toughness {toughness}\n{}", g.log());
        assert!(g.here(ghoul));
        assert_eq!((g.life(who), g.life(them)), (20 + died_with.unwrap_or(0).max(0), 20), "{then:?}, toughness {toughness}\n{}", g.log());
    });
}

// ---------------------------------------------- Angel of Flight Alabaster

/// Angel of Flight Alabaster, 2011-09-22: "The Spirit card must already be
/// in your graveyard when the ability triggers at the beginning of your
/// upkeep. If there is no Spirit card in your graveyard when your upkeep
/// begins, the ability will be removed from the stack with no effect."
/// (CR 603.3d.)
#[test]
fn every_spirit_card_an_angel_of_flight_alabaster_returns_was_there_as_the_upkeep_began() {
    every("Angel of Flight Alabaster under each player, none to two Spirit cards in their graveyard as the upkeep begins beside a creature card that is none, a Spirit card in the other player's or not, a Spirit of its controller's killed in that upkeep or not, and each target it may choose exiled in response or not", |e| {
        let who = player(e);
        let them = other(who);
        let spirits = e.of(3);
        let theirs = e.yes();
        let late = e.yes();
        let mut g = Game::new(Step::EndStep, them);
        g.put("Angel of Flight Alabaster", who);
        g.graveyard("Grizzly Bears", who);
        let there: Vec<ObjectId> = (0..spirits).map(|_| g.graveyard("Chapel Geist", who)).collect();
        if theirs { g.graveyard("Chapel Geist", them); }
        let geist = g.put("Moon Heron", who);
        g.mana(them, "RW");
        let (bolt, purify) = (g.hand("Lightning Bolt", them), g.hand("Purify the Grave", them));
        for p in [P0, P1] { g.library("Forest", p, 3); }
        g.start();
        g.advance_to(Step::Upkeep);
        assert_eq!((g.state.active_player, g.state.step), (who, Step::Upkeep));

        let target = (spirits > 0).then(|| {
            let pick = e.of(spirits);
            if spirits > 1 {
                assert_eq!(g.options(), there.iter().map(|&s| obj(s)).collect::<Vec<_>>(), "the Spirit cards there now");
                g.choose(who, obj(there[pick]));
            }
            there[pick]
        });
        assert_eq!(g.state.stack.len(), usize::from(spirits > 0), "on the stack only with a Spirit card to return");
        let mut wanted = g.table();
        if late {
            g.cast(them, bolt, &[obj(geist)]);
            g.resolve_top();
            wanted.dies(geist, who);
            wanted.hands[at(them)].retain(|&c| c != bolt);
            wanted.graveyards[at(them)].push(bolt);
        }
        let gone = target.is_some() && e.yes();
        if let Some(t) = target {
            wanted.graveyards[at(who)].retain(|&c| c != t);
            if gone {
                g.cast(them, purify, &[obj(t)]);
                g.resolve_top();
                wanted.exile.push(t);
                wanted.hands[at(them)].retain(|&c| c != purify);
                wanted.graveyards[at(them)].push(purify);
            } else {
                wanted.hands[at(who)].push(t);
            }
        }
        g.resolve_all();
        assert_eq!(g.state.step, Step::Upkeep);
        same(g.table(), wanted, &g.log());
    });
}

// ------------------------------------------------------- Angelic Overseer

/// Angelic Overseer, 2011-09-22: "If you control a Human, and an effect tries
/// to destroy each Human you control and Angelic Overseer simultaneously,
/// Angelic Overseer won't be destroyed."
///
/// Divine Reckoning ("Each player chooses a creature they control. Destroy
/// the rest.") is the effect of the pool that destroys them at once.
#[test]
fn every_human_destroyed_with_an_angelic_overseer_saved_it() {
    every("Angelic Overseer under each player, Divine Reckoning cast by each, none to three Humans beside it, none to all of them there before it, another creature or none, a Human of the other player's or none, and each creature its controller may keep", |e| {
        let who = player(e);
        let them = other(who);
        let caster = player(e);
        let humans = e.of(4);
        let mut g = Game::new(Step::PrecombatMain, caster);
        // Whichever is looked at first of those that go, the Humans or their
        // Overseer, she had indestructible as they did.
        let earlier = if humans > 0 { e.of(humans + 1) } else { 0 };
        let mut mine: Vec<ObjectId> = (0..earlier).map(|_| g.put("Hamlet Captain", who)).collect();
        let overseer = g.put("Angelic Overseer", who);
        mine.push(overseer);
        for _ in earlier..humans { mine.push(g.put("Hamlet Captain", who)); }
        let listed: Vec<ObjectId> = g.state.objects_in_id_order().iter().filter(|o| o.zone == Zone::Battlefield).map(|o| o.id).collect();
        assert_eq!(listed, mine, "the board lists them as they were made");
        if e.yes() { mine.push(g.put("Grizzly Bears", who)); }
        if e.yes() { g.put("Hamlet Captain", them); }
        let kept = e.one(&mine);
        let reckoning = g.hand("Divine Reckoning", caster);
        g.mana(caster, "2WW");
        g.start();
        assert_eq!(g.has(overseer, Keyword::Indestructible), humans > 0);
        let mut wanted = g.table();
        g.cast(caster, reckoning, &[]);
        g.resolve_top();
        if mine.len() > 1 { g.choose(who, obj(kept)); }
        assert!(!g.asked());
        for &c in &mine {
            if c != kept && !(c == overseer && humans > 0) { wanted.dies(c, who); }
        }
        wanted.hands[at(caster)].clear();
        wanted.graveyards[at(caster)].push(reckoning);
        same(g.table(), wanted, &g.log());
    });
}

/// Angelic Overseer, 2011-09-22: "If you control a Human, and lethal damage
/// is dealt to Angelic Overseer, that damage will remain marked on it that
/// turn. If later in the turn you no longer control a Human, Angelic Overseer
/// will be destroyed."
#[test]
fn every_way_of_losing_the_human_destroys_a_damaged_angelic_overseer_that_turn() {
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Way { DoomBlade, Exiled, Sacrificed, NoLongerHuman, Stolen, Stays }
    use Way::*;
    every("Angelic Overseer under each player, attacking and blocking, dealt 2 to 5 damage in combat, and its controller's one Human destroyed, exiled, sacrificed, turned into a Werewolf, taken by the other player or none of these, in the second main phase of that turn or in the next turn's first", |e| {
        let who = player(e);
        let them = other(who);
        let attacks = e.yes();
        let damage = e.number(2..=5);
        let same_turn = e.yes();
        let active = if attacks { who } else { them };
        // Whose main phase the Human goes in: Traitorous Blood is a sorcery.
        let later = if same_turn { active } else { other(active) };
        let ways = [DoomBlade, Exiled, Sacrificed, NoLongerHuman, Stays, Stolen];
        let way = e.one(if later == them { &ways[..] } else { &ways[..5] });

        let mut g = Game::new(Step::PrecombatMain, active);
        let overseer = g.put("Angelic Overseer", who);
        // One that no turn without a spell turns into a Werewolf by itself.
        let human = g.put(if way == NoLongerHuman { "Village Ironsmith" } else { "Hamlet Captain" }, who);
        let griffin = g.grown("Abbey Griffin", them, u32::try_from(damage - 2).unwrap());
        g.mana(them, "1BW1RR");
        g.mana(who, "1B1G");
        let (blade, swords, blood) = (g.hand("Doom Blade", them), g.hand("Swords to Plowshares", them), g.hand("Traitorous Blood", them));
        let (reap, moonmist) = (g.hand("Altar's Reap", who), g.hand("Moonmist", who));
        for p in [P0, P1] { g.library("Forest", p, 6); }
        g.start();
        let (attacker, blocker) = if attacks { (overseer, griffin) } else { (griffin, overseer) };
        g.attack(&[attacker]);
        g.block(&[(blocker, attacker)]);
        g.advance_to(Step::PostcombatMain);
        assert!(g.here(overseer), "indestructible with a Human beside it\n{}", g.log());
        assert_eq!(g.state.get_object(overseer).unwrap().damage_marked, u32::try_from(damage).unwrap(), "the damage is marked on it");
        if !same_turn {
            g.next_turn();
            g.advance_to(Step::PrecombatMain);
        }
        assert_eq!(g.state.active_player, later);
        match way {
            DoomBlade => g.casts(them, blade, &[obj(human)]),
            Exiled => g.casts(them, swords, &[obj(human)]),
            Sacrificed => g.cast_sacrificing(who, reap, human),
            NoLongerHuman => g.casts(who, moonmist, &[]),
            Stolen => g.casts(them, blood, &[obj(human)]),
            Stays => {}
        }
        let destroyed = way != Stays && same_turn && damage >= 3;
        assert_eq!(g.zone(overseer), Some(if destroyed { Zone::Graveyard } else { Zone::Battlefield }),
            "{way:?}, {damage} damage, the same turn: {same_turn}\n{}", g.log());
        if !destroyed {
            assert_eq!(g.has(overseer, Keyword::Indestructible), way == Stays);
        }
    });
}

/// The same ruling where the damage takes the Human with it: Blasphemous Act
/// deals 13 to each creature, the Humans are destroyed while the Overseer is
/// indestructible, and the damage marked on it destroys it as state-based
/// actions are checked again (CR 704.3).
#[test]
fn every_blasphemous_act_that_kills_the_humans_destroys_the_angelic_overseer_after_them() {
    every("Blasphemous Act cast by each player on Angelic Overseer of each player with one to three Humans of its controller's, each surviving the damage or not", |e| {
        let caster = player(e);
        let who = player(e);
        let humans = e.number(1..=3);
        let survivors = e.number(0..=humans);
        let mut g = Game::new(Step::PrecombatMain, caster);
        let overseer = g.put("Angelic Overseer", who);
        let all: Vec<ObjectId> = (0..humans).map(|n| g.grown("Hamlet Captain", who, if n < survivors { 12 } else { 0 })).collect();
        let act = g.hand("Blasphemous Act", caster);
        g.mana(caster, "8R");
        g.start();
        g.casts(caster, act, &[]);
        for (n, &h) in (0..).zip(&all) { assert_eq!(g.here(h), n < survivors); }
        assert_eq!(g.here(overseer), survivors > 0, "{}", g.log());
        if survivors > 0 { assert_eq!(g.state.get_object(overseer).unwrap().damage_marked, 13); }
    });
}

// ---------------------------------------------------------- Armored Skaab

/// Armored Skaab, 2011-09-22: "If you have fewer than four cards in your
/// library when Armored Skaab enters, you'll put all of them into your
/// graveyard."
#[test]
fn every_library_an_armored_skaab_mills_loses_four_cards_or_all_it_has() {
    every("Armored Skaab cast by each player with a library of none to six cards, the other player's of none to six", |e| {
        let who = player(e);
        let (mine, theirs) = (e.of(7), e.of(7));
        let mut g = Game::new(Step::PrecombatMain, who);
        let library = g.library("Grizzly Bears", who, mine);
        g.library("Grizzly Bears", other(who), theirs);
        let skaab = g.hand("Armored Skaab", who);
        g.mana(who, "2U");
        g.start();
        g.casts(who, skaab, &[]);
        assert_eq!(g.triggers_of(skaab), 1);
        let mut wanted = g.table();
        g.resolve_top();
        let (milled, left) = library.split_at(mine.min(4));
        wanted.graveyards[at(who)] = milled.to_vec();
        wanted.libraries[at(who)] = left.to_vec();
        same(g.table(), wanted, &g.log());
        assert!(!g.over(), "a player who milled their last card has not drawn from an empty library");
    });
}

// --------------------------------------------------------- Ashmouth Hound

/// Ashmouth Hound, 2011-09-22: "Ashmouth Hound's ability triggers once for
/// each creature it blocks or becomes blocked by."
#[test]
fn every_creature_an_ashmouth_hound_fights_is_dealt_one_damage_once() {
    every("Ashmouth Hound of each player blocked by none to four of up to four creatures, and blocking one of two attackers", |e| {
        let who = player(e);
        let them = other(who);
        let attacks = e.yes();
        let active = if attacks { who } else { them };
        let mut g = Game::new(Step::PrecombatMain, active);
        let hound = g.put("Ashmouth Hound", who);
        let crabs: Vec<ObjectId> = (0..if attacks { 4 } else { 2 }).map(|_| g.put("Fortress Crab", them)).collect();
        g.start();
        let fought = if attacks {
            let blockers = e.some(&crabs);
            g.attack(&[hound]);
            g.block(&blockers.iter().map(|&c| (c, hound)).collect::<Vec<_>>());
            blockers
        } else {
            let one = e.one(&crabs);
            g.attack(&crabs);
            g.block(&[(hound, one)]);
            vec![one]
        };
        g.order();
        assert_eq!(g.triggers_of(hound), fought.len(), "one trigger a creature\n{}", g.log());
        let mut wanted = g.table();
        for &c in &fought { wanted.on(c).damage = 1; }
        g.resolve_all();
        assert_eq!(g.state.step, Step::DeclareBlockers);
        same(g.table(), wanted, &g.log());
    });
}

// ---------------------------------------------------- Back from the Brink

/// The pool's creature cards, in the order of their names.
fn creature_cards() -> Vec<String> {
    let reg = CARDS.with(Rc::clone);
    let mut names: Vec<String> = reg.all_names().iter().map(|n| (*n).to_string())
        .filter(|n| data(n).card_types.contains(&CardType::Creature)).collect();
    names.sort();
    names
}
fn data(name: &str) -> mtg_engine::cards::CardData {
    let reg = CARDS.with(Rc::clone);
    reg.get(reg.get_id_by_name(name).unwrap()).unwrap().card_data()
}
/// The basic lands that pay a card's mana cost, X being none, its generic mana from `generic`.
fn lands_for(name: &str, generic: &'static str) -> Vec<&'static str> {
    let mut lands = Vec::new();
    for symbol in &data(name).cost.expect("a mana cost").symbols {
        match symbol {
            ManaSymbol::Generic(n) => lands.extend((0..*n).map(|_| generic)),
            ManaSymbol::Colored(c) => lands.push(match c {
                Color::White => "Plains", Color::Blue => "Island", Color::Black => "Swamp",
                Color::Red => "Mountain", Color::Green => "Forest",
            }),
            ManaSymbol::X => {}
            other => panic!("{other:?}"),
        }
    }
    lands
}
fn index_of(card: ObjectId) -> usize { usize::try_from(card.0).unwrap() }

/// Back from the Brink, 2011-09-22: "Although you're paying the card's mana
/// cost, you aren't casting that card. Abilities that reduce the cost to cast
/// a creature spell won't apply, and additional costs to cast that creature
/// can't be paid. Alternative costs that affect what it costs to cast a
/// creature spell, such as evoke, can't."
///
/// Heartless Summoning reduces what a creature spell costs, Rooftop Storm is
/// another way to pay for a Zombie one, and Skaab Goliath, Skaab Ruinator,
/// Stitched Drake and Makeshift Mauler ask for creature cards of the
/// graveyard besides. Burning Vengeance and the count of spells cast see
/// whether a spell was cast from the graveyard, and Nevermore names the card.
#[test]
fn every_creature_card_is_returned_by_back_from_the_brink_for_its_mana_cost_and_nothing_else() {
    let names = creature_cards();
    every("each creature card of the pool, in each player's graveyard with three others, beside Back from the Brink and nothing, Heartless Summoning, Rooftop Storm, or Nevermore naming it, with lands for exactly its mana cost and with each kind of them one too few", |e| {
        let name = e.one(&names);
        let who = player(e);
        let beside = e.one(&["", "Heartless Summoning", "Rooftop Storm", "Nevermore"]);
        let mut lands = lands_for(&name, "Wastes");
        let mut kinds = lands.clone();
        kinds.dedup();
        let short = e.of(kinds.len() + 1);
        if short > 0 {
            let i = lands.iter().position(|&l| l == kinds[short - 1]).unwrap();
            lands.remove(i);
        }
        let mut g = Game::new(Step::PrecombatMain, who);
        let brink = g.put("Back from the Brink", who);
        g.put("Burning Vengeance", who);
        if !beside.is_empty() {
            let id = g.put(beside, who);
            if beside == "Nevermore" { g.state.get_object_mut(id).unwrap().instance_continuous_effects = Some(vec![ContinuousEffect::PreventCastingNamed { name: name.clone() }]); }
        }
        let card = g.graveyard(&name, who);
        let others: Vec<ObjectId> = ["Goblin Piker", "Savannah Lions", "Coral Merfolk"].iter()
            .filter(|n| **n != name).map(|n| g.graveyard(n, who)).collect();
        // Generic mana from a land whose colour the cost does not ask for.
        let filler = ["Plains", "Island", "Swamp", "Mountain", "Forest"].into_iter()
            .find(|l| !lands.contains(l) && !kinds.contains(l)).unwrap();
        for l in &lands { g.put(if *l == "Wastes" { filler } else { l }, who); }
        g.start();
        let offered = g.activations_of(brink).into_iter()
            .any(|a| matches!(a, Action::ActivateAbility { ability_index, .. } if ability_index == index_of(card)));
        assert_eq!(offered, short == 0, "{name}, {beside}: {lands:?}");
        if !offered { return; }
        g.activate(who, brink, index_of(card), &[]);
        assert!(!g.asked(), "{name}: nothing more is asked for: {:?}", g.state.awaiting_action);
        assert_eq!(g.zone(card), Some(Zone::Exile));
        assert!(others.iter().all(|&o| g.zone(o) == Some(Zone::Graveyard)), "no additional cost was paid");
        assert!(g.state.objects_in_zone(Zone::Battlefield, who).iter()
            .all(|o| !g.is_land(o.id) || o.tapped), "every land was needed");
        assert_eq!(g.state.stack.len(), 1, "an ability is on the stack and nothing has triggered: {:?}", g.state.stack);
        assert!(matches!(g.state.stack[0], StackEntry::Ability { .. }));
        assert_eq!(g.state.num_spells_cast_this_turn.values().sum::<u32>(), 0, "no spell was cast");
    });
}

/// How a creature card of the pool that says something of its own entering
/// enters.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Enters { Triggers, TriggersWithMorbid, TwoCountersWithMorbid, Tapped, AsACopy, CountersForZombies, CountersForX }
const ENTERING: [(&str, Enters); 19] = [
    ("Armored Skaab", Enters::Triggers), ("Crossway Vampire", Enters::Triggers), ("Fiend Hunter", Enters::Triggers),
    ("Geist-Honored Monk", Enters::Triggers), ("Geistcatcher's Rig", Enters::Triggers), ("Ghoulraiser", Enters::Triggers),
    ("Slayer of the Wicked", Enters::Triggers), ("Snapcaster Mage", Enters::Triggers), ("Village Bell-Ringer", Enters::Triggers),
    ("Hollowhenge Scavenger", Enters::TriggersWithMorbid), ("Morkrut Banshee", Enters::TriggersWithMorbid), ("Woodland Sleuth", Enters::TriggersWithMorbid),
    ("Festerhide Boar", Enters::TwoCountersWithMorbid), ("Somberwald Spider", Enters::TwoCountersWithMorbid),
    ("Diregraf Ghoul", Enters::Tapped), ("Grimgrin, Corpse-Born", Enters::Tapped),
    ("Evil Twin", Enters::AsACopy), ("Unbreathing Horde", Enters::CountersForZombies), ("Mikaeus, the Lunarch", Enters::CountersForX),
];
/// What makes one creature be what another is.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Maker { Brink, Counterpart, Twin }

/// The two of these that are legends are left to `Brink` and `Twin`: a
/// Counterpart's copy of one is under its player's control beside it, and
/// the legend rule (CR 704.5j) comes between.
fn enters_as_it_says(e: &mut Every, maker: Maker) {
    use Enters::*;
    let legends = ["Grimgrin, Corpse-Born", "Mikaeus, the Lunarch"];
    let cards: Vec<(&str, Enters)> = ENTERING.into_iter().filter(|c| maker != Maker::Counterpart || !legends.contains(&c.0)).collect();
    let (name, how) = e.one(&cards);
    let who = player(e);
    let died = e.yes();
    let zombies = e.of(3);
    let buried = e.of(2);
    let mut g = Game::new(Step::PrecombatMain, who);
    g.put("Mountain", who);
    for _ in 0..zombies { g.put("Walking Corpse", who); }
    // Of another name than any of the cards above: two of one name are one offer.
    for _ in 0..buried { g.graveyard("Walking Corpse", who); }
    g.graveyard("Divination", who);
    g.put("Moon Heron", other(who));
    g.put("Walking Corpse", other(who));
    let (bolt, piker) = (g.hand("Lightning Bolt", who), g.put("Goblin Piker", other(who)));
    g.library("Forest", who, 6);
    // The original, whose own entering is over; a 0/0 has a counter to be there.
    let mut original = None;
    let (source, card) = match maker {
        Maker::Brink => {
            for l in lands_for(name, "Plains") { g.put(l, who); }
            (g.put("Back from the Brink", who), g.graveyard(name, who))
        }
        _ => {
            let whose = if maker == Maker::Twin && (legends.contains(&name) || e.yes()) { other(who) } else { who };
            let id = g.grown(name, whose, if [AsACopy, CountersForZombies, CountersForX].contains(&how) { 1 } else { 0 });
            original = Some(id);
            g.mana(who, if maker == Maker::Twin { "2UB" } else { "1UU" });
            (g.hand(if maker == Maker::Twin { "Evil Twin" } else { "Cackling Counterpart" }, who), id)
        }
    };
    g.start();
    if died { g.casts(who, bolt, &[obj(piker)]); }
    let before: Vec<ObjectId> = g.table().battlefield.into_keys().collect();
    match maker {
        Maker::Brink => { g.activate(who, source, index_of(card), &[]); g.resolve_top(); }
        Maker::Counterpart => g.casts(who, source, &[obj(card)]),
        Maker::Twin => { g.casts(who, source, &[]); g.choose(who, obj(card)); }
    }
    if how == AsACopy {
        // It says it may enter as a copy, and its controller is asked anew.
        let others: Vec<Target> = g.options().into_iter().filter(|o| Some(o) != original.map(obj).as_ref()).collect();
        assert_eq!(others.len(), 2 + zombies + usize::from(!died), "every creature on the battlefield: {others:?}");
        let model = e.one(&others);
        let Target::Object(id) = model else { panic!("{model:?}") };
        let printed = g.name(id);
        g.choose(who, model);
        assert_eq!(g.name(new_one(&g, &before).expect("it entered")), printed);
        return;
    }
    // "each other Zombie you control and each Zombie card in your graveyard"
    let fellows = zombies + buried + usize::from(original.is_some_and(|o| g.state.get_object(o).unwrap().controller == who));
    if how == CountersForX || how == CountersForZombies && fellows == 0 {
        assert_eq!(new_one(&g, &before), None, "a 0/0 is put into the graveyard\n{}", g.log());
        return;
    }
    let triggers = how == Triggers || how == TriggersWithMorbid && died;
    if g.asked() {
        assert!(triggers, "{name}: {:?}", g.prompt());
        let first = g.options()[0].clone();
        g.choose(who, first);
    }
    let made = new_one(&g, &before).expect("it entered");
    assert_eq!(g.state.get_object(made).unwrap().is_token, maker != Maker::Twin);
    assert_eq!((g.name(made), g.state.get_object(made).unwrap().controller), (name.to_string(), who));
    assert_eq!(g.triggers_of(made), usize::from(triggers), "{name}, a creature died: {died}\n{}", g.log());
    assert_eq!(g.tapped(made), how == Tapped, "{name}");
    let counters = match how { TwoCountersWithMorbid if died => 2, CountersForZombies => fellows, _ => 0 };
    assert_eq!(g.counters(made, CounterType::PlusOnePlusOne) as usize, counters, "{name}\n{}", g.log());
}

/// Back from the Brink, 2011-09-22: "Any "enters" abilities of the creature
/// will trigger when the token enters. Any "as [this creature] enters" or
/// "[this creature] enters with" abilities of the creature will also work."
#[test]
fn every_creature_back_from_the_brink_enters_as_it_says_it_does() {
    every("each of the nineteen creature cards of the pool that enter in some way of their own, returned to each player by Back from the Brink, a creature having died that turn or not, with none to two Zombies there and none or one other Zombie card in the graveyard, and each creature an Evil Twin may copy", |e| enters_as_it_says(e, Maker::Brink));
}

/// Cackling Counterpart, 2025-01-24: "Any “enters” triggered ability of the
/// copied creature will trigger when the token enters the battlefield. Any
/// “as [this creature] enters” or “[this creature] enters with” abilities of
/// the chosen creature will also work."
#[test]
fn every_creature_cackling_counterpart_makes_enters_as_the_copied_one_says() {
    every("each of the seventeen creature cards of the pool, legends apart, that enter in some way of their own, copied by each player's Cackling Counterpart, a creature having died that turn or not, with none to two Zombies there and none or one Zombie card in the graveyard, and each creature an Evil Twin may copy", |e| enters_as_it_says(e, Maker::Counterpart));
}

/// Evil Twin, 2017-03-14: "Any enters-the-battlefield abilities of the copied
/// creature will trigger when Evil Twin enters the battlefield. Any "as [this
/// creature] enters the battlefield" or "[this creature] enters the
/// battlefield with" abilities of the chosen creature will also work."
///
/// Of Mikaeus, the Lunarch it is also the ruling of the same day: "If the
/// chosen creature has {X} in its mana cost, X is considered to be 0."
#[test]
fn every_creature_an_evil_twin_enters_as_enters_as_that_one_says() {
    every("each of the nineteen creature cards of the pool that enter in some way of their own, under each player but for a legend, which is the other player's, entered as by each player's Evil Twin, a creature having died that turn or not, with none to two Zombies there and none or one Zombie card in the graveyard, and each creature a second choice may copy", |e| enters_as_it_says(e, Maker::Twin));
}
/// The one permanent that was not there `before`.
fn new_one(g: &Game, before: &[ObjectId]) -> Option<ObjectId> {
    let new = new_ones(g, before);
    assert!(new.len() <= 1, "{new:?}\n{}", g.log());
    new.first().copied()
}
fn new_ones(g: &Game, before: &[ObjectId]) -> Vec<ObjectId> {
    g.table().battlefield.into_keys().filter(|id| !before.contains(id)).collect()
}

/// The pool's double-faced creature cards: the front face's mana cost and
/// size, the back face and its size, and whether the front is a Human.
const DOUBLE_FACED: [(&str, &str, (i32, i32), &str, (i32, i32), bool); 19] = [
    ("Bloodline Keeper", "2BB", (3, 3), "Lord of Lineage", (5, 5), false),
    ("Civilized Scholar", "2U", (0, 1), "Homicidal Brute", (5, 1), true),
    ("Cloistered Youth", "1W", (1, 1), "Unholy Fiend", (3, 3), true),
    ("Daybreak Ranger", "2G", (2, 2), "Nightfall Predator", (4, 4), true),
    ("Delver of Secrets", "U", (1, 1), "Insectile Aberration", (3, 2), true),
    ("Gatstaf Shepherd", "1G", (2, 2), "Gatstaf Howler", (3, 3), true),
    ("Grizzled Outcasts", "4G", (4, 4), "Krallenhorde Wantons", (7, 7), true),
    ("Hanweir Watchkeep", "2R", (1, 5), "Bane of Hanweir", (5, 5), true),
    ("Instigator Gang", "3R", (2, 3), "Wildblood Pack", (5, 5), true),
    ("Kruin Outlaw", "1RR", (2, 2), "Terror of Kruin Pass", (3, 3), true),
    ("Ludevic's Test Subject", "1U", (0, 3), "Ludevic's Abomination", (13, 13), false),
    ("Mayor of Avabruck", "1G", (1, 1), "Howlpack Alpha", (3, 3), true),
    ("Reckless Waif", "R", (1, 1), "Merciless Predator", (3, 2), true),
    ("Screeching Bat", "2B", (2, 2), "Stalking Vampire", (5, 5), false),
    ("Thraben Sentry", "3W", (2, 2), "Thraben Militia", (5, 4), true),
    ("Tormented Pariah", "3R", (3, 2), "Rampaging Werewolf", (6, 4), true),
    ("Ulvenwald Mystics", "2GG", (3, 3), "Ulvenwald Primordials", (5, 5), true),
    ("Village Ironsmith", "1R", (1, 1), "Ironfang", (3, 1), true),
    ("Villagers of Estwald", "2G", (2, 3), "Howlpack of Estwald", (4, 6), true),
];

/// Back from the Brink, 2011-09-22: "If you exile a double-faced creature
/// card this way, you'll pay the mana cost of the front face. The token will
/// be a copy of the front face and it won't be able to transform."
///
/// The first two stand. The last is overtaken: "If an effect creates a token
/// that is a copy of a double-faced permanent or a double-faced card not on
/// the battlefield, the resulting token is a double-faced token that has both
/// a front face and a back face." (CR 707.8a.) Moonmist transforms each that
/// is a Human; Screeching Bat, Ludevic's Test Subject and Bloodline Keeper
/// transform themselves.
#[test]
fn every_double_faced_creature_back_from_the_brink_is_its_front_face_and_transforms() {
    every("each of the pool's nineteen double-faced creature cards returned to each player, for the front face's mana cost and for one land less, the token then transformed by Moonmist or by its own ability", |e| {
        let (name, cost, front, back, back_size, human) = e.one(&DOUBLE_FACED);
        let who = player(e);
        let short = e.yes();
        let mut g = Game::new(Step::PrecombatMain, who);
        let brink = g.put("Back from the Brink", who);
        let card = g.graveyard(name, who);
        g.mana(who, if short { &cost[1..] } else { cost });
        if short { if let Some(n) = cost.chars().next().and_then(|c| c.to_digit(10)) { for _ in 1..n { g.put("Plains", who); } } }
        let moonmist = g.hand("Moonmist", who);
        for p in [P0, P1] { g.library("Divination", p, 6); }
        g.start();
        assert_eq!(g.activations_of(brink).len(), usize::from(!short), "{name}");
        if short { return; }
        let before: Vec<ObjectId> = g.table().battlefield.into_keys().collect();
        g.activate(who, brink, index_of(card), &[]);
        g.resolve_top();
        let token = new_one(&g, &before).unwrap();
        assert_eq!((g.name(token).as_str(), g.pt(token), g.has(token, Keyword::Flying)),
            (name, front, ["Bloodline Keeper", "Screeching Bat"].contains(&name)));
        // What it takes to transform it, which nothing before this move has done.
        match name {
            "Screeching Bat" => {
                g.mana(who, "BBBB");
                g.on_to(who, Step::Upkeep);
                g.resolve_top();
                g.say(who, true);
            }
            "Ludevic's Test Subject" => {
                g.mana(who, "UUUUUUUUUUUUUUU");
                for _ in 0..5 { g.activate(who, token, 0, &[]); g.resolve_top(); }
            }
            "Bloodline Keeper" => {
                for _ in 0..4 { g.put("Vampire Interloper", who); }
                g.mana(who, "B");
                g.activate(who, token, 1, &[]);
                g.resolve_top();
            }
            _ => {
                assert!(human);
                g.mana(who, "1G");
                g.casts(who, moonmist, &[]);
            }
        }
        assert_eq!((g.name(token).as_str(), g.pt(token)), (back, back_size), "{}", g.log());
    });
}

/// Back from the Brink, 2011-09-22: "If the exiled creature card has {X} in
/// its mana cost, X is considered to be zero."
#[test]
fn every_mikaeus_back_from_the_brink_cost_white_and_has_no_counter() {
    every("Mikaeus, the Lunarch, the pool's one creature card with X in its cost, returned to each player with none to four lands beside the one that pays {W}, and none to two Glorious Anthems", |e| {
        let who = player(e);
        let (spare, anthems) = (e.of(5), e.of(3));
        let mut g = Game::new(Step::PrecombatMain, who);
        let brink = g.put("Back from the Brink", who);
        let card = g.graveyard("Mikaeus, the Lunarch", who);
        let lands: Vec<ObjectId> = (0..=spare).map(|_| g.put("Plains", who)).collect();
        for _ in 0..anthems { g.put("Glorious Anthem", who); }
        g.start();
        let before: Vec<ObjectId> = g.table().battlefield.into_keys().collect();
        g.activate(who, brink, index_of(card), &[]);
        assert!(!g.asked(), "no value of X is asked for: {:?}", g.state.awaiting_action);
        assert_eq!(lands.iter().filter(|&&l| g.tapped(l)).count(), 1, "{{W}} and no more");
        g.resolve_top();
        assert!(!g.asked(), "{:?}", g.state.awaiting_action);
        match new_one(&g, &before) {
            None => assert_eq!(anthems, 0, "a 0/0 is put into the graveyard"),
            Some(token) => {
                assert_eq!(g.counters(token, CounterType::PlusOnePlusOne), 0);
                let size = i32::try_from(anthems).unwrap();
                assert_eq!((g.name(token).as_str(), g.pt(token)), ("Mikaeus, the Lunarch", (size, size)));
            }
        }
        assert_eq!(new_ones(&g, &before).len(), usize::from(anthems > 0));
    });
}

// --------------------------------------------------------- Balefire Dragon

/// Balefire Dragon, 2018-12-07: "The damage dealt by Balefire Dragon's
/// triggered ability isn't combat damage."
///
/// What the pool does to combat damage and to no other: Ghostly Possession
/// and Moonmist prevent it, Inquisitor's Flail doubles it on either side.
#[test]
fn every_creature_burned_by_balefire_dragon_is_dealt_damage_that_is_not_combat_damage() {
    every("Balefire Dragon of each player with none to two +1/+1 counters, with Inquisitor's Flail or without, dealing combat damage to the other player, whose none to three creatures each have nothing, Ghostly Possession or Inquisitor's Flail on them, and Moonmist cast by that player in response to the ability or not", |e| {
        let who = player(e);
        let them = other(who);
        let counters = e.of(3);
        let flail = e.yes();
        let mut g = Game::new(Step::PrecombatMain, who);
        let dragon = g.grown("Balefire Dragon", who, u32::try_from(counters).unwrap());
        if flail { g.put_on("Inquisitor's Flail", who, dragon); }
        g.put("Goblin Piker", who);
        let burned: Vec<ObjectId> = (0..e.of(4)).map(|_| {
            let c = g.grown("Fortress Crab", them, 20);
            let worn = e.one(&["", "Ghostly Possession", "Inquisitor's Flail"]);
            if !worn.is_empty() { g.put_on(worn, them, c); }
            c
        }).collect();
        let moonmist = g.hand("Moonmist", them);
        g.mana(them, "1G");
        g.state.get_player_mut(them).life = 40;
        g.start();
        g.attack(&[dragon]);
        g.advance_to(Step::CombatDamage);
        let dealt = (6 + u32::try_from(counters).unwrap()) * if flail { 2 } else { 1 };
        assert_eq!(g.life(them), 40 - i32::try_from(dealt).unwrap());
        assert_eq!(g.triggers_of(dragon), 1);
        if e.yes() { g.casts(them, moonmist, &[]); }
        let mut wanted = g.table();
        for &c in &burned { wanted.on(c).damage = dealt; }
        g.resolve_top();
        same(g.table(), wanted, &g.log());
    });
}

// ------------------------------------------------------- Bitterheart Witch

/// "You have protection from red.", a card for a test: none of the pool gives
/// a player protection.
struct WardOfRed;
impl mtg_engine::cards::CardBehavior for WardOfRed {
    fn card_data(&self) -> mtg_engine::cards::CardData {
        mtg_engine::cards::CardData {
            name: "Ward of Red".into(),
            cost: Some(ManaCost::new(vec![ManaSymbol::Generic(2)])),
            card_types: vec![CardType::Enchantment],
            oracle_text: "You have protection from red.".into(),
            ..Default::default()
        }
    }
    fn grants_player_protection_from(&self) -> Vec<Color> { vec![Color::Red] }
}

const CURSES: [(&str, bool); 6] = [
    ("Curse of Death's Hold", false), ("Curse of Oblivion", false), ("Curse of Stalked Prey", true),
    ("Curse of the Bloody Tome", false), ("Curse of the Nightly Hunt", true), ("Curse of the Pierced Heart", true),
];

/// Bitterheart Witch, 2011-09-22: "The Curse must be legally able to enchant
/// the player. For example, if the player has protection from red, you
/// couldn't put a red Curse onto the battlefield this way."
///
/// "If an effect attempts to put an Aura onto the battlefield attached to
/// either an object or player it can't legally enchant ... the Aura remains in
/// its current zone" (CR 303.4i).
#[test]
fn every_curse_a_bitterheart_witch_finds_enchants_only_a_player_it_can_enchant() {
    let mut cards = registry();
    cards.register(Box::new(WardOfRed));
    let cards = Rc::new(cards);
    every("Bitterheart Witch of each player killed by each player's Lightning Bolt, the ability aimed at each player, who has protection from red or not, and each Curse of the pool in the library beside an Aura that is no Curse", |e| {
        let who = player(e);
        let killer = player(e);
        let target = player(e);
        let warded = e.yes();
        let (curse, red) = e.one(&CURSES);
        let mut g = Game::with(cards.clone(), Step::PrecombatMain, who);
        let witch = g.put("Bitterheart Witch", who);
        if warded { g.put("Ward of Red", target); }
        g.library("Forest", who, 1);
        let found = g.library(curse, who, 1)[0];
        let mut library = g.library("Claustrophobia", who, 1);
        library.extend(g.library_of(who).into_iter().filter(|c| *c != found && !library.contains(c)).collect::<Vec<_>>());
        let bolt = g.hand("Lightning Bolt", killer);
        g.mana(killer, "R");
        g.start();
        g.cast(killer, bolt, &[obj(witch)]);
        g.resolve_top();
        g.choose(who, Target::Player(target));
        assert_eq!(g.triggers_of(witch), 1);
        let mut wanted = g.table();
        g.resolve_top();
        g.say(who, true);
        let enters = !(warded && red);
        if g.asked() {
            let offered = g.options();
            assert!(offered.iter().all(|o| o == &obj(found)), "only a Curse card may be found: {offered:?}");
            if offered.is_empty() { assert!(!enters); } else { g.choose(who, obj(found)); }
        }
        assert!(!g.asked(), "{:?}", g.state.awaiting_action);
        let mut got = g.table();
        if enters {
            wanted.libraries[at(who)].retain(|&c| c != found);
            wanted.battlefield.insert(found, Thing {
                name: curse.into(), controller: who, pt: None, damage: 0, tapped: false, counters: vec![], on: None, on_player: Some(target),
            });
        }
        // Shuffled, so held to the same cards and not their order (CR 701.24a).
        got.libraries[at(who)].sort();
        wanted.libraries[at(who)].sort();
        same(got, wanted, &g.log());
    });
}

// --------------------------------------------------------- Blasphemous Act

/// Blasphemous Act, 2020-11-10: "Although players may respond to Blasphemous
/// Act once it's been cast, once it's announced, they can't respond before
/// the cost is calculated and paid." and "The total cost to cast Blasphemous
/// Act is locked in before you pay that cost."
///
/// Avacyn's Pilgrim ("{T}: Add {W}.") counts and pays; the
/// pool has no creature that is sacrificed for mana. The first anyone is
/// asked after the cast, all is paid, and a creature destroyed then changes
/// nothing of what was.
#[test]
fn every_blasphemous_act_is_paid_for_before_anyone_can_answer_it() {
    every("Blasphemous Act cast by each player with none to two creatures of theirs that do not pay for it, none to three of the other player's and none to three of theirs that do, as many as there is generic mana for, each creature destroyed in response or none", |e| {
        let who = player(e);
        let them = other(who);
        let (idle, theirs) = (e.of(3), e.of(4));
        // Each that pays takes one off as well.
        let payers = e.of(((8 - idle - theirs) / 2 + 1).min(4));
        let creatures = payers + idle + theirs;
        let generic = 8 - creatures;
        let mut g = Game::new(Step::PrecombatMain, who);
        let act = g.hand("Blasphemous Act", who);
        let mut all: Vec<ObjectId> = (0..payers).map(|_| g.put("Avacyn's Pilgrim", who)).collect();
        let mut sources = all.clone();
        all.extend((0..idle).map(|_| g.put("Grizzly Bears", who)));
        all.extend((0..theirs).map(|_| g.put("Grizzly Bears", them)));
        sources.push(g.put("Mountain", who));
        for _ in 0..generic - payers { sources.push(g.put("Plains", who)); }
        g.library("Forest", who, 5);
        let blade = g.hand("Doom Blade", them);
        g.mana(them, "1B");
        g.start();
        g.cast(who, act, &[]);
        // Nobody was asked anything between the announcement and this.
        assert_eq!(g.holder(), who, "the caster has priority first (CR 117.3c)");
        assert!(matches!(g.state.stack[..], [StackEntry::Spell(s)] if s == act));
        assert!(sources.iter().all(|&s| g.tapped(s)), "{creatures} creatures: all of {} is paid\n{}", generic + 1, g.log());
        if creatures > 0 && e.yes() {
            let one = e.one(&all);
            g.casts(them, blade, &[obj(one)]);
            assert!(!g.here(one));
        }
        g.resolve_all();
        assert_eq!(g.zone(act), Some(Zone::Graveyard));
        assert!(all.iter().all(|&c| !g.here(c)), "13 damage to each");
    });
}

/// Blasphemous Act, 2020-11-10: "Blasphemous Act's ability can't reduce the
/// total cost to cast the spell below {R}."
#[test]
fn every_blasphemous_act_costs_red_however_many_creatures_there_are() {
    every("none to fourteen creatures, however divided between the players, each player holding Blasphemous Act and controlling no land, eight Plains or one Mountain", |e| {
        let who = player(e);
        let creatures = e.of(15);
        let mine = e.of(creatures + 1);
        let lands = e.one(&["", "WWWWWWWW", "R"]);
        let mut g = Game::new(Step::PrecombatMain, who);
        let act = g.hand("Blasphemous Act", who);
        for n in 0..creatures { g.put("Grizzly Bears", if n < mine { who } else { other(who) }); }
        g.mana(who, lands);
        g.start();
        assert_eq!(g.may_cast(who, act), lands == "R" && creatures >= 8, "{creatures} creatures and {lands:?}");
    });
}

/// Blasphemous Act, 2020-11-10: "To determine the total cost of a spell,
/// start with the mana cost or alternative cost you're paying, add any cost
/// increases, then apply any cost reductions (such as that of Blasphemous
/// Act). The mana value of the spell is determined only by its mana cost, no
/// matter what the total cost to cast the spell was."
///
/// The alternative cost is the flashback Snapcaster Mage or Past in Flames
/// gives it, equal to its mana cost; no card of the pool makes a spell cost
/// more. What reads a mana value is Mindshrieker, of a card milled.
#[test]
fn every_flashed_back_blasphemous_act_costs_less_for_each_creature_and_is_worth_nine() {
    every("Blasphemous Act in each player's graveyard given flashback by Snapcaster Mage or by Past in Flames, one to nine creatures on the battlefield, with mana for exactly its cost and for one less; and one to nine creatures while Mindshrieker mills it", |e| {
        let who = player(e);
        let creatures = e.number(1..=9);
        let how = e.one(&["Snapcaster Mage", "Past in Flames", "Mindshrieker"]);
        let mut g = Game::new(Step::PrecombatMain, who);
        for n in 0..creatures - 1 { g.put("Grizzly Bears", if n % 2 == 0 { who } else { other(who) }); }
        if how == "Mindshrieker" {
            let shrieker = g.put(how, who);
            let act = g.library("Blasphemous Act", who, 1)[0];
            g.mana(who, "2");
            g.start();
            g.activate(who, shrieker, 0, &[Target::Player(who)]);
            g.resolve_top();
            assert_eq!((g.zone(act), g.pt(shrieker)), (Some(Zone::Graveyard), (10, 10)), "a mana value of nine");
            return;
        }
        let act = g.graveyard("Blasphemous Act", who);
        let giver = g.hand(how, who);
        // Snapcaster Mage is the last creature; beside Past in Flames there is another.
        if how == "Past in Flames" { g.put("Grizzly Bears", who); }
        let short = e.yes();
        let generic = (8 - creatures).max(0) as usize;
        let own = if how == "Snapcaster Mage" { "1U" } else { "3R" };
        g.mana(who, own);
        g.start();
        g.casts(who, giver, &[]);
        if g.asked() { g.choose(who, obj(act)); }
        g.resolve_all();
        let mut lands = vec![g.put("Mountain", who)];
        lands.extend((0..generic).map(|_| g.put("Plains", who)));
        if short { let l = lands.remove(0); g.state.get_object_mut(l).unwrap().tapped = true; }
        assert_eq!(g.may_cast(who, act), !short, "{creatures} creatures and {} lands", lands.len());
        if short { return; }
        g.cast(who, act, &[]);
        assert!(lands.iter().all(|&l| g.tapped(l)), "{creatures} creatures");
        g.resolve_all();
        assert_eq!(g.zone(act), Some(Zone::Exile));
    });
}

// ----------------------------------------------------------- Blazing Torch

/// Blazing Torch, 2009-10-01: "If a Blazing Torch controlled by one player
/// somehow winds up equipping a creature a different player controls, the
/// damage ability can't be activated by either player. Only the creature's
/// controller may activate the ability, but since that player can't
/// sacrifice Blazing Torch (a permanent they don't control), the ability's
/// cost can't be paid."
#[test]
fn every_blazing_torch_on_a_creature_that_was_taken_is_thrown_by_nobody() {
    every("Blazing Torch of each player on their creature, taken by the other player with Traitorous Blood or, a Vampire, with Olivia Voldaren, a Torch of the taker's on it too or not, asked of each player before, while it is taken, and once Traitorous Blood has worn off", |e| {
        let taker = player(e);
        let owner = other(taker);
        let olivia = e.yes();
        let mut g = Game::new(Step::PrecombatMain, taker);
        let creature = g.put("Vampire Interloper", owner);
        let torch = g.put_on("Blazing Torch", owner, creature);
        let blood = g.hand("Traitorous Blood", taker);
        let voldaren = g.put("Olivia Voldaren", taker);
        g.mana(taker, if olivia { "3BB" } else { "1RR" });
        for p in [P0, P1] { g.library("Forest", p, 3); }
        g.start();
        // Asked in a copy of the game, in which who has priority may pass it.
        let throws = |g: &Game, who: PlayerId| { let mut h = g.clone(); h.give_priority(who); h.targets_of(creature, 1).len() };
        assert_eq!(throws(&g, taker), 0, "only the creature's controller may");
        assert!(throws(&g, owner) > 0);
        if olivia {
            g.activate(taker, voldaren, 1, &[obj(creature)]);
            g.resolve_top();
        } else {
            g.casts(taker, blood, &[obj(creature)]);
        }
        assert_eq!(g.state.get_object(creature).unwrap().controller, taker);
        // Without haste it could not be tapped either; that is not what is asked.
        g.state.get_object_mut(creature).unwrap().summoning_sick = false;
        assert_eq!((throws(&g, taker), throws(&g, owner)), (0, 0), "nobody can pay for it\n{}", g.log());
        if e.yes() {
            let mut h = g.clone();
            h.put_on("Blazing Torch", taker, creature);
            assert!(throws(&h, taker) > 0, "the taker's own Torch they can sacrifice");
            assert_eq!(throws(&h, owner), 0);
        }
        assert!(g.here(torch));
        g.on_to(owner, Step::PrecombatMain);
        assert_eq!(throws(&g, owner) > 0, !olivia, "back with its controller\n{}", g.log());
        assert_eq!(throws(&g, taker), 0);
    });
}

/// Blazing Torch, 2009-10-01: "The source of the damage is Blazing Torch, not
/// the equipped creature. However, the equipped creature's ability is what
/// targets the permanent or player. If Blazing Torch is equipped to a red
/// creature, for example, the ability couldn't target a creature with
/// protection from red. It could target a creature with protection from
/// artifacts, but all the damage would be prevented."
///
/// The pool's protections are from creature types and from non-Human
/// creatures; the protection from artifacts is given for the test, as no
/// card of the pool gives it.
#[test]
fn every_blazing_torch_targets_as_the_creature_and_deals_damage_as_itself() {
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Shield { None, Bramble, Inquisitor, SpareFromEvil, FromArtifacts }
    use Shield::*;
    // Each with whether it is a Zombie, a Vampire or Werewolf, a Human.
    let throwers = [("Walking Corpse", true, false, false), ("Vampire Interloper", false, true, false),
        ("Hamlet Captain", false, false, true), ("Village Ironsmith", false, true, true), ("Grizzly Bears", false, false, false)];
    every("Blazing Torch of each player thrown by a Zombie, a Vampire, a Human, a Human Werewolf and a Bear, at a creature of the other player's with no protection, Grave Bramble (from Zombies), Elite Inquisitor (from Vampires, Werewolves and Zombies), one under Spare from Evil (from non-Human creatures) and one with protection from artifacts", |e| {
        let who = player(e);
        let them = other(who);
        let (thrower, zombie, vampire_or_werewolf, human) = e.one(&throwers);
        let shield = e.one(&[None, Bramble, Inquisitor, SpareFromEvil, FromArtifacts]);
        let mut g = Game::new(Step::PrecombatMain, who);
        let creature = g.put(thrower, who);
        let torch = g.put_on("Blazing Torch", who, creature);
        let target = g.grown(match shield { Bramble => "Grave Bramble", Inquisitor => "Elite Inquisitor", _ => "Moon Heron" }, them, 3);
        if shield == FromArtifacts {
            g.state.get_object_mut(target).unwrap().instance_continuous_effects = Some(vec![ContinuousEffect::ProtectionFrom {
                filter: CreatureFilter::HasCardType(CardType::Artifact), scope: EffectScope::OnSelf }]);
        }
        let spare = g.hand("Spare from Evil", them);
        g.mana(them, "1W");
        g.start();
        if shield == SpareFromEvil {
            g.casts(them, spare, &[]);
        }
        g.give_priority(who);
        let may = match shield {
            None | FromArtifacts => true,
            Bramble => !zombie,
            Inquisitor => !zombie && !vampire_or_werewolf,
            SpareFromEvil => human,
        };
        assert_eq!(g.targets_of(creature, 1).contains(&vec![obj(target)]), may, "{thrower} at {shield:?}");
        if !may { return; }
        let mut wanted = g.table();
        g.activate(who, creature, 1, &[obj(target)]);
        assert!(!g.here(torch) && g.tapped(creature));
        g.resolve_top();
        wanted.dies(torch, who);
        wanted.on(creature).tapped = true;
        wanted.on(target).damage = if shield == FromArtifacts { 0 } else { 2 };
        same(g.table(), wanted, &g.log());
    });
}

/// The same ruling of a player, "the permanent or player", with protection
/// from red: no red creature throws the Torch at them (CR 702.16b), and
/// thrown by any other its damage is dealt, by an artifact without a color.
/// Nor is it kept from them by the Torch's own controller being protected.
#[test]
fn every_player_with_protection_from_red_is_safe_from_the_torch_of_a_red_creature_alone() {
    let reg = Rc::new({ let mut r = registry(); r.register(Box::new(WardOfRed)); r });
    let creatures = creature_cards();
    let red = std::cell::Cell::new([0, 0]);
    every("Blazing Torch of each player thrown by each creature card of the pool, at each player, each of them with protection from red or without", |e| {
        let name = e.one(&creatures);
        let who = player(e);
        let target = player(e);
        let warded = [e.yes(), e.yes()];
        let mut g = Game::with(Rc::clone(&reg), Step::PrecombatMain, who);
        // Those of no size of their own have one.
        let creature = g.grown(&name, who, 1);
        g.put_on("Blazing Torch", who, creature);
        for p in [P0, P1] { if warded[at(p)] { g.put("Ward of Red", p); } }
        g.start();
        let is_red = g.state.colors_of(creature, &g.reg).contains(&Color::Red);
        let mut n = red.get();
        n[usize::from(is_red)] += 1;
        red.set(n);
        g.give_priority(who);
        let torch = g.reg.get_id_by_name("Blazing Torch").unwrap();
        let throw = g.activations_of(creature).into_iter().find(|a| matches!(a,
            Action::ActivateAbility { source_card_id: Some(c), targets, .. } if *c == torch && targets == &[Target::Player(target)]));
        assert_eq!(throw.is_some(), !(is_red && warded[at(target)]), "{name} at p{}, protected: {warded:?}", target.0);
        let Some(throw) = throw else { return };
        g.act(who, &throw);
        g.resolve_top();
        assert_eq!((g.life(target), g.life(other(target))), (18, 20), "{name}\n{}", g.log());
    });
    assert!(red.get().iter().all(|&n| n > 100), "{:?}", red.get());
}

/// The same ruling's first sentence, of what a creature's damage does: thrown
/// by a creature with lifelink, with deathtouch, enchanted with Curiosity, or
/// by Abattoir Ghoul, the Torch's damage is none of theirs.
#[test]
fn every_blazing_torch_thrown_does_none_of_what_its_creatures_damage_does() {
    every("Blazing Torch of each player thrown by Markov Patrician (lifelink), Typhoid Rats (deathtouch), Abattoir Ghoul and a creature enchanted with Curiosity, at the other player, at a creature of theirs that dies of it and at one that does not", |e| {
        let who = player(e);
        let them = other(who);
        let thrower = e.one(&["Markov Patrician", "Typhoid Rats", "Abattoir Ghoul", "Grizzly Bears"]);
        let target = e.of(3);
        let mut g = Game::new(Step::PrecombatMain, who);
        let creature = g.put(thrower, who);
        let torch = g.put_on("Blazing Torch", who, creature);
        if thrower == "Grizzly Bears" { g.put_on("Curiosity", who, creature); }
        g.library("Forest", who, 2);
        let (small, large) = (g.put("Goblin Piker", them), g.put("Fortress Crab", them));
        g.start();
        let mut wanted = g.table();
        g.activate(who, creature, 1, &[[Target::Player(them), obj(small), obj(large)][target].clone()]);
        g.resolve_all();
        assert!(!g.asked(), "{:?}", g.state.awaiting_action);
        wanted.dies(torch, who);
        wanted.on(creature).tapped = true;
        match target {
            0 => wanted.life[at(them)] -= 2,
            1 => wanted.dies(small, them),
            _ => wanted.on(large).damage = 2,
        }
        same(g.table(), wanted, &g.log());
    });
}

// ---------------------------------------------------------- Bonds of Faith

/// Bonds of Faith, 2011-09-22: "Once the enchanted creature has been declared
/// as an attacking or blocking creature, causing it to stop being a Human
/// won't remove it from combat. It will lose the +2/+2 bonus, however."
///
/// Moonmist turns the Humans that have another face; those whose other face
/// is a Human too keep the bonus.
#[test]
fn every_human_under_bonds_of_faith_that_turns_in_combat_stays_there_without_the_bonus() {
    let humans: Vec<_> = DOUBLE_FACED.into_iter().filter(|c| c.5).collect();
    every("each of the pool's sixteen double-faced Humans under Bonds of Faith of each player, blocking and, but for Hanweir Watchkeep, which has defender, attacking for each player, turned over by Moonmist once blocks are declared", |e| {
        let (name, _, front, back, back_size, _) = e.one(&humans);
        let who = player(e);
        let them = other(who);
        let bonds_of = player(e);
        let attacks = name != "Hanweir Watchkeep" && e.yes();
        let mut g = Game::new(Step::PrecombatMain, if attacks { who } else { them });
        let human = g.put(name, who);
        g.put_on("Bonds of Faith", bonds_of, human);
        let wall = g.grown("Fortress Crab", them, 20);
        let moonmist = g.hand("Moonmist", who);
        g.mana(who, "1G");
        g.start();
        assert_eq!(g.pt(human), (front.0 + 2, front.1 + 2));
        let (attacker, blocker) = if attacks { (human, wall) } else { (wall, human) };
        g.attack(&[attacker]);
        // Unblocked, what it deals is what the other player loses.
        g.block(&if attacks { vec![] } else { vec![(blocker, attacker)] });
        g.casts(who, moonmist, &[]);
        let still_human = ["Homicidal Brute", "Insectile Aberration", "Thraben Militia"].contains(&back);
        let bonus = if still_human { 2 } else { 0 };
        // Instigator Gang's other face gives attacking creatures +3/+0.
        let own = if back == "Wildblood Pack" && attacks { 3 } else { 0 };
        assert_eq!((g.name(human).as_str(), g.pt(human)), (back, (back_size.0 + bonus + own, back_size.1 + bonus)), "{}", g.log());
        let combat = g.state.combat.as_ref().expect("combat goes on");
        if attacks {
            assert!(combat.attackers.contains_key(&human), "still attacking");
        } else {
            assert!(combat.is_blocking(human), "still blocking");
        }
        let life = g.life(them);
        g.advance_to(Step::EndCombat);
        // Moonmist prevents the combat damage of all but Werewolves.
        let times = if still_human || back == "Unholy Fiend" { 0 } else if back == "Terror of Kruin Pass" { 2 } else { 1 };
        let dealt = (back_size.0 + own) * times;
        if attacks { assert_eq!(life - g.life(them), dealt, "{back}\n{}", g.log()); }
        else { assert_eq!(g.state.get_object(wall).unwrap().damage_marked, u32::try_from(dealt).unwrap(), "{back}\n{}", g.log()); }
    });
}

// ----------------------------------------------------------- Boneyard Wurm

/// Boneyard Wurm, 2018-12-07: "The ability that defines Boneyard Wurm's power
/// and toughness works in all zones, not just the battlefield. If Boneyard
/// Wurm is in your graveyard, it will count itself." (CR 604.3.)
///
/// One Wurm is followed from the library to exile by way of every other zone;
/// it enters a 0/0 with no other creature card there, and dies.
#[test]
fn every_zone_a_boneyard_wurm_is_in_counts_the_creature_cards_of_the_graveyard() {
    every("a Boneyard Wurm of each player, none to four creature cards in that player's graveyard and none to two in the other's, in its owner's library, hand, on the stack, on the battlefield, in the graveyard and in exile", |e| {
        let who = player(e);
        let (mine, theirs) = (e.number(0..=4), e.of(3));
        let mut g = Game::new(Step::PrecombatMain, who);
        for _ in 0..mine { g.graveyard("Grizzly Bears", who); }
        for _ in 0..theirs { g.graveyard("Grizzly Bears", other(who)); }
        g.graveyard("Divination", who);
        let wurm = g.library("Boneyard Wurm", who, 1)[0];
        g.library("Forest", who, 2);
        let (think, blade, purify) = (g.hand("Think Twice", who), g.hand("Doom Blade", who), g.hand("Purify the Grave", who));
        g.mana(who, "1U1G1BW");
        g.start();
        assert_eq!((g.zone(wurm), g.pt(wurm)), (Some(Zone::Library), (mine, mine)));
        g.casts(who, think, &[]);
        assert_eq!((g.zone(wurm), g.pt(wurm)), (Some(Zone::Hand), (mine, mine)));
        g.cast(who, wurm, &[]);
        assert_eq!((g.zone(wurm), g.pt(wurm)), (Some(Zone::Stack), (mine, mine)));
        g.resolve_top();
        if mine > 0 {
            assert_eq!((g.zone(wurm), g.pt(wurm)), (Some(Zone::Battlefield), (mine, mine)));
            g.casts(who, blade, &[obj(wurm)]);
        }
        assert_eq!((g.zone(wurm), g.pt(wurm)), (Some(Zone::Graveyard), (mine + 1, mine + 1)), "it counts itself");
        g.casts(who, purify, &[obj(wurm)]);
        assert_eq!((g.zone(wurm), g.pt(wurm)), (Some(Zone::Exile), (mine, mine)));
    });
}

// ------------------------------------------------------------ Brain Weevil

/// Brain Weevil, 2013-04-15: "If you cast this as normal during your main
/// phase, it will enter the battlefield and you'll receive priority. If no
/// abilities trigger because of this, you can activate its ability
/// immediately, before any other player has a chance to remove it from the
/// battlefield."
///
/// Mentor of the Meek is the ability that triggers: on the stack, it keeps
/// what is activated only as a sorcery from being activated (CR 602.5d).
#[test]
fn every_brain_weevil_is_sacrificed_before_anyone_can_answer_it() {
    every("Brain Weevil cast by each player in each main phase, beside Mentor of the Meek or not, and its ability aimed at each player with none to three cards in hand", |e| {
        let who = player(e);
        let target = player(e);
        let second = e.yes();
        let mentor = e.yes();
        let cards = e.of(4);
        let mut g = Game::new(Step::PrecombatMain, who);
        let weevil = g.hand("Brain Weevil", who);
        if mentor { g.put("Mentor of the Meek", who); }
        g.mana(who, "3B");
        for _ in 0..cards { g.hand("Forest", target); }
        g.start();
        if second { g.advance_to(Step::PostcombatMain); }
        g.cast(who, weevil, &[]);
        g.resolve_top();
        // The loop has stopped at the first decision since it entered.
        assert!(g.here(weevil));
        assert_eq!(g.holder(), who, "its controller is the first with priority");
        if mentor {
            assert_eq!((g.state.stack.len(), g.activations_of(weevil).len()), (1, 0));
            return;
        }
        assert!(g.state.stack.is_empty());
        g.activate(who, weevil, 0, &[Target::Player(target)]);
        assert_eq!(g.zone(weevil), Some(Zone::Graveyard), "sacrificed: there is nothing left to remove");
        g.resolve_top();
        while g.asked() { let first = g.options()[0].clone(); g.choose(target, first); }
        assert_eq!(g.state.objects_in_zone(Zone::Hand, target).len(), cards.saturating_sub(2));
    });
}

// ------------------------------------------------------- Bump in the Night

/// Bump in the Night, 2021-03-19: "“Flashback [cost]” means “You may cast
/// this card from your graveyard by paying [cost] rather than paying its mana
/// cost” and “If the flashback cost was paid, exile this card instead of
/// putting it anywhere else any time it would leave the stack.”"
///
/// It leaves the stack by resolving, or countered in each way the pool has.
#[test]
fn every_bump_in_the_night_flashed_back_is_exiled_however_it_leaves_the_stack() {
    every("Bump in the Night cast by each player from hand and from the graveyard, resolving, and countered by Counterspell, Dissipate, Lost in the Mist and Frightful Delusion not paid for", |e| {
        let who = player(e);
        let them = other(who);
        let flashed = e.yes();
        let answer = e.one(&["", "Counterspell", "Dissipate", "Lost in the Mist", "Frightful Delusion"]);
        let mut g = Game::new(Step::PrecombatMain, who);
        let bump = if flashed { g.graveyard("Bump in the Night", who) } else { g.hand("Bump in the Night", who) };
        g.mana(who, if flashed { "5R" } else { "B" });
        g.mana(them, "3UU");
        let bears = g.put("Grizzly Bears", them);
        let counter = (!answer.is_empty()).then(|| g.hand(answer, them));
        g.start();
        g.cast(who, bump, &[Target::Player(them)]);
        assert_eq!(g.zone(bump), Some(Zone::Stack));
        assert!(g.state.objects_in_zone(Zone::Battlefield, who).iter().all(|o| o.tapped), "the cost is paid");
        if let Some(c) = counter {
            let at_bears = [obj(bump), obj(bears)];
            g.cast(them, c, if answer == "Lost in the Mist" { &at_bears } else { &at_bears[..1] });
            g.resolve_top();
            if answer == "Frightful Delusion" { g.answer(who, ResolvedChoice::PayDecision(false)); }
        }
        g.resolve_all();
        assert_eq!(g.zone(bump), Some(if flashed || answer == "Dissipate" { Zone::Exile } else { Zone::Graveyard }), "{answer}\n{}", g.log());
        assert_eq!(g.life(them), if answer.is_empty() { 17 } else { 20 });
    });
}

/// Bump in the Night, 2021-03-19: "You must still follow any timing
/// restrictions and permissions, including those based on the card's type.
/// For instance, you can cast a sorcery using flashback only when you could
/// normally cast a sorcery."
#[test]
fn every_time_a_bump_in_the_night_is_flashed_back_is_a_time_for_a_sorcery() {
    every("Bump in the Night in each player's hand and in their graveyard, at every time that player has priority in a turn of theirs and one of the other player's, with nothing on the stack and with a spell of each player's there", |e| {
        let who = player(e);
        let active = player(e);
        let zone = e.one(&[Zone::Hand, Zone::Graveyard]);
        let mut g = Game::new(Step::EndStep, other(active));
        let bump = if zone == Zone::Hand { g.hand("Bump in the Night", who) } else { g.graveyard("Bump in the Night", who) };
        g.mana(who, "5R1BB");
        for p in [P0, P1] {
            g.library("Forest", p, 3);
            g.hand("Think Twice", p);
            g.mana(p, "1U");
        }
        // Someone attacks, so that the turn has its every step.
        let bears = g.put("Grizzly Bears", active);
        g.put("Grizzly Bears", other(active));
        g.start();
        g.next_turn();
        assert_eq!(g.state.active_player, active);
        let mut steps = Vec::new();
        while g.state.active_player == active {
            if g.asked() {
                if matches!(g.state.awaiting_action, Some(AwaitingAction::DeclareAttackers)) { g.attack(&[bears]); } else { g.idle(); }
                continue;
            }
            if g.holder() == who {
                let main = [Step::PrecombatMain, Step::PostcombatMain].contains(&g.state.step);
                assert_eq!(!g.casts_of(bump).is_empty(), main && active == who, "in {:?}", g.state.step);
                steps.push(g.state.step);
            }
            // In a copy of the game, a spell on the stack, by whoever may cast one now.
            let mut h = g.clone();
            let p = h.holder();
            h.cast(p, h.in_hand("Think Twice", p), &[]);
            h.give_priority(who);
            assert_eq!(h.state.stack.len(), 1);
            assert!(h.casts_of(bump).is_empty(), "in {:?} with a spell on the stack", h.state.step);
            g.pass();
        }
        assert_eq!(steps, [Step::Upkeep, Step::Draw, Step::PrecombatMain, Step::BeginCombat, Step::DeclareAttackers,
            Step::DeclareBlockers, Step::CombatDamage, Step::EndCombat, Step::PostcombatMain, Step::EndStep]);
    });
}

/// The same ruling's "and permissions, including those based on the card's
/// type", which a sorcery alone does not show. CR 304.1: "A player who has
/// priority may cast an instant card from their hand."; CR 307.1 of a sorcery
/// card: "during a main phase of their turn when the stack is empty". Each
/// card of the pool with flashback is offered from the graveyard at the times
/// of its type, an instant at each time its owner has priority, and at no
/// other time.
#[test]
fn every_card_with_flashback_is_cast_from_the_graveyard_at_the_times_of_its_type() {
    let cards: Vec<(String, bool)> = CARDS.with(|reg| {
        let mut names: Vec<String> = reg.all_names().iter().map(|n| (*n).to_string()).collect();
        names.sort();
        names.into_iter().map(|n| (data(&n), n)).filter(|(d, _)| d.oracle_text.contains("Flashback {"))
            .map(|(d, n)| (n, d.card_types == [CardType::Instant])).collect()
    });
    assert_eq!((cards.len(), cards.iter().filter(|c| c.1).count()), (27, 12), "{cards:?}");
    every("each of the 27 cards of the pool with flashback, 12 of them instants, in the graveyard of each player with mana and targets for it, at every time that player has priority in a turn of theirs and one of the other player's, with nothing on the stack and with a spell of whoever could cast one there", |e| {
        let (name, instant) = e.one(&cards);
        let who = player(e);
        let active = player(e);
        let mut g = Game::new(Step::EndStep, other(active));
        for p in [P0, P1] {
            for there in ["Fortress Crab", "Sol Ring"] { g.put(there, p); }
            for buried in ["Walking Corpse", "Moon Heron"] { g.graveyard(buried, p); }
            g.library("Forest", p, 3);
            g.hand("Think Twice", p);
            g.mana(p, "1U");
        }
        let card = g.graveyard(&name, who);
        // Someone attacks, so that the turn has its every step.
        let bears = g.put("Grizzly Bears", active);
        g.start();
        g.next_turn();
        assert_eq!(g.state.active_player, active);
        let offered = |g: &Game| {
            let mut g = g.clone();
            g.rich(who);
            !g.casts_of(card).is_empty()
        };
        let mut times = 0;
        while g.state.active_player == active {
            if g.asked() {
                if matches!(g.state.awaiting_action, Some(AwaitingAction::DeclareAttackers)) { g.attack(&[bears]); } else { g.idle(); }
                continue;
            }
            if g.holder() == who {
                let main = [Step::PrecombatMain, Step::PostcombatMain].contains(&g.state.step);
                assert_eq!(offered(&g), instant || main && active == who, "{name} in {:?}", g.state.step);
                times += 1;
            }
            // In a copy of the game, a spell on the stack, by whoever may cast one now.
            let mut h = g.clone();
            let p = h.holder();
            h.cast(p, h.in_hand("Think Twice", p), &[]);
            h.give_priority(who);
            assert_eq!(h.state.stack.len(), 1);
            assert_eq!(offered(&h), instant, "{name} in {:?} with a spell on the stack", h.state.step);
            g.pass();
        }
        assert_eq!(times, 10, "once in each step and main phase");
    });
}

/// Bump in the Night, 2021-03-19: "To determine the total cost of a spell,
/// start with the mana cost or alternative cost (such as a flashback cost)
/// you're paying, add any cost increases, then apply any cost reductions. The
/// mana value of the spell is determined only by its mana cost, no matter
/// what the total cost to cast the spell was."
///
/// Nothing in the pool makes this spell cost more or less: Heartless
/// Summoning reduces creature spells and is there to show it.
#[test]
fn every_bump_in_the_night_costs_what_is_printed_from_where_it_is_cast_and_is_worth_one() {
    every("Bump in the Night in each player's hand and graveyard, with none to seven Plains and none or one of a Swamp and a Mountain, beside Heartless Summoning or not; and milled by Mindshrieker", |e| {
        let who = player(e);
        let zone = e.one(&[Zone::Hand, Zone::Graveyard, Zone::Library]);
        let mut g = Game::new(Step::PrecombatMain, who);
        if zone == Zone::Library {
            let shrieker = g.put("Mindshrieker", who);
            g.library("Bump in the Night", who, 1);
            g.mana(who, "2");
            g.start();
            g.activate(who, shrieker, 0, &[Target::Player(who)]);
            g.resolve_top();
            assert_eq!(g.pt(shrieker), (2, 2), "a mana value of one");
            return;
        }
        let (plains, swamp, mountain) = (e.of(8), e.yes(), e.yes());
        let bump = if zone == Zone::Hand { g.hand("Bump in the Night", who) } else { g.graveyard("Bump in the Night", who) };
        if e.yes() { g.put("Heartless Summoning", who); }
        for _ in 0..plains { g.put("Plains", who); }
        if swamp { g.put("Swamp", who); }
        if mountain { g.put("Mountain", who); }
        g.start();
        let lands = plains + usize::from(swamp) + usize::from(mountain);
        let enough = if zone == Zone::Hand { swamp } else { mountain && lands >= 6 };
        assert_eq!(g.may_cast(who, bump), enough, "{zone:?}: {plains} Plains, Swamp {swamp}, Mountain {mountain}");
        if !enough { return; }
        g.cast(who, bump, &[Target::Player(other(who))]);
        let tapped = g.state.objects_in_zone(Zone::Battlefield, who).iter().filter(|o| o.tapped).count();
        assert_eq!(tapped, if zone == Zone::Hand { 1 } else { 6 });
    });
}

/// Bump in the Night, 2021-03-19: "If a card with flashback is put into your
/// graveyard during your turn, you can cast it if it's legal to do so before
/// any other player can take any actions."
#[test]
fn every_bump_in_the_night_put_into_the_graveyard_may_be_cast_at_once() {
    every("Bump in the Night put into each player's graveyard in each of their main phases by its own resolution, milled by Dream Twist and by Armored Skaab, discarded to Civilized Scholar and countered", |e| {
        let who = player(e);
        let them = other(who);
        let second = e.yes();
        let how = e.one(&["itself", "Dream Twist", "Armored Skaab", "Civilized Scholar", "Counterspell"]);
        let mut g = Game::new(Step::PrecombatMain, who);
        let bump = if ["itself", "Civilized Scholar", "Counterspell"].contains(&how) { g.hand("Bump in the Night", who) }
            else { g.library("Bump in the Night", who, 1)[0] };
        g.library("Forest", who, 6);
        g.mana(who, "5R2UB");
        g.mana(them, "UU");
        let counter = g.hand("Counterspell", them);
        let helper = match how {
            "Dream Twist" | "Armored Skaab" => Some(g.hand(how, who)),
            "Civilized Scholar" => Some(g.put(how, who)),
            _ => None,
        };
        g.start();
        if second { g.advance_to(Step::PostcombatMain); }
        match how {
            "itself" => g.casts(who, bump, &[Target::Player(them)]),
            "Counterspell" => { g.cast(who, bump, &[Target::Player(them)]); g.casts(them, counter, &[obj(bump)]); }
            "Dream Twist" => g.casts(who, helper.unwrap(), &[Target::Player(who)]),
            "Armored Skaab" => { g.casts(who, helper.unwrap(), &[]); g.resolve_top(); }
            _ => { g.activate(who, helper.unwrap(), 0, &[]); g.resolve_top(); g.choose(who, obj(bump)); }
        }
        // The very next decision is its owner's, and this is among what they may do.
        assert_eq!((g.zone(bump), g.holder()), (Some(Zone::Graveyard), who));
        g.act(who, &g.casts_of(bump)[0].clone());
        assert_eq!(g.zone(bump), Some(Zone::Stack));
    });
}

// ------------------------------------------------------ Burning Vengeance

/// Burning Vengeance, 2025-01-24: "Burning Vengeance's triggered ability will
/// resolve before the spell you cast from your graveyard."
#[test]
fn every_burning_vengeance_resolves_before_the_spell_that_set_it_off() {
    every("Burning Vengeance of each player and each of Bump in the Night, Think Twice, Geistflame, Divine Reckoning, Skaab Ruinator and, with Past in Flames having resolved, Lightning Bolt cast from their graveyard, the damage aimed at each player, at a creature of each player's and at the spell's own target", |e| {
        let who = player(e);
        let them = other(who);
        let (name, cost) = e.one(&[("Bump in the Night", "5R"), ("Think Twice", "2U"), ("Geistflame", "3R"),
            ("Divine Reckoning", "5WW"), ("Skaab Ruinator", "1UU"), ("Lightning Bolt", "R3R")]);
        let aim = e.of(4);
        let mut g = Game::new(Step::PrecombatMain, who);
        let vengeance = g.put("Burning Vengeance", who);
        let spell = g.graveyard(name, who);
        for _ in 0..3 { g.graveyard("Grizzly Bears", who); }
        let (mine, theirs) = (g.put("Fortress Crab", who), g.put("Fortress Crab", them));
        g.mana(who, cost);
        g.library("Forest", who, 3);
        let flames = g.hand("Past in Flames", who);
        g.start();
        if name == "Lightning Bolt" { g.casts(who, flames, &[]); }
        g.give_priority(who);
        let targets: &[Target] = match name {
            "Bump in the Night" => &[Target::Player(them)],
            "Geistflame" | "Lightning Bolt" => &[obj(theirs)],
            _ => &[],
        };
        g.cast(who, spell, targets);
        if g.asked() && matches!(g.prompt().1, ResolutionChoiceKind::ChooseExileFromGraveyard { .. }) {
            let three: Vec<ObjectId> = g.state.objects_in_zone(Zone::Graveyard, who).into_iter()
                .filter(|o| o.name == "Grizzly Bears").map(|o| o.id).collect();
            g.answer(who, ResolvedChoice::ChosenExileSet(three));
        }
        let target = [Target::Player(who), Target::Player(them), obj(mine), obj(theirs)][aim].clone();
        g.choose(who, target);
        assert!(matches!(&g.state.stack[..], [StackEntry::Spell(s), StackEntry::Trigger(t)] if *s == spell && t.source.id == vengeance),
            "the ability is above the spell: {:?}", g.state.stack);
        let mut wanted = g.table();
        g.resolve_top();
        match aim { 0 | 1 => wanted.life[if aim == 0 { at(who) } else { at(them) }] -= 2,
            2 => wanted.on(mine).damage += 2, _ => wanted.on(theirs).damage += 2 }
        same(g.table(), wanted, &g.log());
        assert!(matches!(g.state.stack[..], [StackEntry::Spell(s)] if s == spell), "and the spell has yet to resolve");
    });
}

// -------------------------------------- Cackling Counterpart and Evil Twin

/// What is printed on a creature, or granted by a copy effect, as it stands
/// there: all that a copy takes.
fn looks(g: &Game, id: ObjectId) -> (String, (i32, i32), Vec<Color>, Vec<String>, Vec<Keyword>) {
    let mut colors = g.state.colors_of(id, &g.reg);
    colors.sort_by_key(|c| format!("{c:?}"));
    let mut subtypes = g.state.subtypes_of(id, &g.reg);
    subtypes.sort();
    let keywords = [Keyword::Flying, Keyword::FirstStrike, Keyword::DoubleStrike, Keyword::Deathtouch, Keyword::Defender, Keyword::Haste,
        Keyword::Hexproof, Keyword::Indestructible, Keyword::Intimidate, Keyword::Lifelink, Keyword::Menace, Keyword::Reach,
        Keyword::Trample, Keyword::Vigilance].into_iter().filter(|&k| g.has(id, k)).collect();
    (g.name(id), g.pt(id), colors, subtypes, keywords)
}
/// The creature cards of the pool that say nothing of anything's entering but
/// that something may trigger, and are no legends: not the nineteen of
/// `ENTERING`, nor Essence of the Wild, of which there is a test below.
fn plain_creature_cards() -> Vec<String> {
    creature_cards().into_iter().filter(|n| n != "Essence of the Wild" && !ENTERING.iter().any(|c| c.0 == n)
        && !data(n).supertypes.contains(&Supertype::Legendary)).collect()
}

/// Copies a creature that is not as it was printed, and compares the copy
/// with a card of the same name put beside it in a second game, to which
/// nothing has been done.
fn is_copied_as_printed(e: &mut Every, maker: Maker) {
    let names = plain_creature_cards();
    let name = e.one(&names);
    let who = player(e);
    let whose = if maker == Maker::Twin { player(e) } else { who };
    let changed = e.one(&["worn and grown", "made a Vampire", "taken"]);
    let mut g = Game::new(Step::PrecombatMain, who);
    // Creature cards for the ones that count them, two in each graveyard.
    for p in [P0, P1] { for _ in 0..2 { g.graveyard("Grizzly Bears", p); } g.library("Forest", p, 3); g.hand("Forest", p); }
    let original = g.put(&name, whose);
    g.state.add_counters(original, CounterType::PlusOnePlusOne, 2);
    let copier = g.hand(if maker == Maker::Twin { "Evil Twin" } else { "Cackling Counterpart" }, who);
    let spell = match changed {
        "worn and grown" => {
            let o = g.state.get_object_mut(original).unwrap();
            (o.tapped, o.damage_marked) = (true, 1);
            for aura in ["Skeletal Grimace", "Spectral Flight"] { g.put_on(aura, who, original); }
            for equipment in ["Silver-Inlaid Dagger", "Butcher's Cleaver"] { g.put_on(equipment, whose, original); }
            g.mana(who, "G");
            g.hand("Giant Growth", who)
        }
        "taken" => { g.mana(who, "1RR"); g.hand("Traitorous Blood", who) }
        _ => { g.mana(who, "1R"); g.put("Olivia Voldaren", who) }
    };
    g.start();
    // Hexproof keeps these off a creature of the other player's (CR 702.11b),
    // protection from Vampires Olivia's ability (702.16b).
    let hexproof = whose != who && g.has(original, Keyword::Hexproof);
    if changed == "made a Vampire" {
        let may = !hexproof && name != "Elite Inquisitor";
        assert_eq!(g.targets_of(spell, 0).contains(&vec![obj(original)]), may, "{name}");
        if may {
            g.activate(who, spell, 0, &[obj(original)]);
            g.resolve_top();
            assert!(g.state.has_subtype(original, "Vampire", &g.reg));
        }
    } else if !hexproof { g.casts(who, spell, &[obj(original)]); }
    let mut printed = g.clone();
    // Sturmgeist counts the cards in hand, and the copier has left it by then.
    printed.state.move_object(copier, Zone::Exile, &printed.reg);
    let second = printed.put(&name, who);
    let before: Vec<ObjectId> = g.table().battlefield.into_keys().collect();
    g.mana(who, if maker == Maker::Twin { "2UB" } else { "1UU" });
    if maker == Maker::Twin {
        g.casts(who, copier, &[]);
        g.choose(who, obj(original));
    } else {
        g.casts(who, copier, &[obj(original)]);
    }
    let made = new_ones(&g, &before).into_iter().find(|&id| !g.is_land(id)).unwrap_or_else(|| panic!("a copy of {name}\n{}", g.log()));
    assert_eq!(looks(&g, made), looks(&printed, second), "{name}, {changed}\n{}", g.log());
    let o = g.state.get_object(made).unwrap();
    assert_eq!((o.tapped, o.damage_marked, o.counters.iter().map(|(_, n)| *n).sum::<u32>(), o.controller), (false, 0, 0, who), "{name}, {changed}");
    assert!(g.table().battlefield.values().all(|t| t.on != Some(made)), "nothing is attached to it");
    assert_eq!(o.is_token, maker == Maker::Counterpart);
    assert_eq!(has_the_twins_ability(&g, made), maker == Maker::Twin, "{name}, {changed}");
}
/// Whether `id` is offered "{U}{B}, {T}: Destroy target creature with the same
/// name as this creature." of Evil Twin's copy effect, in a copy of the game in
/// which its controller has the mana and has had it since the turn began.
fn has_the_twins_ability(g: &Game, id: ObjectId) -> bool { !twins_activations(&mut g.clone(), id).is_empty() }
fn twins_activations(g: &mut Game, id: ObjectId) -> Vec<Action> {
    let who = g.state.get_object(id).unwrap().controller;
    g.state.get_object_mut(id).unwrap().summoning_sick = false;
    g.mana(who, "UB");
    g.give_priority(who);
    let twin = g.reg.get_id_by_name("Evil Twin").unwrap();
    g.activations_of(id).into_iter().filter(|a| matches!(a, Action::ActivateAbility { source_card_id: Some(c), .. } if *c == twin)).collect()
}

/// Cackling Counterpart, 2025-01-24: "The token copies exactly what was
/// printed on the original creature and nothing else (unless that creature is
/// copying something else or is a token; see below). It doesn't copy whether
/// that creature is tapped or untapped, whether it has any counters on it or
/// Auras and Equipment attached to it, or any non-copy effects that have
/// changed its power, toughness, types, color, or so on."
#[test]
fn every_creature_cackling_counterpart_copies_is_as_it_was_printed() {
    every("each creature card of the pool that says nothing of how or as what a creature enters, legends apart, copied by each player's Cackling Counterpart with two +1/+1 counters on it and besides tapped, damaged, enchanted, equipped and grown until end of turn at once, made a Vampire by Olivia Voldaren, or given haste by Traitorous Blood", |e| is_copied_as_printed(e, Maker::Counterpart));
}

/// Evil Twin, 2017-03-14: "Evil Twin copies exactly what was printed on the
/// original creature (unless that creature is copying something else or is a
/// token; see below) and it gains the activated ability. It doesn't copy
/// whether that creature is tapped or untapped, whether it has any counters
/// on it or any Auras and Equipment attached to it, or any non-copy effects
/// that have changed its power, toughness, types, color, or so on."
#[test]
fn every_creature_an_evil_twin_copies_is_as_it_was_printed() {
    every("each creature card of the pool that says nothing of how or as what a creature enters, legends apart, under each player, copied by each player's Evil Twin with two +1/+1 counters on it and besides tapped, damaged, enchanted and equipped at once, and, where hexproof or protection does not keep it away, grown until end of turn, made a Vampire by Olivia Voldaren, or taken with Traitorous Blood", |e| is_copied_as_printed(e, Maker::Twin));
}

/// Cackling Counterpart, 2025-01-24: "If the copied creature has {X} in its
/// mana cost, X is considered to be 0." Evil Twin, 2017-03-14: "If the chosen
/// creature has {X} in its mana cost, X is considered to be 0."
///
/// Mikaeus, the Lunarch is the pool's one: he "enters with X +1/+1 counters
/// on him", and is a 0/0. The legend rule has one player keep one of two
/// (CR 704.5j).
#[test]
fn every_copy_of_a_mikaeus_enters_with_x_as_none() {
    every("Mikaeus, the Lunarch cast by each player with X from one to four, and copied by that player's Cackling Counterpart, by their Evil Twin or by the other player's in the next turn, with none to two Glorious Anthems of the copier's, either of two legends kept", |e| {
        let who = player(e);
        let x = e.number(1..=4);
        let how = e.one(&["Cackling Counterpart", "Evil Twin", "the other player's Evil Twin"]);
        let copier = if how.starts_with("the other") { other(who) } else { who };
        let anthems = e.number(0..=2);
        let mut g = Game::new(Step::PrecombatMain, who);
        let mikaeus = g.hand("Mikaeus, the Lunarch", who);
        for _ in 0..anthems { g.put("Glorious Anthem", copier); }
        let copy = g.hand(if how == "Cackling Counterpart" { how } else { "Evil Twin" }, copier);
        for p in [P0, P1] { g.library("Forest", p, 4); }
        for _ in 0..x { g.mana(who, "W"); }
        g.mana(who, "W");
        g.start();
        g.give_priority(who);
        let cast = g.casts_of(mikaeus).remove(0);
        g.act(who, &cast);
        while g.asked() {
            let ResolutionChoiceKind::ChooseXFunding { options, .. } = g.prompt().1 else { panic!("{:?}", g.prompt()) };
            let mut all = FundingResponse::default();
            for group in &options.groups { all.taps.insert(group.name.clone(), group.max_contribution()); }
            g.answer(who, ResolvedChoice::XFunding(all));
        }
        g.resolve_all();
        assert_eq!(g.counters(mikaeus, CounterType::PlusOnePlusOne) as i32, x, "{}", g.log());
        if copier != who { g.on_to(copier, Step::PrecombatMain); }
        g.mana(copier, if how == "Cackling Counterpart" { "1UU" } else { "2UB" });
        let before: Vec<ObjectId> = g.table().battlefield.into_keys().collect();
        if how == "Cackling Counterpart" { g.casts(copier, copy, &[obj(mikaeus)]); } else { g.casts(copier, copy, &[]); g.choose(copier, obj(mikaeus)); }
        if anthems == 0 {
            // A 0/0, it dies as the rule of legends would have one go.
            while g.asked() { g.choose(who, obj(mikaeus)); }
            assert!(new_one(&g, &before).is_none(), "{}", g.log());
            return;
        }
        let new = new_one(&g, &before).expect("the copy");
        if copier == who { g.choose(who, obj(new)); assert!(!g.here(mikaeus)); }
        assert_eq!((g.name(new).as_str(), g.counters(new, CounterType::PlusOnePlusOne), g.pt(new)),
            ("Mikaeus, the Lunarch", 0, (anthems, anthems)), "{}", g.log());
    });
}

/// Cackling Counterpart, 2025-01-24: "If the copied creature is a token, the
/// token that's created copies the original characteristics of that token as
/// stated by the effect that created the token." Evil Twin, 2017-03-14: "If
/// the chosen creature is a token, Evil Twin copies the original
/// characteristics of that token as stated by the effect that created the
/// token. Evil Twin is not a token in this case."
#[test]
fn every_token_copied_is_as_the_effect_that_made_it_stated() {
    #[allow(clippy::type_complexity)]
    let made: [(&str, &str, &str, (i32, i32), Color, &[Keyword]); 5] = [
        ("Moan of the Unhallowed", "2BB", "Zombie", (2, 2), Color::Black, &[]),
        ("Midnight Haunting", "2W", "Spirit", (1, 1), Color::White, &[Keyword::Flying]),
        ("Spider Spawning", "4G", "Spider", (1, 2), Color::Green, &[Keyword::Reach]),
        ("Garruk Relentless", "", "Wolf", (2, 2), Color::Green, &[]),
        ("Bloodline Keeper", "", "Vampire", (2, 2), Color::Black, &[Keyword::Flying]),
    ];
    every("a token made by each of Moan of the Unhallowed, Midnight Haunting, Spider Spawning, Garruk Relentless and Bloodline Keeper for each player, copied by that player's Cackling Counterpart and by each player's Evil Twin, with nothing done to it, with two +1/+1 counters and Demonmail Hauberk on it, and grown until end of turn", |e| {
        let (maker, cost, kind, size, color, keywords) = e.one(&made);
        let who = player(e);
        let twin = e.yes();
        let copier = if twin { player(e) } else { who };
        let change = e.of(3);
        let mut g = Game::new(Step::PrecombatMain, who);
        g.graveyard("Grizzly Bears", who);
        for p in [P0, P1] { g.library("Forest", p, 3); }
        let permanent = cost.is_empty();
        let source = if permanent { g.put(maker, who) } else { g.hand(maker, who) };
        let growth = g.hand("Giant Growth", who);
        let copy = g.hand(if twin { "Evil Twin" } else { "Cackling Counterpart" }, copier);
        g.mana(who, cost);
        g.start();
        let before: Vec<ObjectId> = g.table().battlefield.into_keys().collect();
        if permanent {
            g.activate(who, source, usize::from(maker == "Garruk Relentless"), &[]);
            g.resolve_top();
        } else { g.casts(who, source, &[]); }
        let token = new_ones(&g, &before)[0];
        match change {
            1 => { g.state.add_counters(token, CounterType::PlusOnePlusOne, 2); g.put_on("Demonmail Hauberk", who, token); }
            2 => { g.mana(who, "G"); g.casts(who, growth, &[obj(token)]); }
            _ => {}
        }
        if copier != g.state.active_player { g.on_to(copier, Step::PrecombatMain); }
        g.mana(copier, if twin { "2UB" } else { "1UU" });
        let before: Vec<ObjectId> = g.table().battlefield.into_keys().collect();
        if twin { g.casts(copier, copy, &[]); g.choose(copier, obj(token)); } else { g.casts(copier, copy, &[obj(token)]); }
        let new = new_one(&g, &before).expect("the copy");
        let (_, pt, colors, subtypes, has) = looks(&g, new);
        assert_eq!((pt, colors, subtypes, has), (size, vec![color], vec![kind.to_string()], keywords.to_vec()), "{maker}\n{}", g.log());
        assert_eq!(g.name(new), g.name(token));
        assert_eq!(g.state.get_object(new).unwrap().is_token, !twin, "a token, or an Evil Twin card that is none");
    });
}

/// Cackling Counterpart, 2025-01-24: "If the copied creature is copying
/// something else, then the token enters the battlefield as whatever that
/// creature copied." Evil Twin, 2017-03-14: "If the chosen creature is
/// copying something else (for example, if the chosen creature is another
/// Evil Twin), then your Evil Twin enters the battlefield as whatever the
/// chosen creature copied.", and "The activated ability that Evil Twin gains
/// as part of its copy effect is a copiable value that other effects may
/// copy."
///
/// The second copy is held to have the ability by using it: "{U}{B}, {T}:
/// Destroy target creature with the same name as this creature."
#[test]
fn every_copy_of_an_evil_twins_copy_is_what_was_copied_and_has_the_twins_ability() {
    let names = plain_creature_cards();
    every("each creature card of the pool that says nothing of how or as what a creature enters, legends apart, copied by each player's Evil Twin, and that Twin by the same player's Cackling Counterpart, by their second Evil Twin and by the other player's", |e| {
        let name = e.one(&names);
        let who = player(e);
        let how = e.of(3);
        let copier = if how == 2 { other(who) } else { who };
        let mut g = Game::new(Step::PrecombatMain, who);
        for p in [P0, P1] { for _ in 0..2 { g.graveyard("Grizzly Bears", p); } g.library("Forest", p, 6); g.hand("Forest", p); }
        let original = g.put(&name, who);
        // A creature of another name, which the ability is never offered at.
        let bystander = g.put("Fortress Crab", copier);
        let twin = g.hand("Evil Twin", who);
        let second = g.hand(if how == 0 { "Cackling Counterpart" } else { "Evil Twin" }, copier);
        g.mana(who, "2UB");
        g.start();
        g.casts(who, twin, &[]);
        g.choose(who, obj(original));
        assert_eq!(g.name(twin), name);
        g.settle();
        if copier != who { g.on_to(copier, Step::PrecombatMain); }
        g.mana(copier, if how == 0 { "1UU" } else { "2UB" });
        let before: Vec<ObjectId> = g.table().battlefield.into_keys().collect();
        if how == 0 { g.casts(copier, second, &[obj(twin)]); } else { g.casts(copier, second, &[]); g.choose(copier, obj(twin)); }
        g.order();
        let new = new_one(&g, &before).expect("the second copy");
        assert_eq!((g.name(new), g.state.get_object(new).unwrap().controller), (g.name(twin), copier), "{}", g.log());
        // Used on the first Twin, if one may and it can be destroyed.
        let offered: Vec<Action> = twins_activations(&mut g, new);
        let hexproof = copier != who && g.has(twin, Keyword::Hexproof);
        let at = |id: ObjectId| offered.iter().find(|a| matches!(a, Action::ActivateAbility { targets, .. } if targets == &[obj(id)])).cloned();
        assert!(at(new).is_some() && at(bystander).is_none() == (name != "Fortress Crab"));
        let Some(destroy) = at(twin) else { return assert!(hexproof, "{name}: {offered:?}") };
        assert!(!hexproof);
        g.act(copier, &destroy);
        g.resolve_top();
        assert_eq!(g.here(twin), g.has(new, Keyword::Indestructible), "{name}\n{}", g.log());
    });
}

/// Evil Twin, 2017-03-14: "You can choose not to copy anything. In that case,
/// Evil Twin enters the battlefield as a 0/0 creature, and is probably put
/// into the graveyard immediately."
#[test]
fn every_evil_twin_of_nothing_is_a_zero_zero() {
    every("Evil Twin cast by each player who copies nothing, with none to two creatures of each player to copy and none to two Glorious Anthems", |e| {
        let who = player(e);
        let (mine, theirs, anthems) = (e.of(3), e.of(3), e.number(0..=2));
        let mut g = Game::new(Step::PrecombatMain, who);
        for _ in 0..mine { g.put("Grizzly Bears", who); }
        for _ in 0..theirs { g.put("Goblin Piker", other(who)); }
        for _ in 0..anthems { g.put("Glorious Anthem", who); }
        let twin = g.hand("Evil Twin", who);
        g.mana(who, "2UB");
        g.start();
        g.casts(who, twin, &[]);
        if mine + theirs > 0 {
            assert_eq!(g.options().len(), mine + theirs);
            g.answer(who, ResolvedChoice::ChosenTarget(None));
        }
        assert!(!g.asked());
        if anthems == 0 { assert_eq!(g.zone(twin), Some(Zone::Graveyard)); }
        else { assert_eq!((g.zone(twin), g.name(twin).as_str(), g.pt(twin)), (Some(Zone::Battlefield), "Evil Twin", (anthems, anthems))); }
    });
}

// ----------------------------------------------------------- Caravan Vigil

/// Caravan Vigil, 2011-09-22: "You can choose to put the basic land card into
/// your hand even if a creature died the turn you cast Caravan Vigil."
#[test]
fn every_land_a_caravan_vigil_finds_goes_where_its_caster_says_if_a_creature_died() {
    every("Caravan Vigil cast by each player for each of the five basic land cards, a creature of each player's having died that turn or none, and put onto the battlefield or into hand", |e| {
        let who = player(e);
        let pick = e.of(5);
        let died = e.of(3);
        let mut g = Game::new(Step::PrecombatMain, who);
        let basics = ["Plains", "Island", "Swamp", "Mountain", "Forest"].map(|n| g.library(n, who, 1)[0]);
        g.library("Clifftop Retreat", who, 1);
        let (vigil, bolt) = (g.hand("Caravan Vigil", who), g.hand("Lightning Bolt", who));
        let creatures = [P0, P1].map(|p| g.put("Goblin Piker", p));
        g.mana(who, "GR");
        g.start();
        if died > 0 { g.casts(who, bolt, &[obj(creatures[died - 1])]); }
        g.casts(who, vigil, &[]);
        assert_eq!(g.options().len(), 5, "the basic land cards: {:?}", g.options());
        g.choose(who, obj(basics[pick]));
        let onto = died > 0 && {
            let yes = e.yes();
            g.say(who, yes);
            yes
        };
        assert!(!g.asked(), "with no creature dead nothing is asked: {:?}", g.state.awaiting_action);
        assert_eq!(g.zone(basics[pick]), Some(if onto { Zone::Battlefield } else { Zone::Hand }), "{}", g.log());
        // CR 110.5b: untapped, as nothing says otherwise.
        assert!(!g.tapped(basics[pick]));
        assert_eq!(g.library_of(who).len(), 5);
    });
}

// ------------------------------------------------------ Charmbreaker Devils

/// Charmbreaker Devils, 2017-11-17: "The instant or sorcery card returned to
/// your hand is chosen at random as Charmbreaker Devils's first ability
/// resolves. If any player responds to the ability, that player won't yet
/// know what card will be returned.", "Because the first ability doesn't
/// target the instant or sorcery card, any instants or sorceries put into
/// your graveyard in response to that ability may be returned to your hand."
/// and "All players get to see which card you chose at random as it's returned
/// to your hand."
#[test]
fn every_card_charmbreaker_devils_return_is_chosen_as_the_ability_resolves_and_seen_by_all() {
    let returned = std::cell::RefCell::new(BTreeMap::<(usize, bool, bool), Vec<String>>::new());
    every("Charmbreaker Devils of each player with none to three instant and sorcery cards in their graveyard as the upkeep begins, nothing done in response, an instant card put there by its casting, or one of them exiled, at each of sixteen seeds", |e| {
        let who = player(e);
        let cards = e.of(4);
        let cast = e.yes();
        let exiled = cards > 0 && e.yes();
        let seed = e.of(16);
        let mut g = Game::new(Step::EndStep, other(who));
        g.put("Charmbreaker Devils", who);
        g.graveyard("Grizzly Bears", who);
        let there: Vec<ObjectId> = ["Think Twice", "Divination", "Doom Blade"][..cards].iter().map(|n| g.graveyard(n, who)).collect();
        for p in [P0, P1] { g.library("Forest", p, 3); }
        let bolt = g.hand("Lightning Bolt", who);
        let purify = g.hand("Purify the Grave", other(who));
        g.mana(who, "R");
        g.mana(other(who), "W");
        g.start();
        g.advance_to(Step::Upkeep);
        assert_eq!(g.state.stack.len(), 1, "it triggers whatever the graveyard holds, as it has no target");
        // Nothing anyone sees now depends on what will be drawn: the seed is
        // set after both have looked, and no card is named anywhere.
        for p in [P0, P1] {
            let shown = format!("{:?}", g.view(p).stack);
            for n in ["Think Twice", "Divination", "Doom Blade"] { assert!(!shown.contains(n), "{shown}"); }
        }
        g.state.rng_state = 0x9E37_79B9 * (seed as u64 + 1);
        let mut may = there.clone();
        if cast { g.casts(who, bolt, &[Target::Player(other(who))]); g.order(); may.push(bolt); }
        if exiled { g.casts(other(who), purify, &[obj(there[0])]); may.retain(|&c| c != there[0]); }
        let hand = g.state.objects_in_zone(Zone::Hand, who).len();
        let mut wanted = g.table();
        g.resolve_top();
        let back: Vec<ObjectId> = may.iter().copied().filter(|&c| g.zone(c) == Some(Zone::Hand)).collect();
        assert_eq!(back.len(), may.len().min(1), "one of what is there now\n{}", g.log());
        assert_eq!(g.state.objects_in_zone(Zone::Hand, who).len(), hand + back.len());
        for &c in &back {
            wanted.graveyards[at(who)].retain(|&x| x != c);
            wanted.hands[at(who)].push(c);
            let name = g.state.get_object(c).unwrap().name.clone();
            for p in [P0, P1] {
                assert!(g.view(p).display_log.iter().any(|l| l.contains("Charmbreaker Devils") && l.contains(&name)), "p{} sees {name} returned\n{}", p.0, g.log());
            }
            returned.borrow_mut().entry((cards, cast, exiled)).or_default().push(name);
        }
        same(g.table(), wanted, &g.log());
    });
    // At random: every card that may be returned is, at one seed or another.
    for ((cards, cast, exiled), names) in returned.into_inner() {
        let mut names = names;
        names.sort();
        names.dedup();
        assert_eq!(names.len(), cards + usize::from(cast) - usize::from(exiled), "{names:?}");
    }
}

// ------------------------------------------------------- Civilized Scholar

/// Civilized Scholar, 2011-09-22: "You don't have priority between untapping
/// Civilized Scholar and transforming it. You can't activate the
/// draw-and-discard ability again, for example."
#[test]
fn every_civilized_scholar_untaps_and_transforms_with_no_one_asked_between() {
    every("Civilized Scholar of each player activated in each main phase and in the other player's turn, with none to two cards in hand beside the creature card discarded, drawn or held", |e| {
        let who = player(e);
        let when = e.of(3);
        let cards = e.of(3);
        let drawn = e.yes();
        let mut g = Game::new(Step::PrecombatMain, if when == 2 { other(who) } else { who });
        let scholar = g.put("Civilized Scholar", who);
        for _ in 0..cards { g.hand("Forest", who); }
        let bears = if drawn { g.library("Grizzly Bears", who, 1)[0] } else { g.library("Forest", who, 1); g.hand("Grizzly Bears", who) };
        g.start();
        if when == 1 { g.advance_to(Step::PostcombatMain); }
        g.activate(who, scholar, 0, &[]);
        g.resolve_top();
        if g.asked() {
            assert_eq!((g.tapped(scholar), g.name(scholar).as_str()), (true, "Civilized Scholar"));
            g.choose(who, obj(bears));
        }
        // The next decision anyone has: both are done.
        assert_eq!(g.zone(bears), Some(Zone::Graveyard));
        assert_eq!((g.tapped(scholar), g.name(scholar).as_str(), g.pt(scholar)), (false, "Homicidal Brute", (5, 1)));
        assert!(!g.asked() && g.state.stack.is_empty());
        g.give_priority(who);
        assert!(g.activations_of(scholar).is_empty(), "there is nothing left to activate");
    });
}

/// Civilized Scholar, 2011-09-22: "If Civilized Scholar attacks, and later in
/// the turn (but before the beginning of your end step), it transforms,
/// Homicidal Brute's last ability won't trigger. This is because the creature
/// attacked that turn, even if had its other face up at the time." and
/// "You'll tap and transform Homicidal Brute even if it couldn't attack."
///
/// It transforms by its own ability, which taps it, and by Moonmist. What
/// keeps it from attacking: that combat is over, Pacifism, being tapped, and
/// having come this turn.
#[test]
fn every_homicidal_brute_that_did_not_attack_turns_back_whether_it_could_have_or_not() {
    every("Civilized Scholar of each player, transformed by Moonmist in its controller's turn before combat or after it, having attacked as the Scholar, having attacked as the Brute, or not having attacked though it could, because it has Pacifism on it, because it was tapped or because it came this turn", |e| {
        let who = player(e);
        let why = e.one(&["attacked as Scholar", "attacked as Brute", "stayed", "Pacifism", "tapped", "came this turn"]);
        let late = match why { "attacked as Scholar" => true, "attacked as Brute" => false, _ => e.yes() };
        let mut g = Game::new(Step::PrecombatMain, who);
        let scholar = g.put("Civilized Scholar", who);
        let moonmist = g.hand("Moonmist", who);
        g.mana(who, "1G");
        for p in [P0, P1] { g.library("Forest", p, 3); }
        if why == "Pacifism" { g.put_on("Pacifism", other(who), scholar); }
        if why == "tapped" { g.state.get_object_mut(scholar).unwrap().tapped = true; }
        if why == "came this turn" { g.state.get_object_mut(scholar).unwrap().summoning_sick = true; }
        g.start();
        if !late { g.casts(who, moonmist, &[]); }
        let attacked = why.starts_with("attacked");
        g.advance_to(Step::DeclareAttackers);
        if matches!(g.state.awaiting_action, Some(AwaitingAction::DeclareAttackers)) {
            let could = attacked || why == "stayed";
            assert_eq!(g.eligible().0.contains(&scholar), could, "{why}");
            g.attack(&if attacked { vec![scholar] } else { vec![] });
        } else { assert!(!attacked && why != "stayed", "{why}: an attack was to be declared"); }
        g.advance_to(Step::PostcombatMain);
        if late { g.casts(who, moonmist, &[]); }
        assert_eq!(g.name(scholar), "Homicidal Brute");
        let tapped = g.tapped(scholar);
        g.advance_to(Step::EndStep);
        assert_eq!(g.triggers_of(scholar), usize::from(!attacked), "{why}\n{}", g.log());
        g.resolve_all();
        assert_eq!((g.name(scholar).as_str(), g.tapped(scholar)),
            if attacked { ("Homicidal Brute", tapped) } else { ("Civilized Scholar", true) }, "{why}\n{}", g.log());
    });
}

// ----------------------------------------------------------- Claustrophobia

/// Claustrophobia, 2015-06-22: "Claustrophobia can target and enchant a
/// tapped or untapped creature." and "The enchanted creature can still be
/// untapped in other ways. Claustrophobia will remain attached, and the
/// creature will continue to not untap during its controller's untap step."
#[test]
fn every_creature_under_claustrophobia_untaps_only_in_other_ways() {
    every("Claustrophobia cast by each player on a creature of each player's, tapped or untapped, which is then left alone or untapped by Spidery Grasp, by Village Bell-Ringer or by Traitorous Blood, over the next untap step of its controller", |e| {
        let who = player(e);
        let whose = player(e);
        let was_tapped = e.yes();
        let how = e.one(&["", "Spidery Grasp", "Village Bell-Ringer", "Traitorous Blood"]);
        let mut g = Game::new(Step::PrecombatMain, who);
        let creature = g.put("Grizzly Bears", whose);
        g.state.get_object_mut(creature).unwrap().tapped = was_tapped;
        let aura = g.hand("Claustrophobia", who);
        // Bell-Ringer untaps its controller's creatures, whose this must be.
        let helper = if how == "Village Bell-Ringer" { whose } else { who };
        let spell = (!how.is_empty()).then(|| g.hand(how, helper));
        g.mana(who, "1UU");
        g.mana(helper, "2G2W1RR");
        for p in [P0, P1] { g.library("Forest", p, 4); }
        g.start();
        g.cast(who, aura, &[obj(creature)]);
        g.resolve_all();
        assert_eq!((g.state.get_object(aura).unwrap().attached_to, g.tapped(creature)), (Some(creature), true), "{}", g.log());
        if let Some(s) = spell {
            g.cast(helper, s, &if how == "Village Bell-Ringer" { vec![] } else { vec![obj(creature)] });
            g.resolve_all();
            assert!(!g.tapped(creature), "{how}\n{}", g.log());
        }
        assert_eq!(g.state.get_object(aura).unwrap().attached_to, Some(creature), "still attached");
        // Tapped again by an attack where it was untapped, in its controller's next turn but one.
        g.on_to(whose, Step::PrecombatMain);
        assert_eq!(g.tapped(creature), how.is_empty(), "the untap step untapped nothing and tapped nothing\n{}", g.log());
        if !how.is_empty() {
            g.attack(&[creature]);
            assert!(g.tapped(creature));
            g.on_to(whose, Step::PrecombatMain);
            assert!(g.tapped(creature), "it still does not untap");
        }
        assert_eq!(g.state.get_object(aura).unwrap().attached_to, Some(creature));
    });
}

// ------------------------------------------------------ Creeping Renaissance

/// Creeping Renaissance, 2011-09-22: "The permanent types are artifact,
/// creature, enchantment, land, and planeswalker." Battle is one since: "There
/// are six permanent types: artifact, battle, creature, enchantment, land, and
/// planeswalker." (CR 110.4.)
#[test]
fn every_permanent_type_creeping_renaissance_may_name_returns_the_cards_of_it() {
    every("Creeping Renaissance cast by each player from hand and flashed back, naming each of the six permanent types, with each set of an artifact, an artifact creature, a creature, an enchantment, a land and a planeswalker card in the graveyard beside a sorcery card", |e| {
        let who = player(e);
        let flashed = e.yes();
        let types = ["Artifact", "Battle", "Creature", "Enchantment", "Land", "Planeswalker"];
        let named = e.of(6);
        let mut g = Game::new(Step::PrecombatMain, who);
        let cards = [("Blazing Torch", "Artifact"), ("Creepy Doll", "Artifact Creature"), ("Grizzly Bears", "Creature"),
            ("Glorious Anthem", "Enchantment"), ("Forest", "Land"), ("Liliana of the Veil", "Planeswalker")];
        let there: Vec<(ObjectId, &str)> = e.some(&cards).into_iter().map(|(n, t)| (g.graveyard(n, who), t)).collect();
        g.graveyard("Grizzly Bears", other(who));
        g.graveyard("Divination", who);
        let spell = if flashed { g.graveyard("Creeping Renaissance", who) } else { g.hand("Creeping Renaissance", who) };
        g.mana(who, if flashed { "5GG" } else { "3GG" });
        g.start();
        g.cast(who, spell, &[]);
        let mut wanted = g.table();
        g.resolve_top();
        let ResolutionChoiceKind::ChooseCardType { options, .. } = g.prompt().1 else { panic!("{:?}", g.prompt()) };
        let mut offered = options.clone();
        offered.sort();
        assert_eq!(offered, types);
        let i = options.iter().position(|o| o == types[named]).unwrap();
        g.answer(who, ResolvedChoice::ChosenIndex(i, types[named].into()));
        for (id, t) in there {
            if t.contains(types[named]) {
                wanted.graveyards[at(who)].retain(|&c| c != id);
                wanted.hands[at(who)].push(id);
            }
        }
        if flashed { wanted.exile.push(spell); } else { wanted.graveyards[at(who)].push(spell); }
        same(g.table(), wanted, &g.log());
    });
}

// ------------------------------------------------------------ Creepy Doll

/// Creepy Doll, 2011-09-22: "You don't flip the coin until the ability
/// resolves. If you want to respond to the ability, perhaps by regenerating
/// the damaged creature, you'll have to do so before you know the outcome of
/// the flip." and "If the combat damage Creepy Doll deals to a creature is
/// lethal, you'll still flip a coin. If the creature is still on the
/// battlefield (perhaps because it regenerated), it could be destroyed a
/// second time, depending on the coin flip."
#[test]
fn every_coin_creepy_doll_flips_is_flipped_as_the_ability_resolves() {
    let won = std::cell::RefCell::new([0, 0]);
    every("Creepy Doll of each player blocked by and blocking a creature it does not kill, one it kills, and Manor Skeleton regenerated or not before the damage and again or not in response to the ability, at each of eight seeds", |e| {
        let who = player(e);
        let them = other(who);
        let attacks = e.yes();
        let name = e.one(&["Fortress Crab", "Goblin Piker", "Manor Skeleton"]);
        let seed = e.of(8);
        let skeleton = name == "Manor Skeleton";
        let before = skeleton && e.yes();
        let after = before && e.yes();
        let mut g = Game::new(Step::PrecombatMain, if attacks { who } else { them });
        let doll = g.put("Creepy Doll", who);
        let creature = g.put(name, them);
        g.mana(them, "1B1B");
        g.state.rng_state = 0xA5A5_1234 * (seed as u64 + 1);
        g.start();
        let (attacker, blocker) = if attacks { (doll, creature) } else { (creature, doll) };
        g.attack(&[attacker]);
        g.block(&[(blocker, attacker)]);
        if before { g.activate(them, creature, 0, &[]); g.resolve_top(); }
        g.advance_to(Step::CombatDamage);
        let there = name == "Fortress Crab" || before;
        assert_eq!(g.here(creature), there, "{}", g.log());
        assert_eq!(g.triggers_of(doll), 1, "a coin is flipped though the damage was lethal\n{}", g.log());
        let coin = g.state.rng_state;
        if after { g.activate(them, creature, 0, &[]); g.resolve_top(); }
        assert_eq!(g.state.rng_state, coin, "nothing is drawn before the ability resolves");
        assert!(!g.log().contains("lost the coin flip"));
        let wins = g.state.clone().flip_coin();
        let mut wanted = g.table();
        g.resolve_top();
        assert_ne!(g.state.rng_state, coin, "the coin is flipped now, whether the creature is there or not");
        assert_eq!(g.log().contains("lost the coin flip"), !wins, "{}", g.log());
        if there && wins {
            if after { wanted.on(creature).tapped = true; wanted.on(creature).damage = 0; } else { wanted.dies(creature, them); }
        }
        same(g.table(), wanted, &g.log());
        won.borrow_mut()[usize::from(wins)] += 1;
    });
    assert!(won.into_inner().iter().all(|&n| n > 0), "both sides come up over the seeds");
}

// -------------------------------------------------------------- Curiosity

/// Curiosity, 2023-09-01: "Curiosity doesn't trigger if the enchanted
/// creature deals damage to a planeswalker or to a battle.", "You draw one
/// card each time the enchanted creature deals damage to an opponent, no
/// matter how much damage it deals." and "If you control Curiosity and it's
/// enchanting an opponent's creature, you won't draw a card when that
/// creature deals damage to you. The creature has to deal damage to one of
/// your opponents for the ability to trigger."; 2011-09-22: ""You" refers to
/// the controller of Curiosity, which may be different from the controller of
/// the enchanted creature. "An opponent" refers to an opponent of Curiosity's
/// controller." and "Any damage dealt by the enchanted creature to an
/// opponent will cause Curiosity to trigger, not just combat damage."
///
/// Rage Thrower ("Whenever another creature dies, this creature deals 2
/// damage to target player or planeswalker.") is the creature. The pool has
/// no battle.
#[test]
fn every_curiosity_draws_one_card_for_damage_to_its_controllers_opponent_and_to_no_one_else() {
    every("Curiosity of each player on Rage Thrower of each player, dealing none to four damage in combat to the other player or a planeswalker of theirs, or 2 with its ability to each player and to a planeswalker of each, the card drawn or not", |e| {
        let who = player(e);
        let whose = player(e);
        let combat = e.yes();
        let at_walker = e.yes();
        let hurt = if combat { other(whose) } else { player(e) };
        let damage = if combat { e.of(5) } else { 2 };
        let mut g = Game::new(Step::PrecombatMain, whose);
        // A 4/2, made to deal what it is to deal.
        let thrower = g.put("Rage Thrower", whose);
        if combat && damage < 4 {
            g.put_on("Sensory Deprivation", who, thrower);
            if damage == 0 { g.put_on("Sensory Deprivation", who, thrower); }
            else if damage > 1 { g.state.add_counters(thrower, CounterType::PlusOnePlusOne, u32::try_from(damage).unwrap() - 1); }
        }
        let curiosity = g.put_on("Curiosity", who, thrower);
        let walkers = [P0, P1].map(|p| { let w = g.put("Garruk Relentless", p); set_loyalty(&mut g.state, w, 9); w });
        for p in [P0, P1] { g.library("Forest", p, 3); }
        let (bolt, piker) = (g.hand("Lightning Bolt", whose), g.put("Goblin Piker", whose));
        g.mana(whose, "R");
        g.start();
        let target = if at_walker { obj(walkers[at(hurt)]) } else { Target::Player(hurt) };
        let dealt = if combat { g.pt(thrower).0.max(0) } else { 2 };
        let before = (g.life(hurt), g.counters(walkers[at(hurt)], CounterType::Loyalty));
        if combat {
            if at_walker { g.attack_planeswalker(thrower, walkers[at(hurt)]); } else { g.attack(&[thrower]); }
            g.advance_to(Step::CombatDamage);
        } else {
            g.casts(whose, bolt, &[obj(piker)]);
            g.choose(whose, target);
            g.resolve_top();
        }
        let after = (g.life(hurt), g.counters(walkers[at(hurt)], CounterType::Loyalty));
        let lost = if at_walker { i32::try_from(before.1 - after.1).unwrap() } else { before.0 - after.0 };
        assert_eq!(lost, dealt, "{}", g.log());
        let triggers = !at_walker && hurt == other(who) && dealt > 0;
        assert_eq!(g.triggers_of(curiosity), usize::from(triggers), "{dealt} damage\n{}", g.log());
        if !triggers { return; }
        let mut wanted = g.table();
        g.resolve_top();
        let yes = e.yes();
        g.say(who, yes);
        if yes {
            let card = wanted.libraries[at(who)].remove(0);
            wanted.hands[at(who)].push(card);
        }
        same(g.table(), wanted, &g.log());
    });
}

// ----------------------------------------------------------------- Curses

/// Curse of Oblivion, 2011-09-22: "If the enchanted player has only one card
/// in their graveyard, they exile that card."
#[test]
fn every_curse_of_oblivion_has_two_cards_exiled_or_the_one_there_is() {
    every("Curse of Oblivion of each player on each player with none to four cards in their graveyard, and each two of them they may exile", |e| {
        let who = player(e);
        let cursed = player(e);
        let cards = e.of(5);
        let mut g = Game::new(Step::EndStep, other(cursed));
        attach_curse_to_player(&mut g.state, &CARDS.with(Rc::clone), "Curse of Oblivion", who, cursed);
        let there: Vec<ObjectId> = ["Forest", "Divination", "Grizzly Bears", "Think Twice"][..cards].iter().map(|n| g.graveyard(n, cursed)).collect();
        g.graveyard("Forest", other(cursed));
        for p in [P0, P1] { g.library("Forest", p, 3); }
        g.start();
        g.advance_to(Step::Upkeep);
        let mut wanted = g.table();
        g.resolve_top();
        let gone = if cards > 2 {
            let first = e.of(cards - 1);
            let second = first + 1 + e.of(cards - 1 - first);
            let two = vec![there[first], there[second]];
            assert_eq!(g.prompt().0, cursed, "the enchanted player chooses");
            g.answer(cursed, ResolvedChoice::ChosenObjectSet(two.clone()));
            two
        } else { there };
        assert!(!g.asked(), "{:?}", g.state.awaiting_action);
        wanted.graveyards[at(cursed)].retain(|c| !gone.contains(c));
        wanted.exile.extend(gone);
        same(g.table(), wanted, &g.log());
    });
}

/// Curse of Stalked Prey, 2011-09-22: "The ability will trigger when any
/// creature deals combat damage to the enchanted player, including one
/// controlled by another opponent or even by the enchanted player (if combat
/// damage gets redirected somehow)."
///
/// With two players and nothing in the pool to redirect damage, the creatures
/// are the other player's, whoever's the Curse is. The next test redirects it.
#[test]
fn every_creature_that_damages_a_player_under_curse_of_stalked_prey_gets_a_counter() {
    every("Curse of Stalked Prey of each player on each player, and each set of three attackers of each player, one a token and one with double strike, unblocked or blocked, the abilities that trigger together put on the stack in each order", |e| {
        let who = player(e);
        let cursed = player(e);
        let active = player(e);
        let mut g = Game::new(Step::PrecombatMain, active);
        let curse = attach_curse_to_player(&mut g.state, &CARDS.with(Rc::clone), "Curse of Stalked Prey", who, cursed);
        let bears = g.put("Grizzly Bears", active);
        let double = g.put("Fortress Crab", active);
        grant_keyword(&mut g.state, double, Keyword::DoubleStrike);
        let token = g.put("Goblin Piker", active);
        g.state.get_object_mut(token).unwrap().is_token = true;
        let wall = g.grown("Fortress Crab", other(active), 10);
        g.start();
        let attackers = e.some(&[bears, double, token]);
        let blocked = if attackers.is_empty() { None } else { let n = e.of(attackers.len() + 1); attackers.get(n).copied() };
        g.attack(&attackers);
        if !attackers.is_empty() { g.block(&blocked.map(|b| (wall, b)).into_iter().collect::<Vec<_>>()); }
        g.advance_ordering(Step::EndCombat, e);
        for &c in &[bears, double, token] {
            let hits = if !attackers.contains(&c) || blocked == Some(c) || cursed == active { 0 } else if c == double { 2 } else { 1 };
            if g.here(c) { assert_eq!(g.counters(c, CounterType::PlusOnePlusOne), hits, "{}", g.log()); }
        }
        assert!(g.here(curse));
    });
}

/// "If a creature would deal combat damage to its controller's opponent, it
/// deals that damage to its controller instead.", a card for a test: none of
/// the pool redirects damage.
struct TurnedBlades;
impl TurnedBlades {
    fn turned(state: &GameState, event: &ReplaceableEvent) -> Option<ReplaceableEvent> {
        let ReplaceableEvent::DealsDamage { source, target: DamageTarget::Player(hurt), amount, combat: true } = event else { return None };
        let its = state.get_object(*source)?.controller;
        (*hurt != its).then_some(ReplaceableEvent::DealsDamage { source: *source, target: DamageTarget::Player(its), amount: *amount, combat: true })
    }
}
impl mtg_engine::cards::CardBehavior for TurnedBlades {
    fn card_data(&self) -> mtg_engine::cards::CardData {
        mtg_engine::cards::CardData {
            name: "Turned Blades".into(),
            cost: Some(ManaCost::new(vec![ManaSymbol::Generic(2)])),
            card_types: vec![CardType::Enchantment],
            oracle_text: "If a creature would deal combat damage to its controller's opponent, it deals that damage to its controller instead.".into(),
            ..Default::default()
        }
    }
    fn replacement_offer(&self, state: &GameState, _: ObjectId, event: &ReplaceableEvent, _: &CardRegistry) -> Option<String> {
        Self::turned(state, event).map(|_| "Turned Blades: to its controller instead".into())
    }
    fn replace_event(&self, state: &mut GameState, _: ObjectId, event: &ReplaceableEvent, _: &CardRegistry) -> Option<Replacement> {
        Self::turned(state, event).map(Replacement::Modified)
    }
}

/// The same ruling's "or even by the enchanted player (if combat damage gets
/// redirected somehow)".
#[test]
fn every_creature_whose_damage_is_turned_on_its_cursed_controller_gets_a_counter() {
    let reg = Rc::new({ let mut r = registry(); r.register(Box::new(TurnedBlades)); r });
    every("Curse of Stalked Prey of each player on each player, and each set of three attackers of each player, one a token and one with double strike, under an effect that has them deal their combat damage to their own controller, or without it, the abilities that trigger together put on the stack in each order", |e| {
        let who = player(e);
        let cursed = player(e);
        let active = player(e);
        let turned = e.yes();
        let mut g = Game::with(Rc::clone(&reg), Step::PrecombatMain, active);
        attach_curse_to_player(&mut g.state, &reg, "Curse of Stalked Prey", who, cursed);
        if turned { g.put("Turned Blades", other(active)); }
        let bears = g.put("Grizzly Bears", active);
        let double = g.put("Fortress Crab", active);
        grant_keyword(&mut g.state, double, Keyword::DoubleStrike);
        let token = g.put("Goblin Piker", active);
        g.state.get_object_mut(token).unwrap().is_token = true;
        g.start();
        let attackers = e.some(&[bears, double, token]);
        g.attack(&attackers);
        g.advance_ordering(Step::EndCombat, e);
        let hurt = if turned { active } else { other(active) };
        let grows = hurt == cursed;
        let mut damage = 0;
        for (c, power, strikes) in [(bears, 2, 1), (double, 1, 2), (token, 2, 1)] {
            let strikes = if attackers.contains(&c) { strikes } else { 0 };
            assert_eq!(g.counters(c, CounterType::PlusOnePlusOne), if grows { strikes } else { 0 }, "{}", g.log());
            // The second strike has the counter of the first.
            damage += power * strikes + if grows && strikes == 2 { 1 } else { 0 };
        }
        assert_eq!((g.life(hurt), g.life(other(hurt))), (20 - damage as i32, 20), "{}", g.log());
    });
}

/// Curse of the Bloody Tome, 2011-09-22: "If the enchanted player has only
/// one card in their library, they put that card into their graveyard."
#[test]
fn every_curse_of_the_bloody_tome_mills_two_cards_or_what_there_is() {
    every("Curse of the Bloody Tome of each player on each player with none to four cards in their library", |e| {
        let who = player(e);
        let cursed = player(e);
        let cards = e.of(5);
        let mut g = Game::new(Step::EndStep, other(cursed));
        attach_curse_to_player(&mut g.state, &CARDS.with(Rc::clone), "Curse of the Bloody Tome", who, cursed);
        g.library("Forest", cursed, cards);
        g.library("Forest", other(cursed), 3);
        g.start();
        g.advance_to(Step::Upkeep);
        let mut wanted = g.table();
        g.resolve_top();
        let library = &mut wanted.libraries[at(cursed)];
        let milled: Vec<ObjectId> = library.drain(..cards.min(2)).collect();
        wanted.graveyards[at(cursed)].extend(milled);
        same(g.table(), wanted, &g.log());
        assert!(!g.over());
    });
}

/// Curse of the Nightly Hunt, 2011-09-22: "The enchanted player still chooses
/// which player or planeswalker each creature they control attacks."
#[test]
fn every_creature_under_the_nightly_hunt_attacks_whom_its_controller_chooses() {
    every("Curse of the Nightly Hunt of each player on each player with one to three creatures, the other player with none to two planeswalkers, and each way of sending each creature at the player, at a planeswalker or nowhere", |e| {
        let who = player(e);
        let cursed = player(e);
        let (n, m) = (e.number(1..=3), e.of(3));
        let mut g = Game::new(Step::PrecombatMain, cursed);
        attach_curse_to_player(&mut g.state, &CARDS.with(Rc::clone), "Curse of the Nightly Hunt", who, cursed);
        let creatures: Vec<ObjectId> = (0..n).map(|_| g.put("Grizzly Bears", cursed)).collect();
        let walkers: Vec<ObjectId> = ["Garruk Relentless", "Liliana of the Veil"][..m].iter()
            .map(|w| { let w = g.put(w, other(cursed)); set_loyalty(&mut g.state, w, 9); w }).collect();
        g.start();
        g.advance_to(Step::DeclareAttackers);
        let (mut at_player, mut at_walkers, mut home) = (vec![], vec![], 0);
        for &c in &creatures {
            match e.of(m + 2) {
                0 => home += 1,
                1 => at_player.push((c, other(cursed))),
                w => at_walkers.push((c, walkers[w - 2])),
            }
        }
        let action = Action::DeclareAttackers { attackers: at_player.clone(), planeswalker_attacks: at_walkers.clone() };
        assert_eq!(g.legal().permits(&action), home == 0, "{action:?}");
        if home > 0 { return; }
        let life = g.life(other(cursed));
        g.act(cursed, &action);
        g.advance_to(Step::EndCombat);
        assert_eq!(life - g.life(other(cursed)), 2 * i32::try_from(at_player.len()).unwrap());
        for &w in &walkers {
            let hits = at_walkers.iter().filter(|a| a.1 == w).count();
            assert_eq!(g.counters(w, CounterType::Loyalty) as usize, 9 - 2 * hits);
        }
    });
}

/// What may keep a creature from attacking (CR 508.1a, 508.1c).
const HOME: [&str; 7] = ["", "tapped", "Pacifism", "Bonds of Faith", "came this turn", "came this turn with haste", "has defender"];
/// Holds a creature that must attack if able to attacking where it can and to staying where it cannot.
fn attacks_if_able(e: &mut Every, name: &str) {
    let aura = name == "Furor of the Bitten";
    let who = player(e);
    let made = player(e);
    let first = e.one(&HOME);
    let second = if aura { "" } else { e.one(&HOME) };
    let mut g = Game::new(Step::PrecombatMain, made);
    if !aura { attach_curse_to_player(&mut g.state, &CARDS.with(Rc::clone), name, who, made); }
    let mut able = Vec::new();
    for home in if aura { vec![first] } else { vec![first, second] } {
        let c = g.put(if home == "has defender" { "One-Eyed Scarecrow" } else { "Grizzly Bears" }, made);
        if aura { g.put_on(name, who, c); }
        match home {
            "tapped" => g.state.get_object_mut(c).unwrap().tapped = true,
            "Pacifism" | "Bonds of Faith" => { g.put_on(home, who, c); }
            "came this turn" | "came this turn with haste" => g.state.get_object_mut(c).unwrap().summoning_sick = true,
            _ => {}
        }
        if home == "came this turn with haste" { grant_keyword(&mut g.state, c, Keyword::Haste); }
        if ["", "came this turn with haste"].contains(&home) { able.push(c); }
    }
    let free = aura.then(|| g.put("Goblin Piker", made));
    g.start();
    let defender = other(made);
    let attack = |ids: &[ObjectId]| Action::DeclareAttackers {
        attackers: ids.iter().map(|&a| (a, defender)).collect(), planeswalker_attacks: vec![] };
    while !matches!(g.state.awaiting_action, Some(AwaitingAction::DeclareAttackers)) && g.state.step != Step::PostcombatMain { g.idle(); }
    if g.state.step == Step::PostcombatMain {
        assert!(able.is_empty() && free.is_none(), "with a creature that may attack an attack is to be declared");
        return;
    }
    let legal = g.legal();
    assert_eq!(legal.permits(&attack(&[])), able.is_empty(), "{first:?}, {second:?}: staying home");
    assert!(legal.permits(&attack(&able)), "{first:?}, {second:?}: what can attack does");
    let (eligible, must) = g.eligible();
    assert_eq!(must, able);
    let mut all = able.clone();
    all.extend(free);
    assert_eq!(eligible, all, "and what cannot may not");
}

/// Curse of the Nightly Hunt, 2011-09-22: "If, during the enchanted player's
/// declare attackers step, a creature they control is tapped, is affected by
/// a spell or ability that says it can't attack, or hasn't been under that
/// player's control continuously since the turn began (and doesn't have
/// haste), then it doesn't attack. If there's a cost associated with having
/// the creature attack, the player isn't forced to pay that cost, so it
/// doesn't have to attack in that case either."
///
/// Nothing in the pool puts a cost on attacking.
#[test]
fn every_creature_under_the_nightly_hunt_attacks_unless_something_keeps_it() {
    every("Curse of the Nightly Hunt of each player on each player with two creatures, each free to attack, tapped, under Pacifism, under Bonds of Faith, come this turn without haste, come this turn with it, or with defender", |e| attacks_if_able(e, "Curse of the Nightly Hunt"));
}

/// Furor of the Bitten, 2020-06-23: "If the enchanted creature can't attack
/// for any reason (such as being tapped or having come under that player's
/// control that turn), then it doesn't attack. If there's a cost associated
/// with having it attack, the player isn't forced to pay that cost, so it
/// doesn't have to attack in that case either."
///
/// Nothing in the pool puts a cost on attacking.
#[test]
fn every_creature_under_furor_of_the_bitten_attacks_unless_something_keeps_it() {
    every("Furor of the Bitten of each player on a creature of each player's that is free to attack, tapped, under Pacifism, under Bonds of Faith, come this turn without haste, come this turn with it, or has defender, beside a creature that may stay home", |e| attacks_if_able(e, "Furor of the Bitten"));
}

// ---------------------------------------------------------- Dearly Departed

/// Dearly Departed, 2011-09-22: "The effect is cumulative. Human creatures
/// you control will enter with a +1/+1 counter for each Dearly Departed in
/// your graveyard." and "In most cases, when determining whether a creature
/// entering under your control should get a +1/+1 counter, you'll simply look
/// at what the creature will look like on the battlefield. You'll consider
/// any effects affecting a creature entering under your control."
///
/// An Evil Twin is a Shapeshifter that may be a Human as it enters, and a
/// Human under Essence of the Wild is none.
#[test]
fn every_creature_that_will_be_a_human_enters_with_a_counter_for_each_dearly_departed() {
    every("none to three Dearly Departed in one graveyard and none to one in the other as each player casts Evil Twin copying a Human, a creature that is none, or nothing, casts a Human, and a creature that is none, with Essence of the Wild under their control or not, and makes a token of a Human with Cackling Counterpart", |e| {
        let who = player(e);
        let (mine, theirs) = (e.of(4), e.of(2));
        let how = e.one(&["Twin of a Human", "Twin of a Bear", "Twin of nothing", "Hamlet Captain", "Coral Merfolk", "Cackling Counterpart"]);
        let essence = how != "Twin of nothing" && e.yes();
        let mut g = Game::new(Step::PrecombatMain, who);
        for (n, p) in [(mine, who), (theirs, other(who))] { for _ in 0..n { g.graveyard("Dearly Departed", p); } }
        let human = g.put("Selfless Cathar", who);
        let bears = g.put("Grizzly Bears", who);
        if essence { g.put("Essence of the Wild", who); }
        g.put("Glorious Anthem", who);    // for an Evil Twin that copies nothing
        let spell = g.hand(if how.starts_with("Twin") { "Evil Twin" } else { how }, who);
        g.mana(who, "3UUBG");
        g.start();
        let before: Vec<ObjectId> = g.table().battlefield.into_keys().collect();
        g.casts(who, spell, &if how == "Cackling Counterpart" { vec![obj(human)] } else { vec![] });
        if g.asked() {
            // With an Essence of the Wild the Twin is one whichever effect is applied first (its own ruling).
            match g.prompt().1 {
                ResolutionChoiceKind::ChooseTarget { .. } => match how {
                    "Twin of nothing" => g.answer(who, ResolvedChoice::ChosenTarget(None)),
                    "Twin of a Human" => g.choose(who, obj(human)),
                    _ => g.choose(who, obj(bears)),
                },
                other => panic!("{other:?}"),
            }
        }
        let new = new_one(&g, &before).expect("it entered");
        let is_human = !essence && ["Twin of a Human", "Hamlet Captain", "Cackling Counterpart"].contains(&how);
        assert_eq!(g.state.has_subtype(new, "Human", &g.reg), is_human, "{how}");
        assert_eq!(g.counters(new, CounterType::PlusOnePlusOne) as usize, if is_human { mine } else { 0 }, "{how}, Essence: {essence}\n{}", g.log());
    });
}

// -------------------------------------------------------- Delver of Secrets

/// Delver of Secrets, 2011-09-22: "You may reveal the card even if it's not
/// an instant or sorcery. Whether or not you reveal it, the card stays on top
/// of your library."
#[test]
fn every_card_a_delver_of_secrets_looks_at_stays_on_top_revealed_or_not() {
    let kinds = ["Lightning Bolt", "Divination", "Grizzly Bears", "Forest", "Blazing Torch", "Creepy Doll", "Pacifism", "Garruk Relentless"];
    every("Delver of Secrets of each player with each of an instant, a sorcery, a creature, a land, an artifact, an artifact creature, an enchantment and a planeswalker card on top, revealed or not", |e| {
        let who = player(e);
        let i = e.of(kinds.len());
        let reveal = e.yes();
        let mut g = Game::new(Step::EndStep, other(who));
        let delver = g.put("Delver of Secrets", who);
        g.library(kinds[i], who, 1);
        for p in [P0, P1] { g.library("Forest", p, 3); }
        g.start();
        g.advance_to(Step::Upkeep);
        let mut wanted = g.table();
        g.resolve_top();
        assert!(!g.view(other(who)).display_log.iter().any(|l| l.contains(kinds[i])), "the other player sees nothing of a card looked at");
        g.say(who, reveal);
        if reveal && i < 2 {
            let d = wanted.on(delver);
            d.name = "Insectile Aberration".into();
            d.pt = Some((3, 2));
        }
        // The library's order is part of the table.
        same(g.table(), wanted, &g.log());
        assert_eq!(g.view(other(who)).display_log.iter().any(|l| l.contains(kinds[i])), reveal, "revealed to everyone\n{}", g.log());
    });
}

// ------------------------------------------------------- Demonmail Hauberk

/// Demonmail Hauberk, 2011-09-22: "You can sacrifice the creature Demonmail
/// Hauberk is equipping in order to equip it to another creature."
#[test]
fn every_creature_demonmail_hauberk_is_on_may_be_sacrificed_to_move_it() {
    every("Demonmail Hauberk of each player with one to three creatures, attached to none or each of them, each sacrificed to equip it to each of them", |e| {
        let who = player(e);
        let n = e.of(3) + 1;
        let mut g = Game::new(Step::PrecombatMain, who);
        let creatures: Vec<ObjectId> = (0..n).map(|_| g.put("Grizzly Bears", who)).collect();
        let hauberk = g.put("Demonmail Hauberk", who);
        let on = e.of(n + 1);
        if on > 0 { g.state.attach(hauberk, creatures[on - 1]); }
        let (paid, target) = (e.of(n), e.of(n));
        g.start();
        let mut wanted = g.table();
        let action = g.activations_of(hauberk).into_iter().find(|a| matches!(a,
            Action::ActivateAbility { targets, sacrifice, .. } if targets == &[obj(creatures[target])] && *sacrifice == Some(creatures[paid])))
            .unwrap_or_else(|| panic!("not offered: {:?}", g.activations_of(hauberk)));
        g.act(who, &action);
        assert!(!g.here(creatures[paid]), "it is a cost");
        g.resolve_top();
        wanted.dies(creatures[paid], who);
        if on == paid + 1 { wanted.on(hauberk).on = None; }
        if target != paid {
            // Aimed at the creature that paid for it, it goes on nothing new (CR 608.2b).
            if on > 0 && on != paid + 1 { wanted.on(creatures[on - 1]).pt = Some((2, 2)); }
            wanted.on(hauberk).on = Some(creatures[target]);
            wanted.on(creatures[target]).pt = Some((6, 4));
        }
        same(g.table(), wanted, &g.log());
    });
}

// -------------------------------------------------------- Desperate Ravings

/// Desperate Ravings, 2016-06-08: "You draw two cards and discard one
/// randomly all while Desperate Ravings is resolving. Nothing can happen
/// between the two, and no player may choose to take actions."
#[test]
fn every_desperate_ravings_draws_and_discards_with_no_one_asked_between() {
    let discarded = std::cell::RefCell::new(BTreeMap::<usize, Vec<usize>>::new());
    every("Desperate Ravings cast by each player from hand and flashed back, in each player's turn, with none to three cards in hand, at each of sixteen seeds", |e| {
        let who = player(e);
        let flashed = e.yes();
        let active = player(e);
        let held = e.of(4);
        let seed = e.of(16);
        let mut g = Game::new(Step::PrecombatMain, active);
        let ravings = if flashed { g.graveyard("Desperate Ravings", who) } else { g.hand("Desperate Ravings", who) };
        let mut cards: Vec<ObjectId> = (0..held).map(|_| g.hand("Forest", who)).collect();
        cards.extend(&g.library("Lightning Bolt", who, 2));
        g.library("Forest", who, 2);
        g.mana(who, if flashed { "2U" } else { "1R" });
        g.mana(who, "R");
        g.start();
        g.state.rng_state = 0x1357_9BDF * (seed as u64 + 1);
        g.cast(who, ravings, &[]);
        let mut wanted = g.table();
        g.give_priority(who);
        g.pass();
        // The last pass, after which the next anyone is asked is with all of it done.
        if g.holder() == other(who) { g.pass(); }
        assert!(!g.asked() && g.state.stack.is_empty());
        assert_eq!(g.holder(), active);
        let gone: Vec<usize> = (0..cards.len()).filter(|&i| g.zone(cards[i]) == Some(Zone::Graveyard)).collect();
        assert_eq!(gone.len(), 1, "{}", g.log());
        wanted.libraries[at(who)].drain(..2);
        wanted.hands[at(who)] = cards.iter().enumerate().filter(|(i, _)| *i != gone[0]).map(|(_, &c)| c).collect();
        wanted.graveyards[at(who)].push(cards[gone[0]]);
        if flashed { wanted.exile.push(ravings); } else { wanted.graveyards[at(who)].push(ravings); }
        same(g.table(), wanted, &g.log());
        discarded.borrow_mut().entry(held).or_default().push(gone[0]);
    });
    for (held, mut which) in discarded.into_inner() {
        which.sort_unstable();
        which.dedup();
        assert_eq!(which.len(), held + 2, "any card of the hand, drawn or held before, may be the one: {which:?}");
    }
}

// ------------------------------------------------- Disciple of Griselbrand

/// Disciple of Griselbrand, 2011-09-22: "The amount of life you gain is equal
/// to the toughness of the creature as it last existed on the battlefield,
/// not its toughness in the graveyard."
#[test]
fn every_creature_sacrificed_to_a_disciple_of_griselbrand_gives_the_toughness_it_had_there() {
    every("Disciple of Griselbrand of each player, in each player's turn, sacrificing itself, a Fortress Crab, a Boneyard Wurm with one to three creature cards in the graveyard and a Geist-Honored Monk, with none to two +1/+1 counters, as many at least as keep it alive, and with Holy Strength, Dead Weight, Glorious Anthem, Heartless Summoning or nothing", |e| {
        let who = player(e);
        let active = player(e);
        let name = e.one(&["Disciple of Griselbrand", "Fortress Crab", "Boneyard Wurm", "Geist-Honored Monk"]);
        let with = e.one(&["", "Holy Strength", "Dead Weight", "Glorious Anthem", "Heartless Summoning"]);
        let cards = if name == "Boneyard Wurm" { e.number(1..=3) } else { 1 };
        let base = match name { "Disciple of Griselbrand" => 1 + 2, "Fortress Crab" => 6, "Boneyard Wurm" => cards, _ => 2 };
        let change = match with { "Holy Strength" => 2, "Dead Weight" => -2, "Glorious Anthem" => 1, "Heartless Summoning" => -1, _ => 0 };
        let counters = e.number((1 - base - change).max(0)..=2);
        let mut g = Game::new(Step::PrecombatMain, active);
        let disciple = g.grown("Disciple of Griselbrand", who, 2);    // there whatever else is
        let fodder = if name == "Disciple of Griselbrand" { disciple } else { g.put(name, who) };
        if counters > 0 { g.state.add_counters(fodder, CounterType::PlusOnePlusOne, u32::try_from(counters).unwrap()); }
        for _ in 0..cards { g.graveyard("Grizzly Bears", who); }
        let aura = ["Holy Strength", "Dead Weight"].contains(&with);
        if aura { g.put_on(with, who, fodder); } else if !with.is_empty() { g.put(with, who); }
        g.mana(who, "1");
        g.start();
        let toughness = base + counters + change;
        let action = { g.give_priority(who); g.activations_of(disciple).into_iter().find(|a| matches!(a,
            Action::ActivateAbility { sacrifice, .. } if *sacrifice == Some(fodder))).expect("offered") };
        g.act(who, &action);
        assert_eq!(g.zone(fodder), Some(Zone::Graveyard));
        g.resolve_all();
        assert_eq!((g.life(who), g.life(other(who))), (20 + toughness, 20), "{name}, {counters} counters, {with}\n{}", g.log());
    });
}

// --------------------------------------------------------------- Dissipate

/// Dissipate, 2004-10-04: "The card does not go to the graveyard before being
/// exiled."
///
/// One change of zones, from the stack to exile: the engine counts those of
/// every object.
#[test]
fn every_spell_dissipate_counters_goes_from_the_stack_to_exile() {
    let spells = [("Divination", "2U"), ("Lightning Bolt", "R"), ("Grizzly Bears", "1G"), ("Blazing Torch", "1"), ("Glorious Anthem", "1WW"), ("Think Twice", "2U")];
    every("Dissipate cast by each player on a sorcery, an instant, a creature, an artifact, an enchantment and a flashed-back spell of each player's", |e| {
        let who = player(e);
        let caster = player(e);
        let (name, cost) = e.one(&spells);
        let mut g = Game::new(Step::PrecombatMain, caster);
        let spell = if name == "Think Twice" { g.graveyard(name, caster) } else { g.hand(name, caster) };
        let dissipate = g.hand("Dissipate", who);
        g.mana(caster, cost);
        g.mana(who, "1UU");
        g.start();
        let targets = if name == "Lightning Bolt" { vec![Target::Player(P0)] } else { vec![] };
        g.cast(caster, spell, &targets);
        let zones = g.state.get_object(spell).unwrap().zone_change_count;
        g.cast(who, dissipate, &[obj(spell)]);
        let mut wanted = g.table();
        g.resolve_all();
        wanted.exile.push(spell);
        wanted.graveyards[at(who)].push(dissipate);
        same(g.table(), wanted, &g.log());
        assert_eq!(g.state.get_object(spell).unwrap().zone_change_count, zones + 1, "one change of zones");
    });
}

// ------------------------------------------------------- Elder of Laurels

/// Elder of Laurels, 2011-09-22: "The number of creatures you control is
/// counted as the ability resolves." and "Once the ability has resolved, the
/// bonus won't change if the number of creatures you control changes later in
/// the turn."
#[test]
fn every_elder_of_laurels_bonus_is_counted_once_as_the_ability_resolves() {
    every("Elder of Laurels of each player aimed at a creature of each player's, with none to three other creatures of its controller's and none or two of the other player's, one of them destroyed, two made or neither in response, and one destroyed, two made or neither after", |e| {
        let who = player(e);
        let whose = player(e);
        let (others, theirs) = (e.of(4), e.of(2) * 2);
        let changes = ["", "Lightning Bolt", "Midnight Haunting"];
        let (first, then) = (e.one(&changes), e.one(&changes));
        let mut g = Game::new(Step::PrecombatMain, who);
        let elder = g.put("Elder of Laurels", who);
        let target = g.put("Fortress Crab", whose);
        let fodder: Vec<ObjectId> = (0..others).map(|_| g.put("Goblin Piker", who)).collect();
        for _ in 0..theirs { g.put("Goblin Piker", other(who)); }
        g.mana(who, "3GRR2W2W");
        for _ in 0..2 { for n in &changes[1..] { g.hand(n, who); } }
        g.start();
        let mut count = 1 + others + usize::from(whose == who);
        let change = |g: &mut Game, what: &str, nth: usize| match what {
            "Lightning Bolt" if nth < fodder.len() => { g.casts(who, g.in_hand(what, who), &[obj(fodder[nth])]); -1 }
            "Midnight Haunting" => { g.casts(who, g.in_hand(what, who), &[]); 2 }
            _ => 0,
        };
        g.activate(who, elder, 0, &[obj(target)]);
        let d = change(&mut g, first, 0);
        count = count.checked_add_signed(d).unwrap();
        g.resolve_top();
        assert!(g.state.stack.is_empty());
        let x = i32::try_from(count).unwrap();
        assert_eq!(g.pt(target), (1 + x, 6 + x), "{first}\n{}", g.log());
        change(&mut g, then, 1);
        assert_eq!(g.pt(target), (1 + x, 6 + x), "and it stays so: {then}\n{}", g.log());
    });
}

// ----------------------------------------------- Endless Ranks of the Dead

/// Endless Ranks of the Dead, 2011-09-22: "If you control fewer than two
/// Zombies, you won't get any tokens." and "The number of Zombies you control
/// is counted when the ability resolves. If you control multiple Endless
/// Ranks of the Dead, the tokens you get when the first ability resolves will
/// count for the subsequent abilities (if the tokens are still under your
/// control at that time)."
#[test]
fn every_endless_ranks_of_the_dead_counts_the_zombies_there_as_it_resolves() {
    every("one to three Endless Ranks of the Dead of each player with none to six Zombies and a creature that is none, none or two Zombies of the other player's, and before each ability a Zombie destroyed or none", |e| {
        let who = player(e);
        let (ranks, zombies, theirs) = (e.of(3) + 1, e.of(7), e.of(2) * 2);
        let mut g = Game::new(Step::EndStep, other(who));
        for _ in 0..ranks { g.put("Endless Ranks of the Dead", who); }
        for _ in 0..zombies { g.put("Walking Corpse", who); }
        for _ in 0..theirs { g.put("Walking Corpse", other(who)); }
        g.put("Grizzly Bears", who);
        for _ in 0..ranks { g.hand("Lightning Bolt", other(who)); g.put("Mountain", other(who)); }
        for p in [P0, P1] { g.library("Forest", p, 3); }
        g.start();
        g.advance_to(Step::Upkeep);
        g.order();
        assert_eq!(g.state.stack.len(), ranks);
        let mine = |g: &Game| g.state.objects_in_zone(Zone::Battlefield, who).iter()
            .filter(|o| o.controller == who && g.state.has_subtype(o.id, "Zombie", &g.reg)).map(|o| o.id).collect::<Vec<_>>();
        let mut count = zombies;
        for _ in 0..ranks {
            if count > 0 && e.yes() {
                // The last made, where one was: a token no longer there does not count.
                let last = *mine(&g).last().unwrap();
                g.casts(other(who), g.in_hand("Lightning Bolt", other(who)), &[obj(last)]);
                count -= 1;
            }
            g.resolve_top();
            count += count / 2;
            assert_eq!(mine(&g).len(), count, "{}", g.log());
        }
        assert!(g.state.stack.is_empty());
    });
}

// --------------------------------------------------- Essence of the Wild

/// Essence of the Wild, 2011-09-22: "Creatures you control don't copy whether
/// Essence of the Wild is tapped or untapped, whether it has any counters on
/// it or any Auras and Equipment attached to it, or any non-copy effects that
/// have changed its power, toughness, types, color, or so on."; "Because
/// creatures you control enter as copies of Essence of the Wild, any "enters"
/// triggered abilities printed on such creatures won't trigger."; "Other
/// "enters" replacement abilities printed on the creature entering won't be
/// applied because the creature will already be Essence of the Wild at that
/// point (and therefore it won't have those abilities)."; and of one that is a
/// copy effect of its own, "No matter what order these effects are applied,
/// the creature will be a copy of Essence of the Wild when it enters."
///
/// The order is that of "Replacement effects that modify how a creature
/// enters are applied in the following order: first control-changing effects
/// [...], then copy effects [...], then all other effects.", which is CR
/// 616.1b, 616.1c and 616.1e: a card the other player owns enters under
/// Grimoire of the Dead's controller, and is a copy of the Essence they
/// control. And "If a creature [...] that's already on the battlefield copies
/// Essence of the Wild and modifies its own copy effect, that modification is
/// also copied by creatures entering under your control.": Evil Twin is the
/// one the pool has.
#[test]
fn every_creature_card_enters_beside_an_essence_of_the_wild_as_it_is_printed_and_nothing_else() {
    let names = creature_cards();
    every("each creature card of the pool returned by each player's Unburial Rites, or from the other player's graveyard by their Grimoire of the Dead, under an Essence of the Wild of theirs that is tapped, damaged, grown until end of turn and has counters, an Aura and an Equipment; and returned by the Rites under an Evil Twin that is a copy of the other player's Essence", |e| {
        let name = e.one(&names);
        let who = player(e);
        let (grimoire, twin) = e.one(&[(false, false), (true, false), (false, true)]);
        let mut g = Game::new(Step::PrecombatMain, who);
        // What the cards that count or watch look for: a creature died, there is a Zombie.
        let (bolt, piker) = (g.hand("Lightning Bolt", who), g.put("Goblin Piker", other(who)));
        g.put("Walking Corpse", who);
        let essence = g.put("Essence of the Wild", if twin { other(who) } else { who });
        let growth = g.hand("Giant Growth", who);
        let evil = g.hand("Evil Twin", who);
        g.mana(who, "R");
        if twin { g.mana(who, "2UB"); } else {
            let o = g.state.get_object_mut(essence).unwrap();
            (o.tapped, o.damage_marked) = (true, 3);
            g.state.add_counters(essence, CounterType::PlusOnePlusOne, 2);
            g.put_on("Spectral Flight", who, essence);
            g.put_on("Silver-Inlaid Dagger", who, essence);
            g.mana(who, "G");
        }
        let card = g.graveyard(&name, if grimoire { other(who) } else { who });
        let raiser = if grimoire {
            let id = g.put("Grimoire of the Dead", who);
            g.state.add_counters(id, CounterType::Study, 3);
            id
        } else { g.mana(who, "4B"); g.hand("Unburial Rites", who) };
        for p in [P0, P1] { g.library("Forest", p, 5); }
        g.start();
        g.casts(who, bolt, &[obj(piker)]);
        if twin { g.casts(who, evil, &[]); g.choose(who, obj(essence)); } else { g.casts(who, growth, &[obj(essence)]); }
        let mut wanted = g.table();
        if grimoire {
            let index = if g.targets_of(raiser, 1).is_empty() { 0 } else { 1 };
            g.activate(who, raiser, index, &[]);
        } else { g.cast(who, raiser, &[obj(card)]); }
        g.resolve_top();
        assert!(!g.asked(), "{name}: nothing is asked: {:?}", g.state.awaiting_action);
        assert!(g.state.stack.is_empty(), "{name}: nothing of its own triggers\n{}", g.log());
        // Goblin Piker is raised with it by the Grimoire.
        let raised = if grimoire { vec![(card, other(who)), (piker, other(who))] } else { vec![(card, who)] };
        for (id, owner) in raised {
            wanted.graveyards[at(owner)].retain(|&c| c != id);
            wanted.battlefield.insert(id, Thing { name: "Essence of the Wild".into(), controller: who, pt: Some((6, 6)),
                damage: 0, tapped: false, counters: vec![], on: None, on_player: None });
        }
        if grimoire { wanted.dies(raiser, who); } else {
            wanted.graveyards[at(who)].push(raiser);
            wanted.hands[at(who)].retain(|&c| c != raiser);
        }
        same(g.table(), wanted, &format!("{name}\n{}", g.log()));
        let (_, _, colors, mut subtypes, keywords) = looks(&g, card);
        if grimoire {
            // "They're black Zombies in addition to their other colors and types."
            assert_eq!(subtypes, ["Avatar", "Zombie"]);
            subtypes.retain(|s| s != "Zombie");
        }
        assert_eq!((subtypes, keywords), (vec!["Avatar".to_string()], vec![]), "{name}");
        assert_eq!(colors, if grimoire { vec![Color::Black, Color::Green] } else { vec![Color::Green] }, "{name}");
        assert!(!g.state.is_legendary(card, &g.reg));
        // It has the Twin's ability just as the Twin it copies has it.
        assert_eq!(g.state.get_object(card).unwrap().copied_ability.is_some(), twin, "{name}");
    });
}

/// Essence of the Wild, 2011-09-22: "External abilities may still affect how a
/// creature enters. For example, if your opponent controls Urabrask the
/// Hidden, which reads, in part, "Creatures your opponents control enter
/// tapped," a creature entering under your control will be a tapped Essence of
/// the Wild." The external abilities of the pool that say how a creature
/// enters create it tapped (Army of the Damned), or tapped and attacking
/// (Geist of Saint Traft, Kessig Cagebreakers); Moan of the Unhallowed says
/// nothing of the kind.
#[test]
fn every_token_made_tapped_or_attacking_is_an_essence_of_the_wild_that_is() {
    // Who makes it, how many, what each is without an Essence, and how it enters.
    let makers = [("Army of the Damned", 13, "Zombie Token", 2, true, false), ("Moan of the Unhallowed", 2, "Zombie Token", 2, false, false),
        ("Geist of Saint Traft", 1, "Angel Token", 4, true, true), ("Kessig Cagebreakers", 1, "Wolf Token", 2, true, true),
        ("Kessig Cagebreakers", 2, "Wolf Token", 2, true, true), ("Kessig Cagebreakers", 3, "Wolf Token", 2, true, true)];
    every("Army of the Damned, Moan of the Unhallowed, Geist of Saint Traft and Kessig Cagebreakers with one to three creature cards in the graveyard, of each player, beside an Essence of the Wild of theirs, or an Evil Twin of theirs that is a copy of the other player's, or beside the other player's alone; and whatever attacks unblocked", |e| {
        let who = player(e);
        let them = other(who);
        let (maker, count, printed, size, tapped, attacks) = e.one(&makers);
        let whose = e.one(&["theirs", "a Twin's", "the other player's"]);
        let mut g = Game::new(Step::PrecombatMain, who);
        g.state.get_player_mut(them).life = 100;
        let essence = g.put("Essence of the Wild", if whose == "theirs" { who } else { them });
        let twin = g.hand("Evil Twin", who);
        for _ in 0..count { g.graveyard("Grizzly Bears", who); }
        let source = if attacks { g.put(maker, who) } else { g.hand(maker, who) };
        g.start();
        g.rich(who);
        if whose == "a Twin's" { g.casts(who, twin, &[]); g.choose(who, obj(essence)); }
        if attacks { g.attack(&[source]); } else { g.cast(who, source, &[]); }
        assert_eq!(g.state.stack.len(), 1);
        let mut wanted = g.table();
        let before: Vec<ObjectId> = wanted.battlefield.keys().copied().collect();
        g.resolve_top();
        assert!(!g.asked() && g.state.stack.is_empty(), "{maker}\n{}", g.log());
        if !attacks { wanted.graveyards[at(who)].push(source); }
        let new = new_ones(&g, &before);
        assert_eq!(new.len(), count, "{maker}\n{}", g.log());
        let (name, size) = if whose == "the other player's" { (printed, size) } else { ("Essence of the Wild", 6) };
        for &id in &new {
            wanted.battlefield.insert(id, Thing { name: name.into(), controller: who, pt: Some((size, size)), damage: 0, tapped,
                counters: vec![], on: None, on_player: None });
            assert_eq!(g.state.combat.as_ref().is_some_and(|c| c.attackers.get(&id) == Some(&them)), attacks, "{maker}, {whose}");
            let mut untapped = g.clone();
            untapped.state.get_object_mut(id).unwrap().tapped = false;
            assert_eq!(has_the_twins_ability(&untapped, id), whose == "a Twin's", "{maker}");
            assert!(name == printed || !g.has(id, Keyword::Flying), "an Essence does not fly");
        }
        same(g.table(), wanted, &format!("{maker}, {whose}\n{}", g.log()));
        if !attacks { return; }
        // They deal damage as the attackers they are.
        let power = g.pt(source).0;
        g.block(&[]);
        g.advance_to(Step::EndCombat);
        assert_eq!(g.life(them), 100 - power - size * i32::try_from(count).unwrap(), "{maker}, {whose}\n{}", g.log());
    });
}

/// Essence of the Wild, 2011-09-22: "If you control more than one Essence of
/// the Wild, creatures you control will enter as a copy of the one whose copy
/// effect you apply last." Two that are alike make no difference, and the
/// engine asks nothing; an Evil Twin's copy has the Twin's ability, and its
/// controller says for each creature entering whose effect is the last. Each
/// creature is held to the answer given for it, whatever was answered for the
/// one entering beside it.
#[test]
fn every_creature_enters_as_the_essence_of_the_wild_whose_effect_its_controller_applies_last() {
    every("one or two Essences of the Wild of the other player's, none to all of them taken with Traitorous Blood by each player, whose Evil Twin is a copy of one of them; then a Grizzly Bears, a Diregraf Ghoul, a second Evil Twin or a third Essence cast, a Village Bell-Ringer returned by Unburial Rites, or the two tokens of Moan of the Unhallowed; and each answer for each of them", |e| {
        let who = player(e);
        let there = e.of(2) + 1;
        let taken = e.of(there + 1);
        let copied = e.of(there);
        let next = e.one(&["Grizzly Bears", "Diregraf Ghoul", "Evil Twin", "Essence of the Wild", "Unburial Rites", "Moan of the Unhallowed"]);
        let mut g = Game::new(Step::PrecombatMain, who);
        let essences: Vec<ObjectId> = (0..there).map(|_| g.put("Essence of the Wild", other(who))).collect();
        let first = g.hand("Evil Twin", who);
        let bloods: Vec<ObjectId> = (0..taken).map(|_| g.hand("Traitorous Blood", who)).collect();
        let last = g.hand(next, who);
        let ringer = g.graveyard("Village Bell-Ringer", who);
        g.start();
        g.rich(who);
        g.casts(who, first, &[]);
        g.choose(who, obj(essences[copied]));
        for (&b, &id) in bloods.iter().zip(&essences) { g.casts(who, b, &[obj(id)]); }
        for (i, &id) in essences.iter().enumerate() {
            assert_eq!(g.state.get_object(id).unwrap().controller, if i < taken { who } else { other(who) });
        }
        let before: Vec<ObjectId> = g.table().battlefield.into_keys().collect();
        g.casts(who, last, &if next == "Unburial Rites" { vec![obj(ringer)] } else { vec![] });
        // One of those taken, all alike, and the Twin.
        let mut said = Vec::new();
        for _ in 0..if taken == 0 { 0 } else if next == "Moan of the Unhallowed" { 2 } else { 1 } {
            let (asked, ResolutionChoiceKind::ChooseTarget { mut options, optional, .. }) = g.prompt() else { panic!("{:?}", g.prompt()) };
            options.sort();
            let mut two = vec![obj(essences[0]), obj(first)];
            two.sort();
            assert_eq!((asked, options, optional), (who, two, false), "{next}");
            assert_eq!(new_ones(&g, &before), vec![], "nothing has entered yet");
            let twins = e.yes();
            said.push(twins);
            g.choose(who, obj(if twins { first } else { essences[0] }));
        }
        assert!(!g.asked() && g.state.stack.is_empty(), "{next}: {:?}\n{}", g.state.awaiting_action, g.log());
        let new = new_ones(&g, &before);
        if said.is_empty() { said = vec![true; new.len()]; }
        assert_eq!(new.len(), said.len(), "{next}\n{}", g.log());
        for (&id, twins) in new.iter().zip(said) {
            let (name, pt, colors, subtypes, keywords) = looks(&g, id);
            assert_eq!((name.as_str(), pt, colors, subtypes, keywords), ("Essence of the Wild", (6, 6), vec![Color::Green], vec!["Avatar".to_string()], vec![]), "{next}");
            assert_eq!(has_the_twins_ability(&g, id), twins, "{next}\n{}", g.log());
            assert!(!g.tapped(id), "{next} has nothing of its own");
        }
    });
}

// --------------------------------------------------------- Falkenrath Noble

/// Falkenrath Noble, 2017-03-14: "If Falkenrath Noble and another creature
/// die at the same time, Falkenrath Noble's triggered ability will trigger for
/// each of them."
#[test]
fn every_creature_that_dies_with_a_falkenrath_noble_drains_a_player() {
    every("Blasphemous Act cast by each player with one or two Falkenrath Nobles of each player's and none to three other creatures of each player's, one of them a token, and the life lost by either player", |e| {
        let who = player(e);
        let caster = player(e);
        let nobles = e.of(2) + 1;
        let (mine, theirs) = (e.of(4), e.of(4));
        let mut g = Game::new(Step::PrecombatMain, caster);
        let sources: Vec<ObjectId> = (0..nobles).map(|_| g.put("Falkenrath Noble", who)).collect();
        for n in 0..mine + theirs {
            let c = g.put("Grizzly Bears", if n < mine { who } else { other(who) });
            if n == 0 { g.state.get_object_mut(c).unwrap().is_token = true; }
        }
        let act = g.hand("Blasphemous Act", caster);
        g.mana(caster, "8R");
        g.start();
        g.casts(caster, act, &[]);
        let dead = nobles + mine + theirs;
        let mut lost = [0, 0];
        let mut first = true;
        // Each trigger's target is chosen as it is put on the stack.
        while g.asked() {
            match g.prompt() {
                (p, ResolutionChoiceKind::ChooseTarget { .. }) => {
                    assert_eq!(p, who, "the Noble's controller aims it");
                    let at_self = first && e.yes();
                    first = false;
                    let p = if at_self { who } else { other(who) };
                    lost[at(p)] += 1;
                    g.choose(who, Target::Player(p));
                }
                (p, kind) => g.answer(p, default_answer(&kind)),
            }
        }
        assert_eq!(sources.iter().map(|&s| g.triggers_of(s)).collect::<Vec<_>>(), vec![dead; nobles], "{}", g.log());
        g.resolve_all();
        let triggers = i32::try_from(dead * nobles).unwrap();
        assert_eq!(lost[0] + lost[1], triggers);
        let mut life = [20 - lost[0], 20 - lost[1]];
        life[at(who)] += triggers;
        if life[at(other(who))] > 0 { assert_eq!([g.life(P0), g.life(P1)], life, "{}", g.log()); }
        else { assert_eq!(g.winner(), Some(who)); }
    });
}
/// The first answer of a question the ruling at hand does not speak of: the
/// order of abilities that trigger at once.
fn default_answer(kind: &ResolutionChoiceKind) -> ResolvedChoice {
    match kind {
        ResolutionChoiceKind::ChooseTriggerOrder { options, .. } => ResolvedChoice::ChosenIndex(0, options[0].clone()),
        other => panic!("{other:?}"),
    }
}

// -------------------------------------------------------- Feeling of Dread

/// Feeling of Dread, 2011-09-22: "If Feeling of Dread targets two creatures,
/// and one of them is an illegal target by the time Feeling of Dread resolves,
/// the other creature will still be tapped."
#[test]
fn every_feeling_of_dread_taps_the_target_that_is_still_legal() {
    every("Feeling of Dread cast by each player from hand and flashed back at two creatures, each of each player's, and neither, the first, the second or both made illegal by dying or by hexproof", |e| {
        let who = player(e);
        let them = other(who);
        let flashed = e.yes();
        let owners = [player(e), player(e)];
        let hows = [e.one(&["", "dies", "hexproof"]), e.one(&["", "dies", "hexproof"])];
        let mut g = Game::new(Step::PrecombatMain, who);
        let creatures = [g.put("Grizzly Bears", owners[0]), g.put("Coral Merfolk", owners[1])];
        let bystander = g.put("Fortress Crab", them);
        let dread = if flashed { g.graveyard("Feeling of Dread", who) } else { g.hand("Feeling of Dread", who) };
        g.mana(who, "1U");
        // What answers it: whose, and which.
        let answers = [0, 1].map(|i| if hows[i] == "hexproof" { (owners[i], "Ranger's Guile", "G") } else { (them, "Lightning Bolt", "R") });
        for i in 0..2 { if !hows[i].is_empty() { g.hand(answers[i].1, answers[i].0); } }
        g.start();
        g.cast(who, dread, &[obj(creatures[0]), obj(creatures[1])]);
        for i in 0..2 {
            if hows[i].is_empty() { continue; }
            let (by, name, mana) = answers[i];
            g.mana(by, mana);
            g.casts(by, g.in_hand(name, by), &[obj(creatures[i])]);
        }
        g.give_priority(who);
        let mut wanted = g.table();
        g.resolve_all();
        for i in 0..2 {
            // One's own hexproof is no bar to one's own spell (CR 702.11b).
            let legal = match hows[i] { "" => true, "dies" => false, _ => owners[i] == who };
            if legal { wanted.on(creatures[i]).tapped = true; }
        }
        if flashed { wanted.exile.push(dread); } else { wanted.graveyards[at(who)].push(dread); }
        same(g.table(), wanted, &g.log());
        assert!(!g.tapped(bystander));
    });
}

// ------------------------------------------------------------ Fiend Hunter

/// Fiend Hunter, 2018-12-07: "If Fiend Hunter leaves the battlefield before
/// its first ability has resolved, its second ability will trigger and do
/// nothing. Then its first ability will resolve and exile the target creature
/// indefinitely."; "Once the exiled creature returns, it's considered a new
/// object with no relation to the object that it was. Auras attached to the
/// exiled creature will be put into their owners' graveyards. Equipment
/// attached to the exiled creature will become unattached and remain on the
/// battlefield. Any counters on the exiled creature will cease to exist."; and
/// "If a token is exiled this way, it won't return to the battlefield."
#[test]
fn every_creature_a_fiend_hunter_exiled_returns_a_new_object_or_not_at_all() {
    every("a creature card or a token of each player's, plain or tapped, damaged, with counters, a player's Aura and a player's Equipment on it, exiled by each player's Fiend Hunter that is then destroyed, that was destroyed before its first ability resolved, or that stays, over each player's next turn", |e| {
        let who = player(e);
        let whose = player(e);
        let token = e.yes();
        let worn = e.yes();
        let aura_of = if worn { player(e) } else { who };
        let gone = e.one(&["after", "before", "never"]);
        let mut g = Game::new(Step::PrecombatMain, who);
        let target = g.put("Fortress Crab", whose);
        g.state.get_object_mut(target).unwrap().is_token = token;
        g.put("Grizzly Bears", other(who));    // another there might have been
        let mut on_it = None;
        if worn {
            let o = g.state.get_object_mut(target).unwrap();
            o.tapped = true;
            o.damage_marked = 2;
            g.state.add_counters(target, CounterType::PlusOnePlusOne, 2);
            on_it = Some((g.put_on("Claustrophobia", aura_of, target), g.put_on("Butcher's Cleaver", whose, target)));
        }
        let hunter = g.hand("Fiend Hunter", who);
        let bolt = g.hand("Lightning Bolt", other(who));
        g.mana(who, "1WW");
        g.mana(other(who), "R");
        for p in [P0, P1] { g.library("Forest", p, 4); }
        g.start();
        g.casts(who, hunter, &[]);
        g.choose(who, obj(target));
        assert_eq!(g.triggers_of(hunter), 1);
        if gone == "before" {
            g.cast(other(who), bolt, &[obj(hunter)]);
            g.resolve_top();
            assert_eq!(g.zone(hunter), Some(Zone::Graveyard));
            assert_eq!(g.triggers_of(hunter), 2, "the second ability triggers\n{}", g.log());
            let before = g.table();
            g.resolve_top();
            same(g.table(), before, "and does nothing");
            assert_eq!(g.triggers_of(hunter), 1);
        }
        let mut wanted = g.table();
        g.resolve_top();
        g.choose(who, obj(target));    // "you may"
        wanted.battlefield.remove(&target);
        if !token { wanted.exile.push(target); }
        if let Some((aura, equipment)) = on_it {
            wanted.dies(aura, aura_of);
            wanted.on(equipment).on = None;
        }
        same(g.table(), wanted.clone(), &g.log());
        if gone == "after" {
            g.casts(other(who), bolt, &[obj(hunter)]);
            assert_eq!(g.triggers_of(hunter), 1);
            g.resolve_top();
            wanted.dies(hunter, who);
            wanted.hands[at(other(who))].retain(|&c| c != bolt);
            wanted.graveyards[at(other(who))].push(bolt);
            if !token {
                wanted.exile.retain(|&c| c != target);
                wanted.battlefield.insert(target, Thing { name: "Fortress Crab".into(), controller: whose, pt: Some((1, 6)),
                    damage: 0, tapped: false, counters: vec![], on: None, on_player: None });
            }
            same(g.table(), wanted, &g.log());
            if !token { assert!(g.state.get_object(target).unwrap().summoning_sick, "it has only just come"); }
        }
        let zone = g.zone(target);
        for p in [P0, P1] { g.on_to(p, Step::EndStep); }
        assert_eq!(g.zone(target), zone, "{gone}: indefinitely\n{}", g.log());
        assert_eq!(zone, if token { None } else if gone == "after" { Some(Zone::Battlefield) } else { Some(Zone::Exile) });
    });
}

// -------------------------------------------------------- Forbidden Alchemy

/// Forbidden Alchemy, 2011-09-22: "If you have fewer than four cards in your
/// library, you'll look at all the cards there and put one into your hand and
/// the rest into your graveyard."
#[test]
fn every_forbidden_alchemy_looks_at_four_cards_or_at_all_there_are() {
    every("Forbidden Alchemy cast by each player from hand and flashed back with none to six cards in their library, each card looked at put into hand", |e| {
        let who = player(e);
        let flashed = e.yes();
        let cards = e.of(7);
        let mut g = Game::new(Step::PrecombatMain, who);
        let library = g.library("Forest", who, cards);
        g.library("Forest", other(who), 6);
        let spell = if flashed { g.graveyard("Forbidden Alchemy", who) } else { g.hand("Forbidden Alchemy", who) };
        g.mana(who, if flashed { "6B" } else { "2U" });
        g.start();
        g.cast(who, spell, &[]);
        let mut wanted = g.table();
        g.resolve_top();
        let seen = &library[..cards.min(4)];
        let mut kept = None;
        if seen.len() > 1 || g.asked() {
            assert_eq!(g.options(), seen.iter().map(|&c| obj(c)).collect::<Vec<_>>());
            let one = seen[e.of(seen.len())];
            g.choose(who, obj(one));
            kept = Some(one);
        } else if let [one] = seen { kept = Some(*one); }
        assert!(!g.asked() && !g.over());
        wanted.libraries[at(who)].drain(..seen.len());
        for &c in seen { if Some(c) == kept { wanted.hands[at(who)].push(c); } else { wanted.graveyards[at(who)].push(c); } }
        if flashed { wanted.exile.push(spell); } else { wanted.graveyards[at(who)].push(spell); }
        same(g.table(), wanted, &g.log());
    });
}

// ------------------------------------------------------ Frightful Delusion

/// Frightful Delusion, 2011-09-22: "You must target a spell in order to cast
/// Frightful Delusion. You can't cast it without a legal target just to make a
/// player discard a card."
#[test]
fn every_frightful_delusion_needs_a_spell_to_target() {
    every("Frightful Delusion held by each player in each player's turn with nothing on the stack, an activated ability, a triggered ability, a spell of each player's, and a spell with an ability above it", |e| {
        let who = player(e);
        let active = player(e);
        let what = e.one(&["nothing", "activated", "triggered", "spell", "spell and ability"]);
        let caster = if what.starts_with("spell") { player(e) } else { active };
        let mut g = Game::new(Step::PrecombatMain, active);
        let delusion = g.hand("Frightful Delusion", who);
        g.mana(who, "2UU");
        g.hand("Forest", other(who));
        let elder = g.put("Elder of Laurels", caster);
        g.mana(caster, "3GR");
        let bolt = g.hand("Lightning Bolt", caster);
        let ringer = g.hand("Village Bell-Ringer", active);
        g.mana(active, "2W");
        g.start();
        let ability = |g: &mut Game| g.activate(caster, elder, 0, &[obj(elder)]);
        match what {
            "activated" => ability(&mut g),
            "triggered" => { g.casts(active, ringer, &[]); assert_eq!(g.triggers_of(ringer), 1); }
            "spell" => g.cast(caster, bolt, &[Target::Player(P0)]),
            "spell and ability" => { g.cast(caster, bolt, &[Target::Player(P0)]); ability(&mut g); }
            _ => {}
        }
        g.give_priority(who);
        let mut targets: Vec<Vec<Target>> = g.casts_of(delusion).into_iter()
            .map(|a| match a { Action::CastSpell { targets, .. } => targets, _ => unreachable!() }).collect();
        targets.dedup();
        assert_eq!(targets, if what.starts_with("spell") { vec![vec![obj(bolt)]] } else { vec![] }, "{what}");
    });
}

/// Frightful Delusion, 2011-09-22: "The player discards a card even if they
/// pay {1}."
#[test]
fn every_player_answered_with_frightful_delusion_discards_whether_they_pay_or_not() {
    every("Frightful Delusion of each player at a spell of each player's, paid for, not paid for, or with no mana to pay, with none to three cards in the hand of the spell's controller, each discarded", |e| {
        let who = player(e);
        let caster = player(e);
        let can = e.yes();
        let cards = e.of(4);
        let mut g = Game::new(Step::PrecombatMain, caster);
        let bolt = g.hand("Lightning Bolt", caster);
        let delusion = g.hand("Frightful Delusion", who);
        let held: Vec<ObjectId> = (0..cards).map(|_| g.hand("Divination", caster)).collect();
        g.mana(caster, "R");
        g.mana(who, "1UU");
        g.start();
        g.cast(caster, bolt, &[Target::Player(other(caster))]);
        g.cast(who, delusion, &[obj(bolt)]);
        // All they had is spent; this is what {1} may be paid with.
        let extra = can.then(|| g.put("Mountain", caster));
        let mut wanted = g.table();
        g.resolve_top();
        let mut paid = false;
        let mut gone = if cards == 1 { Some(held[0]) } else { None };
        while g.asked() {
            match g.prompt() {
                (p, ResolutionChoiceKind::ChooseCardFromHand { .. }) => {
                    assert_eq!(p, caster);
                    let one = held[e.of(cards)];
                    g.choose(caster, obj(one));
                    gone = Some(one);
                }
                (p, ResolutionChoiceKind::PayOrNot { .. }) => {
                    assert_eq!(p, caster);
                    assert_eq!(g.offers(ResolvedChoice::PayDecision(true)), can, "whether {{1}} can be paid");
                    paid = can && e.yes();
                    g.answer(caster, ResolvedChoice::PayDecision(paid));
                }
                (_, kind) => panic!("{kind:?}"),
            }
        }
        if let Some(c) = gone {
            wanted.hands[at(caster)].retain(|&x| x != c);
            wanted.graveyards[at(caster)].push(c);
        }
        wanted.graveyards[at(who)].push(delusion);
        if !paid { wanted.graveyards[at(caster)].push(bolt); }
        same(g.table(), wanted.clone(), &g.log());
        g.resolve_all();
        if paid { wanted.graveyards[at(caster)].push(bolt); wanted.life[at(other(caster))] -= 3; }
        same(g.table(), wanted, &g.log());
        if let Some(land) = extra { assert_eq!(g.tapped(land), paid); }
    });
}

// --------------------------------------------------------- Full Moon's Rise

/// Full Moon's Rise, 2011-09-22: "In order to regenerate Werewolves involved
/// in combat, you must sacrifice Full Moon's Rise before combat damage is
/// assigned. This means they will lose the +1/+0 and trample bonuses before
/// combat damage assignment."
#[test]
fn every_werewolf_regenerated_by_full_moons_rise_fights_without_its_bonus() {
    let faces: Vec<(&str, bool)> = DOUBLE_FACED.iter().flat_map(|c| [(c.0, false), (c.0, true)]).collect();
    let werewolves: Vec<(&str, bool)> = faces.into_iter().filter(|&(name, night)| {
        let mut g = Game::new(Step::PrecombatMain, P0);
        let id = g.put(name, P0);
        if night { apply_transform(&mut g.state, id, &g.reg); }
        // Hanweir Watchkeep has defender, two are needed to block Terror of Kruin
        // Pass, and Gatstaf Howler has intimidate and shares no colour with the Rats.
        g.state.has_subtype(id, "Werewolf", &g.reg) && ![Keyword::Defender, Keyword::Menace, Keyword::Intimidate].iter().any(|&k| g.has(id, k))
    }).collect();
    assert!(werewolves.len() > 12);
    every("each face of each double-faced card of the pool that is a Werewolf without defender, menace or intimidate, of each player, attacking into a creature with deathtouch, Full Moon's Rise sacrificed after blocks, before blocks, once damage has been dealt, or not at all", |e| {
        let (name, night) = e.one(&werewolves);
        let who = player(e);
        let when = e.one(&["after blocks", "before blocks", "after damage", "never"]);
        let mut g = Game::new(Step::PrecombatMain, who);
        let wolf = g.put(name, who);
        if night { apply_transform(&mut g.state, wolf, &g.reg); }
        let printed = g.pt(wolf);
        let its_own = g.has(wolf, Keyword::Trample);
        let rise = g.put("Full Moon's Rise", who);
        let rats = g.put("Typhoid Rats", other(who));
        g.start();
        // Some give attacking creatures more: what it has as it attacks, less the bonus, is its own.
        assert_eq!(g.pt(wolf), (printed.0 + 1, printed.1));
        assert!(g.has(wolf, Keyword::Trample));
        g.attack(&[wolf]);
        let own = g.pt(wolf).0 - 1;
        if when == "before blocks" { g.activate(who, rise, 0, &[]); g.resolve_top(); }
        g.block(&[(rats, wolf)]);
        if when == "after blocks" { g.activate(who, rise, 0, &[]); g.resolve_top(); }
        let early = when == "after blocks" || when == "before blocks";
        assert_eq!(g.has(wolf, Keyword::Trample), !early || its_own);
        assert_eq!(g.pt(wolf).0, if early { own } else { own + 1 });
        let first = g.has(wolf, Keyword::FirstStrike);
        g.advance_to(Step::CombatDamage);
        // With trample, no more than the 1 that is lethal is assigned to the Rats.
        while g.asked() {
            let ResolutionChoiceKind::AssignCombatDamage { options, .. } = g.prompt().1 else { panic!("{:?}", g.prompt()) };
            g.answer(who, ResolvedChoice::ChosenIndex(0, options[0].clone()));
        }
        // First strike kills what would have dealt it damage.
        let dies = !early && !first;
        if when == "after damage" {
            assert_eq!(g.here(wolf), !dies, "there is no regenerating what has died\n{}", g.log());
            g.activate(who, rise, 0, &[]);
            g.resolve_top();
        }
        g.advance_to(Step::PostcombatMain);
        assert_eq!(g.here(wolf), !dies, "{name}, {when}\n{}", g.log());
        assert!(!g.here(rats));
        // Trample over the 1/1: all but one of its power, the bonus with it or without.
        let over = if !early { own } else if its_own { own - 1 } else { 0 };
        assert_eq!(20 - g.life(other(who)), over, "{name}, {when}\n{}", g.log());
    });
}

// -------------------------------------------------------- Garruk Relentless

/// Garruk Relentless, 2011-09-22: "Garruk Relentless's first ability is a
/// state-triggered ability. It triggers once Garruk has two or fewer loyalty
/// counters on him and it can't retrigger while that ability is on the
/// stack." and "You don't add or remove loyalty counters from Garruk
/// Relentless when he transforms into Garruk, the Veil-Cursed. In most cases,
/// he'll have one or two loyalty counters on him."
///
/// He loses them to the creature he fights, to an attacker and to a spell.
#[test]
fn every_garruk_relentless_with_two_or_fewer_loyalty_counters_triggers_once_and_keeps_them() {
    every("Garruk Relentless of each player with three to six loyalty counters losing none to five to the creature his first ability deals damage to, to an attacker or, three at once, to Lightning Bolt, with none to two spells cast and resolved while his trigger waits", |e| {
        let who = player(e);
        let them = other(who);
        let loyalty = e.number(3..=6);
        let by = e.one(&["his ability", "an attacker", "Lightning Bolt"]);
        let damage = if by == "Lightning Bolt" { 3 } else { e.of(6) as i32 };
        let spells = e.of(3);
        let mut g = Game::new(Step::PrecombatMain, if by == "an attacker" { them } else { who });
        let garruk = g.put("Garruk Relentless", who);
        set_loyalty(&mut g.state, garruk, u32::try_from(loyalty).unwrap());
        // Fortress Crab is a 1/6, and dies of nothing here.
        let crab = g.put("Fortress Crab", them);
        if damage == 0 { g.put_on("Sensory Deprivation", who, crab); }
        if damage > 1 { g.state.add_counters(crab, CounterType::PlusOnePlusOne, u32::try_from(damage).unwrap() - 1); }
        let bolts: Vec<ObjectId> = (0..=spells).map(|_| g.hand("Lightning Bolt", them)).collect();
        for _ in 0..=spells { g.mana(them, "R"); }
        for p in [P0, P1] { g.library("Forest", p, 3); }
        g.start();
        assert!(g.state.stack.is_empty());
        match by {
            "his ability" => { g.activate(who, garruk, 0, &[obj(crab)]); g.resolve_top(); }
            "an attacker" => { g.attack_planeswalker(crab, garruk); g.advance_to(Step::CombatDamage); }
            _ => g.casts(them, bolts[spells], &[obj(garruk)]),
        }
        let left = loyalty - damage;
        if left <= 0 {
            // With none he had two or fewer too, and it triggered as he lost them (CR 603.8).
            assert_eq!((g.zone(garruk), g.triggers_of(garruk)), (Some(Zone::Graveyard), 1), "{}", g.log());
            let there = g.table();
            g.resolve_all();
            return same(g.table(), there, "there is no Garruk left to transform");
        }
        assert_eq!(g.counters(garruk, CounterType::Loyalty) as i32, left, "{}", g.log());
        let triggers = usize::from(left <= 2);
        assert_eq!(g.triggers_of(garruk), triggers, "{left} loyalty counters\n{}", g.log());
        for &b in &bolts[..spells] {
            g.casts(them, b, &[Target::Player(who)]);
            assert_eq!((g.triggers_of(garruk), g.name(garruk).as_str()), (triggers, "Garruk Relentless"), "it does not trigger again");
        }
        g.resolve_all();
        assert_eq!(g.name(garruk), if left <= 2 { "Garruk, the Veil-Cursed" } else { "Garruk Relentless" });
        assert_eq!(g.counters(garruk, CounterType::Loyalty) as i32, left, "transforming moves no counter");
        assert!(g.state.stack.is_empty(), "nor does it trigger again");
    });
}

/// Garruk Relentless, 2011-09-22: "You can't activate a loyalty ability of
/// Garruk Relentless and later that turn after he transforms activate a
/// loyalty ability of Garruk, the Veil-Cursed."
#[test]
fn every_garruk_that_transformed_after_a_loyalty_ability_has_none_left_that_turn() {
    every("Garruk Relentless of each player with five loyalty counters who has activated either of his abilities, or none, and is turned over the same turn by a creature he dealt damage to or by a spell, in either main phase", |e| {
        let who = player(e);
        let them = other(who);
        let used = e.one(&[None, Some(0), Some(1)]);
        let later = e.yes();
        let mut g = Game::new(Step::PrecombatMain, who);
        let garruk = g.put("Garruk Relentless", who);
        set_loyalty(&mut g.state, garruk, 5);
        let crab = g.grown("Fortress Crab", them, if used == Some(0) { 2 } else { 0 });
        let bolt = g.hand("Lightning Bolt", them);
        g.mana(them, "R");
        g.graveyard("Grizzly Bears", who);
        for p in [P0, P1] { g.library("Forest", p, 4); }
        g.start();
        assert_eq!((0..2).filter(|&i| !g.targets_of(garruk, i).is_empty()).count(), 2);
        match used {
            Some(0) => { g.activate(who, garruk, 0, &[obj(crab)]); g.resolve_top(); }
            Some(_) => { g.activate(who, garruk, 1, &[]); g.resolve_top(); }
            None => {}
        }
        if used != Some(0) { g.casts(them, bolt, &[obj(garruk)]); }
        g.resolve_all();
        assert_eq!((g.name(garruk).as_str(), g.counters(garruk, CounterType::Loyalty)), ("Garruk, the Veil-Cursed", 2));
        if later { g.advance_to(Step::PostcombatMain); }
        g.give_priority(who);
        let offered = |g: &Game| (0..13).filter(|&i| !g.targets_of(garruk, i).is_empty()).collect::<Vec<_>>();
        // With two loyalty counters: +1 and -1, and never -3 (CR 606.6).
        let his = if used.is_none() { vec![10, 11] } else { vec![] };
        assert_eq!(offered(&g), his, "activated before: {used:?}\n{}", g.log());
        g.on_to(who, Step::PrecombatMain);
        assert_eq!(offered(&g), [10, 11], "the next turn he may");
    });
}

/// Garruk Relentless, 2011-09-22: "The second ability of Garruk, the
/// Veil-Cursed doesn't target a creature. However, when that ability resolves,
/// you must sacrifice a creature if you control one."
#[test]
fn every_garruk_the_veil_cursed_has_a_creature_sacrificed_if_there_is_one() {
    every("the second ability of Garruk, the Veil-Cursed activated by each player with none to three creatures, one with hexproof and one indestructible, and a creature of the other player's, one of theirs destroyed in response or none, each creature sacrificed, and a creature card found", |e| {
        let who = player(e);
        let creatures = e.of(4);
        let answered = creatures > 0 && e.yes();
        let mut g = Game::new(Step::PrecombatMain, who);
        let garruk = g.put("Garruk Relentless", who);
        apply_transform(&mut g.state, garruk, &g.reg);
        set_loyalty(&mut g.state, garruk, 2);
        let mut mine: Vec<ObjectId> = ["Grizzly Bears", "Geist of Saint Traft", "Creepy Doll"][..creatures].iter().map(|n| g.put(n, who)).collect();
        g.put("Goblin Piker", other(who));
        let bolt = g.hand("Lightning Bolt", other(who));
        g.mana(other(who), "R");
        g.library("Forest", who, 2);
        let found = g.library("Walking Corpse", who, 1)[0];
        g.start();
        assert_eq!(g.targets_of(garruk, 11), vec![Vec::<Target>::new()], "it is activated with no target, whatever is there");
        g.activate(who, garruk, 11, &[]);
        assert!(!g.asked());
        if answered { g.casts(other(who), bolt, &[obj(mine.remove(0))]); }
        let mut wanted = g.table();
        g.resolve_top();
        if mine.is_empty() {
            assert!(!g.asked(), "with none sacrificed nothing is searched for");
            same(g.table(), wanted, &g.log());
            return;
        }
        let i = e.of(mine.len());
        if mine.len() > 1 {
            assert_eq!(g.options(), mine.iter().map(|&c| obj(c)).collect::<Vec<_>>(), "any of theirs, hexproof or indestructible");
            assert!(!g.offers(ResolvedChoice::ChosenTarget(None)), "and one of them must be");
            g.choose(who, obj(mine[i]));
        }
        wanted.dies(mine[i], who);
        assert_eq!(g.options(), [obj(found)]);
        g.choose(who, obj(found));
        wanted.libraries[at(who)].retain(|&c| c != found);
        wanted.hands[at(who)].push(found);
        // The rest is shuffled: its order is no longer known.
        let mut got = g.table();
        for t in [&mut got, &mut wanted] { t.libraries[at(who)].sort(); }
        same(got, wanted, &g.log());
    });
}

/// Garruk Relentless, 2011-09-22: "The number of creature cards in your
/// graveyard is counted when the third ability of Garruk, the Veil-Cursed
/// resolves. Once the ability resolves, the bonus doesn't change if that
/// number changes later in the turn." and "Only creatures you control when the
/// third ability of Garruk, the Veil-Cursed resolves will receive the bonus.
/// Creatures that enter or that you gain control of later in the turn won't be
/// affected."
#[test]
fn every_creature_garruk_the_veil_cursed_makes_larger_is_one_controlled_as_the_ability_resolves() {
    every("the third ability of Garruk, the Veil-Cursed activated by each player with none to three creature cards and another card in their graveyard, none to two creatures and one of the other player's, and before and after it resolves a creature of theirs destroyed, two Spirits made, the other player's creature taken, a card of the graveyard exiled, or nothing", |e| {
        let who = player(e);
        let them = other(who);
        let (cards, creatures) = (e.of(4), e.of(3));
        let changes = ["", "Lightning Bolt", "Midnight Haunting", "Traitorous Blood", "Purify the Grave"];
        // Traitorous Blood is a sorcery, and cannot answer an ability.
        let first = e.one(&["", "Lightning Bolt", "Midnight Haunting", "Purify the Grave"]);
        let then = e.one(&changes);
        let mut g = Game::new(Step::PrecombatMain, who);
        let garruk = g.put("Garruk Relentless", who);
        apply_transform(&mut g.state, garruk, &g.reg);
        set_loyalty(&mut g.state, garruk, 4);
        let there: Vec<ObjectId> = (0..cards).map(|_| g.graveyard("Grizzly Bears", who)).collect();
        g.graveyard("Divination", who);
        g.graveyard("Grizzly Bears", them);
        let piker = g.put("Goblin Piker", them);
        let mine: Vec<ObjectId> = (0..creatures).map(|_| g.put("Grizzly Bears", who)).collect();
        // One in hand of each, or two of one that is cast twice, and the mana for them.
        for what in [first, then] {
            if what.is_empty() { continue; }
            g.hand(what, who);
            g.mana(who, match what { "Lightning Bolt" => "R", "Midnight Haunting" => "2W", "Traitorous Blood" => "1RR", _ => "W" });
        }
        for p in [P0, P1] { g.library("Forest", p, 3); }
        g.start();
        // The number of creature cards there, once `what` is done; the `nth` of each is taken.
        let change = |g: &mut Game, what: &str, nth: usize| -> i32 {
            match what {
                "Lightning Bolt" if creatures > nth => { g.casts(who, g.in_hand(what, who), &[obj(mine[nth])]); 1 }
                "Midnight Haunting" => { g.casts(who, g.in_hand(what, who), &[]); 0 }
                "Traitorous Blood" => { g.casts(who, g.in_hand(what, who), &[obj(piker)]); 0 }
                "Purify the Grave" if cards > nth => { g.casts(who, g.in_hand(what, who), &[obj(there[nth])]); -1 }
                _ => 0,
            }
        };
        g.activate(who, garruk, 12, &[]);
        let x = cards as i32 + change(&mut g, first, 0);
        let mut wanted = g.table();
        g.resolve_top();
        assert!(g.state.stack.is_empty() && !g.asked());
        for (&id, t) in &mut wanted.battlefield {
            if let (true, Some(pt)) = (t.controller == who, t.pt) {
                t.pt = Some((pt.0 + x, pt.1 + x));
                assert!(g.has(id, Keyword::Trample), "{}", g.log());
            }
        }
        same(g.table(), wanted.clone(), &g.log());
        assert!(!g.has(piker, Keyword::Trample));
        let there_then: Vec<ObjectId> = wanted.battlefield.keys().copied().collect();
        change(&mut g, then, 1);
        for (id, t) in g.table().battlefield {
            if t.pt.is_none() { continue; }
            let old = wanted.battlefield.get(&id);
            if let Some(o) = old { assert_eq!(t.pt, o.pt, "{then}\n{}", g.log()); }
            else {
                assert!(!there_then.contains(&id));
                assert_eq!((t.pt, g.has(id, Keyword::Trample)), (Some((1, 1)), false), "a Spirit made after it");
            }
        }
        if then == "Traitorous Blood" { assert_eq!((g.pt(piker), g.state.get_object(piker).unwrap().controller), ((2, 1), who)); }
    });
}

// ------------------------------------------------------ Geist-Honored Monk

/// Geist-Honored Monk, 2011-09-22: "The ability that defines Geist-Honored
/// Monk's power and toughness works in all zones, not just the battlefield."
/// and "As long as Geist-Honored Monk is on the battlefield, its second
/// ability will count itself." (CR 604.3.)
#[test]
fn every_zone_a_geist_honored_monk_is_in_counts_its_players_creatures_and_itself_where_it_is_one() {
    every("a Geist-Honored Monk of each player with none to four other creatures of theirs and none to two of the other player's, in its owner's library, hand, on the stack, on the battlefield before and after its Spirits enter, in the graveyard and in exile", |e| {
        let who = player(e);
        let (mine, theirs) = (e.number(0..=4), e.of(3));
        let mut g = Game::new(Step::PrecombatMain, who);
        for _ in 0..mine { g.put("Grizzly Bears", who); }
        for _ in 0..theirs { g.put("Grizzly Bears", other(who)); }
        let monk = g.library("Geist-Honored Monk", who, 1)[0];
        g.library("Forest", who, 2);
        let (think, blade, purify) = (g.hand("Think Twice", who), g.hand("Doom Blade", who), g.hand("Purify the Grave", who));
        g.mana(who, "1U3WW1BW");
        g.start();
        let is = |g: &Game, zone: Zone, n: i32| assert_eq!((g.zone(monk), g.pt(monk)), (Some(zone), (n, n)), "{}", g.log());
        is(&g, Zone::Library, mine);
        g.casts(who, think, &[]);
        is(&g, Zone::Hand, mine);
        g.cast(who, monk, &[]);
        is(&g, Zone::Stack, mine);
        g.resolve_top();
        is(&g, Zone::Battlefield, mine + 1);
        g.resolve_top();
        is(&g, Zone::Battlefield, mine + 3);
        g.casts(who, blade, &[obj(monk)]);
        is(&g, Zone::Graveyard, mine + 2);
        g.casts(who, purify, &[obj(monk)]);
        is(&g, Zone::Exile, mine + 2);
    });
}

// -------------------------------------------------- Geist of Saint Traft

/// Geist of Saint Traft, 2020-08-07: "You choose which player or planeswalker
/// the Angel token is attacking. It doesn't have to be attacking the same
/// player or planeswalker that Geist of Saint Traft is attacking."; "Although
/// the Angel is an attacking creature, it was never declared as an attacking
/// creature. This means that abilities that trigger whenever a creature
/// attacks won't trigger when it enters the battlefield attacking."; "Any
/// effects that say that the Angel can't attack (such as that of Propaganda)
/// affect only the declaration of attackers. They won't stop the Angel token
/// from entering the battlefield attacking."; and "If you create more than one
/// Angel token (most likely due to Doubling Season), both are exiled at end of
/// combat. On the other hand, if something else becomes a copy of the Angel
/// token, the copy isn't exiled."
///
/// Parallel Lives makes the second Angel, Cackling Counterpart the copy. No
/// card of the pool says that creatures can't attack: a land given an effect
/// that says so stands in for one. Nothing in the pool could trigger on the
/// attack of a creature that has only just entered (Trepanation Blade watches
/// the creature it is on), so what is asked is whether the Angel attacked this
/// turn, which is what Homicidal Brute asks of itself; a test's own card that
/// triggers on any attack is played in `rulings_second_half.rs`
/// (`every_token_that_enters_attacking_sets_off_nothing_that_triggers_whenever_a_creature_attacks`).
#[test]
fn every_angel_of_a_geist_of_saint_traft_attacks_whom_its_controller_chooses_and_is_exiled() {
    every("Geist of Saint Traft of each player attacking the other player or one of none to two planeswalkers of theirs, with one Angel or, with Parallel Lives, two, each sent at each of these, with an effect that creatures can't attack come since the attack was declared or none, and one Angel copied by Cackling Counterpart or none", |e| {
        let who = player(e);
        let them = other(who);
        let walkers = e.of(3);
        let geist_at = e.of(walkers + 1);
        let angels = if e.yes() { 2 } else { 1 };
        let kept_home = e.yes();
        let copied = e.yes();
        let mut g = Game::new(Step::PrecombatMain, who);
        let geist = g.put("Geist of Saint Traft", who);
        if angels == 2 { g.put("Parallel Lives", who); }
        let walkers: Vec<ObjectId> = ["Garruk Relentless", "Liliana of the Veil"][..walkers].iter()
            .map(|w| { let w = g.put(w, them); set_loyalty(&mut g.state, w, 20); w }).collect();
        let copy = g.hand("Cackling Counterpart", who);
        g.mana(who, "1UU");
        for p in [P0, P1] { g.library("Forest", p, 3); }
        g.start();
        if geist_at == 0 { g.attack(&[geist]); } else { g.attack_planeswalker(geist, walkers[geist_at - 1]); }
        assert_eq!((g.state.stack.len(), g.triggers_of(geist)), (1, 1));
        if kept_home {
            let land = g.put("Plains", them);
            g.state.get_object_mut(land).unwrap().instance_continuous_effects = Some(vec![
                ContinuousEffect::PreventAttack { scope: EffectScope::Global(CreatureFilter::HasCardType(CardType::Creature)) }]);
            g.state.pending_triggers.clear();
        }
        let before: Vec<ObjectId> = g.table().battlefield.into_keys().collect();
        g.resolve_top();
        // What each is sent at: 0 the player, then the planeswalkers.
        let mut sent = Vec::new();
        for _ in 0..angels {
            if walkers.is_empty() { assert!(!g.asked()); sent.push(0); continue; }
            let mut all = vec![Target::Player(them)];
            all.extend(walkers.iter().map(|&w| obj(w)));
            let options = g.options();
            assert_eq!(options.len(), all.len());
            assert!(all.iter().all(|t| options.contains(t)), "{options:?}");
            let i = e.of(all.len());
            g.choose(who, all[i].clone());
            sent.push(i);
        }
        assert!(!g.asked() && g.state.stack.is_empty(), "nothing triggers on it\n{}", g.log());
        let made = new_ones(&g, &before);
        assert_eq!(made.len(), angels);
        for &a in &made {
            assert!(g.tapped(a) && g.state.combat.as_ref().unwrap().attackers.contains_key(&a), "tapped and attacking");
            assert!(!g.state.attacked_this_turn(a), "but never declared");
            assert_eq!((g.pt(a), g.has(a, Keyword::Flying)), ((4, 4) , true));
        }
        assert!(g.state.attacked_this_turn(geist));
        let mut extra = None;
        if copied {
            let there: Vec<ObjectId> = g.table().battlefield.into_keys().collect();
            g.casts(who, copy, &[obj(made[0])]);
            let c = if angels == 2 { new_ones(&g, &there) } else { vec![new_one(&g, &there).unwrap()] };
            assert!(c.iter().all(|&c| g.pt(c) == (4, 4) && !g.state.combat.as_ref().unwrap().attackers.contains_key(&c)));
            extra = Some(c);
        }
        let mut wanted = g.table();
        g.advance_to(Step::EndCombat);
        let mut dealt = vec![0; walkers.len() + 1];
        dealt[geist_at] += 2;
        for &i in &sent { dealt[i] += 4; }
        wanted.life[at(them)] -= dealt[0];
        for (i, &w) in walkers.iter().enumerate() {
            assert_eq!(g.counters(w, CounterType::Loyalty) as i32, 20 - dealt[i + 1], "{sent:?}");
            wanted.on(w).counters = g.table().on(w).counters.clone();
        }
        wanted.on(geist).tapped = true;
        same(g.table(), wanted.clone(), &g.log());
        g.resolve_all();
        for a in &made { wanted.battlefield.remove(a); }
        same(g.table(), wanted, &g.log());
        g.advance_to(Step::EndStep);
        assert!(extra.into_iter().flatten().all(|c| g.here(c)), "the copy isn't exiled");
    });
}

// --------------------------------------------------- Geistcatcher's Rig

/// Geistcatcher's Rig, 2011-09-22: "The target creature with flying is chosen
/// when the ability triggers and goes on the stack. You choose whether or not
/// Geistcatcher's Rig will deal 4 damage to it when then ability resolves."
#[test]
fn every_target_of_a_geistcatchers_rig_is_chosen_as_it_triggers_and_the_damage_as_it_resolves() {
    every("Geistcatcher's Rig cast by each player with none to two creatures with flying of each player's and one of each without, each target, the target destroyed or saved by hexproof in response or neither, and the damage dealt or not", |e| {
        let who = player(e);
        let (mine, theirs) = (e.of(3), e.of(3));
        let mut g = Game::new(Step::PrecombatMain, who);
        let fliers: Vec<(ObjectId, PlayerId)> = (0..mine + theirs).map(|n| {
            let p = if n < mine { who } else { other(who) };
            (g.grown("Moon Heron", p, 4), p)
        }).collect();
        for p in [P0, P1] { g.put("Grizzly Bears", p); }
        let rig = g.hand("Geistcatcher's Rig", who);
        let blade = g.hand("Doom Blade", other(who));
        let guile = g.hand("Ranger's Guile", other(who));
        g.mana(who, "6");
        g.mana(other(who), "1BG");
        g.start();
        g.casts(who, rig, &[]);
        if fliers.is_empty() {
            assert!(!g.asked() && g.state.stack.is_empty() && g.here(rig), "with no target it leaves the stack");
            return;
        }
        let (target, whose) = e.one(&fliers);
        // Which is asked before anyone has priority with the ability on the stack.
        if fliers.len() > 1 {
            assert_eq!(g.options(), fliers.iter().map(|f| obj(f.0)).collect::<Vec<_>>());
            g.choose(who, obj(target));
        }
        assert!(!g.asked(), "nothing is said of the damage yet: {:?}", g.state.awaiting_action);
        assert_eq!(g.triggers_of(rig), 1);
        let answer = e.of(if whose == who { 2 } else { 3 });
        match answer {
            1 => g.casts(other(who), blade, &[obj(target)]),
            2 => g.casts(other(who), guile, &[obj(target)]),
            _ => {}
        }
        let mut wanted = g.table();
        g.resolve_top();
        if answer == 0 {
            let deal = e.yes();
            match g.prompt().1 {
                ResolutionChoiceKind::YesNo { .. } => g.say(who, deal),
                ResolutionChoiceKind::ChooseTarget { options, optional, .. } => {
                    assert_eq!((options, optional), (vec![obj(target)], true));
                    g.answer(who, ResolvedChoice::ChosenTarget(deal.then(|| obj(target))));
                }
                kind => panic!("{kind:?}"),
            }
            if deal { wanted.on(target).damage = 4; }
        }
        assert!(!g.asked() && g.state.stack.is_empty(), "{:?}", g.state.awaiting_action);
        same(g.table(), wanted, &g.log());
    });
}

// ----------------------------------------------------------- Ghost Quarter

/// Ghost Quarter, 2013-07-01: "The target land's controller gets to search for
/// a basic land card even if that land wasn't destroyed by Ghost Quarter's
/// ability. This may happen because the land has indestructible or because it
/// was regenerated."; 2011-09-22: "If the targeted land is an illegal target by
/// the time Ghost Quarter's ability resolves, it won't resolve and none of its
/// effects will happen. The land's controller won't get to search for a basic
/// land card."; and 2006-05-01: "If you target Ghost Quarter with its own
/// ability, the ability won't resolve because its target is no longer on the
/// battlefield. You won't get to search for a land card."
///
/// Nothing in the pool makes a land indestructible or regenerates one: both
/// are given for the test. What makes the target illegal is a second Ghost
/// Quarter's ability above the first.
#[test]
fn every_land_ghost_quarter_targets_has_its_controller_search_unless_it_is_gone() {
    every("Ghost Quarter of each player aimed at a land of each player's that is destroyed, indestructible, regenerates or is gone by then, and at itself, with a basic land card found or not searched for", |e| {
        let who = player(e);
        let how = e.one(&["destroyed", "indestructible", "regenerates", "gone", "itself"]);
        let whose = if how == "itself" { who } else { player(e) };
        let mut g = Game::new(Step::PrecombatMain, who);
        let quarter = g.put("Ghost Quarter", who);
        let second = g.put("Ghost Quarter", who);
        let land = if how == "itself" { quarter } else { g.put("Clifftop Retreat", whose) };
        g.library("Grizzly Bears", whose, 1);
        let island = g.library("Island", whose, 1)[0];
        g.library("Clifftop Retreat", whose, 1);
        match how {
            "indestructible" => grant_keyword(&mut g.state, land, Keyword::Indestructible),
            "regenerates" => g.state.add_regeneration_shield(land),
            _ => {}
        }
        g.start();
        let index = |g: &Game, q: ObjectId| (0..3).find(|&i| g.targets_of(q, i).contains(&vec![obj(land)])).expect("it may target the land");
        let mut wanted = g.table();
        let i = index(&g, quarter);
        g.activate(who, quarter, i, &[obj(land)]);
        wanted.dies(quarter, who);
        let found = |wanted: &mut Table| {
            wanted.libraries[at(whose)].retain(|&c| c != island);
            wanted.battlefield.insert(island, Thing { name: "Island".into(), controller: whose, pt: None, damage: 0,
                tapped: false, counters: vec![], on: None, on_player: None });
        };
        let mut shuffled = false;
        if how == "gone" {
            let i = index(&g, second);
            g.activate(who, second, i, &[obj(land)]);
            g.resolve_top();
            g.say(whose, false);
            wanted.dies(second, who);
            wanted.dies(land, whose);
            same(g.table(), wanted.clone(), &g.log());
        }
        g.resolve_top();
        if how != "gone" && how != "itself" {
            assert_eq!(g.prompt().0, whose, "the land's controller searches");
            let search = e.yes();
            g.say(whose, search);
            if search {
                assert_eq!(g.options(), [obj(island)]);
                g.choose(whose, obj(island));
                found(&mut wanted);
                shuffled = true;
            }
            if how == "destroyed" { wanted.dies(land, whose); }
        }
        assert!(!g.asked() && g.state.stack.is_empty(), "{how}: {:?}", g.state.awaiting_action);
        let mut got = g.table();
        if shuffled { for t in [&mut got, &mut wanted] { t.libraries[at(whose)].sort(); } }
        same(got, wanted, &g.log());
        // CR 110.5b: untapped, as nothing says otherwise.
        assert!(!g.tapped(island));
    });
}

// -------------------------------------------------------- Graveyard Shovel

/// Graveyard Shovel, 2011-09-22: "The targeted player chooses which card to
/// exile when the ability resolves."
#[test]
fn every_card_a_graveyard_shovel_exiles_is_the_target_players_choice_as_it_resolves() {
    every("Graveyard Shovel of each player aimed at each player with none to three cards in their graveyard, a creature card first, one more put there or one exiled in response or neither, and each card chosen", |e| {
        let who = player(e);
        let target = player(e);
        let cards = e.of(4);
        let answer = e.one(&["", "Lightning Bolt", "Purify the Grave"]);
        let mut g = Game::new(Step::PrecombatMain, who);
        let shovel = g.put("Graveyard Shovel", who);
        let mut there: Vec<ObjectId> = ["Grizzly Bears", "Divination", "Forest"][..cards].iter().map(|n| g.graveyard(n, target)).collect();
        g.graveyard("Grizzly Bears", other(target));
        let spell = (!answer.is_empty()).then(|| g.hand(answer, target));
        g.mana(who, "2");
        g.mana(target, "RW");
        g.start();
        let creature = there.first().copied();
        g.activate(who, shovel, 0, &[Target::Player(target)]);
        assert!(!g.asked(), "nothing is chosen yet");
        match (answer, spell) {
            ("Lightning Bolt", Some(s)) => { g.casts(target, s, &[Target::Player(other(target))]); there.push(s); }
            // Itself in the graveyard once it has resolved.
            ("Purify the Grave", Some(s)) if cards > 0 => { g.casts(target, s, &[obj(there[0])]); there.remove(0); there.push(s); }
            _ => {}
        }
        let mut wanted = g.table();
        g.resolve_top();
        if there.len() > 1 {
            assert_eq!(g.prompt().0, target, "the target player chooses");
            let mut offered: Vec<Target> = g.options();
            offered.sort_by_key(|t| format!("{t:?}"));
            let mut all: Vec<Target> = there.iter().map(|&c| obj(c)).collect();
            all.sort_by_key(|t| format!("{t:?}"));
            assert_eq!(offered, all, "from what is there now");
        }
        if !there.is_empty() {
            let one = there[e.of(there.len())];
            if there.len() > 1 { g.choose(target, obj(one)); }
            wanted.graveyards[at(target)].retain(|&c| c != one);
            wanted.exile.push(one);
            if Some(one) == creature { wanted.life[at(who)] += 2; }
        }
        assert!(!g.asked());
        same(g.table(), wanted, &g.log());
    });
}

// --------------------------------------------------- Grimgrin, Corpse-Born

/// Grimgrin, Corpse-Born, 2013-07-01: "If Grimgrin's last ability resolves, but
/// the targeted creature isn't destroyed (perhaps because it regenerated or has
/// indestructible), you'll still put a +1/+1 on Grimgrin."; 2011-09-22: "If the
/// targeted creature is an illegal target by the time Grimgrin's last ability
/// resolves, the entire ability doesn't resolve and none of its effects will
/// occur. You won't put a +1/+1 counter on Grimgrin."; and "If the defending
/// player controls no creatures when Grimgrin attacks, the last ability will be
/// removed from the stack and have no effect."
#[test]
fn every_creature_an_attacking_grimgrin_targets_gives_him_a_counter_if_it_is_still_a_legal_target() {
    every("Grimgrin, Corpse-Born of each player attacking a player with none to three creatures (one that regenerates or not, one indestructible, one plain) beside one of his controller's, each target, and the target left alone, exiled or given hexproof in response", |e| {
        let who = player(e);
        let them = other(who);
        let n = e.of(4);
        let mut g = Game::new(Step::PrecombatMain, who);
        let grimgrin = g.put("Grimgrin, Corpse-Born", who);
        g.state.get_object_mut(grimgrin).unwrap().tapped = false;
        g.put("Grizzly Bears", who);
        let creatures: Vec<ObjectId> = ["Manor Skeleton", "Creepy Doll", "Coral Merfolk"][..n].iter().map(|c| g.put(c, them)).collect();
        let guile = g.hand("Ranger's Guile", them);
        let blade = g.hand("Swords to Plowshares", them);
        g.mana(them, "1BGW");
        g.start();
        g.attack(&[grimgrin]);
        let mut wanted = g.table();
        if n == 0 {
            assert!(g.state.stack.is_empty() && !g.asked(), "the ability is removed from the stack\n{}", g.log());
            assert_eq!(g.counters(grimgrin, CounterType::PlusOnePlusOne), 0);
            g.advance_to(Step::EndCombat);
            assert_eq!(g.life(them), 15);
            return;
        }
        let i = e.of(n);
        if n > 1 {
            assert_eq!(g.options(), creatures.iter().map(|&c| obj(c)).collect::<Vec<_>>(), "of the defending player's alone");
            g.choose(who, obj(creatures[i]));
        }
        let target = creatures[i];
        let answer = e.one(if i == 0 { &["", "regenerates", "exiled", "hexproof"][..] } else { &["", "exiled", "hexproof"][..] });
        match answer {
            "regenerates" => { g.activate(them, target, 0, &[]); g.resolve_top(); }
            "exiled" => {
                g.casts(them, blade, &[obj(target)]);
                wanted.battlefield.remove(&target);
                wanted.exile.push(target);
                wanted.life[at(them)] += g_power(i);
                wanted.hands[at(them)].retain(|&c| c != blade);
                wanted.graveyards[at(them)].push(blade);
            }
            "hexproof" => {
                g.casts(them, guile, &[obj(target)]);
                let pt = wanted.on(target).pt.unwrap();
                wanted.on(target).pt = Some((pt.0 + 1, pt.1 + 1));
                wanted.hands[at(them)].retain(|&c| c != guile);
                wanted.graveyards[at(them)].push(guile);
            }
            _ => {}
        }
        assert_eq!(g.triggers_of(grimgrin), 1);
        g.resolve_top();
        if answer.is_empty() || answer == "regenerates" {
            wanted.on(grimgrin).counters = vec![("PlusOnePlusOne".into(), 1)];
            wanted.on(grimgrin).pt = Some((6, 6));
            if answer == "regenerates" { wanted.on(target).tapped = true; }
            else if i != 1 { wanted.dies(target, them); }
        }
        same(g.table(), wanted, &format!("{answer}\n{}", g.log()));
    });
}
/// The powers printed on Manor Skeleton, Creepy Doll and Coral Merfolk.
fn g_power(i: usize) -> i32 { [1, 1, 2][i] }

// ---------------------------------------------------- Grimoire of the Dead

/// Grimoire of the Dead, 2011-09-22: ""Creature cards" includes each card with
/// the type creature, even if it has additional types, such as artifact."
#[test]
fn every_card_with_the_type_creature_is_raised_by_grimoire_of_the_dead_and_no_other() {
    let mut names: Vec<String> = CARDS.with(|r| r.all_names().into_iter().map(String::from).collect());
    names.sort();
    let (raised, raised_with_more) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
    every("each card of the pool in the graveyard of each player, Grimoire of the Dead activated by each player", |e| {
        let name = e.one(&names);
        let who = player(e);
        let whose = player(e);
        let mut g = Game::new(Step::PrecombatMain, who);
        let grimoire = g.put("Grimoire of the Dead", who);
        g.state.add_counters(grimoire, CounterType::Study, 3);
        let card = g.graveyard(&name, whose);
        // A counter of its own for one that would not live to be seen.
        g.put("Glorious Anthem", who);
        for p in [P0, P1] { g.library("Forest", p, 5); }
        g.start();
        let index = if g.targets_of(grimoire, 1).is_empty() { 0 } else { 1 };
        g.activate(who, grimoire, index, &[]);
        assert_eq!(g.zone(grimoire), Some(Zone::Graveyard));
        g.resolve_top();
        let creature = data(&name).card_types.contains(&CardType::Creature);
        assert_eq!(g.zone(card), Some(if creature { Zone::Battlefield } else { Zone::Graveyard }), "{name}\n{}", g.log());
        if creature {
            raised.set(raised.get() + 1);
            if data(&name).card_types.len() > 1 { raised_with_more.set(raised_with_more.get() + 1); }
            // Under the one player's control and the other's card still
            // (CR 108.3, 110.2), tapped if it says so itself (110.5b).
            let o = g.state.get_object(card).unwrap();
            assert_eq!((o.owner, o.controller), (whose, who), "{name}");
            assert_eq!(o.tapped, ["Diregraf Ghoul", "Grimgrin, Corpse-Born"].contains(&name.as_str()), "{name}");
            assert!(g.state.has_subtype(card, "Zombie", &g.reg) && g.state.colors_of(card, &g.reg).contains(&Color::Black), "{name}");
            assert_eq!(g.state.has_card_type(card, CardType::Artifact, &g.reg), data(&name).card_types.contains(&CardType::Artifact), "{name} keeps its other types");
        }
        assert_eq!(g.zone(grimoire), Some(Zone::Graveyard), "the Grimoire is no creature card");
    });
    assert!(raised.get() > 0 && raised_with_more.get() > 0, "the pool has creature cards of another type too");
}
