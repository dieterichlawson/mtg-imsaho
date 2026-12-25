//! Ranges of the rules of part 1 of the Comprehensive Rules in force
//! (effective November 6, 2026), 101 to 117, continued from
//! `rules_in_force_14.rs`: what an object is in each zone and whose, as it is
//! cast, played, taken, destroyed or returned, and who an opponent is. Each
//! `every_` test plays every combination of what its rules range over on the
//! engine as it ships, through its own game loop, and works out what must
//! come of it from the rules' words and the cards' Oracle text.

mod common;
#[path = "common/every.rs"]
mod every;

use common::*;
use every::every;
use mtg_engine::actions::{Action, ResolvedChoice, Target};
use mtg_engine::cards::{CardData, CardRegistry};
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
    fn exiled(&mut self, name: &str, who: PlayerId) -> ObjectId {
        let card = self.graveyard(name, who);
        self.state.move_object(card, Zone::Exile, &self.reg.clone());
        card
    }
    fn attach(&mut self, name: &str, who: PlayerId, to: ObjectId) -> ObjectId {
        let it = self.put(name, who);
        self.state.get_object_mut(it).unwrap().attached_to = Some(to);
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
    /// Each question open answered with the first of what is offered that is something.
    fn first_answers(&mut self) {
        while self.state.awaiting_action.is_some() {
            let answer = self.legal().actions.into_iter().filter_map(|a| if let Action::ResolveChoice { choice } = a { Some(choice) } else { None })
                .find(|c| !matches!(c, ResolvedChoice::ChosenTarget(None) | ResolvedChoice::PayDecision(true) | ResolvedChoice::YesNoDecision(false)))
                .unwrap_or_else(|| panic!("no answer to {:?}", self.state.awaiting_action));
            self.answer(answer);
        }
    }
    /// All there is on the stack resolved, every question on the way answered so.
    fn resolve_everything(&mut self) {
        while !self.over() && (self.state.awaiting_action.is_some() || !self.state.stack.is_empty()) {
            self.first_answers();
            if !self.state.stack.is_empty() { self.resolve_top(); }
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
    /// Mana for anything.
    fn rich(&mut self, who: PlayerId) {
        for kind in [ManaType::White, ManaType::Blue, ManaType::Black, ManaType::Red, ManaType::Green, ManaType::Colorless] {
            self.mana(who, &[(kind, 20)]);
        }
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
    fn attached(&self, id: ObjectId) -> Option<ObjectId> { self.state.get_object(id).expect("it is there").attached_to }
    fn owner(&self, id: ObjectId) -> PlayerId { self.state.get_object(id).expect("it is there").owner }
    fn controller(&self, id: ObjectId) -> PlayerId { self.state.get_object(id).expect("it is there").controller }
    fn life(&self, who: PlayerId) -> i32 { self.state.get_player(who).life }
    fn pt(&self, id: ObjectId) -> (i32, i32) {
        (self.state.effective_power(id, &self.reg).unwrap(), self.state.effective_toughness(id, &self.reg).unwrap())
    }
    fn counters(&self, id: ObjectId, kind: CounterType) -> u32 { counters_of(&self.state, id, kind) }
    fn has(&self, id: ObjectId, k: Keyword) -> bool { self.state.has_keyword(id, k, &self.reg) }
    fn tapped(&self, id: ObjectId) -> bool { self.state.get_object(id).expect("it is there").tapped }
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

// ------- 110.1, 110.2, 110.4b, 110.5b, 112.1, 112.2: a card, a spell, a permanent

/// CR 112.1: "A spell is a card on the stack. As the first step of being cast
/// [...], the card becomes a spell and is moved to the top of the stack from
/// the zone it was in, which is usually its owner's hand. [...] A spell
/// remains on the stack as a spell until it resolves [...], is countered [...],
/// or otherwise leaves the stack." CR 112.2: its owner is the card's, and
/// its controller "the player who put it on the stack". CR 110.4b: a
/// permanent spell "will enter the battlefield as a permanent as part of its
/// resolution": an artifact, creature, enchantment or planeswalker one, of
/// those the pool has. CR 110.1, 110.2: it is a permanent from then on, its
/// owner the card's and its controller "the player under whose control it
/// entered". CR 110.5b: it enters untapped "unless a spell or ability says
/// otherwise".
#[test]
fn every_card_cast_is_its_caster_s_spell_and_then_their_permanent_or_a_card_again() {
    let reg = cards();
    let printed = oracle();
    let all = pool(&reg, |d| !d.card_types.contains(&CardType::Land));
    every(&format!("each of the {} cards of the pool that are no lands, cast by either player from their hand, and from their \
        graveyard for its flashback cost where it has one, in their own turn, and an instant or a card with flash in the other \
        player's too; and it resolves, or the other player's Counterspell or Dissipate counters it", all.len()), |e| {
        let who = e.one(&[P0, P1]);
        let foe = other(who);
        let data = e.one(&all);
        let name = data.name.as_str();
        let text = &printed[name].1;
        let flashback = data.flashback_cost.is_some() && e.yes();
        let end = e.one(&["it resolves", "Counterspell", "Dissipate"]);
        let any_turn = data.card_types.contains(&CardType::Instant) || data.keywords.contains(&Keyword::Flash);
        let active = if any_turn { e.one(&[who, foe]) } else { who };
        let mut g = Game::where_all_can_be_paid(&reg, active);
        let card = if flashback { g.graveyard(name, who) } else { g.hand(name, who) };
        let counter = (end != "it resolves").then(|| g.hand(end, foe));
        let from = if flashback { Zone::Graveyard } else { Zone::Hand };
        g.start();
        if text.contains("ounter target spell") { g.cast_new(who, "Lightning Bolt", &[Target::Player(foe)]); }
        g.to_attack_for(name, active);
        g.give_priority(who);
        g.rich(who);
        assert!(g.cards_in(from, who).contains(&card) && g.controller(card) == who);
        let below = g.state.stack.len();
        // At a creature that survives a Dead Weight, if at a creature.
        let patrol = g.state.objects_in_id_order().iter().find(|o| o.name == "Stromkirk Patrol").map(|o| obj(o.id));
        let casts = g.casts(who, card);
        let cast = casts.iter().find(|a| matches!(a, Action::CastSpell { targets, .. } if targets.first() == patrol.as_ref())).or(casts.first())
            .unwrap_or_else(|| panic!("{name} is not cast\n{}", g.log())).clone();
        g.act(who, &cast);
        g.finish(1);

        // A spell on the top of the stack, and nowhere else.
        assert!(matches!(g.state.stack.last(), Some(StackEntry::Spell(top)) if *top == card), "{name}: {:?}", g.state.stack);
        assert_eq!((g.state.stack.len(), g.zone(card), g.owner(card), g.controller(card)), (below + 1, Some(Zone::Stack), who, who), "{name}");
        assert!(!g.cards_in(from, who).contains(&card), "{name} has left the {from:?}");
        if let Some(counter) = counter {
            g.cast_paid(foe, counter, &[obj(card)]);
            assert_eq!((g.state.stack.len(), g.zone(card)), (below + 2, Some(Zone::Stack)), "a spell until it is countered");
            g.resolve_top();
            let gone = if flashback || end == "Dissipate" { Zone::Exile } else { Zone::Graveyard };
            assert_eq!((g.state.stack.len(), g.zone(card), g.owner(card), g.controller(card)), (below, Some(gone), who, who), "{name}");
            assert!(g.cards_in(gone, who).contains(&card));
            return;
        }
        g.resolve_top();
        g.first_answers();
        let permanent = [CardType::Artifact, CardType::Creature, CardType::Enchantment, CardType::Planeswalker]
            .iter().any(|t| data.card_types.contains(t));
        let is = if permanent { Zone::Battlefield } else if flashback { Zone::Exile } else { Zone::Graveyard };
        assert_eq!((g.zone(card), g.owner(card), g.controller(card)), (Some(is), who, who), "{name}\n{}", g.log());
        assert!(g.cards_in(is, who).contains(&card));
        assert!(!g.state.stack.iter().any(|s| matches!(s, StackEntry::Spell(id) if *id == card)), "{name} is no spell now");
        assert_eq!(g.tapped(card), text.contains("enters tapped"), "{name}");
        assert!(!g.state.get_object(card).unwrap().is_transformed, "its front face is up");
    });
}

/// CR 110.2, 110.5b, 305.1: a land played is its player's permanent, untapped
/// unless its own text says otherwise. The five that enter tapped unless a
/// land of one of two types is there ask what their controller has as they
/// enter (113.6h: "An object's ability that modifies how that particular
/// object enters the battlefield functions as that object is entering"), and
/// nothing a land that is there already says makes the next one enter tapped.
#[test]
fn every_land_played_is_its_player_s_and_tapped_exactly_if_it_says_so() {
    const BASICS: [&str; 5] = ["Plains", "Island", "Swamp", "Mountain", "Forest"];
    let reg = cards();
    let printed = oracle();
    let all: Vec<String> = pool(&reg, |d| d.card_types.contains(&CardType::Land)).into_iter().map(|d| d.name).collect();
    assert_eq!(all.len(), 17);
    every("each of the 17 lands of the pool, played by either player with each set of the five basic lands of their own, and for the five \
           that may enter tapped each set of the other player's; with a Clifftop Retreat, a Woodland Cemetery or neither there already", |e| {
        let who = e.one(&[P0, P1]);
        let name = e.one(&all);
        let text = &printed[&name].1;
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let asks = text.contains("enters tapped");
        // What the others would say of it, had they a say.
        let sets = [P0, P1].map(|p| if asks || p == who { e.some(&BASICS) } else { vec![] });
        for p in [P0, P1] { for basic in &sets[at(p)] { g.put(basic, p); } }
        if let Some(there) = e.one(&[None, Some("Clifftop Retreat"), Some("Woodland Cemetery")]) { g.put(there, who); }
        let land = g.hand(&name, who);
        g.start();
        let mut want = g.table();
        g.act(who, &Action::PlayLand { object_id: land });
        want.moved(land, Zone::Battlefield, who);
        // "This land enters tapped unless you control a Mountain or a Plains."
        want.at(land).tapped = asks && !sets[at(who)].iter().any(|b| text.contains(b));
        g.table().is(&want, &g, &format!("{name} beside {:?}, the other player having {:?}", sets[at(who)], sets[at(other(who))]));
        assert_eq!((g.owner(land), g.state.stack.len(), g.holder()), (who, 0, who));
    });
}

// ----- 108.3, 108.4, 108.4a, 109.4, 110.1, 110.5d: a permanent and then a card

/// CR 110.1: a card "stops being a permanent as it's moved to another zone".
/// CR 109.4: "Only objects on the stack or on the battlefield have a
/// controller." CR 108.4a: "If anything asks for the controller of a card
/// that doesn't have one (because it's not a permanent or spell), use its
/// owner instead", who is, 108.3, "the player who started the game with it
/// in their deck". CR 110.5d: "Only permanents have status." So a creature
/// that another player has taken, wherever it goes, is a card of its owner's,
/// neither tapped nor counted on, and what a card in a graveyard says of
/// "you" and "your graveyard" it says of them.
#[test]
fn every_permanent_that_leaves_is_a_card_of_its_owner_s_whoever_controlled_it() {
    let reg = cards();
    every("each of Boneyard Wurm, Dearly Departed, Grizzly Bears and Skaab Ruinator, either player's, kept or taken by the other's \
           Traitorous Blood, tapped or not, with a +1/+1 counter or none, in the turn of the player who controls it, returned to a hand, \
           put on a library, destroyed, sacrificed or exiled by either player's spell or ability; and what either player can do with it, \
           and it does to what they cast, then", |e| {
        let owner = e.one(&[P0, P1]);
        let name = e.one(&["Boneyard Wurm", "Dearly Departed", "Grizzly Bears", "Skaab Ruinator"]);
        let taken = e.yes();
        let has = if taken { other(owner) } else { owner };
        let (tapped, counter) = (e.yes(), e.yes());
        let (way, to) = e.one(&[("Silent Departure", Zone::Hand), ("Grasp of Phantoms", Zone::Library), ("Doom Blade", Zone::Graveyard),
            ("Tribute to Hunger", Zone::Graveyard), ("Sever the Bloodline", Zone::Exile)]);
        let mut g = Game::new(&reg, Step::PrecombatMain, has);
        let it = g.put(name, owner);
        // One creature card in the one graveyard, two in the other, and
        // three more for the Ruinator's cost in each.
        g.graveyard("Walking Corpse", P0);
        for _ in 0..2 { g.graveyard("Walking Corpse", P1); }
        for p in [P0, P1] { for _ in 0..3 { g.graveyard("Chapel Geist", p); } g.library("Forest", p, 6); }
        let humans = [P0, P1].map(|p| g.hand("Elite Inquisitor", p));
        let blood = g.hand("Traitorous Blood", has);
        let ways = [P0, P1].map(|p| g.hand(way, p));
        g.start();
        if taken { g.cast_paid(has, blood, &[obj(it)]); g.resolve_top(); }
        assert_eq!((g.owner(it), g.controller(it)), (owner, has), "taken, and its owner's still");
        g.state.get_object_mut(it).unwrap().tapped = tapped;
        if counter { g.state.add_counters(it, CounterType::PlusOnePlusOne, 1); }
        let mut want = g.table();
        // Sorceries are cast by the player whose turn it is; Tribute to
        // Hunger is the other player's, as its "target opponent" is.
        let caster = match way { "Tribute to Hunger" => other(has), "Doom Blade" => e.one(&[P0, P1]), _ => has };
        let spell = ways[at(caster)];
        g.cast_paid(caster, spell, &[if way == "Tribute to Hunger" { Target::Player(has) } else { obj(it) }]);
        let toughness = g.pt(it).1;
        g.resolve_top();
        g.first_answers();
        want.moved(it, to, owner);
        want.moved(spell, Zone::Graveyard, caster);
        if way == "Tribute to Hunger" { want.life[at(caster)] += toughness; }
        g.table().is(&want, &g, &format!("p{}'s {name}, p{} having it, {way}", owner.0, has.0));
        // Exile is one zone, both players'.
        if to != Zone::Exile { assert!(g.cards_in(to, owner).contains(&it) && !g.cards_in(to, other(owner)).contains(&it), "in its owner's {to:?}"); }
        if to == Zone::Library { assert_eq!(g.state.get_player(owner).library_order[0], it, "on top"); }

        // What is said of "you" there is said of its owner.
        let creatures_in = |g: &Game, p: PlayerId| g.cards_in(Zone::Graveyard, p).into_iter()
            .filter(|&c| ["Walking Corpse", "Chapel Geist", "Boneyard Wurm", "Dearly Departed", "Grizzly Bears", "Skaab Ruinator"]
                .contains(&g.state.name_of(c, &reg).as_str())).count() as i32;
        if name == "Boneyard Wurm" {
            // A characteristic-defining ability functions everywhere (113.6a).
            let n = creatures_in(&g, owner);
            assert_eq!(g.pt(it), (n, n), "as many as the creature cards of its owner's graveyard");
        }
        for p in [has, other(has)] {
            while g.state.active_player != p { g.next_main(); }
            for q in [P0, P1] { g.mana(q, &[(ManaType::Blue, 4), (ManaType::White, 2)]); }
            if name == "Skaab Ruinator" {
                // "You may cast this card from your graveyard", or from the hand it is in.
                // One on top of the library is drawn as its owner's turn comes.
                let may = p == owner && matches!(g.zone(it), Some(Zone::Graveyard | Zone::Hand));
                assert_eq!(g.may_cast(p, it), may, "p{} casts p{}'s Ruinator from the {to:?}", p.0, owner.0);
            }
            let human = humans[at(p)];
            g.cast(p, human, &[]);
            g.resolve_top();
            let helped = name == "Dearly Departed" && to == Zone::Graveyard && p == owner;
            assert_eq!(g.counters(human, CounterType::PlusOnePlusOne), u32::from(helped),
                "p{}'s Human, p{}'s {name} in the {to:?}", p.0, owner.0);
        }
    });
}

// ----------------------- 109.4b, 113.8: whose a waiting triggered ability is

/// CR 109.4b: "A triggered ability that has triggered but is waiting to be
/// placed on the stack is controlled by the player who controlled its source
/// at the time it triggered". CR 113.8: so is it on the stack. A creature
/// whose controller has it for as long as they control Olivia Voldaren goes
/// back to its owner as she dies, and she dying is what its ability triggers
/// on: it is waiting while its source changes hands. So it does as it dies
/// itself: in the graveyard it is its owner's, and the ability of its dying
/// the player's who had it.
#[test]
fn every_ability_waiting_as_its_source_goes_back_is_the_player_s_who_controlled_it() {
    let reg = cards();
    every("each of Falkenrath Noble, Murder of Crows, Rage Thrower and Selhoff Occultist, either player's, kept or taken by the other's \
           Olivia Voldaren, with Olivia or a creature of either player's destroyed by either player's spell, and each of the Noble, the \
           Occultist, Mausoleum Guard and Pitchburn Devils destroyed itself; and either player as the target it is given", |e| {
        let owner = e.one(&[P0, P1]);
        let name = e.one(&["Falkenrath Noble", "Murder of Crows", "Rage Thrower", "Selhoff Occultist", "Mausoleum Guard", "Pitchburn Devils"]);
        let taken = e.yes();
        let has = if taken { other(owner) } else { owner };
        let dies = match name {
            // "When this creature dies"
            "Mausoleum Guard" | "Pitchburn Devils" => "itself",
            // "Whenever another creature dies"
            "Murder of Crows" | "Rage Thrower" => e.one(&["Olivia", "the thief's creature", "the owner's creature"]),
            // "Whenever this creature or another creature dies"
            _ => e.one(&["Olivia", "the thief's creature", "the owner's creature", "itself"]),
        };
        let killer = e.one(&[P0, P1]);
        let pick = e.one(&[P0, P1]);
        let mut g = Game::new(&reg, Step::PrecombatMain, killer);
        let it = g.put(name, owner);
        let olivia = g.put("Olivia Voldaren", other(owner));
        let bears = [P0, P1].map(|p| g.put("Grizzly Bears", p));
        for p in [P0, P1] { g.library("Forest", p, 6); g.hand("Forest", p); }
        // Olivia is a 3/3, and takes no more than one.
        let kill = g.hand("Brimstone Volley", killer);
        g.start();
        if taken {
            let thief = other(owner);
            if name != "Falkenrath Noble" {
                // She makes it a Vampire with one damage, and herself a 4/4.
                g.mana(thief, &[(ManaType::Red, 2)]);
                g.activate(thief, olivia, 0, &[obj(it)]);
                g.resolve_top();
                g.state.get_object_mut(olivia).unwrap().damage_marked = 1;
            }
            g.mana(thief, &[(ManaType::Black, 5)]);
            g.activate(thief, olivia, 1, &[obj(it)]);
            g.resolve_top();
        }
        assert_eq!(g.controller(it), has);
        let victim = match dies { "itself" => it, "Olivia" => olivia, "the thief's creature" => bears[at(other(owner))], _ => bears[at(owner)] };
        g.give_priority(killer);
        g.cast_paid(killer, kill, &[obj(victim)]);
        let before = g.table();
        g.pass();
        g.pass();
        // Its target is asked for as it is put on the stack, of its controller.
        let targeted = !["Murder of Crows", "Mausoleum Guard"].contains(&name);
        if targeted {
            assert_eq!(g.prompt().0, has, "p{} has the ability\n{}", has.0, g.log());
            g.choose(Target::Player(pick));
        }
        assert_eq!(g.zone(victim), Some(Zone::Graveyard));
        assert_eq!(g.controller(it), if ["Olivia", "itself"].contains(&dies) { owner } else { has }, "and its source is whose it is now");
        assert!(matches!(&g.state.stack[..], [StackEntry::Trigger(t)] if t.controller() == has && t.source_object() == it), "{:?}", g.state.stack);
        let hands = [P0, P1].map(|p| g.cards_in(Zone::Hand, p).len());
        let libraries = [P0, P1].map(|p| g.state.get_player(p).library_order.len());
        g.resolve_top();
        let mut life = before.life;
        let mut drawn = [0, 0];
        let mut milled = [0, 0];
        match name {
            // "Target player loses 1 life and you gain 1 life."
            "Falkenrath Noble" => { life[at(pick)] -= 1; life[at(has)] += 1; }
            // "This creature deals 2 damage to target player or planeswalker."
            "Rage Thrower" => life[at(pick)] -= 2,
            // "It deals 3 damage to any target."
            "Pitchburn Devils" => life[at(pick)] -= 3,
            // "Create two 1/1 white Spirit creature tokens with flying."
            "Mausoleum Guard" => {}
            // "Target player mills a card."
            "Selhoff Occultist" => milled[at(pick)] = 1,
            // "You may draw a card. If you do, discard a card."
            _ => {
                assert_eq!(g.prompt().0, has);
                g.first_answers();
                drawn[at(has)] = 1;
            }
        }
        assert_eq!([g.life(P0), g.life(P1)], life, "{name}, p{}'s ability\n{}", has.0, g.log());
        let spirits = [P0, P1].map(|p| g.state.objects_in_zone(Zone::Battlefield, p).iter().filter(|o| o.is_token).count());
        assert_eq!(spirits, [P0, P1].map(|p| if name == "Mausoleum Guard" && p == has { 2 } else { 0 }), "{}", g.log());
        assert_eq!([P0, P1].map(|p| g.cards_in(Zone::Hand, p).len()), hands, "a card drawn is a card discarded");
        assert_eq!([P0, P1].map(|p| libraries[at(p)] - g.state.get_player(p).library_order.len()), [0, 1].map(|i| drawn[i] + milled[i]), "{name}");
    });
}

/// The same where it goes back as what it triggers on happens: a creature
/// that watches others die, dying at once with all of them and with the
/// Olivia Voldaren that held it. It sees each of those deaths (CR 603.10a),
/// and each ability is the player's who controlled it as they died, though
/// it is a card of its owner's again before any is put on the stack.
#[test]
fn every_ability_of_a_creature_dying_beside_those_it_watches_is_the_player_s_who_had_it() {
    let reg = cards();
    every("each of Falkenrath Noble, Murder of Crows, Rage Thrower and Selhoff Occultist, either player's, kept or taken by the other's \
           Olivia Voldaren, destroyed with her and with a creature of each player's by either player's Blasphemous Act; and either \
           player as the target of each ability", |e| {
        let owner = e.one(&[P0, P1]);
        let name = e.one(&["Falkenrath Noble", "Murder of Crows", "Rage Thrower", "Selhoff Occultist"]);
        let taken = e.yes();
        let has = if taken { other(owner) } else { owner };
        let killer = e.one(&[P0, P1]);
        let pick = e.one(&[P0, P1]);
        let mut g = Game::new(&reg, Step::PrecombatMain, killer);
        let it = g.put(name, owner);
        let olivia = g.put("Olivia Voldaren", other(owner));
        for p in [P0, P1] { g.put("Grizzly Bears", p); g.library("Forest", p, 8); g.hand("Forest", p); }
        // Some turns ago.
        if taken { g.state.gain_control_while_source_controlled(it, olivia, &reg); }
        g.start();
        assert_eq!((g.owner(it), g.controller(it)), (owner, has));
        g.cast_new(killer, "Blasphemous Act", &[]);
        let libraries = [P0, P1].map(|p| g.state.get_player(p).library_order.len());
        g.resolve_top();
        // "This creature or another creature dies", or "another creature dies".
        let deaths = if ["Falkenrath Noble", "Selhoff Occultist"].contains(&name) { 4 } else { 3 };
        while g.state.awaiting_action.is_some() {
            let (asked, kind) = g.prompt();
            assert_eq!(asked, has, "{name}: {kind:?}\n{}", g.log());
            if matches!(kind, ResolutionChoiceKind::ChooseTriggerOrder { .. }) { g.order_triggers(); } else { g.choose(Target::Player(pick)); }
        }
        assert_eq!((g.zone(it), g.controller(it)), (Some(Zone::Graveyard), owner));
        assert_eq!(g.state.stack.len(), deaths, "{name}\n{}", g.log());
        assert!(g.state.stack.iter().all(|s| matches!(s, StackEntry::Trigger(t) if t.controller() == has && t.source_object() == it)), "{:?}", g.state.stack);
        g.resolve_everything();
        let n = i32::try_from(deaths).unwrap();
        let mut life = [20, 20];
        let mut gone = [0, 0];
        match name {
            "Falkenrath Noble" => { life[at(pick)] -= n; life[at(has)] += n; }
            "Rage Thrower" => life[at(pick)] -= 2 * n,
            "Selhoff Occultist" => gone[at(pick)] = deaths,
            _ => gone[at(has)] = deaths,
        }
        assert_eq!([g.life(P0), g.life(P1)], life, "{name}, p{}'s abilities\n{}", has.0, g.log());
        assert_eq!([P0, P1].map(|p| libraries[at(p)] - g.state.get_player(p).library_order.len()), gone, "{name}\n{}", g.log());
    });
}

// ------------------------------------ 113.7: what a source that is gone was

/// CR 113.7: "The source of an activated ability on the stack is the object
/// whose ability was activated. The source of a triggered ability [...] is
/// the object whose ability triggered." 113.7a: what references the source
/// "will check that information when it resolves", and "if the source is no
/// longer in the zone it's expected to be in at that time, its last known
/// information is used". A target with protection from that source, or with
/// hexproof from who controls the ability (113.8), is an illegal one as it
/// resolves (608.2b), and the ability does nothing.
///
/// Olivia Voldaren, a Reaper from the Abyss and Pitchburn Devils are no
/// Humans; a Skirsdag Cultist, an Avacynian Priest and an Evil Twin that
/// entered as the Cultist are, wherever they are by then: Spare from Evil is
/// "protection from non-Human creatures".
#[test]
fn every_source_that_is_gone_is_what_it_was_to_the_protection_of_its_target() {
    let reg = cards();
    let did = std::cell::RefCell::new(BTreeMap::<(&str, bool), u32>::new());
    every("the ability of an Olivia Voldaren, a Skirsdag Cultist, an Evil Twin that is a copy of one, an Avacynian Priest, a Reaper from \
           the Abyss and a Pitchburn Devils that died, of either player's, at a Fortress Crab of either player's, whose controller \
           answers with Spare from Evil, with Ranger's Guile or with nothing; and its source there as it resolves, exiled before that \
           answer or after it, or sacrificed to the ability", |e| {
        let who = e.one(&[P0, P1]);
        let name = e.one(&["Olivia Voldaren", "Skirsdag Cultist", "Evil Twin", "Avacynian Priest", "Reaper from the Abyss", "Pitchburn Devils"]);
        let whose = e.one(&[P0, P1]);
        let shield = e.one(&[None, Some("Spare from Evil"), Some("Ranger's Guile")]);
        let burns = ["Skirsdag Cultist", "Evil Twin"].contains(&name);
        let gone = match name {
            "Pitchburn Devils" => "dead",
            _ if burns => e.one(&["there", "exiled first", "exiled last", "sacrificed"]),
            _ => e.one(&["there", "exiled first", "exiled last"]),
        };
        let mut g = Game::new(&reg, if name == "Reaper from the Abyss" { Step::PostcombatMain } else { Step::PrecombatMain }, who);
        let crab = g.put("Fortress Crab", whose);
        let source = if name == "Evil Twin" {
            let cultist = g.put("Skirsdag Cultist", who);
            let twin = enters_as_copy_of(&mut g.state, &reg, "Evil Twin", who, Some(cultist));
            g.state.get_object_mut(twin).unwrap().summoning_sick = false;
            twin
        } else { g.put(name, who) };
        let corpse = g.put("Walking Corpse", who);
        // The Reaper's controller has a choice.
        g.put("Grizzly Bears", other(who));
        for p in [P0, P1] { g.library("Forest", p, 3); }
        g.start();
        g.rich(who);
        match name {
            "Olivia Voldaren" | "Avacynian Priest" => g.activate(who, source, 0, &[obj(crab)]),
            // {R}, {T}, Sacrifice a creature: 2 damage to any target.
            _ if burns => {
                let fed = if gone == "sacrificed" { source } else { corpse };
                let way = g.legal().actions.into_iter().find(|a| matches!(a, Action::ActivateAbility { object_id, targets, sacrifice, .. }
                    if *object_id == source && targets[..] == [obj(crab)] && *sacrifice == Some(fed))).expect("offered");
                g.act(who, &way);
            }
            _ => {
                g.cast_new(who, "Lightning Bolt", &[obj(if name == "Pitchburn Devils" { source } else { corpse })]);
                g.resolve_top();
                // "At the beginning of each end step, if a creature died this turn"
                while !matches!(g.state.awaiting_action, Some(AwaitingAction::ResolutionChoice { .. })) { g.do_nothing(); }
                assert_eq!(g.prompt().0, who);
                g.choose(obj(crab));
            }
        }
        assert_eq!(g.state.stack.len(), 1, "{}", g.log());
        let mut answers: Vec<(&str, PlayerId, ObjectId)> = shield.map(|s| (s, whose, crab)).into_iter().collect();
        match gone {
            "exiled first" => answers.insert(0, ("Swords to Plowshares", other(who), source)),
            "exiled last" => answers.push(("Swords to Plowshares", other(who), source)),
            _ => {}
        }
        for (answer, by, at) in answers {
            g.cast_new(by, answer, if answer == "Spare from Evil" { vec![] } else { vec![obj(at)] }.as_slice());
            g.resolve_top();
        }
        assert_eq!((g.state.stack.len(), g.zone(source) == Some(Zone::Battlefield)), (1, gone == "there"), "{}", g.log());
        g.resolve_top();
        let human = burns || name == "Avacynian Priest";
        let kept = match shield {
            None => false,
            Some("Spare from Evil") => !human,
            _ => whose != who,
        };
        let is = |g: &Game| g.state.get_object(crab).map(|o| (o.zone, o.damage_marked, o.tapped)).unwrap();
        let should = if kept { (Zone::Battlefield, 0, false) } else { match name {
            "Olivia Voldaren" => (Zone::Battlefield, 1, false),
            "Avacynian Priest" => (Zone::Battlefield, 0, true),
            "Reaper from the Abyss" => (Zone::Graveyard, 0, false),
            "Pitchburn Devils" => (Zone::Battlefield, 3, false),
            _ => (Zone::Battlefield, 2, false),
        } };
        assert_eq!(is(&g), should, "{name}, {gone}, {shield:?}\n{}", g.log());
        *did.borrow_mut().entry((name, kept)).or_default() += 1;
    });
    assert_eq!(did.borrow().len(), 6 * 2, "each does what it does and does nothing: {:?}", did.borrow());
}

// ------------------------------------------- 115.1e: equip targets, unsaid

/// CR 115.1e: "Some keyword abilities, such as equip [...], represent targeted
/// activated [...] abilities [...]. In those cases, the phrase 'target
/// [something]' appears in the rule for that keyword ability rather than in
/// the ability itself." The rule is 702.6a, "Attach this permanent to target
/// creature you control. Activate only as a sorcery." So equip has one target,
/// its controller's creature, which it is put on; and does nothing if that
/// target is not there, or is another's, as it resolves.
#[test]
fn every_equip_ability_targets_one_creature_of_its_controller_s_and_is_put_on_that_one() {
    let reg = cards();
    let printed = oracle();
    let all: Vec<String> = pool(&reg, |d| d.subtypes.iter().any(|s| s == "Equipment")).into_iter().map(|d| d.name).collect();
    assert_eq!(all.len(), 11);
    every("each of the 11 Equipment cards of the pool, either player's, on nothing or on a creature of either player's, with none to two \
           creatures of its controller's, one of them with hexproof, and none to two of the other player's, beside a land and an artifact \
           of each; each target it may have, which stays, is destroyed in response, or is the other player's as it resolves", |e| {
        let who = e.one(&[P0, P1]);
        let foe = other(who);
        let name = e.one(&all);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let mine: Vec<ObjectId> = ["Grizzly Bears", "Invisible Stalker"][..e.of(3)].iter().map(|n| g.put(n, who)).collect();
        let theirs: Vec<ObjectId> = ["Grizzly Bears", "Invisible Stalker"][..e.of(3)].iter().map(|n| g.put(n, foe)).collect();
        for p in [P0, P1] { g.put("Forest", p); g.put("Sol Ring", p); }
        let on = e.one(&[None, mine.last().copied(), theirs.first().copied()]);
        let equipment = g.put(&name, who);
        g.state.get_object_mut(equipment).unwrap().attached_to = on;
        // Demonmail Hauberk's cost is a creature sacrificed.
        let hauberk = name == "Demonmail Hauberk";
        assert_eq!(printed[&name].1.contains("Equip\u{2014}Sacrifice a creature"), hauberk);
        let food = hauberk.then(|| g.put("Walking Corpse", who));
        let blade = g.hand("Doom Blade", foe);
        let olivia = g.put("Olivia Voldaren", foe);
        g.start();
        g.mana(who, &[(ManaType::Colorless, 5)]);
        let ways: Vec<(ObjectId, Action)> = g.legal().actions.into_iter().filter_map(|a| match &a {
            Action::ActivateAbility { object_id, targets, sacrifice, .. } if *object_id == equipment && *sacrifice == food => {
                assert_eq!(targets.len(), 1, "it has one target");
                let Target::Object(t) = targets[0] else { panic!("{targets:?}") };
                Some((t, a))
            }
            _ => None,
        }).collect();
        let mut offered: Vec<ObjectId> = ways.iter().map(|w| w.0).collect();
        offered.sort();
        let mut want = mine.clone();
        want.extend(food);
        want.sort();
        assert_eq!(offered, want, "{name} may be put on\n{}", g.log());
        if ways.is_empty() { return; }
        let (target, way) = e.one(&ways);
        let then = e.one(&["it stays", "it is destroyed", "it is the other player's"]);
        g.act(who, &way);
        let entry = g.state.stack.last().cloned();
        assert!(matches!(&entry, Some(StackEntry::Ability { targets, .. }) if targets[..] == [obj(target)]), "{entry:?}");
        assert_eq!(g.attached(equipment), on.filter(|&c| Some(c) != food), "it is where it was until then");
        let hidden = g.on_battlefield(target) && g.has(target, Keyword::Hexproof);
        let mut there = g.on_battlefield(target);
        if then != "it stays" && there {
            // Hexproof keeps the other player's spells and abilities off it.
            if hidden {
                g.give_priority(foe);
                g.mana(foe, &[(ManaType::Black, 6), (ManaType::Red, 2)]);
                assert!(!g.casts(foe, blade).iter().any(|a| matches!(a, Action::CastSpell { targets, .. } if targets[..] == [obj(target)])));
            } else if then == "it is destroyed" {
                g.cast_paid(foe, blade, &[obj(target)]);
                g.resolve_top();
                assert!(!g.on_battlefield(target));
                there = false;
            } else {
                // Olivia makes it a Vampire, and takes it.
                g.mana(foe, &[(ManaType::Red, 2)]);
                g.activate(foe, olivia, 0, &[obj(target)]);
                g.resolve_top();
                g.mana(foe, &[(ManaType::Black, 5)]);
                g.activate(foe, olivia, 1, &[obj(target)]);
                g.resolve_top();
                assert_eq!(g.controller(target), foe);
                there = false;
            }
        }
        // Where it was, if that is there still.
        let was = on.filter(|&c| g.on_battlefield(c));
        g.resolve_top();
        assert_eq!(g.attached(equipment), if there { Some(target) } else { was }, "{name}: {then}\n{}", g.log());
        assert!(g.on_battlefield(equipment) && g.controller(equipment) == who);
    });
}

// ----------------------------------------------- 102.2: opponents

/// CR 102.2: "In a two-player game, a player's opponent is the other player."
/// Each card of the pool that says what an opponent is, has or controls, says
/// it of the player who does not control it, and of nobody else. Hexproof's
/// "your opponents" is of
/// [`every_source_that_is_gone_is_what_it_was_to_the_protection_of_its_target`]
/// and of two ranges of `card_semantics.rs`.
#[test]
fn every_opponent_a_card_speaks_of_is_the_other_player() {
    const SAY_IT: [&str; 8] = ["Bump in the Night", "Curiosity", "Hysterical Blindness", "Night Revelers", "One-Eyed Scarecrow",
        "Scourge of Geier Reach", "Tribute to Hunger", "Undead Alchemist"];
    let reg = cards();
    let mut said: Vec<String> = oracle().into_iter()
        .filter(|(n, (_, text))| reg.get_id_by_name(n).is_some() && text.replace("spells or abilities your opponents control", "").contains("opponent"))
        .map(|(n, _)| n).collect();
    said.sort();
    assert_eq!(said, SAY_IT);
    every("each of the eight cards of the pool that speak of an opponent, hexproof apart, either player's, in either's turn where it is \
           not cast as a sorcery, with none to two creatures with flying and as many Humans of each player's", |e| {
        let who = e.one(&[P0, P1]);
        let foe = other(who);
        let name = e.one(&SAY_IT);
        let sorcery = matches!(name, "Bump in the Night" | "Hysterical Blindness");
        let active = if sorcery { who } else { e.one(&[P0, P1]) };
        let n = [e.of(3), e.of(3)];
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let fliers = [P0, P1].map(|p| (0..n[at(p)]).map(|_| g.put("Chapel Geist", p)).collect::<Vec<_>>());
        let humans = [P0, P1].map(|p| (0..n[at(p)]).map(|_| g.put("Elite Inquisitor", p)).collect::<Vec<_>>());
        for p in [P0, P1] { g.library("Grizzly Bears", p, 5); }
        match name {
            "Bump in the Night" | "Tribute to Hunger" => {
                let spell = g.hand(name, who);
                g.start();
                g.give_priority(who);
                add_mana_for(&mut g.state, &reg, name, who);
                let at_whom: Vec<Target> = g.casts(who, spell).into_iter().map(|a| match a { Action::CastSpell { targets, .. } => targets[0].clone(), a => panic!("{a:?}") }).collect();
                assert_eq!(at_whom, [Target::Player(foe)], "target opponent");
                g.cast(who, spell, &[Target::Player(foe)]);
                g.resolve_top();
                g.first_answers();
                let there = |g: &Game, p: PlayerId| fliers[at(p)].iter().chain(&humans[at(p)]).filter(|&&c| g.on_battlefield(c)).count();
                assert_eq!(there(&g, who), 2 * n[at(who)]);
                if name == "Bump in the Night" { assert_eq!((g.life(who), g.life(foe), there(&g, foe)), (20, 17, 2 * n[at(foe)])); }
                else { assert_eq!((g.life(foe), there(&g, foe)), (20, (2 * n[at(foe)]).saturating_sub(1))); }
            }
            "Hysterical Blindness" | "One-Eyed Scarecrow" => {
                // -4/-0 for each creature, or -1/-0 for each that flies.
                if sorcery { let spell = g.hand(name, who); g.start(); g.cast_paid(who, spell, &[]); g.resolve_top(); } else { g.put(name, who); g.start(); }
                let (all, flying) = if sorcery { (-4, -4) } else { (0, -1) };
                for p in [P0, P1] {
                    let less = |n: i32| if p == foe { n } else { 0 };
                    for &c in &fliers[at(p)] { assert_eq!(g.pt(c), (2 + less(flying), 3), "{name} of p{}: p{}'s Geist", who.0, p.0); }
                    for &c in &humans[at(p)] { assert_eq!(g.pt(c), (2 + less(all), 2), "{name} of p{}: p{}'s Human", who.0, p.0); }
                }
            }
            "Night Revelers" | "Scourge of Geier Reach" => {
                let it = g.put(name, who);
                g.start();
                let they = n[at(foe)] as i32;
                if name == "Night Revelers" { assert_eq!(g.has(it, Keyword::Haste), they > 0, "{n:?}"); }
                else { assert_eq!(g.pt(it), (3 + 2 * they, 3 + 2 * they), "{n:?}"); }
            }
            "Curiosity" => {
                // Two damage to either player by the creature it is on: Skirsdag Cultist's.
                let cultist = g.put("Skirsdag Cultist", who);
                g.attach(name, who, cultist);
                g.start();
                let hurt = e.one(&[P0, P1]);
                g.give_priority(who);
                g.mana(who, &[(ManaType::Red, 1)]);
                let way = g.activations(cultist, 0).into_iter()
                    .find(|a| matches!(a, Action::ActivateAbility { targets, sacrifice, .. } if targets[..] == [Target::Player(hurt)] && *sacrifice != Some(cultist)));
                let Some(way) = way else { assert_eq!(n[at(who)], 0); return };
                g.act(who, &way);
                g.resolve_top();
                assert_eq!(g.life(hurt), 18);
                assert_eq!(g.triggers().len(), usize::from(hurt == foe), "damage to an opponent, and to nobody else\n{}", g.log());
            }
            _ => {
                // Undead Alchemist: a creature card milled by either player.
                g.put(name, who);
                let milled = e.one(&[P0, P1]);
                let twist = g.hand("Dream Twist", who);
                g.start();
                g.cast_paid(who, twist, &[Target::Player(milled)]);
                g.resolve_all();
                g.order_triggers();
                g.resolve_all();
                let zombies = if milled == foe { 3 } else { 0 };
                assert_eq!((g.tokens(who).len(), g.tokens(foe).len()), (zombies, 0), "{}", g.log());
                assert_eq!((g.cards_in(Zone::Exile, milled).len(), g.cards_in(Zone::Graveyard, milled).len()),
                    (zombies, 3 - zombies + usize::from(milled == who)));
            }
        }
    });
}

// ------------------------------------------- 104.4a: both at once

/// "Each player loses 3 life, then draws a card.", a card for a test: nothing
/// of the pool takes a player's last life, or their last card, and the other
/// player's in one event.
struct EvenHands;
impl mtg_engine::cards::CardBehavior for EvenHands {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Even Hands".into(),
            cost: Some(ManaCost::new(vec![ManaSymbol::Generic(1)])),
            card_types: vec![CardType::Instant],
            oracle_text: "Each player loses 3 life, then draws a card.".into(),
            ..Default::default()
        }
    }
    fn on_resolve(&self, state: &mut GameState, _: ObjectId, _: &[Target], registry: &CardRegistry) {
        for p in [state.active_player, state.opponent(state.active_player)] { state.lose_life(p, 3); }
        for p in [state.active_player, state.opponent(state.active_player)] { let _ = engine::draw_cards(state, p, 1, registry); }
    }
}

/// CR 104.4a: "If all the players remaining in a game lose simultaneously, the
/// game is a draw." And one who loses alone leaves the other the winner
/// (104.2a), at once (104.1): nobody is asked anything after it.
#[test]
fn every_way_two_players_can_lose_at_once_is_a_draw_and_one_alone_is_the_other_s_game() {
    let mut reg = registry();
    reg.register(Box::new(EvenHands));
    let reg = Rc::new(reg);
    every("each player with 1 to 4 life and none or one card in their library, the one or the other or both or neither to lose by either, \
           as \"Each player loses 3 life, then draws a card.\", a card for a test, resolves, cast by either player in either's turn", |e| {
        let (active, who) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
        let life = [1 + e.of(4), 1 + e.of(4)];
        let cards_left = [e.of(2), e.of(2)];
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        for p in [P0, P1] {
            g.state.get_player_mut(p).life = life[at(p)] as i32;
            g.library("Forest", p, cards_left[at(p)]);
        }
        let spell = g.hand("Even Hands", who);
        g.start();
        g.cast_paid(who, spell, &[]);
        g.resolve_top();
        let loses = [0, 1].map(|i| life[i] <= 3 || cards_left[i] == 0);
        let want = match loses { [true, true] => Some(GameResult::Draw), [true, false] => Some(GameResult::Winner(P1)),
            [false, true] => Some(GameResult::Winner(P0)), _ => None };
        assert_eq!(format!("{:?}", g.state.result), format!("{want:?}"), "{life:?} life and {cards_left:?} cards\n{}", g.log());
        let mut asked = 0;
        engine::resume_game_loop(&mut g.state, &reg, |_, _, _| { asked += 1; Action::AbandonGame });
        assert_eq!(asked, usize::from(want.is_none()), "a game that is over asks nobody anything");
    });
}

// ----------------------------- 111.6: a token is a creature, and is no card

/// CR 111.6: "A token is subject to anything that affects permanents in
/// general or that affects the token's card type or subtype. A token isn't a
/// card". Each card of the pool beside eight creatures that are cards, and
/// beside the same eight as tokens: it gives them the same size and
/// keywords, may have the same targets, does the same to them and triggers
/// on the same deaths, but where its text says "token" or "nontoken", or
/// counts the creature cards of a graveyard, to which a token that dies adds
/// none.
#[test]
fn every_text_that_says_creature_or_permanent_means_a_token_and_one_that_says_card_does_not() {
    const THERE: [&str; 4] = ["Grizzly Bears", "Walking Corpse", "Elite Inquisitor", "Geistcatcher's Rig"];
    let reg = cards();
    let printed = oracle();
    let all = pool(&reg, |_| true);
    let differ = std::cell::RefCell::new(BTreeMap::<String, &str>::new());
    let begin = |data: &CardData, who: PlayerId, tokens: bool| -> (Game, ObjectId, Vec<ObjectId>) {
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let eight: Vec<ObjectId> = [P0, P1].into_iter().flat_map(|p| THERE.map(|n| (p, n))).map(|(p, n)| g.put(n, p)).collect();
        for &c in &eight { g.state.get_object_mut(c).unwrap().is_token = tokens; }
        for p in [P0, P1] {
            g.library("Forest", p, 8);
            g.graveyard("Chapel Geist", p);
            g.put("Cobbled Wings", p);
        }
        let spell = [CardType::Instant, CardType::Sorcery].iter().any(|t| data.card_types.contains(t));
        let it = if spell { g.hand(&data.name, who) } else { g.put(&data.name, who) };
        if data.subtypes.iter().any(|s| s == "Aura") {
            if data.subtypes.iter().any(|s| s == "Curse") { g.state.get_object_mut(it).unwrap().attached_to_player = Some(other(who)); }
            else { g.state.get_object_mut(it).unwrap().attached_to = Some(eight[4 * at(who) + 1]); }
        }
        g.start();
        if data.oracle_text.contains("target attacking") { g.attack(&[eight[4 * at(who)]]); }
        if data.oracle_text.contains("ounter target spell") { g.cast_new(who, "Lightning Bolt", &[Target::Player(other(who))]); }
        (g, it, eight)
    };
    let looks = |g: &Game| g.state.objects_in_id_order().iter().filter(|o| o.zone == Zone::Battlefield).map(|o| {
        let keywords: Vec<Keyword> = [Keyword::Flying, Keyword::FirstStrike, Keyword::DoubleStrike, Keyword::Deathtouch, Keyword::Defender,
            Keyword::Haste, Keyword::Hexproof, Keyword::Indestructible, Keyword::Intimidate, Keyword::Lifelink, Keyword::Reach, Keyword::Trample,
            Keyword::Vigilance].into_iter().filter(|&k| g.has(o.id, k)).collect();
        format!("{:?} {:?} {keywords:?}", o.id, g.state.is_creature(o.id, &reg).then(|| g.pt(o.id)))
    }).collect::<Vec<_>>().join("\n");
    // What is left of it all, a card that died and a token that did alike gone.
    let left = |g: &Game, eight: &[ObjectId]| {
        let mut table = g.table();
        table.things.retain(|id, thing| thing.zone == Zone::Battlefield || !eight.contains(id));
        table
    };
    every(&format!("each of the {} cards of the pool, a permanent there or a spell in hand, of either player, beside four creatures of \
        each player's, a Bear, a Zombie, a Human and an artifact creature, all of them cards or all of them tokens: their size and \
        keywords, all that its player may do, what each cast of it and each use of its abilities leaves, and what the deaths of a \
        creature of each player's do", all.len()), |e| {
        let who = e.one(&[P0, P1]);
        let data = e.one(&all);
        let name = &data.name;
        let text = &printed[name].1;
        let (mut c, it, eight) = begin(&data, who, false);
        let (mut t, _, _) = begin(&data, who, true);
        c.rich(who);
        t.rich(who);
        let sees = looks(&c) != looks(&t);
        assert_eq!(sees, text.contains("Creature tokens"), "{name}: the sizes\n{}\n and\n{}", looks(&c), looks(&t));
        if sees { differ.borrow_mut().insert(name.clone(), "sizes"); }
        let (may, may_token) = (c.legal().actions, t.legal().actions);
        assert_eq!(may, may_token, "{name}: what may be done");
        for action in may.iter().filter(|a| matches!(a, Action::CastSpell { object_id, .. } | Action::ActivateAbility { object_id, .. }
            | Action::ActivateLoyaltyAbility { object_id, .. } if *object_id == it))
        {
            let done = [&c, &t].map(|g| {
                let mut g = g.clone();
                g.act(who, action);
                g.finish(1);
                g.resolve_top();
                while g.state.awaiting_action.is_some() { g.first_answers(); }
                left(&g, &eight)
            });
            assert_eq!(done[0], done[1], "{name}: {action:?}");
        }
        // A creature of each player's destroyed.
        let done = [&mut c, &mut t].map(|g| {
            for p in [P0, P1] {
                if !g.on_battlefield(eight[4 * at(p)]) { continue; }
                let blade = g.hand("Doom Blade", who);
                g.give_priority(who);
                g.mana(who, &[(ManaType::Black, 2)]);
                let Some(cast) = g.casts(who, blade).into_iter().find(|a| matches!(a, Action::CastSpell { targets, .. } if targets[..] == [obj(eight[4 * at(p)])]))
                    else { continue };
                g.act(who, &cast);
                g.resolve_top();
                g.first_answers();
                g.resolve_everything();
            }
            left(g, &eight)
        });
        let counts = text.contains("nontoken") || text.contains("the number of creature cards in your graveyard") && !text.contains("trample and get +X/+X");
        assert_eq!(done[0] != done[1], counts || sees, "{name}: once two have died\n{}", c.log());
        if counts { differ.borrow_mut().insert(name.clone(), "deaths"); }
    });
    println!("told apart: {:?}", differ.borrow());
}

// ------------------------------------------- 113.2: what an ability affects

/// CR 113.2: "Abilities can affect the objects they're on. They can also
/// affect other objects and/or players." The static abilities of the pool
/// that change a creature are fought out in `card_semantics.rs`; these four
/// say what a player may do or have done to them: "Creature spells you cast
/// cost {2} less to cast", "You may pay {0} rather than pay the mana cost for
/// Zombie creature spells you cast" and "You have hexproof" are of their
/// controller, "Activated abilities of artifacts can't be activated" of every
/// artifact, whoever's.
#[test]
fn every_static_ability_that_says_what_a_player_may_do_says_it_of_those_players_alone() {
    let reg = cards();
    every("none or one of each of Heartless Summoning, Rooftop Storm, Stony Silence and Witchbane Orb, each under either player; and each \
           player, in their main phase, with no mana, the colored mana of a creature's cost or all of it: whether they may cast a Zombie \
           and a creature that is none, activate an artifact's ability, and have themselves or the other player as a target", |e| {
        let who = e.one(&[P0, P1]);
        let foe = other(who);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let of = ["Heartless Summoning", "Rooftop Storm", "Stony Silence", "Witchbane Orb"].map(|name| {
            let whose = e.one(&[None, Some(P0), Some(P1)]);
            if let Some(p) = whose { g.put(name, p); }
            whose
        });
        let [summoning, storm, silence, orb] = of;
        let mana = e.of(3);
        let (zombie, bear, bolt) = (g.hand("Walking Corpse", who), g.hand("Grizzly Bears", who), g.hand("Lightning Bolt", who));
        let amulet = g.put("Traveler's Amulet", who);
        g.start();
        let may = |colored: ManaType, does: &dyn Fn(&Game) -> bool| {
            let mut g = g.clone();
            if mana > 0 { g.mana(who, &[(colored, 1)]); }
            if mana > 1 { g.mana(who, &[(ManaType::Colorless, 1)]); }
            does(&g)
        };
        // {1}{B} and {1}{G}, or {B} and {G}.
        let paid = mana == 2 || mana == 1 && summoning == Some(who);
        assert_eq!(may(ManaType::Black, &|g| !g.casts(who, zombie).is_empty()), paid || storm == Some(who), "p{}'s Zombie, {of:?}", who.0);
        assert_eq!(may(ManaType::Green, &|g| !g.casts(who, bear).is_empty()), paid, "p{}'s Bear, {of:?}", who.0);
        // "{1}, Sacrifice this artifact".
        assert_eq!(may(ManaType::Green, &|g| !g.activations(amulet, 0).is_empty()), mana > 0 && silence.is_none(), "p{}'s Amulet, {of:?}", who.0);
        let players: Vec<bool> = [who, foe].iter().map(|&p| may(ManaType::Red, &|g| g.casts(who, bolt).iter()
            .any(|a| matches!(a, Action::CastSpell { targets, .. } if targets[..] == [Target::Player(p)])))).collect();
        assert_eq!(players, [mana > 0, mana > 0 && orb != Some(foe)], "whom p{} may have as a target, {of:?}", who.0);
    });
}
