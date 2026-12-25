//! The official rulings that stand on more than one card, word for word:
//! flashback's, the double-faced cards', those of a creature card exiled or a
//! creature sacrificed to cast a spell, of a token's name, and of an Unruly
//! Mob that dies with others. Each is played for every card it is a ruling
//! of, through the engine's own game loop, over every combination of what it
//! speaks of.
//!
//! The cards a ruling is of, and what they print (type, costs, flashback),
//! are read from the Oracle cache (`data/oracle_cache.json`), not from the
//! engine. Mana is put into a player's pool by hand, just what a cost asks
//! for or one short of it; everything else a player does is an action the
//! engine offers them. Where the rules in force are cited, they are those
//! effective November 6, 2026.

mod common;
use common::*;
#[path = "common/every.rs"]
mod every;
use every::every;
use mtg_engine::actions::{Action, CombatPrompt, ResolvedChoice, Target};
use mtg_engine::cards::{CardBehavior, CardData, CardRegistry};
use mtg_engine::engine::{self, LegalActions};
use mtg_engine::funding;
use mtg_engine::state::{AwaitingAction, ResolutionChoiceKind, TemporaryEffect};
use mtg_engine::types::*;
use mtg_engine::view::GameView;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

fn cards() -> &'static CardRegistry {
    static CARDS: OnceLock<CardRegistry> = OnceLock::new();
    CARDS.get_or_init(registry)
}
fn obj(id: ObjectId) -> Target { Target::Object(id) }
fn other(p: PlayerId) -> PlayerId { if p == P0 { P1 } else { P0 } }
fn seat(p: PlayerId) -> usize { usize::from(p.0) }
const COLORS: [ManaType; 5] = [ManaType::White, ManaType::Blue, ManaType::Black, ManaType::Red, ManaType::Green];

// ------------------------------------------- what the cards print, and which

/// A mana cost by its symbols: how many {X}, how much generic mana, and how
/// many symbols of white, blue, black, red and green.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Cost { x: u32, any: u32, of: [u32; 5] }

impl Cost {
    /// Read off a text: "{X}{R}{R}{R}".
    fn read(text: &str) -> Cost {
        let mut cost = Cost { x: 0, any: 0, of: [0; 5] };
        for symbol in text.split('{').skip(1) {
            match symbol.trim_end_matches('}') {
                "X" => cost.x += 1,
                c if "WUBRG".contains(c) => cost.of["WUBRG".find(c).unwrap()] += 1,
                n => cost.any += n.parse::<u32>().unwrap_or_else(|_| panic!("{text}: what is {{{n}}}?")),
            }
        }
        cost
    }
    fn of(cost: &ManaCost) -> Cost { Cost::read(&cost.to_string()) }
    /// How much mana it is, X counted as nothing.
    fn total(&self) -> u32 { self.any + self.of.iter().sum::<u32>() }
    /// Just the mana that pays it with `x` for X: its colours, and colourless
    /// for the rest.
    fn just(&self, x: u32) -> [u32; 6] {
        [self.of[0], self.of[1], self.of[2], self.of[3], self.of[4], self.any + self.x * x]
    }
    /// Whether that mana pays it (X being nothing): of each colour what it
    /// asks for of that colour, and enough in all.
    fn paid_by(&self, mana: &[u32; 6]) -> bool {
        (0..5).all(|c| mana[c] >= self.of[c]) && mana.iter().sum::<u32>() >= self.total()
    }
}

/// A card as the Oracle cache has it.
#[derive(Clone, Debug)]
struct Printed { name: String, line: String, cost: Option<Cost>, flashback: Option<Cost>, text: String }

impl Printed {
    fn instant(&self) -> bool { self.line.contains("Instant") }
}

fn cache() -> &'static serde_json::Value {
    static CACHE: OnceLock<serde_json::Value> = OnceLock::new();
    CACHE.get_or_init(|| {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../data/oracle_cache.json");
        serde_json::from_str(&std::fs::read_to_string(path).expect("the Oracle cache")).expect("is JSON")
    })
}

fn printed(name: &str) -> Printed {
    let card = &cache()["cards"][name];
    let word = |key: &str| card[key].as_str().unwrap_or("").to_string();
    let text = word("oracle_text");
    Printed {
        name: name.to_string(),
        line: word("type_line"),
        cost: Some(word("mana_cost")).filter(|c| !c.is_empty()).map(|c| Cost::read(&c)),
        flashback: text.lines().find_map(|l| l.strip_prefix("Flashback "))
            .map(|l| Cost::read(l.split(' ').next().unwrap())),
        text,
    }
}

/// The cards of the pool a ruling that begins so is a ruling of.
fn cards_of(ruling: &str) -> Vec<String> {
    let mut names: Vec<String> = cache()["rulings"].as_object().unwrap().iter()
        .filter(|(name, _)| cards().get_id_by_name(name).is_some())
        .filter(|(_, rulings)| rulings.as_array().unwrap().iter()
            .any(|r| r["text"].as_str().unwrap().starts_with(ruling)))
        .map(|(name, _)| name.clone()).collect();
    names.sort();
    names
}

/// Every card of the pool that prints flashback: 27 of them. A ruling on
/// flashback is played for all of these, those it is a ruling of among them.
fn flashback_cards(ruling: &str) -> Vec<Printed> {
    let all: Vec<Printed> = spells().into_iter().filter(|p| p.flashback.is_some()).collect();
    assert_eq!(all.len(), 27);
    let its = cards_of(ruling);
    assert!(its.len() >= 26, "{ruling}: {its:?}");
    for name in its {
        assert!(name == "Snapcaster Mage" || all.iter().any(|p| p.name == name), "{name} is left out");
    }
    all
}

/// Every instant and sorcery card of the pool: what Snapcaster Mage and
/// Past in Flames may give flashback.
fn spells() -> Vec<Printed> {
    let mut names: Vec<&str> = cards().all_names().into_iter().collect();
    names.sort_unstable();
    let all: Vec<Printed> = names.into_iter().map(printed)
        .filter(|p| p.line.contains("Instant") || p.line.contains("Sorcery")).collect();
    assert_eq!(all.len(), 69);
    all
}

// ------------------------------------------------------------------ the game

/// A game played one decision at a time through the engine's loop.
#[derive(Clone)]
struct Game {
    state: GameState,
    reg: &'static CardRegistry,
    /// Whom the loop asked next, after the last action: the next player who
    /// may do anything.
    next: Option<PlayerId>,
    /// Everyone asked since [`Game::start`], in order.
    asked: Vec<PlayerId>,
    /// What to choose where a resolving spell or ability asks: the first of
    /// these that is offered, or else the first thing offered.
    prefer: Vec<ObjectId>,
}

impl Game {
    fn new(step: Step, active: PlayerId) -> Self { Self::with(cards(), step, active) }
    fn with(reg: &'static CardRegistry, step: Step, active: PlayerId) -> Self {
        let mut state = game_at_step(step, active);
        state.observe_every_submit = true;
        Self { state, reg, next: None, asked: vec![], prefer: vec![] }
    }
    fn put(&mut self, name: &str, who: PlayerId) -> ObjectId {
        named_permanent(&mut self.state, self.reg, name, who)
    }
    fn hand(&mut self, name: &str, who: PlayerId) -> ObjectId {
        spell_in_hand(&mut self.state, self.reg, name, who)
    }
    /// A card at the bottom of `who`'s library: the first put there is on top.
    fn library(&mut self, name: &str, who: PlayerId) -> ObjectId {
        stock_library_with(&mut self.state, self.reg, who, name, 1)[0]
    }
    fn graveyard(&mut self, name: &str, who: PlayerId) -> ObjectId {
        named_card_in_graveyard(&mut self.state, self.reg, name, who)
    }
    fn exile(&mut self, name: &str, who: PlayerId) -> ObjectId {
        let id = self.graveyard(name, who);
        self.state.move_object(id, Zone::Exile, self.reg);
        id
    }
    /// Just this mana in `who`'s pool, and none besides.
    fn mana(&mut self, who: PlayerId, mana: [u32; 6]) {
        let pool = &mut self.state.get_player_mut(who).mana_pool;
        pool.mana.clear();
        for (kind, n) in COLORS.into_iter().chain([ManaType::Colorless]).zip(mana) {
            if n > 0 { pool.add(kind, n); }
        }
    }
    fn pool(&self, who: PlayerId) -> [u32; 6] {
        let pool = &self.state.get_player(who).mana_pool;
        [0, 1, 2, 3, 4, 5].map(|i| pool.get(*COLORS.iter().chain([&ManaType::Colorless]).nth(i).unwrap()))
    }

    /// Setup done: nothing that placing the board queued is an event of the game.
    fn start(&mut self) {
        self.state.forget_events();
        self.state.pending_triggers.clear();
        self.state.creature_died_this_turn = false;
        self.settle();
        self.asked.clear();
    }
    /// Run the loop up to the next decision and stop there.
    fn settle(&mut self) {
        engine::resume_game_loop(&mut self.state, self.reg, |_, _, _| Action::AbandonGame);
    }

    /// `who` takes `action`, which must be offered to them now; the loop then
    /// runs to the next decision.
    fn act(&mut self, who: PlayerId, action: &Action) {
        let (mut played, mut next) = (false, None);
        engine::resume_game_loop(&mut self.state, self.reg, |s, p, legal| {
            if played { next = Some(p); return Action::AbandonGame; }
            assert_eq!(p, who, "p{} is asked, not p{}, for {action:?}; awaiting {:?}",
                p.0, who.0, s.awaiting_action);
            assert!(legal.permits(action), "not offered to p{}: {action:?}; offered {:?}",
                p.0, legal.actions);
            played = true;
            action.clone()
        });
        assert!(played, "nobody was asked");
        self.asked.push(who);
        self.next = next;
    }

    fn legal(&self) -> LegalActions { engine::legal_actions(&self.state, self.reg) }
    fn asking(&self) -> bool { self.state.awaiting_action.is_some() }
    fn holder(&self) -> PlayerId {
        assert!(!self.asking(), "a question is open: {:?}\n{}", self.state.awaiting_action, self.log());
        self.state.priority_player.expect("someone has priority")
    }
    fn pass(&mut self) { let p = self.holder(); self.act(p, &Action::PassPriority); }
    fn give_priority(&mut self, who: PlayerId) {
        if self.holder() != who { self.pass(); }
        assert_eq!(self.holder(), who);
    }
    /// Both players pass: the top of the stack resolves, and what it asks is
    /// answered.
    fn resolve_top(&mut self) {
        let (there, put) = (self.state.stack.len(), self.state.stack_puts);
        assert!(there > 0, "nothing to resolve\n{}", self.log());
        while self.state.stack.len() as u64 == there as u64 + self.state.stack_puts - put
            && self.state.result.is_none() && !self.asking() { self.pass(); }
        self.answer_all();
    }
    fn resolve_all(&mut self) {
        self.answer_all();
        while self.state.result.is_none() && !self.state.stack.is_empty() { self.resolve_top(); }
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
    /// Answer every open question of a resolution: with what is preferred if
    /// it is offered, or else the first answer that takes something, and yes
    /// to a "may" and to a payment.
    fn answer_all(&mut self) {
        while matches!(self.state.awaiting_action, Some(AwaitingAction::ResolutionChoice { .. })) {
            let (_, kind) = self.prompt();
            let first = |of: &[ObjectId]| *self.prefer.iter().find(|p| of.contains(p)).unwrap_or(&of[0]);
            let choice = match kind {
                ResolutionChoiceKind::ChooseTarget { options, .. } => {
                    let liked = self.prefer.iter().map(|&p| obj(p)).find(|t| options.contains(t));
                    ResolvedChoice::ChosenTarget(Some(liked.unwrap_or_else(|| options[0].clone())))
                }
                ResolutionChoiceKind::ChooseCardFromHand { cards, .. } => ResolvedChoice::ChosenCard(first(&cards)),
                ResolutionChoiceKind::ChooseFromLookedAt { looked_at, .. } => ResolvedChoice::ChosenCard(first(&looked_at)),
                ResolutionChoiceKind::ChooseTriggerOrder { options, .. } =>
                    ResolvedChoice::ChosenOrder((0..options.len()).collect()),
                ResolutionChoiceKind::ChooseObjectSet { options, min, .. } =>
                    ResolvedChoice::ChosenObjectSet(options[..min].to_vec()),
                ResolutionChoiceKind::PayOrNot { .. } => ResolvedChoice::PayDecision(self.legal().actions
                    .contains(&Action::ResolveChoice { choice: ResolvedChoice::PayDecision(true) })),
                ResolutionChoiceKind::YesNo { .. } => ResolvedChoice::YesNoDecision(true),
                ResolutionChoiceKind::DividePermanentsIntoPiles { .. } => ResolvedChoice::ChosenSubset(vec![]),
                ResolutionChoiceKind::ChooseCardType { options, .. } => {
                    let creature = options.iter().position(|o| o.eq_ignore_ascii_case("creature")).unwrap();
                    ResolvedChoice::ChosenIndex(creature, options[creature].clone())
                }
                _ => match self.legal().actions.into_iter().next() {
                    Some(Action::ResolveChoice { choice }) => choice,
                    other => panic!("{kind:?}: {other:?}"),
                },
            };
            self.answer(choice);
        }
    }

    /// The ways `who` may cast `card` now: for each cast offered, the cost
    /// that replaces the mana cost, or none if it is cast for its mana cost.
    fn ways(&self, card: ObjectId) -> BTreeSet<Option<Cost>> {
        self.legal().actions.iter().filter_map(|a| match a {
            Action::CastSpell { object_id, alternative_cost, .. } if *object_id == card =>
                Some(alternative_cost.as_ref().map(Cost::of)),
            _ => None,
        }).collect()
    }
    /// The ways `who` could cast `card` now with all the mana there is.
    fn ways_with_plenty(&self, who: PlayerId, card: ObjectId) -> BTreeSet<Option<Cost>> {
        let mut rich = self.clone();
        rich.mana(who, [12; 6]);
        rich.ways(card)
    }

    /// `who`, having priority, casts `card` at `targets` with `x` for X: for
    /// `instead`, a cost that replaces its mana cost (flashback), or for its
    /// mana cost. Every question on the way is theirs, and answered before
    /// anyone may do anything else. `gone` are the cards exiled to pay an
    /// additional cost, or the creature sacrificed. With no targets named it
    /// is cast at the first the engine offers, and paid for with the first.
    fn cast_for(&mut self, who: PlayerId, card: ObjectId, instead: Option<&Cost>, targets: Option<&[Target]>, x: u32, gone: &[ObjectId]) {
        assert_eq!(self.holder(), who, "p{} has not priority", who.0);
        let legal = self.legal();
        let action = legal.actions.iter().filter(|a| match a {
            Action::CastSpell { object_id, targets: t, alternative_cost, sacrifice, .. } => *object_id == card
                && targets.is_none_or(|all| all.starts_with(t)) && alternative_cost.as_ref().map(Cost::of).as_ref() == instead
                && sacrifice.is_none_or(|s| gone.contains(&s) || targets.is_none() && gone.is_empty()),
            _ => false,
        }).rev().max_by_key(|a| match a { Action::CastSpell { targets, .. } => targets.len(), _ => 0 })
            .unwrap_or_else(|| panic!("p{} is not offered {} for {instead:?} at {targets:?}; offered {:?}\n{}",
                who.0, self.name(card), legal.actions, self.log())).clone();
        self.act(who, &action);
        while self.zone(card) != Some(Zone::Stack) {
            let (asked, kind) = self.prompt();
            assert_eq!(asked, who, "only the caster is asked while they cast");
            match kind {
                ResolutionChoiceKind::ChooseTargetSet { fixed, options, min, max, .. } => {
                    let rest = match targets {
                        Some(all) => all.iter().skip(fixed.len()).take(max).cloned().collect(),
                        None => options[..min.max(1)].to_vec(),
                    };
                    assert!(rest.len() >= min && rest.iter().all(|t| options.contains(t)), "{rest:?} of {options:?}");
                    self.answer(ResolvedChoice::ChosenTargetSet(rest));
                }
                ResolutionChoiceKind::ChooseXFunding { options, .. } => {
                    let (funds, short) = funding::allocate_for_x(&options, x);
                    assert_eq!(short, 0, "an X of {x} cannot be paid for");
                    self.answer(ResolvedChoice::XFunding(funds));
                }
                ResolutionChoiceKind::ChooseExileFromGraveyard { options, min, max, .. } => {
                    let pay = if gone.is_empty() { options[..max.min(min.max(1))].to_vec() } else { gone.to_vec() };
                    self.answer(ResolvedChoice::ChosenExileSet(pay));
                }
                other => panic!("{other:?}"),
            }
        }
    }
    /// The same from the hand, for the mana cost, with just that mana.
    fn cast(&mut self, who: PlayerId, card: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        let cost = printed(&self.name(card)).cost.unwrap();
        self.mana(who, cost.just(0));
        self.cast_for(who, card, None, Some(targets), 0, &[]);
    }
    /// `who` activates the ability of `source` that the engine numbers
    /// `index`, at these targets, with plenty of mana.
    fn activate(&mut self, who: PlayerId, source: ObjectId, index: usize, targets: &[Target]) {
        self.give_priority(who);
        self.mana(who, [12; 6]);
        let action = self.legal().actions.iter().find(|a| match a {
            Action::ActivateAbility { object_id, ability_index, targets: t, .. }
            | Action::ActivateLoyaltyAbility { object_id, ability_index, targets: t } =>
                *object_id == source && *ability_index == index && t.as_slice() == targets,
            _ => false,
        }).cloned().unwrap_or_else(|| panic!("no ability {index} of {} at {targets:?}; offered {:?}",
            self.name(source), self.legal().actions));
        self.act(who, &action);
    }

    /// Pass (declaring no attack and no block) until `step` has begun and
    /// somebody is asked something there.
    fn advance_to(&mut self, step: Step) {
        for _ in 0..200 {
            if self.state.step == step { return; }
            match &self.state.awaiting_action {
                Some(AwaitingAction::DeclareAttackers) => self.attack(&[]),
                Some(AwaitingAction::DeclareBlockers { .. }) => self.block(&[]),
                Some(AwaitingAction::ResolutionChoice { .. }) => self.answer_all(),
                None => self.pass(),
                other => panic!("on the way to {step:?}: {other:?}"),
            }
        }
        panic!("never reached {step:?}");
    }
    /// On to the first step of the next turn in which anybody is asked anything.
    fn next_turn(&mut self) {
        let turn = self.state.turn_number;
        while self.state.turn_number == turn {
            match &self.state.awaiting_action {
                Some(AwaitingAction::DeclareAttackers) => self.attack(&[]),
                Some(AwaitingAction::DeclareBlockers { .. }) => self.block(&[]),
                Some(AwaitingAction::ResolutionChoice { .. }) => self.answer_all(),
                None => self.pass(),
                other => panic!("on the way to the next turn: {other:?}"),
            }
        }
    }
    fn attack(&mut self, attackers: &[ObjectId]) {
        self.advance_to(Step::DeclareAttackers);
        let active = self.state.active_player;
        let Some(CombatPrompt::ChooseAttackers { eligible, .. }) = self.legal().combat_prompt else {
            panic!("no attack to declare: {:?}", self.state.awaiting_action)
        };
        for a in attackers { assert!(eligible.contains(a), "{a:?} may not attack"); }
        self.act(active, &Action::DeclareAttackers {
            attackers: attackers.iter().map(|&a| (a, other(active))).collect(), planeswalker_attacks: vec![] });
    }
    fn block(&mut self, blocks: &[(ObjectId, ObjectId)]) {
        self.advance_to(Step::DeclareBlockers);
        let defender = other(self.state.active_player);
        let Some(CombatPrompt::ChooseBlockers { legal_blocks, .. }) = self.legal().combat_prompt else {
            panic!("no block to declare: {:?}", self.state.awaiting_action)
        };
        for (b, a) in blocks { assert!(legal_blocks[b].contains(a), "{b:?} may not block {a:?}"); }
        self.act(defender, &Action::DeclareBlockers { assignments: blocks.to_vec() });
    }

    fn zone(&self, id: ObjectId) -> Option<Zone> { self.state.get_object(id).map(|o| o.zone) }
    fn name(&self, id: ObjectId) -> String { self.state.name_of(id, self.reg) }
    fn size(&self, id: ObjectId) -> (i32, i32) {
        (self.state.effective_power(id, self.reg).unwrap(), self.state.effective_toughness(id, self.reg).unwrap())
    }
    /// The tokens on the battlefield, in the order they were made.
    fn tokens(&self) -> Vec<ObjectId> {
        self.state.objects_in_id_order().iter()
            .filter(|o| o.zone == Zone::Battlefield && o.is_token).map(|o| o.id).collect()
    }
    fn log(&self) -> String {
        self.state.game_log.iter().rev().take(40).rev().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}

// ------------------------------------------------- the whole of a small game

/// A permanent, as far as a spell of these can change it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Thing {
    who: usize, name: String, size: Option<(i32, i32)>, tapped: bool, hurt: u32, counters: u32, blocks: bool,
}

/// Where everything is: the life totals, each player's hand, library (top
/// card first), graveyard and exiled cards, the permanents that are cards,
/// the tokens, how many spells and abilities are on the stack, and which
/// cards the player with priority could cast from their graveyard.
#[derive(Clone, Debug, PartialEq, Eq)]
struct World {
    life: [i32; 2],
    hand: [BTreeSet<ObjectId>; 2],
    library: [Vec<ObjectId>; 2],
    graveyard: [BTreeSet<ObjectId>; 2],
    exile: [BTreeSet<ObjectId>; 2],
    field: BTreeMap<ObjectId, Thing>,
    tokens: Vec<Thing>,
    stack: usize,
    from_graveyard: BTreeSet<ObjectId>,
}

impl World {
    fn of(g: &Game) -> World {
        let zone = |z: Zone| [P0, P1].map(|p| g.state.each_object()
            .filter(|o| o.zone == z && o.owner == p).map(|o| o.id).collect::<BTreeSet<_>>());
        let thing = |o: &mtg_engine::state::GameObject| Thing {
            who: seat(o.controller),
            name: g.name(o.id),
            size: g.state.is_creature(o.id, g.reg).then(|| g.size(o.id)),
            tapped: o.tapped,
            hurt: o.damage_marked,
            counters: g.state.get_counter_count(o.id, CounterType::PlusOnePlusOne),
            blocks: !g.state.until_end_of_turn.iter()
                .any(|e| matches!(e, TemporaryEffect::CantBlock { target } if *target == o.id)),
        };
        let field = || g.state.each_object().filter(|o| o.zone == Zone::Battlefield);
        let mut tokens: Vec<Thing> = field().filter(|o| o.is_token).map(thing).collect();
        tokens.sort();
        let holder = g.holder();
        let mut rich = g.clone();
        rich.mana(holder, [12; 6]);
        World {
            life: [P0, P1].map(|p| g.state.get_player(p).life),
            hand: zone(Zone::Hand),
            library: [P0, P1].map(|p| g.state.get_player(p).library_order.clone()),
            graveyard: zone(Zone::Graveyard),
            exile: zone(Zone::Exile),
            field: field().filter(|o| !o.is_token).map(|o| (o.id, thing(o))).collect(),
            tokens,
            stack: g.state.stack.len(),
            from_graveyard: rich.legal().actions.iter().filter_map(|a| match a {
                Action::CastSpell { object_id, .. } if g.zone(*object_id) == Some(Zone::Graveyard) => Some(*object_id),
                _ => None,
            }).collect(),
        }
    }
    /// Take it out of wherever it is. What it was as a permanent.
    fn take(&mut self, id: ObjectId) -> Option<Thing> {
        for p in 0..2 {
            self.hand[p].remove(&id);
            self.library[p].retain(|&c| c != id);
            self.graveyard[p].remove(&id);
            self.exile[p].remove(&id);
        }
        self.field.remove(&id)
    }
    fn to_graveyard(&mut self, id: ObjectId, owner: usize) { self.take(id); self.graveyard[owner].insert(id); }
    fn to_exile(&mut self, id: ObjectId, owner: usize) { self.take(id); self.exile[owner].insert(id); }
    fn to_hand(&mut self, id: ObjectId, owner: usize) { self.take(id); self.hand[owner].insert(id); }
    fn token(&mut self, n: usize, who: usize, name: &str, size: (i32, i32), tapped: bool) {
        for _ in 0..n {
            self.tokens.push(Thing { who, name: name.into(), size: Some(size), tapped, hurt: 0, counters: 0, blocks: true });
        }
        self.tokens.sort();
    }
}

/// The board the flashback cards are played on: `me` has the card, and
/// everything any of them can be aimed at is there.
struct Board {
    me: usize,
    bears: ObjectId, corpse: ObjectId,
    tusker: ObjectId, heron: ObjectId, ring: ObjectId,
    lions: ObjectId, bolt: ObjectId, piker: ObjectId, divination: ObjectId,
    spare: ObjectId,
    library: [Vec<ObjectId>; 2],
}

impl Board {
    fn on(g: &mut Game, me: PlayerId) -> Board {
        let you = other(me);
        let library = [P0, P1].map(|p| ["Forest", "Coral Merfolk", "Plains", "Walking Corpse", "Island", "Swamp"]
            .map(|n| g.library(n, p)).to_vec());
        Board {
            me: seat(me),
            bears: g.put("Grizzly Bears", me), corpse: g.put("Walking Corpse", me),
            tusker: g.put("Kalonian Tusker", you), heron: g.put("Moon Heron", you), ring: g.put("Sol Ring", you),
            lions: g.graveyard("Savannah Lions", me), bolt: g.graveyard("Lightning Bolt", me),
            piker: g.graveyard("Goblin Piker", you), divination: g.graveyard("Divination", you),
            spare: g.hand("Mountain", me),
            library,
        }
    }

