//! A card taken through the game as the engine plays it, nothing stood in
//! for: cast from where its owner casts it (CR 601.2: its targets checked,
//! its costs paid, the spell put on the stack), each player passing in
//! turn (117.3-117.4), resolved off the stack (608.2: its targets checked
//! again, what its text says done, the card put where a resolved spell
//! goes), and the state-based actions and triggers that come before each
//! player would receive priority (117.5, 704.3).
//!
//! `proofs::engine_under_card` calls a card's own hook with the engine's
//! actions under it. That shows what the hook does; it does not show that
//! the engine, handed the card in a game, calls that hook with those
//! targets on that state, or what the engine does around it. Here each
//! harness plays the actions the game loop would
//! (`engine::run_game_loop_inner`), each as the loop plays it ([`play`]):
//! `before_priority`; `legal_actions`, and the action only if what it
//! offers has it (`permits`); the action itself by `submit_action_on`
//! (all of `submit_action` but its copy of the game, which is more than
//! symbolic execution gets through, and which `submit_action` is defined
//! as); and `hand_on_priority`, which resolves the top of the stack when
//! every player has passed. Only `format!`, an object's name for the
//! log, the log and the allocator's freeing are taken out, as in
//! `engine_under_card`; and the allocator's growing a list is written out
//! as what it is, a new block with the old one's bytes
//! (`proofs::cards::growing`), where until 2026-12-08 a list that grew
//! was a failure, and seven rows of a sample of 126 failed on a list of
//! the engine's own that did.
//!
//! The cards of a board are cards: the one a row is of, and plain cards
//! (`proofs::plain::Plain`) that print a cost, types, a power and
//! toughness and no text, each made as a game makes a deck's cards
//! (`GameState::create_card`). Until 2026-12-08 they were objects of a
//! card printing nothing with their types and power written onto them,
//! which the engine takes from an object that leaves the battlefield
//! (CR 400.7): the creature Silent Departure returned came to its owner's
//! hand a card of no type and no power, and three rows of that sample
//! failed on it.
//!
//! Until 2026-11-28 a harness named its action to the engine without
//! asking what was on offer: `legal_actions` alone, on a board of three
//! objects, ran out of memory at 11 GB. It did so in the seeded hashing
//! of four small tables it kept in `HashMap`, which are ordered maps
//! now; with them it is a minute's proof
//! (`docs/plans/verification-goals.md` has this and every other
//! measurement these were shaped by).
//!
//! Each row is one case of one card, nothing on its board left to the
//! solver: which player casts, whose the target is, what the target is, a
//! target the card's text does not allow (the engine refuses the cast,
//! 601.2c), the target destroyed in response by a spell of the other
//! player's (608.2b), a flashback cast from the graveyard (702.34a), an
//! amount at none, one and more. What a card's rows cover can be read off
//! their names.
//!
//! Not every row has been proved: `scripts/kani/times.txt` records each
//! one's last result, NOT_RUN for one written and not yet run to a result,
//! and `reports/verification-scoreboard.md` counts them by card. On a
//! machine of 15 GB a spell goes through every pass whether a creature
//! dies of it or not, and so does a cast the engine refuses.
//!
//! These need `scripts/precise-enums.py --wide-pointer-free`, which
//! `scripts/kani-bounded.py` gives every harness of this module: without
//! it the entry a cast puts on the stack is read back as an entry of any
//! kind, and the resolution does not fit in memory.

use crate::actions::{Action, Target};
use crate::cards::{CardBehavior, CardRegistry};
use crate::ids::{CardId, ObjectId, PlayerId};
use crate::proofs::plain::Plain;
use crate::state::GameState;
use crate::types::{CardType, ManaSymbol, ManaType, Step, Zone};

/// One action as a pass of the game loop plays it: what is checked before
/// a player receives priority (CR 117.5); what the engine offers the
/// player it is asking, and its refusal to play an answer it did not
/// offer; the action; and priority handed on (117.3-117.4), the top of
/// the stack resolved if that was the last player's pass.
fn play(state: &mut GameState, registry: &CardRegistry, action: &Action) {
    if TO_BE_REFUSED.load(core::sync::atomic::Ordering::Relaxed) {
        if let Action::CastSpell { object_id, .. } = action {
            let card = state.get_object(*object_id).expect("an object").card_id;
            if card.0 == THE_CARD.load(core::sync::atomic::Ordering::Relaxed) {
                // The cast the row is of, its caster a mana short or
                // the time not one for a sorcery: it is refused, and
                // the game is as it was.
                cast_is_refused_as(state, registry, action.clone());
                // And the row ends here. What its family goes on to
                // ask is of a cast that went through, which this one
                // has just been shown not to; nothing after this line
                // is part of what the row says.
                the_row_ends_here();
            }
        }
    }
    played(state, registry, action);
}

/// Where a row ends before its family's last line ([`play`]). To Kani
/// that is an assumption nothing satisfies: no path goes on from it. Run
/// as a test it unwinds to [`a_row`], which ends the test there.
fn the_row_ends_here() -> ! {
    #[cfg(kani)]
    {
        kani::assume(false);
        unreachable!()
    }
    #[cfg(not(kani))]
    std::panic::resume_unwind(Box::new(TheRowEndsHere))
}

/// What a row run as a test unwinds with where it ends early
/// ([`the_row_ends_here`]).
#[cfg(not(kani))]
struct TheRowEndsHere;

/// A row, run. To Kani each harness is a program of its own and this is
/// the row and nothing more. Run as tests the rows are one program: what
/// a row sets for itself ([`ONE_MANA_SHORT`] and the rest) is first put
/// back to what a program starts with, the rows are run one at a time,
/// and a row that ends early ([`the_row_ends_here`]) ends there, a test
/// that passed; any other panic is the test's failure.
#[cfg(kani)]
fn a_row(row: impl FnOnce()) {
    row();
}

#[cfg(not(kani))]
fn a_row(row: impl FnOnce()) {
    use core::sync::atomic::Ordering::Relaxed;
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    // A row that failed held it as it did: that is no reason for the
    // next to fail.
    let _held = ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    ONE_MANA_SHORT.store(false, Relaxed);
    A_COLOUR_SHORT.store(0, Relaxed);
    COLOUR_LEFT_OUT.store(false, Relaxed);
    TO_BE_REFUSED.store(false, Relaxed);
    AT_ANOTHER_TIME.store(0, Relaxed);
    THE_CARD.store(u32::MAX, Relaxed);
    IN_THE_GAME_LOOP.store(false, Relaxed);
    if let Err(why) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(row)) {
        if !why.is::<TheRowEndsHere>() {
            std::panic::resume_unwind(why);
        }
    }
    assert!(A_COLOUR_SHORT.load(Relaxed) == 0 || COLOUR_LEFT_OUT.load(Relaxed), "the row was never short of its colour");
}

/// [`play`], of every row: the body of the engine's game loop for one
/// decision (`engine::run_game_loop_inner`), line for line. The loop
/// works out what the player may do (`legal_actions`) before it asks
/// them, and plays their answer only if that offer has it (`permits`):
/// an answer it did not offer is not played, and the game is left as it
/// was. That is the engine's one refusal of a spell cast at a time its
/// card type does not allow, of a land played out of turn and of an
/// ability activated when it may not be: `submit_action` does not ask
/// again what time it is. A proof that handed the engine its action
/// without asking what was on offer had a creature card cast in the other
/// player's turn go on the stack.
///
/// What the loop has besides and this has not: it plays the answer on a
/// copy of the game and keeps the copy (`submit_action`, where this is
/// `submit_action_on`, the same function on the game itself), it passes
/// for a player it has nothing worth a decision to offer, and it leaves
/// out of an offer what led a player round a loop (CR 733.3, `engine::
/// loops`), which a row's few actions do not. What it does before it asks
/// anyone is [`to_the_next_decision`].
/// [`play_in_the_game_loop`] is the loop itself.
fn played(state: &mut GameState, registry: &CardRegistry, action: &Action) {
    if IN_THE_GAME_LOOP.load(core::sync::atomic::Ordering::Relaxed) {
        return play_in_the_game_loop(state, registry, action);
    }
    to_the_next_decision(state, registry);
    let legal = crate::engine::legal_actions(state, registry);
    let offered = legal.permits(action);
    // An action that is played is one a seat was asked for: the loop
    // passes for a player it has nothing worth a decision to offer, and
    // such a player is never asked for anything.
    let asked = !offered || matches!(action, Action::PassPriority) || the_loop_asks(state, registry, &legal);
    std::mem::forget(legal);
    assert!(asked);
    if !offered {
        return;
    }
    crate::engine::submit_action_on(state, action, registry);
    crate::engine::hand_on_priority(state, action, 2, registry);
}

/// Whether the game loop asks the player it has come to for a decision,
/// where it would otherwise pass for them: as `engine::
/// run_game_loop_inner` has it, a declaration or a question is theirs to
/// answer, or what it offers them has something other than a pass, a
/// concession and tapping for mana, or they could cast something with the
/// mana they could make, or tapping a creature for its mana would spare it
/// an attack it must make.
fn the_loop_asks(state: &GameState, registry: &CardRegistry, legal: &crate::engine::LegalActions) -> bool {
    legal.combat_prompt.is_some()
        || state.awaiting_action.is_some()
        || legal.actions.iter().any(|a| !matches!(a, Action::PassPriority | Action::Concede | Action::ActivateManaAbility { .. }))
        || state.player_to_act().is_some_and(|player| crate::engine::has_castable_with_potential_mana(state, player, registry)
            || crate::engine::a_mana_tap_would_spare_an_attack(state, player, &legal.actions, registry))
}

/// The engine's game loop from where the game stands to the next time it
/// asks a player for anything, as `engine::run_game_loop_inner` has it:
/// what is checked before a player would receive priority (CR 117.5); and
/// while no player has priority and nothing is asked of one, the step is
/// ended and the next begun, and that checked again. Those are the steps
/// in which no player receives priority, the cleanup step (514.3) and
/// the untap step after it (502.4). Three in a row is as many as there
/// are, and a fourth is a failure.
fn to_the_next_decision(state: &mut GameState, registry: &CardRegistry) {
    crate::engine::before_priority(state, registry);
    for _ in 0..3 {
        if state.priority_player.is_none() && state.awaiting_action.is_none() && !state.is_game_over() {
            // The loop resolves the top of the stack here if there is
            // one; no row leaves a spell there with nobody to pass.
            assert!(state.stack.is_empty());
            crate::engine::advance_step(state, registry);
            crate::engine::before_priority(state, registry);
        }
    }
    assert!(state.priority_player.is_some() || state.awaiting_action.is_some() || state.is_game_over());
}

/// Whether the row is of its card cast for one mana less than its cost
/// ([`one_mana_short`]): set by such a harness before it does anything
/// else, and by no other. The row is then its family's board and its
/// family's cast, with one mana fewer in the caster's pool than the
/// Oracle's cost for the card ([`mana_to_cast`]), and what it asks is
/// that the engine refuses that cast and does nothing ([`play`]).
static ONE_MANA_SHORT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// The colour the row's cost is short of ([`a_colour_short`]), counted
/// from one in the order of the colour pie, or 0: [`mana_for_one_less`]
/// then gives all the mana the cost asks for, one mana of that colour as
/// colourless.
static A_COLOUR_SHORT: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

/// Whether the row has been given a mana of that colour as colourless.
static COLOUR_LEFT_OUT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Whether the row is of a cast of its card the engine is to refuse
/// ([`one_mana_short`], [`a_sorcery_at`]): [`play`] then holds that cast
/// to being refused with the whole game as it was, and the row ends
/// there.
static TO_BE_REFUSED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// When the card a row is of is cast, where that is not its caster's own
/// first main phase ([`an_instant_at`], [`a_sorcery_at`]): 1 for the
/// other player's first main phase, 2 for its caster's own upkeep, the
/// caster holding priority and the stack empty in each ([`a_spell`]).
static AT_ANOTHER_TIME: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

/// The card a row is of: the one [`board`] was given.
static THE_CARD: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(u32::MAX);

/// Whether [`play`] hands its action to the engine's own game loop
/// ([`play_in_the_game_loop`]): set by a harness of [`in_the_game_loop`]
/// before it does anything else, and by no other.
static IN_THE_GAME_LOOP: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// One action played by the engine's own game loop, the harness in the
/// seat and nowhere else: `engine::resume_game_loop`, the loop every
/// runner of a game calls, is given the state and a seat that answers
/// `action` the first time it is asked for a decision and stops the
/// harness the second (`AbandonGame`, as a runner stops a game it has
/// seen enough of). Everything between is the engine's and none of it the
/// harness's: what is checked before a player receives priority, the
/// actions it offers (`legal_actions`), its refusal to play an answer it
/// did not offer, `submit_action` with its copy of the game, and priority
/// handed on.
///
/// The loop passes for a player it offers nothing worth a decision. With
/// `observe_every_submit`, the engine's own setting for a runner that
/// wants to see every action, it asks the seat for those passes too:
/// without it a harness could not stop the game after one decision, and
/// the loop would play on through the turn.
fn play_in_the_game_loop(state: &mut GameState, registry: &CardRegistry, action: &Action) {
    let mut answered = false;
    state.observe_every_submit = true;
    crate::engine::resume_game_loop(state, registry, |_, _, _| {
        if answered {
            Action::AbandonGame
        } else {
            answered = true;
            action.clone()
        }
    });
    assert!(answered);
}

/// A registry of `card`, and a two-player game: the card's id. Every
/// other card of the board is a plain card (`proofs::plain::Plain`),
/// registered as the board is laid: no object of a board here is of a
/// card that prints nothing, with what it is written onto it by the proof.
fn board(card: Box<dyn CardBehavior>) -> (CardRegistry, GameState, CardId) {
    let mut registry = CardRegistry::new();
    let card = registry.the_card(card);
    THE_CARD.store(card.0, core::sync::atomic::Ordering::Relaxed);
    (registry, a_game(), card)
}

/// A registry of no card yet and that game, for a row of the rules: no
/// card is the one a row is of.
fn a_table() -> (CardRegistry, GameState) {
    THE_CARD.store(0, core::sync::atomic::Ordering::Relaxed);
    (CardRegistry::new(), a_game())
}

const TWO: &[crate::types::ManaSymbol] = &[crate::types::ManaSymbol::Generic(2)];
const ONE_AND_BLACK: &[crate::types::ManaSymbol] =
    &[crate::types::ManaSymbol::Generic(1), crate::types::ManaSymbol::Colored(crate::types::Color::Black)];

/// A creature card that prints a 2/2 for {2} and nothing more.
const A_CREATURE_CARD: Plain = Plain {
    name: "Plain Creature", cost: Some(TWO), types: &[CardType::Creature], subtypes: &[],
    power: Some(2), toughness: Some(2), keywords: &[], loyalty: None,
};
/// A sorcery card for {2} that prints no text: a card that is no creature
/// card and no permanent card.
const A_SORCERY_CARD: Plain = Plain { name: "Plain Sorcery", types: &[CardType::Sorcery], power: None, toughness: None, ..A_CREATURE_CARD };
/// An instant card for {1} that prints no text.
const AN_INSTANT_CARD: Plain = Plain {
    name: "Plain Instant", cost: Some(&[crate::types::ManaSymbol::Generic(1)]), types: &[CardType::Instant],
    power: None, toughness: None, ..A_CREATURE_CARD
};

impl CardRegistry {
    /// The card of `behaviour`, registered now if it is not already: as in
    /// the game, a card is registered once, however many copies of it a
    /// board has.
    fn the_card(&mut self, behaviour: Box<dyn CardBehavior>) -> CardId {
        self.get_id_by_name(&behaviour.card_data().name).unwrap_or_else(|| self.register(behaviour))
    }
}

/// A card of the plain card `card` in `zone`, its owner the player
/// `whose`, made as a game's cards are (`GameState::create_card`).
fn a_card_of(state: &mut GameState, registry: &mut CardRegistry, card: Plain, whose: u8, zone: Zone) -> ObjectId {
    let card = card.id_in(registry);
    state.create_card(card, PlayerId(whose), zone, registry)
}

fn a_game() -> GameState {
    let mut state = GameState::new(2);
    state.objects.reserve(24);
    state.until_end_of_turn.reserve(8);
    // Room for 32 events and no more. The list is an action's own (each
    // submitted action clears it), so that is room enough; and with room
    // for 40, an event read back from the list is of a kind symbolic
    // execution does not know, the drop of the list and the collecting of
    // triggers follow every kind for each event, and Doom Blade's cast,
    // resolution and the check before priority after ran out of memory at
    // 11 GB. Measured with one event in an otherwise empty list
    // (2026-11-27): its kind is known with room for 8, 10, 16, 21, 22 and
    // 32, and not with room for 40, 42 or 43.
    state.events.reserve(32);
    state.pending_damage.reserve(4);
    state.end_of_combat_exiles.reserve(2);
    state.stack.reserve(4);
    for p in &mut state.players {
        // Twenty life each: a new game's players start at Commander's forty.
        p.life = 20;
        p.library_order.reserve(6);
        p.graveyard_order.reserve(6);
    }
    state
}

/// How a spell is cast: by which player, and from their hand for its
/// printed cost or from their graveyard for its flashback cost (CR
/// 702.34a).
#[derive(Clone, Copy)]
struct Cast {
    by: u8,
    flashback: bool,
}

const FIRST: Cast = Cast { by: 0, flashback: false };
const SECOND: Cast = Cast { by: 1, flashback: false };
const FLASHBACK: Cast = Cast { by: 0, flashback: true };

/// The mana a cost of these symbols asks for, in `player`'s pool: each
/// coloured pip as that colour, generic mana as colourless. For {X} there
/// is none: how much it is, is announced as the spell is cast (CR 107.3a),
/// and the row that announces it gives the mana for it.
fn mana_for_symbols(state: &mut GameState, player: PlayerId, symbols: &[ManaSymbol]) {
    let pool = &mut state.players[usize::from(player.0)].mana_pool;
    for symbol in symbols {
        match *symbol {
            ManaSymbol::Colored(c) => pool.add(ManaType::from(c), 1),
            ManaSymbol::Generic(n) => pool.add(ManaType::Colorless, n),
            ManaSymbol::X => {}
            _ => panic!("a cost of coloured and generic mana"),
        }
    }
}

/// The same, one mana of the colour the row is short of
/// ([`A_COLOUR_SHORT`]) as colourless: as much mana as the cost asks for,
/// and it is not paid with it (CR 107.4a).
fn mana_for_a_colour_less(state: &mut GameState, player: PlayerId, symbols: &[ManaSymbol]) {
    use crate::types::Color;
    use core::sync::atomic::Ordering::Relaxed;
    let colour = [Color::White, Color::Blue, Color::Black, Color::Red, Color::Green][usize::from(A_COLOUR_SHORT.load(Relaxed) - 1)];
    let left_out = symbols.iter().position(|s| *s == ManaSymbol::Colored(colour)).expect("a pip of the colour the row is short of");
    mana_for_symbols(state, player, &symbols[..left_out]);
    state.players[usize::from(player.0)].mana_pool.add(ManaType::Colorless, 1);
    mana_for_symbols(state, player, &symbols[left_out + 1..]);
    COLOUR_LEFT_OUT.store(true, Relaxed);
}

/// The same less one mana: one of the first generic symbol's, or, of a
/// cost with no generic mana in it but what is for {X}, the first coloured
/// symbol's. In a row that is a colour short, that ([`mana_for_a_colour_less`]).
fn mana_for_one_less(state: &mut GameState, player: PlayerId, symbols: &[ManaSymbol]) {
    if A_COLOUR_SHORT.load(core::sync::atomic::Ordering::Relaxed) != 0 {
        return mana_for_a_colour_less(state, player, symbols);
    }
    let generic = symbols.iter().position(|s| matches!(s, ManaSymbol::Generic(_)));
    let coloured = symbols.iter().position(|s| matches!(s, ManaSymbol::Colored(_)));
    let pool = &mut state.players[usize::from(player.0)].mana_pool;
    for (i, symbol) in symbols.iter().enumerate() {
        match *symbol {
            ManaSymbol::Generic(n) if generic == Some(i) => pool.add(ManaType::Colorless, n - 1),
            ManaSymbol::Generic(n) => pool.add(ManaType::Colorless, n),
            ManaSymbol::Colored(_) if generic.is_none() && coloured == Some(i) => {}
            ManaSymbol::Colored(c) => pool.add(ManaType::from(c), 1),
            ManaSymbol::X => {}
            _ => panic!("a cost of coloured and generic mana"),
        }
    }
}

/// As much mana as `symbols` ask for and none of it of any colour is all
/// that is in `player`'s pool: a cost with a coloured pip is not paid with
/// it (CR 107.4a, 601.2h).
fn has_only_mana_of_no_colour(state: &mut GameState, player: PlayerId, symbols: &[ManaSymbol]) {
    state.players[usize::from(player.0)].mana_pool.empty();
    abilities::mana_of_no_colour(state, player, symbols);
}

/// The mana `player` is given to cast `card` for `cost`: all of it, or,
/// in a row of the card cast a mana short ([`ONE_MANA_SHORT`]) where the
/// card is the one the row is of, one less.
fn mana_to_cast(state: &mut GameState, player: PlayerId, card: CardId, cost: &[ManaSymbol]) {
    if ONE_MANA_SHORT.load(core::sync::atomic::Ordering::Relaxed) && card.0 == THE_CARD.load(core::sync::atomic::Ordering::Relaxed) {
        mana_for_one_less(state, player, cost);
    } else {
        mana_for_symbols(state, player, cost);
    }
}

/// `card` in `player`'s hand, and the mana its printed cost asks for in
/// their pool: the cost the Oracle prints for it ([`oracle::cost`]), not
/// the one the engine's data gives it. A cast then goes through, and
/// leaves the pool empty, only if the engine's cost is as much mana and
/// asks for no colour the Oracle's does not. That it asks for each colour
/// the Oracle's does is not seen here: generic mana "can be paid with any
/// type of mana" (CR 107.4b), so {2}{U} is paid with the mana of {1}{U}{U}.
/// The rows a colour short are of that ([`a_colour_short`]).
fn holds(state: &mut GameState, registry: &CardRegistry, card: CardId, player: PlayerId) -> ObjectId {
    let spell = state.create_card(card, player, Zone::Hand, registry);
    let name = registry.get(card).expect("registered").card_data().name;
    mana_to_cast(state, player, card, oracle::cost(&name));
    std::mem::forget(name);
    spell
}

/// `card` where `cast` casts it from, its caster's own first main phase,
/// the stack empty and priority theirs, and the mana for that cast in
/// their pool: in their hand with its printed cost, or in their graveyard
/// with its printed flashback cost, each as the Oracle has it.
fn a_spell(state: &mut GameState, registry: &CardRegistry, card: CardId, cast: Cast) -> ObjectId {
    let caster = PlayerId(cast.by);
    let of_the_row = card.0 == THE_CARD.load(core::sync::atomic::Ordering::Relaxed);
    (state.active_player, state.step) = match AT_ANOTHER_TIME.load(core::sync::atomic::Ordering::Relaxed) {
        1 if of_the_row => (PlayerId(1 - cast.by), Step::PrecombatMain),
        2 if of_the_row => (caster, Step::Upkeep),
        _ => (caster, Step::PrecombatMain),
    };
    state.priority_player = Some(caster);
    if !cast.flashback {
        return holds(state, registry, card, caster);
    }
    let spell = state.create_card(card, caster, Zone::Graveyard, registry);
    if cast.by == 0 {
        state.players[0].graveyard_order.push(spell);
    } else {
        state.players[1].graveyard_order.push(spell);
    }
    let name = registry.get(card).expect("registered").card_data().name;
    mana_to_cast(state, caster, card, oracle::flashback_cost(&name));
    std::mem::forget(name);
    spell
}

/// Whether `spell` is where a spell cast as `cast` says rests once it has
/// left the stack: its owner's graveyard (CR 608.2n), or exile and nowhere
/// else if it was cast with flashback (702.34a).
fn rests(state: &GameState, spell: ObjectId, cast: Cast) -> bool {
    let zone = state.get_object(spell).expect("still an object").zone;
    let buried = state.players[usize::from(cast.by)].graveyard_order.contains(&spell);
    if cast.flashback { zone == Zone::Exile && !buried } else { zone == Zone::Graveyard && buried }
}

/// The cast of `spell` at `targets`, with no additional cost named.
fn the_cast(state: &GameState, registry: &CardRegistry, spell: ObjectId, targets: Vec<Target>) -> Action {
    // A card cast from a graveyard is cast for its flashback cost, and
    // the cast says for what (CR 702.34a): the engine offers that cast
    // and no other of the card, so the cost a row names is held to the
    // engine's own as the cast is offered. It is the Oracle's.
    let card = state.get_object(spell).expect("an object");
    let alternative_cost = if card.zone == Zone::Graveyard {
        let name = registry.get(card.card_id).expect("registered").card_data().name;
        let cost = crate::types::ManaCost::new(oracle::flashback_cost(&name).to_vec());
        std::mem::forget(name);
        Some(cost)
    } else {
        None
    };
    Action::CastSpell { object_id: spell, targets, sacrifice: None, exile_count: None, exile_ids: Vec::new(), alternative_cost, tap_plan: Vec::new() }
}

/// `cast` (a `CastSpell`) played by the player with priority: the spell is
/// the top of the stack, one entry more than before, its caster's pool is
/// empty, and its caster still has priority (CR 601.2i, 117.3c).
fn casts_as(state: &mut GameState, registry: &CardRegistry, cast: Action) {
    let Action::CastSpell { object_id: spell, .. } = cast else { panic!("a cast") };
    let caster = state.priority_player.expect("the caster has priority");
    let depth = state.stack.len();
    play(state, registry, &cast);
    assert!(state.get_object(spell).expect("still an object").zone == Zone::Stack && state.stack.len() == depth + 1);
    assert!(state.stack[depth].as_spell() == Some(spell));
    assert!(state.players[usize::from(caster.0)].mana_pool.total() == 0 && state.priority_player == Some(caster));
    std::mem::forget(cast);
}

/// `spell` cast at `targets` by the player with priority ([`casts_as`]).
fn casts(state: &mut GameState, registry: &CardRegistry, spell: ObjectId, targets: Vec<Target>) {
    let cast = the_cast(state, registry, spell, targets);
    casts_as(state, registry, cast);
}

/// `spell` cast at `targets` as a seat casts a spell the engine asks the
/// targets of once the cast is begun: one with two targets, or with "up
/// to" so many (CR 601.2c). The engine offers such a spell as a cast that
/// names no target, and then asks for a set of them, once or a slot at a
/// time. The cast is played as offered, and each question is answered
/// with the next of `targets` that the question offers, as many as it
/// takes; every question is the caster's, and takes at least the fewest
/// it asks for. Then the spell is on the stack with every one of
/// `targets` named, its cost paid and priority its caster's.
fn casts_choosing(state: &mut GameState, registry: &CardRegistry, spell: ObjectId, targets: &[Target]) {
    use crate::actions::ResolvedChoice;
    use crate::state::{AwaitingAction, ResolutionChoiceKind};
    let caster = state.priority_player.expect("the caster has priority");
    let depth = state.stack.len();
    let cast = the_cast(state, registry, spell, Vec::new());
    play(state, registry, &cast);
    let mut named = 0;
    for _ in 0..3 {
        let answer = match &state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTargetSet { options, min, max, .. }, .. }) => {
                assert!(*player == caster);
                let mut answer = Vec::with_capacity(targets.len());
                for target in &targets[named..] {
                    if answer.len() < *max && options.contains(target) {
                        answer.push(target.clone());
                    } else {
                        break;
                    }
                }
                assert!(answer.len() >= *min);
                answer
            }
            _ => break,
        };
        named += answer.len();
        let reply = Action::ResolveChoice { choice: ResolvedChoice::ChosenTargetSet(answer) };
        play(state, registry, &reply);
        std::mem::forget(reply);
    }
    assert!(named == targets.len() && state.awaiting_action.is_none());
    assert!(state.get_object(spell).expect("still an object").zone == Zone::Stack && state.stack.len() == depth + 1);
    assert!(state.stack[depth].as_spell() == Some(spell));
    assert!(state.players[usize::from(caster.0)].mana_pool.total() == 0 && state.priority_player == Some(caster));
    std::mem::forget(cast);
}

/// [`casts_choosing`], each player's pass in turn, and what is checked
/// before the next player would receive priority.
fn cast_choosing_and_resolve(state: &mut GameState, registry: &CardRegistry, spell: ObjectId, targets: &[Target]) {
    casts_choosing(state, registry, spell, targets);
    assert!(state.stack.len() == 1);
    all_pass(state, registry);
    assert!(state.stack.is_empty());
}

/// Each player passes in turn, the one with priority first (CR 117.4): the
/// top of the stack resolves, and what is checked before the next player
/// would receive priority is checked (117.5). The stack stays as it is
/// through the first pass, and priority is the active player's after
/// (117.3b).
fn all_pass(state: &mut GameState, registry: &CardRegistry) {
    let first = state.priority_player.expect("someone has priority");
    let depth = state.stack.len();
    play(state, registry, &Action::PassPriority);
    assert!(state.priority_player == Some(PlayerId(1 - first.0)) && state.stack.len() == depth);
    play(state, registry, &Action::PassPriority);
    to_the_next_decision(state, registry);
    assert!(state.priority_player == Some(state.active_player));
}

/// `spell` cast at `targets` by the player with priority, each player's
/// pass in turn, and what is checked before the next player would receive
/// priority: the whole of a spell's life from a hand to where it rests.
fn cast_and_resolve(state: &mut GameState, registry: &CardRegistry, spell: ObjectId, targets: Vec<Target>) {
    let cast = the_cast(state, registry, spell, targets);
    cast_and_resolve_as(state, registry, cast);
}

/// The same of a cast with its additional costs named.
fn cast_and_resolve_as(state: &mut GameState, registry: &CardRegistry, cast: Action) {
    casts_as(state, registry, cast);
    assert!(state.stack.len() == 1);
    all_pass(state, registry);
    assert!(state.stack.is_empty());
}

/// "Draw N cards." cast and resolved by `caster`, whose library holds
/// `cards` cards and the other player's one: the top N of the caster's
/// are in their hand in order, the rest of their library as it was, the
/// other player's untouched, the spell in its owner's graveyard and
/// nowhere else, and a caster who drew from a library with fewer than N
/// has lost (CR 121.4, 704.5b), the state-based actions having been
/// checked.
fn draws((card, n, cards, cast): (Box<dyn CardBehavior>, usize, usize, Cast)) {
    let caster = cast.by;
    let (mut registry, mut state, card) = board(card);
    let mut libraries = [[None; 3]; 2];
    for p in 0..2u8 {
        // The other player's library is one card, to be found untouched.
        for k in 0..(if p == caster { cards } else { 1 }) {
            let id = a_card_of(&mut state, &mut registry, A_CREATURE_CARD, p, Zone::Library);
            if p == 0 {
                state.players[0].library_order.push(id);
            } else {
                state.players[1].library_order.push(id);
            }
            libraries[p as usize][k] = Some(id);
        }
    }
    let (mine, theirs) = (usize::from(caster), usize::from(1 - caster));
    let spell = a_spell(&mut state, &registry, card, cast);

    if cards >= n {
        let mut expected = everything(&state, &registry);
        cast_and_resolve(&mut state, &registry, spell, Vec::new());
        // The whole game after is the game before with the top `n` cards
        // of the caster's library in their hand, the library that much
        // shorter, and the spell resolved: nothing else.
        for k in 0..n {
            expected.of(libraries[mine][k].expect("made")).zone = Zone::Hand;
        }
        expected.players[mine].library.copy_within(n.., 0);
        for slot in &mut expected.players[mine].library[6 - n..] {
            *slot = None;
        }
        expected.has_resolved(spell, cast, state.active_player);
        assert!(the_same(&everything(&state, &registry), &expected));
    } else {
        // A draw from a library too small ends the game as the state-based
        // actions are checked, before anyone has priority again.
        let action = the_cast(&state, &registry, spell, Vec::new());
        play(&mut state, &registry, &action);
        play(&mut state, &registry, &Action::PassPriority);
        play(&mut state, &registry, &Action::PassPriority);
        to_the_next_decision(&mut state, &registry);
        std::mem::forget(action);
    }

    assert!(state.get_object(libraries[theirs][0].expect("made")).expect("still an object").zone == Zone::Library);
    for k in 0..cards {
        let o = state.get_object(libraries[mine][k].expect("made")).expect("still an object");
        assert!(o.zone == if k < n { Zone::Hand } else { Zone::Library });
        assert!(o.controller == PlayerId(caster));
    }
    assert!(state.players[theirs].library_order.len() == 1);
    assert!(state.players[mine].library_order.len() == cards.saturating_sub(n));
    if cards > n {
        assert!(state.players[mine].library_order[0] == libraries[mine][n].expect("made"));
    }
    assert!(rests(&state, spell, cast) && state.get_object(spell).expect("still an object").owner == PlayerId(caster));
    assert!(state.players[mine].graveyard_order.len() == usize::from(!cast.flashback));
    assert!(state.players[mine].lost == (cards < n) && !state.players[theirs].lost);
    std::mem::forget((registry, state));
}

/// `spell` cast at `targets` the engine does not allow (CR 601.2c): the
/// cast is refused and nothing is done. The card is still where it was,
/// the mana still in the pool, the stack empty and priority where it was.
fn cast_is_refused(state: &mut GameState, registry: &CardRegistry, spell: ObjectId, targets: Vec<Target>) {
    let cast = the_cast(state, registry, spell, targets);
    cast_is_refused_as(state, registry, cast);
}

/// The same of a cast with its additional costs named (601.2h).
fn cast_is_refused_as(state: &mut GameState, registry: &CardRegistry, cast: Action) {
    let Action::CastSpell { object_id: spell, .. } = cast else { panic!("a cast") };
    let caster = state.priority_player.expect("the caster has priority");
    let (pool, zone) = (state.players[usize::from(caster.0)].mana_pool.total(), state.get_object(spell).expect("an object").zone);
    let (before, depth) = (everything(state, registry), state.stack.len());
    played(state, registry, &cast);
    assert!(state.get_object(spell).expect("still an object").zone == zone && state.stack.len() == depth && state.awaiting_action.is_none());
    assert!(state.players[usize::from(caster.0)].mana_pool.total() == pool && state.priority_player == Some(caster));
    // And nothing else of the game is other than it was.
    assert!(the_same(&everything(state, registry), &before));
    std::mem::forget(cast);
}

/// What a game can see of one object: where it is and whose, and what a
/// permanent carries. Not what the engine keeps for its own use (how
/// often it has changed zone, what it last was): a rule reads none of it.
#[derive(Clone, Copy, PartialEq)]
#[cfg_attr(not(kani), derive(Debug))]
struct Seen {
    zone: Zone,
    owner: PlayerId,
    controller: PlayerId,
    tapped: bool,
    damage: u32,
    /// Came under its controller's control this turn (CR 302.6): asked
    /// only of a permanent.
    sick: bool,
    power: Option<i32>,
    toughness: Option<i32>,
    /// Its power and toughness as the layers have them now (CR 613), of
    /// a permanent: what every effect on it comes to.
    power_now: Option<i32>,
    toughness_now: Option<i32>,
    counters: u32,
    shields: u32,
    attached_to: Option<ObjectId>,
    attached_to_player: Option<PlayerId>,
    transformed: bool,
    token: bool,
}

/// What a game can see of one player.
#[derive(Clone, Copy, PartialEq)]
#[cfg_attr(not(kani), derive(Debug))]
struct SeenOfAPlayer {
    life: i32,
    lost: bool,
    mana: u32,
    land_plays: u32,
    library: [Option<ObjectId>; 6],
    graveyard: [Option<ObjectId>; 6],
}

/// The whole game as a rule can see it: every object, each player, and
/// whose turn and priority it is. A proof takes it before a spell is
/// cast, changes in it what the card's text says is done, and asks that
/// the game after is that and nothing else ([`everything`]): "and
/// nothing else is done" of the whole game, where a neighbour and the
/// life totals were looked at.
#[derive(Clone, Copy, PartialEq)]
#[cfg_attr(not(kani), derive(Debug))]
struct Everything {
    objects: [Option<Seen>; 24],
    players: [SeenOfAPlayer; 2],
    stack: usize,
    effects_until_end_of_turn: usize,
    damage_waiting: usize,
    turn: u32,
    step: Step,
    active: PlayerId,
    priority: Option<PlayerId>,
    asked: bool,
    a_creature_died: bool,
}

/// Whether the game seen is the game expected. Run as a test, one that
/// is not says where: each part of the game that is not as expected,
/// as it is and as it was expected.
fn the_same(seen: &Everything, expected: &Everything) -> bool {
    #[cfg(not(kani))]
    if seen != expected {
        for (id, (seen, expected)) in seen.objects.iter().zip(&expected.objects).enumerate() {
            if seen != expected {
                eprintln!("object {id}:\n      is {seen:?}\n  not as {expected:?}");
            }
        }
        for (player, (seen, expected)) in seen.players.iter().zip(&expected.players).enumerate() {
            if seen != expected {
                eprintln!("player {player}:\n      is {seen:?}\n  not as {expected:?}");
            }
        }
        let rest = |e: &Everything| (e.stack, e.effects_until_end_of_turn, e.damage_waiting, e.turn, e.step, e.active, e.priority, e.asked, e.a_creature_died);
        if rest(seen) != rest(expected) {
            eprintln!("the stack, effects until end of turn, damage waiting, turn, step, active player, priority, asked, a creature died:\n      is {:?}\n  not as {:?}", rest(seen), rest(expected));
        }
    }
    seen == expected
}

fn everything(state: &GameState, registry: &CardRegistry) -> Everything {
    let mut objects = [None; 24];
    for o in state.objects.values() {
        let at = usize::try_from(o.id.0).expect("a small id");
        assert!(at < 24);
        objects[at] = Some(Seen {
            zone: o.zone,
            owner: o.owner,
            controller: o.controller,
            tapped: o.tapped,
            damage: o.damage_marked,
            sick: o.zone == Zone::Battlefield && o.summoning_sick,
            power: o.power,
            toughness: o.toughness,
            power_now: if o.zone == Zone::Battlefield { state.effective_power(o.id, registry) } else { None },
            toughness_now: if o.zone == Zone::Battlefield { state.effective_toughness(o.id, registry) } else { None },
            counters: o.counters.values().sum(),
            shields: o.regeneration_shields,
            attached_to: o.attached_to,
            attached_to_player: o.attached_to_player,
            transformed: o.is_transformed,
            token: o.is_token,
        });
    }
    let player = |p: usize| {
        let (mut library, mut graveyard) = ([None; 6], [None; 6]);
        let of = &state.players[p];
        assert!(of.library_order.len() <= 6 && of.graveyard_order.len() <= 6);
        for (i, id) in of.library_order.iter().enumerate() {
            library[i] = Some(*id);
        }
        for (i, id) in of.graveyard_order.iter().enumerate() {
            graveyard[i] = Some(*id);
        }
        SeenOfAPlayer { life: of.life, lost: of.lost, mana: of.mana_pool.total(), land_plays: of.land_plays_remaining, library, graveyard }
    };
    Everything {
        objects,
        players: [player(0), player(1)],
        stack: state.stack.len(),
        effects_until_end_of_turn: state.until_end_of_turn.len(),
        damage_waiting: state.pending_damage.len(),
        turn: state.turn_number,
        step: state.step,
        active: state.active_player,
        priority: state.priority_player,
        asked: state.awaiting_action.is_some(),
        a_creature_died: state.creature_died_this_turn,
    }
}

impl Everything {
    /// What is seen of `id`, to be changed to what a card's text says.
    fn of(&mut self, id: ObjectId) -> &mut Seen {
        self.objects[usize::try_from(id.0).expect("a small id")].as_mut().expect("an object of the game")
    }

    /// `id` goes to `zone` from the battlefield or the stack, and is a
    /// new object there with no memory of what it was (CR 400.7): its
    /// owner's, untapped, undamaged, with no counter, shield or
    /// attachment, its front face up.
    fn goes_to(&mut self, id: ObjectId, zone: Zone) {
        let o = self.of(id);
        *o = Seen { zone, controller: o.owner, tapped: false, damage: 0, sick: false, power_now: None, toughness_now: None, counters: 0, shields: 0, attached_to: None, attached_to_player: None, transformed: false, ..*o };
    }

    /// `id` goes to its owner `player`'s graveyard, the newest card there.
    fn is_buried(&mut self, id: ObjectId, player: u8) {
        self.goes_to(id, Zone::Graveyard);
        let graveyard = &mut self.players[usize::from(player)].graveyard;
        let at = graveyard.iter().position(Option::is_none).expect("room in the graveyard");
        graveyard[at] = Some(id);
    }

    /// `spell`, cast as `cast`, has resolved (CR 608.2n): the mana it
    /// was cast with is spent, it is in its owner's graveyard, or in
    /// exile and out of that graveyard if it was cast with flashback
    /// (702.34a), and priority is the active player's (117.3b).
    fn has_resolved(&mut self, spell: ObjectId, cast: Cast, active: PlayerId) {
        let caster = usize::from(cast.by);
        self.players[caster].mana = 0;
        self.priority = Some(active);
        if cast.flashback {
            self.goes_to(spell, Zone::Exile);
            self.leaves_the_graveyard(spell, cast.by);
        } else {
            self.is_buried(spell, cast.by);
        }
    }

    /// `id` is no longer in `player`'s graveyard, and the cards put there
    /// after it are each one place nearer the bottom.
    fn leaves_the_graveyard(&mut self, id: ObjectId, player: u8) {
        let graveyard = &mut self.players[usize::from(player)].graveyard;
        let at = graveyard.iter().position(|c| *c == Some(id)).expect("in that graveyard");
        graveyard.copy_within(at + 1.., at);
        graveyard[5] = None;
    }

    /// The top card of `player`'s library leaves it for `zone`: the hand
    /// (a draw, CR 121.1) or the graveyard (a card milled, 701.17a), where
    /// it is the newest.
    fn takes_the_top_card(&mut self, player: u8, zone: Zone) {
        let library = &mut self.players[usize::from(player)].library;
        let id = library[0].expect("a card in the library");
        library.copy_within(1.., 0);
        library[5] = None;
        if zone == Zone::Graveyard {
            self.is_buried(id, player);
        } else {
            self.goes_to(id, zone);
        }
    }

    /// `id` is put on top of its owner `player`'s library (CR 401.4), the
    /// cards that were there under it in the order they were.
    fn is_put_on_top(&mut self, id: ObjectId, player: u8) {
        self.goes_to(id, Zone::Library);
        let library = &mut self.players[usize::from(player)].library;
        assert!(library[5].is_none());
        library.copy_within(..5, 1);
        library[0] = Some(id);
    }

    /// `id` is a new object: a creature token of that power and
    /// toughness on the battlefield under `player`, who owns it (CR
    /// 111.2), untapped and come under their control this turn.
    fn is_a_new_token(&mut self, id: ObjectId, player: u8, (power, toughness): (i32, i32)) {
        let at = usize::try_from(id.0).expect("a small id");
        assert!(self.objects[at].is_none());
        self.objects[at] = Some(Seen {
            zone: Zone::Battlefield, owner: PlayerId(player), controller: PlayerId(player), tapped: false, damage: 0, sick: true,
            power: Some(power), toughness: Some(toughness), power_now: Some(power), toughness_now: Some(toughness),
            counters: 0, shields: 0, attached_to: None, attached_to_player: None, transformed: false, token: true,
        });
    }
}

/// A harness for each row, as in `engine_under_card`.
macro_rules! through_the_stack {
    ($($name:ident: $proof:ident($open:expr);)*) => {
        through_the_stack! { unwind(26) $($name: $proof($open);)* }
    };
    (unwind($n:literal) $($name:ident: $proof:ident($open:expr);)*) => {$(
        #[cfg_attr(kani, kani::proof)]
        #[cfg_attr(kani, kani::unwind($n))]
        #[cfg_attr(kani, kani::stub(std::fmt::format, crate::proofs::cards::no_format))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::obj_name, crate::proofs::cards::no_name))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::resolving_source_name, crate::proofs::cards::no_name))]
        #[cfg_attr(kani, kani::stub(alloc::alloc::Global::grow_impl_runtime, crate::proofs::cards::growing))]
        #[cfg_attr(kani, kani::stub(alloc::alloc::Global::deallocate_impl_runtime, crate::proofs::cards::no_freeing))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::log, crate::proofs::cards::no_log))]
        #[cfg_attr(not(kani), test)]
        fn $name() {
            a_row(|| {
                $proof($open);
            });
        }
    )*};
}

/// The same, each action played by the engine's own game loop
/// ([`play_in_the_game_loop`]).
macro_rules! in_the_game_loop {
    ($($name:ident: $proof:ident($open:expr);)*) => {$(
        #[cfg_attr(kani, kani::proof)]
        #[cfg_attr(kani, kani::unwind(26))]
        #[cfg_attr(kani, kani::stub(std::fmt::format, crate::proofs::cards::no_format))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::obj_name, crate::proofs::cards::no_name))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::resolving_source_name, crate::proofs::cards::no_name))]
        #[cfg_attr(kani, kani::stub(alloc::alloc::Global::grow_impl_runtime, crate::proofs::cards::growing))]
        #[cfg_attr(kani, kani::stub(alloc::alloc::Global::deallocate_impl_runtime, crate::proofs::cards::no_freeing))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::log, crate::proofs::cards::no_log))]
        #[cfg_attr(not(kani), test)]
        fn $name() {
            a_row(|| {
                IN_THE_GAME_LOOP.store(true, core::sync::atomic::Ordering::Relaxed);
                $proof($open);
            });
        }
    )*};
}
/// The same, the card the row is of cast for one mana less than the
/// Oracle's cost for it ([`ONE_MANA_SHORT`]): the engine refuses the cast
/// and nothing is done. The rows are written by
/// `scripts/kani-printed-rows.py` from the first row of each card that
/// casts it and has it resolve (`through_the_stack/short.rs`).
macro_rules! one_mana_short {
    ($($name:ident: $proof:ident($open:expr);)*) => {$(
        #[cfg_attr(kani, kani::proof)]
        #[cfg_attr(kani, kani::unwind(26))]
        #[cfg_attr(kani, kani::stub(std::fmt::format, crate::proofs::cards::no_format))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::obj_name, crate::proofs::cards::no_name))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::resolving_source_name, crate::proofs::cards::no_name))]
        #[cfg_attr(kani, kani::stub(alloc::alloc::Global::grow_impl_runtime, crate::proofs::cards::growing))]
        #[cfg_attr(kani, kani::stub(alloc::alloc::Global::deallocate_impl_runtime, crate::proofs::cards::no_freeing))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::log, crate::proofs::cards::no_log))]
        #[cfg_attr(not(kani), test)]
        fn $name() {
            a_row(|| {
                ONE_MANA_SHORT.store(true, core::sync::atomic::Ordering::Relaxed);
                TO_BE_REFUSED.store(true, core::sync::atomic::Ordering::Relaxed);
                $proof($open);
            });
        }
    )*};
}

/// A row of a cost paid with one mana less, with all of its mana and one
/// mana of the colour named as colourless instead ([`A_COLOUR_SHORT`]): it
/// is refused as that is, and no more is done. The rows of the cards' own
/// costs are written by `scripts/kani-printed-rows.py`, one for each
/// colour of each cost (`through_the_stack/colours.rs`): with the row of
/// one mana less, the engine's cost asks for what the Oracle's asks for.
/// `a_colour_short_of_the_card!` is of the rows of `one_mana_short!`.
macro_rules! a_colour_short {
    ($colour:ident $($name:ident: $proof:ident($open:expr);)*) => {$(
        #[cfg_attr(kani, kani::proof)]
        #[cfg_attr(kani, kani::unwind(26))]
        #[cfg_attr(kani, kani::stub(std::fmt::format, crate::proofs::cards::no_format))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::obj_name, crate::proofs::cards::no_name))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::resolving_source_name, crate::proofs::cards::no_name))]
        #[cfg_attr(kani, kani::stub(alloc::alloc::Global::grow_impl_runtime, crate::proofs::cards::growing))]
        #[cfg_attr(kani, kani::stub(alloc::alloc::Global::deallocate_impl_runtime, crate::proofs::cards::no_freeing))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::log, crate::proofs::cards::no_log))]
        #[cfg_attr(not(kani), test)]
        fn $name() {
            a_row(|| {
                A_COLOUR_SHORT.store(1 + crate::types::Color::$colour as u8, core::sync::atomic::Ordering::Relaxed);
                $proof($open);
            });
        }
    )*};
}
macro_rules! a_colour_short_of_the_card {
    ($colour:ident $($name:ident: $proof:ident($open:expr);)*) => {$(
        #[cfg_attr(kani, kani::proof)]
        #[cfg_attr(kani, kani::unwind(26))]
        #[cfg_attr(kani, kani::stub(std::fmt::format, crate::proofs::cards::no_format))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::obj_name, crate::proofs::cards::no_name))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::resolving_source_name, crate::proofs::cards::no_name))]
        #[cfg_attr(kani, kani::stub(alloc::alloc::Global::grow_impl_runtime, crate::proofs::cards::growing))]
        #[cfg_attr(kani, kani::stub(alloc::alloc::Global::deallocate_impl_runtime, crate::proofs::cards::no_freeing))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::log, crate::proofs::cards::no_log))]
        #[cfg_attr(not(kani), test)]
        fn $name() {
            a_row(|| {
                A_COLOUR_SHORT.store(1 + crate::types::Color::$colour as u8, core::sync::atomic::Ordering::Relaxed);
                ONE_MANA_SHORT.store(true, core::sync::atomic::Ordering::Relaxed);
                TO_BE_REFUSED.store(true, core::sync::atomic::Ordering::Relaxed);
                $proof($open);
            });
        }
    )*};
}

/// The same row with the card it is of cast at another time than its
/// caster's own main phase (CR 304.1, 307.1): `an_instant_at!` is the row
/// as its family has it, every assertion of it, at that time;
/// `a_sorcery_at!` is the cast refused there and nothing done. The rows
/// are written by `scripts/kani-printed-rows.py`, the Oracle's type line
/// saying which a card is (`through_the_stack/times.rs`).
macro_rules! an_instant_at {
    ($when:literal $($name:ident: $proof:ident($open:expr);)*) => {$(
        #[cfg_attr(kani, kani::proof)]
        #[cfg_attr(kani, kani::unwind(26))]
        #[cfg_attr(kani, kani::stub(std::fmt::format, crate::proofs::cards::no_format))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::obj_name, crate::proofs::cards::no_name))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::resolving_source_name, crate::proofs::cards::no_name))]
        #[cfg_attr(kani, kani::stub(alloc::alloc::Global::grow_impl_runtime, crate::proofs::cards::growing))]
        #[cfg_attr(kani, kani::stub(alloc::alloc::Global::deallocate_impl_runtime, crate::proofs::cards::no_freeing))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::log, crate::proofs::cards::no_log))]
        #[cfg_attr(not(kani), test)]
        fn $name() {
            a_row(|| {
                AT_ANOTHER_TIME.store($when, core::sync::atomic::Ordering::Relaxed);
                $proof($open);
            });
        }
    )*};
}

macro_rules! a_sorcery_at {
    ($when:literal $($name:ident: $proof:ident($open:expr);)*) => {$(
        #[cfg_attr(kani, kani::proof)]
        #[cfg_attr(kani, kani::unwind(26))]
        #[cfg_attr(kani, kani::stub(std::fmt::format, crate::proofs::cards::no_format))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::obj_name, crate::proofs::cards::no_name))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::resolving_source_name, crate::proofs::cards::no_name))]
        #[cfg_attr(kani, kani::stub(alloc::alloc::Global::grow_impl_runtime, crate::proofs::cards::growing))]
        #[cfg_attr(kani, kani::stub(alloc::alloc::Global::deallocate_impl_runtime, crate::proofs::cards::no_freeing))]
        #[cfg_attr(kani, kani::stub(crate::state::GameState::log, crate::proofs::cards::no_log))]
        #[cfg_attr(not(kani), test)]
        fn $name() {
            a_row(|| {
                AT_ANOTHER_TIME.store($when, core::sync::atomic::Ordering::Relaxed);
                TO_BE_REFUSED.store(true, core::sync::atomic::Ordering::Relaxed);
                $proof($open);
            });
        }
    )*};
}
use crate::cards::divination::Divination;

// "Draw two cards.": each player casting, a library of none, one, two and three.
through_the_stack! {
    divination_cast_by_the_first_player_draws_the_top_two_of_three: draws((Box::new(Divination), 2, 3, FIRST));
    divination_cast_by_the_second_player_draws_the_top_two_of_three: draws((Box::new(Divination), 2, 3, SECOND));
    divination_cast_by_the_first_player_draws_their_whole_library_of_two: draws((Box::new(Divination), 2, 2, FIRST));
    divination_cast_by_the_first_player_with_one_card_draws_it_and_loses: draws((Box::new(Divination), 2, 1, FIRST));
}

use crate::cards::{lava_axe::LavaAxe, lightning_bolt::LightningBolt};

/// What a permanent on a board here is: a permanent of a plain card,
/// made each of these.
#[derive(Clone, Copy, PartialEq)]
enum Permanent {
    /// A creature, a 2/2.
    Creature,
    /// A black creature (Doom Blade).
    Black,
    /// A creature of power 4, a 4/2 (Smite the Monstrous).
    Monstrous,
    /// A creature of toughness 6, a 2/6: one the pool's damage spells do
    /// not destroy.
    Stout,
    /// A Spirit creature (Urgent Exorcism).
    Spirit,
    /// A Human creature.
    Human,
    /// A Vampire, a Werewolf and a Zombie creature (Victim of Night).
    Vampire,
    Werewolf,
    Zombie,
    /// A creature attacking the player who does not control it (Rebuke).
    Attacker,
    /// A creature with flying.
    Flier,
    Artifact,
    Enchantment,
    Land,
    /// A planeswalker with three loyalty counters.
    Planeswalker,
}

impl Permanent {
    /// The card a permanent of this kind is: a plain card that prints it.
    fn card(self) -> Plain {
        match self {
            Permanent::Creature | Permanent::Attacker => A_CREATURE_CARD,
            Permanent::Black => Plain { name: "Plain Black Creature", cost: Some(ONE_AND_BLACK), ..A_CREATURE_CARD },
            Permanent::Monstrous => Plain { name: "Plain Monster", power: Some(4), ..A_CREATURE_CARD },
            Permanent::Stout => Plain { name: "Plain Wall", toughness: Some(6), ..A_CREATURE_CARD },
            Permanent::Spirit => Plain { name: "Plain Spirit", subtypes: &["Spirit"], ..A_CREATURE_CARD },
            Permanent::Human => Plain { name: "Plain Human", subtypes: &["Human"], ..A_CREATURE_CARD },
            Permanent::Vampire => Plain { name: "Plain Vampire", subtypes: &["Vampire"], ..A_CREATURE_CARD },
            Permanent::Werewolf => Plain { name: "Plain Werewolf", subtypes: &["Werewolf"], ..A_CREATURE_CARD },
            Permanent::Zombie => Plain { name: "Plain Zombie", subtypes: &["Zombie"], ..A_CREATURE_CARD },
            Permanent::Flier => Plain { name: "Plain Flier", keywords: &[Keyword::Flying], ..A_CREATURE_CARD },
            Permanent::Artifact => Plain { name: "Plain Artifact", types: &[CardType::Artifact], power: None, toughness: None, ..A_CREATURE_CARD },
            Permanent::Enchantment => Plain { name: "Plain Enchantment", types: &[CardType::Enchantment], power: None, toughness: None, ..A_CREATURE_CARD },
            Permanent::Land => Plain { name: "Plain Land", cost: None, types: &[CardType::Land], power: None, toughness: None, ..A_CREATURE_CARD },
            Permanent::Planeswalker => Plain {
                name: "Plain Planeswalker", types: &[CardType::Planeswalker], power: None, toughness: None, loyalty: Some(3), ..A_CREATURE_CARD
            },
        }
    }
}

/// A permanent on the battlefield, `owner`'s card under `controller`,
/// untapped and undamaged: a plain card that prints what `what` is, a
/// creature a 2/2 for {2} (a 4/2 if `Monstrous`, a 2/6 if `Stout`, for
/// {1}{B} if `Black`), a planeswalker with the three loyalty counters it
/// prints. An attacker is attacking the player who does not control it.
/// Nothing about it is left to the solver: what varies is a harness for
/// each value.
fn a_permanent(state: &mut GameState, registry: &mut CardRegistry, what: Permanent, (owner, controller): (u8, u8)) -> ObjectId {
    let id = a_card_of(state, registry, what.card(), owner, Zone::Battlefield);
    let o = state.get_object_mut(id).expect("just created");
    o.controller = PlayerId(controller);
    if what == Permanent::Planeswalker {
        o.counters.insert(crate::types::CounterType::Loyalty, 3);
    }
    if what == Permanent::Attacker {
        let mut combat = state.combat.take().unwrap_or_else(crate::state::CombatState::new);
        combat.attackers.insert(id, PlayerId(1 - controller));
        state.combat = Some(combat);
    }
    id
}

/// The declare attackers step of `attacking`'s turn, the player who has
/// priority keeping it: the attacking player has it first (CR 508.2), so
/// if the other player has it now, the attacking player has passed.
fn in_the_declare_attackers_step(state: &mut GameState, attacking: u8) {
    state.active_player = PlayerId(attacking);
    state.step = Step::DeclareAttackers;
    state.consecutive_passes = u32::from(state.priority_player != Some(PlayerId(attacking)));
}

impl Permanent {
    /// Whether this kind of permanent is a creature: every kind but the
    /// four that are named for another card type.
    fn is_a_creature(self) -> bool {
        !matches!(self, Permanent::Artifact | Permanent::Enchantment | Permanent::Land | Permanent::Planeswalker)
    }
}

/// What a permanent is that a proof reads back to say nothing was done to it.
#[derive(Clone, Copy, PartialEq)]
struct AsItWas {
    tapped: bool,
    damage: u32,
    controller: PlayerId,
    shields: u32,
}

fn as_it_is(state: &GameState, id: ObjectId) -> Option<AsItWas> {
    let o = state.get_object(id).expect("still an object");
    (o.zone == Zone::Battlefield).then_some(AsItWas { tapped: o.tapped, damage: o.damage_marked, controller: o.controller, shields: o.regeneration_shields })
}

/// What stands between a permanent and its destruction.
#[derive(Clone, Copy, PartialEq)]
enum Guard {
    Nothing,
    /// A regeneration shield (CR 701.15a).
    Shield,
    /// Indestructible until end of turn (702.12b).
    Indestructible,
}

/// "Destroy target <permanent>." cast by `cast` at a permanent its text
/// names, `owner`'s under `controller`, and resolved: the permanent is in
/// its owner's graveyard (CR 701.7a, 400.3) and no longer in combat
/// (506.4); or, indestructible, nothing happens to it (702.12b); or, with
/// a regeneration shield, it is tapped, out of combat and the shield used
/// up instead (701.15a). A second permanent of the same kind beside it is
/// as it was, no player's life has changed, and the spell rests where a
/// spell cast so rests.
fn destroys((card, what, cast, (owner, controller), guard): (Box<dyn CardBehavior>, Permanent, Cast, (u8, u8), Guard)) {
    use crate::state::TemporaryEffect;
    let (mut registry, mut state, card) = board(card);
    let target = a_permanent(&mut state, &mut registry, what, (owner, controller));
    let beside = a_permanent(&mut state, &mut registry, what, (owner, controller));
    match guard {
        Guard::Nothing => {}
        Guard::Shield => state.get_object_mut(target).expect("just created").regeneration_shields = 1,
        // As an effect until end of turn, the plain card printing no keyword.
        Guard::Indestructible => state.until_end_of_turn.push(TemporaryEffect::GrantKeyword { target, keyword: Keyword::Indestructible }),
    }
    let spell = a_spell(&mut state, &registry, card, cast);
    if what == Permanent::Attacker {
        in_the_declare_attackers_step(&mut state, controller);
    }
    let (before, beside_before) = (as_it_is(&state, target).expect("there"), as_it_is(&state, beside));
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, vec![Target::Object(target)]);

    // The whole game after is the game before with the permanent
    // destroyed, regenerated or left, as its guard has it, a creature's
    // death noted, and the spell resolved: nothing else.
    match guard {
        Guard::Indestructible => {}
        Guard::Shield => (expected.of(target).tapped, expected.of(target).shields) = (true, 0),
        Guard::Nothing => {
            expected.is_buried(target, owner);
            expected.a_creature_died = what.is_a_creature();
        }
    }
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));

    let o = state.get_object(target).expect("still an object");
    let attacking = state.combat.as_ref().is_some_and(|c| c.attackers.contains_key(&target));
    match guard {
        Guard::Indestructible => {
            assert!(as_it_is(&state, target) == Some(before) && attacking == (what == Permanent::Attacker));
        }
        Guard::Shield => {
            assert!(as_it_is(&state, target) == Some(AsItWas { tapped: true, shields: 0, ..before }) && !attacking);
        }
        Guard::Nothing => {
            assert!(o.zone == Zone::Graveyard && o.controller == PlayerId(owner) && !o.tapped && o.damage_marked == 0);
            assert!(state.players[usize::from(owner)].graveyard_order.contains(&target) && !attacking);
        }
    }
    assert!(as_it_is(&state, beside) == beside_before && beside_before.is_some());
    assert!(state.players[0].life == 20 && state.players[1].life == 20);
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

/// A spell with one target cast by `caster` at a permanent its text does
/// not let it target, `controller`'s: the engine refuses the cast (CR
/// 601.2c) and nothing is done, to the permanent or to anything else.
fn is_not_cast_at((card, what, cast, controller): (Box<dyn CardBehavior>, Permanent, Cast, u8)) {
    let (mut registry, mut state, card) = board(card);
    let target = a_permanent(&mut state, &mut registry, what, (controller, controller));
    let spell = a_spell(&mut state, &registry, card, cast);
    if what == Permanent::Attacker {
        in_the_declare_attackers_step(&mut state, controller);
    }
    let before = as_it_is(&state, target);

    cast_is_refused(&mut state, &registry, spell, vec![Target::Object(target)]);

    assert!(as_it_is(&state, target) == before && before.is_some());
    assert!(state.players[0].life == 20 && state.players[1].life == 20);
    std::mem::forget((registry, state));
}

/// A spell with one target, cast by `caster` at the other player's
/// permanent, which that player destroys in response with `answer` (a
/// spell of their own, cast with the first on the stack and resolved
/// first, CR 608.1): its only target gone, the first spell does nothing
/// as it resolves (608.2b) and is put into its caster's graveyard. Nothing
/// is made, no effect is left, no player's life has changed, and a second
/// permanent beside the target is as it was.
fn does_nothing_once_its_target_is_gone((card, what, answer, cast): (Box<dyn CardBehavior>, Permanent, Box<dyn CardBehavior>, Cast)) {
    let (mut registry, mut state, card) = board(card);
    let answer = registry.the_card(answer);
    let other = 1 - cast.by;
    let target = a_permanent(&mut state, &mut registry, what, (other, other));
    let beside = a_permanent(&mut state, &mut registry, what, (other, other));
    let spell = a_spell(&mut state, &registry, card, cast);
    let response = holds(&mut state, &registry, answer, PlayerId(other));
    if what == Permanent::Attacker {
        in_the_declare_attackers_step(&mut state, other);
    }
    let (objects, beside_before) = (state.objects.len(), as_it_is(&state, beside));
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, spell, vec![Target::Object(target)]);
    play(&mut state, &registry, &Action::PassPriority);
    assert!(state.priority_player == Some(PlayerId(other)));
    casts(&mut state, &registry, response, vec![Target::Object(target)]);
    all_pass(&mut state, &registry);
    // The answer has resolved and the first spell is still on the stack.
    assert!(state.stack.len() == 1 && state.stack[0].as_spell() == Some(spell));
    assert!(state.get_object(target).expect("still an object").zone == Zone::Graveyard);
    all_pass(&mut state, &registry);

    // The whole game after is the game before with the target in its
    // owner's graveyard by the answer, the answer there too and its mana
    // spent, and the first spell resolved for nothing (CR 608.2b):
    // nothing else. An answer that destroys puts the target there as it
    // resolves, and is put there after it (608.2n); one that deals
    // damage is there first, the target dying of the damage as the
    // state-based actions are next checked (704.5g).
    let by_damage = registry.card_data(answer).expect("registered").name == "Lightning Bolt";
    if by_damage {
        expected.is_buried(response, other);
        expected.is_buried(target, other);
    } else {
        expected.is_buried(target, other);
        expected.is_buried(response, other);
    }
    expected.a_creature_died = what.is_a_creature();
    expected.players[usize::from(other)].mana = 0;
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));

    assert!(state.stack.is_empty());
    assert!(state.get_object(target).expect("still an object").zone == Zone::Graveyard);
    assert!(rests(&state, spell, cast));
    assert!(state.get_object(response).expect("still an object").zone == Zone::Graveyard);
    assert!(as_it_is(&state, beside) == beside_before);
    assert!(state.objects.len() == objects && state.until_end_of_turn.is_empty());
    assert!(state.players[0].life == 20 && state.players[1].life == 20);
    std::mem::forget((registry, state));
}

use crate::cards::doom_blade::DoomBlade;
use crate::cards::isd::{ancient_grudge::AncientGrudge, bramblecrush::Bramblecrush, naturalize::Naturalize, rebuke::Rebuke};
use crate::cards::isd::{smite_the_monstrous::SmiteTheMonstrous, urgent_exorcism::UrgentExorcism, victim_of_night::VictimOfNight};

// Doom Blade: "Destroy target nonblack creature."
through_the_stack! {
    doom_blade_destroys_the_second_players_creature: destroys((Box::new(DoomBlade), Permanent::Creature, FIRST, (1, 1), Guard::Nothing));
    doom_blade_cast_by_the_second_player_destroys_the_first_players: destroys((Box::new(DoomBlade), Permanent::Creature, SECOND, (0, 0), Guard::Nothing));
    doom_blade_destroys_your_own_creature: destroys((Box::new(DoomBlade), Permanent::Creature, FIRST, (0, 0), Guard::Nothing));
    doom_blade_destroys_a_creature_you_control_and_the_other_player_owns: destroys((Box::new(DoomBlade), Permanent::Creature, FIRST, (1, 0), Guard::Nothing));
    doom_blade_at_an_indestructible_creature_does_nothing_to_it: destroys((Box::new(DoomBlade), Permanent::Creature, FIRST, (1, 1), Guard::Indestructible));
    doom_blade_at_a_creature_with_a_regeneration_shield_taps_it_and_uses_the_shield: destroys((Box::new(DoomBlade), Permanent::Creature, FIRST, (1, 1), Guard::Shield));
    doom_blade_is_not_cast_at_the_other_players_black_creature: is_not_cast_at((Box::new(DoomBlade), Permanent::Black, FIRST, 1));
    doom_blade_is_not_cast_at_your_own_black_creature: is_not_cast_at((Box::new(DoomBlade), Permanent::Black, SECOND, 1));
    doom_blade_is_not_cast_at_an_artifact: is_not_cast_at((Box::new(DoomBlade), Permanent::Artifact, FIRST, 1));
    doom_blade_does_nothing_once_its_target_is_gone: does_nothing_once_its_target_is_gone((Box::new(DoomBlade), Permanent::Creature, Box::new(LightningBolt), FIRST));
}

// Bramblecrush: "Destroy target noncreature permanent."
through_the_stack! {
    bramblecrush_destroys_the_second_players_artifact: destroys((Box::new(Bramblecrush), Permanent::Artifact, FIRST, (1, 1), Guard::Nothing));
    bramblecrush_cast_by_the_second_player_destroys_the_first_players_artifact: destroys((Box::new(Bramblecrush), Permanent::Artifact, SECOND, (0, 0), Guard::Nothing));
    bramblecrush_destroys_your_own_artifact: destroys((Box::new(Bramblecrush), Permanent::Artifact, FIRST, (0, 0), Guard::Nothing));
    bramblecrush_destroys_an_enchantment: destroys((Box::new(Bramblecrush), Permanent::Enchantment, FIRST, (1, 1), Guard::Nothing));
    bramblecrush_destroys_a_land: destroys((Box::new(Bramblecrush), Permanent::Land, FIRST, (1, 1), Guard::Nothing));
    bramblecrush_destroys_a_planeswalker: destroys((Box::new(Bramblecrush), Permanent::Planeswalker, FIRST, (1, 1), Guard::Nothing));
    bramblecrush_is_not_cast_at_a_creature: is_not_cast_at((Box::new(Bramblecrush), Permanent::Creature, FIRST, 1));
    bramblecrush_does_nothing_once_its_target_is_gone: does_nothing_once_its_target_is_gone((Box::new(Bramblecrush), Permanent::Artifact, Box::new(Naturalize), FIRST));
}

// Naturalize: "Destroy target artifact or enchantment."
through_the_stack! {
    naturalize_destroys_the_second_players_artifact: destroys((Box::new(Naturalize), Permanent::Artifact, FIRST, (1, 1), Guard::Nothing));
    naturalize_cast_by_the_second_player_destroys_the_first_players_artifact: destroys((Box::new(Naturalize), Permanent::Artifact, SECOND, (0, 0), Guard::Nothing));
    naturalize_destroys_your_own_enchantment: destroys((Box::new(Naturalize), Permanent::Enchantment, FIRST, (0, 0), Guard::Nothing));
    naturalize_destroys_the_second_players_enchantment: destroys((Box::new(Naturalize), Permanent::Enchantment, FIRST, (1, 1), Guard::Nothing));
    naturalize_at_an_indestructible_artifact_does_nothing_to_it: destroys((Box::new(Naturalize), Permanent::Artifact, FIRST, (1, 1), Guard::Indestructible));
    naturalize_is_not_cast_at_a_creature: is_not_cast_at((Box::new(Naturalize), Permanent::Creature, FIRST, 1));
    naturalize_is_not_cast_at_a_land: is_not_cast_at((Box::new(Naturalize), Permanent::Land, FIRST, 1));
    naturalize_is_not_cast_at_a_planeswalker: is_not_cast_at((Box::new(Naturalize), Permanent::Planeswalker, FIRST, 1));
    naturalize_does_nothing_once_its_target_is_gone: does_nothing_once_its_target_is_gone((Box::new(Naturalize), Permanent::Artifact, Box::new(AncientGrudge), FIRST));
}

// Ancient Grudge: "Destroy target artifact."
through_the_stack! {
    ancient_grudge_destroys_the_second_players_artifact: destroys((Box::new(AncientGrudge), Permanent::Artifact, FIRST, (1, 1), Guard::Nothing));
    ancient_grudge_cast_by_the_second_player_destroys_the_first_players_artifact: destroys((Box::new(AncientGrudge), Permanent::Artifact, SECOND, (0, 0), Guard::Nothing));
    ancient_grudge_destroys_your_own_artifact: destroys((Box::new(AncientGrudge), Permanent::Artifact, FIRST, (0, 0), Guard::Nothing));
    ancient_grudge_flashed_back_destroys_an_artifact_and_is_exiled: destroys((Box::new(AncientGrudge), Permanent::Artifact, FLASHBACK, (1, 1), Guard::Nothing));
    ancient_grudge_is_not_cast_at_an_enchantment: is_not_cast_at((Box::new(AncientGrudge), Permanent::Enchantment, FIRST, 1));
    ancient_grudge_is_not_cast_at_a_creature: is_not_cast_at((Box::new(AncientGrudge), Permanent::Creature, FIRST, 1));
    ancient_grudge_does_nothing_once_its_target_is_gone: does_nothing_once_its_target_is_gone((Box::new(AncientGrudge), Permanent::Artifact, Box::new(Naturalize), FIRST));
}

// Urgent Exorcism: "Destroy target Spirit or enchantment."
through_the_stack! {
    urgent_exorcism_destroys_the_second_players_spirit: destroys((Box::new(UrgentExorcism), Permanent::Spirit, FIRST, (1, 1), Guard::Nothing));
    urgent_exorcism_cast_by_the_second_player_destroys_the_first_players_spirit: destroys((Box::new(UrgentExorcism), Permanent::Spirit, SECOND, (0, 0), Guard::Nothing));
    urgent_exorcism_destroys_your_own_spirit: destroys((Box::new(UrgentExorcism), Permanent::Spirit, FIRST, (0, 0), Guard::Nothing));
    urgent_exorcism_destroys_an_enchantment: destroys((Box::new(UrgentExorcism), Permanent::Enchantment, FIRST, (1, 1), Guard::Nothing));
    urgent_exorcism_is_not_cast_at_a_creature_that_is_no_spirit: is_not_cast_at((Box::new(UrgentExorcism), Permanent::Creature, FIRST, 1));
    urgent_exorcism_is_not_cast_at_an_artifact: is_not_cast_at((Box::new(UrgentExorcism), Permanent::Artifact, FIRST, 1));
    urgent_exorcism_does_nothing_once_its_target_is_gone: does_nothing_once_its_target_is_gone((Box::new(UrgentExorcism), Permanent::Spirit, Box::new(LightningBolt), FIRST));
}

// Smite the Monstrous: "Destroy target creature with power 4 or greater."
through_the_stack! {
    smite_the_monstrous_destroys_the_second_players_four_power: destroys((Box::new(SmiteTheMonstrous), Permanent::Monstrous, FIRST, (1, 1), Guard::Nothing));
    smite_the_monstrous_cast_by_the_second_player_destroys_the_first_players: destroys((Box::new(SmiteTheMonstrous), Permanent::Monstrous, SECOND, (0, 0), Guard::Nothing));
    smite_the_monstrous_destroys_your_own_four_power: destroys((Box::new(SmiteTheMonstrous), Permanent::Monstrous, FIRST, (0, 0), Guard::Nothing));
    smite_the_monstrous_is_not_cast_at_a_creature_of_power_two: is_not_cast_at((Box::new(SmiteTheMonstrous), Permanent::Creature, FIRST, 1));
    smite_the_monstrous_is_not_cast_at_an_artifact: is_not_cast_at((Box::new(SmiteTheMonstrous), Permanent::Artifact, FIRST, 1));
    smite_the_monstrous_does_nothing_once_its_target_is_gone: does_nothing_once_its_target_is_gone((Box::new(SmiteTheMonstrous), Permanent::Monstrous, Box::new(LightningBolt), FIRST));
}

// Victim of Night: "Destroy target non-Vampire, non-Werewolf, non-Zombie creature."
through_the_stack! {
    victim_of_night_destroys_the_second_players_creature: destroys((Box::new(VictimOfNight), Permanent::Creature, FIRST, (1, 1), Guard::Nothing));
    victim_of_night_cast_by_the_second_player_destroys_the_first_players: destroys((Box::new(VictimOfNight), Permanent::Creature, SECOND, (0, 0), Guard::Nothing));
    victim_of_night_destroys_your_own_spirit: destroys((Box::new(VictimOfNight), Permanent::Spirit, FIRST, (0, 0), Guard::Nothing));
    victim_of_night_is_not_cast_at_a_vampire: is_not_cast_at((Box::new(VictimOfNight), Permanent::Vampire, FIRST, 1));
    victim_of_night_is_not_cast_at_a_werewolf: is_not_cast_at((Box::new(VictimOfNight), Permanent::Werewolf, FIRST, 1));
    victim_of_night_is_not_cast_at_a_zombie: is_not_cast_at((Box::new(VictimOfNight), Permanent::Zombie, FIRST, 1));
    victim_of_night_is_not_cast_at_an_enchantment: is_not_cast_at((Box::new(VictimOfNight), Permanent::Enchantment, FIRST, 1));
    victim_of_night_does_nothing_once_its_target_is_gone: does_nothing_once_its_target_is_gone((Box::new(VictimOfNight), Permanent::Creature, Box::new(LightningBolt), FIRST));
}

// Rebuke: "Destroy target attacking creature."
through_the_stack! {
    rebuke_destroys_a_creature_attacking_you: destroys((Box::new(Rebuke), Permanent::Attacker, FIRST, (1, 1), Guard::Nothing));
    rebuke_cast_by_the_second_player_destroys_a_creature_attacking_them: destroys((Box::new(Rebuke), Permanent::Attacker, SECOND, (0, 0), Guard::Nothing));
    rebuke_destroys_your_own_attacking_creature: destroys((Box::new(Rebuke), Permanent::Attacker, FIRST, (0, 0), Guard::Nothing));
    rebuke_at_an_attacker_with_a_regeneration_shield_takes_it_out_of_combat: destroys((Box::new(Rebuke), Permanent::Attacker, FIRST, (1, 1), Guard::Shield));
    rebuke_is_not_cast_at_a_creature_that_is_not_attacking: is_not_cast_at((Box::new(Rebuke), Permanent::Creature, FIRST, 1));
    rebuke_does_nothing_once_its_target_is_gone: does_nothing_once_its_target_is_gone((Box::new(Rebuke), Permanent::Attacker, Box::new(LightningBolt), FIRST));
}

/// "Target creature gets +P/+T [and gains a keyword] until end of turn."
/// cast by `caster` at `controller`'s creature and resolved, read back
/// through the engine's own power, toughness and keywords (CR 613.4c,
/// 613.1f): that much more of each than before, the keyword if the text
/// gives one, untapped if the text untaps it (701.21a) and otherwise
/// tapped as it was, and nothing else about the creature changed. A
/// second creature beside it reads what it read before, and the spell is
/// in its caster's graveyard.
fn pumps((card, (power_up, toughness_up), keyword, untaps, cast, controller): (Box<dyn CardBehavior>, (i32, i32), Option<crate::types::Keyword>, bool, Cast, u8)) {
    let (mut registry, mut state, card) = board(card);
    let target = a_permanent(&mut state, &mut registry, Permanent::Creature, (controller, controller));
    let beside = a_permanent(&mut state, &mut registry, Permanent::Creature, (controller, controller));
    // Tapped, both, where the text untaps its target: the one is untapped and the other not.
    state.get_object_mut(target).expect("just created").tapped = untaps;
    state.get_object_mut(beside).expect("just created").tapped = untaps;
    let spell = a_spell(&mut state, &registry, card, cast);
    let read = |state: &GameState, id| (state.effective_power(id, &registry), state.effective_toughness(id, &registry));
    let (pt, beside_pt) = (read(&state, target), read(&state, beside));
    let (before, beside_before) = (as_it_is(&state, target).expect("there"), as_it_is(&state, beside));
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, vec![Target::Object(target)]);

    // The whole game after is the game before with the creature that much
    // larger as the layers have it, untapped if the text untaps it, and
    // the spell resolved. How many effects until end of turn the engine
    // keeps for that is its own affair and is not held to a number: what
    // they come to on every permanent is.
    let pumped = expected.of(target);
    *pumped = Seen { power_now: pumped.power_now.map(|p| p + power_up), toughness_now: pumped.toughness_now.map(|t| t + toughness_up), tapped: pumped.tapped && !untaps, ..*pumped };
    expected.effects_until_end_of_turn = state.until_end_of_turn.len();
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));

    assert!(read(&state, target) == (pt.0.map(|p| p + power_up), pt.1.map(|t| t + toughness_up)));
    if let Some(keyword) = keyword {
        assert!(state.has_keyword(target, keyword, &registry) && !state.has_keyword(beside, keyword, &registry));
    }
    assert!(as_it_is(&state, target) == Some(AsItWas { tapped: before.tapped && !untaps, ..before }));
    assert!(read(&state, beside) == beside_pt && as_it_is(&state, beside) == beside_before);
    assert!(state.players[0].life == 20 && state.players[1].life == 20);
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

use crate::cards::giant_growth::GiantGrowth;
use crate::cards::isd::{moment_of_heroism::MomentOfHeroism, rangers_guile::RangersGuile, spidery_grasp::SpideryGrasp};
use crate::types::Keyword;

// Giant Growth: "Target creature gets +3/+3 until end of turn."
through_the_stack! {
    giant_growth_gives_your_creature_three_and_three: pumps((Box::new(GiantGrowth), (3, 3), None, false, FIRST, 0));
    giant_growth_gives_the_other_players_creature_three_and_three: pumps((Box::new(GiantGrowth), (3, 3), None, false, FIRST, 1));
    giant_growth_cast_by_the_second_player_gives_their_creature_three_and_three: pumps((Box::new(GiantGrowth), (3, 3), None, false, SECOND, 1));
    giant_growth_is_not_cast_at_an_artifact: is_not_cast_at((Box::new(GiantGrowth), Permanent::Artifact, FIRST, 0));
    giant_growth_does_nothing_once_its_target_is_gone: does_nothing_once_its_target_is_gone((Box::new(GiantGrowth), Permanent::Creature, Box::new(DoomBlade), FIRST));
}

// Moment of Heroism: "Target creature gets +2/+2 and gains lifelink until end of turn."
through_the_stack! {
    moment_of_heroism_gives_your_creature_two_and_two_and_lifelink: pumps((Box::new(MomentOfHeroism), (2, 2), Some(Keyword::Lifelink), false, FIRST, 0));
    moment_of_heroism_gives_the_other_players_creature_two_and_two_and_lifelink: pumps((Box::new(MomentOfHeroism), (2, 2), Some(Keyword::Lifelink), false, FIRST, 1));
    moment_of_heroism_cast_by_the_second_player_gives_their_creature_two_and_two: pumps((Box::new(MomentOfHeroism), (2, 2), Some(Keyword::Lifelink), false, SECOND, 1));
    moment_of_heroism_is_not_cast_at_a_land: is_not_cast_at((Box::new(MomentOfHeroism), Permanent::Land, FIRST, 0));
    moment_of_heroism_does_nothing_once_its_target_is_gone: does_nothing_once_its_target_is_gone((Box::new(MomentOfHeroism), Permanent::Creature, Box::new(LightningBolt), FIRST));
}

// Ranger's Guile: "Target creature you control gets +1/+1 and gains hexproof until end of turn."
through_the_stack! {
    rangers_guile_gives_your_creature_one_and_one_and_hexproof: pumps((Box::new(RangersGuile), (1, 1), Some(Keyword::Hexproof), false, FIRST, 0));
    rangers_guile_cast_by_the_second_player_gives_their_creature_one_and_one_and_hexproof: pumps((Box::new(RangersGuile), (1, 1), Some(Keyword::Hexproof), false, SECOND, 1));
    rangers_guile_is_not_cast_at_the_other_players_creature: is_not_cast_at((Box::new(RangersGuile), Permanent::Creature, FIRST, 1));
    rangers_guile_cast_by_the_second_player_is_not_cast_at_the_first_players_creature: is_not_cast_at((Box::new(RangersGuile), Permanent::Creature, SECOND, 0));
    rangers_guile_is_not_cast_at_your_enchantment: is_not_cast_at((Box::new(RangersGuile), Permanent::Enchantment, FIRST, 0));
}

// Spidery Grasp: "Untap target creature. It gets +2/+4 and gains reach until end of turn."
through_the_stack! {
    spidery_grasp_untaps_your_creature_and_gives_it_two_and_four_and_reach: pumps((Box::new(SpideryGrasp), (2, 4), Some(Keyword::Reach), true, FIRST, 0));
    spidery_grasp_untaps_the_other_players_creature_and_gives_it_two_and_four: pumps((Box::new(SpideryGrasp), (2, 4), Some(Keyword::Reach), true, FIRST, 1));
    spidery_grasp_cast_by_the_second_player_untaps_their_creature: pumps((Box::new(SpideryGrasp), (2, 4), Some(Keyword::Reach), true, SECOND, 1));
    spidery_grasp_is_not_cast_at_a_planeswalker: is_not_cast_at((Box::new(SpideryGrasp), Permanent::Planeswalker, FIRST, 0));
    spidery_grasp_does_nothing_once_its_target_is_gone: does_nothing_once_its_target_is_gone((Box::new(SpideryGrasp), Permanent::Creature, Box::new(LightningBolt), FIRST));
}

/// How much a damage spell deals as it resolves: a constant of each
/// harness.
#[derive(Clone, Copy)]
enum Amount {
    Fixed(u32),
    /// 5 if a creature died this turn, else 3 (Brimstone Volley's morbid,
    /// CR 700.4): which, the harness says.
    Morbid { died: bool },
}

impl Amount {
    /// The amount, the board set up as it says.
    fn on(self, state: &mut GameState) -> u32 {
        match self {
            Amount::Fixed(n) => n,
            Amount::Morbid { died } => {
                state.creature_died_this_turn = died;
                if died { 5 } else { 3 }
            }
        }
    }
}

/// "~ deals N damage to <target>." cast by `cast` at `controller`'s
/// creature (`what` it is: a 2/2, or a 2/6), `marked` damage on it
/// already, and resolved, the state-based actions checked: with N and
/// what was marked at least its toughness it has been destroyed and is in
/// its owner's graveyard (CR 704.5g), and with less it is on the
/// battlefield with N more damage marked than before and otherwise as it
/// was (120.3e). A second creature beside it is as it was, no player's
/// life has changed, and the spell rests where a spell cast so rests.
fn damages_a_creature((card, amount, (what, marked), cast, controller): (Box<dyn CardBehavior>, Amount, (Permanent, u32), Cast, u8)) {
    let (mut registry, mut state, card) = board(card);
    let target = a_permanent(&mut state, &mut registry, what, (controller, controller));
    let beside = a_permanent(&mut state, &mut registry, what, (controller, controller));
    state.get_object_mut(target).expect("just created").damage_marked = marked;
    let n = amount.on(&mut state);
    let spell = a_spell(&mut state, &registry, card, cast);
    let toughness = state.get_object(target).expect("just created").toughness.expect("a creature");
    let (before, beside_before) = (as_it_is(&state, target).expect("there"), as_it_is(&state, beside));
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, vec![Target::Object(target)]);

    // The whole game after is the game before with the spell resolved
    // and the damage marked on the creature, or the creature dead of it
    // and in its owner's graveyard: nothing else. It dies as the
    // state-based actions are next checked (CR 704.5g), which is after
    // the spell has been put into its graveyard (608.2n), so that the
    // spell is under it there if one player owns both.
    expected.has_resolved(spell, cast, state.active_player);
    if i64::from(marked + n) >= i64::from(toughness) {
        expected.is_buried(target, controller);
        expected.a_creature_died = true;
    } else {
        expected.of(target).damage = marked + n;
    }
    assert!(the_same(&everything(&state, &registry), &expected));

    let o = state.get_object(target).expect("still an object");
    if i64::from(marked + n) >= i64::from(toughness) {
        assert!(o.zone == Zone::Graveyard && o.owner == PlayerId(controller) && o.damage_marked == 0);
        assert!(state.players[usize::from(controller)].graveyard_order.contains(&target));
    } else {
        assert!(as_it_is(&state, target) == Some(AsItWas { damage: marked + n, ..before }));
    }
    assert!(as_it_is(&state, beside) == beside_before && beside_before.is_some());
    assert!(state.players[0].life == 20 && state.players[1].life == 20);
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

/// The same at a player, `at`, from 20 life: that player has N life fewer
/// (CR 120.3a) and has not lost, the other has as many as before, a
/// creature of each player's is as it was, and the spell is in its
/// caster's graveyard.
fn damages_a_player((card, amount, cast, at): (Box<dyn CardBehavior>, Amount, Cast, u8)) {
    let (mut registry, mut state, card) = board(card);
    let creatures = [a_permanent(&mut state, &mut registry, Permanent::Creature, (0, 0)), a_permanent(&mut state, &mut registry, Permanent::Creature, (1, 1))];
    let n = amount.on(&mut state);
    let spell = a_spell(&mut state, &registry, card, cast);
    let before = [as_it_is(&state, creatures[0]), as_it_is(&state, creatures[1])];
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, vec![Target::Player(PlayerId(at))]);

    // The whole game after is the game before with that much life gone
    // from the player and the spell resolved: nothing else.
    expected.players[usize::from(at)].life -= i32::try_from(n).expect("small");
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));

    for p in 0..2u8 {
        let lost = if p == at { i32::try_from(n).expect("small") } else { 0 };
        assert!(state.players[usize::from(p)].life == 20 - lost && !state.players[usize::from(p)].lost);
        assert!(as_it_is(&state, creatures[usize::from(p)]) == before[usize::from(p)]);
    }
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

/// The same at `controller`'s planeswalker with `loyalty` counters: N of
/// them are removed (CR 120.3c) and no damage is marked on it, and with
/// none left it has been put into its owner's graveyard (704.5i). No
/// player's life has changed, and the spell is in its caster's graveyard.
fn damages_a_planeswalker((card, amount, loyalty, cast, controller): (Box<dyn CardBehavior>, Amount, u32, Cast, u8)) {
    use crate::types::CounterType;
    let (mut registry, mut state, card) = board(card);
    let target = a_permanent(&mut state, &mut registry, Permanent::Planeswalker, (controller, controller));
    state.get_object_mut(target).expect("just created").counters.insert(CounterType::Loyalty, loyalty);
    let n = amount.on(&mut state);
    let spell = a_spell(&mut state, &registry, card, cast);
    let before = as_it_is(&state, target);
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, vec![Target::Object(target)]);

    // The whole game after is the game before with the spell resolved
    // and that many counters gone from the planeswalker, or the
    // planeswalker in its owner's graveyard, put there as the state-based
    // actions are checked after the spell has resolved: nothing else.
    expected.has_resolved(spell, cast, state.active_player);
    if n >= loyalty {
        expected.is_buried(target, controller);
    } else {
        expected.of(target).counters = loyalty - n;
    }
    assert!(the_same(&everything(&state, &registry), &expected));

    let o = state.get_object(target).expect("still an object");
    if n >= loyalty {
        assert!(o.zone == Zone::Graveyard && o.owner == PlayerId(controller));
    } else {
        assert!(as_it_is(&state, target) == before && o.damage_marked == 0);
        assert!(o.counters.get(&CounterType::Loyalty).copied() == Some(loyalty - n));
    }
    assert!(state.players[0].life == 20 && state.players[1].life == 20);
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

use crate::cards::isd::{brimstone_volley::BrimstoneVolley, geistflame::Geistflame};

// Lightning Bolt: "Lightning Bolt deals 3 damage to any target."
through_the_stack! {
    lightning_bolt_destroys_the_other_players_small_creature: damages_a_creature((Box::new(LightningBolt), Amount::Fixed(3), (Permanent::Creature, 0), FIRST, 1));
    lightning_bolt_cast_by_the_second_player_destroys_the_first_players_small_creature: damages_a_creature((Box::new(LightningBolt), Amount::Fixed(3), (Permanent::Creature, 0), SECOND, 0));
    lightning_bolt_destroys_your_own_small_creature: damages_a_creature((Box::new(LightningBolt), Amount::Fixed(3), (Permanent::Creature, 0), FIRST, 0));
    lightning_bolt_marks_three_on_a_stout_creature: damages_a_creature((Box::new(LightningBolt), Amount::Fixed(3), (Permanent::Stout, 0), FIRST, 1));
    lightning_bolt_takes_three_life_from_the_other_player: damages_a_player((Box::new(LightningBolt), Amount::Fixed(3), FIRST, 1));
    lightning_bolt_takes_three_life_from_its_caster: damages_a_player((Box::new(LightningBolt), Amount::Fixed(3), FIRST, 0));
    lightning_bolt_cast_by_the_second_player_takes_three_life_from_the_first: damages_a_player((Box::new(LightningBolt), Amount::Fixed(3), SECOND, 0));
    lightning_bolt_takes_three_loyalty_of_five: damages_a_planeswalker((Box::new(LightningBolt), Amount::Fixed(3), 5, FIRST, 1));
    lightning_bolt_takes_the_last_three_loyalty: damages_a_planeswalker((Box::new(LightningBolt), Amount::Fixed(3), 3, FIRST, 1));
    lightning_bolt_is_not_cast_at_an_artifact: is_not_cast_at((Box::new(LightningBolt), Permanent::Artifact, FIRST, 1));
    lightning_bolt_is_not_cast_at_a_land: is_not_cast_at((Box::new(LightningBolt), Permanent::Land, FIRST, 1));
    lightning_bolt_does_nothing_once_its_target_is_gone: does_nothing_once_its_target_is_gone((Box::new(LightningBolt), Permanent::Creature, Box::new(DoomBlade), FIRST));
}

// Lava Axe: "Lava Axe deals 5 damage to target player or planeswalker."
through_the_stack! {
    lava_axe_takes_five_life_from_the_other_player: damages_a_player((Box::new(LavaAxe), Amount::Fixed(5), FIRST, 1));
    lava_axe_takes_five_life_from_its_caster: damages_a_player((Box::new(LavaAxe), Amount::Fixed(5), FIRST, 0));
    lava_axe_cast_by_the_second_player_takes_five_life_from_the_first: damages_a_player((Box::new(LavaAxe), Amount::Fixed(5), SECOND, 0));
    lava_axe_takes_five_loyalty_of_six: damages_a_planeswalker((Box::new(LavaAxe), Amount::Fixed(5), 6, FIRST, 1));
    lava_axe_takes_the_last_five_loyalty: damages_a_planeswalker((Box::new(LavaAxe), Amount::Fixed(5), 5, FIRST, 1));
    lava_axe_takes_all_of_three_loyalty: damages_a_planeswalker((Box::new(LavaAxe), Amount::Fixed(5), 3, SECOND, 0));
    lava_axe_is_not_cast_at_a_creature: is_not_cast_at((Box::new(LavaAxe), Permanent::Creature, FIRST, 1));
    lava_axe_is_not_cast_at_an_enchantment: is_not_cast_at((Box::new(LavaAxe), Permanent::Enchantment, FIRST, 1));
}

// Geistflame: "Geistflame deals 1 damage to any target."
through_the_stack! {
    geistflame_marks_one_on_the_other_players_creature: damages_a_creature((Box::new(Geistflame), Amount::Fixed(1), (Permanent::Creature, 0), FIRST, 1));
    geistflame_cast_by_the_second_player_marks_one_on_the_first_players: damages_a_creature((Box::new(Geistflame), Amount::Fixed(1), (Permanent::Creature, 0), SECOND, 0));
    geistflame_marks_one_on_your_own_creature: damages_a_creature((Box::new(Geistflame), Amount::Fixed(1), (Permanent::Creature, 0), FIRST, 0));
    geistflame_destroys_a_creature_with_a_point_of_damage_already: damages_a_creature((Box::new(Geistflame), Amount::Fixed(1), (Permanent::Creature, 1), FIRST, 1));
    geistflame_takes_one_life_from_the_other_player: damages_a_player((Box::new(Geistflame), Amount::Fixed(1), FIRST, 1));
    geistflame_flashed_back_takes_one_life_and_is_exiled: damages_a_player((Box::new(Geistflame), Amount::Fixed(1), FLASHBACK, 1));
    geistflame_flashed_back_marks_one_on_a_creature_and_is_exiled: damages_a_creature((Box::new(Geistflame), Amount::Fixed(1), (Permanent::Creature, 0), FLASHBACK, 1));
    geistflame_cast_by_the_second_player_takes_one_life_from_the_first: damages_a_player((Box::new(Geistflame), Amount::Fixed(1), SECOND, 0));
    geistflame_takes_one_loyalty_of_three: damages_a_planeswalker((Box::new(Geistflame), Amount::Fixed(1), 3, FIRST, 1));
    geistflame_takes_the_last_loyalty: damages_a_planeswalker((Box::new(Geistflame), Amount::Fixed(1), 1, FIRST, 1));
    geistflame_is_not_cast_at_an_artifact: is_not_cast_at((Box::new(Geistflame), Permanent::Artifact, FIRST, 1));
    geistflame_does_nothing_once_its_target_is_gone: does_nothing_once_its_target_is_gone((Box::new(Geistflame), Permanent::Creature, Box::new(DoomBlade), FIRST));
}

// Brimstone Volley: "Brimstone Volley deals 3 damage to any target. Morbid:
// 5 damage instead if a creature died this turn."
through_the_stack! {
    brimstone_volley_destroys_the_other_players_small_creature: damages_a_creature((Box::new(BrimstoneVolley), Amount::Morbid { died: false }, (Permanent::Creature, 0), FIRST, 1));
    brimstone_volley_marks_three_on_a_stout_creature: damages_a_creature((Box::new(BrimstoneVolley), Amount::Morbid { died: false }, (Permanent::Stout, 0), FIRST, 1));
    brimstone_volley_after_a_death_marks_five_on_a_stout_creature: damages_a_creature((Box::new(BrimstoneVolley), Amount::Morbid { died: true }, (Permanent::Stout, 0), FIRST, 1));
    brimstone_volley_cast_by_the_second_player_after_a_death_marks_five: damages_a_creature((Box::new(BrimstoneVolley), Amount::Morbid { died: true }, (Permanent::Stout, 0), SECOND, 0));
    brimstone_volley_after_a_death_destroys_a_stout_creature_with_a_point_of_damage: damages_a_creature((Box::new(BrimstoneVolley), Amount::Morbid { died: true }, (Permanent::Stout, 1), FIRST, 1));
    brimstone_volley_takes_three_life_from_the_other_player: damages_a_player((Box::new(BrimstoneVolley), Amount::Morbid { died: false }, FIRST, 1));
    brimstone_volley_after_a_death_takes_five_life_from_the_other_player: damages_a_player((Box::new(BrimstoneVolley), Amount::Morbid { died: true }, FIRST, 1));
    brimstone_volley_after_a_death_takes_five_life_from_its_caster: damages_a_player((Box::new(BrimstoneVolley), Amount::Morbid { died: true }, SECOND, 1));
    brimstone_volley_takes_three_loyalty_of_five: damages_a_planeswalker((Box::new(BrimstoneVolley), Amount::Morbid { died: false }, 5, FIRST, 1));
    brimstone_volley_after_a_death_takes_all_five_loyalty: damages_a_planeswalker((Box::new(BrimstoneVolley), Amount::Morbid { died: true }, 5, FIRST, 1));
    brimstone_volley_is_not_cast_at_a_land: is_not_cast_at((Box::new(BrimstoneVolley), Permanent::Land, FIRST, 1));
    brimstone_volley_does_nothing_once_its_target_is_gone: does_nothing_once_its_target_is_gone((Box::new(BrimstoneVolley), Permanent::Creature, Box::new(DoomBlade), FIRST));
}

/// `cards` plain creature cards in `who`'s library, top first.
fn a_library(state: &mut GameState, registry: &mut CardRegistry, who: u8, cards: usize) -> [Option<ObjectId>; 4] {
    let mut library = [None; 4];
    for slot in library.iter_mut().take(cards) {
        let id = a_card_of(state, registry, A_CREATURE_CARD, who, Zone::Library);
        // A branch on the player, not an index by it: `proofs::actions::
        // library` says why.
        if who == 0 {
            state.players[0].library_order.push(id);
        } else {
            state.players[1].library_order.push(id);
        }
        *slot = Some(id);
    }
    library
}

/// A plain card in `zone`, the player `whose` names its owner: a creature
/// card (a 2/2) if `creature`, and a sorcery card if not.
fn a_card_in(state: &mut GameState, registry: &mut CardRegistry, whose: u8, zone: Zone, creature: bool) -> ObjectId {
    let id = a_card_of(state, registry, if creature { A_CREATURE_CARD } else { A_SORCERY_CARD }, whose, zone);
    if zone == Zone::Graveyard {
        if whose == 0 {
            state.players[0].graveyard_order.push(id);
        } else {
            state.players[1].graveyard_order.push(id);
        }
    }
    id
}

/// "Target player mills N cards." cast at the player `who` names, their
/// library of `cards` cards, and resolved: the top N of it, or all of it
/// if there are fewer, are in their graveyard, top first (CR 701.17a), the
/// rest are their library in the order they were, and a player who milled
/// an empty library has not drawn from one and has not lost (701.17b,
/// 704.5b). The other player's library is untouched.
fn mills((card, n, cards, cast, who): (Box<dyn CardBehavior>, usize, usize, Cast, u8)) {
    let (mut registry, mut state, card) = board(card);
    let library = a_library(&mut state, &mut registry, who, cards);
    let other = a_library(&mut state, &mut registry, 1 - who, 1);
    let spell = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, vec![Target::Player(PlayerId(who))]);

    let milled = n.min(cards);
    // The whole game after is the game before with those cards in the
    // player's graveyard, top first, and the spell resolved: nothing else.
    for _ in 0..milled {
        expected.takes_the_top_card(who, Zone::Graveyard);
    }
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));
    let player = &state.players[usize::from(who)];
    // The caster's graveyard holds the spell too, on top, if it rests there.
    let theirs = player.graveyard_order.len() - usize::from(cast.by == who && !cast.flashback);
    assert!(player.library_order.len() == cards - milled && theirs == milled && !player.has_drawn_from_empty && !player.lost);
    for k in 0..cards {
        let id = library[k].expect("made");
        let o = state.get_object(id).expect("still an object");
        if k < milled {
            assert!(o.zone == Zone::Graveyard && player.graveyard_order[k] == id);
        } else {
            assert!(o.zone == Zone::Library && player.library_order[k - milled] == id);
        }
    }
    assert!(state.get_object(other[0].expect("made")).expect("still an object").zone == Zone::Library);
    assert!(state.players[usize::from(1 - who)].library_order.len() == 1 && !state.players[usize::from(1 - who)].lost);
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

/// "Create N P/T <colour> <subtype> creature tokens [with a keyword]."
/// cast and resolved on a board with a creature of each player's: N new
/// permanents, each a token, a creature of that power, toughness, colour
/// and subtype (and keyword), untapped under the spell's caster (CR 111.1,
/// 111.2), read back through the engine's own characteristics; the two
/// creatures are as they were, and nothing else was made.
fn makes_tokens((card, n, (power, toughness), colour, subtype, keyword, cast): (Box<dyn CardBehavior>, u64, (i32, i32), crate::types::Color, &str, Option<crate::types::Keyword>, Cast)) {
    let (mut registry, mut state, card) = board(card);
    let creatures = [a_permanent(&mut state, &mut registry, Permanent::Creature, (0, 0)), a_permanent(&mut state, &mut registry, Permanent::Creature, (1, 1))];
    let spell = a_spell(&mut state, &registry, card, cast);
    let (objects, before) = (state.objects.len(), [as_it_is(&state, creatures[0]), as_it_is(&state, creatures[1])]);
    let you = PlayerId(cast.by);
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, Vec::new());

    // The whole game after is the game before with the tokens made and
    // the spell resolved: nothing else.
    for k in 1..=n {
        expected.is_a_new_token(ObjectId(spell.0 + k), cast.by, (power, toughness));
    }
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));

    assert!(state.objects.len() == objects + usize::try_from(n).expect("a few"));
    for k in 1..=n {
        let id = ObjectId(spell.0 + k);
        let t = state.get_object(id).expect("made");
        assert!(t.is_token && t.zone == Zone::Battlefield && t.controller == you && t.owner == you && !t.tapped);
        assert!(state.is_creature(id, &registry));
        if let Some(keyword) = keyword {
            assert!(state.has_keyword(id, keyword, &registry));
        }
        assert!(state.effective_power(id, &registry) == Some(power) && state.effective_toughness(id, &registry) == Some(toughness));
        assert!(t.colors == [colour] && t.subtypes.len() == 1 && t.subtypes[0] == subtype);
    }
    assert!(as_it_is(&state, creatures[0]) == before[0] && as_it_is(&state, creatures[1]) == before[1]);
    assert!(state.players[0].life == 20 && state.players[1].life == 20);
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

/// Gnaw to the Bone ("You gain 2 life for each creature card in your
/// graveyard.") cast and resolved, `creatures` creature cards and one
/// other card in its caster's graveyard and a creature card in the other
/// player's: its caster has twice that many life more (CR 119.3), the
/// other player as much as before, and every card is where it was.
fn gnaw_to_the_bone((creatures, cast): (usize, Cast)) {
    let (mut registry, mut state, card) = board(Box::new(crate::cards::isd::gnaw_to_the_bone::GnawToTheBone));
    let (you, other) = (cast.by, 1 - cast.by);
    for _ in 0..creatures {
        a_card_in(&mut state, &mut registry, you, Zone::Graveyard, true);
    }
    a_card_in(&mut state, &mut registry, you, Zone::Graveyard, false);
    a_card_in(&mut state, &mut registry, other, Zone::Graveyard, true);
    let spell = a_spell(&mut state, &registry, card, cast);
    let buried = [state.players[0].graveyard_order.len(), state.players[1].graveyard_order.len()];
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, Vec::new());

    // The whole game after is the game before with the life gained and
    // the spell resolved: nothing else.
    expected.players[usize::from(you)].life += 2 * i32::try_from(creatures).expect("a few");
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));

    assert!(state.players[usize::from(you)].life == 20 + 2 * i32::try_from(creatures).expect("a few"));
    assert!(state.players[usize::from(other)].life == 20);
    // Cast from the hand it joins its caster's graveyard; flashed back it leaves it.
    let now = if cast.flashback { buried[usize::from(you)] - 1 } else { buried[usize::from(you)] + 1 };
    assert!(state.players[usize::from(you)].graveyard_order.len() == now);
    assert!(state.players[usize::from(other)].graveyard_order.len() == buried[usize::from(other)]);
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

/// Bump in the Night ("Target opponent loses 3 life.") cast at the other
/// player and resolved: that player has 3 life fewer (CR 119.3) and has
/// not lost, its caster as many as before, and a creature of each
/// player's is as it was.
fn bump_in_the_night(cast: Cast) {
    let (mut registry, mut state, card) = board(Box::new(crate::cards::isd::bump_in_the_night::BumpInTheNight));
    let creatures = [a_permanent(&mut state, &mut registry, Permanent::Creature, (0, 0)), a_permanent(&mut state, &mut registry, Permanent::Creature, (1, 1))];
    let spell = a_spell(&mut state, &registry, card, cast);
    let before = [as_it_is(&state, creatures[0]), as_it_is(&state, creatures[1])];
    let at = 1 - cast.by;
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, vec![Target::Player(PlayerId(at))]);

    // The whole game after is the game before with the life lost and the
    // spell resolved: nothing else.
    expected.players[usize::from(at)].life -= 3;
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));

    assert!(state.players[usize::from(at)].life == 17 && state.players[usize::from(cast.by)].life == 20);
    assert!(!state.players[0].lost && !state.players[1].lost);
    assert!(as_it_is(&state, creatures[0]) == before[0] && as_it_is(&state, creatures[1]) == before[1]);
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

/// A spell with one target cast by `cast` at a player its text does not
/// let it target (`at`): the engine refuses the cast (CR 601.2c) and
/// nothing is done.
fn is_not_cast_at_the_player((card, cast, at): (Box<dyn CardBehavior>, Cast, u8)) {
    let (registry, mut state, card) = board(card);
    let spell = a_spell(&mut state, &registry, card, cast);

    cast_is_refused(&mut state, &registry, spell, vec![Target::Player(PlayerId(at))]);

    assert!(state.players[0].life == 20 && state.players[1].life == 20);
    std::mem::forget((registry, state));
}

use crate::cards::isd::{bump_in_the_night::BumpInTheNight, dream_twist::DreamTwist, midnight_haunting::MidnightHaunting};
use crate::cards::isd::{moan_of_the_unhallowed::MoanOfTheUnhallowed, think_twice::ThinkTwice};
use crate::types::Color;

// Think Twice: "Draw a card." Flashback {2}{U}.
through_the_stack! {
    think_twice_cast_by_the_first_player_draws_the_top_of_two: draws((Box::new(ThinkTwice), 1, 2, FIRST));
    think_twice_cast_by_the_second_player_draws_the_top_of_two: draws((Box::new(ThinkTwice), 1, 2, SECOND));
    think_twice_draws_the_last_card_of_a_library: draws((Box::new(ThinkTwice), 1, 1, FIRST));
    think_twice_flashed_back_draws_a_card_and_is_exiled: draws((Box::new(ThinkTwice), 1, 2, FLASHBACK));
}

// Dream Twist: "Target player mills three cards." Flashback {1}{U}.
through_the_stack! {
    dream_twist_mills_the_top_three_of_the_other_players_four: mills((Box::new(DreamTwist), 3, 4, FIRST, 1));
    dream_twist_mills_the_top_three_of_its_casters_four: mills((Box::new(DreamTwist), 3, 4, FIRST, 0));
    dream_twist_cast_by_the_second_player_mills_the_first_players_three: mills((Box::new(DreamTwist), 3, 3, SECOND, 0));
    dream_twist_mills_all_of_a_library_of_two: mills((Box::new(DreamTwist), 3, 2, FIRST, 1));
    dream_twist_mills_nothing_from_an_empty_library: mills((Box::new(DreamTwist), 3, 0, FIRST, 1));
    dream_twist_flashed_back_mills_three_and_is_exiled: mills((Box::new(DreamTwist), 3, 4, FLASHBACK, 1));
    dream_twist_is_not_cast_at_a_creature: is_not_cast_at((Box::new(DreamTwist), Permanent::Creature, FIRST, 1));
}

// Midnight Haunting: "Create two 1/1 white Spirit creature tokens with flying."
through_the_stack! {
    midnight_haunting_makes_its_caster_two_flying_spirits: makes_tokens((Box::new(MidnightHaunting), 2, (1, 1), Color::White, "Spirit", Some(Keyword::Flying), FIRST));
    midnight_haunting_cast_by_the_second_player_makes_them_two_flying_spirits: makes_tokens((Box::new(MidnightHaunting), 2, (1, 1), Color::White, "Spirit", Some(Keyword::Flying), SECOND));
}

// Moan of the Unhallowed: "Create two 2/2 black Zombie creature tokens." Flashback {5}{B}{B}.
through_the_stack! {
    moan_of_the_unhallowed_makes_its_caster_two_zombies: makes_tokens((Box::new(MoanOfTheUnhallowed), 2, (2, 2), Color::Black, "Zombie", None, FIRST));
    moan_of_the_unhallowed_cast_by_the_second_player_makes_them_two_zombies: makes_tokens((Box::new(MoanOfTheUnhallowed), 2, (2, 2), Color::Black, "Zombie", None, SECOND));
    moan_of_the_unhallowed_flashed_back_makes_two_zombies_and_is_exiled: makes_tokens((Box::new(MoanOfTheUnhallowed), 2, (2, 2), Color::Black, "Zombie", None, FLASHBACK));
}

// Gnaw to the Bone: "You gain 2 life for each creature card in your graveyard." Flashback {2}{G}.
through_the_stack! {
    gnaw_to_the_bone_gains_nothing_with_no_creature_card: gnaw_to_the_bone((0, FIRST));
    gnaw_to_the_bone_gains_two_for_one_creature_card: gnaw_to_the_bone((1, FIRST));
    gnaw_to_the_bone_gains_four_for_two_creature_cards: gnaw_to_the_bone((2, FIRST));
    gnaw_to_the_bone_cast_by_the_second_player_gains_them_four: gnaw_to_the_bone((2, SECOND));
    gnaw_to_the_bone_flashed_back_gains_two_and_is_exiled: gnaw_to_the_bone((1, FLASHBACK));
}

// Bump in the Night: "Target opponent loses 3 life." Flashback {5}{R}.
through_the_stack! {
    bump_in_the_night_takes_three_life_from_the_second_player: bump_in_the_night(FIRST);
    bump_in_the_night_cast_by_the_second_player_takes_three_life_from_the_first: bump_in_the_night(SECOND);
    bump_in_the_night_flashed_back_takes_three_life_and_is_exiled: bump_in_the_night(FLASHBACK);
    bump_in_the_night_is_not_cast_at_its_caster: is_not_cast_at_the_player((Box::new(BumpInTheNight), FIRST, 0));
    bump_in_the_night_cast_by_the_second_player_is_not_cast_at_themselves: is_not_cast_at_the_player((Box::new(BumpInTheNight), SECOND, 1));
    bump_in_the_night_is_not_cast_at_a_creature: is_not_cast_at((Box::new(BumpInTheNight), Permanent::Creature, FIRST, 1));
}

/// What a spell gives each creature of one side until end of turn.
#[derive(Clone, Copy)]
enum ToAll {
    /// Creatures you control get +2/+0 (Rally the Peasants).
    YoursPlusTwo,
    /// Vampire creatures you control get +2/+0 and gain first strike
    /// (Vampiric Fury).
    YourVampiresPlusTwoAndFirstStrike,
    /// Creatures your opponents control get -4/-0 (Hysterical Blindness).
    TheirsMinusFour,
    /// Creatures you control gain protection from non-Human creatures
    /// (Spare from Evil).
    YoursProtectionFromNonHumans,
}

/// A spell that gives every creature of one side something until end of
/// turn, cast and resolved on a board of its caster's creature, its
/// caster's Vampire, the other player's Vampire and the other player's
/// Human: each creature the text names has it, read back through the
/// engine's own power, toughness, keywords and protection (CR 611.2c: the
/// creatures there as it resolves), and each other creature reads what it
/// read before; nothing is tapped, damaged or moved.
fn gives_each((card, does, cast): (Box<dyn CardBehavior>, ToAll, Cast)) {
    let (mut registry, mut state, card) = board(card);
    let (you, other) = (cast.by, 1 - cast.by);
    let creatures = [
        a_permanent(&mut state, &mut registry, Permanent::Creature, (you, you)),
        a_permanent(&mut state, &mut registry, Permanent::Vampire, (you, you)),
        a_permanent(&mut state, &mut registry, Permanent::Vampire, (other, other)),
        a_permanent(&mut state, &mut registry, Permanent::Human, (other, other)),
    ];
    let spell = a_spell(&mut state, &registry, card, cast);
    let read = |state: &GameState, id| (state.effective_power(id, &registry), state.effective_toughness(id, &registry));
    let mut before = [((None, None), None); 4];
    for (i, &c) in creatures.iter().enumerate() {
        before[i] = (read(&state, c), as_it_is(&state, c));
    }
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, Vec::new());

    for (i, &c) in creatures.iter().enumerate() {
        let (yours, vampire) = (i < 2, i == 1 || i == 2);
        let (up, first_strike, protected) = match does {
            ToAll::YoursPlusTwo => (if yours { 2 } else { 0 }, false, false),
            ToAll::YourVampiresPlusTwoAndFirstStrike => (if yours && vampire { 2 } else { 0 }, yours && vampire, false),
            ToAll::TheirsMinusFour => (if yours { 0 } else { -4 }, false, false),
            ToAll::YoursProtectionFromNonHumans => (0, false, yours),
        };
        let seen = expected.of(c);
        seen.power_now = seen.power_now.map(|p| p + up);
        let ((power, toughness), was) = before[i];
        assert!(read(&state, c) == (power.map(|p: i32| p + up), toughness) && as_it_is(&state, c) == was);
        assert!(state.has_keyword(c, Keyword::FirstStrike, &registry) == first_strike);
        // From the other player's Vampire, which is no Human, and not from their Human.
        if i < 2 {
            assert!(state.has_protection_from(c, creatures[2], &registry) == protected);
            assert!(!state.has_protection_from(c, creatures[3], &registry));
        }
    }
    // The whole game after is the game before with that power on each
    // creature the text names and the spell resolved: nothing else. How
    // many effects the engine keeps for it until end of turn is the
    // engine's own; what they come to is what was read above.
    expected.effects_until_end_of_turn = state.until_end_of_turn.len();
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

/// What a spell does to each of up to two target creatures.
#[derive(Clone, Copy)]
enum ToEach {
    /// Puts a +1/+1 counter on it (Travel Preparations).
    Counter,
    /// Taps it (Feeling of Dread).
    Tap,
    /// It can't block this turn (Nightbird's Clutches).
    CantBlock,
}

/// "... each of up to two target creatures" cast at the first `targets`
/// of two creatures of the other player's and resolved, a third creature
/// beside them: each one targeted has had `does` done to it, read back
/// through the engine (a counter and the +1/+1 it gives, CR 122.1a,
/// 613.4c; tapped, 701.21a; unable to block), and each not targeted is as
/// it was. The engine asks for the set of targets once the cast is begun
/// (601.2c), nothing yet paid, and the cast goes on from the answer,
/// which names none, one or both.
fn does_to_each_of_up_to_two((card, does, targets, cast): (Box<dyn CardBehavior>, ToEach, usize, Cast)) {
    use crate::actions::ResolvedChoice;
    use crate::state::{AwaitingAction, ResolutionChoiceKind};
    use crate::types::CounterType;
    let (mut registry, mut state, card) = board(card);
    let other = 1 - cast.by;
    let creatures = [
        a_permanent(&mut state, &mut registry, Permanent::Creature, (other, other)),
        a_permanent(&mut state, &mut registry, Permanent::Creature, (other, other)),
        a_permanent(&mut state, &mut registry, Permanent::Creature, (other, other)),
    ];
    let spell = a_spell(&mut state, &registry, card, cast);
    let chosen = [Target::Object(creatures[0]), Target::Object(creatures[1])];
    let read = |state: &GameState, id| (state.effective_power(id, &registry), state.effective_toughness(id, &registry));
    let mut before = [((None, None), None); 3];
    for (i, &c) in creatures.iter().enumerate() {
        before[i] = (read(&state, c), as_it_is(&state, c));
    }
    let mut expected = everything(&state, &registry);

    {
        let caster = PlayerId(cast.by);
        let action = the_cast(&state, &registry, spell, Vec::new());
        play(&mut state, &registry, &action);
        // Asked which, with nothing paid and the card where it was.
        assert!(matches!(&state.awaiting_action, Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTargetSet { min: 0, max: 2, .. }, .. }) if *player == caster));
        assert!(state.stack.is_empty() && state.players[usize::from(cast.by)].mana_pool.total() > 0);
        let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTargetSet(chosen[..targets].to_vec()) };
        play(&mut state, &registry, &answer);
        assert!(state.stack.len() == 1 && state.stack[0].as_spell() == Some(spell) && state.awaiting_action.is_none());
        assert!(state.players[usize::from(cast.by)].mana_pool.total() == 0 && state.priority_player == Some(caster));
        all_pass(&mut state, &registry);
        assert!(state.stack.is_empty());
        std::mem::forget((action, answer));
    }

    for (i, &c) in creatures.iter().enumerate() {
        let ((power, toughness), was) = before[i];
        let was = was.expect("there");
        let hit = i < targets;
        let grown = i32::from(hit && matches!(does, ToEach::Counter));
        let o = state.get_object(c).expect("still an object");
        assert!(o.counters.get(&CounterType::PlusOnePlusOne).copied().unwrap_or(0) == u32::from(hit && matches!(does, ToEach::Counter)));
        assert!(as_it_is(&state, c) == Some(AsItWas { tapped: was.tapped || (hit && matches!(does, ToEach::Tap)), ..was }));
        assert!(read(&state, c) == (power.map(|p: i32| p + grown), toughness.map(|t: i32| t + grown)));
        assert!(state.can_block(c, &registry) != (hit && matches!(does, ToEach::CantBlock)));
        if hit {
            let seen = expected.of(c);
            match does {
                ToEach::Counter => {
                    seen.counters += 1;
                    seen.power_now = seen.power_now.map(|p| p + 1);
                    seen.toughness_now = seen.toughness_now.map(|t| t + 1);
                }
                ToEach::Tap => seen.tapped = true,
                ToEach::CantBlock => {}
            }
        }
    }
    // The whole game after is the game before with that done to each
    // creature targeted and the spell resolved: nothing else. The effects
    // the engine keeps until end of turn are its own; that a creature
    // cannot block was asked of the engine above.
    expected.effects_until_end_of_turn = state.until_end_of_turn.len();
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

use crate::cards::isd::{feeling_of_dread::FeelingOfDread, hysterical_blindness::HystericalBlindness, nightbirds_clutches::NightbirdsClutches};
use crate::cards::isd::{rally_the_peasants::RallyThePeasants, spare_from_evil::SpareFromEvil, travel_preparations::TravelPreparations, vampiric_fury::VampiricFury};

// Rally the Peasants: "Creatures you control get +2/+0 until end of turn." Flashback {2}{R}.
through_the_stack! {
    rally_the_peasants_gives_its_casters_creatures_two_power: gives_each((Box::new(RallyThePeasants), ToAll::YoursPlusTwo, FIRST));
    rally_the_peasants_cast_by_the_second_player_gives_theirs_two_power: gives_each((Box::new(RallyThePeasants), ToAll::YoursPlusTwo, SECOND));
    rally_the_peasants_flashed_back_gives_two_power_and_is_exiled: gives_each((Box::new(RallyThePeasants), ToAll::YoursPlusTwo, FLASHBACK));
}

// Vampiric Fury: "Vampire creatures you control get +2/+0 and gain first strike until end of turn."
through_the_stack! {
    vampiric_fury_gives_its_casters_vampires_two_power_and_first_strike: gives_each((Box::new(VampiricFury), ToAll::YourVampiresPlusTwoAndFirstStrike, FIRST));
    vampiric_fury_cast_by_the_second_player_gives_their_vampires_two_power: gives_each((Box::new(VampiricFury), ToAll::YourVampiresPlusTwoAndFirstStrike, SECOND));
}

// Hysterical Blindness: "Creatures your opponents control get -4/-0 until end of turn."
through_the_stack! {
    hysterical_blindness_takes_four_power_from_the_other_players_creatures: gives_each((Box::new(HystericalBlindness), ToAll::TheirsMinusFour, FIRST));
    hysterical_blindness_cast_by_the_second_player_takes_four_power_from_the_firsts: gives_each((Box::new(HystericalBlindness), ToAll::TheirsMinusFour, SECOND));
}

// Spare from Evil: "Creatures you control gain protection from non-Human creatures until end of turn."
through_the_stack! {
    spare_from_evil_protects_its_casters_creatures_from_what_is_no_human: gives_each((Box::new(SpareFromEvil), ToAll::YoursProtectionFromNonHumans, FIRST));
    spare_from_evil_cast_by_the_second_player_protects_theirs: gives_each((Box::new(SpareFromEvil), ToAll::YoursProtectionFromNonHumans, SECOND));
}

// Feeling of Dread: "Tap up to two target creatures." Flashback {1}{U}.
through_the_stack! {
    feeling_of_dread_at_no_creature_taps_none: does_to_each_of_up_to_two((Box::new(FeelingOfDread), ToEach::Tap, 0, FIRST));
    feeling_of_dread_at_one_creature_taps_it: does_to_each_of_up_to_two((Box::new(FeelingOfDread), ToEach::Tap, 1, FIRST));
    feeling_of_dread_at_two_creatures_taps_both: does_to_each_of_up_to_two((Box::new(FeelingOfDread), ToEach::Tap, 2, FIRST));
    feeling_of_dread_cast_by_the_second_player_taps_two_of_the_first_players: does_to_each_of_up_to_two((Box::new(FeelingOfDread), ToEach::Tap, 2, SECOND));
    feeling_of_dread_flashed_back_taps_two_and_is_exiled: does_to_each_of_up_to_two((Box::new(FeelingOfDread), ToEach::Tap, 2, FLASHBACK));
    feeling_of_dread_is_not_cast_at_an_artifact: is_not_cast_at((Box::new(FeelingOfDread), Permanent::Artifact, FIRST, 1));
}

// Nightbird's Clutches: "Up to two target creatures can't block this turn." Flashback {3}{R}.
through_the_stack! {
    nightbirds_clutches_at_no_creature_stops_none_blocking: does_to_each_of_up_to_two((Box::new(NightbirdsClutches), ToEach::CantBlock, 0, FIRST));
    nightbirds_clutches_at_one_creature_stops_it_blocking: does_to_each_of_up_to_two((Box::new(NightbirdsClutches), ToEach::CantBlock, 1, FIRST));
    nightbirds_clutches_at_two_creatures_stops_both_blocking: does_to_each_of_up_to_two((Box::new(NightbirdsClutches), ToEach::CantBlock, 2, FIRST));
    nightbirds_clutches_cast_by_the_second_player_stops_two_blocking: does_to_each_of_up_to_two((Box::new(NightbirdsClutches), ToEach::CantBlock, 2, SECOND));
    nightbirds_clutches_flashed_back_stops_two_blocking_and_is_exiled: does_to_each_of_up_to_two((Box::new(NightbirdsClutches), ToEach::CantBlock, 2, FLASHBACK));
    nightbirds_clutches_is_not_cast_at_a_land: is_not_cast_at((Box::new(NightbirdsClutches), Permanent::Land, FIRST, 1));
}

// Travel Preparations: "Put a +1/+1 counter on each of up to two target creatures." Flashback {1}{W}.
through_the_stack! {
    travel_preparations_at_no_creature_puts_no_counter: does_to_each_of_up_to_two((Box::new(TravelPreparations), ToEach::Counter, 0, FIRST));
    travel_preparations_at_one_creature_puts_a_counter_on_it: does_to_each_of_up_to_two((Box::new(TravelPreparations), ToEach::Counter, 1, FIRST));
    travel_preparations_at_two_creatures_puts_a_counter_on_each: does_to_each_of_up_to_two((Box::new(TravelPreparations), ToEach::Counter, 2, FIRST));
    travel_preparations_cast_by_the_second_player_puts_a_counter_on_each_of_two: does_to_each_of_up_to_two((Box::new(TravelPreparations), ToEach::Counter, 2, SECOND));
    travel_preparations_flashed_back_puts_two_counters_and_is_exiled: does_to_each_of_up_to_two((Box::new(TravelPreparations), ToEach::Counter, 2, FLASHBACK));
    travel_preparations_is_not_cast_at_an_enchantment: is_not_cast_at((Box::new(TravelPreparations), Permanent::Enchantment, FIRST, 1));
}

/// Silent Departure ("Return target creature to its owner's hand.") cast
/// at `owner`'s creature under `controller` and resolved: the creature is
/// in its owner's hand, under its owner, as a new object with no damage
/// and untapped (CR 400.7), whoever controlled it; a second creature
/// beside it is as it was.
fn silent_departure((cast, (owner, controller)): (Cast, (u8, u8))) {
    let (mut registry, mut state, card) = board(Box::new(crate::cards::isd::silent_departure::SilentDeparture));
    let target = a_permanent(&mut state, &mut registry, Permanent::Creature, (owner, controller));
    let beside = a_permanent(&mut state, &mut registry, Permanent::Creature, (owner, controller));
    let spell = a_spell(&mut state, &registry, card, cast);
    let beside_before = as_it_is(&state, beside);
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, vec![Target::Object(target)]);

    // The whole game after is the game before with the creature in its
    // owner's hand and the spell resolved: nothing else.
    expected.goes_to(target, Zone::Hand);
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));

    let o = state.get_object(target).expect("still an object");
    assert!(o.zone == Zone::Hand && o.controller == PlayerId(owner) && o.owner == PlayerId(owner) && !o.tapped && o.damage_marked == 0);
    assert!(as_it_is(&state, beside) == beside_before && beside_before.is_some());
    assert!(state.players[0].life == 20 && state.players[1].life == 20);
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

/// Grasp of Phantoms ("Put target creature on top of its owner's
/// library.") cast at `owner`'s creature under `controller`, their library
/// of `cards` cards, and resolved: the creature is the top card of its
/// owner's library (CR 401.4), a card there and no longer a permanent, and
/// the cards that were there are under it in the order they were.
fn grasp_of_phantoms((cards, cast, (owner, controller)): (usize, Cast, (u8, u8))) {
    let (mut registry, mut state, card) = board(Box::new(crate::cards::isd::grasp_of_phantoms::GraspOfPhantoms));
    let library = a_library(&mut state, &mut registry, owner, cards);
    let target = a_permanent(&mut state, &mut registry, Permanent::Creature, (owner, controller));
    let spell = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, vec![Target::Object(target)]);

    // The whole game after is the game before with the creature on top
    // of its owner's library and the spell resolved: nothing else.
    expected.is_put_on_top(target, owner);
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));

    let o = state.get_object(target).expect("still an object");
    assert!(o.zone == Zone::Library && o.controller == PlayerId(owner) && !o.tapped && o.damage_marked == 0);
    let order = &state.players[usize::from(owner)].library_order;
    assert!(order.len() == cards + 1 && order[0] == target);
    for k in 0..cards {
        assert!(order[k + 1] == library[k].expect("made"));
    }
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

/// Swords to Plowshares ("Exile target creature. Its controller gains
/// life equal to its power.") cast at `owner`'s creature under
/// `controller`, of power 2 or (`Monstrous`) 4, and resolved: the creature
/// is in exile, its owner's (CR 406.1), and the player who controlled it
/// has that much life more (119.3), the other as much as before; a second
/// creature beside it is as it was.
fn swords_to_plowshares((what, cast, (owner, controller)): (Permanent, Cast, (u8, u8))) {
    let (mut registry, mut state, card) = board(Box::new(crate::cards::swords_to_plowshares::SwordsToPlowshares));
    let target = a_permanent(&mut state, &mut registry, what, (owner, controller));
    let beside = a_permanent(&mut state, &mut registry, what, (owner, controller));
    let spell = a_spell(&mut state, &registry, card, cast);
    let power = if what == Permanent::Monstrous { 4 } else { 2 };
    let beside_before = as_it_is(&state, beside);
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, vec![Target::Object(target)]);

    // The whole game after is the game before with the creature in
    // exile, that life gained by the player who controlled it, and the
    // spell resolved: nothing else.
    expected.goes_to(target, Zone::Exile);
    expected.players[usize::from(controller)].life += power;
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));

    let o = state.get_object(target).expect("still an object");
    assert!(o.zone == Zone::Exile && o.controller == PlayerId(owner) && o.owner == PlayerId(owner));
    for p in 0..2u8 {
        assert!(state.players[usize::from(p)].life == 20 + if p == controller { power } else { 0 });
    }
    assert!(as_it_is(&state, beside) == beside_before && beside_before.is_some());
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

/// Traitorous Blood ("Gain control of target creature until end of turn.
/// Untap it. It gains trample and haste until end of turn.") cast at
/// `controller`'s tapped creature and resolved: its caster
/// controls it (CR 613.1b), its owner unchanged, it is untapped (701.21a)
/// and has trample and haste, read back through the engine's own
/// keywords, its damage is as it was, and a second creature beside it is
/// as it was and has neither keyword.
fn traitorous_blood((cast, controller): (Cast, u8)) {
    let (mut registry, mut state, card) = board(Box::new(crate::cards::isd::traitorous_blood::TraitorousBlood));
    let target = a_permanent(&mut state, &mut registry, Permanent::Creature, (controller, controller));
    let beside = a_permanent(&mut state, &mut registry, Permanent::Creature, (controller, controller));
    state.get_object_mut(target).expect("just created").tapped = true;
    state.get_object_mut(beside).expect("just created").tapped = true;
    let spell = a_spell(&mut state, &registry, card, cast);
    let (before, beside_before) = (as_it_is(&state, target).expect("there"), as_it_is(&state, beside));
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, vec![Target::Object(target)]);

    // The whole game after is the game before with the creature untapped
    // under the spell's caster, come under their control this turn if it
    // was not theirs (CR 302.6), and the spell resolved: nothing else.
    // The effects the engine keeps until end of turn are its own; the
    // keywords they give are asked of the engine below.
    let seen = expected.of(target);
    seen.tapped = false;
    seen.controller = PlayerId(cast.by);
    seen.sick = seen.sick || controller != cast.by;
    expected.effects_until_end_of_turn = state.until_end_of_turn.len();
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));

    assert!(as_it_is(&state, target) == Some(AsItWas { tapped: false, controller: PlayerId(cast.by), ..before }));
    assert!(state.get_object(target).expect("still an object").owner == PlayerId(controller));
    assert!(state.has_keyword(target, Keyword::Trample, &registry) && state.has_keyword(target, Keyword::Haste, &registry));
    assert!(as_it_is(&state, beside) == beside_before);
    assert!(!state.has_keyword(beside, Keyword::Trample, &registry) && !state.has_keyword(beside, Keyword::Haste, &registry));
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

/// A spell that moves its one target card from a zone that is not the
/// battlefield to another, cast at a creature card of the player `whose`
/// names and resolved: the card is in the zone the text names, under its
/// owner (CR 400.3, 108.3), no longer in the graveyard's order if it came
/// from there, and on the battlefield untapped, a creature and summoning
/// sick (302.6); a second card beside it where it was is where it was.
fn moves_a_card((card, from, to, cast, whose): (Box<dyn CardBehavior>, Zone, Zone, Cast, u8)) {
    let (mut registry, mut state, card) = board(card);
    let target = a_card_in(&mut state, &mut registry, whose, from, true);
    let beside = a_card_in(&mut state, &mut registry, whose, from, true);
    let spell = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, vec![Target::Object(target)]);

    // The whole game after is the game before with the card in the zone
    // the text names, a 2/2 creature come under its owner's control this
    // turn if that is the battlefield, and the spell resolved: nothing
    // else.
    if from == Zone::Graveyard {
        expected.leaves_the_graveyard(target, whose);
    }
    let seen = expected.of(target);
    seen.zone = to;
    if to == Zone::Battlefield {
        (seen.sick, seen.power_now, seen.toughness_now) = (true, Some(2), Some(2));
    }
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));

    let o = state.get_object(target).expect("still an object");
    assert!(o.zone == to && o.owner == PlayerId(whose) && o.controller == PlayerId(whose) && !o.tapped);
    if to == Zone::Battlefield {
        assert!(o.summoning_sick && state.is_creature(target, &registry));
    }
    assert!(!state.players[usize::from(whose)].graveyard_order.contains(&target));
    assert!(state.get_object(beside).expect("still an object").zone == from);
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

/// A spell with one target cast at a card (a creature card or not) in a
/// zone that is not the battlefield, the player `whose` names its owner,
/// where its text does not let it target that card: the engine refuses
/// the cast (CR 601.2c), and the card is where it was.
fn is_not_cast_at_the_card((card, zone, creature, cast, whose): (Box<dyn CardBehavior>, Zone, bool, Cast, u8)) {
    let (mut registry, mut state, card) = board(card);
    let target = a_card_in(&mut state, &mut registry, whose, zone, creature);
    let spell = a_spell(&mut state, &registry, card, cast);

    cast_is_refused(&mut state, &registry, spell, vec![Target::Object(target)]);

    assert!(state.get_object(target).expect("still an object").zone == zone);
    std::mem::forget((registry, state));
}

/// Runic Repetition ("Return target exiled card with flashback you own to
/// your hand.") cast at a card with flashback in exile (Think Twice) its
/// caster owns, and resolved: the card is in its owner's hand, and an
/// exiled card beside it is still in exile. At one the other player owns
/// (`yours` false), the engine refuses the cast and nothing moves.
fn runic_repetition((cast, yours): (Cast, bool)) {
    let (mut registry, mut state, card) = board(Box::new(crate::cards::isd::runic_repetition::RunicRepetition));
    let flashback = registry.the_card(Box::new(ThinkTwice));
    let owner = if yours { cast.by } else { 1 - cast.by };
    let target = state.create_card(flashback, PlayerId(owner), Zone::Exile, &registry);
    let beside = a_card_in(&mut state, &mut registry, cast.by, Zone::Exile, false);
    let spell = a_spell(&mut state, &registry, card, cast);

    if yours {
        let mut expected = everything(&state, &registry);
        cast_and_resolve(&mut state, &registry, spell, vec![Target::Object(target)]);
        // The whole game after is the game before with the card in its
        // owner's hand and the spell resolved: nothing else.
        expected.of(target).zone = Zone::Hand;
        expected.has_resolved(spell, cast, state.active_player);
        assert!(the_same(&everything(&state, &registry), &expected));
        let o = state.get_object(target).expect("still an object");
        assert!(o.zone == Zone::Hand && o.owner == PlayerId(owner) && o.controller == PlayerId(owner));
        assert!(rests(&state, spell, cast));
    } else {
        cast_is_refused(&mut state, &registry, spell, vec![Target::Object(target)]);
        assert!(state.get_object(target).expect("still an object").zone == Zone::Exile);
    }
    assert!(state.get_object(beside).expect("still an object").zone == Zone::Exile);
    std::mem::forget((registry, state));
}

use crate::cards::isd::{grasp_of_phantoms::GraspOfPhantoms, purify_the_grave::PurifyTheGrave, runic_repetition::RunicRepetition};
use crate::cards::isd::{silent_departure::SilentDeparture, traitorous_blood::TraitorousBlood, unburial_rites::UnburialRites};
use crate::cards::swords_to_plowshares::SwordsToPlowshares;

// Silent Departure: "Return target creature to its owner's hand." Flashback {4}{U}.
through_the_stack! {
    silent_departure_returns_the_other_players_creature: silent_departure((FIRST, (1, 1)));
    silent_departure_cast_by_the_second_player_returns_the_first_players: silent_departure((SECOND, (0, 0)));
    silent_departure_returns_your_own_creature: silent_departure((FIRST, (0, 0)));
    silent_departure_returns_a_creature_to_its_owner_not_its_controller: silent_departure((FIRST, (1, 0)));
    silent_departure_flashed_back_returns_a_creature_and_is_exiled: silent_departure((FLASHBACK, (1, 1)));
    silent_departure_is_not_cast_at_an_artifact: is_not_cast_at((Box::new(SilentDeparture), Permanent::Artifact, FIRST, 1));
    silent_departure_does_nothing_once_its_target_is_gone: does_nothing_once_its_target_is_gone((Box::new(SilentDeparture), Permanent::Creature, Box::new(LightningBolt), FIRST));
}

// Grasp of Phantoms: "Put target creature on top of its owner's library." Flashback {7}{U}.
through_the_stack! {
    grasp_of_phantoms_puts_the_other_players_creature_on_their_library_of_two: grasp_of_phantoms((2, FIRST, (1, 1)));
    grasp_of_phantoms_puts_a_creature_on_an_empty_library: grasp_of_phantoms((0, FIRST, (1, 1)));
    grasp_of_phantoms_cast_by_the_second_player_puts_the_first_players_on_their_library: grasp_of_phantoms((2, SECOND, (0, 0)));
    grasp_of_phantoms_puts_a_creature_on_its_owners_library_not_its_controllers: grasp_of_phantoms((1, FIRST, (1, 0)));
    grasp_of_phantoms_flashed_back_puts_a_creature_on_its_library_and_is_exiled: grasp_of_phantoms((1, FLASHBACK, (1, 1)));
    grasp_of_phantoms_is_not_cast_at_a_land: is_not_cast_at((Box::new(GraspOfPhantoms), Permanent::Land, FIRST, 1));
    grasp_of_phantoms_does_nothing_once_its_target_is_gone: does_nothing_once_its_target_is_gone((Box::new(GraspOfPhantoms), Permanent::Creature, Box::new(LightningBolt), FIRST));
}

// Swords to Plowshares: "Exile target creature. Its controller gains life equal to its power."
through_the_stack! {
    swords_to_plowshares_exiles_the_other_players_creature_and_they_gain_two: swords_to_plowshares((Permanent::Creature, FIRST, (1, 1)));
    swords_to_plowshares_cast_by_the_second_player_exiles_the_first_players: swords_to_plowshares((Permanent::Creature, SECOND, (0, 0)));
    swords_to_plowshares_exiles_your_own_creature_and_you_gain_two: swords_to_plowshares((Permanent::Creature, FIRST, (0, 0)));
    swords_to_plowshares_exiles_a_four_power_creature_and_its_controller_gains_four: swords_to_plowshares((Permanent::Monstrous, FIRST, (1, 1)));
    swords_to_plowshares_gives_the_life_to_its_controller_not_its_owner: swords_to_plowshares((Permanent::Creature, FIRST, (1, 0)));
    swords_to_plowshares_is_not_cast_at_an_enchantment: is_not_cast_at((Box::new(SwordsToPlowshares), Permanent::Enchantment, FIRST, 1));
    swords_to_plowshares_does_nothing_once_its_target_is_gone: does_nothing_once_its_target_is_gone((Box::new(SwordsToPlowshares), Permanent::Creature, Box::new(LightningBolt), FIRST));
}

// Traitorous Blood: "Gain control of target creature until end of turn. Untap it. It gains trample and haste until end of turn."
through_the_stack! {
    traitorous_blood_takes_the_other_players_creature: traitorous_blood((FIRST, 1));
    traitorous_blood_cast_by_the_second_player_takes_the_first_players_creature: traitorous_blood((SECOND, 0));
    traitorous_blood_on_your_own_creature_untaps_it_and_gives_it_the_keywords: traitorous_blood((FIRST, 0));
    traitorous_blood_is_not_cast_at_a_planeswalker: is_not_cast_at((Box::new(TraitorousBlood), Permanent::Planeswalker, FIRST, 1));
    traitorous_blood_does_nothing_once_its_target_is_gone: does_nothing_once_its_target_is_gone((Box::new(TraitorousBlood), Permanent::Creature, Box::new(LightningBolt), FIRST));
}

// Unburial Rites: "Return target creature card from your graveyard to the battlefield." Flashback {3}{W}.
through_the_stack! {
    unburial_rites_returns_a_creature_card_from_your_graveyard: moves_a_card((Box::new(UnburialRites), Zone::Graveyard, Zone::Battlefield, FIRST, 0));
    unburial_rites_cast_by_the_second_player_returns_one_from_theirs: moves_a_card((Box::new(UnburialRites), Zone::Graveyard, Zone::Battlefield, SECOND, 1));
    unburial_rites_flashed_back_returns_a_creature_card_and_is_exiled: moves_a_card((Box::new(UnburialRites), Zone::Graveyard, Zone::Battlefield, FLASHBACK, 0));
    unburial_rites_is_not_cast_at_a_card_in_the_other_players_graveyard: is_not_cast_at_the_card((Box::new(UnburialRites), Zone::Graveyard, true, FIRST, 1));
    unburial_rites_is_not_cast_at_a_card_that_is_no_creature: is_not_cast_at_the_card((Box::new(UnburialRites), Zone::Graveyard, false, FIRST, 0));
    unburial_rites_is_not_cast_at_a_creature_on_the_battlefield: is_not_cast_at((Box::new(UnburialRites), Permanent::Creature, FIRST, 0));
}

// Purify the Grave: "Exile target card from a graveyard." Flashback {W}.
through_the_stack! {
    purify_the_grave_exiles_a_card_from_the_other_players_graveyard: moves_a_card((Box::new(PurifyTheGrave), Zone::Graveyard, Zone::Exile, FIRST, 1));
    purify_the_grave_exiles_a_card_from_your_own_graveyard: moves_a_card((Box::new(PurifyTheGrave), Zone::Graveyard, Zone::Exile, FIRST, 0));
    purify_the_grave_cast_by_the_second_player_exiles_a_card_from_the_first_players: moves_a_card((Box::new(PurifyTheGrave), Zone::Graveyard, Zone::Exile, SECOND, 0));
    purify_the_grave_flashed_back_exiles_a_card_and_is_exiled: moves_a_card((Box::new(PurifyTheGrave), Zone::Graveyard, Zone::Exile, FLASHBACK, 1));
    purify_the_grave_is_not_cast_at_a_card_in_exile: is_not_cast_at_the_card((Box::new(PurifyTheGrave), Zone::Exile, true, FIRST, 1));
    purify_the_grave_is_not_cast_at_a_creature_on_the_battlefield: is_not_cast_at((Box::new(PurifyTheGrave), Permanent::Creature, FIRST, 1));
}

// Runic Repetition: "Return target exiled card with flashback you own to your hand."
through_the_stack! {
    runic_repetition_returns_your_exiled_card_with_flashback: runic_repetition((FIRST, true));
    runic_repetition_cast_by_the_second_player_returns_theirs: runic_repetition((SECOND, true));
    runic_repetition_is_not_cast_at_the_other_players_exiled_card: runic_repetition((FIRST, false));
    runic_repetition_is_not_cast_at_an_exiled_card_without_flashback: is_not_cast_at_the_card((Box::new(RunicRepetition), Zone::Exile, false, FIRST, 0));
    runic_repetition_is_not_cast_at_a_card_in_a_graveyard: is_not_cast_at_the_card((Box::new(RunicRepetition), Zone::Graveyard, false, FIRST, 0));
}

/// What "counter target spell" does to the spell it counters.
#[derive(Clone, Copy, PartialEq)]
enum Countered {
    /// Put into its owner's graveyard (CR 701.5a).
    Buried,
    /// Exiled instead (Dissipate, 614.1a).
    Exiled,
}

/// "Counter target spell." The player `first` names casts Divination with
/// two cards in their library, and `by` (the other player in response, or
/// the same player with their own spell on the stack) casts the counter at
/// it; each player passes and the counter resolves: Divination is off the
/// stack, in its owner's graveyard or (`Countered::Exiled`) in exile
/// instead, and has done nothing, the two cards still in the library; the
/// counter is in its caster's graveyard, the stack is empty and priority
/// is the active player's. `flashback`: Divination's place is taken by
/// Think Twice cast with flashback, which is exiled whichever counter it
/// was (702.34a).
fn counters((card, fate, first, by, flashback): (Box<dyn CardBehavior>, Countered, u8, u8, bool)) {
    let (mut registry, mut state, card) = board(card);
    let victim_card = registry.the_card(if flashback { Box::new(ThinkTwice) as Box<dyn CardBehavior> } else { Box::new(Divination) });
    let library = a_library(&mut state, &mut registry, first, 2);
    let victim = a_spell(&mut state, &registry, victim_card, Cast { by: first, flashback });
    let counter = holds(&mut state, &registry, card, PlayerId(by));
    let mut expected = everything(&state, &registry);

    // The spell to be countered, cast first; mana for both is in the pool
    // of a player who casts both, so the pool is not empty between them.
    let action = the_cast(&state, &registry, victim, Vec::new());
    play(&mut state, &registry, &action);
    assert!(state.stack.len() == 1 && state.stack[0].as_spell() == Some(victim) && state.priority_player == Some(PlayerId(first)));
    if by != first {
        play(&mut state, &registry, &Action::PassPriority);
        assert!(state.priority_player == Some(PlayerId(by)));
    }
    casts(&mut state, &registry, counter, vec![Target::Object(victim)]);
    assert!(state.stack.len() == 2);
    all_pass(&mut state, &registry);

    assert!(state.stack.is_empty());
    let v = state.get_object(victim).expect("still an object");
    let exiled = fate == Countered::Exiled || flashback;
    assert!(v.zone == if exiled { Zone::Exile } else { Zone::Graveyard } && v.owner == PlayerId(first));
    assert!(state.players[usize::from(first)].graveyard_order.contains(&victim) != exiled);
    for card in library.iter().take(2) {
        assert!(state.get_object(card.expect("made")).expect("still an object").zone == Zone::Library);
    }
    assert!(state.players[usize::from(first)].library_order.len() == 2);
    assert!(rests(&state, counter, Cast { by, flashback: false }));
    assert!(state.players[0].life == 20 && state.players[1].life == 20);
    // The whole game after is the game before both were cast with the
    // mana of both spent, the countered spell where the text puts it (it
    // goes there as the counter resolves, and so before the counter goes
    // to its own graveyard) and the counter resolved: nothing else.
    expected.players[usize::from(first)].mana = 0;
    if exiled {
        expected.goes_to(victim, Zone::Exile);
        if flashback {
            expected.leaves_the_graveyard(victim, first);
        }
    } else {
        expected.is_buried(victim, first);
    }
    expected.has_resolved(counter, Cast { by, flashback: false }, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state, action));
}

/// Lost in the Mist ("Counter target spell. Return target permanent to
/// its owner's hand.") cast by the second player at the first player's
/// Divination on the stack and at `controller`'s creature: Divination is
/// countered, in its owner's graveyard having drawn nothing, and the
/// creature is in its owner's hand (CR 701.5a, 400.3); a second creature
/// is as it was.
fn lost_in_the_mist(controller: u8) {
    let (mut registry, mut state, card) = board(Box::new(crate::cards::isd::lost_in_the_mist::LostInTheMist));
    let victim_card = registry.the_card(Box::new(Divination));
    let library = a_library(&mut state, &mut registry, 0, 2);
    let permanent = a_permanent(&mut state, &mut registry, Permanent::Creature, (controller, controller));
    let beside = a_permanent(&mut state, &mut registry, Permanent::Creature, (controller, controller));
    let victim = a_spell(&mut state, &registry, victim_card, FIRST);
    let counter = holds(&mut state, &registry, card, PlayerId(1));
    let beside_before = as_it_is(&state, beside);
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, victim, Vec::new());
    play(&mut state, &registry, &Action::PassPriority);
    casts_choosing(&mut state, &registry, counter, &[Target::Object(victim), Target::Object(permanent)]);
    all_pass(&mut state, &registry);

    assert!(state.stack.is_empty());
    let v = state.get_object(victim).expect("still an object");
    assert!(v.zone == Zone::Graveyard && state.players[0].graveyard_order.contains(&victim));
    assert!(state.players[0].library_order.len() == 2 && state.get_object(library[0].expect("made")).expect("still an object").zone == Zone::Library);
    let o = state.get_object(permanent).expect("still an object");
    assert!(o.zone == Zone::Hand && o.controller == PlayerId(controller) && !o.tapped && o.damage_marked == 0);
    assert!(as_it_is(&state, beside) == beside_before && beside_before.is_some());
    assert!(rests(&state, counter, SECOND));
    // The whole game after is the game before both were cast with the
    // mana of both spent, Divination in its owner's graveyard, the
    // creature in its owner's hand and the counter resolved: nothing else.
    expected.players[0].mana = 0;
    expected.is_buried(victim, 0);
    expected.goes_to(permanent, Zone::Hand);
    expected.has_resolved(counter, SECOND, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// A spell whose text has "As an additional cost to cast this spell,
/// sacrifice a creature", cast by `cast` naming one of its caster's two
/// creatures: that creature is in its owner's graveyard as soon as the
/// spell is cast (CR 601.2h), before anything resolves, and the other is
/// as it was throughout. Then what the spell does: Altar's Reap's caster
/// has drawn the top two of their library of three, or Infernal Plunge's
/// has three red mana and no other in their pool (106.4).
fn sacrifices_a_creature_to((card, draws, cast): (Box<dyn CardBehavior>, bool, Cast)) {
    let (mut registry, mut state, card) = board(card);
    let you = cast.by;
    let library = a_library(&mut state, &mut registry, you, 3);
    let paid = a_permanent(&mut state, &mut registry, Permanent::Creature, (you, you));
    let kept = a_permanent(&mut state, &mut registry, Permanent::Creature, (you, you));
    let theirs = a_permanent(&mut state, &mut registry, Permanent::Creature, (1 - you, 1 - you));
    let spell = a_spell(&mut state, &registry, card, cast);
    let before = [as_it_is(&state, kept), as_it_is(&state, theirs)];
    let mut expected = everything(&state, &registry);
    let Action::CastSpell { object_id, targets, exile_count, exile_ids, alternative_cost, tap_plan, .. } = the_cast(&state, &registry, spell, Vec::new()) else { panic!("a cast") };
    let action = Action::CastSpell { object_id, targets, sacrifice: Some(paid), exile_count, exile_ids, alternative_cost, tap_plan };

    casts_as(&mut state, &registry, action);
    // Paid as the spell was cast.
    let p = state.get_object(paid).expect("still an object");
    assert!(p.zone == Zone::Graveyard && state.players[usize::from(you)].graveyard_order.contains(&paid));
    assert!(as_it_is(&state, kept) == before[0] && as_it_is(&state, theirs) == before[1]);
    all_pass(&mut state, &registry);

    assert!(state.stack.is_empty());
    assert!(as_it_is(&state, kept) == before[0] && as_it_is(&state, theirs) == before[1]);
    let pool = &state.players[usize::from(you)].mana_pool;
    if draws {
        for (k, card) in library.iter().take(3).enumerate() {
            assert!(state.get_object(card.expect("made")).expect("still an object").zone == if k < 2 { Zone::Hand } else { Zone::Library });
        }
        assert!(pool.total() == 0);
    } else {
        assert!(pool.get(ManaType::Red) == 3 && pool.total() == 3);
        assert!(state.players[usize::from(you)].library_order.len() == 3);
    }
    assert!(state.players[usize::from(1 - you)].mana_pool.total() == 0);
    assert!(rests(&state, spell, cast));
    // The whole game after is the game before with the creature paid in
    // its owner's graveyard, under the spell (it went there as the spell
    // was cast) and a creature dead this turn (CR 700.4), what the spell
    // does done, and the spell resolved: nothing else.
    expected.is_buried(paid, you);
    expected.a_creature_died = true;
    expected.has_resolved(spell, cast, state.active_player);
    if draws {
        expected.takes_the_top_card(you, Zone::Hand);
        expected.takes_the_top_card(you, Zone::Hand);
    } else {
        expected.players[usize::from(you)].mana = 3;
    }
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// The same spell cast naming a creature its caster may not sacrifice
/// (the other player's), or naming none with no creature of its caster's
/// to take: the engine refuses the cast (CR 601.2h) and nothing is paid
/// or sacrificed.
fn is_not_cast_without_its_sacrifice((card, names_theirs, cast): (Box<dyn CardBehavior>, bool, Cast)) {
    let (mut registry, mut state, card) = board(card);
    let theirs = a_permanent(&mut state, &mut registry, Permanent::Creature, (1 - cast.by, 1 - cast.by));
    let spell = a_spell(&mut state, &registry, card, cast);
    let before = as_it_is(&state, theirs);
    let Action::CastSpell { object_id, targets, exile_count, exile_ids, alternative_cost, tap_plan, .. } = the_cast(&state, &registry, spell, Vec::new()) else { panic!("a cast") };
    let action = Action::CastSpell { object_id, targets, sacrifice: names_theirs.then_some(theirs), exile_count, exile_ids, alternative_cost, tap_plan };

    cast_is_refused_as(&mut state, &registry, action);

    assert!(as_it_is(&state, theirs) == before && before.is_some());
    std::mem::forget((registry, state));
}

/// Prey Upon ("Target creature you control fights target creature you
/// don't control.") cast at its caster's 2/2 and the other player's
/// creature (`theirs`: a 2/2 or a 2/6), and resolved, the state-based actions checked: each has been
/// dealt 2 damage by the other (CR 701.14a), and one whose damage is then
/// at least its toughness has been destroyed (704.5g), the other on the
/// battlefield with 2 more marked than before; a third creature is as it
/// was and no player's life has changed.
fn prey_upon((cast, theirs): (Cast, Permanent)) {
    let (mut registry, mut state, card) = board(Box::new(crate::cards::isd::prey_upon::PreyUpon));
    let (you, other) = (cast.by, 1 - cast.by);
    let fighters = [a_permanent(&mut state, &mut registry, Permanent::Creature, (you, you)), a_permanent(&mut state, &mut registry, theirs, (other, other))];
    let beside = a_permanent(&mut state, &mut registry, Permanent::Creature, (other, other));
    let spell = a_spell(&mut state, &registry, card, cast);
    let mut before = [(None, 0); 2];
    for (i, &f) in fighters.iter().enumerate() {
        before[i] = (as_it_is(&state, f), state.get_object(f).expect("just created").toughness.expect("a creature"));
    }
    let beside_before = as_it_is(&state, beside);
    let mut expected = everything(&state, &registry);

    cast_choosing_and_resolve(&mut state, &registry, spell, &[Target::Object(fighters[0]), Target::Object(fighters[1])]);

    // The whole game after is the game before with the spell resolved
    // and each fighter with 2 more damage, or dead of it and in its
    // owner's graveyard (above the spell, which went to its own first:
    // a creature dies as the state-based actions are checked, after the
    // spell has resolved): nothing else.
    expected.has_resolved(spell, cast, state.active_player);
    for (i, &f) in fighters.iter().enumerate() {
        let (was, toughness) = before[i];
        let was = was.expect("there");
        if i64::from(was.damage + 2) >= i64::from(toughness) {
            assert!(state.get_object(f).expect("still an object").zone == Zone::Graveyard);
            expected.is_buried(f, if i == 0 { you } else { other });
            expected.a_creature_died = true;
        } else {
            assert!(as_it_is(&state, f) == Some(AsItWas { damage: was.damage + 2, ..was }));
            expected.of(f).damage = was.damage + 2;
        }
    }
    assert!(the_same(&everything(&state, &registry), &expected));
    assert!(as_it_is(&state, beside) == beside_before);
    assert!(state.players[0].life == 20 && state.players[1].life == 20);
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

/// Prey Upon where its text pairs no two creatures, or is answered with
/// a creature it does not pair. With two creatures of its caster's and
/// none of the other player's, or the other way about, there is no pair
/// for it: the engine does not offer the cast, and it is not played (CR
/// 601.2c). With one of each the engine offers the cast and asks for its
/// targets; answered with the other player's creature where it asks for
/// its caster's own, the cast is undone (601.2: a cast a player cannot
/// complete is illegal, and the game returns to the moment before it was
/// proposed): nothing is asked any longer, nothing is paid, the card is
/// in its caster's hand, and the whole game is as it was before the cast
/// was begun.
fn prey_upon_is_not_cast_at((first, second): (u8, u8)) {
    use crate::actions::ResolvedChoice;
    use crate::state::{AwaitingAction, ResolutionChoiceKind};
    let (mut registry, mut state, card) = board(Box::new(crate::cards::isd::prey_upon::PreyUpon));
    let fighters = [a_permanent(&mut state, &mut registry, Permanent::Creature, (first, first)), a_permanent(&mut state, &mut registry, Permanent::Creature, (second, second))];
    let spell = a_spell(&mut state, &registry, card, FIRST);

    if first == second {
        cast_is_refused(&mut state, &registry, spell, Vec::new());
    } else {
        let before = everything(&state, &registry);
        let cast = the_cast(&state, &registry, spell, Vec::new());
        play(&mut state, &registry, &cast);
        let most = match &state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTargetSet { max, .. }, .. }) if *player == PlayerId(0) => *max,
            _ => panic!("the engine asks for the targets"),
        };
        let wrong = [Target::Object(fighters[0]), Target::Object(fighters[1])];
        let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTargetSet(wrong[..most.min(2)].to_vec()) };
        play(&mut state, &registry, &answer);
        assert!(state.awaiting_action.is_none() && state.priority_player == Some(PlayerId(0)));
        assert!(state.stack.is_empty() && state.get_object(spell).expect("still an object").zone == Zone::Hand);
        assert!(the_same(&everything(&state, &registry), &before));
        std::mem::forget((cast, answer));
    }
    std::mem::forget((registry, state));
}

/// "Destroy target land. ..." cast at `controller`'s land and resolved:
/// the land is in its owner's graveyard (CR 701.7a) and a second land is
/// as it was. Maw of the Mire's caster has 4 life more (119.3) and the
/// other player as much as before; Into the Maw of Hell also deals 13
/// damage to its second target, a creature of the other player's, which
/// is destroyed (704.5g), a second creature as it was.
fn destroys_a_land_and((card, thirteen, cast, controller): (Box<dyn CardBehavior>, bool, Cast, u8)) {
    let (mut registry, mut state, card) = board(card);
    let land = a_permanent(&mut state, &mut registry, Permanent::Land, (controller, controller));
    let other_land = a_permanent(&mut state, &mut registry, Permanent::Land, (controller, controller));
    let creatures = [a_permanent(&mut state, &mut registry, Permanent::Stout, (1 - cast.by, 1 - cast.by)), a_permanent(&mut state, &mut registry, Permanent::Stout, (1 - cast.by, 1 - cast.by))];
    let spell = a_spell(&mut state, &registry, card, cast);
    let before = [as_it_is(&state, other_land), as_it_is(&state, creatures[0]), as_it_is(&state, creatures[1])];
    let mut expected = everything(&state, &registry);

    if thirteen {
        cast_choosing_and_resolve(&mut state, &registry, spell, &[Target::Object(land), Target::Object(creatures[0])]);
    } else {
        cast_and_resolve(&mut state, &registry, spell, vec![Target::Object(land)]);
    }

    // The whole game after is the game before with the land in its
    // owner's graveyard, destroyed as the spell resolved and so under
    // it; the spell resolved; and the life gained, or the creature dead
    // of its 13 damage as the state-based actions were checked after:
    // nothing else.
    expected.is_buried(land, controller);
    expected.has_resolved(spell, cast, state.active_player);
    if thirteen {
        expected.is_buried(creatures[0], 1 - cast.by);
        expected.a_creature_died = true;
    } else {
        expected.players[usize::from(cast.by)].life += 4;
    }
    assert!(the_same(&everything(&state, &registry), &expected));

    let l = state.get_object(land).expect("still an object");
    assert!(l.zone == Zone::Graveyard && l.owner == PlayerId(controller));
    assert!(as_it_is(&state, other_land) == before[0]);
    if thirteen {
        assert!(state.get_object(creatures[0]).expect("still an object").zone == Zone::Graveyard);
        assert!(state.players[0].life == 20 && state.players[1].life == 20);
    } else {
        assert!(as_it_is(&state, creatures[0]) == before[1]);
        assert!(state.players[usize::from(cast.by)].life == 24 && state.players[usize::from(1 - cast.by)].life == 20);
    }
    assert!(as_it_is(&state, creatures[1]) == before[2]);
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

use crate::cards::counterspell::Counterspell;
use crate::cards::isd::{altars_reap::AltarsReap, dissipate::Dissipate, infernal_plunge::InfernalPlunge, into_the_maw_of_hell::IntoTheMawOfHell, maw_of_the_mire::MawOfTheMire};

// Counterspell: "Counter target spell."
through_the_stack! {
    counterspell_counters_the_first_players_spell: counters((Box::new(Counterspell), Countered::Buried, 0, 1, false));
    counterspell_cast_by_the_first_player_counters_the_second_players_spell: counters((Box::new(Counterspell), Countered::Buried, 1, 0, false));
    counterspell_counters_its_casters_own_spell: counters((Box::new(Counterspell), Countered::Buried, 0, 0, false));
    counterspell_counters_a_spell_cast_with_flashback_which_is_exiled: counters((Box::new(Counterspell), Countered::Buried, 0, 1, true));
    counterspell_is_not_cast_at_a_creature: is_not_cast_at((Box::new(Counterspell), Permanent::Creature, FIRST, 1));
    counterspell_is_not_cast_at_a_card_in_a_graveyard: is_not_cast_at_the_card((Box::new(Counterspell), Zone::Graveyard, false, FIRST, 1));
}

// Dissipate: "Counter target spell. If that spell is countered this way, exile it instead of putting it into its owner's graveyard."
through_the_stack! {
    dissipate_counters_the_first_players_spell_and_exiles_it: counters((Box::new(Dissipate), Countered::Exiled, 0, 1, false));
    dissipate_cast_by_the_first_player_counters_the_second_players_spell_and_exiles_it: counters((Box::new(Dissipate), Countered::Exiled, 1, 0, false));
    dissipate_counters_its_casters_own_spell_and_exiles_it: counters((Box::new(Dissipate), Countered::Exiled, 0, 0, false));
    dissipate_is_not_cast_at_a_creature: is_not_cast_at((Box::new(Dissipate), Permanent::Creature, FIRST, 1));
}

// Lost in the Mist: "Counter target spell. Return target permanent to its owner's hand."
through_the_stack! {
    lost_in_the_mist_counters_a_spell_and_returns_the_first_players_creature: lost_in_the_mist(0);
    lost_in_the_mist_counters_a_spell_and_returns_its_casters_own_creature: lost_in_the_mist(1);
}

// Altar's Reap: "As an additional cost to cast this spell, sacrifice a creature. Draw two cards."
through_the_stack! {
    altars_reap_sacrifices_a_creature_as_it_is_cast_and_draws_two: sacrifices_a_creature_to((Box::new(AltarsReap), true, FIRST));
    altars_reap_cast_by_the_second_player_sacrifices_theirs_and_draws_two: sacrifices_a_creature_to((Box::new(AltarsReap), true, SECOND));
    altars_reap_is_not_cast_sacrificing_the_other_players_creature: is_not_cast_without_its_sacrifice((Box::new(AltarsReap), true, FIRST));
    altars_reap_is_not_cast_with_no_creature_to_sacrifice: is_not_cast_without_its_sacrifice((Box::new(AltarsReap), false, FIRST));
}

// Infernal Plunge: "As an additional cost to cast this spell, sacrifice a creature. Add {R}{R}{R}."
through_the_stack! {
    infernal_plunge_sacrifices_a_creature_as_it_is_cast_and_adds_three_red: sacrifices_a_creature_to((Box::new(InfernalPlunge), false, FIRST));
    infernal_plunge_cast_by_the_second_player_sacrifices_theirs_and_adds_three_red: sacrifices_a_creature_to((Box::new(InfernalPlunge), false, SECOND));
    infernal_plunge_is_not_cast_sacrificing_the_other_players_creature: is_not_cast_without_its_sacrifice((Box::new(InfernalPlunge), true, FIRST));
    infernal_plunge_is_not_cast_with_no_creature_to_sacrifice: is_not_cast_without_its_sacrifice((Box::new(InfernalPlunge), false, FIRST));
}

// Prey Upon: "Target creature you control fights target creature you don't control."
through_the_stack! {
    prey_upon_has_your_creature_fight_the_other_players_and_both_die: prey_upon((FIRST, Permanent::Creature));
    prey_upon_cast_by_the_second_player_has_theirs_fight_the_first_players: prey_upon((SECOND, Permanent::Creature));
    prey_upon_against_a_stout_creature_kills_yours_and_marks_two_on_theirs: prey_upon((FIRST, Permanent::Stout));
    prey_upon_is_not_cast_at_two_creatures_of_your_own: prey_upon_is_not_cast_at((0, 0));
    prey_upon_is_not_cast_at_two_creatures_of_the_other_players: prey_upon_is_not_cast_at((1, 1));
    prey_upon_is_not_cast_with_the_other_players_creature_named_first: prey_upon_is_not_cast_at((1, 0));
}

// Maw of the Mire: "Destroy target land. You gain 4 life."
through_the_stack! {
    maw_of_the_mire_destroys_the_other_players_land_and_gains_four: destroys_a_land_and((Box::new(MawOfTheMire), false, FIRST, 1));
    maw_of_the_mire_cast_by_the_second_player_destroys_the_first_players_land: destroys_a_land_and((Box::new(MawOfTheMire), false, SECOND, 0));
    maw_of_the_mire_destroys_your_own_land_and_gains_four: destroys_a_land_and((Box::new(MawOfTheMire), false, FIRST, 0));
    maw_of_the_mire_is_not_cast_at_a_creature: is_not_cast_at((Box::new(MawOfTheMire), Permanent::Creature, FIRST, 1));
    maw_of_the_mire_is_not_cast_at_an_artifact: is_not_cast_at((Box::new(MawOfTheMire), Permanent::Artifact, FIRST, 1));
}

// Into the Maw of Hell: "Destroy target land. Into the Maw of Hell deals 13 damage to target creature."
through_the_stack! {
    into_the_maw_of_hell_destroys_a_land_and_a_stout_creature: destroys_a_land_and((Box::new(IntoTheMawOfHell), true, FIRST, 1));
    into_the_maw_of_hell_cast_by_the_second_player_destroys_a_land_and_a_creature: destroys_a_land_and((Box::new(IntoTheMawOfHell), true, SECOND, 0));
    into_the_maw_of_hell_destroys_your_own_land_and_their_creature: destroys_a_land_and((Box::new(IntoTheMawOfHell), true, FIRST, 0));
}

/// Paraselene ("Destroy all enchantments. You gain 1 life for each
/// enchantment destroyed this way.") cast and resolved on a board of an
/// enchantment of each player's and a creature, the second player's
/// enchantment indestructible or not: each enchantment that is not
/// indestructible is in its owner's graveyard (CR 701.7a, 702.12b), the
/// creature is as it was, and its caster has 1 life more for each one
/// destroyed (119.3), the other player as much as before.
fn paraselene((cast, indestructible): (Cast, bool)) {
    use crate::state::TemporaryEffect;
    let (mut registry, mut state, card) = board(Box::new(crate::cards::isd::paraselene::Paraselene));
    let enchantments = [a_permanent(&mut state, &mut registry, Permanent::Enchantment, (0, 0)), a_permanent(&mut state, &mut registry, Permanent::Enchantment, (1, 1))];
    let creature = a_permanent(&mut state, &mut registry, Permanent::Creature, (1 - cast.by, 1 - cast.by));
    if indestructible {
        state.until_end_of_turn.push(TemporaryEffect::GrantKeyword { target: enchantments[1], keyword: Keyword::Indestructible });
    }
    let spell = a_spell(&mut state, &registry, card, cast);
    let before = as_it_is(&state, creature);
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, Vec::new());

    // The whole game after is the game before with each enchantment
    // that is not indestructible in its owner's graveyard, a life gained
    // for each, and the spell resolved: nothing else.
    expected.is_buried(enchantments[0], 0);
    if !indestructible {
        expected.is_buried(enchantments[1], 1);
    }
    expected.players[usize::from(cast.by)].life += if indestructible { 1 } else { 2 };
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));

    assert!(state.get_object(enchantments[0]).expect("still an object").zone == Zone::Graveyard);
    assert!(state.get_object(enchantments[1]).expect("still an object").zone == if indestructible { Zone::Battlefield } else { Zone::Graveyard });
    assert!(as_it_is(&state, creature) == before && before.is_some());
    assert!(state.players[usize::from(cast.by)].life == 20 + if indestructible { 1 } else { 2 });
    assert!(state.players[usize::from(1 - cast.by)].life == 20);
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

/// Rolling Temblor ("Rolling Temblor deals 2 damage to each creature
/// without flying.") cast and resolved on a board of a 2/6 of each
/// player's and an artifact, the second player's creature with flying or
/// not: each creature without flying has 2 damage marked on it (CR
/// 120.3e) and one with flying none; the artifact has none, nothing has
/// left the battlefield, and no player's life has changed.
fn rolling_temblor((cast, flying): (Cast, bool)) {
    use crate::state::TemporaryEffect;
    let (mut registry, mut state, card) = board(Box::new(crate::cards::isd::rolling_temblor::RollingTemblor));
    let creatures = [a_permanent(&mut state, &mut registry, Permanent::Stout, (0, 0)), a_permanent(&mut state, &mut registry, Permanent::Stout, (1, 1))];
    let artifact = a_permanent(&mut state, &mut registry, Permanent::Artifact, (1, 1));
    if flying {
        state.until_end_of_turn.push(TemporaryEffect::GrantKeyword { target: creatures[1], keyword: Keyword::Flying });
    }
    let spell = a_spell(&mut state, &registry, card, cast);
    let before = [as_it_is(&state, creatures[0]).expect("there"), as_it_is(&state, creatures[1]).expect("there")];
    let artifact_before = as_it_is(&state, artifact);
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, Vec::new());

    // The whole game after is the game before with 2 damage on each
    // creature without flying and the spell resolved: nothing else.
    expected.of(creatures[0]).damage = 2;
    expected.of(creatures[1]).damage = if flying { 0 } else { 2 };
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));

    assert!(as_it_is(&state, creatures[0]) == Some(AsItWas { damage: 2, ..before[0] }));
    assert!(as_it_is(&state, creatures[1]) == Some(AsItWas { damage: if flying { 0 } else { 2 }, ..before[1] }));
    assert!(as_it_is(&state, artifact) == artifact_before && artifact_before.is_some());
    assert!(state.players[0].life == 20 && state.players[1].life == 20);
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

/// Blasphemous Act ("This spell costs {1} less to cast for each creature
/// on the battlefield. Blasphemous Act deals 13 damage to each creature.")
/// cast with `creatures` 2/6 creatures on the battlefield (the first its
/// caster's, a second the other player's) and an artifact, the nine mana
/// of its printed cost in its caster's pool: one mana for each creature is
/// left unspent as it is cast (CR 601.2f), and once it has resolved every
/// creature has been destroyed (704.5g), the artifact is as it was and no
/// player's life has changed.
fn blasphemous_act((creatures, cast): (usize, Cast)) {
    let (mut registry, mut state, card) = board(Box::new(crate::cards::isd::blasphemous_act::BlasphemousAct));
    let mut made = [None; 2];
    for (k, slot) in made.iter_mut().enumerate().take(creatures) {
        let whose = if k == 0 { cast.by } else { 1 - cast.by };
        *slot = Some(a_permanent(&mut state, &mut registry, Permanent::Stout, (whose, whose)));
    }
    let artifact = a_permanent(&mut state, &mut registry, Permanent::Artifact, (1 - cast.by, 1 - cast.by));
    let spell = a_spell(&mut state, &registry, card, cast);
    let artifact_before = as_it_is(&state, artifact);
    let mut expected = everything(&state, &registry);
    let action = the_cast(&state, &registry, spell, Vec::new());

    play(&mut state, &registry, &action);
    assert!(state.stack.len() == 1 && state.stack[0].as_spell() == Some(spell));
    assert!(state.players[usize::from(cast.by)].mana_pool.total() == u32::try_from(creatures).expect("a few"));
    all_pass(&mut state, &registry);

    assert!(state.stack.is_empty());
    // The whole game after is the game before with the spell resolved,
    // the mana it did not cost still in its caster's pool, and every
    // creature dead of its damage as the state-based actions were
    // checked after: nothing else.
    expected.has_resolved(spell, cast, state.active_player);
    expected.players[usize::from(cast.by)].mana = u32::try_from(creatures).expect("a few");
    for (k, creature) in made.iter().take(creatures).enumerate() {
        assert!(state.get_object(creature.expect("made")).expect("still an object").zone == Zone::Graveyard);
        expected.is_buried(creature.expect("made"), if k == 0 { cast.by } else { 1 - cast.by });
        expected.a_creature_died = true;
    }
    assert!(the_same(&everything(&state, &registry), &expected));
    assert!(as_it_is(&state, artifact) == artifact_before && artifact_before.is_some());
    assert!(state.players[0].life == 20 && state.players[1].life == 20);
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state, action));
}

/// Sever the Bloodline ("Exile target creature and all other creatures
/// with the same name as that creature.") cast at the other player's
/// creature on a board with another creature of its name, its caster's,
/// and one of another name: the two of that name are in exile, each its
/// owner's (CR 406.1), and the third is as it was.
fn sever_the_bloodline(cast: Cast) {
    let (mut registry, mut state, card) = board(Box::new(crate::cards::isd::sever_the_bloodline::SeverTheBloodline));
    let (you, other) = (cast.by, 1 - cast.by);
    let target = a_permanent(&mut state, &mut registry, Permanent::Creature, (other, other));
    let namesake = a_permanent(&mut state, &mut registry, Permanent::Creature, (you, you));
    let stranger = a_permanent(&mut state, &mut registry, Permanent::Human, (other, other));
    let spell = a_spell(&mut state, &registry, card, cast);
    let before = as_it_is(&state, stranger);
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, vec![Target::Object(target)]);

    // The whole game after is the game before with the two creatures of
    // that name in exile and the spell resolved: nothing else.
    expected.goes_to(target, Zone::Exile);
    expected.goes_to(namesake, Zone::Exile);
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));

    let (t, n) = (state.get_object(target).expect("still an object"), state.get_object(namesake).expect("still an object"));
    assert!(t.zone == Zone::Exile && t.owner == PlayerId(other) && n.zone == Zone::Exile && n.owner == PlayerId(you));
    assert!(as_it_is(&state, stranger) == before && before.is_some());
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

/// Spider Spawning ("Create a 1/2 green Spider creature token with reach
/// for each creature card in your graveyard.") cast and resolved,
/// `creatures` creature cards and one other card in its caster's
/// graveyard and a creature card in the other player's: that many new
/// permanents, each a token, a 1/2 green Spider creature with reach under
/// its caster (CR 111.1, 111.2), read back through the engine's own
/// characteristics, and nothing else made.
fn spider_spawning((creatures, cast): (u64, Cast)) {
    let (mut registry, mut state, card) = board(Box::new(crate::cards::isd::spider_spawning::SpiderSpawning));
    for _ in 0..creatures {
        a_card_in(&mut state, &mut registry, cast.by, Zone::Graveyard, true);
    }
    a_card_in(&mut state, &mut registry, cast.by, Zone::Graveyard, false);
    a_card_in(&mut state, &mut registry, 1 - cast.by, Zone::Graveyard, true);
    let you = PlayerId(cast.by);
    let spell = a_spell(&mut state, &registry, card, cast);
    let objects = state.objects.len();
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, Vec::new());

    // The whole game after is the game before with the Spiders made and
    // the spell resolved: nothing else.
    for k in 1..=creatures {
        expected.is_a_new_token(ObjectId(spell.0 + k), cast.by, (1, 2));
    }
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));

    assert!(state.objects.len() == objects + usize::try_from(creatures).expect("a few"));
    for k in 1..=creatures {
        let id = ObjectId(spell.0 + k);
        let t = state.get_object(id).expect("made");
        assert!(t.is_token && t.zone == Zone::Battlefield && t.controller == you && t.owner == you && !t.tapped);
        assert!(state.is_creature(id, &registry) && state.has_keyword(id, Keyword::Reach, &registry));
        assert!(state.effective_power(id, &registry) == Some(1) && state.effective_toughness(id, &registry) == Some(2));
        assert!(t.colors == [Color::Green] && t.subtypes.len() == 1 && t.subtypes[0] == "Spider");
    }
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

use crate::cards::isd::sever_the_bloodline::SeverTheBloodline;

// Paraselene: "Destroy all enchantments. You gain 1 life for each enchantment destroyed this way."
through_the_stack! {
    paraselene_destroys_both_enchantments_and_gains_two: paraselene((FIRST, false));
    paraselene_cast_by_the_second_player_destroys_both_and_gains_them_two: paraselene((SECOND, false));
    paraselene_leaves_an_indestructible_enchantment_and_gains_one: paraselene((FIRST, true));
}

// Rolling Temblor: "Rolling Temblor deals 2 damage to each creature without flying." Flashback {4}{R}{R}.
through_the_stack! {
    rolling_temblor_marks_two_on_each_creature: rolling_temblor((FIRST, false));
    rolling_temblor_cast_by_the_second_player_marks_two_on_each_creature: rolling_temblor((SECOND, false));
    rolling_temblor_spares_a_creature_with_flying: rolling_temblor((FIRST, true));
    rolling_temblor_flashed_back_marks_two_on_each_creature_and_is_exiled: rolling_temblor((FLASHBACK, false));
}

/// Moonmist ("Transform all Humans. Prevent all combat damage that
/// would be dealt this turn by creatures other than Werewolves and
/// Wolves. (Only double-faced cards can be transformed.)") cast and
/// resolved on a board of: its caster's Villagers of Estwald, front
/// face up, a Human Werewolf; the other player's Thraben Sentry on its
/// back, Thraben Militia, a Human Soldier; the other player's Villagers
/// of Estwald on its back, Howlpack of Estwald, a Werewolf and no
/// Human; a Human of each player's that is a card with one face; and a
/// creature that is no Human.
///
/// Each double-faced Human is transformed, whoever controls it and
/// whichever face was up (CR 701.27a; the ruling of 2011-09-22:
/// "Moonmist causes any double-faced Human to transform, not just
/// Werewolves."): the Villagers are Howlpack of Estwald and the Militia
/// is Thraben Sentry, each with what the Oracle prints for that face,
/// and each the permanent it was, untapped and undamaged (701.27c).
/// The Howlpack that was no Human is as it was, and so is each Human
/// with one face (701.27d). One effect more lasts until end of turn,
/// the prevention, which the rows of `combat` play out. The spell is
/// in its owner's graveyard, and nothing else of the game has changed.
fn moonmist(cast: Cast) {
    use crate::cards::isd::{moonmist::Moonmist, thraben_sentry::ThrabenSentry, villagers_of_estwald::VillagersOfEstwald};
    let (mut registry, mut state, card) = board(Box::new(Moonmist));
    let the_villagers = registry.the_card(Box::new(VillagersOfEstwald));
    let the_sentry = registry.the_card(Box::new(ThrabenSentry));
    let (caster, other) = (PlayerId(cast.by), PlayerId(1 - cast.by));
    let villagers = state.create_card(the_villagers, caster, Zone::Battlefield, &registry);
    let militia = state.create_card(the_sentry, other, Zone::Battlefield, &registry);
    let howlpack = state.create_card(the_villagers, other, Zone::Battlefield, &registry);
    state.get_object_mut(militia).expect("just created").is_transformed = true;
    state.get_object_mut(howlpack).expect("just created").is_transformed = true;
    a_permanent(&mut state, &mut registry, Permanent::Human, (cast.by, cast.by));
    a_permanent(&mut state, &mut registry, Permanent::Human, (1 - cast.by, 1 - cast.by));
    a_permanent(&mut state, &mut registry, Permanent::Creature, (cast.by, cast.by));
    let spell = a_spell(&mut state, &registry, card, cast);
    has_what_is_printed(&state, &registry, villagers, oracle::printed("Villagers of Estwald"));
    has_what_is_printed(&state, &registry, militia, oracle::printed("Thraben Militia"));
    has_what_is_printed(&state, &registry, howlpack, oracle::printed("Howlpack of Estwald"));
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, Vec::new());

    has_what_is_printed(&state, &registry, villagers, oracle::printed("Howlpack of Estwald"));
    has_what_is_printed(&state, &registry, militia, oracle::printed("Thraben Sentry"));
    has_what_is_printed(&state, &registry, howlpack, oracle::printed("Howlpack of Estwald"));
    *expected.of(villagers) = Seen { transformed: true, power_now: Some(4), toughness_now: Some(6), ..*expected.of(villagers) };
    *expected.of(militia) = Seen { transformed: false, power_now: Some(2), toughness_now: Some(2), ..*expected.of(militia) };
    expected.effects_until_end_of_turn += 1;
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));
    assert!(rests(&state, spell, cast));
    std::mem::forget((registry, state));
}

// Moonmist: "Transform all Humans. Prevent all combat damage that would be dealt this turn by creatures other than Werewolves and Wolves. (Only double-faced cards can be transformed.)"
through_the_stack! {
    moonmist_transforms_each_double_faced_human_and_no_other_permanent: moonmist(FIRST);
    moonmist_cast_by_the_second_player_transforms_each_double_faced_human: moonmist(SECOND);
}

// Blasphemous Act: "This spell costs {1} less to cast for each creature on the battlefield. Blasphemous Act deals 13 damage to each creature."
through_the_stack! {
    blasphemous_act_with_no_creature_costs_all_nine: blasphemous_act((0, FIRST));
    blasphemous_act_with_one_creature_costs_one_less_and_destroys_it: blasphemous_act((1, FIRST));
    blasphemous_act_with_two_creatures_costs_two_less_and_destroys_both: blasphemous_act((2, FIRST));
    blasphemous_act_cast_by_the_second_player_costs_two_less_and_destroys_both: blasphemous_act((2, SECOND));
}

// Sever the Bloodline: "Exile target creature and all other creatures with the same name as that creature." Flashback {5}{B}{B}.
through_the_stack! {
    sever_the_bloodline_exiles_a_creature_and_its_namesake_and_no_other: sever_the_bloodline(FIRST);
    sever_the_bloodline_cast_by_the_second_player_exiles_a_creature_and_its_namesake: sever_the_bloodline(SECOND);
    sever_the_bloodline_flashed_back_exiles_both_and_is_exiled: sever_the_bloodline(FLASHBACK);
    sever_the_bloodline_is_not_cast_at_an_artifact: is_not_cast_at((Box::new(SeverTheBloodline), Permanent::Artifact, FIRST, 1));
    sever_the_bloodline_does_nothing_once_its_target_is_gone: does_nothing_once_its_target_is_gone((Box::new(SeverTheBloodline), Permanent::Creature, Box::new(LightningBolt), FIRST));
}

// Spider Spawning: "Create a 1/2 green Spider creature token with reach for each creature card in your graveyard." Flashback {6}{B}.
through_the_stack! {
    spider_spawning_makes_no_spider_with_no_creature_card: spider_spawning((0, FIRST));
    spider_spawning_makes_one_spider_for_one_creature_card: spider_spawning((1, FIRST));
    spider_spawning_makes_two_spiders_for_two_creature_cards: spider_spawning((2, FIRST));
    spider_spawning_cast_by_the_second_player_makes_them_two_spiders: spider_spawning((2, SECOND));
    spider_spawning_flashed_back_makes_a_spider_and_is_exiled: spider_spawning((1, FLASHBACK));
}

/// What a permanent card's printed text says of it, as the Oracle has it
/// (`data/oracle_cache.json`, from Scryfall): its mana cost, the card
/// types and subtypes of its type line, its power and toughness, and the
/// keyword abilities it has on lines of their own. Nothing here is read
/// from the engine's own data for the card, which is what it is held
/// against.
#[derive(Clone, Copy)]
struct Printed {
    cost: &'static [ManaSymbol],
    /// A basic land.
    basic: bool,
    legendary: bool,
    types: &'static [CardType],
    subtypes: &'static [&'static str],
    /// A creature's, and no other card's.
    power: Option<i32>,
    toughness: Option<i32>,
    /// A planeswalker's.
    loyalty: Option<u32>,
    keywords: &'static [Keyword],
    /// What its text adds to its own power and toughness for each
    /// creature the other player controls ("This creature gets +1/+1 for
    /// each creature your opponents control"); nothing, of a text that
    /// has no such line.
    for_each_opposing_creature: (i32, i32),
    /// The keywords its text gives it as long as it has one of those it
    /// prints ("This creature has indestructible as long as it has
    /// defender"): it has them too, wherever it has what it prints.
    with_its_own: &'static [Keyword],
}

/// A permanent card cast by `cast` for exactly the mana its printed cost
/// asks for, and resolved: the cast is accepted and leaves the pool
/// empty, so the engine's cost for it is the printed one and neither more
/// nor less (CR 601.2f-h); the card is on the battlefield under its
/// caster's control (608.3), untapped and undamaged; it is legendary or
/// not, and each card type, its subtypes, its power and toughness if it
/// is a creature and each of the engine's keywords are the printed ones
/// and no others, as the engine's layers report them (205, 208, 702); a
/// creature is summoning-sick unless it has haste (302.6); and a
/// planeswalker has its printed loyalty in counters and no other counter
/// (306.5b). A creature of the other player's beside it is as it was, no
/// life has changed, and nothing is left on the stack or asked of anyone.
///
/// A row is written for each creature, artifact, enchantment and
/// planeswalker card that is cast with no target (not an Aura) and whose
/// text has nothing happen as it enters: `scripts/kani-printed-rows.py`
/// writes them from the Oracle's text, and says which cards it leaves
/// and why.
fn enters_as_printed((card, printed, cast): (Box<dyn CardBehavior>, Printed, Cast)) {
    let (mut registry, mut state, card) = board(card);
    let caster = PlayerId(cast.by);
    let beside = a_permanent(&mut state, &mut registry, Permanent::Creature, (1 - cast.by, 1 - cast.by));
    state.active_player = caster;
    state.step = Step::PrecombatMain;
    state.priority_player = Some(caster);
    let spell = state.create_card(card, caster, Zone::Hand, &registry);
    mana_for_symbols(&mut state, caster, printed.cost);
    let before = as_it_is(&state, beside);
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, Vec::new());

    is_there_as_printed(&state, &registry, spell, printed, caster);
    assert!(as_it_is(&state, beside) == before && before.is_some());
    assert!(state.players[0].life == 20 && state.players[1].life == 20);
    assert!(state.awaiting_action.is_none());
    assert!(state.players[0].graveyard_order.is_empty() && state.players[1].graveyard_order.is_empty());
    // The whole game after is the game before with the card on the
    // battlefield, new there this turn, and the mana spent: nothing else.
    *expected.of(spell) = printed.on_the_battlefield(*expected.of(spell), 1);
    expected.players[usize::from(cast.by)].mana = 0;
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

impl Printed {
    /// What is seen of the card once it has resolved, `card` being what
    /// was seen of it in its caster's hand: on the battlefield, come
    /// under its controller's control this turn, with its printed power
    /// and toughness and its printed loyalty in counters.
    fn on_the_battlefield(self, card: Seen, opposing: i32) -> Seen {
        let (power_now, toughness_now) = self.among(opposing);
        Seen { zone: Zone::Battlefield, sick: true, power_now, toughness_now, counters: self.loyalty.unwrap_or(0), ..card }
    }

    /// Its power and toughness with `opposing` creatures under the other
    /// player's control: the printed ones and what its own text adds for
    /// each.
    fn among(self, opposing: i32) -> (Option<i32>, Option<i32>) {
        let (power, toughness) = self.for_each_opposing_creature;
        (self.power.map(|p| p + power * opposing), self.toughness.map(|t| t + toughness * opposing))
    }
}

/// `spell`, a permanent card just resolved, is on the battlefield under
/// `caster` as `printed` says ([`enters_as_printed`] says what that is).
fn is_there_as_printed(state: &GameState, registry: &CardRegistry, spell: ObjectId, printed: Printed, caster: PlayerId) {
    let o = state.get_object(spell).expect("still an object");
    assert!(o.zone == Zone::Battlefield && o.controller == caster && o.owner == caster);
    assert!(!o.tapped && o.damage_marked == 0);
    has_what_is_printed(state, registry, spell, printed);
    let hasty = printed.keywords.contains(&Keyword::Haste) || printed.with_its_own.contains(&Keyword::Haste);
    assert!(state.has_summoning_sickness(spell, registry) == (printed.types.contains(&CardType::Creature) && !hasty));
}

/// The permanent `spell` has the characteristics `printed` says, as the
/// engine's layers report them: its power and toughness, its loyalty in
/// counters and no other counter, legendary and basic or not, each card
/// type, its subtypes, and each of the engine's keywords, those and no
/// others.
fn has_what_is_printed(state: &GameState, registry: &CardRegistry, spell: ObjectId, printed: Printed) {
    let o = state.get_object(spell).expect("still an object");
    let mut opposing = 0;
    for other in state.objects.values() {
        if other.zone == Zone::Battlefield && other.controller != o.controller && state.has_card_type(other.id, CardType::Creature, registry) {
            opposing += 1;
        }
    }
    let (power, toughness) = printed.among(opposing);
    assert!(state.effective_power(spell, registry) == power);
    assert!(state.effective_toughness(spell, registry) == toughness);
    assert!(o.counters.get(&crate::types::CounterType::Loyalty).copied() == printed.loyalty);
    assert!(o.counters.len() == usize::from(printed.loyalty.is_some()));
    has_the_type_line_printed(state, registry, spell, printed);
}

/// The permanent `spell` has the type line `printed` says and its
/// keywords, as the engine's layers report them: legendary and basic or
/// not, each card type, its subtypes, and each of the engine's keywords,
/// those and no others.
fn has_the_type_line_printed(state: &GameState, registry: &CardRegistry, spell: ObjectId, printed: Printed) {
    assert!(state.is_legendary(spell, registry) == printed.legendary);
    assert!(state.face_supertypes(spell, registry).contains(&crate::types::Supertype::Basic) == printed.basic);
    for t in [CardType::Land, CardType::Creature, CardType::Instant, CardType::Sorcery, CardType::Enchantment, CardType::Artifact, CardType::Planeswalker] {
        assert!(state.has_card_type(spell, t, registry) == printed.types.contains(&t));
    }
    let subtypes = state.subtypes_of(spell, registry);
    assert!(subtypes.len() == printed.subtypes.len());
    for subtype in printed.subtypes {
        assert!(subtypes.iter().any(|s| s == subtype));
    }
    for k in Keyword::ALL {
        assert!(state.has_keyword(spell, k, registry) == (printed.keywords.contains(&k) || printed.with_its_own.contains(&k)));
    }
    std::mem::forget(subtypes);
}

/// How a card whose cast exiles creature cards from its caster's
/// graveyard is cast in a row of [`enters_having_exiled`].
#[derive(Clone, Copy, PartialEq)]
enum Exiling {
    /// By this player, for its cost and the cards its text asks for.
    TheCards(u8),
    ForOneManaLess,
    InTheOtherPlayersTurn,
    InItsCastersUpkeep,
    /// With one creature card fewer in the graveyard than its text asks
    /// for.
    ACreatureCardTooFew,
    /// A card that is no creature card named among those to exile.
    ACardThatIsNoCreatureCard,
}

/// A permanent card with "As an additional cost to cast this spell, exile
/// [so many] creature card[s] from your graveyard", cast for its printed
/// cost from its caster's hand in their own main phase, their graveyard
/// a card that is no creature card and one creature card more than the
/// text asks for (CR 601.2b, 601.2f-h). The engine offers the cast and,
/// once it is begun, asks its caster which cards to exile: exactly so
/// many, of the creature cards of their graveyard and of no other card,
/// with nothing paid yet. Answered with the first so many of them, the
/// spell is on the stack, its mana paid and those cards in exile;
/// resolved, the card is on the battlefield as printed
/// ([`is_there_as_printed`]). The creature card not chosen and the other
/// card are still in the graveyard in their order, and nothing else of
/// the game has changed, a creature of the other player's beside it
/// among it.
///
/// And the cast is not made, the whole game as it was: for one mana less,
/// in the other player's turn and in its caster's upkeep (a card with
/// flash is cast then, and none of these has it), each with the cards to
/// exile there; with a creature card too few in the graveyard, which the
/// engine does not offer; and answered with the card that is no creature
/// card among those to exile, which undoes the cast (601.2).
fn enters_having_exiled((card, printed, exiles, how): (Box<dyn CardBehavior>, Printed, usize, Exiling)) {
    use crate::actions::ResolvedChoice;
    use crate::state::{AwaitingAction, ResolutionChoiceKind};
    assert!((1..=3).contains(&exiles) && !printed.keywords.contains(&Keyword::Flash));
    let (mut registry, mut state, card) = board(card);
    let by = if let Exiling::TheCards(by) = how { by } else { 0 };
    let caster = PlayerId(by);
    a_permanent(&mut state, &mut registry, Permanent::Creature, (1 - by, 1 - by));
    (state.active_player, state.step) = match how {
        Exiling::InTheOtherPlayersTurn => (PlayerId(1 - by), Step::PrecombatMain),
        Exiling::InItsCastersUpkeep => (caster, Step::Upkeep),
        _ => (caster, Step::PrecombatMain),
    };
    state.priority_player = Some(caster);
    let other = a_card_in(&mut state, &mut registry, by, Zone::Graveyard, false);
    let there = if how == Exiling::ACreatureCardTooFew { exiles - 1 } else { exiles + 1 };
    let mut dead = [None; 4];
    for slot in dead.iter_mut().take(there) {
        *slot = Some(a_card_in(&mut state, &mut registry, by, Zone::Graveyard, true));
    }
    let spell = state.create_card(card, caster, Zone::Hand, &registry);
    if how == Exiling::ForOneManaLess {
        mana_for_one_less(&mut state, caster, printed.cost);
    } else {
        mana_for_symbols(&mut state, caster, printed.cost);
    }
    let pool = state.players[usize::from(by)].mana_pool.total();
    let mut expected = everything(&state, &registry);

    match how {
        Exiling::ForOneManaLess | Exiling::InTheOtherPlayersTurn | Exiling::InItsCastersUpkeep | Exiling::ACreatureCardTooFew => {
            cast_is_refused(&mut state, &registry, spell, Vec::new());
        }
        Exiling::TheCards(_) | Exiling::ACardThatIsNoCreatureCard => {
            let cast = the_cast(&state, &registry, spell, Vec::new());
            play(&mut state, &registry, &cast);
            match &state.awaiting_action {
                Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseExileFromGraveyard { options, min, max, source_id, .. }, .. }) => {
                    assert!(*player == caster && *source_id == spell && *min == exiles && *max == exiles);
                    assert!(options.len() == there && !options.contains(&other));
                    for id in dead.iter().flatten() {
                        assert!(options.contains(id));
                    }
                }
                _ => panic!("the engine asks which cards to exile"),
            }
            // Nothing is paid until the cards are named.
            assert!(state.get_object(spell).expect("still an object").zone == Zone::Hand && state.stack.is_empty());
            assert!(state.players[usize::from(by)].mana_pool.total() == pool);
            let mut chosen = Vec::with_capacity(exiles);
            for id in dead.iter().flatten().take(exiles) {
                chosen.push(*id);
            }
            if how == Exiling::ACardThatIsNoCreatureCard {
                chosen[0] = other;
            }
            let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenExileSet(chosen.clone()) };
            play(&mut state, &registry, &answer);
            assert!(state.awaiting_action.is_none() && state.priority_player == Some(caster));
            if how == Exiling::ACardThatIsNoCreatureCard {
                assert!(state.get_object(spell).expect("still an object").zone == Zone::Hand && state.stack.is_empty());
            } else {
                assert!(state.get_object(spell).expect("still an object").zone == Zone::Stack && state.stack.len() == 1);
                assert!(state.stack[0].as_spell() == Some(spell) && state.players[usize::from(by)].mana_pool.total() == 0);
                for id in &chosen {
                    assert!(state.get_object(*id).expect("still an object").zone == Zone::Exile);
                }
                all_pass(&mut state, &registry);
                assert!(state.stack.is_empty() && state.awaiting_action.is_none());
                is_there_as_printed(&state, &registry, spell, printed, caster);
                *expected.of(spell) = printed.on_the_battlefield(*expected.of(spell), 1);
                for id in &chosen {
                    expected.of(*id).zone = Zone::Exile;
                }
                let mut graveyard = [None; 6];
                (graveyard[0], graveyard[1]) = (Some(other), dead[exiles]);
                expected.players[usize::from(by)].graveyard = graveyard;
                expected.players[usize::from(by)].mana = 0;
            }
            assert!(the_same(&everything(&state, &registry), &expected));
            std::mem::forget((cast, answer, chosen));
        }
    }
    assert!(state.players[0].life == 20 && state.players[1].life == 20);
    std::mem::forget((registry, state));
}

/// A permanent card cast for its printed cost less one mana, a generic one
/// if the cost has any and a coloured one if not: the cast is refused and
/// nothing is done (CR 601.2h). With [`enters_as_printed`], the engine's
/// cost for the card is the printed cost from both sides.
fn is_not_cast_for_one_mana_less((card, printed): (Box<dyn CardBehavior>, Printed)) {
    let (registry, mut state, card) = board(card);
    let caster = PlayerId(0);
    state.active_player = caster;
    state.step = Step::PrecombatMain;
    state.priority_player = Some(caster);
    let spell = state.create_card(card, caster, Zone::Hand, &registry);
    mana_for_one_less(&mut state, caster, printed.cost);

    cast_is_refused(&mut state, &registry, spell, Vec::new());

    assert!(state.players[0].life == 20 && state.players[1].life == 20);
    std::mem::forget((registry, state));
}

/// When a permanent card is cast other than in its caster's own main
/// phase with the stack empty.
#[derive(Clone, Copy, PartialEq)]
enum At {
    /// The other player's first main phase, the caster holding priority.
    TheOtherPlayersTurn,
    /// The caster's own upkeep.
    ItsCastersUpkeep,
}

/// A permanent card cast, for its printed cost, at a time only a card
/// with flash may be (CR 301.1, 302.1, 303.1, 306.1, 702.8a): with flash it is cast, resolves
/// and is there as printed; without, the cast is refused and nothing is
/// done.
fn is_cast_only_at_its_time((card, printed, at): (Box<dyn CardBehavior>, Printed, At)) {
    let (registry, mut state, card) = board(card);
    let caster = PlayerId(0);
    (state.active_player, state.step) = match at {
        At::TheOtherPlayersTurn => (PlayerId(1), Step::PrecombatMain),
        At::ItsCastersUpkeep => (caster, Step::Upkeep),
    };
    state.priority_player = Some(caster);
    let spell = state.create_card(card, caster, Zone::Hand, &registry);
    mana_for_symbols(&mut state, caster, printed.cost);
    let mut expected = everything(&state, &registry);

    if printed.keywords.contains(&Keyword::Flash) {
        cast_and_resolve(&mut state, &registry, spell, Vec::new());
        is_there_as_printed(&state, &registry, spell, printed, caster);
        // As in its caster's own main phase, and priority is the active
        // player's once it has resolved (CR 117.3b).
        *expected.of(spell) = printed.on_the_battlefield(*expected.of(spell), 0);
        expected.players[0].mana = 0;
        expected.priority = Some(state.active_player);
        assert!(the_same(&everything(&state, &registry), &expected));
    } else {
        cast_is_refused(&mut state, &registry, spell, Vec::new());
    }
    assert!(state.players[0].life == 20 && state.players[1].life == 20);
    std::mem::forget((registry, state));
}

/// What an Aura enchants, from the first line of its text, and what its
/// text gives a creature it enchants as far as its rows read it
/// (`scripts/kani-printed-rows.py`).
#[derive(Clone, Copy)]
enum Enchants {
    /// "Enchant creature". `gets` is the power and toughness "Enchanted
    /// creature gets +A/+B" gives, where the text says so outright, and
    /// `has` the keywords "Enchanted creature has ..." gives.
    Creature { gets: Option<(i32, i32)>, has: &'static [Keyword] },
    /// "Enchant player".
    Player,
}

/// An Aura card cast by `cast` for the Oracle's cost at what its first
/// line says it enchants, the other player or a 2/6 creature of theirs,
/// and resolved (CR 303.4a, 303.4f): the cast is accepted, and the Aura
/// is on the battlefield under its caster as its type line prints,
/// attached to what it was cast at. A creature it enchants has the power
/// and toughness its text gives it and each keyword its text gives it
/// and no other, as the engine's layers report them (613.4c, 613.1f).
/// Nothing else of the game has changed, a second creature beside the
/// first among it. Where the text gives the creature no power and
/// toughness outright (it depends on something, or the row does not
/// read the line), what the engine has for them is left to the line's
/// own rows.
fn enters_attached((card, printed, cast, enchants): (Box<dyn CardBehavior>, Printed, Cast, Enchants)) {
    let (mut registry, mut state, card) = board(card);
    let (you, other) = (cast.by, 1 - cast.by);
    let creature = match enchants {
        Enchants::Creature { .. } => {
            let creature = a_permanent(&mut state, &mut registry, Permanent::Stout, (other, other));
            a_permanent(&mut state, &mut registry, Permanent::Stout, (other, other));
            Some(creature)
        }
        Enchants::Player => None,
    };
    let aura = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);

    let target = creature.map_or(Target::Player(PlayerId(other)), Target::Object);
    cast_and_resolve(&mut state, &registry, aura, vec![target]);

    is_there_as_printed(&state, &registry, aura, printed, PlayerId(you));
    *expected.of(aura) = printed.on_the_battlefield(*expected.of(aura), 0);
    match (enchants, creature) {
        (Enchants::Creature { gets, has }, Some(creature)) => {
            expected.of(aura).attached_to = Some(creature);
            for k in Keyword::ALL {
                assert!(state.has_keyword(creature, k, &registry) == has.contains(&k));
            }
            let seen = expected.of(creature);
            (seen.power_now, seen.toughness_now) = match gets {
                Some((power, toughness)) => (seen.power_now.map(|p| p + power), seen.toughness_now.map(|t| t + toughness)),
                None => (state.effective_power(creature, &registry), state.effective_toughness(creature, &registry)),
            };
        }
        _ => expected.of(aura).attached_to_player = Some(PlayerId(other)),
    }
    expected.players[usize::from(you)].mana = 0;
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// An Aura cast at what its first line does not let it enchant (CR
/// 303.4a, 702.5a): one that enchants a creature at an artifact that is
/// no creature, one that enchants a player at a creature. The engine
/// refuses the cast and nothing is done.
fn is_not_cast_to_enchant((card, enchants): (Box<dyn CardBehavior>, Enchants)) {
    let (mut registry, mut state, card) = board(card);
    let wrong = match enchants {
        Enchants::Creature { .. } => a_permanent(&mut state, &mut registry, Permanent::Artifact, (1, 1)),
        Enchants::Player => a_permanent(&mut state, &mut registry, Permanent::Creature, (1, 1)),
    };
    let aura = a_spell(&mut state, &registry, card, FIRST);

    cast_is_refused(&mut state, &registry, aura, vec![Target::Object(wrong)]);

    std::mem::forget((registry, state));
}

/// The ability of `source` the engine offers the player it is asking with
/// `creature` as its one target, if it offers exactly one such: how a
/// seat comes by the action that equips (CR 702.6a), which names the
/// ability by its place among the card's.
fn the_ability_at(state: &GameState, registry: &CardRegistry, source: ObjectId, creature: ObjectId) -> Option<Action> {
    let legal = crate::engine::legal_actions(state, registry);
    let (mut found, mut offered) = (None, 0);
    for action in &legal.actions {
        if let Action::ActivateAbility { object_id, targets, .. } = action {
            if *object_id == source && targets.len() == 1 && targets[0] == Target::Object(creature) {
                offered += 1;
                found = Some(action.clone());
            }
        }
    }
    std::mem::forget(legal);
    assert!(offered <= 1);
    found
}

/// How an Equipment's equip ability is tried.
#[derive(Clone, Copy, PartialEq)]
enum Equip {
    ToItsControllersCreature,
    NotToTheOtherPlayersCreature,
    NotForOneManaLess,
    NotInTheOtherPlayersTurn,
    NotInItsControllersUpkeep,
}

/// An Equipment on the battlefield under the first player, in their main
/// phase with the stack empty and the mana of its equip cost, as the
/// Oracle prints it, in their pool. The engine offers them its equip
/// ability at a creature of theirs and does not offer it at the other
/// player's (CR 702.6a: "target creature you control").
///
/// Activated as offered, the ability goes on the stack with its cost
/// paid and the pool empty, so that the engine's cost for it is the
/// printed one; resolved, the Equipment is attached to the creature
/// (702.6a, 301.5b), which has the power and toughness `gets` says its
/// text gives and the keywords `has` says (and no other keyword, where
/// every line of the text was read: `exactly`), and nothing else of the
/// game has changed, a second creature of theirs and one of the other
/// player's among it.
///
/// The same action is not played, and the whole game is as it was: named
/// at the other player's creature; with a mana less in the pool; in the
/// other player's turn; or in its controller's upkeep (702.6a: "Activate
/// only as a sorcery").
fn equips((card, cost, gets, has, exactly, how): (Box<dyn CardBehavior>, &'static [ManaSymbol], Option<(i32, i32)>, &'static [Keyword], bool, Equip)) {
    let (mut registry, mut state, card) = board(card);
    let you = PlayerId(0);
    let equipment = state.create_card(card, you, Zone::Battlefield, &registry);
    let creature = a_permanent(&mut state, &mut registry, Permanent::Stout, (0, 0));
    a_permanent(&mut state, &mut registry, Permanent::Stout, (0, 0));
    let theirs = a_permanent(&mut state, &mut registry, Permanent::Stout, (1, 1));
    state.active_player = you;
    state.step = Step::PrecombatMain;
    state.priority_player = Some(you);
    mana_for_symbols(&mut state, you, cost);
    let equip = the_ability_at(&state, &registry, equipment, creature).expect("the engine offers the equip");
    assert!(the_ability_at(&state, &registry, equipment, theirs).is_none());

    if how == Equip::ToItsControllersCreature {
        let mut expected = everything(&state, &registry);
        play(&mut state, &registry, &equip);
        assert!(state.stack.len() == 1 && state.players[0].mana_pool.total() == 0 && state.priority_player == Some(you));
        all_pass(&mut state, &registry);
        assert!(state.stack.is_empty() && state.awaiting_action.is_none());

        for k in Keyword::ALL {
            if has.contains(&k) || exactly {
                assert!(state.has_keyword(creature, k, &registry) == has.contains(&k));
            }
        }
        expected.of(equipment).attached_to = Some(creature);
        let seen = expected.of(creature);
        (seen.power_now, seen.toughness_now) = match gets {
            Some((power, toughness)) => (seen.power_now.map(|p| p + power), seen.toughness_now.map(|t| t + toughness)),
            None => (state.effective_power(creature, &registry), state.effective_toughness(creature, &registry)),
        };
        expected.players[0].mana = 0;
        assert!(the_same(&everything(&state, &registry), &expected));
        std::mem::forget((registry, state, equip));
        return;
    }
    let action = match how {
        Equip::NotToTheOtherPlayersCreature => {
            let Action::ActivateAbility { object_id, ability_index, tap_plan, sacrifice, x_value, source_card_id, .. } = equip else { panic!("an ability") };
            Action::ActivateAbility { object_id, ability_index, targets: vec![Target::Object(theirs)], tap_plan, sacrifice, x_value, source_card_id }
        }
        Equip::NotForOneManaLess => {
            state.players[0].mana_pool.empty();
            mana_for_one_less(&mut state, you, cost);
            equip
        }
        Equip::NotInTheOtherPlayersTurn => {
            state.active_player = PlayerId(1);
            equip
        }
        _ => {
            state.step = Step::Upkeep;
            equip
        }
    };
    let before = everything(&state, &registry);
    play(&mut state, &registry, &action);
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &before));
    std::mem::forget((registry, state, action));
}

/// A double-faced card whose faces each transform it at an upkeep, by
/// what was cast in the turn before: its front, "At the beginning of each
/// upkeep, if no spells were cast last turn, transform this creature",
/// and its back, "... if a player cast two or more spells last turn,
/// transform this creature".
///
/// The card is on the battlefield under the player `whose` names, its
/// back face up if `on_its_back`, at the second player's end step in a
/// turn in which the first player has cast `spells.0` spells and the
/// second `spells.1`. Each player passes: the turn ends, and the game
/// comes through cleanup and untap to the first player's upkeep. Whether
/// the ability triggers there is the text's condition (CR 603.4). If it
/// does (`transforms`), it is on the stack, each player passes, and the
/// permanent has transformed (701.28a): it has the characteristics
/// `after` gives, which are its other face's as the Oracle prints them.
/// If it does not, nothing is on the stack and it has those of the face
/// it was on, which `after` then is. Either way it is the same permanent,
/// untapped and undamaged where it was, and nothing else of the game has
/// changed but the turn.
fn transforms_at_an_upkeep((card, whose, on_its_back, spells, transforms, after): (Box<dyn CardBehavior>, u8, bool, (u32, u32), bool, Printed)) {
    let (registry, mut state, card) = board(card);
    let permanent = state.create_card(card, PlayerId(whose), Zone::Battlefield, &registry);
    let o = state.get_object_mut(permanent).expect("just created");
    o.summoning_sick = false;
    o.is_transformed = on_its_back;
    if spells.0 > 0 {
        state.num_spells_cast_this_turn.insert(PlayerId(0), spells.0);
    }
    if spells.1 > 0 {
        state.num_spells_cast_this_turn.insert(PlayerId(1), spells.1);
    }
    state.is_first_turn = false;
    state.active_player = PlayerId(1);
    state.step = Step::EndStep;
    state.priority_player = Some(PlayerId(1));
    let mut expected = everything(&state, &registry);

    play(&mut state, &registry, &Action::PassPriority);
    play(&mut state, &registry, &Action::PassPriority);
    assert!(state.step == Step::Cleanup);
    to_the_next_decision(&mut state, &registry);
    assert!(state.step == Step::Upkeep && state.active_player == PlayerId(0) && state.priority_player == Some(PlayerId(0)));
    assert!(state.stack.len() == usize::from(transforms));
    if transforms {
        all_pass(&mut state, &registry);
        assert!(state.stack.is_empty() && state.awaiting_action.is_none());
    }

    has_what_is_printed(&state, &registry, permanent, after);
    expected.turn += 1;
    expected.active = PlayerId(0);
    expected.step = Step::Upkeep;
    expected.priority = Some(PlayerId(0));
    let seen = expected.of(permanent);
    seen.transformed = on_its_back != transforms;
    (seen.power_now, seen.toughness_now) = (after.power, after.toughness);
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// How a permanent's mana ability is tried.
#[derive(Clone, Copy, PartialEq)]
enum Tap {
    ForItsMana,
    ForItsManaInTheOtherPlayersTurn,
    NotWhenTapped,
    /// A creature that came under its controller's control this turn.
    NotTheTurnItArrives,
}

/// A permanent with one mana ability, "{T}: Add" so much mana, on the
/// battlefield under the first player, who has priority and holds an
/// instant card they could cast with a mana, in either player's turn (so
/// that the engine's loop asks them for a decision and does not pass for
/// them: with an artifact card in hand it passed for them in the other
/// player's turn, when they could cast nothing, and no seat was ever
/// asked for the mana the row had them make). The engine offers them exactly
/// one mana ability of the permanent, and the row takes that action from
/// the offer, as a seat would.
///
/// Played, in their own main phase or in the other player's turn alike
/// (CR 605.3a), the permanent is tapped and their pool has the mana the
/// Oracle prints, of those types and no other (106.4); it did not go on
/// the stack (605.3b) and priority is still theirs; and nothing else of
/// the game has changed.
///
/// The same action is not played, and the whole game is as it was, once
/// the permanent is tapped (602.5b), or, of a creature, in the turn it
/// came under its controller's control (302.6).
fn taps_for((card, mana, how): (Box<dyn CardBehavior>, &'static [(ManaType, u32)], Tap)) {
    let (mut registry, mut state, card) = board(card);
    let you = PlayerId(0);
    let source = state.create_card(card, you, Zone::Battlefield, &registry);
    state.get_object_mut(source).expect("just created").summoning_sick = false;
    a_card_of(&mut state, &mut registry, AN_INSTANT_CARD, 0, Zone::Hand);
    state.active_player = if how == Tap::ForItsManaInTheOtherPlayersTurn { PlayerId(1) } else { you };
    state.step = Step::PrecombatMain;
    state.priority_player = Some(you);
    let legal = crate::engine::legal_actions(&state, &registry);
    let (mut tap, mut offered) = (None, 0);
    for action in &legal.actions {
        if matches!(action, Action::ActivateManaAbility { object_id, .. } if *object_id == source) {
            offered += 1;
            tap = Some(action.clone());
        }
    }
    std::mem::forget(legal);
    assert!(offered == 1);
    let tap = tap.expect("offered");

    if matches!(how, Tap::ForItsMana | Tap::ForItsManaInTheOtherPlayersTurn) {
        let mut expected = everything(&state, &registry);
        play(&mut state, &registry, &tap);
        let pool = &state.players[0].mana_pool;
        let mut total = 0;
        for kind in [ManaType::White, ManaType::Blue, ManaType::Black, ManaType::Red, ManaType::Green, ManaType::Colorless] {
            let printed = mana.iter().find(|(k, _)| *k == kind).map_or(0, |(_, n)| *n);
            assert!(pool.get(kind) == printed);
            total += printed;
        }
        assert!(state.stack.is_empty() && state.awaiting_action.is_none() && state.priority_player == Some(you));
        expected.of(source).tapped = true;
        expected.players[0].mana = total;
        assert!(the_same(&everything(&state, &registry), &expected));
    } else {
        let o = state.get_object_mut(source).expect("just created");
        if how == Tap::NotWhenTapped {
            o.tapped = true;
        } else {
            o.summoning_sick = true;
        }
        let before = everything(&state, &registry);
        play(&mut state, &registry, &tap);
        assert!(state.players[0].mana_pool.total() == 0);
        assert!(the_same(&everything(&state, &registry), &before));
    }
    std::mem::forget((registry, state, tap));
}

/// A land card played by the player `by` names from their hand, in their
/// own main phase with the stack empty and their land play for the turn
/// unspent (CR 305.1, 305.2, 116.2a): it is on the battlefield under
/// them, untapped, with the supertypes, types and subtypes its type line
/// prints and no keyword; their land play for the turn is spent; it did
/// not go on the stack, and nothing else of the game has changed, a
/// creature of the other player's beside it among it.
fn is_played_as_printed((card, printed, by): (Box<dyn CardBehavior>, Printed, u8)) {
    let (mut registry, mut state, card) = board(card);
    let player = PlayerId(by);
    a_permanent(&mut state, &mut registry, Permanent::Creature, (1 - by, 1 - by));
    state.active_player = player;
    state.step = Step::PrecombatMain;
    state.priority_player = Some(player);
    let land = state.create_card(card, player, Zone::Hand, &registry);
    assert!(state.players[usize::from(by)].land_plays_remaining == 1);
    let mut expected = everything(&state, &registry);

    let action = Action::PlayLand { object_id: land };
    play(&mut state, &registry, &action);

    is_there_as_printed(&state, &registry, land, printed, player);
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());
    *expected.of(land) = printed.on_the_battlefield(*expected.of(land), 0);
    expected.players[usize::from(by)].land_plays = 0;
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state, action));
}

/// When a land may not be played (CR 305.2-305.3, 116.2a).
#[derive(Clone, Copy, PartialEq)]
enum NoLand {
    /// Its owner has played a land this turn already.
    ASecondThisTurn,
    /// The other player's first main phase, its owner holding priority.
    InTheOtherPlayersTurn,
    /// Its owner's own upkeep.
    InItsOwnersUpkeep,
}

/// A land card its owner tries to play when they may not: it is not
/// played. It is still in their hand, and the whole game is as it was.
fn is_not_played((card, when): (Box<dyn CardBehavior>, NoLand)) {
    let (registry, mut state, card) = board(card);
    let player = PlayerId(0);
    (state.active_player, state.step) = match when {
        NoLand::ASecondThisTurn => (player, Step::PrecombatMain),
        NoLand::InTheOtherPlayersTurn => (PlayerId(1), Step::PrecombatMain),
        NoLand::InItsOwnersUpkeep => (player, Step::Upkeep),
    };
    state.priority_player = Some(player);
    if when == NoLand::ASecondThisTurn {
        state.players[0].land_plays_remaining = 0;
    }
    let land = state.create_card(card, player, Zone::Hand, &registry);
    let before = everything(&state, &registry);

    let action = Action::PlayLand { object_id: land };
    play(&mut state, &registry, &action);

    assert!(state.get_object(land).expect("still an object").zone == Zone::Hand);
    assert!(the_same(&everything(&state, &registry), &before));
    std::mem::forget((registry, state, action));
}

/// A creature card that prints a name, a subtype, a power and toughness
/// and a keyword that Evil Twin does not: a 1/3 Vampire with haste. What
/// is a copy of it has each of them, and may be tapped for a cost the
/// turn it enters (CR 302.6, 702.10b).
const A_HASTY_CREATURE_CARD: Plain = Plain {
    name: "Plain Hasty Vampire", subtypes: &["Vampire"], power: Some(1), toughness: Some(3), keywords: &[Keyword::Haste], ..A_CREATURE_CARD
};

/// What a plain card prints, as a row asks it of a permanent
/// ([`has_what_is_printed`]).
fn what_it_prints(card: Plain) -> Printed {
    Printed {
        cost: card.cost.unwrap_or(&[]), basic: false, legendary: false, types: card.types, subtypes: card.subtypes,
        power: card.power, toughness: card.toughness, loyalty: card.loyalty, keywords: card.keywords,
        for_each_opposing_creature: (0, 0), with_its_own: &[],
    }
}

/// How Evil Twin is cast, what its controller has it enter as, and what
/// is tried with the ability it has as a copy, in a row of [`evil_twin`].
#[derive(Clone, Copy, PartialEq)]
enum Twin {
    /// Cast by `by`, who has it enter as a copy of the other player's
    /// creature, or of `its_own` controller's.
    Copies { by: u8, its_own: bool },
    /// Its controller has it enter as a copy of nothing.
    CopiesNothing,
    /// Cast with no creature on the battlefield.
    WithNoCreatureToCopy,
    /// Its controller answers with a permanent that is no creature.
    NotAPermanentThatIsNoCreature,
    NotForOneManaLess,
    NotInTheOtherPlayersTurn,
    NotInItsCastersUpkeep,
    /// A copy of the other player's creature, which has haste: its
    /// ability is activated at that creature.
    DestroysWhatItCopied,
    /// The same ability named at its controller's creature, of another
    /// name.
    NotACreatureOfAnotherName,
    /// The same ability with one mana of its cost.
    NotForOneManaOfItsTwo,
    /// A copy of its controller's creature, which has no haste: the
    /// mana of the ability's cost in its controller's pool.
    NotTheTurnItEnters,
}

/// Evil Twin, {2}{U}{B}: "You may have this creature enter as a copy of
/// any creature on the battlefield, except it has '{U}{B}, {T}: Destroy
/// target creature with the same name as this creature.'"
///
/// Its caster has a creature, a 4/2; the other player a 1/3 Vampire with
/// haste, tapped and with a +1/+1 counter on it, and an artifact. Cast
/// from its caster's hand in their main phase for the Oracle's cost, it
/// is on the stack and the pool empty; each player passes, and before
/// anyone has priority again the engine asks its controller, who may
/// answer with none, which creature it enters as a copy of: the two
/// creatures and not the artifact (CR 614.12a: the choice is made
/// before it enters; and it is a choice of a creature, not a target).
/// Until that is answered it is not on the battlefield.
///
/// Answered with a creature, it is on the battlefield under its caster a
/// copy of that creature: with its name, its printed types, subtypes,
/// power and toughness and keywords and no other (707.2), and not tapped
/// and with no counter where the creature copied is both (707.2: a copy
/// has what is printed, not what the creature has been given). It came
/// under its controller's control this turn. Nothing else of the game has
/// changed: the creature copied is as it was.
///
/// Answered with none, or with no creature on the battlefield to ask of,
/// it enters as the 0/0 it prints and is put into its owner's graveyard
/// before anyone has priority (704.5f): a creature has died this turn,
/// and the card there is the 0/0 Shapeshifter creature card it prints. An
/// answer of the artifact is not taken: the question stands, and the game
/// is as it was.
///
/// As a copy of the Vampire it has haste, and with {U}{B} then in its
/// controller's pool the engine offers its ability at the Vampire and at
/// itself, which has that name too, and at nothing else. Activated at
/// the Vampire, it is tapped and the mana spent with the ability on the
/// stack; resolved, the Vampire is in its owner's graveyard (destroyed:
/// 701.8a in the rules of 2026-06-19, 701.7a in the numbering the rows
/// above were written by) and
/// nothing else has changed. The same activation is not made, and the
/// game is as it was, named at the 4/2 of another name or with one mana
/// of the two. As a copy of the 4/2, which has no haste, no ability of
/// it is offered the turn it enters (302.6).
///
/// And the cast is refused with the whole game as it was for one mana
/// less, in the other player's turn and in its caster's upkeep.
fn evil_twin(how: Twin) {
    use crate::actions::ResolvedChoice;
    use crate::state::{AwaitingAction, PendingEffect, ResolutionChoiceKind};
    use crate::types::Color;
    let (mut registry, mut state, card) = board(Box::new(crate::cards::isd::evil_twin::EvilTwin));
    let by = if let Twin::Copies { by, .. } = how { by } else { 0 };
    let (caster, me) = (PlayerId(by), usize::from(by));
    let as_printed = oracle::printed("Evil Twin");
    let cost = as_printed.cost;
    let artifact = a_permanent(&mut state, &mut registry, Permanent::Artifact, (1 - by, 1 - by));
    let creatures = if how == Twin::WithNoCreatureToCopy {
        None
    } else {
        let mine = a_permanent(&mut state, &mut registry, Permanent::Monstrous, (by, by));
        let theirs = a_card_of(&mut state, &mut registry, A_HASTY_CREATURE_CARD, 1 - by, Zone::Battlefield);
        let o = state.get_object_mut(theirs).expect("just created");
        o.tapped = true;
        o.counters.insert(crate::types::CounterType::PlusOnePlusOne, 1);
        Some((mine, theirs))
    };
    (state.active_player, state.step) = match how {
        Twin::NotInTheOtherPlayersTurn => (PlayerId(1 - by), Step::PrecombatMain),
        Twin::NotInItsCastersUpkeep => (caster, Step::Upkeep),
        _ => (caster, Step::PrecombatMain),
    };
    state.priority_player = Some(caster);
    let spell = state.create_card(card, caster, Zone::Hand, &registry);
    if how == Twin::NotForOneManaLess {
        mana_for_one_less(&mut state, caster, cost);
    } else {
        mana_for_symbols(&mut state, caster, cost);
    }
    let mut expected = everything(&state, &registry);

    if matches!(how, Twin::NotForOneManaLess | Twin::NotInTheOtherPlayersTurn | Twin::NotInItsCastersUpkeep) {
        cast_is_refused(&mut state, &registry, spell, Vec::new());
        std::mem::forget((registry, state));
        return;
    }
    casts(&mut state, &registry, spell, Vec::new());
    play(&mut state, &registry, &Action::PassPriority);
    assert!(state.priority_player == Some(PlayerId(1 - by)) && state.stack.len() == 1);
    play(&mut state, &registry, &Action::PassPriority);
    to_the_next_decision(&mut state, &registry);
    assert!(state.stack.is_empty());
    expected.players[me].mana = 0;

    let Some((mine, theirs)) = creatures else {
        // Nothing to be a copy of: nothing is asked, and it has entered
        // as it is printed and died of it.
        assert!(state.awaiting_action.is_none() && state.priority_player == Some(caster));
        has_what_is_printed(&state, &registry, spell, as_printed);
        expected.is_buried(spell, by);
        expected.a_creature_died = true;
        assert!(the_same(&everything(&state, &registry), &expected));
        std::mem::forget((registry, state));
        return;
    };
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseTarget { options, optional, effect, .. } }) => {
            assert!(*player == caster && *source == spell && *optional);
            assert!(matches!(effect, PendingEffect::EnterAsCopy { object } if *object == spell));
            assert!(options.len() == 2 && options.contains(&Target::Object(mine)) && options.contains(&Target::Object(theirs)));
        }
        _ => panic!("the engine asks what it enters as a copy of"),
    }
    assert!(state.get_object(spell).expect("still an object").zone != Zone::Battlefield);
    let copied = match how {
        Twin::CopiesNothing => None,
        Twin::NotAPermanentThatIsNoCreature => Some(artifact),
        Twin::Copies { its_own: true, .. } | Twin::NotTheTurnItEnters => Some(mine),
        _ => Some(theirs),
    };
    let asked = everything(&state, &registry);
    let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(copied.map(Target::Object)) };
    play(&mut state, &registry, &answer);
    std::mem::forget(answer);
    if how == Twin::NotAPermanentThatIsNoCreature {
        assert!(matches!(&state.awaiting_action, Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseTarget { .. }, .. })));
        assert!(the_same(&everything(&state, &registry), &asked));
        std::mem::forget((registry, state));
        return;
    }
    to_the_next_decision(&mut state, &registry);
    assert!(state.awaiting_action.is_none() && state.stack.is_empty() && state.priority_player == Some(caster));
    let Some(copied) = copied else {
        has_what_is_printed(&state, &registry, spell, as_printed);
        expected.is_buried(spell, by);
        expected.a_creature_died = true;
        assert!(the_same(&everything(&state, &registry), &expected));
        std::mem::forget((registry, state));
        return;
    };
    let printed = what_it_prints(if copied == theirs { A_HASTY_CREATURE_CARD } else { Permanent::Monstrous.card() });
    is_there_as_printed(&state, &registry, spell, printed, caster);
    let (its_name, that_name) = (state.name_of(spell, &registry), state.name_of(copied, &registry));
    assert!(its_name == that_name);
    std::mem::forget((its_name, that_name));
    *expected.of(spell) = Seen { power: printed.power, toughness: printed.toughness, ..printed.on_the_battlefield(*expected.of(spell), 1) };
    if let Twin::Copies { .. } = how {
        assert!(the_same(&everything(&state, &registry), &expected));
        std::mem::forget((registry, state));
        return;
    }

    // Its ability, with the mana of its cost then in its controller's pool.
    let ability_cost = &[ManaSymbol::Colored(Color::Blue), ManaSymbol::Colored(Color::Black)];
    mana_for_symbols(&mut state, caster, ability_cost);
    let legal = crate::engine::legal_actions(&state, &registry);
    let (mut at_the_one_copied, mut at_itself, mut others) = (None, false, 0);
    for action in &legal.actions {
        if let Action::ActivateAbility { object_id, targets, .. } = action {
            if *object_id != spell {
                continue;
            }
            if targets.len() == 1 && targets[0] == Target::Object(theirs) && at_the_one_copied.is_none() {
                at_the_one_copied = Some(action.clone());
            } else if targets.len() == 1 && targets[0] == Target::Object(spell) && !at_itself {
                at_itself = true;
            } else {
                others += 1;
            }
        }
    }
    std::mem::forget(legal);
    if how == Twin::NotTheTurnItEnters {
        assert!(at_the_one_copied.is_none() && !at_itself && others == 0);
        expected.players[me].mana = 2;
        assert!(the_same(&everything(&state, &registry), &expected));
        std::mem::forget((registry, state));
        return;
    }
    assert!(at_itself && others == 0);
    let ability = at_the_one_copied.expect("the engine offers its ability at the creature it is a copy of");
    if how == Twin::DestroysWhatItCopied {
        play(&mut state, &registry, &ability);
        assert!(state.stack.len() == 1 && state.players[me].mana_pool.total() == 0 && state.priority_player == Some(caster));
        assert!(state.get_object(spell).expect("still an object").tapped);
        all_pass(&mut state, &registry);
        assert!(state.stack.is_empty() && state.awaiting_action.is_none());
        expected.of(spell).tapped = true;
        expected.is_buried(theirs, 1 - by);
        expected.a_creature_died = true;
        assert!(the_same(&everything(&state, &registry), &expected));
        std::mem::forget((registry, state, ability));
        return;
    }
    let action = if how == Twin::NotACreatureOfAnotherName {
        let Action::ActivateAbility { object_id, ability_index, tap_plan, sacrifice, x_value, source_card_id, .. } = ability else { panic!("an ability") };
        Action::ActivateAbility { object_id, ability_index, targets: vec![Target::Object(mine)], tap_plan, sacrifice, x_value, source_card_id }
    } else {
        state.players[me].mana_pool.empty();
        mana_for_one_less(&mut state, caster, ability_cost);
        ability
    };
    let before = everything(&state, &registry);
    play(&mut state, &registry, &action);
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &before));
    std::mem::forget((registry, state, action));
}

through_the_stack! {
    evil_twin_cast_by_the_first_player_enters_as_a_copy_of_the_other_players_creature: evil_twin(Twin::Copies { by: 0, its_own: false });
    evil_twin_cast_by_the_second_player_enters_as_a_copy_of_the_other_players_creature: evil_twin(Twin::Copies { by: 1, its_own: false });
    evil_twin_enters_as_a_copy_of_its_controllers_own_creature: evil_twin(Twin::Copies { by: 0, its_own: true });
    evil_twin_made_a_copy_of_nothing_enters_as_printed_and_dies: evil_twin(Twin::CopiesNothing);
    evil_twin_with_no_creature_to_copy_enters_as_printed_and_dies: evil_twin(Twin::WithNoCreatureToCopy);
    evil_twin_is_not_made_a_copy_of_a_permanent_that_is_no_creature: evil_twin(Twin::NotAPermanentThatIsNoCreature);
    evil_twin_is_not_cast_for_one_mana_less: evil_twin(Twin::NotForOneManaLess);
    evil_twin_is_not_cast_in_the_other_players_turn: evil_twin(Twin::NotInTheOtherPlayersTurn);
    evil_twin_is_not_cast_in_its_casters_upkeep: evil_twin(Twin::NotInItsCastersUpkeep);
    evil_twin_as_a_copy_destroys_the_creature_it_copied: evil_twin(Twin::DestroysWhatItCopied);
    evil_twin_as_a_copy_is_not_activated_at_a_creature_of_another_name: evil_twin(Twin::NotACreatureOfAnotherName);
    evil_twin_as_a_copy_is_not_activated_for_one_mana_of_its_two: evil_twin(Twin::NotForOneManaOfItsTwo);
    evil_twin_as_a_copy_without_haste_is_not_activated_the_turn_it_enters: evil_twin(Twin::NotTheTurnItEnters);
}

a_colour_short! { Blue
    evil_twin_is_not_cast_with_colourless_for_its_blue: evil_twin(Twin::NotForOneManaLess);
}

a_colour_short! { Black
    evil_twin_is_not_cast_with_colourless_for_its_black: evil_twin(Twin::NotForOneManaLess);
}

use crate::cards::isd::{make_a_wish::MakeAWish, mulch::Mulch, night_terrors::NightTerrors, tribute_to_hunger::TributeToHunger};

/// Mulch, "Reveal the top four cards of your library. Put all land cards
/// revealed this way into your hand and the rest into your graveyard.",
/// cast and resolved by its caster, whose library is the first `cards`
/// of the five `top` names from the top down, a land card where it says
/// true and a creature card where it says false; the other player's is
/// one card.
///
/// The whole game after is the game before with each land card of the
/// top four in its caster's hand, each other card of them in their
/// graveyard in the order the library had them, a fifth card still the
/// library's, and the spell resolved and above them in the graveyard (CR
/// 608.2n): nothing else. A library of fewer than four cards gives what
/// it has, and no one has lost for it: nothing is drawn.
fn mulch((top, cards, cast): ([bool; 5], usize, Cast)) {
    let by = cast.by;
    let (mut registry, mut state, card) = board(Box::new(Mulch));
    for land in top.iter().take(cards) {
        let plain = if *land { Permanent::Land.card() } else { A_CREATURE_CARD };
        let id = a_card_of(&mut state, &mut registry, plain, by, Zone::Library);
        if by == 0 {
            state.players[0].library_order.push(id);
        } else {
            state.players[1].library_order.push(id);
        }
    }
    a_library(&mut state, &mut registry, 1 - by, 1);
    let spell = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, Vec::new());

    for land in top.iter().take(cards.min(4)) {
        expected.takes_the_top_card(by, if *land { Zone::Hand } else { Zone::Graveyard });
    }
    expected.has_resolved(spell, cast, state.active_player);
    assert!(state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    mulch_puts_the_lands_of_the_top_four_into_hand_and_the_rest_into_the_graveyard: mulch(([true, false, true, false, true], 5, FIRST));
    mulch_cast_by_the_second_player_puts_the_one_land_into_their_hand_and_the_rest_into_their_graveyard: mulch(([false, true, false, false, false], 5, SECOND));
    mulch_puts_four_lands_into_hand: mulch(([true, true, true, true, false], 5, FIRST));
    mulch_puts_four_cards_that_are_no_land_into_the_graveyard: mulch(([false, false, false, false, true], 5, FIRST));
    mulch_takes_both_cards_of_a_library_of_two: mulch(([true, false, false, false, false], 2, FIRST));
    mulch_takes_nothing_from_an_empty_library: mulch(([false; 5], 0, FIRST));
}

/// Make a Wish, "Return two cards at random from your graveyard to your
/// hand.", cast and resolved by its caster with `cards` cards in their
/// graveyard and one in the other player's. The game's random stream
/// stands at `seed`.
///
/// The whole game after is the game before with two of those cards in
/// their owner's hand, or the one or none there is; the cards left in
/// the graveyard in the order they were; and the spell resolved, above
/// them: nothing else, and the other player's graveyard as it was. The
/// two are not its caster's to choose: they are the two the engine's
/// random stream gives at that seed, which `returns` marks, oldest
/// first, and across the rows each pair of three is returned at some
/// seed. The spell is not one of the two: it is on the stack as it
/// resolves (ruling of 2011-09-22: "Make a Wish isn't put into its
/// owner's graveyard until it is finished resolving, so it can't be
/// returned by its own effect."). One card alone in the graveyard is
/// returned (ruling of 2011-09-22: "that card will be returned to your
/// hand").
fn make_a_wish((cards, (seed, returns), cast): (usize, (u64, [bool; 3]), Cast)) {
    let by = cast.by;
    let (mut registry, mut state, card) = board(Box::new(MakeAWish));
    let mut mine = [None; 3];
    for (k, slot) in mine.iter_mut().enumerate().take(cards) {
        *slot = Some(a_card_in(&mut state, &mut registry, by, Zone::Graveyard, k % 2 == 0));
    }
    a_card_in(&mut state, &mut registry, 1 - by, Zone::Graveyard, true);
    state.rng_state = seed;
    let spell = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, Vec::new());

    let mut returned = 0;
    for (id, returns) in mine.iter().zip(returns) {
        if returns {
            let id = id.expect("a card of that graveyard");
            expected.of(id).zone = Zone::Hand;
            expected.leaves_the_graveyard(id, by);
            returned += 1;
        }
    }
    assert!(returned == cards.min(2));
    expected.has_resolved(spell, cast, state.active_player);
    assert!(state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    make_a_wish_returns_the_first_and_third_of_three_cards_at_one_seed: make_a_wish((3, (0, [true, false, true]), FIRST));
    make_a_wish_returns_the_first_and_second_of_three_cards_at_another_seed: make_a_wish((3, (1, [true, true, false]), FIRST));
    make_a_wish_returns_the_second_and_third_of_three_cards_at_a_third_seed: make_a_wish((3, (3, [false, true, true]), FIRST));
    make_a_wish_cast_by_the_second_player_returns_two_of_the_three_cards_in_their_graveyard: make_a_wish((3, (0, [true, false, true]), SECOND));
    make_a_wish_returns_both_cards_of_a_graveyard_of_two: make_a_wish((2, (0, [true, true, false]), FIRST));
    make_a_wish_returns_the_one_card_in_the_graveyard: make_a_wish((1, (0, [true, false, false]), FIRST));
    make_a_wish_returns_nothing_from_an_empty_graveyard_and_not_itself: make_a_wish((0, (0, [false; 3]), FIRST));
}

/// How a row of [`night_terrors`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Terrors {
    /// The hand is a land card, a creature card and a sorcery card, and
    /// the caster names the creature card.
    ExilesTheCreatureCard,
    /// The same, and they name the sorcery card.
    ExilesTheSorceryCard,
    /// The same hand, the caster's own.
    AtItsCaster,
    /// The hand is a land card and a creature card.
    OfOneCardThatIsNoLand,
    /// The hand is two land cards.
    OfLandsOnly,
    OfAnEmptyHand,
    NotAtACreature,
}

/// Night Terrors, "Target player reveals their hand. You choose a
/// nonland card from it. Exile that card.", cast by its caster at the
/// other player, or at themself (ruling of 2014-02-01: "If you target
/// yourself with this spell, you must reveal your entire hand"); the
/// player it is not aimed at has one card in hand besides.
///
/// As it resolves the engine asks its caster which card, offering the
/// cards of that hand that are no land and nothing else. The card they
/// name is in exile and the spell resolved, in its owner's graveyard (CR
/// 608.2n): nothing else of the game has changed, the land card and the
/// card not named still in that hand and the other hand as it was. A
/// hand with one card that is no land has it exiled with nothing asked;
/// from a hand of lands, or an empty one, nothing is exiled.
///
/// It is not cast at a creature: the engine does not offer that cast,
/// and played all the same nothing changes.
fn night_terrors((how, cast): (Terrors, Cast)) {
    use crate::actions::ResolvedChoice;
    use crate::state::{AwaitingAction, PendingEffect, ResolutionChoiceKind};
    let by = cast.by;
    let caster = PlayerId(by);
    let (mut registry, mut state, card) = board(Box::new(NightTerrors));
    let at = if how == Terrors::AtItsCaster { by } else { 1 - by };
    let (lands, others) = match how {
        Terrors::OfAnEmptyHand => (0, 0),
        Terrors::OfLandsOnly => (2, 0),
        Terrors::OfOneCardThatIsNoLand => (1, 1),
        _ => (1, 2),
    };
    for _ in 0..lands {
        a_card_of(&mut state, &mut registry, Permanent::Land.card(), at, Zone::Hand);
    }
    let mut cards = [None; 2];
    for (k, slot) in cards.iter_mut().enumerate().take(others) {
        *slot = Some(a_card_in(&mut state, &mut registry, at, Zone::Hand, k == 0));
    }
    a_card_in(&mut state, &mut registry, 1 - at, Zone::Hand, true);
    let creature = a_permanent(&mut state, &mut registry, Permanent::Creature, (1 - by, 1 - by));
    let spell = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);

    if how == Terrors::NotAtACreature {
        cast_is_refused(&mut state, &registry, spell, vec![Target::Object(creature)]);
        std::mem::forget((registry, state));
        return;
    }
    casts(&mut state, &registry, spell, vec![Target::Player(PlayerId(at))]);
    all_pass(&mut state, &registry);
    assert!(state.stack.is_empty());

    if let (Some(first), Some(second)) = (cards[0], cards[1]) {
        match &state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseTarget { options, optional, effect: PendingEffect::CardEffect { source_id, .. }, .. } }) => {
                assert!(*player == caster && *source == spell && *source_id == spell && !*optional);
                assert!(options.len() == 2 && options.contains(&Target::Object(first)) && options.contains(&Target::Object(second)));
            }
            _ => panic!("the engine asks its caster which card"),
        }
        let named = if how == Terrors::ExilesTheSorceryCard { second } else { first };
        let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(Target::Object(named))) };
        play(&mut state, &registry, &answer);
        std::mem::forget(answer);
        to_the_next_decision(&mut state, &registry);
        expected.goes_to(named, Zone::Exile);
    } else if let Some(only) = cards[0] {
        expected.goes_to(only, Zone::Exile);
    }
    expected.has_resolved(spell, cast, state.active_player);
    assert!(state.awaiting_action.is_none() && state.stack.is_empty());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    night_terrors_exiles_the_creature_card_its_caster_names_from_the_other_players_hand: night_terrors((Terrors::ExilesTheCreatureCard, FIRST));
    night_terrors_cast_by_the_second_player_exiles_the_card_they_name_from_the_first_players_hand: night_terrors((Terrors::ExilesTheCreatureCard, SECOND));
    night_terrors_exiles_the_sorcery_card_its_caster_names: night_terrors((Terrors::ExilesTheSorceryCard, FIRST));
    night_terrors_aimed_at_its_caster_exiles_the_card_they_name_from_their_own_hand: night_terrors((Terrors::AtItsCaster, FIRST));
    night_terrors_exiles_the_one_card_that_is_no_land: night_terrors((Terrors::OfOneCardThatIsNoLand, FIRST));
    night_terrors_exiles_nothing_from_a_hand_of_lands: night_terrors((Terrors::OfLandsOnly, FIRST));
    night_terrors_exiles_nothing_from_an_empty_hand: night_terrors((Terrors::OfAnEmptyHand, FIRST));
    night_terrors_is_not_cast_at_a_creature: night_terrors((Terrors::NotAtACreature, FIRST));
}

/// How a row of [`tribute_to_hunger`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Tribute {
    /// The other player has a 2/6 and a 2/2 with a +1/+1 counter, and
    /// names the 2/6.
    OfTheStoutCreature,
    /// The same, and they name the 2/2 with the counter.
    OfTheCreatureWithACounter,
    /// The other player has the 2/6 alone.
    OfTheirOneCreature,
    /// The 2/6 alone, with a regeneration shield.
    OfACreatureThatWouldRegenerate,
    WithNoCreature,
    NotAtItsCaster,
}

/// Tribute to Hunger, "Target opponent sacrifices a creature of their
/// choice. You gain life equal to that creature's toughness.", cast by
/// its caster, who has a creature of their own, at the other player.
///
/// As it resolves the engine asks the other player which creature,
/// offering each creature they control and not the caster's. The one
/// they name is in its owner's graveyard, sacrificed (CR 701.21a), the
/// caster has gained its toughness in life (119.3), and the spell has
/// resolved: nothing else of the game has changed. The toughness is the
/// one it had on the battlefield, 3 for a 2/2 with a +1/+1 counter
/// (ruling of 2024-11-08: "Use the sacrificed creature's toughness as it
/// last existed on the battlefield"). A player with one creature
/// sacrifices it with nothing asked, a regeneration shield on it
/// notwithstanding (701.21a: "Sacrificing a permanent doesn't destroy
/// it, so regeneration ... can't affect this action."), and one with
/// none sacrifices nothing, the caster gaining nothing.
///
/// It is not cast at its caster, who is no opponent of theirs: the
/// engine does not offer that cast, and played all the same nothing
/// changes.
fn tribute_to_hunger((how, cast): (Tribute, Cast)) {
    use crate::actions::ResolvedChoice;
    use crate::state::{AwaitingAction, PendingEffect, ResolutionChoiceKind};
    let by = cast.by;
    let (me, them) = (usize::from(by), 1 - by);
    let (mut registry, mut state, card) = board(Box::new(TributeToHunger));
    let mine = a_permanent(&mut state, &mut registry, Permanent::Creature, (by, by));
    let stout = if how == Tribute::WithNoCreature { None } else { Some(a_permanent(&mut state, &mut registry, Permanent::Stout, (them, them))) };
    let grown = if matches!(how, Tribute::OfTheStoutCreature | Tribute::OfTheCreatureWithACounter | Tribute::NotAtItsCaster) {
        let id = a_permanent(&mut state, &mut registry, Permanent::Creature, (them, them));
        state.get_object_mut(id).expect("just created").counters.insert(crate::types::CounterType::PlusOnePlusOne, 1);
        assert!(state.effective_toughness(id, &registry) == Some(3));
        Some(id)
    } else {
        None
    };
    if how == Tribute::OfACreatureThatWouldRegenerate {
        state.add_regeneration_shield(stout.expect("made"));
    }
    let spell = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);

    if how == Tribute::NotAtItsCaster {
        cast_is_refused(&mut state, &registry, spell, vec![Target::Player(PlayerId(by))]);
        std::mem::forget((registry, state));
        return;
    }
    casts(&mut state, &registry, spell, vec![Target::Player(PlayerId(them))]);
    all_pass(&mut state, &registry);
    assert!(state.stack.is_empty());

    let gone = match (stout, grown) {
        (Some(stout), Some(grown)) => {
            match &state.awaiting_action {
                Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseTarget { options, optional, effect: PendingEffect::CardEffect { source_id, .. }, .. } }) => {
                    assert!(*player == PlayerId(them) && *source == spell && *source_id == spell && !*optional);
                    assert!(options.len() == 2 && options.contains(&Target::Object(stout)) && options.contains(&Target::Object(grown)));
                    assert!(!options.contains(&Target::Object(mine)));
                }
                _ => panic!("the engine asks the other player which creature"),
            }
            let named = if how == Tribute::OfTheCreatureWithACounter { grown } else { stout };
            let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(Target::Object(named))) };
            play(&mut state, &registry, &answer);
            std::mem::forget(answer);
            to_the_next_decision(&mut state, &registry);
            Some((named, if named == grown { 3 } else { 6 }))
        }
        (Some(stout), None) => Some((stout, 6)),
        _ => None,
    };
    if let Some((gone, toughness)) = gone {
        expected.is_buried(gone, them);
        expected.a_creature_died = true;
        expected.players[me].life += toughness;
    }
    expected.has_resolved(spell, cast, state.active_player);
    assert!(state.awaiting_action.is_none() && state.stack.is_empty());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    tribute_to_hunger_has_the_other_player_sacrifice_the_creature_they_name_and_gains_its_toughness: tribute_to_hunger((Tribute::OfTheStoutCreature, FIRST));
    tribute_to_hunger_cast_by_the_second_player_has_the_first_sacrifice_the_creature_they_name: tribute_to_hunger((Tribute::OfTheStoutCreature, SECOND));
    tribute_to_hunger_gains_the_toughness_the_creature_had_on_the_battlefield: tribute_to_hunger((Tribute::OfTheCreatureWithACounter, FIRST));
    tribute_to_hunger_has_the_other_player_sacrifice_their_one_creature: tribute_to_hunger((Tribute::OfTheirOneCreature, FIRST));
    tribute_to_hunger_has_a_creature_that_would_regenerate_sacrificed_all_the_same: tribute_to_hunger((Tribute::OfACreatureThatWouldRegenerate, FIRST));
    tribute_to_hunger_gains_nothing_from_a_player_with_no_creature: tribute_to_hunger((Tribute::WithNoCreature, FIRST));
    tribute_to_hunger_is_not_cast_at_its_caster: tribute_to_hunger((Tribute::NotAtItsCaster, FIRST));
}

use crate::cards::isd::{army_of_the_damned::ArmyOfTheDamned, caravan_vigil::CaravanVigil, desperate_ravings::DesperateRavings, forbidden_alchemy::ForbiddenAlchemy};

/// Desperate Ravings, "Draw two cards, then discard a card at random.",
/// cast and resolved by its caster, who has `held` other cards in hand
/// and a library of `cards` cards; the other player has a card in hand
/// and one in their library. The game's random stream stands at `seed`.
///
/// The whole game after is the game before with the top two cards of
/// its caster's library in their hand (CR 121.1), one card of that
/// hand in its owner's graveyard (701.9a), and the spell resolved,
/// above it there (608.2n): nothing else. The card discarded is not
/// one its caster chose (701.9b): it is the one the engine's random
/// stream gives at that seed, which `discards` counts in the hand, the
/// cards drawn first and then those held. Across the rows it is a card
/// held before, the first card drawn and the second, each at some
/// seed. The other player's hand and library are as they were, and no
/// one was asked anything (ruling of 2016-06-08: "You draw two cards
/// and discard one randomly all while Desperate Ravings is resolving.
/// Nothing can happen between the two, and no player may choose to
/// take actions.").
///
/// A caster whose library held one card has drawn it, discarded a card
/// of the hand they then had, and lost the game as the state-based
/// actions were checked, having drawn from a library with no card in it
/// (CR 121.4, 704.5b).
fn desperate_ravings((cards, held, (seed, discards), cast): (usize, usize, (u64, usize), Cast)) {
    let by = cast.by;
    let (mut registry, mut state, card) = board(Box::new(DesperateRavings));
    let library = a_library(&mut state, &mut registry, by, cards);
    a_library(&mut state, &mut registry, 1 - by, 1);
    let mut holds = [None; 2];
    for (k, slot) in holds.iter_mut().enumerate().take(held) {
        *slot = Some(a_card_in(&mut state, &mut registry, by, Zone::Hand, k == 0));
    }
    a_card_in(&mut state, &mut registry, 1 - by, Zone::Hand, true);
    state.rng_state = seed;
    let spell = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);

    if cards >= 2 {
        cast_and_resolve(&mut state, &registry, spell, Vec::new());
    } else {
        // A draw from a library too small ends the game as the
        // state-based actions are checked, before anyone has priority
        // again.
        casts(&mut state, &registry, spell, Vec::new());
        play(&mut state, &registry, &Action::PassPriority);
        play(&mut state, &registry, &Action::PassPriority);
        to_the_next_decision(&mut state, &registry);
        assert!(state.stack.is_empty());
    }

    let drawn = cards.min(2);
    let mut hand = [None; 4];
    for k in 0..drawn {
        expected.takes_the_top_card(by, Zone::Hand);
        hand[k] = library[k];
    }
    hand[drawn..drawn + held].copy_from_slice(&holds[..held]);
    expected.is_buried(hand[discards].expect("a card of that hand"), by);
    expected.has_resolved(spell, cast, state.active_player);
    if cards < 2 {
        expected.players[usize::from(by)].lost = true;
    }
    assert!(state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    desperate_ravings_draws_two_cards_and_at_one_seed_discards_the_card_held_before: desperate_ravings((3, 1, (0, 2), FIRST));
    desperate_ravings_draws_two_cards_and_at_another_seed_discards_the_first_card_drawn: desperate_ravings((3, 1, (1, 0), FIRST));
    desperate_ravings_draws_two_cards_and_at_a_third_seed_discards_the_second_card_drawn: desperate_ravings((3, 1, (5, 1), FIRST));
    desperate_ravings_cast_by_the_second_player_draws_them_two_cards_and_discards_one_of_theirs: desperate_ravings((3, 1, (0, 2), SECOND));
    desperate_ravings_from_an_empty_hand_discards_the_first_card_drawn_at_one_seed: desperate_ravings((3, 0, (0, 0), FIRST));
    desperate_ravings_from_an_empty_hand_discards_the_second_card_drawn_at_another: desperate_ravings((3, 0, (2, 1), FIRST));
    desperate_ravings_with_two_cards_held_discards_the_second_card_drawn_at_one_seed: desperate_ravings((3, 2, (6, 1), FIRST));
    desperate_ravings_with_two_cards_held_discards_the_second_of_them_at_another: desperate_ravings((3, 2, (19, 3), FIRST));
    desperate_ravings_draws_both_cards_of_a_library_of_two: desperate_ravings((2, 1, (1, 0), FIRST));
    desperate_ravings_flashed_back_draws_two_cards_discards_one_and_is_exiled: desperate_ravings((3, 1, (0, 2), FLASHBACK));
    desperate_ravings_with_a_library_of_one_draws_it_discards_it_and_its_caster_has_lost: desperate_ravings((1, 1, (0, 0), FIRST));
}

/// Forbidden Alchemy, "Look at the top four cards of your library. Put
/// one of them into your hand and the rest into your graveyard.", cast
/// and resolved by its caster, whose library is `cards` cards; the other
/// player's is one card.
///
/// As it resolves the engine asks its caster which card, offering the
/// top four of their library in its order and nothing else, or all of
/// it if it is shorter (ruling of 2011-09-22: "If you have fewer than
/// four cards in your library, you'll look at all the cards there and
/// put one into your hand and the rest into your graveyard."). They
/// name the card `named` counts from the top. The whole game after is
/// the game before with that card in their hand, the others of the four
/// in their graveyard in the order the library had them, one of the
/// orders their owner may give them (CR 404.3), a fifth card still the
/// library's, and the spell resolved and above them in the graveyard
/// (608.2n): nothing else. The one card of a library of
/// one goes to hand with nothing asked, and from an empty library
/// nothing is taken and no one has lost: nothing is drawn.
///
/// Answered with the fifth card, which was not looked at, the engine
/// does nothing: the question still stands and the whole game is as it
/// was.
fn forbidden_alchemy((cards, named, cast): (usize, usize, Cast)) {
    use crate::actions::ResolvedChoice;
    use crate::state::{AwaitingAction, ResolutionChoiceKind};
    let by = cast.by;
    let (mut registry, mut state, card) = board(Box::new(ForbiddenAlchemy));
    let mut library = [None; 5];
    for (k, slot) in library.iter_mut().enumerate().take(cards) {
        let plain = if k % 2 == 0 { A_CREATURE_CARD } else { Permanent::Land.card() };
        let id = a_card_of(&mut state, &mut registry, plain, by, Zone::Library);
        if by == 0 {
            state.players[0].library_order.push(id);
        } else {
            state.players[1].library_order.push(id);
        }
        *slot = Some(id);
    }
    a_library(&mut state, &mut registry, 1 - by, 1);
    let spell = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, spell, Vec::new());
    all_pass(&mut state, &registry);
    assert!(state.stack.is_empty());

    let looked = cards.min(4);
    if looked >= 2 {
        match &state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseFromLookedAt { looked_at, .. } }) => {
                assert!(*player == PlayerId(by) && *source == spell && looked_at.len() == looked);
                for (k, id) in looked_at.iter().enumerate() {
                    assert!(library[k] == Some(*id));
                }
            }
            _ => panic!("the engine asks its caster which card"),
        }
        // Nothing has been moved before the answer.
        for id in library.iter().flatten() {
            assert!(state.get_object(*id).expect("still an object").zone == Zone::Library);
        }
        let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenCard(library[named].expect("made")) };
        if named >= looked {
            let before = everything(&state, &registry);
            play(&mut state, &registry, &answer);
            assert!(state.awaiting_action.is_some());
            assert!(the_same(&everything(&state, &registry), &before));
            std::mem::forget(answer);
            std::mem::forget((registry, state));
            return;
        }
        play(&mut state, &registry, &answer);
        std::mem::forget(answer);
        to_the_next_decision(&mut state, &registry);
    }
    for k in 0..looked {
        expected.takes_the_top_card(by, if k == named { Zone::Hand } else { Zone::Graveyard });
    }
    expected.has_resolved(spell, cast, state.active_player);
    assert!(state.awaiting_action.is_none() && state.stack.is_empty());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    forbidden_alchemy_puts_the_card_its_caster_names_into_hand_and_the_other_three_into_the_graveyard: forbidden_alchemy((5, 1, FIRST));
    forbidden_alchemy_cast_by_the_second_player_puts_the_card_they_name_into_their_hand: forbidden_alchemy((5, 2, SECOND));
    forbidden_alchemy_puts_the_top_card_into_hand_if_its_caster_names_it: forbidden_alchemy((5, 0, FIRST));
    forbidden_alchemy_puts_the_fourth_card_into_hand_if_its_caster_names_it: forbidden_alchemy((5, 3, FIRST));
    forbidden_alchemy_takes_the_whole_of_a_library_of_four: forbidden_alchemy((4, 1, FIRST));
    forbidden_alchemy_looks_at_all_three_cards_of_a_library_of_three: forbidden_alchemy((3, 2, FIRST));
    forbidden_alchemy_looks_at_both_cards_of_a_library_of_two: forbidden_alchemy((2, 0, FIRST));
    forbidden_alchemy_puts_the_one_card_of_a_library_of_one_into_hand: forbidden_alchemy((1, 0, FIRST));
    forbidden_alchemy_takes_nothing_from_an_empty_library: forbidden_alchemy((0, 0, FIRST));
    forbidden_alchemy_flashed_back_puts_the_card_named_into_hand_and_is_exiled: forbidden_alchemy((5, 1, FLASHBACK));
    forbidden_alchemy_is_not_answered_with_the_fifth_card: forbidden_alchemy((5, 4, FIRST));
}

/// Army of the Damned, "Create thirteen tapped 2/2 black Zombie
/// creature tokens.", cast and resolved by its caster on a board with a
/// creature of each player's.
///
/// The whole game after is the game before with thirteen new permanents
/// under its caster, who owns them (CR 111.2), each a token, a 2/2
/// black Zombie creature with no keyword, tapped, and come under their
/// control this turn; and the spell resolved: nothing else, the two
/// creatures as they were and no fourteenth token.
fn army_of_the_damned(cast: Cast) {
    let by = cast.by;
    let (mut registry, mut state, card) = board(Box::new(ArmyOfTheDamned));
    a_permanent(&mut state, &mut registry, Permanent::Creature, (0, 0));
    a_permanent(&mut state, &mut registry, Permanent::Creature, (1, 1));
    let spell = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, Vec::new());

    dies::are_new_tokens(&state, &registry, &mut expected, (spell, 13, by), (2, 2), crate::types::Color::Black, "Zombie", &[]);
    for k in 1..=13 {
        expected.of(ObjectId(spell.0 + k)).tapped = true;
    }
    expected.has_resolved(spell, cast, state.active_player);
    assert!(state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    army_of_the_damned_makes_thirteen_tapped_zombies: army_of_the_damned(FIRST);
    army_of_the_damned_cast_by_the_second_player_makes_them_thirteen_tapped_zombies: army_of_the_damned(SECOND);
    army_of_the_damned_flashed_back_makes_thirteen_tapped_zombies_and_is_exiled: army_of_the_damned(FLASHBACK);
}

/// What the caster of a row of [`caravan_vigil`] does with the search.
#[derive(Clone, Copy, PartialEq)]
enum Vigil {
    TakesTheForest,
    TakesTheIsland,
    /// Searches and takes nothing, though basic land cards are there.
    TakesNothing,
    /// Searches a library with no basic land card in it.
    HasNoBasicLand,
}

/// Caravan Vigil, "Search your library for a basic land card, reveal
/// it, put it into your hand, then shuffle." and "Morbid — You may put
/// that card onto the battlefield instead of putting it into your hand
/// if a creature died this turn.", cast and resolved by its caster.
/// Their library is a creature card, a Forest, a land card that is not
/// basic and an Island, or two creature cards and two land cards that
/// are not basic (`HasNoBasicLand`); the other player's is one card. A
/// creature has died this turn if `died` says anything.
///
/// As it resolves the engine asks its caster which card, offering the
/// Forest and the Island and nothing else, and to take none (CR
/// 701.23b: a player searching for a card of a stated quality "isn't
/// required to find" it). With no creature dead, the card they name is
/// in their hand, the other three are their library in whatever order
/// the shuffle has left them (701.24a), and the spell has resolved:
/// nothing else of the game has changed. Taking none, or with no basic
/// land card to offer (nothing is asked then), the library is its four
/// cards, shuffled.
///
/// After a death the engine asks them besides, once the card is named
/// and before it has moved, a yes or a no. A yes puts it onto the
/// battlefield under them, untapped; it has come under their control
/// this turn and is no land played (CR 305.4): their land play is
/// still theirs. A no puts it into their hand (ruling of 2011-09-22:
/// "You can choose to put the basic land card into your hand even if a
/// creature died the turn you cast Caravan Vigil."). Either way the
/// library is shuffled. Naming no card they are asked nothing more.
fn caravan_vigil((how, died, cast): (Vigil, Option<bool>, Cast)) {
    use crate::actions::ResolvedChoice;
    use crate::state::{AwaitingAction, PendingEffect, ResolutionChoiceKind};
    use sacrifices::{in_the_library, InLibrary};
    let by = cast.by;
    let (mut registry, mut state, card) = board(Box::new(CaravanVigil));
    let kinds = if how == Vigil::HasNoBasicLand {
        [InLibrary::ACreatureCard, InLibrary::ALandThatIsNotBasic, InLibrary::ACreatureCard, InLibrary::ALandThatIsNotBasic]
    } else {
        [InLibrary::ACreatureCard, InLibrary::AForest, InLibrary::ALandThatIsNotBasic, InLibrary::AnIsland]
    };
    let mut library = [ObjectId(0); 4];
    for (slot, what) in library.iter_mut().zip(kinds) {
        *slot = in_the_library(&mut state, &mut registry, by, what);
    }
    let (forest, island) = (library[1], library[3]);
    a_library(&mut state, &mut registry, 1 - by, 1);
    state.creature_died_this_turn = died.is_some();
    let spell = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, spell, Vec::new());
    all_pass(&mut state, &registry);
    assert!(state.stack.is_empty());

    let mut found = None;
    if how != Vigil::HasNoBasicLand {
        match &state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseTarget { options, optional, effect: PendingEffect::CardEffect { source_id, .. }, .. } }) => {
                assert!(*player == PlayerId(by) && *source == spell && *source_id == spell && *optional);
                assert!(options.len() == 2 && options.contains(&Target::Object(forest)) && options.contains(&Target::Object(island)));
            }
            _ => panic!("the engine asks its caster which basic land card"),
        }
        found = match how {
            Vigil::TakesTheForest => Some(forest),
            Vigil::TakesTheIsland => Some(island),
            _ => None,
        };
        let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(found.map(Target::Object)) };
        play(&mut state, &registry, &answer);
        std::mem::forget(answer);
        to_the_next_decision(&mut state, &registry);
    }
    if let (Some(found), Some(yes)) = (found, died) {
        match &state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::YesNo { source_card, .. } }) => {
                assert!(*player == PlayerId(by) && *source == spell && *source_card == spell);
            }
            _ => panic!("the engine asks its caster whether onto the battlefield"),
        }
        // The card has not moved before the answer, and nothing is
        // shuffled yet.
        assert!(state.get_object(found).expect("still an object").zone == Zone::Library);
        assert!(state.players[usize::from(by)].library_order == library);
        let answer = Action::ResolveChoice { choice: ResolvedChoice::YesNoDecision(yes) };
        play(&mut state, &registry, &answer);
        std::mem::forget(answer);
        to_the_next_decision(&mut state, &registry);
    }
    match found {
        Some(found) => {
            if died == Some(true) {
                let seen = expected.of(found);
                (seen.zone, seen.sick) = (Zone::Battlefield, true);
            } else {
                expected.of(found).zone = Zone::Hand;
            }
            let mut left = [spell; 3];
            let mut n = 0;
            for id in library {
                if id != found {
                    left[n] = id;
                    n += 1;
                }
            }
            assert!(n == 3);
            expected.players[usize::from(by)].library[3] = None;
            dies::is_shuffled(&mut state, &mut expected, by, &left);
        }
        None => dies::is_shuffled(&mut state, &mut expected, by, &library),
    }
    expected.has_resolved(spell, cast, state.active_player);
    assert!(state.awaiting_action.is_none() && state.stack.is_empty());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    caravan_vigil_puts_the_forest_its_caster_names_into_hand_and_shuffles: caravan_vigil((Vigil::TakesTheForest, None, FIRST));
    caravan_vigil_cast_by_the_second_player_puts_the_forest_they_name_into_their_hand: caravan_vigil((Vigil::TakesTheForest, None, SECOND));
    caravan_vigil_puts_the_island_its_caster_names_into_hand: caravan_vigil((Vigil::TakesTheIsland, None, FIRST));
    caravan_vigil_finds_nothing_if_its_caster_names_no_card_and_shuffles: caravan_vigil((Vigil::TakesNothing, None, FIRST));
    caravan_vigil_with_no_basic_land_card_in_the_library_asks_nothing_and_shuffles: caravan_vigil((Vigil::HasNoBasicLand, None, FIRST));
    caravan_vigil_after_a_death_puts_the_forest_onto_the_battlefield_if_its_caster_says_so: caravan_vigil((Vigil::TakesTheForest, Some(true), FIRST));
    caravan_vigil_after_a_death_puts_the_island_onto_the_battlefield_if_its_caster_says_so: caravan_vigil((Vigil::TakesTheIsland, Some(true), FIRST));
    caravan_vigil_after_a_death_cast_by_the_second_player_puts_the_forest_onto_the_battlefield_under_them: caravan_vigil((Vigil::TakesTheForest, Some(true), SECOND));
    caravan_vigil_after_a_death_puts_the_forest_into_hand_if_its_caster_says_no: caravan_vigil((Vigil::TakesTheForest, Some(false), FIRST));
    caravan_vigil_after_a_death_finds_nothing_if_its_caster_names_no_card: caravan_vigil((Vigil::TakesNothing, Some(true), FIRST));
    caravan_vigil_after_a_death_with_no_basic_land_card_in_the_library_asks_nothing: caravan_vigil((Vigil::HasNoBasicLand, Some(true), FIRST));
}

use crate::cards::isd::{divine_reckoning::DivineReckoning, memorys_journey::MemorysJourney};

/// How a row of [`memorys_journey`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Journey {
    /// Aimed at the other player, with so many of the four cards of
    /// their graveyard named, the oldest first.
    Cards(usize),
    /// Aimed at its caster, with the oldest and the newest of the four
    /// cards of their own graveyard named.
    AtItsCaster,
    /// Three cards named, the second a Think Twice its owner casts from
    /// their graveyard in response.
    OneFlashedBackInResponse,
    NotACardOfTheOtherGraveyard,
    NotFourCards,
    NotTheSameCardTwice,
    NotAtACreature,
}

/// Memory's Journey, "Target player shuffles up to three target cards
/// from their graveyard into their library.", cast by its caster at a
/// player whose graveyard is four cards and whose library is two; the
/// other player has a card in each.
///
/// The cast names the player, and the engine then asks its caster
/// which cards, nothing yet paid and the card where it was (CR 601.2c):
/// it offers the four cards of that player's graveyard and nothing
/// else, none to three of them (ruling of 2011-09-22: "You don't have
/// to target any cards when you cast Memory's Journey, but you must
/// target a player."). Flashed back at its caster it is not one of the
/// four (ruling of 2011-09-22: "it won't be in the graveyard when you
/// choose targets. It can't target itself."). The cast goes on from the
/// answer. The whole game after it resolves is the game before with the
/// cards named in that player's library, the cards left in the
/// graveyard in the order they were, the library shuffled
/// ([`dies::is_shuffled`]), and the spell resolved: nothing else. With
/// no card named the library is shuffled all the same (701.24d).
///
/// A card named that has left the graveyard by then is left where it is
/// and the others are shuffled in (CR 608.2b; ruling of 2011-09-22:
/// "Any of the targeted cards that are illegal targets by the time
/// Memory's Journey resolves aren't shuffled into their owner's
/// library."): a Think Twice its owner flashed back in response has
/// drawn them a card and is in exile.
///
/// Answered with a card of the other graveyard, with four cards or with
/// one card twice (CR 115.3), the engine makes no cast of it (734.1):
/// nothing is asked any more, nothing is on the stack, and the whole
/// game is as it was before the cast was begun, the card where it was
/// and the mana in its caster's pool. It is not cast at a creature.
fn memorys_journey((how, cast): (Journey, Cast)) {
    use crate::actions::ResolvedChoice;
    use crate::state::{AwaitingAction, ResolutionChoiceKind};
    let by = cast.by;
    let at = if how == Journey::AtItsCaster { by } else { 1 - by };
    let (mut registry, mut state, card) = board(Box::new(MemorysJourney));
    let twice = registry.the_card(Box::new(crate::cards::isd::think_twice::ThinkTwice));
    let library = a_library(&mut state, &mut registry, at, 2);
    a_library(&mut state, &mut registry, 1 - at, 1);
    let mut buried = [ObjectId(0); 4];
    for (k, slot) in buried.iter_mut().enumerate() {
        *slot = if k == 1 && how == Journey::OneFlashedBackInResponse {
            let id = state.create_card(twice, PlayerId(at), Zone::Graveyard, &registry);
            if at == 0 {
                state.players[0].graveyard_order.push(id);
            } else {
                state.players[1].graveyard_order.push(id);
            }
            id
        } else {
            a_card_in(&mut state, &mut registry, at, Zone::Graveyard, k % 2 == 0)
        };
    }
    let other = a_card_in(&mut state, &mut registry, 1 - at, Zone::Graveyard, true);
    let creature = a_permanent(&mut state, &mut registry, Permanent::Creature, (1 - by, 1 - by));
    let spell = a_spell(&mut state, &registry, card, cast);
    if how == Journey::OneFlashedBackInResponse {
        mana_for_symbols(&mut state, PlayerId(at), oracle::flashback_cost("Think Twice"));
    }
    let mut expected = everything(&state, &registry);

    if how == Journey::NotAtACreature {
        cast_is_refused(&mut state, &registry, spell, vec![Target::Object(creature)]);
        std::mem::forget((registry, state));
        return;
    }
    let action = the_cast(&state, &registry, spell, vec![Target::Player(PlayerId(at))]);
    play(&mut state, &registry, &action);
    std::mem::forget(action);
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTargetSet { options, min, max, source_id, fixed, .. }, .. }) => {
            assert!(*player == PlayerId(by) && *source_id == spell && *min == 0 && *max == 3);
            assert!(fixed.len() == 1 && fixed[0] == Target::Player(PlayerId(at)));
            assert!(options.len() == 4);
            for id in buried {
                assert!(options.contains(&Target::Object(id)));
            }
        }
        _ => panic!("the engine asks its caster which cards"),
    }
    assert!(state.stack.is_empty() && state.players[usize::from(by)].mana_pool.total() > 0);

    let all = [Target::Object(buried[0]), Target::Object(buried[1]), Target::Object(buried[2]), Target::Object(buried[3])];
    let named = match how {
        Journey::Cards(n) => all[..n].to_vec(),
        Journey::AtItsCaster => vec![Target::Object(buried[0]), Target::Object(buried[3])],
        Journey::OneFlashedBackInResponse => all[..3].to_vec(),
        Journey::NotACardOfTheOtherGraveyard => vec![Target::Object(buried[0]), Target::Object(other)],
        Journey::NotFourCards => all.to_vec(),
        Journey::NotTheSameCardTwice | Journey::NotAtACreature => vec![Target::Object(buried[0]), Target::Object(buried[0])],
    };
    std::mem::forget(all);
    let mut taken = [None; 3];
    for (slot, target) in taken.iter_mut().zip(&named) {
        if let Target::Object(id) = target {
            *slot = Some(*id);
        }
    }
    let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTargetSet(named) };
    if matches!(how, Journey::NotACardOfTheOtherGraveyard | Journey::NotFourCards | Journey::NotTheSameCardTwice) {
        play(&mut state, &registry, &answer);
        assert!(state.stack.is_empty() && state.awaiting_action.is_none());
        assert!(the_same(&everything(&state, &registry), &expected));
        std::mem::forget(answer);
        std::mem::forget((registry, state));
        return;
    }
    play(&mut state, &registry, &answer);
    std::mem::forget(answer);
    assert!(state.stack.len() == 1 && state.stack[0].as_spell() == Some(spell) && state.awaiting_action.is_none());
    assert!(state.players[usize::from(by)].mana_pool.total() == 0 && state.priority_player == Some(PlayerId(by)));

    let mut drawn = 0;
    if how == Journey::OneFlashedBackInResponse {
        play(&mut state, &registry, &Action::PassPriority);
        assert!(state.priority_player == Some(PlayerId(at)));
        casts(&mut state, &registry, buried[1], Vec::new());
        all_pass(&mut state, &registry);
        // Think Twice has resolved and the first spell is still on the
        // stack.
        assert!(state.stack.len() == 1 && state.stack[0].as_spell() == Some(spell));
        expected.takes_the_top_card(at, Zone::Hand);
        expected.goes_to(buried[1], Zone::Exile);
        expected.leaves_the_graveyard(buried[1], at);
        expected.players[usize::from(at)].mana = 0;
        taken[1] = None;
        drawn = 1;
    }
    all_pass(&mut state, &registry);
    assert!(state.stack.is_empty());

    // The library as it stood before the shuffle: what was left of it,
    // and under it the cards named, in the order they were named.
    let mut order = [ObjectId(0); 6];
    let mut n = 0;
    for id in library.iter().flatten().skip(drawn) {
        order[n] = *id;
        n += 1;
    }
    for id in taken.iter().flatten() {
        expected.goes_to(*id, Zone::Library);
        expected.leaves_the_graveyard(*id, at);
        order[n] = *id;
        n += 1;
    }
    dies::is_shuffled(&mut state, &mut expected, at, &order[..n]);
    expected.has_resolved(spell, cast, state.active_player);
    assert!(state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    memorys_journey_shuffles_the_three_cards_named_from_the_other_players_graveyard_into_their_library: memorys_journey((Journey::Cards(3), FIRST));
    memorys_journey_cast_by_the_second_player_shuffles_three_cards_of_the_first_players_graveyard_into_their_library: memorys_journey((Journey::Cards(3), SECOND));
    memorys_journey_shuffles_the_two_cards_named_into_the_library: memorys_journey((Journey::Cards(2), FIRST));
    memorys_journey_shuffles_the_one_card_named_into_the_library: memorys_journey((Journey::Cards(1), FIRST));
    memorys_journey_with_no_card_named_shuffles_the_library_all_the_same: memorys_journey((Journey::Cards(0), FIRST));
    memorys_journey_aimed_at_its_caster_shuffles_cards_of_their_own_graveyard_into_their_library: memorys_journey((Journey::AtItsCaster, FIRST));
    memorys_journey_flashed_back_shuffles_three_cards_into_the_library_and_is_exiled: memorys_journey((Journey::Cards(3), FLASHBACK));
    memorys_journey_flashed_back_at_its_caster_is_offered_the_other_cards_of_their_graveyard_and_not_itself: memorys_journey((Journey::AtItsCaster, FLASHBACK));
    memorys_journey_leaves_out_a_card_its_owner_flashed_back_in_response: memorys_journey((Journey::OneFlashedBackInResponse, FIRST));
    memorys_journey_does_not_take_a_card_of_the_other_graveyard: memorys_journey((Journey::NotACardOfTheOtherGraveyard, FIRST));
    memorys_journey_does_not_take_four_cards: memorys_journey((Journey::NotFourCards, FIRST));
    memorys_journey_does_not_take_the_same_card_twice: memorys_journey((Journey::NotTheSameCardTwice, FIRST));
    memorys_journey_is_not_cast_at_a_creature: memorys_journey((Journey::NotAtACreature, FIRST));
}

/// How a row of [`divine_reckoning`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Reckoning {
    /// Each player asked names a creature they control.
    Named,
    /// The same, and the caster's creature that is not kept has a
    /// regeneration shield.
    ARestThatRegenerates,
    /// The first player asked names a creature of the other player's.
    NotTheOtherPlayersCreature,
}

/// Divine Reckoning, "Each player chooses a creature they control.
/// Destroy the rest.", cast and resolved by its caster, who controls
/// `mine` creatures and an enchantment; the other player controls
/// `theirs` creatures and an artifact.
///
/// As it resolves the engine asks each player who controls two
/// creatures or more which one, the player whose turn it is first
/// (ruling of 2011-09-22: "Starting with the player whose turn it is,
/// each player chooses a creature in turn order."), offering the
/// creatures that player controls and nothing else; `keeps` counts the
/// one each names. Nothing is destroyed before the last answer. A
/// player with one creature keeps it with nothing asked, and one with
/// none is asked nothing. The whole game after is the game before with
/// every creature not kept in its owner's graveyard, destroyed (CR
/// 701.8a), two of one player's in the order the engine gives them,
/// one of the orders their owner may (404.3); and the spell resolved:
/// nothing else, the enchantment and the artifact where they were.
///
/// A creature of the rest with a regeneration shield is not destroyed:
/// the shield is spent and it is tapped (CR 701.19a). Answered with a
/// creature the player asked does not control, the engine does
/// nothing: the question still stands and the whole game is as it was.
fn divine_reckoning(((mine, theirs), keeps, how, cast): ((usize, usize), (usize, usize), Reckoning, Cast)) {
    use crate::actions::ResolvedChoice;
    use crate::state::{AwaitingAction, PendingEffect, ResolutionChoiceKind};
    let by = cast.by;
    let (mut registry, mut state, card) = board(Box::new(DivineReckoning));
    let mut creatures = [[None; 3]; 2];
    for (slot, kind) in creatures[0].iter_mut().zip([Permanent::Creature, Permanent::Stout, Permanent::Monstrous]).take(mine) {
        *slot = Some(a_permanent(&mut state, &mut registry, kind, (by, by)));
    }
    for (slot, kind) in creatures[1].iter_mut().zip([Permanent::Stout, Permanent::Creature, Permanent::Monstrous]).take(theirs) {
        *slot = Some(a_permanent(&mut state, &mut registry, kind, (1 - by, 1 - by)));
    }
    a_permanent(&mut state, &mut registry, Permanent::Enchantment, (by, by));
    a_permanent(&mut state, &mut registry, Permanent::Artifact, (1 - by, 1 - by));
    let shielded = if how == Reckoning::ARestThatRegenerates { creatures[0][1 - keeps.0] } else { None };
    if let Some(shielded) = shielded {
        state.add_regeneration_shield(shielded);
    }
    let spell = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, spell, Vec::new());
    all_pass(&mut state, &registry);
    assert!(state.stack.is_empty());

    for (side, (count, keep)) in [(mine, keeps.0), (theirs, keeps.1)].into_iter().enumerate() {
        if count < 2 {
            continue;
        }
        let asked = if side == 0 { by } else { 1 - by };
        match &state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseTarget { options, optional, effect: PendingEffect::CardEffect { source_id, .. }, .. } }) => {
                assert!(*player == PlayerId(asked) && *source == spell && *source_id == spell && !*optional);
                assert!(options.len() == count);
                for id in creatures[side].iter().flatten() {
                    assert!(options.contains(&Target::Object(*id)));
                }
            }
            _ => panic!("the engine asks that player which creature"),
        }
        // Nothing is destroyed before the last answer.
        for id in creatures.iter().flatten().flatten() {
            assert!(state.get_object(*id).expect("still an object").zone == Zone::Battlefield);
        }
        if how == Reckoning::NotTheOtherPlayersCreature {
            let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(Target::Object(creatures[1 - side][0].expect("made")))) };
            let before = everything(&state, &registry);
            play(&mut state, &registry, &answer);
            assert!(state.awaiting_action.is_some());
            assert!(the_same(&everything(&state, &registry), &before));
            std::mem::forget(answer);
            std::mem::forget((registry, state));
            return;
        }
        let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(Target::Object(creatures[side][keep].expect("made")))) };
        play(&mut state, &registry, &answer);
        std::mem::forget(answer);
        to_the_next_decision(&mut state, &registry);
    }

    for (side, keep) in [keeps.0, keeps.1].into_iter().enumerate() {
        let owner = if side == 0 { by } else { 1 - by };
        for (k, id) in creatures[side].iter().enumerate() {
            let Some(id) = *id else { continue };
            if k == keep {
                continue;
            }
            if Some(id) == shielded {
                let seen = expected.of(id);
                (seen.tapped, seen.shields) = (true, 0);
            } else {
                expected.is_buried(id, owner);
                expected.a_creature_died = true;
            }
        }
    }
    expected.has_resolved(spell, cast, state.active_player);
    assert!(state.awaiting_action.is_none() && state.stack.is_empty());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    divine_reckoning_destroys_each_creature_but_the_one_each_player_names: divine_reckoning(((2, 2), (1, 0), Reckoning::Named, FIRST));
    divine_reckoning_cast_by_the_second_player_asks_them_first_and_destroys_the_rest: divine_reckoning(((2, 2), (0, 1), Reckoning::Named, SECOND));
    divine_reckoning_spares_the_other_creature_of_each_player_if_they_name_it: divine_reckoning(((2, 2), (0, 1), Reckoning::Named, FIRST));
    divine_reckoning_destroys_both_other_creatures_of_a_player_with_three: divine_reckoning(((1, 3), (0, 1), Reckoning::Named, FIRST));
    divine_reckoning_spares_a_players_one_creature_with_nothing_asked_of_them: divine_reckoning(((2, 1), (1, 0), Reckoning::Named, FIRST));
    divine_reckoning_with_one_creature_each_destroys_nothing_and_asks_nothing: divine_reckoning(((1, 1), (0, 0), Reckoning::Named, FIRST));
    divine_reckoning_destroys_the_rest_of_the_other_player_when_its_caster_has_no_creature: divine_reckoning(((0, 2), (0, 1), Reckoning::Named, FIRST));
    divine_reckoning_destroys_the_rest_of_its_caster_when_the_other_player_has_no_creature: divine_reckoning(((2, 0), (1, 0), Reckoning::Named, FIRST));
    divine_reckoning_with_no_creature_on_the_battlefield_destroys_nothing: divine_reckoning(((0, 0), (0, 0), Reckoning::Named, FIRST));
    divine_reckoning_does_not_destroy_a_creature_of_the_rest_that_regenerates: divine_reckoning(((2, 2), (1, 0), Reckoning::ARestThatRegenerates, FIRST));
    divine_reckoning_flashed_back_destroys_the_rest_and_is_exiled: divine_reckoning(((2, 2), (1, 0), Reckoning::Named, FLASHBACK));
    divine_reckoning_does_not_take_the_other_players_creature_for_an_answer: divine_reckoning(((2, 2), (0, 0), Reckoning::NotTheOtherPlayersCreature, FIRST));
}

use crate::cards::isd::{creeping_renaissance::CreepingRenaissance, ghoulcallers_chant::GhoulcallersChant};

/// Creeping Renaissance, "Choose a permanent type. Return all cards of
/// the chosen type from your graveyard to your hand.", cast and
/// resolved by its caster, whose graveyard is a creature card, an
/// artifact card, a land card, a sorcery card and a second creature
/// card; the other player's is a creature card.
///
/// As it resolves the engine asks its caster which type, offering the
/// six permanent types and nothing else (CR 110.4: "artifact, battle,
/// creature, enchantment, land, and planeswalker"), and they choose the
/// one `kind` names by the place the engine lists it at. The whole game
/// after is the game before with every card of that type of their
/// graveyard in their hand, the cards left there in the order they
/// were, and the spell resolved, above them (608.2n): nothing else,
/// and the other player's creature card where it was. A type no card
/// of the graveyard has returns nothing. A seventh answer is none: the
/// question still stands and the whole game is as it was.
fn creeping_renaissance(((index, kind), cast): ((usize, &str), Cast)) {
    use crate::actions::ResolvedChoice;
    use crate::state::{AwaitingAction, ResolutionChoiceKind};
    let by = cast.by;
    let (mut registry, mut state, card) = board(Box::new(CreepingRenaissance));
    let cards = [Permanent::Creature.card(), Permanent::Artifact.card(), Permanent::Land.card(), A_SORCERY_CARD, Permanent::Stout.card()];
    let is = ["Creature", "Artifact", "Land", "Sorcery", "Creature"];
    let mut buried = [ObjectId(0); 5];
    for (slot, plain) in buried.iter_mut().zip(cards) {
        let id = a_card_of(&mut state, &mut registry, plain, by, Zone::Graveyard);
        if by == 0 {
            state.players[0].graveyard_order.push(id);
        } else {
            state.players[1].graveyard_order.push(id);
        }
        *slot = id;
    }
    a_card_in(&mut state, &mut registry, 1 - by, Zone::Graveyard, true);
    let spell = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, spell, Vec::new());
    all_pass(&mut state, &registry);
    assert!(state.stack.is_empty());

    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseCardType { options, controller, .. } }) => {
            assert!(*player == PlayerId(by) && *source == spell && *controller == PlayerId(by));
            assert!(options.len() == 6);
            for of in ["Artifact", "Battle", "Creature", "Enchantment", "Land", "Planeswalker"] {
                assert!(options.iter().any(|o| o == of));
            }
            assert!(index == 6 || options[index] == kind);
        }
        _ => panic!("the engine asks its caster which type"),
    }
    let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenIndex(index, String::from(kind)) };
    if index == 6 {
        let before = everything(&state, &registry);
        play(&mut state, &registry, &answer);
        assert!(state.awaiting_action.is_some());
        assert!(the_same(&everything(&state, &registry), &before));
        std::mem::forget(answer);
        std::mem::forget((registry, state));
        return;
    }
    play(&mut state, &registry, &answer);
    std::mem::forget(answer);
    to_the_next_decision(&mut state, &registry);

    for (id, is) in buried.iter().zip(is) {
        if is == kind {
            expected.of(*id).zone = Zone::Hand;
            expected.leaves_the_graveyard(*id, by);
        }
    }
    expected.has_resolved(spell, cast, state.active_player);
    assert!(state.awaiting_action.is_none() && state.stack.is_empty());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    creeping_renaissance_returns_both_creature_cards_of_its_casters_graveyard: creeping_renaissance(((0, "Creature"), FIRST));
    creeping_renaissance_cast_by_the_second_player_returns_their_creature_cards: creeping_renaissance(((0, "Creature"), SECOND));
    creeping_renaissance_returns_the_artifact_card: creeping_renaissance(((1, "Artifact"), FIRST));
    creeping_renaissance_returns_the_land_card: creeping_renaissance(((3, "Land"), FIRST));
    creeping_renaissance_returns_nothing_for_enchantment_with_no_enchantment_card_there: creeping_renaissance(((2, "Enchantment"), FIRST));
    creeping_renaissance_returns_nothing_for_planeswalker_with_no_planeswalker_card_there: creeping_renaissance(((4, "Planeswalker"), FIRST));
    creeping_renaissance_returns_nothing_for_battle: creeping_renaissance(((5, "Battle"), FIRST));
    creeping_renaissance_flashed_back_returns_the_creature_cards_and_is_exiled: creeping_renaissance(((0, "Creature"), FLASHBACK));
    creeping_renaissance_is_not_answered_with_a_seventh_type: creeping_renaissance(((6, "Sorcery"), FIRST));
}

/// How a row of [`ghoulcallers_chant`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Chant {
    /// Aimed at the creature card that is no Zombie.
    TheCreatureCard,
    /// Aimed at one Zombie card, a creature card too.
    OneZombieCard,
    TwoZombieCards,
    /// At both Zombie cards, the first of which the other player
    /// shuffles into its owner's library in response (Memory's Journey).
    OneShuffledAwayInResponse,
    /// The graveyard holds one Zombie card only.
    WithOneZombieCard,
    NotACreatureCardAndAZombieCard,
    NotTheSorceryCard,
    NotTheOtherPlayersZombieCard,
    NotTheSameZombieCardTwice,
    NotNoCard,
    /// The graveyard holds the sorcery card alone.
    NotWithNoCreatureCard,
}

/// Ghoulcaller's Chant, "Choose one —", "• Return target creature card
/// from your graveyard to your hand." and "• Return two target Zombie
/// cards from your graveyard to your hand.", cast by its caster, whose
/// graveyard is a creature card, two Zombie creature cards and a
/// sorcery card; the other player's is a Zombie creature card.
///
/// The engine asks its caster for the targets as the cast is begun,
/// nothing yet paid (CR 601.2b, 601.2c): one card or two of the three
/// creature cards of their own graveyard, and the number is the mode
/// (700.2a), one creature card or the two Zombie cards. The cast goes
/// on from the answer. The whole game after it resolves is the game
/// before with the cards named in their owner's hand, the others left
/// in the graveyard in the order they were, and the spell resolved:
/// nothing else. With one Zombie card in the graveyard only one card
/// may be named, and with no creature card there it is not cast at
/// all.
///
/// Of two Zombie cards, one shuffled into its owner's library in
/// response is left there and the other is returned (CR 608.2b).
///
/// An answer of the creature card with a Zombie card, of the sorcery
/// card, of the other player's Zombie card, of one Zombie card twice
/// (CR 115.3) or of no card undoes the cast (734.1): nothing is on the
/// stack, nothing is asked and the whole game is as it was before.
fn ghoulcallers_chant((how, cast): (Chant, Cast)) {
    use crate::actions::ResolvedChoice;
    use crate::state::{AwaitingAction, ResolutionChoiceKind};
    let by = cast.by;
    let (mut registry, mut state, card) = board(Box::new(GhoulcallersChant));
    let journey = registry.the_card(Box::new(crate::cards::isd::memorys_journey::MemorysJourney));
    let library = a_library(&mut state, &mut registry, by, 1);
    a_library(&mut state, &mut registry, 1 - by, 1);
    let kinds: &[Option<Permanent>] = match how {
        Chant::NotWithNoCreatureCard => &[None],
        Chant::WithOneZombieCard => &[Some(Permanent::Creature), Some(Permanent::Zombie), None],
        _ => &[Some(Permanent::Creature), Some(Permanent::Zombie), Some(Permanent::Zombie), None],
    };
    let mut buried = [None; 4];
    for (slot, kind) in buried.iter_mut().zip(kinds) {
        let plain = match kind {
            Some(kind) => kind.card(),
            None => A_SORCERY_CARD,
        };
        let id = a_card_of(&mut state, &mut registry, plain, by, Zone::Graveyard);
        if by == 0 {
            state.players[0].graveyard_order.push(id);
        } else {
            state.players[1].graveyard_order.push(id);
        }
        *slot = Some(id);
    }
    let theirs = a_card_of(&mut state, &mut registry, Permanent::Zombie.card(), 1 - by, Zone::Graveyard);
    if by == 0 {
        state.players[1].graveyard_order.push(theirs);
    } else {
        state.players[0].graveyard_order.push(theirs);
    }
    let spell = a_spell(&mut state, &registry, card, cast);
    let response = if how == Chant::OneShuffledAwayInResponse { Some(holds(&mut state, &registry, journey, PlayerId(1 - by))) } else { None };
    let mut expected = everything(&state, &registry);

    if how == Chant::NotWithNoCreatureCard {
        cast_is_refused(&mut state, &registry, spell, Vec::new());
        std::mem::forget((registry, state));
        return;
    }
    let creature = buried[0].expect("made");
    let zombie = buried[1].expect("made");
    let (second, sorcery) = if how == Chant::WithOneZombieCard { (None, buried[2].expect("made")) } else { (buried[2], buried[3].expect("made")) };

    let action = the_cast(&state, &registry, spell, Vec::new());
    play(&mut state, &registry, &action);
    std::mem::forget(action);
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTargetSet { options, min, max, source_id, fixed, by_count, .. }, .. }) => {
            assert!(*player == PlayerId(by) && *source_id == spell && fixed.is_empty());
            assert!(*min == 1 && *max == if second.is_some() { 2 } else { 1 });
            assert!(options.len() == if second.is_some() { 3 } else { 2 });
            assert!(options.contains(&Target::Object(creature)) && options.contains(&Target::Object(zombie)));
            assert!(!options.contains(&Target::Object(sorcery)) && !options.contains(&Target::Object(theirs)));
            // One names a creature card, two name Zombie cards.
            for (count, of) in by_count {
                if *count == 1 {
                    assert!(of.len() == options.len());
                } else {
                    let second = second.expect("two Zombie cards");
                    assert!(*count == 2 && of.len() == 2 && of.contains(&Target::Object(zombie)) && of.contains(&Target::Object(second)));
                }
            }
            assert!(by_count.len() == if second.is_some() { 2 } else { 1 });
        }
        _ => panic!("the engine asks its caster for the targets"),
    }
    assert!(state.stack.is_empty() && state.players[usize::from(by)].mana_pool.total() > 0);

    let two = second.unwrap_or(zombie);
    let named = match how {
        Chant::TheCreatureCard => vec![Target::Object(creature)],
        Chant::OneZombieCard | Chant::WithOneZombieCard => vec![Target::Object(zombie)],
        Chant::TwoZombieCards | Chant::OneShuffledAwayInResponse => vec![Target::Object(zombie), Target::Object(two)],
        Chant::NotACreatureCardAndAZombieCard => vec![Target::Object(creature), Target::Object(zombie)],
        Chant::NotTheSorceryCard => vec![Target::Object(sorcery)],
        Chant::NotTheOtherPlayersZombieCard => vec![Target::Object(theirs)],
        Chant::NotTheSameZombieCardTwice => vec![Target::Object(zombie), Target::Object(zombie)],
        Chant::NotNoCard | Chant::NotWithNoCreatureCard => Vec::new(),
    };
    let mut taken = [None; 2];
    for (slot, target) in taken.iter_mut().zip(&named) {
        if let Target::Object(id) = target {
            *slot = Some(*id);
        }
    }
    let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTargetSet(named) };
    if matches!(how, Chant::NotACreatureCardAndAZombieCard | Chant::NotTheSorceryCard | Chant::NotTheOtherPlayersZombieCard | Chant::NotTheSameZombieCardTwice | Chant::NotNoCard) {
        play(&mut state, &registry, &answer);
        assert!(state.stack.is_empty() && state.awaiting_action.is_none());
        assert!(the_same(&everything(&state, &registry), &expected));
        std::mem::forget(answer);
        std::mem::forget((registry, state));
        return;
    }
    play(&mut state, &registry, &answer);
    std::mem::forget(answer);
    assert!(state.stack.len() == 1 && state.stack[0].as_spell() == Some(spell) && state.awaiting_action.is_none());
    assert!(state.players[usize::from(by)].mana_pool.total() == 0 && state.priority_player == Some(PlayerId(by)));

    if let Some(response) = response {
        // The other player shuffles the first Zombie card into its
        // owner's library with Memory's Journey, cast at that owner.
        play(&mut state, &registry, &Action::PassPriority);
        assert!(state.priority_player == Some(PlayerId(1 - by)));
        let action = the_cast(&state, &registry, response, vec![Target::Player(PlayerId(by))]);
        play(&mut state, &registry, &action);
        std::mem::forget(action);
        let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTargetSet(vec![Target::Object(zombie)]) };
        play(&mut state, &registry, &answer);
        std::mem::forget(answer);
        assert!(state.stack.len() == 2 && state.stack[1].as_spell() == Some(response));
        all_pass(&mut state, &registry);
        assert!(state.stack.len() == 1 && state.stack[0].as_spell() == Some(spell));
        expected.goes_to(zombie, Zone::Library);
        expected.leaves_the_graveyard(zombie, by);
        dies::is_shuffled(&mut state, &mut expected, by, &[library[0].expect("made"), zombie]);
        expected.players[usize::from(1 - by)].mana = 0;
        expected.is_buried(response, 1 - by);
        taken[0] = None;
    }
    all_pass(&mut state, &registry);
    assert!(state.stack.is_empty());

    for id in taken.iter().flatten() {
        expected.of(*id).zone = Zone::Hand;
        expected.leaves_the_graveyard(*id, by);
    }
    expected.has_resolved(spell, cast, state.active_player);
    assert!(state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    ghoulcallers_chant_returns_the_creature_card_named_from_its_casters_graveyard: ghoulcallers_chant((Chant::TheCreatureCard, FIRST));
    ghoulcallers_chant_cast_by_the_second_player_returns_the_creature_card_they_name: ghoulcallers_chant((Chant::TheCreatureCard, SECOND));
    ghoulcallers_chant_returns_one_zombie_card_as_a_creature_card: ghoulcallers_chant((Chant::OneZombieCard, FIRST));
    ghoulcallers_chant_returns_the_two_zombie_cards_named: ghoulcallers_chant((Chant::TwoZombieCards, FIRST));
    ghoulcallers_chant_cast_by_the_second_player_returns_their_two_zombie_cards: ghoulcallers_chant((Chant::TwoZombieCards, SECOND));
    ghoulcallers_chant_returns_the_other_zombie_card_when_one_is_shuffled_away_in_response: ghoulcallers_chant((Chant::OneShuffledAwayInResponse, FIRST));
    ghoulcallers_chant_with_one_zombie_card_in_the_graveyard_names_one_card_only: ghoulcallers_chant((Chant::WithOneZombieCard, FIRST));
    ghoulcallers_chant_does_not_take_a_creature_card_and_a_zombie_card: ghoulcallers_chant((Chant::NotACreatureCardAndAZombieCard, FIRST));
    ghoulcallers_chant_does_not_take_the_sorcery_card: ghoulcallers_chant((Chant::NotTheSorceryCard, FIRST));
    ghoulcallers_chant_does_not_take_the_other_players_zombie_card: ghoulcallers_chant((Chant::NotTheOtherPlayersZombieCard, FIRST));
    ghoulcallers_chant_does_not_take_the_same_zombie_card_twice: ghoulcallers_chant((Chant::NotTheSameZombieCardTwice, FIRST));
    ghoulcallers_chant_does_not_take_no_card: ghoulcallers_chant((Chant::NotNoCard, FIRST));
    ghoulcallers_chant_is_not_cast_with_no_creature_card_in_its_casters_graveyard: ghoulcallers_chant((Chant::NotWithNoCreatureCard, FIRST));
}

use crate::cards::isd::devils_play::DevilsPlay;

/// The player with priority is offered `spell`, a spell with one target,
/// at each of `targets` and at nothing else (CR 115.1, 601.2c).
fn is_offered_at_exactly(state: &mut GameState, registry: &CardRegistry, spell: ObjectId, targets: &[Target]) {
    to_the_next_decision(state, registry);
    let legal = crate::engine::legal_actions(state, registry);
    let mut offered = 0;
    for action in &legal.actions {
        if let Action::CastSpell { object_id, targets: at, .. } = action {
            if *object_id == spell {
                assert!(at.len() == 1 && targets.contains(&at[0]));
                offered += 1;
            }
        }
    }
    for target in targets {
        assert!(legal.actions.iter().any(|action| matches!(action, Action::CastSpell { object_id, targets: at, .. } if *object_id == spell && at.first() == Some(target))));
    }
    assert!(offered == targets.len());
    std::mem::forget(legal);
}

/// The engine asks the player with priority for the X of `spell`, whose
/// cast is begun: any amount to `most`, which is the mana they have
/// beside the rest of its cost (CR 107.3a, 601.2b). Nothing has been paid
/// and the card is where it was, the whole game being as `before` but
/// for the question.
fn is_asked_for_x(state: &GameState, registry: &CardRegistry, spell: ObjectId, most: u32, before: &Everything) {
    use crate::state::{AwaitingAction, ResolutionChoiceKind};
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseXFunding { options, source_id, is_ability, .. } }) => {
            assert!(Some(*player) == state.priority_player && *source == spell && *source_id == spell && !*is_ability);
            assert!(options.max_announceable_x() == most);
        }
        _ => panic!("the engine asks its caster for X"),
    }
    assert!(the_same(&everything(state, registry), &Everything { asked: true, ..*before }));
}

/// X announced as `x`, paid for with so much mana of the type `kind`
/// from the pool.
fn x_as(x: u32, kind: ManaType) -> Action {
    let mut paid = crate::funding::FundingResponse::default();
    paid.pool.insert(kind, x);
    Action::ResolveChoice { choice: crate::actions::ResolvedChoice::XFunding(paid) }
}

/// `spell`, a card with {X} in its cost, cast at `targets` by the player
/// with priority with X announced as `x`, their pool being the mana of
/// the rest of its cost and `most` more, that of the type `kind`. With
/// no mana beside the rest of the cost X can only be 0, and nothing is
/// asked; with some, they are asked for it ([`is_asked_for_x`]). Then the
/// spell is the top of the stack, X is `x`, what is left in the pool is
/// the mana X did not take, and its caster still has priority (CR 601.2h,
/// 601.2i, 117.3c).
fn casts_for_x(state: &mut GameState, registry: &CardRegistry, spell: ObjectId, targets: Vec<Target>, (x, most, kind): (u32, u32, ManaType)) {
    let caster = state.priority_player.expect("the caster has priority");
    let (before, depth) = (everything(state, registry), state.stack.len());
    let cast = the_cast(state, registry, spell, targets);
    play(state, registry, &cast);
    std::mem::forget(cast);
    if most > 0 {
        is_asked_for_x(state, registry, spell, most, &before);
        let answer = x_as(x, kind);
        play(state, registry, &answer);
        std::mem::forget(answer);
    }
    is_cast_for_x(state, spell, caster, depth, x);
    let pool = &state.players[usize::from(caster.0)].mana_pool;
    assert!(pool.get(kind) == most - x && pool.total() == most - x);
}

/// `spell` has just been cast by `caster` with X as `x`: it is the top of
/// the stack, one entry more than `depth`, and its caster has priority.
fn is_cast_for_x(state: &GameState, spell: ObjectId, caster: PlayerId, depth: usize, x: u32) {
    assert!(state.awaiting_action.is_none() && state.priority_player == Some(caster));
    let o = state.get_object(spell).expect("still an object");
    assert!(o.zone == Zone::Stack && o.x_value == Some(x));
    assert!(state.stack.len() == depth + 1 && state.stack[depth].as_spell() == Some(spell));
}

/// What Devil's Play is aimed at in a row of [`devils_play`]: each of the
/// player named, or theirs.
#[derive(Clone, Copy, PartialEq)]
enum Struck {
    ThePlayer(u8),
    /// A creature, with so much damage marked on it already.
    ACreature(u8, Permanent, u32),
    /// A planeswalker, with so many loyalty counters.
    APlaneswalker(u8, u32),
}

/// Devil's Play, "Devil's Play deals X damage to any target.", {X}{R},
/// and "Flashback {X}{R}{R}{R}", cast with X as `x` by a player with
/// `most` colourless mana beside the red mana of its cost, and resolved.
/// Each player has a creature and a planeswalker besides.
///
/// The value of X is announced as the spell is cast (CR 107.3a), and is
/// the damage dealt: that much life lost by a player (120.3a), marked on
/// a creature (120.3e), which dies of it if that comes to its toughness
/// (704.5g), or taken in loyalty from a planeswalker (120.3c), which is
/// put into its owner's graveyard with none left (704.5i). An X of 0
/// deals no damage (120.8). It is Devil's Play that deals it: what has
/// dealt damage to a creature that lives is the spell and nothing else,
/// and nothing at all with an X of 0. On the stack the spell is red and of
/// no other colour (202.2). The whole game after is the game before with
/// that done, the mana of the cost spent and the rest of it left, and the
/// spell resolved, into exile if it was cast with flashback (702.34a):
/// nothing else.
fn devils_play(((x, most), at, cast): ((u32, u32), Struck, Cast)) {
    let (mut registry, mut state, card) = board(Box::new(DevilsPlay));
    for whose in 0..2u8 {
        a_permanent(&mut state, &mut registry, Permanent::Creature, (whose, whose));
        a_permanent(&mut state, &mut registry, Permanent::Planeswalker, (whose, whose));
    }
    let struck = match at {
        Struck::ThePlayer(_) => None,
        Struck::ACreature(whose, what, marked) => {
            let id = a_permanent(&mut state, &mut registry, what, (whose, whose));
            state.get_object_mut(id).expect("just created").damage_marked = marked;
            Some(id)
        }
        Struck::APlaneswalker(whose, loyalty) => {
            let id = a_permanent(&mut state, &mut registry, Permanent::Planeswalker, (whose, whose));
            state.get_object_mut(id).expect("just created").counters.insert(crate::types::CounterType::Loyalty, loyalty);
            Some(id)
        }
    };
    let target = match (at, struck) {
        (Struck::ThePlayer(who), _) => Target::Player(PlayerId(who)),
        (_, Some(id)) => Target::Object(id),
        _ => panic!("a target"),
    };
    let spell = a_spell(&mut state, &registry, card, cast);
    state.players[usize::from(cast.by)].mana_pool.add(ManaType::Colorless, most);
    let mut expected = everything(&state, &registry);

    casts_for_x(&mut state, &registry, spell, vec![target], (x, most, ManaType::Colorless));
    let colours = state.colors_of(spell, &registry);
    assert!(colours == [crate::types::Color::Red]);
    std::mem::forget(colours);
    assert!(state.stack.len() == 1);
    all_pass(&mut state, &registry);
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());

    expected.has_resolved(spell, cast, state.active_player);
    expected.players[usize::from(cast.by)].mana = most - x;
    match (at, struck) {
        (Struck::ACreature(whose, what, marked), Some(id)) => {
            if marked + x >= if what == Permanent::Stout { 6 } else { 2 } {
                expected.is_buried(id, whose);
                expected.a_creature_died = true;
            } else {
                expected.of(id).damage = marked + x;
                let by = &state.get_object(id).expect("still an object").damaged_by;
                assert!(by.len() == usize::from(x > 0) && by.iter().all(|source| *source == spell));
            }
        }
        (Struck::APlaneswalker(whose, loyalty), Some(id)) => {
            if x >= loyalty {
                expected.is_buried(id, whose);
            } else {
                expected.of(id).counters = loyalty - x;
            }
        }
        (Struck::ThePlayer(who), _) => expected.players[usize::from(who)].life -= i32::try_from(x).expect("small"),
        _ => panic!("a target"),
    }
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// What the other player answers Devil's Play with, in a row of
/// [`devils_play_answered`].
#[derive(Clone, Copy, PartialEq)]
enum Reply {
    /// They destroy the creature it is aimed at, which is theirs (Doom
    /// Blade).
    Destroys,
    /// They give that creature hexproof (Ranger's Guile, "Target creature
    /// you control gets +1/+1 and gains hexproof until end of turn.").
    GivesHexproof,
    /// They counter it (Counterspell).
    Counters,
}

/// Devil's Play cast with X as 2 at the other player's 2/2, which that
/// player answers. With the creature destroyed, or with hexproof, which
/// has it no target for a spell of an opponent's (CR 702.11b), its only
/// target is an illegal one as it would resolve: it does not resolve and
/// deals no damage (608.2b), and the creature with hexproof is there, a
/// 3/3 until end of turn. Countered, none of its effects occur (701.6a).
/// Each way the card is put into its owner's graveyard, or exiled if it
/// was cast with flashback (702.34a; ruling of 2021-03-19: "A spell cast
/// using flashback will always be exiled afterward, whether it resolves,
/// is countered, or leaves the stack in some other way.").
fn devils_play_answered((reply, cast): (Reply, Cast)) {
    let (mut registry, mut state, card) = board(Box::new(DevilsPlay));
    let other = 1 - cast.by;
    let answer = registry.the_card(match reply {
        Reply::Destroys => Box::new(DoomBlade) as Box<dyn CardBehavior>,
        Reply::GivesHexproof => Box::new(RangersGuile),
        Reply::Counters => Box::new(Counterspell),
    });
    let creature = a_permanent(&mut state, &mut registry, Permanent::Creature, (other, other));
    let spell = a_spell(&mut state, &registry, card, cast);
    state.players[usize::from(cast.by)].mana_pool.add(ManaType::Colorless, 2);
    let response = holds(&mut state, &registry, answer, PlayerId(other));
    let mut expected = everything(&state, &registry);

    casts_for_x(&mut state, &registry, spell, vec![Target::Object(creature)], (2, 2, ManaType::Colorless));
    play(&mut state, &registry, &Action::PassPriority);
    assert!(state.priority_player == Some(PlayerId(other)));
    casts(&mut state, &registry, response, vec![Target::Object(if reply == Reply::Counters { spell } else { creature })]);
    all_pass(&mut state, &registry);
    if reply == Reply::Counters {
        // The spell countered goes where it goes as the counter resolves,
        // before the counter goes to its own graveyard.
        expected.has_resolved(spell, cast, state.active_player);
        expected.is_buried(response, other);
    } else {
        assert!(state.stack.len() == 1 && state.stack[0].as_spell() == Some(spell));
        all_pass(&mut state, &registry);
        if reply == Reply::Destroys {
            expected.is_buried(creature, other);
            expected.a_creature_died = true;
        } else {
            let grown = expected.of(creature);
            (grown.power_now, grown.toughness_now) = (Some(3), Some(3));
            expected.effects_until_end_of_turn = state.until_end_of_turn.len();
        }
        expected.is_buried(response, other);
        expected.has_resolved(spell, cast, state.active_player);
    }
    expected.players[usize::from(other)].mana = 0;
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// How a row of [`devils_play_paid_for`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Paid {
    /// X as 2, with red mana.
    WithRedMana,
    /// X as 2, by tapping lands.
    WithThreeMountains,
    /// X as 3 with two mana to pay it.
    NotForMoreThanThereIs,
    /// X as 1 with the red mana that is to pay for {R}, two colourless
    /// mana being there beside it.
    NotWithTheRedOfItsCost,
}

/// Devil's Play cast at the other player, and what pays for its X (CR
/// 107.4b: "Generic mana in costs can be paid with any type of mana.").
///
/// With three red mana in the pool, or three Mountains and an empty
/// pool, X is any amount to 2, the mana left when {R} is paid. Paid for
/// with the lands, the engine offers the cast with the tapping that pays
/// for it (605.3a), and each Mountain is tapped once the spell is cast and
/// not before.
///
/// With two mana beside the {R}, an X of 3 is not taken: a player cannot
/// pay a cost without the resources to pay it fully (118.3). Nor is an X of
/// 1 paid for with the one red mana, which would leave none of that colour
/// to pay {R} with, though there are two other mana to pay X with. The
/// question stands, nothing is paid, and the cast goes on from an answer
/// of 2.
fn devils_play_paid_for((how, by): (Paid, u8)) {
    let (mut registry, mut state, card) = board(Box::new(DevilsPlay));
    let (caster, other) = (PlayerId(by), 1 - by);
    let mut mountains = [None; 3];
    if how == Paid::WithThreeMountains {
        let mountain = registry.the_card(Box::new(crate::cards::mountain::Mountain));
        for slot in &mut mountains {
            *slot = Some(state.create_card(mountain, caster, Zone::Battlefield, &registry));
        }
    }
    let spell = a_spell(&mut state, &registry, card, Cast { by, flashback: false });
    let kind = if how == Paid::WithRedMana { ManaType::Red } else { ManaType::Colorless };
    if how == Paid::WithThreeMountains {
        state.players[usize::from(by)].mana_pool.empty();
    } else {
        state.players[usize::from(by)].mana_pool.add(kind, 2);
    }
    let mut expected = everything(&state, &registry);

    match how {
        Paid::WithRedMana => casts_for_x(&mut state, &registry, spell, vec![Target::Player(PlayerId(other))], (2, 2, kind)),
        Paid::WithThreeMountains => {
            let legal = crate::engine::legal_actions(&state, &registry);
            let mut cast = None;
            for action in &legal.actions {
                if let Action::CastSpell { object_id, targets, .. } = action {
                    if *object_id == spell && targets.len() == 1 && targets[0] == Target::Player(PlayerId(other)) {
                        cast = Some(action.clone());
                    }
                }
            }
            std::mem::forget(legal);
            let cast = cast.expect("the engine offers the cast");
            play(&mut state, &registry, &cast);
            std::mem::forget(cast);
            is_asked_for_x(&state, &registry, spell, 2, &expected);
            let mut tapped = crate::funding::FundingResponse::default();
            tapped.taps.insert("Mountain".into(), 2);
            let answer = Action::ResolveChoice { choice: crate::actions::ResolvedChoice::XFunding(tapped) };
            play(&mut state, &registry, &answer);
            std::mem::forget(answer);
            is_cast_for_x(&state, spell, caster, 0, 2);
            for id in mountains.iter().flatten() {
                expected.of(*id).tapped = true;
            }
        }
        Paid::NotForMoreThanThereIs | Paid::NotWithTheRedOfItsCost => {
            let cast = the_cast(&state, &registry, spell, vec![Target::Player(PlayerId(other))]);
            play(&mut state, &registry, &cast);
            std::mem::forget(cast);
            is_asked_for_x(&state, &registry, spell, 2, &expected);
            let answer = if how == Paid::NotForMoreThanThereIs { x_as(3, kind) } else { x_as(1, ManaType::Red) };
            play(&mut state, &registry, &answer);
            std::mem::forget(answer);
            is_asked_for_x(&state, &registry, spell, 2, &expected);
            let answer = x_as(2, kind);
            play(&mut state, &registry, &answer);
            std::mem::forget(answer);
            is_cast_for_x(&state, spell, caster, 0, 2);
        }
    }
    assert!(state.players[usize::from(by)].mana_pool.total() == 0);
    all_pass(&mut state, &registry);

    expected.players[usize::from(other)].life -= 2;
    expected.has_resolved(spell, Cast { by, flashback: false }, state.active_player);
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// Devil's Play, "any target": with a permanent of each kind of each
/// player's on the battlefield, a creature card in each player's
/// graveyard, and the mana of its cost, the engine offers its caster the
/// cast at each creature, at each planeswalker and at each player, and at
/// nothing else (CR 115.4: "These targets may be creatures, players,
/// planeswalkers, or battles. Other game objects, such as noncreature
/// artifacts or spells, can't be chosen.").
fn devils_play_is_aimed(cast: Cast) {
    let (mut registry, mut state, card) = board(Box::new(DevilsPlay));
    let mut targets = Vec::with_capacity(6);
    for whose in 0..2u8 {
        targets.push(Target::Player(PlayerId(whose)));
        for what in [Permanent::Creature, Permanent::Planeswalker, Permanent::Artifact, Permanent::Enchantment, Permanent::Land] {
            let id = a_permanent(&mut state, &mut registry, what, (whose, whose));
            if matches!(what, Permanent::Creature | Permanent::Planeswalker) {
                targets.push(Target::Object(id));
            }
        }
        a_card_in(&mut state, &mut registry, whose, Zone::Graveyard, true);
    }
    let spell = a_spell(&mut state, &registry, card, cast);
    is_offered_at_exactly(&mut state, &registry, spell, &targets);
    std::mem::forget((registry, state, targets));
}

/// Devil's Play cast from its caster's hand with X as 2 at the other
/// player, and, once it has resolved and before the other player has done
/// anything, cast again from their graveyard with flashback with X as `x`
/// (ruling of 2021-03-19: "If a card with flashback is put into your
/// graveyard during your turn, you can cast it if it's legal to do so
/// before any other player can take any actions."): the other player has
/// lost 2 life and then `x` more, and the card is in exile. The X of the
/// first cast is nothing to the second (CR 400.7, 107.3g): with no mana
/// beside the {R}{R}{R} X is 0, nobody is asked for it, and no more life is
/// lost.
fn devils_play_twice((by, x): (u8, u32)) {
    let (registry, mut state, card) = board(Box::new(DevilsPlay));
    let (once, again) = (Cast { by, flashback: false }, Cast { by, flashback: true });
    let other = 1 - by;
    let spell = a_spell(&mut state, &registry, card, once);
    state.players[usize::from(by)].mana_pool.add(ManaType::Colorless, 2);
    let mut expected = everything(&state, &registry);
    casts_for_x(&mut state, &registry, spell, vec![Target::Player(PlayerId(other))], (2, 2, ManaType::Colorless));
    all_pass(&mut state, &registry);
    expected.has_resolved(spell, once, state.active_player);
    expected.players[usize::from(other)].life -= 2;
    assert!(the_same(&everything(&state, &registry), &expected));

    mana_to_cast(&mut state, PlayerId(by), card, oracle::flashback_cost("Devil's Play"));
    state.players[usize::from(by)].mana_pool.add(ManaType::Colorless, x);
    casts_for_x(&mut state, &registry, spell, vec![Target::Player(PlayerId(other))], (x, x, ManaType::Colorless));
    all_pass(&mut state, &registry);
    expected.has_resolved(spell, again, state.active_player);
    expected.players[usize::from(other)].life -= i32::try_from(x).expect("small");
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// "You may cast this card from your graveyard for its flashback cost."
/// (CR 702.34a): a card with flashback, and one target, in the first
/// player's graveyard, the other player holding priority in their own main
/// phase with the mana of its flashback cost and `target` a target it
/// could have. It is no card of theirs to cast: the engine offers them no
/// cast of it, and refuses this one.
fn is_not_flashed_back_by_the_other_player((card, name, creature): (Box<dyn CardBehavior>, &'static str, bool)) {
    let (mut registry, mut state, card) = board(card);
    let theirs = a_permanent(&mut state, &mut registry, Permanent::Creature, (1, 1));
    let spell = a_spell(&mut state, &registry, card, FLASHBACK);
    state.players[0].mana_pool.empty();
    enters::in_the_main_phase_of(&mut state, 1);
    mana_for_symbols(&mut state, PlayerId(1), oracle::flashback_cost(name));
    let legal = crate::engine::legal_actions(&state, &registry);
    assert!(!legal.actions.iter().any(|action| matches!(action, Action::CastSpell { .. })));
    std::mem::forget(legal);
    cast_is_refused(&mut state, &registry, spell, vec![if creature { Target::Object(theirs) } else { Target::Player(PlayerId(0)) }]);
    std::mem::forget((registry, state));
}

/// A card with one target, in the hand of the second player, who has as
/// much mana as the Oracle's cost of it is and one of its coloured mana
/// too few, colourless in its place: "Colored mana in costs can be paid
/// only with the appropriate color of mana." (CR 107.4a). The engine
/// offers them no cast of it, and refuses this one. With that one mana of
/// its colour, and nothing else changed, the card is cast. Its target is a
/// spell of the first player's, or a creature of its caster's.
fn is_not_cast_with_colourless_mana_for_a_coloured((card, name, at_a_spell): (Box<dyn CardBehavior>, &'static str, bool)) {
    let (mut registry, mut state, card) = board(card);
    let sorcery = registry.the_card(Box::new(Divination));
    let caster = PlayerId(1);
    let theirs = a_permanent(&mut state, &mut registry, Permanent::Creature, (1, 1));
    let first = a_spell(&mut state, &registry, sorcery, FIRST);
    casts(&mut state, &registry, first, Vec::new());
    play(&mut state, &registry, &Action::PassPriority);
    assert!(state.priority_player == Some(caster));
    let spell = holds(&mut state, &registry, card, caster);
    let coloured = oracle::cost(name).iter().find_map(|symbol| match symbol {
        ManaSymbol::Colored(c) => Some(ManaType::from(*c)),
        _ => None,
    });
    let coloured = coloured.expect("a cost with coloured mana in it");
    let target = Target::Object(if at_a_spell { first } else { theirs });

    let pool = &mut state.players[1].mana_pool;
    pool.sub(coloured, 1);
    pool.add(ManaType::Colorless, 1);
    is_offered_at_exactly(&mut state, &registry, spell, &[]);
    cast_is_refused(&mut state, &registry, spell, vec![target.clone()]);

    let pool = &mut state.players[1].mana_pool;
    pool.sub(ManaType::Colorless, 1);
    pool.add(coloured, 1);
    casts(&mut state, &registry, spell, vec![target]);
    std::mem::forget((registry, state));
}

through_the_stack! {
    devils_play_for_three_takes_three_life_from_the_other_player: devils_play(((3, 3), Struck::ThePlayer(1), FIRST));
    devils_play_cast_by_the_second_player_takes_three_life_from_the_first: devils_play(((3, 3), Struck::ThePlayer(0), SECOND));
    devils_play_for_two_takes_two_life_from_its_caster: devils_play(((2, 2), Struck::ThePlayer(0), FIRST));
    devils_play_for_one_takes_one_life_from_the_other_player: devils_play(((1, 1), Struck::ThePlayer(1), FIRST));
    devils_play_for_none_with_no_mana_beside_the_red_takes_no_life: devils_play(((0, 0), Struck::ThePlayer(1), FIRST));
    devils_play_for_none_with_three_mana_beside_the_red_takes_no_life_and_leaves_them: devils_play(((0, 3), Struck::ThePlayer(1), FIRST));
    devils_play_for_two_with_four_mana_beside_the_red_takes_two_life_and_leaves_two_mana: devils_play(((2, 4), Struck::ThePlayer(1), FIRST));
    devils_play_for_two_destroys_the_other_players_small_creature: devils_play(((2, 2), Struck::ACreature(1, Permanent::Creature, 0), FIRST));
    devils_play_cast_by_the_second_player_destroys_the_first_players_small_creature: devils_play(((2, 2), Struck::ACreature(0, Permanent::Creature, 0), SECOND));
    devils_play_for_one_marks_one_on_a_small_creature: devils_play(((1, 1), Struck::ACreature(1, Permanent::Creature, 0), FIRST));
    devils_play_for_one_destroys_your_own_creature_with_a_point_of_damage_already: devils_play(((1, 1), Struck::ACreature(0, Permanent::Creature, 1), FIRST));
    devils_play_for_none_leaves_a_creature_with_a_point_of_damage_as_it_is: devils_play(((0, 0), Struck::ACreature(1, Permanent::Creature, 1), FIRST));
    devils_play_for_five_marks_five_on_a_stout_creature: devils_play(((5, 5), Struck::ACreature(1, Permanent::Stout, 0), FIRST));
    devils_play_for_six_destroys_a_stout_creature: devils_play(((6, 6), Struck::ACreature(1, Permanent::Stout, 0), FIRST));
    devils_play_for_two_takes_two_loyalty_of_three: devils_play(((2, 2), Struck::APlaneswalker(1, 3), FIRST));
    devils_play_for_three_takes_the_last_three_loyalty_of_your_own_planeswalker: devils_play(((3, 3), Struck::APlaneswalker(0, 3), FIRST));
    devils_play_for_five_takes_all_of_three_loyalty: devils_play(((5, 5), Struck::APlaneswalker(1, 3), FIRST));
    devils_play_flashed_back_for_three_takes_three_life_and_is_exiled: devils_play(((3, 3), Struck::ThePlayer(1), FLASHBACK));
    devils_play_flashed_back_by_the_second_player_takes_two_life_from_the_first: devils_play(((2, 2), Struck::ThePlayer(0), Cast { by: 1, flashback: true }));
    devils_play_flashed_back_for_none_takes_no_life_and_is_exiled: devils_play(((0, 0), Struck::ThePlayer(1), FLASHBACK));
    devils_play_flashed_back_for_two_destroys_a_small_creature_and_is_exiled: devils_play(((2, 2), Struck::ACreature(1, Permanent::Creature, 0), FLASHBACK));
    devils_play_flashed_back_for_one_of_three_mana_takes_one_loyalty_and_leaves_two_mana: devils_play(((1, 3), Struck::APlaneswalker(1, 3), FLASHBACK));
    devils_play_is_paid_for_with_red_mana: devils_play_paid_for((Paid::WithRedMana, 0));
    devils_play_is_paid_for_by_tapping_three_mountains: devils_play_paid_for((Paid::WithThreeMountains, 0));
    devils_play_cast_by_the_second_player_is_paid_for_by_tapping_their_mountains: devils_play_paid_for((Paid::WithThreeMountains, 1));
    devils_play_does_not_take_an_x_of_more_than_the_mana_there_is: devils_play_paid_for((Paid::NotForMoreThanThereIs, 0));
    devils_play_does_not_take_an_x_paid_for_with_the_red_mana_of_its_cost: devils_play_paid_for((Paid::NotWithTheRedOfItsCost, 0));
    devils_play_does_nothing_once_its_target_is_gone: devils_play_answered((Reply::Destroys, FIRST));
    devils_play_does_nothing_to_a_creature_given_hexproof_in_response: devils_play_answered((Reply::GivesHexproof, FIRST));
    devils_play_does_nothing_once_it_is_countered: devils_play_answered((Reply::Counters, FIRST));
    devils_play_flashed_back_does_nothing_once_its_target_is_gone_and_is_exiled: devils_play_answered((Reply::Destroys, FLASHBACK));
    devils_play_flashed_back_does_nothing_once_it_is_countered_and_is_exiled: devils_play_answered((Reply::Counters, FLASHBACK));
    devils_play_is_offered_at_each_creature_planeswalker_and_player_and_at_nothing_else: devils_play_is_aimed(FIRST);
    devils_play_flashed_back_is_offered_at_the_same_targets_and_no_others: devils_play_is_aimed(FLASHBACK);
    devils_play_cast_from_the_hand_is_flashed_back_as_soon_as_it_has_resolved: devils_play_twice((0, 1));
    devils_play_cast_from_the_hand_for_two_is_flashed_back_for_none: devils_play_twice((0, 0));
    devils_play_is_not_flashed_back_by_the_other_player: is_not_flashed_back_by_the_other_player((Box::new(DevilsPlay), "Devil's Play", false));
    devils_play_is_not_cast_at_an_artifact: is_not_cast_at((Box::new(DevilsPlay), Permanent::Artifact, FIRST, 1));
    devils_play_is_not_cast_at_an_enchantment: is_not_cast_at((Box::new(DevilsPlay), Permanent::Enchantment, FIRST, 1));
    devils_play_is_not_cast_at_a_land: is_not_cast_at((Box::new(DevilsPlay), Permanent::Land, FIRST, 1));
    devils_play_is_not_cast_at_a_creature_card_in_a_graveyard: is_not_cast_at_the_card((Box::new(DevilsPlay), Zone::Graveyard, true, FIRST, 1));
}

use crate::cards::isd::frightful_delusion::FrightfulDelusion;

/// The spell Frightful Delusion is cast at in a row.
#[derive(Clone, Copy, PartialEq)]
enum Victim {
    /// Divination, "Draw two cards."
    ASorcery,
    /// Walking Corpse, a 2/2.
    ACreature,
    /// Think Twice, "Draw a card.", cast in the turn of Frightful
    /// Delusion's caster.
    AnInstant,
    /// Think Twice cast with flashback.
    FlashedBack,
}

/// What the controller of that spell does about the {1}.
#[derive(Clone, Copy, PartialEq)]
enum Toll {
    /// They pay it, of so much mana in their pool.
    PaysOf(u32),
    /// They pay it by tapping one of their two Islands, their pool empty;
    /// the other player has an Island too.
    TapsAnIsland,
    /// They do not, with a mana in their pool to pay it with.
    Declines,
    /// They have no mana and nothing to tap for it.
    CannotPay,
    /// The same, and they say first that they pay it.
    SaysTheyPayWithNothing,
}

/// Cards of three kinds, made in the hand of the player `whose` names:
/// the first `cards` of them.
fn a_hand(state: &mut GameState, registry: &mut CardRegistry, whose: u8, cards: usize) -> [Option<ObjectId>; 3] {
    let mut hand = [None; 3];
    for (slot, card) in hand.iter_mut().zip([A_CREATURE_CARD, A_SORCERY_CARD, AN_INSTANT_CARD]).take(cards) {
        *slot = Some(a_card_of(state, registry, card, whose, Zone::Hand));
    }
    hand
}

/// `spell`, an instant or sorcery spell on the stack that was cast as
/// `cast`, leaves it: for its owner's graveyard, or for exile if it was
/// cast with flashback (CR 702.34a).
fn goes_where_it_rests(expected: &mut Everything, spell: ObjectId, cast: Cast) {
    if cast.flashback {
        expected.goes_to(spell, Zone::Exile);
    } else {
        expected.is_buried(spell, cast.by);
    }
}

/// Frightful Delusion, "Counter target spell unless its controller pays
/// {1}. That player discards a card.", cast by the player `by` names at
/// the spell of the player `first` names, in response to it, and
/// resolved. That player has so many cards in hand, and discards the one
/// `named`; the other has a card in hand too.
///
/// The spell's controller, and nobody else, is asked whether they pay
/// {1}: with mana for it in their pool, or a land to tap for it, "pay" is
/// one of their two answers (CR 608.2g), and with neither the one answer is
/// not to (118.3): "pay" said all the same is no answer, nothing of the
/// game changes, and they are asked still (734.1). Paid, the spell is left on the stack, the {1} is spent
/// and no more, and the spell goes on to resolve; not paid, it is
/// countered: put into its owner's graveyard with none of its effects
/// (701.6a), or exiled if it was cast with flashback (702.34a).
///
/// Then "that player discards a card", whichever they did (ruling of
/// 2011-09-22: "The player discards a card even if they pay {1}."): which
/// is theirs to choose (701.9b), and no card of the other player's is
/// taken for it. With one card that is the card, and with none nothing is
/// discarded. In the graveyard the spell countered lies under the card
/// discarded, and that under Frightful Delusion, which goes there last
/// (608.2c, 608.2n). The whole game after is the game before with that
/// done and nothing else.
fn frightful_delusion((victim, toll, (cards, named), (first, by)): (Victim, Toll, (usize, usize), (u8, u8))) {
    use crate::actions::ResolvedChoice;
    use crate::state::{AwaitingAction, ResolutionChoiceKind};
    let (mut registry, mut state, card) = board(Box::new(FrightfulDelusion));
    let (payer, me) = (PlayerId(first), usize::from(first));
    let cast = Cast { by: first, flashback: victim == Victim::FlashedBack };
    let victim_card = registry.the_card(match victim {
        Victim::ASorcery => Box::new(Divination) as Box<dyn CardBehavior>,
        Victim::ACreature => Box::new(crate::cards::isd::walking_corpse::WalkingCorpse),
        Victim::AnInstant | Victim::FlashedBack => Box::new(ThinkTwice),
    });
    a_library(&mut state, &mut registry, first, 3);
    let hand = a_hand(&mut state, &mut registry, first, cards);
    let anothers = a_hand(&mut state, &mut registry, 1 - first, 1)[0].expect("made");
    let mut islands = [None; 3];
    if toll == Toll::TapsAnIsland {
        let island = registry.the_card(Box::new(crate::cards::island::Island));
        for (slot, whose) in islands.iter_mut().zip([first, first, 1 - first]) {
            *slot = Some(state.create_card(island, PlayerId(whose), Zone::Battlefield, &registry));
        }
    }
    let spell = a_spell(&mut state, &registry, victim_card, cast);
    if victim == Victim::AnInstant {
        state.active_player = PlayerId(by);
    }
    let active = state.active_player;
    let play_it = the_cast(&state, &registry, spell, Vec::new());
    play(&mut state, &registry, &play_it);
    std::mem::forget(play_it);
    assert!(state.stack.len() == 1 && state.stack[0].as_spell() == Some(spell) && state.players[me].mana_pool.total() == 0);
    let delusion = holds(&mut state, &registry, card, PlayerId(by));
    let floating = match toll {
        Toll::PaysOf(mana) => mana,
        Toll::Declines => 1,
        _ => 0,
    };
    state.players[me].mana_pool.add(ManaType::Colorless, floating);
    let mut expected = everything(&state, &registry);

    if by != first {
        play(&mut state, &registry, &Action::PassPriority);
        assert!(state.priority_player == Some(PlayerId(by)));
    }
    let respond = the_cast(&state, &registry, delusion, vec![Target::Object(spell)]);
    play(&mut state, &registry, &respond);
    std::mem::forget(respond);
    assert!(state.stack.len() == 2 && state.stack[1].as_spell() == Some(delusion));
    play(&mut state, &registry, &Action::PassPriority);
    play(&mut state, &registry, &Action::PassPriority);
    to_the_next_decision(&mut state, &registry);

    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::PayOrNot { spell_id, source_spell_id, cost, .. } }) => {
            assert!(*player == payer && *source == delusion && *source_spell_id == delusion && *spell_id == spell);
            assert!(cost.symbols == [ManaSymbol::Generic(1)]);
        }
        _ => panic!("the engine asks the spell's controller whether they pay"),
    }
    let legal = crate::engine::legal_actions(&state, &registry);
    let (mut may_pay, mut may_not, mut others) = (0, 0, 0);
    for action in &legal.actions {
        match action {
            Action::ResolveChoice { choice: ResolvedChoice::PayDecision(true) } => may_pay += 1,
            Action::ResolveChoice { choice: ResolvedChoice::PayDecision(false) } => may_not += 1,
            // A player may concede at any time (CR 104.3a).
            Action::Concede => {}
            _ => others += 1,
        }
    }
    std::mem::forget(legal);
    let able = matches!(toll, Toll::PaysOf(_) | Toll::TapsAnIsland | Toll::Declines);
    assert!(may_pay == i32::from(able) && may_not == 1 && others == 0);
    assert!(state.get_object(spell).expect("still an object").zone == Zone::Stack);

    let paid = matches!(toll, Toll::PaysOf(_) | Toll::TapsAnIsland);
    if toll == Toll::SaysTheyPayWithNothing {
        let stands = everything(&state, &registry);
        let says = Action::ResolveChoice { choice: ResolvedChoice::PayDecision(true) };
        play(&mut state, &registry, &says);
        std::mem::forget(says);
        assert!(matches!(&state.awaiting_action, Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::PayOrNot { spell_id, .. }, .. })
            if *player == payer && *spell_id == spell));
        assert!(the_same(&everything(&state, &registry), &stands));
    }
    let says = Action::ResolveChoice { choice: ResolvedChoice::PayDecision(paid) };
    play(&mut state, &registry, &says);
    std::mem::forget(says);
    if cards > 1 {
        // The spell has been countered, or not, before a card is chosen.
        let now = state.get_object(spell).expect("still an object").zone;
        assert!(now == if paid { Zone::Stack } else if cast.flashback { Zone::Exile } else { Zone::Graveyard });
        for wrong in [Some(anothers), None] {
            match &state.awaiting_action {
                Some(AwaitingAction::ResolutionChoice { player, source, choice: ResolutionChoiceKind::ChooseCardFromHand { player: whose, cards: among, remaining, .. } }) => {
                    assert!(*player == payer && *whose == payer && *source == delusion && *remaining == 1);
                    assert!(among.len() == cards);
                    for card in hand.iter().flatten() {
                        assert!(among.contains(card));
                    }
                }
                _ => panic!("the engine asks which card they discard"),
            }
            for card in hand.iter().flatten() {
                assert!(state.get_object(*card).expect("still an object").zone == Zone::Hand);
            }
            let legal = crate::engine::legal_actions(&state, &registry);
            let mut offered = 0;
            for action in &legal.actions {
                match action {
                    Action::ResolveChoice { choice: ResolvedChoice::ChosenCard(card) } => {
                        assert!(hand.contains(&Some(*card)));
                        offered += 1;
                    }
                    Action::Concede => {}
                    _ => panic!("nothing else is offered"),
                }
            }
            assert!(offered == cards);
            std::mem::forget(legal);
            // The other player's card is not one they may name: it is not
            // discarded, and they are asked still.
            let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenCard(wrong.unwrap_or(hand[named].expect("made"))) };
            play(&mut state, &registry, &answer);
            std::mem::forget(answer);
        }
    }
    to_the_next_decision(&mut state, &registry);

    expected.players[usize::from(by)].mana = 0;
    expected.players[me].mana = if paid { floating.saturating_sub(1) } else { floating };
    if let [Some(one), Some(another), Some(_)] = islands {
        // One Island pays {1}: which of their two is all one, and neither
        // the second nor the other player's is tapped.
        let first_is = state.get_object(one).expect("still an object").tapped;
        expected.of(if first_is { one } else { another }).tapped = true;
    }
    if !paid {
        expected.stack = 0;
        goes_where_it_rests(&mut expected, spell, cast);
    }
    if cards > 0 {
        expected.is_buried(hand[named].expect("made"), first);
    }
    expected.is_buried(delusion, by);
    expected.priority = Some(active);
    assert!(state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));
    if !paid {
        std::mem::forget((registry, state));
        return;
    }

    // The spell paid for is still to resolve, and does.
    assert!(state.stack.len() == 1 && state.stack[0].as_spell() == Some(spell));
    all_pass(&mut state, &registry);
    if victim == Victim::ACreature {
        let corpse = oracle::printed("Walking Corpse");
        *expected.of(spell) = corpse.on_the_battlefield(*expected.of(spell), 0);
        is_there_as_printed(&state, &registry, spell, corpse, payer);
    } else {
        expected.takes_the_top_card(first, Zone::Hand);
        if victim == Victim::ASorcery {
            expected.takes_the_top_card(first, Zone::Hand);
        }
        goes_where_it_rests(&mut expected, spell, cast);
    }
    expected.stack = 0;
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// Frightful Delusion cast by the second player at the first player's
/// Divination, and answered with a Counterspell of the first player's: at
/// Divination, `at_its_target`, or at Frightful Delusion itself.
///
/// With Divination countered, Frightful Delusion's only target is gone
/// from the stack, and it does not resolve (CR 608.2b): nobody is asked for
/// {1}, though the first player has it, and nobody discards, which is part
/// of what would have resolved. Countered itself, none of its effects
/// occur (701.6a), and Divination is on the stack still, to draw its
/// two cards. Either way the first player's hand is as it was but for
/// what they cast and drew.
fn frightful_delusion_answered(at_its_target: bool) {
    let (mut registry, mut state, card) = board(Box::new(FrightfulDelusion));
    let victim_card = registry.the_card(Box::new(Divination));
    let answer = registry.the_card(Box::new(Counterspell));
    a_library(&mut state, &mut registry, 0, 2);
    a_hand(&mut state, &mut registry, 0, 2);
    let victim = a_spell(&mut state, &registry, victim_card, FIRST);
    let delusion = holds(&mut state, &registry, card, PlayerId(1));
    let response = state.create_card(answer, PlayerId(0), Zone::Hand, &registry);
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, victim, Vec::new());
    play(&mut state, &registry, &Action::PassPriority);
    casts(&mut state, &registry, delusion, vec![Target::Object(victim)]);
    play(&mut state, &registry, &Action::PassPriority);
    assert!(state.priority_player == Some(PlayerId(0)) && state.stack.len() == 2);
    mana_to_cast(&mut state, PlayerId(0), answer, oracle::cost("Counterspell"));
    casts(&mut state, &registry, response, vec![Target::Object(if at_its_target { victim } else { delusion })]);
    state.players[0].mana_pool.add(ManaType::Colorless, 1);
    all_pass(&mut state, &registry);
    assert!(state.stack.len() == 1 && state.awaiting_action.is_none());
    all_pass(&mut state, &registry);

    if at_its_target {
        expected.is_buried(victim, 0);
        expected.is_buried(response, 0);
    } else {
        expected.is_buried(response, 0);
        expected.takes_the_top_card(0, Zone::Hand);
        expected.takes_the_top_card(0, Zone::Hand);
        expected.is_buried(victim, 0);
    }
    expected.players[0].mana = 1;
    expected.has_resolved(delusion, SECOND, PlayerId(0));
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// Frightful Delusion with two spells on the stack beneath it, one of each
/// player's: the first player's Divination, and the second player's Think
/// Twice cast in response to it. The second player casts it at Divination,
/// or, with `at_the_newer`, the first player casts it at Think Twice. Each
/// player has a mana to pay with and two cards in hand.
///
/// "Counter target spell unless its controller pays {1}.": the controller
/// of the spell it is aimed at is asked, whichever spell is the newer and
/// whoever has the other, and does not pay. That spell is countered and "that player"
/// discards; the other spell is on the stack still, its controller keeps
/// their cards and their mana, and it resolves.
fn frightful_delusion_at_one_of_two(at_the_newer: bool) {
    use crate::actions::ResolvedChoice;
    use crate::state::{AwaitingAction, ResolutionChoiceKind};
    let (mut registry, mut state, card) = board(Box::new(FrightfulDelusion));
    let (sorcery, instant) = (registry.the_card(Box::new(Divination)), registry.the_card(Box::new(ThinkTwice)));
    let mut hands = [[None; 3]; 2];
    for whose in 0..2u8 {
        a_library(&mut state, &mut registry, whose, 3);
        hands[usize::from(whose)] = a_hand(&mut state, &mut registry, whose, 2);
    }
    let older = a_spell(&mut state, &registry, sorcery, FIRST);
    let (payer, by) = if at_the_newer { (1u8, 0u8) } else { (0, 1) };
    let newer = state.create_card(instant, PlayerId(1), Zone::Hand, &registry);
    let delusion = state.create_card(card, PlayerId(by), Zone::Hand, &registry);
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, older, Vec::new());
    play(&mut state, &registry, &Action::PassPriority);
    mana_to_cast(&mut state, PlayerId(1), instant, oracle::cost("Think Twice"));
    casts(&mut state, &registry, newer, Vec::new());
    if at_the_newer {
        play(&mut state, &registry, &Action::PassPriority);
    }
    assert!(state.priority_player == Some(PlayerId(by)));
    mana_to_cast(&mut state, PlayerId(by), card, oracle::cost("Frightful Delusion"));
    let (target, other) = if at_the_newer { (newer, older) } else { (older, newer) };
    casts(&mut state, &registry, delusion, vec![Target::Object(target)]);
    for player in &mut state.players {
        player.mana_pool.add(ManaType::Colorless, 1);
    }
    play(&mut state, &registry, &Action::PassPriority);
    play(&mut state, &registry, &Action::PassPriority);
    to_the_next_decision(&mut state, &registry);
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::PayOrNot { spell_id, .. }, .. }) => {
            assert!(*player == PlayerId(payer) && *spell_id == target);
        }
        _ => panic!("the engine asks the spell's controller whether they pay"),
    }
    let kept = hands[usize::from(payer)][0].expect("made");
    let lost = hands[usize::from(payer)][1].expect("made");
    for choice in [ResolvedChoice::PayDecision(false), ResolvedChoice::ChosenCard(lost)] {
        let answer = Action::ResolveChoice { choice };
        play(&mut state, &registry, &answer);
        std::mem::forget(answer);
    }
    to_the_next_decision(&mut state, &registry);
    expected.is_buried(target, payer);
    expected.is_buried(lost, payer);
    expected.is_buried(delusion, by);
    expected.of(other).zone = Zone::Stack;
    expected.stack = 1;
    for player in &mut expected.players {
        player.mana = 1;
    }
    assert!(state.stack.len() == 1 && state.stack[0].as_spell() == Some(other) && state.awaiting_action.is_none());
    assert!(expected.of(kept).zone == Zone::Hand);
    assert!(the_same(&everything(&state, &registry), &expected));

    all_pass(&mut state, &registry);
    expected.stack = 0;
    let draws = if at_the_newer { 2 } else { 1 };
    for _ in 0..draws {
        expected.takes_the_top_card(by, Zone::Hand);
    }
    expected.is_buried(other, by);
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// "Target spell". With `on_the_stack`, the first player has cast
/// Divination, cast Think Twice in response to it, and then activated the
/// ability of Tree of Redemption ("{T}: Exchange your life total with this
/// creature's toughness."). Each player has a creature, a card in their
/// graveyard and a card in hand besides. The second player is offered
/// Frightful Delusion at each of the two spells and at nothing else: not
/// at the ability, which is on the stack and is no spell (CR 112.1: "A
/// spell is a card on the stack."). With nothing on the stack they are
/// not offered it at all, and cast at nothing it is refused (ruling of
/// 2011-09-22: "You must target a spell in order to cast Frightful
/// Delusion. You can't cast it without a legal target just to make a
/// player discard a card.").
fn frightful_delusion_is_aimed(on_the_stack: bool) {
    let (mut registry, mut state, card) = board(Box::new(FrightfulDelusion));
    let tree = registry.the_card(Box::new(crate::cards::isd::tree_of_redemption::TreeOfRedemption));
    let (sorcery, instant) = (registry.the_card(Box::new(Divination)), registry.the_card(Box::new(ThinkTwice)));
    let tree = state.create_card(tree, PlayerId(0), Zone::Battlefield, &registry);
    state.get_object_mut(tree).expect("just created").summoning_sick = false;
    for whose in 0..2u8 {
        a_permanent(&mut state, &mut registry, Permanent::Creature, (whose, whose));
        a_card_in(&mut state, &mut registry, whose, Zone::Graveyard, false);
        a_hand(&mut state, &mut registry, whose, 1);
    }
    let mut spells = Vec::with_capacity(2);
    let first = a_spell(&mut state, &registry, sorcery, FIRST);
    let delusion = holds(&mut state, &registry, card, PlayerId(1));
    if on_the_stack {
        casts(&mut state, &registry, first, Vec::new());
        let second = holds(&mut state, &registry, instant, PlayerId(0));
        casts(&mut state, &registry, second, Vec::new());
        let ability = abilities::the_ability(&state, &registry, tree, None).expect("the engine offers the ability");
        play(&mut state, &registry, &ability);
        std::mem::forget(ability);
        assert!(state.stack.len() == 3 && state.stack[2].as_spell().is_none());
        spells.push(Target::Object(first));
        spells.push(Target::Object(second));
    }
    play(&mut state, &registry, &Action::PassPriority);
    assert!(state.priority_player == Some(PlayerId(1)));
    is_offered_at_exactly(&mut state, &registry, delusion, &spells);
    if !on_the_stack {
        cast_is_refused(&mut state, &registry, delusion, Vec::new());
    }
    std::mem::forget((registry, state, spells));
}

through_the_stack! {
    frightful_delusion_counters_a_sorcery_whose_controller_does_not_pay_and_they_discard: frightful_delusion((Victim::ASorcery, Toll::Declines, (1, 0), (0, 1)));
    frightful_delusion_cast_by_the_first_player_counters_the_second_players_sorcery: frightful_delusion((Victim::ASorcery, Toll::Declines, (1, 0), (1, 0)));
    frightful_delusion_does_not_counter_a_sorcery_whose_controller_pays_and_they_discard: frightful_delusion((Victim::ASorcery, Toll::PaysOf(1), (1, 0), (0, 1)));
    frightful_delusion_cast_by_the_first_player_is_paid_for_by_the_second: frightful_delusion((Victim::ASorcery, Toll::PaysOf(1), (1, 0), (1, 0)));
    frightful_delusion_asks_for_one_mana_and_leaves_the_others: frightful_delusion((Victim::ASorcery, Toll::PaysOf(3), (1, 0), (0, 1)));
    frightful_delusion_is_paid_for_by_tapping_an_island: frightful_delusion((Victim::ASorcery, Toll::TapsAnIsland, (1, 0), (0, 1)));
    frightful_delusion_counters_a_sorcery_whose_controller_cannot_pay: frightful_delusion((Victim::ASorcery, Toll::CannotPay, (1, 0), (0, 1)));
    frightful_delusion_counters_a_sorcery_whose_controller_says_they_pay_and_has_nothing: frightful_delusion((Victim::ASorcery, Toll::SaysTheyPayWithNothing, (1, 0), (0, 1)));
    frightful_delusion_counters_a_sorcery_of_a_player_with_no_card_to_discard: frightful_delusion((Victim::ASorcery, Toll::Declines, (0, 0), (0, 1)));
    frightful_delusion_is_paid_for_by_a_player_with_no_card_to_discard: frightful_delusion((Victim::ASorcery, Toll::PaysOf(1), (0, 0), (0, 1)));
    frightful_delusion_counters_a_sorcery_and_they_discard_the_first_of_two_cards: frightful_delusion((Victim::ASorcery, Toll::Declines, (2, 0), (0, 1)));
    frightful_delusion_counters_a_sorcery_and_they_discard_the_last_of_three_cards: frightful_delusion((Victim::ASorcery, Toll::CannotPay, (3, 2), (0, 1)));
    frightful_delusion_is_paid_for_and_they_discard_the_second_of_three_cards: frightful_delusion((Victim::ASorcery, Toll::PaysOf(1), (3, 1), (0, 1)));
    frightful_delusion_cast_by_the_first_player_has_the_second_discard_the_card_they_choose: frightful_delusion((Victim::ASorcery, Toll::TapsAnIsland, (2, 1), (1, 0)));
    frightful_delusion_counters_a_creature_spell: frightful_delusion((Victim::ACreature, Toll::Declines, (1, 0), (0, 1)));
    frightful_delusion_does_not_counter_a_creature_spell_whose_controller_pays: frightful_delusion((Victim::ACreature, Toll::PaysOf(1), (2, 1), (0, 1)));
    frightful_delusion_counters_an_instant_in_its_own_casters_turn: frightful_delusion((Victim::AnInstant, Toll::Declines, (2, 0), (0, 1)));
    frightful_delusion_does_not_counter_an_instant_whose_controller_pays: frightful_delusion((Victim::AnInstant, Toll::PaysOf(1), (1, 0), (0, 1)));
    frightful_delusion_counters_a_spell_cast_with_flashback_which_is_exiled: frightful_delusion((Victim::FlashedBack, Toll::Declines, (1, 0), (0, 1)));
    frightful_delusion_does_not_counter_a_spell_cast_with_flashback_whose_controller_pays: frightful_delusion((Victim::FlashedBack, Toll::PaysOf(1), (1, 0), (0, 1)));
    frightful_delusion_counters_its_own_casters_spell_and_they_discard: frightful_delusion((Victim::ASorcery, Toll::Declines, (2, 1), (0, 0)));
    frightful_delusion_is_paid_for_by_its_own_caster: frightful_delusion((Victim::ASorcery, Toll::PaysOf(1), (1, 0), (0, 0)));
    frightful_delusion_counters_the_older_of_two_spells_and_not_the_newer: frightful_delusion_at_one_of_two(false);
    frightful_delusion_counters_the_newer_of_two_spells_and_not_the_older: frightful_delusion_at_one_of_two(true);
    frightful_delusion_does_nothing_once_its_target_is_countered: frightful_delusion_answered(true);
    frightful_delusion_does_nothing_once_it_is_countered: frightful_delusion_answered(false);
    frightful_delusion_is_offered_at_each_spell_on_the_stack_and_at_no_ability: frightful_delusion_is_aimed(true);
    frightful_delusion_is_not_cast_with_no_spell_on_the_stack: frightful_delusion_is_aimed(false);
    frightful_delusion_is_not_cast_with_colourless_mana_for_its_blue: is_not_cast_with_colourless_mana_for_a_coloured((Box::new(FrightfulDelusion), "Frightful Delusion", true));
    frightful_delusion_is_not_cast_at_a_creature: is_not_cast_at((Box::new(FrightfulDelusion), Permanent::Creature, FIRST, 1));
    frightful_delusion_is_not_cast_at_a_card_in_a_graveyard: is_not_cast_at_the_card((Box::new(FrightfulDelusion), Zone::Graveyard, false, FIRST, 1));
}

use crate::cards::isd::cackling_counterpart::CacklingCounterpart;

/// A creature card that prints something of each kind a copy has (CR
/// 707.2): a name, a cost and with it two colours, two subtypes, two
/// keywords, and a power and toughness that no other plain card here has.
const A_WINGED_CREATURE_CARD: Plain = Plain {
    name: "Plain Winged Wizard", cost: Some(&[ManaSymbol::Generic(1), ManaSymbol::Colored(Color::White), ManaSymbol::Colored(Color::Blue)]),
    subtypes: &["Bird", "Wizard"], power: Some(2), toughness: Some(5), keywords: &[Keyword::Flying, Keyword::Vigilance], ..A_CREATURE_CARD
};

/// The one object of the game that was not there `before`.
fn the_new_object(state: &GameState, before: &Everything) -> ObjectId {
    let mut new = None;
    for o in state.objects.values() {
        if before.objects[usize::try_from(o.id.0).expect("a small id")].is_none() {
            assert!(new.is_none());
            new = Some(o.id);
        }
    }
    new.expect("an object has been made")
}

/// `token` is a token of the name `name`, of exactly `colours`, with the
/// mana cost `printed` has and everything else it prints, under `caster`,
/// who owns it (CR 111.2): untapped, undamaged, with no counter and nothing
/// attached to anything, and come under their control this turn.
fn is_a_token_as_printed(state: &GameState, registry: &CardRegistry, token: ObjectId, (name, colours, printed): (&str, &[Color], Printed), caster: PlayerId) {
    is_there_as_printed(state, registry, token, printed, caster);
    let o = state.get_object(token).expect("still an object");
    assert!(o.is_token && o.attached_to.is_none() && o.summoning_sick);
    let its_name = state.name_of(token, registry);
    assert!(its_name == name);
    let its_colours = state.colors_of(token, registry);
    assert!(its_colours.len() == colours.len());
    for colour in colours {
        assert!(its_colours.contains(colour));
    }
    std::mem::forget((its_name, its_colours));
    match state.face_cost(token, registry) {
        Some(cost) => {
            assert!(cost.symbols == printed.cost);
        }
        None => {
            assert!(printed.cost.is_empty());
        }
    }
}

/// The creature Cackling Counterpart is cast at in a row, and what has
/// been done to it that a copy of it does not have.
#[derive(Clone, Copy, PartialEq)]
enum Original {
    AsPrinted,
    /// Tapped, with four damage marked on it.
    TappedAndDamaged,
    /// +3/+3 and trample until end of turn.
    GrownUntilEndOfTurn,
    /// Two +1/+1 counters.
    WithCounters,
    /// Holy Strength on it, "Enchanted creature gets +1/+2."
    WithAnAura,
    /// Butcher's Cleaver on it, "Equipped creature gets +3/+0."
    WithAnEquipment,
    /// Made a black Zombie "in addition to [its] other colors and types",
    /// as Grimoire of the Dead does.
    ABlackZombieToo,
    /// The other player's card, under the caster's control.
    OfTheOtherPlayer,
    /// Attacking the other player, tapped.
    Attacking,
    /// A creature token, a 1/1 white Spirit with flying, tapped, with a
    /// +1/+1 counter, made a Vampire in addition to its other types, and
    /// with trample until end of turn.
    AToken,
}

/// Cackling Counterpart, "Create a token that's a copy of target creature
/// you control.", cast at a creature its caster controls, and resolved.
/// Each player has another creature besides.
///
/// There is one new object, a token under its caster's control, who owns
/// it (CR 111.2), with the copiable values of the creature: its name, mana
/// cost, colours, types, subtypes, keywords, power and toughness as they
/// are printed (707.2), or, of a token, as the effect that made it states
/// them (111.3; ruling of 2025-01-24: "If the copied creature is a token,
/// the token that's created copies the original characteristics of that
/// token as stated by the effect that created the token."). It has nothing
/// else of the creature's: "It doesn't copy whether that creature is
/// tapped or untapped, whether it has any counters on it or Auras and
/// Equipment attached to it, or any non-copy effects that have changed its
/// power, toughness, types, color, or so on." (the same day). A copy of an
/// attacking creature does not attack: nothing puts it onto the
/// battlefield attacking (508.4).
///
/// The whole game after is the game before with that token there and the
/// spell resolved, into exile if it was cast with flashback (702.34a): the
/// creature copied is as it was, with all that has been done to it.
fn cackling_counterpart((of, cast): (Original, Cast)) {
    use crate::state::TemporaryEffect;
    use crate::types::CounterType;
    let (mut registry, mut state, card) = board(Box::new(CacklingCounterpart));
    let (you, other) = (cast.by, 1 - cast.by);
    a_permanent(&mut state, &mut registry, Permanent::Creature, (you, you));
    a_permanent(&mut state, &mut registry, Permanent::Stout, (other, other));
    let original = if of == Original::AToken {
        let made = state.create_token_with_subtypes("", PlayerId(you), 1, 1, vec![Color::White], vec![CardType::Creature], vec![Keyword::Flying], vec!["Spirit".into()], &registry);
        assert!(made.len() == 1);
        made[0]
    } else {
        a_card_of(&mut state, &mut registry, A_WINGED_CREATURE_CARD, if of == Original::OfTheOtherPlayer { other } else { you }, Zone::Battlefield)
    };
    let attached: Option<Box<dyn CardBehavior>> = match of {
        Original::WithAnAura => Some(Box::new(crate::cards::holy_strength::HolyStrength)),
        Original::WithAnEquipment => Some(Box::new(crate::cards::isd::butchers_cleaver::ButchersCleaver)),
        _ => None,
    };
    if let Some(attached) = attached {
        let attached = registry.the_card(attached);
        let attached = state.create_card(attached, PlayerId(you), Zone::Battlefield, &registry);
        assert!(state.attach(attached, original));
    }
    if of == Original::GrownUntilEndOfTurn {
        state.until_end_of_turn.push(TemporaryEffect::ModifyPT { target: original, power_mod: 3, toughness_mod: 3 });
    }
    if matches!(of, Original::GrownUntilEndOfTurn | Original::AToken) {
        state.until_end_of_turn.push(TemporaryEffect::GrantKeyword { target: original, keyword: Keyword::Trample });
        assert!(state.has_keyword(original, Keyword::Trample, &registry));
    }
    let o = state.get_object_mut(original).expect("just created");
    o.controller = PlayerId(you);
    o.summoning_sick = false;
    o.tapped = matches!(of, Original::TappedAndDamaged | Original::Attacking | Original::AToken);
    match of {
        Original::TappedAndDamaged => o.damage_marked = 4,
        Original::WithCounters => {
            o.counters.insert(CounterType::PlusOnePlusOne, 2);
        }
        Original::ABlackZombieToo => {
            o.colors.push(Color::Black);
            o.subtypes.push("Zombie".into());
        }
        Original::AToken => {
            o.counters.insert(CounterType::PlusOnePlusOne, 1);
            o.subtypes.push("Vampire".into());
        }
        _ => {}
    }
    if of == Original::Attacking {
        let mut combat = crate::state::CombatState::new();
        combat.attackers.insert(original, PlayerId(other));
        state.combat = Some(combat);
    }
    let spell = a_spell(&mut state, &registry, card, cast);
    if of == Original::Attacking {
        in_the_declare_attackers_step(&mut state, you);
    }
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, spell, vec![Target::Object(original)]);
    all_pass(&mut state, &registry);
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());

    let token = the_new_object(&state, &expected);
    let (printed, colours): (Printed, &[Color]) = if of == Original::AToken {
        (what_it_prints(Plain { cost: None, subtypes: &["Spirit"], power: Some(1), toughness: Some(1), keywords: &[Keyword::Flying], ..A_CREATURE_CARD }), &[Color::White])
    } else {
        (what_it_prints(A_WINGED_CREATURE_CARD), &[Color::White, Color::Blue])
    };
    // A token whose effect gives it no name has "the same as its
    // subtype(s) plus the word "Token."" (CR 111.4), and so has a copy.
    let name = if of == Original::AToken { "Spirit Token" } else { A_WINGED_CREATURE_CARD.name };
    is_a_token_as_printed(&state, &registry, token, (name, colours, printed), PlayerId(you));
    if of == Original::Attacking {
        let attackers = &state.combat.as_ref().expect("still in combat").attackers;
        assert!(attackers.len() == 1 && attackers.contains_key(&original));
    }
    expected.is_a_new_token(token, you, (printed.power.expect("a creature"), printed.toughness.expect("a creature")));
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// Cackling Counterpart cast by the player `by` names, as the second spell
/// they cast this turn, in their end step, at a double-faced card of
/// theirs with its back face up: Villagers of Estwald, a green 2/3 Human
/// Werewolf, there as Howlpack of Estwald, a green 4/6 Werewolf.
///
/// The token has its back face up too (CR 707.8a) and is Howlpack of
/// Estwald. It has both faces: at the next upkeep, "if a player cast two
/// or more spells last turn, transform this creature", the ability of each
/// triggers, their controller puts them on the stack in either order
/// (603.3b), and each has transformed into Villagers of Estwald.
fn cackling_counterpart_of_a_werewolf(by: u8) {
    use crate::actions::ResolvedChoice;
    use crate::state::{AwaitingAction, ResolutionChoiceKind};
    let (mut registry, mut state, card) = board(Box::new(CacklingCounterpart));
    let villagers = registry.the_card(Box::new(crate::cards::isd::villagers_of_estwald::VillagersOfEstwald));
    let (caster, other) = (PlayerId(by), PlayerId(1 - by));
    let original = state.create_card(villagers, caster, Zone::Battlefield, &registry);
    let o = state.get_object_mut(original).expect("just created");
    (o.is_transformed, o.summoning_sick) = (true, false);
    let cast = Cast { by, flashback: false };
    let spell = a_spell(&mut state, &registry, card, cast);
    state.num_spells_cast_this_turn.insert(caster, 1);
    state.is_first_turn = false;
    state.step = Step::EndStep;
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, spell, vec![Target::Object(original)]);
    all_pass(&mut state, &registry);
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());
    let token = the_new_object(&state, &expected);
    let howlpack = Printed { cost: &[], ..oracle::printed("Howlpack of Estwald") };
    is_a_token_as_printed(&state, &registry, token, ("Howlpack of Estwald", &[Color::Green], howlpack), caster);
    // Seen as the card is, but for being a token new this turn.
    let as_the_card = Seen { sick: true, token: true, ..*expected.of(original) };
    expected.objects[usize::try_from(token.0).expect("a small id")] = Some(as_the_card);
    assert!(as_the_card.transformed && as_the_card.power_now == Some(4) && as_the_card.toughness_now == Some(6));
    expected.has_resolved(spell, cast, caster);
    assert!(the_same(&everything(&state, &registry), &expected));

    play(&mut state, &registry, &Action::PassPriority);
    play(&mut state, &registry, &Action::PassPriority);
    to_the_next_decision(&mut state, &registry);
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTriggerOrder { options, .. }, .. }) => {
            assert!(*player == caster && options.len() == 2);
        }
        _ => panic!("their controller is asked in which order the two go on the stack"),
    }
    let order = Action::ResolveChoice { choice: ResolvedChoice::ChosenOrder(vec![0, 1]) };
    play(&mut state, &registry, &order);
    std::mem::forget(order);
    to_the_next_decision(&mut state, &registry);
    assert!(state.step == Step::Upkeep && state.active_player == other && state.stack.len() == 2);
    all_pass(&mut state, &registry);
    all_pass(&mut state, &registry);
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());
    is_a_token_as_printed(&state, &registry, token, ("Villagers of Estwald", &[Color::Green], oracle::printed("Villagers of Estwald")), caster);
    for id in [original, token] {
        let seen = expected.of(id);
        seen.transformed = false;
        (seen.power_now, seen.toughness_now) = (Some(2), Some(3));
    }
    expected.turn += 1;
    expected.active = other;
    expected.priority = Some(other);
    expected.step = Step::Upkeep;
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// Cackling Counterpart cast by the player `by` names at their Village
/// Bell-Ringer, "When this creature enters, untap all creatures you
/// control.", with every permanent on the battlefield tapped (ruling of
/// 2025-01-24: "Any "enters" triggered ability of the copied creature will
/// trigger when the token enters the battlefield."). The token's ability
/// is on the stack, and as it resolves its controller's creatures untap,
/// an artifact of theirs and the other player's creature staying tapped.
fn cackling_counterpart_of_a_bell_ringer(by: u8) {
    let (mut registry, mut state, card) = board(Box::new(CacklingCounterpart));
    let ringer = registry.the_card(Box::new(crate::cards::isd::village_bell_ringer::VillageBellRinger));
    let caster = PlayerId(by);
    let original = state.create_card(ringer, caster, Zone::Battlefield, &registry);
    let yours = a_permanent(&mut state, &mut registry, Permanent::Creature, (by, by));
    let artifact = a_permanent(&mut state, &mut registry, Permanent::Artifact, (by, by));
    let theirs = a_permanent(&mut state, &mut registry, Permanent::Creature, (1 - by, 1 - by));
    for id in [original, yours, artifact, theirs] {
        state.get_object_mut(id).expect("just created").tapped = true;
    }
    let cast = Cast { by, flashback: false };
    let spell = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, spell, vec![Target::Object(original)]);
    all_pass(&mut state, &registry);
    let token = the_new_object(&state, &expected);
    is_a_token_as_printed(&state, &registry, token, ("Village Bell-Ringer", &[Color::White], oracle::printed("Village Bell-Ringer")), caster);
    expected.is_a_new_token(token, by, (1, 4));
    expected.has_resolved(spell, cast, caster);
    steps::its_trigger_waits(&state, &registry, token, &mut expected);
    all_pass(&mut state, &registry);
    expected.of(original).tapped = false;
    expected.of(yours).tapped = false;
    steps::nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// Cackling Counterpart cast by the first player at a creature whose text
/// changes how it enters (ruling of 2025-01-24: "Any "as [this creature]
/// enters" or "[this creature] enters with" abilities of the chosen
/// creature will also work."; CR 614.1c).
///
/// Diregraf Ghoul, "This creature enters tapped.", is there untapped, and
/// its token enters tapped. Unbreathing Horde, "This creature enters with
/// a +1/+1 counter on it for each other Zombie you control and each Zombie
/// card in your graveyard.", is there with five counters, beside a Zombie
/// of each player's and a Zombie card in each graveyard: its token has not
/// those five but three of its own, for the Horde itself, the other Zombie
/// its controller has and the card in their graveyard.
fn cackling_counterpart_of_one_that_enters_otherwise(horde: bool) {
    use crate::types::CounterType;
    let (mut registry, mut state, card) = board(Box::new(CacklingCounterpart));
    let (name, original) = if horde {
        ("Unbreathing Horde", registry.the_card(Box::new(crate::cards::isd::unbreathing_horde::UnbreathingHorde)))
    } else {
        ("Diregraf Ghoul", registry.the_card(Box::new(crate::cards::isd::diregraf_ghoul::DiregrafGhoul)))
    };
    let original = state.create_card(original, PlayerId(0), Zone::Battlefield, &registry);
    if horde {
        state.get_object_mut(original).expect("just created").counters.insert(CounterType::PlusOnePlusOne, 5);
        for whose in 0..2u8 {
            a_permanent(&mut state, &mut registry, Permanent::Zombie, (whose, whose));
            let buried = a_card_of(&mut state, &mut registry, Permanent::Zombie.card(), whose, Zone::Graveyard);
            state.players[usize::from(whose)].graveyard_order.push(buried);
        }
    }
    let spell = a_spell(&mut state, &registry, card, FIRST);
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, spell, vec![Target::Object(original)]);
    all_pass(&mut state, &registry);
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());
    let token = the_new_object(&state, &expected);
    let printed = oracle::printed(name);
    let (its_name, its_colours) = (state.name_of(token, &registry), state.colors_of(token, &registry));
    assert!(its_name == name && its_colours == [Color::Black] && state.has_subtype(token, "Zombie", &registry));
    std::mem::forget((its_name, its_colours));
    if !horde {
        has_what_is_printed(&state, &registry, token, printed);
    }
    expected.is_a_new_token(token, 0, (printed.power.expect("a creature"), printed.toughness.expect("a creature")));
    let seen = expected.of(token);
    if horde {
        (seen.power_now, seen.toughness_now, seen.counters) = (Some(3), Some(3), 3);
        assert!(state.get_object(token).expect("still an object").counters.get(&CounterType::PlusOnePlusOne) == Some(&3));
    } else {
        seen.tapped = true;
    }
    expected.has_resolved(spell, FIRST, PlayerId(0));
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// Cackling Counterpart cast by the first player at Mikaeus, the Lunarch,
/// a legendary 0/0 for {X}{W} that "enters with X +1/+1 counters on it",
/// there with two counters and Glorious Anthem ("Creatures you control get
/// +1/+1."). For the token X is 0 (CR 107.3m; ruling of 2025-01-24: "If the
/// copied creature has {X} in its mana cost, X is considered to be 0."),
/// so it has no counter and is a 1/1.
///
/// It is legendary too, and has the same name: their controller chooses
/// one of the two, and the other is put into its owner's graveyard
/// (704.5j), where the token ceases to exist (111.7, 704.5d).
fn cackling_counterpart_of_a_legend(keeps_the_token: bool) {
    use crate::actions::ResolvedChoice;
    use crate::state::{AwaitingAction, PendingEffect, ResolutionChoiceKind};
    let (mut registry, mut state, card) = board(Box::new(CacklingCounterpart));
    let mikaeus = registry.the_card(Box::new(crate::cards::isd::mikaeus_the_lunarch::MikaeusTheLunarch));
    let anthem = registry.the_card(Box::new(crate::cards::glorious_anthem::GloriousAnthem));
    let original = state.create_card(mikaeus, PlayerId(0), Zone::Battlefield, &registry);
    state.get_object_mut(original).expect("just created").counters.insert(crate::types::CounterType::PlusOnePlusOne, 2);
    state.create_card(anthem, PlayerId(0), Zone::Battlefield, &registry);
    let spell = a_spell(&mut state, &registry, card, FIRST);
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, spell, vec![Target::Object(original)]);
    play(&mut state, &registry, &Action::PassPriority);
    play(&mut state, &registry, &Action::PassPriority);
    to_the_next_decision(&mut state, &registry);
    let token = the_new_object(&state, &expected);
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTarget { options, optional, effect, .. }, .. }) => {
            assert!(*player == PlayerId(0) && !*optional && matches!(effect, PendingEffect::LegendRuleKeep { .. }));
            assert!(options.len() == 2 && options.contains(&Target::Object(original)) && options.contains(&Target::Object(token)));
        }
        _ => panic!("the engine asks which of the two its controller keeps"),
    }
    let as_it_is_there = Printed {
        cost: oracle::cost("Mikaeus, the Lunarch"), legendary: true, subtypes: &["Human", "Cleric"], power: Some(1), toughness: Some(1),
        ..what_it_prints(A_CREATURE_CARD)
    };
    is_a_token_as_printed(&state, &registry, token, ("Mikaeus, the Lunarch", &[Color::White], as_it_is_there), PlayerId(0));
    let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(Target::Object(if keeps_the_token { token } else { original }))) };
    play(&mut state, &registry, &answer);
    std::mem::forget(answer);
    to_the_next_decision(&mut state, &registry);

    expected.has_resolved(spell, FIRST, PlayerId(0));
    expected.a_creature_died = true;
    if keeps_the_token {
        expected.is_a_new_token(token, 0, (0, 0));
        let seen = expected.of(token);
        (seen.power_now, seen.toughness_now) = (Some(1), Some(1));
        expected.is_buried(original, 0);
    }
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// Cackling Counterpart cast by the player `by` names at their Evil Twin,
/// which entered as a copy of the other player's 1/3 Vampire with haste
/// ("You may have this creature enter as a copy of any creature on the
/// battlefield, except it has "{U}{B}, {T}: Destroy target creature with
/// the same name as this creature.""; ruling of 2025-01-24: "If the copied
/// creature is copying something else, then the token enters the
/// battlefield as whatever that creature copied.").
///
/// The token is that Vampire, and has the ability besides, which is a
/// copiable value of the Twin's (CR 707.9a; Evil Twin's ruling of
/// 2017-03-14: "The activated ability that Evil Twin gains as part of its
/// copy effect is a copiable value that other effects may copy."). Having
/// haste, it may be tapped for it at once: with {U}{B} the engine offers it
/// at each of the three creatures of that name and at no other, and, aimed
/// at the other player's, it destroys it.
fn cackling_counterpart_of_an_evil_twin(by: u8) {
    use crate::actions::ResolvedChoice;
    let (mut registry, mut state, card) = board(Box::new(CacklingCounterpart));
    let twin_card = registry.the_card(Box::new(crate::cards::isd::evil_twin::EvilTwin));
    let caster = PlayerId(by);
    let theirs = a_card_of(&mut state, &mut registry, A_HASTY_CREATURE_CARD, 1 - by, Zone::Battlefield);
    a_permanent(&mut state, &mut registry, Permanent::Creature, (by, by));
    enters::in_the_main_phase_of(&mut state, by);
    let twin = holds(&mut state, &registry, twin_card, caster);
    casts(&mut state, &registry, twin, Vec::new());
    play(&mut state, &registry, &Action::PassPriority);
    play(&mut state, &registry, &Action::PassPriority);
    let copied = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(Target::Object(theirs))) };
    play(&mut state, &registry, &copied);
    std::mem::forget(copied);
    to_the_next_decision(&mut state, &registry);
    let vampire = what_it_prints(A_HASTY_CREATURE_CARD);
    has_what_is_printed(&state, &registry, twin, vampire);

    let cast = Cast { by, flashback: false };
    let spell = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);
    casts(&mut state, &registry, spell, vec![Target::Object(twin)]);
    all_pass(&mut state, &registry);
    let token = the_new_object(&state, &expected);
    is_a_token_as_printed(&state, &registry, token, (A_HASTY_CREATURE_CARD.name, &[], vampire), caster);
    expected.is_a_new_token(token, by, (1, 3));
    expected.has_resolved(spell, cast, caster);
    assert!(the_same(&everything(&state, &registry), &expected));

    mana_for_symbols(&mut state, caster, oracle::ability_cost("Evil Twin", 0));
    assert!(abilities::abilities_offered(&state, &registry, token) == 3);
    for at in [twin, token] {
        let ability = abilities::the_ability(&state, &registry, token, Some(&Target::Object(at)));
        assert!(ability.is_some());
        std::mem::forget(ability);
    }
    let ability = abilities::the_ability(&state, &registry, token, Some(&Target::Object(theirs))).expect("the engine offers it at the creature the Twin copied");
    play(&mut state, &registry, &ability);
    std::mem::forget(ability);
    all_pass(&mut state, &registry);
    expected.of(token).tapped = true;
    expected.is_buried(theirs, 1 - by);
    expected.a_creature_died = true;
    steps::nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// Cackling Counterpart cast by a player, in the turn of the player `turn`
/// names, at an Evil Twin of theirs that is a copy of nothing, a 0/0 as
/// printed with a +1/+1 counter on it. The token too is a copy of Evil
/// Twin, whose text, "You may have this creature enter as a copy of any
/// creature on the battlefield", works for it (ruling of 2025-01-24, of
/// "as [this creature] enters"; CR 707.5): before the token is there its
/// controller, whoever's turn it is, is asked, and offered each creature on
/// the battlefield and none (614.12a). Entered as a copy of the other
/// player's 2/6, it is that. Entered as itself, it is a 0/0, which is put
/// into its owner's graveyard (704.5f) and ceases to exist there (111.7).
fn cackling_counterpart_of_a_twin_of_nothing((copies, cast, turn): (bool, Cast, u8)) {
    use crate::actions::ResolvedChoice;
    use crate::state::{AwaitingAction, PendingEffect, ResolutionChoiceKind};
    let (mut registry, mut state, card) = board(Box::new(CacklingCounterpart));
    let twin_card = registry.the_card(Box::new(crate::cards::isd::evil_twin::EvilTwin));
    let (you, other) = (cast.by, 1 - cast.by);
    let twin = state.create_card(twin_card, PlayerId(you), Zone::Battlefield, &registry);
    state.get_object_mut(twin).expect("just created").counters.insert(crate::types::CounterType::PlusOnePlusOne, 1);
    let mine = a_permanent(&mut state, &mut registry, Permanent::Monstrous, (you, you));
    let theirs = a_permanent(&mut state, &mut registry, Permanent::Stout, (other, other));
    a_permanent(&mut state, &mut registry, Permanent::Artifact, (other, other));
    let spell = a_spell(&mut state, &registry, card, cast);
    state.active_player = PlayerId(turn);
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, spell, vec![Target::Object(twin)]);
    play(&mut state, &registry, &Action::PassPriority);
    play(&mut state, &registry, &Action::PassPriority);
    to_the_next_decision(&mut state, &registry);
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTarget { options, optional, effect, .. }, .. }) => {
            assert!(*player == PlayerId(you) && *optional);
            assert!(state.arriving_tokens.len() == 1 && state.arriving_tokens[0].tokens.len() == 1);
            assert!(matches!(effect, PendingEffect::EnterAsCopy { object } if *object == state.arriving_tokens[0].tokens[0].id));
            assert!(options.len() == 3);
            for id in [twin, mine, theirs] {
                assert!(options.contains(&Target::Object(id)));
            }
        }
        _ => panic!("the engine asks what the token enters as a copy of"),
    }
    // It is asked before there is a token.
    let asked = everything(&state, &registry);
    assert!(asked.objects.iter().flatten().count() == expected.objects.iter().flatten().count());
    let answer = Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(copies.then_some(Target::Object(theirs))) };
    play(&mut state, &registry, &answer);
    std::mem::forget(answer);
    to_the_next_decision(&mut state, &registry);

    if copies {
        let token = the_new_object(&state, &expected);
        let stout = Permanent::Stout.card();
        is_a_token_as_printed(&state, &registry, token, (stout.name, &[], what_it_prints(stout)), PlayerId(you));
        expected.is_a_new_token(token, you, (2, 6));
    } else {
        expected.a_creature_died = true;
    }
    expected.has_resolved(spell, cast, PlayerId(turn));
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// Cackling Counterpart cast by the player `by` names at their Boneyard
/// Wurm, "Boneyard Wurm's power and toughness are each equal to the number
/// of creature cards in your graveyard.", with two creature cards in their
/// graveyard and three in the other player's. The token has that ability
/// and not a number: it is a 2/2, and a 3/3, as the Wurm is, once another
/// creature of theirs has died.
fn cackling_counterpart_of_a_boneyard_wurm(by: u8) {
    let (mut registry, mut state, card) = board(Box::new(CacklingCounterpart));
    let wurm = registry.the_card(Box::new(crate::cards::isd::boneyard_wurm::BoneyardWurm));
    let caster = PlayerId(by);
    let original = state.create_card(wurm, caster, Zone::Battlefield, &registry);
    for whose in [by, by, 1 - by, 1 - by, 1 - by] {
        a_card_in(&mut state, &mut registry, whose, Zone::Graveyard, true);
    }
    let cast = Cast { by, flashback: false };
    let spell = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, spell, vec![Target::Object(original)]);
    all_pass(&mut state, &registry);
    let token = the_new_object(&state, &expected);
    let as_it_is_there = Printed { power: Some(2), toughness: Some(2), ..oracle::printed("Boneyard Wurm") };
    is_a_token_as_printed(&state, &registry, token, ("Boneyard Wurm", &[Color::Green], as_it_is_there), caster);
    let dead = enters::a_creature_dies(&mut state, &mut registry, by);
    let as_it_is_there = Printed { power: Some(3), toughness: Some(3), ..as_it_is_there };
    has_what_is_printed(&state, &registry, token, as_it_is_there);
    has_what_is_printed(&state, &registry, original, as_it_is_there);

    expected.has_resolved(spell, cast, caster);
    expected.objects[usize::try_from(dead.0).expect("a small id")] = Some(Seen { zone: Zone::Battlefield, power: Some(2), toughness: Some(2), ..*expected.of(spell) });
    expected.is_buried(dead, by);
    expected.a_creature_died = true;
    let grown = expected.of(original);
    (grown.power_now, grown.toughness_now) = (Some(3), Some(3));
    let as_the_card = Seen { sick: true, token: true, ..*grown };
    expected.objects[usize::try_from(token.0).expect("a small id")] = Some(as_the_card);
    steps::nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// Cackling Counterpart cast by the player `by` names at the Ooze token
/// their Gutter Grime made when a creature of theirs died: "This token's
/// power and toughness are each equal to the number of slime counters on
/// Gutter Grime." The token copies what the effect that made the Ooze
/// states of it (ruling of 2025-01-24, of a token; CR 111.3), that ability
/// too, and there "Gutter Grime" is the one Grime that made the Ooze: "the
/// name refers only to the specific object which is that first ability's
/// source", which "is also true if the second ability is copied onto a new
/// object" (201.5a).
///
/// With one slime counter it is a 1/1, as the Ooze is. A second creature
/// dies, the Grime triggers for it, and the Ooze, its copy and the new
/// Ooze are each a 2/2.
fn cackling_counterpart_of_an_ooze(by: u8) {
    let (mut registry, mut state, card) = board(Box::new(CacklingCounterpart));
    let caster = PlayerId(by);
    let grime = registry.the_card(Box::new(crate::cards::isd::gutter_grime::GutterGrime));
    let grime = steps::on_the_battlefield(&mut state, &registry, grime, by);
    let last = a_permanent(&mut state, &mut registry, Permanent::Creature, (by, by));
    enters::in_the_main_phase_of(&mut state, by);
    enters::a_creature_dies(&mut state, &mut registry, by);
    let before = everything(&state, &registry);
    all_pass(&mut state, &registry);
    let ooze = the_new_object(&state, &before);
    let printed = what_it_prints(Plain { cost: None, subtypes: &["Ooze"], power: Some(1), toughness: Some(1), ..A_CREATURE_CARD });
    is_a_token_as_printed(&state, &registry, ooze, ("Ooze Token", &[Color::Green], printed), caster);

    let cast = Cast { by, flashback: false };
    let spell = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);
    casts(&mut state, &registry, spell, vec![Target::Object(ooze)]);
    all_pass(&mut state, &registry);
    let token = the_new_object(&state, &expected);
    is_a_token_as_printed(&state, &registry, token, ("Ooze Token", &[Color::Green], printed), caster);
    // Each is made as a 0/0, and its size is what its ability says.
    expected.is_a_new_token(token, by, (0, 0));
    (expected.of(token).power_now, expected.of(token).toughness_now) = (Some(1), Some(1));
    expected.has_resolved(spell, cast, caster);
    assert!(the_same(&everything(&state, &registry), &expected));

    state.get_object_mut(last).expect("still an object").damage_marked = 2;
    to_the_next_decision(&mut state, &registry);
    expected.is_buried(last, by);
    steps::its_trigger_waits(&state, &registry, grime, &mut expected);
    all_pass(&mut state, &registry);
    let newest = the_new_object(&state, &expected);
    expected.of(grime).counters = 2;
    expected.is_a_new_token(newest, by, (0, 0));
    for id in [ooze, token, newest] {
        (expected.of(id).power_now, expected.of(id).toughness_now) = (Some(2), Some(2));
    }
    steps::nothing_has_triggered(&state, &registry, &expected);
    std::mem::forget((registry, state));
}

/// What the other player answers Cackling Counterpart with, in a row of
/// [`cackling_counterpart_answered`].
#[derive(Clone, Copy, PartialEq)]
enum Foiled {
    /// They destroy the creature it is aimed at (Lightning Bolt).
    ByABolt,
    /// They take it (Olivia Voldaren, "{3}{B}{B}: Gain control of target
    /// Vampire for as long as you control Olivia Voldaren.").
    ByOlivia,
    /// They counter it (Counterspell).
    ByACounterspell,
}

/// Cackling Counterpart cast at its caster's 1/3 Vampire, which the other
/// player answers. With the creature dead, or no longer one its caster
/// controls, its only target is an illegal one as it would resolve: it does
/// not resolve, and no token is made (CR 608.2b). Countered, none of its
/// effects occur (701.6a). Each way the card is put into its owner's
/// graveyard, or exiled if it was cast with flashback (702.34a).
fn cackling_counterpart_answered((foiled, cast): (Foiled, Cast)) {
    let (mut registry, mut state, card) = board(Box::new(CacklingCounterpart));
    let (you, other) = (cast.by, 1 - cast.by);
    let original = a_card_of(&mut state, &mut registry, A_HASTY_CREATURE_CARD, you, Zone::Battlefield);
    let spell = a_spell(&mut state, &registry, card, cast);
    let response = match foiled {
        Foiled::ByABolt => {
            let bolt = registry.the_card(Box::new(LightningBolt));
            holds(&mut state, &registry, bolt, PlayerId(other))
        }
        Foiled::ByACounterspell => {
            let counterspell = registry.the_card(Box::new(Counterspell));
            holds(&mut state, &registry, counterspell, PlayerId(other))
        }
        Foiled::ByOlivia => {
            let olivia = registry.the_card(Box::new(crate::cards::isd::olivia_voldaren::OliviaVoldaren));
            mana_for_symbols(&mut state, PlayerId(other), oracle::ability_cost("Olivia Voldaren", 1));
            steps::on_the_battlefield(&mut state, &registry, olivia, other)
        }
    };
    let mut expected = everything(&state, &registry);

    casts(&mut state, &registry, spell, vec![Target::Object(original)]);
    play(&mut state, &registry, &Action::PassPriority);
    assert!(state.priority_player == Some(PlayerId(other)));
    match foiled {
        Foiled::ByABolt => casts(&mut state, &registry, response, vec![Target::Object(original)]),
        Foiled::ByACounterspell => casts(&mut state, &registry, response, vec![Target::Object(spell)]),
        Foiled::ByOlivia => {
            let takes = abilities::the_ability(&state, &registry, response, Some(&Target::Object(original))).expect("the engine offers the ability");
            play(&mut state, &registry, &takes);
            std::mem::forget(takes);
        }
    }
    assert!(state.stack.len() == 2);
    all_pass(&mut state, &registry);
    if foiled != Foiled::ByACounterspell {
        assert!(state.stack.len() == 1 && state.stack[0].as_spell() == Some(spell));
        all_pass(&mut state, &registry);
    }
    match foiled {
        Foiled::ByABolt => {
            // The Bolt is in the graveyard before the creature dies of it.
            expected.is_buried(response, other);
            expected.is_buried(original, you);
            expected.a_creature_died = true;
            expected.has_resolved(spell, cast, state.active_player);
        }
        Foiled::ByACounterspell => {
            expected.has_resolved(spell, cast, state.active_player);
            expected.is_buried(response, other);
        }
        Foiled::ByOlivia => {
            let taken = expected.of(original);
            (taken.controller, taken.sick) = (PlayerId(other), true);
            expected.has_resolved(spell, cast, state.active_player);
        }
    }
    expected.players[usize::from(other)].mana = 0;
    assert!(state.stack.is_empty() && state.awaiting_action.is_none());
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// Cackling Counterpart, "target creature you control": the engine offers
/// it at each creature its caster controls, their own, a creature token
/// and one the other player owns, and at nothing else: not at the other
/// player's creature nor at one its caster owns and they control, not at an
/// artifact, enchantment, land or planeswalker of its caster's, not at a
/// player, and not at a creature card in a graveyard.
fn cackling_counterpart_is_aimed(cast: Cast) {
    let (mut registry, mut state, card) = board(Box::new(CacklingCounterpart));
    let (you, other) = (cast.by, 1 - cast.by);
    let mut targets = Vec::with_capacity(3);
    for (owner, controller) in [(you, you), (other, you), (other, other), (you, other)] {
        let id = a_permanent(&mut state, &mut registry, Permanent::Creature, (owner, controller));
        if controller == you {
            targets.push(Target::Object(id));
        }
    }
    let made = state.create_token_with_subtypes("", PlayerId(you), 1, 1, vec![Color::White], vec![CardType::Creature], Vec::new(), vec!["Spirit".into()], &registry);
    targets.push(Target::Object(made[0]));
    for what in [Permanent::Artifact, Permanent::Enchantment, Permanent::Land, Permanent::Planeswalker] {
        a_permanent(&mut state, &mut registry, what, (you, you));
    }
    a_card_in(&mut state, &mut registry, you, Zone::Graveyard, true);
    let spell = a_spell(&mut state, &registry, card, cast);
    is_offered_at_exactly(&mut state, &registry, spell, &targets);
    std::mem::forget((registry, state, targets, made));
}

/// Cackling Counterpart cast from its caster's hand at a creature of
/// theirs and, once it has resolved and before the other player has done
/// anything, cast again from their graveyard with flashback, at the token
/// (ruling of 2024-11-08: "If a card with flashback is put into your
/// graveyard during your turn, you can cast it if it's legal to do so
/// before any other player can take any actions."): there are two tokens,
/// each what the creature prints, and the card is in exile.
fn cackling_counterpart_twice(by: u8) {
    let (mut registry, mut state, card) = board(Box::new(CacklingCounterpart));
    let caster = PlayerId(by);
    let original = a_card_of(&mut state, &mut registry, A_WINGED_CREATURE_CARD, by, Zone::Battlefield);
    let (once, again) = (Cast { by, flashback: false }, Cast { by, flashback: true });
    let spell = a_spell(&mut state, &registry, card, once);
    let mut expected = everything(&state, &registry);
    let mut target = original;
    for cast in [once, again] {
        if cast.flashback {
            mana_to_cast(&mut state, caster, card, oracle::flashback_cost("Cackling Counterpart"));
        }
        casts(&mut state, &registry, spell, vec![Target::Object(target)]);
        all_pass(&mut state, &registry);
        assert!(state.stack.is_empty() && state.awaiting_action.is_none());
        target = the_new_object(&state, &expected);
        is_a_token_as_printed(&state, &registry, target, (A_WINGED_CREATURE_CARD.name, &[Color::White, Color::Blue], what_it_prints(A_WINGED_CREATURE_CARD)), caster);
        expected.is_a_new_token(target, by, (2, 5));
        expected.has_resolved(spell, cast, state.active_player);
        assert!(the_same(&everything(&state, &registry), &expected));
    }
    std::mem::forget((registry, state));
}

through_the_stack! {
    cackling_counterpart_makes_a_token_that_is_your_creature: cackling_counterpart((Original::AsPrinted, FIRST));
    cackling_counterpart_cast_by_the_second_player_makes_them_a_token_that_is_their_creature: cackling_counterpart((Original::AsPrinted, SECOND));
    cackling_counterpart_of_a_tapped_and_damaged_creature_is_neither: cackling_counterpart((Original::TappedAndDamaged, FIRST));
    cackling_counterpart_of_a_creature_grown_until_end_of_turn_is_the_printed_one: cackling_counterpart((Original::GrownUntilEndOfTurn, FIRST));
    cackling_counterpart_of_a_creature_with_counters_has_none: cackling_counterpart((Original::WithCounters, FIRST));
    cackling_counterpart_of_an_enchanted_creature_is_not_enchanted: cackling_counterpart((Original::WithAnAura, FIRST));
    cackling_counterpart_of_an_equipped_creature_is_not_equipped: cackling_counterpart((Original::WithAnEquipment, FIRST));
    cackling_counterpart_of_a_creature_made_a_black_zombie_is_not_one: cackling_counterpart((Original::ABlackZombieToo, FIRST));
    cackling_counterpart_of_a_creature_the_other_player_owns_is_its_casters: cackling_counterpart((Original::OfTheOtherPlayer, FIRST));
    cackling_counterpart_cast_by_the_second_player_of_a_creature_the_first_owns_is_theirs: cackling_counterpart((Original::OfTheOtherPlayer, SECOND));
    cackling_counterpart_of_an_attacking_creature_does_not_attack: cackling_counterpart((Original::Attacking, FIRST));
    cackling_counterpart_of_a_token_is_the_token_as_it_was_made: cackling_counterpart((Original::AToken, FIRST));
    cackling_counterpart_flashed_back_makes_a_token_and_is_exiled: cackling_counterpart((Original::AsPrinted, FLASHBACK));
    cackling_counterpart_flashed_back_by_the_second_player_makes_them_a_token: cackling_counterpart((Original::WithCounters, Cast { by: 1, flashback: true }));
    cackling_counterpart_of_a_transformed_werewolf_has_its_back_face_up_and_both_faces: cackling_counterpart_of_a_werewolf(0);
    cackling_counterpart_cast_by_the_second_player_of_a_transformed_werewolf_has_both_faces: cackling_counterpart_of_a_werewolf(1);
    cackling_counterpart_of_a_bell_ringer_untaps_your_creatures: cackling_counterpart_of_a_bell_ringer(0);
    cackling_counterpart_cast_by_the_second_player_of_a_bell_ringer_untaps_theirs: cackling_counterpart_of_a_bell_ringer(1);
    cackling_counterpart_of_a_creature_that_enters_tapped_is_tapped: cackling_counterpart_of_one_that_enters_otherwise(false);
    cackling_counterpart_of_a_creature_that_enters_with_counters_counts_its_own: cackling_counterpart_of_one_that_enters_otherwise(true);
    cackling_counterpart_of_a_legend_with_x_in_its_cost_is_kept_with_x_as_none: cackling_counterpart_of_a_legend(true);
    cackling_counterpart_of_a_legend_is_not_kept_and_ceases_to_exist: cackling_counterpart_of_a_legend(false);
    cackling_counterpart_of_an_evil_twin_is_what_it_copied_and_has_its_ability: cackling_counterpart_of_an_evil_twin(0);
    cackling_counterpart_of_an_evil_twin_of_nothing_enters_as_the_creature_chosen: cackling_counterpart_of_a_twin_of_nothing((true, FIRST, 0));
    cackling_counterpart_cast_by_the_second_player_of_an_evil_twin_of_nothing_asks_them: cackling_counterpart_of_a_twin_of_nothing((true, SECOND, 0));
    cackling_counterpart_of_an_evil_twin_of_nothing_enters_as_itself_and_dies: cackling_counterpart_of_a_twin_of_nothing((false, FIRST, 0));
    cackling_counterpart_of_a_boneyard_wurm_counts_the_graveyard_too: cackling_counterpart_of_a_boneyard_wurm(0);
    cackling_counterpart_of_an_ooze_counts_the_slime_counters_too: cackling_counterpart_of_an_ooze(0);
    cackling_counterpart_cast_by_the_second_player_of_an_ooze_counts_the_slime_counters_too: cackling_counterpart_of_an_ooze(1);
    cackling_counterpart_does_nothing_once_its_target_is_gone: cackling_counterpart_answered((Foiled::ByABolt, FIRST));
    cackling_counterpart_does_nothing_once_its_target_is_the_other_players: cackling_counterpart_answered((Foiled::ByOlivia, FIRST));
    cackling_counterpart_does_nothing_once_it_is_countered: cackling_counterpart_answered((Foiled::ByACounterspell, FIRST));
    cackling_counterpart_flashed_back_does_nothing_once_its_target_is_gone_and_is_exiled: cackling_counterpart_answered((Foiled::ByABolt, FLASHBACK));
    cackling_counterpart_flashed_back_does_nothing_once_it_is_countered_and_is_exiled: cackling_counterpart_answered((Foiled::ByACounterspell, FLASHBACK));
    cackling_counterpart_is_offered_at_each_creature_its_caster_controls_and_at_nothing_else: cackling_counterpart_is_aimed(FIRST);
    cackling_counterpart_flashed_back_is_offered_at_the_same_targets_and_no_others: cackling_counterpart_is_aimed(FLASHBACK);
    cackling_counterpart_cast_from_the_hand_is_flashed_back_as_soon_as_it_has_resolved: cackling_counterpart_twice(0);
    cackling_counterpart_is_not_flashed_back_by_the_other_player: is_not_flashed_back_by_the_other_player((Box::new(CacklingCounterpart), "Cackling Counterpart", true));
    cackling_counterpart_is_not_cast_with_colourless_mana_for_a_blue: is_not_cast_with_colourless_mana_for_a_coloured((Box::new(CacklingCounterpart), "Cackling Counterpart", false));
    cackling_counterpart_is_not_cast_at_the_other_players_creature: is_not_cast_at((Box::new(CacklingCounterpart), Permanent::Creature, FIRST, 1));
    cackling_counterpart_cast_by_the_second_player_is_not_cast_at_the_first_players_creature: is_not_cast_at((Box::new(CacklingCounterpart), Permanent::Creature, SECOND, 0));
    cackling_counterpart_is_not_cast_at_your_artifact: is_not_cast_at((Box::new(CacklingCounterpart), Permanent::Artifact, FIRST, 0));
    cackling_counterpart_is_not_cast_at_your_land: is_not_cast_at((Box::new(CacklingCounterpart), Permanent::Land, FIRST, 0));
    cackling_counterpart_is_not_cast_at_your_planeswalker: is_not_cast_at((Box::new(CacklingCounterpart), Permanent::Planeswalker, FIRST, 0));
}

/// The cast `cast` of `spell` is begun and the engine asks its caster
/// which cards of their own graveyard to exile for its additional cost
/// (CR 601.2b): each of `there` and no other card, at least `least` of
/// them and at most `most`. It asks that player and no one else, and
/// nothing is paid yet: the whole game is `before`, but that its caster is
/// asked.
fn is_asked_what_to_exile(state: &mut GameState, registry: &CardRegistry, before: &Everything, cast: Action, there: &[ObjectId], (least, most): (usize, usize)) {
    use crate::state::{AwaitingAction, ResolutionChoiceKind};
    let Action::CastSpell { object_id: spell, .. } = cast else { panic!("a cast") };
    let caster = state.priority_player.expect("the caster has priority");
    play(state, registry, &cast);
    std::mem::forget(cast);
    match &state.awaiting_action {
        Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseExileFromGraveyard { options, min, max, source_id, .. }, .. }) => {
            assert!(*player == caster && *source_id == spell && *min == least && *max == most);
            assert!(options.len() == there.len());
            for id in there {
                assert!(options.contains(id));
            }
        }
        _ => panic!("the engine asks which cards to exile"),
    }
    let mut asking = *before;
    asking.asked = true;
    assert!(the_same(&everything(state, registry), &asking));
}

/// That question answered with `named`: those cards are exiled, the mana
/// is paid and the spell is on the stack, and its caster has priority. No
/// other player has had it since the cast was begun, so none could take a
/// card of the graveyard out from under it (Corpse Lunge, 2013-04-15:
/// "Players can only respond once this spell has been cast and all its
/// costs have been paid. No one can try to otherwise remove the creature
/// card you exiled in order to prevent you from casting this spell.").
/// The whole game is then `expected` with the spell on the stack, and
/// `expected` is left as the game with the cards gone and the spell not
/// yet accounted for.
fn is_cast_exiling(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, spell: ObjectId, by: u8, named: &[ObjectId]) {
    let answer = Action::ResolveChoice { choice: crate::actions::ResolvedChoice::ChosenExileSet(named.to_vec()) };
    play(state, registry, &answer);
    std::mem::forget(answer);
    for id in named {
        expected.goes_to(*id, Zone::Exile);
        expected.leaves_the_graveyard(*id, by);
    }
    is_on_the_stack(state, registry, expected, spell, by);
}

/// `spell`, cast by the player `by` with all the mana in their pool, is on
/// top of the stack and they have priority (CR 601.2i, 117.3c): the whole
/// game is `expected` but for that. Cast from their graveyard, it is no
/// longer there (601.2a).
fn is_on_the_stack(state: &GameState, registry: &CardRegistry, expected: &Everything, spell: ObjectId, by: u8) {
    let mut now = *expected;
    if now.of(spell).zone == Zone::Graveyard {
        now.leaves_the_graveyard(spell, by);
    }
    now.of(spell).zone = Zone::Stack;
    now.stack += 1;
    now.players[usize::from(by)].mana = 0;
    now.priority = Some(PlayerId(by));
    assert!(the_same(&everything(state, registry), &now));
    assert!(state.stack.last().expect("a spell").as_spell() == Some(spell));
}

/// That question answered with `named`, which is not what it asks for:
/// the cast is undone (CR 734.1) and the whole game is as it was before.
fn is_undone_by_the_answer(state: &mut GameState, registry: &CardRegistry, before: &Everything, named: &[ObjectId]) {
    let answer = Action::ResolveChoice { choice: crate::actions::ResolvedChoice::ChosenExileSet(named.to_vec()) };
    play(state, registry, &answer);
    std::mem::forget(answer);
    assert!(state.awaiting_action.is_none() && state.stack.is_empty());
    assert!(the_same(&everything(state, registry), before));
}

/// A card of `card` in the graveyard of the player `whose` names, the
/// newest there.
fn a_buried_card(state: &mut GameState, registry: &CardRegistry, card: CardId, whose: u8) -> ObjectId {
    let id = state.create_card(card, PlayerId(whose), Zone::Graveyard, registry);
    if whose == 0 {
        state.players[0].graveyard_order.push(id);
    } else {
        state.players[1].graveyard_order.push(id);
    }
    id
}

/// A creature card of that power and of toughness 4: what is read of it
/// is its power and not its toughness.
fn a_creature_card_of_power(power: i32) -> Plain {
    let name = match power {
        -1 => "Plain Creature of Power -1",
        0 => "Plain Creature of Power 0",
        3 => "Plain Creature of Power 3",
        5 => "Plain Creature of Power 5",
        6 => "Plain Creature of Power 6",
        _ => panic!("a power of the rows"),
    };
    Plain { name, power: Some(power), toughness: Some(4), ..A_CREATURE_CARD }
}

/// A 3/6 creature card with lifelink and deathtouch. Damage dealt by it
/// has its controller, or its owner in a zone where it has none, gain that
/// much life (CR 702.15b), and destroys a creature dealt any of it
/// (702.2b, 704.5h). Damage a spell deals does neither: the spell is the
/// object that deals it (120.1), whatever card was exiled for it and
/// whatever creature it is dealt to.
const A_CARD_WITH_LIFELINK_AND_DEATHTOUCH: Plain = Plain {
    name: "Plain Creature with Lifelink and Deathtouch", power: Some(3), toughness: Some(6),
    keywords: &[crate::types::Keyword::Lifelink, crate::types::Keyword::Deathtouch], ..A_CREATURE_CARD
};

/// A spell whose one target is "target creature", in the hand of the first
/// player in their main phase with the mana of its cost. On the battlefield
/// are a creature of theirs and two of the other player's, and an artifact,
/// an enchantment, a land and a planeswalker of the other player's; there
/// is a creature card in each graveyard, in each hand and in exile. The
/// engine offers its cast at each of the three creatures and at nothing
/// else (CR 601.2c): no other permanent, no card and no player.
fn is_offered_at_each_creature_and_at_nothing_else(card: Box<dyn CardBehavior>) {
    let (mut registry, mut state, card) = board(card);
    let mut creatures = [None; 3];
    for (at, (kind, whose)) in [(Permanent::Creature, 0), (Permanent::Black, 1), (Permanent::Flier, 1)].into_iter().enumerate() {
        creatures[at] = Some(a_permanent(&mut state, &mut registry, kind, (whose, whose)));
    }
    for kind in [Permanent::Artifact, Permanent::Enchantment, Permanent::Land, Permanent::Planeswalker] {
        a_permanent(&mut state, &mut registry, kind, (1, 1));
    }
    for whose in 0..2 {
        enters::in_the_graveyard(&mut state, &mut registry, A_CREATURE_CARD, whose);
        a_card_of(&mut state, &mut registry, A_CREATURE_CARD, whose, Zone::Hand);
        a_card_of(&mut state, &mut registry, A_CREATURE_CARD, whose, Zone::Exile);
    }
    let spell = a_spell(&mut state, &registry, card, FIRST);

    let legal = crate::engine::legal_actions(&state, &registry);
    let (mut at_each, mut others) = ([0; 3], 0);
    for action in &legal.actions {
        if let Action::CastSpell { object_id, targets, .. } = action {
            if *object_id != spell {
                continue;
            }
            let mut found = false;
            for (at, creature) in creatures.iter().enumerate() {
                if targets.len() == 1 && targets[0] == Target::Object(creature.expect("made")) {
                    at_each[at] += 1;
                    found = true;
                }
            }
            others += usize::from(!found);
        }
    }
    assert!(at_each == [1, 1, 1] && others == 0);
    std::mem::forget((registry, state, legal));
}

/// What dealt `target` damage, if it is still on the battlefield: `spell`
/// and no other object (CR 120.1), or, `damage` being 0, nothing at all
/// (120.8). How much it was dealt is for its caller to say.
fn is_dealt_damage_by(state: &GameState, target: ObjectId, spell: ObjectId, damage: u32) {
    let target = state.get_object(target).expect("still an object");
    if target.zone == Zone::Battlefield {
        assert!(target.damaged_by.len() == usize::from(damage > 0));
        assert!(damage == 0 || target.damaged_by[0] == spell);
    }
}

/// What Corpse Lunge is cast at and the card exiled for it, or named as
/// one to exile.
#[derive(Clone, Copy, PartialEq)]
enum Lunge {
    /// Exiling a creature card of that power.
    Exiling(i32),
    /// The same, cast at its caster's own creature.
    AtItsCastersOwnCreature(i32),
    /// Exiling the older of the two creature cards, the 2/2, the other
    /// of power 3.
    ExilingTheOlderCard,
    /// Exiling a 3/6 with lifelink and deathtouch, cast at another.
    ExilingACardWithLifelinkAndDeathtouch,
    /// Exiling a Boneyard Wurm, whose power is a count of the creature
    /// cards in its owner's graveyard: itself and one other.
    ExilingABoneyardWurm,
    /// Exiling a Sturmgeist, whose power is a count of the cards in its
    /// owner's hand: two, Corpse Lunge on the stack and not among them.
    ExilingASturmgeist,
    /// Its target destroyed in response (Doom Blade).
    ItsTargetGoneInResponse,
    NotExilingASorceryCard,
    NotExilingTheOtherPlayersCard,
    NotExilingTwoCards,
    NotExilingNoCard,
    /// Cast with no creature card in its caster's graveyard.
    NotWithNoCreatureCard,
    NotAtAnArtifact,
    NotAtAPlayer,
    /// With three mana, none of it black.
    NotForManaOfNoColour,
}

/// Corpse Lunge, "As an additional cost to cast this spell, exile a
/// creature card from your graveyard." and "Corpse Lunge deals damage
/// equal to the exiled card's power to target creature.", cast by
/// `cast.by` at a 2/6 creature, beside which its controller has another.
/// Its caster's graveyard is a sorcery card, a creature card, a 2/2, and
/// the creature card to be exiled; the other player's is a creature card;
/// and a creature card of its caster's of power 4 is in exile from before.
///
/// The engine asks its caster for one of the two creature cards of their
/// own graveyard and offers no other card ([`is_asked_what_to_exile`];
/// 2013-04-15: "You must exile exactly one creature card from your
/// graveyard to cast this spell; you cannot cast it without exiling a
/// creature card, and you cannot exile additional creature cards."), and
/// the card named is in exile as the spell goes on the stack
/// ([`is_cast_exiling`]). The whole game after it resolves is the game
/// before with that card in exile, damage equal to its power marked on
/// the creature, and the spell resolved: nothing else, and nothing to the
/// creature beside it. A creature dealt lethal damage is destroyed (CR
/// 704.5g), and damage of 0 or less is none (120.8, 107.1b).
///
/// "Corpse Lunge deals damage": Corpse Lunge does and not the card exiled
/// for it ([`is_dealt_damage_by`]), so with lifelink and deathtouch on that
/// card, and on the creature it is cast at, no player gains life and the
/// creature dealt 3 damage, of toughness 6, is not destroyed (120.1,
/// 702.15b, 702.2b).
///
/// The power is the card's as it last existed in the graveyard
/// (Corpse Explosion, whose words are the same, 2022-04-29: "Use the
/// card's power as it last existed in the graveyard to determine how much
/// damage is dealt."), an ability that defines it working there too
/// (604.3): Boneyard Wurm counts itself (2018-12-07), and Sturmgeist
/// counts a hand Corpse Lunge has left for the stack (601.2a).
///
/// The target destroyed in response, the spell does not resolve (608.2b):
/// it is put into its owner's graveyard and the card exiled stays in
/// exile. An answer of the sorcery card, of the other player's creature
/// card, of both creature cards or of no card undoes the cast (734.1).
/// With no creature card in its caster's graveyard, at an artifact, at a
/// player or for {3} it is not cast at all.
fn corpse_lunge((how, cast): (Lunge, Cast)) {
    let by = cast.by;
    let (mut registry, mut state, card) = board(Box::new(crate::cards::isd::corpse_lunge::CorpseLunge));
    let blade = registry.the_card(Box::new(crate::cards::doom_blade::DoomBlade));
    let whose = if matches!(how, Lunge::AtItsCastersOwnCreature(_)) { by } else { 1 - by };
    let target = if how == Lunge::ExilingACardWithLifelinkAndDeathtouch {
        a_card_of(&mut state, &mut registry, A_CARD_WITH_LIFELINK_AND_DEATHTOUCH, whose, Zone::Battlefield)
    } else {
        a_permanent(&mut state, &mut registry, Permanent::Stout, (whose, whose))
    };
    a_permanent(&mut state, &mut registry, Permanent::Stout, (whose, whose));
    a_card_of(&mut state, &mut registry, Permanent::Monstrous.card(), by, Zone::Exile);
    let artifact = a_permanent(&mut state, &mut registry, Permanent::Artifact, (1 - by, 1 - by));
    let sorcery = enters::in_the_graveyard(&mut state, &mut registry, A_SORCERY_CARD, by);
    let theirs = enters::in_the_graveyard(&mut state, &mut registry, Permanent::Monstrous.card(), 1 - by);
    let mut dead = Vec::with_capacity(2);
    if how != Lunge::NotWithNoCreatureCard {
        dead.push(enters::in_the_graveyard(&mut state, &mut registry, A_CREATURE_CARD, by));
        dead.push(match how {
            Lunge::ExilingABoneyardWurm => {
                let wurm = registry.the_card(Box::new(crate::cards::isd::boneyard_wurm::BoneyardWurm));
                a_buried_card(&mut state, &registry, wurm, by)
            }
            Lunge::ExilingASturmgeist => {
                let geist = registry.the_card(Box::new(crate::cards::isd::sturmgeist::Sturmgeist));
                let geist = a_buried_card(&mut state, &registry, geist, by);
                a_card_of(&mut state, &mut registry, A_CREATURE_CARD, by, Zone::Hand);
                a_card_of(&mut state, &mut registry, A_SORCERY_CARD, by, Zone::Hand);
                geist
            }
            Lunge::Exiling(power) | Lunge::AtItsCastersOwnCreature(power) => {
                enters::in_the_graveyard(&mut state, &mut registry, a_creature_card_of_power(power), by)
            }
            Lunge::ExilingACardWithLifelinkAndDeathtouch => {
                enters::in_the_graveyard(&mut state, &mut registry, A_CARD_WITH_LIFELINK_AND_DEATHTOUCH, by)
            }
            _ => enters::in_the_graveyard(&mut state, &mut registry, a_creature_card_of_power(3), by),
        });
    }
    let spell = a_spell(&mut state, &registry, card, cast);
    let response = if how == Lunge::ItsTargetGoneInResponse { Some(holds(&mut state, &registry, blade, PlayerId(1 - by))) } else { None };
    let mut expected = everything(&state, &registry);

    let at = match how {
        Lunge::NotAtAnArtifact => Target::Object(artifact),
        Lunge::NotAtAPlayer => Target::Player(PlayerId(1 - by)),
        _ => Target::Object(target),
    };
    if how == Lunge::NotForManaOfNoColour {
        has_only_mana_of_no_colour(&mut state, PlayerId(by), oracle::cost("Corpse Lunge"));
    }
    if matches!(how, Lunge::NotWithNoCreatureCard | Lunge::NotAtAnArtifact | Lunge::NotAtAPlayer | Lunge::NotForManaOfNoColour) {
        cast_is_refused(&mut state, &registry, spell, vec![at]);
        std::mem::forget((registry, state, dead));
        return;
    }
    let action = the_cast(&state, &registry, spell, vec![at]);
    is_asked_what_to_exile(&mut state, &registry, &expected, action, &dead, (1, 1));
    let named = match how {
        Lunge::NotExilingASorceryCard => vec![sorcery],
        Lunge::NotExilingTheOtherPlayersCard => vec![theirs],
        Lunge::NotExilingTwoCards => vec![dead[0], dead[1]],
        Lunge::NotExilingNoCard => Vec::new(),
        Lunge::ExilingTheOlderCard => vec![dead[0]],
        _ => vec![dead[1]],
    };
    if matches!(how, Lunge::NotExilingASorceryCard | Lunge::NotExilingTheOtherPlayersCard | Lunge::NotExilingTwoCards | Lunge::NotExilingNoCard) {
        is_undone_by_the_answer(&mut state, &registry, &expected, &named);
        std::mem::forget((registry, state, dead, named));
        return;
    }
    is_cast_exiling(&mut state, &registry, &mut expected, spell, by, &named);

    if let Some(response) = response {
        play(&mut state, &registry, &Action::PassPriority);
        assert!(state.priority_player == Some(PlayerId(1 - by)));
        casts(&mut state, &registry, response, vec![Target::Object(target)]);
        assert!(state.stack.len() == 2 && state.stack[1].as_spell() == Some(response));
        all_pass(&mut state, &registry);
        assert!(state.stack.len() == 1 && state.stack[0].as_spell() == Some(spell));
        expected.players[usize::from(1 - by)].mana = 0;
        expected.is_buried(target, whose);
        expected.is_buried(response, 1 - by);
        expected.a_creature_died = true;
    }
    all_pass(&mut state, &registry);

    let damage = match how {
        Lunge::Exiling(power) | Lunge::AtItsCastersOwnCreature(power) => u32::try_from(power).unwrap_or(0),
        Lunge::ExilingTheOlderCard | Lunge::ExilingABoneyardWurm | Lunge::ExilingASturmgeist => 2,
        Lunge::ExilingACardWithLifelinkAndDeathtouch => 3,
        _ => 0,
    };
    if damage >= 6 {
        expected.is_buried(target, whose);
        expected.a_creature_died = true;
    } else {
        expected.of(target).damage = damage;
    }
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));
    is_dealt_damage_by(&state, target, spell, damage);
    std::mem::forget((registry, state, dead, named));
}

through_the_stack! {
    corpse_lunge_deals_the_power_of_the_creature_card_exiled: corpse_lunge((Lunge::Exiling(3), FIRST));
    corpse_lunge_cast_by_the_second_player_deals_the_power_of_the_creature_card_they_exile: corpse_lunge((Lunge::Exiling(3), SECOND));
    corpse_lunge_deals_damage_to_its_casters_own_creature: corpse_lunge((Lunge::AtItsCastersOwnCreature(3), FIRST));
    corpse_lunge_exiling_a_card_of_power_five_does_not_destroy_a_creature_of_toughness_six: corpse_lunge((Lunge::Exiling(5), FIRST));
    corpse_lunge_exiling_a_card_of_power_six_destroys_a_creature_of_toughness_six: corpse_lunge((Lunge::Exiling(6), FIRST));
    corpse_lunge_exiling_a_card_of_power_zero_deals_no_damage: corpse_lunge((Lunge::Exiling(0), FIRST));
    corpse_lunge_exiling_a_card_of_power_less_than_zero_deals_no_damage: corpse_lunge((Lunge::Exiling(-1), FIRST));
    corpse_lunge_exiling_the_older_of_two_creature_cards_deals_the_power_of_that_one: corpse_lunge((Lunge::ExilingTheOlderCard, FIRST));
    corpse_lunge_exiling_a_card_with_lifelink_and_deathtouch_deals_the_damage_itself: corpse_lunge((Lunge::ExilingACardWithLifelinkAndDeathtouch, FIRST));
    corpse_lunge_exiling_a_boneyard_wurm_counts_it_among_the_creature_cards_of_the_graveyard: corpse_lunge((Lunge::ExilingABoneyardWurm, FIRST));
    corpse_lunge_exiling_a_sturmgeist_counts_the_hand_it_has_left: corpse_lunge((Lunge::ExilingASturmgeist, FIRST));
    corpse_lunge_its_target_destroyed_in_response_deals_nothing_and_the_card_stays_exiled: corpse_lunge((Lunge::ItsTargetGoneInResponse, FIRST));
    corpse_lunge_does_not_exile_a_sorcery_card: corpse_lunge((Lunge::NotExilingASorceryCard, FIRST));
    corpse_lunge_does_not_exile_the_other_players_creature_card: corpse_lunge((Lunge::NotExilingTheOtherPlayersCard, FIRST));
    corpse_lunge_does_not_exile_two_creature_cards: corpse_lunge((Lunge::NotExilingTwoCards, FIRST));
    corpse_lunge_is_not_cast_exiling_no_card: corpse_lunge((Lunge::NotExilingNoCard, FIRST));
    corpse_lunge_is_not_cast_with_no_creature_card_in_its_casters_graveyard: corpse_lunge((Lunge::NotWithNoCreatureCard, FIRST));
    corpse_lunge_is_not_cast_at_an_artifact: corpse_lunge((Lunge::NotAtAnArtifact, FIRST));
    corpse_lunge_is_not_cast_at_a_player: corpse_lunge((Lunge::NotAtAPlayer, FIRST));
    corpse_lunge_is_not_cast_at_anything_but_a_creature: is_offered_at_each_creature_and_at_nothing_else(Box::new(crate::cards::isd::corpse_lunge::CorpseLunge));
    corpse_lunge_is_not_cast_for_mana_of_no_colour: corpse_lunge((Lunge::NotForManaOfNoColour, FIRST));
}

/// How many cards Harvest Pyre exiles and what it is cast at, or what is
/// named as the cards to exile.
#[derive(Clone, Copy, PartialEq)]
enum Pyre {
    /// Exiling these of the four cards of its caster's graveyard.
    Exiling(&'static [usize]),
    /// The same, cast at a 2/2 creature.
    AtASmallCreature(&'static [usize]),
    /// The same, cast at its caster's own creature.
    AtItsCastersOwnCreature(&'static [usize]),
    /// Exiling two, one of them a creature card with lifelink and
    /// deathtouch, cast at another such creature.
    ExilingACardWithLifelinkAndDeathtouch,
    /// Cast with no card in its caster's graveyard.
    WithNoCardThere,
    /// Exiling two, its target destroyed in response (Doom Blade).
    ItsTargetGoneInResponse,
    NotExilingTheSameCardTwice,
    NotExilingTheOtherPlayersCard,
    NotExilingItself,
    NotAtAnArtifact,
    NotAtAPlayer,
    /// With two mana, neither of them red.
    NotForManaOfNoColour,
}

/// Harvest Pyre, "As an additional cost to cast this spell, exile X cards
/// from your graveyard." and "Harvest Pyre deals X damage to target
/// creature.", cast by `cast.by` at a 2/6 creature, beside which its
/// controller has another. Its caster's graveyard is a creature card, a
/// sorcery card, a land card and an instant card; the other player's is a
/// creature card; and a creature card of its caster's is in exile from
/// before, which X does not count.
///
/// X is its caster's to choose as they cast it (CR 107.3a, 601.2b): the
/// engine asks them for any number of the four cards of their own
/// graveyard, from none to all of them, and offers no other card
/// ([`is_asked_what_to_exile`]); Harvest Pyre is not one of them. The
/// cards named are in exile as the spell goes on the stack
/// ([`is_cast_exiling`]). The whole game after it resolves is the game
/// before with those cards in exile, X damage marked on the creature,
/// and the spell resolved: nothing else, and nothing to the creature
/// beside it. A creature dealt lethal damage is destroyed (704.5g); X of
/// 0 deals no damage (120.8). With no card there X is 0 and nothing is
/// asked.
///
/// "Harvest Pyre deals X damage": Harvest Pyre does and not a card exiled
/// for it ([`is_dealt_damage_by`]), so with lifelink and deathtouch on one
/// of them, and on the creature it is cast at, no player gains life and the
/// creature dealt 2 damage, of toughness 6, is not destroyed (120.1,
/// 702.15b, 702.2b).
///
/// The target destroyed in response, the spell does not resolve (608.2b):
/// it is put into its owner's graveyard and the cards exiled stay in
/// exile. An answer of one card twice, of the other player's card or of
/// Harvest Pyre itself undoes the cast (734.1). At an artifact, at a
/// player or for {2} it is not cast at all.
fn harvest_pyre((how, cast): (Pyre, Cast)) {
    let by = cast.by;
    let (mut registry, mut state, card) = board(Box::new(crate::cards::isd::harvest_pyre::HarvestPyre));
    let blade = registry.the_card(Box::new(crate::cards::doom_blade::DoomBlade));
    let whose = if matches!(how, Pyre::AtItsCastersOwnCreature(_)) { by } else { 1 - by };
    let (kind, toughness) = if matches!(how, Pyre::AtASmallCreature(_)) { (Permanent::Creature, 2) } else { (Permanent::Stout, 6) };
    let lifelink = how == Pyre::ExilingACardWithLifelinkAndDeathtouch;
    let target = if lifelink {
        a_card_of(&mut state, &mut registry, A_CARD_WITH_LIFELINK_AND_DEATHTOUCH, whose, Zone::Battlefield)
    } else {
        a_permanent(&mut state, &mut registry, kind, (whose, whose))
    };
    a_permanent(&mut state, &mut registry, Permanent::Stout, (whose, whose));
    a_card_of(&mut state, &mut registry, Permanent::Monstrous.card(), by, Zone::Exile);
    let artifact = a_permanent(&mut state, &mut registry, Permanent::Artifact, (1 - by, 1 - by));
    let theirs = enters::in_the_graveyard(&mut state, &mut registry, A_CREATURE_CARD, 1 - by);
    let mut there = Vec::with_capacity(4);
    if how != Pyre::WithNoCardThere {
        for plain in [if lifelink { A_CARD_WITH_LIFELINK_AND_DEATHTOUCH } else { A_CREATURE_CARD }, A_SORCERY_CARD, Permanent::Land.card(), AN_INSTANT_CARD] {
            there.push(enters::in_the_graveyard(&mut state, &mut registry, plain, by));
        }
    }
    let spell = a_spell(&mut state, &registry, card, cast);
    let response = if how == Pyre::ItsTargetGoneInResponse { Some(holds(&mut state, &registry, blade, PlayerId(1 - by))) } else { None };
    let mut expected = everything(&state, &registry);

    let at = match how {
        Pyre::NotAtAnArtifact => Target::Object(artifact),
        Pyre::NotAtAPlayer => Target::Player(PlayerId(1 - by)),
        _ => Target::Object(target),
    };
    if how == Pyre::NotForManaOfNoColour {
        has_only_mana_of_no_colour(&mut state, PlayerId(by), oracle::cost("Harvest Pyre"));
    }
    if matches!(how, Pyre::NotAtAnArtifact | Pyre::NotAtAPlayer | Pyre::NotForManaOfNoColour) {
        cast_is_refused(&mut state, &registry, spell, vec![at]);
        std::mem::forget((registry, state, there));
        return;
    }
    let action = the_cast(&state, &registry, spell, vec![at]);
    let mut named = Vec::with_capacity(4);
    if how == Pyre::WithNoCardThere {
        play(&mut state, &registry, &action);
        std::mem::forget(action);
        is_on_the_stack(&state, &registry, &expected, spell, by);
    } else {
        is_asked_what_to_exile(&mut state, &registry, &expected, action, &there, (0, 4));
        match how {
            Pyre::Exiling(which) | Pyre::AtASmallCreature(which) | Pyre::AtItsCastersOwnCreature(which) => {
                for at in which {
                    named.push(there[*at]);
                }
            }
            Pyre::ItsTargetGoneInResponse | Pyre::ExilingACardWithLifelinkAndDeathtouch => named.extend_from_slice(&[there[0], there[1]]),
            Pyre::NotExilingTheSameCardTwice => named.extend_from_slice(&[there[1], there[1]]),
            Pyre::NotExilingTheOtherPlayersCard => named.push(theirs),
            Pyre::NotExilingItself => named.push(spell),
            _ => panic!("not asked"),
        }
        if matches!(how, Pyre::NotExilingTheSameCardTwice | Pyre::NotExilingTheOtherPlayersCard | Pyre::NotExilingItself) {
            is_undone_by_the_answer(&mut state, &registry, &expected, &named);
            std::mem::forget((registry, state, there, named));
            return;
        }
        is_cast_exiling(&mut state, &registry, &mut expected, spell, by, &named);
    }

    let mut damage = u32::try_from(named.len()).expect("a few");
    if let Some(response) = response {
        play(&mut state, &registry, &Action::PassPriority);
        assert!(state.priority_player == Some(PlayerId(1 - by)));
        casts(&mut state, &registry, response, vec![Target::Object(target)]);
        assert!(state.stack.len() == 2 && state.stack[1].as_spell() == Some(response));
        all_pass(&mut state, &registry);
        assert!(state.stack.len() == 1 && state.stack[0].as_spell() == Some(spell));
        expected.players[usize::from(1 - by)].mana = 0;
        expected.is_buried(target, whose);
        expected.is_buried(response, 1 - by);
        expected.a_creature_died = true;
        damage = 0;
    }
    all_pass(&mut state, &registry);

    if damage >= toughness {
        expected.is_buried(target, whose);
        expected.a_creature_died = true;
    } else {
        expected.of(target).damage = damage;
    }
    expected.has_resolved(spell, cast, state.active_player);
    assert!(the_same(&everything(&state, &registry), &expected));
    is_dealt_damage_by(&state, target, spell, damage);
    std::mem::forget((registry, state, there, named));
}

through_the_stack! {
    harvest_pyre_exiling_two_cards_deals_two_damage: harvest_pyre((Pyre::Exiling(&[1, 2]), FIRST));
    harvest_pyre_cast_by_the_second_player_exiling_two_cards_deals_two_damage: harvest_pyre((Pyre::Exiling(&[1, 2]), SECOND));
    harvest_pyre_exiling_no_card_deals_no_damage: harvest_pyre((Pyre::Exiling(&[]), FIRST));
    harvest_pyre_exiling_the_land_card_deals_one_damage: harvest_pyre((Pyre::Exiling(&[2]), FIRST));
    harvest_pyre_exiling_every_card_there_deals_four_damage: harvest_pyre((Pyre::Exiling(&[0, 1, 2, 3]), FIRST));
    harvest_pyre_with_no_card_in_its_casters_graveyard_deals_no_damage: harvest_pyre((Pyre::WithNoCardThere, FIRST));
    harvest_pyre_exiling_two_cards_destroys_a_creature_of_toughness_two: harvest_pyre((Pyre::AtASmallCreature(&[0, 3]), FIRST));
    harvest_pyre_exiling_one_card_does_not_destroy_a_creature_of_toughness_two: harvest_pyre((Pyre::AtASmallCreature(&[0]), FIRST));
    harvest_pyre_exiling_a_card_with_lifelink_and_deathtouch_deals_the_damage_itself: harvest_pyre((Pyre::ExilingACardWithLifelinkAndDeathtouch, FIRST));
    harvest_pyre_deals_damage_to_its_casters_own_creature: harvest_pyre((Pyre::AtItsCastersOwnCreature(&[0, 1, 3]), FIRST));
    harvest_pyre_its_target_destroyed_in_response_deals_nothing_and_the_cards_stay_exiled: harvest_pyre((Pyre::ItsTargetGoneInResponse, FIRST));
    harvest_pyre_does_not_exile_one_card_twice: harvest_pyre((Pyre::NotExilingTheSameCardTwice, FIRST));
    harvest_pyre_does_not_exile_the_other_players_card: harvest_pyre((Pyre::NotExilingTheOtherPlayersCard, FIRST));
    harvest_pyre_does_not_exile_itself: harvest_pyre((Pyre::NotExilingItself, FIRST));
    harvest_pyre_is_not_cast_at_an_artifact: harvest_pyre((Pyre::NotAtAnArtifact, FIRST));
    harvest_pyre_is_not_cast_at_a_player: harvest_pyre((Pyre::NotAtAPlayer, FIRST));
    harvest_pyre_is_not_cast_at_anything_but_a_creature: is_offered_at_each_creature_and_at_nothing_else(Box::new(crate::cards::isd::harvest_pyre::HarvestPyre));
    harvest_pyre_is_not_cast_for_mana_of_no_colour: harvest_pyre((Pyre::NotForManaOfNoColour, FIRST));
}

use crate::cards::isd::past_in_flames::PastInFlames;

/// The cast of `spell` from its owner's graveyard for `cost` (CR 702.34a,
/// "You may cast this card from your graveyard if the resulting spell is
/// an instant or sorcery spell by paying [cost] rather than paying its
/// mana cost"): flashback it has gained, or the flashback it prints.
fn with_flashback_for(spell: ObjectId, targets: Vec<Target>, cost: &[ManaSymbol]) -> Action {
    let cost = crate::types::ManaCost::new(cost.to_vec());
    Action::CastSpell { object_id: spell, targets, sacrifice: None, exile_count: None, exile_ids: Vec::new(), alternative_cost: Some(cost), tap_plan: Vec::new() }
}

/// The mana `cost` asks for, in the empty pool of the player `by` names.
fn has_the_mana(state: &mut GameState, expected: &mut Everything, by: u8, cost: &[ManaSymbol]) {
    assert!(state.players[usize::from(by)].mana_pool.total() == 0);
    mana_for_symbols(state, PlayerId(by), cost);
    expected.players[usize::from(by)].mana = state.players[usize::from(by)].mana_pool.total();
}

/// The player `by` names, with exactly the mana of `cost`, does not cast
/// `spell` from its owner's graveyard for it: nothing is done.
fn is_not_cast_from_the_graveyard(state: &mut GameState, registry: &CardRegistry, spell: ObjectId, targets: Vec<Target>, by: u8, cost: &[ManaSymbol]) {
    assert!(state.players[usize::from(by)].mana_pool.total() == 0 && state.priority_player == Some(PlayerId(by)));
    mana_for_symbols(state, PlayerId(by), cost);
    cast_is_refused_as(state, registry, with_flashback_for(spell, targets, cost));
}

/// The player `by` names casts `spell` from their graveyard for `cost`
/// with exactly that mana, and it is on the stack.
fn is_cast_from_the_graveyard(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, spell: ObjectId, targets: Vec<Target>, by: u8, cost: &[ManaSymbol]) {
    has_the_mana(state, expected, by, cost);
    let action = with_flashback_for(spell, targets, cost);
    play(state, registry, &action);
    std::mem::forget(action);
    is_on_the_stack(state, registry, expected, spell, by);
}

/// The player `by` names, who has priority and no mana in their pool, may
/// cast `spell` from their graveyard for each of `costs` and for nothing
/// else (CR 601.2b, 118.9): with nine mana of each colour and nine of none
/// in their pool every cast of it the engine offers is for one of them, and
/// each of them is offered; and with none in it no cast of it is. Their
/// pool is empty after, and nothing has been done.
fn may_be_cast_for(state: &mut GameState, registry: &CardRegistry, spell: ObjectId, by: u8, costs: &[&[ManaSymbol]]) {
    use ManaType::{Black, Blue, Colorless, Green, Red, White};
    assert!(state.priority_player == Some(PlayerId(by)) && state.players[usize::from(by)].mana_pool.total() == 0);
    for rich in [false, true] {
        if rich {
            for kind in [White, Blue, Black, Red, Green, Colorless] {
                state.players[usize::from(by)].mana_pool.add(kind, 9);
            }
        }
        let legal = crate::engine::legal_actions(state, registry);
        let mut offered = 0;
        for action in &legal.actions {
            if let Action::CastSpell { object_id, alternative_cost, .. } = action {
                if *object_id == spell {
                    let cost = alternative_cost.as_ref().expect("a cast from the graveyard names what it is for");
                    let at = costs.iter().position(|c| *c == cost.symbols.as_slice()).expect("one of its costs");
                    offered |= 1 << at;
                }
            }
        }
        std::mem::forget(legal);
        assert!(offered == if rich { (1 << costs.len()) - 1 } else { 0 });
    }
    state.players[usize::from(by)].mana_pool.empty();
}

/// `spell` is on the stack and nothing else is, cast with flashback it has
/// gained. Each player passes and it resolves: `expected` is changed to
/// the game with the mana spent and the spell in exile (CR 702.34a, "If
/// the flashback cost was paid, exile this card instead of putting it
/// anywhere else any time it would leave the stack."), where it has that
/// flashback no longer (400.7; Runic Repetition, 2011-09-22: "An effect
/// that gives flashback to an instant or sorcery card in your graveyard
/// stops applying once that card has left the stack.").
fn resolves_and_is_exiled(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, spell: ObjectId, by: u8) {
    assert!(state.stack.len() == 1);
    all_pass(state, registry);
    assert!(state.stack.is_empty());
    expected.has_resolved(spell, Cast { by, flashback: true }, state.active_player);
    expected.effects_until_end_of_turn -= 1;
}

/// `spell` is cast from the hand of the player `by` names for the cost its
/// Oracle prints, with exactly that mana, and resolves: `expected` is
/// changed to the game with the mana spent and the spell in their
/// graveyard. The stack was empty.
fn is_cast_from_hand_and_resolves(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, spell: ObjectId, targets: Vec<Target>, by: u8, cost: &[ManaSymbol]) {
    has_the_mana(state, expected, by, cost);
    casts(state, registry, spell, targets);
    is_on_the_stack(state, registry, expected, spell, by);
    all_pass(state, registry);
    expected.has_resolved(spell, Cast { by, flashback: false }, state.active_player);
}

/// A card in its owner's graveyard that gains flashback there (Past in
/// Flames, Snapcaster Mage), and how they then cast it, or do not.
#[derive(Clone, Copy, PartialEq)]
enum Regained {
    /// Lightning Bolt, an instant, for {R}.
    TheInstant,
    /// Divination, a sorcery, for {2}{U}.
    TheSorcery,
    TheSorceryNotForOneManaLess,
    /// Not while an instant is on the stack (CR 307.1).
    TheSorceryNotWithASpellOnTheStack,
    /// Countered as it is on the stack (Counterspell).
    TheInstantCountered,
    /// Cast at a creature that is destroyed in response (Doom Blade).
    TheInstantItsTargetGone,
    /// In the end step of the turn.
    TheInstantInTheEndStep,
    TheSorceryNotInTheEndStep,
    /// In the upkeep of the turn after.
    TheInstantNotInTheNextTurn,
    /// Think Twice, that has flashback {2}{U} besides, for {1}{U}.
    ThinkTwiceForItsManaCost,
    ThinkTwiceForTheFlashbackCostItPrints,
    /// Think Twice cast for {1}{U}, returned from exile to its owner's
    /// hand (Runic Repetition), and cast from there.
    ThinkTwiceNotOnceMore,
    /// Devil's Play, that costs {X}{R}, with X as 2.
    DevilsPlay,
    /// Spells with additional costs: a creature card exiled, X cards
    /// exiled, a creature sacrificed.
    CorpseLunge,
    /// The same, once a first cast of it has been undone.
    CorpseLungeOnceUndone,
    HarvestPyre,
    AltarsReap,
    /// Blasphemous Act, that costs {1} less for each creature.
    BlasphemousAct,
    /// A sorcery card with no mana cost.
    NotACardWithNoManaCost,
}

const A_CARD_WITH_NO_MANA_COST: Plain = Plain { name: "Plain Sorcery of No Mana Cost", cost: None, ..A_SORCERY_CARD };

impl Regained {
    /// How many cards of its owner's graveyard gain a flashback cost: that
    /// one, but a card with no mana cost gains none.
    fn costs_gained(self) -> usize {
        usize::from(self != Regained::NotACardWithNoManaCost)
    }

    /// Whether the row goes on to the end step of the turn, and so begins
    /// in the second main phase.
    fn is_of_the_end_step(self) -> bool {
        matches!(self, Regained::TheInstantInTheEndStep | Regained::TheSorceryNotInTheEndStep | Regained::TheInstantNotInTheNextTurn)
    }
}

/// The card that gains flashback, in the graveyard of the player `by`
/// names, and what is laid beside it for its cast: `beside` as
/// [`is_cast_again`] reads it.
#[derive(Clone, Copy)]
struct Laid {
    card: ObjectId,
    beside: [Option<ObjectId>; 3],
}

/// That board: the card, and what its cast asks for. Four cards in the
/// library of the player `by` names and one in the other player's.
fn is_laid(state: &mut GameState, registry: &mut CardRegistry, what: Regained, by: u8) -> Laid {
    a_library(state, registry, by, 4);
    a_library(state, registry, 1 - by, 1);
    let card = match what {
        Regained::NotACardWithNoManaCost => A_CARD_WITH_NO_MANA_COST.id_in(registry),
        Regained::TheInstant | Regained::TheInstantCountered | Regained::TheInstantItsTargetGone | Regained::TheInstantInTheEndStep | Regained::TheInstantNotInTheNextTurn => {
            registry.the_card(Box::new(LightningBolt))
        }
        Regained::TheSorcery | Regained::TheSorceryNotForOneManaLess | Regained::TheSorceryNotWithASpellOnTheStack | Regained::TheSorceryNotInTheEndStep => {
            registry.the_card(Box::new(Divination))
        }
        Regained::ThinkTwiceForItsManaCost | Regained::ThinkTwiceForTheFlashbackCostItPrints | Regained::ThinkTwiceNotOnceMore => {
            registry.the_card(Box::new(crate::cards::isd::think_twice::ThinkTwice))
        }
        Regained::DevilsPlay => registry.the_card(Box::new(crate::cards::isd::devils_play::DevilsPlay)),
        Regained::CorpseLunge | Regained::CorpseLungeOnceUndone => registry.the_card(Box::new(crate::cards::isd::corpse_lunge::CorpseLunge)),
        Regained::HarvestPyre => registry.the_card(Box::new(crate::cards::isd::harvest_pyre::HarvestPyre)),
        Regained::AltarsReap => registry.the_card(Box::new(crate::cards::isd::altars_reap::AltarsReap)),
        Regained::BlasphemousAct => registry.the_card(Box::new(crate::cards::isd::blasphemous_act::BlasphemousAct)),
    };
    let card = a_buried_card(state, registry, card, by);
    let mut beside = [None; 3];
    match what {
        Regained::TheSorceryNotWithASpellOnTheStack => {
            beside[0] = Some(a_card_of(state, registry, AN_INSTANT_CARD, by, Zone::Hand));
        }
        Regained::TheInstantCountered => {
            let counterspell = registry.the_card(Box::new(Counterspell));
            beside[0] = Some(state.create_card(counterspell, PlayerId(1 - by), Zone::Hand, registry));
        }
        Regained::TheInstantItsTargetGone => {
            let blade = registry.the_card(Box::new(crate::cards::doom_blade::DoomBlade));
            beside[0] = Some(state.create_card(blade, PlayerId(1 - by), Zone::Hand, registry));
            beside[1] = Some(a_permanent(state, registry, Permanent::Creature, (1 - by, 1 - by)));
        }
        Regained::ThinkTwiceNotOnceMore => {
            let repetition = registry.the_card(Box::new(crate::cards::isd::runic_repetition::RunicRepetition));
            beside[0] = Some(state.create_card(repetition, PlayerId(by), Zone::Hand, registry));
        }
        Regained::CorpseLunge | Regained::CorpseLungeOnceUndone => {
            beside[0] = Some(a_permanent(state, registry, Permanent::Stout, (1 - by, 1 - by)));
            beside[1] = Some(enters::in_the_graveyard(state, registry, a_creature_card_of_power(3), by));
        }
        Regained::HarvestPyre => {
            beside[0] = Some(a_permanent(state, registry, Permanent::Stout, (1 - by, 1 - by)));
            beside[1] = Some(enters::in_the_graveyard(state, registry, A_CREATURE_CARD, by));
            beside[2] = Some(enters::in_the_graveyard(state, registry, Permanent::Land.card(), by));
        }
        Regained::AltarsReap => {
            beside[0] = Some(a_permanent(state, registry, Permanent::Creature, (by, by)));
            beside[1] = Some(a_permanent(state, registry, Permanent::Stout, (by, by)));
        }
        Regained::BlasphemousAct => {
            beside[0] = Some(a_permanent(state, registry, Permanent::Stout, (1 - by, 1 - by)));
        }
        _ => {}
    }
    Laid { card, beside }
}

/// The card `laid` holds has gained flashback, its cost equal to its mana
/// cost, in the graveyard of the player `by` names: it is their main phase
/// with the stack empty, priority is theirs, their pool is empty, and the
/// game is `expected`. They cast it, or do not, as `what` says.
///
/// Cast for exactly its mana cost, "The flashback cost is equal to its
/// mana cost.", the card goes from the graveyard to the stack, and once it
/// has resolved it is in exile (CR 702.34a) and has done what it prints:
/// nothing else of the game has changed. Countered, it is exiled all the
/// same (2021-03-19: "A spell cast using flashback will always be exiled
/// afterward, whether it resolves, is countered, or leaves the stack in
/// some other way."), and so when its one target is destroyed in response
/// and it does not resolve (608.2b), doing nothing. For a mana less it is
/// not cast.
///
/// "You must still follow any timing restrictions and permissions,
/// including those based on the card's type. For instance, you can cast a
/// sorcery using flashback only when you could normally cast a sorcery."
/// (2021-03-19): not with a spell on the stack, and not in the end step
/// (CR 307.1), where the instant is. "until end of turn": in the next
/// turn the instant has no flashback (514.2).
///
/// "If a card has multiple instances of flashback, you may choose any of
/// its flashback costs to pay." (2021-03-19): Think Twice is cast for the
/// {1}{U} it has gained or the {2}{U} it prints. The one it gained is gone
/// once it has left the stack: returned to hand from exile, cast and put
/// into the graveyard again, it is cast from there for {2}{U} and not for
/// {1}{U} (CR 400.7).
///
/// "If you cast an instant or sorcery with {X} in its mana cost this way,
/// you still choose the value of X as part of casting the spell and pay
/// that cost." (2021-03-19): Devil's Play, X as 2 of the two mana left.
///
/// "If the spell has any mandatory additional costs, you must pay those to
/// cast the spell with flashback." (2021-03-19): Corpse Lunge exiles a
/// creature card, Harvest Pyre X cards, neither of them itself, for it is
/// on the stack (CR 601.2a), and Altar's Reap sacrifices the creature its
/// caster names. A cast of Corpse Lunge that names no card to exile is
/// undone, "the spell returns to the zone it came from" (734.1), and it has
/// flashback there still: cast again with a creature card named, it goes
/// through.
///
/// "To determine the total cost of a spell, start with the mana cost or
/// alternative cost (such as a flashback cost) you're paying, add any cost
/// increases, then apply any cost reductions." (2021-03-19): Blasphemous
/// Act costs {1} less for each creature on the battlefield, and no less
/// than that.
///
/// "If a card with no mana cost gains flashback, it has no flashback cost.
/// It can't be cast this way." (2021-03-19): not for nothing, for {0} or
/// for its mana cost.
fn is_cast_again(state: &mut GameState, registry: &CardRegistry, expected: &mut Everything, what: Regained, laid: Laid, by: u8) {
    const RED: ManaSymbol = ManaSymbol::Colored(crate::types::Color::Red);
    const BLUE: ManaSymbol = ManaSymbol::Colored(crate::types::Color::Blue);
    let (caster, other) = (PlayerId(by), PlayerId(1 - by));
    let Laid { card, beside } = laid;
    assert!(the_same(&everything(state, registry), expected));
    assert!(state.stack.is_empty() && state.priority_player == Some(caster) && state.active_player == caster);
    match what {
        Regained::TheInstant => {
            is_cast_from_the_graveyard(state, registry, expected, card, vec![Target::Player(other)], by, &[RED]);
            resolves_and_is_exiled(state, registry, expected, card, by);
            expected.players[usize::from(other.0)].life -= 3;
        }
        Regained::TheSorcery => {
            is_cast_from_the_graveyard(state, registry, expected, card, Vec::new(), by, &[ManaSymbol::Generic(2), BLUE]);
            resolves_and_is_exiled(state, registry, expected, card, by);
            expected.takes_the_top_card(by, Zone::Hand);
            expected.takes_the_top_card(by, Zone::Hand);
        }
        Regained::TheSorceryNotForOneManaLess => {
            has_the_mana(state, expected, by, &[ManaSymbol::Generic(1), BLUE]);
            cast_is_refused_as(state, registry, with_flashback_for(card, Vec::new(), &[ManaSymbol::Generic(2), BLUE]));
            // Nor for the mana there is, which is not its mana cost.
            cast_is_refused_as(state, registry, with_flashback_for(card, Vec::new(), &[ManaSymbol::Generic(1), BLUE]));
        }
        Regained::TheSorceryNotWithASpellOnTheStack => {
            let instant = beside[0].expect("made");
            has_the_mana(state, expected, by, &[ManaSymbol::Generic(1)]);
            casts(state, registry, instant, Vec::new());
            is_on_the_stack(state, registry, expected, instant, by);
            is_not_cast_from_the_graveyard(state, registry, card, Vec::new(), by, &[ManaSymbol::Generic(2), BLUE]);
            expected.of(instant).zone = Zone::Stack;
            expected.stack = 1;
            expected.players[usize::from(by)].mana = 3;
        }
        Regained::TheInstantCountered => {
            let counterspell = beside[0].expect("made");
            is_cast_from_the_graveyard(state, registry, expected, card, vec![Target::Player(other)], by, &[RED]);
            play(state, registry, &Action::PassPriority);
            assert!(state.priority_player == Some(other));
            mana_for_symbols(state, other, &[BLUE, BLUE]);
            casts(state, registry, counterspell, vec![Target::Object(card)]);
            assert!(state.stack.len() == 2 && state.stack[1].as_spell() == Some(counterspell));
            all_pass(state, registry);
            assert!(state.stack.is_empty());
            expected.has_resolved(counterspell, Cast { by: 1 - by, flashback: false }, caster);
            expected.has_resolved(card, Cast { by, flashback: true }, caster);
            expected.effects_until_end_of_turn -= 1;
        }
        Regained::TheInstantItsTargetGone => {
            let (blade, creature) = (beside[0].expect("made"), beside[1].expect("made"));
            is_cast_from_the_graveyard(state, registry, expected, card, vec![Target::Object(creature)], by, &[RED]);
            play(state, registry, &Action::PassPriority);
            assert!(state.priority_player == Some(other));
            mana_for_symbols(state, other, oracle::cost("Doom Blade"));
            casts(state, registry, blade, vec![Target::Object(creature)]);
            assert!(state.stack.len() == 2 && state.stack[1].as_spell() == Some(blade));
            all_pass(state, registry);
            assert!(state.stack.len() == 1 && state.stack[0].as_spell() == Some(card));
            expected.is_buried(creature, 1 - by);
            expected.is_buried(blade, 1 - by);
            expected.a_creature_died = true;
            resolves_and_is_exiled(state, registry, expected, card, by);
        }
        Regained::TheInstantInTheEndStep | Regained::TheSorceryNotInTheEndStep | Regained::TheInstantNotInTheNextTurn => {
            rules::the_step_ends(state, registry, Step::EndStep);
            to_the_next_decision(state, registry);
            expected.step = Step::EndStep;
            assert!(the_same(&everything(state, registry), expected));
            if what == Regained::TheInstantInTheEndStep {
                is_cast_from_the_graveyard(state, registry, expected, card, vec![Target::Player(other)], by, &[RED]);
                resolves_and_is_exiled(state, registry, expected, card, by);
                expected.players[usize::from(other.0)].life -= 3;
            } else if what == Regained::TheSorceryNotInTheEndStep {
                is_not_cast_from_the_graveyard(state, registry, card, Vec::new(), by, &[ManaSymbol::Generic(2), BLUE]);
                expected.players[usize::from(by)].mana = 3;
            } else {
                steps::the_upkeep_begins(state, registry, expected, 1 - by);
                expected.effects_until_end_of_turn = 0;
                assert!(the_same(&everything(state, registry), expected));
                play(state, registry, &Action::PassPriority);
                is_not_cast_from_the_graveyard(state, registry, card, vec![Target::Player(other)], by, &[RED]);
                expected.priority = Some(caster);
                expected.players[usize::from(by)].mana = 1;
            }
        }
        Regained::ThinkTwiceForItsManaCost | Regained::ThinkTwiceForTheFlashbackCostItPrints | Regained::ThinkTwiceNotOnceMore => {
            let printed = what == Regained::ThinkTwiceForTheFlashbackCostItPrints;
            is_cast_from_the_graveyard(state, registry, expected, card, Vec::new(), by, &[ManaSymbol::Generic(if printed { 2 } else { 1 }), BLUE]);
            resolves_and_is_exiled(state, registry, expected, card, by);
            expected.takes_the_top_card(by, Zone::Hand);
            if what == Regained::ThinkTwiceNotOnceMore {
                assert!(the_same(&everything(state, registry), expected));
                let repetition = beside[0].expect("made");
                is_cast_from_hand_and_resolves(state, registry, expected, repetition, vec![Target::Object(card)], by, &[ManaSymbol::Generic(2), BLUE]);
                expected.goes_to(card, Zone::Hand);
                assert!(the_same(&everything(state, registry), expected));
                is_cast_from_hand_and_resolves(state, registry, expected, card, Vec::new(), by, &[ManaSymbol::Generic(1), BLUE]);
                expected.takes_the_top_card(by, Zone::Hand);
                assert!(the_same(&everything(state, registry), expected));
                is_not_cast_from_the_graveyard(state, registry, card, Vec::new(), by, &[ManaSymbol::Generic(1), BLUE]);
                state.players[usize::from(by)].mana_pool.empty();
                is_cast_from_the_graveyard(state, registry, expected, card, Vec::new(), by, &[ManaSymbol::Generic(2), BLUE]);
                all_pass(state, registry);
                expected.has_resolved(card, Cast { by, flashback: true }, caster);
                expected.takes_the_top_card(by, Zone::Hand);
            }
        }
        Regained::DevilsPlay => {
            use crate::state::{AwaitingAction, ResolutionChoiceKind};
            has_the_mana(state, expected, by, &[ManaSymbol::Generic(2), RED]);
            let action = with_flashback_for(card, vec![Target::Player(other)], &[ManaSymbol::X, RED]);
            play(state, registry, &action);
            std::mem::forget(action);
            match &state.awaiting_action {
                Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseXFunding { options, source_id, is_ability, .. }, .. }) => {
                    assert!(*player == caster && *source_id == card && !*is_ability && options.max_announceable_x() == 2);
                }
                _ => panic!("the engine asks what X is"),
            }
            let mut asking = *expected;
            asking.asked = true;
            assert!(the_same(&everything(state, registry), &asking));
            let mut funding = crate::funding::FundingResponse::default();
            funding.pool.insert(ManaType::Colorless, 2);
            let answer = Action::ResolveChoice { choice: crate::actions::ResolvedChoice::XFunding(funding) };
            play(state, registry, &answer);
            std::mem::forget(answer);
            is_on_the_stack(state, registry, expected, card, by);
            resolves_and_is_exiled(state, registry, expected, card, by);
            expected.players[usize::from(other.0)].life -= 2;
        }
        Regained::CorpseLunge | Regained::CorpseLungeOnceUndone => {
            let (target, dead) = (beside[0].expect("made"), beside[1].expect("made"));
            let cost = [ManaSymbol::Generic(2), ManaSymbol::Colored(crate::types::Color::Black)];
            has_the_mana(state, expected, by, &cost);
            if what == Regained::CorpseLungeOnceUndone {
                let action = with_flashback_for(card, vec![Target::Object(target)], &cost);
                is_asked_what_to_exile(state, registry, expected, action, &[dead], (1, 1));
                is_undone_by_the_answer(state, registry, expected, &[]);
            }
            let action = with_flashback_for(card, vec![Target::Object(target)], &cost);
            is_asked_what_to_exile(state, registry, expected, action, &[dead], (1, 1));
            is_cast_exiling(state, registry, expected, card, by, &[dead]);
            resolves_and_is_exiled(state, registry, expected, card, by);
            expected.of(target).damage = 3;
        }
        Regained::HarvestPyre => {
            let (target, creature, land) = (beside[0].expect("made"), beside[1].expect("made"), beside[2].expect("made"));
            let cost = [ManaSymbol::Generic(1), RED];
            has_the_mana(state, expected, by, &cost);
            let mut there = Vec::with_capacity(6);
            for id in expected.players[usize::from(by)].graveyard.iter().flatten() {
                if *id != card {
                    there.push(*id);
                }
            }
            let action = with_flashback_for(card, vec![Target::Object(target)], &cost);
            is_asked_what_to_exile(state, registry, expected, action, &there, (0, there.len()));
            is_cast_exiling(state, registry, expected, card, by, &[creature, land]);
            resolves_and_is_exiled(state, registry, expected, card, by);
            expected.of(target).damage = 2;
            std::mem::forget(there);
        }
        Regained::AltarsReap => {
            let (kept, named) = (beside[0].expect("made"), beside[1].expect("made"));
            let cost = [ManaSymbol::Generic(1), ManaSymbol::Colored(crate::types::Color::Black)];
            has_the_mana(state, expected, by, &cost);
            // Not with no creature named: it asks for one.
            cast_is_refused_as(state, registry, with_flashback_for(card, Vec::new(), &cost));
            let mut action = with_flashback_for(card, Vec::new(), &cost);
            if let Action::CastSpell { sacrifice, .. } = &mut action {
                *sacrifice = Some(named);
            }
            play(state, registry, &action);
            std::mem::forget(action);
            expected.is_buried(named, by);
            expected.a_creature_died = true;
            is_on_the_stack(state, registry, expected, card, by);
            resolves_and_is_exiled(state, registry, expected, card, by);
            expected.takes_the_top_card(by, Zone::Hand);
            expected.takes_the_top_card(by, Zone::Hand);
            assert!(expected.of(kept).zone == Zone::Battlefield);
        }
        Regained::BlasphemousAct => {
            // The creatures as the board has them, each to die.
            let creatures = expected.objects.iter().flatten().filter(|o| o.zone == Zone::Battlefield && o.toughness_now.is_some()).count();
            let generic = 8 - u32::try_from(creatures).expect("a few");
            assert!(creatures > 0);
            has_the_mana(state, expected, by, &[ManaSymbol::Generic(generic - 1), RED]);
            cast_is_refused_as(state, registry, with_flashback_for(card, Vec::new(), &[ManaSymbol::Generic(generic), RED]));
            state.players[usize::from(by)].mana_pool.empty();
            is_cast_from_the_graveyard(state, registry, expected, card, Vec::new(), by, &[ManaSymbol::Generic(generic), RED]);
            resolves_and_is_exiled(state, registry, expected, card, by);
            for id in 0..24 {
                let Some(o) = expected.objects[id] else { continue };
                if o.zone == Zone::Battlefield && o.toughness_now.is_some() {
                    expected.is_buried(ObjectId(u64::try_from(id).expect("a small id")), o.owner.0);
                }
            }
            expected.a_creature_died = true;
        }
        Regained::NotACardWithNoManaCost => {
            let mut for_its_mana_cost = with_flashback_for(card, Vec::new(), &[]);
            if let Action::CastSpell { alternative_cost, .. } = &mut for_its_mana_cost {
                *alternative_cost = None;
            }
            cast_is_refused_as(state, registry, for_its_mana_cost);
            cast_is_refused_as(state, registry, with_flashback_for(card, Vec::new(), &[]));
            cast_is_refused_as(state, registry, with_flashback_for(card, Vec::new(), &[ManaSymbol::Generic(0)]));
        }
    }
    assert!(the_same(&everything(state, registry), expected));
}

/// Past in Flames, "Each instant and sorcery card in your graveyard gains
/// flashback until end of turn. The flashback cost is equal to its mana
/// cost.", cast by `cast.by` with one such card in their graveyard. The
/// whole game after it resolves is the game before with the spell resolved
/// and one card granted flashback until end of turn: nothing else. Cast
/// from the graveyard for its own "Flashback {4}{R}" it is in exile then
/// (CR 702.34a). What its caster then does with the card is
/// [`is_cast_again`]'s.
fn past_in_flames((what, cast): (Regained, Cast)) {
    let by = cast.by;
    let (mut registry, mut state, card) = board(Box::new(PastInFlames));
    let laid = is_laid(&mut state, &mut registry, what, by);
    let spell = a_spell(&mut state, &registry, card, cast);
    if what.is_of_the_end_step() {
        state.is_first_turn = false;
        state.step = Step::PostcombatMain;
    }
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, Vec::new());

    expected.has_resolved(spell, cast, state.active_player);
    expected.effects_until_end_of_turn = what.costs_gained();
    is_cast_again(&mut state, &registry, &mut expected, what, laid, by);
    std::mem::forget((registry, state));
}

/// Past in Flames, cast from the hand of `cast.by`, whose graveyard is a
/// Lightning Bolt, a Divination, a Think Twice, a sorcery card with no mana
/// cost and a creature card. "The flashback cost is equal to its mana
/// cost.": once it has resolved, the Bolt may be cast for {R}, the
/// Divination for {2}{U}, the Think Twice for {1}{U} and for the {2}{U} it
/// prints (2021-03-19: "If a card has multiple instances of flashback, you
/// may choose any of its flashback costs to pay."), and each for nothing
/// else ([`may_be_cast_for`]); the card with no mana cost and the creature
/// card not at all; and Past in Flames for the {4}{R} it prints and for
/// nothing else.
fn past_in_flames_costs(cast: Cast) {
    const RED: ManaSymbol = ManaSymbol::Colored(crate::types::Color::Red);
    const BLUE: ManaSymbol = ManaSymbol::Colored(crate::types::Color::Blue);
    let by = cast.by;
    let (mut registry, mut state, card) = board(Box::new(PastInFlames));
    let bolt = registry.the_card(Box::new(LightningBolt));
    let divination = registry.the_card(Box::new(Divination));
    let twice = registry.the_card(Box::new(crate::cards::isd::think_twice::ThinkTwice));
    let [bolt, divination, twice] = [bolt, divination, twice].map(|card| a_buried_card(&mut state, &registry, card, by));
    let costless = enters::in_the_graveyard(&mut state, &mut registry, A_CARD_WITH_NO_MANA_COST, by);
    let creature = enters::in_the_graveyard(&mut state, &mut registry, A_CREATURE_CARD, by);
    let spell = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);

    cast_and_resolve(&mut state, &registry, spell, Vec::new());

    expected.has_resolved(spell, cast, state.active_player);
    expected.effects_until_end_of_turn = 3;
    may_be_cast_for(&mut state, &registry, bolt, by, &[&[RED]]);
    may_be_cast_for(&mut state, &registry, divination, by, &[&[ManaSymbol::Generic(2), BLUE]]);
    may_be_cast_for(&mut state, &registry, twice, by, &[&[ManaSymbol::Generic(1), BLUE], &[ManaSymbol::Generic(2), BLUE]]);
    may_be_cast_for(&mut state, &registry, costless, by, &[]);
    may_be_cast_for(&mut state, &registry, creature, by, &[]);
    may_be_cast_for(&mut state, &registry, spell, by, &[&[ManaSymbol::Generic(4), RED]]);
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

/// Past in Flames, cast as `cast` says with as much mana as that costs and
/// none of it red: not for {4} from the hand, and not for {5} from the
/// graveyard. Nothing is done.
fn past_in_flames_of_no_colour(cast: Cast) {
    let (registry, mut state, card) = board(Box::new(PastInFlames));
    let spell = a_spell(&mut state, &registry, card, cast);
    let cost = if cast.flashback { oracle::flashback_cost("Past in Flames") } else { oracle::cost("Past in Flames") };
    has_only_mana_of_no_colour(&mut state, PlayerId(cast.by), cost);
    cast_is_refused(&mut state, &registry, spell, Vec::new());
    std::mem::forget((registry, state));
}

/// Which cards gain flashback of Past in Flames, and which do not.
#[derive(Clone, Copy, PartialEq)]
enum Flames {
    /// The instant card and the sorcery card, one cast after the other.
    BothCards,
    NotTheCreatureCard,
    NotTheOtherPlayersCard,
    /// An instant card cast from hand after Past in Flames has resolved.
    NotACardPutThereAfter,
    /// An instant card cast from hand in response to Past in Flames.
    ACardPutThereInResponse,
    /// Past in Flames is not there as it resolves: it is cast again for
    /// the flashback cost it prints and for no other.
    NotItself,
    WithNoCardThere,
}

/// Past in Flames cast from the hand of `cast.by`, whose graveyard is a
/// Lightning Bolt, a creature card and a Divination, and in whose hand is
/// a second Lightning Bolt; in the other player's graveyard is a third.
///
/// "Each instant and sorcery card in your graveyard": the Bolt and the
/// Divination gain flashback and are each cast from there, and the
/// creature card is not, nor the other player's Bolt, by either player.
/// "Past in Flames affects only cards in your graveyard at the time it
/// resolves. Instant and sorcery cards put into your graveyard later in
/// the turn won't gain flashback." (2021-03-19; CR 611.2c): the Bolt in
/// hand, cast after Past in Flames has resolved, has none, and cast in
/// response it is there as Past in Flames resolves and has.
///
/// Past in Flames itself is put into the graveyard as the final part of
/// its resolution (608.2n), so it gives itself no flashback: it is not
/// cast from there for {3}{R}. For the {4}{R} it prints it is, at once
/// (2021-03-19: "If a card with flashback is put into your graveyard
/// during your turn, you can cast it if it's legal to do so before any
/// other player can take any actions."), and is exiled; and the second
/// Bolt, there by then, has flashback after it. The Bolt and the
/// Divination, which had it, have it for the same cost and no other.
fn past_in_flames_gives((which, cast): (Flames, Cast)) {
    const RED: ManaSymbol = ManaSymbol::Colored(crate::types::Color::Red);
    let by = cast.by;
    assert!(!cast.flashback);
    let (caster, other) = (PlayerId(by), PlayerId(1 - by));
    let (mut registry, mut state, card) = board(Box::new(PastInFlames));
    let bolt = registry.the_card(Box::new(LightningBolt));
    let divination = registry.the_card(Box::new(Divination));
    a_library(&mut state, &mut registry, by, 3);
    a_library(&mut state, &mut registry, 1 - by, 1);
    let there = which != Flames::WithNoCardThere;
    let buried = if there {
        let instant = a_buried_card(&mut state, &registry, bolt, by);
        let creature = enters::in_the_graveyard(&mut state, &mut registry, A_CREATURE_CARD, by);
        Some((instant, creature, a_buried_card(&mut state, &registry, divination, by)))
    } else {
        None
    };
    let theirs = a_buried_card(&mut state, &registry, bolt, 1 - by);
    let held = state.create_card(bolt, caster, Zone::Hand, &registry);
    let spell = a_spell(&mut state, &registry, card, cast);
    let mut expected = everything(&state, &registry);
    let at = || vec![Target::Player(other)];

    casts(&mut state, &registry, spell, Vec::new());
    is_on_the_stack(&state, &registry, &expected, spell, by);
    if which == Flames::ACardPutThereInResponse {
        mana_for_symbols(&mut state, caster, &[RED]);
        casts(&mut state, &registry, held, at());
        assert!(state.stack.len() == 2 && state.stack[1].as_spell() == Some(held));
        all_pass(&mut state, &registry);
        assert!(state.stack.len() == 1 && state.stack[0].as_spell() == Some(spell));
        expected.is_buried(held, by);
        expected.players[usize::from(other.0)].life -= 3;
    }
    all_pass(&mut state, &registry);
    expected.has_resolved(spell, cast, caster);
    expected.effects_until_end_of_turn = if which == Flames::ACardPutThereInResponse { 3 } else if there { 2 } else { 0 };
    assert!(the_same(&everything(&state, &registry), &expected));

    let Some((instant, creature, sorcery)) = buried else {
        std::mem::forget((registry, state));
        return;
    };
    match which {
        Flames::BothCards => {
            is_cast_from_the_graveyard(&mut state, &registry, &mut expected, instant, at(), by, &[RED]);
            resolves_and_is_exiled(&mut state, &registry, &mut expected, instant, by);
            expected.players[usize::from(other.0)].life -= 3;
            assert!(the_same(&everything(&state, &registry), &expected));
            is_cast_from_the_graveyard(&mut state, &registry, &mut expected, sorcery, Vec::new(), by, oracle::cost("Divination"));
            resolves_and_is_exiled(&mut state, &registry, &mut expected, sorcery, by);
            expected.takes_the_top_card(by, Zone::Hand);
            expected.takes_the_top_card(by, Zone::Hand);
        }
        Flames::NotTheCreatureCard => {
            is_not_cast_from_the_graveyard(&mut state, &registry, creature, Vec::new(), by, TWO);
            expected.players[usize::from(by)].mana = 2;
        }
        Flames::NotTheOtherPlayersCard => {
            is_not_cast_from_the_graveyard(&mut state, &registry, theirs, at(), by, &[RED]);
            play(&mut state, &registry, &Action::PassPriority);
            is_not_cast_from_the_graveyard(&mut state, &registry, theirs, vec![Target::Player(caster)], 1 - by, &[RED]);
            expected.players[0].mana = 1;
            expected.players[1].mana = 1;
            expected.priority = Some(other);
        }
        Flames::NotACardPutThereAfter | Flames::NotItself => {
            is_cast_from_hand_and_resolves(&mut state, &registry, &mut expected, held, at(), by, &[RED]);
            expected.players[usize::from(other.0)].life -= 3;
            assert!(the_same(&everything(&state, &registry), &expected));
            is_not_cast_from_the_graveyard(&mut state, &registry, held, at(), by, &[RED]);
            expected.players[usize::from(by)].mana = 1;
            if which == Flames::NotItself {
                state.players[usize::from(by)].mana_pool.empty();
                is_not_cast_from_the_graveyard(&mut state, &registry, spell, Vec::new(), by, oracle::cost("Past in Flames"));
                state.players[usize::from(by)].mana_pool.empty();
                is_cast_from_the_graveyard(&mut state, &registry, &mut expected, spell, Vec::new(), by, oracle::flashback_cost("Past in Flames"));
                all_pass(&mut state, &registry);
                expected.has_resolved(spell, Cast { by, flashback: true }, caster);
                expected.effects_until_end_of_turn = 3;
                assert!(the_same(&everything(&state, &registry), &expected));
                is_cast_from_the_graveyard(&mut state, &registry, &mut expected, held, at(), by, &[RED]);
                resolves_and_is_exiled(&mut state, &registry, &mut expected, held, by);
                expected.players[usize::from(other.0)].life -= 3;
            }
        }
        Flames::ACardPutThereInResponse => {
            is_cast_from_the_graveyard(&mut state, &registry, &mut expected, held, at(), by, &[RED]);
            resolves_and_is_exiled(&mut state, &registry, &mut expected, held, by);
            expected.players[usize::from(other.0)].life -= 3;
        }
        Flames::WithNoCardThere => {}
    }
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

through_the_stack! {
    past_in_flames_gives_an_instant_card_flashback_for_its_mana_cost: past_in_flames((Regained::TheInstant, FIRST));
    past_in_flames_cast_by_the_second_player_gives_their_instant_card_flashback: past_in_flames((Regained::TheInstant, SECOND));
    past_in_flames_gives_a_sorcery_card_flashback_for_its_mana_cost: past_in_flames((Regained::TheSorcery, FIRST));
    past_in_flames_cast_by_the_second_player_gives_their_sorcery_card_flashback: past_in_flames((Regained::TheSorcery, SECOND));
    past_in_flames_flashed_back_gives_an_instant_card_flashback_and_is_exiled: past_in_flames((Regained::TheInstant, FLASHBACK));
    past_in_flames_flashed_back_by_the_second_player_gives_a_sorcery_card_flashback: past_in_flames((Regained::TheSorcery, Cast { by: 1, flashback: true }));
    past_in_flames_the_sorcery_is_not_cast_again_for_a_mana_less_than_its_cost: past_in_flames((Regained::TheSorceryNotForOneManaLess, FIRST));
    past_in_flames_the_sorcery_is_not_cast_again_with_a_spell_on_the_stack: past_in_flames((Regained::TheSorceryNotWithASpellOnTheStack, FIRST));
    past_in_flames_the_instant_cast_again_is_exiled_when_it_is_countered: past_in_flames((Regained::TheInstantCountered, FIRST));
    past_in_flames_the_instant_cast_again_is_exiled_when_its_target_is_gone: past_in_flames((Regained::TheInstantItsTargetGone, FIRST));
    past_in_flames_the_instant_is_cast_again_in_the_end_step: past_in_flames((Regained::TheInstantInTheEndStep, FIRST));
    past_in_flames_the_sorcery_is_not_cast_again_in_the_end_step: past_in_flames((Regained::TheSorceryNotInTheEndStep, FIRST));
    past_in_flames_the_instant_is_not_cast_again_in_the_next_turn: past_in_flames((Regained::TheInstantNotInTheNextTurn, FIRST));
    past_in_flames_think_twice_is_cast_again_for_its_mana_cost: past_in_flames((Regained::ThinkTwiceForItsManaCost, FIRST));
    past_in_flames_think_twice_is_cast_again_for_the_flashback_cost_it_prints: past_in_flames((Regained::ThinkTwiceForTheFlashbackCostItPrints, FIRST));
    past_in_flames_think_twice_returned_to_hand_has_no_more_the_flashback_it_gained: past_in_flames((Regained::ThinkTwiceNotOnceMore, FIRST));
    past_in_flames_devils_play_is_cast_again_for_the_x_its_caster_chooses: past_in_flames((Regained::DevilsPlay, FIRST));
    past_in_flames_corpse_lunge_cast_again_exiles_a_creature_card: past_in_flames((Regained::CorpseLunge, FIRST));
    past_in_flames_corpse_lunge_has_flashback_still_once_its_cast_is_undone: past_in_flames((Regained::CorpseLungeOnceUndone, FIRST));
    past_in_flames_harvest_pyre_cast_again_exiles_other_cards_and_not_itself: past_in_flames((Regained::HarvestPyre, FIRST));
    past_in_flames_altars_reap_cast_again_sacrifices_the_creature_named: past_in_flames((Regained::AltarsReap, FIRST));
    past_in_flames_blasphemous_act_cast_again_costs_less_for_each_creature: past_in_flames((Regained::BlasphemousAct, FIRST));
    past_in_flames_a_card_with_no_mana_cost_is_not_cast_again: past_in_flames((Regained::NotACardWithNoManaCost, FIRST));
    past_in_flames_gives_each_card_flashback_for_its_mana_cost_and_for_no_other: past_in_flames_costs(FIRST);
    past_in_flames_gives_each_of_two_cards_flashback: past_in_flames_gives((Flames::BothCards, FIRST));
    past_in_flames_gives_a_creature_card_no_flashback: past_in_flames_gives((Flames::NotTheCreatureCard, FIRST));
    past_in_flames_gives_the_other_players_card_no_flashback: past_in_flames_gives((Flames::NotTheOtherPlayersCard, FIRST));
    past_in_flames_gives_a_card_put_there_after_it_resolves_no_flashback: past_in_flames_gives((Flames::NotACardPutThereAfter, FIRST));
    past_in_flames_gives_a_card_put_there_in_response_flashback: past_in_flames_gives((Flames::ACardPutThereInResponse, FIRST));
    past_in_flames_gives_itself_no_flashback_and_is_cast_again_for_the_cost_it_prints: past_in_flames_gives((Flames::NotItself, FIRST));
    past_in_flames_with_no_card_in_the_graveyard_gives_none: past_in_flames_gives((Flames::WithNoCardThere, FIRST));
    past_in_flames_is_not_cast_for_mana_of_no_colour: past_in_flames_of_no_colour(FIRST);
    past_in_flames_is_not_flashed_back_for_mana_of_no_colour: past_in_flames_of_no_colour(FLASHBACK);
}

mod abilities;
mod colours;
mod combat;
mod counts;
mod dies;
mod enters;
mod equipment;
mod forbids;
mod lords;
mod oracle;
mod pays;
mod permanents;
mod printed;
mod rules;
mod sacrifices;
mod short;
mod snapcaster;
mod steps;
mod takes;
mod times;
mod walkers;
mod watches;

// The engine's own game loop playing each action, where the rows above
// play the loop's body for one decision ([`played`]). Four rows to begin
// with, one of each kind of thing a spell does here (it resolves and
// nothing dies, it is refused, a permanent is destroyed, a creature
// dies), to find out what the loop takes: `submit_action`'s copy of the
// game ran out of memory at 6 GB on a machine of 15 GB. If the loop fits
// a larger machine, every row above is to be played this way and
// `played`'s other half goes.
in_the_game_loop! {
    divination_in_the_game_loop_draws_the_top_two_of_three: draws((Box::new(Divination), 2, 3, FIRST));
    doom_blade_in_the_game_loop_is_not_cast_at_an_artifact: is_not_cast_at((Box::new(DoomBlade), Permanent::Artifact, FIRST, 1));
    bramblecrush_in_the_game_loop_destroys_the_second_players_artifact: destroys((Box::new(Bramblecrush), Permanent::Artifact, FIRST, (1, 1), Guard::Nothing));
    doom_blade_in_the_game_loop_destroys_the_second_players_creature: destroys((Box::new(DoomBlade), Permanent::Creature, FIRST, (1, 1), Guard::Nothing));
}
