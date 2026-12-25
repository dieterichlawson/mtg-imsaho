//! Ranges for the rules of turn-based and state-based actions (CR 703.1 to
//! 704.5m of the Comprehensive Rules in force, effective November 6, 2026)
//! that only proofs of one engine function at a time ranged over, its
//! neighbours replaced: what `rules_in_force_17.rs` begins, on the engine as it
//! ships and through its own game loop, each expectation worked out here from
//! the rule.
mod common;
#[path = "common/every.rs"]
mod every;
#[path = "common/table.rs"]
mod table;
#[path = "common/meanwhile.rs"]
mod meanwhile;

use common::*;
use every::every;
use mtg_engine::actions::{Action, ResolvedChoice, Target};
use mtg_engine::state::AwaitingAction;
use mtg_engine::types::*;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use table::*;

const BOTH: [PlayerId; 2] = [P0, P1];

// ---------------------------------------------------------------------------
// CR 703.1: "Turn-based actions are game actions that happen automatically
// when certain steps or phases begin, or when each step and phase ends.
// Turn-based actions don't use the stack."
// CR 703.3: "Whenever a step or phase begins, if it's a step or phase that has
// any turn-based action associated with it, those turn-based actions are
// automatically dealt with first. This happens before state-based actions are
// checked, before triggered abilities are put on the stack, and before players
// receive priority."
// CR 703.4d, 703.4n, 703.4q: the draw, the discard to the maximum hand size,
// and mana that empties as each step ends.
// ---------------------------------------------------------------------------

