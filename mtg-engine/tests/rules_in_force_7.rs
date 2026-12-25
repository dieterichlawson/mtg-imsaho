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
use mtg_engine::actions::{Action, CombatPrompt, ResolvedChoice, SetPromptKind, Target};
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
/// choice, and the search follows and shuffles, whether or not there is a
/// creature card to find, and whether or not they find one that is (701.23b).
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
        let random = g.state.rng_state;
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
        assert_eq!(g.state.rng_state != random, mine > 0, "searched and shuffled, or neither\n{}", g.log());
        assert_eq!(counters_of(&g.state, garruk, CounterType::Loyalty), 1);
    });
}

/// CR 118.12, of a cost that is another player's: Mirror-Mad Phantasm's "This
/// creature's owner shuffles it into their library. If that player does,
/// they reveal cards from the top of that library until a card named
/// Mirror-Mad Phantasm is revealed. The player puts that card onto the
/// battlefield and all other cards revealed this way into their graveyard."
/// Gone in response, it is not shuffled away, and nothing is revealed; the
/// library is shuffled all the same (701.24c). A token is shuffled away and
/// ceases to exist (111.7), and the cards are revealed all the same, all of
/// them. How many cards lie over the Phantasm is the shuffle's to say, so a
/// card is played from many states of the random numbers, and from none to all
/// of them have to come up.
#[test]
fn every_phantasm_shuffled_away_has_the_cards_revealed_and_none_that_is_gone() {
    let reg = cards();
    let over = std::cell::RefCell::new(std::collections::BTreeSet::new());
    every("Mirror-Mad Phantasm, a card and a token, of either player, over none to four Forests; destroyed in response to \
           its ability and not; a card that is shuffled in, from twenty states of the random numbers", |e| {
        let (who, token, library, gone) = (e.one(&[P0, P1]), e.yes(), e.of(5), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        if !token && !gone { g.state.rng_state = u64::try_from(e.of(20)).unwrap() * 1_000_003; }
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
        let graveyard = g.state.get_player(who).graveyard_order.clone();
        let milled = deck.iter().filter(|&&c| g.zone(c) == Some(Zone::Graveyard)).count();
        assert_eq!(left.len() + milled, library, "{}", g.log());
        if gone {
            assert_eq!(milled, 0, "it was not shuffled away, and nothing is revealed: {}", g.log());
            assert_eq!(g.zone(phantasm), if token { None } else { Some(Zone::Graveyard) });
        } else if token {
            assert_eq!((milled, g.zone(phantasm)), (library, None), "{}", g.log());
        } else {
            assert_eq!(g.zone(phantasm), Some(Zone::Battlefield), "{}", g.log());
            assert!(left.iter().chain(&graveyard).all(|c| deck.contains(c)));
            over.borrow_mut().insert((library, milled));
        }
    });
    let all = (0..5).flat_map(|library| (0..=library).map(move |milled| (library, milled)));
    assert_eq!(over.into_inner(), all.collect(), "none, some and all of the cards lay over it");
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
/// two, or four, and by the ruling of 2020-08-07 "both are exiled at end of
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

// ------------------------------ 603.3b: the order of one ability's triggers

/// The object the event of a triggered ability is about.
fn about(t: &PendingTrigger) -> ObjectId {
    match &t.event {
        TriggerEvent::CreatureDied { dead } => dead.id,
        TriggerEvent::CreatureEntered { entered: id, .. }
        | TriggerEvent::AnyCombatDamageToPlayer { dealer: id, .. }
        | TriggerEvent::CombatDamageToCreature { damaged_creature: id, .. }
        | TriggerEvent::BecomesBlocked { blocker_id: id }
        | TriggerEvent::CreatureCardMilled { milled_object: id, .. } => *id,
        other => panic!("{other:?}"),
    }
}

/// A game in which `name`, `who`'s, has an ability that has just triggered
/// once for each of `n` objects at the same time, on the turn of `active`:
/// nothing has been answered or done since. And the objects.
fn set_off_by_many(reg: &std::rc::Rc<CardRegistry>, name: &str, who: PlayerId, active: PlayerId, n: usize) -> (Game, Vec<ObjectId>) {
    let mut g = Game::new(reg, Step::PrecombatMain, active);
    let defender = other(active);
    let ready = |g: &Game| matches!(g.state.awaiting_action, Some(AwaitingAction::ResolutionChoice {
        choice: ResolutionChoiceKind::ChooseTriggerOrder { .. }, .. })) || !g.triggers().is_empty();
    // Blockers of toughness one, two and three, for what deals them damage.
    let blockers = ["Selfless Cathar", "Walking Corpse", "Riot Devils"];
    let source = if name == "Curse of Stalked Prey" {
        attach_curse_to_player(&mut g.state, reg, name, who, defender)
    } else {
        g.put(name, who)
    };
    let objects: Vec<ObjectId>;
    match name {
        "Rakish Heir" | "Curse of Stalked Prey" => {
            objects = (0..n).map(|_| g.put("Vampire Interloper", active)).collect();
            g.start();
            g.attack(&objects);
        }
        "Undead Alchemist" => {
            let mut deck = g.library("Grizzly Bears", other(who), n);
            deck.truncate(n);
            objects = deck;
            g.library("Forest", other(who), 5 - n);
            let twist = g.hand("Dream Twist", active);
            g.lands("Island", active, 1);
            g.start();
            g.cast(active, twist, &[Target::Player(other(who))]);
            g.resolve_top();
        }
        "Abattoir Ghoul" | "Creepy Doll" => {
            // Damage enough to deal each blocker its own.
            let each = if name == "Creepy Doll" { n as u32 } else { [0, 1, 3, 6][n] };
            g.state.add_counters(source, CounterType::PlusOnePlusOne, each);
            objects = (0..n).map(|k| g.put(if name == "Creepy Doll" { "Riot Devils" } else { blockers[k] }, defender)).collect();
            g.start();
            g.attack(&[source]);
            g.block(&objects.iter().map(|&b| (b, source)).collect::<Vec<_>>());
        }
        "Ashmouth Hound" => {
            objects = (0..n).map(|_| g.put("Riot Devils", defender)).collect();
            g.start();
            g.attack(&[source]);
            g.block(&objects.iter().map(|&b| (b, source)).collect::<Vec<_>>());
        }
        "Wooden Stake" => {
            let bears = g.put("Grizzly Bears", active);
            g.state.get_object_mut(source).unwrap().attached_to = Some(bears);
            objects = ["Markov Patrician", "Bloodcrazed Neonate", "Rakish Heir"][..n].iter().map(|c| g.put(c, defender)).collect();
            g.start();
            g.attack(&[bears]);
            g.block(&objects.iter().map(|&b| (b, bears)).collect::<Vec<_>>());
        }
        other => panic!("{other}"),
    }
    while !ready(&g) {
        assert!(g.state.turn_number == 1 && !g.over(), "{name} never triggered: {}", g.asked());
        let one = name == "Creepy Doll";
        g.on(&|_, lethal| if one { 1 } else { lethal });
    }
    (g, objects)
}

/// That what `name`'s ability does is done of `done` and of none of the
/// rest of `objects`.
fn done_of(g: &Game, name: &str, who: PlayerId, objects: &[ObjectId], done: &[ObjectId]) {
    match name {
        // One counter on each, one damage to each, or gone.
        "Rakish Heir" | "Curse of Stalked Prey" => for &o in objects {
            assert_eq!(counters_of(&g.state, o, CounterType::PlusOnePlusOne), u32::from(done.contains(&o)), "{}", g.log());
        },
        "Ashmouth Hound" => for &o in objects {
            assert_eq!(g.state.get_object(o).unwrap().damage_marked, u32::from(done.contains(&o)), "{}", g.log());
        },
        "Undead Alchemist" => for &o in objects {
            assert_eq!(g.zone(o), Some(if done.contains(&o) { Zone::Exile } else { Zone::Graveyard }), "{}", g.log());
        },
        "Wooden Stake" | "Creepy Doll" => for &o in objects {
            assert_eq!(g.zone(o), Some(if done.contains(&o) { Zone::Graveyard } else { Zone::Battlefield }), "{}", g.log());
        },
        // The toughness of each: one, two and three, in the order they are given.
        "Abattoir Ghoul" => {
            let gained: usize = objects.iter().enumerate().filter(|(_, o)| done.contains(o)).map(|(k, _)| k + 1).sum();
            assert_eq!(g.life(who), 20 + gained as i32, "{}", g.log());
        }
        other => panic!("{other}"),
    }
}

/// CR 603.3b: "each player, in APNAP order, puts each triggered ability they
/// control [...] on the stack in any order they choose". Each ability of the
/// pool that can trigger more than once at once and does something to, or
/// with, what set it off: its triggers are as many different things to do. Their controller is asked
/// the order, each row naming what it is about with its id, the stack holds
/// them in the order given, and they resolve the last put there first.
#[test]
fn every_order_of_one_abilitys_triggers_for_different_objects_is_its_controllers_to_choose() {
    let reg = cards();
    every("Rakish Heir, Curse of Stalked Prey, Undead Alchemist, Abattoir Ghoul, Ashmouth Hound, Wooden Stake and Creepy \
           Doll of either player, on their own turn and, of the Curse and the Alchemist, the other's; one ability \
           triggered at once by one, two and three objects; every order, given whole and one at a time", |e| {
        let (name, own) = e.one(&[("Rakish Heir", true), ("Curse of Stalked Prey", true), ("Curse of Stalked Prey", false),
            ("Undead Alchemist", true), ("Undead Alchemist", false), ("Abattoir Ghoul", true), ("Ashmouth Hound", true),
            ("Wooden Stake", true), ("Creepy Doll", true)]);
        let (who, n) = (e.one(&[P0, P1]), 1 + e.of(3));
        let (mut g, objects) = set_off_by_many(&reg, name, who, if own { who } else { other(who) }, n);
        done_of(&g, name, who, &objects, &[]);
        let mut chosen = objects.clone();
        if n > 1 {
            chosen.clear();
            let mut left = objects.clone();
            while !left.is_empty() { chosen.push(left.remove(e.of(left.len()))); }
            let whole = e.yes();
            while let Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTriggerOrder {
                options, details, .. }, .. }) = g.state.awaiting_action.clone()
            {
                assert_eq!(player, who, "their controller is asked");
                let placed: Vec<ObjectId> = g.triggers().iter().map(|t| about(t)).collect();
                let rows: Vec<ObjectId> = details.iter().map(|d| {
                    let named: Vec<ObjectId> = objects.iter().copied()
                        .filter(|o| d.cause.contains(&format!("(#{})", o.0))).collect();
                    assert_eq!(named.len(), 1, "a row names what set it off: {d:?}");
                    named[0]
                }).collect();
                assert_eq!((rows.len(), options.len()), (n - placed.len(), n - placed.len()));
                for (k, o) in options.iter().enumerate() {
                    assert!(!options[..k].contains(o), "two rows read alike: {options:?}");
                }
                let at = |o: &ObjectId| rows.iter().position(|r| r == o).unwrap();
                g.answer(if whole {
                    ResolvedChoice::ChosenOrder(chosen.iter().map(at).collect())
                } else {
                    let next = at(&chosen[placed.len()]);
                    ResolvedChoice::ChosenIndex(next, options[next].clone())
                });
            }
        }
        let stacked: Vec<ObjectId> = g.triggers().iter().map(|t| about(t)).collect();
        assert_eq!(stacked, chosen, "{name}: {}", g.asked());
        for k in (0..n).rev() {
            done_of(&g, name, who, &objects, &chosen[k + 1..]);
            // The coin of each of the Doll's: won.
            if name == "Creepy Doll" { rig_next_coin_flip(&mut g.state, true); }
            g.resolve_top();
        }
        done_of(&g, name, who, &objects, &chosen);
    });
}

