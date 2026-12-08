//! A card that prints characteristics and no text, for the boards of the
//! proofs that play a game (`proofs::through_the_stack`). Compiled for
//! tests as well as for Kani: those proofs are run as tests too.

use crate::cards::{CardBehavior, CardData, CardRegistry};
use crate::ids::CardId;

/// A card that prints characteristics and no text: a name, a mana cost,
/// types, a power and toughness, keywords. A board made of these is made
/// of cards as a game's are: what a permanent is, is what its card prints,
/// read off the registry where the rules read it, and it is that still in
/// whatever zone it goes to (CR 400.7). An object of the blank card that a
/// proof wrote its types and its power onto is not: the engine takes what
/// an object was given, and not printed, from it as it leaves the
/// battlefield, as it must of a real card, and the creature a proof sent to
/// a hand came there a card of no type and no power.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Plain {
    pub name: &'static str,
    /// `None` for a land. A card's colours are its cost's (CR 202.2).
    pub cost: Option<&'static [crate::types::ManaSymbol]>,
    pub types: &'static [crate::types::CardType],
    pub subtypes: &'static [&'static str],
    pub power: Option<i32>,
    pub toughness: Option<i32>,
    pub keywords: &'static [crate::types::Keyword],
    /// A planeswalker's printed loyalty.
    pub loyalty: Option<u32>,
}

impl CardBehavior for Plain {
    fn card_data(&self) -> CardData {
        CardData {
            name: self.name.into(),
            cost: self.cost.map(|symbols| crate::types::ManaCost::new(symbols.to_vec())),
            card_types: self.types.to_vec(),
            subtypes: self.subtypes.iter().map(|s| (*s).to_string()).collect(),
            power: self.power,
            toughness: self.toughness,
            keywords: self.keywords.to_vec(),
            ..CardData::default()
        }
    }

    fn starting_loyalty(&self) -> Option<u32> {
        self.loyalty
    }
}

impl Plain {
    /// Whether the card `id` of `registry` prints what this does, its name
    /// apart.
    fn is_printed_by(self, registry: &CardRegistry, id: CardId) -> bool {
        let there = registry.card_data(id).expect("a registered card");
        let same = there.power == self.power
            && there.toughness == self.toughness
            && there.card_types.as_slice() == self.types
            && there.keywords.as_slice() == self.keywords
            && there.subtypes.len() == self.subtypes.len()
            && there.subtypes.iter().zip(self.subtypes).all(|(a, b)| a == b)
            && there.cost.as_ref().map(|c| c.symbols.as_slice()) == self.cost
            && registry.get(id).expect("a registered card").starting_loyalty() == self.loyalty;
        crate::cards::discard(there);
        same
    }

    /// The id of this card in `registry`, registered now if it was not: a
    /// registry holds each name once, and a board with two of a card has
    /// two objects of one id. Two plain cards of one name that print
    /// otherwise are a mistake in the proof that names them, and fail it
    /// here.
    pub fn id_in(self, registry: &mut CardRegistry) -> CardId {
        match registry.get_id_by_name(self.name) {
            Some(id) => {
                assert!(self.is_printed_by(registry, id), "two plain cards of one name");
                id
            }
            None => registry.register(Box::new(self)),
        }
    }

    /// The id in `registry` of the card that prints what this does and is
    /// named one of `names`, registered now under the first of them still
    /// free if there is none: for a board whose cards are told apart by
    /// what they print and not by what they are called.
    pub fn id_among(self, registry: &mut CardRegistry, names: &[&'static str]) -> CardId {
        for &name in names {
            match registry.get_id_by_name(name) {
                Some(id) if self.is_printed_by(registry, id) => return id,
                Some(_) => {}
                None => return registry.register(Box::new(Plain { name, ..self })),
            }
        }
        panic!("more kinds of plain card than the board has names for")
    }
}
