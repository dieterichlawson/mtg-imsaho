//! Ranges of the rules of copies and linked abilities (CR 607, 707) and of
//! some rules of abilities beside them (604.7, 606.3, 611.2c, 614.17a,
//! 700.7, 701.12a) in the Comprehensive Rules in force (effective November
//! 6, 2026): every combination of what each test says it ranges over, played
//! through the engine's own game loop on the engine as it ships, every action
//! one the engine offers.
//!
//! What a card prints is read from its Oracle record
//! (`data/oracle_cache.json`), never from the engine. That a copy does what
//! the card does is seen by playing the two side by side: the same board, the
//! same answers, and after each of them everything either player could see
//! the same, the log's lines among it.
mod common;
#[path = "common/every.rs"]
mod every;

use common::*;
use every::{every, Every};
use mtg_engine::actions::{Action, CombatPrompt, ResolvedChoice, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine::{self, LegalActions};
use mtg_engine::funding::FundingResponse;
use mtg_engine::state::{AwaitingAction, LogLevel, PendingEffect, ResolutionChoiceKind, StackEntry};
use mtg_engine::types::*;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

/// The cards, built once for each test's thread and kept.
fn reg() -> &'static CardRegistry {
    thread_local!(static REG: &'static CardRegistry = Box::leak(Box::new(registry())));
    REG.with(|r| *r)
}

// ---------------------------------------------------------------------------
// What the cards print, from their Oracle records.
// ---------------------------------------------------------------------------

/// One face of a card as its Oracle record prints it.
#[derive(Debug, Clone)]
struct Printed {
    /// The card, by its front face's name.
    card: String,
    back: bool,
    /// Whether the card has two faces.
    double: bool,
    name: String,
    supertypes: Vec<String>,
    types: Vec<String>,
    subtypes: Vec<String>,
    colors: Vec<Color>,
    /// `None` where the card prints a "*".
    power: Option<i32>,
    toughness: Option<i32>,
    /// The rules text, a line for each ability, reminder text left out (CR
    /// 207.2a).
    lines: Vec<String>,
}

impl Printed {
    fn is(&self, card_type: &str) -> bool { self.types.iter().any(|t| t == card_type) }
    /// Its triggered abilities, which begin with "when", "whenever" or "at"
    /// (CR 603.1), an ability word before that left out (207.2c).
    fn triggered(&self) -> Vec<&str> {
        self.lines.iter().map(|l| l.split_once(" — ").map_or(l.as_str(), |(_, r)| r))
            .filter(|l| ["When ", "Whenever ", "At "].iter().any(|w| l.starts_with(w))).collect()
    }
    /// Its activated abilities, "[Cost]: [Effect.]" (CR 602.1), a colon of
    /// an ability it only gives in quotation marks being that one's.
    fn activated(&self) -> Vec<&str> {
        self.lines.iter().map(String::as_str)
            .filter(|l| l.find(':').is_some_and(|at| !l[..at].contains('"'))).collect()
    }
}

/// Every face of every card of the pool, by name, front faces first.
fn faces() -> Vec<Printed> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../data/oracle_cache.json");
    let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).expect("readable"))
        .expect("the oracle cache is JSON");
    let color = |c: char| match c {
        'W' => Some(Color::White), 'U' => Some(Color::Blue), 'B' => Some(Color::Black),
        'R' => Some(Color::Red), 'G' => Some(Color::Green), _ => None,
    };
    let face = |card: &str, v: &serde_json::Value, back: bool, double: bool| {
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let type_line = s("type_line");
        let (before, after) = type_line.split_once(" — ").unwrap_or((&type_line, ""));
        let (supertypes, types) = before.split_whitespace().map(str::to_string)
            .partition(|w| ["Legendary", "Basic", "Snow", "World"].contains(&w.as_str()));
        // The colours of its mana cost or, a back face having none, of its
        // colour indicator (CR 202.2, 204.1).
        let indicated: String = v["color_indicator"].as_array().into_iter().flatten()
            .filter_map(|c| c.as_str()).collect();
        let source = if indicated.is_empty() { s("mana_cost") } else { indicated };
        let mut lines = String::new();
        let mut depth = 0;
        for ch in s("oracle_text").chars() {
            match ch { '(' => depth += 1, ')' => depth -= 1, _ if depth == 0 => lines.push(ch), _ => {} }
        }
        Printed {
            card: card.to_string(), back, double,
            name: if back { s("name") } else { card.to_string() },
            supertypes, types,
            subtypes: after.split_whitespace().map(str::to_string).collect(),
            colors: Color::ALL.into_iter().filter(|c| source.chars().filter_map(color).any(|k| k == *c)).collect(),
            power: s("power").parse().ok(), toughness: s("toughness").parse().ok(),
            lines: lines.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect(),
        }
    };
    let pool: BTreeSet<&str> = reg().all_names().into_iter().collect();
    let mut all = Vec::new();
    for (name, card) in json["cards"].as_object().expect("a cards map") {
        if !pool.contains(name.as_str()) { continue; }
        let back = card.get("back_face").filter(|b| b.is_object());
        all.push(face(name, card, false, back.is_some()));
        all.extend(back.map(|b| face(name, b, true, true)));
    }
    all.sort_by(|a, b| (a.back, &a.name).cmp(&(b.back, &b.name)));
    all
}

/// Every creature face of the pool.
fn creatures() -> Vec<Printed> { faces().into_iter().filter(|f| f.is("Creature")).collect() }

// ---------------------------------------------------------------------------
// A game, played one decision at a time through the engine's loop.
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Game { state: GameState }

fn obj(id: ObjectId) -> Target { Target::Object(id) }

impl Game {
    /// Every pass is asked for, those the loop would make by itself too.
    fn new(step: Step, active: PlayerId) -> Self {
        let mut state = game_at_step(step, active);
        state.observe_every_submit = true;
        Self { state }
    }

    fn put(&mut self, name: &str, who: PlayerId) -> ObjectId { named_permanent(&mut self.state, reg(), name, who) }
    fn hand(&mut self, name: &str, who: PlayerId) -> ObjectId { spell_in_hand(&mut self.state, reg(), name, who) }
    fn library(&mut self, name: &str, who: PlayerId, n: usize) -> Vec<ObjectId> {
        let cards = stock_library_with(&mut self.state, reg(), who, name, n);
        let data = reg().card_data(reg().get_id_by_name(name).expect("a card")).expect("its data");
        for &card in &cards {
            let o = self.state.get_object_mut(card).expect("there");
            (o.name, o.power, o.toughness) = (name.to_string(), data.power, data.toughness);
        }
        cards
    }
    fn graveyard(&mut self, name: &str, who: PlayerId) -> ObjectId {
        named_card_in_graveyard(&mut self.state, reg(), name, who)
    }

    /// Both players have twelve of each kind of mana floating, which is
    /// theirs until the step ends.
    fn rich(&mut self) {
        for who in [P0, P1] {
            let pool = &mut self.state.get_player_mut(who).mana_pool;
            *pool = ManaPool::default();
            for m in [ManaType::White, ManaType::Blue, ManaType::Black, ManaType::Red, ManaType::Green, ManaType::Colorless] {
                pool.add(m, 12);
            }
        }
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
        engine::resume_game_loop(&mut self.state, reg(), |_, _, _| Action::AbandonGame);
    }

    /// `who` takes `action`, which must be offered to them now; the loop then
    /// runs to the next decision.
    fn act(&mut self, who: PlayerId, action: &Action) {
        self.go(who, action, |legal| legal.permits(action).then(|| action.clone()));
    }
    /// The same with the first action offered that is the one meant.
    fn act_on(&mut self, who: PlayerId, what: impl std::fmt::Debug, meant: impl Fn(&Action) -> bool) {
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

    fn legal(&self) -> LegalActions { engine::legal_actions(&self.state, reg()) }
    fn holder(&self) -> PlayerId {
        assert!(self.state.awaiting_action.is_none(), "a prompt is open: {:?}\n{}", self.state.awaiting_action, self.log());
        self.state.priority_player.expect("someone has priority")
    }
    fn pass(&mut self) { let p = self.holder(); self.act(p, &Action::PassPriority); }
    /// Bring priority to `who` within this round.
    fn give_priority(&mut self, who: PlayerId) {
        if self.holder() != who { self.pass(); }
        assert_eq!(self.holder(), who);
    }

    /// The top of the stack resolves, up to its first question: the players
    /// pass in succession.
    fn resolve_top(&mut self) {
        assert!(!self.state.stack.is_empty(), "nothing to resolve\n{}", self.log());
        self.both_pass();
    }
    /// The players pass in succession, up to a question asked.
    fn both_pass(&mut self) {
        self.holder();
        let mut first = true;
        engine::resume_game_loop(&mut self.state, reg(), |s, _, legal| {
            if !first && (s.awaiting_action.is_some() || s.consecutive_passes == 0) { return Action::AbandonGame; }
            first = false;
            assert!(legal.permits(&Action::PassPriority), "no pass offered; awaiting {:?}", s.awaiting_action);
            Action::PassPriority
        });
    }

    /// `who` casts `spell` at `targets`, as the engine offers it.
    fn cast(&mut self, who: PlayerId, spell: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        self.act_on(who, (self.state.obj_name(spell), targets),
            |a| matches!(a, Action::CastSpell { object_id, targets: t, .. } if *object_id == spell && t.as_slice() == targets));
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
        let (options, answer) = match self.prompt().1 {
            ResolutionChoiceKind::ChooseTarget { options, .. } => (options, ResolvedChoice::ChosenTarget(Some(obj(target)))),
            ResolutionChoiceKind::ChooseTargetSet { options, .. } => (options, ResolvedChoice::ChosenTargetSet(vec![obj(target)])),
            other => panic!("expected a target to choose, got {other:?}"),
        };
        assert!(options.contains(&obj(target)), "{target:?} not among {options:?}\n{}", self.log());
        self.answer(answer);
    }

    fn zone(&self, id: ObjectId) -> Option<Zone> { self.state.get_object(id).map(|o| o.zone) }
    fn there(&self, id: ObjectId) -> bool { self.zone(id) == Some(Zone::Battlefield) }
    fn name(&self, id: ObjectId) -> String { self.state.name_of(id, reg()) }
    fn log(&self) -> String {
        self.state.game_log.iter().rev().take(40).rev().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}

impl Game {
    /// `who` casts a card of this name, dealt to them for it, with all the
    /// mana there is.
    fn play(&mut self, who: PlayerId, name: &str, targets: &[Target]) -> ObjectId {
        let card = self.hand(name, who);
        self.rich();
        self.cast(who, card, targets);
        card
    }
    /// The same, and it resolves.
    fn play_through(&mut self, who: PlayerId, name: &str, targets: &[Target]) -> ObjectId {
        let card = self.play_up_to(who, name, targets);
        self.resolve_top();
        card
    }
    /// The same, up to where it is on top of the stack again, what its
    /// casting brought up done.
    fn play_up_to(&mut self, who: PlayerId, name: &str, targets: &[Target]) -> ObjectId {
        let card = self.play(who, name, targets);
        self.down_to(card);
        card
    }
    /// The stack comes down to where this spell is on top of it.
    fn down_to(&mut self, spell: ObjectId) {
        let at = self.state.stack.iter().position(|e| matches!(e, StackEntry::Spell(id) if *id == spell)).expect("cast");
        self.finish_to(at + 1);
    }
    /// `who` activates an ability of `source`, as the engine offers it.
    fn activate(&mut self, who: PlayerId, source: ObjectId, index: usize, targets: &[Target]) {
        self.give_priority(who);
        self.rich();
        self.act_on(who, (self.state.obj_name(source), index, targets), |a| matches!(a, Action::ActivateAbility { object_id, ability_index, targets: t, .. }
            if *object_id == source && *ability_index == index && t.as_slice() == targets));
    }
    /// The first answer the engine offers to the question asked, whatever
    /// it is.
    fn answer_somehow(&mut self) {
        let legal = self.legal();
        if let Some(prompt) = &legal.set_prompt {
            return self.act(prompt.player, &prompt.answer(prompt.options[..prompt.min].to_vec()));
        }
        use ResolutionChoiceKind as K;
        let (who, choice) = self.prompt();
        let first = legal.actions.iter().find_map(|a| match a { Action::ResolveChoice { choice } => Some(choice.clone()), _ => None });
        let choice = first.unwrap_or_else(|| match choice {
            // An X of two, of the mana floating.
            K::ChooseXFunding { .. } => ResolvedChoice::XFunding(FundingResponse { pool: [(ManaType::Colorless, 2)].into(), ..Default::default() }),
            K::ChooseTargetSet { options, min, .. } => ResolvedChoice::ChosenTargetSet(options[..min].to_vec()),
            K::ChooseObjectSet { options, min, .. } => ResolvedChoice::ChosenObjectSet(options[..min].to_vec()),
            K::ChooseExileFromGraveyard { options, min, .. } => ResolvedChoice::ChosenExileSet(options[..min].to_vec()),
            K::DividePermanentsIntoPiles { permanents, .. } => ResolvedChoice::ChosenSubset(permanents[..permanents.len() / 2].to_vec()),
            other => panic!("no answer to {other:?}"),
        });
        self.act(who, &Action::ResolveChoice { choice });
    }
    /// The stack empties; the order of triggers and whatever else is asked
    /// is answered in the first way offered.
    fn finish(&mut self) {
        while self.state.awaiting_action.is_some() || !self.state.stack.is_empty() {
            if self.state.awaiting_action.is_some() { self.answer_somehow(); } else { self.resolve_top(); }
        }
    }
    /// On to `step` of this turn or a later one, with these attackers and
    /// blocks where they are asked for; the stack empties on the way.
    fn advance(&mut self, step: Step, attackers: &[ObjectId], blocks: &[(ObjectId, ObjectId)]) {
        for _ in 0..200 {
            if self.state.step == step && self.state.awaiting_action.is_none() { return; }
            match &self.state.awaiting_action {
                Some(AwaitingAction::DeclareAttackers) => self.attack(attackers),
                Some(AwaitingAction::DeclareBlockers { .. }) => self.block(blocks),
                None => self.pass(),
                _ => self.answer_somehow(),
            }
        }
        panic!("never reached {step:?}\n{}", self.log());
    }
    fn attack(&mut self, attackers: &[ObjectId]) {
        let active = self.state.active_player;
        let defender = self.state.opponent(active);
        let Some(CombatPrompt::ChooseAttackers { eligible, .. }) = self.legal().combat_prompt else {
            panic!("no attack to declare: {:?}", self.state.awaiting_action) };
        for a in attackers { assert!(eligible.contains(a), "{} may not attack\n{}", self.name(*a), self.log()); }
        self.act(active, &Action::DeclareAttackers {
            attackers: attackers.iter().map(|&a| (a, defender)).collect(), planeswalker_attacks: vec![] });
    }
    /// The blocks a prompt to block allows: what may block, and what it may.
    fn may_block(&self) -> Vec<(ObjectId, ObjectId)> {
        let Some(CombatPrompt::ChooseBlockers { legal_blocks, min_blockers, .. }) = self.legal().combat_prompt else {
            panic!("no block to declare: {:?}", self.state.awaiting_action) };
        let pairs: Vec<(ObjectId, ObjectId)> = legal_blocks.iter().flat_map(|(&b, l)| l.iter().map(move |&a| (b, a))).collect();
        let many = |a: ObjectId| pairs.iter().filter(|p| p.1 == a).count();
        let mut out: Vec<(ObjectId, ObjectId)> = pairs.iter().copied()
            .filter(|&(_, a)| many(a) >= min_blockers.get(&a).map_or(1, |&m| m as usize)).collect();
        out.sort();
        out
    }
    fn block(&mut self, blocks: &[(ObjectId, ObjectId)]) {
        let may = self.may_block();
        for b in blocks { assert!(may.contains(b), "{} may not block {}\n{}", self.name(b.0), self.name(b.1), self.log()); }
        let defender = self.state.opponent(self.state.active_player);
        self.act(defender, &Action::DeclareBlockers { assignments: blocks.to_vec() });
    }

    fn pt(&self, id: ObjectId) -> (i32, i32) {
        (self.state.effective_power(id, reg()).expect("a creature"), self.state.effective_toughness(id, reg()).expect("a creature"))
    }
    fn life(&self, who: PlayerId) -> i32 { self.state.get_player(who).life }
    fn counters(&self, id: ObjectId, kind: CounterType) -> u32 { self.state.get_counter_count(id, kind) }
    /// Everything on the battlefield but `but`, by id, with its controller.
    fn field(&self) -> Vec<(ObjectId, PlayerId)> {
        self.state.objects_in_id_order().iter().filter(|o| o.zone == Zone::Battlefield).map(|o| (o.id, o.controller)).collect()
    }
    /// The object whose ability or trigger is on top of the stack.
    fn top_source(&self) -> ObjectId {
        match self.state.stack.last() {
            Some(StackEntry::Trigger(t)) => t.source.id,
            Some(StackEntry::Ability { source_id, .. }) => *source_id,
            other => panic!("no ability on top of the stack: {other:?}"),
        }
    }
    /// `who` casts Think Twice and counters it with Lost in the Mist, which
    /// returns `it` to its owner's hand: the one way the pool has of doing
    /// that at any time.
    fn mist(&mut self, who: PlayerId, it: ObjectId) {
        let thought = self.play_up_to(who, "Think Twice", &[]);
        let mist = self.play(who, "Lost in the Mist", &[]);
        self.choose(thought);
        self.choose(it);
        self.down_to(mist);
        self.resolve_top();
        assert_ne!(self.zone(it), Some(Zone::Battlefield), "{}", self.log());
    }
}
impl Game {
    /// The stack comes down to `height` entries.
    fn finish_to(&mut self, height: usize) {
        while self.state.stack.len() > height || self.state.awaiting_action.is_some() {
            if self.state.awaiting_action.is_some() { self.answer_somehow(); } else { self.resolve_top(); }
        }
    }
    /// Yes to a "you may", and the price of it paid; anything else in the
    /// first way offered.
    fn agree(&mut self) {
        let yes = self.legal().actions.into_iter().find_map(|a| match a {
            Action::ResolveChoice { choice } if matches!(choice, ResolvedChoice::YesNoDecision(true) | ResolvedChoice::PayDecision(true)) => Some(choice),
            _ => None,
        });
        match yes { Some(c) => self.answer(c), None => self.answer_somehow() }
    }
    /// An Aura or an Equipment of `who`'s, on `host`.
    fn put_on(&mut self, name: &str, who: PlayerId, host: ObjectId) -> ObjectId {
        let id = self.put(name, who);
        self.state.get_object_mut(id).expect("there").attached_to = Some(host);
        id
    }
    /// The stack empties, and to every "you may exile" and the like the
    /// answer is no.
    fn decline_all(&mut self) {
        while self.state.awaiting_action.is_some() || !self.state.stack.is_empty() {
            if self.state.awaiting_action.is_none() { self.resolve_top(); continue; }
            let no = self.legal().actions.into_iter().find_map(|a| match a {
                Action::ResolveChoice { choice } if matches!(choice, ResolvedChoice::ChosenTarget(None) | ResolvedChoice::YesNoDecision(false)) => Some(choice),
                _ => None,
            });
            match no { Some(c) => self.answer(c), None => self.answer_somehow() }
        }
    }
    /// The main phase it is now is `who`'s.
    fn turn_of(&mut self, who: PlayerId) {
        assert!(self.state.stack.is_empty() && self.state.awaiting_action.is_none());
        (self.state.active_player, self.state.priority_player, self.state.consecutive_passes) = (who, Some(who), 0);
    }
    /// `who` casts it in their own main phase, which it is now, and it
    /// resolves.
    fn play_on_their_turn(&mut self, who: PlayerId, name: &str) -> ObjectId {
        self.turn_of(who);
        self.play_through(who, name, &[])
    }
}

/// The board that a run of games begins from, played once: those of a range
/// that begin alike come one after the other.
struct Kept<K, V>(RefCell<Option<(K, V)>>);

impl<K: PartialEq, V: Clone> Kept<K, V> {
    fn new() -> Self { Self(RefCell::new(None)) }
    fn board(&self, key: K, play: impl FnOnce() -> V) -> V {
        let mut kept = self.0.borrow_mut();
        if kept.as_ref().is_none_or(|(k, _)| *k != key) { *kept = Some((key, play())); }
        kept.as_ref().expect("played").1.clone()
    }
}

// ---------------------------------------------------------------------------
// The same game with the card, a token copy of it, and an Evil Twin of it.
// ---------------------------------------------------------------------------

/// What the subject of a game is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Form {
    /// The card itself, put onto the battlefield by Unburial Rites.
    Card,
    /// A token copy of it, created by Cackling Counterpart.
    Token,
    /// An Evil Twin that entered as a copy of it.
    Twin,
}
const FORMS: [Form; 3] = [Form::Card, Form::Token, Form::Twin];

/// One of the three games: the board is the same in each, piece for piece,
/// but for the subject and the card that made it.
#[derive(Clone)]
struct Seat {
    g: Game,
    form: Form,
    /// The subject, a permanent of P0's.
    s: ObjectId,
    /// The card it is a copy of, beside it as it enters.
    original: ObjectId,
    /// The pieces of the board, in the order they were put there.
    pieces: Vec<ObjectId>,
    /// The first id the game gives out once the subject is there.
    base: u64,
    /// Lines of the log before the subject was there.
    logged: usize,
}

impl Seat {
    /// What an object is called in all three games.
    fn label(&self, id: ObjectId) -> String {
        if id == self.s { return "the subject".into(); }
        if id == self.original { return "the original".into(); }
        if let Some(at) = self.pieces.iter().position(|&p| p == id) { return format!("piece {at}"); }
        if id.0 >= self.base { return format!("new {}", id.0 - self.base); }
        "the card that made it".into()
    }
    fn at(&self, t: &Target) -> String {
        match t {
            Target::Object(id) => self.label(*id),
            Target::Player(p) => format!("p{}", p.0),
            Target::Illegal => "nothing".into(),
        }
    }
    /// The text with each "#12" of it said as what it is in all three games,
    /// and the subject's own name as it is.
    fn said(&self, text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(at) = rest.find('#') {
            out.push_str(&rest[..at]);
            let digits: String = rest[at + 1..].chars().take_while(char::is_ascii_digit).collect();
            match digits.parse() {
                Ok(id) => out.push_str(&self.label(ObjectId(id))),
                Err(_) => out.push('#'),
            }
            rest = &rest[at + 1 + digits.len()..];
        }
        out + rest
    }

