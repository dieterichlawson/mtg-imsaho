//! Games a reading of the engine's changes of December 2026 thought it would
//! play wrongly, each played through the engine's own game loop, every
//! action one the engine offers. The first are about CR 400.7, "An object
//! that moves from one zone to another becomes a new object with no memory
//! of, or relation to, its previous existence": which object an ability on
//! the stack means once something has left the battlefield, and come back.
//! The last are about what a copy is, and what it is called (707.2, 707.3).
mod common;

use common::*;
use mtg_engine::actions::{Action, ResolvedChoice, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine::{self, LegalActions};
use mtg_engine::state::{AwaitingAction, ResolutionChoiceKind};
use mtg_engine::types::*;

/// A game played one decision at a time through the engine's loop.
struct Game {
    state: GameState,
    reg: CardRegistry,
}

fn obj(id: ObjectId) -> Target { Target::Object(id) }

impl Game {
    /// In `active`'s precombat main phase, both players with six of each
    /// basic land and ten cards to draw.
    fn new(active: PlayerId) -> Self {
        let mut state = game_at_step(Step::PrecombatMain, active);
        state.observe_every_submit = true;
        let mut g = Self { state, reg: registry() };
        for who in [P0, P1] {
            for land in ["Plains", "Island", "Swamp", "Mountain", "Forest"] {
                for _ in 0..6 { g.put(land, who); }
            }
            stock_library_with(&mut g.state, &g.reg, who, "Forest", 10);
        }
        g
    }

    fn put(&mut self, name: &str, who: PlayerId) -> ObjectId {
        named_permanent(&mut self.state, &self.reg, name, who)
    }
    fn hand(&mut self, name: &str, who: PlayerId) -> ObjectId {
        spell_in_hand(&mut self.state, &self.reg, name, who)
    }
    /// A Grimoire of the Dead whose last ability can be activated: "{T},
    /// Remove three study counters from Grimoire of the Dead and sacrifice
    /// it: Put all creature cards from all graveyards onto the battlefield
    /// under your control", at any time its controller has priority.
    fn ready_grimoire(&mut self, who: PlayerId) -> ObjectId {
        let grimoire = self.put("Grimoire of the Dead", who);
        self.state.add_counters(grimoire, CounterType::Study, 3);
        grimoire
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
    fn holder(&self) -> PlayerId {
        assert!(self.state.awaiting_action.is_none(), "a prompt is open: {:?}\n{}", self.state.awaiting_action, self.log());
        self.state.priority_player.expect("someone has priority")
    }
    fn pass(&mut self) { let p = self.holder(); self.act(p, &Action::PassPriority); }
    fn give_priority(&mut self, who: PlayerId) {
        if self.holder() != who { self.pass(); }
        assert_eq!(self.holder(), who);
    }
    /// Both players pass: the top of the stack resolves, up to its first question.
    fn resolve_top(&mut self) {
        assert!(!self.state.stack.is_empty(), "nothing to resolve\n{}", self.log());
        self.pass();
        if self.state.awaiting_action.is_none() { self.pass(); }
    }

    /// `who` casts `spell` at `targets`, as the engine offers it.
    fn cast(&mut self, who: PlayerId, spell: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        let action = self.legal().actions.iter().find(|a| matches!(a,
            Action::CastSpell { object_id, targets: t, .. } if *object_id == spell && t.as_slice() == targets))
            .unwrap_or_else(|| panic!("{} at {targets:?} is not offered", self.state.obj_name(spell))).clone();
        self.act(who, &action);
    }
    /// `who` activates ability `index` of `source`, as the engine offers it.
    fn activate(&mut self, who: PlayerId, source: ObjectId, index: usize) {
        self.give_priority(who);
        let action = self.legal().actions.iter().find(|a| matches!(a,
            Action::ActivateAbility { object_id, ability_index, .. } if *object_id == source && *ability_index == index))
            .unwrap_or_else(|| panic!("ability {index} of {} is not offered", self.state.obj_name(source))).clone();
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
    /// The open question is which object, `target` among them, and it is chosen.
    fn choose(&mut self, target: ObjectId) {
        match self.prompt().1 {
            ResolutionChoiceKind::ChooseTarget { options, .. } =>
                assert!(options.contains(&obj(target)), "{target:?} not among {options:?}"),
            other => panic!("expected an object to choose, got {other:?}"),
        }
        self.answer(ResolvedChoice::ChosenTarget(Some(obj(target))));
    }

    fn zone(&self, id: ObjectId) -> Option<Zone> { self.state.get_object(id).map(|o| o.zone) }
    fn tapped(&self, id: ObjectId) -> bool { self.state.get_object(id).is_some_and(|o| o.tapped) }
    fn creatures(&self, who: PlayerId) -> Vec<ObjectId> {
        self.state.objects_in_id_order().iter()
            .filter(|o| o.zone == Zone::Battlefield && o.controller == who && self.state.is_creature(o.id, &self.reg))
            .map(|o| o.id).collect()
    }
    fn log(&self) -> String {
        self.state.game_log.iter().rev().take(40).rev().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}

/// Stitcher's Apprentice: "{1}{U}, {T}: Create a 2/2 blue Homunculus creature
/// token, then sacrifice a creature." Killed with the ability on the stack
/// and brought back by Grimoire of the Dead, the Apprentice is another
/// object than the one whose ability it is (CR 400.7), and "a creature" of
/// its controller's all the same: chosen, it is sacrificed. So is the other
/// creature there, the Homunculus.
#[test]
fn a_source_that_came_back_may_be_the_creature_its_ability_sacrifices() {
    for the_apprentice in [true, false] {
        let mut g = Game::new(P0);
        let apprentice = g.put("Stitcher's Apprentice", P0);
        let grimoire = g.ready_grimoire(P0);
        let victim = g.hand("Victim of Night", P1);
        g.start();

        g.activate(P0, apprentice, 0);
        g.cast(P1, victim, &[obj(apprentice)]);
        g.resolve_top();
        assert_eq!((g.zone(apprentice), g.state.stack.len()), (Some(Zone::Graveyard), 1), "{}", g.log());
        g.activate(P0, grimoire, 1);
        g.resolve_top();
        assert_eq!((g.zone(apprentice), g.state.stack.len()), (Some(Zone::Battlefield), 1), "{}", g.log());

        g.resolve_top();
        let homunculus = *g.creatures(P0).iter().find(|&&id| id != apprentice).expect("a Homunculus was created");
        let (going, staying) = if the_apprentice { (apprentice, homunculus) } else { (homunculus, apprentice) };
        g.choose(going);
        assert_eq!(g.creatures(P0), [staying], "one creature was sacrificed, the one chosen\n{}", g.log());
        assert_eq!(g.zone(apprentice), Some(if the_apprentice { Zone::Graveyard } else { Zone::Battlefield }));
    }
}

/// Claustrophobia: "When this Aura enters, tap enchanted creature." With
/// that on the stack the enchanted creature is sacrificed, and the Aura goes
/// to the graveyard (CR 704.5m). Which creature was enchanted is what was
/// last known of the Aura (608.2h), and one brought back is another (400.7),
/// never enchanted: it stays untapped. The control: the Aura alone gone,
/// the creature that was enchanted is the one there, and is tapped.
#[test]
fn an_auras_enters_trigger_does_not_tap_the_creature_that_came_back() {
    for comes_back in [true, false] {
        let mut g = Game::new(P1);
        let cathar = g.put("Selfless Cathar", P0);
        let grimoire = g.ready_grimoire(P0);
        let aura = g.hand("Claustrophobia", P1);
        let naturalize = g.hand("Naturalize", P0);
        g.start();

        g.cast(P1, aura, &[obj(cathar)]);
        g.resolve_top();
        assert_eq!((g.zone(aura), g.state.stack.len(), g.tapped(cathar)), (Some(Zone::Battlefield), 1, false),
            "the trigger is on the stack\n{}", g.log());
        if comes_back {
            g.activate(P0, cathar, 0);
            assert_eq!((g.zone(cathar), g.zone(aura)), (Some(Zone::Graveyard), Some(Zone::Graveyard)), "{}", g.log());
            g.activate(P0, grimoire, 1);
            g.resolve_top();
        } else {
            g.cast(P0, naturalize, &[obj(aura)]);
            g.resolve_top();
            assert_eq!(g.zone(aura), Some(Zone::Graveyard), "{}", g.log());
        }
        assert_eq!((g.zone(cathar), g.tapped(cathar)), (Some(Zone::Battlefield), false), "{}", g.log());
        while !g.state.stack.is_empty() { g.resolve_top(); }
        assert_eq!(g.tapped(cathar), !comes_back, "comes back: {comes_back}\n{}", g.log());
    }
}

/// Claustrophobia destroyed first, and only then the creature: the Aura
/// left while its creature was there, and what was enchanted is still the
/// creature that has since died, not the one that has come back.
#[test]
fn nor_does_it_when_the_aura_had_left_before_the_creature_did() {
    let mut g = Game::new(P1);
    let cathar = g.put("Selfless Cathar", P0);
    let grimoire = g.ready_grimoire(P0);
    let aura = g.hand("Claustrophobia", P1);
    let naturalize = g.hand("Naturalize", P0);
    g.start();

    g.cast(P1, aura, &[obj(cathar)]);
    g.resolve_top();
    g.cast(P0, naturalize, &[obj(aura)]);
    g.resolve_top();
    assert_eq!((g.zone(aura), g.zone(cathar)), (Some(Zone::Graveyard), Some(Zone::Battlefield)), "{}", g.log());
    g.activate(P0, cathar, 0);
    g.activate(P0, grimoire, 1);
    g.resolve_top();
    assert_eq!((g.zone(cathar), g.tapped(cathar)), (Some(Zone::Battlefield), false), "{}", g.log());
    while !g.state.stack.is_empty() { g.resolve_top(); }
    assert!(!g.tapped(cathar), "the Cathar that came back was never enchanted\n{}", g.log());
}

/// Fiend Hunter: "When this creature enters, you may exile another target
/// creature. When this creature leaves the battlefield, return the exiled
/// card to the battlefield under its owner's control." Under three Curses of
/// Death's Hold it dies before anyone has priority, and both abilities go on
/// the stack together, in the order its controller chooses (CR 603.3b).
///
/// The first ability resolving first, the card it exiled is in exile "as a
/// result of an instruction to exile [it] in the first ability" (607.2a)
/// when the second resolves, which returns it. The other way round is the
/// card's ruling: "its second ability will trigger and do nothing. Then its
/// first ability will resolve and exile the target creature indefinitely."
/// And one the controller chooses not to exile stays where it is.
#[test]
fn a_fiend_hunter_dead_as_it_entered_returns_what_it_exiled_if_that_came_first() {
    for (leaves_resolves_last, exiles) in [(true, true), (false, true), (true, false)] {
        let mut g = Game::new(P0);
        for _ in 0..3 { attach_curse_to_player(&mut g.state, &g.reg, "Curse of Death's Hold", P1, P0); }
        let bears = g.put("Grizzly Bears", P1);
        let hunter = g.hand("Fiend Hunter", P0);
        g.start();
        let was = g.state.get_object(bears).unwrap().zone_change_count;

        g.cast(P0, hunter, &[]);
        g.resolve_top();
        assert_eq!(g.zone(hunter), Some(Zone::Graveyard), "dead before anyone had priority\n{}", g.log());
        // The one chosen first goes on the stack first, and resolves last.
        let ResolutionChoiceKind::ChooseTriggerOrder { options, .. } = g.prompt().1 else { panic!("{:?}", g.prompt()) };
        let leaves = options.iter().position(|o| o.contains("return exiled card")).unwrap_or_else(|| panic!("{options:?}"));
        let first = if leaves_resolves_last { leaves } else { 1 - leaves };
        g.answer(ResolvedChoice::ChosenIndex(first, options[first].clone()));
        while g.state.awaiting_action.is_some() { g.choose(bears); }
        assert_eq!(g.state.stack.len(), 2, "{}", g.log());

        while !g.state.stack.is_empty() || g.state.awaiting_action.is_some() {
            if g.state.awaiting_action.is_none() { g.pass(); continue; }
            if exiles {
                g.choose(bears);
                assert_eq!(g.zone(bears), Some(Zone::Exile), "{}", g.log());
            } else {
                g.answer(ResolvedChoice::ChosenTarget(None));
            }
        }
        let (zone, moves) = match (exiles, leaves_resolves_last) {
            (false, _) => (Zone::Battlefield, 0),
            (true, true) => (Zone::Battlefield, 2),
            (true, false) => (Zone::Exile, 1),
        };
        let now = g.state.get_object(bears).unwrap();
        assert_eq!((now.zone, now.zone_change_count - was, now.controller), (zone, moves, P1),
            "leaves resolves last: {leaves_resolves_last}, exiles: {exiles}\n{}", g.log());
    }
}

/// "Objects that copy the object will use the new copiable values" (CR
/// 707.3): a copy of a copy of a Zombie Token is a 2/2 black Zombie, and an
/// effect that has since made that copy a Vampire is not copied (707.2).
///
/// The first copy is an Evil Twin, as the card and as the token Back from
/// the Brink makes of it: "you may have this creature enter as a copy of any
/// creature on the battlefield, except it has '{U}{B}, {T}: Destroy target
/// creature with the same name as this creature.'" The second is Cackling
/// Counterpart's: "Create a token that's a copy of target creature you
/// control." Between them Olivia Voldaren: "deals 1 damage to another target
/// creature. That creature becomes a Vampire in addition to its other types."
#[test]
fn a_copy_of_a_copy_of_a_token_is_the_token_that_was_copied() {
    for (twin_is_a_token, olivia) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut g = Game::new(P0);
        let moan = g.hand("Moan of the Unhallowed", P0);
        let counterpart = g.hand("Cackling Counterpart", P0);
        let olivias = olivia.then(|| g.put("Olivia Voldaren", P0));
        let (brink, twin) = if twin_is_a_token {
            (Some(g.put("Back from the Brink", P0)), named_card_in_graveyard(&mut g.state, &g.reg, "Evil Twin", P0))
        } else {
            (None, g.hand("Evil Twin", P0))
        };
        g.start();

        g.cast(P0, moan, &[]);
        g.resolve_top();
        let zombies: Vec<ObjectId> = g.creatures(P0).into_iter().filter(|&id| Some(id) != olivias).collect();
        assert_eq!(zombies.len(), 2, "{}", g.log());
        match brink {
            // One ability for each creature card in the graveyard: the Twin.
            Some(brink) => {
                let action = g.legal().actions.into_iter().find(|a| matches!(a,
                    Action::ActivateAbility { object_id, .. } if *object_id == brink)).expect("the Brink at the Twin");
                g.act(P0, &action);
            }
            None => g.cast(P0, twin, &[]),
        }
        g.resolve_top();
        g.choose(zombies[0]);
        let new = |g: &Game, known: &[ObjectId]| -> ObjectId {
            let found: Vec<ObjectId> = g.creatures(P0).into_iter().filter(|id| !known.contains(id) && Some(*id) != olivias).collect();
            assert_eq!(found.len(), 1, "{}", g.log());
            found[0]
        };
        let first = new(&g, &zombies);
        assert_eq!(g.state.get_object(first).unwrap().is_token, twin_is_a_token);
        if let Some(olivia) = olivias {
            let action = g.legal().actions.into_iter().find(|a| matches!(a,
                Action::ActivateAbility { object_id, targets, .. } if *object_id == olivia && targets.as_slice() == [obj(first)]))
                .expect("Olivia's first ability at the copy");
            g.act(P0, &action);
            g.resolve_top();
        }
        g.cast(P0, counterpart, &[obj(first)]);
        g.resolve_top();
        let second = new(&g, &[zombies[0], zombies[1], first]);

        let is = |id: ObjectId| {
            let s = &g.state;
            let mut subtypes = s.subtypes_of(id, &g.reg);
            subtypes.sort();
            (s.name_of(id, &g.reg), s.effective_power(id, &g.reg), s.effective_toughness(id, &g.reg),
                s.colors_of(id, &g.reg), s.card_types_of(id, &g.reg), subtypes)
        };
        let zombie = |subtypes: &[&str]| ("Zombie Token".to_string(), Some(2), Some(2), vec![Color::Black],
            vec![CardType::Creature], subtypes.iter().map(ToString::to_string).collect::<Vec<_>>());
        let case = format!("the Twin a token: {twin_is_a_token}, Olivia: {olivia}\n{}", g.log());
        assert_eq!(is(zombies[0]), zombie(&["Zombie"]), "{case}");
        assert_eq!(is(first), zombie(if olivia { &["Vampire", "Zombie"] } else { &["Zombie"] }), "{case}");
        assert_eq!(is(second), zombie(&["Zombie"]), "{case}");
        let gives = g.reg.get_id_by_name("Evil Twin");
        assert!(gives.is_some() && [first, second].iter().all(|&id| g.state.get_object(id).unwrap().copied_ability == gives),
            "\"except it has\" is copied with the rest (707.9a)");
    }
}

/// The ability "except it has" gives the copy is the copy's (CR 707.9a), and
/// the log calls what destroyed the creature what it is called: Grizzly
/// Bears, not the card it is printed as.
#[test]
fn a_copy_that_destroys_a_creature_does_it_by_its_own_name() {
    let mut g = Game::new(P0);
    let bears = g.put("Grizzly Bears", P1);
    let twin = enters_as_copy_of(&mut g.state, &g.reg, "Evil Twin", P0, Some(bears));
    g.state.get_object_mut(twin).unwrap().summoning_sick = false;
    g.start();
    let action = g.legal().actions.into_iter().find(|a| matches!(a,
        Action::ActivateAbility { object_id, targets, .. } if *object_id == twin && targets.as_slice() == [obj(bears)]))
        .expect("the Twin's ability at the Bears");
    let before = g.state.game_log.len();
    g.act(P0, &action);
    g.resolve_top();
    assert_eq!(g.zone(bears), Some(Zone::Graveyard), "{}", g.log());
    let lines: Vec<&str> = g.state.game_log[before..].iter().map(|e| e.message.as_str()).collect();
    assert!(lines.iter().any(|l| l.starts_with("Grizzly Bears destroyed Grizzly Bears")), "{lines:#?}");
    assert!(!lines.iter().any(|l| l.contains("Evil Twin")), "{lines:#?}");
}
