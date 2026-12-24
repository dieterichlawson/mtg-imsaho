//! Games of rules of parts 700-702, 707, 712 and 733-734 of the
//! Comprehensive Rules in force (effective November 6, 2026) that no other
//! test or proof played, as in `rules_in_force_1.rs`: each played through
//! the engine's own game loop, every action one the engine offers, and each
//! asserting what the rule wants. Those behind `#[ignore]` are rules the
//! engine does not follow yet; what each would take is in its comment.
mod common;

use common::*;
use mtg_engine::actions::{Action, CombatPrompt, ResolvedChoice, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine::{self, LegalActions};
use mtg_engine::state::{AwaitingAction, ResolutionChoiceKind};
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

    fn zone(&self, id: ObjectId) -> Option<Zone> { self.state.get_object(id).map(|o| o.zone) }
    fn pt(&self, id: ObjectId) -> (i32, i32) {
        (self.state.effective_power(id, &self.reg).unwrap(), self.state.effective_toughness(id, &self.reg).unwrap())
    }
    fn named(&self, name: &str, who: PlayerId) -> Vec<ObjectId> {
        self.state.objects_in_id_order().iter()
            .filter(|o| o.zone == Zone::Battlefield && o.controller == who && self.state.name_of(o.id, &self.reg) == name)
            .map(|o| o.id).collect()
    }
    fn log(&self) -> String {
        self.state.game_log.iter().rev().take(40).rev().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}

fn obj(id: ObjectId) -> Target { Target::Object(id) }

/// Both players with eight of each basic land, in P0's precombat main phase.
fn rich(step: Step, active: PlayerId) -> Game {
    let mut g = Game::new(step, active);
    for who in [P0, P1] {
        for land in ["Plains", "Island", "Swamp", "Mountain", "Forest"] { g.lands(land, who, 8); }
        g.library("Forest", who, 20);
    }
    g
}

impl Game {
    fn life(&self, who: PlayerId) -> i32 { self.state.get_player(who).life }
    fn has(&self, id: ObjectId, k: Keyword) -> bool { self.state.has_keyword(id, k, &self.reg) }
    fn name(&self, id: ObjectId) -> String { self.state.name_of(id, &self.reg) }
    /// The next decision of a turn in which nothing is done.
    fn pass_or_declare_nothing(&mut self) {
        match &self.state.awaiting_action {
            Some(AwaitingAction::DeclareAttackers) => self.attack(&[]),
            Some(AwaitingAction::DeclareBlockers { .. }) => self.block(&[]),
            None => self.pass(),
            other => panic!("{other:?}"),
        }
    }
    /// Everything on the stack resolves, no question on the way.
    fn resolve_all(&mut self) { while !self.state.stack.is_empty() { self.resolve_top(); } }
    /// The attackers each creature that may block may block.
    fn may_block(&self, blocker: ObjectId, attacker: ObjectId) -> bool {
        match self.legal().combat_prompt {
            Some(CombatPrompt::ChooseBlockers { legal_blocks, .. }) =>
                legal_blocks.get(&blocker).is_some_and(|a| a.contains(&attacker)),
            other => panic!("no block to declare: {other:?}"),
        }
    }
    fn offered(&self, spell: ObjectId, target: ObjectId) -> bool {
        self.legal().actions.iter().any(|a| matches!(a,
            Action::CastSpell { object_id, targets, .. } if *object_id == spell && targets.as_slice() == [obj(target)]))
    }
}

// ---------------------------------------------------------------------------
// CR 733.3: "Sometimes a loop can be fragmented, meaning that each player
// involved in the loop performs an independent action that results in the
// same game state being reached multiple times. If that happens, the active
// player (or, if the active player is not involved in the loop, the first
// player in turn order who is involved) must then make a different game
// choice so the loop does not continue."
// ---------------------------------------------------------------------------

/// Three Fiend Hunters and no other creature. P1's has exiled one of P0's;
/// P0 casts the other, which exiles P1's, so that the first comes back and
/// exiles the second, and so on. Returns the game at P0's first question,
/// with P0's hunter cast, P1's, and P0's exiled.
fn three_hunters() -> (Game, [ObjectId; 3]) {
    let mut g = rich(Step::PrecombatMain, P1);
    let exiled = g.put("Fiend Hunter", P0);
    let theirs = g.hand("Fiend Hunter", P1);
    let ours = g.hand("Fiend Hunter", P0);
    g.start();
    g.cast(P1, theirs, &[]);
    g.resolve_top();
    while g.state.awaiting_action.is_none() { g.pass(); }
    g.choose(exiled);
    assert_eq!(g.zone(exiled), Some(Zone::Exile), "{}", g.log());
    g.next_main();
    g.cast(P0, ours, &[]);
    g.resolve_top();
    while g.state.awaiting_action.is_none() { g.pass(); }
    (g, [ours, theirs, exiled])
}

/// Where each of the three is, whom each on the battlefield has exiled, and
/// who is asked: a position, but for the clock.
fn hunters_stand(g: &Game, hunters: [ObjectId; 3]) -> Vec<String> {
    let mut all: Vec<String> = hunters.iter().map(|&h| {
        let o = g.state.get_object(h).expect("a card");
        format!("{h:?} {:?} {:?}", o.zone, (o.zone == Zone::Battlefield).then(|| o.card_state.get("exiled_creature")).flatten())
    }).collect();
    all.push(format!("{:?} asked, {} on the stack, {:?}, turn {}", g.prompt().0, g.state.stack.len(), g.state.step, g.state.turn_number));
    all
}

/// Each hunter in turn exiles the one it may. Returns the position at each
/// question, the first one's again last, or up to where one was not offered.
fn hunters_go_round(g: &mut Game, hunters: [ObjectId; 3], questions: usize) -> Vec<Vec<String>> {
    let mut stood = vec![hunters_stand(g, hunters)];
    for _ in 0..questions {
        let ResolutionChoiceKind::ChooseTarget { options, .. } = g.prompt().1 else { panic!("{:?}", g.prompt()) };
        let Some(at) = options.first().cloned() else { break };
        g.answer(ResolvedChoice::ChosenTarget(Some(at)));
        while g.state.awaiting_action.is_none() && !g.state.stack.is_empty() { g.pass(); }
        if g.state.awaiting_action.is_none() { break; }
        stood.push(hunters_stand(g, hunters));
    }
    stood
}

#[test]
fn control_three_fiend_hunters_come_back_to_the_same_position() {
    let (mut g, hunters) = three_hunters();
    let stood = hunters_go_round(&mut g, hunters, 3);
    println!("{stood:#?}\n{}", g.log());
    assert_eq!(stood.len(), 4);
    assert_eq!(stood[3], stood[0], "after three exiles the first position again");
    assert!(stood[1] != stood[0] && stood[2] != stood[0] && stood[1] != stood[2]);
}

/// `hunters_go_round` runs the game loop anew for each answer, and a loop
/// remembers where the game has been for as long as it runs. Run once, it
/// asks each player for as long as each says yes, and the active player at
/// the first position again, who may now say only no. Every way the three
/// can be owned is in rules_in_force_8.rs.
#[test]
fn a_loop_of_three_fiend_hunters_is_ended_by_the_active_player() {
    let (mut g, hunters) = three_hunters();
    let mut asked = Vec::new();
    engine::resume_game_loop(&mut g.state, &g.reg, |s, p, legal| match &legal.resolution_prompt {
        Some(ResolutionChoiceKind::ChooseTarget { options, .. }) => {
            asked.push((p, options.clone()));
            Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(options.first().cloned()) }
        }
        _ if s.stack.is_empty() => Action::AbandonGame,
        _ => Action::PassPriority,
    });
    let [ours, theirs, exiled] = hunters;
    assert_eq!(asked, [(P0, vec![obj(theirs)]), (P0, vec![obj(ours)]), (P1, vec![obj(exiled)]), (P0, vec![])], "{}", g.log());
    assert_eq!([ours, theirs, exiled].map(|h| g.zone(h)), [Some(Zone::Battlefield), Some(Zone::Battlefield), Some(Zone::Exile)]);
}

