//! Ranges of what a proof takes for granted of the engine's other functions
//! (`scripts/kani/standins.tsv`): state-based actions that meet in one check
//! or follow one another (CR 704), a legend that comes about in each way
//! there is, what is destroyed together, protection beside another effect on
//! the same damage, attachments on what they may not be on, and what enters
//! tapped. Each test plays every combination of the range it states
//! (`common/every.rs`) through the engine's own game loop, every action one
//! the engine offers, and holds the outcome to one worked out here from the
//! rules in force (effective November 6, 2026).
mod common;
#[path = "common/every.rs"]
mod every;

use common::*;
use every::{every, Every};
use mtg_engine::actions::{Action, CombatPrompt, ResolvedChoice, Target};
use mtg_engine::cards::helpers::{apply_transform, search_library};
use mtg_engine::cards::{CardBehavior, CardData, CardRegistry};
use mtg_engine::damage::{DamageEffect, Prevention};
use mtg_engine::engine::{self, LegalActions};
use mtg_engine::events::{DamageTarget, GameEvent, LossReason};
use mtg_engine::funding::FundingResponse;
use mtg_engine::invariants::{check_core, check_settled};
use mtg_engine::sba::check_state_based_actions;
use mtg_engine::state::{AwaitingAction, GameResult, GameState, PendingEffect, ResolutionChoiceKind, StackEntry, TemporaryEffect};
use mtg_engine::triggers::{PendingTrigger, TriggerEvent, TriggerSource};
use mtg_engine::types::*;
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
        // `game_at_step` leaves the counter at 1 with no first turn, which no game comes to.
        state.turn_number = 3;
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

    /// The game written to a save and read back from it.
    fn saved(&mut self) {
        self.state = serde_json::from_str(&serde_json::to_string(&self.state).expect("it is saved")).expect("it is read back");
        self.state.observe_every_submit = true;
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
    /// `spell` cast for exactly its cost, X being `x`, with mana put into the pool for it.
    fn cast_for(&mut self, who: PlayerId, spell: ObjectId, targets: &[Target], x: u32) {
        self.give_priority(who);
        let name = self.state.get_object(spell).unwrap().name.clone();
        add_mana_for(&mut self.state, &self.reg, &name, who);
        add_mana(&mut self.state, who, &[(ManaType::Colorless, x)]);
        self.cast(who, spell, targets);
        if let Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseXFunding { options, .. }, .. }) = &self.state.awaiting_action {
            let mut all = FundingResponse::default();
            for (kind, n) in &options.pool { all.pool.insert(*kind, *n); }
            self.answer(who, ResolvedChoice::XFunding(all));
        }
        assert!(!self.asked() && self.state.get_player(who).mana_pool.mana.values().all(|&n| n == 0), "{:?}", self.state.get_player(who).mana_pool);
    }
    /// The abilities that have triggered put on the stack as they come, each
    /// that wants a target aimed at `at`.
    fn stacked(&mut self, at: &Target) {
        while self.asked() {
            match self.prompt() {
                (_, ResolutionChoiceKind::ChooseTriggerOrder { .. }) => self.order(),
                (who, ResolutionChoiceKind::ChooseTarget { effect: PendingEffect::AttachTargetToPendingTrigger, .. }) => self.choose(who, at.clone()),
                other => panic!("{other:?}\n{}", self.log()),
            }
        }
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
    /// Abilities that triggered at once are put on the stack as they come,
    /// where the ruling does not speak of their order.
    fn order(&mut self) {
        while self.asked() {
            let (who, ResolutionChoiceKind::ChooseTriggerOrder { options, .. }) = self.prompt() else { return };
            self.answer(who, ResolvedChoice::ChosenIndex(0, options[0].clone()));
        }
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
    /// An attack of which some go at a planeswalker.
    fn attack_with(&mut self, at_player: &[ObjectId], at_walkers: &[(ObjectId, ObjectId)]) {
        self.advance_to(Step::DeclareAttackers);
        let active = self.state.active_player;
        self.act(active, &Action::DeclareAttackers {
            attackers: at_player.iter().map(|&a| (a, other(active))).collect(), planeswalker_attacks: at_walkers.to_vec() });
    }
    fn block(&mut self, blocks: &[(ObjectId, ObjectId)]) {
        self.advance_to(Step::DeclareBlockers);
        self.act(other(self.state.active_player), &Action::DeclareBlockers { assignments: blocks.to_vec() });
    }

    fn zone(&self, id: ObjectId) -> Option<Zone> { self.state.get_object(id).map(|o| o.zone) }
    fn controller(&self, id: ObjectId) -> PlayerId { self.state.get_object(id).expect("it is there").controller }
    fn here(&self, id: ObjectId) -> bool { self.zone(id) == Some(Zone::Battlefield) }
    fn life(&self, who: PlayerId) -> i32 { self.state.get_player(who).life }
    fn pt(&self, id: ObjectId) -> (i32, i32) {
        (self.state.effective_power(id, &self.reg).unwrap(), self.state.effective_toughness(id, &self.reg).unwrap())
    }
    fn is_land(&self, id: ObjectId) -> bool { self.state.has_card_type(id, CardType::Land, &self.reg) }
    fn has(&self, id: ObjectId, k: Keyword) -> bool { self.state.has_keyword(id, k, &self.reg) }
    fn tapped(&self, id: ObjectId) -> bool { self.state.get_object(id).unwrap().tapped }
    fn name(&self, id: ObjectId) -> String { self.state.name_of(id, &self.reg) }
    fn library_of(&self, who: PlayerId) -> Vec<ObjectId> { self.state.get_player(who).library_order.clone() }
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
    /// Nothing on the table is what a state-based action would change, and
    /// nothing else is amiss (`invariants::check_settled`).
    fn settled(&self) {
        let wrong = check_settled(&self.state, &self.reg);
        assert!(wrong.is_empty(), "{wrong:?}\n{}", self.log());
    }
    /// The question which of two legends to keep: whom it is asked, and of which.
    fn legends_asked(&self) -> Option<(PlayerId, Vec<ObjectId>)> {
        let Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTarget {
            options, optional: false, effect: PendingEffect::LegendRuleKeep { .. }, .. }, .. }) = &self.state.awaiting_action
        else { return None };
        let mut of: Vec<ObjectId> = options.iter().map(|t| match t { Target::Object(id) => *id, other => panic!("{other:?}") }).collect();
        of.sort();
        Some((*player, of))
    }
    fn log(&self) -> String {
        self.state.game_log.iter().rev().take(40).rev().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}

fn obj(id: ObjectId) -> Target { Target::Object(id) }
fn other(p: PlayerId) -> PlayerId { if p == P0 { P1 } else { P0 } }
fn at(p: PlayerId) -> usize { usize::from(p.0) }
fn player(e: &mut Every) -> PlayerId { e.one(&[P0, P1]) }

// ------------------------------------- 704.3, 104.1: a lost game asks nothing

/// CR 704.3: the game "performs all applicable state-based actions
/// simultaneously as a single event", the loss of a player at 0 life
/// (704.5a) and the going of a planeswalker with no loyalty (704.5i) among
/// them, and 104.1: "A game ends immediately when a player wins", which
/// 104.2a says is as their opponent has left it. So nothing of a check waits
/// for a state trigger, which only "go onto the stack at the next available
/// opportunity" (603.8): not the game's end, and not Garruk.
///
/// One combat takes the defending player to 0 life or leaves them 1, deals
/// Garruk Relentless none to three damage, and kills an Olivia Voldaren
/// whose player had taken the other's Grimgrin, Corpse-Born with her. As she
/// is gone he is his owner's again (611.2b), who may have another by then
/// and is to choose between them (704.5j): in a game that is not over.
#[test]
fn every_check_in_which_a_player_loses_ends_the_game_and_asks_nothing() {
    every("a combat of either player's attack that leaves the other at 0 or 1 life, deals their Garruk Relentless none to \
           three damage, and in which an Olivia Voldaren of either player's, who has taken the other's Grimgrin, dies or \
           lives, the owner having another Grimgrin or not, and each answer to which of them to keep", |e| {
        let active = player(e);
        let defender = other(active);
        let thief = e.one(&[active, defender]);
        let owner = other(thief);
        let life = e.number(0..=1);
        let dealt = e.number(0..=3);
        let (another, dies) = (e.yes(), e.yes());

        let mut g = Game::new(Step::PrecombatMain, active);
        g.state.get_player_mut(defender).life = life + 2;
        let olivia = g.put("Olivia Voldaren", thief);
        let taken = g.put("Grimgrin, Corpse-Born", owner);
        let garruk = g.put("Garruk Relentless", defender);
        let bears = g.put("Grizzly Bears", active);
        let cathar = (dealt > 0).then(|| g.grown("Selfless Cathar", active, u32::try_from(dealt).unwrap() - 1));
        // Whom she fights, she with a counter a 4/4.
        let foe = if thief == active { g.grown("Abbey Griffin", defender, if dies { 2 } else { 0 }) }
            else { g.put(if dies { "Kindercatch" } else { "Grizzly Bears" }, active) };
        g.start();
        g.rich(thief);
        for ability in 0..2 {
            g.activate(thief, olivia, ability, &[obj(taken)]);
            g.resolve_top();
        }
        assert_eq!((g.pt(olivia), g.controller(taken)), ((4, 4), thief), "{}", g.log());
        let second = another.then(|| g.put("Grimgrin, Corpse-Born", owner));
        g.attack_with(&if thief == active { vec![bears, olivia] } else { vec![bears, foe] },
            &cathar.iter().map(|&c| (c, garruk)).collect::<Vec<_>>());
        g.block(&[if thief == active { (foe, olivia) } else { (olivia, foe) }]);
        g.settled();
        g.advance_to(Step::CombatDamage);

        let left = 3 - dealt;
        assert_eq!((g.life(defender), g.life(active)), (life, 20), "{}", g.log());
        // With the damage dealt, one check has done all this.
        assert_eq!(g.here(olivia), !dies, "{}", g.log());
        assert_eq!(g.here(garruk), left > 0, "Garruk has {left} loyalty\n{}", g.log());
        if life == 0 {
            assert!(!g.asked(), "the game is lost: {:?}\n{}", g.state.awaiting_action, g.log());
            assert_eq!(g.winner(), Some(active));
            assert!(matches!(g.state.events.last(), Some(GameEvent::GameEnded { result: GameResult::Winner(w) }) if *w == active),
                "{:?}", g.state.events.last());
            assert!(g.state.stack.is_empty() && g.here(taken) && second.is_none_or(|s| g.here(s)));
            return;
        }
        assert!(!g.over());
        g.settled();
        if let (Some(second), true) = (second, dies) {
            assert_eq!(g.legends_asked(), Some((owner, vec![taken, second])), "{}", g.log());
            assert!(g.here(taken) && g.here(second) && g.state.stack.is_empty());
            let (kept, not) = if e.yes() { (taken, second) } else { (second, taken) };
            g.choose(owner, obj(kept));
            assert_eq!((g.here(kept), g.zone(not)), (true, Some(Zone::Graveyard)), "{}", g.log());
            g.settled();
        }
        assert!(!g.asked(), "there are no two of one legend: {:?}\n{}", g.state.awaiting_action, g.log());
        if g.here(taken) { assert_eq!(g.controller(taken), if dies { owner } else { thief }); }
        assert_eq!((g.state.step, g.holder()), (Step::CombatDamage, active));
        assert_eq!((g.state.stack.len(), g.triggers_of(garruk)), if left <= 2 { (1, 1) } else { (0, 0) }, "{}", g.log());
        g.resolve_all();
        assert_eq!(g.state.get_object(garruk).unwrap().is_transformed, left == 1 || left == 2, "{}", g.log());
    });
}