    /// Everything of a permanent a player can see: what it is, and what has
    /// happened to it.
    fn looks(&self, id: ObjectId) -> String {
        let (s, r) = (&self.g.state, reg());
        let mut colors = s.colors_of(id, r);
        colors.sort_by_key(|c| Color::ALL.iter().position(|k| k == c));
        let mut subtypes = s.subtypes_of(id, r);
        subtypes.sort();
        let keywords = s.keywords_among(id, &Keyword::ALL, r);
        format!("{} {:?}/{:?} {colors:?} {:?} {subtypes:?} {keywords:?} {:?} {:?}",
            s.name_of(id, r), s.effective_power(id, r), s.effective_toughness(id, r), s.card_types_of(id, r),
            s.protections_of(id, r), s.restrictions_of(id, r))
    }
    fn state_of(&self, id: ObjectId) -> String {
        let s = &self.g.state;
        let o = s.get_object(id).expect("there");
        let counters: Vec<String> = o.counters.iter().filter(|(_, &n)| n > 0).map(|(k, n)| format!("{n} {k}")).collect();
        format!("p{} of p{} {}{} damage {} {counters:?} shields {} on {:?} {:?}",
            o.controller.0, o.owner.0, if o.tapped { "tapped" } else { "untapped" },
            if s.has_summoning_sickness(id, reg()) { " sick" } else { "" }, o.damage_marked, o.regeneration_shields,
            o.attached_to.map(|h| self.label(h)), o.attached_to_player)
    }
    /// An action as it is in all three games; `None` for one that is not: of
    /// the ability the copy effect of the Evil Twin gives it, which it alone
    /// has (CR 707.9a), and of the card in another zone.
    fn action(&self, a: &Action) -> Option<String> {
        let mut plan = Vec::new();
        Some(match a {
            Action::ActivateAbility { object_id, source_card_id, .. }
                if self.form == Form::Twin && *object_id == self.s && *source_card_id == reg().get_id_by_name("Evil Twin") => return None,
            Action::ActivateAbility { object_id, ability_index, targets, tap_plan, sacrifice, x_value, source_card_id } => {
                plan.extend(tap_plan.iter().map(|&(i, n)| (self.label(i), n)));
                format!("activate {ability_index} of {} at {:?} plan {plan:?} sacrificing {:?} x {x_value:?} of {}",
                    self.label(*object_id), targets.iter().map(|t| self.at(t)).collect::<Vec<_>>(), sacrifice.map(|i| self.label(i)),
                    source_card_id.map_or(String::new(), |c| reg().card_data(c).expect("a card").name))
            }
            Action::ActivateManaAbility { object_id, ability_index } => format!("mana {ability_index} of {}", self.label(*object_id)),
            // From another zone the card is cast, which a token is not one of
            // and an Evil Twin is another.
            Action::CastSpell { object_id, .. } if *object_id == self.s => return None,
            Action::CastSpell { object_id, targets, sacrifice, exile_count, exile_ids, alternative_cost, tap_plan } => {
                plan.extend(tap_plan.iter().map(|&(i, n)| (self.label(i), n)));
                format!("cast {} at {:?} sacrificing {:?} exiling {exile_count:?} {:?} for {alternative_cost:?} plan {plan:?}",
                    self.label(*object_id), targets.iter().map(|t| self.at(t)).collect::<Vec<_>>(), sacrifice.map(|i| self.label(i)),
                    exile_ids.iter().map(|&i| self.label(i)).collect::<Vec<_>>())
            }
            Action::ActivateLoyaltyAbility { object_id, ability_index, targets } =>
                format!("loyalty {ability_index} of {} at {:?}", self.label(*object_id), targets.iter().map(|t| self.at(t)).collect::<Vec<_>>()),
            Action::PlayLand { object_id } => format!("play {}", self.label(*object_id)),
            other => format!("{other:?}"),
        })
    }

    /// The question asked now, and its answers as the engine offers them,
    /// each with what it is in all three games.
    fn answers(&self) -> Option<(String, Vec<(String, ResolvedChoice)>)> {
        let Some(AwaitingAction::ResolutionChoice { player, choice, .. }) = &self.g.state.awaiting_action else { return None };
        use ResolutionChoiceKind as K;
        let what = match choice {
            // The creatures a "tap two untapped creatures you control" taps:
            // every set of as many.
            K::ChooseObjectSet { description, options, min, max, .. } if min == max => {
                let sets = (0..1_u32 << options.len()).filter(|set| set.count_ones() as usize == *min)
                    .map(|set| options.iter().enumerate().filter(|(i, _)| set >> i & 1 == 1).map(|(_, &id)| id).collect::<Vec<_>>());
                return Some((format!("p{}: {}", player.0, self.said(description)), sets.map(|set| (
                    set.iter().map(|&i| self.label(i)).collect::<Vec<_>>().join(" and "), ResolvedChoice::ChosenObjectSet(set))).collect()));
            }
            K::ChooseTarget { description, .. } | K::YesNo { description, .. } | K::PayOrNot { description, .. }
            | K::ChooseCardFromHand { description, .. } | K::ChooseFromLibrary { description, .. }
            | K::ChooseTriggerOrder { description, .. } | K::AssignCombatDamage { description, .. }
            | K::ChooseDamageEffect { description, .. } => description,
            other => panic!("a question no ability of a creature asks: {other:?}\n{}", self.g.log()),
        };
        let all: Vec<_> = self.g.legal().actions.into_iter().filter_map(|a| match a {
            Action::ResolveChoice { choice } => Some((match &choice {
                ResolvedChoice::ChosenTarget(Some(t)) => self.at(t),
                ResolvedChoice::ChosenCard(id) => self.label(*id),
                ResolvedChoice::ChosenIndex(i, text) => format!("{i} {}", self.said(text)),
                other => format!("{other:?}"),
            }, choice)),
            _ => None,
        }).collect();
        assert!(!all.is_empty(), "no answer to {choice:?}");
        Some((format!("p{}: {}", player.0, self.said(what)), all))
    }

    /// Where everything is and what has happened to it, and nothing of what
    /// any of it is.
    fn facts(&self) -> Vec<String> {
        let s = &self.g.state;
        let mut out: Vec<String> = s.objects_in_id_order().iter().filter(|o| self.label(o.id) != "the card that made it")
            .map(|o| format!("{} {:?} {}", self.label(o.id), o.zone, self.state_of(o.id))).collect();
        out.extend(s.players.iter().map(|p| format!("p{} life {} library {}", p.id.0, p.life, p.library_order.len())));
        out.push(format!("{:?} {}", s.step, s.stack.len()));
        out
    }

    /// Everything either player could see, in words that are the same in all
    /// three games when the games are.
    fn whole(&self) -> Vec<String> {
        let s = &self.g.state;
        let mut out = vec![format!("turn {} of p{} {:?}, priority {:?}, a creature died {}, spells {:?} {:?}, rng {}",
            s.turn_number, s.active_player.0, s.step, s.priority_player, s.creature_died_this_turn,
            s.num_spells_cast_this_turn, s.num_spells_cast_last_turn, s.rng_state)];
        for p in &s.players {
            let of = |z: Zone| s.objects_in_zone(z, p.id).iter().filter(|o| o.id != self.s && self.label(o.id) != "the card that made it")
                .map(|o| format!("{} ({})", self.label(o.id), o.name)).collect::<Vec<_>>();
            out.push(format!("p{} life {} pool {:?} hand {:?} library {:?} graveyard {:?} exile {:?}", p.id.0, p.life, p.mana_pool,
                of(Zone::Hand), p.library_order.iter().filter(|&&i| i != self.s).map(|&i| self.label(i)).collect::<Vec<_>>(),
                of(Zone::Graveyard), of(Zone::Exile)));
        }
        for o in s.objects_in_id_order() {
            if o.zone == Zone::Battlefield && o.id != self.s {
                out.push(format!("{}: {} | {}", self.label(o.id), self.looks(o.id), self.state_of(o.id)));
            }
        }
        out.push(if self.g.there(self.s) { format!("the subject: {} | {}", self.looks(self.s), self.state_of(self.s)) }
            else { "the subject is gone".into() });
        for entry in &s.stack {
            out.push(match entry {
                StackEntry::Spell(id) => format!("stack: {} at {:?}", self.label(*id),
                    s.get_object(*id).expect("there").targets.iter().map(|t| self.at(t)).collect::<Vec<_>>()),
                StackEntry::Trigger(t) => format!("stack: {} of {}, p{}'s, for {:?} at {:?}", t.source.description, self.label(t.source.id),
                    t.source.controller.0, t.event.kind(), t.source.chosen_targets.iter().map(|t| self.at(t)).collect::<Vec<_>>()),
                StackEntry::Ability { source_id, ability_index, targets, activator, x_value, sacrificed, sacrificed_toughness, .. } =>
                    format!("stack: ability {ability_index} of {}, p{}'s, at {:?} x {x_value:?} for {:?} {sacrificed_toughness:?}",
                        self.label(*source_id), activator.0, targets.iter().map(|t| self.at(t)).collect::<Vec<_>>(), sacrificed.map(|i| self.label(i))),
            });
        }
        if let Some(c) = &s.combat {
            let mut attackers: Vec<String> = c.attackers.iter().map(|(a, d)| format!("{} attacks {d:?}, blocked {} by {:?}", self.label(*a),
                c.blocked_attackers.contains(a),
                c.blocker_assignments.get(a).into_iter().flatten().map(|&b| self.label(b)).collect::<Vec<_>>())).collect();
            attackers.sort();
            out.extend(attackers);
        }
        match (self.answers(), &s.awaiting_action) {
            (Some((what, all)), _) => out.push(format!("asked {what}: {:?}", all.iter().map(|(l, _)| l).collect::<Vec<_>>())),
            (None, Some(other)) => out.push(format!("asked {other:?}")),
            (None, None) => {
                let mut offered: Vec<String> = self.g.legal().actions.iter().filter_map(|a| self.action(a)).collect();
                offered.sort();
                out.extend(offered.into_iter().map(|a| format!("offered: {a}")));
            }
        }
        // The exile of what died is seen where that is played.
        out.extend(s.game_log[self.logged..].iter().filter(|l| l.level >= LogLevel::Info && !l.message.ends_with("exiled on death")).map(|l| format!("log: {}", self.said(&l.message))));
        out
    }
}

/// The first line two lists differ in, for a failure to say.
fn first_difference(a: &[String], b: &[String]) -> Option<String> {
    (0..a.len().max(b.len())).find(|&i| a.get(i) != b.get(i))
        .map(|i| format!("\n  {}\n  {}", a.get(i).map_or("(nothing)", |s| s), b.get(i).map_or("(nothing)", |s| s)))
}

/// The three games with `face` as the subject and the board around it, as
/// the subject has entered and nothing of its entering has resolved; a
/// creature having died that turn if `died`.
fn seats(face: &Printed, died: bool) -> Vec<Seat> {
    FORMS.iter().map(|&form| {
        let mut g = Game::new(Step::PrecombatMain, P0);
        let pieces = board(&mut g);
        let original = g.put(&face.card, P0);
        if face.back { mtg_engine::cards::helpers::transform_quietly(&mut g.state, original, reg()); }
        // The card is in the graveyard in all three as the subject enters,
        // for those that count the cards there.
        let card = g.graveyard(&face.card, P0);
        let (maker, target) = match form {
            Form::Card => (g.graveyard("Unburial Rites", P0), Some(card)),
            Form::Token => (g.graveyard("Cackling Counterpart", P0), Some(original)),
            Form::Twin => (g.hand("Evil Twin", P0), None),
        };
        g.rich();
        g.start();
        g.state.creature_died_this_turn = died;
        g.cast(P0, maker, &target.map(obj).into_iter().collect::<Vec<_>>());
        g.down_to(maker);
        g.resolve_top();
        let s = match form {
            Form::Card => card,
            Form::Token => ObjectId(g.state.next_object_id - 1),
            Form::Twin => { g.choose(original); maker }
        };
        assert!(g.there(s), "{form:?} of {}: not there\n{}", face.name, g.log());
        if form != Form::Card { g.state.cease_to_exist(card); }
        else if face.back { mtg_engine::cards::helpers::transform_quietly(&mut g.state, s, reg()); }
        // What the casting of a sorcery or an instant brought up for the
        // original.
        g.state.until_end_of_turn.clear();
        let base = g.state.next_object_id;
        let logged = g.state.game_log.len();
        g.rich();
        Seat { g, form, s, original, pieces, base, logged }
    }).collect()
}

/// The board around the subject: a Human, a Vampire and another creature of
/// P0's, with an anthem that keeps a creature of no toughness of its own
/// there; a flier, a Vampire and a big creature of P1's; and cards for every
/// ability that looks for one in a graveyard or a library.
fn board(g: &mut Game) -> Vec<ObjectId> {
    let mut p: Vec<ObjectId> = [("Village Bell-Ringer", P0), ("Markov Patrician", P0), ("Grizzly Bears", P0), ("Glorious Anthem", P0),
        ("Chapel Geist", P1), ("Vampire Interloper", P1), ("Kalonian Tusker", P1)].iter().map(|&(name, who)| g.put(name, who)).collect();
    for name in ["Diregraf Ghoul", "Moon Heron", "Voiceless Spirit", "Think Twice", "Divination"] { p.push(g.graveyard(name, P0)); }
    for name in ["Forest", "Riot Devils", "Island", "Curse of Death's Hold", "Goblin Piker", "Forest", "Forest"] { p.extend(g.library(name, P0, 1)); }
    for name in ["Goblin Piker", "Forest", "Riot Devils", "Forest", "Forest", "Forest"] { p.extend(g.library(name, P1, 1)); }
    p
}
const HUMAN: usize = 0;
const VAMPIRE: usize = 1;
const BEARS: usize = 2;
const GEIST: usize = 4;
const TUSKER: usize = 6;

/// The three games, played in step.
#[derive(Clone)]
struct Side {
    face: Printed,
    seats: Vec<Seat>,
    /// The times each subject had turned over as the games began.
    turned: Vec<u32>,
    /// The abilities of the subject that went on the stack.
    raised: BTreeSet<String>,
}

impl Side {
    fn turns(s: &Seat) -> u32 { s.g.state.get_object(s.s).map_or(0, |o| o.transforms) }

    /// The three games look the same, but where one is of two faces and has
    /// turned over: the Evil Twin has one, so that nothing happens to it
    /// (CR 701.27d, 707.8), and its game is held to that and ends.
    fn same(&mut self, when: &str) {
        for entry in &self.seats[0].g.state.stack {
            match entry {
                StackEntry::Trigger(t) if t.source.id == self.seats[0].s => { self.raised.insert(format!("{:?} {}", t.event.kind(), t.source.description)); }
                StackEntry::Ability { source_id, ability_index, .. } if *source_id == self.seats[0].s => { self.raised.insert(format!("activated {ability_index}")); }
                _ => {}
            }
        }
        let turned: Vec<u32> = self.seats.iter().zip(&self.turned).map(|(s, &t)| Self::turns(s) - t).collect();
        if self.seats.len() == 3 && turned[0] != turned[2] {
            assert_eq!((turned[1], turned[2]), (turned[0], 0), "{} {when}", self.face.name);
            let twin = &self.seats[2];
            assert_eq!(twin.g.name(twin.s), self.face.name, "{when}: an Evil Twin has one face\n{}", twin.g.log());
            assert_eq!(twin.facts(), self.seats[0].facts(), "{} {when}", self.face.name);
            self.seats.truncate(2);
        }
        let whole = self.seats[0].whole();
        for s in &self.seats[1..] {
            if let Some(d) = first_difference(&whole, &s.whole()) {
                panic!("{} as {:?}, {when}:{d}\n--- the card's game\n{}\n--- this one\n{}", self.face.name, s.form, self.seats[0].g.log(), s.g.log());
            }
        }
    }
    fn first(&self) -> &Game { &self.seats[0].g }
    fn all(&mut self, f: impl Fn(&mut Seat)) { for s in &mut self.seats { f(s); } }

    /// Answer the question asked with the answer at `at`.
    fn answer(&mut self, at: usize) {
        self.all(|s| { let a = s.answers().expect("asked").1[at].1.clone(); s.g.answer(a); });
    }
    /// The stack empties, every question on the way answered each way, but
    /// for the division of combat damage: the first and the last way offered.
    fn settle(&mut self, e: &mut Every) {
        loop {
            self.same("as it is played");
            if let Some((_, answers)) = self.seats[0].answers() {
                let divided = matches!(&self.first().state.awaiting_action, Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::AssignCombatDamage { .. }, .. }));
                let at = if divided && answers.len() > 1 { e.one(&[0, answers.len() - 1]) } else { e.of(answers.len()) };
                self.answer(at);
            } else if self.first().state.awaiting_action.is_none() && !self.first().state.stack.is_empty() && !self.first().state.is_game_over() {
                self.all(|s| s.g.resolve_top());
            } else {
                return;
            }
        }
    }
    /// The same, with the opponent's Vampire Interloper chosen, which no game
    /// uses, or the first answer that is not the subject or the card it
    /// copies, and of two legends the subject kept: what its entering does
    /// where that is not what is played.
    fn settle_somehow(&mut self) {
        loop {
            if let Some((what, answers)) = self.seats[0].answers() {
                let legend = what.contains("Legend rule");
                let at = answers.iter().position(|(l, _)| l == if legend { "the subject" } else { "piece 5" })
                    .or_else(|| answers.iter().position(|(l, _)| l != "the original" && l != "the subject"));
                self.answer(at.unwrap_or(0));
            } else if !self.first().state.stack.is_empty() {
                self.all(|s| s.g.resolve_top());
            } else {
                return;
            }
        }
    }

    /// The board as it stands, at `step` of a turn of `active`'s: the turn's
    /// records empty, no mana floating, nobody new or tapped on the
    /// battlefield.
    fn position(&mut self, step: Step, active: PlayerId) {
        self.all(|s| {
            let st = &mut s.g.state;
            st.turn_number += 2;
            (st.step, st.active_player, st.priority_player, st.consecutive_passes) = (step, active, Some(active), 0);
            st.num_spells_cast_this_turn.clear();
            st.num_spells_cast_last_turn.clear();
            st.creature_died_this_turn = false;
            st.until_end_of_turn.clear();
            st.combat = None;
            for who in [P0, P1] { st.get_player_mut(who).mana_pool = ManaPool::default(); }
            for o in st.all_ids_in_zone(Zone::Battlefield, |_| true) {
                let o = st.get_object_mut(o).expect("there");
                (o.summoning_sick, o.tapped) = (false, false);
            }
            st.forget_events();
            s.logged = s.g.state.game_log.len();
            s.g.settle();
        });
        self.turned = self.seats.iter().map(Self::turns).collect();
    }

    /// `who` casts a card of this name at the piece of the board, if it has
    /// a target, for mana that is there for it.
    fn cast(&mut self, who: PlayerId, name: &str, at: Option<&dyn Fn(&Seat) -> Target>) {
        self.all(|s| {
            let pools = [P0, P1].map(|p| s.g.state.get_player(p).mana_pool.clone());
            let spell = s.g.hand(name, who);
            s.g.rich();
            let targets: Vec<Target> = at.iter().map(|f| f(s)).collect();
            s.g.cast(who, spell, &targets);
            for (p, pool) in [P0, P1].into_iter().zip(pools) { s.g.state.get_player_mut(p).mana_pool = pool; }
        });
    }

    /// On through the turn until `step` of a turn of `active`'s has begun
    /// and what it brought up is done, attacking and blocking as said.
    fn on_to(&mut self, step: Step, active: PlayerId, attack: &dyn Fn(&Seat) -> Vec<ObjectId>, block: &dyn Fn(&Seat, ObjectId) -> Vec<ObjectId>, e: &mut Every) {
        let mut seen = None;
        for _ in 0..80 {
            // One look at each step, and at everything that happens in it.
            let st = &self.first().state;
            if seen != Some((st.turn_number, st.step)) || !st.stack.is_empty() || st.awaiting_action.is_some() { self.settle(e); }
            let st = &self.first().state;
            seen = Some((st.turn_number, st.step));
            if st.is_game_over() || (st.step == step && st.active_player == active) { return; }
            match &st.awaiting_action {
                Some(AwaitingAction::DeclareAttackers) => self.all(|s| {
                    let Some(CombatPrompt::ChooseAttackers { eligible, must_attack, defending_player, .. }) = s.g.legal().combat_prompt else { panic!("no attack to declare") };
                    let mut attackers = attack(s);
                    attackers.extend(must_attack.iter().filter(|m| !attack(s).contains(m)));
                    attackers.retain(|a| eligible.contains(a));
                    let who = s.g.state.active_player;
                    s.g.act(who, &Action::DeclareAttackers { attackers: attackers.into_iter().map(|a| (a, defending_player)).collect(), planeswalker_attacks: vec![] });
                }),
                Some(AwaitingAction::DeclareBlockers { defending_player }) => { let who = *defending_player; self.all(|s| {
                    let Some(CombatPrompt::ChooseBlockers { attackers, legal_blocks, min_blockers, .. }) = s.g.legal().combat_prompt else { panic!("no block to declare") };
                    let mut assignments = Vec::new();
                    let mut order = attackers.clone();
                    order.sort();
                    for a in order {
                        let blockers: Vec<ObjectId> = block(s, a).into_iter().filter(|b| legal_blocks.get(b).is_some_and(|l| l.contains(&a))
                            && assignments.iter().all(|(other, _)| other != b)).collect();
                        if blockers.len() >= min_blockers.get(&a).map_or(1, |&m| m as usize) { assignments.extend(blockers.into_iter().map(|b| (b, a))); }
                    }
                    s.g.act(who, &Action::DeclareBlockers { assignments });
                }); }
                Some(AwaitingAction::DiscardToHandSize { discard_count, .. }) => { let n = *discard_count; self.all(|s| {
                    let prompt = s.g.legal().set_prompt.expect("cards to discard");
                    let who = prompt.player;
                    s.g.act(who, &prompt.answer(prompt.options[..n].to_vec()));
                }); }
                None => self.all(|s| s.g.both_pass()),
                other => panic!("on the way to {step:?}: {other:?}"),
            }
        }
        panic!("{}: never reached {step:?}\n{}", self.face.name, self.first().log());
    }
}

