//! Ranges of rules the engine once departed from (Comprehensive Rules in
//! force, effective November 6, 2026): 104.3a, 118.12, 121.3, 514.3a, 603.3b,
//! 603.7b-c and 734.1-2. Each plays every combination of what its rule ranges
//! over through the engine's own game loop, as in `rules_in_force_3.rs`, and
//! prints the range and how many games that was (`common/every.rs`).

mod common;
#[path = "common/every.rs"]
mod every;

use common::*;
use every::every;
use mtg_engine::actions::{Action, CombatPrompt, ResolvedChoice, Target};
use mtg_engine::cards::{AdditionalCost, CardBehavior, CardData, CardRegistry, TargetRequirement};
use mtg_engine::engine::{self, Decklist, GameConfig, LegalActions};
use mtg_engine::events::LossReason;
use mtg_engine::state::{AwaitingAction, GameResult, ResolutionChoiceKind, StackEntry, TemporaryEffect};
use mtg_engine::triggers::{PendingTrigger, TriggerEvent, TriggerSource};
use mtg_engine::types::*;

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
    fn lands(&mut self, name: &str, who: PlayerId, n: usize) {
        for _ in 0..n { self.put(name, who); }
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
    fn holder(&self) -> PlayerId {
        assert!(self.state.awaiting_action.is_none(), "a prompt is open: {:?}", self.state.awaiting_action);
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
    fn activate(&mut self, who: PlayerId, source: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        let action = self.legal().actions.iter().find(|a| match a {
            Action::ActivateAbility { object_id, targets: t, .. }
            | Action::ActivateLoyaltyAbility { object_id, targets: t, .. } =>
                *object_id == source && t.as_slice() == targets,
            _ => false,
        }).cloned().unwrap_or_else(|| panic!("no ability of {} at {targets:?}; offered {:?}",
            self.state.obj_name(source), self.legal().actions));
        self.act(who, &action);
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
    /// The objects the open question offers.
    fn options(&self) -> Vec<ObjectId> {
        match self.prompt().1 {
            ResolutionChoiceKind::ChooseTarget { options, .. } => options.iter()
                .map(|t| match t { Target::Object(id) => *id, _ => panic!("{t:?}") }).collect(),
            ResolutionChoiceKind::ChooseCardFromHand { cards, .. } => cards,
            other => panic!("expected objects to choose from, got {other:?}"),
        }
    }
    fn choose(&mut self, target: ObjectId) {
        assert!(self.options().contains(&target), "{target:?} is not offered");
        self.answer(ResolvedChoice::ChosenTarget(Some(Target::Object(target))));
    }

    /// The cards of `who`'s hand.
    fn held(&self, who: PlayerId) -> Vec<ObjectId> {
        self.state.objects_in_zone(Zone::Hand, who).iter().map(|o| o.id).collect()
    }
    /// The triggered abilities on the stack, the first put there first.
    fn triggers(&self) -> Vec<&PendingTrigger> {
        self.state.stack.iter().filter_map(|e| match e { StackEntry::Trigger(t) => Some(t), _ => None }).collect()
    }
    /// Who is asked what now: what is open, the stack, and who has priority.
    fn asked(&self) -> String {
        format!("{:?}, turn {} {:?}, stack {:?}, priority {:?}\n{}", self.state.awaiting_action,
            self.state.turn_number, self.state.step, self.state.stack, self.state.priority_player, self.log())
    }
    /// On by one decision: priority passed, nothing declared, each blocker
    /// but the last assigned what `assigned` says of it.
    fn on(&mut self, assigned: &dyn Fn(ObjectId, u32) -> u32) {
        let active = self.state.active_player;
        match self.state.awaiting_action.clone() {
            None => self.pass(),
            Some(AwaitingAction::DeclareAttackers) => self.attack(&[]),
            Some(AwaitingAction::DeclareBlockers { .. }) => self.block(&[]),
            Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::AssignCombatDamage {
                blocker, min, lethal, options, .. }, .. }) =>
            {
                let i = (assigned(blocker, lethal) - min) as usize;
                self.act(active, &Action::ResolveChoice { choice: ResolvedChoice::ChosenIndex(i, options[i].clone()) });
            }
            other => panic!("on the way: {other:?}"),
        }
    }
    /// On until `there`, declaring nothing on the way.
    fn until(&mut self, what: &str, there: impl Fn(&Game) -> bool) {
        for _ in 0..200 {
            if there(self) { return; }
            assert!(!self.over(), "the game was over before {what}\n{}", self.log());
            self.on(&|_, lethal| lethal);
        }
        panic!("never {what}: {}", self.asked());
    }
    fn attack(&mut self, attackers: &[ObjectId]) {
        if self.state.step != Step::DeclareAttackers {
            self.until("the declare attackers step", |g| g.state.step == Step::DeclareAttackers);
        }
        let active = self.state.active_player;
        self.act(active, &Action::DeclareAttackers {
            attackers: attackers.iter().map(|&a| (a, other(active))).collect(), planeswalker_attacks: vec![] });
    }
    fn block(&mut self, blocks: &[(ObjectId, ObjectId)]) {
        if self.state.step != Step::DeclareBlockers {
            self.until("the declare blockers step", |g| g.state.step == Step::DeclareBlockers);
        }
        let defender = other(self.state.active_player);
        self.act(defender, &Action::DeclareBlockers { assignments: blocks.to_vec() });
    }

    fn zone(&self, id: ObjectId) -> Option<Zone> { self.state.get_object(id).map(|o| o.zone) }
    fn life(&self, who: PlayerId) -> i32 { self.state.get_player(who).life }
    fn log(&self) -> String {
        self.state.game_log.iter().rev().take(40).rev().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}

fn cards() -> std::rc::Rc<CardRegistry> { std::rc::Rc::new(registry()) }
fn obj(id: ObjectId) -> Target { Target::Object(id) }
fn other(p: PlayerId) -> PlayerId { if p == P0 { P1 } else { P0 } }

// ------------------------------------------ 118.12, 121.3: may, and if you do

/// CR 118.12: "The 'If [a player] [does, doesn't, or can't]' clause checks
/// whether the player chose to pay an optional cost or started to pay a
/// mandatory cost, regardless of what events actually occurred." CR 121.3: "If
/// there are no cards in a player's library and an effect offers that player
/// the choice to draw a card, that player can choose to do so."
///
/// Murder of Crows, "Whenever another creature dies, you may draw a card. If
/// you do, discard a card.": who says yes draws the top card if there is one,
/// and discards a card of their choice if they hold any, whether or not one
/// was drawn. Who drew from an empty library loses at the next check of
/// state-based actions (704.5b), after the discard, or has won at once in
/// place of the draw with Laboratory Maniac there. Who says no does nothing.
#[test]
fn every_murder_of_crows_draw_chosen_is_followed_by_the_discard_whatever_was_drawn() {
    let reg = cards();
    every("Murder of Crows under either player, on either player's turn, with none to two cards in the library and \
           none to three in hand, beside Laboratory Maniac and not; the draw taken and not; each card discarded", |e| {
        let (who, active) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
        let (library, held, maniac, says) = (e.of(3), e.of(4), e.yes(), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        g.put("Murder of Crows", who);
        if maniac { g.put("Laboratory Maniac", who); }
        let bears = g.put("Grizzly Bears", other(who));
        let bolt = g.hand("Lightning Bolt", active);
        g.lands("Mountain", active, 1);
        let deck = g.library("Forest", who, library);
        let mut hand: Vec<ObjectId> = (0..held).map(|_| g.hand("Walking Corpse", who)).collect();
        g.start();
        g.cast(active, bolt, &[obj(bears)]);
        g.resolve_all();
        assert!(matches!(g.prompt(), (p, ResolutionChoiceKind::YesNo { .. }) if p == who),
            "the draw is offered with {library} cards to draw: {}", g.asked());
        g.answer(ResolvedChoice::YesNoDecision(says));

        let wins = says && library == 0 && maniac;
        let loses = says && library == 0 && !maniac;
        if says && library > 0 { hand.push(deck[0]); }
        let mut discarded = None;
        if says && !wins && !hand.is_empty() {
            let pick = e.of(hand.len());
            if hand.len() > 1 {
                assert!(!g.over(), "the ability is not done resolving (704.3)");
                assert_eq!(g.prompt().0, who);
                let mut offered = g.options();
                offered.sort();
                let mut all = hand.clone();
                all.sort();
                assert_eq!(offered, all, "any card of the hand");
                g.answer(ResolvedChoice::ChosenCard(hand[pick]));
            }
            discarded = Some(hand[pick]);
        }
        assert_eq!((g.over(), g.winner()), match (wins, loses) {
            (true, _) => (true, Some(who)),
            (_, true) => (true, Some(other(who))),
            _ => (false, None),
        }, "{}", g.asked());
        for &c in &hand {
            assert_eq!(g.zone(c), Some(if Some(c) == discarded { Zone::Graveyard } else { Zone::Hand }), "{}", g.log());
        }
        assert_eq!(g.state.get_player(who).library_order, deck[usize::from(says && library > 0)..]);
        assert_eq!((g.life(P0), g.life(P1)), (20, 20));
    });
}

/// CR 118.12, of "you may pay {2}{B}{B}. If you do, transform this creature":
/// Screeching Bat and Stalking Vampire at their controller's upkeep. They are
/// asked if they can pay (118.3: with four Swamps), and it transforms if they
/// say they do, for exactly four of the Swamps.
#[test]
fn every_screeching_bat_transforms_exactly_when_its_controller_pays() {
    let reg = cards();
    every("Screeching Bat and Stalking Vampire under either player, with none to six Swamps; paid for and not", |e| {
        let (who, back, swamps) = (e.one(&[P0, P1]), e.yes(), e.of(7));
        let mut g = Game::new(&reg, Step::EndStep, other(who));
        let bat = g.put("Screeching Bat", who);
        if back { mtg_engine::cards::helpers::apply_transform(&mut g.state, bat, &g.reg.clone()); }
        g.lands("Swamp", who, swamps);
        g.library("Forest", who, 2);
        g.start();
        g.until("the Bat's ability is on the stack", |g| !g.state.stack.is_empty());
        assert_eq!((g.state.step, g.state.active_player, g.triggers().len()), (Step::Upkeep, who, 1));
        g.resolve_top();
        let mut paid = false;
        if swamps >= 4 {
            assert!(matches!(g.prompt(), (p, ResolutionChoiceKind::YesNo { .. } | ResolutionChoiceKind::PayOrNot { .. }) if p == who),
                "{}", g.asked());
            paid = e.yes();
            g.answer(ResolvedChoice::YesNoDecision(paid));
        }
        assert!(g.state.awaiting_action.is_none(), "{}", g.asked());
        let tapped = g.state.objects_in_zone(Zone::Battlefield, who).iter().filter(|o| o.tapped).count();
        assert_eq!((g.state.get_object(bat).unwrap().is_transformed, tapped), (back != paid, if paid { 4 } else { 0 }), "{}", g.log());
    });
}

/// CR 118.12, of a cost that is not optional: Garruk, the Veil-Cursed's
/// "Sacrifice a creature. If you do, search your library for a creature
/// card, reveal it, put it into your hand, then shuffle." With no creature
/// nothing is sacrificed, searched or shuffled; with any, one is, of their
/// choice, and the search follows, whether or not there is a creature card to
/// find, and whether or not they find one that is (701.19b).
#[test]
fn every_garruk_sacrifice_is_followed_by_the_search_and_none_by_none() {
    let reg = cards();
    every("Garruk, the Veil-Cursed under either player, with none to three creatures of theirs and one of the other \
           player's; none to two creature cards in a library of three; each creature sacrificed; each card found, and none", |e| {
        let (who, mine, found) = (e.one(&[P0, P1]), e.of(4), e.of(3));
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let garruk = g.put("Garruk Relentless", who);
        mtg_engine::cards::helpers::apply_transform(&mut g.state, garruk, &g.reg.clone());
        set_loyalty(&mut g.state, garruk, 2);
        let creatures: Vec<ObjectId> = (0..mine).map(|_| g.put("Grizzly Bears", who)).collect();
        let theirs = g.put("Grizzly Bears", other(who));
        // Two different cards: of two alike the search offers one.
        for creature in &["Walking Corpse", "Village Cannibals"][..found] { g.library(creature, who, 1); }
        g.library("Forest", who, 3 - found);
        g.start();
        let order = g.state.get_player(who).library_order.clone();
        let minus = g.legal().actions.iter().find(|a| matches!(a,
            Action::ActivateLoyaltyAbility { object_id, ability_index: 11, .. } if *object_id == garruk)).expect("-1").clone();
        g.act(who, &minus);
        g.resolve_top();
        let mut gone = None;
        if mine > 0 {
            let pick = e.of(mine);
            if mine > 1 {
                assert_eq!((g.prompt().0, g.options()), (who, creatures.clone()));
                g.choose(creatures[pick]);
            }
            gone = Some(creatures[pick]);
        }
        let mut hand = Vec::new();
        if mine > 0 && found > 0 {
            let (p, ResolutionChoiceKind::ChooseFromLibrary { options, .. }) = g.prompt() else { panic!("{}", g.asked()) };
            assert_eq!((p, options.len()), (who, found), "the creature cards of the library: {}", g.asked());
            let pick = e.of(found + 1);
            g.answer(options.get(pick).map_or(ResolvedChoice::ChosenTarget(None), |&c| ResolvedChoice::ChosenCard(c)));
            hand.extend(options.get(pick).copied());
        }
        assert!(g.state.awaiting_action.is_none(), "{}", g.asked());
        for &c in creatures.iter().chain([&theirs]) {
            assert_eq!(g.zone(c), Some(if Some(c) == gone { Zone::Graveyard } else { Zone::Battlefield }), "{}", g.log());
        }
        assert_eq!(g.held(who), hand, "{}", g.log());
        let left = &g.state.get_player(who).library_order;
        assert_eq!(left.len(), 3 - hand.len());
        assert!(mine > 0 || *left == order, "nothing was sacrificed, and the library is not touched");
        assert_eq!(counters_of(&g.state, garruk, CounterType::Loyalty), 1);
    });
}

/// CR 118.12, of a cost that is another player's: Mirror-Mad Phantasm's "This
/// creature's owner shuffles it into their library. If that player does,
/// they reveal cards from the top of that library until a card named
/// Mirror-Mad Phantasm is revealed. The player puts that card onto the
/// battlefield and all other cards revealed this way into their graveyard."
/// Gone in response, it is not shuffled away, and nothing is revealed; the
/// library is shuffled all the same (701.24c). A token is shuffled away and ceases to exist (111.7), and the cards are
/// revealed all the same, all of them.
#[test]
fn every_phantasm_shuffled_away_has_the_cards_revealed_and_none_that_is_gone() {
    let reg = cards();
    every("Mirror-Mad Phantasm, a card and a token, of either player, over none to four Forests; \
           destroyed in response to its ability and not", |e| {
        let (who, token, library, gone) = (e.one(&[P0, P1]), e.yes(), e.of(5), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let phantasm = g.put("Mirror-Mad Phantasm", who);
        g.state.get_object_mut(phantasm).unwrap().is_token = token;
        g.lands("Island", who, 2);
        let deck = g.library("Forest", who, library);
        let bolt = g.hand("Lightning Bolt", other(who));
        g.lands("Mountain", other(who), 1);
        g.start();
        g.activate(who, phantasm, &[]);
        if gone {
            g.cast(other(who), bolt, &[obj(phantasm)]);
            g.resolve_top();
        }
        g.resolve_top();
        assert!(g.state.awaiting_action.is_none() && g.state.stack.is_empty(), "{}", g.asked());
        let left = g.state.get_player(who).library_order.clone();
        let milled = deck.iter().filter(|&&c| g.zone(c) == Some(Zone::Graveyard)).count();
        assert_eq!(left.len() + milled, library, "{}", g.log());
        if gone {
            assert_eq!(milled, 0, "it was not shuffled away, and nothing is revealed: {}", g.log());
            assert_eq!(g.zone(phantasm), if token { None } else { Some(Zone::Graveyard) });
        } else if token {
            assert_eq!((milled, g.zone(phantasm)), (library, None), "{}", g.log());
        } else {
            assert_eq!(g.zone(phantasm), Some(Zone::Battlefield), "{}", g.log());
            assert!(left.iter().all(|c| deck.contains(c)));
        }
    });
}

/// CR 118.12a: "[Do something] unless [a player does something else]" is a
/// may, and "if [that player doesn't]". Frightful Delusion: "Counter target
/// spell unless its controller pays {1}. That player discards a card.": the
/// spell is countered exactly when they do not pay, and they discard either
/// way.
#[test]
fn every_frightful_delusion_counters_what_is_not_paid_for_and_they_discard() {
    let reg = cards();
    every("Frightful Delusion at a creature spell of either player, with none or one Forest left to pay with and \
           none to three cards in hand; said to be paid for and not; each card discarded", |e| {
        let (who, spare, held) = (e.one(&[P0, P1]), e.of(2), e.of(4));
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let bears = g.hand("Grizzly Bears", who);
        g.lands("Forest", who, 2 + spare);
        let hand: Vec<ObjectId> = (0..held).map(|_| g.hand("Walking Corpse", who)).collect();
        let delusion = g.hand("Frightful Delusion", other(who));
        g.lands("Island", other(who), 3);
        g.start();
        g.cast(who, bears, &[]);
        g.cast(other(who), delusion, &[obj(bears)]);
        g.resolve_top();
        assert!(matches!(g.prompt(), (p, ResolutionChoiceKind::PayOrNot { .. }) if p == who), "{}", g.asked());
        let mut paid = e.yes();
        g.answer(ResolvedChoice::PayDecision(paid));
        if paid && spare == 0 {
            // Nothing to pay with is no payment (118.3): they are asked still.
            assert!(matches!(g.prompt(), (p, ResolutionChoiceKind::PayOrNot { .. }) if p == who), "{}", g.asked());
            assert_eq!(g.held(who).len(), held, "and nothing has come of it");
            paid = false;
            g.answer(ResolvedChoice::PayDecision(false));
        }
        let mut gone = None;
        if held > 0 {
            let pick = e.of(held);
            if held > 1 {
                assert_eq!((g.prompt().0, g.options()), (who, hand.clone()));
                g.answer(ResolvedChoice::ChosenCard(hand[pick]));
            }
            gone = Some(hand[pick]);
        }
        assert!(g.state.awaiting_action.is_none(), "{}", g.asked());
        for &c in &hand {
            assert_eq!(g.zone(c), Some(if Some(c) == gone { Zone::Graveyard } else { Zone::Hand }), "{}", g.log());
        }
        assert_eq!(g.zone(bears), Some(if paid { Zone::Stack } else { Zone::Graveyard }), "{}", g.log());
        let untapped = g.state.objects_in_zone(Zone::Battlefield, who).iter().filter(|o| !o.tapped).count();
        assert_eq!(untapped, spare - usize::from(paid));
    });
}

// -------------------------------------- 514.3a: what waits in the cleanup step

/// "When this creature has power 1 or less, put a +1/+1 counter on it and
/// draw a card." No card of the pool has an ability that can trigger in the
/// cleanup step but for a creature dying there: this one does as an effect
/// that raised its power ends.
struct Waning;

impl CardBehavior for Waning {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Waning Watcher".into(),
            card_types: vec![CardType::Creature],
            power: Some(1),
            toughness: Some(3),
            oracle_text: "When this creature has power 1 or less, put a +1/+1 counter on it and draw a card.".into(),
            ..Default::default()
        }
    }
    fn state_trigger_condition(&self, state: &GameState, id: ObjectId, registry: &CardRegistry) -> bool {
        state.effective_power(id, registry).is_some_and(|p| p <= 1)
    }
    fn state_trigger_description(&self) -> String { "put a +1/+1 counter on this creature and draw a card".into() }
    fn on_state_trigger(&self, state: &mut GameState, id: ObjectId, registry: &CardRegistry) {
        let who = state.get_object(id).unwrap().controller;
        state.add_counters(id, CounterType::PlusOnePlusOne, 1);
        let _ = engine::draw_cards(state, who, 1, registry);
    }
}

/// What a player's Watcher has in store for the cleanup step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Waits {
    Nothing,
    /// The effect that raised its power ends (514.2), and it triggers.
    AsTheEffectEnds,
    /// It has triggered by the time the discard is made (514.1), as an
    /// ability would that triggers on a discard.
    AsTheDiscardIsMade,
}