/// The same check with the loss and the two legends in it, which no play of
/// the pool brings together: the choice of 704.5j would be part of the single
/// event that ends the game, and there is nobody to make it for. The boards
/// are made by hand. A player who has lost already, in a game nobody has
/// ended, is what a game saved at such a question comes back with: the one
/// left in it has won by then (104.2a: "This happens immediately"), at 0 life
/// or not.
#[test]
fn every_check_that_leaves_one_player_or_none_asks_about_no_legends() {
    every("a check that finds each player with life left, at 0 life, or out of the game already, each with one or two Grimgrins, \
           in either player's turn, and each answer to which to keep", |e| {
        let active = player(e);
        let mut g = Game::new(Step::PrecombatMain, active);
        let (mut out, mut lost) = ([false; 2], [false; 2]);
        let mut legends: [Vec<ObjectId>; 2] = [vec![], vec![]];
        for p in [P0, P1] {
            let how = e.of(3);
            (out[at(p)], lost[at(p)]) = (how == 2, how > 0);
            if how > 0 { g.state.get_player_mut(p).life = 0; }
            if how == 2 {
                g.state.get_player_mut(p).lost = true;
                g.state.get_player_mut(p).loss_reason = Some(LossReason::LifeReachedZero);
            }
            for _ in 0..e.number(1..=2) { legends[at(p)].push(g.put("Grimgrin, Corpse-Born", p)); }
        }
        let mut wanted = g.table();
        g.start();
        if out[0] || out[1] { lost = out; }
        if lost[0] || lost[1] {
            assert_eq!(g.state.result, Some(if lost == [true, true] { GameResult::Draw } else { GameResult::Winner(if lost[0] { P1 } else { P0 }) }));
            assert!(!g.asked(), "{:?}", g.state.awaiting_action);
            same(g.table(), wanted, &g.log());
            return;
        }
        for p in [active, other(active)] {
            if legends[at(p)].len() < 2 { continue; }
            assert_eq!(g.legends_asked(), Some((p, legends[at(p)].clone())));
            let kept = e.of(2);
            g.choose(p, obj(legends[at(p)][kept]));
            wanted.dies(legends[at(p)][1 - kept], p);
        }
        assert!(!g.asked() && !g.over());
        same(g.table(), wanted, &g.log());
        g.settled();
    });
}

/// A game may be saved at the question which legend to keep, and one saved
/// by the engine as it was may have been asked after a check that had stopped
/// for the state trigger of a Garruk Relentless (603.8): that waits in the
/// save, he being there still with loyalty or without. The legend not kept
/// goes, with a Garruk without loyalty (704.5i), and his ability is put on
/// the stack once.
///
/// That engine asked it in a game somebody had lost too. Such a game is over
/// (104.1) and is so as it is read back: `mtg-runner --resume` lets the save in
/// (`invariants::check_core`). Whoever has won is asked nothing in it: asked,
/// they could concede, and the game was drawn.
#[test]
fn every_game_saved_at_the_question_which_legend_to_keep_goes_on_from_the_answer_or_is_over() {
    every("a game of either player's turn read back from a save made at each question which of two Grimgrins a player keeps, \
           one player having two or both, with a Garruk Relentless of either player's with none to three loyalty \
           counters; saved before anything else of the check, or by the engine that had noted his trigger in the check before and \
           asked all the same with neither, either or both of the players having lost; and each answer where nobody has", |e| {
        let active = player(e);
        let (owner, walkers) = (player(e), player(e));
        let left = u32::try_from(e.number(0..=3)).unwrap();
        let both = e.yes();
        let mut g = Game::new(Step::PrecombatMain, active);
        let pairs: Vec<(PlayerId, Vec<ObjectId>)> = [active, other(active)].into_iter().filter(|&p| both || p == owner)
            .map(|p| (p, (0..2).map(|_| g.put("Grimgrin, Corpse-Born", p)).collect())).collect();
        let garruk = g.put("Garruk Relentless", walkers);
        set_loyalty(&mut g.state, garruk, left);
        g.start();
        assert_eq!(g.legends_asked(), Some(pairs[0].clone()), "{}", g.log());

        let mut lost = [false; 2];
        if e.yes() {
            for p in [P0, P1] {
                lost[at(p)] = e.yes();
                if !lost[at(p)] { continue; }
                let them = g.state.get_player_mut(p);
                (them.life, them.lost, them.loss_reason) = (0, true, Some(LossReason::LifeReachedZero));
            }
            if left <= 2 {
                let object = g.state.get_object_mut(garruk).unwrap();
                object.state_trigger_on_stack = true;
                let source = TriggerSource::new(garruk, object.card_id, walkers, "two or fewer loyalty counters");
                let waiting = if walkers == active { &mut g.state.pending_trigger_pushes_ap } else { &mut g.state.pending_trigger_pushes_nap };
                waiting.push(PendingTrigger::new(source, TriggerEvent::StateTriggered));
            }
        }
        let before = g.table();
        let mut wanted = before.clone();

        if lost[0] || lost[1] {
            g.saved();
            assert_eq!(check_core(&g.state, &g.reg), Vec::<String>::new());
            engine::resume_game_loop(&mut g.state, &g.reg, |_, p, legal| panic!("p{} is asked {:?} in a game that is lost", p.0, legal.actions));
            assert_eq!(g.state.result, Some(if lost == [true, true] { GameResult::Draw } else { GameResult::Winner(if lost[0] { P1 } else { P0 }) }));
            assert!(matches!(g.state.events.last(), Some(GameEvent::GameEnded { .. })), "{:?}", g.state.events.last());
            same(g.table(), wanted, &g.log());
            return;
        }
        for (who, two) in pairs {
            // The second question's save holds the answer to the first.
            g.saved();
            assert_eq!(check_core(&g.state, &g.reg), Vec::<String>::new());
            assert_eq!(g.legends_asked(), Some((who, two.clone())), "{}", g.log());
            same(g.table(), before.clone(), "nothing goes before the last answer");
            let kept = e.of(2);
            g.choose(who, obj(two[kept]));
            wanted.dies(two[1 - kept], who);
        }
        if left == 0 { wanted.dies(garruk, walkers); }
        assert!(!g.asked() && !g.over(), "{:?}\n{}", g.state.awaiting_action, g.log());
        same(g.table(), wanted, &g.log());
        assert_eq!((g.state.stack.len(), g.triggers_of(garruk)), if left <= 2 { (1, 1) } else { (0, 0) }, "{}", g.log());
        assert_eq!(g.holder(), active);
        g.settled();
        g.resolve_all();
        assert_eq!(g.state.get_object(garruk).unwrap().is_transformed, left == 1 || left == 2, "{}", g.log());
        g.settled();
    });
}

// ----------------------------- 514.3a, 704.5j: a legend question at cleanup

/// CR 514.3a: in the cleanup step, after "until end of turn" effects have
/// ended (514.2), "the game checks to see if any state-based actions would be
/// performed and/or any triggered abilities are waiting to be put onto the
/// stack [...]. If so, those state-based actions are performed, then those
/// triggered abilities are put on the stack, then the active player gets
/// priority. [...] Once the stack is empty and all players pass in
/// succession, another cleanup step begins." The state-based action may be
/// one that asks (704.5j), and of the player whose turn it is not.
///
/// The first player's Fiend Hunter has exiled a legend of the second's, who
/// then gets another. The first takes that one with Traitorous Blood, and the
/// Hunter is shot: the exiled one is back, and in the cleanup step the other.
#[test]
fn every_legend_home_in_the_cleanup_step_is_chosen_between_in_that_step() {
    every("a legendary creature that a Traitorous Blood of either player's may be aimed at (Grimgrin, Olivia, or Mikaeus) taken \
           for a turn in which another of its name comes back to its owner, a Fiend Hunter having been destroyed by either \
           player's Lightning Bolt, or in which there is no other; the turn's player holding seven or eight cards as it ends; \
           a Falkenrath Noble of either player's or none; and each of the two kept", |e| {
        let first = player(e);
        let second = other(first);
        let name = e.one(&["Grimgrin, Corpse-Born", "Olivia Voldaren", "Mikaeus, the Lunarch"]);
        let bolter = e.one(&[None, Some(first), Some(second)]);
        let hand = e.one(&[7, 8]);
        let nobles = e.one(&[None, Some(first), Some(second)]);

        let mut g = Game::new(Step::PrecombatMain, first);
        // A Mikaeus back from exile has no counter.
        if name.starts_with("Mikaeus") { g.put("Glorious Anthem", second); }
        for p in [P0, P1] { g.library("Forest", p, 3); }
        for _ in 0..hand { g.hand("Forest", first); }
        let exiled = bolter.map(|_| g.put(name, second));
        g.start();
        let hunter = exiled.map(|it| {
            let hunter = g.hand("Fiend Hunter", first);
            g.cast_for(first, hunter, &[], 0);
            while g.zone(it) != Some(Zone::Exile) {
                if g.asked() { g.choose(first, obj(it)); } else { g.resolve_top(); }
            }
            hunter
        });
        let taken = g.put(name, second);
        if name.starts_with("Mikaeus") { g.state.add_counters(taken, CounterType::PlusOnePlusOne, 2); }
        let blood = g.hand("Traitorous Blood", first);
        g.cast_for(first, blood, &[obj(taken)], 0);
        g.resolve_top();
        if let (Some(bolter), Some(hunter)) = (bolter, hunter) {
            let bolt = g.hand("Lightning Bolt", bolter);
            g.cast_for(bolter, bolt, &[obj(hunter)], 0);
            g.resolve_all();
            assert_eq!(g.zone(hunter), Some(Zone::Graveyard));
        }
        let noble = nobles.map(|p| g.put("Falkenrath Noble", p));
        assert_eq!((g.controller(taken), exiled.map(|it| g.controller(it))), (first, exiled.map(|_| second)), "{}", g.log());

        let turn = g.state.turn_number;
        while g.state.step != Step::Cleanup && g.state.turn_number == turn { g.idle(); }
        if hand == 8 {
            assert!(matches!(g.state.awaiting_action, Some(AwaitingAction::DiscardToHandSize { player, discard_count: 1 }) if player == first),
                "{:?}", g.state.awaiting_action);
            assert_eq!((g.state.turn_number, g.controller(taken)), (turn, first), "no effect has ended yet (514.1)");
            let card = g.state.objects_in_zone(Zone::Hand, first)[0].id;
            g.act(first, &Action::DiscardCards { cards: vec![card] });
        }
        assert_eq!(g.controller(taken), second, "{}", g.log());
        if let Some(back) = exiled {
            assert_eq!((g.state.turn_number, g.state.step), (turn, Step::Cleanup));
            assert_eq!(g.legends_asked(), Some((second, vec![back, taken])), "{}", g.log());
            let mut wanted = g.table();
            assert!(g.here(back) && g.here(taken) && g.state.stack.is_empty());
            let (kept, not) = if e.yes() { (back, taken) } else { (taken, back) };
            g.choose(second, obj(kept));
            g.stacked(&Target::Player(first));
            wanted.dies(not, second);
            same(g.table(), wanted.clone(), &g.log());
            assert_eq!((g.state.turn_number, g.state.step, g.holder()), (turn, Step::Cleanup, first), "{}", g.log());
            assert_eq!(g.state.stack.len(), usize::from(noble.is_some()), "{}", g.log());
            if let (Some(noble), Some(p)) = (noble, nobles) {
                assert_eq!(g.triggers_of(noble), 1);
                g.resolve_top();
                wanted.life[at(first)] -= 1;
                wanted.life[at(p)] += 1;
                same(g.table(), wanted.clone(), &g.log());
                assert_eq!((g.state.turn_number, g.state.step, g.holder()), (turn, Step::Cleanup, first));
            }
            g.pass();
            assert_eq!((g.state.turn_number, g.state.step, g.holder()), (turn, Step::Cleanup, second));
            g.pass();
            let steps: Vec<Step> = g.state.events.iter().filter_map(|e| match e { GameEvent::StepStarted { step } => Some(*step), _ => None }).collect();
            assert_eq!(steps[..2], [Step::Cleanup, Step::Untap], "another cleanup step begins, and ends with nobody having had priority");
        }
        assert!(!g.asked() && g.state.stack.is_empty(), "{:?}\n{}", g.state.awaiting_action, g.log());
        assert_eq!((g.state.turn_number, g.state.active_player, g.state.step), (turn + 1, second, Step::Upkeep), "{}", g.log());
        g.settled();
    });
}

