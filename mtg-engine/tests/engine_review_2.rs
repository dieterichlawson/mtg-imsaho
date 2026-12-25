//! Games of what a second reading of the engine found: each played through
//! the engine's own loop, every action one the engine offers, and each
//! asserting what the rules in force (effective November 6, 2026) want of it.
mod common;
#[path = "common/every.rs"]
mod every;

use common::*;
use every::every;
use mtg_engine::actions::{Action, CombatPrompt, ResolvedChoice, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine::{self, LegalActions};
use mtg_engine::ids::{ObjectId, PlayerId};
use mtg_engine::state::{AwaitingAction, GameState, ResolutionChoiceKind};
use mtg_engine::types::{Step, Zone};

/// A game played one decision at a time through the engine's loop.
struct Game {
    state: GameState,
    reg: CardRegistry,
}

impl Game {
    /// `active`'s precombat main phase, each player with eight of each basic
    /// land and a library of Forests.
    fn new(active: PlayerId) -> Self {
        let mut g = Self { state: game_at_step(Step::PrecombatMain, active), reg: registry() };
        g.state.observe_every_submit = true;
        for who in [P0, P1] {
            for land in ["Plains", "Island", "Swamp", "Mountain", "Forest"] {
                for _ in 0..8 {
                    g.put(land, who);
                }
            }
            stock_library_with(&mut g.state, &g.reg, who, "Forest", 20);
        }
        g
    }
    fn put(&mut self, name: &str, who: PlayerId) -> ObjectId {
        named_permanent(&mut self.state, &self.reg, name, who)
    }
    /// An Equipment of `who`'s on `on`.
    fn equip(&mut self, name: &str, who: PlayerId, on: ObjectId) -> ObjectId {
        let id = self.put(name, who);
        self.state.attach(id, on);
        id
    }
    fn hand(&mut self, name: &str, who: PlayerId) -> ObjectId {
        spell_in_hand(&mut self.state, &self.reg, name, who)
    }
    /// The board is as the game finds it: nothing that placing it did is an
    /// event of the game.
    fn start(&mut self) {
        self.state.forget_events();
        self.state.pending_triggers.clear();
        engine::resume_game_loop(&mut self.state, &self.reg, |_, _, _| Action::AbandonGame);
    }
    /// `who` takes `action`, which must be offered to them now, and the loop
    /// runs to the next decision.
    fn act(&mut self, who: PlayerId, action: &Action) {
        let mut played = false;
        engine::resume_game_loop(&mut self.state, &self.reg, |s, p, legal| {
            if played {
                return Action::AbandonGame;
            }
            assert_eq!(p, who, "p{} is asked for {action:?}, awaiting {:?}", p.0, s.awaiting_action);
            assert!(legal.permits(action), "not offered to p{}: {action:?}; offered {:?}", p.0, legal.actions);
            played = true;
            action.clone()
        });
        assert!(played, "nobody was asked");
    }
    fn legal(&self) -> LegalActions {
        engine::legal_actions(&self.state, &self.reg)
    }
    fn holder(&self) -> PlayerId {
        assert!(self.state.awaiting_action.is_none(), "{:?} is open\n{}", self.state.awaiting_action, self.log());
        self.state.priority_player.expect("someone has priority")
    }
    fn pass(&mut self) {
        let who = self.holder();
        self.act(who, &Action::PassPriority);
    }
    /// Both players pass, and the top of the stack resolves.
    fn resolve_top(&mut self) {
        let height = self.state.stack.len();
        assert!(height > 0, "nothing to resolve\n{}", self.log());
        self.pass();
        self.pass();
    }
    fn cast(&mut self, who: PlayerId, spell: ObjectId, at: ObjectId) {
        if self.holder() != who {
            self.pass();
        }
        let cast = self.legal().actions.into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
                if *object_id == spell && targets.as_slice() == [Target::Object(at)]))
            .unwrap_or_else(|| panic!("the spell is not offered: {:?}", self.legal().actions));
        self.act(who, &cast);
    }
    fn activate(&mut self, who: PlayerId, source: ObjectId, at: &[Target]) {
        if self.holder() != who {
            self.pass();
        }
        let activate = self.legal().actions.into_iter()
            .find(|a| matches!(a, Action::ActivateAbility { object_id, targets, .. }
                if *object_id == source && targets.as_slice() == at))
            .unwrap_or_else(|| panic!("the ability is not offered: {:?}", self.legal().actions));
        self.act(who, &activate);
    }
    /// On to `step`, nobody doing anything on the way.
    fn advance_to(&mut self, step: Step) {
        while self.state.step != step {
            match self.state.awaiting_action {
                None => self.pass(),
                Some(AwaitingAction::DeclareAttackers) => self.attack(&[]),
                Some(AwaitingAction::DeclareBlockers { .. }) => self.block_nothing(),
                ref other => panic!("on the way to {step:?}: {other:?}"),
            }
        }
    }
    fn attack(&mut self, attackers: &[ObjectId]) {
        self.advance_to(Step::DeclareAttackers);
        let active = self.state.active_player;
        assert!(matches!(self.legal().combat_prompt, Some(CombatPrompt::ChooseAttackers { .. })));
        self.act(active, &Action::DeclareAttackers {
            attackers: attackers.iter().map(|&a| (a, self.state.opponent(active))).collect(),
            planeswalker_attacks: vec![],
        });
    }
    fn block_nothing(&mut self) {
        self.advance_to(Step::DeclareBlockers);
        let defender = self.state.opponent(self.state.active_player);
        self.act(defender, &Action::DeclareBlockers { assignments: vec![] });
    }
    fn zone(&self, id: ObjectId) -> Zone {
        self.state.get_object(id).expect("a card").zone
    }
    fn tapped(&self, id: ObjectId) -> bool {
        self.state.get_object(id).expect("a card").tapped
    }
    fn controller(&self, id: ObjectId) -> PlayerId {
        self.state.get_object(id).expect("a card").controller
    }
    fn life(&self, who: PlayerId) -> i32 {
        self.state.get_player(who).life
    }
    fn log(&self) -> String {
        self.state.game_log.iter().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}

