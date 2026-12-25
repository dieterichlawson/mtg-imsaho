//! What the runner does to the files it writes.
//!
//! Two of them: the `--save` file the operator named, and the hot-reload
//! snapshot it writes to the temp dir before every decision whether or not
//! `--save` was given. Both had ways of surprising the operator — a save
//! that replaced a symlink instead of writing through it (#215), a save
//! unlinked at game over even when the path held something the runner never
//! created (#237, #242), a snapshot that panicked the game when the temp dir
//! was full (#214), and a world-readable snapshot of both players' hands
//! left behind on every abnormal exit (#234, #239).

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[path = "../../mtg-engine/tests/common/mod.rs"]
#[allow(dead_code, unused_imports)]
mod common;

fn runner() -> Command {
    Command::new(env!("CARGO_BIN_EXE_mtg-runner"))
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

/// A scratch directory of this test's own, also used as its `TMPDIR` so the
/// hot-reload snapshots of one test cannot be seen by another.
struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("mtg-save-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch { dir }
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A short random-vs-random game that runs to a natural game over.
fn play_a_game(scratch: &Scratch, save: &str) -> std::process::Output {
    runner()
        .current_dir(repo_root())
        .env("TMPDIR", &scratch.dir)
        .args(["--p1", "random", "--p2", "random", "--seed", "5", "--quiet"])
        .args(["--save", save])
        .output()
        .expect("failed to run the runner")
}

/// Issue #215: the atomic write renames onto the path, and `rename(2)` does
/// not follow a final symlink — so every save landed next to the link,
/// destroying it on the first write, while the target the operator pointed
/// at stayed empty. `--log`, which opens rather than renames, followed the
/// link as anyone would expect.
#[test]
fn a_symlinked_save_path_is_written_through_not_replaced() {
    let scratch = Scratch::new("symlink");
    let target = scratch.path("real.save");
    let link = scratch.path("link.save");
    std::fs::write(&target, "").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let out = play_a_game(&scratch, &link);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));

    let link_meta = std::fs::symlink_metadata(&link).expect("the link is still there");
    assert!(
        link_meta.file_type().is_symlink(),
        "the symlink must survive: the runner was told to write a file, not to replace a link"
    );
    assert!(
        std::fs::metadata(&target).unwrap().len() > 0,
        "the save has to reach the path the link points at"
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("is a symlink; writing through it"),
        "following the link is worth a word: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Issues #237 and #242: game over unlinked the path unconditionally — the
/// final position was gone, `--resume` on the path the operator had been
/// using all game failed, and a pre-existing file at that path (including
/// the very save a `--resume x --save x` was playing from) was destroyed.
#[test]
fn the_save_outlives_the_game_and_holds_the_final_position() {
    let scratch = Scratch::new("survives");
    let save = scratch.path("g.save");

    let out = play_a_game(&scratch, &save);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert!(
        Path::new(&save).exists(),
        "the file the operator named is still there after the game"
    );
    // A save holds both hands, both libraries in draw order and the Private
    // log lines — the answer key, the same as the hot-reload snapshot — so it
    // is written for its owner alone. It kept the umask and was 0644 (#709).
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&save).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "the save is readable by its owner only, not {mode:o}");
    }

    // And it is the *final* position, which is now read back out of the
    // refusal: a decided game has nothing to continue, so `--resume` on it
    // exits nonzero and says who won, how long the game was and what turn
    // it ended on (issue #316). It used to announce a resume, do nothing,
    // print the game-over summary a second time and exit 0.
    let resumed = runner()
        .current_dir(repo_root())
        .env("TMPDIR", &scratch.dir)
        .args(["--resume", &save, "--p1", "random", "--p2", "random", "--quiet"])
        .output()
        .expect("failed to run the runner");
    let err = String::from_utf8_lossy(&resumed.stderr);
    assert!(!resumed.status.success(),
        "resuming a decided game is a refusal, not a success: {err}");
    assert!(err.contains("is a finished game") && err.contains("nothing to resume"),
        "the refusal says why: {err}");
    assert!(err.contains("won") || err.contains("draw"),
        "and reads the outcome back out of the save: {err}");
    let (before, _) = err.split_once(" actions, turn ")
        .unwrap_or_else(|| panic!("the refusal reports the game's length: {err}"));
    let count: String = before.chars().rev()
        .take_while(char::is_ascii_digit)
        .collect::<Vec<_>>().into_iter().rev().collect();
    assert!(!count.is_empty() && count != "0",
        "the save holds the whole game, not an empty one: {err}");
    assert!(String::from_utf8_lossy(&resumed.stdout).is_empty()
        || !String::from_utf8_lossy(&resumed.stdout).contains("resuming from"),
        "and nothing claims a resume happened: {}", String::from_utf8_lossy(&resumed.stdout));
}

/// A path that already holds something gets a word about it, since the save
/// overwrites from the first decision (issue #242's first case).
#[test]
fn an_existing_file_at_the_save_path_is_announced() {
    let scratch = Scratch::new("existing");
    let save = scratch.path("precious.txt");
    std::fs::write(&save, "my important tournament notes\n").unwrap();

    let out = play_a_game(&scratch, &save);
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("already exists and will be overwritten"),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Issue #214: the hot-reload snapshot — which nobody asked for — was
/// written with `.expect()`, so a full temp dir panicked the game with a
/// backtrace and exit 101, while the `--save` sibling three lines away
/// failed cleanly.
#[test]
fn a_snapshot_that_cannot_be_written_warns_instead_of_panicking() {
    let scratch = Scratch::new("nospace");
    let save = scratch.path("g.save");

    let out = runner()
        .current_dir(repo_root())
        .env("TMPDIR", "/nonexistent-dir-for-this-test")
        .args(["--p1", "random", "--p2", "random", "--seed", "5", "--quiet"])
        .args(["--save", &save])
        .output()
        .expect("failed to run the runner");

    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!err.contains("panicked"), "no panic, no backtrace: {err}");
    assert_eq!(out.status.code(), Some(0), "the game the operator asked for still finishes: {err}");
    assert!(err.contains("cannot write the hot-reload snapshot"), "and says so once: {err}");
    assert_eq!(
        err.matches("cannot write the hot-reload snapshot").count(),
        1,
        "once, not before every decision: {err}"
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("Game over!"),
        "the game played to its end"
    );
    assert!(Path::new(&save).exists(), "and the save the operator did ask for was written");
}