// ---------------------------------------------------------------------------
// CR 734.1: "If a player takes an illegal action or starts to take an action
// but can't legally complete it, the entire action is reversed and any
// payments already made are canceled."
// ---------------------------------------------------------------------------

/// P0 attacks with a Terror of Kruin Pass ("Werewolves you control have
/// menace") into two Kalonian Tuskers; P1 declares the first `blockers` of
/// them. How often P1 was asked to declare, and the blockers as declared.
fn blocks_a_menacing_werewolf(blockers: usize) -> (usize, usize) {
    let mut g = rich(Step::PrecombatMain, P0);
    let outlaw = g.put("Kruin Outlaw", P0);
    let tuskers = [g.put("Kalonian Tusker", P1), g.put("Kalonian Tusker", P1)];
    let moonmist = g.hand("Moonmist", P0);
    g.start();
    g.cast(P0, moonmist, &[]);
    g.resolve_top();
    assert_eq!(g.name(outlaw), "Terror of Kruin Pass");
    g.attack(&[outlaw]);
    g.advance_to(Step::DeclareBlockers);
    let mut asked = 0;
    engine::resume_game_loop(&mut g.state, &g.reg, |s, p, _| {
        if !matches!(s.awaiting_action, Some(AwaitingAction::DeclareBlockers { .. })) || asked == 2 { return Action::AbandonGame; }
        assert_eq!(p, P1);
        asked += 1;
        Action::DeclareBlockers { assignments: tuskers[..blockers].iter().map(|&t| (t, outlaw)).collect() }
    });
    println!("{blockers} blockers: asked {asked} times\n{}", g.log());
    let blocking = g.state.combat.as_ref().map_or(0, |c| c.blocker_assignments.values().map(Vec::len).sum());
    (asked, blocking)
}

#[test]
fn control_two_creatures_block_a_menacing_werewolf() {
    assert_eq!(blocks_a_menacing_werewolf(2), (1, 2));
}

/// One creature can't block a creature with menace: the declaration is
/// reversed whole, and P1, who meant to block, declares again. The engine
/// dropped what was illegal of a declaration and went on with the rest.
#[test]
fn an_illegal_block_is_reversed_and_declared_again() {
    assert_eq!(blocks_a_menacing_werewolf(1), (2, 0));
}

// ---------------------------------------------------------------------------
// CR 707.2b: "Once an object has been copied, changing the copiable values
// of the original object won't cause the copy to change."
// CR 701.27d: "If a spell or ability instructs a player to transform a
// permanent that isn't represented by a double-faced token or a double-faced
// card, nothing happens."
// ---------------------------------------------------------------------------

/// Evil Twin enters as a copy of a Kruin Outlaw. Moonmist turns the Outlaw
/// over; the Twin, a Human too, stays what it copied. The Outlaw then goes
/// back to its owner's hand, and the Twin still stays.
#[test]
fn an_evil_twin_stays_what_it_copied_when_the_original_transforms_and_leaves() {
    let mut g = rich(Step::PrecombatMain, P0);
    let outlaw = g.put("Kruin Outlaw", P1);
    let twin = g.hand("Evil Twin", P0);
    let moonmist = g.hand("Moonmist", P0);
    let departure = g.hand("Silent Departure", P0);
    g.start();
    g.cast(P0, twin, &[]);
    g.resolve_top();
    g.choose(outlaw);
    assert_eq!((g.name(twin), g.pt(twin)), ("Kruin Outlaw".into(), (2, 2)), "{}", g.log());
    g.cast(P0, moonmist, &[]);
    g.resolve_top();
    assert_eq!((g.name(outlaw), g.pt(outlaw)), ("Terror of Kruin Pass".into(), (3, 3)));
    assert_eq!((g.name(twin), g.pt(twin)), ("Kruin Outlaw".into(), (2, 2)), "{}", g.log());
    assert!(g.has(twin, Keyword::FirstStrike) && !g.has(twin, Keyword::DoubleStrike));
    g.cast(P0, departure, &[obj(outlaw)]);
    g.resolve_top();
    assert_eq!(g.zone(outlaw), Some(Zone::Hand));
    assert_eq!((g.name(twin), g.pt(twin)), ("Kruin Outlaw".into(), (2, 2)));
}

