//! Ranges for the rules of `rules_in_force_17.rs`, `rules_in_force_17_2.rs` and
//! `rules_in_force_17_3.rs` again, for what those leave out: a creature an
//! attack or its damage names, a source that turns over under Spare from Evil,
//! whatever enters tapped however it comes, replacement effects that arrive or
//! leave with what they speak of, state-based actions in every step, the pools
//! between two combat damage steps, the turn's effects as the discard is made,
//! and a permanent that leaves and comes back within one resolution (CR 608.2k,
//! 609.7b, 610.2, 611.2b, 611.3a, 614.1d, 614.3, 614.4, 616.1, 701.3b, 701.8b,
//! 702.12b, 702.16b, 703.4n, 703.4q, 704.2, 704.5 of the Comprehensive Rules in
//! force, effective November 6, 2026). Every combination is played on the engine
//! as it ships, through its own game loop, and what must come of it is worked
//! out here from the rule.
mod common;
#[path = "common/every.rs"]
mod every;
#[path = "common/table.rs"]
mod table;
#[path = "common/meanwhile.rs"]
mod meanwhile;

use common::*;
use every::every;
use meanwhile::Meanwhile::*;
use mtg_engine::actions::{Action, ResolvedChoice, Target};
use mtg_engine::state::{AwaitingAction, ResolutionChoiceKind};
use mtg_engine::types::*;
use std::cell::RefCell;
use std::collections::BTreeSet;
use table::*;

const BOTH: [PlayerId; 2] = [P0, P1];

/// On to `step` with these attackers and blocks, whatever else is asked on the
/// way answered with the first answer there is.
fn on_to(g: &mut Table, step: Step, attackers: &[ObjectId], blocks: &[(ObjectId, ObjectId)]) {
    while g.state.step != step || g.state.awaiting_action.is_some() {
        if matches!(g.state.awaiting_action, Some(AwaitingAction::ResolutionChoice { .. })) { g.answer_somehow(); } else { g.onward(attackers, blocks); }
    }
}

// ---------------------------------------------------------------------------
// CR 608.2k: "If an ability's effect refers to a specific untargeted object
// that has been previously referred to by that ability's cost or trigger
// condition, it still affects that object even if the object has changed
// characteristics."
// ---------------------------------------------------------------------------

/// The abilities that give something to a creature for its attack or its
/// damage: Rakish Heir's "Whenever a Vampire you control deals combat damage to
/// a player, put a +1/+1 counter on it", Curse of Stalked Prey's "put a +1/+1
/// counter on that creature", and Trepanation Blade's "The creature gets +1/+0
/// until end of turn for each card revealed this way".
///
/// Whatever the creature is by then, no Vampire or no longer its player's, it
/// is the one; what is gone, or gone and back, is another object (CR 400.7) and
/// gets nothing, and no other creature gets it in its place.
#[test]
fn every_creature_an_attack_or_its_damage_names_gets_what_the_ability_gives() {
    every("a Rakish Heir, a Curse of Stalked Prey on the other player or a Trepanation Blade, either player's, and a Night Revelers, or a Villagers of Estwald made a Vampire, \
           that attacks for that player and is not blocked; as the ability waits its source goes or stays, and nothing is done, or the other player takes the creature, or either \
           player has it made a Vampire, given hexproof, exiled, returned to its owner's hand, exiled and returned to the battlefield, or, the Villagers, turned over", |e| {
        let who = e.one(&BOTH);
        let foe = other(who);
        let source = e.one(&["Rakish Heir", "Curse of Stalked Prey", "Trepanation Blade"]);
        let name = e.one(&["Night Revelers", "Villagers of Estwald"]);
        let human = name == "Villagers of Estwald";
        let mut g = Table::new(Step::PrecombatMain, who);
        let it = g.put(name, who);
        let by_stander = g.put("Stromkirk Patrol", who);
        let s = if source == "Trepanation Blade" { g.put_on(source, who, it) } else { g.put(source, who) };
        if source == "Curse of Stalked Prey" { g.with(s, |o| o.attached_to_player = Some(foe)); }
        let tools = BOTH.map(|p| g.tools(p));
        // Three cards down to a land.
        for card in ["Walking Corpse", "Giant Growth"] { g.library(card, foe, 1); }
        for p in BOTH { g.library("Forest", p, 12); }
        g.start();
        let mut size = (4, 4);
        if human { g.befalls(who, MadeAVampire, it, tools[at(who)]); size = (2, 3); }
        while g.state.stack.is_empty() { g.onward(&[it], &[]); }
        assert_eq!(g.triggers(), [(s, who)], "{source}\n{}", g.log());
        if e.yes() {
            g.play_through(foe, if source == "Rakish Heir" { "Lightning Bolt" } else { "Naturalize" }, &[obj(s)]);
            assert!(!g.there(s), "{}", g.log());
        }
        let mut may = vec![Nothing, Taken, MadeAVampire, Hexproof, Exiled, Returned, GoneAndBack];
        if human { may.push(TurnedOver); }
        let what = e.one(&may);
        let by = match what { Nothing => who, Taken => foe, _ => e.one(&BOTH) };
        g.befalls(by, what, it, tools[at(by)]);
        let patrol = g.pt(by_stander);
        let olivias = tools.map(|t| if g.there(t.olivia) { g.pt(t.olivia) } else { (0, 0) });
        g.resolve_top();
        assert!(g.state.stack.is_empty() && g.state.awaiting_action.is_none(), "{}", g.log());

        let how = format!("{source}, {name}, {what:?} by p{}\n{}", by.0, g.log());
        if what == TurnedOver { size = (4, 6); }
        if what == Hexproof { size = (size.0 + 1, size.1 + 1); }
        let counter = u32::from(source != "Trepanation Blade" && what.same_object());
        if counter == 1 { size = (size.0 + 1, size.1 + 1); }
        if source == "Trepanation Blade" && what.same_object() { size.0 += 3; }
        let zone = match what { Exiled => Zone::Exile, Returned => Zone::Hand, _ => Zone::Battlefield };
        assert_eq!(g.zone(it), Some(zone), "{how}");
        if zone == Zone::Battlefield { assert_eq!((g.pt(it), g.counters(it, CounterType::PlusOnePlusOne)), (size, counter), "{how}"); }
        assert_eq!(g.pt(by_stander), patrol, "{how}");
        assert_eq!(tools.map(|t| if g.there(t.olivia) { g.pt(t.olivia) } else { (0, 0) }), olivias, "{how}");
        // The cards are revealed and put into the graveyard whatever became of
        // the creature.
        if source == "Trepanation Blade" {
            let yard = g.zones().graveyard[at(foe)].iter().filter(|&&c| ["Walking Corpse", "Forest"].contains(&g.name(c).as_str())).count();
            assert_eq!(yard, 2, "{how}");
        }
    });
}

/// Undead Alchemist: "Whenever a creature card is put into an opponent's
/// graveyard from their library, exile that card and create a 2/2 black Zombie
/// creature token." The card is exiled from the graveyard it was put into and
/// from nowhere else: shuffled back into the library it is another object
/// (CR 400.7), and the Zombie is made all the same.
#[test]
fn every_creature_card_an_alchemist_sees_milled_is_the_one_it_exiles() {
    every("three cards of either player's milled by Dream Twist, cast by either player, each a creature card or not, with an Undead Alchemist of the other player's; with its \
           abilities on the stack one of the creature cards is shuffled back by Memory's Journey or exiled by Purify the Grave, or the Alchemist is exiled, or nothing is done", |e| {
        let who = e.one(&BOTH);
        let foe = other(who);
        let by = e.one(&BOTH);
        let mut g = Table::new(Step::PrecombatMain, by);
        let alchemist = g.put("Undead Alchemist", who);
        let creature: Vec<bool> = (0..3).map(|_| e.yes()).collect();
        let cards: Vec<ObjectId> = creature.iter().map(|&c| g.library(if c { "Grizzly Bears" } else { "Giant Growth" }, foe, 1)[0]).collect();
        for p in BOTH { g.library("Forest", p, 4); }
        g.start();
        g.play_through(by, "Dream Twist", &[Target::Player(foe)]);
        // Three alike may be asked an order of; any will do.
        g.answer_all();
        let bears: Vec<ObjectId> = cards.iter().zip(&creature).filter(|(_, &c)| c).map(|(&id, _)| id).collect();
        assert_eq!(g.triggers(), vec![(alchemist, who); bears.len()], "{}", g.log());
        let what = e.one(if bears.is_empty() { &["nothing", "Swords to Plowshares"][..] } else { &["nothing", "Swords to Plowshares", "Memory's Journey", "Purify the Grave"][..] });
        let mut gone = None;
        match what {
            "nothing" => {}
            "Swords to Plowshares" => { g.play_through(foe, what, &[obj(alchemist)]); }
            "Purify the Grave" => { let it = e.one(&bears); g.play_through(who, what, &[obj(it)]); gone = Some((it, Zone::Exile)); }
            _ => {
                let it = e.one(&bears);
                let journey = g.hand(what, foe);
                g.rich();
                g.give_priority(foe);
                g.act_on(foe, what, |a| matches!(a, Action::CastSpell { object_id, targets, .. } if *object_id == journey && targets.first() == Some(&Target::Player(foe))));
                while g.state.awaiting_action.is_some() { g.answer(ResolvedChoice::ChosenTargetSet(vec![obj(it)])); }
                g.resolve_top();
                gone = Some((it, Zone::Library));
            }
        }
        if let Some((it, to)) = gone { assert_eq!(g.zone(it), Some(to), "{}", g.log()); }
        g.resolve_to(0);
        for (&card, &c) in cards.iter().zip(&creature) {
            let to = match gone { Some((it, to)) if it == card => to, _ if c => Zone::Exile, _ => Zone::Graveyard };
            assert_eq!(g.zone(card), Some(to), "{creature:?}, {what}\n{}", g.log());
        }
        let zombies = g.tokens();
        assert_eq!(zombies.len(), bears.len(), "{creature:?}, {what}\n{}", g.log());
        assert!(zombies.iter().all(|&z| g.state.get_object(z).unwrap().controller == who), "{}", g.log());
    });
}

