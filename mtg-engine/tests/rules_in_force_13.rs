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
use mtg_engine::state::{AwaitingAction, ResolutionChoiceKind, StackEntry};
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
    fn graveyard(&mut self, name: &str, who: PlayerId) -> ObjectId { named_card_in_graveyard(&mut self.state, self.reg, name, who) }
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
    /// What is above `spell` on the stack resolves, and then `spell`.
    fn resolve(&mut self, spell: ObjectId) {
        while self.state.stack.iter().any(|s| matches!(s, StackEntry::Spell(id) if *id == spell)) { self.resolve_top(); }
    }
    /// Everything on the stack resolves, no question on the way.
    fn resolve_all(&mut self) { while !self.state.stack.is_empty() { self.resolve_top(); } }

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

    fn pt(&self, id: ObjectId) -> (i32, i32) {
        (self.state.effective_power(id, self.reg).unwrap(), self.state.effective_toughness(id, self.reg).unwrap())
    }
    fn zone(&self, id: ObjectId) -> Option<Zone> { self.state.get_object(id).map(|o| o.zone) }
    fn log(&self) -> String {
        self.state.game_log.iter().rev().take(40).rev().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}

// ---------------------------------------------------------------------------
// CR 611.2b: "Some continuous effects generated by the resolution of a spell
// or ability have durations worded 'for as long as . . . .'"
// CR 613.7: "An effect with an earlier timestamp is applied before an effect
// with a later timestamp." CR 613.7b: "A continuous effect generated by the
// resolution of a spell or ability receives a timestamp at the time it's
// created."
// CR 602.5a: "A creature's activated ability with the tap symbol ({T}) [...]
// can't be activated unless the creature has been under its controller's
// control since the start of their most recent turn. Ignore this rule for
// creatures with haste."
// ---------------------------------------------------------------------------

/// A control-changing effect as the rules have it: of `target`, to `to`,
/// until end of turn, or for as long as `to` controls `source`.
#[derive(Debug, Clone)]
struct Control { target: usize, to: usize, source: Option<usize> }

/// Who controls each of three Vampires, and since when, worked out from
/// CR 611.2b, 613.7 and 704.5j.
#[derive(Debug, Clone)]
struct Vampires {
    owner: [usize; 3],
    there: [bool; 3],
    /// In the order of their timestamps.
    effects: Vec<Control>,
    since: [u32; 3],
    haste: [bool; 3],
    now: u32,
    turn_began: [u32; 2],
}

impl Vampires {
    /// The latest effect on it says, and with none its owner has it.
    fn controller(&self, v: usize) -> usize {
        self.effects.iter().rev().find(|c| c.target == v).map_or(self.owner[v], |c| c.to)
    }
    /// Something changes what effects or permanents there are; those whose
    /// duration is over end, one after another; and whoever controls another
    /// Vampire than before does so from now on.
    fn change(&mut self, what: impl FnOnce(&mut Self)) {
        let had = [0, 1, 2].map(|v| self.controller(v));
        self.now += 1;
        what(self);
        loop {
            let over = self.effects.iter().position(|c| !self.there[c.target]
                || c.source.is_some_and(|s| !self.there[s] || self.controller(s) != c.to));
            match over { Some(i) => { self.effects.remove(i); } None => break }
        }
        for (v, had) in had.into_iter().enumerate() {
            if self.controller(v) != had { self.since[v] = self.now; }
        }
    }
    fn may_tap(&self, v: usize) -> bool {
        self.haste[v] || self.since[v] < self.turn_began[self.controller(v)]
    }
}

/// Three rounds of what may happen to a Bloodline Keeper and to the Olivia
/// Voldaren of each player, the turn after them ended twice over: after each
/// of them, who controls each, and whether they may use the Keeper's "{T}:
/// Create a 2/2 black Vampire creature token with flying".
#[test]
fn control_is_the_latest_effects_and_a_tap_ability_waits_for_a_turn_begun_with_it() {
    let reg = registry();
    every("a Bloodline Keeper of either player's and an Olivia Voldaren of each; three times over, one of: the active player casts \
           Traitorous Blood at any of the three, either player has an Olivia they control gain control of any of the three, the active \
           player destroys either Olivia with a Slayer of the Wicked, or the turn ends; whichever of two Olivias of one player they keep; and two more turns", |e| {
        const KEEPER: usize = 2;
        let first = e.of(2);
        let mut g = Game::new(&reg, Step::PrecombatMain, PlayerId(0));
        let o = [g.put("Olivia Voldaren", P0), g.put("Olivia Voldaren", P1), g.put("Bloodline Keeper", PlayerId(first as u8))];
        for who in BOTH {
            g.library("Forest", who, 10);
        }
        g.start();
        let mut m = Vampires { owner: [0, 1, first], there: [true; 3], effects: vec![], since: [0; 3], haste: [false; 3], now: 2, turn_began: [1; 2] };
        holds(&g, &m, o);
        for round in 0..5 {
            let active = g.state.active_player;
            let a = active.0 as usize;
            // What may happen now: a spell or an ability, by whom and at what.
            let mut may: Vec<(&str, usize, usize, usize)> = vec![("turn", a, 0, 0)];
            if round < 3 {
                for v in (0..3).filter(|&v| m.there[v]) { may.push(("blood", a, 0, v)); }
                for who in 0..2 {
                    for s in (0..2).filter(|&s| m.there[s] && m.controller(s) == who) {
                        for v in (0..3).filter(|&v| m.there[v]) { may.push(("olivia", who, s, v)); }
                    }
                }
                for v in (0..2).filter(|&v| m.there[v]) { may.push(("slayer", a, 0, v)); }
            }
            let (what, who, source, v) = if may.len() == 1 { may[0] } else { e.one(&may) };
            let actor = PlayerId(who as u8);
            match what {
                "blood" => {
                    g.fund(actor, 9);
                    let id = g.hand("Traitorous Blood", actor);
                    g.cast(actor, id, &[obj(o[v])]);
                    g.resolve_top();
                    m.change(|m| m.effects.push(Control { target: v, to: who, source: None }));
                    m.haste[v] = true;
                }
                "olivia" => {
                    g.give_priority(actor);
                    g.fund(actor, 9);
                    g.activate(actor, o[source], 1, &[obj(o[v])]);
                    g.resolve_top();
                    m.change(|m| m.effects.push(Control { target: v, to: who, source: Some(source) }));
                }
                "slayer" => {
                    g.fund(actor, 9);
                    let id = g.hand("Slayer of the Wicked", actor);
                    g.cast(actor, id, &[]);
                    g.resolve_top();
                    g.choose(obj(o[v]));
                    g.resolve_top();
                    g.choose(obj(o[v])); // "you may"
                    m.change(|m| { m.there[v] = false; });
                    m.haste[v] = false;
                }
                _ => {
                    g.next_main();
                    m.change(|m| m.effects.retain(|c| c.source.is_some()));
                    m.haste = [false; 3];
                    m.now += 1;
                    m.turn_began[1 - a] = m.now;
                }
            }
            // The legend rule (704.5j): a player with both Olivias keeps one.
            if m.there[0] && m.there[1] && m.controller(0) == m.controller(1) {
                let keep = e.of(2);
                assert_eq!(g.prompt().0, PlayerId(m.controller(0) as u8), "who is asked\n{}", g.log());
                g.choose(obj(o[keep]));
                m.change(|m| { m.there[1 - keep] = false; });
            }
            assert!(g.state.stack.is_empty() && g.state.awaiting_action.is_none(), "{:?}", g.state.awaiting_action);
            holds(&g, &m, o);
        }
        assert!(m.there[KEEPER]);
    });

    /// The board is as the model says, and the Keeper's ability is offered
    /// to its controller exactly when the rule lets them use it, and to the
    /// other player never.
    fn holds(g: &Game, m: &Vampires, o: [ObjectId; 3]) {
        for (v, &id) in o.iter().enumerate() {
            assert_eq!(g.zone(id) == Some(Zone::Battlefield), m.there[v], "{v} is there? {m:?}\n{}", g.log());
            if m.there[v] {
                assert_eq!(g.state.get_object(id).unwrap().controller.0 as usize, m.controller(v), "controller of {v}: {m:?}\n{}", g.log());
            }
        }
        let mut now = Game { state: g.state.clone(), reg: g.reg };
        for asked in 0..2 {
            if asked == 1 { now.pass(); }
            let who = now.holder().0 as usize;
            assert_eq!(now.activation(o[2], 0, &[]).is_some(), who == m.controller(2) && m.may_tap(2),
                "p{who} may tap the Keeper: {m:?}\n{}", now.log());
        }
    }
}

