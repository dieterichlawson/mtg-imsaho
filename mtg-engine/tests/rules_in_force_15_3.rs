//! More ranges of the rules of costs (118 of the Comprehensive Rules in force, effective November 6, 2026),
//! as `rules_in_force_15.rs` and `rules_in_force_15_2.rs` have theirs: what
//! those two left out, each found by a change to the engine that nothing in
//! them noticed.
mod common;
#[path = "common/every.rs"]
mod every;
#[path = "common/table.rs"]
mod table;

use common::*;
use every::every;
use mtg_engine::actions::{Action, ResolvedChoice};
use mtg_engine::funding::FundingResponse;
use mtg_engine::state::ResolutionChoiceKind;
use mtg_engine::types::*;
use std::collections::{BTreeMap, BTreeSet};
use table::*;

// ---------------------------------------------------------------------------
// The mana of an ability and of an {X}: 118.1, 118.3, 118.3a
// ---------------------------------------------------------------------------

/// How the source of an ability is on the battlefield.
#[derive(Clone, Copy, PartialEq, Debug)]
enum As {
    /// As its card has it.
    Itself,
    /// With its other face up.
    TheOtherFace(&'static str),
    /// A Grizzly Bears with this Aura on it has the ability.
    OnBears,
    /// As a copy of a Grizzly Bears.
    CopyOfBears,
}

/// Every activated ability of the pool with mana in its cost: the face that
/// has it, how that is there, which of the source's abilities it is, and the
/// mana. An equip ability is one too (CR 702.6a).
const ABILITIES: &[(&str, As, usize, &str)] = &[
    ("Avacynian Priest", As::Itself, 0, "{1}"),
    ("Blazing Torch", As::Itself, 0, "{1}"),
    ("Bloodline Keeper", As::Itself, 1, "{B}"),
    ("Butcher's Cleaver", As::Itself, 0, "{3}"),
    ("Cellar Door", As::Itself, 0, "{3}"),
    ("Cobbled Wings", As::Itself, 0, "{1}"),
    ("Darkthicket Wolf", As::Itself, 0, "{2}{G}"),
    ("Nightfall Predator", As::TheOtherFace("Daybreak Ranger"), 1, "{R}"),
    ("Disciple of Griselbrand", As::Itself, 0, "{1}"),
    ("Elder of Laurels", As::Itself, 0, "{3}{G}"),
    ("Evil Twin", As::CopyOfBears, 0, "{U}{B}"),
    ("Feral Ridgewolf", As::Itself, 0, "{1}{R}"),
    ("Gavony Township", As::Itself, 1, "{2}{G}{W}"),
    ("Graveyard Shovel", As::Itself, 0, "{2}"),
    ("Grimoire of the Dead", As::Itself, 0, "{1}"),
    ("Heretic's Punishment", As::Itself, 0, "{3}{R}"),
    ("Inquisitor's Flail", As::Itself, 0, "{2}"),
    ("Kessig Wolf", As::Itself, 0, "{1}{R}"),
    ("Kessig Wolf Run", As::Itself, 1, "{X}{R}{G}"),
    ("Lantern Spirit", As::Itself, 0, "{U}"),
    ("Ludevic's Test Subject", As::Itself, 0, "{1}{U}"),
    ("Manor Gargoyle", As::Itself, 0, "{1}"),
    ("Manor Skeleton", As::Itself, 0, "{1}{B}"),
    ("Mask of Avacyn", As::Itself, 0, "{3}"),
    ("Mindshrieker", As::Itself, 0, "{2}"),
    ("Mirror-Mad Phantasm", As::Itself, 0, "{1}{U}"),
    ("Moorland Haunt", As::Itself, 1, "{W}{U}"),
    ("Nephalia Drownyard", As::Itself, 1, "{1}{U}{B}"),
    ("Olivia Voldaren", As::Itself, 0, "{1}{R}"),
    ("Olivia Voldaren", As::Itself, 1, "{3}{B}{B}"),
    ("Runechanter's Pike", As::Itself, 0, "{2}"),
    ("Selfless Cathar", As::Itself, 0, "{1}{W}"),
    ("Sharpened Pitchfork", As::Itself, 0, "{1}"),
    ("Shimmering Grotto", As::Itself, 1, "{1}"),
    ("Silver-Inlaid Dagger", As::Itself, 0, "{2}"),
    ("Silverchase Fox", As::Itself, 0, "{1}{W}"),
    ("Skeletal Grimace", As::OnBears, 0, "{B}"),
    ("Skirsdag Cultist", As::Itself, 0, "{R}"),
    ("Stensia Bloodhall", As::Itself, 1, "{3}{B}{R}"),
    ("Stitcher's Apprentice", As::Itself, 0, "{1}{U}"),
    ("Traveler's Amulet", As::Itself, 0, "{1}"),
    ("Trepanation Blade", As::Itself, 0, "{2}"),
    ("Ulvenwald Primordials", As::TheOtherFace("Ulvenwald Mystics"), 0, "{G}"),
    ("Wooden Stake", As::Itself, 0, "{1}"),
];

/// The mana in the cost of each activated ability of the pool, as the Oracle
/// records print them: "[Cost]: [Effect.]" (CR 602.1), quoted where another
/// object is given it, and "Equip [cost]".
fn mana_of_abilities_printed() -> BTreeSet<(String, String)> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../data/oracle_cache.json");
    let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let pool: BTreeSet<&str> = reg().all_names().into_iter().collect();
    let mut found = BTreeSet::new();
    for (_, card) in json["cards"].as_object().unwrap().iter().filter(|(name, _)| pool.contains(name.as_str())) {
        for face in [card, &card["back_face"]] {
            for line in face["oracle_text"].as_str().unwrap_or_default().lines() {
                let said = line.split('"').nth(1).unwrap_or(line);
                let cost = match said.strip_prefix("Equip ") {
                    Some(cost) => cost.split(' ').next().unwrap(),
                    None => match said.split_once(": ") { Some((cost, _)) => cost, None => continue },
                };
                let mana: String = cost.split_inclusive('}').filter_map(|s| s.rfind('{').map(|i| &s[i..])).filter(|s| *s != "{T}").collect();
                if !mana.is_empty() { found.insert((face["name"].as_str().unwrap().to_string(), mana)); }
            }
        }
    }
    found
}

