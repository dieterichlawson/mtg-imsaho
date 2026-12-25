//! More ranges of the rules of damage, life, counters and what a permanent
//! is (119 to 404 of the Comprehensive Rules in force, effective November 6,
//! 2026), as `rules_in_force_15.rs` has those of priority, costs and zones:
//! every combination of what each test says it ranges over, played through
//! the engine's own game loop, and what must come of it worked out from the
//! rule.
mod common;
#[path = "common/every.rs"]
mod every;
#[path = "common/table.rs"]
mod table;

use common::*;
use every::every;
use mtg_engine::actions::{Action, ResolvedChoice, Target};
use mtg_engine::state::{ResolutionChoiceKind, TemporaryEffect};
use mtg_engine::types::*;
use std::collections::BTreeSet;
use table::*;

// ---------------------------------------------------------------------------
// Damage: 119.3, 120.1a, 120.3, 120.4, 120.5, 120.6, 120.8, 302.4b, 302.7
// ---------------------------------------------------------------------------

/// How damage is dealt.
#[derive(Clone, Copy, PartialEq, Debug)]
enum By {
    /// A creature of this power, in combat, with this many Inquisitor's
    /// Flails and a Ghostly Possession on it or none.
    Combat { flails: u32, possessed: bool },
    /// Prey Upon: "Each deals damage equal to its power to the other", with
    /// one Flail and a Ghostly Possession on the first, or neither. Both speak
    /// of combat damage, which this is not.
    Fight { geared: bool },
    /// Heretic's Punishment: "This enchantment deals damage to that
    /// permanent or player equal to the greatest mana value among the
    /// milled cards."
    Ability,
}

/// What it is dealt to: a player at this much life, a planeswalker of
/// theirs, or a creature.
#[derive(Clone, Copy, PartialEq, Debug)]
enum To { Player(i32), Planeswalker(u32), Creature(Kind, u32) }

/// A creature by what stands between it and lethal damage.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Plain,
    Indestructible,
    /// With a regeneration shield: the next time it would be destroyed this
    /// turn, "instead remove all damage marked on it and its controller taps
    /// it" (CR 701.19a).
    Regenerates,
    /// Unbreathing Horde with this many counters: "If this creature would be
    /// dealt damage, prevent that damage and remove a +1/+1 counter from it."
    Horde(u32),
    /// Under Spare from Evil, with "protection from non-Human creatures":
    /// "Any damage that would be dealt by sources that have the stated quality
    /// to a permanent or player with protection is prevented" (702.16e).
    Spared,
}

/// A creature as damage leaves it.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Left { there: bool, marked: u32, tapped: bool, shields: u32, counters: u32 }

/// `d` damage by a source with deathtouch or not, dealt to such a creature
/// with this toughness and this much damage marked on it.
fn struck(kind: Kind, toughness: u32, marked: u32, tapped: bool, d: u32, deathtouch: bool) -> Left {
    let as_it_was = Left { there: true, marked, tapped, shields: u32::from(kind == Kind::Regenerates), counters: match kind { Kind::Horde(n) => n, _ => 0 } };
    // "If a source would deal 0 damage, it does not deal damage at all"
    // (120.8): there is nothing to prevent.
    if d == 0 { return as_it_was; }
    // The Horde is a counter smaller, which what is marked may be lethal to.
    if let Kind::Horde(n) = kind { return Left { there: n - 1 > marked, counters: n - 1, ..as_it_was }; }
    // "marked on that creature" (120.3e), and it destroys nothing itself
    // (120.5); "greater than or equal to its toughness" is lethal (120.6),
    // and any from a source with deathtouch destroys (704.5h).
    let hurt = Left { marked: marked + d, ..as_it_was };
    if marked + d < toughness && !deathtouch { return hurt; }
    match kind {
        Kind::Indestructible => hurt,
        Kind::Regenerates => Left { marked: 0, tapped: true, shields: 0, ..hurt },
        _ => Left { there: false, ..hurt },
    }
}

impl Table {
    fn grant(&mut self, target: ObjectId, keyword: Keyword) {
        self.state.until_end_of_turn.push(TemporaryEffect::GrantKeyword { target, keyword });
    }
    /// A creature of this kind, 2/3 but for the Horde.
    fn creature(&mut self, kind: Kind, who: PlayerId, marked: u32) -> ObjectId {
        let c = self.put(if matches!(kind, Kind::Horde(_)) { "Unbreathing Horde" } else { "Riot Devils" }, who);
        match kind {
            Kind::Indestructible => self.grant(c, Keyword::Indestructible),
            Kind::Regenerates => { self.with(c, |c| c.regeneration_shields = 1); }
            Kind::Horde(n) => { self.with(c, |c| { c.counters.insert(CounterType::PlusOnePlusOne, n); }); }
            Kind::Spared => self.state.until_end_of_turn.push(TemporaryEffect::GrantProtection {
                target: c, filter: CreatureFilter::And(vec![CreatureFilter::HasCardType(CardType::Creature),
                    CreatureFilter::Not(Box::new(CreatureFilter::HasSubtype("Human".into())))]),
            }),
            Kind::Plain => {}
        }
        // One with Ghostly Possession flies, and is to be blocked.
        self.grant(c, Keyword::Reach);
        self.with(c, |c| c.damage_marked = marked)
    }
    fn left(&self, id: ObjectId) -> Left {
        let o = self.state.get_object(id).unwrap();
        Left { there: o.zone == Zone::Battlefield, marked: o.damage_marked, tapped: o.tapped, shields: o.regeneration_shields,
            counters: self.counters(id, CounterType::PlusOnePlusOne) }
    }
    /// What is left of it is this, all of it if it is still there.
    fn is_left(&self, id: ObjectId, ought: Left) {
        if ought.there { assert_eq!(self.left(id), ought, "{}\n{}", self.name(id), self.log()); }
        else { assert_eq!(self.zone(id), Some(Zone::Graveyard), "{}\n{}", self.name(id), self.log()); }
    }
}

