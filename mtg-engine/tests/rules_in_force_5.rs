//! Rules of the sections 600-616 and 703-705 of the Comprehensive Rules in
//! force (effective November 6, 2026) that no proof played as a game, each
//! played through the engine's own game loop: every action goes in through
//! `resume_game_loop`, which checks that it is one the engine offers and
//! performs state-based actions and trigger collection before the next
//! player is asked. Each test asserts what the rule wants.

mod common;
use common::*;
use mtg_engine::actions::{Action, CombatPrompt, ResolvedChoice, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine::{self, LegalActions};
use mtg_engine::state::{AwaitingAction, GameResult, ResolutionChoiceKind, StackEntry};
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

/// Everything on the stack resolves, each "you may" answered yes and each
/// optional target taken.
fn empty_the_stack(g: &mut Game) {
    while !g.state.stack.is_empty() || g.state.awaiting_action.is_some() {
        match &g.state.awaiting_action {
            None => g.resolve_top(),
            Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::YesNo { .. }, .. }) =>
                g.answer(ResolvedChoice::YesNoDecision(true)),
            Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseTarget { options, .. }, .. }) => {
                let first = options[0].clone();
                g.answer(ResolvedChoice::ChosenTarget(Some(first)));
            }
            other => panic!("{other:?}\n{}", g.log()),
        }
    }
}

// ---------------------------------------------------------------------------
// CR 602.5b: "If an activated ability has a restriction on its use (for
// example, "Activate only once each turn"), the restriction continues to
// apply to that object even if its controller changes."
// ---------------------------------------------------------------------------

/// p1's Darkthicket Wolf, its ability used by p1 in p0's turn or not, then
/// taken by p0 with Traitorous Blood: whether p0 is offered the ability.
fn the_taker_of_the_wolf_is_offered_its_ability(used: bool) -> bool {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let wolf = g.put("Darkthicket Wolf", P1);
    g.lands("Forest", P1, 6);
    g.lands("Mountain", P0, 3);
    g.lands("Forest", P0, 3);
    let blood = g.hand("Traitorous Blood", P0);
    g.library("Forest", P0, 3);
    g.library("Forest", P1, 3);
    g.start();
    if used {
        g.activate(P1, wolf, &[]);
        assert!(g.activation(wolf, &[]).is_none(), "not offered to p1 twice in a turn");
        g.resolve_top();
        assert_eq!(g.pt(wolf), (4, 4));
    }
    g.cast(P0, blood, &[obj(wolf)]);
    g.resolve_top();
    assert_eq!(g.state.get_object(wolf).unwrap().controller, P0);
    assert_eq!(g.holder(), P0);
    let offered = g.activation(wolf, &[]).is_some();
    // In the next turn it is p1's again, and unused.
    g.next_main();
    g.give_priority(P1);
    assert_eq!(g.state.get_object(wolf).unwrap().controller, P1);
    assert!(g.activation(wolf, &[]).is_some(), "a new turn");
    offered
}

#[test]
fn control_the_taker_of_an_unused_wolf_may_use_it() { assert!(the_taker_of_the_wolf_is_offered_its_ability(false)); }

#[test]
fn a_wolf_used_this_turn_is_used_for_its_next_controller_too() {
    assert!(!the_taker_of_the_wolf_is_offered_its_ability(true), "CR 602.5b");
}

/// The same with Olivia Voldaren, who keeps what she takes: p0 may use the
/// Wolf p1 used only once the turn is over.
#[test]
fn a_wolf_olivia_takes_is_offered_to_her_controller_in_the_next_turn() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let olivia = g.put("Olivia Voldaren", P0);
    let wolf = g.put("Darkthicket Wolf", P1);
    g.lands("Forest", P1, 3);
    g.lands("Mountain", P0, 2);
    g.lands("Swamp", P0, 5);
    g.lands("Forest", P0, 3);
    g.library("Forest", P0, 3);
    g.library("Forest", P1, 3);
    g.start();
    g.activate(P1, wolf, &[]);
    g.resolve_top();
    // "Olivia deals 1 damage to another target creature. That creature
    // becomes a Vampire", then "Gain control of target Vampire".
    for index in [0, 1] {
        let action = g.legal().actions.iter().find(|a| matches!(a,
            Action::ActivateAbility { object_id, ability_index, targets, .. }
                if *object_id == olivia && *ability_index == index && targets.as_slice() == [obj(wolf)]))
            .unwrap_or_else(|| panic!("ability {index} at the Wolf\n{}", g.log())).clone();
        g.act(P0, &action);
        g.resolve_top();
    }
    assert_eq!(g.state.get_object(wolf).unwrap().controller, P0, "{}", g.log());
    assert!(g.activation(wolf, &[]).is_none(), "used this turn, whoever used it (CR 602.5b)");
    g.next_main();
    g.give_priority(P0);
    assert!(g.activation(wolf, &[]).is_some(), "a new turn");
}

