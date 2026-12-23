//! Rules that a reading of the whole Comprehensive Rules in force
//! (effective November 6, 2026) found the engine not to follow, each played
//! through the engine's own game loop: every action goes in through
//! `resume_game_loop`, which checks that it is one the engine offers and
//! performs state-based actions and trigger collection before the next
//! player is asked. Each test asserts what the rule wants, and failed until
//! the engine did it.

mod common;
use common::*;
use mtg_engine::actions::{Action, CombatPrompt, ResolvedChoice, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine::{self, LegalActions};
use mtg_engine::state::{AwaitingAction, ResolutionChoiceKind, StackEntry};
use mtg_engine::types::*;

/// A game played one decision at a time through the engine's loop.
struct Game {
    state: GameState,
    reg: CardRegistry,
}

impl Game {
    fn new(step: Step, active: PlayerId) -> Self {
        let mut state = game_at_step(step, active);
        state.observe_every_submit = true;
        Self { state, reg: registry() }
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
        self.settle();
    }

    /// Run the loop up to the next decision and stop there.
    fn settle(&mut self) {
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
        assert!(self.state.awaiting_action.is_none(), "a prompt is open: {:?}", self.state.awaiting_action);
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

    /// Cast `spell` at `targets`, as the engine offers it.
    fn cast(&mut self, who: PlayerId, spell: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        let legal = self.legal();
        let action = legal.actions.iter().find(|a| matches!(a,
            Action::CastSpell { object_id, targets: t, .. } if *object_id == spell && t.as_slice() == targets))
            .unwrap_or_else(|| panic!("{} at {targets:?} is not offered; offered {:?}",
                self.state.obj_name(spell), legal.actions)).clone();
        self.act(who, &action);
    }

    fn activation(&self, source: ObjectId, targets: &[Target]) -> Option<Action> {
        self.legal().actions.iter().find(|a| match a {
            Action::ActivateAbility { object_id, targets: t, .. }
            | Action::ActivateLoyaltyAbility { object_id, targets: t, .. } =>
                *object_id == source && t.as_slice() == targets,
            _ => false,
        }).cloned()
    }
    fn activate(&mut self, who: PlayerId, source: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        let action = self.activation(source, targets).unwrap_or_else(|| panic!(
            "no ability of {} at {targets:?}; offered {:?}", self.state.obj_name(source), self.legal().actions));
        self.act(who, &action);
    }

    /// Grimoire of the Dead's second ability: every creature card in a graveyard returns.
    fn raise_the_dead(&mut self, who: PlayerId, grimoire: ObjectId) {
        self.give_priority(who);
        let action = self.legal().actions.iter().find(|a| matches!(a,
            Action::ActivateAbility { object_id, ability_index: 1, .. } if *object_id == grimoire))
            .expect("three study counters").clone();
        self.act(who, &action);
        self.resolve_top();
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
        match self.prompt().1 {
            ResolutionChoiceKind::ChooseTarget { options, .. } =>
                assert!(options.contains(&Target::Object(target)), "{target:?} not among {options:?}"),
            other => panic!("expected a target to choose, got {other:?}"),
        }
        self.answer(ResolvedChoice::ChosenTarget(Some(Target::Object(target))));
    }

    /// Choose `target` if the engine asks (it does not when it is the only one).
    fn choose_if_asked(&mut self, target: ObjectId) {
        if matches!(self.state.awaiting_action, Some(AwaitingAction::ResolutionChoice { .. })) { self.choose(target); }
    }

    /// Pass (declaring no attack and no block) until `step` has begun and
    /// `who` is asked something there.
    fn advance_to(&mut self, step: Step) {
        for _ in 0..200 {
            if self.state.step == step { return; }
            match &self.state.awaiting_action {
                Some(AwaitingAction::DeclareAttackers) => self.attack(&[]),
                Some(AwaitingAction::DeclareBlockers { .. }) => self.block(&[]),
                None => self.pass(),
                other => panic!("on the way to {step:?}: {other:?}"),
            }
        }
        panic!("never reached {step:?}");
    }
    /// On to the main phase of the next turn.
    fn next_main(&mut self) {
        let turn = self.state.turn_number;
        while self.state.turn_number == turn {
            match &self.state.awaiting_action {
                Some(AwaitingAction::DeclareAttackers) => self.attack(&[]),
                Some(AwaitingAction::DeclareBlockers { .. }) => self.block(&[]),
                None => self.pass(),
                other => panic!("on the way to the next turn: {other:?}"),
            }
        }
        self.advance_to(Step::PrecombatMain);
    }
    fn attack(&mut self, attackers: &[ObjectId]) {
        self.advance_to(Step::DeclareAttackers);
        let active = self.state.active_player;
        let defender = self.state.opponent(active);
        if let Some(CombatPrompt::ChooseAttackers { eligible, .. }) = self.legal().combat_prompt {
            for a in attackers { assert!(eligible.contains(a), "{a:?} may not attack"); }
        } else { panic!("no attack to declare: {:?}", self.state.awaiting_action); }
        self.act(active, &Action::DeclareAttackers {
            attackers: attackers.iter().map(|&a| (a, defender)).collect(), planeswalker_attacks: vec![] });
    }
    fn block(&mut self, blocks: &[(ObjectId, ObjectId)]) {
        self.advance_to(Step::DeclareBlockers);
        let defender = self.state.opponent(self.state.active_player);
        if let Some(CombatPrompt::ChooseBlockers { legal_blocks, .. }) = self.legal().combat_prompt {
            for (b, a) in blocks { assert!(legal_blocks[b].contains(a), "{b:?} may not block {a:?}"); }
        } else { panic!("no block to declare: {:?}", self.state.awaiting_action); }
        self.act(defender, &Action::DeclareBlockers { assignments: blocks.to_vec() });
    }

    fn zone(&self, id: ObjectId) -> Option<Zone> { self.state.get_object(id).map(|o| o.zone) }
    fn pt(&self, id: ObjectId) -> (i32, i32) {
        (self.state.effective_power(id, &self.reg).unwrap(), self.state.effective_toughness(id, &self.reg).unwrap())
    }
    fn hand_size(&self, who: PlayerId) -> usize { self.state.objects_in_zone(Zone::Hand, who).len() }
    fn named(&self, name: &str, who: PlayerId) -> Vec<ObjectId> {
        self.state.objects_in_id_order().iter()
            .filter(|o| o.zone == Zone::Battlefield && o.controller == who && self.state.name_of(o.id, &self.reg) == name)
            .map(|o| o.id).collect()
    }
    /// The sources of the triggered abilities on the stack, bottom first.
    fn triggers(&self) -> Vec<(ObjectId, String)> {
        self.state.stack.iter().filter_map(|e| match e {
            StackEntry::Trigger(t) => Some((t.source.id, t.source.description.clone())),
            _ => None,
        }).collect()
    }
    fn log(&self) -> String {
        self.state.game_log.iter().rev().take(40).rev().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}

fn obj(id: ObjectId) -> Target { Target::Object(id) }

// ---------------------------------------------------------------------------
// CR 603.6a: "Each time an event puts one or more permanents onto the
// battlefield, all permanents on the battlefield (including the newcomers)
// are checked for any enters-the-battlefield triggers that match the event."
// ---------------------------------------------------------------------------

/// Midnight Haunting with Mentor of the Meek out, with or without Curse of
/// Death's Hold on p0. How many Mentor triggers went on the stack, and how
/// many cards p0 drew by paying for each.
fn mentor_sees_two_spirits(cursed: bool) -> (usize, usize) {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let mentor = g.put("Mentor of the Meek", P0);
    g.lands("Plains", P0, 5);
    if cursed { attach_curse_to_player(&mut g.state, &g.reg, "Curse of Death's Hold", P1, P0); }
    let haunting = g.hand("Midnight Haunting", P0);
    g.library("Forest", P0, 5);
    g.start();
    assert_eq!(g.zone(mentor), Some(Zone::Battlefield));
    g.cast(P0, haunting, &[]);
    g.resolve_top();
    println!("cursed={cursed}: triggers {:?}\n{}", g.triggers(), g.log());
    let raised = g.triggers().iter().filter(|(id, _)| *id == mentor).count();
    let before = g.hand_size(P0);
    while !g.state.stack.is_empty() {
        g.resolve_top();
        g.answer(ResolvedChoice::YesNoDecision(true));
    }
    (raised, g.hand_size(P0) - before)
}

#[test]
fn control_mentor_triggers_for_each_spirit() {
    assert_eq!(mentor_sees_two_spirits(false), (2, 2));
}

#[test]
fn mentor_triggers_for_spirits_that_die_as_they_enter() {
    assert_eq!(mentor_sees_two_spirits(true), (2, 2),
        "each Spirit entered with power 2 or less, whatever became of it (CR 603.6a, 111.7)");
}

/// p1, under p0's Curse of Death's Hold, has Evil Twin enter as Snapcaster
/// Mage: a 1/0 that dies at once. Its "when this creature enters" triggered.
fn twin_of_snapcaster_triggers(cursed: bool) -> usize {
    let mut g = Game::new(Step::PrecombatMain, P1);
    let mage = g.put("Snapcaster Mage", P0);
    if cursed { attach_curse_to_player(&mut g.state, &g.reg, "Curse of Death's Hold", P0, P1); }
    g.lands("Island", P1, 3);
    g.lands("Swamp", P1, 3);
    let bolt = g.graveyard("Doom Blade", P1);
    let twin = g.hand("Evil Twin", P1);
    g.start();
    g.cast(P1, twin, &[]);
    g.resolve_top();
    g.choose(mage);
    println!("cursed={cursed}: twin in {:?}, triggers {:?}, awaiting {:?}\n{}",
        g.zone(twin), g.triggers(), g.state.awaiting_action, g.log());
    if let Some(AwaitingAction::ResolutionChoice { .. }) = &g.state.awaiting_action { g.choose(bolt); }
    g.triggers().len()
}

#[test]
fn control_evil_twin_as_snapcaster_triggers() { assert_eq!(twin_of_snapcaster_triggers(false), 1); }

#[test]
fn evil_twin_as_snapcaster_triggers_though_it_dies_at_once() {
    assert_eq!(twin_of_snapcaster_triggers(true), 1, "it entered as a Snapcaster Mage (CR 603.6a, 707.5)");
}

/// CR 603.3a: "A triggered ability is controlled by the player who controlled
/// its source at the time it triggered". p1's Grimoire puts p0's dead
/// Fiend Hunter (as an example of a creature with an enters ability) onto the
/// battlefield under p1's control, where p0's Curse kills it at once.
#[test]
fn the_controller_of_an_enters_trigger_is_who_it_entered_under() {
    let mut g = Game::new(Step::PrecombatMain, P1);
    let grimoire = g.put("Grimoire of the Dead", P1);
    g.state.add_counters(grimoire, CounterType::Study, 3);
    attach_curse_to_player(&mut g.state, &g.reg, "Curse of Death's Hold", P0, P1);
    let mage = g.graveyard("Snapcaster Mage", P0);
    let mine = g.graveyard("Doom Blade", P1);
    let theirs = g.graveyard("Lightning Bolt", P0);
    g.start();
    g.raise_the_dead(P1, grimoire);
    println!("mage in {:?}; triggers {:?}; awaiting {:?}\n{}", g.zone(mage), g.triggers(), g.state.awaiting_action, g.log());
    assert_eq!(g.zone(mage), Some(Zone::Graveyard), "test setup: it died at once");
    let controllers: Vec<PlayerId> = g.state.stack.iter().filter_map(|e| match e {
        StackEntry::Trigger(t) => Some(t.source.controller), _ => None }).collect();
    let _ = (mine, theirs);
    assert_eq!(controllers, vec![P1], "p1 controlled the Mage as it entered (CR 603.3a)");
}

// ---------------------------------------------------------------------------
// CR 111.7: "(Note that if a token changes zones, applicable triggered
// abilities will trigger before the token ceases to exist.)"
// ---------------------------------------------------------------------------

/// A Fiend Hunter -- the card itself or a token copy -- exiles p1's Bears as
/// it enters, then p1 Doom Blades it. Where the Bears end up.
fn bears_after_the_hunter_dies(token: bool) -> Option<Zone> {
    let mut g = Game::new(Step::PrecombatMain, P0);
    g.lands("Plains", P0, 3);
    g.lands("Island", P0, 3);
    g.lands("Swamp", P1, 2);
    let bears = g.put("Grizzly Bears", P1);
    let blade = g.hand("Doom Blade", P1);
    let hunter = if token {
        let original = g.put("Fiend Hunter", P0);
        let copy = g.hand("Cackling Counterpart", P0);
        g.start();
        g.cast(P0, copy, &[obj(original)]);
        g.resolve_top();
        g.named("Fiend Hunter", P0).into_iter().find(|&i| i != original).expect("the token")
    } else {
        let card = g.hand("Fiend Hunter", P0);
        g.start();
        g.cast(P0, card, &[]);
        g.resolve_top();
        card
    };
    g.choose_if_asked(bears);
    g.resolve_top();
    g.choose(bears);
    assert_eq!(g.zone(bears), Some(Zone::Exile), "test setup");
    g.cast(P1, blade, &[obj(hunter)]);
    g.resolve_top();
    println!("token={token}: hunter in {:?}; triggers {:?}\n{}", g.zone(hunter), g.triggers(), g.log());
    while !g.state.stack.is_empty() { g.resolve_top(); }
    g.zone(bears)
}

#[test]
fn control_a_fiend_hunter_gives_the_creature_back() {
    assert_eq!(bears_after_the_hunter_dies(false), Some(Zone::Battlefield));
}

#[test]
fn a_token_fiend_hunter_gives_the_creature_back() {
    assert_eq!(bears_after_the_hunter_dies(true), Some(Zone::Battlefield),
        "the token's leaves-the-battlefield ability triggers before it ceases to exist (CR 111.7)");
}

// ---------------------------------------------------------------------------
// CR 603.2 with a token that dies in the event it watches or causes.
// ---------------------------------------------------------------------------

/// Balefire Dragon, or a token copy of one, 7/6 trampling over two Moon
/// Herons: it deals 3 to p1 and dies. Whether p1's Bears live.
fn bears_after_the_dragon_dies(token: bool) -> Option<Zone> {
    use mtg_engine::funding::FundingResponse;
    let mut g = Game::new(Step::PrecombatMain, P0);
    let card = g.put("Balefire Dragon", P0);
    let dragon = if token {
        let t = g.state.create_token_copy(card, P0, &g.reg);
        g.state.get_object_mut(t).unwrap().summoning_sick = false;
        t
    } else { card };
    let run = g.put("Kessig Wolf Run", P0);
    g.lands("Mountain", P0, 2);
    g.lands("Forest", P0, 1);
    let bears = g.put("Grizzly Bears", P1);
    let h1 = g.put("Moon Heron", P1);
    let h2 = g.put("Moon Heron", P1);
    g.start();
    g.attack(&[dragon]);
    g.block(&[(h1, dragon), (h2, dragon)]);
    g.activate(P0, run, &[obj(dragon)]);
    if let ResolutionChoiceKind::ChooseXFunding { options, .. } = g.prompt().1 {
        let mut r = FundingResponse::default();
        r.taps.insert(options.groups[0].name.clone(), 1);
        g.answer(ResolvedChoice::XFunding(r));
    }
    g.resolve_top();
    assert_eq!(g.pt(dragon), (7, 6), "test setup\n{}", g.log());
    while g.state.step == Step::DeclareBlockers && g.state.awaiting_action.is_none() { g.pass(); }
    while matches!(g.state.awaiting_action, Some(AwaitingAction::ResolutionChoice { .. })) {
        let (_, k) = g.prompt();
        let ResolutionChoiceKind::AssignCombatDamage { options, min, lethal, .. } = k else { panic!("{k:?}") };
        let i = (lethal - min) as usize;
        g.answer(ResolvedChoice::ChosenIndex(i, options[i].clone()));
    }
    println!("token={token}: step {:?}, dragon in {:?}, p1 at {}, triggers {:?}\n{}",
        g.state.step, g.zone(dragon), g.state.get_player(P1).life, g.triggers(), g.log());
    assert_eq!(g.state.get_player(P1).life, 17, "test setup: 3 trampled over");
    assert_ne!(g.zone(dragon), Some(Zone::Battlefield), "test setup: the Dragon died");
    while !g.state.stack.is_empty() { g.resolve_top(); }
    g.zone(bears)
}

#[test]
fn control_a_dying_balefire_dragon_still_burns() {
    assert_eq!(bears_after_the_dragon_dies(false), Some(Zone::Graveyard));
}

#[test]
fn a_dying_token_balefire_dragon_still_burns() {
    assert_eq!(bears_after_the_dragon_dies(true), Some(Zone::Graveyard),
        "it dealt combat damage to p1, so its ability triggered (CR 603.2)");
}

/// Blasphemous Act with a Falkenrath Noble and a Grizzly Bears out: "whenever
/// this creature or another creature dies" sees both. The Noble is the card or
/// a token copy.
fn noble_sees_deaths_beside_its_own(token: bool) -> usize {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let card = g.put("Falkenrath Noble", P0);
    let noble = if token {
        let t = g.state.create_token_copy(card, P0, &g.reg);
        g.state.move_object(card, Zone::Exile, &g.reg);
        t
    } else { card };
    g.put("Grizzly Bears", P1);
    g.lands("Mountain", P0, 9);
    let act = g.hand("Blasphemous Act", P0);
    g.start();
    g.cast(P0, act, &[]);
    g.resolve_top();
    let mut n = g.triggers().len();
    while let Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseTarget { .. }, .. }) = &g.state.awaiting_action {
        g.answer(ResolvedChoice::ChosenTarget(Some(Target::Player(P1))));
        n = g.triggers().len();
    }
    println!("token={token}: noble in {:?}; {n} triggers {:?}; awaiting {:?}\n{}", g.zone(noble), g.triggers(), g.state.awaiting_action, g.log());
    n
}

#[test]
fn control_a_dying_noble_sees_the_bears_die() { assert_eq!(noble_sees_deaths_beside_its_own(false), 2); }

#[test]
fn a_dying_token_noble_sees_the_bears_die() {
    assert_eq!(noble_sees_deaths_beside_its_own(true), 2, "CR 603.10a");
}

// ---------------------------------------------------------------------------
// CR 113.7a: "Destruction or removal of the source after that time won't
// affect the ability."
// ---------------------------------------------------------------------------

/// Fiend Hunter's enters ability with the Hunter Bolted in response, card or token.
fn bears_after_the_hunter_is_bolted_in_response(token: bool) -> Option<Zone> {
    let mut g = Game::new(Step::PrecombatMain, P0);
    g.lands("Plains", P0, 3);
    g.lands("Island", P0, 3);
    g.lands("Mountain", P1, 1);
    let bears = g.put("Grizzly Bears", P1);
    let bolt = g.hand("Lightning Bolt", P1);
    let hunter = if token {
        let original = g.put("Fiend Hunter", P0);
        let copy = g.hand("Cackling Counterpart", P0);
        g.start();
        g.cast(P0, copy, &[obj(original)]);
        g.resolve_top();
        g.named("Fiend Hunter", P0).into_iter().find(|&i| i != original).expect("the token")
    } else {
        let card = g.hand("Fiend Hunter", P0);
        g.start();
        g.cast(P0, card, &[]);
        g.resolve_top();
        card
    };
    g.choose_if_asked(bears);
    g.cast(P1, bolt, &[obj(hunter)]);
    g.resolve_top();
    assert_ne!(g.zone(hunter), Some(Zone::Battlefield), "test setup");
    while !g.state.stack.is_empty() {
        g.resolve_top();
        if matches!(g.state.awaiting_action, Some(AwaitingAction::ResolutionChoice { .. })) { g.choose(bears); }
    }
    println!("token={token}: bears in {:?}\n{}", g.zone(bears), g.log());
    g.zone(bears)
}

#[test]
fn control_a_dead_fiend_hunter_still_exiles() {
    assert_eq!(bears_after_the_hunter_is_bolted_in_response(false), Some(Zone::Exile));
}

#[test]
fn a_dead_token_fiend_hunter_still_exiles() {
    assert_eq!(bears_after_the_hunter_is_bolted_in_response(true), Some(Zone::Exile),
        "p0 said yes, and the ability does not need its source (CR 113.7a)");
}

/// Geist of Saint Traft's attack trigger with the Geist sacrificed to Tribute
/// to Hunger in response, card or token: how many Angels.
fn angels_after_the_geist_is_sacrificed(token: bool) -> usize {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let card = g.put("Geist of Saint Traft", P0);
    let geist = if token {
        let t = g.state.create_token_copy(card, P0, &g.reg);
        g.state.get_object_mut(t).unwrap().summoning_sick = false;
        g.state.move_object(card, Zone::Graveyard, &g.reg);
        t
    } else { card };
    g.lands("Swamp", P1, 3);
    let tribute = g.hand("Tribute to Hunger", P1);
    g.start();
    g.attack(&[geist]);
    assert_eq!(g.triggers().len(), 1, "test setup: the attack trigger");
    g.cast(P1, tribute, &[Target::Player(P0)]);
    g.resolve_top();
    if matches!(g.state.awaiting_action, Some(AwaitingAction::ResolutionChoice { .. })) { g.choose(geist); }
    assert_ne!(g.zone(geist), Some(Zone::Battlefield), "test setup: sacrificed");
    g.resolve_top();
    println!("token={token}\n{}", g.log());
    g.named("Angel Token", P0).len()
}

#[test]
fn control_a_sacrificed_geist_still_makes_the_angel() { assert_eq!(angels_after_the_geist_is_sacrificed(false), 1); }

#[test]
fn a_sacrificed_token_geist_still_makes_the_angel() {
    assert_eq!(angels_after_the_geist_is_sacrificed(true), 1, "CR 113.7a");
}

// ---------------------------------------------------------------------------
// CR 400.7, 400.7e, 603.6: "(This rule applies even if the object leaves the
// zone and returns again before the ability resolves.)"
// ---------------------------------------------------------------------------

/// Undead Alchemist triggers for a milled Grizzly Bears; p1 shuffles the
/// Bears into the library, draws them and discards them, all in response.
#[test]
fn undead_alchemist_does_not_exile_a_card_that_left_the_graveyard_and_came_back() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    g.put("Undead Alchemist", P0);
    let zombie = g.state.create_token_with_subtypes("", P0, 2, 2, vec![Color::Black], vec![CardType::Creature],
        vec![], vec!["Zombie".into()], &g.reg)[0];
    g.state.get_object_mut(zombie).unwrap().summoning_sick = false;
    let scholar = g.put("Civilized Scholar", P1);
    g.lands("Island", P1, 2);
    let journey = g.hand("Memory's Journey", P1);
    let bears = g.library("Grizzly Bears", P1, 1)[0];
    let land = g.library("Forest", P1, 1)[0];
    g.start();
    g.attack(&[zombie]);
    g.block(&[]);
    g.advance_to(Step::CombatDamage);
    assert_eq!((g.zone(bears), g.zone(land)), (Some(Zone::Graveyard), Some(Zone::Graveyard)), "test setup: both milled");
    assert_eq!(g.triggers().len(), 1, "test setup: the Alchemist triggered for the Bears");
    g.cast(P1, journey, &[Target::Player(P1)]);
    g.answer(ResolvedChoice::ChosenTargetSet(vec![obj(bears)]));
    g.resolve_top();
    assert_eq!(g.zone(bears), Some(Zone::Library), "test setup\n{}", g.log());
    g.activate(P1, scholar, &[]);
    g.resolve_top();
    assert_eq!(g.zone(bears), Some(Zone::Graveyard), "test setup: drawn and discarded\n{}", g.log());
    assert_eq!(g.triggers().len(), 1, "test setup: the first trigger still waits");
    g.resolve_top();
    println!("{}", g.log());
    assert_eq!(g.named("Zombie Token", P0).len(), 2, "the Zombie is made either way");
    assert_eq!(g.zone(bears), Some(Zone::Graveyard),
        "the Bears in the graveyard are a new object, not the card that was milled (CR 400.7, 603.6)");
}