/// CR 120.4: "Damage is processed in a four-part sequence." 120.4b: "damage
/// is dealt, as modified by replacement and prevention effects that interact
/// with damage", and what triggers on it triggers; 120.4c: "damage that's
/// been dealt is processed into its results". 120.3 has the results, by the
/// recipient: a player loses that much life, a planeswalker that many
/// loyalty counters, and it is marked on a creature; and the controller of a
/// source with lifelink gains that much "in addition to the damage's other
/// results" (120.3f). 120.8: none dealt has no results and triggers nothing.
///
/// [`struck`] is what the rules have of a creature. No card of the pool has
/// wither, infect or toxic, is a battle, or deals excess damage elsewhere.
#[test]
fn every_amount_of_damage_becomes_what_its_source_and_its_recipient_make_of_it() {
    every("damage by either player's source to the other player, or by an ability to its own controller, at 1, 4 or 20 life, to a planeswalker of theirs with 1 to 4 loyalty, or to a creature with none to two damage marked on it, a 2/3, an indestructible or a regenerating one, one with protection from non-Human creatures, or an Unbreathing Horde with one or three counters: in combat by a creature of power -1 to 4 with none to two Inquisitor's Flails and a Ghostly Possession or none, by a fight with a creature of such power, each with lifelink or not and to a creature with deathtouch or not, that which fights with a Flail and a Ghostly Possession or neither, and by the ability of Heretic's Punishment for none to four",
        |e| {
            let who = e.one(&[P0, P1]);
            let by = match e.of(3) {
                0 => By::Combat { flails: u32::try_from(e.of(3)).unwrap(), possessed: e.yes() },
                1 => By::Fight { geared: e.yes() },
                _ => By::Ability,
            };
            // Nobody attacks themselves or has their own creatures fight;
            // "any target" may be the player whose ability it is, or theirs.
            let foe = if by == By::Ability && e.yes() { who } else { other(who) };
            let to = match if matches!(by, By::Fight { .. }) { 2 } else { e.of(3) } {
                0 => To::Player(e.one(&[1, 4, 20])),
                1 => To::Planeswalker(1 + u32::try_from(e.of(4)).unwrap()),
                _ => To::Creature(e.one(&[Kind::Plain, Kind::Indestructible, Kind::Regenerates, Kind::Spared, Kind::Horde(1), Kind::Horde(3)]), u32::try_from(e.of(3)).unwrap()),
            };
            // The Horde of one counter with damage on it is dead already.
            if matches!(to, To::Creature(Kind::Horde(1), 1..)) { return; }
            let amount = if by == By::Ability { e.number(0..=4) } else { e.number(-1..=4) };
            let creature = by != By::Ability;
            let lifelink = creature && e.yes();
            let deathtouch = creature && matches!(to, To::Creature(..)) && e.yes();

            let combat = matches!(by, By::Combat { .. });
            let mut t = Table::new(if combat { Step::BeginCombat } else { Step::PrecombatMain }, who);
            // The dearest of the three cards the ability mills costs as much
            // as the damage is to be.
            if by == By::Ability {
                let dearest = ["Forest", "Savannah Lions", "Grizzly Bears", "Chapel Geist", "Moon Heron"][usize::try_from(amount).unwrap()];
                for name in ["Forest", dearest, "Forest"] { t.library(name, who, 1); }
            }
            for p in [P0, P1] { t.library("Forest", p, 2); }
            // "Whenever a creature deals combat damage to enchanted player,
            // put a +1/+1 counter on that creature."
            let curse = attach_curse_to_player(&mut t.state, reg(), "Curse of Stalked Prey", foe, foe);
            let source = t.put(if creature { "Kalonian Tusker" } else { "Heretic's Punishment" }, who);
            if creature { t.state.until_end_of_turn.push(TemporaryEffect::ModifyPT { target: source, power_mod: amount - 3, toughness_mod: 0 }); }
            if lifelink { t.grant(source, Keyword::Lifelink); }
            if deathtouch { t.grant(source, Keyword::Deathtouch); }
            let mut lives = [9, 9];
            let mut target = Target::Player(foe);
            let recipient = match to {
                To::Player(life) => { lives[at(foe)] = life; None }
                To::Planeswalker(loyalty) => {
                    let l = t.put("Liliana of the Veil", foe);
                    Some(t.with(l, |l| { l.counters.insert(CounterType::Loyalty, loyalty); }))
                }
                To::Creature(kind, marked) => Some(t.creature(kind, foe, marked)),
            };
            if let Some(o) = recipient { target = obj(o); }
            for p in [P0, P1] { t.state.get_player_mut(p).life = lives[at(p)]; }
            let (mut d, mut times) = (u32::try_from(amount).unwrap_or(0), 1);
            if let By::Combat { flails, possessed } = by {
                for _ in 0..flails { t.put_on("Inquisitor's Flail", who, source); times *= 2; }
                if possessed { t.put_on("Ghostly Possession", foe, source); d = 0; }
                d *= times;
            }
            if by == (By::Fight { geared: true }) { t.put_on("Inquisitor's Flail", who, source); t.put_on("Ghostly Possession", foe, source); }
            // Heretic's Punishment is no creature.
            if creature && matches!(to, To::Creature(Kind::Spared, _)) { d = 0; }

            t.start();
            match by {
                By::Combat { .. } => {
                    while t.state.awaiting_action.is_none() { t.pass(); }
                    let (mut attackers, mut planeswalker_attacks) = (vec![], vec![]);
                    if let To::Planeswalker(_) = to { planeswalker_attacks.push((source, recipient.unwrap())); } else { attackers.push((source, foe)); }
                    t.act(who, &Action::DeclareAttackers { attackers, planeswalker_attacks });
                    let blocks: Vec<_> = recipient.filter(|_| matches!(to, To::Creature(..))).map(|b| (b, source)).into_iter().collect();
                    while !t.over() && t.state.step != Step::CombatDamage { t.onward(&[], &blocks); }
                    // Which of several effects goes first is the recipient's
                    // to say (616.1), and changes nothing.
                    t.answer_all();
                }
                By::Fight { .. } => {
                    t.play(who, "Prey Upon", &[]);
                    if t.state.awaiting_action.is_some() { t.choose(&obj(source)); }
                    if t.state.awaiting_action.is_some() { t.choose(&target); }
                    t.resolve_top();
                }
                By::Ability => { t.rich(); t.activate(who, source, 0, &[target]); t.resolve_top(); }
            }

            // What the damage was to the source's controller, and what came
            // back from the creature it was dealt to.
            let dealt = if matches!(to, To::Creature(Kind::Horde(_), _)) { 0 } else { d };
            if lifelink { lives[at(who)] += i32::try_from(dealt).unwrap(); }
            let mut hit_player = false;
            let mut source_left = Left { there: true, marked: 0, tapped: combat, shields: 0, counters: 0 };
            match to {
                To::Player(_) => { lives[at(foe)] -= i32::try_from(d).unwrap(); hit_player = d > 0; }
                To::Planeswalker(loyalty) => {
                    let l = recipient.unwrap();
                    if d < loyalty { assert_eq!((t.there(l), t.counters(l, CounterType::Loyalty)), (true, loyalty - d), "{}", t.log()); }
                    else { assert_eq!(t.zone(l), Some(Zone::Graveyard), "{}", t.log()); }
                    assert_eq!(t.state.get_object(l).unwrap().damage_marked, 0, "nothing is marked on a planeswalker");
                }
                To::Creature(kind, marked) => {
                    let (power, toughness) = match kind { Kind::Horde(n) => (n, n), _ => (2, 3) };
                    t.is_left(recipient.unwrap(), struck(kind, toughness, marked, false, d, deathtouch));
                    // Ghostly Possession prevents what is dealt to it too.
                    let back = if matches!(by, By::Combat { possessed: true, .. }) { 0 } else { power * times };
                    if creature { source_left = struck(Kind::Plain, 3, 0, combat, back, false); }
                }
            }
            assert_eq!(t.lives(), lives, "{}", t.log());
            assert_eq!(t.over(), lives[at(foe)] <= 0);
            if t.over() { assert_eq!(t.winner(), Some(other(foe))); return; }
            if creature { t.is_left(source, source_left); }
            assert_eq!(t.stack(), if combat && hit_player { vec![On::Trigger(curse)] } else { vec![] }, "{}", t.log());
            if t.state.stack.is_empty() { return; }
            t.resolve_top();
            t.is_left(source, Left { counters: 1, ..source_left });
        });
}

/// What a spell or an ability does to life, as its Oracle text has it.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Life {
    /// "You gain 2 life for each creature card in your graveyard."
    Gnaw(usize),
    /// "Target opponent loses 3 life."
    Bump,
    /// "Exile target creature. Its controller gains life equal to its
    /// power." Whose it is, and its power.
    Swords(PlayerId, i32),
    /// "Target opponent sacrifices a creature of their choice. You gain life
    /// equal to that creature's toughness."
    Tribute(i32),
    /// "{1}, Sacrifice a creature: You gain life equal to the sacrificed
    /// creature's toughness."
    Disciple(i32),
    /// "Destroy all enchantments. You gain 1 life for each enchantment
    /// destroyed this way."
    Paraselene(usize),
    /// "target player loses 1 life and you gain 1 life", once for the Noble
    /// itself. The target may be you.
    Noble(PlayerId),
    /// "Destroy target land. You gain 4 life."
    Maw,
    /// "Whenever a creature dealt damage by this creature this turn dies, you
    /// gain life equal to that creature's toughness."
    Ghoul(i32),
    /// "At the beginning of your upkeep, target player draws a card and loses
    /// 1 life."
    Demon(PlayerId),
    /// "At the beginning of your end step, you lose 1 life."
    Fiend,
    /// "Target player exiles a card from their graveyard. If it's a creature
    /// card, you gain 2 life." Theirs, and whether it is.
    Shovel(PlayerId, bool),
    /// "When this creature enters, if a creature died this turn, you gain 5
    /// life."
    Scavenger(bool),
}