// ---------------------------------------------------------------------------
// CR 603.2a: "Effects that preclude abilities from being activated don't
// affect them [triggered abilities]."
// ---------------------------------------------------------------------------

/// p1's Galvanic Juggernaut, tapped, sees p0's Bears die, with Stony Silence
/// out or not: whether it untaps.
#[test]
fn an_artifacts_triggered_ability_triggers_under_stony_silence() {
    for silence in [None, Some(P0), Some(P1)] {
        let mut g = Game::new(Step::PrecombatMain, P0);
        let juggernaut = g.put("Galvanic Juggernaut", P1);
        g.state.get_object_mut(juggernaut).unwrap().tapped = true;
        let ring = g.put("Sol Ring", P1);
        let bears = g.put("Grizzly Bears", P0);
        if let Some(p) = silence { g.put("Stony Silence", p); }
        g.lands("Mountain", P1, 1);
        let bolt = g.hand("Lightning Bolt", P1);
        g.start();
        g.cast(P1, bolt, &[obj(bears)]);
        g.resolve_top();
        assert_eq!(g.triggers().iter().map(|t| t.0).collect::<Vec<_>>(), [juggernaut], "CR 603.2a, {silence:?}");
        g.resolve_top();
        assert!(!g.state.get_object(juggernaut).unwrap().tapped, "{silence:?}");
        g.give_priority(P1);
        let taps = g.legal().actions.iter().any(|a| matches!(a, Action::ActivateManaAbility { object_id, .. } if *object_id == ring));
        assert_eq!(taps, silence.is_none(), "the Ring's ability is an activated one");
    }
}

// ---------------------------------------------------------------------------
// CR 603.6a: "Each time an event puts one or more permanents onto the
// battlefield, all permanents on the battlefield (including the newcomers)
// are checked for any enters-the-battlefield triggers that match the event."
// Stitcher's Apprentice (2018-12-07): "Any abilities that trigger on the
// Homunculus token entering the battlefield will resolve after you've
// sacrificed a creature."
// ---------------------------------------------------------------------------

/// Stitcher's Apprentice makes a Homunculus beside a Mentor of the Meek, and
/// the creature sacrificed is what `which` says. How many cards p0 draws.
fn cards_drawn_for_the_homunculus(which: &str) -> usize {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let mentor = g.put("Mentor of the Meek", P0);
    let apprentice = g.put("Stitcher's Apprentice", P0);
    g.lands("Island", P0, 3);
    g.library("Forest", P0, 5);
    g.start();
    g.activate(P0, apprentice, &[]);
    g.resolve_top();
    let victim = match (which, g.prompt().1) {
        ("the Mentor", _) => mentor,
        ("the Apprentice", _) => apprentice,
        (_, ResolutionChoiceKind::ChooseTarget { options, .. }) => options.iter().find_map(|t| match t {
            Target::Object(id) if *id != mentor && *id != apprentice => Some(*id), _ => None }).expect("the token"),
        (_, other) => panic!("{other:?}"),
    };
    g.choose(victim);
    println!("{which}: stack {:?}, awaiting {:?}\n{}", g.triggers(), g.state.awaiting_action, g.log());
    let before = g.hand_size(P0);
    empty_the_stack(&mut g);
    g.hand_size(P0) - before
}

#[test]
fn control_the_mentor_sees_the_homunculus_enter() { assert_eq!(cards_drawn_for_the_homunculus("the Apprentice"), 1); }