/// Rakish Heir's (or Curse of Stalked Prey's) counter, with the Vampire that
/// dealt the damage killed and returned by Grimoire of the Dead in response.
fn counters_on_a_vampire_that_came_back(watcher: &str) -> u32 {
    let mut g = Game::new(Step::PrecombatMain, P0);
    if watcher == "Curse of Stalked Prey" {
        attach_curse_to_player(&mut g.state, &g.reg, watcher, P0, P1);
    } else {
        g.put(watcher, P0);
    }
    let vampire = g.put("Vampire Interloper", P0);
    let grimoire = g.put("Grimoire of the Dead", P0);
    g.state.add_counters(grimoire, CounterType::Study, 3);
    g.lands("Mountain", P1, 3);
    let volley = g.hand("Brimstone Volley", P1);
    g.start();
    g.attack(&[vampire]);
    g.block(&[]);
    g.advance_to(Step::CombatDamage);
    assert_eq!(g.triggers().len(), 1, "test setup: {watcher} triggered");
    g.cast(P1, volley, &[obj(vampire)]);
    g.resolve_top();
    assert_eq!(g.zone(vampire), Some(Zone::Graveyard), "test setup");
    g.raise_the_dead(P0, grimoire);
    assert_eq!(g.zone(vampire), Some(Zone::Battlefield), "test setup: returned\n{}", g.log());
    assert_eq!(g.triggers().len(), 1, "test setup: the trigger still waits");
    g.resolve_top();
    println!("{watcher}\n{}", g.log());
    counters_of(&g.state, vampire, CounterType::PlusOnePlusOne)
}