/// A whole turn: at the first decision of each step what that step begins with
/// is done, or is the decision, with nothing on the stack; and what triggers
/// on it, and who dies or loses of it, comes after.
#[test]
fn every_step_begins_with_its_own_actions_before_anything_else_happens() {
    every("a turn of either player's from its untap step to the next one's upkeep, with a hand of none, 6, 7, 8 or 9 cards against one of 9 and a library of none or some \
           cards; attacking with each set of a Geist of Saint Traft, a Stromkirk Noble and a Thraben Purebloods, the last blocked or not; some permanents of each player's \
           tapped as it begins, and unspent mana in both pools as each step ends", |e| {
        let who = e.one(&BOTH);
        let foe = other(who);
        let size = e.one(&[0usize, 6, 7, 8, 9]);
        let none_left = size == 0 && e.yes();
        let team = e.some(&["Geist of Saint Traft", "Stromkirk Noble", "Thraben Purebloods"]);
        let blocked = team.contains(&"Thraben Purebloods") && e.yes();
        let mut g = Table::new(Step::EndStep, foe);
        let mine = ["Fortress Crab", "Forest", "Cloistered Youth"].map(|n| g.put(n, who));
        let theirs = ["Grizzly Bears", "Forest", "Traveler's Amulet"].map(|n| g.put(n, foe));
        let blocker = g.put("Fortress Crab", foe);
        for id in mine.iter().chain(&theirs) { g.with(*id, |o| o.tapped = true); }
        let attackers: BTreeMap<&str, ObjectId> = team.iter().map(|&n| (n, g.put(n, who))).collect();
        for _ in 0..size { g.hand("Forest", who); }
        for _ in 0..7 { g.hand("Forest", foe); }
        if !none_left { g.library("Forest", who, 5); }
        let next = g.library("Forest", foe, 5);
        g.start();
        let tapped = |g: &Table, ids: &[ObjectId]| ids.iter().map(|&i| g.state.get_object(i).unwrap().tapped).collect::<Vec<_>>();
        let hands = |g: &Table| BOTH.map(|p| g.zones().hand[at(p)].len());
        let mut lib = g.zones().library;
        let mut hand = hands(&g);
        let how = format!("p{}, {size} cards, none left {none_left}, {team:?}, blocked {blocked}", who.0);
        // Everything on the stack resolves, mana is left in both pools, and
        // the players pass: on to the first decision of the next step.
        let end_step = |g: &mut Table| {
            while !g.state.stack.is_empty() {
                g.resolve_top();
                while g.state.awaiting_action.is_some() { g.answer(ResolvedChoice::YesNoDecision(false)); }
            }
            g.rich();
            let from = g.state.step;
            while g.state.step == from && !g.over() { g.pass(); }
            for p in BOTH { assert!(g.pool(p).is_empty(), "mana of the {from:?} is left (703.4q)"); }
        };
        assert_eq!(g.state.step, Step::EndStep);
        end_step(&mut g);

        // 502.3: untapped, with nobody having had priority in between, and
        // then what triggers in the upkeep is on the stack.
        assert_eq!((g.state.step, g.holder(), g.state.active_player), (Step::Upkeep, who, who), "{how}\n{}", g.log());
        assert_eq!(tapped(&g, &mine), [false; 3], "{how}");
        assert_eq!(tapped(&g, &theirs), [true; 3], "{how}");
        assert_eq!(g.triggers(), [(mine[2], who)], "{how}");
        assert_eq!(hands(&g), hand, "{how}");
        end_step(&mut g);

        // 504.1: the card is drawn before anything is checked, so a player
        // with no card to draw has lost before anybody has priority.
        if none_left {
            assert!(g.over() && g.winner() == Some(foe), "{how}\n{}", g.log());
            return;
        }
        assert_eq!((g.state.step, g.holder(), g.state.stack.len()), (Step::Draw, who, 0), "{how}");
        hand[at(who)] += 1;
        let drawn = lib[at(who)].remove(0);
        assert_eq!(hands(&g), hand, "{how}: one card, and the active player's");
        assert_eq!((g.zones().library, g.zone(drawn)), (lib.clone(), Some(Zone::Hand)), "{how}: the top one");
        end_step(&mut g);
        for step in [Step::PrecombatMain, Step::BeginCombat] {
            assert_eq!((g.state.step, g.holder(), g.state.stack.len(), hands(&g)), (step, who, 0, hand), "{how}");
            end_step(&mut g);
        }

        // 508.1: the declaration is the first thing asked, of the active
        // player, and an attack trigger is on the stack after it.
        assert_eq!((g.state.step, g.state.stack.len()), (Step::DeclareAttackers, 0), "{how}");
        assert!(matches!(g.state.awaiting_action, Some(AwaitingAction::DeclareAttackers)), "{how}");
        let ids: Vec<ObjectId> = attackers.values().copied().collect();
        g.attack(&ids);
        assert_eq!(tapped(&g, &ids), vec![true; ids.len()], "{how}");
        let geist = attackers.get("Geist of Saint Traft").map(|&i| (i, who));
        assert_eq!(g.triggers(), geist.into_iter().collect::<Vec<_>>(), "{how}\n{}", g.log());
        let life = g.life(foe);
        let mut marked = 0;
        if ids.is_empty() {
            // 508.8: no declare blockers and no combat damage step.
            end_step(&mut g);
        } else {
            assert_eq!(g.holder(), who, "{how}");
            end_step(&mut g);
            // 509.1: so are the blocks, of the defending player.
            assert_eq!((g.state.step, g.state.stack.len()), (Step::DeclareBlockers, 0), "{how}");
            assert!(matches!(g.state.awaiting_action, Some(AwaitingAction::DeclareBlockers { defending_player }) if defending_player == foe), "{how}");
            assert_eq!(g.life(foe), life, "{how}");
            g.block(&attackers.get("Thraben Purebloods").filter(|_| blocked).map(|&p| (blocker, p)).into_iter().collect::<Vec<_>>());
            assert_eq!((g.holder(), g.state.stack.len(), g.life(foe)), (who, 0, life), "{how}");
            end_step(&mut g);
            // 510.2: the damage is dealt, and what triggers on it on the stack.
            assert_eq!((g.state.step, g.holder()), (Step::CombatDamage, who), "{how}");
            let through = [("Geist of Saint Traft", 2 + 4), ("Stromkirk Noble", 1), ("Thraben Purebloods", if blocked { 0 } else { 3 })];
            let dealt: i32 = through.iter().filter(|(n, _)| team.contains(n)).map(|(_, d)| d).sum();
            assert_eq!(g.life(foe), life - dealt, "{how}\n{}", g.log());
            let noble = attackers.get("Stromkirk Noble").map(|&i| (i, who));
            assert_eq!(g.triggers(), noble.into_iter().collect::<Vec<_>>(), "{how}");
            marked = if blocked { 1 } else { 0 };
            end_step(&mut g);
        }
        for step in [Step::EndCombat, Step::PostcombatMain, Step::EndStep] {
            assert_eq!((g.state.step, g.holder(), hands(&g)), (step, who, hand), "{how}\n{}", g.log());
            if let Some(&p) = attackers.get("Thraben Purebloods") { assert_eq!(g.state.get_object(p).unwrap().damage_marked, marked, "{how}"); }
            end_step(&mut g);
        }

        // 514.1: the discard is the first thing of the cleanup step, the
        // active player's, down to seven; the other's nine cards are theirs
        // to keep. Nobody has priority, and the next turn begins.
        let over = hand[at(who)].saturating_sub(7);
        if over > 0 {
            assert_eq!((g.state.step, g.state.stack.len()), (Step::Cleanup, 0), "{how}");
            assert!(matches!(g.state.awaiting_action, Some(AwaitingAction::DiscardToHandSize { player, discard_count }) if player == who && discard_count == over), "{how}");
            assert_eq!(hands(&g), hand, "{how}");
            let cards: Vec<ObjectId> = g.zones().hand[at(who)].iter().copied().take(over).collect();
            g.act(who, &Action::DiscardCards { cards: cards.clone() });
            assert!(cards.iter().all(|&c| g.zone(c) == Some(Zone::Graveyard)), "{how}");
            hand[at(who)] = 7;
        }
        assert_eq!((g.state.step, g.state.active_player, g.holder()), (Step::Upkeep, foe, foe), "{how}\n{}", g.log());
        assert_eq!(hands(&g), hand, "{how}");
        if let Some(&p) = attackers.get("Thraben Purebloods") { assert_eq!(g.state.get_object(p).unwrap().damage_marked, 0, "{how} (514.2)"); }
        assert_eq!(tapped(&g, &theirs), [false; 3], "{how}");
        assert_eq!(g.zones().library[at(foe)], next, "{how}");
    });
}

