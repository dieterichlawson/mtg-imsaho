//! Games of the rules of a card's parts, the zones and the turn (sections
//! 200-514 of the Comprehensive Rules in force, November 6, 2026) that no
//! other test plays: each through the engine's own game loop, as in
//! `rules_in_force_1.rs`, and asserting what the rule says. The two of an
//! illegal declaration (508.1, 509.1) failed until the engine took such a
//! declaration back instead of mending it.

mod common;
use common::*;
use mtg_engine::actions::{Action, CombatPrompt, ResolvedChoice, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine::{self, Decklist, GameConfig, LegalActions};
use mtg_engine::state::{AwaitingAction, ResolutionChoiceKind, StackEntry};
use mtg_engine::types::*;
use mtg_engine::view::GameView;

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

    /// The blocks the defending player may make, as they are asked for them.
    fn legal_blocks_next(&mut self) -> std::collections::HashMap<ObjectId, Vec<ObjectId>> {
        self.advance_to(Step::DeclareBlockers);
        match self.legal().combat_prompt {
            Some(CombatPrompt::ChooseBlockers { legal_blocks, .. }) => legal_blocks,
            other => panic!("no block to declare: {other:?}"),
        }
    }

    fn zone(&self, id: ObjectId) -> Option<Zone> { self.state.get_object(id).map(|o| o.zone) }
    fn pt(&self, id: ObjectId) -> (i32, i32) {
        (self.state.effective_power(id, &self.reg).unwrap(), self.state.effective_toughness(id, &self.reg).unwrap())
    }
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


/// The game but for its log, to compare one moment with another.
fn but_for_the_log(state: &GameState) -> serde_json::Value {
    let mut state = state.clone();
    state.game_log.clear();
    serde_json::to_value(&state).expect("a game serializes")
}

impl Game {
    /// `who` answers the question they are asked with `action`, which the
    /// rules refuse: nothing of the game has changed, and it asks again.
    fn is_taken_back(&mut self, who: PlayerId, action: &Action, why: &str) {
        let before = but_for_the_log(&self.state);
        let mut asked = 0;
        engine::resume_game_loop(&mut self.state, &self.reg, |_, p, _| {
            assert_eq!(p, who);
            asked += 1;
            if asked == 1 { action.clone() } else { Action::AbandonGame }
        });
        assert_eq!(asked, 2, "{why}: the question is asked again");
        assert_eq!(but_for_the_log(&self.state), before, "{why}: {action:?} changed the game\n{}", self.log());
    }

    /// The active player's attack: these at the other player, these at a
    /// planeswalker of theirs.
    fn attack_with(&mut self, at_player: &[ObjectId], at_walkers: &[(ObjectId, ObjectId)]) {
        self.advance_to(Step::DeclareAttackers);
        let active = self.state.active_player;
        self.act(active, &declaration(self.state.opponent(active), at_player, at_walkers));
    }

    fn life(&self, who: PlayerId) -> i32 { self.state.get_player(who).life }
    fn is_attacking(&self, id: ObjectId) -> bool {
        self.state.combat.as_ref().is_some_and(|c| c.attackers.contains_key(&id))
    }
}

fn declaration(defender: PlayerId, at_player: &[ObjectId], at_walkers: &[(ObjectId, ObjectId)]) -> Action {
    Action::DeclareAttackers {
        attackers: at_player.iter().map(|&a| (a, defender)).collect(),
        planeswalker_attacks: at_walkers.to_vec(),
    }
}

// ----------------------------------------------- 508.1, 509.1: declarations

/// CR 508.1, 508.1d: "If at any point during the declaration of attackers,
/// the active player is unable to comply with any of the steps listed
/// below, the declaration is illegal; the game returns to the moment before
/// the declaration". Bloodcrazed Neonate attacks each combat if able: its
/// controller declares no attack, declares again, and may then send it at
/// Liliana of the Veil.
#[test]
fn an_attack_without_a_creature_that_must_is_taken_back_and_made_again() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let neonate = g.put("Bloodcrazed Neonate", P0);
    let liliana = g.put("Liliana of the Veil", P1);
    g.start();
    g.advance_to(Step::DeclareAttackers);
    g.is_taken_back(P0, &declaration(P1, &[], &[]), "nothing attacks and the Neonate must");
    g.act(P0, &declaration(P1, &[], &[(neonate, liliana)]));
    g.advance_to(Step::CombatDamage);
    assert_eq!(g.life(P1), 20, "the Neonate was sent at Liliana, not at p1");
    assert_eq!(counters_of(&g.state, liliana, CounterType::Loyalty), 1);
}

/// CR 508.1a-c: a declaration naming a creature that may not attack, or one
/// at what it may not attack, is illegal as a whole, the creature that may
/// among it: a creature tapped, come this turn, with defender or the other
/// player's; its own player, its own planeswalker, a creature; and one
/// creature sent at two.
#[test]
fn an_attack_the_rules_do_not_allow_is_taken_back_whole() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let bears = g.put("Grizzly Bears", P0);
    let tapped = g.put("Goblin Piker", P0);
    g.state.tap(tapped);
    let sick = g.put("Walking Corpse", P0);
    g.state.get_object_mut(sick).unwrap().summoning_sick = true;
    let scarecrow = g.put("One-Eyed Scarecrow", P0);
    let mine = g.put("Garruk Relentless", P0);
    let theirs = g.put("Liliana of the Veil", P1);
    let blocker = g.put("Savannah Lions", P1);
    g.start();
    g.advance_to(Step::DeclareAttackers);
    for (who, why) in [(tapped, "a tapped creature"), (sick, "one that came this turn"),
        (scarecrow, "one with defender"), (blocker, "the other player's"), (theirs, "a planeswalker")]
    {
        g.is_taken_back(P0, &declaration(P1, &[bears, who], &[]), why);
    }
    g.is_taken_back(P0, &declaration(P0, &[bears], &[]), "at its own controller");
    g.is_taken_back(P0, &declaration(P1, &[], &[(bears, mine)]), "at its controller's planeswalker");
    g.is_taken_back(P0, &declaration(P1, &[], &[(bears, blocker)]), "at a creature");
    g.is_taken_back(P0, &declaration(P1, &[bears], &[(bears, theirs)]), "at two");
    g.act(P0, &declaration(P1, &[bears], &[]));
    assert!(g.is_attacking(bears));
}

/// CR 509.1, 509.1b: Terror of Kruin Pass has menace, so one creature
/// blocking it is an illegal declaration: "the game returns to the moment
/// before the declaration", and that creature may block the Bears instead.
#[test]
fn a_block_by_one_creature_of_one_with_menace_is_taken_back_and_made_again() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let terror = g.put("Kruin Outlaw", P0);
    g.state.get_object_mut(terror).unwrap().is_transformed = true;
    let bears = g.put("Grizzly Bears", P0);
    let crab = g.put("Fortress Crab", P1);
    g.start();
    g.attack(&[terror, bears]);
    g.advance_to(Step::DeclareBlockers);
    g.is_taken_back(P1, &Action::DeclareBlockers { assignments: vec![(crab, terror)] }, "one blocker for menace");
    g.act(P1, &Action::DeclareBlockers { assignments: vec![(crab, bears)] });
    g.advance_to(Step::EndCombat);
    assert_eq!(g.life(P1), 14, "the Terror's 3, twice, and nothing of the Bears'");
    assert_eq!(g.state.get_object(crab).unwrap().damage_marked, 2);
}