/// CR 119.3: "If an effect causes a player to gain life or lose life, that
/// player's life total is adjusted accordingly." By as much, up or down,
/// that player's and nobody else's; also across none, below which a player
/// who has not yet lost may be for as long as a spell resolves.
#[test]
fn every_gain_and_loss_of_life_moves_that_players_total_by_that_much_and_no_others() {
    every("each effect of the pool that has a player gain or lose life but for damage, lifelink and Tree of Redemption's exchange, of either player's, gaining none to four by what it counts or by a creature of power or toughness from -1 or 1 to 4, either player's life being 1, 3, 4 or 20",
        |e| {
            let who = e.one(&[P0, P1]);
            let foe = other(who);
            let what = match e.of(13) {
                0 => Life::Gnaw(e.of(3)),
                1 => Life::Bump,
                2 => Life::Swords(e.one(&[P0, P1]), e.number(-1..=4)),
                3 => Life::Tribute(e.number(1..=4)),
                4 => Life::Disciple(e.number(1..=4)),
                5 => Life::Paraselene(e.of(5)),
                6 => Life::Noble(e.one(&[P0, P1])),
                7 => Life::Maw,
                8 => Life::Ghoul(e.number(1..=4)),
                9 => Life::Demon(e.one(&[P0, P1])),
                10 => Life::Fiend,
                11 => Life::Shovel(e.one(&[P0, P1]), e.yes()),
                _ => Life::Scavenger(e.yes()),
            };
            let had = [e.one(&[1, 3, 4, 20]), e.one(&[1, 3, 4, 20])];
            // The turn the Demon's ability triggers in begins with the other
            // player's ending.
            let mut t = if matches!(what, Life::Demon(_)) { Table::new(Step::EndStep, foe) } else { Table::new(Step::PrecombatMain, who) };
            for p in [P0, P1] { t.library("Forest", p, 2); t.state.get_player_mut(p).life = had[at(p)]; }
            // A 1/1 with this power or toughness.
            let sized = |t: &mut Table, p, power: i32, toughness: i32| {
                let c = t.put("Savannah Lions", p);
                t.state.until_end_of_turn.push(TemporaryEffect::ModifyPT { target: c, power_mod: power - 2, toughness_mod: toughness - 1 });
                c
            };
            let mut gains = [0, 0];
            match what {
                Life::Gnaw(n) => {
                    for _ in 0..n { t.graveyard("Grizzly Bears", who); }
                    for name in ["Forest", "Divination"] { t.graveyard(name, who); }
                    t.graveyard("Grizzly Bears", foe);
                    t.start();
                    t.play_through(who, "Gnaw to the Bone", &[]);
                    gains[at(who)] = 2 * i32::try_from(n).unwrap();
                }
                Life::Bump => { t.start(); t.play_through(who, "Bump in the Night", &[Target::Player(foe)]); gains[at(foe)] = -3; }
                Life::Swords(whose, power) => {
                    let c = sized(&mut t, whose, power, 1);
                    t.start();
                    t.play_through(who, "Swords to Plowshares", &[obj(c)]);
                    // A power below none counts as none (CR 107.1b).
                    gains[at(whose)] = power.max(0);
                }
                Life::Tribute(toughness) => {
                    sized(&mut t, foe, 2, toughness);
                    t.start();
                    t.play_through(who, "Tribute to Hunger", &[Target::Player(foe)]);
                    gains[at(who)] = toughness;
                }
                Life::Disciple(toughness) => {
                    let disciple = t.put("Disciple of Griselbrand", who);
                    let c = sized(&mut t, who, 2, toughness);
                    t.start();
                    t.rich();
                    t.act_on(who, "Disciple of Griselbrand", |a| matches!(a, Action::ActivateAbility { object_id, sacrifice, .. } if *object_id == disciple && *sacrifice == Some(c)));
                    assert_eq!(t.lives(), had, "nothing is gained before it resolves");
                    t.resolve_top();
                    gains[at(who)] = toughness;
                }
                Life::Paraselene(n) => {
                    for k in 0..n { t.put("Intangible Virtue", [P0, P1][k % 2]); }
                    t.start();
                    t.play_through(who, "Paraselene", &[]);
                    gains[at(who)] = i32::try_from(n).unwrap();
                }
                Life::Noble(target) => {
                    let noble = t.put("Falkenrath Noble", who);
                    t.start();
                    t.play_through(who, "Lightning Bolt", &[obj(noble)]);
                    t.choose(&Target::Player(target));
                    assert_eq!(t.lives(), had, "nothing is lost before it resolves");
                    t.resolve_top();
                    // A player at 1 who loses it and gains it lives: nobody
                    // loses in the middle of a resolution (704.4).
                    gains[at(target)] -= 1;
                    gains[at(who)] += 1;
                }
                Life::Maw => {
                    let land = t.put("Forest", foe);
                    t.start();
                    t.play_through(who, "Maw of the Mire", &[obj(land)]);
                    gains[at(who)] = 4;
                }
                Life::Ghoul(toughness) => {
                    // Its first strike kills what has a toughness of 3 or
                    // less; the last point of a 1/4 is Geistflame's.
                    let ghoul = t.put("Abattoir Ghoul", who);
                    let c = sized(&mut t, foe, 1, toughness);
                    let beside = t.put("Kalonian Tusker", foe);
                    t.start();
                    t.reach(Step::CombatDamage, &[ghoul], &[(c, ghoul)]);
                    if toughness == 4 { t.play_through(who, "Geistflame", &[obj(c)]); }
                    assert_eq!((t.zone(c), t.lives()), (Some(Zone::Graveyard), had), "nothing is gained before it resolves\n{}", t.log());
                    t.resolve_top();
                    gains[at(who)] = toughness;
                    // One it dealt no damage to.
                    if had[at(who)] + toughness > 0 {
                        t.play_through(foe, "Doom Blade", &[obj(beside)]);
                        assert_eq!(t.stack(), []);
                    }
                }
                Life::Demon(target) => {
                    t.put("Bloodgift Demon", who);
                    t.start();
                    while t.state.awaiting_action.is_none() { t.pass(); }
                    t.choose(&Target::Player(target));
                    assert_eq!((t.state.step, t.state.active_player, t.lives()), (Step::Upkeep, who, had));
                    let held = t.zones().hand[at(target)].len();
                    t.resolve_top();
                    assert_eq!(t.zones().hand[at(target)].len(), held + 1);
                    gains[at(target)] = -1;
                }
                Life::Fiend => {
                    let youth = t.put("Cloistered Youth", who);
                    t.with(youth, |y| y.is_transformed = true);
                    t.start();
                    t.reach(Step::EndStep, &[], &[]);
                    assert_eq!(t.lives(), had);
                    t.resolve_top();
                    gains[at(who)] = -1;
                }
                Life::Shovel(target, creature) => {
                    let shovel = t.put("Graveyard Shovel", who);
                    t.graveyard(if creature { "Grizzly Bears" } else { "Divination" }, target);
                    t.graveyard(if creature { "Divination" } else { "Grizzly Bears" }, other(target));
                    t.start();
                    t.rich();
                    t.activate(who, shovel, 0, &[Target::Player(target)]);
                    t.resolve_top();
                    t.answer_all();
                    assert_eq!(t.zones().graveyard[at(target)], []);
                    if creature { gains[at(who)] = 2; }
                }
                Life::Scavenger(died) => {
                    let bears = t.put("Grizzly Bears", foe);
                    t.start();
                    if died { t.play_through(who, "Doom Blade", &[obj(bears)]); }
                    t.play_through(who, "Hollowhenge Scavenger", &[]);
                    assert_eq!((t.stack().len(), t.lives()), (usize::from(died), had));
                    if died { t.resolve_top(); gains[at(who)] = 5; }
                }
            }
            let lives = [had[0] + gains[0], had[1] + gains[1]];
            assert_eq!(t.lives(), lives, "{what:?}\n{}", t.log());
            let lost = [P0, P1].into_iter().find(|&p| lives[at(p)] <= 0);
            assert_eq!((t.over(), t.winner()), (lost.is_some(), lost.map(other)));
        });
}

// ---------------------------------------------------------------------------
// Legends and planeswalkers: 205.4d, 306.2, 306.5b
// ---------------------------------------------------------------------------