#[test]
fn rakish_heir_puts_no_counter_on_a_vampire_that_came_back() {
    assert_eq!(counters_on_a_vampire_that_came_back("Rakish Heir"), 0, "a new object (CR 400.7)");
}

#[test]
fn curse_of_stalked_prey_puts_no_counter_on_a_creature_that_came_back() {
    assert_eq!(counters_on_a_vampire_that_came_back("Curse of Stalked Prey"), 0, "a new object (CR 400.7)");
}

/// CR 701.14b: "If one or both creatures instructed to fight are no longer on
/// the battlefield ... neither of them fights or deals damage."
#[test]
fn a_nightfall_predator_that_came_back_does_not_fight() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let ranger = g.put("Daybreak Ranger", P0);
    mtg_engine::cards::helpers::apply_transform(&mut g.state, ranger, &g.reg);
    let grimoire = g.put("Grimoire of the Dead", P0);
    g.state.add_counters(grimoire, CounterType::Study, 3);
    g.lands("Mountain", P0, 1);
    g.lands("Swamp", P1, 3);
    let corpse = g.put("Walking Corpse", P1);
    let tribute = g.hand("Tribute to Hunger", P1);
    g.start();
    g.activate(P0, ranger, &[obj(corpse)]);
    g.cast(P1, tribute, &[Target::Player(P0)]);
    g.resolve_top();
    g.choose_if_asked(ranger);
    assert_eq!(g.zone(ranger), Some(Zone::Graveyard), "test setup");
    g.raise_the_dead(P0, grimoire);
    assert_eq!(g.zone(ranger), Some(Zone::Battlefield), "test setup: returned\n{}", g.log());
    assert_eq!(g.state.stack.len(), 1, "test setup: the fight still waits");
    g.resolve_top();
    println!("{}", g.log());
    assert_eq!((g.zone(ranger), g.zone(corpse)), (Some(Zone::Battlefield), Some(Zone::Battlefield)),
        "the Predator instructed to fight is gone, so neither fights (CR 701.14b, 400.7)");
}

/// Flashback given to the card in the graveyard is not on the card that comes
/// back to the graveyard later that turn.
#[test]
fn flashback_does_not_follow_a_card_out_of_the_graveyard_and_back() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    g.lands("Island", P0, 2);
    g.lands("Forest", P0, 7);
    let guile = g.graveyard("Ranger's Guile", P0);
    let land = g.graveyard("Forest", P0);
    let mage = g.hand("Snapcaster Mage", P0);
    let wish = g.hand("Make a Wish", P0);
    g.start();
    g.cast(P0, mage, &[]);
    g.resolve_top();
    g.choose_if_asked(guile);
    g.resolve_top();
    assert!(can_cast(&g.state, &g.reg, guile), "test setup: it has flashback now\n{}", g.log());
    g.cast(P0, wish, &[]);
    g.resolve_top();
    assert_eq!((g.zone(guile), g.zone(land)), (Some(Zone::Hand), Some(Zone::Hand)), "test setup\n{}", g.log());
    g.cast(P0, guile, &[obj(mage)]);
    g.resolve_top();
    assert_eq!(g.zone(guile), Some(Zone::Graveyard), "test setup");
    let offered = can_cast(&g.state, &g.reg, guile);
    if offered { g.cast(P0, guile, &[obj(mage)]); }
    println!("{}", g.log());
    assert!(!offered, "the card that came back is a new object and never gained flashback (CR 400.7)");
}

