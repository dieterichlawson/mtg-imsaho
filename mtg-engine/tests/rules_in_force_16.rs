//! Ranges of the rules of the stack, the turn, combat, casting, activating,
//! triggering and resolving (405 to 608 of the Comprehensive Rules in force,
//! effective November 6, 2026) that only the prover had ranged over, one
//! engine function at a time with its neighbours stood in for. Here every
//! function is the shipped one: every combination of what each test says it
//! ranges over, played through the engine's own game loop, every action one
//! the engine offers, and what must come of it worked out from the rule.
//! Combat is here, what is put on the stack in `rules_in_force_16_2.rs`, and
//! what triggers, lasts and resolves in `rules_in_force_16_3.rs`.
mod common;
#[path = "common/every.rs"]
mod every;
#[path = "common/table.rs"]
mod table;

use common::*;
use every::every;
use mtg_engine::actions::{Action, ResolvedChoice};
use mtg_engine::state::{AwaitingAction, ResolutionChoiceKind, StackEntry};
use mtg_engine::types::*;
use mtg_engine::view::{AttackTarget, GameView};
use std::collections::{BTreeMap, BTreeSet};
use table::*;

/// What the player with priority may cast `spell` at, one target, with all
/// the mana there is.
fn aims(t: &Table, spell: ObjectId) -> BTreeSet<ObjectId> {
    let mut look = t.clone();
    look.rich();
    look.legal().actions.iter().filter_map(|a| match a {
        Action::CastSpell { object_id, targets, .. } if *object_id == spell => match targets[..] {
            [mtg_engine::actions::Target::Object(id)] => Some(id),
            _ => panic!("one creature: {targets:?}"),
        },
        _ => None,
    }).collect()
}

fn attack_at(t: &mut Table, attacks: &[(ObjectId, Option<ObjectId>)]) {
    let active = t.state.active_player;
    t.act(active, &Action::DeclareAttackers {
        attackers: attacks.iter().filter(|a| a.1.is_none()).map(|&(a, _)| (a, other(active))).collect(),
        planeswalker_attacks: attacks.iter().filter_map(|&(a, w)| Some((a, w?))).collect(),
    });
}

// ---------------------------------------------------------------------------
// The five steps of a combat, and which creatures are in it: 506.1, 506.4c,
// 508.1k, 508.8, 509.1g, 510.3, 511.1, 511.3
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
enum Strike { Regular, First, Double }

impl Strike {
    /// Whether damage is dealt so in the first of two combat damage steps,
    /// and in the last or only one (CR 510.4).
    fn deals(self, first_of_two: bool) -> bool {
        if first_of_two { self != Strike::Regular } else { self != Strike::First }
    }
}

/// The combat as the rules have it.
#[derive(Clone, Debug)]
struct Fighting {
    strike: Strike,
    /// Whether the attacker is an attacking creature, and what it attacks.
    attacks: Option<AttackTarget>,
    blocked: bool,
    /// The creatures that are blocking it, or were as it left.
    blocking: Vec<ObjectId>,
    lives: [i32; 2],
    /// None once the planeswalker is gone.
    loyalty: Option<u32>,
    marked: BTreeMap<ObjectId, u32>,
    gone: BTreeSet<ObjectId>,
}

/// What is taken out of the combat.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Out { Nothing, Attacker, Walker, Blocker(usize) }

