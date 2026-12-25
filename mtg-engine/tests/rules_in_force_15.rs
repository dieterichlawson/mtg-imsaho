//! Ranges of the rules of priority, costs, damage, counters, the zones and
//! what a permanent is (117 to 405 of the Comprehensive Rules in force,
//! effective November 6, 2026) that only the prover had ranged over, one
//! engine function at a time with its neighbours stood in for. Here every
//! function is the shipped one: every combination of what each test says it
//! ranges over, played through the engine's own game loop, every action one
//! the engine offers, and what must come of it worked out from the rule.
mod common;
#[path = "common/every.rs"]
mod every;
#[path = "common/table.rs"]
mod table;

use common::*;
use every::every;
use mtg_engine::actions::{Action, ResolvedChoice, Target};
use mtg_engine::state::ResolutionChoiceKind;
use mtg_engine::types::*;
use std::collections::BTreeSet;
use table::*;

// ---------------------------------------------------------------------------
// Where the cards are: 121.1, 400.1, 400.5, 401.2, 402.1, 404.1, 405.1
// ---------------------------------------------------------------------------

/// A board and where the rules say each of its objects is.
#[derive(Clone)]
struct Kept {
    t: Table,
    z: Zones,
    lives: [i32; 2],
    tokens: BTreeSet<ObjectId>,
    /// Whether a creature died this turn.
    died: bool,
    /// Whether a loyalty ability of Liliana's was activated this turn: one
    /// may be (CR 606.3).
    liliana: bool,
}

/// One way the pool has of moving cards, with what it is aimed at or chosen
/// for it.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Move {
    /// Think Twice: "Draw a card."
    Draw,
    /// The same card cast from the graveyard: "Then exile it."
    DrawByFlashback(ObjectId),
    /// Ghoulcaller's Bell: "Each player mills a card."
    MillBoth,
    /// Cellar Door: "Target player puts the bottom card of their library
    /// into their graveyard. If it's a creature card, you create a 2/2 black
    /// Zombie creature token."
    MillFromTheBottom(PlayerId),
    /// Grasp of Phantoms: "Put target creature on top of its owner's
    /// library."
    ToTheTop(ObjectId),
    /// Silent Departure: "Return target creature to its owner's hand."
    ToTheHand(ObjectId),
    /// Doom Blade: "Destroy target nonblack creature."
    Destroy(ObjectId),
    /// Swords to Plowshares: "Exile target creature. Its controller gains
    /// life equal to its power."
    Exile(ObjectId),
    /// Unburial Rites: "Return target creature card from your graveyard to
    /// the battlefield."
    Return(ObjectId),
    /// Purify the Grave: "Exile target card from a graveyard."
    ExileFromAGraveyard(ObjectId),
    /// Mulch: "Reveal the top four cards of your library. Put all land cards
    /// revealed this way into your hand and the rest into your graveyard."
    RevealFour,
    /// Forbidden Alchemy: "Look at the top four cards of your library. Put
    /// one of them into your hand and the rest into your graveyard."
    LookAtFour(ObjectId),
    /// Counterspell at a Think Twice, or Dissipate, which exiles it
    /// "instead of putting it into its owner's graveyard".
    Counter(&'static str),
    /// Night Terrors: "Target player reveals their hand. You choose a
    /// nonland card from it. Exile that card."
    ExileFromTheHand(PlayerId, ObjectId),
    /// Memory's Journey at a player and all of their graveyard up to three
    /// cards: "Target player shuffles up to three target cards from their
    /// graveyard into their library."
    ShuffleBack(PlayerId),
    /// Altar's Reap: "As an additional cost to cast this spell, sacrifice a
    /// creature. / Draw two cards."
    Sacrifice(ObjectId),
    /// A creature spell resolves, and a land is played.
    CreatureSpell(ObjectId),
    Land(ObjectId),
    /// Midnight Haunting: "Create two 1/1 white Spirit creature tokens with
    /// flying."
    TwoTokens,
    /// Caravan Vigil: "Search your library for a basic land card, reveal it,
    /// put it into your hand, then shuffle", and with morbid "You may put that
    /// card onto the battlefield instead of putting it into your hand if a
    /// creature died this turn." The card, and whether it is put there.
    Search(Option<ObjectId>, bool),
    /// Liliana of the Veil: "Each player discards a card."
    EachDiscards([Option<ObjectId>; 2]),
}

const FOREST: &[&str] = &["Forest", "Island", "Swamp"];
const CREATURES: &[&str] = &["Grizzly Bears", "Kalonian Tusker", "Savannah Lions", "Coral Merfolk", "Goblin Piker", "Chapel Geist"];

impl Kept {
    /// Each player has a creature, the active player another one that the
    /// other player owns, and in the library, the hand and the graveyard of
    /// each a land, creature cards and others.
    fn new(active: PlayerId) -> Self {
        let mut t = Table::new(Step::PrecombatMain, active);
        for p in [P0, P1] {
            t.put("Grizzly Bears", p);
            for name in ["Forest", "Coral Merfolk", "Dream Twist", "Swamp", "Chapel Geist", "Divination", "Savannah Lions"] { t.library(name, p, 1); }
            for name in ["Savannah Lions", "Think Twice"] { t.graveyard(name, p); }
            for name in ["Goblin Piker", "Island"] { t.hand(name, p); }
            for _ in 0..2 { t.put("Ghoulcaller's Bell", p); t.put("Cellar Door", p); }
        }
        t.put("Liliana of the Veil", active);
        let theirs = t.put("Kalonian Tusker", other(active));
        t.start();
        t.play_through(active, "Traitorous Blood", &[obj(theirs)]);
        assert_eq!(t.state.get_object(theirs).unwrap().controller, active);
        let (z, lives) = (t.zones(), t.lives());
        Self { t, z, lives, tokens: BTreeSet::new(), died: false, liliana: false }
    }
    fn is(&self, id: ObjectId, one_of: &[&str]) -> bool { one_of.contains(&self.t.name(id).as_str()) }
    fn owner(&self, id: ObjectId) -> usize { at(self.t.state.get_object(id).unwrap().owner) }
    fn is_token(&self, id: ObjectId) -> bool { self.tokens.contains(&id) }

    /// Every move `who` may make now, by the rules and the cards' text.
    fn moves(&self, who: PlayerId) -> Vec<Move> {
        let z = &self.z;
        let creatures: Vec<ObjectId> = z.battlefield.keys().copied().filter(|&c| self.is_token(c) || self.is(c, CREATURES)).collect();
        let mut m = vec![Move::Draw, Move::MillBoth, Move::MillFromTheBottom(P0), Move::MillFromTheBottom(P1),
            Move::Counter("Counterspell"), Move::Counter("Dissipate"), Move::ShuffleBack(P0), Move::ShuffleBack(P1), Move::TwoTokens];
        let mine = &z.graveyard[at(who)];
        // Two of the same card with no target are one line of the menu.
        m.extend(mine.iter().find(|&&c| self.is(c, &["Think Twice"])).map(|&c| Move::DrawByFlashback(c)));
        // The Zombies a Cellar Door makes are black.
        m.extend(creatures.iter().filter(|&&c| !self.t.name(c).starts_with("Zombie")).map(|&c| Move::Destroy(c)));
        m.extend(creatures.iter().map(|&c| Move::Exile(c)));
        m.extend(creatures.iter().filter(|c| z.battlefield[c] == who).map(|&c| Move::Sacrifice(c)));
        m.extend(z.graveyard.iter().flatten().map(|&c| Move::ExileFromAGraveyard(c)));
        // The top four: the first of them and the last.
        let four: Vec<ObjectId> = z.library[at(who)].iter().take(4).copied().collect();
        m.extend(four.first().map(|&c| Move::LookAtFour(c)));
        m.extend(four.last().filter(|_| four.len() > 1).map(|&c| Move::LookAtFour(c)));
        if who == self.t.state.active_player {
            m.extend(creatures.iter().flat_map(|&c| [Move::ToTheTop(c), Move::ToTheHand(c)]));
            m.extend(mine.iter().filter(|&&c| self.is(c, CREATURES)).map(|&c| Move::Return(c)));
            m.push(Move::RevealFour);
            for p in [P0, P1] {
                m.extend(z.hand[at(p)].iter().filter(|&&c| !self.is(c, FOREST)).map(|&c| Move::ExileFromTheHand(p, c)));
            }
            m.extend(z.hand[at(who)].iter().filter(|&&c| self.is(c, CREATURES)).map(|&c| Move::CreatureSpell(c)));
            if self.t.state.get_player(who).land_plays_remaining > 0 {
                m.extend(z.hand[at(who)].iter().filter(|&&c| self.is(c, FOREST)).map(|&c| Move::Land(c)));
            }
            m.push(Move::Search(None, false));
            // Two of the same land are one choice.
            for name in FOREST {
                let Some(&c) = z.library[at(who)].iter().find(|&&c| self.is(c, &[*name])) else { continue };
                m.push(Move::Search(Some(c), false));
                if self.died { m.push(Move::Search(Some(c), true)); }
            }
            let [first, last] = [P0, P1].map(|p| (z.hand[at(p)].first().copied(), z.hand[at(p)].last().copied()));
            if !self.liliana { m.extend([Move::EachDiscards([first.0, last.1]), Move::EachDiscards([first.1, last.0])]); }
        }
        m
    }

    /// `who` draws `n` cards: "A player draws a card by putting the top card
    /// of their library into their hand" (CR 121.1).
    fn draw(&mut self, who: PlayerId, n: usize) {
        for _ in 0..n {
            let top = self.z.library[at(who)].remove(0);
            self.z.hand[at(who)].insert(top);
        }
    }
    /// From the battlefield to the pile or the hand of its owner; a token
    /// that is there "ceases to exist" (CR 111.7).
    fn leaves(&mut self, id: ObjectId, to: impl FnOnce(&mut Zones, usize)) {
        self.z.battlefield.remove(&id).expect("there");
        if !self.is_token(id) { let owner = self.owner(id); to(&mut self.z, owner); }
    }
    /// The last `n` cards of `p`'s graveyard got there at once, and may lie
    /// in any order (CR 404.3): as they do.
    fn any_order(&mut self, p: PlayerId, n: usize) {
        let is = self.t.zones().graveyard[at(p)].clone();
        let pile = &mut self.z.graveyard[at(p)];
        assert_eq!(is.len(), pile.len());
        // The spell that put them there went on top of them.
        let these = pile.len() - 1 - n..pile.len() - 1;
        assert_eq!(is[these.clone()].iter().collect::<BTreeSet<_>>(), pile[these.clone()].iter().collect::<BTreeSet<_>>());
        pile[these.clone()].copy_from_slice(&is[these]);
    }
    /// `p`'s library has been shuffled: these cards in any order.
    fn shuffled(&mut self, p: PlayerId) {
        let is = self.t.zones().library[at(p)].clone();
        let library = &mut self.z.library[at(p)];
        assert_eq!(is.iter().collect::<BTreeSet<_>>(), library.iter().collect::<BTreeSet<_>>(), "the same cards");
        *library = is;
    }

    /// `who` casts a card dealt to them for it: "When a spell is cast, the
    /// physical card is put on the stack" (CR 405.1), on top.
    fn cast(&mut self, who: PlayerId, name: &str, targets: &[Target]) -> ObjectId {
        let card = self.t.hand(name, who);
        self.z.hand[at(who)].insert(card);
        self.cast_this(who, card, targets);
        card
    }
    fn cast_this(&mut self, who: PlayerId, card: ObjectId, targets: &[Target]) {
        self.t.rich();
        self.t.cast(who, card, targets);
        self.z.hand[at(who)].remove(&card);
        self.z.graveyard[at(who)].retain(|&c| c != card);
        self.z.stack.push(card);
        self.holds("cast");
        assert_eq!(self.t.stack().last(), Some(&On::Spell(card)));
    }
    /// The spell on top of the stack resolves, up to a question.
    fn resolve(&mut self) { self.t.resolve_top(); }
    /// The spell that has resolved, or was countered, is put on top of its
    /// owner's graveyard (CR 404.1, 608.2n), after all it did.
    fn done(&mut self, spell: ObjectId) {
        assert_eq!(self.z.stack.pop(), Some(spell));
        let owner = self.owner(spell);
        self.z.graveyard[owner].push(spell);
    }
    /// The ability that was activated is on the stack "without any card
    /// associated with it" (CR 405.1), and resolves.
    fn ability(&mut self, who: PlayerId, source: ObjectId, index: usize, targets: &[Target]) {
        self.t.rich();
        self.t.activate(who, source, index, targets);
        self.holds("activated");
        assert_eq!(self.t.stack(), [On::Ability(source)]);
        self.t.resolve_top();
    }
    /// The tokens that are new, `n` of them, under `who`'s control.
    fn new_tokens(&mut self, who: PlayerId, n: usize) {
        let new: Vec<ObjectId> = self.t.tokens().into_iter().filter(|t| !self.z.battlefield.contains_key(t)).collect();
        assert_eq!(new.len(), n);
        for t in new { self.z.battlefield.insert(t, who); self.tokens.insert(t); }
    }
    fn holds(&self, when: &str) {
        assert_eq!(self.t.zones(), self.z, "{when}\n{}", self.t.log());
        assert_eq!(self.t.lives(), self.lives, "{when}\n{}", self.t.log());
    }

    /// "Players can't look at [...] the order of cards in a library" (CR
    /// 401.2): what each player is shown is the same whatever that order is.
    fn shows_no_order(&self) {
        let shown = |t: &Table, to: PlayerId| serde_json::to_value(mtg_engine::view::GameView::for_player(&t.state, to, reg())).unwrap();
        let mut turned = self.t.clone();
        for p in [P0, P1] { turned.state.get_player_mut(p).library_order.reverse(); }
        for to in [P0, P1] { assert_eq!(shown(&turned, to), shown(&self.t, to), "p{} is shown the order of a library", to.0); }
    }