/// CR 118.3: "A player can't pay a cost without having the necessary
/// resources to pay it fully." 118.3a: "Paying mana is done by removing the
/// indicated mana from a player's mana pool." So with the mana costs of the
/// cards, which `every_mana_cost_takes_exactly_its_mana_and_nothing_less_pays_it`
/// has, and so with the mana in the cost of an ability, which is this one's.
///
/// 405.1: "When an ability is activated or triggers, it goes on top of the
/// stack".
///
/// Which mana pays for generic mana is the player's to choose: only that it
/// is as much as the cost asks for, and that each colour asked for is among
/// it, is held here. What makes mana there is the source alone, and that
/// cannot tap for the mana and for the cost.
#[test]
fn every_ability_takes_exactly_the_mana_of_its_cost_and_nothing_less_pays_it() {
    let table: BTreeSet<(String, String)> = ABILITIES.iter().map(|a| (a.0.to_string(), a.3.to_string())).collect();
    assert_eq!(table, mana_of_abilities_printed(), "each ability of the pool with mana in its cost");
    let boards = [P0, P1].map(|who| {
        let mut t = Table::new(Step::PrecombatMain, who);
        for p in [P0, P1] {
            t.library("Forest", p, 4);
            for _ in 0..5 { t.put("Vampire Interloper", p); }
            for name in ["Grizzly Bears", "Intangible Virtue"] { t.put(name, p); }
            t.graveyard("Grizzly Bears", p);
            t.hand("Divination", p);
            // Something either player can always do: the loop passes for one
            // who could do nothing but make mana.
            t.put("Ghoulcaller's Bell", p);
        }
        t
    });
    every("each activated ability of the pool with mana in its cost, equip abilities, those of back faces and those another object has been given among them, activated by either player from a pool that has one less than, as many as or one more of each colour the cost asks for, and none to one more than its generic mana of colourless",
        |e| {
            let (name, how, index, mana) = e.one(ABILITIES);
            let who = e.one(&[P0, P1]);
            let cost = Cost::read(mana);
            let mut has: Vec<(ManaType, u32)> = cost.colored.iter().map(|(&m, &n)| (m, n - 1 + u32::try_from(e.of(3)).unwrap())).collect();
            has.push((ManaType::Colorless, u32::try_from(e.of(cost.generic as usize + 2)).unwrap()));

            let mut t = boards[at(who)].clone();
            let source = match how {
                As::Itself => t.put(name, who),
                As::TheOtherFace(front) => {
                    let s = t.put(front, who);
                    mtg_engine::cards::helpers::apply_transform(&mut t.state, s, reg());
                    s
                }
                As::OnBears => { let b = t.put("Grizzly Bears", who); t.put_on(name, who, b); b }
                As::CopyOfBears => {
                    let bears = t.state.objects_in_zone(Zone::Battlefield, who).iter().find(|o| o.name == "Grizzly Bears").unwrap().id;
                    let twin = t.play_through(who, name, &[]);
                    t.choose(&obj(bears));
                    t.with(twin, |o| o.summoning_sick = false)
                }
            };
            assert_eq!(t.name(source), match how { As::OnBears | As::CopyOfBears => "Grizzly Bears", _ => name });
            t.start();
            // Something under it, but for an equip ability: that is activated
            // only as a sorcery could be cast (CR 702.6a).
            let equip = t.state.is_equipment(source, reg());
            let below: Vec<On> = if equip { vec![] } else { vec![On::Spell(t.play(who, "Think Twice", &[]))] };
            t.mana(who, &has);
            t.mana(other(who), &[(ManaType::Black, 9)]);
            let had = t.pool(who);
            let it = t.legal().actions.into_iter().find(|a| matches!(a,
                Action::ActivateAbility { object_id, ability_index, .. } | Action::ActivateManaAbility { object_id, ability_index }
                    if *object_id == source && *ability_index == index));
            assert_eq!(it.is_some(), cost.paid_by(&had), "{name}'s {mana} for {had:?}");
            let Some(it) = it else { return };
            t.act(who, &it);
            // An X of none, and what else its activation asks.
            while t.state.awaiting_action.is_some() {
                if matches!(t.prompt().1, ResolutionChoiceKind::ChooseXFunding { .. }) { t.answer(ResolvedChoice::XFunding(FundingResponse::default())); }
                else { t.answer_somehow(); }
            }
            let mut left = t.pool(who);
            if name == "Shimmering Grotto" {
                // It uses no stack (CR 605.3b), and its mana is here.
                assert_eq!(left.remove(&ManaType::White), Some(1), "\"Add one mana of any color\"\n{}", t.log());
                assert_eq!(t.stack(), below);
            } else {
                assert_eq!(t.stack(), [below, vec![On::Ability(source)]].concat(), "the top of the stack is its place\n{}", t.log());
            }
            let paid: BTreeMap<ManaType, u32> = had.iter().map(|(&m, &n)| (m, n - left.get(&m).copied().unwrap_or(0))).collect();
            assert!(cost.paid_by(&paid) && paid.values().sum::<u32>() == cost.value(), "{name}'s {mana} took {paid:?} of {had:?}");
            assert_eq!(t.pool(other(who)), [(ManaType::Black, 9)].into(), "the other player's mana is theirs");
        });
}