/// CR 509.1a-b: a declaration of blocks with one that may not be among it
/// is illegal as a whole: a tapped creature, one that cannot block, one on
/// the ground of a flyer, the attacker's own controller's creature, a
/// creature that is not attacking, and one creature of two attackers.
#[test]
fn a_block_the_rules_do_not_allow_is_taken_back_whole() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let bears = g.put("Grizzly Bears", P0);
    let heron = g.put("Moon Heron", P0);
    let home = g.put("Goblin Piker", P0);
    let crab = g.put("Fortress Crab", P1);
    let tapped = g.put("Savannah Lions", P1);
    g.state.tap(tapped);
    let interloper = g.put("Vampire Interloper", P1);
    g.start();
    g.attack(&[bears, heron]);
    g.advance_to(Step::DeclareBlockers);
    for (pair, why) in [((tapped, bears), "a tapped creature"), ((interloper, bears), "one that can't block"),
        ((crab, heron), "one creature of two attackers, one of them with flying"),
        ((home, bears), "the attacker's controller's"), ((interloper, home), "a creature that does not attack")]
    {
        g.is_taken_back(P1, &Action::DeclareBlockers { assignments: vec![(crab, bears), pair] }, why);
    }
    g.act(P1, &Action::DeclareBlockers { assignments: vec![(crab, bears)] });
    g.advance_to(Step::CombatDamage);
    assert_eq!(g.life(P1), 17, "the Heron's 3");
}

/// CR 508.1a-d: every attack two creatures can be declared in, legal or
/// not, on every board of two creatures that may attack, must, or may not
/// (tapped, or with defender): each named not at all, at the other player,
/// at their planeswalker, at both, at its own controller or at a creature.
/// The attack stands exactly as declared if each creature named may attack
/// what it is named at and each that must attack is named; if not, it is
/// taken back whole.
#[test]
fn every_attack_of_two_creatures_stands_whole_or_is_taken_back_whole() {
    // The name, whether it is tapped, whether it may attack and must.
    const CREATURES: [(&str, bool, bool, bool); 5] = [
        ("Grizzly Bears", false, true, false), ("Grizzly Bears", true, false, false),
        ("Bloodcrazed Neonate", false, true, true), ("Bloodcrazed Neonate", true, false, false),
        ("One-Eyed Scarecrow", false, false, false),
    ];
    let (mut stand, mut taken_back) = (0, 0);
    for one in 0..CREATURES.len() {
        for other in one..CREATURES.len() {
            let mut g = Game::new(Step::PrecombatMain, P0);
            let kinds = [CREATURES[one], CREATURES[other]];
            let creatures = kinds.map(|(name, tapped, ..)| {
                let id = g.put(name, P0);
                g.state.get_object_mut(id).unwrap().tapped = tapped;
                id
            });
            let liliana = g.put("Liliana of the Veil", P1);
            let theirs = g.put("Savannah Lions", P1);
            g.start();
            g.advance_to(Step::DeclareAttackers);
            let asked = g.state.clone();
            for sent in 0..36 {
                let sent = [sent % 6, sent / 6];
                let (mut attackers, mut walkers) = (vec![], vec![]);
                for (id, at) in creatures.into_iter().zip(sent) {
                    if at == 1 || at == 3 { attackers.push((id, P1)); }
                    if at == 2 || at == 3 { walkers.push((id, liliana)); }
                    if at == 4 { attackers.push((id, P0)); }
                    if at == 5 { walkers.push((id, theirs)); }
                }
                let legal = kinds.iter().zip(sent).all(|(&(_, _, may, must), at)| match at {
                    0 => !must,
                    1 | 2 => may,
                    _ => false,
                });
                let attack = Action::DeclareAttackers { attackers, planeswalker_attacks: walkers.clone() };
                g.state = asked.clone();
                if !legal {
                    g.is_taken_back(P0, &attack, "an attack the rules do not allow");
                    taken_back += 1;
                    continue;
                }
                g.act(P0, &attack);
                assert!(g.state.awaiting_action.is_none(), "{attack:?} is asked for again");
                let declared = sent.map(|at| at != 0);
                assert_eq!(creatures.map(|id| g.is_attacking(id)), declared, "{attack:?}");
                let at_walkers: Vec<(ObjectId, ObjectId)> = g.state.combat.as_ref()
                    .map(|c| c.planeswalker_defenders.iter().map(|(&a, &w)| (a, w)).collect()).unwrap_or_default();
                assert_eq!(at_walkers, walkers, "{attack:?}");
                stand += 1;
            }
        }
    }
    println!("{stand} attacks stand and {taken_back} are taken back");
    assert_eq!(stand + taken_back, 15 * 36);
}

/// CR 509.1a-b: every block two creatures can be declared in, legal or not,
/// of every two attackers on the ground, with flying, with menace or that
/// can't be blocked, by every two of a creature on the ground, one with
/// flying, one tapped and one that can't block: each named not at all, as
/// blocking the one attacker, the other, or both. The blocks stand exactly
/// as declared if each creature named may block the one attacker it is
/// named at and two block each that has menace and is blocked; if not, they
/// are taken back whole.
#[test]
fn every_block_by_two_creatures_stands_whole_or_is_taken_back_whole() {
    const ATTACKERS: [&str; 4] = ["Grizzly Bears", "Moon Heron", "Kruin Outlaw", "Invisible Stalker"];
    const BLOCKERS: [(&str, bool); 4] =
        [("Fortress Crab", false), ("Moon Heron", false), ("Fortress Crab", true), ("Vampire Interloper", false)];
    let (mut stand, mut taken_back) = (0, 0);
    for a in 0..16 {
        for b in 0..16 {
            let (on, by) = ([a % 4, a / 4], [b % 4, b / 4]);
            if on[0] > on[1] || by[0] > by[1] { continue; }
            let mut g = Game::new(Step::PrecombatMain, P0);
            let attackers = on.map(|k| {
                let id = g.put(ATTACKERS[k], P0);
                // Terror of Kruin Pass, the back face: it has menace.
                g.state.get_object_mut(id).unwrap().is_transformed = k == 2;
                id
            });
            let blockers = by.map(|k| {
                let id = g.put(BLOCKERS[k].0, P1);
                g.state.get_object_mut(id).unwrap().tapped = BLOCKERS[k].1;
                id
            });
            g.start();
            g.attack(&attackers);
            g.advance_to(Step::DeclareBlockers);
            let asked = g.state.clone();
            for named in 0..16 {
                let named = [named % 4, named / 4];
                let assignments: Vec<(ObjectId, ObjectId)> = (0..2).flat_map(|b| (0..2).map(move |a| (b, a)))
                    .filter(|&(b, a)| named[b] >> a & 1 == 1)
                    .map(|(b, a)| (blockers[b], attackers[a])).collect();
                let blocked_by = |a: usize| (0..2).filter(|&b| named[b] >> a & 1 == 1).count();
                let legal = (0..2).all(|b| named[b] != 3)
                    && (0..2).all(|b| (0..2).filter(|&a| named[b] >> a & 1 == 1).all(|a| match (on[a], by[b]) {
                        (3, _) | (_, 2 | 3) => false,
                        (1, by) => by == 1,
                        _ => true,
                    }))
                    && (0..2).all(|a| on[a] != 2 || blocked_by(a) != 1);
                let blocks = Action::DeclareBlockers { assignments: assignments.clone() };
                g.state = asked.clone();
                if !legal {
                    g.is_taken_back(P1, &blocks, "blocks the rules do not allow");
                    taken_back += 1;
                    continue;
                }
                g.act(P1, &blocks);
                assert!(g.state.awaiting_action.is_none(), "{blocks:?} is asked for again");
                let mut made: Vec<(ObjectId, ObjectId)> = g.state.combat.as_ref().unwrap().blocker_assignments.iter()
                    .flat_map(|(&a, blockers)| blockers.iter().map(move |&b| (b, a))).collect();
                made.sort_unstable();
                assert_eq!(made, assignments, "{blocks:?}");
                stand += 1;
            }
        }
    }
    println!("{stand} declarations of blocks stand and {taken_back} are taken back");
    assert_eq!(stand + taken_back, 10 * 10 * 16);
}