// ---------------------------------------------------------------------------
// CR 601.3: "A player can begin to cast a spell only if a rule or effect
// allows that player to cast it and no rule or effect prohibits that player
// from casting it."
// CR 602.5d: "Activated abilities that read 'Activate only as a sorcery' mean
// the player must follow the timing rules for casting a sorcery spell".
// CR 605.3a: "A player may activate an activated mana ability whenever they
// have priority". CR 605.3b: "An activated mana ability doesn't go on the
// stack". CR 605.5b: "A spell can never be a mana ability".
// ---------------------------------------------------------------------------

/// Every step in which players get priority, of either player's turn: what
/// the player who has it may do. A card that is no instant and has no flash,
/// from the hand or the graveyard, an equip ability and an ability that says
/// "only as a sorcery" only in their own main phase with nothing on the
/// stack; an instant, a card with flash and every other ability whenever they
/// have priority; and the player who does not have it nothing at all.
#[test]
fn what_is_done_as_a_sorcery_is_offered_in_its_own_players_main_phase_with_an_empty_stack_and_the_rest_with_priority() {
    const STEPS: [Step; 10] = [Step::Upkeep, Step::Draw, Step::PrecombatMain, Step::BeginCombat, Step::DeclareAttackers,
        Step::DeclareBlockers, Step::CombatDamage, Step::EndCombat, Step::PostcombatMain, Step::EndStep];
    // Each card, where it is, and whether it waits for the time of a sorcery.
    const HAND: [(&str, bool); 9] = [("Divination", true), ("Grizzly Bears", true), ("Traveler's Amulet", true), ("Glorious Anthem", true),
        ("Dead Weight", true), ("Garruk Relentless", true), ("Infernal Plunge", true), ("Geistflame", false), ("Village Bell-Ringer", false)];
    const GRAVEYARD: [(&str, bool); 3] = [("Travel Preparations", true), ("Skaab Ruinator", true), ("Think Twice", false)];
    const BATTLEFIELD: [(&str, bool); 5] = [("Butcher's Cleaver", true), ("Brain Weevil", true), ("Back from the Brink", true),
        ("Feral Ridgewolf", false), ("Deranged Assistant", false)];
    let reg = registry();
    every("a player with priority in each step but cleanup in which players get it, of either player's turn, the stack empty or \
           with a spell, an activated or a triggered ability of either player's on it; each kind of card in hand, a flashback card \
           of each speed and a Skaab Ruinator in the graveyard, and an ability of each speed and a land on the battlefield", |e| {
        let (active, holder, step) = (e.one(&BOTH), e.one(&BOTH), e.one(&STEPS));
        let on_the_stack = e.one(&["nothing", "a spell", "an activated ability", "a triggered ability"]);
        let theirs = if on_the_stack == "nothing" { active } else { e.one(&BOTH) };
        let mut g = Game::new(&reg, Step::Upkeep, active);
        let mut probes = Vec::new();
        let mut land = [None; 2];
        let mut others = Vec::new();
        for who in BOTH {
            for (name, waits) in HAND { probes.push((who, name, g.hand(name, who), waits)); }
            for (name, waits) in GRAVEYARD { probes.push((who, name, g.graveyard(name, who), waits)); }
            for (name, waits) in BATTLEFIELD { probes.push((who, name, g.put(name, who), waits)); }
            for _ in 0..3 { g.graveyard("Grizzly Bears", who); }
            land[who.0 as usize] = Some((g.hand("Forest", who), g.put("Forest", who)));
            others.push((g.put("Doomed Traveler", who), g.put("Feral Ridgewolf", who), g.hand("Think Twice", who), g.hand("Victim of Night", who)));
            g.library("Forest", who, 5);
        }
        let bears = g.put("Grizzly Bears", active);
        g.start();
        let at = |s: Step| STEPS.iter().position(|&x| x == s).unwrap();
        if at(step) >= at(Step::DeclareAttackers) { g.attack(&[bears]); }
        if at(step) >= at(Step::DeclareBlockers) { g.block(&[]); }
        g.advance_to(step);

        for who in BOTH { g.fund(who, 9); }
        let (traveler, wolf, twice, _) = others[theirs.0 as usize];
        match on_the_stack {
            "nothing" => {}
            "a spell" => g.cast(theirs, twice, &[]),
            "an activated ability" => g.activate(theirs, wolf, 0, &[]),
            _ => {
                g.cast(active, others[active.0 as usize].3, &[obj(traveler)]);
                g.resolve_top();
            }
        }
        let depth = usize::from(on_the_stack != "nothing");
        g.give_priority(holder);
        assert_eq!((g.state.step, g.state.stack.len()), (step, depth), "{}", g.log());

        let main = matches!(step, Step::PrecombatMain | Step::PostcombatMain);
        let a_sorcery_may_be_cast = holder == active && main && depth == 0;
        let offers = g.legal().actions;
        let offered = |id: ObjectId| offers.iter().any(|a| matches!(a,
            Action::CastSpell { object_id, .. } | Action::ActivateAbility { object_id, .. } if *object_id == id));
        for &(who, name, id, waits) in &probes {
            assert_eq!(offered(id), who == holder && (a_sorcery_may_be_cast || !waits),
                "{name} of p{} to p{}, {step:?} of p{}, {on_the_stack}", who.0, holder.0, active.0);
        }
        for who in BOTH {
            let (played, there) = land[who.0 as usize].unwrap();
            assert_eq!(offers.contains(&Action::PlayLand { object_id: played }), who == holder && a_sorcery_may_be_cast);
            assert_eq!(g.legal().permits(&Action::ActivateManaAbility { object_id: there, ability_index: 0 }), who == holder);
        }

        // The land's mana is there at once, nothing on the stack and priority
        // where it was; the Assistant's, no mana ability (605.1a), only once
        // its ability has resolved.
        let (_, forest) = land[holder.0 as usize].unwrap();
        let pool = |g: &Game, m: ManaType| g.state.get_player(holder).mana_pool.get(m);
        let green = pool(&g, ManaType::Green);
        g.act(holder, &Action::ActivateManaAbility { object_id: forest, ability_index: 0 });
        assert_eq!((pool(&g, ManaType::Green), g.state.stack.len(), g.holder()), (green + 1, depth, holder));
        let assistant = probes.iter().find(|p| p.0 == holder && p.1 == "Deranged Assistant").unwrap().2;
        g.activate(holder, assistant, 0, &[]);
        assert_eq!((pool(&g, ManaType::Colorless), g.state.stack.len(), g.holder()), (0, depth + 1, holder));
        g.resolve_top();
        assert_eq!((pool(&g, ManaType::Colorless), g.state.stack.len(), g.holder()), (1, depth, active));
    });
}

// ---------------------------------------------------------------------------
// CR 602.5a: "A creature's activated ability with the tap symbol ({T}) or the
// untap symbol ({Q}) in its activation cost can't be activated unless the
// creature has been under its controller's control since the start of their
// most recent turn. Ignore this rule for creatures with haste".
// ---------------------------------------------------------------------------

