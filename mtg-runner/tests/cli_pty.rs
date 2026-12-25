//! End-to-end smoke tests for the CLI harness, under a real pseudo-terminal.
//!
//! The engine has thousands of tests; the interactive harness had none —
//! the 2026-09-02 playtest queue put ~30 of its 43 bugs in mtg-player/cli
//! and mtg-runner, all found nightly by LLM crews with nothing in CI to
//! stop a regression in between. These tests drive the real binary through
//! a pty (openpty + TIOCSCTTY, so crossterm sees a genuine terminal),
//! send keystrokes, and assert on the raw output stream.
//!
//! Zero API cost: the seats are `cli` and `random` — the LLM player is
//! only constructed for `claude`/`gemini` specs and is never touched here.
//!
//! Assertions grep the raw byte stream (ANSI sequences included): the TUI
//! prints each label as one contiguous `Print(..)`, so menu text appears
//! as contiguous substrings. That makes these smoke tests — "the contract
//! holds and the game stays responsive" — not pixel tests.
#![cfg(unix)]

use std::io::{Read, Write};
use std::os::fd::FromRawFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// A game running under a pty: write keystrokes to `master`, read the
/// screen stream back from it.
struct PtyGame {
    master: std::fs::File,
    child: Child,
    /// Everything read so far — expectations search the whole history, so
    /// a race between two prompts can't lose an assertion.
    seen: String,
}

impl PtyGame {
    fn spawn(args: &[&str]) -> PtyGame {
        PtyGame::spawn_sized(150, 40, args)
    }

    /// A game in a terminal of a given size — the CLI's layout is
    /// width-dependent (the right panel, and with it the card search, only
    /// exists at 100 columns or more), so a test about a narrow terminal
    /// has to ask for one.
    fn spawn_sized(cols: u16, rows: u16, args: &[&str]) -> PtyGame {
        PtyGame::spawn_with_env(cols, rows, args, &[])
    }