/// CR 205.4d: "Any permanent with the supertype 'legendary' is subject to
/// the state-based action for legendary permanents, also called the 'legend
/// rule' (see rule 704.5j)": "If two or more legendary permanents with the
/// same name are controlled by the same player, that player chooses one of
/// them, and the rest are put into their owners' graveyards."
///
/// Garruk's two faces have two names. A permanent that is no legend is
/// subject to nothing, however many there are.
#[test]
fn every_legend_but_the_one_its_controller_keeps_goes_to_its_owners_graveyard() {
    let mut names: Vec<String> = printed().into_iter().filter(|c| c.is("Legendary")).map(|c| c.name).collect();
    assert_eq!(names, ["Garruk Relentless", "Geist of Saint Traft", "Grimgrin, Corpse-Born", "Grimoire of the Dead",
        "Liliana of the Veil", "Mikaeus, the Lunarch", "Olivia Voldaren"], "every legend of the pool");
    names.push("Walking Corpse".into());
    names.push("Intangible Virtue".into());
    every("none to three of each legendary permanent of the pool, or of a creature or an enchantment that is none, under each player at once, in either player's turn, all but one of each player's three owned by them; one of a Garruk's three having its other face up, or none; and each of those that may be kept",
        |e| {
            let name = e.one(&names);
            let active = e.one(&[P0, P1]);
            let many = [e.of(4), e.of(4)];
            let legend = !matches!(&name[..], "Walking Corpse" | "Intangible Virtue");
            // One Garruk with his other face up is of another name.
            let turned = name == "Garruk Relentless" && many[0] > 0 && e.yes();
            let mut t = Table::new(Step::PrecombatMain, active);
            for p in [P0, P1] { t.put("Glorious Anthem", p); } // so that Mikaeus, without a counter, lives
            let mut theirs: [Vec<ObjectId>; 2] = Default::default();
            for p in [P0, P1] {
                for k in 0..many[at(p)] {
                    // The third of a player's is the other player's card.
                    let c = t.put(&name, if k == 2 { other(p) } else { p });
                    t.with(c, |c| { c.controller = p; });
                    // Each told apart by what is on it, which it keeps.
                    if !t.is_a(c, CardType::Planeswalker) { t.with(c, |c| { c.counters.insert(CounterType::Study, u32::try_from(k).unwrap() + 1); }); }
                    if turned && p == P0 && k == 0 { t.with(c, |c| { c.is_transformed = true; }); }
                    theirs[at(p)].push(c);
                }
            }
            t.start();

            let mut stay: BTreeSet<ObjectId> = theirs.iter().flatten().copied().collect();
            for p in [active, other(active)] {
                let of_one_name: Vec<ObjectId> = theirs[at(p)][usize::from(turned && p == P0)..].to_vec();
                if !legend || of_one_name.len() < 2 { continue; }
                let kept = e.one(&of_one_name);
                let (who, ask) = t.prompt();
                assert_eq!(who, p, "that player chooses");
                let ResolutionChoiceKind::ChooseTarget { options, .. } = &ask else { panic!("{ask:?}") };
                assert_eq!(options.iter().map(|o| format!("{o:?}")).collect::<BTreeSet<_>>(), of_one_name.iter().map(|&c| format!("{:?}", obj(c))).collect(), "one of them");
                t.choose(&obj(kept));
                stay.retain(|c| *c == kept || !of_one_name.contains(c));
            }
            assert_eq!(t.holder(), active, "and nothing else is asked");
            for (p, k, &c) in theirs.iter().enumerate().flat_map(|(p, cs)| cs.iter().enumerate().map(move |(k, c)| (p, k, c))) {
                if stay.contains(&c) {
                    assert_eq!((t.there(c), at(t.state.get_object(c).unwrap().controller)), (true, p), "{}", t.log());
                    if !t.is_a(c, CardType::Planeswalker) { assert_eq!(t.counters(c, CounterType::Study), u32::try_from(k).unwrap() + 1); }
                } else {
                    let owner = if k == 2 { 1 - p } else { p };
                    assert!(t.zones().graveyard[owner].contains(&c), "in its owner's graveyard\n{}", t.log());
                }
            }
            assert_eq!(t.zones().graveyard.iter().flatten().count(), theirs.iter().flatten().count() - stay.len());
        });
}

/// CR 306.2: "When a planeswalker spell resolves, its controller puts it
/// onto the battlefield under their control." 306.5b: it "enters with a
/// number of loyalty counters on it equal to its printed loyalty number",
/// 3 for either of the pool's, whatever it had when it left (122.2).
#[test]
fn every_planeswalker_enters_under_its_casters_control_with_its_printed_loyalty() {
    every("each planeswalker of the pool, cast by either player in their main phase; then dealt one damage or not and a loyalty ability of it activated or not; then in its owner's hand again, returned there by Lost in the Mist or destroyed by Bramblecrush and brought back by Creeping Renaissance, and cast again",
        |e| {
            let name = e.one(&["Garruk Relentless", "Liliana of the Veil"]);
            let who = e.one(&[P0, P1]);
            let foe = other(who);
            let (hurt, used, destroyed) = (e.yes(), e.yes(), e.yes());
            let mut t = Table::new(Step::PrecombatMain, who);
            for p in [P0, P1] { t.library("Forest", p, 3); }
            t.start();
            let enters = |t: &mut Table, walker: ObjectId| {
                t.rich();
                t.cast(who, walker, &[]);
                assert_eq!(t.stack(), [On::Spell(walker)]);
                t.resolve_top();
                let is = t.state.get_object(walker).unwrap();
                assert_eq!((is.zone, is.controller, is.is_transformed), (Zone::Battlefield, who, false));
                assert_eq!(is.counters.iter().filter(|(_, &n)| n > 0).map(|(&k, &n)| (k, n)).collect::<Vec<_>>(), [(CounterType::Loyalty, 3)], "{name}");
                assert!(t.is_a(walker, CardType::Planeswalker) && !t.state.is_creature(walker, reg()));
                assert_eq!((t.holder(), t.state.stack.len()), (who, 0));
            };
            let walker = t.hand(name, who);
            enters(&mut t, walker);

            let mut loyalty = 3;
            if hurt { t.play_through(foe, "Geistflame", &[obj(walker)]); loyalty -= 1; }
            t.resolve_to(0);
            // Liliana's first is "+1", and so is the first of Garruk's other
            // face, which he shows with two counters; the second he prints is
            // "0: Create a 2/2 green Wolf creature token."
            if used {
                let index = match (name, hurt) { ("Liliana of the Veil", _) => 0, (_, false) => 1, _ => 10 };
                t.activate(who, walker, index, &[]);
                t.resolve_top();
                loyalty += u32::from(index != 1);
                assert_eq!(t.tokens().len(), usize::from(index != 0));
            }
            t.answer_all();
            assert_eq!(t.counters(walker, CounterType::Loyalty), loyalty, "{}", t.log());
            if destroyed {
                t.play_through(who, "Bramblecrush", &[obj(walker)]);
                assert_eq!(t.zone(walker), Some(Zone::Graveyard));
                t.play_through(who, "Creeping Renaissance", &[]);
                let of_type = t.answers().into_iter().find(|a| matches!(a, ResolvedChoice::ChosenIndex(_, l) if l == "Planeswalker")).expect("a permanent type");
                t.answer(of_type);
            } else {
                let thought = t.play(who, "Think Twice", &[]);
                // "Counter target spell. Return target permanent to its
                // owner's hand": asked one after the other.
                let mist = t.play(foe, "Lost in the Mist", &[]);
                while t.state.awaiting_action.is_some() {
                    let of_the_spell = matches!(&t.prompt().1, ResolutionChoiceKind::ChooseTarget { options, .. } | ResolutionChoiceKind::ChooseTargetSet { options, .. } if options.contains(&obj(thought)));
                    t.choose(&obj(if of_the_spell { thought } else { walker }));
                }
                assert_eq!(t.stack(), [On::Spell(thought), On::Spell(mist)]);
                t.resolve_top();
            }
            assert_eq!((t.zone(walker), t.counters(walker, CounterType::Loyalty)), (Some(Zone::Hand), 0), "{}", t.log());
            enters(&mut t, walker);
        });
}

// ---------------------------------------------------------------------------
// Counters: 122.1, 122.2
// ---------------------------------------------------------------------------

const KINDS: [CounterType; 6] = [CounterType::PlusOnePlusOne, CounterType::MinusOneMinusOne, CounterType::Loyalty,
    CounterType::Slime, CounterType::Study, CounterType::Hatchling];