/// A creature that comes back from a Fiend Hunter in one player's turn, and
/// what its controller may do with its {T} ability in that turn's main phase
/// and in the two after it.
#[test]
fn a_creature_is_tapped_for_its_ability_once_a_turn_of_its_controllers_has_begun_with_it_or_with_haste() {
    // Each has one ability with {T}, which asks for nothing that is not on
    // the board. The bearers of the Torch have haste never, always, and as
    // long as an opponent controls a Human.
    const TAPS: [&str; 10] = ["Avacynian Priest", "Avacyn's Pilgrim", "Bloodline Keeper", "Civilized Scholar", "Daybreak Ranger",
        "Deranged Assistant", "Mikaeus, the Lunarch", "Skirsdag Cultist", "Stitcher's Apprentice", "Tree of Redemption"];
    const BEARERS: [&str; 3] = ["Grizzly Bears", "Falkenrath Marauders", "Night Revelers"];
    let reg = registry();
    every("each creature card of the pool that prints a {T} ability but Skirsdag High Priest, which asks for a death too, and a Grizzly \
           Bears, a Falkenrath Marauders and a Night Revelers given a Blazing Torch, of either player's; back from a Fiend Hunter in \
           either player's turn; in that turn's main phase and those of the next two, with a Human of its controller's opponent \
           there or not, and under a Traitorous Blood of its controller's or not in each turn of theirs", |e| {
        let bearer = e.yes();
        let name = if bearer { e.one(&BEARERS) } else { e.one(&TAPS) };
        let (who, first, human) = (e.one(&BOTH), e.one(&BOTH), bearer && e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, first);
        let creature = g.put(name, who);
        g.put("Glorious Anthem", who); // Mikaeus back with no counter lives
        let torch = g.put("Blazing Torch", who);
        g.put("Chapel Geist", other(who)); // a creature with flying to shoot at
        if human { g.put("Doomed Traveler", other(who)); }
        for p in BOTH { g.library("Forest", p, 5); }
        g.start();

        let hunter = g.hand("Fiend Hunter", first);
        g.fund(first, 9);
        g.cast(first, hunter, &[]);
        g.resolve_top();
        g.choose(obj(creature));
        g.resolve_top();
        g.choose(obj(creature)); // "you may"
        assert_eq!(g.zone(creature), Some(Zone::Exile), "{}", g.log());
        let victim = g.hand("Victim of Night", first);
        g.cast(first, victim, &[obj(hunter)]);
        g.resolve_all();
        assert_eq!(g.zone(creature), Some(Zone::Battlefield), "{}", g.log());

        let (mut begun, mut borne) = (false, false);
        for reading in 0..3 {
            let active = g.state.active_player;
            begun |= reading > 0 && active == who;
            g.give_priority(who);
            g.fund(who, 9);
            let blood = active == who && e.yes();
            if blood {
                let id = g.hand("Traitorous Blood", who);
                g.cast(who, id, &[obj(creature)]);
                g.resolve_top();
            }
            if bearer && !borne && active == who {
                g.activate(who, torch, 0, &[obj(creature)]);
                g.resolve_top();
                borne = true;
            }
            g.give_priority(who);
            let haste = blood || name == "Falkenrath Marauders" || name == "Night Revelers" && human;
            assert_eq!(g.state.has_keyword(creature, Keyword::Haste, &reg), haste, "{name} has haste? {}", g.log());
            let legal = g.legal();
            // Only the Keeper has an ability without {T} beside it.
            let may = legal.permits(&Action::ActivateManaAbility { object_id: creature, ability_index: 0 })
                || legal.actions.iter().any(|a| matches!(a, Action::ActivateAbility { object_id, ability_index, .. }
                    if *object_id == creature && (*ability_index == 0 || name != "Bloodline Keeper")));
            assert_eq!(may, (begun || haste) && (borne || !bearer),
                "{name} of p{}, back in p{}'s turn, {reading} turns later; blood {blood}, human {human}\n{}", who.0, first.0, g.log());
            g.next_main();
        }
    });
}