/// A token copy the same: Cackling Counterpart's of the Outlaw has two faces
/// (707.8a), so Moonmist turns both; the original gone, the token stays.
#[test]
fn a_token_copy_stays_when_the_original_leaves_and_turns_over_on_its_own() {
    let mut g = rich(Step::PrecombatMain, P0);
    let outlaw = g.put("Kruin Outlaw", P0);
    let counterpart = g.hand("Cackling Counterpart", P0);
    let moonmist = g.hand("Moonmist", P0);
    let departure = g.hand("Silent Departure", P0);
    g.start();
    g.cast(P0, counterpart, &[obj(outlaw)]);
    g.resolve_top();
    let token = g.named("Kruin Outlaw", P0).into_iter().find(|&i| i != outlaw).expect("the token");
    g.cast(P0, departure, &[obj(outlaw)]);
    g.resolve_top();
    assert_eq!((g.name(token), g.pt(token)), ("Kruin Outlaw".into(), (2, 2)), "{}", g.log());
    g.cast(P0, moonmist, &[]);
    g.resolve_top();
    assert_eq!((g.name(token), g.pt(token)), ("Terror of Kruin Pass".into(), (3, 3)), "{}", g.log());
}

// ---------------------------------------------------------------------------
// CR 707.2c: "If a static ability generates a continuous effect that's a copy
// effect, the copiable values that effect grants are determined only at the
// time that effect first starts to apply."
// ---------------------------------------------------------------------------

/// "Creatures you control enter as a copy of this creature": what entered so
/// is an Essence of the Wild when the first is gone, and the next creature
/// enters as a copy of it.
#[test]
fn what_entered_as_essence_of_the_wild_stays_one_when_the_first_is_gone() {
    let mut g = rich(Step::PrecombatMain, P0);
    let essence = g.put("Essence of the Wild", P0);
    let geist = g.hand("Chapel Geist", P0);
    let hound = g.hand("Ashmouth Hound", P0);
    let departure = g.hand("Silent Departure", P0);
    g.start();
    g.cast(P0, geist, &[]);
    g.resolve_top();
    assert_eq!((g.name(geist), g.pt(geist)), ("Essence of the Wild".into(), (6, 6)), "{}", g.log());
    g.cast(P0, departure, &[obj(essence)]);
    g.resolve_top();
    assert_eq!(g.zone(essence), Some(Zone::Hand));
    assert_eq!((g.name(geist), g.pt(geist)), ("Essence of the Wild".into(), (6, 6)), "{}", g.log());
    assert!(!g.has(geist, Keyword::Flying));
    g.cast(P0, hound, &[]);
    g.resolve_top();
    assert_eq!((g.name(hound), g.pt(hound)), ("Essence of the Wild".into(), (6, 6)), "{}", g.log());
}

/// The Essence shrunk by Dead Weight as the creature enters: the effect on it
/// is not copied (707.2), and Dead Weight gone or not the copy stays 6/6.
#[test]
fn what_enters_as_a_shrunken_essence_of_the_wild_is_whole() {
    let mut g = rich(Step::PrecombatMain, P0);
    let essence = g.put("Essence of the Wild", P0);
    let weight = g.hand("Dead Weight", P0);
    let geist = g.hand("Chapel Geist", P0);
    g.start();
    g.cast(P0, weight, &[obj(essence)]);
    g.resolve_top();
    assert_eq!(g.pt(essence), (4, 4));
    g.cast(P0, geist, &[]);
    g.resolve_top();
    assert_eq!((g.name(geist), g.pt(geist), g.pt(essence)), ("Essence of the Wild".into(), (6, 6), (4, 4)), "{}", g.log());
}

// ---------------------------------------------------------------------------
// CR 707.8a: "This rule does not apply to tokens that are created with their
// own set of characteristics and enter the battlefield as a copy of a
// double-faced object due to a replacement effect."
// ---------------------------------------------------------------------------

/// Back from the Brink on an Evil Twin card: its token enters as a copy of a
/// Kruin Outlaw, and has one face, so that Moonmist does nothing to it. On a
/// Kruin Outlaw card: the token has both, and Moonmist turns it over.
#[test]
fn a_token_of_an_evil_twin_that_copied_a_werewolf_has_one_face() {
    for twin in [true, false] {
        let mut g = rich(Step::PrecombatMain, P0);
        let brink = g.put("Back from the Brink", P0);
        let outlaw = g.put("Kruin Outlaw", P1);
        g.graveyard(if twin { "Evil Twin" } else { "Kruin Outlaw" }, P0);
        let moonmist = g.hand("Moonmist", P0);
        g.start();
        g.activate(P0, brink, &[]);
        g.resolve_top();
        if twin { g.choose(outlaw); }
        let token = g.named("Kruin Outlaw", P0)[0];
        assert!(g.state.get_object(token).unwrap().is_token);
        g.cast(P0, moonmist, &[]);
        g.resolve_top();
        assert_eq!(g.name(outlaw), "Terror of Kruin Pass");
        assert_eq!(g.name(token), if twin { "Kruin Outlaw" } else { "Terror of Kruin Pass" }, "{}", g.log());
    }
}