/// The other half of 603.3b's choice: of an ability that does the same
/// whatever set it off, two triggers at once are the same in everything, no
/// order of them is another, and nobody is asked for one.
#[test]
fn every_trigger_that_reads_nothing_of_its_event_goes_on_the_stack_unasked() {
    let reg = cards();
    every("Thraben Sentry, Murder of Crows, Gutter Grime, Village Cannibals, Falkenrath Noble, Lumberknot, Selhoff \
           Occultist, Rage Thrower, Unruly Mob and Galvanic Juggernaut of either player, on either player's turn, one, \
           two and three creatures of theirs dying at once; and Champion of the Parish and Mentor of the Meek, one to \
           three creatures entering at once", |e| {
        let name = e.one(&["Thraben Sentry", "Murder of Crows", "Gutter Grime", "Village Cannibals", "Falkenrath Noble",
            "Lumberknot", "Selhoff Occultist", "Rage Thrower", "Unruly Mob", "Galvanic Juggernaut",
            "Champion of the Parish", "Mentor of the Meek"]);
        let enters = matches!(name, "Champion of the Parish" | "Mentor of the Meek");
        let (who, n) = (e.one(&[P0, P1]), 1 + e.of(3));
        let mut g = Game::new(&reg, Step::PrecombatMain, if enters { who } else { e.one(&[P0, P1]) });
        let watcher = g.put(name, who);
        if enters {
            let grimoire = g.put("Grimoire of the Dead", who);
            g.state.add_counters(grimoire, CounterType::Study, 3);
            for _ in 0..n { g.graveyard("Selfless Cathar", who); }
            g.start();
            let raise = g.legal().actions.iter().find(|a| matches!(a,
                Action::ActivateAbility { object_id, ability_index: 1, .. } if *object_id == grimoire)).unwrap().clone();
            g.act(who, &raise);
            g.resolve_top();
        } else {
            for _ in 0..n {
                let c = g.put("Selfless Cathar", who);
                g.state.get_object_mut(c).unwrap().damage_marked = 1;
            }
            g.start();
        }
        let mut targeted = 0;
        while let Some(AwaitingAction::ResolutionChoice { choice, .. }) = g.state.awaiting_action.clone() {
            let ResolutionChoiceKind::ChooseTarget { options, .. } = choice else { panic!("{name}: {}", g.asked()) };
            g.answer(ResolvedChoice::ChosenTarget(Some(options[0].clone())));
            targeted += 1;
        }
        let triggers = g.triggers();
        assert_eq!(triggers.len(), n, "{name}: {}", g.asked());
        assert!(triggers.iter().all(|t| t.source.id == watcher && t.source.controller == who));
        assert!(targeted == 0 || targeted == n, "a target for each, and nothing else asked");
    });
}