/// The rule is a creature's: a land and an artifact are tapped the turn they
/// come, and a creature there since before for a Blazing Torch that has come.
#[test]
fn a_permanent_that_is_no_creature_is_tapped_the_turn_it_comes() {
    // Each with whether it taps for mana, and whether for something else.
    const COMING: [(&str, bool, bool); 21] = [("Forest", true, false), ("Clifftop Retreat", true, false), ("Hinterland Harbor", true, false),
        ("Isolated Chapel", true, false), ("Sulfur Falls", true, false), ("Woodland Cemetery", true, false), ("Shimmering Grotto", true, false),
        ("Gavony Township", true, true), ("Ghost Quarter", true, true), ("Kessig Wolf Run", true, true), ("Moorland Haunt", true, true),
        ("Nephalia Drownyard", true, true), ("Stensia Bloodhall", true, true), ("Sol Ring", true, false), ("Cellar Door", false, true),
        ("Ghoulcaller's Bell", false, true), ("Graveyard Shovel", false, true), ("Grimoire of the Dead", false, true),
        ("Blazing Torch", false, true), ("Plains", true, false), ("Swamp", true, false)];
    let reg = registry();
    every("each land and each artifact of the pool with a {T} ability, played by either player on their turn", |e| {
        let (name, mana, more) = e.one(&COMING);
        let who = e.one(&BOTH);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let bears = g.put("Grizzly Bears", who);
        for land in ["Plains", "Island", "Swamp", "Mountain", "Forest"] { g.put(land, who); }
        g.graveyard("Grizzly Bears", who);
        g.hand("Divination", who);
        let id = g.hand(name, who);
        g.start();
        g.fund(who, 9);
        let land = reg.card_data(g.state.get_object(id).unwrap().card_id).unwrap().card_types.contains(&CardType::Land);
        let from = if land {
            g.act(who, &Action::PlayLand { object_id: id });
            id
        } else {
            g.cast(who, id, &[]);
            g.resolve_top();
            if name == "Blazing Torch" {
                g.activate(who, id, 0, &[obj(bears)]);
                g.resolve_top();
                bears
            } else { id }
        };
        let legal = g.legal();
        assert_eq!(legal.permits(&Action::ActivateManaAbility { object_id: from, ability_index: 0 }), mana, "{name}\n{}", g.log());
        assert_eq!(legal.actions.iter().any(|a| matches!(a, Action::ActivateAbility { object_id, .. } if *object_id == from)), more, "{name}");
    });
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

// ---------------------------------------------------------------------------
// CR 603.2g: "An ability triggers only if its trigger event actually occurs.
// An event that's prevented or replaced won't trigger anything."
// CR 609.7c: "the prevention or replacement applies to sources that are
// permanents with that property".
// ---------------------------------------------------------------------------

/// The names of the sources of the triggered abilities that have triggered
/// and not resolved, in alphabetical order.
fn triggered(g: &Game) -> Vec<String> {
    let mut names: Vec<String> = g.state.stack.iter().filter_map(|s| match s { StackEntry::Trigger(t) => Some(t), _ => None })
        .chain(&g.state.pending_triggers).chain(&g.state.pending_trigger_pushes_ap).chain(&g.state.pending_trigger_pushes_nap)
        .map(|t| g.state.name_of(t.source.id, g.reg)).collect();
    names.sort();
    names
}

/// Combat damage that is dealt to a player triggers every ability of the
/// pool that waits for it, and none where it is prevented, replaced by a
/// mill, dealt to a planeswalker, or no damage at all.
#[test]
fn combat_damage_that_is_prevented_or_replaced_triggers_nothing() {
    // Power, whether an ability of its own waits for the damage, and what it is.
    const ATTACKERS: [(&str, u32, bool, &str); 8] = [("Balefire Dragon", 6, true, "Dragon"), ("Bloodcrazed Neonate", 2, true, "Vampire"),
        ("Falkenrath Marauders", 2, true, "Vampire"), ("Stromkirk Noble", 1, true, "Vampire"), ("Stromkirk Patrol", 4, true, "Vampire"),
        ("Sturmgeist", 3, true, "Spirit"), ("Walking Corpse", 2, false, "Zombie"), ("Darkthicket Wolf", 2, false, "Wolf")];
    let reg = registry();
    every("each creature of the pool with an ability that waits for combat damage to a player, a Zombie and a Wolf, of either player's, \
           with Curiosity on it, Rakish Heir beside it and Curse of Stalked Prey on the other player, attacking that player or a \
           planeswalker of theirs; as it is, under a Moonmist of either player's, with Ghostly Possession or Sensory Deprivation on it, \
           or with an Undead Alchemist of either player's there", |e| {
        let (name, power, own, kind) = e.one(&ATTACKERS);
        let (who, at_walker) = (e.one(&BOTH), e.yes());
        let foe = other(who);
        let what = e.one(&["nothing", "moonmist", "their moonmist", "possession", "deprivation", "alchemist", "their alchemist"]);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let attacker = g.put(name, who);
        let attach = |g: &mut Game, aura: &str| {
            let id = g.put(aura, who);
            g.state.get_object_mut(id).unwrap().attached_to = Some(attacker);
        };
        attach(&mut g, "Curiosity");
        g.put("Rakish Heir", who);
        attach_curse_to_player(&mut g.state, &reg, "Curse of Stalked Prey", who, foe);
        let garruk = g.put("Garruk Relentless", foe);
        set_loyalty(&mut g.state, garruk, 9);
        for _ in 0..3 { g.hand("Forest", who); } // Sturmgeist's size
        for p in BOTH { g.library("Forest", p, 12); }
        match what {
            "possession" => attach(&mut g, "Ghostly Possession"),
            "deprivation" => attach(&mut g, "Sensory Deprivation"),
            "alchemist" => { g.put("Undead Alchemist", who); }
            "their alchemist" => { g.put("Undead Alchemist", foe); }
            _ => {}
        }
        g.start();
        g.advance_to(Step::DeclareAttackers);
        g.act(who, &if at_walker {
            Action::DeclareAttackers { attackers: vec![], planeswalker_attacks: vec![(attacker, garruk)] }
        } else {
            Action::DeclareAttackers { attackers: vec![(attacker, foe)], planeswalker_attacks: vec![] }
        });
        if what.ends_with("moonmist") {
            let caster = if what == "moonmist" { who } else { foe };
            let id = g.hand("Moonmist", caster);
            g.give_priority(caster);
            g.fund(caster, 2);
            g.cast(caster, id, &[]);
            g.resolve_top();
        }
        g.block(&[]);
        while g.state.step == Step::DeclareBlockers { g.pass(); }

        let power = if what == "deprivation" { power.saturating_sub(3) } else { power };
        let prevented = what == "possession" || what.ends_with("moonmist") && kind != "Wolf";
        let milled = what == "alchemist" && kind == "Zombie" && !at_walker;
        let dealt = if prevented || milled { 0 } else { power };
        let mut expected: Vec<&str> = vec![];
        if dealt > 0 && !at_walker {
            if own { expected.push(name); }
            expected.extend(["Curiosity", "Curse of Stalked Prey"]);
            if kind == "Vampire" { expected.push("Rakish Heir"); }
        }
        expected.sort_unstable();
        let yard = g.state.objects_in_zone(Zone::Graveyard, foe).len();
        assert_eq!(yard, if milled { power as usize } else { 0 } + usize::from(what == "their moonmist"), "{name}, {what}\n{}", g.log());
        assert_eq!(triggered(&g), expected, "{name}, {what}, at a planeswalker {at_walker}\n{}", g.log());
        assert_eq!((g.state.get_player(foe).life, counters_of(&g.state, garruk, CounterType::Loyalty)),
            if at_walker { (20, 9 - dealt) } else { (20 - i32::try_from(dealt).unwrap(), 9) }, "{name}, {what}\n{}", g.log());
    });
}

// ---------------------------------------------------------------------------
// CR 614.4: "Replacement effects must exist before the appropriate event
// occurs". CR 614.7: "If a replacement effect would replace an event, but that
// event never happens, the replacement effect simply doesn't do anything."
// CR 603.2g, of a creature that regenerates and does not die.
// ---------------------------------------------------------------------------

/// A Manor Skeleton given regeneration shields, and two things done to it.
#[test]
fn a_regeneration_shield_answers_for_one_destruction_in_its_turn_and_for_nothing_else() {
    const DOINGS: [&str; 6] = ["Victim of Night", "Brimstone Volley", "Dead Weight", "Altar's Reap", "Silent Departure", "Sever the Bloodline"];
    let reg = registry();
    every("a Manor Skeleton of either player's in either player's turn, given none to two regeneration shields before or in response to \
           the first of two things done to it in one turn or in two: destroyed, dealt three damage, made a 0/0 or less, sacrificed, \
           returned to its owner's hand, exiled", |e| {
        let (who, active, shields, in_response) = (e.one(&BOTH), e.one(&BOTH), e.of(3), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let skeleton = g.put("Manor Skeleton", who);
        let watcher = g.put("Lumberknot", who);
        for p in BOTH { g.library("Forest", p, 5); }
        g.start();
        let shield = |g: &mut Game| for _ in 0..shields {
            g.give_priority(who);
            g.fund(who, 2);
            g.activate(who, skeleton, 0, &[]);
            g.resolve_top();
        };
        if !in_response { shield(&mut g); }
        let (mut left, mut tapped, mut died) = (shields, false, false);
        for time in 0..2 {
            let what = e.one(&DOINGS);
            // A sorcery and an Aura are the active player's to cast, a
            // sacrifice the Skeleton's controller's.
            let caster = if what == "Altar's Reap" { who } else { g.state.active_player };
            let id = g.hand(what, caster);
            g.give_priority(caster);
            g.fund(caster, 4);
            if what == "Altar's Reap" {
                let cast = g.casts(id, &[]).into_iter().find(|a| matches!(a, Action::CastSpell { sacrifice: Some(s), .. } if *s == skeleton));
                g.act(caster, &cast.expect("the Skeleton may be sacrificed"));
            } else {
                g.cast(caster, id, &[obj(skeleton)]);
            }
            let sacrificed = what == "Altar's Reap";
            if in_response && time == 0 && !sacrificed { shield(&mut g); } else if in_response && time == 0 { left = 0; }
            // The death is seen as it is sacrificed, before the spell resolves.
            if sacrificed {
                assert_eq!((g.zone(skeleton), triggered(&g)), (Some(Zone::Graveyard), vec!["Lumberknot".to_string()]), "{}", g.log());
                return;
            }
            g.resolve_top();
            let there = match what {
                "Victim of Night" | "Brimstone Volley" if left > 0 => { left -= 1; tapped = true; Zone::Battlefield }
                "Victim of Night" | "Brimstone Volley" | "Dead Weight" => { died = true; Zone::Graveyard }
                "Silent Departure" => Zone::Hand,
                _ => Zone::Exile,
            };
            let what = format!("{what}, {shields} shields, in response {in_response}, time {time}");
            assert_eq!(g.zone(skeleton), Some(there), "{what}\n{}", g.log());
            assert_eq!(triggered(&g).len(), usize::from(died), "{what}\n{}", g.log());
            if there != Zone::Battlefield { return; }
            let o = g.state.get_object(skeleton).unwrap();
            assert_eq!((o.tapped, o.damage_marked), (tapped, 0), "{what}");
            assert_eq!(counters_of(&g.state, watcher, CounterType::PlusOnePlusOne), 0);
            if time == 0 && e.yes() {
                g.next_main();
                left = 0; // "This turn": the shields are gone with it (701.19a, 514.2)
                if g.state.active_player == who { tapped = false; }
            }
        }
    });
}

// ---------------------------------------------------------------------------
// CR 601.2f: "The total cost is the mana cost or alternative cost [...], plus
// all additional costs and cost increases, and minus all cost reductions.
// [...] If the mana component of the total cost is reduced to nothing by cost
// reduction effects, it is considered to be {0}. It can't be reduced to less
// than {0}."
// ---------------------------------------------------------------------------

/// The mana a cost asks for, a kind at a time, generic as colourless.
fn pips(cost: &ManaCost) -> std::collections::BTreeMap<ManaType, u32> {
    let mut pips = std::collections::BTreeMap::new();
    for s in &cost.symbols {
        let (kind, n) = match s {
            ManaSymbol::Colored(c) => (match c {
                Color::White => ManaType::White,
                Color::Blue => ManaType::Blue,
                Color::Black => ManaType::Black,
                Color::Red => ManaType::Red,
                Color::Green => ManaType::Green,
            }, 1),
            ManaSymbol::Generic(n) | ManaSymbol::Colorless(n) => (ManaType::Colorless, *n),
            ManaSymbol::X => panic!("no X here"),
        };
        *pips.entry(kind).or_insert(0) += n;
    }
    pips
}

/// Whether `spell` is offered to `who` for its mana cost with only `mana`
/// floating, and, offered, cast with it: then none is left.
fn paid_with(g: &Game, who: PlayerId, spell: ObjectId, mana: &std::collections::BTreeMap<ManaType, u32>) -> bool {
    let mut g = Game { state: g.state.clone(), reg: g.reg };
    for (&kind, &n) in mana { g.state.get_player_mut(who).mana_pool.add(kind, n); }
    // From a graveyard the flashback cost is the one there is.
    let back = g.zone(spell) == Some(Zone::Graveyard);
    let Some(cast) = g.casts(spell, &[]).into_iter().find(|a| matches!(a, Action::CastSpell { alternative_cost, .. } if back || alternative_cost.is_none()))
        else { return false };
    g.act(who, &cast);
    if let Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseExileFromGraveyard { options, min, .. }, .. }) = &g.state.awaiting_action {
        g.answer(ResolvedChoice::ChosenExileSet(options[..*min].to_vec()));
    }
    assert_eq!(g.state.get_player(who).mana_pool.total(), 0, "{}\n{:?}", g.log(), g.state.awaiting_action);
    true
}

