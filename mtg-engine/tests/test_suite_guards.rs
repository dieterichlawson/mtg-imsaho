//! Guards on the test suite itself.
//!
//! A test can stop testing anything without ever going red, and its comments
//! can stop being true without anything noticing — neither is compiled, run, or
//! reviewed against the thing it describes. These are the three kinds of rot
//! that had accumulated badly enough to be worth failing the build over.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    // CARGO_MANIFEST_DIR is <repo>/mtg-engine.
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            // Build output, and the agent worktrees Claude Code keeps under
            // `.claude/worktrees/` — each a second copy of the whole tree,
            // which made every "exactly one table" sweep count double.
            if path.file_name().is_some_and(|n| n == "target" || n == ".claude" || n == ".git") {
                continue;
            }
            walk(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Every `.rs` file in the workspace, by file name.
fn source_file_names() -> BTreeSet<String> {
    let mut files = Vec::new();
    walk(&repo_root(), &mut files);
    files
        .iter()
        .filter_map(|p| p.file_name()?.to_str().map(str::to_string))
        .collect()
}

/// Every test file except this one — the guards below quote the patterns they
/// forbid, so scanning themselves would always fail.
fn test_files() -> Vec<PathBuf> {
    let mut files = Vec::new();
    walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests"), &mut files);
    files.retain(|p| p.file_name().is_none_or(|n| n != "test_suite_guards.rs"));
    files.sort();
    files
}

/// The invariant self-tests, which build states the engine never produces
/// on purpose: their subject is that the fuzzing oracle flags exactly the
/// corruption the helpers below refuse to make. The guards that keep
/// ordinary tests from standing in for the engine do not apply to them.
const INVARIANT_SELF_TESTS: &[&str] = &[
    "invariant_checker.rs",
    "invariant_families.rs",
    "invariant_event_window.rs",
    "invariant_legal_offers.rs",
    "invariant_prompt_shapes.rs",
    "invariant_object_shapes.rs",
];

fn is_invariant_self_test(name: &str) -> bool {
    INVARIANT_SELF_TESTS.contains(&name)
}

/// A comment that points at `foo.rs` must point at a file that exists.
///
/// These references used to carry line numbers as well (`engine.rs:4085`), and
/// 19 of the 77 already pointed past the end of the file they named — one of
/// them 3000 lines past it. A line number is stale the moment anyone edits the
/// file above it, so the numbers are gone; the file names are worth keeping,
/// and worth checking.
#[test]
fn every_source_file_a_test_comment_names_exists() {
    let known = source_file_names();
    let re = regex_lite_rs_backtick();
    let mut offenders = Vec::new();

    for path in test_files() {
        let Ok(text) = fs::read_to_string(&path) else { continue };
        for (n, line) in text.lines().enumerate() {
            if !line.trim_start().starts_with("//") {
                continue;
            }
            for name in re(line) {
                if !known.contains(&name) {
                    offenders.push(format!(
                        "{}:{}: names `{name}`, which is not a file in this workspace",
                        path.file_name().unwrap().to_string_lossy(),
                        n + 1
                    ));
                }
            }
        }
    }
    assert!(offenders.is_empty(),
        "{} stale file reference(s) in test comments:\n  {}",
        offenders.len(), offenders.join("\n  "));
}

/// No test may claim it is expected to fail.
///
/// The suite had accumulated 62 comments saying "This test asserts the EXPECTED
/// CORRECT behavior, so it currently fails. It will start passing as soon as
/// Bug X is fixed." Every one of them was passing — the bugs had been fixed and
/// nobody went back to the comment. A reader who believes them mistrusts a
/// green suite, which is worse than having no comment at all.
///
/// A test that genuinely should not pass yet belongs behind `#[ignore]`, where
/// the runner reports it, rather than in prose the runner cannot see.
#[test]
fn no_test_comment_claims_the_test_is_failing() {
    const STALE: &[&str] = &[
        "EXPECTED CORRECT behavior",
        "currently fails",
        "will start passing",
        "this test should fail",
        "expected to fail",
        "expected to FAIL",
        // Present-tense narration of a bug that has since been fixed. A doc
        // saying the test fails, attached to a test that passes, is worse than
        // no doc at all: the next reader believes it.
        "Today it doesn't",
        "the bug fires here",
        "still broken",
        "false positive",
    ];
    let mut offenders = Vec::new();

    for path in test_files() {
        let Ok(text) = fs::read_to_string(&path) else { continue };
        for (n, line) in text.lines().enumerate() {
            if !line.trim_start().starts_with("//") {
                continue;
            }
            let lower = line.to_lowercase();
            for needle in STALE {
                if lower.contains(&needle.to_lowercase()) {
                    offenders.push(format!(
                        "{}:{}: {}",
                        path.file_name().unwrap().to_string_lossy(),
                        n + 1,
                        line.trim()
                    ));
                }
            }
        }
    }
    assert!(offenders.is_empty(),
        "{} comment(s) claim a passing test is failing:\n  {}",
        offenders.len(), offenders.join("\n  "));
}

/// Pull `` `foo.rs` `` references out of a comment line. Backticks only: an
/// unquoted `.rs` in prose is usually part of a path being described rather
/// than a reference to a file in this tree.
fn regex_lite_rs_backtick() -> impl Fn(&str) -> Vec<String> {
    |line: &str| {
        let mut out = Vec::new();
        let bytes: Vec<char> = line.chars().collect();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] != '`' {
                i += 1;
                continue;
            }
            let Some(end) = bytes[i + 1..].iter().position(|c| *c == '`') else { break };
            let inner: String = bytes[i + 1..i + 1 + end].iter().collect();
            i += end + 2;
            if !inner.ends_with(".rs") {
                continue;
            }
            // `audits/AUDIT_BUGS.md)` style paths are handled by the .rs check;
            // take the last path segment as the file name.
            let name = inner.rsplit('/').next().unwrap_or(&inner).to_string();
            if name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.') {
                out.push(name);
            }
        }
        out
    }
}

// ── Tests that call a card hook the card does not implement ──────────

/// The set of `fn on_*` / `fn resolve_*` methods each card overrides, by card
/// name, read out of `src/cards/`.
fn card_overrides() -> std::collections::BTreeMap<String, BTreeSet<String>> {
    let mut out = std::collections::BTreeMap::new();
    let mut files = Vec::new();
    walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src/cards"), &mut files);
    for path in files {
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let Some(name) = text
            .split_once("name: \"")
            .and_then(|(_, rest)| rest.split_once('"'))
            .map(|(n, _)| n.to_string())
        else { continue };
        let hooks: BTreeSet<String> = text
            .lines()
            .filter_map(|l| {
                let t = l.trim();
                let rest = t.strip_prefix("fn ")?;
                let hook = rest.split('(').next()?;
                (hook.starts_with("on_") || hook.starts_with("resolve_"))
                    .then(|| hook.to_string())
            })
            .collect();
        out.insert(name, hooks);
    }
    out
}

/// Calls that reach a hook the card leaves at its default, but where the
/// default is the point of the test. Each entry is (test file, hook).
const DEFAULT_IS_THE_POINT: &[(&str, &str)] = &[
    // CR 602.2a: the default `on_activate_ability` pushes the ability onto the
    // stack. These tests exist to check a card has NOT overridden it to apply
    // its effect at activation time.
    ("activated_no_stack.rs", "on_activate_ability"),
];

/// A test that calls `behavior.on_x(...)` for a card that never overrides
/// `on_x` is calling the trait default. For most hooks the default does
/// nothing at all, so the test's "and then nothing happened" holds no matter
/// what the card does — it would pass with the card's real behaviour deleted.
///
/// Four such tests were found by hand: one called `on_activate_ability` when
/// the ability lived in `resolve_activated_ability`, one called a damage hook
/// that had become a `replace_event` replacement, and two asserted an ability
/// had not fired yet on cards that never implemented that hook.
#[test]
fn no_test_calls_a_card_hook_the_card_leaves_at_its_default() {
    let overrides = card_overrides();
    let mut offenders = Vec::new();

    for path in test_files() {
        let file = path.file_name().unwrap().to_string_lossy().to_string();
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let lines: Vec<&str> = text.lines().collect();

        for (start, end) in fn_spans(&lines) {
            let body = &lines[start..end];
            let blob = body.join("\n");
            let named = named_objects(&blob);
            let behaviors = behavior_bindings(&blob);

            for (offset, line) in body.iter().enumerate() {
                for (var, hook) in hook_calls(line) {
                    let Some(obj) = behaviors.get(&var) else { continue };
                    let Some(card) = named.get(obj) else { continue };
                    let Some(implemented) = overrides.get(card) else { continue };
                    if implemented.contains(&hook) {
                        continue;
                    }
                    if DEFAULT_IS_THE_POINT.iter().any(|(f, h)| *f == file && *h == hook) {
                        continue;
                    }
                    // The default `on_activate_ability` puts the ability on the
                    // stack (CR 602.2a). A test that then resolves the stack has
                    // driven the ability the way the engine does, so the card not
                    // overriding the hook is correct rather than suspicious.
                    if hook == "on_activate_ability" && blob.contains("resolve_top_of_stack") {
                        continue;
                    }
                    offenders.push(format!(
                        "{file}:{}: calls `{card}`'s {hook}(), which {card} does not implement — \
                         this exercises the trait default, not the card",
                        start + offset + 1
                    ));
                }
            }
        }
    }
    assert!(offenders.is_empty(),
        "{} test(s) call a hook the card leaves at its default:\n  {}",
        offenders.len(), offenders.join("\n  "));
}