// ---------------------------------------------------------------------------
// CR 103.5: the cards go to the bottom as part of taking the mulligan.
// ---------------------------------------------------------------------------

fn opening_hands() -> Game {
    let reg = registry();
    let deck = engine::Decklist { entries: vec![("Forest".into(), 40)] };
    let config = engine::GameConfig {
        player_names: vec!["P0".into(), "P1".into()],
        decklists: vec![deck.clone(), deck],
        starting_life: 20,
        starting_player: Some(P0),
        rng_seed: Some(7),
    };
    let mut state = engine::setup_game(&config, &reg);
    state.observe_every_submit = true;
    Game { state, reg }
}

/// "draws a new hand of cards equal to their starting hand size, then puts a
/// number of those cards equal to the number of times that player has taken a
/// mulligan on the bottom of their library" -- before "this process is then
/// repeated".
#[test]
fn a_mulligan_puts_its_cards_on_the_bottom_before_the_next_declaration() {
    let mut g = opening_hands();
    let mull = |g: &mut Game| {
        let Some(AwaitingAction::MulliganDecision { player }) = g.state.awaiting_action else { panic!() };
        g.act(player, &Action::MulliganMull);
    };
    mull(&mut g);
    mull(&mut g);
    let mut bottomed = Vec::new();
    while let Some(AwaitingAction::BottomAfterMulligan { player, count }) = g.state.awaiting_action {
        let cards: Vec<ObjectId> = g.state.objects_in_zone(Zone::Hand, player).iter().take(count).map(|o| o.id).collect();
        bottomed.push((player, count));
        g.act(player, &Action::BottomCards { cards });
    }
    println!("bottomed {bottomed:?}; now {:?}; p0 holds {}, p1 holds {}\n{}",
        g.state.awaiting_action, g.hand_size(P0), g.hand_size(P1), g.log());
    assert!(matches!(g.state.awaiting_action, Some(AwaitingAction::MulliganDecision { player }) if player == P0));
    assert_eq!((g.hand_size(P0), g.hand_size(P1)), (6, 6),
        "p0 declares for the second time looking at six cards (CR 103.5)");
}

/// "A player can take mulligans until their opening hand would be zero cards,
/// after which they may not take further mulligans."
#[test]
fn no_mulligan_is_offered_once_the_hand_would_be_zero_cards() {
    let mut g = opening_hands();
    let mut taken = 0;
    while taken < 7 {
        match g.state.awaiting_action.clone() {
            Some(AwaitingAction::MulliganDecision { player }) if player == P0 => { g.act(P0, &Action::MulliganMull); taken += 1; }
            Some(AwaitingAction::MulliganDecision { player }) => g.act(player, &Action::MulliganKeep),
            Some(AwaitingAction::BottomAfterMulligan { player, count }) => {
                let cards: Vec<ObjectId> = g.state.objects_in_zone(Zone::Hand, player).iter().take(count).map(|o| o.id).collect();
                g.act(player, &Action::BottomCards { cards });
            }
            other => panic!("{other:?}"),
        }
    }
    println!("after 7 mulligans: awaiting {:?}, offered {:?}", g.state.awaiting_action, g.legal().actions);
    if matches!(g.state.awaiting_action, Some(AwaitingAction::MulliganDecision { player }) if player == P0) {
        assert!(!g.legal().actions.contains(&Action::MulliganMull),
            "seven mulligans leave zero cards; an eighth may not be taken (CR 103.5)");
    }
}

// ---------------------------------------------------------------------------
// CR 201.4d: "If a player wants to choose the name of the back face of a
// double-faced card, the player may do so."
// ---------------------------------------------------------------------------

#[test]
fn nevermore_may_name_a_back_face() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    g.lands("Plains", P0, 3);
    let nevermore = g.hand("Nevermore", P0);
    g.start();
    g.cast(P0, nevermore, &[]);
    g.resolve_top();
    let ResolutionChoiceKind::ChooseCardName { options, .. } = g.prompt().1 else { panic!() };
    println!("{} names; Civilized Scholar offered: {}", options.len(), options.iter().any(|n| n == "Civilized Scholar"));
    assert!(options.iter().any(|n| n == "Civilized Scholar"), "test setup");
    assert!(options.iter().any(|n| n == "Homicidal Brute"), "CR 201.4d");
}

// ---------------------------------------------------------------------------
// CR 506.4c: "It continues to be an attacking creature, although it is not
// attacking any player, planeswalker, or battle."
// ---------------------------------------------------------------------------

#[test]
fn an_attacker_whose_planeswalker_is_gone_is_shown_attacking_nothing() {
    use mtg_engine::view::{AttackTarget, GameView};
    let mut g = Game::new(Step::PrecombatMain, P0);
    let big = g.put("Kindercatch", P0);
    g.lands("Mountain", P0, 3);
    let volley = g.hand("Brimstone Volley", P0);
    let liliana = g.put("Liliana of the Veil", P1);
    g.put("Walking Corpse", P1);
    g.start();
    g.advance_to(Step::DeclareAttackers);
    g.act(P0, &Action::DeclareAttackers { attackers: vec![], planeswalker_attacks: vec![(big, liliana)] });
    g.cast(P0, volley, &[obj(liliana)]);
    g.resolve_top();
    assert_eq!(g.zone(liliana), Some(Zone::Graveyard), "test setup\n{}", g.log());
    g.advance_to(Step::DeclareBlockers);
    assert!(matches!(g.state.awaiting_action, Some(AwaitingAction::DeclareBlockers { .. })), "test setup");
    let view = GameView::for_player(&g.state, P1, &g.reg);
    let shown = view.battlefield.iter().find(|p| p.object_id == big).unwrap().attacking.clone();
    println!("p1, deciding blocks, is shown {shown:?}; Liliana is {liliana:?} in {:?}", g.zone(liliana));
    g.act(P1, &Action::DeclareBlockers { assignments: vec![] });
    g.advance_to(Step::EndCombat);
    assert_eq!(g.state.get_player(P1).life, 20, "unblocked, it deals no combat damage");
    assert_ne!(shown, Some(AttackTarget::Planeswalker(liliana)), "it is not attacking any planeswalker (CR 506.4c)");
}

// ---------------------------------------------------------------------------
// CR 707.2, 613.2c: an ability a copy effect gave is a copiable value.
// ---------------------------------------------------------------------------

/// The {U}{B} ability of `id`, when p0 has the mana for it.
fn may_destroy(g: &Game, id: ObjectId, victim: ObjectId) -> bool { g.activation(id, &[obj(victim)]).is_some() }

#[test]
fn a_creature_entering_as_a_copy_of_an_evil_twin_has_the_twins_ability() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let essence = g.put("Essence of the Wild", P1);
    g.lands("Island", P0, 4);
    g.lands("Swamp", P0, 4);
    let twin = g.hand("Evil Twin", P0);
    let corpse = g.hand("Walking Corpse", P0);
    g.library("Forest", P0, 5);
    g.library("Forest", P1, 5);
    g.start();
    g.cast(P0, twin, &[]);
    g.resolve_top();
    g.choose(essence);
    g.cast(P0, corpse, &[]);
    g.resolve_top();
    assert_eq!(g.named("Essence of the Wild", P0), vec![twin, corpse], "test setup\n{}", g.log());
    g.next_main();
    g.next_main();
    let (first, second) = (may_destroy(&g, twin, essence), may_destroy(&g, corpse, essence));
    println!("turn {}: the Twin may destroy the Essence: {first}; the former Walking Corpse may: {second}\n{}",
        g.state.turn_number, g.log());
    assert!(first, "test setup");
    assert!(second, "the ability is part of the Twin's copiable values (CR 707.9a, 613.2c)");
}

/// Under p0's Essence of the Wild an Evil Twin is an Essence of the Wild,
/// whatever its own copy effect would have added.
#[test]
fn an_evil_twin_entering_under_essence_of_the_wild_has_no_destroy_ability() {
    for copy_the_heron in [false, true] {
        let mut g = Game::new(Step::PrecombatMain, P0);
        g.put("Essence of the Wild", P0);
        let theirs = g.put("Essence of the Wild", P1);
        let heron = g.put("Moon Heron", P1);
        g.lands("Island", P0, 4);
        g.lands("Swamp", P0, 4);
        let twin = g.hand("Evil Twin", P0);
        g.library("Forest", P0, 5);
        g.library("Forest", P1, 5);
        g.start();
        g.cast(P0, twin, &[]);
        g.resolve_top();
        if matches!(g.state.awaiting_action, Some(AwaitingAction::ResolutionChoice { .. })) {
            g.answer(ResolvedChoice::ChosenTarget(copy_the_heron.then_some(obj(heron))));
        }
        assert_eq!(g.state.name_of(twin, &g.reg), "Essence of the Wild", "test setup\n{}", g.log());
        g.next_main();
        g.next_main();
        let has = may_destroy(&g, twin, theirs);
        println!("copy_the_heron={copy_the_heron}: offered {has}\n{}", g.log());
        assert!(!has, "it is an Essence of the Wild and nothing more (CR 616.1c, 616.1f, 707.2)");
    }
}

