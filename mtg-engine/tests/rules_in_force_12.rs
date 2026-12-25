//! Ranges for rules of sections 200-514 of the Comprehensive Rules in force
//! (November 6, 2026) whose proofs were found, by a second reader, not to
//! range over what the rule does: a creature taken out of combat each way
//! one can be, the defending player once the attacker is gone, the stack
//! with something on it already, and the rest. Each game is played through
//! the engine's own loop, as in `rules_in_force_4.rs`, for every
//! combination of its range, and what it ends as is worked out here from
//! the rule's words.

mod common;
#[path = "common/every.rs"]
mod every;
use common::*;
use every::every;
use mtg_engine::actions::{Action, CombatPrompt, ResolvedChoice, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine::{self, Decklist, GameConfig, LegalActions};
use mtg_engine::funding::FundingResponse;
use mtg_engine::state::{AwaitingAction, LogLevel, ResolutionChoiceKind};
use mtg_engine::types::*;
use mtg_engine::view::{AttackTarget, GameView, PermanentView};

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
    /// `name` on the battlefield, attached to `on`.
    fn put_on(&mut self, name: &str, who: PlayerId, on: ObjectId) -> ObjectId {
        let id = self.put(name, who);
        self.state.get_object_mut(id).unwrap().attached_to = Some(on);
        id
    }
    fn hand(&mut self, name: &str, who: PlayerId) -> ObjectId {
        spell_in_hand(&mut self.state, &self.reg, name, who)
    }
    fn graveyard(&mut self, name: &str, who: PlayerId) -> ObjectId {
        let id = self.hand(name, who);
        self.state.move_object(id, Zone::Graveyard, &self.reg);
        id
    }
    /// `n` of `name` at the bottom of `who`'s library, made as a game's setup
    /// makes them: with the name on the card, so that whatever shows or logs
    /// it by that is seen to.
    fn library(&mut self, name: &str, who: PlayerId, n: usize) -> Vec<ObjectId> {
        let card = self.reg.get_id_by_name(name).unwrap_or_else(|| panic!("no card {name}"));
        let ids: Vec<ObjectId> = (0..n).map(|_| {
            let id = self.state.create_card(card, who, Zone::Library, &self.reg);
            self.state.get_object_mut(id).unwrap().name = name.to_string();
            id
        }).collect();
        self.state.get_player_mut(who).library_order.extend(&ids);
        ids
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
        assert!(played, "nobody was asked\n{}", self.log());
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

    /// Cast `spell` at `targets`, as the engine offers it, with the mana for
    /// it in its caster's pool.
    fn cast(&mut self, who: PlayerId, spell: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        let name = self.state.name_of(spell, &self.reg).to_string();
        add_mana_for(&mut self.state, &self.reg, &name, who);
        let legal = self.legal();
        let action = legal.actions.iter().find(|a| matches!(a,
            Action::CastSpell { object_id, targets: t, .. } if *object_id == spell && t.as_slice() == targets))
            .unwrap_or_else(|| panic!("{name} at {targets:?} is not offered; offered {:?}", legal.actions)).clone();
        self.act(who, &action);
    }

    /// The offer of `source`'s ability `index` at `targets`, if there is one.
    fn activation(&self, source: ObjectId, index: usize, targets: &[Target]) -> Option<Action> {
        self.legal().actions.iter().find(|a| match a {
            Action::ActivateAbility { object_id, ability_index, targets: t, .. } =>
                *object_id == source && *ability_index == index && t.as_slice() == targets,
            _ => false,
        }).cloned()
    }
    /// `who` activates it, with `mana` in their pool for it.
    fn activate(&mut self, who: PlayerId, source: ObjectId, index: usize, targets: &[Target], mana: &[(ManaType, u32)]) {
        self.give_priority(who);
        add_mana(&mut self.state, who, mana);
        let action = self.activation(source, index, targets).unwrap_or_else(|| panic!(
            "no ability {index} of {} at {targets:?}; offered {:?}", self.state.obj_name(source), self.legal().actions));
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
    /// The targets a question offers, to the player it is put to.
    fn offered(&self) -> (PlayerId, Vec<Target>) {
        match self.prompt() {
            (who, ResolutionChoiceKind::ChooseTarget { options, .. } | ResolutionChoiceKind::ChooseTargetSet { options, .. }) =>
                (who, options),
            (_, other) => panic!("expected a target to choose, got {other:?}"),
        }
    }
    fn choose(&mut self, target: Target) {
        assert!(self.offered().1.contains(&target), "{target:?} not among {:?}", self.offered());
        self.answer(match self.prompt().1 {
            ResolutionChoiceKind::ChooseTargetSet { .. } => ResolvedChoice::ChosenTargetSet(vec![target]),
            _ => ResolvedChoice::ChosenTarget(Some(target)),
        });
    }

    /// The active player gives an attacker's damage to the blockers it is
    /// asked about, all it can to each: `true` if they were asked.
    fn divide(&mut self) -> bool {
        let mut asked = false;
        while let Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::AssignCombatDamage { options, .. }, .. }) =
            self.state.awaiting_action.clone()
        {
            assert_eq!(self.prompt().0, self.state.active_player, "the attacker's controller divides its damage");
            self.answer(ResolvedChoice::ChosenIndex(options.len() - 1, options[options.len() - 1].clone()));
            asked = true;
        }
        asked
    }

    /// Pass (declaring no attack and no block, dividing damage as [`divide`]
    /// does) until `step` has begun and someone is asked something there.
    fn advance_to(&mut self, step: Step) {
        for _ in 0..200 {
            if self.state.step == step { return; }
            self.on();
        }
        panic!("never reached {step:?}");
    }
    /// One decision on, with nothing done.
    fn on(&mut self) {
        match &self.state.awaiting_action {
            Some(AwaitingAction::DeclareAttackers) => self.attack(&[], &[]),
            Some(AwaitingAction::DeclareBlockers { .. }) => self.block(&[]),
            None => self.pass(),
            Some(_) => assert!(self.divide(), "on the way: {:?}\n{}", self.state.awaiting_action, self.log()),
        }
    }
    /// The active player's attack: these at the other player, these at a
    /// planeswalker of theirs.
    fn attack(&mut self, at_player: &[ObjectId], at_walkers: &[(ObjectId, ObjectId)]) {
        self.advance_to(Step::DeclareAttackers);
        let active = self.state.active_player;
        let defender = self.state.opponent(active);
        self.act(active, &Action::DeclareAttackers {
            attackers: at_player.iter().map(|&a| (a, defender)).collect(), planeswalker_attacks: at_walkers.to_vec() });
    }
    fn block(&mut self, blocks: &[(ObjectId, ObjectId)]) {
        self.advance_to(Step::DeclareBlockers);
        let defender = self.state.opponent(self.state.active_player);
        self.act(defender, &Action::DeclareBlockers { assignments: blocks.to_vec() });
    }
    /// The blocks the defending player may make, as they are asked for them.
    fn may_block(&self) -> std::collections::HashMap<ObjectId, Vec<ObjectId>> {
        match self.legal().combat_prompt {
            Some(CombatPrompt::ChooseBlockers { legal_blocks, .. }) => legal_blocks,
            other => panic!("no block to declare: {other:?}"),
        }
    }

    fn obj(&self, id: ObjectId) -> &mtg_engine::state::GameObject { self.state.get_object(id).expect("in the game") }
    fn zone(&self, id: ObjectId) -> Zone { self.obj(id).zone }
    fn life(&self, who: PlayerId) -> i32 { self.state.get_player(who).life }
    fn named(&self, name: &str, who: PlayerId) -> Vec<ObjectId> {
        self.state.objects_in_id_order().iter()
            .filter(|o| o.zone == Zone::Battlefield && o.controller == who && self.state.name_of(o.id, &self.reg) == name)
            .map(|o| o.id).collect()
    }
    /// A permanent as each player is shown it, the same to both.
    fn shown(&self, id: ObjectId) -> Option<PermanentView> {
        let [one, other] = [P0, P1].map(|p| GameView::for_player(&self.state, p, &self.reg)
            .battlefield.into_iter().find(|v| v.object_id == id));
        assert_eq!(format!("{one:?}"), format!("{other:?}"));
        one
    }
    fn log(&self) -> String {
        self.state.game_log.iter().rev().take(40).rev().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}

fn obj(id: ObjectId) -> Target { Target::Object(id) }

// ----------------------------------------------- 506.4: removed from combat

/// What is done to a creature in combat, at a time a player has priority.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Way {
    /// Nothing: the combat goes on as it was declared.
    Nothing,
    /// Smite the Monstrous destroys it.
    Destroyed,
    /// Swords to Plowshares exiles it.
    Exiled,
    /// Lost in the Mist returns it to its owner's hand.
    Returned,
    /// Olivia Voldaren's controller takes it, or, controlling it already,
    /// goes on controlling it.
    Taken,
    /// It regenerates from Smite the Monstrous.
    Regenerated,
    /// A token copy of Fiend Hunter exiles it, and dies.
    GoneAndBack,
}

/// Where the creature is in the combat.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Role {
    Attacking { walker: bool, blockers: usize },
    /// Blocking, with another creature beside it or alone.
    Blocking { beside: bool },
}

impl Game {
    /// `by` does `way` to `it`, whose controller has it regenerate if need be.
    fn does(&mut self, by: PlayerId, way: Way, it: ObjectId, tools: &[ObjectId]) {
        let under = self.state.stack.len();
        let named = |g: &Self, name: &str| *tools.iter().find(|&&t| g.state.name_of(t, &g.reg) == name).expect(name);
        match way {
            Way::Nothing => {}
            Way::Destroyed => {
                let smite = named(self, "Smite the Monstrous");
                self.cast(by, smite, &[obj(it)]);
                self.resolve_top();
            }
            Way::Exiled => {
                let swords = named(self, "Swords to Plowshares");
                self.cast(by, swords, &[obj(it)]);
                self.resolve_top();
            }
            Way::Returned => {
                let (bolt, lost) = (named(self, "Lightning Bolt"), named(self, "Lost in the Mist"));
                self.cast(by, bolt, &[Target::Player(by)]);
                // Its two targets are asked for one after the other.
                self.cast(by, lost, &[]);
                self.choose(obj(bolt));
                self.choose(obj(it));
                self.resolve_top();
            }
            Way::Taken => {
                let olivia = named(self, "Olivia Voldaren");
                self.activate(by, olivia, 1, &[obj(it)], &[(ManaType::Black, 5)]);
                self.resolve_top();
            }
            Way::Regenerated => {
                let controller = self.obj(it).controller;
                self.activate(controller, it, 0, &[], &[(ManaType::Black, 1)]);
                self.resolve_top();
                let smite = named(self, "Smite the Monstrous");
                self.cast(by, smite, &[obj(it)]);
                self.resolve_top();
            }
            Way::GoneAndBack => {
                let (hunter, copy, bolt) =
                    (named(self, "Fiend Hunter"), named(self, "Cackling Counterpart"), named(self, "Lightning Bolt"));
                self.cast(by, copy, &[obj(hunter)]);
                self.resolve_top();
                let token = *self.named("Fiend Hunter", by).iter().find(|&&h| h != hunter).expect("the token");
                self.choose(obj(it));
                self.resolve_top();
                // "You may exile": yes.
                self.choose(obj(it));
                assert_eq!(self.zone(it), Zone::Exile, "exiled by the token");
                self.cast(by, bolt, &[obj(token)]);
                self.resolve_top();
                self.resolve_top();
                assert_eq!(self.zone(it), Zone::Battlefield, "returned as the token died");
            }
        }
        assert!(self.state.stack.len() == under && self.state.awaiting_action.is_none(), "{way:?} is done\n{}", self.log());
    }
}

/// What `by` has at hand to do any [`Way`] with: Olivia Voldaren and a Fiend
/// Hunter on the battlefield, and the spells.
fn tools(g: &mut Game, by: PlayerId) -> Vec<ObjectId> {
    let mut tools: Vec<ObjectId> = ["Olivia Voldaren", "Fiend Hunter"].iter().map(|name| g.put(name, by)).collect();
    for name in ["Smite the Monstrous", "Swords to Plowshares", "Lightning Bolt", "Lost in the Mist", "Cackling Counterpart"] {
        tools.push(g.hand(name, by));
    }
    tools
}