/// CR 603.3b whole: "First, each player, in APNAP order, puts each triggered
/// ability they control [...] on the stack in any order they choose. [...] Then
/// the game once again checks for and performs state-based actions until none
/// are performed, then abilities that triggered during this process go on the
/// stack. [...] Then the appropriate player gets priority."
///
/// A creature dies, and with it, one check of state-based actions later, a
/// Human that lived by its bonus: each Lumberknot ("Whenever a creature
/// dies") and Murder of Crows ("Whenever another creature dies") triggers for
/// each death, and nothing goes on the stack between the two. Then the active
/// player orders all of theirs, and after them the other player all of
/// theirs: nobody else is asked, and nobody whose triggers are of one ability
/// that says nothing of the creature.
#[test]
fn every_order_of_all_their_triggers_is_each_players_own_the_active_players_first() {
    let reg = cards();
    every("none to two of Lumberknot and Murder of Crows, and a second Lumberknot where one creature dies, under each \
           player, on either player's turn; a Mayor of Avabruck of either player dying, alone or with a Human \
           that dies for it in the next check of state-based actions; every order of all each player's abilities, \
           given whole and one at a time", |e| {
        let (active, dying, both_die) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let names = ["Lumberknot", "Murder of Crows", "Lumberknot"];
        let mut watchers: [Vec<ObjectId>; 2] = Default::default();
        for p in [P0, P1] {
            let n = e.of(if both_die { 3 } else { 4 });
            watchers[usize::from(p.0)] = names[..n].iter().map(|name| g.put(name, p)).collect();
        }
        let mut dead = vec![g.put("Mayor of Avabruck", dying)];
        if both_die { dead.push(g.put("Selfless Cathar", dying)); }
        for &d in &dead { g.state.get_object_mut(d).unwrap().damage_marked = 1; }
        g.start();

        let mut expected: Vec<(ObjectId, ObjectId)> = Vec::new();
        for p in [active, other(active)] {
            let theirs = &watchers[usize::from(p.0)];
            if theirs.len() < 2 {
                // Alike, if there are two.
                expected.extend(theirs.iter().flat_map(|&w| dead.iter().map(move |&d| (w, d))));
                continue;
            }
            let mut left: Vec<(ObjectId, ObjectId)> = theirs.iter().flat_map(|&w| dead.iter().map(move |&d| (w, d))).collect();
            let mut chosen = Vec::new();
            while !left.is_empty() { chosen.push(left.remove(e.of(left.len()))); }
            let whole = e.yes();
            let below = expected.len();
            while let Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTriggerOrder {
                options, details, .. }, .. }) = g.state.awaiting_action.clone()
            {
                let placed = g.triggers().len();
                if player != p || placed == below + chosen.len() { break; }
                assert!(placed >= below, "the active player's go first: {}", g.asked());
                let rows: Vec<(ObjectId, ObjectId)> = details.iter().map(|d| {
                    let of: Vec<ObjectId> = dead.iter().copied().filter(|o| d.cause.contains(&format!("(#{})", o.0))).collect();
                    assert_eq!(of.len(), 1, "a row says what set it off: {d:?}");
                    (d.source, of[0])
                }).collect();
                let still = &chosen[placed - below..];
                assert_eq!((rows.len(), options.len()), (still.len(), still.len()), "all of theirs that wait: {}", g.asked());
                let at = |t: &(ObjectId, ObjectId)| rows.iter().position(|r| r == t).unwrap_or_else(|| panic!("{t:?} is not offered: {rows:?}"));
                g.answer(if whole {
                    ResolvedChoice::ChosenOrder(still.iter().map(at).collect())
                } else {
                    let next = at(&still[0]);
                    ResolvedChoice::ChosenIndex(next, options[next].clone())
                });
            }
            assert!(g.triggers().len() >= below + chosen.len(), "p{} was asked: {}", p.0, g.asked());
            expected.extend(chosen);
        }

        let stacked: Vec<(ObjectId, ObjectId)> = g.triggers().iter().map(|t| (t.source.id, about(t))).collect();
        // Two of one ability of one source left to the last are alike, and
        // go on in either order.
        let sources = |of: &[(ObjectId, ObjectId)]| of.iter().map(|t| t.0).collect::<Vec<_>>();
        assert_eq!(sources(&stacked), sources(&expected), "{}", g.asked());
        for w in stacked.iter().zip(&expected).enumerate().filter(|(_, (is, was))| is != was).map(|(k, _)| k).collect::<Vec<_>>() {
            assert!(stacked.iter().enumerate().any(|(k, t)| k != w && *t == expected[w] && k.abs_diff(w) == 1),
                "{stacked:?}, not {expected:?}");
        }
        assert_eq!(g.state.stack.len(), expected.len(), "and nothing else: {}", g.asked());
        assert_eq!((g.holder(), g.state.step), (active, Step::PrecombatMain), "the active player gets priority");
        for &d in &dead { assert_eq!(g.zone(d), Some(Zone::Graveyard)); }
        for &w in watchers.iter().flatten() {
            assert_eq!((g.zone(w), counters_of(&g.state, w, CounterType::PlusOnePlusOne)), (Some(Zone::Battlefield), 0),
                "nothing has resolved: {}", g.log());
        }
    });
}

/// Which abilities are asked about is said by each card
/// (`CardBehavior::reads_its_event`), and here held to the words the card
/// prints, for every card of the pool and each of its faces: those whose
/// ability, of a kind that can trigger more than once at once, speaks of
/// "that creature", "that card" or "it", and no others.
#[test]
fn every_card_says_it_reads_its_event_exactly_when_its_text_speaks_of_it() {
    use mtg_engine::cards::TriggerKind as K;
    let reg = registry();
    let mut reading = Vec::new();
    for name in reg.all_names() {
        let behavior = reg.get(reg.get_id_by_name(name).unwrap()).unwrap();
        for face in [Some(behavior.card_data()), behavior.back_face_data()].into_iter().flatten() {
            for t in &face.triggered_abilities {
                let begins = match t.kind {
                    K::AnyCreatureDies | K::AnyCreatureEnters | K::AnyCombatDamageToPlayer | K::AnyDamageToPlayer
                    | K::SpellCast | K::Blocks | K::BecomesBlocked | K::AnyCreatureAttacks | K::DealsCombatDamageToCreature
                    | K::CreatureCardMilled => "Whenever",
                    // One creature attacks once, a step begins once, and so on.
                    _ => {
                        assert!(!behavior.reads_its_event(&t.kind), "{name}: {:?} triggers once at a time", t.kind);
                        continue;
                    }
                };
                // Every line of the face that could be this ability: each has the words or none has.
                let effects: Vec<&str> = face.oracle_text.lines().filter(|l| l.starts_with(begins))
                    .filter(|l| {
                        let on = l.split(',').next().unwrap();
                        match t.kind {
                            K::AnyCreatureDies => on.contains("dies"),
                            K::AnyCreatureEnters => on.contains("enters"),
                            K::AnyCombatDamageToPlayer | K::AnyDamageToPlayer | K::DealsCombatDamageToCreature => on.contains("damage to"),
                            K::SpellCast => on.contains("cast"),
                            K::Blocks | K::BecomesBlocked => on.contains("block"),
                            K::AnyCreatureAttacks => on.contains("attack"),
                            _ => on.contains("graveyard from their library"),
                        }
                    })
                    .map(|l| l.split_once(',').unwrap().1).collect();
                assert_eq!(effects.len(), 1, "{name}: the line of {:?} in {:?}", t.kind, face.oracle_text);
                let speaks = ["that creature", "that card", " it.", " it "].iter().any(|w| effects[0].contains(w));
                assert_eq!(behavior.reads_its_event(&t.kind), speaks, "{name}: {:?}: {}", t.kind, effects[0]);
                if speaks { reading.push(format!("{} ({:?})", face.name, t.kind)); }
            }
        }
    }
    println!("abilities that read what set them off: {}", reading.join(", "));
    assert!(reading.len() >= 9, "{reading:?}");
}

// ----------------------------------------------- 104.3a: a concede, any time

/// The whole game, as it is saved, but the records kept of its submissions:
/// the log, how many there were, the events since the last of them and how
/// far those are read. What an action that was no action leaves as it was.
fn whole(state: &GameState) -> String {
    let mut s = state.clone();
    s.game_log.clear();
    s.submit_seq = 0;
    s.forget_events();
    serde_json::to_string(&s).expect("a game is saved")
}