/// CR 707.9a: an Evil Twin that copies an Evil Twin that copied nothing still
/// gains the ability its own copy effect gives.
#[test]
fn an_evil_twin_copying_a_printed_evil_twin_has_the_ability() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    g.put("Glorious Anthem", P0);
    let first = enters_as_copy_of(&mut g.state, &g.reg, "Evil Twin", P0, None);
    g.lands("Island", P0, 4);
    g.lands("Swamp", P0, 4);
    let second = g.hand("Evil Twin", P0);
    g.library("Forest", P0, 5);
    g.library("Forest", P1, 5);
    g.start();
    assert_eq!(g.pt(first), (1, 1), "test setup");
    g.cast(P0, second, &[]);
    g.resolve_top();
    let mut asked = 0;
    while matches!(g.state.awaiting_action, Some(AwaitingAction::ResolutionChoice { .. })) && asked < 2 {
        g.answer(ResolvedChoice::ChosenTarget(Some(obj(first))));
        asked += 1;
    }
    if matches!(g.state.awaiting_action, Some(AwaitingAction::ResolutionChoice { .. })) {
        g.answer(ResolvedChoice::ChosenTarget(None));
    }
    assert_eq!(g.zone(second), Some(Zone::Battlefield), "test setup\n{}", g.log());
    g.next_main();
    g.next_main();
    println!("asked {asked} time(s); offered {}\n{}", may_destroy(&g, second, first), g.log());
    assert!(may_destroy(&g, second, first), "\"except it has ...\" applies whatever creature was copied (CR 707.9a)");
}

/// CR 707.2, 111.3, 201.5a: the Ooze's defining ability is copied, and still
/// means the Gutter Grime that made the Ooze.
fn an_ooze_beside_a_copy(twin: bool) -> (i32, i32) {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let grime = g.put("Gutter Grime", P0);
    g.state.add_counters(grime, CounterType::Slime, 2);
    let bears = g.put("Grizzly Bears", P0);
    g.lands("Swamp", P1, 2);
    g.lands("Island", P0, 4);
    g.lands("Swamp", P0, 4);
    let blade = g.hand("Doom Blade", P1);
    let copier = g.hand(if twin { "Evil Twin" } else { "Cackling Counterpart" }, P0);
    g.start();
    g.cast(P1, blade, &[obj(bears)]);
    g.resolve_top();
    g.resolve_top();
    let ooze = g.named("Ooze Token", P0)[0];
    assert_eq!(g.pt(ooze), (3, 3), "test setup\n{}", g.log());
    if twin {
        g.cast(P0, copier, &[]);
        g.resolve_top();
        g.choose(ooze);
    } else {
        g.cast(P0, copier, &[obj(ooze)]);
        g.resolve_top();
    }
    println!("twin={twin}: {:?}\n{}", g.named("Ooze Token", P0), g.log());
    let copy = g.named("Ooze Token", P0).into_iter().find(|&i| i != ooze)
        .unwrap_or_else(|| panic!("the copy is gone\n{}", g.log()));
    g.pt(copy)
}

#[test]
fn a_token_copy_of_an_ooze_is_as_large_as_the_ooze() { assert_eq!(an_ooze_beside_a_copy(false), (3, 3)); }

#[test]
fn an_evil_twin_of_an_ooze_is_as_large_as_the_ooze() { assert_eq!(an_ooze_beside_a_copy(true), (3, 3)); }

/// CR 603.6d: "enters with" is part of the event that puts the permanents
/// onto the battlefield. Two tokens made at once do not count each other.
#[test]
fn two_token_hordes_do_not_count_each_other() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    g.put("Parallel Lives", P0);
    let horde = g.put("Unbreathing Horde", P0);
    g.state.add_counters(horde, CounterType::PlusOnePlusOne, 2);
    g.lands("Island", P0, 3);
    let copy = g.hand("Cackling Counterpart", P0);
    g.start();
    g.cast(P0, copy, &[obj(horde)]);
    g.resolve_top();
    let counters: Vec<u32> = g.named("Unbreathing Horde", P0).into_iter().filter(|&i| i != horde)
        .map(|i| counters_of(&g.state, i, CounterType::PlusOnePlusOne)).collect();
    println!("{counters:?}\n{}", g.log());
    assert_eq!(counters, vec![1, 1], "each counts the one Zombie that was there (CR 603.6d)");
}

// ---------------------------------------------------------------------------
// CR 704.3, 704.5h, 704.5j
// ---------------------------------------------------------------------------

/// The state-based actions of one check are one event: the legend rule's
/// choice is made while the 0/0 is still there.
#[test]
fn the_legend_rule_is_asked_though_one_of_the_legends_is_a_0_0() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let mikaeus = g.put("Mikaeus, the Lunarch", P0);
    g.state.add_counters(mikaeus, CounterType::PlusOnePlusOne, 2);
    g.lands("Island", P0, 2);
    g.lands("Swamp", P0, 2);
    let twin = g.hand("Evil Twin", P0);
    g.start();
    g.cast(P0, twin, &[]);
    g.resolve_top();
    g.choose(mikaeus);
    println!("awaiting {:?}\n{}", g.state.awaiting_action, g.log());
    match &g.state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseTarget { options, .. }, .. }) =>
            assert!(options.contains(&obj(mikaeus)) && options.contains(&obj(twin))),
        other => panic!("p0 controls two Mikaeuses as state-based actions are checked and chooses one (CR 704.3, 704.5j); got {other:?}, the Twin in {:?}", g.zone(twin)),
    }
}

/// "dealt damage by a source with deathtouch since the last time state-based
/// actions were checked"
#[test]
fn deathtouch_damage_survived_by_an_indestructible_creature_is_only_damage_afterwards() {
    let mut g = Game::new(Step::PrecombatMain, P1);
    let gargoyle = g.put("Manor Gargoyle", P0);
    g.lands("Plains", P0, 1);
    let rats = g.put("Typhoid Rats", P1);
    g.start();
    g.attack(&[rats]);
    g.block(&[(gargoyle, rats)]);
    g.advance_to(Step::PostcombatMain);
    assert_eq!(g.state.get_object(gargoyle).unwrap().damage_marked, 1, "test setup");
    assert_eq!(g.zone(gargoyle), Some(Zone::Battlefield), "test setup: indestructible");
    g.activate(P0, gargoyle, &[]);
    g.resolve_top();
    println!("{}", g.log());
    assert_eq!(g.zone(gargoyle), Some(Zone::Battlefield),
        "the state-based check after the damage has been made; 1 damage does not destroy a 4/4 (CR 704.5h)");
}

#[test]
fn an_overseer_that_survived_deathtouch_survives_losing_its_human() {
    let mut g = Game::new(Step::PrecombatMain, P1);
    let overseer = g.put("Angelic Overseer", P0);
    let human = g.put("Elite Inquisitor", P0);
    let rats = g.put("Typhoid Rats", P1);
    g.lands("Swamp", P1, 2);
    let blade = g.hand("Doom Blade", P1);
    g.start();
    g.attack(&[rats]);
    g.block(&[(overseer, rats)]);
    g.advance_to(Step::PostcombatMain);
    assert_eq!(g.zone(overseer), Some(Zone::Battlefield), "test setup: indestructible");
    g.cast(P1, blade, &[obj(human)]);
    g.resolve_top();
    println!("{}", g.log());
    assert_eq!(g.zone(human), Some(Zone::Graveyard), "test setup");
    assert_eq!(g.zone(overseer), Some(Zone::Battlefield), "CR 704.5h");
}

// ---------------------------------------------------------------------------
// CR 608.2f, 608.2h, 608.2c
// ---------------------------------------------------------------------------

/// Liliana's pile is sacrificed all at once: Splinterfright's toughness is
/// read before the creature beside it is in the graveyard. Returns the life
/// p0 gains, with the Walking Corpse listed before or after Splinterfright.
fn life_from_a_pile(corpse_first: bool) -> i32 {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let ghoul = g.put("Abattoir Ghoul", P0);
    let liliana = g.put("Liliana of the Veil", P0);
    set_loyalty(&mut g.state, liliana, 6);
    g.lands("Plains", P0, 2);
    let spare = g.hand("Spare from Evil", P0);
    let corpse = g.put("Walking Corpse", P1);
    let splinter = g.put("Splinterfright", P1);
    g.lands("Forest", P1, 2);
    for _ in 0..4 { g.graveyard("Grizzly Bears", P1); }
    g.start();
    g.attack(&[ghoul]);
    g.block(&[(splinter, ghoul)]);
    g.cast(P0, spare, &[]);
    g.resolve_top();
    g.advance_to(Step::PostcombatMain);
    assert_eq!((g.zone(ghoul), g.zone(splinter)), (Some(Zone::Battlefield), Some(Zone::Battlefield)), "test setup\n{}", g.log());
    assert_eq!((g.pt(splinter), g.state.get_object(splinter).unwrap().damage_marked), ((4, 4), 3), "test setup");
    let minus6 = g.legal().actions.iter().find(|a| matches!(a,
        Action::ActivateLoyaltyAbility { object_id, ability_index: 2, targets } if *object_id == liliana && targets == &vec![Target::Player(P1)]))
        .cloned().unwrap_or_else(|| panic!("{:?}", g.legal().actions));
    g.act(P0, &minus6);
    g.resolve_top();
    g.answer(ResolvedChoice::ChosenSubset(if corpse_first { vec![corpse, splinter] } else { vec![splinter, corpse] }));
    let (who, kind) = g.prompt();
    let ResolutionChoiceKind::ChoosePile { .. } = kind else { panic!("{kind:?}") };
    assert_eq!(who, P1);
    let pile_a = g.legal().actions[0].clone();
    g.act(P1, &pile_a);
    let before = g.state.get_player(P0).life;
    while !g.state.stack.is_empty() { g.resolve_top(); }
    println!("corpse_first={corpse_first}\n{}", g.log());
    g.state.get_player(P0).life - before
}

#[test]
fn control_a_pile_with_splinterfright_first() { assert_eq!(life_from_a_pile(false), 4); }

#[test]
fn a_pile_is_sacrificed_all_at_once() {
    assert_eq!(life_from_a_pile(true), 4, "its toughness as both were sacrificed (CR 608.2f)");
}