// ---------------------------------------------------------------------------
// CR 702.15f: "Multiple instances of lifelink on the same object are
// redundant."
// ---------------------------------------------------------------------------

/// Markov Patrician (3/1, lifelink) attacks with `heroism` Moments of Heroism
/// (+2/+2 and lifelink) on it: its damage is gained once.
fn patrician_attacks(heroism: usize) -> (i32, i32) {
    let mut g = rich(Step::PrecombatMain, P0);
    let patrician = g.put("Markov Patrician", P0);
    let spells: Vec<ObjectId> = (0..heroism).map(|_| g.hand("Moment of Heroism", P0)).collect();
    g.start();
    for s in spells { g.cast(P0, s, &[obj(patrician)]); g.resolve_top(); }
    g.attack(&[patrician]);
    g.advance_to(Step::EndCombat);
    (g.life(P0), g.life(P1))
}

#[test]
fn lifelink_twice_and_three_times_is_lifelink() {
    assert_eq!(patrician_attacks(0), (23, 17));
    assert_eq!(patrician_attacks(1), (25, 15));
    assert_eq!(patrician_attacks(2), (27, 13));
}

// ---------------------------------------------------------------------------
// CR 702.16m: "Multiple instances of protection from the same quality on the
// same permanent or player are redundant."
// ---------------------------------------------------------------------------

/// Spare from Evil ("Creatures you control gain protection from non-Human
/// creatures until end of turn") cast `times`, then P0's Kalonian Tusker
/// attacks: whether P1's Chapel Geist and Elder Cathar may block it, and
/// whether it may be blocked by the Geist on the next of P0's turns.
fn spared(times: usize) -> [bool; 3] {
    let mut g = rich(Step::PrecombatMain, P0);
    let tusker = g.put("Kalonian Tusker", P0);
    let geist = g.put("Chapel Geist", P1);
    let human = g.put("Elder Cathar", P1);
    let spells: Vec<ObjectId> = (0..times).map(|_| g.hand("Spare from Evil", P0)).collect();
    g.start();
    for s in spells { g.cast(P0, s, &[]); g.resolve_top(); }
    g.attack(&[tusker]);
    g.advance_to(Step::DeclareBlockers);
    let now = [g.may_block(geist, tusker), g.may_block(human, tusker)];
    g.block(&[(human, tusker)]);
    g.next_main();
    g.next_main();
    g.attack(&[tusker]);
    g.advance_to(Step::DeclareBlockers);
    [now[0], now[1], g.may_block(geist, tusker)]
}

#[test]
fn protection_twice_is_protection() {
    assert_eq!(spared(0), [true, true, true]);
    assert_eq!(spared(1), [false, true, true]);
    assert_eq!(spared(2), [false, true, true]);
}

// ---------------------------------------------------------------------------
// CR 702.16a: "If the quality is a card type, subtype, or supertype, the
// ability applies to sources that are permanents with that card type,
// subtype, or supertype and to any sources not on the battlefield that are
// of that card type, subtype, or supertype."
// ---------------------------------------------------------------------------

/// Pitchburn Devils ("When this creature dies, it deals 3 damage to any
/// target") is in the graveyard when its ability looks for a target, and is
/// a non-Human creature there: a creature with protection from non-Human
/// creatures is not one of its targets.
#[test]
fn protection_reaches_the_ability_of_a_creature_in_the_graveyard() {
    for spared in [false, true] {
        let mut g = rich(Step::PrecombatMain, P0);
        let tusker = g.put("Kalonian Tusker", P0);
        let devils = g.put("Pitchburn Devils", P1);
        let evil = g.hand("Spare from Evil", P0);
        let volley = g.hand("Brimstone Volley", P0);
        g.start();
        if spared { g.cast(P0, evil, &[]); g.resolve_top(); }
        g.cast(P0, volley, &[obj(devils)]);
        g.resolve_top();
        assert_eq!(g.zone(devils), Some(Zone::Graveyard), "{}", g.log());
        let (who, ResolutionChoiceKind::ChooseTarget { options, .. }) = g.prompt() else { panic!("{:?}", g.prompt()) };
        assert_eq!(who, P1);
        assert_eq!(options.contains(&obj(tusker)), !spared, "{options:?}");
        assert!(options.contains(&Target::Player(P0)));
    }
}

// ---------------------------------------------------------------------------
// CR 702.4d: "Giving double strike to a creature with first strike after it
// has already dealt combat damage in the first combat damage step will allow
// the creature to assign combat damage in the second combat damage step."
// ---------------------------------------------------------------------------

/// Kruin Outlaw (2/2 first strike) deals its 2; Moonmist turns it into
/// Terror of Kruin Pass (3/3 double strike, a Werewolf), which deals 3.
#[test]
fn a_first_striker_given_double_strike_between_the_steps_deals_damage_again() {
    let mut g = rich(Step::PrecombatMain, P0);
    let outlaw = g.put("Kruin Outlaw", P0);
    let moonmist = g.hand("Moonmist", P0);
    g.start();
    g.attack(&[outlaw]);
    g.advance_to(Step::CombatDamage);
    assert_eq!(g.life(P1), 18, "{}", g.log());
    g.cast(P0, moonmist, &[]);
    g.resolve_top();
    assert!(g.has(outlaw, Keyword::DoubleStrike));
    g.advance_to(Step::EndCombat);
    assert_eq!(g.life(P1), 15, "{}", g.log());
}

// ---------------------------------------------------------------------------
// CR 702.7c: "Giving first strike to a creature without it after combat
// damage has already been dealt in the first combat damage step won't
// preclude that creature from assigning combat damage in the second combat
// damage step. Removing first strike from a creature after it has already
// dealt combat damage in the first combat damage step won't allow it to also
// assign combat damage in the second combat damage step"
// ---------------------------------------------------------------------------

