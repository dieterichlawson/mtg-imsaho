//! Cards against their Oracle text, read mechanically: tier 3 of
//! `docs/plans/formal-verification.md`.
//!
//! The acceptance tests (`cards_*.rs`) check that a card does what its text
//! says in the situations someone wrote down. This file checks the same
//! thing from the other end. A small grammar reads each instant's and
//! sorcery's Oracle text, as Scryfall prints it (`data/oracle_cache.json`),
//! into a list of effects ("deals 3 damage to any target", "destroy target
//! nonblack creature", "create two 1/1 white Spirit creature tokens with
//! flying"), and each creature whose text it can read — keywords, entering
//! tapped or with counters, power and toughness defined by a count, an
//! enters trigger whose effect is one of the spell templates — into the
//! permanent it becomes and what its triggers do as it enters and as it
//! dies, and each enchantment it can read — an Aura's "Enchant creature" or
//! "Enchant player", and static changes to power, toughness and keywords —
//! into what it does while it is on the battlefield, each land it can read
//! into whether it enters tapped and what mana it makes, and the activated
//! abilities it can read ("{1}{W}, Sacrifice this creature: Exile target
//! enchantment.") into their costs and effects, and the werewolves, both
//! faces, into when they transform. The keywords themselves are held to
//! what they do in combat: every creature whose text is keywords attacks,
//! unblocked and against each of the others, under a reference model of
//! CR 508-510. A reference semantics,
//! written from the
//! Comprehensive Rules and sharing no code with `src/cards/`, says what
//! those effects do to a board described by the Oracle data of the cards on
//! it. Then every card the grammar reads is cast at every set of targets
//! the engine offers on a board of fourteen permanents and four graveyard
//! cards (and, for morbid, on the same board after a creature has died),
//! and the engine is held to two things:
//!
//! - **the targets**: the engine offers exactly the target sets the text
//!   allows (CR 115.1, 601.2c) — a Doom Blade that offers a black creature,
//!   or a Smite the Monstrous that leaves out a 6/6, fails here;
//! - **the outcome**: after the spell resolves and state-based actions are
//!   checked, every player's life, hand, graveyard, exile and library, and
//!   every permanent's controller, power, toughness, damage, counters,
//!   keywords, colours, subtypes and tapped state are what the reference
//!   says. A creature's trigger asks its own questions (a target as it goes
//!   on the stack, "you may" as it resolves), so for a creature the engine
//!   is played every way its questions can be answered, and the set of
//!   games that can result must be the set the text allows: everything the
//!   rules permit is reachable, and nothing else.
//!
//! The grammar is the reviewed part: each template is one sentence shape
//! with its CR reference, and a card is covered only when every sentence of
//! its text matches one. A card it cannot read is not checked here, and is
//! counted: `the_grammar_reads_at_least_as_many_cards_as_it_did` keeps the
//! coverage from shrinking silently. Reading the text rather than
//! transcribing each card keeps the specification independent of whoever
//! wrote the card, which is the point: the engine's card says what its
//! author understood, and this says what the printed words say.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::*;
use mtg_engine::actions::{Action, CastTargetSpec, CombatPrompt, ResolvedChoice, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine;
use mtg_engine::state::{AwaitingAction, GameResult, ResolutionChoiceKind};
use mtg_engine::types::*;

// ---- the Oracle data ----

/// One card as Scryfall prints it.
#[derive(Debug, Clone)]
struct Printed {
    name: String,
    mana_cost: String,
    type_line: String,
    oracle_text: String,
    power: Option<i32>,
    toughness: Option<i32>,
    /// A double-faced card's back face (CR 712.1), with no mana cost.
    back: Option<Box<Printed>>,
    /// The colours of a colour indicator, which a back face has in place
    /// of a mana cost (CR 204.1).
    color_indicator: Vec<Color>,
}

/// [`oracle_cache`], read once.
fn cached_oracle() -> &'static BTreeMap<String, Printed> {
    static CACHE: std::sync::OnceLock<BTreeMap<String, Printed>> = std::sync::OnceLock::new();
    CACHE.get_or_init(oracle_cache)
}

/// The cards in the attacker's graveyard in an arena.
const ARENA_GRAVEYARD: [&str; 2] = ["Walking Corpse", "Grizzly Bears"];

fn oracle_cache() -> BTreeMap<String, Printed> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../data/oracle_cache.json");
    let raw = std::fs::read_to_string(path).expect("data/oracle_cache.json is readable");
    let json: serde_json::Value = serde_json::from_str(&raw).expect("the oracle cache is JSON");
    let int = |v: &serde_json::Value| v.as_str().and_then(|s| s.parse().ok());
    let face = |c: &serde_json::Value, name: &str| Printed {
        name: name.to_string(),
        mana_cost: c["mana_cost"].as_str().unwrap_or("").to_string(),
        type_line: c["type_line"].as_str().unwrap_or("").to_string(),
        oracle_text: c["oracle_text"].as_str().unwrap_or("").to_string(),
        power: int(&c["power"]),
        toughness: int(&c["toughness"]),
        back: None,
        color_indicator: c["color_indicator"].as_array().into_iter().flatten()
            .filter_map(|l| Color::ALL.into_iter().find(|k| l.as_str() == Some(&color_letter(*k).to_string())))
            .collect(),
    };
    json["cards"].as_object().expect("a cards map").iter()
        .map(|(name, c)| {
            let mut front = face(c, name);
            if let Some(b) = c.get("back_face").filter(|b| b.is_object()) {
                front.back = Some(Box::new(face(b, b["name"].as_str().unwrap_or(""))));
            }
            (name.clone(), front)
        })
        .collect()
}

impl Printed {
    /// The card types and subtypes on its type line (CR 205).
    fn types(&self) -> (Vec<String>, Vec<String>) {
        let (front, back) = self.type_line.split_once(" — ").unwrap_or((&self.type_line, ""));
        (front.split_whitespace().map(str::to_string).collect(),
         back.split_whitespace().map(str::to_string).collect())
    }

    fn has_type(&self, t: &str) -> bool {
        self.types().0.iter().any(|x| x == t)
    }

    /// Its colours: those of its colour indicator if it has one (CR 204.1),
    /// and the colours of the mana symbols in its cost (202.2).
    fn colors(&self) -> Vec<Color> {
        if !self.color_indicator.is_empty() {
            return self.color_indicator.clone();
        }
        let mut colors: Vec<Color> = Color::ALL.into_iter()
            .filter(|c| self.mana_cost.contains(&format!("{{{}}}", color_letter(*c))))
            .collect();
        colors.dedup();
        colors
    }

    /// The keywords the engine models, as the Oracle text prints them on a
    /// line of their own.
    fn keywords(&self) -> Vec<Keyword> {
        let mut out = Vec::new();
        for line in without_reminders(&self.oracle_text).lines() {
            // Protection rides on a keyword line ("Defender, protection
            // from Zombies") without being one of the engine's keywords.
            let words: Vec<&str> = line.split(',').map(str::trim)
                .filter(|w| !w.to_lowercase().starts_with("protection from "))
                .collect();
            let all: Option<Vec<Keyword>> = words.iter().map(|w| keyword_named(w)).collect();
            if let Some(ks) = all {
                out.extend(ks);
            }
        }
        out.sort_by_key(|k| k.label());
        out
    }
}

fn color_letter(c: Color) -> char {
    match c {
        Color::White => 'W',
        Color::Blue => 'U',
        Color::Black => 'B',
        Color::Red => 'R',
        Color::Green => 'G',
    }
}

fn color_named(word: &str) -> Option<Color> {
    Color::ALL.into_iter().find(|c| c.label().eq_ignore_ascii_case(word))
}

fn keyword_named(word: &str) -> Option<Keyword> {
    Keyword::ALL.into_iter().find(|k| k.label().eq_ignore_ascii_case(word))
}

/// The text with reminder text (in parentheses, CR 207.2a) removed.
fn without_reminders(text: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for ch in text.chars() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out.lines().map(str::trim_end).collect::<Vec<_>>().join("\n")
}

/// A printed mana cost, `{2}{R}`, as symbols.
fn mana_cost(printed: &str) -> Option<ManaCost> {
    let mut symbols = Vec::new();
    for sym in printed.split('}').filter(|s| !s.is_empty()) {
        let sym = sym.strip_prefix('{')?;
        if let Ok(n) = sym.parse::<u32>() {
            if n > 0 {
                symbols.push(ManaSymbol::Generic(n));
            }
        } else if let Some(c) = Color::ALL.into_iter().find(|c| sym == color_letter(*c).to_string()) {
            symbols.push(ManaSymbol::Colored(c));
        } else if sym == "X" {
            symbols.push(ManaSymbol::X);
        } else {
            return None;
        }
    }
    Some(ManaCost::new(symbols))
}

// ---- the grammar ----

/// What a target slot accepts, as the text words it (CR 115.1).
#[derive(Debug, Clone, PartialEq)]
enum Slot {
    /// "any target": a creature, a player or a planeswalker (CR 115.4).
    Any,
    /// "target player or planeswalker".
    PlayerOrPlaneswalker,
    /// "target player".
    Player,
    /// "target opponent".
    Opponent,
    /// "target <permanents>".
    Permanent(Filter),
    /// "up to N target <permanents>": any set of at most N of them
    /// (CR 601.2c). Only ever a card's one slot here, so its targets are
    /// the cast's whole target list.
    UpTo { n: usize, filter: Filter },
    /// "target card from a graveyard", "target creature card from your
    /// graveyard": a card, not a permanent (CR 115.1, 404).
    GraveyardCard { filter: Option<Filter>, yours: bool },
    /// "target spell", "target noncreature spell": a spell on the stack
    /// (CR 115.1, 405).
    Spell(Filter),
    /// "target exiled card with flashback you own": a card in exile (CR
    /// 406), one whose text has flashback, and with `yours`, its caster's.
    ExiledCard { flashback: bool, yours: bool },
    /// "up to three target cards from their graveyard" after "target
    /// player": any set of at most `n` of that player's graveyard cards,
    /// the rest of the targets after the player's (CR 601.2c).
    UpToFromThatPlayersGraveyard { n: usize },
    /// "this creature", "this land": the ability's own source. Not a
    /// target; its place in a target list is filled with the source.
    This,
    /// "enchanted creature" in an Aura's trigger: the creature it enchants.
    /// Not a target.
    EnchantedCreature,
    /// "that player" in a Curse's trigger: the player it enchants; with
    /// `or_planeswalker`, "that player or a planeswalker that player
    /// controls", which its controller chooses. Not a target.
    EnchantedPlayer { or_planeswalker: bool },
}

/// A description of permanents: any one of the alternatives ("artifact or
/// enchantment").
#[derive(Debug, Clone, PartialEq)]
struct Filter(Vec<Clause>);

/// One alternative: a head noun and what qualifies it.
#[derive(Debug, Clone, PartialEq, Default)]
struct Clause {
    /// A card type ("creature"), a subtype ("Spirit"), or none for
    /// "permanent".
    head: Option<String>,
    /// "nonblack": colours it must not have.
    not_colors: Vec<Color>,
    /// "noncreature", "nonlegendary", "non-Vampire": types, supertypes
    /// and subtypes it must not have.
    not_types: Vec<String>,
    /// "Vampire creatures": subtypes it must have.
    subtypes: Vec<String>,
    /// "with power 4 or greater", "with power 2 or less".
    min_power: Option<i32>,
    max_power: Option<i32>,
    /// "without flying".
    without: Vec<Keyword>,
    /// "with flying".
    with: Vec<Keyword>,
    /// "another": not the source of the ability (CR 109.5).
    other: bool,
    /// "Creature tokens": only tokens (CR 111.1).
    token: bool,
    /// "nontoken creature": only cards.
    nontoken: bool,
    /// "you control" (Some(true)), "you don't control" / "your opponents
    /// control" (Some(false)).
    yours: Option<bool>,
    /// "attacking".
    attacking: bool,
}

/// One thing a spell does, in the order its text says it (CR 608.2c).
#[derive(Debug, Clone, PartialEq)]
enum Effect {
    /// "deals N damage to <slot>" (CR 120.3).
    Damage { amount: u32, slot: usize },
    /// "deals N damage to each <filter>".
    DamageEach { amount: u32, filter: Filter },
    /// "<slot> gets +P/+T [and gains K] until end of turn" (CR 611.2).
    Pump { slot: usize, power: i32, toughness: i32, gains: Vec<Keyword> },
    /// "Until end of turn, this creature loses K and gains K'" (CR 611.2a,
    /// 613.1f): the loss after every gain it has.
    LoseAndGain { slot: usize, loses: Vec<Keyword>, gains: Vec<Keyword> },
    /// "<filter> get +P/+T [and gain K] until end of turn".
    PumpEach { filter: Filter, power: i32, toughness: i32, gains: Vec<Keyword> },
    /// "Destroy target ..." (CR 701.8).
    Destroy { slot: usize },
    /// "Exile target ..." (CR 701.13 then 406).
    Exile { slot: usize },
    /// "Return target ... to its owner's hand".
    ToHand { slot: usize },
    /// "Put target ... on top of its owner's library".
    ToLibraryTop { slot: usize },
    /// "Tap target ..." / "Untap target ...".
    Tap { slot: usize, tapped: bool },
    /// "Draw N cards" (CR 121.1).
    Draw { n: usize },
    /// "You gain N life" (CR 119.3).
    GainLife { n: i32 },
    /// "You lose N life".
    YouLoseLife { n: i32 },
    /// "<player slot> loses N life".
    LoseLife { slot: usize, n: i32 },
    /// "<player slot> mills N cards" (CR 701.17).
    Mill { slot: usize, n: usize },
    /// "Create N [tapped] P/T <colour> <subtypes> creature tokens [with K]"
    /// (CR 111.2).
    /// "... for each creature card in your graveyard": `n` that many times.
    /// "Create X ..., where X is half the number of Zombies you control,
    /// rounded down": that many, counted as it resolves (CR 107.3, 608.2h).
    Tokens { n: usize, power: i32, toughness: i32, colors: Vec<Color>, subtypes: Vec<String>, keywords: Vec<Keyword>, tapped: bool, per_creature_card: bool, half_of: Option<Filter> },
    /// "Its controller gains life equal to its power": the power the
    /// object last had on the battlefield (CR 608.2h).
    ControllerGainsLifeEqualToPower { slot: usize },
    /// "Put a +1/+1 counter on each of <slot>" (CR 122.1a).
    PlusCounters { slot: usize, n: u32 },
    /// "<slot a> fights <slot b>": each deals damage equal to its power to
    /// the other (CR 701.14a).
    Fight { a: usize, b: usize },
    /// "Destroy all <filter>".
    DestroyAll { filter: Filter },
    /// "You gain N life for each <thing> destroyed this way".
    GainLifePerDestroyed { n: i32 },
    /// "You gain N life for each creature card in your graveyard".
    GainLifePerCreatureCard { n: i32 },
    /// "Return target ... card from your graveyard to the battlefield
    /// [with a -1/-1 counter on it]" (CR 110.2: under its owner's, the
    /// caster's, control).
    Reanimate { slot: usize, minus_counter: bool },
    /// "Counter target spell" (CR 701.6a): it leaves the stack for its
    /// owner's graveyard, or exile when the text says "exile it instead".
    Counter { slot: usize, exile: bool },
    /// "<creatures> gain protection from non-<subtype> creatures until end
    /// of turn" (CR 702.16a, 611.2a): from every creature not of that
    /// subtype, which can't block them (702.16f) and whose damage to them
    /// is prevented (702.16e), until the cleanup step.
    ProtectionFromNonUntilEndOfTurn { filter: Filter, subtype: String },
    /// "Target player shuffles up to three target cards from their
    /// graveyard into their library": the cards still there go to that
    /// library, and the player shuffles it, cards or none (CR 701.24c).
    ShuffleIntoLibrary { player: usize },
    /// "Target instant or sorcery card in your graveyard gains flashback
    /// until end of turn. The flashback cost is equal to its mana cost"
    /// (CR 702.34a): nothing on the board shows it, which
    /// `every_flashback_grant_is_what_its_text_says` checks.
    GrantFlashback { slot: usize },
    /// "Create a token that's a copy of target creature you control" (CR
    /// 707.2, 111.1): its copiable values, not its counters, damage, state
    /// or what else changes it.
    TokenCopy { slot: usize },
    /// "Create a token that's a copy of that card", the card its cost
    /// exiled (CR 707.2, 111.1): its printed copiable values, entering as
    /// that card would, its enters trigger and all (603.6a);
    /// `every_copy_of_an_exiled_card_is_what_its_text_says` enters it each
    /// way it can.
    TokenCopyOfTheExiledCard,
    /// "This creature's owner shuffles it into their library. If that
    /// player does, they reveal cards from the top of that library until a
    /// card named ~ is revealed. The player puts that card onto the
    /// battlefield and all other cards revealed this way into their
    /// graveyard" (CR 701.24a, 701.20a, 400.7): where the shuffle puts it
    /// is random, so `every_shuffle_and_reveal_is_what_its_text_says`
    /// plays every place it can land.
    ShuffleIntoLibraryRevealUntilNamed,
    /// "Put all creature cards from all graveyards onto the battlefield
    /// under your control. They're black Zombies in addition to their other
    /// colors and types" (CR 110.2a, 613.1d-e): every creature card in every
    /// graveyard, at once, each black and a Zombie as it is.
    ReturnAllCreatureCardsAsBlackZombies,
    /// "Create a green Ooze creature token with \"This token's power and
    /// toughness are each equal to the number of slime counters on ~.\"":
    /// a creature token of those colours and subtypes whose size is that
    /// count on the source, read each time (CR 604.3, 111.4).
    TokenSizedByCounters { colors: Vec<Color>, subtypes: Vec<String>, kind: String },
    /// "Return the exiled card to the battlefield under its owner's
    /// control": the card the source's other ability exiled (CR 607.2a,
    /// 610.3), a new object.
    ReturnTheExiledCard,
    /// "Destroy all Curses attached to you" (CR 608.2f): at once, each
    /// Curse attached to its controller, whoever controls the Curse.
    DestroyCursesAttachedToYou,
    /// "Sacrifice a creature": one its controller chooses among the
    /// creatures they control as it is done, a token made before it in the
    /// same ability among them (CR 701.21a, 608.2c); [`World::sacrificed`]
    /// is one way it goes.
    SacrificeACreature,
    /// "Counter target spell unless its controller pays {N}" (CR 701.6a,
    /// 608.2g): that player chooses as it resolves, and pays with what
    /// they have, floating or tapped for; [`World::paid`] is one way it
    /// goes.
    CounterUnlessPays { slot: usize, n: u32 },
    /// "That player discards a card": the controller of the spell in
    /// `slot` as it last was (CR 608.2h), a card of their choice, paid or
    /// not (the 2011-09-22 ruling on Frightful Delusion).
    ThatPlayerDiscards { slot: usize },
    /// "Mill N cards": the controller mills (CR 701.17).
    MillYou { n: usize },
    /// "Untap all <filter>".
    UntapAll { filter: Filter },
    /// "Each player mills N cards", in turn order from the active player
    /// (CR 101.4).
    MillEach { n: usize },
    /// "Put a +1/+1 counter on each <filter>".
    PlusCountersEach { filter: Filter },
    /// "~ deals damage equal to the exiled card's power to <slot>": the
    /// card exiled to pay for it (CR 601.2h, 608.2h).
    DamageEqualToExiledPower { slot: usize },
    /// "<player slot> draws N cards".
    PlayerDraws { slot: usize, n: usize },
    /// "~ deals X damage to <slot>" (CR 107.3).
    DamageX { slot: usize },
    /// "Discard a card": one its controller chooses from their hand, as
    /// it is then (CR 701.9b).
    Discard { n: usize },
    /// "If a creature card is discarded this way, <effects>": the rest, on
    /// the same slots, when the card discarded is one.
    IfDiscardedCreature(Box<Spec>),
    /// "<slot> can't block this turn": a rule on it until the cleanup step
    /// (CR 514.2).
    CantBlockThisTurn { slot: usize },
    /// "Transform all Humans": each double-faced one; a single-faced one
    /// does nothing (CR 701.27a, d).
    TransformAll { filter: Filter },
    /// "Prevent all combat damage that would be dealt this turn by creatures
    /// other than Werewolves and Wolves" (CR 615.1).
    PreventCombatDamageExcept { except: Filter },
    /// "Reveal the top four cards of your library. Put all land cards
    /// revealed this way into your hand and the rest into your graveyard."
    RevealTopSplit { n: usize, to_hand: Filter },
    /// "Look at the top four cards of your library. Put one of them into
    /// your hand and the rest into your graveyard": one its controller
    /// chooses.
    LookTopPickOne { n: usize },
    /// "look at the top card of your library. You may reveal that card. If
    /// an instant or sorcery card is revealed this way, transform this
    /// creature."
    RevealTopTransformIf { slot: usize, kinds: Filter },
    /// "This creature gets +X/+X until end of turn, where X is the milled
    /// card's mana value": the card the mill before it took, from the top
    /// of that player's library.
    PumpByMilledManaValue { slot: usize, milled: usize },
    /// "Target player reveals their hand. You choose a nonland card from
    /// it. Exile that card." Read a sentence at a time: the reveal, then
    /// the choice, then what is done with it.
    RevealHand { slot: usize },
    ChooseNonlandFromHand { slot: usize },
    ExileChosenNonlandFromHand { slot: usize },
    /// "Choose a permanent type. Return all cards of the chosen type from
    /// your graveyard to your hand." (CR 300.1)
    ChooseAPermanentType,
    ReturnAllOfChosenType,
    /// "... deals damage to that permanent or player equal to the greatest
    /// mana value among the milled cards": the cards the mill before it
    /// took from the top of its controller's library.
    DamageGreatestMilled { slot: usize, milled: usize },
    /// "Regenerate this creature": a shield (CR 701.19a).
    Regenerate { slot: usize },
    /// "Transform this creature": it turns to its other face, unless it has
    /// transformed since the ability was put on the stack (CR 701.27a, g).
    TransformThis { slot: usize },
    /// "Put a hatchling counter on this creature": one counter of a kind
    /// with no rules of its own, which its text counts (CR 122.1).
    NamedCounter { slot: usize, kind: String },
    /// "Then if there are five or more hatchling counters on it, remove all
    /// of them and transform it": the `NamedCounter` before it, counted
    /// after it is put there (CR 608.2c, 122.8), and the transform as
    /// `TransformThis`'s.
    AtCountersRemoveAllAndTransform { slot: usize, kind: String, n: u32 },
    /// "Gain control of target creature until end of turn" or "for as long
    /// as you control ~" (CR 613.1b, 611.2b).
    GainControl { slot: usize, until_end_of_turn: bool },
    /// "That creature becomes a Vampire in addition to its other types"
    /// (CR 205.1b): for good.
    BecomesSubtype { slot: usize, subtype: String },
    /// "If that creature is a <subtype>, put N +1/+1 counters on it
    /// instead": the counters of the `PlusCounters` before it, `n_if` of
    /// them for a creature of that subtype.
    PlusCountersIfSubtype { slot: usize, n: u32, subtype: String, n_if: u32 },
    /// "<slot> gets +X/+X until end of turn, where X is the number of
    /// <filter>": counted as it resolves.
    PumpPerCount { slot: usize, power: i32, toughness: i32, filter: Filter },
    /// "Add {R}{R}{R}." (CR 106.4).
    AddMana(Vec<(ManaType, u32)>),
    /// "Exile target creature and all other creatures with the same name
    /// as that creature" (CR 201.2).
    ExileWithSameName { slot: usize },
    /// "<player slot> exiles a card from their graveyard": the card in
    /// `World::chosen`, which that player chooses; "If it's a creature
    /// card, you gain N life".
    PlayerExilesFromGraveyard { slot: usize },
    GainLifeIfExiledCreature { n: i32 },
    /// "<player slot> discards N cards": the whole hand here, no hand on
    /// the board holding more (CR 701.9a).
    PlayerDiscards { slot: usize, n: usize },
    /// "<player slot> puts the bottom card of their library into their
    /// graveyard. If it's a creature card, you create <token>".
    BottomCardToGraveyard { slot: usize },
    TokenIfCreatureCard(Box<Effect>),
    /// "Exchange your life total with this creature's toughness" (CR
    /// 701.12g, 613.4b).
    ExchangeLifeWithToughness { slot: usize },
    /// "discard N cards at random" (CR 701.9b): the cards in
    /// `World::discarded`.
    DiscardAtRandom { n: usize },
    /// "Return N <filter> cards at random from your graveyard to your hand"
    /// or "to the battlefield": the cards in `World::chosen`.
    ReturnAtRandom { n: usize, filter: Option<Filter>, to_battlefield: bool },
    /// "Search your library for a basic land card, reveal it, put it into
    /// your hand, then shuffle", or for "its controller", the controller of
    /// the permanent in `of` as it was, onto the battlefield; with
    /// `morbid_battlefield`, "you may put that card onto the battlefield
    /// instead ... if a creature died this turn" (CR 701.23).
    SearchForBasicLand { of: Option<usize>, to_battlefield: bool, morbid_battlefield: bool },
    /// "Search your library for a Curse card, put it onto the battlefield
    /// attached to target player, then shuffle" (CR 701.23b, 303.4): any
    /// Curse card there, by name, or none, a search for a card of a stated
    /// quality being free to fail; it enters attached to that player, and
    /// the library is shuffled either way.
    SearchForCurseAttachedTo { player: usize },
    /// A dies trigger's "exile it": the card the creature became, from its
    /// owner's graveyard (CR 400.7, 400.7e).
    ExileItFromGraveyard,
    /// "<player slot> sacrifices a creature of their choice" (CR 701.21a):
    /// the creature in `World::chosen`.
    SacrificeOfTheirChoice { slot: usize },
    /// "Each player chooses a creature they control." (CR 101.4: in turn
    /// order), and "Destroy the rest.": every other creature, at once.
    EachPlayerChoosesACreature,
    DestroyTheRest,
    /// "Regenerate all <filter>".
    RegenerateAll { filter: Filter },
    /// "You gain life equal to the sacrificed creature's toughness": its
    /// toughness as it last existed on the battlefield (CR 608.2h).
    GainLifeEqualToSacrificedToughness,
    /// "<slot> gets +X/+0 [and gains K] until end of turn": `power` and
    /// `toughness` times X.
    PumpX { slot: usize, power: i32, toughness: i32, gains: Vec<Keyword> },
    /// Equip's "Attach to target creature you control" (CR 702.6a, 701.3):
    /// the source becomes attached to it, coming off what it was on.
    Attach { slot: usize },
    /// "That player exiles N cards from their graveyard": of their choice,
    /// all of them when they have no more than N.
    ExileFromGraveyard { slot: usize, n: usize },
    /// "That creature deals damage equal to its power to him", after the
    /// source has dealt damage to the creature in `slot`: as much damage as
    /// its power is then, to the source, a planeswalker losing that many
    /// loyalty counters (CR 120.3c), and lifelink gaining the creature's
    /// controller as much (702.15b).
    ItsPowerToThis { slot: usize },
    /// "Each player discards a card": each chooses one of their hand,
    /// the active player first, and all are discarded at once (CR 101.4,
    /// 701.9a).
    EachPlayerDiscards,
    /// "If you do, search your library for a creature card, reveal it, put
    /// it into your hand, then shuffle", after "Sacrifice a creature": only
    /// if a creature was sacrificed, and a search for a card of a stated
    /// quality may find nothing (701.23b).
    IfSacrificedSearchForCreatureCard,
    /// "<creatures> gain K and get +X/+X until end of turn, where X is the
    /// number of creature cards in your graveyard": X counted once, as it
    /// resolves, and only the creatures there then (CR 608.2h, 611.2c).
    PumpEachPerCreatureCard { filter: Filter, gains: Vec<Keyword> },
    /// "Separate all permanents target player controls into two piles.
    /// That player sacrifices all permanents in the pile of their choice":
    /// any pile, the empty one too, may be the one that player sacrifices.
    PilesSacrificed { slot: usize },
}

/// A card's text, read.
#[derive(Debug, Clone, PartialEq, Default)]
struct Spec {
    slots: Vec<Slot>,
    effects: Vec<Effect>,
    /// "This spell costs {1} less to cast for each creature on the
    /// battlefield" (CR 601.2f).
    cheaper_per_creature: bool,
    /// "Creature spells you cast cost {N} less to cast": N, taken from the
    /// generic part of its controller's creature spells' costs while it
    /// is on the battlefield (CR 601.2f, 118.7a).
    creature_spells_cost_less: Option<u32>,
    /// "You may pay {0} rather than pay the mana cost for Zombie creature
    /// spells you cast": the subtype whose creature spells its controller
    /// may cast for nothing instead (CR 118.9, 601.2b).
    zero_instead_for: Option<String>,
    /// "As this enchantment enters, choose a nonland card name. Spells with
    /// the chosen name can't be cast" (CR 614.12, 201.4a, 101.2): a name its
    /// controller chooses among every nonland card's, and no spell of that
    /// name cast by anyone while it is there. Checked on its own, as its
    /// question has a few hundred answers.
    bans_a_chosen_name: bool,
    /// "Morbid — ~ deals N damage instead if a creature died this turn":
    /// which effect's amount, and what it becomes (CR 207.2c: an ability
    /// word has no rules meaning; the condition is the text after it).
    morbid: Option<(usize, u32)>,
    /// A creature spell whose text is only keywords: it resolves into a
    /// permanent with its printed characteristics (CR 608.3a).
    permanent: bool,
    /// "Flash" (CR 702.8): castable whenever its controller has priority.
    flash: bool,
    /// "Flashback {cost}" (CR 702.34a): castable from its owner's
    /// graveyard for that cost, and exiled as it leaves the stack.
    flashback: Option<ManaCost>,
    /// "Choose one —" and a bullet for each mode (CR 700.2): each mode its
    /// own slots and effects. A mode is told by how many targets it takes,
    /// as each mode read here takes a different number.
    modes: Vec<Spec>,
    /// "Each instant and sorcery card in your graveyard gains flashback
    /// until end of turn. The flashback cost is equal to its mana cost"
    /// (CR 702.34a, 611.2c): the cards there as it resolves, and only those.
    grants_flashback_to_your_graveyard: bool,
    /// "This creature enters tapped" (CR 614.1d).
    enters_tapped: bool,
    /// "Morbid — This creature enters with N +1/+1 counters on it if a
    /// creature died this turn" (CR 614.1c).
    enters_with_counters_if_morbid: Option<u32>,
    /// "~'s power and toughness are each equal to the number of creatures
    /// you control" (CR 604.3, 613.4a).
    pt_is_creatures_you_control: bool,
    /// "When this creature enters, ..." (CR 603.6a), read as a spec of its
    /// own: its targets are chosen as it is put on the stack (603.3d).
    etb: Option<Box<Trigger>>,
    /// "When this creature dies, ..." (CR 700.4, 603.6c): a leaves-the-
    /// battlefield trigger, which looks back at the creature as it was.
    dies: Option<Box<Trigger>>,
    /// "Whenever another creature dies, ...": a trigger on other deaths.
    watch: Option<Box<Watch>>,
    /// "At the beginning of your upkeep, ..." or, on a Curse, "... of
    /// enchanted player's upkeep, ...".
    upkeep: Option<Box<Upkeep>>,
    /// "At the beginning of your end step, ..." or "... of each end step".
    end_step: Option<Box<EndStep>>,
    /// "Whenever you cast <a spell>, ...".
    on_cast: Option<Box<CastWatch>>,
    /// "Whenever another <creature> enters, ...".
    on_enter: Option<Box<EnterWatch>>,
    /// An Aura's 'Enchanted creature ... has "{B}: Regenerate this
    /// creature."': activated abilities of the creature it is attached to,
    /// "this creature" being that creature (CR 113.2c, 604.1).
    grants: Vec<Activated>,
    /// An Aura's "Enchant creature" / "Enchant player" (CR 303.4a, 702.5):
    /// the slot its spell targets, the first of `slots`.
    enchants: bool,
    /// Static abilities: continuous effects while it is on the battlefield
    /// (CR 604.1, 611.3).
    statics: Vec<Static>,
    /// A land, and the basic land types that let it enter untapped ("This
    /// land enters tapped unless you control a Mountain or a Plains"; none
    /// for a land that always enters untapped).
    land: Option<Option<Vec<String>>>,
    /// Mana abilities (CR 605.1a), a basic land's from its type (305.6).
    mana: Vec<ManaAbility>,
    /// Activated abilities other than mana abilities (CR 602).
    activated: Vec<Activated>,
    /// "As an additional cost to cast this spell, sacrifice a creature" or
    /// "exile N creature cards from your graveyard" (CR 601.2b, 601.2h).
    additional: Option<Additional>,
    /// "~'s power and toughness are each equal to the number of creature
    /// cards in your graveyard" (CR 604.3).
    pt_is_creature_cards: bool,
    /// "... equal to the number of cards in your hand".
    pt_is_cards_in_hand: bool,
    /// "If you would draw a card while your library has no cards in it, you
    /// win the game instead" (CR 614.1a, 104.2b): the draw that would lose
    /// the game (704.5b) wins it for its controller.
    wins_drawing_from_empty_library: bool,
    /// "As long as this creature is in your graveyard, each Human creature you
    /// control enters with an additional +1/+1 counter on it" (CR 614.1d,
    /// 614.12): the subtype, while the card is in its owner's graveyard.
    from_the_graveyard_enters_with_a_counter: Option<String>,
    /// "This creature enters with a +1/+1 counter on it for each other
    /// Zombie you control and each Zombie card in your graveyard" (CR
    /// 614.1c): the subtype, counted for the player it enters under.
    enters_with_a_counter_for_each: Option<String>,
    /// "This creature enters with X +1/+1 counters on it" (CR 614.1c,
    /// 107.3a): the X its spell was cast with.
    enters_with_x_counters: bool,
    /// "You may have this creature enter as a copy of any creature on the
    /// battlefield, except it has ..." (CR 614.12a, 707.9): a choice, not a
    /// target, among the creatures there before it, or none and itself.
    /// What the exception gives the copy is not observed here.
    may_enter_as_a_copy: bool,
    /// "You may cast this card from your graveyard" (CR 601.3): for its
    /// printed cost and timing, from its owner's graveyard.
    castable_from_graveyard: bool,
    /// What it says about attacking, blocking and combat damage.
    combat: CombatText,
    /// A werewolf: "At the beginning of each upkeep, if no spells were cast
    /// last turn, transform this creature", and on its back face, whose
    /// text is read too, "... if a player cast two or more spells last
    /// turn, transform this creature" (CR 603.4, 701.27, 712).
    werewolf: bool,
}

/// A mana ability: "{T}: Add {R} or {W}.", "{T}: Add {C}{C}.", "{1}, {T}:
/// Add one mana of any color." (CR 605.1a). "{T}, Mill a card: Add {C}." is
/// none: a mana ability's "cost and effect don't move any card to or from a
/// library". It is an [`Activated`] like any other.
#[derive(Debug, Clone, PartialEq)]
struct ManaAbility {
    /// Mana paid to activate it, all generic here.
    cost: u32,
    /// What one activation can make: one choice of these.
    options: Vec<Vec<(ManaType, u32)>>,
}

impl ManaAbility {
    /// Read "<cost>: Add <mana>.", or nothing if the line is not a mana
    /// ability the grammar knows.
    fn read(line: &str) -> Option<ManaAbility> {
        let (cost, add) = line.split_once(": Add ")?;
        let add = add.strip_suffix('.')?;
        let mut ability = ManaAbility { cost: 0, options: Vec::new() };
        let mut tap = false;
        for part in cost.split(", ") {
            match part {
                "{T}" => tap = true,
                _ => ability.cost = part.strip_prefix('{')?.strip_suffix('}')?.parse().ok()?,
            }
        }
        if !tap {
            return None;
        }
        if add == "one mana of any color" {
            ability.options = Color::ALL.into_iter().map(|c| vec![(ManaType::from(c), 1)]).collect();
        } else {
            for option in add.split(" or ") {
                // "{C}{C}" is two of one kind in one activation.
                let mut made: Vec<(ManaType, u32)> = Vec::new();
                for sym in option.split_inclusive('}') {
                    let mt = mana_named(sym)?;
                    match made.iter_mut().find(|(t, _)| *t == mt) {
                        Some((_, n)) => *n += 1,
                        None => made.push((mt, 1)),
                    }
                }
                ability.options.push(made);
            }
        }
        Some(ability)
    }

    /// How many of the engine's ability indices it takes: one per option,
    /// as the cards declare them (Shimmering Grotto's "any color" is five).
    fn indices(&self) -> usize {
        self.options.len()
    }
}

/// A creature's text about combat: restrictions on blocking it or by it,
/// protection, forced attacks, conditional haste, and what dealing combat
/// damage to a player does.
#[derive(Debug, Clone, PartialEq, Default)]
struct CombatText {
    /// "This creature can't block." (CR 509.1b)
    cant_block: bool,
    /// "Whenever this creature deals combat damage to a creature, flip a
    /// coin. If you win the flip, destroy that creature." (CR 705, 701.8):
    /// each creature it damages, destroyed or not, at random.
    flips_to_destroy_what_it_damages: bool,
    /// "Whenever a creature dealt damage by this creature this turn dies,
    /// you gain life equal to that creature's toughness" (CR 603.2,
    /// 603.10a): each creature it deals damage, dying this turn while it is
    /// there or as it leaves, gains its controller that creature's last
    /// toughness (608.2h).
    gains_life_when_what_it_damaged_dies: bool,
    /// "Whenever this creature attacks, destroy target creature defending
    /// player controls, then put a +1/+1 counter on this creature" (CR
    /// 508.2, 603.3d): a trigger with a target, resolved before blockers
    /// are declared, and removed with no target to choose.
    on_attack: Option<Box<Trigger>>,
    /// "This creature can't be blocked."
    cant_be_blocked: bool,
    /// "This creature can't be blocked except by creatures with flying or
    /// reach."
    only_by_flying_or_reach: bool,
    /// "This creature can't be blocked by Humans.": the subtypes that
    /// can't block it.
    not_blocked_by: Vec<String>,
    /// "Protection from Zombies" (CR 702.16): the subtypes it has
    /// protection from. It can't be blocked by them (702.16f) and damage
    /// they would deal it is prevented (702.16e).
    protection_from: Vec<String>,
    /// "This creature attacks each combat if able." (CR 508.1d)
    attacks_each_combat: bool,
    /// "This creature has haste as long as an opponent controls a Human."
    haste_if_opponent_controls: Option<String>,
    /// "Whenever this creature deals combat damage to a player, ..." (CR
    /// 510.3a, 603.2).
    on_damage_to_player: Vec<OnPlayerDamage>,
    /// "Whenever this creature attacks, create <tokens> that's tapped and
    /// attacking [for each creature card in your graveyard]. [Exile that
    /// token at end of combat.]" (CR 508.4).
    on_attack_tokens: Option<AttackTokens>,
    /// "Whenever this creature blocks or becomes blocked by a creature,
    /// this creature deals N damage to that creature." (CR 509.3b, 509.3d)
    block_damage: Option<u32>,
    /// "Whenever this creature attacks or blocks, other Humans you control
    /// get +1/+1 until end of turn." (CR 508.3a, 509.3a)
    attack_or_block_pump: Option<(Filter, (i32, i32))>,
    /// An Equipment's "Whenever equipped creature attacks, defending player
    /// reveals cards from the top of their library until they reveal a land
    /// card. The creature gets +1/+0 until end of turn for each card
    /// revealed this way. That player puts the revealed cards into their
    /// graveyard."
    reveal_until_land: bool,
    /// An Aura's "Whenever enchanted creature deals damage to an opponent,
    /// you may draw a card."
    may_draw_on_damage_to_opponent: bool,
    /// An Equipment's "Whenever equipped creature blocks or becomes blocked
    /// by a <type>, destroy that creature. It can't be regenerated."
    stake: Option<String>,
    /// "Whenever a <type> you control deals combat damage to a player, put
    /// a +1/+1 counter on it."
    counters_on_yours: Option<String>,
    /// A Curse's "Whenever a creature deals combat damage to enchanted
    /// player, put a +1/+1 counter on that creature."
    counters_on_damage_to_enchanted: bool,
}

/// Tokens a creature's attack makes, tapped and attacking.
#[derive(Debug, Clone, PartialEq)]
struct AttackTokens {
    power: i32,
    toughness: i32,
    colors: Vec<Color>,
    subtypes: Vec<String>,
    keywords: Vec<Keyword>,
    per_creature_card: bool,
    exile_at_end_of_combat: bool,
}

/// What "whenever this creature deals combat damage to a player" does.
#[derive(Debug, Clone, PartialEq)]
enum OnPlayerDamage {
    /// "put a +1/+1 counter on it", "put two +1/+1 counters on it".
    CountersOnSelf(u32),
    /// "draw a card".
    Draw(usize),
    /// "it deals that much damage to each creature that player controls".
    ThatMuchToEachCreatureThatPlayerControls,
}

/// "Humans" → "Human", "Werewolves" → "Werewolf": a subtype from its
/// plural, as rules text prints it.
fn singular(word: &str) -> String {
    match word.strip_suffix("ves") {
        Some(stem) => format!("{stem}f"),
        None => word.strip_suffix('s').unwrap_or(word).to_string(),
    }
}

impl CombatText {
    /// Read one line of a creature's text about combat, if it is one.
    fn read(&mut self, line: &str) -> Option<()> {
        match line {
            "This creature can't block." => self.cant_block = true,
            "Whenever this creature deals combat damage to a creature, flip a coin. If you win the flip, destroy that creature." => self.flips_to_destroy_what_it_damages = true,
            "Whenever a creature dealt damage by this creature this turn dies, you gain life equal to that creature's toughness." => self.gains_life_when_what_it_damaged_dies = true,
            "This creature can't be blocked." => self.cant_be_blocked = true,
            "This creature can't be blocked except by creatures with flying or reach." => self.only_by_flying_or_reach = true,
            "This creature attacks each combat if able." => self.attacks_each_combat = true,
            _ => {
                if let Some(t) = line.strip_prefix("This creature can't be blocked by ").and_then(|r| r.strip_suffix('.')) {
                    self.not_blocked_by.push(singular(t));
                } else if let Some(t) = line.strip_prefix("This creature has haste as long as an opponent controls a ").and_then(|r| r.strip_suffix('.')) {
                    self.haste_if_opponent_controls = Some(t.to_string());
                } else if let Some(effect) = line.strip_prefix("Whenever this creature deals combat damage to a player, ").and_then(|r| r.strip_suffix('.')) {
                    let e = match effect {
                        "draw a card" => OnPlayerDamage::Draw(1),
                        "it deals that much damage to each creature that player controls" => OnPlayerDamage::ThatMuchToEachCreatureThatPlayerControls,
                        _ => {
                            let n = effect.strip_prefix("put ")?
                                .strip_suffix(" +1/+1 counter on it")
                                .or_else(|| effect.strip_prefix("put ")?.strip_suffix(" +1/+1 counters on it"))?;
                            OnPlayerDamage::CountersOnSelf(number(n)?)
                        }
                    };
                    self.on_damage_to_player.push(e);
                } else if let Some(rest) = line.strip_prefix("Whenever this creature attacks, ").filter(|r| r.starts_with("destroy target ")) {
                    let mut trigger = Trigger::default();
                    trigger.spec.sentence(&capitalized(rest))?;
                    self.on_attack = Some(Box::new(trigger));
                } else if let Some(rest) = line.strip_prefix("Whenever this creature attacks, create ").or_else(|| line.strip_prefix("Whenever ~ attacks, create ")) {
                    let (rest, exile_at_end_of_combat) = match rest.strip_suffix(" Exile that token at end of combat.") {
                        Some(r) => (r, true),
                        None => (rest, false),
                    };
                    let rest = rest.strip_suffix('.')?;
                    if !rest.contains(" that's tapped and attacking") {
                        return None;
                    }
                    let mut tokens = Spec::default();
                    tokens.tokens(&rest.replacen(" that's tapped and attacking", "", 1))?;
                    let Some(Effect::Tokens { n: 1, power, toughness, colors, subtypes, keywords, tapped: false, per_creature_card, half_of: None }) = tokens.effects.pop() else {
                        return None;
                    };
                    self.on_attack_tokens = Some(AttackTokens { power, toughness, colors, subtypes, keywords, per_creature_card, exile_at_end_of_combat });
                } else if line == "Whenever equipped creature attacks, defending player reveals cards from the top of their library until they reveal a land card. The creature gets +1/+0 until end of turn for each card revealed this way. That player puts the revealed cards into their graveyard." {
                    self.reveal_until_land = true;
                } else if line == "Whenever enchanted creature deals damage to an opponent, you may draw a card." {
                    self.may_draw_on_damage_to_opponent = true;
                } else if let Some((who, pt)) = line.strip_prefix("Whenever this creature attacks or blocks, ")
                    .and_then(|r| r.strip_suffix(" until end of turn."))
                    .and_then(|r| r.split_once(" get "))
                {
                    self.attack_or_block_pump = Some((filter(who)?, pt_change(pt)?));
                } else if let Some(n) = line.strip_prefix("Whenever this creature blocks or becomes blocked by a creature, this creature deals ")
                    .and_then(|r| r.strip_suffix(" damage to that creature."))
                {
                    self.block_damage = Some(number(n)?);
                } else if let Some(t) = line.strip_prefix("Whenever a ")
                    .and_then(|r| r.strip_suffix(" you control deals combat damage to a player, put a +1/+1 counter on it."))
                {
                    self.counters_on_yours = Some(t.to_string());
                } else if let Some(t) = line.strip_prefix("Whenever equipped creature blocks or becomes blocked by a ")
                    .and_then(|r| r.strip_suffix(", destroy that creature. It can't be regenerated."))
                {
                    self.stake = Some(t.to_string());
                } else if line == "Whenever a creature deals combat damage to enchanted player, put a +1/+1 counter on that creature." {
                    self.counters_on_damage_to_enchanted = true;
                } else if let Some(rest) = line.strip_prefix("Protection from ") {
                    // "Protection from Vampires, from Werewolves, and from
                    // Zombies": one ability per quality (CR 702.16g).
                    for part in rest.split(", ") {
                        let t = part.trim_start_matches("and ").trim_start_matches("from ");
                        self.protection_from.push(singular(t));
                    }
                } else {
                    return None;
                }
            }
        }
        Some(())
    }
}

/// An additional cost to cast a spell.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Additional {
    SacrificeCreature,
    ExileCreatureCards(usize),
    /// "exile X cards from your graveyard": any number of any cards, X
    /// being how many.
    ExileXCards,
}

impl Additional {
    fn read(line: &str) -> Option<Additional> {
        let rest = line.strip_prefix("As an additional cost to cast this spell, ")?.strip_suffix('.')?;
        if rest == "sacrifice a creature" {
            return Some(Additional::SacrificeCreature);
        }
        if rest == "exile X cards from your graveyard" {
            return Some(Additional::ExileXCards);
        }
        let n = rest.strip_prefix("exile ")?
            .strip_suffix(" creature card from your graveyard")
            .or_else(|| rest.strip_prefix("exile ")?.strip_suffix(" creature cards from your graveyard"))?;
        Some(Additional::ExileCreatureCards(number(n)? as usize))
    }
}

/// "<cost>: <effect>" (CR 602.1).
#[derive(Debug, Clone, PartialEq)]
struct Activated {
    /// Its place among the card's abilities, mana abilities included, in
    /// the order the text prints them: the engine's `ability_index`.
    index: usize,
    mana: ManaCost,
    /// "{T}" (CR 107.5).
    tap: bool,
    /// "Sacrifice this creature" (CR 602.1a, 701.21).
    sacrifice_self: bool,
    /// "Activate only once each turn" (CR 602.5b).
    once_each_turn: bool,
    /// "Activate only as a sorcery", and equip (CR 602.5d, 702.6a).
    sorcery: bool,
    /// "Activate only if you control five or more Vampires" (CR 602.5b):
    /// how many, and of what subtype.
    if_you_control: Option<(usize, String)>,
    /// "Sacrifice a creature" or "Sacrifice another creature" in the cost
    /// (CR 602.2b, 601.2h).
    sacrifice: Option<Sacrifice>,
    /// "Exile a creature card from your graveyard" in the cost.
    exile_creature_card: bool,
    /// "Tap two untapped creatures you control" in the cost: how many,
    /// chosen among the others as it is activated (CR 602.2b, 601.2h); a
    /// creature not yet under its controller's control since their turn
    /// began may be tapped so (302.6 limits only its own {T}).
    tap_others: usize,
    /// "Activate only if a creature died this turn" (CR 602.5b), after its
    /// "Morbid —" ability word (207.2c).
    morbid: bool,
    /// "Remove a +1/+1 counter from this creature" in the cost (CR 602.2b,
    /// 118.3): payable only with one there.
    remove_counter: bool,
    /// "Sacrifice Blazing Torch" in the cost of an ability it grants: the
    /// permanent granting it, not the creature it is on (CR 701.21a).
    sacrifice_granter: bool,
    /// "Exile a creature card from your graveyard and pay its mana cost"
    /// (Back from the Brink): the card exiled is chosen as the ability is
    /// activated, and its mana cost is the ability's, X being 0 (CR
    /// 602.2b, 107.3); [`Activated::mana`] is then nothing of its own.
    pays_the_exiled_cards_cost: bool,
    /// "Discard a card" in the cost: any card of its controller's hand,
    /// chosen as it is activated (CR 602.2b, 701.9a).
    discard: bool,
    /// "Mill a card" in the cost: how many, payable only with that many in
    /// its controller's library (CR 701.17b).
    mill: usize,
    /// "Remove three study counters from ~" in the cost: that many of that
    /// kind, payable only with them there (CR 118.3).
    remove_named: Option<(String, u32)>,
    spec: Spec,
}

/// Which creature a cost may sacrifice.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Sacrifice {
    AnyCreature,
    /// Not the source (CR 109.5).
    AnotherCreature,
}

/// Read "<cost>: <effect>" when the cost is mana, {T} and sacrificing the
/// source, and the effect is sentences the grammar reads.
fn read_activated(line: &str, index: usize) -> Option<Activated> {
    let (cost, effect) = line.strip_prefix("Morbid — ").unwrap_or(line).split_once(": ")?;
    let mut ability = Activated {
        index, mana: ManaCost::free(), tap: false, sacrifice_self: false, once_each_turn: false, sorcery: false,
        sacrifice: None, exile_creature_card: false, if_you_control: None, tap_others: 0, morbid: false, remove_counter: false, sacrifice_granter: false,
        pays_the_exiled_cards_cost: false, discard: false, mill: 0, remove_named: None, spec: Spec::default(),
    };
    if effect == "Put all creature cards from all graveyards onto the battlefield under your control. They're black Zombies in addition to their other colors and types." {
        for part in cost.split(", ") {
            match part {
                "{T}" => ability.tap = true,
                _ if part.starts_with("Remove ") && part.ends_with(" counters from ~ and sacrifice it") => {
                    let (n, kind) = part.strip_prefix("Remove ")?.strip_suffix(" counters from ~ and sacrifice it")?.split_once(' ')?;
                    ability.remove_named = Some((kind.to_string(), number(n)?));
                    ability.sacrifice_self = true;
                }
                _ => return None,
            }
        }
        ability.spec.effects.push(Effect::ReturnAllCreatureCardsAsBlackZombies);
        return Some(ability);
    }
    if effect == "This creature's owner shuffles it into their library. If that player does, they reveal cards from the top of that library until a card named ~ is revealed. The player puts that card onto the battlefield and all other cards revealed this way into their graveyard." {
        ability.mana = mana_cost(cost)?;
        ability.spec.effects.push(Effect::ShuffleIntoLibraryRevealUntilNamed);
        return Some(ability);
    }
    for part in cost.split(", ") {
        match part {
            "{T}" => ability.tap = true,
            "Sacrifice this creature" | "Sacrifice this land" | "Sacrifice this artifact" | "Sacrifice this enchantment" => ability.sacrifice_self = true,
            "Sacrifice a creature" => ability.sacrifice = Some(Sacrifice::AnyCreature),
            "Sacrifice another creature" => ability.sacrifice = Some(Sacrifice::AnotherCreature),
            "Exile a creature card from your graveyard" => ability.exile_creature_card = true,
            "Exile a creature card from your graveyard and pay its mana cost" => {
                ability.exile_creature_card = true;
                ability.pays_the_exiled_cards_cost = true;
            }
            "Remove a +1/+1 counter from this creature" => ability.remove_counter = true,
            "Sacrifice ~" => ability.sacrifice_granter = true,
            "Discard a card" => ability.discard = true,
            "Mill a card" => ability.mill = 1,
            _ if part.starts_with("Remove ") && part.ends_with(" counters from ~ and sacrifice it") => {
                let (n, kind) = part.strip_prefix("Remove ")?.strip_suffix(" counters from ~ and sacrifice it")?.split_once(' ')?;
                ability.remove_named = Some((kind.to_string(), number(n)?));
                ability.sacrifice_self = true;
            }
            _ if part.starts_with("Tap ") && part.ends_with(" untapped creatures you control") => {
                ability.tap_others = number(part.strip_prefix("Tap ")?.strip_suffix(" untapped creatures you control")?)? as usize;
            }
            _ if part.starts_with('{') => ability.mana = mana_cost(part)?,
            _ => return None,
        }
    }
    for sentence in effect.split_inclusive(". ") {
        if sentence.trim() == "Activate only once each turn." {
            ability.once_each_turn = true;
        } else if sentence.trim() == "Activate only as a sorcery." {
            ability.sorcery = true;
        } else if sentence.trim() == "Activate only if a creature died this turn." {
            ability.morbid = true;
        } else if sentence.trim() == "Create a token that's a copy of that card." && ability.exile_creature_card {
            ability.spec.effects.push(Effect::TokenCopyOfTheExiledCard);
        } else if let Some((n, what)) = sentence.trim().strip_prefix("Activate only if you control ")
            .and_then(|r| r.strip_suffix('.'))
            .and_then(|r| r.split_once(" or more "))
        {
            ability.if_you_control = Some((number(n)? as usize, singular(what)));
        } else {
            ability.spec.sentence(sentence)?;
        }
    }
    (!ability.spec.effects.is_empty()).then_some(ability)
}

/// A planeswalker face as the grammar reads it (CR 306): its loyalty
/// abilities in the order printed, and "When ~ has N or fewer loyalty
/// counters on him, transform him".
#[derive(Debug, Clone, PartialEq)]
struct Walker {
    abilities: Vec<LoyaltyAbility>,
    transforms_at: Option<u32>,
}

/// "+N: <effect>", "−N: <effect>" or "0: <effect>": the loyalty counters
/// put on it or removed from it as the cost (CR 606.4), and what it does.
#[derive(Debug, Clone, PartialEq)]
struct LoyaltyAbility {
    change: i32,
    spec: Spec,
}

/// Read a planeswalker face. It names itself by its name or by its
/// subtype ("Garruk deals 3 damage"), both read as `~`, and "him" or
/// "her" (CR 201.5).
fn read_planeswalker(card: &Printed) -> Result<Walker, String> {
    if !card.has_type("Planeswalker") {
        return Err("not a planeswalker".to_string());
    }
    let mut text = without_reminders(&card.oracle_text).replace(&card.name, "~");
    for short in card.types().1 {
        text = text.replace(&format!("{short} "), "~ ");
    }
    let mut walker = Walker { abilities: Vec::new(), transforms_at: None };
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let unread = || format!("cannot read {line:?}");
        if let Some(n) = line.strip_prefix("When ~ has ").and_then(|r| r.strip_suffix(" or fewer loyalty counters on him, transform him.")) {
            walker.transforms_at = Some(number(n).ok_or_else(unread)?);
            continue;
        }
        let (cost, effect) = line.split_once(": ").ok_or_else(unread)?;
        let change: i32 = match cost {
            "0" => 0,
            _ => match (cost.strip_prefix('+'), cost.strip_prefix('\u{2212}')) {
                (Some(n), _) => n.parse().map_err(|_| unread())?,
                (_, Some(n)) => -n.parse::<i32>().map_err(|_| unread())?,
                _ => return Err(unread()),
            },
        };
        let mut spec = Spec::default();
        if effect == "Separate all permanents target player controls into two piles. That player sacrifices all permanents in the pile of their choice." {
            let slot = spec.slot(Slot::Player);
            spec.effects.push(Effect::PilesSacrificed { slot });
        } else {
            for sentence in effect.split_inclusive(". ") {
                spec.sentence(sentence).ok_or_else(unread)?;
            }
        }
        walker.abilities.push(LoyaltyAbility { change, spec });
    }
    if walker.abilities.is_empty() {
        return Err("no loyalty abilities".to_string());
    }
    Ok(walker)
}

/// A planeswalker's face, the front of its card if it is the back, and
/// what the grammar reads of it.
type WalkerFace = (Printed, Option<Printed>, Result<Walker, String>);

/// Each planeswalker face in the pool, read: the face, its front face if
/// it is a back face, and its reading.
fn planeswalker_faces() -> Vec<WalkerFace> {
    let mut faces = Vec::new();
    for card in cached_oracle().values().filter(|c| c.has_type("Planeswalker")) {
        faces.push((card.clone(), None, read_planeswalker(card)));
        if let Some(back) = card.back.as_deref().filter(|b| b.has_type("Planeswalker")) {
            faces.push((back.clone(), Some(card.clone()), read_planeswalker(back)));
        }
    }
    faces
}

/// A static ability that changes power, toughness or keywords (CR 613.4c,
/// 613.1f).
#[derive(Debug, Clone, PartialEq)]
enum Static {
    /// "Enchanted creature gets +P/+T [and has K]", "Equipped creature has
    /// K", "+X/+X, where X is the number of creature cards in your
    /// graveyard", and "As long as equipped creature is a Human, it gets
    /// +1/+1": what an Aura or Equipment does to the creature it is
    /// attached to (CR 303.4, 301.5).
    Enchanted { power: i32, toughness: i32, has: Vec<Keyword>, per: Option<Per>, if_subtype: Option<String> },
    /// "<creatures> get +P/+T [and have K]"; with `enchanted_player`, the
    /// creatures that player controls ("Creatures enchanted player controls
    /// get -1/-1"). "Other" leaves out the source (CR 109.5).
    Group { filter: Filter, enchanted_player: bool, power: i32, toughness: i32, has: Vec<Keyword> },
    /// "This creature gets +P/+T for each <permanent>": the change, as
    /// many times as there are of them when it applies (CR 611.3a).
    PerEach { filter: Filter, power: i32, toughness: i32 },
    /// "As long as you control a <subtype>, this creature has K" (CR
    /// 611.3a, 604.1).
    IfYouControl { subtype: String, has: Vec<Keyword> },
    /// What an Aura stops or makes a creature do: "Enchanted creature
    /// can't attack or block", "... attacks each combat if able",
    /// "Prevent all combat damage that would be dealt to and dealt by
    /// enchanted creature", "... doesn't untap during its controller's
    /// untap step"; with `group`, the creatures the enchanted player
    /// controls ("attack each combat if able"); with `unless_subtype`, only
    /// while it is not one ("Otherwise, it can't attack or block").
    Restricts { group: bool, what: Vec<Restriction>, unless_subtype: Option<String> },
    /// What a creature's own text stops it doing: "This creature doesn't
    /// untap during your untap step" (CR 502.3).
    RestrictsItself { what: Vec<Restriction> },
    /// "This creature has K as long as it has K'": as long as it has K'
    /// printed or gained until end of turn, and not lost (CR 611.3a,
    /// 613.1f).
    AsLongAsItHas { keyword: Keyword, has: Vec<Keyword> },
    /// "If this creature would be dealt damage, prevent that damage and
    /// remove a +1/+1 counter from it" (CR 615.1a, 615.5): any damage at
    /// all, a counter for each time, none removed when it has none.
    DamageRemovesACounterInstead,
    /// "Creatures you control enter as a copy of this creature" (CR 614.1d,
    /// 707.2): each creature entering under its controller enters as a
    /// copy of it, its name and all.
    CreaturesYouControlEnterAsACopy,
    /// "Equipped creature can't be blocked by Vampires or Zombies" (CR
    /// 509.1b): the subtypes whose creatures can't block the creature it is
    /// attached to.
    AttachedNotBlockedBy(Vec<String>),
    /// "If a Zombie you control would deal combat damage to a player,
    /// instead that player mills that many cards" (CR 614.1a, 701.17a):
    /// the subtype; no damage is dealt, so nothing that damage would do.
    MillsInsteadOfCombatDamage(String),
    /// "Whenever a creature card is put into an opponent's graveyard from
    /// their library, exile that card and create a 2/2 black Zombie creature
    /// token" (CR 603.2, 406): for each such card, milled anyhow.
    OpponentsMilledCreaturesBecomeZombies,
    /// "You have hexproof": its controller can't be the target of spells
    /// or abilities their opponents control (CR 702.11c).
    YouHaveHexproof,
    /// "If an effect would create one or more tokens under your control, it
    /// creates twice that many of those tokens instead" (CR 614.1a): each
    /// such permanent its controller controls doubles again (616.1).
    DoublesYourTokens,
    /// "Activated abilities of artifacts can't be activated" (CR 602.5):
    /// every player's artifacts, mana abilities included (605.1a).
    ArtifactAbilitiesCantBeActivated,
}

/// A rule a static ability puts on a creature (CR 508.1c-d, 509.1b,
/// 615.1, 502.3).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Restriction {
    CantAttack,
    CantBlock,
    AttacksEachCombat,
    NoCombatDamage,
    /// "If equipped creature would deal combat damage, it deals double that
    /// damage instead" (CR 614.1a): each amount it was assigned, doubled as
    /// it is dealt (510.2), after any prevention of it (616.1).
    DoublesCombatDamage,
    /// "If another creature would deal combat damage to equipped creature,
    /// it deals double that damage to equipped creature instead": with
    /// [`Restriction::DoublesCombatDamage`] on the creature dealing it,
    /// each doubles it once (CR 614.1a, 616.1).
    TakesDoubleCombatDamage,
    DoesntUntap,
}

/// An Aura's line that restricts the creature it enchants, or the
/// creatures of the player it enchants, the full stop gone; with any
/// change to power and toughness it also makes.
fn restriction_static(body: &str) -> Option<Vec<Static>> {
    use Restriction::*;
    let restricts = |what: Vec<Restriction>| Static::Restricts { group: false, what, unless_subtype: None };
    let out = match body {
        "Enchanted creature can't attack or block" => vec![restricts(vec![CantAttack, CantBlock])],
        "Enchanted creature doesn't untap during its controller's untap step" => vec![restricts(vec![DoesntUntap])],
        "Prevent all combat damage that would be dealt to and dealt by enchanted creature" => vec![restricts(vec![NoCombatDamage])],
        "Creatures enchanted player controls attack each combat if able" =>
            vec![Static::Restricts { group: true, what: vec![AttacksEachCombat], unless_subtype: None }],
        _ => {
            let rest = body.strip_prefix("Enchanted creature ")?;
            if let Some(change) = rest.strip_suffix(" and attacks each combat if able") {
                vec![attached_static(change, None)?, restricts(vec![AttacksEachCombat])]
            } else {
                // "gets +2/+2 as long as it's a Human. Otherwise, it can't
                // attack or block."
                let (change, rest) = rest.split_once(" as long as it's a ")?;
                let (subtype, otherwise) = rest.split_once(". Otherwise, it ")?;
                if otherwise != "can't attack or block" {
                    return None;
                }
                vec![attached_static(change, Some(subtype))?,
                    Static::Restricts { group: false, what: vec![CantAttack, CantBlock], unless_subtype: Some(subtype.to_string()) }]
            }
        }
    };
    Some(out)
}

/// What an attached static's X counts, in its controller's graveyard.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Per {
    CreatureCards,
    InstantAndSorceryCards,
}

/// "gets +2/+2 and has flying", "has first strike and gets +X/+0, where X
/// is the number of instant and sorcery cards in your graveyard": what an
/// Aura or Equipment does to the creature it is attached to.
fn attached_static(text: &str, if_subtype: Option<&str>) -> Option<Static> {
    let (text, per) = if let Some(r) = text.strip_suffix(", where X is the number of creature cards in your graveyard") {
        (r.replace("+X", "+1"), Some(Per::CreatureCards))
    } else if let Some(r) = text.strip_suffix(", where X is the number of instant and sorcery cards in your graveyard") {
        (r.replace("+X", "+1"), Some(Per::InstantAndSorceryCards))
    } else {
        (text.to_string(), None)
    };
    // "has first strike and gets +X/+0": the same change, keywords first.
    let text = match text.strip_prefix("has ").and_then(|r| r.split_once(" and gets ")) {
        Some((k, c)) => format!("gets {c} and has {k}"),
        None => text,
    };
    let ((power, toughness), has) = static_change(&text)?;
    Some(Static::Enchanted { power, toughness, has, per, if_subtype: if_subtype.map(str::to_string) })
}

/// An enters-the-battlefield trigger.
#[derive(Debug, Clone, PartialEq, Default)]
struct Trigger {
    spec: Spec,
    /// "you may ...": its controller chooses at resolution (CR 603.5).
    optional: bool,
    /// "Morbid — When this creature enters, if a creature died this turn,
    /// ...": an intervening "if" (CR 603.4).
    if_morbid: bool,
    /// "you may pay {1}. If you do, ...": what taking the "may" costs, paid
    /// from its controller's pool (CR 118.3).
    pay: Option<ManaCost>,
    /// "When this creature leaves the battlefield, ..." where the text
    /// says so and not "dies": exiled or returned to a hand sets it off
    /// too (CR 603.6c).
    on_leaving: bool,
    /// What it does as it resolves, where no spell's effect says it: a
    /// trigger combat damage set off ([`combat_damage`]).
    native: Option<Native>,
}

/// What a trigger set off by combat damage does as it resolves
/// ([`native_outcomes`]). These go on the stack with whatever else the
/// damage step set off, and are ordered and resolved with it
/// ([`settle_triggers`]).
#[derive(Debug, Clone)]
enum Native {
    /// "Whenever this creature deals combat damage to a player, ...": the
    /// attacker, as it was when it dealt the damage (CR 608.2h), and how
    /// much it dealt.
    DamagedPlayer { attacker: ObjectId, as_it_was: Box<Model>, dealt: u32 },
    /// "... put a +1/+1 counter on it": on the creature that dealt the
    /// damage, a watcher's of its controller's creatures of a type or a
    /// Curse's on the player dealt it.
    CounterOn(Src),
    /// An Aura's "you may draw a card": that player draws.
    Draw(PlayerId),
    /// "Flip a coin. If you win the flip, destroy that creature."
    FlipToDestroy(ObjectId),
    /// "Whenever this creature blocks or becomes blocked by a creature,
    /// this creature deals N damage to that creature": the source, as it
    /// was when the block was declared should it be gone by now (CR
    /// 608.2h), the other creature, and N.
    BlockDamage { source: ObjectId, as_it_was: Box<Model>, other: ObjectId, n: u32 },
    /// A stake's "destroy that creature. It can't be regenerated."
    Staked(ObjectId),
}

impl PartialEq for Native {
    fn eq(&self, other: &Self) -> bool {
        format!("{self:?}") == format!("{other:?}")
    }
}

/// "Whenever <creatures> die, ...": a leaves-the-battlefield trigger of a
/// permanent on other creatures' deaths, which looks back at the creature
/// as it last existed on the battlefield (CR 603.6c, 603.10a).
#[derive(Debug, Clone, PartialEq)]
struct Watch {
    /// Which deaths: "another creature", "a creature" and "this creature
    /// or another creature" (the source too), "another creature you
    /// control", "another Human creature".
    dying: Filter,
    trigger: Trigger,
}

/// "Whenever <which> dies, [you may] <effect>" (CR 603.2, 603.6c, 700.4):
/// the deaths, and what each does. An effect ending in a quoted ability
/// ends `."`, read as the quote closed and then the sentence.
fn read_watch(line: &str) -> Option<Watch> {
    let (who, rest) = line.strip_prefix("Whenever ")?.split_once(" dies, ")?;
    let who = match who {
        "this creature or another creature" => "creature",
        w => w.strip_prefix("a ").unwrap_or(w),
    };
    let (optional, rest) = match rest.strip_prefix("you may ") {
        Some(r) => (true, r),
        None => (false, rest),
    };
    let rest = match rest.strip_suffix(".\"") {
        Some(r) => format!("{r}\"."),
        None => rest.to_string(),
    };
    let mut trigger = Trigger { optional, ..Trigger::default() };
    for sentence in capitalized(&rest).split_inclusive(". ") {
        // "You may draw a card. If you do, discard a card": declining
        // the "may" declines the rest with it.
        let sentence = match sentence.strip_prefix("If you do, ").filter(|_| optional) {
            Some(then) => capitalized(then),
            None => sentence.to_string(),
        };
        trigger.spec.sentence(&sentence)?;
    }
    Some(Watch { dying: filter(who)?, trigger })
}

/// "At the beginning of <whose> upkeep, <effect>" (CR 503.1a, 603.2).
#[derive(Debug, Clone, PartialEq)]
struct Upkeep {
    /// The enchanted player's upkeep, not its controller's.
    enchanted_player: bool,
    trigger: Trigger,
}

/// An upkeep trigger's effect, read as a sentence of its own.
fn read_upkeep(line: &str) -> Option<Upkeep> {
    let (enchanted_player, rest) = match line.strip_prefix("At the beginning of your upkeep, ") {
        Some(r) => (false, r),
        None => (true, line.strip_prefix("At the beginning of enchanted player's upkeep, ")?),
    };
    let (optional, rest) = match rest.strip_prefix("you may ") {
        Some(r) => (true, r),
        None => (false, rest),
    };
    // "you may pay {2}{B}{B}. If you do, transform this creature."
    let (pay, rest) = match rest.strip_prefix("pay ").and_then(|r| r.split_once(". If you do, ")).filter(|_| optional) {
        Some((cost, then)) => (Some(mana_cost(cost)?), then),
        None => (None, rest),
    };
    let mut trigger = Trigger { optional, pay, ..Trigger::default() };
    trigger.spec.sentence(&capitalized(rest))?;
    Some(Upkeep { enchanted_player, trigger })
}

/// "At the beginning of <your|each> end step, [if <condition>,] <effect>"
/// (CR 603.2b): an intervening "if" (603.4) that a creature died
/// this turn, which "Morbid — " heads, or that this creature didn't
/// attack.
#[derive(Debug, Clone, PartialEq)]
struct EndStep {
    /// Each player's end step, not only its controller's.
    each: bool,
    /// "if this creature didn't attack this turn".
    unless_attacked: bool,
    trigger: Trigger,
}

fn read_end_step(line: &str) -> Option<EndStep> {
    let (morbid, line) = match line.strip_prefix("Morbid — ") {
        Some(r) => (true, r),
        None => (false, line),
    };
    let (each, rest) = match line.strip_prefix("At the beginning of your end step, ") {
        Some(r) => (false, r),
        None => (true, line.strip_prefix("At the beginning of each end step, ")?),
    };
    let (if_morbid, rest) = match rest.strip_prefix("if a creature died this turn, ") {
        Some(r) => (true, r),
        None => (false, rest),
    };
    if if_morbid != morbid {
        return None;
    }
    let (unless_attacked, rest) = match rest.strip_prefix("if this creature didn't attack this turn, ") {
        Some(r) => (true, r),
        None => (false, rest),
    };
    // "tap this creature, then transform it": two instructions, in order.
    let rest = capitalized(rest).replace(", then transform it.", ". Transform this creature.");
    let mut trigger = Trigger { if_morbid, ..Trigger::default() };
    for sentence in rest.split_inclusive(". ") {
        trigger.spec.sentence(sentence)?;
    }
    Some(EndStep { each, unless_attacked, trigger })
}

/// "Whenever you cast <a spell>, <effect>" (CR 603.2, 601.2i): a spell its
/// controller casts, of the card types it names, or from their graveyard.
#[derive(Debug, Clone, PartialEq)]
struct CastWatch {
    /// The card types it names ("an instant or sorcery spell"), lower case;
    /// empty for any spell.
    kinds: Vec<String>,
    from_graveyard: bool,
    trigger: Trigger,
}

fn read_cast_watch(line: &str) -> Option<CastWatch> {
    let (what, rest) = line.strip_prefix("Whenever you cast ")?.split_once(", ")?;
    let (what, from_graveyard) = match what.strip_suffix(" from your graveyard") {
        Some(w) => (w, true),
        None => (what, false),
    };
    let what = what.strip_prefix("an ").or_else(|| what.strip_prefix("a "))?.strip_suffix("spell")?.trim_end();
    let kinds: Vec<String> = if what.is_empty() { Vec::new() } else { what.split(" or ").map(str::to_string).collect() };
    if !kinds.iter().all(|k| CARD_TYPES.contains(&k.as_str())) {
        return None;
    }
    let mut trigger = Trigger::default();
    for sentence in capitalized(rest).split_inclusive(". ") {
        trigger.spec.sentence(sentence)?;
    }
    Some(CastWatch { kinds, from_graveyard, trigger })
}

/// "Whenever another <creature> enters, <effect>" (CR 603.2, 603.6a): a
/// creature entering, as it is on the battlefield, that its filter names.
#[derive(Debug, Clone, PartialEq)]
struct EnterWatch {
    entering: Filter,
    trigger: Trigger,
}

fn read_enter_watch(line: &str) -> Option<EnterWatch> {
    let (who, rest) = line.strip_prefix("Whenever ")?.split_once(" enters, ")?;
    let entering = filter(who)?;
    let (optional, rest) = match rest.strip_prefix("you may ") {
        Some(r) => (true, r),
        None => (false, rest),
    };
    // "you may pay {1}. If you do, draw a card."
    let (pay, rest) = match rest.strip_prefix("pay ").and_then(|r| r.split_once(". If you do, ")).filter(|_| optional) {
        Some((cost, then)) => (Some(mana_cost(cost)?), then),
        None => (None, rest),
    };
    let mut trigger = Trigger { optional, pay, ..Trigger::default() };
    for sentence in capitalized(rest).split_inclusive(". ") {
        trigger.spec.sentence(sentence)?;
    }
    Some(EnterWatch { entering, trigger })
}

/// `text` with its first letter a capital, as a sentence of its own.
fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

impl Spec {
    /// Whether the board after a death can read differently.
    fn reads_morbid(&self) -> bool {
        self.morbid.is_some()
            || self.enters_with_counters_if_morbid.is_some()
            || self.etb.as_ref().is_some_and(|t| t.if_morbid)
    }
}

fn number(word: &str) -> Option<u32> {
    let n = match word {
        "a" | "an" | "one" => 1,
        "two" => 2,
        "three" => 3,
        "four" => 4,
        "five" => 5,
        "six" => 6,
        "seven" => 7,
        "eight" => 8,
        "nine" => 9,
        "ten" => 10,
        "eleven" => 11,
        "twelve" => 12,
        "thirteen" => 13,
        _ => return word.parse().ok(),
    };
    Some(n)
}

/// "+3/+3", "-4/-0".
fn pt_change(word: &str) -> Option<(i32, i32)> {
    let (p, t) = word.split_once('/')?;
    Some((p.parse().ok()?, t.parse().ok()?))
}

const CARD_TYPES: [&str; 7] = ["creature", "artifact", "enchantment", "land", "planeswalker", "instant", "sorcery"];

/// A description of permanents: "nonblack creature", "artifact or
/// enchantment", "non-Vampire, non-Werewolf, non-Zombie creature",
/// "creature with power 4 or greater", "creature you control".
fn filter(text: &str) -> Option<Filter> {
    let mut clauses = Vec::new();
    // "power 4 or greater" is one phrase, not two alternatives; "Vampire,
    // Werewolf, or Zombie" is three, where "non-Vampire, non-Werewolf
    // creature" is one with two qualifiers.
    let mut text = text.replace(" or greater", " or_greater").replace(" or less", " or_less");
    if text.contains(", or ") {
        text = text.replace(", or ", " or ").replace(", ", " or ");
    }
    for alt in text.split(" or ") {
        let mut clause = Clause::default();
        let mut rest = alt.trim();
        // "creature you control with power 2 or less": the power last.
        if let Some((r, n)) = rest.split_once(" with power ").filter(|(_, n)| n.ends_with(" or_less")) {
            clause.max_power = Some(n.strip_suffix(" or_less")?.parse().ok()?);
            rest = r;
        }
        // "defending player controls": in a game of two, the opponent of
        // the attacker's controller (CR 506.2).
        for (suffix, yours) in [(" you control", Some(true)), (" you don't control", Some(false)), (" your opponents control", Some(false)), (" defending player controls", Some(false))] {
            if let Some(r) = rest.strip_suffix(suffix) {
                rest = r;
                clause.yours = yours;
            }
        }
        if let Some((r, n)) = rest.split_once(" with power ") {
            clause.min_power = Some(n.strip_suffix(" or_greater")?.parse().ok()?);
            rest = r;
        }
        if let Some((r, k)) = rest.split_once(" without ") {
            clause.without.push(keyword_named(k)?);
            rest = r;
        }
        if let Some((r, k)) = rest.split_once(" with ") {
            clause.with.push(keyword_named(k)?);
            rest = r;
        }
        let words: Vec<&str> = rest.split_whitespace().map(|w| w.trim_end_matches(',')).collect();
        let (head, quals) = words.split_last()?;
        for q in quals {
            if *q == "another" || q.eq_ignore_ascii_case("other") {
                clause.other = true;
            } else if q.eq_ignore_ascii_case("attacking") {
                clause.attacking = true;
            } else if *q == "nontoken" {
                clause.nontoken = true;
            } else if let Some(sub) = q.strip_prefix("non-") {
                clause.not_types.push(sub.to_string());
            } else if let Some(neg) = q.strip_prefix("non") {
                if let Some(c) = color_named(neg) {
                    clause.not_colors.push(c);
                } else if CARD_TYPES.contains(&neg) || neg == "legendary" {
                    clause.not_types.push(neg.to_string());
                } else {
                    return None;
                }
            } else if q.chars().next().is_some_and(char::is_uppercase) {
                clause.subtypes.push((*q).to_string());
            } else {
                return None;
            }
        }
        // A card type may open the sentence ("Creatures you control"), and
        // is plural for a group; a subtype keeps its capital.
        let lower = head.to_lowercase();
        let one = lower.strip_suffix('s').unwrap_or(&lower);
        let head = if CARD_TYPES.contains(&one) || one == "permanent" { one } else { head };
        clause.head = match head {
            // What kind of object it is, the slot says; the words are
            // about its characteristics.
            "permanent" | "spell" => None,
            h if CARD_TYPES.contains(&h) => Some(h.to_string()),
            // A subtype is capitalised in Oracle text, and plural for a
            // group ("Werewolves you control").
            h if h.chars().next().is_some_and(char::is_uppercase) => Some(singular(h)),
            _ => return None,
        };
        clauses.push(clause);
    }
    Some(Filter(clauses))
}

/// "gets +3/+3 until end of turn", "gets +2/+2 and gains lifelink until end
/// of turn": the change, and the keywords gained.
fn pump(text: &str) -> Option<((i32, i32), Vec<Keyword>)> {
    let body = text.strip_suffix(" until end of turn")?;
    let (change, gains) = match body.split_once(" and ") {
        Some((c, g)) => (c, Some(g)),
        None => (body, None),
    };
    let change = pt_change(change.split_whitespace().nth(1)?)?;
    let mut keywords = Vec::new();
    if let Some(g) = gains {
        let g = g.strip_prefix("gains ").or_else(|| g.strip_prefix("gain "))?;
        for k in g.split(" and ") {
            keywords.push(keyword_named(k)?);
        }
    }
    Some((change, keywords))
}

impl Spec {
    fn slot(&mut self, slot: Slot) -> usize {
        self.slots.push(slot);
        self.slots.len() - 1
    }

    /// Read one sentence, `name` already replaced by `~`. None if no
    /// template matches.
    fn sentence(&mut self, s: &str) -> Option<()> {
        // "another target creature" is a target that is another creature.
        let s = s.replace("another target ", "target another ");
        let s = s.trim().strip_suffix('.')?;
        if s == "Target player reveals their hand" {
            let slot = self.slot(Slot::Player);
            self.effects.push(Effect::RevealHand { slot });
            return Some(());
        }
        if s == "You choose a nonland card from it" {
            let Some(Effect::RevealHand { slot }) = self.effects.pop() else { return None };
            self.effects.push(Effect::ChooseNonlandFromHand { slot });
            return Some(());
        }
        if s == "Exile that card" {
            let Some(Effect::ChooseNonlandFromHand { slot }) = self.effects.pop() else { return None };
            self.effects.push(Effect::ExileChosenNonlandFromHand { slot });
            return Some(());
        }
        if let Some(f) = s.strip_prefix("Transform all ") {
            self.effects.push(Effect::TransformAll { filter: filter(f)? });
            return Some(());
        }
        if let Some(f) = s.strip_prefix("Prevent all combat damage that would be dealt this turn by creatures other than ") {
            self.effects.push(Effect::PreventCombatDamageExcept { except: filter(&f.replace(" and ", " or "))? });
            return Some(());
        }
        if s == "Choose a permanent type" {
            self.effects.push(Effect::ChooseAPermanentType);
            return Some(());
        }
        if s == "Return all cards of the chosen type from your graveyard to your hand" {
            let Some(Effect::ChooseAPermanentType) = self.effects.pop() else { return None };
            self.effects.push(Effect::ReturnAllOfChosenType);
            return Some(());
        }
        if s == "Choose any target" {
            self.slot(Slot::Any);
            return Some(());
        }
        if s == "~ deals damage to that permanent or player equal to the greatest mana value among the milled cards" {
            let milled = self.effects.iter().rev().find_map(|e| match e { Effect::MillYou { n } => Some(*n), _ => None })?;
            let slot = self.slots.iter().rposition(|s| *s == Slot::Any)?;
            self.effects.push(Effect::DamageGreatestMilled { slot, milled });
            return Some(());
        }
        if s == "This creature gets +X/+X until end of turn, where X is the milled card's mana value" {
            let Some(Effect::Mill { slot: milled, n: 1 }) = self.effects.last() else { return None };
            let milled = *milled;
            let slot = self.slot(Slot::This);
            self.effects.push(Effect::PumpByMilledManaValue { slot, milled });
            return Some(());
        }
        if let Some(then) = s.strip_prefix("If a creature card is discarded this way, ").filter(|_| matches!(self.effects.last(), Some(Effect::Discard { .. }))) {
            // "untap this creature, then transform it": two instructions.
            let then = format!("{}.", capitalized(then).replace(", then transform it", ". Transform this creature"));
            let mut inner = Spec { slots: self.slots.clone(), ..Spec::default() };
            for sentence in then.split_inclusive(". ") {
                inner.sentence(sentence)?;
            }
            // What it adds is the source, which is no target.
            self.slots.clone_from(&inner.slots);
            self.effects.push(Effect::IfDiscardedCreature(Box::new(inner)));
            return Some(());
        }
        if let Some(to) = s.strip_prefix("~ deals damage equal to the exiled card's power to ") {
            let f = filter(to.strip_prefix("target ")?)?;
            let slot = self.slot(Slot::Permanent(f));
            self.effects.push(Effect::DamageEqualToExiledPower { slot });
            return Some(());
        }
        // The ability's source ("This creature gets +2/+0 until end of
        // turn", "Return this creature to its owner's hand").
        if s == "Tap this creature" || s == "Untap this creature" {
            let slot = self.slot(Slot::This);
            self.effects.push(Effect::Tap { slot, tapped: s.starts_with("Tap") });
            return Some(());
        }
        // "Untap this creature and put a +1/+1 counter on it": two
        // instructions to the one permanent, in order (CR 608.2c).
        if s == "Untap this creature and put a +1/+1 counter on it" {
            let slot = self.slot(Slot::This);
            self.effects.push(Effect::Tap { slot, tapped: false });
            self.effects.push(Effect::PlusCounters { slot, n: 1 });
            return Some(());
        }
        if let Some(n) = s.strip_prefix("You lose ").and_then(|r| r.strip_suffix(" life")) {
            self.effects.push(Effect::YouLoseLife { n: number(n)?.try_into().ok()? });
            return Some(());
        }
        if s == "Tap enchanted creature" {
            let slot = self.slot(Slot::EnchantedCreature);
            self.effects.push(Effect::Tap { slot, tapped: true });
            return Some(());
        }
        if let Some(rest) = s.strip_prefix("This Aura deals ") {
            let (n, to) = rest.split_once(" damage to ")?;
            if to != "that player or a planeswalker that player controls" {
                return None;
            }
            let slot = self.slot(Slot::EnchantedPlayer { or_planeswalker: true });
            self.effects.push(Effect::Damage { amount: number(n)?, slot });
            return Some(());
        }
        // The controller of the spell an "unless its controller pays"
        // counters, before a Curse's "that player".
        if s == "That player discards a card" {
            let Some(&Effect::CounterUnlessPays { slot, .. }) = self.effects.last() else { return None };
            self.effects.push(Effect::ThatPlayerDiscards { slot });
            return Some(());
        }
        if let Some(rest) = s.strip_prefix("That player ") {
            let slot = self.slot(Slot::EnchantedPlayer { or_planeswalker: false });
            if let Some(n) = rest.strip_prefix("mills ") {
                let n = number(n.strip_suffix(" cards").or_else(|| n.strip_suffix(" card"))?)? as usize;
                self.effects.push(Effect::Mill { slot, n });
                return Some(());
            }
            let n = rest.strip_prefix("exiles ")?.strip_suffix(" cards from their graveyard")?;
            self.effects.push(Effect::ExileFromGraveyard { slot, n: number(n)? as usize });
            return Some(());
        }
        for this in ["This creature ", "This land ", "This artifact ", "This enchantment "] {
            if let Some(rest) = s.strip_prefix(this).filter(|r| !r.starts_with("fights ")) {
                if let Some(rest) = rest.strip_prefix("deals ") {
                    return self.sentence(&format!("~ deals {rest}."));
                }
                let ((power, toughness), gains) = match rest.strip_prefix("gains ") {
                    Some(k) => ((0, 0), k.strip_suffix(" until end of turn")?.split(" and ").map(keyword_named).collect::<Option<Vec<_>>>()?),
                    None => pump(rest)?,
                };
                let slot = self.slot(Slot::This);
                self.effects.push(Effect::Pump { slot, power, toughness, gains });
                return Some(());
            }
        }
        if s == "Search your library for a basic land card, reveal it, put it into your hand, then shuffle" {
            self.effects.push(Effect::SearchForBasicLand { of: None, to_battlefield: false, morbid_battlefield: false });
            return Some(());
        }
        if s == "Its controller may search their library for a basic land card, put it onto the battlefield, then shuffle" {
            let of = self.slots.len().checked_sub(1)?;
            self.effects.push(Effect::SearchForBasicLand { of: Some(of), to_battlefield: true, morbid_battlefield: false });
            return Some(());
        }
        if s == "Search your library for a Curse card, put it onto the battlefield attached to target player, then shuffle" {
            let player = self.slot(Slot::Player);
            self.effects.push(Effect::SearchForCurseAttachedTo { player });
            return Some(());
        }
        if s == "If you do, search your library for a creature card, reveal it, put it into your hand, then shuffle"
            && self.effects.last() == Some(&Effect::SacrificeACreature)
        {
            self.effects.push(Effect::IfSacrificedSearchForCreatureCard);
            return Some(());
        }
        if let Some((first, then)) = s.split_once(", then ") {
            self.sentence(&format!("{first}."))?;
            let mut chars = then.chars();
            let then: String = chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default();
            return self.sentence(&format!("{then}."));
        }
        if let Some(n) = s.strip_prefix("Discard ").and_then(|r| r.strip_suffix(" at random")) {
            let n = number(n.strip_suffix(" cards").or_else(|| n.strip_suffix(" card"))?)? as usize;
            self.effects.push(Effect::DiscardAtRandom { n });
            return Some(());
        }
        if let Some(n) = s.strip_prefix("Discard ") {
            let n = number(n.strip_suffix(" cards").or_else(|| n.strip_suffix(" card"))?)? as usize;
            self.effects.push(Effect::Discard { n });
            return Some(());
        }
        if s == "Exile it" {
            self.effects.push(Effect::ExileItFromGraveyard);
            return Some(());
        }
        if let Some(rest) = s.strip_prefix("Return ").filter(|r| r.contains(" at random from your graveyard to ")) {
            let (what, to) = rest.split_once(" at random from your graveyard to ")?;
            let to_battlefield = match to {
                "your hand" => false,
                "the battlefield" => true,
                _ => return None,
            };
            let (n, kind) = what.split_once(' ')?;
            let n = number(n)? as usize;
            let kind = kind.strip_suffix(" cards").or_else(|| kind.strip_suffix(" card")).or_else(|| (kind == "cards" || kind == "card").then_some(""))?;
            let filter = if kind.is_empty() { None } else { Some(filter(kind)?) };
            self.effects.push(Effect::ReturnAtRandom { n, filter, to_battlefield });
            return Some(());
        }
        if let Some(rest) = s.strip_prefix("If that creature is a ") {
            let (subtype, n) = rest.split_once(", put ")?;
            let n_if = number(n.strip_suffix(" +1/+1 counters on it instead")?)?;
            let Some(Effect::PlusCounters { slot, n }) = self.effects.pop() else { return None };
            self.effects.push(Effect::PlusCountersIfSubtype { slot, n, subtype: subtype.to_string(), n_if });
            return Some(());
        }
        if let Some(f) = s.strip_prefix("Put a +1/+1 counter on target ") {
            let slot = self.slot(Slot::Permanent(filter(f)?));
            self.effects.push(Effect::PlusCounters { slot, n: 1 });
            return Some(());
        }
        if let Some(mana) = s.strip_prefix("Add ") {
            let mut out: Vec<(ManaType, u32)> = Vec::new();
            for sym in mana.split('}').filter(|x| !x.is_empty()) {
                let t = mana_named(&format!("{sym}}}"))?;
                match out.iter_mut().find(|(k, _)| *k == t) {
                    Some((_, n)) => *n += 1,
                    None => out.push((t, 1)),
                }
            }
            self.effects.push(Effect::AddMana(out));
            return Some(());
        }
        if let Some(f) = s.strip_prefix("Exile target ").and_then(|r| r.strip_suffix(" and all other creatures with the same name as that creature")) {
            let slot = self.slot(Slot::Permanent(filter(f)?));
            self.effects.push(Effect::ExileWithSameName { slot });
            return Some(());
        }
        if let Some(n) = s.strip_prefix("If it's a creature card, you gain ").and_then(|r| r.strip_suffix(" life")) {
            if !matches!(self.effects.last(), Some(Effect::PlayerExilesFromGraveyard { .. })) {
                return None;
            }
            self.effects.push(Effect::GainLifeIfExiledCreature { n: number(n)?.try_into().ok()? });
            return Some(());
        }
        if let Some(rest) = s.strip_prefix("If it's a creature card, you create ") {
            if !matches!(self.effects.last(), Some(Effect::BottomCardToGraveyard { .. })) {
                return None;
            }
            let mut token = Spec::default();
            token.tokens(rest)?;
            self.effects.push(Effect::TokenIfCreatureCard(Box::new(token.effects.pop()?)));
            return Some(());
        }
        if s == "Exchange your life total with this creature's toughness" {
            let slot = self.slot(Slot::This);
            self.effects.push(Effect::ExchangeLifeWithToughness { slot });
            return Some(());
        }
        if s == "Each player chooses a creature they control" {
            self.effects.push(Effect::EachPlayerChoosesACreature);
            return Some(());
        }
        if s == "Destroy the rest" && matches!(self.effects.last(), Some(Effect::EachPlayerChoosesACreature)) {
            self.effects.push(Effect::DestroyTheRest);
            return Some(());
        }
        if s == "You gain life equal to that creature's toughness" && matches!(self.effects.last(), Some(Effect::SacrificeOfTheirChoice { .. })) {
            self.effects.push(Effect::GainLifeEqualToSacrificedToughness);
            return Some(());
        }
        if s == "Regenerate this creature" {
            let slot = self.slot(Slot::This);
            self.effects.push(Effect::Regenerate { slot });
            return Some(());
        }
        if s == "Transform this creature" {
            let slot = self.slot(Slot::This);
            self.effects.push(Effect::TransformThis { slot });
            return Some(());
        }
        if let Some(f) = s.strip_prefix("Regenerate all ") {
            self.effects.push(Effect::RegenerateAll { filter: filter(f)? });
            return Some(());
        }
        if s == "You gain life equal to the sacrificed creature's toughness" {
            self.effects.push(Effect::GainLifeEqualToSacrificedToughness);
            return Some(());
        }
        if let Some(rest) = s.strip_prefix("Gain control of target ") {
            let (f, until_end_of_turn) = match rest.strip_suffix(" until end of turn") {
                Some(f) => (f, true),
                None => (rest.strip_suffix(" for as long as you control ~")?, false),
            };
            let slot = self.slot(Slot::Permanent(filter(f)?));
            self.effects.push(Effect::GainControl { slot, until_end_of_turn });
            return Some(());
        }
        if s == "Untap it" {
            let slot = self.slots.len().checked_sub(1)?;
            self.effects.push(Effect::Tap { slot, tapped: false });
            return Some(());
        }
        if let Some(gains) = s.strip_prefix("It gains ").and_then(|r| r.strip_suffix(" until end of turn")) {
            let slot = self.slots.len().checked_sub(1)?;
            let gains = gains.split(" and ").map(keyword_named).collect::<Option<Vec<_>>>()?;
            self.effects.push(Effect::Pump { slot, power: 0, toughness: 0, gains });
            return Some(());
        }
        if let Some(t) = s.strip_prefix("That creature becomes a ").and_then(|r| r.strip_suffix(" in addition to its other types")) {
            let slot = self.slots.len().checked_sub(1)?;
            self.effects.push(Effect::BecomesSubtype { slot, subtype: t.to_string() });
            return Some(());
        }
        if s == "Put a +1/+1 counter on this creature" || s == "Put a +1/+1 counter on ~" {
            let slot = self.slot(Slot::This);
            self.effects.push(Effect::PlusCounters { slot, n: 1 });
            return Some(());
        }
        if let Some(kind) = s.strip_prefix("Put a ").and_then(|r| r.strip_suffix(" counter on this creature").or_else(|| r.strip_suffix(" counter on this enchantment"))
            .or_else(|| r.strip_suffix(" counter on this artifact")).or_else(|| r.strip_suffix(" counter on ~")))
            .filter(|k| k.chars().all(char::is_alphabetic))
        {
            let slot = self.slot(Slot::This);
            self.effects.push(Effect::NamedCounter { slot, kind: kind.to_string() });
            return Some(());
        }
        if let Some((n, kind)) = s.strip_prefix("Then if there are ")
            .and_then(|r| r.strip_suffix(" counters on it, remove all of them and transform it"))
            .and_then(|r| r.split_once(" or more "))
        {
            let Some(Effect::NamedCounter { slot, kind: put }) = self.effects.last() else { return None };
            if put != kind {
                return None;
            }
            let slot = *slot;
            self.effects.push(Effect::AtCountersRemoveAllAndTransform { slot, kind: kind.to_string(), n: number(n)? });
            return Some(());
        }
        // "Target player loses 1 life and you gain 1 life": two effects,
        // in that order (CR 608.2c).
        if let Some((loses, gain)) = s.split_once(" and you gain ") {
            let n: i32 = number(gain.strip_suffix(" life")?)?.try_into().ok()?;
            self.sentence(&format!("{loses}."))?;
            if !matches!(self.effects.last(), Some(Effect::LoseLife { .. })) {
                return None;
            }
            self.effects.push(Effect::GainLife { n });
            return Some(());
        }
        if s == "Return this creature to its owner's hand" {
            let slot = self.slot(Slot::This);
            self.effects.push(Effect::ToHand { slot });
            return Some(());
        }
        if let Some(n) = s.strip_prefix("Each player mills ") {
            let n = number(n.strip_suffix(" cards").or_else(|| n.strip_suffix(" card"))?)? as usize;
            self.effects.push(Effect::MillEach { n });
            return Some(());
        }
        if s == "Put a +1/+1 counter on this creature" {
            let slot = self.slot(Slot::This);
            self.effects.push(Effect::PlusCounters { slot, n: 1 });
            return Some(());
        }
        if let Some(f) = s.strip_prefix("Put a +1/+1 counter on each ").filter(|f| !f.starts_with("of up to ")) {
            self.effects.push(Effect::PlusCountersEach { filter: filter(f)? });
            return Some(());
        }
        // CR 701.14a: "Target creature you control fights target creature
        // you don't control", "This creature fights target creature".
        if let Some((a, b)) = s.split_once(" fights ") {
            let a = if a == "This creature" {
                self.slot(Slot::This)
            } else {
                self.slot(Slot::Permanent(filter(a.strip_prefix("Target ")?)?))
            };
            let b = self.slot(Slot::Permanent(filter(b.strip_prefix("target ")?)?));
            self.effects.push(Effect::Fight { a, b });
            return Some(());
        }
        // "up to N target ..." (CR 601.2c).
        if let Some(rest) = s.strip_prefix("Tap up to ") {
            let slot = self.up_to(rest)?;
            self.effects.push(Effect::Tap { slot, tapped: true });
            return Some(());
        }
        if let Some((n, kind)) = s.strip_prefix("Reveal the top ").and_then(|r| r.split_once(" cards of your library; put all "))
            .and_then(|(n, r)| Some((n, r.strip_suffix(" cards revealed this way into your hand and the rest into your graveyard")?)))
        {
            self.effects.push(Effect::RevealTopSplit { n: number(n)? as usize, to_hand: filter(kind)? });
            return Some(());
        }
        if let Some(n) = s.strip_prefix("Look at the top ").and_then(|r| r.strip_suffix(" cards of your library; put one of them into your hand and the rest into your graveyard")) {
            self.effects.push(Effect::LookTopPickOne { n: number(n)? as usize });
            return Some(());
        }
        if let Some(kinds) = s.strip_prefix("Look at the top card of your library. You may reveal that card. If an ")
            .and_then(|r| r.strip_suffix(" card is revealed this way, transform this creature"))
        {
            let slot = self.slot(Slot::This);
            self.effects.push(Effect::RevealTopTransformIf { slot, kinds: filter(kinds)? });
            return Some(());
        }
        if let Some(who) = s.strip_suffix(" can't block this turn") {
            let slot = match who.strip_prefix("Up to ") {
                Some(rest) => self.up_to(rest)?,
                None => self.slot(Slot::Permanent(filter(who.strip_prefix("Target ")?)?)),
            };
            self.effects.push(Effect::CantBlockThisTurn { slot });
            return Some(());
        }
        if let Some((loses, gains)) = s.strip_prefix("Until end of turn, this creature loses ").and_then(|r| r.split_once(" and gains ")) {
            let loses = loses.split(" and ").map(keyword_named).collect::<Option<Vec<_>>>()?;
            let gains = gains.split(" and ").map(keyword_named).collect::<Option<Vec<_>>>()?;
            let slot = self.slot(Slot::This);
            self.effects.push(Effect::LoseAndGain { slot, loses, gains });
            return Some(());
        }
        if let Some((who, subtype)) = s.split_once(" gain protection from non-")
            .and_then(|(who, r)| Some((who, r.strip_suffix(" creatures until end of turn")?)))
        {
            self.effects.push(Effect::ProtectionFromNonUntilEndOfTurn { filter: filter(who)?, subtype: subtype.to_string() });
            return Some(());
        }
        if let Some(n) = s.strip_prefix("Target player shuffles up to ").and_then(|r| r.strip_suffix(" target cards from their graveyard into their library")) {
            let player = self.slot(Slot::Player);
            self.slot(Slot::UpToFromThatPlayersGraveyard { n: number(n)? as usize });
            self.effects.push(Effect::ShuffleIntoLibrary { player });
            return Some(());
        }
        if let Some(f) = s.strip_prefix("Target ").and_then(|r| r.strip_suffix(" card in your graveyard gains flashback until end of turn. The flashback cost is equal to its mana cost")) {
            let slot = self.slot(Slot::GraveyardCard { filter: Some(filter(f)?), yours: true });
            self.effects.push(Effect::GrantFlashback { slot });
            return Some(());
        }
        if let Some(f) = s.strip_prefix("Create a token that's a copy of target ") {
            let slot = self.slot(Slot::Permanent(filter(f)?));
            self.effects.push(Effect::TokenCopy { slot });
            return Some(());
        }
        if s == "Return the exiled card to the battlefield under its owner's control" {
            self.effects.push(Effect::ReturnTheExiledCard);
            return Some(());
        }
        if s == "Destroy all Curses attached to you" {
            self.effects.push(Effect::DestroyCursesAttachedToYou);
            return Some(());
        }
        if s == "Sacrifice a creature" {
            self.effects.push(Effect::SacrificeACreature);
            return Some(());
        }
        if s == "Each player discards a card" {
            self.effects.push(Effect::EachPlayerDiscards);
            return Some(());
        }
        // A planeswalker names itself "him" or "her" (CR 201.5): "~ deals
        // 3 damage to target creature. That creature deals damage equal to
        // its power to him."
        if matches!(s, "That creature deals damage equal to its power to him" | "That creature deals damage equal to its power to her") {
            let Some(&Effect::Damage { slot, .. }) = self.effects.last() else { return None };
            self.effects.push(Effect::ItsPowerToThis { slot });
            return Some(());
        }
        if let Some((who, gains)) = s.strip_suffix(" and get +X/+X until end of turn, where X is the number of creature cards in your graveyard")
            .and_then(|r| r.split_once(" gain "))
        {
            let gains = gains.split(" and ").map(keyword_named).collect::<Option<Vec<_>>>()?;
            self.effects.push(Effect::PumpEachPerCreatureCard { filter: filter(who)?, gains });
            return Some(());
        }
        if let Some(rest) = s.strip_prefix("Put a +1/+1 counter on each of up to ") {
            let slot = self.up_to(rest)?;
            self.effects.push(Effect::PlusCounters { slot, n: 1 });
            return Some(());
        }
        if let Some((f, cost)) = s.strip_prefix("Counter target ").and_then(|r| r.split_once(" unless its controller pays ")) {
            let [ManaSymbol::Generic(n)] = mana_cost(cost)?.symbols[..] else { return None };
            let slot = self.slot(Slot::Spell(filter(f)?));
            self.effects.push(Effect::CounterUnlessPays { slot, n });
            return Some(());
        }
        if let Some(f) = s.strip_prefix("Counter target ") {
            let slot = self.slot(Slot::Spell(filter(f)?));
            self.effects.push(Effect::Counter { slot, exile: false });
            return Some(());
        }
        if s == "If that spell is countered this way, exile it instead of putting it into its owner's graveyard" {
            let Some(Effect::Counter { exile, .. }) = self.effects.last_mut() else { return None };
            *exile = true;
            return Some(());
        }
        if let Some(n) = s.strip_prefix("Mill ") {
            let n = number(n.strip_suffix(" cards").or_else(|| n.strip_suffix(" card"))?)? as usize;
            self.effects.push(Effect::MillYou { n });
            return Some(());
        }
        if let Some(f) = s.strip_prefix("Untap all ") {
            self.effects.push(Effect::UntapAll { filter: filter(f)? });
            return Some(());
        }
        if let Some(f) = s.strip_prefix("Destroy all ") {
            self.effects.push(Effect::DestroyAll { filter: filter(f)? });
            return Some(());
        }
        // Cards in graveyards (CR 404), before the permanent templates
        // below would take "target card" for a permanent.
        if s == "Exile target card from a graveyard" {
            let slot = self.slot(Slot::GraveyardCard { filter: None, yours: false });
            self.effects.push(Effect::Exile { slot });
            return Some(());
        }
        if let Some(f) = s.strip_prefix("Return two target ").and_then(|r| r.strip_suffix(" cards from your graveyard to your hand")) {
            let f = filter(&singular(f))?;
            for _ in 0..2 {
                let slot = self.slot(Slot::GraveyardCard { filter: Some(f.clone()), yours: true });
                self.effects.push(Effect::ToHand { slot });
            }
            return Some(());
        }
        if let Some(rest) = s.strip_prefix("Return target ") {
            if rest == "exiled card with flashback you own to your hand" {
                let slot = self.slot(Slot::ExiledCard { flashback: true, yours: true });
                self.effects.push(Effect::ToHand { slot });
                return Some(());
            }
            if let Some(f) = rest.strip_suffix(" card from your graveyard to your hand") {
                let slot = self.slot(Slot::GraveyardCard { filter: Some(filter(f)?), yours: true });
                self.effects.push(Effect::ToHand { slot });
                return Some(());
            }
            if let Some((f, how)) = rest.split_once(" card from your graveyard to the battlefield") {
                let minus_counter = match how {
                    "" => false,
                    " with a -1/-1 counter on it" => true,
                    _ => return None,
                };
                let slot = self.slot(Slot::GraveyardCard { filter: Some(filter(f)?), yours: true });
                self.effects.push(Effect::Reanimate { slot, minus_counter });
                return Some(());
            }
        }
        if let Some(rest) = s.strip_prefix("You gain ") {
            if let Some((n, per)) = rest.split_once(" life for each ") {
                let n: i32 = number(n)?.try_into().ok()?;
                if per == "creature card in your graveyard" {
                    self.effects.push(Effect::GainLifePerCreatureCard { n });
                    return Some(());
                }
                // "for each enchantment destroyed this way": the last
                // "Destroy all" (CR 608.2c reads "this way" as that one).
                per.strip_suffix(" destroyed this way")?;
                if !matches!(self.effects.last(), Some(Effect::DestroyAll { .. })) {
                    return None;
                }
                self.effects.push(Effect::GainLifePerDestroyed { n });
                return Some(());
            }
        }
        // CR 120.3: "~ deals N damage to ...", and "it" for a permanent's
        // own trigger ("it deals 3 damage", "you may have it deal 4").
        if let Some(to) = s.strip_prefix("~ deals X damage to ") {
            let slot = match to {
                "any target" => self.slot(Slot::Any),
                _ => self.slot(Slot::Permanent(filter(to.strip_prefix("target ")?)?)),
            };
            self.effects.push(Effect::DamageX { slot });
            return Some(());
        }
        if let Some(rest) = s.strip_prefix("~ deals ").or_else(|| s.strip_prefix("It deals ")).or_else(|| s.strip_prefix("Have it deal ")) {
            let (n, to) = rest.split_once(" damage to ")?;
            let amount = number(n)?;
            let effect = match to {
                "any target" => Effect::Damage { amount, slot: self.slot(Slot::Any) },
                "target player or planeswalker" => Effect::Damage { amount, slot: self.slot(Slot::PlayerOrPlaneswalker) },
                _ => {
                    if let Some(f) = to.strip_prefix("target ") {
                        let f = filter(f)?;
                        Effect::Damage { amount, slot: self.slot(Slot::Permanent(f)) }
                    } else {
                        Effect::DamageEach { amount, filter: filter(to.strip_prefix("each ")?)? }
                    }
                }
            };
            self.effects.push(effect);
            return Some(());
        }
        // A pump of one target or of a group (CR 611.2).
        if let Some(rest) = s.strip_prefix("Target ") {
            if let Some((who, change)) = rest.split_once(" gets ").filter(|(_, c)| c.contains(", where X is the number of ")) {
                let (change, count) = change.split_once(", where X is the number of ")?;
                let ((power, toughness), gains) = pump(&format!("gets {}", change.replace("+X", "+1")))?;
                if !gains.is_empty() {
                    return None;
                }
                let slot = self.slot(Slot::Permanent(filter(who)?));
                self.effects.push(Effect::PumpPerCount { slot, power, toughness, filter: filter(count)? });
                return Some(());
            }
            if let Some((who, change)) = rest.split_once(" gets ").filter(|(_, c)| c.starts_with("+X/") && !c.contains(", where X is ")) {
                let ((power, toughness), gains) = pump(&format!("gets {}", change.replacen("+X/", "+1/", 1).replacen("/+X", "/+1", 1)))?;
                let slot = self.slot(Slot::Permanent(filter(who)?));
                self.effects.push(Effect::PumpX { slot, power, toughness, gains });
                return Some(());
            }
            if let Some((who, change)) = rest.split_once(" gets ") {
                let ((power, toughness), gains) = pump(&format!("gets {change}"))?;
                let slot = self.slot(Slot::Permanent(filter(who)?));
                self.effects.push(Effect::Pump { slot, power, toughness, gains });
                return Some(());
            }
            if let Some(who) = rest.strip_suffix(" exiles a card from their graveyard") {
                let slot = self.player_slot(who)?;
                self.effects.push(Effect::PlayerExilesFromGraveyard { slot });
                return Some(());
            }
            if let Some(who) = rest.strip_suffix(" puts the bottom card of their library into their graveyard") {
                let slot = self.player_slot(who)?;
                self.effects.push(Effect::BottomCardToGraveyard { slot });
                return Some(());
            }
            if let Some((who, n)) = rest.split_once(" discards ") {
                let n = number(n.strip_suffix(" cards").or_else(|| n.strip_suffix(" card"))?)? as usize;
                let slot = self.player_slot(who)?;
                self.effects.push(Effect::PlayerDiscards { slot, n });
                return Some(());
            }
            // "Target player sacrifices a creature": of that player's
            // choice, as any sacrifice an effect asks a player for is
            // (CR 701.21a).
            if let Some(who) = rest.strip_suffix(" sacrifices a creature of their choice").or_else(|| rest.strip_suffix(" sacrifices a creature")) {
                let slot = self.player_slot(who)?;
                self.effects.push(Effect::SacrificeOfTheirChoice { slot });
                return Some(());
            }
            if let Some((who, rest)) = rest.split_once(" draws ") {
                // "Target player draws a card and loses 1 life".
                let (draws, loses) = match rest.split_once(" and loses ") {
                    Some((d, l)) => (d, Some(l)),
                    None => (rest, None),
                };
                let n = number(draws.strip_suffix(" cards").or_else(|| draws.strip_suffix(" card"))?)? as usize;
                let slot = self.player_slot(who)?;
                self.effects.push(Effect::PlayerDraws { slot, n });
                if let Some(l) = loses {
                    let n: i32 = number(l.strip_suffix(" life")?)?.try_into().ok()?;
                    self.effects.push(Effect::LoseLife { slot, n });
                }
                return Some(());
            }
            if let Some((who, n)) = rest.split_once(" loses ") {
                let n: i32 = number(n.strip_suffix(" life")?)?.try_into().ok()?;
                let slot = self.player_slot(who)?;
                self.effects.push(Effect::LoseLife { slot, n });
                return Some(());
            }
            if let Some((who, n)) = rest.split_once(" mills ") {
                let n = number(n.strip_suffix(" cards").or_else(|| n.strip_suffix(" card"))?)? as usize;
                let slot = self.player_slot(who)?;
                self.effects.push(Effect::Mill { slot, n });
                return Some(());
            }
            return None;
        }
        if let Some((who, change)) = s.split_once(" get ") {
            let ((power, toughness), gains) = pump(&format!("get {change}"))?;
            self.effects.push(Effect::PumpEach { filter: filter(who)?, power, toughness, gains });
            return Some(());
        }
        if let Some(rest) = s.strip_prefix("It gets ") {
            let ((power, toughness), gains) = pump(&format!("gets {rest}"))?;
            let slot = self.slots.len().checked_sub(1)?;
            self.effects.push(Effect::Pump { slot, power, toughness, gains });
            return Some(());
        }
        // Moving or changing one target permanent.
        for (verb, make) in [
            ("Destroy target ", (|slot| Effect::Destroy { slot }) as fn(usize) -> Effect),
            ("Exile target ", |slot| Effect::Exile { slot }),
            ("Tap target ", |slot| Effect::Tap { slot, tapped: true }),
            ("Untap target ", |slot| Effect::Tap { slot, tapped: false }),
        ] {
            if let Some(f) = s.strip_prefix(verb) {
                let slot = self.slot(Slot::Permanent(filter(f)?));
                self.effects.push(make(slot));
                return Some(());
            }
        }
        if let Some(f) = s.strip_prefix("Return target ").and_then(|r| r.strip_suffix(" to its owner's hand")) {
            let slot = self.slot(Slot::Permanent(filter(f)?));
            self.effects.push(Effect::ToHand { slot });
            return Some(());
        }
        if let Some(f) = s.strip_prefix("Put target ").and_then(|r| r.strip_suffix(" on top of its owner's library")) {
            let slot = self.slot(Slot::Permanent(filter(f)?));
            self.effects.push(Effect::ToLibraryTop { slot });
            return Some(());
        }
        if s == "Its controller gains life equal to its power" {
            let slot = self.slots.len().checked_sub(1)?;
            self.effects.push(Effect::ControllerGainsLifeEqualToPower { slot });
            return Some(());
        }
        if let Some(n) = s.strip_prefix("Draw ") {
            let n = number(n.strip_suffix(" cards").or_else(|| n.strip_suffix(" card"))?)? as usize;
            self.effects.push(Effect::Draw { n });
            return Some(());
        }
        if let Some(n) = s.strip_prefix("You gain ").and_then(|r| r.strip_suffix(" life")) {
            self.effects.push(Effect::GainLife { n: number(n)?.try_into().ok()? });
            return Some(());
        }
        if let Some(rest) = s.strip_prefix("Create ") {
            return self.tokens(rest);
        }
        None
    }

    /// "two target creatures": an "up to" slot of that many.
    fn up_to(&mut self, rest: &str) -> Option<usize> {
        let (n, f) = rest.split_once(" target ")?;
        let n = number(n)? as usize;
        Some(self.slot(Slot::UpTo { n, filter: filter(f)? }))
    }

    fn player_slot(&mut self, who: &str) -> Option<usize> {
        match who {
            "player" => Some(self.slot(Slot::Player)),
            "opponent" => Some(self.slot(Slot::Opponent)),
            _ => None,
        }
    }

    /// "two 1/1 white Spirit creature tokens with flying", "thirteen tapped
    /// 2/2 black Zombie creature tokens", "a 1/1 ... token".
    fn tokens(&mut self, rest: &str) -> Option<()> {
        if let Some((what, kind)) = rest.split_once(" creature token with \"This token's power and toughness are each equal to the number of ")
            .and_then(|(w, r)| Some((w.strip_prefix("a ")?, r.strip_suffix(" counters on ~\"")?)))
        {
            let mut colors = Vec::new();
            let mut subtypes = Vec::new();
            for w in what.split_whitespace() {
                match color_named(w) {
                    Some(c) => colors.push(c),
                    None if w.chars().next().is_some_and(char::is_uppercase) => subtypes.push(w.to_string()),
                    None => return None,
                }
            }
            self.effects.push(Effect::TokenSizedByCounters { colors, subtypes, kind: kind.to_string() });
            return Some(());
        }
        let (rest, per_creature_card) = match rest.strip_suffix(" for each creature card in your graveyard") {
            Some(r) => (r, true),
            None => (rest, false),
        };
        let (rest, half_of) = match rest.strip_suffix(", rounded down").and_then(|r| r.split_once(", where X is half the number of ")) {
            Some((r, what)) => (r.replacen("X ", "1 ", 1), Some(filter(what)?)),
            None => (rest.to_string(), None),
        };
        let rest = rest.as_str();
        let (rest, keywords) = match rest.split_once(" with ") {
            Some((r, k)) => (r, k.split(" and ").map(keyword_named).collect::<Option<Vec<_>>>()?),
            None => (rest, Vec::new()),
        };
        let rest = rest.strip_suffix(" creature tokens").or_else(|| rest.strip_suffix(" creature token"))?;
        let mut words = rest.split_whitespace();
        let n = number(words.next()?)? as usize;
        let mut next = words.next()?;
        let tapped = next == "tapped";
        if tapped {
            next = words.next()?;
        }
        let (power, toughness) = {
            let (p, t) = next.split_once('/')?;
            (p.parse().ok()?, t.parse().ok()?)
        };
        let mut colors = Vec::new();
        let mut subtypes = Vec::new();
        for w in words {
            if let Some(c) = color_named(w) {
                colors.push(c);
            } else if w != "and" && w.chars().next().is_some_and(char::is_uppercase) {
                subtypes.push(w.to_string());
            } else if w != "and" {
                return None;
            }
        }
        let mut keywords = keywords;
        keywords.sort_by_key(|k| k.label());
        self.effects.push(Effect::Tokens { n, power, toughness, colors, subtypes, keywords, tapped, per_creature_card, half_of });
        Some(())
    }
}

/// Read a card's whole text, or say which sentence the grammar cannot read.
fn read(card: &Printed) -> Result<Spec, String> {
    // "... of your library. Put ...": the cards looked at, and where they
    // go, are one instruction.
    let text = without_reminders(&card.oracle_text).replace(&card.name, "~").replace(" of your library. Put ", " of your library; put ");
    let mut spec = Spec::default();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        // Flashback is a second way to cast the card (CR 702.34a), which
        // the flashback test checks.
        if let Some(cost) = line.strip_prefix("Flashback {").and_then(|r| mana_cost(&format!("{{{r}"))) {
            spec.flashback = Some(cost);
            continue;
        }
        if line == "Morbid — You may put that card onto the battlefield instead of putting it into your hand if a creature died this turn." {
            let Some(Effect::SearchForBasicLand { morbid_battlefield, .. }) = spec.effects.last_mut() else {
                return Err(format!("cannot read {line:?}"));
            };
            *morbid_battlefield = true;
            continue;
        }
        if let Some(cost) = Additional::read(line) {
            spec.additional = Some(cost);
            continue;
        }
        // An alternative cost (CR 118.9); the cast checked here pays the
        // mana cost.
        if line == "If it's not your turn, you may exile a blue card from your hand rather than pay this spell's mana cost." {
            continue;
        }
        if line == "This spell costs {1} less to cast for each creature on the battlefield." {
            spec.cheaper_per_creature = true;
            continue;
        }
        if let Some(rest) = line.strip_prefix("Morbid — ~ deals ") {
            let n = rest.strip_suffix(" damage instead if a creature died this turn.")
                .and_then(number)
                .ok_or_else(|| format!("cannot read {line:?}"))?;
            let which = spec.effects.iter().rposition(|e| matches!(e, Effect::Damage { .. }))
                .ok_or("morbid with no damage to replace")?;
            spec.morbid = Some((which, n));
            continue;
        }
        if line == "Each instant and sorcery card in your graveyard gains flashback until end of turn. The flashback cost is equal to its mana cost." {
            spec.grants_flashback_to_your_graveyard = true;
            continue;
        }
        if line == "Choose one —" && spec.effects.is_empty() {
            spec.modes.push(Spec::default());
            continue;
        }
        if let Some(mode) = line.strip_prefix("• ") {
            let mut m = Spec::default();
            for sentence in mode.split_inclusive(". ") {
                m.sentence(sentence).ok_or_else(|| format!("cannot read {sentence:?}"))?;
            }
            if spec.modes.first().is_some_and(|f| f.effects.is_empty()) {
                spec.modes.clear();
            }
            if spec.modes.iter().any(|o| o.slots.len() == m.slots.len()) {
                return Err(format!("two modes of {} targets", m.slots.len()));
            }
            spec.modes.push(m);
            continue;
        }
        for sentence in line.split_inclusive(". ") {
            spec.sentence(sentence).ok_or_else(|| format!("cannot read {sentence:?}"))?;
        }
    }
    if spec.modes.len() == 1 || (!spec.modes.is_empty() && !spec.effects.is_empty()) {
        return Err("a modal spell of one mode, or of effects besides its modes".to_string());
    }
    if spec.effects.is_empty() && spec.modes.is_empty() && !spec.grants_flashback_to_your_graveyard {
        return Err("no effects".to_string());
    }
    Ok(spec)
}

/// Read a creature card: lines of keywords the engine models ("Flying,
/// vigilance"), and the few other shapes the grammar knows — entering
/// tapped or with counters, power and toughness defined by a count, and an
/// enters-the-battlefield trigger whose effect is one of the spell
/// templates above.
fn read_creature(card: &Printed) -> Result<Spec, String> {
    let mut text = without_reminders(&card.oracle_text).replace(&card.name, "~");
    // A legendary creature names itself by the name before its comma
    // ("Mikaeus enters with ..."): this creature (CR 201.5c).
    if let Some((short, _)) = card.name.split_once(", ") {
        text = text.lines()
            .map(|l| {
                let l = l.replace(short, "this creature");
                match l.strip_prefix("this creature") {
                    Some(rest) => format!("This creature{rest}"),
                    None => l,
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    let mut spec = Spec { permanent: true, ..Spec::default() };
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let unread = || format!("cannot read {line:?}");
        if line == "This creature enters tapped." {
            spec.enters_tapped = true;
            continue;
        }
        if line == "This creature enters tapped and doesn't untap during your untap step." {
            spec.enters_tapped = true;
            spec.statics.push(Static::RestrictsItself { what: vec![Restriction::DoesntUntap] });
            continue;
        }
        if let Some(subtype) = line.strip_prefix("This creature enters with a +1/+1 counter on it for each other ")
            .and_then(|r| r.strip_suffix(" card in your graveyard."))
            .and_then(|r| r.split_once(" you control and each "))
            .and_then(|(a, b)| (a == b).then(|| a.to_string()))
        {
            spec.enters_with_a_counter_for_each = Some(subtype);
            continue;
        }
        if line.starts_with("You may have this creature enter as a copy of any creature on the battlefield, except it has \"") {
            spec.may_enter_as_a_copy = true;
            continue;
        }
        if let Some(t) = line.strip_prefix("If a ").and_then(|r| r.strip_suffix(" you control would deal combat damage to a player, instead that player mills that many cards.")) {
            spec.statics.push(Static::MillsInsteadOfCombatDamage(t.to_string()));
            continue;
        }
        if line == "Whenever a creature card is put into an opponent's graveyard from their library, exile that card and create a 2/2 black Zombie creature token." {
            spec.statics.push(Static::OpponentsMilledCreaturesBecomeZombies);
            continue;
        }
        if line == "You may cast this card from your graveyard." {
            spec.castable_from_graveyard = true;
            continue;
        }
        if line == "Creatures you control enter as a copy of this creature." {
            spec.statics.push(Static::CreaturesYouControlEnterAsACopy);
            continue;
        }
        if line == "This creature enters with X +1/+1 counters on it." {
            spec.enters_with_x_counters = true;
            continue;
        }
        if line == "If this creature would be dealt damage, prevent that damage and remove a +1/+1 counter from it." {
            spec.statics.push(Static::DamageRemovesACounterInstead);
            continue;
        }
        if let Some(subtype) = line.strip_prefix("As long as this creature is in your graveyard, each ")
            .and_then(|r| r.strip_suffix(" creature you control enters with an additional +1/+1 counter on it."))
        {
            spec.from_the_graveyard_enters_with_a_counter = Some(subtype.to_string());
            continue;
        }
        if line == "If you would draw a card while your library has no cards in it, you win the game instead." {
            spec.wins_drawing_from_empty_library = true;
            continue;
        }
        if let Some(n) = line.strip_prefix("Morbid — This creature enters with ")
            .and_then(|r| r.strip_suffix(" +1/+1 counters on it if a creature died this turn."))
        {
            spec.enters_with_counters_if_morbid = Some(number(n).ok_or_else(unread)?);
            continue;
        }
        if line == "~'s power and toughness are each equal to the number of creatures you control." {
            spec.pt_is_creatures_you_control = true;
            continue;
        }
        if line == "~'s power and toughness are each equal to the number of creature cards in your graveyard." {
            spec.pt_is_creature_cards = true;
            continue;
        }
        if line == "~'s power and toughness are each equal to the number of cards in your hand." {
            spec.pt_is_cards_in_hand = true;
            continue;
        }
        if spec.combat.read(line).is_some() {
            continue;
        }
        if let Some(cost) = Additional::read(line) {
            spec.additional = Some(cost);
            continue;
        }
        if line.starts_with("At the beginning of your upkeep, ") {
            spec.upkeep = Some(Box::new(read_upkeep(line).ok_or_else(unread)?));
            continue;
        }
        if line.contains(" end step, ") {
            spec.end_step = Some(Box::new(read_end_step(line).ok_or_else(unread)?));
            continue;
        }
        if line.starts_with("Whenever you cast ") {
            spec.on_cast = Some(Box::new(read_cast_watch(line).ok_or_else(unread)?));
            continue;
        }
        if line.starts_with("Whenever another ") && line.contains(" enters, ") {
            spec.on_enter = Some(Box::new(read_enter_watch(line).ok_or_else(unread)?));
            continue;
        }
        if line.starts_with("Whenever ") && line.contains(" dies, ") {
            spec.watch = Some(Box::new(read_watch(line).ok_or_else(unread)?));
            continue;
        }
        // "When this creature leaves the battlefield, return the exiled
        // card ...": read as a dies trigger that any other way of leaving
        // sets off too (CR 603.6c). The death check plays it as the
        // creature dies; exiled or returned to a hand, it is set off
        // wherever that happens.
        let leaving = line == "When this creature leaves the battlefield, return the exiled card to the battlefield under its owner's control.";
        let line = if leaving {
            "When this creature dies, return the exiled card to the battlefield under its owner's control."
        } else {
            line
        };
        if let Some(rest) = line.strip_prefix("When this creature dies, ") {
            let (optional, rest) = match rest.strip_prefix("you may ") {
                Some(r) => (true, r),
                None => (false, rest),
            };
            let mut chars = rest.chars();
            let text: String = chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default();
            let mut trigger = Trigger { optional, on_leaving: leaving, ..Trigger::default() };
            for sentence in text.split_inclusive(". ") {
                trigger.spec.sentence(sentence).ok_or_else(unread)?;
            }
            spec.dies = Some(Box::new(trigger));
            continue;
        }
        let (if_morbid, rest) = match line.strip_prefix("Morbid — When this creature enters, if a creature died this turn, ") {
            Some(r) => (true, Some(r)),
            None => (false, line.strip_prefix("When this creature enters, ")),
        };
        if let Some(rest) = rest {
            let (optional, rest) = match rest.strip_prefix("you may ") {
                Some(r) => (true, r),
                None => (false, rest),
            };
            // The effect is a sentence of its own, as a spell's would be.
            let mut chars = rest.chars();
            let sentence: String = chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default();
            let mut trigger = Trigger { optional, if_morbid, ..Trigger::default() };
            trigger.spec.sentence(&sentence).ok_or_else(unread)?;
            if spec.etb.is_some() {
                return Err(unread());
            }
            spec.etb = Some(Box::new(trigger));
            continue;
        }
        if line == "At the beginning of each upkeep, if no spells were cast last turn, transform this creature." {
            spec.werewolf = true;
            continue;
        }
        if let Some(st) = creature_static(line) {
            spec.statics.push(st);
            continue;
        }
        let index = spec.mana.iter().map(ManaAbility::indices).sum::<usize>() + spec.activated.len();
        if let Some(ability) = ManaAbility::read(line) {
            spec.mana.push(ability);
            continue;
        }
        if line.contains(": ") {
            spec.activated.push(read_activated(line, index).ok_or_else(unread)?);
            continue;
        }
        for word in line.split(',').map(str::trim) {
            // "Defender, protection from Zombies": protection is a keyword
            // ability with a quality, not one of the engine's keywords.
            if let Some(t) = word.strip_prefix("protection from ") {
                spec.combat.protection_from.push(singular(t));
                continue;
            }
            let k = keyword_named(word).ok_or_else(unread)?;
            spec.flash |= k == Keyword::Flash;
        }
    }
    // A double-faced card is read with its back face, which must read too:
    // a werewolf's turning back as its front turned, any other's being
    // what its front transforms into.
    if let Some(back) = &card.back {
        if back_face_reads(back).is_none_or(|b| b.werewolf != spec.werewolf) {
            return Err(format!("cannot read the back face {:?}", back.oracle_text));
        }
    }
    Ok(spec)
}

/// A double-faced card's back face, when its text is keywords, combat
/// text, static abilities, activated abilities and upkeep and end-step
/// triggers, and for a werewolf's the trigger that transforms it back,
/// which sets `werewolf`: what the
/// grammar reads of it (its keywords are its printed ones). Its abilities
/// are numbered from its own first; [`back_faces`] numbers them apart from
/// the front's.
fn back_face_reads(back: &Printed) -> Option<Spec> {
    let mut spec = Spec { permanent: true, ..Spec::default() };
    for line in without_reminders(&back.oracle_text).replace(&back.name, "~").lines().map(str::trim).filter(|l| !l.is_empty()) {
        let index = spec.mana.iter().map(ManaAbility::indices).sum::<usize>() + spec.activated.len();
        if line == "At the beginning of each upkeep, if a player cast two or more spells last turn, transform this creature." {
            spec.werewolf = true;
        } else if line.starts_with("At the beginning of your upkeep, ") {
            spec.upkeep = Some(Box::new(read_upkeep(line)?));
        } else if line.contains(" end step, ") {
            spec.end_step = Some(Box::new(read_end_step(line)?));
        } else if line.split(',').map(str::trim).all(|w| keyword_named(w).is_some()) || spec.combat.read(line).is_some() {
        } else if let Some(st) = creature_static(line) {
            spec.statics.push(st);
        } else if let Some(ability) = ManaAbility::read(line) {
            spec.mana.push(ability);
        } else if line.contains(": ") {
            spec.activated.push(read_activated(line, index)?);
        } else {
            return None;
        }
    }
    Some(spec)
}

/// Read an artifact that is nothing but activated abilities the grammar
/// reads.
fn read_artifact(card: &Printed) -> Result<Spec, String> {
    let text = without_reminders(&card.oracle_text).replace(&card.name, "~");
    let mut spec = Spec { permanent: true, ..Spec::default() };
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let index = spec.mana.iter().map(ManaAbility::indices).sum::<usize>() + spec.activated.len();
        let body = line.strip_suffix('.').unwrap_or(line);
        if line.starts_with("Whenever equipped creature ") {
            spec.combat.read(line).ok_or_else(|| format!("cannot read {line:?}"))?;
        } else if let Some(rest) = line.strip_prefix("When this artifact enters, ") {
            let mut chars = rest.chars();
            let sentence: String = chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default();
            let mut trigger = Trigger::default();
            trigger.spec.sentence(&sentence).ok_or_else(|| format!("cannot read {line:?}"))?;
            spec.etb = Some(Box::new(trigger));
        } else if body == "You have hexproof" {
            spec.statics.push(Static::YouHaveHexproof);
        } else if let Some(ability) = line.strip_prefix("Equipped creature has \"").and_then(|r| r.strip_suffix('"')) {
            // The engine numbers it after the Equipment's own abilities.
            spec.grants.push(read_activated(ability, 0).ok_or_else(|| format!("cannot read {line:?}"))?);
        } else if let Some(ts) = body.strip_prefix("Equipped creature can't be blocked by ") {
            spec.statics.push(Static::AttachedNotBlockedBy(ts.split(" or ").map(singular).collect()));
        } else if line == "If equipped creature would deal combat damage, it deals double that damage instead." {
            spec.statics.push(Static::Restricts { group: false, what: vec![Restriction::DoublesCombatDamage], unless_subtype: None });
        } else if line == "If another creature would deal combat damage to equipped creature, it deals double that damage to equipped creature instead." {
            spec.statics.push(Static::Restricts { group: false, what: vec![Restriction::TakesDoubleCombatDamage], unless_subtype: None });
        } else if let Some(rest) = body.strip_prefix("Equipped creature ") {
            spec.statics.push(attached_static(rest, None).ok_or_else(|| format!("cannot read {line:?}"))?);
        } else if let Some((subtype, rest)) = body.strip_prefix("As long as equipped creature is a ").and_then(|r| r.split_once(", it ")) {
            let rest = rest.replace("gets an additional ", "gets ");
            spec.statics.push(attached_static(&rest, Some(subtype)).ok_or_else(|| format!("cannot read {line:?}"))?);
        } else if let Some((cost, sacrifice)) = line.strip_prefix("Equip ").and_then(mana_cost).map(|c| (c, None))
            .or_else(|| (line == "Equip—Sacrifice a creature.").then(|| (ManaCost::free(), Some(Sacrifice::AnyCreature))))
        {
            // CR 702.6a: "[Cost]: Attach this permanent to target creature
            // you control. Activate only as a sorcery." The engine numbers
            // it first among the Equipment's abilities.
            let slots = vec![Slot::Permanent(filter("creature you control").expect("a filter"))];
            let equip = Spec { slots, effects: vec![Effect::Attach { slot: 0 }], ..Spec::default() };
            spec.activated.insert(0, Activated {
                index: 0, mana: cost, tap: false, sacrifice_self: false, once_each_turn: false, sorcery: true,
                sacrifice, exile_creature_card: false, if_you_control: None, tap_others: 0, morbid: false, remove_counter: false, sacrifice_granter: false,
                pays_the_exiled_cards_cost: false, discard: false, mill: 0, remove_named: None, spec: equip,
            });
            for (i, a) in spec.activated.iter_mut().enumerate().skip(1) {
                a.index = i;
            }
        } else if let Some(ability) = ManaAbility::read(line) {
            spec.mana.push(ability);
        } else {
            spec.activated.push(read_activated(line, index).ok_or_else(|| format!("cannot read {line:?}"))?);
        }
    }
    let own = spec.activated.len();
    for (i, grant) in spec.grants.iter_mut().enumerate() {
        grant.index = own + i;
    }
    if spec.activated.is_empty() && spec.mana.is_empty() && spec.etb.is_none() && spec.statics.is_empty() {
        return Err("no abilities".to_string());
    }
    if spec.statics.iter().any(|st| *st != Static::YouHaveHexproof) && !card.type_line.contains("Equipment") {
        return Err("an attached static off an Equipment".to_string());
    }
    Ok(spec)
}

/// "gets +2/+2 and has flying", "has intimidate", "get +1/+1 and have
/// vigilance": a static change, with no duration.
fn static_change(text: &str) -> Option<((i32, i32), Vec<Keyword>)> {
    let (change, has) = if let Some(k) = text.strip_prefix("has ").or_else(|| text.strip_prefix("have ")) {
        ("+0/+0", Some(k))
    } else {
        let rest = text.strip_prefix("gets ").or_else(|| text.strip_prefix("get "))?;
        match rest.split_once(" and ") {
            Some((c, h)) => (c, Some(h.strip_prefix("has ").or_else(|| h.strip_prefix("have "))?)),
            None => (rest, None),
        }
    };
    let keywords = match has {
        Some(h) => h.split(" and ").map(keyword_named).collect::<Option<Vec<_>>>()?,
        None => Vec::new(),
    };
    Some((pt_change(change)?, keywords))
}

/// "Creatures you control get +1/+1", "Other Spirit creatures you control
/// get +1/+0", "Creature tokens you control have vigilance": a static that
/// changes a group, the full stop gone.
fn group_static(body: &str) -> Option<Static> {
    // "Each other creature you control that's a Werewolf or a Wolf gets
    // +1/+1": a creature of either subtype, the source left out.
    if let Some((kinds, rest)) = body.strip_prefix("Each other creature you control that's a ").and_then(|r| r.split_once(" gets ")) {
        let who: Vec<String> = kinds.split(" or a ").map(|k| format!("other {k} creature you control")).collect();
        let ((power, toughness), has) = static_change(&format!("gets {rest}"))?;
        return Some(Static::Group { filter: filter(&who.join(" or "))?, enchanted_player: false, power, toughness, has });
    }
    let (who, rest) = ["get ", "have "].iter()
        .find_map(|verb| body.split_once(&format!(" {verb}")).map(|(who, rest)| (who, format!("{verb}{rest}"))))?;
    let ((power, toughness), has) = static_change(&rest)?;
    let filter = if who == "Creature tokens you control" {
        Filter(vec![Clause { head: Some("creature".to_string()), yours: Some(true), token: true, ..Clause::default() }])
    } else {
        filter(who)?
    };
    Some(Static::Group { filter, enchanted_player: false, power, toughness, has })
}

/// A creature's static ability about itself or a group: "This creature
/// gets +1/+1 for each creature your opponents control", "As long as you
/// control a Human, this creature has hexproof and indestructible", or a
/// group's change.
fn creature_static(line: &str) -> Option<Static> {
    let body = line.strip_suffix('.')?;
    if body == "This creature doesn't untap during your untap step" {
        return Some(Static::RestrictsItself { what: vec![Restriction::DoesntUntap] });
    }
    if let Some((has, keyword)) = body.strip_prefix("This creature has ").and_then(|r| r.split_once(" as long as it has ")) {
        let has = has.split(" and ").map(keyword_named).collect::<Option<Vec<_>>>()?;
        return Some(Static::AsLongAsItHas { keyword: keyword_named(keyword)?, has });
    }
    if let Some((change, each)) = body.strip_prefix("This creature gets ").and_then(|r| r.split_once(" for each ")) {
        let (power, toughness) = pt_change(change)?;
        return Some(Static::PerEach { filter: filter(each)?, power, toughness });
    }
    if let Some((subtype, has)) = body.strip_prefix("As long as you control a ").and_then(|r| r.split_once(", this creature has ")) {
        let has = has.split(" and ").map(keyword_named).collect::<Option<Vec<_>>>()?;
        return Some(Static::IfYouControl { subtype: subtype.to_string(), has });
    }
    group_static(body)
}

/// Read an enchantment: an Aura's "Enchant creature" or "Enchant player"
/// and the static abilities the grammar knows, line by line.
fn read_enchantment(card: &Printed) -> Result<Spec, String> {
    let text = without_reminders(&card.oracle_text).replace(&card.name, "~");
    let mut spec = Spec { permanent: true, ..Spec::default() };
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let unread = || format!("cannot read {line:?}");
        let body = line.strip_suffix('.').unwrap_or(line);
        match body {
            "Enchant creature" | "Enchant player" if spec.slots.is_empty() => {
                spec.enchants = true;
                let slot = if body == "Enchant player" { Slot::Player } else { Slot::Permanent(filter("creature").expect("a filter")) };
                spec.slots.push(slot);
                continue;
            }
            _ => {}
        }
        if line.starts_with("Whenever enchanted creature ") && spec.enchants {
            spec.combat.read(line).ok_or_else(unread)?;
            continue;
        }
        if line.starts_with("Whenever a creature deals combat damage to enchanted player, ") && spec.slots == [Slot::Player] {
            spec.combat.read(line).ok_or_else(unread)?;
            continue;
        }
        if (line.starts_with("At the beginning of enchanted player's upkeep, ") && spec.slots == [Slot::Player])
            || (line.starts_with("At the beginning of your upkeep, ") && !spec.enchants)
        {
            spec.upkeep = Some(Box::new(read_upkeep(line).ok_or_else(unread)?));
            continue;
        }
        if line.starts_with("Whenever you cast ") {
            spec.on_cast = Some(Box::new(read_cast_watch(line).ok_or_else(unread)?));
            continue;
        }
        if line.starts_with("Whenever ") && line.contains(" dies, ") && !spec.enchants {
            spec.watch = Some(Box::new(read_watch(line).ok_or_else(unread)?));
            continue;
        }
        if let Some(statics) = restriction_static(body) {
            spec.statics.extend(statics);
            continue;
        }
        if body == "As this enchantment enters, choose a nonland card name" {
            continue;
        }
        if body == "Spells with the chosen name can't be cast" && text.contains("As this enchantment enters, choose a nonland card name.") {
            spec.bans_a_chosen_name = true;
            continue;
        }
        if let Some(subtype) = body.strip_prefix("You may pay {0} rather than pay the mana cost for ").and_then(|r| r.strip_suffix(" creature spells you cast")) {
            spec.zero_instead_for = Some(subtype.to_string());
            continue;
        }
        if body == "Activated abilities of artifacts can't be activated" {
            spec.statics.push(Static::ArtifactAbilitiesCantBeActivated);
            continue;
        }
        if body == "If an effect would create one or more tokens under your control, it creates twice that many of those tokens instead" {
            spec.statics.push(Static::DoublesYourTokens);
            continue;
        }
        if let Some(n) = body.strip_prefix("Creature spells you cast cost ").and_then(|r| r.strip_suffix(" less to cast")) {
            let [ManaSymbol::Generic(n)] = mana_cost(n).ok_or_else(unread)?.symbols[..] else { return Err(unread()) };
            spec.creature_spells_cost_less = Some(n);
            continue;
        }
        if line.contains(": ") && !line.contains(" has \"") {
            let index = spec.activated.len();
            spec.activated.push(read_activated(line, index).ok_or_else(unread)?);
            continue;
        }
        if let Some(rest) = line.strip_prefix("When this Aura enters, ").filter(|_| spec.enchants) {
            let mut chars = rest.chars();
            let sentence: String = chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default();
            let mut trigger = Trigger::default();
            trigger.spec.sentence(&sentence).ok_or_else(unread)?;
            spec.etb = Some(Box::new(trigger));
            continue;
        }
        if let Some(rest) = body.strip_prefix("Enchanted creature ") {
            // 'gets +1/+1 and has "{B}: Regenerate this creature."'
            let rest = match rest.split_once(" and has \"").and_then(|(c, a)| Some((c, a.strip_suffix('"')?))) {
                Some((change, ability)) => {
                    spec.grants.push(read_activated(ability, 0).ok_or_else(unread)?);
                    change
                }
                None => rest,
            };
            spec.statics.push(attached_static(rest, None).ok_or_else(unread)?);
            continue;
        }
        if let Some(rest) = body.strip_prefix("Creatures enchanted player controls ") {
            let ((power, toughness), has) = static_change(rest).ok_or_else(unread)?;
            spec.statics.push(Static::Group { filter: filter("creature").expect("a filter"), enchanted_player: true, power, toughness, has });
            continue;
        }
        spec.statics.push(group_static(body).ok_or_else(unread)?);
    }
    if spec.enchants != spec.slots.first().is_some()
        || (spec.statics.is_empty() && spec.upkeep.is_none() && spec.activated.is_empty() && spec.combat == CombatText::default() && spec.on_cast.is_none()
            && spec.watch.is_none() && spec.zero_instead_for.is_none() && spec.creature_spells_cost_less.is_none() && !spec.bans_a_chosen_name)
    {
        return Err("not an enchantment the grammar reads".to_string());
    }
    Ok(spec)
}

fn mana_named(sym: &str) -> Option<ManaType> {
    if sym == "{C}" {
        return Some(ManaType::Colorless);
    }
    Color::ALL.into_iter().find(|c| sym == format!("{{{}}}", color_letter(*c))).map(ManaType::from)
}

/// Read a land: a basic land's ability from its type (CR 305.6), "{T}:
/// Add {R} or {W}.", and "This land enters tapped unless you control a
/// Mountain or a Plains." Anything else is another family's.
fn read_land(card: &Printed) -> Result<Spec, String> {
    let (_, subtypes) = card.types();
    let mut mana: Vec<ManaAbility> = subtypes.iter()
        .filter_map(|t| match t.as_str() {
            "Plains" => Some(ManaType::White),
            "Island" => Some(ManaType::Blue),
            "Swamp" => Some(ManaType::Black),
            "Mountain" => Some(ManaType::Red),
            "Forest" => Some(ManaType::Green),
            _ => None,
        })
        .map(|t| ManaAbility { cost: 0, options: vec![vec![(t, 1)]] })
        .collect();
    let mut unless = None;
    let mut activated = Vec::new();
    // A basic land's ability is its type's, and comes first.
    let mut index: usize = mana.iter().map(ManaAbility::indices).sum();
    for line in without_reminders(&card.oracle_text).lines().map(str::trim).filter(|l| !l.is_empty()) {
        let unread = || format!("cannot read {line:?}");
        if let Some(ability) = ManaAbility::read(line) {
            index += ability.indices();
            mana.push(ability);
        } else if line.contains(": ") {
            activated.push(read_activated(line, index).ok_or_else(unread)?);
            index += 1;
        } else if let Some(rest) = line.strip_prefix("This land enters tapped unless you control ").and_then(|r| r.strip_suffix('.')) {
            let types: Vec<String> = rest.split(" or ")
                .map(|t| t.trim_start_matches("a ").trim_start_matches("an ").to_string())
                .collect();
            unless = Some(types);
        } else {
            return Err(unread());
        }
    }
    if mana.is_empty() {
        return Err("no mana ability".to_string());
    }
    Ok(Spec { permanent: true, land: Some(unless), mana, activated, ..Spec::default() })
}

// ---- the board ----

/// The board every card is cast on: P0 casts, in their precombat main
/// phase. Cards whose text is keywords or nothing but a trigger that cannot
/// fire mid-turn, so nothing on the board changes what a spell does except
/// through what it is: colour, type, subtype, power, flying, controller.
const BOARD: [(&str, PlayerId); 15] = [
    ("Grizzly Bears", P0),
    ("Chapel Geist", P0),
    ("Markov Patrician", P0),
    ("Gatstaf Shepherd", P0),
    ("Plains", P0),
    ("Sol Ring", P0),
    ("Walking Corpse", P1),
    ("Kindercatch", P1),
    ("Moon Heron", P1),
    ("Goblin Piker", P1),
    ("Rotting Fensnake", P1),
    ("Villagers of Estwald", P1),
    ("Vampire Interloper", P1),
    ("Forest", P1),
    ("Burning Vengeance", P1),
];

/// The creature on the board that starts tapped.
const TAPPED_ON_THE_BOARD: &str = "Goblin Piker";

/// What is in each graveyard to begin with, for what targets, counts or
/// exiles cards there: three creature cards of different powers and an
/// instant on the caster's side, a creature card and a land on the other.
const GRAVEYARDS: [(&str, PlayerId); 6] = [
    ("Walking Corpse", P0),
    ("Kalonian Tusker", P0),
    ("Chapel Geist", P0),
    ("Think Twice", P0),
    ("Grizzly Bears", P1),
    ("Forest", P1),
];

/// Put `name` straight into its owner's graveyard, on top of the pile: not
/// by dying, which would count for morbid.
fn card_in_graveyard(state: &mut GameState, registry: &CardRegistry, name: &str, owner: PlayerId) -> ObjectId {
    let card_id = registry.get_id_by_name(name).expect("a card in the registry");
    let data = registry.card_data(card_id).expect("card data");
    let id = state.create_object(card_id, owner, Zone::Graveyard, data.power, data.toughness);
    state.get_object_mut(id).expect("just created").name = name.into();
    state.get_player_mut(owner).graveyard_order.push(id);
    id
}

/// The board, after a creature of the opponent's (Savannah Lions) has died
/// this turn: what morbid is read against.
fn board_after_a_death(registry: &CardRegistry, cache: &BTreeMap<String, Printed>) -> (GameState, World) {
    let (mut state, mut world) = board(registry, cache);
    let lions = named_permanent(&mut state, registry, "Savannah Lions", P1);
    kill_by_damage(&mut state, registry, lions);
    assert!(state.creature_died_this_turn, "the engine records the death");
    world.yard.insert(lions, Model::printed(&cache["Savannah Lions"], P1));
    world.graveyard[1].push("Savannah Lions".to_string());
    world.a_creature_died = true;
    (state, world)
}

/// The board with three cards in exile: the caster's Think Twice, moved
/// there from their graveyard, which has flashback; their Walking Corpse,
/// which does not; and an opponent's Think Twice. What a card that
/// targets an exiled card is read against.
fn board_with_exiled_cards(registry: &CardRegistry, cache: &BTreeMap<String, Printed>) -> (GameState, World) {
    let (mut state, mut world) = board(registry, cache);
    for name in ["Think Twice", "Walking Corpse"] {
        let id = world.yard.iter().find(|(_, m)| m.owner == P0 && m.name.as_deref() == Some(name)).map(|(id, _)| *id).expect("in the graveyard");
        assert!(state.move_object(id, Zone::Exile, registry), "{name} exiled");
        let m = world.leave_yard(id).expect("in the graveyard");
        world.exile[0].push(name.to_string());
        world.exiled.insert(id, m);
    }
    let theirs = card_in_graveyard(&mut state, registry, "Think Twice", P1);
    assert!(state.move_object(theirs, Zone::Exile, registry), "the opponent's Think Twice exiled");
    world.exile[1].push("Think Twice".to_string());
    world.exiled.insert(theirs, Model::printed(&cache["Think Twice"], P1));
    (state, world)
}

/// The board with a planeswalker on each side at its printed loyalty:
/// Garruk Relentless the caster's, Liliana of the Veil the opponent's. What
/// "any target" and "target player or planeswalker" may also be, and what
/// "target creature" and "each creature" must leave alone (CR 115.4,
/// 120.3c).
fn board_with_planeswalkers(registry: &CardRegistry, cache: &BTreeMap<String, Printed>) -> (GameState, World) {
    let (mut state, mut world) = board(registry, cache);
    for (name, owner) in [("Garruk Relentless", P0), ("Liliana of the Veil", P1)] {
        let loyalty = registry.get(registry.get_id_by_name(name).expect("in the pool")).and_then(|b| b.starting_loyalty()).expect("printed");
        place_walker(&mut state, &mut world, registry, &cache[name], false, loyalty, owner);
    }
    world.refresh();
    (state, world)
}

/// The board with a second Zombie card in the caster's graveyard, Diregraf
/// Ghoul beside Walking Corpse: what a mode that returns two Zombie cards
/// is read against.
fn board_with_two_zombie_cards(registry: &CardRegistry, cache: &BTreeMap<String, Printed>) -> (GameState, World) {
    let (mut state, mut world) = board(registry, cache);
    let id = card_in_graveyard(&mut state, registry, "Diregraf Ghoul", P0);
    world.yard.insert(id, Model::printed(&cache["Diregraf Ghoul"], P0));
    world.graveyard[0].push("Diregraf Ghoul".to_string());
    (state, world)
}

/// The board with a creature on each side the other player's card, as
/// after Traitorous Blood or Olivia Voldaren: what "you control", "its
/// controller" and "its owner's hand" are read against (CR 108.3, 109.4).
fn board_with_borrowed_creatures(registry: &CardRegistry, cache: &BTreeMap<String, Printed>) -> (GameState, World) {
    let (mut state, mut world) = board(registry, cache);
    for side in [P0, P1] {
        let id = world.permanents.iter()
            .find(|(_, m)| m.controller == side && m.is_creature() && m.name.is_some())
            .map(|(id, _)| *id)
            .expect("a creature on each side");
        let other = if side == P0 { P1 } else { P0 };
        state.get_object_mut(id).expect("on the board").owner = other;
        world.permanents.get_mut(&id).expect("on the board").owner = other;
    }
    world.refresh();
    (state, world)
}

/// The board, with a second Grizzly Bears, the opponent's: what a card that
/// reads names is read against.
fn board_with_twins(registry: &CardRegistry, cache: &BTreeMap<String, Printed>) -> (GameState, World) {
    let (mut state, mut world) = board(registry, cache);
    let twin = named_permanent(&mut state, registry, "Grizzly Bears", P1);
    world.permanents.insert(twin, Model::printed(&cache["Grizzly Bears"], P1));
    world.refresh();
    (state, world)
}

/// The opponent casts Giant Growth on Kindercatch and passes, and the
/// caster holds priority with it on the stack: what a counterspell is read
/// against. Done after the card under test is in hand and paid for, so the
/// caster has something to do and the game loop asks them rather than
/// passing for them.
fn opponent_casts_a_spell(state: &mut GameState, world: &mut World, registry: &CardRegistry, cache: &BTreeMap<String, Printed>) {
    // Two cards left in their hand once it is cast, the Island and a
    // Plains, so that "that player discards a card" is theirs to choose.
    spell_in_hand(state, registry, "Plains", P1);
    world.hand[1].push("Plains".to_string());
    let growth = spell_in_hand(state, registry, "Giant Growth", P1);
    fund(state, P1, &mana_cost("{G}").expect("a cost"), 0);
    let kindercatch = world.permanents.iter()
        .find(|(_, m)| m.name.as_deref() == Some("Kindercatch"))
        .map(|(id, _)| *id)
        .expect("on the board");
    let mut cast = Some(cast_action(growth, vec![Target::Object(kindercatch)]));
    engine::run_game_loop(state, registry, |s: &GameState, acting: PlayerId, _legal: &engine::LegalActions| {
        if acting == P1 {
            cast.take().unwrap_or(Action::PassPriority)
        } else if s.stack.is_empty() {
            Action::PassPriority
        } else {
            Action::AbandonGame
        }
    });
    assert!(state.stack.len() == 1 && state.priority_player == Some(P0),
        "Giant Growth is on the stack and the caster has priority");
    world.stack.push((growth, Model::printed(&cache["Giant Growth"], P1), vec![Target::Object(kindercatch)]));
}

/// [`opponent_casts_a_spell`], each step submitted rather than played
/// through the game loop, which passes on its own for a player with nothing
/// to do and would let Giant Growth resolve for a caster whose only ability
/// is activated as a sorcery.
fn the_opponent_holds_a_spell_on_the_stack(state: &mut GameState, world: &mut World, registry: &CardRegistry, cache: &BTreeMap<String, Printed>) {
    assert!(the_opponent_holds_a_spell_if_they_can(state, world, registry, cache), "Kindercatch is on the board");
}

/// [`the_opponent_holds_a_spell_on_the_stack`] on any board: Giant Growth
/// on Kindercatch if it is there, and otherwise on a creature of the
/// opponent's own; with none, nothing is cast, and that is said.
fn the_opponent_holds_a_spell_if_they_can(state: &mut GameState, world: &mut World, registry: &CardRegistry, cache: &BTreeMap<String, Printed>) -> bool {
    let Some(kindercatch) = world.permanents.iter()
        .find(|(_, m)| m.name.as_deref() == Some("Kindercatch"))
        .or_else(|| world.permanents.iter().find(|(_, m)| m.controller == P1 && m.is_creature()))
        .map(|(id, _)| *id)
    else { return false };
    let growth = spell_in_hand(state, registry, "Giant Growth", P1);
    fund(state, P1, &mana_cost("{G}").expect("a cost"), 0);
    state.priority_player = Some(P1);
    *state = cast_onto_stack(state, registry, growth, vec![Target::Object(kindercatch)]);
    // The caster passes, and priority goes to the next player, which the
    // game loop does after a submitted pass (CR 117.3d).
    *state = engine::submit_action(state, &Action::PassPriority, registry);
    state.priority_player = Some(P0);
    assert!(state.stack.len() == 1 && state.priority_player == Some(P0),
        "Giant Growth is on the stack and the caster has priority");
    world.stack.push((growth, Model::printed(&cache["Giant Growth"], P1), vec![Target::Object(kindercatch)]));
    true
}

/// Each player's library, top first: distinct names, so a card put on top
/// or drawn is told apart from the rest; an instant on top, for what looks
/// at it or mills it, basic lands, for what searches, a creature card of
/// the greatest mana value third, so that "the greatest" among the top
/// three is neither the first nor their sum, and a creature card at the
/// bottom, for what asks what it is.
const LIBRARY: [&str; 5] = ["Think Twice", "Island", "Moon Heron", "Swamp", "Grizzly Bears"];

/// One permanent as the reference sees it: its printed characteristics and
/// what has happened to it.
#[derive(Debug, Clone)]
struct Model {
    /// None for a token.
    name: Option<String>,
    owner: PlayerId,
    controller: PlayerId,
    types: Vec<String>,
    subtypes: Vec<String>,
    colors: Vec<Color>,
    keywords: Vec<Keyword>,
    power: Option<i32>,
    toughness: Option<i32>,
    damage: u32,
    tapped: bool,
    /// +1/+1 and -1/-1 counters (CR 122.1a), already counted in power
    /// and toughness; [`World::defined_pt`] adds them to a count that
    /// defines both.
    counters: (u32, u32),
    /// Counters of other kinds, by name: hatchling, study, slime.
    named_counters: BTreeMap<String, u32>,
    /// Power and toughness are the number of creatures its controller
    /// controls, counted when observed (CR 604.3).
    counts_creatures: bool,
    /// What an Aura enchants (CR 303.4).
    attached: Option<Target>,
    /// A werewolf's face that is not showing, and whether the back face is
    /// the one showing (CR 712.6).
    other_face: Option<Box<Model>>,
    transformed: bool,
    /// Dealt damage by a source with deathtouch since the state-based
    /// actions were last checked (CR 702.2b, 704.5h).
    deathtouched: bool,
    /// Came under its controller's control this turn: a creature that has
    /// may not pay a cost with {T} (CR 302.6). A permanent a board was
    /// made with has been there since the turn began.
    sick: bool,
    /// Power and toughness are the number of creature cards in its
    /// controller's graveyard, counted when observed (CR 604.3).
    counts_creature_cards: bool,
    /// ... or the number of cards in its controller's hand.
    counts_hand: bool,
    /// ... or the number of counters of a kind on the permanent that made
    /// it, read each time (Gutter Grime's Ooze; CR 604.3): none once that
    /// permanent is gone (400.7).
    counts_counters_on: Option<(ObjectId, String)>,
    /// Its text about combat.
    combat: CombatText,
    /// Its static abilities (CR 604.1), which [`World::refresh`] applies.
    statics: Vec<Static>,
    /// What the static abilities on the battlefield do to it as they stand:
    /// keywords they grant, and their change to power and toughness, not
    /// counted in `keywords`, `power` or `toughness`.
    granted: Vec<Keyword>,
    boost: (i32, i32),
    /// ... and the rules they put on it.
    restricted: Vec<Restriction>,
    /// Regeneration shields (CR 701.19a), which last the turn.
    shields: u32,
    /// What "until end of turn" effects have done to it: a change to power
    /// and toughness, and keywords, both ending in the cleanup step (CR
    /// 514.2, 611.2a).
    temp: (i32, i32),
    temp_keywords: Vec<Keyword>,
    /// Keywords lost until end of turn, after every gain (CR 613.1f).
    temp_lost: Vec<Keyword>,
    /// "Protection from non-<subtype> creatures" until end of turn: the
    /// subtypes (CR 702.16a).
    temp_protection_from_non: Vec<String>,
    /// The subtypes an Equipment on it says can't block it, as refreshed.
    granted_not_blocked_by: Vec<String>,
    /// Its power as a characteristic-defining ability counts it (CR
    /// 604.3), as refreshed; what "power N or greater" reads of it then.
    defined_power: Option<i32>,
    /// A token's name, which `name` leaves out so that the battlefield is
    /// observed by card names: the name of what it copies (CR 707.2), or
    /// its subtypes and the word "Token" (111.4). What "the same name"
    /// reads of it.
    token_name: Option<String>,
    /// The card a permanent that is a copy of another is printed as (Evil
    /// Twin entering as a copy, a creature entering as an Essence of the
    /// Wild): what leaves the battlefield is that card, the copy effect
    /// ending with it (CR 400.7, 707.2). None for one that is what it is
    /// printed as, and for a token.
    printed_as: Option<String>,
    /// ... and rules: "can't block this turn".
    temp_restricted: Vec<Restriction>,
    /// Who controlled it before an effect that gives it back in the
    /// cleanup step took it (CR 514.2).
    stolen_from: Option<PlayerId>,
    /// The permanent whose controller has this one "for as long as you
    /// control" that one, and who had it before: it goes back when that
    /// permanent leaves (CR 611.2b), the name on a card meaning that card
    /// and no other of its name (201.5).
    held_while: Option<(ObjectId, PlayerId)>,
    /// A token that entered attacking (CR 508.4), what it attacks, a
    /// player or a planeswalker, and whether its text exiles it at end of
    /// combat.
    attacking: bool,
    attacks: Option<Target>,
    exile_at_end_of_combat: bool,
    /// Regenerated in this combat, and so removed from it (CR 701.19a,
    /// 506.4): it deals and is dealt no more combat damage.
    out_of_combat: bool,
}

impl Model {
    fn printed(p: &Printed, owner: PlayerId) -> Self {
        let (types, subtypes) = p.types();
        Model {
            name: Some(p.name.clone()),
            printed_as: None,
            owner,
            controller: owner,
            types: types.iter().map(|t| t.to_lowercase()).collect(),
            subtypes,
            colors: p.colors(),
            keywords: p.keywords(),
            power: p.power,
            toughness: p.toughness,
            damage: 0,
            tapped: false,
            counters: (0, 0),
            named_counters: BTreeMap::new(),
            counts_creatures: false,
            attached: None,
            other_face: None,
            transformed: false,
            deathtouched: false,
            sick: false,
            counts_creature_cards: false,
            counts_hand: false,
            counts_counters_on: None,
            combat: CombatText::default(),
            statics: Vec::new(),
            granted: Vec::new(),
            boost: (0, 0),
            restricted: Vec::new(),
            shields: 0,
            temp: (0, 0),
            temp_keywords: Vec::new(),
            temp_lost: Vec::new(),
            temp_protection_from_non: Vec::new(),
            granted_not_blocked_by: Vec::new(),
            defined_power: None,
            token_name: None,
            temp_restricted: Vec::new(),
            stolen_from: None,
            held_while: None,
            attacking: false,
            attacks: None,
            exile_at_end_of_combat: false,
            out_of_combat: false,
        }
    }

    /// [`Model::printed`], and for a creature the grammar reads, its text,
    /// and a double-faced card's back face ready to turn to.
    fn printed_with_faces(p: &Printed, owner: PlayerId) -> Self {
        match read_creature(p) {
            Ok(front) if p.has_type("Creature") => model_of(&front, p, owner),
            _ => Model::printed(p, owner),
        }
    }

    /// The back face of `p`, if it has one the grammar reads: its printed
    /// characteristics, its colour indicator's colours (CR 204.1, 712.6d),
    /// and its text.
    fn back_face(p: &Printed, owner: PlayerId) -> Option<Box<Model>> {
        let back = p.back.as_ref()?;
        let spec = back_face_reads(back)?;
        Some(Box::new(Model { statics: spec.statics, combat: spec.combat, ..Model::printed(back, owner) }))
    }

    /// Turn to the other face: its characteristics, this object's state.
    fn transform(&mut self) {
        let Some(mut other) = self.other_face.take() else { return };
        // Its counters stay on it (CR 712.15, 122.1): taken off the face's
        // printed power and toughness, which `power` and `toughness` count
        // them in, and put on the other's.
        let net = i32::try_from(self.counters.0).expect("a few") - i32::try_from(self.counters.1).expect("a few");
        self.power = self.power.map(|p| p - net);
        self.toughness = self.toughness.map(|t| t - net);
        std::mem::swap(&mut self.name, &mut other.name);
        std::mem::swap(&mut self.types, &mut other.types);
        std::mem::swap(&mut self.subtypes, &mut other.subtypes);
        std::mem::swap(&mut self.colors, &mut other.colors);
        std::mem::swap(&mut self.keywords, &mut other.keywords);
        std::mem::swap(&mut self.power, &mut other.power);
        std::mem::swap(&mut self.toughness, &mut other.toughness);
        std::mem::swap(&mut self.statics, &mut other.statics);
        std::mem::swap(&mut self.combat, &mut other.combat);
        self.power = self.power.map(|p| p + net);
        self.toughness = self.toughness.map(|t| t + net);
        self.other_face = Some(other);
        self.transformed = !self.transformed;
    }

    fn is_creature(&self) -> bool {
        self.types.iter().any(|t| t == "creature")
    }

    fn matches(&self, filter: &Filter, caster: PlayerId) -> bool {
        self.matches_from(filter, caster, false)
    }

    /// [`Model::matches`] for an ability whose source this is when
    /// `is_source`, which "other" leaves out (CR 109.5).
    fn matches_from(&self, filter: &Filter, caster: PlayerId, is_source: bool) -> bool {
        let has = |k: &Keyword| has(self, *k);
        filter.0.iter().any(|c| {
            let head = match &c.head {
                None => true,
                Some(h) if CARD_TYPES.contains(&h.as_str()) => self.types.contains(h),
                Some(sub) => self.subtypes.contains(sub),
            };
            head
                && !c.not_colors.iter().any(|col| self.colors.contains(col))
                && !c.not_types.iter().any(|t| self.types.contains(t) || self.subtypes.contains(t))
                && c.subtypes.iter().all(|t| self.subtypes.contains(t))
                && c.min_power.is_none_or(|n| self.defined_power.or(self.power).is_some_and(|p| p + self.boost.0 + self.temp.0 >= n))
                && c.max_power.is_none_or(|n| self.defined_power.or(self.power).is_some_and(|p| p + self.boost.0 + self.temp.0 <= n))
                && !c.without.iter().any(has)
                && c.with.iter().all(has)
                && !(c.other && is_source)
                && (!c.token || self.name.is_none())
                && (!c.nontoken || self.name.is_some())
                && c.yours.is_none_or(|y| (self.controller == caster) == y)
                // Only an attacking creature is (CR 506.4); the board is in
                // the precombat main phase.
                && (!c.attacking || self.attacking)
        })
    }
}

/// What a static ability does to one creature: a change to its power and
/// toughness, keywords, and rules.
struct Change {
    pt: (i32, i32),
    has: Vec<Keyword>,
    restricted: Vec<Restriction>,
}

/// Whether `m` is under `r`, by its own text or a static ability.
fn restricted(m: &Model, r: Restriction) -> bool {
    m.restricted.contains(&r) || m.temp_restricted.contains(&r) || match r {
        Restriction::CantBlock => m.combat.cant_block,
        Restriction::AttacksEachCombat => m.combat.attacks_each_combat,
        _ => false,
    }
}

/// The reference's whole board: permanents by the id the engine gave them,
/// and each player's zones by name.
#[derive(Debug, Clone)]
struct World {
    permanents: BTreeMap<ObjectId, Model>,
    /// The cards in graveyards, by id, for what targets them and counts
    /// them; `graveyard` is the same cards by name.
    yard: BTreeMap<ObjectId, Model>,
    /// The cards a board starts with in exile, by id, for what targets
    /// them; `exile` holds them by name too.
    exiled: BTreeMap<ObjectId, Model>,
    /// The permanents exiled by an ability of a source, each with that
    /// source and as it was: what "the exiled card" of that source's other
    /// ability means (CR 607.2a). One for each source: two Fiend Hunters
    /// that exile each other each have their own.
    linked_exile: Vec<(ObjectId, Model)>,
    /// A creature died this turn (CR 700.4), which morbid reads.
    a_creature_died: bool,
    /// Spells on the stack below the one being checked, by id, last cast
    /// last (CR 405.2), each with its targets, which it resolves against
    /// when nothing counters it.
    stack: Vec<(ObjectId, Model, Vec<Target>)>,
    /// The permanent whose ability is being read, which "another" excludes.
    source: Option<ObjectId>,
    /// The cards exiled to pay the spell's additional cost.
    cost_exiled: Vec<Model>,
    /// The creature sacrificed to pay an ability's cost, or by its effect,
    /// as it last was.
    cost_sacrificed: Option<Model>,
    /// The creatures players chose as the spell resolves ("sacrifices a
    /// creature of their choice", "each player chooses a creature"), one
    /// way of choosing; [`resolution_choices`] lists them all.
    chosen: Vec<ObjectId>,
    /// The cards discarded at random, by name, one way it can go;
    /// [`random_choices`] lists them all.
    discarded: Vec<String>,
    /// The card each player discards of their choice ("each player
    /// discards a card"), by name, one way it can go; [`pay_choices`]
    /// lists them.
    each_discards: Vec<(PlayerId, String)>,
    /// Whether the controller of a spell countered "unless its controller
    /// pays" paid, one way it can go; [`pay_choices`] lists them.
    paid: bool,
    /// The creature "sacrifice a creature" takes, one way it can go: a
    /// permanent, or a token by its place once the tokens before it are
    /// made; [`sacrifice_choices`] lists them.
    sacrificed: Option<Src>,
    /// The card put into a hand from the top of a library, by name, and
    /// whether the top card was revealed: one way each can go.
    picked: Option<String>,
    revealed: bool,
    /// The card a search finds, by name, and whether it goes onto the
    /// battlefield; none when the searcher finds nothing (CR 701.23b).
    found: Option<(String, bool)>,
    /// Each player whose library has been shuffled, whose order is then
    /// not compared (CR 701.24a).
    shuffled: [bool; 2],
    /// The value of X for the spell or ability resolving: the one its
    /// controller announced (CR 107.3a, 601.2b), or the number of cards
    /// exiled for an "exile X cards" cost.
    x: u32,
    /// Whether each double-faced permanent was transformed when the
    /// triggers resolving were put on the stack, which a transform of its
    /// own asks (CR 701.27g); empty for an ability resolving as it was
    /// activated, nothing between.
    faces_put: BTreeMap<ObjectId, bool>,
    /// "Prevent all combat damage that would be dealt this turn by creatures
    /// other than <filter>": the filters, ending in the cleanup step.
    prevent_combat_damage_except: Vec<Filter>,
    /// The creatures dealt damage this turn by a permanent whose text gains
    /// its controller life when they die (Abattoir Ghoul), and by which:
    /// what [`World::state_based_actions`] reads as they die.
    damaged_by_life_gainers: Vec<(ObjectId, ObjectId)>,
    /// The triggered abilities put on the stack (CR 603.3), which the turn
    /// tests compare with what the engine puts there: one whose
    /// intervening "if" is false does not trigger at all (603.4). One with
    /// no legal target is not counted, as the engine never puts it there
    /// (603.3d).
    triggered: u32,
    /// What entered the battlefield as what is resolving resolved, other
    /// than a spell becoming a permanent: its enters triggers go on the
    /// stack once that is done (CR 603.2, 603.3), [`settle_triggers`].
    entered: Vec<Src>,
    /// What died as what is resolving resolved, each as it last existed on
    /// the battlefield (CR 700.4, 603.10a), and in which event of
    /// [`World::deaths`]: its dies trigger, and each watcher's that sees it,
    /// go on the stack once that is done.
    died: Vec<(ObjectId, Model, u32)>,
    /// What left the battlefield without dying as what is resolving
    /// resolved (exiled, returned to a hand, put into a library, or a
    /// permanent that is no creature put into a graveyard), each as it
    /// last existed there and when ([`World::deaths`]): its "leaves the
    /// battlefield" trigger goes on the stack once that is done, and it
    /// watched what died as it left (CR 603.6c, 603.10a).
    left: Vec<(ObjectId, Model, u32)>,
    /// Triggers something other than an entry, a death or a leaving set
    /// off, each with its source and controller: they go on the stack with
    /// those the next time the triggers are settled (CR 603.3b). Combat
    /// damage's are these.
    set_off: Vec<(Option<ObjectId>, PlayerId, Trigger)>,
    /// Legendary permanents of one name under one player that differ, the
    /// state-based actions having found them: that player chooses which
    /// to keep (CR 704.5j), each way played where the triggers are settled
    /// ([`settle_triggers`]).
    legend_choices: Vec<Vec<ObjectId>>,
    /// The events creatures have died in so far: a resolution is one, and
    /// each pass of the state-based actions that follows is another (CR
    /// 704.3). A watcher that died sees the deaths of its own event and of
    /// those before it, not of a later one (603.10a): a Falkenrath Noble
    /// dying beside a Gallows Warden does not see the Spirit that dies of
    /// the Warden's leaving in the next pass.
    deaths: u32,
    /// What entered as what is resolving resolved and may enter as a copy
    /// of a creature (Evil Twin returned): its choice, made as it enters
    /// (CR 614.12a), [`settle_triggers`] makes every way.
    choosing_copy: Vec<ObjectId>,
    /// A choice made at random went into this world: the
    /// engine's game is then played from several seeds to reach each.
    randomized: bool,
    /// Whose turn it is, whose triggers go on the stack first (CR 101.4).
    active: PlayerId,
    /// Permanents the reference has no engine id for: tokens, and the
    /// permanent a creature spell becomes.
    tokens: Vec<Model>,
    life: [i32; 2],
    /// Floating mana: what a cost left of what was funded for it.
    pool: [BTreeMap<ManaType, u32>; 2],
    hand: [Vec<String>; 2],
    graveyard: [Vec<String>; 2],
    exile: [Vec<String>; 2],
    library: [Vec<String>; 2],
}

/// The reference's pool after paying an {X} of `x` from `X_FLOAT`
/// floating colorless.
fn x_left(world: &World, x: u32) -> [BTreeMap<ManaType, u32>; 2] {
    let mut pool = world.pool.clone();
    *pool[0].entry(ManaType::Colorless).or_insert(0) += X_FLOAT - x;
    pool
}

/// What is observable about a game at rest, in a form both the engine's
/// state and the reference's world produce: every zone by name, every
/// permanent by its characteristics.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Observed {
    life: [i32; 2],
    /// Each player's floating mana, by type: so a cost paid short or over
    /// shows (CR 106.4, 601.2h).
    pool: [Vec<(ManaType, u32)>; 2],
    hand: [Vec<String>; 2],
    graveyard: [Vec<String>; 2],
    exile: [Vec<String>; 2],
    library: [Vec<String>; 2],
    battlefield: Vec<PermanentSeen>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PermanentSeen {
    name: Option<String>,
    controller: u8,
    power: Option<i32>,
    toughness: Option<i32>,
    damage: u32,
    tapped: bool,
    keywords: Vec<&'static str>,
    colors: Vec<char>,
    subtypes: Vec<String>,
    counters: (u32, u32),
    /// Counters of other kinds, by name.
    named_counters: Vec<(String, u32)>,
    /// What it is attached to: a permanent by name, or "player N".
    attached_to: Option<String>,
    regeneration_shields: u32,
    /// A creature that may block at all, and one that must attack if able,
    /// as a declaration would find it (CR 509.1a-b, 508.1d).
    may_block: bool,
    must_attack: bool,
    /// A creature whose combat damage to its controller's opponent would be
    /// prevented (CR 615.1), as by "prevent all combat damage that would be
    /// dealt by" it or Moonmist.
    combat_damage_prevented: bool,
}

fn seen(m: &Model) -> PermanentSeen {
    let mut keywords: Vec<&'static str> = m.keywords.iter().chain(&m.granted).chain(&m.temp_keywords)
        .filter(|k| !m.temp_lost.contains(k))
        .map(|k| k.label())
        .collect();
    keywords.sort_unstable();
    keywords.dedup();
    let mut colors: Vec<char> = m.colors.iter().map(|c| color_letter(*c)).collect();
    colors.sort_unstable();
    let mut subtypes = m.subtypes.clone();
    subtypes.sort();
    PermanentSeen {
        name: m.name.clone(),
        controller: m.controller.0,
        power: m.power,
        toughness: m.toughness,
        damage: m.damage,
        tapped: m.tapped,
        keywords,
        colors,
        subtypes,
        counters: m.counters,
        named_counters: m.named_counters.iter().filter(|(_, n)| **n > 0).map(|(k, n)| (k.clone(), *n)).collect(),
        attached_to: None,
        regeneration_shields: m.shields,
        may_block: m.is_creature() && !m.tapped && !restricted(m, Restriction::CantBlock),
        must_attack: m.is_creature() && restricted(m, Restriction::AttacksEachCombat),
        combat_damage_prevented: false,
    }
}

/// Where a permanent goes when it leaves the battlefield: one of its
/// owner's zones.
#[derive(Clone, Copy)]
enum Dest {
    Graveyard,
    Exile,
    Hand,
    LibraryTop,
}

impl World {
    /// Whether combat damage `m` would deal is prevented: by a rule on it
    /// ("prevent all combat damage that would be dealt to and dealt by
    /// enchanted creature"), or by an effect this turn on every creature but
    /// those it names (Moonmist) (CR 615.1).
    fn combat_damage_prevented(&self, m: &Model) -> bool {
        restricted(m, Restriction::NoCombatDamage) || self.prevent_combat_damage_except.iter().any(|f| !m.matches(f, m.controller))
    }

    /// This world as triggers are put on the stack from it, each
    /// double-faced permanent's face recorded (CR 701.27g).
    /// Card `m`'s power where it lies in its owner's graveyard: printed, or
    /// as its characteristic-defining ability counts it there (CR 604.3).
    fn power_in_graveyard(&self, m: &Model) -> Option<i32> {
        let spec = m.name.as_ref().and_then(|n| cached_oracle().get(n)).and_then(read_permanent);
        match spec {
            Some(s) if s.pt_is_creature_cards => Some(i32::try_from(self.creature_cards_in_graveyard(m.owner)).expect("a few")),
            Some(s) if s.pt_is_cards_in_hand => Some(i32::try_from(self.hand[m.owner.0 as usize].len()).expect("a few")),
            Some(s) if s.pt_is_creatures_you_control => Some(i32::try_from(
                self.permanents.values().chain(&self.tokens).filter(|o| o.is_creature() && o.controller == m.owner).count()).expect("a few")),
            _ => m.power,
        }
    }

    /// Permanent `id` as it last existed on the battlefield (CR 608.2h):
    /// its power and toughness as they stood, a count that defines them
    /// counted then, not once it has gone.
    fn as_it_last_was(&self, id: ObjectId) -> Option<Model> {
        let mut now = self.clone();
        now.refresh();
        let m = now.permanents.get(&id)?;
        let (power, toughness) = now.pt_of(m);
        Some(Model {
            power, toughness, boost: (0, 0), temp: (0, 0), counts_creatures: false, counts_creature_cards: false,
            counts_hand: false, counts_counters_on: None, defined_power: None, ..m.clone()
        })
    }

    /// An id no permanent, card or token here has: for a permanent the
    /// engine's id for is not known here, a token made or a card returned.
    fn fresh_id(&self) -> ObjectId {
        (0..).map(|n| ObjectId(u64::MAX - n))
            .find(|id| !self.permanents.contains_key(id) && !self.yard.contains_key(id) && !self.exiled.contains_key(id))
            .expect("an id is free")
    }

    fn with_faces_put(&self) -> World {
        let faces_put = self.permanents.iter()
            .filter(|(_, m)| m.other_face.is_some())
            .map(|(id, m)| (*id, m.transformed))
            .collect();
        World { faces_put, ..self.clone() }
    }

    /// A permanent's power and toughness as they stand: printed, changed,
    /// or counted (CR 604.3) when its text defines them.
    fn pt_of(&self, m: &Model) -> (Option<i32>, Option<i32>) {
        let (p, t) = self.defined_pt(m);
        (p.map(|p| p + m.boost.0 + m.temp.0), t.map(|t| t + m.boost.1 + m.temp.1))
    }

    /// A creature entering under `m`'s controller as it would: a copy of
    /// the permanent of theirs that has their creatures enter as a copy of
    /// it (Essence of the Wild), named as it is unless a token, and tapped
    /// and attacking as `m` enters; or itself (CR 614.1d, 707.2).
    fn entering(&self, m: Model) -> Model {
        if !m.is_creature() {
            return m;
        }
        match self.permanents.values().find(|e| e.controller == m.controller && e.statics.contains(&Static::CreaturesYouControlEnterAsACopy)) {
            Some(e) => Model {
                name: m.name.as_ref().and(e.name.clone().or_else(|| e.token_name.clone())),
                printed_as: m.printed_as.clone().or_else(|| m.name.clone()),
                tapped: m.tapped,
                attacking: m.attacking,
                exile_at_end_of_combat: m.exile_at_end_of_combat,
                ..copy_of(e, m.controller)
            },
            None => m,
        }
    }

    /// Player `p` mills `n` cards, as many as their library holds (CR
    /// 701.17a); for each creature card milled, each permanent of an
    /// opponent's that turns those into Zombies exiles it and makes its
    /// controller a 2/2 black Zombie (Undead Alchemist's trigger).
    fn mill(&mut self, p: usize, n: usize) {
        for _ in 0..n {
            if self.library[p].is_empty() {
                break;
            }
            let card = self.library[p].remove(0);
            self.graveyard[p].push(card.clone());
            if !cached_oracle().get(&card).is_some_and(|c| c.has_type("Creature")) {
                continue;
            }
            let watchers: Vec<PlayerId> = self.permanents.values()
                .filter(|e| e.controller.0 as usize != p && e.statics.contains(&Static::OpponentsMilledCreaturesBecomeZombies))
                .map(|e| e.controller)
                .collect();
            for who in watchers {
                self.triggered += 1;
                if let Some(at) = self.graveyard[p].iter().position(|c| *c == card) {
                    self.graveyard[p].remove(at);
                    self.exile[p].push(card.clone());
                }
                for _ in 0..self.tokens_per_token(who) {
                    let t = self.entering(creature_token((2, 2), &[Color::Black], &["Zombie".to_string()], &[], who));
                    self.tokens.push(t);
                }
            }
        }
    }

    /// How many tokens an effect makes under `player`'s control for each it
    /// says: twice as many for each permanent of theirs that doubles them
    /// (CR 614.1a, 616.1).
    fn tokens_per_token(&self, player: PlayerId) -> usize {
        let doublers = self.permanents.values().filter(|m| m.controller == player && m.statics.contains(&Static::DoublesYourTokens)).count();
        1 << doublers
    }

    /// Whether `player` can pay {`n`}: what floats in their pool and the
    /// untapped basic lands they control.
    /// [`World::pt_of`] before static abilities change it (CR 613.4b-c),
    /// its +1/+1 and -1/-1 counters counted (613.4c): in its power and
    /// toughness, or added to the count that defines them (604.3), as
    /// Sturmgeist's counter from Curse of Stalked Prey is.
    fn defined_pt(&self, m: &Model) -> (Option<i32>, Option<i32>) {
        let net = i32::try_from(m.counters.0).expect("a few") - i32::try_from(m.counters.1).expect("a few");
        let n = |count: usize| Some(i32::try_from(count).expect("a few") + net);
        if m.counts_creatures {
            let c = self.permanents.values().chain(&self.tokens).filter(|o| o.is_creature() && o.controller == m.controller).count();
            (n(c), n(c))
        } else if m.counts_creature_cards {
            let c = self.creature_cards_in_graveyard(m.controller) as usize;
            (n(c), n(c))
        } else if m.counts_hand {
            let c = self.hand[m.controller.0 as usize].len();
            (n(c), n(c))
        } else if let Some((source, kind)) = &m.counts_counters_on {
            let c = self.permanents.get(source).and_then(|s| s.named_counters.get(kind)).copied().unwrap_or(0) as usize;
            (n(c), n(c))
        } else {
            (m.power, m.toughness)
        }
    }

    fn observed(&self) -> Observed {
        assert!(self.legend_choices.is_empty(), "a legend-rule choice was left unmade: the triggers were not settled after the state-based actions here");
        let mut now = self.clone();
        now.refresh();
        let all: Vec<&Model> = now.permanents.values().chain(&now.tokens).collect();
        let mut battlefield: Vec<PermanentSeen> = all.iter()
            .map(|m| {
                let mut seen = seen(m);
                (seen.power, seen.toughness) = now.pt_of(m);
                if let Some(t) = &m.combat.haste_if_opponent_controls {
                    if all.iter().any(|o| o.controller != m.controller && o.subtypes.contains(t)) && !seen.keywords.contains(&"haste") {
                        seen.keywords.push("haste");
                        seen.keywords.sort_unstable();
                    }
                }
                seen.attached_to = match &m.attached {
                    // A token by what it is, as the engine's side names it.
                    Some(Target::Object(id)) => self.permanents.get(id).map(|a| a.name.clone().unwrap_or_else(|| "a token".to_string())),
                    Some(Target::Player(p)) => Some(format!("player {}", p.0)),
                    _ => None,
                };
                seen.combat_damage_prevented = m.is_creature() && now.combat_damage_prevented(m);
                seen
            })
            .collect();
        battlefield.sort();
        let sorted = |zones: &[Vec<String>; 2]| zones.clone().map(|mut z| { z.sort(); z });
        Observed {
            life: self.life,
            pool: self.pool.clone().map(|p| p.into_iter().filter(|(_, n)| *n > 0).collect()),
            hand: sorted(&self.hand),
            graveyard: sorted(&self.graveyard),
            exile: sorted(&self.exile),
            library: self.library.clone(),
            battlefield,
        }
    }

    /// A permanent leaves the battlefield for one of its owner's zones; a
    /// token leaves the game (CR 111.7, 704.5d).
    fn leave(&mut self, id: ObjectId, to: Dest) {
        // A creature put into a graveyard from the battlefield dies (CR
        // 700.4), a token too, as it last existed (603.10a).
        if matches!(to, Dest::Graveyard) && self.permanents.get(&id).is_some_and(Model::is_creature) {
            if let Some(last) = self.as_it_last_was(id) {
                self.died.push((id, last, self.deaths));
            }
        } else if let Some(last) = self.as_it_last_was(id) {
            self.left.push((id, last, self.deaths));
        }
        let Some(mut m) = self.permanents.remove(&id) else { return };
        // What its controller had for as long as they controlled it goes
        // back (CR 611.2b): an Olivia Voldaren taken by an Olivia that the
        // legend rule then put into the graveyard.
        for held in self.permanents.values_mut() {
            if let Some((_, before)) = held.held_while.filter(|(source, _)| *source == id) {
                held.controller = before;
                held.held_while = None;
            }
        }
        m.held_while = None;
        // Off the battlefield a double-faced card has only its front face
        // (CR 712.6a).
        if m.transformed {
            m.transform();
        }
        // A copy leaves as the card it is, its copy effect ending (CR 400.7).
        if let Some(card) = m.printed_as.take() {
            m = Model::printed_with_faces(&cached_oracle()[&card], m.owner);
        }
        let Some(name) = m.name.clone() else { return };
        let owner = m.owner.0 as usize;
        match to {
            Dest::Graveyard => {
                self.graveyard[owner].push(name);
                // A new object, with its printed characteristics (CR 400.7).
                self.yard.insert(id, Model { controller: m.owner, damage: 0, tapped: false, counters: (0, 0), granted: Vec::new(), boost: (0, 0), restricted: Vec::new(), shields: 0, temp: (0, 0), temp_keywords: Vec::new(), temp_lost: Vec::new(), temp_protection_from_non: Vec::new(), granted_not_blocked_by: Vec::new(), temp_restricted: Vec::new(), ..m });
            }
            Dest::Exile => self.exile[owner].push(name),
            Dest::Hand => self.hand[owner].push(name),
            Dest::LibraryTop => self.library[owner].insert(0, name),
        }
    }

    /// The `i`th token made as this resolved dies, as it last existed
    /// (CR 700.4, 603.10a), and ceases to exist (704.5d): what watches
    /// deaths sees it, under an id no object has (such a token has none
    /// here).
    fn token_dies(&mut self, i: usize) {
        let token = self.tokens.remove(i);
        if token.is_creature() {
            self.a_creature_died = true;
            let id = ObjectId(u64::MAX - u64::try_from(self.died.len()).expect("a few"));
            self.died.push((id, token, self.deaths));
        }
    }

    /// The tokens made so far become permanents like any other, each
    /// under an id no object has: what triggers from here on may target
    /// them (CR 111.1, 603.3d), which the reference's targets are
    /// permanents with ids.
    fn number_tokens(&mut self) {
        const FIRST: u64 = 1 << 40;
        let mut ids = Vec::new();
        for token in std::mem::take(&mut self.tokens) {
            let top = self.permanents.keys().chain(self.yard.keys()).map(|id| id.0).filter(|n| (FIRST..u64::MAX / 2).contains(n)).max();
            let id = ObjectId(top.map_or(FIRST, |n| n + 1));
            self.permanents.insert(id, token);
            ids.push(id);
        }
        for src in &mut self.entered {
            if let Src::Token(i) = src {
                *src = Src::Permanent(ids[*i]);
            }
        }
    }

    /// The cards in the graveyards that have no id here (milled or
    /// discarded since the board was made, which the reference keeps by
    /// name) are given one no object has, as [`World::number_tokens`]
    /// gives tokens: what picks among the cards of a graveyard, a target
    /// or a card at random, picks among all of them.
    fn number_graveyard(&mut self) {
        const FIRST: u64 = 1 << 41;
        for p in [P0, P1] {
            let mut unnumbered = self.graveyard[p.0 as usize].clone();
            for m in self.yard.values().filter(|m| m.owner == p) {
                if let Some(at) = unnumbered.iter().position(|n| Some(n) == m.name.as_ref()) {
                    unnumbered.remove(at);
                }
            }
            for name in unnumbered {
                let model = match cached_oracle().get(&name) {
                    Some(card) => Model::printed(card, p),
                    None if BASIC_LANDS.contains(&name.as_str()) => basic_land(&name, p),
                    None => panic!("{name} is in a graveyard, and the reference has no record of it"),
                };
                let top = self.yard.keys().map(|id| id.0).filter(|n| (FIRST..u64::MAX / 2).contains(n)).max();
                self.yard.insert(ObjectId(top.map_or(FIRST, |n| n + 1)), model);
            }
        }
    }

    /// Permanent `id` has just been put onto the battlefield (not cast):
    /// it is among what entered, for what triggers on that, and came under
    /// its controller's control this turn (CR 302.6).
    fn arrived(&mut self, id: ObjectId) {
        self.entered.push(Src::Permanent(id));
        if let Some(m) = self.permanents.get_mut(&id) {
            m.sick = true;
        }
    }

    /// A card leaves a graveyard for `to`, by id.
    fn leave_yard(&mut self, id: ObjectId) -> Option<Model> {
        let m = self.yard.remove(&id)?;
        let names = &mut self.graveyard[m.owner.0 as usize];
        let at = names.iter().position(|n| Some(n) == m.name.as_ref()).expect("a yard card is in its graveyard");
        names.remove(at);
        Some(m)
    }

    fn creature_cards_in_graveyard(&self, p: PlayerId) -> u32 {
        u32::try_from(self.graveyard_cards(p, |c| c.has_type("Creature"))).expect("a few")
    }

    /// How many cards in `p`'s graveyard `of` holds for, by name: every
    /// card there, milled ones too, which `yard` does not hold by id.
    fn graveyard_cards(&self, p: PlayerId, of: impl Fn(&Printed) -> bool) -> usize {
        self.graveyard[p.0 as usize].iter().filter(|n| cached_oracle().get(*n).is_some_and(&of)).count()
    }

    /// Apply the static abilities on the battlefield as the board stands
    /// (CR 611.3a: their effects are not locked in, so a lord's bonus ends
    /// when it leaves and a count follows what it counts): first the
    /// keywords they grant (layer 6), then their changes to power and
    /// toughness (layer 7c), whose "with flying" sees those keywords (CR
    /// 613.1f, 613.4c).
    fn refresh(&mut self) {
        let defined: Vec<Option<i32>> = self.permanents.values().chain(&self.tokens)
            .map(|m| (m.counts_creatures || m.counts_creature_cards || m.counts_hand || m.counts_counters_on.is_some())
                .then(|| self.defined_pt(m).0).flatten())
            .collect();
        for (m, d) in self.permanents.values_mut().chain(self.tokens.iter_mut()).zip(defined) {
            m.granted.clear();
            m.boost = (0, 0);
            m.restricted.clear();
            m.granted_not_blocked_by.clear();
            m.defined_power = d;
        }
        let evasions: Vec<(ObjectId, Vec<String>)> = self.permanents.values()
            .filter_map(|src| match src.attached { Some(Target::Object(on)) => Some((on, src)), _ => None })
            .flat_map(|(on, src)| src.statics.iter().filter_map(move |st| match st {
                Static::AttachedNotBlockedBy(ts) => Some((on, ts.clone())),
                _ => None,
            }))
            .collect();
        for (on, ts) in evasions {
            if let Some(m) = self.permanents.get_mut(&on) {
                m.granted_not_blocked_by.extend(ts);
            }
        }
        for keywords in [true, false] {
            let before = self.clone();
            let n = before.permanents.len();
            let targets = before.permanents.iter().map(|(id, m)| (Some(*id), m)).chain(before.tokens.iter().map(|m| (None, m)));
            for (k, (id, m)) in targets.enumerate() {
                let ((mut power, mut toughness), mut has, mut restricted) = ((0, 0), Vec::new(), Vec::new());
                for (src_id, src) in &before.permanents {
                    for st in &src.statics {
                        if let Some(Change { pt: (p, t), has: h, restricted: r }) = before.static_effect(st, *src_id, src, id, m) {
                            power += p;
                            toughness += t;
                            has.extend(h);
                            restricted.extend(r);
                        }
                    }
                }
                let target = match id {
                    Some(id) => self.permanents.get_mut(&id).expect("on the battlefield"),
                    None => &mut self.tokens[k - n],
                };
                if keywords {
                    target.granted = has;
                    target.restricted = restricted;
                } else {
                    target.boost = (power, toughness);
                }
            }
        }
    }

    /// What static ability `st` of `src` (id `src_id`) does to the creature
    /// `m` (id `id`, none for a token); None when it does not apply to it.
    fn static_effect(&self, st: &Static, src_id: ObjectId, src: &Model, id: Option<ObjectId>, m: &Model) -> Option<Change> {
        if !m.is_creature() {
            return None;
        }
        let is_source = id == Some(src_id);
        let count = |n: usize| i32::try_from(n).expect("a few");
        let change = |pt: (i32, i32), has: &[Keyword]| Change { pt, has: has.to_vec(), restricted: Vec::new() };
        let on_it = matches!(src.attached, Some(Target::Object(e)) if Some(e) == id);
        match st {
            Static::Enchanted { power, toughness, has, per, if_subtype } => {
                let k = match per {
                    None => 1,
                    Some(Per::CreatureCards) => count(self.creature_cards_in_graveyard(src.controller) as usize),
                    Some(Per::InstantAndSorceryCards) => count(self.graveyard_cards(src.controller, |c| c.has_type("Instant") || c.has_type("Sorcery"))),
                };
                let holds = if_subtype.as_ref().is_none_or(|t| m.subtypes.contains(t));
                (holds && on_it).then(|| change((power * k, toughness * k), has))
            }
            Static::Group { filter, enchanted_player, power, toughness, has } => {
                let whose = !enchanted_player || matches!(src.attached, Some(Target::Player(p)) if p == m.controller);
                (whose && m.matches_from(filter, src.controller, is_source)).then(|| change((*power, *toughness), has))
            }
            Static::PerEach { filter, power, toughness } => {
                let k = count(self.permanents.values().chain(&self.tokens).filter(|o| o.matches(filter, src.controller)).count());
                is_source.then(|| change((power * k, toughness * k), &[]))
            }
            Static::IfYouControl { subtype, has } => {
                let holds = self.permanents.values().chain(&self.tokens).any(|o| o.controller == src.controller && o.subtypes.contains(subtype));
                (is_source && holds).then(|| change((0, 0), has))
            }
            Static::Restricts { group, what, unless_subtype } => {
                let whom = if *group { matches!(src.attached, Some(Target::Player(p)) if p == m.controller) } else { on_it };
                let holds = unless_subtype.as_ref().is_none_or(|t| !m.subtypes.contains(t));
                (whom && holds).then(|| Change { pt: (0, 0), has: Vec::new(), restricted: what.clone() })
            }
            Static::RestrictsItself { what } => is_source.then(|| Change { pt: (0, 0), has: Vec::new(), restricted: what.clone() }),
            Static::AsLongAsItHas { keyword, has: gives } => (is_source && has(m, *keyword)).then(|| change((0, 0), gives)),
            Static::YouHaveHexproof | Static::DoublesYourTokens | Static::ArtifactAbilitiesCantBeActivated
            | Static::DamageRemovesACounterInstead | Static::CreaturesYouControlEnterAsACopy
            | Static::AttachedNotBlockedBy(_) | Static::MillsInsteadOfCombatDamage(_)
            | Static::OpponentsMilledCreaturesBecomeZombies => None,
        }
    }

    /// Destroy `id` (CR 701.8): nothing if it is indestructible (702.12b);
    /// if it has a regeneration shield, the shield is used instead, and it
    /// is tapped, its damage removed and it is out of combat (701.19a);
    /// otherwise it goes to its
    /// owner's graveyard, a death if it is a creature (700.4). Whether it
    /// was destroyed.
    fn destroy(&mut self, id: ObjectId) -> bool {
        let Some(m) = self.permanents.get_mut(&id) else { return false };
        if has(m, Keyword::Indestructible) {
            return false;
        }
        if m.shields > 0 {
            m.shields -= 1;
            m.damage = 0;
            m.deathtouched = false;
            m.tapped = true;
            m.out_of_combat = true;
            m.attacking = false;
            return false;
        }
        let creature = m.is_creature();
        self.leave(id, Dest::Graveyard);
        self.a_creature_died |= creature;
        true
    }

    /// Each planeswalker's state trigger once the state-based actions are
    /// done (CR 603.8): "When ~ has N or fewer loyalty counters on him,
    /// transform him", read from its card, turning it over.
    fn walker_triggers(&mut self) {
        for m in self.permanents.values_mut().filter(|m| !m.transformed && m.types.iter().any(|t| t == "planeswalker")) {
            let card = m.name.as_ref().and_then(|n| cached_oracle().get(n));
            let at = card.and_then(|c| read_planeswalker(c).ok()).and_then(|w| w.transforms_at);
            if at.is_some_and(|n| m.named_counters.get("loyalty").copied().unwrap_or(0) <= n) {
                m.transform();
            }
        }
    }

    /// What Abattoir Ghoul's triggers gain if `victim` dies now: for each
    /// Ghoul on the battlefield that dealt it damage this turn, its
    /// controller gains the victim's toughness as it last existed (CR
    /// 603.10a).
    fn gained_if_it_dies(&self, victim: ObjectId) -> Vec<(PlayerId, i32)> {
        let Some(v) = self.permanents.get(&victim) else { return Vec::new() };
        self.damaged_by_life_gainers.iter()
            .filter(|(id, _)| *id == victim)
            .filter_map(|(_, gainer)| self.permanents.get(gainer))
            .map(|g| (g.controller, self.pt_of(v).1.unwrap_or(0).max(0)))
            .collect()
    }

    /// State-based actions, as CR 704.5f-h state them: a creature with
    /// toughness 0 or less is put into its owner's graveyard, and one with
    /// damage at least its toughness, or any from a source with deathtouch,
    /// is destroyed, which indestructible stops (702.12b); and the legend
    /// rule (704.5j). Repeated until
    /// none applies (CR 704.3), the static abilities applied afresh each
    /// time.
    fn state_based_actions(&mut self) {
        // Not while a permanent that has entered has yet to choose what it
        // enters as (CR 614.12a): it is not yet what it will be, and
        // [`settle_triggers`] checks them once it is.
        if !self.choosing_copy.is_empty() {
            return;
        }
        // What Abattoir Ghoul's triggers gain, by the creatures that die
        // as each last existed, while it is there or as it leaves with them
        // (CR 603.10a): resolved once the actions are done, and not at all
        // once a player has lost and the game is over (704.5a, 104.2a).
        let mut gains: Vec<(PlayerId, i32)> = Vec::new();
        loop {
            // A permanent with both +1/+1 and -1/-1 counters loses as many
            // of each as it has of the fewer (CR 704.5q), which changes
            // neither its power nor its toughness.
            for m in self.permanents.values_mut().chain(self.tokens.iter_mut()) {
                let n = m.counters.0.min(m.counters.1);
                m.counters.0 -= n;
                m.counters.1 -= n;
            }
            self.refresh();
            let dies = |m: &Model| m.is_creature() && self.pt_of(m).1.is_some_and(|t| t <= 0
                || (!has(m, Keyword::Indestructible) && (m.damage >= t as u32 || (m.deathtouched && m.damage > 0))));
            let zero = |m: &Model| self.pt_of(m).1.is_some_and(|t| t <= 0);
            let dying: Vec<(ObjectId, bool)> = self.permanents.iter()
                .filter(|(_, m)| dies(m))
                .map(|(id, m)| (*id, zero(m)))
                .collect();
            let tokens_dying: Vec<bool> = self.tokens.iter().map(dies).collect();
            // This check has counted the damage from a source with
            // deathtouch, and the next one counts only what is dealt from
            // now on (CR 704.5h): an Angelic Overseer bitten beside her only
            // Human outlives them.
            for m in self.permanents.values_mut().chain(self.tokens.iter_mut()) {
                m.deathtouched = false;
            }
            let falls = self.permanents.values()
                .any(|m| matches!(m.attached, Some(Target::Object(a)) if !self.permanents.contains_key(&a)));
            // A planeswalker with no loyalty goes to its owner's graveyard
            // (CR 704.5i).
            let spent: Vec<ObjectId> = self.permanents.iter()
                .filter(|(_, m)| m.types.iter().any(|t| t == "planeswalker") && m.named_counters.get("loyalty").copied().unwrap_or(0) == 0)
                .map(|(id, _)| *id)
                .collect();
            // Of the legendary permanents of one name a player controls,
            // that player chooses one and the rest go to their owners'
            // graveyards (CR 704.5j). Where no choice tells them apart,
            // each choice is the same game and the first is kept: two of a
            // card returned from a graveyard together. Where they differ
            // (one of them here before, tapped or with a counter), the
            // choice waits for [`settle_triggers`], which plays each.
            let mut legends: BTreeMap<(u8, &str), Vec<ObjectId>> = BTreeMap::new();
            // A token that is a copy of one has its name (CR 707.2).
            for (id, m) in &self.permanents {
                if let (true, Some(name)) = (m.types.iter().any(|t| t == "legendary"), m.name.as_ref().or(m.token_name.as_ref())) {
                    legends.entry((m.controller.0, name.as_str())).or_default().push(*id);
                }
            }
            let mut surplus: Vec<ObjectId> = Vec::new();
            let mut choices: Vec<Vec<ObjectId>> = Vec::new();
            for ids in legends.values().filter(|ids| ids.len() > 1) {
                let kept = format!("{:?}", self.permanents[&ids[0]]);
                if ids.iter().all(|id| format!("{:?}", self.permanents[id]) == kept) {
                    surplus.extend(&ids[1..]);
                } else {
                    choices.push(ids.clone());
                }
            }
            for ids in choices {
                if !self.legend_choices.contains(&ids) {
                    self.legend_choices.push(ids);
                }
            }
            if dying.is_empty() && !tokens_dying.contains(&true) && !falls && spent.is_empty() && surplus.is_empty() {
                if self.life.iter().all(|l| *l > 0) {
                    for (p, n) in gains {
                        self.life[p.0 as usize] += n;
                    }
                }
                // And the planeswalkers' state triggers, which the next
                // player to have priority sees resolve (CR 603.8).
                self.walker_triggers();
                return;
            }
            // These die together, after what died before them.
            self.deaths += 1;
            let before = self.clone();
            // A token dies too (CR 700.4), and then ceases to exist (704.5d).
            for i in (0..tokens_dying.len()).rev().filter(|i| tokens_dying[*i]) {
                self.token_dies(i);
            }
            // Toughness 0 is not destruction (704.5f); lethal damage is
            // (704.5g-h), and a shield can stop it.
            for (id, zero) in dying {
                if zero {
                    self.leave(id, Dest::Graveyard);
                    self.a_creature_died = true;
                } else {
                    self.destroy(id);
                }
            }
            for id in spent {
                self.leave(id, Dest::Graveyard);
            }
            for id in surplus {
                self.a_creature_died |= self.permanents.get(&id).is_some_and(Model::is_creature);
                self.leave(id, Dest::Graveyard);
            }
            for (victim, gainer) in &before.damaged_by_life_gainers {
                if let (Some(v), Some(g), false) = (before.permanents.get(victim), before.permanents.get(gainer), self.permanents.contains_key(victim)) {
                    gains.push((g.controller, before.pt_of(v).1.unwrap_or(0).max(0)));
                }
            }
            // An Aura attached to nothing goes to its owner's graveyard
            // (CR 704.5m); an Equipment becomes unattached and stays
            // (704.5n).
            let fallen: Vec<ObjectId> = self.permanents.iter()
                .filter(|(_, m)| matches!(m.attached, Some(Target::Object(a)) if !self.permanents.contains_key(&a)))
                .map(|(id, _)| *id)
                .collect();
            for id in fallen {
                if self.permanents[&id].subtypes.iter().any(|t| t == "Equipment") {
                    self.permanents.get_mut(&id).expect("on the battlefield").attached = None;
                } else {
                    self.leave(id, Dest::Graveyard);
                }
            }
        }
    }
}

/// A way to build a board: [`board`], or one of its variants.
type Build = fn(&CardRegistry, &BTreeMap<String, Printed>) -> (GameState, World);

/// The board, built in the engine, and the same board as the reference
/// sees it.
fn board(registry: &CardRegistry, cache: &BTreeMap<String, Printed>) -> (GameState, World) {
    let (mut state, mut world) = empty_board(registry);
    for (name, owner) in BOARD {
        let id = named_permanent(&mut state, registry, name, owner);
        world.permanents.insert(id, Model::printed_with_faces(&cache[name], owner));
        // One of the opponent's creatures tapped, as by an attack, so an
        // untap has something to do.
        if name == TAPPED_ON_THE_BOARD {
            state.get_object_mut(id).expect("just placed").tapped = true;
            world.permanents.get_mut(&id).expect("just placed").tapped = true;
        }
    }
    for (name, owner) in GRAVEYARDS {
        let id = card_in_graveyard(&mut state, registry, name, owner);
        world.yard.insert(id, Model::printed(&cache[name], owner));
        world.graveyard[owner.0 as usize].push(name.to_string());
    }
    world.refresh();
    (state, world)
}

/// The board with nothing on the battlefield and nothing in a graveyard:
/// P0 in their precombat main phase, each player's hand and library as
/// every board has them.
fn empty_board(registry: &CardRegistry) -> (GameState, World) {
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let mut world = World {
        permanents: BTreeMap::new(),
        yard: BTreeMap::new(),
        exiled: BTreeMap::new(),
        linked_exile: Vec::new(),
        a_creature_died: false,
        stack: Vec::new(),
        source: None,
        cost_exiled: Vec::new(),
        cost_sacrificed: None,
        chosen: Vec::new(),
        discarded: Vec::new(),
        each_discards: Vec::new(),
        paid: false,
        sacrificed: None,
        picked: None,
        revealed: false,
        found: None,
        shuffled: [false, false],
        x: 0,
        faces_put: BTreeMap::new(),
        triggered: 0,
        entered: Vec::new(),
        died: Vec::new(),
        left: Vec::new(),
        legend_choices: Vec::new(),
        set_off: Vec::new(),
        deaths: 0,
        choosing_copy: Vec::new(),
        randomized: false,
        active: P0,
        prevent_combat_damage_except: Vec::new(),
        damaged_by_life_gainers: Vec::new(),
        tokens: Vec::new(),
        life: [20, 20],
        pool: [BTreeMap::new(), BTreeMap::new()],
        hand: [Vec::new(), Vec::new()],
        graveyard: [Vec::new(), Vec::new()],
        exile: [Vec::new(), Vec::new()],
        library: [Vec::new(), Vec::new()],
    };
    // A land the caster could play, so that once the spell has resolved the
    // game loop has something to ask them: it passes priority on its own
    // for a player with nothing to do, and would play on into the next
    // turn after a spell that left the caster nothing.
    spell_in_hand(&mut state, registry, "Island", P0);
    world.hand[0].push("Island".to_string());
    // The opponent too, so that in their own turn they are asked in their
    // main phase as well, whatever they draw.
    spell_in_hand(&mut state, registry, "Island", P1);
    world.hand[1].push("Island".to_string());
    // And a creature card the caster cannot cast from this board, so that a
    // choice from the hand, or a discard that asks what was discarded, has
    // something to tell apart.
    spell_in_hand(&mut state, registry, "Grizzly Bears", P0);
    world.hand[0].push("Grizzly Bears".to_string());
    for p in [P0, P1] {
        for name in LIBRARY {
            stock_library_with(&mut state, registry, p, name, 1);
            world.library[p.0 as usize].push(name.to_string());
        }
    }
    world.refresh();
    (state, world)
}

// ---- generated boards ----
//
// The boards above are each written for what they test, and every card is
// cast on the few of them it reads. A card that goes wrong only on a board
// none of them is — its target holding counters, damaged, shielded, a
// token, another player's card, beside a permanent whose static ability
// changes it — passes there. So each card is also cast on boards drawn
// from a seed: any of the pool's permanents the reference reads whole on
// either side, each tapped or not, damaged, with counters, with a
// regeneration shield, the other player's card, or a token; any of the
// pool's cards in each graveyard; each player at any life total a spell
// here cannot take to nothing. The same seed draws the same board, so a
// failure names the seed it was found at and replays from it.

/// A seeded stream of numbers (SplitMix64): the same seed, the same
/// boards, on every machine.
struct Seeded(u64);

impl Seeded {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number below `n`.
    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(n).expect("small")).expect("small")
    }

    /// True `percent` times in a hundred.
    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
}

/// The permanents a generated board may hold: those whose every ability
/// the reference applies to a board they stand on without being cast or
/// entering. Their statics are applied as the board is observed
/// (`World::refresh`); a death trigger, and a watcher of deaths, triggers
/// as what dies dies ([`settle_triggers`]); an enters trigger did not fire
/// for a permanent put there.
///
/// Left out, each for a reason the reference does not yet carry to a
/// board it did not write: a watcher of casts
/// or entries; an upkeep or end
/// step trigger, and a creature that attacks each combat if able, which
/// the turn played on after a spell that lasts the turn reaches (the
/// reference plays the card's own, not the board's); an Aura or Equipment
/// (attached to what); a
/// double-faced card (which face); a card that enters as a copy (of
/// what); a static that
/// changes a cost, a token, an entry, a mill, who may be targeted or
/// which abilities may be activated; and a planeswalker.
///
/// A legendary permanent is one of them, and a board is not given two of
/// one name under one player: the legend rule would take one at once (CR
/// 704.5j), and what is left is another board.
fn board_vocabulary(cards: &[(Printed, Spec)]) -> Vec<(Printed, Spec)> {
    cards.iter()
        .filter(|(card, spec)| {
            let kind = card.has_type("Creature") || card.has_type("Artifact") || card.has_type("Enchantment") || card.has_type("Land");
            kind && !card.has_type("Planeswalker") && card.back.is_none()
                && !spec.enchants && !card.type_line.contains("Aura") && !card.type_line.contains("Equipment")
                && spec.on_cast.is_none() && spec.on_enter.is_none()
                && spec.upkeep.is_none() && spec.end_step.is_none() && !spec.combat.attacks_each_combat
                && spec.creature_spells_cost_less.is_none() && spec.zero_instead_for.is_none()
                && !spec.grants_flashback_to_your_graveyard && !spec.bans_a_chosen_name && !spec.may_enter_as_a_copy
                && spec.statics.iter().all(|s| matches!(s,
                    Static::Group { .. } | Static::PerEach { .. } | Static::IfYouControl { .. }
                    | Static::RestrictsItself { .. } | Static::AsLongAsItHas { .. }))
        })
        .cloned()
        .collect()
}

/// The ways a generated board's permanents differ from as printed.
#[derive(Clone, Copy)]
struct Wear {
    tapped: bool,
    /// Damage marked, short of lethal.
    damage: u32,
    plus: u32,
    minus: u32,
    shield: bool,
    /// Its owner the other player: a card borrowed (CR 108.3).
    borrowed: bool,
}

fn wear(rng: &mut Seeded) -> Wear {
    Wear {
        tapped: rng.chance(30),
        damage: if rng.chance(25) { 1 + u32::try_from(rng.below(3)).expect("small") } else { 0 },
        plus: if rng.chance(15) { 1 + u32::try_from(rng.below(2)).expect("small") } else { 0 },
        minus: if rng.chance(10) { 1 } else { 0 },
        shield: rng.chance(10),
        borrowed: rng.chance(10),
    }
}

/// Put `wear` on permanent `id`, on both sides, as far as it leaves the
/// permanent alive as the reference observes it: no -1/-1 counter beside a
/// +1/+1 (they would annihilate, CR 704.5q), toughness left above nothing
/// (704.5f) and damage short of it (704.5g); a creature alone takes damage,
/// counters and shields.
fn put_wear(state: &mut GameState, world: &mut World, id: ObjectId, w: Wear) {
    let creature = world.permanents[&id].is_creature();
    {
        let o = state.get_object_mut(id).expect("placed");
        o.tapped = w.tapped;
        let m = world.permanents.get_mut(&id).expect("placed");
        m.tapped = w.tapped;
        if w.borrowed {
            let other = if m.owner == P0 { P1 } else { P0 };
            o.owner = other;
            m.owner = other;
        }
        if !creature {
            return;
        }
        // A -1/-1 counter only where it leaves toughness above nothing as
        // printed; what the board's statics then do is settled at the end.
        let printed_toughness = m.toughness.unwrap_or(0);
        let (plus, minus) = if w.plus > 0 { (w.plus, 0) } else if i64::from(printed_toughness) > i64::from(w.minus) { (0, w.minus) } else { (0, 0) };
        if plus > 0 {
            o.counters.insert(CounterType::PlusOnePlusOne, plus);
            m.counters.0 += plus;
            let n = i32::try_from(plus).expect("small");
            m.power = m.power.map(|p| p + n);
            m.toughness = m.toughness.map(|t| t + n);
        }
        if minus > 0 {
            o.counters.insert(CounterType::MinusOneMinusOne, minus);
            m.counters.1 += minus;
            let n = i32::try_from(minus).expect("small");
            m.power = m.power.map(|p| p - n);
            m.toughness = m.toughness.map(|t| t - n);
        }
        if w.shield {
            o.regeneration_shields = 1;
            m.shields = 1;
        }
    }
    // Damage last, against the toughness the board gives it.
    world.refresh();
    let toughness = world.pt_of(&world.permanents[&id]).1;
    if w.damage > 0 && toughness.is_some_and(|t| i64::from(t) > i64::from(w.damage)) {
        state.get_object_mut(id).expect("placed").damage_marked = w.damage;
        world.permanents.get_mut(&id).expect("placed").damage = w.damage;
    }
}

/// A creature token for a generated board: any power from 0 and toughness
/// from 1 to 4, of one colour or none, one of a few subtypes or none, and
/// one keyword or none.
fn token_for(rng: &mut Seeded, state: &mut GameState, world: &mut World, controller: PlayerId) -> ObjectId {
    let power = i32::try_from(rng.below(5)).expect("small");
    let toughness = 1 + i32::try_from(rng.below(4)).expect("small");
    let colors: Vec<Color> = match rng.below(6) {
        0 => vec![],
        i => vec![Color::ALL[i - 1]],
    };
    let subtypes: Vec<String> = match rng.below(5) {
        0 => vec!["Spirit".to_string()],
        1 => vec!["Zombie".to_string()],
        2 => vec!["Wolf".to_string()],
        3 => vec!["Human".to_string()],
        _ => vec![],
    };
    let candidates: Vec<Keyword> = Keyword::ALL.into_iter().filter(|k| *k != Keyword::Flash).collect();
    let keywords: Vec<Keyword> = if rng.chance(40) { vec![candidates[rng.below(candidates.len())]] } else { vec![] };
    let id = state.create_object(CardId(0), controller, Zone::Battlefield, Some(power), Some(toughness));
    {
        let o = state.get_object_mut(id).expect("just made");
        o.is_token = true;
        o.summoning_sick = false;
        // As a token is named (CR 111.4): its subtypes and the word Token.
        o.name = if subtypes.is_empty() { "Token".to_string() } else { format!("{} Token", subtypes.join(" ")) };
        o.colors.clone_from(&colors);
        o.card_types = vec![CardType::Creature];
        o.subtypes.clone_from(&subtypes);
        o.keywords.clone_from(&keywords);
    }
    world.permanents.insert(id, creature_token((power, toughness), &colors, &subtypes, &keywords, controller));
    id
}

/// Board `seed`: the fixed board's hands and libraries (what the main
/// property's casts are read against: a land each player may play, a
/// creature card the caster cannot cast), and, drawn from the seed, up to
/// five permanents on each side from `vocabulary` or tokens, each worn as
/// [`wear`] draws, up to four cards from the pool in each graveyard, and
/// each player's life from 6 to 20.
fn generated_board(seed: u64, registry: &CardRegistry, cache: &BTreeMap<String, Printed>, vocabulary: &[(Printed, Spec)]) -> (GameState, World) {
    generated_board_watching(seed, registry, cache, vocabulary, false)
}

/// [`generated_board`], with no permanent whose text triggers on a death
/// when `watched` (the card cast on it is one, and is the board's one).
fn generated_board_watching(seed: u64, registry: &CardRegistry, cache: &BTreeMap<String, Printed>, vocabulary: &[(Printed, Spec)], watched: bool) -> (GameState, World) {
    let mut rng = Seeded(seed);
    let (mut state, mut world) = empty_board(registry);
    // At most one permanent whose text triggers on a death: two that each
    // trigger on every death make a board wipe a dozen triggers at once,
    // every order and every target of which both the engine and the
    // reference play out.
    let triggers_on_deaths = |s: &Spec| s.dies.is_some() || s.watch.is_some();
    let quiet: Vec<&(Printed, Spec)> = vocabulary.iter().filter(|(_, s)| !triggers_on_deaths(s)).collect();
    let mut watching = watched;
    for side in [P0, P1] {
        for _ in 0..rng.below(6) {
            let id = if rng.chance(20) {
                token_for(&mut rng, &mut state, &mut world, side)
            } else {
                let mut picked = &vocabulary[rng.below(vocabulary.len())];
                if watching && triggers_on_deaths(&picked.1) {
                    picked = quiet[rng.below(quiet.len())];
                }
                watching |= triggers_on_deaths(&picked.1);
                let (card, spec) = picked;
                // Not a second of a legendary permanent this player has.
                if card.type_line.contains("Legendary")
                    && world.permanents.values().any(|m| m.controller == side && m.name.as_deref() == Some(card.name.as_str()))
                {
                    continue;
                }
                let id = named_permanent(&mut state, registry, &card.name, side);
                world.permanents.insert(id, model_of(spec, card, side));
                id
            };
            let w = wear(&mut rng);
            put_wear(&mut state, &mut world, id, w);
        }
    }
    let mut pool: Vec<&str> = registry.all_names().into_iter().filter(|n| cache.contains_key(*n)).collect();
    pool.sort_unstable();
    for side in [P0, P1] {
        for _ in 0..rng.below(5) {
            let name = pool[rng.below(pool.len())];
            let id = card_in_graveyard(&mut state, registry, name, side);
            world.yard.insert(id, Model::printed(&cache[name], side));
            world.graveyard[side.0 as usize].push(name.to_string());
        }
        let life = 6 + i32::try_from(rng.below(15)).expect("small");
        state.players[side.0 as usize].life = life;
        world.life[side.0 as usize] = life;
    }
    // A board with a permanent that triggers on deaths holds at most four
    // creatures: a board wipe of more, each death a "may draw, then discard"
    // or a target to choose, is more ways to answer than either side plays
    // out. Those placed last go first.
    if watching {
        loop {
            let creatures: Vec<ObjectId> = world.permanents.iter().filter(|(_, m)| m.is_creature()).map(|(id, _)| *id).collect();
            if creatures.len() <= 4 {
                break;
            }
            let Some(&id) = creatures.iter().rev()
                .find(|id| !world.permanents[id].name.as_ref().and_then(|n| cache.get(n)).and_then(read_permanent).is_some_and(|s| triggers_on_deaths(&s)))
            else { break };
            world.permanents.remove(&id);
            state.objects.remove(&id);
        }
    }
    // What the board drew and could not keep: a creature whose power and
    // toughness are a count of what is not there, or that the board's
    // statics leave with no toughness, is taken off it again (from both
    // sides), until what is left stands.
    loop {
        world.refresh();
        let Some(id) = world.permanents.iter()
            .find(|(_, m)| m.is_creature() && world.pt_of(m).1.is_none_or(|t| t <= 0 || i64::from(t) <= i64::from(m.damage)))
            .map(|(id, _)| *id)
        else { break };
        world.permanents.remove(&id);
        state.objects.remove(&id);
    }
    (state, world)
}

/// The engine's state, observed the way [`World::observed`] observes the
/// reference.
fn observe(state: &GameState, registry: &CardRegistry) -> Observed {
    let name_of = |id: ObjectId| -> String {
        let obj = state.get_object(id).expect("a zone names an object that exists");
        registry.card_data(obj.card_id).map_or_else(|| obj.name.clone(), |d| d.name)
    };
    // By owner: a hand, a graveyard and a library are each a player's
    // own, and exile is one zone for everyone (CR 400.1), its cards told
    // apart here by whose they are.
    let zone = |zone: Zone| -> [Vec<String>; 2] {
        [P0, P1].map(|p| {
            let mut names: Vec<String> = state.objects.values()
                .filter(|o| o.zone == zone && o.owner == p)
                .map(|o| name_of(o.id))
                .collect();
            names.sort();
            names
        })
    };
    let mut battlefield: Vec<PermanentSeen> = state.objects.values()
        .filter(|o| o.zone == Zone::Battlefield)
        .map(|o| {
            let creature = state.is_creature(o.id, registry);
            let mut keywords: Vec<&'static str> = Keyword::ALL.into_iter()
                .filter(|k| state.has_keyword(o.id, *k, registry))
                .map(|k| k.label())
                .collect();
            keywords.sort_unstable();
            let mut colors: Vec<char> = state.colors_of(o.id, registry).into_iter().map(color_letter).collect();
            colors.sort_unstable();
            let mut subtypes = state.subtypes_of(o.id, registry);
            subtypes.sort();
            PermanentSeen {
                // The active face's name (CR 712.6).
                name: if o.is_token { None } else { Some(state.name_of(o.id, registry)) },
                controller: o.controller.0,
                power: if creature { state.effective_power(o.id, registry) } else { None },
                toughness: if creature { state.effective_toughness(o.id, registry) } else { None },
                damage: o.damage_marked,
                tapped: o.tapped,
                keywords,
                colors,
                subtypes,
                counters: (
                    o.counters.get(&CounterType::PlusOnePlusOne).copied().unwrap_or(0),
                    o.counters.get(&CounterType::MinusOneMinusOne).copied().unwrap_or(0),
                ),
                named_counters: o.counters.iter()
                    .filter(|(t, n)| !matches!(t, CounterType::PlusOnePlusOne | CounterType::MinusOneMinusOne) && **n > 0)
                    .map(|(t, n)| (t.label().to_string(), *n))
                    .collect(),
                regeneration_shields: o.regeneration_shields,
                attached_to: o.attached_to
                    .map(|host| if state.get_object(host).is_some_and(|h| h.is_token) { "a token".to_string() } else { state.name_of(host, registry) })
                    .or_else(|| o.attached_to_player.map(|p| format!("player {}", p.0))),
                may_block: creature && mtg_engine::combat::can_block_at_all(state, o.id, registry),
                must_attack: creature && state.must_attack(o.id, registry),
                combat_damage_prevented: creature && {
                    let at = mtg_engine::damage::PendingDamage {
                        source: o.id,
                        target: mtg_engine::events::DamageTarget::Player(PlayerId(1 - o.controller.0)),
                        amount: 1,
                        kind: mtg_engine::damage::DamageKind::Combat,
                        applied: Vec::new(),
                        settled: false,
                        instead: None,
                    };
                    mtg_engine::damage::applicable_effects(state, &at, registry).iter()
                        .any(|e| matches!(e, mtg_engine::damage::DamageEffect::PreventAll(_)))
                },
            }
        })
        .collect();
    battlefield.sort();
    Observed {
        life: [state.players[0].life, state.players[1].life],
        pool: [P0, P1].map(|p| state.players[p.0 as usize].mana_pool.mana.iter().filter(|(_, n)| **n > 0).map(|(t, n)| (*t, *n)).collect()),
        hand: zone(Zone::Hand),
        graveyard: zone(Zone::Graveyard),
        exile: zone(Zone::Exile),
        library: [P0, P1].map(|p| state.players[p.0 as usize].library_order.iter().map(|&id| name_of(id)).collect()),
        battlefield,
    }
}

/// What differs between the engine's game and the text's, field by field:
/// the zones that disagree, and the permanents only one side has.
fn differences(engine: &Observed, text: &Observed) -> String {
    let mut out = Vec::new();
    if engine.life != text.life {
        out.push(format!("life: engine {:?}, the text {:?}", engine.life, text.life));
    }
    if engine.pool != text.pool {
        out.push(format!("mana pool: engine {:?}, the text {:?}", engine.pool, text.pool));
    }
    for (what, e, t) in [
        ("hand", &engine.hand, &text.hand),
        ("graveyard", &engine.graveyard, &text.graveyard),
        ("exile", &engine.exile, &text.exile),
        ("library", &engine.library, &text.library),
    ] {
        if e != t {
            out.push(format!("{what}: engine {e:?}, the text {t:?}"));
        }
    }
    let only = |a: &[PermanentSeen], b: &[PermanentSeen]| -> Vec<String> {
        let mut rest = b.to_vec();
        a.iter()
            .filter(|p| match rest.iter().position(|q| q == *p) {
                Some(i) => { rest.remove(i); false }
                None => true,
            })
            .map(|p| format!("{p:?}"))
            .collect()
    };
    let e = only(&engine.battlefield, &text.battlefield);
    let t = only(&text.battlefield, &engine.battlefield);
    if !e.is_empty() || !t.is_empty() {
        out.push(format!("battlefield: only the engine has\n        {}\n      only the text has\n        {}",
            e.join("\n        "), t.join("\n        ")));
    }
    out.join("\n      ")
}

// ---- the reference semantics ----

/// Every target a slot accepts on `world`, for a spell `caster` casts. No
/// permanent on the board has hexproof, shroud or protection, so "can be
/// targeted" is "matches the words" (CR 115.1, 702.11, 702.16); a player
/// is not a target of their opponent's while a permanent they control
/// gives them hexproof (702.11c).
fn candidates(slot: &Slot, world: &World, caster: PlayerId) -> Vec<Target> {
    let hexproof = |p: PlayerId| p != caster
        && world.permanents.values().any(|m| m.controller == p && m.statics.contains(&Static::YouHaveHexproof));
    let players = |which: &dyn Fn(PlayerId) -> bool| -> Vec<Target> {
        [P0, P1].into_iter().filter(|p| which(*p) && !hexproof(*p)).map(Target::Player).collect()
    };
    // Protection from what the source is: not a target of it (CR
    // 702.16b). A spell here is of no creature type; an ability's source
    // is the permanent it is read for.
    let source = world.source.and_then(|s| world.permanents.get(&s));
    let shielded = |m: &Model| source.is_some_and(|src| protected(m, src));
    // Hexproof: not a target of what its controller's opponents control,
    // whatever the slot (CR 702.11b).
    let hexed = |m: &Model| has(m, Keyword::Hexproof) && m.controller != caster;
    let creatures = || world.permanents.iter()
        .filter(|(_, m)| m.is_creature() && !shielded(m) && !hexed(m))
        .map(|(id, _)| Target::Object(*id))
        .collect::<Vec<_>>();
    let planeswalkers = || world.permanents.iter()
        .filter(|(_, m)| m.types.iter().any(|t| t == "planeswalker") && !shielded(m) && !hexed(m))
        .map(|(id, _)| Target::Object(*id))
        .collect::<Vec<_>>();
    // "Any target" is a creature, a player or a planeswalker (CR 115.4).
    let mut out = match slot {
        Slot::Any => [creatures(), planeswalkers(), players(&|_| true)].concat(),
        Slot::PlayerOrPlaneswalker => [planeswalkers(), players(&|_| true)].concat(),
        Slot::Player => players(&|_| true),
        Slot::Opponent => players(&|p| p != caster),
        // Hexproof: not a target of what its controller's opponents
        // control (CR 702.11b).
        Slot::Permanent(f) | Slot::UpTo { filter: f, .. } => world.permanents.iter()
            .filter(|(id, m)| m.matches(f, caster)
                && !hexed(m)
                && !shielded(m)
                && !(f.0.iter().all(|c| c.other) && world.source == Some(**id)))
            .map(|(id, _)| Target::Object(*id))
            .collect(),
        Slot::This => world.source.into_iter().map(Target::Object).collect(),
        // No planeswalker is on the board, so "that player or a
        // planeswalker that player controls" is the player.
        Slot::EnchantedCreature => world.source.and_then(|s| world.permanents.get(&s))
            .and_then(|m| match m.attached { Some(Target::Object(id)) => Some(Target::Object(id)), _ => None })
            .into_iter()
            .collect(),
        Slot::EnchantedPlayer { .. } => world.source.and_then(|s| world.permanents.get(&s))
            .and_then(|m| match m.attached { Some(Target::Player(p)) => Some(Target::Player(p)), _ => None })
            .into_iter()
            .collect(),
        Slot::Spell(f) => world.stack.iter()
            .filter(|(_, m, _)| m.matches(f, caster))
            .map(|(id, _, _)| Target::Object(*id))
            .collect(),
        Slot::GraveyardCard { filter, yours } => world.yard.iter()
            .filter(|(_, m)| !*yours || m.owner == caster)
            .filter(|(_, m)| filter.as_ref().is_none_or(|f| m.matches(f, caster)))
            .map(|(id, _)| Target::Object(*id))
            .collect(),
        // Only after its player's slot, which `target_sets` reads them by.
        Slot::UpToFromThatPlayersGraveyard { .. } => panic!("cards of a target player's graveyard, read with that player"),
        Slot::ExiledCard { flashback, yours } => world.exiled.iter()
            .filter(|(_, m)| !*yours || m.owner == caster)
            .filter(|(_, m)| !*flashback || m.name.as_ref().is_some_and(|n| cached_oracle()[n].oracle_text.lines().any(|l| l.starts_with("Flashback "))))
            .map(|(id, _)| Target::Object(*id))
            .collect(),
    };
    out.sort_by_key(target_key);
    out
}

fn target_key(t: &Target) -> (u8, u64) {
    match t {
        Target::Object(id) => (0, id.0),
        Target::Player(p) => (1, u64::from(p.0)),
        other => panic!("a cast names an object or a player, not {other:?}"),
    }
}

/// Every set of at most `n` of `options`, each in `options`' order.
fn subsets(options: &[Target], n: usize) -> Vec<Vec<Target>> {
    let mut out = vec![Vec::new()];
    for t in options {
        let grown: Vec<Vec<Target>> = out.iter()
            .filter(|s| s.len() < n)
            .map(|s| [s.clone(), vec![t.clone()]].concat())
            .collect();
        out.extend(grown);
    }
    out
}

/// Every set of targets the text allows: one from each slot, the same
/// object at most once per slot (CR 115.3) and allowed across slots,
/// which is what the spells here would need (none shares a candidate
/// between slots). An "up to N" slot is any set of at most N.
/// Every order of `0..n`.
/// Every order of `keys`' indices, one for each order of the keys
/// themselves: indices whose keys are equal are not told apart.
fn distinct_orders(keys: &[String]) -> Vec<Vec<usize>> {
    fn go(keys: &[String], used: &mut Vec<bool>, at: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
        if at.len() == keys.len() {
            out.push(at.clone());
            return;
        }
        let mut tried: BTreeSet<&str> = BTreeSet::new();
        for i in 0..keys.len() {
            if used[i] || !tried.insert(keys[i].as_str()) {
                continue;
            }
            used[i] = true;
            at.push(i);
            go(keys, used, at, out);
            at.pop();
            used[i] = false;
        }
    }
    let mut out = Vec::new();
    go(keys, &mut vec![false; keys.len()], &mut Vec::new(), &mut out);
    out
}

fn permutations(n: usize) -> Vec<Vec<usize>> {
    if n == 0 {
        return vec![Vec::new()];
    }
    permutations(n - 1).into_iter()
        .flat_map(|p| (0..n).map(move |at| {
            let mut q = p.clone();
            q.insert(at, n - 1);
            q
        }))
        .collect()
}

fn target_sets(spec: &Spec, world: &World, caster: PlayerId) -> Vec<Vec<Target>> {
    if !spec.modes.is_empty() {
        let mut sets: Vec<Vec<Target>> = spec.modes.iter().flat_map(|m| target_sets(m, world, caster)).collect();
        sets.sort_by_key(|s| s.iter().map(target_key).collect::<Vec<_>>());
        return sets;
    }
    // "Target player ... up to three target cards from their graveyard":
    // each player, and each set of their cards after them.
    if let [Slot::Player, Slot::UpToFromThatPlayersGraveyard { n }] = spec.slots.as_slice() {
        let mut sets = Vec::new();
        for player in candidates(&Slot::Player, world, caster) {
            let Target::Player(p) = player else { unreachable!() };
            let mut cards: Vec<Target> = world.yard.iter().filter(|(_, m)| m.owner == p).map(|(id, _)| Target::Object(*id)).collect();
            cards.sort_by_key(target_key);
            for set in subsets(&cards, *n) {
                sets.push([vec![player.clone()], set].concat());
            }
        }
        sets.sort_by_key(|s| s.iter().map(target_key).collect::<Vec<_>>());
        return sets;
    }
    // "Two target Zombie cards": one word "target", so two different cards
    // (CR 601.2c), a set, here in order.
    if spec.slots.len() == 2 && spec.slots[0] == spec.slots[1] && matches!(spec.slots[0], Slot::GraveyardCard { .. }) {
        let options = candidates(&spec.slots[0], world, caster);
        let mut sets = Vec::new();
        for (i, a) in options.iter().enumerate() {
            for b in &options[i + 1..] {
                sets.push(vec![a.clone(), b.clone()]);
            }
        }
        return sets;
    }
    if let [Slot::UpTo { n, .. }] = spec.slots.as_slice() {
        let mut sets = subsets(&candidates(&spec.slots[0], world, caster), *n);
        sets.sort_by_key(|s| s.iter().map(target_key).collect::<Vec<_>>());
        return sets;
    }
    assert!(!spec.slots.iter().any(|s| matches!(s, Slot::UpTo { .. })), "an up-to slot is a card's only slot here");
    let mut sets: Vec<Vec<Target>> = vec![Vec::new()];
    for slot in &spec.slots {
        let options = candidates(slot, world, caster);
        sets = sets.into_iter()
            .flat_map(|set| options.iter().map(move |t| {
                let mut s = set.clone();
                s.push(t.clone());
                s
            }))
            .collect();
    }
    sets
}

/// A token copy of `m` under `controller`: its copiable values, the
/// characteristics of the face it shows and the text behind them (CR
/// 707.2), and none of its counters, damage, tapping, attachments or
/// effects. A token's name is not observed.
/// Whether a copy of `m` enters tapped: when what it copies has "enters
/// tapped", which is part of the copiable text and applies to the copy as
/// it enters (CR 707.2, 614.12).
fn copy_enters_tapped(m: &Model) -> bool {
    m.name.as_ref().or(m.token_name.as_ref())
        .and_then(|n| cached_oracle().get(n))
        .and_then(read_permanent)
        .is_some_and(|s| s.enters_tapped)
}

/// The counters a copy of `m` entering under `controller` enters with
/// (CR 707.2, 614.1c): those the text it copies has it enter with, a
/// morbid's among them (an Evil Twin copying a Festerhide Boar after a
/// creature died), and what else gives an entering creature counters (a
/// Dearly Departed in its controller's graveyard, to a copy of a Human
/// token too). Its X is 0, as it was not cast as the card it copies (CR
/// 107.3, 707.2).
fn copy_entry_counters(m: &Model, world: &World, controller: PlayerId, copy: &mut Model) {
    // A copy of a token that has no text of its own still enters with what
    // else gives it counters.
    let spec = m.name.as_ref().or(m.token_name.as_ref()).and_then(|n| cached_oracle().get(n)).and_then(read_permanent).unwrap_or_default();
    entry_counters(&Spec { enters_with_x_counters: false, ..spec }, world, controller, copy);
}

fn copy_of(m: &Model, controller: PlayerId) -> Model {
    let net = i32::try_from(m.counters.0).expect("a few") - i32::try_from(m.counters.1).expect("a few");
    Model {
        name: None,
        token_name: m.name.clone().or_else(|| m.token_name.clone()),
        printed_as: None,
        owner: controller,
        controller,
        power: m.power.map(|p| p - net),
        toughness: m.toughness.map(|t| t - net),
        damage: 0,
        tapped: false,
        counters: (0, 0),
        named_counters: BTreeMap::new(),
        attached: None,
        deathtouched: false,
        sick: false,
        granted: Vec::new(),
        boost: (0, 0),
        restricted: Vec::new(),
        shields: 0,
        temp: (0, 0),
        temp_keywords: Vec::new(),
        temp_lost: Vec::new(),
        temp_protection_from_non: Vec::new(),
        granted_not_blocked_by: Vec::new(),
        defined_power: None,
        temp_restricted: Vec::new(),
        stolen_from: None,
        held_while: None,
        attacking: false,
        attacks: None,
        exile_at_end_of_combat: false,
        out_of_combat: false,
        ..m.clone()
    }
}

/// A creature token with the characteristics its text gives it (CR 111.3).
fn creature_token((power, toughness): (i32, i32), colors: &[Color], subtypes: &[String], keywords: &[Keyword], controller: PlayerId) -> Model {
    Model {
        name: None,
        token_name: Some(format!("{} Token", subtypes.join(" ")).trim_start().to_string()),
        printed_as: None,
        owner: controller,
        controller,
        types: vec!["creature".to_string()],
        subtypes: subtypes.to_vec(),
        colors: colors.to_vec(),
        keywords: keywords.to_vec(),
        power: Some(power),
        toughness: Some(toughness),
        damage: 0,
        tapped: false,
        counters: (0, 0),
        named_counters: BTreeMap::new(),
        counts_creatures: false,
        attached: None,
        other_face: None,
        transformed: false,
        deathtouched: false,
        sick: false,
        counts_creature_cards: false,
        counts_hand: false,
        counts_counters_on: None,
        combat: CombatText::default(),
        statics: Vec::new(),
        granted: Vec::new(),
        boost: (0, 0),
        restricted: Vec::new(),
        shields: 0,
        temp: (0, 0),
        temp_keywords: Vec::new(),
        temp_lost: Vec::new(),
        temp_protection_from_non: Vec::new(),
        granted_not_blocked_by: Vec::new(),
        defined_power: None,
        temp_restricted: Vec::new(),
        stolen_from: None,
        held_while: None,
        attacking: false,
        attacks: None,
        exile_at_end_of_combat: false,
        out_of_combat: false,
    }
}

/// An "until end of turn" change to `m` (CR 611.2a, 613.4c).
fn until_end_of_turn(m: &mut Model, (power, toughness): (i32, i32), gains: &[Keyword]) {
    m.temp.0 += power;
    m.temp.1 += toughness;
    m.temp_keywords.extend(gains);
}

/// `n` damage dealt to `m`, or none: a creature whose text prevents it
/// loses a +1/+1 counter instead, if it has one (Unbreathing Horde, CR
/// 615.1). Whether damage was dealt, which deathtouch and lifelink read.
fn deal(m: &mut Model, n: u32) -> bool {
    if n == 0 {
        return false;
    }
    // Damage to a planeswalker removes that many loyalty counters, and is
    // marked on nothing (CR 120.3c).
    if m.types.iter().any(|t| t == "planeswalker") {
        let loyalty = m.named_counters.entry("loyalty".to_string()).or_insert(0);
        *loyalty = loyalty.saturating_sub(n);
        return false;
    }
    if m.statics.contains(&Static::DamageRemovesACounterInstead) {
        if m.counters.0 > 0 {
            m.counters.0 -= 1;
            change(m, -1, -1);
        }
        return false;
    }
    m.damage += n;
    true
}

/// A creature's power, toughness and counters changed by `by` (CR 613.4).
fn change(m: &mut Model, power: i32, toughness: i32) {
    m.power = m.power.map(|p| p + power);
    m.toughness = m.toughness.map(|t| t + toughness);
}

/// What `spec`'s effects do to `world` with `targets`, in order (CR
/// 608.2c), before state-based actions.
fn apply(spec: &Spec, world: &World, targets: &[Target], caster: PlayerId) -> World {
    // A modal spell resolves as the mode its targets were chosen for.
    if !spec.modes.is_empty() {
        let mode = spec.modes.iter().find(|m| m.slots.len() == targets.len()).expect("a mode of that many targets");
        return apply(mode, world, targets, caster);
    }
    let mut w = world.clone();
    let c = caster.0 as usize;
    // An "up to" slot's targets are the whole list; any other slot is one.
    let objects = |slot: usize| -> Vec<ObjectId> {
        let ts: &[Target] = if matches!(spec.slots[slot], Slot::UpTo { .. }) { targets } else { &targets[slot..=slot] };
        ts.iter().filter_map(|t| match t { Target::Object(id) => Some(*id), _ => None }).collect()
    };
    let object = |slot: usize| objects(slot).first().copied();
    let player = |slot: usize| match &targets[slot] {
        Target::Player(p) => Some(p.0 as usize),
        _ => None,
    };
    let mut destroyed = 0;
    for (i, effect) in spec.effects.iter().enumerate() {
        match effect {
            Effect::Damage { amount, slot } => {
                let amount = match spec.morbid {
                    Some((which, instead)) if which == i && world.a_creature_died => instead,
                    _ => *amount,
                };
                if let Some(id) = object(*slot) {
                    deal(w.permanents.get_mut(&id).expect("a target on the board"), amount);
                } else if let Some(p) = player(*slot) {
                    w.life[p] -= amount as i32;
                }
            }
            Effect::DamageEach { amount, filter } => {
                for m in w.permanents.values_mut().chain(w.tokens.iter_mut()) {
                    if m.matches(filter, caster) {
                        deal(m, *amount);
                    }
                }
            }
            Effect::Pump { slot, power, toughness, gains } => {
                if let Some(m) = object(*slot).and_then(|id| w.permanents.get_mut(&id)) {
                    until_end_of_turn(m, (*power, *toughness), gains);
                }
            }
            Effect::LoseAndGain { slot, loses, gains } => {
                if let Some(m) = object(*slot).and_then(|id| w.permanents.get_mut(&id)) {
                    m.temp_keywords.extend(gains);
                    m.temp_lost.extend(loses);
                }
            }
            Effect::PumpEach { filter, power, toughness, gains } => {
                for m in w.permanents.values_mut().chain(w.tokens.iter_mut()) {
                    if m.is_creature() && m.matches(filter, caster) {
                        until_end_of_turn(m, (*power, *toughness), gains);
                    }
                }
            }
            Effect::PlusCounters { slot, n } => {
                for id in objects(*slot) {
                    if let Some(m) = w.permanents.get_mut(&id) {
                        let n = i32::try_from(*n).expect("a few");
                        change(m, n, n);
                        m.counters.0 += n as u32;
                    }
                }
            }
            Effect::Fight { a, b } => {
                // Each deals damage equal to its power to the other, at
                // once; a creature with lifelink gains its controller that
                // much, and one with deathtouch makes it lethal (CR
                // 701.14a, 702.15b, 702.2b). One that is gone and neither
                // fights (701.14b).
                let (Some(ia), Some(ib)) = (object(*a), object(*b)) else { continue };
                let (Some(ma), Some(mb)) = (w.permanents.get(&ia).cloned(), w.permanents.get(&ib).cloned()) else { continue };
                let (pa, pb) = (w.pt_of(&ma).0, w.pt_of(&mb).0);
                let dealt = |p: Option<i32>| u32::try_from(p.unwrap_or(0).max(0)).expect("non-negative");
                // Damage a creature has protection from is prevented, and
                // so not dealt (CR 702.16e); damage dealt is remembered by
                // a source whose text gains life when what it damaged dies
                // (Abattoir Ghoul), as in combat.
                let mut gave = [false, false];
                for (k, (to, from_id, from, p)) in [(ib, ia, &ma, pa), (ia, ib, &mb, pb)].into_iter().enumerate() {
                    let m = w.permanents.get_mut(&to).expect("on the board");
                    if protected(m, from) {
                        continue;
                    }
                    gave[k] = true;
                    let took = deal(m, dealt(p));
                    m.deathtouched |= has(from, Keyword::Deathtouch) && took;
                    if took && from.combat.gains_life_when_what_it_damaged_dies {
                        w.damaged_by_life_gainers.push((to, from_id));
                    }
                }
                for (k, (m, p)) in [(&ma, pa), (&mb, pb)].into_iter().enumerate() {
                    if gave[k] && has(m, Keyword::Lifelink) {
                        w.life[m.controller.0 as usize] += dealt(p) as i32;
                    }
                }
            }
            Effect::Destroy { slot } => {
                if let Some(id) = object(*slot) {
                    w.destroy(id);
                }
            }
            Effect::ProtectionFromNonUntilEndOfTurn { filter, subtype } => {
                for m in w.permanents.values_mut().chain(w.tokens.iter_mut()) {
                    if m.is_creature() && m.matches(filter, caster) {
                        m.temp_protection_from_non.push(subtype.clone());
                    }
                }
            }
            Effect::ShuffleIntoLibrary { player: slot } => {
                if let Some(p) = player(*slot) {
                    for t in &targets[*slot + 1..] {
                        if let Target::Object(id) = t {
                            if w.yard.get(id).is_some_and(|m| m.owner.0 as usize == p) {
                                let card = w.leave_yard(*id).expect("in the graveyard");
                                w.library[p].push(card.name.expect("a card has a name"));
                            }
                        }
                    }
                    w.shuffled[p] = true;
                }
            }
            Effect::GrantFlashback { .. } => {}
            // It may enter more than one way, which one world cannot hold.
            Effect::TokenCopyOfTheExiledCard => unreachable!("entered each way it can by every_copy_of_an_exiled_card_is_what_its_text_says"),
            Effect::ReturnAllCreatureCardsAsBlackZombies => {
                let returned: Vec<ObjectId> = w.yard.iter().filter(|(_, m)| m.is_creature()).map(|(id, _)| *id).collect();
                for id in returned {
                    let card = w.leave_yard(id).expect("in a graveyard");
                    let printed = &cached_oracle()[card.name.as_deref().expect("a card")];
                    let read = read_creature(printed).ok();
                    let mut m = read.as_ref().map_or_else(|| Model::printed(printed, caster), |spec| model_of(spec, printed, caster));
                    // A copy of the creature chosen, which was on the
                    // battlefield before any of these came back.
                    if let (true, Some(c)) = (read.as_ref().is_some_and(|s| s.may_enter_as_a_copy), world.chosen.first().and_then(|c| world.permanents.get(c))) {
                        m = Model { name: c.name.clone().or_else(|| c.token_name.clone()), ..copy_of(c, caster) };
                    }
                    m.controller = caster;
                    if !m.colors.contains(&Color::Black) {
                        m.colors.push(Color::Black);
                    }
                    if !m.subtypes.iter().any(|t| t == "Zombie") {
                        m.subtypes.push("Zombie".to_string());
                    }
                    let m = w.entering(m);
                    w.permanents.insert(id, m);
                    w.arrived(id);
                }
            }
            Effect::ShuffleIntoLibraryRevealUntilNamed => unreachable!("each place it lands played by every_shuffle_and_reveal_is_what_its_text_says"),
            Effect::TokenCopy { slot } => {
                if let Some(m) = object(*slot).and_then(|id| w.permanents.get(&id)).cloned() {
                    for _ in 0..w.tokens_per_token(caster) {
                        // Under an id of the reference's own, so that what
                        // its enters trigger targets may be it (CR 707.2).
                        let mut copy = Model { tapped: copy_enters_tapped(&m), ..copy_of(&m, caster) };
                        copy_entry_counters(&m, &w, caster, &mut copy);
                        let t = w.entering(copy);
                        let id = w.fresh_id();
                        w.permanents.insert(id, t);
                        w.arrived(id);
                    }
                }
            }
            Effect::DestroyCursesAttachedToYou => {
                let doomed: Vec<ObjectId> = w.permanents.iter()
                    .filter(|(_, m)| m.subtypes.iter().any(|t| t == "Curse") && m.attached == Some(Target::Player(caster)))
                    .map(|(id, _)| *id)
                    .collect();
                for id in doomed {
                    w.destroy(id);
                }
            }
            Effect::DestroyAll { filter } => {
                // At once (CR 608.2f): what is destroyed is decided on the
                // board as it stood.
                let doomed: Vec<ObjectId> = w.permanents.iter()
                    .filter(|(_, m)| m.matches(filter, caster))
                    .map(|(id, _)| *id)
                    .collect();
                destroyed = doomed.into_iter().filter(|id| w.destroy(*id)).count();
            }
            Effect::GainControl { slot, until_end_of_turn } => {
                // "For as long as you control ~": with ~ gone, or another's,
                // by the time it resolves, the duration is already over and
                // nothing is gained (CR 611.2b), as Olivia Voldaren's ruling
                // says.
                let lasts = *until_end_of_turn
                    || w.source.and_then(|s| w.permanents.get(&s)).is_some_and(|src| src.controller == caster);
                let source = w.source;
                if let Some(m) = object(*slot).and_then(|id| w.permanents.get_mut(&id)).filter(|_| lasts) {
                    if m.controller != caster {
                        if *until_end_of_turn {
                            m.stolen_from = Some(m.controller);
                        } else if let Some(source) = source {
                            m.held_while = Some((source, m.controller));
                        }
                        m.controller = caster;
                    }
                }
            }
            Effect::BecomesSubtype { slot, subtype } => {
                if let Some(m) = object(*slot).and_then(|id| w.permanents.get_mut(&id)) {
                    if !m.subtypes.contains(subtype) {
                        m.subtypes.push(subtype.clone());
                    }
                }
            }
            Effect::PlusCountersIfSubtype { slot, n, subtype, n_if } => {
                if let Some(m) = object(*slot).and_then(|id| w.permanents.get_mut(&id)) {
                    let k = i32::try_from(if m.subtypes.contains(subtype) { *n_if } else { *n }).expect("a few");
                    change(m, k, k);
                    m.counters.0 += k as u32;
                }
            }
            Effect::PumpPerCount { slot, power, toughness, filter } => {
                let k = i32::try_from(w.permanents.values().chain(&w.tokens).filter(|m| m.matches(filter, caster)).count()).expect("a few");
                if let Some(m) = object(*slot).and_then(|id| w.permanents.get_mut(&id)) {
                    until_end_of_turn(m, (power * k, toughness * k), &[]);
                }
            }
            Effect::AddMana(mana) => {
                for (t, n) in mana {
                    *w.pool[c].entry(*t).or_insert(0) += n;
                }
            }
            Effect::ExileWithSameName { slot } => {
                // A token has a name too (CR 111.4), and is exiled with
                // what shares it.
                let named = |m: &Model| m.name.clone().or_else(|| m.token_name.clone());
                if let Some(name) = object(*slot).and_then(|id| w.permanents.get(&id)).and_then(named) {
                    let doomed: Vec<ObjectId> = w.permanents.iter()
                        .filter(|(_, m)| m.is_creature() && named(m).as_ref() == Some(&name))
                        .map(|(id, _)| *id)
                        .collect();
                    for id in doomed {
                        w.leave(id, Dest::Exile);
                    }
                }
            }
            Effect::PlayerExilesFromGraveyard { .. } => {
                for id in &world.chosen {
                    if let Some(card) = w.leave_yard(*id) {
                        w.exile[card.owner.0 as usize].push(card.name.clone().expect("a card"));
                        w.cost_exiled.push(card);
                    }
                }
            }
            Effect::GainLifeIfExiledCreature { n } => {
                if w.cost_exiled.last().is_some_and(Model::is_creature) {
                    w.life[c] += n;
                }
            }
            Effect::PlayerDiscards { slot, n } => {
                if let Some(p) = player(*slot) {
                    assert!(w.hand[p].len() <= *n, "the reference discards a whole hand, not a choice from it");
                    let hand = std::mem::take(&mut w.hand[p]);
                    w.graveyard[p].extend(hand);
                }
            }
            Effect::BottomCardToGraveyard { slot } => {
                if let Some(p) = player(*slot) {
                    if let Some(card) = w.library[p].pop() {
                        w.graveyard[p].push(card);
                    }
                }
            }
            Effect::TokenIfCreatureCard(token) => {
                // "If it's a creature card": the card the effect before it put
                // into its owner's graveyard, from the bottom of the library.
                let Some(Effect::BottomCardToGraveyard { slot }) = i.checked_sub(1).map(|j| &spec.effects[j]) else {
                    panic!("read only after a card put into a graveyard");
                };
                let creature = player(*slot).and_then(|p| world.library[p].last())
                    .is_some_and(|n| cached_oracle().get(n).is_some_and(|c| c.has_type("Creature")));
                if creature {
                    w = apply(&Spec { effects: vec![(**token).clone()], slots: spec.slots.clone(), ..Spec::default() }, &w, targets, caster);
                }
            }
            Effect::ExchangeLifeWithToughness { slot } => {
                // A creature gone has no toughness to exchange, and nothing
                // is exchanged (CR 608.2b, 701.12a).
                if let Some(id) = object(*slot).filter(|id| w.permanents.contains_key(id)) {
                    let t = w.pt_of(&w.permanents[&id]).1.unwrap_or(0);
                    let life = w.life[c];
                    let m = w.permanents.get_mut(&id).expect("the source");
                    // Its toughness is set to the life total (CR 613.4b),
                    // and what changes a toughness applies after that: its
                    // counters, which the model keeps counted in, and what
                    // the board gives it, which is added as it is read.
                    // "Any toughness-modifying effects, counters, Auras, or
                    // Equipment will apply after its toughness is set to
                    // your former life total": a 2/15 under Lunarch Mantle
                    // at 7 life becomes a 2/9, the life 15 (the card's
                    // ruling, 2018-03-16).
                    let counters = i32::try_from(m.counters.0).expect("a few") - i32::try_from(m.counters.1).expect("a few");
                    m.toughness = Some(life + counters);
                    w.life[c] = t;
                }
            }
            Effect::IfDiscardedCreature(then) => {
                if world.discarded.iter().any(|n| cached_oracle().get(n).is_some_and(|c| c.has_type("Creature"))) {
                    w = apply(then, &w, targets, caster);
                }
            }
            Effect::DiscardAtRandom { .. } | Effect::Discard { .. } => {
                for name in &world.discarded {
                    let at = w.hand[c].iter().position(|h| h == name).expect("a card in hand");
                    let card = w.hand[c].remove(at);
                    w.graveyard[c].push(card);
                }
            }
            Effect::SearchForCurseAttachedTo { player: slot } => {
                if let (Some((name, _)), Some(p)) = (&world.found, player(*slot)) {
                    let at = w.library[c].iter().position(|n| n == name).expect("a card the search can find");
                    w.library[c].remove(at);
                    let printed = &cached_oracle()[name];
                    let curse = read_enchantment(printed).expect("a Curse the grammar reads");
                    // Its place in the reference: no id the engine gives out.
                    let id = ObjectId(u64::MAX - 1);
                    w.permanents.insert(id, Model { attached: Some(Target::Player(PlayerId(u8::try_from(p).expect("a player")))), ..model_of(&curse, printed, caster) });
                }
                w.shuffled[c] = true;
            }
            Effect::SearchForBasicLand { of, .. } => {
                let p = searcher(world, targets, *of, caster);
                if let Some((name, onto_battlefield)) = &world.found {
                    let at = w.library[p.0 as usize].iter().position(|n| n == name).expect("a card the search can find");
                    w.library[p.0 as usize].remove(at);
                    if *onto_battlefield {
                        w.tokens.push(basic_land(name, p));
                    } else {
                        w.hand[p.0 as usize].push(name.clone());
                    }
                }
                w.shuffled[p.0 as usize] = true;
            }
            Effect::ExileItFromGraveyard => {
                if let Some(card) = w.source.and_then(|id| w.leave_yard(id)) {
                    w.exile[card.owner.0 as usize].push(card.name.expect("a card"));
                }
            }
            Effect::ReturnAtRandom { to_battlefield, .. } => {
                // Each enters as the graveyard stood before any of them
                // left it, all of them returning at once.
                let before = w.clone();
                for id in &world.chosen {
                    let Some(card) = w.leave_yard(*id) else { continue };
                    if *to_battlefield {
                        // A new object under its owner's control (CR 110.2).
                        let m = arriving(&before, card.name.as_deref().expect("a card"), card.owner, card.owner);
                        let chooses = still_chooses_copy(card.name.as_deref().expect("a card"), &m);
                        w.permanents.insert(*id, m);
                        w.arrived(*id);
                        if chooses {
                            w.choosing_copy.push(*id);
                        }
                    } else {
                        w.hand[card.owner.0 as usize].push(card.name.expect("a card"));
                    }
                }
            }
            Effect::SacrificeOfTheirChoice { .. } => {
                if let Some(&victim) = world.chosen.first() {
                    w.refresh();
                    w.cost_sacrificed = w.as_it_last_was(victim);
                    w.leave(victim, Dest::Graveyard);
                    w.a_creature_died = true;
                }
            }
            Effect::SacrificeACreature => match w.sacrificed {
                Some(Src::Permanent(victim)) => {
                    w.leave(victim, Dest::Graveyard);
                    w.a_creature_died = true;
                }
                Some(Src::Token(i)) => w.token_dies(i),
                None => {}
            },
            Effect::EachPlayerChoosesACreature => {}
            Effect::ItsPowerToThis { slot } => {
                let creature = object(*slot).and_then(|id| w.permanents.get(&id)).cloned();
                if let (Some(m), Some(source)) = (creature, world.source) {
                    let p = u32::try_from(w.pt_of(&m).0.unwrap_or(0).max(0)).expect("non-negative");
                    // Dealt only to a planeswalker still on the battlefield:
                    // one gone in response is dealt nothing, and lifelink
                    // gains nothing for damage not dealt (CR 120.1, 702.15b).
                    if p > 0 {
                        if let Some(walker) = w.permanents.get_mut(&source) {
                            let loyalty = walker.named_counters.entry("loyalty".to_string()).or_insert(0);
                            *loyalty = loyalty.saturating_sub(p);
                            if has(&m, Keyword::Lifelink) {
                                w.life[m.controller.0 as usize] += p as i32;
                            }
                        }
                    }
                }
            }
            Effect::EachPlayerDiscards => {
                for (p, name) in &world.each_discards {
                    let hand = &mut w.hand[p.0 as usize];
                    let at = hand.iter().position(|h| h == name).expect("a card in that hand");
                    hand.remove(at);
                    w.graveyard[p.0 as usize].push(name.clone());
                }
            }
            Effect::IfSacrificedSearchForCreatureCard => {
                if world.sacrificed.is_some() {
                    if let Some((name, _)) = &world.found {
                        let at = w.library[c].iter().position(|n| n == name).expect("found in the library");
                        let card = w.library[c].remove(at);
                        w.hand[c].push(card);
                    }
                    w.shuffled[c] = true;
                }
            }
            Effect::PumpEachPerCreatureCard { filter, gains } => {
                let x = i32::try_from(w.creature_cards_in_graveyard(caster)).expect("a few");
                for m in w.permanents.values_mut().chain(w.tokens.iter_mut()) {
                    if m.is_creature() && m.matches(filter, caster) {
                        until_end_of_turn(m, (x, x), gains);
                    }
                }
            }
            Effect::PilesSacrificed { slot } => {
                let p = player(*slot).expect("a player target");
                assert!(w.tokens.iter().all(|t| t.controller.0 as usize != p), "the reference divides only numbered permanents");
                for id in &world.chosen {
                    let creature = w.permanents.get(id).is_some_and(Model::is_creature);
                    w.leave(*id, Dest::Graveyard);
                    w.a_creature_died |= creature;
                }
            }
            Effect::DestroyTheRest => {
                let doomed: Vec<ObjectId> = w.permanents.iter()
                    .filter(|(id, m)| m.is_creature() && !world.chosen.contains(id))
                    .map(|(id, _)| *id)
                    .collect();
                for id in doomed {
                    w.destroy(id);
                }
            }
            Effect::Regenerate { slot } => {
                if let Some(m) = object(*slot).and_then(|id| w.permanents.get_mut(&id)) {
                    m.shields += 1;
                }
            }
            Effect::RevealTopSplit { n, to_hand } => {
                for _ in 0..(*n).min(w.library[c].len()) {
                    let card = w.library[c].remove(0);
                    let to = if cached_oracle().get(&card).is_some_and(|p| Model::printed(p, caster).matches(to_hand, caster)) { &mut w.hand[c] } else { &mut w.graveyard[c] };
                    to.push(card);
                }
            }
            Effect::LookTopPickOne { n } => {
                let looked: Vec<String> = w.library[c].drain(..(*n).min(w.library[c].len())).collect();
                let picked = world.picked.as_ref().expect("a card picked, as the ways say");
                let at = looked.iter().position(|l| l == picked).expect("one of them");
                for (i, card) in looked.into_iter().enumerate() {
                    if i == at { w.hand[c].push(card) } else { w.graveyard[c].push(card) }
                }
            }
            Effect::RevealTopTransformIf { slot, kinds } => {
                let top = w.library[c].first().and_then(|n| cached_oracle().get(n));
                if world.revealed && top.is_some_and(|p| Model::printed(p, caster).matches(kinds, caster)) {
                    let id = object(*slot).expect("its source");
                    if let Some(m) = w.permanents.get_mut(&id).filter(|m| world.faces_put.get(&id).is_none_or(|t| *t == m.transformed)) {
                        m.transform();
                    }
                }
            }
            Effect::PumpByMilledManaValue { slot, milled } => {
                let x = player(*milled).and_then(|p| world.library[p].first())
                    .and_then(|n| cached_oracle().get(n))
                    .and_then(|p| mana_cost(&p.mana_cost))
                    .map_or(0, |cost| i32::try_from(cost.mana_value()).expect("small"));
                if let Some(m) = object(*slot).and_then(|id| w.permanents.get_mut(&id)) {
                    m.temp.0 += x;
                    m.temp.1 += x;
                }
            }
            Effect::RevealHand { .. } => {}
            Effect::TransformAll { filter } => {
                for m in w.permanents.values_mut().filter(|m| m.other_face.is_some() && m.matches(filter, caster)) {
                    m.transform();
                }
            }
            Effect::PreventCombatDamageExcept { except } => w.prevent_combat_damage_except.push(except.clone()),
            Effect::ChooseNonlandFromHand { .. } | Effect::ChooseAPermanentType => panic!("read only with what is done with the choice"),
            Effect::ExileChosenNonlandFromHand { slot } => {
                if let (Some(p), Some(name)) = (player(*slot), &world.picked) {
                    let at = w.hand[p].iter().position(|h| h == name).expect("a card in that hand");
                    let card = w.hand[p].remove(at);
                    w.exile[p].push(card);
                }
            }
            Effect::ReturnAllOfChosenType => {
                let kind = world.picked.as_ref().expect("a type chosen, as the ways say");
                let returning: Vec<ObjectId> = w.yard.iter()
                    .filter(|(_, m)| m.owner == caster && m.types.contains(kind))
                    .map(|(id, _)| *id)
                    .collect();
                for id in returning {
                    let card = w.leave_yard(id).expect("in the graveyard");
                    w.hand[c].push(card.name.expect("a card"));
                }
            }
            Effect::DamageGreatestMilled { slot, milled } => {
                let x = world.library[c].iter().take(*milled)
                    .filter_map(|n| cached_oracle().get(n).and_then(|p| mana_cost(&p.mana_cost)))
                    .map(|cost| cost.mana_value())
                    .max()
                    .unwrap_or(0);
                let damage = Spec { effects: vec![Effect::Damage { amount: x, slot: *slot }], slots: spec.slots.clone(), ..Spec::default() };
                w = apply(&damage, &w, targets, caster);
            }
            Effect::CantBlockThisTurn { slot } => {
                for id in objects(*slot) {
                    if let Some(m) = w.permanents.get_mut(&id) {
                        m.temp_restricted.push(Restriction::CantBlock);
                    }
                }
            }
            Effect::TransformThis { slot } => {
                let id = object(*slot).expect("its source");
                if let Some(m) = w.permanents.get_mut(&id).filter(|m| world.faces_put.get(&id).is_none_or(|t| *t == m.transformed)) {
                    m.transform();
                }
            }
            Effect::NamedCounter { slot, kind } => {
                for id in objects(*slot) {
                    if let Some(m) = w.permanents.get_mut(&id) {
                        *m.named_counters.entry(kind.clone()).or_insert(0) += 1;
                    }
                }
            }
            Effect::AtCountersRemoveAllAndTransform { slot, kind, n } => {
                let id = object(*slot).expect("its source");
                if let Some(m) = w.permanents.get_mut(&id).filter(|m| m.named_counters.get(kind).is_some_and(|k| k >= n)) {
                    m.named_counters.remove(kind);
                    if world.faces_put.get(&id).is_none_or(|t| *t == m.transformed) {
                        m.transform();
                    }
                }
            }
            Effect::RegenerateAll { filter } => {
                for m in w.permanents.values_mut() {
                    if m.is_creature() && m.matches(filter, caster) {
                        m.shields += 1;
                    }
                }
            }
            Effect::GainLifePerDestroyed { n } => w.life[c] += n * i32::try_from(destroyed).expect("a few"),
            Effect::GainLifePerCreatureCard { n } => {
                w.life[c] += n * i32::try_from(w.creature_cards_in_graveyard(caster)).expect("a few");
            }
            Effect::Exile { slot } => {
                if let Some(id) = object(*slot) {
                    if let Some(card) = w.leave_yard(id) {
                        w.exile[card.owner.0 as usize].push(card.name.expect("a card has a name"));
                    } else {
                        // A permanent an ability exiles, linked to its source.
                        if let (Some(src), Some(m)) = (w.source, w.permanents.get(&id).cloned()) {
                            w.linked_exile.push((src, m));
                        }
                        w.leave(id, Dest::Exile);
                    }
                }
            }
            Effect::ReturnTheExiledCard => {
                if let Some(at) = w.linked_exile.iter().position(|(src, _)| Some(*src) == w.source) {
                    let (_, m) = w.linked_exile.remove(at);
                    // A token exiled ceased to exist (CR 111.7, 704.5d), and
                    // what has left the battlefield as a token comes back to
                    // no zone (111.8): nothing returns.
                    let Some(name) = m.name.clone() else { continue };
                    if let Some(at) = w.exile[m.owner.0 as usize].iter().position(|n| *n == name) {
                        w.exile[m.owner.0 as usize].remove(at);
                        // A new object, as it is printed, under its owner
                        // (CR 400.7, 610.3).
                        let back = arriving(&w, &name, m.owner, m.owner);
                        let chooses = still_chooses_copy(&name, &back);
                        let id = w.fresh_id();
                        w.permanents.insert(id, back);
                        w.arrived(id);
                        if chooses {
                            w.choosing_copy.push(id);
                        }
                    }
                }
            }
            Effect::Reanimate { slot, minus_counter } => {
                // Its counters as it enters, counted on the graveyard it is
                // still in: Unbreathing Horde counts itself (its ruling).
                let before = w.clone();
                if let Some(card) = object(*slot).and_then(|id| w.leave_yard(id)) {
                    let mut m = arriving(&before, card.name.as_deref().expect("a card"), card.owner, caster);
                    if *minus_counter {
                        change(&mut m, -1, -1);
                        m.counters.1 += 1;
                    }
                    let id = object(*slot).expect("just read");
                    let chooses = still_chooses_copy(card.name.as_deref().expect("a card"), &m);
                    w.permanents.insert(id, m);
                    w.arrived(id);
                    if chooses {
                        w.choosing_copy.push(id);
                    }
                }
            }
            Effect::DamageEqualToExiledPower { slot } => {
                let n: u32 = w.cost_exiled.iter().map(|m| u32::try_from(m.power.unwrap_or(0).max(0)).expect("non-negative")).sum();
                if let Some(m) = object(*slot).and_then(|id| w.permanents.get_mut(&id)) {
                    deal(m, n);
                }
            }
            Effect::MillEach { n } => {
                for p in 0..2 {
                    w.mill(p, *n);
                }
            }
            Effect::PlusCountersEach { filter } => {
                // "Each other creature you control": not the ability's own
                // source (CR 109.5).
                let source = w.source;
                for (id, m) in w.permanents.iter_mut().map(|(id, m)| (Some(*id), m)).chain(w.tokens.iter_mut().map(|m| (None, m))) {
                    if m.is_creature() && m.matches_from(filter, caster, id.is_some() && id == source) {
                        change(m, 1, 1);
                        m.counters.0 += 1;
                    }
                }
            }
            Effect::MillYou { n } => {
                w.mill(c, *n);
            }
            Effect::UntapAll { filter } => {
                for m in w.permanents.values_mut().chain(w.tokens.iter_mut()) {
                    if m.matches(filter, caster) {
                        m.tapped = false;
                    }
                }
            }
            Effect::Counter { slot, exile } => {
                if let Some(at) = object(*slot).and_then(|id| w.stack.iter().position(|(s, _, _)| *s == id)) {
                    let (_, m, _) = w.stack.remove(at);
                    let name = m.name.expect("a spell from a card");
                    if *exile { w.exile[m.owner.0 as usize].push(name) } else { w.graveyard[m.owner.0 as usize].push(name) }
                }
            }
            // Paid as [`pay_choices`] paid it, and the spell stays; or not,
            // and it is countered.
            Effect::CounterUnlessPays { slot, .. } => {
                if let Some(at) = object(*slot).and_then(|id| w.stack.iter().position(|(s, _, _)| *s == id)) {
                    if !w.paid {
                        let (_, m, _) = w.stack.remove(at);
                        w.graveyard[m.owner.0 as usize].push(m.name.expect("a spell from a card"));
                    }
                }
            }
            Effect::ThatPlayerDiscards { slot } => {
                // Whose the spell was before anything here moved it.
                let whose = object(*slot).and_then(|id| world.stack.iter().find(|(s, _, _)| *s == id)).map(|(_, m, _)| m.controller.0 as usize);
                if let (Some(p), Some(card)) = (whose, w.discarded.first().cloned()) {
                    let at = w.hand[p].iter().position(|h| *h == card).expect("a card of that hand");
                    w.hand[p].remove(at);
                    w.graveyard[p].push(card);
                }
            }
            Effect::ToHand { slot } => {
                if let Some(id) = object(*slot) {
                    if let Some(card) = w.leave_yard(id) {
                        w.hand[card.owner.0 as usize].push(card.name.expect("a card has a name"));
                    } else if let Some(card) = w.exiled.remove(&id) {
                        let (owner, name) = (card.owner.0 as usize, card.name.expect("a card has a name"));
                        let at = w.exile[owner].iter().position(|n| *n == name).expect("an exiled card is in exile");
                        w.exile[owner].remove(at);
                        w.hand[owner].push(name);
                    } else {
                        w.leave(id, Dest::Hand);
                    }
                }
            }
            Effect::Attach { slot } => {
                if let (Some(src), Some(to)) = (w.source, object(*slot).filter(|t| w.permanents.contains_key(t))) {
                    if let Some(m) = w.permanents.get_mut(&src) {
                        m.attached = Some(Target::Object(to));
                    }
                }
            }
            Effect::GainLifeEqualToSacrificedToughness => {
                // Sacrificed for the cost, or by an earlier effect of this
                // one.
                if let Some(m) = w.cost_sacrificed.clone() {
                    w.life[c] += w.pt_of(&m).1.unwrap_or(0);
                }
            }
            Effect::DamageX { slot } => {
                if let Some(id) = object(*slot) {
                    deal(w.permanents.get_mut(&id).expect("a target on the board"), world.x);
                } else if let Some(p) = player(*slot) {
                    w.life[p] -= world.x as i32;
                }
            }
            Effect::PumpX { slot, power, toughness, gains } => {
                let x = i32::try_from(world.x).expect("a few");
                if let Some(m) = object(*slot).and_then(|id| w.permanents.get_mut(&id)) {
                    until_end_of_turn(m, (power * x, toughness * x), gains);
                }
            }
            Effect::PlayerDraws { slot, n } => {
                if let Some(p) = player(*slot) {
                    // A draw from an empty library does not happen (CR
                    // 121.4); the player loses as state-based actions are
                    // next checked (704.5b).
                    for _ in 0..(*n).min(w.library[p].len()) {
                        let card = w.library[p].remove(0);
                        w.hand[p].push(card);
                    }
                }
            }
            Effect::ExileFromGraveyard { slot, n } => {
                if let Some(p) = player(*slot).filter(|p| w.graveyard[*p].len() > *n) {
                    let chosen: Vec<ObjectId> = w.chosen.iter().copied().filter(|id| w.yard.get(id).is_some_and(|m| m.owner.0 as usize == p)).collect();
                    assert_eq!(chosen.len(), *n, "{n} chosen from the graveyard");
                    for id in chosen {
                        let card = w.leave_yard(id).expect("in the graveyard");
                        w.exile[p].push(card.name.expect("a card has a name"));
                    }
                } else if let Some(p) = player(*slot) {
                    let ids: Vec<ObjectId> = w.yard.iter().filter(|(_, m)| m.owner.0 as usize == p).map(|(id, _)| *id).collect();
                    for id in ids {
                        let card = w.leave_yard(id).expect("in the graveyard");
                        w.exile[p].push(card.name.expect("a card has a name"));
                    }
                    let rest = std::mem::take(&mut w.graveyard[p]);
                    w.exile[p].extend(rest);
                }
            }
            Effect::ToLibraryTop { slot } => {
                if let Some(id) = object(*slot) {
                    w.leave(id, Dest::LibraryTop);
                }
            }
            Effect::Tap { slot, tapped } => {
                for id in objects(*slot) {
                    if let Some(m) = w.permanents.get_mut(&id) {
                        m.tapped = *tapped;
                    }
                }
            }
            Effect::Draw { n } => {
                // None from an empty library (CR 121.4).
                for _ in 0..(*n).min(w.library[c].len()) {
                    let card = w.library[c].remove(0);
                    w.hand[c].push(card);
                }
            }
            Effect::GainLife { n } => w.life[c] += n,
            Effect::YouLoseLife { n } => w.life[c] -= n,
            Effect::LoseLife { slot, n } => {
                if let Some(p) = player(*slot) {
                    w.life[p] -= n;
                }
            }
            Effect::Mill { slot, n } => {
                if let Some(p) = player(*slot) {
                    w.mill(p, *n);
                }
            }
            Effect::TokenSizedByCounters { colors, subtypes, kind } => {
                let source = w.source.expect("the permanent whose counters it counts");
                for _ in 0..w.tokens_per_token(caster) {
                    let t = Model { counts_counters_on: Some((source, kind.clone())), ..creature_token((0, 0), colors, subtypes, &[], caster) };
                    let t = w.entering(t);
                    w.tokens.push(t);
                }
            }
            Effect::Tokens { n, power, toughness, colors, subtypes, keywords, tapped, per_creature_card, half_of } => {
                let times = if *per_creature_card { *n * w.creature_cards_in_graveyard(caster) as usize } else { *n };
                let times = match half_of {
                    Some(f) => w.permanents.values().chain(&w.tokens).filter(|m| m.matches(f, caster)).count() / 2,
                    None => times,
                };
                for _ in 0..times * w.tokens_per_token(caster) {
                    // What gives an entering creature counters gives a token
                    // them as well (a Dearly Departed's to a Human token).
                    let mut t = Model { tapped: *tapped, ..creature_token((*power, *toughness), colors, subtypes, keywords, caster) };
                    entry_counters(&Spec::default(), &w, caster, &mut t);
                    let t = w.entering(t);
                    w.tokens.push(t);
                }
            }
            Effect::ControllerGainsLifeEqualToPower { slot } => {
                // The object is gone by now; its last known power and
                // controller are those it had on `world`, modified by
                // anything earlier in this resolution.
                let id = object(*slot).expect("an object slot");
                let last = w.permanents.get(&id).or_else(|| world.permanents.get(&id)).expect("on the board");
                // A negative power gains nothing (CR 107.1b).
                let gain = world.pt_of(last).0.unwrap_or(0).max(0);
                w.life[last.controller.0 as usize] += gain;
            }
        }
    }
    w
}

/// A way to pay a spell's additional cost: the creature sacrificed, or the
/// cards exiled.
#[derive(Debug, Clone, PartialEq)]
enum Payment {
    Sacrifice(ObjectId),
    Exile(Vec<ObjectId>),
}

/// Every way `caster` can pay `spec`'s additional cost on `world` (CR
/// 601.2h): any creature they control, or any set of the right number of
/// creature cards in their graveyard. One empty payment when there is no
/// additional cost; none at all when it cannot be paid, and then the spell
/// cannot be cast (601.2h, 601.2).
fn payments(spec: &Spec, world: &World, caster: PlayerId) -> Vec<Option<Payment>> {
    match spec.additional {
        None => vec![None],
        Some(Additional::SacrificeCreature) => world.permanents.iter()
            .filter(|(_, m)| m.controller == caster && m.is_creature())
            .map(|(id, _)| Some(Payment::Sacrifice(*id)))
            .collect(),
        Some(Additional::ExileCreatureCards(n)) => {
            let cards: Vec<Target> = world.yard.iter()
                .filter(|(_, m)| m.owner == caster && m.is_creature())
                .map(|(id, _)| Target::Object(*id))
                .collect();
            subsets(&cards, n).into_iter()
                .filter(|s| s.len() == n)
                .map(|s| Some(Payment::Exile(s.iter().map(|t| match t { Target::Object(id) => *id, _ => unreachable!() }).collect())))
                .collect()
        }
        Some(Additional::ExileXCards) => {
            let cards: Vec<Target> = world.yard.iter()
                .filter(|(_, m)| m.owner == caster)
                .map(|(id, _)| Target::Object(*id))
                .collect();
            subsets(&cards, cards.len()).into_iter()
                .map(|s| Some(Payment::Exile(s.iter().map(|t| match t { Target::Object(id) => *id, _ => unreachable!() }).collect())))
                .collect()
        }
    }
}

/// `world` with `payment` made: a sacrificed creature put into its
/// owner's graveyard, as a creature dying (CR 701.21a, 700.4); exiled cards
/// moved to exile, remembered for what the spell says of them.
fn pay(world: &World, payment: &Option<Payment>) -> World {
    let mut w = world.clone();
    match payment {
        None => {}
        Some(Payment::Sacrifice(id)) => {
            w.leave(*id, Dest::Graveyard);
            w.a_creature_died = true;
        }
        Some(Payment::Exile(ids)) => {
            // Each as it last existed in the graveyard, every card paid with
            // still there (the cost exiles them at once): what "the exiled
            // card's power" reads (Corpse Explosion's ruling of 2022-04-29,
            // on the same words: "Use the card's power as it last existed
            // in the graveyard"). A characteristic-defining power counts
            // what was there, itself among it (CR 604.3).
            let before = w.clone();
            for id in ids {
                let mut m = w.leave_yard(*id).expect("a card in the graveyard");
                m.power = before.power_in_graveyard(&m);
                w.exile[m.owner.0 as usize].push(m.name.clone().expect("a card"));
                w.cost_exiled.push(m);
            }
            w.x = u32::try_from(ids.len()).expect("a few");
        }
    }
    // Cast, the spell's caster is about to receive priority, so the
    // state-based actions are checked (CR 704.3, 117.3c): a Boneyard Wurm
    // whose last creature card was exiled to pay dies, and what watches
    // its death triggers above the spell (601.2i).
    w.state_based_actions();
    w
}

/// Every way `spec`'s random effects can go on `world`, each as the world
/// to resolve it on: which cards the discard takes (the hand as the draws
/// before it leave it, told apart by name), and which cards come back from
/// the graveyard ("at random" is every one of them equally
/// likely). The world unchanged when it has none.
fn random_choices(spec: &Spec, world: &World, caster: PlayerId) -> Vec<World> {
    let c = caster.0 as usize;
    // A card returned at random is any card there as this resolves, one
    // milled a moment ago among them (Woodland Sleuth's trigger resolving
    // after an Armored Skaab's that entered beside it).
    let numbered;
    let world = if spec.effects.iter().any(|e| matches!(e, Effect::ReturnAtRandom { .. })) {
        numbered = {
            let mut w = world.clone();
            w.number_graveyard();
            w
        };
        &numbered
    } else {
        world
    };
    let mut ways = vec![world.clone()];
    let mut drawn = 0;
    for effect in &spec.effects {
        match effect {
            Effect::Draw { n } => drawn += n,
            Effect::DiscardAtRandom { n } | Effect::Discard { n } => {
                assert_eq!(*n, 1, "the reference discards one card");
                let mut hand: Vec<String> = world.hand[c].iter().chain(world.library[c].iter().take(drawn)).cloned().collect();
                hand.sort();
                hand.dedup();
                let random = matches!(effect, Effect::DiscardAtRandom { .. });
                ways = ways.into_iter().flat_map(|w| hand.iter().map(move |h| World { discarded: vec![h.clone()], randomized: w.randomized || random, ..w.clone() })).collect();
            }
            Effect::ReturnAtRandom { n, filter, .. } => {
                let exiled_first = spec.effects.iter().take_while(|e| *e != effect).any(|e| *e == Effect::ExileItFromGraveyard);
                let cards: Vec<Target> = world.yard.iter()
                    .filter(|(id, m)| m.owner == caster && filter.as_ref().is_none_or(|f| m.matches(f, caster))
                        && !(exiled_first && world.source == Some(**id)))
                    .map(|(id, _)| Target::Object(*id))
                    .collect();
                let k = (*n).min(cards.len());
                let picks: Vec<Vec<ObjectId>> = subsets(&cards, k).into_iter()
                    .filter(|p| p.len() == k)
                    .map(|p| p.iter().map(|t| match t { Target::Object(id) => *id, _ => unreachable!() }).collect())
                    .collect();
                ways = ways.into_iter().flat_map(|w| picks.iter().map(move |p| World { chosen: p.clone(), randomized: true, ..w.clone() })).collect();
            }
            _ => {}
        }
    }
    ways
}

/// Who searches: the caster, or the controller of the permanent in slot
/// `of` as it was before the effect (CR 608.2h).
fn searcher(world: &World, targets: &[Target], of: Option<usize>, caster: PlayerId) -> PlayerId {
    match of.map(|slot| &targets[slot]) {
        Some(Target::Object(id)) => world.permanents.get(id).map_or(caster, |m| m.controller),
        _ => caster,
    }
}

const BASIC_LANDS: [&str; 5] = ["Plains", "Island", "Swamp", "Mountain", "Forest"];

/// A basic land card put onto the battlefield, as its type line makes it.
fn basic_land(name: &str, owner: PlayerId) -> Model {
    let printed = Printed {
        name: name.to_string(), mana_cost: String::new(), type_line: format!("Basic Land — {name}"),
        oracle_text: String::new(), power: None, toughness: None, back: None, color_indicator: Vec::new(),
    };
    Model::printed(&printed, owner)
}

/// Every way `spec`'s searches can go on `world`: each basic land card in
/// the searcher's library, told apart by name, or nothing, a search for a
/// card of a stated quality being free to fail (CR 701.23b); to the
/// battlefield as well when morbid allows it.
fn search_choices(spec: &Spec, world: &World, targets: &[Target], caster: PlayerId) -> Vec<World> {
    let mut ways = vec![world.clone()];
    if spec.effects.iter().any(|e| matches!(e, Effect::SearchForCurseAttachedTo { .. })) {
        let mut curses: Vec<String> = world.library[caster.0 as usize].iter()
            .filter(|n| cached_oracle().get(*n).is_some_and(|c| c.types().1.iter().any(|t| t == "Curse")))
            .cloned()
            .collect();
        curses.sort();
        curses.dedup();
        ways = std::iter::once(None).chain(curses.into_iter().map(|c| Some((c, true))))
            .map(|found| World { found, ..world.clone() })
            .collect();
    }
    // A search for a creature card, by name, or none found (CR 701.23b).
    if spec.effects.contains(&Effect::IfSacrificedSearchForCreatureCard) {
        let mut creatures: Vec<String> = world.library[caster.0 as usize].iter()
            .filter(|n| cached_oracle().get(*n).is_some_and(|c| c.has_type("Creature")))
            .cloned()
            .collect();
        creatures.sort();
        creatures.dedup();
        ways = ways.into_iter()
            .flat_map(|w| std::iter::once(None).chain(creatures.iter().map(|c| Some((c.clone(), false))))
                .map(move |found| World { found, ..w.clone() }))
            .collect();
    }
    for effect in &spec.effects {
        let Effect::SearchForBasicLand { of, to_battlefield, morbid_battlefield } = effect else { continue };
        let p = searcher(world, targets, *of, caster);
        let mut lands: Vec<String> = world.library[p.0 as usize].iter().filter(|n| BASIC_LANDS.contains(&n.as_str())).cloned().collect();
        lands.sort();
        lands.dedup();
        let mut found: Vec<Option<(String, bool)>> = vec![None];
        for land in lands {
            found.push(Some((land.clone(), *to_battlefield)));
            if *morbid_battlefield && world.a_creature_died && !to_battlefield {
                found.push(Some((land, true)));
            }
        }
        ways = ways.into_iter().flat_map(|w| found.iter().map(move |f| World { found: f.clone(), ..w.clone() })).collect();
    }
    ways
}

/// `cards` with each ordered choice of `k` of them first, the rest after
/// in the order they were; each list once.
fn tops(cards: &[String], k: usize) -> Vec<Vec<String>> {
    if k == 0 {
        return vec![cards.to_vec()];
    }
    let mut out = Vec::new();
    for i in 0..cards.len() {
        let mut rest = cards.to_vec();
        let first = rest.remove(i);
        for tail in tops(&rest, k - 1) {
            out.push(std::iter::once(first.clone()).chain(tail).collect());
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Every way the top of a shuffled library can lie for what `spec` takes
/// from it as it resolves. A library that has been shuffled is in an order
/// nobody knows (CR 701.24a), so the card a mill or a draw takes from it
/// afterwards is any card of it: a Selhoff Occultist's trigger milling a
/// library a Memory's Journey has just shuffled, set off by the Boneyard
/// Wurm that died of losing its last creature card to that library (found
/// by flashback on three pieces; two pieces never held the three). Each
/// ordered choice of as many cards as `spec` reads from a library is put
/// on top of each shuffled one, the rest under them and still not
/// compared; the world as it was when `spec` reads none or none was
/// shuffled.
fn tops_of_shuffled_libraries(spec: &Spec, world: World) -> Vec<World> {
    let reads: usize = spec.effects.iter()
        .map(|e| match e {
            Effect::Mill { n, .. } | Effect::MillYou { n } | Effect::MillEach { n } | Effect::Draw { n } | Effect::PlayerDraws { n, .. }
            | Effect::RevealTopSplit { n, .. } | Effect::LookTopPickOne { n } => *n,
            Effect::RevealTopTransformIf { .. } => 1,
            _ => 0,
        })
        .sum();
    if reads == 0 {
        return vec![world];
    }
    let mut ways = vec![world];
    for p in 0..2 {
        ways = ways.into_iter()
            .flat_map(|w| {
                if !w.shuffled[p] || w.library[p].len() < 2 {
                    return vec![w];
                }
                tops(&w.library[p], reads.min(w.library[p].len())).into_iter()
                    .map(|library| {
                        let mut way = World { randomized: true, ..w.clone() };
                        way.library[p] = library;
                        way
                    })
                    .collect()
            })
            .collect();
    }
    ways
}

/// Every way `spec` can resolve at `targets` on `world`, as the world to
/// apply it on: each way its random effects can go, each card that can be
/// on top of a library shuffled before it, each choice another player
/// makes, each card a search can find.
fn resolution_ways(spec: &Spec, world: &World, targets: &[Target], caster: PlayerId) -> Vec<World> {
    // The top of a shuffled library first: a card discarded at random
    // after a draw is one of the hand as that draw leaves it.
    let mut ways: Vec<World> = tops_of_shuffled_libraries(spec, world.clone()).into_iter()
        .flat_map(|w| random_choices(spec, &w, caster))
        .collect();
    if spec.effects.iter().any(|e| matches!(e, Effect::SacrificeOfTheirChoice { .. } | Effect::EachPlayerChoosesACreature
        | Effect::PlayerExilesFromGraveyard { .. } | Effect::PilesSacrificed { .. } | Effect::ExileFromGraveyard { .. }))
    {
        ways = ways.iter()
            .flat_map(|w| resolution_choices(spec, w, targets).into_iter().map(move |chosen| World { chosen, ..w.clone() }))
            .collect();
    }
    // A creature card returned with the rest that may enter as a copy
    // (Evil Twin): as itself, or as a copy of a creature already on the
    // battlefield, never one entering with it (CR 614.12a, 707.5; its
    // ruling), its choice held in `chosen`.
    if spec.effects.contains(&Effect::ReturnAllCreatureCardsAsBlackZombies) {
        let clones = |w: &World| w.yard.values()
            .filter(|m| m.is_creature())
            .filter(|m| m.name.as_ref().and_then(|n| cached_oracle().get(n)).and_then(|p| read_creature(p).ok()).is_some_and(|s| s.may_enter_as_a_copy))
            .count();
        assert!(ways.iter().all(|w| clones(w) <= 1), "the reference returns at most one card that chooses what it enters as");
        ways = ways.iter()
            .flat_map(|w| {
                let copies: Vec<ObjectId> = if clones(w) == 1 {
                    w.permanents.iter().filter(|(_, m)| m.is_creature()).map(|(id, _)| *id).collect()
                } else {
                    Vec::new()
                };
                std::iter::once(World { chosen: Vec::new(), ..w.clone() })
                    .chain(copies.into_iter().map(move |c| World { chosen: vec![c], ..w.clone() }))
                    .collect::<Vec<_>>()
            })
            .collect();
    }
    ways.iter().flat_map(|w| search_choices(spec, w, targets, caster)).flat_map(|w| look_choices(spec, &w, targets, caster))
        .flat_map(|w| pay_choices(spec, &w, targets))
        .flat_map(|w| sacrifice_choices(spec, &w, caster))
        .collect()
}

/// Every creature "sacrifice a creature" can take as `spec` resolves for
/// `caster`: each creature they control, and each creature token they
/// control once the tokens `spec` makes before it are made (CR 608.2c).
fn sacrifice_choices(spec: &Spec, world: &World, caster: PlayerId) -> Vec<World> {
    let Some(at) = spec.effects.iter().position(|e| *e == Effect::SacrificeACreature) else { return vec![world.clone()] };
    let made: usize = spec.effects[..at].iter()
        .map(|e| match e {
            Effect::Tokens { n, per_creature_card: false, half_of: None, .. } => *n * world.tokens_per_token(caster),
            Effect::Tokens { .. } => panic!("the reference counts the tokens of a fixed number made before a sacrifice"),
            _ => 0,
        })
        .sum();
    let mut victims: Vec<Src> = world.permanents.iter()
        .filter(|(_, m)| m.controller == caster && m.is_creature())
        .map(|(id, _)| Src::Permanent(*id))
        .collect();
    victims.extend(world.tokens.iter().enumerate().filter(|(_, t)| t.controller == caster && t.is_creature()).map(|(i, _)| Src::Token(i)));
    victims.extend((0..made).map(|k| Src::Token(world.tokens.len() + k)));
    // With no creature to sacrifice, none is (CR 701.21a), and what "if
    // you do" asks for does not happen.
    if victims.is_empty() {
        return vec![World { sacrificed: None, ..world.clone() }];
    }
    victims.into_iter().map(|v| World { sacrificed: Some(v), ..world.clone() }).collect()
}

/// Every way the controller of a spell that `spec` counters "unless its
/// controller pays" can choose as it resolves: to pay, when they can (CR
/// 608.2g), or not; and which card of their hand they then discard, by
/// name.
fn pay_choices(spec: &Spec, world: &World, targets: &[Target]) -> Vec<World> {
    let whose = |slot: usize| match targets.get(slot) {
        Some(Target::Object(id)) => world.stack.iter().find(|(s, _, _)| s == id).map(|(_, m, _)| m.controller),
        _ => None,
    };
    let mut ways = vec![world.clone()];
    for effect in &spec.effects {
        match effect {
            // Paid each way its controller can pay it, from their pool and
            // the mana abilities of their untapped lands and artifacts, or
            // not paid (CR 118.12, 605.3a).
            Effect::CounterUnlessPays { slot, n } => {
                if let Some(p) = whose(*slot) {
                    let cost = mana_cost(&format!("{{{n}}}")).expect("a generic cost");
                    ways = ways.into_iter()
                        .flat_map(|w| {
                            let paying: Vec<World> = ways_to_pay(&w, p, &cost).into_iter().map(|paid| World { paid: true, ..paid }).collect();
                            paying.into_iter().chain(std::iter::once(w))
                        })
                        .collect();
                }
            }
            Effect::ThatPlayerDiscards { slot } => {
                let Some(p) = whose(*slot) else { continue };
                let mut hand = world.hand[p.0 as usize].clone();
                hand.sort();
                hand.dedup();
                if !hand.is_empty() {
                    ways = ways.into_iter().flat_map(|w| hand.iter().map(move |h| World { discarded: vec![h.clone()], ..w.clone() })).collect();
                }
            }
            // Each player with a card in hand discards one of them, by
            // name; one with none discards nothing.
            Effect::EachPlayerDiscards => {
                for p in [P0, P1] {
                    let mut hand = world.hand[p.0 as usize].clone();
                    hand.sort();
                    hand.dedup();
                    if hand.is_empty() {
                        continue;
                    }
                    ways = ways.into_iter()
                        .flat_map(|w| hand.iter().map(move |h| {
                            let mut each_discards = w.each_discards.clone();
                            each_discards.push((p, h.clone()));
                            World { each_discards, ..w.clone() }
                        }))
                        .collect();
                }
            }
            _ => {}
        }
    }
    ways
}

/// Every way its controller can choose among the top of their library as
/// `spec` resolves: which of the cards looked at goes to the hand, by name;
/// whether to reveal a top card that would transform the source.
fn look_choices(spec: &Spec, world: &World, targets: &[Target], caster: PlayerId) -> Vec<World> {
    let c = caster.0 as usize;
    let mut ways = vec![world.clone()];
    for effect in &spec.effects {
        match effect {
            Effect::ExileChosenNonlandFromHand { slot } => {
                let Some(Target::Player(p)) = targets.get(*slot) else { continue };
                let mut names: Vec<String> = world.hand[p.0 as usize].iter()
                    .filter(|n| cached_oracle().get(*n).is_some_and(|card| !card.has_type("Land")))
                    .cloned()
                    .collect();
                names.sort();
                names.dedup();
                if !names.is_empty() {
                    ways = ways.into_iter().flat_map(|w| names.iter().map(move |n| World { picked: Some(n.clone()), ..w.clone() })).collect();
                }
            }
            Effect::ReturnAllOfChosenType => {
                let kinds = ["artifact", "battle", "creature", "enchantment", "land", "planeswalker"];
                ways = ways.into_iter().flat_map(|w| kinds.map(|k| World { picked: Some(k.to_string()), ..w.clone() })).collect();
            }
            Effect::LookTopPickOne { n } => {
                let mut names: Vec<String> = world.library[c].iter().take(*n).cloned().collect();
                names.sort();
                names.dedup();
                ways = ways.into_iter().flat_map(|w| names.iter().map(move |n| World { picked: Some(n.clone()), ..w.clone() })).collect();
            }
            Effect::RevealTopTransformIf { kinds, .. } => {
                let top = world.library[c].first().and_then(|n| cached_oracle().get(n));
                if top.is_some_and(|p| Model::printed(p, caster).matches(kinds, caster)) {
                    ways = ways.into_iter().flat_map(|w| [true, false].map(|revealed| World { revealed, ..w.clone() })).collect();
                }
            }
            _ => {}
        }
    }
    ways
}

/// Whether `spec` asks anything as it resolves: something random, a
/// choice another player makes, a search.
fn asks_as_it_resolves(spec: &Spec) -> bool {
    is_random(spec) || spec.effects.iter().any(|e| matches!(e,
        Effect::SacrificeOfTheirChoice { .. } | Effect::EachPlayerChoosesACreature | Effect::SearchForBasicLand { .. }
        | Effect::PlayerExilesFromGraveyard { .. } | Effect::Discard { .. } | Effect::LookTopPickOne { .. }
        | Effect::RevealTopTransformIf { .. } | Effect::ExileChosenNonlandFromHand { .. } | Effect::ReturnAllOfChosenType
        | Effect::CounterUnlessPays { .. } | Effect::ThatPlayerDiscards { .. } | Effect::SacrificeACreature))
}

/// How many distinct endings `worlds` are, as the engine's are observed.
fn distinct(worlds: &[World]) -> usize {
    // With a shuffled library's order left out, as `disagreement` leaves
    // it out.
    let shuffled: Vec<usize> = (0..2).filter(|p| worlds.iter().any(|w| w.shuffled[*p])).collect();
    worlds.iter()
        .map(|w| {
            let mut o = w.observed();
            for p in &shuffled {
                o.library[*p].sort();
            }
            o
        })
        .collect::<BTreeSet<_>>()
        .len()
}

/// Whether `spec` does something at random.
fn is_random(spec: &Spec) -> bool {
    spec.effects.iter().any(|e| matches!(e, Effect::DiscardAtRandom { .. } | Effect::ReturnAtRandom { .. } | Effect::ShuffleIntoLibrary { .. }))
}

/// Every ending `play` reaches from `state` over seeds for the engine's
/// random choices; for a card that does something at random, the union is
/// held to every way the text allows, so a way no seed reaches is a failure
/// too. At least 32 seeds, and then on until as many distinct endings as
/// the text allows (`ways`) have been reached, or 96 seeds in a row have
/// reached none not reached before (at most 2,048): a Moldgraf Monstrosity
/// returning two of six creature cards has fifteen ways to go, and 32
/// seeds miss one of them about one time in nine. The seeds are fixed, so
/// the check is too.
fn over_seeds(state: &GameState, registry: &CardRegistry, ways: usize, play: impl Fn(&GameState) -> Result<Vec<GameState>, String>) -> Result<Vec<GameState>, String> {
    let mut all = Vec::new();
    let mut seen: BTreeSet<Observed> = BTreeSet::new();
    // The endings told apart by more than the order of a library: a
    // shuffle leaves a different order at every seed, which is not a
    // different ending (`disagreement` does not compare it), and counted
    // as one the seeds stopped at 32 with every order new and a card a
    // shuffled library could have had on top not yet seen there.
    let mut apart: BTreeSet<Observed> = BTreeSet::new();
    let mut quiet = 0;
    for seed in 0..2048u64 {
        let mut s = state.clone();
        s.rng_state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03;
        let mut new = false;
        for ending in play(&s)? {
            let mut o = observe(&ending, registry);
            if seen.insert(o.clone()) {
                all.push(ending);
            }
            for library in &mut o.library {
                library.sort();
            }
            new |= apart.insert(o);
        }
        quiet = if new { 0 } else { quiet + 1 };
        if seed >= 31 && (apart.len() >= ways || quiet >= 96) {
            break;
        }
    }
    Ok(all)
}

/// Whether `spec` does what lasts the turn and should last no longer:
/// damage, a pump, a tap, a shield (CR 514.2, 502.3). Its result is then
/// also played into the opponent's turn.
fn lasts_the_turn(spec: &Spec) -> bool {
    spec.effects.iter().any(|e| matches!(e,
        Effect::Damage { .. } | Effect::DamageEach { .. } | Effect::DamageX { .. } | Effect::Pump { .. } | Effect::PumpEach { .. }
        | Effect::PumpX { .. } | Effect::Fight { .. } | Effect::Tap { .. } | Effect::Regenerate { .. } | Effect::RegenerateAll { .. }
        | Effect::GainControl { .. } | Effect::PumpPerCount { .. } | Effect::CantBlockThisTurn { .. }
        | Effect::PreventCombatDamageExcept { .. } | Effect::PumpEachPerCreatureCard { .. }))
}

/// Every way the players can make the choices `spec` asks for as it
/// resolves at `targets`: each creature the player sacrificing controls,
/// or one creature of each player's who has any, in turn order. One empty
/// way when it asks for none.
fn resolution_choices(spec: &Spec, world: &World, targets: &[Target]) -> Vec<Vec<ObjectId>> {
    let of = |p: PlayerId| -> Vec<ObjectId> {
        world.permanents.iter().filter(|(_, m)| m.controller == p && m.is_creature()).map(|(id, _)| *id).collect()
    };
    let mut ways = vec![Vec::new()];
    for effect in &spec.effects {
        let options: Vec<Vec<ObjectId>> = match effect {
            Effect::SacrificeOfTheirChoice { slot } => match &targets[*slot] {
                Target::Player(p) => of(*p).into_iter().map(|c| vec![c]).collect(),
                _ => continue,
            },
            Effect::PlayerExilesFromGraveyard { slot } => match &targets[*slot] {
                Target::Player(p) => world.yard.iter().filter(|(_, m)| m.owner == *p).map(|(id, _)| vec![*id]).collect(),
                _ => continue,
            },
            // "That player exiles two cards from their graveyard": with
            // more there, which two is theirs to choose, any two (CR
            // 608.2d); with no more, there is nothing to choose.
            Effect::ExileFromGraveyard { slot, n } => match &targets[*slot] {
                Target::Player(p) if world.graveyard[p.0 as usize].len() > *n => {
                    let theirs: Vec<Target> = world.yard.iter().filter(|(_, m)| m.owner == *p).map(|(id, _)| Target::Object(*id)).collect();
                    assert_eq!(theirs.len(), world.graveyard[p.0 as usize].len(), "the reference chooses among graveyard cards it holds by id");
                    subsets(&theirs, *n).into_iter()
                        .filter(|set| set.len() == *n)
                        .map(|set| set.into_iter().map(|t| match t { Target::Object(id) => id, _ => unreachable!() }).collect())
                        .collect()
                }
                _ => continue,
            },
            // The pile sacrificed: any of the player's permanents, as the
            // piles are made, the empty pile and the whole of them too.
            Effect::PilesSacrificed { slot } => match &targets[*slot] {
                Target::Player(p) => {
                    let theirs: Vec<Target> = world.permanents.iter().filter(|(_, m)| m.controller == *p).map(|(id, _)| Target::Object(*id)).collect();
                    subsets(&theirs, theirs.len()).into_iter()
                        .map(|set| set.into_iter().map(|t| match t { Target::Object(id) => id, _ => unreachable!() }).collect())
                        .collect()
                }
                _ => continue,
            },
            Effect::EachPlayerChoosesACreature => {
                let mut picks = vec![Vec::new()];
                for p in [P0, P1] {
                    let theirs = of(p);
                    if !theirs.is_empty() {
                        picks = picks.into_iter().flat_map(|k: Vec<ObjectId>| theirs.iter().map(move |c| [k.clone(), vec![*c]].concat())).collect();
                    }
                }
                picks
            }
            _ => continue,
        };
        if options.is_empty() {
            continue;
        }
        ways = ways.into_iter().flat_map(|w| options.iter().map(move |o| [w.clone(), o.clone()].concat())).collect();
    }
    ways
}

/// What resolving the instant or sorcery `card`, read as `spec`, with
/// `targets` does to `world`: its effects, state-based actions (CR 704.3),
/// and the card put into its owner's graveyard (CR 608.2n).
fn resolve(spec: &Spec, world: &World, targets: &[Target], caster: PlayerId, card: &Printed, id: ObjectId) -> World {
    let mut w = apply(spec, world, targets, caster);
    if spec.permanent {
        // An enchantment: it enters, an Aura attached to what its spell
        // targeted (CR 608.3c), and its static abilities apply from then on.
        let attached = spec.enchants.then(|| targets[0].clone());
        w.permanents.insert(id, Model { attached, statics: spec.statics.clone(), ..Model::printed(card, caster) });
        // Its enters trigger, on the board it entered (CR 603.6a); one with
        // no choices, as the Auras read here have.
        if let Some(trigger) = &spec.etb {
            w.source = Some(id);
            w.state_based_actions();
            let [after] = &trigger_outcomes(trigger, &w, caster)[..] else { panic!("an Aura's enters trigger with choices") };
            w = after.clone();
        }
    }
    w.state_based_actions();
    if !spec.permanent {
        w.graveyard[caster.0 as usize].push(card.name.clone());
    }
    // A spell below that nothing countered resolves next, against the
    // targets it was cast with (CR 405.5, 608.2): Giant Growth, its
    // controller having paid for it.
    while let Some((_, m, targets)) = w.stack.pop() {
        let name = m.name.clone().expect("a spell from a card");
        let spec = read(&cached_oracle()[&name]).expect("a spell the reference reads");
        w = apply(&spec, &w, &targets, m.controller);
        w.state_based_actions();
        w.graveyard[m.owner.0 as usize].push(name);
    }
    w
}

/// Every way the creature spell `card`, read as `spec`, can end once cast:
/// it becomes a permanent with its printed characteristics (CR 608.3a),
/// tapped or with counters as its text says, and its enters trigger, if
/// any, goes on the stack with each set of targets it allows and resolves,
/// each way its controller may choose. No legal target and the trigger is
/// removed (CR 603.3d); a false intervening "if" and it does nothing
/// (603.4).
fn creature_outcomes(spec: &Spec, world: &World, caster: PlayerId, card: &Printed, id: ObjectId) -> Vec<World> {
    // What its entry set off besides its own enters trigger: a death, as a
    // creature that enters with no toughness dies (CR 704.5f), and what
    // watches for one.
    entering_outcomes(spec, world, caster, Model { tapped: spec.enters_tapped, sick: true, ..model_of(spec, card, caster) }, id)
        .into_iter()
        .flat_map(settle_triggers)
        .collect()
}

/// Every way `m`, a creature read as `spec`, can enter the battlefield as
/// `id` under `caster`: a card cast, or a token copy of one (CR 707.2,
/// 111.1), whose copiable text replaces and triggers as it enters just as
/// the card's would (614.1c, 603.6a). A token's name is not observed.
fn entering_outcomes(spec: &Spec, world: &World, caster: PlayerId, mut m: Model, id: ObjectId) -> Vec<World> {
    let mut w = world.clone();
    // A permanent of its caster's that has their creatures enter as a copy
    // of it (Essence of the Wild): the creature enters as that, name and all,
    // whatever copy of its own it would have entered as (the Essence's
    // ruling: "No matter what order these effects are applied, the creature
    // will be a copy of Essence of the Wild when it enters"). Its own
    // counters and enters trigger are not the copy's.
    if world.permanents.values().any(|e| e.controller == caster && e.statics.contains(&Static::CreaturesYouControlEnterAsACopy)) {
        let entering = world.entering(m);
        w.permanents.insert(id, entering);
        w.source = Some(id);
        w.state_based_actions();
        return vec![w];
    }
    // A copy of a creature there before it, or of none: its choice as it
    // enters (CR 614.12a), never itself.
    if spec.may_enter_as_a_copy {
        let mut ways = Vec::new();
        let named = m.name.is_some();
        for entering in std::iter::once(m.clone()).chain(world.permanents.values().filter(|c| c.is_creature())
            // A card copying a token is named as the token is (CR 707.2,
            // 111.4); a token copying anything is observed as a token.
            .map(|c| {
                let mut copy = Model { name: c.name.clone().or_else(|| c.token_name.clone()).filter(|_| named), printed_as: m.name.clone(), tapped: copy_enters_tapped(c), ..copy_of(c, caster) };
                copy_entry_counters(c, world, caster, &mut copy);
                copy
            }))
        {
            let mut w = world.clone();
            w.permanents.insert(id, entering);
            w.source = Some(id);
            w.state_based_actions();
            // A copy has what it copies' enters trigger, which triggers
            // as it enters (CR 707.2, 603.6a).
            w.arrived(id);
            ways.extend(settle_triggers(w));
        }
        return ways;
    }
    entry_counters(spec, world, caster, &mut m);
    w.permanents.insert(id, m);
    w.source = Some(id);
    w.state_based_actions();
    match &spec.etb {
        Some(trigger) if !(trigger.if_morbid && !w.a_creature_died) => trigger_outcomes(trigger, &w, caster),
        _ => vec![w],
    }
}

/// The counters `m`, a creature read as `spec`, enters with under `caster`
/// (CR 614.1c-d, 122.6): its own text's, and a Dearly Departed's in its
/// caster's graveyard.
fn entry_counters(spec: &Spec, world: &World, caster: PlayerId, m: &mut Model) {
    if let (Some(n), true) = (spec.enters_with_counters_if_morbid, world.a_creature_died) {
        let n = i32::try_from(n).expect("a few");
        change(m, n, n);
        m.counters.0 += n as u32;
    }
    if spec.enters_with_x_counters {
        let n = i32::try_from(world.x).expect("a few");
        change(m, n, n);
        m.counters.0 += world.x;
    }
    // A counter for each other permanent of a subtype its caster controls
    // and each card of it in their graveyard (Unbreathing Horde), counted
    // as it enters under them.
    if let Some(t) = &spec.enters_with_a_counter_for_each {
        let n = world.permanents.values().chain(&world.tokens).filter(|o| o.controller == caster && o.subtypes.contains(t)).count()
            + world.yard.values().filter(|c| c.owner == caster && c.subtypes.contains(t)).count();
        let n = i32::try_from(n).expect("a few");
        change(m, n, n);
        m.counters.0 += n as u32;
    }
    // A card in its caster's graveyard that gives their creatures of a
    // subtype a counter as they enter (Dearly Departed), each one.
    let extra = world.yard.values()
        .filter(|c| c.owner == caster)
        .filter_map(|c| c.name.as_ref().and_then(|n| cached_oracle().get(n)))
        .filter_map(|p| read_creature(p).ok()?.from_the_graveyard_enters_with_a_counter)
        .filter(|t| m.subtypes.contains(t))
        .count();
    if extra > 0 {
        let n = i32::try_from(extra).expect("a few");
        change(m, n, n);
        m.counters.0 += n as u32;
    }
}

/// What a permanent card's text reads as, by its type: a creature's, an
/// artifact's, an enchantment's or a land's reading.
fn read_permanent(card: &Printed) -> Option<Spec> {
    if card.has_type("Creature") {
        read_creature(card).ok()
    } else if card.has_type("Artifact") {
        read_artifact(card).ok()
    } else if card.has_type("Enchantment") {
        read_enchantment(card).ok()
    } else if card.has_type("Land") {
        read_land(card).ok()
    } else {
        None
    }
}

/// Card `name`, owned by `owner`, entering the battlefield under
/// `controller` other than by being cast: a new object (CR 400.7), as its
/// text reads, tapped if its text has it enter tapped, with the counters
/// it enters with, and as a copy of a permanent that has its controller's
/// creatures enter as one (614.1c-d). Not yet on the battlefield.
fn arriving(world: &World, name: &str, owner: PlayerId, controller: PlayerId) -> Model {
    let printed = &cached_oracle()[name];
    let mut m = match read_permanent(printed) {
        Some(spec) => {
            let mut m = Model { tapped: spec.enters_tapped, ..model_of(&spec, printed, controller) };
            entry_counters(&spec, world, controller, &mut m);
            m
        }
        None => Model::printed(printed, controller),
    };
    m.owner = owner;
    world.entering(m)
}

/// Whether card `name` may enter as a copy of a creature (Evil Twin).
fn enters_as_a_copy(name: &str) -> bool {
    cached_oracle().get(name).and_then(read_permanent).is_some_and(|s| s.may_enter_as_a_copy)
}

/// Whether card `name`, arriving as `m`, still makes its choice of what to
/// enter as: not if an Essence of the Wild there before it made it a copy
/// of the Essence first, whatever it would have chosen (the Essence's
/// ruling, CR 616.1).
fn still_chooses_copy(name: &str, m: &Model) -> bool {
    enters_as_a_copy(name) && m.name.as_deref() == Some(name)
}

/// Every way the enters triggers of what entered as something resolved can
/// go, once that is done (CR 603.2, 603.3): each permanent that entered and
/// is still there, whose text has an enters trigger whose intervening "if"
/// holds (603.4), is put on the stack by its controller, the active
/// player's first and each player's in any order they choose (101.4,
/// 603.3b), its targets chosen as it is put there (603.3d); then they
/// resolve, last put first, each every way it can. What the resolution of
/// one sets off triggers in turn, and resolves before the rest of them
/// ([`settle_above`]). A token copy triggers as what it copies would
/// (707.2).
fn settle_triggers(w: World) -> Vec<World> {
    settle_triggers_choosing(w, None)
}

/// [`settle_triggers`], with each "you may" of those that trigger now
/// taken (`Some(true)`) or declined (`Some(false)`) rather than both.
fn settle_triggers_choosing(mut w: World, may: Option<bool>) -> Vec<World> {
    // First a legend-rule choice the state-based actions left (CR 704.5j):
    // each of them kept in turn, the rest put into their owners'
    // graveyards together, and the state-based actions checked again
    // before anything is put on the stack (704.3).
    if let Some(group) = w.legend_choices.pop() {
        let there: Vec<ObjectId> = group.into_iter().filter(|id| w.permanents.contains_key(id)).collect();
        if there.len() < 2 {
            return settle_triggers_choosing(w, may);
        }
        return there.iter()
            .flat_map(|keep| {
                let mut way = w.clone();
                way.deaths += 1;
                for id in there.iter().filter(|id| *id != keep) {
                    let creature = way.permanents[id].is_creature();
                    way.leave(*id, Dest::Graveyard);
                    way.a_creature_died |= creature;
                }
                way.state_based_actions();
                settle_triggers_choosing(way, may)
            })
            .collect();
    }
    // First what entered and chooses what to enter as (CR 614.12a): as
    // itself, or as a copy of a creature already on the battlefield, each
    // way, and each then as the rest of this goes.
    if let Some(id) = w.choosing_copy.pop() {
        let entering: BTreeSet<ObjectId> = w.entered.iter().filter_map(|s| match s { Src::Permanent(e) => Some(*e), Src::Token(_) => None }).collect();
        let Some(me) = w.permanents.get(&id).cloned() else { return settle_triggers_choosing(w, may) };
        let mut ways = vec![w.clone()];
        for (_, c) in w.permanents.iter().filter(|(c, m)| m.is_creature() && !entering.contains(c)) {
            let mut way = w.clone();
            let mut copy = Model {
                name: c.name.clone().or_else(|| c.token_name.clone()),
                printed_as: me.name.clone(),
                tapped: copy_enters_tapped(c),
                owner: me.owner,
                ..copy_of(c, me.controller)
            };
            copy_entry_counters(c, &w, me.controller, &mut copy);
            way.permanents.insert(id, copy);
            ways.push(way);
        }
        return ways.into_iter()
            .flat_map(|mut way| {
                way.state_based_actions();
                settle_triggers_choosing(way, may)
            })
            .collect();
    }
    let active = w.active;
    let entered = std::mem::take(&mut w.entered);
    let died = std::mem::take(&mut w.died);
    let left = std::mem::take(&mut w.left);
    let mut triggers: Vec<(Option<ObjectId>, PlayerId, Trigger)> = Vec::new();
    // What a permanent's own text is, its front face's unless it is turned
    // over (CR 712.6d), read from its card.
    let text = |m: &Model| -> Option<Spec> {
        if m.transformed {
            return None;
        }
        m.name.as_ref().or(m.token_name.as_ref()).and_then(|n| cached_oracle().get(n)).and_then(read_permanent)
    };
    // Each permanent that arrived (not cast): each "whenever another ...
    // enters" of a permanent on the battlefield, one arriving beside it
    // among them, that its filter names (CR 603.6a). A spell's own entry
    // the casts that check it read.
    for src in &entered {
        let Src::Permanent(arrived) = src else { continue };
        // As it entered: one that has died since, before the triggers were
        // put on the stack (a Boneyard Wurm returned with the last creature
        // card it counted), triggered them all the same (CR 603.2, 603.6a).
        let Some(m) = w.permanents.get(arrived).or_else(|| died.iter().find(|(d, _, _)| d == arrived).map(|(_, m, _)| m)) else { continue };
        for (watcher, wm) in &w.permanents {
            if let Some(watch) = text(wm).and_then(|s| s.on_enter) {
                if m.matches_from(&watch.entering, wm.controller, watcher == arrived) {
                    triggers.push((Some(*watcher), wm.controller, watch.trigger));
                }
            }
        }
    }
    // Each creature that died: its own dies trigger, and the "whenever ...
    // dies" of each permanent there to see it, on the battlefield now or
    // dying beside it, looking back (CR 603.6c, 603.10a).
    // Each permanent that left without dying: its own "leaves the
    // battlefield" trigger, looking back (CR 603.6c, 603.10a).
    for (gone, last, _) in &left {
        if let Some(t) = text(last).and_then(|s| s.dies).filter(|t| t.on_leaving) {
            triggers.push((Some(*gone), last.controller, *t));
        }
    }
    for (dead, last, when) in &died {
        if let Some(t) = text(last).and_then(|s| s.dies) {
            triggers.push((Some(*dead), last.controller, *t));
        }
        // What watches a death: what is on the battlefield, and what left
        // it in the same event or since, as it last was (CR 603.10a), a
        // creature that died or any other permanent that left. A Gutter
        // Grime sacrificed in one pile with a creature saw it die, and its
        // Ooze, a 0/0 with the Grime gone, lives under a Glorious Anthem.
        let watchers = w.permanents.iter().map(|(id, m)| (*id, m))
            .chain(died.iter().filter(|(_, _, left)| when <= left).map(|(id, m, _)| (*id, m)))
            .chain(left.iter().filter(|(_, _, at)| when <= at).map(|(id, m, _)| (*id, m)));
        for (watcher, m) in watchers {
            if let Some(watch) = text(m).and_then(|s| s.watch) {
                if last.matches_from(&watch.dying, m.controller, watcher == *dead) {
                    triggers.push((Some(watcher), m.controller, watch.trigger));
                }
            }
        }
    }
    for src in entered {
        let (id, m) = match src {
            Src::Permanent(id) => (Some(id), w.permanents.get(&id)),
            Src::Token(i) => (None, w.tokens.get(i)),
        };
        let Some(m) = m else { continue };
        let Some(printed) = m.name.as_ref().or(m.token_name.as_ref()).and_then(|n| cached_oracle().get(n)) else { continue };
        let Some(trigger) = read_creature(printed).ok().and_then(|s| s.etb) else { continue };
        if trigger.if_morbid && !w.a_creature_died {
            continue;
        }
        triggers.push((id, m.controller, *trigger));
    }
    // And what else was set off with them.
    triggers.append(&mut w.set_off);
    // Every "you may" taken, or every one declined, when `may` says so.
    let triggers: Vec<(Option<ObjectId>, PlayerId, Trigger)> = triggers.into_iter()
        .filter(|(_, _, t)| !t.optional || may != Some(false))
        .map(|(id, c, t)| (id, c, Trigger { optional: t.optional && may.is_none(), ..t }))
        .collect();
    if triggers.is_empty() {
        return vec![w];
    }
    // What goes on the stack now may target a token this resolution made
    // (a Pitchburn Devils sacrificed to Stitcher's Apprentice and the
    // Homunculus made just before), or a card put into a graveyard since.
    w.number_tokens();
    w.number_graveyard();
    let (ap, nap): (Vec<_>, Vec<_>) = triggers.iter().partition(|(_, c, _)| *c == active);
    // Two triggers alike (the same ability, of sources alike) end the same
    // in either order, so each order of what differs is tried once: three
    // Doomed Travelers dying to one Blasphemous Act are one order, not six.
    // Not two "leaves the battlefield" triggers that return what each
    // source exiled: alike as the sources are, what each exiled is its own
    // (CR 607.2a).
    let alike = |ts: &[&(Option<ObjectId>, PlayerId, Trigger)]| -> Vec<String> {
        ts.iter().map(|(src, c, t)| {
            let source = src.and_then(|id| w.permanents.get(&id)
                .or_else(|| died.iter().find(|(d, _, _)| *d == id).map(|(_, m, _)| m))
                .or_else(|| left.iter().find(|(d, _, _)| *d == id).map(|(_, m, _)| m)));
            let own = if t.on_leaving { format!("{src:?}") } else { String::new() };
            format!("{c:?} {t:?} {source:?} {own}")
        }).collect()
    };
    let (ap_orders, nap_orders) = (distinct_orders(&alike(&ap)), distinct_orders(&alike(&nap)));
    assert!(ap_orders.len() * nap_orders.len() <= 5040, "more orders of triggers than the reference tries: {}", ap_orders.len() * nap_orders.len());
    let mut out = Vec::new();
    for ap_order in &ap_orders {
        for nap_order in &nap_orders {
            let stack: Vec<&(Option<ObjectId>, PlayerId, Trigger)> = ap_order.iter().map(|&i| ap[i])
                .chain(nap_order.iter().map(|&i| nap[i]))
                .collect();
            out.extend(stack_outcomes(&w, &stack));
        }
    }
    // What was resolving when these were set off is what goes on
    // resolving: an Equipment's equip ability, above which its cost's
    // death trigger resolved, still attaches that Equipment.
    let source = w.source;
    out.into_iter().flat_map(settle_triggers).map(|mut after| { after.source = source; after }).collect()
}

/// Every way `stack`, triggers listed in the order they are put on it
/// (each with its source and controller), can resolve on `world`: targets
/// chosen as each is put there, on the board as it is (CR 603.3d; none
/// legal and it is removed), then each resolved from the top, every way
/// it can, a "may" taken or not and a "may pay" paid each way it can be,
/// a target gone by then left out (608.2b).
fn stack_outcomes(world: &World, stack: &[&(Option<ObjectId>, PlayerId, Trigger)]) -> Vec<World> {
    let mut choices: Vec<Vec<Option<Vec<Target>>>> = vec![Vec::new()];
    for (source, controller, trigger) in stack {
        let mut at = world.clone();
        at.source = *source;
        let sets = target_sets(&trigger.spec, &at, *controller);
        let options: Vec<Option<Vec<Target>>> = if sets.is_empty() { vec![None] } else { sets.into_iter().map(Some).collect() };
        choices = choices.into_iter()
            .flat_map(|c| options.iter().map(move |o| [c.clone(), vec![o.clone()]].concat()))
            .collect();
    }
    let mut out = Vec::new();
    for chosen in choices {
        let mut put = world.with_faces_put();
        put.triggered += u32::try_from(chosen.iter().filter(|c| c.is_some()).count()).expect("a few");
        let mut worlds = vec![put];
        for (k, (source, controller, trigger)) in stack.iter().enumerate().rev() {
            let Some(targets) = &chosen[k] else { continue };
            worlds = worlds.into_iter()
                .flat_map(|mut w| {
                    w.source = *source;
                    let paid = match &trigger.pay {
                        Some(cost) => ways_to_pay(&w, *controller, cost),
                        None => vec![w.clone()],
                    };
                    let settled = |mut after: World| {
                        after.state_based_actions();
                        settle_above(after)
                    };
                    // With every target it chose gone by now, it does
                    // nothing (CR 608.2b): a Pitchburn Devils' 3 damage at
                    // a creature that a trigger above it has killed.
                    let chosen: Vec<(&Target, &Slot)> = targets.iter().zip(&trigger.spec.slots)
                        .filter(|(_, slot)| !matches!(slot, Slot::This))
                        .collect();
                    let gone = !chosen.is_empty() && chosen.iter().all(|(t, slot)| match (t, slot) {
                        (Target::Object(o), Slot::GraveyardCard { .. }) => !w.yard.contains_key(o),
                        (Target::Object(o), _) => !w.permanents.contains_key(o),
                        _ => false,
                    });
                    let mut out: Vec<World> = match &trigger.native {
                        Some(native) => native_outcomes(native, &w).into_iter().flat_map(settled).collect(),
                        None if gone => vec![w.clone()],
                        None => paid.iter()
                            .flat_map(|paid| resolution_ways(&trigger.spec, paid, targets, *controller))
                            .flat_map(|way| settled(apply(&trigger.spec, &way, targets, *controller)))
                            .collect(),
                    };
                    if trigger.optional || paid.is_empty() {
                        out.push(w);
                    }
                    out
                })
                .collect();
        }
        out.extend(worlds);
    }
    out.into_iter().map(|mut w| { w.faces_put.clear(); w }).collect()
}

/// Every way a trigger combat damage set off resolves on `w` ([`Native`]).
fn native_outcomes(native: &Native, w: &World) -> Vec<World> {
    let mut after = w.clone();
    match native {
        Native::DamagedPlayer { attacker, as_it_was, dealt } => {
            // The cards a "draw a card" of it takes are any of a library
            // shuffled before it (CR 701.24a): a Bitterheart Witch that
            // died in the same damage step, her search resolved above a
            // Sturmgeist's draw.
            let draws: usize = as_it_was.combat.on_damage_to_player.iter()
                .map(|e| if let OnPlayerDamage::Draw(k) = e { *k } else { 0 })
                .sum();
            let libraries = if draws > 0 && after.shuffled[0] && after.library[0].len() > 1 {
                tops(&after.library[0], draws.min(after.library[0].len()))
            } else {
                vec![after.library[0].clone()]
            };
            let random = libraries.len() > 1;
            libraries.into_iter()
                .map(|library| {
                    let mut drawn = World { randomized: after.randomized || random, ..after.clone() };
                    drawn.library[0] = library;
                    on_damage_to_player(&mut drawn, *attacker, as_it_was, *dealt);
                    drawn
                })
                .collect()
        }
        Native::CounterOn(src) => {
            if let Some(m) = src.model_mut(&mut after) {
                change(m, 1, 1);
                m.counters.0 += 1;
            }
            vec![after]
        }
        Native::Draw(p) => {
            // Any card of a library shuffled before it (CR 701.24a).
            let p = p.0 as usize;
            let tops = if after.shuffled[p] && after.library[p].len() > 1 { tops(&after.library[p], 1) } else { vec![after.library[p].clone()] };
            let random = tops.len() > 1;
            tops.into_iter()
                .map(|library| {
                    let mut drawn = World { randomized: after.randomized || random, ..after.clone() };
                    drawn.library[p] = library;
                    let card = drawn.library[p].remove(0);
                    drawn.hand[p].push(card);
                    drawn
                })
                .collect()
        }
        Native::BlockDamage { source, as_it_was, other, n } => {
            let from = after.permanents.get(source).cloned().unwrap_or_else(|| (**as_it_was).clone());
            if let Some(m) = after.permanents.get_mut(other).filter(|m| !protected(m, &from)) {
                if deal(m, *n) {
                    m.deathtouched |= has(&from, Keyword::Deathtouch);
                }
            }
            vec![after]
        }
        Native::Staked(other) => {
            if after.permanents.get(other).is_some_and(|m| !has(m, Keyword::Indestructible)) {
                after.leave(*other, Dest::Graveyard);
                after.a_creature_died = true;
            }
            vec![after]
        }
        // Each flip won or lost (CR 705.2): the creature destroyed, if it
        // is still there, or not; none once a player has lost, the game
        // over before the trigger resolves (704.5a, 104.2a).
        Native::FlipToDestroy(id) => {
            if after.life.iter().any(|l| *l <= 0) || !after.permanents.contains_key(id) {
                return vec![after];
            }
            let mut won = after.clone();
            // Abattoir Ghoul's "dies" is any death, this destruction too.
            let gains = won.gained_if_it_dies(*id);
            if won.destroy(*id) {
                for (p, n) in gains {
                    won.life[p.0 as usize] += n;
                }
            }
            vec![after, won]
        }
    }
}

/// What a resolution set off, settled before anything still on the stack
/// under it resolves: a trigger goes on the stack the next time a player
/// would receive priority (CR 603.3b), above what is there, and the top of
/// the stack resolves first (405.5, 608.1). A Fiend Hunter that dies with
/// its enters ability still on the stack returns nothing as it leaves, and
/// then exiles its target for good (its ruling of 2018-12-07). The faces
/// noted for what is still on the stack are kept (701.27g).
fn settle_above(mut w: World) -> Vec<World> {
    let faces = std::mem::take(&mut w.faces_put);
    settle_triggers(w).into_iter().map(|mut w| { w.faces_put.clone_from(&faces); w }).collect()
}

/// The permanent `card`, read as `spec`, under `controller`: its printed
/// characteristics and what its text says it is.
fn model_of(spec: &Spec, card: &Printed, controller: PlayerId) -> Model {
    Model {
        controller,
        counts_creatures: spec.pt_is_creatures_you_control,
        counts_creature_cards: spec.pt_is_creature_cards,
        counts_hand: spec.pt_is_cards_in_hand,
        combat: spec.combat.clone(),
        statics: spec.statics.clone(),
        other_face: Model::back_face(card, controller),
        ..Model::printed(card, controller)
    }
}

/// Every way the turn of `active` can begin on `world`, where `id` is the
/// permanent read as `spec`: the cleanup step of the turn before removes
/// damage (CR 514.2) and the turn's morbid (700.4); the untap step untaps
/// the active player's permanents (502.3); the upkeep trigger, if its text
/// says this is its upkeep, resolves each way it can (503.1a, 603.3); and
/// the active player draws (504.1). The cleanup also ends "until end of
/// turn" effects and regeneration shields, and mana empties between steps
/// (514.2, 500.5).
fn next_turn_outcomes(spec: &Spec, world: &World, id: ObjectId, active: PlayerId) -> Vec<World> {
    let mut w = world.clone();
    w.active = active;
    for m in w.permanents.values_mut().chain(w.tokens.iter_mut()) {
        m.damage = 0;
        m.deathtouched = false;
        m.temp = (0, 0);
        m.temp_keywords.clear();
        m.temp_lost.clear();
        m.temp_protection_from_non.clear();
        m.temp_restricted.clear();
        m.shields = 0;
        if let Some(owner) = m.stolen_from.take() {
            m.controller = owner;
        }
        // Under the player whose turn begins since it began (CR 302.6).
        if m.controller == active {
            m.sick = false;
        }
        if m.controller == active && !restricted(m, Restriction::DoesntUntap) {
            m.tapped = false;
        }
    }
    // Mana empties as each step ends (CR 500.5).
    w.pool = [BTreeMap::new(), BTreeMap::new()];
    w.prevent_combat_damage_except.clear();
    w.damaged_by_life_gainers.clear();
    w.a_creature_died = false;
    w.source = Some(id);
    let me = w.permanents.get(&id);
    let controller = me.map_or(P0, |m| m.controller);
    let whose = match spec.upkeep.as_deref() {
        Some(Upkeep { enchanted_player: true, .. }) => match me.and_then(|m| m.attached.clone()) {
            Some(Target::Player(p)) => Some(p),
            _ => None,
        },
        Some(_) => Some(controller),
        None => None,
    };
    let worlds = match spec.upkeep.as_deref() {
        Some(upkeep) if whose == Some(active) => triggers_outcomes(&[&upkeep.trigger], &w, controller),
        _ => vec![w],
    };
    worlds.into_iter()
        .map(|mut w| {
            let a = active.0 as usize;
            let card = w.library[a].remove(0);
            w.hand[a].push(card);
            w
        })
        .collect()
}

/// Every way the end step of `active`'s turn can go on `world`, where `id`
/// is the permanent read as `spec`, which `attacked` this turn or did not:
/// its end-step trigger, if its text says this is its end step and its
/// intervening "if" holds, resolves each way it can (CR 603.2b, 603.4).
/// Mana empties as the main phase ends (500.5).
fn end_step_outcomes(spec: &Spec, world: &World, id: ObjectId, active: PlayerId, attacked: bool) -> Vec<World> {
    let mut w = world.clone();
    w.active = active;
    w.pool = [BTreeMap::new(), BTreeMap::new()];
    w.source = Some(id);
    let controller = w.permanents.get(&id).map_or(P0, |m| m.controller);
    match spec.end_step.as_deref() {
        Some(end) if (end.each || controller == active) && (!end.trigger.if_morbid || w.a_creature_died)
            && !(end.unless_attacked && attacked) =>
        {
            triggers_outcomes(&[&end.trigger], &w, controller)
        }
        _ => vec![w],
    }
}

/// Every way `trigger`, controlled by `caster`, can resolve on `world`:
/// each set of targets it allows, and declining when it says "you may". No
/// legal target and it is removed from the stack (CR 603.3d).
fn trigger_outcomes(trigger: &Trigger, world: &World, caster: PlayerId) -> Vec<World> {
    let sets = target_sets(&trigger.spec, world, caster);
    if sets.is_empty() {
        return vec![world.clone()];
    }
    let mut put = world.with_faces_put();
    put.triggered += 1;
    let mut out = Vec::new();
    for targets in sets {
        // A "may" with a cost is taken only if it can be paid, each way it
        // can be.
        let paid = match &trigger.pay {
            Some(cost) => ways_to_pay(&put, caster, cost),
            None => vec![put.clone()],
        };
        for paid in &paid {
            for way in resolution_ways(&trigger.spec, paid, &targets, caster) {
                let mut after = apply(&trigger.spec, &way, &targets, caster);
                after.state_based_actions();
                out.extend(settle_triggers(after));
            }
        }
        if trigger.optional || paid.is_empty() {
            out.push(put.clone());
        }
    }
    out.into_iter().map(|mut w| { w.faces_put.clear(); w }).collect()
}

/// Every way `player` can pay `cost` on `world` while something resolves
/// (CR 608.2g, 601.2g-h): with mana from their pool and from activating
/// the mana abilities of untapped lands and artifacts they control that
/// cost nothing but {T}, a set of those from which none could be left out;
/// generic last, from what the pips leave. None of them if it cannot be
/// paid. Floating mana enough on its own is the one way.
fn ways_to_pay(world: &World, player: PlayerId, cost: &ManaCost) -> Vec<World> {
    // Its lands', artifacts' and creatures' mana abilities (CR 605.1a). A
    // creature may tap for one only if it has been under its controller
    // since the turn began (302.6): not one that arrived this turn, an
    // Avacyn's Pilgrim returned beside the Mentor of the Meek whose trigger
    // asks for {1}.
    let sources: Vec<(ObjectId, Vec<Vec<(ManaType, u32)>>)> = world.permanents.iter()
        .filter(|(_, m)| m.controller == player && !m.tapped && !(m.sick && m.is_creature()))
        .flat_map(|(id, m)| {
            let spec = m.name.as_ref().and_then(|n| cached_oracle().get(n)).and_then(read_permanent);
            spec.into_iter()
                .flat_map(|s| s.mana)
                .filter(|a| a.cost == 0)
                .map(move |a| (*id, a.options))
        })
        .collect();
    // Each source left alone, or tapped for one of what one of its
    // abilities makes.
    let mut plans: Vec<Vec<(ObjectId, &Vec<(ManaType, u32)>)>> = vec![Vec::new()];
    let mut by_source: BTreeMap<ObjectId, Vec<&Vec<(ManaType, u32)>>> = BTreeMap::new();
    for (id, options) in &sources {
        by_source.entry(*id).or_default().extend(options);
    }
    for (id, options) in &by_source {
        plans = plans.into_iter()
            .flat_map(|plan| std::iter::once(plan.clone()).chain(options.iter().map(move |o| [plan.clone(), vec![(*id, *o)]].concat())))
            .collect();
    }
    let paid = |plan: &[(ObjectId, &Vec<(ManaType, u32)>)]| {
        let mut w = world.clone();
        for (id, made) in plan {
            w.permanents.get_mut(id).expect("a source").tapped = true;
            for (t, n) in made.iter() {
                *w.pool[player.0 as usize].entry(*t).or_insert(0) += n;
            }
        }
        paid_from_pool(&w, player, cost)
    };
    plans.iter()
        .filter(|plan| (0..plan.len()).all(|k| paid(&[&plan[..k], &plan[k + 1..]].concat()).is_none()))
        .filter_map(|plan| paid(plan))
        .collect()
}

/// `world` with `cost` paid from `player`'s mana pool, generic from what is
/// left once the coloured pips are paid (CR 118.3, 601.2h); None if it
/// cannot be.
fn paid_from_pool(world: &World, player: PlayerId, cost: &ManaCost) -> Option<World> {
    let mut w = world.clone();
    let pool = &mut w.pool[player.0 as usize];
    let mut generic = 0;
    for sym in &cost.symbols {
        match sym {
            ManaSymbol::Colored(c) => {
                let n = pool.get_mut(&ManaType::from(*c)).filter(|n| **n > 0)?;
                *n -= 1;
            }
            ManaSymbol::Generic(n) => generic += n,
            other => panic!("no trigger read here costs {other:?}"),
        }
    }
    for _ in 0..generic {
        let (_, n) = pool.iter_mut().find(|(_, n)| **n > 0)?;
        *n -= 1;
    }
    Some(w)
}

/// Every way `triggers`, controlled by `caster` and set off at once, can
/// resolve on `world`: put on the stack in each order (CR 603.3b), each
/// with every set of targets it allows chosen as it goes there, or removed
/// if it has none (603.3d), and resolved last first, state-based actions
/// after each (704.3); each "you may" taken or declined. Their targets are
/// players or their own source, which stay legal.
fn triggers_outcomes(triggers: &[&Trigger], world: &World, caster: PlayerId) -> Vec<World> {
    if let [trigger] = triggers {
        return trigger_outcomes(trigger, world, caster);
    }
    assert!(triggers.iter().all(|t| t.spec.slots.iter().all(|s| matches!(s, Slot::Player | Slot::Opponent | Slot::PlayerOrPlaneswalker | Slot::This))),
        "simultaneous triggers here target players or their source");
    let mut out = Vec::new();
    for order in permutations(triggers.len()) {
        let mut choices: Vec<Vec<Option<Vec<Target>>>> = vec![Vec::new()];
        for &i in &order {
            let sets = target_sets(&triggers[i].spec, world, caster);
            let options: Vec<Option<Vec<Target>>> = if sets.is_empty() { vec![None] } else { sets.into_iter().map(Some).collect() };
            choices = choices.into_iter()
                .flat_map(|c| options.iter().map(move |o| [c.clone(), vec![o.clone()]].concat()))
                .collect();
        }
        for chosen in choices {
            let mut put = world.with_faces_put();
            put.triggered += u32::try_from(chosen.iter().filter(|c| c.is_some()).count()).expect("a few");
            let mut worlds = vec![put];
            for (k, &i) in order.iter().enumerate().rev() {
                let Some(targets) = &chosen[k] else { continue };
                let trigger = triggers[i];
                // Each with every way it can resolve, on the board the
                // ones before it left: a discard chooses from the hand as
                // it is by then.
                worlds = worlds.into_iter()
                    .flat_map(|w| {
                        let mut out: Vec<World> = resolution_ways(&trigger.spec, &w, targets, caster).iter()
                            .flat_map(|way| {
                                let mut after = apply(&trigger.spec, way, targets, caster);
                                after.state_based_actions();
                                settle_above(after)
                            })
                            .collect();
                        if trigger.optional {
                            out.push(w);
                        }
                        out
                    })
                    .collect();
            }
            out.extend(worlds);
        }
    }
    out.into_iter().map(|mut w| { w.faces_put.clear(); w }).collect()
}

/// Every way the creatures `dying` dying at once on `world` can end:
/// lethal damage, state-based actions put them into their owners'
/// graveyards (CR 704.5g), and the triggers those deaths set off resolve
/// each way they can (each dying creature's dies trigger, and each
/// "whenever ... dies" of a permanent there to see it, [`settle_triggers`]).
/// With `may`, each "you may" is taken, or each declined.
fn death_outcomes(world: &World, dying: &[ObjectId], may: Option<bool>) -> Vec<World> {
    let mut w = world.clone();
    w.refresh();
    for id in dying {
        let lethal = w.pt_of(&w.permanents[id]).1.expect("a creature").max(1);
        w.permanents.get_mut(id).expect("the creature is on the battlefield").damage = u32::try_from(lethal).expect("positive");
    }
    w.died.clear();
    w.state_based_actions();
    assert!(dying.iter().all(|id| !w.permanents.contains_key(id)), "lethal damage kills them");
    settle_triggers_choosing(w, may)
}

// ---- the engine side ----

/// The colorless mana floated for an {X}: every X from 0 to it is tried,
/// each paid from the pool alone, so no question of which source to tap
/// arises.
const X_FLOAT: u32 = 3;

/// Mana for exactly `cost` in `player`'s pool: each coloured pip of its
/// colour, generic as colorless, less `cheaper` generic, and `X_FLOAT`
/// colorless for an {X}.
fn fund(state: &mut GameState, player: PlayerId, cost: &ManaCost, cheaper: u32) {
    let pool = &mut state.get_player_mut(player).mana_pool;
    for sym in &cost.symbols {
        match sym {
            ManaSymbol::Colored(c) => pool.add(ManaType::from(*c), 1),
            ManaSymbol::Generic(n) => pool.add(ManaType::Colorless, n.saturating_sub(cheaper)),
            ManaSymbol::X => pool.add(ManaType::Colorless, X_FLOAT),
            other => panic!("no card read here costs {other:?}"),
        }
    }
}

/// The target sets the engine offers for casting `spell`, sorted: what
/// its row in the legal actions says (CR 601.2c), and for a spell that
/// asks at cast time, every path through the questions it asks.
fn offered(state: &GameState, registry: &CardRegistry, spell: ObjectId) -> Result<Vec<Vec<Target>>, String> {
    offered_as(state, registry, spell, None)
}

/// [`offered`], for the cast for the alternative cost `flashback` when it
/// is given.
fn offered_as(state: &GameState, registry: &CardRegistry, spell: ObjectId, flashback: Option<&ManaCost>) -> Result<Vec<Vec<Target>>, String> {
    let legal = engine::legal_actions(state, registry);
    let Some(row) = legal.castable_spells.iter().find(|c| c.object_id == spell && c.is_flashback == flashback.is_some()) else {
        return Ok(Vec::new());
    };
    let mut sets = match &row.target_spec {
        CastTargetSpec::NoTargets => vec![Vec::new()],
        CastTargetSpec::SingleTarget(options) => options.iter().map(|t| vec![t.clone()]).collect(),
        CastTargetSpec::TwoTargets { first, second, second_min: 1, second_max: 1 } => first.iter().zip(second)
            .flat_map(|(a, bs)| bs.iter().map(move |b| vec![a.clone(), b.clone()]))
            .collect(),
        // An "up to" second slot: each set of it after each first target.
        CastTargetSpec::TwoTargets { first, second, second_min, second_max } => first.iter().zip(second)
            .flat_map(|(a, bs)| {
                let mut bs = bs.clone();
                bs.sort_by_key(target_key);
                subsets(&bs, *second_max).into_iter()
                    .filter(|set| set.len() >= *second_min)
                    .map(|set| [vec![a.clone()], set].concat())
                    .collect::<Vec<_>>()
            })
            .collect(),
        CastTargetSpec::ChosenAtCast => {
            let asked = engine::submit_action(state, &cast_for(spell, Vec::new(), flashback), registry);
            asked_at_cast(&asked, registry)?
        }
    };
    sets.sort_by_key(|s| s.iter().map(target_key).collect::<Vec<_>>());
    sets.dedup();
    Ok(sets)
}

/// The cast of `spell` at `targets`, for its flashback cost when one is
/// given.
fn cast_for(spell: ObjectId, targets: Vec<Target>, flashback: Option<&ManaCost>) -> Action {
    Action::CastSpell {
        object_id: spell, targets, sacrifice: None, exile_count: None, exile_ids: vec![],
        alternative_cost: flashback.cloned(), tap_plan: vec![],
    }
}

/// Every target set reachable by answering the cast-time target questions
/// as a player would: one target at a time for a single slot, and any set
/// the question allows for an "up to" slot.
fn asked_at_cast(state: &GameState, registry: &CardRegistry) -> Result<Vec<Vec<Target>>, String> {
    match &state.awaiting_action {
        None => Ok(vec![Vec::new()]),
        Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseTargetSet { options, min, max, by_count, .. }, .. })
            if by_count.is_empty() =>
        {
            let mut sorted = options.clone();
            sorted.sort_by_key(target_key);
            let mut sets = Vec::new();
            for answer in subsets(&sorted, *max).into_iter().filter(|s| s.len() >= *min) {
                let next = engine::submit_action(state, &Action::ResolveChoice {
                    choice: ResolvedChoice::ChosenTargetSet(answer.clone()),
                }, registry);
                for rest in asked_at_cast(&next, registry)? {
                    sets.push([answer.clone(), rest].concat());
                }
            }
            Ok(sets)
        }
        Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseTargetSet { by_count, .. }, .. }) => {
            let mut sets = Vec::new();
            for (count, list) in by_count {
                let mut sorted = list.clone();
                sorted.sort_by_key(target_key);
                for answer in subsets(&sorted, *count).into_iter().filter(|s| s.len() == *count) {
                    let next = engine::submit_action(state, &Action::ResolveChoice {
                        choice: ResolvedChoice::ChosenTargetSet(answer.clone()),
                    }, registry);
                    for rest in asked_at_cast(&next, registry)? {
                        sets.push([answer.clone(), rest].concat());
                    }
                }
            }
            Ok(sets)
        }
        Some(other) => Err(format!("the cast asks {other:?}, which no template reads")),
    }
}

/// An answer to a question the engine asks after the cast: a target for a
/// trigger or a "you may" (`None` declines), or yes or no.
#[derive(Debug, Clone)]
enum Answer {
    Target(Option<Target>),
    YesNo(bool),
    /// An option by its place, as a combat damage assignment is answered.
    Index(usize, String),
    /// The cards exiled to pay a cost.
    Exile(Vec<ObjectId>),
    /// The order simultaneous triggers go on the stack, first to last.
    Order(Vec<usize>),
    /// The value of X, paid from floating colorless mana.
    X(u32),
    /// The card a search finds, or none (CR 701.23b).
    Found(Option<ObjectId>),
    /// A card chosen from a hand, as a discard is.
    Card(ObjectId),
    /// A set of permanents chosen, as a cost's creatures to tap are.
    Objects(Vec<ObjectId>),
}

/// A combat to declare: who attacks whom, a player or a planeswalker
/// (CR 506.3, 508.1b), and who blocks whom.
type Combat = (Vec<(ObjectId, Target)>, Vec<(ObjectId, ObjectId)>);

/// How far a scripted game is played.
#[derive(Clone, Copy)]
enum Scene<'a> {
    /// Until the stack is empty in the step it stands in.
    Main,
    /// From the main phase through a combat, declared as given, to the
    /// main phase after.
    Combat(&'a Combat),
    /// On through the end of the turn into a step of the next, the stack
    /// empty there; no one attacks.
    Until(Step),
    /// The same, for a step the turn it starts in also has.
    NextTurn(Step),
}

/// Where a scripted game stopped.
enum Played {
    /// The stack emptied: the game at rest.
    Done(Box<GameState>),
    /// The engine asked a question the script had no answer left for:
    /// every answer it allows.
    Asks(Vec<Answer>),
}

/// A question the engine asked as a game was played: of what kind, of
/// whom, and on behalf of which object.
#[derive(Clone, Debug)]
struct Question {
    kind: String,
    player: PlayerId,
    source: ObjectId,
    /// Which game it was asked in: each `play_from` is one.
    run: usize,
    active: PlayerId,
}

thread_local! {
    /// Every question [`play_from`] met on this thread, in the order met,
    /// for the test running on it to read back with [`questions_asked`].
    static ASKED: std::cell::RefCell<Vec<Question>> = const { std::cell::RefCell::new(Vec::new()) };
    /// How many games [`play_from`] has played on this thread.
    static RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Whether a [`questions_asked`] is reading the questions back: only
    /// then are they kept, or a combat test's hundreds of thousands of
    /// questions pile up unread.
    static RECORDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What `play` returns, and every question asked while it played: the
/// endings, as a set, hide who answered.
fn questions_asked<T>(play: impl FnOnce() -> T) -> (T, Vec<Question>) {
    ASKED.with(|a| a.borrow_mut().clear());
    RECORDING.with(|r| r.set(true));
    let played = play();
    RECORDING.with(|r| r.set(false));
    (played, ASKED.with(|a| std::mem::take(&mut *a.borrow_mut())))
}

/// Every effect of `spec`, its modes' and the ones it nests ("if a
/// creature card was discarded this way, ...").
fn all_effects(spec: &Spec) -> Vec<&Effect> {
    let mut all = Vec::new();
    for effect in spec.effects.iter().chain(spec.modes.iter().flat_map(|m| &m.effects)) {
        all.push(effect);
        match effect {
            Effect::IfDiscardedCreature(inner) => all.extend(all_effects(inner)),
            Effect::TokenIfCreatureCard(inner) => all.push(inner),
            _ => {}
        }
    }
    all
}

/// Who the text has answer a question of `kind` asked on behalf of the
/// card: its controller, "you" (CR 608.2d), and the players its effects
/// name to choose — the target player who discards, sacrifices or exiles
/// from their graveyard, each player, the countered spell's controller who
/// may pay (CR 118.12), the destroyed land's controller who may search.
/// `None` for a question the text does not settle: the order of
/// triggers, which each player puts on the stack for their own (603.3b),
/// and which of two replacements applies, the affected player's (616.1).
fn choosers(spec: &Spec, targets: &[Target], world: &World, you: PlayerId, kind: &str) -> Option<BTreeSet<PlayerId>> {
    // A slot not given is a target chosen as a trigger went on the stack,
    // which the caller does not know: either player.
    let player = |slot: usize| match targets.get(slot) {
        Some(Target::Player(p)) => vec![*p],
        Some(_) => Vec::new(),
        None => vec![P0, P1],
    };
    // A spell's controller, as it stood on the stack before this resolved.
    let spells = |slot: usize| match targets.get(slot) {
        Some(Target::Object(id)) => world.stack.iter().find(|(s, _, _)| s == id).map(|(_, m, _)| m.controller).into_iter().collect(),
        Some(_) => Vec::new(),
        None => vec![P0, P1],
    };
    let effects = all_effects(spec);
    let mut who: BTreeSet<PlayerId> = BTreeSet::new();
    let mut yours = true;
    for effect in &effects {
        let named = match (kind, effect) {
            ("ChooseCardFromHand", Effect::ThatPlayerDiscards { slot }) => spells(*slot),
            ("ChooseCardFromHand", Effect::PlayerDiscards { slot, .. }) => player(*slot),
            ("ChooseCardFromHand", Effect::EachPlayerDiscards)
            | ("ChooseTarget", Effect::EachPlayerChoosesACreature) => vec![P0, P1],
            ("ChooseTarget", Effect::SacrificeOfTheirChoice { slot } | Effect::PlayerExilesFromGraveyard { slot }) => player(*slot),
            ("ChooseTarget" | "ChooseFromLibrary" | "YesNo", Effect::SearchForBasicLand { of: Some(of), .. }) => match targets.get(*of) {
                Some(_) => vec![searcher(world, targets, Some(*of), you)],
                None => vec![P0, P1],
            },
            // Curse of Oblivion's "that player exiles two cards from their
            // graveyard", that player's to choose.
            ("ChooseObjectSet", Effect::ExileFromGraveyard { slot, .. }) => player(*slot),
            ("PayOrNot", Effect::CounterUnlessPays { slot, .. }) => spells(*slot),
            // Liliana of the Veil's controller divides; the target player
            // picks the pile they sacrifice.
            ("ChoosePile", Effect::PilesSacrificed { slot }) => player(*slot),
            _ => continue,
        };
        // A question the text gives to players it names is theirs alone;
        // the controller answers the ones it gives to no one.
        yours = false;
        who.extend(named);
    }
    match kind {
        "ChooseTriggerOrder" | "ChooseDamageEffect" => None,
        _ => {
            if yours {
                who.insert(you);
            }
            Some(who)
        }
    }
}

/// What `spec`'s triggers do, as one text: the questions a permanent
/// asks as its triggers resolve.
fn triggers_text(spec: &Spec) -> Spec {
    let triggers = spec.etb.iter().chain(&spec.dies).map(|t| &**t)
        .chain(spec.upkeep.iter().map(|u| &u.trigger))
        .chain(spec.end_step.iter().map(|e| &e.trigger))
        .chain(spec.watch.iter().map(|w| &w.trigger))
        .chain(spec.on_cast.iter().map(|w| &w.trigger))
        .chain(spec.on_enter.iter().map(|w| &w.trigger));
    Spec { effects: triggers.flat_map(|t| t.spec.effects.clone()).collect(), ..Spec::default() }
}

/// The first question asked on behalf of `source` of a player the text
/// does not have answer it.
fn wrong_chooser(spec: &Spec, targets: &[Target], world: &World, you: PlayerId, source: ObjectId, asked: &[Question]) -> Option<String> {
    let mine: Vec<&Question> = asked.iter().filter(|a| a.source == source).collect();
    let wrong = mine.iter().find_map(|a| {
        let who = choosers(spec, targets, world, you, &a.kind)?;
        (!who.contains(&a.player)).then(|| format!("p{} is asked the {} question, which the text has {} answer",
            a.player.0, a.kind, who.iter().map(|p| format!("p{}", p.0)).collect::<Vec<_>>().join(" or ")))
    });
    // What each player chooses, the active player chooses first (CR
    // 101.4): in no game is the other player asked such a question before
    // the active player is.
    let each = |kind: &str| all_effects(spec).iter().any(|e| matches!((kind, e),
        ("ChooseCardFromHand", Effect::EachPlayerDiscards) | ("ChooseTarget", Effect::EachPlayerChoosesACreature)));
    wrong.or_else(|| mine.iter().enumerate().find_map(|(i, later)| {
        let early = mine[..i].iter().find(|q| q.run == later.run && q.kind == later.kind && q.player != q.active)?;
        (each(&later.kind) && later.player == later.active)
            .then(|| format!("p{} is asked the {} question before p{}, the active player (CR 101.4)", early.player.0, later.kind, later.active.0))
    }))
}

/// Cast `spell` at `targets` and play on until the stack is empty, both
/// players passing priority (CR 117.4, 608.1): the engine's own game loop,
/// state-based actions and triggers and all. The questions asked after the
/// cast are answered from `script`, in order.
fn play(state: &GameState, registry: &CardRegistry, spell: Option<ObjectId>, targets: Vec<Target>, script: &[Answer]) -> Result<Played, String> {
    play_from(state, registry, spell, targets, None, Scene::Main, script)
}

/// [`play`], starting with `first` instead of a cast when it is given: an
/// activation, as the engine offered it.
/// It is played as far as `scene` says.
fn play_from(state: &GameState, registry: &CardRegistry, spell: Option<ObjectId>, targets: Vec<Target>, first: Option<Action>, scene: Scene, script: &[Answer]) -> Result<Played, String> {
    RUNS.with(|r| r.set(r.get() + 1));
    let mut state = state.clone();
    // Every pass the loop would make for a player with nothing to do is
    // shown here, so that a game that comes to rest in the step it began
    // in stops there, and not where the next player is next asked, a turn
    // later, its untap and draw done: what it rests as is what is read.
    state.observe_every_submit = true;
    // A spell that asks for its targets at cast time is cast bare, and each
    // question answered in turn as a player answers them: one target for a
    // single slot, the whole set for an "up to" slot.
    let asks = engine::legal_actions(&state, registry).castable_spells.iter()
        .any(|c| Some(c.object_id) == spell && matches!(c.target_spec, CastTargetSpec::ChosenAtCast));
    let mut answers: std::collections::VecDeque<Target> = if asks { targets.iter().cloned().collect() } else { Default::default() };
    // Until the cast's own questions are answered; an "up to" set may be
    // empty and is still an answer.
    let mut answering_cast = asks;
    // No spell: the game is played on from where it stands, as after a
    // death, which the loop handles before it asks anyone anything.
    let mut cast = first.or_else(|| spell.map(|spell| cast_action(spell, if asks { Vec::new() } else { targets })));
    // A first target and an "up to" set after it (Memory's Journey's player,
    // then their cards): the cast names the first, and its question the
    // rest, the first fixed (CR 601.2c).
    if let Some(Action::CastSpell { object_id, targets, alternative_cost, .. }) = cast.as_mut() {
        let up_to_after = engine::legal_actions(&state, registry).castable_spells.iter()
            .any(|c| c.object_id == *object_id && c.is_flashback == alternative_cost.is_some()
                && matches!(c.target_spec, CastTargetSpec::TwoTargets { second_min, second_max, .. } if (second_min, second_max) != (1, 1)));
        if up_to_after && !targets.is_empty() {
            answers = targets.split_off(1).into_iter().collect();
            answering_cast = true;
        }
    }
    let mut script = script.iter();
    let mut trouble = None;
    let mut unanswered = None;
    let mut decisions = 0;
    let mut declared = None;
    let turn = state.turn_number;
    let step = state.step;
    engine::run_game_loop(&mut state, registry, |s: &GameState, _acting: PlayerId, legal: &engine::LegalActions| {
        if !legal.is_observed_pass() {
            decisions += 1;
        }
        if let Some(c) = cast.take() {
            return c;
        }
        // In the main phase: a player with nothing left to do is passed for,
        // and the game goes on; the first question in a later step means
        // the stack emptied where it started.
        if matches!(scene, Scene::Main) && (s.step != step || s.turn_number != turn) && s.stack.is_empty() {
            return Action::AbandonGame;
        }
        if decisions > 40 {
            trouble = Some("the game did not come to rest".to_string());
            return Action::AbandonGame;
        }
        if let Some(prompt) = &legal.combat_prompt {
            let (attackers, mut blocks) = match scene {
                Scene::Combat((attackers, blocks)) => (attackers.clone(), blocks.clone()),
                _ => (Vec::new(), Vec::new()),
            };
            // The blocks are chosen before the attack is, and what triggers
            // on it may have taken a creature of them away: that one is not
            // there to be named. A block of two that are there the engine
            // must take, and one asked for again it has refused.
            let there = |id: ObjectId| s.objects.get(&id).is_some_and(|o| o.zone == Zone::Battlefield);
            blocks.retain(|&(b, a)| there(b) && there(a));
            if declared == Some((s.turn_number, s.step)) {
                trouble = Some(format!("the declaration is refused in the {:?} step: {attackers:?}, {blocks:?}", s.step));
                return Action::AbandonGame;
            }
            declared = Some((s.turn_number, s.step));
            return match prompt {
                CombatPrompt::ChooseAttackers { .. } => Action::DeclareAttackers {
                    attackers: attackers.iter().filter_map(|(a, t)| match t { Target::Player(p) => Some((*a, *p)), _ => None }).collect(),
                    planeswalker_attacks: attackers.iter().filter_map(|(a, t)| match t { Target::Object(w) => Some((*a, *w)), _ => None }).collect(),
                },
                CombatPrompt::ChooseBlockers { .. } => Action::DeclareBlockers { assignments: blocks },
            };
        }
        // Who is asked, on behalf of what, for the test to read back
        // ([`questions_asked`]); and an attacker's combat damage, which is
        // the attacking player's to divide (CR 510.1c), and only the
        // active player attacks.
        if let (Some(prompt), Some(AwaitingAction::ResolutionChoice { player, source, .. })) = (&legal.resolution_prompt, &s.awaiting_action) {
            let kind = format!("{prompt:?}").split([' ', '{', '(']).next().unwrap_or_default().to_string();
            if matches!(prompt, ResolutionChoiceKind::AssignCombatDamage { .. }) && *player != s.active_player
            {
                trouble = Some(format!("the engine asked p{} the {kind} of p{}'s attack", player.0, s.active_player.0));
                return Action::AbandonGame;
            }
            // Triggers that trigger together go on the stack the active
            // player's first, each player ordering their own (CR 101.4,
            // 603.3b).
            if let ResolutionChoiceKind::ChooseTriggerOrder { ap_queue, indices, .. } = prompt {
                let queue = if *ap_queue { &s.pending_trigger_pushes_ap } else { &s.pending_trigger_pushes_nap };
                let whose = if *ap_queue { s.active_player } else { s.opponent(s.active_player) };
                if *player != whose || indices.iter().any(|&i| queue.get(i).is_none_or(|t| t.source.controller != *player)) {
                    trouble = Some(format!("the engine asked p{} to order triggers of the {} queue, not all theirs",
                        player.0, if *ap_queue { "active player's" } else { "other player's" }));
                    return Action::AbandonGame;
                }
            }
            // Which of two replacements applies to damage is the affected
            // player's choice, or the affected permanent's controller's
            // (CR 616.1).
            if let ResolutionChoiceKind::ChooseDamageEffect { target, .. } = prompt {
                let affected = match target {
                    mtg_engine::events::DamageTarget::Player(p) => Some(*p),
                    mtg_engine::events::DamageTarget::Object(id) => s.get_object(*id).map(|o| o.controller),
                };
                if affected != Some(*player) {
                    trouble = Some(format!("the engine asked p{} which replacement applies to damage dealt to {target:?}", player.0));
                    return Action::AbandonGame;
                }
            }
            if RECORDING.with(std::cell::Cell::get) {
                let run = RUNS.with(std::cell::Cell::get);
                ASKED.with(|a| a.borrow_mut().push(Question { kind, player: *player, source: *source, run, active: s.active_player }));
            }
        }
        match &legal.resolution_prompt {
            Some(ResolutionChoiceKind::ChooseTargetSet { max, .. }) if answering_cast => {
                let take = if *max == 1 { 1.min(answers.len()) } else { answers.len() };
                let chosen: Vec<Target> = answers.drain(..take).collect();
                answering_cast = !answers.is_empty();
                return Action::ResolveChoice { choice: ResolvedChoice::ChosenTargetSet(chosen) };
            }
            Some(ResolutionChoiceKind::ChooseTarget { options, optional, .. }) => {
                return match script.next() {
                    Some(Answer::Target(t)) => Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(t.clone()) },
                    Some(other) => {
                        trouble = Some(format!("the script answers {other:?} to a target question"));
                        Action::AbandonGame
                    }
                    None => {
                        let mut all: Vec<Answer> = options.iter().map(|t| Answer::Target(Some(t.clone()))).collect();
                        if *optional {
                            all.push(Answer::Target(None));
                        }
                        unanswered = Some(all);
                        Action::AbandonGame
                    }
                };
            }
            Some(ResolutionChoiceKind::YesNo { .. }) => {
                return match script.next() {
                    Some(Answer::YesNo(b)) => Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(*b) },
                    Some(other) => {
                        trouble = Some(format!("the script answers {other:?} to a yes-or-no question"));
                        Action::AbandonGame
                    }
                    None => {
                        unanswered = Some(vec![Answer::YesNo(true), Answer::YesNo(false)]);
                        Action::AbandonGame
                    }
                };
            }
            Some(ResolutionChoiceKind::ChooseFromLookedAt { looked_at: cards, .. }) | Some(ResolutionChoiceKind::ChooseCardFromHand { cards, .. }) => {
                return match script.next() {
                    Some(Answer::Card(id)) => Action::ResolveChoice { choice: ResolvedChoice::ChosenCard(*id) },
                    Some(other) => {
                        trouble = Some(format!("the script answers {other:?} to a choice from a hand"));
                        Action::AbandonGame
                    }
                    None => {
                        unanswered = Some(cards.iter().map(|c| Answer::Card(*c)).collect());
                        Action::AbandonGame
                    }
                };
            }
            Some(ResolutionChoiceKind::ChooseExileFromGraveyard { options, min, max, .. }) => {
                return match script.next() {
                    Some(Answer::Exile(ids)) => Action::ResolveChoice { choice: ResolvedChoice::ChosenExileSet(ids.clone()) },
                    Some(other) => {
                        trouble = Some(format!("the script answers {other:?} to an exile cost"));
                        Action::AbandonGame
                    }
                    None => {
                        let as_targets: Vec<Target> = options.iter().map(|id| Target::Object(*id)).collect();
                        unanswered = Some(subsets(&as_targets, *max).into_iter()
                            .filter(|s| s.len() >= *min)
                            .map(|s| Answer::Exile(s.iter().map(|t| match t { Target::Object(id) => *id, _ => unreachable!() }).collect()))
                            .collect());
                        Action::AbandonGame
                    }
                };
            }
            Some(ResolutionChoiceKind::ChooseFromLibrary { options, .. }) => {
                return match script.next() {
                    Some(Answer::Found(Some(id))) => Action::ResolveChoice { choice: ResolvedChoice::ChosenCard(*id) },
                    Some(Answer::Found(None)) => Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(None) },
                    Some(other) => {
                        trouble = Some(format!("the script answers {other:?} to a search"));
                        Action::AbandonGame
                    }
                    None => {
                        unanswered = Some(options.iter().map(|id| Answer::Found(Some(*id))).chain(std::iter::once(Answer::Found(None))).collect());
                        Action::AbandonGame
                    }
                };
            }
            Some(ResolutionChoiceKind::ChooseXFunding { options, .. }) => {
                return match script.next() {
                    Some(Answer::X(x)) => {
                        let pool = if *x == 0 { BTreeMap::new() } else { BTreeMap::from([(ManaType::Colorless, *x)]) };
                        Action::ResolveChoice { choice: ResolvedChoice::XFunding(mtg_engine::funding::FundingResponse { pool, taps: BTreeMap::new(), x: Some(*x) }) }
                    }
                    Some(other) => {
                        trouble = Some(format!("the script answers {other:?} to choosing X"));
                        Action::AbandonGame
                    }
                    None => {
                        let floating = options.pool.get(&ManaType::Colorless).copied().unwrap_or(0);
                        unanswered = Some((0..=floating).map(Answer::X).collect());
                        Action::AbandonGame
                    }
                };
            }
            // The order triggers go on the stack (CR 603.3b).
            Some(ResolutionChoiceKind::ChooseTriggerOrder { options, .. }) => {
                return match script.next() {
                    Some(Answer::Order(order)) => Action::ResolveChoice { choice: ResolvedChoice::ChosenOrder(order.clone()) },
                    Some(other) => {
                        trouble = Some(format!("the script answers {other:?} to an ordering"));
                        Action::AbandonGame
                    }
                    None => {
                        unanswered = Some(permutations(options.len()).into_iter().map(Answer::Order).collect());
                        Action::AbandonGame
                    }
                };
            }
            Some(ResolutionChoiceKind::AssignCombatDamage { options, .. }) | Some(ResolutionChoiceKind::ChooseCardType { options, .. })
            | Some(ResolutionChoiceKind::ChooseDamageEffect { options, .. }) => {
                return match script.next() {
                    Some(Answer::Index(i, label)) => Action::ResolveChoice { choice: ResolvedChoice::ChosenIndex(*i, label.clone()) },
                    Some(other) => {
                        trouble = Some(format!("the script answers {other:?} to a damage assignment"));
                        Action::AbandonGame
                    }
                    None => {
                        unanswered = Some(options.iter().enumerate().map(|(i, l)| Answer::Index(i, l.clone())).collect());
                        Action::AbandonGame
                    }
                };
            }
            Some(ResolutionChoiceKind::ChooseObjectSet { options, min, max, .. }) => {
                return match script.next() {
                    Some(Answer::Objects(ids)) => Action::ResolveChoice { choice: ResolvedChoice::ChosenObjectSet(ids.clone()) },
                    Some(other) => {
                        trouble = Some(format!("the script answers {other:?} to a choice of permanents"));
                        Action::AbandonGame
                    }
                    None => {
                        let as_targets: Vec<Target> = options.iter().map(|id| Target::Object(*id)).collect();
                        unanswered = Some(subsets(&as_targets, *max).into_iter()
                            .filter(|s| s.len() >= *min)
                            .map(|s| Answer::Objects(s.iter().map(|t| match t { Target::Object(id) => *id, _ => unreachable!() }).collect()))
                            .collect());
                        Action::AbandonGame
                    }
                };
            }
            // Liliana of the Veil's piles: every division of the permanents
            // into a pile and the rest, then either pile.
            Some(ResolutionChoiceKind::DividePermanentsIntoPiles { permanents, .. }) => {
                return match script.next() {
                    Some(Answer::Objects(ids)) => Action::ResolveChoice { choice: ResolvedChoice::ChosenSubset(ids.clone()) },
                    Some(other) => {
                        trouble = Some(format!("the script answers {other:?} to a division into piles"));
                        Action::AbandonGame
                    }
                    None => {
                        let as_targets: Vec<Target> = permanents.iter().map(|id| Target::Object(*id)).collect();
                        unanswered = Some(subsets(&as_targets, as_targets.len()).into_iter()
                            .map(|s| Answer::Objects(s.iter().map(|t| match t { Target::Object(id) => *id, _ => unreachable!() }).collect()))
                            .collect());
                        Action::AbandonGame
                    }
                };
            }
            Some(ResolutionChoiceKind::ChoosePile { .. }) => {
                return match script.next() {
                    Some(Answer::Index(i, label)) => Action::ResolveChoice { choice: ResolvedChoice::ChosenIndex(*i, label.clone()) },
                    Some(other) => {
                        trouble = Some(format!("the script answers {other:?} to a choice of pile"));
                        Action::AbandonGame
                    }
                    None => {
                        unanswered = Some(vec![Answer::Index(0, "Pile A".to_string()), Answer::Index(1, "Pile B".to_string())]);
                        Action::AbandonGame
                    }
                };
            }
            Some(ResolutionChoiceKind::PayOrNot { .. }) => {
                return match script.next() {
                    Some(Answer::YesNo(pay)) => Action::ResolveChoice { choice: ResolvedChoice::PayDecision(*pay) },
                    Some(other) => {
                        trouble = Some(format!("the script answers {other:?} to whether to pay"));
                        Action::AbandonGame
                    }
                    None => {
                        // As offered: with nothing to pay it with there is
                        // no paying (CR 118.3). Offered wrongly, the games
                        // end otherwise than the text's do.
                        unanswered = Some(legal.actions.iter().filter_map(|a| match a {
                            Action::ResolveChoice { choice: ResolvedChoice::PayDecision(pay) } => Some(Answer::YesNo(*pay)),
                            _ => None,
                        }).collect());
                        Action::AbandonGame
                    }
                };
            }
            Some(prompt) => {
                trouble = Some(format!("the engine asked {prompt:?}, which the text does not"));
                return Action::AbandonGame;
            }
            None => {}
        }
        let at_rest = s.stack.is_empty() && match scene {
            Scene::Main => true,
            Scene::Combat(_) => s.step == Step::PostcombatMain,
            Scene::Until(step) => s.step == step,
            Scene::NextTurn(step) => s.turn_number != turn && s.step == step,
        };
        if at_rest {
            return Action::AbandonGame;
        }
        Action::PassPriority
    });
    if let Some(why) = trouble {
        return Err(why);
    }
    if let Some(all) = unanswered {
        return Ok(Played::Asks(all));
    }
    if spell.is_some_and(|spell| state.objects.get(&spell).is_some_and(|o| o.zone == Zone::Hand)) {
        return Err("the cast was refused".to_string());
    }
    Ok(Played::Done(Box::new(state)))
}

/// Cast `spell` at `targets` and let it resolve, where the text asks
/// nothing more of anyone.
fn cast_and_let_resolve(state: &GameState, registry: &CardRegistry, spell: ObjectId, targets: Vec<Target>) -> Result<GameState, String> {
    match play(state, registry, Some(spell), targets, &[])? {
        Played::Done(state) => Ok(*state),
        Played::Asks(options) => Err(format!("the engine asked a question the text does not, answerable {options:?}")),
    }
}

/// Every game the cast can end in: each question asked after it answered
/// every way the engine allows, replayed from the start for each branch.
fn every_ending(state: &GameState, registry: &CardRegistry, spell: Option<ObjectId>) -> Result<Vec<GameState>, String> {
    every_ending_from(state, registry, spell, None)
}

/// [`every_ending`] for `spell` cast at `targets`.
fn every_ending_at(state: &GameState, registry: &CardRegistry, spell: ObjectId, targets: &[Target]) -> Result<Vec<GameState>, String> {
    every_ending_casting(state, registry, spell, targets, None)
}

/// Every ending from `state`, `spell` cast at `targets` (or `first` played),
/// each question answered every way `keep` allows.
fn every_ending_keeping(state: &GameState, registry: &CardRegistry, spell: Option<ObjectId>, targets: &[Target], first: Option<Action>, keep: &dyn Fn(&Answer) -> bool) -> Result<Vec<GameState>, String> {
    let mut todo: Vec<Vec<Answer>> = vec![Vec::new()];
    let mut done = Vec::new();
    while let Some(script) = todo.pop() {
        // Room for Liliana of the Veil's piles: nine permanents divided
        // and a pile chosen are 1,024 ways.
        if done.len() + todo.len() > 1100 {
            return Err("more than 1,100 ways to answer".to_string());
        }
        match play_from(state, registry, spell, targets.to_vec(), first.clone(), Scene::Main, &script)? {
            Played::Done(s) => done.push(*s),
            Played::Asks(options) => todo.extend(options.into_iter().filter(|o| keep(o)).map(|o| [script.clone(), vec![o]].concat())),
        }
    }
    Ok(done)
}

/// [`every_ending_at`], cast as `first` when it is given: for its
/// flashback cost, say, the targets answered as the cast asks for them.
fn every_ending_casting(state: &GameState, registry: &CardRegistry, spell: ObjectId, targets: &[Target], first: Option<Action>) -> Result<Vec<GameState>, String> {
    let mut todo: Vec<Vec<Answer>> = vec![Vec::new()];
    let mut done = Vec::new();
    while let Some(script) = todo.pop() {
        // Room for Liliana of the Veil's piles: nine permanents divided
        // and a pile chosen are 1,024 ways.
        if done.len() + todo.len() > 1100 {
            return Err("more than 1,100 ways to answer".to_string());
        }
        match play_from(state, registry, Some(spell), targets.to_vec(), first.clone(), Scene::Main, &script)? {
            Played::Done(s) => done.push(*s),
            Played::Asks(options) => todo.extend(options.into_iter().map(|o| [script.clone(), vec![o]].concat())),
        }
    }
    Ok(done)
}

/// [`every_ending`], starting with `first` when it is given.
fn every_ending_from(state: &GameState, registry: &CardRegistry, spell: Option<ObjectId>, first: Option<Action>) -> Result<Vec<GameState>, String> {
    every_ending_choosing(state, registry, spell, first, None)
}

/// [`every_ending_from`], with every yes-or-no question answered `may`
/// when it is given: one strategy, rather than every one, for the "you
/// may"s, whose endings as a set can hide a wrong answer to one behind a
/// right answer to another.
fn every_ending_choosing(state: &GameState, registry: &CardRegistry, spell: Option<ObjectId>, first: Option<Action>, may: Option<bool>) -> Result<Vec<GameState>, String> {
    let mut todo: Vec<Vec<Answer>> = vec![Vec::new()];
    let mut done = Vec::new();
    while let Some(script) = todo.pop() {
        // Room for Liliana of the Veil's piles: nine permanents divided
        // and a pile chosen are 1,024 ways.
        if done.len() + todo.len() > 1100 {
            return Err("more than 1,100 ways to answer".to_string());
        }
        match play_from(state, registry, spell, Vec::new(), first.clone(), Scene::Main, &script)? {
            Played::Done(s) => done.push(*s),
            Played::Asks(options) => todo.extend(options.into_iter()
                .filter(|o| !matches!((o, may), (Answer::YesNo(a), Some(m)) if *a != m))
                .map(|o| [script.clone(), vec![o]].concat())),
        }
    }
    Ok(done)
}

/// Every card the grammar reads, with what it read.
fn readable(registry: &CardRegistry, cache: &BTreeMap<String, Printed>) -> (Vec<(Printed, Spec)>, Vec<(String, String)>) {
    let mut read_ok = Vec::new();
    let mut unread = Vec::new();
    // In the order of their names, not the registry's: its names are a
    // hash map's keys, in an order of each process's own, and the boards
    // drawn from a seed, the pieces a small board is counted out by and
    // the shares a run of them is split into are all places in this list.
    // Read in the registry's order, a seed drew another board each run (a
    // disagreement on "board 693" was on a board no rerun made), and the
    // shares of a run, each a process, were not a partition of its boards.
    let mut names = registry.all_names();
    names.sort_unstable();
    for name in names {
        let Some(card) = cache.get(name) else { continue };
        let reading = if card.has_type("Instant") || card.has_type("Sorcery") {
            read(card)
        } else if card.has_type("Creature") && !card.type_line.contains("//") {
            read_creature(card)
        } else if card.has_type("Enchantment") {
            read_enchantment(card)
        } else if card.has_type("Land") {
            read_land(card)
        } else if card.has_type("Artifact") {
            read_artifact(card)
        } else {
            continue;
        };
        match reading {
            Ok(spec) if mana_cost(&card.mana_cost).is_some() => read_ok.push((card.clone(), spec)),
            Ok(_) => unread.push((name.to_string(), format!("cannot read the cost {}", card.mana_cost))),
            Err(why) => unread.push((name.to_string(), why)),
        }
    }
    read_ok.sort_by(|a, b| a.0.name.cmp(&b.0.name));
    unread.sort();
    (read_ok, unread)
}

/// Every card the grammar read when this was last updated. A change that
/// reads more adds to it; one that stops reading any of these fails here
/// and names it, so coverage is never lost without someone deciding to
/// lose it.
const READ: &[&str] = &[
    "Abattoir Ghoul", "Abbey Griffin", "Altar's Reap", "Ambush Viper", "Ancient Grudge",
    "Angel of Flight Alabaster", "Angelic Overseer", "Armored Skaab", "Army of the Damned",
    "Ashmouth Hound", "Avacyn's Pilgrim", "Avacynian Priest", "Back from the Brink", "Balefire Dragon",
    "Battleground Geist", "Bitterheart Witch", "Blasphemous Act", "Bloodcrazed Neonate", "Bloodgift Demon",
    "Blazing Torch", "Bloodline Keeper", "Bonds of Faith", "Boneyard Wurm", "Brain Weevil", "Bramblecrush",
    "Brimstone Volley", "Bump in the Night", "Burning Vengeance", "Butcher's Cleaver",
    "Cackling Counterpart", "Caravan Vigil", "Cellar Door", "Champion of the Parish", "Chapel Geist",
    "Charmbreaker Devils", "Civilized Scholar", "Claustrophobia", "Clifftop Retreat",
    "Cloistered Youth", "Cobbled Wings", "Coral Merfolk", "Corpse Lunge", "Counterspell",
    "Creeping Renaissance", "Creepy Doll", "Crossway Vampire", "Curiosity", "Curse of Death's Hold",
    "Curse of Oblivion", "Curse of Stalked Prey", "Curse of the Bloody Tome",
    "Curse of the Nightly Hunt", "Curse of the Pierced Heart", "Darkthicket Wolf",
    "Daybreak Ranger", "Dead Weight", "Dearly Departed", "Delver of Secrets", "Demonmail Hauberk",
    "Deranged Assistant", "Desperate Ravings", "Devil's Play", "Diregraf Ghoul",
    "Disciple of Griselbrand", "Dissipate", "Divination", "Divine Reckoning", "Doom Blade",
    "Doomed Traveler", "Dream Twist", "Elder Cathar", "Elder of Laurels", "Elite Inquisitor", "Essence of the Wild", "Evil Twin",
    "Endless Ranks of the Dead", "Falkenrath Marauders", "Falkenrath Noble", "Feeling of Dread",
    "Feral Ridgewolf", "Festerhide Boar", "Fiend Hunter", "Forbidden Alchemy", "Forest", "Fortress Crab",
    "Frightful Delusion", "Full Moon's Rise", "Furor of the Bitten", "Gallows Warden", "Galvanic Juggernaut",
    "Gatstaf Shepherd", "Gavony Township", "Geist of Saint Traft", "Geist-Honored Monk",
    "Geistcatcher's Rig", "Geistflame", "Ghost Quarter", "Ghostly Possession", "Ghoulcaller's Chant",
    "Ghoulcaller's Bell", "Ghoulraiser", "Giant Growth", "Glorious Anthem", "Gnaw to the Bone",
    "Goblin Piker", "Grasp of Phantoms", "Grave Bramble", "Graveyard Shovel", "Grimoire of the Dead",
    "Grimgrin, Corpse-Born", "Grizzled Outcasts", "Grizzly Bears", "Gruesome Deformity", "Gutter Grime", "Hamlet Captain",
    "Hanweir Watchkeep", "Harvest Pyre", "Heartless Summoning", "Heretic's Punishment", "Hinterland Harbor",
    "Hollowhenge Scavenger", "Holy Strength", "Hysterical Blindness", "Infernal Plunge",
    "Inquisitor's Flail", "Instigator Gang", "Intangible Virtue", "Into the Maw of Hell", "Invisible Stalker",
    "Island", "Isolated Chapel", "Kalonian Tusker", "Kessig Cagebreakers", "Kessig Wolf",
    "Kessig Wolf Run", "Kindercatch", "Kruin Outlaw", "Laboratory Maniac", "Lantern Spirit", "Lava Axe",
    "Lightning Bolt", "Lost in the Mist", "Ludevic's Test Subject", "Lumberknot", "Make a Wish",
    "Makeshift Mauler", "Manor Skeleton", "Markov Patrician", "Mask of Avacyn",
    "Manor Gargoyle", "Mausoleum Guard", "Maw of the Mire", "Mayor of Avabruck", "Memory's Journey", "Mentor of the Meek", "Mikaeus, the Lunarch",
    "Midnight Haunting", "Mindshrieker", "Mirror-Mad Phantasm", "Moan of the Unhallowed", "Moldgraf Monstrosity",
    "Moment of Heroism", "Moon Heron", "Moonmist", "Moorland Haunt", "Morkrut Banshee",
    "Mountain", "Mulch", "Murder of Crows", "Naturalize", "Nephalia Drownyard", "Nevermore",
    "Night Revelers", "Night Terrors", "Nightbird's Clutches", "Olivia Voldaren",
    "One-Eyed Scarecrow", "Orchard Spirit", "Pacifism", "Parallel Lives", "Paraselene", "Past in Flames", "Pitchburn Devils",
    "Plains", "Prey Upon", "Purify the Grave", "Rage Thrower", "Rakish Heir",
    "Rally the Peasants", "Ranger's Guile", "Reaper from the Abyss", "Rebuke", "Reckless Waif",
    "Riot Devils", "Rolling Temblor", "Rooftop Storm", "Rotting Fensnake", "Runechanter's Pike", "Runic Repetition",
    "Savannah Lions", "Scourge of Geier Reach", "Screeching Bat", "Selfless Cathar",
    "Selhoff Occultist", "Sensory Deprivation", "Sever the Bloodline", "Sharpened Pitchfork",
    "Shimmering Grotto", "Silent Departure", "Silver-Inlaid Dagger", "Silverchase Fox",
    "Skaab Goliath", "Skaab Ruinator", "Skeletal Grimace", "Skirsdag Cultist", "Skirsdag High Priest", "Slayer of the Wicked", "Snapcaster Mage",
    "Smite the Monstrous", "Sol Ring", "Somberwald Spider", "Spectral Flight", "Spectral Rider",
    "Spare from Evil", "Spider Spawning", "Spidery Grasp", "Splinterfright", "Stensia Bloodhall", "Stitched Drake",
    "Stitcher's Apprentice", "Stony Silence", "Stromkirk Noble", "Stromkirk Patrol", "Sturmgeist", "Sulfur Falls", "Swamp",
    "Swords to Plowshares", "Think Twice", "Thraben Purebloods", "Thraben Sentry",
    "Tormented Pariah", "Traitorous Blood", "Travel Preparations", "Traveler's Amulet",
    "Tree of Redemption", "Trepanation Blade", "Tribute to Hunger", "Typhoid Rats", "Unbreathing Horde", "Undead Alchemist",
    "Ulvenwald Mystics", "Unburial Rites", "Unruly Mob", "Urgent Exorcism",
    "Vampire Interloper", "Vampiric Fury", "Victim of Night", "Village Bell-Ringer",
    "Village Cannibals", "Village Ironsmith", "Villagers of Estwald", "Voiceless Spirit",
    "Walking Corpse", "Witchbane Orb", "Wooden Stake", "Woodland Cemetery", "Woodland Sleuth",
    "Wreath of Geists",
];

// ---- the properties ----

/// The board as the engine builds it is the board the Oracle data
/// describes, before anything is cast: otherwise every comparison below
/// would be against the wrong starting point.
#[test]
fn the_board_is_what_its_cards_print() {
    let registry = registry();
    let cache = oracle_cache();
    let (state, world) = board(&registry, &cache);
    let (got, want) = (observe(&state, &registry), world.observed());
    assert!(got == want, "{}", differences(&got, &want));
    assert!(world.permanents.values().all(|m| !m.keywords.contains(&Keyword::Hexproof)),
        "the reference's targeting assumes nothing on the board has hexproof");
}

/// [`disagreement`] for "unless its controller pays": the engine pays a cost
/// it asks for as a spell resolves from the sources its own planner picks,
/// not as the payer chooses (CR 601.2g-h, 605.3a: a known limitation,
/// `docs/plans/cards-in-the-loop.md`), so it reaches one way of paying of
/// the several the rules allow. Every ending it reaches must be one the
/// text allows, and it must reach a paying one and a declining one where
/// the text allows each.
fn disagreement_paying(want: &[World], got: &Result<Vec<GameState>, String>, registry: &CardRegistry) -> Option<String> {
    let endings = match got {
        Ok(endings) => endings,
        Err(why) => return Some(why.clone()),
    };
    let allowed: BTreeSet<Observed> = want.iter().map(World::observed).collect();
    let reached: BTreeSet<Observed> = endings.iter().map(|e| observe(e, registry)).collect();
    if let Some(stray) = reached.iter().find(|o| !allowed.contains(*o)) {
        let nearest = allowed.iter().map(|a| differences(stray, a)).min_by_key(String::len).unwrap_or_default();
        return Some(format!("an ending the text does not allow, against the nearest it does:\n      {nearest}"));
    }
    for paid in [true, false] {
        let group: Vec<&World> = want.iter().filter(|w| w.paid == paid).collect();
        if !group.is_empty() && !group.iter().any(|w| reached.contains(&w.observed())) {
            return Some(format!("no ending of the engine's is one where the cost is {}", if paid { "paid" } else { "declined" }));
        }
    }
    None
}

/// Whether the games the engine can end in are the games the text allows,
/// as observed; and if not, each ending only one side reaches, against the
/// nearest the other does.
fn disagreement(want: &[World], got: &Result<Vec<GameState>, String>, registry: &CardRegistry) -> Option<String> {
    let got = match got {
        Ok(endings) => endings,
        Err(why) => return Some(why.clone()),
    };
    // A shuffled library's order is not the text's to say (CR 701.24a).
    let shuffled: Vec<usize> = (0..2).filter(|p| want.iter().any(|w| w.shuffled[*p])).collect();
    let unordered = |mut o: Observed| {
        for p in &shuffled {
            o.library[*p].sort();
        }
        o
    };
    let want: BTreeSet<Observed> = want.iter().map(|w| unordered(w.observed())).collect();
    let got: BTreeSet<Observed> = got.iter().map(|e| unordered(observe(e, registry))).collect();
    if got == want {
        return None;
    }
    let only_engine: Vec<&Observed> = got.difference(&want).collect();
    let only_text: Vec<&Observed> = want.difference(&got).collect();
    let nearest = |o: &Observed, others: &BTreeSet<Observed>, engine_first: bool| others.iter()
        .map(|x| if engine_first { differences(o, x) } else { differences(x, o) })
        .min_by_key(String::len)
        .unwrap_or_default();
    let mut detail: Vec<String> = only_engine.iter().take(2)
        .map(|e| format!("an ending only the engine reaches, against the nearest the text allows:\n      {}", nearest(e, &want, true)))
        .collect();
    detail.extend(only_text.iter().take(2)
        .map(|t| format!("an ending only the text allows, against the nearest the engine reaches:\n      {}", nearest(t, &got, false))));
    Some(format!("{} endings only the engine reaches, {} only the text allows\n    {}",
        only_engine.len(), only_text.len(), detail.join("\n    ")))
}

/// One card cast on one board, every way the main property casts it, its
/// disagreements pushed onto `failures` and its casts counted: `which`
/// names the board in what it reports.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn check_cast_on(card: &Printed, spec: &Spec, which: &str, (mut state, mut world): (GameState, World),
    registry: &CardRegistry, cache: &BTreeMap<String, Printed>, failures: &mut Vec<String>, casts: &mut usize) {
    let counters = spec.slots.iter().any(|s| matches!(s, Slot::Spell(_)));
        // A card of that name already in the caster's hand is the one
        // cast: the engine offers one cast for copies of an untargeted
        // spell.
        let held = state.objects.values().find(|o| o.zone == Zone::Hand && o.owner == P0 && o.name == card.name).map(|o| o.id);
        let spell = match held {
            Some(id) => {
                let at = world.hand[0].iter().position(|h| *h == card.name).expect("in the reference's hand too");
                world.hand[0].remove(at);
                id
            }
            None => spell_in_hand(&mut state, &registry, &card.name, P0),
        };
        let cost = mana_cost(&card.mana_cost).expect("read above");
        let creatures = u32::try_from(world.permanents.values().filter(|m| m.is_creature()).count()).expect("a few");
        fund(&mut state, P0, &cost, if spec.cheaper_per_creature { creatures } else { 0 });
        // A counterspell is read with a spell to counter.
        if counters {
            opponent_casts_a_spell(&mut state, &mut world, &registry, &cache);
        }
        let name = format!("{}{}{which}", card.name, if counters { " against Giant Growth" } else { "" });

        // A creature spell: every way it can end, against every way the
        // engine lets it end; then, if its text says what its death
        // does, every way that can end.
        let payable = payments(spec, &world, P0);
        if payable.is_empty() {
            // An additional cost that cannot be paid: no cast (CR 601.2h).
            if engine::legal_actions(&state, &registry).castable_spells.iter().any(|c| c.object_id == spell) {
                failures.push(format!("{name}: offered though its additional cost cannot be paid"));
            }
            return;
        }
        if spec.permanent && card.has_type("Creature") {
            *casts += 1;
            // An {X} in its cost: every X from nothing to what floats
            // (CR 107.3a).
            let xs: Vec<u32> = if cost.symbols.contains(&ManaSymbol::X) { (0..=X_FLOAT).collect() } else { vec![0] };
            let entering: Vec<World> = payable.iter()
                .flat_map(|p| xs.iter().map(move |&x| (p, x)))
                .flat_map(|(p, x)| {
                    let paid = pay(&world, p);
                    let w = if cost.symbols.contains(&ManaSymbol::X) { World { x, pool: x_left(&paid, x), ..paid } } else { paid };
                    creature_outcomes(spec, &w, P0, card, spell)
                })
                .collect();
            let random = spec.etb.as_ref().is_some_and(|t| is_random(&t.spec)) || spec.dies.as_ref().is_some_and(|t| is_random(&t.spec))
                || entering.iter().any(|w| w.randomized);
            let (endings, asked) = questions_asked(|| if random {
                over_seeds(&state, &registry, distinct(&entering), |s| every_ending(s, &registry, Some(spell)))
            } else {
                every_ending(&state, &registry, Some(spell))
            });
            if let Some(why) = disagreement(&entering, &endings, &registry)
                .or_else(|| wrong_chooser(&triggers_text(spec), &[], &world, P0, spell, &asked))
            {
                failures.push(format!("{name}: {why}"));
                return;
            }
            if spec.dies.is_some() || spec.watch.is_some() {
                // Each way it entered, beside the engine's ending of it,
                // told by what is observed: a death checked from each.
                let Ok(engine_entered) = endings.as_deref() else { return };
                let pairs: Vec<(&World, &GameState)> = entering.iter()
                    .filter_map(|w| {
                        let seen = w.observed();
                        engine_entered.iter().find(|e| observe(e, &registry) == seen).map(|e| (w, e))
                    })
                    .collect();
                if pairs.len() != entering.len() {
                    failures.push(format!("{name}: a way it entered that no ending of the engine's is"));
                    return;
                }
                for (after_entering, entered) in pairs {
                // The spell's own object, which keeps its id onto the
                // battlefield: not the first permanent of its name, which
                // on a board with another of it is that one.
                let id = Some(spell).filter(|s| entered.get_object(*s).is_some_and(|o| o.zone == Zone::Battlefield))
                    .or_else(|| entered.objects.values()
                        .find(|o| o.zone == Zone::Battlefield && !o.is_token && o.name == card.name)
                        .map(|o| o.id))
                    .expect("the creature is on the battlefield");
                // Who dies: the creature itself; and, for a trigger on
                // other deaths, each other creature on the board, and
                // each two at once, the creature itself among them or
                // not (CR 603.10a: it sees the deaths it dies with).
                let mut who = vec![vec![spell]];
                if spec.watch.is_some() {
                    // Each that lethal damage kills: not one that is
                    // indestructible or shielded (CR 702.12b, 701.19a).
                    let creatures: Vec<ObjectId> = after_entering.permanents.iter()
                        .filter(|(_, m)| m.is_creature() && !has(m, Keyword::Indestructible) && m.shields == 0)
                        .map(|(r, _)| *r)
                        .collect();
                    who.extend(creatures.iter().filter(|r| **r != spell).map(|r| vec![*r]));
                    for (i, x) in creatures.iter().enumerate() {
                        who.extend(creatures[i + 1..].iter().map(|y| vec![*x, *y]));
                    }
                }
                // A watcher sees them untapped, and tapped, as by an
                // attack, so that an untap has something to do.
                let taps: &[bool] = if spec.watch.is_some() { &[false, true] } else { &[false] };
                for (rs, &tapped) in who.iter().flat_map(|rs| taps.iter().map(move |t| (rs.clone(), t))) {
                    *casts += 1;
                    let mut dying = entered.clone();
                    let mut after_entering = after_entering.clone();
                    dying.get_object_mut(id).expect("on the battlefield").tapped = tapped;
                    after_entering.permanents.get_mut(&spell).expect("on the battlefield").tapped = tapped;
                    let after_entering = &after_entering;
                    for &r in &rs {
                        let e = if r == spell { id } else { r };
                        let lethal = dying.effective_toughness(e, &registry).expect("a creature").max(1);
                        dying.get_object_mut(e).expect("on the battlefield").damage_marked = u32::try_from(lethal).expect("positive");
                    }
                    let what = match rs.as_slice() {
                        [r] if *r == spell => "dying".to_string(),
                        _ => format!("seeing {} die{}", rs.iter()
                            .map(|r| after_entering.permanents[r].name.as_deref().unwrap_or("a token"))
                            .collect::<Vec<_>>().join(" and "), if tapped { ", tapped" } else { "" }),
                    };
                    // Every way, and then each "you may" taken every
                    // time and declined every time.
                    let optional = spec.dies.as_ref().is_some_and(|t| t.optional) || spec.watch.as_ref().is_some_and(|w| w.trigger.optional);
                    for may in [None, Some(true), Some(false)].into_iter().filter(|m| m.is_none() || optional) {
                        let deaths = death_outcomes(after_entering, &rs, may);
                        // At random somewhere in what those deaths set off
                        // (a creature they return choosing at random).
                        let random = random || deaths.iter().any(|w| w.randomized);
                        let (died, asked) = questions_asked(|| if random {
                            over_seeds(&dying, &registry, distinct(&deaths), |s| every_ending_choosing(s, &registry, None, None, may))
                        } else {
                            every_ending_choosing(&dying, &registry, None, None, may)
                        });
                        let policy = match may {
                            None => "",
                            Some(true) => ", taking every \"may\"",
                            Some(false) => ", declining every \"may\"",
                        };
                        if let Some(why) = disagreement(&deaths, &died, &registry)
                            .or_else(|| wrong_chooser(&triggers_text(spec), &[], after_entering, P0, spell, &asked))
                        {
                            failures.push(format!("{name} {what}{policy}: {why}"));
                            break;
                        }
                    }
                }
                }
            }
            return;
        }

        let expected_sets = target_sets(spec, &world, P0);
        let offered_sets = match offered(&state, &registry, spell) {
            Ok(sets) => sets,
            Err(why) => {
                failures.push(format!("{name}: {why}"));
                return;
            }
        };
        if offered_sets != expected_sets {
            failures.push(format!("{name}: offers targets {offered_sets:?}, the text allows {expected_sets:?} ({spec:?})"));
            return;
        }
        // Each way to pay an additional cost is a way the cast can go:
        // the sacrifice is named in the cast, the exile asked after it.
        if spec.additional.is_some() {
            let row = engine::legal_actions(&state, &registry).castable_spells.into_iter().find(|c| c.object_id == spell);
            let mut offered_sacrifices = row.map(|r| r.sacrifice_options).unwrap_or_default();
            offered_sacrifices.sort();
            let mut sacrifices: Vec<ObjectId> = payable.iter()
                .filter_map(|p| match p { Some(Payment::Sacrifice(id)) => Some(*id), _ => None })
                .collect();
            sacrifices.sort();
            if offered_sacrifices != sacrifices {
                failures.push(format!("{name}: offers to sacrifice {offered_sacrifices:?}, the text allows {sacrifices:?}"));
                return;
            }
            for targets in expected_sets {
                *casts += 1;
                // What paying the cost set off (a sacrifice's death) goes on
                // the stack above the spell and resolves first (CR 601.2i,
                // 603.3); then the spell.
                let want: Vec<World> = payable.iter()
                    .flat_map(|p| settle_triggers(pay(&world, p)))
                    .flat_map(|paid| {
                        // A target that has left the battlefield since it
                        // was chosen (a Boneyard Wurm dead of the cost that
                        // exiled the last creature card it counted) is
                        // illegal, and a spell whose every target is does
                        // not resolve: it is put into its owner's graveyard
                        // and does nothing (CR 608.2b).
                        let gone = !targets.is_empty() && targets.iter()
                            .all(|t| matches!(t, Target::Object(id) if world.permanents.contains_key(id) && !paid.permanents.contains_key(id)));
                        if gone {
                            let mut w = paid;
                            w.graveyard[0].push(card.name.clone());
                            return vec![w];
                        }
                        // A library that what the cost set off has shuffled
                        // (a Bitterheart Witch sacrificed, her search made)
                        // is in no order anyone knows as the spell takes
                        // from it (CR 701.24a).
                        tops_of_shuffled_libraries(spec, paid).iter()
                            .flat_map(|top| settle_triggers(resolve(spec, top, &targets, P0, card, spell)))
                            .collect()
                    })
                    .collect();
                let casts_by_sacrifice: Vec<Option<ObjectId>> = if sacrifices.is_empty() { vec![None] } else { sacrifices.iter().copied().map(Some).collect() };
                let mut endings = Vec::new();
                let mut asked = Vec::new();
                for sacrifice in casts_by_sacrifice {
                    let first = Action::CastSpell {
                        object_id: spell, targets: targets.clone(), sacrifice, exile_count: None,
                        exile_ids: vec![], alternative_cost: None, tap_plan: vec![],
                    };
                    // From 32 seeds when what the cost set off does
                    // something at random (Moldgraf Monstrosity sacrificed).
                    let random = want.iter().any(|w| w.randomized);
                    let (played, these) = questions_asked(|| if random {
                        over_seeds(&state, &registry, distinct(&want), |s| every_ending_from(s, &registry, Some(spell), Some(first.clone())))
                    } else {
                        every_ending_from(&state, &registry, Some(spell), Some(first.clone()))
                    });
                    asked.extend(these);
                    match played {
                        Ok(e) => endings.extend(e),
                        Err(why) => failures.push(format!("{name} at {targets:?}: {why}")),
                    }
                }
                if let Some(why) = disagreement(&want, &Ok(endings), &registry)
                    .or_else(|| wrong_chooser(spec, &targets, &world, P0, spell, &asked))
                {
                    failures.push(format!("{name} at {targets:?}: {why}"));
                }
            }
            return;
        }
        // A spell that asks something as it resolves (at random, of
        // another player, of a search): every way it can go, against
        // every way the engine goes, from 32 seeds when it is random
        // (CR 608.2d, 701.23).
        if !spec.permanent && asks_as_it_resolves(spec) {
            for targets in expected_sets {
                *casts += 1;
                let want: Vec<World> = resolution_ways(spec, &world, &targets, P0).iter()
                    .flat_map(|way| settle_triggers(resolve(spec, way, &targets, P0, card, spell)))
                    .collect();
                let (endings, asked) = questions_asked(|| if is_random(spec) || want.iter().any(|w| w.randomized) {
                    over_seeds(&state, &registry, distinct(&want), |s| every_ending_at(s, &registry, spell, &targets))
                } else {
                    every_ending_at(&state, &registry, spell, &targets)
                });
                let unless_pays = spec.effects.iter().any(|e| matches!(e, Effect::CounterUnlessPays { .. }));
                let disagrees = if unless_pays { disagreement_paying(&want, &endings, registry) } else { disagreement(&want, &endings, registry) };
                if let Some(why) = disagrees
                    .or_else(|| wrong_chooser(spec, &targets, &world, P0, spell, &asked))
                {
                    failures.push(format!("{name} at {targets:?}: {why}"));
                    continue;
                }
                // A choice of a named type, answer by answer: as a set,
                // one type's ending can hide behind another's.
                if spec.effects.contains(&Effect::ReturnAllOfChosenType) {
                    for kind in ["artifact", "battle", "creature", "enchantment", "land", "planeswalker"] {
                        let want: Vec<World> = resolution_ways(spec, &world, &targets, P0).iter()
                            .filter(|w| w.picked.as_deref() == Some(kind))
                            .flat_map(|way| settle_triggers(resolve(spec, way, &targets, P0, card, spell)))
                            .collect();
                        let keep = |a: &Answer| !matches!(a, Answer::Index(_, label) if label.to_lowercase() != kind);
                        let endings = every_ending_keeping(&state, &registry, Some(spell), &targets, None, &keep);
                        if let Some(why) = disagreement(&want, &endings, &registry) {
                            failures.push(format!("{name} at {targets:?}, choosing {kind}: {why}"));
                        }
                    }
                }
            }
            return;
        }
        // An {X} spell: at each target set, every X from nothing to
        // what floats, announced as it is cast (CR 107.3a, 601.2b).
        if cost.symbols.contains(&ManaSymbol::X) {
            for targets in expected_sets {
                *casts += 1;
                let want: Vec<World> = (0..=X_FLOAT).flat_map(|x| settle_triggers(resolve(spec, &World { x, pool: x_left(&world, x), ..world.clone() }, &targets, P0, card, spell))).collect();
                if let Some(why) = disagreement(&want, &every_ending_at(&state, &registry, spell, &targets), &registry) {
                    failures.push(format!("{name} at {targets:?}: {why}"));
                }
            }
            return;
        }
        let lasts_the_turn = lasts_the_turn(spec);
        for targets in expected_sets {
            *casts += 1;
            let resolved = resolve(spec, &world, &targets, P0, card, spell);
            // What entered as it resolved, and triggered: every way those
            // triggers go, against every way the engine's do.
            let settled = settle_triggers(resolved.clone());
            // A legend cast beside one of its name: its controller is asked
            // which to keep even where the two are alike and either answer
            // is the same game (CR 704.5j), so the cast is played every way.
            let beside_its_like = spec.permanent && card.type_line.contains("Legendary")
                && world.permanents.values().any(|m| m.controller == P0 && m.name.as_deref() == Some(card.name.as_str()));
            if settled.len() != 1 || settled[0].triggered != resolved.triggered || beside_its_like {
                let endings = if settled.iter().any(|w| w.randomized) {
                    over_seeds(&state, &registry, distinct(&settled), |s| every_ending_at(s, registry, spell, &targets))
                } else {
                    every_ending_at(&state, registry, spell, &targets)
                };
                if let Some(why) = disagreement(&settled, &endings, registry) {
                    failures.push(format!("{name} at {targets:?}: {why}"));
                }
                continue;
            }
            // The one way it settles: an Evil Twin returned to an empty
            // board, its choice made, has entered as itself and died.
            let settled = settled.into_iter().next().expect("one way");
            let want = settled.observed();
            match cast_and_let_resolve(&state, &registry, spell, targets.clone()) {
                Ok(after) => {
                    let got = observe(&after, &registry);
                    if got != want {
                        failures.push(format!("{name} at {targets:?}:\n      {}", differences(&got, &want)));
                    } else if lasts_the_turn {
                        // Played on into the opponent's turn.
                        let next = next_turn_outcomes(&Spec::default(), &settled, spell, P1);
                        let endings = every_scene_ending(&after, &registry, Scene::NextTurn(Step::PrecombatMain));
                        if let Some(why) = disagreement(&next, &endings, &registry) {
                            failures.push(format!("{name} at {targets:?}, in the next turn: {why}"));
                        }
                    }
                }
                Err(why) => failures.push(format!("{name} at {targets:?}: {why}")),
            }
        }
}

/// Every card the grammar reads offers exactly the targets its text allows,
/// and at each of them does what its text says. A card with morbid is read
/// on a board where a creature has died this turn as well.
#[test]
fn every_readable_card_does_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut casts = 0;
    let boards: [(&str, Build); 7] = [("", board), (" after a death", board_after_a_death), (" with two of a name", board_with_twins),
        (" with exiled cards", board_with_exiled_cards), (" with two Zombie cards", board_with_two_zombie_cards),
        (" beside planeswalkers", board_with_planeswalkers), (" with a creature on each side the other's card", board_with_borrowed_creatures)];
    // A name chosen among hundreds is checked on its own
    // (`every_name_ban_is_what_its_text_says`).
    for (card, spec) in cards.iter().filter(|(_, s)| s.land.is_none() && !s.bans_a_chosen_name) {
        // A mana ability is not cast-and-resolve material (CR 605.3b): the
        // mana test checks it.
        let reads_names = spec.effects.iter().any(|e| matches!(e, Effect::ExileWithSameName { .. }));
        let boards: Vec<&(&str, Build)> = boards.iter().enumerate()
            .filter(|(i, _)| *i == 0 || (*i == 1 && spec.reads_morbid()) || (*i == 2 && reads_names)
                || (*i == 3 && spec.slots.iter().any(|s| matches!(s, Slot::ExiledCard { .. })))
                || (*i == 4 && !spec.modes.is_empty())
                || *i == 5
                // One that targets, or reads whose a creature is.
                || (*i == 6 && (!spec.slots.is_empty() || format!("{:?}", spec.effects).contains("yours: Some"))))
            .map(|(_, b)| b)
            .collect();
        for &(which, build) in boards {
            check_cast_on(card, spec, which, build(&registry, &cache), &registry, &cache, &mut failures, &mut casts);
        }
    }
    assert!(casts > 0);
    assert!(failures.is_empty(), "{} of {casts} casts, across the {} cards read, disagree with their text:\n  {}",
        failures.len(), cards.len(), failures.join("\n  "));
}

/// How many generated boards each card is cast on: `CARD_SEMANTICS_BOARDS`,
/// four if it is not set; from board `CARD_SEMANTICS_FIRST_BOARD` (0), so
/// that a long run can be split.
fn generated_seeds() -> std::ops::Range<u64> {
    let read = |var: &str, default: u64| std::env::var(var).ok().map_or(default, |v| v.parse().expect("a number of boards"));
    let first = read("CARD_SEMANTICS_FIRST_BOARD", 0);
    first..first + read("CARD_SEMANTICS_BOARDS", 4)
}

/// A board as a failure names it: each permanent by id, with what has
/// happened to it, then the graveyards and life totals.
fn described(world: &World) -> String {
    let permanents: Vec<String> = world.permanents.iter()
        .map(|(id, m)| {
            let mut s = format!("{}: {} (P{}{})", id.0, m.name.as_deref().unwrap_or("token"), m.controller.0,
                if m.owner == m.controller { String::new() } else { format!(", P{}'s", m.owner.0) });
            if m.is_creature() {
                s += &format!(" {}/{}", m.power.unwrap_or(0), m.toughness.unwrap_or(0));
                if m.name.is_none() {
                    s += &format!(" {:?} {:?} {:?}", m.colors, m.subtypes, m.keywords);
                }
            }
            for (on, what) in [(m.tapped, "tapped".to_string()), (m.damage > 0, format!("{} damage", m.damage)),
                (m.counters.0 > 0, format!("{} +1/+1", m.counters.0)), (m.counters.1 > 0, format!("{} -1/-1", m.counters.1)),
                (m.shields > 0, "shielded".to_string())] {
                if on {
                    s += &format!(", {what}");
                }
            }
            s
        })
        .collect();
    format!("{}; graveyards {:?}; life {:?}", permanents.join("; "), world.graveyard, world.life)
}

/// A generated board with Kindercatch on the opponent's side as well, for a
/// counterspell, which is read against the opponent's Giant Growth on it.
fn generated_board_for(spec: &Spec, seed: u64, registry: &CardRegistry, cache: &BTreeMap<String, Printed>, vocabulary: &[(Printed, Spec)]) -> (GameState, World) {
    let watches = spec.dies.is_some() || spec.watch.is_some();
    let (mut state, mut world) = generated_board_watching(seed, registry, cache, vocabulary, watches);
    if spec.slots.iter().any(|s| matches!(s, Slot::Spell(_))) {
        let id = named_permanent(&mut state, registry, "Kindercatch", P1);
        world.permanents.insert(id, Model::printed_with_faces(&cache["Kindercatch"], P1));
        world.refresh();
    }
    (state, world)
}

/// Each generated board, as the engine builds it, is the board the
/// reference describes, and stands: state-based actions find nothing to do
/// on it (CR 704.3). A board that failed this would be a wrong starting
/// point for every cast on it.
#[test]
fn every_generated_board_is_what_its_cards_print() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let vocabulary = board_vocabulary(&cards);
    assert!(vocabulary.len() >= 60, "the boards draw from {} permanents", vocabulary.len());
    let mut failures = Vec::new();
    for seed in generated_seeds().start..generated_seeds().end.max(64) {
        let (state, world) = generated_board(seed, &registry, &cache, &vocabulary);
        let (got, want) = (observe(&state, &registry), world.observed());
        if got != want {
            failures.push(format!("board {seed}: {}", differences(&got, &want)));
            continue;
        }
        let mut settled = state.clone();
        mtg_engine::sba::check_state_based_actions(&mut settled, &registry);
        let after = observe(&settled, &registry);
        if after != got {
            failures.push(format!("board {seed} does not stand: {}", differences(&after, &got)));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// [`every_readable_card_does_what_its_text_says`], on generated boards:
/// every card the grammar reads cast on each, at every target set the
/// text allows and every way its questions can be answered, and the games
/// the engine ends in held to the games the text allows.
#[test]
fn every_readable_card_does_what_its_text_says_on_generated_boards() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let vocabulary = board_vocabulary(&cards);
    let mut failures = Vec::new();
    let mut casts = 0;
    for seed in generated_seeds() {
        let before = failures.len();
        for (card, spec) in cards.iter().filter(|(_, s)| s.land.is_none() && !s.bans_a_chosen_name) {
            let which = format!(" on generated board {seed}");
            check_cast_on(card, spec, &which, generated_board_for(spec, seed, &registry, &cache, &vocabulary), &registry, &cache, &mut failures, &mut casts);
        }
        if failures.len() > before {
            let (_, world) = generated_board_watching(seed, &registry, &cache, &vocabulary, false);
            let (_, watched) = generated_board_watching(seed, &registry, &cache, &vocabulary, true);
            failures.push(format!("generated board {seed} is {}; for a card whose own text triggers on deaths, {}", described(&world), described(&watched)));
        }
    }
    assert!(casts > 0);
    assert!(failures.is_empty(), "{} of {casts} casts on generated boards {:?}, across the {} cards read, disagree with their text:\n  {}",
        failures.len(), generated_seeds(), cards.len(), failures.join("\n  "));
}

/// The small boards come one at a time in the order they were listed
/// whole in, and as many as counted: a share is the same boards whichever
/// way it is walked.
#[test]
fn the_small_boards_come_in_one_order() {
    let boards: Vec<Vec<usize>> = small_boards(3, 2).collect();
    assert_eq!(boards, [vec![], vec![0], vec![1], vec![2], vec![0, 0], vec![0, 1], vec![0, 2], vec![1, 1], vec![1, 2], vec![2, 2]]);
    for (pieces, size) in [(0, 2), (1, 3), (3, 2), (5, 3), (808, 2)] {
        assert_eq!(small_boards(pieces, size).count() as u128, small_boards_count(pieces, size), "{pieces} pieces, {size} at most");
    }
    assert_eq!(small_boards_count(808, 2), 327_645);
    assert_eq!(small_boards_count(2170, 2), 2_357_706);
}

/// The cards the grammar reads come in the order of their names, the same
/// in every process: a generated board is drawn from places in that list,
/// and a small board is counted out by them ([`readable`] says what
/// happened when they did not).
#[test]
fn the_cards_read_come_in_one_order() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    assert!(cards.windows(2).all(|pair| pair[0].0.name < pair[1].0.name), "the cards read, in the order of their names");
    let vocabulary = board_vocabulary(&cards);
    assert!(vocabulary.windows(2).all(|pair| pair[0].0.name < pair[1].0.name), "the boards' vocabulary, in the order of its names");
}

// ── Every small board ──────────────────────────────────────────────────
//
// The generated boards are a sample. These are a family counted out whole:
// every board of at most N things beside what every board holds, each
// thing any permanent of the vocabulary on either side in each state of
// wear, a creature token of each kind the set makes, or any card of the
// pool in either graveyard. Every card the grammar reads is cast on each,
// with the real engine, at every target set and every answer, and the
// games it ends in are held to the games the text allows. Within the
// family that is every case, not a draw of them: the engine's card proof,
// the engine itself under the card (`docs/plans/cards-in-the-loop.md`,
// part B).

/// One thing a small board holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Piece {
    /// The vocabulary's `card`th permanent on `side`, worn the `wear`th way.
    Permanent { card: usize, side: PlayerId, wear: usize },
    /// The `kind`th creature token on `side`, worn the `wear`th way.
    Token { kind: usize, side: PlayerId, wear: usize },
    /// The pool's `card`th card in `side`'s graveyard.
    Yard { card: usize, side: PlayerId },
}

/// The states of wear a small board's permanent may be in, each alone:
/// as it entered, tapped, damaged, with a +1/+1 counter, with a -1/-1
/// counter, with a regeneration shield, and the other player's card. The
/// first three are a permanent's of any kind; the rest are a creature's,
/// or, the last, a card's.
fn small_wears() -> [Wear; 7] {
    let fresh = Wear { tapped: false, damage: 0, plus: 0, minus: 0, shield: false, borrowed: false };
    [
        fresh,
        Wear { tapped: true, ..fresh },
        Wear { borrowed: true, ..fresh },
        Wear { damage: 1, ..fresh },
        Wear { plus: 1, ..fresh },
        Wear { minus: 1, ..fresh },
        Wear { shield: true, ..fresh },
    ]
}

/// The creature tokens a small board may hold: those the set makes (a 1/1
/// white Spirit with flying, a 2/2 black Zombie, a 2/2 green Wolf, a 2/2
/// blue Homunculus, a 4/4 white Angel with flying, a 2/2 black Vampire
/// with flying, a 5/5 black Demon with flying, a 1/2 green Spider with
/// reach), a 1/1 white Human, and two of no colour and no subtype, a 0/1
/// and a 3/3 with trample.
fn small_tokens() -> Vec<((i32, i32), Vec<Color>, Vec<String>, Vec<Keyword>)> {
    let of = |pt, color: Option<Color>, subtype: &str, keyword: Option<Keyword>| {
        (pt, color.into_iter().collect(), if subtype.is_empty() { vec![] } else { vec![subtype.to_string()] }, keyword.into_iter().collect())
    };
    vec![
        of((1, 1), Some(Color::White), "Spirit", Some(Keyword::Flying)),
        of((2, 2), Some(Color::Black), "Zombie", None),
        of((2, 2), Some(Color::Green), "Wolf", None),
        of((2, 2), Some(Color::Blue), "Homunculus", None),
        of((4, 4), Some(Color::White), "Angel", Some(Keyword::Flying)),
        of((2, 2), Some(Color::Black), "Vampire", Some(Keyword::Flying)),
        of((5, 5), Some(Color::Black), "Demon", Some(Keyword::Flying)),
        of((1, 2), Some(Color::Green), "Spider", Some(Keyword::Reach)),
        of((1, 1), Some(Color::White), "Human", None),
        of((0, 1), None, "", None),
        of((3, 3), None, "", Some(Keyword::Trample)),
    ]
}

/// A creature token of those characteristics on `controller`'s side, on
/// both sides.
fn place_token(state: &mut GameState, world: &mut World, controller: PlayerId,
    (power, toughness): (i32, i32), colors: &[Color], subtypes: &[String], keywords: &[Keyword]) -> ObjectId {
    let id = state.create_object(CardId(0), controller, Zone::Battlefield, Some(power), Some(toughness));
    {
        let o = state.get_object_mut(id).expect("just made");
        o.is_token = true;
        o.summoning_sick = false;
        // As a token is named (CR 111.4): its subtypes and the word Token.
        o.name = if subtypes.is_empty() { "Token".to_string() } else { format!("{} Token", subtypes.join(" ")) };
        o.colors = colors.to_vec();
        o.card_types = vec![CardType::Creature];
        o.subtypes = subtypes.to_vec();
        o.keywords = keywords.to_vec();
    }
    world.permanents.insert(id, creature_token((power, toughness), colors, subtypes, keywords, controller));
    id
}

/// Every piece a small board may hold, in a fixed order: each permanent of
/// the vocabulary and each token on each side, in each state of wear that
/// is one of its kind's when `worn` and as it entered otherwise; then each
/// card of the pool in each graveyard.
fn small_pieces(vocabulary: &[(Printed, Spec)], pool: &[&str], worn: bool) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let wears = |creature: bool, card: bool| -> Vec<usize> {
        if !worn { vec![0] } else if creature { (0..7).filter(|w| card || *w != 2).collect() } else { vec![0, 1, 2] }
    };
    for side in [P0, P1] {
        for (card, (printed, _)) in vocabulary.iter().enumerate() {
            for wear in wears(printed.has_type("Creature"), true) {
                pieces.push(Piece::Permanent { card, side, wear });
            }
        }
        for kind in 0..small_tokens().len() {
            for wear in wears(true, false) {
                pieces.push(Piece::Token { kind, side, wear });
            }
        }
    }
    for side in [P0, P1] {
        for card in 0..pool.len() {
            pieces.push(Piece::Yard { card, side });
        }
    }
    pieces
}

/// The board of `pieces`, or none if it is not one of the family: a
/// permanent that could not be worn as asked (a -1/-1 counter or a point of
/// damage on a creature of toughness 1 is that creature dead, and the
/// board without it is another of the family), a creature the board's
/// statics leave with no toughness, two of one legendary permanent under
/// one player, more than one permanent whose text
/// triggers on a death, or one at all when `watched` (the card cast is
/// one, as on the generated boards).
fn small_board(pieces: &[Piece], registry: &CardRegistry, cache: &BTreeMap<String, Printed>,
    vocabulary: &[(Printed, Spec)], pool: &[&str], watched: bool) -> Option<(GameState, World)> {
    let (mut state, mut world) = empty_board(registry);
    let wears = small_wears();
    let tokens = small_tokens();
    let mut watching = usize::from(watched);
    let mut placed = Vec::new();
    for piece in pieces {
        match *piece {
            Piece::Permanent { card, side, wear } => {
                let (printed, spec) = &vocabulary[card];
                watching += usize::from(spec.dies.is_some() || spec.watch.is_some());
                // Two of one legendary permanent under one player: the
                // legend rule takes one (CR 704.5j), and the board without
                // it is another of the family.
                if printed.type_line.contains("Legendary")
                    && world.permanents.values().any(|m| m.controller == side && m.name.as_deref() == Some(printed.name.as_str()))
                {
                    return None;
                }
                let id = named_permanent(&mut state, registry, &printed.name, side);
                world.permanents.insert(id, model_of(spec, printed, side));
                placed.push((id, wears[wear]));
            }
            Piece::Token { kind, side, wear } => {
                let (pt, colors, subtypes, keywords) = &tokens[kind];
                let id = place_token(&mut state, &mut world, side, *pt, colors, subtypes, keywords);
                placed.push((id, wears[wear]));
            }
            Piece::Yard { card, side } => {
                let name = pool[card];
                let id = card_in_graveyard(&mut state, registry, name, side);
                world.yard.insert(id, Model::printed(&cache[name], side));
                world.graveyard[side.0 as usize].push(name.to_string());
            }
        }
    }
    if watching > 1 {
        return None;
    }
    // Worn once all are placed, so that damage is short of the toughness
    // the whole board gives.
    for (id, w) in &placed {
        put_wear(&mut state, &mut world, *id, *w);
        let m = &world.permanents[id];
        if m.damage != w.damage || m.counters != (w.plus, w.minus) || m.shields != u32::from(w.shield) {
            return None;
        }
    }
    world.refresh();
    let stands = world.permanents.values()
        .all(|m| !m.is_creature() || world.pt_of(m).1.is_some_and(|t| t > 0 && i64::from(t) > i64::from(m.damage)));
    stands.then_some((state, world))
}

/// Whether the board of `on` holds, under the first player, the legendary
/// permanent `card` is: a check that puts the card there too would make
/// two of it, which the legend rule does not leave (CR 704.5j), so that
/// board is not one the card is checked on.
fn second_legend(card: &Printed, on: &[Piece], small: &Small) -> bool {
    card.type_line.contains("Legendary")
        && on.iter().any(|piece| matches!(piece, Piece::Permanent { card: c, side, .. } if *side == P0 && small.vocabulary[*c].0.name == card.name))
}

/// [`small_board`] for a card of `spec`: none on a board that triggers on
/// deaths if the card does, and Kindercatch on the opponent's side as well
/// for a counterspell, as [`generated_board_for`] has it.
fn small_board_for(spec: &Spec, pieces: &[Piece], registry: &CardRegistry, cache: &BTreeMap<String, Printed>,
    vocabulary: &[(Printed, Spec)], pool: &[&str]) -> Option<(GameState, World)> {
    let watches = spec.dies.is_some() || spec.watch.is_some();
    let (mut state, mut world) = small_board(pieces, registry, cache, vocabulary, pool, watches)?;
    if spec.slots.iter().any(|s| matches!(s, Slot::Spell(_))) {
        let id = named_permanent(&mut state, registry, "Kindercatch", P1);
        world.permanents.insert(id, Model::printed_with_faces(&cache["Kindercatch"], P1));
        world.refresh();
    }
    Some((state, world))
}

/// The boards of at most `size` pieces, each a list of indices into
/// `pieces` in order (a board is a multiset of pieces: two of one
/// permanent are a board, and no order of them is another): the empty
/// board, then those of one piece, of two and so on, each size in
/// dictionary order. One at a time, as the boards of three pieces are 88
/// million.
fn small_boards(pieces: usize, size: usize) -> SmallBoards {
    SmallBoards { pieces, size, next: Some(Vec::new()) }
}

/// [`small_boards`], as it goes.
#[derive(Clone)]
struct SmallBoards {
    pieces: usize,
    size: usize,
    next: Option<Vec<usize>>,
}

impl Iterator for SmallBoards {
    type Item = Vec<usize>;

    fn next(&mut self) -> Option<Vec<usize>> {
        let board = self.next.take()?;
        // The next of its size: its last piece that is not the last piece
        // of all moved on one, and each after it brought back to that; or,
        // with none, the first board of one piece more.
        let mut after = board.clone();
        self.next = match (0..after.len()).rev().find(|&i| after[i] + 1 < self.pieces) {
            Some(i) => {
                let piece = after[i] + 1;
                after[i..].fill(piece);
                Some(after)
            }
            None => (board.len() < self.size && self.pieces > 0).then(|| vec![0; board.len() + 1]),
        };
        Some(board)
    }
}

/// How many boards [`small_boards`] gives: the multisets of each size up
/// to `size`.
fn small_boards_count(pieces: usize, size: usize) -> u128 {
    let mut total = 0;
    for k in 0..=size {
        // C(pieces + k - 1, k).
        let mut c: u128 = 1;
        for j in 0..k {
            c = c * (pieces + k - 1 - j) as u128 / (j as u128 + 1);
        }
        if pieces > 0 || k == 0 {
            total += c;
        }
    }
    total
}

/// What `CARD_SEMANTICS_SMALL` asks for: the size of the boards, 0 if it
/// is not set.
fn small_size() -> usize {
    std::env::var("CARD_SEMANTICS_SMALL").ok().map_or(0, |v| v.parse().expect("a number of pieces"))
}

/// What a check on every small board is handed: the registry, the Oracle
/// records, the cards the grammar reads, the boards' vocabulary and the
/// pool's names.
struct Small<'a> {
    registry: &'a CardRegistry,
    cache: &'a BTreeMap<String, Printed>,
    cards: &'a [(Printed, Spec)],
    vocabulary: &'a [(Printed, Spec)],
    pool: &'a [&'a str],
}

/// `check` on every small board: every board of at most
/// `CARD_SEMANTICS_SMALL` pieces ([`small_pieces`]), each permanent in each
/// state of wear on boards of one piece and as it entered on larger ones
/// (`CARD_SEMANTICS_SMALL_WORN=1` wears those too). `cargo test` alone
/// runs every hundredth board of one piece. `CARD_SEMANTICS_SHARD=K/N`
/// runs the Kth of N shares of the boards, and the boards of a run are
/// shared out among the machine's cores. A failure names its board by its
/// pieces, and `CARD_SEMANTICS_SMALL_BOARD=I,J` (with the same
/// `CARD_SEMANTICS_SMALL`) plays that board alone.
/// `CARD_SEMANTICS_SMALL_WITH=NAME` plays only the boards that hold a card
/// of that name, on the battlefield or in a graveyard: every board a card
/// new to the boards is on, without the rest again.
///
/// `check` is given a board's pieces and what names the board in a
/// failure, and pushes its disagreements and counts what it checked.
fn on_every_small_board(what: &str, check: &(dyn Fn(&Small, &[Piece], &str, &mut Vec<String>, &mut usize) + Sync)) {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let vocabulary = board_vocabulary(&cards);
    let mut pool: Vec<&str> = registry.all_names().into_iter().filter(|n| cache.contains_key(*n)).collect();
    pool.sort_unstable();
    let size = small_size();
    let worn = size <= 1 || std::env::var("CARD_SEMANTICS_SMALL_WORN").is_ok();
    let pieces = small_pieces(&vocabulary, &pool, worn);
    // One board alone, as a failure names it: `CARD_SEMANTICS_SMALL_BOARD=3,411`.
    let one: Option<Vec<usize>> = std::env::var("CARD_SEMANTICS_SMALL_BOARD").ok()
        .map(|v| v.split(',').filter(|i| !i.is_empty()).map(|i| i.trim().parse().expect("a piece")).collect());
    let boards = if one.is_some() { 1 } else { small_boards_count(pieces.len(), size.max(1)) };
    let (share, shares) = std::env::var("CARD_SEMANTICS_SHARD").ok().map_or((0, 1), |v| {
        let (k, n) = v.split_once('/').expect("K/N");
        (k.parse::<usize>().expect("a share"), n.parse::<usize>().expect("a number of shares"))
    });
    // Only the boards that hold a card of one name.
    let with: Option<String> = std::env::var("CARD_SEMANTICS_SMALL_WITH").ok();
    let holds = |board: &[usize]| with.as_deref().is_none_or(|name| board.iter().any(|&i| match pieces[i] {
        Piece::Permanent { card, .. } => vocabulary[card].0.name == name,
        Piece::Yard { card, .. } => pool[card] == name,
        Piece::Token { .. } => false,
    }));
    // Without the variable, a sample: every hundredth board.
    let stride = if size == 0 { 100 } else { 1 };
    // This share's boards, in the order of all of them: each worker walks
    // them all and plays every `workers`th of the share's.
    let mine = || -> Box<dyn Iterator<Item = Vec<usize>>> {
        match &one {
            Some(board) => Box::new(std::iter::once(board.clone())),
            None => Box::new(small_boards(pieces.len(), size.max(1)).enumerate()
                .filter(move |(i, _)| i % stride == 0 && i % shares == share)
                .map(|(_, b)| b)),
        }
    };
    let workers = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let small = Small { registry: &registry, cache: &cache, cards: &cards, vocabulary: &vocabulary, pool: &pool };
    let (small, pieces, mine, holds) = (&small, &pieces, &mine, &holds);
    let results: Vec<(Vec<String>, usize, usize, usize)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers).map(|worker| scope.spawn(move || {
            let mut failures = Vec::new();
            let (mut checked, mut stood, mut played) = (0, 0, 0);
            for board in mine().skip(worker).step_by(workers).filter(|b| holds(b)) {
                played += 1;
                let on: Vec<Piece> = board.iter().map(|&i| pieces[i]).collect();
                let made = small_board(&on, small.registry, small.cache, small.vocabulary, small.pool, false);
                stood += usize::from(made.is_some());
                let before = failures.len();
                // A check that gives up (the reference meeting what it does
                // not play) is a failure of its board, named like any other.
                let played = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    check(small, &on, &format!(" on small board {board:?}"), &mut failures, &mut checked);
                }));
                if let Err(why) = played {
                    let why = why.downcast_ref::<String>().cloned()
                        .or_else(|| why.downcast_ref::<&str>().map(|s| (*s).to_string()))
                        .unwrap_or_default();
                    failures.push(format!("the check gave up on small board {board:?}: {}", why.chars().take(300).collect::<String>()));
                }
                if failures.len() > before {
                    let world = made.or_else(|| small_board(&on, small.registry, small.cache, small.vocabulary, small.pool, true))
                        .map_or_else(|| "not a board of the family".to_string(), |(_, w)| described(&w));
                    failures.push(format!("small board {board:?} is {on:?}: {world}"));
                }
            }
            (failures, checked, stood, played)
        })).collect();
        handles.into_iter().map(|h| h.join().expect("a worker")).collect()
    });
    let failures: Vec<String> = results.iter().flat_map(|(f, _, _, _)| f.iter().cloned()).collect();
    let checked: usize = results.iter().map(|(_, c, _, _)| c).sum();
    let stood: usize = results.iter().map(|(_, _, s, _)| s).sum();
    let played: usize = results.iter().map(|(_, _, _, p)| p).sum();
    println!("small boards: {} pieces, {boards} boards of at most {} of them, {played} in this share, {stood} of those boards of the family, {checked} {what}",
        pieces.len(), size.max(1));
    assert!(checked > 0);
    // Each disagreement, not the line after a board's that says what the
    // board is.
    let disagreements = failures.iter().filter(|f| !f.starts_with("small board ")).count();
    assert!(failures.is_empty(), "{disagreements} of {checked} {what} on small boards, across the {} cards read, disagree with their text:\n  {}",
        cards.len(), failures.join("\n  "));
}

/// Every card the grammar reads, cast on every small board
/// ([`on_every_small_board`]) at every target set its text allows and
/// every way its questions can be answered, and the games the engine ends
/// in held to the games the text allows.
#[test]
fn every_readable_card_does_what_its_text_says_on_every_small_board() {
    on_every_small_board("casts", &check_casts_on);
}

/// Every card the grammar reads cast on the board `on`, as
/// [`every_readable_card_does_what_its_text_says_on_every_small_board`]
/// plays each board.
fn check_casts_on(small: &Small, on: &[Piece], which: &str, failures: &mut Vec<String>, casts: &mut usize) {
    for (card, spec) in small.cards.iter().filter(|(_, s)| s.land.is_none() && !s.bans_a_chosen_name) {
        let Some(made) = small_board_for(spec, on, small.registry, small.cache, small.vocabulary, small.pool) else { continue };
        check_cast_on(card, spec, which, made, small.registry, small.cache, failures, casts);
    }
}

/// The board on which a spell once drew from a library in the order it
/// had before a shuffle (`docs/plans/cards-in-the-loop.md`, "What it has
/// found so far"), every card cast on it again and every watcher of casts
/// placed on it. A Bitterheart Witch alone: sacrificed to Altar's Reap,
/// or dead of a Burning Vengeance that a Think Twice cast by flashback
/// set off, she searches her controller's library and shuffles it before
/// the spell resolves, and the cards it draws are then any of that
/// library (CR 701.24a). Her search kept her off every board until the
/// reference played that.
#[test]
fn casts_agree_where_a_death_shuffles_the_library_before_the_spell_draws_from_it() {
    let boards = [vec![Named::Permanent("Bitterheart Witch", P0)]];
    let (mut failures, cast) = on_named_boards(&boards, &check_casts_on);
    let (watched_failures, watched) = on_named_boards(&boards, &check_cast_watchers_on);
    failures.extend(watched_failures);
    assert!(cast > 0 && watched > 0);
    assert!(failures.is_empty(), "{} of {} casts beside a Bitterheart Witch disagree:\n  {}", failures.len(), cast + watched, failures.join("\n  "));
}

/// Every activated ability the grammar reads, its permanent placed on
/// every small board ([`on_every_small_board`]) under the player whose
/// turn it is: offered at exactly the targets and sacrifices its text
/// allows there, and activated at each and resolved it does what its text
/// says ([`check_activated_on`]). Either face of a double-faced card; not
/// the abilities [`every_readable_activated_ability_does_what_its_text_says`]
/// leaves to a test of their own.
#[test]
fn every_readable_activated_ability_does_what_its_text_says_on_every_small_board() {
    let backs = {
        let registry = registry();
        let cache = oracle_cache();
        back_faces(&readable(&registry, &cache).0)
    };
    on_every_small_board("abilities", &|small, on, which, failures, checked| {
        check_activated_abilities_on(&backs, small, on, which, failures, checked);
    });
}

/// Every activated ability read, of the cards and of `backs`, on the
/// board `on`, as
/// [`every_readable_activated_ability_does_what_its_text_says_on_every_small_board`]
/// plays each board.
fn check_activated_abilities_on(backs: &[(Printed, Spec)], small: &Small, on: &[Piece], which: &str, failures: &mut Vec<String>, checked: &mut usize) {
    for (card, spec) in small.cards.iter().chain(backs).filter(|(c, _)| !second_legend(c, on, small)) {
        let abilities = spec.activated.iter()
            .filter(|a| !a.pays_the_exiled_cards_cost && !a.spec.effects.contains(&Effect::ShuffleIntoLibraryRevealUntilNamed));
        for ability in abilities {
            let Some(made) = small_board_for(spec, on, small.registry, small.cache, small.vocabulary, small.pool) else { continue };
            *checked += 1;
            let name = format!("{}'s ability {}{which}", card.name, ability.index);
            check_activated_on(card, spec, ability, None, None, false, &name, made, small.cards, small.registry, small.cache, failures);
        }
    }
}

/// The boards on which a legendary permanent once disagreed
/// (`docs/plans/cards-in-the-loop.md`, "What it has found so far"), each
/// played again. A Geist of Saint Traft, for Cackling Counterpart cast and
/// cast by flashback: the token is a copy of a legend and so that legend
/// (CR 707.2), and its controller keeps one of the two (704.5j). A
/// Grimoire of the Dead, for a second cast beside it: the two alike, and
/// the question asked all the same. The other player's Olivia Voldaren,
/// for an Olivia's "gain control of target Vampire for as long as you
/// control Olivia Voldaren": kept in place of the Olivia that took her,
/// she goes back, that Olivia gone (201.5, 611.2b). And a Grimgrin
/// attacking into one creature: his trigger destroys it before blockers
/// are declared, so it blocks nothing (508.2, 509.1).
#[test]
fn legendary_permanents_agree_on_the_boards_that_once_did_not() {
    let backs = {
        let registry = registry();
        let cache = oracle_cache();
        back_faces(&readable(&registry, &cache).0)
    };
    let geist = [vec![Named::Permanent("Geist of Saint Traft", P0)]];
    let grimoire = [vec![Named::Permanent("Grimoire of the Dead", P0)]];
    let olivia = [vec![Named::Permanent("Olivia Voldaren", P1)]];
    let grimgrin = [vec![Named::Permanent("Grimgrin, Corpse-Born", P0), Named::Permanent("Walking Corpse", P1)]];
    let mut failures = Vec::new();
    let mut checked = 0;
    let mut played = |(f, n): (Vec<String>, usize)| {
        assert!(n > 0);
        failures.extend(f);
        checked += n;
    };
    played(on_named_boards(&geist, &check_casts_on));
    played(on_named_boards(&geist, &check_flashback_spells_on));
    played(on_named_boards(&grimoire, &check_casts_on));
    played(on_named_boards(&olivia, &|small, on, which, failures, checked| {
        check_activated_abilities_on(&backs, small, on, which, failures, checked);
    }));
    played(on_named_boards(&grimgrin, &|small, on, which, failures, combats| {
        let made = small_board(on, small.registry, small.cache, small.vocabulary, small.pool, false).expect("a board of the family");
        check_combat_on(which, made, small.registry, failures, combats);
    }));
    assert!(failures.is_empty(), "{} of {checked} plays beside a legendary permanent disagree:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every instant and sorcery the grammar reads with flashback, cast from
/// its owner's graveyard for its flashback cost on every small board
/// ([`on_every_small_board`], [`check_flashback_on`]); a board that holds
/// the card in that graveyard already casts that one.
#[test]
fn every_flashback_spell_does_what_its_text_says_on_every_small_board() {
    on_every_small_board("flashback casts", &check_flashback_spells_on);
}

/// Every flashback spell cast by flashback on the board `on`, as
/// [`every_flashback_spell_does_what_its_text_says_on_every_small_board`]
/// plays each board.
fn check_flashback_spells_on(small: &Small, on: &[Piece], which: &str, failures: &mut Vec<String>, casts: &mut usize) {
    let flashbacks = small.cards.iter()
        .filter(|(_, s)| s.flashback.is_some() && s.additional.is_none() && !s.slots.iter().any(|s| matches!(s, Slot::Spell(_))));
    for (card, spec) in flashbacks {
        let Some(made) = small_board_for(spec, on, small.registry, small.cache, small.vocabulary, small.pool) else { continue };
        check_flashback_on(card, spec, spec.flashback.as_ref().expect("filtered"), which, made, small.registry, small.cache, failures, casts);
    }
}

/// The board of three pieces on which a flashback spell once disagreed
/// (`docs/plans/cards-in-the-loop.md`, "What it has found so far"), every
/// flashback spell cast on it again. A Selhoff Occultist, the other
/// player's Boneyard Wurm and the one creature card in that player's
/// graveyard: Memory's Journey shuffles the card into their library, the
/// Wurm dies a 0/0, and the Occultist's trigger mills a library whose top
/// card is then any card of it (CR 701.24a).
#[test]
fn flashback_agrees_on_the_three_piece_board_that_once_did_not() {
    let boards = [vec![Named::Permanent("Selhoff Occultist", P0), Named::Permanent("Boneyard Wurm", P1), Named::Yard("Reckless Waif", P1)]];
    let (failures, checked) = on_named_boards(&boards, &check_flashback_spells_on);
    assert!(checked > 0);
    assert!(failures.is_empty(), "{} of {checked} flashback casts on the board that once disagreed do again:\n  {}", failures.len(), failures.join("\n  "));
}

/// One permanent with an upkeep trigger, or that keeps something tapped,
/// placed on one board under P0, and the turn of `active` begun from the
/// end step before it: the untap step, the upkeep and its trigger if this
/// is the upkeep its text names, each way it can resolve, and the draw
/// (CR 502-504), against what [`next_turn_outcomes`] says; `borrowed`
/// makes it the other player's card, and `which` names the board in what
/// is reported. An Aura is put on a creature of the board, and is not
/// played on a board with none.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn check_turn_begins_on(card: &Printed, spec: &Spec, active: PlayerId, borrowed: bool, which: &str, (mut state, mut world): (GameState, World),
    cards: &[(Printed, Spec)], registry: &CardRegistry, failures: &mut Vec<String>, upkeeps: &mut usize) {
    let curse = spec.upkeep.as_ref().is_some_and(|u| u.enchanted_player);
    let id = if curse {
        let id = attach_curse_to_player(&mut state, &registry, &card.name, P0, P1);
        world.permanents.insert(id, Model { attached: Some(Target::Player(P1)), ..model_of(spec, card, P0) });
        id
    } else if spec.enchants {
        // On the Grizzly Bears if the board has them, on any creature
        // otherwise; with none to enchant there is nothing to play.
        let Some(bears) = world.permanents.iter()
            .find(|(_, m)| m.name.as_deref() == Some("Grizzly Bears"))
            .or_else(|| world.permanents.iter().find(|(_, m)| m.is_creature()))
            .map(|(id, _)| *id)
        else { return };
        let id = named_permanent(&mut state, &registry, &card.name, P0);
        state.attach(id, bears);
        state.get_object_mut(bears).expect("on the board").tapped = true;
        world.permanents.get_mut(&bears).expect("on the board").tapped = true;
        world.permanents.insert(id, Model { attached: Some(Target::Object(bears)), ..model_of(spec, card, P0) });
        id
    } else {
        let id = place_face(&mut state, &mut world, &registry, card, spec, P0);
        // A creature that keeps itself tapped, tapped, so that is
        // what its text has to do.
        let tapped = spec.statics.iter().any(|st| matches!(st, Static::RestrictsItself { what } if what.contains(&Restriction::DoesntUntap)));
        state.get_object_mut(id).expect("just placed").tapped = tapped;
        world.permanents.get_mut(&id).expect("just placed").tapped = tapped;
        id
    };
    if borrowed {
        state.get_object_mut(id).expect("just placed").owner = P1;
        world.permanents.get_mut(&id).expect("just placed").owner = P1;
    }
    // Three of what the trigger counts, so that half of it rounds.
    let counted = spec.upkeep.iter().flat_map(|u| &u.trigger.spec.effects).filter_map(|e| match e {
        Effect::Tokens { half_of: Some(Filter(clauses)), .. } => Some(clauses),
        _ => None,
    });
    for clause in counted.flatten() {
        add_creatures_of(&mut state, &mut world, &registry, &cards, clause.head.as_deref().expect("a subtype"), 3, P0);
    }
    world.refresh();
    // A creature the board leaves with no toughness (a Splinterfright with
    // no creature card in its graveyard) is dead before any turn begins:
    // not a board to begin one on.
    if world.permanents.get(&id).is_some_and(|m| m.is_creature() && world.pt_of(m).1.is_some_and(|t| t <= 0)) {
        return;
    }
    // Every land tapped in the turn before, so the untap step has
    // something to untap, and something to leave tapped.
    for (land, m) in world.permanents.iter_mut().filter(|(_, m)| m.types.iter().any(|t| t == "land")) {
        m.tapped = true;
        state.get_object_mut(*land).expect("on the battlefield").tapped = true;
    }
    let before = if active == P0 { P1 } else { P0 };
    state.step = Step::EndStep;
    state.active_player = before;
    state.priority_player = Some(before);
    state.num_spells_cast_this_turn = BTreeMap::from([(before, 1)]);
    *upkeeps += 1;
    let want = next_turn_outcomes(spec, &world, id, active);
    // The engine passes for a player with nothing to do, so the
    // first question after the draw is the active player's land
    // drop.
    // A trigger that does something at random is played over seeds, and
    // every way its text allows must be reached (Charmbreaker Devils with
    // two instants in the graveyard returns either).
    let random = spec.upkeep.as_ref().is_some_and(|u| is_random(&u.trigger.spec));
    let (got, asked) = questions_asked(|| if random {
        over_seeds(&state, registry, distinct(&want), |s| every_scene_ending(s, registry, Scene::Until(Step::PrecombatMain)))
    } else {
        every_scene_ending(&state, registry, Scene::Until(Step::PrecombatMain))
    });
    // Who answers what it asks: its controller, or the player its
    // text names, the enchanted player for a Curse.
    let targets = spec.upkeep.as_ref().map(|u| target_sets(&u.trigger.spec, &World { source: Some(id), ..world.clone() }, P0)).filter(|sets| sets.len() == 1).map(|mut sets| sets.remove(0)).unwrap_or_default();
    if let Some(why) = disagreement(&want, &got, &registry).or_else(|| stack_disagreement(&want, &world, &state, &got))
        .or_else(|| wrong_chooser(&triggers_text(spec), &targets, &world, P0, id, &asked))
    {
        failures.push(format!("{} in player {}'s turn{}{which}: {why}", card.name, active.0,
            if borrowed { ", its owner the other player" } else { "" }));
    }
}

/// Every permanent the grammar reads with an upkeep trigger, or that
/// keeps something tapped, placed on every small board
/// ([`on_every_small_board`]) under P0, either face, and each player's
/// turn begun ([`check_turn_begins_on`]): the board's own permanents
/// untap, lose their damage and shields, and stay as they are otherwise.
#[test]
fn every_turn_begins_as_its_text_says_on_every_small_board() {
    let backs = {
        let registry = registry();
        let cache = oracle_cache();
        back_faces(&readable(&registry, &cache).0)
    };
    let keeps_tapped = |s: &Spec| s.statics.iter().any(|st| matches!(st,
        Static::Restricts { what, .. } | Static::RestrictsItself { what } if what.contains(&Restriction::DoesntUntap)));
    on_every_small_board("upkeeps", &|small, on, which, failures, upkeeps| {
        for (card, spec) in small.cards.iter().chain(&backs).filter(|(c, s)| (s.upkeep.is_some() || keeps_tapped(s)) && !second_legend(c, on, small)) {
            for active in [P0, P1] {
                let Some(made) = small_board_for(spec, on, small.registry, small.cache, small.vocabulary, small.pool) else { continue };
                check_turn_begins_on(card, spec, active, false, which, made, small.cards, small.registry, failures, upkeeps);
            }
        }
    });
}

/// One permanent with an end step trigger placed on one board under P0,
/// and the turn of `active` ended from its second main phase: the end
/// step and its trigger where its text names this one, each way it can
/// resolve, the cleanup, and the next turn begun (CR 513, 514), against
/// [`end_step_outcomes`] and [`next_turn_outcomes`]. `other` is its other
/// face's text, for the upkeep after a trigger that turned it over;
/// `attacked` has it attacked this turn, `borrowed` makes it the other
/// player's card, and `which` names the board in what is reported. A
/// creature the board leaves with no toughness is not played.
#[allow(clippy::too_many_arguments)]
fn check_turn_ends_on(card: &Printed, spec: &Spec, other: Option<&Spec>, active: PlayerId, borrowed: bool, attacked: bool, which: &str,
    (mut state, mut world): (GameState, World), registry: &CardRegistry, failures: &mut Vec<String>, ends: &mut usize) {
    let id = place_face(&mut state, &mut world, registry, card, spec, P0);
    if borrowed {
        state.get_object_mut(id).expect("just placed").owner = P1;
        world.permanents.get_mut(&id).expect("just placed").owner = P1;
    }
    let which = format!("{which}{}{}", if attacked { ", having attacked" } else { "" },
        if borrowed { ", its owner the other player" } else { "" });
    if attacked {
        state.get_object_mut(id).expect("just placed").attacked_on_turn = Some(state.turn_number);
    }
    world.refresh();
    if world.permanents.get(&id).is_some_and(|m| m.is_creature() && world.pt_of(m).1.is_some_and(|t| t <= 0)) {
        return;
    }
    *ends += 1;
    state.step = Step::PostcombatMain;
    state.active_player = active;
    state.priority_player = Some(active);
    state.num_spells_cast_this_turn = BTreeMap::from([(active, 1)]);
    let next = if active == P0 { P1 } else { P0 };
    let placed = world.permanents[&id].transformed;
    let want: Vec<World> = end_step_outcomes(spec, &world, id, active, attacked).into_iter()
        .flat_map(|w| {
            let turned = w.permanents.get(&id).is_some_and(|m| m.transformed != placed);
            let now = if turned { other.expect("the face it turned to reads") } else { spec };
            next_turn_outcomes(now, &w, id, next)
        })
        .collect();
    let (got, asked) = questions_asked(|| every_scene_ending(&state, registry, Scene::NextTurn(Step::PrecombatMain)));
    if let Some(why) = disagreement(&want, &got, registry).or_else(|| stack_disagreement(&want, &world, &state, &got))
        .or_else(|| wrong_chooser(&triggers_text(spec), &[], &world, P0, id, &asked))
    {
        failures.push(format!("{} in player {}'s turn{which}: {why}", card.name, active.0));
    }
}

/// Every permanent the grammar reads with an end step trigger, either
/// face, placed on every small board ([`on_every_small_board`]) under P0,
/// and each player's turn ended ([`check_turn_ends_on`]).
#[test]
fn every_turn_ends_as_its_text_says_on_every_small_board() {
    let backs = {
        let registry = registry();
        let cache = oracle_cache();
        back_faces(&readable(&registry, &cache).0)
    };
    on_every_small_board("end steps", &|small, on, which, failures, ends| {
        for (card, spec) in small.cards.iter().chain(&backs).filter(|(c, s)| s.end_step.is_some() && !second_legend(c, on, small)) {
            let front = cached_oracle().values().find(|f| f.back.as_ref().is_some_and(|b| b.name == card.name));
            let other: Option<Spec> = match front {
                Some(f) => read_creature(f).ok(),
                None => card.back.as_deref().and_then(back_face_reads),
            };
            for active in [P0, P1] {
                let Some(made) = small_board_for(spec, on, small.registry, small.cache, small.vocabulary, small.pool) else { continue };
                check_turn_ends_on(card, spec, other.as_ref(), active, false, false, which, made, small.registry, failures, ends);
            }
        }
    });
}

/// One loyalty ability of a planeswalker placed on one board under P0 at
/// `loyalty`: the engine gives it the abilities its text has, at their
/// costs; offers this one at exactly the targets its text allows when the
/// loyalty pays for it (CR 606.3, 606.6) and not with a spell on the stack;
/// and activated at each and resolved it does what its text says, every
/// way its questions can be answered, with what the board's own triggers
/// then do. `card` is the card placed, turned to its back if `back`;
/// `walker` its read face, `k` the ability's place among its abilities,
/// `need` the loyalty it costs, and `name` names it in what is reported.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn check_loyalty_on(card: &Printed, back: bool, walker: &Walker, k: usize, loyalty: u32, need: u32, borrowed: bool, name: &str,
    (mut state, mut world): (GameState, World), registry: &CardRegistry, cache: &BTreeMap<String, Printed>, failures: &mut Vec<String>) {
    let ability = &walker.abilities[k];
    let card_id = registry.get_id_by_name(&card.name).expect("a card in the pool");
    let behavior = registry.get(card_id).expect("a card in the pool");
    let id = place_walker(&mut state, &mut world, &registry, card, back, loyalty, P0);
    if borrowed {
        state.get_object_mut(id).expect("just placed").owner = P1;
        world.permanents.get_mut(&id).expect("just placed").owner = P1;
    }
    // "Each player discards a card" with a choice for each, so
    // that who chooses first shows (CR 101.4).
    if ability.spec.effects.contains(&Effect::EachPlayerDiscards) {
        spell_in_hand(&mut state, &registry, "Plains", P1);
        world.hand[1].push("Plains".to_string());
    }
    world.refresh();
    let defs = behavior.loyalty_abilities(&state, id);
    if defs.len() != walker.abilities.len() {
        failures.push(format!("{name}: the engine gives it {} loyalty abilities, the text {}", defs.len(), walker.abilities.len()));
        return;
    }
    let def = &defs[k];
    if def.loyalty_change != ability.change {
        failures.push(format!("{name}: costs {:+} loyalty, the text {:+}", def.loyalty_change, ability.change));
        return;
    }
    world.source = Some(id);
    let key = |t: &Vec<Target>| t.iter().map(target_key).collect::<Vec<_>>();
    let mut expected = if loyalty >= need { target_sets(&ability.spec, &world, P0) } else { Vec::new() };
    expected.sort_by_key(key);
    let offers = |state: &GameState| -> Vec<Vec<Target>> {
        engine::legal_actions(state, &registry).actions.into_iter()
            .filter_map(|a| match a {
                Action::ActivateLoyaltyAbility { object_id, ability_index, targets } if object_id == id && ability_index == def.ability_index => Some(targets),
                _ => None,
            })
            .collect()
    };
    let mut offered = offers(&state);
    offered.sort_by_key(key);
    if offered != expected {
        failures.push(format!("{name}: offered at {offered:?}, the text allows {expected:?}"));
        return;
    }
    let (mut busy, mut busy_world) = (state.clone(), world.clone());
    if the_opponent_holds_a_spell_if_they_can(&mut busy, &mut busy_world, &registry, &cache) && !offers(&busy).is_empty() {
        failures.push(format!("{name}: offered with a spell on the stack"));
    }
    for targets in &expected {
        let act = Action::ActivateLoyaltyAbility { object_id: id, ability_index: def.ability_index, targets: targets.clone() };
        // The cost, paid as it is activated, and the state-based
        // actions before anyone has priority again.
        let mut paid = world.clone();
        let m = paid.permanents.get_mut(&id).expect("the planeswalker");
        m.named_counters.insert("loyalty".to_string(), loyalty.checked_add_signed(ability.change).expect("affordable, as offered"));
        paid.state_based_actions();
        // And what its resolution set off on the board, each way.
        let want: Vec<World> = resolution_ways(&ability.spec, &paid, targets, P0).into_iter()
            .flat_map(|w| {
                let mut after = apply(&ability.spec, &w, targets, P0);
                after.state_based_actions();
                settle_triggers(after)
            })
            .map(|mut after| {
                after.refresh();
                after
            })
            .collect();
        let at = format!("{name} at {targets:?}");
        // Over seeds where what it set off reads a library it shuffled
        // (Garruk's search, then a Selhoff Occultist's mill for the
        // creature sacrificed): any card of it is on top (CR 701.24a).
        let (endings, asked) = questions_asked(|| if want.iter().any(|w| w.randomized) {
            over_seeds(&state, &registry, distinct(&want), |s| every_ending_from(s, &registry, None, Some(act.clone())))
        } else {
            every_ending_from(&state, &registry, None, Some(act.clone()))
        });
        if let Some(why) = disagreement(&want, &endings, &registry) {
            failures.push(format!("{at}: {why}"));
            continue;
        }
        if let Some(why) = wrong_chooser(&ability.spec, targets, &world, P0, id, &asked) {
            failures.push(format!("{at}: {why}"));
        }
        let endings = endings.expect("compared");
        // The planeswalker exiled in response, when its cost has
        // not already put it into the graveyard: the ability
        // resolves all the same (CR 113.7a), its answers chosen
        // among what is left, and what it does to or by the
        // planeswalker itself reads it as it last existed
        // (608.2h).
        if paid.permanents.contains_key(&id) {
            let mut gone = paid.clone();
            gone.leave(id, Dest::Exile);
            gone.refresh();
            let want: Vec<World> = resolution_ways(&ability.spec, &gone, targets, P0).into_iter()
                .flat_map(|w| {
                    let mut after = apply(&ability.spec, &w, targets, P0);
                    after.state_based_actions();
                    settle_triggers(after)
                })
                .map(|mut after| {
                    after.refresh();
                    after
                })
                .collect();
            let mut held = engine::submit_action(&state, &act, &registry);
            if held.stack.len() == 1 && held.priority_player == Some(P0) {
                held.move_object(id, Zone::Exile, &registry);
                let (endings, asked) = questions_asked(|| if want.iter().any(|w| w.randomized) {
                    over_seeds(&held, &registry, distinct(&want), |s| every_ending(s, &registry, None))
                } else {
                    every_ending(&held, &registry, None)
                });
                if let Some(why) = disagreement(&want, &endings, &registry)
                    .or_else(|| wrong_chooser(&ability.spec, targets, &world, P0, id, &asked))
                {
                    failures.push(format!("{at}, the planeswalker exiled in response: {why}"));
                }
            }
        }
        // As a set of endings, the piles hide who chose: every
        // pile is reachable whoever picks. So one division,
        // the first permanent against the rest: the target
        // player choosing either pile sacrifices that pile.
        if let ([Effect::PilesSacrificed { .. }], [Target::Player(p)]) = (&ability.spec.effects[..], &targets[..]) {
            let theirs: Vec<ObjectId> = paid.permanents.iter().filter(|(_, m)| m.controller == *p).map(|(id, _)| *id).collect();
            // With nothing of theirs to divide there is no division.
            let (first, rest) = theirs.split_first().map_or((None, &[][..]), |(f, r)| (Some(*f), r));
            for (pile, sacrificed) in first.into_iter().flat_map(|first| [(0, vec![first]), (1, rest.to_vec())]) {
                let first = &first.expect("a pile of it");
                // Where the pile's deaths set off a trigger of the board's,
                // the play has more to answer than the division and the
                // pile: the endings above hold those boards.
                let quiet = {
                    let mut after = apply(&ability.spec, &World { chosen: sacrificed.clone(), ..paid.clone() }, targets, P0);
                    after.state_based_actions();
                    let seen = World { died: Vec::new(), entered: Vec::new(), ..after.clone() }.observed();
                    let settled = settle_triggers(after);
                    settled.len() == 1 && settled[0].observed() == seen
                };
                if !quiet {
                    continue;
                }
                let script = [Answer::Objects(vec![*first]), Answer::Index(pile, String::new())];
                let want = {
                    let mut after = apply(&ability.spec, &World { chosen: sacrificed, ..paid.clone() }, targets, P0);
                    after.state_based_actions();
                    after
                };
                let got = match play_from(&state, &registry, None, Vec::new(), Some(Action::ActivateLoyaltyAbility {
                    object_id: id, ability_index: def.ability_index, targets: targets.clone() }), Scene::Main, &script) {
                    Ok(Played::Done(e)) => Ok(vec![*e]),
                    Ok(Played::Asks(_)) => Err("asked more than the division and the pile".to_string()),
                    Err(why) => Err(why),
                };
                if let Some(why) = disagreement(&[want], &got, &registry) {
                    failures.push(format!("{at}, the first permanent a pile of its own, pile {pile} chosen: {why}"));
                }
            }
        }
        if let Some(again) = endings.iter().find(|e| engine::legal_actions(e, &registry).actions.iter()
            .any(|a| matches!(a, Action::ActivateLoyaltyAbility { object_id, .. } if *object_id == id)))
        {
            failures.push(format!("{at}: a loyalty ability of it is offered again the same turn, with {} loyalty",
                again.get_counter_count(id, CounterType::Loyalty)));
        }
        // Played on into the opponent's turn, where what lasted
        // this one is gone (CR 514.2).
        if lasts_the_turn(&ability.spec) {
            if let ([after], [w]) = (&endings[..], &want[..]) {
                let mut after = after.clone();
                after.num_spells_cast_this_turn = BTreeMap::from([(P0, 1)]);
                let next = next_turn_outcomes(&Spec::default(), w, id, P1);
                if let Some(why) = disagreement(&next, &every_scene_ending(&after, &registry, Scene::NextTurn(Step::PrecombatMain)), &registry) {
                    failures.push(format!("{at}, in the next turn: {why}"));
                }
            }
        }
    }
}

/// Every loyalty ability the grammar reads, its planeswalker placed on
/// every small board ([`on_every_small_board`]) under P0, either face, at
/// its printed loyalty and at the loyalty the ability costs
/// ([`check_loyalty_on`]).
#[test]
fn every_loyalty_ability_does_what_its_text_says_on_every_small_board() {
    let walkers = planeswalker_faces();
    on_every_small_board("loyalty abilities", &|small, on, which, failures, checked| {
        check_loyalty_abilities_on(&walkers, small, on, which, failures, checked);
    });
}

/// Every loyalty ability the grammar reads, on one small board
/// ([`every_loyalty_ability_does_what_its_text_says_on_every_small_board`]).
fn check_loyalty_abilities_on(walkers: &[WalkerFace], small: &Small, on: &[Piece], which: &str, failures: &mut Vec<String>, checked: &mut usize) {
    for (face, front, walker) in walkers {
        let Ok(walker) = walker else { continue };
        let card = front.as_ref().unwrap_or(face);
        let card_id = small.registry.get_id_by_name(&card.name).expect("a card in the pool");
        let printed = small.registry.get(card_id).expect("a card in the pool").starting_loyalty().expect("a planeswalker's printed loyalty");
        for (k, ability) in walker.abilities.iter().enumerate() {
            let need = u32::try_from(-ability.change).unwrap_or(0);
            let mut loyalties = vec![printed, need];
            loyalties.retain(|l| *l > 0);
            loyalties.dedup();
            for loyalty in loyalties {
                let Some(made) = small_board(on, small.registry, small.cache, small.vocabulary, small.pool, false) else { continue };
                *checked += 1;
                let name = format!("{}'s ability {k} at {loyalty} loyalty{which}", face.name);
                check_loyalty_on(card, front.is_some(), walker, k, loyalty, need, false, &name, made, small.registry, small.cache, failures);
            }
        }
    }
}

/// The boards of three pieces on which a loyalty ability once ended
/// otherwise than the reference allowed, each built by name and every
/// loyalty ability played on it. What watches a death is whatever was on
/// the battlefield as it happened, a permanent that left in the same
/// event among them (CR 603.10a), and not creatures alone: Liliana of the
/// Veil's last ability, a Gutter Grime sacrificed in one pile with a
/// creature, and the Ooze the Grime still makes, a 0/0 with the Grime
/// gone, kept alive by the Glorious Anthem in the other pile. One board
/// in sixty of those of three pieces found it.
#[test]
fn loyalty_abilities_agree_on_the_three_piece_boards_that_once_did_not() {
    let walkers = planeswalker_faces();
    let boards: [[(&str, PlayerId); 3]; 2] = [
        [("Avacyn's Pilgrim", P1), ("Glorious Anthem", P1), ("Gutter Grime", P1)],
        [("Gutter Grime", P0), ("Hollowhenge Scavenger", P0), ("Intangible Virtue", P0)],
    ];
    let (failures, checked) = on_named_small_boards(&boards, &|small, on, which, failures, checked| {
        check_loyalty_abilities_on(&walkers, small, on, which, failures, checked);
    });
    assert!(checked > 0);
    assert!(failures.is_empty(), "{} of {checked} loyalty abilities on the boards that once disagreed do again:\n  {}", failures.len(), failures.join("\n  "));
}

/// `check`, as [`on_every_small_board`] hands it a board, on each of
/// `boards`: a board named by its permanents' cards and whose they are,
/// each as it entered. What it reports and how much it checked.
fn on_named_small_boards(boards: &[[(&str, PlayerId); 3]], check: &dyn Fn(&Small, &[Piece], &str, &mut Vec<String>, &mut usize)) -> (Vec<String>, usize) {
    let boards: Vec<Vec<Named>> = boards.iter().map(|board| board.iter().map(|(name, side)| Named::Permanent(name, *side)).collect()).collect();
    on_named_boards(&boards, check)
}

/// A piece of a board named by hand: a permanent of the boards' vocabulary
/// as it entered, or a card of the pool in a graveyard, each with whose.
#[derive(Clone, Copy, Debug)]
enum Named<'a> {
    Permanent(&'a str, PlayerId),
    Yard(&'a str, PlayerId),
}

/// Boards on which a loyalty ability's search shuffles a library that a
/// trigger of the board's then reads, each built by name and every
/// loyalty ability played on it. Garruk, the Veil-Cursed sacrifices the
/// Grizzly Bears: beside a Selhoff Occultist, whose trigger mills a card
/// of the library the search shuffled, and beside a Murder of Crows,
/// whose trigger draws one and then discards a card of the hand that
/// draw leaves. Either is any card of that library (CR 701.24a), which
/// the reference did not play, so that such an ability was kept off a
/// board with a death trigger; and the Crows' board is the one on which
/// the card on top was first chosen after the card discarded, a discard
/// of a card never drawn.
#[test]
fn loyalty_abilities_agree_where_a_search_shuffles_under_a_trigger_that_reads_the_library() {
    let walkers = planeswalker_faces();
    let boards = [
        vec![Named::Permanent("Grizzly Bears", P0), Named::Permanent("Selhoff Occultist", P0)],
        vec![Named::Permanent("Grizzly Bears", P0), Named::Permanent("Murder of Crows", P0)],
    ];
    let (failures, checked) = on_named_boards(&boards, &|small, on, which, failures, checked| {
        check_loyalty_abilities_on(&walkers, small, on, which, failures, checked);
    });
    assert!(checked > 0);
    assert!(failures.is_empty(), "{} of {checked} loyalty abilities on boards where a search shuffles under a trigger disagree:\n  {}", failures.len(), failures.join("\n  "));
}

/// [`on_named_small_boards`] for boards that may hold a card in a
/// graveyard as well.
fn on_named_boards(boards: &[Vec<Named>], check: &dyn Fn(&Small, &[Piece], &str, &mut Vec<String>, &mut usize)) -> (Vec<String>, usize) {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let vocabulary = board_vocabulary(&cards);
    let mut pool: Vec<&str> = registry.all_names().into_iter().filter(|n| cache.contains_key(*n)).collect();
    pool.sort_unstable();
    let small = Small { registry: &registry, cache: &cache, cards: &cards, vocabulary: &vocabulary, pool: &pool };
    let (mut failures, mut checked) = (Vec::new(), 0);
    for board in boards {
        let on: Vec<Piece> = board.iter().map(|piece| match piece {
            Named::Permanent(name, side) => {
                let card = vocabulary.iter().position(|(printed, _)| printed.name == *name)
                    .unwrap_or_else(|| panic!("{name} is a permanent of the boards' vocabulary"));
                Piece::Permanent { card, side: *side, wear: 0 }
            }
            Named::Yard(name, side) => {
                let card = pool.iter().position(|n| n == name).unwrap_or_else(|| panic!("{name} is a card of the pool"));
                Piece::Yard { card, side: *side }
            }
        }).collect();
        check(&small, &on, &format!(" on {board:?}"), &mut failures, &mut checked);
    }
    (failures, checked)
}

/// One werewolf placed on one board under P0, and two of its upkeeps
/// begun: after a turn in which no spells were cast it transforms to its
/// back face, keeping what has happened to it, and after one in which a
/// player cast two it transforms back (CR 603.4, 712.15); `which` names
/// the board in what is reported.
fn check_werewolf_on(card: &Printed, which: &str, (mut state, mut world): (GameState, World), registry: &CardRegistry, failures: &mut Vec<String>) {
    let id = named_permanent(&mut state, &registry, &card.name, P0);
    world.permanents.insert(id, Model::printed_with_faces(card, P0));
    // The upkeep starts, and with it each werewolf's trigger: first
    // after a quiet turn, then after a turn of two spells.
    for (phase, cast_last_turn) in [("after a turn with no spells", 0), ("after a turn of two spells", 2)] {
        state.step = Step::Upkeep;
        state.priority_player = Some(P0);
        state.num_spells_cast_last_turn = [(P1, cast_last_turn)].into_iter().filter(|(_, n)| *n > 0).collect();
        fire_step_trigger(&mut state, Step::Upkeep, &registry);
        for m in world.permanents.values_mut().filter(|m| m.other_face.is_some()) {
            if m.transformed == (cast_last_turn >= 2) {
                m.transform();
            }
        }
        let drawn = world.library[0].remove(0);
        world.hand[0].push(drawn);
        // On to the main phase, whatever a face's ability gives its
        // controller to do on the way.
        state = match play_from(&state, &registry, None, Vec::new(), None, Scene::Until(Step::PrecombatMain), &[]) {
            Ok(Played::Done(after)) => *after,
            Ok(Played::Asks(options)) => {
                failures.push(format!("{}{which} {phase}: the engine asked a question the text does not, answerable {options:?}", card.name));
                break;
            }
            Err(why) => {
                failures.push(format!("{}{which} {phase}: {why}", card.name));
                break;
            }
        };
        let (got, want) = (observe(&state, &registry), world.observed());
        if got != want {
            failures.push(format!("{}{which} {phase}:\n      {}", card.name, differences(&got, &want)));
            break;
        }
    }
}

/// Every werewolf the grammar reads, placed on every small board
/// ([`on_every_small_board`]) under P0, transforming and transforming back
/// ([`check_werewolf_on`]).
#[test]
fn every_readable_werewolf_transforms_as_its_text_says_on_every_small_board() {
    on_every_small_board("werewolves", &|small, on, which, failures, werewolves| {
        for (card, spec) in small.cards.iter().filter(|(_, s)| s.werewolf) {
            let Some(made) = small_board_for(spec, on, small.registry, small.cache, small.vocabulary, small.pool) else { continue };
            *werewolves += 1;
            check_werewolf_on(card, which, made, small.registry, failures);
        }
    });
}

/// One permanent that watches for permanents entering, placed on one
/// board under P0, and `caster` casting the creature card `creature`: the
/// creature enters every way its own text allows, and where the watcher's
/// text names it the trigger resolves every way it can, its "may" with a
/// cost paid from what floats or, `broke`, not payable; `borrowed` makes
/// the watcher the other player's card, and `which` names the board in
/// what is reported.
#[allow(clippy::too_many_arguments)]
fn check_enter_watcher_on(card: &Printed, spec: &Spec, (creature, caster, broke, borrowed): (&str, PlayerId, bool, bool), which: &str,
    (mut state, mut world): (GameState, World), registry: &CardRegistry, cache: &BTreeMap<String, Printed>, failures: &mut Vec<String>, casts: &mut usize) {
    let watch = spec.on_enter.as_deref().expect("a watcher of entries");
    let (printed, creature_spec) = (&cache[creature], read_creature(&cache[creature]).expect("reads"));
    let watcher = place_face(&mut state, &mut world, &registry, card, spec, P0);
    if borrowed {
        state.get_object_mut(watcher).expect("just placed").owner = P1;
        world.permanents.get_mut(&watcher).expect("just placed").owner = P1;
    }
    world.refresh();
    if world.permanents.get(&watcher).is_some_and(|m| m.is_creature() && world.pt_of(m).1.is_some_and(|t| t <= 0)) {
        return;
    }
    *casts += 1;
    let held = state.objects.values().find(|o| o.zone == Zone::Hand && o.owner == caster && o.name == creature).map(|o| o.id);
    let spell = match held {
        Some(id) => {
            let at = world.hand[caster.0 as usize].iter().position(|h| h == creature).expect("in the reference's hand");
            world.hand[caster.0 as usize].remove(at);
            id
        }
        None => spell_in_hand(&mut state, &registry, creature, caster),
    };
    fund(&mut state, caster, &mana_cost(&printed.mana_cost).expect("a cost"), 0);
    // What the trigger's "may" costs, floating, so that its payment
    // has one way to go.
    if broke {
        for (id, m) in world.permanents.iter_mut().filter(|(_, m)| m.controller == P0 && !m.is_creature()) {
            m.tapped = true;
            state.get_object_mut(*id).expect("on the battlefield").tapped = true;
        }
    }
    if let Some(cost) = watch.trigger.pay.as_ref().filter(|_| caster == P0 && !broke) {
        fund(&mut state, P0, cost, 0);
        for sym in &cost.symbols {
            match sym {
                ManaSymbol::Generic(n) => *world.pool[0].entry(ManaType::Colorless).or_insert(0) += n,
                ManaSymbol::Colored(c) => *world.pool[0].entry(ManaType::from(*c)).or_insert(0) += 1,
                other => panic!("no trigger read here costs {other:?}"),
            }
        }
    }
    state.active_player = caster;
    state.priority_player = Some(caster);
    let want: Vec<World> = creature_outcomes(&creature_spec, &world, caster, printed, spell).into_iter()
        .flat_map(|mut w| {
            let entered = w.permanents.get(&spell).is_some_and(|m| m.matches_from(&watch.entering, P0, spell == watcher));
            w.source = Some(watcher);
            if entered { trigger_outcomes(&watch.trigger, &w, P0) } else { vec![w] }
        })
        .collect();
    let (got, asked) = questions_asked(|| every_ending_from(&state, &registry, Some(spell), Some(cast_action(spell, Vec::new()))));
    let mut from = state.clone();
    from.stack_puts += 1;
    if let Some(why) = disagreement(&want, &got, &registry).or_else(|| stack_disagreement(&want, &world, &from, &got))
        .or_else(|| wrong_chooser(&triggers_text(spec), &[], &world, P0, watcher, &asked))
    {
        failures.push(format!("{} as player {} casts {creature}{}{}{which}: {why}", card.name, caster.0, if broke { " with no mana left" } else { "" },
            if borrowed { ", the watcher the other player's card" } else { "" }));
    }
}

/// Every permanent the grammar reads that watches for permanents
/// entering, placed on every small board ([`on_every_small_board`]) under
/// P0, as each player casts a creature its text may or may not name
/// ([`check_enter_watcher_on`]).
#[test]
fn every_enter_watcher_sees_what_its_text_says_on_every_small_board() {
    on_every_small_board("casts beside a watcher", &|small, on, which, failures, casts| {
        for (card, spec) in small.cards.iter().filter(|(_, s)| s.on_enter.is_some()) {
            for case in [("Grizzly Bears", P0, false, false), ("Elite Inquisitor", P0, false, false), ("Elite Inquisitor", P1, false, false)] {
                let Some(made) = small_board_for(spec, on, small.registry, small.cache, small.vocabulary, small.pool) else { continue };
                check_enter_watcher_on(card, spec, case, which, made, small.registry, small.cache, failures, casts);
            }
        }
    });
}

/// What is cast beside a permanent that watches for spells being cast.
#[derive(Clone, Copy, Debug)]
enum CastBeside {
    /// Its controller's Think Twice, from their hand or by flashback from
    /// their graveyard.
    ThinkTwice { flashback: bool },
    /// Its controller's Grizzly Bears, a creature spell.
    GrizzlyBears,
    /// The other player's Think Twice.
    TheOpponents,
}

/// One permanent that watches for spells being cast, placed on one board
/// under P0 as `cast` is cast beside it: a cast its text names sets it
/// off, the trigger goes on the stack above the spell and resolves first
/// every way it can, and the spell after it (CR 601.2i, 603.3, 608.1),
/// with what either sets off on the board; a cast it does not name, and
/// the other player's, set off nothing, which the stack count sees.
/// `borrowed` makes the watcher the other player's card, and `which`
/// names the board in what is reported.
#[allow(clippy::too_many_arguments)]
fn check_cast_watcher_on(card: &Printed, spec: &Spec, (cast, borrowed): (CastBeside, bool), which: &str,
    (mut state, mut world): (GameState, World), registry: &CardRegistry, cache: &BTreeMap<String, Printed>, failures: &mut Vec<String>, casts: &mut usize) {
    let watch = spec.on_cast.as_deref().expect("a watcher of casts");
    let watcher = place_face(&mut state, &mut world, &registry, card, spec, P0);
    if borrowed {
        state.get_object_mut(watcher).expect("just placed").owner = P1;
        world.permanents.get_mut(&watcher).expect("just placed").owner = P1;
    }
    world.refresh();
    if world.permanents.get(&watcher).is_some_and(|m| m.is_creature() && world.pt_of(m).1.is_some_and(|t| t <= 0)) {
        return;
    }
    *casts += 1;
    let names = |spell: &Printed, from_graveyard: bool| {
        (watch.kinds.is_empty() || watch.kinds.iter().any(|k| spell.types().0.iter().any(|t| t.to_lowercase() == *k)))
            && (!watch.from_graveyard || from_graveyard)
    };
    let (twice, twice_spec) = (&cache["Think Twice"], read(&cache["Think Twice"]).expect("Think Twice reads"));
    let what = format!("{} as {cast:?} is cast{}{which}", card.name, if borrowed { ", the watcher the other player's card" } else { "" });
    // The trigger of a cast the text names, each way it resolves, on the
    // board with the spell on the stack.
    let triggered = |world: &World, named: bool| -> Vec<World> {
        let mut w = world.clone();
        w.source = Some(watcher);
        if named { trigger_outcomes(&watch.trigger, &w, P0) } else { vec![w] }
    };
    let (want, got, asked): (Vec<World>, Result<Vec<GameState>, String>, Vec<Question>) = match cast {
        CastBeside::ThinkTwice { flashback } => {
            let (spell, cost) = if flashback {
                let there = world.yard.iter().find(|(_, m)| m.owner == P0 && m.name.as_deref() == Some("Think Twice")).map(|(id, _)| *id);
                let spell = match there {
                    Some(id) => {
                        world.yard.remove(&id);
                        let at = world.graveyard[0].iter().position(|n| n == "Think Twice").expect("in the graveyard");
                        world.graveyard[0].remove(at);
                        id
                    }
                    None => card_in_graveyard(&mut state, &registry, "Think Twice", P0),
                };
                (spell, twice_spec.flashback.clone())
            } else {
                (spell_in_hand(&mut state, &registry, "Think Twice", P0), None)
            };
            fund(&mut state, P0, cost.as_ref().unwrap_or(&mana_cost(&twice.mana_cost).expect("a cost")), 0);
            // The watcher's trigger resolves above the spell, and what it
            // set off with it: a library a death it caused has shuffled (a
            // Bitterheart Witch dead of Burning Vengeance, her search
            // made) is in no order anyone knows as the spell draws from
            // it (CR 701.24a).
            let want: Vec<World> = triggered(&world, names(twice, flashback)).into_iter()
                .flat_map(|w| tops_of_shuffled_libraries(&twice_spec, w))
                .map(|w| {
                    let mut after = resolve(&twice_spec, &w, &[], P0, twice, spell);
                    if flashback {
                        let last = after.graveyard[0].pop().expect("the spell");
                        after.exile[0].push(last);
                    }
                    after
                })
                .flat_map(settle_triggers)
                .collect();
            let first = cast_for(spell, Vec::new(), cost.as_ref());
            let (got, asked) = questions_asked(|| if want.iter().any(|w| w.randomized) {
                over_seeds(&state, &registry, distinct(&want), |s| every_ending_casting(s, &registry, spell, &[], Some(first.clone())))
            } else {
                every_ending_casting(&state, &registry, spell, &[], Some(first.clone()))
            });
            (want, got, asked)
        }
        CastBeside::GrizzlyBears => {
            let (bears, bears_spec) = (&cache["Grizzly Bears"], read_creature(&cache["Grizzly Bears"]).expect("Grizzly Bears reads"));
            let held = state.objects.values().find(|o| o.zone == Zone::Hand && o.owner == P0 && o.name == "Grizzly Bears").map(|o| o.id);
            let spell = match held {
                Some(id) => {
                    let at = world.hand[0].iter().position(|n| n == "Grizzly Bears").expect("in the reference's hand");
                    world.hand[0].remove(at);
                    id
                }
                None => spell_in_hand(&mut state, &registry, "Grizzly Bears", P0),
            };
            fund(&mut state, P0, &mana_cost(&bears.mana_cost).expect("a cost"), 0);
            let want = triggered(&world, names(bears, false)).iter().flat_map(|w| creature_outcomes(&bears_spec, w, P0, bears, spell)).collect();
            let (got, asked) = questions_asked(|| every_ending(&state, &registry, Some(spell)));
            (want, got, asked)
        }
        CastBeside::TheOpponents => {
            let spell = spell_in_hand(&mut state, &registry, "Think Twice", P1);
            fund(&mut state, P1, &mana_cost(&twice.mana_cost).expect("a cost"), 0);
            state.priority_player = Some(P1);
            let want = settle_triggers(resolve(&twice_spec, &world, &[], P1, twice, spell));
            let got = every_ending_from(&state, &registry, None, Some(cast_action(spell, Vec::new())));
            (want, got, Vec::new())
        }
    };
    // The engine puts the spell on the stack as well.
    let mut from = state.clone();
    from.stack_puts += 1;
    if let Some(why) = disagreement(&want, &got, &registry).or_else(|| stack_disagreement(&want, &world, &from, &got))
        .or_else(|| wrong_chooser(&triggers_text(spec), &[], &world, P0, watcher, &asked))
    {
        failures.push(format!("{what}: {why}"));
    }
}

/// Every permanent the grammar reads that watches for spells being cast,
/// placed on every small board ([`on_every_small_board`]) under P0, as
/// its controller casts an instant from their hand and by flashback and a
/// creature, and as the other player casts an instant
/// ([`check_cast_watcher_on`]).
#[test]
fn every_cast_watcher_sees_what_its_text_says_on_every_small_board() {
    on_every_small_board("casts beside a cast watcher", &check_cast_watchers_on);
}

/// Every watcher of casts placed on the board `on`, as
/// [`every_cast_watcher_sees_what_its_text_says_on_every_small_board`]
/// plays each board.
fn check_cast_watchers_on(small: &Small, on: &[Piece], which: &str, failures: &mut Vec<String>, casts: &mut usize) {
    for (card, spec) in small.cards.iter().filter(|(_, s)| s.on_cast.is_some()) {
        let cases = [
            (CastBeside::ThinkTwice { flashback: false }, false), (CastBeside::ThinkTwice { flashback: true }, false),
            (CastBeside::ThinkTwice { flashback: false }, true), (CastBeside::ThinkTwice { flashback: true }, true),
            (CastBeside::GrizzlyBears, false), (CastBeside::TheOpponents, false),
        ];
        for case in cases {
            let Some(made) = small_board_for(spec, on, small.registry, small.cache, small.vocabulary, small.pool) else { continue };
            check_cast_watcher_on(card, spec, case, which, made, small.registry, small.cache, failures, casts);
        }
    }
}

/// A combat on one board in P0's turn, every way it can be declared: the
/// engine offers as attackers exactly P0's creatures that may attack and
/// requires exactly those that must (CR 508.1a, 508.1d); for each set of
/// attackers that meets the requirement it offers each of P1's creatures
/// exactly the attackers it may block alone (509.1a-b); and for each way
/// of blocking, each blocker one attacker or none and an attacker with
/// menace two blockers or none (702.111b), the combat ends every way the
/// reference allows and no other ([`combat_of`]). `which` names the board
/// in what is reported.
fn check_combat_on(which: &str, (state, world): (GameState, World), registry: &CardRegistry, failures: &mut Vec<String>, combats: &mut usize) {
    let named = |id: &ObjectId| world.permanents[id].name.clone().or_else(|| world.permanents[id].token_name.clone()).unwrap_or_default();
    let may_attack = |m: &Model| m.is_creature() && !m.tapped && (!m.sick || has(m, Keyword::Haste))
        && !has(m, Keyword::Defender) && !restricted(m, Restriction::CantAttack);
    let eligible: Vec<ObjectId> = world.permanents.iter().filter(|(_, m)| m.controller == P0 && may_attack(m)).map(|(id, _)| *id).collect();
    let must: Vec<ObjectId> = eligible.iter().copied().filter(|id| restricted(&world.permanents[id], Restriction::AttacksEachCombat)).collect();
    let asked = combat_questions_of(&state, registry, &[]);
    let (mut offered, mut required) = (asked.eligible.clone(), asked.must_attack.clone());
    offered.sort();
    required.sort();
    if offered != eligible {
        failures.push(format!("a combat{which}: offered as attackers {:?}, and the text says {:?}",
            offered.iter().map(named).collect::<Vec<_>>(), eligible.iter().map(named).collect::<Vec<_>>()));
        return;
    }
    if required != must {
        failures.push(format!("a combat{which}: required to attack {:?}, and the text says {:?}",
            required.iter().map(named).collect::<Vec<_>>(), must.iter().map(named).collect::<Vec<_>>()));
        return;
    }
    let theirs: Vec<ObjectId> = world.permanents.iter().filter(|(_, m)| m.controller == P1 && m.is_creature() && !m.tapped).map(|(id, _)| *id).collect();
    for set in 1..(1u32 << eligible.len()) {
        let attackers: Vec<ObjectId> = eligible.iter().enumerate().filter(|(i, _)| set >> i & 1 == 1).map(|(_, id)| *id).collect();
        if !must.iter().all(|m| attackers.contains(m)) {
            continue;
        }
        // The reference resolves one targeted attack trigger a combat.
        if attackers.iter().filter(|a| world.permanents[a].combat.on_attack.is_some()).count() > 1 {
            continue;
        }
        let about = format!("{:?} attacking{which}", attackers.iter().map(named).collect::<Vec<_>>());
        // What each of the other player's creatures may block, as the
        // attackers stand once declared: tapped unless vigilant, and what
        // attacking gives them given.
        let mut declared = world.clone();
        for a in &attackers {
            let m = declared.permanents.get_mut(a).expect("an attacker");
            m.attacking = true;
            if !has(m, Keyword::Vigilance) {
                m.tapped = true;
            }
        }
        declared.refresh();
        let may: BTreeMap<ObjectId, Vec<ObjectId>> = theirs.iter()
            .map(|b| (*b, attackers.iter().copied().filter(|a| evasion_allows(&declared.permanents[a], &declared.permanents[b])).collect::<Vec<_>>()))
            .filter(|(_, a)| !a.is_empty())
            .collect();
        // A targeted attack trigger may change who blocks what before the
        // blocks are asked for: what is offered then is the reference's
        // combat's to say, each way it resolves.
        let plain = attackers.iter().all(|a| world.permanents[a].combat.on_attack.is_none() && world.permanents[a].combat.on_attack_tokens.is_none());
        if plain {
            let offered: BTreeMap<ObjectId, Vec<ObjectId>> = combat_questions_of(&state, registry, &attackers).blocks
                .map(|(legal, _)| legal.into_iter().map(|(b, mut a)| { a.sort(); (b, a) }).filter(|(_, a)| !a.is_empty()).collect())
                .unwrap_or_default();
            if offered != may {
                failures.push(format!("{about}: offered the blocks {offered:?}, and the text allows {may:?}"));
                continue;
            }
        }
        // Each way of blocking: each blocker one of the attackers it may
        // block, or none.
        let mut ways: Vec<Vec<(ObjectId, ObjectId)>> = vec![Vec::new()];
        for (b, options) in &may {
            ways = ways.into_iter()
                .flat_map(|way| std::iter::once(way.clone()).chain(options.iter().map(move |a| [way.clone(), vec![(*b, *a)]].concat())))
                .collect();
        }
        for blocks in ways {
            let blockers_of = |a: &ObjectId| -> Vec<ObjectId> { blocks.iter().filter(|(_, x)| x == a).map(|(b, _)| *b).collect() };
            if attackers.iter().any(|a| has(&declared.permanents[a], Keyword::Menace) && blockers_of(a).len() == 1) {
                continue;
            }
            *combats += 1;
            let attacks: Vec<Attack> = attackers.iter().map(|a| Attack { attacker: *a, blockers: blockers_of(a), defender: Target::Player(P1) }).collect();
            let want = combat_of(&world, &attacks);
            let declared = (attackers.iter().map(|a| (*a, Target::Player(P1))).collect(), blocks.clone());
            // From 32 seeds where a trigger of the combat takes from a
            // library another has shuffled.
            // (A combat with a coin to flip is played from seeds already.)
            let flips = attackers.iter().chain(blocks.iter().map(|(b, _)| b))
                .any(|id| world.permanents.get(id).is_some_and(|m| m.combat.flips_to_destroy_what_it_damages));
            let endings = if want.iter().any(|w| w.randomized) && !flips {
                over_seeds(&state, registry, distinct(&want), |s| combat_endings(s, registry, &world, &declared))
            } else {
                combat_endings(&state, registry, &world, &declared)
            };
            if let Some(why) = disagreement(&want, &endings, registry) {
                failures.push(format!("{about}, blocked {:?}: {why}", blocks.iter().map(|(b, a)| (named(b), named(a))).collect::<Vec<_>>()));
            }
        }
    }
}

/// A combat on every small board ([`on_every_small_board`]), every way it
/// can be declared ([`check_combat_on`]).
#[test]
fn every_combat_ends_as_the_rules_say_on_every_small_board() {
    on_every_small_board("combats", &|small, on, which, failures, combats| {
        let Some(made) = small_board(on, small.registry, small.cache, small.vocabulary, small.pool, false) else { return };
        check_combat_on(which, made, small.registry, failures, combats);
    });
}

/// The boards of three pieces on which the reference once disagreed with
/// the engine about a combat, each built by name and fought every way
/// ([`check_combat_on`]). What a damage step sets off goes on the stack
/// together, the active player's first and each player's as they order
/// them (CR 603.3b, 101.4); a trigger whose every target is gone by then
/// does nothing (608.2b); and a token one trigger made is there for the
/// next (`docs/plans/cards-in-the-loop.md`, the gaps found by combat on
/// three pieces). The last board but one is the one the engine had wrong too:
/// the two triggers of an Ashmouth Hound that two creatures block are
/// its controller's to order (defect 48); and the one after it is where
/// a library is shuffled under a draw: a Bitterheart Witch dies blocked
/// as a Sturmgeist beside her deals its damage, and with her search
/// resolved first the card the Sturmgeist's trigger draws is any of the
/// library (CR 701.24a). The next is an attacker gone before blockers are
/// declared: Grimgrin's trigger destroys a Pitchburn Devils, whose 3
/// damage kills the Elder of Laurels attacking beside him, and the Elder
/// is out of the combat (506.4), which the reference gave up on; and
/// after it, two attack triggers of one player in either order (603.3b):
/// Geist of Saint Traft's Angel made before Grimgrin's trigger destroys
/// the Devils, whose 3 damage may then be dealt to the Angel. Three
/// creatures is the least
/// board that shows any of it, and those are otherwise reached only with
/// `CARD_SEMANTICS_SMALL=3`.
#[test]
fn combat_agrees_on_the_three_piece_boards_that_once_did_not() {
    let boards: [[(&str, PlayerId); 3]; 18] = [
        [("Stromkirk Patrol", P0), ("Typhoid Rats", P0), ("Pitchburn Devils", P1)],
        [("Falkenrath Marauders", P0), ("Pitchburn Devils", P0), ("Gallows Warden", P1)],
        [("Falkenrath Marauders", P0), ("Pitchburn Devils", P0), ("Skaab Goliath", P1)],
        [("Falkenrath Marauders", P0), ("Pitchburn Devils", P0), ("Skaab Ruinator", P1)],
        [("Falkenrath Marauders", P0), ("Scourge of Geier Reach", P0), ("Pitchburn Devils", P1)],
        [("Goblin Piker", P0), ("Sturmgeist", P0), ("Selhoff Occultist", P1)],
        [("Hollowhenge Scavenger", P0), ("Sturmgeist", P0), ("Selhoff Occultist", P1)],
        [("Pitchburn Devils", P0), ("Stromkirk Patrol", P0), ("Morkrut Banshee", P1)],
        [("Balefire Dragon", P0), ("Stitcher's Apprentice", P0), ("Doomed Traveler", P1)],
        [("Balefire Dragon", P0), ("Feral Ridgewolf", P0), ("Doomed Traveler", P1)],
        [("Balefire Dragon", P0), ("Morkrut Banshee", P0), ("Mausoleum Guard", P1)],
        [("Balefire Dragon", P0), ("Pitchburn Devils", P0), ("Makeshift Mauler", P1)],
        [("Selhoff Occultist", P0), ("Sturmgeist", P0), ("Kalonian Tusker", P1)],
        [("Skaab Goliath", P0), ("Creepy Doll", P1), ("Selhoff Occultist", P1)],
        [("Ashmouth Hound", P0), ("Unruly Mob", P1), ("Voiceless Spirit", P1)],
        [("Bitterheart Witch", P0), ("Sturmgeist", P0), ("Kessig Cagebreakers", P1)],
        [("Elder of Laurels", P0), ("Grimgrin, Corpse-Born", P0), ("Pitchburn Devils", P1)],
        [("Geist of Saint Traft", P0), ("Grimgrin, Corpse-Born", P0), ("Pitchburn Devils", P1)],
    ];
    let (failures, combats) = on_named_small_boards(&boards, &|small, on, which, failures, combats| {
        let made = small_board(on, small.registry, small.cache, small.vocabulary, small.pool, false).expect("a board of the family");
        check_combat_on(which, made, small.registry, failures, combats);
    });
    assert!(combats > 0);
    assert!(failures.is_empty(), "{} of {combats} combats on the boards that once disagreed do again:\n  {}", failures.len(), failures.join("\n  "));
}

/// One activated ability of `card`, placed on one board under P0: the
/// engine offers it at exactly the targets and sacrifices its text allows
/// there, and activated at each (its costs paid, CR 602.2) and resolved it
/// does what its text says, every way its questions can be answered; then
/// what [`every_readable_activated_ability_does_what_its_text_says`] says
/// of it besides. `count` is how many of the subtype it asks its controller
/// to control are to be there, `already` the counters of a kind on it, and
/// `borrowed` makes it the other player's card. Disagreements are pushed
/// onto `failures`, each named by `name`.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn check_activated_on(card: &Printed, spec: &Spec, ability: &Activated, count: Option<usize>, already: Option<&(String, u32)>, borrowed: bool, name: &str,
    (mut state, mut world): (GameState, World), cards: &[(Printed, Spec)], registry: &CardRegistry, cache: &BTreeMap<String, Printed>, failures: &mut Vec<String>) {
    let id = place_face(&mut state, &mut world, &registry, card, spec, P0);
    if borrowed {
        state.get_object_mut(id).expect("just placed").owner = P1;
        world.permanents.get_mut(&id).expect("just placed").owner = P1;
    }
    // A 0/0 but for the counters it enters with (Mikaeus) is
    // placed with two, as placing it gives it none.
    if spec.enters_with_x_counters {
        state.get_object_mut(id).expect("just placed").counters.insert(CounterType::PlusOnePlusOne, 2);
        let m = world.permanents.get_mut(&id).expect("just placed");
        change(m, 2, 2);
        m.counters.0 = 2;
    }
    if let Some((kind, n)) = &already {
        state.get_object_mut(id).expect("just placed").counters.insert(counter_named(kind), *n);
        world.permanents.get_mut(&id).expect("just placed").named_counters.insert(kind.clone(), *n);
    }
    let of = |world: &World, subtype: &str| world.permanents.values().filter(|m| m.controller == P0 && m.subtypes.iter().any(|t| t == subtype)).count();
    if let (Some(c), Some((_, subtype))) = (count, &ability.if_you_control) {
        let more = c.saturating_sub(of(&world, subtype));
        add_creatures_of(&mut state, &mut world, &registry, &cards, subtype, more, P0);
        assert_eq!(of(&world, subtype), c, "{name}: the board had more than that already");
    }
    // The creatures a "tap N untapped creatures" cost chooses among.
    let others: Vec<Target> = world.permanents.iter()
        .filter(|(c, m)| m.controller == P0 && m.is_creature() && !m.tapped && **c != id)
        .map(|(c, _)| Target::Object(*c))
        .collect();
    let allowed = ability.if_you_control.as_ref().is_none_or(|(n, subtype)| of(&world, subtype) >= *n)
        && (!ability.morbid || world.a_creature_died)
        && (!ability.remove_counter || world.permanents[&id].counters.0 > 0)
        && ability.remove_named.as_ref().is_none_or(|(k, n)| world.permanents[&id].named_counters.get(k).copied().unwrap_or(0) >= *n)
        && (!ability.discard || !world.hand[0].is_empty())
        && world.library[0].len() >= ability.mill
        && others.len() >= ability.tap_others;
    world.refresh();
    world.source = Some(id);
    fund(&mut state, P0, &ability.mana, 0);

    // The source is not a target: the engine's list leaves it out.
    let chosen = |set: &[Target]| -> Vec<Target> {
        set.iter().zip(&ability.spec.slots)
            .filter(|(_, s)| !matches!(s, Slot::This))
            .map(|(t, _)| t.clone())
            .collect()
    };
    let expected = target_sets(&ability.spec, &world, P0);
    // What the cost may sacrifice: any creature its controller
    // controls, or any but the source (CR 602.2b, 601.2h); one
    // action is offered for each target and sacrifice.
    let sacrifices: Vec<Option<ObjectId>> = match ability.sacrifice {
        None => vec![None],
        Some(which) => world.permanents.iter()
            .filter(|(c, m)| m.controller == P0 && m.is_creature() && !(which == Sacrifice::AnotherCreature && **c == id))
            .map(|(c, _)| Some(*c))
            .collect(),
    };
    let exilable = world.yard.values().any(|m| m.owner == P0 && m.is_creature());
    let key = |(t, s): &(Vec<Target>, Option<ObjectId>)| (t.iter().map(target_key).collect::<Vec<_>>(), s.map(|i| i.0));
    let mut expected_chosen: Vec<(Vec<Target>, Option<ObjectId>)> = expected.iter()
        .filter(|_| (!ability.exile_creature_card || exilable) && allowed)
        .flat_map(|set| sacrifices.iter().map(|sac| (chosen(set), *sac)))
        .collect();
    expected_chosen.sort_by_key(key);
    let offers: Vec<Action> = engine::legal_actions(&state, &registry).actions.into_iter()
        .filter(|a| matches!(a, Action::ActivateAbility { object_id, ability_index, .. }
            if *object_id == id && *ability_index == ability.index))
        .collect();
    let mut offered: Vec<(Vec<Target>, Option<ObjectId>)> = offers.iter()
        .map(|a| match a { Action::ActivateAbility { targets, sacrifice, .. } => (targets.clone(), *sacrifice), _ => unreachable!() })
        .collect();
    offered.sort_by_key(key);
    if offered != expected_chosen {
        failures.push(format!("{name}: offered at {offered:?}, the text allows {expected_chosen:?}"));
        return;
    }
    // With the opponent's spell on the stack, an ability activated
    // only as a sorcery is not offered, and any other still is
    // (CR 602.5d, 702.6a, 117.1b).
    let (mut busy, mut busy_world) = (state.clone(), world.clone());
    if the_opponent_holds_a_spell_if_they_can(&mut busy, &mut busy_world, &registry, &cache) {
        let offered_busy = engine::legal_actions(&busy, &registry).actions.iter()
            .any(|a| matches!(a, Action::ActivateAbility { object_id, ability_index, .. } if *object_id == id && *ability_index == ability.index));
        if offered_busy != (!ability.sorcery && !offers.is_empty()) {
            failures.push(format!("{name}: offered with a spell on the stack {offered_busy}, and it is {}activated only as a sorcery",
                if ability.sorcery { "" } else { "not " }));
        }
    }
    for (targets, sac) in &expected_chosen {
        let full = expected.iter().find(|set| chosen(set) == *targets).expect("a set it was chosen from");
        let act = offers.iter()
            .find(|a| matches!(a, Action::ActivateAbility { targets: t, sacrifice: s, .. } if t == targets && s == sac))
            .expect("offered, as just compared")
            .clone();
        // The costs, paid as it is activated (CR 602.2b): the tap,
        // the sacrifice, which is a death (700.4), the card exiled,
        // whichever its controller chooses, and X.
        let mut paid = world.clone();
        if ability.tap {
            paid.permanents.get_mut(&id).expect("the source").tapped = true;
        }
        if ability.remove_counter {
            let m = paid.permanents.get_mut(&id).expect("the source");
            m.counters.0 -= 1;
            change(m, -1, -1);
        }
        if let Some((kind, n)) = &ability.remove_named {
            let m = paid.permanents.get_mut(&id).expect("the source");
            *m.named_counters.get_mut(kind).expect("enough, as allowed") -= n;
        }
        if ability.sacrifice_self {
            paid.leave(id, Dest::Graveyard);
        }
        if let Some(victim) = sac {
            paid.refresh();
            paid.cost_sacrificed = paid.as_it_last_was(*victim);
            paid.leave(*victim, Dest::Graveyard);
            paid.a_creature_died = true;
        }
        let mut ways = vec![paid];
        if ability.tap_others > 0 {
            ways = ways.iter()
                .flat_map(|w| subsets(&others, ability.tap_others).into_iter().filter(|set| set.len() == ability.tap_others).map(|set| {
                    let mut w = w.clone();
                    for t in set {
                        let Target::Object(c) = t else { unreachable!() };
                        w.permanents.get_mut(&c).expect("on the battlefield").tapped = true;
                    }
                    w
                }).collect::<Vec<_>>())
                .collect();
        }
        if ability.exile_creature_card {
            ways = ways.iter()
                .flat_map(|w| w.yard.iter().filter(|(_, m)| m.owner == P0 && m.is_creature()).map(|(c, _)| {
                    let mut w = w.clone();
                    let card = w.leave_yard(*c).expect("in the graveyard");
                    w.exile[0].push(card.name.expect("a card"));
                    w
                }).collect::<Vec<_>>())
                .collect();
        }
        for w in &mut ways {
            w.mill(0, ability.mill);
        }
        // A discard of any card in hand, by name (CR 701.9a).
        if ability.discard {
            ways = ways.iter()
                .flat_map(|w| {
                    let mut names = w.hand[0].clone();
                    names.sort();
                    names.dedup();
                    names.into_iter().map(|n| {
                        let mut w = w.clone();
                        let at = w.hand[0].iter().position(|h| *h == n).expect("in hand");
                        w.hand[0].remove(at);
                        w.graveyard[0].push(n);
                        w
                    }).collect::<Vec<_>>()
                })
                .collect();
        }
        if ability.mana.symbols.contains(&ManaSymbol::X) {
            ways = ways.iter().flat_map(|w| (0..=X_FLOAT).map(|x| World { x, pool: x_left(w, x), ..w.clone() })).collect();
        }
        // What paying the costs set off (a sacrifice's death, seen by
        // what watches deaths) goes on the stack above the ability and
        // resolves first (CR 602.2b, 601.2i, 603.3), after the
        // state-based actions the activation is followed by (704.3).
        let mut cost_set_off_a_trigger = false;
        ways = ways.into_iter()
            .flat_map(|mut w| {
                w.state_based_actions();
                let quiet = World { died: Vec::new(), entered: Vec::new(), left: Vec::new(), ..w.clone() }.observed();
                let settled = settle_triggers(w);
                cost_set_off_a_trigger |= settled.len() != 1 || settled[0].observed() != quiet;
                settled
            })
            .collect();
        // The board with its costs paid, before any answer of the
        // resolution is chosen.
        let paid_ways = ways.clone();
        ways = ways.iter().flat_map(|w| resolution_ways(&ability.spec, w, full, P0)).collect();
        let resolve = |w: World| {
            // A target gone by the time it resolves: it does
            // nothing (CR 608.2b).
            let gone = !targets.is_empty() && full.iter().zip(&ability.spec.slots)
                .filter(|(_, slot)| !matches!(slot, Slot::This))
                .all(|(t, slot)| match (t, slot) {
                    (Target::Object(o), Slot::GraveyardCard { .. }) => !w.yard.contains_key(o),
                    (Target::Object(o), _) => !w.permanents.contains_key(o),
                    _ => false,
                });
            let mut after = if gone { w } else { apply(&ability.spec, &w, full, P0) };
            after.state_based_actions();
            after
        };
        // And then what its resolution set off, every way that can go.
        let settled = |w: World| settle_triggers(resolve(w));
        let want: Vec<World> = ways.iter().cloned().flat_map(settled).collect();
        let at = format!("{name} at {targets:?}{}", sac.map_or(String::new(), |v| format!(", sacrificing {v:?}")));
        let (endings, asked) = questions_asked(|| every_ending_from(&state, &registry, None, Some(act.clone())));
        if let Some(why) = disagreement(&want, &endings, &registry) {
            failures.push(format!("{at}: {why}"));
            continue;
        }
        if let Some(why) = wrong_chooser(&ability.spec, full, &world, P0, id, &asked) {
            failures.push(format!("{at}: {why}"));
        }
        // A double-faced source transformed in response, as by
        // Moonmist: the ability on the stack is the face's it was
        // activated from, and resolves as that face's text says on
        // the permanent as it now is (CR 113.7a); a
        // transform of its own does nothing (701.27g).
        if world.permanents[&id].other_face.is_some() && !ability.sacrifice_self {
            let answered: Vec<World> = ways.iter().cloned()
                .flat_map(|mut w| {
                    let m = w.permanents.get_mut(&id).expect("the source, still there");
                    w.faces_put = BTreeMap::from([(id, m.transformed)]);
                    m.transform();
                    w.refresh();
                    settled(w).into_iter().map(|mut after| {
                        after.faces_put.clear();
                        after
                    }).collect::<Vec<_>>()
                })
                .collect();
            // Where the ability is alone on the stack with its controller
            // to act: not where paying for it set off a trigger, which is
            // above it or waiting on its target, and resolves first.
            let mut held = engine::submit_action(&state, &act, &registry);
            if held.stack.len() == 1 && held.priority_player == Some(P0) && !cost_set_off_a_trigger {
                mtg_engine::cards::helpers::apply_transform(&mut held, id, &registry);
                if let Some(why) = disagreement(&answered, &every_ending(&held, &registry, None), &registry) {
                    failures.push(format!("{at}, its source transformed in response: {why}"));
                }
            }
        }
        // Its source exiled in response: the ability resolves all
        // the same (CR 113.7a), reading the source as it last
        // existed (608.2h), and what it does to the source itself
        // does nothing. Not when the source paid for it by leaving.
        if !ability.sacrifice_self && *sac != Some(id) {
            // Gone before the resolution's own answers are chosen
            // among what is left.
            let answered: Vec<World> = paid_ways.iter().cloned()
                .flat_map(|mut w| {
                    w.leave(id, Dest::Exile);
                    w.refresh();
                    resolution_ways(&ability.spec, &w, full, P0)
                })
                .flat_map(settled)
                .collect();
            // One that asks its X first is on the stack only once
            // it is answered, and is left out; so is one whose payment set
            // off a trigger, above it or waiting on its target.
            let mut held = engine::submit_action(&state, &act, &registry);
            if held.stack.len() == 1 && held.priority_player == Some(P0) && !cost_set_off_a_trigger {
                held.move_object(id, Zone::Exile, &registry);
                let (endings, asked) = questions_asked(|| every_ending(&held, &registry, None));
                if let Some(why) = disagreement(&answered, &endings, &registry)
                    .or_else(|| wrong_chooser(&ability.spec, full, &world, P0, id, &asked))
                {
                    failures.push(format!("{at}, its source exiled in response: {why}"));
                }
            }
        }
        // Played on into the opponent's turn, where what lasted
        // this one is gone. Where neither its cost nor its resolution
        // set off a trigger of the board's, as the cast check has it:
        // what a trigger brings may have text of its own for the turn's
        // end (a Reaper from the Abyss returned by a Moldgraf
        // Monstrosity sacrificed), which this does not play.
        let quiet = !cost_set_off_a_trigger && ways.iter().cloned().all(|w| {
            let resolved = resolve(w);
            // A legend-rule choice left to make is not a quiet resolution
            // (Olivia Voldaren taking the other player's Olivia).
            if !resolved.legend_choices.is_empty() {
                return false;
            }
            let seen = World { died: Vec::new(), entered: Vec::new(), left: Vec::new(), ..resolved.clone() }.observed();
            let settled = settle_triggers(resolved);
            settled.len() == 1 && settled[0].observed() == seen
        });
        if lasts_the_turn(&ability.spec) && quiet {
            if let (Ok([after]), [w]) = (endings.as_deref(), &want[..]) {
                // With one spell cast this turn, so that neither face
                // of a werewolf on the board transforms.
                let mut after = after.clone();
                after.num_spells_cast_this_turn = BTreeMap::from([(P0, 1)]);
                let next = next_turn_outcomes(&Spec::default(), w, id, P1);
                if let Some(why) = disagreement(&next, &every_scene_ending(&after, &registry, Scene::NextTurn(Step::PrecombatMain)), &registry) {
                    failures.push(format!("{at}, in the next turn: {why}"));
                }
            }
        }
        // A shield is for the next destruction this turn: each
        // creature with one is dealt lethal damage, and must
        // regenerate (CR 701.19a, 704.5g).
        // Where the ability went one way (what watches a death on the
        // board may make it several).
        if let (true, Ok([after]), [w]) = (ability.spec.effects.iter().any(|e| matches!(e, Effect::Regenerate { .. } | Effect::RegenerateAll { .. })), endings.as_deref(), &want[..]) {
            let (mut engine_side, mut text) = (after.clone(), w.clone());
            for (shielded, m) in w.permanents.iter().filter(|(_, m)| m.shields > 0) {
                let lethal = u32::try_from(w.pt_of(m).1.unwrap_or(1).max(1)).expect("positive");
                engine_side.get_object_mut(*shielded).expect("on the battlefield").damage_marked = lethal;
                text.permanents.get_mut(shielded).expect("on the battlefield").damage = lethal;
            }
            text.state_based_actions();
            if let Some(why) = disagreement(&[text], &every_ending(&engine_side, &registry, None), &registry) {
                failures.push(format!("{at}, then dealt lethal damage: {why}"));
            }
            // And by an effect that destroys it (CR 701.8a), through
            // the engine's destruction.
            let (mut engine_side, mut text) = (after.clone(), w.clone());
            for shielded in w.permanents.iter().filter(|(_, m)| m.shields > 0).map(|(i, _)| *i) {
                mtg_engine::destruction::try_destroy(&mut engine_side, shielded, &registry);
                text.destroy(shielded);
            }
            text.state_based_actions();
            if let Some(why) = disagreement(&[text], &every_ending(&engine_side, &registry, None), &registry) {
                failures.push(format!("{at}, then destroyed: {why}"));
            }
        }
        if ability.once_each_turn {
            for after in endings.as_deref().unwrap_or_default() {
                let mut again = after.clone();
                fund(&mut again, P0, &ability.mana, 0);
                let offered_again = engine::legal_actions(&again, &registry).actions.iter()
                    .any(|a| matches!(a, Action::ActivateAbility { object_id, ability_index, .. }
                        if *object_id == id && *ability_index == ability.index));
                if offered_again {
                    failures.push(format!("{name}: offered a second time in the turn"));
                }
            }
        }
    }
}

/// Every activated ability the grammar reads, of a permanent its controller
/// has had since the turn began: the engine offers it at exactly the
/// targets its text allows, and activated at each of them (its costs paid,
/// CR 602.2) and resolved it does what its text says. One that may be
/// activated only once each turn is not offered a second time (602.5b).
#[test]
fn every_readable_activated_ability_does_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut checked = 0;
    let backs = back_faces(&cards);
    // Each permanent the grammar reads, either face up, with mana for
    // anything and enough of what either face's abilities ask its
    // controller to control: it offers no activated ability its text does
    // not print (CR 602.1, 712.6c-d). One that is an ability for each
    // card it may exile, numbered by that card (Back from the Brink), is
    // `every_copy_of_an_exiled_card_is_what_its_text_says`'s.
    let numbered_by_card = |s: &Spec| s.activated.iter().any(|a| a.pays_the_exiled_cards_cost);
    for (card, spec) in cards.iter().chain(&backs).filter(|(c, s)| !c.has_type("Instant") && !c.has_type("Sorcery") && !numbered_by_card(s)) {
        let (mut state, mut world) = board(&registry, &cache);
        let id = place_face(&mut state, &mut world, &registry, card, spec, P0);
        if spec.enters_with_x_counters {
            state.get_object_mut(id).expect("just placed").counters.insert(CounterType::PlusOnePlusOne, 2);
        }
        let front = cached_oracle().values().find(|f| f.back.as_ref().is_some_and(|b| b.name == card.name));
        let other = front.and_then(|f| read_creature(f).ok()).or_else(|| card.back.as_deref().and_then(back_face_reads));
        for (n, subtype) in spec.activated.iter().chain(other.iter().flat_map(|o| &o.activated)).filter_map(|a| a.if_you_control.as_ref()) {
            let have = world.permanents.values().filter(|m| m.controller == P0 && m.subtypes.iter().any(|t| t == subtype)).count();
            add_creatures_of(&mut state, &mut world, &registry, &cards, subtype, n.saturating_sub(have), P0);
        }
        fund(&mut state, P0, &mana_cost("{3}{W}{W}{W}{U}{U}{U}{B}{B}{B}{R}{R}{R}{G}{G}{G}").expect("a cost"), 0);
        let printed: Vec<usize> = spec.activated.iter().map(|a| a.index).collect();
        let mut extra: Vec<usize> = engine::legal_actions(&state, &registry).actions.iter()
            .filter_map(|a| match a {
                Action::ActivateAbility { object_id, ability_index, .. } if *object_id == id && !printed.contains(ability_index) => Some(*ability_index),
                _ => None,
            })
            .collect();
        extra.dedup();
        if !extra.is_empty() {
            failures.push(format!("{}: offers abilities {extra:?}, and its text prints only {printed:?}", card.name));
        }
    }
    for (card, spec) in cards.iter().chain(&backs) {
        // An ability activated only if its controller controls enough of a
        // subtype is tried on the board, with one too few, and with enough;
        // one that counts the counters it puts on its source, with none
        // there, with two too few and with one too few.
        let short = |a: &Activated| a.if_you_control.iter().flat_map(move |(n, _)| [n - 1, *n].map(Some)).collect::<Vec<_>>();
        // One that removes counters of a kind as its cost, with one too
        // few and with enough.
        let counted = |a: &Activated| a.spec.effects.iter().find_map(|e| match e {
            Effect::AtCountersRemoveAllAndTransform { kind, n, .. } => Some([n - 2, n - 1].map(|k| (kind.clone(), k))),
            _ => None,
        }).or_else(|| a.remove_named.as_ref().map(|(kind, n)| [n - 1, *n].map(|k| (kind.clone(), k))));
        // A morbid ability, on the board and after a death (CR 602.5b).
        // One whose result is a shuffle's order is
        // `every_shuffle_and_reveal_is_what_its_text_says`'s.
        let variants = spec.activated.iter()
            .filter(|a| !a.pays_the_exiled_cards_cost && !a.spec.effects.contains(&Effect::ShuffleIntoLibraryRevealUntilNamed))
            .flat_map(|a| std::iter::once((a, None)).chain(short(a).into_iter().map(move |c| (a, c))))
            .flat_map(|(a, c)| std::iter::once((a, c, None)).chain(counted(a).into_iter().flatten().map(move |k| (a, c, Some(k)))))
            // And beside planeswalkers, for one that may target one (CR 115.4).
            .flat_map(|(a, c, k)| [Some(false), Some(true), None].into_iter()
                .filter(move |b| match b {
                    Some(died) => !died || a.morbid,
                    None => a.spec.slots.iter().any(|s| matches!(s, Slot::Any | Slot::PlayerOrPlaneswalker)),
                })
                .map(move |b| (a, c, k.clone(), b)))
            // And with its source its controller's but the other player's
            // card, as after Traitorous Blood: its "you" is the player who
            // activated it (CR 602.2a), and what leaves goes to its owner's
            // graveyard or hand (108.3, 404.2).
            .flat_map(|(a, c, k, b)| [false, true].map(move |borrowed| (a, c, k.clone(), b, borrowed)));
        for (ability, count, already, board_of, borrowed) in variants {
            checked += 1;
            let name = format!("{}'s ability {}{}{}{}{}", card.name, ability.index,
                count.map_or(String::new(), |c| format!(" with {c} of its controller's")),
                already.as_ref().map_or(String::new(), |(kind, n)| format!(" with {n} {kind} counters on it")),
                match board_of { Some(true) => " after a death", None => " beside planeswalkers", Some(false) => "" },
                if borrowed { ", its owner the other player" } else { "" });
            let made = match board_of {
                Some(true) => board_after_a_death(&registry, &cache),
                None => board_with_planeswalkers(&registry, &cache),
                Some(false) => board(&registry, &cache),
            };
            check_activated_on(card, spec, ability, count, already.as_ref(), borrowed, &name, made, &cards, &registry, &cache, &mut failures);
        }
    }
    assert!(checked > 0);
    assert!(failures.is_empty(), "{} of the {checked} abilities read disagree with their text:\n  {}",
        failures.len(), failures.join("\n  "));
}

/// The engine's counter of the kind a card's text names.
fn counter_named(kind: &str) -> CounterType {
    [CounterType::Slime, CounterType::Study, CounterType::Hatchling, CounterType::Loyalty].into_iter()
        .find(|t| t.label() == kind)
        .unwrap_or_else(|| panic!("no {kind} counter in the engine"))
}

/// A planeswalker of `card`'s on the battlefield for `owner`, its back face
/// up if `back`, with `loyalty` loyalty counters (CR 306.5b, 122.1):
/// placed in the engine and in the reference alike.
fn place_walker(state: &mut GameState, world: &mut World, registry: &CardRegistry, card: &Printed, back: bool, loyalty: u32, owner: PlayerId) -> ObjectId {
    let id = named_permanent(state, registry, &card.name, owner);
    let obj = state.get_object_mut(id).expect("just placed");
    obj.counters.insert(CounterType::Loyalty, loyalty);
    obj.is_transformed = back;
    let mut m = Model {
        other_face: card.back.as_deref().map(|b| Box::new(Model::printed(b, owner))),
        ..Model::printed(card, owner)
    };
    m.named_counters.insert("loyalty".to_string(), loyalty);
    if back {
        m.transform();
    }
    world.permanents.insert(id, m);
    id
}

/// Every planeswalker face in the pool is read, each of its loyalty
/// abilities and its transform; nothing on one is left unread.
#[test]
fn every_planeswalker_is_read() {
    let faces = planeswalker_faces();
    assert!(faces.len() >= 3, "only {} planeswalker faces", faces.len());
    let unread: Vec<String> = faces.iter()
        .filter_map(|(face, _, walker)| walker.as_ref().err().map(|why| format!("{}: {why}", face.name)))
        .collect();
    assert!(unread.is_empty(), "planeswalker faces the grammar cannot read:\n  {}", unread.join("\n  "));
}

/// Every loyalty ability of every planeswalker face in the pool, on the
/// board, with the planeswalker's printed loyalty and one more, one counter
/// short of a cost and exactly enough. The engine must:
///
/// - give each face its abilities in the order printed, each costing the
///   loyalty its text prints (CR 606.4);
/// - offer each at exactly the targets its text allows when its cost can
///   be paid, and not when it would remove more counters than there are
///   (606.6), nor with a spell on the stack (606.3);
/// - resolve it every way the text allows and no other: its cost paid as
///   it is activated, a planeswalker with no loyalty left going to its
///   owner's graveyard before the ability resolves (704.5i), damage dealt
///   to it removing loyalty (120.3c), and "When ~ has two or fewer
///   loyalty counters on him, transform him" turning it over once it does
///   (603.8);
/// - offer no loyalty ability of it again that turn (606.3).
#[test]
fn every_loyalty_ability_does_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let mut failures = Vec::new();
    let mut checked = 0;
    for (face, front, walker) in planeswalker_faces() {
        let Ok(walker) = walker else { continue };
        let card = front.as_ref().unwrap_or(&face);
        let card_id = registry.get_id_by_name(&card.name).expect("a card in the pool");
        let behavior = registry.get(card_id).expect("a card in the pool");
        let printed = behavior.starting_loyalty().expect("a planeswalker's printed loyalty");
        for (k, ability) in walker.abilities.iter().enumerate() {
            let need = u32::try_from(-ability.change).unwrap_or(0);
            // One more than printed, too, so that the damage a creature of
            // power 2 deals back leaves exactly two (Garruk's transform).
            let mut loyalties = vec![printed, printed + 1, need.saturating_sub(1), need];
            loyalties.retain(|l| *l > 0);
            loyalties.sort_unstable();
            loyalties.dedup();
            // Each loyalty with the planeswalker its controller's own card,
            // and with it the other player's: what its "you" does is its
            // controller's (CR 606.3, 602.2a), and where it goes when it
            // leaves is its owner's (400.3).
            for (loyalty, borrowed) in loyalties.into_iter().flat_map(|l| [false, true].map(move |b| (l, b))) {
                checked += 1;
                let name = format!("{}'s ability {k} at {loyalty} loyalty{}", face.name,
                    if borrowed { ", its owner the other player" } else { "" });
                check_loyalty_on(card, front.is_some(), &walker, k, loyalty, need, borrowed, &name, board(&registry, &cache), &registry, &cache, &mut failures);
            }
        }
    }
    assert!(checked > 0);
    assert!(failures.is_empty(), "{} disagreements across {checked} loyalty abilities and loyalties:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every werewolf the grammar reads, and the two on the board with it: at
/// the beginning of an upkeep after a turn in which no spells were cast,
/// each transforms to its back face, keeping what has happened to it; at
/// the beginning of one after a turn in which a player cast two spells,
/// each transforms back (CR 603.4, 701.27a). Each upkeep is played on, the
/// triggers ordered front first, and with nothing else to do in it the game
/// goes on to the draw step, where the caster draws (CR 504.1), and stops
/// in the main phase that follows, where they could play a land.
#[test]
fn every_readable_werewolf_transforms_as_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut werewolves = 0;
    for (card, _) in cards.iter().filter(|(_, s)| s.werewolf) {
        werewolves += 1;
        check_werewolf_on(card, "", board(&registry, &cache), &registry, &mut failures);
    }
    assert!(werewolves > 0);
    assert!(failures.is_empty(), "{}", failures.join("\n  "));
}

/// Every permanent the grammar reads with an upkeep trigger, or that keeps
/// a creature from untapping, on the board: a creature of the caster's, a
/// Curse the caster put on the opponent, or an Aura on the caster's tapped
/// Grizzly Bears. From the end step of the turn before each player's turn,
/// the engine must play on into that turn's main phase exactly as the
/// reference does: damage gone, the active player's permanents untapped
/// but for what its text keeps tapped, and no one else's, the trigger
/// resolved every way its text allows in the upkeep it names and in no
/// other, and the active player's draw (CR 514.2, 502.3, 503.1a, 504.1). One spell is cast in the turn before, so
/// that neither face of a werewolf on the board transforms: its triggers
/// ask for no spells last turn, or two. A double-faced card's back face is
/// on the board transformed. A trigger with a cost is read on the board,
/// whose lands cannot pay it, and with two Swamps of the caster's more,
/// which leave one way to.
#[test]
fn every_turn_begins_as_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let backs = back_faces(&cards);
    let mut failures = Vec::new();
    let mut upkeeps = 0;
    let keeps_tapped = |s: &Spec| s.statics.iter().any(|st| matches!(st,
        Static::Restricts { what, .. } | Static::RestrictsItself { what } if what.contains(&Restriction::DoesntUntap)));
    for (card, spec) in cards.iter().chain(&backs).filter(|(_, s)| s.upkeep.is_some() || keeps_tapped(s)) {
        // The upkeep its text names, and the other player's, which it must
        // leave alone; for a trigger that looks at the top of the library,
        // with the instant there and with a land there instead.
        let looks = spec.upkeep.iter().flat_map(|u| &u.trigger.spec.effects).any(|e| matches!(e, Effect::RevealTopTransformIf { .. }));
        let pays = spec.upkeep.as_ref().is_some_and(|u| u.trigger.pay.is_some());
        let tops: &[bool] = if looks { &[false, true] } else { &[false] };
        let swamps: &[bool] = if pays { &[false, true] } else { &[false] };
        // "That player exiles two cards from their graveyard", with a
        // third there, so that which two is theirs to choose.
        let exiles = spec.upkeep.iter().flat_map(|u| &u.trigger.spec.effects).any(|e| matches!(e, Effect::ExileFromGraveyard { .. }));
        let fuller: &[bool] = if exiles { &[false, true] } else { &[false] };
        // And with it its controller's but the other player's card, as
        // after Olivia Voldaren took it: "your upkeep" is its controller's
        // (CR 109.5), and what leaves goes to its owner (108.3).
        let variants = [P0, P1].into_iter()
            .flat_map(|a| tops.iter().flat_map(move |r| swamps.iter().map(move |w| (a, *r, *w))))
            .flat_map(|(a, r, w)| [false, true].map(move |b| (a, r, w, b)))
            .flat_map(|(a, r, w, b)| fuller.iter().map(move |f| (a, r, w, b, *f)));
        for (active, rotated, rich, borrowed, full) in variants {
            let (mut state, mut world) = board(&registry, &cache);
            if rich {
                for _ in 0..2 {
                    let id = named_permanent(&mut state, &registry, "Swamp", P0);
                    world.permanents.insert(id, Model::printed(&cache["Swamp"], P0));
                }
            }
            if rotated {
                for p in [P0, P1] {
                    state.players[p.0 as usize].library_order.rotate_left(1);
                    world.library[p.0 as usize].rotate_left(1);
                }
            }
            if full {
                let id = card_in_graveyard(&mut state, &registry, "Think Twice", P1);
                world.yard.insert(id, Model::printed(&cache["Think Twice"], P1));
                world.graveyard[1].push("Think Twice".to_string());
            }
            let which = format!("{}{}{}", if rotated { ", a land on top of the library" } else { "" }, if rich { ", with two Swamps more" } else { "" },
                if full { ", a third card in the cursed player's graveyard" } else { "" });
            check_turn_begins_on(card, spec, active, borrowed, &which, (state, world), &cards, &registry, &mut failures, &mut upkeeps);
        }
    }
    assert!(upkeeps > 0);
    assert!(failures.is_empty(), "{} of {upkeeps} upkeeps disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// The number of things the engine put on the stack on the way from `from`
/// to each of `endings`, against the triggers the reference put there on
/// the way from `world` to each of `want`: the same, whichever way it went
/// (CR 603.3, 603.4). None when they agree.
fn stack_disagreement(want: &[World], world: &World, from: &GameState, endings: &Result<Vec<GameState>, String>) -> Option<String> {
    let text: Vec<u64> = want.iter().map(|w| u64::from(w.triggered - world.triggered)).collect::<BTreeSet<_>>().into_iter().collect();
    let engine: Vec<u64> = endings.as_ref().ok()?.iter().map(|s| s.stack_puts - from.stack_puts).collect::<BTreeSet<_>>().into_iter().collect();
    (text != engine).then(|| format!("the engine put {engine:?} on the stack, and the text triggers {text:?}"))
}

/// Every permanent the grammar reads with an end-step trigger, either face
/// up, on the board and on the board after a death: from the postcombat
/// main phase of each player's turn, in which nothing attacked, or for a
/// trigger that asks, in which the permanent attacked, the engine
/// must play on into the next turn's main phase exactly as the reference
/// does: the trigger resolved every way its text allows in the end step it
/// names, when its intervening "if" holds, and in no other (CR 603.2b,
/// 603.4); then the cleanup, and the next turn's untap, upkeep and draw,
/// with the face that is up by then (514, 502.3, 503.1a, 504.1). One spell
/// is cast in the turn, so that no werewolf transforms.
#[test]
fn every_turn_ends_as_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let backs = back_faces(&cards);
    let mut failures = Vec::new();
    let mut ends = 0;
    let boards: [(&str, Build); 2] = [("", board), (" after a death", board_after_a_death)];
    for (card, spec) in cards.iter().chain(&backs).filter(|(_, s)| s.end_step.is_some()) {
        // The other face's text, for the next turn's upkeep if its trigger
        // turned the permanent over.
        let front = cached_oracle().values().find(|f| f.back.as_ref().is_some_and(|b| b.name == card.name));
        let other: Option<Spec> = match front {
            Some(f) => read_creature(f).ok(),
            None => card.back.as_deref().and_then(back_face_reads),
        };
        let attacks: &[bool] = if spec.end_step.as_ref().is_some_and(|e| e.unless_attacked) { &[false, true] } else { &[false] };
        for (&(which, build), &attacked) in boards.iter().flat_map(|b| attacks.iter().map(move |a| (b, a))) {
            // Its controller's and its owner's, and its controller's but
            // the other player's card (CR 109.5, 108.3).
            for (active, borrowed) in [P0, P1].into_iter().flat_map(|a| [false, true].map(move |b| (a, b))) {
                check_turn_ends_on(card, spec, other.as_ref(), active, borrowed, attacked, which, build(&registry, &cache), &registry, &mut failures, &mut ends);
            }
        }
    }
    assert!(ends > 0);
    assert!(failures.is_empty(), "{} of {ends} end steps disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

// ---- combat ----

fn has(m: &Model, k: Keyword) -> bool {
    (m.keywords.contains(&k) || m.granted.contains(&k) || m.temp_keywords.contains(&k)) && !m.temp_lost.contains(&k)
}

/// Whether `blocker` may block `attacker` alone (CR 509.1a-b): a creature
/// that can't block, can't; flying is blocked only by flying or reach
/// (702.9b, 702.17b), intimidate only by an artifact creature or one that
/// shares a colour (702.13b); and the attacker's own restrictions: can't
/// be blocked, only by creatures with flying or reach, not by a subtype,
/// and not by what it has protection from (702.16f).
fn evasion_allows(attacker: &Model, blocker: &Model) -> bool {
    let a = &attacker.combat;
    !restricted(blocker, Restriction::CantBlock)
        && !a.cant_be_blocked
        && !(has(attacker, Keyword::Flying) && !(has(blocker, Keyword::Flying) || has(blocker, Keyword::Reach)))
        && !(a.only_by_flying_or_reach && !(has(blocker, Keyword::Flying) || has(blocker, Keyword::Reach)))
        && !(has(attacker, Keyword::Intimidate)
            && !(blocker.types.iter().any(|t| t == "artifact") || attacker.colors.iter().any(|c| blocker.colors.contains(c))))
        && !a.not_blocked_by.iter().chain(&a.protection_from).any(|t| blocker.subtypes.contains(t))
        && !attacker.temp_protection_from_non.iter().any(|t| !blocker.subtypes.contains(t))
        && !attacker.granted_not_blocked_by.iter().any(|t| blocker.subtypes.contains(t))
}

/// Whether damage `source` would deal `to` is prevented by protection
/// (CR 702.16e).
fn protected(to: &Model, source: &Model) -> bool {
    to.combat.protection_from.iter().any(|t| source.subtypes.contains(t))
        || (source.is_creature() && to.temp_protection_from_non.iter().any(|t| !source.subtypes.contains(t)))
}

/// Every way a combat in which `a` attacks the opponent, blocked by
/// `blocker` or not, can end, as CR 510 deals its damage: a first-strike
/// step when either has first strike or double strike (510.4), damage
/// dealt at once in each step, that of a creature blocked by two or more
/// divided among them in any way its controller chooses (510.1c), a
/// trampler assigning any to the player only once each blocker has been
/// assigned lethal damage (702.19b, any being lethal from a deathtouch
/// source, 702.2c), a blocked creature whose blocker is gone dealing no
/// damage unless it tramples (510.1c, 702.19d), damage protection prevents not dealt (702.16e), lifelink
/// gaining its controller what it dealt (702.15b), and state-based actions
/// after each step, deathtouch damage lethal (704.5h). Then each
/// "whenever this creature deals combat damage to a player" that the step
/// set off resolves (603.3), and state-based actions again. An attacker
/// without vigilance taps to attack (508.1f, 702.20b).
fn combat_outcomes(world: &World, a: ObjectId, blockers: &[ObjectId], defender: &Target) -> Vec<World> {
    combat_of(world, &[Attack { attacker: a, blockers: blockers.to_vec(), defender: defender.clone() }])
}

/// One attacker's part in a combat: it, the creatures blocking it, and
/// what it attacks, a player or a planeswalker (CR 506.3, 508.1b).
#[derive(Debug, Clone)]
struct Attack {
    attacker: ObjectId,
    blockers: Vec<ObjectId>,
    defender: Target,
}

/// [`combat_outcomes`] for every attack of a combat at once: each attacker
/// taps, its trigger resolves, and the damage of both steps is dealt by all
/// of them together (CR 510.2), each attacker's damage divided among its
/// own blockers every way it may.
fn combat_of(world: &World, attacks: &[Attack]) -> Vec<World> {
    let mut w = world.clone();
    for m in w.permanents.values_mut() {
        m.out_of_combat = false;
    }
    w.refresh();
    for attack in attacks {
        let a = attack.attacker;
        if !has(&w.permanents[&a], Keyword::Vigilance) {
            w.permanents.get_mut(&a).expect("the attacker").tapped = true;
        }
        w.permanents.get_mut(&a).expect("the attacker").attacking = true;
    }
    w.refresh();
    // Its attack trigger with a target (Grimgrin's), put on the stack as it
    // attacks and resolved before blockers are declared (CR 508.2, 509.1):
    // each way it can, and the rest of the combat from each. Grimgrin is
    // legendary, so a combat holds one at most.
    let triggered: Vec<ObjectId> = attacks.iter().map(|t| t.attacker).filter(|a| w.permanents[a].combat.on_attack.is_some()).collect();
    assert!(triggered.len() <= 1, "the reference resolves one targeted attack trigger");
    match triggered.first().and_then(|a| w.permanents[a].combat.on_attack.clone().map(|t| (*a, t))) {
        Some((a, trigger)) => {
            let mut put = w.clone();
            put.source = Some(a);
            let mut out: Vec<World> = trigger_outcomes(&trigger, &put, P0).into_iter()
                .flat_map(|mut after| {
                    after.source = w.source;
                    combat_after_attacking(after, attacks, false)
                })
                .collect();
            // Beside an attacker whose trigger makes tokens, their
            // controller orders the two (CR 603.3b): the tokens first as
            // well, there for what the targeted trigger sets off to find
            // (Geist of Saint Traft's Angel, hit by the Pitchburn Devils
            // that Grimgrin's trigger destroys).
            if attacks.iter().any(|t| w.permanents[&t.attacker].combat.on_attack_tokens.is_some()) {
                let mut put = w.clone();
                make_attack_tokens(&mut put, attacks);
                put.source = Some(a);
                out.extend(trigger_outcomes(&trigger, &put, P0).into_iter()
                    .flat_map(|mut after| {
                        after.source = w.source;
                        combat_after_attacking(after, attacks, true)
                    }));
            }
            out
        }
        None => combat_after_attacking(w, attacks, false),
    }
}

/// Each attacker's tokens that enter tapped and attacking, never having
/// been declared attackers (CR 508.4): its attack trigger's.
fn make_attack_tokens(w: &mut World, attacks: &[Attack]) {
    for attack in attacks {
        let Some(t) = w.permanents.get(&attack.attacker).and_then(|m| m.combat.on_attack_tokens.clone()) else { continue };
        let k = if t.per_creature_card { w.creature_cards_in_graveyard(P0) } else { 1 };
        for _ in 0..k {
            let token = creature_token((t.power, t.toughness), &t.colors, &t.subtypes, &t.keywords, P0);
            let token = w.entering(Model { tapped: true, attacking: true, exile_at_end_of_combat: t.exile_at_end_of_combat, ..token });
            w.tokens.push(token);
        }
        w.state_based_actions();
    }
}

/// [`combat_of`] from the attackers attacking, a targeted attack trigger
/// resolved, and the tokens of an attack trigger made already if
/// `tokens_made`.
fn combat_after_attacking(mut w: World, attacks: &[Attack], tokens_made: bool) -> Vec<World> {
    // Blockers are declared once an attack trigger has resolved (CR 508.2,
    // 509.1): a creature it destroyed (Grimgrin's, at the one creature the
    // defending player has) is not there to block, one that regenerated
    // from it is tapped and may not (701.19a, 509.1a), and the attacker
    // either was to block is unblocked. An attacker gone by then is out
    // of the combat with it (506.4): Grimgrin's trigger destroys a
    // Pitchburn Devils, whose 3 damage kills the Elder of Laurels
    // attacking beside him.
    let attacks: Vec<Attack> = attacks.iter()
        .filter(|t| w.permanents.contains_key(&t.attacker))
        .map(|t| Attack {
            attacker: t.attacker,
            blockers: t.blockers.iter().copied().filter(|b| w.permanents.get(b).is_some_and(|m| !m.tapped)).collect(),
            defender: t.defender.clone(),
        })
        .collect();
    let attacks = &attacks[..];
    if !tokens_made {
        make_attack_tokens(&mut w, attacks);
    }
    for attack in attacks {
        let a = attack.attacker;
        // An Equipment's reveal as its creature attacks: the defending
        // player's cards from the top until a land, each +1/+0, all to
        // their graveyard.
        let blades = w.permanents.values().filter(|e| e.combat.reveal_until_land && e.attached == Some(Target::Object(a))).count();
        for _ in 0..blades {
            let mut revealed = 0;
            while !w.library[1].is_empty() {
                let card = w.library[1].remove(0);
                let land = cached_oracle().get(&card).is_some_and(|c| c.has_type("Land"));
                w.graveyard[1].push(card);
                revealed += 1;
                if land {
                    break;
                }
            }
            w.permanents.get_mut(&a).expect("the attacker").temp.0 += revealed;
        }
    }
    // "Whenever this creature attacks or blocks, other Humans you control
    // get +1/+1 until end of turn", as it attacks and as it blocks.
    for &source in attacks.iter().flat_map(|t| std::iter::once(&t.attacker).chain(&t.blockers)) {
        let Some(m) = w.permanents.get(&source).cloned() else { continue };
        if let Some((who, (p, t))) = &m.combat.attack_or_block_pump {
            let ids: Vec<ObjectId> = w.permanents.iter().filter(|(id, o)| o.is_creature() && o.matches_from(who, m.controller, **id == source)).map(|(id, _)| *id).collect();
            for id in ids {
                let o = w.permanents.get_mut(&id).expect("on the battlefield");
                o.temp.0 += p;
                o.temp.1 += t;
            }
            for token in w.tokens.iter_mut().filter(|o| o.is_creature() && o.matches(who, m.controller)) {
                token.temp.0 += p;
                token.temp.1 += t;
            }
        }
    }
    // Block triggers (CR 509.3b, 509.3d): "blocks or becomes blocked by a creature,
    // this creature deals 1 damage to that creature", and a stake on
    // either destroying the other if it is the type the stake names, past
    // any shield. A creature blocked by two triggers once for each. They
    // are triggers like any other: put on the stack together, the active
    // player's first and each player's in the order they choose, and
    // resolved one at a time with the state-based actions and whatever a
    // death sets off between them (CR 603.3b). An Ashmouth Hound blocked
    // by an Unruly Mob and a Voiceless Spirit lives if the Mob is dealt
    // its damage first and dies, to a Mob grown by the Spirit's death, if
    // the Spirit is.
    for attack in attacks {
        let a = attack.attacker;
        for &b in &attack.blockers {
            for (one, other) in [(a, b), (b, a)] {
                let (Some(om), Some(xm)) = (w.permanents.get(&one).cloned(), w.permanents.get(&other).cloned()) else { continue };
                let stakes: Vec<(ObjectId, PlayerId)> = w.permanents.iter()
                    .filter(|(_, e)| e.combat.stake.as_ref().is_some_and(|t| xm.subtypes.contains(t)) && e.attached == Some(Target::Object(one)))
                    .map(|(id, e)| (*id, e.controller))
                    .collect();
                for (stake, controller) in stakes {
                    w.set_off.push((Some(stake), controller, Trigger { native: Some(Native::Staked(other)), ..Trigger::default() }));
                }
                if let Some(n) = om.combat.block_damage {
                    let native = Native::BlockDamage { source: one, as_it_was: Box::new(om.clone()), other, n };
                    w.set_off.push((Some(one), om.controller, Trigger { native: Some(native), ..Trigger::default() }));
                }
            }
        }
    }
    // What a death by then sets off, each way it resolves, before the
    // damage (CR 603.3b, 510.1).
    settle_triggers(w).into_iter().flat_map(|w| combat_damage(w, attacks)).collect()
}

/// [`combat_after_attacking`] from the blocks declared and their triggers
/// resolved: the damage of each step, what it sets off, and the end of
/// combat.
fn combat_damage(mut w: World, attacks: &[Attack]) -> Vec<World> {
    // The tokens made so far (one that entered attacking among them) are
    // permanents like any other from here on: what the damage sets off
    // may target them, and settling it numbers them anyway
    // ([`World::number_tokens`]).
    w.number_tokens();
    // What is attacking without having been declared: a token that entered
    // attacking (CR 508.4).
    let declared = |id: &ObjectId| attacks.iter().any(|t| t.attacker == *id);
    let entered_attacking = |w: &World| -> Vec<ObjectId> {
        w.permanents.iter().filter(|(id, m)| m.attacking && !declared(id)).map(|(id, _)| *id).collect()
    };
    let fast = |m: &Model| has(m, Keyword::FirstStrike) || has(m, Keyword::DoubleStrike);
    let any_fast = attacks.iter().any(|t| w.permanents.get(&t.attacker).is_some_and(fast) || t.blockers.iter().any(|b| w.permanents.get(b).is_some_and(fast)))
        || entered_attacking(&w).iter().any(|id| fast(&w.permanents[id]));
    let steps: &[Option<bool>] = if any_fast { &[Some(true), Some(false)] } else { &[None] };
    // What each token that entered attacking attacks: the defending player
    // or a planeswalker they control, as its controller chooses (CR 508.4).
    let defenders: Vec<Target> = std::iter::once(Target::Player(P1))
        .chain(w.permanents.iter().filter(|(_, m)| m.controller == P1 && m.types.iter().any(|t| t == "planeswalker")).map(|(id, _)| Target::Object(*id)))
        .collect();
    let tokens_attacking = entered_attacking(&w);
    let mut worlds = vec![w];
    for id in tokens_attacking {
        worlds = worlds.into_iter()
            .flat_map(|s| defenders.iter().map(move |d| {
                let mut s = s.clone();
                s.permanents.get_mut(&id).expect("attacking").attacks = Some(d.clone());
                s
            }))
            .collect();
    }
    for &step in steps {
        // Who deals damage in this step: in a first-strike step, first and
        // double strikers; in the regular step after one, whoever has not
        // first strike, and double strikers again; with no first-strike
        // step, everyone.
        let deals = |m: &Model| match step {
            Some(true) => fast(m),
            Some(false) => !has(m, Keyword::FirstStrike) || has(m, Keyword::DoubleStrike),
            None => true,
        };
        let mut next = Vec::new();
        for w in worlds {
            let power = |m: &Model| u32::try_from(w.pt_of(m).0.unwrap_or(0).max(0)).expect("non-negative");
            // Each branch is one assignment: (recipient, amount, source),
            // every attacker's ways of dividing its damage taken together.
            let mut branches: Vec<Vec<(Target, u32, Src)>> = vec![Vec::new()];
            for attack in attacks {
                let (a, defender) = (attack.attacker, &attack.defender);
                let mut own: Vec<Vec<(Target, u32, Src)>> = vec![Vec::new()];
                if let Some(am) = w.permanents.get(&a).filter(|m| !m.out_of_combat && deals(m) && power(m) > 0) {
                    let n = power(am);
                    // What it attacks, a planeswalker no longer there taking
                    // nothing (CR 506.4).
                    let attacked_there = match defender {
                        Target::Object(pw) => w.permanents.contains_key(pw),
                        _ => true,
                    };
                    if attack.blockers.is_empty() {
                        if attacked_there {
                            own[0].push((defender.clone(), n, Src::Permanent(a)));
                        }
                    } else {
                        // The blockers still there, and what more is
                        // lethal to each: its toughness less the damage it
                        // has (CR 120.6, 702.19b), any at all where that
                        // is not yet none and its source has deathtouch
                        // (702.2c).
                        let there: Vec<(ObjectId, u32)> = attack.blockers.iter()
                            .filter_map(|b| w.permanents.get(b).filter(|bm| !bm.out_of_combat).map(|bm| {
                                let short = u32::try_from(w.pt_of(bm).1.unwrap_or(0).max(0)).expect("non-negative").saturating_sub(bm.damage);
                                (*b, if has(am, Keyword::Deathtouch) { short.min(1) } else { short })
                            }))
                            .collect();
                        let lethal: Vec<u32> = there.iter().map(|(_, l)| *l).collect();
                        // Past its blockers a trampler has only what it is
                        // attacking to assign damage to (702.19b): nothing,
                        // once its planeswalker is gone (506.4c, 702.19f).
                        own = divisions(n, &lethal, attacked_there && has(am, Keyword::Trample)).into_iter()
                            .map(|(each, over)| there.iter().zip(each)
                                .map(|((b, _), x)| (Target::Object(*b), x, Src::Permanent(a)))
                                .chain(std::iter::once((defender.clone(), over, Src::Permanent(a))))
                                .filter(|(_, x, _)| *x > 0)
                                .collect())
                            .collect();
                    }
                }
                // Its blockers' damage to it, if it is still in combat,
                // from each that is (CR 510.1d).
                if w.permanents.get(&a).is_some_and(|m| !m.out_of_combat) {
                    for b in &attack.blockers {
                        if let Some(bm) = w.permanents.get(b).filter(|m| !m.out_of_combat && deals(m) && power(m) > 0) {
                            for branch in &mut own {
                                branch.push((Target::Object(a), power(bm), Src::Permanent(*b)));
                            }
                        }
                    }
                }
                branches = branches.into_iter()
                    .flat_map(|so_far| own.iter().map(move |o| [so_far.clone(), o.clone()].concat()))
                    .collect();
            }
            // The tokens attacking, unblocked, each at what it attacks, a
            // planeswalker no longer there taking nothing.
            for id in entered_attacking(&w) {
                let t = &w.permanents[&id];
                if !(deals(t) && power(t) > 0) {
                    continue;
                }
                let at = t.attacks.clone().unwrap_or(Target::Player(P1));
                if matches!(at, Target::Object(pw) if !w.permanents.contains_key(&pw)) {
                    continue;
                }
                for branch in &mut branches {
                    branch.push((at.clone(), power(t), Src::Permanent(id)));
                }
            }
            // A Zombie's damage to a player that a permanent mills instead
            // (Undead Alchemist), when its prevention or doubling also
            // applies: the player chooses which first (CR 616.1), the mill
            // first leaving nothing for the other, the other first changing
            // what is milled.
            let mills = |w: &World, source: &Model| w.permanents.values().any(|e| e.controller == source.controller
                && e.statics.iter().any(|st| matches!(st, Static::MillsInsteadOfCombatDamage(t) if source.subtypes.contains(t))));
            let branches: Vec<(Vec<(Target, u32, Src)>, bool)> = branches.into_iter()
                .flat_map(|branch| {
                    let ordered = branch.iter().any(|(to, _, from)| {
                        let source = from.model(&w);
                        matches!(to, Target::Player(_)) && mills(&w, source)
                            && (w.combat_damage_prevented(source) || restricted(source, Restriction::DoublesCombatDamage))
                    });
                    let orders: &[bool] = if ordered { &[true, false] } else { &[false] };
                    orders.iter().map(move |&first| (branch.clone(), first)).collect::<Vec<_>>()
                })
                .collect();
            for (branch, mill_first) in branches {
                let mut w2 = w.clone();
                let mut to_players: Vec<(Src, u32)> = Vec::new();
                // The creatures a coin-flipper dealt damage, for its trigger.
                let mut flipped_for: Vec<(ObjectId, Src, PlayerId)> = Vec::new();
                for (to, n, from) in &branch {
                    let source = from.model(&w).clone();
                    if let (Target::Player(p), true, true) = (to, mill_first, mills(&w2, &source)) {
                        w2.mill(p.0 as usize, *n as usize);
                        continue;
                    }
                    // Protection and "prevent all combat damage that would
                    // be dealt to and dealt by" it (CR 702.16e, 615.1).
                    let n = match to {
                        _ if w.combat_damage_prevented(&source) => 0,
                        Target::Object(id) if protected(&w.permanents[id], &source)
                            || restricted(&w.permanents[id], Restriction::NoCombatDamage) => 0,
                        _ => *n,
                    };
                    if n == 0 {
                        continue;
                    }
                    let n = if restricted(&source, Restriction::DoublesCombatDamage) { 2 * n } else { n };
                    let n = match to {
                        Target::Object(id) if restricted(&w.permanents[id], Restriction::TakesDoubleCombatDamage) => 2 * n,
                        _ => n,
                    };
                    match to {
                        // Damage to a planeswalker removes that many loyalty
                        // counters (CR 120.3c); deathtouch and what reads a
                        // creature's damage do not apply to it.
                        Target::Object(id) if w2.permanents[id].types.iter().any(|t| t == "planeswalker") => {
                            let loyalty = w2.permanents.get_mut(id).expect("attacked").named_counters.entry("loyalty".to_string()).or_insert(0);
                            *loyalty = loyalty.saturating_sub(n);
                        }
                        Target::Object(id) => {
                            let m = w2.permanents.get_mut(id).expect("in combat");
                            if deal(m, n) {
                                m.deathtouched |= has(&source, Keyword::Deathtouch);
                                if source.combat.flips_to_destroy_what_it_damages {
                                    flipped_for.push((*id, *from, source.controller));
                                }
                                if let (true, Src::Permanent(s)) = (source.combat.gains_life_when_what_it_damaged_dies, from) {
                                    w2.damaged_by_life_gainers.push((*id, *s));
                                }
                            }
                        }
                        // A Zombie of a player whose permanent mills instead
                        // (Undead Alchemist): no damage, so no lifelink.
                        Target::Player(p) if mills(&w2, &source) => {
                            w2.mill(p.0 as usize, n as usize);
                            continue;
                        }
                        Target::Player(p) => {
                            w2.life[p.0 as usize] -= n as i32;
                            to_players.push((*from, n));
                        }
                        _ => unreachable!(),
                    }
                    if has(&source, Keyword::Lifelink) {
                        w2.life[source.controller.0 as usize] += n as i32;
                    }
                }
                let tokens_before = w2.tokens.len();
                // What the damage sets off is seen as it is dealt, before
                // the state-based actions take what it killed: a watcher
                // dying in the same step still sees it (CR 603.2, 603.10).
                let at_damage = w2.clone();
                w2.state_based_actions();
                assert_eq!(tokens_before, w2.tokens.len(), "no token here dies of combat damage");
                // What the damage itself set off, each a trigger of its
                // source's controller: they go on the stack with what the
                // step's deaths set off, the active player's first and each
                // player's in the order they choose, and resolve last put
                // first (CR 603.3b, 510.4). A Pitchburn Devils that died
                // blocked deals its 3 damage, the other player's trigger,
                // before the counter of the Stromkirk Patrol beside what
                // it blocked.
                let of = |src: &Src| match src {
                    Src::Permanent(id) => Some(*id),
                    Src::Token(_) => None,
                };
                for (from, dealt) in &to_players {
                    let source = from.model(&w).clone();
                    if let Src::Permanent(x) = from {
                        // The attacker's own "whenever this creature deals
                        // combat damage to a player".
                        if attacks.iter().any(|t| t.attacker == *x) && !source.combat.on_damage_to_player.is_empty() {
                            let native = Native::DamagedPlayer { attacker: *x, as_it_was: Box::new(source.clone()), dealt: *dealt };
                            w2.set_off.push((Some(*x), source.controller, Trigger { native: Some(native), ..Trigger::default() }));
                        }
                        // An Aura's "you may draw a card" for each source of
                        // damage to the opponent it enchants.
                        for (aura, e) in &at_damage.permanents {
                            if e.combat.may_draw_on_damage_to_opponent && e.attached == Some(Target::Object(*x)) && e.controller != P1 {
                                w2.set_off.push((Some(*aura), e.controller, Trigger { optional: true, native: Some(Native::Draw(e.controller)), ..Trigger::default() }));
                            }
                        }
                    }
                    // A watcher of its controller's creatures of a type, and
                    // a Curse on the player dealt the damage: each one
                    // triggers on its own (CR 603.2).
                    for (watcher, m) in &at_damage.permanents {
                        let watches = m.controller == source.controller && m.combat.counters_on_yours.as_ref().is_some_and(|t| source.subtypes.contains(t));
                        let curses = m.combat.counters_on_damage_to_enchanted && m.attached == Some(Target::Player(P1));
                        for _ in 0..usize::from(watches) + usize::from(curses) {
                            w2.set_off.push((Some(*watcher), m.controller, Trigger { native: Some(Native::CounterOn(*from)), ..Trigger::default() }));
                        }
                    }
                }
                // A coin flipped for each creature a flipper dealt damage.
                for (id, flipper, controller) in flipped_for {
                    w2.set_off.push((of(&flipper), controller, Trigger { native: Some(Native::FlipToDestroy(id)), ..Trigger::default() }));
                }
                next.extend(settle_triggers(w2));
            }
        }
        worlds = next;
    }
    // End of combat: what its text exiles then is exiled, a token ceasing
    // to exist (CR 511.1, 111.7), and the state-based actions are checked
    // before anyone has priority (704.3): a creature counting what left
    // shrinks, and one holding lethal damage dies (Scourge of Geier Reach,
    // counting Geist of Saint Traft's Angel, 704.5g).
    for w in &mut worlds {
        // Not once a player has lost: the game is over, and the creatures
        // never leave combat (CR 704.5a, 104.2a).
        if w.life.iter().any(|l| *l <= 0) {
            continue;
        }
        w.tokens.retain(|t| !t.exile_at_end_of_combat);
        w.permanents.retain(|_, m| !m.exile_at_end_of_combat);
        for t in w.tokens.iter_mut().chain(w.permanents.values_mut()) {
            t.attacking = false;
            t.out_of_combat = false;
        }
        w.state_based_actions();
    }
    worlds.into_iter().flat_map(settle_triggers).collect()
}

/// Every way a blocked attacker may divide `n` combat damage among the
/// blockers still there, `lethal` being what is lethal to each: "divided
/// as its controller chooses among them" (CR 510.1c), all of it assigned.
/// With trample, what is left once every blocker has been assigned lethal
/// damage may go to what it is attacking, and none may while any has not
/// (702.19b). With no blocker left none of it is assigned (510.1c), or all
/// of it to what it is attacking with trample (702.19d). The amounts to
/// each blocker, and past them.
fn divisions(n: u32, lethal: &[u32], trample: bool) -> Vec<(Vec<u32>, u32)> {
    if lethal.is_empty() {
        return vec![(Vec::new(), if trample { n } else { 0 })];
    }
    // Every way of giving each blocker some of what is left or none of it,
    // and then those that the rules allow.
    let mut ways = vec![(Vec::new(), n)];
    for _ in lethal {
        ways = ways.into_iter()
            .flat_map(|(each, left): (Vec<u32>, u32)| (0..=left).map(move |x| ([each.clone(), vec![x]].concat(), left - x)))
            .collect();
    }
    ways.retain(|(each, past)| *past == 0 || (trample && each.iter().zip(lethal).all(|(x, l)| x >= l)));
    ways
}

/// What dealt combat damage: a permanent the engine numbered, or a token
/// the reference holds by its place.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Src {
    Permanent(ObjectId),
    Token(usize),
}

impl Src {
    fn model<'a>(&self, w: &'a World) -> &'a Model {
        match self {
            Src::Permanent(id) => &w.permanents[id],
            Src::Token(i) => &w.tokens[*i],
        }
    }

    fn model_mut<'a>(&self, w: &'a mut World) -> Option<&'a mut Model> {
        match self {
            Src::Permanent(id) => w.permanents.get_mut(id),
            Src::Token(i) => w.tokens.get_mut(*i),
        }
    }
}

/// The attacker's own "whenever this creature deals combat damage to a
/// player" (CR 510.3a), `dealt` being how much it dealt.
fn on_damage_to_player(w2: &mut World, a: ObjectId, attacker: &Model, dealt: u32) {
    for effect in &attacker.combat.on_damage_to_player {
        match effect {
            OnPlayerDamage::CountersOnSelf(k) => {
                if let Some(m) = w2.permanents.get_mut(&a) {
                    let k = i32::try_from(*k).expect("a few");
                    change(m, k, k);
                    m.counters.0 += k as u32;
                }
            }
            OnPlayerDamage::Draw(k) => {
                for _ in 0..*k {
                    let card = w2.library[0].remove(0);
                    w2.hand[0].push(card);
                }
            }
            OnPlayerDamage::ThatMuchToEachCreatureThatPlayerControls => {
                let theirs: Vec<ObjectId> = w2.permanents.iter()
                    .filter(|(_, m)| m.controller == P1 && m.is_creature())
                    .map(|(id, _)| *id)
                    .collect();
                for id in theirs {
                    if !protected(&w2.permanents[&id], attacker) {
                        let m = w2.permanents.get_mut(&id).expect("on the battlefield");
                        if deal(m, dealt) {
                            m.deathtouched |= has(attacker, Keyword::Deathtouch);
                        }
                    }
                }
                // And each token a trigger above this one made (a Doomed
                // Traveler's Spirit, its death in the same step resolved
                // first as the other player's).
                for token in w2.tokens.iter_mut().filter(|t| t.controller == P1 && t.is_creature()) {
                    if !protected(token, attacker) && deal(token, dealt) {
                        token.deathtouched |= has(attacker, Keyword::Deathtouch);
                    }
                }
            }
        }
    }
}

/// `n` creatures of `subtype` for `owner`, in the engine and in `world`:
/// copies of the first creature card the grammar reads with that subtype
/// and no abilities but keywords and combat text.
fn add_creatures_of(state: &mut GameState, world: &mut World, registry: &CardRegistry, cards: &[(Printed, Spec)], subtype: &str, n: usize, owner: PlayerId) {
    let (card, spec) = cards.iter()
        .find(|(c, s)| c.has_type("Creature") && c.back.is_none() && c.types().1.iter().any(|t| t == subtype)
            && s.etb.is_none() && s.dies.is_none() && s.watch.is_none() && s.upkeep.is_none() && s.end_step.is_none()
            && s.activated.is_empty() && s.mana.is_empty() && s.statics.is_empty())
        .expect("a plain creature of the subtype");
    for _ in 0..n {
        place_face(state, world, registry, card, spec, owner);
    }
}

/// `card`, read as `spec`, as a permanent of `owner`'s in the engine and in
/// `world`; a back face is its front card, transformed (CR 712.6d).
fn place_face(state: &mut GameState, world: &mut World, registry: &CardRegistry, card: &Printed, spec: &Spec, owner: PlayerId) -> ObjectId {
    let front = registry.get_id_by_name(&card.name).is_none()
        .then(|| cached_oracle().values().find(|f| f.back.as_ref().is_some_and(|b| b.name == card.name)))
        .flatten();
    let id = named_permanent(state, registry, front.map_or(&card.name, |f| &f.name), owner);
    let m = match front {
        None => model_of(spec, card, owner),
        Some(f) => {
            state.get_object_mut(id).expect("just placed").is_transformed = true;
            let mut m = model_of(&read_creature(f).expect("a front face the grammar reads"), f, owner);
            m.transform();
            m
        }
    };
    world.permanents.insert(id, m);
    id
}

/// Two creatures, one each side, and nothing else but the caster's land in
/// hand and both libraries: a combat between them, and the same in the
/// reference.
fn arena(registry: &CardRegistry, attacker: (&Printed, &Spec), blocker: Option<(&Printed, &Spec)>) -> (GameState, World, ObjectId, Option<ObjectId>) {
    let (state, world, a, b, _) = arena_with(registry, attacker, blocker, None);
    (state, world, a, b)
}

/// [`arena`], and a third permanent standing by on one side, out of the
/// combat: a creature, or an Equipment or Aura attached to that side's
/// combatant, or a Curse on that side's player.
fn arena_with(registry: &CardRegistry, attacker: (&Printed, &Spec), blocker: Option<(&Printed, &Spec)>, standing: Option<((&Printed, &Spec), PlayerId)>)
    -> (GameState, World, ObjectId, Option<ObjectId>, Option<ObjectId>)
{
    let (state, world, a, b, s) = arena_of(registry, attacker, blocker.as_slice(), standing);
    (state, world, a, b.first().copied(), s)
}

/// [`arena_with`], with each of `blockers` on the defending side, the
/// first of them the one a standing Aura or Equipment of that side's is
/// attached to.
fn arena_of(registry: &CardRegistry, attacker: (&Printed, &Spec), blockers: &[(&Printed, &Spec)], standing: Option<((&Printed, &Spec), PlayerId)>)
    -> (GameState, World, ObjectId, Vec<ObjectId>, Option<ObjectId>)
{
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let mut world = World {
        permanents: BTreeMap::new(),
        yard: BTreeMap::new(),
        exiled: BTreeMap::new(),
        linked_exile: Vec::new(),
        a_creature_died: false,
        stack: Vec::new(),
        source: None,
        cost_exiled: Vec::new(),
        cost_sacrificed: None,
        chosen: Vec::new(),
        discarded: Vec::new(),
        each_discards: Vec::new(),
        paid: false,
        sacrificed: None,
        picked: None,
        revealed: false,
        found: None,
        shuffled: [false, false],
        x: 0,
        faces_put: BTreeMap::new(),
        triggered: 0,
        entered: Vec::new(),
        died: Vec::new(),
        left: Vec::new(),
        legend_choices: Vec::new(),
        set_off: Vec::new(),
        deaths: 0,
        choosing_copy: Vec::new(),
        randomized: false,
        active: P0,
        prevent_combat_damage_except: Vec::new(),
        damaged_by_life_gainers: Vec::new(),
        tokens: Vec::new(),
        life: [20, 20],
        pool: [BTreeMap::new(), BTreeMap::new()],
        hand: [vec!["Island".to_string()], vec!["Island".to_string()]],
        graveyard: [Vec::new(), Vec::new()],
        exile: [Vec::new(), Vec::new()],
        library: [Vec::new(), Vec::new()],
    };
    // A card in each hand: a land the caster could play, so the game loop
    // asks them rather than passing for them, and something a creature
    // that counts its controller's hand can count.
    spell_in_hand(&mut state, registry, "Island", P0);
    spell_in_hand(&mut state, registry, "Island", P1);
    for p in [P0, P1] {
        for name in LIBRARY {
            stock_library_with(&mut state, registry, p, name, 1);
            world.library[p.0 as usize].push(name.to_string());
        }
    }
    // Two creature cards in the attacker's graveyard, for what an attack
    // makes "for each creature card in your graveyard".
    for name in ARENA_GRAVEYARD {
        let id = card_in_graveyard(&mut state, registry, name, P0);
        world.yard.insert(id, Model::printed(&cached_oracle()[name], P0));
        world.graveyard[0].push(name.to_string());
    }
    let mut place = |state: &mut GameState, (card, spec): (&Printed, &Spec), owner: PlayerId| place_face(state, &mut world, registry, card, spec, owner);
    let a = place(&mut state, attacker, P0);
    let b: Vec<ObjectId> = blockers.iter().map(|&b| place(&mut state, b, P1)).collect();
    let s = standing.map(|(c, side)| (place(&mut state, c, side), c, side));
    if let Some((id, (card, spec), side)) = s {
        let on_player = spec.enchants && spec.slots.first() == Some(&Slot::Player);
        if on_player {
            state.get_object_mut(id).expect("just placed").attached_to_player = Some(side);
            world.permanents.get_mut(&id).expect("just placed").attached = Some(Target::Player(side));
        } else if spec.enchants || card.type_line.contains("Equipment") {
            if let Some(host) = if side == P0 { Some(a) } else { b.first().copied() } {
                state.attach(id, host);
                world.permanents.get_mut(&id).expect("just placed").attached = Some(Target::Object(host));
            }
        }
    }
    world.refresh();
    (state, world, a, b, s.map(|(id, _, _)| id))
}

/// What the engine asks in a combat: the attackers its prompt names and
/// those that must attack, and for the blocker the attackers it may block
/// and the attackers that need more than one.
struct Asked {
    eligible: Vec<ObjectId>,
    must_attack: Vec<ObjectId>,
    /// The planeswalkers the defending player controls, each of which may
    /// be attacked instead (CR 508.1b).
    planeswalkers: Vec<ObjectId>,
    blocks: Option<(std::collections::HashMap<ObjectId, Vec<ObjectId>>, std::collections::HashMap<ObjectId, u32>)>,
}

fn combat_questions(state: &GameState, registry: &CardRegistry, a: ObjectId) -> Asked {
    combat_questions_of(state, registry, &[a])
}

/// [`combat_questions`] with all of `attackers` declared at the other
/// player, if each is offered; with none, only the attackers' question.
fn combat_questions_of(state: &GameState, registry: &CardRegistry, attackers: &[ObjectId]) -> Asked {
    let mut state = state.clone();
    let mut asked = Asked { eligible: Vec::new(), must_attack: Vec::new(), planeswalkers: Vec::new(), blocks: None };
    let mut decisions = 0;
    let turn = state.turn_number;
    // This turn's combat only: with no creature able to attack, the engine
    // asks nothing and the turn goes on, and the next turn's questions are
    // about a different board.
    engine::run_game_loop(&mut state, registry, |s: &GameState, _acting: PlayerId, legal: &engine::LegalActions| {
        decisions += 1;
        match &legal.combat_prompt {
            _ if decisions > 40 || s.turn_number != turn || s.step == Step::PostcombatMain => Action::AbandonGame,
            Some(CombatPrompt::ChooseAttackers { eligible, must_attack, defending_planeswalkers, .. }) => {
                asked.eligible.clone_from(eligible);
                asked.must_attack.clone_from(must_attack);
                asked.planeswalkers.clone_from(defending_planeswalkers);
                if !attackers.is_empty() && attackers.iter().all(|a| eligible.contains(a)) {
                    Action::DeclareAttackers { attackers: attackers.iter().map(|a| (*a, P1)).collect(), planeswalker_attacks: Vec::new() }
                } else {
                    Action::AbandonGame
                }
            }
            Some(CombatPrompt::ChooseBlockers { legal_blocks, min_blockers, .. }) => {
                asked.blocks = Some((legal_blocks.clone(), min_blockers.clone()));
                Action::AbandonGame
            }
            // A question on the way, such as the order of two attack
            // triggers: any answer, as only the declarations are asked about.
            None if legal.resolution_prompt.is_some() => legal.actions.first().cloned().unwrap_or(Action::AbandonGame),
            None => Action::PassPriority,
        }
    });
    asked
}

/// What a permanent's own triggers do, read from its card by the name it
/// has: the questions they ask on its behalf. None for a card the grammar
/// does not read whole, or a face it cannot look up by name.
fn triggers_of(m: &Model) -> Option<Spec> {
    thread_local! {
        /// Each name read once: the exhaustive run fights a hundred
        /// thousand combats over the same few dozen cards.
        static READ_BY_NAME: std::cell::RefCell<BTreeMap<String, Option<Spec>>> = const { std::cell::RefCell::new(BTreeMap::new()) };
    }
    let name = m.name.as_deref()?;
    if let Some(known) = READ_BY_NAME.with(|r| r.borrow().get(name).cloned()) {
        return known;
    }
    let read = triggers_read(name);
    READ_BY_NAME.with(|r| r.borrow_mut().insert(name.to_string(), read.clone()));
    read
}

/// [`triggers_of`] for the card of `name`, read afresh.
fn triggers_read(name: &str) -> Option<Spec> {
    let card = cached_oracle().get(name)?;
    let spec = if card.has_type("Creature") && !card.type_line.contains("//") {
        read_creature(card)
    } else if card.has_type("Enchantment") {
        read_enchantment(card)
    } else if card.has_type("Artifact") {
        read_artifact(card)
    } else if card.has_type("Land") {
        read_land(card)
    } else {
        return None;
    };
    spec.ok().map(|s| triggers_text(&s))
}

/// [`every_combat_ending`], over 32 seeds when a combatant flips a coin
/// (CR 705), so that each flip goes both ways; and what each permanent on
/// the board asks as it fights, dies or watches held to the player its
/// text has answer it, its controller as the combat began unless the text
/// names another (CR 608.2d).
fn combat_endings(state: &GameState, registry: &CardRegistry, world: &World, combat: &Combat) -> Result<Vec<GameState>, String> {
    let random = combat.0.iter().map(|(a, _)| *a).chain(combat.1.iter().map(|(b, _)| *b))
        .any(|id| world.permanents.get(&id).is_some_and(|m| m.combat.flips_to_destroy_what_it_damages));
    let (endings, asked) = questions_asked(|| if random {
        over_seeds(state, &registry, usize::MAX, |s| every_combat_ending(s, registry, combat))
    } else {
        every_combat_ending(state, registry, combat)
    });
    let sources: BTreeSet<ObjectId> = asked.iter().map(|q| q.source).collect();
    for source in sources {
        let Some(m) = world.permanents.get(&source) else { continue };
        let Some(text) = triggers_of(m) else { continue };
        if let Some(why) = wrong_chooser(&text, &[], world, m.controller, source, &asked) {
            return Err(format!("{}: {why}", m.name.as_deref().unwrap_or("a token")));
        }
    }
    endings
}

/// Every game a combat can end in: each damage assignment it asks for
/// answered every way, replayed from the start for each. One game is kept
/// of those that end alike as observed, so that what is held is the
/// endings and not the ways to them: a player with seven triggers to
/// order has 5,040 (Falkenrath Marauders attacking beside two Rakish
/// Heirs, each Heir triggering for each of the three Vampires), nearly
/// all of them one ending.
fn every_combat_ending(state: &GameState, registry: &CardRegistry, combat: &Combat) -> Result<Vec<GameState>, String> {
    scene_endings(state, registry, Scene::Combat(combat), true)
}

/// Every game `scene` can end in, played on from `state` with no cast:
/// each question answered every way, replayed from the start for each.
fn every_scene_ending(state: &GameState, registry: &CardRegistry, scene: Scene) -> Result<Vec<GameState>, String> {
    scene_endings(state, registry, scene, false)
}

/// [`every_scene_ending`]; with `distinct`, one game of those that end
/// alike as observed ([`observe`]), and as many ways played as it takes
/// short of [`WAYS`].
fn scene_endings(state: &GameState, registry: &CardRegistry, scene: Scene, distinct: bool) -> Result<Vec<GameState>, String> {
    /// The ways a scene's questions may be answered before it is given
    /// up: nine triggers of one player's to order are 362,880.
    const WAYS: usize = 400_000;
    let mut todo: Vec<Vec<Answer>> = vec![Vec::new()];
    let mut done = Vec::new();
    let mut seen: BTreeSet<Observed> = BTreeSet::new();
    let mut played = 0;
    while let Some(script) = todo.pop() {
        // A combat's divisions multiply (two blockers, a trampler of
        // thirteen, triggers to order), and so do piles: nine permanents
        // divided and a pile chosen are 1,024 ways.
        let room = 1100;
        if !distinct && done.len() + todo.len() > room {
            return Err(format!("more than {room} ways to answer"));
        }
        played += 1;
        if played + todo.len() > WAYS {
            return Err(format!("more than {WAYS} ways to answer"));
        }
        match play_from(state, registry, None, Vec::new(), None, scene, &script)? {
            Played::Done(s) => {
                if !distinct || seen.insert(observe(&s, registry)) {
                    done.push(*s);
                }
            }
            Played::Asks(options) => todo.extend(options.into_iter().map(|o| [script.clone(), vec![o]].concat())),
        }
    }
    Ok(done)
}

/// Each back face of a card the grammar reads, as a card of its own, for
/// what fights as it, its activated abilities numbered as
/// [`number_after_the_front`] says.
fn back_faces(cards: &[(Printed, Spec)]) -> Vec<(Printed, Spec)> {
    cards.iter()
        .filter_map(|(c, front)| {
            let back = c.back.as_ref()?;
            let mut spec = back_face_reads(back)?;
            number_after_the_front(front, &mut spec);
            Some(((**back).clone(), spec))
        })
        .collect()
}

/// A back face's activated abilities numbered apart from its front's: one
/// the front face prints too keeps the front's number, and any other comes
/// after every number the front uses. The ability on the stack is named by
/// its number alone and resolves as the ability activated, whichever face
/// is up by then (CR 113.7a, 712.6), so two faces' different abilities may
/// not share one (`card_data_invariants`,
/// `a_double_faced_cards_two_faces_never_give_different_abilities_one_index`):
/// Nightfall Predator's fight is 1, after Daybreak Ranger's 0, and Lord of
/// Lineage's "{T}: Create a 2/2 black Vampire" is Bloodline Keeper's 0.
fn number_after_the_front(front: &Spec, back: &mut Spec) {
    let mut next = front.mana.iter().map(ManaAbility::indices).sum::<usize>() + front.activated.len();
    for a in &mut back.activated {
        let shared = front.activated.iter().find(|f| Activated { index: f.index, ..a.clone() } == **f);
        if let Some(f) = shared {
            a.index = f.index;
        } else {
            a.index = next;
            next += 1;
        }
    }
}

/// The creatures the combat tests fight with: those the grammar reads whose
/// text is keywords, combat text and static abilities, a double-faced
/// card's faces both, its back face in `backs`.
fn fighters<'a>(cards: &'a [(Printed, Spec)], backs: &'a [(Printed, Spec)]) -> Vec<(&'a Printed, &'a Spec)> {
    cards.iter().chain(backs)
        .filter(|(c, s)| c.has_type("Creature") && s.etb.is_none() && s.dies.is_none() && s.watch.is_none() && s.activated.is_empty()
            && s.enters_with_a_counter_for_each.is_none() && !s.enters_with_x_counters && !s.may_enter_as_a_copy
            && s.mana.is_empty() && !s.pt_is_creatures_you_control && !s.pt_is_creature_cards
            && !s.enters_tapped && (c.power.is_some() || s.pt_is_cards_in_hand))
        .map(|(c, s)| (c, s))
        .collect()
}

/// One combat in an arena: `a` attacks, and `b`, if there is one, may
/// block it. The engine must offer `a` as an attacker exactly when it
/// lacks defender, and require it to attack exactly when its text says it
/// attacks each combat if able; let `b` block it alone exactly when
/// evasion, restrictions, protection and menace allow; and end the combat
/// every way the reference does and no other, with the defender declining
/// to block and, when it may, blocking. The number of combats compared,
/// and what disagrees.
fn fight(registry: &CardRegistry, state: &GameState, world: &World, a: ObjectId, b: Option<ObjectId>, name: &str) -> (usize, Vec<String>) {
    let mut failures = Vec::new();
    let am = &world.permanents[&a];
    let asked = combat_questions(state, registry, a);
    let may_attack = !has(am, Keyword::Defender) && !restricted(am, Restriction::CantAttack);
    if asked.eligible.contains(&a) != may_attack {
        failures.push(format!("{name}: offered as an attacker {}, and its text {} it", asked.eligible.contains(&a),
            if may_attack { "allows" } else { "forbids" }));
        return (0, failures);
    }
    if !may_attack {
        return (0, failures);
    }
    let must = restricted(am, Restriction::AttacksEachCombat);
    if asked.must_attack.contains(&a) != must {
        failures.push(format!("{name}: required to attack {}, and its text says {must}", asked.must_attack.contains(&a)));
        return (0, failures);
    }
    let mut combats = 0;
    let mut block = Vec::new();
    if let Some(b) = b {
        let bm = &world.permanents[&b];
        let Some((legal_blocks, min_blockers)) = asked.blocks else {
            failures.push(format!("{name}: no blockers were asked for"));
            return (0, failures);
        };
        let may = legal_blocks.get(&b).is_some_and(|v| v.contains(&a));
        if may != evasion_allows(am, bm) {
            failures.push(format!("{name}: it may block {may}, and the text says {}", evasion_allows(am, bm)));
            return (0, failures);
        }
        let needs = min_blockers.get(&a).copied();
        if needs != has(am, Keyword::Menace).then_some(2) {
            failures.push(format!("{name}: needs {needs:?} blockers, and menace says {:?}", has(am, Keyword::Menace).then_some(2)));
            return (0, failures);
        }
        // The defender may always decline to block: with the would-be
        // blocker standing by, unblocked damage and what it sets off
        // (Balefire Dragon's) reach the board as well.
        combats += 1;
        let want = combat_outcomes(world, a, &[], &Target::Player(P1));
        let endings = combat_endings(state, registry, world, &(vec![(a, Target::Player(P1))], Vec::new()));
        if let Some(why) = disagreement(&want, &endings, registry) {
            failures.push(format!("{name} declining to block: {why}"));
        }
        if !(may && needs.is_none()) {
            return (combats, failures);
        }
        block.push((b, a));
    }
    combats += 1;
    let want = combat_outcomes(world, a, b.filter(|_| !block.is_empty()).as_slice(), &Target::Player(P1));
    let endings = combat_endings(state, registry, world, &(vec![(a, Target::Player(P1))], block));
    if let Some(why) = disagreement(&want, &endings, registry) {
        failures.push(format!("{name}: {why}"));
    }
    (combats, failures)
}

/// One card with flashback cast from P0's graveyard on one board for its
/// flashback cost (CR 702.34a): offered at exactly the targets its text
/// allows, and resolving every way a cast from a hand would, but exiled
/// instead of put into the graveyard; `which` names the board in what it
/// reports. Disagreements are pushed onto `failures` and casts counted.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn check_flashback_on(card: &Printed, spec: &Spec, flashback: &ManaCost, which: &str, (mut state, mut world): (GameState, World),
    registry: &CardRegistry, cache: &BTreeMap<String, Printed>, failures: &mut Vec<String>, casts: &mut usize) {
    // A card of that name already in the graveyard is the one cast,
    // as the engine offers one cast for copies of an untargeted
    // spell; the reference has it on the stack, out of the graveyard.
    let there = world.yard.iter().find(|(_, m)| m.owner == P0 && m.name.as_deref() == Some(card.name.as_str())).map(|(id, _)| *id);
    let spell = match there {
        Some(id) => {
            world.yard.remove(&id);
            let at = world.graveyard[0].iter().position(|n| *n == card.name).expect("in the graveyard");
            world.graveyard[0].remove(at);
            id
        }
        None => card_in_graveyard(&mut state, &registry, &card.name, P0),
    };
    fund(&mut state, P0, flashback, 0);
    let name = format!("{} by flashback{which}", card.name);
    let expected = target_sets(spec, &world, P0);
    match offered_as(&state, &registry, spell, Some(flashback)) {
        Ok(sets) if sets == expected => {}
        Ok(sets) => {
            failures.push(format!("{name}: offers targets {sets:?}, the text allows {expected:?}"));
            return;
        }
        Err(why) => {
            failures.push(format!("{name}: {why}"));
            return;
        }
    }
    // With the opponent's spell on the stack, a sorcery's flashback
    // is not offered and an instant's is (CR 307.1, 304.1).
    let offered_now = !expected.is_empty();
    let (mut busy, mut busy_world) = (state.clone(), world.clone());
    if the_opponent_holds_a_spell_if_they_can(&mut busy, &mut busy_world, &registry, &cache) {
        let offered_busy = engine::legal_actions(&busy, &registry).castable_spells.iter().any(|c| c.object_id == spell && c.is_flashback);
        // An instant's is offered wherever it has its targets.
        if offered_busy != (card.has_type("Instant") && offered_now) {
            failures.push(format!("{name}: offered with a spell on the stack {offered_busy}, and it is {}an instant", if card.has_type("Instant") { "" } else { "not " }));
        }
    }
    let asks = engine::legal_actions(&state, &registry).castable_spells.iter()
        .any(|c| c.object_id == spell && c.is_flashback && matches!(c.target_spec, CastTargetSpec::ChosenAtCast));
    for targets in expected {
        *casts += 1;
        // An {X} in the flashback cost: every X from nothing to what
        // floats (CR 107.3a).
        let xs: Vec<World> = if flashback.symbols.contains(&ManaSymbol::X) {
            (0..=X_FLOAT).map(|x| World { x, pool: x_left(&world, x), ..world.clone() }).collect()
        } else {
            vec![world.clone()]
        };
        let want: Vec<World> = xs.iter().flat_map(|w| resolution_ways(spec, w, &targets, P0))
            .map(|way| {
                let mut after = resolve(spec, &way, &targets, P0, card, spell);
                let last = after.graveyard[0].pop();
                assert_eq!(last.as_deref(), Some(card.name.as_str()), "the spell went last into its graveyard");
                after.exile[0].push(card.name.clone());
                after
            })
            // And what its resolution set off on the board, each way.
            .flat_map(settle_triggers)
            .collect();
        let first = cast_for(spell, if asks { Vec::new() } else { targets.clone() }, Some(flashback));
        let (endings, asked) = questions_asked(|| if is_random(spec) {
            over_seeds(&state, &registry, distinct(&want), |s| every_ending_casting(s, &registry, spell, &targets, Some(first.clone())))
        } else {
            every_ending_casting(&state, &registry, spell, &targets, Some(first.clone()))
        });
        if let Some(why) = disagreement(&want, &endings, &registry)
            .or_else(|| wrong_chooser(spec, &targets, &world, P0, spell, &asked))
        {
            failures.push(format!("{name} at {targets:?}: {why}"));
        }
    }
}

/// Every instant and sorcery the grammar reads with flashback, cast from
/// its owner's graveyard for its flashback cost (CR 702.34a): offered at
/// exactly the targets the text allows, the card itself on the stack and
/// not among them (601.2a), and resolving every way a cast from a hand
/// would, but exiled instead of put into the graveyard; on the board and,
/// for a card that reads morbid, after a death.
#[test]
fn every_flashback_spell_does_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut casts = 0;
    let boards: [(&str, Build); 2] = [("", board), (" after a death", board_after_a_death)];
    for (card, spec) in cards.iter().filter(|(_, s)| s.flashback.is_some() && s.additional.is_none() && !s.slots.iter().any(|s| matches!(s, Slot::Spell(_)))) {
        let flashback = spec.flashback.as_ref().expect("filtered");
        for (which, build) in boards.iter().enumerate().filter(|(i, _)| *i == 0 || spec.reads_morbid()).map(|(_, b)| *b) {
            check_flashback_on(card, spec, flashback, which, build(&registry, &cache), &registry, &cache, &mut failures, &mut casts);
        }
    }
    assert!(casts > 0);
    assert!(failures.is_empty(), "{} of {casts} flashback casts disagree with their text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every permanent the grammar reads with a trigger on spells being cast,
/// on the board under the caster: the caster casts Think Twice from their
/// hand and again by flashback from their graveyard, and the Grizzly Bears
/// in their hand, and the opponent casts Giant Growth. A cast the text
/// names sets it off: the trigger goes
/// on the stack above the spell, resolves first every way it can, and the
/// spell after it (CR 601.2i, 603.3, 608.1). A cast it does not name, and
/// the opponent's, set off nothing, which the stack count sees.
#[test]
fn every_cast_watcher_sees_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let (twice, twice_spec) = (&cache["Think Twice"], read(&cache["Think Twice"]).expect("Think Twice reads"));
    let (growth, growth_spec) = (&cache["Giant Growth"], read(&cache["Giant Growth"]).expect("Giant Growth reads"));
    let (bears, bears_spec) = (&cache["Grizzly Bears"], read_creature(&cache["Grizzly Bears"]).expect("Grizzly Bears reads"));
    let mut failures = Vec::new();
    let mut casts = 0;
    for (card, spec) in cards.iter().filter(|(_, s)| s.on_cast.is_some()) {
        let watch = spec.on_cast.as_deref().expect("filtered");
        let names = |spell: &Printed, from_graveyard: bool| {
            (watch.kinds.is_empty() || watch.kinds.iter().any(|k| spell.types().0.iter().any(|t| t.to_lowercase() == *k)))
                && (!watch.from_graveyard || from_graveyard)
        };
        // The caster's own casts, from the hand and from the graveyard; and
        // with the watcher its controller's but the other player's card, as
        // after Olivia Voldaren took it: "whenever you cast" is its
        // controller (CR 109.5), and so is the trigger (603.3a).
        for (from_graveyard, borrowed) in [(false, false), (true, false), (false, true), (true, true)] {
            casts += 1;
            let (mut state, mut world) = board(&registry, &cache);
            let id = place_face(&mut state, &mut world, &registry, card, spec, P0);
            if borrowed {
                state.get_object_mut(id).expect("just placed").owner = P1;
                world.permanents.get_mut(&id).expect("just placed").owner = P1;
            }
            world.refresh();
            let (spell, flashback) = if from_graveyard {
                let spell = world.yard.iter().find(|(_, m)| m.owner == P0 && m.name.as_deref() == Some("Think Twice")).map(|(i, _)| *i).expect("on the board");
                world.yard.remove(&spell);
                let at = world.graveyard[0].iter().position(|n| n == "Think Twice").expect("in the graveyard");
                world.graveyard[0].remove(at);
                (spell, twice_spec.flashback.clone())
            } else {
                (spell_in_hand(&mut state, &registry, "Think Twice", P0), None)
            };
            fund(&mut state, P0, flashback.as_ref().unwrap_or(&mana_cost(&twice.mana_cost).expect("a cost")), 0);
            let mut w = world.clone();
            w.source = Some(id);
            let triggered = if names(twice, from_graveyard) { trigger_outcomes(&watch.trigger, &w, P0) } else { vec![w] };
            let want: Vec<World> = triggered.iter()
                .map(|w| {
                    let mut after = resolve(&twice_spec, w, &[], P0, twice, spell);
                    if from_graveyard {
                        let last = after.graveyard[0].pop().expect("the spell");
                        after.exile[0].push(last);
                    }
                    after
                })
                .collect();
            let (got, asked) = questions_asked(|| every_ending_casting(&state, &registry, spell, &[], Some(cast_for(spell, Vec::new(), flashback.as_ref()))));
            let what = format!("{} as its controller casts Think Twice{}{}", card.name, if from_graveyard { " by flashback" } else { "" },
                if borrowed { ", the watcher the other player's card" } else { "" });
            // The engine puts the spell on the stack as well.
            let mut from = state.clone();
            from.stack_puts += 1;
            if let Some(why) = disagreement(&want, &got, &registry).or_else(|| stack_disagreement(&want, &world, &from, &got))
                .or_else(|| wrong_chooser(&triggers_text(spec), &[], &world, P0, id, &asked))
            {
                failures.push(format!("{what}: {why}"));
            }
        }
        // A creature spell, from the hand.
        casts += 1;
        let (mut state, mut world) = board(&registry, &cache);
        let id = place_face(&mut state, &mut world, &registry, card, spec, P0);
        world.refresh();
        let spell = state.objects.values().find(|o| o.zone == Zone::Hand && o.owner == P0 && o.name == "Grizzly Bears").map(|o| o.id).expect("in the caster's hand");
        let at = world.hand[0].iter().position(|n| n == "Grizzly Bears").expect("in the reference's hand");
        world.hand[0].remove(at);
        fund(&mut state, P0, &mana_cost(&bears.mana_cost).expect("a cost"), 0);
        let mut w = world.clone();
        w.source = Some(id);
        let triggered = if names(bears, false) { trigger_outcomes(&watch.trigger, &w, P0) } else { vec![w] };
        let want: Vec<World> = triggered.iter().flat_map(|w| creature_outcomes(&bears_spec, w, P0, bears, spell)).collect();
        let (got, asked) = questions_asked(|| every_ending(&state, &registry, Some(spell)));
        let mut from = state.clone();
        from.stack_puts += 1;
        if let Some(why) = disagreement(&want, &got, &registry).or_else(|| stack_disagreement(&want, &world, &from, &got))
            .or_else(|| wrong_chooser(&triggers_text(spec), &[], &world, P0, id, &asked))
        {
            failures.push(format!("{} as its controller casts Grizzly Bears: {why}", card.name));
        }
        // The opponent's, cast in the game loop, which collects what a cast
        // sets off.
        casts += 1;
        let (mut state, mut world) = board(&registry, &cache);
        place_face(&mut state, &mut world, &registry, card, spec, P0);
        world.refresh();
        let spell = spell_in_hand(&mut state, &registry, "Giant Growth", P1);
        fund(&mut state, P1, &mana_cost(&growth.mana_cost).expect("a cost"), 0);
        state.priority_player = Some(P1);
        let kindercatch = world.permanents.iter().find(|(_, m)| m.name.as_deref() == Some("Kindercatch")).map(|(i, _)| *i).expect("on the board");
        let want = vec![resolve(&growth_spec, &world, &[Target::Object(kindercatch)], P1, growth, spell)];
        let got = every_ending_from(&state, &registry, None, Some(cast_action(spell, vec![Target::Object(kindercatch)])));
        let mut from = state.clone();
        from.stack_puts += 1;
        if let Some(why) = disagreement(&want, &got, &registry).or_else(|| stack_disagreement(&want, &world, &from, &got)) {
            failures.push(format!("{} as the opponent casts Giant Growth: {why}", card.name));
        }
    }
    assert!(casts > 0);
    assert!(failures.is_empty(), "{} of {casts} casts disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every permanent the grammar reads with a trigger on other creatures
/// entering, on the board under the caster, who casts the Grizzly Bears in
/// their hand and an Elite Inquisitor, a Human, and the opponent casts an
/// Elite Inquisitor too, in their own turn (CR 307.1). A creature its text
/// names entering under it sets
/// the trigger off, judged as the creature is on the battlefield (CR
/// 603.6a), and it resolves every way it can, a "may" with a cost taken
/// only if the mana floating pays it; any other sets off nothing, which the
/// stack count sees.
#[test]
fn every_enter_watcher_sees_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut casts = 0;
    for (card, spec) in cards.iter().filter(|(_, s)| s.on_enter.is_some()) {
        // And the Bears once more with the caster's mana sources all tapped
        // and nothing floating, so that a "may" with a cost cannot be paid;
        // and with the watcher its controller's but the other player's
        // card, as after Olivia Voldaren took it: "you control" is its
        // controller (CR 109.5), and so is the trigger (603.3a).
        let cases = [("Grizzly Bears", P0, false, false), ("Elite Inquisitor", P0, false, false), ("Elite Inquisitor", P1, false, false),
            ("Grizzly Bears", P0, true, false), ("Grizzly Bears", P0, false, true), ("Elite Inquisitor", P1, false, true)];
        for (creature, caster, broke, borrowed) in cases {
            check_enter_watcher_on(card, spec, (creature, caster, broke, borrowed), "", board(&registry, &cache), &registry, &cache, &mut failures, &mut casts);
        }
    }
    assert!(casts > 0);
    assert!(failures.is_empty(), "{} of {casts} casts disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// `cost` less `n` of its generic mana (CR 601.2f, 118.7a: a reduction
/// takes no coloured mana and leaves no less than none).
fn less_generic(cost: &ManaCost, n: u32) -> ManaCost {
    let mut left = n;
    let symbols = cost.symbols.iter()
        .filter_map(|s| match s {
            ManaSymbol::Generic(g) => {
                let take = left.min(*g);
                left -= take;
                (*g > take).then_some(ManaSymbol::Generic(g - take))
            }
            other => Some(other.clone()),
        })
        .collect();
    ManaCost::new(symbols)
}

/// Every permanent the grammar reads that makes its controller's creature
/// spells cost less ("Creature spells you cast cost {2} less to cast"),
/// on the caster's side with every mana source tapped: each of a few
/// creature cards is offered with exactly its cost less the reduction
/// floating, and not with one mana fewer; the opponent's, cast in their
/// own turn, cost what they print (CR 601.2f, 118.7a).
#[test]
fn every_cost_reduction_is_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut casts = 0;
    for (card, spec) in cards.iter().filter(|(_, s)| s.creature_spells_cost_less.is_some()) {
        let n = spec.creature_spells_cost_less.expect("filtered");
        for creature in ["Savannah Lions", "Grizzly Bears", "Kalonian Tusker", "Moon Heron", "Makeshift Mauler"] {
            for caster in [P0, P1] {
                let cost = mana_cost(&cache[creature].mana_cost).expect("a cost");
                let pays = if caster == P0 { less_generic(&cost, n) } else { cost.clone() };
                // Exactly that much, and one mana fewer when it is any.
                let short = (!pays.symbols.is_empty()).then(|| match pays.symbols.iter().position(|s| matches!(s, ManaSymbol::Generic(_))) {
                    Some(_) => less_generic(&pays, 1),
                    None => ManaCost::new(pays.symbols[1..].to_vec()),
                });
                for (floating, offered) in std::iter::once((pays.clone(), true)).chain(short.map(|s| (s, false))) {
                    casts += 1;
                    let (mut state, mut world) = board(&registry, &cache);
                    place_face(&mut state, &mut world, &registry, card, spec, P0);
                    for (id, m) in world.permanents.iter_mut().filter(|(_, m)| !m.is_creature()) {
                        m.tapped = true;
                        state.get_object_mut(*id).expect("on the battlefield").tapped = true;
                    }
                    // A copy already in that hand is the one offered: the
                    // engine offers one cast for copies of a spell.
                    let held = state.objects.values().find(|o| o.zone == Zone::Hand && o.owner == caster && o.name == creature).map(|o| o.id);
                    let spell = match held {
                        Some(id) => id,
                        None => spell_in_hand(&mut state, &registry, creature, caster),
                    };
                    fund(&mut state, caster, &floating, 0);
                    state.active_player = caster;
                    state.priority_player = Some(caster);
                    let got = engine::legal_actions(&state, &registry).castable_spells.iter().any(|c| c.object_id == spell);
                    if got != offered {
                        failures.push(format!("{} on player 0's side, player {} with {floating:?} floating: {creature} offered {got}, its cost {}",
                            card.name, caster.0, if offered { "paid" } else { "not paid" }));
                    }
                }
            }
        }
    }
    assert!(casts > 0);
    assert!(failures.is_empty(), "{} of {casts} casts disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every instant and sorcery the grammar reads that gives the caster's
/// creatures protection from creatures not of a subtype until end of turn
/// (Spare from Evil), cast and resolved, and the caster's Grizzly Bears
/// then attacking: the opponent's creatures offered to block it are
/// exactly those the reference lets block it, the ones of that subtype
/// (CR 702.16f); and without the spell, every one that may block at all.
#[test]
fn every_protection_until_end_of_turn_reaches_the_combat_after_it() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut combats = 0;
    for (card, spec) in cards.iter().filter(|(_, s)| s.effects.iter().any(|e| matches!(e, Effect::ProtectionFromNonUntilEndOfTurn { .. }))) {
        for cast in [false, true] {
            combats += 1;
            let (mut state, world) = board(&registry, &cache);
            let bears = world.permanents.iter().find(|(_, m)| m.controller == P0 && m.name.as_deref() == Some("Grizzly Bears")).map(|(id, _)| *id).expect("on the board");
            let (state, world) = if cast {
                let spell = spell_in_hand(&mut state, &registry, &card.name, P0);
                fund(&mut state, P0, &mana_cost(&card.mana_cost).expect("a cost"), 0);
                match cast_and_let_resolve(&state, &registry, spell, Vec::new()) {
                    Ok(after) => (after, resolve(spec, &world, &[], P0, card, spell)),
                    Err(why) => {
                        failures.push(format!("{}: {why}", card.name));
                        continue;
                    }
                }
            } else {
                (state, world)
            };
            let mut want: Vec<ObjectId> = world.permanents.iter()
                .filter(|(_, m)| m.controller == P1 && m.is_creature() && !m.tapped && evasion_allows(&world.permanents[&bears], m))
                .map(|(id, _)| *id)
                .collect();
            want.sort();
            let asked = combat_questions(&state, &registry, bears);
            let Some((legal, _)) = asked.blocks else {
                failures.push(format!("{}{}: no blockers asked for", if cast { "" } else { "without " }, card.name));
                continue;
            };
            let mut got: Vec<ObjectId> = legal.iter().filter(|(_, attackers)| attackers.contains(&bears)).map(|(b, _)| *b).collect();
            got.sort();
            if got != want {
                failures.push(format!("{}{}: Grizzly Bears may be blocked by {got:?}, the text allows {want:?}", if cast { "" } else { "without " }, card.name));
            }
        }
    }
    assert!(combats > 0);
    assert!(failures.is_empty(), "{} of {combats} combats disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every enchantment the grammar reads that bans a name chosen as it
/// enters (Nevermore), cast by the caster: the names it offers are every
/// nonland card's in the pool, by its front face, in order (CR 201.4a,
/// 614.12); with Grizzly Bears chosen, and mana for anything, neither
/// player may cast Grizzly Bears, and the caster may still cast Lightning
/// Bolt (101.2).
#[test]
fn every_name_ban_is_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut checked = 0;
    // "If a player wants to choose the name of the back face of a
    // double-faced card, the player may do so", by that face's own types
    // (CR 201.4d).
    let mut want_names: Vec<String> = registry.all_names().into_iter()
        .filter_map(|n| cache.get(n))
        .flat_map(|c| std::iter::once(c).chain(c.back.as_deref()))
        .filter(|face| !face.has_type("Land"))
        .map(|face| face.name.clone())
        .collect();
    want_names.sort();
    for (card, _) in cards.iter().filter(|(_, s)| s.bans_a_chosen_name) {
        checked += 1;
        let (mut state, _) = board(&registry, &cache);
        let spell = spell_in_hand(&mut state, &registry, &card.name, P0);
        fund(&mut state, P0, &mana_cost(&card.mana_cost).expect("a cost"), 0);
        let mut cast = Some(cast_action(spell, Vec::new()));
        let mut offered: Option<Vec<String>> = None;
        engine::run_game_loop(&mut state, &registry, |s: &GameState, _acting: PlayerId, legal: &engine::LegalActions| {
            if let Some(c) = cast.take() {
                return c;
            }
            if let Some(ResolutionChoiceKind::ChooseCardName { options, .. }) = &legal.resolution_prompt {
                offered = Some(options.clone());
                let at = options.iter().position(|n| n == "Grizzly Bears").unwrap_or(0);
                return Action::ResolveChoice { choice: ResolvedChoice::ChosenIndex(at, options[at].clone()) };
            }
            if s.stack.is_empty() { Action::AbandonGame } else { Action::PassPriority }
        });
        match &offered {
            Some(names) if *names == want_names => {}
            Some(names) => {
                let extra: Vec<&String> = names.iter().filter(|n| !want_names.contains(n)).collect();
                let missing: Vec<&String> = want_names.iter().filter(|n| !names.contains(n)).collect();
                failures.push(format!("{}: names offered beyond the pool's nonland cards {extra:?}, missing {missing:?}", card.name));
            }
            None => {
                failures.push(format!("{}: no name was asked for", card.name));
                continue;
            }
        }
        // Each player in their own main phase, with mana for anything.
        for (caster, name, castable) in [(P0, "Grizzly Bears", false), (P1, "Grizzly Bears", false), (P0, "Lightning Bolt", true)] {
            checked += 1;
            let mut s = state.clone();
            let held = s.objects.values().find(|o| o.zone == Zone::Hand && o.owner == caster && o.name == name).map(|o| o.id);
            let spell = match held {
                Some(id) => id,
                None => spell_in_hand(&mut s, &registry, name, caster),
            };
            fund(&mut s, caster, &mana_cost("{3}{W}{W}{W}{U}{U}{U}{B}{B}{B}{R}{R}{R}{G}{G}{G}").expect("a cost"), 0);
            s.active_player = caster;
            s.priority_player = Some(caster);
            let got = engine::legal_actions(&s, &registry).castable_spells.iter().any(|c| c.object_id == spell);
            if got != castable {
                failures.push(format!("{} naming Grizzly Bears: player {} may cast {name} {got}, the text says {castable}", card.name, caster.0));
            }
        }
    }
    assert!(checked > 0);
    assert!(failures.is_empty(), "{} of {checked} checks disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every spell the grammar reads that gives the instant and sorcery cards
/// in its caster's graveyard flashback for their mana cost (Past in
/// Flames), cast from hand with Lightning Bolt beside Think Twice in the
/// caster's graveyard and mana for anything: before it, Think Twice is
/// offered by its own flashback alone and Bolt not at all; after it, each
/// also for its mana cost, and Past in Flames itself, in the graveyard
/// once it resolves, by its own flashback alone (CR 702.34a, 611.2c).
#[test]
fn every_flashback_grant_is_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut checked = 0;
    let flashback_costs = |state: &GameState, id: ObjectId| -> Vec<ManaCost> {
        let mut costs: Vec<ManaCost> = engine::legal_actions(state, &registry).castable_spells.into_iter()
            .filter(|c| c.object_id == id && c.is_flashback)
            .filter_map(|c| c.alternative_cost)
            .collect();
        costs.sort_by_key(|c| format!("{c:?}"));
        costs.dedup();
        costs
    };
    let sorted = |mut v: Vec<ManaCost>| { v.sort_by_key(|c| format!("{c:?}")); v };
    for (card, spec) in cards.iter().filter(|(_, s)| s.grants_flashback_to_your_graveyard) {
        let (mut state, world) = board(&registry, &cache);
        let bolt = card_in_graveyard(&mut state, &registry, "Lightning Bolt", P0);
        let twice = *world.yard.iter().find(|(_, m)| m.owner == P0 && m.name.as_deref() == Some("Think Twice")).expect("in the graveyard").0;
        let spell = spell_in_hand(&mut state, &registry, &card.name, P0);
        let plenty = mana_cost("{3}{W}{W}{W}{U}{U}{U}{B}{B}{B}{R}{R}{R}{G}{G}{G}").expect("a cost");
        let own = |name: &str| read(&cache[name]).ok().and_then(|s| s.flashback);
        let printed = |name: &str| mana_cost(&cache[name].mana_cost).expect("a cost");
        let mut before = state.clone();
        fund(&mut before, P0, &plenty, 0);
        for (id, name, want) in [(twice, "Think Twice", own("Think Twice").into_iter().collect::<Vec<_>>()), (bolt, "Lightning Bolt", Vec::new())] {
            checked += 1;
            let got = flashback_costs(&before, id);
            if got != sorted(want.clone()) {
                failures.push(format!("before {}: {name} offered by flashback for {got:?}, its text gives {want:?}", card.name));
            }
        }
        fund(&mut state, P0, &mana_cost(&card.mana_cost).expect("a cost"), 0);
        let after = match cast_and_let_resolve(&state, &registry, spell, Vec::new()) {
            Ok(after) => after,
            Err(why) => {
                failures.push(format!("{}: {why}", card.name));
                continue;
            }
        };
        let mut after = after;
        fund(&mut after, P0, &plenty, 0);
        for (id, name, want) in [
            (twice, "Think Twice", [own("Think Twice").into_iter().collect::<Vec<_>>(), vec![printed("Think Twice")]].concat()),
            (bolt, "Lightning Bolt", vec![printed("Lightning Bolt")]),
            (spell, card.name.as_str(), spec.flashback.clone().into_iter().collect()),
        ] {
            checked += 1;
            let got = flashback_costs(&after, id);
            if got != sorted(want.clone()) {
                failures.push(format!("after {}: {name} offered by flashback for {got:?}, the text gives {want:?}", card.name));
            }
        }
    }
    // A creature whose enters trigger gives one target card flashback
    // (Snapcaster Mage): offered the caster's instant and sorcery cards,
    // and the one chosen, Lightning Bolt, gains it alone.
    for (card, _) in cards.iter().filter(|(_, s)| s.etb.as_ref().is_some_and(|t| t.spec.effects.iter().any(|e| matches!(e, Effect::GrantFlashback { .. })))) {
        checked += 1;
        let (mut state, world) = board(&registry, &cache);
        let bolt = card_in_graveyard(&mut state, &registry, "Lightning Bolt", P0);
        let twice = *world.yard.iter().find(|(_, m)| m.owner == P0 && m.name.as_deref() == Some("Think Twice")).expect("in the graveyard").0;
        let spell = spell_in_hand(&mut state, &registry, &card.name, P0);
        fund(&mut state, P0, &mana_cost(&card.mana_cost).expect("a cost"), 0);
        let mut cast = Some(cast_action(spell, Vec::new()));
        let mut offered: Option<Vec<Target>> = None;
        engine::run_game_loop(&mut state, &registry, |s: &GameState, _acting: PlayerId, legal: &engine::LegalActions| {
            if let Some(c) = cast.take() {
                return c;
            }
            if let Some(ResolutionChoiceKind::ChooseTarget { options, .. }) = &legal.resolution_prompt {
                offered = Some(options.clone());
                return Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(Target::Object(bolt))) };
            }
            if s.stack.is_empty() { Action::AbandonGame } else { Action::PassPriority }
        });
        let mut want_offered = vec![Target::Object(bolt), Target::Object(twice)];
        want_offered.sort_by_key(target_key);
        let mut got_offered = offered.clone().unwrap_or_default();
        got_offered.sort_by_key(target_key);
        if got_offered != want_offered {
            failures.push(format!("{}: its trigger offered {offered:?}, the text allows {want_offered:?}", card.name));
            continue;
        }
        fund(&mut state, P0, &mana_cost("{3}{W}{W}{W}{U}{U}{U}{B}{B}{B}{R}{R}{R}{G}{G}{G}").expect("a cost"), 0);
        let own = read(&cache["Think Twice"]).ok().and_then(|s| s.flashback);
        for (id, name, want) in [(bolt, "Lightning Bolt", vec![mana_cost("{R}").expect("a cost")]), (twice, "Think Twice", own.into_iter().collect())] {
            checked += 1;
            let got = flashback_costs(&state, id);
            if got != sorted(want.clone()) {
                failures.push(format!("after {} targeting Lightning Bolt: {name} offered by flashback for {got:?}, the text gives {want:?}", card.name));
            }
        }
    }
    assert!(checked > 0);
    assert!(failures.is_empty(), "{} of {checked} checks disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every permanent the grammar reads that lets its controller cast
/// creature spells of a subtype for {0} rather than their mana cost
/// (Rooftop Storm's Zombies), on the caster's side with every mana source
/// tapped and nothing floating: each of a few creature cards of that
/// subtype is offered for no mana, and a few others are not offered at
/// all; and the opponent's, cast in their own turn, are not (CR 118.9,
/// 601.2b).
#[test]
fn every_alternative_cost_is_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut casts = 0;
    for (card, spec) in cards.iter().filter(|(_, s)| s.zero_instead_for.is_some()) {
        let subtype = spec.zero_instead_for.as_deref().expect("filtered");
        for creature in ["Walking Corpse", "Rotting Fensnake", "Armored Skaab", "Grizzly Bears", "Moon Heron"] {
            for caster in [P0, P1] {
                casts += 1;
                let (mut state, mut world) = board(&registry, &cache);
                place_face(&mut state, &mut world, &registry, card, spec, P0);
                for (id, m) in world.permanents.iter_mut().filter(|(_, m)| !m.is_creature()) {
                    m.tapped = true;
                    state.get_object_mut(*id).expect("on the battlefield").tapped = true;
                }
                let held = state.objects.values().find(|o| o.zone == Zone::Hand && o.owner == caster && o.name == creature).map(|o| o.id);
                let spell = match held {
                    Some(id) => id,
                    None => spell_in_hand(&mut state, &registry, creature, caster),
                };
                state.active_player = caster;
                state.priority_player = Some(caster);
                let free = caster == P0 && cache[creature].types().1.iter().any(|t| t == subtype);
                let rows: Vec<Option<ManaCost>> = engine::legal_actions(&state, &registry).castable_spells.into_iter()
                    .filter(|c| c.object_id == spell)
                    .map(|c| c.alternative_cost)
                    .collect();
                let want = if free { vec![Some(ManaCost::free())] } else { Vec::new() };
                if rows != want {
                    failures.push(format!("{} on player 0's side, player {} with nothing floating: {creature} offered as {rows:?}, the text allows {want:?}", card.name, caster.0));
                }
            }
        }
    }
    assert!(casts > 0);
    assert!(failures.is_empty(), "{} of {casts} casts disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every permanent the grammar reads that stops artifacts' activated
/// abilities ("Activated abilities of artifacts can't be activated"), on
/// either side: each artifact the grammar reads with an activated or mana
/// ability, its controller's with mana for anything, offers no activation
/// with it there and some without (CR 602.5, 605.1a); and the caster's
/// Sol Ring pays for nothing, Grizzly Bears castable on {G} floating
/// without it and not with it.
#[test]
fn every_artifact_prohibition_is_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut checked = 0;
    let activations = |state: &GameState, id: ObjectId| engine::legal_actions(state, &registry).actions.iter()
        .filter(|a| matches!(a, Action::ActivateAbility { object_id, .. } | Action::ActivateManaAbility { object_id, .. } if *object_id == id))
        .count();
    for (card, spec) in cards.iter().filter(|(_, s)| s.statics.contains(&Static::ArtifactAbilitiesCantBeActivated)) {
        for side in [None, Some(P0), Some(P1)] {
            for (artifact, aspec) in cards.iter().filter(|(c, s)| c.has_type("Artifact") && (!s.activated.is_empty() || !s.mana.is_empty())) {
                checked += 1;
                let (mut state, mut world) = board(&registry, &cache);
                if let Some(side) = side {
                    place_face(&mut state, &mut world, &registry, card, spec, side);
                }
                // A copy already on the board is the one offered: the
                // engine lists one mana ability for copies of a card.
                let held = state.objects.values().find(|o| o.zone == Zone::Battlefield && o.controller == P0 && o.name == artifact.name).map(|o| o.id);
                let id = match held {
                    Some(id) => id,
                    None => place_face(&mut state, &mut world, &registry, artifact, aspec, P0),
                };
                fund(&mut state, P0, &mana_cost("{3}{W}{W}{W}{U}{U}{U}{B}{B}{B}{R}{R}{R}{G}{G}{G}").expect("a cost"), 0);
                let offered = activations(&state, id);
                if side.is_some() && offered > 0 {
                    failures.push(format!("{} for player {}: {} offers {offered} activations", card.name, side.map_or(0, |p| p.0), artifact.name));
                } else if side.is_none() && offered == 0 {
                    failures.push(format!("{} offers no activation without {}", artifact.name, card.name));
                }
            }
            // The caster's Sol Ring, the Plains tapped: Grizzly Bears on {G}.
            checked += 1;
            let (mut state, mut world) = board(&registry, &cache);
            if let Some(side) = side {
                place_face(&mut state, &mut world, &registry, card, spec, side);
            }
            for o in state.objects.values_mut().filter(|o| o.zone == Zone::Battlefield && o.name == "Plains") {
                o.tapped = true;
            }
            fund(&mut state, P0, &mana_cost("{G}").expect("a cost"), 0);
            let bears = state.objects.values().find(|o| o.zone == Zone::Hand && o.owner == P0 && o.name == "Grizzly Bears").expect("in hand").id;
            let castable = engine::legal_actions(&state, &registry).castable_spells.iter().any(|c| c.object_id == bears);
            if castable != side.is_none() {
                failures.push(format!("{}: Grizzly Bears castable {castable} on {{G}} and Sol Ring", side.map_or(format!("without {}", card.name), |p| format!("{} for player {}", card.name, p.0))));
            }
        }
    }
    assert!(checked > 0);
    assert!(failures.is_empty(), "{} of {checked} boards disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every permanent the grammar reads that doubles the tokens its
/// controller's effects make (Parallel Lives), on either side: each
/// instant and sorcery the grammar reads that makes tokens, targets
/// nothing and asks nothing, cast and resolved as its text says, twice as
/// many tokens with the permanent on the caster's side and as many as it
/// says on the opponent's (CR 614.1a, 111.2).
#[test]
fn every_token_doubling_is_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut casts = 0;
    let makes_tokens = |(c, s): &&(Printed, Spec)| (c.has_type("Instant") || c.has_type("Sorcery")) && s.slots.is_empty()
        && s.additional.is_none() && !asks_as_it_resolves(s) && !s.cheaper_per_creature
        && !mana_cost(&c.mana_cost).is_some_and(|m| m.symbols.contains(&ManaSymbol::X))
        && s.effects.iter().any(|e| matches!(e, Effect::Tokens { .. }));
    for (card, spec) in cards.iter().filter(|(_, s)| s.statics.contains(&Static::DoublesYourTokens)) {
        for side in [P0, P1] {
            for (spell_card, spell_spec) in cards.iter().filter(makes_tokens) {
                casts += 1;
                let (mut state, mut world) = board(&registry, &cache);
                place_face(&mut state, &mut world, &registry, card, spec, side);
                world.refresh();
                let held = state.objects.values().find(|o| o.zone == Zone::Hand && o.owner == P0 && o.name == spell_card.name).map(|o| o.id);
                let spell = match held {
                    Some(id) => id,
                    None => spell_in_hand(&mut state, &registry, &spell_card.name, P0),
                };
                fund(&mut state, P0, &mana_cost(&spell_card.mana_cost).expect("a cost"), 0);
                let want = resolve(spell_spec, &world, &[], P0, spell_card, spell).observed();
                let at = format!("{} for player {}: {}", card.name, side.0, spell_card.name);
                match cast_and_let_resolve(&state, &registry, spell, Vec::new()) {
                    Ok(after) if observe(&after, &registry) == want => {}
                    Ok(after) => failures.push(format!("{at}:\n      {}", differences(&observe(&after, &registry), &want))),
                    Err(why) => failures.push(format!("{at}: {why}")),
                }
            }
        }
    }
    assert!(casts > 0);
    assert!(failures.is_empty(), "{} of {casts} casts disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every creature the grammar reads whose text prevents the damage dealt
/// to it and removes a +1/+1 counter instead (Unbreathing Horde), with two
/// counters and with one: Lightning Bolt cast at it leaves it with one
/// fewer and no damage, the last leaving a 0/0 to die (CR 615.1, 704.5f);
/// and Brimstone Volley's 3 at it likewise.
#[test]
fn every_damage_replacement_is_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut casts = 0;
    for (card, spec) in cards.iter().filter(|(_, s)| s.statics.contains(&Static::DamageRemovesACounterInstead)) {
        for (bolt, counters) in [("Lightning Bolt", 2), ("Lightning Bolt", 1), ("Brimstone Volley", 2)] {
            casts += 1;
            let (bolt_card, bolt_spec) = (&cache[bolt], read(&cache[bolt]).expect("reads"));
            let (mut state, mut world) = board(&registry, &cache);
            let id = place_face(&mut state, &mut world, &registry, card, spec, P0);
            state.get_object_mut(id).expect("just placed").counters.insert(CounterType::PlusOnePlusOne, counters);
            let m = world.permanents.get_mut(&id).expect("just placed");
            change(m, counters as i32, counters as i32);
            m.counters.0 = counters;
            world.refresh();
            let spell = spell_in_hand(&mut state, &registry, bolt, P0);
            fund(&mut state, P0, &mana_cost(&bolt_card.mana_cost).expect("a cost"), 0);
            let want = resolve(&bolt_spec, &world, &[Target::Object(id)], P0, bolt_card, spell).observed();
            match cast_and_let_resolve(&state, &registry, spell, vec![Target::Object(id)]) {
                Ok(after) if observe(&after, &registry) == want => {}
                Ok(after) => failures.push(format!("{bolt} at {} with {counters} counters:\n      {}", card.name, differences(&observe(&after, &registry), &want))),
                Err(why) => failures.push(format!("{bolt} at {} with {counters} counters: {why}", card.name)),
            }
        }
    }
    assert!(casts > 0);
    assert!(failures.is_empty(), "{} of {casts} casts disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every creature the grammar reads that has its controller's creatures
/// enter as a copy of it (Essence of the Wild): on the caster's side,
/// Grizzly Bears and Elite Inquisitor each enter as a copy of it, name and
/// all; on the opponent's side, or nowhere, as themselves (CR 614.1d,
/// 707.2).
#[test]
fn every_enter_as_a_copy_is_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut casts = 0;
    for (card, spec) in cards.iter().filter(|(_, s)| s.statics.contains(&Static::CreaturesYouControlEnterAsACopy)) {
        for (creature, side) in [("Grizzly Bears", Some(P0)), ("Elite Inquisitor", Some(P0)), ("Grizzly Bears", Some(P1)), ("Grizzly Bears", None)] {
            casts += 1;
            let (printed, creature_spec) = (&cache[creature], read_creature(&cache[creature]).expect("reads"));
            let (mut state, mut world) = board(&registry, &cache);
            if let Some(side) = side {
                place_face(&mut state, &mut world, &registry, card, spec, side);
                world.refresh();
            }
            let held = state.objects.values().find(|o| o.zone == Zone::Hand && o.owner == P0 && o.name == creature).map(|o| o.id);
            let spell = match held {
                Some(id) => {
                    let at = world.hand[0].iter().position(|h| h == creature).expect("in the reference's hand");
                    world.hand[0].remove(at);
                    id
                }
                None => spell_in_hand(&mut state, &registry, creature, P0),
            };
            fund(&mut state, P0, &mana_cost(&printed.mana_cost).expect("a cost"), 0);
            let want = creature_outcomes(&creature_spec, &world, P0, printed, spell);
            let got = every_ending_from(&state, &registry, Some(spell), Some(cast_action(spell, Vec::new())));
            if let Some(why) = disagreement(&want, &got, &registry) {
                failures.push(format!("{} {}, {creature} cast: {why}", card.name, side.map_or("nowhere".to_string(), |p| format!("player {}'s", p.0))));
            }
        }
    }
    assert!(casts > 0);
    assert!(failures.is_empty(), "{} of {casts} casts disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every spell the grammar reads that gives a creature hexproof until end
/// of turn (Ranger's Guile), cast on the caster's Grizzly Bears: then each
/// instant the grammar reads that targets a permanent, in the opponent's
/// hand with its cost floating and priority theirs, is offered exactly the
/// targets its text allows, the Bears not among them (CR 702.11b), and in
/// the caster's own hand the Bears still among them.
#[test]
fn every_hexproof_granted_keeps_the_opponents_spells_off() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let grants = |s: &Spec| s.effects.iter().any(|e| matches!(e, Effect::Pump { gains, .. } if gains.contains(&Keyword::Hexproof)));
    let instants: Vec<&(Printed, Spec)> = cards.iter()
        .filter(|(c, s)| c.has_type("Instant") && s.additional.is_none() && s.flashback.is_none() && s.modes.is_empty()
            && matches!(s.slots.first(), Some(Slot::Permanent(_))) && s.slots.len() == 1)
        .collect();
    let mut failures = Vec::new();
    let mut checked = 0;
    for (card, spec) in cards.iter().filter(|(c, s)| (c.has_type("Instant") || c.has_type("Sorcery")) && grants(s)) {
        let (mut state, world) = board(&registry, &cache);
        let bears = world.permanents.iter()
            .find(|(_, m)| m.name.as_deref() == Some("Grizzly Bears") && m.controller == P0)
            .map(|(id, _)| *id)
            .expect("on the board");
        let spell = spell_in_hand(&mut state, &registry, &card.name, P0);
        fund(&mut state, P0, &mana_cost(&card.mana_cost).expect("a cost"), 0);
        let targets = vec![Target::Object(bears)];
        let after_world = resolve(spec, &world, &targets, P0, card, spell);
        let Ok(endings) = every_ending_from(&state, &registry, Some(spell), Some(cast_action(spell, targets))) else {
            failures.push(format!("{}: did not resolve", card.name));
            continue;
        };
        let [after] = &endings[..] else {
            failures.push(format!("{}: {} endings, not one", card.name, endings.len()));
            continue;
        };
        for (instant, ispec) in &instants {
            for caster in [P1, P0] {
                checked += 1;
                let mut s = after.clone();
                let id = spell_in_hand(&mut s, &registry, &instant.name, caster);
                fund(&mut s, caster, &mana_cost(&instant.mana_cost).expect("a cost"), 0);
                s.priority_player = Some(caster);
                let expected = target_sets(ispec, &after_world, caster);
                match offered(&s, &registry, id) {
                    Ok(got) if got == expected => {}
                    Ok(got) => failures.push(format!("{} after {}, cast by player {}: offers {got:?}, the text allows {expected:?}", instant.name, card.name, caster.0)),
                    Err(why) => failures.push(format!("{} after {}, cast by player {}: {why}", instant.name, card.name, caster.0)),
                }
            }
        }
    }
    assert!(checked > 0);
    assert!(failures.is_empty(), "{} of {checked} casts disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every artifact the grammar reads that returns every creature card of
/// every graveyard (Grimoire of the Dead), with three study counters and an
/// Evil Twin card in its controller's graveyard beside the board's: the
/// Twin enters with the rest as itself, a 0/0 that dies, or as a copy of a
/// creature already on the battlefield, never one returning with it (CR
/// 614.12a, 707.5, and Evil Twin's ruling), and is a black Zombie whichever
/// it is, as every card returned is.
#[test]
fn every_return_of_a_card_that_chooses_what_it_enters_as_is_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut checked = 0;
    for (card, spec) in cards.iter().filter(|(_, s)| s.activated.iter().any(|a| a.spec.effects.contains(&Effect::ReturnAllCreatureCardsAsBlackZombies))) {
        checked += 1;
        let ability = spec.activated.iter().find(|a| a.spec.effects.contains(&Effect::ReturnAllCreatureCardsAsBlackZombies)).expect("just found");
        let (mut state, mut world) = board(&registry, &cache);
        let id = place_face(&mut state, &mut world, &registry, card, spec, P0);
        if let Some((kind, n)) = &ability.remove_named {
            state.get_object_mut(id).expect("just placed").counters.insert(counter_named(kind), *n);
            world.permanents.get_mut(&id).expect("just placed").named_counters.insert(kind.clone(), *n);
        }
        let twin = card_in_graveyard(&mut state, &registry, "Evil Twin", P0);
        world.yard.insert(twin, Model::printed(&cache["Evil Twin"], P0));
        world.graveyard[0].push("Evil Twin".to_string());
        world.refresh();
        fund(&mut state, P0, &ability.mana, 0);
        let Some(act) = engine::legal_actions(&state, &registry).actions.into_iter()
            .find(|a| matches!(a, Action::ActivateAbility { object_id, ability_index, .. } if *object_id == id && *ability_index == ability.index))
        else {
            failures.push(format!("{}: its ability is not offered", card.name));
            continue;
        };
        let mut paid = world.clone();
        assert!(ability.tap && ability.sacrifice_self, "the costs this test pays");
        paid.leave(id, Dest::Graveyard);
        paid.source = Some(id);
        let want: Vec<World> = resolution_ways(&ability.spec, &paid, &[], P0).into_iter()
            .map(|w| {
                let mut after = apply(&ability.spec, &w, &[], P0);
                after.state_based_actions();
                after
            })
            .collect();
        let got = every_ending_from(&state, &registry, None, Some(act));
        if let Some(why) = disagreement(&want, &got, &registry) {
            failures.push(format!("{} returning an Evil Twin: {why}", card.name));
        }
    }
    assert!(checked > 0);
    assert!(failures.is_empty(), "{} of {checked} returns disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every creature the grammar reads whose ability shuffles it into its
/// owner's library and reveals until a card of its name (Mirror-Mad
/// Phantasm), on the board with two cards left in that library: activated
/// with its cost floating, it is shuffled in (CR 701.24a), the cards above
/// it revealed and put into its owner's graveyard, and it put onto the
/// battlefield, a new object (400.7). Over 32 shuffles the engine lands it
/// at each of the three places, and no ending but those the text allows.
#[test]
fn every_shuffle_and_reveal_is_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut checked = 0;
    let reveals = |a: &Activated| a.spec.effects.contains(&Effect::ShuffleIntoLibraryRevealUntilNamed);
    for (card, spec) in cards.iter().filter(|(_, s)| s.activated.iter().any(reveals)) {
        checked += 1;
        let ability = spec.activated.iter().find(|a| reveals(a)).expect("just found");
        let (mut state, mut world) = board(&registry, &cache);
        let kept = 2;
        let order = state.players[0].library_order.clone();
        for gone in &order[kept..] {
            state.cease_to_exist(*gone);
        }
        world.library[0].truncate(kept);
        let id = place_face(&mut state, &mut world, &registry, card, spec, P0);
        world.refresh();
        fund(&mut state, P0, &ability.mana, 0);
        let Some(act) = engine::legal_actions(&state, &registry).actions.into_iter()
            .find(|a| matches!(a, Action::ActivateAbility { object_id, ability_index, .. } if *object_id == id && *ability_index == ability.index))
        else {
            failures.push(format!("{}: its ability is not offered with {:?} floating", card.name, ability.mana));
            continue;
        };
        let library = world.library[0].clone();
        let want: Vec<World> = (0..1u32 << library.len())
            .map(|above| {
                let mut w = world.clone();
                let (revealed, left): (Vec<(usize, String)>, Vec<(usize, String)>) = library.iter().cloned().enumerate()
                    .partition(|(i, _)| above & (1 << i) != 0);
                w.graveyard[0].extend(revealed.into_iter().map(|(_, n)| n));
                w.library[0] = left.into_iter().map(|(_, n)| n).collect();
                w.shuffled[0] = true;
                w.permanents.insert(id, model_of(spec, card, P0));
                w.state_based_actions();
                w
            })
            .collect();
        let got = over_seeds(&state, &registry, distinct(&want), |s| every_ending_from(s, &registry, None, Some(act.clone())));
        if let Some(why) = disagreement(&want, &got, &registry) {
            failures.push(format!("{}: {why}", card.name));
        }
    }
    assert!(checked > 0);
    assert!(failures.is_empty(), "{} of {checked} reveals disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every creature the grammar reads whose death searches its controller's
/// library for a Curse (Bitterheart Witch), on the board with a Curse of
/// Death's Hold and a Curse of the Pierced Heart in that library: it dies,
/// the trigger targets either player (CR 603.3d), and taking the "may",
/// each Curse is found or none (701.23b) and put onto the battlefield
/// attached to that player, the library shuffled either way; declined,
/// nothing is searched or shuffled. Each "may" taken, each declined, and
/// every way. Death's Hold shrinks the creatures of the player it curses as
/// it arrives (611.3b), the state-based actions after.
#[test]
fn every_search_for_a_curse_is_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut deaths = 0;
    let searches = |s: &Spec| s.dies.as_ref().is_some_and(|t| t.spec.effects.iter().any(|e| matches!(e, Effect::SearchForCurseAttachedTo { .. })));
    for (card, spec) in cards.iter().filter(|(_, s)| searches(s)) {
        for may in [None, Some(true), Some(false)] {
            deaths += 1;
            let (mut state, mut world) = board(&registry, &cache);
            for curse in ["Curse of Death's Hold", "Curse of the Pierced Heart"] {
                stock_library_with(&mut state, &registry, P0, curse, 1);
                world.library[0].push(curse.to_string());
            }
            let id = place_face(&mut state, &mut world, &registry, card, spec, P0);
            world.source = Some(id);
            world.refresh();
            let lethal = state.effective_toughness(id, &registry).expect("a creature").max(1);
            state.get_object_mut(id).expect("on the battlefield").damage_marked = u32::try_from(lethal).expect("positive");
            let want = death_outcomes(&world, &[id], may);
            let got = every_ending_choosing(&state, &registry, None, None, may);
            if let Some(why) = disagreement(&want, &got, &registry) {
                let policy = match may { None => "", Some(true) => ", taking the \"may\"", Some(false) => ", declining the \"may\"" };
                failures.push(format!("{} dying{policy}: {why}", card.name));
            }
        }
    }
    assert!(deaths > 0);
    assert!(failures.is_empty(), "{} of {deaths} deaths disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every creature the grammar reads whose attack trigger has a target
/// (Grimgrin's "destroy target creature defending player controls, then
/// put a +1/+1 counter on this creature"): it attacks, unblocked, into a
/// defender with no creatures, with a Grizzly Bears, with a Bears and a
/// Walking Corpse, and with an Invisible Stalker, which hexproof keeps from
/// being targeted (CR 702.11b). With a target, each is chosen in turn and
/// the ability resolves before blockers are declared (508.2, 509.1); with
/// none, the ability is removed and does nothing, its counter included
/// (603.3d).
#[test]
fn every_attack_trigger_with_a_target_is_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let read = |name: &str| (&cache[name], read_creature(&cache[name]).expect("reads"));
    let (bears, corpse, stalker) = (read("Grizzly Bears"), read("Walking Corpse"), read("Invisible Stalker"));
    let mut failures = Vec::new();
    let mut combats = 0;
    for (card, spec) in cards.iter().filter(|(_, s)| s.combat.on_attack.is_some()) {
        let defenders: [(Option<(&Printed, &Spec)>, Option<(&Printed, &Spec)>, &str); 4] = [
            (None, None, "no creature"),
            (Some((bears.0, &bears.1)), None, "a Grizzly Bears"),
            (Some((bears.0, &bears.1)), Some((corpse.0, &corpse.1)), "a Grizzly Bears and a Walking Corpse"),
            (Some((stalker.0, &stalker.1)), None, "an Invisible Stalker"),
        ];
        for (first, second, which) in defenders {
            combats += 1;
            let (state, world, a, _, _) = arena_with(&registry, (card, spec), first, second.map(|c| (c, P1)));
            let want = combat_outcomes(&world, a, &[], &Target::Player(P1));
            let endings = combat_endings(&state, &registry, &world, &(vec![(a, Target::Player(P1))], Vec::new()));
            if let Some(why) = disagreement(&want, &endings, &registry) {
                failures.push(format!("{} attacking a defender with {which}: {why}", card.name));
            }
        }
    }
    assert!(combats > 0);
    assert!(failures.is_empty(), "{} of {combats} combats disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every enchantment the grammar reads that watches creatures die (Gutter
/// Grime), on the board under the caster beside a 1/1 Spirit token of
/// theirs: each creature on the board dies, and each two at once, by
/// lethal damage, and the triggers its text names for those deaths, as each
/// last existed (CR 603.10a), resolve each way they can; a "nontoken"
/// leaves the token out, and "you control" the opponent's (603.2). Gutter
/// Grime's Oozes are each as big as its slime counters, however many die.
#[test]
fn every_death_watching_enchantment_is_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut deaths = 0;
    for (card, spec) in cards.iter().filter(|(c, s)| c.has_type("Enchantment") && s.watch.is_some()) {
        let (mut state, mut world) = board(&registry, &cache);
        let id = place_face(&mut state, &mut world, &registry, card, spec, P0);
        let [spirit] = state.create_tokens_with_subtypes(1, "", P0, 1, 1, vec![Color::White], vec![CardType::Creature], vec![], vec!["Spirit".into()], &registry)[..]
            else { panic!("one token") };
        state.trigger_event_index = state.events.len();
        world.permanents.insert(spirit, creature_token((1, 1), &[Color::White], &["Spirit".to_string()], &[], P0));
        world.source = Some(id);
        world.refresh();
        let creatures: Vec<ObjectId> = world.permanents.iter().filter(|(_, m)| m.is_creature()).map(|(c, _)| *c).collect();
        let mut who: Vec<Vec<ObjectId>> = creatures.iter().map(|c| vec![*c]).collect();
        for (i, x) in creatures.iter().enumerate() {
            who.extend(creatures[i + 1..].iter().map(|y| vec![*x, *y]));
        }
        for rs in who {
            deaths += 1;
            let mut dying = state.clone();
            for &r in &rs {
                let lethal = dying.effective_toughness(r, &registry).expect("a creature").max(1);
                dying.get_object_mut(r).expect("on the battlefield").damage_marked = u32::try_from(lethal).expect("positive");
            }
            let want = death_outcomes(&world, &rs, None);
            let (got, asked) = questions_asked(|| every_ending_choosing(&dying, &registry, None, None, None));
            if let Some(why) = disagreement(&want, &got, &registry).or_else(|| wrong_chooser(&triggers_text(spec), &[], &world, P0, id, &asked)) {
                let names: Vec<&str> = rs.iter().map(|r| world.permanents[r].name.as_deref().unwrap_or("the Spirit token")).collect();
                failures.push(format!("{} seeing {} die: {why}", card.name, names.join(" and ")));
            }
        }
    }
    assert!(deaths > 0);
    assert!(failures.is_empty(), "{} of {deaths} deaths disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every enchantment the grammar reads whose ability exiles a creature card
/// from its controller's graveyard and pays that card's mana cost to make a
/// token copy of it (Back from the Brink), on the board beside each
/// creature card the grammar reads put into its controller's graveyard: with
/// mana for anything, it is offered once for each name of creature card in
/// that graveyard, none of the opponent's (CR 602.2b, 201.2); with the
/// opponent's spell on the stack, not at all (602.5d); and activated for
/// the card with only that card's mana cost floating, X being 0 (107.3),
/// the card is exiled and the token enters as a copy of it would, its text
/// replacing and triggering as it enters (707.2, 111.1, 614.1c, 603.6a).
#[test]
fn every_copy_of_an_exiled_card_is_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    // The token's place in the reference: no id the engine gives out.
    const TOKEN: ObjectId = ObjectId(u64::MAX);
    let mut failures = Vec::new();
    let mut checked = 0;
    for (card, spec) in cards.iter().filter(|(_, s)| s.activated.iter().any(|a| a.pays_the_exiled_cards_cost)) {
        let ability = spec.activated.iter().find(|a| a.pays_the_exiled_cards_cost).expect("just found");
        assert_eq!(ability.spec.effects, vec![Effect::TokenCopyOfTheExiledCard], "{}: the effect this test enters", card.name);
        for (creature, creature_spec) in cards.iter().filter(|(c, _)| c.has_type("Creature")) {
            checked += 1;
            let (mut state, mut world) = board(&registry, &cache);
            let id = place_face(&mut state, &mut world, &registry, card, spec, P0);
            let exiled = card_in_graveyard(&mut state, &registry, &creature.name, P0);
            world.yard.insert(exiled, Model::printed(creature, P0));
            world.graveyard[0].push(creature.name.clone());
            world.refresh();
            let offered = |state: &GameState| -> Vec<(String, PlayerId)> {
                let mut names: Vec<(String, PlayerId)> = engine::legal_actions(state, &registry).actions.iter()
                    .filter_map(|a| match a {
                        Action::ActivateAbility { object_id, ability_index, .. } if *object_id == id => {
                            let o = state.get_object(ObjectId(u64::try_from(*ability_index).expect("an id")))?;
                            Some((o.name.clone(), if o.zone == Zone::Graveyard { o.owner } else { PlayerId(9) }))
                        }
                        _ => None,
                    })
                    .collect();
                names.sort();
                names
            };
            let mut rich = state.clone();
            fund(&mut rich, P0, &mana_cost("{3}{W}{W}{W}{U}{U}{U}{B}{B}{B}{R}{R}{R}{G}{G}{G}").expect("a cost"), 0);
            let mut expected: Vec<(String, PlayerId)> = world.yard.values()
                .filter(|m| m.owner == P0 && m.is_creature())
                .map(|m| (m.name.clone().expect("a card"), P0))
                .collect();
            expected.sort();
            expected.dedup();
            let got = offered(&rich);
            if got != expected {
                failures.push(format!("{} beside {}: offered for {got:?}, the text allows {expected:?}", card.name, creature.name));
                continue;
            }
            let (mut busy, mut busy_world) = (rich.clone(), world.clone());
            the_opponent_holds_a_spell_on_the_stack(&mut busy, &mut busy_world, &registry, &cache);
            let busy_expected = if ability.sorcery { Vec::new() } else { expected.clone() };
            let busy_got = offered(&busy);
            if busy_got != busy_expected {
                failures.push(format!("{} beside {}: offered with a spell on the stack for {busy_got:?}, the text allows {busy_expected:?}", card.name, creature.name));
            }
            let printed = mana_cost(&creature.mana_cost).expect("a cost");
            let cost = ManaCost::new(printed.symbols.iter().filter(|s| **s != ManaSymbol::X).cloned().collect());
            fund(&mut state, P0, &cost, 0);
            let Some(act) = engine::legal_actions(&state, &registry).actions.into_iter().find(|a| matches!(a,
                Action::ActivateAbility { object_id, ability_index, .. } if *object_id == id
                    && state.get_object(ObjectId(u64::try_from(*ability_index).expect("an id"))).is_some_and(|o| o.name == creature.name)))
            else {
                failures.push(format!("{} beside {}: not offered with {} floating", card.name, creature.name, creature.mana_cost));
                continue;
            };
            let mut paid = world.clone();
            let card_exiled = paid.leave_yard(exiled).expect("in the graveyard");
            paid.exile[0].push(card_exiled.name.expect("a card"));
            paid.x = 0;
            let token = Model { name: None, tapped: creature_spec.enters_tapped, ..model_of(creature_spec, creature, P0) };
            let want = entering_outcomes(creature_spec, &paid, P0, token, TOKEN);
            let endings = every_ending_from(&state, &registry, None, Some(act));
            if let Some(why) = disagreement(&want, &endings, &registry) {
                failures.push(format!("{} copying {}: {why}", card.name, creature.name));
            }
        }
    }
    assert!(checked > 0);
    assert!(failures.is_empty(), "{} of {checked} copies disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every creature card the grammar reads that may be cast from its owner's
/// graveyard (Skaab Ruinator): there, beside the caster's three creature
/// cards, with its mana cost floating, it is offered cast from the
/// graveyard for its printed cost (CR 601.3), and enters as a cast from
/// a hand would, its additional cost exiling the other three, never itself;
/// with the opponent's spell on the stack it is not offered (307.1); and
/// Skaab Goliath beside it, with no such permission, is not offered at all.
#[test]
fn every_cast_from_the_graveyard_is_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut casts = 0;
    for (card, spec) in cards.iter().filter(|(_, s)| s.castable_from_graveyard) {
        casts += 1;
        let (mut state, world) = board(&registry, &cache);
        let id = card_in_graveyard(&mut state, &registry, &card.name, P0);
        let goliath = card_in_graveyard(&mut state, &registry, "Skaab Goliath", P0);
        fund(&mut state, P0, &mana_cost(&card.mana_cost).expect("a cost"), 0);
        if !engine::legal_actions(&state, &registry).castable_spells.iter().any(|c| c.object_id == id && c.from_graveyard && c.alternative_cost.is_none()) {
            failures.push(format!("{}: not offered from its graveyard", card.name));
            continue;
        }
        let mut for_goliath = state.clone();
        fund(&mut for_goliath, P0, &mana_cost(&cache["Skaab Goliath"].mana_cost).expect("a cost"), 0);
        if engine::legal_actions(&for_goliath, &registry).castable_spells.iter().any(|c| c.object_id == goliath) {
            failures.push(format!("{}: Skaab Goliath offered from the graveyard beside it", card.name));
        }
        let (mut busy, mut busy_world) = (state.clone(), world.clone());
        the_opponent_holds_a_spell_on_the_stack(&mut busy, &mut busy_world, &registry, &cache);
        if engine::legal_actions(&busy, &registry).castable_spells.iter().any(|c| c.object_id == id) {
            failures.push(format!("{}: offered from its graveyard with a spell on the stack", card.name));
        }
        // The Goliath beside it: a creature card its additional cost may
        // exile, in both.
        let mut world = world;
        world.yard.insert(goliath, Model::printed(&cache["Skaab Goliath"], P0));
        world.graveyard[0].push("Skaab Goliath".to_string());
        let want: Vec<World> = payments(spec, &world, P0).iter()
            .flat_map(|p| creature_outcomes(spec, &pay(&world, p), P0, card, id))
            .collect();
        let got = every_ending_from(&state, &registry, Some(id), Some(cast_action(id, Vec::new())));
        if let Some(why) = disagreement(&want, &got, &registry) {
            failures.push(format!("{} cast from its graveyard: {why}", card.name));
        }
    }
    assert!(casts > 0);
    assert!(failures.is_empty(), "{} of {casts} casts disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every creature card the grammar reads that, from its owner's graveyard,
/// gives their creatures of a subtype a counter as they enter (Dearly
/// Departed's Humans): a Human cast by the card's owner enters with the
/// counter, and Grizzly Bears without; so does a Human cast by the other
/// player, or with the card nowhere (CR 614.1d, 614.12).
#[test]
fn every_graveyard_counter_is_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut casts = 0;
    for (card, _) in cards.iter().filter(|(_, s)| s.from_the_graveyard_enters_with_a_counter.is_some()) {
        for (creature, caster, owner) in [("Elite Inquisitor", P0, Some(P0)), ("Invisible Stalker", P0, Some(P0)), ("Grizzly Bears", P0, Some(P0)),
            ("Elite Inquisitor", P1, Some(P0)), ("Elite Inquisitor", P0, Some(P1)), ("Elite Inquisitor", P0, None)]
        {
            casts += 1;
            let (printed, creature_spec) = (&cache[creature], read_creature(&cache[creature]).expect("reads"));
            let (mut state, mut world) = board(&registry, &cache);
            if let Some(owner) = owner {
                let id = card_in_graveyard(&mut state, &registry, &card.name, owner);
                world.yard.insert(id, Model::printed(card, owner));
                world.graveyard[owner.0 as usize].push(card.name.clone());
            }
            let held = state.objects.values().find(|o| o.zone == Zone::Hand && o.owner == caster && o.name == creature).map(|o| o.id);
            let spell = match held {
                Some(id) => {
                    let at = world.hand[caster.0 as usize].iter().position(|h| h == creature).expect("in the reference's hand");
                    world.hand[caster.0 as usize].remove(at);
                    id
                }
                None => spell_in_hand(&mut state, &registry, creature, caster),
            };
            fund(&mut state, caster, &mana_cost(&printed.mana_cost).expect("a cost"), 0);
            state.active_player = caster;
            state.priority_player = Some(caster);
            let want = creature_outcomes(&creature_spec, &world, caster, printed, spell);
            let got = every_ending_from(&state, &registry, Some(spell), Some(cast_action(spell, Vec::new())));
            if let Some(why) = disagreement(&want, &got, &registry) {
                failures.push(format!("{} in {} graveyard, player {} casts {creature}: {why}", card.name,
                    owner.map_or("no".to_string(), |p| format!("player {}'s", p.0)), caster.0));
            }
        }
    }
    assert!(casts > 0);
    assert!(failures.is_empty(), "{} of {casts} casts disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every creature the grammar reads that wins its controller the game for
/// a draw from an empty library (Laboratory Maniac): its controller, with
/// an empty library, casts an untargeted spell the grammar reads that
/// draws a card, and wins (CR 614.1a, 104.2b); with the creature nowhere,
/// or the opponent's, they lose for the draw (704.5b, 104.3c); and with a
/// card in their library, they draw it and the game goes on.
#[test]
fn every_empty_draw_replacement_is_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let (draw, _) = cards.iter()
        .find(|(c, s)| (c.has_type("Instant") || c.has_type("Sorcery")) && s.slots.is_empty() && s.additional.is_none()
            && s.effects.first() == Some(&Effect::Draw { n: 1 }))
        .expect("an untargeted spell read that draws a card");
    let mut failures = Vec::new();
    let mut games = 0;
    for (card, _) in cards.iter().filter(|(_, s)| s.wins_drawing_from_empty_library) {
        for (side, empty) in [(None, true), (Some(P0), true), (Some(P1), true), (Some(P0), false)] {
            games += 1;
            let mut state = game_at_step(Step::PrecombatMain, P0);
            if let Some(side) = side {
                named_permanent(&mut state, &registry, &card.name, side);
            }
            if !empty {
                stock_library_with(&mut state, &registry, P0, "Island", 1);
            }
            // A land in hand, so the game loop asks the caster once the
            // spell has resolved rather than passing on for them.
            spell_in_hand(&mut state, &registry, "Island", P0);
            let spell = spell_in_hand(&mut state, &registry, &draw.name, P0);
            fund(&mut state, P0, &mana_cost(&draw.mana_cost).expect("a cost"), 0);
            let want = match (side, empty) {
                (_, false) => None,
                (Some(P0), true) => Some(GameResult::Winner(P0)),
                _ => Some(GameResult::Winner(P1)),
            };
            let at = format!("{} {}, the caster's library {}: {}", card.name,
                side.map_or("nowhere".to_string(), |p| format!("player {}'s", p.0)), if empty { "empty" } else { "a card" }, draw.name);
            match cast_and_let_resolve(&state, &registry, spell, Vec::new()) {
                Ok(after) if after.result == want => {}
                Ok(after) => failures.push(format!("{at}: the game ends {:?}, the text says {want:?}", after.result)),
                Err(why) => failures.push(format!("{at}: {why}")),
            }
        }
    }
    assert!(games > 0);
    assert!(failures.is_empty(), "{} of {games} games disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every permanent the grammar reads that gives its controller hexproof
/// ("You have hexproof"), on either side: each instant and sorcery the
/// grammar reads that targets a player is offered at exactly the targets
/// the text allows, its caster's opponent left out while the permanent is
/// theirs and its caster not while it is the caster's own (CR 702.11c,
/// 115.1); and, with a Curse of the opponent's attached to its caster, cast
/// and resolved as its text says, its enters trigger included.
#[test]
fn every_player_hexproof_is_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut casts = 0;
    let targets_a_player = |s: &Spec| s.slots.iter().any(|slot| matches!(slot, Slot::Any | Slot::Player | Slot::PlayerOrPlaneswalker | Slot::Opponent));
    for (card, spec) in cards.iter().filter(|(_, s)| s.statics.contains(&Static::YouHaveHexproof)) {
        for side in [P0, P1] {
            for (spell_card, spell_spec) in cards.iter().filter(|(c, s)| (c.has_type("Instant") || c.has_type("Sorcery")) && targets_a_player(s)) {
                casts += 1;
                let (mut state, mut world) = board(&registry, &cache);
                place_face(&mut state, &mut world, &registry, card, spec, side);
                world.refresh();
                let held = state.objects.values().find(|o| o.zone == Zone::Hand && o.owner == P0 && o.name == spell_card.name).map(|o| o.id);
                let spell = match held {
                    Some(id) => id,
                    None => spell_in_hand(&mut state, &registry, &spell_card.name, P0),
                };
                fund(&mut state, P0, &mana_cost(&spell_card.mana_cost).expect("a cost"), 0);
                let want = target_sets(spell_spec, &world, P0);
                match offered(&state, &registry, spell) {
                    Ok(got) if got == want => {}
                    Ok(got) => failures.push(format!("{} for player {}: {} offered at {got:?}, the text allows {want:?}", card.name, side.0, spell_card.name)),
                    Err(why) => failures.push(format!("{} for player {}: {}: {why}", card.name, side.0, spell_card.name)),
                }
            }
        }
        // Cast onto a board where the opponent's Curse is on its caster.
        let Some((curse, curse_spec)) = cards.iter().find(|(c, s)| c.type_line.contains("Curse") && s.statics.is_empty()) else {
            failures.push(format!("{}: no Curse read to destroy", card.name));
            continue;
        };
        casts += 1;
        let (mut state, mut world) = board(&registry, &cache);
        let on_you = place_face(&mut state, &mut world, &registry, curse, curse_spec, P1);
        state.get_object_mut(on_you).expect("just placed").attached_to_player = Some(P0);
        world.permanents.get_mut(&on_you).expect("just placed").attached = Some(Target::Player(P0));
        world.refresh();
        let spell = spell_in_hand(&mut state, &registry, &card.name, P0);
        fund(&mut state, P0, &mana_cost(&card.mana_cost).expect("a cost"), 0);
        let want = resolve(spec, &world, &[], P0, card, spell).observed();
        match cast_and_let_resolve(&state, &registry, spell, Vec::new()) {
            Ok(after) if observe(&after, &registry) == want => {}
            Ok(after) => failures.push(format!("{} with {} on its caster:\n      {}", card.name, curse.name, differences(&observe(&after, &registry), &want))),
            Err(why) => failures.push(format!("{} with {} on its caster: {why}", card.name, curse.name)),
        }
    }
    assert!(casts > 0);
    assert!(failures.is_empty(), "{} of {casts} casts disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every activated ability an Aura the grammar reads grants, on the
/// caster's Grizzly Bears with the Aura attached: offered on the Bears as
/// the Aura's (CR 113.2c, 604.1) at exactly the targets its text allows,
/// and resolving as its text says, "this creature" being the Bears; a
/// regeneration shield then stopping lethal damage (701.19a); and, with
/// the Aura gone, offered no longer.
#[test]
fn every_granted_ability_does_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut failures = Vec::new();
    let mut checked = 0;
    for (card, spec) in cards.iter().filter(|(_, s)| !s.grants.is_empty()) {
        let aura_card = registry.get_id_by_name(&card.name).expect("registered");
        for ability in &spec.grants {
            checked += 1;
            let name = format!("{}'s granted ability {}", card.name, ability.index);
            let (mut state, mut world) = board(&registry, &cache);
            let bears = world.permanents.iter()
                .find(|(_, m)| m.name.as_deref() == Some("Grizzly Bears") && m.controller == P0)
                .map(|(id, _)| *id)
                .expect("on the board");
            let aura = named_permanent(&mut state, &registry, &card.name, P0);
            state.attach(aura, bears);
            world.permanents.insert(aura, Model { attached: Some(Target::Object(bears)), ..model_of(spec, card, P0) });
            world.refresh();
            world.source = Some(bears);
            fund(&mut state, P0, &ability.mana, 0);
            let offered_here = |state: &GameState| -> Vec<Action> {
                engine::legal_actions(state, &registry).actions.into_iter()
                    .filter(|a| matches!(a, Action::ActivateAbility { object_id, ability_index, source_card_id, .. }
                        if *object_id == bears && *ability_index == ability.index && *source_card_id == Some(aura_card)))
                    .collect()
            };
            let chosen = |set: &[Target]| -> Vec<Target> {
                set.iter().zip(&ability.spec.slots).filter(|(_, s)| !matches!(s, Slot::This)).map(|(t, _)| t.clone()).collect()
            };
            let expected = target_sets(&ability.spec, &world, P0);
            let offers = offered_here(&state);
            let mut offered: Vec<Vec<Target>> = offers.iter()
                .map(|a| match a { Action::ActivateAbility { targets, .. } => targets.clone(), _ => unreachable!() })
                .collect();
            offered.sort_by_key(|t| t.iter().map(target_key).collect::<Vec<_>>());
            let mut wanted: Vec<Vec<Target>> = expected.iter().map(|s| chosen(s)).collect();
            wanted.sort_by_key(|t| t.iter().map(target_key).collect::<Vec<_>>());
            if offered != wanted {
                failures.push(format!("{name}: offered at {offered:?}, the text allows {wanted:?}"));
                continue;
            }
            for full in &expected {
                let act = offers.iter()
                    .find(|a| matches!(a, Action::ActivateAbility { targets, .. } if *targets == chosen(full)))
                    .expect("offered, as just compared")
                    .clone();
                let mut paid = world.clone();
                if ability.tap {
                    paid.permanents.get_mut(&bears).expect("the Bears").tapped = true;
                }
                if ability.sacrifice_granter {
                    paid.leave(aura, Dest::Graveyard);
                }
                let want: Vec<World> = resolution_ways(&ability.spec, &paid, full, P0).iter()
                    .map(|w| {
                        let mut after = apply(&ability.spec, w, full, P0);
                        after.state_based_actions();
                        after
                    })
                    .collect();
                let (endings, asked) = questions_asked(|| every_ending_from(&state, &registry, None, Some(act)));
                if let Some(why) = disagreement(&want, &endings, &registry)
                    .or_else(|| wrong_chooser(&ability.spec, full, &world, P0, bears, &asked))
                {
                    failures.push(format!("{name} at {full:?}: {why}"));
                    continue;
                }
                // A shield, then lethal damage, which it must stop.
                if let (true, Ok([after]), [w]) = (ability.spec.effects.iter().any(|e| matches!(e, Effect::Regenerate { .. })), endings.as_deref(), &want[..]) {
                    let (mut engine_side, mut text) = (after.clone(), w.clone());
                    let lethal = u32::try_from(w.pt_of(&w.permanents[&bears]).1.unwrap_or(1).max(1)).expect("positive");
                    engine_side.get_object_mut(bears).expect("on the battlefield").damage_marked = lethal;
                    text.permanents.get_mut(&bears).expect("on the battlefield").damage = lethal;
                    text.state_based_actions();
                    if let Some(why) = disagreement(&[text], &every_ending(&engine_side, &registry, None), &registry) {
                        failures.push(format!("{name}, then dealt lethal damage: {why}"));
                    }
                }
            }
            // The Aura gone, the ability goes with it.
            let mut gone = state.clone();
            gone.move_object(aura, Zone::Graveyard, &registry);
            if !offered_here(&gone).is_empty() {
                failures.push(format!("{name}: still offered with the Aura gone"));
            }
        }
    }
    assert!(checked > 0);
    assert!(failures.is_empty(), "{} of {checked} granted abilities disagree with their text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every creature the grammar reads that does not fight in the combat
/// tests, its text having a trigger or an ability their reference does
/// not play out, is still declared as its keywords and combat text say:
/// offered as an attacker exactly when it may attack and required to
/// exactly when it must (CR 508.1a, 508.1d), and offered as a blocker of
/// Grizzly Bears exactly when it may block it (509.1a-b).
#[test]
fn every_creature_is_declared_as_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let backs = back_faces(&cards);
    let fighting: Vec<&str> = fighters(&cards, &backs).iter().map(|(c, _)| c.name.as_str()).collect();
    let bears = cards.iter().find(|(c, _)| c.name == "Grizzly Bears").expect("Grizzly Bears read");
    let mut failures = Vec::new();
    let mut checked = 0;
    for (card, spec) in cards.iter().chain(&backs).filter(|(c, _)| c.has_type("Creature") && !fighting.contains(&c.name.as_str())) {
        checked += 1;
        let (mut state, mut world, a, _) = arena(&registry, (card, spec), None);
        // A 0/0 but for the counters it enters with (Unbreathing Horde) is
        // declared with one, as placing it gives it none.
        if spec.enters_with_a_counter_for_each.is_some() || spec.enters_with_x_counters || spec.may_enter_as_a_copy {
            state.get_object_mut(a).expect("placed").counters.insert(CounterType::PlusOnePlusOne, 1);
            let m = world.permanents.get_mut(&a).expect("placed");
            change(m, 1, 1);
            m.counters.0 = 1;
        }
        let asked = combat_questions(&state, &registry, a);
        let am = &world.permanents[&a];
        let may_attack = !has(am, Keyword::Defender) && !restricted(am, Restriction::CantAttack);
        let must = may_attack && restricted(am, Restriction::AttacksEachCombat);
        if asked.eligible.contains(&a) != may_attack {
            failures.push(format!("{}: offered as an attacker {}, and its text says {may_attack}", card.name, asked.eligible.contains(&a)));
        } else if asked.must_attack.contains(&a) != must {
            failures.push(format!("{}: required to attack {}, and its text says {must}", card.name, asked.must_attack.contains(&a)));
        }
        // One that counts what its controller has may be 0/0 on that side,
        // and gone before anyone blocks (CR 704.5f).
        let (state, mut world, a, b) = arena(&registry, (&bears.0, &bears.1), Some((card, spec)));
        world.state_based_actions();
        let b = b.expect("a blocker");
        let asked = combat_questions(&state, &registry, a);
        let may = asked.blocks.is_some_and(|(legal, _)| legal.get(&b).is_some_and(|v| v.contains(&a)));
        if may != world.permanents.get(&b).is_some_and(|bm| evasion_allows(&world.permanents[&a], bm)) {
            failures.push(format!("{}: may block Grizzly Bears {may}, and its text says {}", card.name, !may));
        }
    }
    assert!(checked > 0);
    assert!(failures.is_empty(), "{} of {checked} creatures are declared against their text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every creature the grammar reads whose text is keywords and combat text
/// attacks, once unblocked and once against each of them as a lone
/// blocker. The engine must:
///
/// - let it attack exactly when it lacks defender (CR 702.3b), and require
///   it to exactly when its text says it attacks each combat if able
///   (508.1d); and, summoning sick, let it attack exactly when it has
///   haste, or the haste its text grants while an opponent controls a
///   creature of some type (302.6, 702.10b);
/// - let each blocker block it alone exactly when evasion, restrictions,
///   protection and menace allow (509.1b, 702.16f, 702.111b);
/// - end the combat every way the reference allows and no other, every
///   damage assignment the attacking player may choose tried, whether the
///   creature opposite blocks or not.
#[test]
fn every_keyword_creature_fights_as_its_keywords_say() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let backs = back_faces(&cards);
    let fighters = fighters(&cards, &backs);
    let mut failures = Vec::new();
    let mut combats = 0;
    for &attacker in &fighters {
        let (card, spec) = attacker;
        // Summoning sick, against no one and against a creature of each
        // type its haste may depend on.
        let haste_types: Vec<Option<&str>> = std::iter::once(None)
            .chain(spec.combat.haste_if_opponent_controls.as_deref().map(Some))
            .collect();
        for needs in haste_types {
            let opponent = needs.map(|t| fighters.iter().copied()
                .find(|(c, _)| c.types().1.iter().any(|s| s == t))
                .expect("a creature of that type to stand opposite"));
            let (mut state, world, a, _) = arena(&registry, attacker, opponent);
            state.get_object_mut(a).expect("the attacker").summoning_sick = true;
            let hasty = has(&world.permanents[&a], Keyword::Haste) || needs.is_some();
            let may = combat_questions(&state, &registry, a).eligible.contains(&a);
            if may != (hasty && !has(&world.permanents[&a], Keyword::Defender)) {
                failures.push(format!("{} summoning sick{}: may attack {may}, and its text says {hasty}",
                    card.name, needs.map_or(String::new(), |t| format!(" opposite a {t}"))));
            }
        }
        for blocker in std::iter::once(None).chain(fighters.iter().copied().map(Some)) {
            let (state, world, a, b) = arena(&registry, attacker, blocker);
            let name = format!("{} attacking{}", card.name, blocker.map_or(String::new(), |(b, _)| format!(", {} blocking", b.name)));
            let (n, why) = fight(&registry, &state, &world, a, b, &name);
            combats += n;
            failures.extend(why);
        }
    }
    assert!(combats > 0);
    assert!(failures.is_empty(), "{} of {combats} combats disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every kind of fighter attacks the opponent's planeswalker instead of
/// the opponent: each planeswalker face in the pool at its printed
/// loyalty, unblocked and against each probe as a lone blocker. The engine
/// must offer the planeswalker as what may be attacked (CR 508.1b) and end
/// the combat every way the reference does and no other: damage dealt to
/// it removing that many loyalty counters (120.3c), a trampler's excess
/// over its blocker going to it (702.19b), none to its controller and so
/// nothing that combat damage to a player sets off, lifelink still gaining
/// (702.15b), a planeswalker left with no loyalty going to its owner's
/// graveyard (704.5i), and Garruk transforming at two or fewer (603.8).
#[test]
fn every_attack_on_a_planeswalker_is_what_the_rules_say() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let backs = back_faces(&cards);
    let fighters = fighters(&cards, &backs);
    let every = std::env::var_os("CARD_SEMANTICS_EVERY_FIGHT").is_some();
    let attackers = if every { fighters.clone() } else { kinds(&fighters) };
    let blockers: Vec<Option<(&Printed, &Spec)>> = std::iter::once(None)
        .chain(probes(&fighters).unwrap_or_else(|| kinds(&fighters)).into_iter().map(Some))
        .collect();
    let mut failures = Vec::new();
    let mut combats = 0;
    for (face, front, walker) in planeswalker_faces() {
        if walker.is_err() {
            continue;
        }
        let card = front.as_ref().unwrap_or(&face);
        let loyalty = registry.get(registry.get_id_by_name(&card.name).expect("in the pool")).and_then(|b| b.starting_loyalty()).expect("printed");
        for &attacker in &attackers {
            for blocker in &blockers {
                let (mut state, mut world, a, b, _) = arena_of(&registry, attacker, blocker.as_slice(), None);
                let pw = place_walker(&mut state, &mut world, &registry, card, front.is_some(), loyalty, P1);
                world.refresh();
                let name = format!("{} attacking {}{}", attacker.0.name, face.name, blocker.map_or(String::new(), |(b, _)| format!(", {} blocking", b.name)));
                let asked = combat_questions(&state, &registry, a);
                // Whether it may attack at all is the keyword test's.
                if !asked.eligible.contains(&a) {
                    continue;
                }
                if !asked.planeswalkers.contains(&pw) {
                    failures.push(format!("{name}: the planeswalker is not offered to attack"));
                    continue;
                }
                // A blocker blocks when it may block it alone; declining is
                // the unblocked attack's.
                let am = &world.permanents[&a];
                let blocking: Vec<ObjectId> = b.iter().copied()
                    .filter(|id| evasion_allows(am, &world.permanents[id]) && !has(am, Keyword::Menace))
                    .collect();
                if b.len() != blocking.len() {
                    continue;
                }
                combats += 1;
                let want = combat_outcomes(&world, a, &blocking, &Target::Object(pw));
                let endings = combat_endings(&state, &registry, &world, &(vec![(a, Target::Object(pw))], blocking.iter().map(|&id| (id, a)).collect()));
                if let Some(why) = disagreement(&want, &endings, &registry) {
                    failures.push(format!("{name}: {why}"));
                }
            }
        }
    }
    assert!(combats > 0);
    assert!(failures.is_empty(), "{} of {combats} attacks on a planeswalker disagree with the rules:\n  {}", failures.len(), failures.join("\n  "));
}

/// Two creatures attack together: every two of the attackers below, both
/// unblocked, one blocked by a probe and the other not, and each blocked
/// by a probe of its own, wherever evasion and menace allow the blocks.
/// The engine must deal all of their damage at once in each step (CR
/// 510.2), share one first-strike step between them (510.4), and set off
/// each "deals combat damage to a player" and each lifelink for each
/// attacker that deals it (603.2, 702.15b), a watcher dying in the step
/// still seeing what it watches: every ending the reference allows, and
/// no other. The attackers are a probe of each keyword and each fighter
/// whose combat text or static ability acts on combat or its damage, or
/// every two kinds of fighter with every fight asked for.
#[test]
fn every_two_attackers_fight_together_as_the_rules_say() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let backs = back_faces(&cards);
    let fighters = fighters(&cards, &backs);
    let every = std::env::var_os("CARD_SEMANTICS_EVERY_FIGHT").is_some();
    let probes = probes(&fighters).unwrap_or_else(|| {
        let mut p = Vec::new();
        for k in [None, Some(Keyword::FirstStrike), Some(Keyword::Deathtouch)] {
            p.extend(fighters.iter().copied().find(|(c, s)| s.statics.is_empty() && s.combat == CombatText::default()
                && k.map_or(c.keywords().is_empty(), |k| c.keywords() == [k])));
        }
        p
    });
    let pool: Vec<(&Printed, &Spec)> = if every {
        kinds(&fighters)
    } else {
        let mut pool = probes.clone();
        // And each whose static ability acts on what attacks or what its
        // damage does (Undead Alchemist's mill, an attacking creature's
        // bonus).
        pool.extend(fighters.iter().copied().filter(|(_, s)| s.combat.on_damage_to_player.iter().next().is_some()
            || s.combat.on_attack_tokens.is_some() || s.combat.counters_on_yours.is_some() || s.combat.flips_to_destroy_what_it_damages
            || s.combat.gains_life_when_what_it_damaged_dies
            || s.statics.iter().any(|st| matches!(st, Static::MillsInsteadOfCombatDamage(_))
                || matches!(st, Static::Group { filter: Filter(clauses), .. } if clauses.iter().any(|c| c.attacking)))));
        pool.dedup_by(|x, y| x.0.name == y.0.name);
        pool
    };
    // Blockers: none, or one of a vanilla creature, a first striker and a
    // deathtoucher.
    let blockers: Vec<Option<(&Printed, &Spec)>> = std::iter::once(None).chain(probes.iter().copied().take(4).map(Some)).collect();
    let mut failures = Vec::new();
    let mut combats = 0;
    for (i, &first) in pool.iter().enumerate() {
        for &second in pool[i..].iter().filter(|s| s.0.name != first.0.name || !first.0.type_line.contains("Legendary")) {
            for (bi, &b1) in blockers.iter().enumerate() {
                for &b2 in &blockers[if b1.is_none() { 0 } else { bi }..] {
                    let these: Vec<(&Printed, &Spec)> = b1.into_iter().chain(b2).collect();
                    let (mut state, mut world, a1, placed, _) = arena_of(&registry, first, &these, None);
                    let a2 = place_face(&mut state, &mut world, &registry, second.0, second.1, P0);
                    world.refresh();
                    let mut placed = placed.into_iter();
                    let (x1, x2) = (b1.map(|_| placed.next().expect("placed")), b2.map(|_| placed.next().expect("placed")));
                    let asked = combat_questions(&state, &registry, a1);
                    if !asked.eligible.contains(&a1) || !asked.eligible.contains(&a2) {
                        continue;
                    }
                    // Each block one evasion allows, on an attacker menace
                    // does not keep from being blocked by one.
                    let may = |a: ObjectId, b: Option<ObjectId>| b.is_none_or(|b| evasion_allows(&world.permanents[&a], &world.permanents[&b])
                        && !has(&world.permanents[&a], Keyword::Menace));
                    if !may(a1, x1) || !may(a2, x2) {
                        continue;
                    }
                    let name = format!("{} and {} attacking{}{}", first.0.name, second.0.name,
                        b1.map_or(String::new(), |(b, _)| format!(", {} blocking the first", b.name)),
                        b2.map_or(String::new(), |(b, _)| format!(", {} blocking the second", b.name)));
                    combats += 1;
                    let attacks = [
                        Attack { attacker: a1, blockers: x1.into_iter().collect(), defender: Target::Player(P1) },
                        Attack { attacker: a2, blockers: x2.into_iter().collect(), defender: Target::Player(P1) },
                    ];
                    let want = combat_of(&world, &attacks);
                    let blocks: Vec<(ObjectId, ObjectId)> = x1.map(|b| (b, a1)).into_iter().chain(x2.map(|b| (b, a2))).collect();
                    let endings = combat_endings(&state, &registry, &world, &(vec![(a1, Target::Player(P1)), (a2, Target::Player(P1))], blocks));
                    if let Some(why) = disagreement(&want, &endings, &registry) {
                        failures.push(format!("{name}: {why}"));
                    }
                }
            }
        }
    }
    assert!(combats > 0);
    assert!(failures.is_empty(), "{} of {combats} combats of two attackers disagree with the rules:\n  {}", failures.len(), failures.join("\n  "));
}

/// Every kind of fighter attacks under a controller that is not its owner,
/// as after Traitorous Blood or Olivia Voldaren: owned by the defending
/// player, unblocked and against each probe as a lone blocker. Its damage
/// goes to its owner, what it does for "you" it does for its controller
/// (lifelink, a draw, counters), and a creature that dies goes to its
/// owner's graveyard (CR 108.3, 109.4, 404.2): every ending the reference
/// allows, and no other.
#[test]
fn every_borrowed_fighter_attacks_its_owner() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let backs = back_faces(&cards);
    let fighters = fighters(&cards, &backs);
    let every = std::env::var_os("CARD_SEMANTICS_EVERY_FIGHT").is_some();
    let attackers = if every { fighters.clone() } else { kinds(&fighters) };
    let blockers: Vec<Option<(&Printed, &Spec)>> = std::iter::once(None)
        .chain(probes(&fighters).unwrap_or_else(|| kinds(&fighters)).into_iter().map(Some))
        .collect();
    let mut failures = Vec::new();
    let mut combats = 0;
    for &attacker in &attackers {
        // A legendary creature's owner may hold a second of it; the arena
        // holds none, so each is borrowed alike.
        for &blocker in &blockers {
            let (mut state, mut world, a, b) = arena(&registry, attacker, blocker);
            state.get_object_mut(a).expect("the attacker").owner = P1;
            world.permanents.get_mut(&a).expect("the attacker").owner = P1;
            let name = format!("{} borrowed from its owner, attacking{}", attacker.0.name,
                blocker.map_or(String::new(), |(b, _)| format!(", {} blocking", b.name)));
            let (n, why) = fight(&registry, &state, &world, a, b, &name);
            combats += n;
            failures.extend(why);
        }
    }
    assert!(combats > 0);
    assert!(failures.is_empty(), "{} of {combats} combats of a borrowed creature disagree with the rules:\n  {}", failures.len(), failures.join("\n  "));
}

/// The fights [`every_keyword_creature_fights_as_its_keywords_say`] has,
/// again with each of `standing` on either side, out of combat: a creature,
/// or an Equipment or Aura on that side's combatant or player. Only the
/// combats it changes are fought: those where what the static abilities do
/// to a combatant differs from the same arena without it. With `probes`,
/// the creature it changes fights only a probe of each kind of opponent.
fn standing_fights(registry: &CardRegistry, fighters: &[(&Printed, &Spec)], standing: &[(&Printed, &Spec)], probes: Option<&[(&Printed, &Spec)]>)
    -> (usize, Vec<String>)
{
    let mut failures = Vec::new();
    let mut combats = 0;
    // Unless every fight is asked for, one fighter of each kind.
    let kinds = if std::env::var_os("CARD_SEMANTICS_EVERY_FIGHT").is_some() { fighters.to_vec() } else { kinds(fighters) };
    let fighters = &kinds[..];
    for &by in standing {
        // An Aura on a creature also on the other side's combatant, its
        // controller casting it on an opponent's creature.
        let acrosses: &[bool] = if by.1.enchants && by.1.slots.first() != Some(&Slot::Player) { &[false, true] } else { &[false] };
        for (side, &across) in [P0, P1].into_iter().flat_map(|s| acrosses.iter().map(move |a| (s, a))) {
            let attackers = match probes { Some(p) if side == P1 => p, _ => fighters };
            let blockers = match probes { Some(p) if side == P0 => p, _ => fighters };
            for &attacker in attackers {
                for blocker in std::iter::once(None).chain(blockers.iter().copied().map(Some)) {
                    let (mut state, mut world, a, b, s) = arena_with(registry, attacker, blocker, Some((by, side)));
                    if across {
                        let Some(host) = (if side == P0 { b } else { Some(a) }) else { continue };
                        let aura = s.expect("standing by");
                        state.attach(aura, host);
                        world.permanents.get_mut(&aura).expect("placed").attached = Some(Target::Object(host));
                        world.refresh();
                    }
                    // A combatant the static kills before combat does not
                    // fight; the cast test sees that death.
                    world.state_based_actions();
                    if !world.permanents.contains_key(&a) || b.is_some_and(|b| !world.permanents.contains_key(&b)) {
                        continue;
                    }
                    let mut without = world.clone();
                    without.permanents.remove(&s.expect("standing by"));
                    without.refresh();
                    let changed = |id: ObjectId| {
                        let (x, y) = (&world.permanents[&id], &without.permanents[&id]);
                        x.boost != y.boost || x.granted != y.granted || x.restricted != y.restricted
                            || x.granted_not_blocked_by != y.granted_not_blocked_by
                    };
                    // A permanent whose combat text watches the fight changes
                    // it too: one watching its controller's attackers of a
                    // type, standing by for the attacker, or a Curse on the
                    // defending player.
                    let watches = (side == P0 && by.1.combat.counters_on_yours.as_ref().is_some_and(|t| attacker.0.types().1.contains(t)))
                        || (side == P0 && by.1.statics.iter().any(|st| matches!(st, Static::MillsInsteadOfCombatDamage(t) if attacker.0.types().1.contains(t))))
                        || (side == P1 && by.1.combat.counters_on_damage_to_enchanted)
                        // An Aura's or Equipment's combat text on a combatant.
                        || (by.1.combat != CombatText::default()
                            && matches!(world.permanents[&s.expect("standing by")].attached, Some(Target::Object(o)) if o == a || Some(o) == b));
                    if !(changed(a) || b.is_some_and(changed) || watches) {
                        continue;
                    }
                    let name = format!("{} attacking{}, {} standing by for player {}{}", attacker.0.name,
                        blocker.map_or(String::new(), |(b, _)| format!(", {} blocking", b.name)), by.0.name, side.0,
                        if across { " on the other's creature" } else { "" });
                    let (n, why) = fight(registry, &state, &world, a, b, &name);
                    combats += n;
                    failures.extend(why);
                }
            }
        }
    }
    (combats, failures)
}

/// One fighter of each kind: the first of those alike in keywords and in
/// the subtypes the cards here name. The fighters with combat text or
/// static abilities of their own are each a kind; the keyword test fights
/// every one.
fn kinds<'a>(fighters: &[(&'a Printed, &'a Spec)]) -> Vec<(&'a Printed, &'a Spec)> {
    const NAMED: [&str; 6] = ["Human", "Vampire", "Werewolf", "Spirit", "Zombie", "Wolf"];
    let mut seen = std::collections::BTreeSet::new();
    fighters.iter().copied()
        .filter(|(c, s)| {
            let mut keywords: Vec<&str> = c.keywords().iter().map(|k| k.label()).collect();
            keywords.sort_unstable();
            let subtypes: Vec<String> = c.types().1.into_iter().filter(|t| NAMED.contains(&t.as_str())).collect();
            let own = s.combat != CombatText::default() || !s.statics.is_empty();
            own || seen.insert((keywords, subtypes))
        })
        .collect()
}

/// A vanilla fighter, one with each keyword that changes how combat
/// damage is dealt or who may block, and one of each subtype an
/// Equipment's evasion names: the opponents an Equipment's or an
/// Aura's creature fights unless CARD_SEMANTICS_EVERY_FIGHT is set
/// (scripts/prove.sh exhaustive), when it fights every fighter.
fn probes<'a>(fighters: &[(&'a Printed, &'a Spec)]) -> Option<Vec<(&'a Printed, &'a Spec)>> {
    if std::env::var_os("CARD_SEMANTICS_EVERY_FIGHT").is_some() {
        return None;
    }
    let mut probes: Vec<(&Printed, &Spec)> = Vec::new();
    for k in [None, Some(Keyword::Flying), Some(Keyword::FirstStrike), Some(Keyword::Deathtouch), Some(Keyword::Trample), Some(Keyword::Reach)] {
        let kind = fighters.iter().copied().find(|(c, s)| s.statics.is_empty() && s.combat == CombatText::default()
            && k.map_or(c.keywords().is_empty(), |k| c.keywords().contains(&k)));
        probes.extend(kind.filter(|p| !probes.iter().any(|q| q.0.name == p.0.name)));
    }
    // And one of each subtype an Equipment's evasion names (Blazing Torch's
    // Vampires and Zombies), so that it has a blocker to keep out.
    for t in ["Vampire", "Zombie"] {
        let kind = fighters.iter().copied().find(|(c, s)| s.statics.is_empty() && s.combat == CombatText::default()
            && c.types().1.iter().any(|x| x == t));
        probes.extend(kind.filter(|p| !probes.iter().any(|q| q.0.name == p.0.name)));
    }
    Some(probes)
}

/// Every creature the keyword test fights attacks again, blocked by two
/// creatures at once: each pair of the probe blockers, two of one name
/// among them. The engine must let the two block it together exactly when
/// each may, menace satisfied by two (CR 509.1b, 702.111b); ask how the
/// damage is divided (510.1c); and end the combat every way the reference
/// does and no other: every division the attacking player may choose,
/// lethal to either or not, trample past both once each has lethal damage,
/// deathtouch lethal at 1 (702.2c, 702.19b), both
/// blockers dealing their damage to it, a first striker among them
/// dealing before the rest (510.4), and a blocker gone after the
/// first-strike step leaving the other to take it all.
#[test]
fn every_double_block_ends_as_the_rules_say() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let backs = back_faces(&cards);
    let fighters = fighters(&cards, &backs);
    let every = std::env::var_os("CARD_SEMANTICS_EVERY_FIGHT").is_some();
    let attackers = if every { fighters.clone() } else { kinds(&fighters) };
    let pairs = double_blockers(&fighters, every);
    let mut failures = Vec::new();
    let mut combats = 0;
    for &attacker in &attackers {
        for &[first, second] in &pairs {
            let (state, world, a, b, _) = arena_of(&registry, attacker, &[first, second], None);
            let name = format!("{} attacking, {} and {} blocking", attacker.0.name, first.0.name, second.0.name);
            let (n, why) = double_block(&registry, &state, &world, a, &b, &name);
            combats += n;
            failures.extend(why);
        }
    }
    assert!(combats > 0);
    assert!(failures.is_empty(), "{} of {combats} double blocks disagree with the rules:\n  {}", failures.len(), failures.join("\n  "));
}

/// The double blocks again with each Equipment and Aura the grammar reads
/// on the attacker or on the first of its blockers: a probe of each
/// keyword attacking, blocked by every two of a vanilla creature, a first
/// striker and a deathtoucher, wherever what stands by changes a
/// combatant or watches the fight. What it gives (first strike, lifelink,
/// a bonus to a Human, "can't be blocked by"), what it does as its
/// creature fights (a stake, a coin) and what it does once its creature
/// dies (704.5m-n) must reach both blockers and every division between
/// them, as the reference deals it.
#[test]
fn every_double_block_beside_what_stands_by() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let backs = back_faces(&cards);
    let fighters = fighters(&cards, &backs);
    let every = std::env::var_os("CARD_SEMANTICS_EVERY_FIGHT").is_some();
    let attackers = if every { kinds(&fighters) } else { probes(&fighters).expect("probes when not every fight") };
    let mut pool: Vec<(&Printed, &Spec)> = Vec::new();
    for k in [None, Some(Keyword::FirstStrike), Some(Keyword::Deathtouch)] {
        pool.extend(fighters.iter().copied().find(|(c, s)| s.statics.is_empty() && s.combat == CombatText::default()
            && k.map_or(c.keywords().is_empty(), |k| c.keywords() == [k])));
    }
    let pairs: Vec<[(&Printed, &Spec); 2]> = pool.iter().enumerate()
        .flat_map(|(i, &x)| pool[i..].iter().map(move |&y| [x, y]))
        .collect();
    let standing: Vec<(&Printed, &Spec)> = cards.iter()
        .filter(|(c, s)| (c.type_line.contains("Equipment") || (s.enchants && s.slots.first() != Some(&Slot::Player)))
            && (!s.statics.is_empty() || s.combat != CombatText::default()))
        .map(|(c, s)| (c, s))
        .collect();
    let mut failures = Vec::new();
    let mut combats = 0;
    for &by in &standing {
        for side in [P0, P1] {
            for &attacker in &attackers {
                for &[first, second] in &pairs {
                    let (state, mut world, a, b, s) = arena_of(&registry, attacker, &[first, second], Some((by, side)));
                    let id = s.expect("standing by");
                    world.state_based_actions();
                    if !world.permanents.contains_key(&a) || b.iter().any(|x| !world.permanents.contains_key(x)) {
                        continue;
                    }
                    let mut without = world.clone();
                    without.permanents.remove(&id);
                    without.refresh();
                    let changed = |x: ObjectId| {
                        let (m, n) = (&world.permanents[&x], &without.permanents[&x]);
                        m.boost != n.boost || m.granted != n.granted || m.restricted != n.restricted
                            || m.granted_not_blocked_by != n.granted_not_blocked_by
                    };
                    let watches = by.1.combat != CombatText::default()
                        && matches!(world.permanents[&id].attached, Some(Target::Object(o)) if o == a || b.contains(&o));
                    if !(changed(a) || b.iter().copied().any(changed) || watches) {
                        continue;
                    }
                    let name = format!("{} attacking, {} and {} blocking, {} on player {}'s", attacker.0.name, first.0.name, second.0.name, by.0.name, side.0);
                    let (n, why) = double_block(&registry, &state, &world, a, &b, &name);
                    combats += n;
                    failures.extend(why);
                }
            }
        }
    }
    assert!(combats > 0);
    assert!(failures.is_empty(), "{} of {combats} double blocks beside an Equipment or Aura disagree with the rules:\n  {}", failures.len(), failures.join("\n  "));
    println!("{combats} double blocks beside an Equipment or Aura agree with the rules");
}

/// [`divisions`] by hand, as CR 510.1c and 702.19b state the rule: 3
/// damage over two blockers of toughness 2 is divided between them in any
/// of its four ways; nothing reaches the player without trample, and with
/// it only once both have lethal; deathtouch makes 1 lethal, and damage
/// marked already may leave none needed; with every blocker gone, a
/// trampler's damage all goes to the player and anything else's nowhere.
#[test]
fn the_division_reference_states_the_rule() {
    let set = |n, lethal: &[u32], trample| divisions(n, lethal, trample).into_iter().collect::<BTreeSet<_>>();
    let any_of_three = BTreeSet::from([(vec![3, 0], 0), (vec![2, 1], 0), (vec![1, 2], 0), (vec![0, 3], 0)]);
    assert_eq!(set(3, &[2, 2], false), any_of_three);
    assert_eq!(set(3, &[2, 2], true), any_of_three);
    assert_eq!(set(5, &[2, 2], true), BTreeSet::from([
        (vec![5, 0], 0), (vec![4, 1], 0), (vec![3, 2], 0), (vec![2, 3], 0), (vec![1, 4], 0), (vec![0, 5], 0), (vec![2, 2], 1),
    ]));
    assert_eq!(set(2, &[1, 1], true), BTreeSet::from([(vec![2, 0], 0), (vec![1, 1], 0), (vec![0, 2], 0)]));
    assert_eq!(set(3, &[1, 1], true), &any_of_three | &BTreeSet::from([(vec![1, 1], 1)]));
    assert_eq!(set(3, &[0, 2], true), &any_of_three | &BTreeSet::from([(vec![0, 2], 1)]));
    assert_eq!(set(3, &[2], false), BTreeSet::from([(vec![3], 0)]));
    assert_eq!(set(3, &[2], true), BTreeSet::from([(vec![3], 0), (vec![2], 1)]));
    assert_eq!(set(4, &[], true), BTreeSet::from([(vec![], 4)]));
    assert_eq!(set(4, &[], false), BTreeSet::from([(vec![], 0)]));
}

/// The pairs that block together in
/// [`every_double_block_ends_as_the_rules_say`]. With every fight asked
/// for, every two kinds of fighter. Otherwise every two of a vanilla
/// creature, one with each keyword that changes what a blocker deals or
/// is dealt (first strike, deathtouch) or who it may block (flying,
/// reach), and each whose combat text acts on what it blocks or damages
/// (Ashmouth Hound's damage, Abattoir Ghoul's life), each also with a
/// second of its name; and a coin-flipper (Creepy Doll), whose every
/// combat is fought over 32 seeds, with each that reads what it destroys
/// (Abattoir Ghoul). Never two legendary creatures of one name, which do
/// not stay together (CR 704.5j).
fn double_blockers<'a>(fighters: &[(&'a Printed, &'a Spec)], every: bool) -> Vec<[(&'a Printed, &'a Spec); 2]> {
    let pool: Vec<(&Printed, &Spec)> = if every {
        kinds(fighters)
    } else {
        let mut pool: Vec<(&Printed, &Spec)> = Vec::new();
        for k in [None, Some(Keyword::FirstStrike), Some(Keyword::Deathtouch), Some(Keyword::Flying), Some(Keyword::Reach)] {
            let kind = fighters.iter().copied().find(|(c, s)| s.statics.is_empty() && s.combat == CombatText::default()
                && k.map_or(c.keywords().is_empty(), |k| c.keywords() == [k]));
            pool.extend(kind.filter(|p| !pool.iter().any(|q| q.0.name == p.0.name)));
        }
        pool.extend(fighters.iter().copied().filter(|(_, s)| s.combat.block_damage.is_some() || s.combat.gains_life_when_what_it_damaged_dies));
        pool
    };
    let mut pairs: Vec<[(&Printed, &Spec); 2]> = pool.iter().enumerate()
        .flat_map(|(i, &first)| pool[i..].iter().map(move |&second| [first, second]))
        .filter(|[x, y]| x.0.name != y.0.name || !x.0.type_line.contains("Legendary"))
        .collect();
    if !every {
        for &flipper in fighters.iter().filter(|(_, s)| s.combat.flips_to_destroy_what_it_damages) {
            pairs.extend(fighters.iter().filter(|(_, s)| s.combat.gains_life_when_what_it_damaged_dies).map(|&reader| [reader, flipper]));
        }
    }
    pairs
}

/// `a` attacking, blocked by both of `b` if both may block it: the engine
/// must offer each the block exactly when evasion allows it, and end the
/// combat every way the reference does. The number of combats compared,
/// and what disagrees.
fn double_block(registry: &CardRegistry, state: &GameState, world: &World, a: ObjectId, b: &[ObjectId], name: &str) -> (usize, Vec<String>) {
    let mut failures = Vec::new();
    let am = &world.permanents[&a];
    let asked = combat_questions(state, registry, a);
    // Whether it may attack at all is the keyword test's.
    if !asked.eligible.contains(&a) {
        return (0, failures);
    }
    let Some((legal_blocks, _)) = asked.blocks else {
        failures.push(format!("{name}: no blockers were asked for"));
        return (0, failures);
    };
    let mut all = true;
    for id in b {
        let may = legal_blocks.get(id).is_some_and(|v| v.contains(&a));
        let allows = evasion_allows(am, &world.permanents[id]);
        if may != allows {
            failures.push(format!("{name}: {} may block {may}, and the text says {allows}", world.permanents[id].name.as_deref().unwrap_or("?")));
            return (0, failures);
        }
        all &= may;
    }
    if !all {
        return (0, failures);
    }
    let want = combat_outcomes(world, a, b, &Target::Player(P1));
    let endings = combat_endings(state, registry, world, &(vec![(a, Target::Player(P1))], b.iter().map(|&id| (id, a)).collect()));
    if let Some(why) = disagreement(&want, &endings, registry) {
        failures.push(format!("{name}: {why}"));
    }
    (1, failures)
}

/// Every fight of [`every_keyword_creature_fights_as_its_keywords_say`]
/// that a creature standing by on either side changes, out of combat: each
/// fighter with a static ability, and a creature of each subtype a static
/// asks its controller for (Angelic Overseer's Human). A lord's bonus,
/// granted keywords, a count of opposing creatures: the engine must carry
/// each into combat damage and the state-based actions after it, and drop
/// it when what it depends on leaves (CR 611.3a, 613.4c, 704.3).
#[test]
fn every_static_reaches_the_combats_it_changes() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let backs = back_faces(&cards);
    let fighters = fighters(&cards, &backs);
    let mut standing: Vec<(&Printed, &Spec)> = fighters.iter().copied()
        .filter(|(_, s)| !s.statics.is_empty() || s.combat.counters_on_yours.is_some())
        .collect();
    for (_, spec) in standing.clone() {
        for st in &spec.statics {
            if let Static::IfYouControl { subtype, .. } = st {
                standing.push(fighters.iter().copied()
                    .find(|(c, s)| s.statics.is_empty() && c.types().1.contains(subtype))
                    .expect("a creature of that subtype to stand by"));
            }
        }
    }
    let (combats, failures) = standing_fights(&registry, &fighters, &standing, None);
    assert!(combats > 0);
    assert!(failures.is_empty(), "{} of {combats} combats disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
    println!("{combats} combats with a creature standing by agree with the text");
}

/// The same with each Equipment the grammar reads on the combatant of
/// either side: what it gives the creature it is on reaches combat, and
/// the Equipment stays when that creature dies (CR 301.5, 704.5n).
#[test]
fn every_equipment_reaches_the_combats_it_is_in() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let backs = back_faces(&cards);
    let fighters = fighters(&cards, &backs);
    let standing: Vec<(&Printed, &Spec)> = cards.iter()
        .filter(|(c, s)| c.type_line.contains("Equipment") && (!s.statics.is_empty() || s.combat != CombatText::default()))
        .map(|(c, s)| (c, s))
        .collect();
    let (combats, failures) = standing_fights(&registry, &fighters, &standing, probes(&fighters).as_deref());
    assert!(combats > 0);
    assert!(failures.is_empty(), "{} of {combats} combats disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
    println!("{combats} combats with an Equipment agree with the text");
}

/// The same with each Aura the grammar reads on the combatant of either
/// side, or on its player: what it gives the creature, and what it stops
/// or makes it do, reach combat: "can't attack or block", "attacks each
/// combat if able", combat damage to and by it prevented (CR 508.1c-d,
/// 509.1b, 615.1); and the Aura goes to the graveyard when its creature
/// dies (704.5m).
#[test]
fn every_aura_reaches_the_combats_it_is_in() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let backs = back_faces(&cards);
    let fighters = fighters(&cards, &backs);
    let standing: Vec<(&Printed, &Spec)> = cards.iter()
        .filter(|(_, s)| s.enchants && (!s.statics.is_empty() || s.combat != CombatText::default()))
        .map(|(c, s)| (c, s))
        .collect();
    let (combats, failures) = standing_fights(&registry, &fighters, &standing, probes(&fighters).as_deref());
    assert!(combats > 0);
    assert!(failures.is_empty(), "{} of {combats} combats disagree with the text:\n  {}", failures.len(), failures.join("\n  "));
    println!("{combats} combats with an Aura agree with the text");
}

/// A creature spell with Flash can be cast whenever its controller has
/// priority, and one without only in their own main phase with the stack
/// empty (CR 702.8a, 307.1): on the opponent's turn, with priority passed
/// to the caster, exactly the Flash creatures are offered.
#[test]
fn flash_is_exactly_the_creatures_that_print_it() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut wrong = Vec::new();
    let mut flash = 0;
    for (card, spec) in cards.iter().filter(|(c, s)| s.permanent && c.has_type("Creature")) {
        let (mut state, _) = board(&registry, &cache);
        // The opponent's precombat main phase; they have passed, so the
        // caster holds priority with the stack empty.
        state.active_player = P1;
        state.priority_player = Some(P0);
        state.consecutive_passes = 1;
        let spell = spell_in_hand(&mut state, &registry, &card.name, P0);
        fund(&mut state, P0, &mana_cost(&card.mana_cost).expect("read"), 0);
        let offered = engine::legal_actions(&state, &registry).castable_spells.iter().any(|c| c.object_id == spell);
        flash += usize::from(spec.flash);
        if offered != spec.flash {
            wrong.push(format!("{}: {} on the opponent's turn, and its text {} Flash",
                card.name, if offered { "offered" } else { "not offered" }, if spec.flash { "has" } else { "does not have" }));
        }
    }
    assert!(flash > 0, "the pool has a Flash creature to check");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A land played from hand enters tapped exactly when its text says (CR
/// 614.1d; the caster controls a Plains and no other land), and every
/// permanent with mana abilities, tapped for mana every way the engine
/// offers, makes exactly the mana its text says, one option of one ability
/// per tap, having paid that ability's cost (CR 106.1, 305.6, 605): any
/// mana it costs out of a floating {C}, and any card it mills from the top
/// of the library. A creature that came under its controller's control
/// this turn cannot be tapped for mana at all (CR 302.6).
#[test]
fn every_readable_mana_ability_makes_what_its_text_says() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, _) = readable(&registry, &cache);
    let mut wrong = Vec::new();
    let mut lands = 0;
    let mut sources = 0;
    for (card, spec) in &cards {
        if spec.mana.is_empty() {
            continue;
        }
        sources += 1;
        let (mut state, mut world) = board(&registry, &cache);
        let id = if let Some(unless) = &spec.land {
            lands += 1;
            let land = spell_in_hand(&mut state, &registry, &card.name, P0);
            let played = engine::submit_action(&state, &Action::PlayLand { object_id: land }, &registry);
            let caster_has = |t: &String| world.permanents.values().any(|m| m.controller == P0 && m.subtypes.contains(t));
            let tapped = unless.as_ref().is_some_and(|types| !types.iter().any(caster_has));
            let obj = played.get_object(land).expect("the land exists");
            if obj.zone != Zone::Battlefield || obj.tapped != tapped {
                wrong.push(format!("{}: {:?}, tapped {}, where its text has it enter {}", card.name, obj.zone, obj.tapped,
                    if tapped { "tapped" } else { "untapped" }));
                continue;
            }
            state = played;
            // Untapped, so it can be tapped for mana every way it allows.
            state.get_object_mut(land).expect("on the battlefield").tapped = false;
            land
        } else {
            named_permanent(&mut state, &registry, &card.name, P0)
        };
        world.permanents.insert(id, Model::printed(card, P0));
        let card_id = state.get_object(id).expect("on the battlefield").card_id;
        if card.has_type("Creature") {
            let mut sick = state.clone();
            sick.get_object_mut(id).expect("on the battlefield").summoning_sick = true;
            let offered = engine::legal_actions(&sick, &registry).actions.iter()
                .any(|a| matches!(a, Action::ActivateManaAbility { object_id, .. } if *object_id == id));
            if offered {
                wrong.push(format!("{}: tapped for mana the turn it came under its controller's control", card.name));
            }
        }
        // A floating {C} pays any ability's {1}.
        let costs = spec.mana.iter().any(|m| m.cost > 0);
        if costs {
            state.get_player_mut(P0).mana_pool.add(ManaType::Colorless, 1);
        }
        // The menu shows one row per card and ability, however many copies
        // are untapped (a second Plains shares the first's row); the row's
        // ability is tapped on this copy.
        let observe_pool = |s: &GameState| -> Vec<(ManaType, u32)> {
            s.get_player(P0).mana_pool.mana.iter().filter(|(_, n)| **n > 0).map(|(t, n)| (*t, *n)).collect()
        };
        let mut made: Vec<(Vec<(ManaType, u32)>, Observed)> = engine::legal_actions(&state, &registry).actions.iter()
            .filter_map(|a| match a {
                Action::ActivateManaAbility { object_id, ability_index }
                    if state.get_object(*object_id).is_some_and(|o| o.card_id == card_id) =>
                    Some(Action::ActivateManaAbility { object_id: id, ability_index: *ability_index }),
                _ => None,
            })
            .map(|a| {
                let after = engine::submit_action(&state, &a, &registry);
                (observe_pool(&after), observe(&after, &registry))
            })
            .collect();
        made.sort();
        let mut want: Vec<(Vec<(ManaType, u32)>, Observed)> = Vec::new();
        for ability in &spec.mana {
            let mut w = world.clone();
            w.permanents.get_mut(&id).expect("on the battlefield").tapped = true;
            for option in &ability.options {
                let mut pool: BTreeMap<ManaType, u32> = BTreeMap::new();
                if costs {
                    pool.insert(ManaType::Colorless, 1 - ability.cost);
                }
                for &(t, n) in option {
                    *pool.entry(t).or_insert(0) += n;
                }
                let made = World { pool: [pool.clone(), BTreeMap::new()], ..w.clone() };
                let pool: Vec<(ManaType, u32)> = pool.into_iter().filter(|(_, n)| *n > 0).collect();
                want.push((pool, made.observed()));
            }
        }
        want.sort();
        if made != want {
            let made_pools: Vec<_> = made.iter().map(|(p, _)| p.clone()).collect();
            let want_pools: Vec<_> = want.iter().map(|(p, _)| p.clone()).collect();
            let detail = made.iter().zip(&want).find(|(m, w)| m.1 != w.1)
                .map(|(m, w)| differences(&m.1, &w.1))
                .unwrap_or_default();
            wrong.push(format!("{}: tapping it makes {made_pools:?}, its text {want_pools:?}\n      {detail}", card.name));
        }
    }
    assert!(lands >= 10, "the basics and the check lands are read");
    assert!(sources > lands, "and sources that are not lands");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_grammar_reads_at_least_as_many_cards_as_it_did() {
    let registry = registry();
    let cache = oracle_cache();
    let (cards, unread) = readable(&registry, &cache);
    let names: Vec<&str> = cards.iter().map(|(c, _)| c.name.as_str()).collect();
    let lost: Vec<&&str> = READ.iter().filter(|n| !names.contains(n)).collect();
    let why: Vec<&(String, String)> = unread.iter().filter(|(n, _)| lost.contains(&&n.as_str())).collect();
    assert!(lost.is_empty(), "the grammar no longer reads {lost:?}: {why:?}");
    println!("read {} of {}: {names:?}", cards.len(), cards.len() + unread.len());
    for (name, why) in &unread {
        println!("  unread {name}: {why}");
    }
}

/// What the engine's library search assumes of the pool: a search that puts
/// what it finds into a hand reveals it (CR 701.20a), so the log every seat
/// is sent names it as revealed (`helpers::finish_library_search`, Caravan
/// Vigil). A card that searched into a hand without revealing would have to
/// name its find to its searcher alone, and the fuzz runner's check of the
/// shared log would flag it.
#[test]
fn every_search_into_a_hand_reveals_what_it_finds() {
    let registry = registry();
    let cache = oracle_cache();
    let mut searching = Vec::new();
    for name in registry.all_names() {
        let Some(card) = cache.get(name) else { continue };
        for face in std::iter::once(card).chain(card.back.as_deref()) {
            for sentence in face.oracle_text.split(['.', '\n']) {
                let s = sentence.to_lowercase();
                if s.contains("search") && s.contains("library") && (s.contains("into your hand") || s.contains("into their hand")) {
                    searching.push((face.name.clone(), s.contains("reveal"), sentence.trim().to_string()));
                }
            }
        }
    }
    let names: Vec<&str> = searching.iter().map(|(n, ..)| n.as_str()).collect();
    for expected in ["Caravan Vigil", "Traveler's Amulet", "Garruk, the Veil-Cursed"] {
        assert!(names.contains(&expected), "{expected} is read as searching into a hand: {names:?}");
    }
    let hidden: Vec<_> = searching.iter().filter(|(_, reveals, _)| !reveals).collect();
    assert!(hidden.is_empty(), "a search into a hand that does not reveal what it finds: {hidden:?}");
}

/// The grammar reads what it is meant to, on text written out here, so a
/// template that silently stopped matching is caught even if no card in the
/// pool uses it any more.
#[test]
fn the_grammar_reads_its_templates() {
    let card = |name: &str, text: &str| Printed {
        name: name.to_string(),
        mana_cost: "{R}".to_string(),
        type_line: "Instant".to_string(),
        oracle_text: text.to_string(),
        power: None,
        toughness: None,
        back: None,
        color_indicator: Vec::new(),
    };
    let spec = read(&card("Bolt", "Bolt deals 3 damage to any target.")).unwrap();
    assert_eq!(spec.slots, vec![Slot::Any]);
    assert_eq!(spec.effects, vec![Effect::Damage { amount: 3, slot: 0 }]);

    let spec = read(&card("X", "Destroy target non-Vampire, non-Werewolf, non-Zombie creature.")).unwrap();
    let Slot::Permanent(Filter(clauses)) = &spec.slots[0] else { panic!("a permanent slot") };
    assert_eq!(clauses[0].head.as_deref(), Some("creature"));
    assert_eq!(clauses[0].not_types, vec!["Vampire", "Werewolf", "Zombie"]);

    let spec = read(&card("X", "Create thirteen tapped 2/2 black Zombie creature tokens.")).unwrap();
    assert_eq!(spec.effects, vec![Effect::Tokens {
        n: 13, power: 2, toughness: 2, colors: vec![Color::Black], subtypes: vec!["Zombie".to_string()],
        keywords: vec![], tapped: true, per_creature_card: false, half_of: None,
    }]);

    let spec = read(&card("X", "Exile target creature. Its controller gains life equal to its power.")).unwrap();
    assert_eq!(spec.effects, vec![Effect::Exile { slot: 0 }, Effect::ControllerGainsLifeEqualToPower { slot: 0 }]);

    let spec = read(&card("X", "Target creature you control fights target creature you don't control.")).unwrap();
    assert_eq!(spec.effects, vec![Effect::Fight { a: 0, b: 1 }]);
    let Slot::Permanent(Filter(clauses)) = &spec.slots[1] else { panic!("a permanent slot") };
    assert_eq!(clauses[0].yours, Some(false));

    let spec = read(&card("X", "Put a +1/+1 counter on each of up to two target creatures.")).unwrap();
    assert!(matches!(spec.slots[..], [Slot::UpTo { n: 2, .. }]));

    let spec = read(&card("Volley", "Volley deals 3 damage to any target.\nMorbid — Volley deals 5 damage instead if a creature died this turn.")).unwrap();
    assert_eq!(spec.morbid, Some((0, 5)));

    let spec = read(&card("X", "Vampire creatures you control get +2/+0 and gain first strike until end of turn.")).unwrap();
    let Effect::PumpEach { filter: Filter(clauses), gains, .. } = &spec.effects[0] else { panic!("a group pump") };
    assert_eq!((clauses[0].subtypes.clone(), gains.clone()), (vec!["Vampire".to_string()], vec![Keyword::FirstStrike]));

    let spec = read(&card("X", "Return target nonlegendary creature card from your graveyard to the battlefield with a -1/-1 counter on it.")).unwrap();
    assert_eq!(spec.effects, vec![Effect::Reanimate { slot: 0, minus_counter: true }]);

    let slayer = Printed {
        oracle_text: "When this creature enters, you may destroy target Vampire, Werewolf, or Zombie.".to_string(),
        type_line: "Creature — Human Soldier".to_string(),
        ..card("Slayer", "")
    };
    let trigger = *read_creature(&slayer).unwrap().etb.expect("an enters trigger");
    assert!(trigger.optional && !trigger.if_morbid);
    let Slot::Permanent(Filter(clauses)) = &trigger.spec.slots[0] else { panic!("a permanent slot") };
    let heads: Vec<Option<String>> = clauses.iter().map(|c| c.head.clone()).collect();
    assert_eq!(heads, ["Vampire", "Werewolf", "Zombie"].map(|h| Some(h.to_string())), "three alternatives, not one with qualifiers");

    let devils = Printed { oracle_text: "When this creature dies, it deals 3 damage to any target.".to_string(), ..slayer.clone() };
    let dies = read_creature(&devils).unwrap().dies.expect("a dies trigger");
    assert_eq!((dies.spec.slots.clone(), dies.spec.effects.clone()), (vec![Slot::Any], vec![Effect::Damage { amount: 3, slot: 0 }]));
    let hunter = Printed { oracle_text: "When this creature enters, you may exile another target creature.".to_string(), ..slayer.clone() };
    let etb = read_creature(&hunter).unwrap().etb.expect("an enters trigger");
    let Slot::Permanent(Filter(clauses)) = &etb.spec.slots[0] else { panic!("a permanent slot") };
    assert!(clauses[0].other, "\"another\" excludes the source");

    let aura = |text: &str| Printed { oracle_text: text.to_string(), type_line: "Enchantment — Aura".to_string(), ..card("Aura", "") };
    let flight = read_enchantment(&aura("Enchant creature\nEnchanted creature gets +2/+2 and has flying.")).unwrap();
    assert!(flight.enchants);
    assert_eq!(flight.statics, vec![Static::Enchanted { power: 2, toughness: 2, has: vec![Keyword::Flying], per: None, if_subtype: None }]);
    let hold = read_enchantment(&aura("Enchant player\nCreatures enchanted player controls get -1/-1.")).unwrap();
    assert_eq!(hold.slots, vec![Slot::Player]);
    assert!(matches!(hold.statics[..], [Static::Group { enchanted_player: true, power: -1, toughness: -1, .. }]));
    let virtue = read_enchantment(&Printed { type_line: "Enchantment".to_string(), ..aura("Creature tokens you control get +1/+1 and have vigilance.") }).unwrap();
    let [Static::Group { filter: Filter(clauses), has, .. }] = &virtue.statics[..] else { panic!("one group static") };
    assert!(clauses[0].token && has == &vec![Keyword::Vigilance]);
    let pacifism = read_enchantment(&aura("Enchant creature\nEnchanted creature can't attack or block.")).unwrap();
    assert_eq!(pacifism.statics, vec![Static::Restricts { group: false, what: vec![Restriction::CantAttack, Restriction::CantBlock], unless_subtype: None }]);
    let bonds = read_enchantment(&aura("Enchant creature\nEnchanted creature gets +2/+2 as long as it's a Human. Otherwise, it can't attack or block.")).unwrap();
    assert!(matches!(&bonds.statics[..], [Static::Enchanted { power: 2, toughness: 2, if_subtype: Some(h), .. },
        Static::Restricts { unless_subtype: Some(u), .. }] if h == "Human" && u == "Human"));
    let claustrophobia = read_enchantment(&Printed { name: "Claustrophobia".to_string(),
        ..aura("Enchant creature\nWhen this Aura enters, tap enchanted creature.\nEnchanted creature doesn't untap during its controller's untap step.") }).unwrap();
    assert_eq!(claustrophobia.etb.expect("an enters trigger").spec.slots, vec![Slot::EnchantedCreature]);
    assert!(read_enchantment(&aura("Enchant creature\nEnchanted creature can't block unless it's a Human.")).is_err());

    let lord = creature_static("Other Spirit creatures you control get +1/+0.").expect("a group static");
    let Static::Group { filter: Filter(clauses), power: 1, toughness: 0, .. } = &lord else { panic!("+1/+0 to a group") };
    assert!(clauses[0].other && clauses[0].yours == Some(true) && clauses[0].subtypes == ["Spirit"], "\"Other\" excludes the source");
    let scarecrow = creature_static("Creatures with flying your opponents control get -1/-0.").expect("a group static");
    let Static::Group { filter: Filter(clauses), power: -1, .. } = &scarecrow else { panic!("-1/-0 to a group") };
    assert!(clauses[0].with == [Keyword::Flying] && clauses[0].yours == Some(false));
    assert!(matches!(creature_static("This creature gets +1/+1 for each creature your opponents control."),
        Some(Static::PerEach { power: 1, toughness: 1, .. })));
    assert_eq!(creature_static("As long as you control a Human, this creature has hexproof and indestructible."),
        Some(Static::IfYouControl { subtype: "Human".to_string(), has: vec![Keyword::Hexproof, Keyword::Indestructible] }));
    assert!(creature_static("Whenever this creature attacks or blocks, other Humans you control get +1/+1 until end of turn.").is_none());

    let watcher = |text: &str| read_creature(&Printed { oracle_text: text.to_string(), ..slayer.clone() }).unwrap().watch.expect("a trigger on deaths");
    let mob = watcher("Whenever another creature you control dies, put a +1/+1 counter on this creature.");
    assert!(mob.dying.0[0].other && mob.dying.0[0].yours == Some(true));
    assert_eq!(mob.trigger.spec.effects, vec![Effect::PlusCounters { slot: 0, n: 1 }]);
    assert_eq!(mob.trigger.spec.slots, vec![Slot::This]);
    let noble = watcher("Whenever this creature or another creature dies, target player loses 1 life and you gain 1 life.");
    assert!(!noble.dying.0[0].other, "\"this creature or another\" is every creature");
    assert_eq!(noble.trigger.spec.effects, vec![Effect::LoseLife { slot: 0, n: 1 }, Effect::GainLife { n: 1 }]);
    assert_eq!(watcher("Whenever another Human creature dies, put a +1/+1 counter on this creature.").dying.0[0].subtypes, ["Human"]);

    let demon = read_upkeep("At the beginning of your upkeep, target player draws a card and loses 1 life.").expect("an upkeep trigger");
    assert!(!demon.enchanted_player);
    assert_eq!(demon.trigger.spec.effects, vec![Effect::PlayerDraws { slot: 0, n: 1 }, Effect::LoseLife { slot: 0, n: 1 }]);
    let tome = read_upkeep("At the beginning of enchanted player's upkeep, that player mills two cards.").expect("an upkeep trigger");
    assert!(tome.enchanted_player);
    assert_eq!(tome.trigger.spec.slots, vec![Slot::EnchantedPlayer { or_planeswalker: false }]);
    let heart = read_upkeep("At the beginning of enchanted player's upkeep, this Aura deals 1 damage to that player or a planeswalker that player controls.").expect("an upkeep trigger");
    assert_eq!(heart.trigger.spec.slots, vec![Slot::EnchantedPlayer { or_planeswalker: true }]);
    let angel = read_upkeep("At the beginning of your upkeep, return target Spirit card from your graveyard to your hand.").expect("an upkeep trigger");
    assert!(matches!(&angel.trigger.spec.slots[..], [Slot::GraveyardCard { yours: true, .. }]));

    let equipment = |text: &str| read_artifact(&Printed { oracle_text: text.to_string(), type_line: "Artifact — Equipment".to_string(), ..card("Gear", "") });
    let dagger = equipment("Equipped creature gets +2/+0.\nAs long as equipped creature is a Human, it gets an additional +1/+0.\nEquip {2}").unwrap();
    assert_eq!(dagger.statics, vec![
        Static::Enchanted { power: 2, toughness: 0, has: vec![], per: None, if_subtype: None },
        Static::Enchanted { power: 1, toughness: 0, has: vec![], per: None, if_subtype: Some("Human".to_string()) },
    ]);
    let [equip] = &dagger.activated[..] else { panic!("one ability, equip") };
    assert!(equip.sorcery && equip.index == 0 && equip.mana.mana_value() == 2 && equip.spec.effects == [Effect::Attach { slot: 0 }]);
    let pike = equipment("Equipped creature has first strike and gets +X/+0, where X is the number of instant and sorcery cards in your graveyard.\nEquip {2}").unwrap();
    assert_eq!(pike.statics, vec![Static::Enchanted { power: 1, toughness: 0, has: vec![Keyword::FirstStrike], per: Some(Per::InstantAndSorceryCards), if_subtype: None }]);
    assert!(read_activated("Sacrifice this creature: Target player draws a card. Activate only as a sorcery.", 0).unwrap().sorcery);

    let wolf = read_activated("{2}{G}: This creature gets +2/+2 until end of turn. Activate only once each turn.", 0).unwrap();
    assert!(wolf.once_each_turn && !wolf.tap && wolf.spec.slots == vec![Slot::This]);
    let fox = read_activated("{1}{W}, Sacrifice this creature: Exile target enchantment.", 0).unwrap();
    assert!(fox.sacrifice_self && fox.mana.mana_value() == 2);
    let drownyard = read_land(&Printed {
        type_line: "Land".to_string(),
        ..card("Drownyard", "{T}: Add {C}.\n{1}{U}{B}, {T}: Target player mills three cards.")
    }).unwrap();
    assert_eq!(drownyard.activated[0].index, 1, "the mana ability is index 0");
    let vigil = read(&card("Caravan Vigil", "Search your library for a basic land card, reveal it, put it into your hand, then shuffle.\nMorbid — You may put that card onto the battlefield instead of putting it into your hand if a creature died this turn.")).unwrap();
    assert_eq!(vigil.effects, vec![Effect::SearchForBasicLand { of: None, to_battlefield: false, morbid_battlefield: true }]);
    let quarter = read_activated("{T}, Sacrifice this land: Destroy target land. Its controller may search their library for a basic land card, put it onto the battlefield, then shuffle.", 1).unwrap();
    assert_eq!(quarter.spec.effects, vec![Effect::Destroy { slot: 0 }, Effect::SearchForBasicLand { of: Some(0), to_battlefield: true, morbid_battlefield: false }]);
    let mut geist = CombatText::default();
    geist.read("Whenever ~ attacks, create a 4/4 white Angel creature token with flying that's tapped and attacking. Exile that token at end of combat.").unwrap();
    assert_eq!(geist.on_attack_tokens, Some(AttackTokens { power: 4, toughness: 4, colors: vec![Color::White], subtypes: vec!["Angel".to_string()],
        keywords: vec![Keyword::Flying], per_creature_card: false, exile_at_end_of_combat: true }));
    let mut cagebreakers = CombatText::default();
    cagebreakers.read("Whenever this creature attacks, create a 2/2 green Wolf creature token that's tapped and attacking for each creature card in your graveyard.").unwrap();
    assert!(cagebreakers.on_attack_tokens.is_some_and(|t| t.per_creature_card && !t.exile_at_end_of_combat));
    let mut hound = CombatText::default();
    hound.read("Whenever this creature blocks or becomes blocked by a creature, this creature deals 1 damage to that creature.").unwrap();
    assert_eq!(hound.block_damage, Some(1));
    assert!(CombatText::default().read("Whenever this creature attacks, create a 1/1 white Spirit creature token with flying.").is_none(),
        "a token that does not enter attacking is another template");

    let cathar = read_creature(&Printed { oracle_text: "When this creature dies, put a +1/+1 counter on target creature you control. If that creature is a Human, put two +1/+1 counters on it instead.".to_string(), ..slayer.clone() }).unwrap();
    assert_eq!(cathar.dies.expect("a dies trigger").spec.effects, vec![Effect::PlusCountersIfSubtype { slot: 0, n: 1, subtype: "Human".to_string(), n_if: 2 }]);
    let laurels = read_activated("{3}{G}: Target creature gets +X/+X until end of turn, where X is the number of creatures you control.", 0).unwrap();
    assert!(matches!(&laurels.spec.effects[..], [Effect::PumpPerCount { power: 1, toughness: 1, .. }]));
    assert_eq!(read(&card("X", "Add {R}{R}{R}.")).unwrap().effects, vec![Effect::AddMana(vec![(ManaType::Red, 3)])]);

    let Some(Static::Group { filter: Filter(clauses), has, .. }) = creature_static("Werewolves you control have menace.") else { panic!("a group static") };
    assert_eq!((clauses[0].head.as_deref(), has), (Some("Werewolf"), vec![Keyword::Menace]), "a plural subtype is its singular");
    let Some(Static::Group { filter: Filter(clauses), .. }) = creature_static("Attacking creatures you control get +1/+0.") else { panic!("a group static") };
    assert!(clauses[0].attacking && clauses[0].subtypes.is_empty(), "\"Attacking\" qualifies; it is not a subtype");
    let terror = Printed { name: "Terror of Kruin Pass".to_string(), oracle_text: "Double strike\nWerewolves you control have menace.\nAt the beginning of each upkeep, if a player cast two or more spells last turn, transform this creature.".to_string(), ..slayer.clone() };
    assert_eq!(back_face_reads(&terror).expect("a back face").statics.len(), 1);

    let blood = read(&card("X", "Gain control of target creature until end of turn. Untap it. It gains trample and haste until end of turn.")).unwrap();
    assert_eq!(blood.effects, vec![Effect::GainControl { slot: 0, until_end_of_turn: true }, Effect::Tap { slot: 0, tapped: false },
        Effect::Pump { slot: 0, power: 0, toughness: 0, gains: vec![Keyword::Trample, Keyword::Haste] }]);

    let mut tribute = Spec::default();
    for sentence in ["Target opponent sacrifices a creature of their choice. ", "You gain life equal to that creature's toughness."] {
        tribute.sentence(sentence).unwrap();
    }
    assert_eq!((tribute.slots, tribute.effects), (vec![Slot::Opponent],
        vec![Effect::SacrificeOfTheirChoice { slot: 0 }, Effect::GainLifeEqualToSacrificedToughness]));
    let mut rest = Spec::default();
    assert!(rest.sentence("Destroy the rest.").is_none(), "\"the rest\" needs a choice before it");
    let disciple = read_activated("{1}, Sacrifice a creature: You gain life equal to the sacrificed creature's toughness.", 0).unwrap();
    assert_eq!((disciple.sacrifice, disciple.spec.effects), (Some(Sacrifice::AnyCreature), vec![Effect::GainLifeEqualToSacrificedToughness]));
    assert!(read_activated("{W}{U}, {T}, Exile a creature card from your graveyard: Create a 1/1 white Spirit creature token with flying.", 1).unwrap().exile_creature_card);
    let grime = read_watch("Whenever a nontoken creature you control dies, put a slime counter on this enchantment, then create a green Ooze creature token with \"This token's power and toughness are each equal to the number of slime counters on ~.\"").unwrap();
    assert_eq!(grime.trigger.spec.effects, vec![
        Effect::NamedCounter { slot: 0, kind: "slime".to_string() },
        Effect::TokenSizedByCounters { colors: vec![Color::Green], subtypes: vec!["Ooze".to_string()], kind: "slime".to_string() },
    ]);
    assert!(matches!(&grime.dying.0[..], [c] if c.nontoken && c.yours == Some(true) && c.head.as_deref() == Some("creature")));
    assert!(filter("nontoken Zombie").is_some_and(|f| f.0[0].nontoken && f.0[0].head.as_deref() == Some("Zombie")));
    let brink = read_activated("Exile a creature card from your graveyard and pay its mana cost: Create a token that's a copy of that card. Activate only as a sorcery.", 0).unwrap();
    assert!(brink.exile_creature_card && brink.pays_the_exiled_cards_cost && brink.sorcery && brink.mana.symbols.is_empty());
    assert_eq!(brink.spec.effects, vec![Effect::TokenCopyOfTheExiledCard]);
    assert!(read_activated("{2}: Create a token that's a copy of that card.", 0).is_none(), "no card to copy without one exiled");
    assert!(read_activated("{1}, Sacrifice two creatures: Draw a card.", 0).is_none());

    assert_eq!(Additional::read("As an additional cost to cast this spell, sacrifice a creature."), Some(Additional::SacrificeCreature));
    assert_eq!(Additional::read("As an additional cost to cast this spell, exile two creature cards from your graveyard."), Some(Additional::ExileCreatureCards(2)));
    assert_eq!(Additional::read("As an additional cost to cast this spell, exile a creature card from your graveyard."), Some(Additional::ExileCreatureCards(1)));
    assert_eq!(Additional::read("As an additional cost to cast this spell, exile X cards from your graveyard."), Some(Additional::ExileXCards));
    let mut play = Spec::default();
    play.sentence("~ deals X damage to any target.").unwrap();
    assert_eq!((play.slots, play.effects), (vec![Slot::Any], vec![Effect::DamageX { slot: 0 }]));
    let run = read_activated("{X}{R}{G}, {T}: Target creature gets +X/+0 and gains trample until end of turn.", 1).unwrap();
    assert!(run.tap && run.mana.symbols.contains(&ManaSymbol::X));
    assert_eq!(run.spec.effects, vec![Effect::PumpX { slot: 0, power: 1, toughness: 0, gains: vec![Keyword::Trample] }]);

    let grotto = ManaAbility::read("{1}, {T}: Add one mana of any color.").unwrap();
    assert_eq!((grotto.cost, grotto.options.len()), (1, 5));
    assert_eq!(ManaAbility::read("{T}: Add {C}{C}.").unwrap().options, vec![vec![(ManaType::Colorless, 2)]]);
    assert!(ManaAbility::read("{T}, Mill a card: Add {C}.").is_none(), "it moves a card from a library (CR 605.1a)");
    let assistant = read_activated("{T}, Mill a card: Add {C}.", 0).unwrap();
    assert!(assistant.tap && assistant.mill == 1);
    assert_eq!(assistant.spec.effects, vec![Effect::AddMana(vec![(ManaType::Colorless, 1)])]);
    assert_eq!(ManaAbility::read("{T}: Add {R} or {W}.").unwrap().indices(), 2);
    assert!(ManaAbility::read("{2}{G}: This creature gets +2/+2 until end of turn.").is_none());

    let viper = Printed { oracle_text: "Flash\nDeathtouch".to_string(), type_line: "Creature — Snake".to_string(), ..card("Viper", "") };
    assert!(read_creature(&viper).is_ok_and(|s| s.permanent && s.flash));
    let interloper = Printed { oracle_text: "Flying\nThis creature can't block.".to_string(), ..viper.clone() };
    assert!(read_creature(&interloper).is_ok_and(|s| s.combat.cant_block));
    let inquisitor = Printed { oracle_text: "First strike, vigilance\nProtection from Vampires, from Werewolves, and from Zombies".to_string(), ..viper.clone() };
    assert_eq!(read_creature(&inquisitor).unwrap().combat.protection_from, vec!["Vampire", "Werewolf", "Zombie"]);
    assert_eq!(Printed { oracle_text: "Defender, protection from Zombies".to_string(), ..viper.clone() }.keywords(), vec![Keyword::Defender]);
    let gargoyle = Printed { oracle_text: "Defender\nThis creature has indestructible as long as it has defender.\n{1}: Until end of turn, this creature loses defender and gains flying.".to_string(), ..viper.clone() };
    let gargoyle = read_creature(&gargoyle).unwrap();
    assert_eq!(gargoyle.statics, vec![Static::AsLongAsItHas { keyword: Keyword::Defender, has: vec![Keyword::Indestructible] }]);
    assert_eq!(gargoyle.activated[0].spec.effects, vec![Effect::LoseAndGain { slot: 0, loses: vec![Keyword::Defender], gains: vec![Keyword::Flying] }]);
    let apprentice = Printed { oracle_text: "{1}{U}, {T}: Create a 2/2 blue Homunculus creature token, then sacrifice a creature.".to_string(), ..viper.clone() };
    assert_eq!(read_creature(&apprentice).unwrap().activated[0].spec.effects.last(), Some(&Effect::SacrificeACreature));
    let priest = Printed { oracle_text: "Morbid — {T}, Tap two untapped creatures you control: Create a 5/5 black Demon creature token with flying. Activate only if a creature died this turn.".to_string(), ..viper.clone() };
    let priest = &read_creature(&priest).unwrap().activated[0];
    assert!(priest.tap && priest.tap_others == 2 && priest.morbid);
    let summoning = Printed { type_line: "Enchantment".to_string(), oracle_text: "Creature spells you cast cost {2} less to cast.\nCreatures you control get -1/-1.".to_string(), ..viper.clone() };
    assert_eq!(read_enchantment(&summoning).unwrap().creature_spells_cost_less, Some(2));
    assert_eq!(less_generic(&mana_cost("{1}{G}").unwrap(), 2).symbols, vec![ManaSymbol::Colored(Color::Green)]);
    let orb = Printed { type_line: "Artifact".to_string(), oracle_text: "When this artifact enters, destroy all Curses attached to you.\nYou have hexproof.".to_string(), ..viper.clone() };
    let orb = read_artifact(&orb).unwrap();
    assert_eq!((orb.statics, orb.etb.map(|t| t.spec.effects)), (vec![Static::YouHaveHexproof], Some(vec![Effect::DestroyCursesAttachedToYou])));
    let maniac = Printed { oracle_text: "If you would draw a card while your library has no cards in it, you win the game instead.".to_string(), ..viper.clone() };
    assert!(read_creature(&maniac).unwrap().wins_drawing_from_empty_library);
    let lives = Printed { type_line: "Enchantment".to_string(), oracle_text: "If an effect would create one or more tokens under your control, it creates twice that many of those tokens instead.".to_string(), ..viper.clone() };
    assert_eq!(read_enchantment(&lives).unwrap().statics, vec![Static::DoublesYourTokens]);
    let silence = Printed { type_line: "Enchantment".to_string(), oracle_text: "Activated abilities of artifacts can't be activated.".to_string(), ..viper.clone() };
    assert_eq!(read_enchantment(&silence).unwrap().statics, vec![Static::ArtifactAbilitiesCantBeActivated]);
    let storm = Printed { type_line: "Enchantment".to_string(), oracle_text: "You may pay {0} rather than pay the mana cost for Zombie creature spells you cast.".to_string(), ..viper.clone() };
    assert_eq!(read_enchantment(&storm).unwrap().zero_instead_for.as_deref(), Some("Zombie"));
    let nevermore = Printed { type_line: "Enchantment".to_string(), oracle_text: "As this enchantment enters, choose a nonland card name.\nSpells with the chosen name can't be cast.".to_string(), ..viper.clone() };
    assert!(read_enchantment(&nevermore).unwrap().bans_a_chosen_name);
    assert!(read_enchantment(&Printed { oracle_text: "Spells with the chosen name can't be cast.".to_string(), ..nevermore.clone() }).is_err(), "a name never chosen");
    assert_eq!(read(&card("X", "Creatures you control gain protection from non-Human creatures until end of turn.")).unwrap().effects,
        vec![Effect::ProtectionFromNonUntilEndOfTurn { filter: filter("creatures you control").unwrap(), subtype: "Human".to_string() }]);
    assert_eq!(read(&card("X", "Return target exiled card with flashback you own to your hand.")).unwrap().slots,
        vec![Slot::ExiledCard { flashback: true, yours: true }]);
    let chant = read(&card("X", "Choose one —\n• Return target creature card from your graveyard to your hand.\n• Return two target Zombie cards from your graveyard to your hand.")).unwrap();
    assert_eq!(chant.modes.iter().map(|m| m.slots.len()).collect::<Vec<_>>(), vec![1, 2]);
    assert!(read(&card("X", "Choose one —\n• Draw a card.\n• Draw two cards.")).is_err(), "two modes told apart by nothing they target");
    assert_eq!(read(&card("X", "Target player shuffles up to three target cards from their graveyard into their library.")).unwrap().slots,
        vec![Slot::Player, Slot::UpToFromThatPlayersGraveyard { n: 3 }]);
    assert!(read(&card("X", "Each instant and sorcery card in your graveyard gains flashback until end of turn. The flashback cost is equal to its mana cost.\nFlashback {4}{R}")).unwrap().grants_flashback_to_your_graveyard);
    let snapcaster = Printed { oracle_text: "Flash\nWhen this creature enters, target instant or sorcery card in your graveyard gains flashback until end of turn. The flashback cost is equal to its mana cost.".to_string(), ..viper.clone() };
    assert!(read_creature(&snapcaster).unwrap().etb.is_some_and(|t| matches!(t.spec.effects[..], [Effect::GrantFlashback { slot: 0 }])));
    let departed = Printed { oracle_text: "Flying\nAs long as this creature is in your graveyard, each Human creature you control enters with an additional +1/+1 counter on it.".to_string(), ..viper.clone() };
    assert_eq!(read_creature(&departed).unwrap().from_the_graveyard_enters_with_a_counter.as_deref(), Some("Human"));
    let horde = Printed { oracle_text: "This creature enters with a +1/+1 counter on it for each other Zombie you control and each Zombie card in your graveyard.\nIf this creature would be dealt damage, prevent that damage and remove a +1/+1 counter from it.".to_string(), ..viper.clone() };
    let horde = read_creature(&horde).unwrap();
    assert_eq!((horde.enters_with_a_counter_for_each.as_deref(), horde.statics), (Some("Zombie"), vec![Static::DamageRemovesACounterInstead]));
    let mikaeus = Printed { name: "Mikaeus, the Lunarch".to_string(), oracle_text: "Mikaeus enters with X +1/+1 counters on it.\n{T}: Put a +1/+1 counter on Mikaeus.\n{T}, Remove a +1/+1 counter from Mikaeus: Put a +1/+1 counter on each other creature you control.".to_string(), ..viper.clone() };
    let mikaeus = read_creature(&mikaeus).unwrap();
    assert!(mikaeus.enters_with_x_counters && !mikaeus.activated[0].remove_counter && mikaeus.activated[1].remove_counter);
    assert_eq!(read(&card("X", "Create a token that's a copy of target creature you control.")).unwrap().effects, vec![Effect::TokenCopy { slot: 0 }]);
    let essence = Printed { oracle_text: "Creatures you control enter as a copy of this creature.".to_string(), ..viper.clone() };
    assert_eq!(read_creature(&essence).unwrap().statics, vec![Static::CreaturesYouControlEnterAsACopy]);
    let twin = Printed { oracle_text: "You may have this creature enter as a copy of any creature on the battlefield, except it has \"{U}{B}, {T}: Destroy target creature with the same name as this creature.\"".to_string(), ..viper.clone() };
    assert!(read_creature(&twin).unwrap().may_enter_as_a_copy);
    let torch = Printed { type_line: "Artifact — Equipment".to_string(), oracle_text: "Equipped creature can't be blocked by Vampires or Zombies.\nEquipped creature has \"{T}, Sacrifice ~: ~ deals 2 damage to any target.\"\nEquip {1}".to_string(), ..viper.clone() };
    let torch = read_artifact(&torch).unwrap();
    assert_eq!(torch.statics, vec![Static::AttachedNotBlockedBy(vec!["Vampire".to_string(), "Zombie".to_string()])]);
    assert!(torch.grants[0].tap && torch.grants[0].sacrifice_granter && torch.grants[0].index == 1);
    let alchemist = Printed { oracle_text: "If a Zombie you control would deal combat damage to a player, instead that player mills that many cards.\nWhenever a creature card is put into an opponent's graveyard from their library, exile that card and create a 2/2 black Zombie creature token.".to_string(), ..viper.clone() };
    assert_eq!(read_creature(&alchemist).unwrap().statics, vec![Static::MillsInsteadOfCombatDamage("Zombie".to_string()), Static::OpponentsMilledCreaturesBecomeZombies]);
    let doll = Printed { oracle_text: "Indestructible\nWhenever this creature deals combat damage to a creature, flip a coin. If you win the flip, destroy that creature.".to_string(), ..viper.clone() };
    assert!(read_creature(&doll).unwrap().combat.flips_to_destroy_what_it_damages);
    let ghoul = Printed { oracle_text: "First strike\nWhenever a creature dealt damage by this creature this turn dies, you gain life equal to that creature's toughness.".to_string(), ..viper.clone() };
    let ghoul = read_creature(&ghoul).unwrap();
    let study = read_activated("{1}, {T}, Discard a card: Put a study counter on ~.", 0).unwrap();
    assert!(study.discard && study.tap && study.spec.effects == vec![Effect::NamedCounter { slot: 0, kind: "study".to_string() }]);
    let grimoire = read_activated("{T}, Remove three study counters from ~ and sacrifice it: Put all creature cards from all graveyards onto the battlefield under your control. They're black Zombies in addition to their other colors and types.", 1).unwrap();
    assert!(grimoire.tap && grimoire.sacrifice_self && grimoire.remove_named == Some(("study".to_string(), 3)));
    assert_eq!(grimoire.spec.effects, vec![Effect::ReturnAllCreatureCardsAsBlackZombies]);
    let phantasm = read_activated("{1}{U}: This creature's owner shuffles it into their library. If that player does, they reveal cards from the top of that library until a card named ~ is revealed. The player puts that card onto the battlefield and all other cards revealed this way into their graveyard.", 1).unwrap();
    assert!(phantasm.spec.effects == vec![Effect::ShuffleIntoLibraryRevealUntilNamed] && phantasm.mana == mana_cost("{1}{U}").unwrap());
    let witch = Printed { oracle_text: "Deathtouch\nWhen this creature dies, you may search your library for a Curse card, put it onto the battlefield attached to target player, then shuffle.".to_string(), ..viper.clone() };
    let witch = read_creature(&witch).unwrap().dies.expect("a trigger as it dies");
    assert!(witch.optional && witch.spec.slots == vec![Slot::Player]);
    assert_eq!(witch.spec.effects, vec![Effect::SearchForCurseAttachedTo { player: 0 }]);
    let grimgrin = Printed { name: "Grimgrin, Corpse-Born".to_string(), oracle_text: "Grimgrin enters tapped and doesn't untap during your untap step.\nSacrifice another creature: Untap Grimgrin and put a +1/+1 counter on it.\nWhenever Grimgrin attacks, destroy target creature defending player controls, then put a +1/+1 counter on Grimgrin.".to_string(), ..viper.clone() };
    let grimgrin = read_creature(&grimgrin).unwrap();
    assert!(grimgrin.enters_tapped && grimgrin.statics == vec![Static::RestrictsItself { what: vec![Restriction::DoesntUntap] }]);
    assert!(grimgrin.activated[0].sacrifice == Some(Sacrifice::AnotherCreature));
    assert_eq!(grimgrin.activated[0].spec.effects, vec![Effect::Tap { slot: 0, tapped: false }, Effect::PlusCounters { slot: 0, n: 1 }]);
    let attack = grimgrin.combat.on_attack.as_deref().expect("an attack trigger");
    assert_eq!(attack.spec.effects, vec![Effect::Destroy { slot: 0 }, Effect::PlusCounters { slot: 1, n: 1 }]);
    assert!(matches!(&attack.spec.slots[..], [Slot::Permanent(Filter(c)), Slot::This] if c[0].yours == Some(false)));
    assert!(ghoul.combat.gains_life_when_what_it_damaged_dies && ghoul.watch.is_none(), "a combat line, not a watcher of deaths the grammar reads");
    let hunter = Printed { oracle_text: "When this creature enters, you may exile another target creature.\nWhen this creature leaves the battlefield, return the exiled card to the battlefield under its owner's control.".to_string(), ..viper.clone() };
    let hunter = read_creature(&hunter).unwrap();
    assert!(hunter.etb.is_some_and(|t| t.optional) && hunter.dies.is_some_and(|t| t.spec.effects == vec![Effect::ReturnTheExiledCard]));
    let ruinator = Printed { oracle_text: "As an additional cost to cast this spell, exile three creature cards from your graveyard.\nFlying\nYou may cast this card from your graveyard.".to_string(), ..viper.clone() };
    assert!(read_creature(&ruinator).unwrap().castable_from_graveyard);
    let flail = Printed { type_line: "Artifact — Equipment".to_string(), oracle_text: "If equipped creature would deal combat damage, it deals double that damage instead.\nIf another creature would deal combat damage to equipped creature, it deals double that damage to equipped creature instead.\nEquip {2}".to_string(), ..viper.clone() };
    assert_eq!(read_artifact(&flail).unwrap().statics, vec![
        Static::Restricts { group: false, what: vec![Restriction::DoublesCombatDamage], unless_subtype: None },
        Static::Restricts { group: false, what: vec![Restriction::TakesDoubleCombatDamage], unless_subtype: None },
    ]);
    let unread = Printed { oracle_text: "Flying\nThis creature can't be the target of spells.".to_string(), ..viper };
    assert!(read_creature(&unread).is_err());

    let spec = read(&card("X", "Counter target noncreature spell. If that spell is countered this way, exile it instead of putting it into its owner's graveyard.")).unwrap();
    assert_eq!(spec.effects, vec![Effect::Counter { slot: 0, exile: true }]);
    let Slot::Spell(Filter(clauses)) = &spec.slots[0] else { panic!("a spell slot") };
    assert_eq!((clauses[0].head.clone(), clauses[0].not_types.clone()), (None, vec!["creature".to_string()]));

    assert_eq!(read(&card("X", "Counter target spell unless its controller pays {1}. That player discards a card.")).unwrap().effects,
        vec![Effect::CounterUnlessPays { slot: 0, n: 1 }, Effect::ThatPlayerDiscards { slot: 0 }]);
    assert!(read(&card("X", "Counter target spell unless its controller pays {1}{U}.")).is_err(), "a payment of coloured mana is not a template yet");
    assert!(read(&card("X", "Draw a card. That player discards a card.")).is_err(), "that player is the countered spell's controller");
    assert_eq!(read(&card("X", "Draw two cards, then discard a card at random.")).unwrap().effects,
        vec![Effect::Draw { n: 2 }, Effect::DiscardAtRandom { n: 1 }]);
    assert_eq!(read(&card("X", "Return two cards at random from your graveyard to your hand.")).unwrap().effects,
        vec![Effect::ReturnAtRandom { n: 2, filter: None, to_battlefield: false }]);
    assert_eq!(read(&card("X", "Draw two cards, then discard a card.")).unwrap().effects,
        vec![Effect::Draw { n: 2 }, Effect::Discard { n: 1 }]);

    let egg = read_activated("{1}{U}: Put a hatchling counter on this creature. Then if there are five or more hatchling counters on it, remove all of them and transform it.", 0).unwrap();
    assert_eq!(egg.spec.effects, vec![
        Effect::NamedCounter { slot: 0, kind: "hatchling".to_string() },
        Effect::AtCountersRemoveAllAndTransform { slot: 0, kind: "hatchling".to_string(), n: 5 },
    ]);
    assert!(read_activated("{1}: Put a study counter on this creature. Then if there are five or more hatchling counters on it, remove all of them and transform it.", 0).is_none(),
        "the counters counted are the ones put");
    let bat = read_upkeep("At the beginning of your upkeep, you may pay {2}{B}{B}. If you do, transform this creature.").unwrap();
    assert!(bat.trigger.optional && bat.trigger.pay == mana_cost("{2}{B}{B}") && bat.trigger.spec.effects == [Effect::TransformThis { slot: 0 }]);
}

/// The planeswalker grammar reads what it is meant to, on text written out
/// here: the loyalty costs, the transform, and each template the pool's
/// two planeswalkers use, the search only after a sacrifice.
#[test]
fn the_grammar_reads_the_planeswalker_templates() {
    let walker = |subtype: &str, text: &str| Printed {
        name: format!("{subtype} of the Test"),
        mana_cost: "{2}".to_string(),
        type_line: format!("Legendary Planeswalker \u{2014} {subtype}"),
        oracle_text: text.to_string(),
        power: None,
        toughness: None,
        back: None,
        color_indicator: Vec::new(),
    };
    let w = read_planeswalker(&walker("Ajani", "When Ajani has two or fewer loyalty counters on him, transform him.\n+1: Each player discards a card.\n\u{2212}2: Target player sacrifices a creature.\n0: Ajani deals 3 damage to target creature. That creature deals damage equal to its power to him.")).unwrap();
    assert_eq!(w.transforms_at, Some(2));
    assert_eq!(w.abilities.iter().map(|a| a.change).collect::<Vec<_>>(), vec![1, -2, 0]);
    assert_eq!(w.abilities[0].spec.effects, vec![Effect::EachPlayerDiscards]);
    assert_eq!(w.abilities[1].spec.slots, vec![Slot::Player]);
    assert_eq!(w.abilities[1].spec.effects, vec![Effect::SacrificeOfTheirChoice { slot: 0 }]);
    assert_eq!(w.abilities[2].spec.effects, vec![Effect::Damage { amount: 3, slot: 0 }, Effect::ItsPowerToThis { slot: 0 }]);
    let w = read_planeswalker(&walker("Bob", "\u{2212}1: Sacrifice a creature. If you do, search your library for a creature card, reveal it, put it into your hand, then shuffle.\n\u{2212}3: Creatures you control gain trample and get +X/+X until end of turn, where X is the number of creature cards in your graveyard.\n\u{2212}6: Separate all permanents target player controls into two piles. That player sacrifices all permanents in the pile of their choice.")).unwrap();
    assert_eq!(w.transforms_at, None);
    assert_eq!(w.abilities[0].spec.effects, vec![Effect::SacrificeACreature, Effect::IfSacrificedSearchForCreatureCard]);
    assert!(matches!(&w.abilities[1].spec.effects[..], [Effect::PumpEachPerCreatureCard { gains, .. }] if *gains == vec![Keyword::Trample]));
    assert_eq!(w.abilities[2].spec.slots, vec![Slot::Player]);
    assert_eq!(w.abilities[2].spec.effects, vec![Effect::PilesSacrificed { slot: 0 }]);
    // "If you do" reads only after the sacrifice it asks about.
    assert!(read_planeswalker(&walker("Bob", "+1: If you do, search your library for a creature card, reveal it, put it into your hand, then shuffle.")).is_err());
    // A cost the grammar does not know is not read as another.
    assert!(read_planeswalker(&walker("Bob", "X: Each player discards a card.")).is_err());
    assert!(read_planeswalker(&Printed { type_line: "Sorcery".to_string(), ..walker("Bob", "Each player discards a card.") }).is_err());
}