/// The games of `face`, its entering done with and what it is a copy of
/// gone, as though that had never been.
fn settled(face: &Printed) -> Side {
    let mut side = entering(face, false);
    side.settle_somehow();
    side.all(|s| { let o = s.original; s.g.state.cease_to_exist(o); s.g.state.ceased_tokens.clear(); });
    side
}

fn entering(face: &Printed, died: bool) -> Side {
    let seats = seats(face, died);
    let turned = seats.iter().map(Side::turns).collect();
    Side { face: face.clone(), seats, turned, raised: BTreeSet::new() }
}

/// What happens around the subject, each a family of games.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Event { Upkeep, Attack, AttackBeside, StaysHome, Block, AnotherDies, ItDies, ItLeaves, Cast, AnotherEnters, Mill }

impl Event {
    /// Whether an ability that begins like this triggers in such games.
    fn brings_up(self, line: &str) -> bool {
        let when = line.split(',').next().expect("a condition");
        let any = |w: &[&str]| w.iter().any(|w| when.contains(w));
        match self {
            Self::Upkeep => any(&["upkeep"]),
            Self::Attack | Self::AttackBeside => any(&["attacks", "becomes blocked", "deals combat damage", "dealt damage by this creature"]),
            Self::StaysHome => any(&["end step"]),
            Self::Block => any(&["blocks"]),
            Self::AnotherDies => any(&["another creature", "a creature dies", "another Human creature dies"]) && any(&["dies"]),
            Self::ItDies => any(&["this creature dies"]),
            Self::ItLeaves => any(&["leaves the battlefield"]),
            Self::Cast => any(&["cast"]),
            Self::AnotherEnters => any(&["you control enters", "you control with power 2 or less enters"]),
            Self::Mill => any(&["library"]),
        }
    }
}

fn event(what: Event, side: &mut Side, e: &mut Every) {
    let nobody = |_: &Seat| Vec::new();
    let no_block = |_: &Seat, _: ObjectId| Vec::new();
    let main = |side: &mut Side| side.position(Step::PrecombatMain, P0);
    match what {
        Event::Upkeep => {
            let whose = e.one(&[P0, P1]);
            let before = if whose == P0 { P1 } else { P0 };
            side.position(Step::EndStep, before);
            if e.yes() { for _ in 0..2 { side.cast(before, "Giant Growth", Some(&|s| obj(s.pieces[TUSKER]))); side.settle(e); } }
            side.on_to(Step::Draw, whose, &nobody, &no_block, e);
        }
        Event::Attack | Event::AttackBeside => {
            side.position(Step::BeginCombat, P0);
            let (both, blocked) = (what == Event::AttackBeside, e.yes());
            side.on_to(Step::PostcombatMain, P0, &|s| if both { vec![s.s, s.pieces[VAMPIRE]] } else { vec![s.s] },
                &|s, a| if blocked && a == s.s { vec![s.pieces[TUSKER], s.pieces[GEIST]] } else { Vec::new() }, e);
        }
        Event::StaysHome => {
            main(side);
            if e.yes() { side.cast(P1, "Doom Blade", Some(&|s| obj(s.pieces[BEARS]))); side.settle(e); }
            side.on_to(Step::Upkeep, P1, &nobody, &no_block, e);
        }
        Event::Block => {
            side.position(Step::BeginCombat, P1);
            side.on_to(Step::PostcombatMain, P1, &|s| vec![s.pieces[TUSKER]], &|s, _| vec![s.s], e);
        }
        Event::AnotherDies => {
            let which = e.one(&[HUMAN, BEARS, GEIST]);
            main(side);
            side.cast(P1, "Doom Blade", Some(&|s| obj(s.pieces[which])));
            side.settle(e);
        }
        Event::ItDies => {
            main(side);
            side.all(|s| {
                let reap = s.g.hand("Altar's Reap", P0);
                s.g.rich();
                let it = s.s;
                s.g.act_on(P0, "sacrificing the subject", |a| matches!(a, Action::CastSpell { object_id, sacrifice, .. } if *object_id == reap && *sacrifice == Some(it)));
            });
            side.settle(e);
            // An ability that says so has exiled what died, but for a token,
            // which has ceased to exist (CR 111.7).
            let zone = if side.face.lines.iter().any(|l| l.contains("dies, exile it")) { Zone::Exile } else { Zone::Graveyard };
            for s in &side.seats { assert_eq!(s.g.zone(s.s), (s.form != Form::Token).then_some(zone), "{:?} of {}\n{}", s.form, side.face.name, s.g.log()); }
        }
        Event::ItLeaves => {
            main(side);
            side.cast(P0, "Silent Departure", Some(&|s| obj(s.s)));
            side.settle(e);
        }
        Event::Cast => { main(side); side.cast(P0, "Think Twice", None); side.settle(e); }
        Event::AnotherEnters => {
            let name = e.one(&["Doomed Traveler", "Midnight Haunting"]);
            main(side);
            side.cast(P0, name, None);
            side.settle(e);
        }
        Event::Mill => { main(side); side.cast(P0, "Dream Twist", Some(&|_| Target::Player(P1))); side.settle(e); }
    }
}

/// Whether the games of `face` can be put side by side: those of the two
/// cards that are copies of something else as they enter are played on their
/// own.
fn plain(face: &Printed) -> bool { !["Evil Twin", "Essence of the Wild"].contains(&face.name.as_str()) }

/// Play `what` with every creature of the pool as the subject, and see that
/// each ability of its that such games bring up was brought up.
fn each_as_well_as_a_copy(what: Event, range: &str) {
    let starts: Vec<Side> = creatures().iter().filter(|f| plain(f)).map(settled).collect();
    let raised: RefCell<BTreeMap<String, BTreeSet<String>>> = RefCell::default();
    every(range, |e| {
        let mut side = starts[e.of(starts.len())].clone();
        event(what, &mut side, e);
        raised.borrow_mut().entry(side.face.name.clone()).or_default().extend(side.raised);
    });
    let raised = raised.into_inner();
    let mut missing = Vec::new();
    for side in &starts {
        let due = side.face.triggered().iter().filter(|l| what.brings_up(l)).count();
        let were = raised.get(&side.face.name).map_or(0, BTreeSet::len);
        if were < due { missing.push(format!("{}: {were} of {due}: {:?}", side.face.name, side.face.triggered())); }
    }
    assert!(missing.is_empty(), "abilities these games did not bring up:\n{}", missing.join("\n"));
}

const SUBJECTS: &str = "each creature of the pool but Evil Twin and Essence of the Wild, each double-faced one with either face up, the first player's, as the card, as a token copy of Cackling Counterpart and as an Evil Twin, side by side; ";

#[test]
fn a_copy_does_what_the_card_does_as_an_upkeep_begins() {
    each_as_well_as_a_copy(Event::Upkeep, &format!("{SUBJECTS}either player's upkeep after a turn of no spell or of two, every answer to all that is asked"));
}
#[test]
fn a_copy_does_what_the_card_does_as_it_attacks_alone() {
    each_as_well_as_a_copy(Event::Attack, &format!("{SUBJECTS}it attacks alone, unblocked or blocked by two creatures if they may, to the end of combat; every answer to all that is asked, and of the ways to divide its combat damage the first and the last offered"));
}
#[test]
fn a_copy_does_what_the_card_does_as_it_attacks_beside_another() {
    each_as_well_as_a_copy(Event::AttackBeside, &format!("{SUBJECTS}it attacks beside a Vampire, unblocked or blocked by two creatures if they may, to the end of combat; every answer to all that is asked, and of the ways to divide its combat damage the first and the last offered"));
}
#[test]
fn a_copy_does_what_the_card_does_as_a_turn_ends() {
    each_as_well_as_a_copy(Event::StaysHome, &format!("{SUBJECTS}a turn in which it stays at home and a creature died or none did, to its end, every answer to all that is asked"));
}
#[test]
fn a_copy_does_what_the_card_does_as_it_blocks() {
    each_as_well_as_a_copy(Event::Block, &format!("{SUBJECTS}it blocks if it may, to the end of combat, every answer to all that is asked"));
}
#[test]
fn a_copy_does_what_the_card_does_as_another_creature_dies() {
    each_as_well_as_a_copy(Event::AnotherDies, &format!("{SUBJECTS}a Human of its controller's dies, another creature of theirs or one of the opponent's, every answer to all that is asked"));
}
#[test]
fn a_copy_does_what_the_card_does_as_it_dies() {
    each_as_well_as_a_copy(Event::ItDies, &format!("{SUBJECTS}its controller sacrifices it, every answer to all that is asked"));
}
#[test]
fn a_copy_does_what_the_card_does_as_it_leaves() {
    each_as_well_as_a_copy(Event::ItLeaves, &format!("{SUBJECTS}it is returned to its owner's hand, every answer to all that is asked"));
}
#[test]
fn a_copy_does_what_the_card_does_as_a_spell_is_cast() {
    each_as_well_as_a_copy(Event::Cast, &format!("{SUBJECTS}its controller casts an instant, every answer to all that is asked"));
}
#[test]
fn a_copy_does_what_the_card_does_as_another_creature_enters() {
    each_as_well_as_a_copy(Event::AnotherEnters, &format!("{SUBJECTS}a Human card enters under its controller's control or two tokens do, every answer to all that is asked"));
}
#[test]
fn a_copy_does_what_the_card_does_as_the_opponent_mills() {
    each_as_well_as_a_copy(Event::Mill, &format!("{SUBJECTS}the opponent mills three cards, a creature card among them, every answer to all that is asked"));
}

#[test]
fn a_copy_does_what_the_card_does_as_it_enters() {
    let faces: Vec<Printed> = creatures().into_iter().filter(plain).collect();
    let raised: RefCell<BTreeMap<String, BTreeSet<String>>> = RefCell::default();
    every(&format!("{SUBJECTS}it enters with a creature dead that turn or none, every answer to all that is asked"), |e| {
        let mut side = entering(&faces[e.of(faces.len())], e.yes());
        side.settle(e);
        raised.borrow_mut().entry(side.face.name.clone()).or_default().extend(side.raised);
    });
    // Every ability that begins "when this enters" is among what was raised,
    // and every triggered ability of the pool is of one of these families.
    let raised = raised.into_inner();
    let mut missing = Vec::new();
    let families = [Event::Upkeep, Event::Attack, Event::StaysHome, Event::Block, Event::AnotherDies, Event::ItDies, Event::ItLeaves, Event::Cast, Event::AnotherEnters, Event::Mill];
    for f in &faces {
        let short = f.name.split(',').next().unwrap();
        for l in f.triggered() {
            let enters = l.starts_with("When this creature enters") || l.starts_with(&format!("When {short} enters"));
            if if enters { !f.back && raised[&f.name].is_empty() } else { !families.iter().any(|w| w.brings_up(l)) } { missing.push(format!("{}: {l}", f.name)); }
        }
    }
    assert!(missing.is_empty(), "abilities no game here brings up:\n{}", missing.join("\n"));
}

#[test]
fn a_copy_has_the_activated_abilities_of_the_card_and_they_do_the_same() {
    let starts: Vec<Side> = creatures().iter().filter(|f| plain(f) && !f.activated().is_empty() && f.name != "Mirror-Mad Phantasm").map(|f| {
        let mut side = settled(f);
        // Five Vampires for a Bloodline Keeper, a counter for a Mikaeus to
        // remove, and a creature dead that turn for a Skirsdag High Priest.
        if f.name == "Bloodline Keeper" { side.all(|s| for _ in 0..4 { let v = s.g.put("Vampire Interloper", P0); s.pieces.push(v); }); }
        if f.name == "Mikaeus, the Lunarch" { side.all(|s| s.g.state.add_counters(s.s, CounterType::PlusOnePlusOne, 1)); }
        side.position(Step::PrecombatMain, P0);
        side.all(|s| { s.g.state.creature_died_this_turn = true; s.g.rich(); s.g.settle(); });
        side
    }).collect();
    let used: RefCell<BTreeMap<String, BTreeSet<String>>> = RefCell::default();
    every("each creature of the pool with an activated ability, but Mirror-Mad Phantasm, which looks for a card of its name, each double-faced one with either face up, the first player's, as the card, as a token copy of Cackling Counterpart and as an Evil Twin, side by side; each activation offered of it, with every target there is, and every answer to all that is asked; what is offered then",
        |e| {
            let mut side = starts[e.of(starts.len())].clone();
            side.same("before it is used");
            let of_it = |s: &Seat| -> Vec<(String, Action)> {
                let mut all: Vec<(String, Action)> = s.g.legal().actions.into_iter()
                    .filter(|a| matches!(a, Action::ActivateAbility { object_id, .. } | Action::ActivateManaAbility { object_id, .. } if *object_id == s.s))
                    .filter_map(|a| s.action(&a).map(|l| (l, a))).collect();
                all.sort_by(|a, b| a.0.cmp(&b.0));
                all
            };
            let n = of_it(&side.seats[0]).len();
            assert!(n > 0, "{}: nothing offered\n{}", side.face.name, side.first().log());
            let at = e.of(n);
            let label = of_it(&side.seats[0])[at].0.clone();
            used.borrow_mut().entry(side.face.name.clone()).or_default().insert(label.split(" at ").next().unwrap().to_string());
            side.all(|s| { let a = of_it(s)[at].1.clone(); s.g.act(P0, &a); });
            side.settle(e);
        });
    let used = used.into_inner();
    for side in &starts {
        assert_eq!(used[&side.face.name].len(), side.face.activated().len(), "{}: {:?} of {:?}", side.face.name, used[&side.face.name], side.face.activated());
    }
}

// ---------------------------------------------------------------------------
// CR 604.7: "Unlike spells and other kinds of abilities, static abilities
// can't use an object's last known information for purposes of determining
// how their effects are applied." The one static ability of the pool that
// looks at another object which may be gone is that of the Ooze a Gutter
// Grime makes: "This token's power and toughness are each equal to the
// number of slime counters on Gutter Grime."
// ---------------------------------------------------------------------------

#[test]
fn an_ooze_is_as_large_as_the_slime_on_its_own_grime_and_nothing_once_that_is_gone() {
    /// A Gutter Grime as the rules have it: the object, the counters put on
    /// it, and whether it is there still.
    struct Grime { id: ObjectId, slime: i32, there: bool }
    every("a Gutter Grime of either player's, with a Glorious Anthem or without, under which none to three creatures of that player's die; the first Ooze copied by Cackling Counterpart or not; a second Grime there after that or not; then the first stays, is destroyed, is returned to its owner's hand, or is returned and cast again, with the abilities of one more death on the stack or none; and another creature dies afterwards or not",
        |e| {
            let who = e.one(&[P0, P1]);
            let anthem = i32::from(e.yes());
            let (before, second, fate, responding, after) = (e.of(4), e.yes(), e.of(4), e.yes(), e.yes());
            let mut g = Game::new(Step::PrecombatMain, who);
            if anthem > 0 { g.put("Glorious Anthem", who); }
            let bears: Vec<ObjectId> = (0..5).map(|_| g.put("Grizzly Bears", who)).collect();
            let tusker = g.put("Kalonian Tusker", if who == P0 { P1 } else { P0 });
            let mut grimes = vec![Grime { id: g.put("Gutter Grime", who), slime: 0, there: true }];
            let mut oozes: Vec<(ObjectId, usize)> = Vec::new();
            let mut dead = 0;
            g.start();
            // Each Ooze is as large as its own Grime has slime, or nothing.
            let held = |g: &Game, grimes: &[Grime], oozes: &[(ObjectId, usize)], dead: usize| {
                for &(ooze, of) in oozes {
                    let size = if grimes[of].there { grimes[of].slime } else { 0 } + anthem;
                    assert_eq!(g.there(ooze), size > 0, "an Ooze of {size}\n{}", g.log());
                    if size > 0 { assert_eq!(g.pt(ooze), (size, size), "{}", g.log()); }
                }
                for grime in grimes.iter().filter(|k| k.there) {
                    assert_eq!(g.counters(grime.id, CounterType::Slime), u32::try_from(grime.slime).unwrap(), "{}", g.log());
                }
                for &b in &bears[dead..] { assert_eq!(g.pt(b), (2 + anthem, 2 + anthem)); }
                assert_eq!(g.pt(tusker), (3, 3));
            };
            // One ability of a Grime resolves: a counter on that Grime if it
            // is there still, and an Ooze of it either way.
            let slimed = |g: &mut Game, grimes: &mut [Grime], oozes: &mut Vec<(ObjectId, usize)>, from: usize| {
                let of = grimes.iter().rposition(|k| k.id == g.top_source()).expect("a Grime").min(from);
                let ooze = ObjectId(g.state.next_object_id);
                g.resolve_top();
                if grimes[of].there { grimes[of].slime += 1; }
                oozes.push((ooze, of));
            };
            let dies = |g: &mut Game, dead: &mut usize| {
                g.play_through(who, "Doom Blade", &[obj(bears[*dead])]);
                *dead += 1;
                while g.state.awaiting_action.is_some() { g.answer_somehow(); }
            };
            for _ in 0..before {
                dies(&mut g, &mut dead);
                slimed(&mut g, &mut grimes, &mut oozes, 0);
                held(&g, &grimes, &oozes, dead);
            }
            // The copy has the Ooze's ability, and the name in it means the
            // same Grime (CR 201.5a).
            if before > 0 && e.yes() {
                let copy = ObjectId(g.state.next_object_id + 1);
                g.play_through(who, "Cackling Counterpart", &[obj(oozes[0].0)]);
                oozes.push((copy, 0));
                held(&g, &grimes, &oozes, dead);
            }
            if second {
                let id = g.play_through(who, "Gutter Grime", &[]);
                grimes.push(Grime { id, slime: 0, there: true });
            }
            let first = grimes[0].id;
            let abilities = if responding { dies(&mut g, &mut dead); 1 + usize::from(second) } else { 0 };
            assert_eq!(g.state.stack.len(), abilities);
            match fate {
                0 => {}
                1 => { g.play_through(who, "Naturalize", &[obj(first)]); }
                _ => g.mist(who, first),
            }
            if fate > 0 { grimes[0].there = false; }
            held(&g, &grimes, &oozes, dead);
            let last = grimes.len() - 1;
            for _ in 0..abilities { slimed(&mut g, &mut grimes, &mut oozes, last); held(&g, &grimes, &oozes, dead); }
            if fate == 3 {
                g.rich();
                g.cast(who, first, &[]);
                g.resolve_top();
                // The same card, and another object: it has no counter, and
                // no Ooze is its own (CR 400.7).
                grimes.push(Grime { id: first, slime: 0, there: true });
                held(&g, &grimes, &oozes, dead);
            }
            if after {
                dies(&mut g, &mut dead);
                assert_eq!(g.state.stack.len(), grimes.iter().filter(|k| k.there).count(), "{}", g.log());
                while !g.state.stack.is_empty() {
                    let last = grimes.len() - 1;
                    slimed(&mut g, &mut grimes, &mut oozes, last);
                    held(&g, &grimes, &oozes, dead);
                }
            }
        });
}

// ---------------------------------------------------------------------------
// CR 606.3: "A player may activate a loyalty ability of a permanent they
// control any time they have priority and the stack is empty during a main
// phase of their turn, but only if no player has previously activated a
// loyalty ability of that permanent that turn."
// ---------------------------------------------------------------------------

/// The loyalty abilities a face prints: the change of loyalty that is the
/// cost of each, and whether it needs a creature or a player as its target.
fn loyalty_lines(face: &Printed) -> Vec<(i32, bool)> {
    face.lines.iter().filter_map(|l| {
        let (cost, effect) = l.split_once(':')?;
        Some((cost.replace('\u{2212}', "-").trim_start_matches('+').parse().ok()?, effect.contains("target")))
    }).collect()
}