/// Two games of [`whole`] are one: where they first part is said, if not.
#[track_caller]
fn unchanged(is: &str, was: &str, what: &dyn std::fmt::Display) {
    if is == was { return; }
    let at = is.bytes().zip(was.bytes()).position(|(a, b)| a != b).unwrap_or(is.len().min(was.len()));
    let around = |s: &str| String::from_utf8_lossy(&s.as_bytes()[at.saturating_sub(120)..(at + 80).min(s.len())]).into_owned();
    panic!("{what}\n  is: ..{}..\n was: ..{}..", around(is), around(was));
}

/// The next of a stream of numbers, below `n`: the same stream each run.
fn roll(of: &mut u64, n: usize) -> usize {
    *of = of.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
    usize::try_from(*of >> 33).expect("31 bits") % n
}

/// Right answers to what a cast or an activation asks once it is begun, the
/// first of them, and answers that are none of it: too few, too many, one it
/// does not offer, one twice, more mana than there is.
fn begun_answers(kind: &ResolutionChoiceKind, stray: ObjectId) -> (ResolvedChoice, Vec<ResolvedChoice>) {
    fn sets<T: Clone>(options: &[T], min: usize, max: usize, stray: T) -> (Vec<T>, Vec<Vec<T>>) {
        let good = options[..min.max(1)].to_vec();
        let mut bad = vec![vec![stray.clone(); 1], {
            let mut one_stray = good.clone();
            *one_stray.last_mut().unwrap() = stray;
            one_stray
        }];
        if max >= 2 { bad.push(vec![options[0].clone(); min.max(2)]); }
        if min > 0 { bad.push(options[..min - 1].to_vec()); }
        if options.len() > max { bad.push(options[..=max].to_vec()); }
        (good, bad)
    }
    match kind {
        ResolutionChoiceKind::ChooseTargetSet { options, min, max, by_count, .. } => {
            // A mode's own candidates, where the modes ask for one or two.
            let of_one = by_count.iter().find(|(k, _)| *k == 1).map(|(_, allowed)| allowed.clone());
            let (good, bad) = sets(of_one.as_ref().unwrap_or(options), *min, *max, obj(stray));
            (ResolvedChoice::ChosenTargetSet(good), bad.into_iter().map(ResolvedChoice::ChosenTargetSet).collect())
        }
        ResolutionChoiceKind::ChooseExileFromGraveyard { options, min, max, .. } => {
            let (good, bad) = sets(options, *min, *max, stray);
            (ResolvedChoice::ChosenExileSet(good), bad.into_iter().map(ResolvedChoice::ChosenExileSet).collect())
        }
        ResolutionChoiceKind::ChooseObjectSet { options, min, max, .. } => {
            let (good, bad) = sets(options, *min, *max, stray);
            (ResolvedChoice::ChosenObjectSet(good), bad.into_iter().map(ResolvedChoice::ChosenObjectSet).collect())
        }
        ResolutionChoiceKind::ChooseXFunding { options, .. } => {
            let (good, _) = mtg_engine::funding::allocate_for_x(options, 1);
            let mut over = mtg_engine::funding::FundingResponse::default();
            over.pool.insert(ManaType::Colorless, options.pool.get(&ManaType::Colorless).copied().unwrap_or(0) + 1);
            let mut nowhere = mtg_engine::funding::FundingResponse::default();
            nowhere.taps.insert("Black Lotus".into(), 3);
            (ResolvedChoice::XFunding(good), vec![ResolvedChoice::XFunding(over), ResolvedChoice::XFunding(nowhere)])
        }
        other => panic!("a cast or an activation asks {other:?}"),
    }
}

/// One of the ways to answer what is asked: at a priority a card played or an
/// ability used three times of four where there is one, and passed else; one of
/// those who can attack, or none; one blocker for the first attacker it may
/// block; the first cards or targets of a set; any answer to a question of
/// one thing.
fn some_answer(legal: &LegalActions, stream: &mut u64) -> Action {
    if let Some(p) = &legal.set_prompt { return p.answer(p.options[..p.min].to_vec()); }
    match &legal.combat_prompt {
        Some(CombatPrompt::ChooseAttackers { eligible, defending_player, .. }) => {
            let one = eligible.get(roll(stream, eligible.len() + 1));
            return Action::DeclareAttackers {
                attackers: one.into_iter().map(|&a| (a, *defending_player)).collect(), planeswalker_attacks: vec![] };
        }
        Some(CombatPrompt::ChooseBlockers { eligible_blockers, legal_blocks, .. }) => {
            let pair = eligible_blockers.iter().find_map(|b| Some((*b, *legal_blocks.get(b)?.first()?)));
            let block = Action::DeclareBlockers { assignments: pair.into_iter().collect() };
            return if legal.permits(&block) { block } else { Action::DeclareBlockers { assignments: vec![] } };
        }
        None => {}
    }
    let rows: Vec<&Action> = legal.actions.iter()
        .filter(|a| !matches!(a, Action::ActivateManaAbility { .. } | Action::Concede | Action::PassPriority)).collect();
    if let (true, Some(kind)) = (rows.is_empty(), &legal.resolution_prompt) {
        return Action::ResolveChoice { choice: begun_answers(kind, ObjectId(0)).0 };
    }
    if legal.permits(&Action::PassPriority) && (rows.is_empty() || roll(stream, 4) == 0) { return Action::PassPriority; }
    rows[roll(stream, rows.len())].clone()
}

/// The first `most` decisions of a game from its opening hands, each as the
/// player asked finds it, with every pass the loop would make for a player
/// shown to them if `passes` says so.
fn decisions(reg: &std::rc::Rc<CardRegistry>, first: PlayerId, deck: &[(&str, u32)], passes: bool, most: usize) -> Vec<(PlayerId, Game)> {
    let deck = Decklist { entries: deck.iter().map(|&(name, n)| (name.to_string(), n)).collect() };
    let mut state = engine::setup_game(&GameConfig {
        player_names: vec!["P0".into(), "P1".into()], decklists: vec![deck.clone(), deck],
        starting_life: 20, starting_player: Some(first), rng_seed: Some(7),
    }, reg);
    state.observe_every_submit = passes;
    let (mut seen, mut stream) = (Vec::new(), 7);
    engine::run_game_loop(&mut state, reg, |s, p, legal| {
        if seen.len() == most { return Action::AbandonGame; }
        seen.push((p, Game { state: s.clone(), reg: reg.clone() }));
        some_answer(legal, &mut stream)
    });
    assert_eq!(seen.len(), most, "the game went on so long");
    seen
}

const DECK: [(&str, u32); 9] = [("Forest", 9), ("Mountain", 9), ("Grizzly Bears", 4), ("Lightning Bolt", 2),
    ("Kruin Outlaw", 3), ("Ashmouth Hound", 3), ("Traveler's Amulet", 4), ("Prey Upon", 4), ("Caravan Vigil", 2)];