    fn after(mut self, who: PlayerId, m: Move) -> Self {
        let source = |k: &Self, name: &str| *k.z.battlefield.iter().find(|(id, &c)| c == who && k.t.name(**id) == name
            && !k.t.state.get_object(**id).unwrap().tapped).expect("ready").0;
        match m {
            Move::Draw => {
                let spell = self.cast(who, "Think Twice", &[]);
                self.resolve();
                self.draw(who, 1);
                self.done(spell);
            }
            Move::DrawByFlashback(card) => {
                self.cast_this(who, card, &[]);
                self.resolve();
                self.draw(who, 1);
                self.z.stack.pop();
                self.z.exile.insert(card);
            }
            Move::MillBoth => {
                let bell = source(&self, "Ghoulcaller's Bell");
                self.ability(who, bell, 0, &[]);
                for p in [0, 1] {
                    let top = self.z.library[p].remove(0);
                    self.z.graveyard[p].push(top);
                }
            }
            Move::MillFromTheBottom(p) => {
                let door = source(&self, "Cellar Door");
                self.ability(who, door, 0, &[Target::Player(p)]);
                let bottom = self.z.library[at(p)].pop().unwrap();
                self.z.graveyard[at(p)].push(bottom);
                self.new_tokens(who, usize::from(self.is(bottom, CREATURES)));
            }
            Move::ToTheTop(c) => {
                let spell = self.cast(who, "Grasp of Phantoms", &[obj(c)]);
                self.resolve();
                self.leaves(c, |z, owner| z.library[owner].insert(0, c));
                self.done(spell);
            }
            Move::ToTheHand(c) => {
                let spell = self.cast(who, "Silent Departure", &[obj(c)]);
                self.resolve();
                self.leaves(c, |z, owner| { z.hand[owner].insert(c); });
                self.done(spell);
            }
            Move::Destroy(c) => {
                let spell = self.cast(who, "Doom Blade", &[obj(c)]);
                self.resolve();
                self.leaves(c, |z, owner| z.graveyard[owner].push(c));
                self.died = true;
                self.done(spell);
            }
            Move::Exile(c) => {
                let spell = self.cast(who, "Swords to Plowshares", &[obj(c)]);
                self.lives[at(self.z.battlefield[&c])] += self.t.pt(c).0;
                self.resolve_as(|k| k.leaves(c, |z, _| { z.exile.insert(c); }));
                self.done(spell);
            }
            Move::Return(c) => {
                let spell = self.cast(who, "Unburial Rites", &[obj(c)]);
                self.resolve();
                self.z.graveyard[at(who)].retain(|&x| x != c);
                self.z.battlefield.insert(c, who);
                self.done(spell);
            }
            Move::ExileFromAGraveyard(c) => {
                let spell = self.cast(who, "Purify the Grave", &[obj(c)]);
                self.resolve();
                for g in &mut self.z.graveyard { g.retain(|&x| x != c); }
                self.z.exile.insert(c);
                self.done(spell);
            }
            Move::RevealFour => {
                let spell = self.cast(who, "Mulch", &[]);
                self.resolve();
                let n = self.z.library[at(who)].len().min(4);
                let four: Vec<ObjectId> = self.z.library[at(who)].drain(..n).collect();
                let (lands, rest): (Vec<ObjectId>, Vec<ObjectId>) = four.into_iter().partition(|&c| self.is(c, FOREST));
                self.z.hand[at(who)].extend(lands);
                self.z.graveyard[at(who)].extend(&rest);
                self.done(spell);
                self.any_order(who, rest.len());
            }
            Move::LookAtFour(c) => {
                let spell = self.cast(who, "Forbidden Alchemy", &[]);
                self.resolve();
                let n = self.z.library[at(who)].len().min(4);
                // One card is no choice.
                if n > 1 { self.t.answer(ResolvedChoice::ChosenCard(c)); }
                let rest: Vec<ObjectId> = self.z.library[at(who)].drain(..n).filter(|&x| x != c).collect();
                self.z.hand[at(who)].insert(c);
                self.z.graveyard[at(who)].extend(&rest);
                self.done(spell);
                self.any_order(who, rest.len());
            }
            Move::Counter(name) => {
                let thought = self.cast(who, "Think Twice", &[]);
                let counter = self.cast(who, name, &[obj(thought)]);
                self.resolve();
                self.z.stack.pop();
                if name == "Counterspell" { self.done(thought); } else { self.z.stack.pop(); self.z.exile.insert(thought); }
                let owner = self.owner(counter);
                self.z.graveyard[owner].push(counter);
            }
            Move::ExileFromTheHand(p, c) => {
                let spell = self.cast(who, "Night Terrors", &[Target::Player(p)]);
                self.resolve();
                if self.t.state.awaiting_action.is_some() { self.t.choose(&obj(c)); }
                self.z.hand[at(p)].remove(&c);
                self.z.exile.insert(c);
                self.done(spell);
            }
            Move::ShuffleBack(p) => {
                let cards: Vec<ObjectId> = self.z.graveyard[at(p)].iter().take(3).copied().collect();
                let spell = self.t.hand("Memory's Journey", who);
                self.t.rich();
                self.t.cast(who, spell, &[Target::Player(p)]);
                if !cards.is_empty() { self.t.answer(ResolvedChoice::ChosenTargetSet(cards.iter().map(|&c| obj(c)).collect())); }
                self.z.stack.push(spell);
                self.holds("cast");
                self.resolve();
                self.z.graveyard[at(p)].retain(|c| !cards.contains(c));
                self.z.library[at(p)].extend(cards);
                self.done(spell);
                self.shuffled(p);
            }
            Move::Sacrifice(c) => {
                let spell = self.t.hand("Altar's Reap", who);
                self.t.rich();
                self.t.give_priority(who);
                self.t.act_on(who, "Altar's Reap", |a| matches!(a, Action::CastSpell { object_id, sacrifice, .. } if *object_id == spell && *sacrifice == Some(c)));
                self.leaves(c, |z, owner| z.graveyard[owner].push(c));
                self.died = true;
                self.z.stack.push(spell);
                self.holds("the creature is sacrificed as the spell is cast");
                self.resolve();
                self.draw(who, 2);
                self.done(spell);
            }
            Move::CreatureSpell(c) => {
                self.cast_this(who, c, &[]);
                self.resolve();
                self.z.stack.pop();
                self.z.battlefield.insert(c, who);
            }
            Move::Land(c) => {
                self.t.give_priority(who);
                self.t.act(who, &Action::PlayLand { object_id: c });
                self.z.hand[at(who)].remove(&c);
                self.z.battlefield.insert(c, who);
                assert_eq!(self.t.holder(), who);
            }
            Move::TwoTokens => {
                let spell = self.cast(who, "Midnight Haunting", &[]);
                self.resolve();
                self.new_tokens(who, 2);
                self.done(spell);
            }
            Move::Search(found, onto) => {
                let spell = self.cast(who, "Caravan Vigil", &[]);
                self.resolve();
                // With no land there is nothing to choose.
                if self.z.library[at(who)].iter().any(|&c| self.is(c, FOREST)) { self.t.answer(ResolvedChoice::ChosenTarget(found.map(obj))); }
                if self.died && found.is_some() { self.t.answer(ResolvedChoice::YesNoDecision(onto)); }
                self.z.library[at(who)].retain(|&c| Some(c) != found);
                if onto { self.z.battlefield.extend(found.map(|c| (c, who))); } else { self.z.hand[at(who)].extend(found); }
                self.done(spell);
                self.shuffled(who);
            }
            Move::EachDiscards(cards) => {
                let liliana = source(&self, "Liliana of the Veil");
                self.liliana = true;
                self.ability(who, liliana, 0, &[]);
                for p in [who, other(who)] {
                    let Some(card) = cards[at(p)] else { continue };
                    if self.z.hand[at(p)].len() > 1 {
                        assert_eq!(self.t.prompt().0, p);
                        self.t.answer(ResolvedChoice::ChosenCard(card));
                    }
                    self.z.hand[at(p)].remove(&card);
                    self.z.graveyard[at(p)].push(card);
                }
            }
        }
        self.holds(&format!("p{} has done {m:?}", who.0));
        self
    }
    /// What is asked of `f` is read as the board stands before the
    /// resolution, and is so after it.
    fn resolve_as(&mut self, f: impl FnOnce(&mut Self)) { f(self); self.resolve(); }
}

/// CR 400.1: "A zone is a place where objects can be during a game. [...]
/// Each player has their own library, hand, and graveyard. The other zones
/// are shared by all players." 400.5: "The order of objects in a library, in
/// a graveyard, or on the stack can't be changed except when effects or
/// rules allow it." 401.2, 402.1, 404.1 and 405.1 say what goes into each and
/// where in it, 121.1 what a draw is, and 403.3 that "Every object on the
/// battlefield is a permanent".
///
/// Where every object is, each pile in its order, is kept beside the game
/// from the cards' text and the rules alone, and is what the engine has after
/// each cast and activation and after each resolution. After the first of
/// the two moves nobody is shown any library's order.
#[test]
fn every_two_moves_leave_every_other_card_where_and_in_the_order_it_was() {
    let way = Way::new();
    every("either player's main phase, each player with a creature, cards of each kind in the library, the hand and the graveyard, and the active player with a creature the other owns; two after the other of every way of twenty-one kinds the pool has of moving a card, by either player as the rules let them, at each target",
        |e| {
            let active = e.one(&[P0, P1]);
            let mut now = way.at(0, (active, None), || Kept::new(active));
            for n in 1..=2 {
                let who = e.one(&[P0, P1]);
                let m = e.one(&now.moves(who));
                now = way.at(n, (who, Some(m)), || {
                    let then = now.clone().after(who, m);
                    if n == 1 { then.shows_no_order(); }
                    then
                });
            }
        });
}

// ---------------------------------------------------------------------------
// A turn, and who has priority in it: 117.2, 117.2c, 117.3a, 117.4, 402.2
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
enum Fight { None, Unblocked, Blocked }