/// CR 506.4: "A permanent is removed from combat if it leaves the
/// battlefield, if its controller [...] changes, [...] if an effect
/// specifically removes it from combat, [...] or if it's an attacking or
/// blocking creature that regenerates [...]. A creature that's removed from
/// combat stops being an attacking, blocking, blocked, and/or unblocked
/// creature." The rest of the combat goes on: what it blocked stays blocked
/// (509.1h), what blocked it stays a blocking creature (509.1g), and neither
/// deals it damage, nor it them. Stromkirk Patrol (4/3, a Vampire) is the
/// creature; an Elite Inquisitor attacks beside it, so there are two combat
/// damage steps and a time between them.
#[test]
fn a_creature_taken_out_of_combat_any_way_is_out_of_it() {
    const ROLES: [Role; 8] = [
        Role::Attacking { walker: false, blockers: 0 }, Role::Attacking { walker: true, blockers: 0 },
        Role::Attacking { walker: false, blockers: 1 }, Role::Attacking { walker: true, blockers: 1 },
        Role::Attacking { walker: false, blockers: 2 }, Role::Attacking { walker: true, blockers: 2 },
        Role::Blocking { beside: false }, Role::Blocking { beside: true },
    ];
    const WAYS: [Way; 7] = [Way::Nothing, Way::Destroyed, Way::Exiled, Way::Returned, Way::Taken, Way::Regenerated, Way::GoneAndBack];
    let games = every("a creature attacking the player or a planeswalker, blocked by none, one or two, or blocking, alone or \
beside another; nothing done to it, or destroyed, exiled, returned to a hand, taken by the other player or kept by its own, \
regenerated, or exiled and returned to the battlefield; by either player, in either player's turn, and as attackers were \
declared, as blockers were declared or between the two combat damage steps", |e| {
        let active = e.one(&[P0, P1]);
        let defending = if active == P0 { P1 } else { P0 };
        let role = e.one(&ROLES);
        let way = e.one(&WAYS);
        let by = e.one(&[active, defending]);
        let (owner, attacks) = match role {
            Role::Attacking { .. } => (active, true),
            Role::Blocking { .. } => (defending, false),
        };
        // Before blocks nothing blocks and nothing is blocked.
        let when = match role {
            Role::Attacking { blockers: 0, .. } => e.one(&[Step::DeclareAttackers, Step::DeclareBlockers, Step::CombatDamage]),
            _ => e.one(&[Step::DeclareBlockers, Step::CombatDamage]),
        };

        let mut g = Game::new(Step::PrecombatMain, active);
        let patrol = g.put("Stromkirk Patrol", owner);
        let inquisitor = g.put("Elite Inquisitor", active);
        let liliana = g.put("Liliana of the Veil", defending);
        set_loyalty(&mut g.state, liliana, 9);
        // It is 5/4 with the Aura, and 4/3 without.
        let (power, toughness) = if way == Way::Regenerated { (5, 4) } else { (4, 3) };
        if way == Way::Regenerated { g.put_on("Skeletal Grimace", owner, patrol); }
        let tools = tools(&mut g, by);
        // Fortress Crab, 1/6: the creatures it meets.
        let crabs = [g.put("Fortress Crab", defending), g.put("Fortress Crab", defending)];
        let tusker = g.put("Kalonian Tusker", active);
        g.start();

        // The combat, up to the moment something is done.
        let (at_player, at_walker): (Vec<ObjectId>, Vec<(ObjectId, ObjectId)>) = match role {
            Role::Attacking { walker: false, .. } => (vec![inquisitor, patrol], vec![]),
            Role::Attacking { walker: true, .. } => (vec![inquisitor], vec![(patrol, liliana)]),
            Role::Blocking { .. } => (vec![inquisitor, tusker], vec![]),
        };
        let blocks: Vec<(ObjectId, ObjectId)> = match role {
            Role::Attacking { blockers, .. } => crabs[..blockers].iter().map(|&c| (c, patrol)).collect(),
            Role::Blocking { beside: false } => vec![(patrol, tusker)],
            Role::Blocking { beside: true } => vec![(patrol, tusker), (crabs[0], tusker)],
        };
        g.attack(&at_player, &at_walker);
        let out = way != Way::Nothing && !(way == Way::Taken && by == owner);
        if when == Step::DeclareAttackers {
            g.does(by, way, patrol, &tools);
            g.advance_to(Step::DeclareBlockers);
            let may = g.may_block();
            assert!(crabs.iter().all(|c| may[c].contains(&inquisitor)));
            assert!(crabs.iter().all(|c| may[c].contains(&patrol) == !out), "{may:?}");
        }
        g.block(&blocks);
        if when == Step::DeclareBlockers {
            g.does(by, way, patrol, &tools);
        }
        if when == Step::CombatDamage {
            g.advance_to(Step::CombatDamage);
            assert_eq!(g.life(defending), 18, "the Inquisitor's first strike damage, and none other yet");
            g.does(by, way, patrol, &tools);
        }

        // What each creature is, by the rule: removed, the Patrol is nothing
        // to the combat, and the others are what they were.
        for id in [patrol, inquisitor, tusker, crabs[0], crabs[1]] {
            let Some(v) = g.shown(id) else {
                assert_eq!(id, patrol);
                continue;
            };
            let gone = |x: ObjectId| out && x == patrol;
            let attacked = if gone(id) { None } else if at_player.contains(&id) { Some(AttackTarget::Player(defending)) }
                else { at_walker.iter().any(|(a, _)| *a == id).then_some(AttackTarget::Planeswalker(liliana)) };
            assert_eq!(v.attacking, attacked, "{}", v.name);
            assert_eq!(v.is_blocking, !gone(id) && blocks.iter().any(|(b, _)| *b == id), "{}", v.name);
            assert_eq!(v.blocked, !gone(id) && blocks.iter().any(|(_, a)| *a == id), "{}", v.name);
            let blocking: Vec<ObjectId> = blocks.iter().filter(|(b, a)| *b == id && !gone(id) && !gone(*a)).map(|(_, a)| *a).collect();
            assert_eq!(v.blocking, blocking, "{}", v.name);
            let blocked_by: Vec<ObjectId> = blocks.iter().filter(|(b, a)| *a == id && !gone(id) && !gone(*b)).map(|(b, _)| *b).collect();
            assert_eq!(v.blocked_by, blocked_by, "{}", v.name);
        }

        // The damage dealt, by the rule: what each creature still in the
        // combat assigns. An attacker divides its own as `divide` does, all
        // to the first of its blockers.
        g.advance_to(Step::EndCombat);
        let mut dealt = std::collections::BTreeMap::from([(patrol, 0), (tusker, 0), (crabs[0], 0), (crabs[1], 0)]);
        let (mut life, mut loyalty) = (18, 9);
        match role {
            Role::Attacking { walker, blockers: 0 } if !out => if walker { loyalty -= power } else { life -= power },
            Role::Attacking { blockers, .. } if !out => {
                *dealt.get_mut(&crabs[0]).unwrap() += power;
                *dealt.get_mut(&patrol).unwrap() += u32::try_from(blockers).unwrap();
            }
            Role::Attacking { .. } => {}
            Role::Blocking { beside } => {
                let first = if out { beside.then_some(crabs[0]) } else { Some(patrol) };
                if let Some(first) = first { *dealt.get_mut(&first).unwrap() += 3; }
                if beside { *dealt.get_mut(&tusker).unwrap() += 1; }
                if !out { *dealt.get_mut(&tusker).unwrap() += power; }
            }
        }
        // Swords to Plowshares gives its controller its power in life.
        let mut lives = std::collections::BTreeMap::from([(active, 20), (defending, i32::try_from(life).unwrap())]);
        if way == Way::Exiled { *lives.get_mut(&owner).unwrap() += i32::try_from(power).unwrap(); }
        assert_eq!((g.life(active), g.life(defending)), (lives[&active], lives[&defending]), "{role:?} {way:?}\n{}", g.log());
        assert_eq!(counters_of(&g.state, liliana, CounterType::Loyalty), loyalty, "{role:?} {way:?}");

        // The Patrol, wherever it went.
        let died = !out && dealt[&patrol] >= toughness;
        let zone = match way {
            Way::Destroyed => Zone::Graveyard,
            Way::Exiled => Zone::Exile,
            Way::Returned => Zone::Hand,
            _ if died => Zone::Graveyard,
            _ => Zone::Battlefield,
        };
        let o = g.obj(patrol);
        assert_eq!(o.zone, zone, "{role:?} {way:?}\n{}", g.log());
        assert_eq!(o.controller, if way == Way::Taken { by } else { owner });
        if zone == Zone::Battlefield {
            assert_eq!(o.damage_marked, dealt[&patrol]);
            // An attacker was tapped, a regenerated creature is, and one come back is not.
            assert_eq!(o.tapped, way != Way::GoneAndBack && (attacks || way == Way::Regenerated));
        }
        for (id, toughness) in [(tusker, 3), (crabs[0], 6), (crabs[1], 6)] {
            let o = g.obj(id);
            if dealt[&id] >= toughness {
                assert_eq!(o.zone, Zone::Graveyard, "{} was dealt {}", o.name, dealt[&id]);
            } else {
                assert_eq!((o.zone, o.damage_marked), (Zone::Battlefield, dealt[&id]), "{}: {role:?} {way:?}\n{}", o.name, g.log());
            }
        }
        assert_eq!((g.zone(inquisitor), g.obj(inquisitor).damage_marked), (Zone::Battlefield, 0));
    });
    // Two attacking roles are asked about at three times, the six others at two.
    assert_eq!(games, 2 * WAYS.len() * 2 * (2 * 3 + 6 * 2));
}

// ------------------------------------------------ 508.5: defending player

const WAYS: [Way; 7] = [Way::Nothing, Way::Destroyed, Way::Exiled, Way::Returned, Way::Taken, Way::Regenerated, Way::GoneAndBack];

fn other(p: PlayerId) -> PlayerId { PlayerId(1 - p.0) }

