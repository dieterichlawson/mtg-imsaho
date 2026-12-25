//! More ranges of the rules of costs, new objects, graveyards and
//! state-based actions (117.5, 118, 400.7 and 404.1 of the Comprehensive
//! Rules in force, effective November 6, 2026), as `rules_in_force_15.rs`
//! and `rules_in_force_15_2.rs` have theirs: what those two left out, each
//! found by a change to the engine that nothing in them noticed.
mod common;
#[path = "common/every.rs"]
mod every;
#[path = "common/table.rs"]
mod table;

use common::*;
use every::every;
use mtg_engine::actions::{Action, ResolvedChoice, Target};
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

// ---------------------------------------------------------------------------
// A new object: 400.7, 403.4
// ---------------------------------------------------------------------------

/// What has happened to a permanent, or what it has done, that the engine
/// keeps a note of.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Past {
    /// It attacked this turn.
    Attacked,
    /// Its ability, "Activate only once each turn", was activated.
    UsedOnce,
    /// Evil Twin entered as a copy of this.
    ACopyOf(&'static str),
    /// Moonmist: "Transform all Humans."
    Transformed,
    /// Grimoire of the Dead put it there, one of the "black Zombies in
    /// addition to their other colors and types".
    ABlackZombie,
    /// Tree of Redemption: "Exchange your life total with this creature's
    /// toughness."
    Exchanged,
    /// It dealt damage to a creature that lives.
    Struck,
    /// It was dealt damage by an Abattoir Ghoul and lives.
    StruckByTheGhoul,
    /// Olivia Voldaren: "Gain control of target Vampire for as long as you
    /// control Olivia Voldaren."
    Took,
    /// Garruk Relentless: one of his loyalty abilities was activated.
    UsedLoyalty,
    /// Nevermore: a card name was chosen as it entered.
    Named,
    /// Bonds of Faith enchanted a Human.
    OnAHuman,
    /// Curse of Death's Hold enchanted the other player.
    OnTheOther,
    /// Butcher's Cleaver was attached to a creature.
    Worn,
}

/// How a permanent leaves the battlefield and comes back.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Trip {
    /// Lost in the Mist, and its owner casts it again.
    Hand,
    /// Altar's Reap sacrifices it, and Unburial Rites.
    Graveyard,
    /// Grasp of Phantoms, drawn, and cast again.
    Library,
    /// Fiend Hunter exiles it, and is destroyed.
    Exile,
}

impl Table {
    /// What each player is shown of `id`, and all the engine keeps of it but
    /// what it was as it left the battlefield, which abilities about the one
    /// that left look back at (CR 603.10a), and how often it changed zones and
    /// was transformed, which are only ever compared with how often it had as
    /// an ability was put on the stack.
    fn all_about(&self, id: ObjectId) -> Vec<String> {
        let mut kept = serde_json::to_value(self.state.get_object(id).unwrap()).unwrap();
        let of = kept.as_object_mut().unwrap();
        for past in ["last_controller", "last_transformed", "last_card_id", "last_attached_to_player", "zone_change_count", "transforms"] {
            assert!(of.remove(past).is_some(), "{past}");
        }
        let mut all: Vec<String> = of.iter().map(|(k, v)| format!("{k}: {v}")).collect();
        for p in [P0, P1] {
            let view = mtg_engine::view::GameView::for_player(&self.state, p, reg());
            all.push(format!("{:?}", view.battlefield.iter().find(|x| x.object_id == id).expect("shown")));
        }
        all
    }
    fn name_a_card(&mut self, name: &str) {
        let ResolutionChoiceKind::ChooseCardName { options, .. } = self.prompt().1 else { panic!("{:?}", self.prompt()) };
        let at = options.iter().position(|o| o == name).unwrap();
        self.answer(ResolvedChoice::ChosenIndex(at, name.to_string()));
    }
    fn named(&self, name: &str, who: PlayerId) -> ObjectId {
        self.state.objects_in_zone(Zone::Battlefield, who).iter().find(|o| o.name == name).unwrap_or_else(|| panic!("no {name}\n{}", self.log())).id
    }
}

