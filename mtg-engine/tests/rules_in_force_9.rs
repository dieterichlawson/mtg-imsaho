//! Ranges of the rules of objects and their abilities (parts 108 to 604 of
//! the Comprehensive Rules in force, effective November 6, 2026) that the
//! ledger had single games for: each `every_` test plays every combination
//! of what its rule ranges over, through the engine's own game loop as in
//! `rules_in_force_3.rs`, and works out what must come of it from the
//! rule's words and the cards' Oracle text.

mod common;
#[path = "common/every.rs"]
mod every;

use common::*;
use every::every;
use mtg_engine::actions::{Action, CombatPrompt, ResolvedChoice, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine::{self, LegalActions};
use mtg_engine::state::{AwaitingAction, GameResult, ResolutionChoiceKind, StackEntry};
use mtg_engine::types::*;
use std::rc::Rc;

/// A game played one decision at a time through the engine's loop.
#[derive(Clone)]
struct Game {
    state: GameState,
    reg: Rc<CardRegistry>,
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
    fn lands(&mut self, name: &str, who: PlayerId, n: usize) {
        for _ in 0..n { self.put(name, who); }
    }
    fn hand(&mut self, name: &str, who: PlayerId) -> ObjectId {
        spell_in_hand(&mut self.state, &self.reg, name, who)
    }
    fn library(&mut self, name: &str, who: PlayerId, n: usize) -> Vec<ObjectId> {
        let ids = stock_library_with(&mut self.state, &self.reg, who, name, n);
        for &id in &ids { self.state.get_object_mut(id).unwrap().name = name.into(); } // as a deck's cards have
        ids
    }
    fn graveyard(&mut self, name: &str, who: PlayerId) -> ObjectId {
        named_card_in_graveyard(&mut self.state, &self.reg, name, who)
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
    /// The game with priority at `who` in this round, this one left as it is.
    fn given(&self, who: PlayerId) -> Self {
        let mut g = self.clone();
        g.give_priority(who);
        g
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
            .unwrap_or_else(|| panic!("{} at {targets:?} is not offered; offered {:?}\n{}",
                self.state.obj_name(spell), legal.actions, self.log())).clone();
        self.act(who, &action);
    }
    /// The same, paid for with mana put into the pool for it: exactly its cost.
    fn cast_paid(&mut self, who: PlayerId, spell: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        let name = self.state.get_object(spell).unwrap().name.clone();
        add_mana_for(&mut self.state, &self.reg, &name, who);
        self.cast(who, spell, targets);
        // Where casting it asks something, it is paid for after the answer.
        assert!(self.state.awaiting_action.is_some() || self.state.get_player(who).mana_pool.mana.values().all(|&n| n == 0),
            "{:?}", self.state.get_player(who).mana_pool);
    }
    /// Whether `who`, who has priority, may cast `spell` at something or nothing.
    fn may_cast(&self, who: PlayerId, spell: ObjectId) -> bool {
        self.holder() == who && self.legal().actions.iter()
            .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell))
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
    /// Whether `who` has priority and may activate ability `index` of `source`.
    fn may_activate(&self, who: PlayerId, source: ObjectId, index: usize) -> bool {
        self.holder() == who && !self.activations(source, index).is_empty()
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

    /// Whether a player has priority in `step`.
    fn at(&self, step: Step) -> bool {
        self.state.step == step && self.state.awaiting_action.is_none() && self.state.priority_player.is_some()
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
    fn attack(&mut self, attackers: &[ObjectId]) {
        self.advance_to(Step::DeclareAttackers);
        let active = self.state.active_player;
        let defender = self.state.opponent(active);
        assert!(matches!(self.legal().combat_prompt, Some(CombatPrompt::ChooseAttackers { .. })), "no attack to declare");
        self.act(active, &Action::DeclareAttackers {
            attackers: attackers.iter().map(|&a| (a, defender)).collect(), planeswalker_attacks: vec![] });
    }
    fn block(&mut self, blocks: &[(ObjectId, ObjectId)]) {
        self.advance_to(Step::DeclareBlockers);
        let defender = self.state.opponent(self.state.active_player);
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
    fn colorless(&self, who: PlayerId) -> u32 {
        self.state.get_player(who).mana_pool.mana.get(&ManaType::Colorless).copied().unwrap_or(0)
    }
    fn tapped(&self, id: ObjectId) -> bool { self.state.get_object(id).unwrap().tapped }
    fn tokens(&self, who: PlayerId) -> Vec<ObjectId> {
        self.state.objects_in_id_order().iter()
            .filter(|o| o.zone == Zone::Battlefield && o.controller == who && o.is_token).map(|o| o.id).collect()
    }
    fn log(&self) -> String {
        self.state.game_log.iter().rev().take(40).rev().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}

fn cards() -> Rc<CardRegistry> { Rc::new(registry()) }
fn obj(id: ObjectId) -> Target { Target::Object(id) }
fn other(p: PlayerId) -> PlayerId { if p == P0 { P1 } else { P0 } }

/// The steps in which a player always receives priority, in the order of a turn.
const STEPS: [Step; 10] = [Step::Upkeep, Step::Draw, Step::PrecombatMain, Step::BeginCombat, Step::DeclareAttackers,
    Step::DeclareBlockers, Step::CombatDamage, Step::EndCombat, Step::PostcombatMain, Step::EndStep];

// ------------------------------------------------------- 602.5e: as an instant

/// CR 602.5e: "Activated abilities that read 'Activate only as an instant'
/// mean the player must follow the timing rules for casting an instant
/// spell, though the ability isn't actually an instant. The player doesn't
/// actually need to have an instant card that they could cast." Those rules
/// are one: "A player may cast an instant spell any time they have priority"
/// (117.1a). Deranged Assistant prints it, "{T}, Mill a card: Add {C}", so
/// its controller may activate it exactly when they have priority, the {T}
/// can be paid (602.5a) and there is a card to mill (701.17b). An instant in
/// the same hand can be cast in those moments and no others.
#[test]
fn every_moment_with_priority_is_right_for_deranged_assistant_and_no_other() {
    let reg = cards();
    let done = std::cell::Cell::new(0);
    every("Deranged Assistant of either player, ready, tapped, or come this turn, with a card in the library or none and an \
           instant in hand or none, in each step in which a player has priority of either player's turn, the stack empty or \
           with a spell of either player's on it, at each player's priority", |e| {
        let active = e.one(&[P0, P1]);
        let who = e.one(&[P0, P1]);
        let step = e.one(&STEPS);
        let spell = e.one(&[None, Some(P0), Some(P1)]);
        let holder = e.one(&[P0, P1]);
        let state = e.one(&["ready", "tapped", "new"]);
        let (library, instant) = (e.yes(), e.yes());

        let mut g = Game::new(&reg, Step::Upkeep, active);
        let assistant = g.put("Deranged Assistant", who);
        g.state.get_object_mut(assistant).unwrap().summoning_sick = state == "new";
        g.state.get_object_mut(assistant).unwrap().tapped = state == "tapped";
        let bears = g.put("Grizzly Bears", active);
        let bolts = [P0, P1].map(|p| { g.put("Mountain", p); g.hand("Lightning Bolt", p) });
        g.put("Plains", who);
        let swords = instant.then(|| g.hand("Swords to Plowshares", who));
        g.library("Forest", active, 1);
        g.start();
        while !g.at(step) {
            if matches!(g.state.awaiting_action, Some(AwaitingAction::DeclareAttackers)) { g.attack(&[bears]); } else { g.do_nothing(); }
        }
        // The libraries are as the game says once the draws are done.
        for p in [P0, P1] {
            for card in std::mem::take(&mut g.state.get_player_mut(p).library_order) { g.state.objects.remove(&card); }
        }
        let top = library.then(|| g.library("Island", who, 1)[0]);
        if let Some(p) = spell { g.cast(p, bolts[usize::from(p.0)], &[Target::Player(other(who))]); }
        g.give_priority(holder);

        let instant_now = holder == who;
        if let Some(swords) = swords { assert_eq!(g.may_cast(who, swords), instant_now, "an instant, at {step:?}"); }
        let may = instant_now && state == "ready" && library;
        assert_eq!(g.may_activate(who, assistant, 0), may, "{step:?} of p{}, p{} has priority, {state}", active.0, holder.0);
        assert!(!g.may_activate(other(who), assistant, 0), "nobody else's");
        if !may { return; }

        // It is no mana ability (605.1a), so it uses the stack; the costs
        // are paid at once.
        let below = g.state.stack.len();
        g.activate(who, assistant, 0, &[]);
        assert_eq!((g.tapped(assistant), g.zone(top.unwrap())), (true, Some(Zone::Graveyard)));
        assert_eq!((g.state.stack.len(), g.colorless(who)), (below + 1, 0));
        g.resolve_top();
        assert_eq!((g.state.stack.len(), g.colorless(who)), (below, 1), "{}", g.log());
        assert_eq!(g.colorless(other(who)), 0);
        done.set(done.get() + 1);
    });
    assert_eq!(done.get(), 2 * 2 * 10 * 3 * 2, "each moment its controller has priority in, with an instant and without");
}

/// CR 602.5e, 117.1a: nor is a payment a moment with priority. "Mana
/// abilities" alone may be activated "whenever a rule or effect asks for a
/// mana payment" (605.3a), and the Assistant's is none (605.1a). So with it
/// as the only source of the mana, a spell or an ability that costs {1}
/// cannot be begun, and what asks for {1} as something resolves cannot be
/// paid; with a Mountain beside it, each of them is paid by the Mountain.
#[test]
fn no_payment_is_made_with_deranged_assistant() {
    let reg = cards();
    every("a payment of {1} asked of either player for a spell, for an ability, by Mentor of the Meek's trigger and by \
           Frightful Delusion, with Deranged Assistant ready and a Mountain beside it or none", |e| {
        let who = e.one(&[P0, P1]);
        let what = e.one(&["spell", "ability", "trigger", "delusion"]);
        let mountain = e.yes();
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let assistant = g.put("Deranged Assistant", who);
        let top = g.library("Forest", who, 2);
        let spell = g.hand("Blazing Torch", who);
        let clue = g.put("Traveler's Amulet", who);
        g.put("Mentor of the Meek", who);
        let traveler = g.hand("Doomed Traveler", who);
        let delusion = g.hand("Frightful Delusion", other(who));
        g.lands("Island", other(who), 3);
        let land = mountain.then(|| g.put("Mountain", who));
        if matches!(what, "trigger" | "delusion") { g.put("Plains", who); }
        g.start();
        match what {
            "spell" => {
                assert_eq!(g.may_cast(who, spell), mountain, "Blazing Torch costs {{1}}");
                if mountain { g.cast(who, spell, &[]); assert_eq!(g.zone(spell), Some(Zone::Stack)); }
            }
            "ability" => {
                assert_eq!(g.may_activate(who, clue, 0), mountain, "Traveler's Amulet's ability costs {{1}}");
                if mountain { g.activate(who, clue, 0, &[]); assert_eq!(g.zone(clue), Some(Zone::Graveyard)); }
            }
            _ => {
                g.cast(who, traveler, &[]);
                if what == "delusion" { g.cast(other(who), delusion, &[obj(traveler)]); }
                g.resolve_top();
                if what == "trigger" { g.resolve_top(); }
                // "Yes" is offered only to a player who can pay, and is paid
                // with the land; Mentor does not ask one who cannot.
                if mountain || what == "delusion" {
                    let (asked, question) = g.prompt();
                    assert_eq!(asked, who);
                    let yes = match question {
                        ResolutionChoiceKind::PayOrNot { .. } => ResolvedChoice::PayDecision(true),
                        ResolutionChoiceKind::YesNo { .. } => ResolvedChoice::YesNoDecision(true),
                        _ => panic!("{question:?}"),
                    };
                    let offered = g.legal().actions.contains(&Action::ResolveChoice { choice: yes.clone() });
                    assert_eq!(offered, mountain, "{what}: {:?}", g.legal().actions);
                    g.answer(yes);
                    // Said with nothing to pay it, "yes" is no answer
                    // (118.3), and what is left is "no".
                    if !mountain {
                        assert!(g.state.awaiting_action.is_some(), "{what}: the question is open still\n{}", g.log());
                        g.answer(ResolvedChoice::PayDecision(false));
                    }
                    assert!(g.state.awaiting_action.is_none(), "{:?}", g.state.awaiting_action);
                } else {
                    assert!(g.state.awaiting_action.is_none(), "{:?}", g.state.awaiting_action);
                }
                // Paid for: Mentor's card is drawn, or the Traveler not countered.
                let paid = if what == "trigger" { g.zone(top[0]) == Some(Zone::Hand) } else { g.zone(traveler) == Some(Zone::Stack) };
                assert_eq!(paid, mountain, "{what}\n{}", g.log());
            }
        }
        if let Some(land) = land { assert!(g.tapped(land), "the Mountain paid"); }
        assert!(!g.tapped(assistant), "{what}: the Assistant pays for nothing\n{}", g.log());
        assert!(top.iter().all(|&c| g.zone(c) != Some(Zone::Graveyard)), "and mills nothing");
    });
}

// ------------------- 602.5b: a restriction stays when the controller changes

/// CR 602.5b: "If an activated ability has a restriction on its use (for
/// example, 'Activate only once each turn'), the restriction continues to
/// apply to that object even if its controller changes." Darkthicket Wolf
/// is the pool's: in p's turn it goes from the other player to p, by
/// Traitorous Blood or p's Olivia Voldaren, and back again by the other's
/// Olivia or not. Whoever used it, and whenever, nobody may again that turn;
/// and in the next whoever controls it may.
#[test]
fn every_wolf_is_used_once_a_turn_whoever_controls_it() {
    let reg = cards();
    every("Darkthicket Wolf of either player's, taken in the other's main phase by Traitorous Blood or Olivia Voldaren and \
           taken back by the first player's Olivia or not, used by its controller of the moment before the first change, \
           between them, after them or not at all, that turn and the next", |e| {
        let first = e.one(&[P0, P1]);
        let taker = other(first);
        let blood = e.yes();
        let back = e.yes();
        let used = e.one(if back { &[None, Some(0), Some(1), Some(2)][..] } else { &[None, Some(0), Some(1)] });

        let mut g = Game::new(&reg, Step::PrecombatMain, taker);
        let wolf = g.put("Darkthicket Wolf", first);
        let olivias = [P0, P1].map(|p| g.put("Olivia Voldaren", p));
        let steal = g.hand("Traitorous Blood", taker);
        for p in [P0, P1] {
            g.lands("Mountain", p, 6);
            g.lands("Swamp", p, 5);
            g.lands("Forest", p, 6);
            g.library("Forest", p, 3);
        }
        g.start();
        // One player's Olivia: "becomes a Vampire", then "Gain control of target Vampire".
        let take = |g: &mut Game, by: PlayerId| for index in [0, 1] {
            g.activate(by, olivias[usize::from(by.0)], index, &[obj(wolf)]);
            g.resolve_top();
        };
        let mut use_left = true;
        let mut check = |g: &mut Game, moment: usize, holds: PlayerId| {
            assert_eq!(g.controller(wolf), holds, "{}", g.log());
            assert_eq!(g.given(holds).may_activate(holds, wolf, 0), use_left,
                "moment {moment}, used at {used:?}, controlled by p{}", holds.0);
            assert!(!g.given(other(holds)).may_activate(other(holds), wolf, 0), "nobody else's");
            if used == Some(moment) {
                g.activate(holds, wolf, 0, &[]);
                g.resolve_top();
                use_left = false;
            }
        };
        // So that it stands both Olivias' bites.
        g.state.add_counters(wolf, CounterType::PlusOnePlusOne, 1);
        check(&mut g, 0, first);
        if blood { g.cast(taker, steal, &[obj(wolf)]); g.resolve_top(); } else { take(&mut g, taker); }
        check(&mut g, 1, taker);
        if back { take(&mut g, first); check(&mut g, 2, first); }
        let holds = if back { first } else { taker };
        assert_eq!(g.given(holds).may_activate(holds, wolf, 0), use_left);
        g.next_main();
        // Traitorous Blood's control ends with the turn.
        let holds = if back || blood { first } else { taker };
        assert_eq!(g.controller(wolf), holds, "{}", g.log());
        assert!(g.given(holds).may_activate(holds, wolf, 0), "a new turn");
    });
}

/// CR 602.5b, of the pool's other restrictions, each of which reads the
/// player who controls the creature now and no other: Skirsdag High
/// Priest, "Activate only if a creature died this turn", Bloodline Keeper,
/// "Activate only if you control five or more Vampires", and Brain Weevil,
/// "Activate only as a sorcery" (307.5: priority, their own main phase, an
/// empty stack).
#[test]
fn every_restriction_goes_with_the_creature_to_the_player_who_takes_it() {
    let reg = cards();
    let offered = std::cell::Cell::new(0);
    every("Skirsdag High Priest, Bloodline Keeper and Brain Weevil of either player's, taken in the other's main phase by \
           Traitorous Blood or Olivia Voldaren, a creature having died that turn or none, and four or five Vampires each player's \
           with it: before that, after it, with a spell on the stack, in the end step and in the next turn, at each player's priority", |e| {
        let first = e.one(&[P0, P1]);
        let taker = other(first);
        let name = e.one(&["Skirsdag High Priest", "Bloodline Keeper", "Brain Weevil"]);
        let blood = e.yes();
        let died = name == "Skirsdag High Priest" && e.yes();
        let five = if name == "Bloodline Keeper" { [e.yes(), e.yes()] } else { [false, false] };
        // The Keeper's first ability is "{T}: Create a 2/2 black Vampire".
        let index = usize::from(name == "Bloodline Keeper");

        let mut g = Game::new(&reg, Step::PrecombatMain, taker);
        let it = g.put(name, first);
        let olivia = g.put("Olivia Voldaren", taker);
        for p in [P0, P1] {
            g.put("Glorious Anthem", p); // so that one damage kills nothing
            // Vampires: the Keeper, Olivia on her side, and as many as it takes.
            let more = if five[usize::from(p.0)] { 4 } else { 3 } - usize::from(p == taker);
            if name == "Bloodline Keeper" { for _ in 0..more { g.put("Night Revelers", p); } }
            g.lands("Swamp", p, 6);
            g.lands("Mountain", p, 8);
            for _ in 0..2 { g.put("Grizzly Bears", p); }
            g.library("Forest", p, 3);
        }
        let victim = g.put("Goblin Piker", first);
        let steal = g.hand("Traitorous Blood", taker);
        let bolts = [g.hand("Lightning Bolt", taker), g.hand("Lightning Bolt", taker)];
        g.start();
        if died { g.cast(taker, bolts[0], &[obj(victim)]); g.resolve_top(); assert_eq!(g.zone(victim), Some(Zone::Graveyard)); }

        // Who may activate it, asked of each player with priority.
        let mut arrived = false; // under its controller's control since their turn began, or with haste
        let check = |g: &Game, holds: PlayerId, arrived: bool, died: bool| {
            assert_eq!(g.controller(it), holds, "{}", g.log());
            let main = matches!(g.state.step, Step::PrecombatMain | Step::PostcombatMain);
            let may = match name {
                "Skirsdag High Priest" => died && !arrived,
                "Bloodline Keeper" => five[usize::from(holds.0)],
                _ => main && g.state.active_player == holds && g.state.stack.is_empty(),
            };
            for p in [P0, P1] {
                let h = g.given(p);
                assert_eq!(h.may_activate(p, it, index), may && p == holds,
                    "{name} of p{}, at p{}'s priority in p{}'s {:?}, {} on the stack\n{}",
                    holds.0, p.0, g.state.active_player.0, g.state.step, g.state.stack.len(), h.log());
                offered.set(offered.get() + usize::from(may && p == holds));
            }
        };
        check(&g, first, arrived, died);
        if blood {
            g.cast(taker, steal, &[obj(it)]);
            check(&g, first, arrived, died);
            g.resolve_top();
        } else {
            for i in 0..2 {
                g.activate(taker, olivia, i, &[obj(it)]);
                check(&g, first, arrived, died);
                g.resolve_top();
            }
            arrived = true;
        }
        check(&g, taker, arrived, died);
        g.cast(taker, bolts[1], &[Target::Player(first)]);
        check(&g, taker, arrived, died);
        g.resolve_top();
        g.advance_to(Step::EndStep);
        check(&g, taker, arrived, died);
        // The first player's turn: Traitorous Blood's control has ended, and
        // the creature has been its owner's since the turn began; Olivia's
        // goes on, and "since the start of their most recent turn" is not yet.
        g.next_main();
        check(&g, if blood { first } else { taker }, !blood, false);
        // The taker's next turn, whoever has it: nothing has died in it.
        g.next_main();
        check(&g, if blood { first } else { taker }, false, false);
    });
    assert!(offered.get() > 0);
}

// ---------------------- 603.2a: triggered where nothing may be activated

impl Game {
    /// `who` casts Nevermore, chooses `name`, and has it on the battlefield.
    fn nevermore(&mut self, who: PlayerId, name: &str) {
        let it = self.hand("Nevermore", who);
        self.cast(who, it, &[]);
        self.resolve_top();
        let ResolutionChoiceKind::ChooseCardName { options, .. } = self.prompt().1 else { panic!("{:?}", self.prompt()) };
        let i = options.iter().position(|o| o == name).unwrap_or_else(|| panic!("{name} is not among the names"));
        self.answer(ResolvedChoice::ChosenIndex(i, name.to_string()));
        assert_eq!(self.zone(it), Some(Zone::Battlefield), "{}", self.log());
    }
}

/// Every card of the pool that prints a triggered ability of `kind`, or of
/// any, on its front face and is of `card_type`.
fn printing_a_trigger(reg: &CardRegistry, card_type: CardType, kind: Option<&mtg_engine::cards::TriggerKind>) -> Vec<String> {
    let mut names: Vec<String> = reg.all_names().iter().map(|n| (*n).to_string()).collect();
    names.sort();
    names.retain(|n| {
        let id = reg.get_id_by_name(n).unwrap();
        let data = reg.get(id).unwrap().card_data();
        data.card_types.contains(&card_type) && data.triggered_abilities.iter().any(|t| kind.is_none_or(|k| t.kind == *k))
    });
    names
}

/// CR 603.2a: "Because they aren't cast or activated, triggered abilities
/// can trigger even when it isn't legal to cast spells and activate
/// abilities. Effects that preclude abilities from being activated don't
/// affect them." Stony Silence is the pool's such effect, "Activated
/// abilities of artifacts can't be activated", and Nevermore keeps spells
/// from being cast. Every artifact of the pool with a triggered ability has
/// it trigger under them, and do all it says.
#[test]
fn every_artifacts_triggered_ability_triggers_and_resolves_under_stony_silence() {
    let reg = cards();
    let names = ["Creepy Doll", "Galvanic Juggernaut", "Geistcatcher's Rig", "Trepanation Blade", "Witchbane Orb", "Wooden Stake"];
    assert_eq!(printing_a_trigger(&reg, CardType::Artifact, None), names, "every artifact with a triggered ability");
    every("each artifact of the pool that prints a triggered ability, of either player's, in each player's turn it can trigger in, \
           with Stony Silence of neither player's, of one's, of the other's or of both, and with Nevermore naming the artifact or \
           none (but for Witchbane Orb, which nothing but a cast brings in), the flip of Creepy Doll won or lost", |e| {
        let name = e.one(&names);
        let who = e.one(&[P0, P1]);
        // What enters or attacks does so in its controller's own turn.
        let own = matches!(name, "Geistcatcher's Rig" | "Witchbane Orb" | "Trepanation Blade");
        let active = if own { who } else { e.one(&[P0, P1]) };
        let silences = e.some(&[P0, P1]);
        let nevermore = name != "Witchbane Orb" && e.yes();
        let foe = other(who);

        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        for land in ["Plains", "Swamp", "Mountain"] { g.lands(land, active, 7); }
        for p in [P0, P1] { g.library("Forest", p, 3); }
        for &p in &silences { g.put("Stony Silence", p); }
        let gone = |g: &Game, id: ObjectId| g.zone(id) == Some(Zone::Graveyard);
        // The setup: what the ability belongs to, what sets it off, and what is to come of it.
        let artifact = match name {
            "Geistcatcher's Rig" => g.graveyard(name, who),
            "Witchbane Orb" => g.hand(name, who),
            _ => g.put(name, who),
        };
        let ours = g.put("Kalonian Tusker", who); // 3/3
        let theirs = g.put("Markov Patrician", foe); // a 3/1 Vampire
        let flier = g.put("Chapel Geist", foe); // a 2/3 with flying
        let curses = [who, foe].map(|p| {
            let curse = g.put("Curse of Death's Hold", foe);
            g.state.get_object_mut(curse).unwrap().attached_to_player = Some(p);
            if name != "Witchbane Orb" { g.state.objects.remove(&curse); }
            curse
        });
        if matches!(name, "Trepanation Blade" | "Wooden Stake") { g.state.get_object_mut(artifact).unwrap().attached_to = Some(ours); }
        if name == "Galvanic Juggernaut" { g.state.get_object_mut(artifact).unwrap().tapped = true; }
        let bolt = g.hand("Lightning Bolt", active);
        let rites = g.hand("Unburial Rites", active);
        g.start();
        if nevermore {
            // Land for three more, so that what it names is all it stops.
            g.lands("Plains", active, 3);
            let copy = g.hand(name, active);
            g.lands("Swamp", active, 6);
            assert!(g.may_cast(active, copy), "before Nevermore");
            g.nevermore(active, name);
            assert!(!g.may_cast(active, copy), "it isn't legal to cast it");
        }
        let ring = g.put("Sol Ring", who); // now, so that it paid for nothing
        // Under Stony Silence the Ring's ability cannot be activated.
        assert_eq!(g.given(who).may_activate(who, ring, 0), silences.is_empty(), "the Ring's is an activated ability");

        match name {
            "Galvanic Juggernaut" => {
                g.cast(active, bolt, &[obj(theirs)]);
                g.resolve_top();
                assert_eq!((gone(&g, theirs), g.triggers()), (true, vec![artifact]), "{}", g.log());
                assert!(g.tapped(artifact));
                g.resolve_top();
                assert!(!g.tapped(artifact), "\"untap this creature\"");
            }
            "Geistcatcher's Rig" => {
                g.cast(active, rites, &[obj(artifact)]);
                g.resolve_top();
                while g.state.awaiting_action.is_none() { g.pass(); }
                g.choose(obj(flier));
                if g.state.awaiting_action.is_none() && !g.state.stack.is_empty() {
                    assert_eq!(g.triggers(), [artifact], "{}", g.log());
                    g.resolve_top();
                }
                if let Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::YesNo { .. }, .. }) = &g.state.awaiting_action {
                    g.answer(ResolvedChoice::YesNoDecision(true));
                }
                assert!(gone(&g, flier), "4 damage to the Geist\n{}", g.log());
            }
            "Witchbane Orb" => {
                g.cast(active, artifact, &[]);
                g.resolve_top();
                assert_eq!(g.triggers(), [artifact], "{}", g.log());
                g.resolve_top();
                assert_eq!(curses.map(|c| g.zone(c)), [Some(Zone::Graveyard), Some(Zone::Battlefield)], "the Curse on its controller alone");
            }
            "Trepanation Blade" => {
                // The defending player reveals two cards that are no land and the first Forest.
                let top = [g.hand("Grizzly Bears", foe), g.hand("Lightning Bolt", foe)];
                for card in top { g.state.put_into_library(card, mtg_engine::state::LibraryPosition::Top, &g.reg); }
                g.attack(&[ours]);
                assert_eq!(g.triggers(), [artifact], "{}", g.log());
                g.resolve_top();
                assert_eq!(g.pt(ours), (6, 3), "+1/+0 for each of the three\n{}", g.log());
                assert!(top.iter().all(|&c| gone(&g, c)));
                assert_eq!(g.state.get_player(foe).library_order.len(), 2);
            }
            "Wooden Stake" | "Creepy Doll" => {
                let win = name == "Creepy Doll" && e.yes();
                // The Doll or the staked Tusker, blocking or blocked by the Vampire.
                let fighter = if name == "Creepy Doll" { artifact } else { ours };
                let (attacker, blocker) = if active == who { (fighter, theirs) } else { (theirs, fighter) };
                g.attack(&[attacker]);
                g.block(&[(blocker, attacker)]);
                if name == "Wooden Stake" {
                    assert_eq!(g.triggers(), [artifact], "{}", g.log());
                    g.resolve_top();
                    assert!(gone(&g, theirs), "\"destroy that creature\"\n{}", g.log());
                } else {
                    // The Patrician's toughness is 1; three more counters
                    // have it outlive the Doll's 1 damage.
                    g.state.add_counters(theirs, CounterType::PlusOnePlusOne, 3);
                    g.advance_to(Step::CombatDamage);
                    assert_eq!(g.triggers(), [artifact], "{}", g.log());
                    rig_next_coin_flip(&mut g.state, win);
                    g.resolve_top();
                    assert_eq!(gone(&g, theirs), win, "destroyed if the flip is won\n{}", g.log());
                }
            }
            _ => unreachable!(),
        }
        assert!(silences.is_empty() || !g.given(who).may_activate(who, ring, 0), "and still not");
    });
}

// ------------------------------- 205.4b: supertypes stay when types change

/// CR 205.4b: "An object's supertype is independent of its card type and
/// subtype [...]. Changing an object's card types or subtypes won't change
/// its supertypes." What the pool gives a creature is a subtype, "becomes a
/// Vampire in addition to its other types" (Olivia Voldaren), and a subtype
/// and a color, "black Zombies in addition to their other colors and types"
/// (Grimoire of the Dead). A legendary creature is legendary after either
/// or both, and one that is not does not become it: which the legend rule
/// (704.5j) shows, as soon as its controller has another of its name.
#[test]
fn every_legend_given_types_and_colors_is_a_legend_still() {
    let reg = cards();
    let legends = printing_supertype(&reg, Supertype::Legendary);
    assert_eq!(legends, ["Geist of Saint Traft", "Grimgrin, Corpse-Born", "Mikaeus, the Lunarch", "Olivia Voldaren"],
        "every legendary creature of the pool");
    every("each legendary creature of the pool and one creature that is not, of either player's, returned by Grimoire of the Dead \
           or not and bitten by Olivia Voldaren or not; then no other of its name, a copy of it by Evil Twin \
           under either player or a token copy by Cackling Counterpart, and each of the two kept if one must be", |e| {
        let names: Vec<&str> = legends.iter().map(String::as_str).chain(["Elder Cathar"]).collect();
        let name = e.one(&names);
        let who = e.one(&[P0, P1]);
        let (returned, bitten) = (e.yes(), e.yes());
        let second = e.one(&[None, Some(("Evil Twin", who)), Some(("Evil Twin", other(who))), Some(("Cackling Counterpart", who))]);
        let legend = name != "Elder Cathar";

        let mut g = Game::new(&reg, Step::PrecombatMain, second.map_or(who, |(_, p)| p));
        for p in [P0, P1] {
            for _ in 0..2 { g.put("Glorious Anthem", p); } // so that Mikaeus, with an X of none, lives
            for land in ["Island", "Swamp", "Mountain"] { g.lands(land, p, 4); }
        }
        let it = if returned { g.graveyard(name, who) } else { g.put(name, who) };
        let grimoire = returned.then(|| {
            let book = g.put("Grimoire of the Dead", who);
            g.state.add_counters(book, CounterType::Study, 3);
            book
        });
        // Its controller's own Olivia bites it, for one has hexproof; but
        // Olivia another player's, "another target creature" being the words.
        let fanged = if name == "Olivia Voldaren" { other(who) } else { who };
        let biter = bitten.then(|| g.put("Olivia Voldaren", fanged));
        let card = second.map(|(card, p)| g.hand(card, p));
        g.start();
        if let Some(book) = grimoire { g.activate(who, book, 1, &[]); g.resolve_top(); }
        if let Some(olivia) = biter { g.activate(fanged, olivia, 0, &[obj(it)]); g.resolve_top(); }

        // What it is now: what it prints, and what it was given besides.
        let printed = reg.card_data(reg.get_id_by_name(name).unwrap()).unwrap();
        let mut subtypes = printed.subtypes.clone();
        if returned && !subtypes.contains(&"Zombie".to_string()) { subtypes.push("Zombie".into()); }
        if bitten && !subtypes.contains(&"Vampire".to_string()) { subtypes.push("Vampire".into()); }
        let is = |g: &Game, id: ObjectId, subtypes: &[String]| {
            let mut now = g.state.subtypes_of(id, &reg);
            now.sort_unstable();
            let mut want = subtypes.to_vec();
            want.sort_unstable();
            assert_eq!(now, want, "{name}");
            assert_eq!(g.state.is_legendary(id, &reg), legend, "{name}, legendary as printed");
            assert!(g.state.is_creature(id, &reg));
        };
        assert_eq!((g.zone(it), g.controller(it)), (Some(Zone::Battlefield), who), "{}", g.log());
        is(&g, it, &subtypes);
        assert_eq!(g.state.colors_of(it, &reg).contains(&Color::Black),
            returned || printed.cost.as_ref().unwrap().symbols.contains(&ManaSymbol::Colored(Color::Black)));

        let Some((card_name, p)) = second else { return };
        let card = card.unwrap();
        // Whoever has two legends of one name keeps one: `it` and its copy
        // are two of `who`'s if the copy is theirs, and a copy of Olivia is
        // the second of the player's who has the Olivia that bit.
        g.cast(p, card, &if card_name == "Evil Twin" { vec![] } else { vec![obj(it)] });
        g.resolve_top();
        if card_name == "Evil Twin" { g.choose(obj(it)); }
        let copy = if card_name == "Evil Twin" { card } else {
            g.tokens(who).into_iter().next().expect("the token")
        };
        is(&g, copy, &printed.subtypes);
        let pair = if p == who { Some([it, copy]) } else {
            biter.filter(|_| name == "Olivia Voldaren").map(|olivia| [olivia, copy])
        };
        let Some(pair) = pair.filter(|_| legend) else {
            assert!(g.state.awaiting_action.is_none(), "nobody is asked to keep one: {:?}", g.state.awaiting_action);
            assert_eq!([it, copy].map(|id| g.zone(id)), [Some(Zone::Battlefield); 2], "{}", g.log());
            return;
        };
        let mut offered = g.options();
        offered.sort();
        assert_eq!((g.prompt().0, offered), (p, pair.map(obj).to_vec()), "the legend rule asks its controller");
        let keep = e.one(&pair);
        g.choose(obj(keep));
        for id in [it, copy].into_iter().chain(biter) {
            let there = g.zone(id) == Some(Zone::Battlefield);
            assert_eq!(there, id == keep || !pair.contains(&id), "{name}\n{}", g.log());
        }
    });
}

/// Every creature card of the pool whose front face has `supertype`.
fn printing_supertype(reg: &CardRegistry, supertype: Supertype) -> Vec<String> {
    let mut names: Vec<String> = reg.all_names().iter().map(|n| (*n).to_string()).collect();
    names.sort();
    names.retain(|n| {
        let data = reg.get(reg.get_id_by_name(n).unwrap()).unwrap().card_data();
        data.supertypes.contains(&supertype) && data.card_types.contains(&CardType::Creature)
    });
    names
}

// ------------------------------------- 406.6: "exiled with" is each one's own

/// CR 406.6: "An object may have one ability printed on it that causes one
/// or more cards to be exiled, and another ability that refers either to
/// 'the exiled cards' or to cards 'exiled with [this object].' These
/// abilities are linked: the second refers only to cards that have been
/// exiled due to the first." Fiend Hunter's are the pool's: "you may exile
/// another target creature", and "return the exiled card to the battlefield
/// under its owner's control". A token exiled is no card and stays gone
/// (its ruling).
#[test]
fn every_fiend_hunter_gives_back_the_card_it_exiled_and_no_other() {
    let reg = cards();
    every("two Fiend Hunters, the second a card or an Evil Twin that copied the first, each of either player's, each having exiled \
           a creature card of its controller's, one of the other player's, a token or nothing, the second also the first Hunter; \
           a card of each player's in exile from elsewhere; the Hunters leaving in either order, each by dying, by being exiled \
           or by returning to a hand", |e| {
        let owners = [e.one(&[P0, P1]), e.one(&[P0, P1])];
        let twin = e.yes();
        let first = e.one(&["own", "theirs", "token", "none"]);
        let second = e.one(&["own", "theirs", "token", "none", "hunter"]);
        let how = e.one(&["Doom Blade", "Swords to Plowshares", "Silent Departure"]);
        let second_leaves_first = second != "hunter" && e.yes();

        let mut g = Game::new(&reg, Step::PrecombatMain, owners[0]);
        for p in [P0, P1] { g.library("Forest", p, 4); }
        let hunters = [g.hand("Fiend Hunter", owners[0]), g.hand(if twin { "Evil Twin" } else { "Fiend Hunter" }, owners[1])];
        // What each may exile: a card of each player's and a token.
        let prey = [0, 1].map(|_| [g.put("Grizzly Bears", P0), g.put("Grizzly Bears", P1), g.state.create_token_with_subtypes(
            "Spirit Token", P0, 1, 1, vec![Color::White], vec![CardType::Creature], vec![], vec!["Spirit".into()], &reg)[0]]);
        let elsewhere = [P0, P1].map(|p| {
            let card = g.put("Walking Corpse", p);
            g.state.move_object(card, Zone::Exile, &reg);
            card
        });
        g.start();
        let picked = |i: usize, what: &str| match what {
            "own" => Some(prey[i][usize::from(owners[i].0)]),
            "theirs" => Some(prey[i][usize::from(other(owners[i]).0)]),
            "token" => Some(prey[i][2]),
            "hunter" => Some(hunters[0]),
            _ => None,
        };
        let exiled = [picked(0, first), picked(1, second)];
        for i in 0..2 {
            if i == 1 && owners[1] != owners[0] { g.next_main(); }
            g.cast_paid(owners[i], hunters[i], &[]);
            g.resolve_top();
            if i == 1 && twin { g.choose(obj(hunters[0])); }
            g.hunter_exiles(exiled[i]);
        }
        let there = |g: &Game, id: ObjectId| g.zone(id) == Some(Zone::Battlefield);
        let card = |id: ObjectId| !prey.iter().any(|p| p[2] == id);
        // Where each thing is to be: gone from the battlefield, and out.
        let mut out: Vec<ObjectId> = vec![];
        let mut left: Vec<ObjectId> = vec![];
        let leave = |i: usize, out: &mut Vec<ObjectId>, left: &mut Vec<ObjectId>| {
            left.push(hunters[i]);
            if let Some(x) = exiled[i] { out.retain(|&o| o != x); }
        };
        out.extend(exiled.iter().flatten());
        // The first Hunter exiled by the second has left the battlefield.
        if second == "hunter" { out.retain(|&o| Some(o) != exiled[0]); }
        let check = |g: &Game, out: &[ObjectId], left: &[ObjectId]| {
            for id in prey.iter().flatten().chain(&hunters) {
                let is = out.contains(id) || left.contains(id) || (!card(*id) && exiled.contains(&Some(*id)));
                assert_eq!(there(g, *id), !is, "{id:?} of {hunters:?}, exiled {exiled:?}, {how}, second first: {second_leaves_first}\n{}", g.log());
                if !is && !hunters.contains(id) {
                    assert_eq!(g.controller(*id), g.state.get_object(*id).unwrap().owner, "under its owner's control");
                }
            }
            assert_eq!(elsewhere.map(|c| g.zone(c)), [Some(Zone::Exile); 2], "exiled by neither");
        };
        check(&g, &out, &left);
        for i in if second == "hunter" { vec![1] } else if second_leaves_first { vec![1, 0] } else { vec![0, 1] } {
            let active = g.state.active_player;
            let spell = g.hand(how, active);
            g.cast_paid(active, spell, &[obj(hunters[i])]);
            g.resolve_top();
            assert_eq!(g.triggers(), [hunters[i]], "\"When this creature leaves the battlefield\"\n{}", g.log());
            g.resolve_top();
            leave(i, &mut out, &mut left);
            // The first Hunter back is a new one, which exiles nothing here.
            if second == "hunter" { g.hunter_exiles(None); }
            check(&g, &out, &left);
        }
        let to = match how { "Doom Blade" => Zone::Graveyard, "Swords to Plowshares" => Zone::Exile, _ => Zone::Hand };
        for &h in &left { assert_eq!(g.zone(h), Some(to)); }
    });
}

impl Game {
    /// A Fiend Hunter has entered: it exiles `what`, or is let exile nothing.
    fn hunter_exiles(&mut self, what: Option<ObjectId>) {
        let mut asked = false;
        for _ in 0..8 {
            match &self.state.awaiting_action {
                None if self.state.stack.is_empty() => break,
                None => self.pass(),
                // Its target as the ability goes on the stack, which it
                // must have if it can; then, as it resolves, the "may".
                Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseTarget { optional, options, .. }, .. }) => {
                    asked |= *optional;
                    match what {
                        Some(id) => self.choose(obj(id)),
                        None if *optional => self.answer(ResolvedChoice::ChosenTarget(None)),
                        None => { let any = options[0].clone(); self.choose(any); }
                    }
                }
                other => panic!("{other:?}"),
            }
        }
        assert!(asked && self.state.stack.is_empty(), "\"you may exile another target creature\"\n{}", self.log());
        if let Some(id) = what { assert_ne!(self.zone(id), Some(Zone::Battlefield), "{}", self.log()); }
    }
}

// ------------------ 506.4a: declared is declared, whatever comes after

/// CR 506.4a: "Once a creature has been declared as an attacking or
/// blocking creature, spells or abilities that would have kept that
/// creature from attacking or blocking don't remove the creature from
/// combat." Every way the pool has of doing that while a combat is on is
/// played both before the declaration, which it keeps from being made, and
/// after it, when the creature fights on and deals its combat damage.
#[test]
fn every_creature_declared_fights_on_whatever_would_have_kept_it_from_it() {
    let reg = cards();
    let ways = [
        // What it is, the attacker, the blocker, and which of them it keeps out.
        ("Bonds of Faith on a Human that Moonmist transforms", "Villagers of Estwald", "Fortress Crab", "attacker"),
        ("Bonds of Faith on a Human that Moonmist transforms", "Kalonian Tusker", "Villagers of Estwald", "blocker"),
        ("menace, by Moonmist", "Kruin Outlaw", "Fortress Crab", "blocker"),
        ("intimidate, by Moonmist", "Gatstaf Shepherd", "Fortress Crab", "blocker"),
        ("Blazing Torch, once Olivia has made the blocker a Vampire", "Kalonian Tusker", "Fortress Crab", "blocker"),
        ("Crossway Vampire, by Grimoire of the Dead", "Kalonian Tusker", "Fortress Crab", "blocker"),
        ("menace, by Moonmist, of the Werewolf beside it", "Villagers of Estwald", "Fortress Crab", "blocker"),
        ("flying, by Moonmist", "Delver of Secrets", "Fortress Crab", "blocker"),
        ("protection, by Spare from Evil", "Kalonian Tusker", "Fortress Crab", "blocker"),
        ("Elite Inquisitor's protection, once Olivia has made the blocker a Vampire", "Elite Inquisitor", "Fortress Crab", "blocker"),
        ("tapped, by Feeling of Dread", "Kalonian Tusker", "Fortress Crab", "attacker"),
        ("tapped, by Feeling of Dread", "Kalonian Tusker", "Fortress Crab", "blocker"),
    ];
    every("each effect of the pool that can come in the middle of combat and keeps a creature from attacking or from blocking (the \
           Bonds of Faith a transformed Human wears, menace of its own or from a Werewolf beside it, intimidate, flying, Blazing Torch or \
           protection from Vampires on what a Vampire blocks, Crossway Vampire, Spare from Evil, being tapped), by either player who can bring it, in each player's turn: before the declaration, and after \
           it with the attack blocked or, where it is the attacker's, unblocked, in the declare attackers or the declare blockers step", |e| {
        let (what, attacker, blocker, keeps) = e.one(&ways);
        let active = e.one(&[P0, P1]);
        let defending = other(active);
        // Only the attacking player's Spare from Evil keeps blockers off.
        let by = if what.starts_with("protection") { active } else { e.one(&[active, defending]) };
        let before = e.yes();
        let blocked = keeps == "blocker" || e.yes();
        // An attacker's trouble may come before the blocks as well as after.
        let late = before || keeps == "blocker" || e.yes();

        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let a = g.put(attacker, active);
        let b = g.put(blocker, defending);
        for land in ["Plains", "Island", "Swamp", "Mountain", "Forest"] { g.lands(land, by, 2); }
        if what.starts_with("Bonds") { let who = if keeps == "attacker" { a } else { b }; g.attach("Bonds of Faith", by, who); }
        if what.starts_with("Blazing") { g.attach("Blazing Torch", active, a); }
        if what.contains("beside") { g.put("Kruin Outlaw", active); }
        let bites = what.contains("Olivia");
        let source = if what.starts_with("Crossway") {
            g.graveyard("Crossway Vampire", by);
            let book = g.put("Grimoire of the Dead", by);
            g.state.add_counters(book, CounterType::Study, 3);
            book
        } else if bites { g.put("Olivia Voldaren", by) } else {
            g.hand(if what.contains("Moonmist") { "Moonmist" } else if what.starts_with("protection") { "Spare from Evil" } else { "Feeling of Dread" }, by)
        };
        g.start();
        let kept = if keeps == "attacker" { a } else { b };
        let come = |g: &mut Game| {
            if what.starts_with("Crossway") {
                g.activate(by, source, 1, &[]);
                g.resolve_top();
                g.choose(obj(b));
                g.resolve_all();
            } else if bites {
                g.activate(by, source, 0, &[obj(b)]);
                g.resolve_top();
            } else {
                g.cast(by, source, &[]);
                if what.starts_with("tapped") { g.answer(ResolvedChoice::ChosenTargetSet(vec![obj(kept)])); }
                g.resolve_top();
            }
            assert!(g.state.stack.is_empty() && g.state.awaiting_action.is_none(), "{what}\n{}", g.log());
        };
        let declared = |g: &Game, action: &Action| g.legal().combat_prompt.expect("a declaration").accepts(action);

        if before {
            let step = if keeps == "attacker" { Step::BeginCombat } else { Step::DeclareAttackers };
            g.advance_to(step);
            if keeps == "blocker" { g.attack(&[a]); }
            come(&mut g);
            if keeps == "attacker" {
                // Nothing else could attack, so the step may be over at once.
                while matches!(g.state.step, Step::BeginCombat) { g.pass(); }
                assert!(g.state.awaiting_action.is_none() || !declared(&g, &Action::DeclareAttackers {
                    attackers: vec![(a, defending)], planeswalker_attacks: vec![] }), "{what}: it cannot attack");
            } else {
                while matches!(g.state.step, Step::DeclareAttackers) { g.pass(); }
                assert!(g.state.awaiting_action.is_none() || !declared(&g, &Action::DeclareBlockers { assignments: vec![(b, a)] }),
                    "{what}: it cannot block");
            }
            return;
        }

        g.attack(&[a]);
        if !late { come(&mut g); }
        let blocks = if blocked { vec![(b, a)] } else { vec![] };
        g.block(&blocks);
        if late { come(&mut g); }
        let fights = |g: &Game| {
            let combat = g.state.combat.as_ref().expect("a combat");
            (combat.attackers.contains_key(&a), combat.blocker_assignments.get(&a).is_some_and(|x| x.contains(&b)))
        };
        assert_eq!(fights(&g), (true, blocked), "{what}: declared, and in combat still\n{}", g.log());
        g.advance_to(Step::EndCombat);

        // The damage: the attacker's power as it is now, to the blocker or
        // the player, and the blocker's to it, but for what Moonmist
        // ("creatures other than Werewolves and Wolves") and protection stop.
        let (hits, takes) = match (what, attacker) {
            (_, "Villagers of Estwald") => (4, 0),          // Howlpack of Estwald, 4/6, no Human
            (_, "Kruin Outlaw") => (6, 0),                  // Terror of Kruin Pass, 3/3 with double strike
            (_, "Gatstaf Shepherd") => (3, 0),              // Gatstaf Howler, 3/3
            (_, "Delver of Secrets") => (0, 0),             // Insectile Aberration, 3/2, no Werewolf
            (_, "Elite Inquisitor") => (2, 0),              // 2/2, and the Crab a Vampire
            _ if blocker == "Villagers of Estwald" => (0, 4),
            _ if what.starts_with("protection") => (3, 0),
            _ => (3, 1),                                    // the Tusker, 3/3, and the Crab, 1/6
        };
        assert_eq!(g.life(defending), 20 - if blocked { 0 } else { hits }, "{what}\n{}", g.log());
        assert_eq!(g.life(active), 20);
        let damaged = |g: &Game, id: ObjectId, by: i32, toughness: i32| {
            let o = g.state.get_object(id).unwrap();
            assert_eq!((o.zone, if o.zone == Zone::Battlefield { i64::from(o.damage_marked) } else { 0 }),
                if by >= toughness { (Zone::Graveyard, 0) } else { (Zone::Battlefield, i64::from(by)) }, "{what}\n{}", g.log());
        };
        damaged(&g, a, if blocked { takes } else { 0 }, match attacker { "Villagers of Estwald" => 6, "Delver of Secrets" | "Elite Inquisitor" => 2, _ => 3 });
        // Olivia's bite is 1 damage besides.
        damaged(&g, b, if blocked { hits } else { 0 } + i32::from(bites), 6);
    });
}

// -------- 513.2: what comes in the end step waits for the next one

/// CR 513.2: "If a permanent with an ability that triggers 'at the
/// beginning of the end step' enters the battlefield during this step, that
/// ability won't trigger until the next turn's end step. [...] In other
/// words, the step doesn't 'back up' so those abilities can go on the
/// stack." Every such ability of the pool: Reaper from the Abyss, which
/// Grimoire of the Dead can bring in during the step, and the back faces of
/// Mayor of Avabruck, Cloistered Youth and Civilized Scholar, which come up
/// in it by Moonmist (or by the Scholar's own ability): the same words of
/// the step hold. So does it for one that changes controller in the step,
/// taken by Olivia Voldaren. In the main phase before, it is there in time.
#[test]
fn every_end_step_ability_that_came_in_the_end_step_waits_for_the_next_one() {
    let reg = cards();
    let mut printing: Vec<String> = reg.all_face_names().iter()
        .filter(|n| reg.face_data_by_name(n).unwrap().oracle_text.contains("end step"))
        .map(|n| (*n).to_string()).collect();
    printing.sort();
    assert_eq!(printing, ["Homicidal Brute", "Howlpack Alpha", "Reaper from the Abyss", "Unholy Fiend"], "every face that says it");
    let none: Vec<&str> = reg.all_face_names().into_iter()
        .filter(|n| reg.face_data_by_name(n).unwrap().oracle_text.contains("next end step")).collect();
    assert!(none.is_empty(), "no ability of the pool makes a delayed one: {none:?}");

    every("each ability of the pool that triggers at the beginning of an end step (Reaper from the Abyss, Howlpack Alpha, Unholy \
           Fiend, Homicidal Brute), brought in by Grimoire of the Dead, by Moonmist, by Civilized Scholar's own ability or by Olivia \
           Voldaren taking it from the other player, under either player, in each player's turn, in the main phase or in the end \
           step: that end step and the two after it", |e| {
        let (front, back, way) = e.one(&[
            ("Reaper from the Abyss", "", "Grimoire of the Dead"),
            ("Mayor of Avabruck", "Howlpack Alpha", "Moonmist"),
            ("Cloistered Youth", "Unholy Fiend", "Moonmist"),
            ("Civilized Scholar", "Homicidal Brute", "Moonmist"),
            ("Civilized Scholar", "Homicidal Brute", "itself"),
            ("Mayor of Avabruck", "Howlpack Alpha", "Olivia Voldaren"),
            ("Cloistered Youth", "Unholy Fiend", "Olivia Voldaren"),
            ("Reaper from the Abyss", "", "Olivia Voldaren"),
        ]);
        let who = e.one(&[P0, P1]);
        let active = e.one(&[P0, P1]);
        let in_time = e.yes();

        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        // What the Scholar draws and discards, on top of the library.
        let bears = g.library("Grizzly Bears", who, usize::from(way == "itself"));
        for p in [P0, P1] {
            for land in ["Swamp", "Mountain", "Forest"] { g.lands(land, p, 5); }
            g.library("Forest", p, 6);
        }
        let taken = way == "Olivia Voldaren";
        let it = if way == "Grimoire of the Dead" { g.graveyard(front, who) } else { g.put(front, if taken { other(who) } else { who }) };
        if taken && !back.is_empty() { turn_over(&mut g, it); }
        let source = match way {
            "Grimoire of the Dead" => {
                let book = g.put(way, who);
                g.state.add_counters(book, CounterType::Study, 3);
                book
            }
            "itself" => it,
            "Moonmist" => g.hand(way, who),
            _ => g.put(way, who),
        };
        // Something for the Reaper to have seen die in each of the turns,
        // and something else for it to destroy.
        let dying: Vec<ObjectId> = (0..3).map(|_| g.put("Goblin Piker", other(who))).collect();
        let targets: Vec<ObjectId> = (0..4).map(|_| g.put("Fortress Crab", other(who))).collect();
        let bolts: Vec<ObjectId> = (0..3).map(|_| g.hand("Lightning Bolt", other(who))).collect();
        g.start();
        // A turn: its creature dies, and `it` comes in the main phase or the end step.
        let come = |g: &mut Game| {
            match way {
                "Moonmist" => g.cast(who, source, &[]),
                "itself" => g.activate(who, source, 0, &[]),
                "Grimoire of the Dead" => g.activate(who, source, 1, &[]),
                _ => { g.activate(who, source, 0, &[obj(it)]); g.resolve_top(); g.activate(who, source, 1, &[obj(it)]); }
            }
            g.resolve_top();
            if way == "itself" && g.state.awaiting_action.is_some() { g.discards(bears[0]); }
            assert_eq!((g.zone(it), g.controller(it)), (Some(Zone::Battlefield), who), "{}", g.log());
            assert_eq!(g.state.name_of(it, &reg), if back.is_empty() { front } else { back }, "{}", g.log());
            assert!(g.state.stack.is_empty(), "the step does not back up: {:?}\n{}", g.triggers(), g.log());
        };
        let mut seen = Vec::new();
        for turn in 0..3 {
            g.advance_to(Step::PrecombatMain);
            g.cast(other(who), bolts[turn], &[obj(dying[turn])]);
            g.resolve_top();
            assert_eq!(g.zone(dying[turn]), Some(Zone::Graveyard));
            if turn == 0 && in_time { come(&mut g); }
            g.advance_to(Step::EndStep);
            let mut times = usize::from(g.end_step_ability(it, &targets));
            if turn == 0 && !in_time { come(&mut g); }
            let now = g.state.turn_number;
            while g.state.turn_number == now {
                times += usize::from(g.end_step_ability(it, &targets));
                if g.state.turn_number == now { g.do_nothing(); }
            }
            seen.push(times);
        }
        // "Your end step" is `who`'s; the Reaper's is each. The Brute turns
        // back as its ability resolves, and the Scholar has none. What
        // Olivia takes in the step was there as it began, the other player's.
        let mut want = Vec::new();
        for turn in 0..3 {
            let whose = if turn % 2 == 0 { active } else { other(active) };
            let there = turn > 0 || in_time;
            let whose_it_is = if there { Some(who) } else if taken { Some(other(who)) } else { None };
            let once = back != "Homicidal Brute" || want.iter().all(|&n| n == 0);
            want.push(usize::from(whose_it_is.is_some_and(|p| once && (whose == p || front == "Reaper from the Abyss"))));
        }
        assert_eq!(seen, want, "{front} by {way}\n{}", g.log());
    });
}

/// The back face up, as a permanent that has transformed before.
fn turn_over(g: &mut Game, id: ObjectId) {
    g.state.get_object_mut(id).unwrap().is_transformed = true;
}

impl Game {
    /// If `it` has an ability on the stack, or asks for its target, that
    /// ability is given one of `targets` and resolves: whether it had.
    fn end_step_ability(&mut self, it: ObjectId, targets: &[ObjectId]) -> bool {
        if self.state.awaiting_action.is_some() {
            let at = targets.iter().find(|&&t| self.zone(t) == Some(Zone::Battlefield)).expect("a Crab is left");
            self.choose(obj(*at));
        }
        let had = self.triggers();
        if had.is_empty() { return false; }
        assert_eq!(had, [it], "{}", self.log());
        self.resolve_top();
        true
    }
    /// The open question is which card to discard: `card`.
    fn discards(&mut self, card: ObjectId) {
        match self.prompt().1 {
            ResolutionChoiceKind::ChooseCardFromHand { cards, .. } => assert!(cards.contains(&card), "{cards:?}"),
            other => panic!("expected a discard, got {other:?}"),
        }
        self.answer(ResolvedChoice::ChosenCard(card));
    }
}

// ------ 400.7e, 603.6: a zone-change trigger and the object that moved

impl Game {
    /// `who` casts Memory's Journey: `whose` player shuffles `card` from
    /// their graveyard into their library.
    fn journey(&mut self, who: PlayerId, whose: PlayerId, card: ObjectId) {
        let spell = self.hand("Memory's Journey", who);
        self.cast(who, spell, &[Target::Player(whose)]);
        self.answer(ResolvedChoice::ChosenTargetSet(vec![obj(card)]));
        self.resolve_top();
        assert_eq!(self.zone(card), Some(Zone::Library), "{}", self.log());
    }
}

/// CR 400.7e: "Abilities that trigger when an object moves from one zone to
/// another [...] can find the new object that it became in the zone it moved
/// to when the ability triggered, if that zone is a public zone." CR 603.6:
/// "If the object is unable to be found in the zone it went to, the part of
/// the ability attempting to do something to the object will fail to do
/// anything. The ability could be unable to find the object because [...] it
/// left the zone before the ability resolved, or because it is in a zone
/// that is hidden from a player [...]. (This rule applies even if the object
/// leaves the zone and returns again before the ability resolves.)" Undead
/// Alchemist: "Whenever a creature card is put into an opponent's graveyard
/// from their library, exile that card and create a 2/2 black Zombie
/// creature token." Two of them are one exile and two Zombies (its ruling).
#[test]
fn every_card_an_undead_alchemist_saw_milled_is_exiled_only_where_it_was_put() {
    let reg = cards();
    every("one or two Undead Alchemists of either player's, a creature card milled in either player's turn, and by either player \
           before the abilities resolve: nothing, exiled, shuffled into the library, drawn from there, drawn and discarded, put \
           onto the battlefield, or put there and sacrificed", |e| {
        let who = e.one(&[P0, P1]);
        let foe = other(who);
        let active = e.one(&[P0, P1]);
        let alchemists = e.number(1..=2);
        let fate = e.one(&["there", "exiled", "library", "drawn", "drawn and discarded", "battlefield", "sacrificed"]);
        // A card is drawn and discarded by the player whose library it is
        // in; a creature is sacrificed by the player who controls it.
        let by = if matches!(fate, "exiled" | "library" | "battlefield" | "sacrificed") { e.one(&[P0, P1]) } else { foe };

        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let watchers: Vec<ObjectId> = (0..alchemists).map(|_| g.put("Undead Alchemist", who)).collect();
        for p in [P0, P1] { for land in ["Plains", "Island", "Swamp"] { g.lands(land, p, 5); } }
        let bell = g.put("Ghoulcaller's Bell", who); // "{T}: Each player mills a card."
        let corpse = g.library("Walking Corpse", foe, 1)[0];
        g.library("Forest", who, 2);
        let scholar = g.put("Civilized Scholar", foe);
        let book = g.put("Grimoire of the Dead", by);
        g.state.add_counters(book, CounterType::Study, 3);
        let [purify, twice, reap] = [("Purify the Grave", by), ("Think Twice", foe), ("Altar's Reap", by)].map(|(n, p)| g.hand(n, p));
        g.library("Forest", by, usize::from(by != foe));
        g.start();
        g.activate(who, bell, 0, &[]);
        g.resolve_top();
        assert_eq!(g.zone(corpse), Some(Zone::Graveyard));
        order_triggers_front_first(&mut g.state, &reg);
        let mut waiting = g.triggers();
        waiting.sort_unstable();
        assert_eq!(waiting, watchers, "each triggers\n{}", g.log());

        match fate {
            "exiled" => { g.cast(by, purify, &[obj(corpse)]); g.resolve_top(); }
            "library" => g.journey(by, foe, corpse),
            "drawn" => { g.journey(by, foe, corpse); g.cast(foe, twice, &[]); g.resolve_top(); }
            "drawn and discarded" => {
                g.journey(by, foe, corpse);
                g.activate(foe, scholar, 0, &[]);
                g.resolve_top();
                if g.state.awaiting_action.is_some() { g.discards(corpse); }
            }
            "battlefield" | "sacrificed" => {
                g.activate(by, book, 1, &[]);
                g.resolve_top();
                if fate == "sacrificed" {
                    for _ in 0..2 { g.library("Forest", by, 1); }
                    g.give_priority(by);
                    let action = g.legal().actions.into_iter().find(|a| matches!(a,
                        Action::CastSpell { object_id, sacrifice: Some(s), .. } if *object_id == reap && *s == corpse)).expect("offered");
                    g.act(by, &action);
                    g.resolve_top();
                }
            }
            _ => {}
        }
        // Where it is now, and whether it has moved since the ability triggered.
        let now = match fate {
            "there" | "drawn and discarded" | "sacrificed" => Zone::Graveyard,
            "exiled" => Zone::Exile,
            "library" => Zone::Library,
            "drawn" => Zone::Hand,
            _ => Zone::Battlefield,
        };
        assert_eq!(g.zone(corpse), Some(now), "{fate}\n{}", g.log());
        let mut still = g.triggers();
        still.sort_unstable();
        assert_eq!(still, watchers, "they wait for that\n{}", g.log());
        let before = g.tokens(who).len();
        for n in 1..=watchers.len() {
            g.resolve_top();
            assert_eq!(g.tokens(who).len(), before + n, "a Zombie for each ability, whatever it exiles");
            assert_eq!(g.zone(corpse), Some(if fate == "there" { Zone::Exile } else { now }), "{fate}\n{}", g.log());
        }
        assert!(g.state.stack.is_empty() && g.tokens(foe).is_empty());
        for z in g.tokens(who) { assert_eq!((g.pt(z), g.state.has_subtype(z, "Zombie", &reg)), ((2, 2), true)); }
    });
}

/// CR 400.7e, 603.6, of a dies trigger's own source: Moldgraf Monstrosity,
/// "When this creature dies, exile it, then return two creature cards at
/// random from your graveyard to the battlefield." What it cannot find it
/// does not exile; the two cards are returned all the same (its ruling), and
/// one that came back to the graveyard is a creature card there like others.
#[test]
fn every_moldgraf_monstrosity_is_exiled_only_where_it_died() {
    let reg = cards();
    every("Moldgraf Monstrosity of either player's, under its owner or the other player, or a token copy of it, dying in either \
           player's turn with none to three other creature cards in its controller's graveyard and one in the other's; before its \
           ability resolves nothing, it is exiled, shuffled into the library, drawn from there, drawn and discarded, or put onto \
           the battlefield with every other creature card, by either player", |e| {
        let who = e.one(&[P0, P1]);
        let kind = e.one(&["own", "taken", "token"]);
        let owner = if kind == "taken" { other(who) } else { who };
        let active = e.one(&[P0, P1]);
        let others = e.of(4);
        let fate = if kind == "token" { "ceased" } else {
            e.one(&["there", "exiled", "library", "drawn", "drawn and discarded", "battlefield"])
        };
        let by = if matches!(fate, "exiled" | "library" | "battlefield") { e.one(&[P0, P1]) } else { owner };

        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        for p in [P0, P1] { for land in ["Plains", "Island", "Swamp"] { g.lands(land, p, 5); } }
        let moldgraf = g.put("Moldgraf Monstrosity", owner);
        let (blade, counterpart) = (g.hand("Doom Blade", active), g.hand("Cackling Counterpart", who));
        let (purify, twice) = (g.hand("Purify the Grave", by), g.hand("Think Twice", owner));
        let scholar = g.put("Civilized Scholar", owner);
        let book = g.put("Grimoire of the Dead", by);
        g.state.add_counters(book, CounterType::Study, 3);
        let piled: Vec<ObjectId> = (0..others).map(|_| g.graveyard("Grizzly Bears", who)).collect();
        let theirs = g.graveyard("Grizzly Bears", other(who));
        for p in [P0, P1] { g.graveyard("Forest", p); }
        if kind == "taken" {
            let o = g.state.get_object_mut(moldgraf).unwrap();
            (o.controller, o.base_controller) = (who, who);
        }
        g.start();
        let dies = if kind == "token" {
            g.cast(who, counterpart, &[obj(moldgraf)]);
            g.resolve_top();
            g.tokens(who)[0]
        } else { moldgraf };
        g.cast(active, blade, &[obj(dies)]);
        g.resolve_top();
        assert_eq!(g.triggers(), [dies], "{}", g.log());
        assert_eq!(g.zone(dies), (kind != "token").then_some(Zone::Graveyard), "a token has ceased to exist (111.7)");
        match fate {
            "exiled" => { g.cast(by, purify, &[obj(moldgraf)]); g.resolve_top(); }
            "library" => g.journey(by, owner, moldgraf),
            "drawn" => { g.journey(by, owner, moldgraf); g.cast(owner, twice, &[]); g.resolve_top(); }
            "drawn and discarded" => {
                g.journey(by, owner, moldgraf);
                g.activate(owner, scholar, 0, &[]);
                g.resolve_top();
                if g.state.awaiting_action.is_some() {
                    // What is left in the hand is played or not; the Monstrosity goes.
                    g.discards(moldgraf);
                }
            }
            "battlefield" => { g.activate(by, book, 1, &[]); g.resolve_top(); }
            _ => {}
        }
        let now = match fate {
            "there" | "drawn and discarded" => Some(Zone::Graveyard),
            "exiled" => Some(Zone::Exile),
            "library" => Some(Zone::Library),
            "drawn" => Some(Zone::Hand),
            "battlefield" => Some(Zone::Battlefield),
            _ => None,
        };
        assert_eq!(g.zone(dies), now, "{fate}\n{}", g.log());
        assert_eq!(g.triggers(), [dies]);
        g.resolve_top();

        // The cards that could be returned: the creature cards in its
        // controller's graveyard once "exile it" is done with.
        let mut there: Vec<ObjectId> = if fate == "battlefield" { vec![] } else { piled.clone() };
        if fate == "drawn and discarded" && owner == who { there.push(moldgraf); }
        let back = there.iter().filter(|&&c| g.zone(c) == Some(Zone::Battlefield)).count();
        assert_eq!(back, there.len().min(2), "two at random, or as many as there are\n{}", g.log());
        for &c in &there { if g.zone(c) != Some(Zone::Battlefield) { assert_eq!(g.zone(c), Some(Zone::Graveyard)); } else { assert_eq!(g.controller(c), who); } }
        assert_eq!(g.zone(theirs), Some(if fate == "battlefield" { Zone::Battlefield } else { Zone::Graveyard }), "\"your graveyard\"");
        if !there.contains(&moldgraf) {
            let want = match fate { "there" => Some(Zone::Exile), "ceased" => Some(Zone::Battlefield), _ => now };
            assert_eq!(g.zone(moldgraf), want, "{fate}\n{}", g.log());
        }
        if kind == "token" { assert_eq!(g.zone(dies), None); }
    });
}

// --------------------- 201.5a, 604.3a: the giver by its own identity

/// CR 201.5a: "If an ability's effect grants another ability to an object,
/// and that second ability refers to that first ability's source by name,
/// the name refers only to the specific object which is that first ability's
/// source. [...] This is also true if the second ability is copied onto a
/// new object." Its example is Gutter Grime: "The ability granted to the
/// token only looks at the Gutter Grime that created the token [...]. A copy
/// of that token would also have an ability that referred only to the Gutter
/// Grime that created the original token." One that has left the battlefield
/// counts none (its ruling), and one that came back is another (400.7).
#[test]
fn every_ooze_is_the_size_of_the_grime_that_made_it() {
    let reg = cards();
    every("an Ooze of each of two Gutter Grimes of one player's, either copied by Cackling Counterpart, by an Evil Twin of either \
           player's or not; none to two slime counters on each Grime, and three on one that has come back; each Grime on the \
           battlefield, gone, or gone and cast again", |e| {
        let who = e.one(&[P0, P1]);
        let copied = e.one(&[None, Some(("Cackling Counterpart", who)), Some(("Evil Twin", P0)), Some(("Evil Twin", P1))]);
        let of = copied.map_or(0, |_| e.of(2));
        let slime = [e.of(3), e.of(3)];
        let fates = [e.of(3), e.of(3)]; // 0: there, 1: gone, 2: gone and back

        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        for p in [P0, P1] {
            g.put("Glorious Anthem", p); // each creature 1/1 more, so that none is 0/0
            g.library("Forest", p, 4);
        }
        let grimes = [g.put("Gutter Grime", who), g.put("Gutter Grime", who)];
        let bears = g.put("Grizzly Bears", who);
        let blade = g.hand("Doom Blade", who);
        let copier = copied.map(|(name, p)| g.hand(name, p));
        g.start();
        g.cast_paid(who, blade, &[obj(bears)]);
        g.resolve_top();
        order_triggers_front_first(&mut g.state, &reg);
        // Which Ooze is whose: a Grime gets its counter as it makes its Ooze.
        let mut oozes = [None, None];
        for _ in 0..2 {
            let had: Vec<ObjectId> = g.tokens(who);
            let of = grimes.iter().position(|&x| Some(x) == g.triggers().last().copied()).expect("a Grime's");
            g.resolve_top();
            oozes[of] = g.tokens(who).into_iter().find(|t| !had.contains(t));
        }
        let oozes = oozes.map(|o| o.expect("one of each"));
        assert_eq!(oozes.map(|o| g.pt(o)), [(2, 2); 2], "one counter each and the Anthem");

        let mut copy = None;
        if let Some((name, p)) = copied {
            if name == "Evil Twin" && p != who { g.next_main(); }
            g.cast_paid(p, copier.unwrap(), &if name == "Evil Twin" { vec![] } else { vec![obj(oozes[of])] });
            g.resolve_top();
            if name == "Evil Twin" { g.choose(obj(oozes[of])); }
            copy = Some(if name == "Evil Twin" { copier.unwrap() } else {
                g.tokens(p).into_iter().find(|t| !oozes.contains(t)).expect("the token")
            });
        }
        // The counters each has, then what becomes of it.
        for i in 0..2 {
            let o = g.state.get_object_mut(grimes[i]).unwrap();
            o.counters.clear();
            if slime[i] > 0 { g.state.add_counters(grimes[i], CounterType::Slime, slime[i] as u32); }
        }
        let size = |i: usize, gone: &[bool; 2]| if gone[i] { 1 } else { 1 + slime[i] as i32 };
        let check = |g: &Game, gone: &[bool; 2]| {
            for i in 0..2 { assert_eq!(g.pt(oozes[i]), (size(i, gone), size(i, gone)), "Ooze {i}\n{}", g.log()); }
            if let Some(copy) = copy { assert_eq!(g.pt(copy), (size(of, gone), size(of, gone)), "the copy of Ooze {of}\n{}", g.log()); }
        };
        let mut gone = [false; 2];
        check(&g, &gone);
        for i in 0..2 {
            if fates[i] == 0 { continue; }
            while g.state.active_player != who { g.next_main(); }
            let naturalize = g.hand("Naturalize", who);
            g.cast_paid(who, naturalize, &[obj(grimes[i])]);
            g.resolve_top();
            gone[i] = true;
            check(&g, &gone);
            if fates[i] == 1 { continue; }
            // Back to the hand, and cast: "return all cards of the chosen type".
            let renaissance = g.hand("Creeping Renaissance", who);
            g.cast_paid(who, renaissance, &[]);
            g.resolve_top();
            let ResolutionChoiceKind::ChooseCardType { options, .. } = g.prompt().1 else { panic!("{:?}", g.prompt()) };
            let at = options.iter().position(|o| o.to_lowercase().contains("enchantment")).expect("a permanent type");
            g.answer(ResolvedChoice::ChosenIndex(at, options[at].clone()));
            // Both back in hand are offered as one, whichever that is.
            g.give_priority(who);
            add_mana_for(&mut g.state, &reg, "Gutter Grime", who);
            let again = grimes.into_iter().find(|&x| g.zone(x) == Some(Zone::Hand) && g.may_cast(who, x)).expect("offered");
            g.cast(who, again, &[]);
            g.resolve_top();
            assert_eq!(g.zone(again), Some(Zone::Battlefield), "{}", g.log());
            g.state.add_counters(again, CounterType::Slime, 3);
            check(&g, &gone);
        }
    });
}

/// CR 201.5a, of the other ability of the pool that names its giver:
/// Blazing Torch, "Equipped creature has '{T}, Sacrifice Blazing Torch:
/// Blazing Torch deals 2 damage to any target.'" The Torch sacrificed is
/// the one that gives the ability and no other, so one the creature's
/// controller does not control gives nothing they can use (its ruling);
/// and since that ability "moved the first ability's source to a different
/// public zone, the name refers to the object the source became in its new
/// zone": that Torch in the graveyard deals the damage, whichever others
/// are there.
#[test]
fn every_blazing_torch_is_sacrificed_and_deals_its_damage_by_itself() {
    let reg = cards();
    every("two Blazing Torches on one creature of either player's or on one each, either Torch its controller's or the other \
           player's, both creatures' abilities used in either order, the second after the first has resolved or in response to it \
           (the creature untapped by Spidery Grasp where it is the same), at the other player, at another creature or at the \
           creature itself", |e| {
        let who = e.one(&[P0, P1]);
        let apart = e.yes();
        let owned = [e.one(&[P0, P1]), e.one(&[P0, P1])];
        let order = if apart { e.one(&[[0, 1], [1, 0]]) } else { [0, 0] };
        let respond = e.yes();
        let at = e.one(&["player", "other", "itself"]);

        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let wearing = [g.put("Fortress Crab", who), g.put("Fortress Crab", who)]; // 1/6
        let elsewhere = g.put("Fortress Crab", other(who));
        let torches = [g.attach("Blazing Torch", owned[0], wearing[0]), g.attach("Blazing Torch", owned[1], wearing[usize::from(apart)])];
        g.start();
        let mut thrown: Vec<(ObjectId, Target)> = Vec::new();
        let hit = |g: &Game, (torch, target): (ObjectId, Target), from: usize| {
            let line = format!("{} dealt 2 damage to", g.state.obj_name(torch));
            assert_eq!(g.state.game_log[from..].iter().filter(|e| e.message.starts_with(&line)).count(), 1,
                "{line} {target:?}\n{}", g.log());
        };
        for (n, &c) in order.iter().enumerate() {
            let creature = wearing[c];
            if n == 1 && !apart {
                let grasp = g.hand("Spidery Grasp", who);
                g.cast_paid(who, grasp, &[obj(creature)]);
                g.resolve_top();
            }
            g.give_priority(who);
            // Those that give it an ability its controller can pay for.
            let there: Vec<ObjectId> = torches.iter().zip(owned).filter(|&(&t, p)| p == who
                && g.state.get_object(t).unwrap().attached_to == Some(creature) && g.zone(t) == Some(Zone::Battlefield))
                .map(|(&t, _)| t).collect();
            assert_eq!(g.may_activate(who, creature, 1), !there.is_empty(), "{}", g.log());
            assert!(!g.given(other(who)).may_activate(other(who), creature, 1), "only its controller's");
            if there.is_empty() { continue; }
            let target = match at { "player" => Target::Player(other(who)), "other" => obj(elsewhere), _ => obj(creature) };
            g.activate(who, creature, 1, std::slice::from_ref(&target));
            let gone: Vec<ObjectId> = there.iter().copied().filter(|&t| g.zone(t) == Some(Zone::Graveyard)).collect();
            assert_eq!(gone.len(), 1, "one Torch pays\n{}", g.log());
            for t in torches {
                if !gone.contains(&t) && thrown.iter().all(|&(x, _)| x != t) { assert_eq!(g.zone(t), Some(Zone::Battlefield)); }
            }
            assert!(g.tapped(creature));
            thrown.push((gone[0], target));
            if !respond {
                let from = g.state.game_log.len();
                g.resolve_top();
                hit(&g, thrown.last().unwrap().clone(), from);
            }
        }
        if respond {
            for throw in thrown.iter().rev() {
                let from = g.state.game_log.len();
                g.resolve_top();
                hit(&g, throw.clone(), from);
            }
        }
        assert!(g.state.stack.is_empty());
        // Two damage from each, where it was aimed and nowhere else.
        let dealt = |t: Target| 2 * thrown.iter().filter(|(_, x)| *x == t).count() as i32;
        assert_eq!((g.life(who), g.life(other(who))), (20, 20 - dealt(Target::Player(other(who)))));
        for c in [wearing[0], wearing[1], elsewhere] {
            assert_eq!(g.state.get_object(c).unwrap().damage_marked as i32, dealt(obj(c)), "{}", g.log());
        }
    });
}

/// The same of a game saved with that ability on the stack before the
/// ability said which Torch paid for it: its `sacrificed` is empty, and the
/// damage is a Torch's all the same and not the creature's.
#[test]
fn a_torch_thrown_in_a_game_saved_before_still_deals_the_damage() {
    let reg = cards();
    let mut g = Game::new(&reg, Step::PrecombatMain, P0);
    let crab = g.put("Fortress Crab", P0);
    let torch = g.attach("Blazing Torch", P0, crab);
    g.start();
    g.activate(P0, crab, 1, &[Target::Player(P1)]);
    let mut saved = serde_json::to_value(&g.state).unwrap();
    let paid = &mut saved["stack"][0]["Ability"]["sacrificed"];
    assert_eq!(*paid, serde_json::to_value(Some(torch)).unwrap());
    *paid = serde_json::Value::Null;
    g.state = serde_json::from_value(saved).unwrap();
    g.state.observe_every_submit = true; // which a save does not keep
    g.resolve_top();
    let line = format!("{} dealt 2 damage to", g.state.obj_name(torch));
    assert_eq!(g.state.game_log.iter().filter(|e| e.message.starts_with(&line)).count(), 1, "{line}\n{}", g.log());
    assert_eq!(g.life(P1), 18);
}

/// CR 604.3a: an ability that defines a creature's power and toughness is
/// characteristic-defining where "it is printed on the card it affects, it
/// was granted to the token it affects by the effect that created the token,
/// or it was acquired by the object it affects as the result of a copy
/// effect"; not one that "directly affect[s] the characteristics of any
/// other objects", as Wreath of Geists, Runechanter's Pike and Glorious
/// Anthem do, or that holds "only if certain conditions are met", as Bonds
/// of Faith's does. What tells them apart on the board is a copy: "the
/// copiable values are the values derived from the text printed on the
/// object" (707.2), so the copy has the defining ability, counting for its
/// own controller, and none of the others, no counter and no pump. And a
/// creature that enters as a copy of something else (Essence of the Wild)
/// has that one's text in place of its own, the ability with it.
#[test]
fn every_ability_that_defines_a_size_is_copied_and_nothing_else_is() {
    let reg = cards();
    // The faces printed with */*: every one of them defines both numbers.
    let mut printing: Vec<String> = reg.all_face_names().iter()
        .filter(|n| { let t = &reg.face_data_by_name(n).unwrap().oracle_text; t.contains("power and toughness are each equal to") })
        .map(|n| (*n).to_string()).collect();
    printing.sort();
    assert_eq!(printing, ["Boneyard Wurm", "Geist-Honored Monk", "Gutter Grime", "Splinterfright", "Sturmgeist"]);

    every("each creature of the pool whose size an ability of its own defines (Boneyard Wurm, Splinterfright, Geist-Honored Monk, \
           Sturmgeist, Gutter Grime's Ooze) and one of a printed size, its controller's own or, of the cards, the other player's, \
           with any of a +1/+1 counter, Spidery Grasp, Wreath of \
           Geists, Runechanter's Pike and Bonds of Faith on it; copied by Cackling Counterpart or an Evil Twin of either \
           player's, or itself entering under Essence of the Wild; none or two of what it counts for its controller, one or three \
           for the other player", |e| {
        let who = e.one(&[P0, P1]);
        let name = e.one(&["Boneyard Wurm", "Splinterfright", "Geist-Honored Monk", "Sturmgeist", "Ooze", "Grizzly Bears"]);
        let way = e.one(&[("Cackling Counterpart", who), ("Evil Twin", P0), ("Evil Twin", P1), ("Essence of the Wild", who)]);
        let foe = other(who);
        // What enters under its own Essence is the controller's.
        let owner = if name == "Ooze" || way.0 == "Essence of the Wild" { who } else { e.one(&[who, foe]) };
        let mine = 2 * e.of(2);
        let theirs = 1 + 2 * e.of(2);
        let on = e.some(&["+1/+1 counter", "Spidery Grasp", "Wreath of Geists", "Runechanter's Pike", "Bonds of Faith"]);

        let mut g = Game::new(&reg, Step::PrecombatMain, way.1);
        for (p, n) in [(who, mine), (foe, theirs)] {
            for _ in 0..n {
                match name {
                    "Sturmgeist" => { g.hand("Forest", p); }
                    "Geist-Honored Monk" => { g.put("Fortress Crab", p); }
                    _ => { g.graveyard("Fortress Crab", p); }
                }
            }
            g.graveyard("Think Twice", p);
            g.graveyard("Forest", p);
            g.put("Glorious Anthem", p); // 1/1 more for each creature, so that none is 0/0
            g.library("Forest", p, 4);
        }
        let grime = g.put("Gutter Grime", who);
        let essence = way.0 == "Essence of the Wild";
        let bears = (name == "Ooze").then(|| g.put("Grizzly Bears", who));
        if essence { g.put("Essence of the Wild", who); }
        g.start();

        // The creature itself: put on the battlefield, or entering there.
        let it = if name == "Ooze" {
            let blade = g.hand("Doom Blade", way.1);
            g.cast_paid(way.1, blade, &[obj(bears.unwrap())]);
            g.resolve_all();
            g.tokens(who)[0]
        } else if essence {
            let it = g.hand(name, who);
            g.cast_paid(who, it, &[]);
            g.resolve_all();
            it
        } else {
            let it = g.put(name, owner);
            let o = g.state.get_object_mut(it).unwrap();
            (o.controller, o.base_controller) = (who, who);
            it
        };
        for what in &on {
            match *what {
                "+1/+1 counter" => g.state.add_counters(it, CounterType::PlusOnePlusOne, 1),
                "Spidery Grasp" => {
                    let grasp = g.hand(what, who);
                    g.cast_paid(who, grasp, &[obj(it)]);
                    g.resolve_top();
                }
                aura => { g.attach(aura, who, it); }
            }
        }

        // What each ability counts, from the cards that are there now.
        let count = |g: &Game, p: PlayerId, zone: Zone, kinds: &[CardType]| g.state.objects_in_id_order().iter()
            .filter(|o| o.zone == zone && (if zone == Zone::Battlefield { o.controller } else { o.owner }) == p
                && (kinds.is_empty() || kinds.iter().any(|&t| g.state.has_card_type(o.id, t, &reg)))).count() as i32;
        let slime = |g: &Game| g.state.get_counter_count(grime, CounterType::Slime) as i32;
        let defined = |g: &Game, p: PlayerId| match name {
            _ if essence => 6,
            "Boneyard Wurm" | "Splinterfright" => count(g, p, Zone::Graveyard, &[CardType::Creature]),
            "Geist-Honored Monk" => count(g, p, Zone::Battlefield, &[CardType::Creature]),
            "Sturmgeist" => count(g, p, Zone::Hand, &[]),
            "Ooze" => slime(g),
            _ => 2,
        };
        let added = |g: &Game| {
            let mut sum = (0, 0);
            for what in &on {
                let (p, t) = match *what {
                    "+1/+1 counter" => (1, 1),
                    "Spidery Grasp" => (2, 4),
                    "Wreath of Geists" => { let n = count(g, who, Zone::Graveyard, &[CardType::Creature]); (n, n) }
                    "Runechanter's Pike" => (count(g, who, Zone::Graveyard, &[CardType::Instant, CardType::Sorcery]), 0),
                    // "+2/+2 as long as it's a Human": of these the Monk alone.
                    _ => if name == "Geist-Honored Monk" && !essence { (2, 2) } else { (0, 0) },
                };
                sum = (sum.0 + p, sum.1 + t);
            }
            sum
        };
        let size = |g: &Game| { let (n, (p, t)) = (defined(g, who) + 1, added(g)); (n + p, n + t) };
        assert_eq!(g.pt(it), size(&g), "{name}\n{}", g.log());
        if essence { return; }

        let copier = g.hand(way.0, way.1);
        g.cast_paid(way.1, copier, &if way.0 == "Evil Twin" { vec![] } else { vec![obj(it)] });
        g.resolve_top();
        let copy = if way.0 == "Evil Twin" { g.choose(obj(it)); copier } else {
            g.tokens(who).into_iter().find(|&t| t != it && g.state.name_of(t, &reg) == g.state.name_of(it, &reg)).expect("the copy")
        };
        g.resolve_all(); // the Spirits of a Monk that entered
        let plain = defined(&g, way.1) + 1;
        assert_eq!(g.pt(copy), (plain, plain), "the copy of {name} is its controller's\n{}", g.log());
        assert_eq!(g.pt(it), size(&g), "{name} itself\n{}", g.log());
    });
}

// ------------------------------------------- 405.6g: conceding at any time

/// CR 405.6g: "A player may concede the game at any time. That player leaves
/// the game immediately." It "doesn't use the stack" (405.6): what is on it
/// is not waited for. Every kind of question there is, by kind: one that is
/// added without a game here fails to build. The other things a player is
/// asked (a mulligan, attackers, blockers, a discard) are in
/// `rules_in_force_3.rs`.
#[test]
fn every_question_takes_a_concede_there_and_then() {
    let reg = cards();
    let kinds = std::cell::RefCell::new(std::collections::BTreeSet::new());
    every("each kind of question the engine asks as something is cast, put on the stack or resolves, or as damage is dealt, of \
           either player, with nothing under it on the stack or a spell of either player's", |e| {
        let who = e.one(&[P0, P1]);
        let foe = other(who);
        let kind = e.one(&["pay", "target", "yes", "card from hand", "looked at", "library", "card type", "trigger order",
            "combat damage", "damage effect", "piles", "pile", "card name", "target set", "object set", "exile set", "X"]);
        // Whose turn it is, for what only the active player can do.
        let active = if matches!(kind, "pile" | "damage effect") { foe } else { who };
        let under = if matches!(kind, "combat damage" | "damage effect" | "looked at" | "card type" | "card name" | "X" | "piles" | "pile") {
            None // what is cast or activated as a sorcery, and combat damage, have an empty stack
        } else { e.one(&[None, Some(P0), Some(P1)]) };

        let step = if matches!(kind, "combat damage" | "damage effect") { Step::BeginCombat } else { Step::PrecombatMain };
        let mut g = Game::new(&reg, step, active);
        for p in [P0, P1] { g.library("Forest", p, 6); }
        // A spell that waits on the stack while the question is asked.
        let below = |g: &mut Game| if let Some(p) = under {
            let bolt = g.hand("Lightning Bolt", p);
            g.cast_paid(p, bolt, &[Target::Player(foe)]);
        };
        match kind {
            "pay" => {
                let (spell, delusion) = (g.hand("Think Twice", who), g.hand("Frightful Delusion", foe));
                g.start();
                below(&mut g);
                g.cast_paid(who, spell, &[]);
                g.cast_paid(foe, delusion, &[obj(spell)]);
                g.resolve_top();
            }
            "target" => {
                for _ in 0..2 { g.put("Grizzly Bears", who); }
                let cathar = g.put("Elder Cathar", who); // dying, a counter on target creature you control
                let blade = g.hand("Doom Blade", who);
                g.start();
                below(&mut g);
                g.cast_paid(who, blade, &[obj(cathar)]);
                g.resolve_top();
            }
            "yes" => {
                g.put("Mentor of the Meek", who);
                g.put("Mountain", who);
                let haunting = g.hand("Midnight Haunting", who); // two 1/1 Spirits at instant speed
                g.start();
                below(&mut g);
                g.cast_paid(who, haunting, &[]);
                g.resolve_top();
                while !matches!(g.state.awaiting_action, Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::YesNo { .. }, .. })) {
                    if g.state.awaiting_action.is_some() { order_triggers_front_first(&mut g.state, &reg); } else { g.resolve_top(); }
                }
            }
            "card from hand" => {
                let (spell, delusion) = (g.hand("Think Twice", who), g.hand("Frightful Delusion", foe));
                for land in ["Forest", "Island"] { g.hand(land, who); }
                g.start();
                below(&mut g);
                g.cast_paid(who, spell, &[]);
                g.cast_paid(foe, delusion, &[obj(spell)]);
                g.resolve_top();
                g.answer(ResolvedChoice::PayDecision(false));
            }
            "looked at" => {
                let spell = g.hand("Forbidden Alchemy", who);
                g.start();
                g.cast_paid(who, spell, &[]);
                g.resolve_top();
            }
            "library" => {
                let amulet = g.put("Traveler's Amulet", who);
                g.put("Mountain", who);
                g.start();
                below(&mut g);
                g.activate(who, amulet, 0, &[]);
                g.resolve_top();
            }
            "card type" => {
                let spell = g.hand("Creeping Renaissance", who);
                g.start();
                g.cast_paid(who, spell, &[]);
                g.resolve_top();
            }
            "trigger order" => {
                for _ in 0..2 { g.put("Gutter Grime", who); }
                let bears = g.put("Grizzly Bears", who);
                let blade = g.hand("Doom Blade", who);
                g.start();
                below(&mut g);
                g.cast_paid(who, blade, &[obj(bears)]);
                g.resolve_top();
            }
            "combat damage" => {
                let wurm = g.put("Orchard Spirit", who);
                g.state.add_counters(wurm, CounterType::PlusOnePlusOne, 3);
                let blockers = [g.put("Moon Heron", foe), g.put("Moon Heron", foe)];
                g.start();
                g.attack(&[wurm]);
                g.block(&blockers.map(|b| (b, wurm)));
                g.pass();
                g.pass();
            }
            "damage effect" => {
                g.put("Undead Alchemist", foe);
                let corpse = g.put("Walking Corpse", foe);
                g.attach("Inquisitor's Flail", foe, corpse);
                g.start();
                g.attack(&[corpse]);
                while g.state.awaiting_action.is_none() { g.pass(); }
                g.block(&[]);
                while g.state.awaiting_action.is_none() { g.pass(); }
            }
            "piles" | "pile" => {
                let liliana = g.put("Liliana of the Veil", active);
                g.state.get_object_mut(liliana).unwrap().counters.insert(CounterType::Loyalty, 7);
                for p in [P0, P1] { for _ in 0..3 { g.put("Grizzly Bears", p); } }
                g.start();
                g.activate(active, liliana, 2, &[Target::Player(other(active))]);
                g.resolve_top();
                // Her controller makes the piles, the other player chooses.
                if kind == "pile" { g.answer(ResolvedChoice::ChosenSubset(vec![])); }
            }
            "card name" => {
                let spell = g.hand("Nevermore", who);
                g.start();
                g.cast_paid(who, spell, &[]);
                g.resolve_top();
            }
            "target set" => {
                let spell = g.hand("Memory's Journey", who);
                for _ in 0..2 { g.graveyard("Forest", foe); }
                g.start();
                below(&mut g);
                g.cast_paid(who, spell, &[Target::Player(foe)]);
            }
            "object set" => {
                let priest = g.put("Skirsdag High Priest", who);
                for _ in 0..3 { g.put("Grizzly Bears", who); }
                g.start();
                g.state.creature_died_this_turn = true;
                below(&mut g);
                g.activate(who, priest, 0, &[]);
            }
            "exile set" => {
                let spell = g.hand("Harvest Pyre", who);
                let bears = g.put("Grizzly Bears", foe);
                for _ in 0..3 { g.graveyard("Forest", who); }
                g.start();
                below(&mut g);
                g.cast_paid(who, spell, &[obj(bears)]);
            }
            _ => {
                let spell = g.hand("Devil's Play", who);
                g.lands("Mountain", who, 4);
                g.start();
                g.cast(who, spell, &[Target::Player(foe)]);
            }
        }
        let (asked, question) = g.prompt();
        let kind_asked = match question {
            ResolutionChoiceKind::PayOrNot { .. } => "pay",
            ResolutionChoiceKind::ChooseTarget { .. } => "target",
            ResolutionChoiceKind::YesNo { .. } => "yes",
            ResolutionChoiceKind::ChooseCardFromHand { .. } => "card from hand",
            ResolutionChoiceKind::ChooseFromLookedAt { .. } => "looked at",
            ResolutionChoiceKind::ChooseFromLibrary { .. } => "library",
            ResolutionChoiceKind::ChooseCardType { .. } => "card type",
            ResolutionChoiceKind::ChooseTriggerOrder { .. } => "trigger order",
            ResolutionChoiceKind::AssignCombatDamage { .. } => "combat damage",
            ResolutionChoiceKind::ChooseDamageEffect { .. } => "damage effect",
            ResolutionChoiceKind::DividePermanentsIntoPiles { .. } => "piles",
            ResolutionChoiceKind::ChoosePile { .. } => "pile",
            ResolutionChoiceKind::ChooseCardName { .. } => "card name",
            ResolutionChoiceKind::ChooseTargetSet { .. } => "target set",
            ResolutionChoiceKind::ChooseObjectSet { .. } => "object set",
            ResolutionChoiceKind::ChooseExileFromGraveyard { .. } => "exile set",
            ResolutionChoiceKind::ChooseXFunding { .. } => "X",
        };
        assert_eq!((asked, kind_asked), (who, kind), "{}", g.log());
        kinds.borrow_mut().insert(kind_asked);
        g.concedes(asked);
    });
    assert_eq!(kinds.borrow().len(), 17, "every ResolutionChoiceKind: {:?}", kinds.borrow());
}