/// CR 104.3a: "A player can concede the game at any time. A player who
/// concedes leaves the game immediately. That player loses the game." CR
/// 104.2a: the player still in the game has won it. At every decision of two
/// games, from the choice to mulligan on, whoever is asked and whatever is
/// open, either player concedes: the game is over there and the other has won,
/// nobody is asked again, and nothing else of the game has changed. The
/// engine heard only the player it was asking.
#[test]
fn every_decision_of_a_game_is_a_time_at_which_either_player_can_concede() {
    let reg = cards();
    const MOST: usize = 300;
    let games = [P0, P1].map(|first| decisions(&reg, first, &DECK, true, MOST));
    // What the games come to: both players' turns, each asked in each, and
    // the prompts of a game between the priorities.
    for of in &games {
        let has = |what: &str, it: &dyn Fn(PlayerId, &GameState) -> bool| assert!(of.iter().any(|(p, g)| it(*p, &g.state)), "no {what}");
        for (asked, active) in [(P0, P0), (P0, P1), (P1, P0), (P1, P1)] {
            has("priority", &|p, s| p == asked && s.active_player == active && s.awaiting_action.is_none());
        }
        has("mulligan", &|_, s| matches!(s.awaiting_action, Some(AwaitingAction::MulliganDecision { .. })));
        has("attack", &|_, s| matches!(s.awaiting_action, Some(AwaitingAction::DeclareAttackers)));
        has("block", &|_, s| matches!(s.awaiting_action, Some(AwaitingAction::DeclareBlockers { .. })));
        has("spell on the stack", &|_, s| !s.stack.is_empty());
        has("choice", &|_, s| matches!(s.awaiting_action, Some(AwaitingAction::ResolutionChoice { .. })));
    }
    every(&format!("each of the first {MOST} decisions, every pass shown, of a game from its opening hands, \
        either player first in it; conceded there by either player, asked or not"), |e|
    {
        let (asked, at) = &games[e.of(2)][e.of(MOST)];
        let who = e.one(&[P0, P1]);
        let concedes = |with: Action| {
            let mut g = at.clone();
            let mut questions = 0;
            engine::resume_game_loop(&mut g.state, &g.reg, |_, p, legal| {
                questions += 1;
                assert_eq!((p, questions), (*asked, 1), "p{} concedes, and p{} is asked", who.0, p.0);
                assert!(legal.permits(&with), "{with:?} is not taken");
                with.clone()
            });
            assert_eq!(g.winner(), Some(other(who)), "p{} concedes\n{}", who.0, g.log());
            g
        };
        let g = concedes(Action::PlayerConcedes { player: who });
        for p in [P0, P1] {
            let is = g.state.get_player(p);
            assert_eq!((is.lost, is.loss_reason), if p == who { (true, Some(LossReason::Conceded)) } else { (false, None) });
        }
        // Asked themselves, their own word is the same.
        if who == *asked { unchanged(&whole(&concedes(Action::Concede).state), &whole(&g.state), &"Concede"); }
        let mut but_for_that = g.state;
        for p in &mut but_for_that.players { (p.lost, p.loss_reason) = (false, None); }
        but_for_that.result = None;
        unchanged(&whole(&but_for_that), &whole(&at.state), &"nothing else has changed");
    });
}

// ----------------------------------- 734.1-2: an illegal action is reversed

/// Whether `spell` asks something once it is begun, by what is printed on it:
/// a set of targets or a second target, a mode, an X, cards to exile.
fn asks_when_begun(data: &CardData, req: &TargetRequirement) -> bool {
    let has_x = |c: &Option<ManaCost>| c.as_ref().is_some_and(ManaCost::has_x);
    matches!(req, TargetRequirement::UpToTargets(..) | TargetRequirement::TwoTargets(..) | TargetRequirement::ModalChoice(..))
        || has_x(&data.cost) || has_x(&data.flashback_cost)
        || matches!(data.additional_cost, Some(AdditionalCost::ExileXFromGraveyard | AdditionalCost::ExileCreaturesFromGraveyard(_)))
}

/// CR 734.1: "If a player takes an illegal action or starts to take an action
/// but can't legally complete it, the entire action is reversed and any
/// payments already made are canceled. No abilities trigger and no effects
/// apply as a result of an undone action. If the action was casting a spell,
/// the spell returns to the zone it came from." CR 734.2: "The player who had
/// priority retains it and may take another action or pass. The player may
/// redo the reversed action in a legal way".
///
/// Every spell of the pool that asks something once it is begun, from hand
/// and from the graveyard by its flashback under a Burning Vengeance ("Whenever
/// you cast a spell from your graveyard"), and the two abilities that do: at
/// each question it asks, it is given up, or answered with what the question
/// does not allow. The whole game is then as it was before it was begun, who
/// has priority and how many have passed among it, and the cast is made after
/// all. A player who gave one up and passed handed priority back to the
/// player whose pass they had, where both had passed in succession (117.4).
#[test]
fn every_cast_and_activation_begun_and_not_finished_leaves_the_game_as_it_was() {
    let reg = cards();
    let mut begun: Vec<(String, bool, bool)> = Vec::new(); // the card, from the graveyard, at any time
    for name in reg.all_names() {
        let card = reg.get(reg.get_id_by_name(name).unwrap()).unwrap();
        let data = card.card_data();
        if !asks_when_begun(&data, &card.target_requirement()) { continue; }
        let any_time = data.card_types.contains(&CardType::Instant);
        begun.push((data.name.clone(), false, any_time));
        if data.flashback_cost.is_some() || card.can_cast_from_graveyard() { begun.push((data.name.clone(), true, any_time)); }
    }
    begun.sort();
    let abilities = ["Kessig Wolf Run", "Skirsdag High Priest"];
    for ability in abilities { begun.push((ability.into(), false, true)); }
    println!("{} ways to begin: {begun:?}", begun.len());
    every(&format!("each of the {} casts of the pool, from hand and by flashback, that ask something once \
        begun, and the 2 activations; begun by either player in their own main phase, one that may be at any \
        time also in the other's after their pass, with nothing on the stack or a Lightning Bolt of theirs; \
        given up or wrongly answered, in each way, at each question, or finished", begun.len() - 2), |e|
    {
        let (name, buried, any_time) = e.one(&begun);
        let who = e.one(&[P0, P1]);
        // Whose turn it is, and whether a Bolt of the other player's waits.
        let (turn, bolt) = match name.as_str() {
            // "Counter target spell": it takes one to begin it.
            "Lost in the Mist" => (other(who), true),
            _ if any_time => e.one(&[(who, false), (other(who), false), (other(who), true)]),
            _ => (who, false),
        };
        let mut g = Game::new(&reg, Step::PrecombatMain, turn);
        for land in ["Plains", "Island", "Swamp", "Mountain", "Forest"] { g.lands(land, who, 5); }
        g.put("Mountain", other(who));
        for p in [P0, P1] {
            for creature in ["Grizzly Bears", "Walking Corpse", "Village Cannibals"] { g.put(creature, p); }
            for card in ["Grizzly Bears", "Walking Corpse", "Walking Corpse", "Kalonian Tusker"] { g.graveyard(card, p); }
        }
        g.put("Burning Vengeance", who);
        let bears = g.state.objects_in_zone(Zone::Battlefield, other(who)).iter().find(|o| o.name == "Grizzly Bears").unwrap().id;
        let theirs = g.hand("Lightning Bolt", other(who));
        let is_ability = abilities.contains(&name.as_str());
        let it = if is_ability { g.put(&name, who) } else if buried { g.graveyard(&name, who) } else { g.hand(&name, who) };
        g.start();
        g.state.creature_died_this_turn = true; // the High Priest's morbid
        if bolt { g.cast(other(who), theirs, &[obj(bears)]); }
        if turn != who { g.pass(); }
        let begin = g.legal().actions.into_iter().find(|a| match a {
            Action::CastSpell { object_id, .. } => *object_id == it,
            Action::ActivateAbility { object_id, .. } => *object_id == it,
            _ => false,
        }).unwrap_or_else(|| panic!("{name} is not offered: {}", g.asked()));
        let before = whole(&g.state);
        let start = g.clone();
        g.act(who, &begin);
        // On to one of its questions, those before it rightly answered.
        let mut n = 0;
        loop {
            let (asked, kind) = g.prompt();
            assert_eq!(asked, who);
            let (good, bad) = begun_answers(&kind, it);
            // Whether to stop at this one, and how.
            match e.of(bad.len() + 2) {
                0 => {
                    g.answer(good);
                    n += 1;
                    if !matches!(&g.state.awaiting_action, Some(AwaitingAction::ResolutionChoice { player, .. }) if *player == who)
                        || g.state.stack.len() > start.state.stack.len() { break; }
                }
                1 => { g.answer(ResolvedChoice::CancelCast); n = 0; break; }
                i => {
                    let stands = whole(&g.state);
                    g.answer(bad[i - 2].clone());
                    // Refused, a cost still to be named is asked for again;
                    // a set that is wrong is the end of the cast.
                    if whole(&g.state) == stands { g.answer(ResolvedChoice::CancelCast); }
                    n = 0;
                    break;
                }
            }
        }
        if n > 0 {
            // Finished: it is on the stack, over what was there, and what
            // triggered on its cast over it.
            assert!(matches!(g.state.stack.get(start.state.stack.len()), Some(StackEntry::Spell(id)) if *id == it)
                || is_ability && g.state.stack.len() == start.state.stack.len() + 1, "{name}: {}", g.asked());
            return;
        }
        unchanged(&whole(&g.state), &before, &format_args!("{name}, begun and not finished\n{}", g.log()));
        // It may be done again, in a legal way, or left: a pass is the second
        // in succession where the first was passed before it was begun.
        let mut left = g.clone();
        left.pass();
        let mut never = start.clone();
        never.pass();
        unchanged(&whole(&left.state), &whole(&never.state), &format_args!("{name}: passing after it"));
        g.act(who, &begin);
        while g.state.stack.len() == start.state.stack.len() {
            let (_, kind) = g.prompt();
            g.answer(begun_answers(&kind, it).0);
        }
        assert!(g.state.stack.len() > start.state.stack.len(), "{name}: {}", g.asked());
    });
}