// ------------------------------- 704.3, 704.5j, 101.4: two pairs of legends

/// The pool's legendary creatures.
const LEGENDS: [&str; 4] = ["Geist of Saint Traft", "Grimgrin, Corpse-Born", "Mikaeus, the Lunarch", "Olivia Voldaren"];

/// Nothing of the check that asks has been done: no ability waits, and no
/// creature has died.
fn nothing_yet(g: &Game, before: &Table) {
    same(g.table(), before.clone(), &g.log());
    let s = &g.state;
    assert!(s.stack.is_empty() && s.pending_triggers.is_empty() && s.pending_trigger_pushes_ap.is_empty()
        && s.pending_trigger_pushes_nap.is_empty() && !s.creature_died_this_turn, "{}", g.log());
}
/// What has died since the last answer went in one state-based check.
fn died_at_once(g: &Game) -> Vec<ObjectId> {
    let deaths: Vec<(usize, ObjectId)> = g.state.events.iter().enumerate()
        .filter_map(|(i, e)| match e { GameEvent::CreatureDied { object, .. } => Some((i, *object)), _ => None }).collect();
    let check = |i: usize| g.state.sba_check_starts.iter().filter(|&&start| start <= i).count();
    assert!(deaths.iter().all(|&(i, _)| check(i) == check(deaths[0].0)), "{:?}, {:?}", g.state.events, g.state.sba_check_starts);
    let mut died: Vec<ObjectId> = deaths.into_iter().map(|(_, id)| id).collect();
    died.sort();
    died
}

/// CR 704.3: the state-based actions of one check are performed
/// "simultaneously as a single event", and 704.5j, which asks a player to
/// choose for each two legends of one name, is one for each name. So a
/// player with two pairs is asked twice before anything goes, and what goes
/// with them is a Mikaeus that has no toughness (704.5f), kept or not.
///
/// The four come back by one ability: "Put all creature cards from all
/// graveyards onto the battlefield under your control." So what dies is its
/// controller's, whoever owns it: an Unruly Mob ("Whenever another creature
/// you control dies") is asked beside a Falkenrath Noble.
#[test]
fn every_two_pairs_of_legends_are_asked_about_before_any_goes_and_go_at_once() {
    every("two cards of each of two of the pool's four legendary creatures, each in either player's graveyard, returned by a \
           Grimoire of the Dead of either player's, with a Glorious Anthem of theirs or none, a Falkenrath Noble and an Unruly \
           Mob of theirs, of the other player's or none, and each answer to each question", |e| {
        let who = player(e);
        let a = e.of(3);
        let names = [LEGENDS[a], LEGENDS[a + 1 + e.of(3 - a)]];
        let anthem = e.yes();
        let nobles = e.one(&[None, Some(P0), Some(P1)]);
        let mut g = Game::new(Step::PrecombatMain, who);
        let cards: Vec<(ObjectId, &str, PlayerId)> = [names[0], names[0], names[1], names[1]].into_iter().map(|name| {
            let owner = player(e);
            (g.graveyard(name, owner), name, owner)
        }).collect();
        if anthem { g.put("Glorious Anthem", who); }
        let watchers = nobles.map(|p| [g.put("Falkenrath Noble", p), g.put("Unruly Mob", p)]);
        let book = g.put("Grimoire of the Dead", who);
        g.state.add_counters(book, CounterType::Study, 3);
        g.start();
        g.activate(who, book, 1, &[]);
        g.resolve_top();

        let before = g.table();
        let mut pairs = [vec![cards[0].0, cards[1].0], vec![cards[2].0, cards[3].0]].to_vec();
        let mut gone = Vec::new();
        for _ in 0..2 {
            let (asked, two) = g.legends_asked().unwrap_or_else(|| panic!("{:?}\n{}", g.state.awaiting_action, g.log()));
            assert_eq!(asked, who);
            let i = pairs.iter().position(|p| *p == two).unwrap_or_else(|| panic!("{two:?} of {pairs:?}"));
            pairs.remove(i);
            nothing_yet(&g, &before);
            let kept = e.one(&two);
            gone.extend(two.iter().copied().filter(|&id| id != kept));
            g.choose(who, obj(kept));
        }
        gone.extend(cards.iter().filter(|(id, name, _)| name.starts_with("Mikaeus") && !anthem && !gone.contains(id)).map(|c| c.0).collect::<Vec<_>>());
        gone.sort();
        assert_eq!(died_at_once(&g), gone, "{}", g.log());
        g.stacked(&Target::Player(other(who)));
        let mut wanted = before;
        for &(id, _, owner) in &cards {
            if gone.contains(&id) { wanted.dies(id, owner); }
        }
        same(g.table(), wanted, &g.log());
        let mobs = if nobles == Some(who) { gone.len() } else { 0 };
        assert_eq!(g.state.stack.len(), watchers.map_or(0, |_| gone.len() + mobs), "{}", g.log());
        if let Some([noble, mob]) = watchers { assert_eq!((g.triggers_of(noble), g.triggers_of(mob)), (gone.len(), mobs)); }
        assert_eq!(g.holder(), who);
        g.settled();
    });
}

/// CR 101.4: "If multiple players would make choices and/or take actions at
/// the same time, the active player (the player whose turn it is) makes any
/// choices required, then the next player in turn order [...]. Then the
/// actions happen simultaneously." Of three of one name the player "chooses
/// one of them, and the rest are put into their owners' graveyards" (704.5j).
/// They are put there by hand before anyone has had priority.
#[test]
fn every_two_or_three_legends_of_each_player_are_asked_about_the_active_players_first() {
    every("two or three of one legendary creature under each player, for each two of the pool's four, the same among them, in \
           either player's turn, and each answer to each question", |e| {
        let active = player(e);
        let names = [e.one(&LEGENDS), e.one(&LEGENDS)];
        let many = [2 + e.of(2), 2 + e.of(2)];
        let mut g = Game::new(Step::PrecombatMain, active);
        let of = [P0, P1].map(|p| {
            let name = names[at(p)];
            (0..many[at(p)]).map(|_| g.grown(name, p, u32::from(name.starts_with("Mikaeus")))).collect::<Vec<_>>()
        });
        g.start();
        let before = g.table();
        let mut wanted = before.clone();
        let mut gone = Vec::new();
        for p in [active, other(active)] {
            assert_eq!(g.legends_asked(), Some((p, of[at(p)].clone())), "{}", g.log());
            nothing_yet(&g, &before);
            let kept = e.one(&of[at(p)]);
            g.choose(p, obj(kept));
            for &not in of[at(p)].iter().filter(|&&id| id != kept) {
                wanted.dies(not, p);
                gone.push(not);
            }
        }
        gone.sort();
        assert_eq!(died_at_once(&g), gone, "{}", g.log());
        same(g.table(), wanted, &g.log());
        assert_eq!((g.asked(), g.state.stack.len(), g.state.priority_player), (false, 0, Some(active)));
        g.settled();
    });
}

// ----------------------------------------- 704.5j: each legend beside itself

fn data(name: &str) -> mtg_engine::cards::CardData {
    CARDS.with(|reg| reg.card_data(reg.get_id_by_name(name).unwrap()).unwrap())
}

/// CR 704.5j, of every legendary permanent of the pool: "If two or more
/// legendary permanents with the same name are controlled by the same
/// player, that player chooses one of them, and the rest are put into their
/// owners' graveyards." The name is that of the face that is up (712.6c-d),
/// so a Garruk, the Veil-Cursed and a Garruk Relentless are no pair. What
/// goes has died if it is a creature (700.4), which "whenever a creature
/// dies" and morbid ask, and has not if it is an artifact or a planeswalker.
/// A planeswalker cast enters with its printed loyalty (306.5b), or it would
/// go at the first check (704.5i).
#[test]
fn every_legend_cast_beside_another_of_its_name_is_chosen_between_and_only_a_creature_dies() {
    let mut legends: Vec<String> = CARDS.with(|reg| reg.all_names().iter().map(|n| (*n).to_string()).collect());
    legends.retain(|n| data(n).supertypes.contains(&Supertype::Legendary));
    legends.sort();
    assert_eq!(legends, ["Garruk Relentless", "Geist of Saint Traft", "Grimgrin, Corpse-Born", "Grimoire of the Dead",
        "Liliana of the Veil", "Mikaeus, the Lunarch", "Olivia Voldaren"], "every legendary permanent of the pool");
    every("each legendary permanent of the pool cast by either player for exactly its cost, with an X of 1 to 3 for Mikaeus, \
           beside another card of it, of either player's, put there by hand, cast for the same the turn before, or for Garruk \
           put there with his back face up; with a legend of another name beside it or none, a Falkenrath Noble and a \
           Lumberknot of either player's or none, and each of the two kept where one must be", |e| {
        let name = e.one(&legends);
        let (garruk, mikaeus) = (name.starts_with("Garruk"), name.starts_with("Mikaeus"));
        let x = if mikaeus { e.number(1..=3) } else { 0 };
        let who = player(e);
        let whose = player(e);
        let how = e.one(if garruk { &["by hand", "cast", "back"][..] } else { &["by hand", "cast"] });
        let beside = e.yes();
        let watch = e.one(&[None, Some(P0), Some(P1)]);

        let mut g = Game::new(Step::PrecombatMain, if how == "cast" { whose } else { who });
        for p in [P0, P1] {
            g.library("Grizzly Bears", p, 4);
            g.library("Forest", p, 1);
        }
        if beside { g.put(if name == "Olivia Voldaren" { "Grimgrin, Corpse-Born" } else { "Olivia Voldaren" }, who); }
        let watchers = watch.map(|p| [g.put("Falkenrath Noble", p), g.put("Lumberknot", p)]);
        let ux = u32::try_from(x).unwrap();
        let one = if how == "cast" { g.hand(&name, whose) } else { g.put(&name, whose) };
        if how == "by hand" && mikaeus { g.state.add_counters(one, CounterType::PlusOnePlusOne, 2); }
        if how == "back" {
            apply_transform(&mut g.state, one, &g.reg.clone());
            set_loyalty(&mut g.state, one, 2);
        }
        g.start();
        if how == "cast" {
            g.cast_for(whose, one, &[], ux);
            g.resolve_top();
            assert!(g.here(one) && !g.asked(), "{}", g.log());
            g.on_to(who, Step::PrecombatMain);
        }
        let two = g.hand(&name, who);
        let vigil = g.hand("Caravan Vigil", who);
        let mut wanted = g.table();
        g.cast_for(who, two, &[], ux);
        g.resolve_top();

        // It is there as it is printed.
        let printed = data(&name);
        let creature = printed.card_types.contains(&CardType::Creature);
        let counters = match name.as_str() {
            "Garruk Relentless" | "Liliana of the Veil" => vec![("Loyalty".to_string(), 3)],
            "Mikaeus, the Lunarch" => vec![("PlusOnePlusOne".to_string(), ux)],
            _ => vec![],
        };
        wanted.hands[at(who)].retain(|&id| id != two);
        wanted.battlefield.insert(two, Thing {
            name: name.clone(), controller: who, damage: 0, counters, on: None, on_player: None,
            pt: creature.then(|| (printed.power.unwrap() + x, printed.toughness.unwrap() + x)),
            tapped: name == "Grimgrin, Corpse-Born",
        });
        same(g.table(), wanted.clone(), &g.log());
        assert!(g.state.stack.is_empty());
        let pair = whose == who && how != "back";
        assert_eq!(g.legends_asked(), pair.then(|| (who, if one < two { vec![one, two] } else { vec![two, one] })), "{name}\n{}", g.log());
        if pair {
            let (kept, not) = if e.yes() { (one, two) } else { (two, one) };
            g.choose(who, obj(kept));
            wanted.dies(not, who);
        }
        let died = pair && creature;
        assert_eq!(g.state.creature_died_this_turn, died, "{name}");
        if let (Some(p), Some([noble, knot])) = (watch, watchers) {
            g.stacked(&Target::Player(other(p)));
            assert_eq!((g.state.stack.len(), g.triggers_of(noble), g.triggers_of(knot)), if died { (2, 1, 1) } else { (0, 0, 0) }, "{name}\n{}", g.log());
            g.resolve_all();
            if died {
                wanted.life[at(other(p))] -= 1;
                wanted.life[at(p)] += 1;
                wanted.on(knot).counters = vec![("PlusOnePlusOne".to_string(), 1)];
                wanted.on(knot).pt = Some((2, 2));
            }
        }
        assert!(!g.asked() && g.state.stack.is_empty(), "{:?}\n{}", g.state.awaiting_action, g.log());
        same(g.table(), wanted, &g.log());
        g.settled();

        // Morbid: "if a creature died this turn".
        let forest = *g.library_of(who).last().unwrap();
        g.cast_for(who, vigil, &[], 0);
        g.resolve_top();
        g.choose(who, obj(forest));
        if died { g.say(who, true); }
        assert!(!g.asked(), "{:?}", g.state.awaiting_action);
        assert_eq!(g.zone(forest), Some(if died { Zone::Battlefield } else { Zone::Hand }), "{name}\n{}", g.log());
    });
}