/// CR 400.7: "An object that moves from one zone to another becomes a new
/// object with no memory of, or relation to, its previous existence." 403.4:
/// "Whenever a permanent enters the battlefield, it becomes a new object and
/// has no relationship to any previous permanent represented by the same
/// card, except for the cases listed in rule 400.7."
///
/// Of everything the pool can do to a permanent, or have it do, that is
/// remembered of it: the one that comes back is in nothing unlike the same
/// card come back the same way in a game in which that never happened, and
/// what could be done only once can be done again.
/// `every_permanent_that_comes_back_remembers_nothing_of_what_it_was` has
/// damage, counters, attachments and the like in every set.
#[test]
fn every_permanent_that_comes_back_is_like_one_with_no_past() {
    let pasts: [(Past, &str); 15] = [(Past::Attacked, "Grizzly Bears"), (Past::UsedOnce, "Darkthicket Wolf"),
        (Past::ACopyOf("Manor Gargoyle"), "Evil Twin"), (Past::ACopyOf("Olivia Voldaren"), "Evil Twin"),
        (Past::Transformed, "Village Ironsmith"), (Past::ABlackZombie, "Grizzly Bears"), (Past::Exchanged, "Tree of Redemption"),
        (Past::Struck, "Abattoir Ghoul"), (Past::StruckByTheGhoul, "Fortress Crab"), (Past::Took, "Olivia Voldaren"),
        (Past::UsedLoyalty, "Garruk Relentless"), (Past::Named, "Nevermore"), (Past::OnAHuman, "Bonds of Faith"),
        (Past::OnTheOther, "Curse of Death's Hold"), (Past::Worn, "Butcher's Cleaver")];
    every("a permanent of either player's that attacked this turn, used an ability that may be used once each turn, entered as a copy of an artifact or of a legend, was transformed, put there as a black Zombie or given another toughness, dealt or was dealt damage by an Abattoir Ghoul, took another creature, used a loyalty ability, had a name chosen, enchanted a Human or the other player, or equipped a creature; gone to its owner's hand and, if it is a creature, to their graveyard, library or into exile, and back on the battlefield in the same turn",
        |e| {
            let (past, name) = e.one(&pasts);
            let owner = e.one(&[P0, P1]);
            let foe = other(owner);
            let creature = printed_types(name).contains("Creature");
            let trip = if creature { e.one(&[Trip::Hand, Trip::Graveyard, Trip::Library, Trip::Exile]) } else { Trip::Hand };

            // Evil Twin come back may be a copy again, and of something else.
            let copies = matches!(past, Past::ACopyOf(_)) && e.yes();

            let [(mut t, it), (control, same)] = [true, false].map(|happened| {
                let mut t = Table::new(Step::PrecombatMain, owner);
                for p in [P0, P1] { t.library("Forest", p, 9); t.put("Riot Devils", p); }
                let it = if creature && !matches!(past, Past::ACopyOf(_)) && !(past == Past::ABlackZombie && happened) || past == Past::Worn { t.put(name, owner) }
                    else if past == Past::ABlackZombie { t.graveyard(name, owner) }
                    else { t.hand(name, owner) };
                match past {
                    Past::ACopyOf(whose) => { t.put(whose, foe); t.put("Glorious Anthem", owner); }
                    Past::ABlackZombie => { let book = t.put("Grimoire of the Dead", owner); t.with(book, |b| { b.counters.insert(CounterType::Study, 3); }); }
                    Past::Struck => { t.put("Fortress Crab", foe); }
                    Past::StruckByTheGhoul => { t.put("Abattoir Ghoul", foe); }
                    Past::OnAHuman => { t.put("Doomed Traveler", foe); }
                    _ => {}
                }
                t.start();
                t.rich();
                match past {
                    Past::Attacked => { let attacks: &[ObjectId] = if happened { &[it] } else { &[] }; t.reach(Step::PostcombatMain, attacks, &[]); }
                    Past::Struck | Past::StruckByTheGhoul => {
                        // The Ghoul's first strike deals three, the 1/6 one.
                        let blocker = t.named(if past == Past::Struck { "Fortress Crab" } else { "Abattoir Ghoul" }, foe);
                        if happened { t.reach(Step::PostcombatMain, &[it], &[(blocker, it)]); } else { t.reach(Step::PostcombatMain, &[], &[]); }
                        let crab = if past == Past::Struck { blocker } else { it };
                        assert_eq!(t.state.get_object(crab).unwrap().damage_marked, if happened { 3 } else { 0 });
                    }
                    Past::ACopyOf(whose) => {
                        t.cast(owner, it, &[]);
                        t.resolve_top();
                        t.answer(ResolvedChoice::ChosenTarget(happened.then(|| obj(t.named(whose, foe)))));
                        assert_eq!(t.name(it), if happened { whose } else { name });
                    }
                    Past::UsedOnce | Past::Exchanged if happened => { t.activate(owner, it, 0, &[]); t.resolve_top(); }
                    Past::Transformed if happened => {
                        t.play_through(owner, "Moonmist", &[]);
                        assert_eq!(t.name(it), "Ironfang");
                    }
                    Past::ABlackZombie if happened => {
                        let book = t.named("Grimoire of the Dead", owner);
                        t.activate(owner, book, 1, &[]);
                        t.resolve_top();
                    }
                    Past::Took if happened => {
                        let devils = t.named("Riot Devils", foe);
                        for index in [0, 1] { t.rich(); t.activate(owner, it, index, &[obj(devils)]); t.resolve_top(); }
                        assert_eq!(t.state.get_object(devils).unwrap().controller, owner);
                    }
                    Past::Worn if happened => {
                        let devils = t.named("Riot Devils", owner);
                        t.activate(owner, it, 0, &[obj(devils)]);
                        t.resolve_top();
                        assert_eq!(t.pt(devils), (5, 3));
                    }
                    Past::UsedLoyalty => {
                        t.cast(owner, it, &[]);
                        t.resolve_top();
                        if happened { t.activate(owner, it, 1, &[]); t.resolve_top(); assert_eq!(t.tokens().len(), 1); }
                    }
                    // Another name, another creature, another player.
                    Past::Named => { t.cast(owner, it, &[]); t.resolve_top(); t.name_a_card(if happened { "Lightning Bolt" } else { "Grizzly Bears" }); }
                    Past::OnAHuman => {
                        let on = if happened { t.named("Doomed Traveler", foe) } else { t.named("Riot Devils", foe) };
                        t.cast(owner, it, &[obj(on)]);
                        t.resolve_top();
                    }
                    Past::OnTheOther => { t.cast(owner, it, &[Target::Player(if happened { foe } else { owner })]); t.resolve_top(); }
                    _ => {}
                }
                assert!(t.there(it), "{}", t.log());

                // There and back.
                t.rich();
                match trip {
                    Trip::Hand => {
                        let thought = t.play(owner, "Think Twice", &[]);
                        t.play(owner, "Lost in the Mist", &[]);
                        while t.state.awaiting_action.is_some() {
                            // "Counter target spell. Return target permanent
                            // to its owner's hand": one after the other.
                            let of_the_spell = matches!(&t.prompt().1, ResolutionChoiceKind::ChooseTarget { options, .. } | ResolutionChoiceKind::ChooseTargetSet { options, .. } if options.contains(&obj(thought)));
                            t.choose(&obj(if of_the_spell { thought } else { it }));
                        }
                        t.resolve_top();
                        assert_eq!(t.zone(it), Some(Zone::Hand));
                    }
                    Trip::Graveyard => {
                        let reap = t.hand("Altar's Reap", owner);
                        t.act_on(owner, "Altar's Reap", |a| matches!(a, Action::CastSpell { object_id, sacrifice: Some(x), .. } if *object_id == reap && *x == it));
                        t.resolve_top();
                        assert_eq!(t.zone(it), Some(Zone::Graveyard));
                        // What the Ghoul gains life for was resolved first.
                        while !t.stack().is_empty() { t.resolve_top(); }
                        t.play_through(owner, "Unburial Rites", &[obj(it)]);
                    }
                    Trip::Library => {
                        t.play_through(owner, "Grasp of Phantoms", &[obj(it)]);
                        assert_eq!(t.zones().library[at(owner)].first(), Some(&it));
                        t.play_through(owner, "Divination", &[]);
                        assert_eq!(t.zone(it), Some(Zone::Hand));
                    }
                    Trip::Exile => {
                        let hunter = t.play_through(owner, "Fiend Hunter", &[]);
                        t.choose(&obj(it));
                        t.resolve_top();
                        t.choose(&obj(it));
                        assert_eq!(t.zone(it), Some(Zone::Exile), "{}", t.log());
                        t.play_through(owner, "Doom Blade", &[obj(hunter)]);
                        t.resolve_top();
                    }
                }
                if matches!(trip, Trip::Hand | Trip::Library) {
                    t.rich();
                    let targets = match past {
                        Past::OnAHuman => vec![obj(t.named("Riot Devils", foe))],
                        Past::OnTheOther => vec![Target::Player(owner)],
                        _ => vec![],
                    };
                    t.cast(owner, it, &targets);
                    t.resolve_top();
                }
                match past {
                    Past::ACopyOf(_) => t.answer(ResolvedChoice::ChosenTarget(copies.then(|| obj(t.named("Riot Devils", foe))))),
                    Past::Named => t.name_a_card("Divination"),
                    _ => {}
                }
                assert_eq!((t.stack(), t.there(it)), (vec![], true), "{}", t.log());
                (t, it)
            });
            assert_eq!(it, same);
            assert_eq!(t.all_about(it), control.all_about(it), "{past:?}\n{}", t.log());

            // What is seen only in what can be done, and of others.
            t.rich();
            let can = |t: &Table, index: usize| t.legal().actions.iter().any(|a| matches!(a, Action::ActivateAbility { object_id, ability_index, .. }
                | Action::ActivateLoyaltyAbility { object_id, ability_index, .. } if *object_id == it && *ability_index == index));
            let devils = [owner, foe].map(|p| t.named("Riot Devils", p));
            match past {
                Past::UsedOnce => assert!(can(&t, 0)),
                Past::UsedLoyalty => assert!(can(&t, 1)),
                Past::Struck | Past::StruckByTheGhoul => {
                    let crab = if past == Past::Struck { t.named("Fortress Crab", foe) } else { it };
                    t.play_through(owner, "Doom Blade", &[obj(crab)]);
                    assert_eq!((t.zone(crab), t.stack()), (Some(Zone::Graveyard), vec![]), "no Ghoul here dealt it damage\n{}", t.log());
                }
                Past::Took => assert_eq!(t.state.get_object(devils[1]).unwrap().controller, foe),
                Past::Named => {
                    let bolt = t.hand("Lightning Bolt", owner);
                    assert!(t.legal().actions.iter().any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == bolt)));
                }
                Past::OnTheOther => assert_eq!(devils.map(|d| t.pt(d)), [(1, 2), (2, 3)]),
                Past::Worn => assert_eq!(t.pt(devils[0]), (2, 3)),
                _ => {}
            }
        });
}