/// Issues #239 and #234: the snapshot is a complete game state — both
/// hands and both libraries in draw order — and was written mode 644 into a
/// shared /tmp, then left there by every exit but the normal one. One night
/// of playtesting stranded 91 files and 8.6 MB.
#[test]
fn the_snapshot_is_private_and_a_dead_run_does_not_keep_it() {
    let scratch = Scratch::new("private");
    let save = scratch.path("g.save");

    // A game slow enough to still be running when we look at its snapshot.
    let mut child = runner()
        .current_dir(repo_root())
        .env("TMPDIR", &scratch.dir)
        .args(["--p1", "random", "--p2", "random", "--seed", "4242", "--quiet"])
        .args(["--check-invariants", "--save", &save])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("failed to run the runner");
    let snapshot = scratch.dir.join(format!("mtg-hot-reload-{}.json", child.id()));

    let mut mode = None;
    for _ in 0..100 {
        if let Ok(meta) = std::fs::metadata(&snapshot) {
            mode = Some(meta.permissions().mode() & 0o777);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let mode = mode.expect("the snapshot is written before every decision");
    assert_eq!(mode, 0o600, "nothing but this process reads it, and it holds both hands");

    // A kill no cleanup can survive strands it...
    let _ = child.kill();
    let _ = child.wait();
    assert!(snapshot.exists(), "precondition: a killed run cannot clean up after itself");

    // ...and the next run reaps it, because its pid is gone.
    let out = play_a_game(&scratch, &save);
    assert!(out.status.success());
    assert!(
        !snapshot.exists(),
        "a snapshot whose run is dead is swept: {}",
        snapshot.display()
    );
}

/// #735: a refused `--resume` left the `--log` it had opened with no record
/// of why the run stopped; the reason was on stderr only.
#[test]
fn a_refused_resume_says_why_in_the_log() {
    let scratch = Scratch::new("refused-log");
    let save = scratch.path("not-a-save.json");
    std::fs::write(&save, "{ not json").unwrap();
    let log = scratch.path("run.log");
    let out = runner()
        .current_dir(repo_root())
        .env("TMPDIR", &scratch.dir)
        .args(["--p1", "random", "--p2", "random", "--quiet", "--resume", &save, "--log", &log])
        .output()
        .expect("failed to run the runner");
    assert!(!out.status.success());
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(text.contains("FATAL save file") && text.contains("is not a valid game save"),
        "the log says why the run stopped:\n{text}");
}

/// The game `state` is, resumed by the runner with two random seats and
/// played to its end, its invariants checked at every decision: the state
/// it ends in.
fn played_on(scratch: &Scratch, name: &str, state: &serde_json::Value) -> serde_json::Value {
    let (save, after) = (scratch.path(name), scratch.path(&format!("{name}-after")));
    std::fs::write(&save, serde_json::json!({"state": state, "player_names": ["a", "b"], "seats": ["random", "random"]}).to_string()).unwrap();
    let out = runner()
        .current_dir(repo_root())
        .env("TMPDIR", &scratch.dir)
        .args(["--p1", "random", "--p2", "random", "--seed", "7", "--quiet", "--check-invariants"])
        .args(["--resume", &save, "--save", &after])
        .output()
        .expect("failed to run the runner");
    assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
    let after: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&after).unwrap()).unwrap();
    assert!(!after["state"]["result"].is_null(), "{name}: played to an end");
    after["state"].clone()
}

/// The last lines two games' logs have, for a failure to show where they part.
fn parting(a: &serde_json::Value, b: &serde_json::Value) -> String {
    let lines = |g: &serde_json::Value| g["game_log"].as_array().map_or(Vec::new(), |l| l.iter().map(|e| e["message"].to_string()).collect());
    let (a, b): (Vec<String>, Vec<String>) = (lines(a), lines(b));
    let i = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    format!("the same for {i} lines, then\n{:#?}\nand\n{:#?}", a.iter().skip(i).take(4).collect::<Vec<_>>(), b.iter().skip(i).take(4).collect::<Vec<_>>())
}

/// A game saved before the damage assignment order left the engine (the
/// rules in force have none, #982) is still a game: one waiting on that
/// question goes on from where the rules now do, the active player with
/// priority, exactly as the same game saved today; and one waiting on how
/// much of an attacker's damage goes to a blocker, saved before the
/// question said what is lethal, is asked it as it was.
#[test]
fn a_save_from_before_the_damage_order_was_retired_is_played_on() {
    use common::*;
    use mtg_engine::types::Step;
    use serde_json::{json, Value};

    let scratch = Scratch::new("retired-order");
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);
    state.turn_number = 3;
    let attacker = named_permanent(&mut state, &reg, "Kalonian Tusker", P0);
    let blockers = [named_permanent(&mut state, &reg, "Grizzly Bears", P1), named_permanent(&mut state, &reg, "Grizzly Bears", P1)];
    for player in [P0, P1] {
        for id in stock_library(&mut state, &reg, player, 10) {
            state.get_object_mut(id).unwrap().name = "Forest".into();
        }
    }
    submit_declare_attackers(&mut state, &[(attacker, P1)], &reg);
    state.step = Step::DeclareBlockers;
    submit_declare_blockers(&mut state, P1, &[(blockers[0], attacker), (blockers[1], attacker)], &reg);
    state.priority_player = Some(P0);
    state.trigger_event_index = state.events.len();
    let played_on = |name: &str, state: Value| played_on(&scratch, name, &state);

    // The same board, waiting on the order as it was asked: the defending
    // player's declaration just made, priority not yet the active player's.
    let today = serde_json::to_value(&state).unwrap();
    let mut before = today.clone();
    before["priority_player"] = json!(P1);
    before["combat"]["damage_assignment_order"] = json!({});
    before["awaiting_action"] = json!({"ResolutionChoice": {"player": P0, "source": attacker, "choice": {
        "ChooseDamageAssignmentOrder": {"description": "order the blockers", "attacker": attacker, "remaining": blockers, "options": ["a", "b"]}}}});
    assert_eq!(played_on("waiting-on-the-order", before), played_on("today", today), "the two are one game");

    // Waiting on the division: the prompt says no `lethal`, its least was
    // it, and the order announced is on the combat.
    state.priority_player = None;
    mtg_engine::engine::advance_step(&mut state, &reg);
    state.trigger_event_index = state.events.len();
    let mut before = serde_json::to_value(&state).unwrap();
    before["combat"]["damage_assignment_order"] = json!({attacker.0.to_string(): blockers});
    let asked = before.pointer_mut("/awaiting_action/ResolutionChoice/choice/AssignCombatDamage")
        .expect("the damage step asks for the division").as_object_mut().unwrap();
    assert!(asked.remove("lethal").is_some());
    assert_eq!((&asked["min"], &asked["max"]), (&json!(0), &json!(3)));
    asked["min"] = json!(2);
    asked["options"] = json!(["2", "3"]);
    played_on("waiting-on-the-division", before);

    // Three blockers, the last of them first in the order announced, and
    // two of the attacker's six damage given to it already: what is asked
    // next is about the second in that order, and all of it is dealt once.
    let mut state = game_at_step(Step::DeclareAttackers, P0);
    state.turn_number = 3;
    let attacker = named_permanent(&mut state, &reg, "Essence of the Wild", P0);
    let bears: Vec<_> = (0..3).map(|_| named_permanent(&mut state, &reg, "Grizzly Bears", P1)).collect();
    for player in [P0, P1] {
        library_of(&mut state, &reg, player, &[("Forest", 10)]);
    }
    state.forget_events();
    submit_declare_attackers(&mut state, &[(attacker, P1)], &reg);
    state.step = Step::DeclareBlockers;
    submit_declare_blockers(&mut state, P1, &bears.iter().map(|&b| (b, attacker)).collect::<Vec<_>>(), &reg);
    state.priority_player = None;
    state.trigger_event_index = state.events.len();
    mtg_engine::engine::advance_step(&mut state, &reg);
    state.trigger_event_index = state.events.len();
    let mut before = serde_json::to_value(&state).unwrap();
    assert_eq!(before["combat"]["blocker_assignments"][attacker.0.to_string()], json!(bears));
    before["combat"]["damage_assignment_order"] = json!({attacker.0.to_string(): [bears[2], bears[1], bears[0]]});
    before["combat"]["chosen_damage"] = json!({attacker.0.to_string(): [[bears[2], 2]]});
    before["awaiting_action"]["ResolutionChoice"]["choice"] = json!({"AssignCombatDamage": {
        "description": "how much of the 4 left goes to the second", "attacker": attacker, "blocker": bears[1],
        "min": 2, "max": 4, "options": ["2", "3", "4"], "first_strike_only": false}});
    let after = played_on("waiting-on-the-second-blocker", before);
    let dealt: u32 = after["game_log"].as_array().unwrap().iter().filter_map(|e| {
        let line = e["message"].as_str()?.strip_prefix("Essence of the Wild (#1) dealt ")?;
        line.contains("Grizzly Bears").then(|| line.split(' ').next()?.parse::<u32>().ok())?
    }).sum();
    assert_eq!(dealt, 6, "{}", after["game_log"]);
}