#[test]
fn a_loyalty_ability_is_offered_in_its_controllers_main_phase_with_the_stack_empty_and_once() {
    let walkers: Vec<Printed> = faces().into_iter().filter(|f| f.is("Planeswalker")).collect();
    let names: Vec<&str> = walkers.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["Garruk Relentless", "Liliana of the Veil", "Garruk, the Veil-Cursed"]);
    every("each planeswalker face of the pool, of either player's, with one to seven loyalty counters (three or more where it turns over at two), beside a planeswalker of another name of the same player's; no ability of it used, or any it may use in the first or the second main phase of its controller's turn, or any in the first and it, if there still, returned to its owner's hand, cast again and any used again; and at every time either player has priority in each step of that turn, of the opponent's next one and of the turn after it up to its second main phase, the stack empty and a spell on it: which loyalty abilities that player is offered",
        |e| {
            let who = e.one(&[P0, P1]);
            let face = e.one(&walkers);
            let turns_over = face.name == "Garruk Relentless";
            let loyalty = u32::try_from(e.number(if turns_over { 3 } else { 1 }..=7)).unwrap();
            let when = e.one(&[None, Some(Step::PrecombatMain), Some(Step::PostcombatMain)]);
            // Used in the first main phase it may return to its owner's hand
            // and be cast again: another permanent, whose ability no player
            // has activated.
            let mut again = when == Some(Step::PrecombatMain) && e.yes();
            let mut g = Game::new(Step::Upkeep, who);
            for p in [P0, P1] {
                g.library("Forest", p, 4);
            }
            // A card for a Liliana to have discarded.
            for p in [P0, P1] { g.put("Grizzly Bears", p); g.hand("Riot Devils", p); }
            g.graveyard("Grizzly Bears", who);
            let walker = g.put(&face.card, who);
            if face.back { mtg_engine::cards::helpers::transform_quietly(&mut g.state, walker, reg()); }
            set_loyalty(&mut g.state, walker, loyalty);
            let beside = g.put(if face.card == "Garruk Relentless" { "Liliana of the Veil" } else { "Garruk Relentless" }, who);
            set_loyalty(&mut g.state, beside, 4);
            g.start();
            assert_eq!(g.state.turn_number, 1);
            // The abilities of `it` that `p` may activate now, by the rule
            // and by the cost of each (CR 606.6).
            let mut used: Option<u32> = None;
            let due = |s: &GameState, it: ObjectId, p: PlayerId, used: Option<u32>| -> Vec<usize> {
                let its_time = p == who && s.active_player == who && s.stack.is_empty()
                    && [Step::PrecombatMain, Step::PostcombatMain].contains(&s.step)
                    && !(it == walker && used == Some(s.turn_number));
                let there = s.get_object(it).is_some_and(|o| o.zone == Zone::Battlefield);
                if !there || !its_time { return Vec::new(); }
                let up = walkers.iter().find(|f| f.name == s.name_of(it, reg())).expect("a planeswalker face");
                let has = i32::try_from(s.get_counter_count(it, CounterType::Loyalty)).unwrap();
                loyalty_lines(up).iter().enumerate().filter(|(_, (cost, _))| has + cost >= 0).map(|(i, _)| i).collect()
            };
            // Those the engine offers, by the place of each on its card.
            let offered = |legal: &LegalActions, it: ObjectId| -> Vec<usize> {
                let mut all: Vec<usize> = legal.actions.iter().filter_map(|a| match a {
                    Action::ActivateLoyaltyAbility { object_id, ability_index, .. } if *object_id == it => Some(ability_index % 10),
                    _ => None,
                }).collect();
                all.sort_unstable();
                all.dedup();
                all
            };
            let mut steps = BTreeSet::new();
            // The step a spell was last cast in, and the card for the next.
            let (mut cast, mut spell): (Option<(u32, Step)>, Option<ObjectId>) = (None, None);
            while (g.state.turn_number, g.state.step) != (3, Step::EndStep) {
                match &g.state.awaiting_action {
                    Some(AwaitingAction::DeclareAttackers) => {
                        let Some(CombatPrompt::ChooseAttackers { eligible, .. }) = g.legal().combat_prompt else { panic!("an attack") };
                        g.attack(&eligible);
                        continue;
                    }
                    Some(AwaitingAction::DeclareBlockers { .. }) => { g.block(&[]); continue; }
                    Some(_) => { g.answer_somehow(); continue; }
                    None => {}
                }
                if again && used.is_some() && g.state.stack.is_empty() {
                    again = false;
                    // Not if its cost took the last of its loyalty.
                    if g.there(walker) {
                        g.mist(who, walker);
                        g.rich();
                        g.cast(who, walker, &[]);
                        g.resolve_top();
                        assert_eq!((g.there(walker), g.name(walker)), (true, face.card.clone()), "{}", g.log());
                        used = None;
                    }
                }
                // One step, in which the active player casts a spell, or the
                // part of it up to a question.
                let here = (g.state.turn_number, g.state.step);
                let active = g.state.active_player;
                if cast != Some(here) && spell.is_none_or(|c| g.zone(c) != Some(Zone::Hand) || g.state.get_object(c).unwrap().owner != active) {
                    spell = Some(g.hand("Moonmist", active));
                }
                g.rich();
                engine::resume_game_loop(&mut g.state, reg(), |s, p, legal| {
                    if (s.turn_number, s.step) != here || s.awaiting_action.is_some() || again && used.is_some() && s.stack.is_empty() { return Action::AbandonGame; }
                    steps.insert((format!("{here:?}"), p, s.stack.is_empty()));
                    for it in [walker, beside] {
                        let used = if it == walker { used } else { None };
                        assert_eq!(offered(legal, it), due(s, it, p, used), "{} for p{} on turn {} {:?}, the stack of {}\n{}", s.name_of(it, reg()), p.0,
                            here.0, here.1, s.stack.len(), s.game_log.iter().map(|l| l.message.as_str()).collect::<Vec<_>>().join("\n"));
                    }
                    let may = due(s, walker, p, used);
                    let first = |meant: &dyn Fn(&Action) -> bool| legal.actions.iter().find(|a| meant(a)).expect("offered").clone();
                    if used.is_none() && here.0 == 1 && Some(here.1) == when && !may.is_empty() {
                        let index = e.one(&may);
                        used = Some(1);
                        first(&|a| matches!(a, Action::ActivateLoyaltyAbility { object_id, ability_index, .. } if *object_id == walker && ability_index % 10 == index))
                    } else if p == active && s.stack.is_empty() && cast != Some(here) {
                        cast = Some(here);
                        first(&|a| matches!(a, Action::CastSpell { object_id, .. } if Some(*object_id) == spell))
                    } else {
                        Action::PassPriority
                    }
                });
            }
            // Every step in which a player has priority was among them.
            for step in [Step::Upkeep, Step::Draw, Step::PrecombatMain, Step::BeginCombat, Step::EndCombat, Step::PostcombatMain, Step::EndStep] {
                for turn in [1u32, 2] { for p in [P0, P1] { for empty in [true, false] {
                    assert!(steps.contains(&(format!("{:?}", (turn, step)), p, empty)), "turn {turn} {step:?} p{} {empty}", p.0);
                } } }
            }
        });
}

// ---------------------------------------------------------------------------
// CR 607.2a: "If an object has an activated or triggered ability printed on
// it that instructs a player to exile one or more cards and an ability
// printed on it that refers either to 'the exiled cards' or to cards 'exiled
// with [this object],' these abilities are linked." CR 607.5 and 707.7: a
// pair copied is linked in the same way on what copied it, and "they can't
// be linked to any other ability".
// ---------------------------------------------------------------------------

/// A Fiend Hunter as the rules have it: what its first ability exiled.
#[derive(Clone)]
struct Hunter {
    id: ObjectId,
    /// An Evil Twin, which copies nothing if it comes back, and dies of its
    /// own toughness.
    twin: bool,
    there: bool,
    exiled: Option<ObjectId>,
}

/// The card this Hunter exiled returns, as its second ability says.
fn returned(hunters: &mut [Hunter], at: usize) {
    if let Some(back) = hunters[at].exiled.take() {
        if let Some(h) = hunters.iter_mut().find(|h| h.id == back) { h.there = !h.twin; }
    }
}

#[test]
fn each_fiend_hunter_gives_back_what_it_exiled_itself_and_nothing_else() {
    let kept = Kept::new();
    every("three Fiend Hunters: a card of either player's that exiled a creature of the second player's; another of the first player's, itself a card, a token copy of the first if that is theirs, or an Evil Twin of it; and a third of theirs, a card, or a token copy or an Evil Twin of the one before it that is still there; the second and the third each exile nothing, a creature of their controller's, one of the opponent's or a token of the opponent's, the third the second too, each destroyed with that on the stack or not; and then one of the three is destroyed, exiled or returned to its owner's hand, or all die at once with every other creature",
        |e| {
            // What the second and the third are, what each exiles (nothing,
            // the Bears, the Tusker, the Spirit, the second Hunter) and
            // whether it is gone by then. What the second exiled is not there
            // for the third.
            // Cackling Counterpart copies a creature its caster controls.
            let whose = e.one(&[P0, P1]);
            let forms = |own: bool| if own { &FORMS[..] } else { &[Form::Card, Form::Twin][..] };
            let second = (e.one(forms(whose == P0)), e.of(4), e.yes());
            let mut left = vec![0, 1, 2, 3];
            left.retain(|&p| p == 0 || p != second.1);
            if !second.2 { left.push(4); }
            let third = (e.one(forms(whose == P0 || !second.2)), e.one(&left), e.yes());
            let (mut g, mut hunters, lost, [bears, tusker, corpse, spirit]) = kept.board((whose, second, third), || {
                let mut g = Game::new(Step::PrecombatMain, P0);
                let bears = g.put("Grizzly Bears", P0);
                let (tusker, corpse) = (g.put("Kalonian Tusker", P1), g.put("Walking Corpse", P1));
                g.start();
                g.play_through(P1, "Midnight Haunting", &[]);
                let spirit = ObjectId(g.state.next_object_id - 2);
                assert!(g.there(spirit) && g.state.get_object(spirit).unwrap().is_token);
                let mut hunters: Vec<Hunter> = Vec::new();
                let mut lost: Vec<ObjectId> = Vec::new(); // exiled for good, or a token exiled
                let first = g.play_on_their_turn(whose, "Fiend Hunter");
                g.choose(corpse);
                g.resolve_top();
                g.choose(corpse);
                g.turn_of(P0);
                hunters.push(Hunter { id: first, twin: false, there: true, exiled: Some(corpse) });
                assert_eq!(g.zone(corpse), Some(Zone::Exile), "{}", g.log());
                for (at, (form, prey, gone)) in [(1, second), (2, third)] {
                    let c = hunters.iter().rev().find(|h| h.there).expect("the first is there").id;
                    let id = match form {
                        Form::Card => g.play_through(P0, "Fiend Hunter", &[]),
                        Form::Token => {
                            let id = ObjectId(g.state.next_object_id + 1);
                            g.play_through(P0, "Cackling Counterpart", &[obj(c)]);
                            id
                        }
                        Form::Twin => {
                            let id = g.play_through(P0, "Evil Twin", &[]);
                            g.choose(c);
                            id
                        }
                    };
                    assert!(g.there(id) && g.name(id) == "Fiend Hunter", "{}", g.log());
                    let prey = [None, Some(bears), Some(tusker), Some(spirit), Some(hunters[at - 1].id)][prey];
                    g.choose(prey.unwrap_or(first));
                    hunters.push(Hunter { id, twin: form == Form::Twin, there: true, exiled: None });
                    if gone {
                        g.play_through(P1, "Doom Blade", &[obj(id)]);
                        assert!(!g.there(id));
                        hunters[at].there = false;
                        // Its second ability first: nothing is exiled with it yet.
                        g.resolve_top();
                    }
                    g.resolve_top();
                    g.answer(ResolvedChoice::ChosenTarget(prey.map(obj)));
                    if let Some(prey) = prey {
                        let token = g.state.get_object(prey).is_none_or(|o| o.is_token);
                        if let Some(h) = hunters.iter().position(|h| h.id == prey) {
                            // The second Hunter leaves, and gives back its own.
                            hunters[h].there = false;
                            g.finish();
                            returned(&mut hunters, h);
                        }
                        if gone || token { lost.push(prey); } else { hunters[at].exiled = Some(prey); }
                    }
                    g.finish();
                }
                (g, hunters, lost, [bears, tusker, corpse, spirit])
            });
            // Everything is where the Hunters' own abilities put it.
            let held = |g: &Game, hunters: &[Hunter], lost: &[ObjectId]| {
                let exiled = |id: ObjectId| lost.contains(&id) || hunters.iter().any(|h| h.exiled == Some(id));
                for id in [bears, tusker, corpse, spirit] {
                    let owner = if id == bears { P0 } else { P1 };
                    if exiled(id) {
                        assert!(matches!(g.zone(id), Some(Zone::Exile) | None), "{} {id:?} is {:?}\n{}", g.state.obj_name(id), g.zone(id), g.log());
                        assert_eq!(g.zone(id).is_none(), id == spirit);
                    } else {
                        assert!(g.there(id), "{id:?} is {:?}\n{}", g.zone(id), g.log());
                        assert_eq!(g.state.get_object(id).unwrap().controller, owner, "its owner's (CR 110.2)");
                    }
                }
            };
            held(&g, &hunters, &lost);
            let there: Vec<usize> = (0..3).filter(|&h| hunters[h].there && g.there(hunters[h].id)).collect();
            for h in 0..3 { assert_eq!(g.there(hunters[h].id), hunters[h].there, "Hunter {h}\n{}", g.log()); }
            let leaves = e.of(3 * there.len() + 1);
            if let Some(&h) = there.get(leaves / 3) {
                let id = hunters[h].id;
                match leaves % 3 {
                    0 => { g.play_through(P1, "Doom Blade", &[obj(id)]); }
                    1 => { g.play_through(P1, "Swords to Plowshares", &[obj(id)]); }
                    _ => g.mist(P1, id),
                }
                hunters[h].there = false;
                g.decline_all();
                returned(&mut hunters, h);
                held(&g, &hunters, &lost);
            } else {
                // Every creature dies at once, and then each Hunter gives
                // back its own, which is there after that.
                let back: Vec<ObjectId> = there.iter().filter_map(|&h| hunters[h].exiled).collect();
                g.play_through(P0, "Blasphemous Act", &[]);
                g.decline_all();
                for &h in &there { hunters[h].there = false; hunters[h].exiled = None; }
                for id in [bears, tusker, corpse, hunters[0].id, hunters[1].id, hunters[2].id] {
                    let twin = hunters.iter().any(|h| h.id == id && h.twin);
                    assert_eq!(g.there(id), back.contains(&id) && !twin, "{id:?} is {:?}\n{}", g.zone(id), g.log());
                }
            }
        });
}

/// CR 607.1: "the second refers only to actions that were taken or objects or
/// players that were affected by the first, and not by any other ability":
/// Nevermore's "choose a nonland card name" and "Spells with the chosen name
/// can't be cast."
#[test]
fn a_nevermore_stops_the_name_it_chose_itself_and_no_other() {
    const NAMES: [&str; 3] = ["Lightning Bolt", "Giant Growth", "Think Twice"];
    every("two Nevermores, each of either player's, each naming one of three cards or a card nobody has; then both stay, or one is destroyed, or it is returned to its owner's hand and cast again naming another; either player with each of the three cards in hand: what they may cast",
        |e| {
            let mut g = Game::new(Step::PrecombatMain, P0);
            for p in [P0, P1] { g.put("Grizzly Bears", p); g.library("Forest", p, 5); }
            let held: Vec<(PlayerId, &str, ObjectId)> = [P0, P1].into_iter().flat_map(|p| NAMES.map(|n| (p, n))).map(|(p, n)| (p, n, g.hand(n, p))).collect();
            g.start();
            let mut chosen: Vec<(ObjectId, Option<&str>)> = Vec::new();
            let name = |g: &mut Game, e: &mut Every| -> Option<&'static str> {
                let name = e.one(&[Some(NAMES[0]), Some(NAMES[1]), Some(NAMES[2]), None]);
                let ResolutionChoiceKind::ChooseCardName { options, .. } = g.prompt().1 else { panic!("no name asked for") };
                let at = options.iter().position(|o| o == name.unwrap_or("Riot Devils")).expect("a name of the pool");
                g.answer(ResolvedChoice::ChosenIndex(at, options[at].clone()));
                name
            };
            for _ in 0..2 {
                let who = e.one(&[P0, P1]);
                let id = g.play_on_their_turn(who, "Nevermore");
                let n = name(&mut g, e);
                chosen.push((id, n));
            }
            let at = e.of(2);
            match e.of(3) {
                0 => {}
                1 => { g.play_through(P0, "Naturalize", &[obj(chosen[at].0)]); chosen.remove(at); }
                _ => {
                    let (id, _) = chosen.remove(at);
                    let owner = g.state.get_object(id).unwrap().owner;
                    g.play_through(P0, "Naturalize", &[obj(id)]);
                    let again = g.play_on_their_turn(owner, "Nevermore");
                    let n = name(&mut g, e);
                    chosen.push((again, n));
                }
            }
            g.rich();
            let first = g.holder();
            for p in [first, if first == P0 { P1 } else { P0 }] {
                g.give_priority(p);
                let legal = g.legal();
                for &(who, n, id) in &held {
                    let offered = legal.actions.iter().any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id));
                    let stopped = chosen.iter().any(|&(_, c)| c == Some(n));
                    assert_eq!(offered, who == p && !stopped, "{n} of p{} for p{}, chosen {chosen:?}\n{}", who.0, p.0, g.log());
                }
            }
        });
}

/// The pairs that a spell of the pool has: the additional cost of Corpse
/// Lunge ("exile a creature card from your graveyard") and "damage equal to
/// the exiled card's power"; that of Harvest Pyre ("exile X cards from your
/// graveyard") and "X damage", the value chosen as it was cast (CR 607.2j).
#[test]
fn a_spell_deals_the_damage_of_what_was_exiled_for_it_and_for_nothing_else() {
    /// What is exiled: the creature card of this power for a Lunge, as many
    /// cards for a Pyre.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Exiling { Lunge(usize), Pyre(usize) }
    use Exiling::*;
    const COSTS: [Exiling; 7] = [Lunge(1), Lunge(2), Lunge(3), Pyre(0), Pyre(1), Pyre(2), Pyre(3)];
    const POWERS: [&str; 3] = ["Doomed Traveler", "Riot Devils", "Kalonian Tusker"];
    let kept = Kept::new();
    every("two spells, one on the stack above the other, each of either player's and each a Corpse Lunge that a creature card of power one, two or three is exiled for or a Harvest Pyre that none to three cards are; and once both have resolved the first is cast again by Past in Flames, with any of these exiled for it: the damage each deals to its own target, and what is in exile",
        |e| {
            let first = (e.one(&[P0, P1]), e.one(&COSTS));
            let second = (e.one(&[P0, P1]), e.one(&COSTS));
            // `who` casts it at `at`, with this exiled for it.
            let cast = |g: &mut Game, who: PlayerId, spell: ObjectId, what: Exiling, at: ObjectId| {
                let exiled = |g: &Game| -> BTreeSet<ObjectId> { [P0, P1].iter().flat_map(|&p| g.state.objects_in_zone(Zone::Exile, p)).map(|o| o.id).collect() };
                let before = exiled(g);
                g.rich();
                g.give_priority(who);
                g.act_on(who, (what, at), |a| matches!(a, Action::CastSpell { object_id, targets, .. } if *object_id == spell && targets.as_slice() == [obj(at)]));
                let ResolutionChoiceKind::ChooseExileFromGraveyard { options, .. } = g.prompt().1 else { panic!("nothing asked to exile\n{}", g.log()) };
                assert!(options.iter().all(|&o| g.state.get_object(o).is_some_and(|o| o.owner == who && o.zone == Zone::Graveyard)), "{}", g.log());
                let cards: Vec<ObjectId> = match what {
                    Lunge(power) => options.iter().copied().filter(|&o| g.name(o) == POWERS[power - 1]).take(1).collect(),
                    // From the end, so that a Pyre and a Lunge do not take
                    // the same cards first.
                    Pyre(n) => options.iter().rev().take(n).copied().collect(),
                };
                assert_eq!(cards.len(), match what { Lunge(_) => 1, Pyre(n) => n });
                g.answer(ResolvedChoice::ChosenExileSet(cards.clone()));
                assert_eq!(exiled(g), before.into_iter().chain(cards).collect(), "{}", g.log());
                assert_eq!(g.zone(spell), Some(Zone::Stack), "{}", g.log());
            };
            let deals = |what: Exiling| match what { Lunge(n) | Pyre(n) => u32::try_from(n).unwrap() };
            let name = |what: Exiling| match what { Lunge(_) => "Corpse Lunge", Pyre(_) => "Harvest Pyre" };
            let marked = |g: &Game, trees: [ObjectId; 2], due: [u32; 2]| {
                assert_eq!(trees.map(|t| g.state.get_object(t).unwrap().damage_marked), due, "{first:?}, {second:?}\n{}", g.log());
                assert_eq!((g.life(P0), g.life(P1)), (20, 20));
            };
            let (mut g, spell, trees) = kept.board((first, second), || {
                let mut g = Game::new(Step::PrecombatMain, P0);
                let trees = [P0, P1].map(|p| g.put("Tree of Redemption", p));
                for p in [P0, P1] { for name in POWERS { for _ in 0..5 { g.graveyard(name, p); } } }
                let spells = [first, second].map(|(who, what)| g.hand(name(what), who));
                g.start();
                cast(&mut g, first.0, spells[0], first.1, trees[0]);
                cast(&mut g, second.0, spells[1], second.1, trees[1]);
                g.resolve_top();
                marked(&g, trees, [0, deals(second.1)]);
                g.resolve_top();
                marked(&g, trees, [deals(first.1), deals(second.1)]);
                g.play_on_their_turn(first.0, "Past in Flames");
                (g, spells[0], trees)
            });
            // The same card, and another spell: what was exiled for the first
            // is nothing to it (CR 400.7).
            let costs = if matches!(first.1, Lunge(_)) { &COSTS[..3] } else { &COSTS[3..] };
            let again = e.one(costs);
            cast(&mut g, first.0, spell, again, trees[1]);
            g.resolve_top();
            marked(&g, trees, [deals(first.1), deals(second.1) + deals(again)]);
        });
}

// ---------------------------------------------------------------------------
// CR 701.12a: "When such a spell or ability resolves, if the entire exchange
// can't be completed, no part of the exchange occurs." Tree of Redemption:
// "{T}: Exchange your life total with this creature's toughness."
// ---------------------------------------------------------------------------

#[test]
fn a_tree_of_redemption_exchanges_both_or_neither() {
    every("a Tree of Redemption of either player's, its controller at one to 27 life, the Tree as printed, with two +1/+1 counters, under a Glorious Anthem, with three damage on it, or of the toughness an exchange before at five life left it; with its ability on the stack the Tree stays, grows by a Giant Growth, is destroyed, exiled, returned to its owner's hand, destroyed and brought back by Grimoire of the Dead, or taken by the opponent's Olivia Voldaren",
        |e| {
            let who = e.one(&[P0, P1]);
            let other = if who == P0 { P1 } else { P0 };
            let life = e.number(1..=27);
            let mut g = Game::new(Step::PrecombatMain, who);
            for p in [P0, P1] { g.library("Forest", p, 5); }
            let tree = g.put("Tree of Redemption", who);
            let olivia = g.put("Olivia Voldaren", other);
            let (mut more, mut later, mut damage) = (0, 0, 0);
            // What its toughness is worked out from: as printed, or the life
            // total it was last exchanged with.
            let mut set = 13;
            let state = e.of(5);
            if state == 2 { g.put("Glorious Anthem", who); more = 1; later = 1; }
            g.start();
            if state == 1 {
                for _ in 0..2 { g.play(who, "Travel Preparations", &[]); g.choose(tree); g.resolve_top(); }
                more = 2;
            }
            if state == 3 { g.play_through(other, "Lightning Bolt", &[obj(tree)]); damage = 3; }
            if state == 4 {
                set = 5;
                g.state.get_player_mut(who).life = set;
                g.activate(who, tree, 0, &[]);
                g.resolve_top();
                assert_eq!((g.life(who), g.pt(tree)), (13, (0, set)), "{}", g.log());
                g.state.get_object_mut(tree).unwrap().tapped = false;
            }
            g.state.get_player_mut(who).life = life;
            let its = g.state.get_player(other).life;
            g.activate(who, tree, 0, &[]);
            let fate = e.of(7);
            match fate {
                0 => {}
                1 => { g.play_through(who, "Giant Growth", &[obj(tree)]); more += 3; }
                2 => { g.play_through(other, "Doom Blade", &[obj(tree)]); }
                3 => {
                    g.play_through(other, "Swords to Plowshares", &[obj(tree)]);
                }
                4 => g.mist(other, tree),
                // The one card that brings it back while its ability waits.
                5 => {
                    let book = g.put("Grimoire of the Dead", who);
                    g.state.add_counters(book, CounterType::Study, 3);
                    g.play_through(other, "Doom Blade", &[obj(tree)]);
                    g.activate(who, book, 1, &[]);
                    g.resolve_top();
                    assert!(g.there(tree), "{}", g.log());
                }
                _ => {
                    g.activate(other, olivia, 0, &[obj(tree)]);
                    g.resolve_top();
                    damage += 1;
                    g.activate(other, olivia, 1, &[obj(tree)]);
                    g.resolve_top();
                    assert_eq!(g.state.get_object(tree).unwrap().controller, other);
                }
            }
            // The Swords' own gain is the Tree's power (0, or what it has).
            let before = g.life(who);
            assert_eq!(before, life + if fate == 3 { more } else { 0 }, "{}", g.log());
            // Under the opponent's control it is no creature of the Anthem's.
            if fate == 6 && state == 2 { more = 0; }
            g.resolve_top();
            assert!(g.state.stack.is_empty());
            assert_eq!(g.life(other), its);
            if [2, 3, 4, 5].contains(&fate) {
                assert_eq!(g.life(who), before, "no part of the exchange\n{}", g.log());
                let zone = [Zone::Graveyard, Zone::Exile, Zone::Hand, Zone::Battlefield][fate - 2];
                assert_eq!(g.zone(tree), Some(zone));
                if fate == 5 { assert_eq!(g.pt(tree), (later, 13 + later), "a new object, and nothing exchanged\n{}", g.log()); }
            } else {
                assert_eq!(g.life(who), set + more, "its toughness\n{}", g.log());
                // The life total sets its toughness, and what adds to that
                // adds to it still (CR 613.4b-c).
                assert_eq!(g.there(tree), life + more > damage, "toughness {life} and {more}, damage {damage}\n{}", g.log());
                if g.there(tree) { assert_eq!(g.pt(tree), (more, life + more), "{}", g.log()); }
            }
        });
}