/// CR 405.6g, of a player who is asked nothing but what to do with priority.
#[test]
fn every_priority_takes_a_concede_there_and_then() {
    let reg = cards();
    every("a player with priority, in each step in which a player has it of either player's turn, the stack empty or with a spell \
           of either player's on it", |e| {
        let active = e.one(&[P0, P1]);
        let step = e.one(&STEPS);
        let spell = e.one(&[None, Some(P0), Some(P1)]);
        let who = e.one(&[P0, P1]);
        let mut g = Game::new(&reg, Step::Upkeep, active);
        let bears = g.put("Grizzly Bears", active);
        for p in [P0, P1] { g.library("Forest", p, 2); }
        g.start();
        while !g.at(step) {
            if matches!(g.state.awaiting_action, Some(AwaitingAction::DeclareAttackers)) { g.attack(&[bears]); } else { g.do_nothing(); }
        }
        if let Some(p) = spell {
            let bolt = g.hand("Lightning Bolt", p);
            g.cast_paid(p, bolt, &[Target::Player(other(who))]);
        }
        g.give_priority(who);
        g.concedes(who);
    });
}

impl Game {
    /// `who`, who is asked something, concedes: the game is over with that
    /// answer, the other player has won, nobody is asked anything more, and
    /// nothing else has come of it (no spell or ability has resolved).
    fn concedes(&mut self, who: PlayerId) {
        let (life, stack) = ([self.life(P0), self.life(P1)], self.state.stack.len());
        let mut asked = Vec::new();
        engine::resume_game_loop(&mut self.state, &self.reg, |_, p, legal| {
            asked.push(p);
            assert!(legal.permits(&Action::Concede), "not admitted");
            Action::Concede
        });
        assert_eq!(asked, [who], "one question, and no other after it");
        assert!(matches!(self.state.result, Some(GameResult::Winner(p)) if p == other(who)), "{:?}\n{}", self.state.result, self.log());
        assert_eq!([self.life(P0), self.life(P1)], life);
        assert!(self.state.stack.len() <= stack, "{}", self.log());
        engine::resume_game_loop(&mut self.state, &self.reg, |_, p, _| panic!("p{} is asked in a game that is over", p.0));
    }
}