/// Byte ranges of each `fn ...` item in a file, as (first line, one past last).
fn fn_spans(lines: &[&str]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].trim_start().starts_with("fn ") {
            let start = i;
            let mut depth = 0i32;
            let mut started = false;
            while i < lines.len() {
                depth += i32::try_from(lines[i].matches('{').count()).unwrap_or(0)
                    - i32::try_from(lines[i].matches('}').count()).unwrap_or(0);
                if lines[i].contains('{') {
                    started = true;
                }
                i += 1;
                if started && depth <= 0 {
                    break;
                }
            }
            out.push((start, i));
        } else {
            i += 1;
        }
    }
    out
}

/// `let <var> = named_permanent(.., "<Card>", ..)` bindings in a function body.
fn named_objects(blob: &str) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    for line in blob.lines() {
        let t = line.trim();
        let Some(rest) = t.strip_prefix("let ") else { continue };
        let Some((var, rhs)) = rest.split_once(" = ") else { continue };
        if !(rhs.starts_with("named_permanent(")
            || rhs.starts_with("named_permanent(")
            || rhs.starts_with("named_card_in_graveyard("))
        {
            continue;
        }
        if let Some((_, after)) = rhs.split_once('"') {
            if let Some((card, _)) = after.split_once('"') {
                out.insert(var.trim().to_string(), card.to_string());
            }
        }
    }
    out
}

/// `let <var> = registry.get(state.get_object(<obj>).unwrap().card_id)` bindings.
fn behavior_bindings(blob: &str) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    for line in blob.lines() {
        let t = line.trim();
        let Some(rest) = t.strip_prefix("let ") else { continue };
        let Some((var, rhs)) = rest.split_once(" = ") else { continue };
        let Some((_, after)) = rhs.split_once(".get_object(") else { continue };
        let Some((obj, tail)) = after.split_once(')') else { continue };
        if !tail.contains(".card_id") {
            continue;
        }
        out.insert(var.trim().to_string(), obj.trim().to_string());
    }
    out
}

/// `<var>.on_something(` calls on a line, as (var, hook).
fn hook_calls(line: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (idx, _) in line.match_indices('.') {
        let after = &line[idx + 1..];
        let Some(open) = after.find('(') else { continue };
        let hook = &after[..open];
        if !(hook.starts_with("on_") || hook.starts_with("resolve_")) {
            continue;
        }
        if !hook.chars().all(|c| c.is_ascii_lowercase() || c == '_' || c.is_ascii_digit()) {
            continue;
        }
        let before = &line[..idx];
        let var: String = before
            .chars()
            .rev()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if !var.is_empty() {
            out.push((var, hook.to_string()));
        }
    }
    out
}

// ── Tests that assert a card's own data back at itself ───────────────

