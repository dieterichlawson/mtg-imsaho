//! Ranges of rules of parts 601 to 616 of the Comprehensive Rules in force
//! (effective November 6, 2026) whose proofs a second reader found too
//! narrow for what the rule says: what they left open was not what the rule
//! ranges over, or the rule's own condition was handed to the engine's
//! function as given. Each test plays every combination of the range it
//! states (`common/every.rs`) through the engine's own game loop, every
//! action one the engine offers, and holds the outcome to one worked out
//! here from the rule's text.
mod common;
#[path = "common/every.rs"]
mod every;

use common::*;
use every::every;
use mtg_engine::actions::{Action, CombatPrompt, ResolvedChoice, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine::{self, LegalActions};
use mtg_engine::state::{AwaitingAction, ResolutionChoiceKind};
use mtg_engine::types::*;

const BOTH: [PlayerId; 2] = [P0, P1];

fn obj(id: ObjectId) -> Target { Target::Object(id) }
fn other(who: PlayerId) -> PlayerId { PlayerId(1 - who.0) }

/// A game played one decision at a time through the engine's loop.
struct Game<'a> {
    state: GameState,
    reg: &'a CardRegistry,
}

impl<'a> Game<'a> {
    fn new(reg: &'a CardRegistry, step: Step, active: PlayerId) -> Self {
        let mut state = game_at_step(step, active);
        state.observe_every_submit = true;
        Self { state, reg }
    }

    fn put(&mut self, name: &str, who: PlayerId) -> ObjectId { named_permanent(&mut self.state, self.reg, name, who) }
    fn hand(&mut self, name: &str, who: PlayerId) -> ObjectId { spell_in_hand(&mut self.state, self.reg, name, who) }
    fn library(&mut self, name: &str, who: PlayerId, n: usize) -> Vec<ObjectId> {
        stock_library_with(&mut self.state, self.reg, who, name, n)
    }
    /// Mana of every colour in `who`'s pool, `n` of each.
    fn fund(&mut self, who: PlayerId, n: u32) {
        add_mana(&mut self.state, who, &[(ManaType::White, n), (ManaType::Blue, n), (ManaType::Black, n), (ManaType::Red, n), (ManaType::Green, n)]);
    }

    /// Setup done: nothing that placing the board queued is an event of the game.
    fn start(&mut self) {
        self.state.forget_events();
        self.state.pending_triggers.clear();
        self.state.creature_died_this_turn = false;
        engine::resume_game_loop(&mut self.state, self.reg, |_, _, _| Action::AbandonGame);
    }

    /// `who` takes `action`, which must be offered to them now; the loop then
    /// runs to the next decision.
    fn act(&mut self, who: PlayerId, action: &Action) {
        let mut played = false;
        engine::resume_game_loop(&mut self.state, self.reg, |s, p, legal| {
            if played { return Action::AbandonGame; }
            assert_eq!(p, who, "p{} is asked, not p{}, for {action:?}; awaiting {:?}", p.0, who.0, s.awaiting_action);
            assert!(legal.permits(action), "not offered to p{}: {action:?}; offered {:?}", p.0, legal.actions);
            played = true;
            action.clone()
        });
        assert!(played, "nobody was asked");
    }

    fn legal(&self) -> LegalActions { engine::legal_actions(&self.state, self.reg) }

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