// ----------------------------------------------- 506.4: removed from combat

/// CR 506.4: "A permanent is removed from combat [...] if its controller
/// [...] changes". Olivia Voldaren's controller takes the Vampire that is
/// attacking them: it deals no combat damage.
#[test]
fn an_attacker_that_changes_controller_in_combat_deals_no_damage() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let patrician = g.put("Markov Patrician", P0);
    let bears = g.put("Grizzly Bears", P0);
    let olivia = g.put("Olivia Voldaren", P1);
    g.lands("Swamp", P1, 5);
    g.start();
    g.attack(&[patrician, bears]);
    g.give_priority(P1);
    let take = g.legal().actions.iter().find(|a| matches!(a, Action::ActivateAbility { object_id, ability_index: 1, targets, .. }
        if *object_id == olivia && targets.as_slice() == [obj(patrician)])).expect("Olivia's second ability").clone();
    g.act(P1, &take);
    g.resolve_top();
    assert_eq!(g.state.get_object(patrician).unwrap().controller, P1);
    assert!(!g.is_attacking(patrician) && g.is_attacking(bears));
    g.advance_to(Step::EndCombat);
    assert_eq!((g.life(P0), g.life(P1)), (20, 18), "the Bears' 2 alone, and no lifelink");
}

/// The same of a blocker: Olivia's controller, attacking, takes the Vampire
/// that blocks. It deals no damage and is dealt none, and the attacker is
/// blocked still (CR 509.1h).
#[test]
fn a_blocker_that_changes_controller_in_combat_deals_no_damage() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let bears = g.put("Grizzly Bears", P0);
    let olivia = g.put("Olivia Voldaren", P0);
    g.lands("Swamp", P0, 5);
    let patrician = g.put("Markov Patrician", P1);
    g.start();
    g.attack(&[bears]);
    g.block(&[(patrician, bears)]);
    let take = g.legal().actions.iter().find(|a| matches!(a, Action::ActivateAbility { object_id, ability_index: 1, targets, .. }
        if *object_id == olivia && targets.as_slice() == [obj(patrician)])).expect("Olivia's second ability").clone();
    g.act(P0, &take);
    g.resolve_top();
    assert_eq!(g.state.get_object(patrician).unwrap().controller, P0);
    g.advance_to(Step::EndCombat);
    assert_eq!((g.life(P0), g.life(P1)), (20, 20));
    assert_eq!((g.zone(bears), g.zone(patrician)), (Some(Zone::Battlefield), Some(Zone::Battlefield)));
}

// ---------------------------------- 506.4a: what would have kept it from it

/// CR 506.4a: "Once a creature has been declared as an attacking or blocking
/// creature, spells or abilities that would have kept that creature from
/// attacking or blocking don't remove the creature from combat." Villagers
/// of Estwald wears Bonds of Faith, attacks as a Human, and is a Werewolf
/// that "can't attack or block" once Moonmist resolves.
#[test]
fn an_attacker_that_could_attack_no_more_attacks_on() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let villagers = g.put("Villagers of Estwald", P0);
    g.put("Goblin Piker", P0);
    let bonds = g.put("Bonds of Faith", P1);
    g.state.get_object_mut(bonds).unwrap().attached_to = Some(villagers);
    g.lands("Forest", P0, 2);
    let moonmist = g.hand("Moonmist", P0);
    for p in [P0, P1] { g.library("Forest", p, 3); }
    g.start();
    assert_eq!(g.pt(villagers), (4, 5));
    g.attack(&[villagers]);
    g.cast(P0, moonmist, &[]);
    g.resolve_top();
    assert_eq!(g.pt(villagers), (4, 6), "a Werewolf now, and the Bonds give it nothing");
    assert!(g.is_attacking(villagers));
    g.advance_to(Step::EndCombat);
    assert_eq!(g.life(P1), 16, "its 4 were dealt");
    // And it could not attack: next turn but one it is not among those that may.
    g.next_main();
    g.next_main();
    g.advance_to(Step::DeclareAttackers);
    match g.legal().combat_prompt {
        Some(CombatPrompt::ChooseAttackers { eligible, .. }) => assert!(!eligible.contains(&villagers)),
        other => panic!("{other:?}"),
    }
}

/// The same of a blocker with the same Aura: it blocks on and deals its 4,
/// and the attacker, no Werewolf, deals none for Moonmist.
#[test]
fn a_blocker_that_could_block_no_more_blocks_on() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let tusker = g.put("Kalonian Tusker", P0);
    let villagers = g.put("Villagers of Estwald", P1);
    let bonds = g.put("Bonds of Faith", P0);
    g.state.get_object_mut(bonds).unwrap().attached_to = Some(villagers);
    g.lands("Forest", P1, 2);
    let moonmist = g.hand("Moonmist", P1);
    g.start();
    g.attack(&[tusker]);
    g.block(&[(villagers, tusker)]);
    g.cast(P1, moonmist, &[]);
    g.resolve_top();
    assert_eq!(g.pt(villagers), (4, 6));
    g.advance_to(Step::EndCombat);
    assert_eq!(g.zone(tusker), Some(Zone::Graveyard), "the Howlpack dealt it 4");
    assert_eq!(g.state.get_object(villagers).unwrap().damage_marked, 0);
    assert_eq!(g.life(P1), 20);
}

/// CR 506.4a, 509.1b: an attacker that gets menace after one creature has
/// blocked it is blocked by it still. Moonmist turns Kruin Outlaw into
/// Terror of Kruin Pass, whose controller's Werewolves have menace.
#[test]
fn a_single_blocker_of_what_has_menace_since_blocks_on() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let howlpack = g.put("Villagers of Estwald", P0);
    g.state.get_object_mut(howlpack).unwrap().is_transformed = true;
    let outlaw = g.put("Kruin Outlaw", P0);
    g.lands("Forest", P0, 2);
    let moonmist = g.hand("Moonmist", P0);
    let crab = g.put("Fortress Crab", P1);
    g.start();
    g.attack(&[howlpack]);
    g.block(&[(crab, howlpack)]);
    g.cast(P0, moonmist, &[]);
    g.resolve_top();
    assert!(g.state.get_object(outlaw).unwrap().is_transformed);
    assert!(g.state.has_keyword(howlpack, Keyword::Menace, &g.reg));
    g.advance_to(Step::CombatDamage);
    assert_eq!(g.life(P1), 20, "the Howlpack is blocked");
    assert_eq!(g.state.get_object(crab).unwrap().damage_marked, 4);
}

// ----------------------------------------------- 506.4b: tapped or untapped