/// Somebody was asked something: whose turn and which step, who, what, and
/// how much was on the stack; and how the game stood then.
#[derive(Clone, PartialEq, Debug)]
struct Asked { active: PlayerId, step: Step, who: PlayerId, what: &'static str, stack: usize, as_it_stood: Stood }

#[derive(Clone, PartialEq, Debug, Default)]
struct Stood {
    lives: [i32; 2],
    /// The active player's library, graveyard and hand.
    library: usize,
    graveyard: usize,
    hand: usize,
    /// A creature of each player that was tapped as the turn began.
    tapped: [bool; 2],
    attacker_tapped: bool,
    marked: [u32; 2],
    corpse: Option<(i32, i32)>,
}

/// CR 117.2: "Other kinds of abilities and actions are automatically
/// generated or performed by the game rules, or are performed by players
/// without receiving priority." 117.2c: "Turn-based actions happen
/// automatically when certain steps or phases begin. They're dealt with
/// before a player would receive priority." 117.3a: "The active player
/// receives priority at the beginning of most steps and phases, after any
/// turn-based actions [...] have been dealt with and abilities that trigger
/// at the beginning of that phase or step have been put on the stack. No
/// player receives priority during the untap step. Players usually don't get
/// priority during the cleanup step". 117.4: both passing resolves the top
/// of the stack or ends the step. 402.2: "as part of their cleanup step, the
/// player must discard excess cards down to the maximum hand size."
///
/// The whole turn is written down before it is played: each time either
/// player is asked anything, in order, with what the turn's own actions have
/// done to the game by then.
#[test]
fn every_turn_asks_whom_the_rules_name_after_the_turn_has_done_its_part() {
    every("either player's turn; in their upkeep the abilities of none to two Curses of the Bloody Tome on them, one of each player's; no attacker, or one with first strike or without, blocked or not; an Unholy Fiend of neither player's, of theirs or of the other's; five to eight cards in hand as the turn begins; and a creature that dies as the turn's effects end, or none",
        |e| {
            let a = e.one(&[P0, P1]);
            let o = other(a);
            let curses = [e.yes(), e.yes()];
            let fight = e.one(&[Fight::None, Fight::Unblocked, Fight::Blocked]);
            let first_strike = fight != Fight::None && e.yes();
            let fiend = e.one(&[None, Some(a), Some(o)]);
            let hand = 5 + e.of(4);
            let dies = e.yes();

            // The other player's turn ends, and this one begins.
            let mut t = Table::new(Step::EndStep, o);
            for p in [P0, P1] { t.library("Kindercatch", p, 9); }
            // Two of the cards in hand are cast if a creature is to die.
            for _ in 0..hand - if dies { 2 } else { 0 } { t.hand("Kindercatch", a); }
            let spells = if dies { vec![t.hand("Giant Growth", a), t.hand("Dead Weight", a)] } else { vec![] };
            for land in ["Forest", "Swamp"] { t.put(land, a); }
            let bears = [P0, P1].map(|p| { let b = t.put("Grizzly Bears", p); t.with(b, |b| b.tapped = true) });
            let corpse = t.put("Walking Corpse", o);
            let tusker = t.put("Kalonian Tusker", a);
            if first_strike { t.put_on("Sharpened Pitchfork", a, tusker); }
            let crab = t.put("Fortress Crab", o);
            for (p, _) in [a, o].into_iter().zip(curses).filter(|c| c.1) {
                attach_curse_to_player(&mut t.state, reg(), "Curse of the Bloody Tome", p, a);
            }
            if let Some(p) = fiend {
                let youth = t.put("Cloistered Youth", p);
                t.with(youth, |y| y.is_transformed = true);
            }
            t.start();
            t.pass();

            // What the rules have happen.
            let mut now = Stood { lives: [20, 20], library: 9, hand, tapped: [true, true], corpse: Some((2, 2)), ..Stood::default() };
            now.tapped[at(a)] = false;
            let mut asks = Vec::new();
            let steps = STEPS.into_iter().filter(|s| fight != Fight::None || !matches!(s, Step::DeclareBlockers | Step::CombatDamage));
            for step in steps.chain([Step::Cleanup, Step::Cleanup]) {
                let mut stack = 0;
                let hits = u32::from(first_strike);
                for part in 0..=if step == Step::CombatDamage { hits } else { 0 } {
                    let mut ask = |now: &Stood, who, what, stack| asks.push(Asked { active: a, step, who, what, stack, as_it_stood: now.clone() });
                    // The turn's own action, and what triggers.
                    match step {
                        Step::Upkeep => stack = curses.iter().filter(|&&c| c).count(),
                        Step::Draw => { now.library -= 1; now.hand += 1; }
                        Step::DeclareAttackers => { ask(&now, a, "attackers", 0); now.attacker_tapped = fight != Fight::None; }
                        Step::DeclareBlockers => ask(&now, o, "blockers", 0),
                        Step::CombatDamage => {
                            // First strike deals its damage in the first of
                            // two steps, and the Crab without it in the
                            // second (CR 510.4).
                            if part == 0 { if fight == Fight::Unblocked { now.lives[at(o)] -= 3; } else { now.marked[1] = 3; } }
                            if part == hits && fight == Fight::Blocked { now.marked[0] = 1; }
                        }
                        Step::EndStep => stack = usize::from(fiend == Some(a)),
                        Step::Cleanup => {
                            if now.hand > 7 {
                                ask(&now, a, "discard", 0);
                                now.graveyard += now.hand - 7;
                                now.hand = 7;
                            }
                            now.marked = [0, 0];
                            // A 2/2 with +3/+3 until end of turn and -2/-2.
                            // Its death gives the players priority, and
                            // another cleanup step follows (514.3a).
                            if !(dies && now.corpse.is_some()) { continue; }
                            now.corpse = None;
                        }
                        _ => {}
                    }
                    let mut to_cast: Vec<(i32, i32)> = if dies && step == Step::PrecombatMain { vec![(5, 5), (3, 3)] } else { vec![] };
                    to_cast.reverse();
                    let mut resolving = None;
                    // A round of priority, and another after each resolution.
                    loop {
                        ask(&now, a, "priority", stack);
                        if stack == 0 && !to_cast.is_empty() {
                            resolving = to_cast.pop();
                            stack = 1;
                            now.hand -= 1;
                            ask(&now, a, "priority", stack);
                        }
                        ask(&now, o, "priority", stack);
                        if stack == 0 { break; }
                        stack -= 1;
                        match step {
                            Step::Upkeep => { now.library -= 2; now.graveyard += 2; }
                            Step::EndStep => now.lives[at(a)] -= 1,
                            _ => {
                                now.corpse = resolving.take();
                                // The instant; the Aura is on the Corpse.
                                if now.corpse == Some((5, 5)) { now.graveyard += 1; }
                            }
                        }
                    }
                }
            }
            // The Aura goes to the graveyard with the Corpse, or rather in
            // the check after it, before anybody has priority.
            if dies { for ask in asks.iter_mut().filter(|k| k.step == Step::Cleanup && k.what == "priority") { ask.as_it_stood.graveyard += 1; } }
            let mut then = now.clone();
            then.graveyard += usize::from(dies);
            then.tapped[at(o)] = false;
            asks.push(Asked { active: o, step: Step::Upkeep, who: o, what: "priority", stack: 0, as_it_stood: then });

            // And the turn as the engine plays it.
            let mut to_cast = spells.into_iter();
            let mut next = to_cast.next();
            let mut asked = Vec::new();
            mtg_engine::engine::resume_game_loop(&mut t.state, reg(), |s, who, legal| {
                if s.active_player == o && s.step == Step::EndStep { return Action::PassPriority; }
                use mtg_engine::state::AwaitingAction as A;
                let is = |id: ObjectId| s.get_object(id).unwrap();
                let pile = |z: Zone| s.objects_in_zone(z, a).len();
                asked.push(Asked { active: s.active_player, step: s.step, who, stack: s.stack.len(),
                    what: match &s.awaiting_action {
                        None => "priority", Some(A::DeclareAttackers) => "attackers", Some(A::DeclareBlockers { .. }) => "blockers",
                        Some(A::DiscardToHandSize { .. }) => "discard", Some(other) => panic!("{other:?}"),
                    },
                    as_it_stood: Stood {
                        lives: [P0, P1].map(|p| s.get_player(p).life),
                        library: s.get_player(a).library_order.len(), graveyard: s.get_player(a).graveyard_order.len(), hand: pile(Zone::Hand),
                        tapped: bears.map(|b| is(b).tapped), attacker_tapped: is(tusker).tapped,
                        marked: [is(tusker).damage_marked, is(crab).damage_marked],
                        corpse: (is(corpse).zone == Zone::Battlefield)
                            .then(|| (s.effective_power(corpse, reg()).unwrap(), s.effective_toughness(corpse, reg()).unwrap())),
                    } });
                if s.active_player == o { return Action::AbandonGame; }
                match asked.last().unwrap().what {
                    "attackers" => Action::DeclareAttackers {
                        attackers: if fight == Fight::None { vec![] } else { vec![(tusker, o)] }, planeswalker_attacks: vec![] },
                    "blockers" => Action::DeclareBlockers { assignments: if fight == Fight::Blocked { vec![(crab, tusker)] } else { vec![] } },
                    "discard" => legal.set_prompt.as_ref().map(|p| p.answer(p.options[..p.min].to_vec())).unwrap(),
                    _ => match next.filter(|_| s.step == Step::PrecombatMain && who == a && s.stack.is_empty()) {
                        Some(spell) => {
                            next = to_cast.next();
                            legal.actions.iter().find(|x| matches!(x, Action::CastSpell { object_id, targets, .. }
                                if *object_id == spell && *targets == [obj(corpse)])).expect("offered").clone()
                        }
                        None => Action::PassPriority,
                    },
                }
            });
            for (k, (is, ought)) in asked.iter().zip(&asks).enumerate() { assert_eq!(is, ought, "the {k}th time anybody is asked\n{}", t.log()); }
            assert_eq!(asked.len(), asks.len(), "{:?}", asked.last());
        });
}

// ---------------------------------------------------------------------------
// Before anybody has priority: 117.2a, 117.2d, 117.5, 117.3b, 117.3c
// ---------------------------------------------------------------------------

/// What the last thing was before a player would get priority.
#[derive(Clone, Copy, PartialEq, Debug)]
enum After {
    /// A Lightning Bolt of this player's resolved.
    Resolution(PlayerId),
    /// The Mayor was sacrificed for the cost of an ability, or of a spell.
    Activation,
    Cast,
    CombatDamage,
    /// "Until end of turn" effects ended in the cleanup step.
    Cleanup,
}

/// CR 117.5: "Each time a player would get priority, the game first performs
/// all applicable state-based actions as a single event [...], then repeats
/// this process until no state-based actions are performed. Then triggered
/// abilities are put on the stack [...]. These steps repeat in order until no
/// further state-based actions are performed and no abilities trigger. Then
/// the player who would have received priority does so." 117.2a: "Triggered
/// abilities can trigger at any time, including while a spell is being cast,
/// an ability is being activated, or a spell or ability is resolving."
/// 117.2d: state-based actions are "dealt with before a player would receive
/// priority".
///
/// A Mayor of Avabruck dies, and with him what lives by him: a Selfless
/// Cathar with one damage marked, once it is a 1/1 again; then an Angelic
/// Overseer with three damage marked, indestructible while its controller
/// has a Human; then the Aura on her. Whoever watches creatures die sees
/// each death; nobody has priority before all of it is done and all of what
/// triggered is on the stack; and then the player the rules name has it.
#[test]
fn every_death_that_follows_from_a_death_is_done_before_anybody_has_priority() {
    every("a Mayor of Avabruck of either player's, in either player's turn, who dies as a Lightning Bolt of either player's resolves, as the cost of an ability, as the cost of a spell, in combat, or as the turn's effects end in the cleanup step; with him a creature that lives by his bonus or none, one that is indestructible while there is a Human or none, and an Aura on that or none; each player with a Lumberknot, a Falkenrath Noble or neither watching",
        |e| {
            let whose = e.one(&[P0, P1]);
            let active = e.one(&[P0, P1]);
            let after = e.one(&[After::Resolution(P0), After::Resolution(P1), After::Activation, After::Cast, After::CombatDamage, After::Cleanup]);
            let cathar = e.yes();
            let overseer = e.yes();
            let aura = overseer && e.yes();
            let watching = [P0, P1].map(|_| e.one(&[None, Some("Lumberknot"), Some("Falkenrath Noble")]));

            let step = match after { After::CombatDamage => Step::BeginCombat, After::Cleanup => Step::EndStep, _ => Step::PrecombatMain };
            let mut t = Table::new(step, active);
            for p in [P0, P1] { t.library("Forest", p, 5); }
            let mayor = t.put("Mayor of Avabruck", whose);
            let mut die = vec![mayor];
            if cathar {
                let c = t.put("Selfless Cathar", whose);
                // The damage a turn has dealt is gone when its effects end
                // (CR 514.2).
                die.push(t.with(c, |c| c.damage_marked = u32::from(after != After::Cleanup)));
            }
            let mut flight = None;
            if overseer {
                let o = t.put("Angelic Overseer", whose);
                die.push(t.with(o, |o| o.damage_marked = 3));
                if aura { flight = Some(t.put_on("Holy Strength", whose, o)); t.with(o, |o| o.damage_marked = 5); }
            }
            let watchers = [P0, P1].map(|p| watching[at(p)].map(|name| {
                let w = t.put(name, p);
                t.with(w, |w| { w.counters.insert(CounterType::PlusOnePlusOne, 1); })
            }));
            let outlet = (after == After::Activation).then(|| t.put("Grimgrin, Corpse-Born", whose));
            // In combat the Mayor meets a creature he does not kill, which
            // attacks if it is not his own player's turn.
            let foe = (after == After::CombatDamage).then(|| t.put("Fortress Crab", other(whose)));
            if after == After::Cleanup {
                // -1/-1 for each creature of that player's, and +3/+3 for the
                // Mayor until end of turn. The damage goes with that, so the
                // Overseer has nothing to die of.
                attach_curse_to_player(&mut t.state, reg(), "Curse of Death's Hold", other(whose), whose);
                t.state.until_end_of_turn.push(mtg_engine::state::TemporaryEffect::ModifyPT { target: mayor, power_mod: 3, toughness_mod: 3 });
                die.truncate(1 + usize::from(cathar));
                flight = None;
            }
            t.start();

            let mut below = vec![];
            let mut holder = active;
            match after {
                After::Resolution(p) => {
                    t.play(p, "Lightning Bolt", &[obj(mayor)]);
                    t.resolve_top();
                }
                After::Activation => {
                    let grimgrin = outlet.unwrap();
                    t.give_priority(whose);
                    t.act_on(whose, "Grimgrin", |a| matches!(a, Action::ActivateAbility { object_id, sacrifice, .. } if *object_id == grimgrin && *sacrifice == Some(mayor)));
                    below.push(On::Ability(grimgrin));
                    holder = whose;
                }
                After::Cast => {
                    let reap = t.hand("Altar's Reap", whose);
                    t.rich();
                    t.give_priority(whose);
                    t.act_on(whose, "Altar's Reap", |a| matches!(a, Action::CastSpell { object_id, sacrifice, .. } if *object_id == reap && *sacrifice == Some(mayor)));
                    below.push(On::Spell(reap));
                    holder = whose;
                }
                After::CombatDamage => {
                    let crab = foe.unwrap();
                    let (attacker, blocker) = if active == whose { (mayor, crab) } else { (crab, mayor) };
                    t.reach(Step::DeclareBlockers, &[attacker], &[(blocker, attacker)]);
                    t.pass();
                    t.pass();
                }
                After::Cleanup => { t.pass(); t.pass(); }
            }

            // Each ability of the Noble's has a target, chosen as it is put
            // on the stack (CR 603.3d), when all that dies has died.
            let mut expected = below;
            for p in [active, other(active)] {
                let Some(w) = watchers[at(p)] else { continue };
                for _ in &die {
                    if watching[at(p)] == Some("Falkenrath Noble") {
                        for &d in &die { assert_eq!(t.zone(d), Some(Zone::Graveyard), "{} waits for the triggers\n{}", t.name(d), t.log()); }
                        assert_eq!(t.prompt().0, p);
                        t.choose(&Target::Player(other(p)));
                    }
                    expected.push(On::Trigger(w));
                }
            }
            assert_eq!(t.holder(), holder, "who has priority\n{}", t.log());
            assert_eq!(t.stack(), expected, "{}", t.log());
            assert_eq!(t.state.step, match after { After::CombatDamage => Step::CombatDamage, After::Cleanup => Step::Cleanup, _ => step });
            for &d in die.iter().chain(&flight) { assert_eq!(t.zone(d), Some(Zone::Graveyard), "{}\n{}", t.name(d), t.log()); }
            for w in watchers.iter().flatten() { assert!(t.there(*w) && t.counters(*w, CounterType::PlusOnePlusOne) == 1); }
            assert_eq!(t.lives(), [20, 20], "nothing has resolved");

            // What the deaths were worth, once it has: and after each
            // resolution the active player has priority (117.3b).
            while t.state.stack.len() > expected.len() - die.len() * watchers.iter().flatten().count() {
                t.resolve_top();
                assert_eq!(t.holder(), active);
            }
            let n = i32::try_from(die.len()).unwrap();
            let mut lives = [20, 20];
            for p in [P0, P1] {
                match watching[at(p)] {
                    Some("Lumberknot") => assert_eq!(t.counters(watchers[at(p)].unwrap(), CounterType::PlusOnePlusOne), 1 + n.unsigned_abs()),
                    Some(_) => { lives[at(p)] += n; lives[at(other(p))] -= n; }
                    None => {}
                }
            }
            assert_eq!(t.lives(), lives);
        });
}

// ---------------------------------------------------------------------------
// Costs: 118.1, 118.3, 118.3a, 118.8, 118.8a, 405.1
// ---------------------------------------------------------------------------

/// A board on which every card of the pool has what its text asks for:
/// something of each kind and size to target on both sides, and creatures to
/// sacrifice and cards to exile for a cost. No permanent there can make
/// mana: the lands are tapped.
fn board_for_any_card(step: Step, active: PlayerId) -> Table {
    let mut t = Table::new(step, active);
    for p in [P0, P1] { t.library("Kindercatch", p, 5); }
    what_any_card_needs(&mut t);
    t
}

fn what_any_card_needs(t: &mut Table) {
    for p in [P0, P1] {
        for name in ["Grizzly Bears", "Doomed Traveler", "Walking Corpse", "Vampire Interloper", "Chapel Geist", "Kindercatch", "Cobbled Wings", "Intangible Virtue"] {
            t.put(name, p);
        }
        let land = t.put("Forest", p);
        t.with(land, |l| l.tapped = true);
        for name in ["Grizzly Bears", "Walking Corpse", "Walking Corpse", "Chapel Geist", "Dream Twist", "Divination"] { t.graveyard(name, p); }
        let twist = t.hand("Dream Twist", p);
        t.state.move_object(twist, Zone::Exile, reg());
    }
}

/// On to the attack, if this card needs an attacking creature to target: one
/// of the active player's attacks.
fn to_the_attack(t: &mut Table, card: &Printed) {
    if !card.lines.iter().any(|l| l.contains("target attacking creature")) { return; }
    let active = t.state.active_player;
    let bears = t.state.objects_in_id_order().iter().find(|o| o.name == "Grizzly Bears" && o.zone == Zone::Battlefield && o.controller == active).unwrap().id;
    t.reach(Step::DeclareAttackers, &[bears], &[]);
}

/// This card in `who`'s graveyard: the one that is there, or one more. Two of
/// the same with no target are one line of the menu.
fn in_graveyard(t: &mut Table, name: &str, who: PlayerId) -> ObjectId {
    let there = t.state.objects_in_id_order().iter().find(|o| o.name == name && o.zone == Zone::Graveyard && o.owner == who).map(|o| o.id);
    there.unwrap_or_else(|| t.graveyard(name, who))
}

/// CR 118.1: "To pay a cost, a player carries out the instructions specified
/// by the spell, ability, or effect that contains that cost." 118.3: "A
/// player can't pay a cost without having the necessary resources to pay it
/// fully." 118.3a: "Paying mana is done by removing the indicated mana from a
/// player's mana pool." 405.1: "When a spell is cast, the physical card is
/// put on the stack".
///
/// The mana cost is the Oracle record's. Which mana pays for generic mana is
/// the player's to choose: only that it is as much as the cost asks for, and
/// that each colour asked for is among it, is held here.
#[test]
fn every_mana_cost_takes_exactly_its_mana_and_nothing_less_pays_it() {
    let cards: Vec<Printed> = printed().into_iter().filter(|c| c.cost.as_ref().is_some_and(|k| !k.x)).collect();
    let boards = [P0, P1].map(|who| {
        let mut t = board_for_any_card(Step::PrecombatMain, who);
        t.start();
        t
    });
    every("each card of the pool with a mana cost without an {X}, cast by either player in their main phase, or as a creature attacks if it needs one that does, from a pool that has one less than, as many as or one more of each colour the cost asks for, and none to one more than its generic mana of colourless",
        |e| {
            let card = e.one(&cards);
            let who = e.one(&[P0, P1]);
            let mut cost = card.cost.clone().unwrap();
            if card.name == "Blasphemous Act" {
                // "This spell costs {1} less to cast for each creature on
                // the battlefield."
                cost.generic -= 8;
            }
            let mut mana: Vec<(ManaType, u32)> = cost.colored.iter().map(|(&m, &n)| (m, n - 1 + u32::try_from(e.of(3)).unwrap())).collect();
            mana.push((ManaType::Colorless, u32::try_from(e.of(cost.generic as usize + 2)).unwrap()));

            let mut t = boards[at(who)].clone();
            to_the_attack(&mut t, &card);
            // What counters a spell needs one to counter.
            if card.lines[..].first().is_some_and(|l| l.starts_with("Counter target spell")) { t.play(who, "Think Twice", &[]); }
            let below = t.stack();
            let spell = t.hand(&card.name, who);
            t.mana(who, &mana);
            t.mana(other(who), &[(ManaType::Black, 9)]);
            let had = t.pool(who);
            let z = t.zones();
            let cast = t.legal().actions.into_iter().find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell));
            assert_eq!(cast.is_some(), cost.paid_by(&had), "{} for {had:?}", card.name);
            let Some(cast) = cast else { return };
            t.act(who, &cast);
            // What else its casting asks is answered somehow: targets, and
            // the cards of an additional cost.
            t.answer_all();
            let left = t.pool(who);
            let paid: std::collections::BTreeMap<ManaType, u32> = had.iter().map(|(&m, &n)| (m, n - left.get(&m).copied().unwrap_or(0))).collect();
            assert!(cost.paid_by(&paid) && paid.values().sum::<u32>() == cost.value(), "{} took {paid:?}", card.name);
            assert_eq!(t.pool(other(who)), [(ManaType::Black, 9)].into(), "the other player's mana is theirs");
            let mut on = below;
            on.push(On::Spell(spell));
            assert_eq!(t.stack(), on);
            assert!(z.hand[at(who)].contains(&spell) && !t.zones().hand[at(who)].contains(&spell));
        });
}