#[test]
fn the_mentor_sees_a_homunculus_that_is_sacrificed_at_once() { assert_eq!(cards_drawn_for_the_homunculus("the token"), 1); }

#[test]
fn a_mentor_sacrificed_for_the_homunculus_saw_it_enter() { assert_eq!(cards_drawn_for_the_homunculus("the Mentor"), 1); }

// ---------------------------------------------------------------------------
// CR 603.7e: "If an activated or triggered ability creates a delayed triggered
// ability, the source of that delayed triggered ability is the same as the
// source of that other ability. The controller of that delayed triggered
// ability is the player who controlled that other ability as it resolved."
// ---------------------------------------------------------------------------

/// Geist of Saint Traft attacks and is dead by the end of combat, or not: its
/// Angel is exiled then all the same, by an ability of the Geist's that its
/// controller has. The Geist, whose Angel is a token, has hexproof, and dies
/// to a Kalonian Tusker's block.
#[test]
fn a_dead_geists_angel_is_exiled_at_end_of_combat() {
    for blocked in [false, true] {
        let mut g = Game::new(Step::PrecombatMain, P0);
        let geist = g.put("Geist of Saint Traft", P0);
        let tusker = g.put("Kalonian Tusker", P1);
        g.start();
        g.attack(&[geist]);
        g.resolve_top();
        let angel = g.state.objects_in_id_order().iter().find(|o| o.is_token).expect("an Angel").id;
        g.block(if blocked { vec![(tusker, geist)] } else { vec![] }.as_slice());
        g.advance_to(Step::EndCombat);
        let ability = g.state.stack.iter().find_map(StackEntry::as_trigger).expect("the Angel's exile").clone();
        println!("blocked {blocked}: Geist in {:?}, {ability:?}\n{}", g.zone(geist), g.log());
        assert_eq!(g.zone(geist), Some(if blocked { Zone::Graveyard } else { Zone::Battlefield }), "test setup");
        assert_eq!(g.state.stack.len(), 1);
        assert_eq!((ability.source.id, ability.source.controller), (geist, P0), "CR 603.7e");
        g.resolve_top();
        assert_ne!(g.zone(angel), Some(Zone::Battlefield), "exiled, the Geist dead or not");
    }
}

// ---------------------------------------------------------------------------
// CR 607.2a: "The second ability refers only to cards in the exile zone that
// were put there as a result of an instruction to exile them in the first
// ability."
// ---------------------------------------------------------------------------

/// Two Fiend Hunters, each cast and each exiling a creature of p1's; then the
/// one `first` says dies. What is back on the battlefield.
fn two_hunters_one_dies(first: bool) -> (bool, bool) {
    let mut g = Game::new(Step::PrecombatMain, P0);
    g.lands("Plains", P0, 6);
    g.lands("Swamp", P1, 2);
    let bears = g.put("Grizzly Bears", P1);
    let tusker = g.put("Kalonian Tusker", P1);
    let h1 = g.hand("Fiend Hunter", P0);
    let h2 = g.hand("Fiend Hunter", P0);
    let blade = g.hand("Doom Blade", P1);
    g.start();
    for (hunter, prey) in [(h1, bears), (h2, tusker)] {
        g.cast(P0, hunter, &[]);
        g.resolve_top();
        g.choose_if_asked(prey);
        empty_the_stack(&mut g);
        assert_eq!(g.zone(prey), Some(Zone::Exile), "{}", g.log());
    }
    g.cast(P1, blade, &[obj(if first { h1 } else { h2 })]);
    g.resolve_top();
    empty_the_stack(&mut g);
    (g.zone(bears) == Some(Zone::Battlefield), g.zone(tusker) == Some(Zone::Battlefield))
}

#[test]
fn each_fiend_hunter_gives_back_only_what_it_exiled() {
    assert_eq!(two_hunters_one_dies(true), (true, false));
    assert_eq!(two_hunters_one_dies(false), (false, true));
}

// ---------------------------------------------------------------------------
// CR 608.2k: "If an ability's effect refers to a specific untargeted object
// that has been previously referred to by that ability's cost or trigger
// condition, it still affects that object even if the object has changed
// characteristics."
// ---------------------------------------------------------------------------

