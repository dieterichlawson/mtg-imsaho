//! What may happen to a creature while a spell or an ability that speaks of
//! it waits on the stack: each a thing the pool's cards do at a time when only
//! instants and abilities can be used, played through the loop, with what
//! the rules say the creature is after it.
//!
//! Used after `common/table.rs`: `#[path = "common/meanwhile.rs"] mod meanwhile;`.
#![allow(dead_code)] // each file of tests uses its own part of it

use crate::common::*;
use crate::table::*;
use mtg_engine::actions::{Action, ResolvedChoice};
use mtg_engine::funding::FundingResponse;
use mtg_engine::types::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Meanwhile {
    /// Nothing is done.
    Nothing,
    /// Moonmist: "Transform all Humans."
    TurnedOver,
    /// Olivia Voldaren: 1 damage, and it "becomes a Vampire in addition to
    /// its other types".
    MadeAVampire,
    /// The same, and then "Gain control of target Vampire for as long as you
    /// control Olivia Voldaren."
    Taken,
    /// Ranger's Guile, by its controller: +1/+1 and hexproof.
    Hexproof,
    /// Swords to Plowshares exiles it.
    Exiled,
    /// Lost in the Mist returns it to its owner's hand.
    Returned,
    /// Brimstone Volley: 3 damage, or 5 once a creature has died this turn.
    Burned,
    /// A token copy of a Fiend Hunter exiles it, and dies: it is back, and
    /// is another object (CR 400.7).
    GoneAndBack,
}
use Meanwhile::*;

impl Meanwhile {
    /// Whether what the spell or ability speaks of is still there, the same
    /// object, whatever it has become. Of a creature that `Burned` does not
    /// kill, it is.
    pub fn same_object(self) -> bool { matches!(self, Nothing | TurnedOver | MadeAVampire | Taken | Hexproof) }
}

/// What a player has on the battlefield to do any of it with.
#[derive(Clone, Copy, Debug)]
pub struct Tools { pub olivia: ObjectId, pub hunter: ObjectId }

impl Table {
    pub fn tools(&mut self, by: PlayerId) -> Tools {
        Tools { olivia: self.put("Olivia Voldaren", by), hunter: self.put("Fiend Hunter", by) }
    }

    /// `who` casts Prey Upon, whose two targets are asked for one after the
    /// other.
    pub fn prey_upon(&mut self, who: PlayerId, mine: ObjectId, theirs: ObjectId) {
        self.play(who, "Prey Upon", &[]);
        self.choose(&obj(mine));
        self.choose(&obj(theirs));
    }

    /// The {X} that is asked for, paid with the mana floating, but for as much
    /// of it as something else takes off the cost.
    pub fn pay_x(&mut self, x: u32, less: u32) {
        self.answer(ResolvedChoice::XFunding(FundingResponse { pool: [(ManaType::Colorless, x - less)].into_iter().filter(|p| p.1 > 0).collect(), x: Some(x), ..Default::default() }));
        assert!(!matches!(&self.state.awaiting_action, Some(mtg_engine::state::AwaitingAction::ResolutionChoice {
            choice: mtg_engine::state::ResolutionChoiceKind::ChooseXFunding { .. }, .. })), "an X of {x} is taken\n{}", self.log());
    }

    /// The object that what is being asked comes from.
    pub fn asker(&self) -> ObjectId {
        match &self.state.awaiting_action {
            Some(mtg_engine::state::AwaitingAction::ResolutionChoice { source, .. }) => *source,
            other => panic!("nothing is asked: {other:?}"),
        }
    }

    /// The table after `who`, who is to act, does what is not theirs to do
    /// now: the game loop asks them again.
    pub fn refused(&self, who: PlayerId, action: &Action) -> Table {
        let mut g = self.clone();
        let mut asked = 0;
        mtg_engine::engine::resume_game_loop(&mut g.state, reg(), |_, p, _| {
            assert_eq!(p, who, "{action:?} is refused, and the same player is asked again");
            asked += 1;
            if asked == 1 { action.clone() } else { Action::AbandonGame }
        });
        assert_eq!(asked, 2);
        g
    }

    /// `by` has this happen to `it`, and everything of it is over: the stack
    /// is as high as it was, and nothing is asked.
    pub fn befalls(&mut self, by: PlayerId, what: Meanwhile, it: ObjectId, tools: Tools) {
        let under = self.state.stack.len();
        let owner = self.state.get_object(it).expect("there").owner;
        match what {
            Nothing => {}
            TurnedOver => { self.play_through(by, "Moonmist", &[]); }
            MadeAVampire | Taken => {
                self.rich();
                self.activate(by, tools.olivia, 0, &[obj(it)]);
                self.resolve_top();
                if what == Taken {
                    self.rich();
                    self.activate(by, tools.olivia, 1, &[obj(it)]);
                    self.resolve_top();
                    assert_eq!(self.state.get_object(it).unwrap().controller, by);
                }
            }
            Hexproof => {
                let its = self.state.get_object(it).unwrap().controller;
                self.play_through(its, "Ranger's Guile", &[obj(it)]);
            }
            Exiled => { self.play_through(by, "Swords to Plowshares", &[obj(it)]); }
            Burned => { self.play_through(by, "Brimstone Volley", &[obj(it)]); }
            Returned => {
                let think = self.play(by, "Think Twice", &[]);
                self.play(by, "Lost in the Mist", &[]);
                // Its two targets are asked for one after the other.
                self.choose(&obj(think));
                self.choose(&obj(it));
                self.resolve_top();
                assert_eq!((self.zone(it), self.zone(think)), (Some(Zone::Hand), Some(Zone::Graveyard)), "{}", self.log());
            }
            GoneAndBack => {
                self.play_through(by, "Cackling Counterpart", &[obj(tools.hunter)]);
                let token = *self.tokens().last().expect("the token");
                self.choose(&obj(it));
                self.resolve_top();
                self.choose(&obj(it)); // "you may exile": yes
                assert_eq!(self.zone(it), Some(Zone::Exile), "{}", self.log());
                self.play_through(by, "Brimstone Volley", &[obj(token)]);
                self.resolve_top(); // "When this creature leaves the battlefield"
                assert_eq!(self.zone(it), Some(Zone::Battlefield), "{}", self.log());
                assert_eq!(self.state.get_object(it).unwrap().controller, owner);
            }
        }
        assert!(self.state.stack.len() == under && self.state.awaiting_action.is_none(), "{what:?} is over\n{}", self.log());
    }
}

/// What both players have for any spell or ability of the pool to find
/// something to do with.
pub fn a_full_table(g: &mut Table) {
    for p in [P0, P1] {
        for name in ["Villagers of Estwald", "Stromkirk Patrol", "Chapel Geist", "Traveler's Amulet", "Glorious Anthem", "Forest"] { g.put(name, p); }
        for name in ["Walking Corpse", "Ghoulraiser", "Grizzly Bears", "Giant Growth"] { g.graveyard(name, p); }
        for name in ["Grizzly Bears", "Giant Growth"] { g.hand(name, p); }
        g.library("Grizzly Bears", p, 2);
        g.library("Forest", p, 10);
        let away = g.graveyard("Desperate Ravings", p);
        g.state.move_object(away, Zone::Exile, reg());
    }
}