// ---------------------------------------------------------------------------
// CR 704.1a: "Abilities that watch for a specified game state are triggered
// abilities, not state-based actions."
// CR 603.8: "These abilities trigger as soon as the game state matches the
// condition. [...] A state-triggered ability doesn't trigger again until the
// ability has resolved, has been countered, or has otherwise left the stack."
// ---------------------------------------------------------------------------

/// Garruk Relentless, "When Garruk has two or fewer loyalty counters on him,
/// transform him": it waits on the stack, where both players may act before it
/// does anything, and is there once however often he is damaged under it. He
/// himself is gone of his last counter without it (704.5i).
#[test]
fn every_time_garruk_is_down_to_two_counters_his_ability_goes_on_the_stack_once() {
    every("a Garruk Relentless of either player's with 3 to 7 loyalty counters; then four times over one of: 1 or 3 damage to him by either player's spell, his own ability at a \
           creature of power 0, 2 or 4 in his controller's main phase, or the top of the stack resolves", |e| {
        let who = e.one(&BOTH);
        let foe = other(who);
        let mut loyalty = e.number(3..=7) as u32;
        let mut g = Table::new(Step::PrecombatMain, who);
        let it = g.put("Garruk Relentless", who);
        g.state.add_counters(it, CounterType::Loyalty, loyalty - g.counters(it, CounterType::Loyalty));
        let targets = [("Hanweir Watchkeep", 0), ("Darkthicket Wolf", 2), ("Skaab Goliath", 6)].map(|(n, p)| (g.put(n, foe), p));
        g.with(targets[0].0, |o| o.tapped = false);
        for p in BOTH { g.library("Forest", p, 5); }
        g.start();
        let (mut turned, mut waits, mut used) = (false, 0, false);
        let mut said = format!("p{} {loyalty}", who.0);
        #[derive(Clone, Copy, PartialEq, Debug)]
        enum Do { Flame(PlayerId), Bolt(PlayerId), Fight(usize), Resolve }
        for _ in 0..4 {
            let mut may = vec![];
            if loyalty > 0 { may.extend([Do::Flame(foe), Do::Bolt(foe), Do::Flame(who)]); }
            if loyalty > 0 && !turned && !used && waits == 0 { may.extend([Do::Fight(1), Do::Fight(2)]); }
            if waits > 0 { may.push(Do::Resolve); }
            if may.is_empty() { return; }
            let what = e.one(&may);
            said += &format!(", {what:?}");
            let lost = match what {
                Do::Flame(p) => { g.play_through(p, "Geistflame", &[obj(it)]); 1 }
                Do::Bolt(p) => { g.play_through(p, "Lightning Bolt", &[obj(it)]); 3 }
                Do::Fight(i) => { g.activate(who, it, 0, &[obj(targets[i].0)]); g.resolve_top(); used = true; targets[i].1 }
                Do::Resolve => { g.resolve_top(); waits -= 1; turned |= loyalty > 0; 0 }
            };
            // It triggers as he is damaged, and is on the stack by the time
            // anybody has priority, he being gone or not.
            let had = loyalty;
            loyalty = loyalty.saturating_sub(lost);
            if had > 0 && loyalty <= 2 && !turned && waits == 0 { waits = 1; }
            assert_eq!(g.there(it), loyalty > 0, "{said}\n{}", g.log());
            assert_eq!(g.triggers(), vec![(it, who); waits], "{said}\n{}", g.log());
            assert_eq!(g.stack().len(), waits, "{said}");
            g.holder();
            if loyalty > 0 {
                let o = g.state.get_object(it).unwrap();
                assert_eq!((o.is_transformed, g.counters(it, CounterType::Loyalty)), (turned, loyalty), "{said}\n{}", g.log());
                assert_eq!(g.name(it), if turned { "Garruk, the Veil-Cursed" } else { "Garruk Relentless" }, "{said}");
            } else {
                assert_eq!(g.zone(it), Some(Zone::Graveyard), "{said}");
            }
        }
    });
}