/// CR 506.1: "The combat phase has five steps, which proceed in order [...].
/// The declare blockers and combat damage steps are skipped if no creatures
/// are declared as attackers [...]. There are two combat damage steps if any
/// attacking or blocking creature has first strike [...] or double strike".
/// 508.8 skips them for that and for nothing else: not because the attacker
/// is gone. 508.1k: "It remains an attacking creature until it's removed
/// from combat or the combat phase ends, whichever comes first." 509.1g says
/// it of a blocking creature. 506.4c: "removing that planeswalker [...] from
/// combat doesn't remove that creature from combat. [...] It may be blocked.
/// If it is unblocked, it will deal no combat damage." 511.3: "As soon as
/// the end of combat step ends, all creatures, battles, and planeswalkers
/// are removed from combat."
///
/// What an attacking creature is, the cards say: Rebuke may be cast at each
/// and at nothing else, and the Instigator Gang of its controller gives it
/// one power, the other player's nothing. Both are asked of the game each
/// time a player has priority from the main phase before the combat to the
/// one after it.
#[test]
fn every_combat_has_its_steps_and_its_creatures_until_they_leave_it_or_it_ends() {
    every("either player's combat: no attacker, or one without first strike, with it or with double strike, at the player or at a planeswalker of three or nine loyalty; not blocked, blocked by a creature with first strike, by one without, or by both; and in the declare attackers step, the declare blockers step or the first of two combat damage steps nothing done, or the attacker exiled, a blocker exiled, or the planeswalker dealt three damage",
        |e| {
            let a = e.one(&[P0, P1]);
            let d = other(a);
            let strike = e.one(&[None, Some(Strike::Regular), Some(Strike::First), Some(Strike::Double)]);

            let mut t = Table::new(Step::PrecombatMain, a);
            // Three power and three toughness each.
            let attacker = t.put(if strike == Some(Strike::Double) { "Kruin Outlaw" } else { "Kalonian Tusker" }, a);
            match strike {
                Some(Strike::First) => { t.put_on("Sharpened Pitchfork", a, attacker); }
                // Terror of Kruin Pass, whose Werewolves have menace.
                Some(Strike::Double) => { t.with(attacker, |o| o.is_transformed = true); }
                _ => {}
            }
            let crabs = [t.put("Fortress Crab", d), t.put("Fortress Crab", d)];
            t.put_on("Sharpened Pitchfork", d, crabs[0]);
            let gangs = [t.put("Instigator Gang", a), t.put("Instigator Gang", d)];
            let liliana = t.put("Liliana of the Veil", d);
            let mut m = Fighting { strike: strike.unwrap_or(Strike::Regular), attacks: None, blocked: false, blocking: vec![], lives: [20, 20],
                loyalty: Some(3), marked: [crabs[0], crabs[1], attacker].map(|c| (c, 0)).into(), gone: BTreeSet::new() };
            let at_walker = match strike {
                Some(_) => match e.of(3) { 0 => false, 1 => true, _ => { m.loyalty = Some(9); true } },
                None => false,
            };
            set_loyalty(&mut t.state, liliana, m.loyalty.unwrap());
            let rebukes = [t.hand("Rebuke", P0), t.hand("Rebuke", P1)];
            t.start();

            // Everything the players can see of the combat is what the rules
            // have, and nothing is on the stack.
            let check = |t: &Table, m: &Fighting, step: Step, who: PlayerId| {
                assert_eq!((t.state.step, t.holder(), t.state.stack.len()), (step, who, 0), "{m:?}\n{}", t.log());
                let attacking: BTreeSet<ObjectId> = m.attacks.iter().map(|_| attacker).collect();
                assert_eq!(aims(t, rebukes[at(who)]), attacking, "attacking creatures in {step:?}, {m:?}\n{}", t.log());
                for viewer in [P0, P1] {
                    let v = GameView::for_player(&t.state, viewer, reg());
                    let mut there = BTreeSet::new();
                    for v in &v.battlefield {
                        let id = v.object_id;
                        there.insert(id);
                        let is = id == attacker && m.attacks.is_some();
                        assert_eq!(v.attacking, m.attacks.clone().filter(|_| is), "{} in {step:?}, {m:?}", v.name);
                        assert_eq!(v.blocked, is && m.blocked, "{} in {step:?}, {m:?}", v.name);
                        let blocks = m.blocking.contains(&id);
                        assert_eq!(v.is_blocking, blocks, "{} in {step:?}, {m:?}", v.name);
                        let what: &[ObjectId] = if blocks && m.attacks.is_some() { &[attacker] } else { &[] };
                        assert_eq!(v.blocking, what, "{} in {step:?}, {m:?}", v.name);
                    }
                    for id in crabs.into_iter().chain(gangs).chain([attacker, liliana]) {
                        let gone = m.gone.contains(&id) || (id == liliana && m.loyalty.is_none());
                        assert_eq!(there.contains(&id), !gone, "{} in {step:?}, {m:?}\n{}", t.state.obj_name(id), t.log());
                    }
                }
                for (id, size) in [(attacker, (3 + i32::from(m.attacks.is_some()), 3)), (crabs[0], (1, 6)), (crabs[1], (1, 6))] {
                    if t.there(id) {
                        assert_eq!((t.pt(id), t.state.get_object(id).unwrap().damage_marked), (size, m.marked[&id]), "in {step:?}, {m:?}");
                    }
                }
                assert_eq!(t.pt(gangs[0]), (2, 3));
                assert_eq!(t.lives(), m.lives, "in {step:?}, {m:?}\n{}", t.log());
                assert_eq!(m.loyalty.unwrap_or(0), t.counters(liliana, CounterType::Loyalty), "in {step:?}, {m:?}");
            };
            // One round of priority, in which something may be taken out.
            let mut done = false;
            let mut round = |e: &mut every::Every, t: &mut Table, m: &mut Fighting, step: Step, outs: &[Out]| {
                check(t, m, step, a);
                let out = if done || outs.is_empty() { Out::Nothing } else { e.one(&[&[Out::Nothing], outs].concat()) };
                match out {
                    Out::Nothing => {}
                    Out::Attacker => {
                        t.play_through(d, "Swords to Plowshares", &[obj(attacker)]);
                        m.lives[at(a)] += 4;
                        (m.attacks, m.blocked) = (None, false);
                        m.gone.insert(attacker);
                    }
                    Out::Walker => {
                        t.play_through(a, "Brimstone Volley", &[obj(liliana)]);
                        m.loyalty = m.loyalty.and_then(|n| n.checked_sub(3)).filter(|&n| n > 0);
                    }
                    Out::Blocker(i) => {
                        t.play_through(a, "Swords to Plowshares", &[obj(crabs[i])]);
                        m.lives[at(d)] += 1;
                        m.blocking.retain(|&c| c != crabs[i]);
                        m.gone.insert(crabs[i]);
                    }
                }
                if out != Out::Nothing {
                    done = true;
                    if m.loyalty.is_none() && m.attacks.is_some() && at_walker { m.attacks = Some(AttackTarget::Nothing); }
                    check(t, m, step, a);
                }
                t.pass();
                check(t, m, step, d);
                t.pass();
            };
            // What may be taken out of the combat as it is.
            let outs = |m: &Fighting| {
                let mut outs = vec![];
                if m.attacks.is_some() { outs.push(Out::Attacker); }
                if at_walker && m.attacks.is_some() && m.loyalty.is_some() { outs.push(Out::Walker); }
                outs.extend((0..2).filter(|&i| m.blocking.contains(&crabs[i])).map(Out::Blocker));
                outs
            };
            // Combat damage is dealt by who is still in the combat (CR
            // 510.1).
            let deal = |t: &mut Table, m: &mut Fighting, first_of_two: bool| {
                let blockers: Vec<ObjectId> = m.blocking.iter().copied().filter(|_| m.attacks.is_some()).collect();
                if let Some(target) = m.attacks.clone().filter(|_| m.strike.deals(first_of_two)) {
                    match (m.blocked, blockers[..].len()) {
                        (false, _) => match target {
                            AttackTarget::Player(p) => m.lives[at(p)] -= 4,
                            AttackTarget::Planeswalker(_) => m.loyalty = m.loyalty.and_then(|n| n.checked_sub(4)).filter(|&n| n > 0),
                            AttackTarget::Nothing => {}
                        },
                        (true, 0) => {}
                        (true, 1) => *m.marked.get_mut(&blockers[0]).unwrap() += 4,
                        (true, _) => {
                            // Two to each, as its controller says.
                            let (who, ResolutionChoiceKind::AssignCombatDamage { min, options, .. }) = t.prompt() else { panic!("{:?}", t.prompt()) };
                            assert_eq!((who, t.state.step), (a, Step::CombatDamage));
                            t.answer(ResolvedChoice::ChosenIndex(2 - min as usize, options[2 - min as usize].clone()));
                            for b in &blockers { *m.marked.get_mut(b).unwrap() += 2; }
                        }
                    }
                }
                for &c in &blockers {
                    let strike = if c == crabs[0] { Strike::First } else { Strike::Regular };
                    if strike.deals(first_of_two) { *m.marked.get_mut(&attacker).unwrap() += 1; }
                }
                // Six toughness each.
                for &c in blockers.iter().filter(|&&c| m.marked[&c] >= 6) { m.gone.insert(c); m.blocking.retain(|&b| b != c); }
                if m.loyalty.is_none() && m.attacks.is_some() && at_walker { m.attacks = Some(AttackTarget::Nothing); }
            };

            for step in [Step::PrecombatMain, Step::BeginCombat] { round(e, &mut t, &mut m, step, &[]); }
            assert!(matches!(t.state.awaiting_action, Some(AwaitingAction::DeclareAttackers)), "{:?}", t.state.awaiting_action);
            if strike.is_none() { attack_at(&mut t, &[]); } else {
                attack_at(&mut t, &[(attacker, at_walker.then_some(liliana))]);
                m.attacks = Some(if at_walker { AttackTarget::Planeswalker(liliana) } else { AttackTarget::Player(d) });
            }
            let now = outs(&m);
            round(e, &mut t, &mut m, Step::DeclareAttackers, &now);
            if strike.is_some() {
                // Nothing is asked of who has nothing to block; the step is
                // there all the same.
                let asked = matches!(t.state.awaiting_action, Some(AwaitingAction::DeclareBlockers { defending_player }) if defending_player == d);
                assert_eq!(asked, m.attacks.is_some(), "{:?}", t.state.awaiting_action);
                if asked {
                    let both = vec![crabs[0], crabs[1]];
                    // Menace: "can't be blocked except by two or more creatures."
                    m.blocking = if strike == Some(Strike::Double) { e.one(&[vec![], both]) } else { e.some(&both) };
                    m.blocked = !m.blocking.is_empty();
                    t.block(&m.blocking.iter().map(|&c| (c, attacker)).collect::<Vec<_>>());
                }
                let now = outs(&m);
                round(e, &mut t, &mut m, Step::DeclareBlockers, &now);
                let two = (m.attacks.is_some() && m.strike != Strike::Regular) || m.blocking.contains(&crabs[0]);
                if two {
                    deal(&mut t, &mut m, true);
                    let now = outs(&m);
                    round(e, &mut t, &mut m, Step::CombatDamage, &now);
                }
                deal(&mut t, &mut m, false);
                round(e, &mut t, &mut m, Step::CombatDamage, &[]);
            }
            round(e, &mut t, &mut m, Step::EndCombat, &[]);
            // "The combat phase is over and the postcombat main phase begins".
            (m.attacks, m.blocked, m.blocking) = (None, false, vec![]);
            round(e, &mut t, &mut m, Step::PostcombatMain, &[]);
            assert_eq!(t.state.step, Step::EndStep);
        });
}