/// CR 122.1: "A counter is a marker placed on an object or player that
/// modifies its characteristics and/or interacts with a rule, ability, or
/// effect. [...] Counters with the same name or description are
/// interchangeable." So each thing that puts a counter on something, takes
/// one off or counts them has to do with those of its name and no others.
///
/// Beside the counters a permanent is made for it has some of another kind.
/// None of the pool's cards puts them there, but the rules allow it, and an
/// ability that miscounts them would miscount its own.
#[test]
fn every_ability_that_has_to_do_with_counters_has_to_do_with_those_of_its_name() {
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Does {
        /// "{T}: Put a +1/+1 counter on Mikaeus."
        MikaeusGrows,
        /// "{T}, Remove a +1/+1 counter from Mikaeus: Put a +1/+1 counter on
        /// each other creature you control."
        MikaeusGives,
        /// "Put a study counter on Grimoire of the Dead."
        Study,
        /// "Remove three study counters from Grimoire of the Dead and
        /// sacrifice it".
        Read,
        /// "Put a hatchling counter on this creature. Then if there are five
        /// or more hatchling counters on it, remove all of them and
        /// transform it."
        Hatch,
        /// "put a slime counter on this enchantment, then create a green
        /// Ooze creature token" as large as there are.
        Slime,
        /// Liliana's "+1" and "-2".
        LilianaUp,
        LilianaDown,
        /// Damage "causes that many loyalty counters to be removed" (CR
        /// 120.3c).
        Damage,
    }
    use CounterType::{Hatchling, Loyalty, PlusOnePlusOne, Slime, Study};
    let all = [(Does::MikaeusGrows, "Mikaeus, the Lunarch", PlusOnePlusOne), (Does::MikaeusGives, "Mikaeus, the Lunarch", PlusOnePlusOne),
        (Does::Study, "Grimoire of the Dead", Study), (Does::Read, "Grimoire of the Dead", Study), (Does::Hatch, "Ludevic's Test Subject", Hatchling),
        (Does::Slime, "Gutter Grime", Slime), (Does::LilianaUp, "Liliana of the Veil", Loyalty), (Does::LilianaDown, "Liliana of the Veil", Loyalty),
        (Does::Damage, "Liliana of the Veil", Loyalty)];
    every("each ability of the pool that puts counters of one name on its source, takes them off or counts them, and damage to a planeswalker; the source having none to six of that name, and one or three of each other name or none of any other; of either player's",
        |e| {
            let (does, name, own) = e.one(&all);
            let who = e.one(&[P0, P1]);
            let n = u32::try_from(e.of(7)).unwrap();
            let others: Vec<CounterType> = KINDS.into_iter().filter(|&k| k != own).collect();
            let (beside, m) = match e.of(1 + 2 * others.len()) { 0 => (None, 0), k => (Some(others[(k - 1) / 2]), if k % 2 == 0 { 3 } else { 1 }) };
            // A creature is as large as it says with its +1/+1 and -1/-1
            // counters; let it live. A planeswalker without loyalty is dead.
            if own == Loyalty && n == 0 { return; }

            let mut t = Table::new(Step::PrecombatMain, who);
            for p in [P0, P1] { t.library("Forest", p, 3); }
            let source = t.put(name, who);
            t.with(source, |s| {
                s.counters.clear();
                s.counters.insert(own, n);
                if let Some(k) = beside { s.counters.insert(k, m); }
            });
            t.state.until_end_of_turn.push(TemporaryEffect::ModifyPT { target: source, power_mod: 0, toughness_mod: 9 });
            let bears = t.put("Grizzly Bears", who);
            let card = t.hand("Forest", who);
            t.start();
            type Marks = std::collections::BTreeMap<CounterType, u32>;
            // As many +1/+1 as -1/-1 counters go together (704.5q).
            let settled = |mut of: Marks| -> Marks {
                let both = of.get(&PlusOnePlusOne).copied().unwrap_or(0).min(of.get(&CounterType::MinusOneMinusOne).copied().unwrap_or(0));
                for k in [PlusOnePlusOne, CounterType::MinusOneMinusOne] { if let Some(n) = of.get_mut(&k) { *n -= both; } }
                of.retain(|_, n| *n > 0);
                of
            };
            let mut ought: Marks = [(own, n)].into();
            if let Some(k) = beside { ought.insert(k, m); }
            ought = settled(ought);
            let n = ought.get(&own).copied().unwrap_or(0);
            let mine = |t: &Table| -> Marks {
                t.state.get_object(source).unwrap().counters.iter().filter(|(_, &n)| n > 0).map(|(&k, &n)| (k, n)).collect()
            };
            let index = match does { Does::MikaeusGives | Does::Read | Does::LilianaDown => 1, _ => 0 };
            let short = match does { Does::MikaeusGives => n < 1, Does::Read => n < 3, Does::LilianaDown => n < 2, _ => false };
            t.rich();
            if short {
                let offered = t.legal().actions.iter().any(|a| matches!(a, Action::ActivateAbility { object_id, ability_index, .. }
                    | Action::ActivateLoyaltyAbility { object_id, ability_index, .. } if *object_id == source && *ability_index == index));
                assert!(!offered, "{does:?} with {n} of its name and {m} of {beside:?}");
                return;
            }
            let mut size = (2, 2);
            match does {
                Does::Slime => {
                    t.play_through(who, "Doom Blade", &[obj(bears)]);
                    t.resolve_top();
                    ought.insert(own, n + 1);
                    let ooze = t.tokens();
                    assert_eq!((ooze.len(), t.pt(ooze[0])), (1, (i32::try_from(n + 1).unwrap(), i32::try_from(n + 1).unwrap())));
                    assert_eq!(mine(&t), ought, "{}", t.log());
                    return;
                }
                Does::Damage => { t.play_through(who, "Geistflame", &[obj(source)]); ought.insert(own, n - 1); }
                Does::LilianaDown => { t.activate(who, source, index, &[Target::Player(other(who))]); ought.insert(own, n - 2); }
                _ => {
                    t.activate(who, source, index, &[]);
                    if does == Does::Study { assert_eq!(t.zone(card), Some(Zone::Graveyard), "the only card there is to discard"); }
                    match does {
                        // Paid before it does anything (CR 602.2b).
                        Does::MikaeusGives => { ought.insert(own, n - 1); }
                        Does::LilianaUp => { ought.insert(own, n + 1); }
                        Does::Read => { assert_eq!((t.zone(source), mine(&t).len()), (Some(Zone::Graveyard), 0)); return; }
                        _ => {}
                    }
                    ought = settled(ought);
                    if t.there(source) { assert_eq!(mine(&t), ought, "{does:?} as it is paid for\n{}", t.log()); }
                    t.resolve_top();
                    t.answer_all();
                    match does {
                        Does::MikaeusGrows | Does::Study => { ought.insert(own, n + 1); }
                        Does::MikaeusGives => size = (3, 3),
                        Does::Hatch => {
                            ought.insert(own, if n + 1 >= 5 { 0 } else { n + 1 });
                            assert_eq!(t.state.get_object(source).unwrap().is_transformed, n + 1 >= 5);
                        }
                        _ => {}
                    }
                }
            }
            t.answer_all();
            ought = settled(ought);
            if own == Loyalty && !ought.contains_key(&Loyalty) { assert_eq!((t.zone(source), mine(&t).len()), (Some(Zone::Graveyard), 0)); return; }
            assert_eq!(mine(&t), ought, "{does:?}\n{}", t.log());
            assert_eq!(t.pt(bears), size);
            // What modifies a characteristic: only +1/+1 and -1/-1 do.
            if t.state.is_creature(source, reg()) && does != Does::Hatch {
                let count = |k| i32::try_from(ought.get(&k).copied().unwrap_or(0)).unwrap();
                let by = count(PlusOnePlusOne) - count(CounterType::MinusOneMinusOne);
                assert_eq!(t.pt(source), (by, by + 9));
            }
        });
}

// ---------------------------------------------------------------------------
// A new object: 122.2, 400.7, 403.4
// ---------------------------------------------------------------------------

/// What an object may have about it that it is not printed with.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Memory { Damage, Counters, UntilEndOfTurn, Aura, Equipment, Shield, Taken }

/// How an object leaves the battlefield and comes back.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Trip {
    /// Silent Departure, and its owner casts it again.
    Hand,
    /// Doom Blade, and Unburial Rites.
    Graveyard,
    /// Grasp of Phantoms, drawn, and cast again.
    Library,
    /// Fiend Hunter exiles it, and is destroyed.
    Exile,
}