/// What the file held of a permanent a copy effect had made another card
/// was one field, `copy_grantor`: the card it is printed as, and where that
/// card's own effect gives an ability (Evil Twin's "except it has", CR
/// 707.9a) the card that gives it. Read without it, the Twin was a Tusker
/// for good: it had lost the ability, and died a Tusker card.
///
/// The same board saved then and today is one game: a Twin that copied a
/// Tusker, a token copy of that Twin (Cackling Counterpart), and the Bears
/// that entered as a copy of Essence of the Wild.
#[test]
fn a_save_from_before_a_copys_two_cards_were_told_apart_is_played_on() {
    use common::*;
    use mtg_engine::types::{Step, Zone};
    use serde_json::json;

    let scratch = Scratch::new("copy-grantor");
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    state.turn_number = 3;
    state.priority_player = Some(P0);
    for land in ["Island", "Swamp", "Mountain"] {
        named_permanent(&mut state, &reg, land, P0);
    }
    let tusker = named_permanent(&mut state, &reg, "Kalonian Tusker", P1);
    let essence = named_permanent(&mut state, &reg, "Essence of the Wild", P1);
    let bears = spell_in_hand(&mut state, &reg, "Grizzly Bears", P1);
    state.move_object(bears, Zone::Battlefield, &reg);
    let twin = enters_as_copy_of(&mut state, &reg, "Evil Twin", P0, Some(tusker));
    let token = state.create_token_copy(twin, P0, &reg);
    for player in [P0, P1] {
        library_of(&mut state, &reg, player, &[("Lightning Bolt", 12)]);
    }
    state.forget_events();
    state.pending_triggers.clear();

    let card = |name: &str| reg.get_id_by_name(name);
    let is = |id| { let o = state.get_object(id).unwrap(); (o.name.as_str(), o.printed_as, o.copied_ability) };
    assert_eq!(is(bears), ("Essence of the Wild", card("Grizzly Bears"), None));
    assert_eq!(is(twin), ("Kalonian Tusker", card("Evil Twin"), card("Evil Twin")));
    assert_eq!(is(token), ("Kalonian Tusker", None, card("Evil Twin")));

    let today = serde_json::to_value(&state).unwrap();
    let mut before = today.clone();
    for (id, grantor) in [(bears, card("Grizzly Bears")), (twin, card("Evil Twin")), (token, card("Evil Twin")), (tusker, None), (essence, None)] {
        let object = before["objects"][id.0.to_string()].as_object_mut().unwrap();
        assert!(object.remove("printed_as").is_some() && object.remove("copied_ability").is_some());
        object.insert("copy_grantor".into(), json!(grantor));
    }
    let (now, then) = (played_on(&scratch, "today", &today), played_on(&scratch, "before", &before));
    assert!(now == then, "the two are one game: {}", parting(&now, &then));

    // And the game is one in which it told: the Twin's ability was used, and
    // it is an Evil Twin card again.
    assert_eq!((&then["objects"][twin.0.to_string()]["name"], &then["objects"][twin.0.to_string()]["zone"]),
        (&json!("Evil Twin"), &json!("Graveyard")));
    let log = then["game_log"].to_string();
    assert!(log.contains("activated") && log.contains("Evil Twin"), "{log}");
}

/// A mulligan was seven new cards, and the cards it puts on the bottom were
/// owed until everyone had kept; now each is finished before anyone
/// declares again (CR 103.5). A save from then, in the middle of that, was
/// refused, or went on with a mulligan that cost nothing.
///
/// Whoever owes cards puts them on the bottom first, and declares again.
#[test]
fn a_save_from_the_mulligans_before_each_was_finished_is_played_on() {
    use common::*;
    use mtg_engine::engine::{self, Decklist, GameConfig};
    use serde_json::json;

    let scratch = Scratch::new("mulligans");
    let reg = registry();
    let deck = || Decklist { entries: vec![("Forest".into(), 5), ("Grizzly Bears".into(), 5)] };
    let start = engine::setup_game(&GameConfig {
        player_names: vec!["a".into(), "b".into()],
        decklists: vec![deck(), deck()],
        starting_life: 20,
        starting_player: Some(P1),
        rng_seed: Some(3),
    }, &reg);
    let start = serde_json::to_value(&start).unwrap();
    assert_eq!(start["awaiting_action"], json!({"MulliganDecision": {"player": 1}}), "p1 is on the play");

    // Of each player, in the order p0, p1: mulligans taken, whether they had
    // kept, and which cards are owed. All hold seven cards then; today only
    // one who is yet to put cards on the bottom does.
    type Player = (u32, bool);
    let position = |players: [Player; 2], awaiting: serde_json::Value, pending: serde_json::Value, position: u8| {
        let mut s = start.clone();
        for (p, (taken, kept)) in players.into_iter().enumerate() {
            s["players"][p]["mulligan_count"] = json!(taken);
            s["players"][p]["mulligan_kept"] = json!(kept);
        }
        s["awaiting_action"] = awaiting;
        s["pending_mulligan_bottoms"] = pending;
        s["mulligan_round_position"] = json!(position);
        s
    };
    let decides = |p: u8| json!({"MulliganDecision": {"player": p}});
    let bottoms = |p: u8, count: u32| json!({"BottomAfterMulligan": {"player": p, "count": count}});
    let cases = [
        ("p1 kept, p0 is asked",
            position([(0, false), (0, true)], decides(0), json!([[1, 0]]), 1), false,
            position([(0, false), (0, true)], decides(0), json!([]), 1)),
        ("p1 has mulliganed, p0 is asked",
            position([(0, false), (1, false)], decides(0), json!([]), 1), true,
            position([(0, false), (1, false)], bottoms(1, 1), json!([]), 0)),
        ("p1 kept seven and p0, who has mulliganed twice, is asked again",
            position([(2, false), (0, true)], decides(0), json!([[1, 0]]), 1), false,
            position([(2, false), (0, true)], bottoms(0, 2), json!([]), 0)),
        ("both kept, and p1 bottoms before p0",
            position([(1, true), (2, true)], bottoms(1, 2), json!([[0, 1]]), 2), false,
            position([(1, false), (2, false)], bottoms(1, 2), json!([[0, 1]]), 0)),
        ("more than seven were allowed",
            position([(0, true), (9, true)], bottoms(1, 7), json!([[0, 0]]), 2), false,
            position([(0, true), (7, false)], bottoms(1, 7), json!([]), 0)),
    ];
    for (i, (name, mut before, mulled, today)) in cases.into_iter().enumerate() {
        before.as_object_mut().unwrap().remove("mulligans_declared");
        before["mulligan_round_mulled"] = json!(mulled);
        let (now, then) = (played_on(&scratch, &format!("today-{i}"), &today), played_on(&scratch, &format!("before-{i}"), &before));
        assert!(now == then, "{name}: the two are one game: {}", parting(&now, &then));
    }
}