/// CR 508.5: "If an ability of an attacking creature refers to a defending
/// player, [...] the defending player it's referring to is the player that
/// creature is attacking, the controller of the planeswalker that creature is
/// attacking, [...]. If that creature is no longer attacking, the defending
/// player it's referring to is the player that creature was attacking before
/// it was removed from combat, [...]". Trepanation Blade, either player's, on
/// the attacking creature: the defending player reveals cards down to a land,
/// whoever controls the Blade or the creature by then, and the creature that
/// attacked gets +1/+0 for each if it is still there.
#[test]
fn the_defending_player_is_who_was_attacked_whatever_becomes_of_the_attacker() {
    let games = every("Trepanation Blade of either player on a creature of either player attacking the player or a planeswalker of \
theirs; as its ability waits nothing done, or the creature destroyed, exiled, returned to a hand, taken by either player, \
regenerated, or exiled and returned, by either player, or the Blade destroyed, or the planeswalker; none to two cards above \
the first land of each library", |e| {
        let active = e.one(&[P0, P1]);
        let defending = other(active);
        let blade_of = e.one(&[active, defending]);
        let walker = e.yes();
        let (way, by) = match e.of(9) {
            k @ 0..=6 => (Some(WAYS[k]), if k == 0 { active } else { e.one(&[active, defending]) }),
            7 => (None, active),
            _ => (None, defending),
        };
        // With no way named, `active` stands for the Blade destroyed and
        // `defending` for the planeswalker.
        let above = [e.of(3), e.of(3)];

        let mut g = Game::new(Step::PrecombatMain, active);
        let patrol = g.put("Stromkirk Patrol", active);
        let blade = g.put_on("Trepanation Blade", blade_of, patrol);
        let grimace = (way == Some(Way::Regenerated)).then(|| g.put_on("Skeletal Grimace", active, patrol));
        let liliana = g.put("Liliana of the Veil", defending);
        let tools = tools(&mut g, by);
        let naturalize = g.hand("Naturalize", active);
        let bolt = g.hand("Lightning Bolt", active);
        let libraries = [P0, P1].map(|p| {
            let mut cards = g.library("Grizzly Bears", p, above[usize::from(p.0)]);
            for name in ["Forest", "Grizzly Bears", "Forest"] { cards.extend(g.library(name, p, 1)); }
            cards
        });
        g.start();
        if walker { g.attack(&[], &[(patrol, liliana)]) } else { g.attack(&[patrol], &[]) }
        assert_eq!(g.state.stack.len(), 1, "the Blade's ability");
        match way {
            Some(way) => g.does(by, way, patrol, &tools),
            None if by == active => { g.cast(active, naturalize, &[obj(blade)]); g.resolve_top(); assert_eq!(g.zone(blade), Zone::Graveyard); }
            None => { g.cast(active, bolt, &[obj(liliana)]); g.resolve_top(); assert_eq!(g.zone(liliana), Zone::Graveyard); }
        }
        let power = g.state.effective_power(patrol, &g.reg);
        let graves: Vec<Vec<ObjectId>> = [P0, P1].iter().map(|p| g.state.get_player(*p).graveyard_order.clone()).collect();
        g.resolve_top();

        let revealed = above[usize::from(defending.0)] + 1;
        for p in [P0, P1] {
            let (all, k) = (&libraries[usize::from(p.0)], if p == defending { revealed } else { 0 });
            assert_eq!(g.state.get_player(p).library_order, all[k..], "p{}'s library: {way:?} by p{}", p.0, by.0);
            let mut pile = graves[usize::from(p.0)].clone();
            pile.extend(&all[..k]);
            assert_eq!(g.state.get_player(p).graveyard_order, pile, "p{}'s graveyard", p.0);
        }
        let still = matches!(way, None | Some(Way::Nothing | Way::Taken | Way::Regenerated));
        let gets = if still { i32::try_from(revealed).unwrap() } else { 0 };
        assert_eq!(g.state.effective_power(patrol, &g.reg), power.map(|p| p + gets), "{way:?}\n{}", g.log());
        assert!(grimace.is_none_or(|a| g.zone(a) == Zone::Battlefield));
    });
    assert_eq!(games, 2 * 2 * 2 * (1 + 6 * 2 + 2) * 9);
}

/// CR 508.5, 603.3d, 608.2b: "Whenever Grimgrin attacks, destroy target
/// creature defending player controls, then put a +1/+1 counter on
/// Grimgrin". The creatures offered are those the attacked player controls,
/// or the attacked planeswalker's controller, and no others; the one chosen
/// is destroyed if it is still a creature that player controls as the
/// ability resolves, whoever controls Grimgrin then, and if it is not the
/// ability does nothing at all, his counter included.
#[test]
fn grimgrins_target_is_the_defending_players_whatever_becomes_of_him() {
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Done { To(Way), TargetTaken, TargetSacrificed }
    let games = every("Grimgrin of either player attacking the player or a planeswalker of theirs, each creature the defending \
player controls his target; as his ability waits nothing done, or Grimgrin destroyed, exiled, returned to a hand, taken by the \
defending player or kept by his own, or exiled and returned, by either player, or his target taken by either player or \
sacrificed", |e| {
        let active = e.one(&[P0, P1]);
        let defending = other(active);
        let walker = e.yes();
        let done = e.one(&[Done::To(Way::Nothing), Done::To(Way::Destroyed), Done::To(Way::Exiled), Done::To(Way::Returned),
            Done::To(Way::Taken), Done::To(Way::GoneAndBack), Done::TargetTaken, Done::TargetSacrificed]);
        let by = match done {
            Done::To(Way::Nothing) | Done::TargetSacrificed => active,
            _ => e.one(&[active, defending]),
        };
        let mut g = Game::new(Step::PrecombatMain, active);
        let grimgrin = g.put("Grimgrin, Corpse-Born", active);
        g.put("Grizzly Bears", active);
        let liliana = g.put("Liliana of the Veil", defending);
        let tools = tools(&mut g, by);
        let theirs = [g.put("Stromkirk Patrol", defending), g.put("Fortress Crab", defending)];
        let cultist = (done == Done::TargetSacrificed).then(|| g.put("Disciple of Griselbrand", defending));
        // For Olivia: he is a Vampire too, as her first ability would make him.
        if done == Done::To(Way::Taken) { g.state.get_object_mut(grimgrin).unwrap().subtypes.push("Vampire".into()); }
        g.start();
        if walker { g.attack(&[], &[(grimgrin, liliana)]) } else { g.attack(&[grimgrin], &[]) }
        let (asked, mut options) = g.offered();
        assert_eq!(asked, active);
        options.sort_by_key(|t| format!("{t:?}"));
        let mut may: Vec<Target> = g.state.objects_in_id_order().iter()
            .filter(|o| o.zone == Zone::Battlefield && o.controller == defending && g.state.is_creature(o.id, &g.reg))
            .map(|o| obj(o.id)).collect();
        may.sort_by_key(|t| format!("{t:?}"));
        assert_eq!(options, may, "the creatures the defending player controls");
        let target = if done == Done::TargetTaken { theirs[0] } else { e.one(&theirs) };
        g.choose(obj(target));
        match done {
            Done::To(way) => g.does(by, way, grimgrin, &tools),
            Done::TargetTaken => g.does(by, Way::Taken, target, &tools),
            Done::TargetSacrificed => {
                let cultist = cultist.unwrap();
                g.give_priority(defending);
                add_mana(&mut g.state, defending, &[(ManaType::Colorless, 1)]);
                let sacrifice = g.legal().actions.iter().find(|a| matches!(a,
                    Action::ActivateAbility { object_id, sacrifice: Some(s), .. } if *object_id == cultist && *s == target)).cloned();
                let sacrifice = sacrifice.unwrap_or_else(|| panic!("{:?}", g.legal().actions));
                g.act(defending, &sacrifice);
                g.resolve_top();
            }
        }
        g.resolve_top();
        assert!(g.state.stack.is_empty() && g.state.awaiting_action.is_none());
        // Olivia's controller taking the target makes it the attacking
        // player's, if it is that player who does.
        let legal = match done {
            Done::TargetTaken => by == defending,
            Done::TargetSacrificed => false,
            Done::To(_) => true,
        };
        let stays = done == Done::TargetTaken && !legal;
        assert_eq!(g.zone(target), if stays { Zone::Battlefield } else { Zone::Graveyard }, "{done:?} by p{}\n{}", by.0, g.log());
        assert_eq!(g.zone(theirs[usize::from(target == theirs[0])]), Zone::Battlefield);
        let him = matches!(done, Done::To(Way::Nothing | Way::Taken) | Done::TargetTaken);
        assert_eq!(counters_of(&g.state, grimgrin, CounterType::PlusOnePlusOne), u32::from(him && legal), "{done:?} by p{}\n{}", by.0, g.log());
    });
    assert_eq!(games, 2 * 2 * (2 + 5 * 2 * 2 + 2 + 2));
}

// ------------------------------------- 510.4: two combat damage steps

/// CR 510.4: "If at least one attacking or blocking creature has first strike
/// [...] or double strike [...] as the combat damage step begins, the only
/// creatures that assign combat damage in that step are those with first
/// strike or double strike. [...] The only creatures that assign combat
/// damage in that step [the second] are the remaining attackers and blockers
/// that had neither first strike nor double strike as the first combat damage
/// step began, as well as the remaining attackers and blockers that currently
/// have double strike."
#[test]
fn what_a_creature_deals_in_two_damage_steps_is_by_what_it_had_as_each_began() {
    /// What is done for or to it, each at one time or the other.
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Done { Fury, Blindness, Rally, PikeDestroyed, Moonmist }
    let games = every("a creature with first strike, with double strike or with neither, attacking unblocked or blocking, \
another with first strike attacking beside or none; before the first combat damage step and between the two each or none of: \
first strike and two power given, four power taken, two power given, the Equipment that gives first strike destroyed, a first \
striker turned to a double striker", |e| {
        let active = e.one(&[P0, P1]);
        let name = e.one(&["Night Revelers", "Kruin Outlaw", "Terror of Kruin Pass"]);
        let pike = e.yes();
        let blocking = e.yes();
        let beside = e.yes();
        let mine = if blocking { other(active) } else { active };
        let possible: Vec<Done> = [Done::Fury, Done::Blindness, Done::Rally, Done::PikeDestroyed, Done::Moonmist].into_iter()
            .filter(|d| match d {
                Done::Fury => name == "Night Revelers",
                Done::PikeDestroyed => pike,
                Done::Moonmist => name == "Kruin Outlaw",
                _ => true,
            }).collect();
        let before = e.some(&possible);

        let mut g = Game::new(Step::PrecombatMain, active);
        let it = g.put(if name == "Terror of Kruin Pass" { "Kruin Outlaw" } else { name }, mine);
        g.state.get_object_mut(it).unwrap().is_transformed = name == "Terror of Kruin Pass";
        let equipped = pike.then(|| g.put_on("Runechanter's Pike", mine, it));
        // What it blocks, large enough to live through anything: its damage
        // says what was dealt.
        let monstrosity = g.put("Moldgraf Monstrosity", active);
        g.state.add_counters(monstrosity, CounterType::PlusOnePlusOne, 40);
        for p in [P0, P1] { g.state.get_player_mut(p).life = 100; }
        let spirit = g.put("Voiceless Spirit", active);
        let foe = other(mine);
        let spells: Vec<(Done, ObjectId, PlayerId)> = [(Done::Fury, "Vampiric Fury", mine), (Done::Blindness, "Hysterical Blindness", foe),
            (Done::Rally, "Rally the Peasants", mine), (Done::PikeDestroyed, "Naturalize", mine), (Done::Moonmist, "Moonmist", mine)]
            .into_iter().map(|(d, name, who)| (d, g.hand(name, who), who)).collect();
        let used = |g: &mut Game, done: &[Done]| for d in done {
            let (_, spell, who) = *spells.iter().find(|(k, ..)| k == d).unwrap();
            let targets: Vec<Target> = if *d == Done::PikeDestroyed { vec![obj(equipped.unwrap())] } else { vec![] };
            g.cast(who, spell, &targets);
            g.resolve_top();
        };
        g.start();
        let mut attackers = vec![];
        if blocking { attackers.push(monstrosity) } else { attackers.push(it) }
        if beside { attackers.push(spirit) }
        g.attack(&attackers, &[]);
        g.block(&if blocking { vec![(it, monstrosity)] } else { vec![] });
        used(&mut g, &before);

        // What it has, worked out from what was done: strikes as the first
        // step begins and as the second does, and its power in each.
        let strikes = |done: &[Done]| {
            let double = name == "Terror of Kruin Pass" || done.contains(&Done::Moonmist);
            let first = name == "Kruin Outlaw" || pike && !done.contains(&Done::PikeDestroyed) || done.contains(&Done::Fury);
            (first, double)
        };
        let pile = |g: &Game| g.state.get_player(mine).graveyard_order.iter()
            .filter(|&&c| matches!(g.state.name_of(c, &g.reg).as_str(), "Vampiric Fury" | "Rally the Peasants" | "Naturalize" | "Moonmist")).count();
        let power = |g: &Game, done: &[Done]| {
            let base = match name { "Night Revelers" => 4, "Kruin Outlaw" if !done.contains(&Done::Moonmist) => 2, _ => 3 };
            let has = |d| i32::from(done.contains(&d));
            let pike = if pike && !done.contains(&Done::PikeDestroyed) { i32::try_from(pile(g)).unwrap() } else { 0 };
            (base + 2 * has(Done::Fury) + 2 * has(Done::Rally) - 4 * has(Done::Blindness) + pike).max(0)
        };
        // The Monstrosity was dealt it, or the player attacked.
        let dealt = |g: &Game| if blocking { i32::try_from(g.obj(monstrosity).damage_marked).unwrap() } else { 100 - g.life(foe) };
        // The Spirit beside it, 2/1, deals in the first step alone, nothing
        // if Moonmist prevents it, and is given and taken power with it.
        let spirits = |done: &[Done]| {
            let has = |d| i32::from(done.contains(&d));
            if beside && !blocking { (1 - has(Done::Moonmist)) * (2 + 2 * has(Done::Rally) - 4 * has(Done::Blindness)).max(0) } else { 0 }
        };
        let (first, double) = strikes(&before);
        let two_steps = first || double || beside;
        let mut expected = 0;
        if !two_steps {
            expected += power(&g, &before);
            g.advance_to(Step::EndCombat);
            assert_eq!(dealt(&g), expected, "{name} {before:?}\n{}", g.log());
            return;
        }
        if first || double { expected += power(&g, &before); }
        g.advance_to(Step::CombatDamage);
        expected += spirits(&before);
        assert_eq!(dealt(&g), expected, "{name} {before:?} in the first step\n{}", g.log());
        let left: Vec<Done> = possible.iter().copied().filter(|d| !before.contains(d)).collect();
        let between = e.some(&left);
        used(&mut g, &between);
        let all: Vec<Done> = before.iter().chain(&between).copied().collect();
        let (_, now_double) = strikes(&all);
        let again = now_double || !(first || double);
        if again { expected += power(&g, &all); }
        g.advance_to(Step::EndCombat);
        assert_eq!(dealt(&g), expected, "{name} {before:?}, then {between:?}\n{}", g.log());
    });
    assert!(games > 1000, "{games}");
}