/// A game at each kind of question a player answers as something resolves, as
/// a trigger is put on the stack or as combat damage is dealt, asked of `who`.
fn questions(reg: &std::rc::Rc<CardRegistry>, who: PlayerId) -> Vec<(&'static str, Game)> {
    let mut out = Vec::new();
    let main = |turn: PlayerId| {
        let mut g = Game::new(reg, Step::PrecombatMain, turn);
        for p in [P0, P1] {
            g.library("Forest", p, 3);
            g.library("Grizzly Bears", p, 5);
            for card in ["Forest", "Lightning Bolt"] { g.hand(card, p); }
        }
        g
    };
    let of_five = |g: &mut Game, p: PlayerId| for land in ["Plains", "Island", "Swamp", "Mountain", "Forest"] { g.lands(land, p, 5); };

    // "Counter target spell unless its controller pays {1}", and nothing to
    // pay it with.
    let mut g = main(who);
    g.lands("Forest", who, 2);
    g.lands("Island", other(who), 3);
    let (bears, delusion) = (g.hand("Grizzly Bears", who), g.hand("Frightful Delusion", other(who)));
    g.start();
    g.cast(who, bears, &[]);
    g.cast(other(who), delusion, &[obj(bears)]);
    g.resolve_top();
    out.push(("a cost that can't be paid", g));

    // "You may draw a card. If you do, discard a card."
    let mut g = main(who);
    g.put("Murder of Crows", who);
    let (bears, bolt) = (g.put("Grizzly Bears", other(who)), g.hand("Lightning Bolt", who));
    g.lands("Mountain", who, 1);
    g.start();
    g.cast(who, bolt, &[obj(bears)]);
    g.resolve_top();
    g.resolve_top();
    out.push(("whether to", g.clone()));
    g.answer(ResolvedChoice::YesNoDecision(true));
    out.push(("a card to discard", g));

    // Two of them see the one death.
    let mut g = main(who);
    g.put("Murder of Crows", who);
    g.put("Murder of Crows", who);
    let (bears, bolt) = (g.put("Grizzly Bears", other(who)), g.hand("Lightning Bolt", who));
    g.lands("Mountain", who, 1);
    g.start();
    g.cast(who, bolt, &[obj(bears)]);
    g.resolve_top();
    out.push(("an order for two triggers", g));

    // "This enchantment deals 2 damage to any target."
    let mut g = main(who);
    of_five(&mut g, who);
    g.put("Burning Vengeance", who);
    let flame = g.graveyard("Geistflame", who);
    g.start();
    g.cast(who, flame, &[Target::Player(other(who))]);
    out.push(("a target", g));

    for (what, card) in [("one of the cards looked at", "Forbidden Alchemy"), ("a card type", "Creeping Renaissance"),
        ("a card name", "Nevermore")]
    {
        let mut g = main(who);
        of_five(&mut g, who);
        g.graveyard("Grizzly Bears", who);
        let it = g.hand(card, who);
        g.start();
        g.cast(who, it, &[]);
        g.resolve_top();
        out.push((what, g));
    }

    // "Search your library for a basic land card."
    let mut g = main(who);
    of_five(&mut g, who);
    let amulet = g.put("Traveler's Amulet", who);
    g.start();
    g.activate(who, amulet, &[]);
    g.resolve_top();
    out.push(("a card of the library", g));

    // "Separate all permanents target player controls into two piles. That
    // player sacrifices all permanents in the pile of their choice."
    for chooses in [false, true] {
        let mut g = main(if chooses { other(who) } else { who });
        let active = g.state.active_player;
        let liliana = g.put("Liliana of the Veil", active);
        set_loyalty(&mut g.state, liliana, 6);
        let theirs = [g.put("Forest", other(active)), g.put("Grizzly Bears", other(active))];
        g.start();
        let ultimate = g.legal().actions.into_iter().find(|a| matches!(a,
            Action::ActivateLoyaltyAbility { object_id, ability_index: 2, targets }
                if *object_id == liliana && *targets == [Target::Player(other(active))])).expect("-6");
        g.act(active, &ultimate);
        g.resolve_top();
        if chooses { g.answer(ResolvedChoice::ChosenSubset(vec![theirs[0]])); }
        out.push((if chooses { "a pile" } else { "two piles" }, g));
    }

    // "That player exiles two cards from their graveyard."
    let mut g = Game::new(reg, Step::EndStep, other(who));
    for p in [P0, P1] { g.library("Forest", p, 3); g.hand("Forest", p); }
    let curse = g.put("Curse of Oblivion", other(who));
    g.state.get_object_mut(curse).unwrap().attached_to_player = Some(who);
    for card in ["Grizzly Bears", "Forest", "Lightning Bolt"] { g.graveyard(card, who); }
    g.start();
    g.until("the curse's trigger", |g| !g.state.stack.is_empty());
    g.resolve_top();
    out.push(("two cards of three", g));

    // A 3/3 blocked by two 2/2s.
    let mut g = main(who);
    let tusker = g.put("Kalonian Tusker", who);
    let bears = [g.put("Grizzly Bears", other(who)), g.put("Grizzly Bears", other(who))];
    g.start();
    g.attack(&[tusker]);
    g.block(&bears.map(|b| (b, tusker)));
    while g.state.awaiting_action.is_none() { g.pass(); }
    out.push(("a division of damage", g));

    // Damage that Ghostly Possession prevents, and the Horde's own ability.
    let mut g = main(other(who));
    let bears = g.put("Grizzly Bears", other(who));
    let possession = g.put("Ghostly Possession", other(who));
    g.state.get_object_mut(possession).unwrap().attached_to = Some(bears);
    let (horde, flight) = (g.put("Unbreathing Horde", who), g.put("Spectral Flight", who));
    g.state.get_object_mut(flight).unwrap().attached_to = Some(horde);
    g.state.add_counters(horde, CounterType::PlusOnePlusOne, 3);
    g.start();
    g.attack(&[bears]);
    g.block(&[(horde, bears)]);
    while g.state.awaiting_action.is_none() { g.pass(); }
    out.push(("which effect first", g));
    out
}