/// A test whose every assertion reads a `CardData` binding, and which never
/// builds a `GameState`, is restating the card file. `power: Some(1)` in the
/// card, `assert_eq!(data.power, Some(1))` in the test — there is no second
/// source of truth here for it to disagree with, so it can only fail when
/// somebody edits the card, and then it fails without telling them anything
/// the diff did not.
///
/// 64 of these were removed. `card_data_invariants.rs` checks the
/// *relationships* between the fields across all cards instead, and
/// `characteristics_card_sweep.rs` checks that what a card prints is what the
/// accessors report once it is on the battlefield.
#[test]
fn no_test_asserts_a_cards_data_back_at_itself() {
    let mut offenders = Vec::new();

    for path in test_files() {
        let file = path.file_name().unwrap().to_string_lossy().to_string();
        // The invariant files exist to read card data; that is the point.
        if file == "card_data_invariants.rs" || file == "characteristics_card_sweep.rs" {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let lines: Vec<&str> = text.lines().collect();

        for (start, end) in fn_spans(&lines) {
            let body = &lines[start..end];
            let blob = body.join("\n");
            if !lines[start.saturating_sub(4)..start].iter().any(|l| l.contains("#[test]")) {
                continue;
            }
            let asserts: Vec<&&str> = body.iter()
                .filter(|l| l.trim_start().starts_with("assert"))
                .collect();
            if asserts.is_empty() {
                continue;
            }
            // A test that builds a game is testing behaviour, whatever else it reads.
            if ["game_at_step", "GameState::new", "create_object", "named_permanent",
                "move_object", "submit_action"].iter().any(|m| blob.contains(m)) {
                continue;
            }
            let data_vars = card_data_bindings(&blob);
            if data_vars.is_empty() {
                continue;
            }
            if asserts.iter().all(|a| data_vars.iter().any(|v| mentions(a, v))) {
                let name = body[0].trim().trim_start_matches("fn ")
                    .split('(').next().unwrap_or("?").to_string();
                offenders.push(format!("{file}:{}: {name} asserts only card data", start + 1));
            }
        }
    }
    assert!(offenders.is_empty(),
        "{} test(s) restate a card's own data:\n  {}",
        offenders.len(), offenders.join("\n  "));
}

/// `let <var> = ....card_data(..)` / `.back_face_data()` bindings.
fn card_data_bindings(blob: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in blob.lines() {
        let t = line.trim();
        let Some(rest) = t.strip_prefix("let ") else { continue };
        let Some((var, rhs)) = rest.split_once(" = ") else { continue };
        if rhs.contains("card_data(") || rhs.contains("back_face_data()") {
            out.push(var.trim().to_string());
        }
    }
    out
}

/// Whether `line` uses `var` as a whole identifier.
fn mentions(line: &str, var: &str) -> bool {
    let bytes: Vec<char> = line.chars().collect();
    let target: Vec<char> = var.chars().collect();
    bytes.windows(target.len().max(1)).enumerate().any(|(i, w)| {
        w == target.as_slice()
            && bytes.get(i.wrapping_sub(1)).is_none_or(|c| !c.is_alphanumeric() && *c != '_')
            && bytes.get(i + target.len()).is_none_or(|c| !c.is_alphanumeric() && *c != '_')
    })
}

/// A test must not perform a step's or a turn's own bookkeeping by hand.
///
/// Three tests used to end a turn by clearing `until_end_of_turn` themselves —
/// one of them replayed the whole cleanup step inline, under the comment
/// "matching engine.rs cleanup" — and then asserted the result. What they
/// asserted was that their own copy of the rule worked: deleting the engine's
/// cleanup step outright left all three green. Ending the turn for real found a
/// once-per-turn ability that was never re-enabled between turns.
///
/// `common::advance_to_cleanup` / `advance_to_next_turn` run the real steps.
#[test]
fn no_test_ends_the_turn_by_hand() {
    // Fields the engine resets as part of a step or turn transition. A test
    // that writes one is standing in for the engine.
    const ENGINE_BOOKKEEPING: &[&str] = &[
        "until_end_of_turn.clear()",
        "abilities_activated_this_turn.clear()",
        "num_spells_cast_this_turn.clear()",
        "regeneration_shields = 0",
        "damage_marked = 0",
    ];
    // Three games of a card and its two copies are played side by side from
    // one position, and these two make it: what came of making each copy is
    // taken off so that the three begin alike. What is said of the games is
    // that they go on alike, and nothing of the end of a turn.
    const MAKES_A_POSITION: [(&str, &str); 2] = [("rules_in_force_10.rs", "seats"), ("rules_in_force_10.rs", "position")];
    let mut made = BTreeSet::new();
    let mut offenders = Vec::new();
    for path in test_files() {
        let file = path.file_name().unwrap().to_string_lossy().to_string();
        // An invariant self-test writes these fields to build the state the
        // engine would never leave behind, which is the thing it is asking
        // the checker about.
        if is_invariant_self_test(&file) {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let mut inside = "";
        for (n, line) in text.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            if let Some(name) = line.trim_start().strip_prefix("fn ") {
                inside = name.split(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap_or("");
            }
            if let Some(pat) = ENGINE_BOOKKEEPING.iter().find(|p| line.contains(**p)) {
                if let Some(known) = MAKES_A_POSITION.iter().find(|k| **k == (file.as_str(), inside)) {
                    made.insert(*known);
                    continue;
                }
                offenders.push(format!("{file}:{}: {pat}", n + 1));
            }
        }
    }
    assert_eq!(made, BTreeSet::from(MAKES_A_POSITION), "a function named here no longer does what it is named for");
    assert!(offenders.is_empty(),
        "{} test(s) do a step's own bookkeeping instead of running the step \
         (use common::advance_to_cleanup / advance_to_next_turn):\n  {}",
        offenders.len(), offenders.join("\n  "));
}

/// Every source file in the crate, with its path relative to `src/`.
fn crate_sources() -> Vec<(String, String)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    walk(&src, &mut files);
    files.sort();
    files.iter()
        .filter_map(|p| {
            let rel = p.strip_prefix(&src).ok()?.to_string_lossy().replace('\\', "/");
            // The proofs, built only under Kani, set their boards up by
            // writing the fields these guards keep card and engine code off.
            if rel.starts_with("proofs/") {
                return None;
            }
            Some((rel, fs::read_to_string(p).ok()?))
        })
        .collect()
}

/// Nothing outside `damage.rs` marks damage on a permanent.
///
/// `damage.rs`'s own module doc has said so since the pipeline was unified —
/// "Engine and card code must never write `damage_marked` directly: every
/// hand-rolled copy of this logic has historically missed at least one check" —
/// and nothing enforced it. Eleven tests in `inline_damage.rs` each named one
/// card that had missed one: Balefire Dragon skipped protection, Blasphemous
/// Act skipped Unbreathing Horde's replacement, Devil's Play wrote
/// `damage_marked` on a planeswalker instead of removing loyalty.
///
/// A card that writes the field itself gets none of `deal_damage`'s work:
/// combat-damage prevention, protection (CR 702.16e), prevent-and-remove-a-
/// counter (CR 614.1a), damage multipliers, planeswalker loyalty (CR 120.3c),
/// deathtouch, `damaged_by` tracking, lifelink, or the damage event. Setting it
/// to zero is a different act — clearing marked damage at cleanup, on
/// destruction, on a zone change — and stays allowed.
#[test]
fn only_the_damage_pipeline_marks_damage() {
    let mut offenders = Vec::new();
    for (rel, text) in crate_sources() {
        // The fuzz oracle only reads `damage_marked` (its `== 0` comparisons
        // look like assignments to this scan).
        if rel == "damage.rs" || rel.starts_with("invariants/") {
            continue;
        }
        // Unit tests inside a module set up damaged creatures on purpose.
        let test_mod = text.find("#[cfg(test)]").unwrap_or(text.len());
        for (n, line) in text[..test_mod].lines().enumerate() {
            let l = line.trim();
            if l.starts_with("//") {
                continue;
            }
            let writes = l.contains("damage_marked +=")
                || l.contains("damage_marked -=")
                || (l.contains("damage_marked =") && !l.contains("damage_marked = 0"));
            if writes {
                offenders.push(format!("{rel}:{}: {l}", n + 1));
            }
            // The same rule for a player's life. `damage_marked` only catches
            // damage to a creature; Curse of the Pierced Heart wrote a life
            // total by hand and pushed its own NonCombatDamageDealt beside it,
            // so the common case of the card skipped the pipeline entirely.
            // Life *loss* and life *gain* are not damage and are fine; a
            // hand-written life change next to a damage event is not.
            let damage_by_hand = window(&text[..test_mod], n, 8)
                .contains("NonCombatDamageDealt")
                && (l.contains(".life = ") || l.contains(".life -=") || l.contains(".life +="));
            if damage_by_hand {
                offenders.push(format!("{rel}:{}: {l}", n + 1));
            }
        }
    }
    assert!(offenders.is_empty(),
        "damage must go through `damage::deal_damage`, which applies protection, \
         prevention, multipliers, loyalty removal, deathtouch and lifelink; \
         writing `damage_marked` gets none of it:\n  {}",
        offenders.join("\n  "));
}

/// A rules decision about what an object is *called* goes through `name_of`.
///
/// `GameObject::name` is a display cache — `state.rs` says so where it defines
/// `name_of`: "obj.name is only authoritative for tokens, which have no
/// registry face; for a real card it is a display cache that goes stale
/// (CR 712.6a: a DFC outside the battlefield has its front face's name)."
///
/// Two places compared it anyway, and both were name-matching rules: Sever the
/// Bloodline's "all other creatures with the same name" and the
/// `SameNameAsSource` target filter Evil Twin's granted ability uses. They
/// agreed with `name_of` only because `apply_transform` happens to mirror the
/// back face's name into the field for every DFC that declares one.
///
/// Reading the field for a log line stays fine; comparing two of them is the
/// rules question, and `name_of` is the answer.
#[test]
fn a_rules_decision_about_a_name_goes_through_name_of() {
    let mut offenders = Vec::new();
    for (rel, text) in crate_sources() {
        // `state.rs` defines `name_of` and the field it caches. `funding.rs`
        // compares the names of mana *groups* in a funding request, which are
        // not game objects at all.
        if rel == "state.rs" || rel == "funding.rs" {
            continue;
        }
        // The fuzz oracle's object check is what audits the cache against
        // `name_of`, and the transition check that the cache is stable; both
        // have to read the cache to do so.
        if rel == "invariants/objects.rs" || rel == "invariants/transition.rs" {
            continue;
        }
        let test_mod = text.find("#[cfg(test)]").unwrap_or(text.len());
        for (n, line) in text[..test_mod].lines().enumerate() {
            let l = line.trim();
            if l.starts_with("//") {
                continue;
            }
            if l.contains(".name ==") || l.contains(".name !=") {
                offenders.push(format!("{rel}:{}: {l}", n + 1));
            }
        }
    }
    assert!(offenders.is_empty(),
        "a name comparison is a rules decision and reads the active face \
         through `GameState::name_of`, not the `name` display cache:\n  {}",
        offenders.join("\n  "));
}

/// Nothing outside `state.rs` untaps a permanent by writing the field.
///
/// CR 701.26b is an action, and `GameState::untap` is where it happens: it
/// clears the flag and emits `Untapped`. Six cards wrote `tapped = false`
/// themselves — Traitorous Blood, Spidery Grasp, Village Bell-Ringer,
/// Grimgrin, Civilized Scholar (twice) and Galvanic Juggernaut — and the
/// event was emitted by the untap step alone. Nothing in this pool watches
/// for an untap yet, so nothing was visibly broken; the first card that does
/// would have seen one untap in seven.
///
/// Setting the flag to `true` is a different act and stays allowed: a
/// permanent entering tapped was never untapped (CR 614.1d), and tapping is
/// its own action with its own event.
#[test]
fn only_the_untap_helper_untaps_a_permanent() {
    let mut offenders = Vec::new();
    for (rel, text) in crate_sources() {
        // `state.rs` implements `untap`, and resets the flag on a permanent
        // leaving the battlefield — where CR 400.7 makes it a new object
        // rather than anything untapping it.
        if rel == "state.rs" {
            continue;
        }
        let test_mod = text.find("#[cfg(test)]").unwrap_or(text.len());
        for (n, line) in text[..test_mod].lines().enumerate() {
            let l = line.trim();
            if l.starts_with("//") {
                continue;
            }
            if l.contains("tapped = false") {
                offenders.push(format!("{rel}:{}: {l}", n + 1));
            }
        }
    }
    assert!(offenders.is_empty(),
        "an untap goes through `GameState::untap`, which emits `Untapped` \
         (CR 701.26b); writing `tapped = false` emits nothing:\n  {}",
        offenders.join("\n  "));
}

/// Nothing outside `state.rs` adds a card to a library's order or takes one
/// out of it.
///
/// A library is the one zone with an order, and that order lives in
/// `PlayerState::library_order` beside the objects themselves. Every other
/// zone is derived from `state.objects` and so cannot disagree with itself;
/// this one is two halves that a caller has to keep in step. Both halves now
/// live in `state.rs`: `put_into_library` does the zone change and the
/// position together — and makes the position an argument the caller has to
/// name, rather than whichever of `insert(0, ..)` or `push(..)` came to hand —
/// while `move_object` takes a card out of the order as it leaves the library,
/// where it cannot be forgotten. A card listed in a library it is not in is a
/// card that can be drawn and isn't.
#[test]
fn only_the_library_helper_puts_a_card_into_a_library() {
    let mut offenders = Vec::new();
    for (rel, text) in crate_sources() {
        // `state.rs` implements `put_into_library`. Nothing else adds.
        // `invariants.rs` audits the order against the zone — it takes
        // `&GameState` and cannot edit anything; its violation messages
        // name `library_order` on lines that also push onto its own list.
        if rel == "state.rs" || rel.starts_with("invariants/") {
            continue;
        }
        let test_mod = text.find("#[cfg(test)]").unwrap_or(text.len());
        for (n, line) in text[..test_mod].lines().enumerate() {
            let l = line.trim();
            if l.starts_with("//") || !l.contains("library_order") {
                continue;
            }
            // `shuffle` reorders and adds nothing, so it is allowed.
            // Everything else that edits the order is not: Mulch and Forbidden
            // Alchemy each used to `drain` the cards they revealed out of the
            // order while leaving their zone as `Library`, so for the length of
            // the resolution — and, for Forbidden Alchemy, for as long as its
            // prompt stayed open — the library's two halves disagreed about
            // what was in it. Looking at cards moves nothing (CR 701.20b);
            // `move_object` takes each out of the order when it actually
            // leaves.
            if l.contains(".insert(") || l.contains(".push(") || l.contains(".extend(")
                || l.contains(".retain(") || l.contains(".drain(")
            {
                offenders.push(format!("{rel}:{}: {l}", n + 1));
            }
        }
    }
    assert!(offenders.is_empty(),
        "a card entering a library goes through `GameState::put_into_library`, \
         which does the zone change and the position together (CR 401.2), and \
         one leaving it is taken out of the order by `move_object`; editing \
         `library_order` at the call site leaves the two halves free to \
         disagree:\n  {}",
        offenders.join("\n  "));
}

/// A permanent becoming tapped goes through `GameState::tap`, and one that
/// arrives tapped through `GameState::arrives_tapped`.
///
/// The mirror of the untap guard above, and the same reason: a bare
/// `tapped = true` emits nothing, so `Tapped` was pushed at two of the sixteen
/// places that tapped something — attacking and paying a `{T}` cost — and the
/// other fourteen were silent. It also loses CR 701.26a: only an untapped
/// permanent can be tapped, so tapping one that is already tapped is not an
/// event, and the two sites that did emit sent one anyway.
///
/// The split between the two helpers is a rules distinction, not a style one.
/// "Create a 2/2 Wolf that's tapped and attacking", "put it onto the
/// battlefield tapped", and every enters-tapped replacement (CR 614.1d)
/// describe how a permanent *arrives*; nothing tapped it, and nothing watching
/// for a permanent becoming tapped should see it.
#[test]
fn only_the_tap_helpers_tap_a_permanent() {
    let mut offenders = Vec::new();
    for (rel, text) in crate_sources() {
        // `state.rs` implements both helpers.
        if rel == "state.rs" {
            continue;
        }
        let test_mod = text.find("#[cfg(test)]").unwrap_or(text.len());
        for (n, line) in text[..test_mod].lines().enumerate() {
            let l = line.trim();
            if l.starts_with("//") || !l.contains("tapped = true") {
                continue;
            }
            // `e.tapped = true` in `cards/helpers.rs` writes the *entering
            // event* an enters-tapped replacement returns (CR 614.1d), not a
            // permanent. Nothing has entered yet; there is no object to tap.
            if l == "e.tapped = true;" || l.contains("entering.tapped") {
                continue;
            }
            offenders.push(format!("{rel}:{}: {l}", n + 1));
        }
    }
    assert!(offenders.is_empty(),
        "a permanent becoming tapped goes through `GameState::tap`, which \
         emits `Tapped` and applies CR 701.26a; one that arrives tapped goes \
         through `GameState::arrives_tapped`, which deliberately emits \
         nothing:\n  {}",
        offenders.join("\n  "));
}

/// No card writes a token count into a log line.
///
/// A card knows the number printed on it; it does not know how many tokens
/// entered, because a doubler (Parallel Lives, CR 614.1a) changes that after
/// the card has spoken. Seventeen cards claimed the printed number — "Army of
/// the Damned created 13 tapped Zombie tokens" while 26 entered — and #92
/// corrected two of them by hand, which is why the other fifteen were still
/// wrong (issue #329).
///
/// The count belongs to `create_tokens_with_subtypes`, which counts what it
/// made. A card may still say what only it knows (that its tokens arrive
/// tapped, or attacking); it may not say how many there are. Oracle text and
/// ability descriptions are the card quoting itself and are left alone — this
/// looks only at what a card writes into the game log.
#[test]
fn no_card_writes_a_token_count_into_a_log_line() {
    const WORDS: [&str; 13] = ["one", "two", "three", "four", "five", "six",
        "seven", "eight", "nine", "ten", "eleven", "twelve", "thirteen"];
    let mut offenders = Vec::new();
    for (rel, text) in crate_sources() {
        if !rel.starts_with("cards/") {
            continue;
        }
        let body = &text[..text.find("#[cfg(test)]").unwrap_or(text.len())];
        let mut rest = body;
        while let Some(at) = rest.find(".log(") {
            let call = &rest[at..];
            // A log call is one statement; none of them contains a `;`.
            let call = &call[..call.find(';').map_or(call.len(), |e| e + 1)];
            rest = &rest[at + 5..];
            let quoted: String = call.split('"').skip(1).step_by(2)
                .collect::<Vec<_>>().join(" ");
            if !quoted.to_lowercase().contains("token") {
                continue;
            }
            let counts = quoted.split_whitespace().any(|w| {
                let w = w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
                w.parse::<u32>().is_ok() || WORDS.contains(&w.as_str())
            });
            if counts {
                offenders.push(format!("{rel}: {}", call.split_whitespace()
                    .collect::<Vec<_>>().join(" ")));
            }
        }
    }
    assert!(offenders.is_empty(),
        "the number of tokens that entered is counted by \
         `create_tokens_with_subtypes`, which knows it; a card knows only the \
         number printed on it, and a doubler makes those differ:\n  {}",
        offenders.join("\n  "));
}

/// Nothing outside the loyalty-cost machinery takes loyalty counters off a
/// planeswalker.
///
/// CR 120.3c: damage dealt to a planeswalker removes that many loyalty
/// counters. That is `deal_damage`'s job — Stensia Bloodhall used to decrement
/// loyalty itself and so skipped the protection and prevention checks that a
/// planeswalker is entitled to like anything else.
#[test]
fn only_the_damage_pipeline_removes_loyalty_for_damage() {
    let mut offenders = Vec::new();
    for (rel, text) in crate_sources() {
        // `damage.rs` implements CR 120.3c; `cards/mod.rs` and the planeswalker
        // cards pay and add loyalty as an activation cost (CR 606.3).
        if rel == "damage.rs" {
            continue;
        }
        let test_mod = text.find("#[cfg(test)]").unwrap_or(text.len());
        for (n, line) in text[..test_mod].lines().enumerate() {
            let l = line.trim();
            if l.starts_with("//") || !l.contains("CounterType::Loyalty") {
                continue;
            }
            if l.contains("remove_counters") && !l.contains("cost") {
                offenders.push(format!("{rel}:{}: {l}", n + 1));
            }
        }
    }
    assert!(offenders.is_empty(),
        "damage to a planeswalker removes loyalty through `damage::deal_damage` \
         (CR 120.3c), so that protection and prevention still apply:\n  {}",
        offenders.join("\n  "));
}

/// No card cleans up after its own resolution.
///
/// `GameState::resolving_spell` has documented the rule for as long as it has
/// existed — "the ENGINE owns moving a resolved spell off the stack ... card
/// code must never call `move_spell_after_resolve` from a pending-effect
/// handler" — and sixteen call sites in `src/cards/` did it anyway.
///
/// Every one was redundant: `stack::resolve_spell` moves a spell that is still
/// on the stack when `on_resolve` returns, and
/// `engine::finish_spell_resolution_if_idle` moves it once a suspended choice
/// chain completes. Redundant is the good case. The bad case is CR 608.2n —
/// reaching the graveyard is the *final* step of resolution, so a card that
/// moves itself and then presents another choice has left the stack
/// mid-resolution, which is the Divine Reckoning bug `spell_cleanup.rs` was
/// written for.
///
/// A counterspell disposing of the spell it countered is a different act and
/// has its own entry point, `move_countered_spell` (CR 701.6a).
#[test]
fn no_card_moves_a_spell_off_the_stack_itself() {
    let mut offenders = Vec::new();
    for (rel, text) in crate_sources() {
        if !rel.starts_with("cards/") {
            continue;
        }
        for (n, line) in text.lines().enumerate() {
            let l = line.trim();
            if l.starts_with("//") || l.starts_with("///") {
                continue;
            }
            if l.contains("move_spell_after_resolve") {
                offenders.push(format!("{rel}:{}: {l}", n + 1));
            }
        }
    }
    assert!(offenders.is_empty(),
        "a resolving spell's trip to the graveyard is the engine's, not the \
         card's (CR 608.2n); to dispose of a *countered* spell use \
         `move_countered_spell`:\n  {}",
        offenders.join("\n  "));
}

/// No test builds a `CombatState` by hand.
///
/// Thirty-one sites across sixteen files did, in three different shapes, and
/// every one of them left `blocked_attackers` empty — a state the engine
/// never produces, because `declare_blockers` records blocked-ness and
/// CR 509.1h makes it permanent for the combat. One of them went further and
/// keyed `blocker_assignments` by the *blocker*, so the engine saw an
/// unblocked attacker and two creatures that were never in combat together;
/// the test's "neither took damage" was true with the effect under test
/// deleted.
///
/// `common::declare_combat` (and `attacks_unblocked` / `attacks_blocked_by`)
/// build what the engine builds.
#[test]
fn no_test_assembles_combat_state_by_hand() {
    let mut offenders = Vec::new();
    for path in test_files() {
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        // `common/mod.rs` is where the helper that builds it lives, and the
        // invariant self-tests build deliberately malformed combat states.
        if name == "mod.rs" || is_invariant_self_test(&name) {
            continue;
        }
        for (n, line) in text.lines().enumerate() {
            let l = line.trim();
            if l.starts_with("//") {
                continue;
            }
            let builds = l.contains("CombatState")
                || l.contains(".attackers.insert(")
                || l.contains(".blocker_assignments.insert(");
            if builds {
                offenders.push(format!("{name}:{}: {l}", n + 1));
            }
        }
    }
    assert!(offenders.is_empty(),
        "set combat up with `declare_combat` / `attacks_unblocked` / \
         `attacks_blocked_by`, which record blocked-ness the way the engine \
         does (CR 509.1h):\n  {}",
        offenders.join("\n  "));
}

/// Pull the `//! - Card Name` bullets out of a module doc, ignoring the
/// wrapped continuation lines that a long bullet produces.
fn module_doc_cards(text: &str) -> Vec<String> {
    let mut cards = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("//! - ") else {
            if line.starts_with("//!") || line.trim().is_empty() {
                continue;
            }
            break; // past the module doc
        };
        // Wrapped continuation lines are `//!   ...`, so they never match the
        // `//! - ` prefix and are already excluded.
        cards.push(rest.trim().to_string());
    }
    cards
}