// ----------------------------------------- 405: a stack with more than one

/// CR 405.2, 405.5: "The stack keeps track of the order that spells and/or
/// abilities were added to it. Each time an object is put on the stack, it's
/// put on top of all objects already there." "When all players pass in
/// succession, the top (last-added) spell or ability on the stack resolves.
/// If the stack is empty when all players pass, the current step or phase
/// ends and the next begins."
#[test]
fn whatever_is_put_on_a_stack_goes_on_top_and_leaves_it_first() {
    /// One object put on the stack, as its number of those put there.
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Put { Bolt(PlayerId), Regenerate(PlayerId), DevilsTrigger }
    let games = every("no to four spells cast or abilities activated one on the other, each a Lightning Bolt at the other \
player or Manor Skeleton's regeneration, each by either player, in either player's turn, with one player's Charmbreaker Devils \
or without, whose ability triggers on each spell of theirs", |e| {
        let active = e.one(&[P0, P1]);
        let devils = e.yes();
        let mut g = Game::new(Step::PrecombatMain, active);
        let skeletons = [P0, P1].map(|p| g.put("Manor Skeleton", p));
        let devils = devils.then(|| g.put("Charmbreaker Devils", P1));
        let mut bolts = [P0, P1].map(|p| (0..4).map(|_| g.hand("Lightning Bolt", p)).collect::<Vec<_>>());
        g.start();
        let mut put: Vec<Put> = vec![];
        let n = e.of(5);
        for _ in 0..n {
            let who = e.one(&[P0, P1]);
            let i = usize::from(who.0);
            let under: Vec<String> = g.state.stack.iter().map(|x| format!("{x:?}")).collect();
            if e.yes() {
                let bolt = bolts[i].pop().unwrap();
                g.cast(who, bolt, &[Target::Player(other(who))]);
                put.push(Put::Bolt(who));
                if devils.is_some() && who == P1 { put.push(Put::DevilsTrigger); }
            } else {
                g.activate(who, skeletons[i], 0, &[], &[(ManaType::Black, 2)]);
                put.push(Put::Regenerate(who));
            }
            assert_eq!(g.holder(), who, "who put it there has priority (117.3c)");
            assert_eq!(g.state.stack.len(), put.len());
            let now: Vec<String> = g.state.stack.iter().map(|x| format!("{x:?}")).collect();
            assert_eq!(now[..under.len()], under, "what was there already is under it, as it was");
            // Both players are shown all of it, the top first.
            for p in [P0, P1] {
                let shown = GameView::for_player(&g.state, p, &g.reg).stack;
                assert_eq!(shown.len(), put.len());
                for (row, x) in shown.iter().zip(put.iter().rev()) {
                    let (name, who) = match x {
                        Put::Bolt(who) => ("Lightning Bolt", *who),
                        Put::Regenerate(who) => ("Manor Skeleton ability", *who),
                        Put::DevilsTrigger => ("Charmbreaker Devils's triggered ability", P1),
                    };
                    assert!(row.name.starts_with(name) && row.controller == who, "{x:?} is shown as {row:?}");
                }
            }
        }
        let (mut life, mut shields, mut power) = ([20, 20], [0, 0], 4);
        while let Some(top) = put.pop() {
            g.resolve_top();
            match top {
                Put::Bolt(who) => life[usize::from(other(who).0)] -= 3,
                Put::Regenerate(who) => shields[usize::from(who.0)] += 1,
                Put::DevilsTrigger => power += 4,
            }
            assert_eq!(g.state.stack.len(), put.len(), "one resolves and no more");
            assert_eq!([g.life(P0), g.life(P1)], life, "{top:?} resolved\n{}", g.log());
            assert_eq!(skeletons.map(|s| g.obj(s).regeneration_shields), shields, "{top:?} resolved\n{}", g.log());
            if let Some(devils) = devils { assert_eq!(g.state.effective_power(devils, &g.reg), Some(power)); }
            assert_eq!((g.holder(), g.state.step), (active, Step::PrecombatMain), "the active player has priority (117.3b)");
        }
        g.pass();
        g.pass();
        assert_ne!(g.state.step, Step::PrecombatMain, "the stack was empty when both passed");
    });
    assert_eq!(games, 2 * 2 * (1 + 4 + 16 + 64 + 256));
}

// ----------------------------------------- 400-404: hands and other zones

/// CR 400.12: "Some effects instruct a player to do something to a zone
/// (such as "Shuffle your hand into your library"). That action is performed
/// on all cards in that zone. The zone itself is not affected." Night
/// Terrors has a player reveal their hand: every card of it is shown to
/// both players, lands with the rest, a nonland card of it, the one the
/// caster chooses, is exiled, and the others stay where they were.
#[test]
fn a_hand_revealed_is_every_card_of_it() {
    let kinds = ["Forest", "Lightning Bolt", "Grizzly Bears", "Liliana of the Veil"];
    let games = every("Night Terrors cast by either player at either, whose hand holds each no to three cards of a land, an \
instant, a creature and a planeswalker, for each nonland card of it", |e| {
        let caster = e.one(&[P0, P1]);
        let target = e.one(&[P0, P1]);
        let mut g = Game::new(Step::PrecombatMain, caster);
        let terrors = g.hand("Night Terrors", caster);
        g.hand("Moonmist", other(target));
        let names: Vec<&str> = (0..e.of(4)).map(|_| e.one(&kinds)).collect();
        let hand: Vec<ObjectId> = names.iter().map(|name| g.hand(name, target)).collect();
        g.start();
        g.cast(caster, terrors, &[Target::Player(target)]);
        let before: Vec<(ObjectId, Zone)> = g.state.objects_in_id_order().iter().map(|o| (o.id, o.zone)).collect();
        let said = g.state.game_log.len();
        g.resolve_top();
        let nonland: Vec<ObjectId> = names.iter().zip(&hand).filter(|(name, _)| **name != "Forest").map(|(_, &id)| id).collect();
        let exiled = match nonland[..] {
            [] => None,
            [one] => Some(one),
            _ => {
                let (asked, mut options) = g.offered();
                options.sort_by_key(|t| format!("{t:?}"));
                let mut want: Vec<Target> = nonland.iter().map(|&id| obj(id)).collect();
                want.sort_by_key(|t| format!("{t:?}"));
                assert_eq!((asked, options), (caster, want), "every nonland card of the hand, to the caster");
                let one = e.one(&nonland);
                g.choose(obj(one));
                Some(one)
            }
        };
        let reveals = format!("p{} reveals hand: ", target.0);
        let lines: Vec<String> = g.state.game_log[said..].iter()
            .filter_map(|x| x.message.split_once(&reveals).map(|(_, rest)| rest.to_string())).collect();
        assert_eq!(lines.len(), 1, "revealed once\n{}", g.log());
        let mut told: Vec<&str> = if names.is_empty() { vec![] } else { lines[0].split(", ").collect() };
        let mut held = names.clone();
        told.sort_unstable();
        held.sort_unstable();
        assert_eq!(told, held, "every card of the hand is revealed: {}", lines[0]);
        for (id, was) in before {
            let now = if id == terrors { Zone::Graveyard } else if Some(id) == exiled { Zone::Exile } else { was };
            assert_eq!(g.zone(id), now, "{}\n{}", g.state.name_of(id, &g.reg), g.log());
        }
    });
    // Hands of three have 4^3 orders of kinds, each asked for as many times
    // as it has nonland cards, or once.
    let asked = |n: u32| (0..4u32.pow(n)).map(|k| (0..n).filter(|i| k / 4u32.pow(*i) % 4 != 0).count().max(1)).sum::<usize>();
    assert_eq!(games, 2 * 2 * (0..4).map(asked).sum::<usize>());
}

/// CR 402.1, 403.1, 404.1: "At the beginning of the game, each player draws
/// a number of cards equal to that player's starting hand size, normally
/// seven." "The battlefield starts out empty." "Each player's graveyard
/// starts out empty." So do the stack and exile, and the library holds the
/// rest of the deck. A player who took mulligans has as many cards fewer,
/// put on the bottom of their library (103.5).
#[test]
fn a_game_starts_with_nothing_but_a_hand_and_a_library_for_each_player() {
    let reg = registry();
    let games = every("either player going first and no to seven mulligans for each", |e| {
        let first = e.one(&[P0, P1]);
        let mulligans = [e.of(8), e.of(8)];
        let deck = Decklist { entries: vec![("Forest".into(), 20), ("Grizzly Bears".into(), 20)] };
        let mut s = engine::setup_game(&GameConfig {
            player_names: vec!["P0".into(), "P1".into()],
            decklists: vec![deck.clone(), deck],
            starting_life: 20,
            starting_player: Some(first),
            rng_seed: Some(1 + mulligans[0] as u64 + 8 * mulligans[1] as u64),
        }, &reg);
        for p in [P0, P1] { assert_eq!(s.objects_in_zone(Zone::Hand, p).len(), 7); }
        engine::run_mulligan_phase(&mut s, &reg, |s, p, legal| {
            if let Some(set) = &legal.set_prompt { return set.answer(set.options[..set.min].to_vec()); }
            let again = Action::MulliganMull;
            if (s.get_player(p).mulligan_count as usize) < mulligans[usize::from(p.0)] {
                assert!(legal.permits(&again), "p{} may take mulligan {}", p.0, s.get_player(p).mulligan_count + 1);
                again
            } else {
                assert_eq!(legal.permits(&again), s.get_player(p).mulligan_count < 7);
                Action::MulliganKeep
            }
        });
        for (p, taken) in [P0, P1].into_iter().zip(mulligans) {
            assert_eq!(s.objects_in_zone(Zone::Hand, p).len(), 7 - taken, "p{} after {taken}", p.0);
            assert_eq!(s.get_player(p).library_order.len(), 33 + taken);
            assert!(s.get_player(p).graveyard_order.is_empty());
        }
        let elsewhere: Vec<Zone> = s.objects_in_id_order().iter().map(|o| o.zone)
            .filter(|z| !matches!(z, Zone::Hand | Zone::Library)).collect();
        assert!(elsewhere.is_empty() && s.stack.is_empty(), "{elsewhere:?}");
        assert_eq!(s.objects_in_id_order().len(), 80);
    });
    assert_eq!(games, 2 * 8 * 8);
}