/// CR 712.6d: "While a nonmodal double-faced permanent has its back face up,
/// it has only the characteristics of its back face", its name among them.
/// So a player may have one Garruk with each face up, until the one with the
/// front up has two loyalty counters: when his state-triggered ability
/// (603.8) has resolved, the two are both Garruk, the Veil-Cursed, and the
/// one that is not kept is in the graveyard Garruk Relentless (712.6a).
#[test]
fn every_garruk_that_turns_beside_a_turned_one_is_chosen_between_as_he_has() {
    every("a Garruk Relentless with each face up under either player, the turned one with one to four loyalty counters, the \
           other by hand or cast that turn, either there first, dealt 1 damage by either player's Geistflame, and each of \
           the two kept", |e| {
        let who = player(e);
        let shooter = player(e);
        let loyalty = u32::try_from(e.number(1..=4)).unwrap();
        let comes = e.one(&["first", "second", "cast"]);
        let mut g = Game::new(Step::PrecombatMain, who);
        let before = (comes == "first").then(|| g.put("Garruk Relentless", who));
        let back = g.put("Garruk Relentless", who);
        apply_transform(&mut g.state, back, &g.reg.clone());
        set_loyalty(&mut g.state, back, loyalty);
        let cast = comes == "cast";
        let front = before.unwrap_or_else(|| if cast { g.hand("Garruk Relentless", who) } else { g.put("Garruk Relentless", who) });
        g.start();
        if cast {
            g.cast_for(who, front, &[], 0);
            g.resolve_top();
        }
        assert_eq!((g.asked(), g.name(front).as_str(), g.name(back).as_str()), (false, "Garruk Relentless", "Garruk, the Veil-Cursed"));
        let flame = g.hand("Geistflame", shooter);
        g.cast_for(shooter, flame, &[obj(front)], 0);
        let mut wanted = g.table();
        g.resolve_top();
        wanted.graveyards[at(shooter)].push(flame);
        wanted.on(front).counters = vec![("Loyalty".to_string(), 2)];
        assert!(!g.asked(), "{:?}", g.state.awaiting_action);
        same(g.table(), wanted.clone(), &g.log());
        assert_eq!((g.state.stack.len(), g.triggers_of(front)), (1, 1), "{}", g.log());
        g.resolve_top();
        wanted.on(front).name = "Garruk, the Veil-Cursed".into();
        same(g.table(), wanted.clone(), &g.log());
        let both = if front < back { vec![front, back] } else { vec![back, front] };
        assert_eq!(g.legends_asked(), Some((who, both)), "{}", g.log());
        let (kept, not) = if e.yes() { (front, back) } else { (back, front) };
        g.choose(who, obj(kept));
        wanted.dies(not, who);
        assert!(!g.asked() && g.state.stack.is_empty() && !g.state.creature_died_this_turn);
        same(g.table(), wanted, &g.log());
        assert_eq!((g.name(not).as_str(), g.state.get_object(not).unwrap().is_transformed), ("Garruk Relentless", false));
        g.settled();
    });
}

// ------------------- 616.1, 704.5j: a legend that waits for what it enters as

/// Whether `id` is offered "{U}{B}, {T}: Destroy target creature with the same
/// name as this creature." of Evil Twin's copy effect, and nothing else, in a
/// copy of the game in which its controller has the mana and has had it since
/// the turn began.
fn has_the_twins_ability(g: &Game, id: ObjectId) -> bool {
    let mut g = g.clone();
    let who = g.controller(id);
    g.state.get_object_mut(id).unwrap().summoning_sick = false;
    g.rich(who);
    g.give_priority(who);
    let twin = g.reg.get_id_by_name("Evil Twin").unwrap();
    let all = g.activations_of(id);
    assert!(all.iter().all(|a| matches!(a, Action::ActivateAbility { source_card_id: Some(c), .. } if *c == twin)), "{all:?}");
    !all.is_empty()
}

/// CR 616.1c: "If any of the replacement and/or prevention effects would
/// cause an object to become a copy of another object as it enters the
/// battlefield, one of them must be chosen", and 616.1: "the
/// affected object's controller [...] chooses one to apply". An Essence of
/// the Wild and an Evil Twin that is a copy of it both say what the creature
/// enters as, and differ. The choice is made before it enters (614.12a), so
/// a legendary creature that waits for it is nowhere on the battlefield, and
/// what it then is, is what it copies (707.2): no legend, untapped, with no
/// counters.
#[test]
fn every_legend_that_waits_for_what_it_enters_as_is_no_legend_and_two_stay() {
    every("each legendary creature of the pool, Mikaeus with an X of 0 and of 2, cast by either player and then another of it, \
           with an Essence of the Wild and an Evil Twin that is a copy of it, or with the Essence alone, and each answer to \
           what each of the two enters as", |e| {
        let who = player(e);
        let (name, x) = e.one(&[(LEGENDS[0], 0), (LEGENDS[1], 0), (LEGENDS[2], 0), (LEGENDS[2], 2), (LEGENDS[3], 0)]);
        let twin = e.yes();
        let mut g = Game::new(Step::PrecombatMain, who);
        let essence = g.put("Essence of the Wild", if twin { other(who) } else { who });
        g.start();
        let twin = twin.then(|| {
            // His Essence copied, and then taken for the turn.
            let twin = g.hand("Evil Twin", who);
            g.cast_for(who, twin, &[], 0);
            g.resolve_top();
            g.choose(who, obj(essence));
            let blood = g.hand("Traitorous Blood", who);
            g.cast_for(who, blood, &[obj(essence)], 0);
            g.resolve_top();
            assert_eq!((g.controller(essence), g.name(twin).as_str()), (who, "Essence of the Wild"), "{}", g.log());
            twin
        });
        for _ in 0..2 {
            let card = g.hand(name, who);
            let mut wanted = g.table();
            wanted.hands[at(who)].retain(|&id| id != card);
            g.cast_for(who, card, &[], x);
            g.resolve_top();
            let mut like = essence;
            if let Some(twin) = twin {
                let (asked, ResolutionChoiceKind::ChooseTarget { mut options, optional, effect: PendingEffect::EnterAsCopy { object }, .. }) = g.prompt()
                    else { panic!("{:?}", g.prompt()) };
                options.sort();
                let mut both = vec![obj(essence), obj(twin)];
                both.sort();
                assert_eq!((asked, options, optional, object), (who, both, false, card));
                same(g.table(), wanted.clone(), "it has not entered yet");
                assert!(!g.here(card));
                if e.yes() { like = twin; }
                g.choose(who, obj(like));
            }
            assert!(!g.asked() && g.state.stack.is_empty(), "{name}: {:?}\n{}", g.state.awaiting_action, g.log());
            wanted.battlefield.insert(card, Thing {
                name: "Essence of the Wild".into(), controller: who, pt: Some((6, 6)), damage: 0, tapped: false, counters: vec![], on: None, on_player: None });
            same(g.table(), wanted, &g.log());
            let o = g.state.get_object(card).unwrap();
            assert!(!o.is_legendary && !g.state.is_legendary(card, &g.reg), "{name}");
            assert_eq!((g.state.colors_of(card, &g.reg), g.state.subtypes_of(card, &g.reg)), (vec![Color::Green], vec!["Avatar".to_string()]));
            assert!(![Keyword::Hexproof, Keyword::Flying].iter().any(|&k| g.has(card, k)), "{name}");
            assert_eq!(has_the_twins_ability(&g, card), like != essence, "{name}\n{}", g.log());
            g.settled();
        }
    });
}

// ---------------- 704.3, 704.5g-h, 702.12b: what is destroyed, check by check