/// "Its controller may search their library for a basic land card, put it
/// onto the battlefield, then shuffle" (Ghost Quarter) was asked as one
/// question, which land or none, and is asked as two. A save waiting on the
/// one goes on with the first of the two.
#[test]
fn a_save_waiting_on_ghost_quarters_one_question_is_asked_the_first_of_two() {
    use common::*;
    use mtg_engine::types::Step;
    use serde_json::json;

    let scratch = Scratch::new("ghost-quarter");
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    state.turn_number = 3;
    state.priority_player = Some(P0);
    let quarter = named_permanent(&mut state, &reg, "Ghost Quarter", P0);
    let forest = named_permanent(&mut state, &reg, "Forest", P1);
    for player in [P0, P1] {
        library_of(&mut state, &reg, player, &[("Grizzly Bears", 6), ("Forest", 6)]);
    }
    activated_and_asked(&mut state, &reg, quarter, |action|
        matches!(action, mtg_engine::actions::Action::ActivateAbility { targets, .. } if targets.as_slice() == [mtg_engine::actions::Target::Object(forest)]));

    let today = serde_json::to_value(&state).unwrap();
    let mut before = today.clone();
    let asked = before.pointer_mut("/awaiting_action/ResolutionChoice").expect("the search is asked about");
    assert!(asked["choice"].get("YesNo").is_some() && asked["player"] == json!(P1), "{asked}");
    let lands: Vec<serde_json::Value> = state.get_player(P1).library_order.iter()
        .filter(|&&id| state.get_object(id).unwrap().name == "Forest").map(|id| json!({"Object": id})).collect();
    asked["choice"] = json!({"ChooseTarget": {
        "description": "Ghost Quarter: choose a basic land card to put onto the battlefield",
        "options": lands, "optional": true,
        "effect": {"FinishLibrarySearch": {"searcher": P1, "destination": "Battlefield", "tapped": false}}}});
    let (now, then) = (played_on(&scratch, "today", &today), played_on(&scratch, "before", &before));
    assert!(now == then, "the two are one game: {}", parting(&now, &then));
    assert!(then["game_log"].to_string().contains("search"), "p1 answered whether to search");
}

/// A token copy of an Evil Twin card (Back from the Brink) was not made
/// until its creator had chosen what it enters as a copy of; the token
/// waits for the answer now. A save waiting on that choice is asked it.
#[test]
fn a_save_waiting_on_what_a_token_enters_as_is_asked_again() {
    use common::*;
    use mtg_engine::types::Step;
    use serde_json::json;

    let scratch = Scratch::new("token-copy");
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    state.turn_number = 3;
    state.priority_player = Some(P0);
    let brink = named_permanent(&mut state, &reg, "Back from the Brink", P0);
    for land in ["Island", "Swamp", "Forest", "Forest"] {
        named_permanent(&mut state, &reg, land, P0);
    }
    named_permanent(&mut state, &reg, "Kalonian Tusker", P1);
    named_permanent(&mut state, &reg, "Grizzly Bears", P1);
    let twin = named_card_in_graveyard(&mut state, &reg, "Evil Twin", P0);
    for player in [P0, P1] {
        library_of(&mut state, &reg, player, &[("Forest", 10)]);
    }
    activated_and_asked(&mut state, &reg, brink, |action| matches!(action, mtg_engine::actions::Action::ActivateAbility { .. }));

    let today = serde_json::to_value(&state).unwrap();
    let mut before = today.clone();
    let asked = before.pointer_mut("/awaiting_action/ResolutionChoice").expect("what it enters as is asked");
    asked["choice"]["ChooseTarget"]["effect"] = json!({"EnterAsCopyToken": {"of": twin}});
    asked["source"] = json!(twin);
    // The token had no number yet.
    before["next_object_id"] = json!(state.next_object_id - 1);
    before["pending_entry_choices"] = json!([]);
    assert_eq!(before.as_object_mut().unwrap().remove("arriving_tokens").and_then(|a| a.as_array().map(Vec::len)), Some(1));
    before["pending_token_copies"] = json!([{"of": twin, "owner": P0}]);
    let (now, then) = (played_on(&scratch, "today", &today), played_on(&scratch, "before", &before));
    assert!(now == then, "the two are one game: {}", parting(&now, &then));
    assert!(then["game_log"].to_string().contains("enters as a copy of"), "the token entered as a copy");
}

