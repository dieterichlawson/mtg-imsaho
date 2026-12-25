//! A table two players play at: a game played one decision at a time
//! through the engine's own loop, every action one it offers, and where
//! every card is, read as the rules speak of it.
//!
//! Used beside `every.rs` by the files of ranges that begin with it:
//! `#[path = "common/table.rs"] mod table;`, after `mod common;`.
#![allow(dead_code)] // each file of tests uses its own part of it

use crate::common::*;
use mtg_engine::actions::{Action, CombatPrompt, ResolvedChoice, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine::{self, LegalActions};
use mtg_engine::state::{AwaitingAction, GameResult, ResolutionChoiceKind, StackEntry};
use mtg_engine::types::*;
use mtg_engine::view::{GameView, StackItemView};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

/// The cards, built once for each test's thread and kept.
pub fn reg() -> &'static CardRegistry {
    thread_local!(static REG: &'static CardRegistry = Box::leak(Box::new(registry())));
    REG.with(|r| *r)
}

pub fn obj(id: ObjectId) -> Target { Target::Object(id) }
pub fn other(p: PlayerId) -> PlayerId { if p == P0 { P1 } else { P0 } }
pub fn at(p: PlayerId) -> usize { usize::from(p.0) }

pub const ALL_MANA: [ManaType; 6] =
    [ManaType::White, ManaType::Blue, ManaType::Black, ManaType::Red, ManaType::Green, ManaType::Colorless];

/// The steps in which the players are always given priority.
pub const STEPS: [Step; 10] = [Step::Upkeep, Step::Draw, Step::PrecombatMain, Step::BeginCombat, Step::DeclareAttackers,
    Step::DeclareBlockers, Step::CombatDamage, Step::EndCombat, Step::PostcombatMain, Step::EndStep];

#[derive(Clone)]
pub struct Table { pub state: GameState }

/// What is on the stack: a card, or an ability of this source.
#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum On { Spell(ObjectId), Ability(ObjectId), Trigger(ObjectId) }

/// Where every object is (CR 400.1): each library with its top card first
/// (401.2), each graveyard with its top card last (404.2), each hand, and
/// the zones the players share, the battlefield with who controls what is
/// on it.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Zones {
    pub library: [Vec<ObjectId>; 2],
    pub hand: [BTreeSet<ObjectId>; 2],
    pub graveyard: [Vec<ObjectId>; 2],
    pub battlefield: BTreeMap<ObjectId, PlayerId>,
    pub stack: Vec<ObjectId>,
    pub exile: BTreeSet<ObjectId>,
}

impl Table {
    /// Every pass is asked for, those the loop would make by itself too.
    pub fn new(step: Step, active: PlayerId) -> Self {
        let mut state = game_at_step(step, active);
        state.observe_every_submit = true;
        Self { state }
    }

    pub fn put(&mut self, name: &str, who: PlayerId) -> ObjectId { named_permanent(&mut self.state, reg(), name, who) }
    pub fn hand(&mut self, name: &str, who: PlayerId) -> ObjectId { spell_in_hand(&mut self.state, reg(), name, who) }
    /// `n` of a card beneath what is in the library already.
    pub fn library(&mut self, name: &str, who: PlayerId, n: usize) -> Vec<ObjectId> {
        let cards = stock_library_with(&mut self.state, reg(), who, name, n);
        let data = reg().card_data(reg().get_id_by_name(name).expect("a card")).expect("its data");
        for &card in &cards {
            let o = self.state.get_object_mut(card).expect("there");
            (o.name, o.power, o.toughness) = (name.to_string(), data.power, data.toughness);
        }
        cards
    }
    pub fn graveyard(&mut self, name: &str, who: PlayerId) -> ObjectId {
        named_card_in_graveyard(&mut self.state, reg(), name, who)
    }
    /// An Aura or an Equipment of `who`'s, on `host`.
    pub fn put_on(&mut self, name: &str, who: PlayerId, host: ObjectId) -> ObjectId {
        let id = self.put(name, who);
        self.state.get_object_mut(id).expect("there").attached_to = Some(host);
        id
    }
    /// The state of a board set up, not something that happens in its game.
    pub fn with(&mut self, id: ObjectId, set: impl FnOnce(&mut mtg_engine::state::GameObject)) -> ObjectId {
        set(self.state.get_object_mut(id).expect("there"));
        id
    }