/// CR 402.2: "Each player has a maximum hand size, which is normally seven
/// cards. A player may have any number of cards in their hand, but as part
/// of their cleanup step, the player must discard excess cards down to the
/// maximum hand size."
#[test]
fn a_hand_is_cut_to_seven_in_its_players_own_cleanup_and_at_no_other_time() {
    let games = every("hands of no to twelve cards for the player whose turn it is and of none, seven, eight or twelve for the \
other, in either player's turn; one or two cards over, each set of them discarded, and more, the first and the last of the \
hand", |e| {
        let active = e.one(&[P0, P1]);
        let sizes = [e.of(13), e.one(&[0, 7, 8, 12])];
        let mut g = Game::new(Step::PostcombatMain, active);
        for p in [P0, P1] { g.library("Forest", p, 2); }
        let hands = [active, other(active)].iter().zip(sizes)
            .map(|(&p, n)| (0..n).map(|_| g.hand("Grizzly Bears", p)).collect::<Vec<_>>()).collect::<Vec<_>>();
        g.start();
        let excess = sizes[0].saturating_sub(7);
        // The two hands are what they were at every decision up to the cleanup step.
        let mut discarded: Option<Vec<ObjectId>> = None;
        let (state, reg) = (&mut g.state, &g.reg);
        engine::resume_game_loop(state, reg, |s, p, legal| {
            if s.active_player != active || discarded.is_some() { return Action::AbandonGame; }
            for (q, hand) in [active, other(active)].iter().zip(&hands) {
                assert_eq!(s.objects_in_zone(Zone::Hand, *q).len(), hand.len(), "in {:?}", s.step);
            }
            let Some(set) = &legal.set_prompt else { return Action::PassPriority };
            assert_eq!((s.step, p, set.min, set.max), (Step::Cleanup, active, excess, excess));
            let mut options = set.options.clone();
            options.sort_unstable();
            assert_eq!(options, hands[0], "any of the hand");
            let mut cards: Vec<ObjectId> = vec![];
            if excess <= 2 {
                for _ in 0..excess {
                    let from = cards.last().map_or(0, |last: &ObjectId| options.iter().position(|c| c == last).unwrap() + 1);
                    let left = excess - cards.len();
                    cards.push(options[from + e.of(options.len() - from - (left - 1))]);
                }
            } else if e.yes() {
                cards = options[..excess].to_vec();
            } else {
                cards = options[options.len() - excess..].to_vec();
            }
            discarded = Some(cards.clone());
            set.answer(cards)
        });
        assert_eq!(discarded.is_some(), excess > 0, "asked if there are cards over, and only then");
        let gone = discarded.unwrap_or_default();
        assert_eq!(g.state.active_player, other(active), "the other player's turn has begun");
        for (k, p) in [active, other(active)].into_iter().enumerate() {
            let mut kept: Vec<ObjectId> = hands[k].clone();
            if k == 0 { kept.retain(|c| !gone.contains(c)); }
            let mut held = g.state.objects_in_zone(Zone::Hand, p).iter().map(|o| o.id)
                .filter(|c| hands[k].contains(c)).collect::<Vec<_>>();
            held.sort_unstable();
            assert_eq!(held, kept, "p{}'s hand", p.0);
            let mut pile = g.state.get_player(p).graveyard_order.clone();
            pile.sort_unstable();
            assert_eq!(pile, if k == 0 { gone.clone() } else { vec![] }, "p{}'s graveyard", p.0);
        }
    });
    assert_eq!(games, 2 * 4 * (8 + 8 + 36 + 3 * 2));
}

/// The names of the pool's cards, in order.
fn pool(reg: &CardRegistry) -> Vec<String> {
    let mut pool: Vec<String> = reg.all_names().into_iter().map(ToString::to_string).collect();
    pool.sort_unstable();
    pool
}

/// CR 400.2, 401.2, 402.3: "Hidden zones are zones in which not all players
/// can be expected to see the cards' faces. Library and hand are hidden
/// zones". Whatever card of the pool the other player holds or has in their
/// library, and wherever in a player's own library it is, that player is
/// shown the same game.
#[test]
fn no_card_of_the_pool_is_seen_in_a_hidden_zone() {
    let reg = registry();
    let pool = pool(&reg);
    let mut cards = 0;
    let shown = |name: &str, at: usize, seat: PlayerId| {
        let mut g = Game::new(Step::PrecombatMain, P0);
        for p in [P0, P1] {
            for on_board in ["Olivia Voldaren", "Delver of Secrets", "Forest"] { g.put(on_board, p); }
            g.hand("Lightning Bolt", p);
        }
        match at {
            0 => { g.hand(name, other(seat)); }
            1 => { g.library(name, other(seat), 1); g.library("Forest", other(seat), 1); }
            2 => { g.library(name, seat, 1); g.library("Grizzly Bears", seat, 1); g.library("Forest", seat, 1); }
            _ => { g.library("Forest", seat, 1); g.library("Grizzly Bears", seat, 1); g.library(name, seat, 1); }
        }
        serde_json::to_value(GameView::for_player(&g.state, seat, &reg)).unwrap()
    };
    // The ids of a library's cards are given as they are put there, so a
    // library put there another way round is compared without them; the
    // order it is listed in is what must not say how it lies.
    let without_ids = |mut v: serde_json::Value| {
        if let Some(library) = v["your_library_cards"].as_array_mut() {
            for card in library.iter_mut() { card["object_id"] = serde_json::Value::Null; }
        }
        v
    };
    for seat in [P0, P1] {
        let [hand, library] = [0, 1].map(|at| shown("Grizzly Bears", at, seat));
        for name in &pool {
            assert_eq!(shown(name, 0, seat), hand, "p{} is shown that the other player holds {name}", seat.0);
            assert_eq!(shown(name, 1, seat), library, "p{} is shown {name} in the other player's library", seat.0);
            assert_eq!(without_ids(shown(name, 2, seat)), without_ids(shown(name, 3, seat)),
                "p{} is shown where {name} is in their own library", seat.0);
            cards += 1;
        }
    }
    println!("every: no_card_of_the_pool_is_seen_in_a_hidden_zone | each of the pool's {} cards in the other player's hand, in \
their library, and on the top and at the bottom of a player's own library, as each player is shown the game | games {}",
        pool.len(), 4 * cards);
    assert!(cards >= 2 * 270);
}

/// CR 400.2, 402.3: nor is a card seen as it is drawn, or once it is held.
/// A turn of the other player's, who draws the card and casts nothing, is
/// the same at every decision a player makes in it, in what they are shown,
/// what they may do, and what the log says to them.
#[test]
fn nothing_shows_which_card_the_other_player_drew() {
    let turn = |name: &str, seat: PlayerId| {
        let them = other(seat);
        let mut g = Game::new(Step::Upkeep, them);
        for p in [P0, P1] {
            g.put("Olivia Voldaren", p);
            for land in ["Island", "Island", "Mountain", "Swamp", "Forest", "Plains", "Forest", "Swamp"] { g.put(land, p); }
            g.hand("Lightning Bolt", p);
        }
        g.library(name, them, 1);
        for p in [P0, P1] { g.library("Forest", p, 3); }
        g.start();
        let mut seen: Vec<String> = vec![];
        let (state, reg) = (&mut g.state, &g.reg);
        engine::resume_game_loop(state, reg, |s, p, legal| {
            if s.active_player == seat && s.step == Step::PrecombatMain { return Action::AbandonGame; }
            assert!(s.awaiting_action.is_none() || legal.combat_prompt.is_some(), "no question on the way: {:?}", s.awaiting_action);
            if p == seat { seen.push(format!("{} {:?}", serde_json::to_value(GameView::for_player(s, seat, reg)).unwrap(), legal.actions)); }
            match legal.combat_prompt {
                Some(CombatPrompt::ChooseAttackers { .. }) => Action::DeclareAttackers { attackers: vec![], planeswalker_attacks: vec![] },
                Some(CombatPrompt::ChooseBlockers { .. }) => Action::DeclareBlockers { assignments: vec![] },
                None => Action::PassPriority,
            }
        });
        assert_eq!((g.state.active_player, g.state.objects_in_zone(Zone::Hand, them).len()), (seat, 2), "drawn and kept");
        seen.extend(g.state.game_log.iter().filter(|x| x.level != LogLevel::Private).map(|x| x.message.clone()));
        seen
    };
    let mut games = 0;
    for seat in [P0, P1] {
        let as_shown = turn("Grizzly Bears", seat);
        for name in &pool(&registry()) {
            games += 1;
            let shown = turn(name, seat);
            for (now, was) in shown.iter().zip(&as_shown) {
                assert_eq!(now, was, "p{} is shown that the other player has drawn {name}", seat.0);
            }
            assert_eq!(shown.len(), as_shown.len());
        }
    }
    println!("every: nothing_shows_which_card_the_other_player_drew | each of the pool's cards drawn by the other player, and \
either player asked, shown and told the same through that turn | games {games}");
    assert!(games >= 2 * 270);
}

// ------------------- 301.5d, 303.4e: whose an attachment is

/// CR 301.5d, 303.4e: "An Equipment's controller is separate from the
/// equipped creature's controller; the two need not be the same. Changing
/// control of the creature doesn't change control of the Equipment, and vice
/// versa. Only the Equipment's controller can activate its abilities.
/// However, if the Equipment grants an ability to the equipped creature (with
/// "gains" or "has"), the equipped creature's controller is the only one who
/// can activate that ability." The same of an Aura.
#[test]
fn an_attachment_is_its_controllers_whoever_takes_the_creature() {
    let reg = registry();
    let mut attachments: Vec<String> = reg.all_names().into_iter().filter(|name| {
        let data = reg.card_data(reg.get_id_by_name(name).unwrap()).unwrap();
        let has = |sub: &str| data.subtypes.iter().any(|s| s == sub);
        has("Equipment") || has("Aura") && data.oracle_text.starts_with("Enchant creature")
    }).map(ToString::to_string).collect();
    attachments.sort_unstable();
    assert_eq!(attachments.len(), 11 + 13, "{attachments:?}");
    let names: Vec<&str> = attachments.iter().map(String::as_str).collect();
    let games = every("each Equipment and each Aura that enchants creatures, either player's, on a creature of either player \
that either player's Olivia Voldaren takes, hexproof allowing, or that nobody does, in either player's main phase", |e| {
        let name = e.one(&names);
        let active = e.one(&[P0, P1]);
        let whose = e.one(&[P0, P1]);
        let owner = e.one(&[P0, P1]);
        let taker = e.one(&[None, Some(P0), Some(P1)]);
        let mut g = Game::new(Step::PrecombatMain, active);
        let olivias = [P0, P1].map(|p| g.put("Olivia Voldaren", p));
        let patrol = g.put("Stromkirk Patrol", owner);
        let it = g.put_on(name, whose, patrol);
        g.start();
        // Mask of Avacyn gives hexproof, so the other player can't take it.
        let taker = taker.filter(|&t| name != "Mask of Avacyn" || t == owner);
        if let Some(taker) = taker {
            g.activate(taker, olivias[usize::from(taker.0)], 1, &[obj(patrol)], &[(ManaType::Black, 5)]);
            g.resolve_top();
        }
        let controller = taker.unwrap_or(owner);
        assert_eq!(g.obj(patrol).controller, controller);
        assert_eq!((g.zone(it), g.obj(it).controller, g.obj(it).attached_to), (Zone::Battlefield, whose, Some(patrol)), "{name}");
        for who in [active, other(active)] {
            g.give_priority(who);
            add_mana(&mut g.state, who, &[(ManaType::Black, 9)]);
            let legal = g.legal();
            let offers = |source: ObjectId| legal.actions.iter().filter_map(|a| match a {
                Action::ActivateAbility { object_id, targets, source_card_id, .. } if *object_id == source =>
                    Some((targets.clone(), *source_card_id)),
                _ => None,
            }).collect::<Vec<_>>();
            // Its own ability: equip, "activate only as a sorcery", at a
            // creature its controller controls (702.6a). No Aura has one.
            let equipment = g.reg.card_data(g.obj(it).card_id).unwrap().subtypes.iter().any(|s| s == "Equipment");
            let mut at: Vec<String> = offers(it).into_iter().map(|(t, _)| format!("{t:?}")).collect();
            at.sort_unstable();
            at.dedup();
            let mut may: Vec<String> = if equipment && who == whose && who == active {
                [olivias[0], olivias[1], patrol].iter().filter(|&&c| g.obj(c).controller == who).map(|&c| format!("{:?}", vec![obj(c)])).collect()
            } else { vec![] };
            may.sort_unstable();
            if name == "Demonmail Hauberk" {
                // Its equip costs a creature: none can go to equip itself,
                // and which are offered beside which cost is another rule's.
                assert_eq!(at.is_empty(), may.is_empty(), "{name} of p{} offered to p{}", whose.0, who.0);
            } else {
                assert_eq!(at, may, "{name} of p{} offered to p{}", whose.0, who.0);
            }
            // The ability it gives is the creature's controller's.
            let given = offers(patrol).into_iter().filter(|(_, from)| *from == Some(g.obj(it).card_id)).count();
            let may = who == controller && match name {
                "Skeletal Grimace" => true,
                // "{T}, Sacrifice Blazing Torch": a creature come this turn
                // can't be tapped for it (302.6), and nobody sacrifices what
                // they do not control (701.21a).
                "Blazing Torch" => whose == controller && controller == owner,
                _ => false,
            };
            assert_eq!(given > 0, may, "what {name} of p{} gives p{}'s creature is offered to p{}: {:?}", whose.0, controller.0, who.0, legal.actions);
        }
    });
    assert_eq!(games, 24 * 2 * 2 * 2 * 3);
}