/// What an action costs besides mana.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Price {
    /// Sacrifice a creature: any, or any other than the source.
    ACreature { other: bool },
    /// Exile this many creature cards from your graveyard.
    CreatureCards(usize),
    /// Exile X cards from your graveyard: any number of them.
    Cards,
    /// Tap this many untapped creatures you control.
    Tap(usize),
    /// Remove this many counters from the source.
    Counters(CounterType, u32),
    /// Discard a card.
    Discard,
    /// Put the top card of your library into your graveyard.
    Mill,
    /// Sacrifice the source itself.
    Itself,
    /// {T} alone.
    Nothing,
}

/// Each additional cost of a spell of the pool (`None`), and each kind of
/// cost an activated ability of it has beside mana (`Some` of which), as the
/// Oracle text has them; whether {T} is part of it.
const PRICES: &[(&str, Option<usize>, Price, bool)] = &[
    ("Altar's Reap", None, Price::ACreature { other: false }, false),
    ("Infernal Plunge", None, Price::ACreature { other: false }, false),
    ("Corpse Lunge", None, Price::CreatureCards(1), false),
    ("Makeshift Mauler", None, Price::CreatureCards(1), false),
    ("Stitched Drake", None, Price::CreatureCards(1), false),
    ("Skaab Goliath", None, Price::CreatureCards(2), false),
    ("Skaab Ruinator", None, Price::CreatureCards(3), false),
    ("Harvest Pyre", None, Price::Cards, false),
    ("Disciple of Griselbrand", Some(0), Price::ACreature { other: false }, false),
    ("Skirsdag Cultist", Some(0), Price::ACreature { other: false }, true),
    ("Grimgrin, Corpse-Born", Some(0), Price::ACreature { other: true }, false),
    ("Skirsdag High Priest", Some(0), Price::Tap(2), true),
    ("Mikaeus, the Lunarch", Some(1), Price::Counters(CounterType::PlusOnePlusOne, 1), true),
    ("Grimoire of the Dead", Some(0), Price::Discard, true),
    ("Grimoire of the Dead", Some(1), Price::Counters(CounterType::Study, 3), true),
    ("Liliana of the Veil", Some(1), Price::Counters(CounterType::Loyalty, 2), false),
    ("Liliana of the Veil", Some(2), Price::Counters(CounterType::Loyalty, 6), false),
    ("Moorland Haunt", Some(1), Price::CreatureCards(1), true),
    ("Deranged Assistant", Some(0), Price::Mill, true),
    ("Selfless Cathar", Some(0), Price::Itself, false),
    ("Brain Weevil", Some(0), Price::Itself, false),
    ("Silverchase Fox", Some(0), Price::Itself, false),
    ("Full Moon's Rise", Some(0), Price::Itself, false),
    ("Traveler's Amulet", Some(0), Price::Itself, false),
    ("Ghost Quarter", Some(1), Price::Itself, true),
    ("Avacynian Priest", Some(0), Price::Nothing, true),
    ("Cellar Door", Some(0), Price::Nothing, true),
    ("Gavony Township", Some(1), Price::Nothing, true),
];

/// CR 118.3: "A player can't pay a cost without having the necessary
/// resources to pay it fully. For example, [...] a permanent that's already
/// tapped can't be tapped to pay a cost." 118.8: "An additional cost is a
/// cost listed in a spell's rules text [...] that its controller must pay at
/// the same time they pay the spell's mana cost". 118.8a: any number of them
/// may be applied; no card of the pool has two or gives another spell one.
///
/// Each thing the pool does for something besides mana, with none to one
/// more than it asks for of what pays for it, and as much and more of the
/// other player's, which pays for nothing: it can be done exactly when there
/// is enough, each way of paying is offered, and what is paid is gone,
/// nothing else with it, before what it is for has happened.
#[test]
fn every_cost_besides_mana_is_paid_whole_and_with_nothing_else_or_not_at_all() {
    every("each spell of the pool with an additional cost and each kind of cost an activated ability of it has besides mana, of either player's; none of what it asks for, or up to one more than enough, the other player having two of each; the source tapped or not; and each choice of what to pay with",
        |e| {
            let (name, index, price, taps) = e.one(PRICES);
            let who = e.one(&[P0, P1]);
            let tapped = index.is_some() && e.yes();
            let mut t = Table::new(Step::PrecombatMain, who);
            for name in ["Grizzly Bears", "Kalonian Tusker"] { t.put(name, other(who)); t.graveyard(name, other(who)); t.hand(name, other(who)); }
            t.library("Forest", other(who), 3);
            t.put("Glorious Anthem", other(who)); // for the Fox, and so that Mikaeus lives without a counter
            t.put("Glorious Anthem", who);
            let source = match index {
                None => t.hand(name, who),
                Some(_) => { let s = t.put(name, who); t.with(s, |s| s.tapped = tapped) }
            };
            let is_creature = index.is_some() && t.state.is_creature(source, reg());
            let need = match price {
                Price::CreatureCards(n) | Price::Tap(n) => n,
                Price::Counters(_, n) => n as usize,
                Price::Cards | Price::Itself | Price::Nothing => 0,
                Price::ACreature { .. } | Price::Discard | Price::Mill => 1,
            };
            let has = if matches!(price, Price::Itself | Price::Nothing) { 0 } else { e.of(need + 2) };
            // What there is to pay with, and what is no such thing.
            let with: Vec<ObjectId> = match price {
                Price::ACreature { .. } => (0..has).map(|_| t.put("Goblin Piker", who)).collect(),
                Price::Tap(_) => {
                    let asleep = t.put("Riot Devils", who);
                    t.with(asleep, |d| d.tapped = true);
                    // "Tap two untapped creatures you control" has no {T}:
                    // one that came this turn may be tapped (CR 302.6).
                    (0..has).map(|_| { let c = t.put("Goblin Piker", who); t.with(c, |c| c.summoning_sick = true) }).collect()
                }
                Price::CreatureCards(_) => { t.graveyard("Divination", who); (0..has).map(|_| t.graveyard("Goblin Piker", who)).collect() }
                Price::Cards => (0..has).map(|k| t.graveyard(["Goblin Piker", "Divination"][k % 2], who)).collect(),
                Price::Discard => (0..has).map(|_| t.hand("Goblin Piker", who)).collect(),
                Price::Mill => t.library("Goblin Piker", who, has),
                Price::Counters(kind, _) => {
                    t.with(source, |s| { s.counters.insert(kind, u32::try_from(has).unwrap()); });
                    vec![]
                }
                Price::Itself | Price::Nothing => vec![],
            };
            // Loyalty may be none only for a planeswalker that is dead.
            if matches!(price, Price::Counters(CounterType::Loyalty, _)) && has == 0 { return; }
            t.start();
            t.state.creature_died_this_turn = true; // for the High Priest
            t.rich();
            let had = t.zones();

            // Every way there is of doing it.
            let offers: Vec<Action> = t.legal().actions.into_iter().filter(|a| match a {
                Action::CastSpell { object_id, .. } => index.is_none() && *object_id == source,
                Action::ActivateAbility { object_id, ability_index, .. } | Action::ActivateLoyaltyAbility { object_id, ability_index, .. } =>
                    *object_id == source && Some(*ability_index) == index,
                _ => false,
            }).collect();
            // A creature that sacrifices "a creature" may be the one.
            let payers = match price {
                Price::ACreature { other: false } if is_creature => { let mut w = with.clone(); w.push(source); w }
                _ => with.clone(),
            };
            let enough = (if matches!(price, Price::Counters(..)) { has } else { payers.len() }) >= need && !(taps && tapped);
            assert_eq!(!offers.is_empty(), enough, "{name} with {has} to pay with: {offers:?}");
            if !enough { return; }

            // One of them, and what it is paid with.
            let mut paid: Vec<ObjectId> = vec![];
            match price {
                Price::ACreature { .. } => {
                    let named: BTreeSet<ObjectId> = offers.iter().map(|a| match a {
                        Action::CastSpell { sacrifice, .. } | Action::ActivateAbility { sacrifice, .. } => sacrifice.expect("a creature is named"),
                        other => panic!("{other:?}"),
                    }).collect();
                    assert_eq!(named, payers.iter().copied().collect(), "each of theirs and nobody else's");
                    let one = e.one(&payers);
                    paid.push(one);
                    t.act_on(who, name, |a| offers.contains(a) && matches!(a, Action::CastSpell { sacrifice, .. } | Action::ActivateAbility { sacrifice, .. } if *sacrifice == Some(one)));
                }
                Price::CreatureCards(_) | Price::Cards | Price::Tap(_) | Price::Discard => {
                    let act = offers[0].clone();
                    t.act(who, &act);
                    paid = answer_with(e, &mut t, &payers, need, price);
                }
                Price::Mill => { let act = offers[0].clone(); t.act(who, &act); paid.push(with[0]); }
                Price::Itself => { let act = offers[0].clone(); t.act(who, &act); paid.push(source); }
                Price::Counters(..) | Price::Nothing => { let act = offers[0].clone(); t.act(who, &act); }
            }
            t.answer_all();

            // It is on the stack, and nothing of what it is for has happened.
            assert_eq!(t.stack(), [if index.is_some() { On::Ability(source) } else { On::Spell(source) }], "{name}");
            assert_eq!(t.holder(), who);
            let mut now = had;
            if index.is_none() { now.hand[at(who)].remove(&source); now.stack.push(source); }
            for &x in &paid {
                match price {
                    Price::ACreature { .. } | Price::Itself => { now.battlefield.remove(&x).expect("there"); now.graveyard[at(who)].push(x); }
                    Price::CreatureCards(_) | Price::Cards => { now.graveyard[at(who)].retain(|&c| c != x); now.exile.insert(x); }
                    Price::Discard => { now.hand[at(who)].remove(&x); now.graveyard[at(who)].push(x); }
                    Price::Mill => { now.library[at(who)].remove(0); now.graveyard[at(who)].push(x); }
                    Price::Tap(_) | Price::Counters(..) | Price::Nothing => {}
                }
            }
            if name == "Grimoire of the Dead" && index == Some(1) {
                // "Remove three study counters from Grimoire of the Dead and
                // sacrifice it".
                now.battlefield.remove(&source);
                now.graveyard[at(who)].push(source);
            }
            if let Price::Counters(kind, n) = price {
                let left = u32::try_from(has).unwrap() - n;
                if t.there(source) { assert_eq!(t.counters(source, kind), left); }
                // A planeswalker that paid its last is gone at once (704.5i).
                if kind == CounterType::Loyalty && left == 0 { now.battlefield.remove(&source); now.graveyard[at(who)].push(source); }
            }
            assert_eq!(t.zones(), now, "{name}\n{}", t.log());
            for o in t.state.objects_in_id_order().iter().filter(|o| o.zone == Zone::Battlefield) {
                let paid_so = o.id == source && taps || matches!(price, Price::Tap(_)) && paid.contains(&o.id);
                assert_eq!(o.tapped, paid_so || o.id == source && tapped || o.name == "Riot Devils", "{}", o.name);
            }
        });
}