/// CR 506.4b: "Tapping or untapping a creature that's already been declared
/// as an attacker or blocker doesn't remove it from combat and doesn't
/// prevent its combat damage." Feeling of Dread taps the two blockers,
/// Village Bell-Ringer untaps the two attackers, and all four deal theirs;
/// or neither, or one of the two: the damage is the same each time.
#[test]
fn creatures_tapped_or_untapped_in_combat_deal_their_damage() {
    let mut games = 0;
    for (taps, untaps) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut g = Game::new(Step::PrecombatMain, P0);
        let tusker = g.put("Kalonian Tusker", P0);
        let bears = g.put("Grizzly Bears", P0);
        g.lands("Plains", P0, 6);
        let dread = g.hand("Feeling of Dread", P0);
        let ringer = g.hand("Village Bell-Ringer", P0);
        let piker = g.put("Goblin Piker", P1);
        let lions = g.put("Savannah Lions", P1);
        g.start();
        g.attack(&[tusker, bears]);
        g.block(&[(piker, tusker), (lions, tusker)]);
        if taps {
            g.cast(P0, dread, &[]);
            g.answer(ResolvedChoice::ChosenTargetSet(vec![obj(piker), obj(lions)]));
            g.resolve_top();
        }
        if untaps {
            g.cast(P0, ringer, &[]);
            g.resolve_top();
            g.resolve_top();
        }
        for (id, tapped) in [(tusker, !untaps), (bears, !untaps), (piker, taps), (lions, taps)] {
            assert_eq!(g.state.get_object(id).unwrap().tapped, tapped, "set up: {}", g.state.obj_name(id));
        }
        while g.state.step == Step::DeclareBlockers && g.state.awaiting_action.is_none() { g.pass(); }
        let ResolutionChoiceKind::AssignCombatDamage { options, min: 0, max: 3, .. } = g.prompt().1 else {
            panic!("the Tusker's 3 are to be divided: {:?}", g.state.awaiting_action)
        };
        g.answer(ResolvedChoice::ChosenIndex(1, options[1].clone()));
        assert_eq!(g.state.step, Step::CombatDamage);
        assert_eq!(g.life(P1), 18, "the Bears are unblocked: taps {taps}, untaps {untaps}");
        assert_eq!(g.zone(tusker), Some(Zone::Graveyard), "dealt 2 by each blocker: taps {taps}, untaps {untaps}");
        assert_eq!((g.zone(piker), g.zone(lions)), (Some(Zone::Graveyard), Some(Zone::Graveyard)));
        games += 1;
    }
    println!("{games} combats");
}

/// The same of every attacker of four kinds, with first strike or not and
/// more or less power than its blocker's toughness, unblocked or blocked by
/// one of three: each of the two tapped or not once blocks are declared, the
/// combat ends as it does with neither touched.
#[test]
fn whatever_is_tapped_in_combat_it_ends_the_same() {
    let mut combats = 0;
    for attacker in ["Grizzly Bears", "Elite Inquisitor", "Fortress Crab", "Vampire Interloper"] {
        for blocker in [None, Some("Fortress Crab"), Some("Moon Heron"), Some("Elite Inquisitor")] {
            let mut g = Game::new(Step::PrecombatMain, P0);
            let attacking = g.put(attacker, P0);
            let blocking = blocker.map(|name| g.put(name, P1));
            g.start();
            g.attack(&[attacking]);
            let may = g.legal_blocks_next();
            let stands = blocking.is_some_and(|b| may.get(&b).is_some_and(|l| l.contains(&attacking)));
            g.block(&if stands { vec![(blocking.unwrap(), attacking)] } else { vec![] });
            let declared = g.state.clone();
            let mut ends: Option<serde_json::Value> = None;
            for (one, other) in [(true, false), (false, false), (true, true), (false, true)] {
                g.state = declared.clone();
                g.state.get_object_mut(attacking).unwrap().tapped = one;
                if let Some(b) = blocking { g.state.get_object_mut(b).unwrap().tapped = other; }
                g.advance_to(Step::EndCombat);
                for id in [Some(attacking), blocking].into_iter().flatten() {
                    g.state.get_object_mut(id).unwrap().tapped = false;
                }
                let end = but_for_the_log(&g.state);
                assert_eq!(*ends.get_or_insert_with(|| end.clone()), end,
                    "{attacker} and {blocker:?}, tapped {one} and {other}");
                combats += 1;
            }
        }
    }
    println!("{combats} combats");
    assert_eq!(combats, 64);
}

// ----------------------------------------- 508.5: whose the attacked are

/// CR 508.5: "the defending player it's referring to is [...] the controller
/// of the planeswalker that creature is attacking". Trepanation Blade's
/// creature is sent at Liliana: p1 reveals and mills; and Grimgrin's, sent
/// at her, destroys a creature p1 controls.
#[test]
fn the_defending_player_is_the_attacked_planeswalkers_controller() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let bears = g.put("Grizzly Bears", P0);
    let blade = g.put("Trepanation Blade", P0);
    g.state.get_object_mut(blade).unwrap().attached_to = Some(bears);
    let grimgrin = g.put("Grimgrin, Corpse-Born", P0);
    let liliana = g.put("Liliana of the Veil", P1);
    let lions = g.put("Savannah Lions", P1);
    let top = [g.library("Divination", P1, 1)[0], g.library("Forest", P1, 1)[0], g.library("Island", P1, 1)[0]];
    g.library("Forest", P0, 3);
    g.start();
    g.attack_with(&[], &[(bears, liliana), (grimgrin, liliana)]);
    for _ in 0..4 {
        if g.state.awaiting_action.is_some() {
            let answer = match g.prompt().1 {
                ResolutionChoiceKind::ChooseTriggerOrder { options, .. } => ResolvedChoice::ChosenIndex(0, options[0].clone()),
                ResolutionChoiceKind::ChooseTarget { options, .. } => {
                    assert_eq!(options, vec![obj(lions)], "a creature p1 controls");
                    ResolvedChoice::ChosenTarget(Some(obj(lions)))
                }
                other => panic!("{other:?}"),
            };
            g.answer(answer);
        } else if !g.state.stack.is_empty() {
            g.resolve_top();
        }
    }
    assert!(g.state.stack.is_empty() && g.state.awaiting_action.is_none(), "{:?}\n{}", g.state.awaiting_action, g.log());
    assert_eq!(top.map(|id| g.zone(id)), [Some(Zone::Graveyard), Some(Zone::Graveyard), Some(Zone::Library)],
        "p1's library down to the first land");
    assert_eq!(g.state.objects_in_zone(Zone::Library, P0).len(), 3);
    assert_eq!(g.pt(bears), (4, 2), "one for each of the two cards");
    assert_eq!(g.zone(lions), Some(Zone::Graveyard));
}

// ---------------------------------- 509.3f: what it is as blocks are declared

/// CR 509.3f: Wooden Stake's "becomes blocked by a Vampire" triggers only if
/// the blocker is one as blockers are declared, and not if Olivia Voldaren
/// makes it one later in the combat.
#[test]
fn a_blocker_made_a_vampire_after_blocks_sets_off_no_stake() {
    for bitten_first in [false, true] {
        let mut g = Game::new(Step::PrecombatMain, P0);
        let bears = g.put("Grizzly Bears", P0);
        let stake = g.put("Wooden Stake", P0);
        g.state.get_object_mut(stake).unwrap().attached_to = Some(bears);
        let olivia = g.put("Olivia Voldaren", P0);
        g.lands("Mountain", P0, 2);
        let crab = g.put("Fortress Crab", P1);
        g.start();
        if bitten_first {
            g.activate(P0, olivia, &[obj(crab)]);
            g.resolve_top();
        }
        g.attack(&[bears]);
        g.block(&[(crab, bears)]);
        if !bitten_first {
            assert!(g.state.stack.is_empty(), "a Crab is no Vampire");
            g.activate(P0, olivia, &[obj(crab)]);
            g.resolve_top();
        }
        assert!(g.state.has_subtype(crab, "Vampire", &g.reg), "set up");
        g.advance_to(Step::EndCombat);
        assert_eq!(g.zone(crab), Some(if bitten_first { Zone::Graveyard } else { Zone::Battlefield }));
    }
}

// ------------------------------------------ 513.2: the step does not back up