/// p0's `attacker` is blocked by p1's Villagers of Estwald, and in response to
/// its ability p1's Moonmist turns the Villagers to the Howlpack of Estwald.
fn moonmist_in_response_to(attacker: &str, seed: Option<u64>) -> (Game, ObjectId) {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let attacker = g.put(attacker, P0);
    let villagers = g.put("Villagers of Estwald", P1);
    g.lands("Forest", P1, 2);
    let mist = g.hand("Moonmist", P1);
    g.start();
    g.attack(&[attacker]);
    g.block(&[(villagers, attacker)]);
    if g.triggers().is_empty() { g.advance_to(Step::CombatDamage); }
    assert_eq!(g.triggers().len(), 1, "{}", g.log());
    g.cast(P1, mist, &[]);
    g.resolve_top();
    assert_eq!(g.state.name_of(villagers, &g.reg), "Howlpack of Estwald");
    if let Some(seed) = seed { g.state.rng_state = seed; }
    g.resolve_top();
    (g, villagers)
}

#[test]
fn ashmouth_hound_damages_the_blocker_it_was_blocked_by_whatever_it_has_become() {
    let (g, howlpack) = moonmist_in_response_to("Ashmouth Hound", None);
    assert_eq!(g.state.get_object(howlpack).unwrap().damage_marked, 1, "{}", g.log());
}

#[test]
fn creepy_doll_destroys_the_creature_it_damaged_whatever_it_has_become() {
    let mut won = 0;
    for seed in 0..16 {
        let (g, howlpack) = moonmist_in_response_to("Creepy Doll", Some(seed));
        let mut coin = g.state.clone();
        coin.rng_state = seed;
        let win = coin.flip_coin();
        won += u32::from(win);
        assert_eq!(g.zone(howlpack) == Some(Zone::Graveyard), win, "seed {seed}\n{}", g.log());
    }
    assert!(won > 0 && won < 16, "both sides of the coin");
}

// ---------------------------------------------------------------------------
// CR 614.7a: "If a source would deal 0 damage, it does not deal damage at all.
// Replacement effects that would increase the damage dealt by that source
// [...] have no event to replace, so they have no effect."
// ---------------------------------------------------------------------------

/// A Grizzly Bears with Inquisitor's Flail, of power 2 or of less than 0 under
/// Sensory Deprivation, is blocked by an Unbreathing Horde with two counters:
/// the Horde prevents the damage it is dealt and loses a counter for it, and
/// for none loses none.
#[test]
fn a_creature_of_no_power_takes_no_counter_from_a_horde() {
    for (deprived, left) in [(false, 1), (true, 2)] {
        let mut g = Game::new(Step::PrecombatMain, P0);
        let bears = g.put("Grizzly Bears", P0);
        let flail = g.put("Inquisitor's Flail", P0);
        g.state.get_object_mut(flail).unwrap().attached_to = Some(bears);
        if deprived {
            let aura = g.put("Sensory Deprivation", P1);
            g.state.get_object_mut(aura).unwrap().attached_to = Some(bears);
        }
        let horde = g.put("Unbreathing Horde", P1);
        g.state.add_counters(horde, CounterType::PlusOnePlusOne, 2);
        g.start();
        assert_eq!(g.pt(bears).0, if deprived { -1 } else { 2 }, "test setup");
        g.attack(&[bears]);
        g.block(&[(horde, bears)]);
        g.advance_to(Step::EndCombat);
        assert_eq!(counters_of(&g.state, horde, CounterType::PlusOnePlusOne), left, "{}", g.log());
    }
}

// ---------------------------------------------------------------------------
// CR 614.12, 616.1c: what a creature would be on the battlefield, once the
// copy effect has been applied, says which other effects apply to it.
// ---------------------------------------------------------------------------