/// What a token of no card is printed as is kept beside what effects have
/// made of it, and a token that entered as a copy of one (an Evil Twin's
/// from Back from the Brink) kept what it had been made as: a Zombie Token
/// with no subtypes, which its file was refused for. It is what it copied
/// (CR 707.3).
#[test]
fn a_save_of_a_token_that_copied_a_token_is_read_as_the_copy_it_is() {
    use common::*;
    use mtg_engine::types::Step;
    use serde_json::json;

    let scratch = Scratch::new("copied-token");
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    state.turn_number = 3;
    state.priority_player = Some(P0);
    let zombie = state.create_token_with_subtypes("Zombie Token", P0, 2, 2, vec![mtg_engine::types::Color::Black],
        vec![mtg_engine::types::CardType::Creature], vec![], vec!["Zombie".into()], &reg)[0];
    let brink = named_permanent(&mut state, &reg, "Back from the Brink", P0);
    for land in ["Island", "Swamp", "Forest", "Forest"] {
        named_permanent(&mut state, &reg, land, P0);
    }
    named_card_in_graveyard(&mut state, &reg, "Evil Twin", P0);
    for player in [P0, P1] {
        library_of(&mut state, &reg, player, &[("Forest", 10)]);
    }
    activated_and_asked(&mut state, &reg, brink, |action| matches!(action, mtg_engine::actions::Action::ActivateAbility { .. }));
    let mut chosen = false;
    mtg_engine::engine::resume_game_loop(&mut state, &reg, |_, _, _| {
        if chosen {
            return mtg_engine::actions::Action::AbandonGame;
        }
        chosen = true;
        mtg_engine::actions::Action::ResolveChoice { choice: mtg_engine::actions::ResolvedChoice::ChosenTarget(Some(mtg_engine::actions::Target::Object(zombie))) }
    });

    let today = serde_json::to_value(&state).unwrap();
    let mut before = today.clone();
    let copy = before["objects"].as_object_mut().unwrap().values_mut()
        .find(|o| o["name"] == json!("Zombie Token") && o["id"] != json!(zombie)).expect("the copy is there");
    assert_eq!(copy["token_face"], today["objects"][zombie.0.to_string()]["token_face"], "{copy}");
    copy["token_face"] = json!({"name": "Evil Twin", "power": 0, "toughness": 0, "colors": [], "keywords": [], "card_types": [], "subtypes": []});
    let (now, then) = (played_on(&scratch, "today", &today), played_on(&scratch, "before", &before));
    assert!(now == then, "the two are one game: {}", parting(&now, &then));
}

/// "Return the exiled card" (Fiend Hunter) read which card that is off the
/// Hunter in the graveyard, and reads it off what is kept of a permanent
/// that left. A save from before that was kept, with the ability on the
/// stack, returned nothing.
#[test]
fn a_save_from_before_what_left_was_kept_returns_what_a_fiend_hunter_exiled() {
    use common::*;
    use mtg_engine::actions::{Action, Target};
    use mtg_engine::types::{Step, Zone};
    use serde_json::json;

    let scratch = Scratch::new("departed");
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    state.turn_number = 3;
    state.priority_player = Some(P0);
    let hunter = named_permanent(&mut state, &reg, "Fiend Hunter", P0);
    let bears = named_permanent(&mut state, &reg, "Grizzly Bears", P1);
    for _ in 0..2 {
        named_permanent(&mut state, &reg, "Swamp", P0);
    }
    let victim = spell_in_hand(&mut state, &reg, "Victim of Night", P0);
    for player in [P0, P1] {
        library_of(&mut state, &reg, player, &[("Forest", 10)]);
    }
    state.move_object(bears, Zone::Exile, &reg);
    state.get_object_mut(hunter).unwrap().card_state.insert("exiled_creature".into(), bears);
    state.forget_events();
    state.pending_triggers.clear();
    // Each priority is asked for, one with nothing but a pass to do as well.
    state.observe_every_submit = true;
    let mut cast = false;
    mtg_engine::engine::resume_game_loop(&mut state, &reg, |s, who, legal| {
        if s.get_object(hunter).unwrap().zone != Zone::Battlefield {
            return Action::AbandonGame;
        }
        if cast {
            return Action::PassPriority;
        }
        cast = true;
        assert_eq!(who, P0);
        legal.actions.iter().find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == victim && targets.as_slice() == [Target::Object(hunter)])).expect("cast at the Hunter").clone()
    });
    assert_eq!((state.stack.len(), state.get_object(bears).unwrap().zone), (1, Zone::Exile), "the ability is on the stack");

    let today = serde_json::to_value(&state).unwrap();
    let mut before = today.clone();
    let left = before.as_object_mut().unwrap().remove("departed").expect("what left is kept");
    assert_eq!(left[0]["card_state"], json!({"exiled_creature": bears}), "{left}");
    let (now, then) = (played_on(&scratch, "today", &today), played_on(&scratch, "before", &before));
    assert!(now == then, "the two are one game: {}", parting(&now, &then));
    assert!(then["game_log"].to_string().contains("Grizzly Bears (#2) returned to the battlefield"), "{}", then["game_log"]);
}

/// Real cards on the bottom of `player`'s library, which a save is held to.
fn library_of(
    state: &mut mtg_engine::state::GameState, reg: &mtg_engine::cards::CardRegistry,
    player: mtg_engine::ids::PlayerId, cards: &[(&str, usize)],
) {
    for &(name, n) in cards {
        for _ in 0..n {
            let id = common::spell_in_hand(state, reg, name, player);
            state.put_into_library(id, mtg_engine::state::LibraryPosition::Bottom, reg);
        }
    }
}

/// `source`'s ability that `wanted` picks, activated and passed on until its
/// resolution asks something.
fn activated_and_asked(
    state: &mut mtg_engine::state::GameState, reg: &mtg_engine::cards::CardRegistry,
    source: mtg_engine::ids::ObjectId, wanted: impl Fn(&mtg_engine::actions::Action) -> bool,
) {
    use mtg_engine::actions::Action;
    use mtg_engine::state::AwaitingAction;
    let mut activated = false;
    mtg_engine::engine::resume_game_loop(state, reg, |s, who, legal| {
        if matches!(s.awaiting_action, Some(AwaitingAction::ResolutionChoice { .. })) {
            return Action::AbandonGame;
        }
        if activated {
            return Action::PassPriority;
        }
        activated = true;
        legal.actions.iter()
            .find(|a| matches!(a, Action::ActivateAbility { object_id, .. } if *object_id == source) && wanted(a))
            .unwrap_or_else(|| panic!("p{} is not offered it: {:?}", who.0, legal.actions)).clone()
    });
    assert!(activated && matches!(state.awaiting_action, Some(AwaitingAction::ResolutionChoice { .. })), "{:?}", state.awaiting_action);
}