// ---------------------------------------------------------------------------
// CR 611.2c: "If a continuous effect generated by the resolution of a spell
// or ability modifies the characteristics or changes the controller of any
// objects, the set of objects it affects is determined when that continuous
// effect begins. After that point, the set won't change."
// ---------------------------------------------------------------------------

/// What the pool has that changes a group of creatures until end of turn.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Sweep { Rally, Fury, Spare, Cathar, Garruk, Captain, Blindness }

/// A creature as the rules have it.
#[derive(Debug, Clone)]
struct Body {
    id: ObjectId,
    who: PlayerId,
    human: bool,
    vampire: bool,
    base: (i32, i32),
    counters: i32,
    /// Whether the effect is on it.
    hit: bool,
    /// Taken by Traitorous Blood, which gives trample.
    stolen: bool,
}

/// Up to `most` of six things that can happen, none of these `but`.
fn things(e: &mut Every, most: usize, but: &[usize]) -> Vec<usize> {
    let mut out = Vec::new();
    for thing in (0..6).filter(|t| !but.contains(t)) { if out.len() < most && e.yes() { out.push(thing); } }
    out
}

#[test]
fn an_effect_on_a_group_of_creatures_is_on_those_that_were_there_and_on_no_other() {
    use Sweep::*;
    let kept = Kept::new();
    every("Rally the Peasants, Vampiric Fury, Spare from Evil, Hysterical Blindness and the abilities of Selfless Cathar, Hamlet Captain and Garruk, the Veil-Cursed, of either player's on that player's turn, each player with a double-faced Human, two Vampires and a Grizzly Bears; and none, one or two of six things, each before the effect or after it: Moonmist turns the Humans to Werewolves; the Bears become a Vampire; the opponent's Vampire and Human are taken; a Vampire is taken by the opponent; a Human and a Vampire enter, and a Human of the opponent's; the Bears leave and come back",
        |e| {
            let what = e.one(&[Rally, Fury, Spare, Cathar, Garruk, Captain, Blindness]);
            let c = e.one(&[P0, P1]);
            let o = if c == P0 { P1 } else { P0 };
            // Of the six things, those before the effect.
            let before = things(e, 2, &[]);
            let happens = |g: &mut Game, bodies: &mut Vec<Body>, thing: usize| match thing {
                0 => {
                    g.play_through(c, "Moonmist", &[]);
                    for b in bodies.iter_mut().filter(|b| b.base == (2, 2) && b.human) { b.human = false; b.base = (3, 3); }
                }
                // Protection from non-Human creatures is protection from
                // Olivia, whoever's she is (CR 702.16b).
                1 | 3 if what == Spare && bodies[if thing == 1 { 2 } else { 1 }].hit => {
                    let (who, by, at) = if thing == 1 { (c, 3, 2) } else { (o, 7, 1) };
                    let mut look = g.clone();
                    look.give_priority(who);
                    look.rich();
                    assert!(!look.legal().actions.iter().any(|a| matches!(a, Action::ActivateAbility { object_id, targets, .. }
                        if *object_id == bodies[by].id && targets.as_slice() == [obj(bodies[at].id)])), "{}", g.log());
                }
                1 => {
                    g.activate(c, bodies[3].id, 0, &[obj(bodies[2].id)]);
                    g.resolve_top();
                    bodies[2].vampire = true;
                    bodies[3].counters += 1;
                }
                2 => for b in [4, 5] {
                    g.play_through(c, "Traitorous Blood", &[obj(bodies[b].id)]);
                    bodies[b].who = c;
                    bodies[b].stolen = true;
                },
                3 => {
                    g.activate(o, bodies[7].id, 1, &[obj(bodies[1].id)]);
                    g.resolve_top();
                    bodies[1].who = o;
                }
                4 => for (who, name, human, base) in [(c, "Village Bell-Ringer", true, (1, 4)), (c, "Vampire Interloper", false, (2, 1)), (o, "Village Bell-Ringer", true, (1, 4))] {
                    let id = g.play_through(who, name, &[]);
                    g.finish();
                    bodies.push(Body { id, who, human, vampire: !human, base, counters: 0, hit: false, stolen: false });
                },
                _ => {
                    let bears = bodies[2].id;
                    g.mist(c, bears);
                    g.rich();
                    g.cast(c, bears, &[]);
                    g.resolve_top();
                    bodies[2] = Body { id: bears, who: c, human: false, vampire: false, base: (2, 2), counters: 0, hit: false, stolen: false };
                }
            };
            let more = match what { Rally | Fury => (2, 0), Spare => (0, 0), Cathar | Captain => (1, 1), Garruk => (2, 2), Blindness => (-4, 0) };
            let held = |g: &Game, bodies: &[Body]| for b in bodies {
                let of = |on: i32| if b.hit { on } else { 0 };
                let is = format!("{} of p{}, {b:?} under {what:?}, {before:?} before it\n{}", g.name(b.id), b.who.0, g.log());
                assert!(g.there(b.id) && g.state.get_object(b.id).unwrap().controller == b.who, "{is}");
                assert_eq!(g.pt(b.id), (b.base.0 + b.counters + of(more.0), b.base.1 + b.counters + of(more.1)), "{is}");
                let has = |k| g.state.has_keyword(b.id, k, reg());
                assert_eq!(has(Keyword::FirstStrike), b.hit && what == Fury, "{is}");
                assert_eq!(has(Keyword::Trample), b.stolen || b.hit && what == Garruk, "{is}");
                assert_eq!(!g.state.protections_of(b.id, reg()).is_empty(), b.hit && what == Spare, "{is}");
            };
            let (mut g, mut bodies) = kept.board((what, c, before.clone()), || {
                let mut g = Game::new(Step::PrecombatMain, c);
                for p in [P0, P1] { g.library("Forest", p, 8); }
                let mut bodies: Vec<Body> = Vec::new();
                for who in [c, o] {
                    for (name, human, vampire, base) in [("Gatstaf Shepherd", true, false, (2, 2)), ("Markov Patrician", false, true, (3, 1)),
                        ("Grizzly Bears", false, false, (2, 2)), ("Olivia Voldaren", false, true, (3, 3))] {
                        bodies.push(Body { id: g.put(name, who), who, human, vampire, base, counters: 0, hit: false, stolen: false });
                    }
                }
                let source = match what {
                    Cathar => Some(g.put("Selfless Cathar", c)),
                    Captain => Some(g.put("Hamlet Captain", c)),
                    Garruk => {
                        let walker = g.put("Garruk Relentless", c);
                        mtg_engine::cards::helpers::transform_quietly(&mut g.state, walker, reg());
                        set_loyalty(&mut g.state, walker, 5);
                        Some(walker)
                    }
                    _ => None,
                };
                for _ in 0..2 { g.graveyard("Riot Devils", c); }
                g.start();
                for &thing in &before { happens(&mut g, &mut bodies, thing); }
                match what {
                    Rally => { g.play_through(c, "Rally the Peasants", &[]); }
                    Fury => { g.play_through(c, "Vampiric Fury", &[]); }
                    Spare => { g.play_through(c, "Spare from Evil", &[]); }
                    Blindness => { g.play_through(c, "Hysterical Blindness", &[]); }
                    Cathar => { g.activate(c, source.unwrap(), 0, &[]); g.resolve_top(); }
                    Garruk => {
                        g.act_on(c, "the third ability of Garruk", |a| matches!(a, Action::ActivateLoyaltyAbility { object_id, ability_index: 12, .. } if Some(*object_id) == source));
                        g.resolve_top();
                    }
                    Captain => {
                        while g.state.awaiting_action.is_none() { g.pass(); }
                        g.attack(&[source.unwrap()]);
                        assert_eq!(g.state.stack.len(), 1, "{}", g.log());
                        g.resolve_top();
                    }
                }
                for b in &mut bodies {
                    b.hit = match what {
                        Rally | Spare | Cathar | Garruk => b.who == c,
                        Fury => b.who == c && b.vampire,
                        Captain => b.who == c && b.human,
                        Blindness => b.who == o,
                    };
                }
                held(&g, &bodies);
                if what == Captain { g.advance(Step::PostcombatMain, &[], &[]); held(&g, &bodies); }
                (g, bodies)
            });
            for thing in things(e, 2 - before.len(), &before) { happens(&mut g, &mut bodies, thing); held(&g, &bodies); }
        });
}

/// "A continuous effect generated by the resolution of a spell or ability that
/// doesn't modify the characteristics or change the controller of any objects
/// modifies the rules of the game, so it can affect objects that weren't
/// affected when that continuous effect began": Moonmist's "Prevent all combat
/// damage that would be dealt this turn by creatures other than Werewolves
/// and Wolves." Its other part, "Transform all Humans", is done once.
#[test]
fn moonmist_prevents_the_damage_of_creatures_that_were_not_there() {
    every("Moonmist of either player's on either player's turn, in the main phase or once attackers are declared; the attacker a Grizzly Bears, a Darkthicket Wolf, a double-faced Human, or a Bears or a Human Werewolf of the defender's taken after Moonmist; unblocked or blocked by a Human there before Moonmist, a Human that entered after it, a Spirit token created after it, or the Shepherd that Moonmist turned over: what each deals",
        |e| {
            let a = e.one(&[P0, P1]);
            let d = if a == P0 { P1 } else { P0 };
            let who = e.one(&[P0, P1]);
            let attacker = e.of(5);
            // To take a creature and attack with it, Moonmist comes first.
            let in_main = attacker >= 3 || e.yes();
            let blocker = e.of(5);
            let mut g = Game::new(Step::PrecombatMain, a);
            for p in [P0, P1] { g.library("Forest", p, 8); }
            // What attacks: its power once Moonmist has resolved, and whether
            // it is a Werewolf or a Wolf then.
            let (name, side, power, toughness, wolf) = [("Grizzly Bears", a, 2, 2, false), ("Darkthicket Wolf", a, 2, 2, true), ("Villagers of Estwald", a, 4, 6, true),
                ("Grizzly Bears", d, 2, 2, false), ("Villagers of Estwald", d, 4, 6, true)][attacker];
            let it = g.put(name, side);
            let mut by = match blocker { 1 => Some(g.put("Village Bell-Ringer", d)), 4 => Some(g.put("Gatstaf Shepherd", d)), _ => None };
            g.start();
            if in_main { g.play_through(who, "Moonmist", &[]); }
            if attacker >= 3 { g.play_through(a, "Traitorous Blood", &[obj(it)]); }
            while g.state.awaiting_action.is_none() { g.pass(); }
            g.attack(&[it]);
            if !in_main { g.play_through(who, "Moonmist", &[]); }
            match blocker {
                2 => { by = Some(g.play_through(d, "Village Bell-Ringer", &[])); g.finish(); }
                3 => { g.play_through(d, "Midnight Haunting", &[]); by = Some(ObjectId(g.state.next_object_id - 1)); }
                _ => {}
            }
            let blocks: Vec<(ObjectId, ObjectId)> = by.map(|b| (b, it)).into_iter().collect();
            while g.state.awaiting_action.is_none() { g.pass(); }
            g.block(&blocks);
            g.advance(Step::PostcombatMain, &[], &[]);
            let tramples = attacker >= 3;
            let (their_power, their_toughness, their_wolf) = [(0, 0, false), (1, 4, false), (1, 4, false), (1, 1, false), (3, 3, true)][blocker];
            let deals = if wolf { power } else { 0 };
            let takes = if their_wolf { their_power } else { 0 };
            let over = if by.is_none() { deals } else if tramples { (deals - their_toughness).max(0) } else { 0 };
            assert_eq!((g.life(a), g.life(d)), (20, 20 - over), "{}", g.log());
            if let Some(b) = by {
                assert_eq!(g.there(b), deals < their_toughness, "{}", g.log());
                if g.there(b) { assert_eq!(g.state.get_object(b).unwrap().damage_marked, u32::try_from(deals).unwrap(), "{}", g.log()); }
            }
            assert_eq!(g.there(it), takes < toughness, "{}", g.log());
            if g.there(it) { assert_eq!(g.state.get_object(it).unwrap().damage_marked, u32::try_from(takes).unwrap(), "{}", g.log()); }
        });
}

/// The same of cards in a graveyard, Past in Flames' "Each instant and sorcery
/// card in your graveyard gains flashback until end of turn."
#[test]
fn past_in_flames_gives_flashback_to_the_cards_there_and_to_no_later_one() {
    every("Past in Flames of either player's, with an instant, a sorcery and a creature card in that player's graveyard and an instant in the opponent's; after it none, one or two of: an instant is cast from hand, one is milled, the instant that was there is cast from the graveyard; then and in the player's next turn: which cards in either graveyard may be cast",
        |e| {
            let who = e.one(&[P0, P1]);
            let other = if who == P0 { P1 } else { P0 };
            let after: Vec<usize> = e.some(&[0, 1, 2]);
            let mut g = Game::new(Step::PrecombatMain, who);
            for p in [P0, P1] { g.put("Kalonian Tusker", p); }
            let growth = g.graveyard("Giant Growth", who);
            let divination = g.graveyard("Divination", who);
            let bears = g.graveyard("Grizzly Bears", who);
            let theirs = g.graveyard("Giant Growth", other);
            let milled = g.library("Lightning Bolt", who, 1)[0];
            for p in [P0, P1] { g.library("Forest", p, 12); }
            g.start();
            let past = g.play_through(who, "Past in Flames", &[]);
            // Those that have it: the two that were there. Past in Flames is
            // still on the stack as its effect begins, and has its own.
            let mut has: BTreeSet<ObjectId> = [growth, divination, past].into();
            let mut cards = vec![growth, divination, bears, theirs, milled, past];
            for a in &after {
                match a {
                    0 => cards.push(g.play_through(who, "Lightning Bolt", &[Target::Player(other)])),
                    1 => { let dream = g.play_through(who, "Dream Twist", &[Target::Player(who)]); has.insert(dream); cards.push(dream);
                        assert_eq!(g.zone(milled), Some(Zone::Graveyard)); }
                    _ => {
                        g.rich();
                        let own = g.state.objects_in_id_order().iter().find(|o| o.name == "Kalonian Tusker" && o.controller == who).unwrap().id;
                        g.cast(who, growth, &[obj(own)]);
                        g.resolve_top();
                        assert_eq!(g.zone(growth), Some(Zone::Exile), "{}", g.log());
                        has.remove(&growth);
                    }
                }
            }
            let held = |g: &mut Game, has: &BTreeSet<ObjectId>| {
                g.give_priority(who);
                g.rich();
                let may: BTreeSet<ObjectId> = g.legal().actions.iter().filter_map(|a| match a {
                    Action::CastSpell { object_id, .. } if cards.contains(object_id) && g.zone(*object_id) == Some(Zone::Graveyard) => Some(*object_id), _ => None }).collect();
                assert_eq!(&may, has, "{after:?}\n{}", g.log());
            };
            held(&mut g, &has);
            // Until end of turn: two turns on, what has it of its own is left.
            let turn = g.state.turn_number;
            while g.state.turn_number < turn + 2 { let on = if g.state.step == Step::Upkeep { Step::Draw } else { Step::Upkeep }; g.advance(on, &[], &[]); }
            g.advance(Step::PrecombatMain, &[], &[]);
            has.remove(&growth);
            has.remove(&divination);
            held(&mut g, &has);
        });
}

// ---------------------------------------------------------------------------
// CR 614.17a: "'Can't' effects must exist before the appropriate event
// occurs", and don't "'go back in time' and change something that's already
// happened."
// ---------------------------------------------------------------------------

/// What makes an attack or a block one that can't be, at a time a player may
/// cast an instant.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Cant {
    /// Moonmist makes the Human under Bonds of Faith a Werewolf, which can't
    /// attack (as the attacker) or block (as the blocker).
    BoundAttacker,
    BoundBlocker,
    /// The one blocker becomes a Vampire, which can't block the bearer of a
    /// Blazing Torch.
    Torch,
    /// Moonmist turns the Kruin Outlaw over: she and every Werewolf beside
    /// her have menace, and there is one blocker.
    Menace,
    MenaceBeside,
    /// Moonmist turns the Gatstaf Shepherd over: he has intimidate, and the
    /// blocker shares no color with him.
    Intimidate,
    /// Spare from Evil gives the attacker protection from what blocks it.
    Protection,
    /// Moonmist turns the Delver of Secrets over: it flies, and the blocker
    /// has neither flying nor reach.
    Flying,
    /// Cackling Counterpart makes another Crossway Vampire: "When this
    /// creature enters, target creature can't block this turn."
    Crossway,
}

#[test]
fn what_can_t_attack_or_block_now_has_attacked_and_blocked_all_the_same() {
    use Cant::*;
    every("either player's attack, the attacker or its one blocker coming to be under a \"can't\": Bonds of Faith on a Human that is one no longer, attacking or blocking; a blocker that becomes a Vampire before the bearer of a Blazing Torch; an attacker of one blocker that gains menace, of its own or from a Werewolf beside it, intimidate, flying or protection from what blocks it; or a blocker that a token copy of a Crossway Vampire says can't block this turn; in the main phase, once attackers are declared or once blockers are: what may attack and block, what does, and the damage",
        |e| {
            let what = e.one(&[BoundAttacker, BoundBlocker, Torch, Menace, MenaceBeside, Intimidate, Protection, Flying, Crossway]);
            let a = e.one(&[P0, P1]);
            let d = if a == P0 { P1 } else { P0 };
            let when = e.one(&[Step::PrecombatMain, Step::DeclareAttackers, Step::DeclareBlockers]);
            let mut g = Game::new(Step::PrecombatMain, a);
            for p in [P0, P1] { g.library("Forest", p, 8); }
            let attacker = g.put(match what {
                BoundAttacker | MenaceBeside => "Villagers of Estwald", Menace => "Kruin Outlaw", Intimidate => "Gatstaf Shepherd",
                Flying => "Delver of Secrets", BoundBlocker | Torch | Protection | Crossway => "Grizzly Bears" }, a);
            let blocker = match what {
                BoundAttacker => None,
                BoundBlocker => Some(g.put("Villagers of Estwald", d)),
                Intimidate => Some(g.put("Riot Devils", d)),
                _ => Some(g.put("Kalonian Tusker", d)),
            };
            let bearer = match what { BoundAttacker => Some(attacker), BoundBlocker => blocker, _ => None };
            if let Some(h) = bearer { g.put_on("Bonds of Faith", a, h); }
            if what == Torch { g.put_on("Blazing Torch", a, attacker); }
            let olivia = (what == Torch).then(|| g.put("Olivia Voldaren", a));
            if what == MenaceBeside { g.put("Kruin Outlaw", a); }
            let crossway = (what == Crossway).then(|| g.put("Crossway Vampire", a));
            g.start();
            let now = |g: &mut Game| match what {
                Torch => { g.activate(a, olivia.unwrap(), 0, &[obj(blocker.unwrap())]); g.resolve_top(); }
                Protection => { g.play_through(a, "Spare from Evil", &[]); }
                Crossway => {
                    g.play_through(a, "Cackling Counterpart", &[obj(crossway.unwrap())]);
                    g.choose(blocker.unwrap());
                    g.resolve_top();
                }
                _ => { g.play_through(d, "Moonmist", &[]); }
            };
            if when == Step::PrecombatMain { now(&mut g); }
            while g.state.awaiting_action.is_none() { g.pass(); }
            // Before the event the "can't" stops it.
            if what == BoundAttacker && when == Step::PrecombatMain {
                assert!(!matches!(g.state.awaiting_action, Some(AwaitingAction::DeclareAttackers)) || !matches!(g.legal().combat_prompt,
                    Some(CombatPrompt::ChooseAttackers { eligible, .. }) if eligible.contains(&attacker)), "{}", g.log());
                return;
            }
            g.attack(&[attacker]);
            if when == Step::DeclareAttackers { now(&mut g); }
            let mut blocked = false;
            if let Some(b) = blocker {
                while g.state.awaiting_action.is_none() && g.state.step != Step::CombatDamage && g.state.step != Step::PostcombatMain { g.pass(); }
                let may = matches!(g.state.awaiting_action, Some(AwaitingAction::DeclareBlockers { .. })) && g.may_block().contains(&(b, attacker));
                assert_eq!(may, when == Step::DeclareBlockers, "{what:?}\n{}", g.log());
                blocked = may;
                if matches!(g.state.awaiting_action, Some(AwaitingAction::DeclareBlockers { .. })) {
                    g.block(&if may { vec![(b, attacker)] } else { vec![] });
                }
            } else {
                while g.state.step != Step::DeclareBlockers || g.state.awaiting_action.is_some() { if g.state.awaiting_action.is_some() { g.block(&[]); } else { g.pass(); } }
            }
            if when == Step::DeclareBlockers { now(&mut g); }
            // After it, the attack and the block stand.
            let declared = |g: &Game| if let Some(c) = &g.state.combat {
                assert!(c.attackers.contains_key(&attacker), "{what:?} still attacks\n{}", g.log());
                assert_eq!(c.blocked_attackers.contains(&attacker), blocked, "{}", g.log());
                assert_eq!(c.blocker_assignments.get(&attacker).map_or(&[][..], |b| b.as_slice()), if blocked { vec![blocker.unwrap()] } else { vec![] }, "{}", g.log());
            };
            if g.state.step == Step::DeclareBlockers || g.state.step == Step::DeclareAttackers { declared(&g); }
            g.advance(Step::PostcombatMain, &[], &[]);
            // The damage each deals, by what it is once that has happened:
            // under Moonmist a Werewolf's alone.
            let (deals, takes, own_toughness, marked) = match what {
                BoundAttacker => (4, 0, 6, 0),
                BoundBlocker => (0, 4, 2, 0),
                Torch => (2, 3, 2, 1),
                Menace => (6, 0, 3, 0),
                MenaceBeside => (4, 0, 6, 0),
                Intimidate => (3, 0, 3, 0),
                Protection => (2, 0, 2, 0),
                Flying => (0, 0, 2, 0),
                Crossway => (2, 3, 2, 0),
            };
            if blocked {
                let b = blocker.unwrap();
                let toughness = match what { BoundBlocker => 6, _ => 3 };
                assert_eq!((g.life(a), g.life(d)), (20, 20), "{what:?} was blocked\n{}", g.log());
                assert_eq!(g.there(b), deals + marked < toughness, "{what:?}\n{}", g.log());
                assert_eq!(g.there(attacker), takes < own_toughness, "{what:?}\n{}", g.log());
            } else {
                assert_eq!((g.life(a), g.life(d)), (20, 20 - deals), "{what:?} was not blocked\n{}", g.log());
                assert!(g.there(attacker));
            }
        });
}