    /// Both players have twelve of each kind of mana floating, which is
    /// theirs until the step ends.
    pub fn rich(&mut self) { for who in [P0, P1] { self.mana(who, &ALL_MANA.map(|m| (m, 12))); } }
    /// `who` has this mana floating and no other.
    pub fn mana(&mut self, who: PlayerId, mana: &[(ManaType, u32)]) {
        let pool = &mut self.state.get_player_mut(who).mana_pool;
        *pool = ManaPool::default();
        for &(m, n) in mana { if n > 0 { pool.add(m, n); } }
    }
    pub fn pool(&self, who: PlayerId) -> BTreeMap<ManaType, u32> {
        let pool = &self.state.get_player(who).mana_pool;
        ALL_MANA.into_iter().map(|m| (m, pool.get(m))).filter(|&(_, n)| n > 0).collect()
    }

    /// Setup done: nothing that placing the board queued is an event of the game.
    pub fn start(&mut self) {
        self.state.forget_events();
        self.state.pending_triggers.clear();
        self.state.creature_died_this_turn = false;
        self.settle();
    }
    /// Run the loop up to the next decision and stop there.
    pub fn settle(&mut self) {
        engine::resume_game_loop(&mut self.state, reg(), |_, _, _| Action::AbandonGame);
    }

    /// `who` takes `action`, which must be offered to them now; the loop then
    /// runs to the next decision.
    pub fn act(&mut self, who: PlayerId, action: &Action) {
        self.go(who, action, |legal| legal.permits(action).then(|| action.clone()));
    }
    /// The same with the first action offered that is the one meant.
    pub fn act_on(&mut self, who: PlayerId, what: impl std::fmt::Debug, meant: impl Fn(&Action) -> bool) {
        self.go(who, what, |legal| legal.actions.iter().find(|a| meant(a)).cloned());
    }
    fn go(&mut self, who: PlayerId, what: impl std::fmt::Debug, pick: impl Fn(&LegalActions) -> Option<Action>) {
        let mut played = false;
        engine::resume_game_loop(&mut self.state, reg(), |s, p, legal| {
            if played { return Action::AbandonGame; }
            assert_eq!(p, who, "p{} is asked, not p{}, for {what:?}; awaiting {:?}", p.0, who.0, s.awaiting_action);
            played = true;
            pick(legal).unwrap_or_else(|| panic!("not offered to p{}: {what:?}; offered {:?}\n{}", p.0, legal.actions,
                s.game_log.iter().rev().take(40).rev().map(|e| e.message.as_str()).collect::<Vec<_>>().join("\n")))
        });
        assert!(played, "nobody was asked, for {what:?}\n{}", self.log());
    }