/// "Garruk deals 3 damage to target creature. That creature deals damage equal
/// to its power to him": its power once Garruk's damage has been dealt with.
#[test]
fn the_creature_garruk_hits_strikes_back_with_the_power_it_has_then() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let garruk = g.put("Garruk Relentless", P0);
    let horde = g.put("Unbreathing Horde", P1);
    g.state.add_counters(horde, CounterType::PlusOnePlusOne, 3);
    g.start();
    g.activate(P0, garruk, &[obj(horde)]);
    g.resolve_top();
    println!("horde {:?}, Garruk in {:?} with {}\n{}", g.pt(horde), g.zone(garruk),
        counters_of(&g.state, garruk, CounterType::Loyalty), g.log());
    assert_eq!(g.pt(horde), (2, 2), "test setup: the damage was prevented and a counter removed");
    assert_eq!((g.zone(garruk), counters_of(&g.state, garruk, CounterType::Loyalty)), (Some(Zone::Battlefield), 1),
        "a 2/2 deals 2 (CR 608.2c, 608.2h)");
}

// ---------------------------------------------------------------------------
// Not among the claims: found on the way.
// ---------------------------------------------------------------------------

/// CR 400.7: "destroy that creature" does not find the creature that came
/// back. Creepy Doll wins its flip for a creature killed and returned in response.
#[test]
fn creepy_doll_does_not_destroy_a_creature_that_came_back() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let doll = g.put("Creepy Doll", P0);
    let big = g.put("Kindercatch", P1);
    let grimoire = g.put("Grimoire of the Dead", P1);
    g.state.add_counters(grimoire, CounterType::Study, 3);
    g.lands("Swamp", P0, 2);
    let blade = g.hand("Doom Blade", P0);
    rig_next_coin_flip(&mut g.state, true);
    g.start();
    g.attack(&[doll]);
    g.block(&[(big, doll)]);
    g.advance_to(Step::CombatDamage);
    assert_eq!(g.triggers().len(), 1, "test setup: the Doll triggered");
    g.cast(P0, blade, &[obj(big)]);
    g.resolve_top();
    assert_eq!(g.zone(big), Some(Zone::Graveyard), "test setup");
    g.raise_the_dead(P1, grimoire);
    assert_eq!(g.zone(big), Some(Zone::Battlefield), "test setup: returned\n{}", g.log());
    g.resolve_top();
    println!("{}", g.log());
    assert_eq!(g.zone(big), Some(Zone::Battlefield), "a new object (CR 400.7)");
}

/// The same for Wooden Stake: "destroy that creature" with the Vampire gone
/// and back.
#[test]
fn wooden_stake_does_not_destroy_a_vampire_that_came_back() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let slayer = g.put("Elite Inquisitor", P0);
    let stake = g.put("Wooden Stake", P0);
    g.state.get_object_mut(stake).unwrap().attached_to = Some(slayer);
    let vampire = g.put("Rakish Heir", P1);
    let grimoire = g.put("Grimoire of the Dead", P1);
    g.state.add_counters(grimoire, CounterType::Study, 3);
    g.lands("Swamp", P0, 2);
    let blade = g.hand("Doom Blade", P0);
    g.library("Forest", P1, 3);
    g.start();
    g.next_main();
    g.attack(&[vampire]);
    g.block(&[(slayer, vampire)]);
    assert_eq!(g.triggers().len(), 1, "test setup: the Stake triggered\n{}", g.log());
    g.cast(P0, blade, &[obj(vampire)]);
    g.resolve_top();
    g.raise_the_dead(P1, grimoire);
    assert_eq!(g.zone(vampire), Some(Zone::Battlefield), "test setup: returned\n{}", g.log());
    g.resolve_top();
    println!("{}", g.log());
    assert_eq!(g.zone(vampire), Some(Zone::Battlefield), "a new object (CR 400.7)");
}

/// CR 400.7: an Abattoir Ghoul that died and came back has dealt no damage
/// this turn, so the death of what the old one damaged gains no life.
#[test]
fn an_abattoir_ghoul_that_came_back_has_damaged_nothing() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let ghoul = g.put("Abattoir Ghoul", P0);
    let big = g.put("Kindercatch", P1);
    let grimoire = g.put("Grimoire of the Dead", P0);
    g.state.add_counters(grimoire, CounterType::Study, 3);
    g.lands("Mountain", P0, 3);
    let volley = g.hand("Brimstone Volley", P0);
    g.start();
    g.attack(&[ghoul]);
    g.block(&[(big, ghoul)]);
    g.advance_to(Step::PostcombatMain);
    assert_eq!((g.zone(ghoul), g.zone(big)), (Some(Zone::Graveyard), Some(Zone::Battlefield)), "test setup");
    g.raise_the_dead(P0, grimoire);
    assert_eq!(g.zone(ghoul), Some(Zone::Battlefield), "test setup: returned");
    g.cast(P0, volley, &[obj(big)]);
    g.resolve_top();
    assert_eq!(g.zone(big), Some(Zone::Graveyard), "test setup: 3 + 5 damage");
    println!("triggers {:?}\n{}", g.triggers(), g.log());
    assert!(g.triggers().is_empty(), "this Ghoul dealt it no damage (CR 400.7)");
}

/// CR 707.5: "If the text that's being copied includes any abilities that
/// replace the enters-the-battlefield event ..., those abilities will take
/// effect." An Evil Twin entering as a copy of a printed Evil Twin may still
/// enter as a copy of something else.
#[test]
fn an_evil_twin_copying_a_printed_evil_twin_chooses_again() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    g.put("Glorious Anthem", P0);
    let first = enters_as_copy_of(&mut g.state, &g.reg, "Evil Twin", P0, None);
    let heron = g.put("Moon Heron", P1);
    g.lands("Island", P0, 2);
    g.lands("Swamp", P0, 2);
    let second = g.hand("Evil Twin", P0);
    g.start();
    g.cast(P0, second, &[]);
    g.resolve_top();
    g.choose(first);
    println!("awaiting {:?}; the second Twin is in {:?}", g.state.awaiting_action, g.zone(second));
    g.choose(heron);
    assert_eq!(g.state.name_of(second, &g.reg), "Moon Heron");
}

/// Falkenrath Noble in the pile before the creature beside it: both are
/// sacrificed at once, so it sees both deaths.
#[test]
fn a_noble_in_a_pile_sees_the_whole_pile_die() {
    for noble_first in [true, false] {
        let mut g = Game::new(Step::PrecombatMain, P0);
        let liliana = g.put("Liliana of the Veil", P0);
        set_loyalty(&mut g.state, liliana, 6);
        let noble = g.put("Falkenrath Noble", P1);
        let bears = g.put("Grizzly Bears", P1);
        g.lands("Forest", P1, 2);
        g.start();
        let minus6 = g.legal().actions.iter().find(|a| matches!(a,
            Action::ActivateLoyaltyAbility { object_id, ability_index: 2, targets } if *object_id == liliana && targets == &vec![Target::Player(P1)]))
            .cloned().unwrap();
        g.act(P0, &minus6);
        g.resolve_top();
        g.answer(ResolvedChoice::ChosenSubset(if noble_first { vec![noble, bears] } else { vec![bears, noble] }));
        let pile_a = g.legal().actions[0].clone();
        g.act(P1, &pile_a);
        while let Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseTarget { .. }, .. }) = &g.state.awaiting_action {
            g.answer(ResolvedChoice::ChosenTarget(Some(Target::Player(P0))));
        }
        println!("noble_first={noble_first}: {:?}", g.triggers());
        assert_eq!(g.triggers().len(), 2, "noble_first={noble_first}\n{}", g.log());
    }
}