// ---------------------------------------------------------------------------
// CR 700.7: "If an ability uses a phrase such as 'this [something]' to
// identify an object, where [something] is a characteristic or other
// quality, it is referring to that particular object, even if it isn't the
// appropriate quality at the time."
// CR 707.11: "If an effect refers to a permanent by name, the effect still
// tracks that permanent even if it changes names or becomes a copy of
// something else."
// ---------------------------------------------------------------------------

/// How an ability comes to be on the stack.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Up {
    /// Its controller's upkeep begins, the opponent having cast this many
    /// spells in the turn before.
    Upkeep(usize),
    /// Its controller's end step begins.
    End,
    Attacks,
    IsBlocked,
    Blocks,
    /// Its controller casts an instant from hand, or one from the graveyard.
    Casts,
    CastsAgain,
    /// Its controller's Human dies.
    Dies,
    /// A Human enters under its controller's control.
    Enters,
    /// Its controller activates this ability of it.
    Activated(usize, Aim),
    Loyalty(usize, Aim),
    /// One damage leaves two loyalty counters on it.
    TwoLeft,
}
/// What an activated ability is aimed at.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Aim { Nothing, Foe, Human, Flier, Vampire, Opponent }

/// What can happen to its source while it waits.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Fate { Stays, TurnedOver, Taken, Gone, NewObject }

/// What there is to see of a permanent.
#[derive(Debug, Clone, PartialEq)]
struct Seen {
    name: String, power: i32, toughness: i32, controller: PlayerId, tapped: bool, damage: u32, shields: u32,
    plus: u32, loyalty: u32, study: u32, hatchling: u32, slime: u32, keywords: Vec<Keyword>,
}

/// One ability that names its own source: the face, the words of the line,
/// how it goes on the stack, what it does to that source and what it does
/// besides, which it does whether or not the source is there (CR 608.2h) if
/// the function says so.
struct Names {
    face: &'static str,
    says: &'static str,
    up: Up,
    itself: fn(&mut Seen, bool, &[Printed]),
    besides: fn(&Around, bool),
}
/// The board about it as its ability has resolved, and as it was before.
struct Around<'a> { g: &'a Game, before: &'a Game, who: PlayerId, other: PlayerId, foe: ObjectId, human: ObjectId, flier: ObjectId, vampire: ObjectId }
impl Around<'_> {
    fn damage(&self, id: ObjectId) -> u32 { self.g.state.get_object(id).map_or(99, |o| if o.zone == Zone::Battlefield { o.damage_marked } else { 99 }) }
    fn lost(&self, who: PlayerId) -> i32 { self.before.life(who) - self.g.life(who) }
}

/// "Transform this creature", unless it has transformed since the ability was
/// put on the stack (CR 701.27g).
fn turns(s: &mut Seen, already: bool, faces: &[Printed]) {
    if already { return; }
    let up = faces.iter().find(|f| f.name == s.name).expect("a face");
    let other = faces.iter().find(|f| f.card == up.card && f.back != up.back).expect("another face");
    // Garruk has none on either face.
    s.power += other.power.unwrap_or(0) - up.power.unwrap_or(0);
    s.toughness += other.toughness.unwrap_or(0) - up.toughness.unwrap_or(0);
    s.name.clone_from(&other.name);
    s.keywords = printed_keywords(other);
}
/// The keywords a face prints on a line of its own, of those watched here.
const WATCHED: [Keyword; 4] = [Keyword::Flying, Keyword::FirstStrike, Keyword::Defender, Keyword::Vigilance];
fn printed_keywords(face: &Printed) -> Vec<Keyword> {
    WATCHED.into_iter().zip(["Flying", "First strike", "Defender", "Vigilance"])
        .filter(|(_, w)| face.lines.iter().any(|l| l.eq_ignore_ascii_case(w))).map(|(k, _)| k).collect()
}
fn counter(s: &mut Seen, _: bool, _: &[Printed]) { s.plus += 1; s.power += 1; s.toughness += 1; }
fn unchanged(_: &mut Seen, _: bool, _: &[Printed]) {}
fn nothing(a: &Around, _: bool) { assert_eq!((a.damage(a.foe), a.damage(a.flier), a.lost(a.who), a.lost(a.other)), (0, 0, 0, 0), "{}", a.g.log()); }

fn abilities_that_name_their_source() -> Vec<Names> {
    use Up::*;
    let mut all = Vec::new();
    let mut add = |face, says, up, itself: fn(&mut Seen, bool, &[Printed]), besides: fn(&Around, bool)| all.push(Names { face, says, up, itself, besides });
    for face in ["Daybreak Ranger", "Gatstaf Shepherd", "Grizzled Outcasts", "Hanweir Watchkeep", "Instigator Gang", "Kruin Outlaw", "Mayor of Avabruck",
        "Reckless Waif", "Tormented Pariah", "Ulvenwald Mystics", "Village Ironsmith", "Villagers of Estwald"] {
        add(face, "if no spells were cast last turn, transform this creature.", Upkeep(0), turns, nothing);
    }
    for face in ["Nightfall Predator", "Gatstaf Howler", "Krallenhorde Wantons", "Bane of Hanweir", "Wildblood Pack", "Terror of Kruin Pass", "Howlpack Alpha",
        "Merciless Predator", "Rampaging Werewolf", "Ulvenwald Primordials", "Ironfang", "Howlpack of Estwald"] {
        add(face, "if a player cast two or more spells last turn, transform this creature.", Upkeep(2), turns, nothing);
    }
    add("Cloistered Youth", "you may transform this creature.", Upkeep(0), turns, nothing);
    add("Delver of Secrets", "transform this creature.", Upkeep(0), turns, nothing);
    add("Screeching Bat", "transform this creature.", Upkeep(0), turns, nothing);
    add("Stalking Vampire", "transform this creature.", Upkeep(0), turns, nothing);
    add("Thraben Sentry", "you may transform this creature.", Dies, turns, nothing);
    add("Homicidal Brute", "tap this creature, then transform it.", End, |s, already, f| { s.tapped = true; turns(s, already, f); }, nothing);
    add("Civilized Scholar", "untap this creature, then transform it.", Activated(0, Aim::Nothing),
        |s, already, f| { s.tapped = false; turns(s, already, f); }, nothing);
    add("Bloodline Keeper", "Transform this creature.", Activated(1, Aim::Nothing), turns, nothing);
    add("Ludevic's Test Subject", "Put a hatchling counter on this creature.", Activated(0, Aim::Nothing), |s, already, f| {
        s.hatchling += 1;
        if s.hatchling >= 5 { s.hatchling = 0; turns(s, already, f); }
    }, nothing);
    add("Ashmouth Hound", "this creature deals 1 damage to that creature.", IsBlocked, unchanged, |a, _| assert_eq!(a.damage(a.foe), 1, "{}", a.g.log()));
    add("Ashmouth Hound", "this creature deals 1 damage to that creature.", Blocks, unchanged, |a, _| assert_eq!(a.damage(a.foe), 1, "{}", a.g.log()));
    add("Burning Vengeance", "this enchantment deals 2 damage to any target.", CastsAgain, unchanged, |a, _| assert_eq!(a.lost(a.other), 2, "{}", a.g.log()));
    add("Heretic's Punishment", "This enchantment deals damage to that permanent or player equal to the greatest mana value among the milled cards.",
        Activated(0, Aim::Opponent), unchanged, |a, _| assert_eq!(a.lost(a.other), 3, "{}", a.g.log()));
    add("Skirsdag Cultist", "This creature deals 2 damage to any target.", Activated(0, Aim::Opponent), unchanged, |a, _| assert_eq!(a.lost(a.other), 2, "{}", a.g.log()));
    add("Stensia Bloodhall", "This land deals 2 damage to target player or planeswalker.", Activated(1, Aim::Opponent), unchanged,
        |a, _| assert_eq!(a.lost(a.other), 2, "{}", a.g.log()));
    add("Curse of the Pierced Heart", "this Aura deals 1 damage to that player", Upkeep(0), unchanged, |a, _| assert_eq!(a.lost(a.who), 1, "{}", a.g.log()));
    add("Rage Thrower", "this creature deals 2 damage to target player", Dies, unchanged, |a, _| assert_eq!(a.lost(a.other), 2, "{}", a.g.log()));
    add("Daybreak Ranger", "This creature deals 2 damage to target creature with flying.", Activated(0, Aim::Flier), unchanged,
        |a, _| assert_eq!(a.damage(a.flier), 2, "{}", a.g.log()));
    // A fight needs both there (CR 701.14b).
    add("Nightfall Predator", "This creature fights target creature.", Activated(1, Aim::Foe), |s, _, _| s.damage += 3,
        |a, same| assert_eq!(a.damage(a.foe), if same { 99 } else { 0 }, "{}", a.g.log()));
    for (face, says) in [("Champion of the Parish", Enters), ("Lumberknot", Dies), ("Unruly Mob", Dies), ("Village Cannibals", Dies)] {
        add(face, "put a +1/+1 counter on this creature.", says, counter, nothing);
    }
    add("Mikaeus, the Lunarch", "Put a +1/+1 counter on Mikaeus.", Activated(0, Aim::Nothing), counter, nothing);
    add("Grimgrin, Corpse-Born", "Untap Grimgrin and put a +1/+1 counter on it.", Activated(0, Aim::Nothing),
        |s, already, f| { s.tapped = false; counter(s, already, f); }, nothing);
    add("Grimgrin, Corpse-Born", "then put a +1/+1 counter on Grimgrin.", Attacks, counter, |a, _| assert_eq!(a.damage(a.foe), 99, "{}", a.g.log()));
    add("Galvanic Juggernaut", "untap this creature.", Dies, |s, _, _| s.tapped = false, nothing);
    add("Charmbreaker Devils", "this creature gets +4/+0 until end of turn.", Casts, |s, _, _| s.power += 4, nothing);
    add("Darkthicket Wolf", "This creature gets +2/+2 until end of turn.", Activated(0, Aim::Nothing), |s, _, _| { s.power += 2; s.toughness += 2; }, nothing);
    add("Feral Ridgewolf", "This creature gets +2/+0 until end of turn.", Activated(0, Aim::Nothing), |s, _, _| s.power += 2, nothing);
    add("Mindshrieker", "This creature gets +X/+X until end of turn", Activated(0, Aim::Opponent), |s, _, _| { s.power += 2; s.toughness += 2; },
        |a, _| assert_eq!(a.before.state.get_player(a.other).library_order.len(), a.g.state.get_player(a.other).library_order.len() + 1, "{}", a.g.log()));
    add("Kessig Wolf", "This creature gains first strike until end of turn.", Activated(0, Aim::Nothing), |s, _, _| s.keywords.push(Keyword::FirstStrike), nothing);
    add("Manor Gargoyle", "this creature loses defender and gains flying.", Activated(0, Aim::Nothing), |s, _, _| s.keywords = vec![Keyword::Flying], nothing);
    add("Manor Skeleton", "Regenerate this creature.", Activated(0, Aim::Nothing), |s, _, _| s.shields += 1, nothing);
    add("Ulvenwald Primordials", "Regenerate this creature.", Activated(0, Aim::Nothing), |s, _, _| s.shields += 1, nothing);
    add("Grimoire of the Dead", "Put a study counter on Grimoire of the Dead.", Activated(0, Aim::Nothing), |s, _, _| s.study += 1, nothing);
    add("Gutter Grime", "put a slime counter on this enchantment", Dies, |s, _, _| s.slime += 1, nothing);
    add("Olivia Voldaren", "Put a +1/+1 counter on Olivia Voldaren.", Activated(0, Aim::Foe), counter, |a, _| {
        assert_eq!(a.damage(a.foe), 1, "{}", a.g.log());
        assert!(a.g.state.subtypes_of(a.foe, reg()).iter().any(|s| s == "Vampire"));
    });
    add("Olivia Voldaren", "Gain control of target Vampire for as long as you control Olivia Voldaren.", Activated(1, Aim::Vampire), unchanged,
        |a, same| assert_eq!(a.g.state.get_object(a.vampire).unwrap().controller, if same { a.who } else { a.other }, "{}", a.g.log()));
    // Gone to its owner's hand it is no longer there to see, and is a new
    // object if a Phantasm is put onto the battlefield again.
    add("Lantern Spirit", "Return this creature to its owner's hand.", Activated(0, Aim::Nothing), |s, _, _| s.name.clear(), nothing);
    add("Mirror-Mad Phantasm", "This creature's owner shuffles it into their library.", Activated(0, Aim::Nothing), |s, _, _| s.controller = PlayerId(9),
        |a, same| assert_eq!(a.g.state.get_player(a.who).library_order.len() < a.before.state.get_player(a.who).library_order.len(), same
            && a.g.state.objects_in_zone(Zone::Graveyard, a.who).len() > a.before.state.objects_in_zone(Zone::Graveyard, a.who).len(), "{}", a.g.log()));
    // What is dealt to Garruk takes loyalty (CR 120.3c), a Bell-Ringer's one.
    add("Garruk Relentless", "Garruk deals 3 damage to target creature. That creature deals damage equal to its power to him.", Loyalty(0, Aim::Human), |s, _, _| s.loyalty -= 1,
        |a, _| assert_eq!(a.damage(a.human), 3, "{}", a.g.log()));
    add("Garruk Relentless", "transform him.", TwoLeft, turns, nothing);
    all
}

/// The abilities of the pool whose effect names their own source, "this
/// creature" (or whatever it is) or its name, by face and line.
fn lines_that_name_their_source(all: &[Printed]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for f in all {
        let short = f.name.split(',').next().unwrap();
        for l in &f.lines {
            let l = l.split_once(" — ").map_or(l.as_str(), |(_, r)| r);
            let effect = if let Some((_, effect)) = l.split_once(':').filter(|(cost, _)| !cost.contains('"')) {
                effect
            } else if ["When ", "Whenever ", "At "].iter().any(|w| l.starts_with(w)) {
                l.split_once(", ").map_or("", |(_, e)| e)
            } else { continue };
            let lower = effect.to_lowercase();
            let this = ["creature", "equipment", "aura", "enchantment", "artifact", "land", "planeswalker"].iter().any(|w| lower.contains(&format!("this {w}")));
            let named = effect.contains(short) || short.split(' ').next() == Some("Garruk") && effect.contains("Garruk");
            if this || named { out.push((f.name.clone(), l.to_string())); }
        }
    }
    out
}

fn seen(g: &Game, id: ObjectId) -> Option<Seen> {
    let o = g.state.get_object(id).filter(|o| o.zone == Zone::Battlefield)?;
    let n = |k| g.counters(id, k);
    let creature = g.state.is_creature(id, reg());
    Some(Seen {
        name: g.name(id), power: if creature { g.pt(id).0 } else { 0 }, toughness: if creature { g.pt(id).1 } else { 0 }, controller: o.controller,
        tapped: o.tapped, damage: o.damage_marked, shields: u32::from(o.regeneration_shields),
        plus: n(CounterType::PlusOnePlusOne), loyalty: n(CounterType::Loyalty), study: n(CounterType::Study), hatchling: n(CounterType::Hatchling), slime: n(CounterType::Slime),
        keywords: g.state.keywords_among(id, &WATCHED, reg()),
    })
}

/// One game: the ability `n` of `who`'s goes on the stack, its source meets
/// its fate, and the ability resolves.
fn it_means_that_very_object(all: &[Printed], n: &Names, who: PlayerId, fate: Fate) {
    let other = if who == P0 { P1 } else { P0 };
    let face = all.iter().find(|f| f.name == n.face).expect("a face of the pool");
    let early = matches!(n.up, Up::Upkeep(_));
    let mut g = Game::new(if early { Step::EndStep } else { Step::PrecombatMain }, if early || n.up == Up::Blocks { other } else { who });
    let foe = g.put("Kalonian Tusker", other);
    let flier = g.put("Chapel Geist", other);
    let vampire = g.put("Vampire Interloper", other);
    let bears = g.put("Grizzly Bears", who);
    let human = g.put("Village Bell-Ringer", who);
    let quarter = g.put("Ghost Quarter", other);
    if face.name == "Bloodline Keeper" { for _ in 0..4 { g.put("Vampire Interloper", who); } }
    // A Mikaeus put back with no counters is a 0/0.
    if face.name == "Mikaeus, the Lunarch" { g.put("Glorious Anthem", who); }
    let olivia = (face.name != "Olivia Voldaren").then(|| g.put("Olivia Voldaren", other));
    let s = if face.subtypes.iter().any(|t| t == "Curse") { attach_curse_to_player(&mut g.state, reg(), &face.card, who, who) } else { g.put(&face.card, who) };
    if face.back { mtg_engine::cards::helpers::transform_quietly(&mut g.state, s, reg()); }
    // Counters, so that it outlives an Olivia's ping and has something a new
    // object would not.
    if face.is("Creature") { g.state.add_counters(s, CounterType::PlusOnePlusOne, 3); }
    if face.is("Planeswalker") { set_loyalty(&mut g.state, s, 3); }
    if face.name == "Ludevic's Test Subject" { g.state.add_counters(s, CounterType::Hatchling, if fate == Fate::Taken { 3 } else { 4 }); }
    if n.up == Up::Dies || n.says.starts_with("Untap") { g.state.get_object_mut(s).unwrap().tapped = true; }
    g.hand("Riot Devils", who);
    g.library("Think Twice", who, 1);
    g.library("Riot Devils", who, 3);
    g.library("Kalonian Tusker", other, 4);
    let again = g.graveyard("Think Twice", who);
    g.start();
    let aim = |a: Aim| match a { Aim::Nothing => vec![], Aim::Foe => vec![obj(foe)], Aim::Human => vec![obj(human)], Aim::Flier => vec![obj(flier)], Aim::Vampire => vec![obj(vampire)], Aim::Opponent => vec![Target::Player(other)] };
    match n.up {
        Up::Upkeep(spells) => {
            for _ in 0..spells { g.play_through(other, "Giant Growth", &[obj(foe)]); }
            g.pass();
            while g.state.awaiting_action.is_none() && g.state.step != Step::Upkeep { g.pass(); }
        }
        Up::End => g.advance(Step::EndStep, &[], &[]),
        Up::Attacks => { while g.state.awaiting_action.is_none() { g.pass(); } g.attack(&[s]); g.choose(foe); }
        Up::IsBlocked => { while g.state.awaiting_action.is_none() { g.pass(); } g.attack(&[s]); while g.state.awaiting_action.is_none() { g.pass(); } g.block(&[(foe, s)]); }
        Up::Blocks => { while g.state.awaiting_action.is_none() { g.pass(); } g.attack(&[foe]); while g.state.awaiting_action.is_none() { g.pass(); } g.block(&[(s, foe)]); }
        Up::Casts => { g.play(who, "Giant Growth", &[obj(bears)]); }
        Up::CastsAgain => { g.rich(); g.cast(who, again, &[]); }
        Up::Dies => { g.play_through(other, "Doom Blade", &[obj(human)]); }
        Up::Enters => { g.play_through(who, "Doomed Traveler", &[]); }
        Up::Activated(index, a) => {
            if ["Grimgrin, Corpse-Born", "Skirsdag Cultist"].contains(&n.face) {
                g.rich();
                g.act_on(who, (n.face, "sacrificing the Bears"), |x| matches!(x, Action::ActivateAbility { object_id, targets, sacrifice: Some(b), .. }
                    if *object_id == s && *b == bears && targets.as_slice() == aim(a)));
            } else { g.activate(who, s, index, &aim(a)); }
            // A card to discard is part of the Grimoire's cost.
            while g.state.awaiting_action.is_some() { g.answer_somehow(); }
        }
        Up::Loyalty(index, a) => g.act(who, &Action::ActivateLoyaltyAbility { object_id: s, ability_index: index, targets: aim(a) }),
        Up::TwoLeft => { g.play_through(who, "Geistflame", &[obj(s)]); }
    }
    // Rage Thrower and Burning Vengeance: at the opponent.
    if g.state.awaiting_action.is_some() { g.answer(ResolvedChoice::ChosenTarget(Some(Target::Player(other)))); }
    let what = format!("{} \"{}\", p{}'s, {fate:?}", n.face, n.says, who.0);
    assert_eq!((g.top_source(), g.state.stack.last().is_some()), (s, true), "{what}\n{}", g.log());
    let height = g.state.stack.len();
    let creature = face.is("Creature");
    match fate {
        Fate::Stays => {}
        Fate::TurnedOver if creature => { g.play_through(other, "Moonmist", &[]); }
        Fate::TurnedOver => { g.play_through(other, "Geistflame", &[obj(s)]); g.resolve_top(); }
        Fate::Taken => {
            let olivia = olivia.expect("the opponent's");
            for index in [0, 1] { g.activate(other, olivia, index, &[obj(s)]); g.resolve_top(); }
        }
        // What has hexproof its own controller's spells find.
        Fate::Gone if creature => { g.play_through(who, "Swords to Plowshares", &[obj(s)]); }
        Fate::Gone if face.is("Planeswalker") => { g.play_through(other, "Lightning Bolt", &[obj(s)]); }
        Fate::Gone if face.is("Land") => { g.activate(other, quarter, 1, &[obj(s)]); g.resolve_top(); while g.state.awaiting_action.is_some() { g.answer_somehow(); } }
        Fate::Gone => { g.play_through(other, "Naturalize", &[obj(s)]); }
        Fate::NewObject => {
            g.mist(who, s);
            // Of a creature Grimoire of the Dead does it, once it has died;
            // of nothing else does a card do it while an ability waits. The
            // board is set so for them all.
            g.state.move_object(s, Zone::Battlefield, reg());
            if face.is("Planeswalker") { set_loyalty(&mut g.state, s, 3); }
            g.settle();
        }
    }
    // Charmbreaker Devils and Burning Vengeance see those spells too.
    while g.state.stack.len() > height { g.finish_to(height); }
    assert_eq!((g.top_source(), g.state.stack.len()), (s, height), "{what}\n{}", g.log());
    let same = matches!(fate, Fate::Stays | Fate::TurnedOver | Fate::Taken);
    let was = seen(&g, s);
    assert_eq!(was.is_some(), fate != Fate::Gone, "{what}\n{}", g.log());
    // Mana for a price the ability asks as it resolves.
    g.rich();
    let before = g.clone();
    g.resolve_top();
    while g.state.awaiting_action.is_some() { g.agree(); }
    let now = seen(&g, s);
    if same {
        let mut due = was.unwrap();
        (n.itself)(&mut due, fate == Fate::TurnedOver, all);
        if due.name.is_empty() {
            assert_eq!(g.zone(s), Some(Zone::Hand), "{what}\n{}", g.log());
        } else if due.controller == PlayerId(9) {
            // The Phantasm its owner put onto the battlefield is a new one.
            let new = now.unwrap_or_else(|| panic!("{what}\n{}", g.log()));
            assert_eq!((new.controller, new.plus, new.damage, new.tapped), (who, 0, 0, false), "{what}\n{}", g.log());
        } else {
            assert_eq!(now.as_ref(), Some(&due), "{what}\n{}", g.log());
        }
    } else {
        // Another object of the same card, or none: untouched.
        assert_eq!(now, was, "{what}\n{}", g.log());
    }
    (n.besides)(&Around { g: &g, before: &before, who, other, foe, human, flier, vampire }, same);
}