// --------------------------------- 111.8: a token off the battlefield stays

/// The whole of a game as it is saved, without the tokens that have ceased
/// to exist (which are kept, out of the game, as last known information).
fn whole(state: &GameState) -> serde_json::Value {
    let mut s = state.clone();
    s.ceased_tokens = Default::default();
    serde_json::to_value(&s).expect("a game is saved")
}

/// CR 111.8: "A token that has left the battlefield can't move to another
/// zone or come back onto the battlefield. If such a token would change
/// zones, it remains in its current zone instead. It ceases to exist the
/// next time state-based actions are checked." Each way the engine has of
/// moving one object, tried on each kind of token in each zone a token of the
/// pool can be put into: nothing of the game has changed, the token's place
/// in its zone included.
#[test]
fn every_token_off_the_battlefield_stays_where_it_is_and_ceases_to_exist() {
    let reg = cards();
    every("a Zombie token, a Gutter Grime's Ooze, and token copies of a creature card with an ability in the graveyard, of a \
           double-faced one with either face up, and of a legendary one, of either player's, put into the graveyard, the hand, \
           exile, or the top or bottom of the library, and then moved by each means there is to each zone, under either player's \
           control", |e| {
        let owner = e.one(&[P0, P1]);
        let kind = e.one(&["Zombie", "Ooze", "Skaab Ruinator", "Mayor of Avabruck", "Howlpack Alpha", "Mikaeus, the Lunarch"]);
        let first = e.one(&["graveyard", "hand", "exile", "top", "bottom"]);
        let how = e.one(&["move", "under P0", "under P1", "together", "top", "bottom"]);
        let to = match how {
            "together" => Zone::Battlefield,
            "top" | "bottom" => Zone::Library,
            _ => e.one(&[Zone::Battlefield, Zone::Hand, Zone::Graveyard, Zone::Exile, Zone::Library, Zone::Command]),
        };
        let mut g = Game::new(&reg, Step::PrecombatMain, owner);
        for p in [P0, P1] {
            g.library("Forest", p, 2);
            g.graveyard("Walking Corpse", p);
            g.hand("Forest", p);
        }
        let token = match kind {
            "Zombie" => g.state.create_token_with_subtypes("Zombie", owner, 2, 2, vec![Color::Black], vec![CardType::Creature],
                vec![], vec!["Zombie".into()], &reg)[0],
            "Ooze" => {
                let grime = g.put("Gutter Grime", owner);
                g.state.create_token_with_defined_pt(grime, "", owner, vec![Color::Green], vec![CardType::Creature], vec![],
                    vec!["Ooze".into()], &reg)[0]
            }
            _ => {
                let original = g.put(if kind == "Howlpack Alpha" { "Mayor of Avabruck" } else { kind }, other(owner));
                if kind == "Howlpack Alpha" { turn_over(&mut g, original); }
                g.state.create_token_copy(original, owner, &reg)
            }
        };
        assert!(!g.state.is_card(token), "a token is not a card (108.2b)");
        let there = match first {
            "graveyard" => Zone::Graveyard,
            "hand" => Zone::Hand,
            "exile" => Zone::Exile,
            _ => Zone::Library,
        };
        let position = |at: &str| if at == "top" { mtg_engine::state::LibraryPosition::Top } else { mtg_engine::state::LibraryPosition::Bottom };
        if there == Zone::Library { g.state.put_into_library(token, position(first), &reg); } else { g.state.move_object(token, there, &reg); }
        assert_eq!(g.zone(token), Some(there), "it left the battlefield like a card");
        let before = whole(&g.state);
        match how {
            "move" => { g.state.move_object(token, to, &reg); }
            "under P0" => { g.state.move_object_under_control(token, to, P0, &reg); }
            "under P1" => { g.state.move_object_under_control(token, to, P1, &reg); }
            "together" => g.state.put_onto_battlefield_together(vec![token], Some(other(owner)),
                mtg_engine::state::EntryAdditions::default(), "", "", None, &reg),
            _ => g.state.put_into_library(token, position(how), &reg),
        }
        let after = whole(&g.state);
        for (key, was) in before.as_object().unwrap() {
            assert_eq!(&after[key], was, "{key}, by {how} to {to:?}");
        }
        while mtg_engine::sba::check_state_based_actions(&mut g.state, &reg) {}
        assert_eq!(g.zone(token), None, "it has ceased to exist");
        for p in [P0, P1] {
            let p = g.state.get_player(p);
            assert!(!p.library_order.contains(&token) && !p.graveyard_order.contains(&token));
        }
    });
}