// --------------------------------- 208.2: power and toughness that count

/// CR 208.2, 208.2a: "Rather than a fixed number, some creature cards have
/// power and/or toughness that includes a star (*)." "[...] This ability
/// functions everywhere, even outside the game." The count is taken of the
/// card's controller, or of its owner where it has no controller, and counts
/// the card itself where it is among what is counted; nothing else gives a
/// card that is not on the battlefield any power.
#[test]
fn a_creature_with_a_star_is_as_large_as_what_it_counts_in_every_zone() {
    let games = every("Boneyard Wurm, Splinterfright, Sturmgeist or Geist-Honored Monk of either player in its owner's hand, \
library or graveyard, in exile, on the stack or on the battlefield under either player; none to three creature cards in each \
graveyard beside an instant, cards in each hand and creatures on each side, and Glorious Anthem on the battlefield or not", |e| {
        let name = e.one(&["Boneyard Wurm", "Splinterfright", "Sturmgeist", "Geist-Honored Monk"]);
        let owner = e.one(&[P0, P1]);
        let place = e.one(&[Zone::Hand, Zone::Library, Zone::Graveyard, Zone::Exile, Zone::Stack, Zone::Battlefield]);
        let taken = place == Zone::Battlefield && e.yes();
        let anthem = e.yes();
        let counts = [e.of(4), e.of(4)];
        let mut g = Game::new(Step::PrecombatMain, owner);
        let it = if place == Zone::Battlefield { g.put(name, owner) } else { g.hand(name, owner) };
        for (p, n) in [P0, P1].into_iter().zip(counts) {
            g.graveyard("Lightning Bolt", p);
            for _ in 0..n {
                match name {
                    "Sturmgeist" => { g.hand("Forest", p); }
                    "Geist-Honored Monk" => { g.put("Grizzly Bears", p); }
                    _ => { g.graveyard("Grizzly Bears", p); }
                }
            }
        }
        if anthem { g.put("Glorious Anthem", owner); }
        // The two sides differ in what is not counted, too.
        g.put("Forest", P0);
        match place {
            Zone::Hand | Zone::Battlefield => {}
            Zone::Graveyard | Zone::Exile => { g.state.move_object(it, place, &g.reg); }
            Zone::Library => {
                g.state.move_object(it, place, &g.reg);
                let order = &mut g.state.get_player_mut(owner).library_order;
                if !order.contains(&it) { order.push(it); }
            }
            Zone::Stack => {
                g.start();
                g.cast(owner, it, &[]);
            }
            _ => unreachable!("not in the range"),
        }
        if taken { g.state.change_control(it, other(owner)); }
        let you = if taken { other(owner) } else { owner };
        let itself = usize::from(match name {
            "Sturmgeist" => place == Zone::Hand,
            "Geist-Honored Monk" => place == Zone::Battlefield,
            _ => place == Zone::Graveyard,
        });
        let counted = counts[usize::from(you.0)] + itself;
        let more = i32::from(anthem && place == Zone::Battlefield && !taken);
        let want = i32::try_from(counted).unwrap() + more;
        assert_eq!((g.state.effective_power(it, &g.reg), g.state.effective_toughness(it, &g.reg)), (Some(want), Some(want)),
            "{name} of p{} in {place:?}, taken {taken}, beside {counts:?}", owner.0);
        // And it is shown so to its owner, wherever they are shown it.
        let view = GameView::for_player(&g.state, owner, &g.reg);
        let shown = match place {
            Zone::Hand => view.your_hand.iter().find(|c| c.object_id == it).map(|c| (c.power, c.toughness)),
            Zone::Library => view.your_library_cards.iter().find(|c| c.object_id == it).map(|c| (c.power, c.toughness)),
            Zone::Graveyard => view.graveyards[usize::from(owner.0)].1.iter().find(|c| c.object_id == it).map(|c| (c.power, c.toughness)),
            Zone::Exile => view.exile.iter().find(|c| c.object_id == it).map(|c| (c.power, c.toughness)),
            Zone::Stack => view.stack.iter().find(|c| c.object_id == it).map(|c| (c.power, c.toughness)),
            _ => view.battlefield.iter().find(|c| c.object_id == it).map(|c| (c.effective_power, c.effective_toughness)),
        };
        assert_eq!(shown, Some((Some(want), Some(want))), "{name} in {place:?} as p{} is shown it", owner.0);
    });
    assert_eq!(games, 4 * 2 * (5 + 2) * 2 * 16);
}

/// CR 201.2a: "Two or more objects have the same name if they have at least
/// one name in common, even if one or more of those objects have additional
/// names", and 707.2, 712.8: the name of a copy is what it copies, of a
/// double-faced permanent the face's that is up, and of a token its
/// subtypes and "Token" (111.4). Sever the Bloodline exiles its target and
/// every other creature with the same name, whoever's.
#[test]
fn sever_the_bloodline_takes_the_creatures_of_one_name_and_no_other() {
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Kind { Card(&'static str), Back, TokenCopy, Twin, Zombie, Spirit }
    // Each beside the name it has.
    let kinds = [(Kind::Card("Grizzly Bears"), "Grizzly Bears"), (Kind::Card("Walking Corpse"), "Walking Corpse"),
        (Kind::Card("Kruin Outlaw"), "Kruin Outlaw"), (Kind::Back, "Terror of Kruin Pass"), (Kind::TokenCopy, "Grizzly Bears"),
        (Kind::Twin, "Kruin Outlaw"), (Kind::Zombie, "Zombie Token"), (Kind::Spirit, "Spirit Token")];
    let reg = registry();
    let games = every("Sever the Bloodline at each of three creatures, each of them of either player and a card, a card with its \
back face up, a token copy, a copy that is a card or a token of one of two subtypes", |e| {
        let mut g = Game::new(Step::PrecombatMain, P0);
        let bears = g.put("Grizzly Bears", P1);
        let outlaw = g.put("Kruin Outlaw", P1);
        let mut there = vec![];
        for k in 0..3 {
            // Two of no order between them.
            let from = if k == 2 { there.last().map_or(0, |&(_, _, n): &(ObjectId, &str, usize)| n) } else { 0 };
            let n = from + e.of(2 * kinds.len() - from);
            let ((kind, name), who) = (kinds[n / 2], [P0, P1][n % 2]);
            let token = |g: &mut Game, sub: &str| g.state.create_token_with_subtypes("", who, 1, 1, vec![Color::Black],
                vec![CardType::Creature], vec![], vec![sub.into()], &reg)[0];
            let id = match kind {
                Kind::Card(card) => g.put(card, who),
                Kind::Back => { let id = g.put("Kruin Outlaw", who); g.state.get_object_mut(id).unwrap().is_transformed = true; id }
                Kind::TokenCopy => g.state.create_token_copy(bears, who, &reg),
                Kind::Twin => enters_as_copy_of(&mut g.state, &reg, "Evil Twin", who, Some(outlaw)),
                Kind::Zombie => token(&mut g, "Zombie"),
                Kind::Spirit => token(&mut g, "Spirit"),
            };
            there.push((id, name, n));
        }
        // What was copied is gone before the spell is cast.
        for gone in [bears, outlaw] { g.state.move_object(gone, Zone::Hand, &reg); }
        let sever = g.hand("Sever the Bloodline", P0);
        g.put("Forest", P1);
        g.start();
        for &(id, name, _) in &there { assert_eq!(g.state.name_of(id, &g.reg), name); }
        let (target, named, _) = there[0];
        g.cast(P0, sever, &[obj(target)]);
        g.resolve_top();
        for (id, name, _) in there {
            let on = g.state.get_object(id).is_some_and(|o| o.zone == Zone::Battlefield);
            assert_eq!(on, name != named, "{name} beside {named}\n{}", g.log());
        }
        assert_eq!(g.named("Forest", P1).len(), 1);
    });
    assert_eq!(games, 16 * (16 * 17 / 2));
}

// ------------------------------ 205.4c, 305.8: basic lands and the others

/// CR 205.4c, 305.8: "Any land with the supertype "basic" is a basic land.
/// Any land that doesn't have this supertype is a nonbasic land, even if it
/// has a basic land type."
#[test]
fn a_search_for_a_basic_land_offers_the_basic_lands_and_no_other() {
    let reg = registry();
    let basics = ["Plains", "Island", "Swamp", "Mountain", "Forest"];
    let mut lands: Vec<String> = reg.all_names().into_iter()
        .filter(|name| reg.card_data(reg.get_id_by_name(name).unwrap()).unwrap().card_types.contains(&CardType::Land))
        .map(ToString::to_string).collect();
    lands.sort_unstable();
    assert_eq!(lands.len(), 17, "{lands:?}");
    let names: Vec<&str> = lands.iter().map(String::as_str).collect();
    let games = every("each two land cards of the pool in the library, above a creature card, searched by either player with \
Caravan Vigil, Traveler's Amulet or Ghost Quarter, and each card offered or none found", |e| {
        let who = e.one(&[P0, P1]);
        let by = e.one(&["Caravan Vigil", "Traveler's Amulet", "Ghost Quarter"]);
        let a = e.of(names.len());
        let b = a + e.of(names.len() - a);
        let mut g = Game::new(Step::PrecombatMain, P0);
        let there: Vec<ObjectId> = [names[a], names[b], "Grizzly Bears"].iter().map(|name| g.library(name, who, 1)[0]).collect();
        g.library("Forest", other(who), 1);
        g.state.active_player = if by == "Ghost Quarter" { other(who) } else { who };
        g.state.priority_player = Some(g.state.active_player);
        let (mut vigil, mut source, mut mine) = (None, None, None);
        match by {
            "Caravan Vigil" => vigil = Some(g.hand(by, who)),
            "Traveler's Amulet" => source = Some(g.put(by, who)),
            _ => { source = Some(g.put(by, other(who))); mine = Some(g.put("Moorland Haunt", who)); }
        }
        g.start();
        match (vigil, source, mine) {
            (Some(vigil), ..) => g.cast(who, vigil, &[]),
            (_, Some(quarter), Some(mine)) => g.activate(other(who), quarter, 1, &[obj(mine)], &[]),
            (_, Some(amulet), None) => g.activate(who, amulet, 0, &[], &[(ManaType::Colorless, 1)]),
            _ => unreachable!("one of the three"),
        }
        g.resolve_top();
        // One of each name of basic land card there is, and no other card.
        let mut want: Vec<&str> = [names[a], names[b]].into_iter().filter(|name| basics.contains(name)).collect();
        want.dedup();
        let mut found = None;
        if by == "Ghost Quarter" && matches!(g.state.awaiting_action, Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::YesNo { .. }, .. })) {
            g.answer(ResolvedChoice::YesNoDecision(true));
        }
        if want.is_empty() {
            assert!(g.state.awaiting_action.is_none(), "nothing to find is nothing to ask: {:?}", g.state.awaiting_action);
        } else {
            let (asked, kind) = g.prompt();
            let (options, answer): (Vec<ObjectId>, fn(ObjectId) -> ResolvedChoice) = match kind {
                ResolutionChoiceKind::ChooseFromLibrary { options, .. } => (options, ResolvedChoice::ChosenCard),
                ResolutionChoiceKind::ChooseTarget { options, optional: true, .. } =>
                    (options.into_iter().map(|t| match t { Target::Object(id) => id, other => panic!("a card: {other:?}") }).collect(),
                    |id| ResolvedChoice::ChosenTarget(Some(obj(id)))),
                other => panic!("a search: {other:?}"),
            };
            let mut offered: Vec<String> = options.iter().map(|&id| g.state.name_of(id, &g.reg).to_string()).collect();
            offered.sort_unstable();
            assert_eq!((asked, offered.iter().map(String::as_str).collect::<Vec<_>>()), (who, want.clone()), "{by}");
            let k = e.of(options.len() + 1);
            found = options.get(k).copied();
            g.answer(found.map_or(ResolvedChoice::ChosenTarget(None), answer));
        }
        for id in there {
            let to = if by == "Ghost Quarter" { Zone::Battlefield } else { Zone::Hand };
            assert_eq!(g.zone(id), if Some(id) == found { to } else { Zone::Library }, "{by}\n{}", g.log());
        }
    });
    // Of the 153 pairs of 17 lands with a land twice, 15 are of the five
    // basics, 60 hold one, and 78 none.
    assert_eq!(games, 2 * 3 * (78 + 60 * 2 + 5 * 2 + 10 * 3));
}