/// Disciple of Griselbrand, "{1}, Sacrifice a creature: You gain life equal to
/// the sacrificed creature's toughness": the creature its cost named, as it
/// last was on the battlefield (608.2h), whatever was done to what made it so
/// large since, and whether the Disciple is there or was the one sacrificed.
#[test]
fn every_creature_a_cost_has_sacrificed_is_spoken_of_as_it_last_was() {
    every("a Disciple of Griselbrand of either player's that sacrifices itself, a Villagers of Estwald with either face up, a Fortress Crab of the other player's taken by Traitorous \
           Blood or a Zombie token; with none or one Glorious Anthem of its controller's, the creature with a Holy Strength or none; as the ability waits the Anthem or the Disciple \
           is destroyed, the card is exiled from its graveyard, or nothing is done", |e| {
        let who = e.one(&BOTH);
        let foe = other(who);
        let which = e.one(&["Disciple of Griselbrand", "Villagers of Estwald", "Howlpack of Estwald", "Fortress Crab", "Zombie Token"]);
        let (anthem, strong) = (e.yes(), e.yes());
        let mut g = Table::new(Step::PrecombatMain, who);
        let disciple = g.put("Disciple of Griselbrand", who);
        for p in BOTH { g.library("Forest", p, 5); }
        let glorious = anthem.then(|| g.put("Glorious Anthem", who));
        let (mut it, base) = match which {
            "Disciple of Griselbrand" => (disciple, 1),
            "Villagers of Estwald" => (g.put(which, who), 3),
            "Howlpack of Estwald" => { let v = g.put("Villagers of Estwald", who); (g.with(v, |o| o.is_transformed = true), 6) }
            "Fortress Crab" => (g.put(which, foe), 6),
            _ => (disciple, 2),
        };
        g.start();
        if which == "Zombie Token" { g.play_through(who, "Moan of the Unhallowed", &[]); it = g.tokens()[0]; }
        if which == "Fortress Crab" { g.play_through(who, "Traitorous Blood", &[obj(it)]); }
        if strong { g.play_through(who, "Holy Strength", &[obj(it)]); }
        g.rich();
        let life = g.lives();
        g.act_on(who, "sacrifice", |a| matches!(a, Action::ActivateAbility { object_id, sacrifice, .. } if *object_id == disciple && *sacrifice == Some(it)));
        assert!(!g.there(it) && g.stack() == [On::Ability(disciple)], "{}", g.log());
        let mut may = vec!["nothing"];
        if anthem { may.push("the Anthem"); }
        if which != "Disciple of Griselbrand" { may.push("the Disciple"); }
        if which != "Zombie Token" { may.push("the card"); }
        let what = e.one(&may);
        match what {
            "the Anthem" => { g.play_through(foe, "Naturalize", &[obj(glorious.unwrap())]); }
            "the Disciple" => { g.play_through(foe, "Lightning Bolt", &[obj(disciple)]); }
            "the card" => { g.play_through(foe, "Purify the Grave", &[obj(it)]); assert_eq!(g.zone(it), Some(Zone::Exile)); }
            _ => {}
        }
        g.resolve_top();
        let gained = base + i32::from(anthem) + if strong { 2 } else { 0 };
        let mut after = life;
        after[at(who)] += gained;
        assert_eq!(g.lives(), after, "{which}, {what}\n{}", g.log());
    });
}

// ---------------------------------------------------------------------------
// CR 609.7b: "Some effects from resolved spells and abilities prevent or
// replace damage from sources with certain properties, such as a creature or a
// source of a particular color. When the source would deal damage, the
// 'shield' rechecks the source's properties. If the properties no longer
// match, the damage isn't prevented or replaced."
// ---------------------------------------------------------------------------

/// Spare from Evil, "Creatures you control gain protection from non-Human
/// creatures until end of turn", and a Werewolf whose two faces are a Human and
/// none: it turns over after the spell has resolved, by its own ability in the
/// upkeep, to either face, or by Moonmist once it is blocked, and its damage is
/// prevented if it is no Human as it deals it.
#[test]
fn every_spare_from_evil_asks_what_the_source_is_as_it_deals_damage() {
    let dealt = RefCell::new(BTreeSet::new());
    every("a Villagers of Estwald of either player's with either face up, after a turn of no spells or of two; it attacks and is blocked by a Fortress Crab, whose player casts \
           Spare from Evil in the upkeep with the ability that turns the Werewolf over on the stack or with none, in the main phase, once blocks are declared, after that, or not \
           at all; a Moonmist cast by either player or none once blocks are declared", |e| {
        let who = e.one(&BOTH);
        let foe = other(who);
        let (mut night, spells) = (e.yes(), e.one(&[0, 2]));
        #[derive(Clone, Copy, PartialEq, Debug)]
        enum When { Never, Upkeep, Main, BeforeMoonmist, AfterMoonmist }
        let when = e.one(&[When::Never, When::Upkeep, When::Main, When::BeforeMoonmist, When::AfterMoonmist]);
        let moonmist = e.one(&[None, Some(P0), Some(P1)]);
        let mut g = Table::new(Step::PostcombatMain, foe);
        let wolf = g.put("Villagers of Estwald", who);
        g.with(wolf, |o| o.is_transformed = night);
        let crab = g.put("Fortress Crab", foe);
        for p in BOTH { g.library("Forest", p, 5); }
        g.start();
        for _ in 0..spells { g.play_through(foe, "Think Twice", &[]); }
        g.reach(Step::Upkeep, &[], &[]);
        // "If no spells were cast last turn", "if a player cast two or more".
        let turns = night == (spells == 2);
        assert_eq!((g.state.active_player, g.triggers()), (who, vec![(wolf, who); usize::from(turns)]), "{}", g.log());
        if when == When::Upkeep { g.play_through(foe, "Spare from Evil", &[]); }
        g.resolve_to(0);
        night ^= turns;
        g.reach(Step::PrecombatMain, &[], &[]);
        if when == When::Main { g.play_through(foe, "Spare from Evil", &[]); }
        g.reach(Step::DeclareBlockers, &[wolf], &[(crab, wolf)]);
        if when == When::BeforeMoonmist { g.play_through(foe, "Spare from Evil", &[]); }
        if let Some(p) = moonmist { g.play_through(p, "Moonmist", &[]); night = true; }
        if when == When::AfterMoonmist { g.play_through(foe, "Spare from Evil", &[]); }
        assert_eq!(g.name(wolf), if night { "Howlpack of Estwald" } else { "Villagers of Estwald" }, "{}", g.log());
        g.reach(Step::CombatDamage, &[], &[]);
        let marked = |id: ObjectId| g.state.get_object(id).unwrap().damage_marked;
        let how = format!("night {night}, {when:?}, {moonmist:?}\n{}", g.log());
        let kept = when != When::Never && night;
        assert_eq!(marked(crab), if kept { 0 } else if night { 4 } else { 2 }, "{how}");
        // Moonmist prevents the Crab's damage, a Crab being no Werewolf.
        assert_eq!(marked(wolf), u32::from(moonmist.is_none()), "{how}");
        dealt.borrow_mut().insert((night, kept));
    });
    assert_eq!(*dealt.borrow(), BTreeSet::from([(false, false), (true, false), (true, true)]), "a Human's damage, and a Werewolf's dealt and not");
}

// ---------------------------------------------------------------------------
// CR 704.2: "State-based actions are checked throughout the game and are not
// controlled by any player."
// CR 704.3: "Whenever a player would get priority [...], the game checks for
// any of the listed conditions for state-based actions".
// CR 704.4: "Unlike triggered abilities, state-based actions pay no attention
// to what happens during the resolution of a spell or ability."
// CR 704.5a-d, 704.5f, 704.5g, 704.5i, 704.5j, 704.5m, 704.5n
// ---------------------------------------------------------------------------

/// What makes a state-based action of either player's things due.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Due {
    /// 704.5a: three damage to a player at 3 life.
    NoLife,
    /// 704.5b: a card drawn from a library with none.
    NoCard,
    /// 704.5d: a token returned to a hand.
    TokenAway,
    /// 704.5f: a 1/1 of a player with a Heartless Summoning loses its Anthem.
    NoToughness,
    /// 704.5g: three damage to a 2/2.
    Lethal,
    /// 704.5i: three damage to a Liliana of the Veil.
    NoLoyalty,
    /// 704.5j: a token copy of an Olivia Voldaren.
    TwoLegends,
    /// 704.5m, 704.5n: the creature an Aura and an Equipment are on is gone.
    NoHost,
}