/// Whether `answer` is one of what `kind` asks for (CR 118.3, 601.2c, 603.3b,
/// 608.2d, 616.1, 700.3a, 701.23b), of a question of [`questions`].
fn answers(g: &Game, kind: &ResolutionChoiceKind, answer: &ResolvedChoice) -> bool {
    use ResolutionChoiceKind as K;
    use ResolvedChoice as A;
    fn set(options: &[ObjectId], chosen: &[ObjectId], sizes: std::ops::RangeInclusive<usize>) -> bool {
        sizes.contains(&chosen.len()) && chosen.iter().enumerate().all(|(i, c)| options.contains(c) && !chosen[..i].contains(c))
    }
    match (kind, answer) {
        (K::PayOrNot { .. }, A::PayDecision(pays)) => !pays, // there is nothing to pay with
        (K::YesNo { .. }, A::YesNoDecision(_)) => true,
        (K::ChooseTarget { options, optional, .. }, A::ChosenTarget(t)) => t.as_ref().map_or(*optional, |t| options.contains(t)),
        (K::ChooseCardFromHand { player, .. }, A::ChosenCard(c)) => g.held(*player).contains(c),
        (K::ChooseFromLookedAt { looked_at, .. }, A::ChosenCard(c)) => looked_at.contains(c),
        (K::ChooseFromLibrary { options, .. }, A::ChosenCard(c)) => options.contains(c),
        // A player who searches need not find.
        (K::ChooseFromLibrary { .. }, A::ChosenTarget(None)) => true,
        (K::ChooseTriggerOrder { options, .. }, A::ChosenOrder(order)) => {
            let mut each = order.clone();
            each.sort_unstable();
            each == (0..options.len()).collect::<Vec<_>>()
        }
        (K::ChooseTriggerOrder { options, .. } | K::ChooseCardType { options, .. } | K::ChooseCardName { options, .. }
            | K::AssignCombatDamage { options, .. } | K::ChooseDamageEffect { options, .. }, A::ChosenIndex(i, _)) => *i < options.len(),
        (K::ChoosePile { .. }, A::ChosenIndex(i, _)) => *i < 2,
        (K::DividePermanentsIntoPiles { permanents, .. }, A::ChosenSubset(pile)) => set(permanents, pile, 0..=permanents.len()),
        (K::ChooseObjectSet { options, min, max, .. }, A::ChosenObjectSet(chosen)) => set(options, chosen, *min..=*max),
        _ => false,
    }
}

/// CR 734.1, of an answer the question does not have: every kind of question
/// asked as something resolves, triggers or deals damage, asked of either
/// player, and an answer of every shape there is, naming nothing, one thing,
/// the same thing twice, or a place past the end. One that is not an answer
/// changes nothing, and the same is asked of the same player again; one that is
/// moves the game on. "Pay", said with nothing to pay with, was taken for
/// "don't".
#[test]
fn every_answer_a_question_does_not_have_leaves_it_asked() {
    let reg = cards();
    let asked: Vec<Vec<(&str, Game, String)>> = [P0, P1].iter().map(|&who| questions(&reg, who).into_iter()
        .map(|(what, g)| { let before = whole(&g.state); (what, g, before) }).collect()).collect();
    let kinds: std::collections::BTreeSet<String> = asked[0].iter()
        .map(|(_, g, _)| format!("{:?}", g.prompt().1).split([' ', '{']).next().unwrap().to_string()).collect();
    println!("{} kinds: {kinds:?}", kinds.len());
    assert_eq!(kinds.len(), 14, "all but the three a cast asks: {kinds:?}");
    let wrong = std::cell::Cell::new(0);
    every(&format!("each of the {} kinds of question asked but as a spell is cast, of either player; an answer \
        of each of the {} shapes, naming nothing, a card of the other player's hand, a land of their library, a \
        permanent, an offered object, the same twice, the first place, one past the last and one far past it", kinds.len(), 13), |e|
    {
        let who = e.one(&[P0, P1]);
        let (what, at, before) = &asked[usize::from(who.0)][e.of(asked[0].len())];
        let (player, kind) = at.prompt();
        assert_eq!(player, who, "{what}");
        let of = |zone: Zone, p: PlayerId| at.state.objects_in_zone(zone, p).iter().map(|o| o.id).min();
        let offered = at.legal().actions.iter().find_map(|a| match a {
            Action::ResolveChoice { choice: ResolvedChoice::ChosenCard(c) | ResolvedChoice::ChosenTarget(Some(Target::Object(c))) } => Some(*c),
            _ => None,
        }).or(match &kind {
            ResolutionChoiceKind::ChooseObjectSet { options, .. } => options.first().copied(),
            ResolutionChoiceKind::DividePermanentsIntoPiles { permanents, .. } => permanents.first().copied(),
            _ => None,
        });
        let things: Vec<ObjectId> = [of(Zone::Hand, other(who)), of(Zone::Library, other(who)),
            of(Zone::Battlefield, P0), of(Zone::Battlefield, P1), offered].into_iter().flatten().collect();
        let places = |e: &mut every::Every| {
            let last = match &kind {
                ResolutionChoiceKind::ChooseTriggerOrder { options, .. } | ResolutionChoiceKind::ChooseCardType { options, .. }
                | ResolutionChoiceKind::ChooseCardName { options, .. } | ResolutionChoiceKind::AssignCombatDamage { options, .. }
                | ResolutionChoiceKind::ChooseDamageEffect { options, .. } => options.len(),
                _ => 2,
            };
            e.one(&[0, last, usize::MAX])
        };
        let some = |e: &mut every::Every| {
            let thing = e.one(&things);
            e.one(&[vec![], vec![thing], vec![thing, thing]])
        };
        let answer = match e.of(13) {
            0 => ResolvedChoice::PayDecision(e.yes()),
            1 => ResolvedChoice::YesNoDecision(e.yes()),
            2 => ResolvedChoice::ChosenTarget(match e.of(3) {
                0 => None,
                1 => Some(Target::Illegal),
                _ => Some(obj(e.one(&things))),
            }),
            3 => ResolvedChoice::ChosenCard(e.one(&things)),
            4 => ResolvedChoice::ChosenIndex(places(e), String::new()),
            5 => ResolvedChoice::ChosenOrder(e.one(&[vec![], vec![0], vec![0, 0], vec![1, 2], vec![0, 1, 2]])),
            6 => ResolvedChoice::ChosenSubset(some(e)),
            7 => ResolvedChoice::ChosenObjectSet(some(e)),
            8 => ResolvedChoice::ChosenExileSet(some(e)),
            9 => ResolvedChoice::ChosenTargetSet(some(e).into_iter().map(obj).collect()),
            10 => ResolvedChoice::XFunding(mtg_engine::funding::FundingResponse::default()),
            11 => ResolvedChoice::CancelCast,
            // A player for a target, where none is offered.
            _ => ResolvedChoice::ChosenTarget(Some(Target::Player(PlayerId(2)))),
        };
        let mut g = at.clone();
        g.act(who, &Action::ResolveChoice { choice: answer.clone() });
        if answers(at, &kind, &answer) {
            assert!(whole(&g.state) != *before, "{what}: {answer:?} is an answer, and nothing came of it");
            return;
        }
        wrong.set(wrong.get() + 1);
        unchanged(&whole(&g.state), before, &format_args!("{what}: {answer:?}\n{}", g.log()));
    });
    println!("{} of them no answer", wrong.get());
}