/// Exactly the total cost is paid: with it the spell is cast and nothing is
/// left, and with one mana less, of any kind the cost asks for, it is not
/// offered for its cost.
fn costs(g: &Game, who: PlayerId, spell: ObjectId, total: &std::collections::BTreeMap<ManaType, u32>, what: &str) {
    assert!(paid_with(g, who, spell, total), "{what} is not offered for {total:?}\n{}", g.log());
    for (kind, _) in total.iter().filter(|(_, &n)| n > 0) {
        let mut less = total.clone();
        *less.get_mut(kind).unwrap() -= 1;
        assert!(!paid_with(g, who, spell, &less), "{what} is offered for {less:?}, a {kind:?} less");
    }
}

/// "Creature spells you cast cost {2} less to cast."
#[test]
fn a_creature_spell_costs_two_generic_less_for_each_heartless_summoning_of_its_casters() {
    let reg = registry();
    let creatures: Vec<String> = reg.all_names().into_iter().map(str::to_string).filter(|n| {
        let d = reg.card_data(reg.get_id_by_name(n).unwrap()).unwrap();
        d.card_types.contains(&CardType::Creature) && d.cost.is_some_and(|c| !c.symbols.contains(&ManaSymbol::X))
    }).collect();
    assert!(creatures.len() > 100, "{creatures:?}");
    every("each creature card of the pool without an {X} in its cost, cast by either player, with none to three Heartless Summonings of \
           theirs, one of the other player's or none, and a Rooftop Storm of theirs or none; for exactly its cost and for one mana less \
           of each kind it asks for", |e| {
        let name = &creatures[e.of(creatures.len())];
        let (who, mine, theirs, storm) = (e.one(&BOTH), e.of(4), e.yes(), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        for _ in 0..mine { g.put("Heartless Summoning", who); }
        if theirs { g.put("Heartless Summoning", other(who)); }
        if storm { g.put("Rooftop Storm", who); }
        for _ in 0..3 { g.graveyard("Grizzly Bears", who); } // a Skaab's additional cost
        let spell = g.hand(name, who);
        g.start();
        let data = reg.card_data(reg.get_id_by_name(name).unwrap()).unwrap();
        let mut total = pips(&data.cost.unwrap());
        if let Some(generic) = total.get_mut(&ManaType::Colorless) { *generic = generic.saturating_sub(2 * u32::try_from(mine).unwrap()); }
        costs(&g, who, spell, &total, &format!("{name} with {mine} Heartless Summonings"));
        // The Storm's {0} is another cost of a Zombie's, which nothing makes less.
        let free = g.casts(spell, &[]).iter().any(|a| matches!(a, Action::CastSpell { alternative_cost: Some(c), .. } if c.symbols.iter().all(|s| matches!(s, ManaSymbol::Generic(0)))));
        assert_eq!(free, storm && data.subtypes.iter().any(|s| s == "Zombie"), "{name} for {{0}}");
    });
}

/// "This spell costs {1} less to cast for each creature on the battlefield."
#[test]
fn blasphemous_act_costs_one_less_for_each_creature_and_never_less_than_its_red() {
    let reg = registry();
    every("Blasphemous Act cast by either player from the hand, or from the graveyard by the flashback Past in Flames gives it, with none \
           to five creatures of each player's, a Heartless Summoning of the caster's there or not", |e| {
        let (who, back, mine, theirs, heartless) = (e.one(&BOTH), e.yes(), e.of(6), e.of(6), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        for _ in 0..mine { g.put("Lumberknot", who); }
        for _ in 0..theirs { g.put("Darkthicket Wolf", other(who)); }
        if heartless { g.put("Heartless Summoning", who); for i in g.state.objects_in_zone(Zone::Battlefield, who).iter().map(|o| o.id).collect::<Vec<_>>() {
            if g.state.name_of(i, &reg) == "Lumberknot" { g.state.add_counters(i, CounterType::PlusOnePlusOne, 1); } } }
        let act = if back { g.graveyard("Blasphemous Act", who) } else { g.hand("Blasphemous Act", who) };
        let flames = g.hand("Past in Flames", who);
        g.start();
        if back {
            add_mana_for(&mut g.state, &reg, "Past in Flames", who);
            g.cast(who, flames, &[]);
            g.resolve_top();
        }
        let less = u32::try_from(mine + theirs).unwrap();
        let total = [(ManaType::Red, 1), (ManaType::Colorless, 8u32.saturating_sub(less))].into_iter().collect();
        costs(&g, who, act, &total, &format!("the Act, flashed back {back}, over {mine} and {theirs}"));
    });
}

// ---------------------------------------------------------------------------
// CR 603.7e: "If an activated or triggered ability creates a delayed triggered
// ability, the source of that delayed triggered ability is the same as the
// source of that other ability. The controller of that delayed triggered
// ability is the player who controlled that other ability as it resolved."
// CR 610.2: "Some one-shot effects create a delayed triggered ability, which
// instructs a player to do something later in the game".
// ---------------------------------------------------------------------------

/// Geist of Saint Traft: "create a 4/4 white Angel creature token with flying
/// that's tapped and attacking. Exile that token at end of combat."
#[test]
fn the_angel_is_exiled_at_end_of_combat_by_an_ability_of_the_geists_controllers_whatever_became_of_either() {
    let reg = registry();
    every("Geist of Saint Traft attacking under either player, its owner or not, dealt lethal damage by its controller before the Angel is made, after it, or \
           not; the Angel left as it is, made a Vampire by the Olivia Voldaren of either player, taken by her as well, copied by Cackling \
           Counterpart, or destroyed, before the end of combat; and the whole of the next turn", |e| {
        let (who, geist_dies) = (e.one(&BOTH), e.one(&["never", "before", "after"]));
        let foe = other(who);
        let fate = e.one(&["left", "a Vampire", "taken", "copied", "destroyed"]);
        let olivias = if matches!(fate, "a Vampire" | "taken") { e.one(&BOTH) } else { P0 };
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let geist = g.put("Geist of Saint Traft", who);
        // As Grimoire of the Dead puts the other player's there. Once it has
        // died it is that player's card, and the ability still its controller's.
        if e.yes() { g.state.get_object_mut(geist).unwrap().owner = foe; }
        let olivia = g.put("Olivia Voldaren", olivias);
        for p in BOTH { g.library("Forest", p, 5); }
        g.start();
        g.attack(&[geist]);
        let kill_geist = |g: &mut Game| {
            let id = g.hand("Brimstone Volley", who);
            g.fund(who, 9);
            g.cast(who, id, &[obj(geist)]);
            g.resolve_top();
            assert_eq!(g.zone(geist), Some(Zone::Graveyard), "{}", g.log());
        };
        let tokens = |g: &Game| g.state.objects_in_id_order().iter().filter(|o| o.is_token && o.zone == Zone::Battlefield).map(|o| o.id).collect::<Vec<_>>();
        if geist_dies == "before" { kill_geist(&mut g); }
        assert_eq!((tokens(&g).len(), g.state.stack.len()), (0, 1), "{}", g.log());
        g.resolve_top();
        let [angel] = tokens(&g)[..] else { panic!("one Angel\n{}", g.log()) };
        if geist_dies == "after" { kill_geist(&mut g); }
        let mut controller = who;
        match fate {
            "a Vampire" | "taken" => {
                g.give_priority(olivias);
                g.fund(olivias, 9);
                g.activate(olivias, olivia, 0, &[obj(angel)]);
                g.resolve_top();
                if fate == "taken" {
                    g.activate(olivias, olivia, 1, &[obj(angel)]);
                    g.resolve_top();
                    controller = olivias;
                }
            }
            "copied" => {
                let id = g.hand("Cackling Counterpart", who);
                g.fund(who, 9);
                g.cast(who, id, &[obj(angel)]);
                g.resolve_top();
            }
            "destroyed" => {
                let id = g.hand("Victim of Night", foe);
                g.give_priority(foe);
                g.fund(foe, 9);
                g.cast(foe, id, &[obj(angel)]);
                g.resolve_top();
            }
            _ => {}
        }
        // Until the end of combat step begins it is there and nothing waits.
        while g.state.step != Step::EndCombat {
            assert!(g.state.stack.is_empty() && g.state.pending_triggers.is_empty(), "{}", g.log());
            assert_eq!(tokens(&g).contains(&angel), fate != "destroyed", "{}", g.log());
            if fate != "destroyed" { assert_eq!(g.state.get_object(angel).unwrap().controller, controller); }
            g.pass_or_declare_nothing();
        }
        let waiting: Vec<_> = g.state.stack.iter().map(|s| match s {
            StackEntry::Trigger(t) => (t.source.id, t.source.controller),
            other => panic!("{other:?}"),
        }).collect();
        assert_eq!(waiting, [(geist, who)], "{fate}, the Geist dies {geist_dies}\n{}", g.log());
        assert_eq!(g.holder(), who, "the active player has priority");
        assert_eq!(tokens(&g).contains(&angel), fate != "destroyed");
        g.resolve_top();
        // The copy is another token, which no ability speaks of.
        let left = usize::from(fate == "copied");
        assert!(tokens(&g).len() == left && !tokens(&g).contains(&angel), "{fate}\n{}", g.log());
        let turn = g.state.turn_number;
        while g.state.turn_number < turn + 2 {
            assert!(g.state.stack.is_empty() && g.state.pending_triggers.is_empty(), "it does not trigger again\n{}", g.log());
            assert_eq!(tokens(&g).len(), left);
            if g.state.step == Step::DeclareAttackers && matches!(g.state.awaiting_action, Some(AwaitingAction::DeclareAttackers)) { g.attack(&[]); }
            g.pass_or_declare_nothing();
        }
    });
}

// ---------------------------------------------------------------------------
// CR 604.4: "If an Aura, Equipment, or Fortification is moved to a different
// object, the ability stops applying to the original object and starts
// modifying the new one."
// ---------------------------------------------------------------------------

/// Each Equipment of the pool that changes the creature it is on, equipped to
/// one creature, moved to a second and moved again: what each then is.
#[test]
fn an_equipment_that_is_moved_leaves_the_first_creature_as_it_was_and_makes_the_second_what_it_says() {
    use Keyword::{FirstStrike, Flying, Hexproof, Lifelink};
    // Power and toughness, more for a Human, a keyword, and one a Human alone has.
    type Gives = (&'static str, (i32, i32), (i32, i32), Option<Keyword>, Option<Keyword>);
    const EQUIPMENT: [Gives; 8] = [("Butcher's Cleaver", (3, 0), (0, 0), None, Some(Lifelink)), ("Cobbled Wings", (0, 0), (0, 0), Some(Flying), None),
        ("Demonmail Hauberk", (4, 2), (0, 0), None, None), ("Mask of Avacyn", (1, 2), (0, 0), Some(Hexproof), None),
        ("Runechanter's Pike", (2, 0), (0, 0), Some(FirstStrike), None), ("Sharpened Pitchfork", (0, 0), (1, 1), Some(FirstStrike), None),
        ("Silver-Inlaid Dagger", (2, 0), (1, 0), None, None), ("Wooden Stake", (1, 0), (0, 0), None, None)];
    let reg = registry();
    every("each Equipment of the pool that changes the power, toughness or keywords of the creature it is on, of either player's, equipped \
           three times over to any of that player's Grizzly Bears, Doomed Traveler and Stromkirk Patrol, two instant cards in their graveyard", |e| {
        let (name, gives, human, keyword, human_keyword) = e.one(&EQUIPMENT);
        let who = e.one(&BOTH);
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let creatures = [(g.put("Grizzly Bears", who), 2, 2, false), (g.put("Doomed Traveler", who), 1, 1, true), (g.put("Stromkirk Patrol", who), 4, 3, false)];
        for _ in 0..2 { g.graveyard("Think Twice", who); }
        let equipment = g.put(name, who);
        for _ in 0..3 { g.put("Village Bell-Ringer", who); } // to sacrifice for the Hauberk
        g.start();
        for _ in 0..3 {
            let on = e.of(3);
            g.fund(who, 9);
            if name == "Demonmail Hauberk" {
                let bell = g.state.objects_in_zone(Zone::Battlefield, who).iter().find(|o| o.name == "Village Bell-Ringer").unwrap().id;
                let equip = g.legal().actions.into_iter().find(|a| matches!(a, Action::ActivateAbility { object_id, targets, sacrifice: Some(s), .. }
                    if *object_id == equipment && targets.as_slice() == [obj(creatures[on].0)] && *s == bell));
                g.act(who, &equip.expect("a Bell-Ringer may be sacrificed"));
            } else {
                g.activate(who, equipment, 0, &[obj(creatures[on].0)]);
            }
            g.resolve_top();
            for (i, &(id, p, t, is_human)) in creatures.iter().enumerate() {
                let bears = i == on;
                let more = |x: i32, y: i32| if bears { x + if is_human { y } else { 0 } } else { 0 };
                assert_eq!(g.pt(id), (p + more(gives.0, human.0), t + more(gives.1, human.1)), "{name} on {on}, creature {i}\n{}", g.log());
                for k in [FirstStrike, Flying, Hexproof, Lifelink] {
                    assert_eq!(g.state.has_keyword(id, k, &reg), bears && (keyword == Some(k) || is_human && human_keyword == Some(k)), "{name} on {on}, creature {i}, {k:?}");
                }
            }
        }
    });
}

// ---------------------------------------------------------------------------
// CR 613.8: "If a dependency exists, it will override the timestamp system."
// CR 613.8a: "(b) applying the other would change [...] the existence of the
// first effect". CR 613.8b: "An effect dependent on one or more other effects
// waits to apply until just after all of those effects have been applied."
// ---------------------------------------------------------------------------

/// Manor Gargoyle: "This creature has indestructible as long as it has
/// defender" and "{1}: Until end of turn, this creature loses defender and
/// gains flying", the one older than the other and applied after it.
#[test]
fn a_gargoyle_is_indestructible_exactly_while_it_has_defender() {
    let reg = registry();
    every("a Manor Gargoyle of either player's in either player's turn, and three times over, one of: its ability resolves, it is the target \
           of a Victim of Night, it is dealt thirteen damage by a Blasphemous Act, a Cackling Counterpart of its controller's copies it, or \
           the turn ends", |e| {
        let (who, active) = (e.one(&BOTH), e.one(&BOTH));
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let gargoyle = g.put("Manor Gargoyle", who);
        for p in BOTH { g.library("Forest", p, 6); }
        g.start();
        // Each Gargoyle: whether it is there, whether it has lost defender, and
        // the damage marked on it.
        let mut all = vec![(gargoyle, true, false, 0)];
        for _ in 0..3 {
            let turn_player = g.state.active_player;
            let what = e.one(&["wing", "destroy", "burn", "copy", "turn"]);
            if !all[0].1 && matches!(what, "wing" | "destroy" | "copy") { return; } // nothing to do it to
            match what {
                "wing" => {
                    g.give_priority(who);
                    g.fund(who, 1);
                    g.activate(who, gargoyle, 0, &[]);
                    g.resolve_top();
                    all[0].2 = true;
                }
                "destroy" => {
                    let id = g.hand("Victim of Night", turn_player);
                    g.fund(turn_player, 2);
                    g.cast(turn_player, id, &[obj(gargoyle)]);
                    g.resolve_top();
                    if all[0].2 { all[0].1 = false; }
                }
                "burn" => {
                    let id = g.hand("Blasphemous Act", turn_player);
                    g.fund(turn_player, 9);
                    g.cast(turn_player, id, &[]);
                    g.resolve_top();
                    for a in &mut all { a.3 += 13; }
                }
                "copy" => {
                    let before = g.state.objects_in_id_order().iter().map(|o| o.id).max().unwrap();
                    let id = g.hand("Cackling Counterpart", who);
                    g.give_priority(who);
                    g.fund(who, 3);
                    g.cast(who, id, &[obj(gargoyle)]);
                    g.resolve_top();
                    let copy = g.state.objects_in_id_order().iter().find(|o| o.id > before && o.is_token).expect("a copy").id;
                    all.push((copy, true, false, 0));
                }
                _ => {
                    g.next_main();
                    for a in &mut all { a.2 = false; a.3 = 0; }
                }
            }
            for a in &mut all { if a.2 && a.3 >= 4 { a.1 = false; } }
            for &(id, there, winged, damage) in &all {
                assert_eq!(g.zone(id) == Some(Zone::Battlefield), there, "{what}: {all:?}\n{}", g.log());
                if !there { continue; }
                let has = |k| g.state.has_keyword(id, k, &reg);
                assert_eq!((has(Keyword::Defender), has(Keyword::Indestructible), has(Keyword::Flying)), (!winged, !winged, winged), "{what}: {all:?}\n{}", g.log());
                assert_eq!(g.state.get_object(id).unwrap().damage_marked, damage, "{what}");
            }
        }
    });
}

// ---------------------------------------------------------------------------
// CR 613.9: "Sometimes the results of one effect determine whether another
// effect applies or what another effect does."
// ---------------------------------------------------------------------------

/// Lord of Lineage gives "Other Vampire creatures you control" +2/+2: which
/// those are, Olivia Voldaren's "becomes a Vampire in addition to its other
/// types" says of the type and Traitorous Blood of the controller.
#[test]
fn what_an_effect_made_a_vampire_or_took_is_what_a_lord_of_lineage_finds_it() {
    let reg = registry();
    every("a Grizzly Bears, a Doomed Traveler and a Vampire Interloper of either player's, a Lord of Lineage of either player's, an Olivia \
           Voldaren of either's, in either player's turn; three times over, one of: Olivia's first ability makes the creature a Vampire, the \
           active player takes it with Traitorous Blood, or the turn ends", |e| {
        let (name, power, toughness, born) = e.one(&[("Grizzly Bears", 2, 2, false), ("Doomed Traveler", 1, 1, false), ("Vampire Interloper", 2, 1, true)]);
        let (owner, lords, olivias, active) = (e.one(&BOTH), e.one(&BOTH), e.one(&BOTH), e.one(&BOTH));
        let mut g = Game::new(&reg, Step::PrecombatMain, active);
        let creature = g.put(name, owner);
        let keeper = g.put("Bloodline Keeper", lords);
        let court: Vec<ObjectId> = (0..4).map(|_| g.put("Stromkirk Patrol", lords)).collect();
        let olivia = g.put("Olivia Voldaren", olivias);
        for p in BOTH { g.library("Forest", p, 6); }
        g.start();
        g.give_priority(lords);
        g.fund(lords, 1);
        g.activate(lords, keeper, 1, &[]);
        g.resolve_top();
        assert_eq!(g.state.name_of(keeper, &reg), "Lord of Lineage", "{}", g.log());
        let (mut there, mut vampire, mut controller, mut damage, mut pings) = (true, born, owner, 0, 0);
        for round in 0..=3 {
            if round > 0 {
                match e.one(&["ping", "blood", "turn"]) {
                    "ping" => {
                        g.give_priority(olivias);
                        g.fund(olivias, 2);
                        g.activate(olivias, olivia, 0, &[obj(creature)]);
                        g.resolve_top();
                        vampire = true;
                        damage += 1;
                        pings += 1;
                    }
                    "blood" => {
                        let thief = g.state.active_player;
                        let id = g.hand("Traitorous Blood", thief);
                        g.fund(thief, 9);
                        g.cast(thief, id, &[obj(creature)]);
                        g.resolve_top();
                        controller = thief;
                    }
                    _ => {
                        // "This turn" and the damage end together (514.2).
                        g.next_main();
                        damage = 0;
                        controller = owner;
                    }
                }
            }
            let lord = |p: PlayerId, is: bool| if is && p == lords { 2 } else { 0 };
            if damage >= toughness + lord(controller, vampire) { there = false; }
            assert_eq!(g.zone(creature) == Some(Zone::Battlefield), there, "{name}\n{}", g.log());
            if there {
                let more = lord(controller, vampire);
                assert_eq!(g.pt(creature), (power + more, toughness + more), "{name}, a Vampire {vampire}, under p{}\n{}", controller.0, g.log());
                assert_eq!(g.state.has_subtype(creature, "Vampire", &reg), vampire);
            }
            assert_eq!(g.pt(olivia), (3 + pings + lord(olivias, true), 3 + pings + lord(olivias, true)), "{}", g.log());
            assert_eq!(g.pt(keeper), (5, 5), "\"other\"");
            for &c in &court { assert_eq!(g.pt(c), (6, 5)); }
            if !there { return; }
        }
    });
}

// ---------------------------------------------------------------------------
// CR 607.1c: "An ability printed on an object that fulfills both criteria
// described in rule 607.1 is linked to itself."
// ---------------------------------------------------------------------------

/// Back from the Brink: "Exile a creature card from your graveyard and pay its
/// mana cost: Create a token that's a copy of that card": of the card exiled
/// for this activation, whatever either Brink exiled before.
#[test]
fn each_back_from_the_brink_makes_a_copy_of_the_card_exiled_for_it() {
    let reg = registry();
    every("two Backs from the Brink of either player's, used three times between them in one turn or in three, each time on any of the \
           creature cards still in that player's graveyard: a Grizzly Bears, a Walking Corpse and a Chapel Geist", |e| {
        let (who, turns) = (e.one(&BOTH), e.yes());
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        let brinks = [g.put("Back from the Brink", who), g.put("Back from the Brink", who)];
        let mut cards: Vec<(ObjectId, &str)> = ["Grizzly Bears", "Walking Corpse", "Chapel Geist"].into_iter().map(|n| (g.graveyard(n, who), n)).collect();
        for p in BOTH { g.library("Forest", p, 8); }
        g.start();
        let mut made: Vec<&str> = vec![];
        while !cards.is_empty() {
            let (brink, (card, name)) = (brinks[e.of(2)], cards.remove(e.of(cards.len())));
            g.fund(who, 3);
            let index = usize::try_from(card.0).unwrap();
            g.activate(who, brink, index, &[]);
            assert_eq!((g.zone(card), g.state.stack.len()), (Some(Zone::Exile), 1), "{}", g.log());
            g.resolve_top();
            made.push(name);
            let mut tokens: Vec<String> = g.state.objects_in_zone(Zone::Battlefield, who).iter().filter(|o| o.is_token).map(|o| g.state.name_of(o.id, &reg)).collect();
            tokens.sort();
            let mut expected = made.clone();
            expected.sort_unstable();
            assert_eq!(tokens, expected, "{}", g.log());
            if turns && !cards.is_empty() { g.next_main(); g.next_main(); }
        }
    });
}

// ---------------------------------------------------------------------------
// CR 616.2: "A replacement or prevention effect can become applicable to an
// event as the result of another replacement or prevention effect that
// modifies the event."
// CR 614.12: "check the characteristics of the permanent as it would exist on
// the battlefield, taking into account replacement effects that have already
// modified how it enters the battlefield".
// ---------------------------------------------------------------------------

/// What enters as a copy of a creature enters by the creature's own words and
/// by what applies to such a creature: tapped, with the counters it says, and
/// a Human with one more for each Dearly Departed in its controller's
/// graveyard, as the card itself does.
#[test]
fn what_enters_as_a_copy_enters_by_the_replacements_that_apply_to_what_it_copies() {
    let reg = registry();
    let creatures: Vec<String> = reg.all_names().into_iter().map(str::to_string).filter(|n| {
        let d = reg.card_data(reg.get_id_by_name(n).unwrap()).unwrap();
        d.card_types.contains(&CardType::Creature) && d.cost.is_some() && !matches!(n.as_str(), "Evil Twin" | "Essence of the Wild")
    }).collect();
    assert!(creatures.len() > 100, "{creatures:?}");
    every("each creature card of the pool but Evil Twin and Essence of the Wild, cast by either player (but Mikaeus, the Lunarch, who \
           asks for his X), or entering under them as an Evil Twin that copies the other player's, as a token of Back from the Brink, or \
           as a token copy by Cackling Counterpart of their own; none to two Dearly Departeds in that player's graveyard; a creature \
           dead this turn or not where the card asks for it", |e| {
        let name = creatures[e.of(creatures.len())].as_str();
        let who = e.one(&BOTH);
        let how = e.one(&["the card", "an Evil Twin", "a token of the card", "a token of the creature"]);
        let departed = e.of(3);
        let morbid = matches!(name, "Festerhide Boar" | "Somberwald Spider") && e.yes();
        let data = reg.card_data(reg.get_id_by_name(name).unwrap()).unwrap();
        let has_x = data.cost.as_ref().unwrap().symbols.contains(&ManaSymbol::X);
        if how == "the card" && has_x { return; } // Mikaeus, asked for his X
        let mut g = Game::new(&reg, Step::PrecombatMain, who);
        for _ in 0..departed { g.graveyard("Dearly Departed", who); }
        if how == "the card" { for _ in 0..3 { g.graveyard("Grizzly Bears", who); } } // a Skaab's additional cost
        for p in BOTH { g.put("Glorious Anthem", p); g.library("Forest", p, 8); } // a creature that prints 0/0 lives
        let lamb = g.put("Grizzly Bears", other(who));
        let original = match how {
            "an Evil Twin" => Some(g.put(name, other(who))),
            "a token of the creature" => Some(g.put(name, who)),
            _ => None,
        };
        let brink = g.put("Back from the Brink", who);
        // A Dearly Departed there already is as good a card of that name.
        let buried = (how == "a token of the card").then(|| if name == "Dearly Departed" && departed > 0 {
            g.state.objects_in_zone(Zone::Graveyard, who)[0].id
        } else { g.graveyard(name, who) });
        g.start();
        if morbid {
            let id = g.hand("Victim of Night", who);
            g.fund(who, 2);
            g.cast(who, id, &[obj(lamb)]);
            g.resolve_top();
        }
        g.fund(who, 12);
        let before = g.state.objects_in_id_order().iter().map(|o| o.id).max().unwrap();
        let token = |g: &Game| g.state.objects_in_id_order().iter().find(|o| o.id > before && o.is_token).map(|o| o.id);
        let entered = match how {
            "the card" => {
                let id = g.hand(name, who);
                g.cast(who, id, &[]);
                if let Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseExileFromGraveyard { options, min, .. }, .. }) = &g.state.awaiting_action {
                    g.answer(ResolvedChoice::ChosenExileSet(options[..*min].to_vec()));
                }
                g.resolve(id);
                id
            }
            "an Evil Twin" => {
                let id = g.hand("Evil Twin", who);
                g.cast(who, id, &[]);
                g.resolve(id);
                g.choose(obj(original.unwrap()));
                id
            }
            "a token of the card" => {
                g.activate(who, brink, usize::try_from(buried.unwrap().0).unwrap(), &[]);
                g.resolve_top();
                token(&g).expect("a token")
            }
            _ => {
                let id = g.hand("Cackling Counterpart", who);
                let before_cast = id;
                g.cast(who, id, &[obj(original.unwrap())]);
                g.resolve(id);
                g.state.objects_in_id_order().iter().find(|o| o.id > before_cast && o.is_token)
                    .unwrap_or_else(|| panic!("no token of {name}\n{}", g.log())).id
            }
        };
        let is = |s: &str| data.subtypes.iter().any(|x| x == s);
        let own = match name {
            "Festerhide Boar" | "Somberwald Spider" if morbid => 2,
            // Each other Zombie its controller has: the Horde it is a copy of.
            "Unbreathing Horde" => u32::from(how == "a token of the creature"),
            _ => 0,
        };
        let counters = own + if is("Human") { u32::try_from(departed).unwrap() } else { 0 };
        assert_eq!(g.zone(entered), Some(Zone::Battlefield), "{name}, {how}\n{}", g.log());
        assert_eq!(g.state.name_of(entered, &reg), name);
        assert_eq!((counters_of(&g.state, entered, CounterType::PlusOnePlusOne), g.state.get_object(entered).unwrap().tapped),
            (counters, matches!(name, "Diregraf Ghoul" | "Grimgrin, Corpse-Born")), "{name}, {how}, {departed} Dearly Departeds\n{}", g.log());
    });
}