/// CR 111.8, 108.2b, in a game: the one effect of the pool that looks for
/// cards in a zone a token has just been put into. Mirror-Mad Phantasm:
/// "This creature's owner shuffles it into their library. If that player
/// does, they reveal cards from the top of that library until a card named
/// Mirror-Mad Phantasm is revealed. The player puts that card onto the
/// battlefield and all other cards revealed this way into their graveyard."
/// A token copy of it is no card named that, and stays in the library as
/// the others leave it; an Undead Alchemist sees creature cards milled, and
/// no token. The order revealed is the game's own shuffle, worked out on a
/// copy of the game.
#[test]
fn every_phantasm_token_shuffled_into_a_library_is_no_card_in_it() {
    let reg = cards();
    every("Mirror-Mad Phantasm, a card or a token copy of one, of either player's and controlled by either, its ability resolving \
           with none to two lands, none to two other creature cards and none to two cards of its name in its owner's library, \
           shuffled in three ways, an Undead Alchemist of neither player's, of either's or of both, whose abilities are put on \
           the stack in each order", |e| {
        let owner = e.one(&[P0, P1]);
        let controller = e.one(&[P0, P1]);
        let token = e.yes();
        let (lands, creatures, phantasms) = (e.of(3), e.of(3), e.of(3));
        let shuffles = e.of(3);
        let alchemists = e.some(&[P0, P1]);

        let mut g = Game::new(&reg, Step::PrecombatMain, controller);
        let original = g.put("Mirror-Mad Phantasm", if token { other(owner) } else { owner });
        for &p in &alchemists { g.put("Undead Alchemist", p); }
        for (name, n) in [("Forest", lands), ("Walking Corpse", creatures), ("Mirror-Mad Phantasm", phantasms)] { g.library(name, owner, n); }
        g.library("Walking Corpse", other(owner), 3);
        let it = if token { g.state.create_token_copy(original, owner, &reg) } else { original };
        {
            let o = g.state.get_object_mut(it).unwrap();
            (o.controller, o.base_controller) = (controller, controller);
        }
        for land in ["Island", "Swamp"] { g.put(land, controller); }
        for _ in 0..shuffles { g.state.shuffle(&mut [0, 1, 2]); }
        g.start();
        g.activate(controller, it, 0, &[]);

        // What is revealed, from the top: up to the first card of the name.
        let mut order = g.state.get_player(owner).library_order.clone();
        order.push(it);
        g.state.clone().shuffle(&mut order);
        let is = |g: &Game, id: ObjectId, name: &str| g.state.get_object(id).unwrap().name == name;
        let found = order.iter().position(|&c| is(&g, c, "Mirror-Mad Phantasm") && !(token && c == it));
        let revealed = &order[..found.unwrap_or(order.len())];
        let milled: Vec<ObjectId> = revealed.iter().copied().filter(|&c| c != it).collect();
        let seen: Vec<ObjectId> = if alchemists.contains(&other(owner)) {
            milled.iter().copied().filter(|&c| is(&g, c, "Walking Corpse")).collect()
        } else { vec![] };
        let left: Vec<ObjectId> = found.map_or(vec![], |n| order[n + 1..].iter().copied().filter(|&c| !(token && c == it)).collect());
        let had = [P0, P1].map(|p| g.tokens(p).into_iter().filter(|&t| t != it).count());

        g.resolve_top();
        // One for each, and its controller puts them on in the order they like.
        while g.state.awaiting_action.is_some() {
            let (who, ResolutionChoiceKind::ChooseTriggerOrder { options, .. }) = g.prompt() else { panic!("{:?}\n{}", g.prompt(), g.log()) };
            assert_eq!((who, options.len() + g.triggers().len()), (other(owner), seen.len()), "{}", g.log());
            let next = e.of(options.len());
            g.answer(ResolvedChoice::ChosenIndex(next, options[next].clone()));
        }
        assert_eq!(g.triggers().len(), seen.len(), "{}", g.log());
        g.resolve_all();
        if token { assert_eq!(g.zone(it), None, "it has ceased to exist"); }
        assert_eq!(g.zone(original), if token { Some(Zone::Battlefield) } else if found.map(|n| order[n]) == Some(it) {
            Some(Zone::Battlefield)
        } else { Some(Zone::Library) }, "{}", g.log());
        if let Some(n) = found { assert_eq!((g.zone(order[n]), g.controller(order[n])), (Some(Zone::Battlefield), owner)); }
        for &c in &milled {
            assert_eq!(g.zone(c), Some(if seen.contains(&c) { Zone::Exile } else { Zone::Graveyard }), "{}", g.log());
        }
        assert_eq!(g.state.get_player(owner).library_order, left, "{}", g.log());
        assert_eq!(g.state.get_player(other(owner)).library_order.len(), 3);
        for p in [P0, P1] {
            let made = if p == other(owner) { seen.len() } else { 0 };
            assert_eq!(g.tokens(p).len(), had[usize::from(p.0)] + made, "a Zombie for each creature card milled\n{}", g.log());
        }
    });
}