/// Each state-based action that an instant of the pool can bring about, in each
/// step a player has priority in, in either player's turn and to either player:
/// nothing of it is done while the spell is on the stack, and all of it is
/// before anybody is asked anything after it has resolved.
#[test]
fn every_state_based_action_is_done_in_every_step_to_either_player() {
    use Due::*;
    every("a player with no life left, or who has drawn from no library, a token in a hand, a creature with no toughness, one with lethal damage, a planeswalker with no loyalty, two \
           legends of one name, and an Aura and an Equipment on a creature that has left, either player's, brought about by an instant cast in each step of either player's turn \
           in which players have priority", |e| {
        let active = e.one(&BOTH);
        let step = e.one(&STEPS);
        let due = e.one(&[NoLife, NoCard, TokenAway, NoToughness, Lethal, NoLoyalty, TwoLegends, NoHost]);
        let who = e.one(&BOTH);
        let foe = other(who);
        let mut g = Table::new(Step::Upkeep, active);
        // It attacks, for there to be a combat, and deals none.
        let attacker = g.put("Fortress Crab", active);
        g.put_on("Sensory Deprivation", active, attacker);
        let (mut it, mut more) = (attacker, vec![]);
        match due {
            NoLife => g.state.get_player_mut(who).life = 3,
            TokenAway => { let copied = g.put("Grizzly Bears", who); more.push(copied); }
            NoToughness => { g.put("Heartless Summoning", who); more.push(g.put("Glorious Anthem", who)); it = g.put("Vampire Interloper", who); }
            Lethal => it = g.put("Grizzly Bears", who),
            NoLoyalty => it = g.put("Liliana of the Veil", who),
            TwoLegends => it = g.put("Olivia Voldaren", who),
            NoHost => { it = g.put("Grizzly Bears", foe); more.push(g.put_on("Pacifism", who, it)); more.push(g.put_on("Mask of Avacyn", foe, it)); }
            NoCard => {}
        }
        for p in BOTH {
            // The active player has drawn one by the draw step.
            let drawn = usize::from(p == active && step != Step::Upkeep);
            g.library("Forest", p, if due == NoCard && p == who { drawn } else { 6 });
        }
        g.start();
        g.reach(step, &[attacker], &[]);
        assert_eq!((g.state.active_player, g.state.step), (active, step));
        if due == TokenAway {
            g.play_through(who, "Cackling Counterpart", &[obj(more[0])]);
            it = g.tokens()[0];
        }
        let how = format!("{due:?} of p{}, {step:?} of p{}", who.0, active.0);
        match due {
            NoLife => { g.play(foe, "Lightning Bolt", &[Target::Player(who)]); }
            NoCard => { g.play(who, "Think Twice", &[]); }
            TokenAway => { let t = g.play(foe, "Think Twice", &[]); g.play(foe, "Lost in the Mist", &[]); g.choose(&obj(t)); g.choose(&obj(it)); }
            NoToughness => { g.play(foe, "Naturalize", &[obj(more[0])]); }
            Lethal | NoLoyalty => { g.play(foe, "Lightning Bolt", &[obj(it)]); }
            TwoLegends => { g.play(who, "Cackling Counterpart", &[obj(it)]); }
            // The Mask gives hexproof, and the player it is of may aim at it.
            NoHost => { g.play(foe, "Swords to Plowshares", &[obj(it)]); }
        }
        assert!(!g.over() && g.there(it) && more.iter().all(|&m| g.there(m)), "{how}: before\n{}", g.log());
        g.resolve_top();
        match due {
            NoLife | NoCard => {
                assert!(g.over() && g.winner() == Some(foe), "{how}\n{}", g.log());
                return;
            }
            TokenAway => assert_eq!(g.state.get_object(it).map(|o| o.zone), None, "{how}: it is nowhere\n{}", g.log()),
            NoToughness | Lethal | NoLoyalty => assert_eq!(g.zone(it), Some(Zone::Graveyard), "{how}\n{}", g.log()),
            TwoLegends => {
                let copy = g.tokens()[0];
                let (asked, _) = g.prompt();
                assert_eq!(asked, who, "{how}: its controller chooses");
                g.choose(&obj(copy));
                assert_eq!((g.zone(it), g.there(copy)), (Some(Zone::Graveyard), true), "{how}\n{}", g.log());
            }
            NoHost => {
                assert_eq!((g.zone(it), g.zone(more[0]), g.zone(more[1])), (Some(Zone::Exile), Some(Zone::Graveyard), Some(Zone::Battlefield)), "{how}\n{}", g.log());
                assert_eq!(g.state.get_object(more[1]).unwrap().attached_to, None, "{how}");
            }
        }
        // And it goes on from there, in the step it was.
        assert_eq!((g.holder(), g.state.step), (active, step), "{how}\n{}", g.log());
    });
}

// ---------------------------------------------------------------------------
// CR 400.7: "An object that moves from one zone to another becomes a new object
// with no memory of, or relation to, its previous existence."
// CR 611.2b: a duration "for as long as" that has ended ends its effect.
// CR 701.3b, 704.5m, 704.5n: an Aura or an Equipment is on nothing once that
// has left.
// ---------------------------------------------------------------------------

/// Mirror-Mad Phantasm, shuffled into its owner's library and put onto the
/// battlefield from there within one resolution, so that nothing is checked in
/// between: what comes back is a new object, on which nothing of what was done
/// to the first is, whoever has controlled it.
#[test]
fn every_phantasm_shuffled_away_and_found_again_has_nothing_of_what_it_had() {
    let printed = printed();
    let auras: Vec<&str> = printed.iter().filter(|c| c.lines.iter().any(|l| l == "Enchant creature")).map(|c| c.name.as_str()).collect();
    let equipment: Vec<&str> = printed.iter().filter(|c| c.subtypes.iter().any(|s| s == "Equipment")).map(|c| c.name.as_str()).collect();
    assert_eq!((auras.len(), equipment.len()), (13, 11), "{auras:?} {equipment:?}");
    let on: Vec<&str> = auras.iter().chain(&equipment).copied().collect();
    every("a Mirror-Mad Phantasm of either player's, theirs or taken by the other with Olivia Voldaren or Traitorous Blood, with each of the 13 Auras and 11 Equipment of the pool \
           that go on a creature on it, either player's, and a Giant Growth, a Spare from Evil, 1 damage or a +1/+1 counter and tapped, or none of these; its ability activated by \
           its controller", |e| {
        let owner = e.one(&BOTH);
        let foe = other(owner);
        let taken = e.one(&["", "Olivia Voldaren", "Traitorous Blood"]);
        let has = if taken.is_empty() { owner } else { foe };
        let name = e.one(&on);
        let whose = e.one(&BOTH);
        let done = e.one(&["", "Giant Growth", "Spare from Evil", "damage", "a counter"]);
        let mut g = Table::new(Step::PrecombatMain, has);
        // Four for each player, and it lives whatever is on it.
        for p in BOTH { for _ in 0..4 { g.put("Glorious Anthem", p); } g.library("Forest", p, 6); }
        let it = g.put("Mirror-Mad Phantasm", owner);
        let olivia = g.put("Olivia Voldaren", foe);
        let equipped = g.put_on(name, whose, it);
        if done == "a counter" { g.state.add_counters(it, CounterType::PlusOnePlusOne, 1); g.with(it, |o| o.tapped = true); }
        g.start();
        // The Mask's hexproof is in the way of the other player's.
        if name == "Mask of Avacyn" && !taken.is_empty() { g.with(equipped, |o| o.attached_to = None); }
        match taken {
            "Olivia Voldaren" => for index in 0..2 { g.rich(); g.activate(foe, olivia, index, &[obj(it)]); g.resolve_top(); },
            "Traitorous Blood" => { g.play_through(foe, taken, &[obj(it)]); }
            _ => {}
        }
        g.with(equipped, |o| o.attached_to = Some(it));
        assert_eq!(g.state.get_object(it).unwrap().controller, has, "{}", g.log());
        match done {
            "Giant Growth" => { g.play_through(has, done, &[obj(it)]); }
            "Spare from Evil" => { g.play_through(has, done, &[]); }
            "damage" => { g.play_through(has, "Geistflame", &[obj(it)]); }
            _ => {}
        }
        let how = format!("p{}'s, {taken:?}, {name} of p{}, {done:?}", owner.0, whose.0);
        assert!(g.there(it) && g.state.get_object(equipped).unwrap().attached_to == Some(it), "{how}\n{}", g.log());
        g.rich();
        g.activate(has, it, 0, &[]);
        g.resolve_top();
        g.holder();
        let o = g.state.get_object(it).unwrap().clone();
        assert_eq!((o.zone, o.controller, o.damage_marked, o.tapped, o.regeneration_shields), (Zone::Battlefield, owner, 0, false, 0), "{how}\n{}", g.log());
        assert_eq!((g.pt(it), g.counters(it, CounterType::PlusOnePlusOne)), ((9, 5), 0), "{how}\n{}", g.log());
        const KEYWORDS: [Keyword; 13] = [Keyword::Flying, Keyword::FirstStrike, Keyword::DoubleStrike, Keyword::Trample, Keyword::Lifelink, Keyword::Vigilance,
            Keyword::Haste, Keyword::Defender, Keyword::Hexproof, Keyword::Menace, Keyword::Indestructible, Keyword::Deathtouch, Keyword::Intimidate];
        assert_eq!(KEYWORDS.into_iter().filter(|&k| g.state.has_keyword(it, k, reg())).collect::<Vec<_>>(), [Keyword::Flying], "{how}\n{}", g.log());
        assert!(!g.state.has_subtype(it, "Vampire", reg()), "{how}");
        // An Aura on nothing is put into its owner's graveyard, and an
        // Equipment stays there, on nothing.
        let on_what = g.state.get_object(equipped).unwrap();
        let expected = if auras.contains(&name) { Zone::Graveyard } else { Zone::Battlefield };
        assert_eq!((on_what.zone, on_what.attached_to, on_what.controller), (expected, None, whose), "{how}\n{}", g.log());
        // No longer protected, it can be aimed at by a creature that is no Human.
        g.rich();
        g.activate(foe, olivia, 0, &[obj(it)]);
        g.resolve_top();
        assert_eq!(g.state.get_object(it).unwrap().damage_marked, 1, "{how}\n{}", g.log());
        // Nor is it given back or taken as the turn ends.
        g.reach(Step::Upkeep, &[], &[]);
        assert_eq!(g.state.get_object(it).unwrap().controller, owner, "{how}\n{}", g.log());
    });
}