/// A `cards_*.rs` module doc lists the cards it covers, and that list is the
/// index for anyone looking for a card's acceptance tests. Nothing checked it,
/// and it had drifted three ways at once: `cards_vanilla_and_keywords.rs`
/// claimed twelve cards its body never mentions, `cards_complex_creatures.rs`
/// carried a `── Creepy Doll ──` header with no tests under it, and nineteen
/// cards were claimed by two or three files apiece.
#[test]
fn a_cards_file_covers_exactly_the_cards_its_module_doc_lists() {
    let mut problems = Vec::new();
    for path in test_files() {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if !name.starts_with("cards_") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let listed = module_doc_cards(&text);
        let body = text.split("\nmod common;").nth(1).unwrap_or(&text);

        for card in &listed {
            if !body.contains(card.as_str()) {
                problems.push(format!("{name}: lists {card:?}, which the file never mentions"));
            }
        }
        // The stated count has to be the real one.
        if let Some(start) = text.find("Cards covered (") {
            let n: usize = text[start + 15..].split(')').next().unwrap_or("")
                .parse().unwrap_or(usize::MAX);
            if n != listed.len() {
                problems.push(format!(
                    "{name}: says \"Cards covered ({n})\" but lists {}", listed.len()));
            }
        }
        // A section header with no test under it is a claim with nothing behind it.
        let mut sections: Vec<(&str, usize)> = Vec::new();
        for (i, line) in text.lines().enumerate() {
            if let Some(rest) = line.strip_prefix("// ── ") {
                sections.push((rest.trim_end_matches(['─', ' ']), i));
            }
        }
        let lines: Vec<&str> = text.lines().collect();
        for (idx, &(title, at)) in sections.iter().enumerate() {
            let end = sections.get(idx + 1).map_or(lines.len(), |&(_, n)| n);
            if !lines[at..end].iter().any(|l| l.trim() == "#[test]") {
                problems.push(format!("{name}: section \"{title}\" has no tests under it"));
            }
        }
    }
    assert!(problems.is_empty(),
        "a cards_*.rs module doc is the index for its cards; keep it true:\n  {}",
        problems.join("\n  "));
}