/// Doomed Traveler, a Human, cast with a Dearly Departed in p0's graveyard and
/// Essence of the Wild out or not: its size and its +1/+1 counters.
#[test]
fn a_human_that_enters_as_an_essence_gets_no_counter_from_dearly_departed() {
    for essence in [false, true] {
        let mut g = Game::new(Step::PrecombatMain, P0);
        g.graveyard("Dearly Departed", P0);
        if essence { g.put("Essence of the Wild", P0); }
        g.lands("Plains", P0, 1);
        let traveler = g.hand("Doomed Traveler", P0);
        g.start();
        g.cast(P0, traveler, &[]);
        g.resolve_top();
        assert_eq!(counters_of(&g.state, traveler, CounterType::PlusOnePlusOne), u32::from(!essence), "{}", g.log());
        assert_eq!(g.pt(traveler), if essence { (6, 6) } else { (2, 2) });
    }
}

/// Grimoire of the Dead puts a Dearly Departed and a Human onto the
/// battlefield from one graveyard at once. The effect that gives the Human a
/// counter is there as the event would happen (CR 614.4, 614.12).
#[test]
fn a_human_raised_with_dearly_departed_enters_with_its_counter() {
    for departed_first in [false, true] {
        let mut g = Game::new(Step::PrecombatMain, P0);
        let grimoire = g.put("Grimoire of the Dead", P0);
        g.state.add_counters(grimoire, CounterType::Study, 3);
        let ids = if departed_first {
            let d = g.graveyard("Dearly Departed", P0);
            (g.graveyard("Doomed Traveler", P0), d)
        } else {
            let t = g.graveyard("Doomed Traveler", P0);
            (t, g.graveyard("Dearly Departed", P0))
        };
        g.start();
        g.raise_the_dead(P0, grimoire);
        println!("departed first {departed_first}\n{}", g.log());
        assert_eq!(g.zone(ids.1), Some(Zone::Battlefield));
        assert_eq!(g.pt(ids.0), (2, 2), "departed first: {departed_first}");
    }
}

// ---------------------------------------------------------------------------
// CR 616.1g: "one replacement or prevention effect may apply to an event, and
// another may apply to an event contained within the first event. In this case,
// the second effect can't be chosen until after the first effect has been
// chosen."
// ---------------------------------------------------------------------------

/// p0 has Parallel Lives and two unlike Essences of the Wild, one the copy an
/// Evil Twin made of p1's with the Twin's own ability beside: Midnight
/// Haunting's two Spirits are four, and then which Essence each enters as is
/// p0's to choose, one after another.
#[test]
fn each_token_parallel_lives_adds_enters_by_what_applies_to_it() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    g.put("Parallel Lives", P0);
    let theirs = g.put("Essence of the Wild", P1);
    let twin = enters_as_copy_of(&mut g.state, &g.reg, "Evil Twin", P0, Some(theirs));
    let plain = g.put("Essence of the Wild", P0);
    g.lands("Plains", P0, 3);
    let haunting = g.hand("Midnight Haunting", P0);
    g.start();
    g.cast(P0, haunting, &[]);
    g.resolve_top();
    let asked = [twin, plain, plain, twin];
    for essence in asked {
        assert!(g.state.objects.values().all(|o| !o.is_token), "none is there before all are chosen for");
        g.choose(essence);
    }
    assert!(g.state.awaiting_action.is_none(), "{:?}", g.state.awaiting_action);
    let view = mtg_engine::view::GameView::for_player(&g.state, P0, &g.reg);
    let tokens: Vec<((i32, i32), bool)> = g.state.objects_in_id_order().iter().filter(|o| o.is_token)
        .map(|o| (g.pt(o.id), view.battlefield.iter().any(|p| p.object_id == o.id && !p.granted_abilities.is_empty()))).collect();
    assert_eq!(tokens, asked.map(|e| ((6, 6), e == twin)), "{}", g.log());
}

// ---------------------------------------------------------------------------
// CR 614.17a: ""Can't" effects must exist before the appropriate event occurs
// -- they can't "go back in time" and change something that's already
// happened."
// ---------------------------------------------------------------------------