    /// What each flashback card is aimed at here, and the value of its X.
    fn aim(&self, name: &str) -> (Vec<Target>, u32) {
        let you = Target::Player(PlayerId(1 - self.me as u8));
        let at = match name {
            "Ancient Grudge" => vec![obj(self.ring)],
            "Bump in the Night" | "Devil's Play" | "Dream Twist" | "Geistflame" => vec![you],
            "Cackling Counterpart" => vec![obj(self.bears)],
            "Feeling of Dread" => vec![obj(self.bears), obj(self.tusker)],
            "Grasp of Phantoms" | "Sever the Bloodline" | "Silent Departure" => vec![obj(self.tusker)],
            "Memory's Journey" => vec![you, obj(self.piker), obj(self.divination)],
            "Nightbird's Clutches" => vec![obj(self.tusker), obj(self.heron)],
            "Purify the Grave" => vec![obj(self.piker)],
            "Travel Preparations" => vec![obj(self.bears), obj(self.corpse)],
            "Unburial Rites" => vec![obj(self.lions)],
            _ => vec![],
        };
        (at, if name == "Devil's Play" { 2 } else { 0 })
    }

    /// What the spell does to that world by its text, each way it can come
    /// out; the choices it asks for are answered with the bears, the tusker,
    /// the second card of the library, and creature cards.
    fn resolved(&self, name: &str, before: &World) -> Vec<World> {
        let (me, you) = (self.me, 1 - self.me);
        let mine = &self.library[me];
        let mut w = before.clone();
        let dies = |w: &mut World, id: ObjectId, whose: usize| w.to_graveyard(id, whose);
        match name {
            "Ancient Grudge" => dies(&mut w, self.ring, you),
            "Army of the Damned" => w.token(13, me, "Zombie Token", (2, 2), true),
            "Bump in the Night" => w.life[you] -= 3,
            "Cackling Counterpart" => w.token(1, me, "Grizzly Bears", (2, 2), false),
            "Creeping Renaissance" => w.to_hand(self.lions, me),
            "Desperate Ravings" => {
                w.to_hand(mine[0], me);
                w.to_hand(mine[1], me);
                return [self.spare, mine[0], mine[1]].map(|gone| {
                    let mut w = w.clone();
                    w.to_graveyard(gone, me);
                    w
                }).to_vec();
            }
            "Devil's Play" => w.life[you] -= 2,
            "Divine Reckoning" => {
                dies(&mut w, self.corpse, me);
                dies(&mut w, self.heron, you);
            }
            "Dream Twist" => for i in 0..3 { w.to_graveyard(self.library[you][i], you); },
            "Feeling of Dread" => for id in [self.bears, self.tusker] { w.field.get_mut(&id).unwrap().tapped = true; },
            "Forbidden Alchemy" => {
                for i in [0, 2, 3] { w.to_graveyard(mine[i], me); }
                w.to_hand(mine[1], me);
            }
            "Geistflame" => w.life[you] -= 1,
            "Gnaw to the Bone" => w.life[me] += 2,
            "Grasp of Phantoms" => { w.take(self.tusker); w.library[you].insert(0, self.tusker); }
            "Memory's Journey" => for id in [self.piker, self.divination] { w.take(id); w.library[you].push(id); },
            "Moan of the Unhallowed" => w.token(2, me, "Zombie Token", (2, 2), false),
            "Nightbird's Clutches" => for id in [self.tusker, self.heron] { w.field.get_mut(&id).unwrap().blocks = false; },
            "Past in Flames" => { w.from_graveyard.insert(self.bolt); }
            "Purify the Grave" => w.to_exile(self.piker, you),
            "Rally the Peasants" => for id in [self.bears, self.corpse] { w.field.get_mut(&id).unwrap().size = Some((4, 2)); },
            "Rolling Temblor" => {
                dies(&mut w, self.bears, me);
                dies(&mut w, self.corpse, me);
                w.field.get_mut(&self.tusker).unwrap().hurt = 2;
            }
            "Sever the Bloodline" => w.to_exile(self.tusker, you),
            "Silent Departure" => w.to_hand(self.tusker, you),
            "Spider Spawning" => w.token(1, me, "Spider Token", (1, 2), false),
            "Think Twice" => w.to_hand(mine[0], me),
            "Travel Preparations" => for id in [self.bears, self.corpse] {
                let t = w.field.get_mut(&id).unwrap();
                (t.size, t.counters) = (Some((3, 3)), 1);
            },
            "Unburial Rites" => {
                w.take(self.lions);
                w.field.insert(self.lions, Thing { who: me, name: "Savannah Lions".into(), size: Some((2, 1)),
                    tapped: false, hurt: 0, counters: 0, blocks: true });
            }
            _ => panic!("{name}: say here what it does"),
        }
        vec![w]
    }
}

/// How a spell comes to leave the stack in this pool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Leaves {
    /// It resolves.
    Resolves,
    /// The other player counters it with this card.
    Countered(&'static str),
    /// The other player's Frightful Delusion resolves and its controller
    /// pays the {1}: it resolves after all.
    PaidFor,
    /// The other player has every one of its targets gone before it would
    /// resolve (CR 608.2b).
    TargetsGone,
}
use Leaves::*;

const COUNTERS: [&str; 4] = ["Counterspell", "Dissipate", "Frightful Delusion", "Lost in the Mist"];

/// The spell or card that takes a target away, and what comes of it.
fn takes_away(g: &Game, target: ObjectId) -> Option<&'static str> {
    match g.zone(target) {
        Some(Zone::Battlefield) if g.state.is_creature(target, g.reg) => Some("Swords to Plowshares"),
        Some(Zone::Battlefield) if g.state.has_card_type(target, CardType::Artifact, g.reg)
            || g.state.has_card_type(target, CardType::Enchantment, g.reg) => Some("Naturalize"),
        Some(Zone::Graveyard) => Some("Purify the Grave"),
        _ => None,
    }
}

/// "A spell cast using flashback will always be exiled afterward, whether it
/// resolves, is countered, or leaves the stack in some other way." (CR
/// 702.34a: "If the flashback cost was paid, exile this card instead of
/// putting it anywhere else any time it would leave the stack.")
///
/// Every card of the pool with flashback, cast from its owner's graveyard
/// for its flashback cost and just that mana, by either player, a sorcery in
/// their own turn and an instant in either's; and it resolves, or is
/// countered by each card of the pool that counters a spell, or its
/// controller pays for Frightful Delusion, or every target of it is taken
/// away first, where it has one that can be. The whole game afterwards is
/// what the card's text makes of it, or untouched, but for the card, which
/// is in its owner's exile and may not be cast again.
#[test]
fn every_flashback_card_cast_by_flashback_is_exiled_however_it_leaves_the_stack() {
    let its = flashback_cards("A spell cast using flashback will always be exiled afterward");
    every("each card with flashback, cast by either player for it (an instant in either's turn), resolving, \
        countered by each of the four cards that counter, paid for, or with every target it has taken away", |e| {
        let card = e.one(&its);
        let me = e.one(&[P0, P1]);
        let active = if card.instant() { e.one(&[me, other(me)]) } else { me };
        let you = other(me);
        let mut g = Game::new(Step::PrecombatMain, active);
        let b = Board::on(&mut g, me);
        let spell = g.graveyard(&card.name, me);
        let counters: Vec<ObjectId> = COUNTERS.iter().map(|c| g.hand(c, you)).collect();
        let takers: BTreeMap<&str, Vec<ObjectId>> = ["Swords to Plowshares", "Naturalize", "Purify the Grave"].into_iter()
            .map(|c| (c, vec![g.hand(c, you), g.hand(c, you)])).collect();
        g.prefer = vec![b.bears, b.tusker, b.library[seat(me)][1]];
        g.start();

        let cost = card.flashback.clone().unwrap();
        let (targets, x) = b.aim(&card.name);
        let aimed: Vec<ObjectId> = targets.iter().filter_map(|t| match t { Target::Object(id) => Some(*id), _ => None }).collect();
        let mut ways = vec![Resolves, PaidFor];
        ways.extend(COUNTERS.map(Countered));
        if !aimed.is_empty() { ways.push(TargetsGone); }
        let way = e.one(&ways);

        let mut w = World::of(&g);
        assert_eq!(w.from_graveyard.remove(&spell), me == active, "offered to its owner alone");
        w.take(spell);
        g.give_priority(me);
        g.mana(me, cost.just(x));
        g.cast_for(me, spell, Some(&cost), Some(&targets), x, &[]);
        assert_eq!(g.pool(me), [0; 6], "its flashback cost is what was paid");
        let mut worlds = vec![];
        match way {
            Resolves => worlds = b.resolved(&card.name, &w),
            PaidFor | Countered(_) => {
                let by = if let Countered(c) = way { c } else { "Frightful Delusion" };
                let counter = counters[COUNTERS.iter().position(|&c| c == by).unwrap()];
                let mut at = vec![obj(spell)];
                if by == "Lost in the Mist" { at.push(obj(b.bears)); }
                g.cast(you, counter, &at);
                w.to_graveyard(counter, seat(you));
                if way == PaidFor { g.mana(me, [0, 0, 0, 0, 0, 1]); }
                g.resolve_top();
                assert_eq!(g.pool(me), [0; 6], "the {{1}} is paid if it can be");
                if by == "Frightful Delusion" { w.to_graveyard(b.spare, seat(me)); }
                if by == "Lost in the Mist" { w.to_hand(b.bears, seat(me)); }
                if way == PaidFor {
                    worlds = b.resolved(&card.name, &w);
                    // The hand Desperate Ravings discards from is without the card.
                    if card.name == "Desperate Ravings" { worlds.retain(|w| w.hand[seat(me)].len() == 1); }
                } else {
                    assert_eq!(g.zone(spell), Some(Zone::Exile), "{}: countered by {by}\n{}", card.name, g.log());
                }
            }
            TargetsGone => {
                let mut left = takers;
                for &t in &aimed {
                    let by = takes_away(&g, t).unwrap();
                    let taker = left.get_mut(by).unwrap().pop().unwrap();
                    g.cast(you, taker, &[obj(t)]);
                    g.resolve_top();
                    w.to_graveyard(taker, seat(you));
                    let owner = seat(g.state.get_object(t).unwrap().owner);
                    if let Some(was) = w.take(t) {
                        if by == "Swords to Plowshares" { w.life[owner] += was.size.unwrap().0; }
                    }
                    if by == "Naturalize" { w.to_graveyard(t, owner); } else { w.to_exile(t, owner); }
                    // It has flashback itself, for the player who cast it.
                    if by == "Purify the Grave" && active == you { w.from_graveyard.insert(taker); }
                    assert_eq!(g.zone(spell), Some(Zone::Stack));
                }
            }
        }
        g.resolve_all();
        if worlds.is_empty() { worlds.push(w); }
        for w in &mut worlds {
            assert!(w.exile[seat(me)].insert(spell));
            w.stack = 0;
        }
        g.give_priority(active);
        let mut after = World::of(&g);
        if card.name == "Memory's Journey" {
            // The library was shuffled: which cards it has is all that is known.
            for w in worlds.iter_mut().chain([&mut after]) { w.library[seat(you)].sort_unstable(); }
        }
        assert!(worlds.contains(&after), "{} by p{}, {way:?}: {after:#?}\nis none of {worlds:#?}\n{}", card.name, me.0, g.log());
        assert!(g.ways_with_plenty(active, spell).is_empty());
        let seen = GameView::for_player(&g.state, you, g.reg);
        assert!(seen.exile.iter().any(|c| c.object_id == spell && c.owner == me && c.name == card.name), "exiled face up");
    });
}

// ------------------------------------- flashback given by another card

/// What gives a card in a graveyard flashback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Giver { Snapcaster, PastInFlames }
use Giver::*;

impl Giver {
    fn name(self) -> &'static str { if self == Snapcaster { "Snapcaster Mage" } else { "Past in Flames" } }
}
const GIVERS: [Giver; 2] = [Snapcaster, PastInFlames];

/// A board on which every instant and sorcery card of the pool has a legal
/// target, once a spell is on the stack and a creature attacks.
struct Rich { bears: ObjectId, tusker: ObjectId, forest: ObjectId, bolt: ObjectId }

impl Rich {
    fn on(g: &mut Game, me: PlayerId) -> Rich {
        let you = other(me);
        for p in [P0, P1] {
            for name in ["Forest", "Savannah Lions", "Plains", "Goblin Piker", "Island", "Walking Corpse"] { g.library(name, p); }
        }
        // No source of mana for `me`: the mana in their pool is all they have.
        g.put("Kindercatch", me);
        g.put("Chapel Geist", you);
        g.put("Sol Ring", you);
        g.put("Intangible Virtue", you);
        g.graveyard("Walking Corpse", me);
        g.graveyard("Diregraf Ghoul", me);
        g.graveyard("Goblin Piker", you);
        g.exile("Think Twice", me);
        g.hand("Mountain", me);
        g.hand("Swamp", you);
        Rich { bears: g.put("Grizzly Bears", me), tusker: g.put("Kalonian Tusker", you), forest: g.put("Forest", you),
            bolt: g.hand("Lightning Bolt", me) }
    }
    /// `me` brings about what `card` needs besides: a spell of theirs on the
    /// stack for one that counters, an attack for Rebuke.
    fn ready_for(&self, g: &mut Game, me: PlayerId, card: &Printed) {
        if COUNTERS.contains(&card.name.as_str()) {
            g.cast(me, self.bolt, &[Target::Player(other(me))]);
        }
        if card.name == "Rebuke" {
            g.attack(&[if g.state.active_player == me { self.bears } else { self.tusker }]);
            g.give_priority(me);
        }
    }
}

/// What a card's mana cost comes to with the game as it is: Blasphemous Act
/// "costs {1} less to cast for each creature on the battlefield"; nothing
/// else of the pool changes what an instant or sorcery costs.
fn mana_cost_now(g: &Game, card: &Printed) -> Cost {
    let mut cost = card.cost.clone().unwrap();
    if card.name == "Blasphemous Act" {
        let creatures = g.state.each_object()
            .filter(|o| o.zone == Zone::Battlefield && g.state.is_creature(o.id, g.reg)).count() as u32;
        cost.any = cost.any.saturating_sub(creatures);
    }
    cost
}

/// `me` casts the giver from their hand, and `card`, in their graveyard, has
/// flashback once it (or its ability) has resolved.
fn give(g: &mut Game, me: PlayerId, giver: Giver, by: ObjectId, card: ObjectId) {
    let liked = std::mem::replace(&mut g.prefer, vec![card]);
    g.cast(me, by, &[]);
    g.resolve_top();
    if giver == Snapcaster {
        assert_eq!(g.zone(by), Some(Zone::Battlefield), "{}", g.log());
        g.resolve_top();
    }
    g.prefer = liked;
}

/// The same ruling of the flashback `giver` gives: every instant and sorcery
/// card of the pool, given flashback by it, cast from the graveyard for that
/// by either player, an instant given it by Snapcaster Mage in either
/// player's turn; and it resolves, is countered by each card that counters,
/// is paid for, or has every target taken away. It is exiled, whatever it is.
fn exiled_however_it_leaves(giver: Giver, range: &str) {
    let its = cards_of("A spell cast using flashback will always be exiled afterward");
    assert!(its.contains(&giver.name().to_string()), "{its:?}");
    let all = spells();
    every(range, |e| {
        let card = e.one(&all);
        let me = e.one(&[P0, P1]);
        let you = other(me);
        let active = if card.instant() && giver == Snapcaster { e.one(&[me, you]) } else { me };
        let mut g = Game::new(Step::PrecombatMain, active);
        let b = Rich::on(&mut g, me);
        let spell = g.graveyard(&card.name, me);
        let by = g.hand(giver.name(), me);
        let counters: Vec<ObjectId> = COUNTERS.iter().map(|c| g.hand(c, you)).collect();
        let mut takers: BTreeMap<&str, Vec<ObjectId>> = ["Swords to Plowshares", "Naturalize", "Purify the Grave"].into_iter()
            .map(|c| (c, vec![g.hand(c, you), g.hand(c, you)])).collect();
        g.start();
        give(&mut g, me, giver, by, spell);
        b.ready_for(&mut g, me, &card);
        let cost = mana_cost_now(&g, &card);
        g.give_priority(me);
        g.mana(me, cost.just(1));
        g.cast_for(me, spell, Some(&cost), None, 1, &[]);
        assert_eq!(g.pool(me), [0; 6]);

        let aimed: Vec<ObjectId> = g.state.get_object(spell).unwrap().targets.iter()
            .filter_map(|t| match t { Target::Object(id) => Some(*id), _ => None }).collect();
        let mut ways = vec![Resolves, PaidFor];
        ways.extend(COUNTERS.map(Countered));
        if !aimed.is_empty() && aimed.iter().all(|&t| takes_away(&g, t).is_some()) { ways.push(TargetsGone); }
        let way = e.one(&ways);
        match way {
            Resolves => {}
            PaidFor | Countered(_) => {
                let by = if let Countered(c) = way { c } else { "Frightful Delusion" };
                let mut at = vec![obj(spell)];
                if by == "Lost in the Mist" { at.push(obj(b.forest)); }
                g.cast(you, counters[COUNTERS.iter().position(|&c| c == by).unwrap()], &at);
                if way == PaidFor { g.mana(me, [0, 0, 0, 0, 0, 1]); }
                let there = g.state.stack.len();
                g.resolve_top();
                assert_eq!(g.pool(me), [0; 6]);
                assert_eq!(g.zone(spell), Some(if way == PaidFor { Zone::Stack } else { Zone::Exile }),
                    "{} after {by}\n{}", card.name, g.log());
                assert_eq!(g.state.stack.len(), there - if way == PaidFor { 1 } else { 2 });
            }
            TargetsGone => for &t in &aimed {
                let taker = takers.get_mut(takes_away(&g, t).unwrap()).unwrap().pop().unwrap();
                g.cast(you, taker, &[obj(t)]);
                g.resolve_top();
                assert_eq!(g.zone(spell), Some(Zone::Stack));
            },
        }
        g.resolve_all();
        let it = g.state.get_object(spell).unwrap();
        assert_eq!((it.zone, it.owner), (Zone::Exile, me), "{} given flashback by {giver:?}, {way:?}\n{}", card.name, g.log());
        if g.state.result.is_none() { assert!(g.ways_with_plenty(g.holder(), spell).is_empty()); }
    });
}

#[test]
fn every_spell_snapcaster_mage_gives_flashback_is_exiled_however_it_leaves_the_stack() {
    exiled_however_it_leaves(Snapcaster, "each instant and sorcery card, given flashback by Snapcaster Mage and cast for it by \
        either player, a sorcery in their own turn and an instant in either's, resolving, countered by each of the four \
        cards that counter, paid for, or with every target it has taken away");
}

#[test]
fn every_spell_past_in_flames_gives_flashback_is_exiled_however_it_leaves_the_stack() {
    exiled_however_it_leaves(PastInFlames, "each instant and sorcery card, given flashback by Past in Flames and cast for it by \
        either player, resolving, countered by each of the four cards that counter, paid for, or with every target it has \
        taken away");
}

/// "If the flashback cost was paid, exile this card": of each cast on its
/// own. Every card with flashback, cast by flashback and exiled, returned to
/// its owner's hand by the pool's one card that does ("Return target exiled
/// card with flashback you own to your hand", Runic Repetition), cast from
/// there for its mana cost, and by flashback again; the first and the second
/// cast each resolving or countered. The second goes to the graveyard, from
/// where it may be flashed back as before, and the third is exiled.
#[test]
fn every_flashback_card_returned_and_cast_from_the_hand_goes_to_the_graveyard_again() {
    let its = flashback_cards("\"Flashback [cost]\" means");
    every("each card with flashback, cast by either player by flashback, returned to their hand by a Runic Repetition, cast \
        from there for its mana cost and by flashback once more, the first and the second cast resolving or countered", |e| {
        let card = e.one(&its);
        let me = e.one(&[P0, P1]);
        let you = other(me);
        let mut g = Game::new(Step::PrecombatMain, me);
        Rich::on(&mut g, me);
        // Enough for each of the three casts to have something to aim at.
        for name in ["Sol Ring", "Sol Ring", "Coral Merfolk", "Kalonian Tusker", "Fortress Crab"] { g.put(name, you); }
        for name in ["Savannah Lions", "Goblin Piker", "Fortress Crab"] { g.put(name, me); g.graveyard(name, me); }
        for _ in 0..16 { g.library("Forest", me); g.library("Forest", you); }
        let spell = g.graveyard(&card.name, me);
        g.start();
        let (cost, back) = (card.cost.clone().unwrap(), card.flashback.clone().unwrap());
        for (n, instead) in [Some(&back), None, Some(&back)].into_iter().enumerate() {
            let ways = g.ways_with_plenty(me, spell);
            assert_eq!(ways, BTreeSet::from([instead.cloned()]), "{}, cast {n}\n{}", card.name, g.log());
            g.mana(me, instead.unwrap_or(&cost).just(1));
            g.cast_for(me, spell, instead, None, 1, &[]);
            assert_eq!(g.pool(me), [0; 6]);
            if n < 2 && e.yes() {
                let counter = g.hand("Counterspell", you);
                g.cast(you, counter, &[obj(spell)]);
            }
            g.resolve_all();
            assert_eq!(g.zone(spell), Some(if n == 1 { Zone::Graveyard } else { Zone::Exile }), "{}, cast {n}\n{}", card.name, g.log());
            if n == 0 {
                let repetition = g.hand("Runic Repetition", me);
                g.cast(me, repetition, &[obj(spell)]);
                g.resolve_top();
                assert_eq!(g.zone(spell), Some(Zone::Hand), "{}", g.log());
            }
        }
    });
}