    /// A game whose runner sees `env` as well — a stub `claude` for a cc seat.
    fn spawn_with_env(cols: u16, rows: u16, args: &[&str], env: &[(&str, &std::ffi::OsStr)]) -> PtyGame {
        let mut master: libc::c_int = 0;
        let mut slave: libc::c_int = 0;
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        ws.ws_col = cols;
        ws.ws_row = rows;
        let rc = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &raw mut ws,
            )
        };
        assert_eq!(rc, 0, "openpty failed");

        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mtg-runner"));
        // Deck paths are workspace-relative; the test's own cwd is the
        // package directory.
        cmd.args(args)
            .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/.."));
        // The "working" indicator (#566) paints into the raw stream these
        // tests read; it is off unless a test turns it on.
        cmd.env("MTG_CLI_NO_WORKING_INDICATOR", "1");
        for (k, v) in env {
            cmd.env(k, v);
        }
        unsafe {
            // Each stdio dups the slave end; the child leads its own session
            // with the pty as its controlling terminal, exactly like a run
            // from a real terminal.
            cmd.stdin(Stdio::from_raw_fd(libc::dup(slave)))
                .stdout(Stdio::from_raw_fd(libc::dup(slave)))
                .stderr(Stdio::from_raw_fd(libc::dup(slave)))
                .pre_exec(|| {
                    libc::setsid();
                    libc::ioctl(0, libc::TIOCSCTTY, 0);
                    Ok(())
                });
        }
        let child = cmd.spawn().expect("failed to spawn mtg-runner under pty");
        unsafe {
            libc::close(slave);
        }
        let master = unsafe { std::fs::File::from_raw_fd(master) };
        PtyGame { master, child, seen: String::new() }
    }

    /// Resize the terminal, as a window manager would: the kernel sends
    /// the foreground process group SIGWINCH.
    fn resize(&mut self, cols: u16, rows: u16) {
        use std::os::fd::AsRawFd;
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        ws.ws_col = cols;
        ws.ws_row = rows;
        let rc = unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &raw const ws) };
        assert_eq!(rc, 0, "TIOCSWINSZ failed");
    }

    fn send(&mut self, keys: &str) {
        self.master
            .write_all(keys.as_bytes())
            .expect("write to pty failed");
        self.master.flush().expect("flush to pty failed");
    }

    /// Send a response to a prompt that was just expected: let the prompt's
    /// reader arm first (there is a small window between the prompt text
    /// painting and raw mode + the event reader engaging, and keystrokes
    /// landing inside it are deliberately dropped as type-ahead, #71).
    fn answer(&mut self, keys: &str) {
        let deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < deadline {
            self.pump(Duration::from_millis(100));
        }
        self.send(keys);
    }

    /// The stream with ANSI escape sequences removed: a styled menu row is
    /// several Print calls with style bytes in between ("  2" bold, then
    /// ": Concede"), so needles must match the visible text, not the raw
    /// bytes.
    fn stripped(&self) -> String {
        let mut out = String::new();
        let mut chars = self.seen.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '\x1b' {
                out.push(c);
                continue;
            }
            match chars.peek() {
                // CSI: ESC [ ... final byte in @..=~
                Some('[') => {
                    chars.next();
                    for d in chars.by_ref() {
                        if ('@'..='~').contains(&d) {
                            break;
                        }
                    }
                }
                // OSC: ESC ] ... BEL
                Some(']') => {
                    chars.next();
                    for d in chars.by_ref() {
                        if d == '\x07' {
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// `expect` without the assertion: did `needle` arrive inside
    /// `timeout`? For a key that may legitimately have been dropped —
    /// anything typed before a prompt's reader arms is discarded as
    /// type-ahead (#71), and under a loaded machine that window is wider
    /// than the pause `answer` takes.
    fn expect_within(&mut self, needle: &str, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if self.stripped().contains(needle) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            self.pump(Duration::from_millis(100));
        }
    }

    /// Send `keys` until `needle` shows up, for a keystroke that has no
    /// visible echo of its own to wait on.
    #[track_caller]
    fn answer_until(&mut self, keys: &str, needle: &str, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        loop {
            self.answer(keys);
            if self.expect_within(needle, Duration::from_secs(3)) {
                return;
            }
            let text = self.stripped();
            assert!(
                Instant::now() < deadline,
                "{keys:?} never produced {needle:?};\nlast 2000 visible chars:\n{}",
                tail(&text)
            );
        }
    }

    /// Pump the master for up to `timeout`, returning as soon as the
    /// accumulated stream's visible text contains `needle`.
    fn expect(&mut self, needle: &str, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        loop {
            let text = self.stripped();
            if text.contains(needle) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {needle:?};\nlast 2000 visible chars:\n{}",
                tail(&text)
            );
            self.pump(Duration::from_millis(100));
        }
    }

    /// Read whatever arrives within `window` into `seen`.
    fn pump(&mut self, window: Duration) {
        use std::os::fd::AsRawFd;
        let mut pfd = libc::pollfd {
            fd: self.master.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ms = libc::c_int::try_from(window.as_millis()).unwrap_or(100);
        let n = unsafe { libc::poll(&raw mut pfd, 1, ms) };
        if n <= 0 {
            return;
        }
        let mut chunk = [0u8; 8192];
        // EIO here means the child hung up — the callers' deadlines handle it.
        if let Ok(got) = self.master.read(&mut chunk) {
            self.seen.push_str(&String::from_utf8_lossy(&chunk[..got]));
        }
    }

    /// Answer the numbered menu row whose label starts with `needle`, by its
    /// index. A test that hardcodes indices stops testing what it meant to
    /// the first time a row is added above the one it wanted.
    fn answer_option(&mut self, needle: &str, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(idx) = menu_index(&self.stripped(), needle) {
                self.answer(&format!("{idx}\r"));
                self.forget();
                return;
            }
            let text = self.stripped();
            assert!(
                Instant::now() < deadline,
                "no menu row labelled {needle:?} appeared;\nlast 2000 visible chars:\n{}",
                tail(&text)
            );
            self.pump(Duration::from_millis(100));
        }
    }

    /// Forget everything read so far, so the next `expect` searches only
    /// what arrives from here on. Needed to assert that something is drawn
    /// *again* — `expect` searches the whole history, and a header that was
    /// on screen a moment ago would satisfy it whether or not it survived.
    fn forget(&mut self) {
        self.seen.clear();
    }

    /// Drain quietly for `window`, then assert the stream does NOT contain
    /// `needle` — for "this input must have done nothing" checks.
    fn expect_absent(&mut self, needle: &str, window: Duration) {
        let deadline = Instant::now() + window;
        while Instant::now() < deadline {
            self.pump(Duration::from_millis(100));
        }
        let text = self.stripped();
        assert!(
            !text.contains(needle),
            "{needle:?} appeared but must not have;\nlast 2000 visible chars:\n{}",
            tail(&text)
        );
    }

    fn wait_exit(&mut self, timeout: Duration) -> std::process::ExitStatus {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.child.try_wait().expect("wait failed") {
                return status;
            }
            assert!(Instant::now() < deadline, "child did not exit in time");
            self.pump(Duration::from_millis(100));
        }
    }
}

impl Drop for PtyGame {
    fn drop(&mut self) {
        // A failing assertion must not leave the suite hanging on a live
        // game.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The last ~2000 visible characters of a stream, for a failure message.
///
/// By characters, not bytes: the frame is drawn in box-drawing glyphs, and a
/// byte slice that landed inside one panicked in the assertion message and
/// hid which expectation had actually timed out.
fn tail(text: &str) -> &str {
    let start = text.char_indices().rev().nth(2000).map_or(0, |(i, _)| i);
    &text[start..]
}

/// The index of the most recently drawn menu row whose label starts with
/// `needle`, in a `  3: Cast Walking Corpse (tap 2x Swamp (your))` row.
///
/// The screen is painted with cursor moves rather than newlines, so the
/// visible text is one long line and a row is found by its `N: label`, not
/// by splitting.
fn menu_index(text: &str, needle: &str) -> Option<usize> {
    let tag = format!(": {needle}");
    let bytes = text.as_bytes();
    let mut found = text.rfind(&tag);
    while let Some(i) = found {
        let mut start = i;
        while start > 0 && bytes[start - 1].is_ascii_digit() {
            start -= 1;
        }
        if start < i {
            return text[start..i].parse::<usize>().ok();
        }
        found = text[..i].rfind(&tag);
    }
    None
}

fn seeded_game() -> PtyGame {
    PtyGame::spawn(&[
        "--p1", "cli", "--p2", "random",
        "--deck1", "decks/rb-vampires.txt", "--deck2", "decks/gw-humans.txt",
        "--seed", "2301", "--on-the-play", "1", "--quiet",
    ])
}

const T: Duration = Duration::from_secs(30);

/// Ctrl-C has two exit paths and they agree on the status.
///
/// Read inside a raw-mode prompt it is a keystroke, handled by
/// `quit_at_prompt`; landing between prompts, the cooked line discipline
/// turns it into SIGINT and the #78 restore-terminal handler takes it.
/// Both restore the terminal, and both exit `128 + SIGINT`.
///
/// This used to accept 0 as well, because the keystroke path exited 0 —
/// the status a game that ran to game over exits with. So `mtg-runner
/// --p1 cli … ; echo $?` printed 0 whether the game finished or the
/// operator abandoned it at turn 2, and a wrapper script, a cron entry or
/// the playtest crew's tmux driver could not tell them apart (#574).
const INTERRUPTED: i32 = 130;

#[track_caller]
fn assert_clean_exit(g: &mut PtyGame) {
    let status = g.wait_exit(T);
    assert_eq!(status.code(), Some(INTERRUPTED),
        "an interrupted game exits {INTERRUPTED} (128 + SIGINT), not 0 — a script \
         cannot otherwise tell it from a game that finished. Got {status:?}");
}

/// The core interactive loop: boot to the mulligan prompt, keep, see the
/// seat-identified turn header (#115), get junk input rejected visibly
/// (#76's rule), open and close an info pane (#101), and quit cleanly on
/// Ctrl-C with the terminal restored path exercised.
#[test]
fn boots_answers_prompts_and_recovers_from_junk() {
    let mut g = seeded_game();

    g.expect("Keep opening hand", T);
    g.answer("0\r");
    g.expect("keeps (0 mulligans)", T);
    // Seat identity in the turn bar (#115) and a live action menu.
    g.expect("you are p0", T);
    g.expect("Pass priority", T);

    // Junk input is rejected with a visible notice, and the menu survives.
    g.answer("zz\r");
    g.expect("Invalid input", T);

    // Info pane opens and returns (l = full log view, #101's pager).
    g.answer("l\r");
    g.expect("GAME LOG", T);
    g.answer("\r");
    g.expect("[enter=pass]", T);

    // Ctrl-C exits promptly and cleanly.
    g.send("\x03");
    assert_clean_exit(&mut g);
}

/// Issue #327: opening the `/` card search redrew the frame with the menu's
/// header dropped, so the rule above the option list went blank. At a
/// priority menu that costs the step name; at a mandatory prompt with no
/// Pass option it costs the question itself, because the header is the only
/// thing on screen saying what the numbered rows are for. The overlay
/// changes what is in the CARDS gutter, not what the game is asking.
#[test]
fn the_card_search_keeps_the_header_of_the_prompt_under_it() {
    let mut g = seeded_game();

    g.expect("Keep opening hand", T);
    g.answer("0\r");
    g.expect("Pass priority", T);
    g.expect("MAIN PHASE", T);

    // From here on, only the search overlay's own repaint counts: the header
    // was on screen a moment ago, and that is not what is being asked.
    g.forget();
    g.answer("/");
    g.expect("MAIN PHASE", T);

    g.send("\x1b");
    g.send("\x03");
    assert_clean_exit(&mut g);
}

/// A multi-line paste must never answer prompts (#50/#106): pasted at the
/// mulligan decision, its embedded newlines must not keep, mulligan, or
/// leak into later prompts. The explicit keystroke afterwards still works.
#[test]
fn a_bracketed_paste_never_submits_a_decision() {
    let mut g = seeded_game();

    g.expect("Keep opening hand", T);
    // Paste "1\n0\n" as one bracketed paste: line one would mulligan, line
    // two would then keep the smaller hand — if any of it executed.
    g.answer("\x1b[200~1\r0\r\x1b[201~");
    g.expect_absent("mulligans to", Duration::from_secs(2));
    g.expect_absent("keeps (", Duration::from_secs(1));

    // Clear the pasted first line from the buffer, then answer for real.
    g.send("\x15"); // Ctrl-U
    g.answer("0\r");
    g.expect("keeps (0 mulligans)", T);

    g.send("\x03");
    assert_clean_exit(&mut g);
}

/// Issue #1051: `rr` is the hot-reload chord, and its second key matched
/// any modifiers. `r` then Ctrl-R (a readline reverse-search reflex) or
/// Alt-r abandoned the game at once and ran `cargo build` wherever the game
/// was started. Both are unbound chords, and are separators like any other.
#[test]
fn r_then_a_ctrl_or_alt_r_is_no_hot_reload() {
    let mut g = seeded_game();

    g.expect("Keep opening hand", T);
    // One write each, so the second key lands inside the chord's window.
    g.send("r\x12"); // r, Ctrl-R
    g.expect_absent("Hot reload", Duration::from_secs(1));
    g.send("\x15r\x1br"); // Ctrl-U; r, Alt-r
    g.expect_absent("Hot reload", Duration::from_secs(1));

    g.send("\x15"); // Ctrl-U
    g.answer("0\r");
    g.expect("keeps (0 mulligans)", T);

    // The chord's answer typed out as a word is junk, not a way to abandon
    // the game.
    g.expect("Pass priority", T);
    g.answer("__hot_reload__\r");
    g.expect("Invalid input", T);

    g.send("\x03");
    assert_clean_exit(&mut g);
}

/// The concede confirmation declines safely: 'n' followed by Enter returns
/// to the same priority window without the trailing Enter passing priority
/// (#127), and junk keys re-prompt without ending the game (#42/#125).
#[test]
fn declining_a_concede_costs_nothing() {
    let mut g = seeded_game();

    g.expect("Keep opening hand", T);
    g.answer("0\r");
    g.expect("Pass priority", T);
    // Concede is always the last entry; on this seed's first main-phase
    // menu it is entry 2 (pass / play land / concede — pinned by seed 2301
    // + --on-the-play 1).
    g.expect("2: Concede", T);
    g.answer("2\r");
    g.expect("Are you sure", T);
    g.answer("q\r"); // junk: must re-prompt, not concede
    g.expect("Please answer y or n", T);
    g.answer("n\r"); // decline, line-style
    // Back at the same window: the land play is still on offer, and the
    // game has not advanced past our turn or ended.
    g.expect("1: Play land", T);
    g.expect_absent("Game over", Duration::from_secs(1));

    g.send("\x03");
    assert_clean_exit(&mut g);
}

/// Issue #249: the confirmation is line-buffered like every other prompt, so
/// a word the player is still typing cannot end the game on its third
/// character. "maybe" contains a 'y'.
#[test]
fn typing_a_word_containing_y_does_not_concede() {
    let mut g = seeded_game();

    g.expect("Keep opening hand", T);
    g.answer("0\r");
    g.expect("Pass priority", T);
    g.expect("2: Concede", T);
    g.answer("2\r");
    g.expect("Are you sure", T);

    // No Enter: nothing has been answered yet.
    g.send("maybe");
    g.expect_absent("Game over", Duration::from_secs(1));

    // And submitting it is junk, not a concession.
    g.answer("\r");
    g.expect("Please answer y or n", T);
    g.answer("n\r");
    g.expect("1: Play land", T);
    g.expect_absent("Game over", Duration::from_secs(1));

    g.send("\x03");
    assert_clean_exit(&mut g);
}

/// Issue #355: the prompts erased to the right edge of the TERMINAL.
///
/// Every prompt this CLI reads is drawn inside the middle panel, and #53,
/// #109 and #320 bounded what those prompts *print* to that panel's border.
/// What they *erase* was never bounded: a dozen sites cleared with
/// `Clear(ClearType::UntilNewLine)`, which runs from the cursor through the
/// frame's border and on across the CARDS pane beside it. Whichever line of
/// card text shared the row with the input line was blanked, on every
/// frame, at every prompt, before a key was pressed — sometimes a card's
/// name-and-cost line, so the entry below it rendered as a bare type line
/// with no name at all, and sometimes an oracle line, so Moonmist read as
/// preventing ALL combat damage with its Werewolf exception invisible.
///
/// `ESC [ K` is that erase and can only ever reach the terminal's edge, so
/// its absence from the stream is the property, not a proxy for it: this
/// CLI never erases past the panel it is drawing in. A bounded clear writes
/// spaces over exactly the columns it owns instead.
#[test]
fn no_prompt_ever_erases_past_the_panel_it_is_drawn_in() {
    let mut g = seeded_game();

    // The opening frame alone reproduced it — the CARDS pane is populated
    // from the opening hand and the mulligan prompt is drawn over it.
    g.expect("Keep opening hand", T);
    assert_no_line_erase(&g, "the opening mulligan frame");

    // A rejected entry repaints the notice row and re-clears the input row
    // (#35, #291), and each typed character repaints the input line (#281).
    g.answer("zz\r");
    g.expect("Invalid input", T);
    g.answer("0\r");
    g.expect("keeps (0 mulligans)", T);
    g.expect("Pass priority", T);
    g.send("12");
    g.pump(Duration::from_millis(300));
    g.answer("\r");
    g.pump(Duration::from_millis(300));
    assert_no_line_erase(&g, "the mulligan, notice and priority prompts");

    g.send("\x03");
    assert_clean_exit(&mut g);
}

#[track_caller]
fn assert_no_line_erase(g: &PtyGame, what: &str) {
    // CSI K, in all the spellings crossterm could emit for "erase in line":
    // a bare ESC [ K and its explicit parameter forms.
    for seq in ["\x1b[K", "\x1b[0K", "\x1b[1K", "\x1b[2K"] {
        assert!(
            !g.seen.contains(seq),
            "{what} emitted {seq:?}, an erase that runs to the terminal's \
             right edge and through the CARDS pane (#355); clear the \
             columns the panel owns instead"
        );
    }
}

/// A deck that reaches combat on a fixed line: nothing but Swamps and a
/// two-mana 2/2, so the route to a declare-attackers prompt is the same
/// every run and needs no card the seed has to cooperate about.
fn swamps_and_zombies() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mtg-cli-pty-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("swamps-and-zombies.txt");
    std::fs::write(&path, "30 Swamp\n30 Walking Corpse\n").expect("write deck");
    path
}

/// Issue #360: a keystroke typed at a combat prompt was executed by the
/// NEXT priority menu.
///
/// #71's rule is that a keystroke must never answer a prompt the player has
/// not been shown, and `LAST_DECISION_IDENTITY` enforces it by draining
/// type-ahead whenever the decision changes identity. Only the priority
/// menu ever registered itself there, so the two combat prompts — and the
/// specialised prompts reached by an early return out of `choose_action` —
/// were invisible to it: the menu after combat compared itself against the
/// menu *before* combat, saw no change and skipped the drain. In a hotseat
/// game that combat prompt belongs to the other seat, so `0:0` ⏎ `4` ⏎ at
/// p1's declare-blockers prompt opened p0's concede dialog.
///
/// Driven here in the same-seat direction, which needs one seat and reaches
/// the same reader: `all` ⏎ `9` ⏎ in one burst at the declare-attackers
/// prompt. `9` is off the end of the menu that follows, so if it survives
/// the boundary it is refused *visibly* — which makes the leak assertable
/// without taking an irreversible action to detect it.
#[test]
fn a_key_typed_at_a_combat_prompt_does_not_reach_the_next_menu() {
    let deck = swamps_and_zombies();
    let deck = deck.to_str().expect("utf-8 temp path");
    let mut g = PtyGame::spawn(&[
        "--p1", "cli", "--p2", "random",
        "--deck1", deck, "--deck2", deck,
        "--seed", "2301", "--on-the-play", "1", "--quiet",
    ]);

    g.expect("Keep opening hand", T);
    g.answer("0\r");

    // Land, then auto-pass to our next turn; land and a 2/2, then auto-pass
    // again; land, and pass into combat, which is where the 2/2 attacks.
    g.expect("MAIN PHASE 1", T);
    g.answer_option("Play land", T);
    g.expect("Pass priority", T);
    g.answer("f\r");

    g.expect("Play land", T);
    g.answer_option("Play land", T);
    g.expect("Cast Walking Corpse", T);
    g.answer_option("Cast Walking Corpse", T);
    g.expect("Pass priority", T);
    g.answer("f\r");

    // The last hop is an explicit pass rather than another `f`: under
    // auto-pass the menus after combat return without reading, and what the
    // first menu that DOES read is handed is the whole point here.
    g.expect("Play land", T);
    g.answer_option("Play land", T);
    g.expect("Pass priority", T);
    g.answer_option("Pass priority", T);

    g.expect("DECLARE ATTACKERS", T);
    g.expect("Attack (numbers/all/none", T);
    g.forget();

    // One burst, no pause: the declaration and a key that belongs to nothing.
    g.answer("all\r9\r");

    // Then make one more decision of our own and wait for its answer. Keys
    // are read in order, so once the confirmation this seat asked for is on
    // screen, a `9` that survived the combat boundary has already been read
    // and refused, and its refusal is already in the history behind it.
    // That makes this an ordering rather than a race with a redraw.
    g.expect("MAIN PHASE 2", T);
    g.answer_option("Concede", T);
    g.expect("Are you sure", T);
    g.expect_absent("Invalid input", Duration::from_millis(200));

    // And the seat is still playing: declining leaves the menu as it was.
    g.answer("n\r");
    g.expect("Pass priority", T);

    g.send("\x03");
    assert_clean_exit(&mut g);
}

/// Issue #361: the concede confirmation was the one reader in the file with
/// no drain at all — neither `read_line_redrawing`'s unconditional one nor
/// the identity check — so a `y` already queued when Concede was picked
/// answered a dialog that was never drawn. `2` ⏎ `y` ⏎ in one burst ended
/// the game with the "Are you sure?" row never on screen, which is the
/// exact accident the confirmation exists to prevent (#42, #125, #127,
/// #249).
#[test]
fn a_queued_y_cannot_answer_a_concede_dialog_that_was_never_drawn() {
    let mut g = seeded_game();

    g.expect("Keep opening hand", T);
    g.answer("0\r");
    g.expect("Pass priority", T);
    g.expect("2: Concede", T);

    // One burst: the menu index and an answer to the question it raises,
    // with no pause in between and nothing drawn between them.
    g.answer("2\ry\r");

    // The confirmation is asked, and is still waiting.
    g.expect("Are you sure", T);
    g.expect_absent("Game over", Duration::from_secs(2));

    // And it still answers normally, to a key typed after it was seen.
    g.answer("n\r");
    g.expect("1: Play land", T);
    g.expect_absent("Game over", Duration::from_secs(1));

    g.send("\x03");
    assert_clean_exit(&mut g);
}

/// Issue #366: `/` was the one key in this CLI that produced no reaction of
/// any kind.
///
/// The card search box is part of the right panel, which only exists at 100
/// columns or more. #107 stopped it entering an invisible modal mode on a
/// narrower terminal — but the key was still intercepted, and the caller
/// then repainted an identical frame. No box, no message, and not even the
/// `Invalid input` every other unusable key gets. A silent re-render is
/// indistinguishable from a hung game (#76); this was the last place that
/// still was one.
#[test]
fn the_card_search_says_why_it_cannot_open_on_a_narrow_terminal() {
    let mut g = PtyGame::spawn_sized(80, 24, &[
        "--p1", "cli", "--p2", "random",
        "--deck1", "decks/rb-vampires.txt", "--deck2", "decks/gw-humans.txt",
        "--seed", "2301", "--on-the-play", "1", "--quiet",
    ]);

    g.expect("Keep opening hand", T);
    g.answer("0\r");
    g.expect("Pass priority", T);
    // At this width the hint line does not offer it, which #107 got right.
    // Checked against the whole history rather than a fresh frame: the menu
    // is already painted and nothing repaints it until a key is pressed, so
    // forgetting first would wait for a frame that is not coming.
    g.expect("[d=deck]", T);
    g.expect_absent("[/=search]", Duration::from_millis(200));

    // Pressing it anyway says why, instead of doing nothing at all.
    g.answer_until("/", "Card search needs a terminal at least 100 columns wide", T);

    g.send("\x03");
    assert_clean_exit(&mut g);
}

/// Issue #958: the width check ran only when the search opened. A resize
/// below 100 columns with the search open repainted a frame with no box and
/// no `[/=search]` hint, and the next answer typed went into the hidden
/// filter: "1 Enter" at the mulligan took no mulligan. The search closes,
/// says why, and the answer reaches the prompt.
#[test]
fn a_resize_below_the_card_search_width_closes_it_and_says_so() {
    let mut g = seeded_game();

    g.expect("Keep opening hand", T);
    g.answer("/");
    // Something typed into the filter, so the open box is on screen before
    // the resize; it is discarded with the search.
    g.send("zq");
    g.expect(" /zq", T);
    g.resize(99, 40);
    g.expect("Card search closed: the terminal is now 99 columns", T);
    g.answer("1\r");
    g.expect("BOTTOM 1 CARD AFTER MULLIGAN", T);

    g.send("\x03");
    assert_clean_exit(&mut g);
}

/// Issue #357: no pane in the game ever printed a permanent's color, and
/// intimidate (CR 702.13b) is decided entirely by it.
///
/// The `i` inspector's detail page is where a player looks at one
/// permanent's characteristics, and it listed type, keywords, P/T,
/// controller, tapped and id — everything but the one that decides whether
/// a creature may block. For a face with no mana cost, whose color CR 204.2
/// states with an indicator instead, it was not merely unhighlighted but
/// genuinely unobtainable: a defender facing a Gatstaf Howler could learn
/// it was green only by reading back which of their own creatures the
/// engine had already allowed to block it.
#[test]
fn the_inspector_names_a_permanents_color() {
    let deck = swamps_and_zombies();
    let deck = deck.to_str().expect("utf-8 temp path");
    let mut g = PtyGame::spawn(&[
        "--p1", "cli", "--p2", "random",
        "--deck1", deck, "--deck2", deck,
        "--seed", "2301", "--on-the-play", "1", "--quiet",
    ]);

    g.expect("Keep opening hand", T);
    g.answer("0\r");
    g.expect("MAIN PHASE 1", T);
    g.answer_option("Play land", T);
    g.expect("Pass priority", T);
    g.answer("f\r");
    g.expect("Play land", T);
    g.answer_option("Play land", T);
    g.expect("Cast Walking Corpse", T);
    g.answer_option("Cast Walking Corpse", T);
    g.expect("Pass priority", T);

    // Open the inspector on the 2/2 that is now on the battlefield.
    g.forget();
    g.answer("i\r");
    g.expect("INSPECT BATTLEFIELD", T);
    g.answer_option("Walking Corpse", T);
    // Walking Corpse is {1}{B}: black, and the page says so.
    g.expect("Color: Black", T);

    // Back out of the viewer before quitting: the exit path this asserts is
    // the one at a menu, and each screen wants its own Enter.
    g.forget();
    g.answer_until("\r", "Enter number for details", T);
    g.forget();
    g.answer_until("\r", "Pass priority", T);
    g.send("\x03");
    assert_clean_exit(&mut g);
}

fn forests_and_mayors() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mtg-cli-pty-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("forests-and-mayors.txt");
    std::fs::write(&path, "30 Forest\n30 Mayor of Avabruck\n").expect("write deck");
    path
}

/// The CARDS pane prints both faces of a double-faced card. A Mayor of
/// Avabruck in hand used to be described as a Mayor and nothing else; the
/// player deciding whether to cast a spell this turn needs to read what it
/// becomes on a quiet one, and `/howlpack` has to find it.
#[test]
fn the_cards_pane_prints_the_back_face_of_a_dfc() {
    let deck = forests_and_mayors();
    let deck = deck.to_str().expect("utf-8 temp path");
    let mut g = PtyGame::spawn(&[
        "--p1", "cli", "--p2", "random",
        "--deck1", deck, "--deck2", deck,
        "--seed", "2301", "--on-the-play", "1", "--quiet",
    ]);

    g.expect("Keep opening hand", T);
    g.answer("0\r");
    g.expect("MAIN PHASE 1", T);
    // The hand is Forests and Mayors, so the pane's first entry is the
    // Mayor: its own face, then the back under a "// " heading, with the
    // back's color indicator standing in for the mana cost it has none of.
    g.expect("Mayor of Avabruck {1}{G}", T);
    g.expect("// Howlpack Alpha (green)", T);
    g.expect("Creature — Werewolf 3/3", T);

    // The search matches the back face's name too.
    g.forget();
    g.answer("/");
    g.send("howlpack");
    g.expect("// Howlpack Alpha", T);

    g.send("\x1b");
    g.send("\x03");
    assert_clean_exit(&mut g);
}

/// A set prompt is asked in the frame's prompt pane, not on a screen of its
/// own: the bottoming after a mulligan draws its checklist under the board,
/// with the BATTLEFIELD and CARDS panes painted in the same frame, and is
/// answered by marking and confirming.
#[test]
fn the_set_prompt_is_asked_inside_the_frame() {
    let mut g = seeded_game();

    g.expect("Keep opening hand", T);
    // `answer_option` forgets the stream once it has answered, so everything
    // matched from here on is the bottoming prompt's own paint.
    g.answer_option("Mulligan", T);
    g.expect("BOTTOM 1 CARD AFTER MULLIGAN", T);
    g.expect("[ ] 0:", T);
    g.expect("Mark>", T);
    g.expect("─── BATTLEFIELD", T);
    g.expect("─── CARDS", T);

    g.answer("0\r");
    g.expect("1 of 1 marked", T);
    g.answer("\r");
    // CR 103.5: the card goes to the bottom as part of the mulligan, and the
    // hand it leaves is the one to keep or mulligan.
    g.expect("mulligans taken: 1", T);
    g.answer_option("Keep opening hand", T);
    g.expect("MAIN PHASE 1", T);

    g.send("\x03");
    assert_clean_exit(&mut g);
}

fn curse_deck() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mtg-cli-pty-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("mountains-and-curses.txt");
    std::fs::write(&path, "30 Mountain\n30 Curse of the Pierced Heart\n").expect("write deck");
    path
}