// ---------------------------------------------------------------------------
// What triggers as creatures attack and block: 508.2, 508.2b, 509.1i, 509.2,
// 509.2a, 509.3a, 509.3b
// ---------------------------------------------------------------------------

/// The triggered abilities on the stack, from the bottom: of what, whose, and
/// what creature the event names besides, for an ability that says which.
fn waiting(t: &Table) -> Vec<(ObjectId, PlayerId, Option<ObjectId>)> {
    t.state.stack.iter().map(|s| {
        let StackEntry::Trigger(x) = s else { panic!("{s:?} is no triggered ability") };
        (x.source.id, x.source.controller, x.event.names())
    }).collect()
}

/// Answer what is asked before a player has priority, which is of `who` and
/// is about the abilities that have triggered: their order, or a target.
fn put_on_the_stack(t: &mut Table, who: PlayerId) {
    while let Some(ask) = t.state.awaiting_action.clone() {
        let AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTriggerOrder { .. } | ResolutionChoiceKind::ChooseTarget { .. }, .. } = &ask
            else { panic!("{ask:?}\n{}", t.log()) };
        assert_eq!(*player, who, "{ask:?}");
        t.answer_somehow();
    }
}

/// CR 508.2: "Second, the active player gets priority." 508.2b: "Any
/// abilities that triggered on attackers being declared [...] are put onto
/// the stack before the active player gets priority". 603.3: "Once an
/// ability has triggered, its controller puts it on the stack [...] the next
/// time a player would receive priority." They resolve before the declare
/// attackers step can end (500.2), and so before anybody blocks.
///
/// Each player has every card of the pool that says "attacks" of itself or of
/// what it equips, and those that attack are any of the active player's.
#[test]
fn every_ability_of_the_attack_waits_on_the_stack_before_priority_and_is_done_before_blocks() {
    every("either player's attack with any of Hamlet Captain, Geist of Saint Traft, Kessig Cagebreakers, Grimgrin, Corpse-Born and a bearer of the Trepanation Blade, at the player or at a planeswalker, none to two creature cards in the attacker's graveyard, the defending player having all five as well",
        |e| {
            let a = e.one(&[P0, P1]);
            let d = other(a);
            let mut t = Table::new(Step::PrecombatMain, a);
            let mut all = [vec![], vec![]];
            for p in [P0, P1] {
                t.library("Kindercatch", p, 2);
                t.library("Forest", p, 3);
                for name in ["Hamlet Captain", "Geist of Saint Traft", "Kessig Cagebreakers", "Grimgrin, Corpse-Born", "Kalonian Tusker"] {
                    all[at(p)].push(t.put(name, p));
                }
                let bearer = all[at(p)][4];
                all[at(p)].push(t.put_on("Trepanation Blade", p, bearer));
            }
            let travelers = [t.put("Doomed Traveler", P0), t.put("Doomed Traveler", P1)];
            let liliana = t.put("Liliana of the Veil", d);
            let buried = e.of(3);
            for _ in 0..buried { t.graveyard("Grizzly Bears", a); }
            t.start();
            let mine = all[at(a)].clone();
            let attackers = e.some(&mine[..5]);
            let walker = (!attackers.is_empty() && e.yes()).then_some(liliana);
            let attacks: Vec<_> = attackers.iter().map(|&x| (x, walker)).collect();
            t.reach_attack();
            attack_at(&mut t, &attacks);

            let has = |i: usize| attackers.contains(&mine[i]);
            put_on_the_stack(&mut t, a);
            assert_eq!((t.state.step, t.holder()), (Step::DeclareAttackers, a));
            // The Blade's ability is the Blade's; the rest are the
            // attackers' own.
            let expected: BTreeSet<ObjectId> = (0..5).filter(|&i| has(i)).map(|i| mine[if i == 4 { 5 } else { i }]).collect();
            let on = waiting(&t);
            assert_eq!(on.len(), expected.len(), "one of each\n{}", t.log());
            assert_eq!(on.iter().map(|x| x.0).collect::<BTreeSet<_>>(), expected);
            assert!(on.iter().all(|x| x.1 == a));
            assert_eq!((t.tokens().len(), t.pt(travelers[at(a)])), (0, (1, 1)), "nothing has resolved");
            let theirs = t.creatures();

            // Each resolves with nobody asked about blocks before.
            while !t.state.stack.is_empty() {
                t.resolve_top();
                t.answer_all();
                assert_eq!((t.state.step, t.holder()), (Step::DeclareAttackers, a));
            }
            assert_eq!(t.pt(travelers[at(a)]), if has(0) { (2, 2) } else { (1, 1) }, "the Captain's other Humans");
            assert_eq!(t.pt(travelers[at(d)]), (1, 1));
            let tokens = usize::from(has(1)) + if has(2) { buried } else { 0 };
            assert_eq!(t.tokens().len(), tokens, "an Angel, and a Wolf for each creature card");
            assert_eq!(t.counters(mine[3], CounterType::PlusOnePlusOne), u32::from(has(3)));
            assert_eq!(t.creatures() + u32::from(has(3)), theirs + u32::try_from(tokens).unwrap(), "Grimgrin destroys one");
            // Two Kindercatches and the Forest under them.
            assert_eq!(t.pt(mine[4]), if has(4) { (6, 3) } else { (3, 3) });
            assert_eq!(t.state.get_player(d).library_order.len(), if has(4) { 2 } else { 5 });
            assert_eq!(t.lives(), [20, 20], "and no damage is dealt");
            t.pass();
            assert_eq!((t.state.step, t.holder()), (Step::DeclareAttackers, d));
            t.pass();
            if attackers.is_empty() {
                assert_eq!(t.state.step, Step::EndCombat);
            } else {
                assert!(matches!(t.state.awaiting_action, Some(AwaitingAction::DeclareBlockers { defending_player }) if defending_player == d));
            }
        });
}