    pub fn legal(&self) -> LegalActions { engine::legal_actions(&self.state, reg()) }
    pub fn over(&self) -> bool { self.state.is_game_over() }
    pub fn winner(&self) -> Option<PlayerId> {
        match self.state.result { Some(GameResult::Winner(p)) => Some(p), _ => None }
    }
    /// The player who has priority now, nothing being asked of anyone.
    pub fn holder(&self) -> PlayerId {
        assert!(self.state.awaiting_action.is_none(), "a prompt is open: {:?}\n{}", self.state.awaiting_action, self.log());
        self.state.priority_player.expect("someone has priority")
    }
    pub fn pass(&mut self) { let p = self.holder(); self.act(p, &Action::PassPriority); }
    /// Bring priority to `who` within this round.
    pub fn give_priority(&mut self, who: PlayerId) {
        if self.holder() != who { self.pass(); }
        assert_eq!(self.holder(), who);
    }
    /// The top of the stack resolves, up to its first question: the players
    /// pass in succession.
    pub fn resolve_top(&mut self) {
        assert!(!self.state.stack.is_empty(), "nothing to resolve\n{}", self.log());
        self.holder();
        let mut first = true;
        engine::resume_game_loop(&mut self.state, reg(), |s, _, legal| {
            if !first && (s.awaiting_action.is_some() || s.consecutive_passes == 0) { return Action::AbandonGame; }
            first = false;
            assert!(legal.permits(&Action::PassPriority), "no pass offered; awaiting {:?}", s.awaiting_action);
            Action::PassPriority
        });
    }
    /// Resolve what is on the stack above `height` entries; nothing is asked.
    pub fn resolve_to(&mut self, height: usize) {
        while self.state.stack.len() > height { self.resolve_top(); self.holder(); }
    }

    /// `who` casts `spell` at `targets`, as the engine offers it.
    pub fn cast(&mut self, who: PlayerId, spell: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        self.act_on(who, (self.state.obj_name(spell), targets),
            |a| matches!(a, Action::CastSpell { object_id, targets: t, .. } if *object_id == spell && t.as_slice() == targets));
    }
    /// `who` casts a card of this name, dealt to them for it, with all the
    /// mana there is.
    pub fn play(&mut self, who: PlayerId, name: &str, targets: &[Target]) -> ObjectId {
        let card = self.hand(name, who);
        self.rich();
        self.cast(who, card, targets);
        card
    }
    /// The same, and it resolves, up to its first question.
    pub fn play_through(&mut self, who: PlayerId, name: &str, targets: &[Target]) -> ObjectId {
        let card = self.play(who, name, targets);
        self.resolve_top();
        card
    }
    /// `who` activates an ability of `source`, as the engine offers it.
    pub fn activate(&mut self, who: PlayerId, source: ObjectId, index: usize, targets: &[Target]) {
        self.give_priority(who);
        self.act_on(who, (self.state.obj_name(source), index, targets), |a| match a {
            Action::ActivateAbility { object_id, ability_index, targets: t, .. }
            | Action::ActivateLoyaltyAbility { object_id, ability_index, targets: t } =>
                *object_id == source && *ability_index == index && t.as_slice() == targets,
            _ => false,
        });
    }