/// `docs/TESTING.md` says where a test goes. It can only do that if it names
/// the files — and it had fallen 32 rule-files behind, while still pointing at
/// three (`audit_bugs.rs`, `tier15_cards.rs`, `state.rs`) that no longer exist.
///
/// `cards_*.rs` files are exempt in both directions: the doc describes them as
/// a class, and each one's own module doc lists its cards.
#[test]
fn the_testing_guide_names_every_rule_test_file() {
    let doc_path = repo_root().join("docs/TESTING.md");
    let doc = fs::read_to_string(&doc_path).expect("docs/TESTING.md exists");

    // Only the tables and the guard list are the map. The opening paragraph
    // names files that were deliberately renamed away, and saying so is the
    // point of that paragraph.
    let mapped: String = doc.lines()
        .filter(|l| l.starts_with('|') || l.starts_with("- `"))
        .collect::<Vec<_>>()
        .join("\n");
    let named: BTreeSet<String> = mapped.match_indices('`')
        .filter_map(|(i, _)| {
            let rest = &mapped[i + 1..];
            let end = rest.find('`')?;
            let word = &rest[..end];
            word.ends_with(".rs").then(|| word.split("::").next().unwrap().to_string())
        })
        .collect();

    // `test_files()` skips this file; the guide names it, and should.
    let mut on_disk: BTreeSet<String> = test_files().iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
        .filter(|n| n != "mod.rs")
        .collect();
    on_disk.insert("test_suite_guards.rs".into());

    let missing: Vec<&String> = on_disk.difference(&named).collect();
    // A guard bullet may name the `src/` file whose invariant it protects.
    let sources = source_file_names();
    let stale: Vec<&String> = named.difference(&on_disk)
        .filter(|n| !sources.contains(n.as_str()))
        .collect();

    assert!(missing.is_empty() && stale.is_empty(),
        "docs/TESTING.md is the map of this suite.\n  \
         not in the guide: {missing:?}\n  \
         named but gone:  {stale:?}");
}

/// No card decides "is this a creature" by looking at `obj.power`.
///
/// `GameState::is_creature` is the accessor, and it is
/// `has_card_type(Creature) || obj.power.is_some()` — card types *plus* the
/// object-level P/T sentinel that tokens and `*/*` creatures carry. Sixty-six
/// sites across fifty-two ISD cards inlined one half or the other, and two
/// open-coded the whole union by hand.
///
/// Today the two agree everywhere the card pool can reach: verified by probe
/// that a registry creature, a token, a creature card in hand or graveyard,
/// and a DFC front face all set `obj.power`, and that nothing in the pool
/// grants the Creature type to something without P/T. The one case where they
/// diverge is exactly that — a permanent animated by an effect, which reads
/// `power: None` and `is_creature: true`. So this guard is about the trap, not
/// a live bug: the first animation card added to the pool would otherwise be
/// invisible to every one of those sites at once.
#[test]
fn no_card_uses_obj_power_as_a_creature_test() {
    let mut offenders = Vec::new();
    for (rel, text) in crate_sources() {
        if !rel.starts_with("cards/") {
            continue;
        }
        let test_mod = text.find("#[cfg(test)]").unwrap_or(text.len());
        for (n, line) in text[..test_mod].lines().enumerate() {
            let l = line.trim();
            if l.starts_with("//") {
                continue;
            }
            if l.contains(".power.is_some()") || l.contains(".power.is_none()") {
                offenders.push(format!("{rel}:{}: {l}", n + 1));
            }
        }
    }
    assert!(offenders.is_empty(),
        "ask `state.is_creature(id, registry)`; `obj.power` alone misses a \
         permanent that is a creature by type grant:\n  {}",
        offenders.join("\n  "));
}

/// An activated ability's effect belongs in `resolve_activated_ability`.
///
/// CR 602.2a: "The player announces that they are activating the ability. ...
/// That ability is created on the stack as an object that's not a card." The
/// effect happens later, when it resolves. `CardBehavior` used
/// to have an `on_activate_ability` hook whose *default body was that stack
/// push*, so overriding it to do the effect deleted the push: 46 of the set's
/// 53 activated abilities did, and Ghost Quarter destroyed a land the instant
/// it was activated, Elder of Laurels counted creatures at announcement rather
/// than at resolution, and no opponent ever got the priority CR 117.4 owes
/// them.
///
/// The hook is gone. `engine::actions::abilities::put_ability_on_stack` owns
/// the push, and cards get `pay_activation_cost` for a cost the
/// `ActivatedAbilityDef` cannot express (Moorland Haunt exiling a creature card
/// from a graveyard, Blazing Torch sacrificing the Equipment attached to the
/// creature the ability was activated on — CR 601.2h). This guard keeps the
/// name from coming back, in cards or in tests that would drive it.
#[test]
fn no_card_or_test_names_the_removed_activation_hook() {
    let mut offenders = Vec::new();
    for (rel, text) in crate_sources() {
        for (n, line) in text.lines().enumerate() {
            let l = line.trim();
            if l.starts_with("//") || l.starts_with("///") {
                continue;
            }
            if l.contains("on_activate_ability") {
                offenders.push(format!("src/{rel}:{}", n + 1));
            }
        }
    }
    for path in test_files() {
        let Ok(text) = fs::read_to_string(&path) else { continue };
        if path.file_name().is_some_and(|f| f == "test_suite_guards.rs") {
            continue;
        }
        for (n, line) in text.lines().enumerate() {
            let l = line.trim();
            if l.starts_with("//") || l.starts_with("///") {
                continue;
            }
            if l.contains("on_activate_ability") {
                offenders.push(format!("{}:{}", path.display(), n + 1));
            }
        }
    }
    assert!(offenders.is_empty(),
        "`on_activate_ability` is gone: the engine puts an activated ability on \
         the stack (CR 602.2a), a card's effect goes in \
         `resolve_activated_ability`, and a cost the `ActivatedAbilityDef` \
         cannot express goes in `pay_activation_cost`. Tests drive both halves \
         with `common::activate_via_hooks`:\n  {}",
        offenders.join("\n  "));
}

/// Nothing outside the engine puts an ability on the stack.
///
/// `push_ability` needs `behavior_card_id`, which is not always the activated
/// object's own card: Skeletal Grimace grants "{B}: Regenerate this creature"
/// to what it enchants, and Blazing Torch grants its damage ability to what it
/// equips. Only `activate_ability` has done the native → copy-grantor →
/// attached-permanent walk that resolves it, so only it may push.
#[test]
fn only_the_engine_puts_an_ability_on_the_stack() {
    let mut offenders = Vec::new();
    for (rel, text) in crate_sources() {
        if rel == "cards/mod.rs" || rel == "engine/actions/abilities.rs" {
            continue;
        }
        for (n, line) in text.lines().enumerate() {
            let l = line.trim();
            if l.starts_with("//") || l.starts_with("///") {
                continue;
            }
            // Constructing one, not matching on one: `stack.push(` on the
            // same line, or `push_ability` by name.
            let constructs = l.contains("push_ability")
                || (l.contains("StackEntry::Ability") && l.contains(".push("));
            if constructs {
                offenders.push(format!("{rel}:{}: {l}", n + 1));
            }
        }
    }
    assert!(offenders.is_empty(),
        "putting an activated ability on the stack is \
         `engine::actions::abilities::put_ability_on_stack`'s job — it is the \
         only caller that knows which card's behavior contributes the \
         ability:\n  {}",
        offenders.join("\n  "));
}