/// Dies triggers of token copies: the ability triggers from the token's last
/// existence on the battlefield (CR 603.10a, 111.7). Returns the names of
/// p0's permanents after each card's token copy died to Doom Blade.
#[test]
fn a_token_copys_dies_trigger_does_what_it_says() {
    let mut wrong = Vec::new();
    for (name, makes, n) in [("Doomed Traveler", "Spirit Token", 1), ("Mausoleum Guard", "Spirit Token", 2)] {
        let mut g = Game::new(Step::PrecombatMain, P0);
        let card = g.put(name, P0);
        let token = g.state.create_token_copy(card, P0, &g.reg);
        g.state.move_object(card, Zone::Exile, &g.reg);
        g.lands("Swamp", P1, 2);
        let blade = g.hand("Doom Blade", P1);
        g.start();
        g.cast(P1, blade, &[obj(token)]);
        g.resolve_top();
        while !g.state.stack.is_empty() { g.resolve_top(); }
        let made = g.named(makes, P0).len();
        println!("{name}: {made} {makes}");
        if made != n { wrong.push(format!("{name}: {made} of {n}\n{}", g.log())); }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A token Mentor of the Meek killed in response to its own trigger: p0 still
/// pays {1} and draws (CR 113.7a).
fn cards_from_a_dead_mentor(token: bool) -> usize {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let card = g.put("Mentor of the Meek", P0);
    let mentor = if token {
        let t = g.state.create_token_copy(card, P0, &g.reg);
        g.state.move_object(card, Zone::Exile, &g.reg);
        t
    } else { card };
    g.lands("Plains", P0, 3);
    g.lands("Mountain", P1, 1);
    let bears = g.hand("Savannah Lions", P0);
    let bolt = g.hand("Lightning Bolt", P1);
    g.library("Forest", P0, 5);
    g.start();
    g.cast(P0, bears, &[]);
    g.resolve_top();
    assert_eq!(g.triggers().len(), 1, "test setup");
    g.cast(P1, bolt, &[obj(mentor)]);
    g.resolve_top();
    let before = g.hand_size(P0);
    g.resolve_top();
    if matches!(g.state.awaiting_action, Some(AwaitingAction::ResolutionChoice { .. })) {
        g.answer(ResolvedChoice::YesNoDecision(true));
    }
    println!("token={token}\n{}", g.log());
    g.hand_size(P0) - before
}

#[test]
fn control_a_dead_mentor_still_draws() { assert_eq!(cards_from_a_dead_mentor(false), 1); }

#[test]
fn a_dead_token_mentor_still_draws() { assert_eq!(cards_from_a_dead_mentor(true), 1, "CR 113.7a"); }

// ---------------------------------------------------------------------------
// CR 400.7 in what the audit did not try: every other ability of the pool
// that names its event's creature, or acts on a group its source can be in.
// ---------------------------------------------------------------------------

/// `who` kills `creature` with Doom Blade and `returner`'s Grimoire of the
/// Dead brings it back, with what is on the stack still waiting.
fn killed_and_returned(g: &mut Game, creature: ObjectId, blade: (PlayerId, ObjectId), grimoire: (PlayerId, ObjectId)) {
    let waiting = g.state.stack.len();
    g.cast(blade.0, blade.1, &[obj(creature)]);
    g.resolve_top();
    assert_eq!(g.zone(creature), Some(Zone::Graveyard), "test setup: killed\n{}", g.log());
    g.raise_the_dead(grimoire.0, grimoire.1);
    assert_eq!(g.zone(creature), Some(Zone::Battlefield), "test setup: returned\n{}", g.log());
    assert!(g.state.stack.len() >= waiting, "test setup: what waited still waits");
}

/// A Grimoire with its three study counters, and a Doom Blade with its mana.
fn grimoire_and_blade(g: &mut Game, returner: PlayerId, killer: PlayerId) -> ((PlayerId, ObjectId), (PlayerId, ObjectId)) {
    let grimoire = g.put("Grimoire of the Dead", returner);
    g.state.add_counters(grimoire, CounterType::Study, 3);
    g.lands("Swamp", killer, 2);
    let blade = g.hand("Doom Blade", killer);
    ((killer, blade), (returner, grimoire))
}

/// Ashmouth Hound: "it deals 1 damage to that creature".
#[test]
fn ashmouth_hound_deals_no_damage_to_a_creature_that_came_back() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let big = g.put("Kindercatch", P0);
    let hound = g.put("Ashmouth Hound", P1);
    let (blade, grimoire) = grimoire_and_blade(&mut g, P0, P1);
    g.start();
    g.attack(&[big]);
    g.block(&[(hound, big)]);
    assert_eq!(g.triggers().len(), 1, "test setup: the Hound triggered");
    killed_and_returned(&mut g, big, blade, grimoire);
    g.resolve_top();
    assert_eq!(g.state.get_object(big).unwrap().damage_marked, 0, "a new object (CR 400.7)\n{}", g.log());
}

/// Trepanation Blade: "the creature gets +1/+0 ... for each card revealed".
#[test]
fn trepanation_blade_does_not_strengthen_a_creature_that_came_back() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let bearer = g.put("Kindercatch", P0);
    let trepanation = g.put("Trepanation Blade", P0);
    g.state.get_object_mut(trepanation).unwrap().attached_to = Some(bearer);
    let (blade, grimoire) = grimoire_and_blade(&mut g, P0, P1);
    g.library("Doom Blade", P1, 3);
    g.start();
    g.attack(&[bearer]);
    assert_eq!(g.triggers().len(), 1, "test setup: the Blade triggered");
    killed_and_returned(&mut g, bearer, blade, grimoire);
    g.resolve_top();
    assert_eq!(g.state.get_player(P1).library_order.len(), 0, "the cards are revealed and milled all the same");
    assert_eq!(g.pt(bearer), (6, 6), "the creature that attacked is gone (CR 400.7)\n{}", g.log());
}

/// Balefire Dragon deals its damage to "each creature that player controls",
/// which the Dragon itself is, returned under that player's control.
#[test]
fn balefire_dragon_burns_itself_returned_under_the_damaged_player() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let dragon = g.put("Balefire Dragon", P0);
    let (blade, grimoire) = grimoire_and_blade(&mut g, P1, P1);
    g.start();
    g.attack(&[dragon]);
    g.advance_to(Step::CombatDamage);
    assert_eq!(g.triggers().len(), 1, "test setup: the Dragon triggered\n{}", g.log());
    killed_and_returned(&mut g, dragon, blade, grimoire);
    g.resolve_top();
    assert_eq!(g.zone(dragon), Some(Zone::Graveyard), "a creature that player controls\n{}", g.log());
}

/// Hamlet Captain pumps "other Humans you control", which a Captain that
/// has come back is.
#[test]
fn hamlet_captain_pumps_the_captain_that_came_back() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let captain = g.put("Hamlet Captain", P0);
    let (blade, grimoire) = grimoire_and_blade(&mut g, P0, P1);
    g.start();
    g.attack(&[captain]);
    assert_eq!(g.triggers().len(), 1, "test setup: the Captain triggered");
    let printed = g.pt(captain);
    killed_and_returned(&mut g, captain, blade, grimoire);
    g.resolve_top();
    assert_eq!(g.pt(captain), (printed.0 + 1, printed.1 + 1), "another Human (CR 400.7)\n{}", g.log());
}

/// Mikaeus puts a counter on "each other creature you control", which a
/// Mikaeus that has come back is. Mayor of Avabruck keeps the 0/0 alive.
#[test]
fn mikaeus_puts_a_counter_on_the_mikaeus_that_came_back() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let mikaeus = g.put("Mikaeus, the Lunarch", P0);
    g.state.add_counters(mikaeus, CounterType::PlusOnePlusOne, 3);
    let mayor = g.put("Mayor of Avabruck", P0);
    let (blade, grimoire) = grimoire_and_blade(&mut g, P0, P1);
    g.start();
    g.give_priority(P0);
    let each_other = g.legal().actions.iter().find(|a| matches!(a,
        Action::ActivateAbility { object_id, ability_index: 1, .. } if *object_id == mikaeus)).expect("offered").clone();
    g.act(P0, &each_other);
    killed_and_returned(&mut g, mikaeus, blade, grimoire);
    g.resolve_top();
    let counters = |id| g.state.get_counter_count(id, CounterType::PlusOnePlusOne);
    assert_eq!((counters(mikaeus), counters(mayor)), (1, 1), "each other creature (CR 400.7)\n{}", g.log());
}

/// And "put a +1/+1 counter on Mikaeus" puts none on it.
#[test]
fn mikaeus_puts_no_counter_on_itself_come_back() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let mikaeus = g.put("Mikaeus, the Lunarch", P0);
    g.state.add_counters(mikaeus, CounterType::PlusOnePlusOne, 3);
    g.put("Mayor of Avabruck", P0);
    let (blade, grimoire) = grimoire_and_blade(&mut g, P0, P1);
    g.start();
    g.activate(P0, mikaeus, &[]);
    killed_and_returned(&mut g, mikaeus, blade, grimoire);
    g.resolve_top();
    assert_eq!(g.state.get_counter_count(mikaeus, CounterType::PlusOnePlusOne), 0, "a new object (CR 400.7)\n{}", g.log());
}

/// Village Bell-Ringer untaps "all creatures you control", the Bell-Ringer
/// that has come back and been tapped among them.
#[test]
fn village_bell_ringer_untaps_the_bell_ringer_that_came_back() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let ringer = g.hand("Village Bell-Ringer", P0);
    g.lands("Plains", P0, 3);
    let (blade, grimoire) = grimoire_and_blade(&mut g, P0, P1);
    g.lands("Plains", P1, 2);
    let dread = g.hand("Feeling of Dread", P1);
    g.start();
    g.cast(P0, ringer, &[]);
    g.resolve_top();
    assert_eq!(g.triggers().len(), 1, "test setup: the Bell-Ringer triggered");
    killed_and_returned(&mut g, ringer, blade, grimoire);
    g.resolve_top();
    assert_eq!(g.triggers().len(), 1, "test setup: the returned Bell-Ringer's own trigger has resolved");
    g.cast(P1, dread, &[]);
    g.answer(ResolvedChoice::ChosenTargetSet(vec![obj(ringer)]));
    g.resolve_top();
    assert!(g.state.get_object(ringer).unwrap().tapped, "test setup: tapped\n{}", g.log());
    g.resolve_top();
    assert!(!g.state.get_object(ringer).unwrap().tapped, "one of all creatures you control\n{}", g.log());
}

/// Moldgraf Monstrosity returns two creature cards at random "from your
/// graveyard", where a Monstrosity that left it and came back is one.
#[test]
fn moldgraf_monstrosity_may_return_the_card_that_came_back() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let monstrosity = g.put("Moldgraf Monstrosity", P0);
    g.lands("Swamp", P1, 2);
    let blade = g.hand("Doom Blade", P1);
    g.lands("Island", P0, 2);
    let journey = g.hand("Memory's Journey", P0);
    let bell = g.put("Ghoulcaller's Bell", P0);
    g.start();
    g.cast(P1, blade, &[obj(monstrosity)]);
    g.resolve_top();
    assert_eq!(g.triggers().len(), 1, "test setup: the Monstrosity triggered");
    g.cast(P0, journey, &[Target::Player(P0)]);
    g.answer(ResolvedChoice::ChosenTargetSet(vec![obj(monstrosity)]));
    g.resolve_top();
    g.activate(P0, bell, &[]);
    g.resolve_top();
    assert_eq!((g.zone(monstrosity), g.state.stack.len()), (Some(Zone::Graveyard), 1), "test setup: milled\n{}", g.log());
    g.resolve_top();
    assert_eq!(g.zone(monstrosity), Some(Zone::Battlefield), "a creature card in your graveyard (CR 400.7)\n{}", g.log());
}