/// Issue #507: the battlefield pane fitted four of its five row kinds and
/// printed the enchantment and artifact rows at whatever length they came
/// out at. What overruns the pane does not stop at its border — the
/// terminal wraps it to column 0 of the next screen row, on top of the
/// STACK/LOG pane, and at 32 columns on top of the board separator itself.
///
/// One Curse of the Pierced Heart is enough: 26 columns of name plus
/// `[enchanting opponent]` is a 48-column row from a single permanent,
/// against the 47 columns this pane has at a 60-column terminal.
///
/// The row is printed as one contiguous `Print`, so what reaches the pty is
/// what the pane decided to draw: the fitted row, with the host mark — the
/// Curse's whole identity (CR 702.5c, #81) — intact, and the name elided.
#[test]
fn a_wide_enchantment_row_is_fitted_to_the_pane_not_printed_past_it() {
    let deck = curse_deck();
    let deck = deck.to_str().expect("utf-8 temp path");
    let mut g = PtyGame::spawn_sized(60, 44, &[
        "--p1", "cli", "--p2", "random",
        "--deck1", deck, "--deck2", deck,
        "--seed", "3", "--on-the-play", "1", "--quiet",
    ]);

    g.expect("Keep opening hand", T);
    g.answer("0\r");

    g.expect("MAIN PHASE 1", T);
    g.answer_option("Play land", T);
    g.expect("Pass priority", T);
    g.answer("f\r");

    // Turn 3: the second Mountain pays for {1}{R}.
    g.expect("Play land", T);
    g.answer_option("Play land", T);
    g.expect("Cast Curse of the Pierced Heart", T);
    g.answer_option("Cast Curse of the Pierced Heart", T);

    // The Curse enchants a player, and it is the opposing seat that makes
    // the row wide — "[enchanting opponent]" is five columns longer than
    // "[enchanting you]".
    g.expect("select a target", T);
    g.answer_option("Opponent", T);
    g.answer_option("Pass priority", T);

    g.expect("… [enchanting opponent]", T);
    g.expect_absent("Curse of the Pierced Heart [enchanting opponent]",
        Duration::from_millis(200));

    g.send("\x03");
    assert_clean_exit(&mut g);
}

