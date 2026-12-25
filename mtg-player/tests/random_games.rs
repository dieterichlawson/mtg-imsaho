//! Whole games of the coverage decks between two random seats, held to the
//! invariants at every decision, and written down to be compared.
//!
//! The ten decks of `decks/coverage/` have every castable card of the pool
//! between them (`mtg-engine/tests/deck_coverage.rs`). `cargo test` plays a
//! few pairings of them. `scripts/mutants.py seen` plays many more, one at a
//! time, with a change made to the engine and without: a game that breaks an
//! invariant, or in which either player is shown or asked something else, is
//! a game that sees the change.
//!
//! `RANDOM_GAME="DECK1 DECK2 SEED"` has [`one_game`] play that game; with
//! `RANDOM_GAME_TRACE=FILE` a line is written there for each decision, a
//! number made of everything both players are shown and the one who decides is
//! asked; with `RANDOM_GAME_SHOW=N` the whole of decision N is printed, on
//! one line that begins `decision: `.

use std::io::Write;

use mtg_engine::actions::Action;
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine::{self, Decklist, GameConfig, LegalActions};
use mtg_engine::ids::PlayerId;
use mtg_engine::state::{GameState, LogLevel};
use mtg_engine::view::GameView;
use mtg_player::random::RandomPlayer;
use mtg_player::Player;

/// A game that has not ended by then is ended: a coverage game runs to a few
/// hundred decisions.
const MAX_DECISIONS: u64 = 5_000;

fn decklist(path: &str) -> Decklist {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../decks").join(path);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let entries = text.lines().map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let (count, name) = l.split_once(' ').expect("a deck line is COUNT NAME");
            (name.trim().to_string(), count.parse().expect("a deck line starts with a count"))
        })
        .collect();
    Decklist { entries }
}

/// What the invariants have to say of a decision: of the state, of how it
/// came from the last one, of what is offered, of what each player can see.
fn broken(
    state: &GameState, acting: PlayerId, legal: &LegalActions, last: Option<&(GameState, Action)>,
    shared_log: &mut mtg_engine::invariants::shared_log::SharedLog, decision: u64, registry: &CardRegistry,
) -> Vec<String> {
    let mut v = if legal.resolution_prompt.is_some() {
        mtg_engine::invariants::check_core(state, registry)
    } else {
        mtg_engine::invariants::check_settled(state, registry)
    };
    if let Some((prev, act)) = last {
        v.extend(mtg_engine::invariants::check_transition(prev, Some(act), state, registry));
    }
    v.extend(shared_log.check(last.map(|(prev, _)| prev), state));
    v.extend(mtg_engine::invariants::check_legal(state, acting, legal, registry));
    if decision % mtg_player::hidden::HIDDEN_EVERY == 0 {
        v.extend(mtg_player::hidden::hidden_stays_hidden(state, acting, legal, registry));
    }
    if legal.offers_nothing() {
        v.push("a decision with no legal action and no prompt".to_string());
    }
    v
}

/// All that both players are shown and the one who decides is asked.
fn shown(state: &GameState, acting: PlayerId, legal: &LegalActions, registry: &CardRegistry) -> serde_json::Value {
    serde_json::json!({
        "asked": acting.0,
        "what": serde_json::to_value(legal).expect("what is asked serializes"),
        "p0": serde_json::to_value(GameView::for_player(state, PlayerId(0), registry)).expect("a view serializes"),
        "p1": serde_json::to_value(GameView::for_player(state, PlayerId(1), registry)).expect("a view serializes"),
        "log": state.game_log.iter().filter(|e| e.level >= LogLevel::Info).map(|e| e.message.clone()).collect::<Vec<_>>(),
    })
}