/// What the rules keep of a creature on the battlefield for its destruction.
#[derive(Clone, Debug)]
struct Body {
    id: ObjectId,
    owner: PlayerId,
    toughness: i32,
    /// Marked on it this turn (120.6).
    damage: i32,
    /// "It's been dealt damage by a source with deathtouch since the last
    /// time state-based actions were checked" (704.5h).
    touched: bool,
    what: What,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum What {
    Human,
    /// Angelic Overseer: "As long as you control a Human, this creature has hexproof and indestructible."
    Overseer,
    /// Manor Gargoyle: "This creature has indestructible as long as it has defender", which it has or not.
    Gargoyle(bool),
    Other,
}

/// The creatures there, and what the state-based actions make of them.
#[derive(Clone, Debug)]
struct Bodies(Vec<Body>);

impl Bodies {
    fn of(&mut self, id: ObjectId) -> Option<&mut Body> { self.0.iter_mut().find(|b| b.id == id) }
    fn there(&self, id: ObjectId) -> bool { self.0.iter().any(|b| b.id == id) }
    fn dealt(&mut self, id: ObjectId, damage: i32, deathtouch: bool) {
        let b = self.of(id).expect("there to be dealt damage");
        b.damage += damage;
        b.touched |= deathtouch;
    }
    fn indestructible(&self, b: &Body) -> bool {
        match b.what {
            What::Overseer => self.0.iter().any(|h| h.what == What::Human && h.owner == b.owner),
            What::Gargoyle(defender) => defender,
            _ => false,
        }
    }
    /// The checks of CR 704.3, each what it destroys, all at once: what has
    /// lethal damage marked (704.5g) or was touched since the check before
    /// (704.5h), and is not indestructible as the check begins (702.12b).
    fn checked(&mut self) -> Vec<Vec<ObjectId>> {
        let mut checks = Vec::new();
        loop {
            let mut going: Vec<ObjectId> = self.0.iter()
                .filter(|b| !self.indestructible(b) && (b.damage >= b.toughness || b.touched)).map(|b| b.id).collect();
            for b in &mut self.0 { b.touched = false; }
            if going.is_empty() { return checks; }
            self.0.retain(|b| !going.contains(&b.id));
            going.sort();
            checks.push(going);
        }
    }
}

/// What has died since the last thing a player did, by the check it went in.
fn deaths_by_check(g: &Game) -> Vec<Vec<ObjectId>> {
    let mut checks: BTreeMap<usize, Vec<ObjectId>> = BTreeMap::new();
    for (i, event) in g.state.events.iter().enumerate() {
        if let GameEvent::CreatureDied { object, .. } = event {
            checks.entry(g.state.sba_check_starts.iter().filter(|&&start| start <= i).count()).or_default().push(*object);
        }
    }
    checks.into_values().map(|mut c| { c.sort(); c }).collect()
}

/// Every creature is there exactly if `bodies` has it, with the damage it has there.
fn as_reckoned(g: &Game, bodies: &Bodies, all: &[ObjectId], why: &str) {
    for &id in all {
        assert_eq!(g.here(id), bodies.there(id), "{} {why}\n{}", g.name(id), g.log());
    }
    for b in &bodies.0 {
        assert_eq!(i32::try_from(g.state.get_object(b.id).unwrap().damage_marked), Ok(b.damage), "{} {why}\n{}", g.name(b.id), g.log());
    }
}

/// What attacks: Typhoid Rats, or a Grizzly Bears with so many counters.
const AT: [Option<u32>; 4] = [None, Some(0), Some(1), Some(2)];
/// An attacker of these, and what it deals.
fn attacker_of(g: &mut Game, who: PlayerId, kind: Option<u32>) -> (Body, i32, bool) {
    let (id, size, power) = match kind {
        None => (g.put("Typhoid Rats", who), 1, 1),
        Some(n) => (g.grown("Grizzly Bears", who, n), 2 + n.cast_signed(), 2 + n.cast_signed()),
    };
    (Body { id, owner: who, toughness: size, damage: 0, touched: false, what: What::Other }, power, kind.is_none())
}

/// CR 704.3: each check performs "all applicable state-based actions
/// simultaneously as a single event", and is repeated. A permanent with
/// indestructible "can't be destroyed" and ignores lethal damage (702.12b),
/// so Angelic Overseer is asked about as the check begins, while the Humans
/// that go in it are there: with them gone she goes at the next, for lethal
/// damage marked on her, which stays (120.6), and not for damage dealt by a
/// source with deathtouch, which was dealt before the check just made
/// (704.5h).
#[test]
fn every_blocker_goes_at_the_check_it_is_destructible_in_and_the_overseer_after_her_last_human() {
    every("an attack of either player's with a Typhoid Rats or a Grizzly Bears with none, one or two +1/+1 counters into each \
           blocker: an Angelic Overseer with none, one or two Village Bell-Ringers, made before, between or after them, or a \
           Manor Gargoyle", |e| {
        let active = player(e);
        let who = other(active);
        let humans = e.one(&[None, Some(0), Some(1), Some(2)]);
        let mut g = Game::new(Step::PrecombatMain, active);
        let mut blockers = Vec::new();
        let body = |id, toughness, what| Body { id, owner: who, toughness, damage: 0, touched: false, what };
        if let Some(humans) = humans {
            let before = e.of(humans + 1);
            for n in 0..=humans {
                blockers.push(if n == before { body(g.put("Angelic Overseer", who), 3, What::Overseer) }
                    else { body(g.put("Village Bell-Ringer", who), 4, What::Human) });
            }
        } else {
            blockers.push(body(g.put("Manor Gargoyle", who), 4, What::Gargoyle(true)));
        }
        let attackers: Vec<(Body, i32, bool)> = blockers.iter().map(|_| { let kind = e.one(&AT); attacker_of(&mut g, active, kind) }).collect();
        let all: Vec<ObjectId> = blockers.iter().chain(attackers.iter().map(|a| &a.0)).map(|b| b.id).collect();
        g.start();
        g.attack(&attackers.iter().map(|a| a.0.id).collect::<Vec<_>>());
        g.block(&blockers.iter().zip(&attackers).map(|(b, a)| (b.id, a.0.id)).collect::<Vec<_>>());
        g.advance_to(Step::CombatDamage);

        let mut bodies = Bodies(blockers.iter().cloned().chain(attackers.iter().map(|a| a.0.clone())).collect());
        for (b, (a, power, deathtouch)) in blockers.iter().zip(&attackers) {
            bodies.dealt(b.id, *power, *deathtouch);
            bodies.dealt(a.id, match b.what { What::Overseer => 5, What::Human => 1, _ => 4 }, false);
        }
        assert_eq!(deaths_by_check(&g), bodies.checked(), "{}", g.log());
        as_reckoned(&g, &bodies, &all, "after the combat");
        assert!(!g.asked() && g.life(who) == 20);
        g.settled();
    });
}

/// CR 704.3 of Humans that go without being destroyed: for having no toughness
/// (704.5f), or as the legend another was kept over (704.5j). They go in the
/// same event as what is destroyed, so an Overseer with lethal damage marked
/// has indestructible as that check begins (702.12b) and is destroyed in the
/// next, after the last of them: an Unruly Mob ("Whenever another creature you
/// control dies") that went before her does not see her go.
#[test]
fn every_human_that_goes_undestroyed_leaves_the_overseer_to_the_next_check() {
    every("an Angelic Overseer of either player's dealt none to 4 damage as she blocks, or none or 2 to 4 as she attacks; \
           then, in the second main phase, a Curse of Death's Hold put on her player by the one whose turn it is, with one or two \
           Unruly Mobs made before, between or after her, each with a +1/+1 counter or none, or, where it is her player's turn and \
           her one Human is a Mikaeus with one or two +1/+1 counters, another cast with an X of 0 or 1, and each of the two kept", |e| {
        let who = player(e);
        let attacks = e.yes();
        let active = if attacks { who } else { other(who) };
        let damage = if attacks { e.one(&[0, 2, 3, 4]) } else { u32::try_from(e.number(0..=4)).unwrap() };
        let legends = attacks && e.yes();

        let mut g = Game::new(Step::PrecombatMain, active);
        let mobs = if legends { 0 } else { 1 + e.of(2) };
        let place = e.of(mobs + 1);
        let mut overseer = None;
        let mut humans: Vec<(ObjectId, u32)> = Vec::new();
        for n in 0..=mobs {
            if n == place { overseer = Some(g.put("Angelic Overseer", who)); continue; }
            let counters = u32::from(e.yes());
            humans.push((g.grown("Unruly Mob", who, counters), counters));
        }
        let overseer = overseer.unwrap();
        let first = legends.then(|| {
            let counters = 1 + u32::from(e.yes());
            (g.grown("Mikaeus, the Lunarch", who, counters), counters)
        });
        // She flies, and only what does can block her.
        let foe = (damage > 0).then(|| if attacks { g.grown("Abbey Griffin", other(who), damage - 2) } else { g.grown("Selfless Cathar", active, damage - 1) });
        g.start();
        if let Some(foe) = foe {
            let (attacker, blocker) = if attacks { (overseer, foe) } else { (foe, overseer) };
            g.attack(&[attacker]);
            g.block(&[(blocker, attacker)]);
        }
        g.advance_to(Step::PostcombatMain);
        assert_eq!((g.here(overseer), g.state.get_object(overseer).unwrap().damage_marked), (true, damage), "{}", g.log());

        // What goes in the first check, and whether that leaves her no Human
        // and with lethal damage marked: of her 3 toughness, or of 2 under the Curse.
        let (mut checks, she_goes, mut wanted);
        if let Some((one, counters)) = first {
            let x = u32::from(e.yes());
            let two = g.hand("Mikaeus, the Lunarch", who);
            g.cast_for(who, two, &[], x);
            g.resolve_top();
            assert_eq!(g.legends_asked(), Some((who, vec![one, two])), "{}", g.log());
            wanted = g.table();
            assert_eq!(wanted.on(two).pt, Some((x.cast_signed(), x.cast_signed())));
            let (kept, not) = if e.yes() { (one, two) } else { (two, one) };
            g.choose(who, obj(kept));
            checks = vec![if kept == two && x == 0 { vec![one, two] } else { vec![not] }];
            she_goes = checks[0].len() == 2 && damage >= 3;
            assert_eq!(g.state.get_object(one).unwrap().counters.get(&CounterType::PlusOnePlusOne).copied(), (kept == one).then_some(counters));
        } else {
            let curse = g.hand("Curse of Death's Hold", active);
            wanted = g.table();
            g.cast_for(active, curse, &[Target::Player(who)], 0);
            g.resolve_top();
            wanted.hands[at(active)].clear();
            wanted.battlefield.insert(curse, Thing { name: "Curse of Death's Hold".into(), controller: active, pt: None, damage: 0, tapped: false,
                counters: vec![], on: None, on_player: Some(who) });
            for (_, thing) in wanted.battlefield.iter_mut().filter(|(_, t)| t.controller == who) {
                if let Some((p, t)) = &mut thing.pt { *p -= 1; *t -= 1; }
            }
            checks = vec![humans.iter().filter(|h| h.1 == 0).map(|h| h.0).collect::<Vec<_>>()];
            checks.retain(|c| !c.is_empty());
            she_goes = humans.iter().all(|h| h.1 == 0) && damage >= 2;
        }
        if she_goes { checks.push(vec![overseer]); }
        assert_eq!(deaths_by_check(&g), checks, "{}", g.log());
        for &id in checks.iter().flatten() { wanted.dies(id, who); }
        // Each Mob there as the first check began has seen the others of it go.
        g.stacked(&obj(overseer));
        let went = if legends { 0 } else { checks.first().map_or(0, Vec::len) };
        for &(mob, counters) in &humans {
            assert_eq!(g.triggers_of(mob), if counters == 0 { went - 1 } else { went }, "{}", g.log());
        }
        g.resolve_all();
        for &(mob, _) in humans.iter().filter(|h| h.1 > 0) {
            let seen = u32::try_from(went).unwrap();
            wanted.on(mob).counters = vec![("PlusOnePlusOne".to_string(), 1 + seen)];
            wanted.on(mob).pt = Some((1 + seen.cast_signed(), 1 + seen.cast_signed()));
        }
        assert!(!g.asked() && g.state.stack.is_empty());
        same(g.table(), wanted, &g.log());
        g.settled();
    });
}

/// CR 704.5h asks for damage "dealt [...] by a source with deathtouch since
/// the last time state-based actions were checked", 704.5g for the damage
/// marked on the creature, which "remains until the cleanup step" (120.6,
/// 514.2). So what loses indestructible later in the turn is destroyed for
/// the lethal damage it has by then and not for a Rats' bite it lived
/// through, and what is bitten after it has lost it is destroyed for that;
/// in the turn after neither counts.
#[test]
fn every_creature_that_loses_indestructible_is_destroyed_for_what_is_marked_and_not_for_an_old_bite() {
    every("an Angelic Overseer of either player's with one or two Village Bell-Ringers made before, between or after her, or a \
           Manor Gargoyle, having blocked a Typhoid Rats or a Grizzly Bears with none, one or two +1/+1 counters; then, in \
           the second main phase of that turn or the first of the next, nothing, 1 damage by a Geistflame or a fight with \
           another Typhoid Rats, the loss of indestructible (a Victim of Night for each Bell-Ringer, or the Gargoyle's \
           ability), or both in either order, as far as the Overseer may be aimed at", |e| {
        let active = player(e);
        let who = other(active);
        let humans = e.of(3);
        let mut g = Game::new(Step::PrecombatMain, active);
        for p in [P0, P1] { g.library("Forest", p, 2); }
        let mut bodies = Bodies(Vec::new());
        let body = |id, owner, toughness, what| Body { id, owner, toughness, damage: 0, touched: false, what };
        let before = if humans > 0 { e.of(humans + 1) } else { 0 };
        for n in 0..=humans {
            bodies.0.push(if humans == 0 { body(g.put("Manor Gargoyle", who), who, 4, What::Gargoyle(true)) }
                else if n == before { body(g.put("Angelic Overseer", who), who, 3, What::Overseer) }
                else { body(g.put("Village Bell-Ringer", who), who, 4, What::Human) });
        }
        let it = bodies.0.iter().find(|b| b.what != What::Human).unwrap().id;
        let kind = e.one(&AT);
        let (foe, power, deathtouch) = attacker_of(&mut g, active, kind);
        let rats = g.put("Typhoid Rats", active);
        bodies.0.extend([foe.clone(), body(rats, active, 1, What::Other)]);
        let all: Vec<ObjectId> = bodies.0.iter().map(|b| b.id).collect();
        g.start();
        g.attack(&[foe.id]);
        g.block(&[(it, foe.id)]);
        bodies.dealt(it, power, deathtouch);
        bodies.dealt(foe.id, 4, false);
        bodies.checked();
        let same_turn = e.yes();
        if same_turn { g.advance_to(Step::PostcombatMain); } else {
            g.next_turn();
            g.advance_to(Step::PrecombatMain);
            for b in &mut bodies.0 { b.damage = 0; }
        }
        as_reckoned(&g, &bodies, &all, "before the rest");
        assert!(bodies.there(it), "indestructible");

        // Hexproof with a Human beside her, she may be aimed at by her own
        // player alone, whose sorcery is for their own turn.
        let hexproof = humans > 0;
        let turns = if same_turn { active } else { who };
        let plans: &[&[&str]] = if hexproof && same_turn {
            &[&[], &["flame"], &["loss"], &["flame", "loss"], &["loss", "flame"], &["loss", "rats"]]
        } else {
            &[&[], &["flame"], &["rats"], &["loss"], &["flame", "loss"], &["rats", "loss"], &["loss", "flame"], &["loss", "rats"]]
        };
        for &step in e.one(plans) {
            if !bodies.there(it) { return; }
            let lost = !bodies.indestructible(&bodies.0.iter().find(|b| b.id == it).unwrap().clone());
            match step {
                "flame" => {
                    let theirs = g.hand("Geistflame", active);
                    g.give_priority(active);
                    g.rich(active);
                    let aimed = g.casts_of(theirs).iter().any(|a| matches!(a, Action::CastSpell { targets, .. } if targets[..] == [obj(it)]));
                    assert_eq!(aimed, lost || !hexproof, "hexproof");
                    let (caster, flame) = if aimed { (active, theirs) } else { (who, g.hand("Geistflame", who)) };
                    g.give_priority(caster);
                    g.rich(caster);
                    g.cast(caster, flame, &[obj(it)]);
                    g.resolve_top();
                    bodies.dealt(it, 1, false);
                }
                "rats" => {
                    let prey = g.hand("Prey Upon", turns);
                    g.rich(turns);
                    g.cast(turns, prey, &if turns == who { [obj(it), obj(rats)] } else { [obj(rats), obj(it)] });
                    g.resolve_top();
                    bodies.dealt(it, 1, true);
                    bodies.dealt(rats, if hexproof { 5 } else { 4 }, false);
                }
                _ if hexproof => {
                    for human in bodies.0.iter().filter(|b| b.what == What::Human).map(|b| b.id).collect::<Vec<_>>() {
                        let victim = g.hand("Victim of Night", active);
                        g.rich(active);
                        g.cast(active, victim, &[obj(human)]);
                        g.resolve_top();
                        bodies.0.retain(|b| b.id != human);
                    }
                }
                _ => {
                    g.rich(who);
                    g.activate(who, it, 0, &[]);
                    g.resolve_top();
                    bodies.of(it).unwrap().what = What::Gargoyle(false);
                }
            }
            bodies.checked();
            as_reckoned(&g, &bodies, &all, step);
            assert!(!g.asked() && g.state.stack.is_empty());
            g.settled();
        }
    });
}

// ------------- 616.1, 702.16e, 615.1: protection beside another prevention

/// CR 702.16e: "Any damage that would be dealt by sources that have the
/// stated quality to a permanent or player with protection is prevented."
/// 615.1: Moonmist's "Prevent all combat damage that would be dealt this
/// turn by creatures other than Werewolves and Wolves" watches for the same
/// damage, and so does Unbreathing Horde's "If this creature would be dealt
/// damage, prevent that damage and remove a +1/+1 counter from it." Where
/// several apply, the damaged creature's controller "chooses one to apply"
/// (616.1, 616.1e), and then only what "would now be applicable" is left
/// (616.1f): of damage that is prevented there is nothing for the Horde to
/// lose a counter for.
#[test]
fn every_damage_protection_meets_another_effect_on_is_prevented_as_its_controller_orders_them() {
    const SOURCES: [&str; 5] = ["Walking Corpse", "Tormented Pariah", "Darkthicket Wolf", "Kalonian Tusker", "Selfless Cathar"];
    every("a Grizzly Bears, an Elite Inquisitor, a Grave Bramble or an Unbreathing Horde with one to four +1/+1 counters of either \
           player's, dealt damage by a Walking Corpse, a Tormented Pariah with its back face up, a Darkthicket Wolf, a \
           Kalonian Tusker or a Selfless Cathar of the other player's with three +1/+1 counters: blocking it, blocked by it \
           where that is no illegal block and no defender attacks, or in a fight by either player's Prey Upon; under a Spare \
           from Evil of its controller's or none and a Moonmist of either player's or none; and each answer to which effect \
           applies first", |e| {
        let who = player(e);
        let them = other(who);
        let (name, counters) = e.one(&[("Grizzly Bears", 0), ("Elite Inquisitor", 0), ("Grave Bramble", 0),
            ("Unbreathing Horde", 1), ("Unbreathing Horde", 2), ("Unbreathing Horde", 3), ("Unbreathing Horde", 4)]);
        let horde = name == "Unbreathing Horde";
        let source_name = e.one(&SOURCES);
        // What each printed protection names.
        let own = match name {
            "Elite Inquisitor" => matches!(source_name, "Walking Corpse" | "Tormented Pariah"),
            "Grave Bramble" => source_name == "Walking Corpse",
            _ => false,
        };
        let ways: &[&str] = if name == "Grave Bramble" || own { &["blocks", "fights in its player's turn", "fights in theirs"] }
            else { &["blocks", "is blocked", "fights in its player's turn", "fights in theirs"] };
        let way = e.one(ways);
        let combat = !way.starts_with("fights");
        let (spared, moonmist) = (e.yes(), e.one(&[None, Some(who), Some(them)]));

        let active = if matches!(way, "is blocked" | "fights in its player's turn") { who } else { them };
        let mut g = Game::new(Step::PrecombatMain, active);
        let creature = g.grown(name, who, counters);
        let source = g.grown(source_name, them, 3);
        if source_name == "Tormented Pariah" { apply_transform(&mut g.state, source, &g.reg.clone()); }
        g.start();
        if combat {
            let (attacker, blocker) = if way == "blocks" { (source, creature) } else { (creature, source) };
            g.attack(&[attacker]);
            g.block(&[(blocker, attacker)]);
        }
        for (card, p) in [("Spare from Evil", spared.then_some(who)), ("Moonmist", moonmist)] {
            let Some(p) = p else { continue };
            let spell = g.hand(card, p);
            g.cast_for(p, spell, &[], 0);
            g.resolve_top();
        }
        let mut wanted = g.table();
        let (power, _) = g.pt(source);
        let (strikes_back, _) = g.pt(creature);
        let first_strike = combat && name == "Elite Inquisitor";
        let sources_life = g.pt(source).1;
        if combat { g.advance_to(Step::CombatDamage); } else {
            let prey = g.hand("Prey Upon", active);
            g.cast_for(active, prey, &if active == who { [obj(creature), obj(source)] } else { [obj(source), obj(creature)] }, 0);
            g.resolve_top();
            wanted.graveyards[at(active)].push(prey);
        }

        // Every source here is no Human but the Cathar.
        let guard = own || spared && source_name != "Selfless Cathar";
        let mist = moonmist.is_some() && combat && !matches!(source_name, "Tormented Pariah" | "Darkthicket Wolf");
        // The Horde's own effect, which is first unless another is chosen.
        let mut counter_goes = horde;
        if horde && (guard || mist) {
            let (asked, ResolutionChoiceKind::ChooseDamageEffect { effects, options, target, .. }) = g.prompt() else { panic!("{:?}", g.prompt()) };
            assert_eq!((asked, target), (who, DamageTarget::Object(creature)));
            let kinds: Vec<&str> = effects.iter().map(|effect| match effect {
                DamageEffect::PreventAndRemoveCounter { by } if *by == creature => "its own",
                DamageEffect::PreventAll(Prevention::Protection) => "protection",
                DamageEffect::PreventAll(Prevention::ThisTurn(name)) if name == "Moonmist" => "Moonmist",
                other => panic!("{other:?}"),
            }).collect();
            // Protection and Moonmist come to the same (all of it is
            // prevented, and nothing else), and are one answer.
            let apply: Vec<&str> = [("its own", true), ("protection", guard), ("Moonmist", mist)].iter().filter(|a| a.1).map(|a| a.0).collect();
            assert!(kinds.len() == 2 && kinds[0] != kinds[1] && kinds.contains(&"its own") && kinds.iter().all(|k| apply.contains(k)),
                "{kinds:?} of {apply:?}: {source_name}, {way}\n{}", g.log());
            let first = e.of(kinds.len());
            g.answer(who, ResolvedChoice::ChosenIndex(first, options[first].clone()));
            counter_goes = kinds[first] == "its own";
        }
        assert!(!g.asked(), "{name}, {source_name}, {way}: {:?}\n{}", g.state.awaiting_action, g.log());
        if first_strike { g.pass(); g.pass(); } // on to the second damage step
        assert!(!g.asked() && g.state.stack.is_empty());

        if horde {
            let left = counters - u32::from(counter_goes);
            if left == 0 { wanted.dies(creature, who); } else {
                let it = wanted.on(creature);
                it.counters = vec![("PlusOnePlusOne".into(), left)];
                it.pt = Some((left.cast_signed(), left.cast_signed()));
            }
        } else if !(guard || mist) {
            assert!(power >= 4 && g.state.get_object(creature).is_some());
            wanted.dies(creature, who);
        }
        // What it deals: Moonmist stops the combat damage of all four.
        if !(moonmist.is_some() && combat) {
            if strikes_back >= sources_life { wanted.dies(source, them); } else { wanted.on(source).damage = strikes_back.cast_unsigned(); }
        }
        same(g.table(), wanted, &format!("{name}, {source_name}, {way}, spared {spared}, Moonmist {moonmist:?}\n{}", g.log()));
        g.settled();
    });
}

// ------------------------- 704.5m-n: attachments on what they may not be on

/// "You have protection from red." No card of the pool gives a player
/// protection; the rules give what it does (702.16c).
struct WardOfRed;

impl CardBehavior for WardOfRed {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Ward of Red".into(),
            cost: Some(ManaCost::new(vec![ManaSymbol::Generic(2)])),
            card_types: vec![CardType::Enchantment],
            oracle_text: "You have protection from red.".into(),
            ..CardData::default()
        }
    }
    fn grants_player_protection_from(&self) -> Vec<Color> { vec![Color::Red] }
}