/// A creature with a Blazing Torch, which Vampires can't block, is blocked by
/// a Grizzly Bears that Olivia Voldaren makes a Vampire: it stays blocked.
#[test]
fn a_blocker_that_becomes_a_vampire_still_blocks_the_torch_bearer() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let tusker = g.put("Kalonian Tusker", P0);
    let torch = g.put("Blazing Torch", P0);
    g.state.get_object_mut(torch).unwrap().attached_to = Some(tusker);
    let crab = g.put("Fortress Crab", P1);
    let olivia = g.put("Olivia Voldaren", P1);
    g.lands("Mountain", P1, 2);
    g.start();
    g.attack(&[tusker]);
    g.block(&[(crab, tusker)]);
    g.activate(P1, olivia, &[obj(crab)]);
    g.resolve_top();
    assert!(g.state.has_subtype(crab, "Vampire", &g.reg), "{}", g.log());
    g.advance_to(Step::EndCombat);
    assert_eq!(g.state.get_player(P1).life, 20, "blocked, and no trample\n{}", g.log());
    assert_eq!(g.state.get_object(crab).unwrap().damage_marked, 4, "one of Olivia's and three of the Tusker's");
}

// ---------------------------------------------------------------------------
// CR 614.17c: "If an event can't happen, it can only be replaced by a
// self-replacement effect".
// ---------------------------------------------------------------------------

/// Manor Gargoyle under Skeletal Grimace, with a regeneration shield, is
/// Victim of Night's target twice: with defender it can't be destroyed, so
/// nothing replaces that, and the shield is there for the second.
#[test]
fn an_indestructible_creature_keeps_its_regeneration_shield() {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let gargoyle = g.put("Manor Gargoyle", P0);
    let grimace = g.put("Skeletal Grimace", P0);
    g.state.get_object_mut(grimace).unwrap().attached_to = Some(gargoyle);
    g.lands("Swamp", P0, 2);
    g.lands("Swamp", P1, 4);
    let first = g.hand("Victim of Night", P1);
    let second = g.hand("Victim of Night", P1);
    g.start();
    let shield = g.legal().actions.iter().find(|a| matches!(a,
        Action::ActivateAbility { object_id, .. } if *object_id == gargoyle)
        && g.reg.get(g.state.get_object(gargoyle).unwrap().card_id).is_some()
        && is_the_grimaces(&g, a, gargoyle)).expect("{B}: Regenerate this creature").clone();
    g.act(P0, &shield);
    g.resolve_top();
    let of = |g: &Game| { let o = g.state.get_object(gargoyle).unwrap(); (o.zone, o.tapped, o.regeneration_shields) };
    assert_eq!(of(&g), (Zone::Battlefield, false, 1), "{}", g.log());
    g.cast(P1, first, &[obj(gargoyle)]);
    g.resolve_top();
    assert_eq!(of(&g), (Zone::Battlefield, false, 1), "it can't be destroyed: nothing to replace (CR 614.17c)\n{}", g.log());
    // {1}: it loses defender, and with it indestructible.
    let flies = g.legal().actions.iter().find(|a| matches!(a,
        Action::ActivateAbility { object_id, .. } if *object_id == gargoyle) && !is_the_grimaces(&g, a, gargoyle))
        .expect("{1}: loses defender").clone();
    g.act(P0, &flies);
    g.resolve_top();
    g.cast(P1, second, &[obj(gargoyle)]);
    g.resolve_top();
    assert_eq!(of(&g), (Zone::Battlefield, true, 0), "now it is, and the shield replaces it\n{}", g.log());
}

/// Whether `action` is the ability Skeletal Grimace gives `host`, by what
/// playing it leaves on the stack.
fn is_the_grimaces(g: &Game, action: &Action, host: ObjectId) -> bool {
    let mut copy = Game { state: g.state.clone(), reg: registry() };
    copy.act(P0, action);
    copy.resolve_top();
    copy.state.get_object(host).unwrap().regeneration_shields > g.state.get_object(host).unwrap().regeneration_shields
}

// ---------------------------------------------------------------------------
// CR 616.1: "If two or more players have to make these choices at the same
// time, choices are made in APNAP order (see rule 101.4)."
// ---------------------------------------------------------------------------