    pub fn prompt(&self) -> (PlayerId, ResolutionChoiceKind) {
        match &self.state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, choice, .. }) => (*player, choice.clone()),
            other => panic!("expected a question, got {other:?}\n{}", self.log()),
        }
    }
    pub fn answer(&mut self, choice: ResolvedChoice) {
        let (who, _) = self.prompt();
        self.act(who, &Action::ResolveChoice { choice });
    }
    /// The answers a menu offers.
    pub fn answers(&self) -> Vec<ResolvedChoice> {
        self.legal().actions.into_iter().filter_map(|a| match a { Action::ResolveChoice { choice } => Some(choice), _ => None }).collect()
    }
    pub fn choose(&mut self, target: &Target) {
        let answer = match self.prompt().1 {
            ResolutionChoiceKind::ChooseTarget { options, .. } if options.contains(target) => ResolvedChoice::ChosenTarget(Some(target.clone())),
            ResolutionChoiceKind::ChooseTargetSet { options, .. } if options.contains(target) => ResolvedChoice::ChosenTargetSet(vec![target.clone()]),
            ResolutionChoiceKind::ChooseFromLibrary { options, .. } if options.iter().any(|&c| obj(c) == *target) => {
                let Target::Object(card) = target else { unreachable!() };
                ResolvedChoice::ChosenCard(*card)
            }
            other => panic!("{target:?} is not to be chosen: {other:?}\n{}", self.log()),
        };
        self.answer(answer);
    }

    /// The next decision of a turn, with these attackers and blocks where
    /// they are asked for, and a pass otherwise.
    pub fn onward(&mut self, attackers: &[ObjectId], blocks: &[(ObjectId, ObjectId)]) {
        match &self.state.awaiting_action {
            None => self.pass(),
            Some(AwaitingAction::DeclareAttackers) => self.attack(attackers),
            Some(AwaitingAction::DeclareBlockers { .. }) => self.block(blocks),
            Some(ask) => panic!("on the way: {ask:?}\n{}", self.log()),
        }
    }
    /// On to the next time somebody has priority in `step`, with these
    /// attackers and blocks.
    pub fn reach(&mut self, step: Step, attackers: &[ObjectId], blocks: &[(ObjectId, ObjectId)]) {
        for _ in 0..200 {
            if self.state.step == step && self.state.awaiting_action.is_none() { return; }
            self.onward(attackers, blocks);
        }
        panic!("{step:?} is never reached\n{}", self.log());
    }
    pub fn attack(&mut self, attackers: &[ObjectId]) {
        let active = self.state.active_player;
        self.act(active, &Action::DeclareAttackers {
            attackers: attackers.iter().map(|&a| (a, other(active))).collect(), planeswalker_attacks: vec![] });
    }
    pub fn block(&mut self, blocks: &[(ObjectId, ObjectId)]) {
        let defender = other(self.state.active_player);
        self.act(defender, &Action::DeclareBlockers { assignments: blocks.to_vec() });
    }
    /// Whether `who`, who is to declare attackers, may attack with `id`.
    pub fn may_attack(&self, id: ObjectId) -> bool {
        match self.legal().combat_prompt {
            Some(CombatPrompt::ChooseAttackers { eligible, .. }) => eligible.contains(&id),
            other => panic!("no attack to declare: {other:?}"),
        }
    }

    pub fn zone(&self, id: ObjectId) -> Option<Zone> { self.state.get_object(id).map(|o| o.zone) }
    pub fn there(&self, id: ObjectId) -> bool { self.zone(id) == Some(Zone::Battlefield) }
    pub fn name(&self, id: ObjectId) -> String { self.state.name_of(id, reg()) }
    pub fn life(&self, who: PlayerId) -> i32 { self.state.get_player(who).life }
    pub fn lives(&self) -> [i32; 2] { [self.life(P0), self.life(P1)] }
    pub fn counters(&self, id: ObjectId, kind: CounterType) -> u32 { self.state.get_counter_count(id, kind) }
    pub fn pt(&self, id: ObjectId) -> (i32, i32) {
        (self.state.effective_power(id, reg()).expect("a creature"), self.state.effective_toughness(id, reg()).expect("a creature"))
    }
    pub fn is_a(&self, id: ObjectId, card_type: CardType) -> bool { self.state.has_card_type(id, card_type, reg()) }
    /// How many creatures are on the battlefield.
    pub fn creatures(&self) -> u32 {
        let there = self.state.objects_in_id_order().iter().filter(|o| o.zone == Zone::Battlefield && self.state.is_creature(o.id, reg())).count();
        u32::try_from(there).unwrap()
    }
    pub fn tokens(&self) -> Vec<ObjectId> {
        self.state.objects_in_id_order().iter().filter(|o| o.zone == Zone::Battlefield && o.is_token).map(|o| o.id).collect()
    }
    pub fn stack(&self) -> Vec<On> {
        self.state.stack.iter().map(|s| match s {
            StackEntry::Spell(id) => On::Spell(*id),
            StackEntry::Ability { source_id, .. } => On::Ability(*source_id),
            StackEntry::Trigger(t) => On::Trigger(t.source.id),
        }).collect()
    }
    /// The triggered abilities on the stack, from the bottom.
    pub fn triggers(&self) -> Vec<(ObjectId, PlayerId)> {
        self.state.stack.iter().filter_map(StackEntry::as_trigger).map(|t| (t.source.id, t.source.controller)).collect()
    }

    /// Where every object is. The engine keeps a zone on each object, and
    /// for the libraries and graveyards their order besides: both must say
    /// the same, or an object is in two places or in none.
    pub fn zones(&self) -> Zones {
        let mut z = Zones::default();
        for p in [P0, P1] {
            z.library[at(p)].clone_from(&self.state.get_player(p).library_order);
            z.graveyard[at(p)].clone_from(&self.state.get_player(p).graveyard_order);
        }
        z.stack = self.state.stack.iter().filter_map(StackEntry::as_spell).collect();
        let mut ordered = 0;
        for o in self.state.objects_in_id_order() {
            let listed = |pile: &[ObjectId]| assert_eq!(pile.iter().filter(|&&id| id == o.id).count(), 1,
                "{} is in p{}'s {:?} once\n{}", o.name, o.owner.0, o.zone, self.log());
            match o.zone {
                Zone::Library => { listed(&z.library[at(o.owner)]); ordered += 1; }
                Zone::Graveyard => { listed(&z.graveyard[at(o.owner)]); ordered += 1; }
                Zone::Stack => { listed(&z.stack); ordered += 1; }
                Zone::Hand => { z.hand[at(o.owner)].insert(o.id); }
                Zone::Battlefield => { z.battlefield.insert(o.id, o.controller); }
                Zone::Exile => { z.exile.insert(o.id); }
                other => panic!("{} is in {other:?}", o.name),
            }
        }
        assert_eq!(z.library.iter().chain(&z.graveyard).map(Vec::len).sum::<usize>() + z.stack.len(), ordered,
            "a pile lists what is not in it\n{}", self.log());
        z
    }

    pub fn log(&self) -> String {
        self.state.game_log.iter().rev().take(40).rev().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}