/// Kruin Outlaw and Kessig Wolf (3/1) attack. Between the steps the Wolf's
/// "{1}{R}: This creature gains first strike" is activated: it deals its 3
/// in the second step, once, and the Outlaw nothing more.
#[test]
fn first_strike_given_between_the_steps_takes_nothing_from_the_second() {
    let mut g = rich(Step::PrecombatMain, P0);
    let outlaw = g.put("Kruin Outlaw", P0);
    let wolf = g.put("Kessig Wolf", P0);
    g.start();
    g.attack(&[outlaw, wolf]);
    g.advance_to(Step::CombatDamage);
    assert_eq!(g.life(P1), 18, "{}", g.log());
    g.activate(P0, wolf, &[]);
    g.resolve_top();
    assert!(g.has(wolf, Keyword::FirstStrike));
    g.advance_to(Step::EndCombat);
    assert_eq!(g.life(P1), 15, "{}", g.log());
}

/// Kalonian Tusker (3/3) with a Sharpened Pitchfork ("Equipped creature has
/// first strike") deals its 3 in the first step; the Pitchfork destroyed, it
/// has no first strike and deals nothing in the second.
#[test]
fn first_strike_taken_between_the_steps_adds_nothing_to_the_second() {
    let mut g = rich(Step::PrecombatMain, P0);
    let tusker = g.put("Kalonian Tusker", P0);
    let fork = g.put("Sharpened Pitchfork", P0);
    let naturalize = g.hand("Naturalize", P0);
    g.start();
    g.activate(P0, fork, &[obj(tusker)]);
    g.resolve_top();
    g.attack(&[tusker]);
    g.advance_to(Step::CombatDamage);
    assert_eq!(g.life(P1), 17, "{}", g.log());
    g.cast(P0, naturalize, &[obj(fork)]);
    g.resolve_top();
    assert!(!g.has(tusker, Keyword::FirstStrike));
    g.advance_to(Step::EndCombat);
    assert_eq!(g.life(P1), 17, "{}", g.log());
}

// ---------------------------------------------------------------------------
// CR 702.19d: "If an attacking creature with trample or trample over
// planeswalkers is blocked, but there are no creatures blocking it when
// damage is assigned, its damage is assigned to the defending player and/or
// planeswalker as though all blocking creatures have been assigned lethal
// damage."
// ---------------------------------------------------------------------------

/// An attacker is blocked and the blocker returned to its owner's hand: Feral
/// Ridgewolf (1/2 trample) deals its damage to the player, Kalonian Tusker
/// none.
#[test]
fn a_trampler_whose_blocker_is_gone_deals_its_damage_to_the_player() {
    for (name, left) in [("Feral Ridgewolf", 19), ("Kalonian Tusker", 20)] {
        let mut g = rich(Step::PrecombatMain, P0);
        let attacker = g.put(name, P0);
        let blocker = g.put("Lantern Spirit", P1);
        g.start();
        g.attack(&[attacker]);
        g.block(&[(blocker, attacker)]);
        g.activate(P1, blocker, &[]);
        g.resolve_top();
        assert_eq!(g.zone(blocker), Some(Zone::Hand));
        g.advance_to(Step::EndCombat);
        assert_eq!(g.life(P1), left, "{name}\n{}", g.log());
    }
}

// ---------------------------------------------------------------------------
// CR 702.9c, 702.10d, 702.11h, 702.13c, 702.17c, 702.19g, 702.20c: "Multiple
// instances of [the keyword] on the same creature are redundant."
// ---------------------------------------------------------------------------

/// Chapel Geist (2/3 flying) with two Spectral Flights: a creature with
/// flying and one with reach may block it, one with neither may not; and one
/// of the Auras gone it flies as before.
#[test]
fn flying_three_times_is_flying() {
    let mut g = rich(Step::PrecombatMain, P0);
    let geist = g.put("Chapel Geist", P0);
    let flights = [g.hand("Spectral Flight", P0), g.hand("Spectral Flight", P0)];
    let naturalize = g.hand("Naturalize", P0);
    let heron = g.put("Moon Heron", P1);
    let spider = g.put("Somberwald Spider", P1);
    let tusker = g.put("Kalonian Tusker", P1);
    g.start();
    for f in flights { g.cast(P0, f, &[obj(geist)]); g.resolve_top(); }
    g.cast(P0, naturalize, &[obj(flights[0])]);
    g.resolve_top();
    assert_eq!(g.pt(geist), (4, 5), "{}", g.log());
    g.attack(&[geist]);
    g.advance_to(Step::DeclareBlockers);
    assert_eq!([heron, spider, tusker].map(|b| g.may_block(b, geist)), [true, true, false]);
}

/// Traitorous Blood ("It gains trample and haste until end of turn") on
/// Manor Skeleton, which has haste: it attacks this turn, and its owner's
/// own next turn it still has the haste it is printed with.
#[test]
fn haste_twice_is_haste() {
    let mut g = rich(Step::PrecombatMain, P0);
    let skeleton = g.put("Manor Skeleton", P1);
    let blood = g.hand("Traitorous Blood", P0);
    g.start();
    g.cast(P0, blood, &[obj(skeleton)]);
    g.resolve_top();
    g.attack(&[skeleton]);
    g.advance_to(Step::EndCombat);
    assert_eq!(g.life(P1), 20 - g.pt(skeleton).0, "{}", g.log());
    g.next_main();
    assert!(g.has(skeleton, Keyword::Haste) && !g.has(skeleton, Keyword::Trample));
}