/// Two attackers of p0's under Ghostly Possession, a Bears and a Horde, the
/// Bears blocked by a Horde of p1's and the Horde by p1's Bears: each player
/// has a Horde whose damage two effects would prevent. Who is asked, in order.
fn who_chooses_first(bears_first: bool) -> Vec<PlayerId> {
    let mut g = Game::new(Step::PrecombatMain, P0);
    let (bears, horde) = if bears_first {
        let b = g.put("Grizzly Bears", P0);
        (b, g.put("Unbreathing Horde", P0))
    } else {
        let h = g.put("Unbreathing Horde", P0);
        (g.put("Grizzly Bears", P0), h)
    };
    let their_horde = g.put("Unbreathing Horde", P1);
    let their_bears = g.put("Grizzly Bears", P1);
    for h in [horde, their_horde] { g.state.add_counters(h, CounterType::PlusOnePlusOne, 3); }
    for c in [bears, horde] {
        let aura = g.put("Ghostly Possession", P0);
        g.state.get_object_mut(aura).unwrap().attached_to = Some(c);
    }
    // They fly, enchanted: the blockers do too.
    for c in [their_horde, their_bears] {
        let aura = g.put("Spectral Flight", P1);
        g.state.get_object_mut(aura).unwrap().attached_to = Some(c);
    }
    g.start();
    g.attack(&[bears, horde]);
    g.block(&[(their_horde, bears), (their_bears, horde)]);
    while g.state.step == Step::DeclareBlockers && g.state.awaiting_action.is_none() { g.pass(); }
    let mut asked = vec![];
    while let Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseDamageEffect { options, description, .. }, .. }) = g.state.awaiting_action.clone() {
        println!("p{} is asked: {description} {options:?}", player.0);
        asked.push(player);
        // Unbreathing Horde's own effect, for its counter.
        let i = options.iter().position(|o| o.contains("counter")).expect("the Horde's");
        g.answer(ResolvedChoice::ChosenIndex(i, options[i].clone()));
    }
    for h in [horde, their_horde] {
        assert_eq!(counters_of(&g.state, h, CounterType::PlusOnePlusOne), 2, "{}", g.log());
    }
    asked
}

#[test]
fn the_active_player_chooses_first_among_effects_on_simultaneous_damage() {
    assert_eq!(who_chooses_first(false), [P0, P1]);
    assert_eq!(who_chooses_first(true), [P0, P1], "CR 616.1, 101.4");
}

// ---------------------------------------------------------------------------
// CR 704.5a: "If a player has 0 or less life, that player loses the game."
// ---------------------------------------------------------------------------

#[test]
fn a_spell_that_takes_the_last_life_ends_the_game() {
    for (life, over) in [(4, false), (3, true), (2, true)] {
        let mut g = Game::new(Step::PrecombatMain, P0);
        g.lands("Swamp", P0, 1);
        let bump = g.hand("Bump in the Night", P0);
        g.state.players[1].life = life;
        g.start();
        g.cast(P0, bump, &[Target::Player(P1)]);
        g.resolve_top();
        assert_eq!(g.state.result, over.then_some(GameResult::Winner(P0)), "from {life}\n{}", g.log());
    }
}

// ---------------------------------------------------------------------------
// CR 704.7: "If multiple state-based actions would have the same result at the
// same time, a single replacement effect will replace all of them."
// ---------------------------------------------------------------------------

/// Manor Skeleton, 1/1 with `shields` regeneration shields, blocks Typhoid
/// Rats: one damage, lethal (704.5g) and from deathtouch (704.5h) both.
#[test]
fn one_shield_answers_for_lethal_and_deathtouch_damage() {
    for shields in 0..3u32 {
        let mut g = Game::new(Step::PrecombatMain, P0);
        let rats = g.put("Typhoid Rats", P0);
        let skeleton = g.put("Manor Skeleton", P1);
        g.lands("Swamp", P1, 4);
        g.start();
        g.attack(&[rats]);
        g.block(&[(skeleton, rats)]);
        for _ in 0..shields {
            g.activate(P1, skeleton, &[]);
            g.resolve_top();
        }
        g.advance_to(Step::CombatDamage);
        let o = g.state.get_object(skeleton).unwrap();
        if shields == 0 {
            assert_eq!(o.zone, Zone::Graveyard);
        } else {
            assert_eq!((o.zone, o.tapped, o.regeneration_shields, o.damage_marked), (Zone::Battlefield, true, shields - 1, 0), "{}", g.log());
        }
    }
}
