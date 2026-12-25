//! Ranges of the rules of zones: where every card is, and in what order,
//! after each way the pool has of moving one (121.1 and 400 to 405 of the
//! Comprehensive Rules in force, effective November 6, 2026), played as the
//! ranges of `rules_in_force_15.rs` are.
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

/// CR 400.5: "The order of objects in a library, in a graveyard, or on the
/// stack can't be changed except when effects or rules allow it." A spell that
/// is countered goes from its place on the stack, "removing it from the
/// stack" (701.6a), and nothing else does: what was above it and what was
/// below resolves in the order it would have, "the top (last-added) spell or
/// ability" first (405.5).
#[test]
fn every_spell_countered_among_others_leaves_the_rest_of_the_stack_in_its_order() {
    let way = Way::new();
    every("one to three objects on the stack, each a spell or an activated ability of either player's, in every order of them, and each spell among them countered by Counterspell, Dissipate or Lost in the Mist, of either player's; and all that is left resolved, the top first",
        |e| {
            let mut on: Vec<(PlayerId, bool, ObjectId)> = Vec::new();
            let mut t = way.at(0, (P0, 9), || {
                let mut t = Table::new(Step::PrecombatMain, P0);
                for p in [P0, P1] {
                    t.library("Forest", p, 40);
                    for _ in 0..4 { t.put("Ghoulcaller's Bell", p); }
                    t.put("Island", p);
                }
                t.start();
                (t, on.clone())
            }).0;
            for k in 0..1 + e.of(3) {
                let (who, spell) = (e.one(&[P0, P1]), e.yes());
                (t, on) = way.at(k + 1, (who, usize::from(spell)), || {
                    let (mut t, mut on) = (t.clone(), on.clone());
                    let it = if spell { t.play(who, "Think Twice", &[]) } else {
                        let bell = t.state.objects_in_zone(Zone::Battlefield, who).iter().find(|o| o.name == "Ghoulcaller's Bell" && !o.tapped).expect("ready").id;
                        t.activate(who, bell, 0, &[]);
                        bell
                    };
                    on.push((who, spell, it));
                    (t, on)
                });
            }
            let as_on = |on: &[(PlayerId, bool, ObjectId)]| on.iter().map(|&(_, spell, it)| if spell { On::Spell(it) } else { On::Ability(it) }).collect::<Vec<_>>();
            assert_eq!(t.stack(), as_on(&on));
            let spells: Vec<usize> = (0..on.len()).filter(|&k| on[k].1).collect();
            if spells.is_empty() { return; }
            let k = e.one(&spells);
            let (gone_from, _, gone) = on.remove(k);
            let by = e.one(&[P0, P1]);
            let with = e.one(&["Counterspell", "Dissipate", "Lost in the Mist"]);
            if with == "Lost in the Mist" {
                // "Return target permanent to its owner's hand" too: a land.
                let land = t.state.objects_in_zone(Zone::Battlefield, gone_from).iter().find(|o| o.name == "Island").unwrap().id;
                let mist = t.hand(with, by);
                t.rich();
                t.give_priority(by);
                t.act_on(by, with, |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == mist));
                while t.state.awaiting_action.is_some() {
                    let of_a_spell = matches!(&t.prompt().1, ResolutionChoiceKind::ChooseTarget { options, .. } | ResolutionChoiceKind::ChooseTargetSet { options, .. } if options.contains(&obj(gone)));
                    t.choose(&obj(if of_a_spell { gone } else { land }));
                }
                t.resolve_top();
                assert_eq!(t.zone(land), Some(Zone::Hand));
            } else {
                t.play_through(by, with, &[obj(gone)]);
            }
            assert_eq!(t.zone(gone), Some(if with == "Dissipate" { Zone::Exile } else { Zone::Graveyard }), "{}", t.log());
            assert_eq!(t.stack(), as_on(&on), "what is left, in the order it was\n{}", t.log());
            while let Some((who, spell, it)) = on.pop() {
                let before = t.zones();
                t.resolve_top();
                let now = t.zones();
                if spell {
                    assert_eq!(t.zone(it), Some(Zone::Graveyard));
                    let drawn = before.library[at(who)][0];
                    assert!(now.hand[at(who)].contains(&drawn) && now.library[at(who)].len() + 1 == before.library[at(who)].len(), "{}", t.log());
                    assert_eq!(now.library[at(other(who))], before.library[at(other(who))]);
                } else {
                    for p in [0, 1] { assert_eq!(now.library[p][..], before.library[p][1..], "each player mills a card\n{}", t.log()); }
                }
                assert_eq!(t.stack(), as_on(&on));
            }
        });
}