/// CR 734.1 where a player is to name cards of their hand: to discard down to
/// seven (514.1), and to put on the bottom of their library after a mulligan
/// (103.5). As many as they are told to, each a card of their hand and none
/// twice, are discarded or put there, in the order named; any other list moves
/// nothing, and the same is asked again.
#[test]
fn every_list_of_cards_that_is_not_the_cards_asked_for_moves_none_and_is_asked_again() {
    let reg = cards();
    let after_mulligans = |who: PlayerId, n: usize| {
        let deck = || Decklist { entries: vec![("Forest".to_string(), 40)] };
        let state = engine::setup_game(&GameConfig {
            player_names: vec!["P0".into(), "P1".into()], decklists: vec![deck(), deck()],
            starting_life: 20, starting_player: Some(P0), rng_seed: Some(7),
        }, &reg);
        let mut g = Game { state, reg: reg.clone() };
        loop {
            match g.state.awaiting_action.clone() {
                Some(AwaitingAction::MulliganDecision { player }) =>
                    g.act(player, &if player == who { Action::MulliganMull } else { Action::MulliganKeep }),
                Some(AwaitingAction::BottomAfterMulligan { player, count }) => {
                    assert_eq!(player, who);
                    if count == n { return g; }
                    let cards = g.held(who)[..count].to_vec();
                    g.act(who, &Action::BottomCards { cards });
                }
                other => panic!("before the game: {other:?}"),
            }
        }
    };
    let over_seven = |who: PlayerId, n: usize| {
        let mut g = Game::new(&reg, Step::EndStep, who);
        for _ in 0..7 + n { g.hand("Forest", who); }
        g.hand("Forest", other(who));
        for p in [P0, P1] { g.library("Forest", p, 5); }
        g.start();
        g.until("the discard", |g| matches!(g.state.awaiting_action, Some(AwaitingAction::DiscardToHandSize { .. })));
        g
    };
    let at = [P0, P1].map(|who| [1, 2].map(|n| [over_seven(who, n), after_mulligans(who, n)]));
    every("one or two cards to discard to hand size, and to put on the bottom after a mulligan, for either player; each \
           list, from none to one card more than that, of three cards of the hand, one of the other player's hand and \
           one of the player's library", |e| {
        let (who, n, mulligan) = (e.one(&[P0, P1]), e.number(1..=2) as usize, e.yes());
        let mut g = at[usize::from(who.0)][n - 1][usize::from(mulligan)].clone();
        let held = g.held(who);
        let library = g.state.get_player(who).library_order.clone();
        let of = [held[0], held[1], held[2], g.held(other(who))[0], library[0]];
        let cards: Vec<ObjectId> = (0..e.of(n + 2)).map(|_| e.one(&of)).collect();
        let right = cards.len() == n && cards.iter().enumerate().all(|(i, c)| held.contains(c) && !cards[..i].contains(c));
        let before = whole(&g.state);
        let action = if mulligan { Action::BottomCards { cards: cards.clone() } } else { Action::DiscardCards { cards: cards.clone() } };
        let mut asked = Vec::new();
        engine::resume_game_loop(&mut g.state, &g.reg, |s, p, _| {
            asked.push(p);
            if asked.len() == 1 { return action.clone(); }
            if !right { unchanged(&whole(s), &before, &format_args!("{action:?}")); }
            Action::AbandonGame
        });
        assert_eq!(asked[0], who);
        if !right {
            assert_eq!(asked, [who, who], "{action:?}");
            return;
        }
        assert!(cards.iter().all(|c| !g.held(who).contains(c)) && g.held(who).len() == held.len() - n, "{action:?}\n{}", g.log());
        let player = g.state.get_player(who);
        if mulligan {
            assert_eq!(player.library_order, [library, cards].concat(), "{}", g.log());
        } else {
            assert_eq!(player.graveyard_order, cards, "{}", g.log());
        }
    });
}

/// Whether `action` is one of this moment: a row of what is offered, or a
/// declaration of who can attack or block here, all of those who must among
/// them and none against menace alone.
fn of_this_moment(legal: &LegalActions, action: &Action) -> bool {
    match (action, &legal.combat_prompt) {
        (Action::DeclareAttackers { attackers, .. }, Some(CombatPrompt::ChooseAttackers { eligible, must_attack, defending_player, .. })) =>
            attackers.iter().all(|(a, at)| eligible.contains(a) && at == defending_player)
                && must_attack.iter().all(|m| attackers.iter().any(|(a, _)| a == m)),
        (Action::DeclareBlockers { assignments }, Some(CombatPrompt::ChooseBlockers { legal_blocks, min_blockers, .. })) =>
            assignments.iter().all(|(b, a)| legal_blocks.get(b).is_some_and(|may| may.contains(a))
                && assignments.iter().filter(|(_, of)| of == a).count() >= min_blockers.get(a).map_or(1, |&n| n as usize)),
        (Action::DiscardCards { cards } | Action::BottomCards { cards }, _) => legal.set_prompt.as_ref().is_some_and(|p|
            (p.kind == SetPromptKind::DiscardToHandSize) == matches!(action, Action::DiscardCards { .. })
                && cards.len() == p.min && cards.iter().all(|c| p.options.contains(c))),
        _ => legal.actions.contains(action) || legal.mana_ability_copies.contains(action),
    }
}

/// CR 734.1 at every decision of a game: an action the moment does not have,
/// each that was offered or taken at another decision of the game among them,
/// changes nothing, and the same player is asked the same again. What an open
/// question has for an answer is the range before this one.
#[test]
fn every_action_of_another_moment_is_reversed_and_the_player_asked_again() {
    let reg = cards();
    const MOST: usize = 60;
    let of: Vec<(PlayerId, Game, LegalActions, String)> = decisions(&reg, P0, &DECK, false, MOST).into_iter()
        .map(|(asked, g)| { let (legal, before) = (g.legal(), whole(&g.state)); (asked, g, legal, before) }).collect();
    let mut actions: Vec<Action> = Vec::new();
    for (_, _, legal, _) in &of {
        for a in legal.actions.iter().cloned().chain([some_answer(legal, &mut 3)]) {
            // To concede has no moment of its own (104.3a, above).
            if a != Action::Concede && !actions.contains(&a) { actions.push(a); }
        }
    }
    println!("{} actions", actions.len());
    every(&format!("each of the first {MOST} decisions of a game from its opening hands; each of the {} actions \
        offered or taken at any of them but to concede, and but an answer where a question is open", actions.len()), |e|
    {
        let (asked, at, legal, before) = &of[e.of(MOST)];
        let tried: Vec<&Action> = actions.iter()
            .filter(|a| legal.resolution_prompt.is_none() || !matches!(a, Action::ResolveChoice { .. })).collect();
        let action = e.one(&tried).clone();
        let taken = of_this_moment(legal, &action);
        let mut g = at.clone();
        let mut questions = 0;
        engine::resume_game_loop(&mut g.state, &g.reg, |s, p, _| {
            questions += 1;
            if questions == 1 { return action.clone(); }
            if !taken {
                assert_eq!(p, *asked, "the same player is asked again");
                unchanged(&whole(s), before, &format_args!("{action:?}"));
            }
            Action::AbandonGame
        });
        if taken {
            assert!(g.over() || whole(&g.state) != *before, "{action:?} is taken");
        } else {
            assert_eq!(questions, 2, "asked again, of {action:?}");
        }
    });
}