/// What is aimed at a creature.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Aimed {
    /// An instant, a sorcery or an Aura.
    ASpell,
    /// This activated ability of a permanent.
    AnAbility(usize),
    /// What triggers as a creature enters.
    ATrigger,
}

/// A board on which each card of the pool may be aimed at a Grizzly Bears of
/// `owner`'s, and `name` there or in hand: aimed at it by `who`, if it can be
/// aimed at it alone.
fn aim(name: &str, as_a: Aimed, who: PlayerId, owner: PlayerId) -> Option<(Table, ObjectId, ObjectId)> {
    let mut t = Table::new(Step::PrecombatMain, who);
    let bears = t.put("Grizzly Bears", owner);
    for p in [P0, P1] {
        t.library("Forest", p, 5);
        let book = t.put("Grimoire of the Dead", p);
        t.with(book, |b| { b.counters.insert(CounterType::Study, 3); });
        t.graveyard("Goblin Piker", p); // to exile for Corpse Lunge
        t.graveyard("Divination", p);
        t.put("Savannah Lions", p); // to sacrifice for Demonmail Hauberk
    }
    let it = if matches!(as_a, Aimed::AnAbility(_)) { t.put(name, who) } else { t.hand(name, who) };
    t.start();
    t.rich();
    let at_it = |a: &Action| match a {
        Action::CastSpell { object_id, targets, .. } => *object_id == it && match as_a { Aimed::ASpell => *targets == [obj(bears)], _ => targets.is_empty() },
        Action::ActivateAbility { object_id, ability_index, targets, sacrifice, .. } =>
            *object_id == it && as_a == Aimed::AnAbility(*ability_index) && *targets == [obj(bears)] && *sacrifice != Some(bears),
        Action::ActivateLoyaltyAbility { object_id, ability_index, targets } => *object_id == it && as_a == Aimed::AnAbility(*ability_index) && *targets == [obj(bears)],
        _ => false,
    };
    let action = t.legal().actions.into_iter().find(at_it)?;
    t.act(who, &action);
    if as_a == Aimed::ATrigger {
        t.answer_all();
        t.resolve_top();
        match t.state.awaiting_action.is_some().then(|| t.prompt().1) {
            Some(ResolutionChoiceKind::ChooseTarget { options, .. }) if options.contains(&obj(bears)) => t.choose(&obj(bears)),
            Some(_) => return None,
            None => {}
        }
        let Some(mtg_engine::state::StackEntry::Trigger(trigger)) = t.state.stack.last() else { return None };
        if trigger.source.chosen_targets != [obj(bears)] { return None; }
    } else {
        t.answer_all();
    }
    assert!(t.there(bears), "{name} {as_a:?}\n{}", t.log());
    (t.stack().len() == 1).then_some((t, bears, it))
}