/// Ranger's Guile ("gains hexproof until end of turn") twice on Lumberknot,
/// which has hexproof: its controller may still target it, the opponent not;
/// and the next turn it is as printed.
#[test]
fn hexproof_three_times_is_hexproof() {
    let mut g = rich(Step::PrecombatMain, P0);
    let knot = g.put("Lumberknot", P0);
    g.put("Kalonian Tusker", P0);
    let guiles = [g.hand("Ranger's Guile", P0), g.hand("Ranger's Guile", P0), g.hand("Ranger's Guile", P0)];
    let volley = g.hand("Brimstone Volley", P1);
    g.start();
    g.cast(P0, guiles[0], &[obj(knot)]);
    g.resolve_top();
    assert!(g.offered(guiles[1], knot));
    g.cast(P0, guiles[1], &[obj(knot)]);
    g.resolve_top();
    g.give_priority(P1);
    assert!(!g.offered(volley, knot));
    g.next_main();
    assert!(g.has(knot, Keyword::Hexproof) && !g.offered(volley, knot));
    g.give_priority(P0);
    assert!(g.offered(guiles[2], knot));
}

/// Gruesome Deformity ("Enchanted creature has intimidate") on Spectral
/// Rider, white and with intimidate: a white creature may block it, a green
/// one may not.
#[test]
fn intimidate_twice_is_intimidate() {
    let mut g = rich(Step::PrecombatMain, P0);
    let rider = g.put("Spectral Rider", P0);
    let deformity = g.hand("Gruesome Deformity", P0);
    let white = g.put("Elder Cathar", P1);
    let green = g.put("Kalonian Tusker", P1);
    g.start();
    g.cast(P0, deformity, &[obj(rider)]);
    g.resolve_top();
    g.attack(&[rider]);
    g.advance_to(Step::DeclareBlockers);
    assert_eq!([white, green].map(|b| g.may_block(b, rider)), [true, false]);
}

/// Spidery Grasp ("gains reach until end of turn") on Somberwald Spider,
/// which has reach: it blocks the flier, this turn and the next.
#[test]
fn reach_twice_is_reach() {
    let mut g = rich(Step::PrecombatMain, P0);
    let geist = g.put("Chapel Geist", P0);
    let spider = g.put("Somberwald Spider", P1);
    let grasp = g.hand("Spidery Grasp", P1);
    g.start();
    g.cast(P1, grasp, &[obj(spider)]);
    g.resolve_top();
    g.attack(&[geist]);
    g.advance_to(Step::DeclareBlockers);
    assert!(g.may_block(spider, geist));
    g.next_main();
    g.next_main();
    g.attack(&[geist]);
    g.advance_to(Step::DeclareBlockers);
    assert!(g.may_block(spider, geist));
}

/// Traitorous Blood ("gains trample") on Feral Ridgewolf (1/2 trample) with
/// a Moment of Heroism (3/4), blocked by a Kessig Wolf (3/1): what is over
/// lethal goes to the player once.
#[test]
fn trample_twice_is_trample() {
    let mut g = rich(Step::PrecombatMain, P0);
    let wolf = g.put("Feral Ridgewolf", P1);
    let blood = g.hand("Traitorous Blood", P0);
    let heroism = g.hand("Moment of Heroism", P0);
    let blocker = g.put("Kessig Wolf", P1);
    g.start();
    g.cast(P0, blood, &[obj(wolf)]);
    g.resolve_top();
    g.cast(P0, heroism, &[obj(wolf)]);
    g.resolve_top();
    assert_eq!((g.pt(wolf), g.pt(blocker)), ((3, 4), (3, 1)));
    g.attack(&[wolf]);
    g.block(&[(blocker, wolf)]);
    while g.state.awaiting_action.is_none() { g.pass(); }
    let (who, ResolutionChoiceKind::AssignCombatDamage { min, max, lethal, .. }) = g.prompt() else { panic!("{:?}", g.prompt()) };
    assert_eq!((who, min, max, lethal), (P0, 1, 3, 1));
    g.answer(ResolvedChoice::ChosenIndex(0, "1 to the blocker, 2 on".into()));
    g.advance_to(Step::EndCombat);
    assert_eq!((g.life(P1), g.zone(blocker)), (18, Some(Zone::Graveyard)), "{}", g.log());
}

/// Two Intangible Virtues ("Creature tokens you control get +1/+1 and have
/// vigilance"): a token attacks and stays untapped, and one of the two gone
/// it still does.
#[test]
fn vigilance_twice_is_vigilance() {
    let mut g = rich(Step::PrecombatMain, P0);
    let virtues = [g.put("Intangible Virtue", P0), g.put("Intangible Virtue", P0)];
    let moan = g.hand("Moan of the Unhallowed", P0);
    let naturalize = g.hand("Naturalize", P0);
    g.start();
    g.cast(P0, moan, &[]);
    g.resolve_top();
    g.next_main();
    g.next_main();
    let zombies = g.named("Zombie Token", P0);
    assert_eq!(zombies.len(), 2);
    g.attack(&[zombies[0]]);
    assert!(!g.state.get_object(zombies[0]).unwrap().tapped);
    g.advance_to(Step::PostcombatMain);
    g.cast(P0, naturalize, &[obj(virtues[0])]);
    g.resolve_top();
    g.next_main();
    g.next_main();
    g.attack(&[zombies[1]]);
    assert!(!g.state.get_object(zombies[1]).unwrap().tapped);
    assert_eq!(g.pt(zombies[1]), (3, 3));
}

// ---------------------------------------------------------------------------
// CR 701.2a: "Only an object's controller (or its owner, if it doesn't have a
// controller) can activate its activated ability unless the object
// specifically says otherwise."
// ---------------------------------------------------------------------------