impl Table {
    /// The stack as both players are shown it, the top first.
    pub fn rows(&self) -> Vec<StackItemView> {
        let [one, two] = [P0, P1].map(|p| GameView::for_player(&self.state, p, reg()).stack);
        assert_eq!(format!("{one:?}"), format!("{two:?}"), "a public zone (CR 400.2)");
        one
    }
    /// What a Counterspell of `who`'s may be cast at now.
    pub fn counterable(&self, who: PlayerId) -> BTreeSet<ObjectId> {
        let mut look = self.clone();
        let counter = look.hand("Counterspell", who);
        look.give_priority(who);
        look.rich();
        look.legal().actions.iter().filter_map(|a| match a {
            Action::CastSpell { object_id, targets, .. } if *object_id == counter => match targets[..] {
                [Target::Object(spell)] => Some(spell),
                _ => panic!("one spell: {targets:?}"),
            },
            _ => None,
        }).collect()
    }
    /// `who` answers what is on top of the stack with a Think Twice, which
    /// resolves: the stack is then as it was.
    pub fn respond(&mut self, who: PlayerId) {
        let stack = self.stack();
        let twice = self.play(who, "Think Twice", &[]);
        assert_eq!(self.stack(), [&stack[..], &[On::Spell(twice)]].concat(), "{}", self.log());
        self.resolve_top();
        assert_eq!(self.stack(), stack, "it waits still\n{}", self.log());
    }
}

/// The spells among what is on the stack.
pub fn spells(stack: &[On]) -> BTreeSet<ObjectId> {
    stack.iter().filter_map(|on| if let On::Spell(id) = on { Some(*id) } else { None }).collect()
}

/// The boards that the games of a range begin alike with, each step of the
/// way kept: [`every`](crate::every::every) plays the games that begin alike
/// one after the other, so a game goes on from the last place at which it
/// chose as the one before it did.
pub struct Way<K, V>(RefCell<Vec<(K, V)>>);