/// CR 400.7: what was aimed at a creature was aimed at that object, and the
/// one that comes back is another. 608.2b: "A target that's no longer in the
/// zone it was in when it was targeted is illegal", and "If all its targets
/// [...] are now illegal, the spell or ability doesn't resolve": nothing of
/// it happens, to the creature that came back or to anybody.
#[test]
fn nothing_aimed_at_a_creature_does_anything_to_the_one_that_came_back() {
    // Each with whether the creature is its controller's: "creature you
    // control" is not the other player's.
    let mut can: Vec<(String, Aimed, bool)> = Vec::new();
    for card in printed() {
        let ways: Vec<Aimed> = if card.is("Instant") || card.is("Sorcery") || card.subtypes.iter().any(|s| s == "Aura") { vec![Aimed::ASpell] }
            else if card.is("Land") || card.lines.is_empty() { (0..2).map(Aimed::AnAbility).collect() }
            else { [Aimed::ATrigger].into_iter().chain((0..3).map(Aimed::AnAbility)).collect() };
        for way in ways {
            for theirs in [true, false] {
                if aim(&card.name, way, P0, if theirs { P0 } else { P1 }).is_some() { can.push((card.name.clone(), way, theirs)); }
            }
        }
    }
    let of = |way: fn(&Aimed) -> bool| can.iter().filter(|c| way(&c.1)).count();
    // Fiend Hunter's and Crossway Vampire's are the two that trigger.
    assert!(of(|w| *w == Aimed::ASpell) >= 50 && of(|w| matches!(w, Aimed::AnAbility(_))) >= 20 && of(|w| *w == Aimed::ATrigger) == 4, "{can:?}");
    every("each spell, activated ability and ability that triggers as a creature enters, of a card of the pool, of either player's, that can be aimed in a main phase at a Grizzly Bears alone, their own or the other player's, which is destroyed in response and put back onto the battlefield by the Grimoire of the Dead of either player",
        |e| {
            let (name, way, theirs) = e.one(&can);
            let (who, reader) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
            let (mut t, bears, it) = aim(&name, way, who, if theirs { who } else { other(who) }).unwrap();
            t.play(who, "Doom Blade", &[obj(bears)]);
            t.resolve_top();
            assert_eq!(t.zone(bears), Some(Zone::Graveyard), "{}", t.log());
            t.rich();
            let book = t.named("Grimoire of the Dead", reader);
            t.activate(reader, book, 1, &[]);
            t.resolve_top();
            assert_eq!((t.zones().battlefield.get(&bears), t.stack().len()), (Some(&reader), 1), "{}", t.log());
            let (as_it_came, lives, there) = (t.all_about(bears), t.lives(), t.zones().battlefield);
            t.resolve_top();
            assert_eq!(t.all_about(bears), as_it_came, "{name}\n{}", t.log());
            assert_eq!((t.lives(), t.stack(), t.zones().battlefield), (lives, vec![], there), "{name}\n{}", t.log());
            if way == Aimed::ASpell { assert_eq!(t.zone(it), Some(Zone::Graveyard), "{name} is put into the graveyard, not resolving"); }
        });
}