/// CR 400.7: "An object that moves from one zone to another becomes a new
/// object with no memory of, or relation to, its previous existence." 403.4:
/// "Whenever a permanent enters the battlefield, it becomes a new object and
/// has no relationship to any previous permanent represented by the same
/// card." 122.2: "Counters on an object are not retained if that object
/// moves from one zone to another."
///
/// The creature that comes back is the one its card prints, as it would be
/// had it never been there; and as the turn ends, what lasted until then
/// ends for the old one and does nothing to it.
#[test]
fn every_permanent_that_comes_back_remembers_nothing_of_what_it_was() {
    #[derive(Clone)]
    struct Now { t: Table, it: ObjectId, gear: Vec<ObjectId>, auras: Vec<ObjectId> }
    let way = Way::new();
    let memories = [Memory::Damage, Memory::Counters, Memory::UntilEndOfTurn, Memory::Aura, Memory::Equipment, Memory::Shield, Memory::Taken];
    every("a Riot Devils of either player's with every set of these about it: a point of damage, a counter, a bonus until end of turn, an Aura, an Equipment, an Aura whose ability has regenerated it once more, that it is a Vampire the other player's Olivia Voldaren has taken; gone to its owner's hand, graveyard or library, or into exile, and back on the battlefield in the same turn",
        |e| {
            let owner = e.one(&[P0, P1]);
            let foe = other(owner);
            let mut now = way.at(0, (owner, None), || {
                let mut t = Table::new(Step::PrecombatMain, owner);
                for p in [P0, P1] { t.library("Forest", p, 6); }
                let it = t.put("Riot Devils", owner);
                t.put("Olivia Voldaren", foe);
                t.start();
                Now { t, it, gear: vec![], auras: vec![] }
            });
            for (k, m) in memories.into_iter().enumerate() {
                let yes = e.yes();
                now = way.at(k + 1, (owner, Some(yes)), || {
                    let mut n = now.clone();
                    if !yes { return n; }
                    let (it, t) = (n.it, &mut n.t);
                    match m {
                        Memory::Damage => { t.play_through(owner, "Geistflame", &[obj(it)]); }
                        Memory::Counters => { t.with(it, |c| { c.counters.insert(CounterType::PlusOnePlusOne, 1); }); }
                        Memory::UntilEndOfTurn => { t.play_through(owner, "Giant Growth", &[obj(it)]); }
                        Memory::Aura => n.auras.push(t.play_through(owner, "Holy Strength", &[obj(it)])),
                        Memory::Equipment => {
                            let fork = t.put("Sharpened Pitchfork", owner);
                            t.rich();
                            t.activate(owner, fork, 0, &[obj(it)]);
                            t.resolve_top();
                            n.gear.push(fork);
                        }
                        Memory::Shield => {
                            n.auras.push(t.play_through(owner, "Skeletal Grimace", &[obj(it)]));
                            t.rich();
                            t.activate(owner, it, 0, &[]);
                            t.resolve_top();
                            assert_eq!(t.state.get_object(it).unwrap().regeneration_shields, 1);
                        }
                        Memory::Taken => {
                            let olivia = t.state.objects_in_id_order().iter().find(|o| o.name == "Olivia Voldaren").unwrap().id;
                            for index in [0, 1] {
                                t.rich();
                                t.activate(foe, olivia, index, &[obj(it)]);
                                t.resolve_top();
                            }
                            assert_eq!(t.state.get_object(it).unwrap().controller, foe, "{}", t.log());
                        }
                    }
                    n
                });
            }
            let Now { mut t, it, gear, auras } = now;
            match e.one(&[Trip::Hand, Trip::Graveyard, Trip::Library, Trip::Exile]) {
                Trip::Hand => {
                    t.play_through(owner, "Silent Departure", &[obj(it)]);
                    assert_eq!(t.zone(it), Some(Zone::Hand));
                    t.rich();
                    t.cast(owner, it, &[]);
                    t.resolve_top();
                }
                Trip::Graveyard => {
                    // The shield saves it once.
                    while t.there(it) { t.play_through(owner, "Doom Blade", &[obj(it)]); }
                    assert_eq!(t.zone(it), Some(Zone::Graveyard));
                    t.play_through(owner, "Unburial Rites", &[obj(it)]);
                }
                Trip::Library => {
                    t.play_through(owner, "Grasp of Phantoms", &[obj(it)]);
                    assert_eq!(t.state.get_player(owner).library_order.first(), Some(&it));
                    t.play_through(owner, "Think Twice", &[]);
                    t.rich();
                    t.cast(owner, it, &[]);
                    t.resolve_top();
                }
                Trip::Exile => {
                    let hunter = t.play_through(owner, "Fiend Hunter", &[]);
                    t.choose(&obj(it));
                    t.resolve_top();
                    t.answer_all();
                    assert_eq!(t.zone(it), Some(Zone::Exile), "{}", t.log());
                    t.play_through(owner, "Doom Blade", &[obj(hunter)]);
                    t.resolve_top();
                }
            }
            // What the card prints, under its owner's control.
            let as_printed = |t: &Table, when: &str| {
                let o = t.state.get_object(it).unwrap();
                assert_eq!((o.zone, o.controller, o.damage_marked, o.regeneration_shields, o.attached_to), (Zone::Battlefield, owner, 0, 0, None), "{when}\n{}", t.log());
                assert!(o.counters.values().all(|&n| n == 0) && !o.tapped, "{when}");
                assert_eq!((t.pt(it), t.state.subtypes_of(it, reg())), ((2, 3), vec!["Devil".to_string()]), "{when}\n{}", t.log());
                assert!(!t.state.has_keyword(it, Keyword::FirstStrike, reg()), "{when}");
                assert!(!t.state.objects_in_id_order().iter().any(|x| x.attached_to == Some(it)), "{when}");
                for &a in &auras { assert_eq!(t.zone(a), Some(Zone::Graveyard), "an Aura on nothing (704.5m)"); }
                for &g in &gear { assert!(t.there(g), "an Equipment stays (301.5c)"); }
            };
            as_printed(&t, "as it comes back");
            assert!(t.state.get_object(it).unwrap().summoning_sick, "it has come under its controller's control this turn");
            t.reach(Step::EndStep, &[], &[]);
            as_printed(&t, "at the end of the turn");
            t.reach(Step::Upkeep, &[], &[]);
            as_printed(&t, "in the next turn");
            assert_eq!(t.state.active_player, foe);
            // Nor has what took the old one a claim to it: taken until end
            // of turn, it goes back to its owner, Olivia Voldaren or none.
            t.reach(Step::PrecombatMain, &[], &[]);
            t.play_through(foe, "Traitorous Blood", &[obj(it)]);
            assert_eq!(t.state.get_object(it).unwrap().controller, foe);
            t.reach(Step::Upkeep, &[], &[]);
            as_printed(&t, "in the turn after");
        });
}

/// CR 400.7d: "An ability of a permanent can reference information about the
/// spell that became that permanent as it resolved, including what costs were
/// paid to cast that spell". Mikaeus "enters with X +1/+1 counters on it".
#[test]
fn every_mikaeus_enters_with_the_x_of_the_spell_that_became_him_and_of_no_other() {
    every("Mikaeus, the Lunarch cast by either player for an X of none to six, with a Glorious Anthem or none; then returned to the hand and cast for an X of none to six again, or returned to the battlefield from the graveyard, where no spell became him",
        |e| {
            let who = e.one(&[P0, P1]);
            let anthem = e.yes();
            let mut t = Table::new(Step::PrecombatMain, who);
            for p in [P0, P1] { t.library("Forest", p, 2); }
            if anthem { t.put("Glorious Anthem", who); }
            t.start();
            let mikaeus = t.hand("Mikaeus, the Lunarch", who);
            let is = |t: &Table, x: u32| {
                let lives = x > 0 || anthem;
                assert_eq!(t.zone(mikaeus), Some(if lives { Zone::Battlefield } else { Zone::Graveyard }), "an X of {x}\n{}", t.log());
                assert_eq!(t.counters(mikaeus, CounterType::PlusOnePlusOne), if lives { x } else { 0 });
                let size = i32::try_from(x).unwrap() + i32::from(anthem);
                if lives { assert_eq!(t.pt(mikaeus), (size, size)); }
            };
            let cast = |t: &mut Table, x: u32| {
                // {X}{W}, with two more than he is cast for.
                t.mana(who, &[(ManaType::White, 1), (ManaType::Colorless, x + 2)]);
                t.cast(who, mikaeus, &[]);
                t.answer(ResolvedChoice::XFunding(mtg_engine::funding::FundingResponse { pool: [(ManaType::Colorless, x)].into(), ..Default::default() }));
                assert_eq!((t.stack(), t.pool(who)), (vec![On::Spell(mikaeus)], [(ManaType::Colorless, 2)].into()), "{}", t.log());
                t.resolve_top();
            };
            let x = u32::try_from(e.of(7)).unwrap();
            cast(&mut t, x);
            is(&t, x);
            match e.of(8) {
                7 => {
                    if t.there(mikaeus) { t.play_through(who, "Doom Blade", &[obj(mikaeus)]); }
                    t.play_through(who, "Unburial Rites", &[obj(mikaeus)]);
                    is(&t, 0);
                }
                again => {
                    if t.there(mikaeus) { t.play_through(who, "Silent Departure", &[obj(mikaeus)]); }
                    else { t.play_through(who, "Creeping Renaissance", &[]); let c = t.answers().into_iter().find(|a| matches!(a, ResolvedChoice::ChosenIndex(_, l) if l == "Creature")).unwrap(); t.answer(c); }
                    assert_eq!(t.zone(mikaeus), Some(Zone::Hand));
                    let again = u32::try_from(again).unwrap();
                    cast(&mut t, again);
                    is(&t, again);
                }
            }
        });
}