/// Issue #700: a resize at the target chooser repaints it for the new
/// size, with no keystroke. #250 gave the menu and combat readers a redraw;
/// the chooser read through `read_line`, whose redraw did nothing, so the
/// frame stayed drawn for the old width, hard-wrapped by the terminal.
#[test]
fn a_resize_at_the_target_chooser_repaints_it() {
    let deck = curse_deck();
    let deck = deck.to_str().expect("utf-8 temp path");
    let mut g = PtyGame::spawn_sized(60, 44, &[
        "--p1", "cli", "--p2", "random",
        "--deck1", deck, "--deck2", deck,
        "--seed", "3", "--on-the-play", "1", "--quiet",
    ]);

    g.expect("Keep opening hand", T);
    g.answer("0\r");
    g.expect("MAIN PHASE 1", T);
    g.answer_option("Play land", T);
    g.expect("Pass priority", T);
    g.answer("f\r");
    g.expect("Play land", T);
    g.answer_option("Play land", T);
    g.expect("Cast Curse of the Pierced Heart", T);
    g.answer_option("Cast Curse of the Pierced Heart", T);
    g.expect("select a target", T);
    std::thread::sleep(Duration::from_millis(300));

    g.forget();
    g.resize(110, 44);
    g.expect("select a target", T);

    g.send("\x03");
    assert_clean_exit(&mut g);
}