impl<K: PartialEq, V: Clone> Way<K, V> {
    pub fn new() -> Self { Self(RefCell::new(Vec::new())) }
    /// The board at step `n` of the way, where this game chose `key`: kept
    /// from the game before if that chose alike up to here, or made by
    /// `play`.
    pub fn at(&self, n: usize, key: K, play: impl FnOnce() -> V) -> V {
        let mut kept = self.0.borrow_mut();
        if kept.get(n).is_none_or(|(k, _)| *k != key) {
            kept.truncate(n);
            drop(kept);
            let made = play();
            kept = self.0.borrow_mut();
            assert_eq!(kept.len(), n, "the steps of a way are taken in order");
            kept.push((key, made));
        }
        kept[n].1.clone()
    }
}

/// The front face of a card as its Oracle record (`data/oracle_cache.json`)
/// prints it, never as the engine has it.
#[derive(Debug, Clone)]
pub struct Printed {
    pub name: String,
    /// Its mana cost: how much of each colour, how much generic mana, and
    /// whether there is an {X}; `None` for a land.
    pub cost: Option<Cost>,
    pub types: Vec<String>,
    pub subtypes: Vec<String>,
    /// A line for each ability, reminder text left out (CR 207.2a).
    pub lines: Vec<String>,
    /// Its power and toughness, where they are numbers.
    pub power: Option<i32>,
    pub toughness: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Cost { pub colored: BTreeMap<ManaType, u32>, pub generic: u32, pub x: bool }

impl Cost {
    /// "{2}{R}{R}" and the like.
    pub fn read(text: &str) -> Self {
        let mut c = Self::default();
        for symbol in text.split(['{', '}']).filter(|s| !s.is_empty()) {
            match symbol {
                "X" => c.x = true,
                "C" => *c.colored.entry(ManaType::Colorless).or_default() += 1,
                _ => match symbol.parse::<u32>() {
                    Ok(n) => c.generic += n,
                    Err(_) => {
                        let color = ALL_MANA[["W", "U", "B", "R", "G"].iter().position(|s| *s == symbol)
                            .unwrap_or_else(|| panic!("{symbol} in {text}"))];
                        *c.colored.entry(color).or_default() += 1;
                    }
                },
            }
        }
        c
    }
    /// Its mana value, X being none (CR 202.3e).
    pub fn value(&self) -> u32 { self.generic + self.colored.values().sum::<u32>() }
    /// Whether this mana pays for it (CR 118.3, 202.1a).
    pub fn paid_by(&self, mana: &BTreeMap<ManaType, u32>) -> bool {
        self.colored.iter().all(|(m, n)| mana.get(m).is_some_and(|has| has >= n)) && mana.values().sum::<u32>() >= self.value()
    }
    /// The mana that pays for it and leaves nothing.
    pub fn exactly(&self) -> Vec<(ManaType, u32)> {
        let mut mana: Vec<(ManaType, u32)> = self.colored.iter().map(|(&m, &n)| (m, n)).collect();
        mana.push((ManaType::Colorless, self.generic));
        mana
    }
}

impl Printed {
    pub fn is(&self, card_type: &str) -> bool { self.types.iter().any(|t| t == card_type) }
    /// Whether it may be cast whenever its caster has priority (CR 117.1a,
    /// 702.8a).
    pub fn at_instant_speed(&self) -> bool { self.is("Instant") || self.lines.iter().any(|l| l.split(", ").any(|k| k == "Flash")) }
    /// The cost after "Flashback" (CR 702.34a), if it has one.
    pub fn flashback(&self) -> Option<Cost> { self.lines.iter().find_map(|l| l.strip_prefix("Flashback ")).map(Cost::read) }
}

/// A card's text as its lines, a line for each ability, without the reminder
/// text (CR 207.2a).
pub fn lines_of(text: &str) -> Vec<String> {
    let (mut lines, mut depth) = (String::new(), 0);
    for ch in text.chars() {
        match ch { '(' => depth += 1, ')' => depth -= 1, _ if depth == 0 => lines.push(ch), _ => {} }
    }
    lines.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()
}

/// Every card of the pool as its Oracle record prints its front face.
pub fn printed() -> Vec<Printed> { records(|card| card) }

/// The back face of every double-faced card of the pool, beside the name of
/// its front.
pub fn printed_backs() -> Vec<(String, Printed)> {
    let double_faced = |card: &serde_json::Value| card["back_face"]["name"].is_string();
    let fronts: Vec<String> = records(|card| if double_faced(card) { card } else { &card["back_face"] })
        .into_iter().map(|c| c.name).collect();
    fronts.into_iter().zip(records(|card| &card["back_face"])).collect()
}

/// The faces that `face` picks of the records of the pool's cards.
fn records(face: impl Fn(&serde_json::Value) -> &serde_json::Value) -> Vec<Printed> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../data/oracle_cache.json");
    let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).expect("readable"))
        .expect("the oracle cache is JSON");
    let pool: BTreeSet<&str> = reg().all_names().into_iter().collect();
    json["cards"].as_object().expect("a cards map").iter().filter(|(name, _)| pool.contains(name.as_str()))
        .map(|(_, card)| face(card)).filter(|v| v["name"].is_string()).map(|v| {
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let words = |t: &str| t.split_whitespace().map(str::to_string).collect::<Vec<_>>();
        let type_line = s("type_line");
        let (before, after) = type_line.split_once(" — ").unwrap_or((&type_line, ""));
        Printed {
            name: s("name"), cost: Some(s("mana_cost")).filter(|c| !c.is_empty()).map(|c| Cost::read(&c)),
            types: words(before), subtypes: words(after),
            lines: lines_of(&s("oracle_text")),
            power: s("power").parse().ok(),
            toughness: s("toughness").parse().ok(),
        }
    }).collect()
}