// ---------------------------------------------------------------------------
// CR 701.8b: "The only ways a permanent can be destroyed are as a result of an
// effect that uses the word 'destroy' or as a result of the state-based actions
// that check for lethal damage [...] or damage from a source with deathtouch
// [...]. If a permanent is put into its owner's graveyard for any other reason,
// it hasn't been 'destroyed.'"
// CR 704.5j: the legend rule puts the rest into their owners' graveyards.
// ---------------------------------------------------------------------------

/// A legend with a regeneration shield that its controller does not keep goes
/// to its owner's graveyard, the shield being for a destruction; the shield of
/// one that is kept is there still, and answers for a destruction after it.
#[test]
fn every_shield_of_a_legend_is_no_help_against_the_legend_rule() {
    every("a Geist of Saint Traft, a Grimgrin, Corpse-Born, a Mikaeus, the Lunarch and an Olivia Voldaren of either player's, with a Skeletal Grimace whose ability has been used \
           none to two times; a second one cast by its controller or a token copy of it; each of the two kept, and then 13 damage to each creature", |e| {
        let who = e.one(&BOTH);
        let name = e.one(&["Geist of Saint Traft", "Grimgrin, Corpse-Born", "Mikaeus, the Lunarch", "Olivia Voldaren"]);
        let (times, token, keep_first) = (e.of(3), e.yes(), e.yes());
        let mut g = Table::new(Step::PrecombatMain, who);
        g.put("Glorious Anthem", who); // a Mikaeus lives
        let it = g.put(name, who);
        let grimace = g.put_on("Skeletal Grimace", who, it);
        for p in BOTH { g.library("Forest", p, 5); }
        g.start();
        for _ in 0..times {
            g.rich();
            g.act_on(who, "regenerate", |a| matches!(a, Action::ActivateAbility { object_id, source_card_id, .. }
                if *object_id == it && *source_card_id == reg().get_id_by_name("Skeletal Grimace")));
            g.resolve_top();
        }
        let second = if token { g.play_through(who, "Cackling Counterpart", &[obj(it)]); g.tokens()[0] } else {
            let card = g.play(who, name, &[]);
            while g.state.awaiting_action.is_some() { g.pay_x(1, 0); }
            g.resolve_top();
            card
        };
        let how = format!("{name} of p{}, {times} shields, token {token}, the first kept {keep_first}", who.0);
        let (asked, ResolutionChoiceKind::ChooseTarget { .. }) = g.prompt() else { panic!("{how}: {:?}", g.prompt()) };
        assert_eq!(asked, who, "{how}");
        g.choose(&obj(if keep_first { it } else { second }));
        if !keep_first {
            assert_eq!((g.zone(it), g.zone(grimace), g.there(second)), (Some(Zone::Graveyard), Some(Zone::Graveyard), true), "{how}\n{}", g.log());
            return;
        }
        assert!(g.there(it) && !g.there(second), "{how}\n{}", g.log());
        if token { assert!(g.state.get_object(second).is_none(), "{how}"); } else { assert_eq!(g.zone(second), Some(Zone::Graveyard), "{how}"); }
        g.resolve_to(0);
        g.play_through(who, "Blasphemous Act", &[]);
        assert_eq!(g.there(it), times > 0, "{how}: 13 damage\n{}", g.log());
    });
}

// ---------------------------------------------------------------------------
// CR 702.16b: "A permanent or player with protection can't be targeted by
// spells with the stated quality and can't be targeted by abilities from a
// source with the stated quality."
// ---------------------------------------------------------------------------

/// An Evil Twin's "Destroy target creature with the same name as this
/// creature", which the range of `rules_in_force_17_2.rs` over such abilities
/// leaves out: the Twin is what it copied, and what it has been made besides, to
/// the protection of the one it copied and to its own. One that Grimoire of the
/// Dead put there is a Zombie, from which an Elite Inquisitor and a Grave
/// Bramble have protection.
#[test]
fn every_evil_twin_is_aimed_at_its_likeness_unless_that_is_protected_from_what_it_is() {
    every("an Evil Twin of either player's that was cast, or was put onto the battlefield by a Grimoire of the Dead, as a copy of an Elite Inquisitor, a Grave Bramble, a Diregraf \
           Ghoul, a Markov Patrician or a Villagers of Estwald, of which each player has one; the Twin made a Vampire by the other player where it can be, or not; a Spare from Evil \
           cast by either player or none", |e| {
        let who = e.one(&BOTH);
        let foe = other(who);
        let (name, types) = e.one(&[("Elite Inquisitor", "Human"), ("Grave Bramble", "Plant"), ("Diregraf Ghoul", "Zombie"), ("Markov Patrician", "Vampire"), ("Villagers of Estwald", "Human")]);
        let raised = e.yes();
        // Olivia Voldaren is a Vampire, which cannot aim at an Inquisitor.
        let made = name != "Elite Inquisitor" && e.yes();
        let spared = e.one(&[None, Some(P0), Some(P1)]);
        let mut g = Table::new(Step::PrecombatMain, who);
        let mut all: Vec<(ObjectId, PlayerId)> = BOTH.map(|p| (g.put(name, p), p)).to_vec();
        let others = BOTH.map(|p| g.put("Thraben Purebloods", p));
        let olivia = g.put("Olivia Voldaren", foe);
        for p in BOTH { for _ in 0..2 { g.put("Glorious Anthem", p); } g.library("Forest", p, 5); }
        let grimoire = g.put("Grimoire of the Dead", who);
        g.state.add_counters(grimoire, CounterType::Study, 3);
        let twin = if raised { g.graveyard("Evil Twin", foe) } else { g.hand("Evil Twin", who) };
        g.start();
        g.rich();
        if raised { g.activate(who, grimoire, 1, &[]); } else { g.cast(who, twin, &[]); }
        g.resolve_top();
        g.choose(&obj(all[0].0));
        assert_eq!((g.name(twin).as_str(), g.state.get_object(twin).unwrap().controller), (name, who), "{}", g.log());
        g.with(twin, |o| { o.summoning_sick = false; o.tapped = false; });
        all.push((twin, who));
        if made { g.rich(); g.activate(foe, olivia, 0, &[obj(twin)]); g.resolve_top(); }
        if let Some(p) = spared { g.play_through(p, "Spare from Evil", &[]); }
        g.rich();
        g.give_priority(who);
        let destroys = |a: &Action| matches!(a, Action::ActivateAbility { object_id, source_card_id, .. }
            if *object_id == twin && *source_card_id == reg().get_id_by_name("Evil Twin"));
        let offered: BTreeSet<ObjectId> = g.legal().actions.iter().filter(|a| destroys(a)).filter_map(|a| match a {
            Action::ActivateAbility { targets, .. } => match targets.as_slice() { [Target::Object(t)] => Some(*t), _ => None }, _ => None }).collect();
        // "Protection from Vampires, from Werewolves, and from Zombies", and
        // "protection from Zombies": all of that name have it, itself too.
        let shy = raised && ["Elite Inquisitor", "Grave Bramble"].contains(&name);
        let expected: BTreeSet<ObjectId> = all.iter().filter(|(_, p)| !shy && !(spared == Some(*p) && types != "Human")).map(|&(id, _)| id).collect();
        let how = format!("a {name} of p{}, raised {raised}, made a Vampire {made}, spared {spared:?}\n{}", who.0, g.log());
        assert_eq!(offered, expected, "{how}");
        assert!(others.iter().all(|o| !offered.contains(o)), "{how}");
        // Each it is not offered at is refused, and each it is dies of it.
        for (id, _) in all {
            let way = |targets: Vec<Target>| Action::ActivateAbility { object_id: twin, ability_index: 0, targets, tap_plan: vec![], sacrifice: None,
                x_value: None, source_card_id: reg().get_id_by_name("Evil Twin") };
            if !expected.contains(&id) {
                let after = g.refused(who, &way(vec![obj(id)]));
                assert!(after.state.stack.is_empty() && !after.state.get_object(twin).unwrap().tapped, "{how}");
                continue;
            }
            let mut g = g.clone();
            g.act_on(who, "destroy", |a| destroys(a) && matches!(a, Action::ActivateAbility { targets, .. } if targets.as_slice() == [obj(id)]));
            g.resolve_top();
            assert_eq!(g.zone(id), Some(Zone::Graveyard), "{how}");
        }
    });
}

// ---------------------------------------------------------------------------
// CR 611.3a: a static ability's effect "applies at any given moment to whatever
// its text indicates."
// ---------------------------------------------------------------------------