/// Issue #563: the deck browser and the battlefield inspector were the only
/// two readers in the CLI that refused in silence. Both ended their input
/// handling with a bare `if let Ok(idx) = input.parse::<usize>() { if idx <
/// len { .. } }` and no `else`, so an out-of-range number or junk text fell
/// off the end of the loop body and the page was repainted unchanged — no
/// notice, and no place to put one.
///
/// That is the hang-lookalike every other screen in the file has an issue
/// behind (#76 for the menu, #122 for the target chooser, #42 for the
/// yes/no, #124 for an empty filter), and both viewers call themselves
/// prompts in their own footer: "Enter number for details".
#[test]
fn a_viewer_says_so_when_it_will_not_act_on_what_was_typed() {
    let mut g = seeded_game();

    g.expect("Keep opening hand", T);
    g.answer("0\r");
    g.expect("Pass priority", T);

    // The deck browser groups by card name, so a 60-card deck is a handful
    // of rows and a two-digit number is out of range by a long way.
    g.answer("d\r");
    g.expect("YOUR DECK", T);
    g.forget();
    g.answer("99\r");
    g.expect("Invalid input", T);
    // The typed token, not what `parse` made of it (#562): a leading zero
    // is a different thing to have typed.
    g.forget();
    g.answer("099\r");
    g.expect("'099'", T);
    g.forget();
    g.answer("zzz\r");
    g.expect("Invalid input", T);
    g.answer("\r");
    g.expect("Pass priority", T);

    // The battlefield inspector, same question.
    g.answer("i\r");
    g.expect("INSPECT BATTLEFIELD", T);
    g.forget();
    g.answer("77\r");
    g.expect("Invalid input", T);
    g.answer("\r");
    g.expect("Pass priority", T);

    g.send("\x03");
    assert_clean_exit(&mut g);
}