// ---------------------------------------------------------------------------
// CR 510.2: "Second, all combat damage that's been assigned is dealt
// simultaneously." 616.1, 101.4: the choices about it are made first, "Then
// the actions happen simultaneously." 614.6: "If an event is replaced, it
// never happens. A modified event occurs instead".
// ---------------------------------------------------------------------------

/// Undead Alchemist has two Walking Corpses mill what they would deal, one
/// or both of them with an Inquisitor's Flail, beside a Grizzly Bears that
/// deals its damage. The damaged player is asked, for each Corpse with a
/// Flail, whether it doubles first; and until the last answer is in,
/// nothing of that damage has happened: no card has been milled, which
/// would tell them what the next two are, and no life is lost. The mill of
/// a Corpse settled without a question, or by the answer before, used to be
/// carried out at once.
#[test]
fn nothing_is_milled_until_every_choice_about_the_combat_damage_is_made() {
    let games = every("either player attacking, the Flails on the first Corpse, the second or both, and each answer", |e| {
        let (us, on) = (e.one(&[P0, P1]), e.one(&[&[0][..], &[1], &[0, 1]]));
        let mut g = Game::new(us);
        let them = g.state.opponent(us);
        g.put("Undead Alchemist", us);
        let corpses = [g.put("Walking Corpse", us), g.put("Walking Corpse", us)];
        let bears = g.put("Grizzly Bears", us);
        for &k in on {
            g.equip("Inquisitor's Flail", us, corpses[k]);
        }
        g.start();
        let before = g.state.get_player(them).library_order.clone();
        g.attack(&[corpses[0], corpses[1], bears]);
        g.block_nothing();
        g.pass();
        g.pass();

        let mut milled = [2, 2];
        for &k in on {
            let Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseDamageEffect { source, options, .. }, .. })
                = g.state.awaiting_action.clone() else { panic!("{:?}\n{}", g.state.awaiting_action, g.log()) };
            assert_eq!((player, source), (them, corpses[k]));
            assert_eq!(g.state.get_player(them).library_order, before, "nothing is milled yet\n{}", g.log());
            assert!(g.state.get_player(them).graveyard_order.is_empty() && !g.log().contains("milled"), "{}", g.log());
            assert_eq!(g.life(them), 20);
            let first = e.one(&["Undead Alchemist", "Inquisitor's Flail"]);
            if first == "Inquisitor's Flail" {
                milled[k] = 4;
            }
            let at = options.iter().position(|o| o.starts_with(first)).unwrap_or_else(|| panic!("{options:?}"));
            g.act(them, &Action::ResolveChoice { choice: ResolvedChoice::ChosenIndex(at, options[at].clone()) });
        }

        assert!(g.state.awaiting_action.is_none(), "{:?}", g.state.awaiting_action);
        let gone: usize = milled.iter().sum();
        assert_eq!(g.state.get_player(them).library_order, before[gone..]);
        assert_eq!(g.state.get_player(them).graveyard_order, before[..gone], "{}", g.log());
        assert_eq!(g.life(them), 18, "the Bears' damage and no other");
        for n in milled {
            assert!(g.log().contains(&format!("Undead Alchemist: p{} milled {n} cards: ", them.0)), "{}", g.log());
        }
        assert!(g.state.pending_damage.is_empty());
    });
    assert_eq!(games, 16);
}

// ---------------------------------------------------------------------------
// CR 400.7: "An object that moves from one zone to another becomes a new
// object with no memory of, or relation to, its previous existence."
// 704.5m, 704.5n: an Aura attached to nothing goes to its owner's graveyard,
// an Equipment stays, unattached.
// ---------------------------------------------------------------------------