/// #836: the notes block — the tail of an LLM seat's last reasoning — is
/// how a seat sent no history carries a plan to its next decision, and the
/// save did not hold it, so the first prompt after `--resume` had the
/// recap and the board and not the plan made just before the save.
///
/// A stub seat kills the runner partway through, the way an operator's
/// Ctrl-C or a dead machine would; the resumed game's first prompt has to
/// carry the notes the save was written with.
#[test]
fn a_resumed_llm_seat_gets_its_notes_back() {
    let scratch = Scratch::new("notes");
    let stub = scratch.path("seat.py");
    std::fs::write(&stub, format!(r#"#!/usr/bin/env python3
import os, signal, subprocess, sys
stub = {real:?}
if sys.argv[1:2] == ["--version"]:
    os.execv(sys.executable, [sys.executable, stub, "--version"])
counter = {counter:?}
n = int(open(counter).read()) if os.path.exists(counter) else 0
open(counter, "w").write(str(n + 1))
if os.environ.get("KILL_AT") and n + 1 == int(os.environ["KILL_AT"]):
    os.kill(os.getppid(), signal.SIGKILL)
    sys.exit(1)
msg = sys.stdin.read()
r = subprocess.run([sys.executable, stub, *sys.argv[1:]], input=msg, capture_output=True, text=True)
sys.stdout.write(r.stdout)
"#, real = repo_root().join("scripts/llm-prompt-stub.py").to_string_lossy(),
        counter = scratch.path("calls")))
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let save = scratch.path("game.json");

    let killed = runner()
        .current_dir(repo_root())
        .env("TMPDIR", &scratch.dir)
        .env("CLAUDE_CODE_BIN", &stub)
        .env("STUB_CALLS", "/dev/null")
        .env("KILL_AT", "12")
        .args(["--p1", "cc", "--p2", "random", "--seed", "5", "--quiet", "--save", &save])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("the runner runs");
    assert!(!killed.success(), "the stub killed the run mid-game");
    let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&save).unwrap()).unwrap();
    let notes = saved["seat_notes"][0].as_str()
        .unwrap_or_else(|| panic!("the save holds seat p0's notes: {}", saved["seat_notes"]))
        .to_string();
    assert!(saved["seat_notes"][1].is_null(), "the random seat keeps none");

    let log = scratch.path("resumed.log");
    let resumed = runner()
        .current_dir(repo_root())
        .env("TMPDIR", &scratch.dir)
        .env("CLAUDE_CODE_BIN", &stub)
        .env("STUB_CALLS", "/dev/null")
        .args(["--resume", &save, "--seed", "5", "--quiet", "--log", &log])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("the resumed runner runs");
    assert!(resumed.success(), "the resumed game plays out: {resumed}");
    let logged = std::fs::read_to_string(&log).unwrap();
    let first_prompt = logged.split("\tPROMPT [").nth(1).expect("the resumed seat was asked something");
    let first_prompt = first_prompt.split("\n20").next().unwrap();
    assert!(first_prompt.contains(&format!("Your notes from your last decision:\n{notes}")),
        "the first prompt after the resume carries the saved notes {notes:?}:\n{first_prompt}");
}

/// The prompt bodies of a log, in order.
fn prompt_bodies(log: &str) -> Vec<String> {
    let mut bodies = Vec::new();
    let mut current: Option<Vec<&str>> = None;
    for line in log.lines() {
        let is_header = line.len() > 4 && line.as_bytes()[..4].iter().all(u8::is_ascii_digit);
        if is_header {
            if let Some(body) = current.take() {
                bodies.push(body.join("\n"));
            }
            if line.contains("\tPROMPT [") {
                current = Some(Vec::new());
            }
        } else if let Some(body) = current.as_mut() {
            body.push(line);
        }
    }
    if let Some(body) = current {
        bodies.push(body.join("\n"));
    }
    bodies
}

/// A save holds the LLM seat's whole memory — notes, how far into the log
/// it has been shown, a pass-until in progress — so a resumed seat's next
/// prompt is the one it was sent live, byte for byte, with no recap of the
/// game in front of it. That is what lets `--resume <save> --stop-after 1`
/// replay a saved position as one decision (`scripts/decision-eval/`).
///
/// `capture-claude.py` keeps the save at every model call of a stub game;
/// each kept position is then resumed for one decision, and its prompt
/// must be one the live game sent.
#[test]
fn every_saved_position_resumes_as_the_prompt_it_was_live() {
    let scratch = Scratch::new("exact");
    let save = scratch.path("live.json");
    let positions = scratch.path("positions");
    let live_log = scratch.path("live.log");
    let live = runner()
        .current_dir(repo_root())
        .env("TMPDIR", &scratch.dir)
        .env("CLAUDE_CODE_BIN", repo_root().join("scripts/decision-eval/capture-claude.py"))
        .env("EVAL_REAL_BIN", repo_root().join("scripts/llm-prompt-stub.py"))
        .env("EVAL_SAVE", &save)
        .env("EVAL_POSITIONS", &positions)
        .env("STUB_CALLS", "/dev/null")
        .args(["--p1", "cc", "--p2", "random", "--seed", "3", "--quiet", "--save", &save, "--log", &live_log])
        .output()
        .expect("the runner runs");
    assert!(live.status.success(), "the live game plays out: {}", String::from_utf8_lossy(&live.stderr));
    let live_prompts = prompt_bodies(&std::fs::read_to_string(&live_log).unwrap());
    let mut kept: Vec<PathBuf> = std::fs::read_dir(&positions).expect("positions were kept")
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "save"))
        .collect();
    kept.sort();
    assert!(kept.len() >= 20, "a game's worth of positions was kept: {}", kept.len());

    // Every fourth position, and the last: enough to cross a pass-until,
    // a combat prompt and a turn boundary without replaying all of them.
    let mut chosen: Vec<&PathBuf> = kept.iter().step_by(4).collect();
    chosen.push(kept.last().unwrap());
    for position in chosen {
        let log = scratch.path("replay.log");
        let _ = std::fs::remove_file(&log);
        let out = runner()
            .current_dir(repo_root())
            .env("TMPDIR", &scratch.dir)
            .env("CLAUDE_CODE_BIN", repo_root().join("scripts/llm-prompt-stub.py"))
            .env("STUB_CALLS", "/dev/null")
            .args(["--resume", position.to_str().unwrap(), "--p1", "cc", "--p2", "random", "--quiet"])
            .args(["--stop-after", "1", "--log", &log])
            .output()
            .expect("the resumed runner runs");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && stdout.lines().any(|l| l.starts_with("DECISION 1 p0 ")),
            "{} replays as one decision of the LLM seat:\n{stdout}\n{}", position.display(),
            String::from_utf8_lossy(&out.stderr));
        let replayed = std::fs::read_to_string(&log).unwrap();
        assert!(!replayed.contains("\tRESUME ("), "no recap is sent to a seat whose memory was saved:\n{replayed}");
        let first = prompt_bodies(&replayed).into_iter().next()
            .unwrap_or_else(|| panic!("{} asked the model something:\n{replayed}", position.display()));
        assert!(live_prompts.contains(&first),
            "{} resumed with a prompt the live game never sent:\n{first}", position.display());
    }
}

/// #921's twin: `capture-claude.py` with a positions directory it cannot
/// write fails the runner's preflight, rather than warning at every model
/// call of a game that keeps nothing.
#[test]
fn a_capture_that_cannot_keep_positions_is_refused_before_the_game() {
    let scratch = Scratch::new("capture-unwritable");
    let save = scratch.path("live.json");
    let out = runner()
        .current_dir(repo_root())
        .env("TMPDIR", &scratch.dir)
        .env("CLAUDE_CODE_BIN", repo_root().join("scripts/decision-eval/capture-claude.py"))
        .env("EVAL_REAL_BIN", repo_root().join("scripts/llm-prompt-stub.py"))
        .env("EVAL_SAVE", &save)
        .env("EVAL_POSITIONS", "/dev/null/positions")
        .env("STUB_CALLS", "/dev/null")
        .args(["--p1", "cc", "--p2", "random", "--seed", "3", "--quiet", "--save", &save])
        .output()
        .expect("the runner runs");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "refused before the game: {stderr}");
    assert!(stderr.contains("not runnable") && stderr.contains("EVAL_POSITIONS '/dev/null/positions' cannot be written"),
        "the capture's own reason reaches the operator: {stderr}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("DECISION"), "no decision was asked");
}