/// A card that enumerates a graveyard asks whether each object is a *card*.
///
/// CR 108.2b: a token is not a card. It stays in a graveyard until the next
/// state-based-action check (CR 704.5d), so a count or a choice list taken
/// mid-resolution can see one — and "exile a card from their graveyard",
/// "return target creature card", "for each creature card in your graveyard"
/// must not. Nine cards counted tokens before this was swept; Graveyard Shovel
/// offered one as a choice, and Back from the Brink's guard was defeated by
/// `&&` binding tighter than `||`.
///
/// `state.is_card(id)` is the question. This scans card files for a graveyard
/// filter that never asks it.
#[test]
fn a_card_enumerating_a_graveyard_excludes_tokens() {
    let mut offenders = Vec::new();
    for (rel, text) in crate_sources() {
        if !rel.starts_with("cards/") {
            continue;
        }
        for (n, line) in text.lines().enumerate() {
            let l = line.trim();
            if l.starts_with("//") || l.starts_with("///") {
                continue;
            }
            if !l.contains("Zone::Graveyard") {
                continue;
            }
            // A filter over many objects, rather than a check on one known
            // object ("am *I* in a graveyard?", "is my target still there?").
            let enumerates = l.contains(".filter(") || l.contains(".any(")
                || l.contains("objects_in_zone(Zone::Graveyard");
            if !enumerates {
                continue;
            }
            // The guard may be on this line or anywhere in the closure below.
            let window: String = text.lines().skip(n).take(12).collect::<Vec<_>>().join(" ");
            if !window.contains("is_card") {
                offenders.push(format!("{rel}:{}: {l}", n + 1));
            }
        }
    }
    assert!(offenders.is_empty(),
        "CR 108.2b: a token in a graveyard is not a card, so a card enumerating \
         a graveyard for \"cards\" must ask `state.is_card(id)`:\n  {}",
        offenders.join("\n  "));
}

/// A card never deals *combat* damage.
///
/// CR 510.1: combat damage is assigned and dealt by the combat damage step.
/// A card's own effect — "this creature deals 2 damage to any target",
/// "deals 3 damage to target creature" — is never combat damage, however much
/// the source is a creature, and the difference is not cosmetic: it decides
/// whether `CombatDamageDealt` or `NonCombatDamageDealt` is emitted, and so
/// whether every "whenever ~ deals combat damage" trigger in the set fires.
///
/// Six card files deal damage today and all six pass `NonCombat`. Skirsdag
/// Cultist's audit found that flipping one of them to `Combat` failed no test,
/// which is what this is for.
#[test]
fn a_card_never_deals_combat_damage() {
    let mut offenders = Vec::new();
    for (rel, text) in crate_sources() {
        if !rel.starts_with("cards/") {
            continue;
        }
        for (n, line) in text.lines().enumerate() {
            let l = line.trim();
            if l.starts_with("//") {
                continue;
            }
            if l.contains("DamageKind::Combat") {
                offenders.push(format!("{rel}:{}: {l}", n + 1));
            }
        }
    }
    assert!(offenders.is_empty(),
        "CR 510.1: combat damage is the combat damage step's, and a card's own \
         effect is never combat damage — passing `DamageKind::Combat` emits \
         `CombatDamageDealt` and fires every combat-damage trigger in the \
         set:\n  {}",
        offenders.join("\n  "));
}

/// A card reaches randomness through `cards::helpers`, not `rand` directly.
///
/// "At random" and "flip a coin" (CR 705) mean the same on every card, and
/// seven cards each had their own `rand::thread_rng()` — five writing "shuffle
/// my candidate vector, then take N", one `.choose()`, one `gen_bool(0.5)`.
/// Same rules, seven copies, and seven places that would each need a seed
/// threaded through them. `choose_at_random` and `flip_coin` are the two
/// shapes; this keeps them the only two.
#[test]
fn a_card_gets_its_randomness_from_the_helpers() {
    let mut offenders = Vec::new();
    for (rel, text) in crate_sources() {
        if !rel.starts_with("cards/") || rel.ends_with("helpers.rs") {
            continue;
        }
        for (n, line) in text.lines().enumerate() {
            let l = line.trim();
            if l.starts_with("//") {
                continue;
            }
            // `rand::` alone also matches "Griselb*rand::*", so this asks for
            // the ways the crate is actually reached.
            if l.contains("rand::thread_rng") || l.contains("rand::Rng")
                || l.contains("rand::seq") || l.contains("SliceRandom")
            {
                offenders.push(format!("{rel}:{}: {l}", n + 1));
            }
        }
    }
    assert!(offenders.is_empty(),
        "\"at random\" and \"flip a coin\" (CR 705.2) are \
         `cards::helpers::choose_at_random` and `cards::helpers::flip_coin`, \
         so there is one place to seed:\n  {}",
        offenders.join("\n  "));
}

/// A card shuffles a library through `helpers::shuffle_library`.
///
/// CR 701.24 is one rule, and it has one home. Three cards reached past it to
/// `state.get_player_mut(p).library_order.shuffle(&mut rand::thread_rng())` —
/// Memory's Journey, Mirror-Mad Phantasm and Bitterheart Witch — which is the
/// same two lines written four times, in four places free to disagree about
/// which player's library is being shuffled. It also puts every card in the way
/// of seeding the RNG later: one call site can take a seed from the game state,
/// four cannot.
///
/// `engine/actions/mulligan.rs` is not a card and shuffles as part of the
/// opening procedure (CR 103.3), so this scans card files only.
#[test]
fn a_card_shuffles_a_library_through_the_helper() {
    let mut offenders = Vec::new();
    for (rel, text) in crate_sources() {
        if !rel.starts_with("cards/") || rel.ends_with("helpers.rs") {
            continue;
        }
        for (n, line) in text.lines().enumerate() {
            let l = line.trim();
            if l.starts_with("//") {
                continue;
            }
            if l.contains("library_order.shuffle") {
                offenders.push(format!("{rel}:{}: {l}", n + 1));
            }
        }
    }
    assert!(offenders.is_empty(),
        "CR 701.24: shuffling a library is `cards::helpers::shuffle_library`, \
         so there is one place to seed and one answer to \"whose library\":\n  {}",
        offenders.join("\n  "));
}

/// A double-faced card does not restate its back face's P/T.
///
/// CR 712.6d: a transformed permanent has its back face's characteristics, P/T
/// included. That is `back_face_data`'s job, and `effective_power` reads the
/// active face — so a `dynamic_pt` that only says "if transformed, (5, 5)" is
/// the same fact written twice, in two places free to disagree.
///
/// Nineteen of the set's DFCs carried exactly that override. `dynamic_pt` is
/// for a *characteristic-defining ability* — Boneyard Wurm, Splinterfright,
/// Geist-Honored Monk — where the P/T is computed from the game state and
/// there is nothing printed to read.
#[test]
fn no_dfc_restates_its_back_faces_power_and_toughness() {
    let mut offenders = Vec::new();
    for (rel, text) in crate_sources() {
        if !rel.starts_with("cards/") || !text.contains("fn dynamic_pt") {
            continue;
        }
        let Some(at) = text.find("fn dynamic_pt") else { continue };
        let open = text[at..].find('{').map(|i| at + i).unwrap_or(at);
        let mut depth = 0usize;
        let mut end = open;
        for (i, c) in text[open..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 { end = open + i; break; }
                }
                _ => {}
            }
        }
        let body = &text[open..=end];
        // Keys off nothing but the flip, and answers with a literal pair.
        if body.contains("is_transformed") && !body.contains("counters")
            && !body.contains("objects.values") && !body.contains("objects_in_zone") {
            offenders.push(rel);
        }
    }
    assert!(offenders.is_empty(),
        "a transformed permanent's P/T is its back face's (CR 712.6d), which \
         `back_face_data` already declares and `effective_power` already \
         reads. Delete the override:\n  {}",
        offenders.join("\n  "));
}

/// The `n`th line of `text` plus the `k` lines around it, joined.
fn window(text: &str, n: usize, k: usize) -> String {
    text.lines().skip(n.saturating_sub(k)).take(2 * k).collect::<Vec<_>>().join(" ")
}

/// Life totals change through `GameState::change_life`.
///
/// Its own doc says why: "Every caller used to hand-roll this — read `life`,
/// write `life`, push the event — which meant a site that forgot the event
/// silently broke any 'whenever you gain life' watcher." The helper was added
/// and then twelve cards went on hand-rolling it anyway, each repeating the
/// three lines and each an opportunity to drop the event.
///
/// `change_life` / `gain_life` / `lose_life` (CR 119.3) are the way in. Damage
/// is a different act again and goes through `damage::deal_damage` — see
/// `only_the_damage_pipeline_marks_damage`.
#[test]
fn only_change_life_writes_a_life_total() {
    let mut offenders = Vec::new();
    for (rel, text) in crate_sources() {
        if rel == "state.rs" {
            continue;
        }
        let test_mod = text.find("#[cfg(test)]").unwrap_or(text.len());
        for (n, line) in text[..test_mod].lines().enumerate() {
            let l = line.trim();
            if l.starts_with("//") || l.starts_with("///") {
                continue;
            }
            // Setting starting life at game setup is not a life change and
            // emits no event, by design.
            if l.contains("config.starting_life") {
                continue;
            }
            if l.contains(".life = ") || l.contains(".life -=") || l.contains(".life +=") {
                offenders.push(format!("{rel}:{}: {l}", n + 1));
            }
        }
    }
    assert!(offenders.is_empty(),
        "a life total changes through `state.change_life` (or `gain_life` / \
         `lose_life`), which emits LifeChanged for every watcher:\n  {}",
        offenders.join("\n  "));
}