// ---------------------------------------------------------------------------
// Whose it is, and since when: 302.6, 301.5d
// ---------------------------------------------------------------------------

/// What happens to a creature in a turn's first main phase.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Event {
    Nothing,
    /// The active player's own spell brings it.
    Enters,
    /// Olivia Voldaren: "Gain control of target Vampire for as long as you
    /// control Olivia Voldaren", which the other player's leaves as she is
    /// exiled.
    OliviaTakes(PlayerId),
    OliviaGoes(PlayerId),
    /// "Gain control of target creature until end of turn. Untap it. It
    /// gains trample and haste until end of turn."
    Traitorous,
    /// Back to its owner's hand.
    Returned,
}

/// CR 302.6: "A creature's activated ability with the tap symbol [...] in its
/// activation cost can't be activated unless the creature has been under its
/// controller's control continuously since their most recent turn began. A
/// creature can't attack unless it has been under its controller's control
/// continuously since their most recent turn began."
///
/// Whether it has been is kept beside the game, and in every main phase and
/// at every declaration of attackers is what decides; and nothing else but
/// haste, which Traitorous Blood gives with the creature.
#[test]
fn every_creature_waits_for_the_first_turn_its_controller_has_it_from_the_start() {
    #[derive(Clone)]
    struct Now {
        t: Table,
        it: ObjectId,
        olivias: [ObjectId; 2],
        /// Who has it, and whether they had it as their turn began; `None`
        /// while it is in its owner's hand.
        held: Option<(PlayerId, bool)>,
        /// Whose Olivias have taken it, the last to do it last: that one's
        /// effect is what tells whose it is (CR 613.7), and as she goes, the
        /// one before.
        by_olivia: Vec<PlayerId>,
    }
    let way = Way::new();
    every("an Avacynian Priest of either player's, there as the game begins or in their hand, over four turns in a row, in each of which first nothing happens or it is cast, taken by either player's Olivia Voldaren, given back as one who took it is exiled, stolen by Traitorous Blood or returned to its owner's hand, as far as the rules let it",
        |e| {
            let owner = e.one(&[P0, P1]);
            let there = e.yes();
            let mut now = way.at(0, (owner, there, None), || {
                // The turn before the first ends.
                let mut t = Table::new(Step::EndStep, P1);
                for p in [P0, P1] { t.library("Forest", p, 5); }
                let it = if there { t.put("Avacynian Priest", owner) } else { t.hand("Avacynian Priest", owner) };
                // It is a Vampire where it is one of a permanent's subtypes
                // Olivia has given it, with a point of damage: let it live.
                for _ in 0..2 { t.put("Glorious Anthem", owner); t.put("Glorious Anthem", other(owner)); }
                let olivias = [P0, P1].map(|p| t.put("Olivia Voldaren", p));
                t.put("Grizzly Bears", owner); // for the Priest to tap, once there is no Olivia
                t.start();
                Now { t, it, olivias, held: there.then_some((owner, true)), by_olivia: vec![] }
            });
            for turn in 0..4 {
                let active = [P0, P1][turn % 2];
                let (held, by_olivia, olivias) = (now.held, now.by_olivia.clone(), now.olivias);
                let mut events = vec![Event::Nothing];
                match held {
                    None => if active == owner { events.push(Event::Enters); },
                    Some((has, _)) => {
                        events.push(Event::Returned);
                        for p in [P0, P1] { if p != has && now.t.there(olivias[at(p)]) { events.push(Event::OliviaTakes(p)); } }
                        events.extend([P0, P1].into_iter().filter(|p| by_olivia.contains(p)).map(Event::OliviaGoes));
                        if active != has { events.push(Event::Traitorous); }
                    }
                }
                let event = e.one(&events);
                now = way.at(1 + turn, (owner, there, Some(event)), || {
                    let mut n = now.clone();
                    let t = &mut n.t;
                    let it = n.it;
                    // The turn begins: what its player has, they have from
                    // the start of it.
                    while !(t.state.active_player == active && t.state.step == Step::PrecombatMain && t.state.awaiting_action.is_none()) { t.onward(&[], &[]); }
                    if let Some((has, ready)) = &mut n.held { if *has == active { *ready = true; } }
                    let check = |t: &mut Table, held: Option<(PlayerId, bool)>, haste: bool, when: &str| {
                        for p in [t.holder(), other(t.holder())] {
                            t.give_priority(p);
                            t.rich();
                            let offered = t.legal().actions.iter().any(|a| matches!(a, Action::ActivateAbility { object_id, .. } if *object_id == it));
                            assert_eq!(offered, held.is_some_and(|(has, ready)| has == p && (ready || haste)), "p{} in turn {turn}, {when}, {held:?}\n{}", p.0, t.log());
                        }
                    };
                    let mut haste = false;
                    match event {
                        Event::Nothing => {}
                        Event::Enters => { t.rich(); t.cast(active, it, &[]); t.resolve_top(); n.held = Some((owner, false)); }
                        Event::OliviaTakes(p) => {
                            for index in [0, 1] { t.rich(); t.activate(p, olivias[at(p)], index, &[obj(it)]); t.resolve_top(); }
                            n.held = Some((p, false));
                            n.by_olivia.push(p);
                        }
                        Event::OliviaGoes(p) => {
                            t.play_through(active, "Swords to Plowshares", &[obj(olivias[at(p)])]);
                            n.by_olivia.retain(|x| *x != p);
                            // Whose it is now had it all along, or has it
                            // from now.
                            let now = n.by_olivia.last().copied().unwrap_or(owner);
                            if held.unwrap().0 != now { n.held = Some((now, false)); }
                        }
                        Event::Traitorous => { t.play_through(active, "Traitorous Blood", &[obj(it)]); n.held = Some((active, false)); haste = true; }
                        Event::Returned => { t.play_through(active, "Silent Departure", &[obj(it)]); n.held = None; n.by_olivia.clear(); }
                    }
                    assert_eq!(t.there(it).then(|| t.state.get_object(it).unwrap().controller), n.held.map(|h| h.0), "{event:?}\n{}", t.log());
                    let after = t.clone();
                    check(t, n.held, haste, "in the main phase");
                    // Asked with a copy, so that the turn goes on from the
                    // active player's priority.
                    *t = after;
                    while !matches!(t.state.awaiting_action, Some(mtg_engine::state::AwaitingAction::DeclareAttackers)) && t.state.step != Step::PostcombatMain { t.pass(); }
                    let may = t.state.step != Step::PostcombatMain && t.may_attack(it);
                    assert_eq!(may, n.held.is_some_and(|(has, ready)| has == active && (ready || haste)), "to attack in turn {turn}, {:?}\n{}", n.held, t.log());
                    // The turn ends, and with it what Traitorous Blood did:
                    // it is again whose it was before.
                    if haste { n.held = Some((by_olivia.last().copied().unwrap_or(owner), false)); }
                    n
                });
            }
        });
}