/// Issue #695: the prompt block is anchored over the bottom of a short
/// pane, and the hand that does not fit above it says how many cards it
/// could not show. At 120x21 the block painted over three of seven cards
/// with nothing on screen to say so; the board's padding now gives way
/// first, so there all seven fit, and at 16 rows four of them cannot.
#[test]
fn a_hand_under_the_prompt_block_says_what_is_hidden() {
    let mut g = PtyGame::spawn_sized(120, 16, &[
        "--p1", "cli", "--p2", "cli", "--deck1", "rg", "--deck2", "wb",
        "--seed", "5399", "--on-the-play", "1", "--quiet",
    ]);
    g.expect("Keep opening hand", T);
    g.expect("more in hand", T);

    g.send("\x03");
    assert_clean_exit(&mut g);
}

/// Issue #699: a refusal notice shares the footer's blank row, so the page
/// it is shown on is the page that was there. At 80x11 the deck browser's
/// seven entries fit unpaged; the notice used to take a row of its own,
/// re-page the list to "showing 1-6 of 7 entries" and hide the last entry.
#[test]
fn a_viewer_notice_does_not_evict_a_row() {
    let mut g = PtyGame::spawn_sized(80, 11, &[
        "--p1", "cli", "--p2", "cli", "--deck1", "rg", "--deck2", "wb",
        "--seed", "5399", "--on-the-play", "1", "--quiet",
    ]);
    g.expect("Keep opening hand", T);
    g.forget();
    g.answer("0\r");
    g.expect("you are p1", T);
    g.expect("Keep opening hand", T);
    g.answer("0\r");
    g.expect("Pass priority", T);

    g.forget();
    g.answer("d\r");
    g.expect("YOUR DECK", T);
    g.expect("Mountain", T);
    g.expect_absent("entries)", Duration::from_millis(300));
    g.forget();
    g.answer("x\r");
    g.expect("Invalid input", T);
    g.expect("Mountain", T);
    g.expect_absent("entries)", Duration::from_millis(300));
    g.answer("\r");
    g.expect("Pass priority", T);

    g.send("\x03");
    assert_clean_exit(&mut g);
}

/// A deck that reaches a board whose only X source taps for two mana:
/// Mountains for the land drop and the `{R}` pip, a Sol Ring for X, and
/// Devil's Play to spend it on.
fn mountains_rings_and_devils_play() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mtg-cli-pty-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("mountains-rings-devils-play.txt");
    std::fs::write(&path, "20 Mountain\n20 Sol Ring\n20 Devil's Play\n").expect("write deck");
    path
}

/// Issue #595: `X (0-N)` offered values no allocation could fund, and
/// typing one burned the card.
///
/// On a board whose only funding source taps for two mana the payable
/// values of X are 0 and 2. The prompt stated `0-2`, accepted `1`, funded
/// **0**, and completed the cast — a Devil's Play gone from hand for zero
/// damage, with the one acknowledgement on screen for 900ms before the
/// board repainted over it. Every other refusal in this reader re-prompts;
/// the one value the program was about to not honour did not.
#[test]
fn an_unpayable_x_is_refused_before_the_card_is_spent() {
    let deck = mountains_rings_and_devils_play();
    let deck = deck.to_str().expect("utf-8 temp path");
    let mut g = PtyGame::spawn(&[
        "--p1", "cli", "--p2", "random",
        "--deck1", deck, "--deck2", "decks/gw-humans.txt",
        "--seed", "7", "--on-the-play", "1", "--quiet",
    ]);

    g.expect("Keep opening hand", T);
    g.answer("0\r");

    // Turn 1: a Mountain, then pass until our own next land drop.
    g.expect("MAIN PHASE 1", T);
    g.answer_option("Play land", T);
    g.answer_until("\r", "Play land", T);

    // Turn 2: the second Mountain, then a Sol Ring off one of them, passing
    // until it has resolved. That leaves one untapped Mountain — which
    // Devil's Play's {R} takes — and an untapped Sol Ring, which is the
    // whole of what X may be funded from.
    g.answer_option("Play land", T);
    g.answer_option("Cast Sol Ring", T);
    g.answer_until("\r", "Cast Devil's Play", T);

    g.answer_option("Cast Devil's Play", T);
    g.answer_option("Opponent", T);
    g.expect("Max X = 2", T);
    // The set is stated up front, not discovered afterwards.
    g.expect("Payable X: 0, 2", T);
    g.forget();

    // The value the prompt's own range offers and the sources cannot pay.
    g.answer("1\r");
    g.expect("X = 1 is not payable", T);
    // Still being asked, and the card is still in hand: nothing committed.
    g.expect_absent("dealt no damage", Duration::from_millis(300));

    // And the payable value goes through, for its full damage: the log's
    // own record of the announced X, and the life total behind it. (The
    // damage line itself wraps in the narrow log pane, so the needles are
    // the two short ones.)
    g.answer("2\r");
    g.expect("Funded X = 2", T);
    g.expect("18hp", T);

    g.send("\x03");
    assert_clean_exit(&mut g);
}


/// Issue #676: `concede` is accepted at every prompt — here the mulligan,
/// which offers no Concede row — and it replaces the screen's answer: the
/// game ends with the hand neither kept nor mulliganed.
#[test]
fn concede_typed_at_the_mulligan_ends_the_game_without_keeping() {
    let mut g = seeded_game();
    g.expect("Keep opening hand", T);
    g.answer("concede\r");
    g.expect("Are you sure", T);
    g.answer("y\r");
    g.expect("conceded", T);
    assert!(!g.stripped().contains("p0 kept"), "the hand was kept before the concede");
}