/// #920's game twin: a save records the history, the answer format and the
/// pass-until row (#931) an LLM seat's system prompt was made under, and a
/// resume under others says
/// so in the words `replay.py` reads; one under the same says nothing.
#[test]
fn a_position_resumed_under_other_prompt_settings_says_so() {
    let scratch = Scratch::new("unlike-live");
    let save = scratch.path("live.json");
    let run = |args: &[&str], env: &[(&str, &str)]| {
        runner()
            .current_dir(repo_root())
            .env("TMPDIR", &scratch.dir)
            .env("CLAUDE_CODE_BIN", repo_root().join("scripts/llm-prompt-stub.py"))
            .env("STUB_CALLS", "/dev/null")
            .env_remove("MTG_LLM_HISTORY")
            .env_remove("MTG_CLAUDE_CODE_ANSWERS")
            .env_remove("MTG_LLM_PASS_UNTIL")
            .envs(env.iter().copied())
            .args(args)
            .output()
            .expect("the runner runs")
    };
    let live = run(&["--p1", "cc", "--p2", "random", "--seed", "3", "--quiet", "--save", &save, "--stop-after", "4"], &[]);
    assert!(live.status.success(), "{}", String::from_utf8_lossy(&live.stderr));
    let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&save).unwrap()).unwrap();
    assert_eq!((&saved["history"], &saved["text_answers"], &saved["pass_until"]),
        (&serde_json::json!(0), &serde_json::json!(true), &serde_json::json!(true)));

    let resume = ["--resume", save.as_str(), "--p1", "cc", "--p2", "random", "--quiet", "--stop-after", "1"];
    let same = run(&resume, &[]);
    assert!(same.status.success(), "{}", String::from_utf8_lossy(&same.stderr));
    assert!(!String::from_utf8_lossy(&same.stderr).contains("not the live one"), "{}", String::from_utf8_lossy(&same.stderr));
    let other = run(&resume, &[("MTG_LLM_HISTORY", "2"), ("MTG_CLAUDE_CODE_ANSWERS", "schema")]);
    let stderr = String::from_utf8_lossy(&other.stderr);
    let unlike: Vec<&str> = stderr.lines().filter(|l| l.contains(": its system prompt is not the live one: ")).collect();
    assert_eq!(unlike.len(), 2, "{stderr}");
    assert!(unlike.iter().any(|l| l.contains("MTG_LLM_HISTORY=0")) && unlike.iter().any(|l| l.contains("MTG_CLAUDE_CODE_ANSWERS=text")),
        "{stderr}");
    // #931: the pass-until row is in the system prompt and on every
    // priority menu, so a position resumed without it is another question.
    let off = run(&resume, &[("MTG_LLM_PASS_UNTIL", "off")]);
    let stderr = String::from_utf8_lossy(&off.stderr);
    assert!(off.status.success(), "{stderr}");
    let unlike: Vec<&str> = stderr.lines().filter(|l| l.contains(": its system prompt is not the live one: ")).collect();
    assert_eq!(unlike.len(), 1, "{stderr}");
    assert!(unlike[0].contains("MTG_LLM_PASS_UNTIL=on, and is resumed with the pass-until row off"), "{stderr}");
}

/// #1009's game twin: a position the runner cannot resume is a row that says
/// why. `replay.py` kept only the exit status, and the runner's reason
/// ("Error: ...") is followed on stderr by its token usage, so even the last
/// line would not have been it.
#[test]
fn replay_py_keeps_the_runners_reason_for_a_position_it_could_not_resume() {
    if !std::process::Command::new("python3").arg("--version").output().is_ok_and(|o| o.status.success()) {
        eprintln!("skipping: no python3 to run replay.py with");
        return;
    }
    let scratch = Scratch::new("replay-reason");
    let positions = scratch.dir.join("positions");
    std::fs::create_dir_all(&positions).unwrap();
    std::fs::write(positions.join("0001.save"), "not a save").unwrap();
    let out = std::process::Command::new("python3")
        .current_dir(repo_root())
        .env("TMPDIR", &scratch.dir)
        .env("CLAUDE_CODE_BIN", repo_root().join("scripts/llm-prompt-stub.py"))
        .env("STUB_CALLS", "/dev/null")
        .arg("scripts/decision-eval/replay.py")
        .args(["--positions", &scratch.path("positions"), "--out", &scratch.path("out"),
               "--name", "x", "--p1", "cc", "--jobs", "1", "--bin", env!("CARGO_BIN_EXE_mtg-runner")])
        .output()
        .expect("replay.py runs");
    let rows = std::fs::read_to_string(scratch.dir.join("out/x.jsonl"))
        .unwrap_or_else(|e| panic!("no rows ({e}): {}", String::from_utf8_lossy(&out.stderr)));
    let row: serde_json::Value = serde_json::from_str(rows.lines().next().expect("one row")).unwrap();
    assert_ne!(row["exit"], serde_json::json!(0), "{row}");
    let error = row["error"].as_str().unwrap_or_else(|| panic!("the row says why: {row}"));
    assert!(error.starts_with("Error: ") && error.contains("0001.save"), "{row}");

    // The other ways the runner stops, from #1009's review: a panic (no
    // hook here, so the last line is the backtrace footer), an invariant
    // break and an invalid save, whose reasons are the lines after the
    // opener.
    let shapes = r#"
import sys; sys.path.insert(0, "scripts/decision-eval")
from replay import reason
assert reason("WARN x\nthread 'main' (4) panicked at a.rs:1:1:\nboom\nstack backtrace:\nnote: Some details are omitted") \
    == "thread 'main' (4) panicked at a.rs:1:1: boom"
assert reason("INVARIANT VIOLATION at action 3 (turn 1):\n  - two lands\nlast game log entries:\n  | x\nTokens: 0") \
    == "INVARIANT VIOLATION at action 3 (turn 1): - two lands"
assert reason("Error: save file 'p' describes an invalid game state:\n  - no library\nTokens: 0") \
    == "Error: save file 'p' describes an invalid game state: - no library"
assert reason("something else\nlast") == "last"
"#;
    let py = std::process::Command::new("python3").current_dir(repo_root()).args(["-I", "-c", shapes])
        .output().expect("python3 runs");
    assert!(py.status.success(), "{}", String::from_utf8_lossy(&py.stderr));
}