/// CR 514.3a: "At this point, the game checks to see if any state-based
/// actions would be performed and/or any triggered abilities are waiting to
/// be put onto the stack (including those that trigger 'at the beginning of
/// the next cleanup step'). If so, those state-based actions are performed,
/// then those triggered abilities are put on the stack, then the active player
/// gets priority. Players may cast spells and activate abilities. Once the
/// stack is empty and all players pass in succession, another cleanup step
/// begins." And 514.3: otherwise "no player receives priority".
///
/// The abilities are those of a made-up card, the active player's below the
/// other's (603.3b), each drawing a card: the second cleanup step has the
/// active player discard down to seven again (514.1).
#[test]
fn every_ability_that_waits_in_the_cleanup_step_gives_priority_and_another_cleanup_step() {
    let mut reg = registry();
    reg.register(Box::new(Waning));
    let reg = std::rc::Rc::new(reg);
    every("a cleanup step of either player's turn, with five to nine cards in their hand; an ability of theirs, one of \
           the other player's, both and neither, triggered as an effect ends or by the time the discard is made; a \
           creature dying as an effect ends and not", |e| {
        let (active, hand) = (e.one(&[P0, P1]), e.number(5..=9) as usize);
        let kinds = [Waits::Nothing, Waits::AsTheEffectEnds, Waits::AsTheDiscardIsMade];
        let kinds = if hand > 7 { &kinds[..] } else { &kinds[..2] };
        // The players' in the order they are put on the stack, the board's in either.
        let waits = [(active, e.one(kinds)), (other(active), e.one(kinds))];
        let dies = e.yes();
        let mut g = Game::new(&reg, Step::EndStep, active);
        let watcher = |g: &mut Game, who: PlayerId| {
            let id = g.put("Waning Watcher", who);
            g.state.add_counters(id, CounterType::PlusOnePlusOne, 1);
            id
        };
        let mut watchers = [None; 2];
        for (k, &(who, waits)) in waits.iter().enumerate().rev() {
            if waits == Waits::Nothing { continue; }
            let id = watcher(&mut g, who);
            if waits == Waits::AsTheEffectEnds {
                g.state.get_object_mut(id).unwrap().counters.clear();
                g.state.until_end_of_turn.push(TemporaryEffect::ModifyPT { target: id, power_mod: 1, toughness_mod: 0 });
            }
            watchers[k] = Some(id);
        }
        let bears = g.put("Grizzly Bears", active);
        if dies {
            g.state.get_object_mut(bears).unwrap().counters.insert(CounterType::MinusOneMinusOne, 2);
            g.state.until_end_of_turn.push(TemporaryEffect::ModifyPT { target: bears, power_mod: 2, toughness_mod: 2 });
        }
        for _ in 0..hand { g.hand("Forest", active); }
        for p in [P0, P1] { g.library("Forest", p, 5); }
        g.start();
        g.until("the turn's last question", |g| g.state.step != Step::EndStep);

        let mut held = [hand, 0];
        if hand > 7 {
            assert_eq!(g.state.step, Step::Cleanup);
            assert!(matches!(g.state.awaiting_action, Some(AwaitingAction::DiscardToHandSize { player, discard_count })
                if player == active && discard_count == hand - 7), "{}", g.asked());
            for (k, &(who, waits)) in waits.iter().enumerate() {
                if waits != Waits::AsTheDiscardIsMade { continue; }
                let id = watchers[k].unwrap();
                g.state.get_object_mut(id).unwrap().state_trigger_on_stack = true;
                g.state.pending_triggers.push(PendingTrigger::new(TriggerSource::new(
                    id, g.reg.get_id_by_name("Waning Watcher").unwrap(), who, Waning.state_trigger_description()),
                    TriggerEvent::StateTriggered));
            }
            let discarded = g.held(active)[..hand - 7].to_vec();
            g.act(active, &Action::DiscardCards { cards: discarded });
            held[0] = 7;
        }

        let on_the_stack: Vec<ObjectId> = watchers.iter().copied().flatten().collect();
        if dies || !on_the_stack.is_empty() {
            assert_eq!((g.state.turn_number, g.state.step), (1, Step::Cleanup), "{}", g.asked());
            assert_eq!(g.zone(bears), Some(if dies { Zone::Graveyard } else { Zone::Battlefield }));
            assert_eq!(g.triggers().iter().map(|t| t.source.id).collect::<Vec<_>>(), on_the_stack, "{}", g.asked());
            assert_eq!(g.holder(), active, "the active player gets priority");
            g.resolve_all();
            for (k, w) in watchers.iter().enumerate() {
                held[k] += usize::from(w.is_some());
            }
            assert_eq!((g.state.turn_number, g.state.step, g.holder()), (1, Step::Cleanup, active));
            g.pass();
            g.pass();
            if held[0] > 7 {
                assert_eq!((g.state.turn_number, g.state.step), (1, Step::Cleanup), "another cleanup step begins");
                assert!(matches!(g.state.awaiting_action, Some(AwaitingAction::DiscardToHandSize { player, discard_count })
                    if player == active && discard_count == held[0] - 7), "{}", g.asked());
                let discarded = g.held(active)[..held[0] - 7].to_vec();
                g.act(active, &Action::DiscardCards { cards: discarded });
                held[0] = 7;
            }
        }
        // Nothing waits: "no player receives priority", and the next turn begins.
        assert_eq!((g.state.turn_number, g.state.active_player), (2, other(active)), "{}", g.asked());
        assert!(g.state.stack.is_empty());
        assert_eq!([g.held(active).len(), g.held(other(active)).len()], held);
        assert_eq!(g.zone(bears), Some(if dies { Zone::Graveyard } else { Zone::Battlefield }));
    });
}