/// Mirror-Mad Phantasm leaves and comes back while its own ability
/// resolves, before anything looks at what was attached to it. What comes
/// back is another object, which nothing is attached to: Claustrophobia
/// goes to the graveyard, a Silver-Inlaid Dagger stays, on nothing, and the
/// Phantasm is untapped, also once Claustrophobia's own ability resolves.
/// It used to come back wearing both.
#[test]
fn what_was_attached_to_a_phantasm_is_not_attached_to_the_one_that_comes_back() {
    let games = every("either player's Phantasm, either player's Dagger, and the Phantasm's ability with Claustrophobia's own on the stack or after it", |e| {
        let us = e.one(&[P0, P1]);
        let (bearer, in_response) = (e.one(&[P0, P1]), e.yes());
        let mut g = Game::new(P0);
        let them = g.state.opponent(us);
        let phantasm = g.put("Mirror-Mad Phantasm", us);
        let dagger = g.equip("Silver-Inlaid Dagger", bearer, phantasm);
        let aura = g.hand("Claustrophobia", them);
        // Claustrophobia is cast in its controller's main phase.
        g.state.active_player = them;
        g.state.priority_player = Some(them);
        g.start();
        g.cast(them, aura, phantasm);
        g.resolve_top();
        assert_eq!(g.state.get_object(aura).unwrap().attached_to, Some(phantasm), "{}", g.log());
        assert_eq!(g.state.stack.len(), 1, "Claustrophobia's own ability");
        if !in_response {
            g.resolve_top();
            assert!(g.tapped(phantasm), "{}", g.log());
        }
        g.activate(us, phantasm, &[]);
        g.resolve_top();

        assert_eq!(g.zone(phantasm), Zone::Battlefield, "{}", g.log());
        assert_eq!(g.zone(aura), Zone::Graveyard, "attached to nothing\n{}", g.log());
        assert_eq!(g.zone(dagger), Zone::Battlefield);
        assert_eq!(g.state.get_object(dagger).unwrap().attached_to, None, "{}", g.log());
        assert_eq!(g.state.effective_power(phantasm, &g.reg), Some(5));
        while !g.state.stack.is_empty() {
            g.resolve_top();
        }
        assert!(!g.tapped(phantasm), "a new creature, which nothing enchanted\n{}", g.log());
    });
    assert_eq!(games, 8);
}

// ---------------------------------------------------------------------------
// CR 514.3: "Normally, no player receives priority during the cleanup step".
// 704.3: "This process also occurs during the cleanup step (see rule 514),
// except that if no state-based actions are performed as the result of the
// step's first check and no triggered abilities are waiting to be put on
// the stack, then no player gets priority and the step ends."
// ---------------------------------------------------------------------------

/// A "for as long as" duration that ends in the cleanup step is no
/// state-based action. Traitorous Blood's hold on Olivia Voldaren ends
/// there, and with it what she took "for as long as you control Olivia
/// Voldaren". Both go back to their owner, nobody has priority, and there
/// is one cleanup step. The return of the Vampire was counted among the
/// state-based actions, and both players were given priority and another
/// cleanup step.
#[test]
fn a_duration_that_ends_in_the_cleanup_step_gives_nobody_priority() {
    let games = every("either player's turn, and Olivia taking a Vampire or a creature she has made one", |e| {
        let (us, made) = (e.one(&[P0, P1]), e.yes());
        let mut g = Game::new(us);
        let them = g.state.opponent(us);
        let olivia = g.put("Olivia Voldaren", them);
        let vampire = g.put(if made { "Grizzly Bears" } else { "Stromkirk Patrol" }, them);
        let blood = g.hand("Traitorous Blood", us);
        g.start();
        g.cast(us, blood, olivia);
        g.resolve_top();
        // Her first ability makes a Vampire, her second takes one.
        for index in if made { 0..=1 } else { 1..=1 } {
            let ability = g.legal().actions.into_iter()
                .find(|a| matches!(a, Action::ActivateAbility { object_id, ability_index, targets, .. }
                    if *object_id == olivia && *ability_index == index && targets.as_slice() == [Target::Object(vampire)]))
                .unwrap_or_else(|| panic!("ability {index} is not offered: {:?}", g.legal().actions));
            g.act(us, &ability);
            g.resolve_top();
        }
        assert_eq!((g.controller(olivia), g.controller(vampire)), (us, us), "{}", g.log());
        let turn = g.state.turn_number;
        while g.state.turn_number == turn {
            match g.state.awaiting_action {
                None => {
                    assert_ne!(g.state.step, Step::Cleanup, "p{} has priority in the cleanup step\n{}", g.holder().0, g.log());
                    g.pass();
                }
                Some(AwaitingAction::DeclareAttackers) => g.attack(&[]),
                Some(AwaitingAction::DeclareBlockers { .. }) => g.block_nothing(),
                ref other => panic!("{other:?}"),
            }
        }
        assert_eq!((g.controller(olivia), g.controller(vampire)), (them, them), "{}", g.log());
        assert_eq!(g.state.active_player, them);
        assert_eq!(g.log().matches("Step: Cleanup").count(), 1, "{}", g.log());
    });
    assert_eq!(games, 4);
}