fn stub_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mtg-pty-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Issue #686: with a cli seat in the game, a SIGTERM to the runner takes a
/// cc seat's in-flight `claude -p` call with it — the whole process group,
/// not just the direct child. The terminal-restore handler used to replace
/// the call sweep's handler and `_exit` without it, leaving the stub's
/// `sleep` running under init.
#[test]
fn a_sigterm_with_a_cli_seat_takes_the_cc_seats_calls_with_it() {
    use std::os::unix::fs::PermissionsExt;
    let dir = stub_dir("sigterm");
    let mark = dir.join("grandchild.pid");
    let stub = dir.join("claude");
    std::fs::write(&stub, format!(
        "#!/bin/sh\n[ \"$1\" = \"--version\" ] && {{ echo stub 0.0; exit 0; }}\ncat >/dev/null; sleep 600 & echo $! > {}; wait\n",
        mark.display())).unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut g = PtyGame::spawn_with_env(150, 40, &[
        "--p1", "cli", "--p2", "cc", "--on-the-play", "2", "--seed", "91003", "--quiet",
    ], &[("CLAUDE_CODE_BIN", stub.as_os_str())]);
    // The cc seat's first call is in flight once its stub has written the pid.
    let deadline = Instant::now() + T;
    while !mark.exists() && Instant::now() < deadline {
        g.pump(Duration::from_millis(100));
    }
    let pid: i32 = std::fs::read_to_string(&mark).expect("the cc seat made a call")
        .trim().parse().expect("a pid");
    unsafe { libc::kill(g.child.id() as i32, libc::SIGTERM) };
    let _ = g.wait_exit(T);
    let gone = Instant::now() + Duration::from_secs(5);
    while std::path::Path::new(&format!("/proc/{pid}")).exists() && Instant::now() < gone {
        std::thread::sleep(Duration::from_millis(100));
    }
    let alive = std::path::Path::new(&format!("/proc/{pid}")).exists();
    if alive {
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    assert!(!alive, "the cc seat's call outlived the runner's SIGTERM");
}

/// Issue #687: SIGQUIT is a fatal signal like the others: the terminal is
/// put back (the screen cleared, the cursor shown) and the hot-reload
/// snapshot, which holds both hands, is taken with the process.
#[test]
fn a_sigquit_restores_the_terminal_and_removes_the_snapshot() {
    let mut g = seeded_game();
    g.expect("Keep opening hand", T);
    let pid = g.child.id();
    let snapshot = std::env::temp_dir().join(format!("mtg-hot-reload-{pid}.json"));
    let deadline = Instant::now() + T;
    while !snapshot.exists() && Instant::now() < deadline {
        g.pump(Duration::from_millis(100));
    }
    assert!(snapshot.exists(), "the runner writes its snapshot before a decision");
    let before = g.seen.len();
    unsafe { libc::kill(pid as i32, libc::SIGQUIT) };
    let status = g.wait_exit(T);
    assert_eq!(status.code(), Some(128 + libc::SIGQUIT), "{status:?}");
    assert!(!snapshot.exists(), "the snapshot with both hands in it was left in /tmp");
    assert!(g.seen[before..].contains("\x1b[2J"), "the frame was not cleared on the way out");
}

/// Issue #868: `--stop-after` with a cli seat leaves the way every other
/// exit does — the frame cleared before its `DECISION` line is printed, so
/// the line is not written into the board, and the hot-reload snapshot
/// (both hands, both library orders) removed. It used to `process::exit`
/// past both.
#[test]
fn stop_after_with_a_cli_seat_clears_the_frame_and_removes_the_snapshot() {
    let stats = std::env::temp_dir().join(format!("mtg-868-pty-{}.json", std::process::id()));
    let mut g = PtyGame::spawn(&[
        "--p1", "cli", "--p2", "random",
        "--deck1", "decks/rb-vampires.txt", "--deck2", "decks/gw-humans.txt",
        "--seed", "2301", "--on-the-play", "1", "--quiet",
        "--stop-after", "1", "--decision-stats", stats.to_str().unwrap(),
    ]);
    g.expect("Keep opening hand", T);
    let pid = g.child.id();
    let snapshot = std::env::temp_dir().join(format!("mtg-hot-reload-{pid}.json"));
    let deadline = Instant::now() + T;
    while !snapshot.exists() && Instant::now() < deadline {
        g.pump(Duration::from_millis(100));
    }
    assert!(snapshot.exists(), "the runner writes its snapshot before a decision");
    let before = g.seen.len();
    g.answer("0\r");
    let status = g.wait_exit(T);
    assert_eq!(status.code(), Some(0), "{status:?}");
    let after = &g.seen[before..];
    let clear = after.find("\x1b[2J").unwrap_or_else(|| panic!(
        "the frame was not cleared on the way out:\n{}", tail(after)));
    let line = after.find("DECISION 1 ").unwrap_or_else(|| panic!(
        "no DECISION line:\n{}", tail(after)));
    assert!(clear < line, "the DECISION line was printed into the frame, then the frame cleared");
    assert!(!snapshot.exists(), "the snapshot with both hands in it was left in /tmp");
    assert!(stats.exists(), "--decision-stats was not written");
    let _ = std::fs::remove_file(&stats);
}

/// Issue #566: while the program works on something a person is waiting
/// for — here, everything after keeping a hand up to the next prompt — a
/// "working" indicator is painted onto the frame already on screen. Its
/// delay is set to nothing so the test need not find a slow board.
#[test]
fn the_working_indicator_paints_while_the_program_works() {
    let mut g = PtyGame::spawn_with_env(150, 40, &[
        "--p1", "cli", "--p2", "random",
        "--deck1", "decks/rb-vampires.txt", "--deck2", "decks/gw-humans.txt",
        "--seed", "2301", "--on-the-play", "1", "--quiet",
    ], &[("MTG_CLI_NO_WORKING_INDICATOR", std::ffi::OsStr::new("0")),
         ("MTG_CLI_WORKING_DELAY_MS", std::ffi::OsStr::new("0"))]);
    g.expect("Keep opening hand", T);
    g.answer("0\r");
    g.expect("working", T);
    g.expect("Pass priority", T);
    g.send("\x03");
    let _ = g.wait_exit(T);
}

/// Issue #779: a resize while "Are you sure you want to concede?" is up
/// repaints the frame behind the question, not just its echo, and asks the
/// question again under the new frame's input row.
#[test]
fn a_resize_at_the_concede_question_repaints_the_frame() {
    let mut g = seeded_game();
    g.expect("Keep opening hand", T);
    g.answer("0\r");
    g.expect("2: Concede", T);
    g.answer("2\r");
    g.expect("Are you sure", T);
    std::thread::sleep(Duration::from_millis(300));

    g.forget();
    g.resize(130, 40);
    // The frame is drawn again — its turn bar and its menu — and the
    // question is asked again under it, with no keystroke.
    g.expect("(you are p0", T);
    g.expect("Are you sure", T);
    // And the question still answers: a no keeps the game.
    g.answer("n\r");
    g.expect("1: Play land", T);
    g.expect_absent("Game over", Duration::from_secs(1));

    g.send("\x03");
    assert_clean_exit(&mut g);
}

/// Issue #780: after a resize, `m` pages by the page the repaint drew. The
/// menu kept the page measured before the resize, so on a menu that had
/// fitted whole the first `m` after a shrink wrapped to the top and did
/// nothing.
#[test]
fn after_a_resize_the_menu_pages_by_the_new_page() {
    let mut g = seeded_game();
    g.expect("Keep opening hand", T);
    g.answer("0\r");
    // Pass / Play land / Concede, all on one page at 40 rows.
    g.expect("2: Concede", T);
    std::thread::sleep(Duration::from_millis(300));

    g.forget();
    g.resize(150, 12);
    g.expect("showing 0-0 of 0-2", T);
    g.forget();
    g.answer("m\r");
    g.expect("showing 1-1 of 0-2", T);

    g.send("\x03");
    assert_clean_exit(&mut g);
}

/// Issue #783: the card browser fits the terminal. Its list was sized as
/// the terminal less a guessed eight rows while the detail and footer took
/// more, so an unfiltered Nevermore scrolled the title, the Filter line and
/// the highlighted row off the top. Counted here as the rows the browser's
/// last frame prints after it clears the screen.
#[test]
fn the_card_browser_fits_the_terminal() {
    let dir = std::env::temp_dir().join(format!("mtg-cli-pty-783-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let deck = dir.join("nevermore.txt");
    std::fs::write(&deck, "20 Plains\n4 Nevermore\n16 Savannah Lions\n").expect("write deck");
    let save = dir.join("nevermore.save");
    let (deck, save_s) = (deck.to_str().expect("utf-8"), save.to_str().expect("utf-8").to_string());

    // A save at p0's first main phase, then Nevermore in hand and three
    // Plains on the battlefield.
    let mut g = PtyGame::spawn(&["--p1", "cli", "--p2", "cli", "--deck1", deck, "--deck2", deck,
        "--seed", "3", "--on-the-play", "1", "--save", &save_s, "--quiet"]);
    g.expect("Keep opening hand", T);
    g.answer("0\r");
    g.forget();
    g.expect("Keep opening hand", T);
    g.answer("0\r");
    g.expect("MAIN PHASE 1", T);
    g.send("\x03");
    let _ = g.wait_exit(T);
    let mut d: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&save).expect("save")).expect("json");
    let state = &mut d["state"];
    let lib: Vec<u64> = state["players"][0]["library_order"].as_array().expect("library")
        .iter().filter_map(serde_json::Value::as_u64).collect();
    let named = |n: &str, k: usize| lib.iter().copied()
        .filter(|i| state["objects"][i.to_string()]["name"] == n).take(k).collect::<Vec<_>>();
    let (nevermore, plains) = (named("Nevermore", 1), named("Plains", 3));
    for (ids, zone) in [(&nevermore, "Hand"), (&plains, "Battlefield")] {
        for i in ids {
            let o = &mut state["objects"][i.to_string()];
            o["zone"] = zone.into();
            o["summoning_sick"] = false.into();
        }
    }
    let moved: Vec<u64> = nevermore.iter().chain(&plains).copied().collect();
    state["players"][0]["library_order"] = lib.iter().copied().filter(|i| !moved.contains(i))
        .collect::<Vec<_>>().into();
    std::fs::write(&save, d.to_string()).expect("write save");

    for (cols, rows) in [(120u16, 40u16), (80, 24)] {
        let mut g = PtyGame::spawn_sized(cols, rows, &["--resume", &save_s, "--quiet"]);
        g.expect("MAIN PHASE 1", T);
        g.answer_option("Cast Nevermore", T);
        g.expect("Filter: _", T);
        g.expect("Esc = clear filter", T);
        g.pump(Duration::from_millis(500));
        let last = g.seen.rsplit("\x1b[2J").next().unwrap_or("");
        let printed = last.matches('\n').count();
        assert!(printed < usize::from(rows),
            "at {cols}x{rows} the browser printed {printed} rows, so its top scrolled away");
        // #779 in the browser, which has no redraw to give the concede
        // question: a resize asks it again on a cleared screen.
        g.send("concede");
        g.answer("\r");
        g.expect("Are you sure", T);
        std::thread::sleep(Duration::from_millis(300));
        g.forget();
        g.resize(cols - 10, rows);
        g.expect("Are you sure", T);
        g.answer("n\r");
        g.expect("Filter: _", T);
        g.send("\x03");
        let _ = g.wait_exit(T);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Issue #778: the full-screen viewers repaint on a resize. They read with
/// a redraw that did nothing, so a deck browser opened paged on a short
/// terminal stayed paged, over a band of blank rows, after the terminal
/// grew — until a keystroke.
#[test]
fn a_resize_in_the_deck_browser_repaints_it() {
    let mut g = PtyGame::spawn_sized(150, 20, &[
        "--p1", "cli", "--p2", "random",
        "--deck1", "decks/rb-vampires.txt", "--deck2", "decks/gw-humans.txt",
        "--seed", "2301", "--on-the-play", "1", "--quiet",
    ]);
    g.expect("Keep opening hand", T);
    g.answer("0\r");
    g.expect("Pass priority", T);
    g.answer("d\r");
    g.expect("YOUR DECK (", T);
    g.expect("showing 1-", T);
    std::thread::sleep(Duration::from_millis(300));

    g.forget();
    g.resize(150, 70);
    // Unpaged at the new size, with no keystroke.
    g.expect(" cards)", T);

    g.send("\x03");
    assert_clean_exit(&mut g);
}

/// Issue #1053: a failed hot reload hands the person its snapshot ("Resume
/// manually with ..."), and the next `mtg-runner` of any kind deleted it as
/// a dead run's leftover, since its pid was gone. The kept file survives the
/// next run's sweep, and the command printed resumes it.
#[test]
fn a_failed_hot_reload_keeps_the_save_it_names() {
    let dir = stub_dir("1053");
    // A `cargo` that fails, so the rebuild fails wherever the test runs.
    let cargo = dir.join("cargo");
    std::fs::write(&cargo, "#!/bin/sh\nexit 101\n").unwrap();
    std::fs::set_permissions(&cargo, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap_or_default());
    let env = [("PATH", std::ffi::OsStr::new(&path)), ("TMPDIR", dir.as_os_str())];
    let mut g = PtyGame::spawn_with_env(150, 40, &[
        "--p1", "cli", "--p2", "random",
        "--deck1", "decks/rb-vampires.txt", "--deck2", "decks/gw-humans.txt",
        "--seed", "2301", "--on-the-play", "1", "--quiet",
    ], &env);
    g.expect("Keep opening hand", T);
    g.send("rr");
    g.expect("Resume manually with: ", T);
    let status = g.wait_exit(T);
    assert_eq!(status.code(), Some(0), "{status:?}");
    let line = g.seen.split("Resume manually with: ").nth(1).unwrap();
    let line = line.split(['\r', '\n']).next().unwrap().trim().to_string();
    let kept = line.rsplit(' ').next().unwrap().to_string();
    assert!(std::path::Path::new(&kept).exists(), "the save named is there: {kept}");

    // Another run, of any kind, sweeps the dead runs' snapshots...
    let out = Command::new(env!("CARGO_BIN_EXE_mtg-runner"))
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/.."))
        .env("TMPDIR", &dir)
        .args(["--p1", "random", "--p2", "random", "--seed", "1", "--stop-after", "1", "--quiet"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    // ...and leaves the one a person was told to resume.
    assert!(std::path::Path::new(&kept).exists(), "the next run deleted the save it named: {kept}");
    assert!(line.contains("--resume") && line.contains("--p1 cli"), "the command keeps the seats: {line}");
    assert!(!line.contains("--deck1") && !line.contains("--on-the-play"),
        "and drops the flags the save wins over, each of which would print a note: {line}");

    let _ = std::fs::remove_dir_all(&dir);
}
