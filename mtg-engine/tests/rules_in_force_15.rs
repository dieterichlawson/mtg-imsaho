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
/// what else it costs is paid whichever that is (118.9d).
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
            let mut from_graveyard = false;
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
                let mut t = t.clone();
                let had = t.pool(who);
                let graves = t.zones().graveyard[at(who)].len();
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
                let exiled = match &card.name[..] { "Skaab Ruinator" => 3, "Skaab Goliath" => 2, "Makeshift Mauler" | "Stitched Drake" => 1, _ => continue };
                assert_eq!(t.zones().graveyard[at(who)].len(), graves - exiled - usize::from(from_graveyard), "{} exiles as many cards for either cost", card.name);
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