/// Traitorous Blood takes a Kessig Wolf: its first strike is its new
/// controller's to activate and not its owner's, until the turn ends.
#[test]
fn a_taken_creatures_ability_is_its_controllers() {
    let mut g = rich(Step::PrecombatMain, P0);
    let wolf = g.put("Kessig Wolf", P1);
    let blood = g.hand("Traitorous Blood", P0);
    g.start();
    assert!(g.activation(wolf, &[]).is_none());
    g.cast(P0, blood, &[obj(wolf)]);
    g.resolve_top();
    g.give_priority(P0);
    assert!(g.activation(wolf, &[]).is_some());
    g.give_priority(P1);
    assert!(g.activation(wolf, &[]).is_none());
    g.next_main();
    assert_eq!(g.holder(), P1);
    assert!(g.activation(wolf, &[]).is_some());
}

// ---------------------------------------------------------------------------
// CR 701.27g: "If an activated or triggered ability of a permanent that isn't
// a delayed triggered ability of that permanent tries to transform it, the
// permanent does so only if it hasn't transformed or converted since the
// ability was put onto the stack."
// ---------------------------------------------------------------------------

/// Two creatures of Thraben Sentry's controller die at once ("Whenever
/// another creature you control dies, you may transform this creature"): two
/// abilities, and only the first to resolve turns the Sentry over.
#[test]
fn the_second_of_two_transform_abilities_does_nothing() {
    let mut g = rich(Step::PrecombatMain, P0);
    let sentry = g.put("Thraben Sentry", P0);
    g.put("Ashmouth Hound", P0);
    g.put("Kessig Wolf", P0);
    let guile = g.hand("Ranger's Guile", P0);
    let temblor = g.hand("Rolling Temblor", P0);
    g.start();
    g.cast(P0, guile, &[obj(sentry)]);
    g.resolve_top();
    g.cast(P0, temblor, &[]);
    g.resolve_top();
    if let Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseTriggerOrder { .. }, .. }) = &g.state.awaiting_action {
        g.answer(ResolvedChoice::ChosenOrder(vec![0, 1]));
    }
    assert_eq!(g.state.stack.len(), 2, "{}", g.log());
    for left in [1, 0] {
        g.resolve_top();
        if g.state.awaiting_action.is_some() { g.answer(ResolvedChoice::YesNoDecision(true)); }
        assert_eq!((g.state.stack.len(), g.name(sentry)), (left, "Thraben Militia".into()), "{}", g.log());
    }
}

/// An ability of `human` on the stack, set off or activated by `put_there`,
/// that would transform it; Moonmist in response turns it over, and the
/// ability, resolved with every answer "yes", does not turn it back.
fn transformed_in_response(human: &str, back: &str, put_there: impl Fn(&mut Game, ObjectId)) {
    let mut g = rich(Step::PrecombatMain, P1);
    let id = g.put(human, P0);
    let moonmist = g.hand("Moonmist", P0);
    let discard = g.hand("Kalonian Tusker", P0);
    g.start();
    put_there(&mut g, id);
    assert_eq!((g.state.stack.len(), g.name(id)), (1, human.into()), "{}", g.log());
    g.cast(P0, moonmist, &[]);
    g.resolve_top();
    assert_eq!((g.state.stack.len(), g.name(id)), (1, back.into()), "{}", g.log());
    g.resolve_top();
    let mut asked = Vec::new();
    while let Some(AwaitingAction::ResolutionChoice { choice, .. }) = g.state.awaiting_action.clone() {
        asked.push(format!("{choice:?}"));
        g.answer(match choice {
            ResolutionChoiceKind::YesNo { .. } => ResolvedChoice::YesNoDecision(true),
            ResolutionChoiceKind::ChooseCardFromHand { cards, .. } if cards.contains(&discard) => ResolvedChoice::ChosenCard(discard),
            other => panic!("{other:?}"),
        });
    }
    println!("{human}: {asked:?}\n{}", g.log());
    assert_eq!((g.state.stack.len(), g.name(id)), (0, back.into()), "{}", g.log());
}

/// Civilized Scholar's activated ability with a creature card discarded;
/// Cloistered Youth's upkeep ability, a "you may"; Delver of Secrets' with
/// an instant card revealed; and a werewolf's after a turn without a spell.
#[test]
fn an_ability_that_would_transform_what_has_transformed_does_nothing() {
    transformed_in_response("Civilized Scholar", "Homicidal Brute", |g, id| {
        g.next_main();
        g.activate(P0, id, &[]);
    });
    for (human, back) in [("Cloistered Youth", "Unholy Fiend"), ("Delver of Secrets", "Insectile Aberration"), ("Village Ironsmith", "Ironfang")] {
        transformed_in_response(human, back, |g, _| {
            let top = g.library("Moonmist", P0, 1)[0];
            g.state.get_player_mut(P0).library_order.retain(|&c| c != top);
            g.state.get_player_mut(P0).library_order.insert(0, top);
            while g.state.stack.is_empty() { g.pass_or_declare_nothing(); }
        });
    }
}

// ---------------------------------------------------------------------------
// CR 712.8c: "Only the face that will be face up on the stack is evaluated to
// determine if it can be cast."
// CR 201.4d: "If a player wants to choose the name of the back face of a
// double-faced card, the player may do so."
// ---------------------------------------------------------------------------