/// CR 513.2: "that ability won't trigger until the next turn's end step. In
/// other words, the step doesn't 'back up'". Moonmist in p0's end step turns
/// Mayor of Avabruck into Howlpack Alpha: no Wolf that turn, none in p1's
/// (it says "your end step"), and one in p0's next.
#[test]
fn an_end_step_ability_that_came_in_the_end_step_waits_for_the_next() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let mayor = g.put("Mayor of Avabruck", P0);
    g.lands("Forest", P0, 2);
    let moonmist = g.hand("Moonmist", P0);
    for p in [P0, P1] { g.library("Forest", p, 5); }
    g.start();
    g.advance_to(Step::EndStep);
    g.cast(P0, moonmist, &[]);
    g.resolve_top();
    assert!(g.state.get_object(mayor).unwrap().is_transformed);
    assert!(g.state.stack.is_empty());
    let mut wolves = vec![];
    for _ in 0..2 {
        g.next_main();
        wolves.push(g.named("Wolf Token", P0).len() + g.named("Wolf", P0).len());
    }
    assert_eq!(wolves, vec![0, 0], "none as p0's turn ended, none in p1's");
    g.advance_to(Step::EndStep);
    assert_eq!(g.triggers().iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![mayor]);
    g.resolve_top();
    assert_eq!(g.named("Wolf Token", P0).len() + g.named("Wolf", P0).len(), 1);
}

// -------------------------------------------- 500.5: mana as a step ends

/// CR 500.5: as a step or phase ends, "any unspent mana left in a player's
/// mana pool empties." In each step a player has priority in, each kind of
/// mana alone and all of them together, in either player's pool and in both:
/// it is there until both players have passed, and gone from both pools in
/// the next step. After the end step that is the cleanup step, where the
/// active player is asked for the ninth card of their hand (514.1).
#[test]
fn mana_left_in_a_pool_is_gone_as_each_step_ends() {
    const KINDS: [ManaType; 6] =
        [ManaType::White, ManaType::Blue, ManaType::Black, ManaType::Red, ManaType::Green, ManaType::Colorless];
    const STEPS: [Step; 10] = [Step::Upkeep, Step::Draw, Step::PrecombatMain, Step::BeginCombat, Step::DeclareAttackers,
        Step::DeclareBlockers, Step::CombatDamage, Step::EndCombat, Step::PostcombatMain, Step::EndStep];
    let mut g = Game::new(Step::Upkeep, P0);
    let bears = g.put("Grizzly Bears", P0);
    for p in [P0, P1] { g.library("Forest", p, 3); }
    for _ in 0..8 { g.hand("Dearly Departed", P0); }
    g.start();
    let mut pools = 0;
    for step in STEPS {
        match step {
            Step::DeclareAttackers => g.attack(&[bears]),
            Step::DeclareBlockers => g.block(&[]),
            _ => g.advance_to(step),
        }
        let begun = g.state.clone();
        for kinds in (0..7).map(|k| if k < 6 { &KINDS[k..=k] } else { &KINDS[..] }) {
            for whose in [&[P0][..], &[P1], &[P0, P1]] {
                g.state = begun.clone();
                for &p in whose {
                    for (n, &kind) in (1..).zip(kinds) { g.state.get_player_mut(p).mana_pool.add(kind, n); }
                }
                let held = |g: &Game| [P0, P1].map(|p| g.state.get_player(p).mana_pool.mana.values().sum::<u32>());
                let all = (1..).zip(kinds).map(|(n, _)| n).sum::<u32>();
                let left = [P0, P1].map(|p| if whose.contains(&p) { all } else { 0 });
                g.pass();
                assert_eq!((g.state.step, held(&g)), (step, left), "one player has passed");
                g.pass();
                assert_ne!(g.state.step, step);
                if step == Step::EndStep { assert_eq!((g.state.step, g.state.awaiting_action.is_some()), (Step::Cleanup, true)); }
                assert_eq!(held(&g), [0, 0], "{kinds:?} of {whose:?} as {step:?} ends");
                pools += 1;
            }
        }
        g.state = begun;
    }
    println!("{pools} pools");
    assert_eq!(pools, 10 * 7 * 3);
}

// ---------------------------------------- 514.3a: priority in a cleanup step

/// CR 514.3a: at the cleanup step, "if any state-based actions would be
/// performed and/or any triggered abilities are waiting to be put onto the
/// stack", they are, "then the active player gets priority", and once both
/// pass with the stack empty "another cleanup step begins".
/// Ranger's Guile keeps the Lions alive under Curse of Death's Hold until
/// the turn's end; they die as it ends (514.2), and Falkenrath Noble's
/// ability is put on the stack. In that window p0 flashes back Think Twice
/// with seven cards in hand, and p1 has Moment of Heroism on the Noble: the
/// second cleanup step has p0 discard one (514.1) and ends the Moment.
#[test]
fn a_creature_that_dies_in_the_cleanup_step_gives_priority_and_a_second_cleanup_step() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let curse = g.hand("Curse of Death's Hold", P0);
    for _ in 0..7 { g.hand("Forest", P0); }
    let think = g.graveyard("Think Twice", P0);
    g.lands("Swamp", P0, 5);
    g.lands("Island", P0, 3);
    let lions = g.put("Savannah Lions", P1);
    let noble = g.put("Falkenrath Noble", P1);
    let guile = g.hand("Ranger's Guile", P1);
    let moment = g.hand("Moment of Heroism", P1);
    g.lands("Forest", P1, 1);
    g.lands("Plains", P1, 2);
    for p in [P0, P1] { g.library("Forest", p, 5); }
    g.start();
    g.cast(P0, curse, &[Target::Player(P1)]);
    g.cast(P1, guile, &[obj(lions)]);
    g.resolve_top();
    g.resolve_top();
    assert_eq!((g.pt(lions), g.pt(noble)), ((2, 1), (1, 1)));

    g.advance_to(Step::Cleanup);
    assert_eq!((g.state.turn_number, g.state.active_player), (1, P0));
    assert_eq!(g.zone(lions), Some(Zone::Graveyard), "the Guile has ended");
    assert_eq!(g.prompt().0, P1, "the Noble's ability is put on the stack: its target");
    g.answer(ResolvedChoice::ChosenTarget(Some(Target::Player(P0))));
    assert_eq!(g.triggers().iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![noble]);
    assert_eq!(g.holder(), P0, "the active player gets priority");
    g.resolve_top();
    assert_eq!((g.state.step, g.life(P0), g.life(P1)), (Step::Cleanup, 19, 21));

    let hand = |g: &Game| g.state.objects.values().filter(|o| o.zone == Zone::Hand && o.owner == P0).map(|o| o.id).collect::<Vec<_>>();
    assert_eq!(hand(&g).len(), 7);
    g.cast(P0, think, &[]);
    g.resolve_top();
    g.cast(P1, moment, &[obj(noble)]);
    g.resolve_top();
    assert_eq!((hand(&g).len(), g.pt(noble)), (8, (3, 3)));
    g.pass();
    g.pass();

    assert_eq!((g.state.turn_number, g.state.step), (1, Step::Cleanup), "another cleanup step");
    assert!(matches!(g.state.awaiting_action, Some(AwaitingAction::DiscardToHandSize { player: P0, .. })),
        "{:?}", g.state.awaiting_action);
    let discarded = hand(&g)[0];
    g.act(P0, &Action::DiscardCards { cards: vec![discarded] });
    assert_eq!((g.state.turn_number, g.state.active_player, g.state.step), (2, P1, Step::Upkeep),
        "nobody has priority in the second");
    assert_eq!((hand(&g).len(), g.pt(noble)), (7, (1, 1)), "the Moment ended in the second");
}

// ------------------------------- 205.4b: a supertype outlasts another type