// ------------------- 108.2, 108.2b: what is said of cards passes tokens over

/// The tokens put where only cards should be counted: a Zombie, a Spirit,
/// and a token copy of a creature card whose abilities work in a graveyard,
/// each in the graveyard, the hand and exile of each player.
fn tokens_everywhere(reg: &CardRegistry) -> Vec<mtg_engine::state::GameObject> {
    let mut s = game_at_step(Step::PrecombatMain, P0);
    let ruinator = named_permanent(&mut s, reg, "Skaab Ruinator", P0);
    let made = [
        s.create_token_with_subtypes("Zombie", P0, 2, 2, vec![Color::Black], vec![CardType::Creature], vec![], vec!["Zombie".into()], reg)[0],
        s.create_token_with_subtypes("Spirit", P0, 1, 1, vec![Color::White], vec![CardType::Creature], vec![Keyword::Flying], vec!["Spirit".into()], reg)[0],
        s.create_token_copy(ruinator, P0, reg),
    ];
    let mut out = Vec::new();
    for p in [P0, P1] { for zone in [Zone::Graveyard, Zone::Hand, Zone::Exile] { for id in made {
        let mut o = s.get_object(id).unwrap().clone();
        o.id = mtg_engine::ids::ObjectId(90_000 + out.len() as u64);
        (o.owner, o.controller, o.base_controller, o.zone) = (p, p, p, zone);
        assert!(o.is_token);
        out.push(o);
    } } }
    out
}