/// CR 603.3a: "A triggered ability is controlled by the player who controlled
/// its source at the time it triggered": of what is attached to a creature,
/// the attachment's controller, not the creature's.
///
/// Trepanation Blade: "Whenever equipped creature attacks"; Wooden Stake:
/// "Whenever equipped creature blocks or becomes blocked by a Vampire, destroy
/// that creature"; Curiosity: "Whenever enchanted creature deals damage to an
/// opponent", who is an opponent of Curiosity's controller, "you may draw a
/// card."
#[test]
fn every_ability_of_an_attachment_is_its_controllers_whoever_has_the_creature() {
    every("a Trepanation Blade, a Wooden Stake or a Curiosity of either player's on a Crossway Vampire of theirs, or on one that the other player's \
           Olivia Voldaren has taken, which attacks the other player and is not blocked, or is, by a Crossway Vampire, or which blocks one", |e| {
        let name = e.one(&["Trepanation Blade", "Wooden Stake", "Curiosity"]);
        let (whose, has) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
        let (attacks, fights) = e.one(&[(true, false), (true, true), (false, true)]);
        let mut t = Table::new(Step::PrecombatMain, if attacks { has } else { other(has) });
        for p in [P0, P1] { t.library("Forest", p, 3); }
        let bearer = t.put("Crossway Vampire", whose);
        let on = t.put_on(name, whose, bearer);
        let met = t.put("Crossway Vampire", other(has));
        if has != whose {
            let olivia = t.put("Olivia Voldaren", has);
            t.state.gain_control_while_source_controlled(bearer, olivia, reg());
        }
        t.with(bearer, |o| o.summoning_sick = false);
        t.start();
        assert_eq!((t.zones().battlefield[&bearer], t.zones().battlefield[&on]), (has, whose));

        // What waits on the stack is this, or nothing.
        let waits = |t: &mut Table, ought: bool| {
            assert_eq!(t.triggers(), &[(on, whose)][..usize::from(ought)], "{name} in {:?}\n{}", t.state.step, t.log());
            if ought {
                t.resolve_top();
                if t.state.awaiting_action.is_some() {
                    assert_eq!(t.prompt().0, whose, "\"you may draw a card\"");
                    t.answer_somehow();
                }
            }
            assert!(t.stack().is_empty(), "{}", t.log());
        };
        t.reach_attack();
        t.attack(&[if attacks { bearer } else { met }]);
        waits(&mut t, name == "Trepanation Blade" && attacks);
        t.pass();
        t.pass();
        t.block(match (attacks, fights) { (true, false) => vec![], (true, true) => vec![(met, bearer)], _ => vec![(bearer, met)] }.as_slice());
        let staked = name == "Wooden Stake" && fights;
        waits(&mut t, staked);
        assert_eq!((t.there(met), t.there(bearer)), (!staked, true), "{}", t.log());
        t.reach(Step::CombatDamage, &[], &[]);
        waits(&mut t, name == "Curiosity" && !fights && whose == has);
    });
}