/// Nevermore ("Spells with the chosen name can't be cast") naming the back
/// face of each double-faced card of the pool with that card in a hand: it
/// may be cast; naming the front face, it may not.
#[test]
fn nevermore_naming_a_back_face_stops_nothing() {
    let registry = registry();
    let faces: Vec<(String, String)> = {
        let all: Vec<(&str, _, bool)> = registry.faces().collect();
        all.iter().filter(|(_, _, back)| !back).filter_map(|(front, id, _)|
            all.iter().find(|(_, i, back)| i == id && *back).map(|(b, _, _)| (front.to_string(), b.to_string()))).collect()
    };
    assert!(faces.len() >= 20, "{faces:?}");
    for (front, back) in &faces {
        for (named, castable) in [(back, true), (front, false)] {
            let mut g = Game::new(Step::PrecombatMain, P1);
            g.lands("Plains", P1, 3);
            for land in ["Plains", "Island", "Swamp", "Mountain", "Forest"] { g.lands(land, P0, 3); }
            for who in [P0, P1] { g.library("Forest", who, 3); }
            let nevermore = g.hand("Nevermore", P1);
            let card = g.hand(front, P0);
            g.start();
            g.cast(P1, nevermore, &[]);
            g.resolve_top();
            let ResolutionChoiceKind::ChooseCardName { options, .. } = g.prompt().1 else { panic!("{:?}", g.prompt()) };
            let at = options.iter().position(|o| o == named).unwrap_or_else(|| panic!("{named} is not offered"));
            g.answer(ResolvedChoice::ChosenIndex(at, named.clone()));
            g.next_main();
            assert_eq!(g.holder(), P0);
            let offered = g.legal().castable_spells.iter().any(|c| c.object_id == card);
            assert_eq!(offered, castable, "{front} // {back} with {named} named");
        }
    }
    println!("{} double-faced cards", faces.len());
}

// ---------------------------------------------------------------------------
// CR 712.11: "A double-faced card put onto the battlefield from a zone other
// than the stack enters the battlefield with its front face up by default."
// ---------------------------------------------------------------------------

/// Fiend Hunter exiles a Terror of Kruin Pass and leaves: Kruin Outlaw
/// returns.
#[test]
fn a_transformed_card_comes_back_front_face_up() {
    let mut g = rich(Step::PrecombatMain, P0);
    let outlaw = g.put("Kruin Outlaw", P1);
    let moonmist = g.hand("Moonmist", P0);
    let hunter = g.hand("Fiend Hunter", P0);
    let departure = g.hand("Silent Departure", P0);
    g.start();
    g.cast(P0, moonmist, &[]);
    g.resolve_top();
    assert_eq!(g.name(outlaw), "Terror of Kruin Pass");
    g.cast(P0, hunter, &[]);
    g.resolve_top();
    while g.state.awaiting_action.is_none() { g.pass(); }
    g.choose(outlaw);
    assert_eq!((g.zone(outlaw), g.name(outlaw)), (Some(Zone::Exile), "Kruin Outlaw".into()), "{}", g.log());
    g.cast(P0, departure, &[obj(hunter)]);
    g.resolve_all();
    assert_eq!((g.zone(outlaw), g.name(outlaw), g.pt(outlaw)),
        (Some(Zone::Battlefield), "Kruin Outlaw".into(), (2, 2)), "{}", g.log());
}

// ---------------------------------------------------------------------------
// CR 712.6a: "While a double-faced card is outside the game or in a zone
// other than the battlefield or stack, it has only the characteristics of its
// front face."
// ---------------------------------------------------------------------------

/// Terror of Kruin Pass (3/3) dies, and Corpse Lunge ("exile a creature card
/// from your graveyard. Corpse Lunge deals damage equal to the exiled card's
/// power") exiles Kruin Outlaw, of power 2.
#[test]
fn a_transformed_creature_that_died_has_its_front_faces_power() {
    let mut g = rich(Step::PrecombatMain, P0);
    let outlaw = g.put("Kruin Outlaw", P0);
    let target = g.put("Kindercatch", P1);
    let moonmist = g.hand("Moonmist", P0);
    let volley = g.hand("Brimstone Volley", P0);
    let lunge = g.hand("Corpse Lunge", P0);
    g.start();
    g.cast(P0, moonmist, &[]);
    g.resolve_top();
    assert_eq!(g.pt(outlaw), (3, 3));
    g.cast(P0, volley, &[obj(outlaw)]);
    g.resolve_top();
    assert_eq!((g.zone(outlaw), g.name(outlaw)), (Some(Zone::Graveyard), "Kruin Outlaw".into()), "{}", g.log());
    g.cast(P0, lunge, &[obj(target)]);
    if g.state.awaiting_action.is_some() { g.answer(ResolvedChoice::ChosenExileSet(vec![outlaw])); }
    g.resolve_top();
    assert_eq!(g.zone(outlaw), Some(Zone::Exile));
    assert_eq!(g.state.get_object(target).unwrap().damage_marked, 2, "{}", g.log());
}

// ---------------------------------------------------------------------------
// CR 701.3d: "If an Aura, Equipment, or Fortification that was attached to an
// object or player ceases to be attached to it, that counts as 'becoming
// unattached [from that object or player]'; this includes if ... the object
// leaves the zone it was in"
// ---------------------------------------------------------------------------

/// The equipped creature returned to its owner's hand and cast again: the
/// Pitchfork stayed on the battlefield, on nothing, and is on nothing still.
#[test]
fn an_equipment_whose_creature_left_is_on_nothing() {
    let mut g = rich(Step::PrecombatMain, P0);
    let tusker = g.put("Kalonian Tusker", P0);
    let fork = g.put("Sharpened Pitchfork", P0);
    let departure = g.hand("Silent Departure", P0);
    g.start();
    g.activate(P0, fork, &[obj(tusker)]);
    g.resolve_top();
    assert_eq!(g.state.get_object(fork).unwrap().attached_to, Some(tusker));
    g.cast(P0, departure, &[obj(tusker)]);
    g.resolve_top();
    let on = |g: &Game| (g.zone(fork), g.state.get_object(fork).unwrap().attached_to);
    assert_eq!((g.zone(tusker), on(&g)), (Some(Zone::Hand), (Some(Zone::Battlefield), None)), "{}", g.log());
    g.cast(P0, tusker, &[]);
    g.resolve_top();
    assert_eq!((g.zone(tusker), on(&g)), (Some(Zone::Battlefield), (Some(Zone::Battlefield), None)));
    assert!(!g.has(tusker, Keyword::FirstStrike));
}