/// The cards or creatures a question of a cost asks for: exactly those that
/// can pay it are offered, and one choice of them pays.
fn answer_with(e: &mut every::Every, t: &mut Table, payers: &[ObjectId], need: usize, price: Price) -> Vec<ObjectId> {
    use ResolutionChoiceKind as K;
    let mut paid = Vec::new();
    let mut asked = false;
    loop {
        let Some(mtg_engine::state::AwaitingAction::ResolutionChoice { choice, .. }) = t.state.awaiting_action.clone() else {
            // No more than are needed leave nothing to ask.
            if !asked { assert_eq!(payers.len(), need); paid = payers.to_vec(); }
            return paid;
        };
        let (options, min, max) = match &choice {
            K::ChooseExileFromGraveyard { options, min, max, .. } | K::ChooseObjectSet { options, min, max, .. } => (options.clone(), *min, *max),
            K::ChooseCardFromHand { cards, .. } => (cards.clone(), 1, 1),
            K::ChooseTarget { options, .. } => (options.iter().map(|o| match o { Target::Object(c) => *c, player => panic!("{player:?}") }).collect(), 1, 1),
            _ => { t.answer_somehow(); continue; }
        };
        asked = true;
        assert_eq!(options.iter().collect::<BTreeSet<_>>(), payers.iter().collect::<BTreeSet<_>>(), "{choice:?}");
        assert_eq!((min, max), if price == Price::Cards { (0, payers.len()) } else { (need, need) }, "{choice:?}");
        // Each set of as many as are asked for.
        while paid.len() < max {
            if min == 0 && !e.yes() { break; }
            let from = paid.last().map_or(0, |l| payers.iter().position(|p| p == l).unwrap() + 1);
            let last = payers.len() - max.saturating_sub(paid.len() + 1).min(if min == 0 { 0 } else { usize::MAX });
            if from >= last { break; }
            paid.push(payers[from + e.of(last - from)]);
        }
        t.answer(match choice {
            K::ChooseExileFromGraveyard { .. } => ResolvedChoice::ChosenExileSet(paid.clone()),
            K::ChooseObjectSet { .. } => ResolvedChoice::ChosenObjectSet(paid.clone()),
            K::ChooseTarget { .. } => ResolvedChoice::ChosenTarget(Some(obj(paid[0]))),
            _ => ResolvedChoice::ChosenCard(paid[0]),
        });
    }
}

// ---------------------------------------------------------------------------
// The answer to what order triggered abilities go on the stack in: 603.3b
// ---------------------------------------------------------------------------

/// All there is to a game, to compare with, but its log and the engine's list
/// of what the last action did, which it begins anew with each.
fn all_of(state: &mtg_engine::state::GameState) -> serde_json::Value {
    let mut s = state.clone();
    s.game_log.clear();
    s.forget_events();
    let mut all = serde_json::to_value(&s).expect("a game can be written down");
    // How many answers there have been, the refused among them.
    all.as_object_mut().unwrap().remove("submit_seq");
    all
}

/// The two are the same; or which fields are not.
fn same(is: &serde_json::Value, was: &serde_json::Value, why: &str) {
    if is == was { return; }
    let (is, was) = (is.as_object().unwrap(), was.as_object().unwrap());
    let changed: Vec<String> = is.iter().filter(|(k, v)| was.get(*k) != Some(v)).map(|(k, v)| format!("{k}: {v}, was {}", was[k])).collect();
    panic!("{why}, and yet {}", changed.join("; "));
}

/// CR 603.3b: "each player, in APNAP order, puts each triggered ability they
/// control [...] on the stack in any order they choose". 405.3: "those
/// controlled by the active player are put on lowest, followed by each other
/// player's objects in APNAP order [...]. If a player controls more than one
/// of these objects, that player chooses their relative order on the stack."
///
/// An order is each of them once. Whatever else is answered is no order: the
/// game stands as it did, to the last field, and asks again.
#[test]
fn every_answer_that_is_no_order_of_the_triggers_leaves_the_question_as_it_was() {
    let names = ["Lumberknot", "Murder of Crows", "Village Cannibals", "Galvanic Juggernaut"];
    let way = Way::new();
    every("two to four triggered abilities of different creatures of either player's, set off by one death in either player's turn, the other player having one more or none; answered with every list of numbers from none to the number of abilities, which is past the last, as long as there are abilities or shorter, or one longer for two and three; or with every single number as far as two past the last, and the same again for those that are left",
        |e| {
            let (active, who, more, n) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.yes(), 2 + e.of(3));
            let (t, theirs, one_more, before) = way.at(0, (active, who, more, n), || {
                let mut t = Table::new(Step::PrecombatMain, active);
                let theirs: Vec<ObjectId> = names[..n].iter().map(|name| t.put(name, who)).collect();
                let one_more = more.then(|| t.put("Lumberknot", other(who)));
                let doomed = t.put("Selfless Cathar", P0);
                t.start();
                t.play_through(active, "Lightning Bolt", &[obj(doomed)]);
                let before = all_of(&t.state);
                (t, theirs, one_more, before)
            });
            let mut t = t;
            // The other player's is below if it is their turn, and above, if
            // it is not, once this question is answered.
            let below: Vec<On> = one_more.filter(|_| who != active).map(On::Trigger).into_iter().collect();
            let above: Vec<On> = one_more.filter(|_| who == active).map(On::Trigger).into_iter().collect();
            let asked = |t: &Table, left: &[ObjectId]| match t.prompt() {
                (p, ResolutionChoiceKind::ChooseTriggerOrder { options, details, .. }) => {
                    assert_eq!((p, details.iter().map(|d| d.source).collect::<Vec<_>>()), (who, left.to_vec()));
                    options
                }
                other => panic!("{other:?}"),
            };
            asked(&t, &theirs);
            assert_eq!(t.stack(), below, "nothing of theirs is on the stack before they answer");

            let mut left = theirs;
            let mut on = below;
            if e.yes() {
                let long = e.of(if n < 4 { n + 2 } else { n + 1 });
                let order: Vec<usize> = (0..long).map(|_| e.of(n + 1)).collect();
                t.answer(ResolvedChoice::ChosenOrder(order.clone()));
                if order.iter().copied().collect::<BTreeSet<_>>() != (0..n).collect() || long != n {
                    same(&all_of(&t.state), &before, &format!("{order:?} is no order of {n}"));
                    return;
                }
                on.extend(order.iter().map(|&k| On::Trigger(left[k])));
            } else {
                // One is chosen after the other, until one is left.
                let mut before = before;
                while left.len() > 1 {
                    let options = asked(&t, &left);
                    let k = e.of(left.len() + 2);
                    t.answer(ResolvedChoice::ChosenIndex(k, options.get(k).cloned().unwrap_or_default()));
                    if k >= left.len() {
                        same(&all_of(&t.state), &before, &format!("{k} is none of {}", left.len()));
                        return;
                    }
                    on.push(On::Trigger(left.remove(k)));
                    if left.len() > 1 { assert_eq!(t.stack(), on); }
                    before = all_of(&t.state);
                }
                on.push(On::Trigger(left[0]));
            }
            on.extend(above);
            assert_eq!(t.stack(), on, "the first of an order is put on the stack first");
            assert_eq!(t.holder(), active);
        });
}

// ---------------------------------------------------------------------------
// What may be done with priority, and when: 117.1a, 117.1b, 117.1c, 117.3c,
// 304.5, 305.2
// ---------------------------------------------------------------------------

/// The abilities a card prints that its controller activates and that make
/// no mana: which of its activated abilities each is, and whether it is one
/// to activate only as a sorcery, by the words of the ability, or by the rule
/// of its keyword (702.6a) or of loyalty abilities (606.3).
fn activated(card: &Printed) -> Vec<(usize, bool)> {
    let all = card.lines.iter().filter_map(|l| {
        if l.starts_with("Equip ") || l.starts_with("Equip\u{2014}") { return Some((false, true)); }
        // What is quoted is an ability of something else's.
        let (cost, effect) = l.split('"').next().unwrap().split_once(": ")?;
        Some((effect.contains("Add "), cost.starts_with(['+', '\u{2212}', '0']) || effect.contains("Activate only as a sorcery")))
    });
    all.enumerate().filter(|(_, (mana, _))| !mana).map(|(k, (_, sorcery))| (k, sorcery)).collect()
}

/// The other abilities of the pool that are activated and make no mana: those
/// of a back face, and those another object is given. The card, its cost, the
/// name of what has it here, which of that one's abilities it is, and whether
/// it is a loyalty ability.
const OTHERS: &[(&str, &str, &str, usize, bool)] = &[
    ("Blazing Torch", "{T}, Sacrifice Blazing Torch", "Riot Devils", 1, false),
    ("Bloodline Keeper", "{T}", "Lord of Lineage", 0, false),
    ("Daybreak Ranger", "{R}, {T}", "Nightfall Predator", 1, false),
    ("Evil Twin", "{U}{B}, {T}", "Fortress Crab", 0, false),
    ("Garruk Relentless", "+1", "Garruk, the Veil-Cursed", 10, true),
    ("Garruk Relentless", "\u{2212}1", "Garruk, the Veil-Cursed", 11, true),
    ("Garruk Relentless", "\u{2212}3", "Garruk, the Veil-Cursed", 12, true),
    ("Skeletal Grimace", "{B}", "Savannah Lions", 0, false),
    ("Ulvenwald Mystics", "{G}", "Ulvenwald Primordials", 0, false),
];

/// The same as the Oracle records print them: the card and the cost.
fn others_printed() -> BTreeSet<(String, String)> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../data/oracle_cache.json");
    let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let pool: BTreeSet<&str> = reg().all_names().into_iter().collect();
    json["cards"].as_object().unwrap().iter().filter(|(name, _)| pool.contains(name.as_str())).flat_map(|(name, card)| {
        let quoted = card["oracle_text"].as_str().unwrap_or_default().lines().filter_map(|l| l.split('"').nth(1));
        let behind = card["back_face"]["oracle_text"].as_str().unwrap_or_default().lines().filter(|l| !l.contains('"'));
        quoted.chain(behind).filter_map(|said| said.split_once(": ")).filter(|(_, effect)| !effect.starts_with("Add "))
            .map(|(cost, _)| (name.clone(), cost.to_string())).collect::<Vec<_>>()
    }).collect()
}