/// A creature with an ability of blocking, or that one is about.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Kind { Captain, Hound, Staked, Vampire }

const KINDS: [Kind; 4] = [Kind::Captain, Kind::Hound, Kind::Staked, Kind::Vampire];

/// CR 509.1i: "Any abilities that trigger on blockers being declared
/// trigger." 509.2: "Second, the active player gets priority." 509.2a: they
/// "are put onto the stack before the active player gets priority". 509.3a:
/// "Whenever [a creature] blocks" "generally triggers only once each combat
/// for that creature [...]. It triggers if the creature is declared as a
/// blocker." 509.3b: "Whenever [a creature] blocks a creature" "triggers
/// once for each attacking creature the creature with the ability blocks."
///
/// Hamlet Captain: "Whenever this creature attacks or blocks, other Humans
/// you control get +1/+1 until end of turn." Ashmouth Hound: "Whenever this
/// creature blocks or becomes blocked by a creature, this creature deals 1
/// damage to that creature." Wooden Stake: "Whenever equipped creature
/// blocks or becomes blocked by a Vampire, destroy that creature."
#[test]
fn every_ability_of_a_block_waits_on_the_stack_before_priority_and_is_done_before_damage() {
    // One board for both of each kind on each side; which of them attack and
    // block is the game's.
    let boards = [P0, P1].map(|a| {
        let mut t = Table::new(Step::PrecombatMain, a);
        let mut each: [BTreeMap<Kind, Vec<ObjectId>>; 2] = Default::default();
        for p in [P0, P1] {
            for kind in KINDS {
                for _ in 0..2 {
                    let id = t.put(match kind { Kind::Captain => "Hamlet Captain", Kind::Hound => "Ashmouth Hound",
                        Kind::Staked => "Kalonian Tusker", Kind::Vampire => "Stromkirk Patrol" }, p);
                    if kind == Kind::Staked { t.put_on("Wooden Stake", p, id); }
                    // Large enough that one or two damage is only damage.
                    t.state.add_counters(id, CounterType::PlusOnePlusOne, 3);
                    each[at(p)].entry(kind).or_default().push(id);
                }
            }
        }
        // A Human of each player's that stays out of it.
        let travelers = [t.put("Doomed Traveler", P0), t.put("Doomed Traveler", P1)];
        t.start();
        t.reach_attack();
        (t, each, travelers)
    });
    let attacks = Way::new();
    every("either player's attack with one or two creatures and blocks of them by none to two of the other player's, each a Hamlet Captain, an Ashmouth Hound, a bearer of a Wooden Stake or a Stromkirk Patrol, each blocker blocking any of the attackers",
        |e| {
            let a = e.one(&[P0, P1]);
            let d = other(a);
            let (start, each, travelers) = &boards[at(a)];
            let first = e.of(4);
            let second = e.of(5 - first);
            let kinds: Vec<Kind> = [Some(KINDS[first]), second.checked_sub(1).map(|n| KINDS[first + n])].into_iter().flatten().collect();
            let nth = |side: PlayerId, kinds: &[Kind], i: usize| each[at(side)][&kinds[i]][kinds[..i].iter().filter(|&&k| k == kinds[i]).count()];
            let attackers: Vec<ObjectId> = (0..kinds.len()).map(|i| nth(a, &kinds, i)).collect();
            let mut t = attacks.at(0, (a, first, second), || {
                let mut t = start.clone();
                t.attack(&attackers);
                put_on_the_stack(&mut t, a);
                assert_eq!(waiting(&t).len(), kinds.iter().filter(|&&k| k == Kind::Captain).count());
                t.resolve_to(0);
                t.pass();
                t.pass();
                t
            });
            // Each blocker, by its kind and which attacker it blocks; two of
            // them in one order only.
            let one: Vec<(Kind, usize)> = KINDS.iter().flat_map(|&k| (0..kinds.len()).map(move |i| (k, i))).collect();
            let blocks: Vec<(Kind, usize)> = match e.of(3) {
                0 => vec![],
                1 => vec![e.one(&one)],
                _ => { let i = e.of(one.len()); vec![one[i], one[i + e.of(one.len() - i)]] }
            };
            let of: Vec<Kind> = blocks.iter().map(|b| b.0).collect();
            let blockers: Vec<ObjectId> = (0..of.len()).map(|i| nth(d, &of, i)).collect();
            let pump = |k: &[Kind]| i32::try_from(k.iter().filter(|&&k| k == Kind::Captain).count()).unwrap();
            let sizes = |t: &Table| -> BTreeMap<ObjectId, ((i32, i32), u32)> {
                t.state.objects_in_id_order().iter().filter(|o| t.there(o.id) && t.state.is_creature(o.id, reg()))
                    .map(|o| (o.id, (t.pt(o.id), o.damage_marked))).collect()
            };
            let mut should = sizes(&t);
            assert_eq!(should[&travelers[at(a)]].0, (1 + pump(&kinds), 1 + pump(&kinds)), "the attack's own abilities have resolved");
            t.block(&blocks.iter().zip(&blockers).map(|(&(_, i), &b)| (b, attackers[i])).collect::<Vec<_>>());

            // What triggers, the active player's below the other's (CR
            // 603.3b).
            let mut trigger: [Vec<(ObjectId, Option<ObjectId>)>; 2] = [vec![], vec![]];
            let stake = |t: &Table, bearer: ObjectId| t.state.objects_in_id_order().iter().find(|o| o.attached_to == Some(bearer)).unwrap().id;
            for (&(kind, i), &b) in blocks.iter().zip(&blockers) {
                let (attacks, x) = (kinds[i], attackers[i]);
                for (side, has, who, met, whom) in [(0, attacks, x, kind, b), (1, kind, b, attacks, x)] {
                    match has {
                        Kind::Hound => {
                            trigger[side].push((who, Some(whom)));
                            if let Some(met) = should.get_mut(&whom) { met.1 += 1; }
                        }
                        Kind::Staked if met == Kind::Vampire => {
                            trigger[side].push((stake(&t, who), Some(whom)));
                            should.remove(&whom);
                        }
                        // Blocking is one event of its own; it does not
                        // attack again.
                        Kind::Captain if side == 1 => {
                            trigger[side].push((who, None));
                            for h in each[at(d)][&Kind::Captain].iter().chain(&[travelers[at(d)]]).filter(|&&h| h != who) {
                                let size = &mut should.get_mut(h).unwrap().0;
                                *size = (size.0 + 1, size.1 + 1);
                            }
                        }
                        _ => {}
                    }
                }
            }
            for side in [a, d] {
                if t.state.awaiting_action.is_none() { break; }
                if t.prompt().0 == side {
                    while t.state.awaiting_action.is_some() && t.prompt().0 == side { t.answer_somehow(); }
                }
            }
            assert_eq!((t.state.step, t.holder()), (Step::DeclareBlockers, a));
            let on = waiting(&t);
            assert!(on[..trigger[0].len().min(on.len())].iter().all(|x| x.1 == a) && on.iter().skip(trigger[0].len()).all(|x| x.1 == d),
                "{on:?} for {trigger:?}\n{}", t.log());
            for (side, p) in [a, d].into_iter().enumerate() {
                let mut is: Vec<_> = on.iter().filter(|x| x.1 == p)
                    // The Captain's ability names nobody.
                    .map(|&(s, _, about)| (s, about.filter(|_| !each[at(p)][&Kind::Captain].contains(&s)))).collect();
                is.sort_unstable();
                trigger[side].sort_unstable();
                assert_eq!(is, trigger[side], "{}", t.log());
            }
            let before = t.lives();
            while !t.state.stack.is_empty() {
                t.resolve_top();
                assert_eq!((t.state.step, t.holder()), (Step::DeclareBlockers, a), "each resolves in the step");
            }
            assert_eq!(sizes(&t), should, "{}", t.log());
            assert_eq!(t.lives(), before, "no combat damage yet");
            t.pass();
            assert_eq!((t.state.step, t.holder()), (Step::DeclareBlockers, d));

            // Once each combat: nothing of the block triggers again.
            while t.state.step != Step::PostcombatMain {
                if t.state.awaiting_action.is_some() { t.answer_somehow(); continue; }
                let again = waiting(&t).into_iter().filter(|x| t.name(x.0) != "Stromkirk Patrol").count();
                assert_eq!(again, 0, "{}", t.log());
                t.pass();
            }
        });
}