// ------------------------------- 603.7, 603.7b, 603.7c: the Angels' exile

/// CR 603.7b: "A delayed triggered ability will trigger only once—the next
/// time its trigger event occurs—unless it has a stated duration". CR 603.7c:
/// "A delayed triggered ability that refers to a particular object still
/// affects it even if the object changes characteristics. However, if that
/// object is no longer in the zone it's expected to be in at the time the
/// delayed triggered ability resolves, the ability won't affect it."
///
/// Geist of Saint Traft: "Whenever Geist of Saint Traft attacks, create a 4/4
/// white Angel creature token with flying that's tapped and attacking. Exile
/// that token at end of combat." Parallel Lives has the one ability create
/// two, or four, and by the ruling of 2020-08-07 they "are exiled at end of
/// combat": by one ability, which goes on the stack once.
#[test]
fn every_geist_has_one_ability_exile_every_angel_it_made_that_is_still_there() {
    let reg = cards();
    every("Geist of Saint Traft of either player attacking under none to two Parallel Lives of theirs, one of the other \
           player's there and not; each Angel left as it is, destroyed, or under the other player's control by the \
           end of combat; Geist himself there or gone by then", |e| {
        let (who, lives, theirs, gone) = (e.one(&[P0, P1]), e.of(3), e.yes(), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let geist = g.put("Geist of Saint Traft", who);
        for _ in 0..lives { g.put("Parallel Lives", who); }
        if theirs { g.put("Parallel Lives", other(who)); }
        // Another Angel of theirs, and of their opponent's, which no effect says to exile.
        let bystanders = [who, other(who)].map(|p| g.state.create_token_with_subtypes("", p, 4, 4,
            vec![Color::White], vec![CardType::Creature], vec![Keyword::Flying], vec!["Angel".into()], &g.reg.clone())[0]);
        for p in [P0, P1] {
            g.library("Forest", p, 5);
            g.state.get_player_mut(p).life = 100;
        }
        g.start();

        // Twice, a turn of each player's apart: each combat's Angels are its own ability's.
        for turn in [1, 3] {
            g.until("Geist may attack", |g| g.state.turn_number == turn && g.state.step == Step::DeclareAttackers);
            let before = g.state.objects_in_id_order().iter().map(|o| o.id).max().unwrap();
            g.attack(&[geist]);
            g.resolve_top();
            let angels: Vec<ObjectId> = g.state.objects_in_id_order().iter().filter(|o| o.id > before).map(|o| o.id).collect();
            assert_eq!(angels.len(), 1 << lives, "{}", g.log());
            assert!(angels.iter().all(|&a| g.state.name_of(a, &g.reg) == "Angel Token"
                && g.state.get_object(a).is_some_and(|o| o.is_token && o.tapped && o.controller == who)));

            // What has become of each by then. Done to the board directly, as
            // the spells that would do it are many; what the rule asks is
            // where each is when the ability resolves.
            let reg = g.reg.clone();
            let mut there = angels.clone();
            let last = turn == 3 || gone;
            for &a in &angels {
                match if turn == 1 { e.of(3) } else { 0 } {
                    0 => {}
                    1 => {
                        g.state.move_object(a, Zone::Graveyard, &reg);
                        there.retain(|&x| x != a);
                    }
                    _ => g.state.change_control(a, other(who)),
                }
            }
            if gone { g.state.move_object(geist, Zone::Graveyard, &reg); }
            let life = [who, other(who)].map(|p| g.life(p));

            g.until("the end of combat", |g| g.state.step == Step::EndCombat);
            let [t] = g.triggers()[..] else { panic!("one ability, however many Angels: {}", g.asked()) };
            assert!(matches!(&t.event, TriggerEvent::DelayedTokenExile { tokens } if *tokens == angels), "{t:?}");
            assert_eq!((t.source.id, t.source.controller, g.state.stack.len(), g.holder()), (geist, who, 1, who));
            assert!(there.iter().all(|&a| g.zone(a) == Some(Zone::Battlefield)), "and they are there until it resolves");
            g.resolve_top();
            assert!(angels.iter().all(|&a| g.zone(a).is_none_or(|z| z != Zone::Battlefield)), "{}", g.asked());
            assert_eq!((g.state.step, g.state.stack.len(), g.holder()), (Step::EndCombat, 0, who), "it does not trigger again");
            assert_eq!(g.life(who), life[0], "nobody was blocked or blocks");
            assert!(bystanders.iter().all(|&a| g.zone(a) == Some(Zone::Battlefield)), "no other Angel is exiled");
            assert_eq!(g.zone(geist), Some(if gone { Zone::Graveyard } else { Zone::Battlefield }));
            if last { break; }
        }
        g.until("the turn is over", |g| g.state.step == Step::Upkeep);
        assert!(g.triggers().is_empty());
    });
}

/// A game saved while each Angel had an ability of its own holds one entry,
/// or one trigger, for each, with its one token as `target_id`. Such a save
/// loads, before the end of combat and with the abilities on the stack, and
/// the Angels are exiled.
#[test]
fn a_save_with_an_exile_for_each_angel_still_exiles_each() {
    /// Each delayed exile in `saved` split into one for each of its tokens, as
    /// the older format has them.
    fn split(list: &mut serde_json::Value, exile: &dyn Fn(&mut serde_json::Value) -> Option<&mut serde_json::Map<String, serde_json::Value>>) -> usize {
        let list = list.as_array_mut().unwrap();
        let mut out = Vec::new();
        for mut each in std::mem::take(list) {
            let Some(tokens) = exile(&mut each).and_then(|e| e.remove("tokens")) else { out.push(each); continue };
            for id in tokens.as_array().unwrap() {
                let mut one = each.clone();
                exile(&mut one).unwrap().insert("target_id".into(), id.clone());
                out.push(one);
            }
        }
        *list = out;
        list.len()
    }
    let reg = cards();
    let mut g = Game::new(&reg, Step::PrecombatMain, P0);
    let geist = g.put("Geist of Saint Traft", P0);
    g.put("Parallel Lives", P0);
    g.start();
    g.attack(&[geist]);
    g.resolve_top();
    let waiting = g.clone();
    g.until("the end of combat", |g| g.state.step == Step::EndCombat);
    for (what, mut at) in [("waiting", waiting), ("on the stack", g)] {
        let mut saved = serde_json::to_value(&at.state).unwrap();
        let n = split(&mut saved["end_of_combat_exiles"], &|e| e.as_object_mut())
            + split(&mut saved["stack"], &|e| e.get_mut("Trigger")?.get_mut("event")?.get_mut("DelayedTokenExile")?.as_object_mut());
        assert_eq!(n, 2, "{what}: one for each Angel");
        at.state = serde_json::from_value(saved).unwrap_or_else(|e| panic!("{what}: {e}"));
        at.state.observe_every_submit = true; // the harness's own, not saved
        let angels = |g: &Game| g.state.objects_in_zone(Zone::Battlefield, P0).iter().filter(|o| o.is_token).count();
        assert_eq!(angels(&at), 2);
        while at.state.step != Step::PostcombatMain {
            // Two triggers for two objects, as the save has them, are ordered.
            if matches!(at.state.awaiting_action, Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseTriggerOrder { .. }, .. })) {
                at.answer(ResolvedChoice::ChosenOrder(vec![0, 1]));
            } else {
                at.on(&|_, lethal| lethal);
            }
        }
        assert_eq!(angels(&at), 0, "{what}\n{}", at.log());
    }
}