/// CR 205.4b: "Changing an object's card types or subtypes won't change its
/// supertypes." Olivia Voldaren makes Geist of Saint Traft a Vampire in
/// addition to its other types; it is legendary still, and beside a copy of
/// it the legend rule (704.5j) has its controller keep one. The same of the
/// Bears, which are not legendary, and two stay.
#[test]
fn a_legend_given_a_creature_type_is_a_legend_still() {
    for (name, legend) in [("Geist of Saint Traft", true), ("Grizzly Bears", false)] {
        let mut g = Game::new(Step::PrecombatMain, P0);
        let bitten = g.put(name, P0);
        let olivia = g.put("Olivia Voldaren", P0);
        g.lands("Mountain", P0, 2);
        g.lands("Island", P0, 3);
        let counterpart = g.hand("Cackling Counterpart", P0);
        g.start();
        g.activate(P0, olivia, &[obj(bitten)]);
        g.resolve_top();
        assert!(g.state.has_subtype(bitten, "Vampire", &g.reg));
        g.cast(P0, counterpart, &[obj(bitten)]);
        g.resolve_top();
        let both = g.named(name, P0);
        assert_eq!(both.len(), 2, "{}", g.log());
        let copy = *both.iter().find(|&&id| id != bitten).unwrap();
        assert!(!g.state.has_subtype(copy, "Vampire", &g.reg), "what Olivia gave is not copied (707.2)");
        if legend {
            g.choose(copy);
            assert_eq!((g.zone(bitten), g.named(name, P0)), (Some(Zone::Graveyard), vec![copy]));
        } else {
            assert!(g.state.awaiting_action.is_none());
        }
    }
}

// ------------------------------------------- 401.1: a library is one's deck

/// CR 401.1: "When a game begins, each player's deck becomes their library."
/// For decks of each card of the pool, in one to four copies among others,
/// of no card up to all of them: hand and library together are the deck of
/// their player, card for card, and the other's is not in it.
#[test]
fn each_players_library_is_their_own_deck() {
    let reg = registry();
    let mut pool: Vec<String> = reg.all_names().into_iter().map(ToString::to_string).collect();
    pool.sort_unstable();
    let deck = |from: usize, size: usize| {
        let mut entries: Vec<(String, u32)> = vec![];
        let mut left = u32::try_from(size).unwrap();
        for k in 0.. {
            if left == 0 { break; }
            let copies = u32::try_from((from + k) % 4 + 1).unwrap().min(left);
            entries.push((pool[(from + k) % pool.len()].clone(), copies));
            left -= copies;
        }
        Decklist { entries }
    };
    let counted = |names: Vec<String>| {
        let mut count = std::collections::BTreeMap::<String, u32>::new();
        for name in names { *count.entry(name).or_default() += 1; }
        count
    };
    let mut games = 0;
    for first in 0..pool.len() {
        let sizes = [[0, 60], [1, 40], [6, 7], [60, 60], [7, 250]][first % 5];
        let decks = [deck(first, sizes[0]), deck(first + 100, sizes[1])];
        let s = engine::setup_game(&GameConfig {
            player_names: vec!["P0".into(), "P1".into()],
            decklists: decks.to_vec(),
            starting_life: 20,
            starting_player: Some(P0),
            rng_seed: Some(first as u64),
        }, &reg);
        for (p, deck) in [P0, P1].into_iter().zip(&decks) {
            let list = counted(deck.entries.iter().flat_map(|(name, n)| vec![name.clone(); *n as usize]).collect());
            let own = |zone: Zone| s.objects.values().filter(|o| o.owner == p && o.zone == zone).collect::<Vec<_>>();
            let (hand, library) = (own(Zone::Hand), own(Zone::Library));
            let held = hand.iter().chain(&library).map(|o| s.name_of(o.id, &reg).to_string()).collect();
            assert_eq!(counted(held), list, "deck {first} of p{}", p.0);
            let mut order = s.get_player(p).library_order.clone();
            order.sort_unstable();
            assert_eq!(order, library.iter().map(|o| o.id).collect::<Vec<_>>(), "deck {first} of p{}", p.0);
        }
        games += 1;
    }
    println!("{games} games of {} cards", pool.len());
    assert!(games >= 270);
}

// ------------------------------------------------- 401.4, 401.1: a library

fn mulligan_game(reg: &CardRegistry) -> GameState {
    let deck = Decklist { entries: vec![("Forest".into(), 20), ("Grizzly Bears".into(), 20)] };
    engine::setup_game(&GameConfig {
        player_names: vec!["P0".into(), "P1".into()],
        decklists: vec![deck.clone(), deck],
        starting_life: 20,
        starting_player: Some(P0),
        rng_seed: Some(7),
    }, reg)
}

/// CR 401.4, 103.5: the two cards a player puts on the bottom at their
/// second mulligan lie there in the order they name them, for every ordered
/// pair of the seven, and nothing the other player is shown says which.
#[test]
fn cards_put_on_the_bottom_lie_in_the_order_their_owner_names() {
    let reg = registry();
    let mut played = 0;
    let mut shown: Option<serde_json::Value> = None;
    for first in 0..7 {
        for second in (0..7).filter(|&k| k != first) {
            let mut s = mulligan_game(&reg);
            let mut named = vec![];
            engine::run_mulligan_phase(&mut s, &reg, |s, p, legal| {
                if let Some(set) = &legal.set_prompt {
                    assert_eq!((p, set.options.len()), (P0, 7));
                    let cards: Vec<ObjectId> = if set.min == 2 {
                        named = vec![set.options[first], set.options[second]];
                        named.clone()
                    } else {
                        vec![set.options[0]]
                    };
                    return set.answer(cards);
                }
                if p == P0 && s.get_player(p).mulligan_count < 2 { Action::MulliganMull } else { Action::MulliganKeep }
            });
            let library = &s.get_player(P0).library_order;
            assert_eq!(library.len(), 35);
            assert_eq!(library[33..], named, "the bottom two, the last named at the very bottom");
            let theirs = serde_json::to_value(GameView::for_player(&s, P1, &reg)).unwrap();
            assert_eq!(*shown.get_or_insert_with(|| theirs.clone()), theirs, "p1 is shown which went where");
            played += 1;
        }
    }
    println!("{played} ordered pairs");
    assert_eq!(played, 42);
}

// ----------------------- 400.2, 401.3, 402.3, 404.2, 406.3: what is shown

/// CR 400.2, 401.3, 402.3, 404.2, 406.3: "Graveyard, battlefield, stack,
/// exile [...] are public zones"; either player may count a library or the
/// other's hand. For either seat, every card of the pool in turn in each
/// player's graveyard and exile and on the battlefield, and every size of
/// hand and library up to 8 and 60: what the seat is shown is there and as
/// many as there are, and of the other's hand and either library, no card.
#[test]
fn each_seat_is_shown_the_public_zones_whole_and_the_hidden_ones_by_size() {
    let reg = registry();
    let names: Vec<String> = reg.all_names().iter().map(ToString::to_string).collect();
    let mut views = 0;
    let ids = |cards: &[mtg_engine::view::CardView]| cards.iter().map(|c| c.object_id).collect::<Vec<_>>();
    for name in &names {
        let mut s = game_at_step(Step::PrecombatMain, P0);
        let mut there = vec![];
        for p in [P0, P1] {
            let grave = [named_card_in_graveyard(&mut s, &reg, name, p), named_card_in_graveyard(&mut s, &reg, "Forest", p)];
            let gone = [spell_in_hand(&mut s, &reg, name, p), spell_in_hand(&mut s, &reg, "Island", p)];
            for id in gone { s.move_object(id, Zone::Exile, &reg); }
            there.push((p, grave, gone));
        }
        let forest = named_permanent(&mut s, &reg, "Forest", P1);
        for seat in [P0, P1] {
            let v = GameView::for_player(&s, seat, &reg);
            let mut exiled = ids(&v.exile);
            exiled.sort();
            let mut all: Vec<ObjectId> = there.iter().flat_map(|(_, _, gone)| *gone).collect();
            all.sort();
            assert_eq!(exiled, all, "{name}: exile as p{} is shown it", seat.0);
            for (p, grave, _) in &there {
                let shown = &v.graveyards.iter().find(|(q, _)| q == p).expect("each graveyard").1;
                let mut shown = ids(shown);
                shown.sort();
                assert_eq!(shown, grave, "{name}: p{}'s graveyard as p{} is shown it", p.0, seat.0);
            }
            let card = v.exile.iter().find(|c| c.object_id == there[0].2[0]).unwrap();
            assert_eq!(card.name, *name);
            assert!(v.battlefield.iter().any(|p| p.object_id == forest));
            views += 1;
        }
    }
    let mut sizes = 0;
    for hand in 0..=8 {
        for library in 0..=60 {
            let mut s = game_at_step(Step::PrecombatMain, P0);
            for _ in 0..hand { spell_in_hand(&mut s, &reg, "Moon Heron", P1); }
            for _ in 0..8 - hand { spell_in_hand(&mut s, &reg, "Moon Heron", P0); }
            stock_library_with(&mut s, &reg, P1, "Doom Blade", library);
            stock_library_with(&mut s, &reg, P0, "Doom Blade", 60 - library);
            for (seat, mine, theirs) in [(P0, (8 - hand, 60 - library), (hand, library)), (P1, (hand, library), (8 - hand, 60 - library))] {
                let v = GameView::for_player(&s, seat, &reg);
                assert_eq!((v.your_hand.len(), v.your_library_size), mine);
                assert_eq!(v.opponents.len(), 1);
                assert_eq!((v.opponents[0].hand_size, v.opponents[0].library_size), theirs);
                sizes += 1;
            }
        }
    }
    println!("{views} views of {} cards, {sizes} of sizes", names.len());
    assert_eq!((views, sizes), (2 * names.len(), 2 * 9 * 61));
}