// ---------------------------------------------------------------------------
// The damage a player assigns: 510.1e
// ---------------------------------------------------------------------------

/// CR 510.1e: "Once a player has assigned combat damage from each attacking
/// or blocking creature they control, the total damage assignment [...] is
/// checked to see if it complies with the above rules. If it doesn't, the
/// combat damage assignment is illegal". The rules above: 510.1c, "If two or
/// more creatures are blocking it, it assigns its combat damage to those
/// creatures divided as its controller chooses among them." 702.19b, of a
/// creature with trample: "Once all those blocking creatures are assigned
/// lethal damage, any excess damage is assigned as its controller chooses
/// among those blocking creatures and the player, planeswalker, or battle the
/// creature is attacking." 702.2c: "Any nonzero amount of combat damage assigned to a
/// creature by a source with deathtouch is considered to be lethal damage".
///
/// Every assignment those rules allow is made, and nothing else can be: the
/// amounts each question offers are those from which the whole can still be
/// legal, and an answer that is none of them leaves the question asked and
/// the game as it was. No damage is dealt until the whole is assigned.
#[test]
fn every_assignment_of_combat_damage_the_rules_allow_is_made_and_no_other() {
    let boards = Way::new();
    let wrongs = std::cell::Cell::new(0u32);
    every("either player's attack with a creature of power one to four, without trample, with it, or with it and deathtouch, blocked by none to three creatures of toughness one or three, one of them with a point of damage on it or none, the first at the player or at a planeswalker, beside a second creature of power two at the player blocked by two of toughness one; every assignment of all their damage",
        |e| {
            let a = e.one(&[P0, P1]);
            let d = other(a);
            let power = u32::try_from(e.number(1..=4)).unwrap();
            let keywords = e.one(&[vec![], vec![Keyword::Trample], vec![Keyword::Trample, Keyword::Deathtouch]]);
            let n = e.of(4);
            let large = e.of(n + 1);
            let hurt = large > 0 && e.yes();
            let toughness: Vec<u32> = (0..n).map(|i| if i < large { 3 } else { 1 }).collect();
            let at_walker = e.yes();

            let (t, first, blockers, second, others, liliana) = boards.at(0, (a, power, keywords.clone(), large, n, hurt, at_walker), || {
                let mut t = Table::new(Step::PrecombatMain, a);
                let liliana = t.put("Liliana of the Veil", d);
                t.state.add_counters(liliana, CounterType::Loyalty, 6);
                let first = t.put("Doomed Traveler", a);
                t.state.add_counters(first, CounterType::PlusOnePlusOne, power - 1);
                for k in &keywords { grant_keyword(&mut t.state, first, *k); }
                let second = t.put("Grizzly Bears", a);
                // Indestructible, so that the damage on each can be read.
                let mut blocker = |toughness: u32| {
                    let b = t.put(if toughness == 3 { "Kalonian Tusker" } else { "Doomed Traveler" }, d);
                    grant_keyword(&mut t.state, b, Keyword::Indestructible);
                    b
                };
                let blockers: Vec<ObjectId> = toughness.iter().map(|&k| blocker(k)).collect();
                let others = [blocker(1), blocker(1)];
                if hurt { t.with(blockers[0], |b| b.damage_marked = 1); }
                for x in [first, second] { grant_keyword(&mut t.state, x, Keyword::Indestructible); }
                t.start();
                t.reach_attack();
                attack_at(&mut t, &[(first, at_walker.then_some(liliana)), (second, None)]);
                t.pass();
                t.pass();
                let blocks: Vec<_> = blockers.iter().map(|&b| (b, first)).chain(others.iter().map(|&b| (b, second))).collect();
                t.block(&blocks);
                t.pass();
                t.pass();
                (t, first, blockers, second, others, liliana)
            });
            let mut t = t;
            let already = |i: usize| u32::from(hurt && i == 0);
            // Lethal damage to each (CR 702.19b with 120.6, 702.2c).
            let lethal: Vec<u32> = toughness.iter().enumerate()
                .map(|(i, &k)| if keywords.contains(&Keyword::Deathtouch) { 1 } else { k - already(i) }).collect();
            let trample = keywords.contains(&Keyword::Trample);
            // Every assignment of the first creature's damage: to each
            // blocker, and the rest to the player.
            let mut legal: Vec<Vec<u32>> = vec![];
            for code in 0..(power + 1).pow(u32::try_from(n).unwrap()) {
                let each: Vec<u32> = (0..n).map(|i| code / (power + 1).pow(u32::try_from(i).unwrap()) % (power + 1)).collect();
                let spent: u32 = each.iter().sum();
                let past = trample && each.iter().zip(&lethal).all(|(x, l)| x >= l);
                if n == 0 || spent == power || (spent < power && past) { legal.push(each); }
            }
            let mine = e.one(&legal);
            let theirs = [u32::try_from(e.of(3)).unwrap(), 0];
            let theirs = [theirs[0], 2 - theirs[0]];
            let marks = |t: &Table| -> Vec<u32> { blockers.iter().chain(&others).map(|&b| t.state.get_object(b).unwrap().damage_marked).collect() };
            let had = marks(&t);

            let mut decided: BTreeMap<ObjectId, Vec<u32>> = BTreeMap::new();
            while t.state.awaiting_action.is_some() {
                let (who, ResolutionChoiceKind::AssignCombatDamage { attacker, blocker, min, max, options, .. }) = t.prompt() else { panic!("{:?}", t.prompt()) };
                assert_eq!((who, marks(&t), t.lives()), (a, had.clone(), [20, 20]), "nothing is dealt until all is assigned");
                let so_far = decided.entry(attacker).or_default();
                let (all, wants, nth): (Vec<Vec<u32>>, u32, usize) = if attacker == first {
                    let i = blockers.iter().position(|&b| b == blocker).unwrap();
                    (legal.clone(), mine[i], i)
                } else {
                    assert_eq!(attacker, second);
                    let i = others.iter().position(|&b| b == blocker).unwrap();
                    ((0..=2).map(|k| vec![k, 2 - k]).collect(), theirs[i], i)
                };
                assert_eq!(so_far.len(), nth, "each blocker is asked about once");
                // The amounts with which the whole can still be legal.
                let open: BTreeSet<u32> = all.iter().filter(|x| x.starts_with(so_far)).map(|x| x[nth]).collect();
                assert_eq!(open, (min..=max).collect(), "{blocker:?} of {all:?} after {so_far:?}");
                assert_eq!(options.len(), open.len());
                // Any other answer is none.
                for wrong in [ResolvedChoice::ChosenIndex(options.len(), String::new()), ResolvedChoice::ChosenIndex(usize::MAX, options[0].clone()),
                    ResolvedChoice::ChosenTarget(Some(obj(blocker))), ResolvedChoice::YesNoDecision(true), ResolvedChoice::ChosenOrder(vec![0])]
                {
                    let mut no = t.clone();
                    no.answer(wrong.clone());
                    assert_eq!(format!("{:?}", no.state.awaiting_action), format!("{:?}", t.state.awaiting_action), "{wrong:?} is no assignment");
                    assert_eq!((marks(&no), no.lives(), no.zones()), (had.clone(), [20, 20], t.zones()), "{wrong:?} is no assignment");
                    wrongs.set(wrongs.get() + 1);
                }
                so_far.push(wants);
                let i = usize::try_from(wants - min).unwrap();
                t.answer(ResolvedChoice::ChosenIndex(i, options[i].clone()));
            }
            assert_eq!((t.state.step, t.holder()), (Step::CombatDamage, a));
            let dealt: Vec<u32> = marks(&t).iter().zip(&had).map(|(now, then)| now - then).collect();
            assert_eq!(dealt, [mine.clone(), theirs.to_vec()].concat(), "{}", t.log());
            // "An unblocked creature assigns its combat damage to the
            // player, planeswalker, or battle it's attacking" (510.1b); a
            // blocked one its excess, with trample.
            let past = if n == 0 || trample { power - mine.iter().sum::<u32>() } else { 0 };
            let [player, walker] = if at_walker { [0, past] } else { [past, 0] };
            assert_eq!((t.life(d), t.counters(liliana, CounterType::Loyalty)), (20 - i32::try_from(player).unwrap(), 9 - walker), "{}", t.log());
            assert_eq!(t.life(a), 20);
        });
    println!("{} answers were none", wrongs.get());
}

impl Table {
    /// On to the declaration of attackers of this turn.
    fn reach_attack(&mut self) {
        while self.state.awaiting_action.is_none() { self.pass(); }
        assert!(matches!(self.state.awaiting_action, Some(AwaitingAction::DeclareAttackers)), "{:?}", self.state.awaiting_action);
    }
}