/// CR 301.5d: "An Equipment's controller is separate from the equipped
/// creature's controller; the two need not be the same. Changing control of
/// the creature doesn't change control of the Equipment, and vice versa. Only
/// the Equipment's controller can activate its abilities. However, if the
/// Equipment grants an ability to the equipped creature (with 'gains' or
/// 'has'), the equipped creature's controller is the only one who can
/// activate that ability."
#[test]
fn every_equipment_stays_its_controllers_whoever_has_the_creature() {
    let equipment: Vec<String> = printed().into_iter().filter(|c| c.subtypes.iter().any(|s| s == "Equipment")).map(|c| c.name).collect();
    every("each Equipment of the pool, controlled by either player, attached to a creature of either player's, in either player's turn; the creature then taken by the active player with Traitorous Blood or not, but for one with hexproof from the Mask of Avacyn, and the turn then over or not",
        |e| {
            let name = e.one(&equipment);
            let (whose, owner, active) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.one(&[P0, P1]));
            let mut has = owner;
            let mut turn_of = active;
            let mut t = Table::new(Step::PrecombatMain, active);
            for p in [P0, P1] { t.library("Forest", p, 3); }
            let devils = t.put("Riot Devils", owner);
            let others = [P0, P1].map(|p| t.put("Grizzly Bears", p));
            let gear = t.put(&name, whose);
            t.with(gear, |g| g.attached_to = Some(devils));
            t.start();
            // Nobody can take one with hexproof.
            if active != owner && name != "Mask of Avacyn" && e.yes() { t.play_through(active, "Traitorous Blood", &[obj(devils)]); has = active; }
            if e.yes() {
                let next = other(active);
                while !(t.state.active_player == next && t.state.step == Step::PrecombatMain && t.state.awaiting_action.is_none()) { t.onward(&[], &[]); }
                has = owner;
                turn_of = next;
            }
            let is = |t: &Table| {
                let g = t.state.get_object(gear).unwrap();
                assert_eq!((g.controller, g.attached_to, t.state.get_object(devils).unwrap().controller), (whose, Some(devils), has), "{name}\n{}", t.log());
            };
            is(&t);
            for p in [turn_of, other(turn_of)] {
                t.give_priority(p);
                t.rich();
                // Equip is "a creature you control" and "as a sorcery".
                let (mut equips, mut thrown) = (BTreeSet::new(), false);
                for a in &t.legal().actions {
                    if let Action::ActivateAbility { object_id, targets, .. } = a {
                        if *object_id == gear { let Target::Object(c) = targets[0] else { panic!("{a:?}") }; equips.insert(c); }
                        thrown |= *object_id == devils;
                    }
                }
                let theirs: BTreeSet<ObjectId> = if p != whose || p != turn_of { [].into() }
                    else { [others[at(p)]].into_iter().chain((has == p).then_some(devils)).collect() };
                assert_eq!(equips, theirs, "p{} equips with {name}\n{}", p.0, t.log());
                // "{T}, Sacrifice Blazing Torch": the creature's controller
                // alone, and only if the Torch is theirs to sacrifice (CR
                // 701.21a). The creature came before, and one stolen has
                // haste.
                assert_eq!(thrown, name == "Blazing Torch" && p == has && p == whose, "p{} throws\n{}", p.0, t.log());
            }
            is(&t);
        });
}

// ---------------------------------------------------------------------------
// Power and toughness: 208.2, 208.2a, 208.4a
// ---------------------------------------------------------------------------

/// CR 208.2a: "The card may have a characteristic-defining ability that sets
/// its power and/or toughness according to some stated condition. [...] This
/// ability functions everywhere, even outside the game."
///
/// Each creature of the pool whose size is counted is as large as its count,
/// on the battlefield as what the game does with its size shows: how much its
/// attack takes, how much damage it bears, and what Swords to Plowshares
/// gives for it; and in a graveyard as Corpse Lunge shows, which "deals
/// damage equal to the exiled card's power". It counts what "you" have, who
/// controls it, and in a graveyard who owns it (CR 109.5). "Creatures you
/// control get +1/+1" makes a permanent larger than its count, and a card in
/// a graveyard no larger: that is no creature (109.2, 403.3).
#[test]
fn every_star_is_what_its_ability_counts_wherever_the_creature_is() {
    every("each creature card of the pool with a star for its size (Boneyard Wurm, Splinterfright, Sturmgeist, Geist-Honored Monk), of either player's, its controller having none to five of what it counts besides and the other player one to three, and a Glorious Anthem or none; attacking alone, dealt one damage less than its size or as much, exiled by Swords to Plowshares, or in its owner's graveyard exiled for Corpse Lunge",
        |e| {
            let name = e.one(&["Boneyard Wurm", "Splinterfright", "Sturmgeist", "Geist-Honored Monk"]);
            let who = e.one(&[P0, P1]);
            let foe = other(who);
            let (n, theirs) = (e.of(6), 1 + e.of(3));
            let anthem = e.yes();
            let read = e.of(4);
            let mut t = Table::new(if read == 0 { Step::BeginCombat } else { Step::PrecombatMain }, who);
            for p in [P0, P1] { t.library("Forest", p, 4); }
            for (p, k) in [(who, n), (foe, theirs)] {
                for _ in 0..k {
                    match name { "Sturmgeist" => t.hand("Forest", p), "Geist-Honored Monk" => t.put("Ambush Viper", p), _ => t.graveyard("Ambush Viper", p) };
                }
                // What none of them counts.
                t.graveyard("Divination", p);
                t.put("Intangible Virtue", p);
            }
            let star = if read == 3 { t.graveyard(name, who) } else { t.put(name, who) };
            // The Monk is a creature of its own, and a Wurm in the graveyard
            // a creature card there.
            let size = match name {
                "Geist-Honored Monk" => n + usize::from(read != 3),
                "Sturmgeist" => n,
                _ => n + usize::from(read == 3),
            } + usize::from(anthem && read != 3);
            if anthem { t.put("Glorious Anthem", who); }
            let size = i32::try_from(size).unwrap();
            t.start();
            if read != 3 && size == 0 { assert_eq!(t.zone(star), Some(Zone::Graveyard), "a toughness of 0 (704.5f)"); return; }
            match read {
                0 => {
                    t.reach(Step::CombatDamage, &[star], &[]);
                    assert_eq!(t.lives()[at(foe)], 20 - size, "{}", t.log());
                    assert_eq!(t.pt(star), (size, size));
                }
                1 => {
                    let lethal = e.yes();
                    t.with(star, |s| s.damage_marked = u32::try_from(size - 1).unwrap());
                    if lethal { t.play_through(foe, "Geistflame", &[obj(star)]); }
                    t.settle();
                    assert_eq!(t.there(star), !lethal, "{}", t.log());
                }
                2 => {
                    t.play_through(foe, "Swords to Plowshares", &[obj(star)]);
                    let mut lives = [20, 20];
                    lives[at(who)] += size;
                    assert_eq!(t.lives(), lives, "{}", t.log());
                }
                _ => {
                    let struck = t.put("Tree of Redemption", foe);
                    t.play(who, "Corpse Lunge", &[obj(struck)]);
                    t.answer(ResolvedChoice::ChosenExileSet(vec![star]));
                    assert_eq!(t.zone(star), Some(Zone::Exile));
                    t.resolve_top();
                    // It is read as it was in the graveyard (CR 608.2h), and
                    // the Lunge was in no hand by then.
                    assert_eq!(t.state.get_object(struck).unwrap().damage_marked, u32::try_from(size).unwrap(), "{}", t.log());
                }
            }
        });
}

/// CR 208.4a: "Effects that set a creature's power and/or toughness to
/// specific values may refer to base power and/or toughness. Other continuous
/// effects may further modify the creature's power and toughness."
///
/// Tree of Redemption: "Exchange your life total with this creature's
/// toughness." Its base toughness becomes the life its controller had, and
/// whatever changes it otherwise does so before and after; their life becomes
/// the toughness it had, all of that counted.
#[test]
fn every_change_to_a_toughness_that_was_set_is_on_top_of_what_it_was_set_to() {
    let changes: [(&str, i32); 4] = [("Giant Growth", 3), ("Holy Strength", 2), ("Dead Weight", -2), ("counters", 2)];
    every("a Tree of Redemption of either player's, their life being 1, 3, 13, 14 or 20, exchanged once or twice; each of Giant Growth, Holy Strength, Dead Weight and two +1/+1 counters not there, there before, or put on it after",
        |e| {
            let who = e.one(&[P0, P1]);
            let life = e.one(&[1, 3, 13, 14, 20]);
            let twice = e.yes();
            let when = changes.map(|_| e.of(3));
            let mut t = Table::new(Step::PrecombatMain, who);
            for p in [P0, P1] { t.library("Forest", p, 2); }
            t.state.get_player_mut(who).life = life;
            let tree = t.put("Tree of Redemption", who);
            t.start();
            let (mut base, mut by, mut lives) = (13, 0, [20, 20]);
            lives[at(who)] = life;
            for round in 0..if twice { 3 } else { 2 } {
                if round > 0 {
                    t.with(tree, |o| o.tapped = false);
                    t.activate(who, tree, 0, &[]);
                    t.resolve_top();
                    (base, lives[at(who)]) = (lives[at(who)], base + by);
                }
                for (&(name, toughness), _) in changes.iter().zip(when).filter(|(_, w)| *w == round + 1) {
                    if base + by <= 0 { break; }
                    if name == "counters" { t.with(tree, |o| { o.counters.insert(CounterType::PlusOnePlusOne, 2); }); }
                    else { t.play_through(who, name, &[obj(tree)]); }
                    by += toughness;
                    if base + by <= 0 { break; }
                }
                // Dead of what it was set to before anything else is put on.
                assert_eq!(t.lives(), lives, "{}", t.log());
                if base + by <= 0 { t.settle(); assert_eq!(t.zone(tree), Some(Zone::Graveyard), "{}", t.log()); return; }
                assert_eq!(t.pt(tree).1, base + by, "set to {base} and {by} more\n{}", t.log());
            }
        });
}