// ----------------------------------------------- 202.3: the mana value

/// CR 202.3, 202.3a, 202.3e: a card's mana value is the mana in its cost,
/// whatever its colour, 0 for a card with none, an {X} counting 0 off the
/// stack. Mindshrieker ("+X/+X [...] where X is the milled card's mana
/// value") mills each card of the pool in turn.
#[test]
fn mindshrieker_counts_the_mana_value_of_each_card_of_the_pool() {
    let reg = registry();
    let (mut played, mut free, mut with_x) = (0, 0, 0);
    for name in reg.all_names() {
        let mut g = Game::new(Step::PrecombatMain, P0);
        let shrieker = g.put("Mindshrieker", P0);
        g.lands("Island", P0, 2);
        let card = g.library(name, P1, 1)[0];
        let cost = reg.card_data(reg.get_id_by_name(name).unwrap()).unwrap().cost;
        let value: i32 = cost.iter().flat_map(|c| &c.symbols).map(|symbol| match symbol {
            ManaSymbol::Generic(n) => i32::try_from(*n).unwrap(),
            ManaSymbol::X => 0,
            _ => 1,
        }).sum();
        g.start();
        let mill = g.legal().actions.iter().find(|a| matches!(a, Action::ActivateAbility { object_id, targets, .. }
            if *object_id == shrieker && targets.as_slice() == [Target::Player(P1)])).expect("{2}, at p1").clone();
        g.act(P0, &mill);
        g.resolve_top();
        assert_ne!(g.zone(card), Some(Zone::Library), "{name} is milled");
        assert_eq!(g.pt(shrieker), (1 + value, 1 + value), "{name}, {cost:?}");
        played += 1;
        free += u32::from(cost.is_none());
        with_x += u32::from(cost.is_some_and(|c| c.symbols.contains(&ManaSymbol::X)));
    }
    println!("{played} cards milled, {free} with no mana cost, {with_x} with an X");
    assert!(played >= 270 && free > 0 && with_x > 0);
}

// --------------------------------------- 406.6: which card in exile was exiled

/// CR 406.6: "the second refers only to cards that have been exiled due to
/// the first." Two Fiend Hunters of the active player's each exile a creature, either player's, beside a card that
/// Purify the Grave exiled. One Hunter dies, either one, and the creature it
/// exiled is back under its owner's control while the other's is still in
/// exile; then the other dies, and its creature is back too. The third card
/// stays in exile.
#[test]
fn each_fiend_hunter_gives_back_the_card_it_exiled() {
    let mut played = 0;
    for active in [P0, P1] {
        for owners in [[P0, P0], [P0, P1], [P1, P0], [P1, P1]] {
            for first in [0, 1] {
                let mut g = Game::new(Step::PrecombatMain, active);
                g.lands("Plains", active, 7);
                g.lands("Swamp", active, 4);
                let theirs = [g.put("Fortress Crab", owners[0]), g.put("Moon Heron", owners[1])];
                let hunters = [g.hand("Fiend Hunter", active), g.hand("Fiend Hunter", active)];
                let blades = [g.hand("Doom Blade", active), g.hand("Doom Blade", active)];
                let grave = g.graveyard("Grizzly Bears", g.state.opponent(active));
                let purify = g.hand("Purify the Grave", active);
                g.start();
                g.cast(active, purify, &[obj(grave)]);
                g.resolve_top();
                assert_eq!(g.zone(grave), Some(Zone::Exile));
                for (hunter, exiled) in [(hunters[0], theirs[0]), (hunters[1], theirs[1])] {
                    g.cast(active, hunter, &[]);
                    g.resolve_top();
                    g.choose(exiled);
                    assert!(matches!(g.state.stack.as_slice(), [StackEntry::Trigger(_)]), "{}", g.log());
                    g.resolve_top();
                    g.choose(exiled);
                    assert_eq!(g.zone(exiled), Some(Zone::Exile), "{}", g.log());
                }
                let mut back = [false; 2];
                for (blade, dies) in [(blades[0], first), (blades[1], 1 - first)] {
                    g.cast(active, blade, &[obj(hunters[dies])]);
                    g.resolve_top();
                    assert_eq!(g.zone(hunters[dies]), Some(Zone::Graveyard));
                    g.resolve_top();
                    back[dies] = true;
                    for k in 0..2 {
                        let want = if back[k] { Zone::Battlefield } else { Zone::Exile };
                        assert_eq!(g.zone(theirs[k]), Some(want), "creature {k}, Hunter {dies} dead\n{}", g.log());
                        if back[k] { assert_eq!(g.state.get_object(theirs[k]).unwrap().controller, owners[k]); }
                    }
                    assert_eq!(g.zone(grave), Some(Zone::Exile), "nothing of a Hunter's");
                }
                played += 1;
            }
        }
    }
    println!("{played} games");
    assert_eq!(played, 16);
}

// ---------------------------------- 305.4: put onto the battlefield, not played