/// That a game saved as `before` is, resumed, the game that, saved as
/// today, ended as `today`: or where it went another way.
///
/// The one thing it may have forgotten is which card something was that had
/// left the battlefield by the save and has not been back, where it says
/// nothing its `card_id` does not.
fn one_game(scratch: &Scratch, before: serde_json::Value, today: &serde_json::Value) -> Result<(), String> {
    let mut before = played_on(scratch, "before", &before);
    for (id, object) in before["objects"].as_object_mut().unwrap() {
        let was = &today["objects"][id];
        if object["last_card_id"].is_null() && was["last_card_id"] == was["card_id"] {
            object["last_card_id"] = was["last_card_id"].clone();
        }
    }
    if before == *today {
        return Ok(());
    }
    let lines = |v: &serde_json::Value| -> Vec<String> {
        v["game_log"].as_array().unwrap().iter().map(|l| l["message"].to_string()).collect()
    };
    let (b, t) = (lines(&before), lines(today));
    let at = b.iter().zip(&t).take_while(|(b, t)| b == t).count();
    if b == t {
        let fields: Vec<_> = today.as_object().unwrap().keys().filter(|&k| before[k] != today[k]).collect();
        return Err(format!("the same log and another state: {fields:?}"));
    }
    Err(format!("another game: its log says {:?} where it was {:?}", b.get(at), t.get(at)))
}

/// `state` as a build saved it that kept on one field, `copy_grantor`, both
/// what a copy is printed as and whose copy effect gave it an ability (the
/// second only, on a token copied from one that has it), and nothing of
/// what had left the battlefield.
fn as_copies_were_saved(state: &serde_json::Value) -> serde_json::Value {
    let mut state = state.clone();
    for object in state["objects"].as_object_mut().unwrap().values_mut() {
        let object = object.as_object_mut().unwrap();
        let (printed_as, ability) = (object.remove("printed_as").unwrap(), object.remove("copied_ability").unwrap());
        object.insert("copy_grantor".into(), if printed_as.is_null() { ability } else { printed_as });
        object.remove("last_card_id").unwrap();
    }
    for since in ["departed", "ceased_tokens"] {
        state.as_object_mut().unwrap().remove(since).unwrap();
    }
    state
}

/// A copy saved while what it is printed as and the ability its copy effect
/// gave it (CR 707.9a) were one field is still both: an Evil Twin that
/// entered as a copy of a Grizzly Bears, of a token or of a Werewolf
/// destroys creatures of its name and is an Evil Twin once it leaves, the
/// token copies of them have the ability too, and what entered as a copy
/// of Essence of the Wild, a card, a token or a Twin that chose nothing,
/// has none and is its own card again when it goes. Read by its new names
/// alone, the field was dropped without a word: the ability was gone, and
/// the Twin was a Grizzly Bears card for good.
#[test]
fn copies_saved_before_their_memory_was_two_fields_are_played_on() {
    use common::*;
    use mtg_engine::ids::CardId;
    use mtg_engine::types::{CardType, Color, Step, Zone};

    let scratch = Scratch::new("old-copies");
    let reg = registry();
    let twin = reg.get_id_by_name("Evil Twin");
    let (mut used, mut wrong) = (0, Vec::new());
    for copied in ["Grizzly Bears", "a token", "Villagers of Estwald", "Essence of the Wild"] {
        let mut state = game_at_step(Step::PrecombatMain, P0);
        state.turn_number = 3;
        for who in [P0, P1] {
            for land in ["Island", "Swamp", "Forest"] {
                for _ in 0..3 { named_permanent(&mut state, &reg, land, who); }
            }
            for id in stock_library(&mut state, &reg, who, 5) {
                state.get_object_mut(id).unwrap().name = "Forest".into();
            }
        }
        let of = if copied == "a token" {
            state.create_token_with_subtypes("", P1, 2, 2, vec![Color::Black], vec![CardType::Creature],
                vec![], vec!["Zombie".into()], &reg)[0]
        } else {
            named_permanent(&mut state, &reg, copied, P1)
        };
        if copied == "Essence of the Wild" {
            let under = spell_in_hand(&mut state, &reg, "Walking Corpse", P1);
            state.move_object(under, Zone::Battlefield, &reg);
            let token = state.create_token_with_subtypes("", P1, 2, 2, vec![Color::Black], vec![CardType::Creature],
                vec![], vec!["Zombie".into()], &reg)[0];
            let declined = enters_as_copy_of(&mut state, &reg, "Evil Twin", P1, None);
            for (id, printed) in [(under, reg.get_id_by_name("Walking Corpse")), (token, Some(CardId(0))), (declined, twin)] {
                let o = state.get_object(id).unwrap();
                assert_eq!((o.card_id, o.printed_as, o.copied_ability), (state.get_object(of).unwrap().card_id, printed, None));
            }
        } else {
            let copy = enters_as_copy_of(&mut state, &reg, "Evil Twin", P0, Some(of));
            let token = state.create_token_copy(copy, P0, &reg);
            for id in [copy, token] {
                assert_eq!(state.get_object(id).unwrap().copied_ability, twin);
            }
        }
        state.forget_events();
        state.pending_triggers.clear();

        let today = serde_json::to_value(&state).unwrap();
        let ended = played_on(&scratch, "today", &today);
        used += ended["game_log"].to_string().matches("Destroy target creature with the same name").count();
        if let Err(other) = one_game(&scratch, as_copies_were_saved(&today), &ended) {
            wrong.push(format!("a copy of {copied}: {other}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(used > 0, "a Twin's ability was used in none of them");
}

/// A Fiend Hunter's "return the exiled card to the battlefield", saved on
/// the stack before what had left the battlefield was kept as it was, still
/// returns the card: which one is on the Hunter in the graveyard, where it
/// was read from. It resolved and did nothing.
#[test]
fn a_fiend_hunters_last_ability_saved_on_the_stack_still_returns_the_card() {
    use common::*;
    use mtg_engine::types::{Step, Zone};

    let scratch = Scratch::new("old-hunter");
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    state.turn_number = 3;
    for who in [P0, P1] {
        for id in stock_library(&mut state, &reg, who, 5) {
            state.get_object_mut(id).unwrap().name = "Forest".into();
        }
    }
    let hunter = named_permanent(&mut state, &reg, "Fiend Hunter", P0);
    let bears = named_permanent(&mut state, &reg, "Grizzly Bears", P1);
    state.move_object(bears, Zone::Exile, &reg);
    state.get_object_mut(hunter).unwrap().card_state.insert("exiled_creature".into(), bears);
    state.forget_events();
    mtg_engine::destruction::try_destroy(&mut state, hunter, &reg);
    mtg_engine::triggers::collect_triggers(&mut state, &reg);
    assert_eq!((state.stack.len(), state.awaiting_action.is_some()), (1, false), "the Hunter's ability");

    let today = serde_json::to_value(&state).unwrap();
    let ended = played_on(&scratch, "today", &today);
    assert!(ended["game_log"].to_string().contains("returned to the battlefield"));
    one_game(&scratch, as_copies_were_saved(&today), &ended).unwrap();
}