/// CR 400.7 in combat: a creature that dies attacking or blocking and is put
/// back onto the battlefield before the damage is dealt is no attacker and no
/// blocker. "A permanent is removed from combat if it leaves the battlefield"
/// (506.4), and the one that comes back was never in it: it deals no combat
/// damage and is dealt none. What it had blocked "remains blocked even if all
/// the creatures blocking it are removed from combat" (509.1h).
/// The one way the pool has of bringing it back in time is Grimoire of the
/// Dead's, whose controller then has it.
#[test]
fn every_creature_that_dies_in_combat_and_comes_back_is_in_it_no_longer() {
    every("an attacker, blocked or not, or a blocker, destroyed by either player as the attackers or the blockers are declared and put back onto the battlefield there and then by the Grimoire of the Dead of either player, on either player's turn",
        |e| {
            let (active, reader, by) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.one(&[P0, P1]));
            let foe = other(active);
            let (blocked, the_blocker, step) = e.one(&[(false, false, Step::DeclareAttackers),
                (false, false, Step::DeclareBlockers), (true, false, Step::DeclareBlockers), (true, true, Step::DeclareBlockers)]);
            let mut t = Table::new(Step::PrecombatMain, active);
            for p in [P0, P1] { t.library("Forest", p, 3); }
            let attacker = t.put("Riot Devils", active);
            let blocker = t.put("Riot Devils", foe);
            let book = t.put("Grimoire of the Dead", reader);
            t.with(book, |b| { b.counters.insert(CounterType::Study, 3); });
            t.start();
            let blocks: &[(ObjectId, ObjectId)] = if blocked { &[(blocker, attacker)] } else { &[] };
            t.reach(step, &[attacker], blocks);
            let it = if the_blocker { blocker } else { attacker };
            t.play_through(by, "Doom Blade", &[obj(it)]);
            assert_eq!(t.zone(it), Some(Zone::Graveyard));
            t.rich();
            t.activate(reader, book, 1, &[]);
            t.resolve_top();
            assert_eq!(t.zones().battlefield.get(&it), Some(&reader), "{}", t.log());
            t.reach(Step::PostcombatMain, &[], &[]);
            assert_eq!(t.lives(), [20, 20], "{}", t.log());
            for one in [attacker, blocker] { assert_eq!((t.there(one), t.state.get_object(one).unwrap().damage_marked), (true, 0), "{}", t.log()); }
        });
}