/// A permanent does not put itself onto the battlefield.
///
/// The trait default for `on_resolve` already does it — and stamps
/// `is_legendary` and a planeswalker's starting loyalty while it is there.
/// Sixteen cards overrode it anyway: eleven Equipment to set a flag that is now
/// derived from the Equipment subtype, and five more to do *entry work* after
/// the move.
///
/// That ordering is the bug the rule is about. `move_object` emits
/// `EnteredBattlefield` as part of the move, so anything done afterwards
/// happens where every ETB watcher has already looked. Grimgrin arrived
/// untapped and was tapped after; Mikaeus arrived as a 0/0 — one state-based
/// action check from the graveyard (CR 704.5f) — and got its counters after.
/// Both belong in `replace_event` (CR 614.1c), which the engine applies
/// *before* the permanent enters.
#[test]
fn no_permanent_moves_itself_onto_the_battlefield() {
    let mut offenders = Vec::new();
    for (rel, text) in crate_sources() {
        if !rel.starts_with("cards/") || rel == "cards/mod.rs" {
            continue;
        }
        for (n, line) in text.lines().enumerate() {
            let l = line.trim();
            if l.starts_with("//") || l.starts_with("///") {
                continue;
            }
            if l.contains("move_object(object_id, Zone::Battlefield")
                || l.contains("move_object(self_id, Zone::Battlefield") {
                offenders.push(format!("{rel}:{}: {l}", n + 1));
            }
        }
    }
    assert!(offenders.is_empty(),
        "the trait default for `on_resolve` puts a permanent onto the \
         battlefield; entering tapped or with counters is a replacement effect \
         (CR 614.1c) and goes in `replace_event`, which applies before the \
         permanent enters rather than after:\n  {}",
        offenders.join("\n  "));
}

/// Nothing in the crate builds a second `CardRegistry` at run time.
///
/// `CardRegistry::with_all_cards()` constructs all 249 card behaviours. Five
/// production sites called it mid-game rather than using the registry they had
/// been handed — three targeting helpers, `present_target_choice`'s
/// single-target fast path, and Bloodline Keeper's Vampire count. Besides the
/// cost of rebuilding the set inside a resolution, a caller playing with a
/// registry of its own (the extra-card fixtures in `player_protection.rs`) had
/// that registry silently swapped for the default one.
///
/// Tests may build one — that is what a fixture is.
#[test]
fn nothing_rebuilds_the_card_registry_at_run_time() {
    let mut offenders = Vec::new();
    for (path, text) in crate_sources() {
        // Everything from the first `#[cfg(test)]` on is fixtures.
        let production = match text.find("#[cfg(test)]") {
            Some(i) => &text[..i],
            None => &text[..],
        };
        for (i, line) in production.lines().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") {
                continue;
            }
            // The definition itself, obviously, is where it is built.
            if trimmed.starts_with("pub fn with_all_cards") {
                continue;
            }
            if line.contains("with_all_cards()") {
                offenders.push(format!("{path}:{}: {}", i + 1, trimmed));
            }
        }
    }
    assert!(offenders.is_empty(),
        "{} production site(s) rebuild the card registry:\n  {}\n\n\
         Thread the caller's `registry: &CardRegistry` through instead.",
        offenders.len(), offenders.join("\n  "));
}

/// A `// ── Card Name ──` header in a test file has tests under it.
///
/// Eighteen files divide themselves this way, 134 sections in all, and the
/// header is how a reader — or an auditor grepping for a card — decides the
/// card is covered. Three of them were headers with nothing beneath: Village
/// Ironsmith, Villagers of Estwald and Tormented Pariah each read as covered
/// and were not.
///
/// Villagers of Estwald was the instructive one. It appears in three other
/// test files, so it greps as thoroughly tested — but always as a *fixture*,
/// because its back face is a Werewolf that stopped being a Human. Nothing
/// asserted the card's own body.
#[test]
fn a_card_section_header_has_tests_under_it() {
    let mut offenders = Vec::new();
    let mut sections = 0;
    for path in test_files() {
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let name = path.file_name().unwrap().to_string_lossy().to_string();

        // Split on header lines, then look at what follows each one.
        let mut current: Option<String> = None;
        let mut body = String::new();
        for line in text.lines() {
            let trimmed = line.trim_end();
            let is_header = trimmed.starts_with("// ── ") && trimmed.ends_with('─');
            if is_header {
                if let Some(section) = current.take() {
                    sections += 1;
                    if !body.contains("#[test]") {
                        offenders.push(format!("{name}: \"{section}\" has no tests under it"));
                    }
                }
                current = Some(trimmed.trim_start_matches("// ── ")
                    .trim_end_matches('─').trim().to_string());
                body.clear();
            } else if current.is_some() {
                body.push_str(line);
                body.push('\n');
            }
        }
        if let Some(section) = current {
            sections += 1;
            if !body.contains("#[test]") {
                offenders.push(format!("{name}: \"{section}\" has no tests under it"));
            }
        }
    }
    assert!(sections > 100, "only found {sections} section headers to check");
    assert!(offenders.is_empty(),
        "{} section header(s) claim coverage that is not there:\n  {}\n\n\
         Either write the tests or drop the header.",
        offenders.len(), offenders.join("\n  "));
}

/// Nothing decides at random except through the game's own seeded stream.
///
/// A game has to be a function of its inputs. Coin flips (CR 705.2), "at
/// random" choices and shuffles (CR 701.24a) each used to call
/// `rand::thread_rng()` where they stood, which cost two things. A bug seen
/// once in a runner game could not be replayed. And nothing a card decided at
/// random could be tested: Creepy Doll's "flip a coin, if you win destroy that
/// creature" had a test that ran the hook fifty times and asserted at least
/// one run destroyed something — which is a claim about the coin, not about
/// the card.
///
/// `GameState::next_random` and the three verbs over it (`flip_coin`,
/// `choose_at_random`, `shuffle`) are that stream. Two calls into `rand`
/// remain in `engine.rs` and both are outside a game rather than inside one:
/// seeding `rng_state` when a game is set up, and choosing who starts before
/// there is a game to ask.
#[test]
fn randomness_comes_from_the_game_state() {
    let mut offenders = Vec::new();
    for (rel, text) in crate_sources() {
        // The two seeding calls, documented above.
        if rel == "engine.rs" {
            continue;
        }
        let test_mod = text.find("#[cfg(test)]").unwrap_or(text.len());
        for (n, line) in text[..test_mod].lines().enumerate() {
            let l = line.trim();
            if l.starts_with("//") || l.starts_with("///") {
                continue;
            }
            // `rand::` as a path root, not as the tail of an identifier —
            // `griselbrand::DiscipleOfGriselbrand` is a card, not a die roll.
            let uses_rand_crate = l.match_indices("rand::").any(|(i, _)| {
                i == 0 || !l.as_bytes()[i - 1].is_ascii_alphanumeric() && l.as_bytes()[i - 1] != b'_'
            });
            if uses_rand_crate || l.contains("thread_rng") {
                offenders.push(format!("{rel}:{}: {l}", n + 1));
            }
        }
    }
    assert!(offenders.is_empty(),
        "a random decision goes through `GameState`, so the game replays from \
         its seed:\n  {}",
        offenders.join("\n  "));
}

/// No card asks whether a permanent is on the battlefield just before putting
/// a counter on it.
///
/// CR 122.6 is `GameState::add_counters`' job — it refuses anything not on the
/// battlefield, which is what makes "a creature that died in the same combat
/// damage step gets nothing" true for every card at once. Nine cards asked it
/// again first, and an audit pass found them one at a time over ten cards
/// before this guard existed.
///
/// The guard is narrow on purpose. A battlefield check in front of something
/// else — untapping (Galvanic Juggernaut), transforming (the werewolves'
/// shared upkeep helper), raising a prompt (Thraben Sentry) — is load-bearing,
/// because those verbs do not refuse a permanent that has left.
#[test]
fn no_card_re_checks_the_battlefield_before_adding_counters() {
    let mut offenders = Vec::new();
    for (rel, text) in crate_sources() {
        if !rel.starts_with("cards/") {
            continue;
        }
        let lines: Vec<&str> = text.lines().collect();
        for (n, line) in lines.iter().enumerate() {
            let l = line.trim();
            if l.starts_with("//") || !l.contains("zone == Zone::Battlefield") {
                continue;
            }
            // What does this guard actually protect? Skip its comments and
            // blank lines to find the first statement inside it.
            let next = lines[n + 1..].iter()
                .map(|s| s.trim())
                .find(|s| !s.is_empty() && !s.starts_with("//"));
            if next.is_some_and(|s| s.starts_with("state.add_counters(")) {
                offenders.push(format!("{rel}:{}: {l}", n + 1));
            }
        }
    }
    assert!(offenders.is_empty(),
        "`add_counters` already refuses a permanent that is not on the \
         battlefield (CR 122.6); asking again is a second copy of the rule \
         that can fall out of step with it:\n  {}",
        offenders.join("\n  "));
}