/// FNV-1a: the same number in every run and build.
fn number(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// What is told of a game as it is played: each decision's number and what
/// [`shown`] says of it.
type Told<'a> = dyn FnMut(u64, serde_json::Value) + 'a;

/// Plays the game and returns how many decisions it was; panics at the first
/// at which an invariant is broken, and if it does not end.
fn play(deck1: &str, deck2: &str, seed: u64, mut told: Option<&mut Told>) -> u64 {
    let registry = CardRegistry::with_all_cards();
    let config = GameConfig {
        player_names: vec!["p0".into(), "p1".into()],
        decklists: vec![decklist(deck1), decklist(deck2)],
        starting_life: 20,
        starting_player: None,
        rng_seed: Some(seed),
    };
    let mut state = engine::setup_game(&config, &registry);
    state.observe_every_submit = true;
    let mut seats = [
        RandomPlayer::with_seed("p0", seed.wrapping_add(1)),
        RandomPlayer::with_seed("p1", seed.wrapping_add(2)),
    ];
    let mut decisions = 0;
    let mut last: Option<(GameState, Action)> = None;
    let mut shared_log = mtg_engine::invariants::shared_log::SharedLog::new();
    let registry = &registry;
    engine::run_game_loop(&mut state, registry, &mut |state: &GameState, acting: PlayerId, legal: &LegalActions| {
        decisions += 1;
        if let Some(told) = &mut told {
            told(decisions, shown(state, acting, legal, registry));
        }
        let found = broken(state, acting, legal, last.as_ref(), &mut shared_log, decisions, registry);
        assert!(found.is_empty(), "{deck1} against {deck2}, seed {seed}, decision {decisions}, turn {}, {:?}: {}",
            state.turn_number, state.step, found.join(" / "));
        assert!(decisions < MAX_DECISIONS, "{deck1} against {deck2}, seed {seed}: no end after {decisions} decisions");
        let seat = &mut seats[acting.0 as usize];
        let chosen = match &legal.combat_prompt {
            Some(prompt) => seat.choose_combat(prompt),
            None => seat.choose_action(&GameView::for_player(state, acting, registry), legal),
        };
        last = Some((state.clone(), chosen.clone()));
        chosen
    });
    assert!(state.result.is_some(), "{deck1} against {deck2}, seed {seed}: ended without a result");
    decisions
}

/// The game that `RANDOM_GAME` names, if it names one.
#[test]
fn one_game() {
    let Ok(game) = std::env::var("RANDOM_GAME") else { return };
    let [deck1, deck2, seed] = game.split(' ').collect::<Vec<_>>()[..] else { panic!("DECK1 DECK2 SEED, not {game:?}") };
    let mut trace = std::env::var("RANDOM_GAME_TRACE").ok().map(|f| std::io::BufWriter::new(std::fs::File::create(f).expect("the trace")));
    let show: Option<u64> = std::env::var("RANDOM_GAME_SHOW").ok().map(|n| n.parse().expect("a decision's number"));
    let mut tell = |decision: u64, shown: serde_json::Value| {
        if show == Some(decision) {
            println!("decision: {shown}");
        }
        if let Some(trace) = &mut trace {
            writeln!(trace, "{:016x}", number(&shown.to_string())).expect("the trace");
            // A game cut short by a panic keeps what it told.
            trace.flush().expect("the trace");
        }
    };
    let decisions = play(deck1, deck2, seed.parse().expect("a seed"), Some(&mut tell));
    println!("decisions: {decisions}");
}

/// Each coverage deck against the next: with those decks, every castable
/// card is in two of the games.
#[test]
fn each_coverage_deck_plays_the_next_and_breaks_no_invariant() {
    const DECKS: [&str; 10] = ["bg", "br", "rg", "ub", "ug", "ur", "wb", "wg", "wr", "wu"];
    let deck = |i: usize| format!("coverage/{}-coverage.txt", DECKS[i % DECKS.len()]);
    for (i, _) in DECKS.iter().enumerate() {
        assert!(play(&deck(i), &deck(i + 1), i as u64 + 1, None) > 10, "a game of a few decisions is none");
    }
}