/// The fates the source of `n` can meet with the cards there are.
fn fates(all: &[Printed], n: &Names) -> Vec<Fate> {
    let face = all.iter().find(|f| f.name == n.face).unwrap_or_else(|| panic!("{} is no face", n.face));
    let human = face.subtypes.iter().any(|s| s == "Human");
    let hexproof = face.lines.iter().any(|l| l == "Hexproof");
    let mut out = vec![Fate::Stays, Fate::Gone];
    if face.double && face.is("Creature") && human || matches!(n.up, Up::Loyalty(..)) { out.push(Fate::TurnedOver); }
    if face.is("Creature") && !hexproof && n.face != "Olivia Voldaren" { out.push(Fate::Taken); }
    if !face.subtypes.iter().any(|s| s == "Aura") { out.push(Fate::NewObject); }
    out
}

fn played_for(by_name: bool, range: &str) {
    let all = faces();
    let table = abilities_that_name_their_source();
    // Every such ability of the pool is in the table, but the exchange of
    // Tree of Redemption, which has a range of its own (CR 701.12a).
    let missing: Vec<(String, String)> = lines_that_name_their_source(&all).into_iter()
        .filter(|(face, line)| face != "Tree of Redemption" && !table.iter().any(|n| n.face == face && line.contains(n.says))).collect();
    assert!(missing.is_empty(), "no game of {missing:#?}");
    let named = |n: &Names| {
        let short = n.face.split([',', ' ']).next().unwrap();
        n.face == "Garruk Relentless" || n.says.contains(short) && !n.says.to_lowercase().contains("this creature")
    };
    let table: Vec<&Names> = table.iter().filter(|n| named(n) == by_name).collect();
    for n in &table {
        let face = all.iter().find(|f| f.name == n.face).unwrap_or_else(|| panic!("{} is no face", n.face));
        assert!(face.lines.iter().any(|l| l.contains(n.says)), "{} does not say \"{}\": {:?}", n.face, n.says, face.lines);
    }
    every(range, |e| {
        let n = table[e.of(table.len())];
        let who = e.one(&[P0, P1]);
        let fate = e.one(&fates(&all, n));
        it_means_that_very_object(&all, n, who, fate);
    });
}

#[test]
fn this_creature_is_the_very_object_the_ability_is_of() {
    played_for(false, "every activated and triggered ability of the pool whose effect says \"this creature\", \"this enchantment\", \"this Aura\" or \"this land\", of either player's; with it on the stack its source stays as it is, is turned over by Moonmist where it can be, is taken by the opponent's Olivia Voldaren where it can be, leaves the battlefield, or leaves and is there again as a new object (an Aura, which would not be, aside): what becomes of that object and of all else it does");
}

#[test]
fn an_ability_that_names_its_source_means_that_permanent_by_any_name() {
    played_for(true, "every activated, triggered and loyalty ability of the pool whose effect calls its own source by its name (of Garruk Relentless, Olivia Voldaren, Grimgrin, Mikaeus and Grimoire of the Dead), of either player's; with it on the stack the source stays as it is, turns over and has another name where it can (Garruk), is taken by the opponent's Olivia Voldaren where it can be, leaves the battlefield, or leaves and is there again as a new object: what becomes of that permanent and of all else it does");
}

// ---------------------------------------------------------------------------
// CR 707.2b: "Once an object has been copied, changing the copiable values
// of the original object won't cause the copy to change."
// CR 707.3: "The copy's copiable values become the copied information, as
// modified by the copy's status (see rule 110.5). Objects that copy the
// object will use the new copiable values."
// CR 707.8, 707.8a: of a double-faced permanent the values of the face that
// is up; a token copy has both faces, unless it was "created with its own set
// of characteristics" and entered as a copy.
// CR 707.9a: an ability a copy effect gives "becomes part of the copiable
// values for the copy".
// ---------------------------------------------------------------------------

/// A way the pool has of making a copy.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Way {
    /// Cackling Counterpart: a token copy of a creature its caster controls.
    Counterpart,
    /// Evil Twin enters as a copy of a creature.
    Twin,
    /// Back from the Brink: a token copy of the creature card itself.
    Brink,
    /// Back from the Brink on an Evil Twin card: a token that is an Evil Twin
    /// and enters as a copy.
    BrinkTwin,
}

/// What a copy is by the rules above.
#[derive(Debug, Clone)]
struct Is {
    /// The face that is up.
    up: Printed,
    /// The face it turns over to, if it has two.
    under: Option<Printed>,
    /// Whether it has the ability an Evil Twin has besides what it copied.
    twin: bool,
    token: bool,
}

impl Is {
    /// The card itself with this face up.
    fn card(face: &Printed, all: &[Printed]) -> Self {
        let under = all.iter().find(|f| f.card == face.card && f.back != face.back).cloned();
        Self { up: face.clone(), under, twin: false, token: false }
    }
    /// What a copy of it made in this way is.
    fn copied(&self, way: Way, all: &[Printed]) -> Self {
        match way {
            // Both faces, and with the same one up; an Evil Twin's ability is
            // copied with the rest of it.
            Way::Counterpart => Self { token: true, ..self.clone() },
            // The card itself, which has no face up: its front.
            Way::Brink => Self { token: true, ..Self::card(all.iter().find(|f| f.card == self.up.card && !f.back).expect("a front"), all) },
            // The values of the face that is up, on an object of one face.
            Way::Twin => Self { under: None, twin: true, token: false, ..self.clone() },
            Way::BrinkTwin => Self { under: None, twin: true, token: true, ..self.clone() },
        }
    }
}

/// The object is what the rules say, on its Oracle record's word: everything
/// that is copied (CR 707.2), the ability of an Evil Twin, whether it is a
/// token.
fn is_what(g: &Game, id: ObjectId, is: &Is, when: &str) {
    let view = mtg_engine::view::GameView::for_player(&g.state, P0, reg());
    let v = view.battlefield.iter().find(|p| p.object_id == id).unwrap_or_else(|| panic!("{when}: not there\n{}", g.log()));
    let sorted = |mut v: Vec<String>| { v.sort(); v };
    let up = &is.up;
    let what = format!("{when}: {} should be {is:?}\n{}", v.name, g.log());
    assert_eq!(v.name, up.name, "{what}");
    assert_eq!(sorted(v.supertypes.iter().map(|t| format!("{t:?}")).collect()), sorted(up.supertypes.clone()), "{what}");
    assert_eq!(sorted(v.card_types.iter().map(|t| format!("{t:?}")).collect()), sorted(up.types.clone()), "{what}");
    assert_eq!(sorted(v.subtypes.clone()), sorted(up.subtypes.clone()), "{what}");
    let colors: Vec<Color> = Color::ALL.into_iter().filter(|c| v.colors.contains(c)).collect();
    assert_eq!(colors, up.colors, "{what}");
    if up.power.is_some() { assert_eq!((v.printed_power, v.printed_toughness, v.star_pt), (up.power, up.toughness, false), "{what}"); }
    else { assert!(v.star_pt, "{what}"); }
    assert_eq!(without_reminders(&v.oracle_text), up.lines, "{what}");
    let has: Vec<String> = v.granted_abilities.clone();
    assert_eq!(has.len(), usize::from(is.twin), "{has:?}, {what}");
    if is.twin { assert!(has[0].contains("Destroy target creature with the same name"), "{has:?}, {what}"); }
    assert_eq!(g.state.get_object(id).unwrap().is_token, is.token, "{what}");
}

/// The rules text, a line for each ability, without its reminder text.
fn without_reminders(text: &str) -> Vec<String> {
    let (mut out, mut depth) = (String::new(), 0);
    for ch in text.chars() {
        match ch { '(' => depth += 1, ')' => depth -= 1, _ if depth == 0 => out.push(ch), _ => {} }
    }
    out.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()
}

impl Game {
    /// P0 makes a copy of `it` in this way, and it is there with nothing its
    /// entering brings up done yet.
    fn copy(&mut self, way: Way, it: ObjectId) -> ObjectId {
        self.rich();
        match way {
            Way::Counterpart => {
                self.play_up_to(P0, "Cackling Counterpart", &[obj(it)]);
                let id = ObjectId(self.state.next_object_id);
                self.resolve_top();
                id
            }
            Way::Twin => {
                let id = self.play_through(P0, "Evil Twin", &[]);
                self.choose(it);
                id
            }
            Way::Brink | Way::BrinkTwin => {
                let brink = self.state.objects_in_id_order().iter().find(|o| o.name == "Back from the Brink" && o.zone == Zone::Battlefield).expect("there").id;
                let card = if way == Way::Brink { it } else { self.graveyard("Evil Twin", P0) };
                self.state.forget_events();
                self.settle();
                self.activate(P0, brink, usize::try_from(card.0).unwrap(), &[]);
                let id = ObjectId(self.state.next_object_id);
                self.resolve_top();
                if way == Way::BrinkTwin { self.choose(it); }
                id
            }
        }
    }
    /// The stack empties, and nothing on the way is chosen that is one of
    /// these, but where one of two legends is to be kept: the last of these.
    fn finish_sparing(&mut self, spared: &[ObjectId]) {
        while self.state.awaiting_action.is_some() || !self.state.stack.is_empty() {
            let Some(AwaitingAction::ResolutionChoice { choice, .. }) = &self.state.awaiting_action else {
                if self.state.awaiting_action.is_some() { self.answer_somehow(); } else { self.resolve_top(); }
                continue;
            };
            let legend = matches!(choice, ResolutionChoiceKind::ChooseTarget { effect: PendingEffect::LegendRuleKeep { .. }, .. });
            let kept = *spared.last().expect("something is spared");
            let answers: Vec<ResolvedChoice> = self.legal().actions.into_iter().filter_map(|a| match a { Action::ResolveChoice { choice } => Some(choice), _ => None }).collect();
            let answer = answers.iter().find(|a| match a {
                ResolvedChoice::ChosenTarget(Some(Target::Object(id))) => if legend { *id == kept } else { !spared.contains(id) },
                _ => !legend,
            }).or(answers.first()).expect("an answer").clone();
            self.answer(answer);
        }
    }
}

/// The creature faces that are copied here. Evil Twin and Essence of the
/// Wild, which are copies of something else as they enter or make what enters
/// one, are copied in tests of their own.
fn copied_faces() -> Vec<Printed> { creatures().into_iter().filter(plain).collect() }

/// A board to copy `face` on: what keeps a creature of no toughness of its
/// own there, a creature card in each graveyard that is another than it, and
/// Back from the Brink.
fn copy_board(face: &str) -> Game {
    let mut g = Game::new(Step::PrecombatMain, P0);
    for p in [P0, P1] {
        g.put("Glorious Anthem", p);
        g.graveyard(if face == "Riot Devils" { "Goblin Piker" } else { "Riot Devils" }, p);
        g.library("Forest", p, 8);
    }
    g.put("Back from the Brink", P0);
    g
}

#[test]
fn a_copy_stays_what_it_copied_whatever_becomes_of_the_original() {
    let all = faces();
    let copied = copied_faces();
    let kept = Kept::new();
    // Whether Olivia has made the original a Vampire "in addition to its
    // other types", and what it is with that.
    let vampire = |face: &Printed, changed: bool| changed && !face.lines.iter().any(|l| l.contains("rotection from Vampires"));
    let besides = |is: &Is, vampire: bool| {
        let mut is = is.clone();
        if vampire && !is.up.subtypes.iter().any(|t| t == "Vampire") { is.up.subtypes.push("Vampire".into()); }
        is
    };
    every("each creature of the pool but Evil Twin and Essence of the Wild, each double-faced one with either face up, copied by Cackling Counterpart, by an Evil Twin, and by an Evil Twin token of Back from the Brink; the original as printed, or tapped with two +1/+1 counters, a Giant Growth and three damage on it and a Vampire besides by Olivia Voldaren (but where it has protection from her) as it is copied; and then it stays, turns over if it can, is taken by Traitorous Blood unless it is the opponent's and has hexproof, is exiled, or is returned to its owner's hand: what the copy is before that and after",
        |e| {
            let face = e.one(&copied);
            let way = e.one(&[Way::Counterpart, Way::Twin, Way::BrinkTwin]);
            let changed = e.yes();
            let (mut g, original, copy, base) = kept.board((face.name.clone(), way, changed), || {
                let mut g = copy_board(&face.card);
                // A creature of the opponent's where the copy may be of one:
                // two legends of one name would not both stay.
                let whose = if way == Way::Counterpart { P0 } else { P1 };
                let original = g.put(&face.card, whose);
                if face.back { mtg_engine::cards::helpers::transform_quietly(&mut g.state, original, reg()); }
                // An Olivia of the original's controller, whose creature may
                // have hexproof, or of the other's beside another Olivia.
                let hers = if (face.name == "Olivia Voldaren") == (whose == P0) { P1 } else { P0 };
                let olivia = vampire(&face, changed).then(|| g.put("Olivia Voldaren", hers));
                g.start();
                if changed {
                    g.state.add_counters(original, CounterType::PlusOnePlusOne, 2);
                    if let Some(olivia) = olivia {
                        g.activate(hers, olivia, 0, &[obj(original)]);
                        g.resolve_top();
                        g.state.cease_to_exist(olivia);
                        g.finish_sparing(&[original]);
                        assert!(g.state.subtypes_of(original, reg()).iter().any(|t| t == "Vampire"), "{}", g.log());
                    }
                    g.play_through(whose, "Giant Growth", &[obj(original)]);
                    g.finish_sparing(&[original]);
                    let o = g.state.get_object_mut(original).unwrap();
                    (o.damage_marked, o.tapped) = (3, true);
                }
                let base = Is::card(&face, &all);
                is_what(&g, original, &besides(&base, vampire(&face, changed)), "the card itself");
                let copy = g.copy(way, original);
                let due = base.copied(way, &all);
                is_what(&g, copy, &due, "as it enters");
                assert_eq!(g.state.get_object(copy).unwrap().tapped, due.up.lines.iter().any(|l| l.contains("enters tapped")), "{}", g.log());
                g.finish_sparing(&[original, copy]);
                is_what(&g, copy, &due, "once what its entering does is done");
                (g, original, copy, base)
            });
            let due = base.copied(way, &all);
            // Of what the original had besides, it has nothing.
            let o = g.state.get_object(copy).unwrap();
            assert_eq!(o.damage_marked, 0, "{}", g.log());
            // An opponent's creature with hexproof is none P0 can aim at.
            let whose = g.state.get_object(original).map_or(P0, |o| o.controller);
            let safe = whose == P1 && base.up.lines.iter().any(|l| l == "Hexproof");
            match if !g.there(original) { 0 } else if safe { e.one(&[0, 1, 3, 4]) } else { e.of(5) } {
                0 => {}
                1 => { mtg_engine::cards::helpers::transform_quietly(&mut g.state, original, reg()); g.settle();
                    let turned = base.under.as_ref().map_or(base.clone(), |u| Is::card(u, &all));
                    is_what(&g, original, &besides(&turned, vampire(&face, changed)), "the original"); }
                2 => { g.play_through(P0, "Traitorous Blood", &[obj(original)]); }
                3 => { g.play_through(whose, "Swords to Plowshares", &[obj(original)]); }
                _ => g.mist(whose, original),
            }
            g.finish_sparing(&[original, copy]);
            // Two of one legend under one player: the copy was kept.
            is_what(&g, copy, &due, "after that");
        });
}

#[test]
fn a_copy_of_a_copy_is_what_the_first_copied_with_what_it_was_given() {
    let all = faces();
    let copied = copied_faces();
    let ways = [Way::Counterpart, Way::Twin, Way::BrinkTwin, Way::Brink];
    let kept = Kept::new();
    every("each creature of the pool but Evil Twin and Essence of the Wild, each double-faced one with either face up, copied by Cackling Counterpart, by an Evil Twin, by an Evil Twin token of Back from the Brink, and as a card by Back from the Brink; that copy copied in none or in each of the first three ways; and the last one told to transform, twice where it has two faces: what each is, the ability the Twin gives it, what that may be aimed at, and what it destroys",
        |e| {
            let face = e.one(&copied);
            let first = ways[e.of(if face.back { 3 } else { 4 })];
            let (mut g, original, mut it, mut is) = kept.board((face.name.clone(), first), || {
                let mut g = copy_board(&face.card);
                let original = if first == Way::Brink { g.graveyard(&face.card, P0) }
                    else { g.put(&face.card, if first == Way::Counterpart { P0 } else { P1 }) };
                if face.back { mtg_engine::cards::helpers::transform_quietly(&mut g.state, original, reg()); }
                g.start();
                let is = Is::card(&face, &all).copied(first, &all);
                let it = g.copy(first, original);
                is_what(&g, it, &is, "the first copy");
                g.finish_sparing(&[original, it]);
                is_what(&g, it, &is, "the first copy, there");
                (g, original, it, is)
            });
            if let Some(&second) = [None, Some(Way::Counterpart), Some(Way::Twin), Some(Way::BrinkTwin)][e.of(4)].as_ref() {
                is = is.copied(second, &all);
                let next = g.copy(second, it);
                is_what(&g, next, &is, "the copy of it");
                g.finish_sparing(&[original, it, next]);
                it = next;
            }
            // CR 701.27a, 701.27d: only what has two faces turns over.
            for _ in 0..if is.under.is_some() { 2 } else { 1 } {
                mtg_engine::cards::helpers::transform_quietly(&mut g.state, it, reg());
                g.settle();
                if let Some(under) = is.under.take() { is.under = Some(std::mem::replace(&mut is.up, under)); }
                is_what(&g, it, &is, "turned over");
            }
            // The Twin's ability, and only where there is one.
            g.state.get_object_mut(it).unwrap().summoning_sick = false;
            g.state.get_object_mut(it).unwrap().tapped = false;
            g.give_priority(P0);
            g.rich();
            let twin = reg().get_id_by_name("Evil Twin");
            let mut offered: Vec<ObjectId> = g.legal().actions.iter().filter_map(|a| match a {
                Action::ActivateAbility { object_id, source_card_id, targets, .. } if *object_id == it && *source_card_id == twin => match targets.as_slice() {
                    [Target::Object(t)] => Some(*t), other => panic!("aimed at {other:?}") },
                _ => None,
            }).collect();
            offered.sort();
            // Every creature of its name, but one of the opponent's with
            // hexproof.
            let due: Vec<ObjectId> = if !is.twin { vec![] } else { g.field().into_iter()
                .filter(|&(id, who)| g.name(id) == is.up.name && !(who == P1 && is.up.lines.iter().any(|l| l == "Hexproof"))).map(|(id, _)| id).collect() };
            assert_eq!(offered, due, "{} {is:?}\n{}", is.up.name, g.log());
            if let Some(&t) = due.first() {
                let holds = g.state.has_keyword(t, Keyword::Indestructible, reg());
                g.act_on(P0, "the Twin's ability", |a| matches!(a, Action::ActivateAbility { object_id, source_card_id, targets, .. }
                    if *object_id == it && *source_card_id == twin && targets.as_slice() == [obj(t)]));
                assert!(g.state.get_object(it).unwrap().tapped);
                g.resolve_top();
                assert_eq!(g.there(t), holds, "{}", g.log());
            }
        });
}