/// Instigator Gang's "Attacking creatures you control get +1/+0" and Wildblood
/// Pack's +3/+0: of its controller's, each creature that is attacking, itself
/// too, from the declaration to the end of combat, and no other.
#[test]
fn every_attacking_creature_of_a_gangs_controller_and_no_other_has_what_the_gang_gives() {
    every("an Instigator Gang of either player's with either face up, in either player's turn; each set of it and two Fortress Crabs attacks, or two Crabs of the other player's; one of \
           the attackers blocked or none; once attackers or blockers are declared the Gang is exiled or turned over by Moonmist, or a second one enters under either player by \
           Cackling Counterpart, or nothing is done", |e| {
        let who = e.one(&BOTH);
        let mut night = e.yes();
        let its_turn = e.yes();
        let active = if its_turn { who } else { other(who) };
        let defender = other(active);
        let mut g = Table::new(Step::PrecombatMain, active);
        let gang = g.put("Instigator Gang", who);
        g.with(gang, |o| o.is_transformed = night);
        let crabs = BOTH.map(|p| [g.put("Fortress Crab", p), g.put("Fortress Crab", p)]);
        for p in BOTH { g.library("Forest", p, 5); g.state.get_player_mut(p).life = 100; }
        g.start();
        let mut may = crabs[at(active)].to_vec();
        if its_turn { may.push(gang); }
        let attackers = e.some(&may);
        let when = if attackers.is_empty() { Step::BeginCombat } else { e.one(&[Step::DeclareAttackers, Step::DeclareBlockers]) };
        let what = e.one(&["nothing", "Swords to Plowshares", "Moonmist", "Cackling Counterpart"]);
        // A Gang that is exiled first and attacks alone cannot be blocked.
        let blockable = attackers.first().is_some_and(|&a| a != gang || what != "Swords to Plowshares" || when != Step::DeclareAttackers);
        let blocks: Vec<(ObjectId, ObjectId)> = if blockable && e.yes() { vec![(crabs[at(defender)][0], attackers[0])] } else { vec![] };
        let mut there = true;
        let mut copy = None;
        let how = format!("the Gang of p{}, p{}'s turn, {} attack, {what} in {when:?}", who.0, active.0, attackers.len());
        // Every step of the combat, and the one after it.
        for step in [Step::PrecombatMain, Step::BeginCombat, Step::DeclareAttackers, Step::DeclareBlockers, Step::CombatDamage, Step::EndCombat, Step::PostcombatMain] {
            if attackers.is_empty() && [Step::DeclareBlockers, Step::CombatDamage].contains(&step) { continue; } // 508.8
            on_to(&mut g, step, &attackers, &blocks);
            let is = |g: &Table, night: bool, there: bool, copy: Option<ObjectId>| {
                let attacking = ![Step::PrecombatMain, Step::BeginCombat, Step::PostcombatMain].contains(&step);
                // A copy of a Pack that is a token has the face that is up.
                let gives = |up: bool| if up { 3 } else { 1 };
                let bonus = if there { gives(night) } else { 0 } + if copy.is_some() { gives(night) } else { 0 };
                let mine = |id: &ObjectId| attacking && attackers.contains(id) && g.there(*id) && its_turn;
                for id in crabs.iter().flatten() {
                    assert_eq!(g.pt(*id).0, 1 + if mine(id) { bonus } else { 0 }, "{how}, {step:?}: a Crab\n{}", g.log());
                }
                if there { assert_eq!(g.pt(gang).0, if night { 5 } else { 2 } + if mine(&gang) { bonus } else { 0 }, "{how}, {step:?}: the Gang\n{}", g.log()); }
                if let Some(c) = copy { assert_eq!(g.pt(c).0, if night { 5 } else { 2 }, "{how}, {step:?}: its copy\n{}", g.log()); }
            };
            if step == Step::CombatDamage {
                // The Gang may die of a block, or a Crab of the Pack.
                there &= g.there(gang);
            }
            is(&g, night, there, copy);
            if step == when {
                match what {
                    "Swords to Plowshares" => { g.play_through(who, what, &[obj(gang)]); there = false; }
                    "Moonmist" => { g.play_through(who, what, &[]); night = true; }
                    "Cackling Counterpart" => { g.play_through(who, what, &[obj(gang)]); copy = Some(g.tokens()[0]); }
                    _ => {}
                }
                is(&g, night, there, copy);
            }
        }
    });
}

// ---------------------------------------------------------------------------
// CR 614.3: "There are no special restrictions on casting a spell or activating
// an ability that generates a replacement effect. Such effects last until
// they're used up or their duration has expired."
// CR 614.8, 701.19a: "The next time [permanent] would be destroyed this turn,
// instead remove all damage marked on it and its controller taps it."
// ---------------------------------------------------------------------------

/// A regeneration shield is on its creature and on no other from when it is
/// made to the end of the turn, whatever becomes of what made it, of the
/// creature and of who controls it, in whichever step the destruction comes;
/// each answers for one. What is gone and back is another object and has none.
#[test]
fn every_shield_is_on_its_creature_until_it_is_used_or_the_turn_ends() {
    const THEN: [Step; 7] = [Step::PrecombatMain, Step::BeginCombat, Step::DeclareAttackers, Step::EndCombat, Step::PostcombatMain, Step::EndStep, Step::Upkeep];
    every("a Villagers of Estwald or a Fortress Crab of either player's with one or two regeneration shields of a Skeletal Grimace, made in either player's main phase; then nothing is \
           done, or the Grimace is destroyed, or the other player takes the creature with Olivia Voldaren, or either player has it made a Vampire, given hexproof, exiled and returned \
           to the battlefield, or, the Villagers, turned over; and in that step, or in each later step of a turn without an attack, or in the next turn's upkeep, three Doom Blades \
           at it, one after another", |e| {
        let (whose, active) = (e.one(&BOTH), e.one(&BOTH));
        let foe = other(whose);
        let name = e.one(&["Villagers of Estwald", "Fortress Crab"]);
        let mut shields = 1 + e.of(2);
        let mut g = Table::new(Step::PrecombatMain, active);
        let it = g.put(name, whose);
        let grimace = g.put_on("Skeletal Grimace", whose, it);
        let tools = BOTH.map(|p| g.tools(p));
        for p in BOTH { g.library("Forest", p, 6); }
        g.start();
        for _ in 0..shields {
            g.rich();
            g.give_priority(whose);
            g.act_on(whose, "regenerate", |a| matches!(a, Action::ActivateAbility { object_id, .. } if *object_id == it));
            g.resolve_top();
        }
        // None: the Grimace is destroyed.
        let mut may = vec![None, Some(Nothing), Some(Taken), Some(MadeAVampire), Some(Hexproof), Some(GoneAndBack)];
        if name == "Villagers of Estwald" { may.push(Some(TurnedOver)); }
        let what = e.one(&may);
        match what {
            None => { g.play_through(foe, "Naturalize", &[obj(grimace)]); assert!(!g.there(grimace), "{}", g.log()); }
            Some(what) => {
                let by = if [Nothing, Taken].contains(&what) { foe } else { e.one(&BOTH) };
                g.befalls(by, what, it, tools[at(by)]);
            }
        }
        let step = e.one(&THEN);
        g.reach(step, &[], &[]);
        if what == Some(GoneAndBack) || step == Step::Upkeep { shields = 0; }
        let how = format!("{name} of p{}, p{}'s turn, {shields} left, {what:?}, {step:?}", whose.0, active.0);
        for _ in 0..3 {
            // Its own controller's, whom its hexproof does not stop.
            let now = g.state.get_object(it).unwrap().controller;
            g.play_through(now, "Doom Blade", &[obj(it)]);
            assert_eq!(g.there(it), shields > 0, "{how}\n{}", g.log());
            if shields == 0 { assert_eq!(g.zone(it), Some(Zone::Graveyard), "{how}"); return; }
            shields -= 1;
            let o = g.state.get_object(it).unwrap();
            assert_eq!((o.controller, o.tapped, o.damage_marked), (now, true, 0), "{how}\n{}", g.log());
        }
        panic!("{how}: spared three times\n{}", g.log());
    });
}

// ---------------------------------------------------------------------------
// CR 702.12b: "A permanent with indestructible can't be destroyed. Such
// permanents aren't destroyed by lethal damage, and they ignore the state-based
// action that checks for lethal damage (see rule 704.5g)."
// CR 704.5g-h: lethal damage; damage "by a source with deathtouch since the last
// time state-based actions were checked".
// ---------------------------------------------------------------------------

/// Each creature of the pool that is indestructible, for as long as it is: a
/// Creepy Doll always, a Manor Gargoyle "as long as it has defender", an
/// Angelic Overseer "as long as you control a Human". The damage it lived
/// through is on it still when it stops being, and kills it then; the one point
/// of a deathtouch source's, asked about once, does not.
#[test]
fn every_indestructible_creature_is_not_destroyed_as_long_as_it_is_and_no_longer() {
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Harm { Blade, Bolts, Rats, Act }
    every("a Creepy Doll, a Manor Gargoyle or an Angelic Overseer beside a Villagers of Estwald, either player's; a Doom Blade at it, two Lightning Bolts, a fight with a Typhoid Rats or \
           13 damage to each creature; and, before that or after it or not at all, the Gargoyle loses defender, or the Villagers are exiled, turned over or taken by the other player", |e| {
        let who = e.one(&BOTH);
        let foe = other(who);
        let (name, toughness) = e.one(&[("Creepy Doll", 1), ("Manor Gargoyle", 4), ("Angelic Overseer", 3)]);
        let mut g = Table::new(Step::PrecombatMain, who);
        let it = g.put(name, who);
        let rats = g.put("Typhoid Rats", foe);
        let human = (name == "Angelic Overseer").then(|| g.put("Villagers of Estwald", who));
        let olivia = g.put("Olivia Voldaren", foe);
        for p in BOTH { g.library("Forest", p, 5); }
        g.start();
        let harm = e.one(&[Harm::Blade, Harm::Bolts, Harm::Rats, Harm::Act]);
        let stops = match name { "Creepy Doll" => None, _ => e.one(&[None, Some(true), Some(false)]) };
        let how_it_stops = if human.is_some() && stops.is_some() { e.one(&[Exiled, TurnedOver, Taken]) } else { Nothing };
        let (mut indestructible, mut damage, mut there) = (true, 0, true);
        let how = format!("{name} of p{}, {harm:?}, first it stops: {stops:?} {how_it_stops:?}", who.0);
        for turn in 0..2 {
            // Whether this is when it stops, and not when it is harmed.
            if stops == Some(turn == 0) {
                if !there || human.is_some_and(|h| !g.there(h)) { continue; }
                match human {
                    Some(h) => g.befalls(foe, how_it_stops, h, meanwhile::Tools { olivia, hunter: olivia }),
                    None => { g.rich(); g.activate(who, it, 0, &[]); g.resolve_top(); }
                }
                indestructible = false;
                there &= damage < toughness;
            } else if stops.is_some() || turn == 0 {
                match harm {
                    Harm::Blade => { g.play_through(who, "Doom Blade", &[obj(it)]); there &= indestructible; }
                    Harm::Bolts => for _ in 0..2 {
                        if !there { break; }
                        g.play_through(who, "Lightning Bolt", &[obj(it)]);
                        damage += 3;
                        there &= indestructible || damage < toughness;
                    },
                    Harm::Rats => { g.prey_upon(who, it, rats); g.resolve_top(); damage += 1; there &= indestructible; }
                    Harm::Act => {
                        g.play_through(who, "Blasphemous Act", &[]);
                        damage += 13;
                        // The Human dies of it, and at the next check there is
                        // none (704.3).
                        indestructible &= human.is_none();
                        there &= indestructible;
                    }
                }
            }
            g.resolve_to(0);
            assert_eq!(g.zone(it), Some(if there { Zone::Battlefield } else { Zone::Graveyard }), "{how}\n{}", g.log());
            if there {
                let o = g.state.get_object(it).unwrap();
                assert_eq!((i32::try_from(o.damage_marked).unwrap(), o.tapped), (damage, false), "{how}\n{}", g.log());
            }
        }
    });
}