/// A game watched for what a token in a graveyard, a hand or exile changes.
struct Watched<'a> { g: Game, tokens: &'a [mtg_engine::state::GameObject], resolved: Vec<Resolved> }

/// What a resolution was of: the name of a card or a face, and what kind of
/// line, a spell's own, a triggered ability's or an activated one's.
type Resolved = (String, Of);
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Of { Spell, Trigger, Activation }

/// The lines of a face that speak of cards and do something as they resolve,
/// by their first words (the rest are static, and seen in the sizes).
fn speaking_of_cards(face: &mtg_engine::cards::CardData) -> Vec<Resolved> {
    let spell = face.card_types.iter().any(|t| matches!(t, CardType::Instant | CardType::Sorcery));
    face.oracle_text.lines().filter_map(|line| {
        let line = line.split('(').next().unwrap(); // no reminder text
        if !line.contains(" card") { return None; }
        let line = line.strip_prefix("Morbid \u{2014} ").unwrap_or(line);
        let of = if ["When ", "Whenever ", "At "].iter().any(|w| line.starts_with(w)) { Of::Trigger }
            else if line.contains(':') { Of::Activation }
            else if spell && !line.starts_with("As an additional cost") { Of::Spell }
            else { return None };
        Some((face.name.clone(), of))
    }).collect()
}