/// "'Flashback [cost]' means 'You may cast this card from your graveyard by
/// paying [cost] rather than paying its mana cost' and 'If the flashback
/// cost was paid, exile this card instead of putting it anywhere else any
/// time it would leave the stack.'" And: "To determine the total cost of a
/// spell, start with the mana cost or alternative cost (such as a flashback
/// cost) you're paying, add any cost increases, then apply any cost
/// reductions. The mana value of the spell is determined only by its mana
/// cost, no matter what the total cost to cast the spell was." (CR 702.34a,
/// 601.2f, 202.3)
///
/// Every card with flashback, in its owner's graveyard, in the other
/// player's, in its owner's hand, in exile and in their library, with just
/// the mana of its flashback cost, one less, each colour of it replaced by
/// colourless mana, just the mana of its mana cost, one less, and plenty;
/// its owner with a Heartless Summoning and a Rooftop Storm, which take from
/// what creature spells cost, and without. It may be cast from its owner's
/// graveyard exactly when the mana pays the flashback cost, for that alone,
/// and is exiled; from the hand exactly when the mana pays the mana cost,
/// and goes to the graveyard; and from nowhere else. What is paid is that
/// cost, and on the stack both players see the mana cost it prints.
///
/// No card of the pool increases a cost. What reduces the cost of a spell
/// with flashback is Blasphemous Act's own ability
/// ([`every_spell_given_flashback_costs_its_mana_cost`]).
#[test]
fn every_flashback_card_is_cast_from_its_owners_graveyard_for_its_flashback_cost() {
    let its = flashback_cards("\"Flashback [cost]\" means");
    assert_eq!(cards_of("To determine the total cost of a spell, start with the mana cost or alternative cost (such as a flashback cost)").len(), 28);
    every("each card with flashback in its owner's graveyard, the other player's, its owner's hand, exile and library; \
        with just the mana of the flashback cost, one less, each colour of it colourless, just the mana of the mana \
        cost, one less, and plenty; beside the pool's two cards that make creature spells cheaper or not; either player its owner", |e| {
        let card = e.one(&its);
        let me = e.one(&[P0, P1]);
        let you = other(me);
        let place = e.one(&["my graveyard", "their graveyard", "my hand", "exile", "my library"]);
        let cheaper = e.yes();
        let (cost, back) = (card.cost.clone().unwrap(), card.flashback.clone().unwrap());
        let mut g = Game::new(Step::PrecombatMain, me);
        let b = Board::on(&mut g, me);
        let (targets, aim_x) = b.aim(&card.name);
        let spell = match place {
            "my graveyard" => g.graveyard(&card.name, me),
            "their graveyard" => g.graveyard(&card.name, you),
            "my hand" => g.hand(&card.name, me),
            "exile" => g.exile(&card.name, me),
            _ => g.library(&card.name, me),
        };
        if cheaper { for name in ["Heartless Summoning", "Rooftop Storm"] { g.put(name, me); } }
        g.start();

        let one_less = |c: &Cost| {
            let mut mana = c.just(0);
            let from = if c.any > 0 { 5 } else { (0..5).find(|&i| c.of[i] > 0).unwrap() };
            mana[from] -= 1;
            mana
        };
        let mut pools = vec![(back.just(aim_x), aim_x), (one_less(&back), 0), (cost.just(aim_x), aim_x), (one_less(&cost), 0), ([4; 6], 0)];
        for c in 0..5 {
            if back.of[c] > 0 {
                let mut mana = back.just(0);
                mana[5] += mana[c];
                mana[c] = 0;
                pools.push((mana, 0));
            }
        }
        let (mana, x) = e.one(&pools);
        g.mana(me, mana);

        let paid = match place { "my graveyard" => Some(&back), "my hand" => Some(&cost), _ => None };
        let may = paid.is_some_and(|c| c.paid_by(&mana));
        let instead = (place == "my graveyard").then_some(&back);
        assert_eq!(g.ways(spell), if may { BTreeSet::from([instead.cloned()]) } else { BTreeSet::new() },
            "{} in {place} with {mana:?}: flashback {back:?}, mana cost {cost:?}", card.name);
        if place != "their graveyard" || !card.instant() {
            let mut theirs = g.clone();
            theirs.pass();
            assert!(theirs.ways_with_plenty(you, spell).is_empty(), "{} in {place}: p{} may not cast it", card.name, you.0);
        }
        if !may { return; }
        // From a pool of the other cost's mana an X of none is announced.
        let x = if paid.unwrap().just(x) == mana { x } else { 0 };
        g.cast_for(me, spell, instead, Some(&targets), x, &[]);
        let left = g.pool(me);
        assert_eq!(left.iter().sum::<u32>() + paid.unwrap().total() + x, mana.iter().sum::<u32>(), "{}", card.name);
        for who in [P0, P1] {
            let seen = GameView::for_player(&g.state, who, g.reg);
            let it = seen.stack.iter().find(|i| i.object_id == spell).expect("the stack is public");
            assert_eq!((it.name.as_str(), it.cost.as_ref().map(Cost::of)), (card.name.as_str(), Some(cost.clone())));
            assert_eq!(it.cost.as_ref().unwrap().mana_value(), cost.total(), "its mana value, but for X");
        }
        g.resolve_all();
        assert_eq!(g.zone(spell), Some(if place == "my hand" { Zone::Graveyard } else { Zone::Exile }), "{}", g.log());
    });
}

/// The same two rulings of a card given flashback: "The flashback cost is
/// equal to its mana cost." Every instant and sorcery card of the pool,
/// given flashback by either card, with just the mana of its mana cost, one
/// less, each colour of it replaced, and plenty; beside a Rooftop Storm, the
/// one card of the pool with an alternative cost, and Heartless Summoning or
/// not. It may be cast exactly when the mana pays the flashback cost, for
/// that (or for the flashback cost it prints, when that is what is paid), and
/// that is what is paid. Blasphemous Act costs {1} less for each creature:
/// "start with the ... alternative cost ... then apply any cost reductions".
#[test]
fn every_spell_given_flashback_costs_its_mana_cost() {
    let its = cards_of("To determine the total cost of a spell, start with the mana cost or alternative cost (such as a flashback cost)");
    assert!(GIVERS.iter().all(|g| its.contains(&g.name().to_string())), "{its:?}");
    let all = spells();
    every("each instant and sorcery card, given flashback by Snapcaster Mage or Past in Flames, with just the mana of its \
        mana cost, one less, each colour of it colourless, and plenty; beside the pool's two cards that make creature \
        spells cheaper or not; either player its owner", |e| {
        let card = e.one(&all);
        let giver = e.one(&GIVERS);
        let me = e.one(&[P0, P1]);
        let cheaper = e.yes();
        let mut g = Game::new(Step::PrecombatMain, me);
        let b = Rich::on(&mut g, me);
        let spell = g.graveyard(&card.name, me);
        let by = g.hand(giver.name(), me);
        g.start();
        give(&mut g, me, giver, by, spell);
        if cheaper {
            for name in ["Heartless Summoning", "Rooftop Storm"] { g.put(name, me); }
            g.settle();
        }
        b.ready_for(&mut g, me, &card);

        let cost = mana_cost_now(&g, &card);
        let mut one_less = cost.just(0);
        one_less[if cost.any > 0 { 5 } else { (0..5).find(|&i| cost.of[i] > 0).unwrap() }] -= 1;
        let mut pools = vec![cost.just(0), one_less, [4; 6]];
        for c in 0..5 {
            if cost.of[c] > 0 {
                let mut mana = cost.just(0);
                mana[5] += mana[c];
                mana[c] = 0;
                pools.push(mana);
            }
        }
        let mana = e.one(&pools);
        g.mana(me, mana);
        let costs: BTreeSet<Option<Cost>> = card.flashback.iter().chain([&cost]).filter(|c| c.paid_by(&mana)).cloned().map(Some).collect();
        assert_eq!(g.ways(spell), costs, "{} given flashback by {giver:?}, with {mana:?}\n{}", card.name, g.log());
        if !cost.paid_by(&mana) { return; }
        g.cast_for(me, spell, Some(&cost), None, 0, &[]);
        assert_eq!(g.pool(me).iter().sum::<u32>() + cost.total(), mana.iter().sum::<u32>(), "{}", card.name);
        let seen = GameView::for_player(&g.state, other(me), g.reg);
        let it = seen.stack.iter().find(|i| i.object_id == spell).expect("the stack is public");
        assert_eq!(it.cost.as_ref().map(Cost::of), card.cost, "the mana cost is the printed one");
        assert_eq!(it.cost.as_ref().unwrap().mana_value(), card.cost.as_ref().unwrap().total(), "and so is the mana value");
    });
}