/// A token copy of Bitterheart Witch dies: the Curse goes onto the player
/// its ability targeted (CR 111.7, 113.7a).
#[test]
fn a_dead_token_bitterheart_witch_attaches_its_curse() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let card = g.put("Bitterheart Witch", P0);
    let witch = g.state.create_token_copy(card, P0, &g.reg);
    g.state.move_object(card, Zone::Exile, &g.reg);
    let curse = g.library("Curse of the Pierced Heart", P0, 1)[0];
    g.lands("Mountain", P1, 1);
    let bolt = g.hand("Lightning Bolt", P1);
    g.start();
    g.cast(P1, bolt, &[obj(witch)]);
    g.resolve_top();
    assert_eq!(g.zone(witch), None, "test setup: the token is gone");
    match g.prompt().1 {
        ResolutionChoiceKind::ChooseTarget { options, .. } if options.contains(&Target::Player(P1)) =>
            g.answer(ResolvedChoice::ChosenTarget(Some(Target::Player(P1)))),
        other => panic!("expected the target player to be asked for, got {other:?}"),
    }
    g.resolve_top();
    g.answer(ResolvedChoice::YesNoDecision(true));
    g.choose(curse);
    let there = g.state.get_object(curse).map(|o| (o.zone, o.attached_to_player));
    assert_eq!(there, Some((Zone::Battlefield, Some(P1))), "{}", g.log());
}

// ── What a permanent enters as a copy of (CR 616.1c, 707.5) ───────────────

/// An Essence of the Wild and an Evil Twin that is a copy of it, both p0's:
/// two permanents each of whose effects has p0's creatures enter as a copy
/// of it, one with the Twin's ability besides.
fn two_unlike_essences(g: &mut Game) -> (ObjectId, ObjectId) {
    let theirs = g.put("Essence of the Wild", P1);
    let twin = enters_as_copy_of(&mut g.state, &g.reg, "Evil Twin", P0, Some(theirs));
    let plain = g.put("Essence of the Wild", P0);
    (plain, twin)
}

/// Whether the permanent has the ability the Twin's copy effect gives.
fn has_the_twins_ability(g: &Game, id: ObjectId) -> bool {
    mtg_engine::view::GameView::for_player(&g.state, P0, &g.reg).battlefield.iter()
        .find(|p| p.object_id == id).is_some_and(|p| !p.granted_abilities.is_empty())
}

/// CR 616.1c, f, and Essence of the Wild's ruling: "If you control more than
/// one Essence of the Wild, creatures you control will enter as a copy of
/// the one whose copy effect you apply last." Where they differ that is
/// p0's to choose, for a card.
#[test]
fn which_of_two_unlike_essences_a_creature_enters_as_is_its_controllers_choice() {
    for take_the_twin in [false, true] {
        let mut g = Game::new(Step::PrecombatMain, P0);
        let (plain, twin) = two_unlike_essences(&mut g);
        g.lands("Forest", P0, 2);
        let bears = g.hand("Grizzly Bears", P0);
        g.start();
        g.cast(P0, bears, &[]);
        g.resolve_top();
        let (who, ResolutionChoiceKind::ChooseTarget { options, optional, .. }) = g.prompt() else { panic!("{}", g.log()) };
        assert_eq!((who, options, optional), (P0, vec![obj(twin), obj(plain)], false));
        assert_eq!(g.zone(bears), Some(Zone::Stack), "asked before it enters (CR 614.12a)");
        g.choose(if take_the_twin { twin } else { plain });
        assert_eq!((g.state.name_of(bears, &g.reg), g.pt(bears)), ("Essence of the Wild".into(), (6, 6)));
        assert_eq!(has_the_twins_ability(&g, bears), take_the_twin, "{}", g.log());
    }
}

/// The same for the two Spirits of one Midnight Haunting: one choice each.
#[test]
fn which_of_two_unlike_essences_is_chosen_for_each_token() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let (plain, twin) = two_unlike_essences(&mut g);
    g.lands("Plains", P0, 3);
    let haunting = g.hand("Midnight Haunting", P0);
    g.start();
    g.cast(P0, haunting, &[]);
    g.resolve_top();
    assert!(g.state.objects.values().all(|o| !o.is_token), "neither is there before both are chosen for");
    g.choose(twin);
    assert!(g.state.objects.values().all(|o| !o.is_token), "neither is there before both are chosen for");
    g.choose(plain);
    let tokens: Vec<ObjectId> = g.state.objects.values().filter(|o| o.is_token).map(|o| o.id).collect();
    assert_eq!(tokens.iter().map(|&t| (g.pt(t), has_the_twins_ability(&g, t))).collect::<Vec<_>>(),
        [((6, 6), true), ((6, 6), false)], "{}", g.log());
}

/// Two Essences that are alike are nothing to choose between.
#[test]
fn which_of_two_essences_alike_is_not_asked() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    g.put("Essence of the Wild", P0);
    g.put("Essence of the Wild", P0);
    g.lands("Forest", P0, 2);
    let bears = g.hand("Grizzly Bears", P0);
    g.start();
    g.cast(P0, bears, &[]);
    g.resolve_top();
    assert_eq!((g.zone(bears), g.pt(bears)), (Some(Zone::Battlefield), (6, 6)), "{}", g.log());
    assert!(!has_the_twins_ability(&g, bears));
}

/// A token that waits for the choice still enters as the effect that makes
/// it says: Army of the Damned's tapped, Geist of Saint Traft's Angel tapped
/// and attacking, to be exiled at end of combat.
#[test]
fn a_token_whose_entry_waits_still_enters_tapped_or_attacking() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let (_, twin) = two_unlike_essences(&mut g);
    g.lands("Swamp", P0, 10);
    let army = g.hand("Army of the Damned", P0);
    g.start();
    g.cast(P0, army, &[]);
    g.resolve_top();
    for _ in 0..13 {
        g.choose(twin);
    }
    let tokens: Vec<_> = g.state.objects.values().filter(|o| o.is_token).collect();
    assert_eq!(tokens.len(), 13);
    assert!(tokens.iter().all(|t| t.tapped && t.zone == Zone::Battlefield), "{}", g.log());

    let mut g = Game::new(Step::PrecombatMain, P0);
    let geist = g.put("Geist of Saint Traft", P0);
    let (_, twin) = two_unlike_essences(&mut g);
    g.start();
    g.advance_to(Step::DeclareAttackers);
    g.attack(&[geist]);
    g.resolve_top();
    g.choose(twin);
    let angel = g.state.objects.values().find(|o| o.is_token).expect("made").id;
    assert!(g.state.get_object(angel).unwrap().tapped);
    assert!(g.state.combat.as_ref().unwrap().attackers.contains_key(&angel), "{}", g.log());
    assert_eq!(g.pt(angel), (6, 6));
    g.advance_to(Step::PostcombatMain);
    assert!(g.state.get_object(angel).is_none(), "exiled at end of combat\n{}", g.log());
}

/// CR 707.5: the ability of the printed Evil Twin copied asks again; declined
/// then, what enters is a copy of the printed Evil Twin, a 0/0 but for the
/// Glorious Anthem, with the ability.
#[test]
fn an_evil_twin_copying_a_printed_evil_twin_may_stay_one() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    g.put("Glorious Anthem", P0);
    let first = enters_as_copy_of(&mut g.state, &g.reg, "Evil Twin", P0, None);
    let heron = g.put("Moon Heron", P1);
    g.lands("Island", P0, 2);
    g.lands("Swamp", P0, 2);
    let second = g.hand("Evil Twin", P0);
    g.start();
    g.cast(P0, second, &[]);
    g.resolve_top();
    let ResolutionChoiceKind::ChooseTarget { options, .. } = g.prompt().1 else { panic!() };
    assert_eq!(options, [obj(first), obj(heron)]);
    assert_eq!(g.zone(second), Some(Zone::Stack), "asked before it enters, and it is nowhere else yet (CR 614.12a)");
    g.choose(first);
    let ResolutionChoiceKind::ChooseTarget { options, .. } = g.prompt().1 else { panic!() };
    assert_eq!(options, [obj(heron)], "what it is already changes nothing");
    g.answer(ResolvedChoice::ChosenTarget(None));
    assert_eq!((g.state.name_of(second, &g.reg), g.pt(second)), ("Evil Twin".into(), (1, 1)), "{}", g.log());
    assert!(has_the_twins_ability(&g, second) && !has_the_twins_ability(&g, first));
}

/// Gutter Grime's ruling: "If Gutter Grime leaves the battlefield, the power
/// and toughness of each Ooze token it created will become 0", and one cast
/// again is another Gutter Grime (CR 400.7).
#[test]
fn an_ooze_is_not_the_size_of_the_grime_that_came_back() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    g.put("Glorious Anthem", P0);
    let grime = g.put("Gutter Grime", P0);
    let bears = g.put("Grizzly Bears", P0);
    let more = g.put("Grizzly Bears", P0);
    g.lands("Forest", P0, 5);
    g.lands("Mountain", P1, 4);
    g.lands("Plains", P1, 3);
    let bolts = [g.hand("Lightning Bolt", P1), g.hand("Lightning Bolt", P1)];
    g.start();
    g.give_priority(P1);
    g.cast(P1, bolts[0], &[obj(bears)]);
    g.resolve_top();
    g.resolve_top();
    let ooze = g.state.objects.values().find(|o| o.is_token).expect("made").id;
    assert_eq!(g.pt(ooze), (2, 2), "a slime counter and the Anthem\n{}", g.log());
    g.state.move_object(grime, Zone::Hand, &g.reg);
    assert_eq!(g.pt(ooze), (1, 1), "the Anthem alone");
    g.give_priority(P0);
    g.cast(P0, grime, &[]);
    g.resolve_top();
    g.give_priority(P1);
    g.cast(P1, bolts[1], &[obj(more)]);
    g.resolve_top();
    g.resolve_top();
    let second = g.state.objects.values().filter(|o| o.is_token).map(|o| o.id).find(|&i| i != ooze).expect("made");
    assert_eq!((g.pt(ooze), g.pt(second)), ((1, 1), (2, 2)), "{}", g.log());
}