impl Watched<'_> {
    fn with_tokens(&self) -> GameState {
        let mut s = self.g.state.clone();
        for o in self.tokens {
            if o.zone == Zone::Graveyard { s.get_player_mut(o.owner).graveyard_order.push(o.id); }
            s.objects.insert(o.id, o.clone());
        }
        s
    }
    /// `does` to the game as it is and to the game with the tokens in it:
    /// the same has come of both, to the last line that is logged.
    fn the_same_comes_of(&self, what: &str, does: &dyn Fn(&mut GameState)) {
        let (mut without, mut with) = (self.g.state.clone(), self.with_tokens());
        for s in [&mut without, &mut with] { s.game_log.clear(); }
        does(&mut without);
        does(&mut with);
        for o in self.tokens {
            // State-based actions may have been checked in the doing.
            with.objects.remove(&o.id);
            with.ceased_tokens.remove(&o.id);
            with.get_player_mut(o.owner).graveyard_order.retain(|&id| id != o.id);
        }
        // A token that ceases to exist in the cleanup step is a state-based
        // action performed in it, so the active player has priority and
        // another cleanup step follows (514.3a), whatever any text says of
        // cards.
        if without.step == Step::Cleanup { (with.cleanup_repeat, with.priority_player) = (without.cleanup_repeat, without.priority_player); }
        if serde_json::to_vec(&without).unwrap() == serde_json::to_vec(&with).unwrap() { return; }
        let (a, b) = (serde_json::to_value(&without).unwrap(), serde_json::to_value(&with).unwrap());
        for (key, was) in a.as_object().unwrap() { assert_eq!(was, &b[key], "{key}, {what}\n{}", self.g.log()); }
    }
    /// Every size on the battlefield, and what is offered for the question
    /// that is open. (Not what is offered to a player with priority, who has
    /// it only once state-based actions have been checked: 704.3.)
    fn the_same_is_offered(&self) {
        let with = self.with_tokens();
        if self.g.state.awaiting_action.is_some() {
            let offers = |s: &GameState| serde_json::to_value(engine::legal_actions(s, &self.g.reg)).unwrap();
            assert_eq!(offers(&self.g.state), offers(&with), "offers\n{}", self.g.log());
        }
        for o in self.g.state.objects.values().filter(|o| o.zone == Zone::Battlefield) {
            let size = |s: &GameState| (s.effective_power(o.id, &self.g.reg), s.effective_toughness(o.id, &self.g.reg));
            assert_eq!(size(&self.g.state), size(&with), "the size of {}\n{}", o.name, self.g.log());
        }
    }
    fn act(&mut self, who: PlayerId, action: &Action) {
        let reg = self.g.reg.clone();
        self.the_same_comes_of("as an answer is taken", &|s| *s = engine::submit_action(s, action, &reg));
        self.g.act(who, action);
        // What waits on the stack, each time something was put there.
        if self.g.state.awaiting_action.is_none() && !self.g.over() && !self.g.state.stack.is_empty() {
            self.the_top_resolves();
        }
    }
    /// What comes of the top of the stack, in a game that goes no further.
    fn the_top_resolves(&mut self) {
        let (reg, s) = (self.g.reg.clone(), &self.g.state);
        self.the_same_comes_of("as the top of the stack resolves", &|s| mtg_engine::stack::resolve_top_of_stack(s, &reg));
        self.resolved.push(match s.stack.last().expect("something on the stack") {
            StackEntry::Spell(id) => (s.name_of(*id, &reg), Of::Spell),
            StackEntry::Trigger(t) => (s.name_of(t.source.id, &reg), Of::Trigger),
            StackEntry::Ability { source_id, .. } => (s.name_of(*source_id, &reg), Of::Activation),
        });
    }
    /// The first answer to whatever is asked: the first offered, the largest
    /// set, every creature attacking and none blocking. Every other answer
    /// offered is tried first, on a copy of the game.
    fn answer(&mut self) {
        let legal = self.g.legal();
        let (who, action) = match self.g.state.awaiting_action.clone().expect("a question") {
            AwaitingAction::DeclareAttackers => {
                let Some(CombatPrompt::ChooseAttackers { eligible, defending_player, .. }) = &legal.combat_prompt else { panic!("no prompt") };
                (self.g.state.active_player, Action::DeclareAttackers {
                    attackers: eligible.iter().map(|&a| (a, *defending_player)).collect(), planeswalker_attacks: vec![] })
            }
            AwaitingAction::DeclareBlockers { defending_player } => (defending_player, Action::DeclareBlockers { assignments: vec![] }),
            AwaitingAction::ResolutionChoice { player, choice, .. } => (player, Action::ResolveChoice { choice: match choice {
                ResolutionChoiceKind::ChooseTargetSet { options, max, .. } => ResolvedChoice::ChosenTargetSet(options.into_iter().take(max).collect()),
                ResolutionChoiceKind::ChooseObjectSet { options, max, .. } => ResolvedChoice::ChosenObjectSet(options.into_iter().take(max).collect()),
                ResolutionChoiceKind::ChooseExileFromGraveyard { options, max, .. } => ResolvedChoice::ChosenExileSet(options.into_iter().take(max).collect()),
                ResolutionChoiceKind::DividePermanentsIntoPiles { permanents, .. } =>
                    ResolvedChoice::ChosenSubset(permanents[..permanents.len() / 2].to_vec()),
                ResolutionChoiceKind::ChooseXFunding { options, .. } => {
                    let mut paid = mtg_engine::funding::FundingResponse::default();
                    if let Some((kind, n)) = options.pool.iter().next() { paid.pool.insert(*kind, (*n).min(2)); }
                    ResolvedChoice::XFunding(paid)
                }
                _ => match legal.actions.iter().find(|a| matches!(a, Action::ResolveChoice { .. })) {
                    Some(Action::ResolveChoice { choice }) => choice.clone(),
                    _ => panic!("nothing offered: {:?}", self.g.state.awaiting_action),
                },
            } }),
            _ => {
                let set = legal.set_prompt.clone().expect("a set to choose");
                (set.player, set.answer(set.options[..set.min].to_vec()))
            }
        };
        self.the_same_is_offered();
        let reg = self.g.reg.clone();
        for other in legal.actions.iter().filter(|a| matches!(a, Action::ResolveChoice { .. }) && **a != action) {
            self.the_same_comes_of("as another answer is taken", &|s| *s = engine::submit_action(s, other, &reg));
        }
        self.act(who, &action);
    }
    /// Until a player has priority with nothing on the stack.
    fn settle(&mut self) {
        while !self.g.over() && (self.g.state.awaiting_action.is_some() || !self.g.state.stack.is_empty()) {
            if self.g.state.awaiting_action.is_some() { self.answer(); } else {
                let p = self.g.holder();
                self.act_pass(p);
            }
        }
    }
    fn act_pass(&mut self, who: PlayerId) { self.g.act(who, &Action::PassPriority); self.new_top(); }
    /// The next thing on the stack, once what was above it has resolved.
    fn new_top(&mut self) {
        let g = &self.g;
        if g.over() || g.state.awaiting_action.is_some() || g.state.stack.is_empty() || g.state.consecutive_passes != 0 { return; }
        self.the_top_resolves();
    }
    /// `who`, with ten mana of each color, takes the first action offered
    /// that is `wanted`, if one is.
    fn take(&mut self, who: PlayerId, wanted: &dyn Fn(&Action) -> bool) {
        if self.g.over() { return; }
        self.g.give_priority(who);
        let pool = self.g.state.get_player(who).mana_pool.clone();
        for m in [ManaType::White, ManaType::Blue, ManaType::Black, ManaType::Red, ManaType::Green] {
            self.g.state.get_player_mut(who).mana_pool.add(m, 10);
        }
        self.the_same_is_offered();
        let action = self.g.legal().actions.into_iter().find(|a| wanted(a));
        if let Some(action) = action { self.act(who, &action); self.settle(); }
        if !self.g.over() { self.g.state.get_player_mut(who).mana_pool = pool; }
    }
}