// ---------------------------------------------------------------------------
// CR 704.3: "Whenever a player would get priority (see rule 117, 'Timing and
// Priority'), the game checks for any of the listed conditions for state-based
// actions, then performs all applicable state-based actions simultaneously as
// a single event. If any state-based actions are performed as a result of a
// check, the check is repeated; otherwise all triggered abilities that are
// waiting to be put on the stack are put on the stack, then the check is
// repeated."
// ---------------------------------------------------------------------------

/// Creatures that live by one another, and something that harms them all or
/// one: all that die at one check die together and see each other die, what
/// dies of that dies at the next, and nobody is asked anything, not even for
/// the target of what triggered on the first death, before the last.
#[test]
fn every_check_is_repeated_until_nothing_dies_and_only_then_is_anybody_asked() {
    const KINDS: [&str; 8] = ["Mayor of Avabruck", "Villagers of Estwald", "Gallows Warden", "Chapel Geist", "Geist-Honored Monk", "Boneyard Wurm", "Falkenrath Noble", "Lumberknot"];
    /// The creatures one player has, each with the damage on it.
    type Side = Vec<(&'static str, i32)>;
    fn toughness(name: &str, side: &Side, yard: usize, curse: i32, grown: i32) -> i32 {
        let has = |n: &str| side.iter().any(|(x, _)| *x == n);
        let human = matches!(name, "Mayor of Avabruck" | "Villagers of Estwald" | "Geist-Honored Monk");
        let base = match name {
            "Mayor of Avabruck" => 1,
            "Lumberknot" => 1 + grown,
            "Villagers of Estwald" | "Gallows Warden" | "Chapel Geist" => 3,
            "Geist-Honored Monk" => i32::try_from(side.len()).unwrap(),
            "Boneyard Wurm" => i32::try_from(yard).unwrap(),
            "Falkenrath Noble" => 2,
            other => panic!("{other}"),
        };
        base - curse + i32::from(human && name != "Mayor of Avabruck" && has("Mayor of Avabruck")) + i32::from(name == "Chapel Geist" && has("Gallows Warden"))
    }
    let rounds = RefCell::new(BTreeSet::new());
    every("each set of a Mayor of Avabruck, a Villagers of Estwald, a Gallows Warden, a Chapel Geist, a Geist-Honored Monk, a Boneyard Wurm, a Falkenrath Noble and a Lumberknot \
           of either player's, against a Falkenrath Noble; no more than two creature cards in their graveyard; 2 damage to each creature without flying, 13 to each, \
           3 to one of them, or -1/-1 for all of theirs", |e| {
        let set = e.some(&KINDS);
        let whose = e.one(&BOTH);
        let foe = other(whose);
        let mut yard = e.of(3);
        let may: Vec<&str> = set.iter().copied().filter(|n| *n != "Lumberknot").collect();
        // The 3 damage to one of them: to one that can be aimed at, and that is
        // there, which a Wurm with an empty graveyard is not. With a Lumberknot
        // to see it go there are the harms to them all.
        let aimed: Vec<&str> = may.iter().copied().filter(|n| *n != "Boneyard Wurm" || yard > 0).collect();
        let harm = e.one(if aimed.is_empty() { &["Rolling Temblor", "Blasphemous Act", "Curse of Death's Hold"][..] }
            else { &["Rolling Temblor", "Blasphemous Act", "Curse of Death's Hold", "Lightning Bolt"][..] });
        let at_one = if harm == "Lightning Bolt" { Some(e.one(&aimed)) } else { None };
        let mut g = Table::new(Step::PrecombatMain, foe);
        for _ in 0..yard { g.graveyard("Grizzly Bears", whose); }
        let ids: BTreeMap<&str, ObjectId> = set.iter().map(|&n| (n, g.put(n, whose))).collect();
        let noble = g.put("Falkenrath Noble", foe);
        for p in BOTH { g.library("Forest", p, 5); }
        g.start();
        // Some of them have died already: a Wurm with an empty graveyard.
        let mut side: Side = set.iter().map(|&n| (n, 0)).collect();
        let mut seen: BTreeMap<ObjectId, usize> = BTreeMap::new();
        let mut round = 0;
        let mut theirs = true;
        let mut settle = |side: &mut Side, yard: &mut usize, theirs: &mut bool, noble_hurt: i32, curse: i32, grown: i32, seen: &mut BTreeMap<ObjectId, usize>| loop {
            let dead: Vec<&'static str> = side.iter().filter(|(n, d)| { let t = toughness(n, side, *yard, curse, grown); t <= 0 || *d >= t }).map(|(n, _)| *n).collect();
            let noble_dies = *theirs && noble_hurt >= 2;
            let deaths = dead.len() + usize::from(noble_dies);
            if deaths == 0 { break; }
            round += 1;
            // "Whenever this creature or another creature dies", and
            // "Whenever a creature dies" of one that is there to grow: what
            // leaves at the same time is seen (603.10a).
            if *theirs { *seen.entry(noble).or_default() += deaths; }
            for n in ["Falkenrath Noble", "Lumberknot"] { if side.iter().any(|(x, _)| *x == n) { *seen.entry(ids[n]).or_default() += deaths; } }
            side.retain(|(n, _)| !dead.contains(n));
            *yard += dead.len();
            *theirs &= !noble_dies;
        };
        settle(&mut side, &mut yard, &mut theirs, 0, 0, 0, &mut seen);
        let there = |g: &Table| set.iter().copied().filter(|n| g.there(ids[n])).collect::<Vec<_>>();
        assert_eq!(there(&g), side.iter().map(|(n, _)| *n).collect::<Vec<_>>(), "before\n{}", g.log());
        while g.state.awaiting_action.is_some() { g.answer_somehow(); }
        while !g.state.stack.is_empty() { g.resolve_top(); }
        // A Lumberknot has grown by what it saw.
        let grown = i32::try_from(seen.get(&ids.get("Lumberknot").copied().unwrap_or(ObjectId(0))).copied().unwrap_or(0)).unwrap();
        seen.clear();
        let life = g.lives();

        match harm {
            "Curse of Death's Hold" => g.play_through(foe, harm, &[Target::Player(whose)]),
            "Lightning Bolt" => g.play_through(foe, harm, &[obj(ids[at_one.unwrap()])]),
            _ => g.play_through(foe, harm, &[]),
        };
        for (n, d) in &mut side {
            *d += match harm {
                "Rolling Temblor" if !["Gallows Warden", "Chapel Geist", "Falkenrath Noble"].contains(n) => 2,
                "Blasphemous Act" => 13,
                "Lightning Bolt" if at_one == Some(*n) => 3,
                _ => 0,
            };
        }
        let curse = i32::from(harm == "Curse of Death's Hold");
        settle(&mut side, &mut yard, &mut theirs, if harm == "Blasphemous Act" { 13 } else { 0 }, curse, grown, &mut seen);
        rounds.borrow_mut().insert(round);
        let how = format!("{set:?} of p{}, {harm} {at_one:?}, {yard} in the graveyard", whose.0);
        // The first decision there is, whatever it is about.
        assert_eq!(there(&g), side.iter().map(|(n, _)| *n).collect::<Vec<_>>(), "{how}\n{}", g.log());
        assert_eq!(g.there(noble), theirs, "{how}\n{}", g.log());
        while g.state.awaiting_action.is_some() { g.answer_somehow(); }
        let mut on: BTreeMap<ObjectId, usize> = BTreeMap::new();
        for (id, _) in g.triggers() { *on.entry(id).or_default() += 1; }
        assert_eq!(on, seen, "{how}: what triggered\n{}", g.log());
        assert_eq!(g.lives(), life, "{how}");
    });
    assert!(rounds.borrow().contains(&3), "somewhere three checks each had a death: {rounds:?}");
}

// ---------------------------------------------------------------------------
// CR 704.4: "Unlike triggered abilities, state-based actions pay no attention
// to what happens during the resolution of a spell or ability."
// ---------------------------------------------------------------------------

/// A Geist-Honored Monk, as large as its controller's creatures are many,
/// while a Mirror-Mad Phantasm is shuffled away and found again; and a player
/// who "loses 1 life" and then gains 1 by a Falkenrath Noble: neither has died
/// of what was so only on the way. And a player with no card to draw for a
/// Civilized Scholar, who is asked what to discard and does all the ability
/// says before they lose for it (704.5b).
#[test]
fn every_check_waits_for_the_whole_of_a_resolution() {
    let on_the_way = RefCell::new(0);
    every("a Geist-Honored Monk of either player's with none to 3 damage beside a Mirror-Mad Phantasm, a card or a token copy of one, and none to two more creatures, as the Phantasm's \
           ability resolves; a Falkenrath Noble's ability of either player's at either player, each with 1, 2 or 3 life; and a Civilized Scholar's of either player's, with a \
           library or none, each set of two creature cards and a land in hand, and each card to discard", |e| {
        let who = e.one(&BOTH);
        let foe = other(who);
        let mut g = Table::new(Step::PrecombatMain, who);
        let what = e.one(&["Phantasm", "Noble", "Scholar"]);
        let draws = what != "Scholar" || e.yes();
        if what == "Scholar" && draws { g.library("Lightning Bolt", who, 1); }
        for p in BOTH { if p == foe || draws { g.library("Forest", p, 9); } }
        if what == "Scholar" {
            let scholar = g.put("Civilized Scholar", who);
            let hand: Vec<ObjectId> = e.some(&["Grizzly Bears", "Villagers of Estwald", "Forest"]).into_iter().map(|n| g.hand(n, who)).collect();
            g.start();
            g.activate(who, scholar, 0, &[]);
            g.resolve_top();
            let cards = hand.len() + usize::from(draws);
            assert_eq!(g.state.awaiting_action.is_some(), cards > 1, "{}", g.log());
            if cards > 1 {
                assert!(!g.over() && g.there(scholar) && g.zones().graveyard.concat().is_empty(), "the ability is not done\n{}", g.log());
                let answers = g.answers();
                assert_eq!(answers.len(), cards);
                g.answer(e.one(&answers));
                if !draws { *on_the_way.borrow_mut() += 1; }
            }
            let gone = g.zones().graveyard[at(who)].clone();
            assert_eq!(gone.len(), cards.min(1), "{}", g.log());
            // "If a creature card is discarded this way, untap this creature,
            // then transform it."
            let creature = gone.first().is_some_and(|&c| g.is_a(c, CardType::Creature));
            let o = g.state.get_object(scholar).unwrap();
            assert_eq!((o.is_transformed, o.tapped), (creature, !creature), "{}", g.log());
            assert_eq!((g.over(), g.winner()), (!draws, (!draws).then_some(foe)), "{}", g.log());
        } else if what == "Phantasm" {
            let more = e.of(3);
            let token = e.yes();
            let monk = g.put("Geist-Honored Monk", who);
            let phantasm = g.put("Mirror-Mad Phantasm", if token { foe } else { who });
            for _ in 0..more { g.put("Fortress Crab", who); }
            g.start();
            let it = if token {
                // Taken, copied, and given back as the turn ends.
                g.play_through(who, "Traitorous Blood", &[obj(phantasm)]);
                g.play_through(who, "Cackling Counterpart", &[obj(phantasm)]);
                let t = g.tokens()[0];
                g.play_through(who, "Swords to Plowshares", &[obj(phantasm)]);
                t
            } else { phantasm };
            let many = i32::try_from(2 + more).unwrap();
            assert_eq!(g.pt(monk), (many, many));
            let damage = e.of(4);
            for _ in 0..damage { if g.there(monk) { g.play_through(who, "Geistflame", &[obj(monk)]); } }
            let damage = i32::try_from(damage).unwrap();
            if damage >= many { assert!(!g.there(monk)); return; }
            g.rich();
            g.activate(who, it, 0, &[]);
            g.resolve_top();
            // The token is not found again, being no card (111.8).
            let after = many - i32::from(token);
            assert_eq!(g.there(it), !token, "{}", g.log());
            assert_eq!(g.there(monk), damage < after, "{damage} damage, {many} creatures, token {token}\n{}", g.log());
            if damage < after { assert_eq!(g.pt(monk), (after, after)); }
            if damage == many - 1 && !token { *on_the_way.borrow_mut() += 1; }
        } else {
            let noble = g.put("Falkenrath Noble", who);
            let bears = g.put("Grizzly Bears", foe);
            let life = BOTH.map(|p| { let n = e.number(1..=3) as i32; g.state.get_player_mut(p).life = n; n });
            g.start();
            g.play_through(foe, "Swords to Plowshares", &[obj(noble)]);
            assert_eq!(g.zone(noble), Some(Zone::Exile));
            // Exiled, it is a card that is not there; another one watches.
            let noble = g.put("Falkenrath Noble", who);
            let life = [life[0] + if who == P0 { 2 } else { 0 }, life[1] + if who == P1 { 2 } else { 0 }];
            for p in BOTH { g.state.get_player_mut(p).life = life[at(p)] - if p == who { 2 } else { 0 }; }
            let life = g.lives();
            let at_whom = e.one(&BOTH);
            g.play_through(foe, "Lightning Bolt", &[obj(bears)]);
            g.choose(&Target::Player(at_whom));
            assert_eq!(g.triggers(), [(noble, who)]);
            g.resolve_top();
            let mut now = life;
            now[at(at_whom)] -= 1;
            now[at(who)] += 1;
            if now[at(at_whom)] <= 0 {
                assert!(g.over() && g.winner() == Some(who), "{life:?} at p{}\n{}", at_whom.0, g.log());
            } else {
                assert!(!g.over(), "{life:?} at p{}\n{}", at_whom.0, g.log());
                if at_whom == who && life[at(who)] == 1 { *on_the_way.borrow_mut() += 1; }
            }
            assert_eq!(g.lives(), now);
        }
    });
    assert!(*on_the_way.borrow() > 0, "somewhere it was so on the way");
}

// ---------------------------------------------------------------------------
// CR 704.5a: "If a player has 0 or less life, that player loses the game."
// ---------------------------------------------------------------------------

/// Every kind of way the pool has of bringing a player down, from every life
/// total about it, one after another on the stack: the player has lost as soon
/// as they are at 0 or below, with nobody asked anything more and the rest of
/// the stack left as it is, and not before.
#[test]
fn every_player_loses_as_soon_as_they_have_no_life_and_not_before() {
    const WAYS: [(&str, i32); 6] = [("Lightning Bolt", 3), ("Geistflame", 1), ("Bump in the Night", 3), ("Stensia Bloodhall", 2), ("an attack", 3), ("an attack against a lifelinker", 0)];
    let games = every("either player with 1 to 7 life and the other with 20: a Lightning Bolt, a Geistflame, a Bump in the Night, the 2 damage of a Stensia Bloodhall, 3 combat damage, or \
           3 combat damage as a lifelinker of theirs deals 3, with none to two Lightning Bolts at them waiting under it, their own or the other player's", |e| {
        let who = e.one(&BOTH);
        let foe = other(who);
        let mut life = e.number(1..=7) as i32;
        let (way, loses) = e.one(&WAYS);
        let under = if way == "Bump in the Night" { vec![] } else { (0..e.of(3)).map(|_| e.one(&BOTH)).collect::<Vec<_>>() };
        let mut g = Table::new(Step::PrecombatMain, foe);
        for p in BOTH { g.library("Forest", p, 5); }
        g.state.get_player_mut(who).life = life;
        let [dog, ghoul] = ["Thraben Purebloods", "Diregraf Ghoul"].map(|n| g.put(n, foe));
        let patrician = g.put("Markov Patrician", who);
        let hall = g.put("Stensia Bloodhall", foe);
        g.start();
        let how = format!("p{} at {life}, {way}, over {under:?}", who.0);
        let combat = way.starts_with("an attack");
        if combat {
            let linked = way != "an attack";
            let attackers = if linked { vec![dog, ghoul] } else { vec![dog] };
            let blocks = if linked { vec![(patrician, ghoul)] } else { vec![] };
            g.reach(Step::DeclareBlockers, &attackers, &blocks);
        }
        for &p in &under { g.play(p, "Lightning Bolt", &[Target::Player(who)]); }
        let height = g.state.stack.len();
        if combat {
            // The Bolts first, and then the damage.
            for i in 0..height {
                g.resolve_top();
                life -= 3;
                if life <= 0 {
                    assert!(g.over() && g.winner() == Some(foe), "{how}\n{}", g.log());
                    assert_eq!((g.life(who), g.state.stack.len()), (life, height - i - 1), "{how}");
                    return;
                }
                assert!(!g.over() && g.life(who) == life, "{how}\n{}", g.log());
            }
            g.pass();
            g.pass();
        } else {
            match way {
                "Stensia Bloodhall" => {
                    g.rich();
                    g.give_priority(foe);
                    g.act_on(foe, way, |a| matches!(a, Action::ActivateAbility { object_id, targets, .. } if *object_id == hall && targets.as_slice() == [Target::Player(who)]));
                    g.resolve_top();
                }
                _ => { g.play_through(foe, way, &[Target::Player(who)]); }
            }
        }
        // Damage of a lifelinker's and to its controller are one event: the
        // life lost and gained is counted before anything is checked.
        life -= loses;
        if life <= 0 {
            assert!(g.over() && g.winner() == Some(foe), "{how}\n{}", g.log());
            assert_eq!(g.life(who), life, "{how}");
            assert_eq!(g.state.stack.len(), if combat { 0 } else { height }, "{how}: nothing more resolves");
            return;
        }
        assert!(!g.over(), "{how}\n{}", g.log());
        assert_eq!(g.lives()[at(who)], life, "{how}\n{}", g.log());
        for _ in 0..if combat { 0 } else { height } {
            g.resolve_top();
            life -= 3;
            assert_eq!((g.over(), g.life(who)), (life <= 0, life), "{how}\n{}", g.log());
            if life <= 0 { assert_eq!(g.winner(), Some(foe)); return; }
        }
        assert_eq!(g.life(foe), 20, "{how}");
    });
    assert!(games > 100, "{games}");
}

// ---------------------------------------------------------------------------
// CR 704.5j: "If two or more legendary permanents with the same name are
// controlled by the same player, that player chooses one of them, and the rest
// are put into their owners' graveyards. This is called the 'legend rule.'"
// ---------------------------------------------------------------------------

/// Every legendary permanent of the pool, and another of its name that comes
/// to the same player by being cast, by being a token that copies it, or by
/// being taken from the other player; and Garruk, whose other face has another
/// name.
#[test]
fn every_second_legend_of_a_name_has_its_controller_keep_one_of_them() {
    let legends: Vec<Printed> = {
        let record: BTreeSet<String> = printed().into_iter().map(|c| c.name).collect();
        assert!(record.contains("Olivia Voldaren"));
        printed().into_iter().filter(|c| reg().card_data(reg().get_id_by_name(&c.name).unwrap()).unwrap().supertypes.contains(&Supertype::Legendary)).collect()
    };
    let names: Vec<&str> = legends.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Garruk Relentless", "Geist of Saint Traft", "Grimgrin, Corpse-Born", "Grimoire of the Dead", "Liliana of the Veil", "Mikaeus, the Lunarch", "Olivia Voldaren"]);
    every("each of the 7 legendary cards of the pool, one of either player's and one or none of the other's; a second one of its name cast by its controller, a token copy of it, or the \
           other player's taken with Traitorous Blood, where it is a creature without hexproof; a Garruk Relentless beside a Garruk, the Veil-Cursed; whichever is kept", |e| {
        let name = e.one(&names);
        let who = e.one(&BOTH);
        let foe = other(who);
        let creature = legends.iter().any(|c| c.name == name && c.is("Creature"));
        // The other player's Geist of Saint Traft has hexproof.
        let how = e.one(if name == "Geist of Saint Traft" { &["cast", "copied"][..] } else if creature { &["cast", "copied", "taken"][..] } else if name.starts_with("Garruk") { &["cast", "cast beside the other face"][..] } else { &["cast"][..] });
        let mut g = Table::new(Step::PrecombatMain, who);
        for p in BOTH { g.library("Forest", p, 5); }
        let settled = |g: &mut Table, p: PlayerId| {
            let id = g.put(name, p);
            if name.starts_with("Mikaeus") { g.state.add_counters(id, CounterType::PlusOnePlusOne, 2); }
            id
        };
        let first = settled(&mut g, who);
        if how == "cast beside the other face" { g.with(first, |o| o.is_transformed = true); }
        let theirs = (how == "taken" || e.yes()).then(|| settled(&mut g, foe));
        let anthem = g.put("Glorious Anthem", who); // so that a second Mikaeus for none lives
        g.start();
        let second = match how {
            "copied" => { g.play_through(who, "Cackling Counterpart", &[obj(first)]); *g.tokens().last().unwrap() }
            // Hexproof is no matter of its controller's own spell.
            "taken" => {
                let theirs = theirs.unwrap();
                g.play_through(who, "Traitorous Blood", &[obj(theirs)]);
                theirs
            }
            _ => {
                let card = g.play(who, name, &[]);
                if g.state.awaiting_action.is_some() { g.pay_x(2, 0); } // Mikaeus
                g.resolve_top();
                card
            }
        };
        let said = format!("{name} of p{}, {how}, one of the other player's {theirs:?}", who.0);
        if how == "cast beside the other face" {
            assert!(g.there(first) && g.there(second) && g.state.awaiting_action.is_none(), "{said}\n{}", g.log());
            assert_ne!(g.name(first), g.name(second));
            return;
        }
        // Nobody has priority until one is chosen, and it is their choice.
        assert!(g.state.awaiting_action.is_some(), "{said}\n{}", g.log());
        let (asked, _) = g.prompt();
        assert_eq!(asked, who, "{said}");
        assert!(g.there(first) && g.there(second), "{said}");
        let answers = g.answers();
        assert_eq!(answers.len(), 2, "{said}: {answers:?}");
        let keep = e.one(&[first, second]);
        g.choose(&obj(keep));
        let gone = if keep == first { second } else { first };
        assert!(g.there(keep) && !g.there(gone), "{said}: the one that was chosen is kept\n{}", g.log());
        let token = how == "copied" && gone == second;
        if !token {
            let owner = if how == "taken" && gone == second { foe } else { who };
            assert_eq!(g.zones().graveyard[at(owner)].last(), Some(&gone), "{said}: its owner's\n{}", g.log());
        }
        assert!(g.there(anthem));
        if let Some(t) = theirs.filter(|_| how != "taken") {
            assert!(g.there(t) && g.state.get_object(t).unwrap().controller == foe, "{said}: the other player's is alone\n{}", g.log());
        }
    });
}