/// "Search your library for a basic land card, put it onto the battlefield
/// tapped, then shuffle", or the same without "tapped". No card of the pool
/// puts what it finds onto the battlefield tapped.
struct Surveyor {
    tapped: bool,
}

impl CardBehavior for Surveyor {
    fn card_data(&self) -> CardData {
        CardData {
            name: if self.tapped { "Slow Surveyor" } else { "Swift Surveyor" }.into(),
            cost: Some(ManaCost::new(vec![ManaSymbol::Colored(Color::Green)])),
            card_types: vec![CardType::Sorcery],
            oracle_text: format!("Search your library for a basic land card, put it onto the battlefield{}, then shuffle.",
                if self.tapped { " tapped" } else { "" }),
            ..CardData::default()
        }
    }
    fn on_resolve(&self, state: &mut GameState, object_id: ObjectId, _targets: &[Target], registry: &CardRegistry) {
        let who = state.get_object(object_id).expect("it resolves").controller;
        let lands: Vec<ObjectId> = state.get_player(who).library_order.iter().copied()
            .filter(|&id| state.has_card_type(id, CardType::Land, registry) && state.face_supertypes(id, registry).contains(&Supertype::Basic))
            .collect();
        search_library(state, object_id, who, lands, Zone::Battlefield, self.tapped, "Search for a basic land card");
    }
}