/// Each source of the pool with deathtouch: whatever its one or two points of
/// damage are dealt to in a fight, or in combat from either side, is destroyed,
/// if it has a shield regenerated, and that once though the damage was lethal
/// besides; and where the damage is prevented there is nothing to be destroyed
/// for.
#[test]
fn every_deathtouch_destroys_whatever_it_damages() {
    every("a Typhoid Rats, an Ambush Viper, a Bitterheart Witch or a black Wolf of Garruk, the Veil-Cursed's, either player's, that attacks and is blocked by, blocks, or fights in either \
           player's turn a Fortress Crab, a Night Revelers or a Grizzly Bears of the other player's, with none, one or two regeneration shields; in combat, with a Ghostly Possession on \
           it or none", |e| {
        let who = e.one(&BOTH);
        let foe = other(who);
        let name = e.one(&["Typhoid Rats", "Ambush Viper", "Bitterheart Witch", "a black Wolf"]);
        let prey = e.one(&["Fortress Crab", "Night Revelers", "Grizzly Bears"]);
        let shields = e.of(3);
        let (fights, active) = (e.yes(), e.one(&BOTH));
        let possessed = !fights && e.yes();
        let mut g = Table::new(Step::PrecombatMain, active);
        let garruk = (name == "a black Wolf").then(|| { let k = g.put("Garruk Relentless", who); g.with(k, |o| o.is_transformed = true) });
        let mut it = if garruk.is_none() { g.put(name, who) } else { ObjectId(0) };
        let its = g.put(prey, foe);
        g.put_on("Skeletal Grimace", foe, its);
        for p in BOTH { g.library("Forest", p, 6); }
        g.start();
        if let Some(k) = garruk {
            // In his controller's own main phase, and then on to the turn it is to be.
            while g.state.active_player != who || g.state.step != Step::PrecombatMain { g.onward(&[], &[]); }
            g.activate(who, k, 10, &[]);
            g.resolve_top();
            it = g.tokens()[0];
            g.onward(&[], &[]);
            while g.state.active_player != active || g.state.step != Step::PrecombatMain || g.state.get_object(it).unwrap().summoning_sick && active == who { g.onward(&[], &[]); }
        }
        if possessed { g.put_on("Ghostly Possession", who, it); }
        for _ in 0..shields {
            g.rich();
            g.give_priority(foe);
            g.act_on(foe, "regenerate", |a| matches!(a, Action::ActivateAbility { object_id, .. } if *object_id == its));
            g.resolve_top();
        }
        if fights {
            let (mine, theirs) = if active == who { (it, its) } else { (its, it) };
            g.prey_upon(active, mine, theirs);
            g.resolve_top();
        } else {
            let (attacker, blocker) = if active == who { (it, its) } else { (its, it) };
            // A flier the Crab cannot block (702.9b).
            if possessed && active == who {
                g.reach(Step::DeclareBlockers, &[it], &[]);
                g.reach(Step::CombatDamage, &[], &[]);
                assert_eq!((g.life(foe), g.state.get_object(its).unwrap().damage_marked), (20, 0), "{}", g.log());
                return;
            }
            // The Witch asks whom her Curse is to go to as she dies.
            on_to(&mut g, Step::CombatDamage, &[attacker], &[(blocker, attacker)]);
        }
        let how = format!("{name} of p{}, a {prey}, {shields} shields, fights {fights}, p{}'s turn, possessed {possessed}\n{}", who.0, active.0, g.log());
        let o = g.state.get_object(its).unwrap();
        // The Bears' two shields are two destructions' worth, and this is one.
        let there = possessed || shields > 0;
        assert_eq!((o.zone, o.damage_marked), (if there { Zone::Battlefield } else { Zone::Graveyard }, 0), "{how}");
        if there {
            assert_eq!(o.regeneration_shields as usize, shields - usize::from(!possessed), "{how}");
            assert_eq!(o.tapped, !possessed || active == foe, "{how}");
        }
    });
}

// ---------------------------------------------------------------------------
// CR 616.1: "If two or more replacement and/or prevention effects are attempting
// to modify the way an event affects an object or player, the affected object's
// controller [...] chooses one to apply, following the steps listed below."
// CR 616.1c: effects that make an object a copy as it enters come before others.
// CR 616.1f: "Once the chosen effect has been applied, this process is repeated
// (taking into account only replacement or prevention effects that would now be
// applicable) until there are no more left to apply."
// ---------------------------------------------------------------------------

/// Essence of the Wild, "Creatures you control enter as a copy of this
/// creature", and its rulings: "If you control more than one Essence of the
/// Wild, creatures you control will enter as a copy of the one whose copy effect
/// you apply last", and "Other 'enters' replacement abilities printed on the
/// creature entering won't be applied because the creature will already be
/// Essence of the Wild at that point".
///
/// Where the two are alike there is nothing to choose; where one is an Evil
/// Twin, with the Twin's ability besides, the creature's controller is asked,
/// before it is there.
#[test]
fn every_creature_enters_as_the_essence_its_controller_applies_last_and_as_nothing_else() {
    // The Twin asks what it is to be a copy of besides.
    let cards: Vec<Printed> = printed().into_iter().filter(|c| c.is("Creature") && c.name != "Evil Twin").collect();
    every(&format!("each of the {} creature cards of the pool but Evil Twin, cast by either player who has a Dearly Departed in their graveyard and an Essence of the Wild, two of them, or one and \\
           an Evil Twin that is a copy of one, whichever of those two they choose, or while only the other player has one", cards.len()), |e| {
        let card = e.one(&cards);
        let who = e.one(&BOTH);
        let foe = other(who);
        #[derive(Clone, Copy, PartialEq, Debug)]
        enum Has { OnlyTheFoe, One, TwoAlike, TwoUnlike }
        let has = e.one(&[Has::OnlyTheFoe, Has::One, Has::TwoAlike, Has::TwoUnlike]);
        let mut g = Table::new(Step::PrecombatMain, who);
        let theirs = g.put("Essence of the Wild", foe);
        let twin = (has == Has::TwoUnlike).then(|| enters_as_copy_of(&mut g.state, reg(), "Evil Twin", who, Some(theirs)));
        let own: Vec<ObjectId> = (0..match has { Has::OnlyTheFoe => 0, Has::TwoAlike => 2, _ => 1 }).map(|_| g.put("Essence of the Wild", who)).collect();
        // What an additional cost exiles, and "each Human creature you control
        // enters with an additional +1/+1 counter on it".
        for name in ["Grizzly Bears", "Grizzly Bears", "Grizzly Bears", "Dearly Departed"] { g.graveyard(name, who); }
        for p in BOTH { g.library("Forest", p, 6); }
        g.start();
        let id = g.play(who, &card.name, &[]);
        while g.state.awaiting_action.is_some() { if card.cost.as_ref().is_some_and(|c| c.x) { g.pay_x(2, 0); } else { g.answer_somehow(); } }
        g.resolve_top();
        let how = format!("{} of p{}, {has:?}", card.name, who.0);
        let mut taken = None;
        if let Some(twin) = twin {
            let (asked, _) = g.prompt();
            assert_eq!((asked, g.zone(id)), (who, Some(Zone::Stack)), "{how}: its controller is asked, before it is there\n{}", g.log());
            let essence = e.one(&[own[0], twin]);
            g.choose(&obj(essence));
            taken = Some(essence == twin);
        }
        if has == Has::OnlyTheFoe {
            // As it says itself, whatever that asks: no Essence.
            assert_eq!((g.zone(id) == Some(Zone::Stack) || g.name(id) == card.name, g.pt(theirs)), (true, (6, 6)), "{how}\n{}", g.log());
            return;
        }
        assert!(g.state.awaiting_action.is_none() && g.state.stack.is_empty(), "{how}: no ability of its own triggers\n{}", g.log());
        let o = g.state.get_object(id).unwrap();
        assert_eq!((o.zone, g.name(id).as_str(), g.pt(id), o.tapped, o.counters.values().sum::<u32>()), (Zone::Battlefield, "Essence of the Wild", (6, 6), false, 0), "{how}\n{}", g.log());
        g.with(id, |o| o.summoning_sick = false);
        g.rich();
        let destroys = g.legal().actions.iter().any(|a| matches!(a, Action::ActivateAbility { object_id, source_card_id, .. }
            if *object_id == id && *source_card_id == reg().get_id_by_name("Evil Twin")));
        assert_eq!(destroys, taken == Some(true), "{how}: the Twin's ability\n{}", g.log());
    });
}