// ----------------------------- 508.4: put onto the battlefield attacking

/// CR 508.4, 508.4c: "If a creature is put onto the battlefield attacking,
/// its controller chooses which defending player, planeswalker a defending
/// player controls, or battle a defending player protects it's attacking as
/// it enters the battlefield [...]. Such creatures are "attacking" but, for
/// the purposes of trigger events and effects, they never "attacked."" "A
/// creature that's put onto the battlefield attacking [...] isn't affected by
/// requirements or restrictions that apply to the declaration of attackers."
/// The Angel and the Wolves come tapped, and attack.
#[test]
fn a_creature_put_onto_the_battlefield_attacking_attacks_what_its_controller_chooses() {
    let games = every("Geist of Saint Traft or Kessig Cagebreakers with one or two creature cards in the graveyard, of either \
player, attacking the player or a planeswalker; Liliana, Garruk, both or neither with each player; each token at each it may \
attack", |e| {
        let active = e.one(&[P0, P1]);
        let foe = other(active);
        let source = e.one(&["Geist of Saint Traft", "Kessig Cagebreakers"]);
        let tokens = if source == "Geist of Saint Traft" { 1 } else { 1 + e.of(2) };
        let mut g = Game::new(Step::PrecombatMain, active);
        let it = g.put(source, active);
        for _ in 0..tokens { g.graveyard("Grizzly Bears", active); }
        g.graveyard("Grizzly Bears", foe);
        let mut walkers = [vec![], vec![]];
        for p in [P0, P1] {
            for name in ["Liliana of the Veil", "Garruk Relentless"] {
                if e.yes() {
                    let walker = g.put(name, p);
                    g.state.get_object_mut(walker).unwrap().counters.insert(CounterType::Loyalty, 40);
                    walkers[usize::from(p.0)].push(walker);
                }
            }
        }
        g.start();
        let theirs = walkers[usize::from(foe.0)].clone();
        let mut may = vec![Target::Player(foe)];
        may.extend(theirs.iter().map(|&w| obj(w)));
        let at = e.one(&may);
        match at { Target::Object(walker) => g.attack(&[], &[(it, walker)]), _ => g.attack(&[it], &[]) }
        assert_eq!(g.state.stack.len(), 1);
        let before = g.state.objects_in_id_order().iter().map(|o| o.id).max().unwrap();
        g.resolve_top();
        let mut attacked = vec![];
        for _ in 0..tokens {
            if may.len() == 1 {
                assert!(g.state.awaiting_action.is_none(), "one thing to attack is no choice");
                attacked.push(may[0].clone());
                continue;
            }
            let (asked, mut options) = g.offered();
            let mut want = may.clone();
            options.sort_by_key(|t| format!("{t:?}"));
            want.sort_by_key(|t| format!("{t:?}"));
            assert_eq!((asked, options), (active, want), "what a defending player is or controls");
            let to = e.one(&may);
            g.choose(to.clone());
            attacked.push(to);
        }
        // They attack, tapped and come this turn, and nothing triggered on it.
        let made: Vec<ObjectId> = g.state.objects_in_id_order().iter().map(|o| o.id).filter(|&id| id > before).collect();
        assert_eq!(made.len(), tokens, "{}", g.log());
        assert!(g.state.stack.is_empty() && g.state.awaiting_action.is_none());
        for (&token, to) in made.iter().zip(&attacked) {
            let shown = g.shown(token).unwrap();
            let want = match to { Target::Object(walker) => AttackTarget::Planeswalker(*walker), _ => AttackTarget::Player(foe) };
            assert_eq!((shown.tapped, shown.attacking), (true, Some(want)));
        }
        g.advance_to(Step::EndCombat);
        // What each was dealt, by who attacked it.
        let (own, each) = if tokens == 1 && source == "Geist of Saint Traft" { (2, 4) } else { (3, 2) };
        let dealt = |t: &Target| i32::from(*t == at) * own + each * i32::try_from(attacked.iter().filter(|a| *a == t).count()).unwrap();
        assert_eq!((g.life(foe), g.life(active)), (20 - dealt(&may[0]), 20), "{}", g.log());
        for p in [P0, P1] {
            for &walker in &walkers[usize::from(p.0)] {
                let left = 40 - if p == foe { dealt(&obj(walker)) } else { 0 };
                assert_eq!(i32::try_from(counters_of(&g.state, walker, CounterType::Loyalty)).unwrap(), left, "{}", g.log());
            }
        }
    });
    // With m things to attack (one, two twice, three) the attacker has m and
    // each token m; the active player's own planeswalkers are four boards.
    let boards = |t: u32| [1usize, 2, 2, 3].iter().map(|m| m.pow(t + 1)).sum::<usize>();
    assert_eq!(games, 2 * 4 * (boards(1) + boards(1) + boards(2)));
}

// ------------------------ 400.7g: what gives a card flashback on the stack

impl Game {
    /// Answer whatever is asked, with the first thing offered that is not
    /// nothing, until somebody has priority.
    fn answer_all(&mut self) {
        while self.state.awaiting_action.is_some() {
            let first = |max: usize| max.min(1);
            let choice = match self.prompt().1 {
                ResolutionChoiceKind::ChooseTarget { options, .. } => ResolvedChoice::ChosenTarget(Some(options[0].clone())),
                ResolutionChoiceKind::ChooseTargetSet { options, min, max, .. } =>
                    ResolvedChoice::ChosenTargetSet(options[..min.max(first(max))].to_vec()),
                ResolutionChoiceKind::ChooseObjectSet { options, min, max, .. } =>
                    ResolvedChoice::ChosenObjectSet(options[..min.max(first(max))].to_vec()),
                ResolutionChoiceKind::ChooseExileFromGraveyard { options, min, max, .. } =>
                    ResolvedChoice::ChosenExileSet(options[..min.max(first(max))].to_vec()),
                ResolutionChoiceKind::ChooseXFunding { options, .. } => {
                    let (&mana, _) = options.pool.iter().find(|(_, n)| **n > 0).expect("mana for an X of one");
                    ResolvedChoice::XFunding(FundingResponse { pool: [(mana, 1)].into(), x: Some(1), ..Default::default() })
                }
                _ => {
                    let legal = self.legal();
                    legal.actions.iter().find_map(|a| match a { Action::ResolveChoice { choice } => Some(choice.clone()), _ => None })
                        .unwrap_or_else(|| panic!("no answer offered: {:?}", self.state.awaiting_action))
                }
            };
            self.answer(choice);
        }
    }
}

/// CR 400.7g: "If an effect grants a nonland card an ability that allows it
/// to be cast, that ability will continue to apply to the new object that
/// card became after it moved to the stack as a result of being cast this
/// way." The flashback Snapcaster Mage or Past in Flames gives a card is
/// the spell's while it is on the stack, so the spell is exiled as it leaves
/// it (702.34a), done or countered. The card in exile is another object
/// again (400.7) and has the flashback it prints alone, which is what Runic
/// Repetition may return.
#[test]
fn a_card_cast_by_flashback_it_was_given_is_exiled_as_it_leaves_the_stack() {
    let reg = registry();
    let card = |name: &str| reg.card_data(reg.get_id_by_name(name).unwrap()).unwrap();
    let mut spells: Vec<String> = reg.all_names().into_iter()
        .filter(|name| card(name).card_types.iter().any(|t| matches!(t, CardType::Instant | CardType::Sorcery)))
        .map(ToString::to_string).collect();
    spells.sort_unstable();
    let names: Vec<&str> = spells.iter().map(String::as_str).collect();
    let games = every("each instant and sorcery card of the pool given flashback by Snapcaster Mage or by Past in Flames, cast \
by it for its mana cost by either player in their own turn, a sorcery in their main phase and an instant in answer to a spell \
as attackers are declared, and countered or let resolve", |e| {
        let who = e.one(&[P0, P1]);
        let name = e.one(&names);
        let giver = e.one(&["Snapcaster Mage", "Past in Flames"]);
        let countered = e.yes();
        let instant = card(name).card_types.contains(&CardType::Instant);
        let mut g = Game::new(Step::PrecombatMain, who);
        for p in [P0, P1] {
            for on_board in ["Stromkirk Patrol", "Grizzly Bears", "Sol Ring", "Nevermore", "Forest"] { g.put(on_board, p); }
            for buried in ["Grizzly Bears", "Walking Corpse", "Walking Corpse", "Forest"] { g.graveyard(buried, p); }
            for held in ["Grizzly Bears", "Counterspell", "Lightning Bolt"] { g.hand(held, p); }
            g.library("Forest", p, 4);
            g.library("Grizzly Bears", p, 4);
        }
        let attacker = g.named("Grizzly Bears", who)[0];
        // Two, as Runic Repetition is one of the cards cast.
        let exiled = ["Think Twice", "Geistflame"].map(|name| {
            let id = g.graveyard(name, who);
            g.state.move_object(id, Zone::Exile, &g.reg);
            id
        });
        let spell = g.graveyard(name, who);
        let (giver_card, runic) = (g.hand(giver, who), g.hand("Runic Repetition", who));
        let answer = |g: &Game, held: &str, p: PlayerId| g.state.objects_in_id_order().iter()
            .find(|o| o.zone == Zone::Hand && o.owner == p && o.name == held).expect(held).id;
        let (counter, bolt) = (answer(&g, "Counterspell", other(who)), answer(&g, "Lightning Bolt", other(who)));
        g.start();
        g.cast(who, giver_card, &[]);
        g.resolve_top();
        if giver == "Snapcaster Mage" {
            // Its trigger's one target is the card.
            g.answer_all();
            g.resolve_top();
        }
        assert!(g.state.stack.is_empty() && g.state.awaiting_action.is_none(), "{}", g.log());
        if instant {
            g.attack(&[attacker], &[]);
            g.cast(other(who), bolt, &[Target::Player(who)]);
        }
        g.give_priority(who);
        let under = g.state.stack.len();
        for mana in [ManaType::White, ManaType::Blue, ManaType::Black, ManaType::Red, ManaType::Green, ManaType::Colorless] {
            add_mana(&mut g.state, who, &[(mana, 6)]);
        }
        // By the flashback it was given, not the one it may print (Blasphemous
        // Act's, for its mana cost, is offered for less with the creatures here).
        let (cost, printed) = (card(name).cost, card(name).flashback_cost);
        let cast = g.legal().actions.iter().find(|a| matches!(a, Action::CastSpell { object_id, alternative_cost: Some(by), .. }
            if *object_id == spell && (Some(by) == cost.as_ref() || Some(by) != printed.as_ref()))).cloned();
        let cast = cast.unwrap_or_else(|| panic!("{name} is not offered\n{}", g.log()));
        g.act(who, &cast);
        g.answer_all();
        assert_eq!((g.zone(spell), g.state.stack.len()), (Zone::Stack, under + 1), "{name}\n{}", g.log());
        if countered { g.cast(other(who), counter, &[obj(spell)]); }
        while g.zone(spell) == Zone::Stack {
            g.resolve_top();
            g.answer_all();
        }
        assert_eq!(g.zone(spell), Zone::Exile, "{name}, countered: {countered}\n{}", g.log());
        if countered { assert_eq!(g.zone(counter), Zone::Graveyard); }

        g.advance_to(if instant { Step::PostcombatMain } else { Step::PrecombatMain });
        while !g.state.stack.is_empty() { g.resolve_top(); g.answer_all(); }
        g.give_priority(who);
        add_mana(&mut g.state, who, &[(ManaType::Blue, 3)]);
        let may_return = |id: ObjectId| g.legal().actions.iter().any(|a| matches!(a,
            Action::CastSpell { object_id, targets, .. } if *object_id == runic && targets[..] == [obj(id)]));
        assert!(exiled.iter().any(|&id| may_return(id)));
        assert_eq!(may_return(spell), card(name).flashback_cost.is_some(), "{name} in exile has the flashback it prints and no other");
    });
    assert_eq!(games, 2 * names.len() * 2 * 2);
}