/// CR 118.3 of a cost with an {X}: the player "chooses and announces the
/// value of X" (107.3a), and it is paid whole or it cannot be that X. Any
/// mana left once the colours are paid may be of it.
#[test]
fn every_x_is_as_much_as_there_is_mana_to_pay_for_and_takes_that_much() {
    every("each cost of the pool with an {X}, of a spell cast from the hand or for its flashback cost and of an ability, by either player from a pool of the colours it asks for and none to three more of the first of them and none to three colourless; for each X that mana can be, of each split of it between the two, and for one more",
        |e| {
            let (name, mana, zone) = e.one(&[("Devil's Play", "{X}{R}", Zone::Hand), ("Devil's Play", "{X}{R}{R}{R}", Zone::Graveyard),
                ("Mikaeus, the Lunarch", "{X}{W}", Zone::Hand), ("Kessig Wolf Run", "{X}{R}{G}", Zone::Battlefield)]);
            let who = e.one(&[P0, P1]);
            let cost = Cost::read(mana);
            let colour = *cost.colored.keys().next().unwrap();
            let [of_colour, colourless] = [e.of(4), e.of(4)].map(|n| u32::try_from(n).unwrap());
            let mut t = Table::new(Step::PrecombatMain, who);
            for p in [P0, P1] { t.library("Forest", p, 2); }
            let bears = t.put("Grizzly Bears", other(who));
            let card = match zone { Zone::Hand => t.hand(name, who), Zone::Graveyard => t.graveyard(name, who), _ => t.put(name, who) };
            t.start();
            let mut has = cost.colored.clone();
            *has.get_mut(&colour).unwrap() += of_colour;
            has.insert(ManaType::Colorless, colourless);
            t.mana(who, &has.clone().into_iter().collect::<Vec<_>>());
            t.act_on(who, (name, mana), |a| match a {
                Action::CastSpell { object_id, targets, .. } => *object_id == card && targets.iter().all(|x| *x == obj(bears)),
                Action::ActivateAbility { object_id, ability_index: 1, targets, .. } => *object_id == card && *targets == [obj(bears)],
                _ => false,
            });
            let (mut a, mut b) = (0, 0);
            // With nothing to pay for an X with, it is none, and is not asked.
            if of_colour + colourless > 0 {
                let ResolutionChoiceKind::ChooseXFunding { options, .. } = t.prompt().1 else { panic!("{:?}", t.prompt()) };
                assert_eq!(options.max_announceable_x(), of_colour + colourless);
                // How much of each, or one more than there is of one of them.
                let too_much = e.yes();
                (a, b) = if too_much { e.one(&[(of_colour + 1, 0), (0, colourless + 1), (of_colour + 1, colourless), (of_colour, colourless + 1)]) }
                    else { (u32::try_from(e.of(of_colour as usize + 1)).unwrap(), u32::try_from(e.of(colourless as usize + 1)).unwrap()) };
                let answer = Action::ResolveChoice { choice: ResolvedChoice::XFunding(FundingResponse {
                    pool: [(colour, a), (ManaType::Colorless, b)].into(), taps: BTreeMap::new(), x: Some(a + b) }) };
                if too_much {
                    // Refused, and asked again: nothing is paid or cast.
                    let before = (t.zones(), t.pool(who), t.stack());
                    let mut asked = 0;
                    mtg_engine::engine::resume_game_loop(&mut t.state, reg(), |_, _, _| {
                        asked += 1;
                        if asked == 1 { answer.clone() } else { Action::AbandonGame }
                    });
                    assert!(matches!(t.prompt(), (p, ResolutionChoiceKind::ChooseXFunding { .. }) if p == who),
                        "an X of {a} and {b} of {of_colour} and {colourless}\n{}", t.log());
                    assert_eq!((t.zones(), t.pool(who), t.stack()), before);
                    return;
                }
                t.act(who, &answer);
            }
            assert_eq!(t.stack(), [if zone == Zone::Battlefield { On::Ability(card) } else { On::Spell(card) }], "{}", t.log());
            let left: BTreeMap<ManaType, u32> = [(colour, of_colour - a), (ManaType::Colorless, colourless - b)].into_iter().filter(|x| x.1 > 0).collect();
            assert_eq!(t.pool(who), left, "{name} for an X of {}\n{}", a + b, t.log());
            // And it is that X that the spell or the ability has.
            t.resolve_top();
            let x = i32::try_from(a + b).unwrap();
            match name {
                "Devil's Play" => assert_eq!((t.there(bears), t.state.get_object(bears).unwrap().damage_marked), (x < 2, if x < 2 { a + b } else { 0 })),
                "Kessig Wolf Run" => assert_eq!(t.pt(bears), (2 + x, 2)),
                _ => assert_eq!((t.there(card), t.counters(card, CounterType::PlusOnePlusOne)), (x > 0, a + b)),
            }
        });
}