// ---------------------------------------------------------------------------
// CR 614.1d: "Continuous effects that read '[This permanent] enters . . .' or
// '[Objects] enter . . .' are replacement effects."
// ---------------------------------------------------------------------------

/// "This creature enters tapped" is of the creature however it comes: cast,
/// from a graveyard, as a token that is a copy of it, or as an Evil Twin that
/// enters as one. No creature that does not say it enters tapped.
#[test]
fn every_creature_that_says_it_enters_tapped_does_however_it_comes_and_no_other() {
    let cards: Vec<Printed> = printed().into_iter().filter(|c| c.is("Creature") && !["Evil Twin", "Essence of the Wild"].contains(&c.name.as_str())).collect();
    let says = |c: &Printed| c.lines.iter().any(|l| l.contains(" enters tapped"));
    assert_eq!(cards.iter().filter(|c| says(c)).map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Diregraf Ghoul", "Grimgrin, Corpse-Born"]);
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Comes { Cast, Rites, Grimoire, TheirGraveyard, Brink, Counterpart, Twin, RaisedTwin, BrinkTwin }
    use Comes::*;
    every(&format!("each of the {} creature cards of the pool but Evil Twin and Essence of the Wild, cast by either player, returned from their graveyard by Unburial Rites, put onto the \\
           battlefield from either graveyard by a Grimoire of the Dead, or copied: by a token of Back from the Brink or Cackling Counterpart, or by an Evil Twin that was cast, came \\
           back by Unburial Rites, or is itself such a token", cards.len()), |e| {
        let card = e.one(&cards);
        let who = e.one(&BOTH);
        let foe = other(who);
        let comes = e.one(&[Cast, Rites, Grimoire, TheirGraveyard, Brink, Counterpart, Twin, RaisedTwin, BrinkTwin]);
        let mut g = Table::new(Step::PrecombatMain, who);
        // Whose 0/0 lives to be seen, and what a cost exiles.
        for p in BOTH { g.put("Glorious Anthem", p); }
        for _ in 0..3 { g.graveyard(if card.name == "Grizzly Bears" { "Walking Corpse" } else { "Grizzly Bears" }, who); }
        for p in BOTH { g.library("Forest", p, 6); }
        let grimoire = g.put("Grimoire of the Dead", who);
        g.state.add_counters(grimoire, CounterType::Study, 3);
        let brink = g.put("Back from the Brink", who);
        let is = match comes {
            Cast => g.hand(&card.name, who),
            Rites | Grimoire | Brink => g.graveyard(&card.name, who),
            TheirGraveyard => g.graveyard(&card.name, foe),
            Counterpart => g.put(&card.name, who),
            Twin | RaisedTwin | BrinkTwin => g.put(&card.name, foe),
        };
        let twin = match comes { Twin => Some(g.hand("Evil Twin", who)), RaisedTwin | BrinkTwin => Some(g.graveyard("Evil Twin", who)), _ => None };
        g.start();
        g.rich();
        let raised = twin.unwrap_or(is);
        match comes {
            Cast => {
                g.cast(who, is, &[]);
                while g.state.awaiting_action.is_some() { if card.cost.as_ref().is_some_and(|c| c.x) { g.pay_x(2, 0); } else { g.answer_somehow(); } }
            }
            Twin => g.cast(who, raised, &[]),
            Rites | RaisedTwin => { g.play(who, "Unburial Rites", &[obj(raised)]); }
            Grimoire | TheirGraveyard => g.activate(who, grimoire, 1, &[]),
            Brink | BrinkTwin => g.activate(who, brink, usize::try_from(raised.0).unwrap(), &[]),
            Counterpart => { g.play(who, "Cackling Counterpart", &[obj(is)]); }
        }
        // Charmbreaker Devils "gets +4/+0" for the Counterpart first.
        while matches!(g.stack().last(), Some(On::Trigger(_))) { g.resolve_top(); }
        let token = ObjectId(g.state.next_object_id);
        g.resolve_top();
        if twin.is_some() { g.choose(&obj(is)); }
        let it = if matches!(comes, Brink | BrinkTwin | Counterpart) { token } else { raised };
        let how = format!("{} for p{}, {comes:?}", card.name, who.0);
        // A creature that asks something as it enters is not there yet.
        while g.zone(it) != Some(Zone::Battlefield) { g.answer_somehow(); }
        let o = g.state.get_object(it).unwrap();
        assert_eq!((g.name(it), o.controller, o.tapped), (card.name.clone(), who, says(&card)), "{how}\n{}", g.log());
    });
}

// ---------------------------------------------------------------------------
// CR 614.4: "Replacement effects must exist before the appropriate event
// occurs", and cannot "change something that's already happened".
// ---------------------------------------------------------------------------

/// Grimoire of the Dead puts every creature card of every graveyard onto the
/// battlefield in one event. A Dearly Departed that goes with them was in the
/// graveyard as that event was to happen, and gives each Human its counter; an
/// Essence of the Wild that comes with them was not on the battlefield, and
/// makes no other creature a copy of it. Of what enters after, the one speaks
/// no longer and the other does.
#[test]
fn every_replacement_effect_is_of_what_comes_after_it_and_of_nothing_that_comes_with_it() {
    let cards = ["Dearly Departed", "Doomed Traveler", "Diregraf Ghoul", "Essence of the Wild", "Dearly Departed"];
    every("a Grimoire of the Dead of either player's with two Dearly Departed, a Doomed Traveler, a Diregraf Ghoul and an Essence of the Wild, each in either graveyard or in none; \
           an Essence on the battlefield before, that player's, the other's or none; and then a Selfless Cathar cast by that player", |e| {
        let who = e.one(&BOTH);
        let foe = other(who);
        let mut g = Table::new(Step::PrecombatMain, who);
        let grimoire = g.put("Grimoire of the Dead", who);
        g.state.add_counters(grimoire, CounterType::Study, 3);
        let there: Vec<(&str, PlayerId, ObjectId)> = cards.iter().filter_map(|&name| {
            let whose = e.one(&[None, Some(who), Some(foe)])?;
            Some((name, whose, g.graveyard(name, whose)))
        }).collect();
        let before = e.one(&[None, Some(who), Some(foe)]);
        if let Some(p) = before { g.put("Essence of the Wild", p); }
        for p in BOTH { g.library("Forest", p, 5); }
        g.start();
        g.activate(who, grimoire, 1, &[]);
        g.resolve_top();
        let how = format!("{:?}, an Essence before: {before:?}, p{}'s Grimoire", there.iter().map(|(n, p, _)| (n, p.0)).collect::<Vec<_>>(), who.0);
        // "Each Human creature you control enters with an additional +1/+1
        // counter on it", of those in the player's own graveyard.
        let departed = u32::try_from(there.iter().filter(|(n, p, _)| *n == "Dearly Departed" && *p == who).count()).unwrap();
        let is = |g: &Table, id: ObjectId| {
            let o = g.state.get_object(id).unwrap();
            (o.zone, o.controller, g.name(id), o.tapped, g.counters(id, CounterType::PlusOnePlusOne))
        };
        for &(name, _, id) in &there {
            let expected = if before == Some(who) { (Zone::Battlefield, who, "Essence of the Wild".to_string(), false, 0) }
                else { (Zone::Battlefield, who, name.to_string(), name == "Diregraf Ghoul", if name == "Doomed Traveler" { departed } else { 0 }) };
            assert_eq!(is(&g, id), expected, "{how}\n{}", g.log());
        }
        let cathar = g.play_through(who, "Selfless Cathar", &[]);
        let essence = before == Some(who) || there.iter().any(|(n, ..)| *n == "Essence of the Wild");
        let name = if essence { "Essence of the Wild" } else { "Selfless Cathar" };
        assert_eq!(is(&g, cathar), (Zone::Battlefield, who, name.to_string(), false, 0), "{how}: after\n{}", g.log());
    });
}

// ---------------------------------------------------------------------------
// CR 610.2: "Some one-shot effects create a delayed triggered ability, which
// instructs a player to do something later in the game".
// ---------------------------------------------------------------------------

/// Geist of Saint Traft's "Exile that token at end of combat", of as many as
/// were made: "If you create more than one Angel token (most likely due to
/// Doubling Season), both are exiled at end of combat" (its ruling). The
/// Parallel Lives of its controller each double them, and the other player's
/// do not; one ability does it, of the tokens that are there.
#[test]
fn every_token_a_geist_made_is_exiled_at_end_of_combat_and_nothing_else_is() {
    every("a Geist of Saint Traft of either player's that attacks, no, one or two Parallel Lives of its controller's and none or one of the other player's; the first Angel left, \
           destroyed, or copied, the Geist left or destroyed, and one Parallel Lives gone or not, before the end of combat", |e| {
        let who = e.one(&BOTH);
        let foe = other(who);
        let (doublers, theirs) = (e.of(3), e.of(2));
        let mut g = Table::new(Step::PrecombatMain, who);
        let geist = g.put("Geist of Saint Traft", who);
        let lives: Vec<ObjectId> = (0..doublers).map(|_| g.put("Parallel Lives", who)).collect();
        for _ in 0..theirs { g.put("Parallel Lives", foe); }
        for p in BOTH { g.library("Forest", p, 5); g.state.get_player_mut(p).life = 100; }
        g.start();
        g.reach(Step::DeclareAttackers, &[geist], &[]);
        g.resolve_top();
        let mut angels: BTreeSet<ObjectId> = g.tokens().into_iter().collect();
        let how = format!("p{}'s Geist, {doublers} and {theirs} Parallel Lives", who.0);
        assert_eq!(angels.len(), 1 << doublers, "{how}\n{}", g.log());
        let first = *angels.first().unwrap();
        let mut others = BTreeSet::new();
        match e.of(3) {
            0 => {}
            1 => { g.play_through(foe, "Lightning Bolt", &[obj(first)]); g.play_through(foe, "Lightning Bolt", &[obj(first)]); angels.remove(&first); }
            _ => { g.play_through(who, "Cackling Counterpart", &[obj(first)]); others = g.tokens().into_iter().filter(|t| !angels.contains(t)).collect(); }
        }
        // Nobody but its controller may aim at it.
        if e.yes() { g.play_through(who, "Lightning Bolt", &[obj(geist)]); }
        if doublers > 0 && e.yes() { g.play_through(foe, "Naturalize", &[obj(lives[0])]); }
        let all = |g: &Table| g.tokens().into_iter().collect::<BTreeSet<_>>();
        let before: BTreeSet<ObjectId> = angels.union(&others).copied().collect();
        assert_eq!(all(&g), before, "{how}\n{}", g.log());
        while g.state.step != Step::EndCombat {
            assert_eq!((g.stack(), all(&g)), (vec![], before.clone()), "{how}: not before\n{}", g.log());
            g.onward(&[], &[]);
        }
        assert_eq!((g.triggers(), all(&g)), (vec![(geist, who)], before), "{how}: one ability, as the step begins\n{}", g.log());
        g.resolve_top();
        assert_eq!((g.stack(), all(&g)), (vec![], others), "{how}: exiled, and no copy of one\n{}", g.log());
    });
}

// ---------------------------------------------------------------------------
// CR 703.4q: "As each step or phase ends, any unspent mana left in a player's
// mana pool empties"; 703.4n and 703.4p: the discard of the cleanup step is
// made, and then "all damage is removed from permanents and all 'until end of
// turn' and 'this turn' effects end".
// ---------------------------------------------------------------------------

/// The two combat damage steps of a combat in which something has first strike
/// or double strike (CR 510.4) are two steps, and what floats is lost between
/// them as it is after the second.
#[test]
fn every_combat_damage_step_empties_the_pools_as_it_ends_the_first_of_two_too() {
    every("mana of one type or of all six, spent of or not, in the pool of either player or both, in the first and in the second combat damage step, or the only one; a Voiceless Spirit, \
           a Terror of Kruin Pass or a Fortress Crab attacks, unblocked or blocked by a Fortress Crab or a Voiceless Spirit, the Terror with another Crab, in either player's turn", |e| {
        let active = e.one(&BOTH);
        let foe = other(active);
        let attacker = e.one(&["Voiceless Spirit", "Terror of Kruin Pass", "Fortress Crab"]);
        // The Spirits fly, and block what does not.
        let blocker = e.one(&[None, Some("Voiceless Spirit"), Some("Fortress Crab")].into_iter()
            .filter(|b| attacker != "Voiceless Spirit" || *b != Some("Fortress Crab")).collect::<Vec<_>>());
        let floats = e.one(&[vec![P0], vec![P1], vec![P0, P1]]);
        let of = e.of(7);
        let spends = e.yes();
        let types: Vec<ManaType> = if of == 6 { ALL_MANA.to_vec() } else { vec![ALL_MANA[of]] };
        let mut g = Table::new(Step::PrecombatMain, active);
        let it = g.put(if attacker == "Terror of Kruin Pass" { "Kruin Outlaw" } else { attacker }, active);
        g.with(it, |o| o.is_transformed = attacker == "Terror of Kruin Pass");
        // "Werewolves you control have menace."
        let blockers = blocker.into_iter().chain((attacker == "Terror of Kruin Pass" && blocker.is_some()).then_some("Fortress Crab"));
        let blocks: Vec<(ObjectId, ObjectId)> = blockers.map(|b| (g.put(b, foe), it)).collect();
        // Something either could do with any mana at all.
        let amulets = BOTH.map(|p| g.put("Traveler's Amulet", p));
        for p in BOTH { g.library("Forest", p, 5); }
        g.start();
        let strikes = attacker != "Fortress Crab" || blocker == Some("Voiceless Spirit");
        on_to(&mut g, Step::CombatDamage, &[it], &blocks);
        for nth in 0..if strikes { 2 } else { 1 } {
            let how = format!("{attacker} of p{} blocked by {blocker:?}, damage step {nth}", active.0);
            assert_eq!((g.state.step, g.holder(), g.state.combat_damage_step_pending), (Step::CombatDamage, active, strikes && nth == 0), "{how}\n{}", g.log());
            assert!(BOTH.iter().all(|&p| g.pool(p).is_empty()), "{how}: nothing floats as it begins\n{}", g.log());
            for &p in &floats { g.mana(p, &types.iter().map(|&t| (t, 2)).collect::<Vec<_>>()); }
            if spends && nth == 0 {
                let p = *floats.last().unwrap();
                g.activate(p, amulets[at(p)], 0, &[]);
                g.resolve_top();
                g.answer_all();
                assert_eq!(g.pool(p).values().sum::<u32>(), u32::try_from(types.len()).unwrap() * 2 - 1, "{how}: one spent, the rest there\n{}", g.log());
            }
            g.give_priority(active);
            g.pass();
            assert!(floats.iter().all(|&p| !g.pool(p).is_empty()), "{how}: there while it lasts\n{}", g.log());
            g.pass();
            g.answer_all(); // how the Terror's damage is divided
        }
        assert_eq!(g.state.step, Step::EndCombat, "{}", g.log());
        assert!(BOTH.iter().all(|&p| g.pool(p).is_empty()), "{}", g.log());
    });
}

/// What lasts "until end of turn" or "this turn", the damage marked and a
/// shield are there still as the active player is asked which cards to discard,
/// and gone, all at once, when it is made: before anybody has priority again.
#[test]
fn every_effect_of_the_turn_and_the_damage_of_it_last_until_the_discard_is_made() {
    every("a cleanup step of either player's with seven, eight or nine cards in hand; a creature of either player's dealt a point of damage in that turn, pumped, taken with Traitorous Blood by \
           the player whose turn it is, or given a shield that turn, or each set of these", |e| {
        let active = e.one(&BOTH);
        let owner = e.one(&BOTH);
        let hand = e.number(7..=9) as usize;
        let done = e.some(&["dealt", "pumped", "taken", "shielded"]);
        let mut g = Table::new(Step::PostcombatMain, active);
        // A 2/2 with two counters and "{B}: Regenerate this creature".
        let it = g.put("Walking Corpse", owner);
        g.state.add_counters(it, CounterType::PlusOnePlusOne, 2);
        let grimace = g.put_on("Skeletal Grimace", owner, it);
        for p in BOTH { g.library("Forest", p, 5); }
        g.start();
        let base = g.pt(it);
        assert_eq!(base, (5, 5));
        let has = |what: &str| done.contains(&what);
        if has("dealt") { g.play_through(active, "Geistflame", &[obj(it)]); }
        if has("pumped") { g.play_through(active, "Giant Growth", &[obj(it)]); }
        if has("shielded") {
            g.rich();
            g.give_priority(owner);
            g.act_on(owner, "regenerate", |a| matches!(a, Action::ActivateAbility { object_id, source_card_id, .. }
                if *object_id == it && *source_card_id == reg().get_id_by_name("Skeletal Grimace")));
            g.resolve_top();
        }
        if has("taken") { g.play_through(active, "Traitorous Blood", &[obj(it)]); }
        let held = g.zones().hand[at(active)].len();
        for _ in held..hand { g.hand("Forest", active); }
        // What is so of it while the turn lasts, and when it is over.
        let is = |g: &Table| {
            let o = g.state.get_object(it).unwrap();
            (g.pt(it), o.damage_marked, o.controller, o.regeneration_shields, g.state.has_keyword(it, Keyword::Trample, reg()))
        };
        let grown = if has("pumped") { 3 } else { 0 };
        let during = ((5 + grown, 5 + grown), u32::from(has("dealt")), if has("taken") { active } else { owner }, u32::from(has("shielded")), has("taken"));
        let how = format!("p{}'s creature in p{}'s turn, {done:?}, {hand} cards", owner.0, active.0);
        g.reach(Step::EndStep, &[], &[]);
        assert_eq!(is(&g), during, "{how}\n{}", g.log());
        g.pass();
        g.pass();
        if hand > 7 {
            assert_eq!(g.state.step, Step::Cleanup, "{how}");
            assert!(matches!(g.state.awaiting_action, Some(AwaitingAction::DiscardToHandSize { player, discard_count }) if player == active && discard_count == hand - 7), "{how}");
            assert_eq!(is(&g), during, "{how}: as the discard is asked for\n{}", g.log());
            let cards: Vec<ObjectId> = g.zones().hand[at(active)].iter().copied().take(hand - 7).collect();
            g.act(active, &Action::DiscardCards { cards });
        }
        assert_eq!((g.state.step, g.state.active_player), (Step::Upkeep, other(active)), "{how}: nobody had priority\n{}", g.log());
        assert_eq!(is(&g), (base, 0, owner, 0, false), "{how}: the turn is over\n{}", g.log());
        assert_eq!(g.state.get_object(grimace).unwrap().attached_to, Some(it));
    });
}