/// One table says what a keyword is called, and it lives beside the enum.
///
/// There were five. Two panes of the CLI, the `i` inspector, the LLM seat's
/// prompt and this suite each carried their own; and the copies that did not
/// carry one Debug-formatted the variant instead, which spells
/// `Keyword::FirstStrike` as "firststrike". So Elite Inquisitor's
/// battlefield row and both combat prompts read
/// `(firststrike, vigilance, ...)` while the CARDS pane one column over read
/// `First strike, Vigilance` — the same keyword, on the same creature, on
/// the same screen, spelled two ways, and one of them is not a Magic
/// keyword and matches nothing a reader searches for (issue #363).
///
/// A second copy of the table IS the defect, so this is not a style rule:
/// with one table the surfaces can only differ about the case, and
/// `every_declared_keyword_is_printed_on_the_card` holds that one table to
/// what the cards actually print.
#[test]
fn only_the_engine_names_a_keyword() {
    // A name table is a match arm mapping a variant to a string literal.
    // Matching on a keyword to decide something — which the engine does all
    // over combat — is untouched.
    // Built rather than written, so this line is not itself an arm the sweep
    // below finds in its own source.
    let needles = [format!("Keyword::{} =>", "Indestructible"),
                   format!("Keyword::{} =>", "FirstStrike")];
    let mut tables = Vec::new();
    let mut files = Vec::new();
    walk(&repo_root(), &mut files);
    files.sort();
    for path in &files {
        let Ok(text) = fs::read_to_string(path) else { continue };
        let rel = path.strip_prefix(repo_root()).unwrap_or(path)
            .to_string_lossy().replace('\\', "/");
        for (n, line) in text.lines().enumerate() {
            let l = line.trim();
            if l.starts_with("//") || l.starts_with("///") {
                continue;
            }
            if needles.iter().any(|needle| l.contains(needle)) && l.contains('"') {
                tables.push(format!("{rel}:{}: {l}", n + 1));
            }
        }
    }
    assert_eq!(tables.len(), 2,
        "expected the one name table, in mtg-engine/src/types.rs beside the \
         enum (two lines, one per needle); found {} arm(s) naming a keyword \
         (#363):\n  {}",
        tables.len(), tables.join("\n  "));
    for t in &tables {
        assert!(t.starts_with("mtg-engine/src/types.rs:"),
            "a keyword is named by `Keyword::label` and nothing else; this is \
             a second copy of that table (#363): {t}");
    }
}

/// An ability's "you" is read through `helpers::ability_controller`.
///
/// CR 603.3a: a triggered ability's controller is the player who controlled
/// its source as it triggered, and 602.2a: an activated ability's is the
/// player who activated it; either stays theirs while it waits on the
/// stack. `controller_of` on the source answers who controls the source as
/// the ability resolves, which is someone else once Olivia Voldaren has
/// taken it in response: Sturmgeist drew for the taker, Murder of Crows
/// asked the taker, and Tree of Redemption exchanged the taker's life. The
/// engine sets the ability's controller around the hook
/// (`triggers::resolve_next_trigger`, `stack::resolve_top_of_stack`), and
/// `ability_controller` reads it. So no hook the trigger dispatch or an
/// activated or loyalty ability's resolution calls reads its own source's
/// `controller_of`; a card whose entering hook is a choice made as it
/// enters (CR 614.12, `chooses_as_it_enters`), not a trigger, is the one
/// exception. A helper a hook calls is not followed.
#[test]
fn an_abilitys_you_is_the_abilitys_controller() {
    const HOOKS: [&str; 21] = [
        "resolve_activated_ability", "on_loyalty_ability",
        "on_any_combat_damage_to_player", "on_any_creature_attacks", "on_any_creature_dies",
        "on_any_creature_enters", "on_any_damage_to_player", "on_attacks", "on_becomes_blocked",
        "on_blocks", "on_combat_damage_to_player", "on_creature_card_milled",
        "on_deals_combat_damage_to_creature", "on_dies", "on_end_combat", "on_end_step",
        "on_enter_battlefield", "on_leave_battlefield", "on_spell_cast", "on_state_trigger",
        "on_upkeep",
    ];
    let mut offenders = Vec::new();
    let mut hooks_seen = 0;
    for (rel, text) in crate_sources() {
        if !rel.starts_with("cards/") || rel == "cards/mod.rs" || rel == "cards/helpers.rs" {
            continue;
        }
        let chooses_as_it_enters = text.contains("fn chooses_as_it_enters");
        let lines: Vec<&str> = text.lines().collect();
        for (start, end) in fn_spans(&lines) {
            // The signature, over as many lines as it is written on.
            let close = (start..end).find(|&i| lines[i].contains('{')).unwrap_or(start);
            let head = lines[start..=close].join(" ");
            let head = head.trim_start();
            let Some(name) = head.strip_prefix("fn ").and_then(|h| h.split('(').next()) else { continue };
            if !HOOKS.contains(&name) || (name == "on_enter_battlefield" && chooses_as_it_enters) {
                continue;
            }
            // The source is the parameter after the state.
            let params: Vec<&str> = head.split(',').collect();
            let Some(source) = params.iter().position(|p| p.contains("GameState"))
                .and_then(|i| params.get(i + 1))
                .and_then(|p| p.trim().split(':').next())
                .map(str::trim) else { continue };
            hooks_seen += 1;
            let read = format!("controller_of(state, {source})");
            for (n, line) in lines.iter().enumerate().take(end).skip(start) {
                if !line.trim_start().starts_with("//") && line.contains(&read) {
                    offenders.push(format!("{rel}:{}: {}", n + 1, line.trim()));
                }
            }
        }
    }
    assert!(hooks_seen > 80, "the scan found only {hooks_seen} ability hooks");
    assert!(offenders.is_empty(),
        "an ability's \"you\" is its controller as it went on the stack (CR 602.2a, \
         603.3a), which `helpers::ability_controller` reads; `controller_of` on the \
         source is whoever controls it now:\n  {}",
        offenders.join("\n  "));
}

/// The game log is written by the rules and never read by them.
///
/// The proofs of single functions leave the log and the texts made for it
/// out (`proofs::cards::no_log` and its neighbours), on the ground that no
/// rule reads it. The field has to be named to be read, so what names it is
/// the whole of what can: where it is made, `GameState::log`, the view
/// handed to the players, and the oracle that checks a game from outside;
/// and no rule asks either of those two. A pattern that names it to leave it
/// out (`game_log: _`) reads nothing.
#[test]
fn no_rule_reads_the_game_log() {
    const WRITES: [&str; 3] = [
        "pub game_log: Vec<LogEntry>,",
        "game_log: Vec::new(),",
        "self.game_log.push(LogEntry { level, message: msg });",
    ];
    let (mut writes, mut offenders) = (BTreeSet::new(), Vec::new());
    for (rel, text) in crate_sources() {
        if rel == "view.rs" || rel.starts_with("invariants/") {
            continue;
        }
        for (n, line) in text.lines().map(str::trim).enumerate() {
            let line = line.replace("game_log: _,", "");
            let reads = ["game_log", "GameView", "invariants::"].iter().any(|w| line.contains(w));
            if line.starts_with("//") || !reads {
                continue;
            }
            match WRITES.iter().find(|w| rel == "state.rs" && **w == line.as_str()) {
                Some(w) => { writes.insert(*w); }
                None => offenders.push(format!("{rel}:{}: {line}", n + 1)),
            }
        }
    }
    assert_eq!(writes.len(), WRITES.len(), "the scan no longer finds where the log is written: {writes:?}");
    assert!(offenders.is_empty(),
        "the log is for people: a rule that read it would be one the proofs that \
         leave it out say nothing of:\n  {}",
        offenders.join("\n  "));
}

/// What only reads the game changes nothing, and answers the same as long
/// as the game is the same.
///
/// A proof of one function may stand in for another that takes the game by
/// `&`, with any answer at all, or with one answer it gives each time it is
/// asked (`scripts/kani/standins.tsv`). The first leaves nothing to take for
/// granted but that the asking changes nothing; the second, that the answer
/// does not come and go. The compiler holds both for whatever is reached
/// through a `&`, but for what could be written through one or kept outside
/// the game: a cell, a lock, a static that changes, a pointer, chance, the
/// clock, the environment. The engine has none that a rule could reach.
#[test]
fn what_only_reads_the_game_changes_nothing_and_answers_the_same() {
    const HIDDEN: [&str; 17] = ["cell::", "RefCell", "Cell<", "OnceCell", "Mutex", "RwLock", "Atomic", "OnceLock", "LazyLock",
        "lazy_static", "static mut", "thread_local", "unsafe", "thread_rng", "SystemTime", "Instant::", "env::"];
    // A count kept for a test, and only built for one; two entries of a list
    // held by `&mut` changing places; and who begins and what the game's
    // randomness starts from, drawn before there is a game.
    const KNOWN: [(&str, &str); 4] = [
        ("state.rs", "thread_local! {"),
        ("vec_map.rs", "unsafe {"),
        ("engine.rs", "PlayerId(rand::thread_rng().gen_range(0..num_players))"),
        ("engine.rs", "rand::thread_rng().gen()"),
    ];
    let (mut known, mut offenders, mut last) = (Vec::new(), Vec::new(), String::new());
    for (rel, text) in crate_sources() {
        for (n, line) in text.lines().map(str::trim).enumerate() {
            if !line.starts_with("//") && !line.contains("EFFECT_WALKS") && HIDDEN.iter().any(|w| line.contains(w)) {
                match KNOWN.iter().find(|(file, there)| rel == *file && *there == line) {
                    // The count is a test's only while it is built for one.
                    Some(k) if k.1 != "thread_local! {" || last == "#[cfg(test)]" => known.push(*k),
                    _ => offenders.push(format!("{rel}:{}: {line}", n + 1)),
                }
            }
            last = line.to_string();
        }
    }
    known.sort_unstable();
    let mut each = KNOWN;
    each.sort_unstable();
    assert_eq!(known, each, "the scan finds each of these once");
    assert!(offenders.is_empty(),
        "a function that takes the game by `&` could write here, or answer \
         otherwise the next time, and the proofs that stand in for it take for \
         granted that it does neither:\n  {}",
        offenders.join("\n  "));
}