/// "The mana value of the spell is determined only by its mana cost, no
/// matter what the total cost to cast the spell was." (CR 202.3; 202.3e:
/// "X is treated as 0 while the object is not on the stack") And of a
/// double-faced card, what is not on the battlefield is its front face.
///
/// No card of the pool reads the mana value of a spell. The two that read a
/// mana value read that of cards just milled: Mindshrieker, which "gets +X/+X
/// until end of turn, where X is the milled card's mana value", and Heretic's
/// Punishment, which "deals damage to that permanent or player equal to the
/// greatest mana value among the milled cards". Every instant and sorcery
/// card and every double-faced card these rulings are of, milled by either,
/// its owner with the two cards that take from what a spell costs and ten
/// creatures, which take {8} from a Blasphemous Act, or without: it counts
/// for what the symbols of its mana cost come to.
#[test]
fn every_card_milled_counts_for_its_mana_cost_and_not_for_what_it_would_cost() {
    let mut all: Vec<(String, u32)> = spells().iter().map(|c| (c.name.clone(), c.cost.as_ref().unwrap().total())).collect();
    all.extend(double_faced().iter().map(|c| (c.front.name.clone(), c.cost.total())));
    assert_eq!(all.len(), 69 + 13);
    every("each instant and sorcery card and each of the thirteen double-faced cards, milled by either player's Mindshrieker \
        or by its owner's Heretic's Punishment aimed at either player, beside the pool's two cards that make spells \
        cheaper and ten creatures, or none of these, either player its owner", |e| {
        let (name, value) = e.one(&all);
        let me = e.one(&[P0, P1]);
        let cheaper = e.yes();
        let punishment = e.yes();
        let whose = e.one(&[P0, P1]);
        let mut g = Game::new(Step::PrecombatMain, me);
        let by = g.put(if punishment { "Heretic's Punishment" } else { "Mindshrieker" }, if punishment { me } else { whose });
        let card = g.library(&name, me);
        for _ in 0..4 { g.library("Forest", me); }
        // "Creatures you control get -1/-1", a Heartless Summoning.
        if !punishment { g.state.add_counters(by, CounterType::PlusOnePlusOne, 1); }
        if cheaper {
            for name in ["Heartless Summoning", "Rooftop Storm"] { g.put(name, me); }
            for _ in 0..10 { g.put("Kalonian Tusker", me); }
        }
        g.start();
        let power = |g: &Game| if punishment { 0 } else { g.size(by).0 };
        let was = power(&g);
        if punishment { g.activate(me, by, 0, &[Target::Player(whose)]); } else { g.activate(whose, by, 0, &[Target::Player(me)]); }
        g.resolve_top();
        assert_eq!(g.zone(card), Some(Zone::Graveyard), "{name}
{}", g.log());
        let counted = if punishment { 20 - g.state.get_player(whose).life } else { power(&g) - was };
        assert_eq!(counted, value as i32, "{name}
{}", g.log());
    });
}

/// Blasphemous Act given flashback: its flashback cost, equal to its mana
/// cost, is {1} less for each creature on the battlefield, and never less
/// than {R}, as from the hand
/// (`rules_in_force_3::every_number_of_creatures_takes_that_much_off_a_blasphemous_act`).
#[test]
fn every_number_of_creatures_takes_that_much_off_a_blasphemous_act_given_flashback() {
    every("a Blasphemous Act given flashback by Snapcaster Mage or Past in Flames, none to ten creatures of either player \
        beside it, the mana one short or just enough, either player its owner", |e| {
        let giver = e.one(&GIVERS);
        let me = e.one(&[P0, P1]);
        let there = e.of(11);
        let theirs = e.yes();
        let mut g = Game::new(Step::PrecombatMain, me);
        for _ in 0..there { g.put("Grizzly Bears", if theirs { other(me) } else { me }); }
        let act = g.graveyard("Blasphemous Act", me);
        let by = g.hand(giver.name(), me);
        g.start();
        give(&mut g, me, giver, by, act);
        let creatures = there as u32 + u32::from(giver == Snapcaster);
        let any = 8u32.saturating_sub(creatures);
        let cost = Cost { x: 0, any, of: [0, 0, 0, 1, 0] };
        let enough = e.yes();
        let mana = if enough { [0, 0, 0, 1, 0, any] } else if any > 0 { [0, 0, 0, 1, 0, any - 1] } else { [0, 0, 0, 0, 0, 9] };
        g.mana(me, mana);
        assert_eq!(g.ways(act), if enough { BTreeSet::from([Some(cost.clone())]) } else { BTreeSet::new() }, "{creatures} creatures");
        if !enough { return; }
        g.cast_for(me, act, Some(&cost), Some(&[]), 0, &[]);
        assert_eq!(g.pool(me), [0; 6]);
        g.resolve_all();
        assert_eq!(g.zone(act), Some(Zone::Exile));
    });
}

// --------------------------------------------------------- at what time

/// Play a turn of `active`'s from where it is to its cleanup step, `at` told
/// of every time a player has priority: who, in which step, and whether the
/// stack is empty. The active player answers the first empty stack of each
/// step with one of `bolts` at the other's face, attacks with `attacker`,
/// and `blocker` blocks it.
fn through_the_turn(g: &mut Game, active: PlayerId, bolts: &[ObjectId], attacker: ObjectId, blocker: ObjectId,
    at: &mut dyn FnMut(&Game, PlayerId, Step, bool)) -> usize
{
    let turn = g.state.turn_number;
    let (mut left, mut last, mut answered, mut steps) = (bolts.iter(), None, false, 0);
    while g.state.turn_number == turn && g.state.step != Step::Cleanup {
        match &g.state.awaiting_action {
            Some(AwaitingAction::DeclareAttackers) => { g.attack(&[attacker]); continue; }
            Some(AwaitingAction::DeclareBlockers { .. }) => { g.block(&[(blocker, attacker)]); continue; }
            Some(other) => panic!("{other:?}"),
            None => {}
        }
        let (step, who, empty) = (g.state.step, g.holder(), g.state.stack.is_empty());
        if last != Some(step) { (last, answered, steps) = (Some(step), false, steps + 1); }
        at(g, who, step, empty);
        if who == active && empty && !answered {
            answered = true;
            let bolt = *left.next().expect("a Bolt for each step");
            g.cast(active, bolt, &[Target::Player(other(active))]);
        } else {
            g.pass();
        }
    }
    steps
}

/// When a player may cast a card of its type: an instant whenever they have
/// priority; a sorcery in a main phase of their own turn, the stack empty
/// (CR 117.1a, 307.1).
fn its_time(card: &Printed, whose: PlayerId, active: PlayerId, who: PlayerId, step: Step, empty: bool) -> bool {
    who == whose && (card.instant()
        || who == active && empty && matches!(step, Step::PrecombatMain | Step::PostcombatMain))
}

/// "You must still follow any timing restrictions and permissions, including
/// those based on the card's type. For instance, you can cast a sorcery
/// using flashback only when you could normally cast a sorcery." (CR
/// 702.34a, 117.1a, 307.1)
///
/// Every card with flashback in both players' graveyards, each with a legal
/// target and all the mana there is, at every time either has priority in a
/// turn of either's, with the stack empty and with a spell on it: it is
/// offered to its owner alone, an instant each time, a sorcery in their own
/// main phases with the stack empty.
#[test]
fn every_flashback_card_is_offered_at_its_types_time() {
    let its = flashback_cards("You must still follow any timing restrictions");
    let moments = std::cell::RefCell::new(BTreeSet::new());
    every("each card with flashback in each player's graveyard, at every time a player has priority in each step of a \
        turn of either player's, with the stack empty and with a spell on it", |e| {
        let active = e.one(&[P0, P1]);
        let mut g = Game::new(Step::Upkeep, active);
        let mut fighters = vec![];
        for p in [P0, P1] {
            g.state.get_player_mut(p).life = 200;
            for name in ["Grizzly Bears", "Sol Ring", "Forest"] { g.put(name, p); }
            fighters.push(g.put("Fortress Crab", p));
            for name in ["Savannah Lions", "Lightning Bolt"] { g.graveyard(name, p); }
            for _ in 0..6 { g.library("Forest", p); }
        }
        let owned: Vec<(PlayerId, ObjectId, &Printed)> = [P0, P1].into_iter()
            .flat_map(|p| its.iter().map(move |c| (p, c))).collect::<Vec<_>>().into_iter()
            .map(|(p, c)| (p, g.graveyard(&c.name, p), c)).collect();
        let bolts: Vec<ObjectId> = (0..12).map(|_| g.hand("Lightning Bolt", active)).collect();
        g.start();
        let (a, b) = (fighters[seat(active)], fighters[seat(other(active))]);
        let steps = through_the_turn(&mut g, active, &bolts, a, b, &mut |g, who, step, empty| {
            let mut rich = g.clone();
            rich.mana(who, [12; 6]);
            let offered: BTreeSet<ObjectId> = rich.legal().actions.iter()
                .filter_map(|a| match a { Action::CastSpell { object_id, .. } => Some(*object_id), _ => None }).collect();
            for &(whose, id, card) in &owned {
                assert_eq!(offered.contains(&id), its_time(card, whose, active, who, step, empty),
                    "p{}'s {}, p{} having priority in p{}'s {step:?}, the stack empty: {empty}", whose.0, card.name, who.0, active.0);
            }
            moments.borrow_mut().insert((active, who, format!("{step:?}"), empty));
        });
        assert_eq!(steps, 10, "every step but untap and cleanup, in which nobody has priority");
    });
    assert_eq!(moments.borrow().len(), 2 * 2 * 10 * 2, "either player's turn, either having priority, each step, the stack empty or not");
}

/// Whether `card` has something to aim at, on the board [`given_at_its_time`]
/// plays on: a spell on the stack for one that counters, an attacking
/// creature for Rebuke; the rest always.
fn has_a_target(g: &Game, card: &Printed) -> bool {
    if COUNTERS.contains(&card.name.as_str()) { return !g.state.stack.is_empty(); }
    card.name != "Rebuke" || g.state.combat.as_ref().is_some_and(|c| !c.attackers.is_empty())
}

/// The board of the two tests below: a turn of `active`'s that begins in
/// `step`, `me` with the cards named in their graveyard.
fn given_at_its_time(step: Step, active: PlayerId, me: PlayerId, names: &[&str], givers: &[Giver])
    -> (Game, Vec<ObjectId>, Vec<ObjectId>, Vec<ObjectId>, [ObjectId; 2])
{
    let mut g = Game::new(step, active);
    let mut fighters = vec![];
    for p in [P0, P1] {
        g.state.get_player_mut(p).life = 200;
        fighters.push(g.put("Fortress Crab", p));
        for _ in 0..6 { g.library("Forest", p); }
    }
    for name in ["Chapel Geist", "Sol Ring", "Intangible Virtue", "Forest", "Kindercatch"] { g.put(name, other(me)); }
    g.put("Grizzly Bears", me);
    g.graveyard("Savannah Lions", me);
    g.exile("Think Twice", me);
    let given: Vec<ObjectId> = names.iter().map(|n| g.graveyard(n, me)).collect();
    let by = givers.iter().map(|b| g.hand(b.name(), me)).collect();
    let bolts: Vec<ObjectId> = (0..12).map(|_| g.hand("Lightning Bolt", active)).collect();
    g.start();
    (g, given, by, bolts, [fighters[seat(active)], fighters[seat(other(active))]])
}

/// Hold what is offered through the rest of the turn to [`its_time`]: `given`
/// may be cast from the graveyard for their mana costs, each at its own time
/// and where it has a target, by `me`; and not in the next turn.
fn held_to_its_time(g: &mut Game, active: PlayerId, me: PlayerId, given: &[(ObjectId, &Printed)], bolts: &[ObjectId], fight: [ObjectId; 2]) {
    let turn = g.state.turn_number;
    let check = |g: &Game, who: PlayerId, step: Step, empty: bool| {
        let mut rich = g.clone();
        rich.mana(who, [12; 6]);
        let legal = rich.legal();
        for &(id, card) in given {
            let cost = mana_cost_now(g, card);
            let offered = legal.actions.iter().any(|a| matches!(a, Action::CastSpell { object_id, alternative_cost: Some(c), .. }
                if *object_id == id && Cost::of(c) == cost));
            assert_eq!(offered, its_time(card, me, active, who, step, empty) && has_a_target(g, card),
                "p{}'s {}, p{} having priority in p{}'s {step:?}, the stack empty: {empty}\n{}", me.0, card.name, who.0, active.0, g.log());
        }
    };
    through_the_turn(g, active, bolts, fight[0], fight[1], &mut |g, who, step, empty| check(g, who, step, empty));
    // "Until end of turn": in the caster's next main phase it is gone.
    while g.state.active_player != me || g.state.turn_number == turn { g.next_turn(); }
    g.advance_to(Step::PrecombatMain);
    let mut rich = g.clone();
    rich.mana(me, [12; 6]);
    for &(id, card) in given {
        let left: BTreeSet<Option<Cost>> = card.flashback.iter().cloned().map(Some).collect();
        assert_eq!(rich.ways(id), if has_a_target(g, card) { left } else { BTreeSet::new() }, "{} in the next turn", card.name);
    }
}

/// The same ruling of the flashback Past in Flames gives, to every instant
/// and sorcery card of the pool at once: from its resolving in its caster's
/// main phase to the end of that turn.
#[test]
fn every_spell_past_in_flames_gives_flashback_is_offered_at_its_types_time() {
    assert!(cards_of("You must still follow any timing restrictions").contains(&"Past in Flames".to_string()));
    let all = spells();
    let names: Vec<&str> = all.iter().map(|c| c.name.as_str()).collect();
    every("each instant and sorcery card in the graveyard of either player as their Past in Flames resolves, at every \
        time a player has priority from then on in each step of that turn, with the stack empty and with a spell on it", |e| {
        let me = e.one(&[P0, P1]);
        let (mut g, given, by, bolts, fight) = given_at_its_time(Step::PrecombatMain, me, me, &names, &[PastInFlames]);
        g.cast(me, by[0], &[]);
        g.resolve_top();
        let given: Vec<(ObjectId, &Printed)> = given.into_iter().zip(&all).collect();
        held_to_its_time(&mut g, me, me, &given, &bolts, fight);
    });
}

/// The same ruling of the flashback Snapcaster Mage gives, to each instant
/// and sorcery card of the pool: from its ability's resolving in the upkeep
/// of either player's turn (it has flash) to the end of that turn. Eight
/// cards are given it in a game, by a Snapcaster Mage each.
#[test]
fn every_spell_snapcaster_mage_gives_flashback_is_offered_at_its_types_time() {
    assert!(cards_of("You must still follow any timing restrictions").contains(&"Snapcaster Mage".to_string()));
    let all = spells();
    let eights: Vec<&[Printed]> = all.chunks(8).collect();
    every("each instant and sorcery card given flashback by a Snapcaster Mage of either player in the upkeep of a turn of \
        either's, eight cards to a game, at every time a player has priority from then on in each step of that turn, \
        with the stack empty and with a spell on it", |e| {
        let cards = e.one(&eights);
        let me = e.one(&[P0, P1]);
        let active = e.one(&[P0, P1]);
        let names: Vec<&str> = cards.iter().map(|c| c.name.as_str()).collect();
        let (mut g, given, by, bolts, fight) = given_at_its_time(Step::Upkeep, active, me, &names, &vec![Snapcaster; names.len()]);
        for (&id, by) in given.iter().zip(by) { give(&mut g, me, Snapcaster, by, id); }
        let given: Vec<(ObjectId, &Printed)> = given.into_iter().zip(cards).collect();
        held_to_its_time(&mut g, active, me, &given, &bolts, fight);
    });
}

// ----------------------------------- put into the graveyard, and cast at once

/// How a card comes to be in its owner's graveyard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Arrives {
    /// From the top of the library, by the owner's Ghoulcaller's Bell or the
    /// other player's.
    Milled, MilledByTheOther,
    /// From the bottom of the library, by the owner's Cellar Door.
    FromTheBottom,
    /// Off the top four, by the owner's Mulch or their Forbidden Alchemy.
    Revealed, LookedAt,
    /// From the hand, by Liliana of the Veil's +1, the active player's.
    Discarded,
    /// From the hand, as a cost of the owner's Grimoire of the Dead; from the
    /// top of the library, as a cost of their Deranged Assistant.
    DiscardedAsACost, MilledAsACost,
    /// From the hand, down to seven cards in the owner's cleanup step; and in
    /// one in which a creature dies as an effect ends, so that they have
    /// priority in it.
    DiscardedInTheCleanup, DiscardedAndSomethingDies,
    /// From the top of the library, by a Curse of the Bloody Tome on them,
    /// in their upkeep.
    MilledInTheUpkeep,
    /// From the stack: cast from the hand, it was countered, or resolved.
    CounteredFromTheHand, ResolvedFromTheHand,
}
use Arrives::*;

impl Arrives {
    const ALL: [Arrives; 13] = [Milled, MilledByTheOther, FromTheBottom, Revealed, LookedAt, Discarded, DiscardedAsACost,
        MilledAsACost, DiscardedInTheCleanup, DiscardedAndSomethingDies, MilledInTheUpkeep, CounteredFromTheHand, ResolvedFromTheHand];
    fn never_cast(self) -> bool { !matches!(self, CounteredFromTheHand | ResolvedFromTheHand) }
    /// Whether it is a cost: the ability it pays for is on the stack then,
    /// and who activated it has priority (CR 117.3c).
    fn is_a_cost(self) -> bool { matches!(self, DiscardedAsACost | MilledAsACost) }
    fn in_the_cleanup(self) -> bool { matches!(self, DiscardedInTheCleanup | DiscardedAndSomethingDies) }
    /// The step a game with it begins in.
    fn step(self) -> Step {
        match self {
            MilledInTheUpkeep => Step::Upkeep,
            DiscardedInTheCleanup | DiscardedAndSomethingDies => Step::EndStep,
            _ => Step::PrecombatMain,
        }
    }
    /// Whether it can happen in that turn: a sorcery's effect and a cast at a
    /// sorcery's time only in the owner's own.
    fn can(self, instant: bool, own_turn: bool) -> bool {
        match self {
            Revealed | MilledInTheUpkeep | DiscardedInTheCleanup | DiscardedAndSomethingDies => own_turn,
            CounteredFromTheHand | ResolvedFromTheHand => own_turn || instant,
            _ => true,
        }
    }
    /// Put what it takes on the board, `me` the owner of the card named; the
    /// card, and what brings it about.
    fn set(self, g: &mut Game, me: PlayerId, active: PlayerId, name: &str) -> (ObjectId, Option<ObjectId>) {
        let you = other(me);
        let by = match self {
            Milled => Some(g.put("Ghoulcaller's Bell", me)),
            MilledByTheOther => Some(g.put("Ghoulcaller's Bell", you)),
            FromTheBottom => Some(g.put("Cellar Door", me)),
            Revealed => Some(g.hand("Mulch", me)),
            LookedAt => Some(g.hand("Forbidden Alchemy", me)),
            Discarded => Some(g.put("Liliana of the Veil", active)),
            DiscardedAsACost => Some(g.put("Grimoire of the Dead", me)),
            MilledAsACost => Some(g.put("Deranged Assistant", me)),
            DiscardedInTheCleanup | DiscardedAndSomethingDies => {
                for _ in 0..7 { g.hand("Forest", me); }
                if self == DiscardedAndSomethingDies {
                    // A 0/0 that lives until end of turn.
                    let horde = g.put("Unbreathing Horde", you);
                    g.state.until_end_of_turn.push(TemporaryEffect::ModifyPT { target: horde, power_mod: 3, toughness_mod: 3 });
                }
                None
            }
            MilledInTheUpkeep => {
                attach_curse_to_player(&mut g.state, g.reg, "Curse of the Bloody Tome", you, me);
                None
            }
            CounteredFromTheHand => Some(g.hand("Counterspell", you)),
            ResolvedFromTheHand => None,
        };
        for p in [P0, P1] { for _ in 0..8 { g.library("Forest", p); } }
        let card = match self {
            Discarded | DiscardedAsACost | DiscardedInTheCleanup | DiscardedAndSomethingDies | CounteredFromTheHand
                | ResolvedFromTheHand => g.hand(name, me),
            FromTheBottom => g.library(name, me),
            _ => {
                let card = g.library(name, me);
                g.state.get_player_mut(me).library_order.rotate_right(1);
                card
            }
        };
        (card, by)
    }
    /// Play it: the card is in the graveyard as this returns, `aim` its
    /// targets and X where it is cast.
    fn play(self, g: &mut Game, me: PlayerId, active: PlayerId, card: ObjectId, by: Option<ObjectId>, aim: (&[Target], u32)) {
        let source = by.unwrap_or(card);
        match self {
            Milled => { g.activate(me, source, 0, &[]); g.resolve_top(); }
            MilledByTheOther => { g.activate(other(me), source, 0, &[]); g.resolve_top(); }
            FromTheBottom => { g.activate(me, source, 0, &[Target::Player(me)]); g.resolve_top(); }
            Revealed => { g.cast(me, source, &[]); g.resolve_top(); }
            LookedAt => {
                // The second of the four is the one to keep.
                let keep = g.state.get_player(me).library_order[1];
                g.prefer.insert(0, keep);
                g.cast(me, source, &[]);
                g.resolve_top();
            }
            Discarded => {
                g.prefer.insert(0, card);
                g.activate(active, source, 0, &[]);
                g.resolve_top();
            }
            DiscardedAsACost => {
                g.prefer.insert(0, card);
                g.activate(me, source, 0, &[]);
                g.answer_all();
            }
            MilledAsACost => g.activate(me, source, 0, &[]),
            DiscardedInTheCleanup | DiscardedAndSomethingDies => {
                while !g.asking() { g.pass(); }
                assert!(matches!(g.state.awaiting_action, Some(AwaitingAction::DiscardToHandSize { player, discard_count: 1 }) if player == me));
                g.act(me, &Action::DiscardCards { cards: vec![card] });
            }
            MilledInTheUpkeep => g.resolve_top(),
            CounteredFromTheHand | ResolvedFromTheHand => {
                g.give_priority(me);
                let cost = printed(&g.name(card)).cost.unwrap();
                g.mana(me, cost.just(aim.1));
                g.cast_for(me, card, None, Some(aim.0), aim.1, &[]);
                if self == CounteredFromTheHand { g.cast(other(me), source, &[obj(card)]); }
                g.resolve_top();
            }
        }
        for p in [P0, P1] { g.mana(p, [0; 6]); }
        assert_eq!(g.zone(card), Some(Zone::Graveyard), "{self:?}\n{}", g.log());
    }
}

/// "You can cast a spell using flashback even if it was somehow put into
/// your graveyard without having been cast." And: "If a card with flashback
/// is put into your graveyard during your turn, you can cast it if it's
/// legal to do so before any other player can take any actions." (CR
/// 702.34a, 117.3b: "The active player receives priority after a spell or
/// ability (other than a mana ability) resolves.")
///
/// Every card with flashback, put into its owner's graveyard by an effect
/// (milled, from the bottom, revealed, looked at, discarded), as a cost
/// (discarded, milled), by the turn itself (discarded down to seven cards),
/// and, having been cast, countered or resolved, in a turn of either
/// player's. In its owner's turn the owner is the next to be asked, and may
/// cast it there and then when it is a time for its type: an instant always,
/// a sorcery when it came in a main phase and left the stack empty. In the
/// cleanup step it is no time for either: "Normally, no player receives
/// priority during the cleanup step" (CR 514.3); but where a creature dies in
/// it "the active player gets priority" (CR 514.3a), and may cast an instant.
/// Otherwise it is cast as soon as there is such a time. It costs its
/// flashback cost, and is exiled.
#[test]
fn every_flashback_card_put_into_a_graveyard_may_be_cast_from_there_before_anybody_else_acts() {
    let its = flashback_cards("You can cast a spell using flashback even if it was somehow put into your graveyard");
    assert_eq!(flashback_cards("If a card with flashback is put into your graveyard during your turn").len(), its.len());
    let ways = std::cell::RefCell::new(BTreeSet::new());
    every("each card with flashback, put into its owner's graveyard milled by either player, from the bottom, revealed, \
        looked at, discarded to an ability, discarded or milled as a cost, discarded in the cleanup step, in which a \
        creature dies or not, milled in the upkeep, countered or resolved, in a turn of either player's in which that \
        can happen, either player its owner", |e| {
        let card = e.one(&its);
        let me = e.one(&[P0, P1]);
        let own_turn = e.yes();
        let active = if own_turn { me } else { other(me) };
        let can: Vec<Arrives> = Arrives::ALL.into_iter().filter(|w| w.can(card.instant(), own_turn)).collect();
        let way = e.one(&can);
        let mut g = Game::new(way.step(), active);
        let library = [vec![], vec![]];
        let you = other(me);
        // Two of everything a card of these is aimed at: it may be cast twice.
        let b = Board {
            me: seat(me), library,
            bears: g.put("Grizzly Bears", me), corpse: g.put("Walking Corpse", me),
            tusker: g.put("Kalonian Tusker", you), heron: g.put("Moon Heron", you), ring: g.put("Sol Ring", you),
            lions: g.graveyard("Savannah Lions", me), bolt: g.graveyard("Lightning Bolt", me),
            piker: g.graveyard("Goblin Piker", you), divination: g.graveyard("Divination", you),
            spare: g.exile("Mountain", me),
        };
        let again = Board {
            me: seat(me), library: [vec![], vec![]],
            bears: g.put("Coral Merfolk", me), corpse: g.put("Goblin Piker", me),
            tusker: g.put("Thraben Purebloods", you), heron: g.put("Abbey Griffin", you), ring: g.put("Sol Ring", you),
            lions: g.graveyard("Savannah Lions", me), bolt: b.bolt,
            piker: g.graveyard("Goblin Piker", you), divination: g.graveyard("Divination", you), spare: b.spare,
        };
        let (spell, by) = way.set(&mut g, me, active, &card.name);
        g.prefer = vec![b.bears, b.tusker];
        if way == MilledInTheUpkeep {
            // The curse's ability triggers as the upkeep begins: begin in the
            // turn before.
            g.state.active_player = you;
            g.state.priority_player = Some(you);
            g.state.step = Step::EndStep;
            g.start();
            g.next_turn();
            assert_eq!((g.state.active_player, g.state.step, g.state.stack.len()), (me, Step::Upkeep, 1), "{}", g.log());
        } else {
            g.start();
        }
        let (aim, x) = b.aim(&card.name);
        way.play(&mut g, me, active, spell, by, (&aim, x));
        // It is there: whoever is asked next is the first to do anything. In
        // the cleanup step nobody is, and it is the next turn.
        g.asked.clear();
        let over = way == DiscardedInTheCleanup;
        assert_eq!(g.next, Some(if way.is_a_cost() { me } else if over { you } else { active }), "{way:?}\n{}", g.log());
        assert_eq!((g.state.active_player, g.state.step), if over { (you, Step::Upkeep) }
            else if way.in_the_cleanup() { (me, Step::Cleanup) } else { (active, way.step()) });
        let (aim, x) = again.aim(&card.name);
        let cost = card.flashback.clone().unwrap();
        let at_once = !over && (card.instant() || own_turn && way.step() == Step::PrecombatMain && !way.is_a_cost());
        assert_eq!(g.state.stack.is_empty(), !way.is_a_cost(), "{way:?}\n{}", g.log());
        if own_turn || g.holder() == me {
            assert_eq!(!g.ways_with_plenty(me, spell).is_empty(), at_once, "{} {way:?}\n{}", card.name, g.log());
        }
        if at_once {
            if !own_turn { g.give_priority(me); }
        } else if card.instant() {
            g.give_priority(me);
        } else {
            if way.is_a_cost() { g.resolve_top(); }
            while !(g.state.active_player == me && g.state.step == Step::PrecombatMain && g.state.stack.is_empty()) {
                if g.state.active_player != me { g.next_turn(); }
                g.resolve_all();
                g.advance_to(Step::PrecombatMain);
            }
        }
        g.mana(me, cost.just(x));
        g.cast_for(me, spell, Some(&cost), Some(&aim), x, &[]);
        if own_turn && at_once { assert!(g.asked.iter().all(|&p| p == me), "nobody else did anything: {:?}", g.asked); }
        assert_eq!((g.zone(spell), g.pool(me)), (Some(Zone::Stack), [0; 6]));
        g.resolve_all();
        assert_eq!(g.zone(spell), Some(Zone::Exile), "{} {way:?}\n{}", card.name, g.log());
        ways.borrow_mut().insert((format!("{way:?}"), own_turn));
    });
    assert_eq!(ways.borrow().len(), 22, "thirteen ways, four of them in the owner's turn alone: {ways:?}");
}

/// The same two rulings of the flashback Snapcaster Mage and Past in Flames
/// give: every instant and sorcery card of the pool, put into its owner's
/// graveyard without having been cast in that same main phase, is given it
/// by either; its owner is the next to be asked as that resolves, and casts
/// it there and then before anybody else does anything. (Rebuke waits for
/// an attack, and one that counters is cast at a Lightning Bolt its owner
/// casts first.)
#[test]
fn every_spell_never_cast_may_be_cast_at_once_when_it_is_given_flashback() {
    for ruling in ["You can cast a spell using flashback even if it was somehow put into your graveyard",
        "If a card with flashback is put into your graveyard during your turn"] {
        assert!(GIVERS.iter().all(|g| cards_of(ruling).contains(&g.name().to_string())), "{ruling}");
    }
    let all = spells();
    let ways: Vec<Arrives> = Arrives::ALL.into_iter().filter(|w| w.never_cast() && w.step() == Step::PrecombatMain).collect();
    every("each instant and sorcery card, put into its owner's graveyard milled by either player, from the bottom, \
        revealed, looked at, discarded to an ability, discarded or milled as a cost, and given flashback by Snapcaster \
        Mage or Past in Flames in that main phase, either player its owner", |e| {
        let card = e.one(&all);
        let giver = e.one(&GIVERS);
        let me = e.one(&[P0, P1]);
        let way = e.one(&ways);
        let mut g = Game::new(Step::PrecombatMain, me);
        let b = Rich::on(&mut g, me);
        let (spell, by) = way.set(&mut g, me, me, &card.name);
        let giving = g.hand(giver.name(), me);
        g.prefer = vec![spell];
        g.start();
        way.play(&mut g, me, me, spell, by, (&[], 0));
        g.resolve_all();
        let print = BTreeSet::from_iter(card.flashback.iter().cloned().map(Some));
        give(&mut g, me, giver, giving, spell);
        assert_eq!(g.next, Some(me), "{}", g.log());
        g.asked.clear();
        b.ready_for(&mut g, me, &card);
        let cost = mana_cost_now(&g, &card);
        let mut ways = print;
        ways.insert(Some(cost.clone()));
        assert_eq!(g.ways_with_plenty(me, spell), ways, "{} {way:?} given flashback by {giver:?}\n{}", card.name, g.log());
        g.mana(me, cost.just(1));
        g.cast_for(me, spell, Some(&cost), None, 1, &[]);
        if card.name != "Rebuke" { assert!(g.asked.iter().all(|&p| p == me), "nobody else did anything: {:?}", g.asked); }
        g.resolve_all();
        assert_eq!(g.zone(spell), Some(Zone::Exile), "{} {way:?}\n{}", card.name, g.log());
    });
}

// ------------------------------------------ what a flashback cost may be

/// The two cards that give flashback, of which the rulings below are.
fn of_the_givers(ruling: &str) {
    assert_eq!(cards_of(ruling), ["Past in Flames", "Snapcaster Mage"], "{ruling}");
}

/// "If you cast an instant or sorcery with {X} in its mana cost this way,
/// you still choose the value of X as part of casting the spell and pay
/// that cost." (CR 601.2b, 601.2f)
///
/// Devil's Play, the one such card of the pool, given flashback by either
/// card, cast for that ({X}{R}) or for the flashback it prints
/// ({X}{R}{R}{R}), at a player or a creature, with mana for an X of none to
/// six and each X up to that chosen: the X chosen is paid and shown to both
/// players, that much damage is dealt, and the rest of the mana is left.
#[test]
fn every_x_of_a_spell_given_flashback_is_chosen_and_paid_for() {
    of_the_givers("If you cast an instant or sorcery with {X} in its mana cost this way");
    let with_x: Vec<Printed> = spells().into_iter().filter(|c| c.cost.as_ref().unwrap().x > 0).collect();
    assert_eq!(with_x.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Devil's Play"]);
    every("a Devil's Play given flashback by Snapcaster Mage or Past in Flames, cast by either player for that or for the \
        flashback it prints, at either player or a creature, the mana for an X of none to six, and each X up to that", |e| {
        let card = &with_x[0];
        let giver = e.one(&GIVERS);
        let me = e.one(&[P0, P1]);
        let cost = if e.yes() { card.flashback.clone().unwrap() } else { card.cost.clone().unwrap() };
        let mut g = Game::new(Step::PrecombatMain, me);
        let spell = g.graveyard(&card.name, me);
        let crab = g.put("Kindercatch", other(me));
        let by = g.hand(giver.name(), me);
        g.start();
        give(&mut g, me, giver, by, spell);
        let at = e.one(&[Target::Player(P0), Target::Player(P1), obj(crab)]);
        let there = e.of(7) as u32;
        let x = e.of(there as usize + 1) as u32;
        let mut mana = cost.just(0);
        mana[5] += there;
        g.mana(me, mana);
        g.cast_for(me, spell, Some(&cost), Some(std::slice::from_ref(&at)), x, &[]);
        assert_eq!(g.pool(me), [0, 0, 0, 0, 0, there - x], "X is what is paid for it");
        for who in [P0, P1] {
            let seen = GameView::for_player(&g.state, who, g.reg);
            assert_eq!(seen.stack[0].x_value, Some(x));
        }
        g.resolve_all();
        let life = [P0, P1].map(|p| 20 - g.state.get_player(p).life);
        let hurt = if g.zone(crab) == Some(Zone::Battlefield) { g.state.get_object(crab).unwrap().damage_marked } else { 6 };
        let dealt = |t: Target| if t == at { x } else { 0 };
        assert_eq!((life, hurt), ([dealt(Target::Player(P0)) as i32, dealt(Target::Player(P1)) as i32], dealt(obj(crab))));
        assert_eq!(g.zone(spell), Some(Zone::Exile));
    });
}

/// "If a card has multiple instances of flashback, you may choose any of its
/// flashback costs to pay." Every card that prints flashback, given it once
/// or twice more by Snapcaster Mage and Past in Flames: it may be cast for
/// its mana cost and for the flashback cost it prints, whichever the mana
/// pays, the one chosen is what is paid, and it is exiled.
#[test]
fn every_flashback_cost_of_a_card_with_several_may_be_paid() {
    of_the_givers("If a card has multiple instances of flashback");
    let all: Vec<Printed> = spells().into_iter().filter(|c| c.flashback.is_some()).collect();
    assert_eq!(all.len(), 27);
    every("each card that prints flashback, given it also by a Snapcaster Mage, a Past in Flames, two of either or one of \
        each, cast by either player for its mana cost or for the flashback it prints, with just that mana", |e| {
        let card = e.one(&all);
        let givers = e.one(&[vec![Snapcaster], vec![PastInFlames], vec![Snapcaster, Snapcaster],
            vec![Snapcaster, PastInFlames], vec![PastInFlames, Snapcaster], vec![PastInFlames, PastInFlames]]);
        let me = e.one(&[P0, P1]);
        let mut g = Game::new(Step::PrecombatMain, me);
        Rich::on(&mut g, me);
        let spell = g.graveyard(&card.name, me);
        let by: Vec<ObjectId> = givers.iter().map(|b| g.hand(b.name(), me)).collect();
        g.start();
        for (&giver, by) in givers.iter().zip(by) { give(&mut g, me, giver, by, spell); }
        let (given, own) = (card.cost.clone().unwrap(), card.flashback.clone().unwrap());
        let both = BTreeSet::from([Some(given.clone()), Some(own.clone())]);
        assert_eq!(g.ways_with_plenty(me, spell), both, "{}\n{}", card.name, g.log());
        for who in [P0, P1] {
            let seen = GameView::for_player(&g.state, who, g.reg);
            let it = seen.graveyards.iter().flat_map(|(_, cards)| cards).find(|c| c.object_id == spell).unwrap();
            assert_eq!(it.flashback_costs.iter().map(Cost::of).map(Some).collect::<BTreeSet<_>>(), both, "both are shown to p{}", who.0);
        }
        let paid = if e.yes() { own } else { given };
        let mana = paid.just(1);
        g.mana(me, mana);
        assert_eq!(g.ways(spell), both.into_iter().filter(|c| c.as_ref().unwrap().paid_by(&mana)).collect(), "{}", card.name);
        g.cast_for(me, spell, Some(&paid), None, 1, &[]);
        assert_eq!(g.pool(me), [0; 6], "{}: {paid:?}", card.name);
        g.resolve_all();
        assert_eq!(g.zone(spell), Some(Zone::Exile));
    });
}

/// A card made for the test below: an instant or sorcery with no effect,
/// and this mana cost or none.
struct Blank { name: &'static str, instant: bool, cost: Option<ManaCost> }

impl CardBehavior for Blank {
    fn card_data(&self) -> CardData {
        CardData {
            name: self.name.into(),
            cost: self.cost.clone(),
            card_types: vec![if self.instant { CardType::Instant } else { CardType::Sorcery }],
            ..CardData::default()
        }
    }
}

/// "If a card with no mana cost gains flashback, it has no flashback cost.
/// It can't be cast this way." (CR 118.6: "Some objects have no mana cost.
/// This represents an unpayable cost.")
///
/// No instant or sorcery card of the pool is without a mana cost, so one of
/// each is made for this, and beside them one of each whose mana cost is
/// {0}: given flashback by either card, the first may not be cast with any
/// mana, and shows no flashback cost; the second is cast for nothing, and
/// exiled.
#[test]
fn every_card_without_a_mana_cost_given_flashback_may_not_be_cast() {
    of_the_givers("If a card with no mana cost gains flashback");
    static MADE: OnceLock<CardRegistry> = OnceLock::new();
    let made = MADE.get_or_init(|| {
        let mut made = registry();
        for (name, instant, cost) in [
            ("Sorcery Without A Cost", false, None), ("Instant Without A Cost", true, None),
            ("Sorcery For Nothing", false, Some(ManaCost::free())), ("Instant For Nothing", true, Some(ManaCost::free())),
        ] { made.register(Box::new(Blank { name, instant, cost })); }
        made
    });
    every("an instant or a sorcery with no mana cost or one of nothing, given flashback by Snapcaster Mage or Past in \
        Flames, with no mana and with plenty, either player its owner", |e| {
        let costs_nothing = e.yes();
        let kind = e.one(&["Instant", "Sorcery"]);
        let giver = e.one(&GIVERS);
        let me = e.one(&[P0, P1]);
        let mut g = Game::with(made, Step::PrecombatMain, me);
        let spell = g.graveyard(&format!("{kind} {}", if costs_nothing { "For Nothing" } else { "Without A Cost" }), me);
        let by = g.hand(giver.name(), me);
        g.start();
        give(&mut g, me, giver, by, spell);
        g.mana(me, if e.yes() { [12; 6] } else { [0; 6] });
        let nothing = Cost { x: 0, any: 0, of: [0; 5] };
        assert_eq!(g.ways(spell), if costs_nothing { BTreeSet::from([Some(nothing.clone())]) } else { BTreeSet::new() }, "{}", g.log());
        let seen = GameView::for_player(&g.state, me, g.reg);
        let it = seen.graveyards.iter().flat_map(|(_, cards)| cards).find(|c| c.object_id == spell).unwrap();
        assert_eq!(it.flashback_costs.len(), usize::from(costs_nothing));
        // Nor does the engine take a cast it did not offer.
        if !costs_nothing {
            for alternative_cost in [None, Some(ManaCost::free())] {
                let cast = Action::CastSpell { object_id: spell, targets: vec![], sacrifice: None, exile_count: None,
                    exile_ids: vec![], alternative_cost, tap_plan: vec![] };
                assert!(!g.legal().permits(&cast));
            }
            return;
        }
        let pool = g.pool(me);
        g.cast_for(me, spell, Some(&nothing), Some(&[]), 0, &[]);
        assert_eq!(g.pool(me), pool);
        g.resolve_all();
        assert_eq!(g.zone(spell), Some(Zone::Exile));
    });
}

/// "If you cast a spell with flashback, you can't pay any alternative costs
/// such as overload costs. You can pay additional costs such as kicker
/// costs. If the spell has any mandatory additional costs, you must pay
/// those to cast the spell with flashback." (CR 118.9a: "Only one
/// alternative cost can be applied to any one spell as it's being cast.")
///
/// Every instant and sorcery card of the pool with an additional cost, each
/// of them mandatory, given flashback by either card, beside none to three
/// of what it is paid with, and beside a Rooftop Storm, the one card of the
/// pool with an alternative cost, or not: it may be cast for its flashback
/// cost, and no other, exactly when there is enough to pay with, and each
/// way of paying it is paid. That no other instant or sorcery is offered
/// for an alternative cost beside a Rooftop Storm either is held by
/// [`every_spell_given_flashback_costs_its_mana_cost`].
#[test]
fn every_additional_cost_of_a_spell_given_flashback_must_be_paid() {
    of_the_givers("If you cast a spell with flashback, you can't pay any alternative costs");
    let its: Vec<Printed> = spells().into_iter().filter(|c| c.text.contains("As an additional cost")).collect();
    assert_eq!(its.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Altar's Reap", "Corpse Lunge", "Harvest Pyre", "Infernal Plunge"]);
    every("each instant and sorcery card with an additional cost, given flashback by Snapcaster Mage or Past in Flames, \
        beside none to three creatures or cards to pay it with and a Rooftop Storm or not, cast by either player \
        paying with each of them, or for Harvest Pyre with the first of them, however many", |e| {
        let card = e.one(&its);
        let giver = e.one(&GIVERS);
        let me = e.one(&[P0, P1]);
        let there = e.of(4);
        let mut g = Game::new(Step::PrecombatMain, me);
        let (sacrifices, any_card) = (card.text.contains("sacrifice a creature"), card.name == "Harvest Pyre");
        let spell = g.graveyard(&card.name, me);
        let mut fodder: Vec<ObjectId> = (0..there).map(|_| if sacrifices { g.put("Grizzly Bears", me) }
            else { g.graveyard(if any_card { "Lightning Bolt" } else { "Grizzly Bears" }, me) }).collect();
        // The other player's pay for nothing.
        if sacrifices { g.put("Goblin Piker", other(me)); } else { g.graveyard("Goblin Piker", other(me)); }
        g.put("Fortress Crab", other(me));
        for _ in 0..4 { g.library("Forest", me); }
        if e.yes() { g.put("Rooftop Storm", me); }
        let by = g.hand(giver.name(), me);
        g.start();
        give(&mut g, me, giver, by, spell);
        if sacrifices && giver == Snapcaster || any_card && giver == PastInFlames { fodder.push(by); }
        let cost = card.cost.clone().unwrap();
        let may = any_card || !fodder.is_empty();
        assert_eq!(g.ways_with_plenty(me, spell), if may { BTreeSet::from([Some(cost.clone())]) } else { BTreeSet::new() },
            "{} beside {}\n{}", card.name, fodder.len(), g.log());
        if !may { return; }
        let paid = if any_card { fodder[..e.of(fodder.len() + 1)].to_vec() } else { vec![e.one(&fodder)] };
        g.mana(me, cost.just(0));
        if any_card && paid.is_empty() && !fodder.is_empty() {
            // Nothing exiled is an answer too: X is nothing.
            let action = g.legal().actions.into_iter().find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell)).unwrap();
            g.act(me, &action);
            g.answer(ResolvedChoice::ChosenExileSet(vec![]));
        } else {
            g.cast_for(me, spell, Some(&cost), None, 0, &paid);
        }
        assert_eq!((g.zone(spell), g.pool(me)), (Some(Zone::Stack), [0; 6]));
        let went = if sacrifices { Zone::Graveyard } else { Zone::Exile };
        let was = if sacrifices { Zone::Battlefield } else { Zone::Graveyard };
        for &c in &fodder {
            assert_eq!(g.zone(c), Some(if paid.contains(&c) { went } else { was }), "{}: just what was chosen pays\n{}", card.name, g.log());
        }
        g.resolve_all();
        assert_eq!(g.zone(spell), Some(Zone::Exile));
    });
}

// ------------------- a creature card exiled, a creature sacrificed, to cast it

/// What a creature a player controls may be: a card of their own, a token,
/// or a card that another player owns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Whose { Own, Token, Anothers }

impl Whose {
    const ALL: [Whose; 3] = [Whose::Own, Whose::Token, Whose::Anothers];
    /// One of these on the battlefield, `me` controlling it: the card named,
    /// or a 2/2 Zombie token.
    fn put(self, g: &mut Game, name: &str, me: PlayerId) -> ObjectId {
        match self {
            Whose::Own => g.put(name, me),
            Whose::Token => {
                let id = g.state.create_token_with_subtypes("", me, 2, 2, vec![Color::Black], vec![CardType::Creature], vec![],
                    vec!["Zombie".into()], g.reg)[0];
                g.state.get_object_mut(id).unwrap().summoning_sick = false;
                id
            }
            Whose::Anothers => {
                // As one that Grimoire of the Dead put there under their control.
                let id = g.put(name, other(me));
                let it = g.state.get_object_mut(id).unwrap();
                (it.controller, it.base_controller) = (me, me);
                id
            }
        }
    }
}

/// How a spell with an additional cost is cast.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    /// From the hand, for its mana cost, or for {0} beside a Rooftop Storm.
    FromTheHand, ForNothing,
    /// From the graveyard, by the flashback this gives it.
    Given(Giver),
}
use How::*;

impl How {
    /// The ways the card can be cast: a Zombie creature card for nothing, an
    /// instant or sorcery by flashback.
    fn of(card: &Printed) -> Vec<How> {
        if card.line.contains("Creature") {
            assert!(card.line.contains("Zombie"));
            vec![FromTheHand, ForNothing]
        } else {
            vec![FromTheHand, Given(Snapcaster), Given(PastInFlames)]
        }
    }
    /// Whose turn it may be cast in this way, `me` its caster: an instant in
    /// either player's, but where Past in Flames, a sorcery, gives it
    /// flashback; a sorcery or a creature in its caster's own.
    fn turns(self, card: &Printed, me: PlayerId) -> Vec<PlayerId> {
        if card.instant() && self != Given(PastInFlames) { vec![me, other(me)] } else { vec![me] }
    }
    /// The game with the card where it is cast from, begun, `me` having
    /// priority: the card, and the cost that replaces its mana cost.
    fn begin(self, g: &mut Game, me: PlayerId, card: &Printed) -> (ObjectId, Option<Cost>, Option<ObjectId>) {
        let id = if matches!(self, Given(_)) { g.graveyard(&card.name, me) } else { g.hand(&card.name, me) };
        if self == ForNothing { g.put("Rooftop Storm", me); }
        let by = if let Given(giver) = self { Some(g.hand(giver.name(), me)) } else { None };
        g.start();
        if let Given(giver) = self { give(g, me, giver, by.unwrap(), id); }
        g.give_priority(me);
        let instead = match self {
            FromTheHand => None,
            ForNothing => Some(Cost { x: 0, any: 0, of: [0; 5] }),
            Given(_) => card.cost.clone(),
        };
        (id, instead, by)
    }
}

/// "You must exile exactly one creature card from your graveyard to cast
/// this spell; you cannot cast it without exiling a creature card, and you
/// cannot exile additional creature cards." (CR 118.8, 601.2h)
///
/// Corpse Lunge, Makeshift Mauler and Stitched Drake, cast from the hand,
/// the Zombies also for Rooftop Storm's {0} and Corpse Lunge also by
/// flashback given it, beside none to three creature cards and none to two
/// others in its owner's graveyard and none to two creature cards in the
/// other player's: it may be cast exactly when there is a creature card in
/// its owner's. The question is which one of those; an answer of none, of
/// two, of another card or of the other player's is not taken, and the cast
/// stays as it was; and the one chosen is exiled, and nothing else.
#[test]
fn every_spell_that_exiles_a_creature_card_exiles_exactly_one() {
    let its: Vec<Printed> = cards_of("You must exile exactly one creature card from your graveyard").iter().map(|n| printed(n)).collect();
    assert_eq!(its.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Corpse Lunge", "Makeshift Mauler", "Stitched Drake"]);
    every("each of the three cards that exile a creature card, cast by either player each way the pool allows, the \
        instant in either's turn, beside none to three creature cards and none to two others in their graveyard and none \
        to two creature cards in the other's, exiling each of them", |e| {
        let card = e.one(&its);
        let how = e.one(&How::of(&card));
        let me = e.one(&[P0, P1]);
        let (mine, others, theirs) = (e.of(4), e.of(3), e.of(3));
        let mut g = Game::new(Step::PrecombatMain, e.one(&how.turns(&card, me)));
        let bodies: Vec<ObjectId> = ["Grizzly Bears", "Kalonian Tusker", "Fortress Crab"][..mine].iter().map(|n| g.graveyard(n, me)).collect();
        let rest: Vec<ObjectId> = ["Lightning Bolt", "Sol Ring"][..others].iter().map(|n| g.graveyard(n, me)).collect();
        let their: Vec<ObjectId> = (0..theirs).map(|_| g.graveyard("Goblin Piker", other(me))).collect();
        let crab = g.put("Fortress Crab", other(me));
        let (spell, instead, _) = how.begin(&mut g, me, &card);
        let cost = instead.clone().or(card.cost.clone()).unwrap();
        let ways = g.ways_with_plenty(me, spell);
        if mine == 0 {
            assert!(ways.is_empty(), "{} with no creature card\n{}", card.name, g.log());
            return;
        }
        assert!(ways.contains(&instead), "{}: {ways:?}", card.name);
        g.mana(me, cost.just(0));
        let offered: Vec<Action> = g.legal().actions.into_iter().filter(|a| matches!(a,
            Action::CastSpell { object_id, alternative_cost, targets, .. } if *object_id == spell
                && alternative_cost.as_ref().map(Cost::of) == instead && targets.iter().all(|t| *t == obj(crab)))).collect();
        assert_eq!(offered.len(), 1);
        g.act(me, &offered[0]);
        let everything: BTreeMap<ObjectId, Zone> = g.state.each_object().map(|o| (o.id, o.zone)).collect();
        let ResolutionChoiceKind::ChooseExileFromGraveyard { options, min, max, .. } = g.prompt().1 else { panic!("{:?}", g.prompt()) };
        assert_eq!((g.prompt().0, options.iter().copied().collect::<BTreeSet<_>>(), min, max),
            (me, bodies.iter().copied().collect(), 1, 1));

        let mut wrong = vec![vec![], vec![spell], vec![crab]];
        if mine > 1 { wrong.push(bodies[..2].to_vec()); wrong.push(bodies.clone()); }
        for &c in rest.iter().chain(&their) { wrong.push(vec![c]); wrong.push(vec![bodies[0], c]); }
        wrong.push(vec![bodies[0], bodies[0]]);
        for answer in wrong {
            // It is asked again, or the cast is taken back (CR 734.1).
            let mut g = g.clone();
            g.answer(ResolvedChoice::ChosenExileSet(answer.clone()));
            if g.asking() {
                assert!(matches!(g.prompt().1, ResolutionChoiceKind::ChooseExileFromGraveyard { .. }), "{answer:?} is taken\n{}", g.log());
            } else {
                assert!(g.state.stack.is_empty() && g.ways(spell).contains(&instead), "{answer:?}\n{}", g.log());
            }
            assert_eq!(g.state.each_object().map(|o| (o.id, o.zone)).collect::<BTreeMap<_, _>>(), everything, "{answer:?}");
            assert_eq!(g.pool(me), cost.just(0), "nothing is paid");
        }
        let one = e.one(&bodies);
        let power = g.size(one).0;
        g.answer(ResolvedChoice::ChosenExileSet(vec![one]));
        let mut after = everything;
        after.insert(spell, Zone::Stack);
        after.insert(one, Zone::Exile);
        assert_eq!(g.state.each_object().map(|o| (o.id, o.zone)).collect::<BTreeMap<_, _>>(), after, "just that one, and the spell is cast");
        assert_eq!(g.pool(me), [0; 6]);
        g.resolve_all();
        if card.name == "Corpse Lunge" {
            assert_eq!(g.state.get_object(crab).unwrap().damage_marked, power as u32);
        } else {
            assert_eq!(g.zone(spell), Some(Zone::Battlefield));
        }
    });
}

/// "Players can only respond once this spell has been cast and all its costs
/// have been paid. No one can try to otherwise remove the creature card you
/// exiled in order to prevent you from casting this spell." (CR 601.2,
/// 601.2i, 117.3c)
///
/// The same three cards each way they are cast, the other player with a
/// Purify the Grave, a Memory's Journey and all the mana they want: from the
/// cast's beginning until it is paid for nobody but its caster is asked
/// anything, and its caster is the first to have priority. When the other
/// player has it, the creature card is in exile and they may aim at each
/// other card of a graveyard and not at that; and whatever they answer with,
/// at whatever it may be aimed, the spell resolves.
#[test]
fn every_answer_to_a_spell_that_exiled_a_creature_card_comes_too_late() {
    let its: Vec<Printed> = cards_of("Players can only respond once this spell has been cast and all its costs have been paid. No one can try to otherwise remove")
        .iter().map(|n| printed(n)).collect();
    assert_eq!(its.len(), 3);
    every("each of the three cards that exile a creature card, cast by either player each way the pool allows, the \
        instant in either's turn, from a graveyard with one to three creature cards and none or one other, exiling each; \
        the other player answering with nothing, a Purify the Grave at each card it may be aimed at, or a Memory's Journey for up to three", |e| {
        let card = e.one(&its);
        let how = e.one(&How::of(&card));
        let me = e.one(&[P0, P1]);
        let you = other(me);
        let (mine, others) = (1 + e.of(3), e.of(2));
        let mut g = Game::new(Step::PrecombatMain, e.one(&how.turns(&card, me)));
        let bodies: Vec<ObjectId> = ["Grizzly Bears", "Kalonian Tusker", "Fortress Crab"][..mine].iter().map(|n| g.graveyard(n, me)).collect();
        if others > 0 { g.graveyard("Lightning Bolt", me); }
        g.graveyard("Goblin Piker", you);
        let crab = g.put("Fortress Crab", you);
        let (purify, journey) = (g.hand("Purify the Grave", you), g.hand("Memory's Journey", you));
        let (spell, instead, _) = how.begin(&mut g, me, &card);
        let one = e.one(&bodies);
        let power = g.size(one).0;
        g.mana(me, instead.clone().or(card.cost.clone()).unwrap().just(0));
        g.asked.clear();
        g.cast_for(me, spell, instead.as_ref(), None, 0, &[one]);
        assert!(g.asked.iter().all(|&p| p == me), "nobody else is asked anything: {:?}", g.asked);
        assert_eq!(g.next, Some(me), "its caster has priority first");
        g.pass();
        assert_eq!((g.holder(), g.zone(spell), g.zone(one), g.pool(me)), (you, Some(Zone::Stack), Some(Zone::Exile), [0; 6]));

        g.mana(you, [12; 6]);
        let aims: BTreeSet<ObjectId> = g.legal().actions.iter().filter_map(|a| match a {
            Action::CastSpell { object_id, targets, .. } if *object_id == purify => match targets[..] { [Target::Object(t)] => Some(t), _ => None },
            _ => None,
        }).collect();
        let buried: BTreeSet<ObjectId> = g.state.each_object().filter(|o| o.zone == Zone::Graveyard).map(|o| o.id).collect();
        assert_eq!(aims, buried, "every card in a graveyard, and not the exiled one");
        assert!(!aims.contains(&one));
        let answer = e.of(aims.len() + 2);
        if answer < aims.len() {
            let at = *aims.iter().nth(answer).unwrap();
            g.cast(you, purify, &[obj(at)]);
        } else if answer == aims.len() {
            let all: Vec<Target> = buried.iter().filter(|&&c| g.state.get_object(c).unwrap().owner == me).take(3).map(|&c| obj(c)).collect();
            g.cast(you, journey, &[vec![Target::Player(me)], all].concat());
        }
        g.resolve_all();
        assert_eq!(g.zone(one), Some(Zone::Exile));
        if card.name == "Corpse Lunge" {
            assert_eq!(g.state.get_object(crab).unwrap().damage_marked, power as u32, "{}", g.log());
        } else {
            assert_eq!(g.zone(spell), Some(Zone::Battlefield), "{}", g.log());
        }
    });
}

/// "You must sacrifice exactly one creature to cast this spell; you cannot
/// cast it without sacrificing a creature, and you cannot sacrifice
/// additional creatures." (CR 118.8, 601.2h)
///
/// Altar's Reap and Infernal Plunge, from the hand and by flashback given
/// them, beside each set of a creature card of their caster's, a token and a
/// creature that the other player owns and they control, none to two
/// creatures the other player controls, the second of them owned by the
/// caster, and an artifact: they may be cast exactly when their caster
/// controls a creature, once for each, naming that one; no cast without one,
/// with the other player's or with the artifact is taken; and the one named
/// is sacrificed, to its owner's graveyard, and nothing else.
#[test]
fn every_spell_that_sacrifices_a_creature_sacrifices_exactly_one() {
    let its: Vec<Printed> = cards_of("You must sacrifice exactly one creature to cast this spell").iter().map(|n| printed(n)).collect();
    assert_eq!(its.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Altar's Reap", "Infernal Plunge"]);
    every("each of the two cards that sacrifice a creature, cast by either player from the hand or by flashback given by \
        Snapcaster Mage or Past in Flames, the instant in either's turn, beside each set of a creature card of theirs, a \
        token and a creature the other player owns, and none to two creatures the other player controls, sacrificing each", |e| {
        let card = e.one(&its);
        let how = e.one(&How::of(&card));
        let me = e.one(&[P0, P1]);
        let (mine, theirs) = (e.some(&Whose::ALL), e.of(3));
        let mut g = Game::new(Step::PrecombatMain, e.one(&how.turns(&card, me)));
        let mut bodies: Vec<ObjectId> = mine.iter().map(|w| w.put(&mut g, "Grizzly Bears", me)).collect();
        let their: Vec<ObjectId> = [Whose::Own, Whose::Anothers][..theirs].iter().map(|w| w.put(&mut g, "Goblin Piker", other(me))).collect();
        let cleaver = g.put("Butcher's Cleaver", me);
        let library: Vec<ObjectId> = (0..4).map(|_| g.library("Forest", me)).collect();
        let (spell, instead, by) = how.begin(&mut g, me, &card);
        if how == Given(Snapcaster) { bodies.extend(by); }
        g.mana(me, card.cost.clone().unwrap().just(0));
        let casts: Vec<Action> = g.legal().actions.into_iter().filter(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell)).collect();
        let named: Vec<ObjectId> = casts.iter().map(|a| match a { Action::CastSpell { sacrifice: Some(s), .. } => *s, _ => panic!("{a:?}") }).collect();
        assert_eq!((named.len(), named.iter().collect::<BTreeSet<_>>()), (bodies.len(), bodies.iter().collect()), "one for each creature of theirs");
        let Some(first) = casts.first() else { return };
        for wrong in [None, Some(cleaver), Some(spell)].into_iter().chain(their.iter().map(|&t| Some(t))) {
            let mut cast = first.clone();
            if let Action::CastSpell { sacrifice, .. } = &mut cast { *sacrifice = wrong; }
            assert!(!g.legal().permits(&cast), "{wrong:?}");
        }
        let one = e.one(&bodies);
        let (token, owner) = { let it = g.state.get_object(one).unwrap(); (it.is_token, it.owner) };
        let mut after: BTreeMap<ObjectId, Zone> = g.state.each_object().map(|o| (o.id, o.zone)).collect();
        g.cast_for(me, spell, instead.as_ref(), Some(&[]), 0, &[one]);
        after.insert(spell, Zone::Stack);
        if token { after.remove(&one); } else { after.insert(one, Zone::Graveyard); }
        assert_eq!(g.state.objects_in_zone(Zone::Graveyard, owner).iter().any(|o| o.id == one), !token, "its owner's graveyard");
        let zones = |g: &Game| g.state.each_object().map(|o| (o.id, o.zone)).collect::<BTreeMap<_, _>>();
        assert_eq!((zones(&g), g.pool(me)), (after.clone(), [0; 6]), "{}", g.log());
        g.resolve_all();
        after.insert(spell, if matches!(how, Given(_)) { Zone::Exile } else { Zone::Graveyard });
        let reap = card.name == "Altar's Reap";
        if reap { for &c in &library[..2] { after.insert(c, Zone::Hand); } }
        assert_eq!((zones(&g), g.pool(me)), (after, [0, 0, 0, if reap { 0 } else { 3 }, 0, 0]), "{}", g.log());
    });
}

/// "Players can only respond once this spell has been cast and all its costs
/// have been paid. No one can try to destroy the creature you sacrificed to
/// prevent you from casting this spell." (CR 601.2, 601.2i, 117.3c)
///
/// The same two cards, the other player with a Lightning Bolt, a Doom Blade
/// and a Swords to Plowshares and all the mana they want: from the cast's
/// beginning until it is paid for nobody but its caster is asked anything.
/// When the other player has priority the creature is in the graveyard, they
/// may aim at every other creature and not at that, and whatever they answer
/// with, the spell resolves.
#[test]
fn every_answer_to_a_spell_that_sacrificed_a_creature_comes_too_late() {
    let its: Vec<Printed> = cards_of("Players can only respond once this spell has been cast and all its costs have been paid. No one can try to destroy")
        .iter().map(|n| printed(n)).collect();
    assert_eq!(its.len(), 2);
    every("each of the two cards that sacrifice a creature, cast by either player from the hand or by flashback given by \
        Snapcaster Mage or Past in Flames, the instant in either's turn, beside one to three creatures of theirs, \
        sacrificing each; the other player answering with nothing, or with a Lightning Bolt, a Doom Blade or a Swords to Plowshares at each creature there is", |e| {
        let card = e.one(&its);
        let how = e.one(&How::of(&card));
        let me = e.one(&[P0, P1]);
        let you = other(me);
        let mine = 1 + e.of(3);
        let mut g = Game::new(Step::PrecombatMain, e.one(&how.turns(&card, me)));
        let bodies: Vec<ObjectId> = ["Grizzly Bears", "Kalonian Tusker", "Fortress Crab"][..mine].iter().map(|n| g.put(n, me)).collect();
        g.put("Goblin Piker", you);
        let answers = ["Lightning Bolt", "Doom Blade", "Swords to Plowshares"].map(|n| g.hand(n, you));
        let library: Vec<ObjectId> = (0..4).map(|_| g.library("Forest", me)).collect();
        let (spell, instead, _) = how.begin(&mut g, me, &card);
        let one = e.one(&bodies);
        g.mana(me, card.cost.clone().unwrap().just(0));
        g.asked.clear();
        g.cast_for(me, spell, instead.as_ref(), Some(&[]), 0, &[one]);
        assert_eq!((g.asked.as_slice(), g.next), (&[me][..], Some(me)), "nobody else is asked anything");
        g.pass();
        assert_eq!((g.holder(), g.zone(spell), g.zone(one), g.pool(me)), (you, Some(Zone::Stack), Some(Zone::Graveyard), [0; 6]));
        g.mana(you, [12; 6]);
        let alive: Vec<ObjectId> = g.state.each_object().filter(|o| o.zone == Zone::Battlefield).map(|o| o.id).collect();
        for with in answers {
            let aims: BTreeSet<ObjectId> = g.legal().actions.iter().filter_map(|a| match a {
                Action::CastSpell { object_id, targets, .. } if *object_id == with => match targets[..] { [Target::Object(t)] => Some(t), _ => None },
                _ => None,
            }).collect();
            assert_eq!(aims, alive.iter().copied().collect(), "every creature there is, none of them black, and not the sacrificed one");
        }
        let answer = e.of(1 + 3 * alive.len());
        if answer > 0 { g.cast(you, answers[(answer - 1) / alive.len()], &[obj(alive[(answer - 1) % alive.len()])]); }
        g.resolve_all();
        if card.name == "Altar's Reap" {
            assert!(library[..2].iter().all(|&c| g.zone(c) == Some(Zone::Hand)), "{}", g.log());
        } else {
            assert_eq!(g.pool(me), [0, 0, 0, 3, 0, 0], "{}", g.log());
        }
        assert_eq!(g.zone(spell), Some(if how == FromTheHand { Zone::Graveyard } else { Zone::Exile }));
    });
}

// ------------------------------------------------- the name of a token

/// A creature token as a card's text describes it: "a 2/2 black Zombie
/// creature token".
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Kind { color: String, types: Vec<String>, size: Option<(i32, i32)> }

impl Kind {
    /// The one a text says to create, if it creates one: the words between
    /// "create" and "creature token", less how many, whether it is tapped,
    /// and its size and colour.
    fn in_text(text: &str) -> Option<Kind> {
        let at = text.find(" creature token")?;
        let words = &text[..at];
        let from = words.to_lowercase().rfind("create ")?;
        let words: Vec<&str> = words[from..].split(' ').skip(1).collect();
        let color = words.iter().find(|w| ["white", "blue", "black", "red", "green"].contains(*w))?;
        Some(Kind {
            color: color.to_string(),
            types: words.iter().filter(|w| w.starts_with(char::is_uppercase) && **w != "X").map(|w| w.to_string()).collect(),
            size: words.iter().find_map(|w| w.split_once('/')).map(|(p, t)| (p.parse().unwrap(), t.parse().unwrap())),
        })
    }
    /// "Its name is the subtypes it was given when it was created plus the
    /// word 'Token.'"
    fn name(&self) -> String { format!("{} Token", self.types.join(" ")) }
    fn put(&self, g: &mut Game, who: PlayerId) -> ObjectId {
        let color = match self.color.as_str() {
            "white" => Color::White, "blue" => Color::Blue, "black" => Color::Black, "red" => Color::Red, _ => Color::Green,
        };
        let (p, t) = self.size.unwrap_or((2, 2));
        g.state.create_token_with_subtypes("", who, p, t, vec![color], vec![CardType::Creature], vec![], self.types.clone(), g.reg)[0]
    }
}

/// Every card of the pool that creates a creature token, each face of it on
/// its own: its name, whether it is the back face, and what it creates;
/// nothing for one that creates a copy.
fn makers() -> Vec<(String, bool, Option<Kind>)> {
    let mut all = vec![];
    let mut names: Vec<&str> = cards().all_names().into_iter().collect();
    names.sort_unstable();
    for name in names {
        let card = &cache()["cards"][name];
        for (back, text) in [(false, &card["oracle_text"]), (true, &card["back_face"]["oracle_text"])] {
            let text = text.as_str().unwrap_or("");
            if let Some(kind) = Kind::in_text(text) {
                all.push((name.to_string(), back, Some(kind)));
            } else if text.contains("reate a token that's a copy") {
                all.push((name.to_string(), back, None));
            }
        }
    }
    all
}

/// Turn a permanent to its back face while the board is set up.
fn turn_over(g: &mut Game, id: ObjectId) {
    let back = cache()["cards"][g.name(id).as_str()]["back_face"]["name"].as_str().unwrap().to_string();
    let it = g.state.get_object_mut(id).unwrap();
    it.is_transformed = true;
    it.name = back;
}

/// Have the card create what it creates, `me` its controller, from the
/// beginning of a game of its own; the tokens it made.
fn make(g: &mut Game, me: PlayerId, name: &str, back: bool, twice: bool) -> Vec<ObjectId> {
    let you = other(me);
    let printed = printed(name);
    let spell = printed.instant() || printed.line.contains("Sorcery") || name == "Geist-Honored Monk";
    let id = if spell { g.hand(name, me) } else { g.put(name, me) };
    if back { turn_over(g, id); }
    if twice { g.put("Parallel Lives", me); }
    let bears = g.put("Grizzly Bears", me);
    let blade = g.hand("Doom Blade", me);
    for _ in 0..2 { g.graveyard("Coral Merfolk", me); }
    let corpses = [g.put("Walking Corpse", me), g.put("Walking Corpse", me)];
    let bell = g.put("Ghoulcaller's Bell", me);
    for _ in 0..4 { g.library("Forest", me); g.library("Coral Merfolk", you); }
    let copied = g.graveyard("Fortress Crab", me);
    g.prefer = vec![bears];
    let upkeep = name == "Endless Ranks of the Dead";
    if upkeep {
        g.state.active_player = you;
        g.state.priority_player = Some(you);
        g.state.step = Step::EndStep;
    }
    g.start();
    let before: BTreeSet<ObjectId> = g.tokens().into_iter().collect();
    match name {
        "Bloodline Keeper" => g.activate(me, id, 0, &[]),
        "Garruk Relentless" => g.activate(me, id, if back { 10 } else { 1 }, &[]),
        "Stitcher's Apprentice" => g.activate(me, id, 0, &[]),
        "Moorland Haunt" => { g.activate(me, id, 1, &[]); g.answer_all(); }
        "Cellar Door" => g.activate(me, id, 0, &[Target::Player(you)]),
        "Back from the Brink" => g.activate(me, id, copied.0 as usize, &[]),
        "Doomed Traveler" | "Mausoleum Guard" => { g.cast(me, blade, &[obj(id)]); g.resolve_top(); }
        "Gutter Grime" => { g.cast(me, blade, &[obj(bears)]); g.resolve_top(); }
        "Skirsdag High Priest" => {
            g.cast(me, blade, &[obj(bears)]);
            g.resolve_top();
            g.prefer = corpses.to_vec();
            g.activate(me, id, 0, &[]);
            g.answer_all();
        }
        "Undead Alchemist" => { g.activate(me, bell, 0, &[]); g.resolve_top(); }
        "Endless Ranks of the Dead" => g.next_turn(),
        "Geist of Saint Traft" | "Kessig Cagebreakers" => g.attack(&[id]),
        "Mayor of Avabruck" => g.advance_to(Step::EndStep),
        "Cackling Counterpart" => g.cast(me, id, &[obj(bears)]),
        "Geist-Honored Monk" => { g.cast(me, id, &[]); g.resolve_top(); }
        _ => g.cast(me, id, &[]),
    }
    assert!(!g.state.stack.is_empty(), "{name}: nothing is on the stack\n{}", g.log());
    g.resolve_top();
    // The Homunculus may be made and sacrificed: the Bears are.
    g.tokens().into_iter().filter(|t| !before.contains(t)).collect()
}

/// "Unless a token is a copy of another permanent or was explicitly given a
/// name by the effect that created it, its name is the subtypes it was given
/// when it was created plus the word 'Token.' For example, if an effect
/// creates a 1/1 Soldier creature token, that token is named 'Soldier
/// Token.'" (CR 111.4)
///
/// Every card of the pool that creates a creature token, by each of its
/// faces that does, played by either player, one that copies among them, and
/// twice as many beside a Parallel Lives: both players see each token by the
/// subtypes its creator's text gives it and "Token", or by the name of what
/// it copies. No card of the pool gives a token a name. And each is a
/// permanent that is no card, its creator's to own and to control
/// (CR 111.1, 111.2), untapped unless that text says tapped (110.5b).
#[test]
fn every_token_is_named_its_subtypes_and_token() {
    assert_eq!(cards_of("Unless a token is a copy of another permanent"), ["Evil Twin", "Sever the Bloodline"]);
    let all = makers();
    assert_eq!(all.len(), 23, "{all:#?}");
    assert!(all.iter().all(|(name, back, _)| {
        let card = &cache()["cards"][name.as_str()];
        !(if *back { &card["back_face"] } else { card })["oracle_text"].as_str().unwrap().contains("token named")
    }));
    every("each face of a card that creates a creature token or a copy, played by either player, beside a Parallel Lives or not", |e| {
        let (name, back, kind) = e.one(&all);
        let me = e.one(&[P0, P1]);
        let twice = e.yes();
        let mut g = Game::new(Step::PrecombatMain, me);
        let made = make(&mut g, me, &name, back, twice);
        let card = &cache()["cards"][name.as_str()];
        let text = (if back { &card["back_face"] } else { card })["oracle_text"].as_str().unwrap();
        // "Create thirteen tapped 2/2 black Zombie creature tokens", or one "that's tapped and attacking".
        let tapped = text.contains(" tapped ");
        let called = match (&kind, name.as_str()) {
            (Some(kind), _) => kind.name(),
            (None, "Cackling Counterpart") => "Grizzly Bears".into(),
            (None, _) => "Fortress Crab".into(),
        };
        assert!(made.len() >= if twice { 2 } else { 1 } && (!twice || made.len() % 2 == 0), "{name}: {}\n{}", made.len(), g.log());
        for t in made {
            assert_eq!(g.name(t), called, "{name}");
            assert_eq!(g.state.get_object(t).unwrap().name, called);
            // CR 111.1, 111.2: a permanent that is no card, owned by the
            // player who creates it and under their control.
            let token = g.state.get_object(t).unwrap();
            assert_eq!((token.is_token, token.zone, token.owner, token.controller), (true, Zone::Battlefield, me, me), "{name}");
            // CR 110.5b: untapped, "unless a spell or ability says otherwise".
            assert_eq!(token.tapped, tapped, "{name}: {text}");
            if let Some(kind) = &kind { assert_eq!(g.state.subtypes_of(t, g.reg), kind.types); }
            for who in [P0, P1] {
                let seen = GameView::for_player(&g.state, who, g.reg);
                assert_eq!(seen.battlefield.iter().find(|p| p.object_id == t).unwrap().name, called);
            }
        }
    });
}

/// "Once a token is on the battlefield, changing its name doesn't change its
/// subtype(s), and vice versa." (CR 111.4) The one effect of the pool that
/// changes a token's subtypes alone is Olivia Voldaren's, "That creature
/// becomes a Vampire in addition to its other types"; none changes its name
/// alone. Of the tokens each creator of the pool makes beside a Parallel
/// Lives she makes one a Vampire. It has the subtypes it was created with
/// and that one, and the name it was created with: Sever the Bloodline
/// exiles it with the others, aimed at it or at another, and leaves the
/// other player's tokens of the other names, a Vampire Token among them.
#[test]
fn every_token_made_a_vampire_keeps_the_name_it_was_created_with() {
    let all: Vec<(String, bool, Kind)> = makers().into_iter().filter_map(|(n, back, kind)| kind.map(|k| (n, back, k))).collect();
    let mut kinds: BTreeMap<String, Kind> = BTreeMap::new();
    for (.., kind) in &all { kinds.insert(kind.name(), kind.clone()); }
    assert!(kinds.len() == 9 && kinds.contains_key("Vampire Token"), "{:?}", kinds.keys());
    every("each face of a card that creates a creature token, of either player with a Parallel Lives, one of the tokens made a Vampire \
        by an Olivia Voldaren, beside a token of each of the nine names under the other player; and Sever the Bloodline cast at \
        that one or another of them, but for the Angel, exiled by then", |e| {
        let (name, back, kind) = e.one(&all);
        let me = e.one(&[P0, P1]);
        let mut g = Game::new(Step::PrecombatMain, me);
        let theirs: Vec<(&String, ObjectId)> = kinds.iter().map(|(n, k)| (n, k.put(&mut g, other(me)))).collect();
        let olivia = g.put("Olivia Voldaren", me);
        // One that is a 1/1 lives through her damage.
        g.put("Glorious Anthem", me);
        // The Cagebreakers' Wolves would end the game.
        g.state.get_player_mut(other(me)).life = 100;
        let made = make(&mut g, me, &name, back, true);
        g.activate(me, olivia, 0, &[obj(made[0])]);
        g.resolve_top();
        let mut types = kind.types.clone();
        if !types.iter().any(|t| t == "Vampire") { types.push("Vampire".into()); }
        types.sort();
        let of = |t: ObjectId| { let mut now = g.state.subtypes_of(t, g.reg); now.sort(); now };
        assert_eq!(of(made[0]), types, "{name}: a Vampire too\n{}", g.log());
        assert_eq!(of(made[1]), kind.types, "{name}: the other is not");
        for who in [P0, P1] {
            let seen = GameView::for_player(&g.state, who, g.reg);
            for &t in &made { assert_eq!(seen.battlefield.iter().find(|p| p.object_id == t).unwrap().name, kind.name(), "{name}"); }
        }
        if name == "Geist of Saint Traft" { return; }

        let aim = made[e.of(2)];
        while g.state.active_player != me || ![Step::PrecombatMain, Step::PostcombatMain].contains(&g.state.step) || !g.state.stack.is_empty() {
            match &g.state.awaiting_action {
                Some(AwaitingAction::DeclareAttackers) => g.attack(&[]),
                Some(AwaitingAction::DeclareBlockers { .. }) => g.block(&[]),
                Some(AwaitingAction::ResolutionChoice { .. }) => g.answer_all(),
                _ => g.pass(),
            }
        }
        let sever = g.hand("Sever the Bloodline", me);
        g.cast(me, sever, &[obj(aim)]);
        g.resolve_top();
        for &t in &made { assert_ne!(g.zone(t), Some(Zone::Battlefield), "{name}: each has the name still\n{}", g.log()); }
        for (n, t) in &theirs {
            assert_eq!(g.zone(*t) == Some(Zone::Battlefield), **n != kind.name(), "{n}, of {name}\n{}", g.log());
        }
        assert_eq!(g.zone(olivia), Some(Zone::Battlefield), "a Vampire of another name");
    });
}

/// Each kind of creature token the pool creates, and each player's own of
/// it on the battlefield, with a Grizzly Bears and a token copy of it
/// besides: each with the name the ruling gives it, worked out here.
fn one_of_each(g: &mut Game, me: PlayerId) -> Vec<(ObjectId, String)> {
    let kinds: BTreeSet<Kind> = makers().into_iter().filter_map(|(_, _, kind)| kind).collect();
    assert_eq!(kinds.len(), 10, "{kinds:#?}");
    let mut all = vec![];
    for p in [me, other(me)] {
        for kind in &kinds { all.push((kind.put(g, p), kind.name())); }
        let bears = g.put("Grizzly Bears", p);
        all.push((bears, "Grizzly Bears".into()));
        all.push((g.state.create_token_copy(bears, p, g.reg), "Grizzly Bears".into()));
    }
    for t in g.tokens() { g.state.get_object_mut(t).unwrap().summoning_sick = false; }
    all
}

/// "Unless a token is a copy of another permanent": a token that is a copy
/// of a token, or of a copy, has the name of what it copies, which may be
/// "Zombie Token". A Cackling Counterpart, from the hand and by flashback,
/// of each creature `me` controls, one of each kind of token among them, a
/// Grizzly Bears and a token copy of it.
#[test]
fn every_token_that_copies_another_has_the_name_of_what_it_copies() {
    let card = printed("Cackling Counterpart");
    every("a Cackling Counterpart cast by either player from the hand or by flashback, at each of one of every kind of \
        creature token the pool creates, a Grizzly Bears and a token copy of it, of theirs", |e| {
        let me = e.one(&[P0, P1]);
        let back = e.yes();
        let mut g = Game::new(Step::PrecombatMain, me);
        let all: Vec<(ObjectId, String)> = one_of_each(&mut g, me).into_iter()
            .filter(|&(id, _)| g.state.get_object(id).unwrap().controller == me).collect();
        let spell = if back { g.graveyard(&card.name, me) } else { g.hand(&card.name, me) };
        g.start();
        let there: BTreeSet<ObjectId> = g.tokens().into_iter().collect();
        let (of, name) = e.one(&all);
        let cost = if back { card.flashback.clone() } else { None };
        g.mana(me, cost.as_ref().or(card.cost.as_ref()).unwrap().just(0));
        g.cast_for(me, spell, cost.as_ref(), Some(&[obj(of)]), 0, &[]);
        g.resolve_all();
        let made: Vec<ObjectId> = g.tokens().into_iter().filter(|t| !there.contains(t)).collect();
        assert_eq!(made.len(), 1, "{}", g.log());
        assert_eq!((g.name(made[0]), g.state.subtypes_of(made[0], g.reg)), (name.clone(), g.state.subtypes_of(of, g.reg)), "a copy of {name}");
        for who in [P0, P1] {
            let seen = GameView::for_player(&g.state, who, g.reg);
            assert_eq!(seen.battlefield.iter().find(|p| p.object_id == made[0]).unwrap().name, name);
        }
    });
}

/// The same ruling of Sever the Bloodline, "Exile target creature and all
/// other creatures with the same name as that creature": beside one of each
/// kind of creature token the pool creates, of each player's, two of the
/// kinds Wolves, one of them 2/2 and green and one 1/1 and black, and a
/// Grizzly Bears and a token copy of it, aimed at each of them, from the
/// hand and by flashback, by either player: just those with its name go.
#[test]
fn every_token_severed_takes_those_of_its_subtypes_with_it() {
    let card = printed("Sever the Bloodline");
    every("a Sever the Bloodline cast by either player from the hand or by flashback, at each of one of every kind of \
        creature token the pool creates, a Grizzly Bears and a token copy of it, for each player", |e| {
        let me = e.one(&[P0, P1]);
        let back = e.yes();
        let mut g = Game::new(Step::PrecombatMain, me);
        let all = one_of_each(&mut g, me);
        let sever = if back { g.graveyard(&card.name, me) } else { g.hand(&card.name, me) };
        g.start();
        for (id, its) in &all { assert_eq!(g.name(*id), *its); }
        let (at, name) = e.one(&all);
        if back {
            let cost = card.flashback.clone().unwrap();
            g.mana(me, cost.just(0));
            g.cast_for(me, sever, Some(&cost), Some(&[obj(at)]), 0, &[]);
        } else {
            g.cast(me, sever, &[obj(at)]);
        }
        g.resolve_all();
        for (id, its) in &all {
            assert_eq!(g.zone(*id) == Some(Zone::Battlefield), *its != name, "{its} beside a severed {name}\n{}", g.log());
        }
        assert!(all.iter().filter(|(_, its)| *its == name).count() >= 2);
    });
}

/// The same ruling of Evil Twin, which has "{U}{B}, {T}: Destroy target
/// creature with the same name as this creature": as a copy of each of those
/// tokens and creatures it has the name of what it copied, and its ability
/// may be aimed at just the creatures with that name, itself among them; and
/// destroys the one chosen. (A Traitorous Blood gives it haste.)
#[test]
fn every_token_copied_by_an_evil_twin_has_its_subtypes_for_a_name() {
    every("an Evil Twin of either player as a copy of each of one of every kind of creature token the pool creates, a \
        Grizzly Bears and a token copy of it, for each player, its ability aimed at each creature it may be", |e| {
        let me = e.one(&[P0, P1]);
        let mut g = Game::new(Step::PrecombatMain, me);
        let mut all = one_of_each(&mut g, me);
        let twin = g.hand("Evil Twin", me);
        let blood = g.hand("Traitorous Blood", me);
        g.start();
        let (of, name) = e.one(&all);
        g.prefer = vec![of];
        g.cast(me, twin, &[]);
        g.resolve_top();
        assert_eq!((g.zone(twin), g.name(twin)), (Some(Zone::Battlefield), name.clone()), "{}", g.log());
        g.cast(me, blood, &[obj(twin)]);
        g.resolve_top();
        g.mana(me, [0, 1, 1, 0, 0, 0]);
        let aims: BTreeSet<ObjectId> = g.legal().actions.iter().filter_map(|a| match a {
            Action::ActivateAbility { object_id, targets, .. } if *object_id == twin => match targets[..] { [Target::Object(t)] => Some(t), _ => None },
            _ => None,
        }).collect();
        all.push((twin, name.clone()));
        let same: BTreeSet<ObjectId> = all.iter().filter(|(_, its)| *its == name).map(|(id, _)| *id).collect();
        assert_eq!(aims, same, "a Twin named {name}\n{}", g.log());
        let at = e.one(&aims.into_iter().collect::<Vec<_>>());
        g.activate(me, twin, 0, &[obj(at)]);
        g.resolve_all();
        for (id, its) in &all {
            assert_eq!(g.zone(*id) == Some(Zone::Battlefield), *id != at, "{its}\n{}", g.log());
        }
    });
}

// ------------------------------------------------- Unruly Mob dies with others

/// What kills several creatures at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Together {
    /// They attack, or block, creatures that deal each of them enough.
    Attacking, Blocking,
    /// A spell of either player's deals damage to each creature, or has all
    /// but one of each player's destroyed.
    Dealt(&'static str), Destroyed,
}
use Together::*;

/// "If Unruly Mob and another creature you control die simultaneously
/// (perhaps because they were both attacking or blocking), Unruly Mob won't
/// be on the battlefield as its triggered ability resolves. It can't be
/// saved by the +1/+1 counter that would have been put on it." (CR 603.10a,
/// 704.3)
///
/// An Unruly Mob with none or one counter on it already and each set of
/// other creatures its controller controls, a card of theirs, a token and a
/// card the other player owns, dying at once in an attack, in a
/// block, to a Rolling Temblor or a Blasphemous Act of either player's, or
/// to a Divine Reckoning that spares another: the Mob's ability triggers for
/// each other creature that died, and is on the stack with the Mob in the
/// graveyard; as each resolves the Mob stays there, with no counter. A
/// creature of the other player's dying with them adds nothing.
#[test]
fn every_unruly_mob_that_dies_with_others_is_past_saving() {
    assert_eq!(cards_of("If Unruly Mob and another creature you control die simultaneously"), ["Unruly Mob"]);
    every("an Unruly Mob of either player's with no or one +1/+1 counter and each set of a creature card of theirs, a token \
        and a creature the other player owns, but the empty one, dying at once attacking, blocking, or to a Rolling \
        Temblor, a Blasphemous Act or a Divine Reckoning of either player's", |e| {
        let me = e.one(&[P0, P1]);
        let you = other(me);
        let counters = e.of(2) as u32;
        let with = 1 + e.of(7);
        let with: Vec<Whose> = (0..3).filter(|i| with >> i & 1 == 1).map(|i| Whose::ALL[i]).collect();
        let others = with.len();
        let how = e.one(&[Attacking, Blocking, Dealt("Rolling Temblor"), Dealt("Blasphemous Act"), Destroyed]);
        let active = match how { Attacking => me, Blocking => you, _ => e.one(&[P0, P1]) };
        let mut g = Game::new(Step::PrecombatMain, active);
        let mob = g.put("Unruly Mob", me);
        if counters > 0 { g.state.add_counters(mob, CounterType::PlusOnePlusOne, counters); }
        let mut dying: Vec<ObjectId> = with.iter().map(|w| w.put(&mut g, "Grizzly Bears", me)).collect();
        dying.push(mob);
        let foes: Vec<ObjectId> = dying.iter().map(|_| g.put("Kalonian Tusker", you)).collect();
        let theirs = g.put("Coral Merfolk", you);
        let spared = if how == Destroyed { Some((g.put("Kindercatch", me), g.put("Kindercatch", you))) } else { None };
        let spell = match how { Dealt(name) => Some(g.hand(name, active)), Destroyed => Some(g.hand("Divine Reckoning", active)), _ => None };
        g.start();
        match how {
            Attacking => {
                g.attack(&dying);
                g.block(&foes.iter().copied().zip(dying.iter().copied()).collect::<Vec<_>>());
            }
            Blocking => {
                g.attack(&foes);
                g.block(&dying.iter().copied().zip(foes.iter().copied()).collect::<Vec<_>>());
            }
            _ => {
                if let Some((a, b)) = spared { g.prefer = vec![a, b]; }
                g.cast(active, spell.unwrap(), &[]);
            }
        }
        // On until they are dead: nothing else is on the stack.
        while g.zone(mob) == Some(Zone::Battlefield) {
            if g.asking() { g.answer_all(); } else { g.pass(); }
        }
        // A token is no more: it ceases to exist where a card stays.
        let gone = |g: &Game| for (&d, w) in dying.iter().zip(with.iter().chain([&Whose::Own])) {
            assert_eq!(g.zone(d), if *w == Whose::Token { None } else { Some(Zone::Graveyard) }, "{w:?} died too\n{}", g.log());
        };
        gone(&g);
        while g.asking() { g.answer_all(); }
        assert_eq!(g.state.stack.len(), others, "one for each other creature\n{}", g.log());
        if matches!(how, Dealt(_) | Destroyed) { assert_eq!(g.zone(theirs), Some(Zone::Graveyard)); }
        for left in (0..others).rev() {
            assert_eq!(g.zone(mob), Some(Zone::Graveyard), "the Mob is not there to be saved");
            g.resolve_top();
            assert_eq!(g.state.stack.len(), left);
            assert_eq!((g.zone(mob), g.state.get_counter_count(mob, CounterType::PlusOnePlusOne)), (Some(Zone::Graveyard), 0), "{}", g.log());
        }
        gone(&g);
    });
}

/// What the ruling is an exception to: the other creatures die first, one
/// after another, to a Doom Blade each, and the Mob, on the battlefield as
/// each ability resolves, has a +1/+1 counter for each, and lives through
/// the Rolling Temblor that would have killed it with them, or not.
#[test]
fn every_creature_that_dies_before_an_unruly_mob_counts_for_it() {
    every("an Unruly Mob of either player's and one to three other creatures of theirs, dying one after another in a turn \
        of either player's, a Rolling Temblor afterwards", |e| {
        let me = e.one(&[P0, P1]);
        let active = e.one(&[P0, P1]);
        let others = 1 + e.of(3);
        let mut g = Game::new(Step::PrecombatMain, active);
        let mob = g.put("Unruly Mob", me);
        let bears: Vec<ObjectId> = (0..others).map(|_| g.put("Grizzly Bears", me)).collect();
        let theirs = g.put("Grizzly Bears", other(me));
        let blades: Vec<ObjectId> = (0..=others).map(|_| g.hand("Doom Blade", active)).collect();
        let temblor = g.hand("Rolling Temblor", active);
        g.start();
        g.cast(active, blades[others], &[obj(theirs)]);
        g.resolve_all();
        assert_eq!(g.size(mob), (1, 1), "a creature another player controlled counts for nothing");
        for (n, (&bear, &blade)) in bears.iter().zip(&blades).enumerate() {
            g.cast(active, blade, &[obj(bear)]);
            g.resolve_top();
            assert_eq!((g.state.stack.len(), g.size(mob)), (1, (1 + n as i32, 1 + n as i32)));
            g.resolve_top();
            assert_eq!((g.state.stack.len(), g.size(mob)), (0, (2 + n as i32, 2 + n as i32)), "{}", g.log());
        }
        g.cast(active, temblor, &[]);
        g.resolve_all();
        assert_eq!(g.zone(mob), Some(if others >= 2 { Zone::Battlefield } else { Zone::Graveyard }), "{}", g.log());
    });
}

// ------------------------------------------------------- double-faced cards

// "For more information on double-faced cards, see the Shadows over Innistrad
// mechanics article." The ruling itself asks for nothing; what it points to
// does. Read on December 24, 2026, the article says, of the cards themselves
// rather than of sleeves and checklist cards: each face has its own name,
// types, abilities, power and toughness, and its own colours, which the rules
// say are those of its colour indicator; only the face that is up counts on
// the battlefield, and only the front face anywhere else; the card is cast
// by its front face for its mana cost and enters with that face up; one that
// transforms never leaves the battlefield, so what is attached to it, its
// counters, what applies to it, whether it is tapped, attacks or blocks and
// how long it has been there are as they were; some transform back and most
// do not; and an ability of its own transforms it only if it has not
// transformed since that ability was put onto the stack. The seven tests
// below hold the engine to each of these, of each of the thirteen cards.
//
// It says two things more that are true and that nothing here can ask. The
// mana value of a back face is that of its front face's mana cost, and a
// copy of the back face has none (CR 202.3b): the two cards of the pool that
// read a mana value, Mindshrieker and Heretic's Punishment, read that of
// cards just milled, whose front face alone counts, and
// `every_card_milled_counts_for_its_mana_cost_and_not_for_what_it_would_cost`
// mills each of these. And a card that is not double-faced stays where it is
// when it is told to enter transformed: no card of the pool tells one to.

/// One face of a card, as printed. Its colours are those of its mana cost,
/// or of its colour indicator where it has no mana cost (CR 202.2, 204.2);
/// its keywords those its text begins a line with.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Face {
    name: String, types: BTreeSet<String>, colors: BTreeSet<Color>, keywords: BTreeSet<&'static str>, size: (i32, i32), text: String,
}

/// A double-faced card: its mana cost and its faces.
#[derive(Clone, Debug)]
struct TwoFaces { cost: Cost, front: Face, back: Face }

fn faces(name: &str) -> TwoFaces {
    let card = &cache()["cards"][name];
    let face = |of: &serde_json::Value| {
        let word = |key: &str| of[key].as_str().unwrap().to_string();
        let colors: String = match &of["color_indicator"] {
            serde_json::Value::Array(all) => all.iter().map(|c| c.as_str().unwrap()).collect(),
            _ => word("mana_cost"),
        };
        Face {
            name: word("name"),
            types: word("type_line").split_once("Creature — ").unwrap().1.split(' ').map(String::from).collect(),
            colors: "WUBRG".chars().zip([Color::White, Color::Blue, Color::Black, Color::Red, Color::Green])
                .filter(|&(c, _)| colors.contains(c)).map(|(_, color)| color).collect(),
            keywords: Keyword::ALL.iter().map(Keyword::label)
                .filter(|k| word("oracle_text").to_lowercase().lines().any(|l| l == *k || l.starts_with(&format!("{k} (")))).collect(),
            size: (word("power").parse().unwrap(), word("toughness").parse().unwrap()),
            text: word("oracle_text"),
        }
    };
    TwoFaces { cost: printed(name).cost.unwrap(), front: face(card), back: face(&card["back_face"]) }
}

/// The thirteen cards the ruling is of.
fn double_faced() -> Vec<TwoFaces> {
    let its: Vec<TwoFaces> = cards_of("For more information on double-faced cards, see the Shadows over Innistrad mechanics article")
        .iter().map(|n| faces(n)).collect();
    assert_eq!(its.len(), 13);
    its
}

impl TwoFaces {
    fn human(&self) -> bool { self.front.types.contains("Human") }
    /// Whether its front face says it transforms when a turn has passed
    /// without a spell, and its back face when a player has cast two.
    fn werewolf(&self) -> bool { self.front.text.contains("if no spells were cast last turn, transform") }
}

/// Everything `id` is by the face that is up: its name, its creature types,
/// its colours, its keywords and its size.
type Shown = (String, BTreeSet<String>, BTreeSet<Color>, BTreeSet<&'static str>, Option<(i32, i32)>);

fn as_it_is(g: &Game, id: ObjectId) -> Shown {
    let there = g.zone(id) == Some(Zone::Battlefield);
    let keywords = if there { g.state.keywords_among(id, &Keyword::ALL, g.reg) } else { g.state.printed_keywords_of(id, g.reg) };
    (g.name(id), g.state.subtypes_of(id, g.reg).into_iter().collect(), g.state.colors_of(id, g.reg).into_iter().collect(),
        keywords.iter().map(Keyword::label).collect(), there.then(|| g.size(id)))
}

impl Face {
    /// What a permanent or a card showing it is, nothing else applying to it.
    fn shown(&self, there: bool) -> Shown {
        (self.name.clone(), self.types.clone(), self.colors.clone(), self.keywords.clone(), there.then_some(self.size))
    }
}

/// How a double-faced permanent comes to transform here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turns {
    /// By its own ability, triggered at the beginning of an upkeep, or
    /// activated.
    Itself,
    /// By its controller's Moonmist: "Transform all Humans."
    Moonmist,
}

/// A game in which `id`, a permanent of `me`'s, is about to transform: with
/// `back` its back face is up and it will show its front face. As `ready`
/// returns, its own ability is on the stack, or Moonmist in its
/// controller's hand and castable; the active player has priority.
struct Turning { id: ObjectId, moonmist: ObjectId, how: Turns }

impl Turning {
    /// `more` puts what else there is on the board, before the game begins.
    fn ready(g: &mut Game, card: &TwoFaces, back: bool, me: PlayerId, how: Turns, own_turn: bool, more: impl FnOnce(&mut Game, ObjectId)) -> Turning {
        let active = if own_turn { me } else { other(me) };
        let id = g.put(&card.front.name, me);
        if back { turn_over(g, id); }
        let moonmist = g.hand("Moonmist", me);
        // Vampires enough for a Bloodline Keeper, and four hatchling counters
        // for a Test Subject.
        if card.front.name == "Bloodline Keeper" { for _ in 0..4 { g.put("Vampire Interloper", me); } }
        if card.front.name == "Ludevic's Test Subject" && !back { g.state.add_counters(id, CounterType::Hatchling, 4); }
        for p in [P0, P1] { for _ in 0..4 { g.library("Forest", p); } }
        let bolts = [0, 1].map(|_| g.hand("Lightning Bolt", other(active)));
        more(g, id);
        let in_the_upkeep = how == Turns::Itself && !matches!(card.front.name.as_str(), "Bloodline Keeper" | "Ludevic's Test Subject");
        g.state.active_player = active;
        g.state.step = Step::PrecombatMain;
        if in_the_upkeep {
            // It triggers as the turn begins: from the end of the last one,
            // in which no spell was cast, or two.
            g.state.active_player = other(active);
            g.state.step = Step::EndStep;
        }
        g.state.priority_player = Some(g.state.active_player);
        g.start();
        if in_the_upkeep {
            if back && card.werewolf() {
                for bolt in bolts { g.cast(other(active), bolt, &[Target::Player(active)]); }
                g.resolve_all();
            }
            g.next_turn();
            assert_eq!((g.state.active_player, g.state.step, g.state.stack.len()), (active, Step::Upkeep, 1), "{}", g.log());
        } else if how == Turns::Itself {
            g.activate(me, id, usize::from(card.front.name == "Bloodline Keeper"), &[]);
        }
        Turning { id, moonmist, how }
    }
    /// It transforms: its ability resolves, paid for and wanted where that is
    /// asked, or Moonmist does.
    fn turn(&self, g: &mut Game) {
        let me = g.state.get_object(self.id).unwrap().controller;
        if self.how == Turns::Moonmist {
            g.cast(me, self.moonmist, &[]);
        } else {
            g.mana(me, [0, 0, 2, 0, 0, 2]);
        }
        g.resolve_top();
        g.mana(me, [0; 6]);
    }
}

/// Each double-faced card by each of its faces and each way it may be turned
/// from it, on its controller's turn and, where it can happen there, the
/// other player's.
fn turns(all: &[TwoFaces]) -> Vec<(TwoFaces, bool, Turns, bool)> {
    let mut each = vec![];
    for card in all {
        let own = card.front.name.as_str();
        let any_turn = card.werewolf() || matches!(own, "Bloodline Keeper" | "Ludevic's Test Subject");
        for own_turn in [true, false] {
            if own_turn || any_turn { each.push((card.clone(), false, Turns::Itself, own_turn)); }
            if card.human() { each.push((card.clone(), false, Turns::Moonmist, own_turn)); }
            // Ten go back, the werewolves and the Stalking Vampire.
            if card.werewolf() || own == "Screeching Bat" && own_turn { each.push((card.clone(), true, Turns::Itself, own_turn)); }
        }
    }
    each
}

/// "Only the front face counts anywhere but on the battlefield": each of the
/// cards, on the battlefield with either face up, returned to its owner's
/// hand, exiled, put on top of its library, or killed, is there its front
/// face to both players who may see it; it is cast from the hand alone, for
/// the mana cost its front face prints and nothing else, one mana short of
/// that not at all; on the stack it is its front face with that mana cost,
/// and it enters with its front face up, as it does returned from the
/// graveyard by Unburial Rites.
#[test]
fn every_double_faced_card_is_its_front_face_off_the_battlefield() {
    let all = double_faced();
    every("each of the thirteen double-faced cards with either face up, returned to the hand, exiled, put on top of the \
        library or killed, by either player, its owner either", |e| {
        let card = e.one(&all);
        let up = e.yes();
        let me = e.one(&[P0, P1]);
        let by = e.one(&[P0, P1]);
        let (with, to) = e.one(&[("Silent Departure", Zone::Hand), ("Swords to Plowshares", Zone::Exile),
            ("Grasp of Phantoms", Zone::Library), ("Blasphemous Act", Zone::Graveyard)]);
        let mut g = Game::new(Step::PrecombatMain, by);
        let id = g.put(&card.front.name, me);
        if up { turn_over(&mut g, id); }
        let shown = if up { &card.back } else { &card.front };
        for p in [P0, P1] { for _ in 0..4 { g.library("Forest", p); } }
        let spell = g.hand(with, by);
        let rites = g.hand("Unburial Rites", me);
        g.start();
        assert_eq!(as_it_is(&g, id), shown.shown(true));
        g.mana(by, [12; 6]);
        g.cast_for(by, spell, None, Some(&if to == Zone::Graveyard { vec![] } else { vec![obj(id)] }), 0, &[]);
        g.resolve_all();
        g.mana(by, [0; 6]);
        assert_eq!(g.zone(id), Some(to), "{}", g.log());
        assert_eq!(as_it_is(&g, id), card.front.shown(false));
        let it = g.state.get_object(id).unwrap();
        assert_eq!((it.is_transformed, it.power, it.toughness), (false, Some(card.front.size.0), Some(card.front.size.1)));
        for who in [P0, P1] {
            let seen = GameView::for_player(&g.state, who, g.reg);
            let there = match to {
                Zone::Hand => seen.your_hand.iter().find(|c| c.object_id == id),
                Zone::Exile => seen.exile.iter().find(|c| c.object_id == id),
                Zone::Graveyard => seen.graveyards.iter().flat_map(|(_, cards)| cards).find(|c| c.object_id == id),
                _ => None,
            };
            assert_eq!(there.is_some(), matches!(to, Zone::Exile | Zone::Graveyard) || to == Zone::Hand && who == me);
            if let Some(c) = there {
                assert_eq!((c.name.as_str(), c.cost.as_ref().map(Cost::of), c.power, c.toughness),
                    (card.front.name.as_str(), Some(card.cost.clone()), Some(card.front.size.0), Some(card.front.size.1)));
            }
        }

        // In its owner's main phase.
        while g.state.active_player != me { g.next_turn(); }
        g.advance_to(Step::PrecombatMain);
        let ways = g.ways_with_plenty(me, id);
        // On top of its owner's library it may have been drawn.
        let in_hand = g.zone(id) == Some(Zone::Hand);
        assert_eq!(in_hand, to == Zone::Hand || to == Zone::Library && by != me);
        assert_eq!(ways, if in_hand { BTreeSet::from([None]) } else { BTreeSet::new() });
        if in_hand {
            let mut mana = card.cost.just(0);
            mana[if card.cost.any > 0 { 5 } else { 3 }] -= 1;
            g.mana(me, mana);
            assert!(g.ways(id).is_empty(), "one mana short");
            g.mana(me, card.cost.just(0));
            g.cast_for(me, id, None, Some(&[]), 0, &[]);
            assert_eq!(g.pool(me), [0; 6]);
            let seen = GameView::for_player(&g.state, other(me), g.reg);
            assert_eq!((seen.stack[0].name.as_str(), seen.stack[0].cost.as_ref().map(Cost::of)), (card.front.name.as_str(), Some(card.cost.clone())));
            g.resolve_top();
        } else if to == Zone::Graveyard {
            g.cast(me, rites, &[obj(id)]);
            g.resolve_top();
        } else {
            return;
        }
        assert_eq!(g.zone(id), Some(Zone::Battlefield), "{}", g.log());
        assert_eq!(as_it_is(&g, id), card.front.shown(true));
    });
}

/// What may be on a permanent as it transforms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum On { Counter, Aura, Equipment, UntilEndOfTurn, Damage, Tapped }
use On::*;

/// "A permanent that transforms doesn't become a new object. Any effects
/// that applied to that permanent will continue to apply to it." (CR
/// 701.27c)
///
/// Each of the cards turned each way it can be, from its front face and,
/// the ten that do, back again, in a turn of either player's, with a +1/+1
/// counter, a Holy Strength, a Butcher's Cleaver, a Giant Growth, damage and
/// a Holy Strength, tapped, with none of these and with them all: it is its
/// other face, with all of that still there and counted; the whole of the
/// rest of the game is as it was, a Human without another face among it, but
/// for the Moonmist, and what a Lord of Lineage gives other Vampires.
#[test]
fn every_double_faced_card_keeps_all_that_is_on_it_as_it_transforms() {
    let each = turns(&double_faced());
    assert_eq!(each.len(), 63);
    let with = [vec![], vec![Counter], vec![Aura], vec![Equipment], vec![UntilEndOfTurn], vec![Aura, Damage], vec![Tapped],
        vec![Counter, Aura, Equipment, UntilEndOfTurn, Damage, Tapped]];
    every("each of the thirteen double-faced cards turned from either face each way the pool has, in either player's turn \
        where it can be, with a counter, an Aura, an Equipment, an effect until end of turn, damage, tapped, with none \
        of these and with all, its controller either player", |e| {
        let (card, back, how, own_turn) = e.one(&each);
        let me = e.one(&[P0, P1]);
        let on = e.one(&with);
        let (was, is) = if back { (&card.back, &card.front) } else { (&card.front, &card.back) };
        let mut g = Game::new(Step::PrecombatMain, me);
        let mut hand = vec![];
        let t = Turning::ready(&mut g, &card, back, me, how, own_turn, |g, id| {
            if on.contains(&Counter) { g.state.add_counters(id, CounterType::PlusOnePlusOne, 1); }
            for (there, name) in [(Aura, "Holy Strength"), (Equipment, "Butcher's Cleaver")] {
                if on.contains(&there) {
                    let it = g.put(name, me);
                    g.state.get_object_mut(it).unwrap().attached_to = Some(id);
                }
            }
            for name in ["Giant Growth", "Geistflame", "Feeling of Dread"] { hand.push(g.hand(name, me)); }
            g.put("Unruly Mob", me);
            g.put("Grizzly Bears", other(me));
        });
        for (there, card) in [UntilEndOfTurn, Damage, Tapped].into_iter().zip(hand) {
            if on.contains(&there) { g.cast(me, card, &[obj(t.id)]); g.resolve_top(); }
        }
        let bonus = |face: &Face| {
            let mut size = face.size;
            for (there, (p, t)) in [(Counter, (1, 1)), (Aura, (1, 2)), (Equipment, (3, 0)), (UntilEndOfTurn, (3, 3))] {
                if on.contains(&there) { size = (size.0 + p, size.1 + t); }
            }
            size
        };
        g.give_priority(me);
        let mut w = World::of(&g);
        {
            let it = &w.field[&t.id];
            assert_eq!((&it.name, it.size, it.tapped, it.hurt, it.counters), (&was.name, Some(bonus(was)), on.contains(&Tapped),
                u32::from(on.contains(&Damage)), u32::from(on.contains(&Counter))), "{}", g.log());
        }
        t.turn(&mut g);
        g.give_priority(me);
        if how == Turns::Moonmist { w.to_graveyard(t.moonmist, seat(me)); } else { w.stack -= 1; }
        let it = w.field.get_mut(&t.id).unwrap();
        (it.name, it.size) = (is.name.clone(), Some(bonus(is)));
        if is.name == "Lord of Lineage" {
            for it in w.field.values_mut().filter(|it| it.name == "Vampire Interloper") { it.size = Some((4, 3)); }
        }
        assert_eq!(World::of(&g), w, "{} by {how:?}, with {on:?}\n{}", was.name, g.log());
        // "As long as equipped creature is a Human, it has lifelink."
        let mut expected = is.shown(true);
        expected.4 = Some(bonus(is));
        if on.contains(&Equipment) && is.types.contains("Human") { expected.3.insert("lifelink"); }
        assert_eq!(as_it_is(&g, t.id), expected);
        assert_eq!(g.state.get_object(t.id).unwrap().is_transformed, !back);
        for (there, name) in [(Aura, "Holy Strength"), (Equipment, "Butcher's Cleaver")] {
            assert_eq!(g.state.each_object().filter(|o| o.name == name && o.attached_to == Some(t.id)).count(), usize::from(on.contains(&there)));
        }
        for who in [P0, P1] {
            let seen = GameView::for_player(&g.state, who, g.reg);
            let it = seen.battlefield.iter().find(|p| p.object_id == t.id).unwrap();
            assert_eq!((it.name.as_str(), it.printed_power, it.printed_toughness), (is.name.as_str(), Some(is.size.0), Some(is.size.1)));
            assert_eq!((it.effective_power, it.effective_toughness), (Some(bonus(is).0), Some(bonus(is).1)));
            assert_eq!((it.colors.iter().copied().collect(), it.keywords.iter().map(Keyword::label).collect(), it.subtypes.iter().cloned().collect()),
                (expected.2.clone(), expected.3.clone(), is.types.clone()), "to p{}", who.0);
        }
    });
}

/// "Any effects that applied to that permanent will continue to apply to
/// it" (CR 701.27c): the effects that say who controls it and what it is
/// besides, and the one that waits to save it.
///
/// Each of the cards by each of its faces, the other player's, made a
/// Vampire and taken by an Olivia Voldaren ("Olivia Voldaren deals 1 damage
/// to another target creature. That creature becomes a Vampire in addition to
/// its other types."; "Gain control of target Vampire for as long as you
/// control Olivia Voldaren."), regenerated by a Skeletal Grimace on it
/// ("Enchanted creature gets +1/+1 and has '{B}: Regenerate this creature.'"),
/// and turned each way it can be while the player who took it has it. It is
/// its other face, a Vampire still, that player's still, and damage enough
/// to destroy it taps it and is taken from it instead (CR 701.19a); and when
/// Olivia Voldaren is gone it is its owner's, with the same face up, a
/// Vampire.
#[test]
fn every_double_faced_card_another_player_has_taken_stays_taken_as_it_transforms() {
    let mut each: Vec<(TwoFaces, bool, Turns)> = turns(&double_faced()).into_iter().filter(|t| t.3).map(|t| (t.0, t.1, t.2)).collect();
    // The werewolves that go back do so in anybody's upkeep.
    each.retain(|(card, _, how)| *how == Turns::Itself || card.human());
    assert_eq!(each.len(), 13 + 10 + 10);
    every("each of the thirteen double-faced cards turned from either face each way the pool has, while the player who does \
        not own it has it by an Olivia Voldaren who made it a Vampire, a shield of a Skeletal Grimace's on it, either \
        player its owner", |e| {
        let (card, back, how) = e.one(&each);
        let me = e.one(&[P0, P1]);
        let you = other(me);
        let (was, is) = if back { (&card.back, &card.front) } else { (&card.front, &card.back) };
        let mut g = Game::new(Step::PrecombatMain, me);
        let id = g.put(&card.front.name, you);
        if back { turn_over(&mut g, id); }
        let olivia = g.put("Olivia Voldaren", me);
        let grimace = g.put("Skeletal Grimace", me);
        g.state.get_object_mut(grimace).unwrap().attached_to = Some(id);
        // Vampires enough for a Bloodline Keeper, and four hatchling counters
        // for a Test Subject.
        for _ in 0..4 { g.put("Vampire Interloper", me); }
        if card.front.name == "Ludevic's Test Subject" && !back { g.state.add_counters(id, CounterType::Hatchling, 4); }
        for p in [P0, P1] { for _ in 0..4 { g.library("Forest", p); } }
        let moonmist = g.hand("Moonmist", me);
        let twice = [0, 1].map(|_| g.hand("Lightning Bolt", me));
        let bolts: Vec<ObjectId> = (0..5).map(|_| g.hand("Lightning Bolt", you)).collect();
        let swords = g.hand("Swords to Plowshares", you);
        g.start();
        for ability in [0, 1] {
            g.activate(me, olivia, ability, &[obj(id)]);
            g.resolve_top();
        }
        let whose = |g: &Game| { let it = g.state.get_object(id).unwrap(); (it.controller, it.owner, it.zone) };
        let like = |face: &Face, larger: i32| {
            let mut shown = face.shown(true);
            shown.1.insert("Vampire".into());
            shown.4 = Some((face.size.0 + larger, face.size.1 + larger));
            shown
        };
        assert_eq!((whose(&g), as_it_is(&g, id)), ((me, you, Zone::Battlefield), like(was, 1)), "{}", g.log());

        // On to where it turns: its own ability on the stack, or Moonmist cast.
        let main = matches!(card.front.name.as_str(), "Bloodline Keeper" | "Ludevic's Test Subject");
        if how == Turns::Moonmist {
            g.cast(me, moonmist, &[]);
        } else if main {
            g.activate(me, id, usize::from(card.front.name == "Bloodline Keeper"), &[]);
        } else {
            if back && card.werewolf() {
                for bolt in twice { g.cast(me, bolt, &[Target::Player(you)]); g.resolve_top(); }
            }
            loop {
                g.next_turn();
                if card.werewolf() || g.state.active_player == me { break; }
            }
        }
        assert_eq!(g.state.stack.len(), 1, "{}", g.log());
        // "{B}: Regenerate this creature": the last of the abilities it has.
        g.give_priority(me);
        g.mana(me, [0, 0, 1, 0, 0, 0]);
        let shield = g.legal().actions.into_iter().find(|a| matches!(a, Action::ActivateAbility { object_id, source_card_id: Some(of), .. }
            if *object_id == id && cards().get_id_by_name("Skeletal Grimace") == Some(*of))).expect("its controller may regenerate it");
        g.act(me, &shield);
        g.resolve_top();
        assert_eq!(g.state.stack.len(), 1, "{}", g.log());
        g.mana(me, [0, 0, 2, 0, 0, 2]);
        g.resolve_top();
        g.mana(me, [0; 6]);
        assert_eq!((whose(&g), as_it_is(&g, id)), ((me, you, Zone::Battlefield), like(is, 1)), "{} by {how:?}\n{}", was.name, g.log());

        // Damage enough, with what Olivia Voldaren dealt it if that was this
        // turn: the shield is still there.
        let left = is.size.1 as u32 + 1 - g.state.get_object(id).unwrap().damage_marked;
        for &bolt in &bolts[..left.div_ceil(3) as usize] { g.cast(you, bolt, &[obj(id)]); }
        while !g.state.stack.is_empty() { g.resolve_top(); }
        let it = g.state.get_object(id).unwrap();
        assert_eq!((it.zone, it.tapped, it.damage_marked), (Zone::Battlefield, true, 0), "{}", g.log());

        g.cast(you, swords, &[obj(olivia)]);
        g.resolve_top();
        assert_eq!((whose(&g), as_it_is(&g, id)), ((you, you, Zone::Battlefield), like(is, 1)), "Olivia Voldaren is gone\n{}", g.log());
    });
}

/// "Any effects that applied to that permanent will continue to apply to
/// it", and it attacks or blocks on: each of the cards that can transform
/// after attackers or blockers are declared (all but the Screeching Bat,
/// which does in an upkeep), attacking, where it may, unblocked or blocked,
/// or blocking, is turned once blockers are declared, is in the combat still
/// and deals the damage of its back face's power; none where Moonmist has
/// it prevented ("by creatures other than Werewolves and Wolves").
#[test]
fn every_double_faced_card_that_transforms_in_combat_stays_in_it() {
    let each: Vec<(TwoFaces, Turns)> = double_faced().into_iter().filter_map(|c| {
        let how = if c.human() { Turns::Moonmist } else { Turns::Itself };
        (c.front.name != "Screeching Bat").then_some((c, how))
    }).collect();
    assert_eq!(each.len(), 12);
    every("each of the twelve double-faced cards that can, transforming once blockers are declared, attacking unblocked, \
        attacking blocked, or blocking, its controller either player", |e| {
        let (card, how) = e.one(&each);
        let me = e.one(&[P0, P1]);
        let you = other(me);
        let role = e.one(if card.front.text.starts_with("Defender") { &["blocks"][..] } else { &["attacks", "is blocked", "blocks"][..] });
        let mut g = Game::new(Step::PrecombatMain, if role == "blocks" { you } else { me });
        let id = g.put(&card.front.name, me);
        let crab = g.put("Kindercatch", you);
        if card.front.name == "Bloodline Keeper" { for _ in 0..4 { g.put("Vampire Interloper", me); } }
        if card.front.name == "Ludevic's Test Subject" { g.state.add_counters(id, CounterType::Hatchling, 4); }
        // A Bloodline Keeper flies, and is blocked by what does too.
        let heron = g.put("Moon Heron", you);
        let foe = if card.front.name == "Bloodline Keeper" { heron } else { crab };
        let moonmist = g.hand("Moonmist", me);
        g.start();
        if role == "blocks" {
            g.attack(&[foe]);
            g.block(&[(id, foe)]);
        } else {
            g.attack(&[id]);
            g.block(&if role == "is blocked" { vec![(foe, id)] } else { vec![] });
        }
        assert_eq!(g.state.step, Step::DeclareBlockers);
        if how == Turns::Moonmist { g.cast(me, moonmist, &[]); }
        else { g.activate(me, id, usize::from(card.front.name == "Bloodline Keeper"), &[]); }
        g.resolve_top();
        assert_eq!((g.name(id), g.state.step), (card.back.name.clone(), Step::DeclareBlockers), "{}", g.log());
        let seen = GameView::for_player(&g.state, you, g.reg);
        let it = seen.battlefield.iter().find(|p| p.object_id == id).unwrap();
        assert_eq!((it.attacking.is_some(), it.blocking.is_empty()), (role != "blocks", role != "blocks"));

        // "Attacking creatures you control get +3/+0", a Wildblood Pack.
        let power = card.back.size.0 + if card.back.name == "Wildblood Pack" && role != "blocks" { 3 } else { 0 };
        let dealt = if how == Turns::Moonmist && !card.back.types.contains("Werewolf") { 0 } else { power };
        let (life, stands) = (g.state.get_player(you).life, g.size(foe).1);
        let mine = g.state.get_player(me).life;
        while g.state.step != Step::EndCombat {
            if g.asking() {
                let (who, kind) = g.prompt();
                // Lethal damage to the blocker, and the rest tramples over.
                let ResolutionChoiceKind::AssignCombatDamage { options, min, lethal, .. } = &kind else { panic!("{kind:?}") };
                assert_eq!((who, card.back.text.contains("Trample")), (me, true), "{options:?}");
                let i = (lethal - min) as usize;
                g.answer(ResolvedChoice::ChosenIndex(i, options[i].clone()));
            } else {
                g.pass();
            }
        }
        let lost = life - g.state.get_player(you).life;
        let hurt = if g.zone(foe) == Some(Zone::Battlefield) { g.state.get_object(foe).unwrap().damage_marked as i32 } else { stands };
        match role {
            "attacks" => assert_eq!((lost, hurt), (dealt, 0), "{}", g.log()),
            "is blocked" if card.back.text.contains("Trample") => assert_eq!((lost, hurt), ((dealt - stands).max(0), stands), "{}", g.log()),
            _ => assert_eq!((lost, hurt), (0, dealt.min(stands)), "{}", g.log()),
        }
        assert_eq!(g.state.get_player(me).life, mine + if card.back.text.contains("lifelink") { dealt } else { 0 });
    });
}

/// A permanent that transforms has been where it is as long as it had
/// (CR 302.6, 701.27c): each of the cards that can transform in its
/// controller's main phase, or earlier in the turn, there since before the
/// turn or come this turn, may attack, and use an ability of its back face
/// with {T} in its cost, exactly in the first case; whether or not its front
/// face has defender.
#[test]
fn every_double_faced_card_that_transforms_is_as_able_to_attack_as_before() {
    let each: Vec<(TwoFaces, bool, Turns, bool)> = turns(&double_faced()).into_iter().filter(|t| t.3).collect();
    every("each of the thirteen double-faced cards turned in its controller's turn from either face each way the pool has, \
        there since before the turn began, or come into play in it where it is turned after the untap step, its \
        controller either player", |e| {
        let (card, back, how, own_turn) = e.one(&each);
        let me = e.one(&[P0, P1]);
        let in_the_upkeep = how == Turns::Itself && !matches!(card.front.name.as_str(), "Bloodline Keeper" | "Ludevic's Test Subject");
        let new = !in_the_upkeep && e.yes();
        let is = if back { &card.front } else { &card.back };
        let mut g = Game::new(Step::PrecombatMain, me);
        let mut other_one = None;
        let t = Turning::ready(&mut g, &card, back, me, how, own_turn, |g, id| {
            g.state.get_object_mut(id).unwrap().summoning_sick = new;
            other_one = Some(g.put("Grizzly Bears", me));
            // Something a Daybreak Ranger's ability may be aimed at.
            g.put("Moon Heron", other(me));
        });
        t.turn(&mut g);
        assert_eq!(g.name(t.id), is.name, "{}", g.log());
        g.advance_to(Step::PrecombatMain);
        g.mana(me, [12; 6]);
        let taps = g.legal().actions.iter().any(|a| matches!(a, Action::ActivateAbility { object_id, .. } if *object_id == t.id));
        assert_eq!(taps, is.text.contains("{T}") && !new, "{}, new: {new}", is.name);
        g.mana(me, [0; 6]);
        g.advance_to(Step::DeclareAttackers);
        let Some(CombatPrompt::ChooseAttackers { eligible, .. }) = g.legal().combat_prompt else { panic!("{:?}", g.state.awaiting_action) };
        assert!(eligible.contains(&other_one.unwrap()));
        assert_eq!(eligible.contains(&t.id), !new && !is.text.starts_with("Defender"), "{}, new: {new}", is.name);
    });
}

/// Each face has its own abilities, and a permanent has those of the face
/// that is up and no others (CR 712.6c, 712.6d). What makes them transform
/// is played by the tests around this one; the rest is played here, of each
/// of the cards with its front face up since it came, or turned each way it
/// can be from either: the abilities it may be told to use are those its
/// text prints, each for the cost it prints; another Vampire has what a Lord
/// of Lineage gives it, and another creature attacking what an Instigator
/// Gang or a Wildblood Pack does; it must attack where its text says so; and
/// its controller loses 1 life at their own end step to an Unholy Fiend and
/// to nothing else.
#[test]
fn every_double_faced_card_has_the_abilities_of_the_face_that_is_up_alone() {
    let mut each: Vec<Option<(TwoFaces, bool, Turns, bool)>> = turns(&double_faced()).into_iter().map(Some).collect();
    each.insert(0, None);
    let all = double_faced();
    every("each of the thirteen double-faced cards with its front face up, or turned from either face each way the pool \
        has, its abilities looked at through the rest of that turn, either player's, its controller either player", |e| {
        let me = e.one(&[P0, P1]);
        let mut g = Game::new(Step::PrecombatMain, me);
        let mut others = None;
        let mut more = |g: &mut Game| {
            // Something for a Daybreak Ranger's ability, and for its back's.
            g.put("Moon Heron", other(me));
            others = Some((g.put("Vampire Interloper", me), g.put("Grizzly Bears", me)));
        };
        let (id, is, own_turn) = match e.one(&each) {
            None => {
                let (card, own_turn) = (e.one(&all), e.yes());
                let id = g.put(&card.front.name, me);
                if card.front.name == "Bloodline Keeper" { for _ in 0..4 { g.put("Vampire Interloper", me); } }
                more(&mut g);
                g.state.active_player = if own_turn { me } else { other(me) };
                g.state.priority_player = Some(g.state.active_player);
                g.start();
                (id, card.front, own_turn)
            }
            Some((card, back, how, own_turn)) => {
                let t = Turning::ready(&mut g, &card, back, me, how, own_turn, |g, _| more(g));
                t.turn(&mut g);
                g.advance_to(Step::PrecombatMain);
                (t.id, if back { card.front } else { card.back }, own_turn)
            }
        };
        let (vampire, bears) = others.unwrap();
        let of = |what: &str| -> i32 { is.text.split_once(what).map_or(0, |(_, n)| n[..1].parse().unwrap()) };
        assert_eq!((g.name(id), g.state.active_player == me), (is.name.clone(), own_turn), "{}", g.log());

        // "[Cost]: [Effect.]" (CR 602.1a)
        g.give_priority(me);
        g.mana(me, [12; 6]);
        let mut offered: Vec<String> = g.legal().activatable_abilities.iter().filter(|a| a.object_id == id)
            .map(|a| a.description.split_once(": ").unwrap().0.to_string()).collect();
        let mut printed: Vec<String> = is.text.lines().filter(|l| l.starts_with('{')).map(|l| l.split_once(": ").unwrap().0.to_string()).collect();
        offered.sort();
        printed.sort();
        assert_eq!(offered, printed, "{}", is.name);
        g.mana(me, [0; 6]);

        let life = [P0, P1].map(|p| g.state.get_player(p).life);
        // "Other Vampire creatures you control get +2/+2."
        let more = of("Other Vampire creatures you control get +");
        assert_eq!((g.size(vampire), g.size(bears), g.size(id)), ((2 + more, 1 + more), (2, 2), is.size), "{}", is.name);
        if own_turn {
            // "This creature attacks each combat if able."
            g.advance_to(Step::DeclareAttackers);
            let Some(CombatPrompt::ChooseAttackers { must_attack, .. }) = g.legal().combat_prompt else { panic!("{:?}", g.state.awaiting_action) };
            let must = is.text.contains("This creature attacks each combat if able.");
            assert_eq!(must_attack, if must { vec![id] } else { vec![] }, "{}", is.name);
            g.attack(&if must { vec![bears, id] } else { vec![bears] });
            // "Attacking creatures you control get +1/+0", or "+3/+0".
            let more_yet = of("Attacking creatures you control get +");
            assert_eq!((g.size(bears), g.size(vampire).0), ((2 + more_yet, 2), 2 + more), "{}\n{}", is.name, g.log());
            assert_eq!(g.size(id), (is.size.0 + if must { more_yet } else { 0 }, is.size.1), "{}", is.name);
        }
        // "At the beginning of your end step, you lose 1 life."
        g.advance_to(Step::PostcombatMain);
        let mut expected = [P0, P1].map(|p| g.state.get_player(p).life);
        assert_eq!(expected[seat(me)], life[seat(me)], "{}\n{}", is.name, g.log());
        g.advance_to(Step::EndStep);
        g.resolve_all();
        expected[seat(me)] -= if own_turn { of("At the beginning of your end step, you lose ") } else { 0 };
        assert_eq!([P0, P1].map(|p| g.state.get_player(p).life), expected, "{}\n{}", is.name, g.log());
        assert_eq!(g.name(id), is.name);
    });
}

/// "If an activated or triggered ability of a permanent that isn't a delayed
/// triggered ability of that permanent tries to transform it, the permanent
/// does so only if it hasn't transformed or converted since the ability was
/// put onto the stack." (CR 701.27g)
///
/// Each of the cards that can be transformed with an ability of its own that
/// would transform it on the stack: a Human by a Moonmist in response, a
/// Bloodline Keeper by the same ability activated again, a Test Subject by
/// one to six more activations that put it at five counters twice. It
/// transforms once, and stays so. (Nothing of the pool transforms a
/// Screeching Bat in response.) The three that do not turn back, back face
/// up, are not turned by a turn with no spell or with two.
#[test]
fn every_double_faced_card_transforms_once_for_the_abilities_put_there_before() {
    let all = double_faced();
    let again: Vec<TwoFaces> = all.iter().filter(|c| c.front.name != "Screeching Bat").cloned().collect();
    every("each of the twelve double-faced cards that can be, transformed by either player with one to six abilities of \
        its own on the stack that would transform it", |e| {
        let card = e.one(&again);
        let me = e.one(&[P0, P1]);
        let mut g = Game::new(Step::PrecombatMain, me);
        let t = Turning::ready(&mut g, &card, false, me, Turns::Itself, true, |_, _| {});
        let mut more = 0;
        if card.human() {
            g.cast(me, t.moonmist, &[]);
            g.resolve_top();
            assert_eq!((g.name(t.id), g.state.stack.len()), (card.back.name.clone(), 1), "{}", g.log());
        } else {
            more = 1 + e.of(6);
            for _ in 0..more { g.activate(me, t.id, usize::from(card.front.name == "Bloodline Keeper"), &[]); }
            assert_eq!(g.state.stack.len(), 1 + more);
            g.resolve_top();
        }
        while !g.state.stack.is_empty() {
            assert_eq!(g.name(t.id), card.back.name, "{}", g.log());
            g.resolve_top();
        }
        assert_eq!(as_it_is(&g, t.id).0, card.back.name, "{}", g.log());
        // The fifth counter took them all away; each ability after it put one
        // on, and the fifth of those took them away again and turned nothing.
        let left = if card.front.name == "Ludevic's Test Subject" { more as u32 % 5 } else { 0 };
        assert_eq!(g.state.get_counter_count(t.id, CounterType::Hatchling), left);
    });

    let one_way: Vec<TwoFaces> = all.iter().filter(|c| !c.back.text.contains("transform")).cloned().collect();
    assert_eq!(one_way.iter().map(|c| c.back.name.as_str()).collect::<Vec<_>>(), ["Lord of Lineage", "Unholy Fiend", "Ludevic's Abomination"]);
    every("each of the three double-faced cards that do not turn back, back face up, through two turns with no spell cast \
        in the first or two, and a Moonmist or not, its controller either player", |e| {
        let card = e.one(&one_way);
        let me = e.one(&[P0, P1]);
        let active = e.one(&[P0, P1]);
        let mut g = Game::new(Step::PrecombatMain, active);
        let id = g.put(&card.front.name, me);
        turn_over(&mut g, id);
        for p in [P0, P1] { for _ in 0..4 { g.library("Forest", p); } }
        let spells: Vec<ObjectId> = (0..2).map(|_| g.hand("Lightning Bolt", active)).collect();
        let moonmist = g.hand("Moonmist", active);
        g.start();
        if e.yes() { for s in spells { g.cast(active, s, &[Target::Player(P0)]); g.resolve_top(); } }
        if e.yes() { g.cast(active, moonmist, &[]); g.resolve_top(); }
        for _ in 0..2 {
            g.next_turn();
            g.advance_to(Step::PrecombatMain);
            assert_eq!(as_it_is(&g, id), card.back.shown(true), "{}", g.log());
        }
    });
}