/// CR 305.4: a land put onto the battlefield by an effect "isn't the same as
/// 'playing a land' and doesn't count as a land played during the current
/// turn". The two effects of the pool: Ghost Quarter destroys an Island of
/// either player's for a Forest of theirs, in either player's turn, and
/// Caravan Vigil after a death puts one there in its caster's, each before
/// and after the turn's land is played: neither player's land play is spent.
#[test]
fn a_land_an_effect_puts_there_is_not_the_turns_land() {
    let mut games = vec![(true, P0, P0, false), (true, P0, P0, true)];
    for active in [P0, P1] {
        for searches in [P0, P1] {
            for played_first in [false, true] { games.push((false, active, searches, played_first)); }
        }
    }
    let played = games.len();
    for (vigil, active, searches, played_first) in games {
        let mut g = Game::new(Step::PrecombatMain, active);
        let quarter = g.put("Ghost Quarter", P0);
        g.lands("Forest", P0, 1);
        // For each an instant to cast, so that the loop passes for neither.
        for p in [P0, P1] {
            g.lands("Mountain", p, 1);
            g.hand("Lightning Bolt", p);
        }
        let island = g.put("Island", searches);
        let sorcery = g.hand("Caravan Vigil", P0);
        let found = g.library("Forest", searches, 1)[0];
        let hand = [g.hand("Swamp", active), g.hand("Swamp", active)];
        g.start();
        g.state.creature_died_this_turn = true;
        let play = Action::PlayLand { object_id: hand[0] };
        if played_first { g.act(active, &play); }
        if active != P0 { g.pass(); }
        let plays = |g: &Game| [P0, P1].map(|p| g.state.get_player(p).land_plays_remaining);
        let left = plays(&g);
        if vigil {
            g.cast(P0, sorcery, &[]);
        } else {
            let destroy = g.legal().actions.iter().find(|a| matches!(a, Action::ActivateAbility { object_id, targets, .. }
                if *object_id == quarter && targets.as_slice() == [obj(island)])).expect("at the Island").clone();
            g.act(P0, &destroy);
        }
        g.resolve_top();
        while let Some(AwaitingAction::ResolutionChoice { choice, .. }) = g.state.awaiting_action.clone() {
            g.answer(match choice {
                ResolutionChoiceKind::YesNo { .. } => ResolvedChoice::YesNoDecision(true),
                ResolutionChoiceKind::ChooseFromLibrary { .. } => ResolvedChoice::ChosenCard(found),
                ResolutionChoiceKind::ChooseTarget { .. } => ResolvedChoice::ChosenTarget(Some(obj(found))),
                other => panic!("{other:?}"),
            });
        }
        assert_eq!(g.zone(found), Some(Zone::Battlefield), "{}", g.log());
        assert_eq!(plays(&g), left, "p{} was put a land onto the battlefield", searches.0);
        assert_eq!((g.holder(), g.state.step), (active, Step::PrecombatMain));
        assert_eq!(g.legal().actions.iter().any(|a| matches!(a, Action::PlayLand { .. })), !played_first);
        if !played_first {
            g.act(active, &play);
            assert!(!g.legal().actions.iter().any(|a| matches!(a, Action::PlayLand { .. })), "one land a turn (305.2)");
        }
    }
    println!("{played} games");
    assert_eq!(played, 10);
}

// ------- 301.1, 302.1, 303.1, 305.1, 306.1, 307.1, 307.5, 505.6a-b: when

/// CR 301.1, 302.1, 303.1, 306.1, 307.1 ("during a main phase of their turn
/// when the stack is empty"), 305.1, 305.3 and 505.6b (a land, and only with
/// a land play left), 304.1 (an instant, or a card with flash, 702.8a, at
/// any time), 307.5 (equip and "activate only as a sorcery") and 306.5d (a
/// loyalty ability). A turn of each player's, with an attack that is
/// blocked, is played through every step in which players have priority;
/// each player is asked in each with the stack empty and with a spell on
/// it, before and after the turn's land is played, and each time what they
/// are offered is held to the rules.
#[test]
fn each_card_type_is_offered_at_its_time_and_no_other() {
    let sorcery_timed = ["Sol Ring", "Walking Corpse", "Intangible Virtue", "Pacifism", "Divination", "Garruk Relentless"];
    let any_time = ["Think Twice", "Ambush Viper"];
    let mut held: std::collections::BTreeSet<(u8, String, u8, bool, bool)> = Default::default();
    let mut offers = 0;
    for active in [P0, P1] {
        for land_played in [false, true] {
            let mut g = Game::new(Step::Upkeep, active);
            g.state.players[0].life = 200;
            g.state.players[1].life = 200;
            let mut spells = vec![];
            let mut lands = vec![];
            let mut abilities = vec![];
            for p in [P0, P1] {
                for land in ["Plains", "Island", "Swamp", "Mountain", "Forest"] { g.lands(land, p, 6); }
                for name in sorcery_timed { spells.push((p, g.hand(name, p), name, false)); }
                for name in any_time { spells.push((p, g.hand(name, p), name, true)); }
                lands.push((p, g.hand("Forest", p)));
                g.library("Forest", p, 5);
                g.put("Fortress Crab", p);
                g.graveyard("Grizzly Bears", p);
                for name in ["Blazing Torch", "Brain Weevil", "Back from the Brink", "Liliana of the Veil"] {
                    abilities.push((p, g.put(name, p), name));
                }
            }
            g.lands("Mountain", active, 10);
            let bolts: Vec<ObjectId> = (0..12).map(|_| g.hand("Lightning Bolt", active)).collect();
            g.start();
            if land_played { g.state.get_player_mut(active).land_plays_remaining = 0; }
            let turn = g.state.turn_number;
            let mut cast_in: Vec<(Step, usize)> = vec![];
            let mut next_bolt = bolts.iter();
            let (mut step_count, mut last) = (0usize, None);
            for _ in 0..400 {
                if g.state.turn_number != turn || g.state.step == Step::Cleanup { break; }
                match &g.state.awaiting_action {
                    Some(AwaitingAction::DeclareAttackers) => {
                        let crab = g.named("Fortress Crab", active)[0];
                        g.act(active, &declaration(g.state.opponent(active), &[crab], &[]));
                        continue;
                    }
                    Some(AwaitingAction::DeclareBlockers { .. }) => {
                        let theirs = g.state.opponent(active);
                        let pair = (g.named("Fortress Crab", theirs)[0], g.named("Fortress Crab", active)[0]);
                        g.act(theirs, &Action::DeclareBlockers { assignments: vec![pair] });
                        continue;
                    }
                    Some(other) => panic!("{other:?}"),
                    None => {}
                }
                let step = g.state.step;
                if last != Some(step) { step_count += 1; last = Some(step); }
                let who = g.holder();
                let empty = g.state.stack.is_empty();
                let legal = g.legal();
                let casts = |id: ObjectId| legal.actions.iter().any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id));
                let as_a_sorcery = who == active && empty && matches!(step, Step::PrecombatMain | Step::PostcombatMain);
                let at = format!("p{} in p{}'s {step:?}, the stack {}", who.0, active.0, if empty { "empty" } else { "not empty" });
                for &(p, id, name, any) in &spells {
                    assert_eq!(casts(id), p == who && (any || as_a_sorcery), "p{}'s {name}: {at}", p.0);
                    offers += 1;
                }
                for &(p, id) in &lands {
                    let offered = legal.actions.iter().any(|a| matches!(a, Action::PlayLand { object_id } if *object_id == id));
                    assert_eq!(offered, p == who && as_a_sorcery && !land_played, "p{}'s Forest: {at}", p.0);
                    offers += 1;
                }
                for &(p, id, name) in &abilities {
                    let offered = legal.actions.iter().any(|a| matches!(a,
                        Action::ActivateAbility { object_id, .. } | Action::ActivateLoyaltyAbility { object_id, .. } if *object_id == id));
                    assert_eq!(offered, p == who && as_a_sorcery, "p{}'s {name}: {at}", p.0);
                    offers += 1;
                }
                held.insert((active.0, format!("{step:?}"), who.0, empty, land_played));
                // The active player answers the first empty stack of each
                // step with a Bolt; everyone passes otherwise.
                if who == active && empty && !cast_in.contains(&(step, step_count)) {
                    cast_in.push((step, step_count));
                    let bolt = *next_bolt.next().expect("a Bolt for each step");
                    let face = Target::Player(g.state.opponent(active));
                    g.cast(active, bolt, &[face]);
                } else {
                    g.pass();
                }
            }
            assert_eq!(cast_in.len(), 10, "every step but untap and cleanup, in which nobody has priority: {cast_in:?}");
        }
    }
    println!("{} moments (10 steps, each player's turn, each player asked, the stack empty or not, the land played or not); {offers} offers", held.len());
    assert_eq!(held.len(), 10 * 2 * 2 * 2 * 2);
}