/// The words before the dash of a card's printed type line.
fn printed_types(name: &str) -> String { printed().iter().find(|c| c.name == name).unwrap().types.join(" ") }

// ---------------------------------------------------------------------------
// Whose graveyard, and where in it: 404.1
// ---------------------------------------------------------------------------

/// How a creature is put into a graveyard.
#[derive(Clone, Copy, PartialEq, Debug)]
enum End {
    /// Doom Blade: "Destroy target nonblack creature."
    Destroyed,
    /// Lightning Bolt: three damage, and the state-based action (704.5g).
    Burned,
    /// Dead Weight: "Enchanted creature gets -2/-2" (704.5f).
    Shrunk,
    /// Altar's Reap: a sacrifice as a cost.
    SacrificedAsACost,
    /// Tribute to Hunger: a sacrifice as it resolves.
    SacrificedAsItResolves,
}

/// CR 404.1: "Any object that's countered, discarded, destroyed, or
/// sacrificed is put on top of its owner's graveyard, as is any instant or
/// sorcery spell that's finished resolving." Its owner's, whoever controlled
/// it; and in the order in which it all happens: a creature that a spell
/// destroys or has sacrificed is there before the spell, which goes there as
/// the last of its resolution (608.2n), and one that a state-based action
/// puts there is after it.
#[test]
fn every_creature_that_dies_goes_on_top_of_its_owners_graveyard_whoever_controlled_it() {
    every("a creature of either player's, taken with Traitorous Blood or not, destroyed by a spell or by damage, given no toughness, or sacrificed as a cost or as a spell resolves, by either player where either can, on either player's turn, with a card in each graveyard",
        |e| {
            let (owner, active) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
            // Only a player whose turn it is casts a sorcery.
            let controller = if active == owner { owner } else { e.one(&[owner, active]) };
            let end = e.one(&[End::Destroyed, End::Burned, End::Shrunk, End::SacrificedAsACost, End::SacrificedAsItResolves]);
            let by = match end {
                End::Destroyed | End::Burned => e.one(&[P0, P1]),
                End::Shrunk => active,
                End::SacrificedAsACost => controller,
                End::SacrificedAsItResolves => other(controller),
            };
            let mut t = Table::new(Step::PrecombatMain, active);
            for p in [P0, P1] { t.library("Forest", p, 5); t.graveyard("Island", p); }
            let bears = t.put("Grizzly Bears", owner);
            t.start();
            if controller != owner { t.play_through(controller, "Traitorous Blood", &[obj(bears)]); }
            assert_eq!(t.state.get_object(bears).unwrap().controller, controller);
            let mut piles = t.zones().graveyard;
            t.rich();
            let spell = match end {
                End::Destroyed => t.play_through(by, "Doom Blade", &[obj(bears)]),
                End::Burned => t.play_through(by, "Lightning Bolt", &[obj(bears)]),
                End::Shrunk => t.play_through(by, "Dead Weight", &[obj(bears)]),
                End::SacrificedAsACost => {
                    let reap = t.hand("Altar's Reap", by);
                    t.give_priority(by);
                    t.act_on(by, "Altar's Reap", |a| matches!(a, Action::CastSpell { object_id, sacrifice: Some(x), .. } if *object_id == reap && *x == bears));
                    assert_eq!(t.zones().graveyard[at(owner)].last(), Some(&bears), "the cost is paid as it is cast");
                    t.resolve_top();
                    reap
                }
                End::SacrificedAsItResolves => t.play_through(by, "Tribute to Hunger", &[Target::Player(controller)]),
            };
            let order = if end == End::Burned { [(by, spell), (owner, bears)] } else { [(owner, bears), (by, spell)] };
            for (whose, card) in order { piles[at(whose)].push(card); }
            assert_eq!(t.zones().graveyard, piles, "{end:?}\n{}", t.log());
            assert_eq!(t.stack(), []);
        });
}