/// CR 508.4, 508.5, 603.3a: Kessig Cagebreakers' ability makes its Wolves
/// whatever has become of the Cagebreakers, one for each creature card in
/// the graveyard of the player who attacked with it as it resolves (the
/// Cagebreakers' own, if it died), under that player, and each attacks the
/// player or the planeswalker of theirs that player chooses.
#[test]
fn wolves_enter_attacking_whatever_becomes_of_the_cagebreakers() {
    let games = every("Kessig Cagebreakers of either player attacking the player or a planeswalker of theirs with none to two \
creature cards in its controller's graveyard; as its ability waits nothing done, or it destroyed, exiled, returned to a hand, \
taken by the defending player or kept by its own, or exiled and returned, by either player; each Wolf at each it may attack", |e| {
        let active = e.one(&[P0, P1]);
        let foe = other(active);
        let walker = e.yes();
        let way = e.one(&[Way::Nothing, Way::Destroyed, Way::Exiled, Way::Returned, Way::Taken, Way::GoneAndBack]);
        let by = if way == Way::Nothing { active } else { e.one(&[active, foe]) };
        let cards = e.of(3);
        let mut g = Game::new(Step::PrecombatMain, active);
        let it = g.put("Kessig Cagebreakers", active);
        // Large enough for Smite the Monstrous, and a Vampire for Olivia
        // Voldaren, as her first ability would make it both.
        g.state.add_counters(it, CounterType::PlusOnePlusOne, 1);
        g.state.get_object_mut(it).unwrap().subtypes.push("Vampire".into());
        let liliana = g.put("Liliana of the Veil", foe);
        g.state.get_object_mut(liliana).unwrap().counters.insert(CounterType::Loyalty, 40);
        let tools = tools(&mut g, by);
        for _ in 0..cards { g.graveyard("Grizzly Bears", active); }
        g.graveyard("Grizzly Bears", foe);
        g.start();
        if walker { g.attack(&[], &[(it, liliana)]) } else { g.attack(&[it], &[]) }
        g.does(by, way, it, &tools);
        let before = g.state.objects_in_id_order().iter().map(|o| o.id).max().unwrap();
        g.resolve_top();
        let wolves = cards + usize::from(way == Way::Destroyed);
        let mut dealt = [0_i32, 0];
        for _ in 0..wolves {
            let (asked, options) = g.offered();
            assert_eq!((asked, options.len()), (active, 2), "{way:?} by p{}: {options:?}", by.0);
            let at = e.of(2);
            g.choose([Target::Player(foe), obj(liliana)][at].clone());
            dealt[at] += 2;
        }
        assert!(g.state.stack.is_empty() && g.state.awaiting_action.is_none(), "{}", g.log());
        let made: Vec<ObjectId> = g.state.objects_in_id_order().iter().map(|o| o.id).filter(|&id| id > before).collect();
        assert_eq!(made, g.named("Wolf Token", active), "{way:?} by p{}\n{}", by.0, g.log());
        assert_eq!(made.len(), wolves, "{way:?} by p{}\n{}", by.0, g.log());
        g.advance_to(Step::EndCombat);
        if way == Way::Nothing || way == Way::Taken && by == active { dealt[usize::from(walker)] += 4; }
        assert_eq!((g.life(foe), counters_of(&g.state, liliana, CounterType::Loyalty)), (20 - dealt[0], 40 - dealt[1].unsigned_abs()),
            "{way:?} by p{}\n{}", by.0, g.log());
    });
    // One, two or four ways to send none, one or two; twice as many for the
    // Cagebreakers' own card.
    assert_eq!(games, 2 * 2 * (9 * (1 + 2 + 4) + 2 * (2 + 4 + 8)));
}

// --------------------------------- 514.1, 514.2: the cleanup step's two parts

/// CR 514.1, 514.2: "First, if the active player's hand contains more cards
/// than their maximum hand size (normally seven), they discard enough cards
/// to reduce their hand size to that number." "Second, the following actions
/// happen simultaneously: all damage marked on permanents [...] is removed
/// and all "until end of turn" and "this turn" effects end." State-based
/// actions are not looked at between them (514.3a). Sturmgeist, as large as
/// its controller's hand, lives through both with any damage it had lived
/// with until then, though it is smaller by each card discarded and
/// smaller again as Giant Growth ends.
#[test]
fn no_creature_dies_of_what_the_cleanup_step_takes_from_it() {
    let games = every("Sturmgeist of either player in their turn, their hand of one to twelve cards, under none to two Giant \
Growths, with each amount of damage less than its toughness", |e| {
        let active = e.one(&[P0, P1]);
        let (held, growths) = (e.number(1..=12), e.of(3));
        let damage = e.of(held as usize + 3 * growths);
        let mut g = Game::new(Step::PostcombatMain, active);
        for p in [P0, P1] { g.library("Forest", p, 2); }
        let it = g.put("Sturmgeist", active);
        for _ in 0..held { g.hand("Grizzly Bears", active); }
        let spells: Vec<ObjectId> = (0..growths).map(|_| g.hand("Giant Growth", active)).collect();
        g.start();
        for spell in spells { g.cast(active, spell, &[obj(it)]); g.resolve_top(); }
        g.state.get_object_mut(it).unwrap().damage_marked = u32::try_from(damage).unwrap();
        let size = |g: &Game| (g.state.effective_power(it, &g.reg), g.state.effective_toughness(it, &g.reg));
        let grown = held + 3 * i32::try_from(growths).unwrap();
        assert_eq!(size(&g), (Some(grown), Some(grown)));
        let (state, reg) = (&mut g.state, &g.reg);
        engine::resume_game_loop(state, reg, |s, _, legal| match &legal.set_prompt {
            _ if s.active_player != active => Action::AbandonGame,
            Some(set) => set.answer(set.options[..set.min].to_vec()),
            None => Action::PassPriority,
        });
        assert_eq!((g.zone(it), g.obj(it).damage_marked), (Zone::Battlefield, 0), "{damage} damage on {held} and {growths}\n{}", g.log());
        assert_eq!(size(&g), (Some(held.min(7)), Some(held.min(7))));
        assert_eq!(g.state.objects_in_zone(Zone::Graveyard, active).len(), growths + usize::try_from((held - 7).max(0)).unwrap());
    });
    // For each number of Growths, 1 to 12 cards with 3 more for each Growth.
    assert_eq!(games, 2 * (0..3).map(|k| 78 + 12 * 3 * k).sum::<usize>());
}

// ------------- 405.5, 405.6c, 500.2: a mana ability between two passes

/// CR 405.5, 500.2: "When all players pass in succession, the top
/// (last-added) spell or ability on the stack resolves. If the stack is empty
/// when all players pass, the current step or phase ends", which is "if all
/// players pass without taking any actions in between passing" (117.4). To
/// activate an ability is an action (117.3c), a mana ability with the rest:
/// "Mana abilities resolve immediately", and "If a player had priority before
/// a mana ability was activated, that player gets priority after it resolves"
/// (405.6c). So a player who taps for mana once the other has passed, and
/// then passes, has not passed in succession with them: the other has
/// priority again, with the mana there to be seen, and the stack or the step
/// goes on once they have passed too.
#[test]
fn a_mana_ability_between_two_passes_gives_the_other_player_priority_again() {
    let reg = registry();
    let sources: Vec<(String, usize)> = pool(&reg).into_iter().flat_map(|name| {
        let mut g = Game::new(Step::PrecombatMain, P0);
        let it = g.put(&name, P0);
        add_mana(&mut g.state, P0, &[(ManaType::Colorless, 1)]);
        engine::available_mana_abilities(&g.state, it, &g.reg).into_iter().map(|a| (name.clone(), a.ability_index)).collect::<Vec<_>>()
    }).collect();
    assert!(["Plains", "Island", "Swamp", "Mountain", "Forest"].iter().all(|land| sources.iter().any(|(name, _)| name == land)), "{sources:?}");
    let games = every("each mana ability of each permanent of the pool, activated by either player in either player's main phase, \
with nothing on the stack, a spell of theirs or one of the other player's, who has passed where they had priority first", |e| {
        let active = e.one(&[P0, P1]);
        let who = e.one(&[P0, P1]);
        // Whose spell is on the stack, if one is.
        let caster = e.one(&[None, Some(who), Some(other(who))]);
        let (name, index) = e.one(&sources);
        let foe = other(who);
        let mut g = Game::new(Step::PrecombatMain, active);
        let source = g.put(&name, who);
        // Something else to do, as the engine passes for a player who could
        // only tap for mana.
        let bears = g.put("Grizzly Bears", who);
        g.put_on("Blazing Torch", who, bears);
        for p in [P0, P1] { g.library("Forest", p, 2); }
        g.start();
        if let Some(caster) = caster {
            let bolt = g.hand("Lightning Bolt", caster);
            g.cast(caster, bolt, &[Target::Player(other(caster))]);
        }
        // Whoever cast the spell has priority first, or the active player: if
        // it is the other player, they pass.
        assert_eq!(g.holder(), caster.unwrap_or(active));
        g.give_priority(who);
        add_mana(&mut g.state, who, &[(ManaType::Colorless, 1)]);
        let before = g.state.get_player(who).mana_pool.clone();
        g.act(who, &Action::ActivateManaAbility { object_id: source, ability_index: index });

        // The mana is there at once, nothing is on the stack for it, and the
        // player has priority still.
        assert_ne!(g.state.get_player(who).mana_pool, before, "{name}/{index}\n{}", g.log());
        assert_eq!((g.state.stack.len(), g.holder(), g.state.step), (usize::from(caster.is_some()), who, Step::PrecombatMain), "{name}/{index}");
        g.pass();
        assert_eq!((g.state.stack.len(), g.state.step), (usize::from(caster.is_some()), Step::PrecombatMain),
            "{name}/{index}: the other player has not passed since\n{}", g.log());
        assert_eq!((g.holder(), g.life(P0), g.life(P1)), (foe, 20, 20), "{name}/{index}\n{}", g.log());
        g.pass();
        if let Some(caster) = caster {
            assert_eq!((g.state.stack.len(), g.life(other(caster)), g.state.step), (0, 17, Step::PrecombatMain), "{name}/{index}\n{}", g.log());
        } else {
            assert_ne!(g.state.step, Step::PrecombatMain, "{name}/{index}\n{}", g.log());
        }
    });
    assert_eq!(games, 2 * 2 * 3 * sources.len());
}