/// What "target ..." means of a permanent, by the words of the pool's spells,
/// whose it is to be (its caster's, or not), and whether it may be a player.
pub type Aim = (&'static str, fn(&Printed) -> bool, Option<bool>, bool);
/// The first of these found in the text of a spell is meant.
const AIMS: &[Aim] = &[
    // Damage goes to what 120.1a lets it go to. There are no battles here.
    ("any target", |c| c.is("Creature") || c.is("Planeswalker"), None, true),
    ("target player or planeswalker", |c| c.is("Planeswalker"), None, true),
    ("target artifact or enchantment", |c| c.is("Artifact") || c.is("Enchantment"), None, false),
    ("target artifact", |c| c.is("Artifact"), None, false),
    ("target Spirit or enchantment", |c| c.subtypes.iter().any(|s| s == "Spirit") || c.is("Enchantment"), None, false),
    ("target attacking creature", |_| false, None, false),
    ("target nonblack creature", |c| c.is("Creature") && !c.cost.as_ref().is_some_and(|k| k.colored.contains_key(&ManaType::Black)), None, false),
    ("target noncreature permanent", |c| !c.is("Creature"), None, false),
    ("target non-Vampire, non-Werewolf, non-Zombie creature",
        |c| c.is("Creature") && !c.subtypes.iter().any(|s| ["Vampire", "Werewolf", "Zombie"].contains(&&s[..])), None, false),
    ("target creature with power 4 or greater", |c| c.is("Creature") && c.power.is_some_and(|p| p >= 4), None, false),
    ("target creature you control", |c| c.is("Creature"), Some(true), false),
    ("target creature", |c| c.is("Creature"), None, false),
    ("target land", |c| c.is("Land"), None, false),
    ("Enchant creature", |c| c.is("Creature"), None, false),
];

/// What a spell with one target that is a permanent, or a permanent or a
/// player, and an Aura for a creature, may be cast at: `None` for one with
/// other targets, with two or with none.
pub fn aim_of(card: &Printed) -> Option<&'static Aim> {
    let aura = card.subtypes.iter().any(|s| s == "Aura");
    if !(card.is("Instant") || card.is("Sorcery") || aura) { return None; }
    let text = if aura { card.lines[0].clone() } else { card.lines.iter().filter(|l| !l.starts_with("Flashback")).cloned().collect::<Vec<_>>().join(" ") };
    let one = text.to_lowercase().matches("target ").count() <= 1 && !text.contains("p to two target") && !text.contains("target creature card");
    AIMS.iter().find(|p| text.contains(p.0)).filter(|_| one)
}