/// CR 117.1a: "A player may cast an instant spell any time they have
/// priority. A player may cast a noninstant spell during their main phase any
/// time they have priority and the stack is empty." 117.1b: "A player may
/// activate an activated ability any time they have priority." 117.1c: "A
/// player may take some special actions any time they have priority. A player
/// may take other special actions during their main phase any time they have
/// priority and the stack is empty", as playing a land is (116.2a). 304.5:
/// "If text states that a player may do something 'any time they could cast
/// an instant' or 'only as an instant,' it means only that the player must
/// have priority." 305.2a: a player who has played as many lands as they may
/// this turn can play none.
///
/// The timing each card and ability has is read off its Oracle record: Flash
/// (702.8a), "Activate only as a sorcery", Equip (702.6a) and a loyalty
/// ability (606.3) are the ones that say otherwise than the rules above.
#[test]
fn every_card_and_ability_is_there_to_use_when_the_rules_say_and_at_no_other_time() {
    let cards: Vec<Printed> = printed();
    let of_hand: Vec<&Printed> = cards.iter().collect();
    let on_the_front: Vec<(String, usize, bool)> = cards.iter().filter(|c| !c.is("Instant") && !c.is("Sorcery"))
        .flat_map(|c| activated(c).into_iter().map(|(k, sorcery)| (c.name.clone(), k, sorcery)).collect::<Vec<_>>()).collect();
    assert!(on_the_front.len() > 50, "{on_the_front:?}");
    assert_eq!(OTHERS.iter().map(|o| (o.0.to_string(), o.1.to_string())).collect::<BTreeSet<_>>(), others_printed());
    let sources: Vec<(String, usize, bool)> = on_the_front.iter().cloned().chain(OTHERS.iter().map(|o| (o.2.to_string(), o.3, o.4))).collect();

    struct Offered { spells: BTreeSet<String>, lands: BTreeSet<String>, abilities: BTreeSet<(String, usize, bool)> }
    let way = Way::new();
    let ever = std::cell::RefCell::new(BTreeSet::new());
    every("each card of the pool in hand, and each activated ability of a permanent of the pool that makes no mana, those of a back face and those another object is given among them, its source controlled by the player with priority or by the other; at each step in which a player gets priority, of either player's turn, the one or the other having it, with nothing on the stack or a spell of either player's; a land played that turn or none yet, where there has been a main phase",
        |e| {
            let active = e.one(&[P0, P1]);
            let step = e.one(&STEPS);
            let holder = e.one(&[P0, P1]);
            let under = e.one(&[None, Some(P0), Some(P1)]);
            let past_main = !matches!(step, Step::Upkeep | Step::Draw);
            let played = past_main && e.yes();
            let offered = way.at(0, (active, step, holder, under, played), || {
                // The game goes as far as that first, and then what each
                // card needs is there with it.
                let mut t = Table::new(Step::Upkeep, active);
                for p in [P0, P1] { t.library("Kindercatch", p, 5); }
                let attacker = t.put("Kalonian Tusker", active);
                let land = t.hand("Forest", active);
                t.start();
                if played { t.reach(Step::PrecombatMain, &[], &[]); t.act(active, &Action::PlayLand { object_id: land }); }
                t.reach(step, &[attacker], &[]);
                if let Some(p) = under { t.play(p, "Think Twice", &[]); }
                t.give_priority(holder);
                what_any_card_needs(&mut t);
                let (mut spells, mut lands, mut abilities) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
                // The cards in hand on that board, and the permanents beside
                // each other on a board of their own.
                let mut at_hand = t.clone();
                for c in &of_hand { at_hand.hand(&c.name, holder); }
                at_hand.rich();
                for a in at_hand.legal().actions {
                    match a {
                        Action::CastSpell { object_id, .. } => if at_hand.zone(object_id) == Some(Zone::Hand) { spells.insert(at_hand.name(object_id)); },
                        Action::PlayLand { object_id } => { lands.insert(at_hand.name(object_id)); }
                        _ => {}
                    }
                }
                t.state.creature_died_this_turn = true;
                for (name, ..) in &on_the_front {
                    for p in [P0, P1] {
                        if t.state.objects_in_id_order().iter().any(|o| o.zone == Zone::Battlefield && o.controller == p && o.name == *name) { continue; }
                        let s = t.put(name, p);
                        if name == "Grimoire of the Dead" { t.with(s, |s| { s.counters.insert(CounterType::Study, 3); }); }
                        if name == "Mikaeus, the Lunarch" { t.with(s, |s| { s.counters.insert(CounterType::PlusOnePlusOne, 3); }); }
                        if name == "Liliana of the Veil" { t.with(s, |s| { s.counters.insert(CounterType::Loyalty, 6); }); }
                    }
                }
                for p in [P0, P1] {
                    for front in ["Bloodline Keeper", "Daybreak Ranger", "Garruk Relentless", "Ulvenwald Mystics"] {
                        let s = t.put(front, p);
                        mtg_engine::cards::helpers::apply_transform(&mut t.state, s, reg());
                        if front == "Garruk Relentless" { t.with(s, |s| { s.counters.insert(CounterType::Loyalty, 6); }); }
                    }
                    for (gives, given) in [("Blazing Torch", "Riot Devils"), ("Skeletal Grimace", "Savannah Lions")] {
                        let host = t.put(given, p);
                        t.put_on(gives, p, host);
                    }
                    let crab = t.put("Fortress Crab", other(p));
                    enters_as_copy_of(&mut t.state, reg(), "Evil Twin", p, Some(crab));
                }
                // "Activate only if you control five or more Vampires", and
                // "only if a creature died this turn".
                for p in [P0, P1] { for _ in 0..5 { t.put("Vampire Interloper", p); } }
                t.hand("Divination", holder);
                t.rich();
                for a in t.legal().actions {
                    if let Action::ActivateAbility { object_id, ability_index, .. } | Action::ActivateLoyaltyAbility { object_id, ability_index, .. } = a {
                        let mine = t.state.get_object(object_id).unwrap().controller == holder;
                        let name = t.name(object_id);
                        // Back from the Brink's one ability is offered for
                        // each card, by the number of the card.
                        let index = if name == "Back from the Brink" { 0 } else { ability_index };
                        abilities.insert((name, index, mine));
                    }
                }
                std::rc::Rc::new(Offered { spells, lands, abilities })
            });
            let main = holder == active && matches!(step, Step::PrecombatMain | Step::PostcombatMain) && under.is_none();
            let what = format!("p{} in p{}'s {step:?} with a spell of {under:?} on the stack, {} land played", holder.0, active.0, if played { "a" } else { "no" });
            if e.yes() {
                let card = e.one(&of_hand);
                let is = if card.cost.is_none() { offered.lands.contains(&card.name) } else { offered.spells.contains(&card.name) };
                // A spell to counter another needs one there to be cast.
                let nothing_to_counter = under.is_none() && matches!(&card.name[..], "Counterspell" | "Dissipate" | "Frightful Delusion" | "Lost in the Mist");
                // And "target attacking creature" needs one: the Tusker is
                // one until the combat phase ends (CR 508.1k).
                let attacking = matches!(step, Step::DeclareAttackers | Step::DeclareBlockers | Step::CombatDamage | Step::EndCombat);
                let no_target = nothing_to_counter || !attacking && card.lines.iter().any(|l| l.contains("target attacking creature"));
                let ought = if card.cost.is_none() { main && !played } else { (main || card.at_instant_speed()) && !no_target };
                assert_eq!(is, ought, "{} for {what}", card.name);
                if is { ever.borrow_mut().insert(card.name.clone()); }
            } else {
                let (name, index, sorcery) = e.one(&sources);
                let mine = e.yes();
                // "Exile a creature card from your graveyard and pay its mana
                // cost" and the rest are paid for by what the board has.
                let is = offered.abilities.contains(&(name.clone(), index, mine));
                assert_eq!(is, mine && (main || !sorcery), "ability {index} of {name} for {what}, their own: {mine}");
                if is { ever.borrow_mut().insert(format!("{name}'s {index}")); }
            }
        });
    // Each of them has been there to use at some time: nothing is refused
    // for want of a target or of something to pay with.
    let all: BTreeSet<String> = of_hand.iter().map(|c| c.name.clone()).chain(sources.iter().map(|(name, k, _)| format!("{name}'s {k}"))).collect();
    assert_eq!(all.difference(&ever.borrow()).collect::<Vec<_>>(), Vec::<&String>::new());
}

/// CR 305.2: "A player can normally play one land during their turn". 305.2b:
/// "A player can't play a land, for any reason, if the number of lands the
/// player can play this turn is equal to or less than the number of lands
/// they have already played this turn." A land an effect puts onto the
/// battlefield is not played (305.4).
#[test]
fn every_turn_has_one_land_play_for_its_player_whatever_was_played_before() {
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Land { None, Played, Fetched, Found }
    #[derive(Clone)]
    struct Now { t: Table, played: bool }
    let way = Way::new();
    every("three turns in a row, either player's first; in each main phase the turn's player plays a land if they may, has Ghost Quarter, or in the last turn Caravan Vigil, put one onto the battlefield for them, or none of these",
        |e| {
            let first = e.one(&[P0, P1]);
            let mut now = way.at(0, (first, None), || {
                let mut t = Table::new(Step::Upkeep, first);
                for p in [P0, P1] {
                    t.library("Forest", p, 12);
                    for _ in 0..4 { t.hand("Island", p); }
                    for _ in 0..4 { t.put("Ghost Quarter", p); }
                }
                t.start();
                Now { t, played: false }
            });
            for half in 0..6 {
                let active = if (half / 2) % 2 == 0 { first } else { other(first) };
                let step = if half % 2 == 0 { Step::PrecombatMain } else { Step::PostcombatMain };
                if half % 2 == 0 { now.played = false; }
                let does = e.one(match (now.played, half < 4) {
                    (true, true) => &[Land::None, Land::Fetched],
                    (true, false) => &[Land::None, Land::Fetched, Land::Found],
                    (false, true) => &[Land::None, Land::Fetched, Land::Played],
                    (false, false) => &[Land::None, Land::Fetched, Land::Played, Land::Found],
                });
                now = way.at(1 + half, (first, Some(does)), || {
                    let Now { mut t, mut played } = now.clone();
                    while !(t.state.active_player == active && t.state.step == step) { t.onward(&[], &[]); }
                    let may = |t: &Table, who: PlayerId| {
                        let lands = t.legal().actions.into_iter().filter(|a| matches!(a, Action::PlayLand { .. })).collect::<Vec<_>>();
                        assert_eq!(t.holder(), who);
                        lands
                    };
                    assert_eq!(may(&t, active).is_empty(), played, "half {half}\n{}", t.log());
                    match does {
                        Land::None => {}
                        Land::Played => {
                            let land = may(&t, active)[0].clone();
                            t.act(active, &land);
                            played = true;
                        }
                        Land::Fetched => {
                            let quarter = t.state.objects_in_id_order().iter().find(|o| o.name == "Ghost Quarter" && o.zone == Zone::Battlefield && o.controller == active).unwrap().id;
                            let island = t.put("Island", active);
                            let lands = |t: &Table| t.state.objects_in_id_order().iter().filter(|o| o.zone == Zone::Battlefield && o.controller == active).count();
                            let before = lands(&t);
                            t.rich();
                            t.activate(active, quarter, 1, &[obj(island)]);
                            t.resolve_top();
                            t.answer(ResolvedChoice::YesNoDecision(true));
                            let forest = t.state.get_player(active).library_order[0];
                            t.choose(&obj(forest));
                            assert_eq!((t.there(forest), lands(&t)), (true, before - 1), "{}", t.log());
                        }
                        Land::Found => {
                            // "You may put that card onto the battlefield
                            // instead [...] if a creature died this turn."
                            let bears = t.put("Grizzly Bears", other(active));
                            t.play_through(active, "Doom Blade", &[obj(bears)]);
                            t.play_through(active, "Caravan Vigil", &[]);
                            let forest = t.state.get_player(active).library_order[0];
                            t.choose(&obj(forest));
                            t.answer(ResolvedChoice::YesNoDecision(true));
                            assert_eq!((t.there(forest), t.stack()), (true, vec![]), "{}", t.log());
                        }
                    }
                    assert_eq!(may(&t, active).is_empty(), played, "{does:?} in half {half}\n{}", t.log());
                    // Nor may the other player, in this turn that is not theirs.
                    let mut asked = t.clone();
                    asked.pass();
                    assert!(may(&asked, other(active)).is_empty());
                    Now { t, played }
                });
            }
        });
}

// ---------------------------------------------------------------------------
// While a spell or ability resolves: 117.2d, 117.2e
// ---------------------------------------------------------------------------