impl Watched<'_> {
    /// Each activated and loyalty ability of `it`, and each it gives the
    /// creature it is on, in a game of its own that goes no further: used by
    /// `who` with everything there that it needs.
    fn each_ability(&mut self, who: PlayerId, it: ObjectId, on: ObjectId) {
        let before = self.g.clone();
        self.g.give_priority(who);
        self.g.state.creature_died_this_turn = true;
        let named = self.g.state.obj_name(it);
        if named.starts_with("Bloodline Keeper") { self.g.lands("Vampire Interloper", who, 5); }
        // Three more to exile, tap or sacrifice.
        for _ in 0..3 { self.g.put("Grizzly Bears", who); self.g.graveyard("Grizzly Bears", who); }
        let o = self.g.state.get_object_mut(it).unwrap();
        o.counters.insert(CounterType::Study, 3);
        if o.counters.contains_key(&CounterType::Loyalty) { o.counters.insert(CounterType::Loyalty, 9); }
        for id in [it, on] {
            let o = self.g.state.get_object_mut(id).unwrap();
            (o.tapped, o.summoning_sick) = (false, false);
        }
        let ready = self.g.clone();
        let behavior = self.g.reg.get(self.g.state.get_object(it).unwrap().card_id).expect("a card");
        let mut due: std::collections::BTreeSet<(ObjectId, usize, bool)> = std::collections::BTreeSet::new();
        let given = (ready.state.get_object(it).unwrap().attached_to == Some(on)).then_some(on);
        for id in [Some(it), given].into_iter().flatten() { for a in behavior.activated_abilities(&ready.state, id, &ready.reg) { due.insert((id, a.ability_index, false)); } }
        for a in behavior.loyalty_abilities(&ready.state, it) { due.insert((it, a.ability_index, true)); }
        for (id, index, loyalty) in due {
            self.g = ready.clone();
            let were = self.resolved.len();
            self.take(who, &|a| match a {
                Action::ActivateAbility { object_id, ability_index, .. } => !loyalty && (*object_id, *ability_index) == (id, index),
                Action::ActivateLoyaltyAbility { object_id, ability_index, .. } => loyalty && (*object_id, *ability_index) == (id, index),
                _ => false,
            });
            assert!(self.resolved.len() > were, "ability {index} of {} was not used", ready.state.obj_name(id));
        }
        self.g = before;
    }
}

/// `name`, a card of `who`'s, or a double-faced one on the battlefield with
/// its back face up, through their turn and the combat of the next, watched:
/// what resolved.
fn a_turn_of_each_with(reg: &Rc<CardRegistry>, tokens: &[mtg_engine::state::GameObject], name: &str, back: bool, who: PlayerId) -> Vec<Resolved> {
    let foe = other(who);
    let data = reg.card_data(reg.get_id_by_name(name).unwrap()).unwrap();
    let mut g = Game::new(reg, Step::EndStep, foe);
    let mut bears = None;
    for p in [who, foe] {
        for creature in ["Walking Corpse", "Moon Heron", "Grizzly Bears"] {
            let it = g.put(creature, p);
            if p == who { bears = Some(it); }
            g.graveyard(creature, p);
        }
        for thing in ["Butcher's Cleaver", "Full Moon's Rise", "Forest"] { g.put(thing, p); }
        for card in ["Think Twice", "Forest"] { g.graveyard(card, p); g.hand(card, p); }
        g.hand("Walking Corpse", p);
        let exiled = g.graveyard("Think Twice", p);
        g.state.move_object(exiled, Zone::Exile, reg);
        for card in ["Walking Corpse", "Forest", "Think Twice", "Moon Heron", "Forest", "Grizzly Bears", "Curse of the Pierced Heart"] { g.library(card, p, 1); }
    }
    let permanent = !data.card_types.iter().any(|t| matches!(t, CardType::Instant | CardType::Sorcery));
    let there = permanent.then(|| {
        let it = g.put(name, who);
        if back { mtg_engine::cards::helpers::transform_quietly(&mut g.state, it, reg); }
        let has = |s: &str| data.subtypes.iter().any(|t| t == s);
        let o = g.state.get_object_mut(it).unwrap();
        if has("Curse") { o.attached_to_player = Some(foe); } else if has("Aura") || has("Equipment") { o.attached_to = bears; }
        it
    });
    let in_hand = g.hand(name, who);
    g.graveyard(name, who);
    g.start();
    let mut w = Watched { g, tokens, resolved: Vec::new() };
    // What is offered of two of a card in a hand or a graveyard is one.
    let card = reg.get_id_by_name(name).unwrap();
    let each_in = |w: &Watched, zone: Zone| w.g.state.ids_in_zone(zone, who, |o| o.card_id == card);

    let mut turns = 0;
    let mut step = Step::Untap;
    while !w.g.over() {
        if w.g.state.awaiting_action.is_some() || !w.g.state.stack.is_empty() { w.new_top(); w.settle(); continue; }
        // Once in each step with an empty stack.
        if w.g.state.step != step {
            step = w.g.state.step;
            turns += usize::from(step == Step::Upkeep);
            if turns == 2 && step == Step::PostcombatMain { break; }
            if matches!(step, Step::Upkeep | Step::DeclareAttackers | Step::PostcombatMain) { w.the_same_is_offered(); }
            if w.g.state.active_player == who && step == Step::PrecombatMain {
                if let Some(it) = there { w.each_ability(who, it, bears.unwrap()); }
                let held = each_in(&w, Zone::Hand);
                let cast = |a: &Action| matches!(a, Action::CastSpell { object_id, .. } if held.contains(object_id));
                if data.oracle_text.contains("Morbid") {
                    // In a game of its own with no creature dead that turn.
                    let before = w.g.clone();
                    w.take(who, &cast);
                    w.g = before;
                    w.g.state.creature_died_this_turn = true;
                }
                w.take(who, &cast);
                if !permanent && !w.g.over() && w.g.zone(in_hand) == Some(Zone::Hand) {
                    // In response to a spell, for what counters one.
                    let bolt = w.g.hand("Lightning Bolt", foe);
                    w.g.cast_paid(foe, bolt, &[Target::Player(who)]);
                    w.take(who, &cast);
                    w.settle();
                }
                for index in 0..4 {
                    w.take(who, &|a| match a {
                        Action::ActivateAbility { object_id, ability_index, .. } | Action::ActivateLoyaltyAbility { object_id, ability_index, .. } =>
                            (there == Some(*object_id) || (*object_id == bears.unwrap() && data.subtypes.iter().any(|t| t == "Aura" || t == "Equipment")))
                                && *ability_index == index,
                        _ => false,
                    });
                }
                let buried = each_in(&w, Zone::Graveyard);
                w.take(who, &|a| matches!(a, Action::CastSpell { object_id, .. } if buried.contains(object_id)));
                w.take(who, &|a| matches!(a, Action::PlayLand { object_id, .. } if *object_id == in_hand));
            }
            if w.g.state.active_player == who && step == Step::PostcombatMain {
                // A Curse is there for the other player's upkeep.
                if let Some(it) = there.filter(|_| !data.subtypes.iter().any(|t| t == "Curse")) {
                    for killer in ["Smite the Monstrous", "Doom Blade", "Naturalize"] {
                        if w.g.over() || w.g.zone(it) != Some(Zone::Battlefield) { break; }
                        let killer = w.g.hand(killer, who);
                        w.take(who, &|a| matches!(a, Action::CastSpell { object_id, targets, .. } if *object_id == killer && targets[..] == [obj(it)]));
                    }
                    if !w.g.over() && w.g.zone(it) == Some(Zone::Battlefield) && w.g.state.is_creature(it, reg) {
                        let reap = w.g.hand("Altar's Reap", who);
                        w.take(who, &|a| matches!(a, Action::CastSpell { object_id, sacrifice, .. } if *object_id == reap && *sacrifice == Some(it)));
                    }
                }
            }
            continue;
        }
        let p = w.g.holder();
        w.act_pass(p);
    }
    w.resolved
}

/// CR 108.2: "When a rule or text on a card refers to a 'card,' it means
/// only a Magic card or an object represented by a Magic card." CR 108.2b:
/// "Tokens aren't considered cards." So whatever counts, names, offers,
/// takes or chooses cards in a graveyard, a hand or exile (where only cards
/// are spoken of) does with a token there what it does without one. A token
/// is there from the moment it leaves the battlefield until state-based
/// actions are next checked (111.8), which is within a resolution or while a
/// size is worked out, so it is put there for just that.
#[test]
fn every_text_of_a_creature_card_passes_a_token_over() { texts_pass_tokens_over(true, P0, 350); }

#[test]
fn every_text_of_a_creature_card_of_the_other_player_passes_a_token_over() { texts_pass_tokens_over(true, P1, 350); }

#[test]
fn every_text_of_a_card_that_is_no_creature_passes_a_token_over() { texts_pass_tokens_over(false, P0, 220); }

#[test]
fn every_text_of_a_card_that_is_no_creature_of_the_other_player_passes_a_token_over() { texts_pass_tokens_over(false, P1, 220); }

fn texts_pass_tokens_over(creatures: bool, who: PlayerId, at_least: usize) {
    let reg = cards();
    let tokens = tokens_everywhere(&reg);
    let mut names: Vec<(String, bool)> = Vec::new();
    for n in reg.all_names() {
        let card = reg.get(reg.get_id_by_name(n).unwrap()).unwrap();
        if card.card_data().card_types.contains(&CardType::Creature) != creatures { continue; }
        names.push((n.to_string(), false));
        if card.back_face_data().is_some() { names.push((n.to_string(), true)); }
    }
    names.sort();
    let resolved = std::cell::RefCell::new(Vec::new());
    every(&format!("each card of the pool that is {} creature card, on the battlefield, in the hand and in the graveyard of {}, over \
           that player's turn and through the next one's combat, a double-faced one with either face up: every size at upkeep, as \
           attackers are declared and after combat; what comes of every action, of every answer offered to a question it asks and of every \
           resolution as it is cast, if need be with a creature dead that turn or a spell to counter, cast from the graveyard, attacks, \
           triggers and dies; and the same of each of its activated and loyalty abilities with what it takes to use it there; every line \
           that says \"card\" among what resolved; \
           with a Zombie token, a Spirit token and a token copy of Skaab Ruinator in each player's graveyard, hand and exile",
           if creatures { "a" } else { "no" }, if who == P0 { "the first player" } else { "the second player" }), |e| {
        let (name, back) = &names[e.of(names.len())];
        resolved.borrow_mut().extend(a_turn_of_each_with(&reg, &tokens, name, *back, who));
    });
    let resolved = resolved.into_inner();
    assert!(resolved.len() > at_least, "resolutions watched: {}", resolved.len());
    // Every line that says "card" was among them.
    let missing: Vec<Resolved> = names.iter().flat_map(|(n, back)| {
        let card = reg.get(reg.get_id_by_name(n).unwrap()).unwrap();
        speaking_of_cards(&if *back { card.back_face_data().unwrap() } else { card.card_data() })
    }).filter(|line| !resolved.contains(line)).collect();
    assert!(missing.is_empty(), "lines that speak of cards and never resolved: {missing:?}");
}

/// CR 603.2a, of when it triggers: "Because they aren't cast or activated,
/// triggered abilities can trigger even when it isn't legal to cast spells
/// and activate abilities." A creature that dies while no player has
/// priority: in the cleanup step, in which none is given ("until end of
/// turn" ends there, and what kept its toughness above 0 with it: 514.2,
/// 704.5f, 514.3a), as combat damage is dealt, as a spell resolves, and as a
/// cost is paid in the middle of an activation. Its ability triggers in each,
/// and does what it says.
#[test]
fn every_death_triggers_at_the_moments_at_which_nothing_can_be_cast() {
    let reg = cards();
    let mut printing: Vec<String> = reg.all_names().into_iter()
        .filter(|n| reg.card_data(reg.get_id_by_name(n).unwrap()).unwrap().oracle_text.to_lowercase()
            .replace("whenever this creature or another creature dies", "when this creature dies").contains("when this creature dies"))
        .map(Into::into).collect();
    printing.sort();
    let known = ["Bitterheart Witch", "Doomed Traveler", "Elder Cathar", "Falkenrath Noble", "Mausoleum Guard",
        "Moldgraf Monstrosity", "Pitchburn Devils", "Selhoff Occultist"];
    assert_eq!(printing, known, "every creature with an ability that triggers when it dies");

    every("each creature of the pool with an ability that triggers when it dies, of either player's, in either player's turn, \
           dying in the cleanup step, as combat damage is dealt, as a spell resolves, or as it is sacrificed for the cost of an \
           ability", |e| {
        let who = e.one(&[P0, P1]);
        let foe = other(who);
        let active = e.one(&[P0, P1]);
        let name = e.one(&known);
        let moment = e.one(&["cleanup", "combat damage", "a spell resolves", "a cost is paid"]);

        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let it = g.put(name, who);
        let bears = g.put("Grizzly Bears", who);
        for p in [P0, P1] { g.library("Forest", p, 4); }
        let heron = g.put("Moon Heron", foe); // 3/2, flying
        let disciple = g.put("Disciple of Griselbrand", who);
        g.start();
        let toughness = g.pt(it).1 as u32;
        let shrink = |g: &mut Game, n: u32| if n > 0 { g.state.add_counters(it, CounterType::MinusOneMinusOne, n) };
        let life = [g.life(P0), g.life(P1)];
        let mut gained = 0;
        match moment {
            "cleanup" => {
                let grasp = g.hand("Spidery Grasp", who); // +2/+4 until end of turn
                g.cast_paid(who, grasp, &[obj(it)]);
                g.resolve_top();
                shrink(&mut g, toughness);
                assert_eq!(g.pt(it).1, 4);
                while g.state.step != Step::Cleanup { g.do_nothing(); }
            }
            "combat damage" => {
                shrink(&mut g, toughness - 1);
                if active == who { g.attack(&[it]); g.block(&[(heron, it)]); } else {
                    // The Bears of the other player, for a creature with no reach.
                    let attacker = g.put("Grizzly Bears", foe);
                    g.attack(&[attacker]);
                    g.block(&[(it, attacker)]);
                }
                while g.state.step == Step::DeclareBlockers && g.state.awaiting_action.is_none() { g.pass(); }
            }
            "a spell resolves" => {
                shrink(&mut g, toughness - 1);
                let flame = g.hand("Geistflame", active);
                g.cast_paid(active, flame, &[obj(it)]);
                g.resolve_top();
            }
            _ => {
                g.give_priority(who);
                g.state.get_player_mut(who).mana_pool.add(ManaType::Black, 1);
                let action = g.legal().actions.into_iter().find(|a| matches!(a,
                    Action::ActivateAbility { object_id, sacrifice: Some(s), .. } if *object_id == disciple && *s == it)).expect("offered");
                g.act(who, &action);
                gained = toughness as i32; // from the ability it paid for
            }
        }
        // It has died, and its ability asks for its target as it is put on
        // the stack, or is there.
        assert_eq!(g.zone(it), Some(Zone::Graveyard), "{moment}\n{}", g.log());
        while matches!(g.state.awaiting_action, Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseTarget { .. }, .. })) {
            let options = g.options();
            let at = if options.contains(&Target::Player(foe)) { Target::Player(foe) } else { obj(bears) };
            g.choose(at);
        }
        assert_eq!(g.triggers(), [it], "{name}, {moment}\n{}", g.log());
        if moment == "cleanup" { assert_eq!(g.state.step, Step::Cleanup, "in the step itself"); }
        // The active player has priority then, or who activated (117.3b, 117.3c).
        assert_eq!(g.holder(), if moment == "a cost is paid" { who } else { active });

        // What it says, by its Oracle text.
        g.resolve_top();
        match name {
            "Bitterheart Witch" => assert_eq!(g.prompt().0, who, "\"you may search your library\""),
            "Doomed Traveler" => assert_eq!(g.tokens(who).len(), 1),
            "Mausoleum Guard" => assert_eq!(g.tokens(who).len(), 2),
            "Elder Cathar" => assert_eq!(g.pt(bears), (3, 3)),
            "Moldgraf Monstrosity" => assert_eq!(g.zone(it), Some(Zone::Exile)),
            "Pitchburn Devils" => assert_eq!(g.life(foe), life[usize::from(foe.0)] - 3),
            "Falkenrath Noble" => assert_eq!((g.life(foe), g.life(who)), (life[usize::from(foe.0)] - 1, life[usize::from(who.0)] + 1)),
            _ => assert_eq!(g.state.get_player(foe).library_order.len(), 3, "Selhoff Occultist mills a card"),
        }
        if name == "Bitterheart Witch" { return; }
        g.resolve_all();
        let noble = i32::from(name == "Falkenrath Noble");
        assert_eq!(g.life(who), life[usize::from(who.0)] + gained + noble);
        if moment != "cleanup" { return; }
        // CR 514.3a: another cleanup step begins once the stack is empty and
        // all players pass, and then the turn is over.
        let turn = g.state.turn_number;
        g.pass();
        g.pass();
        assert_eq!((g.state.turn_number, g.state.active_player), (turn + 1, other(active)), "{}", g.log());
    });
}