impl Table {
    /// The first answer the engine offers to the question asked, whatever
    /// it is.
    pub fn answer_somehow(&mut self) {
        let legal = self.legal();
        if let Some(prompt) = &legal.set_prompt {
            return self.act(prompt.player, &prompt.answer(prompt.options[..prompt.min].to_vec()));
        }
        use ResolutionChoiceKind as K;
        let choice = self.answers().into_iter().next().unwrap_or_else(|| match self.prompt().1 {
            // An X of two, of the mana floating.
            K::ChooseXFunding { .. } => ResolvedChoice::XFunding(mtg_engine::funding::FundingResponse {
                pool: [(ManaType::Colorless, 2)].into(), ..Default::default() }),
            K::ChooseTargetSet { options, min, .. } => ResolvedChoice::ChosenTargetSet(options[..min].to_vec()),
            K::ChooseObjectSet { options, min, .. } => ResolvedChoice::ChosenObjectSet(options[..min].to_vec()),
            K::ChooseExileFromGraveyard { options, min, .. } => ResolvedChoice::ChosenExileSet(options[..min].to_vec()),
            K::DividePermanentsIntoPiles { permanents, .. } => ResolvedChoice::ChosenSubset(permanents[..permanents.len() / 2].to_vec()),
            other => panic!("no answer to {other:?}"),
        });
        self.answer(choice);
    }
    /// Whatever is asked is answered so, until somebody has priority.
    pub fn answer_all(&mut self) { while self.state.awaiting_action.is_some() { self.answer_somehow(); } }
}

/// A board on which every card of the pool has what its text asks for:
/// something of each kind and size to target on both sides, and creatures to
/// sacrifice and cards to exile for a cost. No permanent there can make
/// mana: the lands are tapped.
pub fn board_for_any_card(step: Step, active: PlayerId) -> Table {
    let mut t = Table::new(step, active);
    for p in [P0, P1] { t.library("Kindercatch", p, 5); }
    what_any_card_needs(&mut t);
    t
}

pub fn what_any_card_needs(t: &mut Table) {
    for p in [P0, P1] {
        for name in ["Grizzly Bears", "Doomed Traveler", "Walking Corpse", "Vampire Interloper", "Chapel Geist", "Kindercatch", "Cobbled Wings", "Intangible Virtue"] {
            t.put(name, p);
        }
        let land = t.put("Forest", p);
        t.with(land, |l| l.tapped = true);
        for name in ["Grizzly Bears", "Walking Corpse", "Walking Corpse", "Chapel Geist", "Dream Twist", "Divination"] { t.graveyard(name, p); }
        let twist = t.hand("Dream Twist", p);
        t.state.move_object(twist, Zone::Exile, reg());
    }
}

/// On to the attack, if this card needs an attacking creature to target: one
/// of the active player's attacks.
pub fn to_the_attack(t: &mut Table, card: &Printed) {
    if !card.lines.iter().any(|l| l.contains("target attacking creature")) { return; }
    let active = t.state.active_player;
    let bears = t.state.objects_in_id_order().iter().find(|o| o.name == "Grizzly Bears" && o.zone == Zone::Battlefield && o.controller == active).unwrap().id;
    t.reach(Step::DeclareAttackers, &[bears], &[]);
}

/// This card in `who`'s graveyard: the one that is there, or one more. Two of
/// the same with no target are one line of the menu.
pub fn in_graveyard(t: &mut Table, name: &str, who: PlayerId) -> ObjectId {
    let there = t.state.objects_in_id_order().iter().find(|o| o.name == name && o.zone == Zone::Graveyard && o.owner == who).map(|o| o.id);
    there.unwrap_or_else(|| t.graveyard(name, who))
}