/// CR 117.2e: "Resolving spells and abilities may instruct players to make
/// choices or take actions, or may allow players to activate mana abilities.
/// Even if a player is doing so, no player has priority while a spell or
/// ability is resolving." 117.2d: state-based actions are "dealt with before
/// a player would receive priority", and no sooner.
///
/// Whatever is asked in a resolution, neither player can cast, activate or
/// play anything, though each has an instant, an ability and the mana, and a
/// land; what is tried is refused and changes nothing. And a creature that
/// has lethal damage by then is there until the resolution is over.
#[test]
fn nobody_has_priority_at_any_question_of_a_resolution() {
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Asks { Pay, Discard, LookedAt, Library, CardType, Name, Target, Yes, Subset, Pile, HandOfTheOther }
    use Asks::{CardType, Discard, HandOfTheOther, Library, LookedAt, Name, Pay, Pile, Subset, Target as OneOf, Yes};
    every("a question asked as a spell or ability of either player's resolves (whether to pay, what to discard, which of the cards looked at, which card of a library or of the other player's hand, what card type, what name, which creature, whether or not, how to divide the permanents and which pile), of the player it is asked of; a creature marked with lethal damage while it waits or not; and each thing either player could do with priority tried",
        |e| {
            let what = e.one(&[Pay, Discard, LookedAt, Library, CardType, Name, OneOf, Yes, Subset, Pile, HandOfTheOther]);
            let who = e.one(&[P0, P1]);
            let foe = other(who);
            let dying = e.yes();
            let mut t = Table::new(Step::PrecombatMain, who);
            for p in [P0, P1] {
                t.library("Forest", p, 5);
                for name in ["Lightning Bolt", "Forest", "Grizzly Bears", "Island"] { t.hand(name, p); }
                for name in ["Darkthicket Wolf", "Grizzly Bears", "Cobbled Wings"] { t.put(name, p); }
                t.graveyard("Geistflame", p);
            }
            if what == Yes { t.put("Mentor of the Meek", who); }
            let liliana = t.put("Liliana of the Veil", who);
            t.with(liliana, |l| { l.counters.insert(CounterType::Loyalty, 7); });
            t.start();
            let asked = match what {
                Pay => {
                    let thought = t.play(who, "Think Twice", &[]);
                    t.play_through(foe, "Frightful Delusion", &[obj(thought)]);
                    who
                }
                Discard => { t.activate(who, liliana, 0, &[]); t.resolve_top(); who }
                LookedAt => { t.play_through(who, "Forbidden Alchemy", &[]); who }
                Library => { t.play_through(who, "Caravan Vigil", &[]); who }
                CardType => { t.play_through(who, "Creeping Renaissance", &[]); who }
                Name => { t.play_through(who, "Nevermore", &[]); who }
                OneOf => { t.play_through(who, "Tribute to Hunger", &[Target::Player(foe)]); foe }
                Yes => { t.play_through(who, "Savannah Lions", &[]); t.resolve_top(); who }
                Subset | Pile => {
                    t.activate(who, liliana, 2, &[Target::Player(foe)]);
                    t.resolve_top();
                    if what == Subset { who } else { t.answer(ResolvedChoice::ChosenSubset(vec![])); foe }
                }
                HandOfTheOther => { t.play_through(who, "Night Terrors", &[Target::Player(foe)]); who }
            };
            assert_eq!(t.prompt().0, asked, "{what:?}: {:?}", t.prompt());
            let doomed = t.state.objects_in_id_order().iter().find(|o| o.name == "Darkthicket Wolf" && o.controller == who).unwrap().id;
            if dying { t.with(doomed, |d| d.damage_marked = 9); }
            t.rich();

            let legal = t.legal();
            assert!(legal.actions.iter().all(|a| matches!(a, Action::ResolveChoice { .. } | Action::ActivateManaAbility { .. })), "{what:?}: {:?}", legal.actions);
            // What each of the two could do if they had priority.
            let of = e.one(&[P0, P1]);
            let find = |name: &str, zone: Zone| t.state.objects_in_id_order().iter().find(|o| o.name == name && o.zone == zone && o.controller == of && o.owner == of).unwrap().id;
            let spell = |object_id: ObjectId, targets: Vec<Target>| Action::CastSpell { object_id, targets, sacrifice: None, exile_count: None, exile_ids: vec![], alternative_cost: None, tap_plan: vec![] };
            let tried = match e.of(6) {
                0 => Action::PassPriority,
                1 => Action::PlayLand { object_id: find("Forest", Zone::Hand) },
                2 => spell(find("Lightning Bolt", Zone::Hand), vec![Target::Player(other(of))]),
                3 => spell(find("Grizzly Bears", Zone::Hand), vec![]),
                4 => Action::ActivateAbility { object_id: find("Darkthicket Wolf", Zone::Battlefield), ability_index: 0, targets: vec![], tap_plan: vec![], sacrifice: None, x_value: None, source_card_id: None },
                _ => spell(find("Geistflame", Zone::Graveyard), vec![Target::Player(other(of))]),
            };
            assert!(!legal.permits(&tried), "{what:?} lets p{} {tried:?}", of.0);
            let before = all_of(&t.state);
            let mut times = 0;
            mtg_engine::engine::resume_game_loop(&mut t.state, reg(), |_, _, _| {
                times += 1;
                if times == 1 { tried.clone() } else { Action::AbandonGame }
            });
            same(&all_of(&t.state), &before, &format!("{what:?}: {tried:?} is refused"));
            assert!(t.there(doomed), "no state-based action is taken in a resolution");
            // The resolution over, a player is given priority: and before it
            // what was to die has.
            t.answer_all();
            assert_eq!(t.holder(), who);
            if dying { assert!(!t.there(doomed), "{}", t.log()); }
        });
}

// ---------------------------------------------------------------------------
// Costs paid instead of the mana cost: 118.9a, and 400.7g
// ---------------------------------------------------------------------------

/// CR 118.9a: "Only one alternative cost can be applied to any one spell as
/// it's being cast." Rooftop Storm: "You may pay {0} rather than pay the
/// mana cost for Zombie creature spells you cast." A flashback cost is one
/// too (702.34a), and a card may have two: the one it prints, and "equal to
/// its mana cost" from Snapcaster Mage or Past in Flames.
///
/// Each way there is of casting the card is taken, and the mana it takes is
/// one of the costs it may be cast for, whole; each of them can be had, and
/// what else it costs is paid whichever that is (118.8, 118.9d).
#[test]
fn every_spell_with_other_costs_is_cast_for_one_of_them_and_never_for_two() {
    let cards = printed();
    let zombies: Vec<&Printed> = cards.iter().filter(|c| c.is("Creature") && c.subtypes.iter().any(|s| s == "Zombie")).collect();
    let spells: Vec<&Printed> = cards.iter().filter(|c| c.is("Instant") || c.is("Sorcery")).collect();
    every("each Zombie creature card of the pool, cast by either player from their hand with none to two Rooftop Storms, or Skaab Ruinator from their graveyard; and each instant and sorcery card of the pool in their graveyard, with nothing giving it flashback, Snapcaster Mage, Past in Flames or both; by each cost it can be cast for",
        |e| {
            let who = e.one(&[P0, P1]);
            let mut t = board_for_any_card(Step::PrecombatMain, who);
            let mut costs: Vec<Cost> = Vec::new();
            let (card, spell);
            let mut from_graveyard = true;
            if e.yes() {
                let ruinator = e.yes();
                from_graveyard = ruinator;
                card = if ruinator { *zombies.iter().find(|c| c.name == "Skaab Ruinator").unwrap() } else { e.one(&zombies) };
                let storms = e.of(3);
                for _ in 0..storms { t.put("Rooftop Storm", who); }
                t.put("Rooftop Storm", other(who)); // "spells you cast"
                t.start();
                spell = if ruinator { t.graveyard(&card.name, who) } else { t.hand(&card.name, who) };
                costs.push(card.cost.clone().unwrap());
                if storms > 0 { costs.push(Cost::default()); }
            } else {
                card = e.one(&spells);
                let (mage, flames) = (e.yes(), e.yes());
                t.start();
                spell = in_graveyard(&mut t, &card.name, who);
                if mage {
                    t.play_through(who, "Snapcaster Mage", &[]);
                    if t.state.awaiting_action.is_some() { t.choose(&obj(spell)); }
                    t.resolve_top();
                }
                if flames { t.play_through(who, "Past in Flames", &[]); }
                costs.extend(card.flashback());
                if mage || flames { costs.push(card.cost.clone().unwrap()); }
                to_the_attack(&mut t, card);
                // What counters a spell needs one to counter.
                if card.lines[0].starts_with("Counter target spell") { t.play(who, "Think Twice", &[]); }
                if card.name == "Blasphemous Act" { let n = t.creatures(); for c in &mut costs { c.generic = c.generic.saturating_sub(n); } }
            }
            // Morbid and the like aside, one line for each cost and target:
            // the first for each cost.
            let mut ways: Vec<Action> = Vec::new();
            let mut seen = Vec::new();
            t.rich();
            for a in t.legal().actions {
                if let Action::CastSpell { object_id, alternative_cost, .. } = &a {
                    if *object_id == spell && !seen.contains(alternative_cost) { seen.push(alternative_cost.clone()); ways.push(a.clone()); }
                }
            }
            let mut paid: Vec<Cost> = Vec::new();
            for way in &ways {
                let before = &t;
                let mut t = t.clone();
                let had = t.pool(who);
                let (graves, alive) = (t.zones().graveyard[at(who)].len(), t.creatures());
                t.act(who, way);
                // An X of two is paid beside the rest.
                t.answer_all();
                assert_eq!(t.stack().last(), Some(&On::Spell(spell)));
                let left = t.pool(who);
                let took: std::collections::BTreeMap<ManaType, u32> = had.iter().map(|(&m, &n)| (m, n - left.get(&m).copied().unwrap_or(0))).collect();
                let cost = costs.iter().find(|c| {
                    let mut whole = (*c).clone();
                    if whole.x { whole.generic += 2; }
                    whole.paid_by(&took) && took.values().sum::<u32>() == whole.value()
                }).unwrap_or_else(|| panic!("{} took {took:?}, none of {costs:?}\n{}", card.name, t.log()));
                paid.push(cost.clone());
                // Creature cards exiled from the graveyard, or a creature
                // sacrificed; the X of Harvest Pyre may be none.
                let (exiled, sacrificed) = match &card.name[..] {
                    "Skaab Ruinator" => (3, 0),
                    "Skaab Goliath" => (2, 0),
                    "Makeshift Mauler" | "Stitched Drake" | "Corpse Lunge" => (1, 0),
                    "Altar's Reap" | "Infernal Plunge" => (0, 1),
                    _ => (0, 0),
                };
                if card.name == "Harvest Pyre" { continue; }
                // Any creature of theirs may be the one, whichever cost is paid.
                if sacrificed == 1 {
                    let Action::CastSpell { alternative_cost: this, .. } = way else { unreachable!() };
                    let may: BTreeSet<ObjectId> = before.legal().actions.iter().filter_map(|a| match a {
                        Action::CastSpell { object_id, alternative_cost, sacrifice, .. } if *object_id == spell && alternative_cost == this => *sacrifice,
                        _ => None,
                    }).collect();
                    let theirs = before.state.objects_in_zone(Zone::Battlefield, who).into_iter().filter(|o| before.state.is_creature(o.id, reg())).map(|o| o.id).collect();
                    assert_eq!(may, theirs, "{} for {cost:?}\n{}", card.name, t.log());
                }
                assert_eq!((t.zones().graveyard[at(who)].len(), usize::try_from(alive - t.creatures()).unwrap()),
                    (graves + sacrificed - exiled - usize::from(from_graveyard), sacrificed), "{} pays its additional cost beside {cost:?}\n{}", card.name, t.log());
            }
            for c in &costs { assert!(paid.contains(c), "{} is not to be had for {c:?}, only for {paid:?}", card.name); }
            assert!(!costs.is_empty() || ways.is_empty(), "{} has no flashback", card.name);
        });
}

/// How a spell that is done with was cast.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Cast { FromHand, PrintedFlashback, SnapcasterMage, PastInFlames }

/// CR 400.7g: "If an effect grants a nonland card an ability that allows it
/// to be cast, that ability will continue to apply to the new object that
/// card became after it moved to the stack as a result of being cast this
/// way." So the flashback Snapcaster Mage or Past in Flames gave a card
/// exiles it "instead of putting it anywhere else any time it would leave the
/// stack" (702.34a), as one it prints does. A spell cast from the hand goes on
/// top of its owner's graveyard (404.1, 608.2n), resolved or countered.
#[test]
fn every_spell_cast_by_the_flashback_it_was_given_is_exiled_as_it_leaves_the_stack() {
    let cards = printed();
    let spells: Vec<&Printed> = cards.iter().filter(|c| c.is("Instant") || c.is("Sorcery")).collect();
    every("each instant and sorcery card of the pool, cast by either player from their hand, by the flashback it prints if it does, or by the flashback Snapcaster Mage or Past in Flames gave it; then resolved, or countered by Counterspell or by Dissipate",
        |e| {
            let card = e.one(&spells);
            let who = e.one(&[P0, P1]);
            let mut hows = vec![Cast::FromHand, Cast::SnapcasterMage, Cast::PastInFlames];
            if card.flashback().is_some() { hows.push(Cast::PrintedFlashback); }
            let how = e.one(&hows);
            let countered = e.one(&[None, Some("Counterspell"), Some("Dissipate")]);
            let mut t = board_for_any_card(Step::PrecombatMain, who);
            t.start();
            let spell = if how == Cast::FromHand { t.hand(&card.name, who) } else { in_graveyard(&mut t, &card.name, who) };
            match how {
                Cast::SnapcasterMage => {
                    t.play_through(who, "Snapcaster Mage", &[]);
                    if t.state.awaiting_action.is_some() { t.choose(&obj(spell)); }
                    t.resolve_top();
                }
                Cast::PastInFlames => { t.play_through(who, "Past in Flames", &[]); }
                Cast::FromHand | Cast::PrintedFlashback => {}
            }
            to_the_attack(&mut t, card);
            if card.lines[0].starts_with("Counter target spell") { t.play(who, "Think Twice", &[]); }
            let below = t.stack();
            t.rich();
            // One that prints flashback and was given it is cast for the cost
            // it was given, the last of the two offered.
            let cast = t.legal().actions.into_iter().rev().find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell))
                .unwrap_or_else(|| panic!("{} is not offered\n{}", card.name, t.log()));
            t.act(who, &cast);
            t.answer_all();
            assert_eq!(t.stack().last(), Some(&On::Spell(spell)));
            let there = t.zones().battlefield;
            if let Some(counter) = countered { t.play(other(who), counter, &[obj(spell)]); t.resolve_top(); }
            else { t.resolve_top(); }
            // Over, with whatever it asked answered; not what it triggers.
            t.answer_all();
            assert!(t.stack().iter().all(|s| *s != On::Spell(spell)), "{}\n{}", card.name, t.log());
            let z = t.zones();
            if how == Cast::FromHand && countered != Some("Dissipate") {
                // On top of its owner's graveyard, but for the permanents
                // that state-based actions put there once it was over.
                let above: Vec<ObjectId> = z.graveyard[at(who)].iter().rev().copied().take_while(|&c| c != spell).collect();
                assert!(above.len() < z.graveyard[at(who)].len(), "{} is in its owner's graveyard\n{}", card.name, t.log());
                assert!(above.iter().all(|c| there.contains_key(c)), "{above:?} above {}\n{}", card.name, t.log());
            } else {
                assert!(z.exile.contains(&spell), "{} cast {how:?}, {countered:?}\n{}", card.name, t.log());
            }
            if countered.is_some() { assert_eq!(t.stack(), below, "it alone was countered"); }
        });
}