/// A kind of creature token, in the words of the ability that creates it: "a
/// 1/1 white Spirit creature token with flying".
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Kind {
    /// `None` for Gutter Grime's Ooze, whose ability says how large it is.
    size: Option<(i32, i32)>,
    color: String,
    subtype: String,
    /// The keyword it has, or the whole of the ability in quotation marks.
    has: String,
}

/// The kinds of creature token the abilities of the pool create, off the
/// Oracle records.
fn kinds(all: &[Printed]) -> BTreeSet<Kind> {
    let mut out = BTreeSet::new();
    for line in all.iter().flat_map(|f| &f.lines) {
        for (at, found) in line.match_indices(" creature token") {
            let mut words = line[..at].rsplit(' ');
            let mut word = || words.next().unwrap_or_default().to_string();
            let (subtype, color, size) = (word(), word(), word());
            let size = size.split_once('/').and_then(|(p, t)| Some((p.parse().ok()?, t.parse().ok()?)));
            let after = line[at + found.len()..].trim_start_matches('s');
            let has = after.strip_prefix(" with ").map_or(String::new(), |rest| match rest.strip_prefix('"') {
                Some(quoted) => quoted.split('"').next().unwrap().to_string(),
                None => rest.chars().take_while(char::is_ascii_alphabetic).collect(),
            });
            out.insert(Kind { size, color, subtype, has });
        }
    }
    out
}

/// P0 has a card of the pool create a token of this kind. The board has two
/// Grizzly Bears of P0's.
fn create(g: &mut Game, kind: &Kind, bears: [ObjectId; 2]) {
    let use_it = |g: &mut Game, name: &str, index: usize| {
        let it = g.put(name, P0);
        g.start();
        g.state.creature_died_this_turn = true;
        g.activate(P0, it, index, &[]);
        while g.state.awaiting_action.is_some() { g.answer_somehow(); }
        g.resolve_top();
    };
    let garruk = |g: &mut Game, back: bool, index: usize| {
        let it = g.put("Garruk Relentless", P0);
        if back { mtg_engine::cards::helpers::transform_quietly(&mut g.state, it, reg()); }
        set_loyalty(&mut g.state, it, 3);
        g.start();
        g.act_on(P0, index, |a| matches!(a, Action::ActivateLoyaltyAbility { object_id, ability_index, .. } if *object_id == it && *ability_index == index));
        g.resolve_top();
    };
    match (kind.color.as_str(), kind.subtype.as_str()) {
        ("white", "Spirit") => { g.start(); g.play_through(P0, "Midnight Haunting", &[]); }
        ("black", "Zombie") => { g.start(); g.play_through(P0, "Moan of the Unhallowed", &[]); }
        ("green", "Spider") => { g.start(); g.play_through(P0, "Spider Spawning", &[]); }
        ("black", "Vampire") => use_it(g, "Bloodline Keeper", 0),
        ("black", "Demon") => use_it(g, "Skirsdag High Priest", 0),
        ("blue", "Homunculus") => { use_it(g, "Stitcher's Apprentice", 0); g.choose(bears[0]); }
        ("green", "Wolf") => garruk(g, false, 1),
        ("black", "Wolf") => garruk(g, true, 10),
        ("white", "Angel") => {
            let geist = g.put("Geist of Saint Traft", P0);
            g.start();
            while g.state.awaiting_action.is_none() { g.pass(); }
            g.attack(&[geist]);
            g.resolve_top();
        }
        ("green", "Ooze") => {
            g.put("Gutter Grime", P0);
            g.start();
            g.play_through(P1, "Doom Blade", &[obj(bears[0])]);
            g.resolve_top();
        }
        _ => panic!("nothing here makes {kind:?}"),
    }
}

/// CR 111.3: the characteristic values that an effect gives a token it creates
/// "are functionally equivalent to the characteristic values that are printed
/// on a card; for example, they define the token's copiable values."
#[test]
fn a_copy_of_a_token_is_what_the_token_was_created_as() {
    let all = faces();
    let kinds: Vec<Kind> = kinds(&all).into_iter().collect();
    assert_eq!(kinds.len(), 10, "{kinds:#?}");
    let kept = Kept::new();
    every("each kind of creature token the pool creates, by a card that creates it, copied by Cackling Counterpart, by an Evil Twin and by an Evil Twin token of Back from the Brink, the Angel, which attacks and is gone after combat, by Cackling Counterpart alone; what is copied being as it was made, or a Vampire besides by Olivia Voldaren; the token then stays or is exiled, and of the Ooze another creature dies or the Gutter Grime is destroyed; and the copy is copied in none or in each of those ways: what each of them is",
        |e| {
            let kind = e.one(&kinds);
            let (angel, ooze) = (kind.subtype == "Angel", kind.subtype == "Ooze");
            let way = if angel { Way::Counterpart } else { e.one(&[Way::Counterpart, Way::Twin, Way::BrinkTwin]) };
            let changed = e.yes();
            // "It becomes a Vampire in addition to its other types", which is
            // no part of what is copied of it.
            let made_a_vampire = |g: &mut Game, id: ObjectId| if changed {
                let olivia = g.put("Olivia Voldaren", P1);
                g.rich();
                g.activate(P1, olivia, 0, &[obj(id)]);
                g.resolve_top();
                g.state.cease_to_exist(olivia);
                assert!(g.state.has_subtype(id, "Vampire", reg()), "{}", g.log());
            };
            // Under two Glorious Anthems of P0's, everything two larger, so
            // that an Ooze of no slime survives the damage.
            let held = |g: &Game, id: ObjectId, slime: i32, vampire: bool, twin: bool, token: bool, when: &str| {
                let what = format!("{when}: {} of {kind:?}\n{}", g.name(id), g.log());
                assert!(g.there(id), "{what}");
                let (power, toughness) = kind.size.unwrap_or((slime, slime));
                assert_eq!(g.pt(id), (power + 2, toughness + 2), "{what}");
                assert_eq!(g.name(id), format!("{} Token", kind.subtype), "{what}");
                let mut subtypes = vec![kind.subtype.clone()];
                if vampire && kind.subtype != "Vampire" { subtypes.push("Vampire".into()); }
                assert_eq!(g.state.subtypes_of(id, reg()), subtypes, "{what}");
                assert_eq!(g.state.card_types_of(id, reg()), vec![CardType::Creature], "{what}");
                assert_eq!(g.state.colors_of(id, reg()).iter().map(|c| format!("{c:?}").to_lowercase()).collect::<Vec<_>>(), vec![kind.color.clone()], "{what}");
                assert_eq!(g.state.keywords_among(id, &Keyword::ALL, reg()).iter().map(|k| format!("{k:?}").to_lowercase()).collect::<Vec<_>>(),
                    if ooze || kind.has.is_empty() { vec![] } else { vec![kind.has.clone()] }, "{what}");
                let view = mtg_engine::view::GameView::for_player(&g.state, P1, reg());
                let v = view.battlefield.iter().find(|p| p.object_id == id).expect("there");
                assert_eq!((v.granted_abilities.len(), v.is_token), (usize::from(twin), token), "{what}");
                // With its Grime gone the Ooze has nothing left to read.
                if ooze && slime > 0 { assert_eq!(v.oracle_text, kind.has, "{what}"); }
            };
            let (mut g, original, copy, bears) = kept.board((kind.clone(), way, changed), || {
                let mut g = copy_board("");
                g.put("Glorious Anthem", P0);
                let bears = [g.put("Grizzly Bears", P0), g.put("Grizzly Bears", P0)];
                create(&mut g, &kind, bears);
                let original = g.state.objects_in_id_order().iter().rfind(|o| o.is_token && o.zone == Zone::Battlefield).expect("a token").id;
                held(&g, original, 1, false, false, true, "the token");
                made_a_vampire(&mut g, original);
                held(&g, original, 1, changed, false, true, "the token a Vampire");
                let copy = g.copy(way, original);
                held(&g, copy, 1, false, way != Way::Counterpart, way != Way::Twin, "the copy");
                assert!(g.state.stack.is_empty() && g.state.awaiting_action.is_none(), "{}", g.log());
                (g, original, copy, bears)
            });
            let mut slime = 1;
            if angel {
                // "Exile that token at end of combat": that token, and not
                // the copy of it.
                g.advance(Step::PostcombatMain, &[], &[]);
                assert_eq!(g.zone(original), None, "{}", g.log());
            } else {
                match e.of(if ooze { 4 } else { 2 }) {
                    0 => {}
                    1 => { g.play_through(P1, "Swords to Plowshares", &[obj(original)]); assert_eq!(g.zone(original), None); }
                    2 => { g.play_through(P1, "Doom Blade", &[obj(bears[1])]); g.resolve_top(); slime = 2; }
                    _ => {
                        let grime = g.state.objects_in_id_order().iter().find(|o| o.name == "Gutter Grime").expect("there").id;
                        g.play_through(P1, "Naturalize", &[obj(grime)]);
                        slime = 0;
                    }
                }
            }
            if g.there(original) { held(&g, original, slime, changed, false, true, "the token, after that"); }
            held(&g, copy, slime, false, way != Way::Counterpart, way != Way::Twin, "the copy, after that");
            if let Some(&second) = [None, Some(Way::Counterpart), Some(Way::Twin), Some(Way::BrinkTwin)][e.of(4)].as_ref() {
                made_a_vampire(&mut g, copy);
                let last = g.copy(second, copy);
                held(&g, last, slime, false, way != Way::Counterpart || second != Way::Counterpart, second != Way::Twin, "the copy of the copy");
                held(&g, copy, slime, changed, way != Way::Counterpart, way != Way::Twin, "and the copy");
            }
        });
}

/// The faces left out above. CR 707.5: "If the text that's being copied
/// includes any abilities that replace the enters-the-battlefield event (such
/// as 'enters with' or 'as [this] enters' abilities), those abilities will
/// take effect." An Evil Twin that copied nothing has such an ability, so
/// what copies it may still be a copy of a creature.
#[test]
fn a_copy_of_an_evil_twin_that_copied_nothing_may_copy_a_creature_itself() {
    let all = faces();
    let face = |n: &str| all.iter().find(|f| f.name == n).expect("a face of the pool").clone();
    every("an Evil Twin that copied nothing, kept by a Glorious Anthem, copied by Cackling Counterpart, by an Evil Twin and by an Evil Twin token of Back from the Brink, and an Evil Twin card copied by Back from the Brink; the copy enters as it is, or as a copy of a Grizzly Bears, of a Gatstaf Howler, of an Evil Twin that copied the Bears or of a token copy of the Howler; and the copy of that copy which Cackling Counterpart makes",
        |e| {
            let way = e.one(&[Way::Counterpart, Way::Twin, Way::BrinkTwin, Way::Brink]);
            let mut g = copy_board("Evil Twin");
            let (bears, howler) = (g.put("Grizzly Bears", P1), g.put("Gatstaf Shepherd", P0));
            mtg_engine::cards::helpers::transform_quietly(&mut g.state, howler, reg());
            g.start();
            let another = g.copy(Way::Twin, bears);
            let token = g.copy(Way::Counterpart, howler);
            let original = if way == Way::Brink { g.graveyard("Evil Twin", P0) } else {
                let id = g.play_through(P0, "Evil Twin", &[]);
                g.answer(ResolvedChoice::ChosenTarget(None));
                id
            };
            let evil = Is::card(&face("Evil Twin"), &all);
            if way != Way::Brink { is_what(&g, original, &evil, "a Twin that copied nothing"); }
            let copy = g.copy(way, original);
            // What it is with nothing chosen, which is what it is asked as.
            let plain = evil.copied(way, &all);
            let what = [None, Some((bears, face("Grizzly Bears"))), Some((howler, face("Gatstaf Howler"))),
                Some((another, face("Grizzly Bears"))), Some((token, face("Gatstaf Howler")))][e.of(5)].clone();
            g.answer(ResolvedChoice::ChosenTarget(what.as_ref().map(|(id, _)| obj(*id))));
            let is = what.map_or(plain.clone(), |(_, up)| Is { up, under: None, twin: true, token: plain.token });
            is_what(&g, copy, &is, "as it enters");
            assert!(g.state.stack.is_empty() && g.state.awaiting_action.is_none(), "{}", g.log());
            if is.up.name != "Evil Twin" {
                let last = g.copy(Way::Counterpart, copy);
                is_what(&g, last, &is.copied(Way::Counterpart, &all), "the copy of it");
                is_what(&g, copy, &is, "and it");
            }
        });
}

/// Mirror-Mad Phantasm: "This creature's owner shuffles it into their
/// library. If that player does, they reveal cards from the top of that
/// library until a card named Mirror-Mad Phantasm is revealed. That player
/// puts that card onto the battlefield and all other cards revealed this way
/// into their graveyard." It alone of the abilities of the pool asks for a
/// card of a name, and what is a Phantasm by copying is no such card: "If no
/// card named Mirror-Mad Phantasm is revealed (possibly because it was a card
/// copying Mirror-Mad Phantasm or it was a token), all cards from that library
/// will be put into their owner's graveyard."
#[test]
fn a_copy_of_mirror_mad_phantasm_is_no_card_of_that_name_in_a_library() {
    every("a Mirror-Mad Phantasm that is the card, a token copy of Cackling Counterpart or an Evil Twin, of either player's; its owner's library of none to five Forests, with another card of that name among them or without; that player uses its ability: what is on the battlefield, in the library and in the graveyard",
        |e| {
            let form = e.one(&FORMS);
            let who = e.one(&[P0, P1]);
            let (cards, another) = (e.of(6), e.yes());
            let mut g = Game::new(Step::PrecombatMain, who);
            let phantasm = g.put("Mirror-Mad Phantasm", who);
            g.start();
            let it = match form {
                Form::Card => phantasm,
                Form::Token => { let id = ObjectId(g.state.next_object_id + 1); g.play_through(who, "Cackling Counterpart", &[obj(phantasm)]); id }
                Form::Twin => { let id = g.play_through(who, "Evil Twin", &[]); g.choose(phantasm); id }
            };
            assert_eq!((g.there(it), g.name(it)), (true, "Mirror-Mad Phantasm".to_string()), "{}", g.log());
            g.state.add_counters(it, CounterType::PlusOnePlusOne, 1);
            let mut library = g.library("Forest", who, cards);
            if another { library.extend(g.library("Mirror-Mad Phantasm", who, 1)); }
            if form != Form::Token { library.push(it); }
            let mut field: BTreeSet<ObjectId> = g.field().iter().map(|&(id, _)| id).collect();
            let before: BTreeSet<ObjectId> = g.state.objects_in_zone(Zone::Graveyard, who).iter().map(|o| o.id).collect();
            g.activate(who, it, 0, &[]);
            g.resolve_top();
            field.remove(&it);
            // The cards of that name in the library, one of which is found.
            let names: Vec<ObjectId> = library.iter().copied().filter(|&c| if c == it { form == Form::Card } else { another && Some(&c) == library.get(cards) }).collect();
            let found: Vec<ObjectId> = g.field().iter().map(|&(id, _)| id).filter(|id| !field.contains(id)).collect();
            assert_eq!(found.len(), names.len().min(1), "{}", g.log());
            assert!(found.iter().all(|f| names.contains(f)), "{}", g.log());
            assert!(field.iter().all(|&id| g.there(id)));
            for &f in &found { assert_eq!((g.pt(f), g.counters(f, CounterType::PlusOnePlusOne)), ((5, 1), 0), "a new object\n{}", g.log()); }
            let left = g.state.get_player(who).library_order.clone();
            let gone: BTreeSet<ObjectId> = g.state.objects_in_zone(Zone::Graveyard, who).iter().map(|o| o.id).filter(|id| !before.contains(id)).collect();
            if names.is_empty() { assert!(left.is_empty(), "the whole library was revealed\n{}", g.log()); }
            // The other of two is where the shuffle put it, below the first.
            for n in names.iter().filter(|n| !found.contains(n)) { assert!(left.contains(n), "{}", g.log()); }
            let every: BTreeSet<ObjectId> = left.iter().copied().chain(gone.iter().copied()).chain(found.iter().copied()).collect();
            assert_eq!((every.len(), &every), (left.len() + gone.len() + found.len(), &library.iter().copied().collect()), "each card is in one place\n{}", g.log());
            // A token in a library ceases to exist (CR 111.7).
            assert_eq!(g.zone(it).is_none(), form == Form::Token);
            if form == Form::Twin { assert_eq!(g.name(it), "Evil Twin"); }
        });
}

// ---------------------------------------------------------------------------
// CR 707.2c: "If a static ability generates a continuous effect that's a copy
// effect, the copiable values that effect grants are determined only at the
// time that effect first starts to apply." Essence of the Wild: "Creatures you
// control enter as a copy of this creature."
// ---------------------------------------------------------------------------

#[test]
fn what_enters_as_an_essence_of_the_wild_is_what_that_was_then() {
    let all = faces();
    let essence = all.iter().find(|f| f.name == "Essence of the Wild").expect("a card of the pool").clone();
    let cards: Vec<Printed> = creatures().into_iter().filter(|f| !f.back).collect();
    let bears = cards.iter().find(|f| f.name == "Grizzly Bears");
    let kept = Kept::new();
    // `None` is the two tokens.
    let entering: Vec<Option<&Printed>> = cards.iter().map(Some).chain([None]).collect();
    every("an Essence of the Wild that is the card, a token copy of it or an Evil Twin that copied the opponent's, as printed or with two +1/+1 counters, a Giant Growth and three damage on it, and there still or taken by the opponent's Olivia Voldaren; what enters each creature card of the pool, cast by the first player with a creature dead that turn, or two Spirit tokens, and where that Essence is grown or taken a Grizzly Bears or the tokens; then the first Essence stays, is exiled, or shrinks; and another creature enters: what each of them is",
        |e| {
            let (form, grown, taken) = (e.one(&FORMS), e.yes(), e.yes());
            let (mut g, first, olivia) = kept.board((form, grown, taken), || {
                let mut g = Game::new(Step::PrecombatMain, P0);
                for p in [P0, P1] { g.graveyard("Riot Devils", p); g.graveyard("Riot Devils", p); g.graveyard("Riot Devils", p); g.library("Forest", p, 8); }
                let theirs = g.put("Essence of the Wild", if form == Form::Twin { P1 } else { P0 });
                let olivia = g.put("Olivia Voldaren", P1);
                g.start();
                let first = match form {
                    Form::Card => theirs,
                    Form::Token => {
                        let id = g.copy(Way::Counterpart, theirs);
                        g.play_through(P1, "Swords to Plowshares", &[obj(theirs)]);
                        id
                    }
                    Form::Twin => g.copy(Way::Twin, theirs),
                };
                if form == Form::Twin { g.play_through(P0, "Swords to Plowshares", &[obj(theirs)]); }
                let first_is = Is { up: essence.clone(), under: None, twin: form == Form::Twin, token: form == Form::Token };
                is_what(&g, first, &first_is, "the first Essence");
                if grown {
                    g.state.add_counters(first, CounterType::PlusOnePlusOne, 2);
                    g.play_through(P0, "Giant Growth", &[obj(first)]);
                    g.state.get_object_mut(first).unwrap().damage_marked = 3;
                }
                if taken { for index in [0, 1] { g.activate(P1, olivia, index, &[obj(first)]); g.resolve_top(); } }
                g.state.creature_died_this_turn = true;
                (g, first, olivia)
            });
            let x = if taken || grown { e.one(&[bears, None]) } else { e.one(&entering) };
            let mut ids: Vec<(ObjectId, Is)> = Vec::new();
            // What enters under a player is an Essence if one is that
            // player's: 6/6, green, with that text alone and what the Twin's
            // copy effect added to it, and none of its own abilities.
            let as_it_is = |own: Is| if taken { own } else { Is { up: essence.clone(), under: None, twin: form == Form::Twin, token: own.token } };
            if let Some(face) = x {
                let id = g.hand(&face.card, P0);
                g.rich();
                g.act_on(P0, &face.name, |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id));
                while g.state.awaiting_action.is_some() { g.answer_somehow(); }
                assert_eq!(g.zone(id), Some(Zone::Stack), "{}\n{}", face.name, g.log());
                g.resolve_top();
                let is = as_it_is(Is::card(face, &all));
                while g.state.awaiting_action.is_some() { g.answer_somehow(); }
                is_what(&g, id, &is, "what entered");
                assert!(g.state.stack.is_empty(), "{} has no ability of its own as it enters\n{}", face.name, g.log());
                let o = g.state.get_object(id).unwrap();
                assert_eq!((g.pt(id), o.tapped, o.damage_marked, g.counters(id, CounterType::PlusOnePlusOne)), (if taken { (2, 2) } else { (6, 6) }, false, 0, 0), "{}\n{}", face.name, g.log());
                ids.push((id, is));
            } else {
                g.play_through(P0, "Midnight Haunting", &[]);
                for back in [2, 1] {
                    let id = ObjectId(g.state.next_object_id - back);
                    if taken { assert_eq!((g.name(id), g.pt(id)), ("Spirit Token".to_string(), (1, 1)), "{}", g.log()); continue; }
                    let is = Is { token: true, ..as_it_is(Is::card(&essence, &all)) };
                    is_what(&g, id, &is, "a token that entered");
                    ids.push((id, is));
                }
            }
            let after = e.of(3);
            match after {
                0 => {}
                1 => { g.play_through(P1, "Swords to Plowshares", &[obj(first)]); }
                _ => { g.activate(P1, olivia, 0, &[obj(first)]); g.resolve_top(); }
            }
            for (id, is) in &ids { is_what(&g, *id, is, "what entered, after that"); assert_eq!(g.pt(*id), if taken { (2, 2) } else { (6, 6) }); }
            // The next one: under P0, whose Essence there still is unless it
            // was taken; and under P1, who has one if the first was taken and
            // is there.
            for who in [P0, P1] {
                let id = g.play_through(who, "Village Bell-Ringer", &[]);
                while g.state.awaiting_action.is_some() { g.answer_somehow(); }
                let own = all.iter().find(|f| f.name == "Village Bell-Ringer").unwrap();
                let under = if who == P0 { !taken } else { taken && after != 1 };
                let is = if under { Is { up: essence.clone(), under: None, twin: form == Form::Twin, token: false } } else { Is::card(own, &all) };
                is_what(&g, id, &is, "the next to enter");
                assert_eq!(g.pt(id), if under { (6, 6) } else { (1, 4) }, "{}", g.log());
                g.finish();
            }
        });
}