// ---------------------------------------------------------------------------
// Several state-based actions at once: 117.5
// ---------------------------------------------------------------------------

/// What will be wrong with a creature: its toughness is 0 or less (CR
/// 704.5f), or the damage marked on it is lethal (704.5g).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Wrong { Shrunk, Burned }

/// CR 117.5: "Each time a player would get priority, the game first performs
/// all applicable state-based actions as a single event". What dies in one
/// event dies together, whatever each dies of, so that each Falkenrath Noble
/// among them "will trigger for each of them" (ruling of March 14, 2017), as
/// one that lives does. Whoever would have priority has it when all of that
/// is on the stack, the active player's below the other's (603.3b).
#[test]
fn every_creature_that_dies_with_others_sees_each_of_them_die() {
    every("two or three creatures of either player's, each a Falkenrath Noble, a Doomed Traveler or a Grizzly Bears, in every order; dealt lethal damage all at once by a Blasphemous Act of the active player's, or those of the other player put under a second Curse of Death's Hold, each of which that leaves with no toughness or with the damage marked on it lethal",
        |e| {
            let active = e.one(&[P0, P1]);
            let foe = other(active);
            let act = e.yes();
            let mut t = Table::new(Step::PrecombatMain, active);
            for p in [P0, P1] { t.library("Forest", p, 3); }
            if !act { attach_curse_to_player(&mut t.state, reg(), "Curse of Death's Hold", active, foe); }
            let mut there: Vec<(PlayerId, &str, ObjectId)> = Vec::new();
            for _ in 0..2 + e.of(2) {
                let (who, name) = (e.one(&[P0, P1]), e.one(&["Falkenrath Noble", "Doomed Traveler", "Grizzly Bears"]));
                let id = t.put(name, who);
                if !act && who == foe {
                    // Under one Curse a creature that will be shrunk has
                    // toughness 1, and one that will be burned has 2 and one
                    // damage.
                    let wrong = e.one(&[Wrong::Shrunk, Wrong::Burned]);
                    let counters = u32::from(name == "Doomed Traveler") + u32::from(wrong == Wrong::Burned);
                    t.with(id, |c| {
                        if counters > 0 { c.counters.insert(CounterType::PlusOnePlusOne, counters); }
                        c.damage_marked = u32::from(wrong == Wrong::Burned);
                    });
                }
                there.push((who, name, id));
            }
            t.start();
            for &(_, _, c) in &there { assert!(t.there(c), "{}", t.log()); }
            let die: Vec<_> = there.iter().copied().filter(|&(who, _, _)| act || who == foe).collect();
            t.rich();
            let spell = t.hand(if act { "Blasphemous Act" } else { "Curse of Death's Hold" }, active);
            let at_foe = [Target::Player(foe)];
            t.cast(active, spell, if act { &[] } else { &at_foe });
            t.resolve_top();

            // Each Noble's ability has a target, and its controller an order
            // to choose, when all that dies is dead.
            let answer_one = |t: &mut Table| {
                let (p, what) = t.prompt();
                if matches!(what, ResolutionChoiceKind::ChooseTarget { .. }) { t.choose(&Target::Player(other(p))); } else { t.answer_somehow(); }
                p
            };
            let mut asked = Vec::new();
            while t.state.awaiting_action.is_some() {
                for &(_, name, c) in &die { assert_eq!(t.zone(c), Some(Zone::Graveyard), "{name} waits for the triggers\n{}", t.log()); }
                asked.push(answer_one(&mut t));
            }
            assert!(asked.is_sorted_by_key(|&p| p != active), "the active player's go on the stack first\n{}", t.log());
            assert_eq!(t.holder(), active);
            for &(who, name, c) in &there {
                assert_eq!(t.zone(c), Some(if act || who == foe { Zone::Graveyard } else { Zone::Battlefield }), "{name}\n{}", t.log());
            }
            let on = t.triggers();
            assert!(on.is_sorted_by_key(|&(_, p)| p != active), "{}", t.log());
            for &(who, name, c) in &there {
                let n = match name {
                    "Falkenrath Noble" => die.len(),
                    "Doomed Traveler" => usize::from(act || who == foe),
                    _ => 0,
                };
                assert_eq!(on.iter().filter(|&&one| one == (c, who)).count(), n, "{name}\n{}", t.log());
            }
            assert_eq!(t.lives(), [20, 20], "nothing has resolved");

            // A Spirit made under two Curses has no toughness, and the
            // Nobles that are left see it die.
            while !t.state.stack.is_empty() {
                t.resolve_top();
                while t.state.awaiting_action.is_some() { answer_one(&mut t); }
            }
            let travelers = |p: PlayerId| die.iter().filter(|&&(who, name, _)| who == p && name == "Doomed Traveler").count();
            let mut lives = [20, 20];
            for p in [P0, P1] {
                let nobles = there.iter().filter(|&&(who, name, _)| who == p && name == "Falkenrath Noble").count();
                let seen = die.len() + if !act && p == active { travelers(foe) } else { 0 };
                let n = i32::try_from(nobles * seen).unwrap();
                lives[at(p)] += n;
                lives[at(other(p))] -= n;
            }
            assert_eq!(t.lives(), lives, "{}", t.log());
            assert_eq!(t.tokens().len(), if act { travelers(P0) + travelers(P1) } else { 0 }, "{}", t.log());
        });
}