/// CR 400.7: a card cast for its flashback cost, and exiled for it, is a new
/// object when Runic Repetition, "Return target exiled card with flashback
/// you own to your hand", has put it back in its owner's hand. Cast from there
/// it was not cast for that cost: it goes to its owner's graveyard, or into
/// exile if Dissipate counters it.
#[test]
fn every_spell_exiled_for_its_flashback_and_returned_to_hand_goes_to_the_graveyard_when_it_is_cast_from_there() {
    let cards = printed();
    let spells: Vec<&Printed> = cards.iter().filter(|c| c.flashback().is_some()).collect();
    every("each card of the pool that prints flashback, cast by either player for it, resolved or countered, returned to their hand by Runic Repetition, and cast from there; then resolved, or countered by Counterspell or by Dissipate",
        |e| {
            let card = e.one(&spells);
            let who = e.one(&[P0, P1]);
            let first = e.one(&[None, Some("Counterspell")]);
            let then = e.one(&[None, Some("Counterspell"), Some("Dissipate")]);
            let mut t = board_for_any_card(Step::PrecombatMain, who);
            t.start();
            let spell = in_graveyard(&mut t, &card.name, who);
            for (time, countered) in [first, then].into_iter().enumerate() {
                t.rich();
                // For the cost it prints, "alternative" to its mana cost
                // (118.9), and for its mana cost.
                let cast = t.legal().actions.into_iter().find(|a| matches!(a, Action::CastSpell { object_id, alternative_cost, .. }
                    if *object_id == spell && alternative_cost.is_some() == (time == 0))).unwrap_or_else(|| panic!("{} is not offered\n{}", card.name, t.log()));
                t.act(who, &cast);
                t.answer_all();
                assert_eq!(t.stack(), [On::Spell(spell)]);
                if let Some(counter) = countered { t.play(other(who), counter, &[obj(spell)]); }
                while !t.stack().is_empty() { t.resolve_top(); t.answer_all(); }
                let ought = if time == 0 || countered == Some("Dissipate") { Zone::Exile } else { Zone::Graveyard };
                assert_eq!(t.zone(spell), Some(ought), "{} cast the {time} time, {countered:?}\n{}", card.name, t.log());
                if time == 0 {
                    t.play_through(who, "Runic Repetition", &[obj(spell)]);
                    assert_eq!(t.zone(spell), Some(Zone::Hand), "{}", t.log());
                }
            }
        });
}

/// Where a card goes that was given flashback in the graveyard, before it is
/// there again.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Away {
    /// It stays where it is.
    Nowhere,
    /// Make a Wish returns it to its owner's hand, and Grimoire of the Dead
    /// has it discarded.
    ToTheHand,
    /// Memory's Journey shuffles it into an empty library, and Ghoulcaller's
    /// Bell mills it.
    ToTheLibrary,
}

/// CR 400.7: a card that leaves the graveyard and is put there again "becomes
/// a new object with no memory of, or relation to, its previous existence",
/// and 400.7g makes an exception only for one that "moved to the stack as a
/// result of being cast". The flashback it was given "until end of turn" is
/// there for one that stays, and gone for one that comes back: that may be
/// cast for the flashback cost it prints, or not at all.
#[test]
fn every_flashback_a_card_was_given_is_gone_as_it_leaves_the_graveyard_and_comes_back() {
    let cards = printed();
    let spells: Vec<&Printed> = cards.iter().filter(|c| c.is("Instant") || c.is("Sorcery")).collect();
    every("each instant and sorcery card of the pool in either player's graveyard, given flashback by Snapcaster Mage or Past in Flames; then left there, returned to its owner's hand and discarded, or shuffled into their library and milled",
        |e| {
            let card = e.one(&spells);
            let who = e.one(&[P0, P1]);
            let flames = e.yes();
            let away = e.one(&[Away::Nowhere, Away::ToTheHand, Away::ToTheLibrary]);
            let mut t = Table::new(Step::PrecombatMain, who);
            t.library("Kindercatch", other(who), 5);
            let (book, bell) = (t.put("Grimoire of the Dead", who), t.put("Ghoulcaller's Bell", who));
            t.start();
            let spell = t.graveyard(&card.name, who);
            // "Return two cards at random from your graveyard to your hand":
            // it is one of two, a Forest or Past in Flames itself the other.
            if flames { t.play_through(who, "Past in Flames", &[]); } else {
                t.graveyard("Forest", who);
                t.play_through(who, "Snapcaster Mage", &[]);
                if t.state.awaiting_action.is_some() { t.choose(&obj(spell)); }
                t.resolve_top();
            }
            match away {
                Away::Nowhere => {}
                Away::ToTheHand => {
                    t.play_through(who, "Make a Wish", &[]);
                    assert_eq!(t.zone(spell), Some(Zone::Hand), "{}", t.log());
                    t.rich();
                    t.activate(who, book, 0, &[]);
                    t.answer(ResolvedChoice::ChosenCard(spell));
                    t.resolve_top();
                }
                Away::ToTheLibrary => {
                    let journey = t.hand("Memory's Journey", who);
                    t.rich();
                    t.cast(who, journey, &[Target::Player(who)]);
                    t.answer(ResolvedChoice::ChosenTargetSet(vec![obj(spell)]));
                    t.resolve_top();
                    assert_eq!(t.zones().library[at(who)], [spell]);
                    t.activate(who, bell, 0, &[]);
                    t.resolve_top();
                }
            }
            assert_eq!((t.zone(spell), t.stack()), (Some(Zone::Graveyard), vec![]), "{away:?}\n{}", t.log());

            // Everything the card may need to be cast is there.
            what_any_card_needs(&mut t);
            to_the_attack(&mut t, card);
            if card.lines[0].starts_with("Counter target spell") { t.play(who, "Think Twice", &[]); }
            t.rich();
            let mut costs = Vec::new();
            for a in t.legal().actions {
                if let Action::CastSpell { object_id, alternative_cost, .. } = a {
                    // Of two cards alike in a graveyard one is offered: the
                    // Past in Flames that was cast may stand for the other.
                    if t.name(object_id) == card.name && t.zone(object_id) == Some(Zone::Graveyard) && !costs.contains(&alternative_cost) { costs.push(alternative_cost); }
                }
            }
            // The cost it prints, and the one it was given, "equal to its
            // mana cost": Gnaw to the Bone's two are alike, and are one.
            let mut ought: Vec<Cost> = card.flashback().into_iter().collect();
            if away == Away::Nowhere && !ought.contains(card.cost.as_ref().unwrap()) { ought.extend(card.cost.clone()); }
            assert_eq!(costs.len(), ought.len(), "{} {away:?}: {costs:?}\n{}", card.name, t.log());
        });
}

// ---------------------------------------------------------------------------
// What is on the battlefield and what is not: 403.3, 120.1a
// ---------------------------------------------------------------------------

/// What "target ..." means of a permanent, by the words of the pool's spells,
/// and of whose: the first of these found in the text is meant. `None` if a
/// player is meant too.
type Fits = fn(&Printed) -> bool;
const PHRASES: &[(&str, Fits, Option<bool>, bool)] = &[
    // Damage goes to what 120.1a lets it go to. There are no battles here.
    ("any target", |c| c.is("Creature") || c.is("Planeswalker"), None, true),
    ("target player or planeswalker", |c| c.is("Planeswalker"), None, true),
    ("target artifact or enchantment", |c| c.is("Artifact") || c.is("Enchantment"), None, false),
    ("target artifact", |c| c.is("Artifact"), None, false),
    ("target Spirit or enchantment", |c| c.subtypes.iter().any(|s| s == "Spirit") || c.is("Enchantment"), None, false),
    ("target attacking creature", |_| false, None, false),
    ("target nonblack creature", |c| c.is("Creature") && !c.cost.as_ref().is_some_and(|k| k.colored.contains_key(&ManaType::Black)), None, false),
    ("target noncreature permanent", |c| !c.is("Creature"), None, false),
    ("target non-Vampire, non-Werewolf, non-Zombie creature",
        |c| c.is("Creature") && !c.subtypes.iter().any(|s| ["Vampire", "Werewolf", "Zombie"].contains(&&s[..])), None, false),
    ("target creature with power 4 or greater", |c| c.is("Creature") && c.power.is_some_and(|p| p >= 4), None, false),
    ("target creature you control", |c| c.is("Creature"), Some(true), false),
    ("target creature", |c| c.is("Creature"), None, false),
    ("target land", |c| c.is("Land"), None, false),
    ("Enchant creature", |c| c.is("Creature"), None, false),
];

/// CR 403.3: "Permanents exist only on the battlefield. Every object on the
/// battlefield is a permanent." So a card that says "creature" or
/// "enchantment", and neither "card" nor "spell", means one there (CR 109.2),
/// a token as well as a card. 120.1a: "Damage can't be dealt to an object
/// that's not a battle, a creature, or a planeswalker."
#[test]
fn every_word_for_a_permanent_means_those_on_the_battlefield_and_no_others() {
    let cards = printed();
    let find = |name: &str| cards.iter().find(|c| c.name == name).unwrap();
    // The spells with one target, and what theirs is.
    let mut aimed = Vec::new();
    let mut elsewhere = Vec::new();
    for c in &cards {
        let aura = c.subtypes.iter().any(|s| s == "Aura");
        if !(c.is("Instant") || c.is("Sorcery") || aura) { continue; }
        let text = if aura { c.lines[0].clone() } else { c.lines.iter().filter(|l| !l.starts_with("Flashback")).cloned().collect::<Vec<_>>().join(" ") };
        if !text.contains("target") && !aura { continue; }
        let one = text.to_lowercase().matches("target ").count() <= 1 && !text.contains("p to two target") && !text.contains("target creature card");
        match PHRASES.iter().find(|p| text.contains(p.0)).filter(|_| one) {
            Some(p) => aimed.push((c, p)),
            None => elsewhere.push(&c.name[..]),
        }
    }
    // The others' targets are a spell, a player to enchant, cards in a
    // graveyard or in exile, or two.
    assert_eq!(elsewhere, ["Counterspell", "Curse of Death's Hold", "Curse of Oblivion", "Curse of Stalked Prey", "Curse of the Bloody Tome",
        "Curse of the Nightly Hunt", "Curse of the Pierced Heart", "Dissipate", "Feeling of Dread", "Frightful Delusion", "Ghoulcaller's Chant",
        "Into the Maw of Hell", "Lost in the Mist", "Memory's Journey", "Nightbird's Clutches", "Prey Upon", "Purify the Grave", "Runic Repetition",
        "Travel Preparations", "Unburial Rites"]);
    // One of each kind of permanent: by type, colour, subtype and power.
    let things = ["Grizzly Bears", "Walking Corpse", "Vampire Interloper", "Chapel Geist", "Villagers of Estwald", "Kindercatch", "Manor Gargoyle",
        "Cobbled Wings", "Intangible Virtue", "Forest", "Liliana of the Veil"];
    let boards = [P0, P1].map(|who| [false, true].map(|on_the_stack| {
        let mut t = Table::new(Step::PrecombatMain, who);
        for p in [P0, P1] {
            for name in things {
                t.put(name, p);
                t.hand(name, p);
                t.graveyard(name, p);
                t.library(name, p, 1);
                let gone = t.hand(name, p);
                t.state.move_object(gone, Zone::Exile, reg());
            }
        }
        t.start();
        // A token for each, a Spirit of the Midnight Haunting's.
        for p in [P0, P1] { t.play_through(p, "Midnight Haunting", &[]); }
        if on_the_stack { t.play(who, "Savannah Lions", &[]); }
        for (c, _) in &aimed { t.hand(&c.name, who); }
        t.rich();
        let legal = t.legal();
        (t, legal)
    }));
    every("each spell of the pool with one target that is a permanent, or a permanent or a player, and each Aura for a creature, in the hand of either player in their main phase, with nothing on the stack or a creature spell; a creature of each colour, subtype and size the cards tell apart, an artifact creature, an artifact, an enchantment, a land, a planeswalker and two creature tokens under each player, and a card of each of those kinds in each hand, library and graveyard and in exile",
        |e| {
            let (card, (_, fits, whose, players)) = e.one(&aimed);
            let who = e.one(&[P0, P1]);
            let on_the_stack = e.yes();
            let (t, legal) = &boards[at(who)][usize::from(on_the_stack)];
            let offered: BTreeSet<String> = legal.actions.iter().filter_map(|a| match a {
                Action::CastSpell { object_id, targets, .. } if t.zone(*object_id) == Some(Zone::Hand) && t.name(*object_id) == card.name => {
                    assert_eq!(targets.len(), 1, "{a:?}");
                    Some(format!("{:?}", targets[0]))
                }
                _ => None,
            }).collect();
            let mut ought: BTreeSet<String> = t.state.objects_in_id_order().iter().filter(|o| o.zone == Zone::Battlefield).filter(|o| {
                let is = if o.is_token { fits(&Printed { name: String::new(), cost: None, types: vec!["Creature".into()], subtypes: vec!["Spirit".into()], lines: vec![], power: Some(1) }) }
                    else { fits(find(&o.name)) };
                is && whose.is_none_or(|mine| mine == (o.controller == who))
            }).map(|o| format!("{:?}", obj(o.id))).collect();
            if *players { ought.extend([P0, P1].map(|p| format!("{:?}", Target::Player(p)))); }
            // What may be cast in response is an instant.
            if on_the_stack && !card.at_instant_speed() { ought.clear(); }
            assert_eq!(offered, ought, "{} of p{}", card.name, who.0);
        });
}