    /// Both players pass: the top of the stack resolves (up to its first question).
    fn resolve_top(&mut self) {
        assert!(!self.state.stack.is_empty(), "nothing to resolve\n{}", self.log());
        self.pass();
        if self.state.awaiting_action.is_none() { self.pass(); }
    }
    /// Each way `spell` may be cast now at `targets`.
    fn casts(&self, spell: ObjectId, targets: &[Target]) -> Vec<Action> {
        self.legal().actions.into_iter().filter(|a| matches!(a,
            Action::CastSpell { object_id, targets: t, .. } if *object_id == spell && t.as_slice() == targets)).collect()
    }
    /// Cast `spell` at `targets`, as the engine offers it.
    fn cast(&mut self, who: PlayerId, spell: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        let action = self.casts(spell, targets).into_iter().next().unwrap_or_else(|| panic!(
            "{} at {targets:?} is not offered\n{}", self.state.obj_name(spell), self.log()));
        self.act(who, &action);
    }
    fn activation(&self, source: ObjectId, index: usize, targets: &[Target]) -> Option<Action> {
        self.legal().actions.into_iter().find(|a| matches!(a,
            Action::ActivateAbility { object_id, ability_index, targets: t, .. }
                if *object_id == source && *ability_index == index && t.as_slice() == targets))
    }
    fn activate(&mut self, who: PlayerId, source: ObjectId, index: usize, targets: &[Target]) {
        self.give_priority(who);
        let action = self.activation(source, index, targets).unwrap_or_else(|| panic!(
            "ability {index} of {} at {targets:?} is not offered\n{}", self.state.obj_name(source), self.log()));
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
    fn choose(&mut self, target: Target) {
        match self.prompt().1 {
            ResolutionChoiceKind::ChooseTarget { options, .. } =>
                assert!(options.contains(&target), "{target:?} not among {options:?}"),
            other => panic!("expected a target to choose, got {other:?}"),
        }
        self.answer(ResolvedChoice::ChosenTarget(Some(target)));
    }

    /// The next decision of a turn in which nothing is done.
    fn pass_or_declare_nothing(&mut self) {
        match &self.state.awaiting_action {
            Some(AwaitingAction::DeclareAttackers) => self.attack(&[]),
            Some(AwaitingAction::DeclareBlockers { .. }) => self.block(&[]),
            None => self.pass(),
            other => panic!("{other:?}\n{}", self.log()),
        }
    }
    /// Pass (declaring no attack and no block) until `step` has begun and
    /// someone is asked something there.
    fn advance_to(&mut self, step: Step) {
        for _ in 0..200 {
            if self.state.step == step { return; }
            self.pass_or_declare_nothing();
        }
        panic!("never reached {step:?}");
    }
    /// On to the precombat main phase of the next turn.
    fn next_main(&mut self) {
        let turn = self.state.turn_number;
        while self.state.turn_number == turn { self.pass_or_declare_nothing(); }
        self.advance_to(Step::PrecombatMain);
    }
    fn attack(&mut self, attackers: &[ObjectId]) {
        self.advance_to(Step::DeclareAttackers);
        let active = self.state.active_player;
        if let Some(CombatPrompt::ChooseAttackers { eligible, .. }) = self.legal().combat_prompt {
            for a in attackers { assert!(eligible.contains(a), "{a:?} may not attack"); }
        } else { panic!("no attack to declare: {:?}", self.state.awaiting_action); }
        self.act(active, &Action::DeclareAttackers {
            attackers: attackers.iter().map(|&a| (a, other(active))).collect(), planeswalker_attacks: vec![] });
    }
    fn block(&mut self, blocks: &[(ObjectId, ObjectId)]) {
        self.advance_to(Step::DeclareBlockers);
        let defender = other(self.state.active_player);
        if let Some(CombatPrompt::ChooseBlockers { legal_blocks, .. }) = self.legal().combat_prompt {
            for (b, a) in blocks { assert!(legal_blocks[b].contains(a), "{b:?} may not block {a:?}"); }
        } else { panic!("no block to declare: {:?}", self.state.awaiting_action); }
        self.act(defender, &Action::DeclareBlockers { assignments: blocks.to_vec() });
    }

    fn zone(&self, id: ObjectId) -> Option<Zone> { self.state.get_object(id).map(|o| o.zone) }
    fn log(&self) -> String {
        self.state.game_log.iter().rev().take(40).rev().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}

// ---------------------------------------------------------------------------
// CR 611.2b: "If the 'for as long as' duration never starts, the effect does
// nothing. Similarly, if that duration ends before the moment the effect
// would first be applied and doesn't begin again during that spell or
// ability's resolution, the effect does nothing. It doesn't start and
// immediately stop again, and it doesn't last forever."
// ---------------------------------------------------------------------------

/// Olivia Voldaren's "Gain control of target Vampire for as long as you
/// control Olivia Voldaren", answered in every way the pool has that the
/// Olivia or the Vampire may be lost to.
#[test]
fn an_olivia_lost_before_her_ability_resolves_takes_nothing_and_later_gives_it_back() {
    let reg = registry();
    every("the ability of either player's Olivia Voldaren, in either player's turn, at a Bloodline Keeper of either player's or at the \
           other Olivia; in response nothing, or the Olivia or the Vampire is dealt three by a Brimstone Volley, or the other Olivia takes \
           the one the ability is of, who is kept over her; then nothing, or the one that took it is dealt three as well, and another turn", |e| {
        let (who, active, owner, at_olivia) = (e.one(&BOTH), e.one(&BOTH), e.one(&BOTH), e.yes());
        let foe = other(who);
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let o = [g.put("Olivia Voldaren", P0), g.put("Olivia Voldaren", P1)];
        let (mine, theirs) = (o[who.0 as usize], o[foe.0 as usize]);
        let keeper = g.put("Bloodline Keeper", owner);
        for p in BOTH { g.library("Forest", p, 5); }
        g.start();
        let volley = |g: &mut Game, p: PlayerId, at: ObjectId| {
            let id = g.hand("Brimstone Volley", p);
            g.give_priority(p);
            g.fund(p, 9);
            g.cast(p, id, &[obj(at)]);
            g.resolve_top();
            assert_eq!(g.zone(at), Some(Zone::Graveyard), "{}", g.log());
        };
        let target = if at_olivia { theirs } else { keeper };
        let home = if at_olivia { foe } else { owner };
        g.give_priority(who);
        g.fund(who, 9);
        g.activate(who, mine, 1, &[obj(target)]);
        let answer = e.one(&["nothing", "the Olivia dies", "the Vampire dies", "the Olivia is taken"]);
        match answer {
            "nothing" => {}
            "the Olivia dies" => volley(&mut g, foe, mine),
            "the Vampire dies" => volley(&mut g, foe, target),
            _ => {
                g.give_priority(foe);
                g.fund(foe, 9);
                g.activate(foe, theirs, 1, &[obj(mine)]);
                // Two Olivias of one player: they keep the one they took.
                g.resolve_top();
                assert_eq!(g.prompt().0, foe);
                g.choose(obj(mine));
            }
        }
        // Kept over the other, the Olivia taken goes home as that one goes:
        // she is back under the player whose ability waits, but that player's
        // control of her had ended before it resolved.
        if answer == "the Olivia is taken" {
            assert_eq!((g.zone(theirs), g.state.get_object(mine).unwrap().controller), (Some(Zone::Graveyard), who), "{}", g.log());
            if at_olivia { return; } // its target is gone
        }
        assert_eq!(g.state.stack.len(), 1);
        g.resolve_top();
        // Two Olivias of one player, as the ability took the other's.
        let there = |g: &Game| [mine, target].map(|id| g.zone(id) == Some(Zone::Battlefield));
        if answer == "nothing" && at_olivia {
            assert_eq!(g.prompt().0, who);
            g.choose(obj(mine));
            assert_eq!(there(&g), [true, false]);
            return;
        }
        let taken = answer == "nothing";
        assert_eq!(there(&g), [answer != "the Olivia dies", answer != "the Vampire dies"], "{}", g.log());
        if answer == "the Vampire dies" { return; }
        assert_eq!(g.state.get_object(target).unwrap().controller, if taken { who } else { home }, "{answer}\n{}", g.log());
        let then = e.yes();
        if then && taken { volley(&mut g, foe, mine); }
        for _ in 0..2 {
            assert_eq!(g.state.get_object(target).unwrap().controller, if taken && !then { who } else { home }, "{answer}\n{}", g.log());
            g.next_main();
        }
    });
}