thread_local! {
    /// The pool and the three cards above.
    static MORE_CARDS: Rc<CardRegistry> = Rc::new({
        let mut reg = registry();
        reg.register(Box::new(WardOfRed));
        reg.register(Box::new(Surveyor { tapped: true }));
        reg.register(Box::new(Surveyor { tapped: false }));
        reg
    });
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Attached { Aura, Curse, Equipment }

/// Every Aura and Equipment of the pool, by name, and what it is put on:
/// "Enchant creature", "Enchant player", or a creature (301.5).
fn attachments(reg: &CardRegistry) -> Vec<(String, Attached)> {
    let mut all: Vec<(String, Attached)> = reg.all_names().into_iter().filter_map(|name| {
        let data = reg.card_data(reg.get_id_by_name(name)?)?;
        let is = |subtype: &str| data.subtypes.iter().any(|s| s == subtype);
        let kind = if is("Equipment") { Attached::Equipment }
            else if !is("Aura") { return None }
            else if data.oracle_text.starts_with("Enchant creature") { Attached::Aura }
            else if data.oracle_text.starts_with("Enchant player") { Attached::Curse }
            else { panic!("what may {name} be on? {}", data.oracle_text) };
        Some((name.to_string(), kind))
    }).collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all
}

/// The Curses that are red: {1}{R}, {2}{R} and {1}{R}.
const RED: [&str; 3] = ["Curse of Stalked Prey", "Curse of the Nightly Hunt", "Curse of the Pierced Heart"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Host {
    Creature,
    /// A creature with protection from a card type.
    ProtectedFrom(CardType),
    /// A creature with protection from non-Human creatures, which no attachment is.
    ProtectedFromNonHumans,
    Land,
    Artifact,
    CardInGraveyard,
    Nothing,
    Player(PlayerId),
}

/// CR 704.5m: "If an Aura is attached to an illegal object or player, or is
/// not attached to an object or player, that Aura is put into its owner's
/// graveyard." 704.5n: "If an Equipment or Fortification is attached to an
/// illegal permanent or to a player, it becomes unattached from that
/// permanent or player. It remains on the battlefield." What is illegal is
/// said by what each may be on (303.4a, 301.5) and by protection from the
/// attachment (702.16c, 702.16d), and nothing else moves.
#[test]
fn every_attachment_on_what_it_may_not_be_on_comes_off_and_no_other() {
    let reg = MORE_CARDS.with(Rc::clone);
    let all = attachments(&reg);
    every("each Aura and each Equipment of the pool, owned by either player and controlled by either, in either player's turn, on a \
           Kindercatch of either player's, on one with protection from enchantments, from artifacts or from non-Human creatures, on \
           a Forest, a Sol Ring, a creature card in a graveyard, on nothing, or on either player, with a Ward of Red under that \
           player, under the other or nowhere; with another attachment on the same creature or player that may stay or none; and \
           with a creature that has lethal damage or none", |e| {
        let (name, kind) = e.one(&all);
        let (owner, who) = (player(e), player(e));
        let host = e.one(&[Host::Creature, Host::ProtectedFrom(CardType::Enchantment), Host::ProtectedFrom(CardType::Artifact),
            Host::ProtectedFromNonHumans, Host::Land, Host::Artifact, Host::CardInGraveyard, Host::Nothing, Host::Player(P0), Host::Player(P1)]);
        let ward = if matches!(host, Host::Player(_)) { e.one(&[None, Some(P0), Some(P1)]) } else { None };
        // Whose creature it is does not matter to what is on it (301.5d, 303.4e).
        let on_creature = matches!(host, Host::Creature | Host::ProtectedFrom(_) | Host::ProtectedFromNonHumans);
        let whose = if on_creature { player(e) } else { who };
        let (active, beside, dying) = (player(e), e.yes(), e.yes());

        let mut g = Game::with(Rc::clone(&reg), Step::PrecombatMain, active);
        let creature = g.put("Kindercatch", whose);
        // What Demonmail Hauberk's equip ability may sacrifice, and what it is put on.
        g.put("Walking Corpse", who);
        let bears = g.put("Grizzly Bears", who);
        let (forest, ring) = (g.put("Forest", who), g.put("Sol Ring", who));
        let dead = g.graveyard("Grizzly Bears", who);
        if let Some(p) = ward { g.put("Ward of Red", p); }
        let from = match host {
            Host::ProtectedFrom(kind) => Some(CreatureFilter::HasCardType(kind)),
            Host::ProtectedFromNonHumans => Some(CreatureFilter::And(vec![CreatureFilter::HasCardType(CardType::Creature),
                CreatureFilter::Not(Box::new(CreatureFilter::HasSubtype("Human".into())))])),
            _ => None,
        };
        if let Some(filter) = from { g.state.until_end_of_turn.push(TemporaryEffect::GrantProtection { target: creature, filter }); }
        if beside {
            match host {
                Host::Player(p) => {
                    let curse = g.put("Curse of Oblivion", who);
                    g.state.get_object_mut(curse).unwrap().attached_to_player = Some(p);
                }
                Host::ProtectedFrom(CardType::Enchantment) => { g.put_on("Cobbled Wings", who, creature); }
                _ => { g.put_on("Spectral Flight", who, creature); }
            }
        }
        let doomed = dying.then(|| {
            let id = g.put("Grizzly Bears", other(who));
            g.state.get_object_mut(id).unwrap().damage_marked = 2;
            id
        });

        let without = g.table();
        let it = g.put(&name, owner);
        let object = g.state.get_object_mut(it).unwrap();
        (object.controller, object.base_controller) = (who, who);
        match host {
            Host::Creature | Host::ProtectedFrom(_) | Host::ProtectedFromNonHumans => object.attached_to = Some(creature),
            Host::Land => object.attached_to = Some(forest),
            Host::Artifact => object.attached_to = Some(ring),
            Host::CardInGraveyard => object.attached_to = Some(dead),
            Host::Nothing => {}
            Host::Player(p) => object.attached_to_player = Some(p),
        }
        let stays = match (kind, host) {
            (Attached::Aura, Host::ProtectedFrom(from)) => from != CardType::Enchantment,
            (Attached::Equipment, Host::ProtectedFrom(from)) => from != CardType::Artifact,
            (Attached::Aura | Attached::Equipment, Host::Creature | Host::ProtectedFromNonHumans) => true,
            (Attached::Curse, Host::Player(p)) => ward != Some(p) || !RED.contains(&name.as_str()),
            _ => false,
        };
        let mut wanted = g.table();
        if !stays {
            // As if it had never been there, but that it is somewhere.
            let was = wanted.battlefield[&it].clone();
            wanted = without;
            if kind == Attached::Equipment {
                wanted.battlefield.insert(it, Thing { on: None, on_player: None, ..was });
            } else {
                wanted.graveyards[at(owner)].push(it);
            }
        }
        if let Some(id) = doomed { wanted.dies(id, other(who)); }

        g.start();
        let why = format!("{name} on {host:?}, the Ward under {ward:?}\n{}", g.log());
        assert_eq!(g.holder(), active);
        assert!(g.state.stack.is_empty(), "{why}");
        same(g.table(), wanted.clone(), &why);
        g.settled();
        let mut again = g.state.clone();
        assert!(!check_state_based_actions(&mut again, &reg), "a second check does something: {why}");

        // Off what it was on, an Equipment can be put on a creature, in its
        // controller's turn.
        if kind == Attached::Equipment && !stays && active == who {
            g.rich(who);
            let equip = g.activations_of(it).into_iter()
                .find(|a| matches!(a, Action::ActivateAbility { targets, .. } if targets[..] == [obj(bears)])).expect("equip");
            g.act(who, &equip);
            g.resolve_top();
            assert_eq!(g.state.get_object(it).unwrap().attached_to, Some(bears), "{why}");
            g.settled();
        }
    });
}

/// CR 702.16c: "Such Auras attached to the permanent or player with
/// protection will be put into their owners' graveyards as a state-based
/// action", as the protection comes about.
#[test]
fn every_curse_of_the_colour_leaves_a_player_as_they_get_protection_from_it() {
    let reg = MORE_CARDS.with(Rc::clone);
    let curses: Vec<String> = attachments(&reg).into_iter().filter(|a| a.1 == Attached::Curse).map(|a| a.0).collect();
    every("each Curse of the pool, or all of them, on each player, owned by either player and controlled by either; and a Ward of \
           Red cast by either player", |e| {
        let caster = player(e);
        let which = e.of(curses.len() + 1);
        let (owner, controller) = (player(e), player(e));
        let mut g = Game::with(Rc::clone(&reg), Step::PrecombatMain, caster);
        let mut going = Vec::new();
        for on in [P0, P1] {
            for (i, name) in curses.iter().enumerate() {
                if which != i && which != curses.len() { continue; }
                let curse = g.put(name, owner);
                let object = g.state.get_object_mut(curse).unwrap();
                (object.controller, object.base_controller, object.attached_to_player) = (controller, controller, Some(on));
                if on == caster && RED.contains(&name.as_str()) { going.push(curse); }
            }
        }
        let ward = g.hand("Ward of Red", caster);
        g.start();
        let mut wanted = g.table();
        g.cast_for(caster, ward, &[], 0);
        g.resolve_top();
        wanted.hands[at(caster)].clear();
        wanted.battlefield.insert(ward, Thing { name: "Ward of Red".into(), controller: caster, pt: None, damage: 0, tapped: false,
            counters: vec![], on: None, on_player: None });
        for curse in going { wanted.dies(curse, owner); }
        same(g.table(), wanted, &g.log());
        assert!(!g.asked() && g.state.stack.is_empty());
        g.settled();
    });
}

// ------------------------------------------- 110.5b, 603.2e: it enters tapped

/// CR 110.5b: "Permanents enter the battlefield untapped, unflipped, face up,
/// and phased in unless a spell or ability says otherwise", and 603.2e: "An
/// ability that triggers when a permanent 'becomes tapped' or 'becomes
/// untapped' doesn't trigger if the permanent enters the battlefield in that
/// state." So a land found and put there tapped is tapped and nothing has
/// tapped it. 701.23b: the player "isn't required to find some or all of those
/// cards even if they're present in that zone".
#[test]
fn every_land_searched_for_enters_tapped_if_the_spell_says_so_and_is_not_tapped_by_it() {
    let reg = MORE_CARDS.with(Rc::clone);
    every("a search of either player's for a basic land card to be put onto the battlefield, tapped or not, in a library of none, \
           one or two different basic lands among none to three other cards, a nonbasic land first of them, each land found or \
           none, with an Avacynian Priest and another Forest of theirs beside it, both tapped or neither", |e| {
        let who = player(e);
        let slow = e.yes();
        let (lands, rest) = (e.of(3), e.of(4));
        let tapped = e.yes();
        let mut g = Game::with(Rc::clone(&reg), Step::PrecombatMain, who);
        let beside = [g.put("Avacynian Priest", who), g.put("Forest", who)];
        for id in beside { g.state.get_object_mut(id).unwrap().tapped = tapped; }
        let mut library = Vec::new();
        for name in ["Ghost Quarter", "Grizzly Bears", "Lightning Bolt"].into_iter().take(rest) { library.extend(g.library(name, who, 1)); }
        let mut basics = Vec::new();
        for name in ["Island", "Forest"].into_iter().take(lands) { basics.extend(g.library(name, who, 1)); }
        library.extend(&basics);
        g.library("Forest", other(who), 2);
        let spell = g.hand(if slow { "Slow Surveyor" } else { "Swift Surveyor" }, who);
        // What the land can be tapped for: mana with nothing to spend it on
        // is not asked about.
        let ring = g.hand("Sol Ring", who);
        g.start();
        let mut wanted = g.table();
        g.cast_for(who, spell, &[], 0);
        g.resolve_top();
        let mut found = None;
        if lands > 0 {
            let mut offered = g.options();
            offered.sort_by_key(|t| if let Target::Object(id) = t { id.0 } else { panic!("{t:?}") });
            assert_eq!(offered, basics.iter().map(|&id| obj(id)).collect::<Vec<_>>());
            assert_eq!(g.prompt().0, who);
            let i = e.of(lands + 1);
            if i < lands {
                found = Some(basics[i]);
                g.choose(who, obj(basics[i]));
            } else {
                g.answer(who, ResolvedChoice::ChosenTarget(None));
            }
        }
        assert!(!g.asked() && g.state.stack.is_empty());

        // What happened, in order: nothing was tapped, and the library was
        // shuffled once, without the land.
        assert!(beside.iter().all(|&id| g.tapped(id) == tapped));
        assert!(!g.state.events.iter().any(|event| matches!(event, GameEvent::Tapped { .. })), "{:?}", g.state.events);
        let shuffled: Vec<usize> = g.state.events.iter().enumerate()
            .filter(|(_, event)| matches!(event, GameEvent::LibraryShuffled { player } if *player == who)).map(|(i, _)| i).collect();
        assert_eq!(shuffled.len(), 1, "{:?}", g.state.events);
        if let Some(land) = found {
            let entered = g.state.events.iter().position(|event| matches!(event, GameEvent::EnteredBattlefield { object, .. } if *object == land));
            assert!(entered.is_some_and(|i| i < shuffled[0]), "{:?}", g.state.events);
        }

        let mut left = g.library_of(who);
        left.sort();
        library.retain(|&id| Some(id) != found);
        library.sort();
        assert_eq!(left, library);
        wanted.libraries[at(who)] = g.library_of(who);
        wanted.hands[at(who)] = vec![ring];
        wanted.graveyards[at(who)].push(spell);
        if let Some(land) = found {
            let name = g.name(land);
            wanted.battlefield.insert(land, Thing { name, controller: who, pt: None, damage: 0, tapped: false, counters: vec![], on: None, on_player: None });
            assert_eq!(g.tapped(land), slow);
            // Two untapped Forests are one line of the menu and a copy of it.
            let legal = g.legal();
            let for_mana = legal.actions.into_iter().chain(legal.mana_ability_copies).find(|a| matches!(a, Action::ActivateManaAbility { object_id, .. } if *object_id == land));
            assert_eq!(for_mana.is_some(), !slow, "tapped for mana this turn");
            if let Some(action) = for_mana {
                g.act(who, &action);
                assert_eq!(g.state.get_player(who).mana_pool.mana.values().sum::<u32>(), 1);
                assert!(g.tapped(land) && beside.iter().all(|&id| g.tapped(id) == tapped));
            }
        }
        same(g.table(), wanted, &g.log());
        g.settled();
    });
}

// ----------------------- 510.1c, 702.19b: what is lethal, with damage marked

/// CR 510.1c: a creature two or more creatures are blocking "assigns its
/// combat damage to those creatures divided as its controller chooses among
/// them", all of it. With trample some may go past them, "once all those
/// blocking creatures are assigned lethal damage", and "when checking for
/// assigned lethal damage, take into account damage already marked on the
/// creature" (702.19b): its toughness less that (120.6), and no more than 1
/// from a source with deathtouch (702.2c).
///
/// Each division these allow is worked out here, and the questions the
/// engine asks are held to lead to each of them once and to no other.
#[test]
fn every_division_of_combat_damage_among_worn_blockers_is_one_the_rules_allow_and_can_be_made() {
    /// Toughness, damage marked, and whether it has indestructible.
    type Worn = (u32, u32, bool);
    let every_worn: Vec<Worn> = (1..=4).flat_map(|t| (0..t).map(move |m| (t, m, false)).chain((0..=t + 1).map(move |m| (t, m, true)))).collect();
    let two: [Worn; 7] = [(1, 0, false), (2, 0, false), (2, 1, false), (3, 0, false), (3, 1, false), (3, 2, false), (2, 3, true)];
    let three: [Worn; 3] = [(1, 0, false), (3, 1, false), (2, 2, true)];
    every("an attacker of power 1 to 6, with trample or not, with deathtouch or not, blocked by one creature of toughness 1 to 4 \
           with any damage short of that marked on it, or up to 1 more with indestructible, in the first combat damage step or \
           the regular one; by two of toughness 1 to 3 so worn, or 2 with 3 marked and indestructible; or by three, each 1/1, \
           3/3 with 1 marked or 2/2 with 2 marked and indestructible; and each division its controller may answer", |e| {
        let power = u32::try_from(e.number(1..=6)).unwrap();
        let (trample, deathtouch) = (e.yes(), e.yes());
        let n = 1 + e.of(3);
        let first_step = n == 1 && e.yes();
        let worn: Vec<Worn> = (0..n).map(|_| e.one(match n { 1 => &every_worn, 2 => &two[..], _ => &three[..] })).collect();

        let mut g = Game::new(Step::PrecombatMain, P0);
        let attacker = g.grown("Selfless Cathar", P0, power - 1);
        let mut given = Vec::new();
        if trample { given.push((attacker, Keyword::Trample)); }
        if deathtouch { given.push((attacker, Keyword::Deathtouch)); }
        if first_step { given.push((attacker, Keyword::FirstStrike)); }
        let blockers: Vec<ObjectId> = worn.iter().map(|&(toughness, marked, indestructible)| {
            let id = g.grown("Selfless Cathar", P1, toughness - 1);
            let object = g.state.get_object_mut(id).unwrap();
            object.damage_marked = marked;
            if marked > 0 { object.damaged_by.push(attacker); }
            if indestructible { given.push((id, Keyword::Indestructible)); }
            id
        }).collect();
        for (target, keyword) in given { g.state.until_end_of_turn.push(TemporaryEffect::GrantKeyword { target, keyword }); }
        g.start();
        g.attack(&[attacker]);
        g.block(&blockers.iter().map(|&b| (b, attacker)).collect::<Vec<_>>());
        g.advance_to(Step::CombatDamage);

        let lethal: Vec<u32> = worn.iter().map(|&(toughness, marked, _)| {
            let short = toughness.saturating_sub(marked);
            if deathtouch { short.min(1) } else { short }
        }).collect();
        // Every division: what each blocker gets, the rest going past.
        let mut allowed: Vec<Vec<u32>> = vec![vec![]];
        for _ in 0..n {
            allowed = allowed.into_iter().flat_map(|d| (0..=power - d.iter().sum::<u32>()).map(move |a| { let mut d = d.clone(); d.push(a); d })).collect();
        }
        allowed.retain(|d| {
            let past = power - d.iter().sum::<u32>();
            past == 0 || trample && d.iter().zip(&lethal).all(|(a, l)| a >= l)
        });

        // Each question is between what the divisions left give the next
        // blocker they differ on, and each amount is an answer.
        for i in 0..n {
            let amounts: std::collections::BTreeSet<u32> = allowed.iter().map(|d| d[i]).collect();
            if amounts.len() == 1 { continue; }
            let (who, ResolutionChoiceKind::AssignCombatDamage { attacker: of, blocker, min, max, lethal: least, options, first_strike_only, .. }) =
                g.prompt() else { panic!("{:?}", g.prompt()) };
            assert_eq!((who, of, blocker, first_strike_only), (P0, attacker, blockers[i], first_step));
            assert_eq!((min..=max).collect::<Vec<_>>(), amounts.iter().copied().collect::<Vec<_>>(), "{worn:?}\n{}", g.log());
            assert_eq!((least, options.len()), (lethal[i], amounts.len()), "{worn:?}\n{}", g.log());
            let answer = e.of(options.len());
            g.answer(P0, ResolvedChoice::ChosenIndex(answer, options[answer].clone()));
            allowed.retain(|d| d[i] == min + u32::try_from(answer).unwrap());
        }
        assert_eq!(allowed.len(), 1, "{allowed:?}");
        assert!(!g.asked(), "{:?}", g.state.awaiting_action);

        let given = &allowed[0];
        assert_eq!(g.life(P1), 20 - (power - given.iter().sum::<u32>()).cast_signed());
        for ((&b, &(toughness, marked, indestructible)), &a) in blockers.iter().zip(&worn).zip(given) {
            let dies = !indestructible && (marked + a >= toughness || deathtouch && a > 0);
            assert_eq!(g.here(b), !dies, "{worn:?} given {given:?}\n{}", g.log());
            if !dies { assert_eq!(g.state.get_object(b).unwrap().damage_marked, marked + a, "{worn:?} given {given:?}"); }
        }
        g.settled();
    });
}
